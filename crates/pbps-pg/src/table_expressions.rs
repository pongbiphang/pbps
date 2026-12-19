//! The admission predicate at the column-level expressions a plan introduces on
//! a table: CHECK, DEFAULT and generated columns (#2563, DEC-2563.4).
//!
//! Before this, a table's expressions were only change-detected (DEC-319.1): a
//! function any role owned ran as the deployer. Each change that carries one is
//! bound here, in a transaction that is rolled back, the way a requirement is,
//! and its stored tree names every routine it calls. A table that stands is
//! bound as a view over it, so the engine resolves the table's own name in an
//! expression as on the table itself (DEC-2563.8); a table the plan creates, and
//! a default, are bound on a temporary table with the table's columns. The
//! routines are judged by the one predicate ([`crate::input_path::judge_trees`],
//! [`crate::input_path::judge_view`]), so what a human reviews and pins is what
//! the engine would have run.
//!
//! The same function serves three moments. `plan` calls it to learn which
//! routines the review admits, so the plan can show and pin them; apply calls it
//! before the pre-flight probes, which evaluate these expressions over the
//! stored rows; and apply calls it again before each statement that introduces
//! an expression, when everything the plan created earlier exists. That last
//! call is what judges a routine or a type the same plan creates: the earlier
//! two cannot bind it, and say so as a note rather than refuse.

use pbps_db::{Conn, Param};
use pbps_model::ColumnChange;
use pbps_model::ConstraintChange;
use pbps_model::IndexChange;
use pbps_model::PolicyChange;
use pbps_model::TableChange;
use pbps_model::TypeValueChange;
use pbps_model::escape::Escaped;
use pbps_model::table_expressions::{carries, domain_code, judged};
use pbps_model::{Change, ManagedType, TableName, TypeRef, ValueSource};

use crate::admission::Admission;
use crate::input_path::{Part, Use, judge_trees};
use crate::pins::Within;

/// The savepoint the early binding runs inside. The binding table itself is
/// named for the table it stands for ([`Spec::bound`]).
const TEMP: &str = "pbps_table_expressions";

/// The placeholder name of the column an existing column's new expression is
/// bound as; [`name_bound_columns`] replaces it before anything runs.
const BIND: &str = "pbps_bound";

/// The domain a created domain's code is bound as. Another name than [`TEMP`],
/// which a table's row type would share the namespace with.
const TEMP_DOMAIN: &str = "pbps_domain_expressions";

/// The view a table that stands is bound as (DEC-2563.8), in the session's own
/// `pg_temp`.
const TEMP_VIEW: &str = "pbps_table_expressions_view";

/// When the expressions are judged, which decides what an unbindable one means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Moment {
    /// Plan time and the pre-flight: objects the plan creates do not exist yet,
    /// so an expression that does not bind is a note, judged later.
    Early,
    /// Just before the statement that introduces them: whatever the plan
    /// created earlier exists, so an expression that does not bind is refused
    /// rather than run unjudged.
    Statement,
}

/// The statement shape of one change's expressions.
struct Spec {
    /// What a refusal calls them: `the CHECK `positive` of app.t`.
    what: String,
    /// The table they belong to, as a refusal shows it.
    table: String,
    /// The schema whose path the statement that carries them runs on.
    schema: String,
    /// The name of the table they belong to. The binding table of a table the
    /// plan creates takes it, in `pg_temp`, so a column an expression qualifies
    /// with the table's name (`CHECK (t.a > 0)`) resolves as it does on the real
    /// table. A table of that name already in the session's `pg_temp` makes the
    /// binding fail to build, which is an expression that cannot be bound, never
    /// a table dropped. A table that stands needs none: it is bound as a view
    /// over the table itself ([`Spec::on_table`]).
    bound: String,
    /// Whether the expressions are bound as a view over the real table
    /// (DEC-2563.8) rather than as the temporary copy the other changes use. It
    /// is a fact of the change's kind, never found by trying: every expression
    /// of a table that stands except a default, which cannot name a column or
    /// the row at all.
    on_table: bool,
    /// The table the columns are copied from, or `None` for a table the plan
    /// creates, whose columns are all listed. A view over the real table
    /// selects from it.
    like: Option<TableName>,
    /// Name in the temporary table, the name to show, the type, the value.
    columns: Vec<Column>,
    checks: Vec<(String, String)>,
    /// An index or an exclusion constraint whose expressions are bound.
    keyed: Option<Keyed>,
    /// A policy created on the binding table, by name.
    policy: Option<(String, Box<pbps_model::RowPolicy>)>,
}

/// The keys and the filter of an index or of an exclusion constraint, which are bound
/// alike: an exclusion's `ADD ... EXCLUDE` evaluates its keys and its predicate over the
/// stored rows as the deployment role, as an index build does (#2448 PR D review).
struct Keyed {
    /// What a refusal calls it: `index` or `exclusion constraint`.
    noun: &'static str,
    name: String,
    keys: Vec<pbps_model::IndexColumn>,
    filter: Option<String>,
}

impl Keyed {
    fn of_index(name: &pbps_model::ObjectLocalName, index: &pbps_model::Index) -> Self {
        Self {
            noun: "index",
            name: name.shown().to_string(),
            keys: index.columns.clone(),
            filter: index.filter.clone(),
        }
    }

    fn of_exclusion(
        name: &pbps_model::ObjectLocalName,
        exclusion: &pbps_model::ExclusionConstraint,
    ) -> Self {
        Self {
            noun: "exclusion constraint",
            name: name.shown().to_string(),
            keys: exclusion.keys.iter().map(|k| k.key.clone()).collect(),
            filter: exclusion.filter.clone(),
        }
    }
}

/// One CHECK of the binding table and what its tree is called in a refusal.
struct Constraint {
    name: String,
    expression: String,
    label: String,
    /// A clause of a CHECK, a filter or a policy, which must be a boolean.
    /// A key and a generated expression are bound `IS NOT NULL` already.
    boolean: bool,
}

struct Column {
    bound: String,
    shown: String,
    ty: String,
    value: Option<Value>,
}

enum Value {
    Default(String),
    Generated(String),
}

impl Spec {
    /// The binding table as SQL spells it.
    fn relation(&self) -> Result<String, String> {
        Ok(format!(
            "pg_temp.{}",
            crate::quote(&self.bound).map_err(|e| e.to_string())?
        ))
    }

    /// The same, as the text of a `regclass` literal.
    fn regclass(&self) -> Result<String, String> {
        Ok(format!(
            "'{}'::pg_catalog.regclass",
            self.relation()?.replace('\'', "''")
        ))
    }

    /// Everything bound as a CHECK. Binding a generated column, an index key
    /// or an index filter as the column or index it is would let the engine
    /// fold the expression while it prepares the object: measured on 16 and
    /// 18, a call of an IMMUTABLE function with constant arguments runs then,
    /// before anything has judged it. A CHECK is stored as written. A generated
    /// expression is bound cast to the column's type, which is where its
    /// assignment coercion would put any cast routine; a key is bound as
    /// `IS NOT NULL`, which adds a node and no routine.
    fn constraints(&self) -> Vec<Constraint> {
        let mut taken: std::collections::BTreeSet<String> =
            self.checks.iter().map(|(n, _)| n.clone()).collect();
        let mut fresh = |prefix: &str| {
            let mut name = prefix.to_owned();
            let mut n = 0_usize;
            while taken.contains(&name) {
                n += 1;
                name = format!("{prefix}_{n}");
            }
            taken.insert(name.clone());
            name
        };
        let mut out: Vec<Constraint> = self
            .checks
            .iter()
            .map(|(name, expression)| Constraint {
                name: name.clone(),
                expression: expression.clone(),
                label: format!("the CHECK `{name}` of {}", self.table),
                boolean: true,
            })
            .collect();
        for c in &self.columns {
            if let Some(Value::Generated(e)) = &c.value {
                out.push(Constraint {
                    name: fresh("pbps_generated"),
                    expression: format!("({e}\n)::{} IS NOT NULL", c.ty),
                    label: format!("the generated expression of {}.{}", self.table, c.shown),
                    boolean: false,
                });
            }
        }
        if let Some(Keyed {
            noun,
            name,
            keys,
            filter,
        }) = &self.keyed
        {
            for (i, column) in keys.iter().enumerate() {
                if let pbps_model::IndexKey::Expression(text) = &column.key {
                    out.push(Constraint {
                        name: fresh("pbps_key"),
                        expression: format!("({text}\n) IS NOT NULL"),
                        label: format!("key {} of {noun} `{name}` on {}", i + 1, self.table),
                        boolean: false,
                    });
                }
            }
            if let Some(filter) = filter {
                out.push(Constraint {
                    name: fresh("pbps_filter"),
                    expression: filter.clone(),
                    label: format!("the filter of {noun} `{name}` on {}", self.table),
                    boolean: true,
                });
            }
        }
        out
    }

    /// What a view over the real table selects, one target entry each, and what
    /// a refusal calls it. A clause is selected `IS TRUE`, which is where the
    /// engine's own demand that it be a boolean lands for a select list, and
    /// which adds a node and no routine; a key and a generated expression keep
    /// the `IS NOT NULL` wrapper of [`Self::constraints`]. Every item closes on
    /// its own line, so one ending in a `--` comment cannot swallow what follows.
    fn entries(&self) -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = self
            .constraints()
            .into_iter()
            .map(|c| {
                let item = if c.boolean {
                    format!("({}\n) IS TRUE", c.expression)
                } else {
                    c.expression
                };
                (c.label, item)
            })
            .collect();
        if let Some((name, policy)) = &self.policy {
            for (part, clause) in [("USING", &policy.using), ("WITH CHECK", &policy.with_check)] {
                if let Some(clause) = clause {
                    out.push((
                        format!("the {part} of policy `{name}` on {}", self.table),
                        format!("({}\n) IS TRUE", clause.raw()),
                    ));
                }
            }
        }
        out
    }
}

/// Whether `change` is bound as a view over the table it is about, which stands
/// (DEC-2563.8): every expression of a table that exists, except a default.
/// [`Spec::on_table`] is this, read where the spec is built; the cleanup needs it
/// without one.
#[allow(
    clippy::wildcard_enum_match_arm,
    reason = "the changes that carry no table expression are every other one"
)]
fn binds_on_table(change: &Change) -> bool {
    match change {
        Change::Constraint(ConstraintChange::AddCheck { .. })
        | Change::Index(IndexChange::AddIndex { .. })
        | Change::Constraint(ConstraintChange::SetExclusion { to: Some(_), .. })
        | Change::Policy(PolicyChange::CreatePolicy { .. })
        | Change::Column(ColumnChange::AlterColumnExpression { .. }) => true,
        Change::Column(ColumnChange::AddColumn { column, .. }) => {
            matches!(column.value_source, ValueSource::Generated(_))
        }
        _ => false,
    }
}

/// The name of the table `change` is about: what its binding table is called.
#[allow(
    clippy::wildcard_enum_match_arm,
    reason = "the changes that carry no table expression are every other one"
)]
fn bound_table(change: &Change) -> Option<&str> {
    match change {
        Change::Table(TableChange::CreateTable { name, .. }) => Some(&name.name),
        Change::Column(ColumnChange::AddColumn { table, .. })
        | Change::Constraint(ConstraintChange::AddCheck { table, .. })
        | Change::Index(IndexChange::AddIndex { table, .. })
        | Change::Constraint(ConstraintChange::SetExclusion {
            table, to: Some(_), ..
        })
        | Change::Policy(PolicyChange::CreatePolicy { table, .. }) => Some(&table.name),
        Change::Column(ColumnChange::AlterColumnDefault { column, .. })
        | Change::Column(ColumnChange::AlterColumnExpression { column, .. }) => {
            Some(&column.table.name)
        }
        _ => None,
    }
}

/// Whether a pre-flight probe can evaluate the expressions `change` carries over
/// stored rows, so that leaving them unjudged must leave the probe unrun. The
/// only probe that evaluates an index is the duplicate count of a unique index
/// under a filter; no probe evaluates a policy, a domain the plan creates or
/// alters, or an exclusion constraint, whose own add is the one evaluation.
#[must_use]
#[allow(
    clippy::wildcard_enum_match_arm,
    reason = "every change this module judges, but these, can be probed"
)]
pub fn probed(change: &Change) -> bool {
    match change {
        // The preflight skips a recipe (the complete rebuild is recertified under its
        // source-tree lock), so no probe evaluates what its definition holds.
        Change::Index(IndexChange::BuildPartitionedIndex(_)) => false,
        Change::Index(IndexChange::AddIndex { index, .. }) => {
            index.unique && index.filter.is_some()
        }
        Change::Policy(PolicyChange::CreatePolicy { .. })
        | Change::Constraint(ConstraintChange::SetExclusion { .. }) => false,
        // A retype's copy makes a rebuilt domain's replacement, whose checks
        // run over the stored rows (ADR-0021).
        Change::TypeValue(TypeValueChange::EnumRebuild { .. }) => true,
        _ => domain_code(change).is_none(),
    }
}

/// What judging a change's expressions came to. Two cases that must not be
/// read alike: only `Admitted` means the routines were judged and admitted, so
/// nothing may evaluate the expressions on any other reading (a pre-flight
/// probe runs them over stored rows).
#[derive(Debug, PartialEq, Eq)]
#[must_use]
pub enum Vetted {
    /// Every expression was bound and judged, or the change carries none.
    Admitted,
    /// Some could not be bound yet (before the plan creates what they use, or
    /// where the role cannot build the binding table); the notes say which.
    /// They are judged at the statement that introduces them.
    Unjudged(Vec<String>),
}

impl Vetted {
    /// For the moment that cannot leave anything unjudged: the statement
    /// itself, where an expression that does not bind is already a refusal.
    ///
    /// # Errors
    /// Anything but `Admitted`.
    pub fn admitted(self) -> Result<(), String> {
        match self {
            Self::Admitted => Ok(()),
            Self::Unjudged(notes) => Err(notes.join("; ")),
        }
    }
}

/// Why a change's expressions are refused.
#[derive(Debug, thiserror::Error)]
#[error("{message}")]
pub struct Unvetted {
    message: String,
    /// The engine's error where it denied a privilege the binding needs: its
    /// sentence names the type or schema (DEC-3502.3). A frame of its own, so a
    /// durable record keeps this tool's words and redacts the server's
    /// (DECISIONS 455).
    #[source]
    denied: Option<pbps_db::DbError>,
}

impl From<String> for Unvetted {
    fn from(message: String) -> Self {
        Self {
            message,
            denied: None,
        }
    }
}

/// Judges the expressions `change` introduces. `Err` is a refusal, with the
/// fix; `Unjudged` is returned only before the statement.
pub async fn vet_change(
    conn: &mut Conn,
    admission: &Admission,
    within: Within,
    moment: Moment,
    change: &Change,
) -> Result<Vetted, Unvetted> {
    if !carries(change) {
        return Ok(Vetted::Admitted);
    }
    let change = &*judged(change);
    if within == Within::CallersTransaction {
        return vet_in_callers_transaction(conn, admission, moment, change).await;
    }
    let framing = crate::input_path::framing(within, TEMP);
    conn.begin(&framing).await.map_err(|_| {
        "the expressions of a table could not be vetted: no transaction to bind them in".to_owned()
    })?;
    let result = vet_bound(conn, admission, moment, change).await;
    let closed = conn.rollback(&framing).await;
    let notes = result?;
    closed.map_err(|_| {
        "the expressions of a table could not be vetted: its transaction did not close".to_owned()
    })?;
    Ok(notes)
}

/// Binds inside the apply's own transaction, with no savepoint: measured on
/// PostgreSQL 18, a savepoint taken after an `ALTER DOMAIN` of that
/// transaction makes a later `CREATE TABLE` fail with "cannot start a
/// subtransaction when there are unprocessed inval messages" (XX000). A bind
/// that fails here is a refusal, which ends the apply and rolls the whole
/// transaction back, so only a bind that succeeds has to clean up after
/// itself: the temporary table, and the `search_path` it set.
async fn vet_in_callers_transaction(
    conn: &mut Conn,
    admission: &Admission,
    moment: Moment,
    change: &Change,
) -> Result<Vetted, Unvetted> {
    let unclean = || {
        "the expressions of a table could not be vetted: its binding table could not be removed"
            .to_owned()
    };
    let rows = conn
        .query("SELECT pg_catalog.current_setting('search_path') AS path")
        .await
        .map_err(|_| unclean())?;
    let path = rows
        .first()
        .and_then(|r| r.try_get::<&str>("path").ok().flatten())
        .map(str::to_owned)
        .ok_or_else(unclean)?;
    let admitted = vet_bound(conn, admission, moment, change).await?;
    // Only a binding that stood is removed: an unjudged one never built its
    // table, and a table of that name in the session is not ours to drop.
    if admitted != Vetted::Admitted {
        return Ok(admitted);
    }
    let drop = match (domain_code(change), bound_table(change)) {
        (Some(_), _) => format!("DROP DOMAIN IF EXISTS pg_temp.{TEMP_DOMAIN}"),
        (None, _) if binds_on_table(change) => format!("DROP VIEW IF EXISTS pg_temp.{TEMP_VIEW}"),
        (None, Some(table)) => format!(
            "DROP TABLE IF EXISTS pg_temp.{}",
            crate::quote(table).map_err(|_| unclean())?
        ),
        (None, None) => return Ok(admitted),
    };
    conn.execute(&drop).await.map_err(|_| unclean())?;
    conn.execute_with(
        "SELECT pg_catalog.set_config('search_path', $1::pg_catalog.text, true)",
        &[pbps_db::Param::Str(&path)],
    )
    .await
    .map_err(|_| unclean())?;
    Ok(admitted)
}

async fn vet_bound(
    conn: &mut Conn,
    admission: &Admission,
    moment: Moment,
    change: &Change,
) -> Result<Vetted, Unvetted> {
    let zone = conn
        .session_zone()
        .cloned()
        .unwrap_or_else(pbps_model::SessionZone::utc);
    conn.execute(&crate::session_pins(&zone)).await.map_err(|_| {
        "the expressions of a table could not be vetted: its session settings could not be pinned"
            .to_owned()
    })?;
    let unbound = |what: &str, why: &str| unbound(moment, what, why);
    if let Some((name, domain)) = domain_code(change) {
        return vet_domain(conn, admission, moment, &describe(change), &name, &domain).await;
    }
    let mut spec = match spec(conn, change).await {
        Ok(Some(spec)) => spec,
        Ok(None) => return Ok(Vetted::Admitted),
        Err(why) => return unbound(&describe(change), &why),
    };
    if spec.on_table {
        return vet_on_table(conn, admission, moment, &spec).await;
    }
    if let Some(table) = spec.like.clone() {
        match column_names(conn, &table).await {
            Ok(taken) => name_bound_columns(&mut spec, taken),
            Err(why) => return unbound(&spec.what, &why),
        }
    }
    bind_path(conn, &spec.schema, &spec.what).await?;
    // The extended protocol refuses more than one command, so an expression that
    // closes its clause and adds a statement is refused as one that does not
    // bind, never run before it is judged (as for a requirement, DEC-1635.4).
    if let Err(e) = conn.execute_with(&create_statement(&spec)?, &[]).await {
        return bind_failed(moment, &spec.what, e);
    }
    let unreadable = || {
        format!(
            "{} could not be vetted: the catalog could not be read",
            spec.what
        )
    };
    let like_columns = match &spec.like {
        Some(table) => crate::input_path::column_count(conn, table)
            .await
            .map_err(|_| unreadable())?,
        None => 0,
    };
    let constraints = spec.constraints();
    let regclass = spec.regclass()?;
    let expected = [
        like_columns + count(spec.columns.len()),
        count(constraints.len()),
        count(
            spec.columns
                .iter()
                .filter(|c| matches!(c.value, Some(Value::Default(_))))
                .count(),
        ),
    ];
    let shape = conn
        .query(&format!(
            "SELECT
               (SELECT count(*) FROM pg_catalog.pg_attribute a
                 WHERE a.attrelid OPERATOR(pg_catalog.=) r.oid
                   AND a.attnum OPERATOR(pg_catalog.>) 0 AND NOT a.attisdropped)::pg_catalog.int4 AS columns,
               (SELECT count(*) FROM pg_catalog.pg_constraint c
                 WHERE c.conrelid OPERATOR(pg_catalog.=) r.oid
                   AND c.contype OPERATOR(pg_catalog.<>) 'n')::pg_catalog.int4 AS constraints,
               (SELECT count(*) FROM pg_catalog.pg_attrdef d
                 WHERE d.adrelid OPERATOR(pg_catalog.=) r.oid)::pg_catalog.int4 AS defaults
               FROM pg_catalog.pg_class r
              WHERE r.oid OPERATOR(pg_catalog.=) {regclass}"
        ))
        .await
        .map_err(|_| unreadable())?;
    let counts: Option<Vec<i32>> = shape.first().and_then(|row| {
        ["columns", "constraints", "defaults"]
            .iter()
            .map(|name| row.try_get::<i32>(name).ok().flatten())
            .collect()
    });
    if counts.as_deref() != Some(&expected) {
        return Err(format!(
            "{} are more than the expressions declared: one closes its clause and adds to the \
             statement, and each may be the one expression and nothing else; nothing has been changed",
            spec.what
        )
            .into());
    }
    let rows = conn
        .query(&format!(
            "SELECT 'check' AS kind, c.conname::pg_catalog.text AS name, c.conbin::pg_catalog.text AS tree
               FROM pg_catalog.pg_constraint c
              WHERE c.conrelid OPERATOR(pg_catalog.=) {regclass}
                AND c.contype OPERATOR(pg_catalog.=) 'c'
             UNION ALL
             SELECT 'default', a.attname::pg_catalog.text, d.adbin::pg_catalog.text
               FROM pg_catalog.pg_attrdef d
               JOIN pg_catalog.pg_attribute a
                 ON a.attrelid OPERATOR(pg_catalog.=) d.adrelid AND a.attnum OPERATOR(pg_catalog.=) d.adnum
              WHERE d.adrelid OPERATOR(pg_catalog.=) {regclass}"
        ))
        .await
        .map_err(|_| unreadable())?;
    let mut trees = Vec::new();
    for row in &rows {
        let (Some(kind), Some(name), Some(tree)) = (
            row.try_get::<&str>("kind").ok().flatten(),
            row.try_get::<&str>("name").ok().flatten(),
            row.try_get::<&str>("tree").ok().flatten(),
        ) else {
            return Err(unreadable().into());
        };
        let label = if kind == "check" {
            let Some(found) = constraints.iter().find(|c| c.name == name) else {
                return Err(too_many(&spec.what).into());
            };
            found.label.clone()
        } else {
            format!(
                "the DEFAULT of {}.{}",
                spec.table,
                shown_column(&spec, name)
            )
        };
        trees.push((
            Use {
                ty: label,
                part: Part::TableExpression,
            },
            tree.to_owned(),
        ));
    }
    judge(conn, admission, trees, &spec.what).await
}

/// Binds the expressions of a table that stands as a view over it, and judges
/// the one stored rule (DEC-2563.8). The view selects from the real table with
/// no alias, so the engine resolves every spelling of the table in an expression
/// (`t`, `t.*`, `t.col`, `(t).col`, `app.t.col`) as it does on the table itself,
/// and a whole row has the table's own row type. Creating a view analyses its
/// query and plans nothing, so nothing in it runs (measured on 16 and 18, with a
/// constant call in a select list and a clause); it asks for `USAGE` on the
/// schema and nothing else, and it holds `ACCESS SHARE` on the table as the
/// copy it replaces did.
async fn vet_on_table(
    conn: &mut Conn,
    admission: &Admission,
    moment: Moment,
    spec: &Spec,
) -> Result<Vetted, Unvetted> {
    let unbound = |why: &str| unbound(moment, &spec.what, why);
    let Some(table) = &spec.like else {
        return unbound("0A000");
    };
    let entries = spec.entries();
    if entries.is_empty() {
        return Ok(Vetted::Admitted);
    }
    bind_path(conn, &spec.schema, &spec.what).await?;
    let items = entries
        .iter()
        .enumerate()
        .map(|(i, (_, item))| format!("{item} AS c{i}"))
        .collect::<Vec<_>>()
        .join(", ");
    let relation = format!("pg_temp.{TEMP_VIEW}");
    // One statement, by the protocol: an expression that closes its clause and
    // adds a command is refused as one that does not bind (DEC-1635.4).
    if let Err(e) = conn
        .execute_with(
            &format!(
                "CREATE TEMPORARY VIEW {relation} AS SELECT {items} FROM {}",
                crate::emit::qualified(table).map_err(|e| e.to_string())?
            ),
            &[],
        )
        .await
    {
        return bind_failed(moment, &spec.what, e);
    }
    let unreadable = || {
        format!(
            "{} could not be vetted: the catalog could not be read",
            spec.what
        )
    };
    let rows = conn
        .query(&format!(
            "SELECT r.ev_action::pg_catalog.text AS rule FROM pg_catalog.pg_rewrite r
              WHERE r.ev_class OPERATOR(pg_catalog.=) '{relation}'::pg_catalog.regclass"
        ))
        .await
        .map_err(|_| unreadable())?;
    let [row] = rows.as_slice() else {
        return Err(unreadable().into());
    };
    let Some(rule) = row.try_get::<&str>("rule").ok().flatten() else {
        return Err(unreadable().into());
    };
    let uses = entries
        .into_iter()
        .map(|(label, _)| Use {
            ty: label,
            part: Part::TableExpression,
        })
        .collect();
    let what = &spec.what;
    crate::input_path::judge_view(conn, admission, rule, uses, &|why: &str| {
        format!("{what} {why}")
    })
    .await?;
    Ok(Vetted::Admitted)
}

async fn judge(
    conn: &mut Conn,
    admission: &Admission,
    trees: Vec<(Use, String)>,
    what: &str,
) -> Result<Vetted, Unvetted> {
    judge_trees(conn, admission, trees, false, &|why: &str| {
        format!("{what} {why}")
    })
    .await?;
    Ok(Vetted::Admitted)
}

/// The code of a created, rebuilt or altered domain, bound as a domain of the
/// session's own `pg_temp` and read from `pg_constraint.conbin` and
/// `pg_type.typdefaultbin` (DEC-2563.5).
async fn vet_domain(
    conn: &mut Conn,
    admission: &Admission,
    moment: Moment,
    what: &str,
    name: &TypeRef,
    domain: &ManagedType,
) -> Result<Vetted, Unvetted> {
    let ManagedType::Domain {
        default, checks, ..
    } = domain
    else {
        return Ok(Vetted::Admitted);
    };
    let temp = TableName::new("pg_temp", TEMP_DOMAIN);
    let sql = crate::emit::domain_sql(&temp, domain).map_err(|e| e.to_string())?;
    // The statement that creates the domain runs on its schema's path.
    bind_path(conn, name.schema(), what).await?;
    if let Err(e) = conn.execute_with(&sql, &[]).await {
        return bind_failed(moment, what, e);
    }
    let unreadable = || format!("{what} could not be vetted: the catalog could not be read");
    let rows = conn
        .query(&format!(
            "SELECT 'default' AS kind, ''::pg_catalog.text AS name, t.typdefaultbin::pg_catalog.text AS tree
               FROM pg_catalog.pg_type t
              WHERE t.oid OPERATOR(pg_catalog.=) 'pg_temp.{TEMP_DOMAIN}'::pg_catalog.regtype
                AND t.typdefaultbin IS NOT NULL
             UNION ALL
             SELECT 'check', c.conname::pg_catalog.text, c.conbin::pg_catalog.text
               FROM pg_catalog.pg_constraint c
              WHERE c.contypid OPERATOR(pg_catalog.=) 'pg_temp.{TEMP_DOMAIN}'::pg_catalog.regtype
                AND c.contype OPERATOR(pg_catalog.=) 'c'"
        ))
        .await
        .map_err(|_| unreadable())?;
    let mut trees = Vec::new();
    let (mut defaults, mut checked) = (0, 0);
    for row in &rows {
        let (Some(kind), Some(label), Some(tree)) = (
            row.try_get::<&str>("kind").ok().flatten(),
            row.try_get::<&str>("name").ok().flatten(),
            row.try_get::<&str>("tree").ok().flatten(),
        ) else {
            return Err(unreadable().into());
        };
        let shown = name.shown();
        let label = if kind == "default" {
            defaults += 1;
            format!("the DEFAULT of domain {shown}")
        } else {
            checked += 1;
            format!("the CHECK `{label}` of domain {shown}")
        };
        trees.push((
            Use {
                ty: label,
                part: Part::TableExpression,
            },
            tree.to_owned(),
        ));
    }
    // A domain over a domain takes the base's default when it declares none
    // (measured: DEC-2537), so an undeclared default may be there once; a declared
    // one replaces it and is the only one.
    if defaults > 1 || (default.is_some() && defaults != 1) || checked != checks.len() {
        return Err(too_many(what).into());
    }
    judge(conn, admission, trees, what).await
}

fn too_many(what: &str) -> String {
    format!(
        "{what} are more than the expressions declared: one closes its clause and adds to the \
         statement, and each may be the one expression and nothing else; nothing has been changed"
    )
}

/// The trees the policy bound on the binding table stores. Held to the
/// one policy declared: a text that closes its clause and adds a check changes
/// which of USING and WITH CHECK are there, and is refused.
/// A failure to bind is a note before the statement and a refusal at it.
fn unbound(moment: Moment, what: &str, why: &str) -> Result<Vetted, Unvetted> {
    match moment {
        Moment::Early => Ok(Vetted::Unjudged(vec![note(what, why)])),
        Moment::Statement => Err(statement_refusal(what, why).into()),
    }
}

/// [`unbound`] for the statement that binds: where the engine denied a
/// privilege, its own sentence says which one and is kept, made inert because
/// it quotes a name that may hold a line break or a terminal sequence.
fn bind_failed(moment: Moment, what: &str, error: pbps_db::DbError) -> Result<Vetted, Unvetted> {
    let why = server_code(&error);
    if why != INSUFFICIENT_PRIVILEGE {
        return unbound(moment, what, &why);
    }
    match moment {
        Moment::Early => Ok(Vetted::Unjudged(vec![format!(
            "{what} cannot be bound at plan time (SQLSTATE {why}: {}), so they are judged \
             at apply only",
            Escaped(&error.to_string())
        )])),
        Moment::Statement => Err(Unvetted {
            message: statement_refusal(what, &why),
            denied: Some(inert(error)),
        }),
    }
}

/// The engine's error with its sentence escaped. It stays a server frame, so
/// that a durable record still redacts it (DECISIONS 455).
fn inert(error: pbps_db::DbError) -> pbps_db::DbError {
    if let pbps_db::DbError::Context { message, source } = error {
        return inert(*source).context(message);
    }
    if let pbps_db::DbError::Driver {
        message,
        code,
        diagnostic,
    } = error
    {
        return pbps_db::DbError::Driver {
            message: Escaped(&message).to_string(),
            code,
            diagnostic,
        };
    }
    error
}

fn statement_refusal(what: &str, why: &str) -> String {
    format!(
        "{what} could not be bound just before they run (SQLSTATE {why}), so they cannot be \
         judged; nothing has been changed"
    )
}

/// Bound on the path the real statement runs on, or an unqualified name would
/// resolve differently here than where it is created (`SET LOCAL` ends with the
/// transaction or savepoint that is rolled back).
async fn bind_path(conn: &mut Conn, schema: &str, what: &str) -> Result<(), String> {
    let path =
        crate::emit::write_path(&crate::Postgres::new(), schema).map_err(|e| e.to_string())?;
    conn.execute(&format!("SET LOCAL search_path = {path}"))
        .await
        .map_err(|_| format!("{what} could not be vetted: its search_path could not be set"))?;
    Ok(())
}

/// The engine's code for a missing privilege.
const INSUFFICIENT_PRIVILEGE: &str = "42501";

fn server_code(e: &pbps_db::DbError) -> String {
    e.server_error_code()
        .unwrap_or_else(|| "unknown".to_owned())
}

fn count(n: usize) -> i32 {
    i32::try_from(n).unwrap_or(i32::MAX)
}

fn shown_column<'a>(spec: &'a Spec, bound: &'a str) -> &'a str {
    spec.columns
        .iter()
        .find(|c| c.bound == bound)
        .map_or(bound, |c| c.shown.as_str())
}

fn note(what: &str, why: &str) -> String {
    format!(
        "{what} cannot be bound at plan time (SQLSTATE {why}), so they are judged at apply only: \
         they use a type, routine, table or column this plan creates"
    )
}

#[allow(
    clippy::wildcard_enum_match_arm,
    reason = "the changes that carry no expression this module judges are every other one"
)]
fn describe(change: &Change) -> String {
    if let Some((name, _)) = domain_code(change) {
        return format!("the expressions of domain {}", name.shown());
    }
    match change {
        Change::Table(TableChange::CreateTable { name, .. }) => {
            format!("the expressions of the new table {}", name.shown())
        }
        Change::Column(ColumnChange::AddColumn { table, name, .. }) => {
            format!("the expression of {}.{}", table.shown(), name.shown())
        }
        Change::Column(ColumnChange::AlterColumnDefault { column, .. })
        | Change::Column(ColumnChange::AlterColumnExpression { column, .. }) => {
            format!(
                "the expression of {}.{}",
                column.table.shown(),
                column.name.shown()
            )
        }
        Change::Constraint(ConstraintChange::AddCheck { table, name, .. }) => {
            format!("the CHECK `{}` of {}", name.shown(), table.shown())
        }
        Change::Index(IndexChange::AddIndex { table, name, .. }) => {
            format!(
                "the expressions of index `{}` on {}",
                name.shown(),
                table.shown()
            )
        }
        Change::Constraint(ConstraintChange::SetExclusion {
            table,
            name,
            to: Some(_),
            ..
        }) => {
            format!(
                "the expressions of exclusion constraint `{}` on {}",
                name.shown(),
                table.shown()
            )
        }
        Change::Policy(PolicyChange::CreatePolicy { table, name, .. }) => {
            format!(
                "the expressions of row policy `{name}` on {}",
                table.shown()
            )
        }
        _ => "the expressions of a table".to_owned(),
    }
}

/// The statement that builds the binding table. Nothing in it is evaluated: the
/// table has no row, and a default and a check run on one; a generated
/// expression and an index are bound as checks so that the engine does not fold
/// them either ([`Spec::constraints`]).
fn create_statement(spec: &Spec) -> Result<String, String> {
    let quoted = |name: &str| crate::quote(name).map_err(|e| e.to_string());
    // Each expression closes on its own line: one ending in a `--` comment
    // would otherwise swallow the parenthesis that ends it.
    let mut parts = Vec::new();
    if let Some(table) = &spec.like {
        parts.push(format!(
            "LIKE {} EXCLUDING ALL",
            crate::emit::qualified(table).map_err(|e| e.to_string())?
        ));
    }
    for c in &spec.columns {
        let value = match &c.value {
            Some(Value::Default(e)) => format!(" DEFAULT ({e}\n)"),
            Some(Value::Generated(_)) | None => String::new(),
        };
        parts.push(format!("{} {}{value}", quoted(&c.bound)?, c.ty));
    }
    for c in spec.constraints() {
        parts.push(format!(
            "CONSTRAINT {} CHECK ({}\n)",
            quoted(&c.name)?,
            c.expression
        ));
    }
    Ok(format!(
        "CREATE TEMPORARY TABLE {} ({})",
        spec.relation()?,
        parts.join(", ")
    ))
}

/// The names of the columns `table` has today, dropped ones excluded.
async fn column_names(
    conn: &mut Conn,
    table: &TableName,
) -> Result<std::collections::BTreeSet<String>, String> {
    let qualified = crate::emit::qualified(table).map_err(|e| e.to_string())?;
    let rows = conn
        .query_with(
            "SELECT a.attname::pg_catalog.text AS name
               FROM pg_catalog.pg_attribute a
              WHERE a.attrelid OPERATOR(pg_catalog.=) $1::pg_catalog.text::pg_catalog.regclass
                AND a.attnum OPERATOR(pg_catalog.>) 0 AND NOT a.attisdropped",
            &[Param::Str(&qualified)],
        )
        .await
        .map_err(|e| {
            e.server_error_code()
                .unwrap_or_else(|| "unknown".to_owned())
        })?;
    Ok(rows
        .iter()
        .filter_map(|r| r.try_get::<&str>("name").ok().flatten().map(str::to_owned))
        .collect())
}

/// Gives every bound column a name the copied columns do not have. The copy
/// (`LIKE`) brings the table's own columns, so a fixed helper name, or the
/// name of a column the plan drops and adds back, would make the temporary
/// table fail to build and refuse a valid plan. The name is derived from the
/// column set itself (`pbps_bound`, then `pbps_bound_1`, ...), so it cannot
/// collide: no declared column can have a name this search skipped. The other
/// helpers cannot collide by construction: the temporary table lives in the
/// session's own `pg_temp`, `LIKE ... EXCLUDING ALL` copies no constraint or
/// default, and no alias is used.
fn name_bound_columns(spec: &mut Spec, mut taken: std::collections::BTreeSet<String>) {
    for column in &mut spec.columns {
        if column.bound == BIND || taken.contains(&column.bound) {
            let mut n = 0_usize;
            let mut name = BIND.to_owned();
            while taken.contains(&name) {
                n += 1;
                name = format!("{BIND}_{n}");
            }
            column.bound = name;
        }
        taken.insert(column.bound.clone());
    }
}

/// The type the table has for `column` today, for an expression that changes
/// an existing column's default or generation.
async fn column_type(conn: &mut Conn, column: &pbps_model::ColumnRef) -> Result<String, String> {
    let qualified = crate::emit::qualified(&column.table).map_err(|e| e.to_string())?;
    let rows = conn
        .query_with(
            "SELECT pg_catalog.format_type(a.atttypid, a.atttypmod) AS ty
               FROM pg_catalog.pg_attribute a
              WHERE a.attrelid OPERATOR(pg_catalog.=) $1::pg_catalog.text::pg_catalog.regclass
                AND a.attname OPERATOR(pg_catalog.=) $2::pg_catalog.text::pg_catalog.name
                AND NOT a.attisdropped",
            &[Param::Str(&qualified), Param::Str(column.name.raw())],
        )
        .await
        .map_err(|e| {
            e.server_error_code()
                .unwrap_or_else(|| "unknown".to_owned())
        })?;
    rows.first()
        .and_then(|r| r.try_get::<&str>("ty").ok().flatten())
        .map(str::to_owned)
        .ok_or_else(|| "42703".to_owned())
}

/// What `change` binds, or why it cannot be built here (a SQLSTATE).
#[allow(
    clippy::wildcard_enum_match_arm,
    reason = "the changes that carry no expression this module judges are every other one"
)]
async fn spec(conn: &mut Conn, change: &Change) -> Result<Option<Spec>, String> {
    let value = |source: &ValueSource| match source {
        ValueSource::Default(e) => Some(Value::Default(e.clone())),
        ValueSource::Generated(g) => Some(Value::Generated(g.expression.clone())),
        ValueSource::None | ValueSource::Identity(_) | ValueSource::Sequence(_) => None,
    };
    let sql_type =
        |ty: &pbps_model::ColumnType| crate::emit::sql_type(ty).map_err(|_| "0A000".to_owned());
    Ok(Some(match change {
        Change::Table(TableChange::CreateTable { name, table, .. }) => Spec {
            what: describe(change),
            bound: bound_table(change).unwrap_or_default().to_owned(),
            table: name.shown().to_string(),
            schema: name.schema.clone(),
            on_table: false,
            like: None,
            columns: table
                .columns
                .iter()
                .map(|(n, c)| {
                    Ok(Column {
                        bound: n.raw().to_owned(),
                        shown: n.raw().to_owned(),
                        ty: sql_type(&c.ty)?,
                        value: value(&c.value_source),
                    })
                })
                .collect::<Result<_, String>>()?,
            checks: table
                .checks
                .iter()
                .map(|(n, c)| (n.raw().to_owned(), c.expression.clone()))
                .collect(),
            keyed: None,
            policy: None,
        },
        Change::Column(ColumnChange::AddColumn {
            table,
            name,
            column,
            ..
        }) => Spec {
            what: describe(change),
            bound: bound_table(change).unwrap_or_default().to_owned(),
            table: table.shown().to_string(),
            schema: table.schema.clone(),
            on_table: matches!(column.value_source, ValueSource::Generated(_)),
            like: Some(table.clone()),
            columns: vec![Column {
                bound: name.raw().to_owned(),
                shown: name.raw().to_owned(),
                ty: sql_type(&column.ty)?,
                value: value(&column.value_source),
            }],
            checks: Vec::new(),
            keyed: None,
            policy: None,
        },
        Change::Constraint(ConstraintChange::AddCheck {
            table,
            name,
            constraint,
        }) => Spec {
            what: describe(change),
            bound: bound_table(change).unwrap_or_default().to_owned(),
            table: table.shown().to_string(),
            schema: table.schema.clone(),
            on_table: true,
            like: Some(table.clone()),
            columns: Vec::new(),
            checks: vec![(name.raw().to_owned(), constraint.expression.clone())],
            keyed: None,
            policy: None,
        },
        Change::Index(IndexChange::AddIndex {
            table, name, index, ..
        }) => on_table(change, table, Some(Keyed::of_index(name, index)), None),
        Change::Constraint(ConstraintChange::SetExclusion {
            table,
            name,
            to: Some(x),
            ..
        }) => on_table(change, table, Some(Keyed::of_exclusion(name, x)), None),
        Change::Policy(PolicyChange::CreatePolicy {
            table,
            name,
            policy,
            ..
        }) => on_table(
            change,
            table,
            None,
            Some((name.clone(), Box::new(policy.clone()))),
        ),
        Change::Column(ColumnChange::AlterColumnDefault { column, to, .. }) => {
            let Some(expression) = to else {
                return Ok(None);
            };
            existing(conn, change, column, Value::Default(expression.clone())).await?
        }
        Change::Column(ColumnChange::AlterColumnExpression { column, to, .. }) => {
            existing(conn, change, column, Value::Generated(to.clone())).await?
        }
        _ => return Ok(None),
    }))
}

/// An existing column given a new expression, bound as an extra column of the
/// column's type so that the copy of the table keeps the one it replaces.
async fn existing(
    conn: &mut Conn,
    change: &Change,
    column: &pbps_model::ColumnRef,
    value: Value,
) -> Result<Spec, String> {
    let on_table = matches!(value, Value::Generated(_));
    Ok(Spec {
        what: describe(change),
        bound: bound_table(change).unwrap_or_default().to_owned(),
        table: column.table.shown().to_string(),
        schema: column.table.schema.clone(),
        on_table,
        like: Some(column.table.clone()),
        columns: vec![Column {
            bound: BIND.to_owned(),
            shown: column.name.raw().to_owned(),
            ty: column_type(conn, column).await?,
            value: Some(value),
        }],
        checks: Vec::new(),
        keyed: None,
        policy: None,
    })
}

/// An index or a policy of a table that stands: bound on a copy of its columns.
fn on_table(
    change: &Change,
    table: &TableName,
    keyed: Option<Keyed>,
    policy: Option<(String, Box<pbps_model::RowPolicy>)>,
) -> Spec {
    Spec {
        what: describe(change),
        bound: bound_table(change).unwrap_or_default().to_owned(),
        table: table.shown().to_string(),
        schema: table.schema.clone(),
        on_table: true,
        like: Some(table.clone()),
        columns: Vec::new(),
        checks: Vec::new(),
        keyed,
        policy,
    }
}

#[cfg(test)]
mod view_tests;

#[cfg(test)]
mod exclusion_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn refused_with(code: &str) -> pbps_db::DbError {
        pbps_db::DbError::Driver {
            message: "permission denied for schema ext".to_owned(),
            code: Some(code.to_owned()),
            diagnostic: None,
        }
    }

    #[test]
    fn a_denied_binding_keeps_the_engines_sentence_as_a_frame_of_its_own() {
        let refused = bind_failed(Moment::Statement, "the CHECK `c`", refused_with("42501"))
            .expect_err("refused at the statement");
        assert!(refused.to_string().contains("SQLSTATE 42501"), "{refused}");
        // Not in this tool's words, so a durable record can redact it.
        assert!(!refused.to_string().contains("schema ext"), "{refused}");
        let source = std::error::Error::source(&refused).expect("the engine's error");
        assert_eq!(source.to_string(), "permission denied for schema ext");

        // Before the statement it is a note, which says it too.
        let Ok(Vetted::Unjudged(notes)) =
            bind_failed(Moment::Early, "the CHECK `c`", refused_with("42501"))
        else {
            panic!("left to the statement");
        };
        assert!(
            notes[0].contains("permission denied for schema ext"),
            "{notes:?}"
        );
        assert!(!notes[0].contains("this plan creates"), "{notes:?}");
    }

    /// The engine quotes names in its sentence, and a name may hold anything.
    #[test]
    fn a_denied_bindings_server_text_is_shown_inert() {
        let shown = |text: &str| {
            let denied = || pbps_db::DbError::Driver {
                message: text.to_owned(),
                code: Some("42501".to_owned()),
                diagnostic: None,
            };
            let Ok(Vetted::Unjudged(notes)) = bind_failed(Moment::Early, "the CHECK `c`", denied())
            else {
                panic!("left to the statement");
            };
            let refused = bind_failed(Moment::Statement, "the CHECK `c`", denied())
                .expect_err("refused at the statement");
            let source = std::error::Error::source(&refused).expect("the engine's error");
            (notes[0].clone(), source.to_string())
        };
        let (note, source) = shown("permission denied for schema e\nerror: forged\u{1b}[2K");
        let inert = r"permission denied for schema e\nerror: forged\u{1b}[2K";
        assert!(note.contains(inert), "{note:?}");
        assert!(!note.contains(['\n', '\u{1b}']), "{note:?}");
        assert_eq!(source, inert);
        // Negative: a plain name is shown as the engine wrote it.
        let plain = "permission denied for schema ext";
        let (note, source) = shown(plain);
        assert!(note.contains(plain), "{note}");
        assert_eq!(source, plain);
    }

    #[test]
    fn any_other_binding_failure_carries_its_code_alone() {
        let refused = bind_failed(Moment::Statement, "the CHECK `c`", refused_with("42703"))
            .expect_err("refused");
        assert!(refused.to_string().contains("SQLSTATE 42703"), "{refused}");
        assert!(std::error::Error::source(&refused).is_none());
        let Ok(Vetted::Unjudged(notes)) =
            bind_failed(Moment::Early, "the CHECK `c`", refused_with("42703"))
        else {
            panic!("left to the statement");
        };
        assert!(!notes[0].contains("schema ext"), "{notes:?}");
    }

    #[test]
    fn an_unjudged_rebuilt_domain_keeps_the_probes_from_running() {
        let step = |definition| {
            Change::TypeValue(TypeValueChange::EnumRebuild {
                uid: "y_000001".parse().unwrap(),
                name: "app.d".parse().unwrap(),
                tmp: "app.tmp".parse().unwrap(),
                step: pbps_model::EnumRebuildStep::Create {
                    definition: Box::new(definition),
                    removed: Vec::new(),
                    ordinal: 0,
                    over: None,
                    why: None,
                },
            })
        };
        let domain = ManagedType::Domain {
            base: "integer".parse().unwrap(),
            collation: None,
            default: None,
            not_null: false,
            checks: [("c".into(), "app.valid(VALUE)".to_owned())].into(),
        };
        // A retype's copy makes the replacement and runs that check.
        assert!(probed(&step(domain.clone())));
        // Nothing evaluates a domain the plan creates.
        assert!(!probed(&Change::Type(pbps_model::TypeChange::CreateType {
            uid: "y_000001".parse().unwrap(),
            name: "app.d".parse().unwrap(),
            definition: Box::new(domain),
        })));
    }
}
