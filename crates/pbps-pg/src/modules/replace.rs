//! Whether an edited function or procedure may be replaced where it stands
//! (#3438, ADR-0009 §3 amendment).
//!
//! `CREATE OR REPLACE` keeps the object's identity, so nothing that holds it
//! has to be taken down. It is also accepted in cases that must not be taken
//! for a replace, so the engine's acceptance is one rule of five and the other
//! four are read from the catalog:
//!
//! - [`probe`] asks a scratch holding the recorded state: the statement is
//!   accepted, that routine's row is written again with none beside it added or
//!   rewritten, and no new dependency leads back to what depends on it;
//! - [`target_facts`] asks the target: nothing stored was computed by the old
//!   body, no clause the measurements did not cover, and what the replace drops
//!   and the same plan has to write again.
//!
//! Both run inside the caller's transaction.

use std::collections::{BTreeMap, BTreeSet};

use pbps_db::{Conn, DbError, Param};
use pbps_model::{Module, ModuleId, ModuleKind, ModuleRestate, ObjectLocalName};
use serde::{Deserialize, Serialize};

use super::{
    CANONICAL_PATH, module_oid, not_in_the_catalog, require_the_callers_transaction, reverse_edge,
    text,
};
use crate::Postgres;
use crate::resolver::reconstruct::judged_the_statement;

/// What the target says about replacing one routine.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TargetFacts {
    /// What the same plan writes again after the replace.
    pub restate: ModuleRestate,
    /// Why the routine has to be rebuilt, where it does.
    pub rebuild: Option<String>,
    /// The expression statistics computed through the routine, as the catalog
    /// describes each and the table it is on. Planner estimates only.
    pub statistics: Vec<(String, String)>,
}

/// What a scratch said of one candidate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Probed {
    /// The statement ran, and it stays in the scratch's transaction: a later
    /// candidate is judged beside it, as the plan runs them.
    Replaced,
    /// Why the routine has to be rebuilt. The scratch is left as it was.
    Rebuild(String),
}

/// Everything that depends on one routine, directly or through another object.
#[derive(Debug, Default)]
struct Reach {
    /// The dependents that hold something computed by the old body, or that
    /// this walk has no rule for, as the catalog describes them.
    stored: Vec<String>,
    statistics: Vec<(String, String)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Node {
    Routine(i64),
    /// A view, reached by name or through its row type.
    Relation(i64),
}

/// The reverse edges of one node, each classified by what it holds. Anything
/// the walk has no arm for is `stored`: it keeps today's rebuild.
fn edges(node: Node) -> (String, i64) {
    let (refclass, oid) = match node {
        Node::Routine(oid) => ("pg_catalog.pg_proc", oid),
        Node::Relation(oid) => ("pg_catalog.pg_class", oid),
    };
    let edge = reverse_edge(refclass);
    let sql = format!(
        "SELECT DISTINCT
                CASE d.classid
                  WHEN 'pg_catalog.pg_proc'::regclass THEN 'routine'
                  WHEN 'pg_catalog.pg_rewrite'::regclass THEN
                       CASE WHEN r.rulename = '_RETURN' AND v.relkind = 'v' THEN 'view'
                            ELSE 'stored' END
                  WHEN 'pg_catalog.pg_trigger'::regclass THEN 'free'
                  WHEN 'pg_catalog.pg_policy'::regclass THEN 'free'
                  WHEN 'pg_catalog.pg_attrdef'::regclass THEN
                       CASE WHEN a.attgenerated = '' THEN 'default' ELSE 'stored' END
                  WHEN 'pg_catalog.pg_type'::regclass THEN
                       CASE WHEN t.typtype = 'd' THEN 'domain_default' ELSE 'stored' END
                  WHEN 'pg_catalog.pg_statistic_ext'::regclass THEN 'statistics'
                  ELSE 'stored'
                END AS what,
                d.classid::int8 AS class,
                COALESCE(v.oid, ad.adrelid, s.stxrelid, d.objid)::int8 AS oid,
                pg_catalog.pg_describe_object(d.classid, d.objid, d.objsubid) AS described,
                COALESCE(pg_catalog.pg_describe_object(
                    'pg_catalog.pg_class'::regclass, s.stxrelid, 0), '') AS on_table
           FROM pg_catalog.pg_depend d
           LEFT JOIN pg_catalog.pg_rewrite r
             ON d.classid = 'pg_catalog.pg_rewrite'::regclass AND r.oid = d.objid
           LEFT JOIN pg_catalog.pg_class v ON v.oid = r.ev_class
           LEFT JOIN pg_catalog.pg_attrdef ad
             ON d.classid = 'pg_catalog.pg_attrdef'::regclass AND ad.oid = d.objid
           LEFT JOIN pg_catalog.pg_attribute a
             ON a.attrelid = ad.adrelid AND a.attnum = ad.adnum
           LEFT JOIN pg_catalog.pg_type t
             ON d.classid = 'pg_catalog.pg_type'::regclass AND t.oid = d.objid
           LEFT JOIN pg_catalog.pg_statistic_ext s
             ON d.classid = 'pg_catalog.pg_statistic_ext'::regclass AND s.oid = d.objid
          WHERE {edge} AND d.deptype <> 'i'
          ORDER BY described"
    );
    (sql, oid)
}

/// The transitive dependents of the routine at `oid`.
async fn reach(conn: &mut Conn, oid: i64) -> Result<Reach, DbError> {
    let mut out = Reach::default();
    let mut seen: BTreeSet<Node> = BTreeSet::from([Node::Routine(oid)]);
    let mut frontier = vec![Node::Routine(oid)];
    while let Some(node) = frontier.pop() {
        let (sql, from) = edges(node);
        for row in conn.query_with(&sql, &[Param::I64(from)]).await? {
            let dependent = row.try_get::<i64>("oid")?.unwrap_or_default();
            let described = text(&row, "described")?;
            let next = match text(&row, "what")?.as_str() {
                "routine" => Some(Node::Routine(dependent)),
                "view" => Some(Node::Relation(dependent)),
                "free" | "default" | "domain_default" => None,
                "statistics" => {
                    out.statistics.push((described, text(&row, "on_table")?));
                    None
                }
                // `stored`, and a class this match has not heard of.
                _ => {
                    out.stored.push(described);
                    None
                }
            };
            if let Some(next) = next
                && seen.insert(next)
            {
                frontier.push(next);
            }
        }
    }
    out.stored.sort();
    out.stored.dedup();
    out.statistics.sort();
    out.statistics.dedup();
    Ok(out)
}

/// Everything the routine at `oid` is needed to create, itself included, each
/// as [`uses`] names it. A new use of one of these is a dependency cycle, which
/// no environment built from nothing could create.
///
/// Every reverse edge of `pg_depend`, followed to the end. It is apart from
/// [`reach`], which stops wherever its own question is answered: a domain's
/// default, say, is not stored, and what uses the domain still needs the
/// routine. A trigger and a policy are left out, since each is made after its
/// table and its routine both stand and so ties neither to the other.
async fn required_by(conn: &mut Conn, oid: i64) -> Result<BTreeSet<(i64, i64)>, DbError> {
    let rows = conn
        .query_with(
            "WITH RECURSIVE needs(class, oid) AS (
                 SELECT 'pg_catalog.pg_proc'::regclass::oid, ($1::int8)::oid
               UNION
                 SELECT CASE WHEN c.relkind = 'c' OR con.contypid <> 0
                               THEN 'pg_catalog.pg_type'::regclass::oid
                             WHEN c.oid IS NOT NULL THEN 'pg_catalog.pg_class'::regclass::oid
                             ELSE d.classid END,
                        CASE WHEN c.relkind = 'c' THEN c.reltype
                             WHEN con.contypid <> 0 THEN con.contypid
                             ELSE COALESCE(c.oid, d.objid) END
                   FROM needs n
                   JOIN pg_catalog.pg_depend d
                     ON d.refclassid = n.class AND d.refobjid = n.oid
                   LEFT JOIN pg_catalog.pg_rewrite r
                     ON d.classid = 'pg_catalog.pg_rewrite'::regclass AND r.oid = d.objid
                   LEFT JOIN pg_catalog.pg_attrdef ad
                     ON d.classid = 'pg_catalog.pg_attrdef'::regclass AND ad.oid = d.objid
                   LEFT JOIN pg_catalog.pg_constraint con
                     ON d.classid = 'pg_catalog.pg_constraint'::regclass AND con.oid = d.objid
                   LEFT JOIN pg_catalog.pg_class c
                     ON c.oid = COALESCE(
                            r.ev_class, ad.adrelid, NULLIF(con.conrelid, 0),
                            CASE WHEN d.classid = 'pg_catalog.pg_class'::regclass THEN d.objid END)
                  WHERE d.classid NOT IN ('pg_catalog.pg_trigger'::regclass,
                                          'pg_catalog.pg_policy'::regclass)
             )
             SELECT class::int8 AS class, oid::int8 AS oid FROM needs",
            &[Param::I64(oid)],
        )
        .await?;
    rows.iter()
        .map(|row| {
            Ok((
                row.try_get::<i64>("class")?.unwrap_or_default(),
                row.try_get::<i64>("oid")?.unwrap_or_default(),
            ))
        })
        .collect()
}

/// The catalog attributes of a routine that the measurements did not cover.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Attributes {
    support: bool,
    rows: bool,
    modes: String,
    variadic: bool,
    leakproof: bool,
    cost: String,
}

async fn attributes(conn: &mut Conn, oid: i64) -> Result<Attributes, DbError> {
    let rows = conn
        .query_with(
            "SELECT CASE WHEN p.prosupport::oid = 0 THEN '' ELSE 'yes' END AS support,
                    CASE WHEN p.proretset AND p.prorows <> 1000 THEN 'yes' ELSE '' END AS rows,
                    COALESCE(p.proargmodes::text, '') AS modes,
                    CASE WHEN p.provariadic = 0 THEN '' ELSE 'yes' END AS variadic,
                    CASE WHEN p.proleakproof THEN 'yes' ELSE '' END AS leakproof,
                    p.procost::text AS cost
               FROM pg_catalog.pg_proc p
              WHERE p.oid = ($1::int8)::oid",
            &[Param::I64(oid)],
        )
        .await?;
    let row = rows.first().ok_or_else(|| {
        DbError::Refused(format!(
            "the routine with oid {oid} left the catalog mid-read"
        ))
    })?;
    let yes = |column: &str| text(row, column).map(|v| !v.is_empty());
    Ok(Attributes {
        support: yes("support")?,
        rows: yes("rows")?,
        modes: text(row, "modes")?,
        variadic: yes("variadic")?,
        leakproof: yes("leakproof")?,
        cost: text(row, "cost")?,
    })
}

/// The clause, among those one side carries, that keeps the rebuild.
fn unmeasured_clause(kind: ModuleKind, one: &Attributes) -> Option<&'static str> {
    if one.support {
        Some("a `SUPPORT` function")
    } else if one.rows {
        Some("a `ROWS` estimate")
    } else if kind == ModuleKind::Procedure && one.variadic {
        Some("a `VARIADIC` argument of a procedure")
    } else if kind == ModuleKind::Procedure && one.leakproof {
        Some("`LEAKPROOF` on a procedure")
    } else {
        None
    }
}

/// The clause that keeps the rebuild of a routine that had `old` and would be
/// left with `new`: one the new side carries, or a change of one that was not
/// measured.
///
/// **Measured** on 16 and 18: a procedure takes no `COST`, so its cost moves
/// with its language alone, and its argument modes by moving an `OUT`
/// parameter, under the same oid either way.
fn unmeasured_change(kind: ModuleKind, old: &Attributes, new: &Attributes) -> Option<&'static str> {
    unmeasured_clause(kind, new).or_else(|| {
        if kind != ModuleKind::Procedure {
            None
        } else if new.modes != old.modes {
            Some("a changed argument mode")
        } else if new.cost != old.cost {
            Some("a changed `COST`")
        } else {
            None
        }
    })
}

fn keeps_the_rebuild(clause: &str) -> String {
    format!("it has {clause}, and a replace with that clause has not been measured")
}

/// What the target says about replacing the routine `id`: what stands on it,
/// what the replace would drop, and what has not been measured.
pub async fn target_facts(
    conn: &mut Conn,
    id: &ModuleId,
    kind: ModuleKind,
) -> Result<TargetFacts, DbError> {
    Ok(inspect(conn, id, kind).await?.0)
}

/// [`TargetFacts`], with the oid the same reads resolve on the way.
async fn inspect(
    conn: &mut Conn,
    id: &ModuleId,
    kind: ModuleKind,
) -> Result<(TargetFacts, i64), DbError> {
    require_the_callers_transaction(conn).await?;
    conn.query(CANONICAL_PATH).await?;
    let Some(oid) = module_oid(conn, id, kind).await? else {
        return Err(not_in_the_catalog(id));
    };
    let mut facts = TargetFacts::default();

    let ties = conn
        .query_with(
            "SELECT e.extname AS name,
                    d.deptype::text AS deptype
               FROM pg_catalog.pg_depend d
               JOIN pg_catalog.pg_extension e ON e.oid = d.refobjid
              WHERE d.classid = 'pg_catalog.pg_proc'::regclass
                AND d.objid = ($1::int8)::oid
                AND d.refclassid = 'pg_catalog.pg_extension'::regclass
                AND d.deptype IN ('e', 'x')
              ORDER BY 1",
            &[Param::I64(oid)],
        )
        .await?;
    let mut member = false;
    for row in &ties {
        if text(row, "deptype")? == "e" {
            member = true;
        } else {
            facts
                .restate
                .depends_on_extensions
                .insert(ObjectLocalName::from(text(row, "name")?));
        }
    }

    let found = reach(conn, oid).await?;
    facts.statistics = found.statistics;
    facts.rebuild = if !found.stored.is_empty() {
        Some(format!(
            "what these hold was computed by its current body, and a replace would leave it stale: \
             {}",
            found
                .stored
                .iter()
                .map(|s| pbps_model::escape::Escaped(s).to_string())
                .collect::<Vec<_>>()
                .join(", ")
        ))
    } else if member {
        Some(keeps_the_rebuild("membership of an extension"))
    } else {
        unmeasured_clause(kind, &attributes(conn, oid).await?).map(keeps_the_rebuild)
    };
    Ok((facts, oid))
}

/// Where [`recheck`] keeps, for the length of one transaction, what stood
/// before the statement that replaces `id`.
const REPLACING: &str = "pbps.replacing_routine";

/// What stood before one replace: what the catalog is held to after it.
#[derive(Debug, Serialize, Deserialize)]
struct Standing {
    /// The routine the statement is said to replace.
    oid: i64,
    /// Every routine under its name, by oid, with the version of its row.
    overloads: BTreeMap<i64, String>,
    /// What it already used, each as `(catalog, oid)`.
    used: BTreeSet<(i64, i64)>,
    /// The clauses a replace may not change unmeasured.
    attributes: Attributes,
}

impl Standing {
    async fn read(conn: &mut Conn, id: &ModuleId, oid: i64) -> Result<Self, DbError> {
        Ok(Self {
            oid,
            overloads: overloads(conn, id).await?,
            used: uses(conn, oid)
                .await?
                .into_iter()
                .map(|(class, object, _)| (class, object))
                .collect(),
            attributes: attributes(conn, oid).await?,
        })
    }

    /// Asked after the statement: why it was not a replace of this routine.
    ///
    /// `CREATE OR REPLACE` takes the signature from the definition, not from
    /// the id, so it can rewrite a sibling overload and leave every oid as it
    /// was. Only the row versions say which routine it wrote.
    async fn elsewhere(
        &self,
        conn: &mut Conn,
        id: &ModuleId,
    ) -> Result<Option<&'static str>, DbError> {
        let now = overloads(conn, id).await?;
        Ok(if !now.keys().eq(self.overloads.keys()) {
            Some("it creates a second routine beside it")
        } else if now
            .iter()
            .any(|(oid, version)| (self.overloads.get(oid) != Some(version)) != (*oid == self.oid))
        {
            Some("it rewrites another overload of the name")
        } else {
            None
        })
    }

    /// Asked after the statement: the clause it left that keeps the rebuild.
    async fn clause(&self, conn: &mut Conn, kind: ModuleKind) -> Result<Option<String>, DbError> {
        let new = attributes(conn, self.oid).await?;
        Ok(unmeasured_change(kind, &self.attributes, &new).map(keeps_the_rebuild))
    }

    /// Asked after the statement: what the routine uses now, and did not
    /// before, that already depends on it. What depends on it is the same
    /// before and after: a replace changes only what the routine itself uses.
    async fn cycle(&self, conn: &mut Conn) -> Result<Option<String>, DbError> {
        let mut added = uses(conn, self.oid).await?;
        added.retain(|(class, object, _)| !self.used.contains(&(*class, *object)));
        if added.is_empty() {
            return Ok(None);
        }
        let needing = required_by(conn, self.oid).await?;
        let back: Vec<String> = added
            .into_iter()
            .filter(|(class, object, _)| needing.contains(&(*class, *object)))
            .map(|(_, _, described)| pbps_model::escape::Escaped(&described).to_string())
            .collect();
        Ok((!back.is_empty()).then(|| {
            format!(
                "the new body uses what already depends on it, which no environment built from \
                 nothing could create: {}",
                back.join(", ")
            )
        }))
    }
}

/// The checks an apply repeats inside the transaction of the statement that
/// replaces `id`, under its lock: nothing stored was computed by the old body,
/// what the plan restates is still what the object has, and, asked again
/// after the statement, that routine alone was written again and the new body
/// closed no dependency cycle.
///
/// A dependent committed by another session between the second ask and the
/// commit is not seen (ADR-0009 §3).
pub async fn recheck(
    conn: &mut Conn,
    id: &ModuleId,
    kind: ModuleKind,
    restate: &ModuleRestate,
    after: bool,
) -> Result<(), DbError> {
    let (facts, oid) = inspect(conn, id, kind).await?;
    if let Some(why) = facts.rebuild {
        return Err(DbError::Refused(why));
    }
    if facts.restate != *restate {
        return Err(DbError::Refused(
            "the extensions it is tied to with `DEPENDS ON EXTENSION` are not the ones the plan \
             writes again"
                .to_owned(),
        ));
    }
    let unreadable =
        || DbError::Refused("what stood before the replace could not be kept".to_owned());
    if !after {
        let standing = serde_json::to_string(&Standing::read(conn, id, oid).await?)
            .map_err(|_| unreadable())?;
        conn.query_with(
            "SELECT pg_catalog.set_config($1, $2, true) AS was_set",
            &[Param::Str(REPLACING), Param::Str(&standing)],
        )
        .await?;
        return Ok(());
    }
    let rows = conn
        .query_with(
            "SELECT pg_catalog.current_setting($1, true) AS was",
            &[Param::Str(REPLACING)],
        )
        .await?;
    let was = rows.first().map(|r| text(r, "was")).transpose()?;
    let standing: Standing = was
        .and_then(|was| serde_json::from_str(&was).ok())
        .ok_or_else(unreadable)?;
    let elsewhere = if standing.oid == oid {
        standing.elsewhere(conn, id).await?
    } else {
        Some("another object stands under its signature")
    };
    if let Some(why) = elsewhere {
        return Err(DbError::Refused(format!(
            "the statement did not replace the routine that stood there: {why}"
        )));
    }
    if let Some(why) = standing.clause(conn, kind).await? {
        return Err(DbError::Refused(why));
    }
    match standing.cycle(conn).await? {
        Some(why) => Err(DbError::Refused(why)),
        None => Ok(()),
    }
}

/// The objects a routine's body and signature are recorded as using, each as
/// `(catalog, oid, description)`. A type is given as what owns it: the table or
/// view of a row type, and an array's element.
async fn uses(conn: &mut Conn, oid: i64) -> Result<Vec<(i64, i64, String)>, DbError> {
    let rows = conn
        .query_with(
            "SELECT DISTINCT
                    CASE WHEN c.oid IS NULL THEN d.refclassid
                         ELSE 'pg_catalog.pg_class'::regclass END::int8 AS class,
                    COALESCE(c.oid, t.oid, d.refobjid)::int8 AS oid,
                    pg_catalog.pg_describe_object(d.refclassid, d.refobjid, 0) AS described
               FROM pg_catalog.pg_depend d
               LEFT JOIN pg_catalog.pg_type named
                 ON d.refclassid = 'pg_catalog.pg_type'::regclass AND named.oid = d.refobjid
               LEFT JOIN pg_catalog.pg_type t
                 ON t.oid = CASE WHEN named.typcategory = 'A' THEN named.typelem ELSE named.oid END
               LEFT JOIN pg_catalog.pg_class c ON c.oid = t.typrelid AND c.relkind <> 'c'
              WHERE d.classid = 'pg_catalog.pg_proc'::regclass
                AND d.objid = ($1::int8)::oid
                AND d.deptype <> 'i'",
            &[Param::I64(oid)],
        )
        .await?;
    rows.iter()
        .map(|row| {
            Ok((
                row.try_get::<i64>("class")?.unwrap_or_default(),
                row.try_get::<i64>("oid")?.unwrap_or_default(),
                text(row, "described")?,
            ))
        })
        .collect()
}

/// The routines under the routine's schema and name, each with the version of
/// its catalog row. **Measured** on 16 and 18: every `CREATE OR REPLACE`, an
/// identical one too, writes a new row version. `xmin` alone does not show it
/// where the transaction had already written the row; `ctid` does.
async fn overloads(conn: &mut Conn, id: &ModuleId) -> Result<BTreeMap<i64, String>, DbError> {
    let name = id.object_name();
    let rows = conn
        .query_with(
            "SELECT p.oid::int8 AS oid,
                    p.ctid::text || ' ' || p.xmin::text AS version
               FROM pg_catalog.pg_proc p
               JOIN pg_catalog.pg_namespace n ON n.oid = p.pronamespace
              WHERE n.nspname = $1 AND p.proname = $2",
            &[Param::Str(&name.schema), Param::Str(&name.name)],
        )
        .await?;
    rows.iter()
        .map(|row| {
            Ok((
                row.try_get::<i64>("oid")?.unwrap_or_default(),
                text(row, "version")?,
            ))
        })
        .collect()
}

/// Rules 1, 2 and 5 for one candidate, on a scratch that holds the recorded
/// state and has a transaction open with the settings an apply writes under.
///
/// The statement is the emitter's own. What it restates afterwards is left out:
/// it changes none of the three answers, and a scratch has no reason to hold
/// the extension a tie names.
pub async fn probe(
    conn: &mut Conn,
    pg: &Postgres,
    id: &ModuleId,
    module: &Module,
) -> Result<Probed, DbError> {
    require_the_callers_transaction(conn).await?;
    let statement = crate::emit::replace_routine(pg, id, module, &ModuleRestate::default())
        .map_err(|e| DbError::Refused(e.to_string()))?;
    conn.query(CANONICAL_PATH).await?;
    let Some(oid) = module_oid(conn, id, module.kind).await? else {
        return Ok(Probed::Rebuild(
            "the recorded state this plan starts from does not hold it".to_owned(),
        ));
    };
    let standing = Standing::read(conn, id, oid).await?;

    conn.execute("SAVEPOINT pbps_replace_probe").await?;
    let verdict = async {
        // By native command: a tail hidden in the declaration is refused
        // here, before it can run on the scratch (DEC-2520.1).
        if let Err(crate::statement::Failure { error, .. }) =
            crate::statement::execute(conn, &statement).await
        {
            return if judged_the_statement(&error) {
                Ok(Some(format!(
                    "a scratch holding the recorded state refused the replace: {error}"
                )))
            } else {
                Err(error)
            };
        }
        conn.query(CANONICAL_PATH).await?;
        if let Some(why) = standing.elsewhere(conn, id).await? {
            return Ok(Some(format!(
                "`CREATE OR REPLACE` does not replace it: {why}"
            )));
        }
        if let Some(why) = standing.clause(conn, module.kind).await? {
            return Ok(Some(why));
        }
        standing.cycle(conn).await
    }
    .await;
    match verdict {
        Ok(None) => {
            conn.execute("RELEASE SAVEPOINT pbps_replace_probe").await?;
            Ok(Probed::Replaced)
        }
        Ok(Some(reason)) => {
            conn.execute("ROLLBACK TO SAVEPOINT pbps_replace_probe")
                .await?;
            conn.execute("RELEASE SAVEPOINT pbps_replace_probe").await?;
            Ok(Probed::Rebuild(reason))
        }
        Err(error) => Err(error),
    }
}
