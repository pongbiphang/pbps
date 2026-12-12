//! Whether the connected role holds what a plan's statements spend
//! (`doctor --plan`, DEC-3443.1): the demands [`crate::emit::demands`]
//! states, asked in batches so the round trips do not follow the statement
//! count. Every catalog read is readable by PUBLIC; the live module
//! `demands3443` asks them as a narrow login.

use std::collections::{BTreeMap, BTreeSet};

use pbps_db::doctor::{
    Answer, Asked, Holding, PlanRights, Remedy, Renaming, Right, Securable as On,
};
use pbps_db::{Conn, DbError, Param, Row};
use pbps_model::{ObjectName, Permission};

use super::{
    GIVE_TO_OWNER, Held, INSTALL, OWNERSHIP, Securable, flag, ledger_tables, optional_flag,
    spelled, text,
};

/// Every asked demand's answer, and the ledger and lock rights every apply
/// spends, asked as the plan-free `doctor` asks them.
pub async fn plan_rights(conn: &mut Conn, asked: &[Asked]) -> Result<PlanRights, DbError> {
    let (every_apply, every_apply_absent) = ledger_gaps(conn).await?;
    let mut rights = PlanRights {
        every_apply,
        every_apply_absent,
        ..PlanRights::default()
    };
    let mut catalog = Vec::new();
    let mut referrers = Vec::new();
    let mut revokes = Vec::new();
    // The default ACL's answer depends on these three alone, so a plan that
    // creates many tables in one schema asks it once, not once per table.
    let mut defaults = BTreeMap::new();
    for key in default_acl_questions(asked) {
        let (schema, kind, word) = key;
        defaults.insert(
            key,
            super::data::future_privilege(conn, schema, kind, word).await?,
        );
    }
    // The demands whose rename is not answerable from the catalog as it is.
    let mut unsure = BTreeSet::new();
    for (
        i,
        Asked {
            demand, created, ..
        },
    ) in asked.iter().enumerate()
    {
        // A rename the statement skips where the name is already the new one
        // is a demand that does not exist: no answer, so no group and no
        // spender (DEC-3443.5).
        if let Some(renaming) = &demand.renaming {
            match already_named(conn, renaming).await? {
                Some(true) => continue,
                Some(false) => {}
                None => {
                    unsure.insert(i);
                }
            }
        }
        if let (On::Grant(pbps_model::GrantTarget::Object(table)), false) = (&demand.on, *created)
            && matches!(
                demand.right,
                Right::GrantOption(Permission::SerialSequences)
                    | Right::Revoke(_, Permission::SerialSequences)
            )
        {
            rights.answers.extend(serial_schemas(conn, i, table).await?);
        }
        // What this plan creates has no ACL yet: what its owner will hold is
        // the deployer's default ACL (decision 484), asked above once per
        // schema, kind and privilege.
        if let Some(key) = default_acl_key(demand, *created) {
            let held = defaults[&key];
            let on = spell(&demand.on);
            let right = reported(&demand.right);
            let (schema, kind, words) = key;
            let said = answer(i, right, on, held.into());
            let said = fixed(said, || super::remedy::by_default(schema, kind, words));
            rights.answers.push(said);
            continue;
        }
        match (&demand.on, &demand.right) {
            (On::Referrers(o, gone), Right::Privilege(word)) => referrers.push((i, o, gone, *word)),
            (On::Children(parent, column), Right::Ownership) => {
                let answers = children_answers(conn, i, parent, column.raw()).await?;
                rights.answers.extend(answers);
            }
            (On::Numbered(write), Right::Privilege(word)) => {
                let answers = numbered_answers(conn, i, write, word).await?;
                rights.answers.extend(answers);
            }
            (On::Reached(write), Right::Privilege(word)) => {
                let answers = reached_answers(conn, i, write, word).await?;
                rights.answers.extend(answers);
            }
            // Creation gives the grant option on what the plan creates; the
            // server must still know the privilege (decision 428, #569).
            (On::Grant(target), Right::GrantOption(p)) if *created => {
                let (with, on) = (grant_with(*p)?, super::grants::question(target, *p).0);
                let unknown = unsupported(conn, i, &with, &on, *p).await?;
                let held = || answer(i, &*with, on.to_string(), Holding::Held);
                rights.answers.push(unknown.unwrap_or_else(held));
            }
            (On::Grant(target), Right::GrantOption(p)) => {
                let answers = grant_option(conn, i, target, *p).await?;
                rights.answers.extend(answers);
            }
            (On::Grant(target), Right::Revoke(role, p)) => revokes.push((i, target, role, *p)),
            _ => catalog.push((i, demand)),
        }
    }
    let answers = [
        catalog_answers(conn, &catalog).await?,
        referrer_answers(conn, &referrers).await?,
        revoke_answers(conn, &revokes).await?,
    ];
    rights.answers.extend(answers.into_iter().flatten());
    // The rename may not run at all, so a missing right is not known to be
    // one the apply meets.
    for answer in &mut rights.answers {
        if unsure.contains(&answer.asked) && answer.holding == Holding::Missing {
            answer.holding = Holding::Unread;
        }
    }
    unverified(conn, asked, &mut rights.answers).await?;
    Ok(rights)
}

/// Whether the object a guarded rename names already carries the new name,
/// found as the emitter's own statement finds it (`detach_partition` by the
/// parent's index on the partition, `numbering` by the column's owned sequence).
/// `None` where the catalog cannot say: the object is not there, as when the
/// plan creates it, or is not found once.
async fn already_named(conn: &mut Conn, renaming: &Renaming) -> Result<Option<bool>, DbError> {
    let sequence_question = format!(
        "SELECT s.relname OPERATOR(pg_catalog.=) $4::text AS already
           FROM pg_catalog.pg_class t
           JOIN pg_catalog.pg_namespace n ON n.oid = t.relnamespace
           JOIN pg_catalog.pg_attribute a
             ON a.attrelid = t.oid AND a.attname = $3 AND a.attnum > 0 AND NOT a.attisdropped
           JOIN LATERAL ({}) own ON true
           JOIN pg_catalog.pg_class s ON s.oid = own.oid AND s.relnamespace = t.relnamespace
          WHERE n.nspname = $1 AND t.relname = $2",
        super::grants::OWNED_SEQUENCE
    );
    let (sql, params): (&str, Vec<&str>) = match renaming {
        Renaming::IndexClone {
            partition,
            parent,
            index,
            to,
        } => (
            "SELECT ci.relname = $6 AS already
               FROM pg_catalog.pg_class pt
               JOIN pg_catalog.pg_namespace pn ON pn.oid = pt.relnamespace
               JOIN pg_catalog.pg_index i ON i.indrelid = pt.oid
               JOIN pg_catalog.pg_class ci ON ci.oid = i.indexrelid
               JOIN pg_catalog.pg_inherits h ON h.inhrelid = ci.oid
               JOIN pg_catalog.pg_class pi ON pi.oid = h.inhparent
               JOIN pg_catalog.pg_index x ON x.indexrelid = pi.oid
               JOIN pg_catalog.pg_class par ON par.oid = x.indrelid
               JOIN pg_catalog.pg_namespace pan ON pan.oid = par.relnamespace
              WHERE pn.nspname = $1 AND pt.relname = $2
                AND pan.nspname = $3 AND par.relname = $4 AND pi.relname = $5",
            vec![
                &partition.schema,
                &partition.name,
                &parent.schema,
                &parent.name,
                index,
                to,
            ],
        ),
        Renaming::Sequence { column, to } => (
            // The sequence the column owns, found by OID as every question
            // of one is (`OWNED_SEQUENCE`): by name it would raise without
            // `USAGE` on the schema and lose every answer of the plan.
            // Owned, it lies in the table's schema, which the retune's own
            // `IF` compares too.
            &sequence_question,
            vec![
                &column.table.schema,
                &column.table.name,
                column.name.raw(),
                to,
            ],
        ),
    };
    let params: Vec<Param<'_>> = params.into_iter().map(Param::Str).collect();
    let rows = conn.query_with(sql, &params).await?;
    let [row] = rows.as_slice() else {
        return Ok(None);
    };
    Ok(Some(flag(row, "already")?))
}

/// What a default ACL's answer depends on: the schema, the kind of object
/// created and the privilege.
type DefaultAcl<'a> = (&'a str, super::data::Created, &'static str);

/// The default-ACL question a created securable's privilege demand asks.
fn default_acl_key(demand: &pbps_db::doctor::Demand, created: bool) -> Option<DefaultAcl<'_>> {
    let Right::Privilege(word) = &demand.right else {
        return None;
    };
    let (schema, kind) = created_kind(&demand.on).filter(|_| created)?;
    Some((schema, kind, word))
}

/// Each distinct default-ACL question the plan asks.
fn default_acl_questions(asked: &[Asked]) -> BTreeSet<DefaultAcl<'_>> {
    let keys = asked
        .iter()
        .filter_map(|a| default_acl_key(&a.demand, a.created));
    keys.collect()
}

/// What an earlier `GRANT` or `REVOKE` in the plan changes for a role the
/// account inherits from is not known now: its answer, held or missing, is
/// [`Holding::Unverified`]. An absent securable stays absent.
async fn unverified(
    conn: &mut Conn,
    asked: &[Asked],
    answers: &mut [Answer],
) -> Result<(), DbError> {
    let roles: BTreeSet<&str> = asked
        .iter()
        .flat_map(|a| a.regranted.iter().map(pbps_model::RoleName::raw))
        .collect();
    if roles.is_empty() {
        return Ok(());
    }
    // Bound as one JSON array, each name whole: a role's name may hold any
    // character, the separator a list would split on included.
    let names = serde_json::to_string(&roles).unwrap_or_default();
    let rows = conn
        .query_with(
            "SELECT r.rolname AS role_name
               FROM pg_catalog.pg_roles r
              WHERE r.rolname = ANY (ARRAY(
                      SELECT pg_catalog.json_array_elements_text($1::text::pg_catalog.json)))
                AND pg_catalog.pg_has_role(r.oid, 'USAGE')",
            &[Param::Str(&names)],
        )
        .await?;
    let mut member = BTreeSet::new();
    for row in &rows {
        member.insert(text(row, "role_name")?);
    }
    for answer in answers.iter_mut() {
        let Some(a) = asked.get(answer.asked) else {
            continue;
        };
        let changed = a.regranted.iter().any(|r| member.contains(r.raw()));
        if changed && answer.holding != Holding::Absent {
            answer.holding = Holding::Unverified;
        }
    }
    Ok(())
}

/// The relations the data-trigger guard's closure locks beyond the table a
/// write names, found by the guard's own walk (`reached_relations`), each
/// asked the lock's right and `USAGE` on its schema, since the guard names
/// it qualified. One query answers every relation, by the OIDs the walk
/// found, in their order.
async fn reached_answers(
    conn: &mut Conn,
    i: usize,
    write: &pbps_dialect::RowWrite,
    word: &'static str,
) -> Result<Vec<Answer>, DbError> {
    let oids = crate::data_triggers::reached_relations(conn, write).await?;
    if oids.is_empty() {
        return Ok(Vec::new());
    }
    let list = format!(
        "[{}]",
        oids.iter()
            .map(i64::to_string)
            .collect::<Vec<_>>()
            .join(",")
    );
    let rows = conn
        .query_with(
            "SELECT n.nspname AS schema_name, c.relname AS table_name,
                    pg_catalog.has_table_privilege(c.oid, $2) AS held,
                    pg_catalog.has_schema_privilege(n.oid, 'USAGE') AS usage_ok
               FROM pg_catalog.pg_class c
               JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
              WHERE c.oid IN (SELECT x.oid::pg_catalog.int8::pg_catalog.oid
                                FROM pg_catalog.json_array_elements_text(
                                         $1::text::pg_catalog.json) AS x(oid))
              ORDER BY c.oid",
            &[Param::Str(&list), Param::Str(word)],
        )
        .await?;
    let mut out = Vec::new();
    let right = reported(&Right::Privilege(word));
    for row in &rows {
        let table = ObjectName::new(text(row, "schema_name")?, text(row, "table_name")?);
        if table.schema == write.table.schema && table.name == write.table.name {
            continue;
        }
        let (on, schema) = (
            On::Relation(table.clone()),
            On::Schema(table.schema.clone()),
        );
        let said = answer(i, right.clone(), spell(&on), flag(row, "held")?.into());
        out.push(fixed(said, || privilege_on(word, &on)));
        let said = answer(i, "USAGE", spell(&schema), flag(row, "usage_ok")?.into());
        out.push(fixed(said, || usage_of(&schema)));
    }
    Ok(out)
}

/// The kind and schema of what a created securable is, as the default ACL
/// files it: `None` for one no privilege of the plan's is asked on.
fn created_kind(on: &On) -> Option<(&str, super::data::Created)> {
    use super::data::Created;
    match on {
        On::Relation(o) | On::Columns(o, _) | On::AnyColumn(o) => Some((&o.schema, Created::Table)),
        On::Type(o) => Some((&o.schema, Created::Type)),
        On::Routine(r) => Some((&r.name.schema, Created::Function)),
        On::Grant(pbps_model::GrantTarget::Sequence(c)) | On::Replaced(c) => {
            Some((&c.table.schema, Created::Sequence))
        }
        On::Schema(_)
        | On::Referrers(..)
        | On::Children(..)
        | On::Reached(_)
        | On::Numbered(_)
        | On::Search(..)
        | On::Extension(_)
        | On::Grant(_) => None,
    }
}

/// The tables inheriting from `parent` that hold their own `NOT NULL` on
/// `column`, found in the catalog as `clear_external_partitions` finds them
/// (direct children by `pg_inherits`): each gets its own `ALTER TABLE`, which
/// asks its owner and `USAGE` on its schema, as the apply login. None found
/// asks nothing, as the statement then runs on nothing.
async fn children_answers(
    conn: &mut Conn,
    i: usize,
    parent: &ObjectName,
    column: &str,
) -> Result<Vec<Answer>, DbError> {
    let rows = conn
        .query_with(
            "SELECT cn.nspname AS schema_name, c.relname AS table_name,
                    pg_catalog.pg_has_role(current_user, c.relowner, 'USAGE') AS owns,
                    pg_catalog.has_schema_privilege(cn.oid, 'USAGE') AS usage_ok
               FROM pg_catalog.pg_class p
               JOIN pg_catalog.pg_namespace pn ON pn.oid = p.relnamespace
               JOIN pg_catalog.pg_inherits i ON i.inhparent = p.oid
               JOIN pg_catalog.pg_attribute a
                 ON a.attrelid = i.inhrelid AND a.attname = $3 AND a.attnotnull
               JOIN pg_catalog.pg_class c ON c.oid = i.inhrelid
               JOIN pg_catalog.pg_namespace cn ON cn.oid = c.relnamespace
              WHERE pn.nspname = $1 AND p.relname = $2
              ORDER BY cn.nspname, c.relname",
            &[
                Param::Str(&parent.schema),
                Param::Str(&parent.name),
                Param::Str(column),
            ],
        )
        .await?;
    let mut out = Vec::new();
    for row in &rows {
        let child = ObjectName::new(text(row, "schema_name")?, text(row, "table_name")?);
        let (on, schema) = (
            On::Relation(child.clone()),
            On::Schema(child.schema.clone()),
        );
        let said = answer(i, OWNERSHIP, spell(&on), flag(row, "owns")?.into());
        out.push(fixed(said, || {
            super::remedy::remedy(&Right::Ownership, &on, None)
        }));
        let said = answer(i, "USAGE", spell(&schema), flag(row, "usage_ok")?.into());
        out.push(fixed(said, || usage_of(&schema)));
    }
    Ok(out)
}

/// The sequences an insert calls `nextval` on: those the DEFAULT of each
/// column it leaves out depends on, a partition's naming its root's
/// (DEC-2202.1), each asked `NEXTVAL`'s right. Named by OID, the DEFAULT
/// needs no `USAGE` on the sequence's schema (measured on 16 and 18). An
/// identity column has no DEFAULT: the engine calls its sequence.
async fn numbered_answers(
    conn: &mut Conn,
    i: usize,
    write: &pbps_dialect::RowWrite,
    word: &'static str,
) -> Result<Vec<Answer>, DbError> {
    let supplied: Vec<&str> = match &write.operation {
        pbps_dialect::RowOperation::Insert { columns } => {
            columns.iter().map(pbps_model::ColumnName::raw).collect()
        }
        pbps_dialect::RowOperation::Update { .. }
        | pbps_dialect::RowOperation::Delete
        | pbps_dialect::RowOperation::Rewrite { .. }
        | pbps_dialect::RowOperation::Copy { .. } => return Ok(Vec::new()),
    };
    let supplied = serde_json::to_string(&supplied).unwrap_or_default();
    let rows = conn
        .query_with(
            "SELECT DISTINCT sn.nspname AS schema_name, s.relname AS sequence_name,
                    pg_catalog.has_sequence_privilege(s.oid, $4) AS held
               FROM pg_catalog.pg_class t
               JOIN pg_catalog.pg_namespace n ON n.oid = t.relnamespace
               JOIN pg_catalog.pg_attrdef ad ON ad.adrelid = t.oid
               JOIN pg_catalog.pg_attribute a
                 ON a.attrelid = ad.adrelid AND a.attnum = ad.adnum
                AND NOT a.attisdropped AND a.attgenerated = ''
               JOIN pg_catalog.pg_depend d
                 ON d.classid = 'pg_catalog.pg_attrdef'::pg_catalog.regclass
                AND d.objid = ad.oid
                AND d.refclassid = 'pg_catalog.pg_class'::pg_catalog.regclass
               JOIN pg_catalog.pg_class s ON s.oid = d.refobjid AND s.relkind = 'S'
               JOIN pg_catalog.pg_namespace sn ON sn.oid = s.relnamespace
              WHERE n.nspname = $1 AND t.relname = $2
                AND a.attname <> ALL (ARRAY(
                      SELECT pg_catalog.json_array_elements_text($3::text::pg_catalog.json)))",
            &[
                Param::Str(&write.table.schema),
                Param::Str(&write.table.name),
                Param::Str(&supplied),
                Param::Str(word),
            ],
        )
        .await?;
    let right = reported(&Right::Privilege(word));
    let mut out = Vec::new();
    for row in &rows {
        let sequence = format!(
            "SEQUENCE {}.{}",
            spelled(&text(row, "schema_name")?),
            spelled(&text(row, "sequence_name")?)
        );
        let said = answer(
            i,
            right.clone(),
            sequence.clone(),
            flag(row, "held")?.into(),
        );
        out.push(fixed(said, || super::remedy::by_name(&right, &sequence)));
    }
    Ok(out)
}

/// `USAGE` on the schema of each sequence a `serial-sequences` grant or
/// revoke names: the emitter finds them on the table's partition root
/// (emit.rs `serial_sequence_permission`), whose schema need not be the
/// partition's (measured: a `GRANT` on a sequence in a schema the login may
/// not use is refused).
async fn serial_schemas(
    conn: &mut Conn,
    i: usize,
    table: &ObjectName,
) -> Result<Vec<Answer>, DbError> {
    let rows = conn
        .query_with(
            "SELECT DISTINCT sn.nspname AS schema_name,
                    pg_catalog.has_schema_privilege(sn.oid, 'USAGE') AS usage_ok
               FROM pg_catalog.pg_class t
               JOIN pg_catalog.pg_namespace n ON n.oid = t.relnamespace
               JOIN pg_catalog.pg_depend d
                 ON d.refobjid = COALESCE(pg_catalog.pg_partition_root(t.oid)::pg_catalog.oid, t.oid)
                AND d.refobjsubid > 0 AND d.deptype = 'a'
                AND d.classid = 'pg_catalog.pg_class'::pg_catalog.regclass
                AND d.refclassid = 'pg_catalog.pg_class'::pg_catalog.regclass
               JOIN pg_catalog.pg_class s ON s.oid = d.objid AND s.relkind = 'S'
               JOIN pg_catalog.pg_namespace sn ON sn.oid = s.relnamespace
              WHERE n.nspname = $1 AND t.relname = $2",
            &[Param::Str(&table.schema), Param::Str(&table.name)],
        )
        .await?;
    let mut out = Vec::new();
    for row in &rows {
        let on = On::Schema(text(row, "schema_name")?);
        let said = answer(i, "USAGE", spell(&on), flag(row, "usage_ok")?.into());
        out.push(fixed(said, || usage_of(&on)));
    }
    Ok(out)
}

fn answer(asked: usize, right: impl Into<String>, on: String, holding: Holding) -> Answer {
    let right = right.into();
    Answer {
        asked,
        right,
        on,
        holding,
        remedy: None,
    }
}

/// The answer with what repairs it, written only where it is missing.
fn fixed(mut answer: Answer, remedy: impl FnOnce() -> Remedy) -> Answer {
    if answer.holding == Holding::Missing {
        answer.remedy = Some(remedy());
    }
    answer
}

/// What repairs a missing `USAGE` on a schema.
fn usage_of(schema: &On) -> Remedy {
    super::remedy::remedy(&Right::Privilege("USAGE"), schema, None)
}

/// What repairs a missing privilege a plan's derived answer names.
fn privilege_on(word: &'static str, on: &On) -> Remedy {
    super::remedy::remedy(&Right::Privilege(word), on, None)
}

/// The ledger and the lock, through the plan-free `doctor`'s own questions
/// and its own [`super::missing`], over a [`Held`] that holds nothing else;
/// and the ledger's schema where it is absent, which `missing` leaves to its
/// caller.
async fn ledger_gaps(conn: &mut Conn) -> Result<LedgerGaps, DbError> {
    let mut held = Held::default();
    let schema = [crate::state::LEDGER_SCHEMA.to_owned()];
    for (_, present, schema) in super::read_schemas(conn, &schema).await? {
        held.ledger_schema = present.then_some(schema);
    }
    let ledger = ledger_tables();
    let tables = super::read_tables(conn, &ledger, &super::MANAGED_KINDS).await?;
    held.ledger_objects = (tables.into_iter())
        .filter_map(|(object, present, table)| present.then_some((object, table)))
        .collect();
    held.ledger_migration_needed = held.ledger_objects.contains_key(&ledger[0])
        && !crate::state::timeline_columns_present(conn).await?;
    let gaps = super::missing(&held).into_iter().map(|g| {
        let right = match g.permission {
            OWNERSHIP => Right::Ownership,
            word => Right::Privilege(word),
        };
        let remedy = match &g.securable {
            Securable::Schema(s) => super::remedy::remedy(&right, &On::Schema(s.clone()), None),
            Securable::Object(o) => super::remedy::remedy(&right, &On::Relation(o.clone()), None),
            other @ (Securable::Sequence(_) | Securable::Routine(..)) => {
                super::remedy::by_name(g.permission, &other.to_string())
            }
        };
        let gap = pbps_db::doctor::PermissionGap {
            permission: g.permission,
            securable: g.securable(),
            why: g.why,
        };
        (gap, remedy)
    });
    let absent = match held.ledger_schema {
        Some(_) => Vec::new(),
        None => vec![(
            spell(&On::Schema(crate::state::LEDGER_SCHEMA.to_owned())),
            "every apply keeps its ledger and its lock in it".to_owned(),
        )],
    };
    Ok((gaps.collect(), absent))
}

type LedgerGaps = (
    Vec<(pbps_db::doctor::PermissionGap, Remedy)>,
    Vec<(String, String)>,
);

/// A demand as the answers spell it, for one never asked: a right an
/// earlier creation in the plan meets (`permission.held-by-creation`).
pub fn spell_demand(demand: &pbps_db::doctor::Demand) -> (String, String) {
    (reported(&demand.right), spell(&demand.on))
}

/// A right as the findings name it. Ownership is no privilege, and no
/// `GRANT` gives it; an install's right depends on trust, which only an
/// asked install learns.
pub(super) fn reported(right: &Right) -> String {
    match right {
        // A list is "any of", as `has_table_privilege` reads it.
        Right::Privilege(word) => match word.rsplit_once(", ") {
            Some((first, last)) => format!("{first} or {last}"),
            None => (*word).to_owned(),
        },
        Right::Ownership => OWNERSHIP.to_owned(),
        Right::Drop => format!("{OWNERSHIP} (of it or of its schema)"),
        Right::GiveToOwner => GIVE_TO_OWNER.to_owned(),
        Right::GrantOption(p) => format!("{} WITH GRANT OPTION", grant_word(*p)),
        Right::Revoke(role, p) => {
            let (word, role) = (grant_word(*p), spelled(role.raw()));
            format!("the authority to revoke {word} from {role}")
        }
        Right::Install(_) => INSTALL.to_owned(),
    }
}

/// The word a `GRANT` of `p` spends: the sequences of `serial-sequences`
/// are granted `USAGE`.
pub(super) fn grant_word(p: Permission) -> &'static str {
    if p == Permission::SerialSequences {
        return "USAGE";
    }
    crate::emit::permission_sql(p).unwrap_or(p.as_str())
}

/// The securable as this engine's `GRANT` names it.
pub(super) fn spell(on: &On) -> String {
    let two = |o: &ObjectName| format!("{}.{}", spelled(&o.schema), spelled(&o.name));
    match on {
        On::Schema(s) => format!("SCHEMA {}", spelled(s)),
        On::Relation(o) | On::Referrers(o, _) => format!("TABLE {}", two(o)),
        On::Children(o, c) => {
            let column = spelled(c.raw());
            format!(
                "the partitions of TABLE {} that hold their own NOT NULL on {column}",
                two(o)
            )
        }
        On::Reached(w) => format!(
            "the tables the foreign-key actions of a write to TABLE {} write",
            two(&w.table)
        ),
        On::Numbered(w) => format!(
            "the sequences an INSERT INTO TABLE {} calls through its DEFAULTs",
            two(&w.table)
        ),
        On::Columns(o, columns) => {
            let columns: Vec<String> = columns.iter().map(|c| spelled(c.raw())).collect();
            format!("TABLE {} ({})", two(o), columns.join(", "))
        }
        On::AnyColumn(o) => format!("TABLE {} (any one column)", two(o)),
        On::Type(o) => format!("TYPE {}", two(o)),
        On::Routine(r) => {
            let args: Vec<String> = r.args.iter().map(|a| a.shown().to_string()).collect();
            format!("ROUTINE {}({})", two(&r.name), args.join(", "))
        }
        On::Extension(e) => format!("EXTENSION {}", spelled(e)),
        On::Search(kind, o) => format!("{} {}", kind.engine_word().to_uppercase(), two(o)),
        On::Grant(t) => super::grants::question(t, Permission::Select).0.to_string(),
        On::Replaced(c) => spell(&On::Grant(pbps_model::GrantTarget::Sequence(c.clone()))),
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
    let (mut cells, mut shown) = (Vec::new(), Vec::new());
    for (i, demand) in asked {
        // The word the question asks by; the answer reports `reported`.
        let word = match &demand.right {
            Right::Privilege(word) => *word,
            Right::Ownership => "OWNERSHIP",
            Right::Drop => "DROP",
            Right::GiveToOwner => "GIVE",
            Right::Install(_) => "INSTALL",
            Right::GrantOption(_) | Right::Revoke(..) => {
                let bug = "a grant demand reached the catalog question";
                return Err(DbError::BadRow(bug.into()));
            }
        };
        let (kind, schema, name, detail) = match (&demand.right, &demand.on) {
            (Right::Install(version), On::Extension(e)) => {
                ("install", String::new(), e.clone(), version.clone())
            }
            _ => catalog_key(&demand.on),
        };
        cells.push(i.to_string());
        cells.extend([kind.to_owned(), schema, name, detail]);
        cells.push(word.to_owned());
        shown.push(reported(&demand.right));
    }
    // A routine's argument types are compared as `format_type` spells them
    // on the empty path every connection pins (DEC-1564.1), as the plan
    // saved them.
    let mut rows = Vec::new();
    for (question, cells) in catalog_questions(&cells, PER_QUESTION) {
        let params: Vec<Param<'_>> = cells.iter().map(|c| Param::Str(c)).collect();
        rows.extend(conn.query_with(&question, &params).await?);
    }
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
    for ((i, demand), reported) in asked.iter().zip(shown) {
        let (present, ok, trusted) = found.get(&i.to_string()).copied().unwrap_or_default();
        let on = spell(&demand.on);
        // Trusted, so the database's `CREATE` is enough; otherwise only a
        // superuser may. A version the target does not offer is absent.
        let (right, on) = match (&demand.right, trusted) {
            (Right::Install(v), _) if !present => (reported, format!("{on} version {v}")),
            (Right::Install(v), Some(true)) => ("CREATE".into(), format!("DATABASE, for {on} {v}")),
            (Right::Install(v), _) => (
                "SUPERUSER".into(),
                format!("the role, for the untrusted {on} {v}"),
            ),
            _ => (reported, on),
        };
        let holding = if present { ok.into() } else { Holding::Absent };
        let said = answer(*i, right, on, holding);
        out.push(fixed(said, || {
            super::remedy::remedy(&demand.right, &demand.on, trusted)
        }));
    }
    Ok(out)
}

/// `(kind, schema, name, detail)` for the catalog question. `detail` is a
/// JSON array: the columns of a column set, or a routine's argument types.
fn catalog_key(on: &On) -> (&'static str, String, String, String) {
    let detail = |kind, o: &ObjectName, items: Vec<&str>| {
        let json = serde_json::to_string(&items).unwrap_or_default();
        (kind, o.schema.clone(), o.name.clone(), json)
    };
    let object = |kind, o: &ObjectName| (kind, o.schema.clone(), o.name.clone(), String::new());
    match on {
        On::Schema(s) => ("schema", s.clone(), String::new(), String::new()),
        On::Relation(o) => object("relation", o),
        On::Columns(o, columns) => detail("relation", o, columns.iter().map(|c| c.raw()).collect()),
        On::AnyColumn(o) => object("any column", o),
        On::Type(o) => object("type", o),
        On::Routine(r) => detail("routine", &r.name, r.args.iter().map(|a| a.raw()).collect()),
        On::Extension(e) => ("extension", String::new(), e.clone(), String::new()),
        On::Search(pbps_model::SearchKind::Dictionary, o) => object("dictionary", o),
        On::Search(pbps_model::SearchKind::Config, o) => object("configuration", o),
        // A column's own sequence, which a numbering conversion reads.
        On::Grant(pbps_model::GrantTarget::Sequence(c)) | On::Replaced(c) => {
            let o = &c.table;
            (
                "sequence",
                o.schema.clone(),
                o.name.clone(),
                c.name.raw().to_owned(),
            )
        }
        // Asked by their own questions above.
        On::Referrers(o, _)
        | On::Children(o, _)
        | On::Grant(pbps_model::GrantTarget::Object(o)) => object("none", o),
        On::Reached(w) | On::Numbered(w) => object("none", &w.table),
        On::Grant(_) => ("none", String::new(), String::new(), String::new()),
    }
}

/// Demands per catalog question: six parameters each, far inside the
/// protocol's limit of 65,535 for any plan.
const PER_QUESTION: usize = 1_000;

/// The catalog questions for `cells`, six per demand, at most `per` demands
/// each. Each demand carries its own index, so the answers join back.
fn catalog_questions(cells: &[String], per: usize) -> Vec<(String, &[String])> {
    (cells.chunks(6 * per))
        .map(|chunk| (catalog_question(chunk.len() / 6), chunk))
        .collect()
}

/// Finds each wanted row in its catalog (`o`), then asks the right of it.
/// `present` is false where no row was found: absent is not "not held". An
/// install asks the rule `extension_provider::script_privilege` measured: a
/// superuser, a version whose control file asks for none, or a trusted one
/// with the database's `CREATE`.
fn catalog_question(count: usize) -> String {
    let values = (0..count)
        .map(|row| {
            let cells: Vec<String> = (1..=6).map(|c| format!("${}::text", row * 6 + c)).collect();
            format!("({})", cells.join(", "))
        })
        .collect::<Vec<_>>()
        .join(", ");
    let owned = super::grants::OWNED_SEQUENCE;
    format!(
        "WITH wanted(i, kind, schema_name, object_name, detail, right_word) AS (VALUES {values})
SELECT w.i, o.oid IS NOT NULL AS present, o.trusted,
  CASE
    WHEN o.oid IS NULL THEN NULL
    WHEN w.right_word = 'OWNERSHIP' THEN pg_catalog.pg_has_role(current_user, o.owner, 'USAGE')
    WHEN w.right_word = 'DROP' THEN pg_catalog.pg_has_role(current_user, o.owner, 'USAGE')
      OR COALESCE((SELECT pg_catalog.pg_has_role(current_user, n.nspowner, 'USAGE')
                     FROM pg_catalog.pg_namespace n WHERE n.oid = o.nsp), false)
    WHEN w.right_word = 'GIVE' THEN COALESCE((SELECT r.rolsuper FROM pg_catalog.pg_roles r
                                               WHERE r.rolname = current_user), false)
      OR o.owner OPERATOR(pg_catalog.=) (SELECT r.oid FROM pg_catalog.pg_roles r
                                          WHERE r.rolname = current_user)
      OR (CASE WHEN pg_catalog.current_setting('server_version_num')::pg_catalog.int4
                    OPERATOR(pg_catalog.>=) 160000
               THEN pg_catalog.pg_has_role(current_user, o.owner, 'SET')
               ELSE pg_catalog.pg_has_role(current_user, o.owner, 'MEMBER') END
          AND pg_catalog.has_schema_privilege(o.owner, o.nsp, 'CREATE'))
    WHEN w.right_word = 'INSTALL' THEN (SELECT r.rolsuper FROM pg_catalog.pg_roles r
                                         WHERE r.rolname = current_user)
      OR NOT COALESCE(o.su, true)
      OR (COALESCE(o.trusted, false) AND pg_catalog.has_database_privilege(o.oid, 'CREATE'))
    WHEN w.kind = 'schema' THEN pg_catalog.has_schema_privilege(o.oid, w.right_word)
    WHEN w.kind = 'type' THEN pg_catalog.has_type_privilege(o.oid, w.right_word)
    WHEN w.kind = 'sequence' THEN pg_catalog.has_sequence_privilege(o.oid, w.right_word)
    WHEN w.kind = 'routine' THEN pg_catalog.has_function_privilege(o.oid, w.right_word)
    WHEN w.kind = 'any column' THEN pg_catalog.has_any_column_privilege(o.oid, w.right_word)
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
  LEFT JOIN pg_catalog.pg_namespace n ON n.nspname = w.schema_name
  LEFT JOIN LATERAL (
    SELECT n.oid, n.nspowner AS owner, NULL::oid AS nsp, NULL::boolean AS trusted,
           NULL::boolean AS su
     WHERE w.kind = 'schema' AND n.oid IS NOT NULL
    UNION ALL SELECT c.oid, c.relowner, c.relnamespace, NULL, NULL FROM pg_catalog.pg_class c
     WHERE w.kind IN ('relation', 'any column') AND c.relnamespace = n.oid
       AND c.relname = w.object_name
       AND c.relkind IN ('r', 'p', 'v', 'm', 'f')
    UNION ALL SELECT s.oid, s.relowner, s.relnamespace, NULL, NULL
      FROM pg_catalog.pg_class t
      JOIN pg_catalog.pg_attribute a ON a.attrelid = t.oid AND a.attname = w.detail
       AND a.attnum > 0 AND NOT a.attisdropped
      JOIN LATERAL ({owned}) own ON true
      JOIN pg_catalog.pg_class s ON s.oid = own.oid
     WHERE w.kind = 'sequence' AND t.relnamespace = n.oid AND t.relname = w.object_name
    UNION ALL SELECT t.oid, t.typowner, t.typnamespace, NULL, NULL FROM pg_catalog.pg_type t
     WHERE w.kind = 'type' AND t.typnamespace = n.oid AND t.typname = w.object_name
    UNION ALL SELECT p.oid, p.proowner, p.pronamespace, NULL, NULL FROM pg_catalog.pg_proc p
     WHERE w.kind = 'routine' AND p.pronamespace = n.oid AND p.proname = w.object_name
       AND ARRAY(SELECT pg_catalog.format_type(u.ty, NULL)
                   FROM pg_catalog.unnest(p.proargtypes) WITH ORDINALITY u(ty, pos) ORDER BY u.pos)
         = ARRAY(SELECT pg_catalog.json_array_elements_text(
                   CASE WHEN w.kind = 'routine' THEN w.detail::json END))
    UNION ALL SELECT e.oid, e.extowner, NULL, NULL, NULL FROM pg_catalog.pg_extension e
     WHERE w.kind = 'extension' AND e.extname = w.object_name
    UNION ALL SELECT d.oid, d.dictowner, d.dictnamespace, NULL, NULL FROM pg_catalog.pg_ts_dict d
     WHERE w.kind = 'dictionary' AND d.dictnamespace = n.oid AND d.dictname = w.object_name
    UNION ALL SELECT c.oid, c.cfgowner, c.cfgnamespace, NULL, NULL FROM pg_catalog.pg_ts_config c
     WHERE w.kind = 'configuration' AND c.cfgnamespace = n.oid AND c.cfgname = w.object_name
    UNION ALL SELECT d.oid, d.datdba, NULL, v.trusted, v.superuser
      FROM pg_catalog.pg_available_extension_versions v
      JOIN pg_catalog.pg_database d ON d.datname = pg_catalog.current_database()
     WHERE w.kind = 'install' AND v.name = w.object_name AND v.version = w.detail
  ) o ON true"
    )
}

/// A delete's asked index, its table, the keys dropped before it, and the
/// privilege its probe reads with.
type Referrers<'a> = (
    usize,
    &'a ObjectName,
    &'a BTreeSet<(ObjectName, String)>,
    &'static str,
);

/// The tables whose foreign key references a table, or one above it, found
/// in `pg_constraint` as the statements find them (`delete_reaches`): a row
/// delete's guard and a move out of a DEFAULT read each one's key columns as
/// the apply login. A key the plan drops first is not read (decision 513).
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
                   FROM pg_catalog.pg_class p
                   JOIN pg_catalog.pg_namespace pn ON pn.oid = p.relnamespace
                   JOIN LATERAL (SELECT p.oid UNION SELECT a.relid
                                   FROM pg_catalog.pg_partition_ancestors(p.oid) a) up(relid)
                     ON true
                   JOIN pg_catalog.pg_constraint con ON con.confrelid = up.relid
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
            let said = answer(*i, *word, spell(&on), flag(row, "held")?.into());
            out.push(fixed(said, || privilege_on(word, &on)));
            let schema = On::Schema(child.schema.clone());
            let said = answer(*i, "USAGE", spell(&schema), flag(row, "usage_ok")?.into());
            out.push(fixed(said, || usage_of(&schema)));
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
    let with = grant_with(p)?;
    let (securable, query, mut params) = super::grants::question(target, p);
    if let Some(unknown) = unsupported(conn, i, &with, &securable, p).await? {
        return Ok(vec![unknown]);
    }
    params.push(Param::Str(&with));
    let rows = crate::catalog::canonical_query(conn, &query, &params).await?;
    // The question asks the sequences a table owns, so the answer names
    // them, not the table the question is keyed by.
    let on = if p == Permission::SerialSequences {
        format!("the sequences owned by {securable}")
    } else {
        securable.to_string()
    };
    let mut out = Vec::new();
    if rows.is_empty() {
        out.push(answer(i, &*with, on.clone(), Holding::Absent));
    }
    for row in &rows {
        // The schema's question keeps a row for an absent target, and a
        // column's for its absent sequence.
        if matches!(
            target,
            pbps_model::GrantTarget::Schema(_) | pbps_model::GrantTarget::Sequence(_)
        ) && !flag(row, "present")?
        {
            out.push(answer(i, &*with, on.clone(), Holding::Absent));
            continue;
        }
        // `USAGE` on the target's schema is its own demand (decision 294).
        let said = answer(i, &*with, on.clone(), flag(row, "held")?.into());
        let (right, at) = (Right::GrantOption(p), On::Grant(target.clone()));
        out.push(fixed(said, || super::remedy::remedy(&right, &at, None)));
    }
    Ok(out)
}

/// The partitioned table at the top of `table`'s tree, or `table` itself
/// when it is none's partition or is not there.
async fn partition_root(conn: &mut Conn, table: &ObjectName) -> Result<ObjectName, DbError> {
    let rows = conn
        .query_with(
            "SELECT n.nspname AS schema_name, c.relname AS object_name
               FROM pg_catalog.pg_class t
               JOIN pg_catalog.pg_namespace tn ON tn.oid = t.relnamespace
               JOIN pg_catalog.pg_class c
                 ON c.oid = COALESCE(pg_catalog.pg_partition_root(t.oid), t.oid)
               JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
              WHERE tn.nspname = $1 AND t.relname = $2",
            &[Param::Str(&table.schema), Param::Str(&table.name)],
        )
        .await?;
    match rows.first() {
        Some(row) => Ok(ObjectName::new(
            text(row, "schema_name")?,
            text(row, "object_name")?,
        )),
        None => Ok(table.clone()),
    }
}

/// The grant option on `p`, as the findings name it: the sequences of
/// `serial-sequences` are granted `USAGE`.
fn grant_with(p: Permission) -> Result<String, DbError> {
    if p != Permission::SerialSequences {
        crate::emit::permission_sql(p).map_err(|e| DbError::BadRow(e.to_string()))?;
    }
    Ok(format!("{} WITH GRANT OPTION", grant_word(p)))
}

/// A privilege the server does not have yet, as the plan-free check says it
/// for a future target: `MAINTAIN` before PostgreSQL 17.
async fn unsupported(
    conn: &mut Conn,
    i: usize,
    with: &str,
    on: &Securable,
    p: Permission,
) -> Result<Option<Answer>, DbError> {
    if p != Permission::Maintain
        || crate::roles::server_version_num(conn).await? >= crate::roles::MAINTAIN_ARRIVED_IN
    {
        return Ok(None);
    }
    let right = format!("{with} (PostgreSQL 17 or later)");
    let said = answer(i, right, on.to_string(), Holding::Missing);
    Ok(Some(fixed(said, super::remedy::maintain)))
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
    // per revoked role: a plan revokes from few. Each role's rows are
    // decoded once and indexed, not decoded again for every revoked target.
    let roles: BTreeSet<&str> = asked.iter().map(|(_, _, r, _)| r.raw()).collect();
    let mut rows = BTreeMap::new();
    for role in roles {
        let query = super::grants::catalog_question(&super::values_list(1, 1));
        let got = crate::catalog::canonical_query(conn, &query, &[Param::Str(role)]).await?;
        rows.insert(role, got);
    }
    let mut entries = BTreeMap::new();
    for (role, rows) in &rows {
        entries.insert(*role, Entries::of(rows)?);
    }
    let mut out = Vec::new();
    for (i, target, role, p) in asked {
        // `serial-sequences` revokes `USAGE` on each sequence the table's
        // columns own (emit.rs `serial_sequence_permission`).
        let serial = *p == Permission::SerialSequences;
        if !serial && crate::emit::permission_sql(*p).is_err() {
            continue;
        }
        let word = grant_word(*p);
        // On a partition, the sequences are its root's, as the emitter finds
        // them through `pg_partition_root`.
        let revoked = match (target, serial) {
            (pbps_model::GrantTarget::Object(table), true) => {
                let root = partition_root(conn, table).await?;
                entries[role.raw()].sequences_of(&root, word)
            }
            (_, true) => Vec::new(),
            (_, false) => entries[role.raw()].on(&super::grants::question(target, *p).0, word),
        };
        for (securable, row) in revoked {
            let (grantor, named) = (spelled(&text(row, "grantor")?), spelled(role.raw()));
            let right = format!("the authority of grantor {grantor} to revoke {word} from {named}");
            let said = answer(*i, right, securable.to_string(), flag(row, "held")?.into());
            let revoke = Right::Revoke((*role).clone(), *p);
            out.push(fixed(said, || {
                super::remedy::remedy(&revoke, &On::Grant((*target).clone()), None)
            }));
        }
    }
    Ok(out)
}

/// One role's adopted ACL entries, decoded once and found by what a revoke
/// names: the securable and the privilege, or, for the sequences of a
/// table's serial columns, the table and the privilege. Each list keeps the
/// catalog's order.
struct Entries<'a> {
    all: Vec<(Securable, &'a Row)>,
    by_target: BTreeMap<(Securable, String), Vec<usize>>,
    by_table: BTreeMap<(ObjectName, String), Vec<usize>>,
}

impl<'a> Entries<'a> {
    fn of(rows: &'a [Row]) -> Result<Entries<'a>, DbError> {
        let mut entries = Entries {
            all: Vec::new(),
            by_target: BTreeMap::new(),
            by_table: BTreeMap::new(),
        };
        for row in rows {
            let Some(securable) = super::grants::catalog_securable(
                &text(row, "kind")?,
                ObjectName::new(text(row, "schema_name")?, text(row, "object_name")?),
                text(row, "signature")?,
                text(row, "column_name")?,
            ) else {
                continue;
            };
            let (at, word) = (entries.all.len(), text(row, "privilege")?);
            if let Securable::Sequence(c) = &securable {
                let key = (c.table.clone(), word.clone());
                entries.by_table.entry(key).or_default().push(at);
            }
            entries
                .by_target
                .entry((securable.clone(), word))
                .or_default()
                .push(at);
            entries.all.push((securable, row));
        }
        Ok(entries)
    }

    fn found(&self, at: Option<&Vec<usize>>) -> Vec<(&Securable, &'a Row)> {
        (at.into_iter().flatten())
            .map(|&i| (&self.all[i].0, self.all[i].1))
            .collect()
    }

    /// The entries of privilege `word` on exactly `on`.
    fn on(&self, on: &Securable, word: &str) -> Vec<(&Securable, &'a Row)> {
        self.found(self.by_target.get(&(on.clone(), word.to_owned())))
    }

    /// The entries of privilege `word` on a sequence of `table`.
    fn sequences_of(&self, table: &ObjectName, word: &str) -> Vec<(&Securable, &'a Row)> {
        self.found(self.by_table.get(&(table.clone(), word.to_owned())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn created(on: On, word: &'static str, created: bool) -> Asked {
        Asked {
            demand: pbps_db::doctor::Demand::new(Right::Privilege(word), on),
            created,
            regranted: BTreeSet::new(),
        }
    }

    /// The default ACL answers by schema, kind and privilege alone, so a plan
    /// that creates many tables in one schema asks it once for each
    /// privilege, however many tables spend it.
    #[test]
    fn the_default_acl_is_asked_once_per_schema_kind_and_privilege() {
        let table = |n: usize| On::Relation(ObjectName::new("app", format!("t{n}")));
        let mut asked: Vec<Asked> = (0..40)
            .flat_map(|n| {
                [
                    created(table(n), "SELECT", true),
                    created(table(n), "INSERT", true),
                ]
            })
            .collect();
        asked.push(created(
            On::Relation(ObjectName::new("other", "t")),
            "SELECT",
            true,
        ));
        asked.push(created(
            On::Type(ObjectName::new("app", "e")),
            "USAGE",
            true,
        ));
        let questions = default_acl_questions(&asked);
        assert_eq!(questions.len(), 4, "{questions:?}");
        // Negative: a demand on what exists already, or one that is no
        // privilege, asks the default ACL nothing.
        let existing = [created(table(0), "SELECT", false)];
        assert!(default_acl_questions(&existing).is_empty());
        let owner = Asked {
            demand: pbps_db::doctor::Demand::new(Right::Ownership, table(0)),
            created: true,
            regranted: BTreeSet::new(),
        };
        assert!(default_acl_questions(&[owner]).is_empty());
    }

    /// A plan of many demands is asked in several questions, each binding at
    /// most its share of parameters, and every demand's cells, its index
    /// first, reach exactly one of them in order.
    #[test]
    fn the_catalog_question_is_split_below_the_parameter_limit_keeping_each_index() {
        let cells: Vec<String> = (0..5)
            .flat_map(|i| {
                [
                    i.to_string(),
                    "relation".into(),
                    "s".into(),
                    "t".into(),
                    String::new(),
                    "SELECT".into(),
                ]
            })
            .collect();
        let questions = catalog_questions(&cells, 2);
        let sizes: Vec<usize> = questions.iter().map(|(_, c)| c.len()).collect();
        assert_eq!(sizes, vec![12, 12, 6]);
        for (question, chunk) in &questions {
            let last = format!("${}::text", chunk.len());
            assert!(question.contains(&last), "{question}");
            // Negative: no placeholder past what the question binds.
            assert!(!question.contains(&format!("${}::text", chunk.len() + 1)));
        }
        let joined: Vec<&String> = questions.iter().flat_map(|(_, c)| c.iter()).collect();
        assert_eq!(joined, cells.iter().collect::<Vec<_>>());
        let indices: Vec<&str> = questions
            .iter()
            .flat_map(|(_, c)| c.iter().step_by(6))
            .map(String::as_str)
            .collect();
        assert_eq!(indices, ["0", "1", "2", "3", "4"]);
        // Negative: nothing to ask is no question.
        assert!(catalog_questions(&[], 2).is_empty());
    }
}
