//! Every place a declaration refers to a table, a column or a role, walked once.
//!
//! A rename has to reach all of them, and the compiler is what keeps that true:
//! each struct below is destructured without `..` and each enum matched without
//! `_`, so a new field or variant does not build until someone says here whether
//! it names something. A list of places kept by hand would go stale in silence.
//!
//! The walk decides nothing. A follower answers, for each name, what it should
//! now be, and both are in this crate: the plan's renames
//! ([`crate::Renames::apply`]), and the declarations' own state after the user
//! renamed a key ([`Dangling`]).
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
    ColumnName, ColumnRef, GrantTarget, Intent, Module, ModuleId, ModuleKind, Role, RoleName,
    Schema, TableName,
};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// Where a name sits, for saying which places a rewrite touched.
///
/// The words are the declaration file's own keys, so the reader can find the
/// place without knowing the model.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Slot<'a> {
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
    /// The `on` of a trigger a `depends_on:` names.
    DependsOnTrigger,
    TriggerOn,
    Grants,
    /// The table of a serial column's sequence, in a role's grants.
    SequenceGrant,
}

/// What the name in one place can stand for, as far as the model can tell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Names {
    Table,
    TableOrView,
    /// Any table, view, routine or sequence of the name. Which of these an
    /// engine's grant can name by that name alone is the dialect's to say, so
    /// this errs towards keeping.
    Object,
}

impl Slot<'_> {
    fn names(self) -> Names {
        match self {
            Slot::TriggerOn | Slot::DependsOnTrigger => Names::TableOrView,
            Slot::Grants => Names::Object,
            // The places that hold a table's name, then those that hold a
            // column's or a role's and are never asked about a table.
            Slot::References(_)
            | Slot::PartitionOf
            | Slot::History
            | Slot::DependsOn
            | Slot::SequenceGrant
            | Slot::PrimaryKey
            | Slot::Unique(_)
            | Slot::ForeignKey(_)
            | Slot::Index(_)
            | Slot::Include(_)
            | Slot::Exclusion(_)
            | Slot::PartitionBy
            | Slot::PartitionColumns
            | Slot::Period
            | Slot::Data
            | Slot::Policy(_) => Names::Table,
        }
    }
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
            Slot::DependsOn | Slot::DependsOnTrigger => f.write_str("depends_on"),
            Slot::TriggerOn => f.write_str("on"),
            Slot::Grants | Slot::SequenceGrant => f.write_str("grants"),
        }
    }
}

/// The declaration a name was found in, so that a caller can say which file.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Holder {
    /// A partition holds its own places, under its own name.
    Table(TableName),
    Role(RoleName),
    /// A trigger, by the identity it was walked under.
    Module(ModuleId),
    /// A `depends_on:` list, by its position among the ones given.
    Dependencies(usize),
}

/// One place the walk came to: where it is, the old name, and the declaration
/// file's own key for it.
pub type Place = (Holder, Root, String);

/// The places one map entry's rewrite would touch, not yet recorded.
#[derive(Debug, Default)]
pub(crate) struct Held(Vec<Place>);

/// What each name should now be. `None` leaves it as written.
///
/// Private to the crate: that a declared value is kept, and that a trigger and
/// its references go together, must not depend on a follower a caller wrote.
pub(crate) trait Follow {
    fn table(&mut self, at: Slot<'_>, name: &TableName) -> Option<TableName>;

    /// `table` is the spelling the walk found, before [`Follow::table`] was
    /// asked about it: a column is looked up by the pair the file wrote.
    fn column(&mut self, at: Slot<'_>, table: &TableName, name: &ColumnName) -> Option<ColumnName>;

    fn role(&mut self, at: Slot<'_>, name: &RoleName) -> Option<RoleName>;

    /// Said, never asked: a `depends_on:` trigger is moving off `_on`.
    fn follows_trigger(&mut self, _on: &TableName) {}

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
pub(crate) enum Set {
    /// Only what the engine itself carries through `ALTER ... RENAME`. A diff
    /// reads the old side through the plan's renames with this set; anything
    /// more would hide a change the engine will not make. Only here may two
    /// column entries become one: the plan is dropping one of the columns.
    Carried,
    /// Every slot, for rewriting what the user declared. Every value is kept.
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

/// Rewrites the names in a container's keys: the one place two entries meeting
/// under one key is answered. An entry whose new key is already held, or
/// another entry also wants, stays as written. Gives the entries back in order,
/// and the keys of those left.
///
/// Every entry is asked about before any is settled, so neither the outcome nor
/// the record of it depends on their order.
fn rekey_entries<F: Follow, K: Ord + Clone, V>(
    f: &mut F,
    entries: Vec<(K, V)>,
    mut walk: impl FnMut(&mut F, &mut K, &V),
) -> (Vec<(K, V)>, BTreeSet<K>) {
    let taken: BTreeSet<K> = entries.iter().map(|(key, _)| key.clone()).collect();
    let mut wanted: BTreeMap<K, usize> = BTreeMap::new();
    let moved: Vec<(K, K, Held, V)> = entries
        .into_iter()
        .map(|(old, value)| {
            let mut new = old.clone();
            f.hold();
            walk(f, &mut new, &value);
            if new != old {
                *wanted.entry(new.clone()).or_default() += 1;
            }
            (old, new, f.release(), value)
        })
        .collect();
    let mut left = BTreeSet::new();
    let placed = moved
        .into_iter()
        .map(|(old, new, held, value)| {
            let stays = old != new && (taken.contains(&new) || wanted[&new] > 1);
            f.settle(held, stays);
            if stays {
                left.insert(old.clone());
                (old, value)
            } else {
                (new, value)
            }
        })
        .collect();
    (placed, left)
}

/// [`rekey_entries`] for a map. Where entries may join there is nothing to
/// compare or hold back, so the map is rebuilt in one pass and the later old key
/// takes a joined one: this is the path every plan's carry takes.
fn rekey<F: Follow, K: Ord + Clone, V>(
    f: &mut F,
    map: &mut BTreeMap<K, V>,
    joins: bool,
    mut walk: impl FnMut(&mut F, &mut K),
) -> BTreeSet<K> {
    if joins {
        *map = std::mem::take(map)
            .into_iter()
            .map(|(mut key, value)| {
                walk(f, &mut key);
                (key, value)
            })
            .collect();
        return BTreeSet::new();
    }
    let entries = std::mem::take(map).into_iter().collect();
    let (placed, left) = rekey_entries(f, entries, |f, key, _| walk(f, key));
    map.extend(placed);
    left
}

fn rekey_columns<F: Follow, V>(
    f: &mut F,
    set: Set,
    at: Slot<'_>,
    table: &TableName,
    map: &mut BTreeMap<ColumnName, V>,
) {
    // From the walk, never from the callback: a declared value is not the
    // caller's to lose.
    let joins = match set {
        Set::Carried => true,
        Set::Declared => false,
    };
    rekey(f, map, joins, |f, name| column(f, at, table, name));
}

/// Walks every name a project's declarations refer to: the schema's objects,
/// and the `depends_on:` lists given beside it. It keeps every declared value,
/// moves only dangling names and lists what it did and left; whether the result
/// is valid is `validate`'s to say (DEC-3325.2).
///
/// Every container keyed by a name is rebuilt here, under one rule for two
/// entries that would meet, so no caller puts anything back itself. `triggers`
/// is the engine's answer to whether a trigger's identity may move with its
/// table: where its definition text names the table too, the two change
/// together, by hand. A trigger left as written, for that reason or because its
/// new identity is taken, keeps every reference to it as written.
///
/// Gives the identities of the modules that moved, old to new.
pub fn project_slots(
    schema: &mut Schema,
    depends_on: &mut [&mut ObjectDeps],
    triggers: bool,
    f: &mut Dangling<'_>,
) -> BTreeMap<ModuleId, ModuleId> {
    // The keys of these maps are the declarations' own names, never references,
    // and no type, type comment, search object, sequence or extension holds a table's, a
    // column's or a role's name outside SQL text.
    let Schema {
        tables,
        types: _,
        type_descriptions: _,
        search: _,
        sequences: _,
        extensions: _,
        modules,
        roles,
    } = schema;
    for (name, table) in tables {
        f.within = Holder::Table(name.clone());
        table_slots(name, table, Set::Declared, f);
    }
    for (name, role) in roles {
        f.within = Holder::Role(name.clone());
        role_slots(role, f);
    }

    // Each trigger is decided here, once, and its references take the outcome.
    let mut moved = BTreeMap::new();
    if triggers {
        let left = rekey(f, modules, false, |f, id| {
            let old = id.clone();
            f.within = Holder::Module(old.clone());
            module_slots(id, Slot::TriggerOn, f);
            if *id != old {
                moved.insert(old, id.clone());
            }
        });
        moved.retain(|old, _| !left.contains(old));
    }

    // All the lists' owners together: they are one mapping, written in parts.
    let owners = depends_on
        .iter_mut()
        .enumerate()
        .flat_map(|(list, deps)| {
            std::mem::take(&mut deps.0)
                .into_iter()
                .map(move |(owner, targets)| (owner, (list, targets)))
        })
        .collect();
    let (owners, _) = rekey_entries(f, owners, |f, owner, (list, _)| {
        f.within = Holder::Dependencies(*list);
        reference_slots(owner, triggers, modules, &moved, f);
    });
    for (owner, (list, targets)) in owners {
        f.within = Holder::Dependencies(list);
        // A set: two targets that become equal said the same thing.
        let targets = targets
            .into_iter()
            .map(|mut target| {
                reference_slots(&mut target, triggers, modules, &moved, f);
                target
            })
            .collect();
        depends_on[list].0.push((owner, targets));
    }
    moved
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
pub(crate) fn table_slots<F: Follow>(name: &TableName, table: &mut Table, set: Set, f: &mut F) {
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
        rekey_columns(f, set, Slot::PartitionColumns, name, own);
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
            rekey_columns(f, set, Slot::Data, name, cells);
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
fn module_slots<F: Follow>(id: &mut ModuleId, at: Slot<'_>, f: &mut F) {
    match id {
        ModuleId::Trigger { on, name: _ } => table_name(f, at, on),
        // A module's own name is not renamed by these commands, and a routine's
        // argument types are SQL text.
        ModuleId::Named(_) | ModuleId::Routine(_) => {}
    }
}

/// Walks a role's grant targets. The role's own name is its declaration's key.
fn role_slots<F: Follow>(role: &mut Role, f: &mut F) {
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
            column(f, Slot::SequenceGrant, table, name);
            table_name(f, Slot::SequenceGrant, table);
        }
        // Argument types are SQL text, and a schema is not renamed here.
        GrantTarget::Routine(_) | GrantTarget::Schema(_) => {}
    });
}

/// One `depends_on:` owner or target. `left` holds the trigger identities that
/// stay as written because their new one is taken.
fn reference_slots<F: Follow>(
    reference: &mut ObjectRef,
    triggers: bool,
    modules: &BTreeMap<ModuleId, Module>,
    moved: &BTreeMap<ModuleId, ModuleId>,
    f: &mut F,
) {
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
            if let Some(new) = moved.get(id) {
                match id {
                    ModuleId::Trigger { on, name: _ } => f.follows_trigger(on),
                    ModuleId::Named(_) | ModuleId::Routine(_) => {}
                }
                *id = new.clone();
            } else if triggers && !modules.contains_key(id) {
                // Not declared, so nothing has decided where this trigger is.
                module_slots(id, Slot::DependsOnTrigger, f);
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
/// it is not touched either: nothing says what it should become. It predicts
/// neither `validate` nor identity resolution, which says whether the renames
/// agree (DEC-3325.2).
#[derive(Debug)]
pub struct Dangling<'a> {
    declared: &'a Schema,
    /// The names declared views have, and the names any module is referred to
    /// by. Collected once: the walk asks for every reference.
    views: BTreeSet<TableName>,
    modules: BTreeSet<TableName>,
    tables: BTreeMap<&'a TableName, &'a TableName>,
    /// Keyed by the table's name as the intent spells it, which for a column
    /// renamed along with its table is the new one.
    columns: BTreeMap<(&'a TableName, &'a ColumnName), &'a ColumnName>,
    roles: BTreeMap<&'a RoleName, &'a RoleName>,
    /// Every place rewritten.
    pub rewritten: BTreeSet<Place>,
    /// Every place left holding an old name that is declared again.
    pub kept: BTreeSet<Place>,
    /// Every place left because its new name is taken beside it.
    pub clashed: BTreeSet<Place>,
    /// The map entry being asked about, if one is.
    held: Option<Vec<Place>>,
    /// The declaration being walked: [`project_slots`] sets it before it asks
    /// about anything, so the value given at the start is never recorded.
    within: Holder,
}

impl<'a> Dangling<'a> {
    /// `declared` is the project as the files now say it, and `intents` the
    /// renames given now. Other intents rename nothing a declaration refers
    /// to by these three kinds of name. Of two that give one name different new
    /// names, the later in [`Intent`]'s order is taken.
    pub fn new(declared: &'a Schema, intents: &'a [Intent]) -> Self {
        let (mut views, mut modules) = (BTreeSet::new(), BTreeSet::new());
        for (id, module) in &declared.modules {
            if let Some(name) = id.referenced_name() {
                if module.kind == ModuleKind::View {
                    views.insert(name.clone());
                }
                modules.insert(name);
            }
        }
        let mut out = Self {
            declared,
            views,
            modules,
            tables: BTreeMap::new(),
            columns: BTreeMap::new(),
            roles: BTreeMap::new(),
            rewritten: BTreeSet::new(),
            kept: BTreeSet::new(),
            clashed: BTreeSet::new(),
            held: None,
            within: Holder::Dependencies(0),
        };
        // Sorted, repeats gone: the outcome does not depend on the order given.
        for intent in intents.iter().collect::<BTreeSet<_>>() {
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
            .filter(|_| !self.holds_table(Names::Table, name))
    }

    /// Where a trigger's `on:` should point now, if the table or view it names
    /// is gone and a rename says where it went. For a caller that has to name a
    /// trigger the walk left as written.
    pub fn moved_trigger_table(&self, on: &TableName) -> Option<&'a TableName> {
        self.tables
            .get(on)
            .copied()
            .filter(|_| !self.holds_table(Names::TableOrView, on))
    }

    /// Whether `on` is renamed and the declarations hold the name again, so a
    /// trigger on it may mean either. For a trigger the walk was not asked about.
    pub fn trigger_table_held_again(&self, on: &TableName) -> bool {
        self.tables.contains_key(on) && self.holds_table(Names::TableOrView, on)
    }

    /// Whether some declaration a place of this kind can name still has it.
    fn holds_table(&self, names: Names, name: &TableName) -> bool {
        self.declared.tables.contains_key(name)
            || match names {
                Names::Table => false,
                Names::TableOrView => self.views.contains(name),
                Names::Object => {
                    self.declared.sequences.contains_key(name) || self.modules.contains(name)
                }
            }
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

    fn place(&self, old: Root, slot: String) -> Place {
        (self.within.clone(), old, slot)
    }

    fn rewrote(&mut self, place: Place) {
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
        let place = self.place(Root::Table(name.clone()), at.to_string());
        if self.holds_table(at.names(), name) {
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
        let place = self.place(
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
        let place = self.place(Root::Role(name.clone()), at.to_string());
        // A policy may name a role pbps does not declare, so absence alone
        // never moves a name: only a rename given for it does, above.
        if self.declared.roles.contains_key(name) {
            self.kept.insert(place);
            return None;
        }
        self.rewrote(place);
        Some(new)
    }

    fn follows_trigger(&mut self, on: &TableName) {
        let slot = Slot::DependsOnTrigger.to_string();
        self.rewrote(self.place(Root::Table(on.clone()), slot));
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    thread_local! {
        static COPIES: Cell<u32> = const { Cell::new(0) };
    }

    /// A key that counts how often it is copied.
    #[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
    struct Counted(u32);
    impl Clone for Counted {
        fn clone(&self) -> Self {
            COPIES.set(COPIES.get() + 1);
            Counted(self.0)
        }
    }

    /// Renames nothing itself: the test's closure does.
    struct Silent;
    impl Follow for Silent {
        fn table(&mut self, _: Slot<'_>, _: &TableName) -> Option<TableName> {
            None
        }
        fn column(&mut self, _: Slot<'_>, _: &TableName, _: &ColumnName) -> Option<ColumnName> {
            None
        }
        fn role(&mut self, _: Slot<'_>, _: &RoleName) -> Option<RoleName> {
            None
        }
    }

    #[test]
    fn a_join_that_is_permitted_copies_no_key_and_the_later_old_key_wins() {
        let mut map: BTreeMap<Counted, &str> = [(1, "first"), (2, "second"), (3, "third")]
            .map(|(key, value)| (Counted(key), value))
            .into();
        let left = rekey(&mut Silent, &mut map, true, |_, key| key.0 = key.0.min(2));
        assert!(left.is_empty());
        let held: Vec<(u32, &str)> = map.iter().map(|(key, value)| (key.0, *value)).collect();
        assert_eq!(held, [(1, "first"), (2, "third")]);
        assert_eq!(COPIES.get(), 0);
    }
}
