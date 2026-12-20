//! The rows `data:` writes before a question (ADR-0021): run on the copy of
//! that question's rows (DEC-3442.12), and what they change that no copy
//! holds: triggers, referential actions and partition routing (DEC-3442.13).

use super::*;
use pbps_model::plan_names::{At, PlanNames};
use pbps_model::{
    ColumnType, ForeignKey, ModuleId, PlannedChange, ReferentialAction, Schema, TypeRef,
};

/// The row writes of one table, each with its position in the plan.
#[derive(Default)]
pub(super) struct Written<'p> {
    writes: Vec<(usize, &'p RowChange)>,
}

/// The statements a copy is written by.
pub(super) struct RowSql {
    pub(super) statements: Vec<String>,
    /// Whether any of them finds its row by key.
    pub(super) keyed: bool,
}

impl<'p> Written<'p> {
    pub(super) fn of(changes: &'p [PlannedChange], table: &TableName) -> Self {
        let writes = changes
            .iter()
            .enumerate()
            .filter_map(|(step, p)| {
                let Change::Row(row) = &p.change else {
                    return None;
                };
                match row {
                    RowChange::InsertRow { table: of, .. }
                    | RowChange::UpdateRow { table: of, .. }
                    | RowChange::DeleteRow { table: of, .. } => {
                        (of == table).then_some((step, row))
                    }
                    RowChange::SetDataMode { .. } | RowChange::SetEnsureKeys { .. } => None,
                }
            })
            .collect();
        Self { writes }
    }

    /// The position of the first insert or update.
    pub(super) fn first_write(&self) -> Option<usize> {
        self.writes.iter().find_map(|(step, row)| match row {
            RowChange::InsertRow { .. } | RowChange::UpdateRow { .. } => Some(*step),
            RowChange::DeleteRow { .. }
            | RowChange::SetDataMode { .. }
            | RowChange::SetEnsureKeys { .. } => None,
        })
    }

    /// Whether any row is inserted or updated, whatever it holds afterwards.
    pub(super) fn has_writes(&self) -> bool {
        self.first_write().is_some()
    }

    /// The keys of the rows deleted, as literals.
    pub(super) fn deleted(&self) -> BTreeSet<String> {
        self.writes
            .iter()
            .filter_map(|(_, row)| match row {
                RowChange::DeleteRow { key, .. } => Some(value_literal(key.as_str())),
                RowChange::InsertRow { .. }
                | RowChange::UpdateRow { .. }
                | RowChange::SetDataMode { .. }
                | RowChange::SetEnsureKeys { .. } => None,
            })
            .collect()
    }

    /// The column the rows are keyed by.
    pub(super) fn key_column(&self) -> Option<&'p ColumnName> {
        self.writes.iter().find_map(|(_, row)| match row {
            RowChange::InsertRow { key_column, .. }
            | RowChange::UpdateRow { key_column, .. }
            | RowChange::DeleteRow { key_column, .. } => Some(key_column),
            RowChange::SetDataMode { .. } | RowChange::SetEnsureKeys { .. } => None,
        })
    }

    /// Whether an insert or an update changes what a question reading `reads`
    /// compares: an insert adds a row, an update only where it sets one of them.
    pub(super) fn reaches(&self, reads: &BTreeSet<ColumnName>) -> bool {
        self.writes.iter().any(|(_, row)| match row {
            RowChange::InsertRow { .. } => true,
            RowChange::UpdateRow { columns, .. } => columns.keys().any(|c| reads.contains(c)),
            RowChange::DeleteRow { .. }
            | RowChange::SetDataMode { .. }
            | RowChange::SetEnsureKeys { .. } => false,
        })
    }

    /// One statement per write, in plan order, over a copy holding `columns`,
    /// with consecutive deletes in one, and whether any finds its row by key. `relabelled` are the enums whose labels
    /// an earlier step renames. The inner `Err` names the column whose value
    /// the copy cannot be given, and why.
    pub(super) fn statements(
        &self,
        columns: &[ColumnName],
        relabelled: &BTreeSet<(&str, &str)>,
    ) -> Result<Result<RowSql, (ColumnName, &'static str)>, DialectError> {
        const RENAMED: &str = "an earlier step renames labels of an enum the plan writes";
        let renamed = |ty: Option<&ColumnType>| {
            ty.and_then(ColumnType::type_ref)
                .is_some_and(|of: &TypeRef| relabelled.contains(&(of.schema(), of.name())))
        };
        let copy = pour::COPY;
        let mut out = Vec::new();
        let mut keyed = false;
        let mut gone: Vec<String> = Vec::new();
        let flush = |out: &mut Vec<String>, gone: &mut Vec<String>| {
            if !gone.is_empty() {
                out.push(format!("DELETE FROM {copy} WHERE {};", gone.join(" OR ")));
                gone.clear();
            }
        };
        for (_, row) in &self.writes {
            match row {
                RowChange::InsertRow {
                    key_column,
                    key,
                    row,
                    defaults,
                    types,
                    ..
                } => {
                    flush(&mut out, &mut gone);
                    let mut names = vec![quote(key_column.raw())?];
                    let mut values = vec![value_literal(key.as_str())];
                    for column in columns.iter().filter(|c| *c != key_column) {
                        let ty = types.get(column);
                        let value = match WrittenCell::inserted(row, defaults, types, column) {
                            WrittenCell::Value(_) | WrittenCell::Default(_) if renamed(ty) => {
                                return Ok(Err((column.clone(), RENAMED)));
                            }
                            WrittenCell::Value(value) => crate::emit::cell_sql(value, ty)?,
                            WrittenCell::Default(default) => match repeated(default) {
                                Ok(literal) => literal,
                                Err(why) => return Ok(Err((column.clone(), why))),
                            },
                            // The insert's own statement holds the cell to
                            // NULL, so nothing else can be committed there.
                            WrittenCell::OmittedNull => "NULL".to_owned(),
                            WrittenCell::EngineAssigned => {
                                return Ok(Err((column.clone(), "the engine assigns it")));
                            }
                        };
                        names.push(quote(column.raw())?);
                        values.push(value);
                    }
                    out.push(format!(
                        "INSERT INTO {copy} ({}) VALUES ({});",
                        names.join(", "),
                        values.join(", ")
                    ));
                }
                RowChange::UpdateRow {
                    key_column,
                    key,
                    columns: set,
                    types,
                    after_types,
                    key_type,
                    ..
                } => {
                    flush(&mut out, &mut gone);
                    let mut assigned = Vec::new();
                    for (column, (_, after)) in set {
                        if !columns.contains(column) {
                            continue;
                        }
                        let ty = after_types.get(column).or_else(|| types.get(column));
                        if renamed(ty) {
                            return Ok(Err((column.clone(), RENAMED)));
                        }
                        let value = match after {
                            Cell::Value(value) => crate::emit::cell_sql(value, ty)?,
                            Cell::Default(default) => match repeated(default) {
                                Ok(literal) => literal,
                                Err(why) => return Ok(Err((column.clone(), why))),
                            },
                        };
                        assigned.push(format!("{} = {value}", quote(column.raw())?));
                    }
                    if !assigned.is_empty() {
                        keyed = true;
                        out.push(format!(
                            "UPDATE {copy} SET {} WHERE {};",
                            assigned.join(", "),
                            crate::emit::key_equals(key_column.raw(), key, key_type.as_ref())?
                        ));
                    }
                }
                RowChange::DeleteRow {
                    key_column,
                    key,
                    key_type,
                    ..
                } => {
                    keyed = true;
                    gone.push(crate::emit::key_equals(
                        key_column.raw(),
                        key,
                        key_type.as_ref(),
                    )?);
                }
                RowChange::SetDataMode { .. } | RowChange::SetEnsureKeys { .. } => {}
            }
        }
        flush(&mut out, &mut gone);
        Ok(Ok(RowSql {
            statements: out,
            keyed,
        }))
    }
}

/// The value a row left to its default is given, where one evaluation says what
/// apply's will (DEC-3442.5).
fn repeated(default: &str) -> Result<String, &'static str> {
    constant_default(default)
        .map(|literal| format!("({literal}\n)"))
        .ok_or("its default is not known to give the same value again")
}

/// The column of `reads` that `table` stores as a generated one. The copy
/// computes no generated column, and an update of an input the question does
/// not read still changes one.
pub(super) fn generated(
    stored: &Schema,
    names: &AsStored<'_, '_>,
    table: &TableName,
    reads: &BTreeSet<ColumnName>,
) -> Option<ColumnName> {
    let held = stored.tables.get(&names.view().table(table)?)?;
    reads
        .iter()
        .find(|name| {
            names
                .column(&table.column((*name).clone()))
                .and_then(|c| held.columns.get(&c.name))
                .is_some_and(|c| matches!(c.value_source, ValueSource::Generated(_)))
        })
        .cloned()
}

/// Why no count speaks for a question the plan writes rows before
/// (DEC-3442.13): those writes change rows that no copy of one table holds.
const TRIGGERED: &str =
    "a trigger of a table the plan writes before it may change rows no copy holds";
const CASCADED: &str = "a referential action of the planned updates may change its rows";
const ROUTED: &str = "the plan writes rows of another relation of its partition tree before it, \
                      and no copy holds where they land";

/// What the plan's row writes change beyond the statements a copy is written
/// by. Built once for a pre-flight, from the plan and the snapshot. A partition
/// tree, with what the plan adds to it, is one node: a row lands in one of its
/// relations and is read through another.
#[derive(Default)]
pub(super) struct Reach {
    /// What each partition is under.
    up: BTreeMap<TableName, TableName>,
    /// The first step whose write reaches a trigger.
    triggered: Option<usize>,
    /// The first step an action changes rows of each tree, by its root.
    acted: BTreeMap<TableName, usize>,
    /// The earliest writes of each tree, in step order: two relations at most,
    /// enough to tell whether any but the one asked about was written.
    writers: BTreeMap<TableName, Vec<(usize, TableName)>>,
    /// By referenced tree, the first step after which the rows referencing it
    /// have no count, and why.
    released: BTreeMap<TableName, (usize, &'static str)>,
}

/// The cells an update sets.
type Set = BTreeMap<ColumnName, (Cell, Cell)>;

/// The table a change writes a row of and, for an update, the cells it sets.
fn row_write(change: &Change) -> Option<(&TableName, Option<&Set>)> {
    let Change::Row(row) = change else {
        return None;
    };
    match row {
        RowChange::InsertRow { table, .. } | RowChange::DeleteRow { table, .. } => {
            Some((table, None))
        }
        RowChange::UpdateRow { table, columns, .. } => Some((table, Some(columns))),
        RowChange::SetDataMode { .. } | RowChange::SetEnsureKeys { .. } => None,
    }
}

/// One foreign key, by the names the database has.
struct Key {
    child: TableName,
    columns: Vec<ColumnName>,
    referenced: Vec<ColumnName>,
    on_update: ReferentialAction,
}

impl Key {
    fn of(child: TableName, of: &ForeignKey) -> Self {
        Self {
            child,
            columns: of.columns.clone(),
            referenced: of.references_columns.clone(),
            on_update: of.on_update,
        }
    }
}

/// A foreign key's table and name.
type Named = (TableName, pbps_model::ObjectLocalName);

impl Reach {
    /// `stored` is the schema the plan was made against.
    ///
    /// No delete action is followed: the plan's own delete refuses while any
    /// row references the parent, so none of them fires.
    pub(super) fn of(plan: &PlanNames<'_>, stored: &Schema) -> Self {
        let mut reach = Self::default();
        let changes = plan.changes();
        if !changes.iter().any(|p| row_write(&p.change).is_some()) {
            return reach;
        }
        // By the name the database has, and by the plan's for what it creates.
        let at = |step: usize, name: &TableName| {
            plan.stored(name, At::Before(step))
                .unwrap_or_else(|| name.clone())
        };
        let held = |step: usize, of: &TableName, column: &ColumnName| {
            plan.stored_column(&of.column(column.clone()), At::Before(step))
                .map_or_else(|| column.clone(), |c| c.name)
        };
        for (name, table) in &stored.tables {
            if let Some(of) = &table.partition_of {
                reach.join(name, &of.parent);
            }
        }
        for (step, planned) in changes.iter().enumerate() {
            if let Change::Partition(PartitionChange::AttachPartition { table, parent, .. }) =
                &planned.change
            {
                reach.join(&at(step, table), &at(step, parent));
            }
            if let Change::Table(TableChange::CreateTable { name, table, .. }) = &planned.change
                && let Some(of) = &table.partition_of
            {
                reach.join(&at(step, name), &at(step, &of.parent));
            }
        }

        // By the tree referenced, so an update reads only the keys into its
        // own, and back from a key to that tree, so a drop reads none.
        let mut keys: BTreeMap<TableName, BTreeMap<Named, Key>> = BTreeMap::new();
        let mut into: BTreeMap<Named, TableName> = BTreeMap::new();
        // The tables whose stored keys reference each tree.
        let mut referencing: BTreeMap<TableName, BTreeSet<&TableName>> = BTreeMap::new();
        for (child, table) in &stored.tables {
            for (name, of) in &table.foreign_keys {
                let tree = reach.root(&of.references_table);
                referencing.entry(tree.clone()).or_default().insert(child);
                let named = (child.clone(), name.clone());
                into.insert(named.clone(), tree.clone());
                keys.entry(tree)
                    .or_default()
                    .insert(named, Key::of(child.clone(), of));
            }
        }
        // A stored generated column changes with the columns its expression
        // reads. pbps parses none, so any change to a row is one of each.
        let mut computed: BTreeMap<TableName, BTreeSet<ColumnName>> = BTreeMap::new();
        for (name, table) in &stored.tables {
            computed.entry(reach.root(name)).or_default().extend(
                table
                    .columns
                    .iter()
                    .filter(|(_, c)| matches!(c.value_source, ValueSource::Generated(_)))
                    .map(|(column, _)| column.clone()),
            );
        }
        // Whatever its timing, level or event: a trigger's function writes what
        // it likes, and pbps parses neither.
        let mut triggers: BTreeSet<&ModuleId> = BTreeSet::new();
        // How many stand on each tree.
        let mut firing: BTreeMap<TableName, usize> = BTreeMap::new();
        for id in stored.modules.keys() {
            if let ModuleId::Trigger { on, .. } = id {
                triggers.insert(id);
                *firing.entry(reach.root(on)).or_default() += 1;
            }
        }
        // What each tree had changed by an action.
        let mut changed: BTreeMap<TableName, BTreeSet<ColumnName>> = BTreeMap::new();
        // The columns of each tree already followed from an update of it.
        let mut followed: BTreeMap<TableName, BTreeSet<ColumnName>> = BTreeMap::new();
        // The first step each relation is written.
        let mut written: BTreeMap<TableName, usize> = BTreeMap::new();
        for (step, planned) in changes.iter().enumerate() {
            if let Change::Module(ModuleChange::DropModule { id, .. }) = &planned.change
                && triggers.remove(id)
                && let ModuleId::Trigger { on, .. } = id
            {
                let tree = reach.root(on);
                if let Some(standing) = firing.get_mut(&tree) {
                    *standing -= 1;
                    if *standing == 0 {
                        firing.remove(&tree);
                    }
                }
            }
            if let Change::Constraint(ConstraintChange::DropForeignKey { table, name }) =
                &planned.change
            {
                let named = (at(step, table), name.clone());
                if let Some(tree) = into.remove(&named)
                    && let Some(of_tree) = keys.get_mut(&tree)
                {
                    of_tree.remove(&named);
                }
            }
            if let Change::Constraint(ConstraintChange::AddForeignKey {
                table,
                name,
                constraint,
            }) = &planned.change
            {
                let child = at(step, table);
                let mut added = Key::of(child.clone(), constraint);
                added.columns = added.columns.iter().map(|c| held(step, table, c)).collect();
                added.referenced = added
                    .referenced
                    .iter()
                    .map(|c| held(step, &constraint.references_table, c))
                    .collect();
                let tree = reach.root(&at(step, &constraint.references_table));
                let named = (child, name.clone());
                into.insert(named.clone(), tree.clone());
                keys.entry(tree).or_default().insert(named, added);
                // What was followed did not have this key to follow.
                followed.clear();
            }
            if let Change::Column(ColumnChange::AddColumn {
                table,
                name,
                column,
                ..
            }) = &planned.change
                && matches!(column.value_source, ValueSource::Generated(_))
            {
                let of = reach.root(&at(step, table));
                computed.entry(of).or_default().insert(name.clone());
            }
            let Some((table, updated)) = row_write(&planned.change) else {
                continue;
            };
            let node = at(step, table);
            let root = reach.root(&node);
            written.entry(node).or_insert(step);
            let mut trees = vec![root.clone()];
            if let Some(columns) = updated {
                let done = followed.entry(root.clone()).or_default();
                let set: BTreeSet<ColumnName> = columns
                    .keys()
                    .map(|c| held(step, table, c))
                    .filter(|c| done.insert(c.clone()))
                    .collect();
                // The same columns again reach nothing an earlier write did not.
                if !set.is_empty() {
                    for tree in reach.follow(&keys, &computed, (root, set), &mut changed) {
                        reach.acted.entry(tree.clone()).or_insert(step);
                        trees.push(tree);
                    }
                }
            }
            if trees.iter().any(|tree| firing.contains_key(tree)) {
                reach.triggered.get_or_insert(step);
            }
        }
        reach.release(written, referencing);
        reach
    }

    /// Settles each tree once, not at every delete: a plan may delete many
    /// rows, of a table many keys reference.
    fn release(
        &mut self,
        written: BTreeMap<TableName, usize>,
        referencing: BTreeMap<TableName, BTreeSet<&TableName>>,
    ) {
        for (of, at) in written {
            let writers = self.writers.entry(self.root(&of)).or_default();
            writers.push((at, of));
            writers.sort_unstable();
            writers.truncate(2);
        }
        for (tree, children) in referencing {
            let first = children
                .into_iter()
                .flat_map(|child| {
                    let root = self.root(child);
                    let acted = self.acted.get(&root).map(|at| (*at, CASCADED));
                    let routed = self.other_write(&root, child).map(|at| (at, ROUTED));
                    acted.into_iter().chain(routed)
                })
                .min_by_key(|(at, _)| *at);
            if let Some(first) = first {
                self.released.insert(tree, first);
            }
        }
    }

    /// Why no count speaks for a question at `step` reading `tables`, named as
    /// the database has them.
    pub(super) fn beyond(&self, step: usize, tables: &[TableName]) -> Option<&'static str> {
        let before = |at: &usize| *at < step;
        if self.triggered.as_ref().is_some_and(before) {
            return Some(TRIGGERED);
        }
        tables.iter().find_map(|table| {
            let root = self.root(table);
            if self.acted.get(&root).is_some_and(before) {
                return Some(CASCADED);
            }
            self.other_write(&root, table)
                .filter(before)
                .map(|_| ROUTED)
        })
    }

    /// The first step another relation of `table`'s tree, at `root`, is
    /// written. A table's own writes are on its copy.
    fn other_write(&self, root: &TableName, table: &TableName) -> Option<usize> {
        self.writers
            .get(root)?
            .iter()
            .find(|(_, of)| of != table)
            .map(|(at, _)| *at)
    }

    /// Why no count speaks at `step` for the rows that reference `table`.
    pub(super) fn released(&self, step: usize, table: &TableName) -> Option<&'static str> {
        self.released
            .get(&self.root(table))
            .filter(|(at, _)| *at < step)
            .map(|(_, why)| *why)
    }

    fn root(&self, table: &TableName) -> TableName {
        let mut at = table;
        while let Some(parent) = self.up.get(at) {
            at = parent;
        }
        at.clone()
    }

    /// Puts `child`'s tree under `parent`'s. Between roots, so the walk up
    /// ends even where a plan turns a tree round.
    fn join(&mut self, child: &TableName, parent: &TableName) {
        let (child, parent) = (self.root(child), self.root(parent));
        if child != parent {
            self.up.insert(child, parent);
        }
    }

    /// The trees the actions of `keys` change when the columns of `updated`
    /// do, each tree's `computed` ones with them.
    fn follow(
        &self,
        keys: &BTreeMap<TableName, BTreeMap<Named, Key>>,
        computed: &BTreeMap<TableName, BTreeSet<ColumnName>>,
        updated: (TableName, BTreeSet<ColumnName>),
        changed: &mut BTreeMap<TableName, BTreeSet<ColumnName>>,
    ) -> Vec<TableName> {
        let mut reached = Vec::new();
        let mut queue = vec![updated];
        while let Some((tree, mut columns)) = queue.pop() {
            columns.extend(computed.get(&tree).into_iter().flatten().cloned());
            for key in keys.get(&tree).into_iter().flat_map(BTreeMap::values) {
                let moved: Vec<&ColumnName> = key
                    .referenced
                    .iter()
                    .zip(&key.columns)
                    .filter(|(referenced, _)| columns.contains(*referenced))
                    .map(|(_, column)| column)
                    .collect();
                if moved.is_empty() {
                    continue;
                }
                let set: Vec<&ColumnName> = match key.on_update {
                    ReferentialAction::NoAction | ReferentialAction::Restrict => continue,
                    ReferentialAction::Cascade => moved,
                    // Every column of the key is given the value, whichever
                    // moved.
                    ReferentialAction::SetNull | ReferentialAction::SetDefault => {
                        key.columns.iter().collect()
                    }
                };
                let child = self.root(&key.child);
                let known = changed.entry(child.clone()).or_default();
                let new: BTreeSet<ColumnName> = set
                    .into_iter()
                    .filter(|c| known.insert((*c).clone()))
                    .cloned()
                    .collect();
                if !new.is_empty() {
                    reached.push(child.clone());
                    queue.push((child, new));
                }
            }
        }
        reached
    }
}
