//! Physical column continuity is independent of managed column UID lifetime
//! (DEC-1875.1).
//!
//! A partition owns no column UIDs, but it has catalog columns before DETACH
//! and after ATTACH. The baseline supplies that relation; the plan supplies
//! explicit creation, removal and rename intent. No catalog allocation or
//! SQL semantics are inferred here.

use crate::ColumnName;
use std::collections::{BTreeMap, BTreeSet};

use crate::ColumnChange;
use crate::IndexChange;
use crate::PartitionChange;
use crate::TableChange;
use crate::plan_names::{At, Holder, PlanNames};
use crate::{Change, ColumnRef, IdsFile, Schema, TableName, Uid};

/// Evidence about a column's physical origin, rather than its managed scope.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source<A> {
    Stored(A),
    Created { step: usize },
    Retired,
    Unavailable,
}

/// Where a catalog column is now, and which typed change can address it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Owner {
    Column(Uid),
    Partition { parent: TableName },
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColumnAt {
    /// The table identity survives a change in managed column ownership.
    pub table_uid: Uid,
    pub address: ColumnRef,
    pub owner: Owner,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Located<A = ColumnAt> {
    Present(A),
    Retired,
    Unavailable,
}

#[derive(Debug, thiserror::Error)]
#[error("physical column sources: {0}")]
pub struct SourceError(String);

// This is not a second managed identity. A creation event distinguishes two
// physical columns even if a typed plan reuses the same address or UID.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Origin {
    Stored(ColumnRef),
    Created { step: usize, slot: Slot },
}

type Slot = (Uid, ColumnName);
type Events<V> = Vec<(usize, Option<V>)>;

#[derive(Debug)]
struct History<K, V>(BTreeMap<K, Events<V>>);

impl<K: Ord, V> Default for History<K, V> {
    fn default() -> Self {
        Self(BTreeMap::new())
    }
}

impl<K: Ord, V> History<K, V> {
    fn put(&mut self, key: K, boundary: usize, value: Option<V>) {
        self.0.entry(key).or_default().push((boundary, value));
    }

    // An unknown history and a known removal deliberately have different
    // answers. A reader may skip a newly created source, never missing proof.
    fn get(&self, key: &K, boundary: usize) -> Option<&Option<V>> {
        let events = self.0.get(key)?;
        let n = events.partition_point(|(at, _)| *at <= boundary);
        n.checked_sub(1).map(|i| &events[i].1)
    }
}

/// Sparse histories tied to the same immutable plan as the managed index.
/// A rewrite must discard both views before mutating their borrowed changes.
#[derive(Debug)]
pub struct PhysicalSources<'p> {
    names: PlanNames<'p>,
    holders: History<Slot, Origin>,
    positions: History<Origin, Slot>,
    partitions: History<Uid, Uid>,
    membership_unknown: BTreeSet<Uid>,
    managed: History<Origin, Uid>,
    table_births: History<Uid, usize>,
    stored_order: BTreeMap<ColumnRef, usize>,
    shapes: History<Uid, ()>,
    excluded: BTreeSet<Uid>,
}

struct Build<'a, 'p> {
    view: &'a mut PhysicalSources<'p>,
    columns: BTreeMap<Slot, Origin>,
    parents: BTreeMap<Uid, Uid>,
}

impl<'p> PhysicalSources<'p> {
    pub fn of(
        names: PlanNames<'p>,
        baseline: &Schema,
        baseline_ids: &IdsFile,
    ) -> Result<Self, SourceError> {
        Self::of_excluding(names, baseline, baseline_ids, BTreeSet::new())
    }

    /// A partial, non-executable view preserves all name-event positions but
    /// leaves explicitly pending families unavailable. Their symbolic boundary
    /// must be replayed before a caller may use a full physical projection.
    pub fn of_excluding(
        names: PlanNames<'p>,
        baseline: &Schema,
        baseline_ids: &IdsFile,
        excluded: BTreeSet<Uid>,
    ) -> Result<Self, SourceError> {
        baseline_ids
            .validate()
            .map_err(|error| SourceError(error.to_string()))?;
        let changes = names.changes();
        let initial_columns: Vec<_> = names
            .columns_at(At::Start)
            .map(|(uid, column)| (uid.clone(), column))
            .collect();
        let membership_unknown = baseline
            .tables
            .iter()
            .flat_map(|(name, t)| {
                if baseline_ids.table_uid(name).is_some() {
                    return Vec::new();
                }
                // Goal names describe which queries lack proof, never a
                // baseline identity to borrow for an unrecorded relation.
                std::iter::once(name)
                    .chain(t.partition_of.iter().map(|p| &p.parent))
                    .filter_map(|n| match names.holder(n, At::Start) {
                        Holder::Tracked(u) => Some(u.clone()),
                        Holder::Unmanaged | Holder::Vacant => None,
                    })
                    .collect::<Vec<_>>()
            })
            .collect();
        let mut view = Self {
            names,
            holders: History::default(),
            positions: History::default(),
            partitions: History::default(),
            membership_unknown,
            managed: History::default(),
            table_births: History::default(),
            stored_order: BTreeMap::new(),
            shapes: History::default(),
            excluded,
        };
        let mut build = Build {
            view: &mut view,
            columns: BTreeMap::new(),
            parents: BTreeMap::new(),
        };
        // Start identity is sufficient evidence for an ordinary column even
        // when the connected reader is checking an old object now missing
        // from the catalog. Its eventual catalog lookup must still fail.
        for (uid, column) in initial_columns {
            let owner = build.owner(&column.table, At::Start)?;
            if build.view.excluded.contains(&owner) {
                continue;
            }
            let origin = Origin::Stored(column.clone());
            build.insert(0, (owner, column.name.clone()), origin.clone())?;
            if baseline_ids
                .column_uid(&column)
                .is_some_and(|before| before != &uid)
            {
                return Err(SourceError(format!(
                    "baseline identity for {column} disagrees with the plan",
                    column = column.shown()
                )));
            }
            build.view.managed.put(origin, 0, Some(uid.clone()));
        }
        for (name, table) in &baseline.tables {
            let Ok(owner) = build.owner(name, At::Start) else {
                continue;
            };
            if build.view.excluded.contains(&owner) {
                continue;
            }
            if baseline_ids
                .table_uid(name)
                .is_some_and(|before| before != &owner)
            {
                return Err(SourceError(format!(
                    "baseline identity for {name} disagrees with the plan",
                    name = name.shown()
                )));
            }
            let shape = if let Some(partition) = &table.partition_of {
                let Ok(parent) = build.owner(&partition.parent, At::Start) else {
                    continue;
                };
                build.parent(0, owner.clone(), Some(parent.clone()));
                let Some(parent) = baseline.tables.get(&partition.parent) else {
                    continue;
                };
                parent
            } else {
                table
            };
            build.view.shapes.put(owner.clone(), 0, Some(()));
            for (position, column) in shape
                .columns
                .keys()
                .chain(shape.computed.keys())
                .enumerate()
            {
                let address = name.column(column);
                build.view.stored_order.insert(address.clone(), position);
                build.insert(
                    0,
                    (owner.clone(), column.clone()),
                    Origin::Stored(address.clone()),
                )?;
                if table.partition_of.is_none()
                    && let Some(uid) = baseline_ids.column_uid(&address)
                {
                    build
                        .view
                        .managed
                        .put(Origin::Stored(address), 0, Some(uid.clone()));
                }
            }
        }
        for (step, planned) in changes.iter().enumerate() {
            build.apply(step, &planned.change)?;
        }
        Ok(view)
    }

    pub fn names(&self) -> &PlanNames<'p> {
        &self.names
    }

    /// Physical order follows the stored source and appended creation events,
    /// rather than UID/name map order. Renaming keeps a column's position;
    /// dropping and recreating the same spelling appends a different source.
    pub fn columns_at(&self, table: &TableName, at: At) -> Located<Vec<ColumnName>> {
        if matches!(at,At::Before(i)|At::After(i) if i >= self.names.changes().len()) {
            return Located::Unavailable;
        }
        let uid = match self.names.holder(table, at) {
            Holder::Tracked(uid) => uid,
            Holder::Vacant => return Located::Retired,
            Holder::Unmanaged => return Located::Unavailable,
        };
        if self.excluded.contains(uid) {
            return Located::Unavailable;
        }
        let boundary = self.names.boundary(at);
        if self.shapes.get(uid, boundary) != Some(&Some(())) {
            return Located::Unavailable;
        }
        let mut columns = Vec::new();
        for (owner, name) in self.holders.0.keys().filter(|(owner, _)| owner == uid) {
            let Some(Some(origin)) = self.holders.get(&(owner.clone(), name.clone()), boundary)
            else {
                continue;
            };
            let Some(rank) = self.column_rank(origin) else {
                return Located::Unavailable;
            };
            columns.push((rank, name.clone()));
        }
        columns.sort_by_key(|(rank, _)| *rank);
        Located::Present(columns.into_iter().map(|(_, name)| name).collect())
    }
    /// Membership shares the column projection's exact boundary. Partial
    /// projections cannot supply a complete row contribution set.
    pub fn members_at(&self, parent: &TableName, at: At) -> Located<Vec<TableName>> {
        if !self.excluded.is_empty()
            || matches!(at,At::Before(i)|At::After(i) if i>=self.names.changes().len())
        {
            return Located::Unavailable;
        }
        let parent = match self.names.holder(parent, at) {
            Holder::Tracked(uid) => uid,
            Holder::Vacant => return Located::Retired,
            Holder::Unmanaged => return Located::Unavailable,
        };
        if self.membership_unknown.contains(parent)
            || self.shapes.get(parent, self.names.boundary(at)) != Some(&Some(()))
        {
            return Located::Unavailable;
        }
        let boundary = self.names.boundary(at);
        let mut members = Vec::new();
        for child in self.partitions.0.keys() {
            if self.partitions.get(child, boundary) == Some(&Some(parent.clone())) {
                let Some(name) = self.names.table_at(child, at) else {
                    return Located::Unavailable;
                };
                members.push(name.clone());
            }
        }
        Located::Present(members)
    }

    // Creation provenance admits only the payloads which append columns.
    // A future change has no physical ordinal until explicitly represented.
    #[allow(clippy::wildcard_enum_match_arm)]
    fn column_rank(&self, origin: &Origin) -> Option<(usize, usize, usize)> {
        match origin {
            Origin::Stored(at) => Some((0, 0, *self.stored_order.get(at)?)),
            Origin::Created {
                step,
                slot: (_, name),
            } => {
                let position = match &self.names.changes().get(*step)?.change {
                    Change::Table(TableChange::CreateTable { table, .. }) => {
                        if let Some(of) = &table.partition_of {
                            let Located::Present(columns) =
                                self.columns_at(&of.parent, At::Before(*step))
                            else {
                                return None;
                            };
                            columns.iter().position(|n| n == name)?
                        } else {
                            table
                                .columns
                                .keys()
                                .chain(table.computed.keys())
                                .position(|n| n == name)?
                        }
                    }
                    Change::Column(ColumnChange::AddColumn { .. })
                    | Change::Column(ColumnChange::AddComputedColumn { .. }) => 0,
                    _ => return None,
                };
                Some((1, *step, position))
            }
        }
    }

    pub fn table_source(&self, table: &TableName, at: At) -> Source<TableName> {
        let owner = match self.names.holder(table, at) {
            Holder::Tracked(uid) => uid,
            Holder::Vacant => return Source::Retired,
            Holder::Unmanaged => return Source::Unavailable,
        };
        if self.excluded.contains(owner) {
            return Source::Unavailable;
        }
        match self.table_births.get(owner, self.names.boundary(at)) {
            Some(Some(step)) => Source::Created { step: *step },
            Some(None) => Source::Retired,
            None => match self.names.table_at(owner, At::Start) {
                Some(name) => Source::Stored(name.clone()),
                None => Source::Unavailable,
            },
        }
    }

    pub fn source(&self, column: &ColumnRef, at: At) -> Source<ColumnRef> {
        let owner = match self.names.holder(&column.table, at) {
            Holder::Tracked(uid) => uid,
            Holder::Vacant => return Source::Retired,
            Holder::Unmanaged => return Source::Unavailable,
        };
        if self.excluded.contains(owner) {
            return Source::Unavailable;
        }
        match self.holders.get(
            &(owner.clone(), column.name.clone()),
            self.names.boundary(at),
        ) {
            Some(Some(Origin::Stored(stored))) => Source::Stored(stored.clone()),
            Some(Some(Origin::Created { step, .. })) => Source::Created { step: *step },
            Some(None) => Source::Retired,
            None => Source::Unavailable,
        }
    }

    /// Follow the original table, refusing to bind a dependent to a replacement.
    pub fn locate_table(&self, stored: &TableName, at: At) -> Located<TableName> {
        let Holder::Tracked(uid) = self.names.holder(stored, At::Start) else {
            return Located::Unavailable;
        };
        if self.excluded.contains(uid) {
            return Located::Unavailable;
        }
        let Some(name) = self.names.table_at(uid, at) else {
            return Located::Retired;
        };
        match self.table_source(name, at) {
            Source::Stored(original) if original == *stored => Located::Present(name.clone()),
            Source::Stored(_) | Source::Created { .. } | Source::Retired => Located::Retired,
            Source::Unavailable => Located::Unavailable,
        }
    }

    /// Follow one original catalog column, never the next holder of its name.
    pub fn locate(&self, stored: &ColumnRef, at: At) -> Located {
        let slot = match self
            .positions
            .get(&Origin::Stored(stored.clone()), self.names.boundary(at))
        {
            Some(Some(slot)) => slot,
            Some(None) => return Located::Retired,
            None => return Located::Unavailable,
        };
        let Some(table) = self.names.table_at(&slot.0, at) else {
            return Located::Retired;
        };
        let address = table.column(&slot.1);
        let owner = match self.partitions.get(&slot.0, self.names.boundary(at)) {
            Some(Some(parent)) => match self.names.table_at(parent, at) {
                Some(parent) => Owner::Partition {
                    parent: parent.clone(),
                },
                None => Owner::Unavailable,
            },
            Some(None) | None => match self.names.column_holder(&address, at) {
                Holder::Tracked(uid) => Owner::Column(uid.clone()),
                Holder::Unmanaged | Holder::Vacant => match self
                    .managed
                    .get(&Origin::Stored(stored.clone()), self.names.boundary(at))
                {
                    Some(Some(uid)) => Owner::Column(uid.clone()),
                    Some(None) | None => Owner::Unavailable,
                },
            },
        };
        Located::Present(ColumnAt {
            table_uid: slot.0.clone(),
            address,
            owner,
        })
    }
}

impl Build<'_, '_> {
    fn owner(&self, name: &TableName, at: At) -> Result<Uid, SourceError> {
        match self.view.names.holder(name, at) {
            Holder::Tracked(uid) => Ok(uid.clone()),
            Holder::Unmanaged | Holder::Vacant => Err(SourceError(format!(
                "no managed table holds {name} at {at:?}",
                name = name.shown()
            ))),
        }
    }

    fn insert(&mut self, boundary: usize, slot: Slot, origin: Origin) -> Result<(), SourceError> {
        if let Some(held) = self.columns.get(&slot) {
            if boundary == 0 && held == &origin {
                return Ok(());
            }
            return Err(SourceError(format!(
                "column {}.{} has two physical sources at boundary {boundary}",
                slot.0,
                slot.1.shown()
            )));
        }
        self.columns.insert(slot.clone(), origin.clone());
        self.view
            .holders
            .put(slot.clone(), boundary, Some(origin.clone()));
        self.view.positions.put(origin, boundary, Some(slot));
        Ok(())
    }

    fn remove(&mut self, boundary: usize, slot: &Slot) -> Option<Origin> {
        let origin = self.columns.remove(slot);
        self.view.holders.put(slot.clone(), boundary, None);
        if let Some(origin) = &origin {
            self.view.positions.put(origin.clone(), boundary, None);
        }
        origin
    }

    fn parent(&mut self, boundary: usize, table: Uid, parent: Option<Uid>) {
        for (slot, origin) in &self.columns {
            if slot.0 != table {
                continue;
            }
            // Scope entry/exit does not change the physical source. It does
            // terminate the baseline ordinary UID, even if a later DETACH
            // introduces another UID under exactly the same spelling.
            let uid = if parent.is_none() {
                let at = boundary.checked_sub(1).map_or(At::Start, At::After);
                self.view.names.table_at(&table, at).and_then(|name| {
                    match self.view.names.column_holder(&name.column(&slot.1), at) {
                        Holder::Tracked(uid) => Some(uid.clone()),
                        Holder::Unmanaged | Holder::Vacant => None,
                    }
                })
            } else {
                None
            };
            self.view.managed.put(origin.clone(), boundary, uid);
        }
        match &parent {
            Some(parent) => {
                self.parents.insert(table.clone(), parent.clone());
            }
            None => {
                self.parents.remove(&table);
            }
        }
        self.view.partitions.put(table, boundary, parent);
    }

    fn reached(&self, table: &Uid) -> Vec<Uid> {
        std::iter::once(table.clone())
            .chain(
                self.parents
                    .iter()
                    .filter(|(_, parent)| *parent == table)
                    .map(|(child, _)| child.clone()),
            )
            .collect()
    }

    fn create(&mut self, step: usize, slot: Slot) -> Result<(), SourceError> {
        self.insert(step + 1, slot.clone(), Origin::Created { step, slot })
    }

    // This classification concerns physical continuity only. Managed name
    // transitions stay exhaustive in PlanNames; the consumers have no replay.
    fn apply(&mut self, step: usize, change: &Change) -> Result<(), SourceError> {
        let before = At::Before(step);
        let boundary = step + 1;
        // No physical facts for an excluded identity are inferred from a
        // provisional membership order. Other identities keep their events.
        #[allow(clippy::wildcard_enum_match_arm)]
        let excluded = match change {
            Change::Table(TableChange::CreateTable { uid, .. })
            | Change::Table(TableChange::DropTable { uid, .. })
            | Change::Table(TableChange::RebuildTable { uid, .. })
            | Change::Table(TableChange::EditStoredTypes { uid, .. })
            | Change::Partition(PartitionChange::AttachPartition { uid, .. })
            | Change::Partition(PartitionChange::DetachPartition { uid, .. }) => {
                self.view.excluded.contains(uid)
            }
            Change::Column(ColumnChange::AddColumn { table, .. })
            | Change::Column(ColumnChange::AddComputedColumn { table, .. })
            | Change::Column(ColumnChange::DropComputedColumn { table, .. })
            | Change::Column(ColumnChange::RenameColumn { table, .. }) => {
                matches!(self.view.names.holder(table, before), Holder::Tracked(uid) if self.view.excluded.contains(uid))
            }
            Change::Column(ColumnChange::DropColumn { column, .. }) => {
                matches!(self.view.names.holder(&column.table, before), Holder::Tracked(uid) if self.view.excluded.contains(uid))
            }
            _ => false,
        };
        if excluded {
            return Ok(());
        }
        match change {
            Change::Partition(PartitionChange::RebuildPartitionedTable(_))
            | Change::Index(IndexChange::BuildPartitionedIndex(_))
            | Change::Partition(PartitionChange::CopyTableRows(_))
            | Change::Partition(PartitionChange::AnalyzeTableTree(_))
            // Every row and column value is copied across: a read after the
            // rebuild still finds what the column held before it.
            | Change::Table(TableChange::RebuildTable { .. })
            // No value moves and no name does.
            | Change::Table(TableChange::EditStoredTypes { .. }) => {}
            Change::Table(TableChange::CreateTable { uid, table, .. }) => {
                self.view
                    .table_births
                    .put(uid.clone(), boundary, Some(step));
                let known = table.partition_of.as_ref().is_none_or(|p| {
                    self.owner(&p.parent, before).ok().is_some_and(|parent| {
                        self.view.shapes.get(&parent, step) == Some(&Some(()))
                    })
                });
                self.view
                    .shapes
                    .put(uid.clone(), boundary, known.then_some(()));
                let columns: Vec<ColumnName> = if let Some(partition) = &table.partition_of {
                    let parent = self.owner(&partition.parent, before)?;
                    let columns = self
                        .columns
                        .keys()
                        .filter(|(owner, _)| *owner == parent)
                        .map(|(_, column)| column.clone())
                        .collect();
                    self.parent(boundary, uid.clone(), Some(parent));
                    columns
                } else {
                    table
                        .columns
                        .keys()
                        .chain(table.computed.keys())
                        .cloned()
                        .collect()
                };
                for column in columns {
                    self.create(step, (uid.clone(), column))?;
                }
            }
            Change::Table(TableChange::DropTable { uid, .. }) => {
                self.view.table_births.put(uid.clone(), boundary, None);
                let columns: Vec<_> = self
                    .columns
                    .keys()
                    .filter(|(owner, _)| owner == uid)
                    .cloned()
                    .collect();
                for column in columns {
                    self.remove(boundary, &column);
                }
                self.parent(boundary, uid.clone(), None);
            }
            Change::Partition(PartitionChange::AttachPartition { uid, parent, .. }) => {
                let parent = self.owner(parent, before)?;
                self.parent(boundary, uid.clone(), Some(parent));
            }
            Change::Partition(PartitionChange::DetachPartition { uid, .. }) => {
                self.parent(boundary, uid.clone(), None)
            }
            Change::Column(ColumnChange::AddColumn { table, name, .. })
            | Change::Column(ColumnChange::AddComputedColumn { table, name, .. }) => {
                let table = self.owner(table, before)?;
                for owner in self.reached(&table) {
                    self.create(step, (owner, name.clone()))?;
                }
            }
            Change::Column(ColumnChange::DropColumn { column, .. }) => {
                let table = self.owner(&column.table, before)?;
                for owner in self.reached(&table) {
                    self.remove(boundary, &(owner, column.name.clone()));
                }
            }
            Change::Column(ColumnChange::DropComputedColumn { table, name, .. }) => {
                let table = self.owner(table, before)?;
                for owner in self.reached(&table) {
                    self.remove(boundary, &(owner, name.clone()));
                }
            }
            Change::Column(ColumnChange::RenameColumn {
                table, from, to, ..
            }) => {
                let table = self.owner(table, before)?;
                for owner in self.reached(&table) {
                    let old = (owner.clone(), from.clone());
                    let Some(origin) = self.remove(boundary, &old) else {
                        return Err(SourceError(format!(
                            "source of column {}.{} is unavailable before change {step}",
                            old.0,
                            old.1.shown()
                        )));
                    };
                    self.insert(boundary, (owner, to.clone()), origin)?;
                }
            }
            Change::Table(TableChange::RenameTable { .. })
            | Change::Column(ColumnChange::AlterColumnType { .. })
            | Change::Column(ColumnChange::AlterColumnNullability { .. })
            | Change::Column(ColumnChange::AlterColumnDefault { .. })
            | Change::Column(ColumnChange::AlterColumnExpression { .. })
            | Change::Column(ColumnChange::AlterColumnNumbering { .. })
            | Change::Column(ColumnChange::SetColumnDeprecated { .. })
            | Change::Constraint(_)
            | Change::Index(IndexChange::SetIndexStorageParameters { .. })
            | Change::TableProperty(_)
            | Change::Partition(PartitionChange::SetPartitionDefault { .. })
            | Change::Partition(PartitionChange::SetPartitionNotNull { .. })
            | Change::Policy(_)
            | Change::Index(IndexChange::AddIndex { .. })
            | Change::Index(IndexChange::DropIndex { .. })
            | Change::Row(_)
            | Change::Module(_)
            | Change::TypeValue(_)
            | Change::Role(_)
            | Change::Type(_)
            | Change::Search(_)
            | Change::Extension(_)
            | Change::Permission(_) => {}
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
