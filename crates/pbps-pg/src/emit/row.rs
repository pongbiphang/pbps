//! Emits the row family of changes (DEC-2790.4).

// The moved arms use the parent emitter's private helpers, which stay there.
use super::*;

pub(super) fn emit(pg: &Postgres, row: &RowChange, row_defaults: &RowDefaults<'_>) -> Sql {
    match row {
        // The mode is a property of the declaration, not of the database: it
        // decides what future plans do about undeclared rows. The row changes
        // it implies are separate entries in this same plan.
        RowChange::SetDataMode { .. } | RowChange::SetEnsureKeys { .. } => Ok(Vec::new()),
        // Reference data (ADR-0004). Each row change is one statement — a `DO`
        // block carrying the write and the checks that hold it to what the
        // plan reviewed — under the table's own write path, because the
        // defaults those checks compare against are the user's verbatim
        // expressions.
        RowChange::InsertRow {
            table,
            key_column,
            identity_key,
            key,
            row,
            defaults,
            types,
        } => row_statement(
            pg,
            table,
            pbps_dialect::RowOperation::Insert {
                // The key and each cell the row sets, as `insert_row` lists them.
                columns: std::iter::once(key_column.clone())
                    .chain(row.columns().map(|(column, _)| column.clone()))
                    .collect(),
            },
            atomically(&insert_row(
                table,
                key_column.raw(),
                *identity_key,
                key,
                row,
                defaults,
                types,
                row_defaults,
            )?),
        ),
        RowChange::UpdateRow {
            table,
            key_column,
            key,
            columns,
            unchanged,
            types,
            after_types,
            key_type,
        } => row_statement(
            pg,
            table,
            pbps_dialect::RowOperation::Update {
                columns: columns.keys().cloned().collect(),
            },
            atomically(&update_row(
                table,
                key_column.raw(),
                key,
                columns,
                unchanged,
                types,
                after_types,
                key_type.as_ref(),
                row_defaults,
            )?),
        ),
        RowChange::DeleteRow {
            table,
            key_column,
            key,
            row,
            types,
            after_types,
            key_type,
            ..
        } => row_statement(
            pg,
            table,
            pbps_dialect::RowOperation::Delete,
            atomically(&delete_row(
                table,
                key_column.raw(),
                key,
                row,
                types,
                after_types,
                key_type.as_ref(),
                row_defaults,
            )?),
        ),
    }
}

/// The columns a row statement reads, as `insert_row`, `update_row` and
/// `delete_row` write their predicates: the key, and each recorded cell they
/// compare before or after the write (`compares`). Reading one needs `SELECT`
/// on it (measured with the emitted delete on 16 and 18: `SELECT` on the key
/// alone is refused where the `WHERE` holds another recorded cell), so
/// `doctor --plan` asks `SELECT` on exactly these (DEC-3443.2).
pub(crate) fn row_reads(row: &RowChange) -> BTreeSet<ColumnName> {
    let mut read = BTreeSet::new();
    match row {
        RowChange::SetDataMode { .. } | RowChange::SetEnsureKeys { .. } => {}
        // Every cell it spells, compared whatever its type; and each column
        // it leaves to the table, held to a constant default or to NULL.
        RowChange::InsertRow {
            key_column,
            row,
            defaults,
            types,
            ..
        } => {
            read.insert(key_column.clone());
            read.extend(row.columns().map(|(column, _)| column.clone()));
            read.extend(
                types
                    .keys()
                    .filter(|column| {
                        row.get(column.raw()).is_none()
                            && defaults
                                .get(*column)
                                .is_none_or(|d| compares(&Cell::Default(d.clone()), true))
                    })
                    .cloned(),
            );
        }
        RowChange::UpdateRow {
            key_column,
            columns,
            unchanged,
            types,
            after_types,
            ..
        } => {
            read.insert(key_column.clone());
            let before = |column: &ColumnName| types.contains_key(column);
            let after = |column: &ColumnName| before(column) || after_types.contains_key(column);
            let held = columns
                .iter()
                .filter(|(c, (from, to))| compares(from, before(c)) || compares(to, after(c)))
                .map(|(c, _)| c);
            let kept = unchanged
                .iter()
                .filter(|(c, cell)| compares(cell, before(c)) || compares(cell, after(c)))
                .map(|(c, _)| c);
            read.extend(held.chain(kept).cloned());
        }
        RowChange::DeleteRow {
            key_column,
            row,
            types,
            ..
        } => {
            read.insert(key_column.clone());
            let held = row
                .iter()
                .filter(|(c, cell)| compares(cell, types.contains_key(*c)));
            read.extend(held.map(|(c, _)| c.clone()));
        }
    }
    read
}
