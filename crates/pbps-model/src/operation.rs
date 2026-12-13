//! Operations: the steps a plan runs as, each tied to the logical change it
//! came from (#1776 slice S1a, DEC-1961.1).
//!
//! # Why a layer between a `Change` and a `Statement`
//!
//! A logical change is not always one step. The resolver splits a
//! `CreateTable` into the bare table and the defaults, checks and indexes it
//! sets afterwards, appends a teardown and a restoration for every surface its
//! evidence rebinds, and splits a rebuilt module into its drop and its create;
//! the connected PostgreSQL plan weaves the same teardowns and restorations
//! around a dropped module. Whatever reads what a plan *does* — its effects
//! (#1954) and who owns a name at each step (#1871) — has to read it per step,
//! from that step's own payload. Read from the desired model instead, the bare
//! table would claim the indexes a later step adds.
//!
//! An [`Operation`] is that step: its payload, the logical change it came
//! from ([`Source`]), and its role in it ([`Role`]). It is an in-memory
//! planning layer and nothing else. No type here derives `Serialize`: a saved
//! plan is still the list of changes it was, so its bytes and its checksum
//! are unchanged, and an operation id can never reach one.
//!
//! # Keys are identities, not names
//!
//! A name is an address, not an identity (DEC-1851.1). An appended teardown
//! is spelled by its table's base name and its restoration by the final one
//! (DEC-1498.1), so a key built from the spelled name would give one check two
//! keys, and a dropped table's check and the check of the table renamed into
//! its name one. [`ObjectKey`] therefore holds the uid each object, or its
//! table, was recorded under. Which name a step spells by — the name in force
//! at its position, an endpoint or an explicitly bound address version —
//! derives from its role and shared input chain ([`Spelling`], DEC-2296.9).
//! The models answer it through [`Owners`]: they supply
//! ownership and nothing about what the step does.
//!
//! An object the model gives no uid — a check, an index, a module, a reference
//! row, a permission — is keyed by what identifies it: its table's uid and its
//! name, its [`ModuleId`], its table's uid and row key, its grantee and target.
//! [`Recorded`] has no public constructor, so no caller can make a uid up for
//! one of them (DEC-1961.1).
//!
//! # Incarnations
//!
//! Within one plan an object is at most two instances: the one the baseline
//! holds and the one the plan leaves. A teardown, a drop, ends the first
//! ([`Incarnation::Base`]); a restoration, a create or a re-add produces the
//! second ([`Incarnation::Final`]). An alteration in place rewrites whichever
//! instance stands and changes no incarnation: two rewrites of one attribute
//! are ordered by the rule for two writes, not told apart by a number
//! (DEC-1961.2). [`Incarnations::replay`] refuses a plan in which a key would
//! need a third instance.

use crate::{ColumnName, ObjectLocalName};
use std::collections::BTreeMap;
use std::fmt;

use crate::ColumnChange;
use crate::ConstraintChange;
use crate::ExtensionChange;
use crate::GrantChange;
use crate::IndexChange;
use crate::ModuleChange;
use crate::PartitionChange;
use crate::PolicyChange;
use crate::RoleChange;
use crate::RowChange;
use crate::SearchChange;
use crate::TableChange;
use crate::TablePropertyChange;
use crate::TypeChange;
use crate::TypeValueChange;
use crate::plan_names::{At, Holder, PlanNames};
use crate::resolver::Surface;
use crate::{
    Change, ColumnRef, GrantTarget, IdsFile, IdsIndex, IndexPart, ModuleId, PlannedChange, RowKey,
    TableName, Uid,
};

/// Which operation of a plan this is, deterministic for a given plan: the
/// logical change it came from, and its place among that change's
/// operations. Never serialized, so never part of a saved plan.
///
/// A saved plan's steps serialize:
///
/// ```
/// fn saved<T: serde::Serialize>() {}
/// saved::<pbps_model::PlannedChange>();
/// ```
///
/// and neither an operation nor its id can, under the same bound:
///
/// ```compile_fail
/// fn saved<T: serde::Serialize>() {}
/// saved::<pbps_model::operation::OperationId>();
/// ```
///
/// ```compile_fail
/// fn saved<T: serde::Serialize>() {}
/// saved::<pbps_model::operation::Operation>();
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct OperationId {
    source: u32,
    part: u32,
}

impl OperationId {
    /// The allocated source number. Initial logical changes use their positions;
    /// rebindings and later planning additions take unused numbers. Origin
    /// retains the logical reference when additions follow existing rebindings.
    pub fn source(self) -> u32 {
        self.source
    }

    /// The operation's place among those of its logical change, from 0.
    pub fn part(self) -> u32 {
        self.part
    }
}

impl fmt::Display for OperationId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}", self.source, self.part)
    }
}

/// The logical change an operation came from.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Source {
    /// The change at this position of the logical plan: the differ's, before
    /// any expansion split it or added to it.
    Change(usize),
    /// A surface the resolver's evidence says binds differently (DEC-1498.1).
    /// No change of the logical plan asks for it, so it is a logical change
    /// of its own, whose steps are a teardown and a restoration.
    Rebinding(Surface),
}

/// What an operation is to its logical change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// The logical change, unexpanded.
    Whole,
    /// One of the steps the change was split into, in order.
    SplitPart,
    /// The removal of an object an obligation takes down, before what needs
    /// it gone. It ends the [`Incarnation::Base`].
    Teardown,
    /// The object put back after that. It produces the
    /// [`Incarnation::Final`].
    Restoration,
}

/// Where an expansion says a step came from.
///
/// An enum over the pairs that exist rather than a source beside a role: a
/// rebinding has no step of its own to be whole or split, so a whole
/// rebinding cannot be written down.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Origin {
    Whole(usize),
    SplitPart(usize),
    Teardown(Source),
    Restoration(Source),
}

impl Origin {
    pub fn source(&self) -> Source {
        match self {
            Origin::Whole(i) | Origin::SplitPart(i) => Source::Change(*i),
            Origin::Teardown(source) | Origin::Restoration(source) => source.clone(),
        }
    }

    pub fn role(&self) -> Role {
        match self {
            Origin::Whole(_) => Role::Whole,
            Origin::SplitPart(_) => Role::SplitPart,
            Origin::Teardown(_) => Role::Teardown,
            Origin::Restoration(_) => Role::Restoration,
        }
    }

    /// Which names the step spells its objects by.
    ///
    /// A whole change names its table as the logical plan has it at its own
    /// position, and a part as it is once its change has run: the bare
    /// table's parts follow the `CREATE`. A teardown is spelled by the base
    /// name and a restoration by the final one, wherever they sit
    /// (DEC-1498.1), which is what makes ownership readable before anything
    /// is ordered (#1871).
    pub fn spelling(&self) -> Spelling {
        match self {
            Origin::Whole(i) => Spelling::At(At::Before(*i)),
            Origin::SplitPart(i) => Spelling::At(At::After(*i)),
            Origin::Teardown(_) => Spelling::Base,
            Origin::Restoration(_) => Spelling::Final,
        }
    }
}

/// The names a step spells by: those in force at a boundary of the logical
/// plan, or those of one side of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Spelling {
    At(At),
    /// An immutable input binding into the shared address chain.
    Input(OperationId),
    Base,
    Final,
}

impl fmt::Display for Spelling {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::At(At::Start) => f.write_str("at the start of the plan"),
            Self::At(At::Before(step)) => write!(f, "before change {step}"),
            Self::At(At::After(step)) => write!(f, "after change {step}"),
            Self::At(At::End) => f.write_str("at the end of the plan"),
            Self::Input(id) => write!(f, "at the input to operation {id}"),
            Self::Base => f.write_str("in the baseline"),
            Self::Final => f.write_str("in the final declarations"),
        }
    }
}

impl Spelling {
    /// The spelling of what the step itself brings into being: after its
    /// own change, where a whole step is spelled before it.
    pub fn produced(self) -> Self {
        match self {
            Spelling::At(At::Before(i)) => Spelling::At(At::After(i)),
            Spelling::At(At::Start | At::End | At::After(_))
            | Spelling::Base
            | Spelling::Final
            | Spelling::Input(_) => self,
        }
    }
}

/// How a module edit reaches the engine, which the dialect decides
/// (`Dialect::rebuilds_modules`): replaced in place, keeping the object, or
/// dropped and created again as a new one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModuleEdits {
    InPlace,
    Rebuilt,
}

/// A uid the plan's own changes or identity files recorded.
///
/// No public constructor: a key holds one only where a change carries it, or
/// where [`Owners`] found the table that owns a part. A check, an index or a
/// row has no uid of its own, and there is no way to give it one here
/// (DEC-1961.1).
///
/// A key's uid can be read:
///
/// ```
/// fn owner(key: &pbps_model::operation::Recorded) -> &pbps_model::Uid {
///     key.uid()
/// }
/// let _: pbps_model::Uid = "t_aaaaaa".parse().unwrap();
/// ```
///
/// and not made up, under the same names:
///
/// ```compile_fail
/// let fabricated: pbps_model::Uid = "t_aaaaaa".parse().unwrap();
/// let _ = pbps_model::operation::Recorded(fabricated);
/// ```
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Recorded(Uid);

impl Recorded {
    pub fn uid(&self) -> &Uid {
        &self.0
    }
}

/// The column a default or a NOT NULL belongs to.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ColumnKey {
    /// A table's own column, by its uid.
    Recorded(Recorded),
    /// A partition's column, which it inherits and holds no uid for: its
    /// table's uid and the column's name (DEC-1581.1).
    Partition { table: Recorded, column: ColumnName },
}

/// A named part of a table. The kind travels with the name because indexes
/// and constraints are separate namespaces (DECISIONS 168).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PartKey {
    /// One per table, and a declaration need not name it.
    PrimaryKey,
    Unique(ObjectLocalName),
    ForeignKey(ObjectLocalName),
    Check(ObjectLocalName),
    /// An exclusion constraint; it owns an index of the same name (#2448).
    Exclusion(ObjectLocalName),
    Policy(String),
    RowSecurity,
    Index(ObjectLocalName),
    /// A SQL Server computed column, added and dropped whole by name.
    Computed(ColumnName),
}

/// The part a comment is on, where it is on a part of a table (#2729).
pub(crate) fn comment_part(target: &crate::CommentTarget) -> Option<PartKey> {
    let (part, name) = target.table_part()?;
    let named = || name.cloned();
    Some(match part {
        crate::Part::PrimaryKey => PartKey::PrimaryKey,
        crate::Part::Unique => PartKey::Unique(named()?),
        crate::Part::ForeignKey => PartKey::ForeignKey(named()?),
        crate::Part::Check => PartKey::Check(named()?),
        crate::Part::Exclusion => PartKey::Exclusion(named()?),
        crate::Part::Index => PartKey::Index(named()?),
        crate::Part::Computed | crate::Part::Policy => return None,
    })
}

impl From<&IndexPart> for PartKey {
    fn from(part: &IndexPart) -> Self {
        match part {
            IndexPart::PrimaryKey => PartKey::PrimaryKey,
            IndexPart::Unique(name) => PartKey::Unique(name.clone()),
            IndexPart::Index(name) => PartKey::Index(name.clone()),
            IndexPart::Exclusion(name) => PartKey::Exclusion(name.clone()),
        }
    }
}

/// Who a permission is held by. `PUBLIC` is not a role this model has
/// (ADR-0010 §5), so it is a grantee of its own rather than a role's name.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Grantee {
    Role(crate::RoleName),
    Public,
}

/// The identity of what an operation acts on, over every identity a
/// [`Change`] carries.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ObjectKey {
    Type(Recorded),
    /// A text search configuration or dictionary, in a namespace of its own (DEC-2728.2).
    Search(Recorded),
    Table(Recorded),
    Column(ColumnKey),
    Role(Recorded),
    /// A package installed by `CREATE EXTENSION` (DEC-2447.6).
    Extension(Recorded),
    /// A column's default or generation expression: the expression object
    /// the engine keeps beside the column, which a plan can take off and put
    /// back while the column stands (DEC-1168.1).
    Default(ColumnKey),
    Module(ModuleId),
    /// The constraint that keeps a column from holding NULL. Its own key
    /// because tightening and relaxing are opposite directions of one
    /// attribute: a relaxation must precede what writes a NULL, a tightening
    /// must follow it, and no single "the column changed" resource orders both
    /// (DEC-1954.2).
    NotNull(ColumnKey),
    Part {
        table: Recorded,
        part: PartKey,
    },
    Row {
        table: Recorded,
        key: RowKey,
    },
    /// The rows of a table, as the tables that reference it see them: the
    /// written side is made by every insert and update, the held side ended by
    /// every delete. Two keys, so that no key is both made and ended, which
    /// would put the first ending before every making. A child's rows wait
    /// for the parent's written side and leave before its held side, and no
    /// value is read (DEC-1968.2).
    Rows {
        table: Recorded,
        side: RowSide,
    },
    /// The order of a table's columns, which a pull writes, `SELECT *`
    /// returns and a positional `INSERT` binds to. Each column added is
    /// appended to it, so two additions to one table are two writes of it,
    /// kept in the plan's order; nothing else reads or writes it, so it orders
    /// nothing else (#2080).
    ColumnOrder(Recorded),
    /// A grantee's permissions on one target, by the names the change
    /// carries: roles and targets of grants are spelled where the grant runs.
    Grant {
        grantee: Grantee,
        target: GrantTarget,
    },
}

/// Which side of a table's rows a [`ObjectKey::Rows`] is.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RowSide {
    Written,
    Held,
    /// Made by the drop of one check, key or index of the table: what the
    /// plan takes away is gone before a row is written, whether or not its
    /// text changed (a rebound check is torn down and put back). One key per
    /// part, so that two drops are not ordered by it.
    Released(PartKey),
}

/// Which instance of an object: the baseline's or the plan's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Incarnation {
    Base,
    Final,
}

/// What an operation's own payload does to one instance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transition {
    /// The step removes the object: the [`Incarnation::Base`] ends.
    Ends,
    /// The step brings the object into being: the [`Incarnation::Final`]
    /// starts.
    Produces,
}

impl Transition {
    pub fn incarnation(self) -> Incarnation {
        match self {
            Transition::Ends => Incarnation::Base,
            Transition::Produces => Incarnation::Final,
        }
    }
}

/// One instance an operation ends or produces.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Definition {
    pub key: ObjectKey,
    pub transition: Transition,
}

/// Why the models could not say who owns what a step names.
#[derive(Debug, Clone, thiserror::Error, PartialEq, Eq)]
pub enum OwnerError {
    /// Neither the plan nor the identity files record anything under the
    /// name: not evidence that nothing is there.
    #[error("no managed object is recorded under `{name}` ({spelling})")]
    Unmanaged { name: String, spelling: Spelling },
    /// A managed name nothing holds at that boundary.
    #[error("nothing holds `{name}` {spelling}")]
    Vacant { name: String, spelling: Spelling },
    #[error("cannot bind {name} {spelling}: {why}")]
    Names {
        name: String,
        spelling: Spelling,
        why: String,
    },
    /// The step's position is outside the logical plan the owners index.
    #[error("the position {spelling} is outside the indexed plan")]
    Outside { spelling: Spelling },
    #[error("rebuild of `{name}` is unavailable: {why}")]
    Rebuild { name: String, why: &'static str },
}

/// Who owns a name a step spells: ownership, which is all the models supply
/// to a step (#1776's step-local rule).
pub trait Owners {
    fn managed_type(&self, name: &crate::TypeRef, spelling: Spelling) -> Result<Uid, OwnerError> {
        Err(OwnerError::Unmanaged {
            name: name.shown().to_string(),
            spelling,
        })
    }

    /// Explicit intermediate inputs use shared slot holders (DEC-2298.9).
    fn address_qualified(&self) -> bool {
        false
    }

    /// Whether `asks` accepts any change the plan holds of the table `table`.
    fn any_change_of(&self, _table: &TableName, _asks: &dyn Fn(&Change) -> bool) -> bool {
        false
    }

    /// The uid of the table a step spells as `name`.
    fn table(&self, name: &TableName, spelling: Spelling) -> Result<Uid, OwnerError>;
    /// The uid of the column a step spells as `column`.
    fn column(&self, column: &ColumnRef, spelling: Spelling) -> Result<Uid, OwnerError>;
    /// The uid of the role a step spells as `name`: a grant names its role
    /// by spelling, and a role can be created or renamed by the same plan
    /// (DEC-1954.1).
    fn role(&self, name: &crate::RoleName, spelling: Spelling) -> Result<Uid, OwnerError>;
}

/// Ownership from the logical plan's own identity history and the two
/// identity files.
///
/// `names` indexes the logical plan, the one [`Origin`]'s positions count:
/// an executable order, which the differ's is, so a name in force at a
/// position is a fact of it (DEC-1851.1). The base and final names come from
/// the identity files and nothing else.
pub struct PlanOwners<'p> {
    names: PlanNames<'p>,
    base: IdsIndex<'p>,
    desired: IdsIndex<'p>,
    rebuild: Option<rebuild::Bindings>,
    by_table: std::sync::OnceLock<BTreeMap<TableName, Vec<&'p Change>>>,
}

impl<'p> PlanOwners<'p> {
    pub fn new(names: PlanNames<'p>, base: &'p IdsFile, desired: &'p IdsFile) -> Self {
        // Indexed once: a plan asks for every step's owners, and a scan of
        // the identity file per question is quadratic (#1870).
        Self {
            names,
            base: base.index(),
            desired: desired.index(),
            rebuild: None,
            by_table: Default::default(),
        }
    }

    fn inside(&self, spelling: Spelling) -> Result<At, OwnerError> {
        let Spelling::At(at) = spelling else {
            unreachable!("only a boundary is looked up in the plan's history")
        };
        let n = self.names.changes().len();
        match at {
            At::Before(i) | At::After(i) if i >= n => Err(OwnerError::Outside { spelling }),
            At::Start | At::End | At::Before(_) | At::After(_) => Ok(at),
        }
    }
}

fn held(holder: Holder<'_>, name: String, spelling: Spelling) -> Result<Uid, OwnerError> {
    match holder {
        Holder::Tracked(uid) => Ok(uid.clone()),
        Holder::Unmanaged => Err(OwnerError::Unmanaged { name, spelling }),
        Holder::Vacant => Err(OwnerError::Vacant { name, spelling }),
    }
}

impl Owners for PlanOwners<'_> {
    fn managed_type(&self, name: &crate::TypeRef, spelling: Spelling) -> Result<Uid, OwnerError> {
        match spelling {
            Spelling::Base | Spelling::Final => {
                let ids = if spelling == Spelling::Base {
                    &self.base
                } else {
                    &self.desired
                };
                ids.type_uid(name)
                    .cloned()
                    .ok_or_else(|| OwnerError::Unmanaged {
                        name: name.shown().to_string(),
                        spelling,
                    })
            }
            Spelling::Input(_) => Err(OwnerError::Outside { spelling }),
            Spelling::At(_) => {
                let at = self.inside(spelling)?;
                let holder = self
                    .names
                    .type_holder(name, at)
                    .map_err(|why| OwnerError::Names {
                        name: name.shown().to_string(),
                        spelling,
                        why: why.to_owned(),
                    })?;
                held(holder, name.shown().to_string(), spelling)
            }
        }
    }

    fn address_qualified(&self) -> bool {
        self.rebuild.is_some()
    }

    fn any_change_of(&self, table: &TableName, asks: &dyn Fn(&Change) -> bool) -> bool {
        // Indexed once, when first asked: every table of a plan may ask.
        let by_table = self.by_table.get_or_init(|| {
            let mut by_table: BTreeMap<_, Vec<_>> = BTreeMap::new();
            for step in self.names.changes() {
                if let Some(table) = step.change.table() {
                    by_table
                        .entry(table.clone())
                        .or_default()
                        .push(&step.change);
                }
            }
            by_table
        });
        (by_table.get(table)).is_some_and(|changes| changes.iter().any(|change| asks(change)))
    }

    fn table(&self, name: &TableName, spelling: Spelling) -> Result<Uid, OwnerError> {
        if self.rebuild.is_some() && matches!(spelling, Spelling::At(_)) {
            self.inside(spelling)?;
        }
        if let Some(bindings) = &self.rebuild
            && let Some(uid) = bindings.table(name, spelling)
        {
            return uid;
        }
        let recorded = |ids: &IdsIndex<'_>| {
            ids.table_uid(name)
                .cloned()
                .ok_or_else(|| OwnerError::Unmanaged {
                    name: name.shown().to_string(),
                    spelling,
                })
        };
        match spelling {
            Spelling::Input(_) => Err(OwnerError::Outside { spelling }),
            Spelling::Base => recorded(&self.base),
            Spelling::Final => recorded(&self.desired),
            Spelling::At(_) => {
                let at = self.inside(spelling)?;
                held(
                    self.names.holder(name, at),
                    name.shown().to_string(),
                    spelling,
                )
            }
        }
    }

    fn column(&self, column: &ColumnRef, spelling: Spelling) -> Result<Uid, OwnerError> {
        if self.rebuild.is_some() && matches!(spelling, Spelling::At(_)) {
            self.inside(spelling)?;
        }
        if let Some(bindings) = &self.rebuild
            && let Some(uid) = bindings.column(column, spelling)
        {
            return uid;
        }
        let recorded = |ids: &IdsIndex<'_>| {
            ids.column_uid(column)
                .cloned()
                .ok_or_else(|| OwnerError::Unmanaged {
                    name: column.shown().to_string(),
                    spelling,
                })
        };
        match spelling {
            Spelling::Input(_) => Err(OwnerError::Outside { spelling }),
            Spelling::Base => recorded(&self.base),
            Spelling::Final => recorded(&self.desired),
            Spelling::At(_) => {
                let at = self.inside(spelling)?;
                held(
                    self.names.column_holder(column, at),
                    column.shown().to_string(),
                    spelling,
                )
            }
        }
    }

    fn role(&self, name: &crate::RoleName, spelling: Spelling) -> Result<Uid, OwnerError> {
        let recorded = |ids: &IdsIndex<'_>| {
            ids.role_uid(name)
                .cloned()
                .ok_or_else(|| OwnerError::Unmanaged {
                    name: name.shown().to_string(),
                    spelling,
                })
        };
        match spelling {
            Spelling::Input(_) => Err(OwnerError::Outside { spelling }),
            Spelling::Base => recorded(&self.base),
            Spelling::Final => recorded(&self.desired),
            Spelling::At(_) => {
                let at = self.inside(spelling)?;
                held(
                    self.names.role_holder(name, at),
                    name.shown().to_string(),
                    spelling,
                )
            }
        }
    }
}

/// One step of a plan, with the change it performs as its whole payload.
///
/// No `Serialize`, deliberately: see the module documentation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Operation {
    id: OperationId,
    origin: Origin,
    step: PlannedChange,
    modules: ModuleEdits,
    addresses: std::sync::Arc<AddressChain>,
}

impl Operation {
    pub fn id(&self) -> OperationId {
        self.id
    }

    /// Borrow logical provenance with a derived, immutable input-name view.
    /// `logical_origin` retains the role-only provenance for audit records.
    pub fn origin(&self) -> OriginView<'_> {
        address::OriginView(self)
    }

    pub fn source(&self) -> Source {
        self.origin.source()
    }

    pub fn role(&self) -> Role {
        self.origin.role()
    }

    /// The change this step performs: its own payload, and the only thing
    /// what it does is read from.
    pub fn change(&self) -> &Change {
        &self.step.change
    }

    /// The engine policy already used by this operation's definitions.
    pub fn module_edits(&self) -> ModuleEdits {
        self.modules
    }

    pub fn planned(&self) -> &PlannedChange {
        &self.step
    }

    /// The object this step acts on.
    pub fn key(&self, owners: &dyn Owners) -> Result<ObjectKey, OwnerError> {
        let input_owners = self.input_owners(owners);
        let owners: &dyn Owners = &input_owners;
        let spelling = self.origin().spelling();
        let table = |name: &TableName| owners.table(name, spelling).map(Recorded);
        let part = |name: &TableName, part: PartKey| {
            Ok(ObjectKey::Part {
                table: table(name)?,
                part,
            })
        };
        let recorded = |uid: &Uid| Recorded(uid.clone());
        let column = |uid: &Uid| ObjectKey::Column(ColumnKey::Recorded(recorded(uid)));
        Ok(match &self.step.change {
            Change::Partition(PartitionChange::RebuildPartitionedTable(r)) => {
                ObjectKey::Table(Recorded(owners.table(&r.table, Spelling::Base)?))
            }
            Change::Index(IndexChange::BuildPartitionedIndex(r)) => ObjectKey::Part {
                table: checked_relation(owners, &r.parent, Spelling::Final)?,
                part: PartKey::from(&r.part()),
            },
            Change::Partition(PartitionChange::CopyTableRows(c)) => {
                ObjectKey::Table(checked_relation(owners, &c.target, Spelling::Final)?)
            }
            Change::Partition(PartitionChange::AnalyzeTableTree(a)) => {
                ObjectKey::Table(checked_relation(owners, &a.parent, Spelling::Final)?)
            }

            Change::TypeValue(TypeValueChange::EnumRebuild {
                step: crate::EnumRebuildStep::Retype { column_uid, .. },
                ..
            }) => column(column_uid),
            Change::TypeValue(TypeValueChange::AddEnumValue { uid, .. })
            | Change::TypeValue(TypeValueChange::AlterDomain { uid, .. })
            | Change::TypeValue(TypeValueChange::RenameEnumValue { uid, .. })
            | Change::TypeValue(TypeValueChange::EnumRebuild { uid, .. })
            | Change::Type(TypeChange::CreateType { uid, .. })
            | Change::Type(TypeChange::DropType { uid, .. })
            | Change::Type(TypeChange::RenameType { uid, .. }) => ObjectKey::Type(recorded(uid)),
            Change::Search(SearchChange::CreateSearch { uid, .. })
            | Change::Search(SearchChange::AlterSearchMapping { uid, .. })
            | Change::Search(SearchChange::AlterSearchDictionary { uid, .. })
            | Change::Search(SearchChange::RenameSearch { uid, .. })
            | Change::Search(SearchChange::DropSearch { uid, .. }) => {
                ObjectKey::Search(recorded(uid))
            }
            Change::Table(TableChange::CreateTable { uid, .. })
            | Change::Table(TableChange::DropTable { uid, .. })
            | Change::Table(TableChange::RebuildTable { uid, .. })
            | Change::Partition(PartitionChange::DetachPartition { uid, .. })
            | Change::Partition(PartitionChange::AttachPartition { uid, .. })
            | Change::Table(TableChange::RenameTable { uid, .. })
            | Change::TableProperty(TablePropertyChange::SetReplicaIdentity { uid, .. })
            | Change::TableProperty(TablePropertyChange::SetStorageParameters { uid, .. })
            | Change::TableProperty(TablePropertyChange::SetTablePersistence { uid, .. }) => {
                ObjectKey::Table(recorded(uid))
            }
            // The declaration's own metadata about its rows: the table's.
            Change::Row(RowChange::SetDataMode { table: name, .. })
            | Change::Row(RowChange::SetEnsureKeys { table: name, .. }) => {
                ObjectKey::Table(table(name)?)
            }
            Change::Column(ColumnChange::AddColumn { uid, .. })
            | Change::Column(ColumnChange::DropColumn { uid, .. })
            | Change::Column(ColumnChange::RenameColumn { uid, .. })
            | Change::Column(ColumnChange::AlterColumnType { uid, .. })
            | Change::Column(ColumnChange::AlterColumnNullability { uid, .. })
            | Change::Column(ColumnChange::AlterColumnNumbering { uid, .. })
            | Change::Column(ColumnChange::SetColumnDeprecated { uid, .. })
            | Change::TableProperty(TablePropertyChange::SetComment {
                target: crate::CommentTarget::Column { uid, .. },
                ..
            }) => column(uid),
            Change::TableProperty(TablePropertyChange::SetComment {
                target: crate::CommentTarget::Table { uid, .. },
                ..
            }) => ObjectKey::Table(recorded(uid)),
            Change::TableProperty(TablePropertyChange::SetComment {
                target:
                    target @ (crate::CommentTarget::Index { uid, .. }
                    | crate::CommentTarget::Constraint { uid, .. }),
                ..
            }) => ObjectKey::Part {
                table: recorded(uid),
                part: comment_part(target).expect("an index or a constraint is a table part"),
            },
            // A domain check has no key of its own: its comment is the domain's.
            Change::TableProperty(TablePropertyChange::SetComment {
                target:
                    crate::CommentTarget::Type { uid, .. }
                    | crate::CommentTarget::DomainConstraint { uid, .. },
                ..
            }) => ObjectKey::Type(recorded(uid)),
            Change::Column(ColumnChange::AlterColumnDefault { uid, .. })
            | Change::Column(ColumnChange::AlterColumnExpression { uid, .. }) => {
                ObjectKey::Default(ColumnKey::Recorded(recorded(uid)))
            }
            Change::Partition(PartitionChange::SetPartitionDefault { uid, column, .. }) => {
                ObjectKey::Default(ColumnKey::Partition {
                    table: recorded(uid),
                    column: column.clone(),
                })
            }
            Change::Partition(PartitionChange::SetPartitionNotNull { uid, column, .. }) => {
                ObjectKey::Column(ColumnKey::Partition {
                    table: recorded(uid),
                    column: column.clone(),
                })
            }
            Change::Column(ColumnChange::AddComputedColumn { table, name, .. })
            | Change::Column(ColumnChange::DropComputedColumn { table, name, .. }) => {
                part(table, PartKey::Computed(name.clone()))?
            }
            Change::Index(IndexChange::SetIndexStorageParameters { table, target, .. }) => {
                part(table, PartKey::from(target))?
            }
            Change::Constraint(ConstraintChange::SetPrimaryKey { table, .. }) => {
                part(table, PartKey::PrimaryKey)?
            }
            Change::Constraint(ConstraintChange::AddUnique { table, name, .. })
            | Change::Constraint(ConstraintChange::DropUnique { table, name }) => {
                part(table, PartKey::Unique(name.clone()))?
            }
            Change::Constraint(ConstraintChange::SetExclusion { table, name, .. }) => {
                part(table, PartKey::Exclusion(name.clone()))?
            }
            Change::Constraint(ConstraintChange::AddForeignKey { table, name, .. })
            | Change::Constraint(ConstraintChange::DropForeignKey { table, name }) => {
                part(table, PartKey::ForeignKey(name.clone()))?
            }
            Change::Policy(PolicyChange::CreatePolicy { table, name, .. })
            | Change::Policy(PolicyChange::DropPolicy { table, name, .. }) => {
                part(table, PartKey::Policy(name.clone()))?
            }
            Change::Policy(PolicyChange::SetRowSecurity { uid, .. }) => ObjectKey::Part {
                table: recorded(uid),
                part: PartKey::RowSecurity,
            },
            Change::Constraint(ConstraintChange::AddCheck { table, name, .. })
            | Change::Constraint(ConstraintChange::DropCheck { table, name }) => {
                part(table, PartKey::Check(name.clone()))?
            }
            Change::Index(IndexChange::AddIndex { table, name, .. })
            | Change::Index(IndexChange::DropIndex { table, name }) => {
                part(table, PartKey::Index(name.clone()))?
            }
            Change::Row(RowChange::InsertRow {
                table: name, key, ..
            })
            | Change::Row(RowChange::UpdateRow {
                table: name, key, ..
            })
            | Change::Row(RowChange::DeleteRow {
                table: name, key, ..
            }) => ObjectKey::Row {
                table: table(name)?,
                key: key.clone(),
            },
            Change::Module(ModuleChange::CreateModule { id, .. })
            | Change::Module(ModuleChange::AlterModule { id, .. })
            | Change::Module(ModuleChange::DropModule { id, .. }) => ObjectKey::Module(id.clone()),
            Change::Role(RoleChange::CreateRole { uid, .. })
            | Change::Role(RoleChange::DropRole { uid, .. })
            | Change::Role(RoleChange::RenameRole { uid, .. }) => ObjectKey::Role(recorded(uid)),
            Change::Extension(ExtensionChange::CreateExtension { uid, .. })
            | Change::Extension(ExtensionChange::DropExtension { uid, .. })
            | Change::Extension(ExtensionChange::UpdateExtension { uid, .. })
            | Change::Extension(ExtensionChange::SetExtensionSchema { uid, .. }) => {
                ObjectKey::Extension(recorded(uid))
            }
            Change::Permission(GrantChange::Grant { role, target, .. })
            | Change::Permission(GrantChange::Revoke { role, target, .. }) => ObjectKey::Grant {
                grantee: Grantee::Role(role.clone()),
                target: target.clone(),
            },
            Change::Permission(GrantChange::PublicExecution { routine, .. }) => ObjectKey::Grant {
                grantee: Grantee::Public,
                target: GrantTarget::Routine(routine.clone()),
            },
        })
    }

    /// The instances this step ends or produces, read from its own payload
    /// alone, in the order it does them.
    ///
    /// The models are not asked what the step does, only who owns what it
    /// names. So a `DropTable` ends the table and says nothing of its
    /// columns and parts, which go with it: what a drop releases is the other
    /// end of the change, the baseline's to say (#1954). And the bare table
    /// the resolver splits off a `CREATE TABLE` produces no check, index or
    /// default, because its payload holds none (#1961).
    pub fn defines(&self, owners: &dyn Owners) -> Result<Vec<Definition>, OwnerError> {
        use Transition::{Ends, Produces};
        let input_owners = self.input_owners(owners);
        let owners: &dyn Owners = &input_owners;
        let spelling = self.origin().spelling();
        let key = || self.key(owners);
        let ends = |key| Definition {
            key,
            transition: Ends,
        };
        let produces = |key| Definition {
            key,
            transition: Produces,
        };
        let exists = |before: bool, after: bool| -> Result<Vec<Definition>, OwnerError> {
            let mut out = Vec::new();
            if before {
                out.push(ends(key()?));
            }
            if after {
                out.push(produces(key()?));
            }
            Ok(out)
        };
        Ok(match &self.step.change {
            Change::Index(IndexChange::BuildPartitionedIndex(_)) => vec![produces(key()?)],
Change::Partition(PartitionChange::RebuildPartitionedTable(_)) | Change::Partition(PartitionChange::CopyTableRows(_)) | Change::Partition(PartitionChange::AnalyzeTableTree(_)) => Vec::new(),
            // What a rebuild leaves different is what its parts make: they
            // produce it, and it stays theirs.
            Change::Table(TableChange::RebuildTable { .. }) => Vec::new(),
            Change::Table(TableChange::CreateTable {
                uid, name, table, ..
            }) => {
                let owner = Recorded(uid.clone());
                // Its columns are named as they are once it stands.
                let at = spelling.produced();
                let column = |c: &ColumnName| -> Result<ColumnKey, OwnerError> {
                    owners
                        .column(&name.column(c), at)
                        .map(|uid| ColumnKey::Recorded(Recorded(uid)))
                };
                let part = |part| {
                    produces(ObjectKey::Part {
                        table: owner.clone(),
                        part,
                    })
                };
                let mut out = vec![produces(ObjectKey::Table(owner.clone()))];
                if table.has_row_security() { out.push(part(PartKey::RowSecurity)); }
                for c in table.columns.keys() {
                    out.push(produces(ObjectKey::Column(column(c)?)));
                }
                for c in table.expression_columns() {
                    let key = if table.columns.contains_key(c) {
                        column(c)?
                    } else {
                        // A partition's own default: it declares no column.
                        ColumnKey::Partition {
                            table: owner.clone(),
                            column: c.to_owned(),
                        }
                    };
                    out.push(produces(ObjectKey::Default(key)));
                }
                if table.primary_key.is_some() {
                    out.push(part(PartKey::PrimaryKey));
                }
                out.extend(table.unique.keys().cloned().map(PartKey::Unique).map(part));
                out.extend(
                    table
                        .exclude
                        .keys()
                        .cloned()
                        .map(PartKey::Exclusion)
                        .map(part),
                );
                out.extend(
                    table
                        .foreign_keys
                        .keys()
                        .cloned()
                        .map(PartKey::ForeignKey)
                        .map(part),
                );
                out.extend(table.checks.keys().cloned().map(PartKey::Check).map(part));
                out.extend(table.indexes.keys().cloned().map(PartKey::Index).map(part));
                out.extend(
                    table
                        .computed
                        .keys()
                        .cloned()
                        .map(PartKey::Computed)
                        .map(part),
                );
                out
            }
            Change::Column(ColumnChange::AddColumn { uid, column, .. }) => {
                let mut out = vec![produces(ObjectKey::Column(ColumnKey::Recorded(Recorded(
                    uid.clone(),
                ))))];
                if column_has_expression(column) {
                    out.push(produces(ObjectKey::Default(ColumnKey::Recorded(Recorded(
                        uid.clone(),
                    )))));
                }
                out
            }
            Change::Type(TypeChange::DropType { .. })
            | Change::Search(SearchChange::DropSearch { .. })
            | Change::Table(TableChange::DropTable { .. })
            | Change::Column(ColumnChange::DropColumn { .. })
            | Change::Column(ColumnChange::DropComputedColumn { .. })
            | Change::Constraint(ConstraintChange::DropUnique { .. })
            | Change::Constraint(ConstraintChange::DropForeignKey { .. })
            | Change::Constraint(ConstraintChange::DropCheck { .. })
            | Change::Policy(PolicyChange::DropPolicy { .. })
            | Change::Index(IndexChange::DropIndex { .. })
            | Change::Row(RowChange::DeleteRow { .. })
            | Change::Module(ModuleChange::DropModule { .. })
            | Change::Extension(ExtensionChange::DropExtension { .. })
            | Change::Role(RoleChange::DropRole { .. }) => exists(true, false)?,
            Change::Type(TypeChange::CreateType { .. })
            | Change::Search(SearchChange::CreateSearch { .. })
            | Change::Column(ColumnChange::AddComputedColumn { .. })
            | Change::Constraint(ConstraintChange::AddUnique { .. })
            | Change::Constraint(ConstraintChange::AddForeignKey { .. })
            | Change::Policy(PolicyChange::CreatePolicy { .. })
            | Change::Constraint(ConstraintChange::AddCheck { .. })
            | Change::Index(IndexChange::AddIndex { .. })
            | Change::Row(RowChange::InsertRow { .. })
            | Change::Module(ModuleChange::CreateModule { .. })
            | Change::Role(RoleChange::CreateRole { .. })
            | Change::Extension(ExtensionChange::CreateExtension { .. }) => exists(false, true)?,
            Change::Constraint(ConstraintChange::SetExclusion { from, to, .. }) => exists(from.is_some(), to.is_some())?,
            Change::Column(ColumnChange::AlterColumnDefault { from, to, .. }) => exists(from.is_some(), to.is_some())?,
            // `SET EXPRESSION` replaces the expression the engine keeps for
            // the column, as a changed default does (DEC-1168.1).
            Change::Column(ColumnChange::AlterColumnExpression { .. }) => exists(true, true)?,
            // Payload alone: a partition with no own default before may
            // still hold its parent's copy, which is the baseline's to say.
            Change::Partition(PartitionChange::SetPartitionDefault {
                from, to, fallback, ..
            }) => exists(from.is_some(), to.is_some() || fallback.is_some())?,
            Change::Constraint(ConstraintChange::SetPrimaryKey { from, to, .. }) => exists(from.is_some(), to.is_some())?,
            Change::Module(ModuleChange::AlterModule { .. }) => match self.modules {
                ModuleEdits::Rebuilt => exists(true, true)?,
                ModuleEdits::InPlace => Vec::new(),
            },
            // Renames move an address, and the rest rewrite the instance that
            // stands: neither starts or ends one.
            Change::TypeValue(TypeValueChange::AddEnumValue { .. })
            | Change::TypeValue(TypeValueChange::AlterDomain { .. })
            | Change::TypeValue(TypeValueChange::RenameEnumValue { .. })
            | Change::TypeValue(TypeValueChange::EnumRebuild { .. })
            | Change::Type(TypeChange::RenameType { .. })
            | Change::Search(SearchChange::RenameSearch { .. })
            // A text search object altered in place stands before and after it.
            | Change::Search(SearchChange::AlterSearchMapping { .. })
            | Change::Search(SearchChange::AlterSearchDictionary { .. })
            // A package updated in place stands before and after it.
            | Change::Extension(ExtensionChange::UpdateExtension { .. })
            | Change::Extension(ExtensionChange::SetExtensionSchema { .. })
            | Change::Partition(PartitionChange::DetachPartition { .. })
            | Change::Partition(PartitionChange::AttachPartition { .. })
            | Change::Table(TableChange::RenameTable { .. })
            | Change::Column(ColumnChange::RenameColumn { .. })
            | Change::Column(ColumnChange::AlterColumnType { .. })
            | Change::Column(ColumnChange::AlterColumnNullability { .. })
            // An identity's or a `serial`'s sequence is the engine's, not
            // an instance the declaration holds (#1889).
            | Change::Column(ColumnChange::AlterColumnNumbering { .. })
            | Change::Column(ColumnChange::SetColumnDeprecated { .. })
            // A comment is an attribute of an object that stands: it starts and
            // ends nothing (DEC-2729.1).
            | Change::TableProperty(TablePropertyChange::SetComment { .. })
            | Change::Policy(PolicyChange::SetRowSecurity { .. })
            | Change::TableProperty(TablePropertyChange::SetReplicaIdentity { .. })
            | Change::TableProperty(TablePropertyChange::SetStorageParameters { .. })
            | Change::TableProperty(TablePropertyChange::SetTablePersistence { .. })
            | Change::Partition(PartitionChange::SetPartitionNotNull { .. })
            | Change::Index(IndexChange::SetIndexStorageParameters { .. })
            | Change::Row(RowChange::UpdateRow { .. })
            | Change::Row(RowChange::SetDataMode { .. })
            | Change::Row(RowChange::SetEnsureKeys { .. })
            | Change::Role(RoleChange::RenameRole { .. })
            | Change::Permission(GrantChange::Grant { .. })
            | Change::Permission(GrantChange::Revoke { .. })
            | Change::Permission(GrantChange::PublicExecution { .. }) => Vec::new(),
        })
    }
}

/// Whether an added column brings an expression object with it: a default or
/// a generation expression. An identity's or a `serial`'s is the engine's,
/// not one the declaration holds (#1631).
fn column_has_expression(column: &crate::Column) -> bool {
    match column.value_source {
        crate::ValueSource::Default(_) | crate::ValueSource::Generated(_) => true,
        crate::ValueSource::None
        | crate::ValueSource::Identity(_)
        | crate::ValueSource::Sequence(_) => false,
    }
}

/// A plan's reservation ledger survives removal, holding and permutation.
/// Sources and parts are never recovered from only the currently visible list.
#[derive(Debug, Clone, Default)]
pub struct IdAllocator {
    sources: BTreeMap<Source, (u32, u32)>,
    next: u32,
    modules: Option<ModuleEdits>,
}
impl IdAllocator {
    pub fn logical(count: usize) -> Self {
        Self {
            next: u32::try_from(count).expect("logical source count fits operation IDs"),
            ..Self::default()
        }
    }
    pub fn reserve(&mut self, operations: &Operations) {
        for op in operations.iter() {
            self.modules.get_or_insert(op.modules);
            self.next = self.next.max(
                op.id
                    .source
                    .checked_add(1)
                    .expect("operation source space exhausted"),
            );
            let part = op
                .id
                .part
                .checked_add(1)
                .expect("operation part space exhausted");
            let slot = self.sources.entry(op.source()).or_insert((op.id.source, 0));
            assert_eq!(
                slot.0, op.id.source,
                "one logical source retains its allocated identity"
            );
            slot.1 = slot.1.max(part);
        }
    }
    pub fn allocate(
        &mut self,
        steps: impl IntoIterator<Item = (Origin, PlannedChange)>,
        modules: ModuleEdits,
    ) -> Operations {
        let modules = *self.modules.get_or_insert(modules);
        let addresses = std::sync::Arc::default();
        Operations::from_operations(steps.into_iter().map(|(origin, step)| {
            let slot = self.sources.entry(origin.source()).or_insert_with(|| {
                let source = self.next;
                self.next = self
                    .next
                    .checked_add(1)
                    .expect("operation source space exhausted");
                (source, 0)
            });
            let id = OperationId {
                source: slot.0,
                part: slot.1,
            };
            slot.1 = slot
                .1
                .checked_add(1)
                .expect("operation part space exhausted");
            Operation {
                id,
                origin,
                step,
                modules,
                addresses: std::sync::Arc::clone(&addresses),
            }
        }))
    }
}

/// A plan's operations, in the order given.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Operations {
    operations: Vec<Operation>,
}

impl Operations {
    /// A plan nothing expanded: one whole operation per change.
    pub fn of_plan(changes: &[PlannedChange], modules: ModuleEdits) -> Self {
        Self::expanded(
            changes.len(),
            changes
                .iter()
                .enumerate()
                .map(|(i, p)| (Origin::Whole(i), p.clone())),
            modules,
        )
    }

    /// What an expansion produced from a logical plan of `logical` changes:
    /// each step with where it came from.
    ///
    /// Ids are assigned here, from the origins alone, so equal input gives
    /// equal ids. A change's number is its position; a rebinding's is
    /// counted after every change, in the order of its surface. A part is
    /// counted in the order the steps are given.
    pub fn expanded(
        logical: usize,
        steps: impl IntoIterator<Item = (Origin, PlannedChange)>,
        modules: ModuleEdits,
    ) -> Self {
        let steps: Vec<(Origin, PlannedChange)> = steps.into_iter().collect();
        let rebindings: BTreeMap<&Surface, u32> = {
            let mut surfaces: Vec<&Surface> = steps
                .iter()
                .filter_map(|(origin, _)| match origin {
                    Origin::Teardown(Source::Rebinding(s))
                    | Origin::Restoration(Source::Rebinding(s)) => Some(s),
                    Origin::Whole(_)
                    | Origin::SplitPart(_)
                    | Origin::Teardown(Source::Change(_))
                    | Origin::Restoration(Source::Change(_)) => None,
                })
                .collect();
            surfaces.sort();
            surfaces.dedup();
            surfaces
                .into_iter()
                .zip(0u32..)
                .map(|(s, n)| (s, number(logical) + n))
                .collect()
        };
        let mut parts: BTreeMap<u32, u32> = BTreeMap::new();
        let addresses = std::sync::Arc::default();
        let operations = steps
            .iter()
            .map(|(origin, step)| {
                let source = match origin {
                    Origin::Whole(i)
                    | Origin::SplitPart(i)
                    | Origin::Teardown(Source::Change(i))
                    | Origin::Restoration(Source::Change(i)) => number(*i),
                    Origin::Teardown(Source::Rebinding(s))
                    | Origin::Restoration(Source::Rebinding(s)) => rebindings[s],
                };
                let part = parts.entry(source).or_insert(0);
                let id = OperationId {
                    source,
                    part: *part,
                };
                *part += 1;
                Operation {
                    id,
                    origin: origin.clone(),
                    step: step.clone(),
                    modules,
                    addresses: std::sync::Arc::clone(&addresses),
                }
            })
            .collect();
        Self { operations }
    }

    /// Collects draft operations without conferring ordering or emission
    /// authority. The order layer owns permutation and its certificate.
    pub fn from_operations(operations: impl IntoIterator<Item = Operation>) -> Self {
        Self {
            operations: operations.into_iter().collect(),
        }
    }

    /// Refresh an observation's payload at the same positions, retaining its
    /// immutable identities. This grants no execution authority; only order
    /// can attach the collection to a completed plan (DEC-1959.5).
    pub fn with_steps(&self, steps: &[PlannedChange]) -> Self {
        assert_eq!(self.operations.len(), steps.len());
        Self::from_operations(self.operations.iter().zip(steps).map(|(old, step)| {
            let mut operation = old.clone();
            operation.step = step.clone();
            operation
        }))
    }

    /// Detached observations may extend this visible snapshot. Planning uses
    /// its persistent IdAllocator so temporarily held events remain reserved.
    pub fn additional(
        &self,
        steps: impl IntoIterator<Item = (Origin, PlannedChange)>,
        modules: ModuleEdits,
    ) -> Self {
        let mut allocator = IdAllocator::default();
        allocator.reserve(self);
        allocator.allocate(steps, modules)
    }

    /// The same operations, keeping their ids, in the order `sequence` gives.
    /// Retained only as the model's frozen unit-test oracle.
    ///
    /// # Panics
    ///
    /// When `sequence` is not a permutation of the positions.
    #[cfg(test)]
    pub fn reordered(&self, sequence: &[usize]) -> Self {
        let mut seen = vec![false; self.operations.len()];
        assert_eq!(sequence.len(), seen.len(), "not a permutation");
        let operations = sequence
            .iter()
            .map(|&i| {
                assert!(!std::mem::replace(&mut seen[i], true), "not a permutation");
                self.operations[i].clone()
            })
            .collect();
        Self { operations }
    }

    pub fn as_slice(&self) -> &[Operation] {
        &self.operations
    }

    pub fn iter(&self) -> std::slice::Iter<'_, Operation> {
        self.operations.iter()
    }

    pub fn len(&self) -> usize {
        self.operations.len()
    }

    pub fn is_empty(&self) -> bool {
        self.operations.is_empty()
    }
}

impl<'a> IntoIterator for &'a Operations {
    type Item = &'a Operation;
    type IntoIter = std::slice::Iter<'a, Operation>;
    fn into_iter(self) -> Self::IntoIter {
        self.operations.iter()
    }
}

fn number(i: usize) -> u32 {
    u32::try_from(i).expect("a plan has fewer than 2^32 changes")
}

/// Which instance of a key stands at a boundary of an ordered plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InForce {
    /// No operation of the plan starts or ends an instance of the key, so
    /// whether one stands is the baseline's to say, not this replay's.
    Untouched,
    Base,
    /// The baseline's instance has ended and the plan's has not started, or
    /// the plan's has not started on a key the baseline did not hold.
    Absent,
    Final,
}

/// Why a replay refused a plan.
#[derive(Debug, Clone, thiserror::Error, PartialEq, Eq)]
pub enum ReplayError {
    #[error("operation {operation}: {error}")]
    Owner {
        operation: OperationId,
        error: OwnerError,
    },
    /// A key whose instances would be more than the baseline's and the
    /// plan's: a second removal, a second creation, or a removal of what the
    /// plan created. Each reads one instance as another.
    #[error("{key:?} would have a third instance: operation {at} after {earlier:?}")]
    Third {
        // Boxed: the key is most of the error, and every replay returns one.
        key: Box<ObjectKey>,
        earlier: Vec<OperationId>,
        at: OperationId,
    },
}

#[derive(Debug, Clone, Default)]
struct KeySpan {
    ends: Option<(usize, OperationId)>,
    produces: Option<(usize, OperationId)>,
}

/// The instances of every key an ordered plan starts or ends, replayed from
/// each operation's own payload.
#[derive(Debug, Clone, Default)]
pub struct Incarnations {
    keys: BTreeMap<ObjectKey, KeySpan>,
}

impl Incarnations {
    /// Replays `operations` in the order given, which has to be one the plan
    /// runs in: a position here is a boundary of execution.
    pub fn replay(operations: &[Operation], owners: &dyn Owners) -> Result<Self, ReplayError> {
        let mut keys: BTreeMap<ObjectKey, KeySpan> = BTreeMap::new();
        for (position, operation) in operations.iter().enumerate() {
            let defined = operation
                .defines(owners)
                .map_err(|error| ReplayError::Owner {
                    operation: operation.id,
                    error,
                })?;
            for Definition { key, transition } in defined {
                let life = keys.entry(key.clone()).or_default();
                let earlier: Vec<OperationId> = life
                    .ends
                    .iter()
                    .chain(&life.produces)
                    .map(|(_, id)| *id)
                    .collect();
                let slot = match transition {
                    // Ending after the plan's own instance started would end
                    // that one, not the baseline's.
                    Transition::Ends if life.ends.is_none() && life.produces.is_none() => {
                        &mut life.ends
                    }
                    Transition::Produces if life.produces.is_none() => &mut life.produces,
                    Transition::Ends | Transition::Produces => {
                        return Err(ReplayError::Third {
                            key: Box::new(key),
                            earlier,
                            at: operation.id,
                        });
                    }
                };
                *slot = Some((position, operation.id));
            }
        }
        Ok(Self { keys })
    }

    /// Which instance of `key` stands just before the operation at
    /// `position` runs; `position` equal to the plan's length is its end.
    pub fn in_force(&self, key: &ObjectKey, position: usize) -> InForce {
        let Some(life) = self.keys.get(key) else {
            return InForce::Untouched;
        };
        match (life.ends, life.produces) {
            (_, Some((p, _))) if position > p => InForce::Final,
            (Some((e, _)), _) if position <= e => InForce::Base,
            (Some(_), _) | (None, Some(_)) => InForce::Absent,
            (None, None) => InForce::Untouched,
        }
    }
}

mod slots;
pub use slots::{
    Address, NameKind, Named, Names, baseline_names, names, table_reference, trigger_table,
};

mod effects;
mod lifetime;
mod lineage;
pub use lifetime::{
    Binding, BindingRead, BindingReadError, Facet, Lifetime, OpeningBindingRead, OpeningBindings,
    Version,
};
pub use lineage::{End, Family, Lineage, Physical, Standing};
mod stored;
pub use stored::{MembershipCatalog, StoredColumn};
pub mod symbolic;
pub use effects::{
    BaseTable, BoundInput, Captured, Effects, ForeignKeyBinding, Requirement, Resource, Snapshot,
    base_table_named, baseline_bindings, baseline_keys, column_key, column_types, expression_key,
    final_table, holds_unknown, module_key, table_key,
};

#[cfg(test)]
mod tests;

mod rebuild;

fn checked_relation(
    owners: &dyn Owners,
    relation: &crate::RebuildRelation,
    spelling: Spelling,
) -> Result<Recorded, OwnerError> {
    let uid = owners.table(&relation.name, spelling)?;
    if uid != relation.uid {
        return Err(OwnerError::Rebuild {
            name: relation.name.shown().to_string(),
            why: "address does not hold the recorded UID",
        });
    }
    Ok(Recorded(uid))
}

mod address;
pub use address::{AddressChain, InputOwners, OriginView, base_table, effects};
