//! Who owns a table, asked of the connected database.
//!
//! **On this engine, DDL is authorized by ownership and not by a privilege.**
//! Measured on 18.6, as a role holding `GRANT ALL PRIVILEGES ON own.t`:
//!
//! ```text
//! has_table_privilege('own.t', 'SELECT,INSERT,UPDATE,DELETE,REFERENCES,TRIGGER')  ->  t
//! ALTER TABLE own.t ADD COLUMN c int   ->  42501: must be owner of table t
//! CREATE INDEX ix_t ON own.t (v)       ->  42501: must be owner of table t
//! DROP TABLE own.t                     ->  42501: must be owner of table t
//! ```
//!
//! So the question is `pg_has_role(current_user, relowner, 'USAGE')`: is this
//! role the owner, or one that inherits the owner's privileges. Membership
//! granted `WITH INHERIT FALSE` is not enough.

use std::collections::BTreeSet;

use pbps_db::{Conn, DbError, Param};
use pbps_model::ObjectName;

/// What the query answers about one table.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct TableRights {
    /// Whether this role owns the table, or inherits its owner's privileges.
    ///
    /// The question `pg_has_role(current_user, relowner, 'USAGE')` asks, which
    /// is the same one the engine asks before it accepts an `ALTER TABLE`.
    owned: bool,

    /// The privileges effective on it, of the ones the query asks about.
    privileges: BTreeSet<String>,
}

/// The table question, for one list of `schema.name` pairs.
///
/// `pg_has_role(current_user, c.relowner, 'USAGE')` is the ownership question,
/// asked the way the engine asks it: `USAGE` on a role means holding that
/// role's privileges without `SET ROLE`, which is what makes a role that
/// inherits from the owner able to `ALTER` the table.
///
/// The kinds are the caller's, because the two lists ask about different things.
///
/// A **managed** table is an ordinary one (`r`), for the reason
/// [`crate::catalog`] filters on it: an index and a sequence are rows in
/// `pg_class` too, and a declared table whose name collides with one of them
/// must read as absent rather than as a table this role does not own. A
/// partitioned table is not a table this model can hold at all — the pull names
/// it as unexpressible rather than reading it.
///
/// A **referenced** target is not this project's, so what the model can hold
/// says nothing about it. Measured on 18.6, a foreign key into a partitioned
/// table is an ordinary declaration and is authorized on the parent:
///
/// ```text
/// CREATE TABLE app.child (..., pid integer REFERENCES shared.parent(id))
///   with shared.parent PARTITION BY RANGE (id)  ->  42501: permission denied for table parent
///   once REFERENCES is granted on it            ->  CREATE TABLE
/// ```
///
/// Read at `r` alone, that target came back *absent*, so no gap was reported
/// for a grant the very next `apply` needs — the under-demand this list exists
/// to remove.
fn table_question(count: usize, kinds: &[&str]) -> String {
    let kinds = kinds
        .iter()
        .map(|k| format!("'{k}'"))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "WITH wanted(schema_name, table_name) AS (VALUES {})
SELECT w.schema_name, w.table_name,
       c.oid IS NOT NULL AS present,
       pg_catalog.pg_has_role(current_user, c.relowner, 'USAGE') AS owned,
       pg_catalog.has_table_privilege(c.oid, 'SELECT') AS select_ok,
       pg_catalog.has_table_privilege(c.oid, 'INSERT') AS insert_ok,
       pg_catalog.has_table_privilege(c.oid, 'DELETE') AS delete_ok,
       pg_catalog.has_table_privilege(c.oid, 'REFERENCES') AS references_ok
  FROM wanted w
  LEFT JOIN pg_catalog.pg_namespace n ON n.nspname = w.schema_name
  LEFT JOIN pg_catalog.pg_class c
         ON c.relnamespace = n.oid AND c.relname = w.table_name AND c.relkind IN ({kinds})",
        values_list(count, 2)
    )
}

/// A table this project manages, or one of the two the tool owns: an ordinary
/// table, or a partitioned parent (#1170), whose partitions are ordinary.
const MANAGED_KINDS: [&str; 2] = ["r", "p"];

/// `($1::text), ($2::text)` — or `($1::text, $2::text), ($3::text, $4::text)`
/// for pairs.
///
/// The cast is not decoration: an untyped parameter inside a `VALUES` list has
/// no type the planner can infer, and the server refuses the statement with
/// `could not determine data type of parameter $1`.
pub(crate) fn values_list(rows: usize, columns: usize) -> String {
    (0..rows)
        .map(|row| {
            let cells: Vec<String> = (0..columns)
                .map(|col| format!("${}::text", row * columns + col + 1))
                .collect();
            format!("({})", cells.join(", "))
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// Ownership for standing RLS operations, using the effective-role predicate
/// the engine uses. Presence stays separate from a negative owner answer.
pub async fn table_ownership(
    conn: &mut Conn,
    tables: &[pbps_model::TableName],
) -> Result<Vec<(pbps_model::TableName, bool, bool)>, DbError> {
    let objects: Vec<_> = tables
        .iter()
        .map(|t| ObjectName {
            schema: t.schema.clone(),
            name: t.name.clone(),
        })
        .collect();
    Ok(read_tables(conn, &objects, &MANAGED_KINDS)
        .await?
        .into_iter()
        .map(|(object, present, rights)| {
            (
                pbps_model::TableName::new(object.schema, object.name),
                present,
                rights.owned,
            )
        })
        .collect())
}

async fn read_tables(
    conn: &mut Conn,
    objects: &[ObjectName],
    kinds: &[&str],
) -> Result<Vec<(ObjectName, bool, TableRights)>, DbError> {
    if objects.is_empty() {
        return Ok(Vec::new());
    }
    let params: Vec<Param<'_>> = objects
        .iter()
        .flat_map(|o| [Param::Str(o.schema.as_str()), Param::Str(o.name.as_str())])
        .collect();
    let rows = conn
        .query_with(&table_question(objects.len(), kinds), &params)
        .await?;
    rows.iter()
        .map(|row| {
            let object = ObjectName {
                schema: text(row, "schema_name")?,
                name: text(row, "table_name")?,
            };
            let present = flag(row, "present")?;
            let mut privileges = BTreeSet::new();
            for (column, name) in [
                ("select_ok", "SELECT"),
                ("insert_ok", "INSERT"),
                ("delete_ok", "DELETE"),
                ("references_ok", "REFERENCES"),
            ] {
                if optional_flag(row, column)?.unwrap_or(false) {
                    privileges.insert(name.to_owned());
                }
            }
            Ok((
                object,
                present,
                TableRights {
                    owned: optional_flag(row, "owned")?.unwrap_or(false),
                    privileges,
                },
            ))
        })
        .collect()
}

fn missing_column(column: &str) -> DbError {
    DbError::BadRow(format!(
        "the readiness query returned no `{column}`, which means the query and this code have \
         gone out of step"
    ))
}

pub(crate) fn text(row: &pbps_db::Row, column: &str) -> Result<String, DbError> {
    Ok(row
        .try_get::<&str>(column)?
        .ok_or_else(|| missing_column(column))?
        .to_owned())
}

fn flag(row: &pbps_db::Row, column: &str) -> Result<bool, DbError> {
    optional_flag(row, column)?.ok_or_else(|| missing_column(column))
}

fn optional_flag(row: &pbps_db::Row, column: &str) -> Result<Option<bool>, DbError> {
    row.try_get::<bool>(column)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every parameter in a generated `VALUES` list is numbered and cast. A
    /// missing cast is `could not determine data type of parameter $1` from the
    /// server, and a misnumbered one asks about the wrong name.
    #[test]
    fn the_bound_names_are_numbered_in_the_order_they_are_passed() {
        assert_eq!(values_list(1, 1), "($1::text)");
        assert_eq!(values_list(2, 1), "($1::text), ($2::text)");
        assert_eq!(
            values_list(2, 2),
            "($1::text, $2::text), ($3::text, $4::text)"
        );
    }

    /// No name reaches the server as text pasted into a statement. A schema
    /// called `a'; DROP` is a name this catalog can hold, and the only place a
    /// name appears in this statement is a placeholder.
    #[test]
    fn every_name_a_question_asks_about_is_bound() {
        let sql = table_question(3, &MANAGED_KINDS);
        let cells = values_list(3, 2);
        assert!(!cells.contains('\''), "{cells}");
        // Nothing but the generated cells sits between `VALUES` and the end of
        // the CTE, so there is no room for a pasted name.
        let after = sql.split("VALUES ").nth(1).expect("a VALUES list");
        assert!(after.starts_with(&cells), "{sql}");
    }

    /// The question `LEFT JOIN`s, so that a table which is not there comes back
    /// as a row saying so. An inner join would drop it, and an absent table
    /// would arrive as "nothing to report".
    #[test]
    fn a_table_that_is_absent_still_comes_back_as_a_row() {
        let sql = table_question(1, &MANAGED_KINDS);
        assert!(sql.contains("LEFT JOIN"), "{sql}");
        assert!(sql.contains("IS NOT NULL AS present"), "{sql}");
    }

    /// A managed table may be partitioned (#1170): asked at `r` alone, a
    /// managed parent read as absent.
    #[test]
    fn a_managed_table_may_be_partitioned() {
        let sql = table_question(1, &MANAGED_KINDS);
        assert!(sql.contains("c.relkind IN ('r', 'p')"), "{sql}");
    }

    /// Ownership is asked as the engine asks it, and about the table's own
    /// owner. Asking `pg_has_role(..., 'MEMBER')` instead would answer about a
    /// role this one can `SET ROLE` to without holding its privileges.
    #[test]
    fn ownership_is_asked_as_the_engine_asks_it() {
        let sql = table_question(1, &MANAGED_KINDS);
        assert!(
            sql.contains("pg_has_role(current_user, c.relowner, 'USAGE') AS owned"),
            "{sql}"
        );
    }
}
