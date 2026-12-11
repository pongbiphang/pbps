//! Whether the connected role holds what a plan's statements spend
//! (`doctor --plan`, DEC-3443.1).
//!
//! The demands come from [`crate::emit::demands`]; this asks them. Batched,
//! so the round trips do not grow with the plan: one question holds every
//! demand on a schema, relation, type, routine, extension, text search
//! object or the database, each looked up in its own catalog; the referrers
//! of deleted rows are one more; grant authority reuses the plan-free
//! `doctor`'s question per target (decision 428). Every catalog asked is
//! readable by PUBLIC, and the live module `demands3443` asks them as a narrow
//! login.

use std::collections::BTreeMap;

use pbps_db::doctor::{Answer, Asked, Holding, PlanRights, Right, Securable as On};
use pbps_db::{Conn, DbError, Param};
use pbps_model::{ObjectName, Permission};

use super::{Held, Securable, flag, ledger_tables, optional_flag, spelled, text};

/// Every asked demand's answer, and the ledger and lock rights every apply
/// spends, asked as the plan-free `doctor` asks them.
pub async fn plan_rights(conn: &mut Conn, asked: &[Asked]) -> Result<PlanRights, DbError> {
    let mut rights = PlanRights {
        every_apply: ledger_gaps(conn).await?,
        ..PlanRights::default()
    };
    let mut catalog = Vec::new();
    let mut referrers = Vec::new();
    let mut revokes = Vec::new();
    for (i, Asked { demand, created }) in asked.iter().enumerate() {
        match (&demand.on, &demand.right) {
            // A table this plan creates has no ACL yet: what its owner will
            // hold is the deployer's default ACL (decision 484).
            (On::Relation(o) | On::Columns(o, _), Right::Privilege(word)) if *created => {
                let held = super::data::future_privilege(conn, &o.schema, word).await?;
                rights
                    .answers
                    .push(answer(i, word, spell(&demand.on), held.into()));
            }
            (On::Referrers(o, gone), Right::Privilege(word)) => referrers.push((i, o, gone, *word)),
            (On::Grant(target), Right::GrantOption(p)) => {
                rights
                    .answers
                    .extend(grant_option(conn, i, target, *p).await?);
            }
            (On::Grant(target), Right::Revoke(role, p)) => revokes.push((i, target, role, *p)),
            _ => catalog.push((i, demand)),
        }
    }
    rights
        .answers
        .extend(catalog_answers(conn, &catalog).await?);
    rights
        .answers
        .extend(referrer_answers(conn, &referrers).await?);
    rights.answers.extend(revoke_answers(conn, &revokes).await?);
    Ok(rights)
}

fn answer(asked: usize, right: &str, on: String, holding: Holding) -> Answer {
    Answer {
        asked,
        right: right.to_owned(),
        on,
        holding,
    }
}

/// The ledger and the lock, through the plan-free `doctor`'s own questions
/// and its own [`super::missing`], over a [`Held`] that holds nothing else.
async fn ledger_gaps(conn: &mut Conn) -> Result<Vec<pbps_db::doctor::PermissionGap>, DbError> {
    let mut held = Held::default();
    for (_, present, schema) in
        super::read_schemas(conn, &[crate::state::LEDGER_SCHEMA.to_owned()]).await?
    {
        held.ledger_schema = present.then_some(schema);
    }
    let ledger = ledger_tables();
    for (object, present, table) in super::read_tables(conn, &ledger, &super::MANAGED_KINDS).await?
    {
        if present {
            held.ledger_objects.insert(object, table);
        }
    }
    held.ledger_migration_needed = held.ledger_objects.contains_key(&ledger[0])
        && !crate::state::timeline_columns_present(conn).await?;
    Ok(super::missing(&held)
        .into_iter()
        .map(|g| pbps_db::doctor::PermissionGap {
            permission: g.permission,
            securable: g.securable(),
            why: g.why,
        })
        .collect())
}

/// The securable as this engine's `GRANT` names it.
fn spell(on: &On) -> String {
    let two = |o: &ObjectName| format!("{}.{}", spelled(&o.schema), spelled(&o.name));
    match on {
        On::Database => "DATABASE".to_owned(),
        On::Schema(s) => format!("SCHEMA {}", spelled(s)),
        On::Relation(o) | On::Referrers(o, _) => format!("TABLE {}", two(o)),
        On::Columns(o, columns) => {
            let columns: Vec<String> = columns.iter().map(|c| spelled(c.raw())).collect();
            format!("TABLE {} ({})", two(o), columns.join(", "))
        }
        On::Type(o) => format!("TYPE {}", two(o)),
        On::Routine(r) => format!(
            "ROUTINE {}({})",
            two(&r.name),
            r.args
                .iter()
                .map(|a| a.shown().to_string())
                .collect::<Vec<_>>()
                .join(", ")
        ),
        On::Extension(e) => format!("EXTENSION {}", spelled(e)),
        On::Search(kind, o) => format!("{} {}", kind.engine_word().to_uppercase(), two(o)),
        On::Grant(target) => super::grants::question(target, Permission::Select)
            .0
            .to_string(),
    }
}

/// The word a right is reported as. Ownership is not a privilege, and no
/// `GRANT` can give it (see [`super::OWNERSHIP`]).
fn word(right: &Right) -> String {
    match right {
        Right::Privilege(word) => (*word).to_owned(),
        Right::Ownership => super::OWNERSHIP.to_owned(),
        Right::Drop => format!("{} (of it or of its schema)", super::OWNERSHIP),
        Right::GrantOption(_) | Right::Revoke(..) | Right::Install(_) => String::new(),
    }
}

/// One question for every demand that names one catalog row: the row is
/// found by kind and name, and what is held on it is asked by the right.
async fn catalog_answers(
    conn: &mut Conn,
    asked: &[(usize, &pbps_db::doctor::Demand)],
) -> Result<Vec<Answer>, DbError> {
    if asked.is_empty() {
        return Ok(Vec::new());
    }
    let mut cells: Vec<String> = Vec::new();
    for (i, demand) in asked {
        let (kind, schema, name, detail) = catalog_key(&demand.on, &demand.right);
        let right = match &demand.right {
            Right::Privilege(word) => (*word).to_owned(),
            Right::Ownership => "OWNERSHIP".to_owned(),
            Right::Drop => "DROP".to_owned(),
            Right::Install(_) => "INSTALL".to_owned(),
            Right::GrantOption(_) | Right::Revoke(..) => {
                return Err(DbError::BadRow(
                    "a grant demand reached the catalog question".into(),
                ));
            }
        };
        cells.extend([i.to_string(), kind.to_owned(), schema, name, detail, right]);
    }
    let params: Vec<Param<'_>> = cells.iter().map(|c| Param::Str(c)).collect();
    let rows = conn
        .query_with(&catalog_question(asked.len()), &params)
        .await?;
    // Per demand: whether a row was found, whether every row found holds
    // the right (a routine named without its overload can find several),
    // and whether the extension version is trusted.
    let mut found: BTreeMap<String, (bool, bool, Option<bool>)> = BTreeMap::new();
    for row in &rows {
        let entry = found.entry(text(row, "i")?).or_insert((false, true, None));
        if flag(row, "present")? {
            entry.0 = true;
            entry.1 &= optional_flag(row, "held")?.unwrap_or(false);
            entry.2 = optional_flag(row, "trusted")?;
        }
    }
    let mut out = Vec::new();
    for (i, demand) in asked {
        let (present, ok, trusted) = found.get(&i.to_string()).copied().unwrap_or_default();
        let (right, on) = match &demand.right {
            // Trusted, so the database's `CREATE` is enough; otherwise only a
            // superuser may (measured on 16 and 18).
            Right::Install(version) if trusted == Some(true) => (
                "CREATE".to_owned(),
                format!("DATABASE, for {} {version}", spell(&demand.on)),
            ),
            Right::Install(version) => (
                "SUPERUSER".to_owned(),
                format!(
                    "the role, for the untrusted {} {version}",
                    spell(&demand.on)
                ),
            ),
            other @ (Right::Privilege(_)
            | Right::Ownership
            | Right::Drop
            | Right::GrantOption(_)
            | Right::Revoke(..)) => (word(other), spell(&demand.on)),
        };
        let holding = if present { ok.into() } else { Holding::Absent };
        out.push(Answer {
            asked: *i,
            right,
            on,
            holding,
        });
    }
    Ok(out)
}

/// `(kind, schema, name, detail)` for the catalog question. `detail` is a
/// JSON array: the columns of a column set, or a routine's argument types.
fn catalog_key(on: &On, right: &Right) -> (&'static str, String, String, String) {
    let json = |items: Vec<String>| serde_json::to_string(&items).unwrap_or_default();
    let object = |kind, o: &ObjectName| (kind, o.schema.clone(), o.name.clone(), String::new());
    match on {
        On::Database => ("database", String::new(), String::new(), String::new()),
        On::Schema(s) => ("schema", s.clone(), String::new(), String::new()),
        On::Relation(o) => object("relation", o),
        On::Columns(o, columns) => (
            "relation",
            o.schema.clone(),
            o.name.clone(),
            json(columns.iter().map(|c| c.raw().to_owned()).collect()),
        ),
        On::Type(o) => object("type", o),
        On::Routine(r) => (
            "routine",
            r.name.schema.clone(),
            r.name.name.clone(),
            json(r.args.iter().map(|a| a.raw().to_owned()).collect()),
        ),
        On::Extension(e) => match right {
            Right::Install(version) => ("install", String::new(), e.clone(), version.clone()),
            Right::Privilege(_)
            | Right::Ownership
            | Right::Drop
            | Right::GrantOption(_)
            | Right::Revoke(..) => ("extension", String::new(), e.clone(), String::new()),
        },
        On::Search(pbps_model::SearchKind::Dictionary, o) => object("dictionary", o),
        On::Search(pbps_model::SearchKind::Config, o) => object("configuration", o),
        // Asked by their own questions above.
        On::Referrers(o, _) | On::Grant(pbps_model::GrantTarget::Object(o)) => object("none", o),
        On::Grant(_) => ("none", String::new(), String::new(), String::new()),
    }
}

/// Finds each wanted row in its catalog (`o`), then asks the right of it.
/// `present` is false where no row was found: absent is not "not held".
fn catalog_question(count: usize) -> String {
    let values = (0..count)
        .map(|row| {
            let cells: Vec<String> = (1..=6).map(|c| format!("${}::text", row * 6 + c)).collect();
            format!("({})", cells.join(", "))
        })
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "WITH wanted(i, kind, schema_name, object_name, detail, right_word) AS (VALUES {values})
SELECT w.i, o.oid IS NOT NULL AS present, o.trusted,
  CASE
    WHEN o.oid IS NULL THEN NULL
    WHEN w.right_word = 'OWNERSHIP' THEN pg_catalog.pg_has_role(current_user, o.owner, 'USAGE')
    WHEN w.right_word = 'DROP' THEN pg_catalog.pg_has_role(current_user, o.owner, 'USAGE')
      OR COALESCE((SELECT pg_catalog.pg_has_role(current_user, n.nspowner, 'USAGE')
                     FROM pg_catalog.pg_namespace n WHERE n.oid = o.nsp), false)
    WHEN w.right_word = 'INSTALL' THEN (SELECT r.rolsuper FROM pg_catalog.pg_roles r
                                         WHERE r.rolname = current_user)
      OR (COALESCE(o.trusted, false) AND pg_catalog.has_database_privilege(o.oid, 'CREATE'))
    WHEN w.kind = 'schema' THEN pg_catalog.has_schema_privilege(o.oid, w.right_word)
    WHEN w.kind = 'type' THEN pg_catalog.has_type_privilege(o.oid, w.right_word)
    WHEN w.kind = 'routine' THEN pg_catalog.has_function_privilege(o.oid, w.right_word)
    WHEN w.kind = 'database' THEN pg_catalog.has_database_privilege(o.oid, w.right_word)
    WHEN w.kind = 'relation' THEN pg_catalog.has_table_privilege(o.oid, w.right_word)
      OR CASE WHEN w.right_word IN ('SELECT', 'INSERT', 'UPDATE', 'REFERENCES') THEN
           COALESCE((SELECT pg_catalog.bool_and(COALESCE(
                        pg_catalog.has_column_privilege(o.oid, a.attnum, w.right_word), false))
                       FROM (SELECT x.name FROM pg_catalog.json_array_elements_text(
                                 NULLIF(w.detail, '')::json) x(name)
                             UNION ALL
                             SELECT c.attname::text FROM pg_catalog.pg_attribute c
                              WHERE w.detail = '' AND c.attrelid = o.oid
                                AND c.attnum > 0 AND NOT c.attisdropped) want
                       LEFT JOIN pg_catalog.pg_attribute a
                         ON a.attrelid = o.oid AND a.attname = want.name
                        AND a.attnum > 0 AND NOT a.attisdropped), false)
         ELSE false END
  END AS held
  FROM wanted w
  LEFT JOIN LATERAL (
    SELECT n.oid, n.nspowner AS owner, NULL::oid AS nsp, NULL::boolean AS trusted
      FROM pg_catalog.pg_namespace n WHERE w.kind = 'schema' AND n.nspname = w.schema_name
    UNION ALL
    SELECT c.oid, c.relowner, c.relnamespace, NULL FROM pg_catalog.pg_class c
      JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
     WHERE w.kind = 'relation' AND n.nspname = w.schema_name AND c.relname = w.object_name
       AND c.relkind IN ('r', 'p', 'v', 'm', 'f')
    UNION ALL
    SELECT t.oid, t.typowner, t.typnamespace, NULL FROM pg_catalog.pg_type t
      JOIN pg_catalog.pg_namespace n ON n.oid = t.typnamespace
     WHERE w.kind = 'type' AND n.nspname = w.schema_name AND t.typname = w.object_name
    UNION ALL
    SELECT p.oid, p.proowner, p.pronamespace, NULL FROM pg_catalog.pg_proc p
      JOIN pg_catalog.pg_namespace n ON n.oid = p.pronamespace
     WHERE w.kind = 'routine' AND n.nspname = w.schema_name AND p.proname = w.object_name
       AND ARRAY(SELECT pg_catalog.format_type(u.ty, NULL)
                   FROM pg_catalog.unnest(p.proargtypes) WITH ORDINALITY u(ty, pos)
                  ORDER BY u.pos)
         = ARRAY(SELECT pg_catalog.json_array_elements_text(
                   CASE WHEN w.kind = 'routine' THEN w.detail::json END))
    UNION ALL
    SELECT e.oid, e.extowner, NULL, NULL FROM pg_catalog.pg_extension e
     WHERE w.kind = 'extension' AND e.extname = w.object_name
    UNION ALL
    SELECT d.oid, d.dictowner, d.dictnamespace, NULL FROM pg_catalog.pg_ts_dict d
      JOIN pg_catalog.pg_namespace n ON n.oid = d.dictnamespace
     WHERE w.kind = 'dictionary' AND n.nspname = w.schema_name AND d.dictname = w.object_name
    UNION ALL
    SELECT c.oid, c.cfgowner, c.cfgnamespace, NULL FROM pg_catalog.pg_ts_config c
      JOIN pg_catalog.pg_namespace n ON n.oid = c.cfgnamespace
     WHERE w.kind = 'configuration' AND n.nspname = w.schema_name AND c.cfgname = w.object_name
    UNION ALL
    SELECT d.oid, d.datdba, NULL,
           (SELECT v.trusted FROM pg_catalog.pg_available_extension_versions v
             WHERE v.name = w.object_name AND v.version = w.detail)
      FROM pg_catalog.pg_database d
     WHERE w.kind IN ('database', 'install') AND d.datname = pg_catalog.current_database()
  ) o ON true"
    )
}

/// A delete's asked index, its table, the keys the plan drops before it, and
/// the privilege its probe reads with.
type Referrers<'a> = (
    usize,
    &'a ObjectName,
    &'a std::collections::BTreeSet<(ObjectName, String)>,
    &'a str,
);

/// The tables whose foreign key references a table a row is deleted from:
/// the delete probe reads each one's key columns as the apply login. One
/// question per table rows are deleted from, finding its children in `pg_constraint` as the probe
/// finds them; a key the plan drops first is not read (decision 513).
async fn referrer_answers(
    conn: &mut Conn,
    asked: &[Referrers<'_>],
) -> Result<Vec<Answer>, DbError> {
    let mut out = Vec::new();
    for (i, parent, gone, word) in asked {
        let rows = conn
            .query_with(
                "SELECT ns.nspname AS schema_name, cl.relname AS table_name, con.conname,
                        pg_catalog.has_schema_privilege(ns.oid, 'USAGE') AS usage_ok,
                        pg_catalog.has_table_privilege(cl.oid, $3)
                          OR COALESCE((SELECT pg_catalog.bool_and(
                                 pg_catalog.has_column_privilege(cl.oid, k.attnum, $3))
                               FROM pg_catalog.unnest(con.conkey) k(attnum)), false) AS held,
                        pg_catalog.array_to_json(ARRAY(
                          SELECT a.attname::text FROM pg_catalog.unnest(con.conkey)
                            WITH ORDINALITY k(attnum, pos)
                            JOIN pg_catalog.pg_attribute a
                              ON a.attrelid = cl.oid AND a.attnum = k.attnum
                           ORDER BY k.pos))::text AS columns
                   FROM pg_catalog.pg_constraint con
                   JOIN pg_catalog.pg_class p ON p.oid = con.confrelid
                   JOIN pg_catalog.pg_namespace pn ON pn.oid = p.relnamespace
                   JOIN pg_catalog.pg_class cl ON cl.oid = con.conrelid
                   JOIN pg_catalog.pg_namespace ns ON ns.oid = cl.relnamespace
                  WHERE con.contype = 'f' AND con.conparentid = 0
                    AND pn.nspname = $1 AND p.relname = $2",
                &[
                    Param::Str(&parent.schema),
                    Param::Str(&parent.name),
                    Param::Str(word),
                ],
            )
            .await?;
        for row in &rows {
            let child = ObjectName::new(text(row, "schema_name")?, text(row, "table_name")?);
            if gone.contains(&(child.clone(), text(row, "conname")?)) {
                continue;
            }
            let columns: Vec<String> =
                serde_json::from_str(&text(row, "columns")?).unwrap_or_default();
            let on = On::Columns(child.clone(), columns.into_iter().map(Into::into).collect());
            out.push(answer(*i, word, spell(&on), flag(row, "held")?.into()));
            out.push(answer(
                *i,
                "USAGE",
                spell(&On::Schema(child.schema.clone())),
                flag(row, "usage_ok")?.into(),
            ));
        }
    }
    Ok(out)
}

/// Grant authority on one target, by the plan-free `doctor`'s own question:
/// ownership or the privilege with grant option, per overload, and `USAGE`
/// on the target's schema (decision 428).
async fn grant_option(
    conn: &mut Conn,
    i: usize,
    target: &pbps_model::GrantTarget,
    p: Permission,
) -> Result<Vec<Answer>, DbError> {
    let word = if p == Permission::SerialSequences {
        "USAGE"
    } else {
        crate::emit::permission_sql(p).map_err(|e| DbError::BadRow(e.to_string()))?
    };
    let with = format!("{word} WITH GRANT OPTION");
    let (securable, query, mut params) = super::grants::question(target, p);
    if p == Permission::Maintain
        && crate::roles::server_version_num(conn).await? < crate::roles::MAINTAIN_ARRIVED_IN
    {
        let right = format!("{with} (PostgreSQL 17 or later)");
        return Ok(vec![answer(
            i,
            &right,
            securable.to_string(),
            Holding::Missing,
        )]);
    }
    params.push(Param::Str(&with));
    let rows = crate::catalog::canonical_query(conn, &query, &params).await?;
    let on = securable.to_string();
    let mut out = Vec::new();
    if rows.is_empty() {
        out.push(answer(i, &with, on.clone(), Holding::Absent));
    }
    for row in &rows {
        // Only the schema's question keeps a row for an absent target.
        if matches!(target, pbps_model::GrantTarget::Schema(_)) && !flag(row, "present")? {
            out.push(answer(i, &with, on.clone(), Holding::Absent));
            continue;
        }
        out.push(answer(i, &with, on.clone(), flag(row, "held")?.into()));
        if !flag(row, "usage_ok")? {
            let schema = match &securable {
                Securable::Object(o) | Securable::Routine(o, _) => o.schema.clone(),
                Securable::Sequence(c) => c.table.schema.clone(),
                Securable::Schema(s) => s.clone(),
            };
            out.push(answer(
                i,
                "USAGE",
                spell(&On::Schema(schema)),
                Holding::Missing,
            ));
        }
    }
    Ok(out)
}

/// The original grantor's authority over each adopted ACL entry a `REVOKE`
/// removes, by the plan-free `doctor`'s catalog question (decision 483,
/// DEC-565.1). An entry the catalog does not hold leaves nothing to revoke.
async fn revoke_answers(
    conn: &mut Conn,
    asked: &[(
        usize,
        &pbps_model::GrantTarget,
        &pbps_model::RoleName,
        Permission,
    )],
) -> Result<Vec<Answer>, DbError> {
    if asked.is_empty() {
        return Ok(Vec::new());
    }
    // The question's rows do not name their grantee, so it is asked once
    // per revoked role: a plan revokes from few.
    let roles: std::collections::BTreeSet<&str> =
        asked.iter().map(|(_, _, r, _)| r.raw()).collect();
    let mut by_role = BTreeMap::new();
    for role in roles {
        let query = super::grants::catalog_question(&super::values_list(1, 1));
        let rows = crate::catalog::canonical_query(conn, &query, &[Param::Str(role)]).await?;
        by_role.insert(role, rows);
    }
    let mut out = Vec::new();
    for (i, target, role, p) in asked {
        let Ok(word) = crate::emit::permission_sql(*p) else {
            continue;
        };
        let wanted = super::grants::question(target, *p).0;
        for row in by_role.get(role.raw()).into_iter().flatten() {
            let Some(securable) = super::grants::catalog_securable(
                &text(row, "kind")?,
                ObjectName::new(text(row, "schema_name")?, text(row, "object_name")?),
                text(row, "signature")?,
                text(row, "column_name")?,
            ) else {
                continue;
            };
            if securable != wanted || text(row, "privilege")? != word {
                continue;
            }
            let (grantor, role) = (spelled(&text(row, "grantor")?), spelled(role.raw()));
            out.push(answer(
                *i,
                &format!("the authority of grantor {grantor} to revoke {word} from {role}"),
                securable.to_string(),
                flag(row, "held")?.into(),
            ));
        }
    }
    Ok(out)
}
