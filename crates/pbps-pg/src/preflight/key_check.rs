//! Whether the engine allows a foreign key between two columns at all, asked of
//! empty shapes of its two ends (ADR-0021, DEC-3442.14).
//!
//! A key can be refused before it meets a row: the column types have no common
//! equality (42804), or the collations cannot be compared (42P21). Which pairs
//! those are is the engine's to say and differs by major (PostgreSQL 16 accepts
//! every pair of collations, 18 refuses the pairs with a nondeterministic one),
//! so no rule is written here. The shapes carry the key's columns as the plan
//! leaves them and no row, the parent's gets the unique constraint a key needs
//! (that a referenced key is unique is another question, answered by the
//! differ), and the statement the plan will run is run on them, in a transaction
//! that is rolled back.
//!
//! It is the one pour with no source: the statement is the question, the
//! shapes are its `before`, and a refusal is [`pbps_dialect::Pour::shape`]'s.
//! So it is asked only at apply, by the machinery every pour is asked by; at
//! `plan --db` it reads "asked at apply".

use super::*;

/// The shapes. Temporary, so the rollback drops them and nothing is left in a
/// catalog the deployer owns.
const PARENT: &str = "pbps_keyp";
const CHILD: &str = "pbps_keyc";

/// What the key may be refused for: a datatype mismatch (42804) and a collation
/// mismatch (42P21). Any other failure — a role without `TEMPORARY` or `SELECT`
/// (42501), a lock or statement timeout, a type that does not exist yet — is no
/// answer about the key, and leaves it unchecked.
const REFUSING: &[&str] = &["42804", "42P21"];

/// The commands the shapes are made by, as an event trigger sees them.
const TAGS: &[&str] = &["CREATE TABLE AS", "ALTER TABLE"];

/// A column of the key, as it stands once the plan has run up to the key.
enum Column {
    /// Untouched by the plan: its type, length and collation are read off the
    /// stored column, which only the catalog can spell.
    Stored(ColumnRef),
    /// Typed by the plan (added, retyped or created): the new type, whose own
    /// collation the column takes, as the engine gives it after an `ALTER`.
    Planned(pbps_model::ColumnType),
}

impl Column {
    /// The column as the plan leaves it, with its type and its collation, or
    /// why the shapes cannot spell it. One rule for every source of a column
    /// (DEC-3442.14): a stored column is read off its table, one the plan
    /// types is its type, and one the plan moves onto a type it rebuilds is
    /// not one the shapes can make before it exists.
    fn of(names: &AsStored, column: &ColumnRef) -> Result<Self, String> {
        if names.enum_rebuilt.contains(column) {
            return Err(format!(
                "{} is moved onto a type the plan rebuilds, which the shapes cannot spell \
                 before it exists",
                column.shown()
            ));
        }
        let planned = names
            .retyped
            .get(column)
            .or_else(|| names.columns_added.get(column).map(|added| &added.ty))
            .or_else(|| {
                names
                    .view()
                    .created(&column.table)
                    .then(|| names.column_types.get(column))
                    .flatten()
            });
        match planned {
            Some(ty) => Ok(Self::Planned(ty.clone())),
            None => names.column(column).map(Self::Stored).ok_or_else(|| {
                format!(
                    "no step of the plan or stored column gives {} a type",
                    column.shown()
                )
            }),
        }
    }
}

/// The `CREATE TEMP TABLE … AS … WITH NO DATA` of one end: its columns are
/// `k0`, `k1`, … in the key's order.
fn shape(name: &str, columns: &[Column]) -> Result<String, DialectError> {
    let mut items = Vec::new();
    let mut from: Option<&TableName> = None;
    for (i, column) in columns.iter().enumerate() {
        match column {
            Column::Stored(stored) => {
                // One `FROM` serves the whole end; a key whose columns are
                // read off two tables is not one the plan can make.
                if from.is_some_and(|table| *table != stored.table) {
                    return Err(DialectError::Invalid {
                        dialect: "postgres",
                        message: "the columns of one end of the key are stored in two tables"
                            .into(),
                    });
                }
                from = Some(&stored.table);
                items.push(format!("{} AS k{i}", quote(stored.name.raw())?));
            }
            Column::Planned(ty) => {
                items.push(format!(
                    "{} AS k{i}",
                    pour::empty(&crate::types::normalize(ty)?.raw().to_string())
                ));
            }
        }
    }
    let from = match from {
        Some(table) => format!(" FROM {}", qualified(table)?),
        None => String::new(),
    };
    Ok(format!(
        "CREATE TEMP TABLE {name} AS SELECT {}{from} WITH NO DATA;",
        items.join(", ")
    ))
}

/// The question for one key, for `AddForeignKey` and for a key a created table
/// carries.
///
/// A key whose shapes cannot be made (a malformed one, which the differ and the
/// model reject but a direct call may still carry; a column no step of the plan
/// and no stored table gives a type; a quoted name the dialect cannot spell) is
/// still a probe, and its answer is unchecked with that reason, as every other
/// question the plan cannot ask is. It is never turned into a clean answer.
pub(super) fn key_check(
    names: &AsStored,
    table: &TableName,
    name: &pbps_model::ObjectLocalName,
    constraint: &pbps_model::ForeignKey,
) -> Probe {
    let description = format!(
        "the columns of the new foreign key {table}.{name}",
        table = table.shown(),
        name = name.shown(),
    );
    let pour = match statements(names, table, constraint) {
        Ok((before, rows)) => pbps_dialect::Pour {
            framing: framing(),
            // One batch, which is the key: it has no rows to cut, and an event
            // trigger on the commands the shapes run makes it unasked.
            batches: format!(
                "SELECT 0::pg_catalog.int8 AS first, 0::pg_catalog.int8 AS last,\n\
                 \x20 CASE WHEN {} THEN 'an event trigger would run as the shape is made' END \
                 AS unasked;",
                pour::triggered(TAGS)
            ),
            before,
            rows,
            then: Vec::new(),
            counts: Vec::new(),
            after: Vec::new(),
            refusing: REFUSING,
            shape: true,
        },
        Err(reason) => pbps_dialect::Pour {
            framing: framing(),
            batches: format!(
                "SELECT 0::pg_catalog.int8 AS first, 0::pg_catalog.int8 AS last, {} AS unasked;",
                value_literal(&reason)
            ),
            before: Vec::new(),
            rows: String::new(),
            then: Vec::new(),
            counts: Vec::new(),
            after: Vec::new(),
            refusing: REFUSING,
            shape: true,
        },
    };
    Probe::poured(description, pour)
}

fn framing() -> pbps_dialect::TransactionFraming {
    pbps_dialect::TransactionFraming {
        begin: "BEGIN;".into(),
        commit: "COMMIT;".into(),
        rollback: "ROLLBACK;".into(),
    }
}

/// The shapes, the unique constraint the parent's end needs, and the plan's
/// own statement.
fn statements(
    names: &AsStored,
    table: &TableName,
    constraint: &pbps_model::ForeignKey,
) -> Result<(Vec<String>, String), String> {
    if constraint.columns.is_empty()
        || constraint.columns.len() != constraint.references_columns.len()
    {
        return Err("the key does not pair its columns".into());
    }
    let end = |table: &TableName, columns: &[ColumnName]| -> Result<Vec<Column>, String> {
        columns
            .iter()
            .map(|column| Column::of(names, &table.column(column)))
            .collect()
    };
    let child = end(table, &constraint.columns)?;
    let parent = end(&constraint.references_table, &constraint.references_columns)?;
    let spell = |e: DialectError| e.to_string();
    let keys = (0..child.len())
        .map(|i| format!("k{i}"))
        .collect::<Vec<_>>()
        .join(", ");
    let before = vec![
        shape(PARENT, &parent).map_err(spell)?,
        // The parent of a key is unique on the columns it is referenced by.
        // That it is, is not this question, and without it the engine answers
        // 42830 before it compares a type.
        format!("ALTER TABLE pg_temp.{PARENT} ADD CONSTRAINT pbps_unique UNIQUE ({keys});"),
        shape(CHILD, &child).map_err(spell)?,
    ];
    // No actions and no `MATCH`: neither changes whether a pair of columns can
    // be a key, and the shapes hold no row for them to act on.
    let rows = format!(
        "ALTER TABLE pg_temp.{CHILD} ADD CONSTRAINT pbps_fk FOREIGN KEY ({keys}) \
         REFERENCES pg_temp.{PARENT} ({keys});"
    );
    Ok((before, rows))
}
