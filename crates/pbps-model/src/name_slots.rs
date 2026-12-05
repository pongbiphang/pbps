//! Every place a declaration refers to a table, a column or a role, walked once.
//!
//! A rename has to reach all of them, and the compiler is what keeps that true:
//! each struct below is destructured without `..` and each enum matched without
//! `_`, so a new field or variant does not build until someone says here whether
//! it names something. A list of places kept by hand would go stale in silence.
//!
//! The walk decides nothing. A [`Follow`] answers, for each name, what it should
//! now be: the plan's renames ([`crate::Renames::apply`]), or the declarations'
//! own state after the user renamed a key.
//!
//! What is deliberately not a name here: constraint and index names, a view's
//! indexes (they name the view's output columns), `clustered`,
//! `replica_identity`, `part_descriptions` keys, a sequence's name, and every
//! piece of SQL text. pbps does not parse SQL, so it does not rewrite it.

use crate::object_ref::{ObjectDeps, ObjectRef, Root, Selector};
use crate::schema::{
    ExclusionConstraint, ExclusionKey, ForeignKey, Index, IndexColumn, IndexKey, PartitionBy,
    PartitionOf, PolicyRoles, PrimaryKey, RowPolicy, SystemTime, SystemVersioning, Table,
    UniqueConstraint,
};
use crate::{
    ColumnName, ColumnRef, GrantTarget, Intent, ModuleId, Role, RoleName, Schema, TableName,
};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// Where a name sits, for saying which places a rewrite touched.
///
/// The words are the declaration file's own keys, so the reader can find the
/// place without knowing the model.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slot<'a> {
    PrimaryKey,
    Unique(&'a str),
    ForeignKey(&'a str),
    References(&'a str),
    Index(&'a str),
    Include(&'a str),
    Exclusion(&'a str),
    PartitionBy,
    PartitionOf,
    PartitionColumns,
    Period,
    History,
    Data,
    Policy(&'a str),
    DependsOn,
    TriggerOn,
    Grants,
}

impl fmt::Display for Slot<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // A constraint name is the user's text, so it is escaped like any
        // other identifier a message repeats.
        let named = |f: &mut fmt::Formatter<'_>, key: &str, name: &str, tail: &str| {
            write!(f, "{key}.{}{tail}", crate::escape::Escaped(name))
        };
        match *self {
            Slot::PrimaryKey => f.write_str("primary_key"),
            Slot::Unique(name) => named(f, "unique", name, ""),
            Slot::ForeignKey(name) => named(f, "foreign_keys", name, ".columns"),
            Slot::References(name) => named(f, "foreign_keys", name, ".references"),
            Slot::Index(name) => named(f, "indexes", name, ""),
            Slot::Include(name) => named(f, "indexes", name, ".include"),
            Slot::Exclusion(name) => named(f, "exclude", name, ""),
            Slot::PartitionBy => f.write_str("partition_by"),
            Slot::PartitionOf => f.write_str("partitions"),
            Slot::PartitionColumns => f.write_str("partitions.columns"),
            Slot::Period => f.write_str("system_time.period"),
            Slot::History => f.write_str("system_time.versioning.history"),
            Slot::Data => f.write_str("data.rows"),
            Slot::Policy(name) => named(f, "row_policies", name, ".to"),
            Slot::DependsOn => f.write_str("depends_on"),
            Slot::TriggerOn => f.write_str("on"),
            Slot::Grants => f.write_str("grants"),
        }
    }
}

/// The places one map entry's rewrite would touch, not yet recorded.
#[derive(Debug, Default)]
pub struct Held(Vec<(Root, String)>);

/// What each name should now be. `None` leaves it as written.
pub trait Follow {
    fn table(&mut self, at: Slot<'_>, name: &TableName) -> Option<TableName>;

    /// `table` is the spelling the walk found, before [`Follow::table`] was
    /// asked about it: a column is looked up by the pair the file wrote.
    fn column(&mut self, at: Slot<'_>, table: &TableName, name: &ColumnName) -> Option<ColumnName>;

    fn role(&mut self, at: Slot<'_>, name: &RoleName) -> Option<RoleName>;

    /// Whether two entries keyed by column may become one. A plan's carry says
    /// yes: there the plan is dropping one of the two columns.
    fn joins(&self) -> bool {
        true
    }

    /// The answers from here to [`Follow::release`] belong to one map entry,
    /// which may yet be left as written.
    fn hold(&mut self) {}

    /// What the answers since [`Follow::hold`] would record.
    fn release(&mut self) -> Held {
        Held::default()
    }

    /// Records a released entry: `left` where it stays as written because it
    /// would have met another.
    fn settle(&mut self, _entry: Held, _left: bool) {}
}

/// Which of a table's slots to walk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Set {
    /// Only what the engine itself carries through `ALTER ... RENAME`. A diff
    /// reads the old side through the plan's renames with this set; anything
    /// more would hide a change the engine will not make.
    Carried,
    /// Every slot, for rewriting what the user declared.
    Declared,
}

fn column<F: Follow>(f: &mut F, at: Slot<'_>, table: &TableName, name: &mut ColumnName) {
    if let Some(new) = f.column(at, table, name) {
        *name = new;
    }
}

fn columns<F: Follow>(f: &mut F, at: Slot<'_>, table: &TableName, names: &mut [ColumnName]) {
    for name in names {
        column(f, at, table, name);
    }
}

/// Rewrites the names in a map's keys: the one place two entries meeting under
/// one key is answered. Unless they may join, an entry whose new key the map
/// already holds, or another entry also wants, stays as written.
///
/// Every entry is asked about before any is settled, so neither the outcome nor
/// the record of it depends on their order.
fn rekey<F: Follow, K: Ord + Clone, V>(
    f: &mut F,
    map: &mut BTreeMap<K, V>,
    joins: bool,
    mut walk: impl FnMut(&mut F, &mut K),
) {
    let taken: BTreeSet<K> = map.keys().cloned().collect();
    let mut wanted: BTreeMap<K, usize> = BTreeMap::new();
    let moved: Vec<(K, K, Held, V)> = std::mem::take(map)
        .into_iter()
        .map(|(old, value)| {
            let mut new = old.clone();
            f.hold();
            walk(f, &mut new);
            if new != old {
                *wanted.entry(new.clone()).or_default() += 1;
            }
            (old, new, f.release(), value)
        })
        .collect();
    for (old, new, held, value) in moved {
        let left = !joins && old != new && (taken.contains(&new) || wanted[&new] > 1);
        f.settle(held, left);
        map.insert(if left { old } else { new }, value);
    }
}

fn rekey_columns<F: Follow, V>(
    f: &mut F,
    at: Slot<'_>,
    table: &TableName,
    map: &mut BTreeMap<ColumnName, V>,
) {
    let joins = f.joins();
    rekey(f, map, joins, |f, name| column(f, at, table, name));
}

fn table_name<F: Follow>(f: &mut F, at: Slot<'_>, name: &mut TableName) {
    if let Some(new) = f.table(at, name) {
        *name = new;
    }
}

fn keys<F: Follow>(f: &mut F, at: Slot<'_>, table: &TableName, key: &mut IndexColumn) {
    let IndexColumn {
        key,
        descending: _,
        opclass: _,
        collation: _,
        opclass_parameters: _,
    } = key;
    match key {
        IndexKey::Column(name) => column(f, at, table, name),
        // SQL text: left as written (DEC-1169.2).
        IndexKey::Expression(_) => {}
    }
}

/// Walks the names one table's declaration holds.
///
/// `name` is the table's name **as `table` spells its references**: the old one
/// where the caller is reading a base through renames. A partition's columns are
/// its parent's, so they are looked up under the parent's name.
pub fn table_slots<F: Follow>(name: &TableName, table: &mut Table, set: Set, f: &mut F) {
    let parent = table.partition_of.as_ref().map(|of| of.parent.clone());
    let name = parent.as_ref().unwrap_or(name);
    let Table {
        description: _,
        part_descriptions: _,
        // The declaration's own keys: a rename of one is the user's edit (or
        // the command's), never a reference to follow.
        columns: _,
        computed: _,
        filegroup: _,
        primary_key,
        unique,
        foreign_keys,
        // SQL text.
        checks: _,
        indexes,
        exclude,
        // Index names, not column names.
        clustered: _,
        replica_identity: _,
        storage_parameters: _,
        unlogged: _,
        row_security: _,
        row_policies,
        system_time,
        partition_by,
        partition_of,
        data,
    } = table;

    if let Some(PrimaryKey {
        name: _,
        columns: key,
        storage_parameters: _,
        filegroup: _,
    }) = primary_key
    {
        columns(f, Slot::PrimaryKey, name, key);
    }
    for (constraint, unique) in unique {
        let UniqueConstraint {
            columns: key,
            storage_parameters: _,
            filegroup: _,
        } = unique;
        columns(f, Slot::Unique(constraint.raw()), name, key);
    }
    for (constraint, index) in indexes {
        let Index {
            columns: key,
            include,
            unique: _,
            // SQL text.
            filter: _,
            method: _,
            storage_parameters: _,
            filegroup: _,
        } = index;
        for part in key {
            keys(f, Slot::Index(constraint.raw()), name, part);
        }
        columns(f, Slot::Include(constraint.raw()), name, include);
    }
    for (constraint, exclusion) in exclude {
        let ExclusionConstraint {
            method: _,
            keys: key,
            include,
            filter: _,
            storage_parameters: _,
            timing: _,
        } = exclusion;
        for part in key {
            let ExclusionKey { key, operator: _ } = part;
            keys(f, Slot::Exclusion(constraint.raw()), name, key);
        }
        columns(f, Slot::Exclusion(constraint.raw()), name, include);
    }
    for (constraint, foreign) in foreign_keys {
        let ForeignKey {
            columns: key,
            references_table,
            references_columns,
            on_delete: _,
            on_update: _,
        } = foreign;
        columns(f, Slot::ForeignKey(constraint.raw()), name, key);
        // The referenced columns belong to the referenced table, so they are
        // asked about under its spelling as written, before it moves.
        columns(
            f,
            Slot::References(constraint.raw()),
            references_table,
            references_columns,
        );
        table_name(f, Slot::References(constraint.raw()), references_table);
    }
    // A parent's key and a partition's own columns are its parent's columns,
    // which the engine renames in both (measured on 16 and 18, #1687).
    if let Some(PartitionBy {
        strategy: _,
        columns: key,
        external: _,
    }) = partition_by
    {
        columns(f, Slot::PartitionBy, name, key);
    }
    if let Some(PartitionOf {
        parent,
        bound: _,
        columns: own,
    }) = partition_of
    {
        rekey_columns(f, Slot::PartitionColumns, name, own);
        // A partition follows its parent through a rename (measured on 16 and
        // 18, #1690). Last: its columns are looked up under the name it was
        // read with, as every column is.
        table_name(f, Slot::PartitionOf, parent);
    }

    match set {
        Set::Carried => return,
        Set::Declared => {}
    }

    if let Some(SystemTime {
        start,
        end,
        hidden: _,
        versioning,
    }) = system_time
    {
        column(f, Slot::Period, name, start);
        column(f, Slot::Period, name, end);
        if let Some(SystemVersioning {
            history,
            retention: _,
        }) = versioning
        {
            table_name(f, Slot::History, history);
        }
    }
    for (policy, declared) in row_policies {
        let RowPolicy {
            command: _,
            restrictive: _,
            to,
            // SQL text.
            using: _,
            with_check: _,
        } = declared;
        match to {
            PolicyRoles::Public => {}
            PolicyRoles::Roles(roles) => role_set(f, Slot::Policy(policy), roles),
        }
    }
    if let Some(data) = data {
        let crate::TableData { mode: _, rows } = data;
        // A row's key is a primary key value, not a name; its cells are keyed
        // by column.
        for row in rows.values_mut() {
            let crate::Row(cells) = row;
            rekey_columns(f, Slot::Data, name, cells);
        }
    }
}

/// A set of names: two that meet were naming one role twice, and a set holds
/// nothing but the names, so nothing is lost. The same holds of a `depends_on:`
/// target set.
fn role_set<F: Follow>(f: &mut F, at: Slot<'_>, roles: &mut BTreeSet<RoleName>) {
    *roles = std::mem::take(roles)
        .into_iter()
        .map(|role| f.role(at, &role).unwrap_or(role))
        .collect();
}

/// A trigger's identity holds the table or view it is on.
///
/// Whether that may be rewritten alone is the engine's answer: where the
/// definition text names the table too, the two change together, by hand.
pub fn module_slots<F: Follow>(id: &mut ModuleId, f: &mut F) {
    match id {
        ModuleId::Trigger { on, name: _ } => table_name(f, Slot::TriggerOn, on),
        // A module's own name is not renamed by these commands, and a routine's
        // argument types are SQL text.
        ModuleId::Named(_) | ModuleId::Routine(_) => {}
    }
}

/// Walks a role's grant targets. The role's own name is its declaration's key.
pub fn role_slots<F: Follow>(role: &mut Role, f: &mut F) {
    let Role {
        description: _,
        grants,
    } = role;
    // Never joined: a target's permissions are its own, and two targets
    // meeting would hand one object the other's.
    rekey(f, grants, false, |f, target| match target {
        // A relation or a module, which share one name type. A module's name
        // is never in the rename set, so it is left.
        GrantTarget::Object(object) => table_name(f, Slot::Grants, object),
        GrantTarget::Sequence(ColumnRef { table, name }) => {
            column(f, Slot::Grants, table, name);
            table_name(f, Slot::Grants, table);
        }
        // Argument types are SQL text, and a schema is not renamed here.
        GrantTarget::Routine(_) | GrantTarget::Schema(_) => {}
    });
}

/// Walks every `depends_on:` owner and target.
///
/// `triggers` is the engine's answer for [`module_slots`]: where a trigger's
/// identity stays as written, so does every reference to it.
pub fn dependency_slots<F: Follow>(deps: &mut ObjectDeps, triggers: bool, f: &mut F) {
    let ObjectDeps(entries) = deps;
    for (owner, targets) in entries {
        reference_slots(owner, triggers, f);
        *targets = std::mem::take(targets)
            .into_iter()
            .map(|mut target| {
                reference_slots(&mut target, triggers, f);
                target
            })
            .collect();
    }
}

fn reference_slots<F: Follow>(reference: &mut ObjectRef, triggers: bool, f: &mut F) {
    let ObjectRef { root, part } = reference;
    match part {
        // A selector names a constraint, index or computed column by its own
        // name, none of which these renames change.
        Selector::Whole
        | Selector::Default
        | Selector::Generation
        | Selector::Sequence
        | Selector::NotNull
        | Selector::Part(_) => {}
    }
    match root {
        Root::Table(table) => table_name(f, Slot::DependsOn, table),
        Root::Column(ColumnRef { table, name }) => {
            column(f, Slot::DependsOn, table, name);
            table_name(f, Slot::DependsOn, table);
        }
        Root::Module(id) => {
            if triggers {
                // The same walk as the module's own file, under this slot.
                match id {
                    ModuleId::Trigger { on, name: _ } => table_name(f, Slot::DependsOn, on),
                    ModuleId::Named(_) | ModuleId::Routine(_) => {}
                }
            }
        }
        Root::Role(role) => {
            if let Some(new) = f.role(Slot::DependsOn, role) {
                *role = new;
            }
        }
        // Types are renamed by `intent --rename-type`, which carries nothing.
        Root::Type(_) => {}
    }
}

/// The renames a command was given, applied only to names the declarations no
/// longer hold.
///
/// A name is rewritten when it dangles. One the declarations still hold may
/// mean the new object that took it (a swap, a computed column of that name),
/// so it is left and reported instead. A name that dangles without a rename for
/// it is not touched either: nothing says what it should become.
#[derive(Debug)]
pub struct Dangling<'a> {
    declared: &'a Schema,
    tables: BTreeMap<&'a TableName, &'a TableName>,
    /// Keyed by the table's name as the intent spells it, which for a column
    /// renamed along with its table is the new one.
    columns: BTreeMap<(&'a TableName, &'a ColumnName), &'a ColumnName>,
    roles: BTreeMap<&'a RoleName, &'a RoleName>,
    /// Every place rewritten, as the old name and where it sat.
    pub rewritten: BTreeSet<(Root, String)>,
    /// Every place left holding an old name that is declared again.
    pub kept: BTreeSet<(Root, String)>,
    /// Every place left because its new name is taken beside it.
    pub clashed: BTreeSet<(Root, String)>,
    /// The map entry being asked about, if one is.
    held: Option<Vec<(Root, String)>>,
}

impl<'a> Dangling<'a> {
    /// `declared` is the project as the files now say it, and `intents` the
    /// renames given now. Other intents rename nothing a declaration refers
    /// to by these three kinds of name.
    pub fn new(declared: &'a Schema, intents: &'a [Intent]) -> Self {
        let mut out = Self {
            declared,
            tables: BTreeMap::new(),
            columns: BTreeMap::new(),
            roles: BTreeMap::new(),
            rewritten: BTreeSet::new(),
            kept: BTreeSet::new(),
            clashed: BTreeSet::new(),
            held: None,
        };
        for intent in intents {
            match intent {
                Intent::RenameTable { from, to } => {
                    out.tables.insert(from, to);
                }
                Intent::RenameColumn { table, from, to } => {
                    out.columns.insert((table, from), to);
                }
                Intent::RenameRole { from, to } => {
                    out.roles.insert(from, to);
                }
                Intent::RenameType { .. }
                | Intent::RenameSearch { .. }
                | Intent::DropType { .. }
                | Intent::DropTable { .. }
                | Intent::DropColumn { .. }
                | Intent::DropRole { .. }
                | Intent::DropExtension { .. }
                | Intent::DropSearch { .. }
                | Intent::DropExclusion { .. }
                | Intent::MoveRows { .. } => {}
            }
        }
        out
    }

    /// The name a reference to `name` should now be, if the table it meant is
    /// gone and a rename says where it went. Records nothing.
    fn moved_table(&self, name: &TableName) -> Option<&'a TableName> {
        self.tables
            .get(name)
            .copied()
            .filter(|_| !self.holds_table(name))
    }

    /// Whether some declaration is still referred to by this name.
    fn holds_table(&self, name: &TableName) -> bool {
        self.declared.tables.contains_key(name)
            || self.declared.sequences.contains_key(name)
            || self
                .declared
                .modules
                .keys()
                .any(|id| id.referenced_name().as_ref() == Some(name))
    }

    /// The table whose columns `table`'s are: itself, or the root of its
    /// partition tree, which is what a column rename names. The table, and
    /// each parent on the way up, is taken where the renames say it went.
    fn column_owner<'t>(&'t self, table: &'t TableName) -> &'t TableName {
        let now = self.moved_table(table).unwrap_or(table);
        crate::partitions::ancestor_chain_through(now, &self.declared.tables, |parent| {
            self.moved_table(parent)
        })
        .and_then(|chain| chain.last().map(|(root, _)| *root))
        .unwrap_or(now)
    }

    fn rewrote(&mut self, place: (Root, String)) {
        match &mut self.held {
            Some(held) => held.push(place),
            None => {
                self.rewritten.insert(place);
            }
        }
    }

    /// A computed column holds its name as much as a stored one does.
    fn holds_column(&self, table: &TableName, name: &ColumnName) -> bool {
        self.declared
            .tables
            .get(table)
            .is_some_and(|t| t.columns.contains_key(name) || t.computed.contains_key(name))
    }
}

impl Follow for Dangling<'_> {
    fn table(&mut self, at: Slot<'_>, name: &TableName) -> Option<TableName> {
        let new = (*self.tables.get(name)?).clone();
        let place = (Root::Table(name.clone()), at.to_string());
        if self.holds_table(name) {
            self.kept.insert(place);
            return None;
        }
        self.rewrote(place);
        Some(new)
    }

    fn column(&mut self, at: Slot<'_>, table: &TableName, name: &ColumnName) -> Option<ColumnName> {
        // The walk asks about the table itself where it holds the name, so
        // finding where it went records nothing.
        let owner = self.column_owner(table);
        let new = (*self.columns.get(&(owner, name))?).clone();
        let place = (
            Root::Column(ColumnRef::new(owner.clone(), name)),
            at.to_string(),
        );
        if self.holds_column(owner, name) {
            self.kept.insert(place);
            return None;
        }
        self.rewrote(place);
        Some(new)
    }

    fn role(&mut self, at: Slot<'_>, name: &RoleName) -> Option<RoleName> {
        let new = (*self.roles.get(name)?).clone();
        let place = (Root::Role(name.clone()), at.to_string());
        // A policy may name a role pbps does not declare, so absence alone
        // never moves a name: only a rename given for it does, above.
        if self.declared.roles.contains_key(name) {
            self.kept.insert(place);
            return None;
        }
        self.rewrote(place);
        Some(new)
    }

    fn joins(&self) -> bool {
        false
    }

    fn hold(&mut self) {
        self.held = Some(Vec::new());
    }

    fn release(&mut self) -> Held {
        Held(self.held.take().unwrap_or_default())
    }

    fn settle(&mut self, Held(places): Held, left: bool) {
        if left {
            self.clashed.extend(places);
        } else {
            self.rewritten.extend(places);
        }
    }
}
