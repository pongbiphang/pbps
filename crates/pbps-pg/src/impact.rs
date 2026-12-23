//! What a rename breaks (SPEC §7.4).
//!
//! # The catalog here lists what does *not* break
//!
//! The SQL Server module of the same name reads
//! `sys.sql_expression_dependencies` and reports what it finds, because that
//! engine stores module *text*: `sp_rename` does not touch it, so every
//! referrer the catalog names is a referrer about to break.
//!
//! **Measured on 18.6, this engine is the exact inverse.** Dependencies are
//! resolved at creation time and stored parsed, so `RENAME COLUMN` rewrites
//! them — and `pg_depend` holds an edge for precisely the objects that survive:
//!
//! ```text
//! CREATE VIEW v AS SELECT id, email FROM customer;
//! CREATE FUNCTION f_atomic() RETURNS text LANGUAGE sql
//!   BEGIN ATOMIC SELECT email FROM customer LIMIT 1; END;
//! CREATE FUNCTION f_plpgsql() RETURNS text LANGUAGE plpgsql
//!   AS $$ BEGIN RETURN (SELECT email FROM customer LIMIT 1); END $$;
//!
//! ALTER TABLE customer RENAME COLUMN email TO contact_email;
//!
//! -- edges from f_atomic  to customer: 1
//! -- edges from f_plpgsql to customer: 0
//! ```
//!
//! After the rename the view reads `SELECT id, contact_email AS email`, the
//! `BEGIN ATOMIC` body reads `customer.contact_email AS email`, the check
//! constraint reads `total >= 0`, the generated column reads `upper(ident)` and
//! the row-level policy reads `contact_email <> 'blocked'`. The `plpgsql`
//! function still reads `email`, and fails the next time anybody calls it:
//! `column "email" does not exist`.
//!
//! So a report that queried `pg_depend` and stopped would list the objects that
//! are fine and none of the objects that are broken — which is worse than no
//! report, because it looks like one. What breaks here is invisible to the
//! dependency graph by construction, and the only way to find it is to read the
//! bodies the graph does not parse.
//!
//! # Three lists, because there are three answers
//!
//! - **`advisory`** — this will break, and the engine will not stop the rename.
//!   Routines whose body is text, and names that embed the old column name.
//! - **`carried`** — this follows the rename and keeps working. Reported rather
//!   than left out: it is half of "what does this rename affect", it is the
//!   half this engine is *better* at, and an operator who cannot see it has to
//!   assume the worst about every view in the database. One item of it is worth
//!   saying out loud — measured, a view keeps its **old output column name** as
//!   an alias, so the view's own consumers see no change at all.
//! - **`blocking`** — the engine refuses the statement outright. Measured,
//!   nothing blocks a *rename* on this engine: a column a view depends on
//!   renames happily, where `DROP COLUMN` on the same column is refused with
//!   `cannot drop column ident of table t because other objects depend on it`.
//!   The list is kept because the abstraction has it and because the drop side
//!   is real; this module does not fill it, and says so rather than leaving a
//!   reader to conclude the query failed.
//!
//! # What this module does not answer
//!
//! **A module rename is a drop plus a create** (ADR-0002), and what the catalog
//! holds against a module about to be dropped is [`crate::modules`]'s question,
//! answered there in full — every reverse `pg_depend` edge, the classes with no
//! rule, the cycle, and what a rebuild cannot carry. Asking it a second time
//! here would be a second implementation of one question, and the two would
//! disagree the first time either was fixed.
//!
//! # What no query can see
//!
//! Applications, reports and downstream ELT are invisible to any of this, and
//! so is a routine whose body names a *different* table's column of the same
//! spelling — the body is text, and text is all there is to match. The report
//! says so rather than implying the list is exact; §7.4 puts a checklist in
//! front of a human for exactly that reason.

use pbps_db::{Conn, DbError, Row};
use pbps_dialect::DialectError;
#[cfg(test)]
use pbps_model::TableName;
use pbps_model::{ModuleId, ModuleKind, ObjectName};

use crate::emit::qualified;

// The target, the referrer, the report and its error are `pbps-db`'s: one
// shape, filled by each engine's own catalog queries (DECISIONS 417). Which
// changes in a plan are rename targets stays this engine's question —
// `rename_targets` below — and `RenameTarget::Module` is never one of them
// here: the module documentation says whose question a dropped module is.
pub use crate::drop_impact::drop_blockers;
pub use pbps_db::impact::{ImpactError, ImpactReport, Referrer, RenameTarget};

/// Rename targets in the catalog's stored spelling. Module drops belong to
/// this engine's module reader, so they are excluded here.
pub fn rename_targets(names: &pbps_model::plan_names::PlanNames<'_>) -> Vec<RenameTarget> {
    pbps_db::impact::rename_targets(names, false)
}

/// Every routine in this database whose body the engine keeps as **text**,
/// with the body so [`mentions`] can match identifier tokens.
///
/// `prosqlbody IS NULL` is the whole test, and it is the engine's own record of
/// which bodies it parsed — measured, a `BEGIN ATOMIC` SQL function has one and
/// a `plpgsql` function and a plain SQL function do not. A language list would
/// have been the obvious spelling and would be wrong twice: `sql` appears on
/// both sides of the line, and a procedural language installed later is not on
/// any list written today.
///
/// A raw substring filter is not a superset of identifier matching: the
/// catalog name `a"b` is spelled `"a""b"` inside `prosrc`, so even a correctly
/// folded substring search loses it before the lexer sees it (DECISIONS 477).
/// Keep the lexical rule in Rust, using the dialect's existing literal and
/// quoting rules, rather than implementing a second lexer in this query.
///
/// **Every schema the tool did not rule out**, and not only the managed ones:
/// an undeclared `plpgsql` function that reads a managed table is exactly the
/// referrer nobody will notice, and it breaks the same way.
///
/// Reading the whole database has a cost under concurrent DDL. Each
/// `pg_get_function_identity_arguments` resolves the argument types through
/// the syscache, not the statement's snapshot. So a type another session drops
/// in the middle of the scan fails the query with `cache lookup failed for
/// type` (XX000), measured under churn on 18.6. That fails loudly rather than
/// reporting less, and the live tests that call this each take a database of
/// their own for it (#648).
///
/// Extension-owned routines are left out. They are somebody else's objects,
/// installed and upgraded by somebody else's script, and a rename in a schema
/// this tool manages cannot be the reason one of them is listed
/// (ADR-0009, DECISIONS 305).
const TEXT_BODIED_ROUTINES: &str = "\
SELECT n.nspname AS schema_name,
       p.proname AS routine_name,
       pg_catalog.pg_get_function_identity_arguments(p.oid) AS args,
       CASE p.prokind WHEN 'p' THEN 'procedure' ELSE 'function' END AS kind,
       l.lanname AS language,
       p.prosrc AS body
  FROM pg_catalog.pg_proc p
  JOIN pg_catalog.pg_namespace n ON n.oid = p.pronamespace
  JOIN pg_catalog.pg_language l ON l.oid = p.prolang
 WHERE p.prosqlbody IS NULL
   AND l.lanname NOT IN ('internal', 'c')
   AND n.nspname NOT IN ('pg_catalog', 'information_schema')
   AND n.nspname NOT LIKE 'pg\\_%'
   AND NOT EXISTS (SELECT 1 FROM pg_catalog.pg_depend d
                    WHERE d.classid = 'pg_catalog.pg_proc'::regclass
                      AND d.objid = p.oid AND d.deptype = 'e')
 ORDER BY n.nspname, p.proname";

/// The columns and joins [`CARRIED`] and the plan-time reader of
/// [`crate::rename_followers`] share, so that the two cannot come to describe
/// one catalog row in two ways. The caller says where the `pg_depend` rows
/// `d` come from (`$from`), which of them it wants (`$filter`) and what else
/// to select (`$extra`).
macro_rules! referrer_rows {
    ($extra:literal, $from:literal, $filter:expr) => {
        concat!(
            "\
SELECT DISTINCT
       CASE WHEN r.rulename = '_RETURN' AND v.oid IS NOT NULL
            THEN pg_catalog.pg_describe_object('pg_catalog.pg_class'::regclass, v.oid, 0)
            ELSE pg_catalog.pg_describe_object(d.classid, d.objid, d.objsubid)
       END AS described,
       CASE WHEN v.oid IS NOT NULL
            THEN CASE WHEN r.rulename = '_RETURN' THEN 'view' ELSE 'rule' END
            WHEN p.oid IS NOT NULL
            THEN CASE WHEN p.prokind = 'p' THEN 'procedure' ELSE 'function' END
            WHEN tg.oid IS NOT NULL THEN 'trigger'
       END AS what,
       COALESCE(vn.nspname, pn.nspname, tn.nspname) AS dep_schema,
       COALESCE(v.relname, p.proname, tc.relname) AS dep_name,
       tg.tgname AS part,
       CASE WHEN p.oid IS NOT NULL THEN
            (SELECT COALESCE(pg_catalog.json_agg(pg_catalog.format_type(u.ty, NULL)
                                                 ORDER BY u.pos), '[]')::text
               FROM pg_catalog.unnest(p.proargtypes) WITH ORDINALITY AS u(ty, pos))
       END AS args",
            $extra,
            "
  FROM ",
            $from,
            "
  LEFT JOIN pg_catalog.pg_rewrite r
    ON d.classid = 'pg_catalog.pg_rewrite'::regclass AND r.oid = d.objid
  LEFT JOIN pg_catalog.pg_class v
    ON v.oid = r.ev_class AND v.relkind = 'v'
  LEFT JOIN pg_catalog.pg_namespace vn ON vn.oid = v.relnamespace
  LEFT JOIN pg_catalog.pg_proc p
    ON d.classid = 'pg_catalog.pg_proc'::regclass AND p.oid = d.objid
   AND p.prokind IN ('f', 'p')
  LEFT JOIN pg_catalog.pg_namespace pn ON pn.oid = p.pronamespace
  LEFT JOIN pg_catalog.pg_trigger tg
    ON d.classid = 'pg_catalog.pg_trigger'::regclass AND tg.oid = d.objid
   AND NOT tg.tgisinternal
  LEFT JOIN pg_catalog.pg_class tc ON tc.oid = tg.tgrelid
  LEFT JOIN pg_catalog.pg_namespace tn ON tn.oid = tc.relnamespace
",
            $filter,
            "
 ORDER BY 1, 2, 3, 4, 5, 6"
        )
    };
}
pub(crate) use referrer_rows;

/// Everything the catalog holds an edge to, described in the engine's own
/// words — the objects a rename is carried into.
///
/// `pg_describe_object` rather than a description assembled here: it is the
/// same wording the engine puts in the `DETAIL` of a refusal, so a reviewer
/// reading the report and an operator reading a failure see one description.
///
/// `refobjsubid` is how a column target narrows it. `0` is a reference to the
/// relation as a whole, which a column rename does reach — a view written
/// `SELECT *` is expanded at creation and holds one edge per column, but a
/// foreign key or a trigger on the table as a whole holds a `0`, and dropping
/// those would report a column rename as reaching nothing.
///
/// The internal edges (`deptype = 'i'`) are the object's own parts — a view's
/// `_RETURN` rule is the view — and listing them would report the object as its
/// own dependant.
///
/// Each module a plan can drop is resolved to its typed id, from raw catalog
/// components, so a plan that drops it first can excuse it exactly (#823,
/// #1647). Every guard is needed:
///
/// - a view's edge comes from its `_RETURN` rule, resolved to the view and
///   described as it — but `_RETURN` alone also names a materialized view's
///   rule, which no view drop removes;
/// - a user rule on a view keeps its own description, and is keyed by the
///   view: dropping the view removes the rule (`modules` records it, measured)
///   — a rule on a table is not keyed;
/// - a function or procedure is keyed by its full signature, its input
///   argument types read in this same statement so a routine replaced between
///   two reads cannot come back with a list that is not its own — never
///   defaulted to none; an aggregate or window function is not a module;
/// - a user trigger is keyed by its table and name; an internal one is the
///   engine's and is not.
///
/// Anything else keeps the engine's description and no key, and stays
/// reported. Left joins, so resolving one kind of row never discards another.
const CARRIED: &str = referrer_rows!(
    "",
    "pg_catalog.pg_depend d",
    " WHERE d.refclassid = 'pg_catalog.pg_class'::regclass
   AND d.refobjid = ($1::int8)::oid
   AND d.deptype <> 'i'
   AND ($2 = 0 OR d.refobjsubid IN (0, $2))"
);

/// Indexes and constraints on the table whose **name** embeds the old column
/// name. The objects keep working — measured, `ix_customer_email` is still
/// `ix_customer_email` and its definition reads the new column — and only the
/// naming goes stale.
const NAMED_OBJECTS: &str = "\
SELECT 'index' AS kind, ic.relname AS name
  FROM pg_catalog.pg_index i
  JOIN pg_catalog.pg_class ic ON ic.oid = i.indexrelid
 WHERE i.indrelid = ($1::int8)::oid
UNION ALL
SELECT 'constraint', con.conname
  FROM pg_catalog.pg_constraint con
 WHERE con.conrelid = ($1::int8)::oid
 ORDER BY 1, 2";

/// The relation the report is about, resolved **once**, before any of it is
/// built.
///
/// `to_regclass` rather than a `::regclass` cast, and the reason is not the one
/// this module used to give. The cast raises, and its raise would reach a
/// caller as `ImpactError::Query` — "a query could not be run" — for a name
/// that was simply not there, which is a different answer from the one that is
/// true. The function answers NULL, and the NULL is read here and turned into
/// the refusal below, in this module's own words.
///
/// The oid travels on as `int8` and not `int4`: an oid is unsigned 32-bit, and
/// measured on 18.6 `4000000000::oid::int4` is `-294967296` while
/// `::int8` is `4000000000`. Every query after this one takes that oid, so an
/// absent name cannot reach them at all — a relation dropped and recreated
/// between two of them cannot make half the report about one object and half
/// about another either (DECISIONS 519, #269).
///
/// The queries that take it spell the cast `($1::int8)::oid` rather than
/// comparing an oid column to a bare `$1`: a bare one makes the engine infer
/// the parameter as `oid`, which the driver cannot serialize an `i64` into.
/// Measured, the cast keeps their index scans.
const RELATION: &str = "SELECT pg_catalog.to_regclass($1)::oid::int8 AS oid";

/// The column's `attnum`, which is what `pg_depend` records — **not** its
/// position: a dropped column keeps its slot, so the two part company the first
/// time anybody drops one (ADR-0012 §6).
///
/// No existence question of its own: [`RELATION`] has already established that
/// the relation is there, so an empty result here means the column is not, and
/// nothing else.
const ATTNUM: &str = "\
SELECT a.attnum::int4 AS attnum
  FROM pg_catalog.pg_attribute a
 WHERE a.attrelid = ($1::int8)::oid
   AND a.attname = $2 AND NOT a.attisdropped";

/// Queries every impact of one rename.
pub async fn rename_impact(
    conn: &mut Conn,
    target: &RenameTarget,
) -> Result<ImpactReport, ImpactError> {
    // Never built by `rename_targets`, and refused rather than answered if
    // handed in from elsewhere: a module has no `attnum`, so the queries
    // below would ask about "every column" of a relation `to_regclass` does
    // not know and come back empty — the one answer this module exists not
    // to give by mistake.
    if let RenameTarget::Module(module) = target {
        return Err(ImpactError::Name(DialectError::Invalid {
            dialect: crate::types::DIALECT,
            message: format!(
                "module {module} is not a rename target on this engine: what depends on a \
                 module about to be dropped is `modules::dependents`'s question",
                module = module.shown()
            ),
        }));
    }
    // The quoted, qualified spelling, because `RELATION` hands the name to
    // `to_regclass`, which *parses* its argument.
    let name = qualified(target.table())?;
    // Resolved before anything is built, and for a table target as much as for
    // a column one. A table target used to skip this: `to_regclass` answered
    // NULL inside every query, all of them joined to nothing, and the operator
    // was told a rename affects nothing about a rename that could not be
    // evaluated at all. A `RenameTable`'s `from` is by construction a name the
    // catalog had when the plan was made, so its absence means something
    // happened, and absent is not empty (DECISIONS 519, #269).
    let relation: i64 = match conn
        .query_with(RELATION, &[name.as_str().into()])
        .await?
        .first()
        .and_then(|row| row.try_get::<i64>("oid").transpose())
        .transpose()?
    {
        Some(oid) => oid,
        None => {
            let table = target.table();
            let target = match target {
                RenameTarget::Table(t) => format!("table {}", t.shown()),
                RenameTarget::Column(c) => format!("column {}", c.shown()),
                RenameTarget::Module(m) => format!("module {}", m.shown()),
            };
            return Err(ImpactError::Name(DialectError::Invalid {
                dialect: crate::types::DIALECT,
                message: format!(
                    "{} is not a table this database has, so what a rename of {target} \
                     would affect cannot be read",
                    table.shown()
                ),
            }));
        }
    };
    let mut report = ImpactReport {
        target: target.to_string(),
        ..Default::default()
    };

    // The column's attnum, or 0 for a table target — the value `CARRIED` reads
    // as "every column".
    let attnum: i32 = match target.column() {
        None => 0,
        Some(name) => {
            let rows = conn
                .query_with(ATTNUM, &[relation.into(), name.into()])
                .await?;
            match rows.first() {
                Some(row) => row.try_get::<i32>("attnum")?.unwrap_or(0),
                // The table is there and the column is not. That is not
                // "nothing depends on it": it is a question that could not be
                // asked, and the caller has to hear it as one.
                None => {
                    return Err(ImpactError::Name(DialectError::Invalid {
                        dialect: crate::types::DIALECT,
                        message: format!(
                            "{target} is not a column this database has, so what a rename of it \
                             would affect cannot be read"
                        ),
                    }));
                }
            }
        }
    };

    // What breaks: a body the engine never parsed, which still spells the old
    // name.
    let needle = target.column().unwrap_or(&target.table().name);
    for row in conn.query(TEXT_BODIED_ROUTINES).await? {
        let body = text(&row, "body")?;
        if !mentions(&body, needle) {
            continue;
        }
        let args = text(&row, "args")?;
        report.advisory.push(Referrer {
            kind: text(&row, "kind")?,
            name: format!(
                "{}.{}({args})",
                text(&row, "schema_name")?,
                text(&row, "routine_name")?
            ),
            detail: Some(format!(
                "its {} body is text this engine never parsed, so the rename does not reach it \
                 and the failure lands the next time it runs",
                text(&row, "language")?
            )),
            removed_with: None,
        });
    }

    // What goes stale in name only.
    if let Some(column) = target.column() {
        for row in conn.query_with(NAMED_OBJECTS, &[relation.into()]).await? {
            let name = text(&row, "name")?;
            if !name.contains(column) {
                continue;
            }
            report.advisory.push(Referrer {
                kind: text(&row, "kind")?,
                name,
                detail: Some("the name embeds the old column name".to_owned()),
                removed_with: None,
            });
        }
    }

    // And what the rename is carried into.
    for row in conn
        .query_with(CARRIED, &[relation.into(), attnum.into()])
        .await?
    {
        let (kind, removed_with) = carried_module(&row, target)?;
        report.carried.push(Referrer {
            kind,
            name: text(&row, "described")?,
            detail: None,
            removed_with,
        });
    }
    Ok(report)
}

/// The kind word and the typed module a [`CARRIED`] row names, if any.
///
/// A row the query recognized but whose name came back incomplete is an
/// error, not an unkeyed row: read as "not a module" it would be reported as
/// carried and working after the plan dropped it (absent is not unreadable).
/// A routine whose argument types this model cannot hold keeps no key — it
/// stays reported, which is the safe direction — and is never read as a
/// routine with no arguments.
pub(crate) fn carried_module(
    row: &Row,
    target: &RenameTarget,
) -> Result<(String, Option<(ModuleKind, ModuleId)>), ImpactError> {
    let Some(what) = row.try_get::<&str>("what")? else {
        return Ok(("carried".to_owned(), None));
    };
    let incomplete = |part: &str| {
        ImpactError::Name(DialectError::Invalid {
            dialect: crate::types::DIALECT,
            message: format!(
                "a {what} carried by the rename of {target} came back without its {part}, so \
                 the report cannot say which {what} it is"
            ),
        })
    };
    let schema = row
        .try_get::<&str>("dep_schema")?
        .ok_or_else(|| incomplete("schema"))?;
    let name = row
        .try_get::<&str>("dep_name")?
        .ok_or_else(|| incomplete("name"))?;
    let object = ObjectName::new(schema, name);
    let key = match what {
        "view" | "rule" => Some((ModuleKind::View, ModuleId::Named(object))),
        "trigger" => {
            let part = row
                .try_get::<&str>("part")?
                .ok_or_else(|| incomplete("trigger name"))?;
            Some((
                ModuleKind::Trigger,
                ModuleId::Trigger {
                    on: object,
                    name: part.to_owned(),
                },
            ))
        }
        "function" | "procedure" => {
            let args = row
                .try_get::<&str>("args")?
                .ok_or_else(|| incomplete("argument types"))?;
            let args: Vec<String> =
                serde_json::from_str(args).map_err(|_| incomplete("argument types"))?;
            let kind = if what == "procedure" {
                ModuleKind::Procedure
            } else {
                ModuleKind::Function
            };
            // Normalized as a declared argument is: `format_type` quotes an
            // ordinary type name under `quote_all_identifiers` (measured on
            // 18.6, `"text"`, `"m"."mood"`), a setting the session pins leave
            // to the operator, and the plan's id spells it bare.
            args.iter()
                .map(|a| {
                    a.parse::<pbps_model::RoutineArg>()
                        .map(|a| crate::types::routine_arg(&a))
                })
                .collect::<Result<Vec<_>, _>>()
                .ok()
                .map(|args| {
                    (
                        kind,
                        ModuleId::Routine(pbps_model::RoutineId::new(object, args)),
                    )
                })
        }
        other => {
            return Err(ImpactError::Name(DialectError::Invalid {
                dialect: crate::types::DIALECT,
                message: format!(
                    "a carried referrer of {target} came back as a `{other}`, which this \
                     reader does not know"
                ),
            }));
        }
    };
    Ok((what.to_owned(), key))
}

/// The lines a caller prints under the report, and the reason they are here
/// rather than in the caller: what an empty list *means* is this module's to
/// say.
pub fn notes(report: &ImpactReport) -> Vec<String> {
    let mut out = Vec::new();
    // A carried view that the same plan restates is dropped and created from
    // its new text, so the engine's alias for its old output column name is
    // gone and the names are those of that text (DEC-3325.13). The plan's own
    // changes are not this function's to read: the caller names them.
    let restated = |r: &&pbps_db::impact::Referrer| {
        r.kind == "view"
            && r.removed_with
                .as_ref()
                .is_some_and(|(_, id)| report.restated.contains(id))
    };
    let (own_text, kept): (Vec<_>, Vec<_>) = report.carried.iter().partition(restated);
    if !report.carried.is_empty() && own_text.is_empty() {
        out.push(
            "Those are carried into the new name by the engine and keep working. A view also \
             keeps its old output column name as an alias, so the view's own consumers see no \
             change."
                .to_owned(),
        );
    } else if !own_text.is_empty() {
        let list = |views: &[&pbps_db::impact::Referrer]| {
            views
                .iter()
                .map(|r| {
                    // The module's own name, not `name`, which is the
                    // catalog's description ("view app.v").
                    let name = r.removed_with.as_ref().map_or_else(
                        || r.name.clone(),
                        |(_, id)| id.object_name().raw().to_string(),
                    );
                    format!("`{}`", pbps_model::escape::Escaped(&name))
                })
                .collect::<Vec<_>>()
                .join(", ")
        };
        if !kept.is_empty() {
            let kept_views: Vec<_> = kept.iter().copied().filter(|r| r.kind == "view").collect();
            let mut said =
                "Those are carried into the new name by the engine and keep working.".to_owned();
            if !kept_views.is_empty() {
                said.push_str(&format!(
                    " {} keep{} the old output column name as an alias, so the view's own \
                     consumers see no change.",
                    list(&kept_views),
                    if kept_views.len() == 1 { "s" } else { "" }
                ));
            }
            out.push(said);
        }
        out.push(if let [one] = own_text.as_slice() {
            format!(
                "{} is restated by this plan: its output column names are those of its new text.",
                list(&[one])
            )
        } else {
            format!(
                "{} are restated by this plan: their output column names are those of their \
                 new text.",
                list(&own_text)
            )
        });
    }
    if !report.advisory.is_empty() {
        out.push(
            "A routine body this engine stores as text is matched by name, so one of those may \
             be naming a different object that happens to share the spelling."
                .to_owned(),
        );
    }
    out.push(
        "Nothing outside the database is visible here: applications and downstream consumers \
         need a human's checklist."
            .to_owned(),
    );
    out
}

/// The logical replication slots on this database, by name with their
/// output plugin (#1788): each decodes a move of DEFAULT-partition rows as a
/// delete and an insert, which the plan lists rather than refuses, since a
/// slot read by its own consumer may take that in its stride.
///
/// A slot with no database is physical, and one on another database decodes
/// nothing of this one.
pub async fn logical_slots(conn: &mut Conn) -> Result<Vec<(String, String)>, DbError> {
    let mut out = Vec::new();
    for row in conn
        .query(
            "SELECT slot_name::text AS slot, plugin::text AS plugin \
             FROM pg_catalog.pg_replication_slots \
             WHERE slot_type = 'logical' AND database = pg_catalog.current_database() \
             ORDER BY slot_name",
        )
        .await?
    {
        let named = |column: &str| -> Result<String, DbError> {
            row.try_get::<&str>(column)?
                .map(str::to_owned)
                .ok_or_else(|| DbError::BadRow(format!("catalog column `{column}` is null")))
        };
        out.push((named("slot")?, named("plugin")?));
    }
    Ok(out)
}

/// The publications that publish `table` or any of its partitions, by
/// name (#1890). `pg_publication_tables` expands `FOR ALL TABLES` and `FOR
/// TABLES IN SCHEMA`, and names a partition, or its root under
/// `publish_via_partition_root`, so the whole tree is asked: the table and,
/// since measured on 18 `pg_partition_tree` of a plain table is empty, the
/// rows of its tree. A table the catalog does not have reads as none: the
/// caller asks only of a table the plan found there.
/// The flag says whether any part of the tree uses an explicit column list:
/// a snapshot cannot publish a new column until it is added to that list.
pub async fn publications_of(
    conn: &mut Conn,
    table: &pbps_model::TableName,
) -> Result<Vec<(String, bool)>, DbError> {
    let mut out = Vec::new();
    for row in conn
        .query_with(
            "SELECT pt.pubname::text AS pubname,
                    pg_catalog.bool_or(EXISTS (
                        SELECT 1
                          FROM pg_catalog.pg_publication_rel pr
                          JOIN pg_catalog.pg_publication p ON p.oid = pr.prpubid
                         WHERE p.pubname = pt.pubname AND pr.prrelid = tc.oid
                           AND pr.prattrs IS NOT NULL
                    )) AS lists_columns
               FROM pg_catalog.pg_class c
               JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
               JOIN pg_catalog.pg_class tc
                 ON tc.oid = c.oid
                    OR tc.oid IN (SELECT tree.relid
                                    FROM pg_catalog.pg_partition_tree(c.oid) tree)
               JOIN pg_catalog.pg_namespace tn ON tn.oid = tc.relnamespace
               JOIN pg_catalog.pg_publication_tables pt
                 ON pt.schemaname = tn.nspname AND pt.tablename = tc.relname
              WHERE n.nspname = $1 AND c.relname = $2
              GROUP BY pt.pubname
              ORDER BY 1",
            &[table.schema.as_str().into(), table.name.as_str().into()],
        )
        .await?
    {
        let lists_columns = row
            .try_get::<bool>("lists_columns")?
            .ok_or_else(|| DbError::BadRow("catalog column `lists_columns` is null".to_owned()))?;
        out.push((text(&row, "pubname")?, lists_columns));
    }
    Ok(out)
}

fn text(row: &Row, column: &str) -> Result<String, DbError> {
    Ok(row.try_get::<&str>(column)?.unwrap_or_default().to_owned())
}

/// Whether a stored body contains an identifier naming this object.
///
/// Literals and comments carry data, and a quoted identifier is one whole
/// token even when its contents look like several bare words (DECISIONS 477).
/// Use the dialect's literal scanner and emitter's quoting rule so embedded
/// quotes and PostgreSQL string forms cannot disagree with emitted SQL.
///
/// Unquoted names fold ASCII only (DECISIONS 230, 313, 448). A catalog name
/// with an ASCII uppercase letter can only have been created quoted; bare
/// spellings therefore cannot name it. Non-ASCII uppercase letters remain
/// unchanged by the engine and must not disable the ASCII fold.
///
/// A reserved word is a name only when quoted or following a dot. Whitespace
/// and masked comments can separate that dot from its identifier. Advancing
/// by complete characters keeps non-ASCII names intact (DECISIONS 408).
pub(crate) fn mentions(body: &str, name: &str) -> bool {
    mentions_by(body, name, true)
}

/// [`mentions`] by the rules an OID-alias input reads a name with: measured
/// on 18.6, `'select(integer)'::regprocedure` resolves the function `select`,
/// so a reserved word bare is a name there (DEC-1364.1).
pub(crate) fn mentions_in_literal(contents: &str, name: &str) -> bool {
    mentions_by(contents, name, false)
}

/// One identifier of a code text, as `mentions` reads it.
pub(crate) enum Token<'a> {
    /// A quoted identifier, with its quotes: it names an object only when it is
    /// the quoted spelling of the name, whole.
    Quoted(&'a str),
    /// A bare word, and whether a dot (whitespace and masked comments aside)
    /// came right before it.
    Bare { word: &'a str, after_dot: bool },
}

/// The identifiers of `code` (a text with its comments and literals masked, as
/// `Lexicon::code_only` returns it), in order. The one reading of identifiers:
/// [`mentions`] asks it for a name, and the set of names a text can mention
/// (`generated::Mentions`) is made of what it yields, so the two cannot
/// disagree on what a token is (#3623).
pub(crate) fn tokens(code: &str) -> impl Iterator<Item = Token<'_>> {
    let mut rest = code;
    let mut after_dot = false;
    std::iter::from_fn(move || {
        while let Some(ch) = rest.chars().next() {
            if ch == '"' {
                let len = crate::types::quoted_len(rest)?;
                let token = &rest[..len];
                rest = &rest[len..];
                after_dot = false;
                return Some(Token::Quoted(token));
            } else if pbps_dialect::continues_ident(ch) {
                let len = rest
                    .find(|c| !pbps_dialect::continues_ident(c))
                    .unwrap_or(rest.len());
                let word = &rest[..len];
                let dotted = after_dot;
                rest = &rest[len..];
                after_dot = false;
                return Some(Token::Bare {
                    word,
                    after_dot: dotted,
                });
            }
            if !(ch.is_ascii() && ch.is_whitespace()) {
                after_dot = ch == '.';
            }
            rest = &rest[ch.len_utf8()..];
        }
        None
    })
}

fn mentions_by(body: &str, name: &str, reserved_words_apply: bool) -> bool {
    let Ok(quoted_name) = crate::quote(name) else {
        return false;
    };
    let code = crate::LEXICON.code_only(body);
    let bare_name = name == name.to_ascii_lowercase();
    let reserved = reserved_words_apply && crate::types::is_reserved(name);
    tokens(&code).any(|token| match token {
        Token::Quoted(token) => token == quoted_name,
        Token::Bare { word, after_dot } => {
            bare_name && (!reserved || after_dot) && word.eq_ignore_ascii_case(name)
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use pbps_model::ColumnChange;
    use pbps_model::ModuleChange;
    use pbps_model::TableChange;
    use pbps_model::{Change, ChangeSet, PlannedChange};

    fn tname(s: &str) -> TableName {
        s.parse().expect("a table name")
    }

    /// The catalog knows the object by its **old** name, so that is the one to
    /// query with. Taking `to` would query a name that does not exist yet and
    /// report no impact at all — the most dangerous possible answer.
    ///
    /// **Both halves of the column's name**, which is the case this fixture
    /// carries: the plan renames the table too, so the `RenameColumn`'s own
    /// `table` is the declared `app.customer` and the catalog still has
    /// `app.client` (DECISIONS 407).
    #[test]
    fn targets_are_taken_from_the_old_names() {
        let cs = ChangeSet {
            changes: vec![
                PlannedChange::new(Change::Table(TableChange::RenameTable {
                    uid: "t_aaaaaa".parse().expect("a uid"),
                    from: tname("app.client"),
                    to: tname("app.customer"),
                    defaults: Vec::new(),
                })),
                PlannedChange::new(Change::Column(ColumnChange::RenameColumn {
                    uid: "c_aaaaaa".parse().expect("a uid"),
                    table: tname("app.customer"),
                    from: "email".into(),
                    to: "contact_email".into(),
                    table_was: None,
                })),
                PlannedChange::new(Change::Table(TableChange::DropTable {
                    uid: "t_bbbbbb".parse().expect("a uid"),
                    name: tname("app.old"),
                    detach_from: None,
                })),
            ],
        };
        let after = pbps_model::IdsFile {
            tables: [("t_aaaaaa".parse().unwrap(), tname("app.customer"))].into(),
            columns: [(
                "c_aaaaaa".parse().unwrap(),
                "app.customer.contact_email".parse().unwrap(),
            )]
            .into(),
            ..Default::default()
        };
        let names = pbps_model::plan_names::PlanNames::of(&cs.changes, &after).unwrap();
        assert_eq!(
            rename_targets(&names),
            [
                RenameTarget::Table(tname("app.client")),
                RenameTarget::Column("app.client.email".parse().expect("a column")),
            ],
            "only renames, and by their old names — table and column alike"
        );
    }

    /// A column rename with no table rename beside it keeps the table it names.
    ///
    /// The negative half of the case above: the translation must be a lookup
    /// and not a rewrite, or a plan that renames only the column would be
    /// asked about under whatever table happened to be renamed elsewhere.
    #[test]
    fn a_column_rename_alone_keeps_the_table_it_names() {
        let cs = ChangeSet {
            changes: vec![
                PlannedChange::new(Change::Table(TableChange::RenameTable {
                    uid: "t_aaaaaa".parse().expect("a uid"),
                    from: tname("app.order"),
                    to: tname("app.purchase"),
                    defaults: Vec::new(),
                })),
                PlannedChange::new(Change::Column(ColumnChange::RenameColumn {
                    uid: "c_aaaaaa".parse().expect("a uid"),
                    table: tname("app.customer"),
                    from: "email".into(),
                    to: "contact_email".into(),
                    table_was: None,
                })),
            ],
        };
        let after = pbps_model::IdsFile {
            tables: [
                ("t_aaaaaa".parse().unwrap(), tname("app.purchase")),
                ("t_bbbbbb".parse().unwrap(), tname("app.customer")),
            ]
            .into(),
            columns: [(
                "c_aaaaaa".parse().unwrap(),
                "app.customer.contact_email".parse().unwrap(),
            )]
            .into(),
            ..Default::default()
        };
        let names = pbps_model::plan_names::PlanNames::of(&cs.changes, &after).unwrap();
        assert_eq!(
            rename_targets(&names),
            [
                RenameTarget::Table(tname("app.order")),
                RenameTarget::Column("app.customer.email".parse().expect("a column")),
            ],
            "a table this plan does not rename is not translated"
        );
    }

    /// A module drop is not a target here: what points at a module about to go
    /// is `crate::modules`' question, and answering it twice would give two
    /// answers the first time either was fixed.
    #[test]
    fn a_module_drop_is_left_to_the_module_reader() {
        let cs = ChangeSet {
            changes: vec![PlannedChange::new(Change::Module(
                ModuleChange::DropModule {
                    id: "app.active_customer".parse().expect("a module id"),
                    kind: pbps_model::ModuleKind::View,
                },
            ))],
        };
        let ids = pbps_model::IdsFile::default();
        let names = pbps_model::plan_names::PlanNames::of(&cs.changes, &ids).unwrap();
        assert!(rename_targets(&names).is_empty(), "{cs:#?}");
    }

    #[test]
    fn a_column_target_reports_its_own_table() {
        let target = RenameTarget::Column("app.customer.email".parse().expect("a column"));
        assert_eq!(target.table(), &tname("app.customer"));
        assert_eq!(target.to_string(), "column app.customer.email");
        assert_eq!(target.column(), Some("email"));
        assert_eq!(RenameTarget::Table(tname("app.customer")).column(), None);
    }

    #[test]
    fn embedded_quotes_in_impact_names_use_the_emitters_spelling() {
        assert!(mentions(r#"SELECT "a""b" FROM t"#, "a\"b"));
        assert!(!mentions(r#"SELECT "ab" FROM t"#, "a\"b"));
        assert!(!mentions(r#"SELECT "a""""b" FROM t"#, "a\"b"));
    }

    #[test]
    fn bare_reserved_words_are_not_impact_references() {
        for body in ["select 1", "SELECT 1", "SELECT other FROM t"] {
            assert!(!mentions(body, "select"), "{body}");
        }
        for body in [
            r#"SELECT "select" FROM t"#,
            "SELECT t.select FROM t",
            "SELECT t . SELECT FROM t",
            "SELECT t /* gap */ . select FROM t",
            "SELECT t .\u{000b}select FROM t",
        ] {
            assert!(mentions(body, "select"), "{body}");
        }
    }

    #[test]
    fn quoted_impact_references_match_only_the_complete_identifier() {
        for body in [
            r#"SELECT "other email" FROM t"#,
            r#"SELECT "other EMAIL" FROM t"#,
            r#"SELECT "email other" FROM t"#,
            r#"SELECT "other ""email""" FROM t"#,
        ] {
            assert!(!mentions(body, "email"), "{body}");
        }
        assert!(mentions(r#"SELECT "email" FROM t"#, "email"));
        assert!(mentions(r#"SELECT "other email", email FROM t"#, "email"));
        assert!(!mentions(r#"SELECT "unfinished email"#, "email"));
    }

    #[test]
    fn impact_references_ignore_literals_and_comments() {
        for body in [
            "RAISE NOTICE 'email';",
            "RAISE NOTICE 'EMAIL';",
            r"SELECT E'quote\' EMAIL';",
            "SELECT $$email$$;",
            "SELECT $message$EMAIL$message$;",
            r"SELECT U&'email';",
            "-- email\nSELECT 1",
            "/* email /* EMAIL */ email */ SELECT 1",
        ] {
            assert!(!mentions(body, "email"), "{body}");
        }
        assert!(mentions(
            "SELECT email FROM t; RAISE NOTICE 'unrelated';",
            "email"
        ));
        assert!(mentions("-- email\nSELECT EMAIL FROM t", "email"));
    }

    /// The trap this function exists for: a prefix match would report every
    /// routine that mentions a similarly named column.
    #[test]
    fn a_body_names_the_column_only_where_the_name_stands_alone() {
        assert!(mentions("SELECT email FROM customer", "email"));
        assert!(mentions("SELECT \"email\" FROM customer", "email"));
        assert!(mentions("RETURN (SELECT email);", "email"));
        assert!(mentions("email", "email"));

        assert!(!mentions("SELECT email_address FROM t", "email"));
        assert!(!mentions("SELECT contact_email FROM t", "email"));
        assert!(!mentions("SELECT emailx FROM t", "email"));
        // A name whose first character is multibyte, embedded in a longer
        // identifier. The scan has to step over the rejected match by that
        // character's width: a one-byte step lands inside it and slicing the
        // body there panics (DECISIONS 408). Each of these is a body that once
        // took the process with it.
        assert!(!mentions("SELECT xä FROM t", "ä"));
        assert!(!mentions("SELECT äx FROM t", "ä"));
        assert!(mentions("SELECT ä FROM t", "ä"));
        assert!(!mentions("SELECT 王小明x FROM t", "王小明"));
        assert!(mentions("SELECT 王小明 FROM t", "王小明"));
        // And no name is no match, rather than a match at every position.
        assert!(!mentions("SELECT email FROM t", ""));

        // A dollar sign continues an identifier on this engine, where `@` and
        // `#` do not — which is the one place this parts company with the
        // SQL Server rule of the same shape.
        assert!(!mentions("SELECT email$1 FROM t", "email"));
        assert!(mentions("SELECT @email FROM t", "email"));
        // A non-ASCII byte continues one too: `emailä` is one name.
        assert!(!mentions("SELECT emailä FROM t", "email"));
    }

    /// The engine folds an *unquoted* identifier before storing it, so a body
    /// naming `EMAIL` or `Email` bare still names the column `email`
    /// (DECISIONS 230, 313). The trap is the negative case: a *quoted*
    /// `"EMAIL"` is a different column from `email`, case preserved, and
    /// folding it too would report a routine that does not actually break.
    #[test]
    fn an_unquoted_mention_folds_case_and_a_quoted_one_does_not() {
        assert!(mentions("SELECT EMAIL FROM customer", "email"));
        assert!(mentions("SELECT Email FROM customer", "email"));
        assert!(!mentions("SELECT \"EMAIL\" FROM customer", "email"));
        assert!(!mentions("SELECT \"Email\" FROM customer", "email"));

        // The quoted spelling still matches itself exactly, unfolded.
        assert!(mentions("SELECT \"EMAIL\" FROM customer", "EMAIL"));

        // A target whose own name carries an ASCII uppercase letter can only
        // be in the catalog because it was created quoted — no unquoted
        // spelling ever folds to it, so a bare, differently-cased mention
        // names a different, lower-spelled column and must not match.
        assert!(!mentions("SELECT EMAIL FROM customer", "Email"));
        assert!(!mentions("SELECT email FROM customer", "Email"));
        assert!(mentions("SELECT \"Email\" FROM customer", "Email"));

        // Bounded the same way a same-case match is: `EMAILX` is one longer
        // name, not this one, whatever the case.
        assert!(!mentions("SELECT EMAILX FROM t", "email"));

        // A same-case quoted spelling still names the target, independently
        // of the separate rule for folding bare identifiers.
        assert!(mentions("SELECT \"email\" FROM customer", "email"));

        // The other side of the ASCII-only line (DECISIONS 230): an
        // unquoted `CREATE TABLE AÄ` still makes the relation `aÄ`, so a
        // target whose name carries a *non-ASCII* uppercase letter can come
        // from an unquoted spelling, and the fold must still run for it.
        // Guards this against being "simplified" to
        // `name.chars().all(char::is_lowercase)`, which would wrongly skip it.
        assert!(mentions("SELECT AÄ FROM t", "aÄ"));
    }

    /// The queries have to keep the two properties the module documentation
    /// rests on: text bodies are found by the engine's own record of which
    /// bodies it parsed, and the carried list does not report an object as its
    /// own dependant.
    #[test]
    fn the_queries_ask_the_engine_which_bodies_it_parsed() {
        assert!(
            TEXT_BODIED_ROUTINES.contains("p.prosqlbody IS NULL"),
            "a language list would put `sql` on both sides of the line"
        );
        assert!(
            TEXT_BODIED_ROUTINES.contains("d.deptype = 'e'"),
            "extensions"
        );
        assert!(
            CARRIED.contains("d.deptype <> 'i'"),
            "an internal edge is the object's own parts"
        );
        assert!(
            CARRIED.contains("d.refobjsubid IN (0, $2)"),
            "a whole-relation edge reaches a column rename too"
        );
        assert!(
            ATTNUM.contains("NOT a.attisdropped"),
            "a dropped column keeps its slot (ADR-0012 §6)"
        );
        // Exactly one query resolves the bound name, and through
        // `to_regclass` rather than a cast: the cast raises for a name that is
        // not there, and a raise reaches a caller as `ImpactError::Query` —
        // "a query could not be run" — where the true answer is that the name
        // is absent. A constant class name beside it is a different thing and
        // is left alone.
        assert!(RELATION.contains("to_regclass($1)"), "{RELATION}");
        assert!(!RELATION.contains("$1::regclass"), "{RELATION}");
        // And every other query takes the oid that one produced, so no name a
        // report is built from can resolve to nothing halfway through (#269).
        for sql in [CARRIED, NAMED_OBJECTS, ATTNUM] {
            assert!(!sql.contains("to_regclass"), "{sql}");
            assert!(sql.contains("($1::int8)::oid"), "{sql}");
        }
    }

    fn view(name: &str, schema: &str, object: &str) -> pbps_db::impact::Referrer {
        pbps_db::impact::Referrer {
            kind: "view".into(),
            name: name.into(),
            detail: None,
            removed_with: Some((
                ModuleKind::View,
                ModuleId::Named(ObjectName::new(schema, object)),
            )),
        }
    }

    #[test]
    fn a_restated_carried_view_is_told_what_decides_its_output_names() {
        let mut r = ImpactReport {
            carried: vec![view("view app.v", "app", "v")],
            ..Default::default()
        };
        r.restated
            .insert(ModuleId::Named(ObjectName::new("app", "v")));
        assert_eq!(
            notes(&r)[0],
            "`app.v` is restated by this plan: its output column names are those of its new text."
        );
        assert!(
            !notes(&r).iter().any(|n| n.contains("alias")),
            "{:?}",
            notes(&r)
        );
        // Two restated views, and the grammar follows.
        r.carried.push(view("view app.w", "app", "w"));
        r.restated
            .insert(ModuleId::Named(ObjectName::new("app", "w")));
        assert_eq!(
            notes(&r)[0],
            "`app.v`, `app.w` are restated by this plan: their output column names are those \
             of their new text."
        );
    }

    #[test]
    fn a_view_the_plan_leaves_alone_keeps_the_sentence_it_always_had() {
        let r = ImpactReport {
            carried: vec![view("view app.v", "app", "v")],
            ..Default::default()
        };
        assert_eq!(
            notes(&r)[0],
            "Those are carried into the new name by the engine and keep working. A view also \
             keeps its old output column name as an alias, so the view's own consumers see no \
             change."
        );
        // A restated module that is not among the carried ones changes nothing.
        let mut other = r.clone();
        other
            .restated
            .insert(ModuleId::Named(ObjectName::new("app", "x")));
        assert_eq!(notes(&other), notes(&r));
    }

    #[test]
    fn a_mixed_report_names_each_view_under_its_own_sentence() {
        let mut r = ImpactReport {
            carried: vec![
                view("view app.v", "app", "v"),
                view("view app.u", "app", "u"),
                view("view app.z", "app", "z"),
            ],
            ..Default::default()
        };
        r.restated
            .insert(ModuleId::Named(ObjectName::new("app", "v")));
        let said = notes(&r);
        assert_eq!(
            said[0],
            "Those are carried into the new name by the engine and keep working. `app.u`, \
             `app.z` keep the old output column name as an alias, so the view's own consumers \
             see no change."
        );
        assert_eq!(
            said[1],
            "`app.v` is restated by this plan: its output column names are those of its new text."
        );
        // Only the kept ones are a table's constraint, not a view: no alias claim.
        let mut c = ImpactReport {
            carried: vec![
                view("view app.v", "app", "v"),
                pbps_db::impact::Referrer {
                    kind: "constraint".into(),
                    name: "constraint fk on table app.o".into(),
                    detail: None,
                    removed_with: None,
                },
            ],
            ..Default::default()
        };
        c.restated
            .insert(ModuleId::Named(ObjectName::new("app", "v")));
        assert_eq!(
            notes(&c)[0],
            "Those are carried into the new name by the engine and keep working."
        );
    }

    #[test]
    fn an_empty_report_knows_it_is_empty() {
        let r = ImpactReport {
            target: "column app.customer.email".into(),
            ..Default::default()
        };
        assert!(r.is_empty());
        // And the note about what no query can see is printed even then: a
        // report with nothing in it is exactly when a reader most needs to be
        // told what it did not look at.
        assert_eq!(notes(&r).len(), 1, "{:?}", notes(&r));
    }
}
