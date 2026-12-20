//! The rows `data:` writes before a question (ADR-0021): run on the copy of
//! that question's rows (DEC-3442.12), and the referential actions they set
//! off in other rows, which no copy holds (DEC-3442.13).

use super::*;
use pbps_model::{ColumnType, ForeignKey, PlannedChange, ReferentialAction, Schema, TypeRef};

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

/// One foreign key, by the names the database has.
struct Key {
    child: TableName,
    name: pbps_model::ObjectLocalName,
    columns: Vec<ColumnName>,
    parent: TableName,
    referenced: Vec<ColumnName>,
    on_update: ReferentialAction,
}

/// Whether an `ON UPDATE` action of the row updates in `changes` may change
/// rows of `table`, directly or through further keys (DEC-3442.13). `stored` is
/// the schema the plan was made against.
///
/// No delete action is followed: the plan's own delete refuses while any row
/// references the parent, so none of them fires.
pub(super) fn cascaded(
    changes: &[PlannedChange],
    stored: &Schema,
    names: &AsStored<'_, '_>,
    table: &TableName,
) -> bool {
    let key = |child: TableName, name: &pbps_model::ObjectLocalName, of: &ForeignKey| Key {
        child,
        name: name.clone(),
        columns: of.columns.clone(),
        parent: of.references_table.clone(),
        referenced: of.references_columns.clone(),
        on_update: of.on_update,
    };
    let mut keys: Vec<Key> = stored
        .tables
        .iter()
        .flat_map(|(child, table)| {
            table
                .foreign_keys
                .iter()
                .map(move |(name, of)| key(child.clone(), name, of))
        })
        .collect();
    // A stored generated column changes with the columns its expression reads.
    // pbps parses none, so any change to a row counts as a change of each.
    let mut computed: BTreeMap<TableName, BTreeSet<ColumnName>> = stored
        .tables
        .iter()
        .map(|(name, table)| {
            let generated = table
                .columns
                .iter()
                .filter(|(_, c)| matches!(c.value_source, ValueSource::Generated(_)))
                .map(|(column, _)| column.clone())
                .collect();
            (name.clone(), generated)
        })
        .collect();
    // What each table's rows had changed by an action.
    let mut reached: BTreeMap<TableName, BTreeSet<ColumnName>> = BTreeMap::new();
    let held = |of: &TableName, column: &ColumnName| {
        names
            .column(&of.column(column))
            .map_or_else(|| column.clone(), |c| c.name)
    };
    for planned in changes {
        if let Change::Constraint(ConstraintChange::DropForeignKey { table, name }) =
            &planned.change
        {
            let child = names.view().table(table);
            keys.retain(|k| Some(&k.child) != child.as_ref() || k.name != *name);
        }
        if let Change::Constraint(ConstraintChange::AddForeignKey {
            table,
            name,
            constraint,
        }) = &planned.change
            && let Some(child) = names.view().table(table)
            && let Some(parent) = names.view().table(&constraint.references_table)
        {
            let mut added = key(child, name, constraint);
            added.columns = added.columns.iter().map(|c| held(table, c)).collect();
            added.referenced = added
                .referenced
                .iter()
                .map(|c| held(&constraint.references_table, c))
                .collect();
            added.parent = parent;
            keys.push(added);
        }
        if let Change::Column(ColumnChange::AddColumn {
            table,
            name,
            column,
            ..
        }) = &planned.change
            && matches!(column.value_source, ValueSource::Generated(_))
            && let Some(of) = names.view().table(table)
        {
            computed.entry(of).or_default().insert(name.clone());
        }
        if let Change::Row(RowChange::UpdateRow { table, columns, .. }) = &planned.change
            && let Some(updated) = names.view().table(table)
        {
            let set: BTreeSet<ColumnName> = columns.keys().map(|c| held(table, c)).collect();
            follow(&keys, stored, &computed, (updated, set), &mut reached);
        }
    }
    let mut at = Some(table);
    while let Some(name) = at {
        if names
            .view()
            .table(name)
            .is_some_and(|stored| reached.contains_key(&stored))
        {
            return true;
        }
        at = names.partitions.parent(name);
    }
    false
}

/// Adds to `reached` what the actions of `keys` change when the columns of
/// `updated` do, its table's `computed` ones with them.
fn follow(
    keys: &[Key],
    stored: &Schema,
    computed: &BTreeMap<TableName, BTreeSet<ColumnName>>,
    updated: (TableName, BTreeSet<ColumnName>),
    reached: &mut BTreeMap<TableName, BTreeSet<ColumnName>>,
) {
    let mut queue = vec![updated];
    while let Some((parent, mut changed)) = queue.pop() {
        // A partition holds its parents' generated columns.
        let mut at = Some(&parent);
        while let Some(name) = at {
            changed.extend(computed.get(name).into_iter().flatten().cloned());
            at = stored
                .tables
                .get(name)
                .and_then(|t| t.partition_of.as_ref())
                .map(|of| &of.parent);
        }
        for key in keys.iter().filter(|k| k.parent == parent) {
            let moved: Vec<&ColumnName> = key
                .referenced
                .iter()
                .zip(&key.columns)
                .filter(|(referenced, _)| changed.contains(*referenced))
                .map(|(_, column)| column)
                .collect();
            if moved.is_empty() {
                continue;
            }
            let set: Vec<&ColumnName> = match key.on_update {
                ReferentialAction::NoAction | ReferentialAction::Restrict => continue,
                ReferentialAction::Cascade => moved,
                // Every column of the key is given the value, whichever moved.
                ReferentialAction::SetNull | ReferentialAction::SetDefault => {
                    key.columns.iter().collect()
                }
            };
            let known = reached.entry(key.child.clone()).or_default();
            let new: BTreeSet<ColumnName> = set
                .into_iter()
                .filter(|c| known.insert((*c).clone()))
                .cloned()
                .collect();
            if !new.is_empty() {
                queue.push((key.child.clone(), new));
            }
        }
    }
}
