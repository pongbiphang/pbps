//! Reading a live PostgreSQL back into the model: the pure half.
//!
//! The split is [`crate::catalog`]'s doc comment's, and it is the one the SQL
//! Server crate uses for the same reason: **only the query file talks to a
//! server**. It turns `pg_catalog` rows into the plain `Raw*` structs below and
//! hands them to [`assemble`], which is a function of its input and testable
//! with no server at all. Every rule about what the model can and cannot hold
//! lives here, where a test can reach it.
//!
//! # What this half must never do
//!
//! **Absent, empty and unreadable are three different things** (CLAUDE.md), and
//! introspection is where that rule earns its keep. A catalog row this code
//! cannot express does not vanish and does not become a plausible guess: it
//! becomes a [`Limitation`], carried out beside the schema so the caller can
//! show it. Drift that pbps cannot see is worse than drift it reports and
//! cannot fix, because only the second kind is visible to the operator.
//!
//! # Two ways of not being able to hold something
//!
//! A fact this model cannot carry is always named. What differs is whether the
//! object it belongs to is carried anyway, and the line is what the difference
//! is *about*:
//!
//! - **A property of the object itself** — `DEFERRABLE`, a `gin` index, an
//!   expression index — means the object is **left out**. Carried, it
//!   would compare equal to one that behaves differently, and a plan would
//!   report no change while the behaviour stayed wrong. Left out, the plan is
//!   wrong in the direction that fails loudly on apply, and the warning says
//!   why.
//! - **A fact about the rows already there** — `NOT VALID` — means the object
//!   is **carried**, because the object itself is exactly what the model says.
//!   What recreating it would change is which rows get checked, and that is a
//!   plan that fails on apply rather than one that lies.
//!
//! # This list is sampled, not derived
//!
//! Everything below is a feature this model cannot hold, found one at a time —
//! several of them by review rather than by this code. That is the wrong shape
//! and it is knowingly the wrong shape: **enumerating what a model cannot hold
//! is an open set, and proving what it did hold is a closed one.** The next
//! engine release adds to the first list without touching the second;
//! `pg_constraint.contype = 'n'` is exactly that, having arrived in PostgreSQL
//! 18.
//!
//! The closed form needs an emitter to render an object back and compare it
//! against the engine's own text, so it belongs with Phase 5 step 4 and is
//! issue #168. Until then, every rule here is one a reader can check, and each
//! message names the fact rather than the flag.
//!
//! **It must not un-respell anything** (ADR-0009 §2). PostgreSQL rewrites what
//! it was given — `'x'` becomes `'x'::character varying`, `CHECK (amount >= 0)`
//! becomes `CHECK ((amount >= (0)::numeric))` — and the state's `declared`
//! record (DECISIONS 207-209) is what makes the comparison honest. A normalizer
//! here would hide exactly the difference the record exists to make visible, so
//! the three verbatim expressions — a column's default, a check's expression
//! and an index's filter — are carried through untouched.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::str::FromStr;

use pbps_model::{
    CheckConstraint, Column, ColumnRef, ColumnType, ForeignKey, Identity, Index, IndexColumn,
    IndexMethod, Module, ModuleId, ModuleKind, ObjectName, OpClassRef, PrimaryKey,
    ReferentialAction, ReplicaIdentity, RoutineArg, RoutineId, Table, TableName, UniqueConstraint,
};

use crate::types;
use pbps_db::pull::{group, listed, plural, record_limitation};

// The shapes a pull returns are `pbps-db`'s, filled here from `pg_catalog` and
// re-exported under the paths this crate's callers and tests have always used
// (DECISIONS 417). Omitted modules have both a typed limitation and an
// unmanaged inventory entry, so policy readers see the same objects (426).
pub use pbps_db::catalog::{Limitation, LimitationTarget, Pulled, Unexpressible, UnmanagedModule};

/// One ordinary table, as `pg_class` has it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawTable {
    /// Independent flags, including FORCE while disabled (#1172).
    pub row_security: pbps_model::RowSecurity,
    pub oid: i64,
    pub schema: String,
    pub name: String,
    /// `relreplident`: `d` default, `f` full, `n` nothing, `i` an index.
    pub replica_identity: char,
    /// The index marked `indisreplident`, for `i`. The reader leaves out a
    /// table with `i` and no such index (#1444).
    pub identity_index: Option<i64>,
    /// `reloptions`, each `name=value` as the engine keeps it (#1441).
    pub reloptions: Vec<String>,
    /// The TOAST relation's `reloptions`: a `toast.*` parameter, which the
    /// model does not declare (#1441).
    pub toast_reloptions: Vec<String>,
    /// Named only when `reltablespace` is nonzero (DEC-2445.1).
    pub tablespace: Option<String>,
    /// `relpersistence = 'u'`: an unlogged table (#1443). A temporary one is
    /// never here; it stays a limitation.
    pub unlogged: bool,
    /// A partitioned parent's key columns, in order (#1170).
    pub partition_key: Option<Vec<String>>,
    /// Its strategy (#1632): `partstrat`, which the tree's filter admits
    /// only as RANGE, LIST or HASH.
    pub partition_strategy: pbps_model::PartitionStrategy,
    /// A partition's parent, by oid, and its bound as `pg_get_expr` deparses
    /// it under the canonical session (#1170).
    pub partition_of: Option<(i64, String)>,
}

/// A table-local policy; PUBLIC and absent predicates retain their own shapes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawPolicy {
    pub table_oid: i64,
    pub name: String,
    pub policy: pbps_model::RowPolicy,
}

/// One module, with the text this engine deparses for it.
///
/// The whole deparsed statement, not the part a declaration holds: where the
/// prefix ends is a rule about this engine's grammar, and a rule is worth more
/// where it can be tested without a server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawModule {
    pub oid: i64,
    /// `v`, `f`, `p` or `t` — `relkind` for a view, `prokind` for a routine.
    pub kind: char,
    pub schema: String,
    pub name: String,
    /// The table a trigger is on, empty for every other kind.
    pub on_table: String,
    pub definition: String,
    /// View column defaults, which `pg_get_viewdef` cannot preserve.
    pub column_defaults: Vec<String>,
}

/// One argument of one routine's identity, as `format_type` prints it under the
/// canonical empty `search_path`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawModuleArg {
    pub routine_oid: i64,
    pub position: i64,
    pub ty: String,
}

/// One live column of one table.
///
/// A dropped column never reaches here: the catalog keeps its slot with a
/// placeholder name and no readable type (ADR-0012 §6), and the query filters
/// `attisdropped`. `attnum` is kept all the same, because it is what
/// `pg_constraint.conkey` and `pg_index.indkey` refer to — and because the
/// dropped slot leaves a **hole** in it, so it is an identifier and never a
/// position.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawColumn {
    pub table_oid: i64,
    pub attnum: i32,
    pub name: String,
    /// `format_type(atttypid, atttypmod)`: the engine's own spelling.
    pub ty: String,
    /// Identity and kind of a type created after initdb, or its array element.
    pub user_type: Option<RawUserType>,
    pub nullable: bool,
    /// `pg_get_expr(adbin, adrelid)`, verbatim, cast and all.
    pub default: Option<String>,
    /// `attidentity`: `a` for ALWAYS, `d` for BY DEFAULT, empty for neither.
    pub identity: Option<RawIdentity>,
    /// `attgenerated`: `s` for a stored generated column, `v` for a virtual
    /// one (PostgreSQL 18), `None` for neither. A kind and not a flag: the
    /// two are different columns, and only one is held (DEC-1168.1).
    pub generated: Option<char>,
    /// The sequence this column merely *defaults from* — a `serial`'s, whose
    /// `pg_depend` entry is `deptype = 'a'`. An identity's sequence is not
    /// here: that one is part of the column, and arrives as [`RawIdentity`].
    pub owned_sequence: Option<String>,
    /// The one sequence this column owns that its default uses, with what
    /// decides whether the column is held as a `serial` (#1631).
    pub serial: Option<RawSerial>,
    /// The sequences this column's default *uses* without owning any of them —
    /// `DEFAULT nextval('app.s')` over a sequence somebody created separately.
    ///
    /// Pre-rendered as one list rather than a `Vec`, because no driver here
    /// reads a `text[]` and the only thing it is for is the message. It is
    /// `None` when the default uses no sequence the column does not own, which
    /// is not the same as the column having no default.
    pub default_sequences: Option<String>,
    /// The column's collation, when it is not the one its type carries.
    pub collation: Option<String>,
    /// `attstorage`, only where it differs from the type's `typstorage`.
    pub storage: Option<String>,
    /// Nonempty `attcompression`; empty means the server-selected default.
    pub compression: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawUserType {
    pub schema: String,
    pub name: String,
    pub kind: String,
    pub defined: bool,
    pub relkind: Option<String>,
    /// The package the type row is a direct member of, for a base type one
    /// provides (DEC-2447.12).
    pub extension: Option<String>,
    /// `atttypmod <> -1`: the column's type carries a modifier (`t(5)`).
    pub modified: bool,
    pub array: bool,
}

impl RawUserType {
    fn held(&self) -> Option<ColumnType> {
        if !self.defined
            || !(matches!(self.kind.as_str(), "e" | "d")
                || self.kind == "c" && self.relkind.as_deref() == Some("c")
                // A package's base type is held bare: its modifier has nowhere to
                // go, and recording `t` for a column that is `t(5)` would read
                // back as another column (the table is left out and named
                // instead).
                || self.kind == "b" && self.extension.is_some() && !self.modified)
        {
            return None;
        }
        let reference = pbps_model::TypeRef::new(&self.schema, &self.name).ok()?;
        let ty = ColumnType::reference(reference);
        Some(if self.array { ty.into_array() } else { ty })
    }
}

fn column_type(raw: &RawColumn) -> Result<ColumnType, ColumnType> {
    match &raw.user_type {
        Some(info) => info.held().ok_or_else(|| ColumnType::simple(&raw.ty)),
        None => stored_type(&raw.ty),
    }
}

/// A sequence a column owns and its default uses (#1631): its own facts,
/// and how it stands against the column and the table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawSerial {
    pub name: String,
    /// The default is `nextval` of this sequence and nothing else.
    pub exact: bool,
    pub same_schema: bool,
    /// The sequence is `AS` the column's type.
    pub same_type: bool,
    /// Logged or unlogged as its table is.
    pub same_persistence: bool,
    pub start: i64,
    pub increment: i64,
    pub min: i64,
    pub max: i64,
    pub cache: i64,
    pub cycles: bool,
    /// The defaults that use it, this column's included, excluding a
    /// partitioned parent's same-column, same-text partition copies.
    pub users: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RawIdentity {
    /// `true` for `GENERATED ALWAYS`, `false` for `GENERATED BY DEFAULT`.
    pub always: bool,
    pub seed: i64,
    pub increment: i64,
    /// The rest of the sequence, which [`Identity`] has nowhere to put.
    pub min: i64,
    pub max: i64,
    pub cycles: bool,
    /// `seqcache`. Not a bound but an allocation: with `CACHE n` a session
    /// takes `n` values at once, so a restart skips the ones it had not used
    /// and two sessions interleave in blocks rather than one at a time.
    pub cache: i64,
    /// Whether the sequence is `AS` the column's type, as the engine makes
    /// it. One altered to another type has bounds this model would read as
    /// declared for the column's (#2013 review).
    pub same_type: bool,
}

/// One row of `pg_constraint`, whatever its kind.
///
/// The kind is kept as the engine's own character rather than parsed into an
/// enum here, because the set is open at the engine's end: PostgreSQL 18 added
/// `n` for a catalogued NOT NULL, and a reader that had folded the characters
/// it knew into an enum and everything else into "a check" would have started
/// reporting one phantom check per NOT NULL column on an engine upgrade.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawConstraint {
    pub table_oid: i64,
    pub name: pbps_model::ObjectLocalName,
    /// `contype`: `p` primary key, `u` unique, `f` foreign key, `c` check,
    /// `n` not null (PostgreSQL 18+), `x` exclusion, `t` constraint trigger.
    pub kind: char,
    /// `conkey`, the constrained columns as **attnums**.
    pub columns: Vec<i32>,
    /// `confkey`, the referenced columns as attnums, for a foreign key.
    pub ref_columns: Vec<i32>,
    /// `confrelid`, the referenced table.
    pub ref_table: Option<i64>,
    /// `confdeltype` and `confupdtype`: `a` NO ACTION, `r` RESTRICT,
    /// `c` CASCADE, `n` SET NULL, `d` SET DEFAULT.
    pub on_delete: char,
    pub on_update: char,
    /// `convalidated`. A constraint declared `NOT VALID` has never been checked
    /// against the rows already there.
    pub validated: bool,
    /// `condeferrable` and `condeferred`. A key whose check can be put off to
    /// the end of the transaction is a different key: rows that violate it may
    /// legally exist in the middle of one.
    pub deferrable: bool,
    pub deferred: bool,
    /// `pg_get_constraintdef`, verbatim: the whole clause, `CHECK (…)` and all.
    pub definition: String,
    /// `pg_get_expr(conbin, conrelid)`: the check's expression **without** the
    /// `CHECK (…)` around it, which is what the model holds.
    pub expression: Option<String>,
    /// `confmatchtype`: `s` MATCH SIMPLE (the default), `f` MATCH FULL,
    /// `p` MATCH PARTIAL (which this engine does not implement).
    pub match_type: char,
    /// `confdelsetcols`: the columns an `ON DELETE SET NULL (a, b)` touches.
    /// Empty for the ordinary form, which touches all of them.
    pub delete_set_columns: Vec<i32>,
    /// `conindid`: the index this constraint is enforced by, if any. It is how
    /// a unique index that *is* a constraint is told from one that is not.
    ///
    /// For a foreign key it is not the key's own index at all: **measured**, it
    /// is the unique index on the *referenced* table that the key points at.
    pub index_oid: Option<i64>,
    /// `conenforced` (PostgreSQL 18+). `false` is `NOT ENFORCED`: the engine
    /// records the constraint and checks nothing, ever.
    pub enforced: bool,
    /// `conperiod` (PostgreSQL 18+). `true` is `WITHOUT OVERLAPS` on a key or
    /// `PERIOD` on a foreign key, with the `contype` of an ordinary one.
    pub period: bool,
    /// `connoinherit`. `true` is a check that applies to this table's own rows
    /// and to no table that inherits from it.
    pub no_inherit: bool,
    /// `true` when some trigger that implements this constraint has a
    /// `tgenabled` other than `O`. A foreign key is enforced by triggers, and
    /// `ALTER TABLE ... DISABLE TRIGGER` stops them without touching
    /// `convalidated` or `conenforced`.
    pub triggers_not_ordinary: bool,
    /// Not the table's own: inherited from a parent (`coninhcount`), or not
    /// defined locally at all. A partition's clone of its parent's CHECK, which
    /// is its parent's to declare (#1577).
    pub inherited: bool,
    /// An exclusion constraint's operators, one per key in key order: the
    /// operator's schema and its symbol, the catalog's own spelling (`conexclop`
    /// joined to `pg_operator`). Empty for every other kind.
    pub exclusion_op_schemas: Vec<String>,
    pub exclusion_op_names: Vec<String>,
    /// The extension that owns each operator, `""` for one no package owns.
    pub exclusion_op_extensions: Vec<String>,
    /// `array_length(conexclop)`, which the two lists above must match: a join
    /// that dropped an operator would otherwise read as a weaker constraint.
    pub exclusion_op_count: usize,
}

/// One row of `pg_index`, joined to what it needs from `pg_class` and `pg_am`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawIndex {
    pub oid: i64,
    pub table_oid: i64,
    pub name: pbps_model::ObjectLocalName,
    pub unique: bool,
    pub primary: bool,
    pub exclusion: bool,
    /// `indisvalid`. A failed `CREATE INDEX CONCURRENTLY` leaves a row behind
    /// that the planner will not use.
    pub valid: bool,
    /// `indnullsnotdistinct`, which decides whether a unique index admits more
    /// than one null key.
    pub nulls_not_distinct: bool,
    /// `indnkeyatts`: how many of `columns` are key columns. The rest are the
    /// `INCLUDE` payload.
    pub key_count: usize,
    /// `indkey`, as attnums. A `0` is an expression rather than a column.
    pub columns: Vec<i32>,
    /// `indoption` per column; bit 0 is DESC, bit 1 is NULLS FIRST.
    pub options: Vec<i32>,
    /// `pg_get_expr(indpred, indrelid)`, verbatim.
    pub filter: Option<String>,
    /// Whether `indexprs` is set: the index is over an expression.
    pub has_expressions: bool,
    /// `amname`: `btree`, `hash`, `gin`, …
    pub method: String,
    /// Each key's operator class: `""` where it is the default for the key's
    /// type under this method, `schema.name` otherwise — `pg_catalog.
    /// text_pattern_ops`, `pg_catalog.jsonb_path_ops`. Computed in the query,
    /// because what "default" means is a catalog lookup rather than a fact
    /// about the row.
    pub key_classes: Vec<String>,
    /// Each expression key's text as the engine renders it
    /// (`pg_get_indexdef(oid, k, true)`), and `""` for a column key.
    pub key_texts: Vec<String>,
    /// Each key's collation: `""` where it is the column's own (or an
    /// expression's inferred default), `schema.name` otherwise
    /// (`pg_catalog.C`). Computed in the query from `indcollation`, because the
    /// per-key text the catalog renders leaves the collation out.
    pub key_collations: Vec<String>,
    /// Each key's operator class parameters (`pg_attribute.attoptions` of the
    /// index, as text): `""` where it has none. The model holds none, so a key
    /// with some leaves the index out (#2447).
    pub key_options: Vec<String>,
    /// Each key's operator class's owning extension, `""` for a class no package
    /// owns (the class row's own `e` dependency).
    pub key_class_extensions: Vec<String>,
    /// The index's `reloptions`, each `name=value` as the engine keeps it
    /// (#1442).
    pub reloptions: Vec<String>,
    /// Attached to an index of a parent (`pg_inherits`): a partition's clone
    /// of its parent's index, which is the parent's to declare (#1577).
    pub attached: bool,
    /// The non-default tablespace the index is in (DEC-3530.1).
    pub tablespace: Option<String>,
}

/// One comment on a table (`subid` 0) or on one of its columns (`subid` the attribute
/// number), as `pg_description` has it (#2729). Only rows of tables the pull reads are here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawDescription {
    pub oid: i64,
    pub subid: i32,
    pub text: String,
}

/// One comment on a part of a table, a type or a domain's check (#2729). `kind` says which,
/// as the catalog query tags it: `i` is an index, a table constraint's is its `contype`, `t`
/// is an enum or a domain and `d` a domain's check. A part carries its table's oid, a type
/// and its check the type's schema and name. A row for an object the pull does not hold is
/// not used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawObjectDescription {
    pub kind: char,
    pub table_oid: i64,
    pub type_schema: String,
    pub type_name: String,
    /// The part's or the check's; empty for a type itself.
    pub name: String,
    pub text: String,
}

/// A table constraint's comment as the notices' query found it, held or not (#3305).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawConstraintComment {
    pub table_oid: i64,
    /// `contype`.
    pub kind: char,
    pub name: String,
    /// The engine's own name for the constraint, for the notice.
    pub identity: String,
}

/// An enum's, a domain's or a domain constraint's comment as the notices' query found it,
/// held or not (#3305).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawTypeComment {
    pub type_schema: String,
    pub type_name: String,
    /// A domain constraint's `contype` and name; `None` for the type's own.
    pub constraint: Option<(char, String)>,
    /// The engine's word for the object, and its own name for it, for the notice.
    pub object_type: String,
    pub identity: String,
}

/// Everything one pull read, before any of it is interpreted.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RawCatalog {
    pub catalog_notices: Vec<String>,
    /// The comments of the tables the pull reads, and of their columns (#2729).
    pub descriptions: Vec<RawDescription>,
    pub object_descriptions: Vec<RawObjectDescription>,
    /// Every table constraint's comment: the ones [`assemble`] holds none of are notices.
    pub constraint_comments: Vec<RawConstraintComment>,
    /// Likewise every enum's, domain's and domain constraint's.
    pub type_comments: Vec<RawTypeComment>,
    /// The comments on objects the model holds none of, by object type: [`assemble`] adds the
    /// ones it left out of a type it holds, and names them together.
    pub unheld_comments: BTreeMap<String, Vec<String>>,
    /// Extension census objects, classified against managed ids by the caller.
    pub extension_notices: BTreeMap<pbps_model::ObjectLocalName, String>,
    pub types: BTreeMap<pbps_model::TypeRef, pbps_model::ManagedType>,
    /// Held text search configurations and dictionaries (#2728).
    pub search: BTreeMap<pbps_model::SearchRef, pbps_model::SearchObject>,
    /// Held standalone sequences (#2721). Never their current value.
    pub sequences: BTreeMap<pbps_model::ObjectName, pbps_model::Sequence>,
    pub extensions: BTreeMap<pbps_model::ObjectLocalName, pbps_model::Extension>,
    pub row_policies: Vec<RawPolicy>,
    pub tables: Vec<RawTable>,
    pub columns: Vec<RawColumn>,
    pub constraints: Vec<RawConstraint>,
    pub indexes: Vec<RawIndex>,
    pub modules: Vec<RawModule>,
    pub module_args: Vec<RawModuleArg>,
    pub roles: Vec<RawRole>,
    pub grants: Vec<RawGrant>,
    pub empty_routine_acls: Vec<RawEmptyRoutineAcl>,
    /// One row per argument of every routine a grant can name, in order — the
    /// same shape as [`RawCatalog::module_args`], and a wider set: a grant may
    /// be on a routine the module pull leaves out.
    pub routine_args: Vec<RawModuleArg>,
    pub default_acls: Vec<RawDefaultAcl>,
    pub other_grants: Vec<RawOtherGrant>,
    pub held_elsewhere: Vec<RawSharedDependency>,
    /// Who owns each securable a grant can name, read from the object
    /// catalogs. An ACL is the wrong place to learn this — see
    /// `catalog::owners_query`.
    pub owners: Vec<RawOwner>,
    /// The role this connection runs its statements as (`current_user`).
    ///
    /// Needed beside every grant's grantor because a `REVOKE` matches on the
    /// grantor and nothing else: this connection can take back what it
    /// granted itself, and only that.
    pub session_role: pbps_model::RoleName,
}

/// A role held by something **outside this database** (ADR-0010 §4).
///
/// The rows of `pg_shdepend` whose `dbid` is not this database's — and the
/// reason a `DROP ROLE` refusal cannot be answered from one database's view.
/// **Measured**: with every grant this database holds revoked, the engine
/// still says `role "gr_reader" cannot be dropped because some objects depend
/// on it` / `DETAIL: 1 object in database otherdb`.
///
/// The objects cannot be named from here — their oids belong to that
/// database's catalog — so what is carried is the database and a count. That
/// is exactly as far as one connection can see, and reporting "nothing is
/// stopping it" instead would be the answer that reads as good news.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RawSharedDependency {
    pub role: pbps_model::RoleName,
    /// `None` is a dependency on a shared object — a database, a tablespace —
    /// which belongs to no one database.
    pub database: Option<String>,
    /// `pg_shdepend.deptype`: `o` owns, `a` is granted, `r` is named by a
    /// policy.
    pub deptype: char,
    pub objects: i64,
}

/// One principal that could hold a grant here (ADR-0005).
///
/// The cluster's own `pg_*` roles are left out by the query: the engine
/// refuses `CREATE ROLE` on such a name (measured, `role name "pg_thing" is
/// reserved`), `validate_role` refuses declaring one, and what they are
/// granted is the cluster's business rather than this database's.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RawRole {
    pub name: pbps_model::RoleName,
    /// A superuser passes every privilege check without consulting an ACL, so
    /// what such a role is *granted* does not decide what it can do. Carried
    /// rather than filtered out, because a role silently missing from a pull
    /// is the failure this project is built to avoid.
    pub superuser: bool,
}

/// One `(grantee, permission)` pair, already expanded out of an `aclitem` by
/// the engine's own `aclexplode`.
///
/// One flat row per pair, rather than an ACL string per object, because the
/// `aclitem` text form is the engine's and parsing it here would be a second,
/// worse copy of `aclexplode` — the letters are positional, `m` arrived in
/// PostgreSQL 17, and a letter this code did not know would read as no
/// One securable and the role that owns it, straight from the object
/// catalogs.
///
/// Separate from [`RawGrant`] because ownership is a fact about the object and
/// a grant is a fact about a principal: an object with no ACL rows at all is
/// still owned, and reading ownership out of the ACL made that object look
/// like one nobody owns (#261, measured — see `catalog::owners_query`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RawOwner {
    pub schema: String,
    /// `None` is the schema itself.
    pub object: Option<String>,
    pub kind: GrantedKind,
    /// The routine's oid, for the signature its identity needs.
    pub routine_oid: Option<i64>,
    pub owner: pbps_model::RoleName,
}

/// permission at all.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RawGrant {
    /// `None` is PUBLIC — grantee oid `0`, which `regrole` renders as `-`.
    /// Never a role: PUBLIC is every principal in the cluster, so what it
    /// holds is reported as context and never compared (ADR-0010 §5).
    pub grantee: Option<pbps_model::RoleName>,
    pub schema: String,
    /// `None` when the target is the schema itself.
    pub object: Option<String>,
    /// The `pg_proc` oid, where the object is a routine — and **not** its
    /// rendered signature.
    ///
    /// A signature aggregated into one string has to be split again to be
    /// used, and a comma is not a separator: measured, a type named
    /// `amount,type` renders as `cm."amount,type"`, so
    /// `pg_get_function_identity_arguments` and any `string_agg` of
    /// `format_type` both hand back a comma that belongs *inside* an argument.
    /// Split on it, each fragment failed to parse and a valid grant on a
    /// managed routine became targetless unexpressible state — which refuses
    /// the connected plan. The arguments therefore travel as rows
    /// ([`RawCatalog::routine_args`]), the way the module pull already carries
    /// them, and are never re-parsed out of one string.
    pub routine_oid: Option<i64>,
    /// Which catalog the row came from, and that catalog's own kind letter.
    ///
    /// A typed pair rather than one `char`, because the two alphabets overlap
    /// and the overlap is not harmless: `relkind` `f` is a foreign table and
    /// `prokind` `f` is a function, `relkind` `p` is a partitioned table and
    /// `prokind` `p` is a procedure. Read as one letter, a grant on a foreign
    /// table would have been read back as a grant on a function of that name.
    pub kind: GrantedKind,
    /// The engine's own word: `SELECT`, `EXECUTE`, `MAINTAIN`.
    pub permission: String,
    /// `WITH GRANT OPTION`, which the model does not hold.
    pub grantable: bool,
    /// `Some` for a grant on one column, which the object's own ACL does not
    /// show at all.
    pub column: Option<String>,
    /// Whether the stored ACL was **NULL** — that is, whether this row came
    /// out of `acldefault` rather than out of anything anybody granted.
    ///
    /// The distinction the model needs and the ACL text cannot carry. A NULL
    /// ACL is not an empty one (ADR-0010 §5), and it is not a set of grants
    /// either: it is the engine's zero point, which every object of that kind
    /// starts from. Compared as grants, the zero point deadlocks the tool on
    /// its own output — every function pbps creates arrives with `EXECUTE` to
    /// PUBLIC and every table with the owner's whole set, so the next plan
    /// would revoke what the apply before it had just produced.
    pub defaulted: bool,
    /// The object's owner, for the same reason: the owner's entry is the one
    /// `acldefault` puts there, not one anybody granted.
    pub owner: pbps_model::RoleName,
    /// Who granted this entry, which decides whether anything the plan runs
    /// can take it away.
    ///
    /// A `REVOKE` removes only the entries the **grantor** put there.
    /// Measured on 18.6: with `gr_mid` holding `SELECT ... WITH GRANT
    /// OPTION` from the owner and having granted it onward, neither the
    /// owner's `REVOKE SELECT ... FROM gr_reader` nor a *superuser's*
    /// removes `gr_reader=r/gr_mid` — both report success, and
    /// `has_table_privilege` stays true. So this is not a fact about who is
    /// entitled to revoke; it is that nobody but the grantor can.
    ///
    /// The entries `acldefault` supplies carry the owner as grantor, and so
    /// does a **superuser's** grant on an object it does not own — measured,
    /// `postgres` granting on `gr_owner`'s table records `gr_owner` as the
    /// grantor. That is why comparing against the owner does not report the
    /// grants this tool makes itself.
    ///
    /// A least-privilege deployer is the second grantor whose entries this
    /// tool can remove: holding `WITH GRANT OPTION`, it grants onward and the
    /// entry records *itself*, not the owner. Measured on 18.6:
    /// `go_deployer` granted `go_reader` (`go_reader=r/go_deployer`) and its
    /// own `REVOKE` took it back.
    ///
    /// The name alone does not decide it, which is why
    /// [`RawGrant::revocable`] exists beside it. An inherited grantor counts
    /// too when it is the unique nearest candidate (DEC-565.1) — measured,
    /// `ih_deploy` inheriting `ih_mid` and holding no direct option removed
    /// `ih_reader=r/ih_mid`,
    /// while the same revoke with a competing direct option in place removed
    /// nothing and reported success (DECISIONS 483). This field is what the
    /// report names; the decision is the engine's.
    pub grantor: pbps_model::RoleName,
    /// Whether a `REVOKE` from this connection would remove this entry — the
    /// question [`crate::catalog::revocable_by_current_role`] puts to the
    /// engine, because only the engine knows which grantor it would select.
    ///
    /// The grantor's *name* is beside it for the report; this is the answer.
    pub revocable: bool,
}

/// A routine with an explicitly empty ACL: no grant row can represent it.
/// Kept beside grants so that absence of PUBLIC's EXECUTE remains reportable
/// without inventing a grantee or permission (ADR-0010 §5).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawEmptyRoutineAcl {
    pub schema: String,
    pub name: String,
    pub routine_oid: i64,
}

/// What a grant's target is, by the catalog the row came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GrantedKind {
    /// `pg_class.relkind`: `r` table, `v` view, `S` sequence, `m`
    /// materialized view, `p` partitioned table, `f` foreign table.
    Relation(char),
    /// `pg_proc.prokind`: `f` function, `p` procedure, `a` aggregate, `w`
    /// window function.
    Routine(char),
    #[default]
    Schema,
}

/// One grant in a catalog whose target the model cannot name at all
/// (ADR-0010 §6, and DECISIONS 105 on the other engine).
///
/// **Enumerated from the engine rather than from memory**, which this crate has
/// earned the hard way once already (`crate::modules::ATTACHED_BY_ADDRESS`).
/// PostgreSQL 18 has fourteen `aclitem[]` columns in `pg_catalog`, and the
/// query that says so is
///
/// ```sql
/// SELECT c.relname || '.' || a.attname
///   FROM pg_class c JOIN pg_attribute a ON a.attrelid = c.oid
///  WHERE c.relnamespace = 'pg_catalog'::regnamespace AND c.relkind = 'r'
///    AND a.atttypid = 'aclitem[]'::regtype;
/// ```
///
/// which `every_catalog_that_holds_a_grant_is_read` runs against the live
/// server and compares with this reader's list. A fifteenth arriving in a
/// later release fails that test instead of going unnoticed.
///
/// A role that gained `USAGE ON LANGUAGE c`, or `SET ON PARAMETER`, has
/// changed — and a read that did not look would compare the grants it *did*
/// see and call the role clean, which is the failure DECISIONS 105 records on
/// SQL Server.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RawOtherGrant {
    /// `None` is PUBLIC.
    pub grantee: Option<pbps_model::RoleName>,
    /// The kind of object, in the words a message uses: `a type`,
    /// `a language`.
    pub class: String,
    pub name: String,
    pub permission: String,
    pub grantable: bool,
    /// Who owns the object, or `None` where its catalog has no owner column
    /// (`pg_parameter_acl`).
    ///
    /// Carried for the zero point (DECISIONS 371): these ACLs are NULL until
    /// somebody touches them, and touching one writes the owner's own
    /// inherent entry beside the change.
    pub owner: Option<pbps_model::RoleName>,
    /// Whether this privilege is present in the engine's own default ACL
    /// for the class and owner, even if that default was stored explicitly.
    pub defaulted: bool,
}

/// One `ALTER DEFAULT PRIVILEGES` entry (ADR-0010 §2).
///
/// Not a grant on anything: a standing instruction that objects **one role**
/// creates from now on arrive already granted. The model has no such thing —
/// a `schema::` target on the other engine covers present and future objects
/// whoever creates them — so each entry is reported rather than folded into
/// any role's set.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RawDefaultAcl {
    /// The role whose creations it covers, and the reason this is not
    /// portable: who runs the plan decides what the declaration means.
    pub grantor: pbps_model::RoleName,
    /// `None` is every schema.
    pub in_schema: Option<String>,
    /// `r` tables and views, `S` sequences, `f` routines, `T` types,
    /// `n` schemas.
    pub objtype: char,
    /// The `aclitem[]` as the engine prints it.
    pub acl: String,
}

/// The engine's referential action characters.
///
/// `RESTRICT` is held as its own action, never folded into `NO ACTION`: the
/// difference is not cosmetic. `NO ACTION` is checked at the end of the
/// statement, or deferred, and `RESTRICT` as each row changes (measured on 16
/// and 18, DEC-1633.1). A character this function does not know is `None`, and
/// the key is left out and named rather than read as another action.
fn referential_action(c: char) -> Option<ReferentialAction> {
    match c {
        'a' => Some(ReferentialAction::NoAction),
        'r' => Some(ReferentialAction::Restrict),
        'c' => Some(ReferentialAction::Cascade),
        'n' => Some(ReferentialAction::SetNull),
        'd' => Some(ReferentialAction::SetDefault),
        _ => None,
    }
}

fn action_name(c: char) -> &'static str {
    match c {
        'a' => "NO ACTION",
        'r' => "RESTRICT",
        'c' => "CASCADE",
        'n' => "SET NULL",
        'd' => "SET DEFAULT",
        _ => "an action this engine spells with a character pbps does not know",
    }
}

/// The answers the whole pull shares, built once before any table is
/// assembled.
///
/// A struct rather than four parameters: each is a question one arm asks, and
/// the alternative was a signature long enough that adding the next one would
/// mean reading every call site to see what moved.
struct Lookups<'a> {
    /// Every table **in the pull**, by oid — a foreign key's target. A table
    /// the pull refuses is not here, so a key that points at one cannot
    /// resolve and is left out and named.
    tables: HashMap<i64, TableName>,
    /// Every column in the pull, by table and attnum. A foreign key's
    /// `confkey` names attnums on the **referenced** table, which the
    /// constrained table's own map cannot answer for (DECISIONS 252).
    ///
    /// Refused tables are absent here too. Either exclusion alone would leave
    /// the key out — measured, by removing each and watching the test still
    /// pass, and both and watching it fail — and both are here because what
    /// these maps describe is "the tables in the pull", not "the tables the
    /// catalog returned". A reader who removes one as dead weight has changed
    /// what the struct means.
    columns: HashMap<(i64, i32), &'a str>,
    /// The indexes that admit at most one null key. A unique constraint is
    /// enforced by an index, so this is a property of the constraint too, and
    /// the constraint arm cannot see the index.
    nulls_not_distinct: BTreeSet<i64>,
    /// The indexes that carry an `INCLUDE` payload, for the same reason: a key
    /// constraint's payload lives on its backing index and nowhere in
    /// `pg_constraint`.
    covering: BTreeSet<i64>,
    /// The indexes that reached the pull — as an index, or as the key
    /// constraint they enforce. Empty until the first pass has run, which is
    /// why the foreign keys are the second one: a foreign key is legal only
    /// against a uniqueness that is there, and whether it is there is not known
    /// until the constraint and index arms have had their say.
    surviving_indexes: BTreeSet<i64>,
    /// Every index by oid: an exclusion constraint's keys, payload and
    /// predicate are those of its backing index, found by `conindid` and never
    /// by name (DEC-2448.3).
    indexes: HashMap<i64, &'a RawIndex>,
}

/// Everything a table's own assembly needs, gathered once.
#[derive(Clone)]
struct Parts<'a> {
    name: TableName,
    /// attnum to column name. Built from the live columns, so a dropped slot
    /// is simply not in it — which is what makes an unresolvable attnum a
    /// reportable fact rather than an off-by-one.
    by_attnum: HashMap<i32, &'a str>,
}

impl Parts<'_> {
    /// The names behind a list of attnums, or the first attnum that has none.
    fn names(&self, attnums: &[i32]) -> Result<Vec<pbps_model::ColumnName>, i32> {
        attnums
            .iter()
            .map(|n| self.by_attnum.get(n).map(|s| (*s).into()).ok_or(*n))
            .collect()
    }
}

/// Turns one pull's rows into a [`Schema`] and the list of what it could not
/// hold.
///
/// Pure: every decision here is a function of `raw`, and every one of them is
/// reachable from a unit test.
pub fn assemble(raw: &RawCatalog) -> Pulled {
    let mut pulled = Pulled {
        session_role: raw.session_role.clone(),
        catalog_notices: raw.catalog_notices.clone(),
        extension_notices: raw.extension_notices.clone(),
        ..Pulled::default()
    };
    pulled.schema.types = raw.types.clone();
    pulled.schema.search = raw.search.clone();
    pulled.schema.sequences = raw.sequences.clone();
    pulled.schema.extensions = raw.extensions.clone();
    // A comment is its object's own: a partition's is not its parent's (measured on 16
    // and 18: `PARTITION OF` copies nothing), so the key is the object and the column.
    let comments: BTreeMap<(i64, i32), &str> = raw
        .descriptions
        .iter()
        .map(|d| ((d.oid, d.subid), d.text.as_str()))
        .collect();
    let comment = |oid: i64, subid: i32| {
        comments
            .get(&(oid, subid))
            .map(|t| pbps_model::Text::from(*t))
    };
    // The package behind each held base-type reference, so that the caller
    // that selects the managed packages can leave a table out when its
    // provider is not one of them.
    for column in &raw.columns {
        if let Some(info) = &column.user_type
            && info.held().is_some()
            && let Some(extension) = &info.extension
            && let Ok(reference) = pbps_model::TypeRef::new(&info.schema, &info.name)
        {
            pulled
                .provided_types
                .insert(reference, extension.as_str().into());
        }
    }

    let columns_by_table = group(&raw.columns, |c| c.table_oid);
    let policies_by_table = group(&raw.row_policies, |p| p.table_oid);

    // Which tables can be recorded at all, decided **before** anything is built
    // that names one. A table left out for a name the declaration cannot write
    // must not be reachable as a foreign key's target either: the key would
    // point at a table that is not in the pull, and its own declaration would
    // carry the very name that was refused.
    //
    // The per-table `continue` below cannot do this. It runs after the lookups
    // are built, and a foreign key is assembled from the *referencing* table's
    // turn — which may come first.
    let refused: BTreeSet<i64> = raw
        .tables
        .iter()
        .filter(|t| {
            let name = TableName::new(&t.schema, &t.name);
            let columns = columns_by_table.get(&t.oid).map_or(&[][..], Vec::as_slice);
            match a_name_the_declaration_cannot_write(&name, columns) {
                Some(detail) => {
                    note(&mut pulled, &name, detail);
                    true
                }
                None => false,
            }
        })
        .map(|t| t.oid)
        .collect();
    // A partition tree is read whole or not at all (#1170): a parent left
    // out takes its partitions with it, and a bound this reader cannot parse
    // takes its whole tree, since a partition missing from a pull is one the
    // next plan would never know about.
    let refused = refuse_partition_trees(raw, refused, &mut pulled);

    let mut lookups = Lookups {
        tables: raw
            .tables
            .iter()
            .filter(|t| !refused.contains(&t.oid))
            .map(|t| (t.oid, TableName::new(&t.schema, &t.name)))
            .collect(),
        columns: raw
            .columns
            .iter()
            .filter(|c| !refused.contains(&c.table_oid))
            .map(|c| ((c.table_oid, c.attnum), c.name.as_str()))
            .collect(),
        nulls_not_distinct: raw
            .indexes
            .iter()
            .filter(|i| i.nulls_not_distinct)
            .map(|i| i.oid)
            .collect(),
        covering: raw
            .indexes
            .iter()
            .filter(|i| i.columns.len() > i.key_count)
            .map(|i| i.oid)
            .collect(),
        surviving_indexes: BTreeSet::new(),
        indexes: raw.indexes.iter().map(|i| (i.oid, i)).collect(),
    };
    let constraints_by_table = group(&raw.constraints, |c| c.table_oid);
    let indexes_by_table = group(&raw.indexes, |i| i.table_oid);

    // An index that enforces a constraint is that constraint, and reporting it
    // again under `indexes:` would make every primary key look like a primary
    // key plus a unique index — a difference the differ would then try to
    // remove, by dropping an index the engine will not let go of.
    //
    // Only the kinds whose index is *their own*. **Measured**: a foreign key's
    // `conindid` is the unique index on the **referenced** table that it points
    // at — an ordinary standalone index, belonging to another table and
    // enforcing nothing for this constraint. Skipping it dropped the only
    // uniqueness the foreign key is valid against, so the pull compared clean
    // and the schema it described could not be built.
    let constraint_indexes: BTreeSet<i64> = raw
        .constraints
        .iter()
        .filter(|c| matches!(c.kind, 'p' | 'u' | 'x'))
        .filter_map(|c| c.index_oid)
        .collect();

    let mut surviving: BTreeSet<i64> = BTreeSet::new();
    let mut deferred: Vec<(Parts, &RawConstraint)> = Vec::new();
    for raw_table in &raw.tables {
        let name = TableName::new(&raw_table.schema, &raw_table.name);
        let raw_columns = columns_by_table
            .get(&raw_table.oid)
            .map_or(&[][..], Vec::as_slice);
        if refused.contains(&raw_table.oid) {
            continue;
        }
        for raw_column in raw_columns {
            column_storage(raw_column, &name, &mut pulled);
        }
        // The table's placement and that of every index on it, in one place
        // (DEC-2445.1, DEC-3530.1): the ones that back a constraint and a
        // partition's clones too, each of which a rebuild would move.
        let table_placement = raw_table
            .tablespace
            .iter()
            .map(|space| (format!("table `{}`", name.shown()), space));
        let index_placements = indexes_by_table
            .get(&raw_table.oid)
            .into_iter()
            .flatten()
            .filter_map(|i| {
                // Most indexes sit in the default tablespace: ask that first,
                // so the label is built only for one that will be named.
                let space = i.tablespace.as_ref()?;
                let what = format!("index `{}` on `{}`", i.name.shown(), name.shown());
                Some((what, space))
            });
        for (what, tablespace) in table_placement.chain(index_placements) {
            note(
                &mut pulled,
                &name,
                format!(
                    "{what} uses TABLESPACE `{tablespace}`, which the declarations do not hold"
                ),
            );
        }
        // A partition is its bound and its parent, and what it has of its own:
        // its checks and indexes (#1577). Its columns and keys are the
        // parent's, which the engine gave it, and the clones of the parent's
        // checks and indexes are too; the reader has already checked that is
        // all it has (#1170).
        if let Some((parent_oid, bound)) = &raw_table.partition_of {
            let (Some(parent), Some(bound)) = (lookups.tables.get(parent_oid), parse_bound(bound))
            else {
                // `refuse_partition_trees` left out every partition whose
                // parent or bound this could not take.
                continue;
            };
            // Its own default and NOT NULL, where they are not the parent's
            // (#1578). The engine copies the parent's defaults into the
            // partition's own `pg_attrdef` as it creates it, measured on 16
            // and 18, so a default is the partition's only where its text is
            // not the parent's. A generation expression is in the same place
            // and is the parent's, which the reader has already checked; a
            // generated column's NOT NULL can still be the partition's own.
            let parent_columns = columns_by_table
                .get(parent_oid)
                .map_or(&[][..], Vec::as_slice);
            let mut own_columns = BTreeMap::new();
            let parts = Parts {
                name: name.clone(),
                by_attnum: raw_columns
                    .iter()
                    .map(|c| (c.attnum, c.name.as_str()))
                    .collect(),
            };
            for column in raw_columns {
                let Some(theirs) = parent_columns.iter().find(|p| p.name == column.name) else {
                    continue;
                };
                let own = pbps_model::PartitionColumn {
                    default: column.default.clone().filter(|d| {
                        column.generated.is_none() && theirs.default.as_ref() != Some(d)
                    }),
                    not_null: !column.nullable && theirs.nullable,
                };
                // A default of its own may use a sequence, as a column's may;
                // one equal to the parent's is the parent's, named there.
                if own.default.is_some() {
                    sequence_limitations(column, &parts, None, &mut pulled);
                }
                if own != pbps_model::PartitionColumn::default() {
                    own_columns.insert(column.name.clone().into(), own);
                }
            }
            let mut table = Table {
                partition_of: Some(pbps_model::PartitionOf {
                    parent: parent.clone(),
                    bound,
                    columns: own_columns,
                }),
                description: comment(raw_table.oid, 0),
                ..Table::default()
            };
            for constraint in constraints_by_table
                .get(&raw_table.oid)
                .map_or(&[][..], Vec::as_slice)
                .iter()
                .filter(|c| c.kind == 'c' && !c.inherited)
            {
                add_constraint(constraint, &parts, &lookups, &mut table, &mut pulled);
            }
            // Its own foreign keys (#1632), in the second pass as a table's
            // are: the query reads no clone (`conparentid`), so each is the
            // partition's own.
            for constraint in constraints_by_table
                .get(&raw_table.oid)
                .map_or(&[][..], Vec::as_slice)
                .iter()
                .filter(|c| c.kind == 'f')
            {
                deferred.push((parts.clone(), *constraint));
            }
            let mut unread = Vec::new();
            // An index's key class is judged by its column's type (a GIN over
            // `jsonb`), and a partition's columns are its parent's, which it
            // does not declare: they are lent for the read and taken back
            // (#1577 review).
            table.columns = raw_columns
                .iter()
                .map(|c| {
                    let ty = column_type(c).unwrap_or_else(|opaque| opaque);
                    (c.name.clone().into(), pbps_model::Column::new(ty))
                })
                .collect();
            // Its own exclusion constraints (DEC-2448.7): the query reads no clone
            // (`conparentid`), and one the engine took from the parent on `ATTACH` is a
            // clone, so each constraint here is the partition's own. They are read as a
            // table's are, with the columns lent, and keep their backing index out of
            // the index pass below.
            for constraint in constraints_by_table
                .get(&raw_table.oid)
                .map_or(&[][..], Vec::as_slice)
                .iter()
                .filter(|c| c.kind == 'x')
            {
                if add_constraint(constraint, &parts, &lookups, &mut table, &mut pulled) {
                    surviving.extend(constraint.index_oid);
                    let options = raw
                        .indexes
                        .iter()
                        .find(|i| Some(i.oid) == constraint.index_oid)
                        .map_or(&[][..], |i| i.reloptions.as_slice());
                    let what = format!("constraint `{}`", constraint.name.shown());
                    if let Some(x) = table.exclude.get_mut(&constraint.name) {
                        x.storage_parameters =
                            index_parameters(x.method, options, &what, &mut unread);
                    }
                }
            }
            for index in indexes_by_table
                .get(&raw_table.oid)
                .map_or(&[][..], Vec::as_slice)
                .iter()
                .filter(|i| !i.attached && !constraint_indexes.contains(&i.oid))
            {
                if add_index(index, &parts, &mut table, &mut pulled) {
                    surviving.insert(index.oid);
                    if let Some(declared) = table.indexes.get_mut(&index.name) {
                        let what = format!("index `{}`", index.name.shown());
                        declared.storage_parameters = index_parameters(
                            declared.method,
                            &index.reloptions,
                            &what,
                            &mut unread,
                        );
                    }
                }
            }
            table.columns.clear();
            // Its persistence and storage parameters are its own, as a
            // table's, and never its parent's, which has none (#1580).
            let (parameters, unreadable) = storage_parameters(raw_table);
            table.storage_parameters = parameters;
            table.unlogged = raw_table.unlogged;
            unread.extend(unreadable);
            for detail in unread {
                note(&mut pulled, &name, detail);
            }
            pulled.schema.tables.insert(name, table);
            continue;
        }
        let parts = Parts {
            name: name.clone(),
            by_attnum: raw_columns
                .iter()
                .map(|c| (c.attnum, c.name.as_str()))
                .collect(),
        };

        let mut table = Table {
            row_security: raw_table.row_security,
            row_policies: policies_by_table
                .get(&raw_table.oid)
                .into_iter()
                .flatten()
                .map(|p| (p.name.clone(), p.policy.clone()))
                .collect(),
            description: comment(raw_table.oid, 0),
            columns: raw_columns
                .iter()
                .map(|c| {
                    let mut held = column(c, &parts, &mut pulled);
                    held.description = comment(raw_table.oid, c.attnum);
                    (c.name.clone().into(), held)
                })
                .collect(),
            partition_by: raw_table
                .partition_key
                .clone()
                .map(|columns| pbps_model::PartitionBy {
                    external: false,
                    columns: columns.into_iter().map(Into::into).collect(),
                    strategy: raw_table.partition_strategy,
                }),
            ..Table::default()
        };

        for constraint in constraints_by_table
            .get(&raw_table.oid)
            .map_or(&[][..], Vec::as_slice)
        {
            // Foreign keys wait for the second pass. See `surviving_indexes`.
            if constraint.kind == 'f' {
                deferred.push((parts.clone(), *constraint));
                continue;
            }
            if add_constraint(constraint, &parts, &lookups, &mut table, &mut pulled)
                && let Some(oid) = constraint.index_oid
            {
                surviving.insert(oid);
            }
        }
        for index in indexes_by_table
            .get(&raw_table.oid)
            .map_or(&[][..], Vec::as_slice)
        {
            if constraint_indexes.contains(&index.oid) {
                continue;
            }
            if add_index(index, &parts, &mut table, &mut pulled) {
                surviving.insert(index.oid);
            }
        }

        table.replica_identity =
            replica_identity(raw_table, &raw.constraints, &raw.indexes, &table).unwrap_or_else(
                |detail| {
                    note(&mut pulled, &name, detail);
                    None
                },
            );
        let (parameters, unread) = storage_parameters(raw_table);
        table.storage_parameters = parameters;
        table.unlogged = raw_table.unlogged;
        for detail in unread {
            note(&mut pulled, &name, detail);
        }
        // Each index's own, by its method, for the key's and each unique
        // constraint's index as for a standalone one (#1442).
        let options_of = |oid: Option<i64>| {
            raw.indexes
                .iter()
                .find(|i| Some(i.oid) == oid)
                .map_or(&[][..], |i| i.reloptions.as_slice())
        };
        let mut unread = Vec::new();
        for constraint in constraints_by_table
            .get(&raw_table.oid)
            .map_or(&[][..], Vec::as_slice)
        {
            let options = options_of(constraint.index_oid);
            let what = format!("constraint `{}`", constraint.name.shown());
            if constraint.kind == 'x'
                && let Some(x) = table.exclude.get_mut(&constraint.name)
            {
                x.storage_parameters = index_parameters(x.method, options, &what, &mut unread);
                continue;
            }
            let target = match constraint.kind {
                'p' => table
                    .primary_key
                    .as_mut()
                    .map(|pk| &mut pk.storage_parameters),
                'u' => table
                    .unique
                    .get_mut(&constraint.name)
                    .map(|u| &mut u.storage_parameters),
                _ => None,
            };
            if let Some(target) = target {
                *target = index_parameters(IndexMethod::Btree, options, &what, &mut unread);
            }
        }
        for index in indexes_by_table
            .get(&raw_table.oid)
            .map_or(&[][..], Vec::as_slice)
        {
            if let Some(declared) = table.indexes.get_mut(&index.name) {
                let what = format!("index `{}`", index.name.shown());
                declared.storage_parameters =
                    index_parameters(declared.method, &index.reloptions, &what, &mut unread);
            }
        }
        for detail in unread {
            note(&mut pulled, &name, detail);
        }
        pulled.schema.tables.insert(name, table);
    }

    // The second pass. A foreign key is enforced against a uniqueness on the
    // referenced table, and the engine records which one in `conindid`. If that
    // index did not reach the pull — because the key constraint enforcing it
    // has an `INCLUDE` payload, or is `NULLS NOT DISTINCT`, or any of the other
    // reasons this file leaves one out — then the schema described here cannot
    // be built: adding the foreign key back would fail for want of the
    // uniqueness nothing mentions.
    lookups.surviving_indexes = surviving;
    for (parts, constraint) in deferred {
        // Taken out and put back rather than borrowed in place: `note` writes
        // to the same `Pulled` the table lives in.
        let Some(mut table) = pulled.schema.tables.remove(&parts.name) else {
            continue;
        };
        add_constraint(constraint, &parts, &lookups, &mut table, &mut pulled);
        pulled.schema.tables.insert(parts.name.clone(), table);
    }
    // Once every part that can be held has been: a comment follows the part into
    // the pull, and one on a part left out goes with the part.
    let held = add_object_descriptions(raw, &mut pulled.schema);
    // So a constraint's, an enum's or a domain's comment is named unless that wrote it,
    // for whatever reason it did not: a clone, a kind or a shape the pull leaves out, a
    // table or a type left out whole.
    let unheld = raw
        .constraint_comments
        .iter()
        .filter(|c| !held.parts.contains(&(c.table_oid, c.kind, c.name.as_str())))
        .map(|c| ("table constraint", c.identity.clone()));
    let unheld_on_types = raw
        .type_comments
        .iter()
        .filter(|c| {
            let check = match &c.constraint {
                None => None,
                Some(('c', name)) => Some(name.as_str()),
                // A domain's NOT NULL, which PostgreSQL 18 holds as a constraint.
                Some(_) => return true,
            };
            !held
                .types
                .contains(&(c.type_schema.as_str(), c.type_name.as_str(), check))
        })
        .map(|c| (c.object_type.as_str(), c.identity.clone()));
    let mut by_type: BTreeMap<&str, Vec<String>> = raw
        .unheld_comments
        .iter()
        .map(|(ty, identities)| (ty.as_str(), identities.clone()))
        .collect();
    for (ty, identity) in unheld.chain(unheld_on_types) {
        by_type.entry(ty).or_default().push(identity);
    }
    for (ty, identities) in by_type {
        if let Some(notice) = crate::catalog::comment_notice(ty, identities) {
            pulled.catalog_notices.push(notice);
            pulled.catalog_notices.sort();
        }
    }

    let args_by_routine = group(&raw.module_args, |a| a.routine_oid);
    for raw_module in &raw.modules {
        add_module(raw_module, &args_by_routine, &mut pulled);
    }

    add_roles(raw, &mut pulled);

    pulled
}

/// The comments the assembly wrote, by what a catalog row knows each object by.
#[derive(Default)]
struct Held<'a> {
    parts: BTreeSet<(i64, char, &'a str)>,
    /// A type's own with no check name.
    types: BTreeSet<(&'a str, &'a str, Option<&'a str>)>,
}

/// Each comment of [`RawCatalog::object_descriptions`] on the part or type of `schema` it
/// is on. Returns the ones written.
fn add_object_descriptions<'a>(raw: &'a RawCatalog, schema: &mut pbps_model::Schema) -> Held<'a> {
    let mut written = Held::default();
    use pbps_model::{ObjectLocalName, Part};
    let tables: BTreeMap<i64, TableName> = raw
        .tables
        .iter()
        .map(|t| (t.oid, TableName::new(&t.schema, &t.name)))
        .collect();
    // The held types by the schema and name a row has, built once.
    let types: BTreeMap<(&str, &str), &pbps_model::TypeRef> = raw
        .types
        .keys()
        .map(|ty| ((ty.schema(), ty.name()), ty))
        .collect();
    for found in &raw.object_descriptions {
        let name: ObjectLocalName = found.name.as_str().into();
        if matches!(found.kind, 't' | 'd') {
            let key = (found.type_schema.as_str(), found.type_name.as_str());
            let Some(&ty) = types.get(&key) else {
                continue;
            };
            let check = (found.kind == 'd').then_some(found.name.as_str());
            let has_check = matches!(
                schema.types.get(ty),
                Some(pbps_model::ManagedType::Domain { checks, .. }) if checks.contains_key(&name)
            );
            if !schema.types.contains_key(ty) || check.is_some() && !has_check {
                continue;
            }
            let text = pbps_model::Text::from(found.text.as_str());
            let descriptions = schema.type_descriptions.entry(ty.clone()).or_default();
            if check.is_some() {
                descriptions.checks.insert(name, text);
            } else {
                descriptions.description = Some(text);
            }
            written.types.insert((key.0, key.1, check));
            continue;
        }
        let Some(table) = tables
            .get(&found.table_oid)
            .and_then(|t| schema.tables.get_mut(t))
        else {
            continue;
        };
        let (part, held) = match found.kind {
            'i' => (Part::Index, table.indexes.contains_key(&name)),
            'p' => (
                Part::PrimaryKey,
                table
                    .primary_key
                    .as_ref()
                    .is_some_and(|k| k.name.as_ref() == Some(&name)),
            ),
            'u' => (Part::Unique, table.unique.contains_key(&name)),
            'f' => (Part::ForeignKey, table.foreign_keys.contains_key(&name)),
            'c' => (Part::Check, table.checks.contains_key(&name)),
            'x' => (Part::Exclusion, table.exclude.contains_key(&name)),
            _ => continue,
        };
        if held {
            let text = pbps_model::Text::from(found.text.as_str());
            table.part_descriptions.set(part, Some(&name), text);
            written
                .parts
                .insert((found.table_oid, found.kind, found.name.as_str()));
        }
    }
    written
}

fn serial_sequence_targets(
    raw: &RawCatalog,
    schema: &pbps_model::Schema,
) -> BTreeMap<ObjectName, pbps_model::ColumnRef> {
    let tables: BTreeMap<_, _> = raw
        .tables
        .iter()
        .map(|t| (t.oid, TableName::new(&t.schema, &t.name)))
        .collect();
    raw.columns
        .iter()
        .filter_map(|column| {
            let table = tables.get(&column.table_oid)?;
            let accepted = schema
                .tables
                .get(table)?
                .columns
                .get(column.name.as_str())?;
            if !matches!(accepted.value_source, pbps_model::ValueSource::Sequence(_)) {
                return None;
            }
            let serial = column.serial.as_ref()?;
            Some((
                ObjectName::new(&table.schema, &serial.name),
                table.column(column.name.clone()),
            ))
        })
        .collect()
}

struct ImpliedSequenceGrants {
    targets: BTreeMap<(pbps_model::RoleName, ObjectName), BTreeSet<ObjectName>>,
    inserting: BTreeSet<(pbps_model::RoleName, ObjectName)>,
}

fn implied_sequence_targets(
    raw: &RawCatalog,
    schema: &pbps_model::Schema,
) -> ImpliedSequenceGrants {
    let serials: BTreeMap<_, _> = serial_sequence_targets(raw, schema)
        .into_iter()
        .map(|(sequence, column)| (column, sequence))
        .collect();
    let sequences: BTreeMap<_, BTreeSet<_>> = schema
        .tables
        .keys()
        .filter_map(|table| {
            let columns = pbps_model::role::serial_grant_columns(table, &schema.tables);
            let owned: BTreeSet<_> = columns
                .iter()
                .filter_map(|c| serials.get(c).cloned())
                .collect();
            (!owned.is_empty() && owned.len() == columns.len()).then_some((table, owned))
        })
        .collect();
    let plain = raw.grants.iter().filter(|g| {
        !g.defaulted
            && !g.grantable
            && g.column.is_none()
            && g.grantee
                .as_ref()
                .is_some_and(|role| role != &g.owner && schema.roles.contains_key(role))
    });
    let mut inserting = BTreeSet::new();
    let mut usage = BTreeSet::new();
    for g in plain {
        let Some(object) = &g.object else { continue };
        let name = ObjectName::new(&g.schema, object);
        let role = g.grantee.as_ref().expect("plain grant has a role");
        match (g.kind, g.permission.as_str()) {
            (GrantedKind::Relation('r' | 'p'), "INSERT") if schema.tables.contains_key(&name) => {
                inserting.insert((role.clone(), name));
            }
            (GrantedKind::Relation('S'), "USAGE") => {
                usage.insert((role.clone(), name));
            }
            _ => {}
        }
    }
    let mut folded: BTreeMap<_, BTreeSet<_>> = BTreeMap::new();
    let mut inserting_roots = BTreeSet::new();
    for (role, table) in &inserting {
        let Some(owned) = sequences.get(table) else {
            continue;
        };
        // Partial USAGE beside INSERT retains the same limitation whether
        // the INSERT names the root or one of its partitions (DEC-2202.1).
        for column in pbps_model::role::serial_grant_columns(table, &schema.tables) {
            inserting_roots.insert((role.clone(), column.table));
        }
        if owned
            .iter()
            .all(|sequence| usage.contains(&(role.clone(), sequence.clone())))
        {
            for sequence in owned {
                folded
                    .entry((role.clone(), sequence.clone()))
                    .or_default()
                    .insert(table.clone());
            }
        }
    }
    ImpliedSequenceGrants {
        targets: folded,
        inserting: inserting_roots,
    }
}

/// The roles and what each holds in this database (ADR-0005, ADR-0010 §5).
///
/// Every role the query returned is inserted, grants or none: the managed-set
/// cut is the ids file's, later, and a role that has had its last grant
/// revoked must read as "a role with nothing" and not as "no such role".
///
/// # NULL is not empty — and it is not a set of grants either
///
/// A PostgreSQL object with no explicit grants has a **NULL** ACL, and the
/// engine reads a NULL ACL as the built-in default for the object's kind:
/// measured, a fresh function has `proacl IS NULL` and a role holding only
/// `USAGE` on the schema can execute it, because the default is
/// `{=X/owner,owner=X/owner}` — PUBLIC gets `EXECUTE`. Reading NULL as "no
/// privileges" would report a function as closed where it is open to everyone,
/// which is the member of *absent, empty and unreadable* that reads as good
/// news.
///
/// So the reader expands it — with the engine's own `acldefault`, not with a
/// table written here, because the answer moves with the release: `MAINTAIN`
/// joined the relation default in PostgreSQL 17, measured `arwdDxt` on 16.15
/// against `arwdDxtm` on 18.6.
///
/// **But the default is the zero point, not drift** (ADR-0010 §5, which
/// measured this for PUBLIC and refused to route it down the unexpressible
/// path). The same argument settles the owner, whom that section does not
/// name: every table pbps creates arrives owned by the deploying account with
/// the owner's whole set, and every function it creates arrives with `EXECUTE`
/// to PUBLIC. Compared as grants, the plan after a successful apply would
/// revoke what that apply had just produced — a rule that makes the tool's own
/// output unplannable is broken, not safe.
///
/// The line is therefore drawn at *who put the entry there*:
///
/// | ACL entry | Treated as |
/// |---|---|
/// | out of `acldefault` (`defaulted`) | the zero point — reported, never compared |
/// | the object's owner | the same: the entry `acldefault` puts there |
/// | PUBLIC | context (§5): not a role, so never drift and never a gate |
/// | anything else | a grant, compared for a managed role |
///
/// Nothing is dropped: what is not compared is reported, because a revocation
/// on this engine is the *absence* of an entry rather than a row, and silence
/// about the zero point is silence about the one act that leaves no trace.
fn add_roles(raw: &RawCatalog, pulled: &mut Pulled) {
    for r in &raw.roles {
        pulled
            .schema
            .roles
            .insert(r.name.clone(), pbps_model::Role::default());
        if r.superuser {
            pulled.warnings.push(format!(
                "role `{}` is a superuser, which passes every privilege check without consulting \
                 an ACL: what it is granted here does not decide what it can do",
                r.name.shown()
            ));
        }
    }

    // The arguments of every routine a grant can name, in order, as the
    // catalog spells each type. Never one joined string: a comma can be part
    // of an argument (`cm."amount,type"`), so a rendered signature cannot be
    // split back into the list it came from.
    let mut signatures: BTreeMap<i64, Vec<&str>> = BTreeMap::new();
    for arg in &raw.routine_args {
        signatures.entry(arg.routine_oid).or_default().push(&arg.ty);
    }

    let mut public_executes: Vec<String> = Vec::new();
    let mut closed_to_public: BTreeSet<String> = raw
        .grants
        .iter()
        .filter(|g| matches!(g.kind, GrantedKind::Routine('f' | 'p')) && !g.defaulted)
        .map(|g| target_label(g, &signatures))
        .chain(
            raw.empty_routine_acls
                .iter()
                .map(|r| routine_label(&r.schema, &r.name, r.routine_oid, &signatures)),
        )
        .collect();

    // Every securable the read saw, owned by somebody — before a single ACL
    // row is looked at, because an object with no ACL rows is still owned.
    let serial_targets = serial_sequence_targets(raw, &pulled.schema);
    for o in &raw.owners {
        let sequence = o
            .object
            .as_ref()
            .filter(|_| o.kind == GrantedKind::Relation('S'))
            .and_then(|object| serial_targets.get(&ObjectName::new(&o.schema, object)))
            .map(|c| pbps_model::GrantTarget::Sequence(c.clone()));
        if let Ok(target) = sequence.map(Ok).unwrap_or_else(|| {
            target_named(
                &o.schema,
                o.object.as_deref(),
                o.kind,
                args_of(o.routine_oid, &signatures),
                "",
            )
        }) {
            pulled.owners.insert(target, o.owner.clone());
        }
    }
    // Gather the complete set first: ACL row order cannot decide whether an
    // INSERT and every serial's USAGE can be folded into one table marker.
    let implied = implied_sequence_targets(raw, &pulled.schema);
    for g in &raw.grants {
        if g.grantee.is_none() {
            // PUBLIC. Context, never drift (ADR-0010 §5): it is not a role,
            // it cannot be declared, and comparing it would report every
            // database's default `EXECUTE` on every function as a difference.
            if matches!(g.kind, GrantedKind::Routine('f' | 'p')) && g.permission == "EXECUTE" {
                closed_to_public.remove(&target_label(g, &signatures));
                public_executes.push(target_label(g, &signatures));
                // The key a declaration written from this pull has to carry.
                // Still not a grant and still not compared — it rides beside
                // the schema — but a plan now revokes this default as part of
                // creating a routine, so a pull that recorded nothing would
                // hand back a project whose first apply closes a routine this
                // database has open (ADR-0010 §5).
                //
                // Only for a routine this pull actually recorded: a key on a
                // module that has no declaration file is a line with nothing
                // to put it in.
                if let Ok(pbps_model::GrantTarget::Routine(r)) = target_of(g, &signatures) {
                    let id = pbps_model::ModuleId::Routine(r);
                    if pulled.schema.modules.contains_key(&id) {
                        pulled.public_execute.insert(id);
                    }
                }
            } else {
                pulled.warnings.push(format!(
                    "PUBLIC holds {} on {}, which is every principal in the cluster and not a \
                     role this project can declare (ADR-0010 section 5)",
                    g.permission,
                    target_label(g, &signatures)
                ));
            }
            continue;
        }
        // The zero point. Reported below as one line per shape rather than one
        // per object: a database has as many of these as it has objects, and a
        // report nobody can read is a report nobody reads.
        if g.defaulted || g.grantee.as_ref() == Some(&g.owner) {
            continue;
        }
        let grantee = g.grantee.as_ref().expect("PUBLIC handled above");
        // A grantee outside the roles read — a `pg_*` role, or one the query
        // filtered — still holds what it holds. Reported rather than dropped.
        if !pulled.schema.roles.contains_key(grantee) {
            pulled.warnings.push(format!(
                "`{grantee}` holds {} on {}, and is not a role this project can declare",
                g.permission,
                target_label(g, &signatures),
                grantee = grantee.shown(),
            ));
            continue;
        }
        let unexpressible = |pulled: &mut Pulled, target, what: String| {
            pulled.unexpressible.push(Unexpressible {
                role: grantee.to_owned(),
                target,
                what,
            });
        };
        // The target first, and every finding below carries it. `target: None`
        // means *this grant has no target a declaration could name* — and
        // `deploy::unexpressible_permissions` keeps every targetless finding
        // whatever role or object it is about, because a permission on the
        // database itself belongs to no object at all. Reported without one, a
        // limitation on somebody else's table refused every connected plan,
        // while the ordinary grant beside it on that same table was dropped as
        // none of this project's business (DECISIONS 176).
        let serial_tables = if g.kind == GrantedKind::Relation('S')
            && g.permission == "USAGE"
            && !g.grantable
            && g.column.is_none()
        {
            g.object.as_ref().and_then(|object| {
                implied
                    .targets
                    .get(&(grantee.to_owned(), ObjectName::new(&g.schema, object)))
            })
        } else {
            None
        };
        let target = match (g.kind == GrantedKind::Relation('S'))
            .then(|| {
                g.object
                    .as_ref()
                    .and_then(|object| serial_targets.get(&ObjectName::new(&g.schema, object)))
                    // USAGE beside INSERT belongs to the complete
                    // marker. A partial set retains its limitation;
                    // declaring it would imply the missing privileges.
                    .filter(|c| {
                        g.permission != "USAGE"
                            || g.grantable
                            || serial_tables.is_some()
                            || !implied
                                .inserting
                                .contains(&(grantee.clone(), c.table.clone()))
                    })
                    .map(|c| Ok(pbps_model::GrantTarget::Sequence(c.clone())))
            })
            .flatten()
            .unwrap_or_else(|| target_of(g, &signatures))
        {
            Ok(target) => target,
            Err(e) => {
                unexpressible(
                    pulled,
                    e.target,
                    format!("role {grantee}: {}", e.what, grantee = grantee.shown(),),
                );
                continue;
            }
        };
        // The string form is what a snapshot carries, and in it a `(` opens a
        // routine signature: a legal PostgreSQL object name may contain one,
        // and `app."sales(archive)"` reads back as a grant on a routine
        // (DECISIONS 205, which measured this shape on the other engine). The
        // structured target is kept — only its *string* form is ambiguous, and
        // the target is what scopes the report to the managed set
        // (`unexpressible_permissions`).
        if target
            .raw()
            .to_string()
            .parse::<pbps_model::GrantTarget>()
            .as_ref()
            != Ok(&target)
        {
            unexpressible(
                pulled,
                Some(target),
                format!(
                    "role {grantee}: {} on {} is on an object whose name contains a parenthesis \
                     or a period, which a declaration cannot spell -- written out it reads back \
                     as a different target; the declarations cannot express it",
                    g.permission,
                    target_label(g, &signatures),
                    grantee = grantee.shown(),
                ),
            );
            continue;
        }
        // An object this pull did not record: a table whose shape the reader
        // refuses, a routine with an argument the model cannot hold, a
        // definition that came back unreadable. The grant is still there, and
        // written into the role it would name a target no declaration in the
        // project has — making `validate` refuse the very project `pull` just
        // wrote. *Absent, empty and unreadable are three different things*:
        // this is the one the role's set must not read as ordinary.
        if !recorded(&pulled.schema, &target) {
            unexpressible(
                pulled,
                Some(target),
                format!(
                    "role {grantee}: {} on {} is on an object this pull did not record, so the \
                     declarations cannot express it",
                    g.permission,
                    target_label(g, &signatures),
                    grantee = grantee.shown(),
                ),
            );
            continue;
        }
        if let Some(column) = &g.column {
            // Measured while building ADR-0009 §3: after `GRANT SELECT (a) ON
            // m9.v`, `pg_class.relacl` is NULL and the grant lives in
            // `pg_attribute.attacl`. An object-level reader sees nothing at
            // all, which is why this is reported rather than approximated by a
            // grant on the whole object — that would be a *widening* the
            // declarations then plan.
            unexpressible(
                pulled,
                Some(target),
                format!(
                    "role {grantee}: {} on column `{column}` of {} is a column-level grant, which \
                     the declarations cannot express",
                    g.permission,
                    target_label(g, &signatures),
                    grantee = grantee.shown(),
                ),
            );
            continue;
        }
        let Ok(permission) = g.permission.parse::<pbps_model::Permission>() else {
            unexpressible(
                pulled,
                Some(target),
                format!(
                    "role {grantee}: {} on {} is not a permission this model holds; the \
                     declarations cannot express it",
                    g.permission,
                    target_label(g, &signatures),
                    grantee = grantee.shown(),
                ),
            );
            continue;
        };
        if g.grantable {
            // `WITH GRANT OPTION` — a `*` in the ACL — lets the grantee grant
            // it onward, which the model does not hold. Folded in as a plain
            // grant, `verify` would compare the two as equal and call a role
            // that can hand out `SELECT` the same as one that cannot.
            unexpressible(
                pulled,
                Some(target),
                format!(
                    "role {grantee}: {} on {} is `WITH GRANT OPTION`, which the declarations \
                     cannot express",
                    g.permission,
                    target_label(g, &signatures),
                    grantee = grantee.shown(),
                ),
            );
            continue;
        }
        // The other half of the same `WITH GRANT OPTION` story, one grant
        // further on: an entry somebody *else* granted. A `REVOKE` removes
        // only what the grantor put there, so a plan that narrows this role
        // runs a statement the engine reports as succeeding and the role
        // keeps the permission (#251). Folded in as a plain grant, that plan
        // is built, run, and refused by its own read-back — the right answer
        // at the wrong end of the apply.
        //
        // A `REVOKE` removes only the entries its own grantor put there, and
        // which grantor a statement from this connection carries is the
        // engine's decision rather than a name comparison: a direct grant
        // option selects this role, and a *unique* inherited option selects
        // the role it came through — measured, and recorded as DECISIONS 483.
        // So the question goes to the engine beside the read
        // (`revocable_by_current_role`), the same expression `doctor` asks it
        // with.
        //
        // The **owner**'s entries get the same answer, and no exemption
        // (#696). They are what a superuser's grant on somebody else's object
        // is recorded as, and the engine's answer already covers the
        // connections that can take them back: the owner, a superuser, and a
        // member of the owner (`revocable_by_current_role`). A least-privilege
        // deployer that is none of those cannot: measured on 18.6, its
        // `REVOKE` fails with `permission denied` and the entry stands.
        // Reporting it costs that deployer nothing it had: the finding
        // refuses only a plan that revokes the entry, never the read (below).
        //
        // The limitation is on one direction, and it is recorded as one.
        // Dropping the grant here instead refused every connected command
        // over this database — `refuse_unexpressible` runs before the
        // changes are looked at — including a declaration that *keeps* the
        // permission and therefore emits no statement at all. So the grant
        // stays in the schema, where a declaration that matches the database
        // is satisfied by it, and the plan that would have to run the
        // impossible `REVOKE` is the one refused (`engine::unrevocable_grants`).
        //
        // Folding it in with nothing recorded is the other wrong answer: the
        // narrowing plan would be built and run, and only the apply's closing
        // read would refuse it, after its statements ran (#700).
        if !g.revocable {
            // As a statement the operator can paste, so the role is quoted:
            // `SET ROLE AppGrantor` folds to another role and `SET ROLE Grant
            // Role` does not parse (#1037). A catalog role name always
            // quotes; were one not to, the statement is left out rather than
            // printed wrong.
            let set_role = crate::quote(g.grantor.raw()).map_or_else(
                |_| String::new(),
                |quoted| {
                    format!(
                        ", or `SET ROLE {}` and revoke it",
                        pbps_model::escape::Escaped(&quoted)
                    )
                },
            );
            pulled.unrevocable.push(pbps_db::catalog::Unrevocable {
                role: grantee.to_owned(),
                target: target.clone(),
                permission,
                why: format!(
                    // The grantor, never the owner: the owner's `REVOKE` leaves
                    // another grantor's entry standing and reports success
                    // (measured on 18.6, DECISIONS 483; #707).
                    "{} on {} was granted by `{}`, and a `REVOKE` from `{}` would not \
                     carry that grantor -- so nothing this tool can run takes it away. \
                     Have `{}` revoke it{set_role} \
                     (ADR-0010 section 1, DECISIONS 483, measured)",
                    g.permission,
                    target_label(g, &signatures),
                    g.grantor.shown(),
                    raw.session_role.shown(),
                    g.grantor.shown(),
                ),
            });
        }
        if let Some(role) = pulled.schema.roles.get_mut(grantee) {
            if let Some(tables) = serial_tables {
                // One ACL can satisfy INSERT on several partitions. Keep
                // every marker; choosing one makes the others drift.
                for table in tables {
                    role.grants
                        .entry(pbps_model::GrantTarget::Object(table.clone()))
                        .or_default()
                        .insert(pbps_model::Permission::SerialSequences);
                }
            } else {
                role.grants.entry(target).or_default().insert(permission);
            }
        }
    }

    // The two facts about PUBLIC and routines, each as one line. The first is
    // the exposure ADR-0010 §5 names — every routine with no explicit ACL is
    // executable by every principal in the cluster — and the second is the
    // hardening that undoes it, which is *the absence of a row* and would be
    // silence in any report that only listed what the catalog holds.
    if !public_executes.is_empty() {
        pulled.warnings.push(format!(
            "PUBLIC can execute {}: {}. That is this engine's default for a routine \
             (`acldefault('f', owner)` is `{{=X/owner,owner=X/owner}}`), not something anyone \
             granted, so it is reported rather than compared -- and written into those \
             declarations as `public_execute: true`, without which the next plan would take it \
             away as part of rebuilding the routine (ADR-0010 section 5)",
            plural(public_executes.len(), "routine"),
            listed(&public_executes)
        ));
    }
    if !closed_to_public.is_empty() {
        let closed: Vec<String> = closed_to_public.into_iter().collect();
        pulled.warnings.push(format!(
            "`EXECUTE` has been revoked from PUBLIC on {}: {}. That is the state a plan now \
             writes for every routine it creates, and this pull records it by leaving \
             `public_execute:` off those declarations -- it is still not a grant, because a \
             revocation here is the absence of the engine's default rather than a row \
             (ADR-0009 section 3, ADR-0010 section 5)",
            plural(closed.len(), "routine"),
            listed(&closed)
        ));
    }

    // The catalogs whose targets no declaration can name. Grouped, because a
    // database has as many of these as it has types: one line per
    // (role, class, permission), naming the objects it covers.
    let mut others: BTreeMap<(pbps_model::RoleName, String, String), Vec<String>> = BTreeMap::new();
    let mut public_others: BTreeMap<(String, String), Vec<String>> = BTreeMap::new();
    for g in &raw.other_grants {
        let permission = if g.grantable {
            format!("{} WITH GRANT OPTION", g.permission)
        } else {
            g.permission.clone()
        };
        let Some(grantee) = g.grantee.as_ref() else {
            // Untouched ACLs produce no rows here. Once touched, the engine
            // may materialize default PUBLIC access beside a new grant;
            // only access beyond that zero point needs this warning (#258).
            if !g.defaulted {
                public_others
                    .entry((g.class.clone(), permission))
                    .or_default()
                    .push(g.name.clone());
            }
            continue;
        };
        // The zero point again (DECISIONS 371), on the catalogs that carry no
        // `acldefault` expansion because they need none: every one of these
        // ACLs is NULL until somebody touches it. Measured on 18.6, `REVOKE
        // USAGE ON TYPE ot.money_kind FROM PUBLIC` leaves
        // `{ot_owner=U/ot_owner}` — the owner's inherent `USAGE`, written by
        // the engine and not by anyone. Reported as unnameable state, it would
        // refuse every plan connected to a role that owns a type, for a
        // privilege nobody granted.
        if Some(grantee) == g.owner.as_ref() {
            continue;
        }
        if !pulled.schema.roles.contains_key(grantee) {
            continue;
        }
        others
            .entry((grantee.to_owned(), g.class.clone(), permission))
            .or_default()
            .push(g.name.clone());
    }
    for ((class, permission), names) in public_others {
        pulled.warnings.push(format!(
            "PUBLIC holds {permission} on {class}: {}. This is access beyond the engine's \
             default for every principal in the cluster, reported as context rather than \
             compared as a role's grants (ADR-0010 section 5)",
            listed(&names)
        ));
    }
    for ((role, class, permission), names) in others {
        pulled.unexpressible.push(Unexpressible {
            role: role.clone(),
            // No target: the model cannot name one of these at all, which is
            // the point. A role that gained one out of band has changed even
            // where every grant the model *does* hold still matches
            // (DECISIONS 105).
            target: None,
            what: format!(
                "role {role}: {permission} on {class} is not something the declarations can \
                 name -- {}",
                listed(&names),
                role = role.shown(),
            ),
        });
    }

    for held in &raw.held_elsewhere {
        // ADR-0010 §4. Reported by the pull because it is the fact this
        // database's catalog hides: everything `pull` otherwise says about a
        // role is what *this* database holds, and a reader who took that for
        // the whole of it would plan a `drop-role` the cluster will refuse.
        pulled.warnings.push(
            crate::roles::DropBlocker {
                role: held.role.clone(),
                database: held.database.clone(),
                deptype: held.deptype,
                objects: held.objects,
            }
            // `None`: every row here is one this connection cannot look
            // inside, which is what the query selects.
            .rendered(None),
        );
    }

    for d in &raw.default_acls {
        // ADR-0010 §2. Not a grant on anything that exists: a standing
        // instruction attached to one *creating role*, which is exactly why
        // the other engine's schema-level grant does not translate. Reported
        // so that a rebuild's arriving grants, and a `pull` that shows a role
        // holding less than it will hold tomorrow, are both visible.
        pulled.warnings.push(format!(
            "`ALTER DEFAULT PRIVILEGES FOR ROLE {}` in {} grants {} on {} that role creates from \
             now on; the declarations have no such thing, because on this engine who creates an \
             object decides what it arrives with (ADR-0010 section 2)",
            d.grantor.shown(),
            match &d.in_schema {
                Some(s) => format!("schema `{s}`"),
                None => "every schema".to_owned(),
            },
            d.acl,
            default_acl_objects(d.objtype),
        ));
    }
}

/// What an `ALTER DEFAULT PRIVILEGES` entry's object type covers, in words.
fn default_acl_objects(objtype: char) -> &'static str {
    match objtype {
        'r' => "the tables and views",
        'S' => "the sequences",
        'f' => "the functions and procedures",
        'T' => "the types",
        'n' => "the schemas",
        _ => "the objects",
    }
}

/// The target a grant names, or why the model cannot name it.
/// Whether the pull recorded the object a grant is on.
///
/// The assembly ahead of this one leaves objects out — a table with a shape
/// the reader refuses, a routine whose argument the model cannot spell — and
/// their ACL rows arrive here all the same. `pbps_model::role::check` refuses
/// a grant on a target the project does not declare, so a role written with
/// one would make the schema `pull` just produced fail its own validation.
///
/// **In the target's own namespace.** An `Object` here came from a relation
/// row — `target_of` builds one for no other kind — and relations and routines
/// are two namespaces on this engine, so a routine of the same name does not
/// answer for a table that was left out. Counted, a hidden table `app.f`
/// beside a surviving routine `app.f(integer)` would put `SELECT ON app.f`
/// into the role, and `validate::role` reads that bare name in the relation
/// namespace and finds nothing there — the schema `pull` wrote, refused by
/// this dialect's own check (DECISIONS 382).
fn recorded(schema: &pbps_model::Schema, target: &pbps_model::GrantTarget) -> bool {
    match target {
        pbps_model::GrantTarget::Object(o) => {
            schema.tables.contains_key(o)
                || schema.modules.iter().any(|(id, m)| {
                    m.kind == ModuleKind::View && id.referenced_name().as_ref() == Some(o)
                })
        }
        pbps_model::GrantTarget::Routine(r) => schema
            .modules
            .keys()
            .any(|id| matches!(id, ModuleId::Routine(other) if other == r)),
        // Not an object the pull assembles: the model holds no list of
        // schemas, and a `schema::` target names one directly.
        pbps_model::GrantTarget::Sequence(c) => schema
            .tables
            .get(&c.table)
            .and_then(|t| t.columns.get(&c.name))
            .is_some_and(|c| matches!(c.value_source, pbps_model::ValueSource::Sequence(_))),
        pbps_model::GrantTarget::Schema(_) => true,
    }
}

/// A grant this model cannot hold, and the object it is on where there is one.
///
/// The target is carried through the refusal because it is what scopes the
/// report to the managed set (`deploy::unexpressible_permissions`): reported
/// without one, a `SELECT` on somebody else's materialized view refused every
/// connected plan, where the ordinary grant beside it on that same object is
/// dropped as none of this project's business (DECISIONS 176). `None` is kept
/// for the grants that really have no target a declaration could name.
struct Unsupported {
    what: String,
    target: Option<pbps_model::GrantTarget>,
}

impl Unsupported {
    /// A grant on an object this model does not declare, but can name.
    fn on(target: pbps_model::GrantTarget, what: String) -> Self {
        Unsupported {
            what,
            target: Some(target),
        }
    }

    /// A grant whose target no declaration could write down at all.
    fn nameless(what: String) -> Self {
        Unsupported { what, target: None }
    }
}

fn target_of(
    g: &RawGrant,
    signatures: &BTreeMap<i64, Vec<&str>>,
) -> Result<pbps_model::GrantTarget, Unsupported> {
    target_named(
        &g.schema,
        g.object.as_deref(),
        g.kind,
        routine_args(g, signatures),
        &g.permission,
    )
}

/// The same question asked of a securable rather than of a grant, so that an
/// object with no ACL row at all can still be named (see [`RawOwner`]).
///
/// `permission` reaches the failure messages only; a caller that wants the
/// target alone passes an empty one and keeps the `Ok`.
fn target_named(
    schema: &str,
    object: Option<&str>,
    kind: GrantedKind,
    spelled_args: Vec<&str>,
    permission: &str,
) -> Result<pbps_model::GrantTarget, Unsupported> {
    let Some(object) = object else {
        return Ok(pbps_model::GrantTarget::Schema(schema.to_owned()));
    };
    let name = pbps_model::ObjectName::new(schema.to_owned(), object.to_owned());
    match kind {
        // A table or a view: the two the model declares, and the two that
        // share `GRANT ... ON TABLE`. A partitioned table is a table the
        // model declares since DEC-1170.1, and its grant is its own: measured
        // on 16 and 18, it does not reach direct access to a partition
        // (DEC-1579.1).
        GrantedKind::Relation('r' | 'v' | 'p') => Ok(pbps_model::GrantTarget::Object(name)),
        // INSERT implies only USAGE on every serial-owned sequence. Those
        // rows are folded before this call; anything left is explicit access
        // the declarations still cannot express (DEC-1892.1, #2199).
        GrantedKind::Relation('S') => Err(Unsupported::on(
            pbps_model::GrantTarget::Object(name.clone()),
            format!(
                "{} on sequence `{name}` is not covered by INSERT's implied USAGE on every \
                 serial-owned sequence of a table; explicit sequence grants cannot be \
                 declared yet (DEC-1892.1, issue #2199)",
                permission,
                name = name.shown()
            ),
        )),
        // A relation this model does not hold. **Measured**, a `GRANT SELECT`
        // on a materialized view and on a partitioned table both land in
        // `relacl` — so leaving them out of the read reported the role as
        // holding nothing on them, which is *absent* reading as *empty*.
        GrantedKind::Relation(other) => Err(Unsupported::on(
            pbps_model::GrantTarget::Object(name.clone()),
            format!(
                "{} on `{name}` is on {}, which this model does not declare",
                permission,
                relation_kind(other),
                name = name.shown()
            ),
        )),
        // A routine, written with its signature: a name is not an identity
        // where the kind overloads (ADR-0009 §1).
        GrantedKind::Routine('f' | 'p') => {
            let mut args = Vec::new();
            for spelled in spelled_args.iter() {
                match spelled.parse::<RoutineArg>() {
                    Ok(arg) => args.push(arg),
                    // The characters a declaration's argument admits are a
                    // closed set; one outside it is a routine whose grant the
                    // model cannot write down. Named rather than dropped —
                    // and named as the *whole* argument, because the reason
                    // this is a list and not a split string is that an
                    // argument may contain a comma.
                    Err(_) => {
                        // No target: the signature *is* the identity here, and
                        // this is the argument that cannot be written down.
                        return Err(Unsupported::nameless(format!(
                            "{} on `{name}` is on a routine whose argument `{spelled}` a \
                             declaration cannot spell",
                            permission,
                            name = name.shown()
                        )));
                    }
                }
            }
            Ok(pbps_model::GrantTarget::Routine(
                pbps_model::RoutineId::new(name, args),
            ))
        }
        // An aggregate or a window function: named by signature like any
        // other routine, so the managed-set cut can tell one on somebody
        // else's object from one on this project's.
        GrantedKind::Routine(other) => {
            let what = format!(
                "{} on `{name}` is on {}, which this model does not declare",
                permission,
                routine_kind(other),
                name = name.shown()
            );
            let mut args = Vec::new();
            for spelled in spelled_args.iter() {
                let Ok(arg) = spelled.parse::<RoutineArg>() else {
                    return Err(Unsupported::nameless(what));
                };
                args.push(arg);
            }
            Err(Unsupported::on(
                pbps_model::GrantTarget::Routine(pbps_model::RoutineId::new(name, args)),
                what,
            ))
        }
        // The schema arm is taken above, where `object` is `None`. A schema
        // row with an object name is a query and a struct that have drifted
        // apart, and it says so rather than picking one.
        GrantedKind::Schema => Err(Unsupported::nameless(format!(
            "{} on `{name}` came back as a grant on a schema that also names an object",
            permission,
            name = name.shown()
        ))),
    }
}

/// A `pg_class.relkind` in the words a message uses.
fn relation_kind(relkind: char) -> &'static str {
    match relkind {
        'm' => "a materialized view",
        'p' => "a partitioned table",
        'f' => "a foreign table",
        'c' => "a composite type",
        _ => "a relation of a kind this reader does not know",
    }
}

/// A `pg_proc.prokind` in the same words.
fn routine_kind(prokind: char) -> &'static str {
    match prokind {
        'a' => "an aggregate",
        'w' => "a window function",
        _ => "a routine of a kind this reader does not know",
    }
}

/// A grant's target as a message names it, before the model has decided
/// whether it can hold one.
fn target_label(g: &RawGrant, signatures: &BTreeMap<i64, Vec<&str>>) -> String {
    match (&g.object, g.routine_oid) {
        (Some(object), Some(oid)) => routine_label(&g.schema, object, oid, signatures),
        (Some(object), None) => format!("`{}.{object}`", g.schema),
        (None, _) => format!("schema `{}`", g.schema),
    }
}

fn routine_label(
    schema: &str,
    name: &str,
    oid: i64,
    signatures: &BTreeMap<i64, Vec<&str>>,
) -> String {
    let args = signatures
        .get(&oid)
        .map_or_else(String::new, |args| args.join(", "));
    format!("`{schema}.{name}({args})`")
}

/// The argument types of the routine this grant is on, in order.
///
/// Empty for a routine that takes none — which is a routine all the same, and
/// is why `RoutineId` keeps the parentheses.
fn routine_args<'a>(g: &RawGrant, signatures: &BTreeMap<i64, Vec<&'a str>>) -> Vec<&'a str> {
    args_of(g.routine_oid, signatures)
}

/// The same lookup for a securable read from the object catalogs.
fn args_of<'a>(routine_oid: Option<i64>, signatures: &BTreeMap<i64, Vec<&'a str>>) -> Vec<&'a str> {
    routine_oid
        .and_then(|oid| signatures.get(&oid))
        .cloned()
        .unwrap_or_default()
}

/// One module, or a note saying why it is not one.
///
/// Nothing here ever leaves a module out silently: the three ways this can fail
/// — a kind the reader does not know, an argument type that is not one, and a
/// deparsed statement whose prefix is not the shape this engine writes — each
/// produce a warning naming the object. A module read as absent is a plan that
/// creates it, on top of the one that is already there.
fn add_module(
    raw: &RawModule,
    args_by_routine: &BTreeMap<i64, Vec<&RawModuleArg>>,
    pulled: &mut Pulled,
) {
    let here = ObjectName::new(&raw.schema, &raw.name);
    let (kind, id, definition) = match raw.kind {
        'v' => (
            ModuleKind::View,
            ModuleId::Named(here.clone()),
            // `pg_get_viewdef` returns the query and ends it with a `;`, and
            // the declaration holds what follows `AS` — where a `;` would end
            // the `CREATE` statement rather than the query inside it.
            Some(Cow::Borrowed(
                raw.definition.trim().trim_end_matches(';').trim_end(),
            )),
        ),
        kind @ ('f' | 'p') => {
            let mut args = Vec::new();
            for arg in args_by_routine.get(&raw.oid).map_or(&[][..], Vec::as_slice) {
                match arg.ty.parse::<RoutineArg>() {
                    Ok(parsed) => args.push(parsed),
                    Err(e) => {
                        return note_module(
                            pulled,
                            "routine",
                            LimitationTarget::UnnameableModule(here.clone()),
                            format!(
                                "`{here}` is a routine whose argument {} this model cannot hold as \
                                 an identity: {e}. It is left out of the pull, because a routine \
                                 keyed by the wrong signature is one whose `DROP` names another \
                                 object.",
                                arg.position,
                                here = here.shown()
                            ),
                        );
                    }
                }
            }
            let prefix = if kind == 'f' {
                "CREATE OR REPLACE FUNCTION "
            } else {
                "CREATE OR REPLACE PROCEDURE "
            };
            (
                if kind == 'f' {
                    ModuleKind::Function
                } else {
                    ModuleKind::Procedure
                },
                ModuleId::Routine(RoutineId::new(here.clone(), args)),
                after_the_name(&raw.definition, prefix).map(Cow::Borrowed),
            )
        }
        't' => (
            ModuleKind::Trigger,
            ModuleId::Trigger {
                on: ObjectName::new(&raw.schema, &raw.on_table),
                name: raw.name.clone(),
            },
            trigger_definition(&raw.definition),
        ),
        other => {
            return note_module(
                pulled,
                "module",
                LimitationTarget::UnnameableModule(here.clone()),
                format!(
                    "`{here}` is a module of a kind this reader does not know (`{other}`). It is \
                     left out of the pull rather than read back as one of the kinds it is not.",
                    here = here.shown()
                ),
            );
        }
    };

    let Some(definition) = definition.filter(|d| !d.is_empty()) else {
        return note_module(
            pulled,
            kind.as_str(),
            LimitationTarget::module(id.clone()),
            format!(
                "`{here}` is a module whose definition this reader could not separate from the \
                 statement the engine deparsed for it. It is left out of the pull rather than \
                 recorded with a body that is not its own -- an empty definition would read as a \
                 module with nothing in it, and the next plan would write that back.",
                here = here.shown()
            ),
        );
    };

    // The same round trip the tables are asked for: a module id is written as
    // text and read back by parsing it, and PostgreSQL will give a name that
    // does not survive that — a view called `f(int)`, a schema called `a.b`.
    if ModuleId::from_str(&id.raw().to_string()).as_ref() != Ok(&id) {
        return note_module(
            pulled,
            kind.as_str(),
            LimitationTarget::module(id.clone()),
            format!(
                "`{id}` is a module whose identity the declaration format cannot write back: it \
                 is stored as text and read by parsing it, and this one does not survive that. It \
                 is left out of the pull entirely rather than pulled into a schema that will not \
                 load.",
                id = id.shown()
            ),
        );
    }

    for default in &raw.column_defaults {
        note_target(
            pulled,
            LimitationTarget::module(id.clone()),
            format!(
                "view `{}` has column default `{default}`, which the declarations do not hold; \
                 its query alone cannot recreate that default",
                here.shown()
            ),
        );
    }
    pulled.schema.modules.insert(
        id,
        Module {
            kind,
            description: None,
            definition: definition.into_owned(),
            options: Default::default(),
        },
    );
}

/// The part of a deparsed statement a declaration holds: everything after the
/// object's name.
///
/// **Measured on 18.6**, the three shapes this has to cut:
///
/// ```text
/// CREATE OR REPLACE FUNCTION m4."odd Name"(a integer)⏎ RETURNS integer …
/// CREATE OR REPLACE PROCEDURE m4.p(a integer)⏎ LANGUAGE sql …
/// CREATE TRIGGER "audit x" AFTER INSERT ON m4.t FOR EACH ROW …
/// ```
///
/// The name is stepped over rather than searched for. Looking for the first
/// `(` finds the wrong one in `"f(x)"."g"`, and rebuilding the name to compare
/// against would have to reproduce the engine's own quoting rules — which is
/// the deparser's job, not this reader's. `None` where the text is not this
/// shape at all, so that the caller can say so rather than record an empty
/// body (DECISIONS 304).
fn after_the_name<'a>(deparsed: &'a str, prefix: &str) -> Option<&'a str> {
    let rest = deparsed.trim_start().strip_prefix(prefix)?;
    Some(after_a_qualified_name(rest)?.trim())
}

/// Keep the constraint marker in the opaque declaration so its emitter and
/// the reference-data guard agree on the same recorded definition (473).
pub(crate) fn trigger_definition(deparsed: &str) -> Option<Cow<'_, str>> {
    if let Some(body) = after_the_name(deparsed, "CREATE CONSTRAINT TRIGGER ") {
        // A marker alone must not turn a missing body into a manageable module.
        return (!body.is_empty()).then(|| Cow::Owned(format!("CONSTRAINT {body}")));
    }
    after_the_name(deparsed, "CREATE TRIGGER ").map(Cow::Borrowed)
}

fn after_a_qualified_name(text: &str) -> Option<&str> {
    let mut rest = after_one_identifier(text)?;
    while let Some(next) = rest.strip_prefix('.') {
        rest = after_one_identifier(next)?;
    }
    Some(rest)
}

fn after_one_identifier(text: &str) -> Option<&str> {
    if text.starts_with('"') {
        // The dialect's own reader of `"…"`, where a doubled quote is a quote
        // inside the name and does not close it: one rule, not a second
        // spelling that could drift from it.
        return pbps_dialect::quoted_identifier_len(text).map(|len| &text[len..]);
    }
    // A bare identifier is what the deparser writes when no quoting is
    // needed, and it ends at the first character that cannot continue one.
    let end = text
        .find(|c: char| !pbps_dialect::continues_ident(c))
        .unwrap_or(text.len());
    (end > 0).then(|| &text[end..])
}

/// The names of this table that the declaration format cannot write back, if
/// any.
///
/// A `TableName` is written as `schema.name` and read back by splitting on
/// every `.`, and a `ColumnRef` the same way with three parts. PostgreSQL will
/// happily give a schema called `"a.b"`, and then a pull that succeeded
/// produces a schema whose own file will not load — a table named `a.b.t`
/// parses as three parts and is refused, or worse, collides with the table `t`
/// in schema `a.b` reached the other way round.
///
/// So the round trip is *performed*, not reasoned about, and a name that does
/// not survive it takes its table out of the pull with a warning. The column
/// names are asked the same question, because a column is what a rename intent
/// and an ids file address, and a table whose column cannot be written is no
/// more usable than one whose own name cannot.
fn a_name_the_declaration_cannot_write(name: &TableName, columns: &[&RawColumn]) -> Option<String> {
    if let Some(column) = columns
        .iter()
        .find(|c| c.user_type.as_ref().is_some_and(|t| t.held().is_none()))
    {
        return Some(format!(
            "`{name}` has column `{}` of type `{}`, which is not a defined enum, domain or standalone composite; the whole table is left out",
            column.name,
            column.ty,
            name = name.shown()
        ));
    }

    // The same question of a column's *type*. A spelling the catalogue cannot
    // read is kept as the engine wrote it. Carrying a spelling that changes
    // meaning on reload produces exactly the failure the name
    // check exists to prevent, one field over.
    // The question is whether the type comes back as **the same value**, not
    // whether it parses: `bit(3)` stored opaque writes out as `bit(3)` and
    // parses back as `bit` with an argument, which is a different type.
    //
    // Every offending column, not the first: the table is out either way, and
    // an operator reading this is deciding what to do about the columns, not
    // about the guard.
    let unwritable: Vec<String> = columns
        .iter()
        .filter(|c| !survives_the_declaration(&column_type(c).unwrap_or_else(|opaque| opaque)))
        .map(|c| format!("`{}` (`{}`)", c.name, c.ty))
        .collect();
    if !unwritable.is_empty() {
        return Some(format!(
            "`{name}` has {} whose type this dialect's catalogue cannot spell and the \
             declaration format cannot write back either -- a type is stored as its own spelling \
             and read by parsing it, and these do not survive that: {}. The whole table is left \
             out of the pull, because a schema that can be written and not loaded is worse than \
             one that says a table is missing (issue #130).",
            if unwritable.len() == 1 {
                "a column"
            } else {
                "columns"
            },
            unwritable.join(", "),
            name = name.shown()
        ));
    }
    if TableName::from_str(&name.raw().to_string()).as_ref() != Ok(name) {
        return Some(format!(
            "`{name}` is a table whose name the declaration format cannot write back: it is \
             stored as `schema.table` and read by splitting on every `.`, and this one does not \
             survive that. It is left out of the pull entirely rather than pulled into a schema \
             that will not load.",
            name = name.shown()
        ));
    }
    columns.iter().find_map(|c| {
        let reference = ColumnRef::new(name.clone(), &c.name);
        (ColumnRef::from_str(&reference.raw().to_string()).as_ref() != Ok(&reference)).then(|| {
            format!(
                "`{name}` has the column `{}`, whose name the declaration format cannot write \
                 back: a column is addressed as `schema.table.column` and read by splitting on \
                 every `.`. The whole table is left out of the pull, because a table missing one \
                 column is a table a plan would add it to.",
                c.name,
                name = name.shown()
            )
        })
    })
}

/// The [`ColumnType`] a column will be recorded with, and whether the catalogue
/// could read it. One function, because the guard that refuses a type and the
/// code that stores it have to be looking at the same value — a check on
/// something *like* what is stored is a check on nothing.
///
/// `Err` is the opaque case (issue #130): the engine's spelling kept whole as
/// the base, with no arguments. A type pbps cannot normalize compares unequal
/// to every declaration, so the differ reports a change it will refuse to emit
/// rather than reporting nothing.
fn stored_type(ty: &str) -> Result<ColumnType, ColumnType> {
    // The type is the engine's own spelling, so it is already in the form
    // `normalize` promises to return (ADR-0011 Amendment 3). Parsing it can
    // still fail, and it must fail loudly: a column whose type pbps cannot
    // read is not a column with no type.
    ty.parse::<ColumnType>()
        .ok()
        .filter(|t| {
            t.type_ref().is_none() && types::normalize(t).is_ok_and(|normalized| &normalized == t)
        })
        .ok_or_else(|| ColumnType::new(ty.to_owned(), Vec::new()))
}

/// Whether a type survives being written to a declaration and read back as
/// **the same value**.
///
/// Not "does it parse". Measured, `bit(3)` is a legal spelling this catalogue
/// does not hold, so it is stored opaque — base `bit(3)`, no arguments — and it
/// writes out as `bit(3)` and parses back as base `bit` with the argument 3.
/// That parses perfectly and is a different type, so a schema written and
/// reloaded is not the schema that was pulled, and anywhere equality falls back
/// to the raw spelling it is a difference no plan can act on.
fn survives_the_declaration(ty: &ColumnType) -> bool {
    ColumnType::from_str(&String::from(ty.clone())).as_ref() == Ok(ty)
}

/// The `CACHE` a sequence has when nothing asks for one — **measured**, and the
/// one a plan that recreates an identity would get.
pub(crate) const DEFAULT_SEQUENCE_CACHE: i64 = 1;

/// A table's replica identity, from `relreplident` and the index marked
/// `indisreplident`, as the object of `table` that owns that index (#1444).
///
/// An identity on an index the pull left out is an error, which the caller
/// notes, and never the default: the table would be read as identifying old
/// rows by its key, and a plan from that reading would set it so.
fn replica_identity(
    raw_table: &RawTable,
    constraints: &[RawConstraint],
    indexes: &[RawIndex],
    table: &Table,
) -> Result<Option<ReplicaIdentity>, String> {
    Ok(Some(match raw_table.replica_identity {
        'd' => return Ok(None),
        'f' => ReplicaIdentity::Full,
        'n' => ReplicaIdentity::Nothing,
        'i' => {
            let oid = raw_table.identity_index;
            // Only a key's or a unique constraint's own index: a foreign key's
            // `conindid` is the index it references, which on a
            // self-referencing table is this table's own key (#1467 review).
            let owner = constraints.iter().find(|c| {
                c.table_oid == raw_table.oid
                    && matches!(c.kind, 'p' | 'u')
                    && c.index_oid.is_some()
                    && c.index_oid == oid
            });
            let identity = match owner {
                Some(c) if c.kind == 'p' => ReplicaIdentity::PrimaryKey,
                Some(c) => ReplicaIdentity::Unique(c.name.clone()),
                None => match indexes.iter().find(|i| Some(i.oid) == oid) {
                    Some(i) => ReplicaIdentity::Index(i.name.clone()),
                    None => {
                        return Err(
                            "its `REPLICA IDENTITY` names an index this read cannot see".to_owned()
                        );
                    }
                },
            };
            let held = match &identity {
                ReplicaIdentity::PrimaryKey => table.primary_key.is_some(),
                ReplicaIdentity::Unique(n) => table.unique.contains_key(n),
                ReplicaIdentity::Index(n) => table.indexes.contains_key(n),
                ReplicaIdentity::Full | ReplicaIdentity::Nothing => true,
            };
            if !held {
                return Err(format!(
                    "its `REPLICA IDENTITY` is `{identity}`, which this pull leaves out, so the \
                     identity cannot be declared",
                    identity = identity.shown(),
                ));
            }
            identity
        }
        other => {
            return Err(format!(
                "its `relreplident` is `{other}`, which this reader does not know"
            ));
        }
    }))
}

/// A table's heap storage parameters in canonical spelling, and what the
/// model cannot declare of them, named (#1441, DEC-1441.1): a name outside
/// the closed list, a value the engine's own rules would not read the way
/// this reader can, and any `toast.*` parameter. Never dropped: the caller
/// notes each, which keeps the table out of every command until it is
/// resolved, so no plan overwrites what it could not read.
fn storage_parameters(raw_table: &RawTable) -> (BTreeMap<String, String>, Vec<String>) {
    let mut parameters = BTreeMap::new();
    let mut unread = Vec::new();
    for option in &raw_table.reloptions {
        let Some((name, value)) = option.split_once('=') else {
            unread.push(format!("its storage option `{option}` names no value"));
            continue;
        };
        match pbps_model::storage::canonical(name, value) {
            Ok(canonical) => {
                parameters.insert(name.to_owned(), canonical);
            }
            Err(why) => unread.push(format!("its storage parameters cannot be declared: {why}")),
        }
    }
    for option in &raw_table.toast_reloptions {
        unread.push(format!(
            "its TOAST table carries `toast.{option}`, which the declarations do not hold \
             (a table without a TOAST relation would silently lose one)"
        ));
    }
    (parameters, unread)
}

/// An index's storage parameters in canonical spelling, by `method`, with
/// what the model cannot declare of them pushed to `unread`, named (#1442).
fn index_parameters(
    method: IndexMethod,
    reloptions: &[String],
    what: &str,
    unread: &mut Vec<String>,
) -> BTreeMap<String, String> {
    let mut parameters = BTreeMap::new();
    for option in reloptions {
        let Some((name, value)) = option.split_once('=') else {
            unread.push(format!(
                "{what} carries the storage option `{option}`, which names no value"
            ));
            continue;
        };
        match pbps_model::storage::canonical_index(method, name, value) {
            Ok(canonical) => {
                parameters.insert(name.to_owned(), canonical);
            }
            Err(why) => unread.push(format!(
                "{what}: its storage parameters cannot be declared: {why}"
            )),
        }
    }
    parameters
}

/// [`note`], for the arms that are expressions rather than blocks. Always
/// `false`: a constraint that earns a warning here is one that was left out.
fn note_false(pulled: &mut Pulled, table: &TableName, detail: String) -> bool {
    note(pulled, table, detail);
    false
}

fn note(pulled: &mut Pulled, table: &TableName, detail: String) {
    note_target(pulled, LimitationTarget::Relation(table.clone()), detail);
}

fn note_module(pulled: &mut Pulled, kind: &'static str, target: LimitationTarget, detail: String) {
    pulled.unmanaged_modules.push(UnmanagedModule {
        kind,
        target: target.clone(),
        why: detail.clone(),
    });
    note_target(pulled, target, detail);
}

fn note_target(pulled: &mut Pulled, target: LimitationTarget, detail: String) {
    record_limitation(
        &mut pulled.warnings,
        &mut pulled.limitations,
        Some(target),
        detail,
    );
}

/// The sequences a column's default uses, each named as a limitation: the
/// model holds the default and has nowhere to put a sequence. A table's
/// column, and a partition's own default (#1578). `held` is the sequence the
/// column is held as a `serial` of, which is not one: only it, since a column
/// may own others its default does not use, which nothing recreates (#1631).
fn sequence_limitations(raw: &RawColumn, parts: &Parts, held: Option<&str>, pulled: &mut Pulled) {
    // A `serial` is not a type (DECISIONS 227): the column is an `integer`
    // whose default is `nextval(...)`, and the sequence that default needs is a
    // separate object with nowhere to live in this model. The column is carried
    // — it is exactly what the model says — and the sequence is named, because
    // a declaration pulled from here cannot recreate this table in an empty
    // database.
    if let Some(sequence) = raw
        .owned_sequence
        .as_ref()
        .filter(|sequence| held != Some(sequence.as_str()))
    {
        note(
            pulled,
            &parts.name,
            format!(
                "column `{}`.`{}` defaults from the sequence `{sequence}`, which it owns -- the \
                 shape `serial` creates. This model holds the default and has nowhere to put the \
                 sequence, so a declaration pulled from here does not create it, and a rebuild \
                 of this table can drop it before the default is applied again.",
                parts.name.shown(),
                raw.name
            ),
        );
    }

    // The other half of that: a default that uses a sequence the column does
    // **not** own. `pg_depend` records this one from the `pg_attrdef` row, not
    // from the sequence to the column, so the join that finds a `serial`'s
    // sequence cannot see it — and the difference matters more, not less: the
    // sequence is nobody's to recreate, and `nextval` resolves its argument as
    // a `regclass` at execution, so the table cannot even be created without
    // it.
    if let Some(sequences) = &raw.default_sequences {
        note(
            pulled,
            &parts.name,
            format!(
                "column `{}`.`{}` defaults from the sequence {sequences}, which it does not own. \
                 This model holds the default and plans no creation of the sequence before the \
                 table that calls it (a standalone sequence is declared where it can be held, \
                 #2721), so a declaration pulled from here creates a table whose default names \
                 an object that is not there -- and `nextval` resolves that name when the table \
                 is created, not when a row is inserted.",
                parts.name.shown(),
                raw.name
            ),
        );
    }
}

/// One column, and everything about it the model has nowhere to put.
/// The column's owned sequence as this model holds it, where the column is
/// the shape `serial` creates and nothing more (#1631, DEC-1631.1): its
/// default is `nextval` of the one sequence it owns, which no other default
/// uses except its partition copies (DEC-2217.1), in the table's schema,
/// `AS` the column's type, as logged as the table. A partition takes only
/// its own overrides above and never calls this column reader. Its bounds,
/// cache and cycling are held as options (#1921,
/// DEC-1921.1). Anything else is left as the default it is, with the
/// sequence named, because a declaration could not recreate it.
fn held_serial(
    raw: &RawColumn,
    parts: &Parts,
    ty: &pbps_model::ColumnType,
) -> Option<pbps_model::OwnedSequence> {
    let s = raw.serial.as_ref()?;
    let options = sequence_options(ty, s.increment, s.min, s.max, s.cycles, s.cache)?;
    let plain = s.exact
        && s.same_schema
        && s.same_type
        && s.same_persistence
        && s.users == 1
        && !raw.nullable
        && raw.identity.is_none()
        && raw.generated.is_none()
        && raw.default_sequences.is_none();
    plain.then(|| pbps_model::OwnedSequence {
        start: s.start,
        increment: s.increment,
        name: (s.name != crate::generated_name(&parts.name.name, Some(&raw.name), "seq"))
            .then(|| s.name.clone()),
        options,
    })
}

/// A sequence's bounds, cycle and cache as the model holds them (#1921,
/// DEC-1921.1): a bound that is the engine's default for the column's type
/// and the direction counted is `None`, and so is a cache of one. `None`
/// where the type has no integer range, which no numbering column has.
pub(crate) fn sequence_options(
    ty: &pbps_model::ColumnType,
    increment: i64,
    min: i64,
    max: i64,
    cycle: bool,
    cache: i64,
) -> Option<pbps_model::SequenceOptions> {
    let bounds = types::identity_seed_range(ty, increment)?;
    Some(pbps_model::SequenceOptions {
        min: (min != *bounds.start()).then_some(min),
        max: (max != *bounds.end()).then_some(max),
        cycle,
        cache: (cache != DEFAULT_SEQUENCE_CACHE).then_some(cache),
    })
}

fn column_storage(raw: &RawColumn, table: &TableName, pulled: &mut Pulled) {
    // Storage inherits from the type; compression inherits from the server
    // only when its catalog marker is empty, even if an explicit method equals
    // today's server default (DEC-2445.1).
    for (property, value) in [
        (
            "STORAGE",
            raw.storage.as_deref().map(|value| match value {
                "p" => "PLAIN",
                "e" => "EXTERNAL",
                "m" => "MAIN",
                "x" => "EXTENDED",
                other => other,
            }),
        ),
        (
            "COMPRESSION",
            raw.compression.as_deref().map(|value| match value {
                "p" => "pglz",
                "l" => "lz4",
                other => other,
            }),
        ),
    ] {
        if let Some(value) = value {
            note(
                pulled,
                table,
                format!(
                    "column `{}`.`{}` has {property} `{value}`, which the declarations do not hold",
                    table.shown(),
                    raw.name
                ),
            );
        }
    }
}

fn column(raw: &RawColumn, parts: &Parts, pulled: &mut Pulled) -> Column {
    let ty = match column_type(raw) {
        Ok(ty) => ty,
        Err(opaque) => {
            note(
                pulled,
                &parts.name,
                format!(
                    "column `{}`.`{}` has the type `{}`, which this dialect's catalogue cannot \
                     spell. It is read back as an opaque type, so a plan will not try to change \
                     it and drift on it cannot be seen (issue #130).",
                    parts.name.shown(),
                    raw.name,
                    raw.ty
                ),
            );
            opaque
        }
    };

    // **Measured**: a generated column's expression is stored in `pg_attrdef`,
    // the same place an ordinary default lives, so the columns query hands it
    // back through `default_expr`. Kept, it would read back as
    // `DEFAULT (id * 2)` — a value computed once at insert where the live
    // column is recomputed on every write, and a declaration that recreates
    // the table would silently produce the first.
    // A stored generated column with a readable expression is held
    // (DEC-1168.1). A virtual one computes on read, which a declaration of
    // `stored: true` would silently turn into stored data, and one whose
    // expression the catalog did not render cannot be recreated at all.
    let generated = match (raw.generated, &raw.default) {
        (None, _) => None,
        (Some('s'), Some(expression)) => Some(pbps_model::Generated {
            expression: expression.clone(),
            stored: true,
        }),
        (Some(kind), expression) => {
            note(
                pulled,
                &parts.name,
                format!(
                    "column `{}`.`{}` is a {} generated column, which this model does not hold. \
                     Its expression is `{}`, and it is **not** read back as a `default:` -- a \
                     default is computed once when a row is inserted, and this is recomputed on \
                     every {}.",
                    parts.name.shown(),
                    raw.name,
                    if kind == 'v' { "virtual" } else { "stored" },
                    expression.as_deref().unwrap_or("not readable"),
                    if kind == 'v' { "read" } else { "write" },
                ),
            );
            None
        }
    };

    let sequence = held_serial(raw, parts, &ty);
    sequence_limitations(
        raw,
        parts,
        sequence
            .is_some()
            .then(|| raw.serial.as_ref().map(|serial| serial.name.as_str()))
            .flatten(),
        pulled,
    );

    // A collation decides comparison, ordering and therefore which values a
    // unique key calls equal. Read back as an ordinary column, one collated
    // `"C"` compares equal to one that is not, and a recreated table accepts a
    // different set of values.
    if let Some(collation) = &raw.collation {
        note(
            pulled,
            &parts.name,
            format!(
                "column `{}`.`{}` is `COLLATE \"{collation}\"`, and this model holds only the \
                 type. Read back it is a column with the type's own collation, which orders and \
                 compares differently -- so a unique key over it accepts a different set of \
                 values.",
                parts.name.shown(),
                raw.name
            ),
        );
    }

    let identity = raw.identity.map(|id| {
        if !id.always {
            note(
                pulled,
                &parts.name,
                format!(
                    "column `{}`.`{}` is `GENERATED BY DEFAULT AS IDENTITY`, and this model holds \
                     only `GENERATED ALWAYS`. Read back it is indistinguishable from \
                     `GENERATED ALWAYS`, which is the one a plan would emit.",
                    parts.name.shown(),
                    raw.name
                ),
            );
        }
        // Its bounds, cycle and cache are held (#1921, DEC-1921.1), where
        // its sequence is the column's type, as the engine makes it. One
        // `ALTER SEQUENCE … AS` another type has bounds that type sets, and
        // a retune the engine would refuse within it; it is named, and reads
        // back with the engine's defaults, as before #1921 (#2013 review).
        let options = if id.same_type {
            sequence_options(&ty, id.increment, id.min, id.max, id.cycles, id.cache)
        } else {
            None
        };
        if options.is_none() {
            note(
                pulled,
                &parts.name,
                format!(
                    "column `{}`.`{}` is an identity whose sequence is not `AS` the column's \
                     type `{}`, which this model cannot hold. Its bounds, cycle and cache read \
                     back as the engine's defaults for the column's type.",
                    parts.name.shown(),
                    raw.name,
                    raw.ty
                ),
            );
        }
        Identity {
            seed: id.seed,
            increment: id.increment,
            options: options.unwrap_or_default(),
        }
    });

    // A generated expression and a default share pg_attrdef, but only the
    // former has attgenerated set. Classify that row before constructing the
    // exclusive model; unreadable generation was already named above.
    let default = raw
        .generated
        .is_none()
        .then(|| raw.default.clone())
        .flatten();
    // A `serial`'s default is its sequence's, held as the sequence: the shape
    // `held_serial` checks has no identity and no generation (#1631).
    let value_source = match (identity, generated, default) {
        (None, None, Some(_)) if let Some(sequence) = sequence => {
            pbps_model::ValueSource::Sequence(sequence)
        }
        (None, None, None) => pbps_model::ValueSource::None,
        (Some(identity), None, None) => pbps_model::ValueSource::Identity(identity),
        (None, Some(generated), None) => pbps_model::ValueSource::Generated(generated),
        (None, None, Some(default)) => pbps_model::ValueSource::Default(default),
        (Some(_), Some(_), _) | (Some(_), None, Some(_)) | (None, Some(_), Some(_)) => {
            note(
                pulled,
                &parts.name,
                format!(
                    "column `{}.{}` has conflicting value sources in the catalog; no source can be represented faithfully",
                    parts.name.shown(),
                    raw.name
                ),
            );
            pbps_model::ValueSource::None
        }
    };
    Column {
        ty,
        nullable: raw.nullable,
        value_source,
        description: None,
        deprecated: None,
        collation: None,
    }
}

/// Returns whether the constraint reached the pull. For a key constraint that
/// is what says its backing index is there; for the rest the answer is unused
/// and honest anyway.
/// `refused`, and every table of a partition tree one of whose tables is in
/// it or whose bound [`parse_bound`] cannot read, each named (#1170).
fn refuse_partition_trees(
    raw: &RawCatalog,
    mut refused: BTreeSet<i64>,
    pulled: &mut Pulled,
) -> BTreeSet<i64> {
    let root = |t: &RawTable| t.partition_of.as_ref().map_or(t.oid, |(parent, _)| *parent);
    let held: BTreeSet<i64> = raw.tables.iter().map(|t| t.oid).collect();
    let mut bad_roots: BTreeSet<i64> = BTreeSet::new();
    for t in &raw.tables {
        if t.partition_key.is_none() && t.partition_of.is_none() {
            continue;
        }
        let unreadable = t
            .partition_of
            .as_ref()
            .is_some_and(|(parent, bound)| !held.contains(parent) || parse_bound(bound).is_none());
        if unreadable || refused.contains(&t.oid) {
            bad_roots.insert(root(t));
        }
    }
    for t in &raw.tables {
        if (t.partition_key.is_some() || t.partition_of.is_some())
            && bad_roots.contains(&root(t))
            && refused.insert(t.oid)
        {
            note(
                pulled,
                &TableName::new(&t.schema, &t.name),
                "a table of a partition tree another of whose tables, or a bound, this reader \
                 cannot hold; the tree is read whole or not at all"
                    .to_owned(),
            );
        }
    }
    refused
}

/// A RANGE partition's bound as `pg_get_expr` deparses it: `DEFAULT`, or
/// `FOR VALUES FROM (…) TO (…)` with each datum `MINVALUE`, `MAXVALUE`, a
/// quoted literal or an unquoted one (a number). Measured on 16 and 18: the
/// engine prints a datum without a type, and unquoted, once its quotes are
/// taken off, it is the key type's `::text` under the canonical session.
/// `None` for anything else, which leaves the tree out rather than guessing.
pub(crate) fn parse_bound(text: &str) -> Option<pbps_model::PartitionBound> {
    if text == "DEFAULT" {
        return Some(pbps_model::PartitionBound::Default);
    }
    // LIST and HASH (#1632), as `pg_get_expr` deparses them: measured on 16
    // and 18, `FOR VALUES IN ('a', NULL)` in the order written, and `FOR
    // VALUES WITH (modulus 4, remainder 0)` in lower case.
    if let Some(rest) = text.strip_prefix("FOR VALUES IN (") {
        let (tokens, rest) = bound_tokens(rest)?;
        if !rest.is_empty() || tokens.is_empty() {
            return None;
        }
        let values = tokens
            .into_iter()
            .map(|token| match token {
                Token::Quoted(value) => Some(pbps_model::ListDatum::Value(value)),
                Token::Word(word) if word == "NULL" => Some(pbps_model::ListDatum::Null),
                // Measured: a boolean unquoted, a number quoted or not.
                Token::Word(word)
                    if matches!(word.as_str(), "true" | "false")
                        || (plain_word(&word)
                            && word
                                .chars()
                                .all(|c| c.is_ascii_digit() || matches!(c, '.' | '-' | '+'))) =>
                {
                    Some(pbps_model::ListDatum::Value(word))
                }
                Token::Word(_) => None,
            })
            .collect::<Option<std::collections::BTreeSet<_>>>()?;
        return Some(pbps_model::PartitionBound::List { values });
    }
    if let Some(rest) = text.strip_prefix("FOR VALUES WITH (modulus ") {
        let (modulus, rest) = rest.split_once(", remainder ")?;
        let remainder = rest.strip_suffix(')')?;
        return Some(pbps_model::PartitionBound::Hash {
            modulus: modulus.parse().ok()?,
            remainder: remainder.parse().ok()?,
        });
    }
    let rest = text.strip_prefix("FOR VALUES FROM (")?;
    let (from, rest) = bound_list(rest)?;
    let rest = rest.strip_prefix(" TO (")?;
    let (to, rest) = bound_list(rest)?;
    if !rest.is_empty() || from.is_empty() || from.len() != to.len() {
        return None;
    }
    Some(pbps_model::PartitionBound::Range { from, to })
}

/// One datum of a bound as `pg_get_expr` writes it: a quoted value, its
/// quotes undone, or an unquoted word (a number, `MINVALUE`, `NULL`).
enum Token {
    Quoted(String),
    Word(String),
}

/// An unquoted word that is a value: a number as the engine prints one.
fn plain_word(word: &str) -> bool {
    !word.is_empty()
        && word
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+'))
}

/// A range's datums up to the `)` closing the list, and the text after it.
fn bound_list(text: &str) -> Option<(Vec<pbps_model::BoundDatum>, &str)> {
    let (tokens, rest) = bound_tokens(text)?;
    let data = tokens
        .into_iter()
        .map(|token| match token {
            // A text key's value spelled like an unbounded end: a
            // declaration reads the word as the end, so the tree would be
            // rebuilt with a different partition.
            Token::Quoted(value)
                if value.eq_ignore_ascii_case("minvalue")
                    || value.eq_ignore_ascii_case("maxvalue") =>
            {
                None
            }
            Token::Quoted(value) => Some(pbps_model::BoundDatum::Value(value)),
            Token::Word(word) if word == "MINVALUE" => Some(pbps_model::BoundDatum::MinValue),
            Token::Word(word) if word == "MAXVALUE" => Some(pbps_model::BoundDatum::MaxValue),
            Token::Word(word) if plain_word(&word) => Some(pbps_model::BoundDatum::Value(word)),
            Token::Word(_) => None,
        })
        .collect::<Option<Vec<_>>>()?;
    Some((data, rest))
}

/// The tokens up to the `)` closing the list, and the text after it.
fn bound_tokens(text: &str) -> Option<(Vec<Token>, &str)> {
    let mut out = Vec::new();
    let mut chars = text.char_indices().peekable();
    loop {
        let token = match chars.peek()? {
            (_, '\'') => {
                chars.next();
                let mut value = String::new();
                loop {
                    match chars.next()? {
                        (_, '\'') if chars.peek().is_some_and(|(_, c)| *c == '\'') => {
                            chars.next();
                            value.push('\'');
                        }
                        (_, '\'') => break,
                        (_, c) => value.push(c),
                    }
                }
                Token::Quoted(value)
            }
            (start, _) => {
                let start = *start;
                let mut end = start;
                while let Some((i, c)) = chars.peek() {
                    if matches!(c, ',' | ')') {
                        break;
                    }
                    end = *i + c.len_utf8();
                    chars.next();
                }
                Token::Word(text[start..end].to_owned())
            }
        };
        out.push(token);
        match chars.next()? {
            (_, ')') => {
                let at = chars.peek().map_or(text.len(), |(i, _)| *i);
                return Some((out, &text[at..]));
            }
            (i, ',') if text[i + 1..].starts_with(' ') => {
                chars.next();
            }
            _ => return None,
        }
    }
}

fn add_constraint(
    raw: &RawConstraint,
    parts: &Parts,
    lookups: &Lookups,
    table: &mut Table,
    pulled: &mut Pulled,
) -> bool {
    match raw.kind {
        // PostgreSQL 18 gives every NOT NULL a `pg_constraint` row. The column
        // already carries it, and a reader that let this fall through to the
        // check arm would report one phantom check per NOT NULL column.
        'n' => false,

        // `NOT ENFORCED` is not `NOT VALID`, and the difference is the whole
        // constraint: a `NOT VALID` one still checks every new row, while this
        // one checks nothing and never will. Carried as an ordinary constraint
        // it would be recreated as one that enforces, and the rebuilt schema
        // would start refusing writes the live database accepts.
        'p' | 'u' | 'f' | 'c' | 'x' if !raw.enforced => {
            note(
                pulled,
                &parts.name,
                format!(
                    "constraint `{}` on `{}` is `NOT ENFORCED`: the engine records it and checks \
                     nothing against it, ever. This model has no word for that -- read back it is \
                     an ordinary constraint, which a plan would recreate as one that enforces -- \
                     so it is left out. Its definition is `{}`.",
                    raw.name.shown(),
                    parts.name.shown(),
                    raw.definition
                ),
            );
            false
        }

        // `NO INHERIT` is a check that stops at this table. Read back as an
        // ordinary one it would be recreated as a check the children have too,
        // which refuses rows they accept today. Found by sweeping for the
        // shape `conenforced` has: a flag beside an unchanged `contype`.
        'c' if raw.no_inherit => {
            note(
                pulled,
                &parts.name,
                format!(
                    "check constraint `{}` on `{}` is `NO INHERIT`: it holds for this table's own \
                     rows and for no table that inherits from it. This model holds only the \
                     expression, so it is left out rather than read back as a check a plan would \
                     recreate on the children too. Its definition is `{}`.",
                    raw.name.shown(),
                    parts.name.shown(),
                    raw.definition
                ),
            );
            false
        }

        // A foreign key is not a fact in `pg_constraint`, it is triggers. A
        // superuser's `DISABLE TRIGGER ALL` stops them and leaves the row
        // saying `convalidated` and `conenforced` — so the pull would report
        // referential integrity that is not being applied, and writes may
        // already have left orphans behind it.
        'p' | 'u' | 'f' | 'c' | 'x' if raw.triggers_not_ordinary => {
            note(
                pulled,
                &parts.name,
                format!(
                    "constraint `{}` on `{}` is implemented by triggers that are not in the \
                     ordinary enable mode -- `DISABLE TRIGGER` and the replica modes both land \
                     here -- while the catalog still calls the constraint validated and enforced. \
                     This model holds only the constraint, so it is left out rather than read \
                     back as one whose checks are running. Its definition is `{}`.",
                    raw.name.shown(),
                    parts.name.shown(),
                    raw.definition
                ),
            );
            false
        }

        // A temporal key keeps the `contype` of an ordinary one, so nothing but
        // `conperiod` tells them apart. `WITHOUT OVERLAPS` makes uniqueness a
        // question about ranges rather than values, and `PERIOD` makes a
        // foreign key ask whether the referencing row's range is *covered*.
        'p' | 'u' | 'f' | 'c' | 'x' if raw.period => {
            note(
                pulled,
                &parts.name,
                format!(
                    "constraint `{}` on `{}` is temporal -- `WITHOUT OVERLAPS` on a key, `PERIOD` \
                     on a foreign key -- and it carries the `contype` of an ordinary one. What it \
                     asks is about ranges, not values, and this model holds only the columns, so \
                     it is left out rather than read back as the constraint it is not. Its \
                     definition is `{}`.",
                    raw.name.shown(),
                    parts.name.shown(),
                    raw.definition
                ),
            );
            false
        }

        // A key whose check can be put off is a different key, and the model
        // holds neither word. Named on every kind that can carry it, before
        // the kind's own arm decides what to do with the rest of it.
        // A key constraint whose backing index carries an `INCLUDE` payload.
        // `PrimaryKey` and `UniqueConstraint` hold their key columns and
        // nothing else, so the payload cannot be read back — and it is the
        // reason the index exists in the shape it does.
        'p' | 'u'
            if raw
                .index_oid
                .is_some_and(|oid| lookups.covering.contains(&oid)) =>
        {
            note(
                pulled,
                &parts.name,
                format!(
                    "constraint `{}` on `{}` is enforced by an index with an `INCLUDE` payload, \
                     and this model holds a key constraint's key columns and nothing else. Read \
                     back it is the same constraint over a narrower index, so it is left out \
                     rather than read back as one that covers less than it does.",
                    raw.name.shown(),
                    parts.name.shown()
                ),
            );
            false
        }

        // A unique key whose index admits more than one null key is a
        // different key, and the model holds only "unique".
        'p' | 'u'
            if raw
                .index_oid
                .is_some_and(|oid| lookups.nulls_not_distinct.contains(&oid)) =>
        {
            note(
                pulled,
                &parts.name,
                format!(
                    "constraint `{}` on `{}` is enforced by a `NULLS NOT DISTINCT` index, so it \
                     admits at most one null key where an ordinary unique constraint admits any \
                     number. This model holds only `unique`, so the constraint is left out \
                     rather than read back as the weaker one it is not.",
                    raw.name.shown(),
                    parts.name.shown()
                ),
            );
            false
        }

        'p' | 'u' | 'f' if raw.deferrable => {
            note(
                pulled,
                &parts.name,
                format!(
                    "constraint `{}` on `{}` is `DEFERRABLE{}`, and this model holds neither \
                     word. Read back as an ordinary constraint it compares equal to one that is \
                     checked immediately -- so a transaction that relies on `SET CONSTRAINTS`, or \
                     on rows that violate it in the middle of one, would break with no plan \
                     saying anything had changed. Its definition is `{}`.",
                    raw.name.shown(),
                    parts.name.shown(),
                    if raw.deferred {
                        " INITIALLY DEFERRED"
                    } else {
                        ""
                    },
                    raw.definition
                ),
            );
            false
        }

        'p' => match parts.names(&raw.columns) {
            Ok(columns) => {
                table.primary_key = Some(PrimaryKey {
                    name: Some(raw.name.clone()),
                    columns,
                    storage_parameters: Default::default(),
                    filegroup: None,
                });
                true
            }
            Err(attnum) => {
                unresolved(pulled, parts, "primary key", &raw.name, attnum);
                false
            }
        },

        'u' => match parts.names(&raw.columns) {
            Ok(columns) => {
                table.unique.insert(
                    raw.name.clone(),
                    UniqueConstraint {
                        columns,
                        storage_parameters: Default::default(),
                        filegroup: None,
                    },
                );
                true
            }
            Err(attnum) => {
                unresolved(pulled, parts, "unique constraint", &raw.name, attnum);
                false
            }
        },

        'c' => {
            // A fact about the rows already there, so it is carried, not
            // refused (DECISIONS 251): the check compares equal to its
            // declaration, as a domain's does (DEC-1635.8), and the reader is
            // told how to validate it. Refusing would leave a project whose
            // routine change was put back `NOT VALID` (#2563 slice 3), or a
            // table a person checked `NOT VALID` on purpose, with no plan at
            // all. A warning, not a limitation, for that reason.
            if !raw.validated {
                // SQL for a person to run, so each name is quoted, not shown.
                let check = raw.name.raw();
                // Spelled to run as printed and to print inertly (#3383
                // review).
                let remedy = crate::quote_shown(parts.name.schema.as_str())
                    .and_then(|schema| {
                        Ok(format!(
                            "ALTER TABLE {schema}.{} VALIDATE CONSTRAINT {};",
                            crate::quote_shown(parts.name.name.as_str())?,
                            crate::quote_shown(check)?
                        ))
                    })
                    .map_or_else(
                        |_| String::new(),
                        |sql| format!(" Run `{sql}` to validate them."),
                    );
                pulled.warnings.push(format!(
                    "check constraint `{}` on `{}` is `NOT VALID`: it holds for new rows and \
                     has never been checked against the rows already there. This model holds \
                     only the expression, so it compares equal to its declaration.{remedy}",
                    raw.name.shown(),
                    parts.name.shown()
                ));
            }
            // `pg_get_constraintdef` returns the whole clause — measured,
            // `CHECK ((id > 0))` — and `CheckConstraint::expression` is the
            // inside of it, which every emitter wraps. Stored whole it would
            // emit `CHECK (CHECK ((id > 0)))`, and no declaration a person
            // would write could ever converge with it.
            let Some(expression) = raw.expression.clone() else {
                note(
                    pulled,
                    &parts.name,
                    format!(
                        "check constraint `{}` on `{}` has no readable expression, so it is left \
                         out. Its definition is `{}`.",
                        raw.name.shown(),
                        parts.name.shown(),
                        raw.definition
                    ),
                );
                return false;
            };
            table.checks.insert(
                raw.name.clone(),
                // Verbatim, including the parentheses and casts the engine
                // welded on.
                CheckConstraint { expression },
            );
            false
        }

        'f' => add_foreign_key(raw, parts, lookups, table, pulled),

        'x' => add_exclusion(raw, parts, lookups, table, pulled),

        other => note_false(
            pulled,
            &parts.name,
            format!(
                "constraint `{}` on `{}` is of kind `{other}`, which this dialect does not read. \
                 Its definition is `{}`.",
                raw.name.shown(),
                parts.name.shown(),
                raw.definition
            ),
        ),
    }
}

/// An exclusion constraint, from its constraint row and the index row its
/// `conindid` names (DEC-2448.3). Every doubt leaves the constraint out and
/// names it: a constraint read with an operator missing, a key left out or a
/// timing it cannot say is a weaker guarantee than the one the database gives.
fn add_exclusion(
    raw: &RawConstraint,
    parts: &Parts,
    lookups: &Lookups,
    table: &mut Table,
    pulled: &mut Pulled,
) -> bool {
    let left_out = |pulled: &mut Pulled, why: String| {
        note(
            pulled,
            &parts.name,
            format!(
                "exclusion constraint `{}` on `{}` {why}. It is left out of the pull, so a plan \
                 cannot see it and `verify` cannot report a change to it. Its definition is \
                 `{}`.",
                raw.name.shown(),
                parts.name.shown(),
                raw.definition
            ),
        );
        false
    };
    let Some(index) = raw.index_oid.and_then(|oid| lookups.indexes.get(&oid)) else {
        return left_out(pulled, "names no backing index this pull read".to_owned());
    };
    if !raw.validated || !index.exclusion {
        return left_out(
            pulled,
            "is not a validated exclusion constraint of its index".to_owned(),
        );
    }
    let Some(read) = read_index(index, parts, table, pulled) else {
        // `read_index` has said why.
        return false;
    };
    if !read.method.policy().exclusion {
        return left_out(
            pulled,
            format!("is built with the `{}` method", read.method.as_str()),
        );
    }
    // One operator per key, and none of the payload's.
    let keys = read.columns.len();
    if raw.exclusion_op_count != keys
        || raw.exclusion_op_names.len() != keys
        || raw.exclusion_op_schemas.len() != keys
        || raw.exclusion_op_extensions.len() != keys
    {
        return left_out(
            pulled,
            format!(
                "has {} operator(s) for {keys} key(s); read back with one missing it would be a \
                 weaker constraint",
                raw.exclusion_op_count
            ),
        );
    }
    let mut excluded = Vec::with_capacity(keys);
    for (((schema, name), owner), key) in raw
        .exclusion_op_schemas
        .iter()
        .zip(&raw.exclusion_op_names)
        .zip(&raw.exclusion_op_extensions)
        .zip(read.columns)
    {
        // `pg_catalog` is the engine's own. Any other operator is held when a
        // package this project manages owns it (its `e` edge, never its name) and
        // it stands in that package's schema (DEC-2447.14).
        let managed = pulled
            .schema
            .extensions
            .iter()
            .any(|(package, e)| package.raw() == owner.as_str() && e.schema == *schema);
        let held = if schema == "pg_catalog" || (!owner.is_empty() && managed) {
            pbps_model::OperatorRef::in_schema(schema, name)
        } else {
            None
        };
        let Some(operator) = held else {
            let why = if owner.is_empty() {
                "which no package owns".to_owned()
            } else {
                format!(
                    "which the extension `{0}` provides; this project does not manage it in \
                     schema `{1}`. Opt it in with `pbps pull --extension {0}` and record it \
                     with `pbps baseline`",
                    pbps_model::escape::Escaped(owner),
                    pbps_model::escape::Escaped(schema)
                )
            };
            return left_out(
                pulled,
                format!(
                    "excludes with the operator `{}.{}`, {why}",
                    pbps_model::escape::Escaped(schema),
                    pbps_model::escape::Escaped(name)
                ),
            );
        };
        if !owner.is_empty()
            && let Some((package, _)) = pulled
                .schema
                .extensions
                .iter()
                .find(|(package, _)| package.raw() == owner.as_str())
        {
            let package = package.clone();
            pulled
                .provided_classes
                .entry((parts.name.clone(), raw.name.clone()))
                .or_default()
                .insert(package);
        }
        excluded.push(pbps_model::ExclusionKey { key, operator });
    }
    let timing = match (raw.deferrable, raw.deferred) {
        (false, false) => pbps_model::ExclusionTiming::Immediate,
        (true, false) => pbps_model::ExclusionTiming::DeferrableImmediate,
        (true, true) => pbps_model::ExclusionTiming::DeferrableDeferred,
        (false, true) => {
            return left_out(
                pulled,
                "is `INITIALLY DEFERRED` without being deferrable".to_owned(),
            );
        }
    };
    table.exclude.insert(
        raw.name.clone(),
        pbps_model::ExclusionConstraint {
            method: read.method,
            keys: excluded,
            include: read.include,
            filter: read.filter,
            storage_parameters: Default::default(),
            timing,
        },
    );
    true
}

fn add_foreign_key(
    raw: &RawConstraint,
    parts: &Parts,
    lookups: &Lookups,
    table: &mut Table,
    pulled: &mut Pulled,
) -> bool {
    // A foreign key is enforced against a uniqueness on the referenced table,
    // and `conindid` says which index that is. If it did not reach the pull —
    // the key constraint enforcing it has an `INCLUDE` payload, or is `NULLS
    // NOT DISTINCT`, or any of the other reasons this file leaves one out —
    // then the schema described here cannot be built: adding this key back
    // would fail for want of a uniqueness nothing mentions.
    if raw
        .index_oid
        .is_some_and(|oid| !lookups.surviving_indexes.contains(&oid))
    {
        note(
            pulled,
            &parts.name,
            format!(
                "foreign key `{}` on `{}` is enforced against a uniqueness on the referenced \
                 table that this pull left out, so it is left out too -- read back it would be a \
                 key with nothing to point at, and recreating this schema would fail on it. Its \
                 definition is `{}`.",
                raw.name.shown(),
                parts.name.shown(),
                raw.definition
            ),
        );
        return false;
    }
    // The same rule the check arm applies, and for the same reason: a key
    // added `NOT VALID` holds for new rows and has never been checked against
    // the rows already there. Read back as an ordinary key it compares equal to
    // one that has, and recreating it validates every existing row — which can
    // fail on data the live key legally tolerates.
    if !raw.validated {
        note(
            pulled,
            &parts.name,
            format!(
                "foreign key `{}` on `{}` is `NOT VALID`: rows already there have never been \
                 checked against it, and this model holds only the key. Read back it is an \
                 ordinary foreign key, which is one that would be validated on being recreated.",
                raw.name.shown(),
                parts.name.shown()
            ),
        );
    }

    let Some(references_table) = raw
        .ref_table
        .and_then(|oid| lookups.tables.get(&oid))
        .cloned()
    else {
        note(
            pulled,
            &parts.name,
            format!(
                "foreign key `{}` on `{}` references a table this pull did not read, so it is \
                 left out. Its definition is `{}`.",
                raw.name.shown(),
                parts.name.shown(),
                raw.definition
            ),
        );
        return false;
    };

    // `ON DELETE SET NULL (a)` nulls one column; the model's `SetNull` nulls
    // every referencing column. Read back as the ordinary form, recreating the
    // key turns a targeted write into a wholesale one.
    if !raw.delete_set_columns.is_empty() {
        note(
            pulled,
            &parts.name,
            format!(
                "foreign key `{}` on `{}` names the columns its `ON DELETE SET` action touches, \
                 and this model holds only the action. Read back it would null or default every \
                 referencing column instead of the named ones, so it is left out. Its definition \
                 is `{}`.",
                raw.name.shown(),
                parts.name.shown(),
                raw.definition
            ),
        );
        return false;
    }

    // MATCH SIMPLE is the default and the only one this model can mean.
    // MATCH FULL refuses a row whose referencing columns are partly null,
    // which MATCH SIMPLE accepts — so a composite key read back as an ordinary
    // one is a constraint that has quietly stopped rejecting those rows.
    if raw.match_type != 's' {
        note(
            pulled,
            &parts.name,
            format!(
                "foreign key `{}` on `{}` is `MATCH {}`, and this model holds only the default \
                 `MATCH SIMPLE`. The difference decides what happens to a row whose referencing \
                 columns are partly null -- accepted by SIMPLE, refused by FULL -- so the key is \
                 left out rather than read back as the one it is not.",
                raw.name.shown(),
                parts.name.shown(),
                match raw.match_type {
                    'f' => "FULL",
                    'p' => "PARTIAL",
                    other => {
                        unknown_match(pulled, parts, &raw.name, other);
                        return false;
                    }
                }
            ),
        );
        return false;
    }

    let Ok(columns) = parts.names(&raw.columns) else {
        unresolved(
            pulled,
            parts,
            "foreign key",
            &raw.name,
            *raw.columns.last().unwrap_or(&0),
        );
        return false;
    };

    // The referenced columns are attnums **on the other table**, resolved
    // against that table's own columns.
    let references_columns = match reference_columns(raw, &lookups.columns) {
        Some(names) => names,
        None => {
            note(
                pulled,
                &parts.name,
                format!(
                    "foreign key `{}` on `{}` names columns on `{references_table}` that this \
                     pull cannot resolve, so it is left out. Its definition is `{}`.",
                    raw.name.shown(),
                    parts.name.shown(),
                    raw.definition,
                    references_table = references_table.shown()
                ),
            );
            return false;
        }
    };

    let (Some(on_delete), Some(on_update)) = (
        referential_action(raw.on_delete),
        referential_action(raw.on_update),
    ) else {
        note(
            pulled,
            &parts.name,
            format!(
                "foreign key `{}` on `{}` is `ON DELETE {}` `ON UPDATE {}`, an action this \
                 model does not know, so the key is left out rather than read back as an action \
                 it is not.",
                raw.name.shown(),
                parts.name.shown(),
                action_name(raw.on_delete),
                action_name(raw.on_update)
            ),
        );
        return false;
    };

    table.foreign_keys.insert(
        raw.name.clone(),
        ForeignKey {
            columns,
            references_table,
            references_columns,
            on_delete,
            on_update,
        },
    );
    true
}

/// The referenced columns of a foreign key.
///
/// `confkey` holds attnums on the **referenced** table, which the constrained
/// table's map cannot answer for. A first version read them out of
/// `pg_get_constraintdef` instead, on the grounds that a second catalog join
/// would put the answer where no test can reach it. Measured, that parse is
/// wrong on a legal name: `FOREIGN KEY (x, y) REFERENCES q(x, "a)b")` stops
/// inside the quoted identifier, yields two items, passes a count check against
/// `confkey`, and records the column `"a`. The columns of every table in the
/// pull are already here, so they answer it instead — no parse, and no second
/// query either (DECISIONS 252, superseding 249).
fn reference_columns(
    raw: &RawConstraint,
    by_table_and_attnum: &HashMap<(i64, i32), &str>,
) -> Option<Vec<pbps_model::ColumnName>> {
    let table = raw.ref_table?;
    raw.ref_columns
        .iter()
        .map(|attnum| {
            by_table_and_attnum
                .get(&(table, *attnum))
                .map(|name| (*name).into())
        })
        .collect()
}

/// A match type this engine has and this code has never seen.
fn unknown_match(
    pulled: &mut Pulled,
    parts: &Parts,
    name: &pbps_model::ObjectLocalName,
    kind: char,
) {
    note(
        pulled,
        &parts.name,
        format!(
            "foreign key `{name}` on `{}` has the match type `{kind}`, which this dialect does \
             not know. It is left out rather than read back as the default one.",
            parts.name.shown(),
            name = name.shown()
        ),
    );
}

/// Returns whether the index reached the pull, which is what tells a foreign
/// key whether the uniqueness it is enforced against is there.
fn add_index(raw: &RawIndex, parts: &Parts, table: &mut Table, pulled: &mut Pulled) -> bool {
    if raw.exclusion {
        note(
            pulled,
            &parts.name,
            format!(
                "index `{}` on `{}` enforces an exclusion constraint, which this model does not \
                 hold.",
                raw.name.shown(),
                parts.name.shown()
            ),
        );
        return false;
    }
    match read_index(raw, parts, table, pulled) {
        Some(index) => {
            table.indexes.insert(raw.name.clone(), index);
            true
        }
        None => false,
    }
}

/// An index row as the model holds it, or `None` after naming why it is left
/// out. The reading an index and an exclusion constraint's backing index have
/// in common: the method, each key with its class and collation, the payload
/// and the predicate (DEC-2448.3).
fn read_index(raw: &RawIndex, parts: &Parts, table: &Table, pulled: &mut Pulled) -> Option<Index> {
    let Some(method) = IndexMethod::from_am_name(&raw.method) else {
        let mut words: Vec<String> = IndexMethod::ALL
            .iter()
            .map(|m| format!("`{}`", m.as_str()))
            .collect();
        let last = words.pop().unwrap_or_default();
        let held = if words.is_empty() {
            last
        } else {
            format!("{} and {last}", words.join(", "))
        };
        note(
            pulled,
            &parts.name,
            format!(
                "index `{}` on `{}` uses the `{}` method, and this model holds only {held}. \
                 It is left out of the pull, so a plan cannot see it.",
                raw.name.shown(),
                parts.name.shown(),
                raw.method,
            ),
        );
        return None;
    };
    // A failed `CREATE INDEX CONCURRENTLY` leaves a row behind that the
    // planner will not use. Read back as an index, a declaration of the same
    // shape compares clean — and the index the operator believes they have
    // does not exist.
    if !raw.valid {
        note(
            pulled,
            &parts.name,
            format!(
                "index `{}` on `{}` is `indisvalid = false`: the engine keeps the row and the \
                 planner does not use it, which is what a `CREATE INDEX CONCURRENTLY` that \
                 failed leaves behind. It is left out of the pull, so a declaration of the same \
                 shape reads as an index that is missing rather than one that is present.",
                raw.name.shown(),
                parts.name.shown()
            ),
        );
        return None;
    }
    if raw.nulls_not_distinct {
        note(
            pulled,
            &parts.name,
            format!(
                "index `{}` on `{}` is `NULLS NOT DISTINCT`, so it admits at most one null key \
                 where an ordinary unique index admits any number. This model holds only \
                 `unique:`, so the index is left out rather than read back as the weaker one it \
                 is not.",
                raw.name.shown(),
                parts.name.shown()
            ),
        );
        return None;
    }
    let key_count = raw.key_count.min(raw.columns.len());
    let (key_attnums, included) = raw.columns.split_at(key_count);
    let Ok(include) = parts.names(included) else {
        unresolved(
            pulled,
            parts,
            "index",
            &raw.name,
            *raw.columns.last().unwrap_or(&0),
        );
        return None;
    };
    // A key is a column where `indkey` holds its attnum and an expression
    // where it holds `0`, whose text the catalog renders by position. An
    // expression the catalog did not render is left out and named, never read
    // as an empty one (DEC-1169.2).
    let mut keys = Vec::with_capacity(key_attnums.len());
    for (position, attnum) in key_attnums.iter().enumerate() {
        if *attnum == 0 {
            // A B-tree key may be an expression (DEC-1169.2); GIN is held only over
            // `jsonb` columns (DEC-1169.1), or over an expression under a class a
            // package provides (DEC-2447.14). The method's policy says which, and
            // the declaration asks the same question.
            let provider = raw
                .key_classes
                .get(position)
                .is_some_and(|c| crate::index_policy::provider_class_text(method.policy(), c));
            if !crate::index_policy::holds_expression_key(method.policy(), provider) {
                note(
                    pulled,
                    &parts.name,
                    format!(
                        "index `{}` on `{}` is a {} index over an expression, which this model \
                         does not hold. It is left out of the pull, so a plan cannot see it.",
                        raw.name.shown(),
                        parts.name.shown(),
                        method.as_str().to_ascii_uppercase(),
                    ),
                );
                return None;
            }
            let Some(text) = raw.key_texts.get(position).filter(|t| !t.is_empty()) else {
                note(
                    pulled,
                    &parts.name,
                    format!(
                        "index `{}` on `{}`: the catalog did not render its expression key at \
                         position {}, so the index is left out rather than read without it.",
                        raw.name.shown(),
                        parts.name.shown(),
                        position + 1
                    ),
                );
                return None;
            };
            keys.push(pbps_model::IndexKey::Expression(text.clone()));
        } else {
            match parts.names(&[*attnum]) {
                Ok(mut name) => keys.push(pbps_model::IndexKey::Column(name.remove(0))),
                Err(missing) => {
                    unresolved(pulled, parts, "index", &raw.name, missing);
                    return None;
                }
            }
        }
    }

    // Bit 0 is DESC and bit 1 is NULLS FIRST, and the model holds only the
    // first. A default `DESC` implies `NULLS FIRST` and a default `ASC` implies
    // `NULLS LAST`, so only the two crossed spellings are a difference — those
    // are reported rather than dropped.
    let mut columns = Vec::with_capacity(keys.len());
    for (position, key) in keys.into_iter().enumerate() {
        let name = key.text().to_owned();
        let option = raw.options.get(position).copied().unwrap_or(0);
        let descending = option & 1 == 1;
        let nulls_first = option & 2 == 2;
        if nulls_first != descending {
            note(
                pulled,
                &parts.name,
                format!(
                    "index `{}` on `{}` orders `{name}` `{}` `NULLS {}`, and this model holds \
                     only the direction. Read back it is the default ordering for that \
                     direction, which puts the nulls at the other end.",
                    raw.name.shown(),
                    parts.name.shown(),
                    if descending { "DESC" } else { "ASC" },
                    if nulls_first { "FIRST" } else { "LAST" },
                ),
            );
        }
        let (opclass, opclass_parameters) =
            key_class(raw, parts, table, method, position, &key, pulled)?;
        let collation = key_collation(raw, parts, &key, position, pulled)?;
        columns.push(IndexColumn {
            key,
            descending,
            opclass,
            collation,
            opclass_parameters,
        });
    }

    Some(Index {
        columns,
        include,
        unique: raw.unique,
        // Verbatim: see this module's own documentation.
        filter: raw.filter.clone(),
        method,
        storage_parameters: Default::default(),
        filegroup: None,
    })
}

/// A key's collation as the model holds it: the bare name of a `pg_catalog`
/// collation of a column key, `Some(None)` where it is the column's own, or
/// `None` after naming why the index is left out (DEC-2448.2).
///
/// An index under a collation the model cannot hold, read back as an ordinary
/// one, compares different values equal, so it is left out and named, never
/// read as the column's own. An expression key is left out too: its collation
/// is inferred from the expression and the catalog does not say which was
/// written.
fn key_collation(
    raw: &RawIndex,
    parts: &Parts,
    key: &pbps_model::IndexKey,
    position: usize,
    pulled: &mut Pulled,
) -> Option<Option<String>> {
    // An empty entry is the column's own; a missing one is a key the query did
    // not describe, which is not the same thing.
    let Some(collation) = raw.key_collations.get(position) else {
        note(
            pulled,
            &parts.name,
            format!(
                "index `{}` on `{}`: the catalog did not say which collation orders `{}`, so the \
                 index is left out rather than read as the column's own.",
                raw.name.shown(),
                parts.name.shown(),
                pbps_model::escape::Escaped(key.text())
            ),
        );
        return None;
    };
    if collation.is_empty() {
        return Some(None);
    }
    let held = key
        .column()
        .and_then(|_| collation.strip_prefix("pg_catalog."))
        .filter(|name| *name != "default");
    let Some(name) = held else {
        let why = if key.column().is_none() {
            "an expression key under a collation other than the database default, which the \
             catalog does not tell from the expression's own"
        } else {
            "a column key under a collation this model does not hold (only a `pg_catalog` \
             collation other than `default`)"
        };
        note(
            pulled,
            &parts.name,
            format!(
                "index `{}` on `{}` orders `{}` by `{}`: {why}. Read back it is an ordinary \
                 index, which compares different values equal, so it is left out.",
                raw.name.shown(),
                parts.name.shown(),
                pbps_model::escape::Escaped(key.text()),
                pbps_model::escape::Escaped(collation)
            ),
        );
        return None;
    };
    Some(Some(name.to_owned()))
}

/// A pulled key's operator class and its parameters (DEC-2449.2).
type KeyClass = (Option<OpClassRef>, BTreeMap<String, String>);

/// The `name=value` entries of a key's `attoptions`, which the catalog renders as
/// a text array (`{values_per_range=16}`, an element with a space or a comma
/// quoted), or `None` for text that is not one. An empty string is no options.
fn attoption_entries(text: &str) -> Option<Vec<(String, String)>> {
    if text.is_empty() {
        return Some(Vec::new());
    }
    let inner = text.strip_prefix('{')?.strip_suffix('}')?;
    let (mut entries, mut current) = (Vec::new(), String::new());
    let (mut quoted, mut escaped) = (false, false);
    for c in inner.chars() {
        match (c, quoted, escaped) {
            (_, true, true) => {
                current.push(c);
                escaped = false;
            }
            ('\\', true, false) => escaped = true,
            ('"', _, false) => quoted = !quoted,
            (',', false, false) => entries.push(std::mem::take(&mut current)),
            _ => current.push(c),
        }
    }
    if quoted || escaped {
        return None;
    }
    entries.push(current);
    let mut options = Vec::new();
    for entry in entries {
        let (name, value) = entry.split_once('=')?;
        if name.is_empty() || options.iter().any(|(n, _): &(String, String)| n == name) {
            return None;
        }
        options.push((name.to_owned(), value.to_owned()));
    }
    Some(options)
}

/// A key's operator class as the model holds it, or `None` after naming why
/// the index is left out (DEC-1169.1).
///
/// A B-tree holds only each type's default class: `text_pattern_ops` answers
/// different queries, and read back as an ordinary index it would compare
/// clean against one it is not. GIN holds `jsonb` keys under `jsonb_ops`, the
/// default and so no class at all, or `jsonb_path_ops`, and only the engine's
/// own: a class of that name in another schema is another class. Which of
/// these a method holds is its row in the policy table, read through
/// [`crate::index_policy`] as a declaration is (DEC-2448.1).
fn key_class(
    raw: &RawIndex,
    parts: &Parts,
    table: &Table,
    method: IndexMethod,
    position: usize,
    key: &pbps_model::IndexKey,
    pulled: &mut Pulled,
) -> Option<KeyClass> {
    use crate::index_policy::{
        ClassProblem, class_problem, expression_class_problem, holds_key_type, key_scope,
        key_type_of, offered,
    };
    let column = key.text();
    // An empty entry is the default class; a missing one is a key the query
    // did not describe, which is not the same thing.
    let Some(class) = raw.key_classes.get(position) else {
        note(
            pulled,
            &parts.name,
            format!(
                "index `{}` on `{}`: the catalog did not say which operator class orders \
                 `{column}`, so the index is left out rather than read as the default.",
                raw.name.shown(),
                parts.name.shown()
            ),
        );
        return None;
    };
    let left_out = |pulled: &mut Pulled, why: String| {
        note(
            pulled,
            &parts.name,
            format!(
                "index `{}` on `{}` {why}. Read back without it, it would be an ordinary index \
                 that answers different queries, so it is left out.",
                raw.name.shown(),
                parts.name.shown()
            ),
        );
    };
    // Operator class parameters (`int4_bloom_ops (false_positive_rate=0.02)`) are
    // stored per index column, in `attoptions`, and read apart from the index's own
    // storage options. A key whose parameters are not read would come back as the
    // plain class, a different index, so an unreadable entry leaves the index out
    // and named, whatever its class (DEC-2449.2).
    let options = match raw.key_options.get(position).map(|o| attoption_entries(o)) {
        Some(Some(entries)) => entries,
        Some(None) => {
            left_out(
                pulled,
                format!(
                    "indexes `{column}` with operator class parameters `{}`, which could not \
                     be read as `name=value` options",
                    pbps_model::escape::Escaped(&raw.key_options[position])
                ),
            );
            return None;
        }
        // Absent is not empty: a key the query did not describe may have some.
        None => {
            left_out(
                pulled,
                format!(
                    "indexes `{column}`, and the catalog did not say whether its operator class \
                     has parameters"
                ),
            );
            return None;
        }
    };
    let policy = method.policy();
    let in_table = table.columns.get(column);
    // A key type the method does not hold is named before its class: the class
    // of a key the model cannot read back is no part of the answer.
    let provided = crate::index_policy::provider_class_text(policy, class);
    if !provided
        && key.column().is_some()
        && !policy.key_types.is_empty()
        && !in_table.is_some_and(|c| holds_key_type(policy, c))
    {
        left_out(
            pulled,
            format!(
                "is a {0} index over `{column}`, and this model holds {0} only over {1}",
                method.as_str().to_ascii_uppercase(),
                key_scope(policy),
            ),
        );
        return None;
    }
    let unheld = |pulled: &mut Pulled, under: &str| {
        left_out(
            pulled,
            format!(
                "indexes `{column}` with operator class parameters `{}`{under}, which this \
                 model holds only on an engine class of a family that takes them (BRIN's \
                 minmax-multi and Bloom)",
                pbps_model::escape::Escaped(&raw.key_options[position])
            ),
        );
    };
    if class.is_empty() {
        if !options.is_empty() {
            unheld(pulled, "");
            return None;
        }
        return Some((None, BTreeMap::new()));
    }
    // The catalog's `schema.name` is not split: a name may hold a dot. Only
    // `pg_catalog.` is the engine's own. Any other is held when a package this
    // project manages owns the class row (its `e` edge, never its schema or
    // name) and the class stands in that package's schema; the plan pins it
    // (DEC-2447.14).
    let Some(name) = class.strip_prefix("pg_catalog.") else {
        if !policy.provider_classes {
            left_out(
                pulled,
                format!(
                    "indexes `{column}` with operator class `{class}`, which a schema owns; a \
                     {} index holds only the engine's own classes, because no package provides \
                     one for it",
                    method.as_str().to_ascii_uppercase()
                ),
            );
            return None;
        }
        if !options.is_empty() {
            unheld(pulled, &format!(" under `{class}`"));
            return None;
        }
        return provider_class(raw, parts, position, column, class, pulled, left_out)
            .map(|class| (class, BTreeMap::new()));
    };
    let held = OpClassRef::bare(name);
    let key_type = in_table.and_then(|c| key_type_of(policy, c));
    let problem = if key.column().is_some() {
        class_problem(policy, &held, key_type)
    } else {
        expression_class_problem(policy, &held)
    };
    match problem {
        None => {
            let mut parameters = BTreeMap::new();
            for (option, value) in options {
                match policy.canonical_class_parameter(&held, &option, &value) {
                    Ok(canonical) => {
                        parameters.insert(option, canonical);
                    }
                    Err(why) => {
                        left_out(
                            pulled,
                            format!(
                                "indexes `{column}` with operator class `{class}` and an option \
                                 this model cannot declare: {why}"
                            ),
                        );
                        return None;
                    }
                }
            }
            Some((Some(held), parameters))
        }
        Some(ClassProblem::DefaultOnly) => {
            left_out(
                pulled,
                format!(
                    "orders `{column}` by operator class `{class}`, and this model holds only a \
                     B-tree key's default class"
                ),
            );
            None
        }
        // An expression's type is not the model's to read, so what it holds is every
        // key type's classes, too many to list.
        Some(_) if key_type.is_none() && !policy.key_types.is_empty() => {
            left_out(
                pulled,
                format!(
                    "indexes `{column}` with operator class `{class}`, which is not an engine \
                     class of {} that this model holds",
                    method.as_str().to_ascii_uppercase(),
                ),
            );
            None
        }
        Some(_) => {
            left_out(
                pulled,
                format!(
                    "indexes `{column}` with operator class `{class}`, and this model holds {} \
                     over `{}` only with {}",
                    method.as_str().to_ascii_uppercase(),
                    key_type.map_or("its key type", |k| k.base),
                    offered(policy, key_type)
                ),
            );
            None
        }
    }
}

/// A key's class when a package owns it: held if the project manages the package
/// and the class stands in its schema, else the index is left out naming the
/// package and the command that adopts it.
fn provider_class(
    raw: &RawIndex,
    parts: &Parts,
    position: usize,
    column: &str,
    class: &str,
    pulled: &mut Pulled,
    left_out: impl Fn(&mut Pulled, String),
) -> Option<Option<OpClassRef>> {
    let Some(owner) = raw.key_class_extensions.get(position) else {
        left_out(
            pulled,
            format!(
                "indexes `{column}` with operator class `{class}`, and the catalog did not say \
                 which package owns it"
            ),
        );
        return None;
    };
    if owner.is_empty() {
        left_out(
            pulled,
            format!(
                "indexes `{column}` with operator class `{class}`, which no package owns; a \
                 class that only shares a package's name is not the package's, and nothing \
                 vouches for what it does"
            ),
        );
        return None;
    }
    let managed = pulled
        .schema
        .extensions
        .iter()
        .find(|(name, _)| name.raw() == owner.as_str());
    let Some((_, package)) = managed else {
        left_out(
            pulled,
            format!(
                "indexes `{column}` with operator class `{class}`, which belongs to the \
                 extension `{0}`; this project does not manage it. Opt it in with `pbps pull \
                 --extension {0}` and record it with `pbps baseline`",
                pbps_model::escape::Escaped(owner)
            ),
        );
        return None;
    };
    let schema = package.schema.clone();
    let Some(name) = class
        .strip_prefix(schema.as_str())
        .and_then(|rest| rest.strip_prefix('.'))
    else {
        left_out(
            pulled,
            format!(
                "indexes `{column}` with operator class `{class}`, which the extension `{}` owns \
                 outside its schema `{}`",
                pbps_model::escape::Escaped(owner),
                pbps_model::escape::Escaped(&schema)
            ),
        );
        return None;
    };
    // Which packages the run manages is the caller's to say (`pull --extension`): it
    // leaves out an index whose package it does not manage (DEC-2447.14).
    if let Some((package, _)) = managed {
        pulled
            .provided_classes
            .entry((parts.name.clone(), raw.name.clone()))
            .or_default()
            .insert(package.clone());
    }
    Some(Some(OpClassRef::in_schema(&schema, name)))
}

/// An attnum with no live column behind it.
///
/// This is the third thing CLAUDE.md's rule names — unreadable — and it must
/// not read as either of the other two. It happens when a pull reads the
/// constraints of a table whose columns it could not read, which is what a
/// permission the connection lacks looks like from here.
fn unresolved(
    pulled: &mut Pulled,
    parts: &Parts,
    kind: &str,
    name: &pbps_model::ObjectLocalName,
    attnum: i32,
) {
    note(
        pulled,
        &parts.name,
        format!(
            "{kind} `{name}` on `{}` names column number {attnum}, which this pull did not read \
             back. It is left out rather than read back with a column missing, because a key with \
             fewer columns than it has is a different key.",
            parts.name.shown(),
            name = name.shown()
        ),
    );
}

#[cfg(test)]
mod tests {
    /// Every bound the engine deparses comes apart into its datums, and
    /// anything else is refused rather than guessed at (#1170, #1632). The
    /// shapes are the ones measured on 16 and 18: a LIST's values in the
    /// order written, `NULL` unquoted and a quoted `'NULL'` text, and a
    /// HASH's modulus and remainder in lower case.
    #[test]
    fn a_module_round_trip_checks_its_raw_catalog_name() {
        let part = "x\n\\\u{200b}";
        let raw = RawCatalog {
            modules: vec![raw_module(
                'v',
                part,
                &format!("CREATE VIEW app.\"{part}\" AS SELECT 1;"),
            )],
            ..Default::default()
        };
        let pulled = assemble(&raw);
        let id = ModuleId::Named(TableName::new("app", part));
        assert!(pulled.schema.modules.contains_key(&id), "{pulled:?}");
        assert!(
            !pulled
                .schema
                .modules
                .contains_key(&id.shown().to_string().parse().unwrap())
        );
    }

    #[test]
    fn a_deparsed_bound_comes_apart_and_nothing_else_does() {
        use pbps_model::{BoundDatum as D, ListDatum as L, PartitionBound as B};
        let v = |s: &str| D::Value(s.to_owned());
        let l = |s: &str| L::Value(s.to_owned());
        for (text, expected) in [
            ("DEFAULT", B::Default),
            (
                "FOR VALUES FROM ('2025-01-01') TO ('2026-01-01')",
                B::Range {
                    from: vec![v("2025-01-01")],
                    to: vec![v("2026-01-01")],
                },
            ),
            (
                "FOR VALUES FROM ('-5', 1.50) TO (10, MAXVALUE)",
                B::Range {
                    from: vec![v("-5"), v("1.50")],
                    to: vec![v("10"), D::MaxValue],
                },
            ),
            (
                "FOR VALUES FROM (MINVALUE, MINVALUE) TO ('-5', '0')",
                B::Range {
                    from: vec![D::MinValue, D::MinValue],
                    to: vec![v("-5"), v("0")],
                },
            ),
            (
                "FOR VALUES FROM ('it''s, (x)') TO ('z\\n')",
                B::Range {
                    from: vec![v("it's, (x)")],
                    to: vec![v("z\\n")],
                },
            ),
            (
                "FOR VALUES IN ('2025-01-01', '2024-12-31')",
                B::List {
                    values: vec![l("2025-01-01"), l("2024-12-31")].into_iter().collect(),
                },
            ),
            (
                "FOR VALUES IN (NULL, 'NULL', 1.50, '-2')",
                B::List {
                    values: vec![L::Null, l("NULL"), l("1.50"), l("-2")]
                        .into_iter()
                        .collect(),
                },
            ),
            (
                "FOR VALUES IN ('it''s, (x)', 'minvalue')",
                B::List {
                    values: vec![l("it's, (x)"), l("minvalue")].into_iter().collect(),
                },
            ),
            (
                "FOR VALUES IN (true, NULL)",
                B::List {
                    values: vec![l("true"), L::Null].into_iter().collect(),
                },
            ),
            (
                "FOR VALUES WITH (modulus 4, remainder 0)",
                B::Hash {
                    modulus: 4,
                    remainder: 0,
                },
            ),
        ] {
            assert_eq!(super::parse_bound(text), Some(expected), "{text}");
        }
        for text in [
            "",
            "FOR VALUES IN ()",
            "FOR VALUES IN ('a'::text)",
            "FOR VALUES IN (MINVALUE)",
            "FOR VALUES IN ('a') trailing",
            "FOR VALUES WITH (MODULUS 4, REMAINDER 0)",
            "FOR VALUES WITH (modulus 4, remainder x)",
            "FOR VALUES WITH (modulus 4)",
            "FOR VALUES FROM (1) TO (2, 3)",
            "FOR VALUES FROM () TO ()",
            "FOR VALUES FROM ('a) TO ('b')",
            "FOR VALUES FROM ('a'::text) TO ('b')",
            "FOR VALUES FROM (1) TO (2) trailing",
            "FOR VALUES FROM ('MINVALUE') TO ('b')",
            "FOR VALUES FROM ('a') TO ('maxvalue')",
        ] {
            assert_eq!(super::parse_bound(text), None, "{text}");
        }
    }

    fn raw_module(kind: char, name: &str, definition: &str) -> RawModule {
        RawModule {
            oid: 1,
            kind,
            schema: "app".into(),
            name: name.into(),
            on_table: String::new(),
            definition: definition.into(),
            column_defaults: Vec::new(),
        }
    }

    fn modules(raw: RawCatalog) -> Pulled {
        assemble(&raw)
    }

    fn role(name: &str) -> RawRole {
        RawRole {
            name: name.to_owned().into(),
            superuser: false,
        }
    }

    /// One expanded ACL row, of the shape the query returns: an explicit
    /// grant, made by the owner, to somebody other than the owner. The
    /// grantor is the owner because that is what the engine records for every
    /// grant this tool makes — including one a superuser makes on an object
    /// it does not own (measured).
    fn grant(
        grantee: Option<&str>,
        object: Option<&str>,
        kind: GrantedKind,
        permission: &str,
    ) -> RawGrant {
        RawGrant {
            grantee: grantee.map(pbps_model::RoleName::from),
            schema: "app".to_owned(),
            object: object.map(str::to_owned),
            // Oid 1 is the fixture's one routine; `signature` gives it the
            // arguments a test needs, and a test that gives it none leaves
            // the routine `f()`.
            routine_oid: matches!(kind, GrantedKind::Routine(_)).then_some(1),
            kind,
            permission: permission.to_owned(),
            grantable: false,
            column: None,
            defaulted: false,
            owner: "deploy".to_owned().into(),
            grantor: "deploy".to_owned().into(),
            // The engine's answer, which the fixtures set directly: what
            // `add_roles` does with an entry it cannot revoke is this file's
            // business, and which entries those are is
            // `catalog::revocable_by_current_role`'s.
            revocable: true,
        }
    }

    /// The argument rows for the fixture's single routine, oid 1.
    fn signature(types: &[&str]) -> Vec<RawModuleArg> {
        types
            .iter()
            .enumerate()
            .map(|(at, ty)| RawModuleArg {
                routine_oid: 1,
                position: at as i64 + 1,
                ty: (*ty).to_owned(),
            })
            .collect()
    }

    fn pulled_role<'a>(pulled: &'a Pulled, name: &str) -> &'a pbps_model::Role {
        pulled.schema.roles.get(name).expect("the role was pulled")
    }

    /// The objects the grant fixtures name, as the assembly ahead of
    /// `add_roles` records them: the table `app.customer`, the view
    /// `app.recent`, and one routine `app.f` of the given kind and signature.
    ///
    /// A fixture with no objects in it would not exercise the ordinary path at
    /// all — a grant on something this pull did not record is reported, never
    /// folded into a role's set, which is what `recorded` is for.
    fn declaring(kind: char, args: &[&str]) -> RawCatalog {
        RawCatalog {
            tables: vec![RawTable {
                oid: 10,
                schema: "app".to_owned(),
                name: "customer".to_owned(),
                replica_identity: 'd',
                identity_index: None,
                reloptions: Vec::new(),
                toast_reloptions: Vec::new(),
                tablespace: None,
                unlogged: false,
                row_security: Default::default(),
                partition_key: None,
                partition_of: None,
                partition_strategy: Default::default(),
            }],
            modules: vec![
                RawModule {
                    oid: 2,
                    ..raw_module('v', "recent", " SELECT 1;")
                },
                raw_module(
                    kind,
                    "f",
                    &format!(
                        "CREATE OR REPLACE {} app.f({})\n LANGUAGE sql\nAS $$ SELECT 1 $$\n",
                        if kind == 'f' { "FUNCTION" } else { "PROCEDURE" },
                        args.join(", ")
                    ),
                ),
            ],
            module_args: signature(args),
            routine_args: signature(args),
            // Ownership comes from the object catalogs, so the fixture states
            // it the same way: an object here has an owner whether or not a
            // grant row ever mentions it.
            owners: vec![
                RawOwner {
                    schema: "app".to_owned(),
                    object: Some("customer".to_owned()),
                    kind: GrantedKind::Relation('r'),
                    routine_oid: None,
                    owner: "deploy".to_owned().into(),
                },
                RawOwner {
                    schema: "app".to_owned(),
                    object: Some("f".to_owned()),
                    kind: GrantedKind::Routine(kind),
                    routine_oid: Some(1),
                    owner: "deploy".to_owned().into(),
                },
                RawOwner {
                    schema: "app".to_owned(),
                    object: None,
                    kind: GrantedKind::Schema,
                    routine_oid: None,
                    owner: "deploy".to_owned().into(),
                },
            ],
            // Deliberately not the owner: the two exemptions have to be
            // distinguishable, or a fixture would pass under either rule.
            session_role: "deployer".to_owned().into(),
            ..RawCatalog::default()
        }
    }

    /// The read-back of the ordinary case, and the one every other test here
    /// is a deviation from.
    #[test]
    fn a_grant_is_read_back_under_the_target_a_declaration_would_write() {
        let pulled = assemble(&RawCatalog {
            roles: vec![role("app_reader")],
            grants: vec![
                grant(Some("app_reader"), None, GrantedKind::Schema, "USAGE"),
                grant(
                    Some("app_reader"),
                    Some("customer"),
                    GrantedKind::Relation('r'),
                    "SELECT",
                ),
                grant(
                    Some("app_reader"),
                    Some("recent"),
                    GrantedKind::Relation('v'),
                    "SELECT",
                ),
                grant(
                    Some("app_reader"),
                    Some("f"),
                    GrantedKind::Routine('f'),
                    "EXECUTE",
                ),
            ],
            ..declaring('f', &["integer", "text"])
        });
        let targets: Vec<String> = pulled_role(&pulled, "app_reader")
            .grants
            .keys()
            .map(|name| name.raw().to_string())
            .collect();
        assert_eq!(
            targets,
            [
                "app.customer",
                "app.recent",
                "app.f(integer,text)",
                "schema::app"
            ]
        );
    }

    /// ADR-0010 §5, and the reason the reader asks the engine rather than
    /// carrying a table of defaults: a NULL ACL is expanded, and what it
    /// expands to is the zero point rather than a set of grants. Compared as
    /// grants it would deadlock the tool on its own output — every table pbps
    /// creates arrives with the owner's whole set.
    #[test]
    fn the_engines_default_is_reported_and_never_compared_as_a_grant() {
        let defaulted = |grantee: Option<&str>, permission: &str| RawGrant {
            defaulted: true,
            ..grant(grantee, Some("f"), GrantedKind::Routine('f'), permission)
        };
        let pulled = assemble(&RawCatalog {
            roles: vec![role("deploy")],
            grants: vec![
                defaulted(Some("deploy"), "EXECUTE"),
                defaulted(None, "EXECUTE"),
            ],
            ..RawCatalog::default()
        });
        assert!(pulled_role(&pulled, "deploy").grants.is_empty());
        // Reported, though: silence about the default is silence about the
        // fact that every principal in the cluster can execute it.
        let said = pulled.warnings.join("\n");
        assert!(said.contains("PUBLIC can execute 1 routine"), "{said}");
        assert!(said.contains("app.f()"), "{said}");
        assert!(
            pulled.unexpressible.is_empty(),
            "{:?}",
            pulled.unexpressible
        );
    }

    /// The owner's entry in an ACL somebody else made explicit is still the
    /// engine's, not a grant. Without this a single `GRANT SELECT` to a reader
    /// would materialise the owner's eight permissions as declared ones.
    #[test]
    fn the_owners_own_entry_is_the_zero_point_even_in_an_explicit_acl() {
        let pulled = assemble(&RawCatalog {
            roles: vec![role("deploy"), role("app_reader")],
            grants: vec![
                grant(
                    Some("deploy"),
                    Some("customer"),
                    GrantedKind::Relation('r'),
                    "SELECT",
                ),
                grant(
                    Some("deploy"),
                    Some("customer"),
                    GrantedKind::Relation('r'),
                    "MAINTAIN",
                ),
                grant(
                    Some("app_reader"),
                    Some("customer"),
                    GrantedKind::Relation('r'),
                    "SELECT",
                ),
            ],
            ..declaring('f', &[])
        });
        assert!(pulled_role(&pulled, "deploy").grants.is_empty());
        assert_eq!(pulled_role(&pulled, "app_reader").grants.len(), 1);
    }

    /// The revocation that is not a row. Measured, `REVOKE EXECUTE ... FROM
    /// PUBLIC` leaves `{postgres=X/postgres}` — so what says it happened is
    /// an explicit ACL with no PUBLIC entry in it, and a reader that only
    /// listed what the catalog holds would say nothing at all.
    #[test]
    fn execute_revoked_from_public_is_reported_although_it_is_the_absence_of_a_row() {
        let pulled = assemble(&RawCatalog {
            roles: vec![role("deploy")],
            grants: vec![grant(
                Some("deploy"),
                Some("f"),
                GrantedKind::Routine('f'),
                "EXECUTE",
            )],
            ..RawCatalog::default()
        });
        let said = pulled.warnings.join("\n");
        assert!(said.contains("revoked from PUBLIC"), "{said}");
        assert!(said.contains("app.f()"), "{said}");
    }

    #[test]
    fn empty_routine_acls_report_closed_signatures_without_inventing_grants() {
        let raw = RawCatalog {
            roles: vec![role("deploy")],
            empty_routine_acls: vec![RawEmptyRoutineAcl {
                schema: "app".to_owned(),
                name: "closed".to_owned(),
                routine_oid: 42,
            }],
            routine_args: vec![RawModuleArg {
                routine_oid: 42,
                position: 1,
                ty: "integer".to_owned(),
            }],
            ..RawCatalog::default()
        };
        let pulled = assemble(&raw);
        assert!(
            pulled
                .warnings
                .iter()
                .any(|w| w.contains("revoked from PUBLIC") && w.contains("app.closed(integer)")),
            "{:?}",
            pulled.warnings
        );
        assert!(
            pulled
                .warnings
                .iter()
                .all(|w| !w.contains("PUBLIC can execute"))
        );
        assert!(pulled.unexpressible.is_empty());
        assert!(pulled_role(&pulled, "deploy").grants.is_empty());

        let absent = assemble(&RawCatalog {
            empty_routine_acls: Vec::new(),
            ..raw
        });
        assert!(
            absent
                .warnings
                .iter()
                .all(|w| !w.contains("revoked from PUBLIC"))
        );
    }

    #[test]
    fn public_nondefault_acl_entries_are_grouped_context_and_never_role_grants() {
        let entry = |name: &str, defaulted| RawOtherGrant {
            grantee: None,
            class: "a foreign server".to_owned(),
            name: name.to_owned(),
            permission: "USAGE".to_owned(),
            grantable: false,
            owner: Some("deploy".to_owned().into()),
            defaulted,
        };
        let pulled = assemble(&RawCatalog {
            roles: vec![role("deploy")],
            other_grants: vec![
                entry("server_a", false),
                entry("server_b", false),
                RawOtherGrant {
                    class: "a type".to_owned(),
                    ..entry("app.default_type", true)
                },
            ],
            ..RawCatalog::default()
        });
        assert_eq!(pulled.warnings.len(), 1, "{:?}", pulled.warnings);
        let warning = &pulled.warnings[0];
        for part in [
            "PUBLIC holds USAGE",
            "a foreign server",
            "server_a",
            "server_b",
            "context",
        ] {
            assert!(warning.contains(part), "{warning}");
        }
        assert!(!warning.contains("app.default_type"), "{warning}");
        assert!(pulled.unexpressible.is_empty());
        assert!(pulled_role(&pulled, "deploy").grants.is_empty());
        assert!(!pulled.schema.roles.contains_key("PUBLIC"));
    }

    /// The three ADR-0005 shapes, on this engine's catalogs. Each is left out
    /// of the role's set and reported, because folded in `verify` compares
    /// what remains and calls a changed role clean.
    #[test]
    fn what_the_model_cannot_hold_is_reported_and_never_folded_into_the_grants() {
        let pulled = assemble(&RawCatalog {
            roles: vec![role("app_reader")],
            grants: vec![
                RawGrant {
                    grantable: true,
                    ..grant(
                        Some("app_reader"),
                        Some("customer"),
                        GrantedKind::Relation('r'),
                        "SELECT",
                    )
                },
                RawGrant {
                    column: Some("email".to_owned()),
                    ..grant(
                        Some("app_reader"),
                        Some("customer"),
                        GrantedKind::Relation('r'),
                        "SELECT",
                    )
                },
                grant(
                    Some("app_reader"),
                    Some("customer_id_seq"),
                    GrantedKind::Relation('S'),
                    "USAGE",
                ),
            ],
            ..declaring('f', &[])
        });
        assert!(pulled_role(&pulled, "app_reader").grants.is_empty());
        let what: Vec<&str> = pulled
            .unexpressible
            .iter()
            .map(|u| u.what.as_str())
            .collect();
        assert_eq!(what.len(), 3, "{what:?}");
        assert!(
            what.iter().any(|w| w.contains("WITH GRANT OPTION")),
            "{what:?}"
        );
        assert!(
            what.iter().any(|w| w.contains("column-level grant")),
            "{what:?}"
        );
        // ADR-0010 §7: a sequence is no grant target yet (#1892).
        assert!(what.iter().any(|w| w.contains("sequence")), "{what:?}");
        assert!(
            pulled
                .unexpressible
                .iter()
                .all(|u| u.role == "app_reader".into())
        );
    }

    /// Issue #261. An object with no ACL row at all is still owned, so
    /// ownership is read from the object catalogs and not from the ACL.
    ///
    /// Measured on 18.6: `REVOKE ALL ON s.t FROM a2_owner` leaves
    /// `relacl = '{}'`, which `aclexplode` returns nothing for, and the same
    /// revoke beside one grant leaves `{a2_reader=r/a2_owner}`, which has no
    /// owner row in it either. Learned from the ACL, both objects would read
    /// as owned by nobody — and `owned_targets` would accept a declaration
    /// granting their owner a privilege it can never observe.
    #[test]
    fn an_object_with_no_acl_row_of_its_own_still_has_an_owner() {
        let none = RawCatalog {
            roles: vec![role("app_reader")],
            grants: Vec::new(),
            ..declaring('f', &[])
        };
        let pulled = assemble(&none);
        assert_eq!(
            pulled
                .owners
                .get(&pbps_model::GrantTarget::Object(
                    pbps_model::ObjectName::new("app", "customer")
                ))
                .map(pbps_model::RoleName::raw),
            Some("deploy"),
            "{:?}",
            pulled.owners
        );
        assert_eq!(
            pulled
                .owners
                .get(&pbps_model::GrantTarget::Schema("app".to_owned()))
                .map(pbps_model::RoleName::raw),
            Some("deploy")
        );

        // And the negative case: an owner the read never saw is absent, not
        // invented. `owned_targets` asks by name, and a name it cannot find
        // is an object this read did not cover — a different finding from one
        // whose owner is somebody else.
        assert!(
            !pulled.owners.contains_key(&pbps_model::GrantTarget::Object(
                pbps_model::ObjectName::new("app", "elsewhere")
            ))
        );
    }

    /// Issue #251. A `REVOKE` removes only what its own grantor granted, so
    /// an entry a third role put there survives every statement this tool can
    /// write — measured on 18.6, the owner's revoke and a superuser's both
    /// report success and leave `has_table_privilege` true.
    ///
    /// The grant itself is ordinary and stays in the role's set: a
    /// declaration that *keeps* it is satisfied by the database exactly as it
    /// stands, and leaving it out refused that declaration — and `baseline`
    /// before it — for a plan that emits no statement at all. What is
    /// recorded is the one direction that is impossible, which
    /// `engine::unrevocable_grants` spends on a plan that revokes it.
    ///
    /// The negative case is the one that decides the rule's shape: the owner
    /// is the grantor of every entry `acldefault` supplies and of every grant
    /// this tool makes, so comparing against the owner reports the out-of-band
    /// grant and not pbps's own.
    #[test]
    fn a_grant_made_by_a_third_role_is_reported_rather_than_folded_into_the_set() {
        let third = |grantor: &str, revocable: bool| {
            let mut g = grant(
                Some("app_reader"),
                Some("customer"),
                GrantedKind::Relation('r'),
                "SELECT",
            );
            g.grantor = grantor.to_owned().into();
            g.revocable = revocable;
            g
        };

        let pulled = assemble(&RawCatalog {
            roles: vec![role("app_reader")],
            grants: vec![third("app_mid", false)],
            ..declaring('f', &[])
        });
        assert!(
            !pulled_role(&pulled, "app_reader").grants.is_empty(),
            "the grant is ordinary; only removing it is impossible"
        );
        assert!(
            pulled.unexpressible.is_empty(),
            "{:?}",
            pulled.unexpressible
        );
        assert_eq!(pulled.unrevocable.len(), 1);
        let found = &pulled.unrevocable[0];
        assert_eq!(found.role, "app_reader".into());
        assert_eq!(found.permission, pbps_model::Permission::Select);
        assert!(
            matches!(&found.target, pbps_model::GrantTarget::Object(o) if o.raw().to_string() == "app.customer"),
            "{:?}",
            found.target
        );
        assert!(found.why.contains("granted by `app_mid`"), "{}", found.why);
        assert!(found.why.contains("`deployer`"), "{}", found.why);
        // #707: the remedy names the grantor, and never the owner, whose
        // `REVOKE` would leave this entry standing and report success.
        assert!(
            found.why.contains("Have `app_mid` revoke it")
                && found.why.contains("SET ROLE \"app_mid\""),
            "{}",
            found.why
        );
        assert!(!found.why.contains("owner"), "{}", found.why);
        // #1037: and the role in that statement is quoted, so a grantor whose
        // name needs quoting is the role the pasted statement selects.
        let pulled = assemble(&RawCatalog {
            roles: vec![role("app_reader")],
            grants: vec![third("AppGrantor", false)],
            ..declaring('f', &[])
        });
        let why = &pulled.unrevocable[0].why;
        assert!(why.contains("`SET ROLE \"AppGrantor\"`"), "{why}");
        assert!(!why.contains("SET ROLE AppGrantor"), "{why}");
        assert!(
            found
                .why
                .contains("nothing this tool can run takes it away"),
            "{}",
            found.why
        );

        // The owner's grant, which is also what a superuser's grant on somebody
        // else's object is recorded as, is an ordinary grant when this
        // connection can take it back: it is the owner, a superuser, or a
        // member of the owner.
        let pulled = assemble(&RawCatalog {
            roles: vec![role("app_reader")],
            grants: vec![third("deploy", true)],
            ..declaring('f', &[])
        });
        assert!(
            pulled.unexpressible.is_empty(),
            "{:?}",
            pulled.unexpressible
        );
        assert!(pulled.unrevocable.is_empty(), "{:?}", pulled.unrevocable);
        assert!(
            !pulled_role(&pulled, "app_reader").grants.is_empty(),
            "the owner's grant belongs in the role's set"
        );

        // #696: and one it cannot take back is reported like any other, with
        // no exemption for the owner. It stays in the role's set; only a plan
        // that revokes it is refused.
        let pulled = assemble(&RawCatalog {
            roles: vec![role("app_reader")],
            grants: vec![third("deploy", false)],
            ..declaring('f', &[])
        });
        assert_eq!(pulled.unrevocable.len(), 1, "{:?}", pulled.unrevocable);
        assert!(
            pulled.unrevocable[0].why.contains("granted by `deploy`")
                && pulled.unrevocable[0]
                    .why
                    .contains("Have `deploy` revoke it"),
            "{}",
            pulled.unrevocable[0].why
        );
        assert!(!pulled_role(&pulled, "app_reader").grants.is_empty());

        // The second negative case, and the one the owner test alone gets
        // wrong: a least-privilege deployer holding `WITH GRANT OPTION`
        // grants onward under its own name, and its own `REVOKE` takes that
        // entry back (measured on 18.6). Reported, the narrowing plan it is
        // entitled to run would be refused instead.
        let pulled = assemble(&RawCatalog {
            roles: vec![role("app_reader")],
            grants: vec![third("deployer", true)],
            ..declaring('f', &[])
        });
        assert!(
            pulled.unexpressible.is_empty(),
            "{:?}",
            pulled.unexpressible
        );
        assert!(pulled.unrevocable.is_empty(), "{:?}", pulled.unrevocable);
        assert!(
            !pulled_role(&pulled, "app_reader").grants.is_empty(),
            "this connection's own grant belongs in the role's set"
        );
    }

    /// Every limitation on an object carries that object as its target, and
    /// only a grant with no nameable target at all is targetless.
    ///
    /// The managed-set cut keeps every targetless finding whatever it is about
    /// — a permission on the database itself belongs to no object, and a role
    /// that gained one has changed. So a column-level grant on somebody
    /// else's table, reported without a target, refused every connected plan
    /// while the ordinary grant beside it on that same table was dropped as
    /// none of this project's business (DECISIONS 176).

    #[test]
    fn grantor_remedies_show_the_quoted_sql_role_name_exactly_once() {
        let name = "grantor\nline\\\u{202e}名前";
        let shown = r"grantor\nline\\\u{202e}名前";
        let entry = RawGrant {
            grantor: name.into(),
            revocable: false,
            ..grant(
                Some("app_reader"),
                Some("customer"),
                GrantedKind::Relation('r'),
                "SELECT",
            )
        };
        let pulled = assemble(&RawCatalog {
            roles: vec![role("app_reader")],
            grants: vec![entry],
            ..declaring('f', &[])
        });
        assert_eq!(pulled.unrevocable.len(), 1);
        assert_eq!(
            pulled.unrevocable[0].why,
            format!(
                "SELECT on `app.customer` was granted by `{shown}`, and a `REVOKE` from `deployer` would not carry that grantor -- so nothing this tool can run takes it away. Have `{shown}` revoke it, or `SET ROLE \"{shown}\"` and revoke it (ADR-0010 section 1, DECISIONS 483, measured)"
            )
        );
        let ordinary = assemble(&RawCatalog {
            roles: vec![role("app_reader")],
            grants: vec![grant(
                Some("app_reader"),
                Some("customer"),
                GrantedKind::Relation('r'),
                "SELECT",
            )],
            ..declaring('f', &[])
        });
        assert!(ordinary.unrevocable.is_empty());
    }

    #[test]
    fn a_limitation_on_an_object_carries_that_object_as_its_target() {
        let on_customer = |permission: &str| {
            grant(
                Some("app_reader"),
                Some("customer"),
                GrantedKind::Relation('r'),
                permission,
            )
        };
        let pulled = assemble(&RawCatalog {
            roles: vec![role("app_reader")],
            grants: vec![
                RawGrant {
                    column: Some("email".to_owned()),
                    ..on_customer("SELECT")
                },
                RawGrant {
                    grantable: true,
                    ..on_customer("INSERT")
                },
                // A word this engine has and the model does not hold.
                on_customer("CONNECT"),
            ],
            ..declaring('f', &[])
        });
        let customer: pbps_model::GrantTarget =
            "app.customer".parse().expect("a grant target parses");
        assert_eq!(pulled.unexpressible.len(), 3, "{:?}", pulled.unexpressible);
        assert!(
            pulled
                .unexpressible
                .iter()
                .all(|u| u.target.as_ref() == Some(&customer)),
            "{:?}",
            pulled.unexpressible
        );
    }

    /// A comma is not a separator. **Measured**, a type named `amount,type`
    /// renders as `cm."amount,type"`, so the comma that separates arguments
    /// and the comma inside one are the same character — and a signature read
    /// back as one string and split again turned a valid grant on a managed
    /// routine into targetless unexpressible state, which refuses the
    /// connected plan.
    #[test]
    fn a_comma_inside_an_argument_type_does_not_split_the_signature() {
        let pulled = assemble(&RawCatalog {
            roles: vec![role("app_reader")],
            grants: vec![grant(
                Some("app_reader"),
                Some("f"),
                GrantedKind::Routine('f'),
                "EXECUTE",
            )],
            ..declaring('f', &["app.\"amount,type\"", "integer"])
        });
        assert_eq!(
            pulled_role(&pulled, "app_reader")
                .grants
                .keys()
                .map(|name| name.raw().to_string())
                .collect::<Vec<_>>(),
            ["app.f(app.\"amount,type\",integer)"]
        );
        assert!(
            pulled.unexpressible.is_empty(),
            "{:?}",
            pulled.unexpressible
        );
    }

    /// And an argument the declaration really cannot spell is named whole,
    /// which is the other half of not splitting: half an argument in an error
    /// message sends the reader to a type that does not exist. An unbalanced
    /// quote is the shape `RoutineArg` refuses — a quoted name with a comma or
    /// a parenthesis inside it is perfectly spellable, which is why the test
    /// above exists at all.
    #[test]
    fn an_argument_a_declaration_cannot_spell_is_named_in_full() {
        let pulled = assemble(&RawCatalog {
            roles: vec![role("app_reader")],
            grants: vec![grant(
                Some("app_reader"),
                Some("f"),
                GrantedKind::Routine('f'),
                "EXECUTE",
            )],
            routine_args: signature(&["app.\"never closed"]),
            ..RawCatalog::default()
        });
        assert!(pulled_role(&pulled, "app_reader").grants.is_empty());
        assert_eq!(pulled.unexpressible.len(), 1, "{:?}", pulled.unexpressible);
        assert!(
            pulled.unexpressible[0].what.contains("app.\"never closed"),
            "{}",
            pulled.unexpressible[0].what
        );
    }

    /// The kinds this model does not declare still hold real grants —
    /// **measured**, a `GRANT SELECT` on a materialized view and on a
    /// partitioned table both land in `relacl` — so each is reported. Left out
    /// of the read they would have made the role look as though it held
    /// nothing there, which is *absent* reading as *empty*.
    #[test]
    fn a_grant_on_a_relation_kind_this_model_does_not_declare_is_reported() {
        let pulled = assemble(&RawCatalog {
            roles: vec![role("app_reader")],
            grants: vec![
                grant(
                    Some("app_reader"),
                    Some("mv"),
                    GrantedKind::Relation('m'),
                    "SELECT",
                ),
                grant(
                    Some("app_reader"),
                    Some("parent"),
                    GrantedKind::Relation('p'),
                    "SELECT",
                ),
                grant(
                    Some("app_reader"),
                    Some("remote"),
                    GrantedKind::Relation('f'),
                    "SELECT",
                ),
                grant(
                    Some("app_reader"),
                    Some("agg"),
                    GrantedKind::Routine('a'),
                    "EXECUTE",
                ),
            ],
            ..RawCatalog::default()
        });
        assert!(pulled_role(&pulled, "app_reader").grants.is_empty());
        let what: Vec<&str> = pulled
            .unexpressible
            .iter()
            .map(|u| u.what.as_str())
            .collect();
        assert_eq!(what.len(), 4, "{what:?}");
        // A partitioned table is a table the model declares (DEC-1170.1,
        // DEC-1579.1): its grant is reported only because this read recorded
        // no such table, as an ordinary table's would be.
        for named in [
            "a materialized view",
            "`app.parent` is on an object this pull did not record",
            "a foreign table",
            "an aggregate",
        ] {
            assert!(what.iter().any(|w| w.contains(named)), "{named}: {what:?}");
        }
        // Each names the object it is on, because that is what scopes the
        // report to the managed set: without a target, a `SELECT` on somebody
        // else's materialized view refused every connected plan, where the
        // ordinary grant on that same object is dropped (DECISIONS 176).
        let targets: Vec<String> = pulled
            .unexpressible
            .iter()
            .map(|u| {
                u.target
                    .as_ref()
                    .map_or("-".to_owned(), |name| name.raw().to_string())
            })
            .collect();
        assert_eq!(
            targets,
            ["app.mv", "app.parent", "app.remote", "app.agg()"],
            "{:?}",
            pulled.unexpressible
        );
    }

    fn serial_grant_catalog() -> RawCatalog {
        let mut columns = Vec::new();
        for (attnum, name, sequence) in [(1, "id", "t_id_seq"), (2, "other", "custom_seq")] {
            let mut column = col(1, attnum, name, "integer");
            column.nullable = false;
            column.default = Some(format!("nextval('app.{sequence}'::regclass)"));
            column.owned_sequence = Some(sequence.into());
            column.serial = Some(RawSerial {
                name: sequence.into(),
                exact: true,
                same_schema: true,
                same_type: true,
                same_persistence: true,
                start: 1,
                increment: 1,
                min: 1,
                max: i64::from(i32::MAX),
                cache: 1,
                cycles: false,
                users: 1,
            });
            columns.push(column);
        }
        RawCatalog {
            tables: vec![table(1, "t")],
            columns,
            roles: vec![role("writer")],
            // Sequence rows deliberately precede INSERT.
            grants: vec![
                grant(
                    Some("writer"),
                    Some("t_id_seq"),
                    GrantedKind::Relation('S'),
                    "USAGE",
                ),
                grant(
                    Some("writer"),
                    Some("custom_seq"),
                    GrantedKind::Relation('S'),
                    "USAGE",
                ),
                grant(
                    Some("writer"),
                    Some("t"),
                    GrantedKind::Relation('r'),
                    "INSERT",
                ),
            ],
            ..RawCatalog::default()
        }
    }

    #[test]
    fn root_sequence_usage_folds_into_every_inserting_partition_and_subpartition() {
        use pbps_model::Permission;
        let mut raw = serial_grant_catalog();
        raw.tables[0].partition_key = Some(vec!["id".into()]);
        let originals = raw.columns.clone();
        for (oid, name, parent, bound, partitioned) in [
            (2, "p1", 1, "FOR VALUES FROM (0) TO (10)", false),
            (3, "p2", 1, "FOR VALUES FROM (10) TO (20)", true),
            (4, "p2a", 3, "FOR VALUES FROM (10) TO (20)", false),
        ] {
            let mut partition = table(oid, name);
            partition.partition_of = Some((parent, bound.into()));
            partition.partition_key = partitioned.then(|| vec!["id".into()]);
            raw.tables.push(partition);
            for original in &originals {
                let mut copy = original.clone();
                copy.table_oid = oid;
                copy.serial = None;
                copy.owned_sequence = None;
                copy.default_sequences =
                    Some(format!("`app.{}`", original.serial.as_ref().unwrap().name));
                raw.columns.push(copy);
            }
        }
        raw.grants.pop();
        for name in ["p1", "p2a"] {
            raw.grants.push(grant(
                Some("writer"),
                Some(name),
                GrantedKind::Relation('r'),
                "INSERT",
            ));
        }
        raw.grants[0].revocable = false;
        for parent_insert in [false, true] {
            let mut catalog = raw.clone();
            if parent_insert {
                catalog.grants.push(grant(
                    Some("writer"),
                    Some("t"),
                    GrantedKind::Relation('p'),
                    "INSERT",
                ));
            }
            let pulled = assemble(&catalog);
            assert!(pulled.limitations.is_empty(), "{:?}", pulled.limitations);
            assert!(
                pulled.unexpressible.is_empty(),
                "{:?}",
                pulled.unexpressible
            );
            let role = &pulled.schema.roles["writer"];
            for name in ["p1", "p2a"] {
                assert_eq!(
                    role.grants[&format!("app.{name}").parse().unwrap()],
                    [Permission::Insert, Permission::SerialSequences].into()
                );
            }
            assert_eq!(
                role.grants.contains_key(&"app.t".parse().unwrap()),
                parent_insert
            );
            assert!(!role.grants.contains_key(&"app.p2".parse().unwrap()));
            assert!(
                !role
                    .grants
                    .keys()
                    .any(|t| matches!(t, pbps_model::GrantTarget::Sequence(_)))
            );
            assert_eq!(pulled.unrevocable.len(), 1);
            assert_eq!(
                pulled.unrevocable[0].target,
                "sequence::app.t.id".parse().unwrap()
            );
            assert_eq!(pulled.unrevocable[0].permission, Permission::Usage);
            catalog.grants.reverse();
            assert_eq!(assemble(&catalog).schema, pulled.schema);
        }
        // A partial set must not imply the missing serial's access.
        let mut partial = raw.clone();
        partial.grants.remove(1);
        let pulled = assemble(&partial);
        assert_eq!(pulled.unexpressible.len(), 1);
        assert!(
            !pulled.schema.roles["writer"]
                .grants
                .values()
                .any(|p| p.contains(&Permission::SerialSequences))
        );
        // Without INSERT, USAGE stays explicit on the root's columns.
        let mut explicit = raw.clone();
        explicit.grants.truncate(2);
        let pulled = assemble(&explicit);
        assert!(pulled.unexpressible.is_empty());
        assert_eq!(
            pulled.schema.roles["writer"].grants[&"sequence::app.t.id".parse().unwrap()],
            [Permission::Usage].into()
        );
        // INSERT into a tree without serials produces no marker.
        raw.grants.drain(..2);
        for column in &mut raw.columns {
            column.default = None;
            column.serial = None;
            column.owned_sequence = None;
            column.default_sequences = None;
        }
        let pulled = assemble(&raw);
        assert!(pulled.unexpressible.is_empty());
        assert!(
            !pulled.schema.roles["writer"]
                .grants
                .values()
                .any(|p| p.contains(&Permission::SerialSequences))
        );
    }

    #[test]
    fn insert_and_every_serial_usage_fold_into_one_table_permission() {
        use pbps_model::Permission;
        let mut raw = serial_grant_catalog();
        raw.grants[0].revocable = false;
        let pulled = assemble(&raw);
        assert!(
            pulled.unexpressible.is_empty(),
            "{:?}",
            pulled.unexpressible
        );
        let target = "app.t".parse().unwrap();
        assert_eq!(
            pulled.schema.roles["writer"].grants[&target],
            [Permission::Insert, Permission::SerialSequences].into()
        );
        assert_eq!(pulled.unrevocable.len(), 1);
        assert_eq!(
            pulled.unrevocable[0].target,
            "sequence::app.t.id".parse().unwrap()
        );
        assert_eq!(pulled.unrevocable[0].permission, Permission::Usage);
        raw.grants.reverse();
        let reversed = assemble(&raw);
        assert_eq!(pulled.schema, reversed.schema);
        assert_eq!(pulled.unrevocable, reversed.unrevocable);
    }

    #[test]
    fn pull_writes_only_sequence_permissions_not_covered_by_the_complete_insert_marker() {
        use pbps_model::Permission;
        for insert in [false, true] {
            let mut raw = serial_grant_catalog();
            if !insert {
                raw.grants.pop();
            }
            for permission in ["SELECT", "UPDATE"] {
                raw.grants.push(grant(
                    Some("writer"),
                    Some("custom_seq"),
                    GrantedKind::Relation('S'),
                    permission,
                ));
            }
            let pulled = assemble(&raw);
            assert!(
                pulled.unexpressible.is_empty(),
                "{:?}",
                pulled.unexpressible
            );
            let role = &pulled.schema.roles["writer"];
            let declared: BTreeMap<_, _> = role
                .declarable_grants()
                .map(|(t, p)| (t.clone(), p))
                .collect();
            let mut expected = BTreeSet::from([Permission::Select, Permission::Update]);
            if !insert {
                expected.insert(Permission::Usage);
            }
            assert_eq!(
                declared[&"sequence::app.t.other".parse().unwrap()],
                expected
            );
            assert_eq!(
                declared.contains_key(&"sequence::app.t.id".parse().unwrap()),
                !insert
            );
            assert_eq!(
                role.grants
                    .get(&"app.t".parse().unwrap())
                    .is_some_and(|p| p.contains(&Permission::SerialSequences)),
                insert
            );
        }
        let mut raw = serial_grant_catalog();
        raw.grants.remove(1);
        let pulled = assemble(&raw);
        assert_eq!(pulled.unexpressible.len(), 1);
        assert!(pulled.unexpressible[0].what.contains("USAGE on sequence"));
        assert!(
            !pulled.schema.roles["writer"]
                .grants
                .contains_key(&"sequence::app.t.id".parse().unwrap())
        );
        assert!(
            !pulled.schema.roles["writer"].grants[&"app.t".parse().unwrap()]
                .contains(&Permission::SerialSequences)
        );
    }

    #[test]
    fn unsupported_sequence_acl_shapes_keep_their_limitations_and_zero_points() {
        for case in [
            "unowned",
            "grant option",
            "default",
            "owner",
            "public",
            "not serial",
            "identity",
        ] {
            let mut raw = serial_grant_catalog();
            match case {
                "unowned" => raw.grants[0].object = Some("unowned_seq".into()),
                "grant option" => raw.grants[0].grantable = true,
                "default" => raw.grants[0].defaulted = true,
                "owner" => raw.grants[0].owner = "writer".into(),
                "public" => raw.grants[0].grantee = None,
                "not serial" => {
                    raw.columns[0].serial = None;
                    raw.columns[0].owned_sequence = None;
                }
                "identity" => {
                    raw.columns[0].serial = None;
                    raw.columns[0].default = None;
                    raw.columns[0].owned_sequence = None;
                    raw.columns[0].identity = Some(RawIdentity {
                        always: true,
                        seed: 1,
                        increment: 1,
                        min: 1,
                        max: i64::from(i32::MAX),
                        cycles: false,
                        cache: 1,
                        same_type: true,
                    });
                }
                _ => unreachable!(),
            }
            let pulled = assemble(&raw);
            assert!(
                !pulled.schema.roles["writer"]
                    .grants
                    .contains_key(&"sequence::app.t.id".parse().unwrap()),
                "{case}"
            );
            if ["unowned", "grant option", "not serial", "identity"].contains(&case) {
                assert!(!pulled.unexpressible.is_empty(), "{case}");
            }
            if case == "grant option" {
                assert!(
                    pulled
                        .unexpressible
                        .iter()
                        .any(|e| e.what.contains("WITH GRANT OPTION"))
                );
            }
            if case == "public" {
                assert!(pulled.warnings.iter().any(|e| e.contains("PUBLIC")));
            }
        }
    }

    /// ADR-0010 §7's report names the sequence too, for the same reason: a
    /// `serial` column's sequence in somebody else's schema is not this
    /// project's business, and a report with no target is every project's.
    #[test]
    fn a_sequence_grant_names_the_sequence_it_is_on() {
        let pulled = assemble(&RawCatalog {
            roles: vec![role("app_reader")],
            grants: vec![grant(
                Some("app_reader"),
                Some("ser_id_seq"),
                GrantedKind::Relation('S'),
                "USAGE",
            )],
            ..RawCatalog::default()
        });
        assert_eq!(pulled.unexpressible.len(), 1, "{:?}", pulled.unexpressible);
        assert_eq!(
            pulled.unexpressible[0]
                .target
                .as_ref()
                .map(|name| name.raw().to_string()),
            Some("app.ser_id_seq".to_owned())
        );
        assert!(
            pulled.unexpressible[0].what.contains("sequence"),
            "{}",
            pulled.unexpressible[0].what
        );
    }

    /// The `relkind` letters and the `prokind` letters overlap, and the
    /// overlap is not harmless: `f` is a foreign table in one alphabet and a
    /// function in the other, `p` a partitioned table and a procedure. Read as
    /// one letter, a grant on a foreign table came back as a grant on a
    /// function of that name — a target the declarations may well have, and
    /// therefore a grant the next plan would compare.
    #[test]
    fn the_relkind_and_prokind_alphabets_are_not_read_as_one() {
        let pulled = assemble(&RawCatalog {
            roles: vec![role("app_reader")],
            grants: vec![
                grant(
                    Some("app_reader"),
                    Some("f"),
                    GrantedKind::Relation('f'),
                    "SELECT",
                ),
                grant(
                    Some("app_reader"),
                    Some("f"),
                    GrantedKind::Routine('p'),
                    "EXECUTE",
                ),
            ],
            ..declaring('p', &["integer"])
        });
        // The foreign table is unexpressible; the procedure is a grant.
        assert_eq!(
            pulled_role(&pulled, "app_reader")
                .grants
                .keys()
                .map(|name| name.raw().to_string())
                .collect::<Vec<_>>(),
            ["app.f(integer)"]
        );
        assert_eq!(pulled.unexpressible.len(), 1, "{:?}", pulled.unexpressible);
        assert!(
            pulled.unexpressible[0].what.contains("a foreign table"),
            "{}",
            pulled.unexpressible[0].what
        );
    }

    /// A grant in a catalog whose target no declaration can name — a type, a
    /// language, a parameter. Reported per role, class and permission, because
    /// a database has as many of these as it has types; a role that gained one
    /// out of band has changed, and a reader that never looked would compare
    /// the grants it did see and call it clean (DECISIONS 105).
    #[test]
    fn a_grant_on_a_class_the_model_cannot_name_is_reported_grouped() {
        let other = |grantee: Option<&str>, class: &str, name: &str| RawOtherGrant {
            grantee: grantee.map(pbps_model::RoleName::from),
            class: class.to_owned(),
            name: name.to_owned(),
            permission: "USAGE".to_owned(),
            grantable: false,
            owner: Some("someone_else".to_owned().into()),
            defaulted: grantee.is_none(),
        };
        let pulled = assemble(&RawCatalog {
            roles: vec![role("app_reader")],
            other_grants: vec![
                other(Some("app_reader"), "a type", "app.money"),
                other(Some("app_reader"), "a type", "app.code"),
                other(Some("app_reader"), "a procedural language", "plpgsql"),
                // A touched ACL can materialize default PUBLIC access. The
                // engine's default fact keeps that zero point out of warnings.
                other(None, "a type", "text"),
                // And a role this project cannot declare is not its business.
                other(Some("someone_else"), "a type", "app.money"),
            ],
            ..RawCatalog::default()
        });
        let what: Vec<&str> = pulled
            .unexpressible
            .iter()
            .map(|u| u.what.as_str())
            .collect();
        assert_eq!(what.len(), 2, "{what:?}");
        assert!(
            pulled
                .unexpressible
                .iter()
                .all(|u| u.role == "app_reader".into())
        );
        assert!(pulled.unexpressible.iter().all(|u| u.target.is_none()));
        let types = what
            .iter()
            .find(|w| w.contains("a type"))
            .expect("the type line");
        assert!(types.contains("app.money"), "{types}");
        assert!(types.contains("app.code"), "{types}");
    }

    /// The zero point reaches those catalogs too (DECISIONS 371). Every one of
    /// them is NULL until somebody touches it, and **measured on 18.6**,
    /// `REVOKE USAGE ON TYPE ot.money_kind FROM PUBLIC` turns a NULL `typacl`
    /// into `{ot_owner=U/ot_owner}` — the owner's own inherent `USAGE`,
    /// written by the engine. Read as a grant it says a managed role holds
    /// something unnameable, which refuses every plan connected to it.
    #[test]
    fn the_owners_own_entry_in_an_unnameable_class_is_the_zero_point() {
        let pulled = assemble(&RawCatalog {
            roles: vec![role("ot_owner")],
            other_grants: vec![RawOtherGrant {
                grantee: Some("ot_owner".to_owned().into()),
                class: "a type".to_owned(),
                name: "app.money_kind".to_owned(),
                permission: "USAGE".to_owned(),
                grantable: false,
                owner: Some("ot_owner".to_owned().into()),
                defaulted: true,
            }],
            ..RawCatalog::default()
        });
        assert!(
            pulled.unexpressible.is_empty(),
            "{:?}",
            pulled.unexpressible
        );
    }

    /// A grant on an object the assembly ahead of this one left out — a table
    /// whose column type the declaration cannot write back, a routine whose
    /// argument the model cannot hold. The grant is real and the object is
    /// not in the pull, so folding it into the role would write a project
    /// whose own `validate` refuses it, naming a target no declaration has.
    #[test]
    fn a_grant_on_an_object_this_pull_did_not_record_is_reported_not_folded_in() {
        let pulled = assemble(&RawCatalog {
            roles: vec![role("app_reader")],
            grants: vec![
                grant(Some("app_reader"), None, GrantedKind::Schema, "USAGE"),
                grant(
                    Some("app_reader"),
                    Some("customer"),
                    GrantedKind::Relation('r'),
                    "SELECT",
                ),
            ],
            // No tables and no modules: the table the grant is on was left out.
            ..RawCatalog::default()
        });
        assert_eq!(
            pulled_role(&pulled, "app_reader")
                .grants
                .keys()
                .map(|name| name.raw().to_string())
                .collect::<Vec<_>>(),
            ["schema::app"],
            "the schema grant stands; the one on the missing table does not"
        );
        assert_eq!(pulled.unexpressible.len(), 1, "{:?}", pulled.unexpressible);
        assert!(
            pulled.unexpressible[0].what.contains("did not record"),
            "{}",
            pulled.unexpressible[0].what
        );
    }

    /// And the object it did not record is looked for in the target's own
    /// namespace. A relation ACL row becomes an `Object`, and a routine of the
    /// same name is a different object on this engine — measured, a table
    /// `co.f` and a function `co.f(integer)` coexist. Counted as an answer,
    /// the hidden table's grant went into the role and `validate::role` then
    /// refused the schema this pull had just written, looking for a relation
    /// `app.f` that is not there.
    #[test]
    fn a_relation_left_out_is_not_answered_for_by_a_routine_of_the_same_name() {
        let pulled = assemble(&RawCatalog {
            roles: vec![role("app_reader")],
            grants: vec![
                grant(Some("app_reader"), None, GrantedKind::Schema, "USAGE"),
                // The routine `app.f(integer)` is in the pull; a table of that
                // name would be too, and this fixture leaves it out.
                grant(
                    Some("app_reader"),
                    Some("f"),
                    GrantedKind::Relation('r'),
                    "SELECT",
                ),
                grant(
                    Some("app_reader"),
                    Some("f"),
                    GrantedKind::Routine('f'),
                    "EXECUTE",
                ),
            ],
            ..declaring('f', &["integer"])
        });
        assert_eq!(
            pulled_role(&pulled, "app_reader")
                .grants
                .keys()
                .map(|name| name.raw().to_string())
                .collect::<Vec<_>>(),
            ["app.f(integer)", "schema::app"],
            "the routine grant stands; the one on the missing table does not"
        );
        assert_eq!(pulled.unexpressible.len(), 1, "{:?}", pulled.unexpressible);
        assert!(
            pulled.unexpressible[0].what.contains("did not record"),
            "{}",
            pulled.unexpressible[0].what
        );
    }

    /// The target crosses a snapshot as its string form, and in that form a
    /// `(` opens a routine signature. **Measured**: `app.sales(archive)` is a
    /// legal table name this dialect writes back unchanged, and it parses back
    /// as `GrantTarget::Routine(app.sales(archive))` — a different object.
    /// Recorded, the grant would reload as one on a routine, or not at all
    /// (DECISIONS 205, the same shape on the other engine).
    #[test]
    fn a_target_whose_written_form_reads_back_as_another_object_is_reported() {
        let pulled = assemble(&RawCatalog {
            roles: vec![role("app_reader")],
            tables: vec![RawTable {
                oid: 11,
                schema: "app".to_owned(),
                name: "sales(archive)".to_owned(),
                replica_identity: 'd',
                identity_index: None,
                reloptions: Vec::new(),
                toast_reloptions: Vec::new(),
                tablespace: None,
                unlogged: false,
                row_security: Default::default(),
                partition_key: None,
                partition_of: None,
                partition_strategy: Default::default(),
            }],
            grants: vec![grant(
                Some("app_reader"),
                Some("sales(archive)"),
                GrantedKind::Relation('r'),
                "SELECT",
            )],
            ..RawCatalog::default()
        });
        // The table itself is in the pull: its name survives the *declaration*
        // format, which is what keeps it there — only the grant target's form
        // is ambiguous.
        assert!(
            pulled
                .schema
                .tables
                .contains_key(&"app.sales(archive)".parse().expect("a table name parses")),
            "{:?}",
            pulled.schema.tables.keys().collect::<Vec<_>>()
        );
        assert!(pulled_role(&pulled, "app_reader").grants.is_empty());
        assert_eq!(pulled.unexpressible.len(), 1, "{:?}", pulled.unexpressible);
        assert!(
            pulled.unexpressible[0].what.contains("parenthesis"),
            "{}",
            pulled.unexpressible[0].what
        );
    }

    /// `WITH GRANT OPTION` survives into the message on those classes too: a
    /// role that can hand `USAGE` on a type onward is not the same as one that
    /// merely holds it.
    #[test]
    fn a_grant_option_on_an_unnameable_class_is_said_rather_than_flattened() {
        let pulled = assemble(&RawCatalog {
            roles: vec![role("app_reader")],
            other_grants: vec![RawOtherGrant {
                grantee: Some("app_reader".to_owned().into()),
                class: "a type".to_owned(),
                name: "app.money".to_owned(),
                permission: "USAGE".to_owned(),
                grantable: true,
                owner: Some("someone_else".to_owned().into()),
                defaulted: false,
            }],
            ..RawCatalog::default()
        });
        assert_eq!(pulled.unexpressible.len(), 1);
        assert!(
            pulled.unexpressible[0].what.contains("WITH GRANT OPTION"),
            "{}",
            pulled.unexpressible[0].what
        );
    }

    /// A role with no grants is a role with no grants — not a missing one.
    /// The two are the difference between "nothing was revoked" and "somebody
    /// dropped the role", and only one of them is good news.
    #[test]
    fn a_role_holding_nothing_is_pulled_as_a_role_and_not_left_out() {
        let pulled = assemble(&RawCatalog {
            roles: vec![role("app_reader")],
            ..RawCatalog::default()
        });
        assert!(pulled.schema.roles.contains_key("app_reader"));
        assert!(pulled_role(&pulled, "app_reader").grants.is_empty());
    }

    /// ADR-0010 §2. Not a grant on anything that exists, and not something any
    /// declaration can say — so it is reported, with the role whose creations
    /// it covers, which is the fact that makes it unportable.
    #[test]
    fn a_default_privileges_entry_names_the_role_whose_creations_it_covers() {
        let pulled = assemble(&RawCatalog {
            default_acls: vec![RawDefaultAcl {
                grantor: "owner_a".to_owned().into(),
                in_schema: Some("app".to_owned()),
                objtype: 'r',
                acl: "{all_reader=r/owner_a}".to_owned(),
            }],
            ..RawCatalog::default()
        });
        let said = pulled.warnings.join("\n");
        assert!(said.contains("FOR ROLE owner_a"), "{said}");
        assert!(said.contains("the tables and views"), "{said}");
        assert!(said.contains("who creates an object"), "{said}");
    }

    /// A superuser's grants do not decide what it can do, and a pull that
    /// silently left it out would be the failure this project is built to
    /// avoid.
    #[test]
    fn a_superuser_is_pulled_and_named_rather_than_filtered_out() {
        let pulled = assemble(&RawCatalog {
            roles: vec![RawRole {
                name: "deploy".to_owned().into(),
                superuser: true,
            }],
            ..RawCatalog::default()
        });
        assert!(pulled.schema.roles.contains_key("deploy"));
        assert!(
            pulled.warnings.iter().any(|w| w.contains("superuser")),
            "{:?}",
            pulled.warnings
        );
    }

    #[test]
    fn constraint_trigger_readback_keeps_the_kind_and_refuses_missing_bodies() {
        let body = "AFTER INSERT ON app.t DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION app.trf()";
        for name in ["audit", "\"audit x\"", "\"audit\"\"x\""] {
            assert_eq!(
                trigger_definition(&format!("CREATE CONSTRAINT TRIGGER {name} {body}")).as_deref(),
                Some(format!("CONSTRAINT {body}").as_str())
            );
            assert_eq!(
                trigger_definition(&format!("CREATE TRIGGER {name} {body}")).as_deref(),
                Some(body)
            );
        }
        for definition in [
            "CREATE CONSTRAINT TRIGGER audit",
            "CREATE CONSTRAINT TRIGGER ",
            "CREATE CONSTRAINT TRIGGER \"unfinished",
            "CREATE FUNCTION audit()",
        ] {
            assert!(trigger_definition(definition).is_none(), "{definition}");
        }
    }

    /// Measured on 18.6, one shape per kind. The declaration holds everything
    /// after the name, so what this asserts is where the cut falls — including
    /// on a name the deparser had to quote, which is the case a search for the
    /// first `(` gets wrong.
    #[test]
    fn a_deparsed_statement_is_cut_where_the_declaration_begins() {
        let raw = RawCatalog {
            modules: vec![
                raw_module(
                    'v',
                    "v",
                    " SELECT id,\n    a\n   FROM app.t\n  WHERE a IS NULL;",
                ),
                raw_module(
                    'f',
                    "odd Name",
                    "CREATE OR REPLACE FUNCTION app.\"odd Name\"(a integer)\n RETURNS integer\n \
                     LANGUAGE sql\nAS $function$ SELECT a $function$\n",
                ),
                raw_module(
                    'p',
                    "p",
                    "CREATE OR REPLACE PROCEDURE app.p(a integer)\n LANGUAGE sql\nAS $procedure$ \
                     SELECT 1 $procedure$\n",
                ),
                RawModule {
                    on_table: "t".into(),
                    ..raw_module(
                        't',
                        "audit x",
                        "CREATE TRIGGER \"audit x\" AFTER INSERT ON app.t FOR EACH ROW EXECUTE \
                         FUNCTION app.trf()",
                    )
                },
            ],
            module_args: vec![RawModuleArg {
                routine_oid: 1,
                position: 1,
                ty: "integer".into(),
            }],
            ..RawCatalog::default()
        };
        let pulled = modules(raw);
        let got: Vec<(String, String)> = pulled
            .schema
            .modules
            .iter()
            .map(|(id, m)| (id.raw().to_string(), m.definition.clone()))
            .collect();
        assert_eq!(
            got,
            vec![
                // The `;` `pg_get_viewdef` ends the query with is not part of
                // what follows `AS`, and neither is the layout it leads with.
                (
                    "app.v".to_owned(),
                    "SELECT id,\n    a\n   FROM app.t\n  WHERE a IS NULL".to_owned(),
                ),
                (
                    "app.odd Name(integer)".to_owned(),
                    "(a integer)\n RETURNS integer\n LANGUAGE sql\nAS $function$ SELECT a \
                     $function$"
                        .to_owned()
                ),
                (
                    "app.p(integer)".to_owned(),
                    "(a integer)\n LANGUAGE sql\nAS $procedure$ SELECT 1 $procedure$".to_owned()
                ),
                (
                    "app.t.audit x".to_owned(),
                    "AFTER INSERT ON app.t FOR EACH ROW EXECUTE FUNCTION app.trf()".to_owned()
                ),
            ],
            "{pulled:#?}"
        );
        assert!(pulled.warnings.is_empty(), "{:?}", pulled.warnings);
    }

    /// Absent, empty and unreadable are three different things. A module the
    /// reader cannot cut is named and left out — never recorded with an empty
    /// body, which the next plan would write back over a working object.
    #[test]
    fn a_statement_this_reader_cannot_cut_is_named_and_never_read_as_empty() {
        for definition in [
            // Not the prefix this engine writes.
            "CREATE FUNCTION app.f(a integer) RETURNS integer",
            // The prefix, and then nothing that is a name.
            "CREATE OR REPLACE FUNCTION (a integer)",
            // A quoted name nothing closes.
            "CREATE OR REPLACE FUNCTION app.\"f(a integer)",
            // The name, and nothing after it.
            "CREATE OR REPLACE FUNCTION app.f",
            "",
        ] {
            let pulled = modules(RawCatalog {
                modules: vec![raw_module('f', "f", definition)],
                ..RawCatalog::default()
            });
            assert!(
                pulled.schema.modules.is_empty(),
                "`{definition}` produced a module"
            );
            assert_eq!(pulled.warnings.len(), 1, "`{definition}`");
            assert_eq!(pulled.unmanaged_modules.len(), 1, "`{definition}`");
            let omitted = &pulled.unmanaged_modules[0];
            assert_eq!(
                omitted.target,
                LimitationTarget::module("app.f()".parse().unwrap())
            );
            assert_eq!(omitted.why, pulled.warnings[0]);
            assert!(
                pulled.warnings[0].contains("app.f"),
                "{}",
                pulled.warnings[0]
            );
        }
    }

    /// The same question the tables are asked: a name the declaration format
    /// cannot write back takes its object out of the pull. A view called
    /// `f(int)` reads back as a routine with an argument list, which is a
    /// different object under a key nothing would ever match.
    #[test]
    fn a_module_whose_name_the_declaration_cannot_write_is_left_out_and_named() {
        let pulled = modules(RawCatalog {
            modules: vec![raw_module('v', "f(int)", "SELECT 1")],
            ..RawCatalog::default()
        });
        assert!(pulled.schema.modules.is_empty(), "{pulled:#?}");
        assert_eq!(pulled.warnings.len(), 1, "{:?}", pulled.warnings);
        assert!(
            pulled.warnings[0].contains("cannot write back"),
            "{}",
            pulled.warnings[0]
        );
    }

    /// A routine keyed by the wrong signature is a routine whose `DROP` names
    /// another object, so an argument spelling this model cannot hold takes it
    /// out rather than being dropped from the list.
    #[test]
    fn a_routine_argument_the_model_cannot_hold_takes_the_routine_out() {
        let pulled = modules(RawCatalog {
            modules: vec![raw_module(
                'f',
                "f",
                "CREATE OR REPLACE FUNCTION app.f(a integer) RETURNS integer",
            )],
            module_args: vec![RawModuleArg {
                routine_oid: 1,
                position: 1,
                ty: "integer; DROP TABLE t".into(),
            }],
            ..RawCatalog::default()
        });
        assert!(pulled.schema.modules.is_empty(), "{pulled:#?}");
        assert_eq!(pulled.warnings.len(), 1, "{:?}", pulled.warnings);
        assert!(
            pulled.warnings[0].contains("app.f"),
            "{}",
            pulled.warnings[0]
        );
    }

    /// A kind the reader has never seen is not read back as one of the kinds it
    /// is not — the failure that would recreate a materialized view as a view.
    #[test]
    fn a_kind_this_reader_does_not_know_is_named_rather_than_guessed() {
        let pulled = modules(RawCatalog {
            modules: vec![raw_module('m', "mv", "SELECT 1")],
            ..RawCatalog::default()
        });
        assert!(pulled.schema.modules.is_empty(), "{pulled:#?}");
        assert_eq!(pulled.warnings.len(), 1, "{:?}", pulled.warnings);
    }
    use super::*;

    #[test]
    fn row_security_tables_are_adopted_even_with_both_flags_off() {
        let mut enabled = table(1, "enabled");
        enabled.row_security.enabled = true;
        let mut forced = table(2, "forced");
        forced.row_security.forced = true;
        let raw = RawCatalog {
            tables: vec![enabled, forced, table(3, "disabled"), table(4, "ordinary")],
            columns: (1..=4).map(|oid| col(oid, 1, "id", "integer")).collect(),
            row_policies: vec![RawPolicy {
                table_oid: 3,
                name: "bare".into(),
                policy: Default::default(),
            }],
            ..RawCatalog::default()
        };
        let pulled = assemble(&raw);
        assert_eq!(pulled.schema.tables.len(), 4);
        assert!(pulled.limitations.is_empty(), "{:?}", pulled.limitations);
        assert!(
            pulled.schema.tables[&TableName::new("app", "enabled")]
                .row_security
                .enabled
        );
        assert!(
            pulled.schema.tables[&TableName::new("app", "forced")]
                .row_security
                .forced
        );
        assert_eq!(
            pulled.schema.tables[&TableName::new("app", "disabled")].row_policies["bare"],
            pbps_model::RowPolicy::default()
        );
    }

    #[test]
    fn row_security_adoption_keeps_foreign_key_targets() {
        let mut fk = constraint(1, "c_fk", 'f');
        fk.columns = vec![1];
        fk.ref_columns = vec![1];
        fk.ref_table = Some(2);
        let raw = RawCatalog {
            tables: vec![table(1, "c"), table(2, "secured")],
            columns: vec![col(1, 1, "id", "integer"), col(2, 1, "id", "integer")],
            constraints: vec![fk],
            row_policies: vec![RawPolicy {
                table_oid: 2,
                name: "bare".into(),
                policy: Default::default(),
            }],
            ..RawCatalog::default()
        };
        let pulled = assemble(&raw);
        assert_eq!(pulled.schema.tables.len(), 2);
        assert_eq!(
            pulled.schema.tables[&TableName::new("app", "c")]
                .foreign_keys
                .len(),
            1
        );
        assert!(pulled.warnings.is_empty(), "{:?}", pulled.warnings);
        // The same key retains an ordinary target.
        let mut ordinary = raw;
        ordinary.row_policies.clear();
        assert_eq!(assemble(&ordinary).schema.tables.len(), 2);
        assert_eq!(
            assemble(&ordinary).schema.tables[&TableName::new("app", "c")]
                .foreign_keys
                .len(),
            1
        );
    }

    fn table(oid: i64, name: &str) -> RawTable {
        RawTable {
            oid,
            schema: "app".to_owned(),
            name: name.to_owned(),
            replica_identity: 'd',
            identity_index: None,
            reloptions: Vec::new(),
            toast_reloptions: Vec::new(),
            tablespace: None,
            unlogged: false,
            row_security: Default::default(),
            partition_key: None,
            partition_of: None,
            partition_strategy: Default::default(),
        }
    }

    fn col(table_oid: i64, attnum: i32, name: &str, ty: &str) -> RawColumn {
        RawColumn {
            table_oid,
            attnum,
            name: name.to_owned(),
            ty: ty.to_owned(),
            user_type: None,
            nullable: true,
            default: None,
            identity: None,
            generated: None,
            owned_sequence: None,
            serial: None,
            default_sequences: None,
            collation: None,
            storage: None,
            compression: None,
        }
    }

    fn constraint(table_oid: i64, name: &str, kind: char) -> RawConstraint {
        RawConstraint {
            table_oid,
            name: name.into(),
            kind,
            columns: Vec::new(),
            ref_columns: Vec::new(),
            ref_table: None,
            on_delete: 'a',
            on_update: 'a',
            validated: true,
            deferrable: false,
            deferred: false,
            definition: String::new(),
            expression: None,
            match_type: 's',
            delete_set_columns: Vec::new(),
            index_oid: None,
            enforced: true,
            period: false,
            no_inherit: false,
            triggers_not_ordinary: false,
            inherited: false,
            exclusion_op_schemas: Vec::new(),
            exclusion_op_names: Vec::new(),
            exclusion_op_extensions: Vec::new(),
            exclusion_op_count: 0,
        }
    }

    fn index(oid: i64, table_oid: i64, name: &str) -> RawIndex {
        RawIndex {
            oid,
            table_oid,
            name: name.into(),
            unique: false,
            primary: false,
            exclusion: false,
            valid: true,
            nulls_not_distinct: false,
            key_count: 1,
            columns: vec![1],
            options: vec![0],
            filter: None,
            has_expressions: false,
            method: "btree".to_owned(),
            key_classes: vec![String::new()],
            key_texts: vec![String::new()],
            key_collations: vec![String::new()],
            key_options: vec![String::new()],
            key_class_extensions: vec![String::new()],
            attached: false,
            reloptions: Vec::new(),
            tablespace: None,
        }
    }

    fn only(pulled: &Pulled) -> &Table {
        pulled.schema.tables.values().next().expect("one table")
    }

    /// The measured shape of a table with a dropped column: the slot is gone
    /// from the pull, and `attnum` keeps the hole, so everything that refers to
    /// a column refers to it by number and not by position.
    #[test]
    fn a_column_is_found_by_its_attnum_and_never_by_its_position() {
        let mut pk = constraint(1, "t_pk", 'p');
        pk.columns = vec![4];
        let raw = RawCatalog {
            tables: vec![table(1, "t")],
            // attnum 3 was dropped: 1, 2, 4.
            columns: vec![
                col(1, 1, "a", "integer"),
                col(1, 2, "b", "integer"),
                col(1, 4, "d", "integer"),
            ],
            constraints: vec![pk],
            indexes: Vec::new(),
            ..RawCatalog::default()
        };
        let pulled = assemble(&raw);
        assert!(pulled.warnings.is_empty(), "{:?}", pulled.warnings);
        assert_eq!(
            only(&pulled).primary_key.as_ref().unwrap().columns,
            [pbps_model::ColumnName::from("d")],
            "attnum 4 is the third column, and taking it as the fourth would \
             have found nothing at all"
        );
    }

    /// An attnum with no column behind it is the third thing in CLAUDE.md's
    /// rule. It must not silently shorten the key.
    #[test]
    fn a_key_naming_a_column_the_pull_did_not_read_is_reported_and_left_out() {
        let mut pk = constraint(1, "t_pk", 'p');
        pk.columns = vec![1, 9];
        let raw = RawCatalog {
            tables: vec![table(1, "t")],
            columns: vec![col(1, 1, "a", "integer")],
            constraints: vec![pk],
            indexes: Vec::new(),
            ..RawCatalog::default()
        };
        let pulled = assemble(&raw);
        assert!(only(&pulled).primary_key.is_none());
        assert_eq!(pulled.limitations.len(), 1);
        assert!(pulled.warnings[0].contains("column number 9"));
    }

    /// PostgreSQL 18 catalogues every NOT NULL as a constraint row. Read as a
    /// check, each one would be a phantom constraint the differ tries to drop.
    #[test]
    fn a_catalogued_not_null_is_not_read_back_as_a_check() {
        let mut not_null = constraint(1, "t_a_not_null", 'n');
        not_null.columns = vec![1];
        not_null.definition = "NOT NULL a".to_owned();
        let raw = RawCatalog {
            tables: vec![table(1, "t")],
            columns: vec![col(1, 1, "a", "integer")],
            constraints: vec![not_null],
            indexes: Vec::new(),
            ..RawCatalog::default()
        };
        let pulled = assemble(&raw);
        assert!(only(&pulled).checks.is_empty());
        assert!(pulled.warnings.is_empty(), "{:?}", pulled.warnings);
    }

    /// A constraint kind nobody has taught this reader about is reported, not
    /// dropped and not guessed at. The NOT NULL row above is what this rule
    /// exists for: it arrived in an engine upgrade.
    #[test]
    fn a_constraint_kind_this_reader_does_not_know_is_reported() {
        let mut odd = constraint(1, "t_odd", 'z');
        odd.definition = "SOMETHING (a)".to_owned();
        let raw = RawCatalog {
            tables: vec![table(1, "t")],
            columns: vec![col(1, 1, "a", "integer")],
            constraints: vec![odd],
            indexes: Vec::new(),
            ..RawCatalog::default()
        };
        let pulled = assemble(&raw);
        assert_eq!(pulled.limitations.len(), 1);
        assert!(pulled.warnings[0].contains("kind `z`"));
        assert!(pulled.warnings[0].contains("SOMETHING (a)"));
    }

    /// The index behind a primary key or a unique constraint is that
    /// constraint. Reported twice, the differ would try to drop an index the
    /// engine does not let go of.
    #[test]
    fn the_index_that_enforces_a_constraint_is_not_reported_again_as_an_index() {
        let mut pk = constraint(1, "t_pk", 'p');
        pk.columns = vec![1];
        pk.index_oid = Some(50);
        let mut backing = index(50, 1, "t_pk");
        backing.unique = true;
        backing.primary = true;
        let raw = RawCatalog {
            tables: vec![table(1, "t")],
            columns: vec![col(1, 1, "a", "integer")],
            constraints: vec![pk],
            indexes: vec![backing, index(51, 1, "t_a_ix")],
            ..RawCatalog::default()
        };
        let pulled = assemble(&raw);
        assert!(only(&pulled).primary_key.is_some());
        assert_eq!(
            only(&pulled)
                .indexes
                .keys()
                .map(pbps_model::ObjectLocalName::raw)
                .collect::<Vec<_>>(),
            ["t_a_ix"]
        );
    }

    /// #1633: `RESTRICT` is held as its own action on delete and on update,
    /// never read back as `NO ACTION`, which checks later (DEC-1633.1). An
    /// action character this pull does not know still leaves the key out, and
    /// names it, rather than reading it as another action.
    #[test]
    fn a_restrict_foreign_key_is_held_and_an_unknown_action_is_left_out_and_named() {
        let raw = |on_delete: char, on_update: char| {
            let mut fk = constraint(1, "t_fk", 'f');
            fk.columns = vec![1];
            fk.ref_columns = vec![1];
            fk.ref_table = Some(2);
            fk.on_delete = on_delete;
            fk.on_update = on_update;
            fk.definition = "FOREIGN KEY (a) REFERENCES app.other(x)".to_owned();
            RawCatalog {
                tables: vec![table(1, "t"), table(2, "other")],
                columns: vec![col(1, 1, "a", "integer"), col(2, 1, "x", "integer")],
                constraints: vec![fk],
                indexes: Vec::new(),
                ..RawCatalog::default()
            }
        };
        for (on_delete, on_update, wanted) in [
            (
                'r',
                'a',
                (ReferentialAction::Restrict, ReferentialAction::NoAction),
            ),
            (
                'a',
                'r',
                (ReferentialAction::NoAction, ReferentialAction::Restrict),
            ),
            (
                'r',
                'r',
                (ReferentialAction::Restrict, ReferentialAction::Restrict),
            ),
        ] {
            let pulled = assemble(&raw(on_delete, on_update));
            let fk = &pulled.schema.tables[&TableName::new("app", "t")].foreign_keys["t_fk"];
            assert_eq!((fk.on_delete, fk.on_update), wanted);
            assert!(pulled.warnings.is_empty(), "{:?}", pulled.warnings);
        }
        // Negative: an action character this pull does not know.
        let pulled = assemble(&raw('z', 'a'));
        assert!(
            pulled.schema.tables[&TableName::new("app", "t")]
                .foreign_keys
                .is_empty()
        );
        assert_eq!(pulled.warnings.len(), 1, "{:?}", pulled.warnings);
        assert!(
            pulled.warnings[0].contains("an action this model does not know"),
            "{:?}",
            pulled.warnings
        );
    }

    /// `confkey` names attnums on the **referenced** table, so they are
    /// resolved against that table's own columns. The name here contains the
    /// `)` that the first version of this — a parse of
    /// `pg_get_constraintdef` — stopped inside of, recording `\"a` and passing
    /// its own count check.
    #[test]
    fn a_foreign_keys_referenced_columns_come_from_the_referenced_table() {
        let mut fk = constraint(1, "t_fk", 'f');
        fk.columns = vec![1, 2];
        fk.ref_columns = vec![1, 2];
        fk.ref_table = Some(2);
        fk.definition =
            "FOREIGN KEY (a, b) REFERENCES app.other(\"a)b\", z) ON UPDATE CASCADE".to_owned();
        fk.on_update = 'c';
        let raw = RawCatalog {
            tables: vec![table(1, "t"), table(2, "other")],
            columns: vec![
                col(1, 1, "a", "integer"),
                col(1, 2, "b", "integer"),
                col(2, 1, "a)b", "integer"),
                col(2, 2, "z", "integer"),
            ],
            constraints: vec![fk],
            indexes: Vec::new(),
            ..RawCatalog::default()
        };
        let pulled = assemble(&raw);
        let key = &pulled.schema.tables[&TableName::new("app", "t")].foreign_keys["t_fk"];
        assert_eq!(
            key.references_columns,
            [
                pbps_model::ColumnName::from("a)b"),
                pbps_model::ColumnName::from("z")
            ]
        );
        assert_eq!(key.on_update, ReferentialAction::Cascade);
        assert!(pulled.warnings.is_empty(), "{:?}", pulled.warnings);
    }

    /// An attnum on the referenced table that this pull did not read is the
    /// third thing again: the key is left out and named, never shortened.
    #[test]
    fn a_referenced_column_the_pull_did_not_read_leaves_the_key_out() {
        let mut fk = constraint(1, "t_fk", 'f');
        fk.columns = vec![1];
        fk.ref_columns = vec![1, 2];
        fk.ref_table = Some(2);
        fk.definition = "FOREIGN KEY (a) REFERENCES app.other(x)".to_owned();
        let raw = RawCatalog {
            tables: vec![table(1, "t"), table(2, "other")],
            columns: vec![col(1, 1, "a", "integer"), col(2, 1, "x", "integer")],
            constraints: vec![fk],
            indexes: Vec::new(),
            ..RawCatalog::default()
        };
        let pulled = assemble(&raw);
        assert!(
            pulled.schema.tables[&TableName::new("app", "t")]
                .foreign_keys
                .is_empty()
        );
        assert!(pulled.warnings[0].contains("cannot resolve"));
    }

    /// The key columns and the `INCLUDE` payload are one list in the catalog,
    /// split at `indnkeyatts`.
    #[test]
    fn an_index_splits_its_key_from_its_include_at_the_catalogs_own_count() {
        let mut ix = index(50, 1, "t_ix");
        ix.key_count = 2;
        ix.columns = vec![3, 1, 2];
        ix.options = vec![1, 0, 0];
        // One class per key column, as the query reports them; none for the
        // `INCLUDE` payload, which has no order.
        ix.key_classes = vec![String::new(), String::new()];
        ix.key_collations = vec![String::new(), String::new()];
        ix.key_options = vec![String::new(), String::new()];
        ix.filter = Some("(c IS NOT NULL)".to_owned());
        let raw = RawCatalog {
            tables: vec![table(1, "t")],
            columns: vec![
                col(1, 1, "a", "integer"),
                col(1, 2, "b", "integer"),
                col(1, 3, "c", "integer"),
            ],
            constraints: Vec::new(),
            indexes: vec![ix],
            ..RawCatalog::default()
        };
        let pulled = assemble(&raw);
        let read = &only(&pulled).indexes["t_ix"];
        assert_eq!(
            read.columns[0]
                .key
                .column()
                .map(pbps_model::ColumnName::raw),
            Some("c")
        );
        assert!(read.columns[0].descending, "indoption bit 0 is DESC");
        assert_eq!(
            read.columns[1]
                .key
                .column()
                .map(pbps_model::ColumnName::raw),
            Some("a")
        );
        assert_eq!(read.include, [pbps_model::ColumnName::from("b")]);
        assert_eq!(read.filter.as_deref(), Some("(c IS NOT NULL)"));
    }

    /// `DESC` defaults to `NULLS FIRST` and `ASC` to `NULLS LAST`, so only the
    /// two crossed spellings are a difference the model cannot hold.
    #[test]
    fn only_a_null_ordering_that_is_not_its_directions_default_is_reported() {
        // Measured: the engine prints the null ordering only for the two
        // crossed spellings, `a DESC NULLS LAST` (1) and `a NULLS FIRST` (2).
        // `a` (0) and `a DESC` (3) print none, which is what makes them the
        // defaults for their direction.
        for (option, reported) in [(0, false), (1, true), (2, true), (3, false)] {
            let mut ix = index(50, 1, "t_ix");
            ix.options = vec![option];
            let raw = RawCatalog {
                tables: vec![table(1, "t")],
                columns: vec![col(1, 1, "a", "integer")],
                constraints: Vec::new(),
                indexes: vec![ix],
                ..RawCatalog::default()
            };
            let pulled = assemble(&raw);
            assert_eq!(
                !pulled.warnings.is_empty(),
                reported,
                "indoption {option}: {:?}",
                pulled.warnings
            );
            assert!(only(&pulled).indexes.contains_key("t_ix"));
        }
    }

    /// An index this model cannot hold is named and left out, never quietly
    /// turned into an ordinary one — a `gin` index read back as a btree is a
    /// plan that drops it and builds the wrong thing.
    /// The identity is read as the object owning the index the catalog marks
    /// `indisreplident`: the key, a unique constraint, or an index, each by
    /// its declared name; `f` and `n` as themselves; `d` as nothing to say
    /// (#1444).
    #[test]
    fn a_replica_identity_is_read_as_the_object_owning_its_index() {
        let catalog = |kind: char, identity_index: Option<i64>| {
            let mut pk = constraint(1, "t_pk", 'p');
            pk.columns = vec![1];
            pk.index_oid = Some(50);
            let mut uq = constraint(1, "t_uq", 'u');
            uq.columns = vec![2];
            uq.index_oid = Some(52);
            let mut pk_ix = index(50, 1, "t_pk");
            pk_ix.unique = true;
            pk_ix.primary = true;
            let mut uq_ix = index(52, 1, "t_uq");
            uq_ix.unique = true;
            uq_ix.columns = vec![2];
            let mut ix = index(51, 1, "t_ix");
            ix.unique = true;
            let mut t = table(1, "t");
            t.replica_identity = kind;
            t.identity_index = identity_index;
            RawCatalog {
                tables: vec![t],
                columns: vec![col(1, 1, "a", "integer"), col(1, 2, "b", "integer")],
                constraints: vec![pk, uq],
                indexes: vec![pk_ix, ix, uq_ix],
                ..RawCatalog::default()
            }
        };
        for (kind, index, expected) in [
            ('d', None, None),
            ('f', None, Some(ReplicaIdentity::Full)),
            ('n', None, Some(ReplicaIdentity::Nothing)),
            ('i', Some(50), Some(ReplicaIdentity::PrimaryKey)),
            ('i', Some(52), Some(ReplicaIdentity::Unique("t_uq".into()))),
            ('i', Some(51), Some(ReplicaIdentity::Index("t_ix".into()))),
        ] {
            let pulled = assemble(&catalog(kind, index));
            assert!(
                pulled.limitations.is_empty(),
                "{kind} {index:?}: {:?}",
                pulled.warnings
            );
            assert_eq!(only(&pulled).replica_identity, expected, "{kind} {index:?}");
        }
        // A self-referencing foreign key names the key's index too, and
        // sorts first: the identity is still the key's (#1467 review).
        let mut self_ref = catalog('i', Some(50));
        let mut fk = constraint(1, "a_fk", 'f');
        fk.columns = vec![2];
        fk.ref_columns = vec![1];
        fk.ref_table = Some(1);
        fk.index_oid = Some(50);
        self_ref.constraints.insert(0, fk);
        let pulled = assemble(&self_ref);
        assert_eq!(
            only(&pulled).replica_identity,
            Some(ReplicaIdentity::PrimaryKey)
        );
        // Negative: an index this read did not see, and one the pull left
        // out, are named, never read as the default.
        let pulled = assemble(&catalog('i', Some(99)));
        assert_eq!(pulled.limitations.len(), 1);
        assert_eq!(only(&pulled).replica_identity, None);
        let mut left_out = catalog('i', Some(51));
        left_out.indexes[1].method = "hash".to_owned();
        let pulled = assemble(&left_out);
        assert_eq!(pulled.limitations.len(), 2, "{:?}", pulled.warnings);
        assert!(
            pulled
                .warnings
                .iter()
                .any(|w| w.contains("which this pull leaves out"))
        );
    }

    /// Storage parameters are read in their canonical spelling, whatever the
    /// engine kept; a name outside the list and a `toast.*` parameter are
    /// each named, never dropped (#1441).
    #[test]
    fn storage_parameters_are_read_canonical_and_the_rest_is_named() {
        let catalog = |reloptions: &[&str], toast: &[&str]| {
            let mut t = table(1, "t");
            t.reloptions = reloptions.iter().map(|s| (*s).to_owned()).collect();
            t.toast_reloptions = toast.iter().map(|s| (*s).to_owned()).collect();
            RawCatalog {
                tables: vec![t],
                columns: vec![col(1, 1, "a", "integer")],
                ..RawCatalog::default()
            }
        };
        let pulled = assemble(&catalog(&["fillfactor=070", "autovacuum_enabled=off"], &[]));
        assert!(pulled.limitations.is_empty(), "{:?}", pulled.warnings);
        let read: Vec<(&str, &str)> = only(&pulled)
            .storage_parameters
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        assert_eq!(
            read,
            [("autovacuum_enabled", "false"), ("fillfactor", "56")]
        );
        // Negative: an unknown name, a value this reader cannot spell, and a
        // TOAST parameter, each named.
        let pulled = assemble(&catalog(
            &[
                "fillfactor=70",
                "bogus=1",
                "autovacuum_vacuum_scale_factor=0x1p-3",
            ],
            &["autovacuum_enabled=false"],
        ));
        assert_eq!(pulled.limitations.len(), 3, "{:?}", pulled.warnings);
        assert!(
            pulled
                .warnings
                .iter()
                .any(|w| w.contains("toast.autovacuum_enabled"))
        );
        assert_eq!(only(&pulled).storage_parameters.len(), 1);
    }

    /// An index's, a key's and a unique constraint's parameters are read in
    /// canonical spelling by the index's method; another method's is named
    /// (#1442).
    #[test]
    fn index_storage_parameters_are_read_by_the_indexs_method() {
        let catalog = |pk_options: &[&str], ix_options: &[&str]| {
            let mut pk = constraint(1, "t_pk", 'p');
            pk.columns = vec![1];
            pk.index_oid = Some(50);
            let mut pk_ix = index(50, 1, "t_pk");
            pk_ix.unique = true;
            pk_ix.primary = true;
            pk_ix.reloptions = pk_options.iter().map(|s| (*s).to_owned()).collect();
            let mut ix = index(51, 1, "t_ix");
            ix.reloptions = ix_options.iter().map(|s| (*s).to_owned()).collect();
            RawCatalog {
                tables: vec![table(1, "t")],
                columns: vec![col(1, 1, "a", "integer")],
                constraints: vec![pk],
                indexes: vec![pk_ix, ix],
                ..RawCatalog::default()
            }
        };
        let pulled = assemble(&catalog(&["fillfactor=070"], &["deduplicate_items=of"]));
        assert!(pulled.limitations.is_empty(), "{:?}", pulled.warnings);
        let t = only(&pulled);
        assert_eq!(
            t.primary_key.as_ref().unwrap().storage_parameters["fillfactor"],
            "56"
        );
        assert_eq!(
            t.indexes["t_ix"].storage_parameters["deduplicate_items"],
            "false"
        );
        let pulled = assemble(&catalog(&[], &["fastupdate=off"]));
        assert_eq!(pulled.limitations.len(), 1, "{:?}", pulled.warnings);
        assert!(
            pulled.warnings[0].contains("index `t_ix`"),
            "{:?}",
            pulled.warnings
        );
    }

    /// An unlogged table is pulled as one (#1443).
    #[test]
    fn an_unlogged_table_is_read_as_unlogged() {
        for unlogged in [true, false] {
            let mut t = table(1, "t");
            t.unlogged = unlogged;
            let pulled = assemble(&RawCatalog {
                tables: vec![t],
                columns: vec![col(1, 1, "a", "integer")],
                ..RawCatalog::default()
            });
            assert!(pulled.limitations.is_empty(), "{:?}", pulled.warnings);
            assert_eq!(only(&pulled).unlogged, unlogged);
        }
    }

    #[test]
    fn an_index_the_model_cannot_hold_is_named_and_left_out() {
        for (name, mutate) in [
            (
                "method",
                (|ix: &mut RawIndex| ix.method = "hash".to_owned()) as fn(&mut RawIndex),
            ),
            // GIN is held only over `jsonb`, and this key is an integer.
            ("gin off jsonb", |ix: &mut RawIndex| {
                ix.method = "gin".to_owned()
            }),
            // GIN over an expression; a B-tree over one is held (DEC-1169.2).
            ("gin expression", |ix: &mut RawIndex| {
                ix.method = "gin".to_owned();
                ix.has_expressions = true;
                ix.columns = vec![0];
                ix.key_texts = vec!["lower(a)".to_owned()];
            }),
            // An expression key whose text the catalog did not render.
            ("expression column", |ix: &mut RawIndex| {
                ix.has_expressions = true;
                ix.columns = vec![0];
            }),
            ("exclusion", |ix: &mut RawIndex| ix.exclusion = true),
        ] {
            let mut ix = index(50, 1, "t_ix");
            mutate(&mut ix);
            let raw = RawCatalog {
                tables: vec![table(1, "t")],
                columns: vec![col(1, 1, "a", "integer")],
                constraints: Vec::new(),
                indexes: vec![ix],
                ..RawCatalog::default()
            };
            let pulled = assemble(&raw);
            assert!(only(&pulled).indexes.is_empty(), "{name}");
            assert_eq!(pulled.limitations.len(), 1, "{name}");
        }
    }

    /// The three verbatim expressions arrive as the engine respelled them, and
    /// this half must not tidy any of them (ADR-0009 §2, ADR-0013 §4).
    /// A partition reads back its own checks and indexes and none of its
    /// clones, told apart by catalog parentage and never by name (#1577): a
    /// clone named as an own one would be, and an own one named as a clone,
    /// read as what they are.
    #[test]
    fn a_partition_reads_its_own_checks_and_indexes_and_no_clone() {
        let check = |table_oid: i64, name: &str, inherited: bool| {
            let mut c = constraint(table_oid, name, 'c');
            c.definition = "CHECK ((v > 0))".to_owned();
            c.expression = Some("(v > 0)".to_owned());
            c.inherited = inherited;
            c
        };
        let ix = |oid: i64, table_oid: i64, name: &str, attached: bool| {
            let mut i = index(oid, table_oid, name);
            i.columns = vec![2];
            i.attached = attached;
            i
        };
        let mut parent = table(1, "ev");
        parent.partition_key = Some(vec!["ts".to_owned()]);
        let mut partition = table(2, "p1");
        partition.partition_of = Some((
            1,
            "FOR VALUES FROM ('2025-01-01') TO ('2026-01-01')".to_owned(),
        ));
        let raw = RawCatalog {
            tables: vec![parent, partition],
            columns: vec![
                col(1, 1, "ts", "date"),
                col(1, 2, "v", "integer"),
                col(2, 1, "ts", "date"),
                col(2, 2, "v", "integer"),
            ],
            constraints: vec![
                check(1, "ev_ck", false),
                // The parent's, cloned: inherited.
                check(2, "ev_ck", true),
                // Its own, named as a clone of an index would be.
                check(2, "p1_v_idx", false),
            ],
            indexes: vec![
                ix(10, 1, "ev_v", false),
                // The parent's, cloned: attached.
                ix(11, 2, "p1_v_idx", true),
                // Its own, named as the parent's.
                ix(12, 2, "ev_v_own", false),
            ],
            ..RawCatalog::default()
        };
        let pulled = assemble(&raw);
        assert!(pulled.limitations.is_empty(), "{:?}", pulled.limitations);
        let p1 = &pulled.schema.tables[&TableName::new("app", "p1")];
        assert_eq!(
            p1.checks
                .keys()
                .map(pbps_model::ObjectLocalName::raw)
                .collect::<Vec<_>>(),
            ["p1_v_idx"]
        );
        assert_eq!(p1.checks["p1_v_idx"].expression, "(v > 0)");
        assert_eq!(
            p1.indexes
                .keys()
                .map(pbps_model::ObjectLocalName::raw)
                .collect::<Vec<_>>(),
            ["ev_v_own"]
        );
        assert!(p1.columns.is_empty(), "its columns are its parent's");
        let ev = &pulled.schema.tables[&TableName::new("app", "ev")];
        assert_eq!(
            ev.checks
                .keys()
                .map(pbps_model::ObjectLocalName::raw)
                .collect::<Vec<_>>(),
            ["ev_ck"]
        );
        assert_eq!(
            ev.indexes
                .keys()
                .map(pbps_model::ObjectLocalName::raw)
                .collect::<Vec<_>>(),
            ["ev_v"]
        );
        // Negative: with nothing of its own, it reads as its bound alone.
        let bare = RawCatalog {
            constraints: raw.constraints[..2].to_vec(),
            indexes: raw.indexes[..2].to_vec(),
            ..raw.clone()
        };
        let pulled = assemble(&bare);
        let p1 = &pulled.schema.tables[&TableName::new("app", "p1")];
        assert!(p1.checks.is_empty() && p1.indexes.is_empty(), "{p1:?}");
    }

    /// A partition's own default and NOT NULL are read where they are not its
    /// parent's (#1578): the engine copies the parent's defaults into the
    /// partition, so one equal to the parent's is the parent's, and a NOT NULL
    /// the parent's column has is the parent's too. A generation expression
    /// is never an override.
    #[test]
    fn a_partition_reads_its_own_defaults_and_not_nulls_and_not_its_parents() {
        let with = |c: RawColumn, default: Option<&str>, nullable: bool| RawColumn {
            default: default.map(str::to_owned),
            nullable,
            ..c
        };
        let mut parent = table(1, "ev");
        parent.partition_key = Some(vec!["ts".to_owned()]);
        let mut partition = table(2, "p1");
        partition.partition_of = Some((1, "DEFAULT".to_owned()));
        let mut generated = col(1, 5, "g", "integer");
        generated.default = Some("(v * 2)".to_owned());
        generated.generated = Some('s');
        let raw = RawCatalog {
            tables: vec![parent, partition],
            columns: vec![
                with(col(1, 1, "ts", "date"), Some("'2025-01-01'::date"), false),
                with(col(1, 2, "v", "integer"), None, true),
                with(col(1, 3, "w", "text"), Some("'x'::text"), true),
                with(col(1, 4, "n", "integer"), None, true),
                generated.clone(),
                // The parent's, copied: no override.
                with(col(2, 1, "ts", "date"), Some("'2025-01-01'::date"), false),
                // Its own default and NOT NULL.
                with(col(2, 2, "v", "integer"), Some("7"), false),
                // Its own default over the parent's.
                with(col(2, 3, "w", "text"), Some("'y'::text"), true),
                // Nothing of its own.
                with(col(2, 4, "n", "integer"), None, true),
                // A generated column's NOT NULL of its own, never its
                // generation expression (#1578 review).
                RawColumn {
                    table_oid: 2,
                    nullable: false,
                    ..generated
                },
            ],
            ..RawCatalog::default()
        };
        let pulled = assemble(&raw);
        assert!(pulled.limitations.is_empty(), "{:?}", pulled.limitations);
        let p1 = &pulled.schema.tables[&TableName::new("app", "p1")];
        let own = &p1.partition_of.as_ref().unwrap().columns;
        assert_eq!(
            own.keys().cloned().collect::<Vec<_>>(),
            [
                pbps_model::ColumnName::from("g"),
                pbps_model::ColumnName::from("v"),
                pbps_model::ColumnName::from("w")
            ]
        );
        assert_eq!(
            own["g"],
            pbps_model::PartitionColumn {
                default: None,
                not_null: true
            }
        );
        assert_eq!(own["v"].default.as_deref(), Some("7"));
        assert!(own["v"].not_null);
        assert_eq!(own["w"].default.as_deref(), Some("'y'::text"));
        assert!(!own["w"].not_null);
        assert!(p1.columns.is_empty(), "its columns stay its parent's");
    }

    /// A partition's persistence and storage parameters are its own, read
    /// as a table's (#1580); one with neither declares neither, and a TOAST
    /// parameter is named as a table's is.
    #[test]
    fn a_partition_reads_its_own_persistence_and_storage_parameters() {
        let mut parent = table(1, "ev");
        parent.partition_key = Some(vec!["k".to_owned()]);
        let mut p1 = table(2, "p1");
        p1.partition_of = Some((1, "FOR VALUES FROM (0) TO (10)".to_owned()));
        p1.unlogged = true;
        p1.reloptions = vec![
            "fillfactor=70".to_owned(),
            "autovacuum_enabled=false".to_owned(),
        ];
        let mut p2 = table(3, "p2");
        p2.partition_of = Some((1, "DEFAULT".to_owned()));
        let mut p3 = table(4, "p3");
        p3.partition_of = Some((1, "FOR VALUES FROM (10) TO (20)".to_owned()));
        p3.toast_reloptions = vec!["autovacuum_enabled=false".to_owned()];
        let raw = RawCatalog {
            tables: vec![parent, p1, p2, p3],
            columns: (1..=4).map(|t| col(t, 1, "k", "integer")).collect(),
            ..RawCatalog::default()
        };
        let pulled = assemble(&raw);
        let get = |n: &str| &pulled.schema.tables[&TableName::new("app", n)];
        assert!(get("p1").unlogged);
        assert_eq!(
            get("p1").storage_parameters,
            [
                ("autovacuum_enabled".to_owned(), "false".to_owned()),
                ("fillfactor".to_owned(), "70".to_owned()),
            ]
            .into()
        );
        // Negative: the parent and a partition without either declare none.
        for n in ["ev", "p2"] {
            assert!(!get(n).unlogged, "{n}");
            assert!(get(n).storage_parameters.is_empty(), "{n}");
        }
        assert_eq!(pulled.limitations.len(), 1, "{:?}", pulled.limitations);
        assert!(
            pulled.limitations[0]
                .detail
                .contains("toast.autovacuum_enabled"),
            "{:?}",
            pulled.limitations
        );
    }

    /// A comment is its object's own (#2729): the table's by `subid` 0, a column's by its
    /// attribute number, and a partition's is never its parent's (measured on 16 and 18).
    /// Negative: a row for a table the pull does not read, and an object with no row, give
    /// no description.
    #[test]
    fn a_comment_lands_on_its_own_table_and_column_and_a_partition_has_its_own() {
        let mut parent = table(1, "ev");
        parent.partition_key = Some(vec!["k".to_owned()]);
        parent.partition_strategy = pbps_model::PartitionStrategy::Range;
        let mut p1 = table(2, "p1");
        p1.partition_of = Some((1, "FOR VALUES FROM (0) TO (10)".to_owned()));
        let mut p2 = table(3, "p2");
        p2.partition_of = Some((1, "DEFAULT".to_owned()));
        let description = |oid, subid, text: &str| RawDescription {
            oid,
            subid,
            text: text.to_owned(),
        };
        let raw = RawCatalog {
            tables: vec![parent, p1, p2, table(4, "plain")],
            columns: (1..=4)
                .flat_map(|t| [col(t, 1, "k", "integer"), col(t, 2, "v", "text")])
                .collect(),
            descriptions: vec![
                description(1, 0, "the parent"),
                description(1, 2, "parent v"),
                description(2, 0, "partition one"),
                description(4, 1, "plain k"),
                description(99, 0, "a table the pull does not read"),
            ],
            ..RawCatalog::default()
        };
        let pulled = assemble(&raw);
        let get = |n: &str| &pulled.schema.tables[&TableName::new("app", n)];
        let text = |t: &Option<pbps_model::Text>| t.as_ref().map(|t| t.raw().to_owned());
        assert_eq!(text(&get("ev").description).as_deref(), Some("the parent"));
        assert_eq!(
            text(&get("ev").columns["v"].description).as_deref(),
            Some("parent v")
        );
        assert_eq!(text(&get("ev").columns["k"].description), None);
        // The partition's comment is its own; the other partition has none, and the parent's
        // is not copied to either.
        assert_eq!(
            text(&get("p1").description).as_deref(),
            Some("partition one")
        );
        assert_eq!(text(&get("p2").description), None);
        assert_eq!(text(&get("plain").description), None);
        assert_eq!(
            text(&get("plain").columns["k"].description).as_deref(),
            Some("plain k")
        );
    }

    /// A comment on an index or a constraint lands on that one by kind and name (#2729).
    /// Negatives: the same name under another kind (the engine keeps indexes and constraints
    /// apart), another table, and a part the pull does not hold (the index behind a key and a
    /// partition's clone are of these) give no description.
    #[test]
    fn a_comment_lands_on_the_held_part_of_its_own_kind_and_name() {
        use pbps_model::Part;
        let found = |kind, table_oid, name: &str, text: &str| RawObjectDescription {
            kind,
            table_oid,
            type_schema: String::new(),
            type_name: String::new(),
            name: name.into(),
            text: text.into(),
        };
        let mut check = constraint(1, "ck", 'c');
        check.definition = "CHECK ((k > 0))".into();
        check.expression = Some("(k > 0)".into());
        check.columns = vec![1];
        let mut key = constraint(1, "t_pk", 'p');
        key.definition = "PRIMARY KEY (k)".into();
        key.columns = vec![1];
        let raw = RawCatalog {
            tables: vec![table(1, "t")],
            columns: vec![col(1, 1, "k", "integer")],
            constraints: vec![check, key],
            indexes: vec![index(10, 1, "ix")],
            object_descriptions: vec![
                found('i', 1, "ix", "the index"),
                found('?', 1, "ix", "no such kind"),
                found('i', 9, "ix", "another table's"),
                found('i', 1, "gone", "no such index"),
                found('i', 1, "t_pk", "the index behind the key"),
                found('c', 1, "ck", "the check"),
                found('p', 1, "t_pk", "the key"),
                found('u', 1, "ix", "not a unique constraint"),
                found('i', 1, "ck", "not an index"),
                found('p', 1, "other", "not this key"),
                found('f', 1, "gone", "no such foreign key"),
                found('x', 1, "gone", "no such exclusion"),
                found('c', 9, "ck", "another table's check"),
            ],
            // What the notices' query found: the two above that land, and three that cannot.
            constraint_comments: [
                (1, 'c', "ck"),
                (1, 'p', "t_pk"),
                (1, 'f', "gone"),
                (1, 'u', "ck"),
                (9, 'c', "ck"),
            ]
            .into_iter()
            .map(|(table_oid, kind, name)| RawConstraintComment {
                table_oid,
                kind,
                name: name.to_owned(),
                identity: format!("{name} {kind} {table_oid}"),
            })
            .collect(),
            ..RawCatalog::default()
        };
        let pulled = assemble(&raw);
        // Named: each comment that was not written, and no other.
        let [notice] = &pulled.catalog_notices[..] else {
            panic!("{:?}", pulled.catalog_notices);
        };
        assert!(
            notice.starts_with("3 comment(s) on table constraint: ")
                && ["`gone f 1`", "`ck u 1`", "`ck c 9`"]
                    .iter()
                    .all(|named| notice.contains(named)),
            "{notice}"
        );
        let schema = pulled.schema;
        let held = &schema.tables[&TableName::new("app", "t")].part_descriptions;
        let parts: Vec<_> = held
            .iter()
            .map(|(part, name, text)| (part, name.map(|n| n.raw()), text.raw()))
            .collect();
        assert_eq!(
            parts,
            vec![
                (Part::PrimaryKey, None, "the key"),
                (Part::Check, Some("ck"), "the check"),
                (Part::Index, Some("ix"), "the index"),
            ]
        );
    }

    /// An enum's, a domain's and a domain check's comment lands on that one by the type's
    /// schema and name (#2729). Negatives: a type of that name in another schema, a type the
    /// pull does not hold, a check the domain does not have and a check named on an enum give
    /// no description and are named, as a domain's NOT NULL comment is even under a name a
    /// check has.
    #[test]
    fn a_comment_lands_on_the_held_type_or_domain_check_of_its_own_name() {
        use pbps_model::{ManagedType, TypeRef};
        let rows = [
            ('t', "app", "e", "", "the enum"),
            ('t', "app", "d", "", "the domain"),
            ('d', "app", "d", "d_ck", "the domain's check"),
            ('t', "other", "e", "", "another schema's"),
            ('t', "app", "gone", "", "no such type"),
            ('d', "app", "d", "gone", "no such check"),
            ('d', "app", "e", "d_ck", "an enum has no check"),
        ];
        let unheld =
            |type_name: &str, constraint: Option<(char, &str)>, identity: &str| RawTypeComment {
                type_schema: "app".into(),
                type_name: type_name.into(),
                constraint: constraint.map(|(kind, name)| (kind, name.to_owned())),
                object_type: if constraint.is_some() {
                    "domain constraint".into()
                } else {
                    "type".into()
                },
                identity: identity.into(),
            };
        let ty = |name: &str| TypeRef::new("app", name).unwrap();
        let raw = RawCatalog {
            types: [
                (
                    ty("e"),
                    ManagedType::Enum {
                        values: vec!["a".into()],
                    },
                ),
                (
                    ty("d"),
                    ManagedType::Domain {
                        base: "integer".parse().unwrap(),
                        not_null: true,
                        default: None,
                        checks: [("d_ck".into(), "VALUE > 0".into())].into(),
                        collation: None,
                    },
                ),
            ]
            .into(),
            object_descriptions: rows
                .into_iter()
                .map(|(kind, schema, ty, name, text)| RawObjectDescription {
                    kind,
                    table_oid: 0,
                    type_schema: schema.into(),
                    type_name: ty.into(),
                    name: name.into(),
                    text: text.into(),
                })
                .collect(),
            type_comments: vec![
                unheld("e", None, "kept enum"),
                unheld("d", None, "kept domain"),
                unheld("d", Some(('c', "d_ck")), "kept check"),
                unheld("gone", None, "left out"),
                unheld("d", Some(('c', "gone")), "no check"),
                unheld("d", Some(('n', "d_ck")), "not null"),
            ],
            ..RawCatalog::default()
        };
        let pulled = assemble(&raw);
        let notices = pulled.catalog_notices.join("\n");
        assert_eq!(pulled.catalog_notices.len(), 2, "{notices}");
        for named in ["`left out`", "`no check`", "`not null`"] {
            assert!(notices.contains(named), "{named}: {notices}");
        }
        assert!(!notices.contains("`kept "), "{notices}");
        let held = &pulled.schema.type_descriptions;
        assert_eq!(held.len(), 2);
        let said = |t: &Option<pbps_model::Text>| t.as_ref().map(|t| t.raw().to_owned());
        assert_eq!(
            said(&held[&ty("e")].description).as_deref(),
            Some("the enum")
        );
        assert!(held[&ty("e")].checks.is_empty());
        let domain = &held[&ty("d")];
        assert_eq!(said(&domain.description).as_deref(), Some("the domain"));
        assert_eq!(domain.checks.len(), 1);
        assert_eq!(domain.checks["d_ck"].raw(), "the domain's check");
    }

    /// The comments the pull holds none of are one notice per object type, whichever way they
    /// came to be named: a kind the model has no declaration of, and an enum it cannot hold
    /// (#2729). Negatives: either alone is a notice with its own count, and a type of
    /// another kind keeps its own line.
    #[test]
    fn comments_left_out_of_a_type_are_named_in_one_notice() {
        let omitted = |name: &str| RawTypeComment {
            type_schema: "app".into(),
            type_name: name.into(),
            constraint: None,
            object_type: "type".into(),
            identity: format!("app.{name}"),
        };
        let composite = |ty: &str| -> BTreeMap<String, Vec<String>> {
            [(ty.to_owned(), vec!["app.comp".to_owned()])].into()
        };
        let notices = |raw: RawCatalog| assemble(&raw).catalog_notices;
        let both = notices(RawCatalog {
            unheld_comments: composite("type"),
            type_comments: vec![omitted("_legacy")],
            ..RawCatalog::default()
        });
        assert_eq!(both.len(), 1, "{both:?}");
        assert!(
            both[0].starts_with("2 comment(s) on type: `app._legacy`, `app.comp`"),
            "{both:?}"
        );
        let one = notices(RawCatalog {
            unheld_comments: composite("type"),
            ..RawCatalog::default()
        });
        assert!(one[0].starts_with("1 comment(s) on type:"), "{one:?}");
        let other = notices(RawCatalog {
            unheld_comments: composite("index"),
            type_comments: vec![omitted("_legacy")],
            ..RawCatalog::default()
        });
        assert_eq!(other.len(), 2, "{other:?}");
    }

    /// A partition's own default that uses a sequence names the sequence, as
    /// a column's does: the declaration holds the default and not the
    /// sequence (#1578 review). The parent's default copied into the
    /// partition is named once, for the parent.
    #[test]
    fn a_partitions_own_default_from_a_sequence_names_it() {
        let mut parent = table(1, "ev");
        parent.partition_key = Some(vec!["k".to_owned()]);
        let mut partition = table(2, "p1");
        partition.partition_of = Some((1, "DEFAULT".to_owned()));
        let sequence = |table_oid: i64, attnum: i32, name: &str, default: &str| RawColumn {
            default: Some(default.to_owned()),
            default_sequences: Some("`app.s`".to_owned()),
            ..col(table_oid, attnum, name, "bigint")
        };
        let raw = RawCatalog {
            tables: vec![parent, partition],
            columns: vec![
                col(1, 1, "k", "integer"),
                sequence(1, 2, "a", "nextval('app.s'::regclass)"),
                col(1, 3, "b", "bigint"),
                col(2, 1, "k", "integer"),
                sequence(2, 2, "a", "nextval('app.s'::regclass)"),
                sequence(2, 3, "b", "nextval('app.s'::regclass)"),
            ],
            ..RawCatalog::default()
        };
        let pulled = assemble(&raw);
        let named: Vec<&str> = pulled
            .limitations
            .iter()
            .map(|l| l.detail.as_str())
            .filter(|r| r.contains("`app.s`"))
            .collect();
        assert_eq!(named.len(), 2, "{:?}", pulled.limitations);
        assert!(
            named.iter().any(|r| r.contains("`app.ev`.`a`")),
            "{named:?}"
        );
        assert!(
            named.iter().any(|r| r.contains("`app.p1`.`b`")),
            "{named:?}"
        );
        let p1 = &pulled.schema.tables[&TableName::new("app", "p1")];
        assert_eq!(
            p1.partition_of.as_ref().unwrap().columns["b"]
                .default
                .as_deref(),
            Some("nextval('app.s'::regclass)")
        );
    }

    /// A partition's own GIN index over `jsonb` is read under both classes
    /// the model holds: its key's type is the inherited column's, which the
    /// partition does not declare (#1577 review). A GIN over another type is
    /// still left out by name.
    #[test]
    fn a_partitions_own_gin_index_is_judged_by_its_inherited_column() {
        let gin = |oid: i64, name: &str, attnum: i32, class: &str| {
            let mut i = index(oid, 2, name);
            i.method = "gin".to_owned();
            i.columns = vec![attnum];
            i.key_classes = vec![class.to_owned()];
            i
        };
        let mut parent = table(1, "doc");
        parent.partition_key = Some(vec!["k".to_owned()]);
        let mut partition = table(2, "doc_1");
        partition.partition_of = Some((1, "FOR VALUES FROM (0) TO (10)".to_owned()));
        let raw = RawCatalog {
            tables: vec![parent, partition],
            columns: vec![
                col(1, 1, "k", "integer"),
                col(1, 2, "d", "jsonb"),
                col(2, 1, "k", "integer"),
                col(2, 2, "d", "jsonb"),
            ],
            indexes: vec![
                gin(10, "doc_1_d", 2, ""),
                gin(11, "doc_1_p", 2, "pg_catalog.jsonb_path_ops"),
            ],
            ..RawCatalog::default()
        };
        let pulled = assemble(&raw);
        assert!(pulled.limitations.is_empty(), "{:?}", pulled.limitations);
        let doc_1 = &pulled.schema.tables[&TableName::new("app", "doc_1")];
        assert_eq!(
            doc_1
                .indexes
                .keys()
                .map(pbps_model::ObjectLocalName::raw)
                .collect::<Vec<_>>(),
            ["doc_1_d", "doc_1_p"]
        );
        assert_eq!(doc_1.indexes["doc_1_d"].columns[0].opclass, None);
        assert_eq!(
            doc_1.indexes["doc_1_p"].columns[0]
                .opclass
                .as_ref()
                .map(|c| c.raw().to_string())
                .as_deref(),
            Some("jsonb_path_ops")
        );
        assert!(doc_1.columns.is_empty(), "its columns stay its parent's");
        // Negative: a GIN over an integer is still left out, by name.
        let over_int = RawCatalog {
            indexes: vec![gin(12, "doc_1_k", 1, "")],
            ..raw.clone()
        };
        let pulled = assemble(&over_int);
        assert!(
            pulled
                .warnings
                .iter()
                .any(|w| w.contains("doc_1_k") && w.contains("GIN only over `jsonb`")),
            "{:?}",
            pulled.warnings
        );
    }

    /// A GIN index over a `tsvector` is read back as the default class, which
    /// the catalog leaves empty, and held with no class at all (DEC-1984.1). What
    /// the model holds only over other types, a class of another type's, and a
    /// type GIN has no class for are left out by name, as before.
    #[test]
    fn a_gin_index_over_a_tsvector_is_read_under_its_default_class() {
        let gin = |oid: i64, name: &str, attnum: i32, class: &str| {
            let mut i = index(oid, 1, name);
            i.method = "gin".to_owned();
            i.columns = vec![attnum];
            i.key_classes = vec![class.to_owned()];
            i
        };
        let raw = |indexes: Vec<RawIndex>| RawCatalog {
            tables: vec![table(1, "doc")],
            columns: vec![
                col(1, 1, "body", "text"),
                col(1, 2, "tsv", "tsvector"),
                col(1, 3, "d", "jsonb"),
            ],
            indexes,
            ..RawCatalog::default()
        };
        let pulled = assemble(&raw(vec![
            gin(10, "doc_tsv", 2, ""),
            gin(11, "doc_d", 3, ""),
        ]));
        assert!(pulled.limitations.is_empty(), "{:?}", pulled.limitations);
        let doc = &pulled.schema.tables[&TableName::new("app", "doc")];
        for name in ["doc_tsv", "doc_d"] {
            let ix = &doc.indexes[name];
            assert_eq!(ix.method, IndexMethod::Gin, "{name}");
            assert_eq!(
                ix.columns[0].opclass, None,
                "{name}: the default is no class"
            );
        }
        // Negatives, each left out by name rather than read as the default.
        for (what, ix, expected) in [
            (
                "a class of jsonb's over a tsvector",
                gin(12, "doc_x", 2, "pg_catalog.jsonb_path_ops"),
                "`tsvector` only with `tsvector_ops`",
            ),
            (
                "text has no GIN class",
                gin(13, "doc_x", 1, ""),
                "only over `jsonb` or `tsvector` columns",
            ),
        ] {
            let pulled = assemble(&raw(vec![ix]));
            assert!(
                pulled
                    .warnings
                    .iter()
                    .any(|w| w.contains("doc_x") && w.contains(expected)),
                "{what}: {:?}",
                pulled.warnings
            );
            assert!(
                !pulled.schema.tables[&TableName::new("app", "doc")]
                    .indexes
                    .contains_key("doc_x"),
                "{what}"
            );
        }
    }

    #[test]
    fn the_respelled_expressions_are_carried_through_untouched() {
        let mut column = col(1, 1, "amount", "numeric(10,2)");
        column.default = Some("(0)::numeric".to_owned());
        let mut check = constraint(1, "t_ck", 'c');
        check.definition = "CHECK ((amount >= (0)::numeric))".to_owned();
        check.expression = Some("(amount >= (0)::numeric)".to_owned());
        let mut ix = index(50, 1, "t_ix");
        ix.filter = Some("(amount IS NOT NULL)".to_owned());
        let raw = RawCatalog {
            tables: vec![table(1, "t")],
            columns: vec![column],
            constraints: vec![check],
            indexes: vec![ix],
            ..RawCatalog::default()
        };
        let pulled = assemble(&raw);
        let read = only(&pulled);
        assert_eq!(
            read.columns["amount"].value_source,
            pbps_model::ValueSource::Default("(0)::numeric".into())
        );
        assert_eq!(
            read.checks["t_ck"].expression, "(amount >= (0)::numeric)",
            "the expression, not the `CHECK (…)` clause an emitter wraps it in"
        );
        assert_eq!(
            read.indexes["t_ix"].filter.as_deref(),
            Some("(amount IS NOT NULL)")
        );
    }

    /// Kept as an opaque spelling, an unsupported type makes a schema that can
    /// be written but not loaded. Report its table as unmanaged instead.
    #[test]
    fn a_type_the_catalogue_cannot_spell_takes_its_table_out_and_is_named() {
        for spelling in [
            "app.money_amount",
            // The one that *parses* and comes back a different value: stored
            // opaque as the base `bit(3)` with no arguments, it reads back as
            // the base `bit` with the argument 3. A guard that asked only
            // whether it parses let this through.
            "bit(3)",
        ] {
            let raw = RawCatalog {
                tables: vec![table(1, "t")],
                columns: vec![col(1, 1, "when", spelling)],
                constraints: Vec::new(),
                indexes: Vec::new(),
                ..RawCatalog::default()
            };
            let pulled = assemble(&raw);
            assert!(pulled.schema.tables.is_empty(), "{spelling}");
            assert_eq!(pulled.limitations.len(), 1, "{spelling}");
            assert!(pulled.warnings[0].contains("issue #130"), "{spelling}");
            assert!(pulled.warnings[0].contains(spelling), "{spelling}");
        }

        // The negative case: a spelling the catalogue reads is carried and
        // earns nothing.
        let raw = RawCatalog {
            tables: vec![table(1, "t")],
            columns: vec![col(1, 1, "when", "timestamp with time zone")],
            constraints: Vec::new(),
            indexes: Vec::new(),
            ..RawCatalog::default()
        };
        let pulled = assemble(&raw);
        assert_eq!(
            only(&pulled).columns["when"].ty.raw().to_string(),
            "timestamp with time zone"
        );
        assert!(pulled.warnings.is_empty(), "{:?}", pulled.warnings);
    }

    /// `GENERATED BY DEFAULT` and `GENERATED ALWAYS` read back the same, and a
    /// pull that did not say so would call them equal.
    #[test]
    fn an_identity_the_model_cannot_tell_apart_is_named() {
        for (always, reported) in [(true, false), (false, true)] {
            let mut column = col(1, 1, "id", "integer");
            column.identity = Some(RawIdentity {
                always,
                seed: 5,
                increment: 2,
                min: 1,
                max: i64::from(i32::MAX),
                cycles: false,
                cache: 1,
                same_type: true,
            });
            let raw = RawCatalog {
                tables: vec![table(1, "t")],
                columns: vec![column],
                constraints: Vec::new(),
                indexes: Vec::new(),
                ..RawCatalog::default()
            };
            let pulled = assemble(&raw);
            assert_eq!(!pulled.warnings.is_empty(), reported, "always={always}");
            assert_eq!(
                only(&pulled).columns["id"].value_source,
                pbps_model::ValueSource::Identity(Identity {
                    seed: 5,
                    increment: 2,
                    options: Default::default(),
                })
            );
        }
    }

    /// A virtual generated column, or a stored one whose expression the
    /// catalog did not render, has no home in the model, and reading it back
    /// as an ordinary column would be worse than saying so (DEC-1168.1).
    #[test]
    fn a_generated_column_the_model_cannot_hold_is_named() {
        for (kind, expression, expected) in [
            ('v', Some("(id * 2)"), "virtual generated column"),
            ('s', None, "not readable"),
        ] {
            let mut column = col(1, 1, "total", "integer");
            column.generated = Some(kind);
            column.default = expression.map(str::to_owned);
            let raw = RawCatalog {
                tables: vec![table(1, "t")],
                columns: vec![column],
                constraints: Vec::new(),
                indexes: Vec::new(),
                ..RawCatalog::default()
            };
            let pulled = assemble(&raw);
            assert_eq!(pulled.limitations.len(), 1, "{kind}");
            assert!(
                pulled.warnings[0].contains(expected),
                "{:?}",
                pulled.warnings
            );
            assert_eq!(
                only(&pulled).columns["total"].value_source,
                pbps_model::ValueSource::None
            );
        }
    }

    /// **Measured**: a generated column's expression lives in `pg_attrdef`,
    /// where an ordinary default lives, so the query hands it back as one.
    /// Kept, it reads back as `DEFAULT (id * 2)` — computed once on insert,
    /// where the live column is recomputed on every write.
    #[test]
    fn a_generated_columns_expression_is_never_read_back_as_a_default() {
        let mut column = col(1, 1, "total", "integer");
        column.generated = Some('s');
        column.default = Some("(id * 2)".to_owned());
        let raw = RawCatalog {
            tables: vec![table(1, "t")],
            columns: vec![column],
            constraints: Vec::new(),
            indexes: Vec::new(),
            ..RawCatalog::default()
        };
        let pulled = assemble(&raw);
        // Held as what it is, and never also as a default (DEC-1168.1).
        let total = &only(&pulled).columns["total"];
        assert_eq!(
            total.value_source,
            pbps_model::ValueSource::Generated(pbps_model::Generated {
                expression: "(id * 2)".into(),
                stored: true
            })
        );
        assert!(pulled.limitations.is_empty(), "{:?}", pulled.warnings);
    }

    /// A key whose check can be deferred is a different key, and the model has
    /// neither word. It is left out, like every other property of an object
    /// this model cannot hold.
    #[test]
    fn a_deferrable_key_is_left_out_and_named_whatever_kind_it_is() {
        for kind in ['p', 'u', 'f'] {
            let mut c = constraint(1, "t_key", kind);
            c.columns = vec![1];
            c.ref_columns = vec![1];
            c.ref_table = Some(1);
            c.definition = "UNIQUE (a) DEFERRABLE INITIALLY DEFERRED".to_owned();
            c.deferrable = true;
            c.deferred = true;
            let raw = RawCatalog {
                tables: vec![table(1, "t")],
                columns: vec![col(1, 1, "a", "integer")],
                constraints: vec![c],
                indexes: Vec::new(),
                ..RawCatalog::default()
            };
            let pulled = assemble(&raw);
            let read = only(&pulled);
            assert!(read.primary_key.is_none(), "{kind}");
            assert!(read.unique.is_empty(), "{kind}");
            assert!(read.foreign_keys.is_empty(), "{kind}");
            assert_eq!(pulled.limitations.len(), 1, "{kind}");
            assert!(pulled.warnings[0].contains("DEFERRABLE INITIALLY DEFERRED"));
        }
    }

    /// `DEFERRABLE` without `INITIALLY DEFERRED` is still a key `SET
    /// CONSTRAINTS` can move, so it is named too — and the message says which
    /// of the two it is.
    #[test]
    fn a_deferrable_key_that_is_initially_immediate_is_named_as_that() {
        let mut c = constraint(1, "t_key", 'u');
        c.columns = vec![1];
        c.deferrable = true;
        c.deferred = false;
        let raw = RawCatalog {
            tables: vec![table(1, "t")],
            columns: vec![col(1, 1, "a", "integer")],
            constraints: vec![c],
            indexes: Vec::new(),
            ..RawCatalog::default()
        };
        let pulled = assemble(&raw);
        assert!(only(&pulled).unique.is_empty());
        assert!(
            pulled.warnings[0].contains("`DEFERRABLE`"),
            "{:?}",
            pulled.warnings
        );
        assert!(!pulled.warnings[0].contains("INITIALLY DEFERRED"));
    }

    /// A foreign key added `NOT VALID` is carried — the key is exactly what the
    /// model says — and named, because recreating it validates rows the live
    /// key legally tolerates. The same rule the check arm follows.
    #[test]
    fn a_not_valid_foreign_key_is_carried_and_named() {
        let mut fk = constraint(1, "t_fk", 'f');
        fk.columns = vec![1];
        fk.ref_columns = vec![1];
        fk.ref_table = Some(2);
        fk.validated = false;
        fk.definition = "FOREIGN KEY (a) REFERENCES app.other(x) NOT VALID".to_owned();
        let raw = RawCatalog {
            tables: vec![table(1, "t"), table(2, "other")],
            columns: vec![col(1, 1, "a", "integer"), col(2, 1, "x", "integer")],
            constraints: vec![fk],
            indexes: Vec::new(),
            ..RawCatalog::default()
        };
        let pulled = assemble(&raw);
        assert!(
            pulled.schema.tables[&TableName::new("app", "t")]
                .foreign_keys
                .contains_key("t_fk")
        );
        assert_eq!(pulled.limitations.len(), 1);
        assert!(pulled.warnings[0].contains("NOT VALID"));
    }

    /// `pg_get_constraintdef` returns the whole clause and the model holds its
    /// inside. Stored whole, an emitter that wraps it produces
    /// `CHECK (CHECK (…))`, and `amount >= 0` — what a person writes — could
    /// never converge with the live schema.
    #[test]
    fn a_check_is_stored_as_its_expression_and_not_as_the_whole_clause() {
        let mut check = constraint(1, "t_ck", 'c');
        check.definition = "CHECK ((id > 0))".to_owned();
        check.expression = Some("(id > 0)".to_owned());
        let raw = RawCatalog {
            tables: vec![table(1, "t")],
            columns: vec![col(1, 1, "id", "integer")],
            constraints: vec![check],
            indexes: Vec::new(),
            ..RawCatalog::default()
        };
        let pulled = assemble(&raw);
        assert_eq!(only(&pulled).checks["t_ck"].expression, "(id > 0)");
        assert!(pulled.warnings.is_empty(), "{:?}", pulled.warnings);
    }

    /// And a check with no readable expression is the third thing again.
    #[test]
    fn a_check_with_no_readable_expression_is_left_out_and_named() {
        let mut check = constraint(1, "t_ck", 'c');
        check.definition = "CHECK ((id > 0))".to_owned();
        check.expression = None;
        let raw = RawCatalog {
            tables: vec![table(1, "t")],
            columns: vec![col(1, 1, "id", "integer")],
            constraints: vec![check],
            indexes: Vec::new(),
            ..RawCatalog::default()
        };
        let pulled = assemble(&raw);
        assert!(only(&pulled).checks.is_empty());
        assert!(pulled.warnings[0].contains("no readable expression"));
    }

    /// `MATCH FULL` refuses a row whose referencing columns are partly null,
    /// which the default accepts. Read back as the default it is a constraint
    /// that has quietly stopped refusing them.
    #[test]
    fn a_foreign_key_whose_match_type_is_not_the_default_is_left_out_and_named() {
        for (match_type, expected) in [('s', true), ('f', false), ('p', false), ('z', false)] {
            let mut fk = constraint(1, "t_fk", 'f');
            fk.columns = vec![1];
            fk.ref_columns = vec![1];
            fk.ref_table = Some(2);
            fk.match_type = match_type;
            let raw = RawCatalog {
                tables: vec![table(1, "t"), table(2, "other")],
                columns: vec![col(1, 1, "a", "integer"), col(2, 1, "x", "integer")],
                constraints: vec![fk],
                indexes: Vec::new(),
                ..RawCatalog::default()
            };
            let pulled = assemble(&raw);
            assert_eq!(
                pulled.schema.tables[&TableName::new("app", "t")]
                    .foreign_keys
                    .contains_key("t_fk"),
                expected,
                "match type `{match_type}`"
            );
        }
    }

    /// A failed `CREATE INDEX CONCURRENTLY` leaves a row the planner will not
    /// use. Read back as an index, a declaration of the same shape compares
    /// clean and the operator has no index at all.
    #[test]
    fn an_index_the_planner_will_not_use_is_left_out_and_named() {
        let mut ix = index(50, 1, "t_ix");
        ix.valid = false;
        let raw = RawCatalog {
            tables: vec![table(1, "t")],
            columns: vec![col(1, 1, "a", "integer")],
            constraints: Vec::new(),
            indexes: vec![ix],
            ..RawCatalog::default()
        };
        let pulled = assemble(&raw);
        assert!(only(&pulled).indexes.is_empty());
        assert!(pulled.warnings[0].contains("indisvalid = false"));
    }

    /// `NULLS NOT DISTINCT` decides whether a unique key admits more than one
    /// null, and the model holds only `unique`. Both the bare index and the
    /// constraint its index enforces are left out.
    #[test]
    fn a_unique_key_that_admits_one_null_is_left_out_whichever_shape_it_has() {
        let mut ix = index(50, 1, "t_ix");
        ix.unique = true;
        ix.nulls_not_distinct = true;
        let raw = RawCatalog {
            tables: vec![table(1, "t")],
            columns: vec![col(1, 1, "a", "integer")],
            constraints: Vec::new(),
            indexes: vec![ix.clone()],
            ..RawCatalog::default()
        };
        let pulled = assemble(&raw);
        assert!(only(&pulled).indexes.is_empty());
        assert!(pulled.warnings[0].contains("NULLS NOT DISTINCT"));

        // And the same index standing behind a unique constraint.
        let mut uq = constraint(1, "t_uq", 'u');
        uq.columns = vec![1];
        uq.index_oid = Some(50);
        let raw = RawCatalog {
            tables: vec![table(1, "t")],
            columns: vec![col(1, 1, "a", "integer")],
            constraints: vec![uq],
            indexes: vec![ix],
            ..RawCatalog::default()
        };
        let pulled = assemble(&raw);
        assert!(only(&pulled).unique.is_empty());
        assert!(only(&pulled).indexes.is_empty());
        assert!(pulled.warnings.iter().any(|w| w.contains("`t_uq`")));
    }

    /// A column that is the shape `serial` makes, and nothing more, is held
    /// as a `serial`: its default is its sequence's, with no limitation, and
    /// its sequence's name only where the engine did not generate it, and its
    /// bounds, cycle and cache as options (#1921). Any other fact off that
    /// shape leaves it as the default it is, with the sequence named (#1631,
    /// DEC-1631.1).
    #[test]
    fn a_column_of_serials_shape_is_held_and_anything_else_is_named() {
        let plain = || RawSerial {
            name: "t_id_seq".to_owned(),
            exact: true,
            same_schema: true,
            same_type: true,
            same_persistence: true,
            start: 1,
            increment: 1,
            min: 1,
            max: i64::from(i32::MAX),
            cache: 1,
            cycles: false,
            users: 1,
        };
        let pull = |serial: RawSerial, nullable: bool| {
            let mut column = col(1, 1, "id", "integer");
            column.nullable = nullable;
            column.default = Some("nextval('app.t_id_seq'::regclass)".to_owned());
            column.owned_sequence = Some(serial.name.clone());
            column.serial = Some(serial);
            assemble(&RawCatalog {
                tables: vec![table(1, "t")],
                columns: vec![column],
                ..RawCatalog::default()
            })
        };

        let held = pull(plain(), false);
        let id = &only(&held).columns["id"];
        assert_eq!(
            id.value_source,
            pbps_model::ValueSource::Sequence(pbps_model::OwnedSequence::serial())
        );
        assert!(held.limitations.is_empty(), "{:?}", held.warnings);

        // A second sequence the column owns and its default does not use
        // arrives as a second row: it is still named, and the held one not.
        let twice = |serial: RawSerial| {
            let mut column = col(1, 1, "id", "integer");
            column.nullable = false;
            column.default = Some("nextval('app.t_id_seq'::regclass)".to_owned());
            column.owned_sequence = Some(serial.name.clone());
            column.serial = Some(serial);
            let mut other = column.clone();
            other.owned_sequence = Some("extra_seq".to_owned());
            assemble(&RawCatalog {
                tables: vec![table(1, "t")],
                columns: vec![column, other],
                ..RawCatalog::default()
            })
        };
        let extra = twice(plain());
        assert_eq!(extra.limitations.len(), 1, "{:?}", extra.warnings);
        assert!(
            extra.warnings[0].contains("extra_seq"),
            "{:?}",
            extra.warnings
        );
        assert!(
            !extra.warnings[0].contains("`t_id_seq`"),
            "{:?}",
            extra.warnings
        );

        let renamed = pull(
            RawSerial {
                name: "numbers".to_owned(),
                start: 100,
                increment: 5,
                ..plain()
            },
            false,
        );
        assert_eq!(
            only(&renamed).columns["id"].value_source,
            pbps_model::ValueSource::Sequence(pbps_model::OwnedSequence {
                start: 100,
                increment: 5,
                name: Some("numbers".to_owned()),
                options: Default::default(),
            })
        );

        let off_shape: [(&str, RawSerial, bool); 6] = [
            (
                "not exactly nextval",
                RawSerial {
                    exact: false,
                    ..plain()
                },
                false,
            ),
            (
                "another schema",
                RawSerial {
                    same_schema: false,
                    ..plain()
                },
                false,
            ),
            (
                "another type",
                RawSerial {
                    same_type: false,
                    ..plain()
                },
                false,
            ),
            (
                "another persistence",
                RawSerial {
                    same_persistence: false,
                    ..plain()
                },
                false,
            ),
            (
                "shared",
                RawSerial {
                    users: 2,
                    ..plain()
                },
                false,
            ),
            ("nullable", plain(), true),
        ];
        for (why, serial, nullable) in off_shape {
            let pulled = pull(serial, nullable);
            let id = &only(&pulled).columns["id"];
            assert_eq!(
                id.value_source,
                pbps_model::ValueSource::Default("nextval('app.t_id_seq'::regclass)".to_owned()),
                "{why}"
            );
            assert_eq!(pulled.limitations.len(), 1, "{why}: {:?}", pulled.warnings);
        }
        // Its bounds, cycle and cache are held, not named (#1921,
        // DEC-1921.1): a bound only where it is not the type's default.
        for (why, serial, options) in [
            (
                "cycling",
                RawSerial {
                    cycles: true,
                    ..plain()
                },
                pbps_model::SequenceOptions {
                    cycle: true,
                    ..Default::default()
                },
            ),
            (
                "cached",
                RawSerial {
                    cache: 20,
                    ..plain()
                },
                pbps_model::SequenceOptions {
                    cache: Some(20),
                    ..Default::default()
                },
            ),
            (
                "bounded",
                RawSerial {
                    max: 1000,
                    ..plain()
                },
                pbps_model::SequenceOptions {
                    max: Some(1000),
                    ..Default::default()
                },
            ),
            (
                "raised minimum",
                RawSerial {
                    min: 5,
                    start: 5,
                    ..plain()
                },
                pbps_model::SequenceOptions {
                    min: Some(5),
                    ..Default::default()
                },
            ),
        ] {
            let pulled = pull(serial, false);
            let pbps_model::ValueSource::Sequence(sequence) =
                &only(&pulled).columns["id"].value_source
            else {
                panic!("{why}: {:?}", only(&pulled).columns["id"]);
            };
            assert_eq!(sequence.options, options, "{why}");
            assert!(
                pulled.limitations.is_empty(),
                "{why}: {:?}",
                pulled.warnings
            );
        }
    }

    /// A parent's copies are not independent users of its sequence, and a
    /// partition keeps only a default that differs from its parent's
    /// (DEC-2217.1). Counts here are the catalog's non-copy user counts.
    #[test]
    fn a_partitioned_parents_serial_holds_only_its_same_column_same_text_copies() {
        let mut parent = table(1, "t");
        parent.partition_key = Some(vec!["v".into()]);
        let partitions = [2, 3].map(|oid| {
            let mut p = table(oid, &format!("p{oid}"));
            p.partition_of = Some((
                1,
                if oid == 2 {
                    "FOR VALUES FROM (0) TO (10)".into()
                } else {
                    "FOR VALUES FROM (10) TO (20)".into()
                },
            ));
            p
        });
        let mut id = col(1, 1, "id", "bigint");
        id.nullable = false;
        id.default = Some("nextval('app.t_id_seq'::regclass)".into());
        id.owned_sequence = Some("t_id_seq".into());
        id.serial = Some(RawSerial {
            name: "t_id_seq".into(),
            exact: true,
            same_schema: true,
            same_type: true,
            same_persistence: true,
            start: 1,
            increment: 1,
            min: 1,
            max: i64::MAX,
            cache: 1,
            cycles: false,
            users: 1,
        });
        let mut columns = vec![id.clone(), col(1, 2, "v", "integer")];
        for oid in [2, 3] {
            let mut copy = id.clone();
            copy.table_oid = oid;
            copy.serial = None;
            copy.owned_sequence = None;
            copy.default_sequences = Some("`app.t_id_seq`".into());
            columns.extend([copy, col(oid, 2, "v", "integer")]);
        }
        let raw = RawCatalog {
            tables: vec![parent, partitions[0].clone(), partitions[1].clone()],
            columns,
            ..Default::default()
        };
        let parent_name = TableName::new("app", "t");
        let held = assemble(&raw);
        assert!(held.limitations.is_empty(), "{:?}", held.warnings);
        assert!(matches!(
            &held.schema.tables[&parent_name].columns["id"].value_source,
            pbps_model::ValueSource::Sequence(_)
        ));
        for name in ["p2", "p3"] {
            let partition = &held.schema.tables[&TableName::new("app", name)];
            assert!(partition.columns.is_empty());
            assert!(partition.partition_of.as_ref().unwrap().columns.is_empty());
        }

        let mut shared = raw.clone();
        shared.columns[0].serial.as_mut().unwrap().users = 2;
        shared.tables.push(table(4, "ordinary"));
        let mut foreign = shared.columns[2].clone();
        foreign.table_oid = 4;
        shared.columns.push(foreign);
        let pulled = assemble(&shared);
        assert!(matches!(
            &pulled.schema.tables[&parent_name].columns["id"].value_source,
            pbps_model::ValueSource::Default(_)
        ));
        assert!(
            pulled
                .limitations
                .iter()
                .any(|l| l.detail.contains("t_id_seq"))
        );

        // Both differences are the partition's own default and must keep
        // its sequence limitation; DEC-2072.1 will omit the whole tree.
        for (default, sequence, users) in [
            ("nextval('app.other_seq'::regclass)", "`app.other_seq`", 1),
            (
                "(nextval('app.t_id_seq'::regclass) + 0)",
                "`app.t_id_seq`",
                2,
            ),
        ] {
            let mut changed = raw.clone();
            changed.columns[0].serial.as_mut().unwrap().users = users;
            changed.columns[2].default = Some(default.into());
            changed.columns[2].default_sequences = Some(sequence.into());
            let pulled = assemble(&changed);
            assert!(
                pulled.limitations.iter().any(|l| {
                    l.target == LimitationTarget::Relation(TableName::new("app", "p2"))
                        && l.detail.contains(sequence)
                }),
                "{default}: {:?}",
                pulled.warnings
            );
            if users == 2 {
                assert!(matches!(
                    &pulled.schema.tables[&parent_name].columns["id"].value_source,
                    pbps_model::ValueSource::Default(_)
                ));
            }
        }
    }

    /// A `serial` column is an `integer` with a `nextval(...)` default and a
    /// sequence beside it that this model has nowhere to put. The column is
    /// carried; the sequence is named.
    #[test]
    fn a_column_that_defaults_from_a_sequence_it_owns_is_carried_and_named() {
        let mut column = col(1, 1, "id", "integer");
        column.default = Some("nextval('app.t_id_seq'::regclass)".to_owned());
        column.owned_sequence = Some("t_id_seq".to_owned());
        let raw = RawCatalog {
            tables: vec![table(1, "t")],
            columns: vec![column],
            constraints: Vec::new(),
            indexes: Vec::new(),
            ..RawCatalog::default()
        };
        let pulled = assemble(&raw);
        assert_eq!(
            only(&pulled).columns["id"].value_source,
            pbps_model::ValueSource::Default("nextval('app.t_id_seq'::regclass)".into())
        );
        assert_eq!(pulled.limitations.len(), 1);
        assert!(pulled.warnings[0].contains("t_id_seq"));
    }

    /// A collation decides which values compare equal, so a unique key over a
    /// collated column accepts a different set of them. The column is carried
    /// — it is the type the model says — and the collation is named.
    #[test]
    fn a_column_collated_other_than_its_type_is_named() {
        let mut column = col(1, 1, "name", "text");
        column.collation = Some("C".to_owned());
        let raw = RawCatalog {
            tables: vec![table(1, "t")],
            columns: vec![column],
            constraints: Vec::new(),
            indexes: Vec::new(),
            ..RawCatalog::default()
        };
        let pulled = assemble(&raw);
        assert_eq!(only(&pulled).columns["name"].ty.raw().to_string(), "text");
        assert_eq!(pulled.limitations.len(), 1);
        assert!(pulled.warnings[0].contains("COLLATE"));
    }

    /// An identity's sequence is held whole (#1921, DEC-1921.1): its bounds
    /// where they are not the type's defaults, its cycle and its cache, with
    /// nothing named. Before, all but the seed and increment were a named
    /// limitation that read back as the engine's defaults, as they still are
    /// where the sequence is not the column's type.
    #[test]
    fn an_identity_holds_its_sequences_bounds_cycle_and_cache() {
        let default_max = i64::from(i32::MAX);
        let o = |min, max, cycle, cache| pbps_model::SequenceOptions {
            min,
            max,
            cycle,
            cache,
        };
        for (min, max, cycles, cache, held) in [
            (1, default_max, false, 1, o(None, None, false, None)),
            (5, 99, false, 1, o(Some(5), Some(99), false, None)),
            (1, default_max, true, 1, o(None, None, true, None)),
            (1, 99, false, 1, o(None, Some(99), false, None)),
            (1, default_max, false, 100, o(None, None, false, Some(100))),
        ] {
            let mut column = col(1, 1, "id", "integer");
            column.nullable = false;
            column.identity = Some(RawIdentity {
                always: true,
                seed: 1,
                increment: 1,
                min,
                max,
                cycles,
                cache,
                same_type: true,
            });
            let raw = RawCatalog {
                tables: vec![table(1, "t")],
                columns: vec![column],
                constraints: Vec::new(),
                indexes: Vec::new(),
                ..RawCatalog::default()
            };
            let pulled = assemble(&raw);
            assert!(
                pulled.warnings.is_empty(),
                "{min}..={max} cycles={cycles} cache={cache}: {:?}",
                pulled.warnings
            );
            assert_eq!(
                only(&pulled).columns["id"].value_source,
                pbps_model::ValueSource::Identity(pbps_model::Identity {
                    seed: 1,
                    increment: 1,
                    options: held,
                }),
                "{min}..={max} cycles={cycles} cache={cache}"
            );
        }
        // A sequence altered `AS` another type than its column's is named,
        // and its bounds are not read as declared for the column's type
        // (#2013 review).
        let mut column = col(1, 1, "id", "integer");
        column.nullable = false;
        column.identity = Some(RawIdentity {
            always: true,
            seed: 1,
            increment: 1,
            min: 1,
            max: i64::from(i16::MAX),
            cycles: false,
            cache: 1,
            same_type: false,
        });
        let pulled = assemble(&RawCatalog {
            tables: vec![table(1, "t")],
            columns: vec![column],
            constraints: Vec::new(),
            indexes: Vec::new(),
            ..RawCatalog::default()
        });
        assert_eq!(
            only(&pulled).columns["id"].value_source,
            pbps_model::ValueSource::Identity(pbps_model::Identity::new(1, 1))
        );
        assert!(
            pulled
                .warnings
                .iter()
                .any(|w| w.contains("not `AS` the column's type")),
            "{:?}",
            pulled.warnings
        );
    }

    /// `ON DELETE SET NULL (a)` nulls one column; `SetNull` nulls all of them.
    #[test]
    fn a_foreign_key_whose_set_action_names_columns_is_left_out_and_named() {
        let mut fk = constraint(1, "t_fk", 'f');
        fk.columns = vec![1, 2];
        fk.ref_columns = vec![1, 2];
        fk.ref_table = Some(2);
        fk.on_delete = 'n';
        fk.delete_set_columns = vec![1];
        fk.definition =
            "FOREIGN KEY (a, b) REFERENCES app.other(x, y) ON DELETE SET NULL (a)".to_owned();
        let raw = RawCatalog {
            tables: vec![table(1, "t"), table(2, "other")],
            columns: vec![
                col(1, 1, "a", "integer"),
                col(1, 2, "b", "integer"),
                col(2, 1, "x", "integer"),
                col(2, 2, "y", "integer"),
            ],
            constraints: vec![fk],
            indexes: Vec::new(),
            ..RawCatalog::default()
        };
        let pulled = assemble(&raw);
        assert!(
            pulled.schema.tables[&TableName::new("app", "t")]
                .foreign_keys
                .is_empty()
        );
        assert!(pulled.warnings[0].contains("ON DELETE SET"));
    }

    /// `text_pattern_ops` and `COLLATE "C"` answer different queries and
    /// compare different values equal, and `IndexColumn` holds a name and a
    /// direction.
    #[test]
    fn an_index_ordered_by_something_other_than_its_columns_own_is_left_out() {
        let mut ix = index(50, 1, "t_ix");
        ix.key_classes = vec!["pg_catalog.text_pattern_ops".to_owned()];
        let raw = RawCatalog {
            tables: vec![table(1, "t")],
            columns: vec![col(1, 1, "a", "text")],
            constraints: Vec::new(),
            indexes: vec![ix],
            ..RawCatalog::default()
        };
        let pulled = assemble(&raw);
        assert!(only(&pulled).indexes.is_empty());
        assert!(pulled.warnings[0].contains("operator class"));
    }

    /// An operator class parameter lives in the index column's `attoptions`,
    /// and the class reads the same with or without it, so an index that has
    /// one is left out and says so; the same index with none is held. The
    /// negative is the point: the parameterless key must keep reading.
    #[test]
    fn an_index_key_with_class_parameters_is_left_out_by_name() {
        let pulled_with = |options: &str| {
            let mut ix = index(50, 1, "t_ix");
            ix.key_options = vec![options.to_owned()];
            assemble(&RawCatalog {
                tables: vec![table(1, "t")],
                columns: vec![col(1, 1, "a", "text")],
                indexes: vec![ix],
                ..RawCatalog::default()
            })
        };
        let plain = pulled_with("");
        assert_eq!(only(&plain).indexes.len(), 1, "{:?}", plain.warnings);
        let parameterised = pulled_with("{siglen=32}");
        assert!(only(&parameterised).indexes.is_empty());
        let note = &parameterised.warnings[0];
        assert!(note.contains("operator class parameters"), "{note}");
        assert!(note.contains("siglen=32"), "{note}");
        // A short row is a key the query did not describe, which is not the
        // same as one with no parameters.
        let mut ix = index(50, 1, "t_ix");
        ix.key_options = Vec::new();
        let absent = assemble(&RawCatalog {
            tables: vec![table(1, "t")],
            columns: vec![col(1, 1, "a", "text")],
            indexes: vec![ix],
            ..RawCatalog::default()
        });
        assert!(only(&absent).indexes.is_empty());
        assert!(absent.warnings[0].contains("did not say whether"));
    }

    /// A B-tree's expression key is read back as an expression, in its
    /// place among the keys and with its direction, never as a column; a
    /// column key beside it stays a column (DEC-1169.2).
    #[test]
    fn a_btree_expression_key_is_read_back_as_an_expression() {
        let mut ix = index(50, 1, "t_ix");
        ix.has_expressions = true;
        ix.key_count = 2;
        ix.columns = vec![0, 1];
        ix.options = vec![3, 0];
        ix.key_classes = vec![String::new(), String::new()];
        ix.key_collations = vec![String::new(), String::new()];
        ix.key_options = vec![String::new(), String::new()];
        ix.key_texts = vec!["(a + 1)".to_owned(), String::new()];
        let raw = RawCatalog {
            tables: vec![table(1, "t")],
            columns: vec![col(1, 1, "a", "integer")],
            indexes: vec![ix],
            ..RawCatalog::default()
        };
        let pulled = assemble(&raw);
        assert!(pulled.limitations.is_empty(), "{:?}", pulled.warnings);
        let read = &only(&pulled).indexes["t_ix"];
        assert_eq!(
            read.columns[0].key,
            pbps_model::IndexKey::Expression("(a + 1)".into())
        );
        assert!(read.columns[0].descending);
        assert_eq!(
            read.columns[1].key,
            pbps_model::IndexKey::Column("a".into())
        );
        // Negative: an expression is not a column, whatever its text.
        assert_eq!(read.columns[0].key.column(), None);
        assert_eq!(read.column_keys(), None);
    }

    /// A `pg_catalog` collation of a column key is read, as the bare name; the
    /// column's own reads as none (DEC-2448.2).
    #[test]
    fn a_pg_catalog_key_collation_is_read_and_the_columns_own_is_not() {
        let read = |collations: &[&str]| {
            let mut ix = index(50, 1, "t_ix");
            ix.key_collations = collations.iter().map(|c| (*c).to_owned()).collect();
            assemble(&RawCatalog {
                tables: vec![table(1, "t")],
                columns: vec![col(1, 1, "a", "text")],
                indexes: vec![ix],
                ..RawCatalog::default()
            })
        };
        let held = read(&["pg_catalog.C"]);
        let key = &held
            .schema
            .tables
            .values()
            .next()
            .unwrap()
            .indexes
            .values()
            .next()
            .unwrap()
            .columns[0];
        assert_eq!(key.collation.as_deref(), Some("C"));
        let own = read(&[""]);
        let key = &own
            .schema
            .tables
            .values()
            .next()
            .unwrap()
            .indexes
            .values()
            .next()
            .unwrap()
            .columns[0];
        assert_eq!(key.collation, None);
    }

    /// Negative: a collation the model does not hold leaves the index out and
    /// says why, whatever the class: one of another schema, `default` where the
    /// column's own is not, an expression key's, and a key the query did not
    /// describe (DEC-2448.2).
    #[test]
    fn an_index_under_a_collation_the_model_does_not_hold_is_left_out() {
        for (collation, expression, expected) in [
            ("public.mine", false, "does not hold"),
            ("pg_catalog.default", false, "does not hold"),
            ("pg_catalog.C", true, "expression key"),
        ] {
            let mut ix = index(50, 1, "t_ix");
            ix.key_collations = vec![collation.to_owned()];
            if expression {
                ix.columns = vec![0];
                ix.has_expressions = true;
                ix.key_texts = vec!["lower(a)".to_owned()];
            }
            let pulled = assemble(&RawCatalog {
                tables: vec![table(1, "t")],
                columns: vec![col(1, 1, "a", "text")],
                indexes: vec![ix],
                ..RawCatalog::default()
            });
            assert!(
                pulled.schema.tables.values().all(|t| t.indexes.is_empty()),
                "{collation}"
            );
            assert!(
                pulled.warnings.iter().any(|w| w.contains(expected)),
                "{collation}: {:?}",
                pulled.warnings
            );
        }
        let mut ix = index(50, 1, "t_ix");
        ix.key_collations = Vec::new();
        let pulled = assemble(&RawCatalog {
            tables: vec![table(1, "t")],
            columns: vec![col(1, 1, "a", "text")],
            indexes: vec![ix],
            ..RawCatalog::default()
        });
        assert!(
            pulled
                .warnings
                .iter()
                .any(|w| w.contains("did not say which collation"))
        );
    }

    /// An exclusion constraint is read from its constraint row and the index row
    /// `conindid` names, one operator per key; every doubt leaves it out and names
    /// it, never reads a weaker constraint (DEC-2448.3).
    #[test]
    fn an_exclusion_constraint_is_read_whole_or_left_out_by_name() {
        let build = |tweak: &dyn Fn(&mut RawConstraint, &mut RawIndex)| {
            let mut x = constraint(1, "t_x", 'x');
            x.index_oid = Some(50);
            x.exclusion_op_schemas = vec!["pg_catalog".into()];
            x.exclusion_op_names = vec!["&&".into()];
            x.exclusion_op_extensions = vec![String::new()];
            x.exclusion_op_count = 1;
            x.definition = "EXCLUDE USING gist (...)".into();
            let mut ix = index(50, 1, "t_x");
            ix.exclusion = true;
            ix.method = "gist".to_owned();
            ix.columns = vec![0, 2];
            ix.key_count = 1;
            ix.options = vec![0];
            ix.has_expressions = true;
            ix.key_texts = vec!["int4range(a, a)".to_owned()];
            ix.filter = Some("(a > 0)".to_owned());
            ix.reloptions = vec!["fillfactor=70".to_owned()];
            tweak(&mut x, &mut ix);
            assemble(&RawCatalog {
                tables: vec![table(1, "t")],
                columns: vec![col(1, 1, "a", "integer"), col(1, 2, "note", "text")],
                constraints: vec![x],
                indexes: vec![ix],
                ..RawCatalog::default()
            })
        };
        // Held whole: the method, the operator, the payload, the predicate,
        // the parameters and the timing, and not also as an index of its own.
        let held = build(&|x, _| x.deferrable = true);
        let table = only(&held);
        assert!(table.indexes.is_empty(), "{:?}", held.warnings);
        let x = &table.exclude["t_x"];
        assert_eq!(x.method, IndexMethod::Gist);
        assert_eq!(x.keys.len(), 1);
        assert_eq!(x.keys[0].operator.raw().to_string(), "&&");
        assert_eq!(x.include, vec![pbps_model::ColumnName::from("note")]);
        assert_eq!(x.filter.as_deref(), Some("(a > 0)"));
        assert_eq!(x.storage_parameters["fillfactor"], "70");
        assert_eq!(x.timing, pbps_model::ExclusionTiming::DeferrableImmediate);
        assert!(held.warnings.is_empty(), "{:?}", held.warnings);
        // Negatives: each is left out with a note, and is not an index either.
        type Tweak<'a> = &'a dyn Fn(&mut RawConstraint, &mut RawIndex);
        let cases: [(&str, Tweak<'_>, &str); 8] = [
            (
                "one operator short",
                &|x, _| x.exclusion_op_count = 0,
                "operator(s) for 1 key",
            ),
            (
                "a lost operator in the join",
                &|x, _| x.exclusion_op_names.clear(),
                "operator(s) for 1 key",
            ),
            (
                "an operator of another schema that no package owns",
                &|x, _| x.exclusion_op_schemas = vec!["ext".into()],
                "which no package owns",
            ),
            (
                "an operator of a package the project does not manage",
                &|x, _| {
                    x.exclusion_op_schemas = vec!["ext".into()];
                    x.exclusion_op_extensions = vec!["pg_trgm".into()];
                },
                "pbps pull --extension pg_trgm",
            ),
            (
                "not validated",
                &|x, _| x.validated = false,
                "not a validated",
            ),
            (
                "deferred without being deferrable",
                &|x, _| x.deferred = true,
                "INITIALLY DEFERRED",
            ),
            (
                "a method that cannot be read",
                &|_, ix| ix.method = "hash".to_owned(),
                "uses the `hash` method",
            ),
            (
                "no backing index",
                &|x, _| x.index_oid = Some(99),
                "no backing index",
            ),
        ];
        for (what, tweak, expected) in cases {
            let pulled = build(tweak);
            assert!(only(&pulled).exclude.is_empty(), "{what}");
            assert!(only(&pulled).indexes.is_empty(), "{what}");
            assert!(
                pulled.warnings.iter().any(|w| w.contains(expected)),
                "{what}: {:?}",
                pulled.warnings
            );
        }
        // The timing words are the engine's three states.
        for (deferrable, deferred, expected) in [
            (false, false, pbps_model::ExclusionTiming::Immediate),
            (true, true, pbps_model::ExclusionTiming::DeferrableDeferred),
        ] {
            let pulled = build(&|x, _| {
                x.deferrable = deferrable;
                x.deferred = deferred;
            });
            assert_eq!(only(&pulled).exclude["t_x"].timing, expected);
        }
    }

    /// A partition's own exclusion constraint is read as a table's, with its parent's columns
    /// lent, and is not also an index of its own; its parameters are the partition's. A clone
    /// the engine made of its parent's (and one it took from the partition on `ATTACH`) is a
    /// row with a `conparentid`, which the constraints query never reads (DEC-2448.7).
    /// Negatives: one left out for its doubts is left out of the partition as of a table.
    #[test]
    fn a_partitions_own_exclusion_is_read_with_its_parents_columns_and_a_clone_is_not() {
        let build = |tweak: &dyn Fn(&mut RawConstraint, &mut RawIndex)| {
            let mut parent = table(1, "t");
            parent.partition_key = Some(vec!["a".to_owned()]);
            let mut leaf = table(2, "p1");
            leaf.partition_of = Some((1, "DEFAULT".to_owned()));
            let mut x = constraint(2, "p1_own", 'x');
            x.index_oid = Some(50);
            x.exclusion_op_schemas = vec!["pg_catalog".into()];
            x.exclusion_op_names = vec!["=".into()];
            x.exclusion_op_extensions = vec![String::new()];
            x.exclusion_op_count = 1;
            x.definition = "EXCLUDE USING btree (...)".into();
            let mut ix = index(50, 2, "p1_own");
            ix.exclusion = true;
            ix.columns = vec![1];
            ix.reloptions = vec!["fillfactor=70".to_owned()];
            tweak(&mut x, &mut ix);
            assemble(&RawCatalog {
                tables: vec![parent, leaf],
                columns: vec![
                    col(1, 1, "a", "integer"),
                    col(1, 2, "b", "integer"),
                    col(2, 1, "a", "integer"),
                    col(2, 2, "b", "integer"),
                ],
                constraints: vec![x],
                indexes: vec![ix],
                ..RawCatalog::default()
            })
        };
        let held = build(&|_, _| {});
        let leaf = &held.schema.tables[&TableName::new("app", "p1")];
        assert!(held.warnings.is_empty(), "{:?}", held.warnings);
        assert_eq!(leaf.exclude.len(), 1, "{:?}", held.warnings);
        let own = &leaf.exclude["p1_own"];
        assert_eq!(own.keys[0].operator.raw().to_string(), "=");
        assert_eq!(own.storage_parameters["fillfactor"], "70");
        assert!(leaf.indexes.is_empty(), "not also an index of its own");
        assert!(leaf.columns.is_empty(), "its columns stay its parent's");
        assert!(
            held.schema.tables[&TableName::new("app", "t")]
                .exclude
                .is_empty()
        );
        // An index that does not back an exclusion is left out of the partition, as of a table.
        let doubtful = build(&|_, ix| ix.exclusion = false);
        let leaf = &doubtful.schema.tables[&TableName::new("app", "p1")];
        assert!(leaf.exclude.is_empty());
        assert!(
            doubtful
                .warnings
                .iter()
                .any(|w| w.contains("is not a validated exclusion constraint")),
            "{:?}",
            doubtful.warnings
        );
        // A constraint not validated, or one of no operator, is left out by name as well.
        for tweak in [
            &(|x: &mut RawConstraint, _: &mut RawIndex| x.validated = false)
                as &dyn Fn(&mut RawConstraint, &mut RawIndex),
            &|x, _| x.exclusion_op_count = 0,
        ] {
            let left_out = build(tweak);
            assert!(
                left_out.schema.tables[&TableName::new("app", "p1")]
                    .exclude
                    .is_empty()
            );
            assert!(!left_out.warnings.is_empty());
        }
    }

    /// A key's operator class that a package owns is held when the project
    /// manages the package and the class stands in its schema (DEC-2447.14);
    /// every doubt leaves the index out and names it, the package and the command
    /// that opts it in, and never reads it as the engine's own class.
    #[test]
    fn a_package_class_is_held_when_the_package_is_managed_and_left_out_by_name_otherwise() {
        let managed: BTreeMap<pbps_model::ObjectLocalName, pbps_model::Extension> = [(
            "pg_trgm".into(),
            pbps_model::Extension {
                schema: "ext".into(),
                version: "1.6".into(),
            },
        )]
        .into();
        let build = |extensions: &BTreeMap<_, _>, tweak: &dyn Fn(&mut RawIndex)| {
            let mut ix = index(50, 1, "t_trgm");
            ix.method = "gin".to_owned();
            ix.columns = vec![2];
            ix.key_count = 1;
            ix.options = vec![0];
            ix.key_classes = vec!["ext.gin_trgm_ops".to_owned()];
            ix.key_texts = vec![String::new()];
            ix.key_collations = vec![String::new()];
            ix.key_options = vec![String::new()];
            ix.key_class_extensions = vec!["pg_trgm".to_owned()];
            tweak(&mut ix);
            assemble(&RawCatalog {
                tables: vec![table(1, "t")],
                columns: vec![col(1, 1, "id", "integer"), col(1, 2, "body", "text")],
                indexes: vec![ix],
                extensions: extensions.clone(),
                ..RawCatalog::default()
            })
        };
        // Held: a `text` column under GIN, which the method holds over `jsonb` only.
        let held = build(&managed, &|_| {});
        let ix = &only(&held).indexes["t_trgm"];
        assert_eq!(
            ix.columns[0].opclass,
            Some(OpClassRef::in_schema("ext", "gin_trgm_ops"))
        );
        assert!(held.warnings.is_empty(), "{:?}", held.warnings);
        // Negatives, each left out with a note that names why.
        type Tweak<'a> = &'a dyn Fn(&mut RawIndex);
        let cases: [(&str, Option<&BTreeMap<_, _>>, Tweak<'_>, &str); 6] = [
            (
                "a package the project does not manage",
                Some(&BTreeMap::new()),
                &|_| {},
                "pbps pull --extension pg_trgm",
            ),
            (
                "a class no package owns",
                None,
                &|ix| ix.key_class_extensions = vec![String::new()],
                "which no package owns",
            ),
            (
                "a class outside its package's schema",
                None,
                &|ix| ix.key_classes = vec!["other.gin_trgm_ops".to_owned()],
                "outside its schema",
            ),
            (
                "a catalog that did not say who owns it",
                None,
                &|ix| ix.key_class_extensions.clear(),
                "did not say which package",
            ),
            (
                "a class with parameters",
                None,
                &|ix| ix.key_options = vec!["{siglen=32}".to_owned()],
                "operator class parameters",
            ),
            (
                "a method that holds no provider class",
                None,
                &|ix| ix.method = "brin".to_owned(),
                "no package provides",
            ),
        ];
        for (what, extensions, tweak, expected) in cases {
            let pulled = build(extensions.unwrap_or(&managed), tweak);
            assert!(only(&pulled).indexes.is_empty(), "{what}");
            assert!(
                pulled.warnings.iter().any(|w| w.contains(expected)),
                "{what}: {:?}",
                pulled.warnings
            );
        }
    }

    /// A GiST expression key the query answered as the default (`''`) is held
    /// with no class, whatever the engine stores for it; one the query named is
    /// still judged by that name (DEC-2448.8). The query decides which is which.
    #[test]
    fn a_gist_expression_key_is_held_bare_only_where_the_query_read_the_default() {
        let build = |class: &str| {
            let mut ix = index(50, 1, "t_expr");
            ix.method = "gist".to_owned();
            ix.columns = vec![0];
            ix.has_expressions = true;
            ix.key_count = 1;
            ix.options = vec![0];
            ix.key_classes = vec![class.to_owned()];
            ix.key_texts = vec!["point(x, y)".to_owned()];
            ix.key_collations = vec![String::new()];
            ix.key_options = vec![String::new()];
            ix.key_class_extensions = vec![String::new()];
            assemble(&RawCatalog {
                tables: vec![table(1, "t")],
                columns: vec![col(1, 1, "x", "double precision")],
                indexes: vec![ix],
                ..RawCatalog::default()
            })
        };
        let pulled = build("");
        assert!(pulled.limitations.is_empty(), "{:?}", pulled.warnings);
        assert_eq!(only(&pulled).indexes["t_expr"].columns[0].opclass, None);
        for class in ["pg_catalog.point_ops", "app.other_point_ops"] {
            let pulled = build(class);
            assert!(only(&pulled).indexes.is_empty(), "{class}");
            assert!(
                pulled.warnings.iter().any(|w| w.contains(class)),
                "{class}: {:?}",
                pulled.warnings
            );
        }
    }

    /// A GIN expression key is held exactly when it names a class a managed package
    /// provides: the declaration accepts the same keys, so an accepted index is one the
    /// pull reads back (a wrong recording otherwise: the next plan would create it
    /// again). A GIN expression under no class, or under the engine's, stays out.
    #[test]
    fn a_gin_expression_key_is_read_back_only_under_a_package_class() {
        let managed: BTreeMap<pbps_model::ObjectLocalName, pbps_model::Extension> = [(
            "pg_trgm".into(),
            pbps_model::Extension {
                schema: "ext".into(),
                version: "1.6".into(),
            },
        )]
        .into();
        let build = |class: &str, owner: &str| {
            let mut ix = index(50, 1, "t_expr");
            ix.method = "gin".to_owned();
            ix.columns = vec![0];
            ix.has_expressions = true;
            ix.key_count = 1;
            ix.options = vec![0];
            ix.key_classes = vec![class.to_owned()];
            ix.key_texts = vec!["lower(body)".to_owned()];
            ix.key_collations = vec![String::new()];
            ix.key_options = vec![String::new()];
            ix.key_class_extensions = vec![owner.to_owned()];
            assemble(&RawCatalog {
                tables: vec![table(1, "t")],
                columns: vec![col(1, 1, "body", "text")],
                indexes: vec![ix],
                extensions: managed.clone(),
                ..RawCatalog::default()
            })
        };
        let held = build("ext.gin_trgm_ops", "pg_trgm");
        let key = &only(&held).indexes["t_expr"].columns[0];
        assert_eq!(key.key.text(), "lower(body)", "{:?}", held.warnings);
        assert_eq!(
            key.opclass,
            Some(OpClassRef::in_schema("ext", "gin_trgm_ops"))
        );
        // Negatives: no class, and the engine's class, are the expression the model
        // does not hold under GIN; a class no package owns is left out by its owner.
        for (class, owner, expected) in [
            ("", "", "over an expression, which this model does not hold"),
            (
                "pg_catalog.jsonb_path_ops",
                "",
                "over an expression, which this model does not hold",
            ),
            ("ext.fake_ops", "", "which no package owns"),
        ] {
            let pulled = build(class, owner);
            assert!(only(&pulled).indexes.is_empty(), "{class}");
            assert!(
                pulled.warnings.iter().any(|w| w.contains(expected)),
                "{class}: {:?}",
                pulled.warnings
            );
        }
    }

    /// An exclusion's operator of a package is held with its schema when the
    /// project manages the package, and left out by name otherwise (DEC-2447.14).
    #[test]
    fn an_exclusion_operator_of_a_managed_package_is_held_with_its_schema() {
        let build = |managed: bool, owner: &str, schema: &str| {
            let mut x = constraint(1, "t_x", 'x');
            x.index_oid = Some(50);
            x.exclusion_op_schemas = vec![schema.to_owned()];
            x.exclusion_op_names = vec!["%".to_owned()];
            x.exclusion_op_extensions = vec![owner.to_owned()];
            x.exclusion_op_count = 1;
            let mut ix = index(50, 1, "t_x");
            ix.exclusion = true;
            ix.method = "gist".to_owned();
            ix.columns = vec![2];
            ix.key_count = 1;
            ix.options = vec![0];
            ix.key_classes = vec![String::new()];
            ix.key_texts = vec![String::new()];
            ix.key_collations = vec![String::new()];
            ix.key_options = vec![String::new()];
            ix.key_class_extensions = vec![String::new()];
            assemble(&RawCatalog {
                tables: vec![table(1, "t")],
                columns: vec![col(1, 1, "id", "integer"), col(1, 2, "name", "text")],
                constraints: vec![x],
                indexes: vec![ix],
                extensions: if managed {
                    [(
                        "pg_trgm".into(),
                        pbps_model::Extension {
                            schema: "ext".into(),
                            version: "1.6".into(),
                        },
                    )]
                    .into()
                } else {
                    BTreeMap::new()
                },
                ..RawCatalog::default()
            })
        };
        let held = build(true, "pg_trgm", "ext");
        assert_eq!(
            only(&held).exclude["t_x"].keys[0]
                .operator
                .raw()
                .to_string(),
            "ext.%",
            "{:?}",
            held.warnings
        );
        // Negatives: unmanaged, owned by no package, or standing outside the
        // package's schema; each leaves the constraint out and says why.
        for (managed, owner, schema, expected) in [
            (false, "pg_trgm", "ext", "pbps pull --extension pg_trgm"),
            (true, "", "ext", "which no package owns"),
            (
                true,
                "pg_trgm",
                "other",
                "this project does not manage it in schema `other`",
            ),
        ] {
            let pulled = build(managed, owner, schema);
            assert!(only(&pulled).exclude.is_empty(), "{owner}/{schema}");
            assert!(
                pulled.warnings.iter().any(|w| w.contains(expected)),
                "{owner}/{schema}: {:?}",
                pulled.warnings
            );
        }
    }

    /// A key the method is not held over is named for what it is, from the
    /// policy: a GIN index over an expression says so, and a B-tree over one is
    /// held (DEC-1169.2, DEC-2448.1).
    #[test]
    fn a_gin_index_over_an_expression_is_named_for_the_expression() {
        let build = |method: &str| {
            let mut ix = index(50, 1, "t_ix");
            ix.method = method.to_owned();
            ix.has_expressions = true;
            ix.columns = vec![0];
            ix.key_texts = vec!["(a)::jsonb".to_owned()];
            assemble(&RawCatalog {
                tables: vec![table(1, "t")],
                columns: vec![col(1, 1, "a", "text")],
                indexes: vec![ix],
                ..RawCatalog::default()
            })
        };
        let gin = build("gin");
        assert!(only(&gin).indexes.is_empty());
        assert!(
            gin.warnings[0].contains("is a GIN index over an expression"),
            "{:?}",
            gin.warnings
        );
        let btree = build("btree");
        assert_eq!(only(&btree).indexes.len(), 1, "{:?}", btree.warnings);
    }

    /// Every access method the model does not hold is named, with the list of
    /// the ones it does read from the policy table (DEC-2448.1).
    #[test]
    fn an_access_method_outside_the_policy_table_is_named_and_left_out() {
        for method in ["spgist", "hash", "bloom"] {
            let mut ix = index(50, 1, "t_ix");
            ix.method = method.to_owned();
            let pulled = assemble(&RawCatalog {
                tables: vec![table(1, "t")],
                columns: vec![col(1, 1, "a", "text")],
                indexes: vec![ix],
                ..RawCatalog::default()
            });
            assert!(only(&pulled).indexes.is_empty(), "{method}");
            let note = &pulled.warnings[0];
            assert!(
                note.contains(&format!("`{method}` method"))
                    && note.contains("only `btree`, `gin`, `gist` and `brin`"),
                "{method}: {note}"
            );
        }
    }

    /// A BRIN index is pulled through the policy: its options in their
    /// canonical spelling (`autosummarize=yes` reads `true`), a default class
    /// and an `inet` key included, and a held class with its key's options read
    /// from `attoptions` in their canonical spelling (DEC-2449.2); an option the
    /// method does not have here is left out and named, never read back weaker.
    #[test]
    fn a_brin_index_is_pulled_with_its_options_and_its_classes_with_theirs() {
        let build = |ty: &str, class: &str, key_options: &str, options: &[&str]| {
            let mut ix = index(50, 1, "t_ix");
            ix.method = "brin".to_owned();
            ix.key_classes = vec![class.to_owned()];
            ix.key_options = vec![key_options.to_owned()];
            ix.reloptions = options.iter().map(|o| (*o).to_owned()).collect();
            assemble(&RawCatalog {
                tables: vec![table(1, "t")],
                columns: vec![col(1, 1, "a", ty)],
                indexes: vec![ix],
                ..RawCatalog::default()
            })
        };
        for ty in ["integer", "inet", "text"] {
            let pulled = build(ty, "", "", &["pages_per_range=32", "autosummarize=yes"]);
            let held = only(&pulled).indexes.values().next().expect(ty);
            assert_eq!(held.method, IndexMethod::Brin, "{ty}");
            assert_eq!(held.storage_parameters["pages_per_range"], "32");
            assert_eq!(held.storage_parameters["autosummarize"], "true");
            assert!(pulled.warnings.is_empty(), "{ty}: {:?}", pulled.warnings);
        }
        // A class's options are the key's: octal `040` is 32, a quoted element
        // with spaces is read, an option left out is the engine's default.
        for (ty, class, options, expected) in [
            (
                "integer",
                "pg_catalog.int4_minmax_multi_ops",
                "{values_per_range=040}",
                vec![("values_per_range", "32")],
            ),
            (
                "integer",
                "pg_catalog.int4_minmax_multi_ops",
                "{\"values_per_range= 16 \"}",
                vec![("values_per_range", "16")],
            ),
            ("integer", "pg_catalog.int4_minmax_multi_ops", "", vec![]),
            (
                "integer",
                "pg_catalog.int4_bloom_ops",
                "{false_positive_rate=1e-2,n_distinct_per_range=3.0e1}",
                vec![
                    ("false_positive_rate", "0.01"),
                    ("n_distinct_per_range", "30"),
                ],
            ),
            (
                "cidr",
                "pg_catalog.inet_bloom_ops",
                "{n_distinct_per_range=-1}",
                vec![("n_distinct_per_range", "-1")],
            ),
        ] {
            let pulled = build(ty, class, options, &[]);
            let key = &only(&pulled)
                .indexes
                .values()
                .next()
                .expect(options)
                .columns[0];
            assert_eq!(
                key.opclass.as_ref().map(|c| c.name()),
                class.strip_prefix("pg_catalog."),
                "{options}"
            );
            let got: Vec<(&str, &str)> = key
                .opclass_parameters
                .iter()
                .map(|(n, v)| (n.as_str(), v.as_str()))
                .collect();
            assert_eq!(got, expected, "{options}");
            assert!(
                pulled.warnings.is_empty(),
                "{options}: {:?}",
                pulled.warnings
            );
        }
        // Negatives: each leaves the index out and names why. Options the class
        // has none of, an option of another family, a value out of the engine's
        // bounds, a duplicate or malformed entry, a class this model does not hold
        // for the type, and options with no class.
        for (ty, class, options, expected) in [
            (
                "integer",
                "pg_catalog.int4_minmax_multi_ops",
                "{false_positive_rate=0.01}",
                "takes `values_per_range`",
            ),
            (
                "integer",
                "pg_catalog.int4_minmax_multi_ops",
                "{values_per_range=7}",
                "outside 8 to 256",
            ),
            (
                "integer",
                "pg_catalog.int4_bloom_ops",
                "{false_positive_rate=0x1}",
                "not a value",
            ),
            (
                "integer",
                "pg_catalog.int4_minmax_multi_ops",
                "{values_per_range=16,values_per_range=17}",
                "could not be read",
            ),
            (
                "integer",
                "pg_catalog.int4_minmax_multi_ops",
                "values_per_range=16",
                "could not be read",
            ),
            (
                "integer",
                "pg_catalog.int4_minmax_multi_ops",
                "{values_per_range}",
                "could not be read",
            ),
            (
                "integer",
                "pg_catalog.int8_bloom_ops",
                "",
                "this model holds BRIN over `integer` only with",
            ),
            (
                "inet",
                "pg_catalog.inet_minmax_ops",
                "{values_per_range=16}",
                "takes no options",
            ),
            (
                "integer",
                "",
                "{values_per_range=16}",
                "holds only on an engine class of a family",
            ),
            ("integer", "ext.int4_bloom_ops", "", "a schema owns"),
        ] {
            let pulled = build(ty, class, options, &[]);
            assert!(only(&pulled).indexes.is_empty(), "{class} {options}");
            assert!(
                pulled.warnings.iter().any(|w| w.contains(expected)),
                "{class} {options}: {:?}",
                pulled.warnings
            );
        }
        let other = build("integer", "", "", &["fillfactor=50"]);
        assert!(
            only(&other)
                .indexes
                .values()
                .all(|ix| !ix.storage_parameters.contains_key("fillfactor")),
            "{:?}",
            other.warnings
        );
        assert!(!other.warnings.is_empty());
    }

    /// An expression key is a BRIN key under any class of the method, read
    /// from its own `attoptions`: the model cannot read its type, so the engine
    /// judged the class; a column of a type BRIN is not held over is left out
    /// whatever its class (DEC-2449.2).
    #[test]
    fn a_brin_expression_key_keeps_its_class_and_options_and_an_unheld_column_type_is_left_out() {
        let build = |ty: &str, expression: bool, class: &str, options: &str| {
            let mut ix = index(50, 1, "t_ix");
            ix.method = "brin".to_owned();
            if expression {
                ix.columns = vec![0];
                ix.has_expressions = true;
                ix.key_texts = vec!["(a + 1)".to_owned()];
            }
            ix.key_classes = vec![class.to_owned()];
            ix.key_options = vec![options.to_owned()];
            assemble(&RawCatalog {
                tables: vec![table(1, "t")],
                columns: vec![col(1, 1, "a", ty)],
                indexes: vec![ix],
                ..RawCatalog::default()
            })
        };
        let pulled = build(
            "integer",
            true,
            "pg_catalog.int8_bloom_ops",
            "{n_distinct_per_range=5}",
        );
        let key = &only(&pulled).indexes.values().next().expect("held").columns[0];
        assert_eq!(key.key.expression(), Some("(a + 1)"));
        assert_eq!(key.opclass_parameters["n_distinct_per_range"], "5");
        // Negatives: a class no BRIN key type holds, and a column BRIN has no class for.
        let nope = build("integer", true, "pg_catalog.range_inclusion_ops", "");
        assert!(only(&nope).indexes.is_empty());
        assert!(
            nope.warnings
                .iter()
                .any(|w| w.contains("not an engine class of BRIN")),
            "{:?}",
            nope.warnings
        );
        let unheld = build("boolean", false, "", "");
        assert!(only(&unheld).indexes.is_empty());
        assert!(
            unheld.warnings.iter().any(|w| w.contains("only over")),
            "{:?}",
            unheld.warnings
        );
    }

    /// A class a schema owns, with nothing in the catalog that says a package
    /// owns it, is left out whole on a B-tree and on GIN, and the note says that
    /// nothing vouches for it (DEC-2447.14); the engine's own non-default class
    /// keeps its own wording.
    #[test]
    fn a_class_no_package_owns_is_left_out_and_says_so() {
        for (method, ty, class) in [
            ("btree", "text", "ext.my_ops"),
            ("gin", "jsonb", "ext.my_ops"),
        ] {
            let mut ix = index(50, 1, "t_ix");
            ix.method = method.to_owned();
            ix.key_classes = vec![class.to_owned()];
            ix.key_class_extensions = vec![String::new()];
            let pulled = assemble(&RawCatalog {
                tables: vec![table(1, "t")],
                columns: vec![col(1, 1, "a", ty)],
                indexes: vec![ix],
                ..RawCatalog::default()
            });
            assert!(only(&pulled).indexes.is_empty(), "{method}");
            let note = &pulled.warnings[0];
            assert!(
                note.contains("ext.my_ops") && note.contains("which no package owns"),
                "{method}: {note}"
            );
        }
        // Negative: the engine's own class is not "a schema's".
        let mut ix = index(50, 1, "t_ix");
        ix.key_classes = vec!["pg_catalog.text_pattern_ops".to_owned()];
        let pulled = assemble(&RawCatalog {
            tables: vec![table(1, "t")],
            columns: vec![col(1, 1, "a", "text")],
            indexes: vec![ix],
            ..RawCatalog::default()
        });
        assert!(
            !pulled.warnings[0].contains("#2447"),
            "{:?}",
            pulled.warnings
        );
    }

    /// A key constraint's `INCLUDE` payload lives on its backing index and
    /// nowhere in `pg_constraint`. The index is skipped because it *is* the
    /// constraint, so without this the payload goes with it.
    #[test]
    fn a_key_constraint_whose_index_covers_more_than_its_key_is_left_out() {
        let mut pk = constraint(1, "t_pk", 'p');
        pk.columns = vec![1];
        pk.index_oid = Some(50);
        let mut backing = index(50, 1, "t_pk");
        backing.unique = true;
        backing.primary = true;
        backing.key_count = 1;
        backing.columns = vec![1, 2];
        let raw = RawCatalog {
            tables: vec![table(1, "t")],
            columns: vec![col(1, 1, "a", "integer"), col(1, 2, "b", "integer")],
            constraints: vec![pk],
            indexes: vec![backing],
            ..RawCatalog::default()
        };
        let pulled = assemble(&raw);
        assert!(only(&pulled).primary_key.is_none());
        assert!(only(&pulled).indexes.is_empty());
        assert!(pulled.warnings[0].contains("INCLUDE"));
    }

    /// A foreign key's `conindid` is the unique index on the table it points
    /// at, not one of its own. Skipping it would drop a real index — the very
    /// one the foreign key needs to exist.
    #[test]
    fn a_foreign_keys_backing_index_belongs_to_the_referenced_table_and_stays() {
        let mut fk = constraint(2, "c_fk", 'f');
        fk.columns = vec![1];
        fk.ref_columns = vec![1];
        fk.ref_table = Some(1);
        // The referenced table's standalone unique index, which the engine
        // records here because it is what makes the key legal.
        fk.index_oid = Some(50);
        let mut referenced = index(50, 1, "p_uq");
        referenced.unique = true;
        referenced.columns = vec![1];
        referenced.key_count = 1;
        let raw = RawCatalog {
            tables: vec![table(1, "p"), table(2, "c")],
            columns: vec![col(1, 1, "a", "integer"), col(2, 1, "a", "integer")],
            constraints: vec![fk],
            indexes: vec![referenced],
            ..RawCatalog::default()
        };
        let pulled = assemble(&raw);
        let p = &pulled.schema.tables[&TableName::new("app", "p")];
        assert!(
            p.indexes.contains_key("p_uq"),
            "the referenced table's own index is not the foreign key's: {:?}",
            p.indexes
        );
        assert_eq!(
            pulled.schema.tables[&TableName::new("app", "c")]
                .foreign_keys
                .len(),
            1
        );
        assert!(pulled.warnings.is_empty(), "{:?}", pulled.warnings);
    }

    /// `NOT ENFORCED` checks nothing, ever. `NOT VALID` checks every new row.
    /// Reading the first as the second recreates a constraint that starts
    /// refusing writes the live database accepts.
    #[test]
    fn a_constraint_the_engine_does_not_enforce_is_left_out_and_named() {
        for kind in ['c', 'f', 'p', 'u'] {
            let mut c = constraint(1, "t_c", kind);
            c.columns = vec![1];
            c.expression = Some("(a > 0)".to_owned());
            c.definition = "CHECK ((a > 0)) NOT ENFORCED".to_owned();
            if kind == 'f' {
                c.ref_columns = vec![1];
                c.ref_table = Some(1);
            }
            c.enforced = false;
            let raw = RawCatalog {
                tables: vec![table(1, "t")],
                columns: vec![col(1, 1, "a", "integer")],
                constraints: vec![c],
                indexes: Vec::new(),
                ..RawCatalog::default()
            };
            let pulled = assemble(&raw);
            let t = only(&pulled);
            assert!(
                t.checks.is_empty()
                    && t.foreign_keys.is_empty()
                    && t.primary_key.is_none()
                    && t.unique.is_empty(),
                "{kind}: {t:?}"
            );
            assert!(
                pulled.warnings.iter().any(|w| w.contains("NOT ENFORCED")),
                "{kind}: {:?}",
                pulled.warnings
            );
        }
    }

    /// A default over somebody else's sequence is not a `serial`, and the
    /// dependency that records it hangs off the default rather than the column.
    #[test]
    fn a_default_over_a_sequence_the_column_does_not_own_is_carried_and_named() {
        let mut column = col(1, 1, "id", "integer");
        column.default = Some("nextval('app.s'::regclass)".to_owned());
        column.default_sequences = Some("`app.s`".to_owned());
        let raw = RawCatalog {
            tables: vec![table(1, "t")],
            columns: vec![column],
            constraints: Vec::new(),
            indexes: Vec::new(),
            ..RawCatalog::default()
        };
        let pulled = assemble(&raw);
        // Carried: the default is exactly what the model says. Named: the
        // sequence it needs is not in the pull and cannot be created from it.
        assert_eq!(
            only(&pulled).columns["id"].value_source,
            pbps_model::ValueSource::Default("nextval('app.s'::regclass)".into())
        );
        assert!(
            pulled.warnings[0].contains("does not own"),
            "{:?}",
            pulled.warnings
        );
        assert!(pulled.warnings[0].contains("`app.s`"));

        // The negative case: an ordinary default earns nothing.
        let mut plain = col(1, 1, "id", "integer");
        plain.default = Some("7".to_owned());
        let raw = RawCatalog {
            columns: vec![plain],
            ..raw
        };
        assert!(assemble(&raw).warnings.is_empty());
    }

    /// A foreign key is triggers. `DISABLE TRIGGER` stops them and leaves the
    /// catalog row saying the constraint is validated and enforced.
    #[test]
    fn a_constraint_whose_triggers_are_not_running_is_left_out_and_named() {
        let mut fk = constraint(1, "t_fk", 'f');
        fk.columns = vec![1];
        fk.ref_columns = vec![1];
        fk.ref_table = Some(1);
        fk.definition = "FOREIGN KEY (a) REFERENCES app.t(a)".to_owned();
        fk.triggers_not_ordinary = true;
        let raw = RawCatalog {
            tables: vec![table(1, "t")],
            columns: vec![col(1, 1, "a", "integer")],
            constraints: vec![fk],
            indexes: Vec::new(),
            ..RawCatalog::default()
        };
        let pulled = assemble(&raw);
        assert!(only(&pulled).foreign_keys.is_empty());
        assert!(
            pulled.warnings[0].contains("ordinary enable mode"),
            "{:?}",
            pulled.warnings
        );

        // The negative case: the same key with its triggers running is an
        // ordinary foreign key.
        let mut running = constraint(1, "t_fk", 'f');
        running.columns = vec![1];
        running.ref_columns = vec![1];
        running.ref_table = Some(1);
        let raw = RawCatalog {
            constraints: vec![running],
            ..raw
        };
        let pulled = assemble(&raw);
        assert_eq!(only(&pulled).foreign_keys.len(), 1);
        assert!(pulled.warnings.is_empty(), "{:?}", pulled.warnings);
    }

    /// A name the pull can read and the declaration format cannot write is a
    /// schema that loads back as something else, or not at all.
    #[test]
    fn a_name_that_does_not_survive_the_declaration_format_takes_its_table_out() {
        // A schema with a period in it. Legal in PostgreSQL as `"a.b"`, and
        // `a.b.t` reads back as three parts.
        let mut odd = table(1, "t");
        odd.schema = "a.b".to_owned();
        let raw = RawCatalog {
            tables: vec![odd],
            columns: vec![col(1, 1, "x", "integer")],
            constraints: Vec::new(),
            indexes: Vec::new(),
            ..RawCatalog::default()
        };
        let pulled = assemble(&raw);
        assert!(
            pulled.schema.tables.is_empty(),
            "{:?}",
            pulled.schema.tables
        );
        assert!(
            pulled.warnings[0].contains("cannot write back"),
            "{:?}",
            pulled.warnings
        );

        // And a column, addressed as `schema.table.column` by every rename
        // intent and every ids file.
        let raw = RawCatalog {
            tables: vec![table(1, "t")],
            columns: vec![col(1, 1, "a.b", "integer")],
            constraints: Vec::new(),
            indexes: Vec::new(),
            ..RawCatalog::default()
        };
        let pulled = assemble(&raw);
        assert!(
            pulled.schema.tables.is_empty(),
            "{:?}",
            pulled.schema.tables
        );
        assert!(
            pulled.warnings[0].contains("`a.b`"),
            "{:?}",
            pulled.warnings
        );

        // The negative case: ordinary names round-trip and earn nothing.
        let raw = RawCatalog {
            columns: vec![col(1, 1, "a", "integer")],
            ..raw
        };
        let pulled = assemble(&raw);
        assert_eq!(pulled.schema.tables.len(), 1);
        assert!(pulled.warnings.is_empty(), "{:?}", pulled.warnings);
    }

    /// A table the pull refuses is not a table a foreign key may point at.
    /// The referencing table is assembled on its own turn, which can come
    /// first, so the decision has to be made before anything is built.
    #[test]
    fn a_foreign_key_pointing_at_a_refused_table_is_left_out_and_named() {
        // The referencing table comes first, so its turn is taken before the
        // refused one's would have been.
        let mut target = table(2, "t");
        target.schema = "a.b".to_owned();
        let mut fk = constraint(1, "c_fk", 'f');
        fk.columns = vec![1];
        fk.ref_columns = vec![1];
        fk.ref_table = Some(2);
        let raw = RawCatalog {
            tables: vec![table(1, "c"), target],
            columns: vec![col(1, 1, "a", "integer"), col(2, 1, "a", "integer")],
            constraints: vec![fk],
            indexes: Vec::new(),
            ..RawCatalog::default()
        };
        let pulled = assemble(&raw);
        assert_eq!(pulled.schema.tables.len(), 1, "{:?}", pulled.schema.tables);
        assert!(
            pulled.schema.tables[&TableName::new("app", "c")]
                .foreign_keys
                .is_empty(),
            "a key pointing at a table that is not in the pull is not a key"
        );
        // Both facts reach the operator: the table that could not be written,
        // and the key that could not be kept because of it.
        assert!(
            pulled
                .warnings
                .iter()
                .any(|w| w.contains("cannot write back")),
            "{:?}",
            pulled.warnings
        );
        assert!(
            pulled.warnings.iter().any(|w| w.contains("c_fk")),
            "{:?}",
            pulled.warnings
        );

        // The negative case: the same key at a table whose name round-trips.
        let raw = RawCatalog {
            tables: vec![table(1, "c"), table(2, "t")],
            ..raw
        };
        let pulled = assemble(&raw);
        assert_eq!(
            pulled.schema.tables[&TableName::new("app", "c")]
                .foreign_keys
                .len(),
            1
        );
        assert!(pulled.warnings.is_empty(), "{:?}", pulled.warnings);
    }

    /// A foreign key is legal only against a uniqueness that is there. When the
    /// key constraint enforcing it is left out — here for an `INCLUDE` payload
    /// — the key has nothing to point at, and the schema described cannot be
    /// built.
    #[test]
    fn a_foreign_key_whose_referenced_uniqueness_was_left_out_goes_with_it() {
        // The referencing table is first, so its turn comes before the
        // referenced table's constraint has been decided.
        let mut fk = constraint(1, "c_fk", 'f');
        fk.columns = vec![1];
        fk.ref_columns = vec![1];
        fk.ref_table = Some(2);
        fk.index_oid = Some(50);
        let mut pk = constraint(2, "p_pk", 'p');
        pk.columns = vec![1];
        pk.index_oid = Some(50);
        let mut backing = index(50, 2, "p_pk");
        backing.unique = true;
        backing.primary = true;
        backing.key_count = 1;
        backing.columns = vec![1, 2];
        let raw = RawCatalog {
            tables: vec![table(1, "c"), table(2, "p")],
            columns: vec![
                col(1, 1, "a", "integer"),
                col(2, 1, "a", "integer"),
                col(2, 2, "b", "integer"),
            ],
            constraints: vec![fk, pk],
            indexes: vec![backing],
            ..RawCatalog::default()
        };
        let pulled = assemble(&raw);
        assert!(
            pulled.schema.tables[&TableName::new("app", "p")]
                .primary_key
                .is_none()
        );
        assert!(
            pulled.schema.tables[&TableName::new("app", "c")]
                .foreign_keys
                .is_empty(),
            "a key against a uniqueness that is not in the pull is not a key"
        );
        assert!(
            pulled.warnings.iter().any(|w| w.contains("INCLUDE")),
            "{:?}",
            pulled.warnings
        );
        assert!(
            pulled
                .warnings
                .iter()
                .any(|w| w.contains("uniqueness on the referenced table")),
            "{:?}",
            pulled.warnings
        );

        // The negative case: the same key against a primary key that survives.
        let mut pk = constraint(2, "p_pk", 'p');
        pk.columns = vec![1];
        pk.index_oid = Some(50);
        let mut backing = index(50, 2, "p_pk");
        backing.unique = true;
        backing.primary = true;
        backing.key_count = 1;
        backing.columns = vec![1];
        let mut fk = constraint(1, "c_fk", 'f');
        fk.columns = vec![1];
        fk.ref_columns = vec![1];
        fk.ref_table = Some(2);
        fk.index_oid = Some(50);
        let raw = RawCatalog {
            constraints: vec![fk, pk],
            indexes: vec![backing],
            ..raw
        };
        let pulled = assemble(&raw);
        assert_eq!(
            pulled.schema.tables[&TableName::new("app", "c")]
                .foreign_keys
                .len(),
            1
        );
        assert!(pulled.warnings.is_empty(), "{:?}", pulled.warnings);
    }

    /// The round trip is asked of the value that is stored, and it asks for
    /// equality. Parsing is not the question: a spelling can parse into a
    /// different type than the one written out.
    #[test]
    fn a_type_that_parses_back_as_a_different_value_does_not_survive() {
        // Opaque, because this catalogue does not hold `bit`. Written out and
        // read back it is `bit` with an argument, which is not this value.
        let opaque = stored_type("bit(3)").expect_err("the catalogue cannot read it");
        assert_eq!(opaque.base, "bit(3)");
        assert!(opaque.args.is_empty());
        assert!(
            ColumnType::from_str(&String::from(opaque.clone())).is_ok(),
            "it parses, which is why parsing was the wrong question"
        );
        assert!(!survives_the_declaration(&opaque));

        // Other unsupported spellings cannot survive as opaque values either.
        for spelling in ["app.money_amount", "bit varying(3)"] {
            let opaque = stored_type(spelling).expect_err(spelling);
            assert!(!survives_the_declaration(&opaque), "{spelling}");
        }

        // The negative case: a type the catalogue reads survives, and so does
        // one it reads with arguments.
        for spelling in [
            "integer",
            "numeric(10,2)",
            "timestamp with time zone",
            "timestamp(3) with time zone",
            "timestamp(3) without time zone",
            "time(3) with time zone",
            "time(3) without time zone",
        ] {
            let ty = stored_type(spelling).expect(spelling);
            assert!(survives_the_declaration(&ty), "{spelling}");
        }
    }

    /// A `NO INHERIT` check stops at this table; an ordinary one reaches every
    /// table that inherits from it.
    #[test]
    fn a_check_that_stops_at_this_table_is_left_out_and_named() {
        let mut c = constraint(1, "t_ck", 'c');
        c.expression = Some("(a > 0)".to_owned());
        c.definition = "CHECK ((a > 0)) NO INHERIT".to_owned();
        c.no_inherit = true;
        let raw = RawCatalog {
            tables: vec![table(1, "t")],
            columns: vec![col(1, 1, "a", "integer")],
            constraints: vec![c],
            indexes: Vec::new(),
            ..RawCatalog::default()
        };
        let pulled = assemble(&raw);
        assert!(only(&pulled).checks.is_empty());
        assert!(
            pulled.warnings[0].contains("NO INHERIT"),
            "{:?}",
            pulled.warnings
        );

        // The negative case: the same check without the flag is an ordinary
        // one, carried and unremarked.
        let mut ordinary = constraint(1, "t_ck", 'c');
        ordinary.expression = Some("(a > 0)".to_owned());
        let raw = RawCatalog {
            constraints: vec![ordinary],
            ..raw
        };
        let pulled = assemble(&raw);
        assert_eq!(only(&pulled).checks.len(), 1);
        assert!(pulled.warnings.is_empty(), "{:?}", pulled.warnings);
    }

    /// A temporal key keeps an ordinary key's `contype`, so nothing but
    /// `conperiod` tells them apart.
    #[test]
    fn a_temporal_key_is_left_out_and_named_rather_than_read_as_an_ordinary_one() {
        for kind in ['p', 'u', 'f'] {
            let mut c = constraint(1, "t_pk", kind);
            c.columns = vec![1, 2];
            c.definition = "PRIMARY KEY (id, valid WITHOUT OVERLAPS)".to_owned();
            if kind == 'f' {
                c.ref_columns = vec![1, 2];
                c.ref_table = Some(1);
            }
            c.period = true;
            let raw = RawCatalog {
                tables: vec![table(1, "t")],
                columns: vec![col(1, 1, "id", "integer"), col(1, 2, "valid", "daterange")],
                constraints: vec![c],
                indexes: Vec::new(),
                ..RawCatalog::default()
            };
            let pulled = assemble(&raw);
            let t = only(&pulled);
            assert!(
                t.primary_key.is_none() && t.unique.is_empty() && t.foreign_keys.is_empty(),
                "{kind}: {t:?}"
            );
            assert!(
                pulled.warnings.iter().any(|w| w.contains("temporal")),
                "{kind}: {:?}",
                pulled.warnings
            );
            // The negative case: the same constraint without the flag is an
            // ordinary key, and reporting it would be noise nobody reads.
            let mut ordinary = constraint(1, "t_pk", kind);
            ordinary.columns = vec![1, 2];
            if kind == 'f' {
                ordinary.ref_columns = vec![1, 2];
                ordinary.ref_table = Some(1);
            }
            let raw = RawCatalog {
                constraints: vec![ordinary],
                ..raw
            };
            let ordinary = assemble(&raw);
            assert!(
                !ordinary.warnings.iter().any(|w| w.contains("temporal")),
                "{kind}: {:?}",
                ordinary.warnings
            );
        }
    }

    /// Every limitation carries its table, so a caller can tell drift inside
    /// the managed set from a fact about somebody else's table.
    #[test]
    fn every_limitation_names_the_table_it_belongs_to() {
        let mut column = col(2, 1, "total", "integer");
        column.generated = Some('v');
        let raw = RawCatalog {
            tables: vec![table(1, "plain"), table(2, "odd")],
            columns: vec![col(1, 1, "a", "integer"), column],
            constraints: Vec::new(),
            indexes: Vec::new(),
            ..RawCatalog::default()
        };
        let pulled = assemble(&raw);
        assert_eq!(pulled.limitations.len(), 1);
        assert_eq!(
            pulled.limitations[0].target.object_name(),
            TableName::new("app", "odd")
        );
        assert_eq!(pulled.warnings.len(), pulled.limitations.len());
    }

    /// An index's placement is named on the table it is on (DEC-3530.1): the
    /// ones the declarations hold, the ones behind a constraint, and a
    /// partition's clone, which no declaration writes and a rebuild moves.
    #[test]
    fn every_index_in_a_tablespace_is_named_on_its_table() {
        let placed = |oid, table_oid, name: &str| {
            let mut placed = index(oid, table_oid, name);
            placed.tablespace = Some("space".to_owned());
            placed
        };
        let mut pk = constraint(1, "t_pkey", 'p');
        pk.columns = vec![1];
        pk.index_oid = Some(50);
        let mut backing = placed(50, 1, "t_pkey");
        backing.unique = true;
        backing.primary = true;
        let mut parent = table(2, "p");
        parent.partition_key = Some(vec!["id".to_owned()]);
        let mut partition = table(3, "p1");
        partition.partition_of = Some((2, "FOR VALUES FROM (0) TO (10)".to_owned()));
        let mut clone = placed(53, 3, "p1_id_idx");
        clone.attached = true;
        let mut id = col(1, 1, "id", "integer");
        id.nullable = false;
        let mut raw = RawCatalog {
            tables: vec![table(1, "t"), parent, partition],
            columns: vec![id, col(2, 1, "id", "integer"), col(3, 1, "id", "integer")],
            constraints: vec![pk],
            indexes: vec![
                backing,
                placed(51, 1, "t_id_idx"),
                index(52, 1, "t_stays_idx"),
                placed(54, 2, "p_id_idx"),
                clone,
            ],
            ..RawCatalog::default()
        };
        let mut named: Vec<(TableName, String)> = assemble(&raw)
            .limitations
            .into_iter()
            .map(|l| (l.target.object_name(), l.detail))
            .collect();
        let mut expected = [
            ("p", "p_id_idx"),
            ("p1", "p1_id_idx"),
            ("t", "t_id_idx"),
            ("t", "t_pkey"),
        ]
        .map(|(table, index)| {
            (
                TableName::new("app", table),
                format!(
                    "index `{index}` on `app.{table}` uses TABLESPACE `space`, \
                     which the declarations do not hold"
                ),
            )
        });
        named.sort();
        expected.sort();
        assert_eq!(named, expected);

        // The default tablespace is no placement.
        for index in &mut raw.indexes {
            index.tablespace = None;
        }
        assert!(assemble(&raw).limitations.is_empty());
    }

    /// A table with nothing on it is a table, not a warning. The negative case
    /// for every rule above.
    #[test]
    fn an_ordinary_table_produces_no_warning_at_all() {
        let mut pk = constraint(1, "t_pk", 'p');
        pk.columns = vec![1];
        pk.index_oid = Some(50);
        let mut backing = index(50, 1, "t_pk");
        backing.unique = true;
        backing.primary = true;
        let mut column = col(1, 1, "id", "integer");
        column.nullable = false;
        let raw = RawCatalog {
            tables: vec![table(1, "t")],
            columns: vec![column, col(1, 2, "note", "text")],
            constraints: vec![pk],
            indexes: vec![backing],
            ..RawCatalog::default()
        };
        let pulled = assemble(&raw);
        assert!(pulled.warnings.is_empty(), "{:?}", pulled.warnings);
        assert!(pulled.limitations.is_empty());
        let read = only(&pulled);
        assert_eq!(read.columns.len(), 2);
        assert!(!read.columns["id"].nullable);
        assert!(read.columns["note"].nullable);
        assert!(read.indexes.is_empty());
    }
    #[test]
    fn serial_sequence_ownership_is_recorded_under_the_column_target() {
        let mut raw = serial_grant_catalog();
        for name in ["t_id_seq", "custom_seq", "unowned_seq"] {
            raw.owners.push(RawOwner {
                schema: "app".into(),
                object: Some(name.into()),
                kind: GrantedKind::Relation('S'),
                routine_oid: None,
                owner: "deployer".into(),
            });
        }
        let pulled = assemble(&raw);
        assert_eq!(pulled.owners.len(), 2);
        for target in ["sequence::app.t.id", "sequence::app.t.other"] {
            assert_eq!(
                pulled.owners[&target.parse().unwrap()],
                pbps_model::RoleName::from("deployer")
            );
        }
        assert!(
            !pulled
                .owners
                .contains_key(&"app.unowned_seq".parse().unwrap())
        );
    }

    /// A base type a package owns is held as a reference and its package is
    /// recorded for the caller that selects the managed packages; a base type no
    /// package owns, an undefined one and the array of one are treated as the
    /// rest of the kinds are (DEC-2447.12).
    #[test]
    fn a_base_type_a_package_owns_is_held_and_names_its_package() {
        let provided = |extension: Option<&str>, defined: bool, array: bool| {
            let mut raw = col(1, 1, "v", "ext.citext");
            raw.user_type = Some(RawUserType {
                schema: "ext".into(),
                name: "citext".into(),
                kind: "b".into(),
                defined,
                relkind: None,
                extension: extension.map(str::to_owned),
                modified: false,
                array,
            });
            raw
        };
        let held = column_type(&provided(Some("citext"), true, false)).unwrap();
        assert_eq!(held.raw().to_string(), "ext.citext");
        let array = column_type(&provided(Some("citext"), true, true)).unwrap();
        assert_eq!(array.raw().to_string(), "ext.citext[]");
        // Negative: no package owns it, or it is not defined.
        assert!(column_type(&provided(None, true, false)).is_err());
        assert!(column_type(&provided(Some("citext"), false, false)).is_err());
        let raw = RawCatalog {
            tables: vec![table(1, "t")],
            columns: vec![provided(Some("citext"), true, false)],
            ..RawCatalog::default()
        };
        let pulled = assemble(&raw);
        assert_eq!(
            pulled.provided_types.get(&"ext.citext".parse().unwrap()),
            Some(&"citext".into())
        );
        let none = assemble(&RawCatalog {
            tables: vec![table(1, "t")],
            columns: vec![provided(None, true, false)],
            ..RawCatalog::default()
        });
        assert!(none.provided_types.is_empty());
        // A modifier (`t(5)`, `atttypmod <> -1`) has nowhere to go on a package's
        // type: the column is not held bare, so the table is left out and named
        // like any type the catalogue cannot spell, and no package is recorded.
        let mut modified = provided(Some("citext"), true, false);
        modified.ty = "ext.citext(5)".into();
        modified.user_type.as_mut().unwrap().modified = true;
        assert!(column_type(&modified).is_err());
        let pulled = assemble(&RawCatalog {
            tables: vec![table(1, "t")],
            columns: vec![modified],
            ..RawCatalog::default()
        });
        assert!(pulled.provided_types.is_empty());
        assert!(
            pulled.schema.tables.is_empty(),
            "{:?}",
            pulled.schema.tables.keys().collect::<Vec<_>>()
        );
        assert!(!pulled.warnings.is_empty());
    }

    #[test]
    fn reference_identity_comes_from_catalog_parts_and_only_admitted_kinds_are_held() {
        let mut raw = col(1, 1, "v", "Mood[]");
        raw.user_type = Some(RawUserType {
            schema: "App".into(),
            name: "Mood".into(),
            kind: "e".into(),
            defined: true,
            relkind: None,
            extension: None,
            modified: false,
            array: true,
        });
        assert_eq!(
            column_type(&raw).unwrap().raw().to_string(),
            "\"App\".\"Mood\"[]"
        );
        // A base type no package owns is refused; one a package owns is held.
        for kind in ["b", "r", "m", "p"] {
            raw.user_type.as_mut().unwrap().kind = kind.into();
            assert!(column_type(&raw).is_err(), "{kind}");
            assert!(
                a_name_the_declaration_cannot_write(&TableName::new("app", "t"), &[&raw]).is_some()
            );
        }
        let info = raw.user_type.as_mut().unwrap();
        info.kind = "c".into();
        info.relkind = Some("r".into());
        assert!(column_type(&raw).is_err());
        raw.user_type.as_mut().unwrap().relkind = Some("c".into());
        assert!(column_type(&raw).is_ok());
        raw.user_type.as_mut().unwrap().defined = false;
        assert!(column_type(&raw).is_err());
    }

    #[test]
    fn catalog_local_keys_and_replica_identity_distinguish_raw_and_shown_names() {
        const RAW: &str = "part\nline\\slash\u{200b}";
        const SHOWN: &str = r"part\nline\\slash\u{200b}";
        let mut child = table(1, "child");
        child.replica_identity = 'i';
        child.identity_index = Some(400);
        let mut raw = RawCatalog {
            tables: vec![child, table(2, "parent")],
            columns: vec![col(1, 1, "id", "integer"), col(2, 1, "id", "integer")],
            ..Default::default()
        };
        for column in &mut raw.columns {
            column.nullable = false;
        }
        for (oid, owner, name) in [
            (200, 2, "pk_parent".to_owned()),
            (300, 1, format!("pk{RAW}")),
        ] {
            let mut pk = constraint(owner, &name, 'p');
            pk.columns = vec![1];
            pk.index_oid = Some(oid);
            raw.constraints.push(pk);
            let mut backing = index(oid, owner, &name);
            backing.unique = true;
            backing.primary = true;
            raw.indexes.push(backing);
        }
        for (i, text) in [RAW, SHOWN].into_iter().enumerate() {
            let mut unique = constraint(1, &format!("uq{text}"), 'u');
            unique.columns = vec![1];
            unique.index_oid = Some(310 + i as i64);
            raw.constraints.push(unique);
            let mut backing = index(310 + i as i64, 1, &format!("uq{text}"));
            backing.unique = true;
            raw.indexes.push(backing);
            let mut fk = constraint(1, &format!("fk{text}"), 'f');
            fk.columns = vec![1];
            fk.ref_columns = vec![1];
            fk.ref_table = Some(2);
            fk.index_oid = Some(200);
            raw.constraints.push(fk);
            let mut check = constraint(1, &format!("ck{text}"), 'c');
            check.columns = vec![1];
            check.expression = Some("id > 0".into());
            raw.constraints.push(check);
            let mut standalone = index(400 + i as i64, 1, &format!("ix{text}"));
            standalone.unique = true;
            raw.indexes.push(standalone);
        }
        let child = TableName::new("app", "child");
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
        assert_eq!(
            table.replica_identity,
            Some(ReplicaIdentity::Index(format!("ix{RAW}").into()))
        );
        raw.tables[0].identity_index = Some(401);
        let pulled = assemble(&raw);
        assert_eq!(
            pulled.schema.tables[&child].replica_identity,
            Some(ReplicaIdentity::Index(format!("ix{SHOWN}").into()))
        );

        raw.indexes
            .iter_mut()
            .find(|i| i.oid == 400)
            .unwrap()
            .columns = vec![99];
        raw.constraints
            .iter_mut()
            .find(|c| c.kind == 'f' && c.name.raw() == format!("fk{RAW}"))
            .unwrap()
            .match_type = '?';
        let pulled = assemble(&raw);
        assert!(
            !pulled.schema.tables[&child]
                .indexes
                .contains_key(format!("ix{RAW}").as_str())
        );
        assert!(
            pulled.schema.tables[&child]
                .indexes
                .contains_key(format!("ix{SHOWN}").as_str())
        );
        assert!(pulled.warnings.iter().any(|w| w == &format!(
            "index `ix{SHOWN}` on `app.child` names column number 99, which this pull did not read back. It is left out rather than read back with a column missing, because a key with fewer columns than it has is a different key."
        )), "{:?}", pulled.warnings);
        assert!(pulled.warnings.iter().any(|w| w == &format!(
            "foreign key `fk{SHOWN}` on `app.child` has the match type `?`, which this dialect does not know. It is left out rather than read back as the default one."
        )), "{:?}", pulled.warnings);
    }

    #[test]
    fn declaration_type_round_trips_compare_raw_reference_identity() {
        let user = pbps_model::TypeRef::new("app", "type\n\\\u{1b}\"名前").unwrap();
        let ty = ColumnType::reference(user.clone());
        assert!(survives_the_declaration(&ty));
        assert!(survives_the_declaration(&ty.clone().into_array()));
        let visible = ColumnType::reference(
            pbps_model::TypeRef::new("app", r#"type\n\\\u{1b}"名前"#).unwrap(),
        );
        assert!(survives_the_declaration(&visible));
        assert_ne!(visible, ty);
        let opaque = ColumnType::simple(ty.raw().to_string());
        assert!(!survives_the_declaration(&opaque));
        assert_ne!(opaque, ty);
    }

    /// The hand-written scan this reader used before it asked the dialect for
    /// the quoted case, kept as the reference the shared one must agree with.
    fn reference_after_one_identifier(text: &str) -> Option<&str> {
        let Some(mut rest) = text.strip_prefix('"') else {
            let end = text
                .find(|c: char| !pbps_dialect::continues_ident(c))
                .unwrap_or(text.len());
            return (end > 0).then(|| &text[end..]);
        };
        loop {
            let close = rest.find('"')?;
            let tail = &rest[close + 1..];
            match tail.strip_prefix('"') {
                Some(after) => rest = after,
                None => return Some(tail),
            }
        }
    }

    #[test]
    fn stepping_over_a_name_agrees_with_the_reference_on_every_short_text() {
        // Every text up to seven characters over the characters that decide
        // the answer: the quote, a name character, a dot, a space, and a
        // multi-byte character (a byte offset must stay on a boundary).
        let alphabet = ['"', 'a', '.', ' ', '\u{e9}'];
        let mut texts = vec![String::new()];
        let mut level = vec![String::new()];
        for _ in 0..7 {
            level = level
                .iter()
                .flat_map(|t| alphabet.iter().map(move |c| format!("{t}{c}")))
                .collect();
            texts.extend(level.iter().cloned());
        }
        for text in &texts {
            assert_eq!(
                after_one_identifier(text),
                reference_after_one_identifier(text),
                "{text:?}"
            );
        }
        // The shapes that matter, spelled out: a doubled quote stays inside
        // the name, and a name that never closes has no end.
        assert_eq!(after_one_identifier(r#""a""b" rest"#), Some(" rest"));
        assert_eq!(after_one_identifier(r#""a"#), None);
        assert_eq!(after_one_identifier(""), None);
    }
}
