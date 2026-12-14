//! The catalog edges a plan's renames travel along (#3325).
//!
//! A rename on this engine rewrites what the catalog holds an edge for, and
//! nothing else (`impact`'s module documentation measures it). A view, a
//! `BEGIN ATOMIC` routine or a trigger over the renamed column is therefore
//! rewritten under the declarations' feet: the declarations still hold the old
//! text, the plan says nothing about the module, and `apply` finds out only
//! when its own read-back disagrees with what the plan approved.
//!
//! This module reads those edges for **every rename of a plan in one
//! statement**. `impact::rename_impact` asks one target at a time and also
//! scans every routine body for text; a plan with hundreds of renames would
//! pay both hundreds of times (measured, about 59 ms a target on a schema of
//! 300 routines), and the text half only feeds an advisory, never a refusal.
//!
//! # What an edge is, by target
//!
//! - A **column** rename travels along the edges that name that column
//!   (`refobjsubid = attnum`). An edge to the relation as a whole (`0`: a
//!   `count(*)` view, a trigger with no column in it) is not rewritten by a
//!   column rename, measured on 16.15 and 18.6. The column is also looked up
//!   in every table below the relation (`pg_inherits`): a partition's own
//!   column is renamed with the parent's, and a view over the partition holds
//!   its edge on the partition, not the parent.
//! - A **table** rename, or a move to another schema, travels along every edge
//!   to the relation, whole or per column: a view's text names the table, so
//!   a table rename rewrites each view over it. It also travels along the
//!   edges to the table's **row type** and that type's array type, which a
//!   cast, a parameter, `RETURNS app.t` or `app.t[]` holds in place of an edge
//!   to the relation (`pg_type`, not `pg_class`): the same rewrite, or a
//!   routine whose identity names the table, reaches them (measured on 16.15
//!   and 18.6). A column rename does not: the row type's name is not in
//!   the column's, and a cast of it reads the same afterwards.
//!
//! The rows are kept apart from the question of which of them are modules
//! ([`Edge::module`]): another caller can read the same rows for the parts of
//! a table, which fail the same way through another comparison.

use pbps_db::impact::{ImpactError, RenameTarget};
use pbps_db::{Conn, DbError};
use pbps_dialect::DialectError;
use pbps_model::{ModuleId, ModuleKind};

use crate::emit::qualified;
use crate::impact::{carried_module, referrer_rows};

/// Every target asked at once. `$1` is a JSON array of `{ord, rel, col}`, so
/// that no name is spliced into the statement and the number of targets does
/// not change its shape. A target the catalog does not know still produces a
/// row, flagged `unresolved`: absent is not empty.
///
/// The `key` rows are what `pg_depend` is joined on: the relation, and for a
/// whole-table target its row type and that type's array type. One equality on
/// `(refclassid, refobjid)` and no `OR`, so the join stays a hash join: the
/// `OR` form of the same rule was measured 5-8 times slower on 300 routines.
const EDGES: &str = concat!(
    "\
WITH RECURSIVE asked AS (
  SELECT q.ord, q.col, pg_catalog.to_regclass(q.rel)::oid AS rel
    FROM pg_catalog.jsonb_to_recordset(($1::text)::jsonb) AS q(ord int4, rel text, col text)
), tree(ord, col, rel) AS (
  SELECT ord, col, rel FROM asked
  UNION ALL
  SELECT t.ord, t.col, i.inhrelid
    FROM tree t
    JOIN pg_catalog.pg_inherits i ON i.inhparent = t.rel
   WHERE t.col IS NOT NULL
), target AS (
  SELECT t.ord, t.rel,
         CASE WHEN t.col IS NULL THEN 0 ELSE a.attnum::int4 END AS attnum
    FROM tree t
    LEFT JOIN pg_catalog.pg_attribute a
      ON a.attrelid = t.rel AND a.attname = t.col AND NOT a.attisdropped
), key AS (
  SELECT ord, rel, attnum,
         'pg_catalog.pg_class'::regclass::oid AS cls, rel AS obj
    FROM target
  UNION ALL
  SELECT t.ord, t.rel, t.attnum,
         'pg_catalog.pg_type'::regclass::oid, k.k
    FROM target t
    JOIN pg_catalog.pg_class c ON c.oid = t.rel
    JOIN pg_catalog.pg_type ty ON ty.oid = c.reltype
   CROSS JOIN LATERAL (VALUES (ty.oid), (ty.typarray)) AS k(k)
   WHERE t.attnum = 0 AND k.k <> 0
)
",
    referrer_rows!(
        ",
       k.ord AS ord,
       (k.rel IS NULL OR k.attnum IS NULL) AS unresolved",
        "key k
  LEFT JOIN pg_catalog.pg_depend d
    ON d.refclassid = k.cls
   AND d.refobjid = k.obj
   AND d.deptype <> 'i'
   AND (k.attnum = 0 OR d.refobjsubid = k.attnum)",
        ""
    )
);

/// One catalog object the rename of one target reaches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edge {
    /// The index in the list of targets asked.
    pub target: usize,
    /// The engine's own description of the object.
    pub described: String,
    module: Option<(ModuleKind, ModuleId)>,
}

impl Edge {
    /// An edge as a reader of the catalog builds it; public so that a caller's
    /// tests can stand in for the catalog.
    #[must_use]
    pub fn new(
        target: usize,
        described: impl Into<String>,
        module: Option<(ModuleKind, ModuleId)>,
    ) -> Self {
        Self {
            target,
            described: described.into(),
            module,
        }
    }

    /// The module this edge makes follow the rename, if it is one: a view
    /// (through its `_RETURN` rule), a routine or a trigger.
    ///
    /// A user rule on a view is not: it hangs off the view and moves the
    /// view's text only through the view's own `_RETURN` edge, and a view
    /// that reads other columns does not move for it. A materialized view, a
    /// constraint, an index, a default and a policy have no module key.
    #[must_use]
    pub fn module(&self) -> Option<&(ModuleKind, ModuleId)> {
        self.module.as_ref()
    }
}

/// The edges the renames of `targets` travel along, in one statement.
///
/// Read-only; the caller's transaction decides what snapshot it reads. A
/// target that is not in the catalog, or a column that is not in its table, is
/// an error and never "no edges".
pub async fn edges(conn: &mut Conn, targets: &[RenameTarget]) -> Result<Vec<Edge>, ImpactError> {
    if targets.is_empty() {
        return Ok(Vec::new());
    }
    let mut asked = Vec::with_capacity(targets.len());
    for (ord, target) in targets.iter().enumerate() {
        if matches!(target, RenameTarget::Module(_)) {
            return Err(ImpactError::Name(DialectError::Invalid {
                dialect: crate::types::DIALECT,
                message: format!("{target} is not a rename target on this engine"),
            }));
        }
        asked.push(serde_json::json!({
            "ord": ord,
            "rel": qualified(target.table())?,
            "col": target.column(),
        }));
    }
    let asked = serde_json::Value::Array(asked).to_string();
    let mut out = Vec::new();
    for row in conn.query_with(EDGES, &[asked.as_str().into()]).await? {
        let ord = row
            .try_get::<i32>("ord")?
            .and_then(|ord| usize::try_from(ord).ok())
            .and_then(|ord| targets.get(ord).map(|target| (ord, target)));
        let Some((ord, target)) = ord else {
            return Err(ImpactError::Query(DbError::Refused(
                "a rename edge came back for a target that was not asked".to_owned(),
            )));
        };
        if row.try_get::<bool>("unresolved")?.unwrap_or(true) {
            return Err(ImpactError::Name(DialectError::Invalid {
                dialect: crate::types::DIALECT,
                message: format!(
                    "{target} is not in this database, so what a rename of it would reach \
                     cannot be read"
                ),
            }));
        }
        // A target with no edge at all comes back as one row of NULLs.
        let Some(described) = row.try_get::<&str>("described")? else {
            continue;
        };
        let (what, module) = carried_module(&row, target)?;
        out.push(Edge {
            target: ord,
            described: described.to_owned(),
            module: module.filter(|_| what != "rule"),
        });
    }
    Ok(out)
}
