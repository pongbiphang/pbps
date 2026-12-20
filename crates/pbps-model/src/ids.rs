//! The identity mapping: what a plan, a state snapshot and every command hold
//! of the project's identities. On disk it is split into one file per
//! declaration (`ids_tree`); this is the whole as one value, and the single
//! file `schema.ids.json` of the earlier layout was its serialization.
//!
//! It holds exactly what **cannot be derived from the declaration files**: the
//! mapping from UID to name, tombstones for deleted objects, and the moves a
//! human allowed (SPEC §5, §6). Types, nullability and index definitions are never
//! stored here — the YAML already has them, and duplicating them would only
//! create two sources of truth that can disagree.

use schemars::JsonSchema;
use std::collections::{BTreeMap, BTreeSet};

use crate::name::{ColumnRef, TableName};
use crate::uid::{Uid, UidKind};

/// The current file-format version.
///
/// It is present from version one so that a compatibility migration is possible
/// later; adding it once it is needed is already too late.
pub const CURRENT_VERSION: u32 = 1;

/// Evaluates `$body` once per uid-to-name map of an [`IdsFile`]: once for each
/// kind of thing that holds an identity.
///
/// The one place those maps are listed. A walk that spelled them out compiled
/// unchanged when extensions gained identities, and the one that was not told
/// left them out (`pbps state diff`, #2878). The destructure names every
/// field, so a new one does not compile until it is placed among the maps or
/// among what is not one.
///
/// A macro and not a method over a visitor because the maps differ in their
/// name type; the body is compiled once per map and may use `?`.
macro_rules! each_name_map {
    ($ids:expr, |$kind:ident, $map:ident| $body:expr) => {{
        let IdsFile {
            version: _,
            tables,
            columns,
            roles,
            types,
            search,
            extensions,
            tombstones: _,
            moves: _,
            rebuilds: _,
            conversions: _,
            exclusions: _,
        } = $ids;
        each_name_map!(@each $kind, $map, $body;
            Table => tables, Column => columns, Role => roles, Type => types,
            Search => search, Extension => extensions);
    }};
    // Two files side by side: the same map of each.
    ($ids:expr, $other:expr, |$map:ident, $theirs:ident| $body:expr) => {{
        let IdsFile {
            version: _,
            tables: own_tables,
            columns: own_columns,
            roles: own_roles,
            types: own_types,
            search: own_search,
            extensions: own_extensions,
            tombstones: _,
            moves: _,
            rebuilds: _,
            conversions: _,
            exclusions: _,
        } = $ids;
        let IdsFile {
            version: _,
            tables,
            columns,
            roles,
            types,
            search,
            extensions,
            tombstones: _,
            moves: _,
            rebuilds: _,
            conversions: _,
            exclusions: _,
        } = $other;
        each_name_map!(@each $map, $theirs, $body;
            own_tables => tables, own_columns => columns, own_roles => roles,
            own_types => types, own_search => search, own_extensions => extensions);
    }};
    (@each $x:ident, $y:ident, $body:expr; $($left:ident => $right:ident),+) => {
        $(
            #[allow(unused_variables)]
            {
                let ($x, $y) = (each_name_map!(@left $left), $right);
                $body;
            }
        )+
    };
    (@left Table) => { UidKind::Table };
    (@left Column) => { UidKind::Column };
    (@left Role) => { UidKind::Role };
    (@left Type) => { UidKind::Type };
    (@left Search) => { UidKind::Search };
    (@left Extension) => { UidKind::Extension };
    (@left $other:ident) => { $other };
}

/// What the identity file or a plan's final identities got wrong.
///
/// A name in a message is shown escaped by this type's own `Display`: the file
/// is committed text, and a plan carries one that nobody here wrote, so a name
/// that holds a line break or a terminal sequence must not start a line of the
/// refusal (DEC-2032.1, #2035). A uid is safe as it is: it is parsed against a
/// fixed alphabet.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum IdsError {
    #[error("the identity file is version {found}, but this tool only supports {supported}")]
    UnsupportedVersion { found: u32, supported: u32 },

    #[error("UID {uid} is both live and tombstoned; the identity file is corrupt")]
    LiveAndTombstoned { uid: Uid },

    // The remedy is spelled out here because no algorithm can pick the survivor:
    // this state usually comes from two branches adding a same-named object and
    // git auto-merging the two lines cleanly (SPEC §5.3).
    #[error(
        "{a} and {b} both point at the name `{}`; decide which uid survives and delete the other entry from the identity file",
        crate::escape::Escaped(.name)
    )]
    DuplicateName { a: Uid, b: Uid, name: String },

    #[error("the prefix of {uid} does not match the section it appears in")]
    KindMismatch { uid: Uid },

    #[error("{uid} points at `{}`, but no live table entry owns it", crate::escape::Escaped(.column))]
    OrphanColumn { uid: Uid, column: String },

    #[error("a move is recorded for {uid}, but no live table entry has that uid")]
    OrphanMove { uid: Uid },

    #[error(
        "the rebuild recorded for {uid} does not match the identities around it: its sources must be tombstones and its replacements live or retired"
    )]
    InvalidRebuild { uid: Uid },

    #[error("a conversion is recorded for {uid}, but no live column entry has that uid")]
    OrphanConversion { uid: Uid },

    #[error("an exclusion retirement is recorded for {uid}, but no live table entry has that uid")]
    OrphanExclusion { uid: Uid },

    #[error(
        "the exclusion retirement recorded for {uid} `{}` has a blank definition, reason, operator or date",
        crate::escape::Escaped(.name)
    )]
    InvalidExclusion { uid: Uid, name: String },

    #[error(
        "the conversion recorded for {uid} is blank, or its `from` and `to` are not two different types"
    )]
    InvalidConversion { uid: Uid },

    #[error(
        "the row requirement recorded for {uid} is blank, has an invalid table identity or is not on a table or column tombstone"
    )]
    InvalidDropRequirement { uid: Uid },

    #[error("{uid} points at `{}`, but the snapshot schema does not hold it", crate::escape::Escaped(.name))]
    NotHeld { uid: Uid, name: String },

    // Every command records a drop or a move with a `Reason`, which is never
    // blank, so a blank one was written by hand or by a build that predates
    // that rule; neither is read as an explanation (#3406).
    #[error("the {record} recorded for {uid} has a blank reason")]
    BlankReason { uid: Uid, record: &'static str },
}

/// An internally consistent identity mapping. Admission checks stay valid:
/// callers can read it, but cannot mutate or deserialize around validation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidIds(IdsFile);

impl std::ops::Deref for ValidIds {
    type Target = IdsFile;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct IdsFile {
    pub version: u32,

    #[serde(default)]
    pub tables: BTreeMap<Uid, TableName>,

    #[serde(default)]
    pub columns: BTreeMap<Uid, ColumnRef>,

    /// Database roles (ADR-0005), `r_`-prefixed. A compatible evolution under
    /// the same version: a file without the section has no managed roles.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub roles: BTreeMap<Uid, crate::RoleName>,

    /// Compatible evolution under version 1, as `roles` was (DEC-1635.1).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub types: BTreeMap<Uid, crate::TypeRef>,

    /// Compatible version-one evolution, like roles and types (DEC-2447.1).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extensions: BTreeMap<Uid, crate::ObjectLocalName>,

    /// Text search configurations and dictionaries, `s_`-prefixed (#2728): a compatible
    /// evolution under version 1, as `types` and `extensions` were.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub search: BTreeMap<Uid, crate::SearchRef>,

    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub tombstones: BTreeMap<Uid, Tombstone>,

    /// The moves a human allowed (#1788): by a new range partition's uid, the
    /// DEFAULT partition's rows of its range the plan may move into it. A
    /// compatible evolution under the same version, as `roles` is: a file
    /// without the section allows no move.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub moves: BTreeMap<Uid, Move>,

    /// The lineage of approved blocking rewrites, keyed by the source parent's
    /// uid (DEC-2298.12). Approval has already made the replacement identities
    /// live and the source ones tombstones; a record is what lets an
    /// environment that still holds the source plan the rewrite.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub rebuilds: BTreeMap<Uid, crate::Rebuild>,

    /// The conversions a human recorded for a column type change the engine
    /// cannot make by itself (`pbps convert`, #2331), keyed by the column's
    /// uid. A compatible evolution under the same version: a file without the
    /// section records none, and every such change keeps its refusal.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub conversions: BTreeMap<Uid, Conversion>,

    /// The exclusion constraints a human retired (`pbps drop-exclusion`,
    /// DEC-2448.4), by the owning table's uid and then the constraint's name.
    /// An exclusion has no uid of its own (a rename is a retirement and an
    /// addition), so the table's uid is what keeps a record through a table
    /// rename or move and keeps a new table of the same spelling from
    /// inheriting it. A compatible evolution under version 1, like the
    /// sections above: the struct refuses unknown fields, so a reader that
    /// does not know the section refuses the file and never drops a record.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub exclusions: BTreeMap<Uid, BTreeMap<crate::ObjectLocalName, ExclusionRetirement>>,
}

impl Default for IdsFile {
    fn default() -> Self {
        Self {
            version: CURRENT_VERSION,
            tables: BTreeMap::new(),
            columns: BTreeMap::new(),
            roles: BTreeMap::new(),
            types: BTreeMap::new(),
            extensions: BTreeMap::new(),
            search: BTreeMap::new(),
            tombstones: BTreeMap::new(),
            moves: BTreeMap::new(),
            rebuilds: BTreeMap::new(),
            conversions: BTreeMap::new(),
            exclusions: BTreeMap::new(),
        }
    }
}

/// The retirement of one exclusion constraint, written by `pbps drop-exclusion`
/// (DEC-2448.4).
///
/// Dropping an exclusion gives up a guarantee the engine enforced, so the plan
/// that does it needs the reason an auditor asks for, and it needs it for
/// *this* definition: `was` is the canonical text of the definition the human
/// retired ([`crate::ExclusionConstraint::canonical_text`]), so a same-named
/// constraint of another definition finds no authority. A record stays in git
/// after the drop, as a tombstone does, because an environment that still holds
/// the constraint is retired by it later.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExclusionRetirement {
    pub was: String,
    pub reason: String,
    pub operator: String,
    /// `YYYY-MM-DD`
    pub dropped_at: String,
}

/// A move of a DEFAULT partition's rows into a new range partition, allowed by
/// a human (`pbps move-rows`, #1788).
///
/// Moving rows is a delete and an insert, which whatever reads the database's
/// changes sees: a logical slot decoding without a publication, an
/// application holding a row's `xmin`. Whether an environment tolerates that,
/// and whether the table is small enough to move in one transaction, is not
/// in the declarations or the catalog, so it is recorded intent, as a drop's
/// reason is (SPEC §6).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Move {
    /// The most rows the move may take. A count seen when planning does not
    /// bind the database the plan is applied to, so the moving statement
    /// counts again, and refuses above this.
    pub max_rows: u64,
    /// `YYYY-MM-DD`
    pub allowed_at: String,
    pub reason: String,
    pub operator: String,
}

/// A conversion a human recorded for one column type change (`pbps convert`,
/// #2331, DEC-2331.1).
///
/// What a value becomes when the engine will not pick the cast is data
/// transformation that nobody may choose but a person (ADR-0012 section 5), and
/// it is one-time per environment, so it is recorded the way a rename is:
/// answered once, kept in git beside the identities, covered by the plan's
/// checksum and dropped by the tool when it stops applying. It is keyed by the
/// column's uid, so it follows the column through a rename.
///
/// `from` and `to` are canonical types as the dialect spells them, so a record
/// applies to exactly the change it was written for: an environment on another
/// type is refused by name and never converted under an expression written for
/// a different starting point.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Conversion {
    pub from: String,
    pub to: String,
    /// The expression, verbatim.
    pub using: String,
    /// `YYYY-MM-DD`
    pub allowed_at: String,
    pub operator: String,
}

/// The record left behind by an object that was physically deleted.
///
/// Tombstones live in the identity file rather than in the declaration files, so
/// the declarations only ever contain what you want and never accumulate zombie
/// columns over the years (SPEC §4.4).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Tombstone {
    /// The full name at the moment of deletion. An audit has to be able to answer
    /// "what was this column called?".
    pub was: String,
    /// `YYYY-MM-DD`
    pub dropped_at: String,
    pub reason: String,
    pub operator: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub require: Option<DropRequirement>,
}

/// Human intent, kept outside schema equality and sealed with the tombstone.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DropRequirement {
    /// The owning identity, not the address at which the intent was recorded.
    pub table_uid: Uid,
    pub predicate: String,
    pub required_at: String,
    pub operator: String,
}

/// Derived before certification; consumers must execute this check or refuse.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DropGuard {
    pub table_uid: Uid,
    pub table: TableName,
    pub detach_from: Option<TableName>,
    pub requirements: BTreeMap<Uid, DropRequirement>,
}

impl IdsFile {
    /// The roles whose recorded name `declared` spells differently: `(from, to)`
    /// for every uid both files hold under two names. The one rule for a role
    /// rename's identity, shared by the cluster evidence check and the owned
    /// test session; a name that merely resembles another never counts.
    pub fn role_renames<'a>(
        &'a self,
        declared: &'a IdsFile,
    ) -> impl Iterator<Item = (&'a crate::RoleName, &'a crate::RoleName)> {
        self.roles.iter().filter_map(|(uid, from)| {
            declared
                .roles
                .get(uid)
                .filter(|to| *to != from)
                .map(|to| (from, to))
        })
    }

    pub fn validated(self) -> Result<ValidIds, IdsError> {
        self.validate()?;
        Ok(ValidIds(self))
    }

    /// Checks only live membership, not complete schema coverage. Tombstones
    /// name retired objects, while a schema may hold objects with no uid.
    /// File baselines require this; Git revisions may retain ids beside a
    /// declaration's deletion, and ledger recording has its own boundary
    /// (DEC-1797.1, DEC-1600.1).
    pub fn check_held_by(&self, schema: &crate::Schema) -> Result<(), IdsError> {
        // No `..`: a new kind must say here whether it holds an identity (#2878).
        let crate::Schema {
            tables,
            roles,
            extensions,
            types,
            search,
            // Sequences take identities with the part that creates one (#2721).
            sequences: _,
            // Modules carry no identity (ADR-0009 §1).
            modules: _,
            // A type's comment is no object of its own.
            type_descriptions: _,
        } = schema;
        for (uid, name) in &self.extensions {
            if !extensions.contains_key(name) {
                return Err(IdsError::NotHeld {
                    uid: uid.clone(),
                    name: name.raw().to_owned(),
                });
            }
        }
        for (uid, name) in &self.types {
            if !types.contains_key(name) {
                return Err(IdsError::NotHeld {
                    uid: uid.clone(),
                    name: name.raw().to_string(),
                });
            }
        }
        for (uid, name) in &self.search {
            if !search.contains_key(name) {
                return Err(IdsError::NotHeld {
                    uid: uid.clone(),
                    name: name.raw().to_string(),
                });
            }
        }
        for (uid, name) in &self.tables {
            if !tables.contains_key(name) {
                return Err(IdsError::NotHeld {
                    uid: uid.clone(),
                    name: name.raw().to_string(),
                });
            }
        }
        for (uid, column) in &self.columns {
            if !tables
                .get(&column.table)
                .is_some_and(|table| table.columns.contains_key(&column.name))
            {
                return Err(IdsError::NotHeld {
                    uid: uid.clone(),
                    name: column.raw().to_string(),
                });
            }
        }
        for (uid, name) in &self.roles {
            if !roles.contains_key(name) {
                return Err(IdsError::NotHeld {
                    uid: uid.clone(),
                    name: name.raw().to_owned(),
                });
            }
        }
        Ok(())
    }

    /// This mapping without the tables named and their columns: what a state
    /// records for a database that does not hold them.
    ///
    /// A recorded uid is what the next plan reads as "already there": the
    /// differ creates a table only for a uid its base side lacks. A state
    /// that kept the uid of a table the database never had would make the
    /// next plan skip the table and its apply record it as built (#1600).
    /// Tombstones stay: they record identities retired, not objects held.
    #[must_use]
    pub fn without(&self, tables: &[TableName]) -> Self {
        let mut kept = self.clone();
        kept.tables.retain(|_, name| !tables.contains(name));
        kept.columns
            .retain(|_, column| !tables.contains(&column.table));
        let live = kept.tables.clone();
        kept.moves.retain(|uid, _| live.contains_key(uid));
        kept.exclusions.retain(|uid, _| live.contains_key(uid));
        let (columns, tombstones) = (&kept.columns, &kept.tombstones);
        kept.conversions.retain(|uid, _| columns.contains_key(uid));
        // A lineage whose replacement parts were removed is no longer whole;
        // like a partial record anywhere, it goes with them (DEC-2298.12).
        kept.rebuilds.retain(|_, rebuild| {
            rebuild
                .replacement
                .tables
                .keys()
                .all(|uid| live.contains_key(uid) || tombstones.contains_key(uid))
                && rebuild
                    .replacement
                    .columns
                    .keys()
                    .all(|uid| columns.contains_key(uid) || tombstones.contains_key(uid))
        });
        kept
    }

    /// This mapping without the roles named: what a state records for a
    /// database that does not hold them, as [`IdsFile::without`] is for
    /// tables. A recorded role uid is one the next plan reads as already
    /// there, so a role dropped by hand and kept here is never created again
    /// (#1606).
    #[must_use]
    pub fn without_roles(&self, roles: &[crate::RoleName]) -> Self {
        let mut kept = self.clone();
        kept.roles.retain(|_, name| !roles.contains(name));
        kept
    }

    #[must_use]
    pub fn without_types(&self, types: &[crate::TypeRef]) -> Self {
        let mut kept = self.clone();
        kept.types.retain(|_, name| !types.contains(name));
        kept
    }

    /// Looks a UID up by name, scanning the file. A caller that looks up per
    /// table or per column builds an [`IdsIndex`] once instead (#1870).
    pub fn table_uid(&self, name: &TableName) -> Option<&Uid> {
        #[cfg(any(test, feature = "count-index-builds"))]
        LINEAR_LOOKUPS.with(|count| count.set(count.get() + 1));
        self.tables.iter().find(|(_, n)| *n == name).map(|(u, _)| u)
    }

    pub fn column_uid(&self, r: &ColumnRef) -> Option<&Uid> {
        #[cfg(any(test, feature = "count-index-builds"))]
        LINEAR_LOOKUPS.with(|count| count.set(count.get() + 1));
        self.columns.iter().find(|(_, n)| *n == r).map(|(u, _)| u)
    }

    pub fn role_uid(&self, name: &crate::RoleName) -> Option<&Uid> {
        self.roles.iter().find(|(_, n)| *n == name).map(|(u, _)| u)
    }

    /// Whether a human retired exactly this exclusion constraint of this table:
    /// the record is the table's uid, the name and the definition's canonical
    /// text. The same name with another definition, or another table's record
    /// of it, is no authority (DEC-2448.4).
    pub fn exclusion_retired(
        &self,
        table: &Uid,
        name: &crate::ObjectLocalName,
        was: &crate::ExclusionConstraint,
    ) -> bool {
        self.exclusions
            .get(table)
            .and_then(|named| named.get(name))
            .is_some_and(|record| record.was == was.canonical_text())
    }

    pub fn extension_uid(&self, name: &crate::ObjectLocalName) -> Option<&Uid> {
        self.extensions
            .iter()
            .find(|(_, n)| *n == name)
            .map(|(u, _)| u)
    }

    pub fn type_uid(&self, name: &crate::TypeRef) -> Option<&Uid> {
        self.types.iter().find(|(_, n)| *n == name).map(|(u, _)| u)
    }

    pub fn search_uid(&self, name: &crate::SearchRef) -> Option<&Uid> {
        self.search.iter().find(|(_, n)| *n == name).map(|(u, _)| u)
    }

    /// [`IdsIndex::type_uid`]'s lookup alone, for a pass that asks only about types and
    /// should not index every table and column to do it (#2729).
    pub fn type_index(&self) -> BTreeMap<&crate::TypeRef, &Uid> {
        // In reverse, so that the lowest uid holding a name is the one kept.
        self.types
            .iter()
            .rev()
            .map(|(uid, name)| (name, uid))
            .collect()
    }

    /// The columns recorded under one table name, by uid: what
    /// [`IdsIndex::columns_of`] answers, with nothing built.
    ///
    /// The file is ordered by uid, and a uid says nothing of its table, so the
    /// columns of one table are not a range of it: this reads every entry once
    /// and keeps those of the table. It is for a caller that asks about one
    /// table per step of a plan, which an index built per call made cost the
    /// whole file again and the six maps of it on top (#3557). **A caller that
    /// asks of many tables in one pass builds an [`IdsIndex`] once instead**, as
    /// this is a pass over the file for each table asked: through
    /// [`ColumnsOfTable`], so that one rule serves both. Nothing is kept, so
    /// there is nothing to go stale.
    pub fn columns_of_table<'a>(
        &'a self,
        table: &'a TableName,
    ) -> impl Iterator<Item = (&'a Uid, &'a ColumnRef)> {
        #[cfg(any(test, feature = "count-index-builds"))]
        TABLE_SCANS.with(|count| count.set(count.get() + 1));
        self.columns.iter().filter(move |(_, c)| &c.table == table)
    }

    /// Reverse lookups over this file, built once in one pass (#1870).
    pub fn index(&self) -> IdsIndex<'_> {
        IdsIndex::of(self)
    }

    /// Whether any live entry or tombstone already holds this uid.
    pub fn contains_uid(&self, uid: &Uid) -> bool {
        let mut held = self.tombstones.contains_key(uid);
        each_name_map!(self, |kind, map| held |= map.contains_key(uid));
        held
    }

    /// Every uid a live entry holds, of every kind.
    pub fn live_uids(&self) -> impl Iterator<Item = &Uid> {
        let mut uids = Vec::new();
        each_name_map!(self, |kind, map| uids.extend(map.keys()));
        uids.into_iter()
    }

    /// Every uid this file holds: the live ones and the tombstoned ones. What
    /// a derived uid must not collide with.
    pub fn held_uids(&self) -> impl Iterator<Item = &Uid> {
        self.live_uids().chain(self.tombstones.keys())
    }

    /// Takes from `other` each name this file does not hold, under the uid
    /// `other` gives it, unless that uid is `taken`; a uid taken here joins
    /// `taken`. This file's own names and uids are never replaced.
    pub fn fill_names_from(&mut self, other: &IdsFile, taken: &mut BTreeSet<Uid>) {
        each_name_map!(self, other, |own, theirs| {
            let mut names: BTreeSet<_> = own.values().cloned().collect();
            for (uid, name) in theirs {
                if !names.contains(name) && taken.insert(uid.clone()) {
                    own.insert(uid.clone(), name.clone());
                    names.insert(name.clone());
                }
            }
        });
    }

    /// The lineage record that produced the table with this uid, with the uid
    /// of the source parent it is keyed by.
    pub fn rebuild_into(&self, replacement_root: &Uid) -> Option<(&Uid, &crate::Rebuild)> {
        self.rebuilds
            .iter()
            .find(|(_, rebuild)| &rebuild.replacement_root == replacement_root)
    }

    /// Moves a table, and the columns under it, to a new name.
    ///
    /// The uids do not change — that is the point of an identity file, and it is
    /// what makes this the right operation to record "the object is now called
    /// something else" without deciding anything about identity.
    ///
    /// A no-op when nothing is called `from`, so replaying a sequence of renames
    /// over a mapping that has already absorbed some of them is safe.
    pub fn rename_table(&mut self, from: &TableName, to: &TableName) {
        let Some(uid) = self.table_uid(from).cloned() else {
            return;
        };
        self.tables.insert(uid, to.clone());
        // The columns travel with it, or the mapping would name them under a
        // table that no longer exists.
        for r in self.columns.values_mut() {
            if &r.table == from {
                r.table = to.clone();
            }
        }
    }

    /// Moves a role to a new name, keeping its uid — the same operation as
    /// [`Self::rename_table`], for the same reason, and the same no-op when
    /// nothing is called `from`.
    pub fn rename_role(&mut self, from: &crate::RoleName, to: &crate::RoleName) {
        let Some(uid) = self.role_uid(from).cloned() else {
            return;
        };
        self.roles.insert(uid, to.to_owned());
    }

    /// The name `recorded` has for the same object `self` calls `wanted` —
    /// the name a live environment or a plan's own catalog read currently
    /// holds it under, found by way of the uid rather than the name.
    ///
    /// Falls back to `wanted` itself in the two cases where there is nothing
    /// to resolve through, and both are today's ordinary behaviour rather
    /// than an error: `self` has no uid for `wanted` (nothing has minted one
    /// yet — an object added since the last `plan`, so nothing has been
    /// applied for it anywhere), or `recorded` does not have that uid (this
    /// particular environment has never had the object, so there is nothing
    /// recorded to resolve against). A caller reading an unreadable
    /// `recorded` — a ledger that could not be read at all — must not build
    /// one from `self` to paper over that: passing `IdsFile::default()` falls
    /// through the same "no uid known here" path deliberately, rather than
    /// this function inventing a distinction between "never recorded" and
    /// "could not be read" that it has no way to tell apart.
    ///
    /// Shared by `apply`'s staged-resume bookkeeping (`deploy::live_name`,
    /// historically) and `doctor`'s readiness questions (DECISIONS 439): both
    /// need "what does the object I mean by this name answer to right now",
    /// and both get it from the same two maps.
    pub fn resolved_in(&self, wanted: &TableName, recorded: &IdsFile) -> TableName {
        self.table_uid(wanted)
            .and_then(|uid| recorded.tables.get(uid))
            .cloned()
            .unwrap_or_else(|| wanted.clone())
    }

    /// Checks internal consistency.
    ///
    /// The tool writes this file itself, so under normal conditions it cannot
    /// break. But it is committed to git, which means it can be hand-edited or
    /// mangled by a bad merge resolution. These checks are the last line of
    /// defence before diff treats it as truth.
    pub fn validate(&self) -> Result<(), IdsError> {
        if self.version != CURRENT_VERSION {
            return Err(IdsError::UnsupportedVersion {
                found: self.version,
                supported: CURRENT_VERSION,
            });
        }

        each_name_map!(self, |kind, map| {
            if let Some(uid) = map.keys().find(|uid| uid.kind() != kind) {
                return Err(IdsError::KindMismatch { uid: uid.clone() });
            }
        });

        for (uid, tombstone) in &self.tombstones {
            if tombstone.reason.trim().is_empty() {
                return Err(IdsError::BlankReason {
                    uid: uid.clone(),
                    record: "drop",
                });
            }
            if let Some(requirement) = &tombstone.require
                && (requirement.predicate.trim().is_empty()
                    || requirement.table_uid.kind() != UidKind::Table
                    || !matches!(uid.kind(), UidKind::Table | UidKind::Column)
                    || (uid.kind() == UidKind::Table && uid != &requirement.table_uid))
            {
                return Err(IdsError::InvalidDropRequirement { uid: uid.clone() });
            }
            let mut live = false;
            each_name_map!(self, |kind, map| live |= map.contains_key(uid));
            if live {
                return Err(IdsError::LiveAndTombstoned { uid: uid.clone() });
            }
        }

        each_name_map!(self, |kind, map| check_unique(
            map.iter().map(|(uid, name)| (uid, name.raw().to_string()))
        )?);

        // A live column whose table has no entry cannot be produced by the tool:
        // a table rename moves its columns and a table drop tombstones them. So it
        // means the file was hand-edited or badly merged — and a comparison would
        // then be matching a column that belongs to nothing. Without this, the
        // "identity file is consistent" that `validate` prints claims more than it
        // has checked.
        let live: BTreeSet<&TableName> = self.tables.values().collect();
        for (uid, c) in &self.columns {
            if !live.contains(&c.table) {
                return Err(IdsError::OrphanColumn {
                    uid: uid.clone(),
                    column: c.raw().to_string(),
                });
            }
        }
        // A move belongs to a live table: a drop takes its move with it, so
        // one left without its table was written by hand or a bad merge.
        for (uid, allowed) in &self.moves {
            if !self.tables.contains_key(uid) {
                return Err(IdsError::OrphanMove { uid: uid.clone() });
            }
            if allowed.reason.trim().is_empty() {
                return Err(IdsError::BlankReason {
                    uid: uid.clone(),
                    record: "move",
                });
            }
        }
        // The same for a retirement: a table drop takes its records with it.
        check_exclusion_records(
            &self.exclusions,
            |u| self.tables.contains_key(u),
            |uid| IdsError::OrphanExclusion { uid },
            |uid, name| IdsError::InvalidExclusion { uid, name },
        )?;
        // A conversion belongs to a live column, and says what it converts
        // between: the tool drops one with its column or its type, so a record
        // left without either was written by hand or a bad merge (#2331).
        for (uid, c) in &self.conversions {
            if !self.columns.contains_key(uid) {
                return Err(IdsError::OrphanConversion { uid: uid.clone() });
            }
            let blank = |t: &str| t.trim().is_empty();
            if blank(&c.using) || blank(&c.from) || blank(&c.to) || c.from == c.to {
                return Err(IdsError::InvalidConversion { uid: uid.clone() });
            }
        }
        // Approval installed the replacements and retired the sources, so a
        // record is whole only while every source identity is a tombstone and
        // every replacement identity is live or retired. Anything else is a
        // half-withdrawn or hand-edited file, which must not read as "nothing
        // to rebuild" (DEC-2298.12).
        let mut reserved = BTreeSet::new();
        for (uid, rebuild) in &self.rebuilds {
            if rebuild.conversions.iter().any(|(to, c)| {
                !rebuild.replacement.columns.contains_key(to)
                    || !rebuild.continues.contains_key(to)
                    || c.from.trim().is_empty()
                    || c.to.trim().is_empty()
                    || c.using.trim().is_empty()
                    || c.from == c.to
            }) {
                return Err(IdsError::InvalidRebuild { uid: uid.clone() });
            }
            // The retirements the approval keeps are the same records a withdrawal
            // puts back at top level, so one that would be refused there is
            // refused here, while the withdrawal is still possible.
            check_exclusion_records(
                &rebuild.exclusions,
                |u| rebuild.source.tables.contains_key(u),
                |_| IdsError::InvalidRebuild { uid: uid.clone() },
                |_, _| IdsError::InvalidRebuild { uid: uid.clone() },
            )?;
            let source = rebuild.source.as_ids();
            let target = rebuild.replacement.as_ids();
            let held = |u: &Uid| {
                self.tables.contains_key(u)
                    || self.columns.contains_key(u)
                    || self.tombstones.contains_key(u)
            };
            if rebuild.max_rows == 0
                || rebuild.target_checksum.len() != 64
                || !rebuild
                    .target_checksum
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit())
                || source.validate().is_err()
                || target.validate().is_err()
                || rebuild.source_root() != Some(uid)
                || !rebuild.continues_are_whole()
                || rebuild
                    .types
                    .keys()
                    .any(|u| !rebuild.replacement.columns.contains_key(u))
                || source
                    .tables
                    .keys()
                    .chain(source.columns.keys())
                    .any(|u| !self.tombstones.contains_key(u))
                || target.tables.keys().chain(target.columns.keys()).any(|u| {
                    !held(u)
                        || source.tables.contains_key(u)
                        || source.columns.contains_key(u)
                        || !reserved.insert(u.clone())
                })
            {
                return Err(IdsError::InvalidRebuild { uid: uid.clone() });
            }
        }
        Ok(())
    }
}

/// The records of one exclusion-retirement map: each belongs to a table `owns`
/// admits, and none has a blank field. One body serves the live map and the
/// retirements a rebuild approval keeps, so the two cannot drift apart.
fn check_exclusion_records(
    map: &BTreeMap<Uid, BTreeMap<crate::ObjectLocalName, ExclusionRetirement>>,
    owns: impl Fn(&Uid) -> bool,
    orphan: impl Fn(Uid) -> IdsError,
    invalid: impl Fn(Uid, String) -> IdsError,
) -> Result<(), IdsError> {
    let blank = |t: &str| t.trim().is_empty();
    for (uid, named) in map {
        if !owns(uid) {
            return Err(orphan(uid.clone()));
        }
        for (name, record) in named {
            if blank(&record.was)
                || blank(&record.reason)
                || blank(&record.operator)
                || blank(&record.dropped_at)
            {
                return Err(invalid(uid.clone(), name.raw().to_owned()));
            }
        }
    }
    Ok(())
}

/// Name-to-uid lookups over one [`IdsFile`], built in one pass, for the
/// callers that look up once per table or per column (#1870).
///
/// [`IdsFile::table_uid`] and its siblings scan the whole file per call, so a
/// diff asking once per table was quadratic in the schema: 13 s of a 5,000-table
/// zero-change plan. The index borrows the file, so the file cannot change
/// while an index of it exists, and no answer can be stale. Each lookup
/// returns what the scan returns: the lowest uid holding the name, should two
/// hold one.
pub struct IdsIndex<'a> {
    types: BTreeMap<&'a crate::TypeRef, &'a Uid>,
    tables: BTreeMap<&'a TableName, &'a Uid>,
    columns: BTreeMap<&'a ColumnRef, &'a Uid>,
    roles: BTreeMap<&'a str, &'a Uid>,
    extensions: BTreeMap<&'a crate::ObjectLocalName, &'a Uid>,
    search: BTreeMap<&'a crate::SearchRef, &'a Uid>,
    columns_by_table: BTreeMap<&'a TableName, BTreeMap<&'a Uid, &'a ColumnRef>>,
}

#[cfg(any(test, feature = "count-index-builds"))]
thread_local! {
    static INDEX_BUILDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How many [`IdsIndex`]es this thread has built, for a test that holds a pass
/// to a number of them that does not grow with the project (#3557).
#[cfg(any(test, feature = "count-index-builds"))]
pub fn index_builds() -> usize {
    INDEX_BUILDS.with(std::cell::Cell::get)
}

#[cfg(any(test, feature = "count-index-builds"))]
thread_local! {
    static TABLE_SCANS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How many times this thread has read the whole file for the columns of one
/// table ([`IdsFile::columns_of_table`]): what an [`IdsIndex`] exists to avoid
/// for a pass that asks of many tables.
#[cfg(any(test, feature = "count-index-builds"))]
pub fn table_scans() -> usize {
    TABLE_SCANS.with(std::cell::Cell::get)
}

#[cfg(any(test, feature = "count-index-builds"))]
thread_local! {
    static LINEAR_LOOKUPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How many times this thread has scanned the whole file for a table's or a
/// column's uid ([`IdsFile::table_uid`], [`IdsFile::column_uid`]): what an
/// [`IdsIndex`] answers by lookup for a pass that asks per table or column
/// (#3557).
#[cfg(any(test, feature = "count-index-builds"))]
pub fn linear_lookups() -> usize {
    LINEAR_LOOKUPS.with(std::cell::Cell::get)
}

/// The one question the last-column rule asks of the identities: the columns
/// recorded under a table, by uid. An [`IdsIndex`] answers it by lookup, built
/// once for a pass over many tables; an [`IdsFile`] answers it by a scan, for a
/// caller that asks about one table (#3557).
pub trait ColumnsOfTable {
    fn columns_of_table<'s>(
        &'s self,
        table: &'s TableName,
    ) -> impl Iterator<Item = (&'s Uid, &'s ColumnRef)>;
}

impl ColumnsOfTable for IdsFile {
    fn columns_of_table<'s>(
        &'s self,
        table: &'s TableName,
    ) -> impl Iterator<Item = (&'s Uid, &'s ColumnRef)> {
        IdsFile::columns_of_table(self, table)
    }
}

impl ColumnsOfTable for IdsIndex<'_> {
    fn columns_of_table<'s>(
        &'s self,
        table: &'s TableName,
    ) -> impl Iterator<Item = (&'s Uid, &'s ColumnRef)> {
        self.columns_of(table)
    }
}

impl<'a> IdsIndex<'a> {
    fn of(ids: &'a IdsFile) -> Self {
        #[cfg(any(test, feature = "count-index-builds"))]
        INDEX_BUILDS.with(|count| count.set(count.get() + 1));
        // In uid order, keeping the first: the scans' `find` answer.
        let mut tables = BTreeMap::new();
        for (uid, name) in &ids.tables {
            tables.entry(name).or_insert(uid);
        }
        let mut columns = BTreeMap::new();
        let mut columns_by_table: BTreeMap<&TableName, BTreeMap<&Uid, &ColumnRef>> =
            BTreeMap::new();
        for (uid, column) in &ids.columns {
            columns.entry(column).or_insert(uid);
            columns_by_table
                .entry(&column.table)
                .or_default()
                .insert(uid, column);
        }
        let mut roles = BTreeMap::new();
        for (uid, name) in &ids.roles {
            roles.entry(name.raw()).or_insert(uid);
        }
        let mut extensions = BTreeMap::new();
        for (uid, name) in &ids.extensions {
            extensions.entry(name).or_insert(uid);
        }
        let mut search = BTreeMap::new();
        for (uid, name) in &ids.search {
            search.entry(name).or_insert(uid);
        }
        Self {
            types: ids.type_index(),
            tables,
            columns,
            roles,
            extensions,
            search,
            columns_by_table,
        }
    }

    /// [`IdsFile::table_uid`], by lookup.
    pub fn table_uid(&self, name: &TableName) -> Option<&'a Uid> {
        self.tables.get(name).copied()
    }

    pub fn type_uid(&self, name: &crate::TypeRef) -> Option<&'a Uid> {
        self.types.get(name).copied()
    }

    /// [`IdsFile::column_uid`], by lookup.
    pub fn column_uid(&self, r: &ColumnRef) -> Option<&'a Uid> {
        self.columns.get(r).copied()
    }

    /// [`IdsFile::role_uid`], by lookup.
    pub fn role_uid(&self, name: &crate::RoleName) -> Option<&'a Uid> {
        self.roles.get(name.raw()).copied()
    }

    /// [`IdsFile::extension_uid`], by lookup.
    pub fn extension_uid(&self, name: &crate::ObjectLocalName) -> Option<&'a Uid> {
        self.extensions.get(name).copied()
    }

    /// [`IdsFile::search_uid`], by lookup.
    pub fn search_uid(&self, name: &crate::SearchRef) -> Option<&'a Uid> {
        self.search.get(name).copied()
    }

    /// [`IdsFile::resolved_in`], by lookup.
    pub fn resolved_in(&self, wanted: &TableName, recorded: &IdsFile) -> TableName {
        self.table_uid(wanted)
            .and_then(|uid| recorded.tables.get(uid))
            .cloned()
            .unwrap_or_else(|| wanted.clone())
    }

    /// The file's columns under one table name, by uid.
    pub fn columns_of(&self, table: &TableName) -> impl Iterator<Item = (&'a Uid, &'a ColumnRef)> {
        self.columns_by_table
            .get(table)
            .into_iter()
            .flat_map(|columns| columns.iter().map(|(u, c)| (*u, *c)))
    }
}

/// Two UIDs pointing at one name means identity has been scrambled, and every
/// later rename decision would be wrong.
fn check_unique<'a>(it: impl Iterator<Item = (&'a Uid, String)>) -> Result<(), IdsError> {
    let mut seen: BTreeMap<String, &Uid> = BTreeMap::new();
    for (uid, name) in it {
        if let Some(prev) = seen.insert(name.clone(), uid) {
            return Err(IdsError::DuplicateName {
                a: prev.clone(),
                b: uid.clone(),
                name,
            });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn duplicate_name_keys_keep_the_raw_table_and_column_spelling() {
        use super::*;
        let part = "a\nb\\c\u{200b}";
        let table = TableName::new("app", part);
        let mut ids = IdsFile::default();
        ids.tables
            .insert("t_aaaaaa".parse().unwrap(), table.clone());
        ids.tables
            .insert("t_bbbbbb".parse().unwrap(), table.clone());
        let IdsError::DuplicateName { name, .. } = ids.validate().unwrap_err() else {
            panic!("the duplicate table must be refused");
        };
        assert_eq!(name, format!("app.{part}"));
        ids.tables.remove(&"t_bbbbbb".parse::<Uid>().unwrap());
        let column = table.column(part);
        ids.columns
            .insert("c_aaaaaa".parse().unwrap(), column.clone());
        ids.columns.insert("c_bbbbbb".parse().unwrap(), column);
        let IdsError::DuplicateName { name, .. } = ids.validate().unwrap_err() else {
            panic!("the duplicate column must be refused");
        };
        assert_eq!(name, format!("app.{part}.{part}"));
        // A literal escape is a different key from the character it resembles.
        ids.columns
            .insert("c_bbbbbb".parse().unwrap(), table.column(r"a\nb\c\u{200b}"));
        assert!(ids.validate().is_ok());
    }

    use super::*;

    fn uid(s: &str) -> Uid {
        s.parse().unwrap()
    }

    fn roles(pairs: &[(&str, &str)]) -> IdsFile {
        let mut f = IdsFile::default();
        for (u, name) in pairs {
            f.roles.insert(uid(u), (*name).into());
        }
        f
    }

    /// Tables whose names are prefixes of one another, and a cased pair.
    fn tables_of_a_kind() -> IdsFile {
        let mut f = IdsFile::default();
        for (u, c) in [
            ("c_000001", "main.t.a"),
            ("c_000002", "main.t2.a"),
            ("c_000003", "main.tx.a"),
            ("c_000004", "main.t.b"),
            ("c_000005", "main.T.a"),
            ("c_000006", "other.t.a"),
        ] {
            f.columns.insert(uid(u), col(c));
        }
        f
    }

    fn named(ids: &IdsFile, table: &str) -> Vec<String> {
        let table: TableName = table.parse().unwrap();
        ids.columns_of_table(&table)
            .map(|(u, c)| [u.as_str(), "=", c.name.raw()].concat())
            .collect()
    }

    #[test]
    fn the_columns_of_a_table_are_those_of_its_exact_name_in_uid_order() {
        let ids = tables_of_a_kind();
        // `t` is a prefix of `t2` and `tx`, and the model compares a name as
        // it is spelt, so `T` is another table, and so is `other.t`.
        assert_eq!(named(&ids, "main.t"), ["c_000001=a", "c_000004=b"]);
        assert_eq!(named(&ids, "main.t2"), ["c_000002=a"]);
        assert_eq!(named(&ids, "main.tx"), ["c_000003=a"]);
        assert_eq!(named(&ids, "main.T"), ["c_000005=a"]);
        assert_eq!(named(&ids, "other.t"), ["c_000006=a"]);
    }

    #[test]
    fn a_table_with_no_column_and_a_table_the_file_lacks_both_have_none() {
        let mut ids = tables_of_a_kind();
        ids.tables
            .insert(uid("t_000001"), "main.empty".parse().unwrap());
        assert!(named(&ids, "main.empty").is_empty());
        assert!(named(&ids, "main.absent").is_empty());
        assert!(named(&IdsFile::default(), "main.t").is_empty());
    }

    #[test]
    fn the_scan_answers_what_the_index_answers_for_every_table() {
        let ids = tables_of_a_kind();
        let index = ids.index();
        for name in [
            "main.t",
            "main.t2",
            "main.tx",
            "main.T",
            "other.t",
            "main.absent",
        ] {
            let table: TableName = name.parse().unwrap();
            let scanned: Vec<_> = ids.columns_of_table(&table).collect();
            let indexed: Vec<_> = index.columns_of(&table).collect();
            assert_eq!(scanned, indexed, "{name}");
        }
    }

    #[test]
    fn a_role_rename_is_the_same_uid_under_another_name() {
        let recorded = roles(&[("r_aaaaaa", "old"), ("r_bbbbbb", "kept")]);
        let declared = roles(&[("r_aaaaaa", "new"), ("r_bbbbbb", "kept")]);
        let found: Vec<_> = recorded.role_renames(&declared).collect();
        assert_eq!(found, [(&"old".into(), &"new".into())]);
    }

    /// Negative cases: a spelling resemblance, a new uid, a dropped uid and an
    /// unchanged name all supply no rename.
    #[test]
    fn only_a_retained_uid_under_a_new_name_is_a_role_rename() {
        let recorded = roles(&[("r_aaaaaa", "old"), ("r_cccccc", "gone")]);
        // `old_` resembles `old` but carries a different uid.
        let declared = roles(&[("r_dddddd", "old_"), ("r_eeeeee", "fresh")]);
        assert_eq!(recorded.role_renames(&declared).count(), 0);
        assert_eq!(recorded.role_renames(&recorded).count(), 0);
        assert_eq!(IdsFile::default().role_renames(&declared).count(), 0);
        assert_eq!(recorded.role_renames(&IdsFile::default()).count(), 0);
    }
    fn col(s: &str) -> ColumnRef {
        s.parse().unwrap()
    }

    fn sample() -> IdsFile {
        let mut f = IdsFile::default();
        f.tables
            .insert(uid("t_a9k2mq"), "dbo.customer".parse().unwrap());
        f.columns
            .insert(uid("c_k7x2mq"), col("dbo.customer.customer_id"));
        f.columns
            .insert(uid("c_p3n8vd"), col("dbo.customer.full_name"));
        f
    }

    #[test]
    fn sample_is_valid() {
        assert_eq!(*sample().validated().unwrap(), sample());
    }

    /// One entry of every kind that holds an identity, and one tombstone.
    fn one_of_each() -> IdsFile {
        let mut f = sample();
        f.roles.insert(uid("r_aaaaaa"), "reader".into());
        f.types.insert(uid("y_aaaaaa"), "dbo.kind".parse().unwrap());
        f.extensions
            .insert(uid("e_aaaaaa"), crate::ObjectLocalName::new("citext"));
        f.tombstones.insert(
            uid("t_zzzzzz"),
            Tombstone {
                require: None,
                was: "dbo.retired".into(),
                dropped_at: "2026-10-12".into(),
                reason: "retired".into(),
                operator: "test".into(),
            },
        );
        f
    }

    #[test]
    fn the_held_uids_are_the_live_ones_of_every_kind_and_the_tombstones() {
        let ids = one_of_each();
        let live: BTreeSet<_> = ids.live_uids().map(ToString::to_string).collect();
        let expected = [
            "c_k7x2mq", "c_p3n8vd", "e_aaaaaa", "r_aaaaaa", "t_a9k2mq", "y_aaaaaa",
        ];
        assert_eq!(live, expected.iter().map(ToString::to_string).collect());
        assert_eq!(ids.held_uids().count(), live.len() + 1);
        for held in ids.held_uids() {
            assert!(ids.contains_uid(held));
        }
        // Negative: a uid nothing holds, and a file that holds nothing.
        assert!(!ids.contains_uid(&uid("e_zzzzzz")));
        assert_eq!(IdsFile::default().held_uids().count(), 0);
    }

    #[test]
    fn a_uid_of_the_wrong_kind_is_refused_in_every_map() {
        ids_valid(&one_of_each());
        let wrong = |edit: fn(&mut IdsFile)| {
            let mut ids = one_of_each();
            edit(&mut ids);
            assert!(
                matches!(ids.validate(), Err(IdsError::KindMismatch { .. })),
                "{:?}",
                ids.validate()
            );
        };
        wrong(|f| drop(f.tables.insert(uid("c_kkkkkk"), "dbo.x".parse().unwrap())));
        wrong(|f| drop(f.columns.insert(uid("t_kkkkkk"), col("dbo.customer.x"))));
        wrong(|f| drop(f.roles.insert(uid("t_kkkkkk"), "x".into())));
        wrong(|f| drop(f.types.insert(uid("t_kkkkkk"), "dbo.x".parse().unwrap())));
        wrong(|f| {
            drop(
                f.extensions
                    .insert(uid("t_kkkkkk"), crate::ObjectLocalName::new("x")),
            )
        });
    }

    fn ids_valid(ids: &IdsFile) {
        ids.validate().unwrap();
    }

    #[test]
    fn names_are_taken_from_another_file_for_every_kind_and_never_replace_this_ones() {
        let other = one_of_each();
        let mut ids = IdsFile::default();
        let mut taken = BTreeSet::new();
        ids.fill_names_from(&other, &mut taken);
        assert_eq!(
            (
                &ids.tables,
                &ids.columns,
                &ids.roles,
                &ids.types,
                &ids.extensions
            ),
            (
                &other.tables,
                &other.columns,
                &other.roles,
                &other.types,
                &other.extensions
            )
        );
        assert!(ids.tombstones.is_empty(), "a retirement is not a name");
        assert_eq!(taken.len(), other.live_uids().count());

        // Negative: a name this file holds keeps its uid, and a uid already taken
        // is not given a second name.
        let mut own = IdsFile::default();
        own.extensions
            .insert(uid("e_mmmmmm"), crate::ObjectLocalName::new("citext"));
        own.roles.insert(uid("r_aaaaaa"), "someone_else".into());
        let mut taken = own.held_uids().cloned().collect();
        own.fill_names_from(&other, &mut taken);
        assert_eq!(own.extensions.len(), 1);
        assert!(own.extensions.contains_key(&uid("e_mmmmmm")));
        assert_eq!(
            own.roles.len(),
            1,
            "r_aaaaaa is taken, so `reader` is not borrowed"
        );
    }

    #[test]
    fn a_validated_mapping_refuses_unsupported_identity_versions() {
        for version in [0, CURRENT_VERSION + 1] {
            let mut ids = sample();
            ids.version = version;
            assert_eq!(
                ids.validated().unwrap_err(),
                IdsError::UnsupportedVersion {
                    found: version,
                    supported: CURRENT_VERSION,
                }
            );
        }
    }

    #[test]
    fn snapshot_membership_requires_every_live_identity_but_not_retired_or_untracked_objects() {
        use crate::{Column, Role, Schema, Table};
        let mut ids = sample();
        ids.roles.insert(uid("r_aaaaaa"), "reader".into());
        ids.tombstones.insert(
            uid("c_zzzzzz"),
            Tombstone {
                require: None,
                was: "dbo.retired.old".into(),
                dropped_at: "2026-10-12".into(),
                reason: "retired".into(),
                operator: "test".into(),
            },
        );
        let ids = ids.validated().unwrap();
        let mut table = Table::default();
        for name in ["customer_id", "full_name", "untracked"] {
            table
                .columns
                .insert(name.into(), Column::new("int".parse().unwrap()));
        }
        let mut schema = Schema::default();
        let customer = "dbo.customer".parse().unwrap();
        schema.tables.insert(customer, table.clone());
        schema
            .tables
            .insert("dbo.untracked".parse().unwrap(), table);
        schema.roles.insert("reader".into(), Role::default());
        schema.roles.insert("untracked".into(), Role::default());
        ids.check_held_by(&schema).unwrap();
        IdsFile::default().check_held_by(&schema).unwrap();

        let mut missing = schema.clone();
        missing.tables.remove(&"dbo.customer".parse().unwrap());
        assert_eq!(
            ids.check_held_by(&missing).unwrap_err(),
            IdsError::NotHeld {
                uid: uid("t_a9k2mq"),
                name: "dbo.customer".into(),
            }
        );
        let mut missing = schema.clone();
        missing
            .tables
            .get_mut(&"dbo.customer".parse().unwrap())
            .unwrap()
            .columns
            .shift_remove("full_name");
        assert_eq!(
            ids.check_held_by(&missing).unwrap_err(),
            IdsError::NotHeld {
                uid: uid("c_p3n8vd"),
                name: "dbo.customer.full_name".into(),
            }
        );
        schema.roles.remove("reader");
        assert_eq!(
            ids.check_held_by(&schema).unwrap_err(),
            IdsError::NotHeld {
                uid: uid("r_aaaaaa"),
                name: "reader".into(),
            }
        );
    }

    /// #1600: a state records only the uids of what the database holds. A
    /// missing table goes with its columns; the tables and columns it holds,
    /// the roles, and every tombstone stay.
    #[test]
    fn a_state_keeps_only_the_uids_the_database_holds() {
        let mut f = sample();
        f.tables
            .insert(uid("t_b4r7wx"), "dbo.order".parse().unwrap());
        f.columns.insert(uid("c_q2m9zt"), col("dbo.order.order_id"));
        f.roles.insert(uid("r_h5t3pk"), "reader".into());
        f.roles.insert(uid("r_w8n2cd"), "writer".into());
        f.tombstones.insert(
            uid("c_z9z9z9"),
            Tombstone {
                require: None,
                was: "dbo.order.legacy".into(),
                dropped_at: "2026-10-07".into(),
                reason: "gone".into(),
                operator: "leon".into(),
            },
        );
        let held = f.without(&["dbo.order".parse().unwrap()]);
        assert!(held.table_uid(&"dbo.order".parse().unwrap()).is_none());
        assert!(held.column_uid(&col("dbo.order.order_id")).is_none());
        // Negative: what the database holds keeps its uid, and tombstones
        // are not objects held.
        assert_eq!(
            held.table_uid(&"dbo.customer".parse().unwrap()),
            Some(&uid("t_a9k2mq"))
        );
        assert_eq!(held.columns.len(), 2);
        assert_eq!(held.roles, f.roles);
        assert_eq!(held.tombstones.len(), 1);
        held.validate().unwrap();
        // Nothing missing, nothing removed.
        assert_eq!(f.without(&[]), f);
    }

    /// #1606: a state records only the role uids the database holds. A
    /// missing role goes; the other roles, every table and column, and the
    /// tombstones stay.
    #[test]
    fn a_state_keeps_only_the_role_uids_the_database_holds() {
        let mut f = sample();
        f.roles.insert(uid("r_h5t3pk"), "reader".into());
        f.roles.insert(uid("r_w8n2cd"), "writer".into());
        let held = f.without_roles(&[("reader".to_owned()).into()]);
        assert!(held.role_uid(&crate::RoleName::from("reader")).is_none());
        // Negative: what the database holds keeps its uid, and the tables
        // are not touched by a role going.
        assert_eq!(
            held.role_uid(&crate::RoleName::from("writer")),
            Some(&uid("r_w8n2cd"))
        );
        assert_eq!(held.tables, f.tables);
        assert_eq!(held.columns, f.columns);
        assert_eq!(held.tombstones, f.tombstones);
        held.validate().unwrap();
        // A name the file does not hold removes nothing, and nothing missing
        // removes nothing.
        assert_eq!(f.without_roles(&[("Reader".to_owned()).into()]), f);
        assert_eq!(f.without_roles(&[]), f);
    }

    /// A staged apply replays the renames the emitter declared, one statement
    /// at a time, so a table halfway through a cross-schema move can still be
    /// found. The uids must not move: this records where an object *is*, not a
    /// decision about what it is.
    #[test]
    fn renaming_a_table_moves_its_columns_and_keeps_every_uid() {
        let mut f = sample();
        // The two halves of `dbo.customer` -> `sales.client`, in order.
        f.rename_table(
            &"dbo.customer".parse().unwrap(),
            &"sales.customer".parse().unwrap(),
        );
        assert_eq!(
            f.tables[&uid("t_a9k2mq")],
            "sales.customer".parse().unwrap()
        );
        assert_eq!(
            f.columns[&uid("c_k7x2mq")],
            col("sales.customer.customer_id")
        );

        f.rename_table(
            &"sales.customer".parse().unwrap(),
            &"sales.client".parse().unwrap(),
        );
        assert_eq!(f.tables[&uid("t_a9k2mq")], "sales.client".parse().unwrap());
        assert_eq!(f.columns[&uid("c_p3n8vd")], col("sales.client.full_name"));
        f.validate().unwrap();

        // Replaying a rename the mapping has already absorbed changes nothing,
        // which is what makes a resume safe to start from a checkpoint.
        let before = f.clone();
        f.rename_table(
            &"dbo.customer".parse().unwrap(),
            &"sales.customer".parse().unwrap(),
        );
        assert_eq!(f, before);
    }

    /// The role half of the same replay: the uid stays, the name moves, and
    /// a rename already absorbed changes nothing.
    #[test]
    fn renaming_a_role_keeps_its_uid_and_is_idempotent() {
        let mut f = sample();
        f.roles
            .insert(uid("r_q8m2kd"), ("reader".to_owned()).into());
        f.rename_role(
            &crate::RoleName::from("reader"),
            &crate::RoleName::from("app_reader"),
        );
        assert_eq!(f.roles[&uid("r_q8m2kd")], ("app_reader").into());
        assert_eq!(
            f.role_uid(&crate::RoleName::from("app_reader")),
            Some(&uid("r_q8m2kd"))
        );
        let before = f.clone();
        f.rename_role(
            &crate::RoleName::from("reader"),
            &crate::RoleName::from("app_reader"),
        );
        assert_eq!(f, before);
        // A name nobody has is a no-op, not a new role.
        f.rename_role(
            &crate::RoleName::from("ghost"),
            &crate::RoleName::from("phantom"),
        );
        assert_eq!(f, before);
    }

    /// The finding this method exists for (issue #133): a rename that is
    /// declared but not yet applied to a given environment must resolve to
    /// the name *that environment* still has, not the name the declarations
    /// (or another environment's) ids file already moved to.
    #[test]
    fn resolution_prefers_the_recorded_name_over_the_wanted_one() {
        let mut wanted = IdsFile::default();
        wanted
            .tables
            .insert(uid("t_a9k2mq"), "app.new_name".parse().unwrap());
        let mut recorded = IdsFile::default();
        // Same uid, this environment's own name for it: the rename has not
        // reached here yet.
        recorded
            .tables
            .insert(uid("t_a9k2mq"), "app.old_name".parse().unwrap());

        assert_eq!(
            wanted.resolved_in(&"app.new_name".parse().unwrap(), &recorded),
            "app.old_name".parse().unwrap()
        );
    }

    /// Two cases fall through to the name asked with, and both are ordinary
    /// rather than an error: no uid for it in `wanted` at all (nothing has
    /// been applied for this object anywhere yet), and a uid `wanted` knows
    /// that `recorded` does not (this environment has never had it).
    #[test]
    fn resolution_falls_back_to_the_wanted_name_when_it_cannot_resolve() {
        let mut wanted = IdsFile::default();
        wanted
            .tables
            .insert(uid("t_a9k2mq"), "app.t".parse().unwrap());
        let empty = IdsFile::default();

        // No uid for the asked name at all: an object added since the last
        // `plan`.
        assert_eq!(
            wanted.resolved_in(&"app.never_minted".parse().unwrap(), &empty),
            "app.never_minted".parse().unwrap()
        );
        // A uid `wanted` has, but `recorded` — an environment that has never
        // had this table, or whose ledger could not be read at all — does
        // not.
        assert_eq!(
            wanted.resolved_in(&"app.t".parse().unwrap(), &empty),
            "app.t".parse().unwrap()
        );
    }

    #[test]
    fn reverse_lookup_works() {
        let f = sample();
        assert_eq!(
            f.column_uid(&col("dbo.customer.full_name")),
            Some(&uid("c_p3n8vd"))
        );
        assert_eq!(f.column_uid(&col("dbo.customer.nope")), None);
    }

    /// A rename's diff should be a single line — that is what makes the identity
    /// file reviewable.
    #[test]
    fn rename_changes_exactly_one_line() {
        let before = serde_json::to_string_pretty(&sample()).unwrap();
        let mut after = sample();
        after
            .columns
            .insert(uid("c_p3n8vd"), col("dbo.customer.display_name"));
        let after = serde_json::to_string_pretty(&after).unwrap();

        let diff = before
            .lines()
            .zip(after.lines())
            .filter(|(a, b)| a != b)
            .count();
        assert_eq!(diff, 1, "a rename should change exactly one line");
        assert_eq!(before.lines().count(), after.lines().count());
    }

    #[test]
    fn version_is_written_and_checked() {
        // The parsed field, not a substring: a literal version in an
        // assertion is one nothing updates when the constant moves, and a
        // nested `version` elsewhere in the document would answer for it.
        let json: serde_json::Value = serde_json::to_value(IdsFile::default()).unwrap();
        assert_eq!(
            json["version"],
            serde_json::json!(CURRENT_VERSION),
            "{json}"
        );

        let mut f = sample();
        f.version = 99;
        assert_eq!(
            f.validated().unwrap_err(),
            IdsError::UnsupportedVersion {
                found: 99,
                supported: 1
            }
        );
    }

    /// A hand edit or a bad merge can produce two UIDs pointing at one column.
    #[test]
    fn duplicate_names_are_rejected() {
        let mut f = sample();
        f.columns
            .insert(uid("c_zzzzzz"), col("dbo.customer.full_name"));
        assert!(matches!(
            f.validated().unwrap_err(),
            IdsError::DuplicateName { .. }
        ));
    }

    #[test]
    fn a_uid_cannot_be_both_live_and_tombstoned() {
        let mut f = sample();
        f.tombstones.insert(
            uid("c_p3n8vd"),
            Tombstone {
                require: None,
                was: "dbo.customer.full_name".into(),
                dropped_at: "2026-08-30".into(),
                reason: "test".into(),
                operator: "leon".into(),
            },
        );
        assert!(matches!(
            f.validated().unwrap_err(),
            IdsError::LiveAndTombstoned { .. }
        ));
    }

    /// A merge that keeps one branch's deletion of a table line and the other's
    /// edit to a column line leaves the column pointing at nothing. Diff would
    /// then compare a column that belongs to no table.
    #[test]
    fn a_column_whose_table_has_no_entry_is_rejected() {
        let mut f = sample();
        f.columns.insert(uid("c_qqqqqq"), col("dbo.ghost.x"));
        assert!(matches!(
            f.validated().unwrap_err(),
            IdsError::OrphanColumn { .. }
        ));
    }

    #[test]
    fn uid_prefix_must_match_its_section() {
        let mut f = sample();
        f.columns.insert(uid("t_bbbbbb"), col("dbo.customer.x"));
        assert!(matches!(
            f.validated().unwrap_err(),
            IdsError::KindMismatch { .. }
        ));
        let mut f = sample();
        f.roles.insert(uid("c_bbbbbb"), "app_reader".into());
        assert!(matches!(
            f.validated().unwrap_err(),
            IdsError::KindMismatch { .. }
        ));
    }

    /// Roles are a compatible evolution of the file: absent means none, two
    /// entries may not share a name, and a tombstoned role is not live.
    #[test]
    fn roles_join_the_file_under_the_same_rules_as_tables() {
        let mut f = sample();
        f.roles.insert(uid("r_aaaaaa"), "app_reader".into());
        f.validate().unwrap();
        assert_eq!(
            f.role_uid(&crate::RoleName::from("app_reader")),
            Some(&uid("r_aaaaaa"))
        );
        assert_eq!(f.role_uid(&crate::RoleName::from("nobody")), None);
        let json = serde_json::to_string(&f).unwrap();
        assert!(json.contains("\"roles\""), "{json}");
        let back: IdsFile = serde_json::from_str(&json).unwrap();
        assert_eq!(back, f);
        // Absent in an older file: no roles, not a broken file.
        let old: IdsFile =
            serde_json::from_str(&serde_json::to_string(&sample()).unwrap()).unwrap();
        assert!(old.roles.is_empty());
        assert!(!serde_json::to_string(&sample()).unwrap().contains("roles"));

        f.roles.insert(uid("r_bbbbbb"), "app_reader".into());
        assert!(matches!(
            f.validated().unwrap_err(),
            IdsError::DuplicateName { .. }
        ));
    }

    /// #1788: a move joins the file as roles did, under the same version: an
    /// older file without the section allows no move and still reads, and
    /// an empty section is not written. A move without its live table, and
    /// one whose table a state leaves out, are refused and dropped.
    #[test]
    fn moves_join_the_file_and_belong_to_a_live_table() {
        let allowed = Move {
            max_rows: 1000,
            allowed_at: "2026-10-11".into(),
            reason: "no CDC on this table".into(),
            operator: "leon".into(),
        };
        let mut f = sample();
        f.moves.insert(uid("t_a9k2mq"), allowed.clone());
        f.validate().unwrap();
        let json = serde_json::to_string(&f).unwrap();
        assert!(json.contains("\"moves\""), "{json}");
        let back: IdsFile = serde_json::from_str(&json).unwrap();
        assert_eq!(back, f);
        let old: IdsFile =
            serde_json::from_str(&serde_json::to_string(&sample()).unwrap()).unwrap();
        assert!(old.moves.is_empty());
        assert!(!serde_json::to_string(&sample()).unwrap().contains("moves"));
        // A state for a database without the table keeps no move for it.
        assert!(
            f.without(&["dbo.customer".parse().unwrap()])
                .moves
                .is_empty()
        );
        // Negative: a move whose table has no live entry.
        f.moves.insert(uid("t_bbbbbb"), allowed);
        assert!(matches!(
            f.validated().unwrap_err(),
            IdsError::OrphanMove { .. }
        ));
    }

    /// DEC-2448.4: an exclusion's retirement joins the file as a move does, under
    /// the same version. An older file reads with none and an empty section is
    /// not written; a reader that does not know the section refuses the file
    /// (the struct denies unknown fields) rather than dropping a record; and a
    /// record without its live table, or a blank one, is refused.
    #[test]
    fn exclusion_retirements_join_the_file_and_belong_to_a_live_table() {
        let retired = || ExclusionRetirement {
            was: "{\"method\":\"gist\"}".into(),
            reason: "the service enforces it".into(),
            operator: "leon".into(),
            dropped_at: "2026-11-15".into(),
        };
        let mut f = sample();
        f.exclusions
            .insert(uid("t_a9k2mq"), [("no_overlap".into(), retired())].into());
        f.validate().unwrap();
        let json = serde_json::to_string(&f).unwrap();
        assert!(
            json.contains("\"exclusions\":{\"t_a9k2mq\":{\"no_overlap\":"),
            "{json}"
        );
        assert_eq!(serde_json::from_str::<IdsFile>(&json).unwrap(), f);
        // Legacy bytes: no section is written when there is no record.
        let old = serde_json::to_string(&sample()).unwrap();
        assert!(!old.contains("exclusions"), "{old}");
        assert!(
            serde_json::from_str::<IdsFile>(&old)
                .unwrap()
                .exclusions
                .is_empty()
        );
        // A reader without the section refuses what it does not know: pinned
        // by the same strictness on a field no build knows.
        let unknown = json.replacen("\"exclusions\"", "\"exclusions_of_a_later_build\"", 1);
        assert!(serde_json::from_str::<IdsFile>(&unknown).is_err());
        // A state for a database without the table keeps no record of it.
        assert!(
            f.without(&["dbo.customer".parse().unwrap()])
                .exclusions
                .is_empty()
        );
        // The match is on this definition, at this name, under this table.
        let held = crate::ExclusionConstraint {
            method: crate::IndexMethod::Gist,
            keys: Vec::new(),
            include: Vec::new(),
            filter: None,
            storage_parameters: Default::default(),
            timing: crate::ExclusionTiming::Immediate,
        };
        f.exclusions
            .get_mut(&uid("t_a9k2mq"))
            .unwrap()
            .get_mut("no_overlap")
            .unwrap()
            .was = held.canonical_text();
        let name = crate::ObjectLocalName::from("no_overlap");
        assert!(f.exclusion_retired(&uid("t_a9k2mq"), &name, &held));
        let mut other = held.clone();
        other.filter = Some("active".into());
        assert!(!f.exclusion_retired(&uid("t_a9k2mq"), &name, &other));
        assert!(!f.exclusion_retired(&uid("t_a9k2mq"), &"renamed".into(), &held));
        assert!(!f.exclusion_retired(&uid("t_bbbbbb"), &name, &held));
        // Negative: a record whose table has no live entry, and a blank one.
        let mut orphan = f.clone();
        orphan
            .exclusions
            .insert(uid("t_bbbbbb"), [("x".into(), retired())].into());
        assert!(matches!(
            orphan.validated().unwrap_err(),
            IdsError::OrphanExclusion { .. }
        ));
        for blank in 0..4 {
            let mut f = f.clone();
            let r = f
                .exclusions
                .get_mut(&uid("t_a9k2mq"))
                .unwrap()
                .get_mut("no_overlap")
                .unwrap();
            match blank {
                0 => r.was = " ".into(),
                1 => r.reason = "\t".into(),
                2 => r.operator = String::new(),
                _ => r.dropped_at = "\n".into(),
            }
            assert!(matches!(
                f.validated().unwrap_err(),
                IdsError::InvalidExclusion { .. }
            ));
        }
    }

    /// A blank reason was readable only for records an earlier build wrote
    /// (DEC-1796.1, DEC-1846.1); every command now records a nonblank one, so
    /// a blank drop or move reason is refused by name, never taken as an
    /// explanation (#3406).
    #[test]
    fn a_blank_drop_or_move_reason_is_refused_by_name() {
        let with_move = |reason: &str| {
            let mut ids = sample();
            ids.moves.insert(
                uid("t_a9k2mq"),
                Move {
                    max_rows: 5,
                    allowed_at: "2026-10-11".into(),
                    reason: reason.into(),
                    operator: "leon".into(),
                },
            );
            ids
        };
        let with_tombstone = |reason: &str| {
            let mut ids = sample();
            ids.tombstones.insert(
                uid("c_zzzzzz"),
                Tombstone {
                    was: "dbo.customer.fax".into(),
                    dropped_at: "2026-10-11".into(),
                    reason: reason.into(),
                    operator: "leon".into(),
                    require: None,
                },
            );
            ids
        };
        for blank in ["", "   ", "\t\n", "\u{3000}"] {
            assert_eq!(
                with_move(blank).validate().unwrap_err(),
                IdsError::BlankReason {
                    uid: uid("t_a9k2mq"),
                    record: "move"
                },
                "{blank:?}"
            );
            let error = with_tombstone(blank).validate().unwrap_err();
            assert_eq!(
                error,
                IdsError::BlankReason {
                    uid: uid("c_zzzzzz"),
                    record: "drop"
                },
                "{blank:?}"
            );
            assert_eq!(
                error.to_string(),
                "the drop recorded for c_zzzzzz has a blank reason"
            );
        }
        // Negative: meaningful text is kept verbatim, surrounding space included.
        for reason in [" 核准 \"CDC\" ", "retired"] {
            with_move(reason).validate().unwrap();
            with_tombstone(reason).validate().unwrap();
        }
    }

    fn recorded() -> Conversion {
        Conversion {
            from: "text".into(),
            to: "integer".into(),
            using: "amount::integer".into(),
            allowed_at: "2026-10-24".into(),
            operator: "leon".into(),
        }
    }

    /// #2331: a conversion joins the file under the same version, as a move
    /// does: an older file records none and still reads, an empty section is
    /// not written, and a state for a database without the column drops it.
    #[test]
    fn conversions_join_the_file_and_belong_to_a_live_column() {
        let mut f = sample();
        let column = f.columns.keys().next().unwrap().clone();
        f.conversions.insert(column.clone(), recorded());
        f.validate().unwrap();
        let json = serde_json::to_string(&f).unwrap();
        assert!(json.contains("\"conversions\""), "{json}");
        assert_eq!(serde_json::from_str::<IdsFile>(&json).unwrap(), f);
        let plain = serde_json::to_string(&sample()).unwrap();
        assert!(!plain.contains("conversions"));
        assert!(
            serde_json::from_str::<IdsFile>(&plain)
                .unwrap()
                .conversions
                .is_empty()
        );
        let table = f.columns[&column].table.clone();
        assert!(f.without(&[table]).conversions.is_empty());
    }

    /// Negative cases: a record for a column the file does not hold, and one
    /// that converts nothing or has nothing to run, is a hand edit or a bad
    /// merge and is refused rather than read as a conversion.
    #[test]
    fn a_conversion_without_its_column_or_its_expression_is_refused() {
        let mut f = sample();
        f.conversions.insert(uid("c_bbbbbb"), recorded());
        assert!(matches!(
            f.validate().unwrap_err(),
            IdsError::OrphanConversion { .. }
        ));
        let column = sample().columns.keys().next().unwrap().clone();
        for broken in [
            Conversion {
                using: " \n".into(),
                ..recorded()
            },
            Conversion {
                from: String::new(),
                ..recorded()
            },
            Conversion {
                to: "text".into(),
                ..recorded()
            },
        ] {
            let mut f = sample();
            f.conversions.insert(column.clone(), broken);
            assert!(matches!(
                f.validate().unwrap_err(),
                IdsError::InvalidConversion { .. }
            ));
        }
        assert!(
            serde_json::from_str::<IdsFile>(
                r#"{"version":1,"conversions":{"c_aaaaaa":{"from":"a","to":"b","using":"x","allowed_at":"d","operator":"o","extra":1}}}"#
            )
            .is_err(),
            "an unknown key is not a record"
        );
    }

    #[test]
    fn round_trips_through_json() {
        let f = sample();
        let back: IdsFile = serde_json::from_str(&serde_json::to_string(&f).unwrap()).unwrap();
        assert_eq!(f, back);
    }

    /// Every [`IdsIndex`] lookup answers what the scan it replaces answers
    /// (#1870), over pseudo-random files where names repeat across uids (the
    /// lowest uid holding one wins in both) and lookups miss: absent names,
    /// a column under the wrong table, a table only a column names.
    #[test]
    fn the_index_answers_what_the_scans_answer() {
        let mut seed: u64 = 0x1870;
        let mut next = |bound: u64| {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (seed >> 33) % bound
        };
        let tables = ["a.t", "a.u", "b.t", "b.v"];
        let columns = ["id", "name", "note"];
        let roles = ["app", "reader", "writer"];
        let extensions = ["citext", "hstore", "pgcrypto"];
        let search = ["dictionary app.d", "config app.d", "config app.e"];
        for round in 0..200 {
            let mut f = IdsFile::default();
            for i in 0..next(8) {
                let name = tables[next(4) as usize].parse().unwrap();
                f.tables.insert(uid(&format!("t_{i:06}")), name);
            }
            for i in 0..next(16) {
                let table: TableName = tables[next(4) as usize].parse().unwrap();
                let column = table.column(columns[next(3) as usize]);
                f.columns.insert(uid(&format!("c_{i:06}")), column);
            }
            for i in 0..next(5) {
                f.roles
                    .insert(uid(&format!("r_{i:06}")), roles[next(3) as usize].into());
            }
            for i in 0..next(5) {
                let name = crate::ObjectLocalName::new(extensions[next(3) as usize]);
                f.extensions.insert(uid(&format!("e_{i:06}")), name);
            }
            for i in 0..next(5) {
                let name = search[next(3) as usize].parse().unwrap();
                f.search.insert(uid(&format!("s_{i:06}")), name);
            }
            // A table's name is a type's too here, in its own namespace.
            for i in 0..next(5) {
                let name = tables[next(3) as usize].parse().unwrap();
                f.types.insert(uid(&format!("y_{i:06}")), name);
            }
            let index = f.index();
            let types = f.type_index();
            // The last name is never given to a type, and a table may hold it.
            for t in tables {
                let t: crate::TypeRef = t.parse().unwrap();
                assert_eq!(index.type_uid(&t), f.type_uid(&t), "round {round}");
                assert_eq!(types.get(&t).copied(), f.type_uid(&t), "round {round}");
            }
            let other = sample();
            for t in tables {
                let t: TableName = t.parse().unwrap();
                assert_eq!(
                    index.table_uid(&t),
                    f.table_uid(&t),
                    "round {round}: {t}",
                    t = t.raw()
                );
                assert_eq!(index.resolved_in(&t, &other), f.resolved_in(&t, &other));
                let scanned: Vec<(&Uid, &ColumnRef)> =
                    f.columns.iter().filter(|(_, c)| c.table == t).collect();
                assert_eq!(index.columns_of(&t).collect::<Vec<_>>(), scanned);
                for c in columns {
                    let c = t.column(c);
                    assert_eq!(
                        index.column_uid(&c),
                        f.column_uid(&c),
                        "round {round}: {c}",
                        c = c.raw()
                    );
                }
            }
            for r in roles.iter().chain(&["absent"]) {
                assert_eq!(
                    index.role_uid(&crate::RoleName::from(*(r))),
                    f.role_uid(&crate::RoleName::from(*(r))),
                    "round {round}: {r}"
                );
            }
            for e in extensions.iter().chain(&["absent"]) {
                let e = crate::ObjectLocalName::new(*e);
                assert_eq!(
                    index.extension_uid(&e),
                    f.extension_uid(&e),
                    "round {round}"
                );
            }
            for s in search.iter().chain(&["dictionary app.absent"]) {
                let s: crate::SearchRef = s.parse().unwrap();
                assert_eq!(index.search_uid(&s), f.search_uid(&s), "round {round}");
            }
            let absent: TableName = "z.absent".parse().unwrap();
            assert_eq!(index.table_uid(&absent), None);
            assert_eq!(index.columns_of(&absent).count(), 0);
            assert_eq!(index.column_uid(&absent.column("id")), None);
        }
    }

    /// The names in a refusal are the file's, and a file may hold a line break
    /// or a terminal sequence in a name (DEC-2032.1, #2035).
    #[test]
    fn a_refusal_shows_the_name_it_names_escaped() {
        let hostile = "x\n\u{1b}[31mred\r";
        let shown = "x\\n\\u{1b}[31mred\\r";
        let mut duplicate = sample();
        duplicate.tables.clear();
        duplicate.columns.clear();
        duplicate
            .tables
            .insert(uid("t_a9k2mq"), TableName::new("app", hostile));
        duplicate
            .tables
            .insert(uid("t_b9k2mq"), TableName::new("app", hostile));
        let mut orphan = IdsFile::default();
        orphan
            .columns
            .insert(uid("c_k7x2mq"), TableName::new("app", hostile).column("c"));
        let mut not_held = sample();
        not_held.tables.clear();
        not_held.columns.clear();
        not_held
            .tables
            .insert(uid("t_a9k2mq"), TableName::new("app", hostile));
        for (what, refusal) in [
            ("a duplicate name", duplicate.validate().unwrap_err()),
            ("an orphan column", orphan.validate().unwrap_err()),
            (
                "a name the schema does not hold",
                IdsError::NotHeld {
                    uid: uid("t_a9k2mq"),
                    name: format!("app.{hostile}"),
                },
            ),
        ] {
            let text = refusal.to_string();
            assert!(!text.chars().any(char::is_control), "{what}: {text:?}");
            assert!(text.contains(shown), "{what}: {text}");
        }
        // Negative: a Unicode name is shown as the file spells it.
        let mut unicode = IdsFile::default();
        unicode.columns.insert(uid("c_k7x2mq"), col("app.名前.ünï"));
        let text = unicode.validate().unwrap_err().to_string();
        assert!(text.contains("`app.名前.ünï`"), "{text}");
    }
}

#[cfg(test)]
mod managed_type_tests {
    use super::*;

    #[test]
    fn type_ids_are_optional_under_version_one_and_validate_their_own_namespace() {
        let mut ids: IdsFile = serde_json::from_str(r#"{"version":1}"#).unwrap();
        assert!(ids.types.is_empty());
        let name = crate::TypeRef::new("app", "mood").unwrap();
        let uid: Uid = "y_000001".parse().unwrap();
        ids.types.insert(uid.clone(), name.clone());
        ids.validate().unwrap();
        assert_eq!(
            serde_json::from_str::<IdsFile>(&serde_json::to_string(&ids).unwrap()).unwrap(),
            ids
        );
        let mut wrong = ids.clone();
        wrong
            .types
            .insert("r_000002".parse().unwrap(), name.clone());
        assert!(matches!(
            wrong.validate(),
            Err(IdsError::KindMismatch { .. })
        ));
        let mut duplicate = ids.clone();
        duplicate
            .types
            .insert("y_000002".parse().unwrap(), name.clone());
        assert!(matches!(
            duplicate.validate(),
            Err(IdsError::DuplicateName { .. })
        ));
        assert!(matches!(
            ids.check_held_by(&crate::Schema::default()),
            Err(IdsError::NotHeld { .. })
        ));
        ids.tombstones.insert(
            uid,
            Tombstone {
                require: None,
                was: name.raw().to_string(),
                dropped_at: "2026-10-23".into(),
                reason: "fixture".into(),
                operator: "test".into(),
            },
        );
        assert!(matches!(
            ids.validate(),
            Err(IdsError::LiveAndTombstoned { .. })
        ));
    }
}

#[cfg(test)]
mod extension_tests {
    use super::*;

    #[test]
    fn extension_identities_are_compatible_but_strict_about_ownership() {
        let mut ids: IdsFile = serde_json::from_value(
            serde_json::json!({"version": CURRENT_VERSION, "tables": {}, "columns": {}}),
        )
        .unwrap();
        assert!(ids.extensions.is_empty());
        assert!(!serde_json::to_string(&ids).unwrap().contains("extensions"));
        let uid: Uid = "e_000001".parse().unwrap();
        assert_eq!(uid.kind(), UidKind::Extension);
        ids.extensions.insert(uid.clone(), "citext".into());
        ids.validate().unwrap();
        assert!(ids.contains_uid(&uid));
        assert_eq!(ids.extension_uid(&"citext".into()), Some(&uid));
        assert!(ids.check_held_by(&crate::Schema::default()).is_err());
        let mut schema = crate::Schema::default();
        schema.extensions.insert(
            "citext".into(),
            crate::Extension {
                schema: "public".into(),
                version: "1.4".into(),
            },
        );
        ids.check_held_by(&schema).unwrap();
        assert_eq!(
            serde_json::from_str::<IdsFile>(&serde_json::to_string(&ids).unwrap()).unwrap(),
            ids
        );
        let mut bad = ids.clone();
        bad.extensions
            .insert("e_000002".parse().unwrap(), "citext".into());
        assert!(matches!(
            bad.validate(),
            Err(IdsError::DuplicateName { .. })
        ));
        let mut bad = ids.clone();
        bad.extensions
            .insert("y_000002".parse().unwrap(), "hstore".into());
        assert!(matches!(bad.validate(), Err(IdsError::KindMismatch { .. })));
        ids.tombstones.insert(
            uid,
            Tombstone {
                was: "citext".into(),
                dropped_at: "2026-10-29".into(),
                reason: "retired".into(),
                operator: "operator".into(),
                require: None,
            },
        );
        assert!(matches!(
            ids.validate(),
            Err(IdsError::LiveAndTombstoned { .. })
        ));
    }

    #[test]
    fn a_snapshot_without_extensions_owns_none_and_new_checksums_pin_exact_packages() {
        let old = crate::StateSnapshot::new(
            crate::StateKind::Baseline,
            "postgres",
            crate::Schema::default(),
            IdsFile::default(),
            "operator",
        );
        let json = serde_json::to_value(&old).unwrap();
        assert!(json["schema"].get("extensions").is_none());
        let back = crate::StateSnapshot::from_json(&json.to_string()).unwrap();
        assert!(back.schema.extensions.is_empty());
        assert!(back.ids.extensions.is_empty());
        let mut new = old.clone();
        new.schema.extensions.insert(
            "citext".into(),
            crate::Extension {
                schema: "public".into(),
                version: "1.4".into(),
            },
        );
        new.ids
            .extensions
            .insert("e_000001".parse().unwrap(), "citext".into());
        assert_ne!(
            crate::plan::state_checksum(&old.schema, &old.ids),
            crate::plan::state_checksum(&new.schema, &new.ids)
        );
        let back = crate::StateSnapshot::from_json(&serde_json::to_string(&new).unwrap()).unwrap();
        assert_eq!(back.schema, new.schema);
        assert_eq!(back.version, crate::state::CURRENT_VERSION);
    }
}

#[cfg(test)]
mod search_tests {
    use super::*;

    /// Text search identities are a compatible evolution under version 1, own the `s_`
    /// prefix, and are as strict about ownership as a type's (DEC-2728.2).
    #[test]
    fn search_identities_are_compatible_and_strict_about_kind_and_name() {
        let mut ids: IdsFile = serde_json::from_value(
            serde_json::json!({"version": CURRENT_VERSION, "tables": {}, "columns": {}}),
        )
        .unwrap();
        assert!(ids.search.is_empty());
        assert!(!serde_json::to_string(&ids).unwrap().contains("search"));
        let uid: Uid = "s_000001".parse().unwrap();
        assert_eq!(uid.kind(), UidKind::Search);
        let name: crate::SearchRef = "config app.docs".parse().unwrap();
        ids.search.insert(uid.clone(), name.clone());
        ids.validate().unwrap();
        assert!(ids.contains_uid(&uid));
        assert_eq!(ids.search_uid(&name), Some(&uid));
        // A dictionary of the same name is another object.
        assert_eq!(
            ids.search_uid(&"dictionary app.docs".parse().unwrap()),
            None
        );
        assert!(ids.check_held_by(&crate::Schema::default()).is_err());
        let mut schema = crate::Schema::default();
        schema.search.insert(
            name.clone(),
            crate::SearchObject::Config {
                parser: "pg_catalog.\"default\"".parse().unwrap(),
                mappings: BTreeMap::new(),
            },
        );
        ids.check_held_by(&schema).unwrap();
        assert_eq!(
            serde_json::from_str::<IdsFile>(&serde_json::to_string(&ids).unwrap()).unwrap(),
            ids
        );
        let mut bad = ids.clone();
        bad.search.insert("s_000002".parse().unwrap(), name);
        assert!(matches!(
            bad.validate(),
            Err(IdsError::DuplicateName { .. })
        ));
        let mut bad = ids.clone();
        bad.search.insert(
            "y_000002".parse().unwrap(),
            "config app.other".parse().unwrap(),
        );
        assert!(matches!(bad.validate(), Err(IdsError::KindMismatch { .. })));
        ids.tombstones.insert(
            uid,
            Tombstone {
                require: None,
                was: "config app.docs".into(),
                dropped_at: "2026-11-11".into(),
                reason: "retired".into(),
                operator: "operator".into(),
            },
        );
        assert!(matches!(
            ids.validate(),
            Err(IdsError::LiveAndTombstoned { .. })
        ));
    }
}
