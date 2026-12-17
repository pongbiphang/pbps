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
//!   (`pg_inherits`: a view over a partition holds its edge on the partition),
//!   less a partition the plan has already detached or dropped when the rename
//!   runs ([`tables_gone_by_the_rename`]). An edge to the relation as a whole is
//!   not rewritten by it.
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
use pbps_model::{
    Change, ColumnChange, ColumnRef, ModuleId, ModuleKind, PartitionChange, Schema, TableChange,
    TableName, Uid,
};
use std::collections::{BTreeMap, BTreeSet};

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

/// Every target asked at once. `$1` is one JSON document: `asked`, an array of
/// `{ord, rel, col, moves, list}`, and `lists`, the distinct lists of partitions
/// that have left a target's table, each once, which a target names by its
/// position (`list`, or null). So no name is spliced into the statement, the
/// number of targets does not change its shape, and a list shared by many
/// renames of one parent is resolved once and not once per rename. A target the catalog does not know still produces a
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
WITH RECURSIVE doc AS (
  SELECT ($1::text)::jsonb AS j
), gone AS (
  SELECT l.n - 1 AS list, pg_catalog.to_regclass(x)::oid AS rel
    FROM doc, pg_catalog.jsonb_array_elements(doc.j -> 'lists') WITH ORDINALITY AS l(names, n),
         pg_catalog.jsonb_array_elements_text(l.names) AS x
), asked AS (
  SELECT q.ord, q.col, q.moves, pg_catalog.to_regclass(q.rel)::oid AS rel, q.list
    FROM doc,
         pg_catalog.jsonb_to_recordset(doc.j -> 'asked')
           AS q(ord int4, rel text, col text, moves bool, list int4)
), tree(ord, col, moves, rel, list) AS (
  SELECT ord, col, moves, rel, list FROM asked
  UNION ALL
  SELECT t.ord, t.col, t.moves, i.inhrelid, t.list
    FROM tree t
    JOIN pg_catalog.pg_inherits i ON i.inhparent = t.rel
   WHERE t.col IS NOT NULL
     AND NOT EXISTS (SELECT 1 FROM gone g WHERE g.list = t.list AND g.rel = i.inhrelid)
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

/// The partitions each target's walk skips: every distinct list once, and for
/// each target the position of its list, if any ([`tables_gone_by_the_rename`]).
///
/// Lists are made per *snapshot* of a parent (a detach, a drop or an attach
/// between two renames makes another), not per target: P partitions and C renamed
/// columns of one parent hold P names, not P x C.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Gone {
    /// The lists, by start name; none is empty.
    pub lists: Vec<Vec<TableName>>,
    /// For each target, its list in `lists`.
    pub of: Vec<Option<usize>>,
}

impl Gone {
    /// The tables the walk of target `at` skips.
    #[must_use]
    pub fn list(&self, at: usize) -> &[TableName] {
        self.of
            .get(at)
            .copied()
            .flatten()
            .and_then(|list| self.lists.get(list))
            .map_or(&[], Vec::as_slice)
    }
}

/// What has left one parent so far, by identity, at its start name, and the
/// place its current snapshot has in [`Gone::lists`] once a rename asked for it.
#[derive(Default)]
struct Left<'a> {
    tables: BTreeMap<&'a Uid, &'a TableName>,
    listed: Option<usize>,
}

/// For each target, the tables below its relation in the catalog that the plan
/// has already taken out of it when the rename runs, by the name each has at the
/// start (empty for every other target).
///
/// The statement walks `pg_inherits` as the database holds it, which is the
/// membership before the plan. A partition the plan detaches or drops *before*
/// the rename is no longer renamed with its parent's column, so a view that
/// reads it keeps its text; this list is what the statement does not walk
/// through. It is read off the plan in one pass, in the plan's order: a
/// partition of the baseline that the plan detaches or drops has left when a
/// later step renames the column, and one detached after the rename was renamed
/// along with it. A partition the plan attaches again counts as a member once
/// more, whatever it is attached to: walking it is the catalog's answer, and
/// the over-refusal a re-parenting would make is one the model cannot express
/// in one plan (DEC-3325.11).
///
/// A partition the plan attaches before the rename is not added: the walk would
/// need the column's name in that table at the start, and a miss there is
/// the stated direction, left to `apply` (DEC-3325.11).
#[must_use]
pub fn tables_gone_by_the_rename(
    names: &PlanNames<'_>,
    targets: &[RenameTarget],
    baseline: &Schema,
) -> Gone {
    let mut out = Gone {
        lists: Vec::new(),
        of: vec![None; targets.len()],
    };
    // The column targets, found once: a plan of many renames looks each rename
    // up here, not in the whole list. Nothing of the baseline is read until a
    // step of the plan asks for one table of it, so the cost is the plan's and
    // not the schema's.
    let mut asked: BTreeMap<&ColumnRef, usize> = BTreeMap::new();
    for (at, target) in targets.iter().enumerate() {
        if let RenameTarget::Column(c) = target {
            asked.entry(c).or_insert(at);
        }
    }
    // A plan that renames no column walks no membership.
    if asked.is_empty() {
        return out;
    }
    let asked_parents: BTreeSet<&TableName> = asked.keys().map(|c| &c.table).collect();
    // `home` finds the parent of one that comes back.
    let mut left: BTreeMap<&TableName, Left<'_>> = BTreeMap::new();
    let mut home: BTreeMap<&Uid, &TableName> = BTreeMap::new();
    for planned in names.changes() {
        if let Change::Partition(PartitionChange::DetachPartition { uid, .. })
        | Change::Table(TableChange::DropTable { uid, .. }) = &planned.change
        {
            let start = names.table_at(uid, At::Start);
            let parent = start
                .and_then(|start| baseline.tables.get(start))
                .and_then(|table| table.partition_of.as_ref())
                .map(|of| &of.parent)
                .filter(|parent| asked_parents.contains(parent));
            if let (Some(start), Some(parent)) = (start, parent) {
                let now = left.entry(parent).or_default();
                if now.tables.insert(uid, start).is_none() {
                    now.listed = None;
                }
                home.insert(uid, parent);
            }
        } else if let Change::Partition(PartitionChange::AttachPartition { uid, .. }) =
            &planned.change
        {
            if let Some(now) = home.remove(uid).and_then(|parent| left.get_mut(parent))
                && now.tables.remove(uid).is_some()
            {
                now.listed = None;
            }
        } else if let Change::Column(ColumnChange::RenameColumn { uid, .. }) = &planned.change {
            let target = names
                .column_at(uid, At::Start)
                .and_then(|(owner, column)| Some(names.table_at(owner, At::Start)?.column(column)));
            // Taken out: the first rename of a target is the one that answers.
            let Some((target, at)) = target.and_then(|t| asked.remove_entry(&t)) else {
                continue;
            };
            let Some(now) = left.get_mut(&target.table).filter(|n| !n.tables.is_empty()) else {
                continue;
            };
            // One list per snapshot, made when a rename first asks for it.
            let list = *now.listed.get_or_insert_with(|| {
                out.lists
                    .push(now.tables.values().map(|&name| name.clone()).collect());
                out.lists.len() - 1
            });
            out.of[at] = Some(list);
        }
    }
    out
}

/// The edges the renames of `targets` travel along, in one statement.
/// `moved` is [`moved_tables`] of the same plan; `gone` is
/// [`tables_gone_by_the_rename`] (`Gone::default()` for none).
///
/// Read-only; the caller's transaction decides what snapshot it reads. A
/// target that is not in the catalog, or a column that is not in its table, is
/// an error and never "no edges".
pub async fn edges(
    conn: &mut Conn,
    targets: &[RenameTarget],
    moved: &BTreeSet<TableName>,
    gone: &Gone,
) -> Result<Vec<Edge>, ImpactError> {
    if targets.is_empty() {
        return Ok(Vec::new());
    }
    let asked = asked_document(targets, moved, gone)?;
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

/// The one JSON text parameter of [`EDGES`]: the targets, and the distinct lists
/// of [`Gone`] once each.
fn asked_document(
    targets: &[RenameTarget],
    moved: &BTreeSet<TableName>,
    gone: &Gone,
) -> Result<String, ImpactError> {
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
            "list": gone.of.get(ord).copied().flatten(),
            "rel": qualified(target.table())?,
            "col": target.column(),
            "moves": matches!(target, RenameTarget::Table(table) if moved.contains(table)),
        }));
    }
    let lists = gone
        .lists
        .iter()
        .map(|tables| tables.iter().map(qualified).collect::<Result<Vec<_>, _>>())
        .collect::<Result<Vec<_>, _>>()?;
    Ok(serde_json::json!({ "asked": asked, "lists": lists }).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use pbps_model::{
        Column, IdsFile, PartitionBound, PartitionBy, PartitionOf, PlannedChange, Table,
    };

    fn table(name: &str) -> TableName {
        TableName::new("app", name)
    }

    fn uid(text: &str) -> Uid {
        text.parse().unwrap()
    }

    fn plain() -> Table {
        let mut shape = Table::default();
        for column in ["k", "n"] {
            shape
                .columns
                .insert(column.into(), Column::new("integer".parse().unwrap()));
        }
        shape
    }

    fn child(parent: &str) -> Table {
        Table {
            partition_of: Some(PartitionOf {
                parent: table(parent),
                bound: PartitionBound::Default,
                columns: Default::default(),
            }),
            ..Default::default()
        }
    }

    /// `app.p` partitioned, with the partitions `app.a` and `app.b`; the ids
    /// say the plan's final names (the column `n` of `app.p` ends as `m`).
    fn baseline() -> (Schema, IdsFile, IdsFile) {
        let mut parent = plain();
        parent.partition_by = Some(PartitionBy {
            external: false,
            columns: vec!["k".into()],
            strategy: Default::default(),
        });
        let schema = Schema {
            tables: [
                (table("p"), parent),
                (table("a"), child("p")),
                (table("b"), child("p")),
            ]
            .into(),
            ..Default::default()
        };
        let ids = IdsFile {
            tables: [
                (uid("t_aaaaaa"), table("p")),
                (uid("t_bbbbbb"), table("a")),
                (uid("t_cccccc"), table("b")),
            ]
            .into(),
            columns: [
                (uid("c_aaaaaa"), table("p").column("k")),
                (uid("c_bbbbbb"), table("p").column("n")),
            ]
            .into(),
            ..Default::default()
        };
        let mut after = ids.clone();
        after
            .columns
            .insert(uid("c_bbbbbb"), table("p").column("m"));
        (schema, ids, after)
    }

    fn detach(name: &str, id: &str) -> Change {
        Change::Partition(PartitionChange::DetachPartition {
            uid: uid(id),
            table: table(name),
            parent: table("p"),
            names: vec![],
            shape: Box::new(plain()),
        })
    }

    fn attach(name: &str, id: &str) -> Change {
        Change::Partition(PartitionChange::AttachPartition {
            uid: uid(id),
            table: table(name),
            parent: table("p"),
            bound: PartitionBound::Default,
            key: vec![],
            shape: Box::new(plain()),
            rehearsal: None,
        })
    }

    fn drop_partition(name: &str, id: &str) -> Change {
        Change::Table(TableChange::DropTable {
            uid: uid(id),
            name: table(name),
            detach_from: Some(table("p")),
        })
    }

    fn rename() -> Change {
        Change::Column(ColumnChange::RenameColumn {
            uid: uid("c_bbbbbb"),
            table: table("p"),
            from: "n".into(),
            to: "m".into(),
            table_was: None,
        })
    }

    /// What the plan has taken out of `app.p` when it renames `n`, by start name.
    fn gone(changes: Vec<Change>) -> Vec<Vec<TableName>> {
        gone_with(changes, |_| {})
    }

    /// [`gone`] over final ids the caller has adjusted for the renames and
    /// creates its changes make.
    fn gone_with(changes: Vec<Change>, ids: impl FnOnce(&mut IdsFile)) -> Vec<Vec<TableName>> {
        let (before, _, mut after) = baseline();
        ids(&mut after);
        for change in &changes {
            if let Change::Table(TableChange::DropTable { uid, .. }) = change {
                after.tables.remove(uid);
            }
        }
        let changes: Vec<_> = changes.into_iter().map(PlannedChange::new).collect();
        let names = PlanNames::of(&changes, &after).unwrap();
        let targets = crate::impact::rename_targets(&names);
        // The answer for the column targets only: a table rename is a target too.
        let gone = tables_gone_by_the_rename(&names, &targets, &before);
        targets
            .iter()
            .enumerate()
            .filter(|(_, target)| matches!(target, RenameTarget::Column(_)))
            .map(|(at, _)| gone.list(at).to_vec())
            .collect()
    }

    #[test]
    fn a_partition_detached_before_the_rename_is_not_walked() {
        assert_eq!(
            gone(vec![detach("a", "t_bbbbbb"), rename()]),
            vec![vec![table("a")]]
        );
        // A drop of the partition leaves its parent the same way.
        assert_eq!(
            gone(vec![drop_partition("a", "t_bbbbbb"), rename()]),
            vec![vec![table("a")]]
        );
    }

    #[test]
    fn membership_is_read_at_the_step_of_the_rename_and_not_at_the_end() {
        // Negative: detached after the rename, it was renamed along with it.
        assert_eq!(
            gone(vec![rename(), detach("a", "t_bbbbbb")]),
            vec![Vec::<TableName>::new()]
        );
        assert_eq!(
            gone(vec![rename(), drop_partition("a", "t_bbbbbb")]),
            vec![Vec::<TableName>::new()]
        );
        // Negative: a partition that stays is walked, and so is one the plan
        // leaves alone while another goes.
        assert_eq!(gone(vec![rename()]), vec![Vec::<TableName>::new()]);
        assert_eq!(
            gone(vec![detach("b", "t_cccccc"), rename()]),
            vec![vec![table("b")]]
        );
    }

    #[test]
    fn a_partition_that_comes_back_before_the_rename_is_walked_again() {
        // Detached and attached again: a member when the rename runs.
        assert_eq!(
            gone(vec![
                detach("a", "t_bbbbbb"),
                attach("a", "t_bbbbbb"),
                rename()
            ]),
            vec![Vec::<TableName>::new()]
        );
        // Negative: the other partition stays out, and one attached after the
        // rename had left when it ran.
        assert_eq!(
            gone(vec![
                detach("a", "t_bbbbbb"),
                detach("b", "t_cccccc"),
                attach("a", "t_bbbbbb"),
                rename()
            ]),
            vec![vec![table("b")]]
        );
        assert_eq!(
            gone(vec![
                detach("a", "t_bbbbbb"),
                rename(),
                attach("a", "t_bbbbbb")
            ]),
            vec![vec![table("a")]]
        );
    }

    fn rename_table(id: &str, from: &str, to: &str) -> Change {
        Change::Table(TableChange::RenameTable {
            uid: uid(id),
            from: table(from),
            to: table(to),
            defaults: vec![],
        })
    }

    #[test]
    fn identity_and_start_names_decide_not_the_names_the_steps_spell() {
        // The partition is renamed, and the parent too, before the detach and the
        // column rename: the list still names the partition by its start name,
        // and the target is still the parent's start name.
        let list = gone_with(
            vec![
                rename_table("t_bbbbbb", "a", "a2"),
                rename_table("t_aaaaaa", "p", "p2"),
                detach("a2", "t_bbbbbb"),
                Change::Column(ColumnChange::RenameColumn {
                    uid: uid("c_bbbbbb"),
                    table: table("p2"),
                    from: "n".into(),
                    to: "m".into(),
                    table_was: Some(table("p")),
                }),
            ],
            |ids| {
                ids.tables.insert(uid("t_bbbbbb"), table("a2"));
                ids.tables.insert(uid("t_aaaaaa"), table("p2"));
                ids.columns.insert(uid("c_bbbbbb"), table("p2").column("m"));
                ids.columns.insert(uid("c_aaaaaa"), table("p2").column("k"));
            },
        );
        assert_eq!(list, vec![vec![table("a")]]);
    }

    #[test]
    fn a_detach_twice_a_table_the_baseline_lacks_and_a_drop_of_the_parent_cut_nothing_wrong() {
        // The same identity detached twice is listed once.
        assert_eq!(
            gone(vec![
                detach("a", "t_bbbbbb"),
                detach("a", "t_bbbbbb"),
                rename()
            ]),
            vec![vec![table("a")]]
        );
        // A table the plan creates has no start name and no place in the
        // baseline: it cannot have been walked, so it is not listed.
        let made = Change::Table(TableChange::CreateTable {
            uid: uid("t_dddddd"),
            name: table("z"),
            table: Box::new(plain()),
            beside_default: None,
            moves_at_most: None,
        });
        assert_eq!(
            gone_with(vec![made, detach("z", "t_dddddd"), rename()], |ids| {
                ids.tables.insert(uid("t_dddddd"), table("z"));
            }),
            vec![Vec::<TableName>::new()]
        );
        // The parent dropped after the rename, with its partitions: the
        // rename ran first and nothing had left.
        assert_eq!(
            gone_with(
                vec![
                    rename(),
                    drop_partition("a", "t_bbbbbb"),
                    drop_partition("b", "t_cccccc"),
                    drop_partition("p", "t_aaaaaa"),
                ],
                |ids| {
                    ids.columns.remove(&uid("c_bbbbbb"));
                    ids.columns.remove(&uid("c_aaaaaa"));
                },
            ),
            vec![Vec::<TableName>::new()]
        );
    }

    fn rename_column(id: &str, on: &str, from: &str, to: &str) -> Change {
        Change::Column(ColumnChange::RenameColumn {
            uid: uid(id),
            table: table(on),
            from: from.into(),
            to: to.into(),
            table_was: None,
        })
    }

    /// `app.p` (partitions `a`, `b`) and `app.q` (partition `c`), each with the
    /// columns `k` and `n`, and the final ids that rename `p.n`, `p.k` and `q.n`
    /// to `m`, `j` and `r`.
    fn two_parents() -> (Schema, IdsFile) {
        let (mut before, _, mut after) = baseline();
        let mut q = plain();
        q.partition_by = before.tables[&table("p")].partition_by.clone();
        before.tables.insert(table("q"), q);
        before.tables.insert(table("c"), child("q"));
        for (id, name) in [("t_dddddd", "q"), ("t_eeeeee", "c")] {
            after.tables.insert(uid(id), table(name));
        }
        after
            .columns
            .insert(uid("c_dddddd"), table("q").column("k"));
        after
            .columns
            .insert(uid("c_eeeeee"), table("q").column("r"));
        after
            .columns
            .insert(uid("c_aaaaaa"), table("p").column("j"));
        (before, after)
    }

    /// The lists and the JSON parameter for `changes` over [`two_parents`].
    fn listed(changes: Vec<Change>) -> (Gone, serde_json::Value) {
        let (before, after) = two_parents();
        let changes: Vec<_> = changes.into_iter().map(PlannedChange::new).collect();
        let names = PlanNames::of(&changes, &after).unwrap();
        let targets = crate::impact::rename_targets(&names);
        let gone = tables_gone_by_the_rename(&names, &targets, &before);
        let text = asked_document(&targets, &BTreeSet::new(), &gone).unwrap();
        (gone, serde_json::from_str(&text).unwrap())
    }

    #[test]
    fn several_renames_of_one_parent_after_the_same_detaches_share_one_list() {
        let (gone, document) = listed(vec![
            detach("a", "t_bbbbbb"),
            rename_column("c_bbbbbb", "p", "n", "m"),
            rename_column("c_aaaaaa", "p", "k", "j"),
        ]);
        assert_eq!(gone.lists, vec![vec![table("a")]]);
        assert_eq!(gone.of, vec![Some(0), Some(0)]);
        // The parameter holds the partition once, however many renames skip it.
        assert_eq!(document["lists"].as_array().unwrap().len(), 1);
        let name = serde_json::to_string(&qualified(&table("a")).unwrap()).unwrap();
        assert_eq!(document.to_string().matches(&name).count(), 1, "{document}");
        let asked = document["asked"].as_array().unwrap();
        assert!(asked.iter().all(|t| t["list"] == 0), "{document}");
    }

    #[test]
    fn a_detach_between_two_renames_and_a_second_parent_make_their_own_lists() {
        // Negative: the second rename follows another detach, so its list is
        // another snapshot and holds both partitions.
        let (gone, document) = listed(vec![
            detach("a", "t_bbbbbb"),
            rename_column("c_bbbbbb", "p", "n", "m"),
            detach("b", "t_cccccc"),
            rename_column("c_aaaaaa", "p", "k", "j"),
        ]);
        assert_eq!(
            gone.lists,
            vec![vec![table("a")], vec![table("a"), table("b")]]
        );
        assert_eq!(gone.of, vec![Some(0), Some(1)]);
        assert_eq!(document["lists"].as_array().unwrap().len(), 2);
        // Negative: another parent has a list of its own, and a rename of a
        // parent nothing left has none.
        let (gone, document) = listed(vec![
            detach("a", "t_bbbbbb"),
            Change::Partition(PartitionChange::DetachPartition {
                uid: uid("t_eeeeee"),
                table: table("c"),
                parent: table("q"),
                names: vec![],
                shape: Box::new(plain()),
            }),
            rename_column("c_bbbbbb", "p", "n", "m"),
            rename_column("c_eeeeee", "q", "n", "r"),
            rename_column("c_aaaaaa", "p", "k", "j"),
        ]);
        assert_eq!(gone.lists, vec![vec![table("a")], vec![table("c")]]);
        assert_eq!(gone.of, vec![Some(0), Some(1), Some(0)]);
        assert_eq!(document["lists"].as_array().unwrap().len(), 2);
        // Negative: an attach between two renames is a snapshot too: the second
        // rename must not reuse the list that still holds the partition that came
        // back.
        let (gone, _) = listed(vec![
            detach("a", "t_bbbbbb"),
            detach("b", "t_cccccc"),
            rename_column("c_bbbbbb", "p", "n", "m"),
            attach("a", "t_bbbbbb"),
            rename_column("c_aaaaaa", "p", "k", "j"),
        ]);
        assert_eq!(
            gone.lists,
            vec![vec![table("a"), table("b")], vec![table("b")]]
        );
        assert_eq!(gone.of, vec![Some(0), Some(1)]);
        let (gone, _) = listed(vec![
            rename_column("c_bbbbbb", "p", "n", "m"),
            detach("a", "t_bbbbbb"),
        ]);
        assert_eq!(
            gone,
            Gone {
                lists: vec![],
                of: vec![None]
            }
        );
    }
}
