//! Readiness questions only a connection can answer (SPEC §14.1).
//!
//! What the deployment role may do is not asked here (DEC-3443.1): the engine
//! checks each statement, and `apply` reports what it refuses. SPEC 9.5 says
//! what the account needs.

use pbps_db::{Conn, DbError, Param};

use crate::ownership::{text, values_list};

mod identity;
mod partitions;

pub use partitions::partition_runway;

/// The server's version, both as a person reads it and as a comparison does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Version {
    /// `18.6 (Debian 18.6-1.pgdg13+2)` — what `doctor` prints.
    pub text: String,
    /// `180006` — `server_version_num`, which is major * 10000 + minor.
    ///
    /// The number, not the text, is what a gate compares. ADR-0010's amendment
    /// puts `maintain` at PostgreSQL 17 and up as a *connected* check, because
    /// the model has no server version; #81 writes that refusal and reads this.
    /// Parsing the text for it would mean parsing `18.6 (Debian ...)`, and the
    /// engine already offers the number.
    pub number: i32,
}

const SERVER_VERSION: &str = "\
SELECT current_setting('server_version') AS version_text,
       current_setting('server_version_num')::int AS version_number";

/// What the server says it is.
pub async fn server_version(conn: &mut Conn) -> Result<Version, DbError> {
    let rows = conn.query(SERVER_VERSION).await?;
    let row = rows
        .first()
        .ok_or_else(|| DbError::BadRow("the server reported no version".into()))?;
    Ok(Version {
        text: row
            .try_get::<&str>("version_text")?
            .ok_or_else(|| DbError::BadRow("`server_version` is unexpectedly NULL".into()))?
            .to_owned(),
        number: row
            .try_get::<i32>("version_number")?
            .ok_or_else(|| DbError::BadRow("`server_version_num` is unexpectedly NULL".into()))?,
    })
}

/// Which of `schemas` this database does not have, sorted.
///
/// `pg_namespace` is readable by every role, so a schema this role cannot
/// enter is still present: absent is never how an unreadable one reads.
pub async fn absent_schemas(conn: &mut Conn, schemas: &[String]) -> Result<Vec<String>, DbError> {
    if schemas.is_empty() {
        return Ok(Vec::new());
    }
    let sql = format!(
        "WITH wanted(schema_name) AS (VALUES {})
SELECT w.schema_name FROM wanted w
 WHERE NOT EXISTS (SELECT 1 FROM pg_catalog.pg_namespace n
                    WHERE n.nspname OPERATOR(pg_catalog.=) w.schema_name)",
        values_list(schemas.len(), 1)
    );
    let params: Vec<Param<'_>> = schemas.iter().map(|s| Param::Str(s.as_str())).collect();
    let mut absent = conn
        .query_with(&sql, &params)
        .await?
        .iter()
        .map(|row| text(row, "schema_name"))
        .collect::<Result<Vec<_>, _>>()?;
    absent.sort();
    Ok(absent)
}

/// The role the connection runs as, for a report to show.
pub async fn account(conn: &mut Conn) -> Result<String, DbError> {
    let rows = conn
        .query("SELECT current_user::pg_catalog.text AS account")
        .await?;
    let row = rows
        .first()
        .ok_or_else(|| DbError::BadRow("the account question returned no row".into()))?;
    text(row, "account")
}
