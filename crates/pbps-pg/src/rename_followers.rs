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
//!   (`refobjsubid = attnum`), also in every table below the relation
//!   (`pg_inherits`: a view over a partition holds its edge on the partition).
//!   An edge to the relation as a whole is not rewritten by it.
//! - A **table** rename or move travels along the whole-relation edges, the
//!   edges to the row type and its array type held by the rule, routine or
//!   trigger itself (a cast, a parameter, `RETURNS app.t`), and a column edge
//!   **only if** the depender's stored tree names the table (`:relid <oid>`):
//!   a field read of a row has the edge of a column read but not the table in
//!   its range table, and keeps its text. A **move** also follows the edges to
//!   the table's indexes and owned and identity sequences.
//! - Not followed: a view's own column (`ARRAY[]::app.t[]` has no edge in its
//!   rule and no table in its tree, so it is left to `apply`) and a user rule.
//!
//! DEC-3325.12 has the reasons and the count of what is left to `apply`.
//!
//! The rows are kept apart from the question of which of them are modules
//! ([`Edge::module`]): another caller can read the same rows for the parts of
//! a table, which fail the same way through another comparison.

use pbps_db::impact::{ImpactError, RenameTarget};
use pbps_db::{Conn, DbError};
use pbps_dialect::DialectError;
use pbps_model::plan_names::{At, PlanNames};
use pbps_model::{Change, ModuleId, ModuleKind, TableChange, TableName};
use std::collections::BTreeSet;

use crate::emit::qualified;
use crate::impact::{carried_module, referrer_rows};

/// Whether the node text `$tree` holds a range-table entry of the relation
/// `$oid`. The oid is followed by a space in every tree this was measured on
/// (16.15 and 18.6); the delimiter keeps `:relid 123` from matching
/// `:relid 1234`. A `NULL` tree (a trigger without `WHEN`) is `NULL`, not true.
macro_rules! names_relation {
    ($tree:expr, $oid:expr) => {
        concat!(
            "position(':relid ' || (",
            $oid,
            ")::text || ' ' IN (",
            $tree,
            ")) > 0"
        )
    };
}

/// The same predicate with `$1` the tree text and `$2` the oid, for the test
/// that pins its delimiter on the text a real server prints.
pub const NAMES_RELATION: &str = names_relation!("$1::text", "$2::oid");

/// Every target asked at once. `$1` is a JSON array of `{ord, rel, col, moves}`,
/// so that no name is spliced into the statement and the number of targets does
/// not change its shape. A target the catalog does not know still produces a
/// row, flagged `unresolved`: absent is not empty.
///
/// The `key` rows are what `pg_depend` is joined on, so that the join is one
/// equality on `(refclassid, refobjid)` and no `OR`, and stays a hash join (the
/// `OR` form was measured 5-8 times slower on 300 routines): the relation; for
/// a whole-table target its row type and that type's array type; and for a
/// whole-table target the plan **moves to another schema**, its indexes and
/// its owned and identity sequences.
///
/// The one filter is on the relation key's column edges of a whole-table
/// target (`refobjsubid > 0`); it is null-safe, so the row of an unresolved
/// target passes it. A field read of a row (`(r).a`) has the very edge
/// of a column read (`SELECT a FROM app.t`), and only the second keeps its text
/// under a rename; the edge cannot tell them apart, the depender's stored tree
/// can: a column read puts the relation in the range table, a field read puts
/// the other view there. So the edge is followed only when the tree of the
/// rule, routine or trigger holds `:relid <oid of the target>` ([`NAMES_RELATION`]).
/// The depender is read by its own oid, so a user rule on a view is never
/// consulted. Whole-relation edges, type edges and a move's index and sequence
/// edges are never filtered.
///
/// **A miss, never a refusal:** if a server prints the tree in another form,
/// nothing matches, the column edges are not followed, and the module is left
/// to `apply`'s comparison. An unchanged module is never refused for it, and the
/// matrix tests on both servers are what notice (DEC-3325.12).
const EDGES: &str = concat!(
    "\
WITH RECURSIVE asked AS (
  SELECT q.ord, q.col, q.moves, pg_catalog.to_regclass(q.rel)::oid AS rel
    FROM pg_catalog.jsonb_to_recordset(($1::text)::jsonb)
           AS q(ord int4, rel text, col text, moves bool)
), tree(ord, col, moves, rel) AS (
  SELECT ord, col, moves, rel FROM asked
  UNION ALL
  SELECT t.ord, t.col, t.moves, i.inhrelid
    FROM tree t
    JOIN pg_catalog.pg_inherits i ON i.inhparent = t.rel
   WHERE t.col IS NOT NULL
), target AS (
  SELECT t.ord, t.rel, t.moves,
         CASE WHEN t.col IS NULL THEN 0 ELSE a.attnum::int4 END AS attnum
    FROM tree t
    LEFT JOIN pg_catalog.pg_attribute a
      ON a.attrelid = t.rel AND a.attname = t.col AND NOT a.attisdropped
), key AS (
  SELECT t.ord, t.rel, t.attnum,
         'pg_catalog.pg_class'::regclass::oid AS cls, t.rel AS obj
    FROM target t
  UNION ALL
  SELECT t.ord, t.rel, t.attnum,
         'pg_catalog.pg_type'::regclass::oid, k.k
    FROM target t
    JOIN pg_catalog.pg_class c ON c.oid = t.rel
    JOIN pg_catalog.pg_type ty ON ty.oid = c.reltype
   CROSS JOIN LATERAL (VALUES (ty.oid), (ty.typarray)) AS k(k)
   WHERE t.attnum = 0 AND k.k <> 0
  UNION ALL
  SELECT t.ord, t.rel, t.attnum,
         'pg_catalog.pg_class'::regclass::oid, i.indexrelid
    FROM target t
    JOIN pg_catalog.pg_index i ON i.indrelid = t.rel
   WHERE t.attnum = 0 AND t.moves
  UNION ALL
  SELECT t.ord, t.rel, t.attnum,
         'pg_catalog.pg_class'::regclass::oid, s.oid
    FROM target t
    JOIN pg_catalog.pg_depend o
      ON o.refclassid = 'pg_catalog.pg_class'::regclass
     AND o.refobjid = t.rel
     AND o.classid = 'pg_catalog.pg_class'::regclass
     AND o.deptype IN ('a', 'i')
    JOIN pg_catalog.pg_class s ON s.oid = o.objid AND s.relkind = 'S'
   WHERE t.attnum = 0 AND t.moves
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
        concat!(
            "
 WHERE NOT COALESCE(k.attnum = 0 AND d.refobjsubid > 0
            AND d.classid IN ('pg_catalog.pg_rewrite'::regclass,
                              'pg_catalog.pg_proc'::regclass,
                              'pg_catalog.pg_trigger'::regclass)
            AND NOT COALESCE(",
            names_relation!(
                "CASE d.classid
                    WHEN 'pg_catalog.pg_rewrite'::regclass
                    THEN (SELECT r3.ev_action::text FROM pg_catalog.pg_rewrite r3
                           WHERE r3.oid = d.objid)
                    WHEN 'pg_catalog.pg_proc'::regclass
                    THEN (SELECT p3.prosqlbody::text FROM pg_catalog.pg_proc p3
                           WHERE p3.oid = d.objid)
                    WHEN 'pg_catalog.pg_trigger'::regclass
                    THEN (SELECT g3.tgqual::text FROM pg_catalog.pg_trigger g3
                           WHERE g3.oid = d.objid)
                  END",
                "k.obj"
            ),
            ", false), false)"
        )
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

/// The tables the plan moves to another schema, by the name each has at the
/// start: what `ALTER TABLE ... SET SCHEMA` takes along with the relation
/// (its indexes and owned sequences) is read for these and for no rename that
/// keeps the schema.
#[must_use]
pub fn moved_tables(names: &PlanNames<'_>) -> BTreeSet<TableName> {
    names
        .changes()
        .iter()
        .filter_map(|p| {
            let Change::Table(TableChange::RenameTable { uid, .. }) = &p.change else {
                return None;
            };
            let from = names.table_at(uid, At::Start)?;
            let to = names.table_at(uid, At::End)?;
            (from.schema != to.schema).then(|| from.clone())
        })
        .collect()
}

/// The edges the renames of `targets` travel along, in one statement.
/// `moved` is [`moved_tables`] of the same plan.
///
/// Read-only; the caller's transaction decides what snapshot it reads. A
/// target that is not in the catalog, or a column that is not in its table, is
/// an error and never "no edges".
pub async fn edges(
    conn: &mut Conn,
    targets: &[RenameTarget],
    moved: &BTreeSet<TableName>,
) -> Result<Vec<Edge>, ImpactError> {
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
            "moves": matches!(target, RenameTarget::Table(table) if moved.contains(table)),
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
