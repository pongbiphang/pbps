//! What stands over a domain a plan tightens, read from the catalog
//! (DEC-1635.8, measured on PostgreSQL 16.15 and 18.6).
//!
//! A check added to a domain, and its NOT NULL, validate every column of the
//! domain and of the domains built on it. The engine refuses them, naming the
//! column, when an array or a composite holding the domain is a column
//! somewhere: `cannot alter type "d" because column "t.x" uses it`, over an
//! empty table too, and at `VALIDATE` as at `ADD`. Reading that here turns a
//! failure in the middle of an apply into a refusal by name before any
//! statement, and the same read names the tables the validation scans.

use pbps_db::{Conn, DbError, Param};
use pbps_model::TypeValueChange;
use pbps_model::{Change, ChangeSet, DomainDelta, DomainHalf, IdsFile, TypeRef};

/// The domains a plan tightens and what the validation reads.
#[derive(Debug, Default)]
pub struct Tightened {
    /// For each domain, the tables whose columns it or a domain built on it
    /// types: the tables `VALIDATE` scans under a lock held to commit.
    pub scans: Vec<(TypeRef, Vec<String>)>,
    /// Domains whose new checks are added `NOT VALID` under
    /// `revalidate: skip` (DEC-2563.13), with no NOT NULL to set: the engine
    /// reads no row of them.
    pub unscanned: Vec<TypeRef>,
}

impl Tightened {
    /// Per domain, not per step: a domain one of whose steps scans is not
    /// also said to validate no row, as when two of its checks call
    /// different rebuilt routines and only one skips (#3383 review).
    fn settled(mut self) -> Self {
        let scans = &self.scans;
        self.unscanned
            .retain(|domain| !scans.iter().any(|(scanned, _)| scanned == domain));
        self.unscanned.sort();
        self.unscanned.dedup();
        self
    }
}

/// The domain, its descendants, and every array or composite that holds one;
/// then the columns of tables that use either. `direct` marks the domains.
const STANDING: &str = "WITH RECURSIVE reach(oid, direct) AS (
        SELECT pg_catalog.to_regtype($1)::oid, true
        UNION
        SELECT x.oid, x.direct
          FROM reach r
         CROSS JOIN LATERAL (
              SELECT t.oid, r.direct
                FROM pg_catalog.pg_type t
               WHERE r.direct AND t.typtype = 'd' AND t.typbasetype = r.oid
              UNION ALL
              SELECT t.typarray, false
                FROM pg_catalog.pg_type t
               WHERE t.oid = r.oid AND t.typarray <> 0
              UNION ALL
              SELECT k.reltype, false
                FROM pg_catalog.pg_attribute a
                JOIN pg_catalog.pg_class k ON k.oid = a.attrelid AND k.relkind = 'c'
               WHERE a.atttypid = r.oid AND a.attnum > 0 AND NOT a.attisdropped
         ) AS x(oid, direct)
        WHERE r.oid IS NOT NULL
     )
     SELECT DISTINCT r.direct AS direct,
            pg_catalog.format('%I.%I', n.nspname, c.relname) AS tbl,
            CASE WHEN r.direct THEN '' ELSE a.attname::text END AS col
       FROM reach r
       JOIN pg_catalog.pg_attribute a
         ON a.atttypid = r.oid AND a.attnum > 0 AND NOT a.attisdropped
       JOIN pg_catalog.pg_class c
         ON c.oid = a.attrelid AND c.relkind IN ('r', 'p', 'm') AND NOT c.relispartition
       JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
      ORDER BY 1, 2, 3";

fn quoted(name: &TypeRef) -> Result<String, DbError> {
    let part = |ident: &str| crate::quote(ident).map_err(|e| DbError::Refused(e.to_string()));
    Ok(format!("{}.{}", part(name.schema())?, part(name.name())?))
}

/// Reads what stands over each domain whose `Tighten` half the plan holds, and
/// refuses one the engine would refuse. `stored` names a domain as the
/// database has it before the plan's renames.
pub async fn census(
    conn: &mut Conn,
    changes: &ChangeSet,
    stored: &IdsFile,
) -> Result<Tightened, DbError> {
    let mut out = Tightened::default();
    for planned in &changes.changes {
        let Change::TypeValue(TypeValueChange::AlterDomain {
            uid,
            name,
            from,
            to,
            half: DomainHalf::Tighten,
        }) = &planned.change
        else {
            continue;
        };
        if !DomainDelta::of(from, to).is_some_and(|delta| delta.tightens()) {
            continue;
        }
        let live = stored.types.get(uid).unwrap_or(name);
        let rows = conn
            .query_with(STANDING, &[Param::Str(&quoted(live)?)])
            .await?;
        let mut scans = Vec::new();
        let mut blocked = Vec::new();
        for row in &rows {
            let direct = row.try_get::<bool>("direct")?.unwrap_or(false);
            let table = row.try_get::<&str>("tbl")?.unwrap_or_default().to_owned();
            if direct {
                scans.push(table);
            } else {
                let column = row.try_get::<&str>("col")?.unwrap_or_default().to_owned();
                blocked.push(format!("{table}.{column}"));
            }
        }
        if !blocked.is_empty() {
            return Err(DbError::Refused(format!(
                "domain {domain} cannot take a new check or NOT NULL while an array or a \
                 composite of it is a column: {columns}. PostgreSQL refuses it over any table, \
                 empty or not (`cannot alter type \"{name}\" because column \"{first}\" uses \
                 it`). Stop using the domain there first",
                domain = live.shown(),
                columns = blocked.join(", "),
                name = live.name(),
                first = blocked[0],
            )));
        }
        // A check added `NOT VALID` reads no row; NOT NULL always does
        // (#3383 review). The array and composite refusal above still holds.
        let reads = planned.strategy.revalidate.reads_rows()
            || DomainDelta::of(from, to).is_some_and(|delta| delta.set_not_null);
        if reads {
            out.scans.push((live.clone(), scans));
        } else {
            out.unscanned.push(live.clone());
        }
    }
    Ok(out.settled())
}

/// The domains, by uid, that an array or a composite holds as a column of a
/// standing table, named by the live name the caller gives. A check or NOT NULL
/// added to one is refused by the engine in place, so the plan rebuilds it
/// (DEC-1635.9); the same read before any plan costs one query per domain.
pub async fn array_holders(
    conn: &mut Conn,
    domains: &[(pbps_model::Uid, TypeRef)],
) -> Result<std::collections::BTreeSet<pbps_model::Uid>, DbError> {
    let mut out = std::collections::BTreeSet::new();
    for (uid, name) in domains {
        let rows = conn
            .query_with(STANDING, &[Param::Str(&quoted(name)?)])
            .await?;
        let mut held = false;
        for row in &rows {
            held |= !row.try_get::<bool>("direct")?.unwrap_or(false);
        }
        if held {
            out.insert(uid.clone());
        }
    }
    Ok(out)
}

/// A domain check the engine has not validated: added `NOT VALID` and never
/// validated, by hand or by another tool.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotValid {
    pub domain: TypeRef,
    pub check: String,
    /// The statement that validates it, for a person to run.
    pub remedy: String,
}

/// Every domain check in the database that is `NOT VALID` (`convalidated`,
/// which `constraints_query` selects with each check). The model and a
/// declaration hold no validation (DEC-1635.4, DECISIONS 251), so such a check
/// compares equal to its declaration; the plan says so (DEC-1635.8).
pub async fn not_valid(conn: &mut Conn) -> Result<Vec<NotValid>, DbError> {
    let rows = conn
        .query(
            "SELECT n.nspname::text AS schema, t.typname::text AS name, c.conname::text AS check
               FROM pg_catalog.pg_constraint c
               JOIN pg_catalog.pg_type t ON t.oid = c.contypid AND t.typtype = 'd'
               JOIN pg_catalog.pg_namespace n ON n.oid = t.typnamespace
              WHERE c.contype = 'c' AND NOT c.convalidated
              ORDER BY 1, 2, 3",
        )
        .await?;
    let mut out = Vec::new();
    for row in &rows {
        let schema = row.try_get::<&str>("schema")?.unwrap_or_default();
        let name = row.try_get::<&str>("name")?.unwrap_or_default();
        let check = row.try_get::<&str>("check")?.unwrap_or_default();
        let Ok(domain) = TypeRef::new(schema, name) else {
            continue;
        };
        // Printed for a person to run, so spelled to run as printed and to
        // print inertly (#3383 review).
        let shown =
            |ident: &str| crate::quote_shown(ident).map_err(|e| DbError::Refused(e.to_string()));
        let remedy = format!(
            "ALTER DOMAIN {}.{} VALIDATE CONSTRAINT {};",
            shown(domain.schema())?,
            shown(domain.name())?,
            shown(check)?
        );
        out.push(NotValid {
            domain,
            check: check.to_owned(),
            remedy,
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_domain_one_step_scans_is_not_also_said_to_validate_no_row() {
        let label = TypeRef::new("app", "label").unwrap();
        let other = TypeRef::new("app", "other").unwrap();
        let settled = Tightened {
            scans: vec![(label.clone(), vec!["app.t".to_owned()])],
            unscanned: vec![label.clone(), other.clone(), other.clone()],
        }
        .settled();
        assert_eq!(settled.scans.len(), 1);
        // Negative: a domain no step scans is still listed, once.
        assert_eq!(settled.unscanned, vec![other]);
    }
}
