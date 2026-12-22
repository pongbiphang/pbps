//! What each operation creates, removes, rewrites and requires (#1776 slice
//! S1b-i, DEC-1954.1).
//!
//! `docs/ORDERING.md` states, per kind of change, what has to hold before it
//! runs and what it takes away. [`effects`] is that table in code: an
//! exhaustive match over [`Change`] with no wildcard arm, so a kind that
//! arrives without its effects does not compile, which is the point of the
//! slice. The match reads the operation's own payload. The two snapshots
//! supply only the other end of a change: the baseline says what a drop takes
//! with it and what stands over a column, the desired state says what a
//! created table must be able to rely on. Neither is asked what the step
//! does (DEC-1961.1).
//!
//! # Reading the vocabulary
//!
//! A [`Resource`] is an instance of an object ([`Resource::Object`]) or the
//! values a column or table holds ([`Resource::Column`]). Every kind of
//! change lists what it makes, ends or rewrites, and what it needs, as
//! [`Requirement`]s:
//!
//! - [`Requirement::Exists`]: some instance stands. Where the plan both ends
//!   and recreates the object, this is ambiguous and the edge builder says so
//!   rather than guessing a side.
//! - [`Requirement::Is`]: one named instance stands: the baseline's (a step
//!   that removes what is there) or the plan's (a step that builds on what the
//!   plan leaves).
//! - [`Requirement::Absent`]: nothing of the object stands, because it would
//!   block the step. A dependent in the way, such as a foreign key into a table
//!   about to be dropped.
//! - [`Requirement::ReleaseGap`]: when separate operations release and restore
//!   the object, this step runs in their gap; otherwise nothing is required.
//! - [`Requirement::NotBoundTo`]: a surface is absent or its live FK binds a
//!   known different table UID. Unknown bindings still block retirement.
//! - [`Requirement::Reads`]: the values under a key, after every write of
//!   them. A check or a key validates the rows, and a tightened NOT NULL reads
//!   the NULLs the writes before it leave.
//! - [`Requirement::BeforeRewrite`]: this step runs before other rewrites of
//!   the key, without requiring its presence or choosing an incarnation.
//! - [`Requirement::Bound`]: an input the resolver's evidence binds the object
//!   to. `effects` never builds one: evidence is not in a step's payload.
//!
//! # What is deliberately not here
//!
//! - What an expression or a body names is a lexical question, answered by the
//!   dialect's lexer. It is the engine's, so `Dialect::engine_effects` adds it
//!   (DEC-1954.3), and `Lexical` edges come from S6a.
//! - Name slots, the claims a step makes on an address: [`super::names`]
//!   (DEC-1964.1), read beside these by `pbps_diff::order::slots`. A step
//!   that reads a table by name is ordered against the renames of the table by
//!   the name it spells (DEC-1954.4), which is the evidence and not a
//!   position.

use crate::ColumnName;
use crate::ObjectLocalName;
use std::collections::{BTreeMap, BTreeSet};

use super::{
    ColumnKey, Definition, Incarnation, ObjectKey, Operation, OwnerError, Owners, PartKey,
    Recorded, RowSide, Spelling, Transition,
};
use crate::ColumnChange;
use crate::ConstraintChange;
use crate::ExtensionChange;
use crate::GrantChange;
use crate::IndexChange;
use crate::ModuleChange;
use crate::ModuleEdit;
use crate::PartitionChange;
use crate::PolicyChange;
use crate::RoleChange;
use crate::RowChange;
use crate::SearchChange;
use crate::TableChange;
use crate::TablePropertyChange;
use crate::TypeChange;
use crate::TypeValueChange;
use crate::{
    Change, ColumnRef, GrantTarget, IdsFile, IndexKey, ReplicaIdentity, RowKey, Schema, Table,
    TableName, ValueSource,
};

/// A thing a step makes, ends or rewrites.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Resource {
    /// One instance of an object: the baseline's or the plan's.
    Object(ObjectKey, Incarnation),
    /// The values under a key: a column's values, or, under a table's key,
    /// the rows it holds.
    Column(ObjectKey),
}

impl Resource {
    pub fn key(&self) -> &ObjectKey {
        match self {
            Resource::Object(key, _) | Resource::Column(key) => key,
        }
    }
}

/// An input an object is bound to by the resolver's evidence, and the
/// instance of it the binding names.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BoundInput {
    pub input: ObjectKey,
    pub incarnation: Incarnation,
}

/// What has to hold before a step runs.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Requirement {
    Exists(ObjectKey),
    /// The shared slot description checks this holder at its input address.
    Holds(super::Named),
    Is(ObjectKey, Incarnation),
    Bound(ObjectKey, BoundInput),
    Absent(ObjectKey),
    /// Runs between separate release and restoration operations on this key.
    /// Without both halves, imposes no presence or ordering requirement
    /// (DEC-1896.1). A single in-place replacement has no release gap.
    ReleaseGap(ObjectKey),
    /// No live incarnation of this surface may bind the retiring table.
    /// Missing binding evidence is conservative, not proof of a new target.
    NotBoundTo {
        surface: ObjectKey,
        target: Recorded,
    },
    /// Values within the input's required incarnation, before its removal;
    /// an unqualified read retains the ordinary after-every-write rule.
    /// Not in the
    /// issue's list of four: `Exists` on a table cannot tell a reader of its
    /// rows from a user of its definition (DEC-1954.2).
    Reads(ObjectKey),
    /// This step precedes other operations rewriting the key. This states
    /// order, not presence or an incarnation (DEC-2228.1).
    BeforeRewrite(ObjectKey),
}

impl Requirement {
    /// The key a requirement is about.
    pub fn key(&self) -> &ObjectKey {
        match self {
            Requirement::Holds(named) => &named.holder,
            Requirement::NotBoundTo { surface, .. } => surface,
            Requirement::Exists(key)
            | Requirement::Is(key, _)
            | Requirement::Bound(key, _)
            | Requirement::Absent(key)
            | Requirement::ReleaseGap(key)
            | Requirement::Reads(key)
            | Requirement::BeforeRewrite(key) => key,
        }
    }
}

/// The target of one incarnation of an FK surface. Absence of this fact is
/// unknown; conflicting facts are also unknown (DEC-2298.7).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForeignKeyBinding {
    pub surface: ObjectKey,
    pub incarnation: Incarnation,
    pub target: Recorded,
}

/// One step's effects, from its payload and the other end of its change.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Effects {
    pub bindings: Vec<ForeignKeyBinding>,
    pub lifetimes: Vec<super::Lifetime>,
    pub creates: Vec<Resource>,
    pub removes: Vec<Resource>,
    pub rewrites: Vec<Resource>,
    pub requires: Vec<Requirement>,
    /// Recursion/transfer facts are resolved by order, never endpoint unions.
    pub symbolic: Vec<super::symbolic::Clause>,
}

impl Effects {
    /// The incarnation explicitly required by a row/tree or column input.
    /// Unknown or conflicting evidence does not invent a lifetime.
    pub fn read_incarnation(&self, key: &ObjectKey) -> Option<Incarnation> {
        let mut incarnations = self.requires.iter().filter_map(|r| match r {
            Requirement::Is(k, incarnation) if k == key => Some(*incarnation),
            Requirement::Bound(_, b) if &b.input == key => Some(b.incarnation),
            Requirement::Is(..)
            | Requirement::Bound(..)
            | Requirement::Holds(_)
            | Requirement::Exists(_)
            | Requirement::Absent(_)
            | Requirement::ReleaseGap(_)
            | Requirement::NotBoundTo { .. }
            | Requirement::Reads(_)
            | Requirement::BeforeRewrite(_) => None,
        });
        let first = incarnations.next()?;
        incarnations.all(|i| i == first).then_some(first)
    }

    pub fn is_empty(&self) -> bool {
        self.bindings.is_empty()
            && self.lifetimes.is_empty()
            && self.creates.is_empty()
            && self.removes.is_empty()
            && self.rewrites.is_empty()
            && self.requires.is_empty()
            && self.symbolic.is_empty()
    }

    /// A known, unambiguous target; omitted or contradictory evidence refuses
    /// to prove that a live FK has stopped referring to a retiring table.
    pub fn bound_target(&self, key: &ObjectKey, incarnation: Incarnation) -> Option<&Recorded> {
        let mut targets = self
            .bindings
            .iter()
            .filter(|b| &b.surface == key && b.incarnation == incarnation)
            .map(|b| &b.target);
        let first = targets.next()?;
        targets.all(|t| t == first).then_some(first)
    }

    /// What `other` adds, merged: the engine's effects beside the portable
    /// ones.
    pub fn merged(mut self, other: Effects) -> Effects {
        for (mine, theirs) in [
            (&mut self.creates, other.creates),
            (&mut self.removes, other.removes),
            (&mut self.rewrites, other.rewrites),
        ] {
            for r in theirs {
                if !mine.contains(&r) {
                    mine.push(r);
                }
            }
        }
        for binding in other.bindings {
            if !self.bindings.contains(&binding) {
                self.bindings.push(binding);
            }
        }
        for lifetime in other.lifetimes {
            if !self.lifetimes.contains(&lifetime) {
                self.lifetimes.push(lifetime);
            }
        }
        for r in other.requires {
            if !self.requires.contains(&r) {
                self.requires.push(r);
            }
        }
        for clause in other.symbolic {
            if !self.symbolic.contains(&clause) {
                self.symbolic.push(clause);
            }
        }
        self
    }
}

/// The schema-bound references of each module, as a connected capture read
/// them from the engine rather than as the lexer guesses them (DEC-2143.8).
///
/// A caller present in a map has complete coverage: its callees are exactly
/// the listed modules, and the lexical approximation is not consulted for it.
/// A caller absent from it keeps the approximation, so a plan without a
/// capture orders as it always did. Typed data, never a query: the dialect
/// stays pure (like the server version `with_server_version` hands PostgreSQL).
/// It is an input to ordering at plan time only; it is not part of a saved
/// plan or of its evidence.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Captured {
    /// By module, as the target holds it now.
    pub before: BTreeMap<crate::ModuleId, BTreeSet<crate::ModuleId>>,
    /// By module, as the declarations compile on the scratch database.
    pub after: BTreeMap<crate::ModuleId, BTreeSet<crate::ModuleId>>,
}

impl Captured {
    pub fn is_empty(&self) -> bool {
        self.before.is_empty() && self.after.is_empty()
    }
}

/// One side of a change: a state and its identity mapping.
#[derive(Debug, Clone, Copy)]
pub struct Snapshot<'a> {
    pub schema: &'a Schema,
    pub ids: &'a IdsFile,
}

struct Cx<'a> {
    op: &'a Operation,
    owners: &'a dyn Owners,
    before: Snapshot<'a>,
    after: Snapshot<'a>,
    spelling: Spelling,
    inbound: &'a Inbound,
    fx: Effects,
}

/// The baseline's foreign keys by the table they reference, read from the
/// baseline once for every step of a pass that asks about them (#3557).
///
/// Five steps ask which keys of the baseline point at a table: a drop, a
/// column drop, a retype, a primary key change, a row delete. The answer
/// depends on the baseline and on who owns each table's name at the baseline,
/// and on nothing the step says: a baseline name is answered the same whatever
/// address chain the step carries. So a pass that reads many steps over one
/// baseline and one set of owners builds this once ([`Inbound`]), and a pass
/// with no step that asks builds nothing. It is private to its pass and built
/// from the pass's own inputs (`EffectsPass`), never stored in a type whose
/// fields another writer can change (DEC-3557.4). This walk is the only place
/// the baseline's tables are read for them: a function that scans the tables
/// itself would be a second one.
struct InboundKeys {
    /// For each table, the keys of every table (its own included) that
    /// reference it: tables in map order, a table's keys in name order.
    by_target: BTreeMap<TableName, Vec<InboundKey>>,
    /// The first two tables whose baseline owner could not be read, in map
    /// order, each with its refusal. Every scan read each table's owner before
    /// its keys, so an unreadable one refused the step, even when unrelated;
    /// two are enough because the only scan that skips a table (a drop's own)
    /// skips one.
    unreadable: Vec<(TableName, OwnerError)>,
}

/// One foreign key of the baseline, as the steps that ask for it read it.
struct InboundKey {
    /// The table that holds the key, which may be the table it references.
    from: TableName,
    owner: Recorded,
    name: ObjectLocalName,
    references_columns: Vec<ColumnName>,
}

/// The lazily built [`InboundKeys`] of one pass: built at most once, and not
/// at all unless a step asks.
#[derive(Default)]
pub(super) struct Inbound(std::sync::OnceLock<InboundKeys>);

#[cfg(any(test, feature = "count-index-builds"))]
thread_local! {
    static INBOUND_WALKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How many times this thread has walked the baseline's tables to build the
/// foreign keys' index, for a test that holds a pass to one walk however many
/// of its steps ask (#3557).
#[cfg(any(test, feature = "count-index-builds"))]
pub fn inbound_walks() -> usize {
    INBOUND_WALKS.with(std::cell::Cell::get)
}

/// What the models answer to "who holds this name?" when the question could
/// be asked. The error stays inside the two answers that are no fault of the
/// reader, so a site that has to refuse can return the original refusal.
///
/// Absent, empty and unreadable are three different things (AGENTS.md), and
/// a lookup that returns `Option` merges them. Only the first two are answers;
/// an unreadable name (`Names`, `Outside`, `Rebuild`) is never one, and
/// [`door`] returns it as an `Err` for every site alike (DEC-2993.1).
pub(super) enum Answer<T> {
    /// The name is held at the asked moment.
    Held(T),
    /// The project does not declare the name: a package's, the cluster's or a
    /// view's. Not evidence about the plan.
    Undeclared(OwnerError),
    /// The project declares the name and nobody holds it at that moment.
    Vacant(OwnerError),
}

impl<T> Answer<T> {
    /// The rule for the object a step changes: it has to be held, and any
    /// other answer is the original refusal. A step that cannot say which
    /// object it changes has no facts worth stating.
    pub(super) fn subject(self) -> Result<T, OwnerError> {
        match self {
            Answer::Held(held) => Ok(held),
            Answer::Undeclared(why) | Answer::Vacant(why) => Err(why),
        }
    }

    /// The rule for an object a step only points at. An undeclared name
    /// states nothing about itself and keeps the step's other facts: the plan
    /// cannot order against what it does not declare. A vacant one is a
    /// declared name that nobody holds at that moment, which is a refusal
    /// unless the site has a stated reason to read it otherwise; such a site
    /// matches on [`Answer`] itself and writes that reason.
    pub(super) fn reference(self) -> Result<Option<T>, OwnerError> {
        match self {
            Answer::Held(held) => Ok(Some(held)),
            Answer::Undeclared(_) => Ok(None),
            Answer::Vacant(why) => Err(why),
        }
    }
}

/// Sorts what a lookup said into the three answers. The one place an error
/// is read: every lookup of a name goes through here, so no site can turn an
/// unreadable name into "nothing there".
pub(super) fn door<T>(found: Result<T, OwnerError>) -> Result<Answer<T>, OwnerError> {
    match found {
        Ok(held) => Ok(Answer::Held(held)),
        Err(why @ OwnerError::Unmanaged { .. }) => Ok(Answer::Undeclared(why)),
        Err(why @ OwnerError::Vacant { .. }) => Ok(Answer::Vacant(why)),
        Err(
            why @ (OwnerError::Names { .. }
            | OwnerError::Outside { .. }
            | OwnerError::Rebuild { .. }),
        ) => Err(why),
    }
}

impl<'a> Cx<'a> {
    /// A table, at the moment the name belongs to. Most names belong to the
    /// step's own moment ([`Cx::table`]); one that comes from the desired
    /// state asks for `Spelling::Final`.
    fn table_at(
        &self,
        name: &TableName,
        spelling: Spelling,
    ) -> Result<Answer<Recorded>, OwnerError> {
        door(self.owners.table(name, spelling).map(Recorded))
    }

    fn table(&self, name: &TableName) -> Result<Answer<Recorded>, OwnerError> {
        self.table_at(name, self.spelling)
    }

    fn column_at(
        &self,
        column: &ColumnRef,
        spelling: Spelling,
    ) -> Result<Answer<ColumnKey>, OwnerError> {
        door(
            self.owners
                .column(column, spelling)
                .map(|uid| ColumnKey::Recorded(Recorded(uid))),
        )
    }

    fn column(&self, column: &ColumnRef) -> Result<Answer<ColumnKey>, OwnerError> {
        self.column_at(column, self.spelling)
    }

    fn role(&self, name: &crate::RoleName) -> Result<Answer<Recorded>, OwnerError> {
        door(self.owners.role(name, self.spelling).map(Recorded))
    }

    /// A name as the baseline or the desired state spells it, read as a
    /// reference (DEC-2993.2): held gives the key; a name the project does not
    /// declare is nobody's key and gives nothing; a name the models cannot
    /// read, or that is declared and vacant, is the original refusal.
    fn base_table(&self, name: &TableName) -> Result<Option<Recorded>, OwnerError> {
        self.table_at(name, Spelling::Base)?.reference()
    }

    fn final_table(&self, name: &TableName) -> Result<Option<Recorded>, OwnerError> {
        self.table_at(name, Spelling::Final)?.reference()
    }

    fn base_column(&self, column: &ColumnRef) -> Result<Option<ColumnKey>, OwnerError> {
        self.column_at(column, Spelling::Base)?.reference()
    }

    fn final_column(&self, column: &ColumnRef) -> Result<Option<ColumnKey>, OwnerError> {
        self.column_at(column, Spelling::Final)?.reference()
    }

    /// The baseline's table under this uid, with the name it holds.
    fn base_of(&self, owner: &Recorded) -> Option<(&'a TableName, &'a Table)> {
        let name = self.before.ids.tables.get(owner.uid())?;
        Some((name, self.before.schema.tables.get(name)?))
    }

    /// The desired state's table under this uid.
    fn final_of(&self, owner: &Recorded) -> Option<(&'a TableName, &'a Table)> {
        let name = self.after.ids.tables.get(owner.uid())?;
        Some((name, self.after.schema.tables.get(name)?))
    }

    /// The dictionaries a text search object uses: each one the plan holds is final first, and
    /// one it does not declare is the engine's or a package's.
    fn search_uses(&mut self, object: &crate::SearchObject) {
        for dictionary in object.dictionaries() {
            if let Some(uid) = self.after.ids.search_uid(&dictionary) {
                self.requires(Requirement::Is(
                    ObjectKey::Search(Recorded(uid.clone())),
                    Incarnation::Final,
                ));
            } else {
                self.package_input(dictionary.name.schema());
            }
        }
    }

    fn requires(&mut self, requirement: Requirement) {
        if !self.fx.requires.contains(&requirement) {
            self.fx.requires.push(requirement);
        }
    }

    fn exists(&mut self, key: ObjectKey) {
        self.requires(Requirement::Exists(key));
    }

    fn rewrites(&mut self, resource: Resource) {
        if !self.fx.rewrites.contains(&resource) {
            self.fx.rewrites.push(resource);
        }
    }

    fn creates(&mut self, resource: Resource) {
        if !self.fx.creates.contains(&resource) {
            self.fx.creates.push(resource);
        }
    }

    fn removes(&mut self, resource: Resource) {
        if !self.fx.removes.contains(&resource) {
            self.fx.removes.push(resource);
        }
    }

    /// The values of a column are written. A reader of the whole table's
    /// rows is ordered after this through the table the step requires, not
    /// by a second write: two retypes of different columns of one table do
    /// not write one thing (DEC-1954.2).
    fn writes_values(&mut self, column: ObjectKey, _owner: &Recorded) {
        self.rewrites(Resource::Column(column));
    }

    /// What giving the column `uid` another type rewrites and requires.
    fn retypes(&mut self, owner: &Recorded, uid: &crate::Uid) -> Result<(), OwnerError> {
        let key = ColumnKey::Recorded(Recorded(uid.clone()));
        self.rewrites(Resource::Object(
            ObjectKey::Column(key.clone()),
            Incarnation::Final,
        ));
        self.writes_values(ObjectKey::Column(key.clone()), owner);
        // A default written for the old type blocks the retype, and one
        // written for the new type follows it (DEC-1168.1).
        self.requires(Requirement::ReleaseGap(ObjectKey::Default(key.clone())));
        self.partition_default_gaps(owner, &key)?;
        if self.default_goes(owner, &key) {
            self.requires(Requirement::Absent(ObjectKey::Default(key)));
        }
        // A foreign key the plan drops, over the column or into it, goes
        // first: the engine refuses a retype that leaves the key's two sides
        // incompatible. One that stands throughout is no order (it is
        // rebuilt or kept by the engine).
        self.requires_foreign_keys_over_column_gone(owner, uid)
    }

    fn part(owner: &Recorded, part: PartKey) -> ObjectKey {
        ObjectKey::Part {
            table: owner.clone(),
            part,
        }
    }

    fn not_null(column: ColumnKey) -> ObjectKey {
        ObjectKey::NotNull(column)
    }
}

/// What `op` creates, removes, rewrites and requires.
///
/// `before` and `after` are the baseline and the desired state. A drop reads
/// what stood from the first; a creation reads what its table must rely on
/// from the second. The engine-specific part, what only the dialect's lexer
/// or catalog knows, is `Dialect::engine_effects`, merged by the caller.
pub fn effects(
    op: &Operation,
    owners: &dyn Owners,
    before: Snapshot<'_>,
    after: Snapshot<'_>,
) -> Result<Effects, OwnerError> {
    effects_with(op, owners, before, after, &Inbound::default())
}

/// [`effects`] over the inbound keys a pass holds for all its steps.
pub(super) fn effects_with(
    op: &Operation,
    owners: &dyn Owners,
    before: Snapshot<'_>,
    after: Snapshot<'_>,
    inbound: &Inbound,
) -> Result<Effects, OwnerError> {
    let mut cx = Cx {
        op,
        owners,
        before,
        after,
        spelling: op.origin().spelling(),
        inbound,
        fx: Effects::default(),
    };
    let defined = op.defines(owners)?;
    for Definition { key, transition } in defined {
        match transition {
            Transition::Ends => cx.removes(Resource::Object(key, Incarnation::Base)),
            Transition::Produces => cx.creates(Resource::Object(key, Incarnation::Final)),
        }
    }
    cx.by_kind()?;
    cx.type_inputs()?;
    cx.fx.requires.extend(
        super::slots::read_names(op, owners)?
            .into_iter()
            .map(Requirement::Holds),
    );
    cx.binding_facts()?;
    Ok(cx.fx)
}

impl Cx<'_> {
    fn type_input(&mut self, ty: &crate::ColumnType) -> Result<(), OwnerError> {
        let Some(name) = ty.type_ref() else {
            return Ok(());
        };
        // A reference (DEC-2993.2): a type the project does not declare is a
        // package's; one it declares and nobody holds, or that cannot be read,
        // is a refusal and never a package's.
        match door(self.owners.managed_type(name, Spelling::Final))?.reference()? {
            Some(uid) => self.requires(Requirement::Is(
                ObjectKey::Type(Recorded(uid)),
                Incarnation::Final,
            )),
            None => self.package_input(name.schema()),
        }
        Ok(())
    }

    /// An object this project does not manage is a package's when a package
    /// stands in the schema it names: a domain, a column or an array over it
    /// waits for the plan's create, update or move of that package, as one
    /// over a managed type waits for its create (DEC-2447.12, DEC-2447.13).
    /// Asked of the final schema, so an object named in the destination of a
    /// move needs the move. Any package standing in that schema counts, which
    /// can only add an edge a package change already makes true: packages sort
    /// first. The one place a provider-owned object of any kind (a type, later
    /// an operator class or an operator) turns a name into that edge.
    fn package_input(&mut self, schema: &str) {
        let packages: Vec<_> = self
            .after
            .ids
            .extensions
            .iter()
            .filter(|(_, package)| {
                self.after
                    .schema
                    .extensions
                    .get(*package)
                    .is_some_and(|e| e.schema == schema)
            })
            .map(|(uid, _)| uid.clone())
            .collect();
        for uid in packages {
            self.requires(Requirement::Is(
                ObjectKey::Extension(Recorded(uid)),
                Incarnation::Final,
            ));
        }
    }

    /// An index or exclusion key naming an operator class of a package waits for
    /// the plan's create, update or move of that package, as a column of its type
    /// does (DEC-2447.14). The class is named by its schema, as a type is.
    fn class_inputs(&mut self, keys: &[crate::IndexColumn]) {
        for schema in keys
            .iter()
            .filter_map(|k| k.opclass.as_ref()?.schema().map(str::to_owned))
        {
            self.package_input(&schema);
        }
    }

    // Only operations that introduce a typed input consume this requirement.
    #[allow(clippy::wildcard_enum_match_arm)]
    fn type_inputs(&mut self) -> Result<(), OwnerError> {
        match self.op.change() {
            // A rename names the domain and not what it is built on, so only
            // a creation needs its base standing in its final incarnation.
            Change::Type(TypeChange::CreateType { definition, .. }) => {
                if let crate::ManagedType::Domain { base, .. } = definition.as_ref() {
                    self.type_input(base)?;
                }
            }
            // A domain's replacement is created from its final declaration, so
            // the type it is built on stands in its final incarnation first:
            // after the label renames and additions that make the labels its
            // default and checks name. One built on a type the plan rebuilds
            // is created over that type's replacement (`over`), after its
            // creation, and needs no more (DEC-1635.9).
            Change::TypeValue(TypeValueChange::EnumRebuild {
                step:
                    crate::EnumRebuildStep::Create {
                        definition,
                        over: None,
                        ..
                    },
                ..
            }) => {
                if let crate::ManagedType::Domain { base, .. } = definition.as_ref() {
                    self.type_input(base)?;
                }
            }
            Change::Table(TableChange::CreateTable { table, .. }) => {
                for column in table.columns.values() {
                    self.type_input(&column.ty)?;
                }
                for index in table.indexes.values() {
                    self.class_inputs(&index.columns);
                }
                for constraint in table.exclude.values() {
                    let keys: Vec<_> = constraint.keys.iter().map(|k| k.key.clone()).collect();
                    self.class_inputs(&keys);
                }
            }
            Change::Index(IndexChange::AddIndex { index, .. }) => self.class_inputs(&index.columns),
            Change::Column(ColumnChange::AddColumn { column, .. }) => {
                self.type_input(&column.ty)?
            }
            Change::Column(ColumnChange::AlterColumnType { to, .. }) => self.type_input(to)?,
            Change::Table(TableChange::EditStoredTypes { columns, .. }) => {
                for retype in columns {
                    self.type_input(&retype.to)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn type_releases(&mut self, name: &crate::TypeRef) {
        let mut required = Vec::new();
        for (table_name, table) in &self.before.schema.tables {
            let Some(table_uid) = self.before.ids.table_uid(table_name) else {
                continue;
            };
            for (column_name, column) in &table.columns {
                if column.ty.type_ref() != Some(name) {
                    continue;
                }
                if !self.after.ids.tables.contains_key(table_uid) {
                    required.push(Requirement::Absent(ObjectKey::Table(Recorded(
                        table_uid.clone(),
                    ))));
                } else if let Some(uid) =
                    self.before.ids.column_uid(&table_name.column(column_name))
                {
                    let key = ObjectKey::Column(ColumnKey::Recorded(Recorded(uid.clone())));
                    if self.after.ids.columns.contains_key(uid) {
                        required.push(Requirement::Is(key, Incarnation::Final));
                    } else {
                        required.push(Requirement::Absent(key));
                    }
                }
            }
        }
        for (other_name, definition) in &self.before.schema.types {
            if let crate::ManagedType::Domain { base, .. } = definition
                && base.type_ref() == Some(name)
                && let Some(uid) = self.before.ids.type_uid(other_name)
            {
                required.push(Requirement::Absent(ObjectKey::Type(Recorded(uid.clone()))));
            }
        }
        for r in required {
            self.requires(r);
        }
    }

    fn binding_facts(&mut self) -> Result<(), OwnerError> {
        for resource in self
            .fx
            .creates
            .iter()
            .chain(&self.fx.removes)
            .chain(&self.fx.rewrites)
        {
            let Resource::Object(
                surface @ ObjectKey::Part {
                    table,
                    part: PartKey::ForeignKey(name),
                },
                incarnation,
            ) = resource
            else {
                continue;
            };
            let target = match incarnation {
                Incarnation::Base => self
                    .base_of(table)
                    .and_then(|(_, t)| t.foreign_keys.get(name))
                    .map(|fk| self.base_table(&fk.references_table))
                    .transpose()?
                    .flatten(),
                Incarnation::Final => {
                    // Restoration payloads may use an intermediate address absent
                    // from both endpoints. The typed payload is authoritative.
                    let fk = if let Change::Constraint(ConstraintChange::AddForeignKey {
                        name: n,
                        constraint,
                        ..
                    }) = self.op.change()
                    {
                        (n == name).then_some(constraint.as_ref())
                    } else if let Change::Table(TableChange::CreateTable { table, .. }) =
                        self.op.change()
                    {
                        table.foreign_keys.get(name)
                    } else {
                        self.final_of(table)
                            .and_then(|(_, t)| t.foreign_keys.get(name))
                    };
                    match fk {
                        None => None,
                        Some(fk) => {
                            if let Change::Table(TableChange::CreateTable { uid, name, .. }) =
                                self.op.change()
                                && fk.references_table == *name
                            {
                                // A same-name replacement's self-reference binds the
                                // created UID, never the previous name's occupant.
                                Some(Recorded(uid.clone()))
                            } else {
                                // A key into a table the project does not declare binds
                                // nothing: that is no fact, not a refusal.
                                self.table(&fk.references_table)?.reference()?
                            }
                        }
                    }
                }
            };
            if let Some(target) = target {
                let binding = ForeignKeyBinding {
                    surface: surface.clone(),
                    incarnation: *incarnation,
                    target,
                };
                if !self.fx.bindings.contains(&binding) {
                    self.fx.bindings.push(binding);
                }
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_lines)]
    fn by_kind(&mut self) -> Result<(), OwnerError> {
        let op = self.op;
        match op.change() {
            Change::Index(IndexChange::BuildPartitionedIndex(r)) => {
                r.validate().map_err(|why| OwnerError::Rebuild {
                    name: r.parent.name.shown().to_string(),
                    why,
                })?;
                let mut parent = op.clone();
                parent.step.change = r.parent_change();
                self.fx = effects(&parent, self.owners, self.before, self.after)?;
                for relation in std::iter::once(&r.parent).chain(r.clones.iter().map(|c| &c.leaf)) {
                    let key = ObjectKey::Table(super::checked_relation(
                        self.owners,
                        relation,
                        Spelling::Final,
                    )?);
                    self.requires(Requirement::Is(key.clone(), Incarnation::Final));
                    self.requires(Requirement::Reads(key));
                }
            }
            Change::Partition(PartitionChange::RebuildPartitionedTable(r)) => {
                return Err(OwnerError::Rebuild {
                    name: r.table.shown().to_string(),
                    why: "logical root must be expanded before ordering",
                });
            }
            Change::Partition(PartitionChange::CopyTableRows(c)) => {
                for relation in std::iter::once(&c.source).chain(&c.source_partitions) {
                    let key = ObjectKey::Table(super::checked_relation(
                        self.owners,
                        relation,
                        Spelling::Base,
                    )?);
                    self.requires(Requirement::Is(key.clone(), Incarnation::Base));
                    self.requires(Requirement::Reads(key));
                }
                for relation in std::iter::once(&c.target).chain(&c.target_partitions) {
                    let key = ObjectKey::Table(super::checked_relation(
                        self.owners,
                        relation,
                        Spelling::Final,
                    )?);
                    self.requires(Requirement::Is(key.clone(), Incarnation::Final));
                    self.rewrites(Resource::Column(key));
                }
                for projection in &c.columns {
                    if let Some(source) = &projection.source {
                        // The columns a copy moves must be held: no other
                        // answer is a plan to order (DEC-2993.2).
                        let key = ObjectKey::Column(
                            self.column_at(&source.column, Spelling::Base)?.subject()?,
                        );
                        self.requires(Requirement::Is(key.clone(), Incarnation::Base));
                        self.requires(Requirement::Reads(key));
                    }
                    let key = ObjectKey::Column(
                        self.column_at(&projection.target, Spelling::Final)?
                            .subject()?,
                    );
                    self.requires(Requirement::Is(key.clone(), Incarnation::Final));
                    self.rewrites(Resource::Column(key));
                }
            }
            Change::Partition(PartitionChange::AnalyzeTableTree(a)) => {
                for relation in std::iter::once(&a.parent).chain(&a.partitions) {
                    let key = ObjectKey::Table(super::checked_relation(
                        self.owners,
                        relation,
                        Spelling::Final,
                    )?);
                    self.requires(Requirement::Is(key.clone(), Incarnation::Final));
                    self.requires(Requirement::Reads(key));
                }
            }
            Change::Type(TypeChange::CreateType { .. }) => {}
            Change::Type(TypeChange::DropType { uid, name, .. }) => {
                self.exists(ObjectKey::Type(Recorded(uid.clone())));
                self.type_releases(name);
            }
            // A configuration maps dictionaries, so each one the plan holds is
            // final before it (DEC-2728.2). One the plan does not declare is the
            // engine's or a package's: a package standing in its schema is waited
            // for, as for any object a package provides (`package_input`).
            Change::Search(SearchChange::CreateSearch { definition, .. }) => {
                self.search_uses(definition);
            }
            // Altered in place, it stands before and after, so no incarnation moves, and
            // what it now maps is final before it, as for a create (DEC-2728.3).
            Change::Search(SearchChange::AlterSearchMapping { uid, after, .. })
            | Change::Search(SearchChange::AlterSearchDictionary { uid, after, .. }) => {
                self.exists(ObjectKey::Search(Recorded(uid.clone())));
                self.search_uses(after);
            }
            // A rename rewrites the object at its final name, so a configuration's mapping
            // of a renamed dictionary waits for it, as a type's users wait for its rename
            // (DEC-2728.5).
            Change::Search(SearchChange::RenameSearch { uid, .. }) => {
                let key = ObjectKey::Search(Recorded(uid.clone()));
                self.exists(key.clone());
                self.rewrites(Resource::Object(key, Incarnation::Final));
            }
            // The reverse: a dictionary leaves only once every configuration of
            // the baseline that maps it is gone, as the engine's RESTRICT demands. One the
            // plan keeps and alters stopped mapping it in class 7, before this drop; the
            // differ refuses a kept one that still does.
            Change::Search(SearchChange::DropSearch { uid, name, .. }) => {
                self.exists(ObjectKey::Search(Recorded(uid.clone())));
                for (other, definition) in &self.before.schema.search {
                    if let Some(user) = self.before.ids.search_uid(other)
                        && definition.dictionaries().contains(name)
                        && !self
                            .after
                            .ids
                            .search
                            .get(user)
                            .and_then(|kept| self.after.schema.search.get(kept))
                            .is_some_and(|now| !now.dictionaries().contains(name))
                    {
                        self.requires(Requirement::Absent(ObjectKey::Search(Recorded(
                            user.clone(),
                        ))));
                    }
                }
            }
            // One column of the rebuild: a retype in everything but its type
            // reference (DEC-1635.7). Its writes to the type's resource keep
            // it after the replacement's creation and before the swap.
            Change::TypeValue(TypeValueChange::EnumRebuild {
                uid,
                step:
                    crate::EnumRebuildStep::Retype {
                        column_uid, column, ..
                    },
                ..
            }) => {
                let owner = self.table(&column.table)?.subject()?;
                self.exists(ObjectKey::Table(owner.clone()));
                let key = ColumnKey::Recorded(Recorded(column_uid.clone()));
                self.rewrites(Resource::Object(
                    ObjectKey::Column(key.clone()),
                    Incarnation::Final,
                ));
                self.writes_values(ObjectKey::Column(key.clone()), &owner);
                if self.base_default(&owner, &key).is_some() {
                    self.requires(Requirement::Absent(ObjectKey::Default(key)));
                }
                self.requires_foreign_keys_over_column_gone(&owner, column_uid)?;
                let ty = ObjectKey::Type(Recorded(uid.clone()));
                self.exists(ty.clone());
                self.rewrites(Resource::Object(ty, Incarnation::Final));
            }
            Change::TypeValue(TypeValueChange::AddEnumValue { uid, .. })
            | Change::TypeValue(TypeValueChange::RenameEnumValue { uid, .. })
            | Change::TypeValue(TypeValueChange::EnumRebuild { uid, .. })
            | Change::Type(TypeChange::RenameType { uid, .. }) => {
                let key = ObjectKey::Type(Recorded(uid.clone()));
                self.exists(key.clone());
                self.rewrites(Resource::Object(key, Incarnation::Final));
            }
            // Both halves alter a domain that stands and write no instance of
            // it: a column typed by the domain needs the domain, not a
            // finished one, so the halves are ordered by their class, a
            // loosening before the plan's rows and a tightening after them
            // (DEC-1635.8).
            Change::TypeValue(TypeValueChange::AlterDomain { uid, .. }) => {
                self.exists(ObjectKey::Type(Recorded(uid.clone())));
            }

            Change::Table(TableChange::CreateTable {
                uid,
                name,
                table,
                beside_default,
                ..
            }) => {
                let owner = Recorded(uid.clone());
                if let Some(of) = &table.partition_of
                    && let Some(parent) = self.table(&of.parent)?.reference()?
                {
                    // The parent's columns and defaults are not required: a
                    // partition created first is reached by the parent's own
                    // `ADD COLUMN` and `SET DEFAULT`, which recurse, and one
                    // created after copies them; both orders are valid
                    // (DEC-1954.9).
                    self.exists(ObjectKey::Table(parent));
                }
                for fk in table.foreign_keys.values() {
                    if fk.references_table != *name
                        && let Some(referenced) = self.table(&fk.references_table)?.reference()?
                    {
                        self.exists(ObjectKey::Table(referenced));
                    }
                }
                if let Some(default) = beside_default {
                    // The DEFAULT partition's rows of the new range move
                    // into the new table. The new table is created whatever
                    // the default partition is, so that stays stated when the
                    // project does not declare the partition.
                    if let Some(default) = self.table(default)?.reference()? {
                        self.exists(ObjectKey::Table(default.clone()));
                        self.rewrites(Resource::Column(ObjectKey::Table(default)));
                    }
                    self.creates(Resource::Column(ObjectKey::Table(owner)));
                }
            }
            Change::Table(TableChange::DropTable {
                uid, detach_from, ..
            }) => {
                let owner = Recorded(uid.clone());
                self.removes(Resource::Column(ObjectKey::Table(owner.clone())));
                if let Some(parent) = detach_from
                    && let Some(parent) = self.table(parent)?.reference()?
                {
                    self.exists(ObjectKey::Table(parent));
                }
                self.takes_its_contents(&owner)?;
                self.requires_inbound_keys_gone(&owner)?;
            }
            Change::Partition(PartitionChange::DetachPartition {
                uid, parent, shape, ..
            })
            | Change::Partition(PartitionChange::AttachPartition {
                uid, parent, shape, ..
            }) => {
                let owner = Recorded(uid.clone());
                self.exists(ObjectKey::Table(owner.clone()));
                if let Some(parent) = self.table(parent)?.reference()? {
                    self.exists(ObjectKey::Table(parent));
                }
                // The partition's own entries on its parent's columns are the
                // parent's once attached: the writes an attach makes there
                // are what its own alterations are ordered against
                // (DEC-1545.1, DEC-1954.5).
                if let Change::Partition(PartitionChange::AttachPartition { .. }) = op.change() {
                    self.attach_rewrites(&owner, shape)?;
                } else {
                    // Detached, the table holds columns of its own, which
                    // carry the identities the declaration records for them.
                    self.holds_its_own_columns(&owner, shape)?;
                    self.leaves_parents_columns(&owner);
                }
            }
            // The table is written again: it and every column it holds. What
            // the rewrite changes is stated by the parts that follow, so the
            // columns are read as the baseline holds them: asking for them as
            // the plan leaves them would put every part that changes one
            // before the rebuild that performs it (#2950).
            Change::Table(TableChange::RebuildTable {
                uid, name, before, ..
            }) => {
                let owner = Recorded(uid.clone());
                self.exists(ObjectKey::Table(owner.clone()));
                self.rewrites(Resource::Column(ObjectKey::Table(owner)));
                for column in before.columns.keys() {
                    if let Some(key) = self.column(&name.column(column.raw()))?.reference()? {
                        let key = ObjectKey::Column(key);
                        self.requires(Requirement::Is(key.clone(), Incarnation::Base));
                        self.rewrites(Resource::Column(key));
                    }
                }
            }
            // Each column is retyped, and answers what its own retype would,
            // so that an edge a retype draws is drawn to the edit (#3485).
            Change::Table(TableChange::EditStoredTypes { uid, columns, .. }) => {
                let owner = Recorded(uid.clone());
                self.exists(ObjectKey::Table(owner.clone()));
                for retype in columns {
                    self.retypes(&owner, &retype.uid)?;
                }
            }
            Change::Table(TableChange::RenameTable { uid, .. }) => {
                let owner = Recorded(uid.clone());
                self.exists(ObjectKey::Table(owner.clone()));
                self.rewrites(Resource::Object(
                    ObjectKey::Table(owner),
                    Incarnation::Final,
                ));
            }
            Change::Column(ColumnChange::AddColumn {
                uid, table, name, ..
            }) => {
                let owner = self.table(table)?.subject()?;
                self.exists(ObjectKey::Table(owner.clone()));
                let column = ColumnKey::Recorded(Recorded(uid.clone()));
                self.creates(Resource::Column(ObjectKey::Column(column.clone())));
                self.appends_a_column(owner);
                let _ = name;
            }
            Change::Column(ColumnChange::DropColumn { uid, column }) => {
                let owner = self.table(&column.table)?.subject()?;
                self.exists(ObjectKey::Table(owner.clone()));
                let key = ColumnKey::Recorded(Recorded(uid.clone()));
                self.removes(Resource::Column(ObjectKey::Column(key.clone())));
                // What the column owns goes with it: its default, and its
                // NOT NULL.
                if let Some((_, was)) = self.base_of(&owner)
                    && let Some(base) = was.columns.get(&column.name)
                {
                    if has_expression(&base.value_source) {
                        self.removes(Resource::Object(
                            ObjectKey::Default(key.clone()),
                            Incarnation::Base,
                        ));
                    }
                    if !base.nullable {
                        self.removes(Resource::Object(Self::not_null(key), Incarnation::Base));
                    }
                }
                self.requires_dependents_of_column_gone(&owner, column.name.raw())?;
            }
            Change::Column(ColumnChange::RenameColumn { uid, table, .. }) => {
                let owner = self.table(table)?.subject()?;
                self.exists(ObjectKey::Table(owner));
                let key = ObjectKey::Column(ColumnKey::Recorded(Recorded(uid.clone())));
                self.exists(key.clone());
                self.rewrites(Resource::Object(key, Incarnation::Final));
            }
            Change::Column(ColumnChange::AlterColumnType {
                uid,
                column,
                from_nullable,
                to_nullable,
                ..
            }) => {
                let owner = self.table(&column.table)?.subject()?;
                self.exists(ObjectKey::Table(owner.clone()));
                let key = ColumnKey::Recorded(Recorded(uid.clone()));
                self.nullability_moves(&key, *from_nullable, *to_nullable);
                self.retypes(&owner, uid)?;
            }
            Change::Column(ColumnChange::AlterColumnNullability {
                uid,
                column,
                to_nullable,
                ..
            }) => {
                let owner = self.table(&column.table)?.subject()?;
                self.exists(ObjectKey::Table(owner));
                let key = ColumnKey::Recorded(Recorded(uid.clone()));
                self.exists(ObjectKey::Column(key.clone()));
                self.nullability_moves(&key, !*to_nullable, *to_nullable);
            }
            Change::Column(ColumnChange::AlterColumnDefault {
                uid, column, to, ..
            }) => {
                let owner = self.table(&column.table)?.subject()?;
                self.exists(ObjectKey::Table(owner));
                let column = ObjectKey::Column(ColumnKey::Recorded(Recorded(uid.clone())));
                if to.is_some() {
                    // A new default is written for the type the column ends
                    // with.
                    self.exists(column);
                } else {
                    // Taking one off reads the column as it stands: before
                    // the retype it would block, and before it leaves.
                    self.requires(Requirement::Is(column, Incarnation::Base));
                }
            }
            Change::Column(ColumnChange::AlterColumnExpression { uid, column, .. }) => {
                let owner = self.table(&column.table)?.subject()?;
                self.exists(ObjectKey::Table(owner.clone()));
                let key = ColumnKey::Recorded(Recorded(uid.clone()));
                self.exists(ObjectKey::Column(key.clone()));
                self.writes_values(ObjectKey::Column(key.clone()), &owner);
                // A recomputed value may be NULL where the column stood NOT
                // NULL: a relaxation goes first, a tightening after
                // (DEC-1168.1). `Absent` of the NOT NULL says both: it
                // follows the step that ends it and precedes the one that
                // produces it.
                if self.relaxes(&owner, &key) || self.tightens(&owner, &key) {
                    self.requires(Requirement::Absent(Self::not_null(key)));
                }
            }
            Change::Column(ColumnChange::AlterColumnNumbering {
                uid,
                column,
                from,
                to,
                ..
            }) => {
                let owner = self.table(&column.table)?.subject()?;
                self.exists(ObjectKey::Table(owner.clone()));
                let key = ColumnKey::Recorded(Recorded(uid.clone()));
                // A source put on, or kept through a retype, follows the
                // column's last rewrite: a sequence is created `AS` the
                // final type. One given up, or an identity turned into a
                // sequence, goes before the retype (DEC-1889.1, rank -3
                // before -1), so it does not wait for the column's rewrites.
                let early = matches!(
                    (from, to),
                    (
                        ValueSource::Identity(_) | ValueSource::Sequence(_),
                        ValueSource::None | ValueSource::Default(_)
                    ) | (ValueSource::Identity(_), ValueSource::Sequence(_))
                        // A kept identity retuned: whether it follows a retype
                        // of its column or goes before it depends on whether
                        // the retype narrows, which is the engine's to say
                        // (DEC-1921.1); `Dialect::engine_effects` adds the
                        // dependency where the retype does not.
                        | (ValueSource::Identity(_), ValueSource::Identity(_))
                );
                if !early {
                    self.exists(ObjectKey::Column(key.clone()));
                }
                // The engine refuses an identity on a nullable column, so a
                // tightening goes first; and it refuses to relax an identity
                // column, so a numbering given up goes before the relaxation
                // (DEC-1889.1). The retype and the rows are not modelled: a
                // read of the column's values would order every row write
                // before the numbering.
                if matches!(to, ValueSource::Identity(_)) && self.tightens(&owner, &key) {
                    self.exists(Self::not_null(key.clone()));
                }
                if matches!(from, ValueSource::Identity(_)) && self.relaxes(&owner, &key) {
                    self.exists(Self::not_null(key.clone()));
                }
                // And a plain default is dropped before a source goes on:
                // measured on 16 and 18, an identity on a column with a
                // default is refused.
                // The differ removes that default in a change of its own and
                // gives this one `from: None`, so the baseline says whether
                // there was one (#1998).
                let had_default = matches!(from, ValueSource::Default(_))
                    || self.base_default(&owner, &key).is_some();
                if had_default && !matches!(to, ValueSource::Default(_)) {
                    self.requires(Requirement::Absent(ObjectKey::Default(key)));
                }
            }
            Change::Column(ColumnChange::AddComputedColumn { table, .. })
            | Change::Column(ColumnChange::DropComputedColumn { table, .. }) => {
                let owner = self.table(table)?.subject()?;
                self.exists(ObjectKey::Table(owner.clone()));
                if let Change::Column(ColumnChange::DropComputedColumn { name, .. }) = op.change() {
                    self.requires_computed_dependents_gone(&owner, name.raw());
                } else {
                    // A computed column takes its place among the columns as
                    // an ordinary one does.
                    self.appends_a_column(owner);
                }
            }
            Change::Column(ColumnChange::SetColumnDeprecated { uid, column, .. }) => {
                let owner = self.table(&column.table)?.subject()?;
                self.exists(ObjectKey::Table(owner));
                let key = ObjectKey::Column(ColumnKey::Recorded(Recorded(uid.clone())));
                // Metadata only: nothing reads a column's deprecation, so it
                // is not a rewrite of the column, which would order the
                // column's other alterations against it.
                self.exists(key);
            }
            // A comment goes on the object as the plan leaves it: after its create, its
            // rebuild and its last rename (measured on 16 and 18: a drop and a create
            // lose it, a rename keeps it; DEC-2729.1). `Is`, not `Exists`: a table the plan
            // drops and creates again has two instances, and the comment is for the last.
            // Metadata only, so nothing is rewritten.
            Change::TableProperty(TablePropertyChange::SetComment { target, .. }) => {
                let key = match target {
                    crate::CommentTarget::Table { uid, .. } => {
                        ObjectKey::Table(Recorded(uid.clone()))
                    }
                    crate::CommentTarget::Column { uid, .. } => {
                        ObjectKey::Column(ColumnKey::Recorded(Recorded(uid.clone())))
                    }
                    crate::CommentTarget::Index { uid, .. }
                    | crate::CommentTarget::Constraint { uid, .. } => Self::part(
                        &Recorded(uid.clone()),
                        super::comment_part(target)
                            .expect("an index or a constraint is a table part"),
                    ),
                    crate::CommentTarget::Type { uid, .. }
                    | crate::CommentTarget::DomainConstraint { uid, .. } => {
                        ObjectKey::Type(Recorded(uid.clone()))
                    }
                };
                self.requires(Requirement::Is(key, Incarnation::Final));
            }
            Change::TableProperty(TablePropertyChange::SetReplicaIdentity { uid, to, .. }) => {
                let owner = Recorded(uid.clone());
                self.exists(ObjectKey::Table(owner.clone()));
                // The identity binds an index, and an index the plan rebuilds
                // is not the identity until it is set again (DEC-1444.1).
                let target = match to {
                    Some(ReplicaIdentity::PrimaryKey) => Some(PartKey::PrimaryKey),
                    Some(ReplicaIdentity::Unique(n)) => Some(PartKey::Unique(n.clone())),
                    Some(ReplicaIdentity::Index(n)) => Some(PartKey::Index(n.clone())),
                    Some(ReplicaIdentity::Full | ReplicaIdentity::Nothing) | None => None,
                };
                if let Some(part) = &target {
                    self.requires(Requirement::Is(
                        Self::part(&owner, part.clone()),
                        Incarnation::Final,
                    ));
                    // An index is usable as the identity only over NOT NULL
                    // columns, so a tightening that makes it so goes first
                    // (#1998).
                    self.identity_columns_not_null(&owner, part)?;
                }
                // And the old identity's index stays until the identity
                // moves: the drop reads it as it is now.
                let old = self
                    .base_of(&owner)
                    .and_then(|(_, t)| match &t.replica_identity {
                        Some(ReplicaIdentity::PrimaryKey) => Some(PartKey::PrimaryKey),
                        Some(ReplicaIdentity::Unique(n)) => Some(PartKey::Unique(n.clone())),
                        Some(ReplicaIdentity::Index(n)) => Some(PartKey::Index(n.clone())),
                        Some(ReplicaIdentity::Full | ReplicaIdentity::Nothing) | None => None,
                    });
                // Read, not rewritten: the old index's own alterations are
                // not ordered by where the identity moves. It is read only
                // when the target already stands, so the switch goes first
                // and the old index can then be dropped (ORDERING.md, at
                // (0, 1)); a target the plan adds is switched to after the
                // additions, the old index long since dropped. When the
                // identity stays on the one index the plan rebuilds, the
                // switch is the later `Is(Final)` above, and the old
                // incarnation is not one to read.
                // "Stands" is the differ's own test: the target is usable in
                // the baseline as it is (a key over nullable columns is not,
                // and the identity then goes through FULL and is set last),
                // and the plan leaves it as it is.
                let stands = match (self.base_of(&owner), self.final_of(&owner), &target) {
                    (Some((_, was)), Some((_, will)), Some(part)) => {
                        let mut probe = was.clone();
                        probe.replica_identity.clone_from(to);
                        let same = match part {
                            PartKey::PrimaryKey => was.primary_key == will.primary_key,
                            PartKey::Unique(n) => was.unique.get(n) == will.unique.get(n),
                            PartKey::Index(n) => was.indexes.get(n) == will.indexes.get(n),
                            PartKey::ForeignKey(_)
                            | PartKey::Check(_)
                            | PartKey::Exclusion(_)
                            | PartKey::Computed(_)
                            | PartKey::Policy(_)
                            | PartKey::RowSecurity => false,
                        };
                        same && probe.replica_identity_problems().is_empty()
                    }
                    _ => false,
                };
                if let Some(part) = old
                    && stands
                    && target.as_ref() != Some(&part)
                {
                    self.requires(Requirement::Is(Self::part(&owner, part), Incarnation::Base));
                }
            }
            Change::TableProperty(TablePropertyChange::SetStorageParameters { uid, .. })
            | Change::TableProperty(TablePropertyChange::SetTablePersistence { uid, .. }) => {
                self.exists(ObjectKey::Table(Recorded(uid.clone())));
            }
            Change::Partition(PartitionChange::SetPartitionDefault {
                uid,
                parent,
                column,
                to,
                fallback,
                ..
            }) => {
                self.exists(ObjectKey::Table(Recorded(uid.clone())));
                self.exists(ObjectKey::Column(ColumnKey::Partition {
                    table: Recorded(uid.clone()),
                    column: column.clone(),
                }));
                // The parent's `SET DEFAULT` and `DROP DEFAULT` reach every
                // partition and overwrite its own, so what sets the
                // partition's default follows whatever the plan does to the
                // parent's (DEC-1687.1, DEC-1954.5). Its release has nothing
                // to keep.
                //
                // Only an own default (`to`) can be overwritten into a
                // different value. A step with `to: None` writes only the
                // `fallback`, the parent's final text, so the parent's
                // recursion writes the same value in either order
                // (DEC-1954.9).
                if to.is_some() {
                    self.after_parent(parent, column.raw(), ParentAttribute::Default)?;
                }
                // A partition declares no column: its entry is spelled by its
                // parent's column, so the parent's rename moves the name this
                // step uses. A release (nothing own, nothing to fall back
                // to) takes the old default off under the name it was set
                // under, and runs before the rename (DEC-1699.1); anything
                // that sets one is spelled by the name the column ends with.
                // The release reads the base incarnation, not `Exists`, so
                // that the parent's retype does not order it (DEC-1168.1).
                if let Some(key) = self.column(&parent.column(column))?.reference()? {
                    let key = ObjectKey::Column(key);
                    if to.is_none() && fallback.is_none() {
                        self.requires(Requirement::Is(key, Incarnation::Base));
                    } else {
                        self.exists(key);
                    }
                }
            }
            Change::Partition(PartitionChange::SetPartitionNotNull {
                uid,
                column,
                not_null,
                ..
            }) => {
                let owner = Recorded(uid.clone());
                self.exists(ObjectKey::Table(owner.clone()));
                let key = ColumnKey::Partition {
                    table: owner.clone(),
                    column: column.clone(),
                };
                self.exists(ObjectKey::Column(key.clone()));
                if let Some((_, own)) = self.final_of(&owner)
                    && let Some(of) = &own.partition_of
                {
                    let parent = of.parent.clone();
                    self.after_parent(&parent, column.raw(), ParentAttribute::NotNull)?;
                }
                if *not_null {
                    // The partition's own rows, with whatever a create beside
                    // a DEFAULT moved into it, must hold no NULL.
                    self.requires(Requirement::Reads(ObjectKey::Table(owner)));
                }
            }
            Change::Index(IndexChange::SetIndexStorageParameters { table, target, .. }) => {
                let owner = self.table(table)?.subject()?;
                self.exists(ObjectKey::Table(owner.clone()));
                self.exists(Self::part(&owner, PartKey::from(target)));
            }
            Change::Constraint(ConstraintChange::SetPrimaryKey {
                table, from, to, ..
            }) => {
                let owner = self.table(table)?.subject()?;
                self.exists(ObjectKey::Table(owner.clone()));
                if from.is_some()
                    && let Some(old) = from
                {
                    self.requires_key_unreferenced(&owner, &old.columns)?;
                    self.releases_constraint(&owner, PartKey::PrimaryKey);
                }
                if let Some(new) = to {
                    self.requires_valid_data(&owner);
                    for c in &new.columns {
                        self.requires_column(table, c.raw(), true)?;
                    }
                }
            }
            Change::Constraint(ConstraintChange::AddUnique {
                table, constraint, ..
            }) => {
                let owner = self.table(table)?.subject()?;
                self.exists(ObjectKey::Table(owner.clone()));
                self.requires_valid_data(&owner);
                for c in &constraint.columns {
                    self.requires_column(table, c.raw(), false)?;
                }
            }
            Change::Constraint(ConstraintChange::DropUnique { table, name }) => {
                let owner = self.table(table)?.subject()?;
                self.exists(ObjectKey::Table(owner.clone()));
                self.releases_constraint(&owner, PartKey::Unique(name.clone()));
            }
            Change::Constraint(ConstraintChange::AddForeignKey {
                table, constraint, ..
            }) => {
                let owner = self.table(table)?.subject()?;
                self.exists(ObjectKey::Table(owner.clone()));
                self.requires_valid_data(&owner);
                for c in &constraint.columns {
                    self.requires_column(table, c.raw(), false)?;
                }
                // A table the project does not declare is no one's to order
                // against: the key is still ordered by its own table's facts.
                if let Some(referenced) = self.table(&constraint.references_table)?.reference()? {
                    self.exists(ObjectKey::Table(referenced.clone()));
                    // It validates the child's values against the referenced
                    // rows, so it follows every write of them too (#1998).
                    if referenced != owner {
                        self.requires_valid_data(&referenced);
                    }
                    for c in &constraint.references_columns {
                        self.requires_column(&constraint.references_table, c.raw(), false)?;
                    }
                    // The key it references, as the plan leaves it.
                    if let Some((_, target)) = self.final_of(&referenced)
                        && let Some(part) = key_of(target, &constraint.references_columns)
                    {
                        self.requires(Requirement::Is(
                            Self::part(&referenced, part),
                            Incarnation::Final,
                        ));
                    }
                }
            }
            Change::Constraint(ConstraintChange::DropForeignKey { table, name }) => {
                let owner = self.table(table)?.subject()?;
                self.exists(ObjectKey::Table(owner.clone()));
                self.releases_constraint(&owner, PartKey::ForeignKey(name.clone()));
                // The key it references stands until the foreign key is
                // gone.
                if let Some((_, own)) = self.base_of(&owner)
                    && let Some(fk) = own.foreign_keys.get(name)
                    && let Some(referenced) = self.base_table(&fk.references_table)?
                    && let Some((_, target)) = self.base_of(&referenced)
                    && let Some(part) = key_of(target, &fk.references_columns)
                {
                    self.requires(Requirement::Is(
                        Self::part(&referenced, part),
                        Incarnation::Base,
                    ));
                }
            }
            Change::Policy(PolicyChange::CreatePolicy { table, .. })
            | Change::Policy(PolicyChange::DropPolicy { table, .. }) => {
                let owner = self.table(table)?.subject()?;
                self.exists(ObjectKey::Table(owner));
            }
            Change::Policy(PolicyChange::SetRowSecurity { uid, .. }) => {
                let owner = Recorded(uid.clone());
                self.exists(ObjectKey::Table(owner.clone()));
                if let Some((_, table)) = self.final_of(&owner) {
                    let policies: Vec<_> = table.row_policies.keys().cloned().collect();
                    for name in policies {
                        self.requires(Requirement::Is(
                            Self::part(&owner, PartKey::Policy(name)),
                            Incarnation::Final,
                        ));
                    }
                }
                self.rewrites(Resource::Object(
                    Self::part(&owner, PartKey::RowSecurity),
                    Incarnation::Final,
                ));
            }
            Change::Constraint(ConstraintChange::SetExclusion {
                table,
                name,
                from,
                to,
                ..
            }) => {
                let owner = self.table(table)?.subject()?;
                self.exists(ObjectKey::Table(owner.clone()));
                if from.is_some() {
                    self.releases_constraint(&owner, PartKey::Exclusion(name.clone()));
                }
                // Adding one checks every row the table holds when it runs.
                if let Some(constraint) = to {
                    self.requires_valid_data(&owner);
                    for key in constraint.keys.iter().map(|k| &k.key.key) {
                        if let IndexKey::Column(c) = key {
                            self.requires_column(table, c.raw(), false)?;
                        }
                    }
                    for c in &constraint.include {
                        self.requires_column(table, c.raw(), false)?;
                    }
                }
            }
            Change::Constraint(ConstraintChange::AddCheck { table, .. }) => {
                let owner = self.table(table)?.subject()?;
                self.exists(ObjectKey::Table(owner.clone()));
                self.requires_valid_data(&owner);
            }
            Change::Constraint(ConstraintChange::DropCheck { table, name }) => {
                let owner = self.table(table)?.subject()?;
                self.exists(ObjectKey::Table(owner.clone()));
                self.releases_constraint(&owner, PartKey::Check(name.clone()));
            }
            Change::Index(IndexChange::DropIndex { table, name }) => {
                let owner = self.table(table)?.subject()?;
                self.exists(ObjectKey::Table(owner.clone()));
                self.releases_constraint(&owner, PartKey::Index(name.clone()));
            }
            Change::Index(IndexChange::AddIndex { table, index, .. }) => {
                let owner = self.table(table)?.subject()?;
                self.exists(ObjectKey::Table(owner.clone()));
                if index.unique {
                    self.requires_valid_data(&owner);
                }
                for key in index.columns.iter().map(|c| &c.key) {
                    if let IndexKey::Column(c) = key {
                        self.requires_column(table, c.raw(), false)?;
                    }
                }
                for c in &index.include {
                    self.requires_column(table, c.raw(), false)?;
                }
                // A partitioned parent's index, built after a partition's
                // own of its shape, would take that one as its clone: the
                // parent's goes first (DEC-1688.1). Which of the partition's
                // indexes it could take is a question of shape, so every
                // index the parent ends with is waited for; one that stands
                // throughout, or a parent that is not rebuilt, draws no edge.
                //
                // The parent is named by the desired state (`own` is the
                // table as the plan leaves it), so it is asked at that
                // boundary and not at the step's own moment, where the plan
                // may not hold the name yet (DEC-2993.1).
                if let Some((_, own)) = self.final_of(&owner)
                    && let Some(of) = &own.partition_of
                    && let Some(parent) = self.table_at(&of.parent, Spelling::Final)?.reference()?
                    && let Some((_, parent_table)) = self.final_of(&parent)
                {
                    for name in parent_table.indexes.keys() {
                        self.requires(Requirement::Is(
                            Self::part(&parent, PartKey::Index(name.clone())),
                            Incarnation::Final,
                        ));
                    }
                }
            }
            Change::Row(RowChange::InsertRow {
                table,
                key_column,
                key,
                row,
                defaults,
                types,
                ..
            }) => {
                let owner = self.table(table)?.subject()?;
                self.row_basics(&owner, table, key);
                let mut written = vec![key_column.raw()];
                written.extend(row.columns().map(|(c, _)| c.raw()));
                written.extend(defaults.keys().map(ColumnName::raw));
                self.row_writes(table, &owner, &written)?;
                // The statement's postcondition holds every column in
                // `types` to what the insert left in it, NULL for a column
                // the row and the defaults leave out, so it names those
                // columns too: one the plan adds goes first (#2079).
                for c in types.keys().map(ColumnName::raw) {
                    if !written.contains(&c)
                        && let Some(column) = self.column(&table.column(c))?.reference()?
                    {
                        self.exists(ObjectKey::Column(column));
                    }
                }
                for (c, expression) in defaults {
                    let _ = expression;
                    if let Some(column) = self.column(&table.column(c.raw()))?.reference()? {
                        self.requires(Requirement::Is(
                            ObjectKey::Default(column),
                            Incarnation::Final,
                        ));
                    }
                }
                self.row_meets_constraints(&owner, table, &written)?;
                self.row_leaves_no_required_column(&owner, table, &written)?;
                self.row_parents(&owner, true, false)?;
                self.row_cycle(&owner)?;
                for (c, v) in row.columns() {
                    if v.is_null() {
                        self.row_needs_nullable(&owner, table, c.raw())?;
                    }
                }
                self.creates(Resource::Object(
                    ObjectKey::Rows {
                        table: owner.clone(),
                        side: RowSide::Written,
                    },
                    Incarnation::Final,
                ));
                self.creates(Resource::Object(
                    ObjectKey::Row {
                        table: owner,
                        key: key.clone(),
                    },
                    Incarnation::Final,
                ));
            }
            Change::Row(RowChange::UpdateRow {
                table,
                key_column,
                key,
                columns,
                unchanged,
                ..
            }) => {
                let owner = self.table(table)?.subject()?;
                self.row_basics(&owner, table, key);
                let written: Vec<&str> = columns.keys().map(ColumnName::raw).collect();
                self.row_writes(table, &owner, &written)?;
                // The statement holds the row to the cells it leaves alone
                // and finds it by its key, before and after it runs, so it
                // names those columns too: a rename of one goes first
                // (DECISIONS 136).
                for c in unchanged
                    .keys()
                    .map(ColumnName::raw)
                    .chain([key_column.raw()])
                {
                    if !written.contains(&c)
                        && let Some(column) = self.column(&table.column(c))?.reference()?
                    {
                        self.exists(ObjectKey::Column(column));
                    }
                }
                self.row_meets_constraints(&owner, table, &written)?;
                for (c, (_, to)) in columns {
                    match to {
                        crate::Cell::Value(v) => {
                            if v.is_null() {
                                self.row_needs_nullable(&owner, table, c.raw())?;
                            }
                        }
                        // `SET c = DEFAULT` writes the default the plan
                        // leaves, as an insert that omits the column does
                        // (#1998).
                        crate::Cell::Default(_) => {
                            if let Some(column) =
                                self.column(&table.column(c.raw()))?.reference()?
                            {
                                self.requires(Requirement::Is(
                                    ObjectKey::Default(column),
                                    Incarnation::Final,
                                ));
                            }
                        }
                    }
                }
                self.row_parents(&owner, true, true)?;
                self.row_cycle(&owner)?;
                self.creates(Resource::Object(
                    ObjectKey::Rows {
                        table: owner.clone(),
                        side: RowSide::Written,
                    },
                    Incarnation::Final,
                ));
                // The row must stand; its values change, its identity does
                // not, so a lookup of it by another row waits for nothing
                // here.
                self.exists(ObjectKey::Row {
                    table: owner,
                    key: key.clone(),
                });
            }
            Change::Row(RowChange::DeleteRow {
                table,
                key_column,
                key,
                row,
                ..
            }) => {
                let owner = self.table(table)?.subject()?;
                self.row_basics(&owner, table, key);
                let written: Vec<&str> = row.keys().map(ColumnName::raw).collect();
                self.row_writes(table, &owner, &written)?;
                // The statement finds the row by its key, which a payload
                // leaves out, so a rename of that column goes first.
                if !written.contains(&key_column.raw())
                    && let Some(column) = self.column(&table.column(key_column))?.reference()?
                {
                    self.exists(ObjectKey::Column(column));
                }
                self.row_parents(&owner, false, true)?;
                self.row_cycle(&owner)?;
                self.row_inbound_keys_gone(&owner)?;
                self.removes(Resource::Object(
                    ObjectKey::Rows {
                        table: owner,
                        side: RowSide::Held,
                    },
                    Incarnation::Base,
                ));
            }
            Change::Row(RowChange::SetDataMode { table, .. })
            | Change::Row(RowChange::SetEnsureKeys { table, .. }) => {
                let owner = self.table(table)?.subject()?;
                self.exists(ObjectKey::Table(owner.clone()));
                self.requires(Requirement::Reads(ObjectKey::Table(owner)));
            }
            // A trigger needs its table first. A trigger on a view finds no
            // table of that name and states nothing; the view is text-derived.
            Change::Module(ModuleChange::CreateModule { id, .. }) => {
                if let Some(on) = id.attached_to()
                    && let Some(owner) = self.table(on)?.reference()?
                {
                    self.exists(ObjectKey::Table(owner));
                }
            }
            Change::Module(ModuleChange::DropModule { .. }) => {}
            Change::Module(ModuleChange::AlterModule { id, edit, .. }) => {
                // A rebuilding edit ends one instance and starts another,
                // which `defines` already states.
                if matches!(edit, ModuleEdit::Replace) {
                    let key = ObjectKey::Module(id.clone());
                    self.exists(key.clone());
                    self.rewrites(Resource::Object(key, Incarnation::Final));
                }
            }
            Change::Role(RoleChange::CreateRole { .. })
            | Change::Role(RoleChange::DropRole { .. }) => {}
            // A package waits for the packages of this plan its control file
            // requires, by a factual edge and not by a class number: the
            // payload names them, so a saved plan orders the same way.
            Change::Extension(ExtensionChange::CreateExtension { requires, .. }) => {
                for uid in requires {
                    self.requires(Requirement::Is(
                        ObjectKey::Extension(Recorded(uid.clone())),
                        Incarnation::Final,
                    ));
                }
            }
            // A package is dropped after the packages of this plan that
            // require it, and after the modules of this plan that its removal
            // would delete or be blocked by: factual edges named by the
            // payload, so a saved plan orders the same way (DEC-2447.8).
            // An update waits for the packages of this plan that the target
            // version requires, and for the modules this plan drops that use a
            // member it may retire: both named by the payload (DEC-2447.10).
            Change::Extension(ExtensionChange::UpdateExtension {
                uid,
                requires,
                releases,
                ..
            }) => {
                let key = ObjectKey::Extension(Recorded(uid.clone()));
                self.exists(key.clone());
                self.rewrites(Resource::Object(key, Incarnation::Final));
                for required in requires {
                    self.requires(Requirement::Is(
                        ObjectKey::Extension(Recorded(required.clone())),
                        Incarnation::Final,
                    ));
                }
                for id in releases {
                    self.requires(Requirement::Absent(ObjectKey::Module(id.clone())));
                }
            }
            // A move waits for the modules this plan drops that hold a name a
            // member would take. It rewrites the package like an update, and the
            // two are ordered by the plan's own order, update first (DEC-2447.11).
            Change::Extension(ExtensionChange::SetExtensionSchema { uid, releases, .. }) => {
                let key = ObjectKey::Extension(Recorded(uid.clone()));
                self.exists(key.clone());
                self.rewrites(Resource::Object(key, Incarnation::Final));
                for id in releases {
                    self.requires(Requirement::Absent(ObjectKey::Module(id.clone())));
                }
            }
            Change::Extension(ExtensionChange::DropExtension {
                uid,
                requirers,
                releases,
                index_releases,
                search_releases,
                ..
            }) => {
                self.exists(ObjectKey::Extension(Recorded(uid.clone())));
                for requirer in requirers {
                    self.requires(Requirement::Absent(ObjectKey::Extension(Recorded(
                        requirer.clone(),
                    ))));
                }
                for id in releases {
                    self.requires(Requirement::Absent(ObjectKey::Module(id.clone())));
                }
                // So is a configuration that maps a dictionary the package provides, when
                // the plan drops it. One it keeps and alters away from the package stands:
                // its alteration is class 7 and runs before this drop (DEC-2728.3).
                for name in search_releases {
                    if let Some(uid) = self.before.ids.search_uid(name)
                        && !self.after.ids.search.contains_key(uid)
                    {
                        self.requires(Requirement::Absent(ObjectKey::Search(Recorded(
                            uid.clone(),
                        ))));
                    }
                }
                // An index that blocks the removal is dropped first (DEC-2447.14). The
                // engine names an exclusion constraint by its index, so the name is
                // read as the part the base holds it as. One the plan builds again
                // under its name is never absent at this step, which runs after every
                // addition: the new one is waited for, and with it the old one's drop
                // (DEC-2448.9).
                for (table, name) in index_releases {
                    if let Some(owner) = self.table(table)?.reference()? {
                        let excludes = self
                            .base_of(&owner)
                            .is_some_and(|(_, t)| t.exclude.contains_key(name));
                        let rebuilt = self.final_of(&owner).is_some_and(|(_, t)| {
                            if excludes {
                                t.exclude.contains_key(name)
                            } else {
                                t.indexes.contains_key(name)
                            }
                        });
                        let part = Self::part(
                            &owner,
                            if excludes {
                                PartKey::Exclusion(name.clone())
                            } else {
                                PartKey::Index(name.clone())
                            },
                        );
                        self.requires(if rebuilt {
                            Requirement::Is(part, Incarnation::Final)
                        } else {
                            Requirement::Absent(part)
                        });
                    }
                }
                // A table the plan drops takes whatever of the package stood on it,
                // so the removal waits for every one (DEC-2448.9).
                let dropped: Vec<_> = self
                    .before
                    .ids
                    .tables
                    .keys()
                    .filter(|uid| !self.after.ids.tables.contains_key(*uid))
                    .cloned()
                    .collect();
                for uid in dropped {
                    self.requires(Requirement::Absent(ObjectKey::Table(Recorded(uid))));
                }
            }
            Change::Role(RoleChange::RenameRole { uid, .. }) => {
                let key = ObjectKey::Role(Recorded(uid.clone()));
                self.exists(key.clone());
                self.rewrites(Resource::Object(key, Incarnation::Final));
            }
            // A grant gives a rebuilt object's permissions back, so it follows
            // the rebuild; a revoke leaves while the object stands.
            Change::Permission(GrantChange::Grant { role, target, .. }) => {
                self.permission(role, target, true)?
            }
            Change::Permission(GrantChange::Revoke { role, target, .. }) => {
                self.permission(role, target, false)?
            }
            Change::Permission(GrantChange::PublicExecution { routine, .. }) => {
                self.requires(Requirement::Is(
                    ObjectKey::Module(crate::ModuleId::Routine(routine.clone())),
                    Incarnation::Final,
                ));
                let key = op.key(self.owners)?;
                self.rewrites(Resource::Object(key, Incarnation::Final));
            }
        }
        Ok(())
    }

    fn permission(
        &mut self,
        role: &crate::RoleName,
        target: &GrantTarget,
        gives: bool,
    ) -> Result<(), OwnerError> {
        // A principal no identity file records is the cluster's: no
        // requirement the plan could satisfy.
        if let Some(role) = self.role(role)?.reference()? {
            self.exists(ObjectKey::Role(role));
        }
        if let Some(target) = self.target(target)? {
            if gives {
                self.requires(Requirement::Is(target, Incarnation::Final));
            } else if matches!(&target, ObjectKey::Module(id) if self.before.schema.modules.contains_key(id))
            {
                // A revoke reads the module that stands: it is not ordered
                // after an in-place alteration of its definition, which an
                // `Exists` would do, and it leaves before a rebuild ends it.
                self.requires(Requirement::Is(target, Incarnation::Base));
            } else {
                self.exists(target);
            }
        }
        let key = self.op.key(self.owners)?;
        self.rewrites(Resource::Object(key, Incarnation::Final));
        Ok(())
    }

    /// The object a grant is on, when the plan's names say what it is.
    fn target(&self, target: &GrantTarget) -> Result<Option<ObjectKey>, OwnerError> {
        Ok(match target {
            GrantTarget::Object(name) => {
                if self.after.schema.tables.contains_key(name)
                    || self.before.schema.tables.contains_key(name)
                {
                    self.table(name)?.reference()?.map(ObjectKey::Table)
                } else {
                    Some(ObjectKey::Module(crate::ModuleId::Named(name.clone())))
                }
            }
            GrantTarget::Routine(routine) => {
                Some(ObjectKey::Module(crate::ModuleId::Routine(routine.clone())))
            }
            GrantTarget::Sequence(c) => self.table(&c.table)?.reference()?.map(ObjectKey::Table),
            GrantTarget::Schema(_) => None,
        })
    }

    /// A column the step needs. A `strict` one must also be NOT NULL where it
    /// ends (a primary key's), so the tightening that makes it so goes first;
    /// a column the plan creates has no producer of its NOT NULL here and
    /// adds nothing.
    fn requires_column(
        &mut self,
        table: &TableName,
        column: &str,
        strict: bool,
    ) -> Result<(), OwnerError> {
        let key = match self.column(&table.column(column))? {
            Answer::Held(key) => key,
            // A SQL Server computed column has no column uid, only its part
            // of the table: an index or key over one needs that part (#1998).
            // Which answer it gets as a column depends on its history. One
            // that was never an ordinary column is undeclared; one that
            // replaces an ordinary column of the same name has that column's
            // address history, which is vacant once the ordinary column is
            // dropped. Both are looked for among the table's computed
            // columns, and only then are they read as the answers they are
            // (DEC-2993.1).
            Answer::Undeclared(_) => {
                if let Some(part) = self.computed_part(table, column)? {
                    self.exists(part);
                }
                return Ok(());
            }
            Answer::Vacant(why) => {
                let Some(part) = self.computed_part(table, column)? else {
                    return Err(why);
                };
                self.exists(part);
                return Ok(());
            }
        };
        self.exists(ObjectKey::Column(key.clone()));
        if strict
            && let Some(owner) = self.table(table)?.reference()?
            && let Some((_, will)) = self.final_of(&owner)
            && let Some((_, now)) = self.names_of(&key)
            && will.columns.get(&now).is_some_and(|c| !c.nullable)
        {
            self.exists(Self::not_null(key));
        }
        Ok(())
    }

    /// The part of a table that a computed column is, when the plan's
    /// declarations on either side hold one under this name.
    fn computed_part(
        &self,
        table: &TableName,
        column: &str,
    ) -> Result<Option<ObjectKey>, OwnerError> {
        let Some(owner) = self.table(table)?.reference()? else {
            return Ok(None);
        };
        let computed = [self.final_of(&owner), self.base_of(&owner)]
            .into_iter()
            .flatten()
            .any(|(_, t)| t.computed.contains_key(column));
        Ok(computed.then(|| Self::part(&owner, PartKey::Computed(column.into()))))
    }

    /// The NOT NULL of each column of the identity's target, where the plan
    /// leaves the column NOT NULL: produced by a tightening when the plan
    /// makes it, held by the baseline otherwise.
    fn identity_columns_not_null(
        &mut self,
        owner: &Recorded,
        part: &PartKey,
    ) -> Result<(), OwnerError> {
        let Some((name, will)) = self.final_of(owner) else {
            return Ok(());
        };
        let columns: Vec<ColumnName> = match part {
            PartKey::PrimaryKey => will
                .primary_key
                .as_ref()
                .map(|pk| pk.columns.clone())
                .unwrap_or_default(),
            PartKey::Unique(n) => will
                .unique
                .get(n)
                .map(|u| u.columns.clone())
                .unwrap_or_default(),
            PartKey::Index(n) => will
                .indexes
                .get(n)
                .map(|i| {
                    i.columns
                        .iter()
                        .filter_map(|c| c.key.column().cloned())
                        .collect()
                })
                .unwrap_or_default(),
            PartKey::ForeignKey(_)
            | PartKey::Check(_)
            | PartKey::Exclusion(_)
            | PartKey::Computed(_)
            | PartKey::Policy(_)
            | PartKey::RowSecurity => Vec::new(),
        };
        // A column the plan creates has no producer of its NOT NULL, as in
        // `requires_column`: it is created NOT NULL, before any switch.
        for c in columns {
            if will.columns.get(&c).is_some_and(|c| !c.nullable)
                && let Some(key) = self.final_column(&name.column(c.raw()))?
                && self.names_of(&key).is_some()
            {
                self.exists(Self::not_null(key));
            }
        }
        Ok(())
    }

    /// A constraint over the rows validates them as the plan leaves them.
    fn requires_valid_data(&mut self, owner: &Recorded) {
        self.requires(Requirement::Reads(ObjectKey::Table(owner.clone())));
    }

    fn attach_rewrites(&mut self, owner: &Recorded, shape: &Table) -> Result<(), OwnerError> {
        for name in partition_columns(shape) {
            let key = ColumnKey::Partition {
                table: owner.clone(),
                column: name.clone(),
            };
            self.rewrites(Resource::Object(
                ObjectKey::Default(key.clone()),
                Incarnation::Final,
            ));
            self.rewrites(Resource::Object(ObjectKey::Column(key), Incarnation::Final));
        }
        for part in table_parts(shape) {
            self.rewrites(Resource::Object(
                Self::part(owner, part),
                Incarnation::Final,
            ));
        }
        // The table's own columns become its parent's: they end, after the
        // steps that still address them, and a default of their own is
        // released first.
        if let Some((name, table)) = self.base_of(owner) {
            let name = name.clone();
            for c in table.columns.keys() {
                let Some(key) = self.base_column(&name.column(c.raw()))? else {
                    continue;
                };
                self.exists(ObjectKey::Column(key.clone()));
                self.removes(Resource::Object(ObjectKey::Column(key), Incarnation::Base));
            }
        }
        for c in partition_columns(shape) {
            self.creates(Resource::Object(
                ObjectKey::Column(ColumnKey::Partition {
                    table: owner.clone(),
                    column: c.clone(),
                }),
                Incarnation::Final,
            ));
        }
        Ok(())
    }

    /// A partition's own entry on a parent's column follows what the plan
    /// does to the parent's: its default or NOT NULL as the plan leaves it,
    /// or gone.
    fn after_parent(
        &mut self,
        parent: &TableName,
        column: &str,
        attribute: ParentAttribute,
    ) -> Result<(), OwnerError> {
        let Some(key) = self.column(&parent.column(column))?.reference()? else {
            return Ok(());
        };
        let Some(owner) = self.table(parent)?.reference()? else {
            return Ok(());
        };
        let (Some((_, was)), Some((_, will))) = (self.base_of(&owner), self.final_of(&owner))
        else {
            return Ok(());
        };
        // The column under each side's own name: the parent may rename it, and
        // the step spells the name it ends with.
        let (was_name, will_name) = self
            .names_of(&key)
            .unwrap_or_else(|| (column.into(), column.into()));
        let (Some(was), Some(will)) = (was.columns.get(&was_name), will.columns.get(&will_name))
        else {
            return Ok(());
        };
        match attribute {
            ParentAttribute::Default => {
                let object = ObjectKey::Default(key);
                if has_default(&will.value_source) {
                    self.requires(Requirement::Is(object, Incarnation::Final));
                } else if has_default(&was.value_source) {
                    self.requires(Requirement::Absent(object));
                }
            }
            ParentAttribute::NotNull => {
                let object = Self::not_null(key);
                if !will.nullable {
                    self.requires(Requirement::Is(object, Incarnation::Final));
                } else if !was.nullable {
                    self.requires(Requirement::Absent(object));
                }
            }
        }
        Ok(())
    }

    /// A partition's entries on its parent's columns end when it leaves, so
    /// what releases one of its own (a default, a NOT NULL) runs before.
    fn leaves_parents_columns(&mut self, owner: &Recorded) {
        let Some((_, table)) = self.base_of(owner) else {
            return;
        };
        let mut names: BTreeSet<&ColumnName> = table.columns.keys().collect();
        if let Some(of) = &table.partition_of {
            names.extend(of.columns.keys());
        }
        for c in names {
            self.removes(Resource::Object(
                ObjectKey::Column(ColumnKey::Partition {
                    table: owner.clone(),
                    column: c.clone(),
                }),
                Incarnation::Base,
            ));
        }
    }

    fn holds_its_own_columns(&mut self, owner: &Recorded, shape: &Table) -> Result<(), OwnerError> {
        let Some((name, _)) = self.final_of(owner) else {
            return Ok(());
        };
        let name = name.clone();
        for (c, column) in &shape.columns {
            let Some(key) = self.final_column(&name.column(c.raw()))? else {
                continue;
            };
            self.creates(Resource::Object(
                ObjectKey::Column(key.clone()),
                Incarnation::Final,
            ));
            if has_expression(&column.value_source) {
                self.creates(Resource::Object(
                    ObjectKey::Default(key),
                    Incarnation::Final,
                ));
            }
        }
        Ok(())
    }

    /// A drop takes with it whatever the baseline holds under the table.
    fn takes_its_contents(&mut self, owner: &Recorded) -> Result<(), OwnerError> {
        let Some((name, table)) = self.base_of(owner) else {
            return Ok(());
        };
        for (column_name, column) in &table.columns {
            let Some(key) = self.base_column(&name.column(column_name.raw()))? else {
                continue;
            };
            self.removes(Resource::Object(
                ObjectKey::Column(key.clone()),
                Incarnation::Base,
            ));
            self.removes(Resource::Column(ObjectKey::Column(key.clone())));
            if has_expression(&column.value_source) {
                self.removes(Resource::Object(ObjectKey::Default(key), Incarnation::Base));
            }
            if !column.nullable
                && let Some(key) = self.base_column(&name.column(column_name.raw()))?
            {
                self.removes(Resource::Object(Self::not_null(key), Incarnation::Base));
            }
        }
        for part in table_parts(table) {
            self.removes(Resource::Object(Self::part(owner, part), Incarnation::Base));
        }
        Ok(())
    }

    /// Foreign keys of other tables that reference this one must be gone.
    fn requires_inbound_keys_gone(&mut self, owner: &Recorded) -> Result<(), OwnerError> {
        let Some((name, _)) = self.base_of(owner) else {
            return Ok(());
        };
        let name = name.clone();
        let gone = self.inbound(&name, Some(&name), |_| true)?;
        for (other_owner, fk_name) in gone {
            self.requires(Requirement::NotBoundTo {
                surface: Self::part(&other_owner, PartKey::ForeignKey(fk_name)),
                target: owner.clone(),
            });
        }
        Ok(())
    }

    /// One walk of the baseline's tables, in map order. A table whose owner
    /// is a package's or the cluster's (`None`) has no keys of its own to
    /// stand in the way and is passed over; one that cannot be read is
    /// recorded, not raised, so each step can say whether the refusal is its
    /// own to raise. A key to its own table is held like any other: only a
    /// drop passes it over, at the lookup.
    fn inbound_keys(&self) -> InboundKeys {
        #[cfg(any(test, feature = "count-index-builds"))]
        INBOUND_WALKS.with(|n| n.set(n.get() + 1));
        let mut out = InboundKeys {
            by_target: BTreeMap::new(),
            unreadable: Vec::new(),
        };
        for (table, other) in &self.before.schema.tables {
            let owner = match self.base_table(table) {
                Ok(Some(owner)) => owner,
                Ok(None) => continue,
                Err(refusal) => {
                    if out.unreadable.len() < 2 {
                        out.unreadable.push((table.clone(), refusal));
                    }
                    continue;
                }
            };
            for (fk_name, fk) in &other.foreign_keys {
                out.by_target
                    .entry(fk.references_table.clone())
                    .or_default()
                    .push(InboundKey {
                        from: table.clone(),
                        owner: owner.clone(),
                        name: fk_name.clone(),
                        references_columns: fk.references_columns.clone(),
                    });
            }
        }
        out
    }

    /// The keys of the baseline that reference `target` and that `keep`
    /// accepts, as the scan of every table found them, or the refusal that
    /// scan raised: the first table in map order whose owner cannot be read,
    /// except `exempt`, whose own owner a drop never asks.
    fn inbound(
        &self,
        target: &TableName,
        exempt: Option<&TableName>,
        keep: impl Fn(&InboundKey) -> bool,
    ) -> Result<Vec<(Recorded, ObjectLocalName)>, OwnerError> {
        let index = self.inbound.0.get_or_init(|| self.inbound_keys());
        if let Some((_, refusal)) = index
            .unreadable
            .iter()
            .find(|(table, _)| Some(table) != exempt)
        {
            return Err(refusal.clone());
        }
        Ok(index
            .by_target
            .get(target)
            .into_iter()
            .flatten()
            .filter(|key| exempt != Some(&key.from) && keep(key))
            .map(|key| (key.owner.clone(), key.name.clone()))
            .collect())
    }

    /// The indexes, keys and foreign keys that name a column stand in the way
    /// of dropping it.
    fn requires_dependents_of_column_gone(
        &mut self,
        owner: &Recorded,
        column: &str,
    ) -> Result<(), OwnerError> {
        let Some((name, table)) = self.base_of(owner) else {
            return Ok(());
        };
        let name = name.clone();
        let mut gone = Vec::new();
        if let Some(pk) = &table.primary_key
            && pk.columns.iter().any(|c| c.raw() == column)
        {
            gone.push(Self::part(owner, PartKey::PrimaryKey));
        }
        for (n, u) in &table.unique {
            if u.columns.iter().any(|c| c.raw() == column) {
                gone.push(Self::part(owner, PartKey::Unique(n.clone())));
            }
        }
        for (n, x) in &table.exclude {
            let keyed = x
                .keys
                .iter()
                .any(|k| matches!(&k.key.key, IndexKey::Column(c) if c.raw() == column));
            if keyed || x.include.iter().any(|c| c.raw() == column) {
                gone.push(Self::part(owner, PartKey::Exclusion(n.clone())));
            }
        }
        for (n, fk) in &table.foreign_keys {
            if fk.columns.iter().any(|c| c.raw() == column) {
                gone.push(Self::part(owner, PartKey::ForeignKey(n.clone())));
            }
        }
        for (n, index) in &table.indexes {
            let keyed = index
                .columns
                .iter()
                .any(|c| matches!(&c.key, IndexKey::Column(k) if k.raw() == column));
            if keyed || index.include.iter().any(|c| c.raw() == column) {
                gone.push(Self::part(owner, PartKey::Index(n.clone())));
            }
        }
        for (other_owner, fk_name) in self.inbound(&name, None, |key| {
            key.references_columns.iter().any(|c| c.raw() == column)
        })? {
            gone.push(Self::part(&other_owner, PartKey::ForeignKey(fk_name)));
        }
        for key in gone {
            self.requires(Requirement::Absent(key));
        }
        Ok(())
    }

    /// The foreign keys over a column, and those into it, must be gone. The
    /// keys are the baseline's, so the column is named as the baseline names
    /// it: through its uid, since the step spells the name it ends with.
    fn requires_foreign_keys_over_column_gone(
        &mut self,
        owner: &Recorded,
        column: &crate::Uid,
    ) -> Result<(), OwnerError> {
        let Some((name, table)) = self.base_of(owner) else {
            return Ok(());
        };
        let Some(column) = self.before.ids.columns.get(column).map(|c| c.name.clone()) else {
            return Ok(());
        };
        let name = name.clone();
        let mut gone = Vec::new();
        for (n, fk) in &table.foreign_keys {
            if fk.columns.contains(&column) {
                gone.push(Self::part(owner, PartKey::ForeignKey(n.clone())));
            }
        }
        for (other_owner, fk_name) in
            self.inbound(&name, None, |key| key.references_columns.contains(&column))?
        {
            gone.push(Self::part(&other_owner, PartKey::ForeignKey(fk_name)));
        }
        for key in gone {
            self.requires(Requirement::Absent(key));
        }
        Ok(())
    }

    /// A foreign key into the old key stands in the way of dropping it.
    fn requires_key_unreferenced(
        &mut self,
        owner: &Recorded,
        columns: &[ColumnName],
    ) -> Result<(), OwnerError> {
        let Some((name, _)) = self.base_of(owner) else {
            return Ok(());
        };
        let name = name.clone();
        let gone = self.inbound(&name, None, |key| key.references_columns == columns)?;
        for (other_owner, fk_name) in gone {
            self.requires(Requirement::Absent(Self::part(
                &other_owner,
                PartKey::ForeignKey(fk_name),
            )));
        }
        Ok(())
    }

    /// A computed column's own dependents (SQL Server): the indexes, uniques
    /// and checks over it.
    fn requires_computed_dependents_gone(&mut self, owner: &Recorded, column: &str) {
        let Some((_, table)) = self.base_of(owner) else {
            return;
        };
        let mut gone = Vec::new();
        for (n, u) in &table.unique {
            if u.columns.iter().any(|c| c.raw() == column) {
                gone.push(Self::part(owner, PartKey::Unique(n.clone())));
            }
        }
        for (n, x) in &table.exclude {
            let keyed = x
                .keys
                .iter()
                .any(|k| matches!(&k.key.key, IndexKey::Column(c) if c.raw() == column));
            if keyed || x.include.iter().any(|c| c.raw() == column) {
                gone.push(Self::part(owner, PartKey::Exclusion(n.clone())));
            }
        }
        for (n, index) in &table.indexes {
            let keyed = index
                .columns
                .iter()
                .any(|c| matches!(&c.key, IndexKey::Column(k) if k.raw() == column));
            if keyed || index.include.iter().any(|c| c.raw() == column) {
                gone.push(Self::part(owner, PartKey::Index(n.clone())));
            }
        }
        for key in gone {
            self.requires(Requirement::Absent(key));
        }
    }

    /// NOT NULL moves with a change of nullability: a relaxation ends the
    /// constraint, a tightening produces it. A tightening reads no values: a
    /// write of a non-NULL value is valid on either side of it, and one of
    /// NULL is refused after it whatever the order, so a read would order
    /// every later write before it and refuse the differ's own plan.
    fn nullability_moves(&mut self, column: &ColumnKey, from_nullable: bool, to_nullable: bool) {
        let key = Self::not_null(column.clone());
        if from_nullable == to_nullable {
            return;
        }
        if to_nullable {
            self.removes(Resource::Object(key, Incarnation::Base));
        } else {
            self.creates(Resource::Object(key, Incarnation::Final));
        }
    }

    /// A column's names on the two sides: the plan may rename it, and a
    /// comparison by one name would read a rename as a drop.
    fn names_of(&self, column: &ColumnKey) -> Option<(ColumnName, ColumnName)> {
        let ColumnKey::Recorded(Recorded(uid)) = column else {
            return None;
        };
        let was = self.before.ids.columns.get(uid)?;
        let will = self.after.ids.columns.get(uid)?;
        Some((was.name.clone(), will.name.clone()))
    }

    /// The plan's renames that bring the baseline's `table` forward, as the
    /// differ brings it before comparing its constraints
    /// (`Renames::apply`): of its own columns, of the columns its foreign keys
    /// reference, of a partition's parent's columns, and of those tables. Read
    /// from the two identity files, by uid.
    fn renames_of(
        &self,
        name: &TableName,
        table: &Table,
    ) -> Result<crate::rename::Renames, OwnerError> {
        let mut renames = crate::rename::Renames::default();
        let mut tables: Vec<&TableName> = vec![name];
        tables.extend(table.foreign_keys.values().map(|fk| &fk.references_table));
        if let Some(of) = &table.partition_of {
            tables.push(&of.parent);
        }
        for t in tables {
            let Some(owner) = self.base_table(t)? else {
                continue;
            };
            if let Some(now) = self.after.ids.tables.get(owner.uid())
                && now != t
            {
                renames.rename_table(t.clone(), now.clone());
            }
            let Some(base) = self.before.schema.tables.get(t) else {
                continue;
            };
            for c in base.columns.keys() {
                if let Some(key) = self.base_column(&t.column(c.raw()))?
                    && let Some((was, now)) = self.names_of(&key)
                    && was != now
                {
                    renames.rename_column(t.column(was.raw()), now);
                }
            }
        }
        Ok(renames)
    }

    /// TYPE recurses into the standing partitions too. Membership-changing
    /// parent-column plans remain guarded by #2296; the baseline identifies
    /// the own defaults this operation can retype (DEC-1896.1).
    fn partition_default_gaps(
        &mut self,
        owner: &Recorded,
        column: &ColumnKey,
    ) -> Result<(), OwnerError> {
        let Some((parent, _)) = self.base_of(owner) else {
            return Ok(());
        };
        let Some((name, _)) = self.names_of(column) else {
            return Ok(());
        };
        let mut defaults = Vec::new();
        for (table, definition) in &self.before.schema.tables {
            if definition
                .partition_of
                .as_ref()
                .is_some_and(|of| of.parent == *parent)
                && let Some(child) = self.base_table(table)?
            {
                defaults.push(ObjectKey::Default(ColumnKey::Partition {
                    table: child,
                    column: name.clone(),
                }));
            }
        }
        for key in defaults {
            self.requires(Requirement::ReleaseGap(key));
        }
        Ok(())
    }

    /// Whether the plan takes the column's default away: the baseline has one
    /// and the desired state has a different one or none.
    fn default_goes(&self, owner: &Recorded, column: &ColumnKey) -> bool {
        let (Some((_, was)), Some((_, will))) = (self.base_of(owner), self.final_of(owner)) else {
            return false;
        };
        let Some((was_name, will_name)) = self.names_of(column) else {
            return false;
        };
        let default =
            |t: &Table, name: &ColumnName| match t.columns.get(name).map(|c| &c.value_source) {
                Some(ValueSource::Default(d)) => Some(d.clone()),
                _ => None,
            };
        default(was, &was_name).is_some() && default(was, &was_name) != default(will, &will_name)
    }

    /// The plain default the baseline gives the column, if any.
    fn base_default(&self, owner: &Recorded, column: &ColumnKey) -> Option<&str> {
        let (_, was) = self.base_of(owner)?;
        let (was_name, _) = self.names_of(column)?;
        match &was.columns.get(&was_name)?.value_source {
            ValueSource::Default(d) => Some(d.as_str()),
            ValueSource::None
            | ValueSource::Identity(_)
            | ValueSource::Sequence(_)
            | ValueSource::Generated(_) => None,
        }
    }

    /// Whether the plan tightens the column to NOT NULL.
    fn tightens(&self, owner: &Recorded, column: &ColumnKey) -> bool {
        let (Some((_, was)), Some((_, will))) = (self.base_of(owner), self.final_of(owner)) else {
            return false;
        };
        let Some((was_name, will_name)) = self.names_of(column) else {
            return false;
        };
        match (was.columns.get(&was_name), will.columns.get(&will_name)) {
            (Some(a), Some(b)) => a.nullable && !b.nullable,
            _ => false,
        }
    }

    /// Whether the plan relaxes the column from NOT NULL.
    fn relaxes(&self, owner: &Recorded, column: &ColumnKey) -> bool {
        let (Some((_, was)), Some((_, will))) = (self.base_of(owner), self.final_of(owner)) else {
            return false;
        };
        let Some((was_name, will_name)) = self.names_of(column) else {
            return false;
        };
        match (was.columns.get(&was_name), will.columns.get(&will_name)) {
            (Some(a), Some(b)) => !a.nullable && b.nullable,
            _ => false,
        }
    }

    // Rows.

    /// A constraint the plan takes away is released: a row written after it
    /// meets none of it (`row_meets_constraints`).
    fn releases_constraint(&mut self, owner: &Recorded, part: PartKey) {
        self.creates(Resource::Object(
            ObjectKey::Rows {
                table: owner.clone(),
                side: RowSide::Released(part),
            },
            Incarnation::Final,
        ));
    }

    fn row_basics(&mut self, owner: &Recorded, table: &TableName, _key: &RowKey) {
        let _ = table;
        self.exists(ObjectKey::Table(owner.clone()));
    }

    /// A column added to `owner` goes after the ones before it in the plan:
    /// the engine appends it, so their order is the table's (#2080).
    fn appends_a_column(&mut self, owner: Recorded) {
        self.rewrites(Resource::Object(
            ObjectKey::ColumnOrder(owner),
            Incarnation::Final,
        ));
    }

    /// An inserted row writes no value into a baseline column the row and
    /// its defaults leave out, so such a column that is `NOT NULL` with
    /// nothing to fill it, no default, identity, sequence or generation,
    /// refuses the row while its NOT NULL stands: the insert waits for that
    /// NOT NULL to go, with the column's drop or its relaxation (#2086). Only
    /// the baseline's columns, as `row_meets_constraints` reads them: a NOT
    /// NULL column the plan adds with nothing to fill it is one the row has
    /// to write in any order. Nor one the plan gives something to fill it:
    /// the engine fills it once that change runs.
    fn row_leaves_no_required_column(
        &mut self,
        owner: &Recorded,
        table: &TableName,
        written: &[&str],
    ) -> Result<(), OwnerError> {
        let Some((base_name, was)) = self.base_of(owner) else {
            return Ok(());
        };
        // A trigger on the table may fill the column before the row is
        // checked, and whether it does is the engine's to say: the release
        // pass lets a drop pass the insert there (`Dependence::base_required`,
        // #1397), so no requirement is stated (#2175 review). Only a trigger
        // that stands at the insert: one declared under the same id at both
        // ends, on a table the plan neither renames nor replaces. The differ
        // changes such a trigger's text in one step, so it stands throughout,
        // and what its new text fills is the engine's to say too. A trigger
        // under a new id, a renamed table's among them, is dropped before
        // the rows and created after them. Only a declared trigger is seen
        // here; an undeclared one is the catalog's, which the effects do not
        // read.
        let stands = |id: &crate::ModuleId| {
            matches!(id, crate::ModuleId::Trigger { on, .. }
                if on.schema == base_name.schema && on.name == base_name.name)
        };
        if self
            .final_of(owner)
            .is_some_and(|(final_name, _)| final_name == base_name)
            && self.before.schema.modules.iter().any(|(id, was)| {
                stands(id)
                    && self
                        .after
                        .schema
                        .modules
                        .get(id)
                        .is_some_and(|will| will.kind == was.kind)
            })
        {
            return Ok(());
        }
        let mut written_keys: Vec<ColumnKey> = Vec::new();
        for c in written {
            written_keys.extend(self.column(&table.column(*c))?.reference()?);
        }
        let written = written_keys;
        // A column the plan gives a numbering source, a default or a
        // generation is filled by the engine once that change has run,
        // which the insert follows already (#2175 review): only a column
        // left with nothing to fill it needs its NOT NULL gone.
        let mut filled_at_the_end: Vec<ColumnKey> = Vec::new();
        if let Some((final_name, will)) = self.final_of(owner) {
            for (n, c) in &will.columns {
                if !matches!(c.value_source, crate::ValueSource::None)
                    && let Some(key) = self.final_column(&final_name.column(n.raw()))?
                {
                    filled_at_the_end.push(key);
                }
            }
        }
        for (name, column) in &was.columns {
            if column.nullable || !matches!(column.value_source, crate::ValueSource::None) {
                continue;
            }
            if let Some(key) = self.base_column(&base_name.column(name.raw()))?
                && !written.contains(&key)
                && !filled_at_the_end.contains(&key)
            {
                self.requires(Requirement::Absent(Self::not_null(key)));
            }
        }
        Ok(())
    }

    fn row_writes(
        &mut self,
        table: &TableName,
        owner: &Recorded,
        written: &[&str],
    ) -> Result<(), OwnerError> {
        self.rewrites(Resource::Column(ObjectKey::Table(owner.clone())));
        for c in written {
            if let Some(key) = self.column(&table.column(*c))?.reference()? {
                self.exists(ObjectKey::Column(key.clone()));
                self.rewrites(Resource::Column(ObjectKey::Column(key)));
            }
        }
        Ok(())
    }

    /// A row meets the constraints the plan leaves it under, so those it takes
    /// away go first: dropped, or replaced under the same name, which the old
    /// one's drop ends as surely (#1998). A constraint the plan keeps is
    /// compared as the differ compares it, through the plan's renames and
    /// without its storage parameters, which change in place (DEC-1442.1): one
    /// the differ does not rebuild must not be required gone, or the plan that
    /// keeps it is refused (DEC-1998.1).
    fn row_meets_constraints(
        &mut self,
        owner: &Recorded,
        _table: &TableName,
        written: &[&str],
    ) -> Result<(), OwnerError> {
        let (Some((base_name, was)), Some((_, will))) = (self.base_of(owner), self.final_of(owner))
        else {
            return Ok(());
        };
        // Whatever the plan takes away goes before a row is written, by its
        // name and whatever its text: a check the resolver rebinds is torn
        // down and put back around the rows (DEC-1968.2).
        let mut parts_held: Vec<PartKey> = Vec::new();
        if was.primary_key.is_some() {
            parts_held.push(PartKey::PrimaryKey);
        }
        parts_held.extend(was.checks.keys().cloned().map(PartKey::Check));
        parts_held.extend(was.unique.keys().cloned().map(PartKey::Unique));
        parts_held.extend(was.foreign_keys.keys().cloned().map(PartKey::ForeignKey));
        parts_held.extend(
            was.indexes
                .iter()
                .filter(|(_, i)| i.unique || i.filter.is_some())
                .map(|(n, _)| PartKey::Index(n.clone())),
        );
        for part in parts_held {
            self.requires(Requirement::Is(
                ObjectKey::Rows {
                    table: owner.clone(),
                    side: RowSide::Released(part),
                },
                Incarnation::Final,
            ));
        }
        // Only the parts compared below, and what `apply` looks a partition's
        // columns up by: the whole table would bring its reference rows into
        // every row step's copy.
        let parts = Table {
            unique: was.unique.clone(),
            foreign_keys: was.foreign_keys.clone(),
            indexes: was.indexes.clone(),
            partition_of: was.partition_of.clone(),
            ..Table::default()
        };
        let forward = self
            .renames_of(base_name, was)?
            .apply(&parts, base_name)
            .into_owned();
        let mut gone = Vec::new();
        for (n, check) in &was.checks {
            if will.checks.get(n) != Some(check) {
                gone.push(Self::part(owner, PartKey::Check(n.clone())));
            }
        }
        let unique_bare = |u: &crate::UniqueConstraint| {
            let mut u = u.clone();
            u.storage_parameters.clear();
            u
        };
        for (n, unique) in &forward.unique {
            if will.unique.get(n).map(unique_bare) != Some(unique_bare(unique)) {
                gone.push(Self::part(owner, PartKey::Unique(n.clone())));
            }
        }
        for (n, fk) in &forward.foreign_keys {
            if will.foreign_keys.get(n) != Some(fk) {
                gone.push(Self::part(owner, PartKey::ForeignKey(n.clone())));
            }
        }
        let index_bare = |i: &crate::Index| {
            let mut i = i.clone();
            i.storage_parameters.clear();
            i
        };
        for (n, index) in &forward.indexes {
            if (index.unique || index.filter.is_some())
                && will.indexes.get(n).map(index_bare) != Some(index_bare(index))
            {
                gone.push(Self::part(owner, PartKey::Index(n.clone())));
            }
        }
        // A default the row would take, dropped by the plan: the row is
        // written after it goes, so it does not take it.
        for (name, column) in &was.columns {
            if written.contains(&name.raw()) {
                continue;
            }
            if matches!(column.value_source, ValueSource::Default(_))
                && let Some((tname, _)) = self.base_of(owner)
                && let Some(key) = self.base_column(&tname.column(name.raw()))?
            {
                // By the column's name on the desired side: a rename keeps
                // its default, and only another default or none takes it away.
                let kept = self.names_of(&key).is_some_and(|(_, now)| {
                    matches!(
                        will.columns.get(&now).map(|c| &c.value_source),
                        Some(ValueSource::Default(_))
                    )
                });
                if !kept {
                    gone.push(ObjectKey::Default(key));
                }
            }
        }
        for key in gone {
            self.requires(Requirement::Absent(key));
        }
        Ok(())
    }

    /// A row that holds NULL needs the column relaxed first, when the plan
    /// relaxes it.
    fn row_needs_nullable(
        &mut self,
        owner: &Recorded,
        _table: &TableName,
        column: &str,
    ) -> Result<(), OwnerError> {
        if let Some((name, _)) = self.final_of(owner)
            && let Some(key) = self.final_column(&name.column(column))?
            && self.relaxes(owner, &key)
        {
            self.requires(Requirement::Absent(Self::not_null(key)));
        }
        Ok(())
    }

    /// A row waits for the rows of the tables its foreign keys reference, and
    /// a row that goes leaves before they do (DEC-1968.2). Table against
    /// table, never row against row: a value does not name the row it needs
    /// (a default, a unique key, a tuple, a rename), and the differ already
    /// orders the rows of two tables by the foreign key between them. A key
    /// counts only if it stands throughout, compared through the plan's
    /// renames as the differ compares it: one the plan adds is installed
    /// after the rows it checks, one it drops is gone before them. Two tables
    /// in one cycle of foreign keys, a table and itself included, are left in
    /// the order given, as the differ leaves them (`data::supply_order`).
    fn row_parents(
        &mut self,
        owner: &Recorded,
        written: bool,
        held: bool,
    ) -> Result<(), OwnerError> {
        let (Some((base_name, was)), Some((own_name, will))) =
            (self.base_of(owner), self.final_of(owner))
        else {
            return Ok(());
        };
        let forward = self
            .renames_of(base_name, was)?
            .apply(
                &Table {
                    foreign_keys: was.foreign_keys.clone(),
                    partition_of: was.partition_of.clone(),
                    ..Table::default()
                },
                base_name,
            )
            .into_owned();
        let mut parents = BTreeSet::new();
        for (name, fk) in &will.foreign_keys {
            if forward.foreign_keys.get(name) != Some(fk) {
                continue;
            }
            if self.references_back(&fk.references_table, own_name) {
                continue;
            }
            let parent = match self.final_table(&fk.references_table)? {
                Some(parent) => Some(parent),
                None => self.base_table(&fk.references_table)?,
            };
            if let Some(parent) = parent {
                parents.insert(parent);
            }
        }
        for parent in parents {
            if written {
                self.requires(Requirement::Is(
                    ObjectKey::Rows {
                        table: parent.clone(),
                        side: RowSide::Written,
                    },
                    Incarnation::Final,
                ));
            }
            if held {
                self.requires(Requirement::Is(
                    ObjectKey::Rows {
                        table: parent,
                        side: RowSide::Held,
                    },
                    Incarnation::Base,
                ));
            }
        }
        Ok(())
    }

    /// The rows of the tables in one cycle of foreign keys with this one keep
    /// the order given: a write of one resource that all of them share, which
    /// the effect graph orders by the operations' ids (DEC-1954.6). The
    /// differ leaves such tables in name order and draws no edge between them
    /// from the keys (`data::supply_order`), so neither do the effects.
    fn row_cycle(&mut self, owner: &Recorded) -> Result<(), OwnerError> {
        let Some((own_name, _)) = self.final_of(owner) else {
            return Ok(());
        };
        if !self.references_back_from_own(own_name) {
            return Ok(());
        }
        let mut members = BTreeSet::new();
        members.insert(owner.clone());
        let mut seen: BTreeSet<&TableName> = BTreeSet::new();
        let mut queue = vec![own_name];
        while let Some(current) = queue.pop() {
            if !seen.insert(current) {
                continue;
            }
            let Some(table) = self.after.schema.tables.get(current) else {
                continue;
            };
            for fk in table.foreign_keys.values() {
                queue.push(&fk.references_table);
            }
        }
        for name in seen {
            if name != own_name
                && self.references_back(name, own_name)
                && let Some(member) = self.final_table(name)?
            {
                members.insert(member);
            }
        }
        if let Some(representative) = members.into_iter().next() {
            self.rewrites(Resource::Column(ObjectKey::Rows {
                table: representative,
                side: RowSide::Written,
            }));
        }
        Ok(())
    }

    /// Whether the table reaches itself through the desired state's foreign
    /// keys.
    fn references_back_from_own(&self, own: &TableName) -> bool {
        self.after.schema.tables.get(own).is_some_and(|table| {
            table
                .foreign_keys
                .values()
                .any(|fk| self.references_back(&fk.references_table, own))
        })
    }

    /// A foreign key into this table that the plan drops, a rebuild's too, is
    /// gone before the table's rows go: a delete leaves the rows that
    /// reference them standing otherwise. By the drop's own key, as a row
    /// waits for a check's (`row_meets_constraints`).
    fn row_inbound_keys_gone(&mut self, owner: &Recorded) -> Result<(), OwnerError> {
        let Some((name, _)) = self.base_of(owner) else {
            return Ok(());
        };
        let name = name.clone();
        let gone = self.inbound(&name, None, |_| true)?;
        for (other_owner, fk_name) in gone {
            let key = ObjectKey::Rows {
                table: other_owner,
                side: RowSide::Released(PartKey::ForeignKey(fk_name)),
            };
            self.requires(Requirement::Is(key, Incarnation::Final));
        }
        Ok(())
    }

    /// Whether `from` reaches `to` through the desired state's foreign keys,
    /// or is it: they are then in one cycle with the foreign key that was
    /// followed.
    fn references_back(&self, from: &TableName, to: &TableName) -> bool {
        let mut seen: BTreeSet<&TableName> = BTreeSet::new();
        let mut queue = vec![from];
        while let Some(current) = queue.pop() {
            if current == to {
                return true;
            }
            if !seen.insert(current) {
                continue;
            }
            if let Some(table) = self.after.schema.tables.get(current) {
                queue.extend(table.foreign_keys.values().map(|fk| &fk.references_table));
            }
        }
        false
    }
}

/// Every named part a table holds, as keys' parts.
fn table_parts(table: &Table) -> Vec<PartKey> {
    let mut out = Vec::new();
    if table.has_row_security() {
        out.push(PartKey::RowSecurity);
    }
    out.extend(table.row_policies.keys().cloned().map(PartKey::Policy));
    if table.primary_key.is_some() {
        out.push(PartKey::PrimaryKey);
    }
    out.extend(table.unique.keys().cloned().map(PartKey::Unique));
    out.extend(table.exclude.keys().cloned().map(PartKey::Exclusion));
    out.extend(table.foreign_keys.keys().cloned().map(PartKey::ForeignKey));
    out.extend(table.checks.keys().cloned().map(PartKey::Check));
    out.extend(table.indexes.keys().cloned().map(PartKey::Index));
    out.extend(table.computed.keys().cloned().map(PartKey::Computed));
    out
}

/// The key of `table` a foreign key over these columns references.
fn key_of(table: &Table, columns: &[ColumnName]) -> Option<PartKey> {
    if table
        .primary_key
        .as_ref()
        .is_some_and(|pk| pk.columns == columns)
    {
        return Some(PartKey::PrimaryKey);
    }
    if let Some((name, _)) = table.unique.iter().find(|(_, u)| u.columns == columns) {
        return Some(PartKey::Unique(name.clone()));
    }
    table
        .indexes
        .iter()
        .find(|(_, i)| {
            i.unique
                && i.columns.len() == columns.len()
                && i.columns
                    .iter()
                    .zip(columns)
                    .all(|(c, n)| matches!(&c.key, IndexKey::Column(k) if k == n))
        })
        .map(|(name, _)| PartKey::Index(name.clone()))
}

#[derive(Clone, Copy)]
enum ParentAttribute {
    Default,
    NotNull,
}

/// The columns a partition has entries on: those its shape names, and those
/// it overrides.
fn partition_columns(shape: &Table) -> BTreeSet<&ColumnName> {
    let mut names: BTreeSet<&ColumnName> = shape.columns.keys().collect();
    if let Some(of) = &shape.partition_of {
        names.extend(of.columns.keys());
    }
    names
}

fn has_default(source: &ValueSource) -> bool {
    matches!(source, ValueSource::Default(_))
}

fn has_expression(source: &ValueSource) -> bool {
    match source {
        ValueSource::Default(_) | ValueSource::Generated(_) => true,
        ValueSource::None | ValueSource::Identity(_) | ValueSource::Sequence(_) => false,
    }
}

/// Known baseline FK targets. An undeclared name supplies no fact; consumers
/// must keep that distinct from an absent surface. A name that cannot be read,
/// or a declared one nobody holds, is the original refusal, because a binding
/// that is missing reads as "this foreign key points at nothing" (DEC-2993.3).
pub fn baseline_bindings(
    before: Snapshot<'_>,
    owners: &dyn Owners,
) -> Result<Vec<ForeignKeyBinding>, OwnerError> {
    let mut out = Vec::new();
    for (name, table) in &before.schema.tables {
        let Some(owner) = door(owners.table(name, Spelling::Base))?.reference()? else {
            continue;
        };
        for (name, fk) in &table.foreign_keys {
            let target = door(owners.table(&fk.references_table, Spelling::Base))?.reference()?;
            if let Some(target) = target {
                out.push(ForeignKeyBinding {
                    surface: Cx::part(&Recorded(owner.clone()), PartKey::ForeignKey(name.clone())),
                    incarnation: Incarnation::Base,
                    target: Recorded(target),
                });
            }
        }
    }
    Ok(out)
}

/// Every object the baseline holds that a requirement can name, by key.
///
/// Rows and permissions are not enumerated: the baseline model does not hold
/// the rows a database has, nor its grants, so [`holds_unknown`] says which
/// keys have no answer rather than letting their absence read as "nothing
/// there" (absent, empty and unreadable are three different things).
///
/// The same holds for a name: an undeclared one gives no key, and one that
/// cannot be read, or that is declared and vacant, is the original refusal and
/// not a shorter list (DEC-2993.3).
pub fn baseline_keys(
    before: Snapshot<'_>,
    owners: &dyn Owners,
) -> Result<BTreeSet<ObjectKey>, OwnerError> {
    // No `..`: a new kind must say here whether a requirement can name it (#2878).
    let Schema {
        tables,
        types,
        search,
        modules,
        extensions,
        // A role is held by its identity alone, in `ids`.
        roles: _,
        // No requirement names a sequence today.
        sequences: _,
        // A type's comment is no object of its own.
        type_descriptions: _,
    } = before.schema;
    let mut held = BTreeSet::new();
    for (name, t) in tables {
        let Some(uid) = door(owners.table(name, Spelling::Base))?.reference()? else {
            continue;
        };
        let owner = Recorded(uid);
        held.insert(ObjectKey::Table(owner.clone()));
        for (c, column) in &t.columns {
            let column_name = name.column(c.raw());
            let Some(uid) = door(owners.column(&column_name, Spelling::Base))?.reference()? else {
                continue;
            };
            let key = ColumnKey::Recorded(Recorded(uid));
            held.insert(ObjectKey::Column(key.clone()));
            if has_expression(&column.value_source) {
                held.insert(ObjectKey::Default(key.clone()));
            }
            if !column.nullable {
                held.insert(ObjectKey::NotNull(key));
            }
        }
        if let Some(of) = &t.partition_of {
            for (c, own) in &of.columns {
                let key = ColumnKey::Partition {
                    table: owner.clone(),
                    column: c.clone(),
                };
                if own.default.is_some() {
                    held.insert(ObjectKey::Default(key.clone()));
                }
            }
        }
        for part in table_parts(t) {
            held.insert(ObjectKey::Part {
                table: owner.clone(),
                part,
            });
        }
    }
    held.extend(
        before
            .ids
            .types
            .iter()
            .filter(|(_, name)| types.contains_key(*name))
            .map(|(uid, _)| ObjectKey::Type(Recorded(uid.clone()))),
    );
    held.extend(
        before
            .ids
            .search
            .iter()
            .filter(|(_, name)| search.contains_key(*name))
            .map(|(uid, _)| ObjectKey::Search(Recorded(uid.clone()))),
    );
    held.extend(modules.keys().cloned().map(ObjectKey::Module));
    held.extend(
        before
            .ids
            .roles
            .keys()
            .map(|uid| ObjectKey::Role(Recorded(uid.clone()))),
    );
    held.extend(
        before
            .ids
            .extensions
            .iter()
            .filter(|(_, name)| extensions.contains_key(*name))
            .map(|(uid, _)| ObjectKey::Extension(Recorded(uid.clone()))),
    );
    Ok(held)
}

/// Whether the baseline model can say if it holds `key` at all.
pub fn holds_unknown(key: &ObjectKey) -> bool {
    match key {
        ObjectKey::Row { .. } | ObjectKey::Rows { .. } | ObjectKey::Grant { .. } => true,
        // Never required, only written: nothing asks the baseline about it.
        ObjectKey::ColumnOrder(_) => true,
        ObjectKey::Column(ColumnKey::Partition { .. })
        | ObjectKey::NotNull(ColumnKey::Partition { .. }) => true,
        ObjectKey::Table(_)
        | ObjectKey::Column(ColumnKey::Recorded(_))
        | ObjectKey::Type(_)
        | ObjectKey::Search(_)
        | ObjectKey::Role(_)
        | ObjectKey::Extension(_)
        | ObjectKey::Default(_)
        | ObjectKey::Module(_)
        | ObjectKey::NotNull(ColumnKey::Recorded(_))
        | ObjectKey::Part { .. } => false,
    }
}

/// A table of the baseline, found by the name a step spells it with, and the
/// keys of what it holds. The way a dialect builds a key without making up a
/// uid: it asks the owners (DEC-1961.1).
#[derive(Debug, Clone)]
pub struct BaseTable<'a> {
    pub name: &'a TableName,
    pub table: &'a Table,
    owner: Recorded,
}

impl BaseTable<'_> {
    pub fn part(&self, part: PartKey) -> ObjectKey {
        ObjectKey::Part {
            table: self.owner.clone(),
            part,
        }
    }

    pub fn table_key(&self) -> ObjectKey {
        ObjectKey::Table(self.owner.clone())
    }

    /// The key of this table's column, when the baseline's identity file
    /// records one. A column the models cannot read is the original refusal
    /// (DEC-2993.2).
    pub fn column(
        &self,
        owners: &dyn Owners,
        column: &str,
    ) -> Result<Option<ObjectKey>, OwnerError> {
        Ok(
            door(owners.column(&self.name.column(column), Spelling::Base))?
                .reference()?
                .map(|uid| ObjectKey::Column(ColumnKey::Recorded(Recorded(uid)))),
        )
    }
}

/// The baseline's table that `op` means by `name`, if it has one.
pub fn base_table<'a>(
    op: &Operation,
    owners: &dyn Owners,
    before: Snapshot<'a>,
    name: &TableName,
) -> Result<Option<BaseTable<'a>>, OwnerError> {
    // The table a step names has to be held: any other answer is the original
    // refusal, as it was before the lookup went through the door (DEC-2993.2).
    let uid = door(owners.table(name, op.origin().spelling()))?.subject()?;
    let Some(base_name) = before.ids.tables.get(&uid) else {
        return Ok(None);
    };
    let Some(table) = before.schema.tables.get(base_name) else {
        return Ok(None);
    };
    Ok(Some(BaseTable {
        name: base_name,
        table,
        owner: Recorded(uid),
    }))
}

/// The table the plan leaves where the baseline's `base` was, by identity:
/// what a dependent of the baseline's table becomes, or does not.
pub fn final_table<'a>(after: Snapshot<'a>, base: &BaseTable<'_>) -> Option<&'a Table> {
    let name = after.ids.tables.get(&base.owner.0)?;
    after.schema.tables.get(name)
}

/// The key of the column a step names by uid, so a dialect can add a
/// requirement on it without making up a key.
pub fn column_key(uid: &crate::Uid) -> ObjectKey {
    ObjectKey::Column(ColumnKey::Recorded(Recorded(uid.clone())))
}

pub fn table_key(uid: &crate::Uid) -> ObjectKey {
    ObjectKey::Table(Recorded(uid.clone()))
}

/// The key of a generated column's expression, a facet of the column kept
/// apart from its shape so the two can change separately (#2993).
pub fn expression_key(uid: &crate::Uid) -> ObjectKey {
    ObjectKey::Default(ColumnKey::Recorded(Recorded(uid.clone())))
}

/// A column's type in the baseline and in the desired state, found by
/// identity: its name may differ between the two.
pub fn column_types<'a>(
    uid: &crate::Uid,
    before: Snapshot<'a>,
    after: Snapshot<'a>,
) -> Option<(&'a crate::ColumnType, &'a crate::ColumnType)> {
    let of = |side: Snapshot<'a>| {
        let at = side.ids.columns.get(uid)?;
        Some(&side.schema.tables.get(&at.table)?.columns.get(&at.name)?.ty)
    };
    Some((of(before)?, of(after)?))
}

/// A key for a module, so a dialect need not name `ObjectKey` variants.
pub fn module_key(id: &crate::ModuleId) -> ObjectKey {
    ObjectKey::Module(id.clone())
}

/// The baseline's table under a name the baseline itself gives it.
pub fn base_table_named<'a>(
    owners: &dyn Owners,
    before: Snapshot<'a>,
    name: &'a TableName,
) -> Result<Option<BaseTable<'a>>, OwnerError> {
    let Some(table) = before.schema.tables.get(name) else {
        return Ok(None);
    };
    let Some(uid) = door(owners.table(name, Spelling::Base))?.reference()? else {
        return Ok(None);
    };
    Ok(Some(BaseTable {
        name,
        table,
        owner: Recorded(uid),
    }))
}

#[cfg(test)]
mod tests;
