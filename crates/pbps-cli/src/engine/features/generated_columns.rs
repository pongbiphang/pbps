//! Generated columns in a connected run: the checks of what a plan needs of the
//! server and of the columns already there, with the partitioned exclusion
//! checks (DEC-2798.21), and the order a plan needs around a generated column's
//! inputs (DEC-2798.40).
//!
//! Planning and apply ask for the check. PostgreSQL's catalog-order position
//! and the provided default ask for the release order, ahead of their other
//! passes.
//!
//! [`Postgres`] reads the server and the catalog for both. [`Mssql`] says why it
//! has nothing to check, and [`Sqlite`] says so too after refusing the inputs it
//! does not support. Neither moves anything in the release order, and their
//! positions do not ask for it. [`Absent`] refuses a plan that either step would
//! have to read the catalog for.

#[cfg(test)]
mod release_tests;

use std::collections::BTreeMap;

use pbps_cli::resolver::server::PlanningDialect;
use pbps_db::Conn;
use pbps_diff::order::PlanningPlan;
use pbps_model::{Change, ChangeSet, IdsFile, TableName};

use super::Features;
use crate::engine::apply_session::sqlite::{has_change, refuse_if};
use crate::engine::{
    ConnectedCheck, changed_column, plan_session, release_of, reused, stored_column, unreleased,
};

/// Whether engine `E` has this check and its release order. An engine that only
/// says why it has nothing to check or move, or refuses the input, does not.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) const fn is_present<E: Features>() -> bool {
    <E::GeneratedColumns as Feature<E>>::PRESENT
}

/// Connected checks for generated columns and partitioned exclusions, and the
/// release order of generated inputs.
#[allow(async_fn_in_trait)]
pub(crate) trait Feature<E: crate::emission::Engine + PlanningDialect> {
    const PRESENT: bool;

    /// What a plan over generated columns needs of this server and of the
    /// columns already there, asked before anything is written (DEC-1168.1,
    /// DEC-2448.6).
    ///
    /// `SET EXPRESSION` is PostgreSQL 17's; on 16 a plan that changes an
    /// expression is refused by name, never turned into a drop and re-add that
    /// would take the column's dependents and its place with it. And a column a
    /// live generated column is computed from cannot be retyped, nor dropped
    /// without `CASCADE` (measured on 16, 17 and 18), so a plan that retypes or
    /// drops one is refused here rather than by the engine halfway through. Two
    /// things release it: the same plan dropping the generated column, or an
    /// earlier change in the plan to the generated column's expression whose text
    /// does not name the input (DEC-1316.1).
    async fn generation_support(
        dialect: &E,
        conn: &mut Conn,
        changes: &ChangeSet,
        ids: &IdsFile,
    ) -> anyhow::Result<ConnectedCheck>;

    /// Orders the retype or drop of a column a generated column reads after the
    /// change that releases it (DEC-1316.1), and refuses a plan no such order
    /// can carry out. Returns how many changes moved.
    async fn release_generated_inputs<S: Clone>(
        dialect: &E,
        conn: &mut Conn,
        changes: &mut PlanningPlan<S>,
        before: pbps_diff::Side<'_>,
        after: pbps_diff::Side<'_>,
        declared: &pbps_model::ModuleDeps,
    ) -> anyhow::Result<usize>;
}

/// Dispatches [`Feature::release_generated_inputs`] from a concrete `dialect` value.
pub(crate) async fn release_generated_inputs<E: Features, S: Clone>(
    dialect: &E,
    conn: &mut Conn,
    changes: &mut PlanningPlan<S>,
    before: pbps_diff::Side<'_>,
    after: pbps_diff::Side<'_>,
    declared: &pbps_model::ModuleDeps,
) -> anyhow::Result<usize> {
    E::GeneratedColumns::release_generated_inputs(dialect, conn, changes, before, after, declared)
        .await
}

/// Dispatches [`Feature::generation_support`] from a concrete `dialect` value.
pub(crate) async fn generation_support<E: Features>(
    dialect: &E,
    conn: &mut Conn,
    changes: &ChangeSet,
    ids: &IdsFile,
) -> anyhow::Result<ConnectedCheck> {
    E::GeneratedColumns::generation_support(dialect, conn, changes, ids).await
}

/// Zero-size marker for engines without the connected generated-column check or
/// release order.
#[allow(dead_code, reason = "available for engines that use the shared answer")]
pub(crate) struct Absent;

impl Absent {
    #[cfg_attr(
        not(test),
        allow(dead_code, reason = "no shipped engine names `Absent` here")
    )]
    pub(in crate::engine) fn check(
        engine: &'static str,
        changes: &ChangeSet,
    ) -> anyhow::Result<ConnectedCheck> {
        anyhow::ensure!(
            !changes.changes.iter().any(|p| matches!(
                &p.change,
                pbps_model::Change::Column(pbps_model::ColumnChange::AlterColumnExpression { .. })
            ) || crate::row_security::column_edit(&p.change)
                .is_some()),
            "{engine} has no step that checks the generated-column changes a plan makes"
        );
        Ok(plan_session::defaults::not_applicable(
            engine,
            "generation_support",
            "the plan changes no column a generated column could read",
        ))
    }
}

impl<E: crate::emission::Engine + PlanningDialect> Feature<E> for Absent {
    const PRESENT: bool = false;

    async fn generation_support(
        _dialect: &E,
        _conn: &mut Conn,
        changes: &ChangeSet,
        _ids: &IdsFile,
    ) -> anyhow::Result<ConnectedCheck> {
        Self::check(E::NAME, changes)
    }

    /// Refuses any column retype or drop (`row_security::column_edit`), because
    /// the generated columns that read a column are in the catalog and not
    /// always in the declarations; otherwise moves nothing.
    async fn release_generated_inputs<S: Clone>(
        _dialect: &E,
        _conn: &mut Conn,
        changes: &mut PlanningPlan<S>,
        _before: pbps_diff::Side<'_>,
        _after: pbps_diff::Side<'_>,
        _declared: &pbps_model::ModuleDeps,
    ) -> anyhow::Result<usize> {
        anyhow::ensure!(
            !changes
                .changes
                .iter()
                .any(|p| crate::row_security::column_edit(&p.change).is_some()),
            "{} has no step that orders the retype or drop of a column a generated column reads",
            E::NAME
        );
        Ok(0)
    }
}

/// PostgreSQL's connected generated-column and partitioned exclusion checks, and
/// its release order of generated inputs.
pub(crate) struct Postgres;

impl Feature<pbps_pg::Postgres> for Postgres {
    const PRESENT: bool = true;

    async fn generation_support(
        _dialect: &pbps_pg::Postgres,
        conn: &mut Conn,
        changes: &ChangeSet,
        ids: &IdsFile,
    ) -> anyhow::Result<ConnectedCheck> {
        let mut problems = Vec::new();
        let expressions: Vec<&pbps_model::ColumnRef> = changes
            .changes
            .iter()
            .filter_map(|p| {
                if let pbps_model::Change::Column(
                    pbps_model::ColumnChange::AlterColumnExpression { column, .. },
                ) = &p.change
                {
                    Some(column)
                } else {
                    None
                }
            })
            .collect();
        let version = pbps_pg::roles::server_version_num(conn).await?;
        if !expressions.is_empty() && version < pbps_pg::generated::SET_EXPRESSION_ARRIVED_IN {
            for column in &expressions {
                problems.push(format!(
                    "{column}: changing a generated column's expression needs PostgreSQL 17 or \
                     later (`SET EXPRESSION`), and this server is {version}",
                    column = column.shown()
                ));
            }
        }
        // An exclusion added to a partitioned table needs PostgreSQL 18 (DEC-2448.6).
        let adding: std::collections::BTreeSet<pbps_model::TableName> = changes
            .changes
            .iter()
            .filter_map(|p| {
                if let pbps_model::Change::Constraint(
                    pbps_model::ConstraintChange::SetExclusion {
                        table, to: Some(_), ..
                    },
                ) = &p.change
                {
                    Some(table.clone())
                } else {
                    None
                }
            })
            .collect();
        if !adding.is_empty() && version < pbps_pg::partitioned_exclusion::ARRIVED_IN {
            // The catalog holds a renamed table under its old name, and a replaced one
            // as the table the plan drops, so the names are resolved first.
            let renames: Vec<(pbps_model::TableName, pbps_model::TableName)> = changes
                .changes
                .iter()
                .filter_map(|p| {
                    if let pbps_model::Change::Table(pbps_model::TableChange::RenameTable {
                        from,
                        to,
                        ..
                    }) = &p.change
                    {
                        Some((from.clone(), to.clone()))
                    } else {
                        None
                    }
                })
                .collect();
            let created: BTreeMap<pbps_model::TableName, bool> = changes
                .changes
                .iter()
                .filter_map(|p| {
                    if let pbps_model::Change::Table(pbps_model::TableChange::CreateTable {
                        name,
                        table,
                        ..
                    }) = &p.change
                    {
                        Some((name.clone(), table.partition_by.is_some()))
                    } else {
                        None
                    }
                })
                .collect();
            let asked = pbps_pg::partitioned_exclusion::asked(&adding, &renames, &created);
            let standing =
                pbps_pg::partitioned_exclusion::standing_partitioned(conn, &asked).await?;
            let partitioned =
                pbps_pg::partitioned_exclusion::partitioned(&standing, &renames, &created);
            problems.extend(pbps_pg::partitioned_exclusion::unsupported(
                version,
                &adding,
                &partitioned,
            ));
        }
        // A rebuild builds a parent's exclusion as a part of its own kind, and the parent is
        // partitioned by construction, so the version rule applies to it without a catalog read.
        let rebuilt = pbps_pg::partitioned_exclusion::rebuilt_parents(&changes.changes, |uid| {
            ids.tables.get(uid).cloned()
        });
        problems.extend(pbps_pg::partitioned_exclusion::unsupported(
            version, &rebuilt, &rebuilt,
        ));
        let names = pbps_model::plan_names::PlanNames::of(&changes.changes, ids)?;
        let mut dependences = BTreeMap::new();
        for p in &changes.changes {
            if let Some((table, ..)) = changed_column(&names, &p.change)
                && let std::collections::btree_map::Entry::Vacant(e) = dependences.entry(table)
            {
                let found = pbps_pg::generated::dependences(conn, e.key()).await?;
                e.insert(found);
            }
        }
        problems.extend(unreleased(changes, &names, &dependences));
        if !problems.is_empty() {
            anyhow::bail!("generation_support (PostgreSQL): {}", problems.join("\n"));
        }
        Ok(ConnectedCheck {
            name: "generation_support",
            engine: "PostgreSQL",
            status: "passed",
            message: format!(
                "PostgreSQL server_version_num {version}: every generated-column change this plan \
                 makes has an in-place form here, no column it retypes or drops is one a live \
                 generated column still reads at that point, and every exclusion it adds to a \
                 partitioned table is one this server has"
            ),
        })
    }

    /// [`order_after_releases`], with the live edges of every table the plan
    /// retypes or drops a column of. PostgreSQL only.
    async fn release_generated_inputs<S: Clone>(
        dialect: &pbps_pg::Postgres,
        conn: &mut Conn,
        changes: &mut PlanningPlan<S>,
        before: pbps_diff::Side<'_>,
        after: pbps_diff::Side<'_>,
        declared: &pbps_model::ModuleDeps,
    ) -> anyhow::Result<usize> {
        let names = pbps_model::plan_names::PlanNames::of(&changes.changes, after.ids)?;
        let mut dependences = BTreeMap::new();
        for p in &changes.changes {
            if let Some((table, ..)) = changed_column(&names, &p.change)
                && let std::collections::btree_map::Entry::Vacant(e) = dependences.entry(table)
            {
                let found = pbps_pg::generated::dependences(conn, e.key()).await?;
                e.insert(found);
            }
        }
        order_after_releases(changes, before, after, &dependences, dialect, declared)
            .map_err(|why| anyhow::anyhow!("generation_support (PostgreSQL): {why}"))
    }
}

/// Orders the retype or drop of a column a live generated column reads after
/// the plan's change to that column's expression that stops reading it
/// (DEC-1316.1). The differ puts a drop in class 5 and a retype at rank -1 of
/// class 9, both ahead of the expression change, where the engine still sees
/// the generated column reading the input and refuses.
///
/// The order comes from edges that do not depend on the order (DEC-1391.1):
/// - each live reader's release (`dependences`, by catalog name) runs before
///   the retype or drop of its input;
/// - a retype runs before the default written for its new type, matched by
///   uid, and before any other generated column's expression change whose new
///   text may read the column (`may_read`): once it reads it, the engine
///   refuses the retype.
///
/// A change runs where the differ put it unless an edge holds it back; then
/// it runs right after the last change it waits for. Nothing moves earlier.
/// Required inserts and their effect consumers follow a released drop
/// (#2174); they no longer cause the old #1397 kept-order refusal.
/// Returns how many changes moved, or a refusal:
/// - a change the moved one passes needs what it holds back: a column's name
///   taken before its drop runs, or a row, key or module that may need its
///   new type before its retype runs;
/// - a drop of a column another generated column's new text may read, which
///   no order performs (#1391);
/// - changes that wait on one another, as two generated columns trading
///   retyped inputs do.
// The complement is every change that carries no generation expression.
#[allow(clippy::wildcard_enum_match_arm)]
fn order_after_releases<S: Clone>(
    changes: &mut PlanningPlan<S>,
    before: pbps_diff::Side<'_>,
    after: pbps_diff::Side<'_>,
    dependences: &BTreeMap<TableName, Vec<pbps_pg::generated::Dependence>>,
    dialect: &dyn pbps_dialect::Dialect,
    declared: &pbps_model::ModuleDeps,
) -> Result<usize, String> {
    use pbps_model::Change;
    use pbps_model::ColumnChange;
    use pbps_model::ModuleChange;
    use pbps_pg::generated::may_read;
    let names = pbps_model::plan_names::PlanNames::of(&changes.changes, after.ids)
        .map_err(|e| e.to_string())?;
    // Inputs a row cannot be inserted without while they stand, by their
    // live table and name (#1397), each with the position from which on it
    // is: `None` from the start, or `Some(j)` past the plan's first change
    // at `j` that drops or rewrites a trigger on its table, for an input
    // only a trigger fills. The catalog read the trigger as it stands before
    // the plan; once such a change has run, the one that would fill it may
    // be gone when the row is written. A trigger rewritten after the row
    // still fills it (#2178).
    let trigger_change_at = |table: &TableName| {
        changes.changes.iter().position(|p| {
            matches!(&p.change,
                Change::Module(ModuleChange::DropModule { id: pbps_model::ModuleId::Trigger { on, .. }, .. })
                | Change::Module(ModuleChange::AlterModule { id: pbps_model::ModuleId::Trigger { on, .. }, .. })
                    if on.schema == table.schema && on.name == table.name)
        })
    };
    let required: BTreeMap<(TableName, pbps_model::ColumnName), Option<usize>> = dependences
        .iter()
        .flat_map(|(table, ds)| {
            let from = trigger_change_at(table);
            ds.iter().filter_map(move |d| {
                let at = if d.base_required {
                    None
                } else if d.filled_by_trigger {
                    Some(from?)
                } else {
                    return None;
                };
                Some(((table.clone(), d.base.clone()), at))
            })
        })
        .collect();
    use pbps_diff::order::{Refusal, Schedule, Source};
    use pbps_model::resolver::OrderReason;
    let n = changes.changes.len();
    // What each change waits for, by position, and where that edge comes
    // from: the catalog's live readers, the new text's names, or the
    // changes' own payloads.
    let mut waits: Vec<std::collections::BTreeMap<usize, Source>> =
        vec![std::collections::BTreeMap::new(); n];
    for (i, p) in changes.changes.iter().enumerate() {
        let Some((table, live, column, _)) = changed_column(&names, &p.change) else {
            continue;
        };
        let readers: Vec<&pbps_model::ColumnName> = dependences
            .get(&table)
            .into_iter()
            .flatten()
            .filter(|d| d.base == live)
            .map(|d| &d.generated)
            .collect();
        for generated in &readers {
            if let Some(r) = release_of(changes, &names, &table, generated, &live, column) {
                waits[i].insert(r, Source::Catalog);
            }
        }
        // A generated column the catalog does not see reading the column,
        // whose new text may. A live reader whose new text still names it is
        // not released, which `unreleased` refuses. The text speaks the
        // plan's names, so where the plan renames the column and gives its
        // catalog name to another, that name reads the other one.
        let live_is_another = live != column.name
            && reused(
                changes,
                &pbps_model::ColumnRef::new(column.table.clone(), live.clone()),
            );
        for (j, q) in changes.changes.iter().enumerate() {
            // A changed expression, or a generated column the plan adds,
            // which reads its input from the moment it exists (#1425). The
            // differ adds a generated column after every column alteration
            // (DEC-1168.1), so only a drop has to look at it: a retype runs
            // before it already.
            let (c, to, added) = match &q.change {
                Change::Column(ColumnChange::AlterColumnExpression { column: c, to, .. }) => {
                    (c.clone(), to, false)
                }
                Change::Column(ColumnChange::AddColumn {
                    table: t,
                    name,
                    column: added,
                    ..
                }) => match &added.value_source {
                    pbps_model::ValueSource::Generated(generated)
                        if matches!(p.change, Change::Column(ColumnChange::DropColumn { .. })) =>
                    {
                        (
                            pbps_model::ColumnRef::new(t.clone(), name.clone()),
                            &generated.expression,
                            true,
                        )
                    }
                    pbps_model::ValueSource::None
                    | pbps_model::ValueSource::Default(_)
                    | pbps_model::ValueSource::Identity(_)
                    | pbps_model::ValueSource::Sequence(_)
                    | pbps_model::ValueSource::Generated(_) => continue,
                },
                _ => continue,
            };
            let (at, generated) = stored_column(&names, &c);
            if at != table
                || (!added && readers.contains(&&generated))
                || !((!live_is_another && may_read(to, live.raw()))
                    || may_read(to, column.name.raw()))
            {
                continue;
            }
            if matches!(
                p.change,
                Change::Column(ColumnChange::AlterColumnType { .. })
            ) {
                waits[j].entry(i).or_insert(Source::Lexical);
            } else if !reused(changes, column) {
                let what = if added {
                    "the expression of the new"
                } else {
                    "the new expression of"
                };
                return Err(format!(
                    "{column} is dropped in this plan, and {what} {c} may read it: once {c} \
                     reads it, the drop is refused, and before that the expression names a \
                     column that is gone. Change that expression in a plan of its own first, or \
                     write it without {column}.",
                    column = column.shown(),
                    c = c.shown()
                ));
            }
        }
        if let Change::Column(ColumnChange::AlterColumnType { uid, .. }) = &p.change {
            for (j, q) in changes.changes.iter().enumerate() {
                if matches!(&q.change,
                    Change::Column(ColumnChange::AlterColumnDefault { uid: u, to: Some(_), .. }) if u == uid)
                {
                    waits[j].entry(i).or_insert(Source::Effect);
                }
            }
        }
    }
    // Settled over those edges: a change runs where the differ put it unless
    // an edge holds it back, then right after the last change it waits for
    // (DEC-1391.1, DEC-1956.2). What a held change must not pass is kept, not
    // moved along with it (DEC-1956.3). Required inserts are the exception:
    // order carries their effect consumers in this same settlement (#2174).
    let mut schedule = Schedule::new(n);
    for (i, ws) in waits.iter().enumerate() {
        for (&w, &source) in ws {
            schedule.edge(w, i, source, OrderReason::Structural);
        }
    }
    let mut carried = std::collections::BTreeSet::new();
    for (h, ws) in waits.iter().enumerate() {
        if ws.is_empty() {
            continue;
        }
        // The furthest change it waits for, through what that waits for:
        // settled, it lands right after it, and passes exactly the changes
        // the differ put between (#1956 review). Bounding the kept orders by
        // it states only the crossings that happen, not one per later change.
        let mut reach = h;
        let mut seen = std::collections::BTreeSet::from([h]);
        let mut stack: Vec<usize> = ws.keys().copied().collect();
        while let Some(w) = stack.pop() {
            if seen.insert(w) {
                reach = reach.max(w);
                stack.extend(waits[w].keys().copied());
            }
        }
        keep_ahead(
            &mut schedule,
            changes,
            &names,
            &required,
            &mut carried,
            h,
            reach,
        );
    }
    let schedule = pbps_diff::order::release_inputs::carry_inserts(
        changes, schedule, &carried, before, after, dialect, declared,
    )?;
    let settled = match schedule.settle(changes.clone()) {
        Ok(settled) => settled,
        Err(refusal) => {
            return Err(match refusal {
                Refusal::Kept(keep) => keep.refusal,
                Refusal::Cycle { waiting, .. } => {
                    let first = waiting[0];
                    let column = changed_column(&names, &changes.changes[first].change)
                        .map_or_else(
                            || {
                                pbps_model::escape::Escaped(
                                    &changes.changes[first].change.subject(),
                                )
                                .to_string()
                            },
                            |c| c.2.shown().to_string(),
                        );
                    let waiting: Vec<String> = waiting
                        .iter()
                        .map(|&h| {
                            let change = &changes.changes[h].change;
                            format!(
                                "`{}` {}",
                                pbps_model::escape::Escaped(&change.subject()),
                                crate::report::describe(change)
                            )
                        })
                        .collect();
                    format!(
                        "{column} cannot be retyped in this plan: these changes wait on one \
                         another, as two generated columns trading retyped inputs do: {}. \
                         Change those generated columns to expressions that read neither \
                         input in a plan of its own first, then this one.",
                        waiting.join(", ")
                    )
                }
                Refusal::Outside { .. } | Refusal::Mismatch { .. } | Refusal::Unmet(_) => {
                    refusal.to_string()
                }
            });
        }
    };
    *changes = settled.changes;
    Ok(pbps_diff::order::schedule::moved(&settled.sequence))
}

/// Keep the existing name-taker and retype refusal boundaries (DEC-1956.3).
/// `reach` bounds crossings of the release's waits, preserving their original
/// refusal priority. Required inserts instead receive drop-to-insert edges
/// and seed the effect closure that carries their consumers (DEC-2174.1).
fn keep_ahead(
    schedule: &mut pbps_diff::order::Schedule,
    changes: &ChangeSet,
    names: &pbps_model::plan_names::PlanNames<'_>,
    required: &BTreeMap<(TableName, pbps_model::ColumnName), Option<usize>>,
    carried: &mut std::collections::BTreeSet<usize>,
    held: usize,
    reach: usize,
) {
    let change = &changes.changes[held].change;
    let Some((table, live, column, _)) = changed_column(names, change) else {
        return;
    };
    let later = || {
        changes
            .changes
            .iter()
            .enumerate()
            .take(reach)
            .skip(held + 1)
            .map(|(i, p)| (i, &p.change))
    };
    // #2086 states why an omitted required input must be gone. Move every
    // affected insert with its effect consumers, rather than refusing the
    // crossing or moving the row away from its child rows and keys (#2174).
    if matches!(
        change,
        pbps_model::Change::Column(pbps_model::ColumnChange::DropColumn { .. })
    ) && let Some(&from) = required.get(&(table, live))
    {
        for (i, _) in later().filter(|(i, c)| {
            matches!(c, pbps_model::Change::Row(pbps_model::RowChange::InsertRow { table, .. }) if *table == column.table)
                && from.is_none_or(|j| j < *i)
        }) {
            schedule.edge(
                held,
                i,
                pbps_diff::order::Source::Catalog,
                pbps_model::resolver::OrderReason::Structural,
            );
            carried.insert(i);
        }
    }
    // A drop holds its name until it runs: a change taking the name needs it
    // free, and the release needs the column still there.
    if let Some((i, taker)) = later().find(|(_, c)| {
        matches!(c, pbps_model::Change::Column(pbps_model::ColumnChange::AddColumn { table, name, .. })
            if *table == column.table && *name == column.name)
            || matches!(c, pbps_model::Change::Column(pbps_model::ColumnChange::RenameColumn { table, to, .. })
            if *table == column.table && *to == column.name)
    }) {
        schedule.keep(
            held,
            i,
            format!(
                "{column} is released from its generated column by an expression change in \
                 this plan, and `{}` takes its name before that change runs. Apply the \
                 expression change in a plan of its own first, then this one.",
                pbps_model::escape::Escaped(&taker.subject()),
                column = column.shown()
            ),
        );
    }
    // A retype never moves past what the differ puts after the column
    // alterations. A release that follows a function the plan creates
    // sits after the rows, the constraints and the modules
    // (`after_the_rebuilds`), and any of those may need the column's new
    // type: a row writing a value only it accepts, a function whose body
    // is checked against it. The retype cannot both follow the release and
    // precede them, so the plan is refused by name (DEC-1316.1).
    if matches!(
        change,
        pbps_model::Change::Column(pbps_model::ColumnChange::AlterColumnType { .. })
    ) && let Some((i, past)) = later().find(|(_, c)| after_the_alterations(c))
    {
        schedule.keep(
            held,
            i,
            format!(
                "{column} is retyped after the expression change that releases it, which \
                 follows `{}`: that change may need the new type. Apply the expression \
                 change in a plan of its own first, then this one.",
                pbps_model::escape::Escaped(&past.subject()),
                column = column.shown()
            ),
        );
    }
}

/// A change the differ puts after the column alterations: rows, keys and
/// constraints, modules, roles and grants, and the data mode. Any of them may
/// need a column's new type, so a released retype must not move past one. The
/// changes ahead of the alterations, a column drop moved after its own release
/// among them, need nothing of another column's type.
fn after_the_alterations(change: &pbps_model::Change) -> bool {
    matches!(
        change,
        pbps_model::Change::Row(_)
            | pbps_model::Change::Constraint(pbps_model::ConstraintChange::SetPrimaryKey {
                to: Some(_),
                ..
            })
            | pbps_model::Change::Constraint(pbps_model::ConstraintChange::AddUnique { .. })
            | pbps_model::Change::Constraint(pbps_model::ConstraintChange::AddForeignKey { .. })
            | pbps_model::Change::Constraint(pbps_model::ConstraintChange::AddCheck { .. })
            | pbps_model::Change::Index(pbps_model::IndexChange::AddIndex { .. })
            | pbps_model::Change::Module(pbps_model::ModuleChange::CreateModule { .. })
            | pbps_model::Change::Module(pbps_model::ModuleChange::AlterModule { .. })
            | pbps_model::Change::TypeValue(pbps_model::TypeValueChange::AddEnumValue { .. })
            | pbps_model::Change::TypeValue(pbps_model::TypeValueChange::RenameEnumValue { .. })
            | pbps_model::Change::TypeValue(pbps_model::TypeValueChange::EnumRebuild { .. })
            | pbps_model::Change::Type(_)
            | pbps_model::Change::Role(pbps_model::RoleChange::CreateRole { .. })
            | pbps_model::Change::Permission(pbps_model::GrantChange::Grant { .. })
            | pbps_model::Change::Permission(pbps_model::GrantChange::PublicExecution { .. })
    )
}

/// This model holds generated columns for PostgreSQL only.
pub(crate) struct Mssql;

impl Feature<pbps_mssql::Mssql> for Mssql {
    const PRESENT: bool = false;

    async fn generation_support(
        _dialect: &pbps_mssql::Mssql,
        _conn: &mut Conn,
        _changes: &ChangeSet,
        _ids: &IdsFile,
    ) -> anyhow::Result<ConnectedCheck> {
        Ok(ConnectedCheck {
            name: "generation_support",
            engine: "SQL Server",
            status: "not_applicable",
            message: "this model holds generated columns for PostgreSQL only".to_owned(),
        })
    }

    /// No generated column exists in this model; an engine that gains one must
    /// write its release here and call it from its position.
    async fn release_generated_inputs<S: Clone>(
        _dialect: &pbps_mssql::Mssql,
        _conn: &mut Conn,
        _changes: &mut PlanningPlan<S>,
        _before: pbps_diff::Side<'_>,
        _after: pbps_diff::Side<'_>,
        _declared: &pbps_model::ModuleDeps,
    ) -> anyhow::Result<usize> {
        Ok(0)
    }
}

/// SQLite's generated-column and exclusion refusals.
pub(crate) struct Sqlite;

impl Feature<pbps_sqlite::dialect::Sqlite> for Sqlite {
    const PRESENT: bool = false;

    async fn generation_support(
        _dialect: &pbps_sqlite::dialect::Sqlite,
        _conn: &mut Conn,
        changes: &ChangeSet,
        _ids: &IdsFile,
    ) -> anyhow::Result<ConnectedCheck> {
        let generated = has_change(changes, |c| {
            matches!(
                c,
                Change::Column(pbps_model::ColumnChange::AlterColumnExpression { .. })
            ) || matches!(
                c,
                Change::Column(pbps_model::ColumnChange::AddColumn { column, .. })
                    if matches!(column.value_source, pbps_model::ValueSource::Generated(_))
            ) || matches!(
                c,
                Change::Table(pbps_model::TableChange::CreateTable { table, .. })
                    if table
                        .columns
                        .values()
                        .any(|col| matches!(col.value_source, pbps_model::ValueSource::Generated(_)))
            )
        });
        refuse_if(generated, "SQLite does not support generated columns yet")?;
        let exclusion = has_change(changes, |c| {
            matches!(
                c,
                Change::Constraint(pbps_model::ConstraintChange::SetExclusion { .. })
            )
        });
        refuse_if(exclusion, "SQLite does not support exclusion constraints")?;
        Ok(plan_session::defaults::not_applicable(
            "SQLite",
            "generation_support",
            "generated columns are not supported on SQLite yet",
        ))
    }

    /// No generated column exists in this model; an engine that gains one must
    /// write its release here and call it from its position.
    async fn release_generated_inputs<S: Clone>(
        _dialect: &pbps_sqlite::dialect::Sqlite,
        _conn: &mut Conn,
        _changes: &mut PlanningPlan<S>,
        _before: pbps_diff::Side<'_>,
        _after: pbps_diff::Side<'_>,
        _declared: &pbps_model::ModuleDeps,
    ) -> anyhow::Result<usize> {
        Ok(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::plan_session::sqlite::test_support::{TempDb, now};
    use pbps_config::DialectName;
    use pbps_model::{ColumnChange, PlannedChange, TableName, Uid, UidKind};

    const fn present_of<E: Features>(_: &E) -> bool {
        is_present::<E>()
    }

    #[test]
    fn only_postgres_has_the_generated_columns_check() {
        assert!(is_present::<pbps_pg::Postgres>());
        assert!(!is_present::<pbps_mssql::Mssql>());
        assert!(!is_present::<pbps_sqlite::dialect::Sqlite>());

        for &dialect in DialectName::ALL {
            let present =
                pbps_cli::with_plan_dialect!(crate::dialect_for(dialect), |d| { present_of(&d) });
            match dialect {
                DialectName::Postgres => {
                    assert!(present, "PostgreSQL must implement generated_columns")
                }
                DialectName::Mssql => {
                    assert!(!present, "SQL Server only says why it has nothing to check")
                }
                DialectName::Sqlite => {
                    assert!(!present, "SQLite only says why it has nothing to check")
                }
            }
        }
    }

    #[test]
    fn absent_default_reports_no_generated_column_work_on_an_empty_plan() {
        let (_tmp, mut conn) = TempDb::create();
        let changes = ChangeSet::default();
        let ids = IdsFile::default();
        let row = now(<Absent as Feature<pbps_mssql::Mssql>>::generation_support(
            &pbps_mssql::Mssql,
            &mut conn,
            &changes,
            &ids,
        ))
        .expect("no generated-column work");
        assert_eq!(row.name, "generation_support");
        assert_eq!(row.status, "not_applicable");
        assert_eq!(row.engine, "SQL Server");
        assert_eq!(
            row.message,
            "SQL Server has no step for this check: the plan changes no column a generated column could read"
        );
    }

    #[test]
    fn absent_default_refuses_a_generated_expression_edit_or_column_retype_naming_the_engine() {
        let (_tmp, mut conn) = TempDb::create();
        let dialect = pbps_sqlite::dialect::Sqlite::default();
        let table = TableName::new("main", "t");
        for change in [
            ColumnChange::AlterColumnExpression {
                uid: Uid::derived(UidKind::Column, "main.t.g", 0),
                column: table.column("g"),
                from: "a".into(),
                to: "b".into(),
            },
            ColumnChange::AlterColumnType {
                uid: Uid::derived(UidKind::Column, "main.t.a", 0),
                column: table.column("a"),
                from: "integer".parse().unwrap(),
                to: "bigint".parse().unwrap(),
                from_nullable: true,
                to_nullable: true,
                from_collation: None,
                to_collation: None,
                through_external_partitions: false,
                using: None,
            },
        ] {
            let changes = ChangeSet {
                changes: vec![PlannedChange::new(Change::Column(change))],
            };
            let error = now(
                <Absent as Feature<pbps_sqlite::dialect::Sqlite>>::generation_support(
                    &dialect,
                    &mut conn,
                    &changes,
                    &IdsFile::default(),
                ),
            )
            .expect_err("the default must refuse an unchecked column edit");
            assert_eq!(
                error.to_string(),
                "SQLite has no step that checks the generated-column changes a plan makes"
            );
        }
    }

    #[test]
    fn sql_server_reports_generated_columns_are_postgresql_only() {
        let (_tmp, mut conn) = TempDb::create();
        let row = now(generation_support(
            &pbps_mssql::Mssql,
            &mut conn,
            &ChangeSet::default(),
            &IdsFile::default(),
        ))
        .expect("SQL Server support row");
        assert_eq!(row.name, "generation_support");
        assert_eq!(row.engine, "SQL Server");
        assert_eq!(row.status, "not_applicable");
        assert_eq!(
            row.message,
            "this model holds generated columns for PostgreSQL only"
        );
    }

    #[test]
    fn sqlite_reports_generated_columns_are_unsupported_and_refuses_an_expression_edit() {
        let (_tmp, mut conn) = TempDb::create();
        let dialect = pbps_sqlite::dialect::Sqlite::default();
        let ids = IdsFile::default();
        let row = now(generation_support(
            &dialect,
            &mut conn,
            &ChangeSet::default(),
            &ids,
        ))
        .expect("SQLite support row");
        assert_eq!(row.name, "generation_support");
        assert_eq!(row.engine, "SQLite");
        assert_eq!(row.status, "not_applicable");
        assert_eq!(
            row.message,
            "SQLite has no step for this check: generated columns are not supported on SQLite yet"
        );

        let changed = ChangeSet {
            changes: vec![PlannedChange::new(Change::Column(
                ColumnChange::AlterColumnExpression {
                    uid: Uid::derived(UidKind::Column, "main.t.g", 0),
                    column: TableName::new("main", "t").column("g"),
                    from: "a".into(),
                    to: "b".into(),
                },
            ))],
        };
        let error = now(generation_support(&dialect, &mut conn, &changed, &ids))
            .expect_err("SQLite must refuse an expression edit");
        assert_eq!(
            error.to_string(),
            "SQLite does not support generated columns yet"
        );
    }

    /// What a connection that is not PostgreSQL's says to the live-edge read.
    const FOREIGN_QUERY: &str = "returning rows is not available on a SQLite connection";
    /// `Absent`'s release refusal, asked as PostgreSQL.
    const ABSENT_RELEASE: &str = "PostgreSQL has no step that orders the retype or drop of a column a generated column reads";

    fn column_drop() -> Change {
        Change::Column(ColumnChange::DropColumn {
            uid: Uid::derived(UidKind::Column, "app.t.a", 0),
            column: TableName::new("app", "t").column("a"),
        })
    }

    fn column_retype() -> Change {
        Change::Column(ColumnChange::AlterColumnType {
            uid: Uid::derived(UidKind::Column, "app.t.a", 0),
            column: TableName::new("app", "t").column("a"),
            from: "integer".parse().unwrap(),
            to: "bigint".parse().unwrap(),
            from_nullable: true,
            to_nullable: true,
            from_collation: None,
            to_collation: None,
            through_external_partitions: false,
            using: None,
        })
    }

    /// Changes that touch a generated column or its table and neither drop nor
    /// retype a column: no input has a release to be ordered after.
    fn no_input_edit() -> Vec<Change> {
        vec![
            Change::Column(ColumnChange::AlterColumnExpression {
                uid: Uid::derived(UidKind::Column, "app.t.g", 0),
                column: TableName::new("app", "t").column("g"),
                from: "a".into(),
                to: "b".into(),
            }),
            Change::TableProperty(pbps_model::TablePropertyChange::SetTablePersistence {
                uid: Uid::derived(UidKind::Table, "app.t", 0),
                table: TableName::new("app", "t"),
                unlogged: false,
            }),
        ]
    }

    /// Asks `F`'s release order, and requires the plan to be left as it was.
    fn release<E, F>(dialect: &E, conn: &mut Conn, changes: Vec<Change>) -> anyhow::Result<usize>
    where
        E: crate::emission::Engine + PlanningDialect,
        F: Feature<E>,
    {
        let changes = ChangeSet {
            changes: changes.into_iter().map(PlannedChange::new).collect(),
        };
        let ids = crate::plan_fixture::ids(&changes);
        let schema = pbps_model::Schema::default();
        let side = pbps_diff::Side {
            schema: &schema,
            ids: &ids,
        };
        let mut plan = pbps_diff::order::propose(changes.clone());
        let moved = now(F::release_generated_inputs(
            dialect,
            conn,
            &mut plan,
            side,
            side,
            &pbps_model::ModuleDeps::new(),
        ));
        assert_eq!(plan.changes(), &changes, "no change moves");
        moved
    }

    /// A connection on which every read fails: SQLite's own because a second
    /// connection holds the file exclusively, and a server engine's because this
    /// is no server connection. An answer given over it read nothing.
    fn unreadable() -> (TempDb, pbps_db::sqlite::Connection, Conn) {
        let (tmp, mut conn) = TempDb::create();
        now(conn.execute("PRAGMA busy_timeout = 0")).expect("busy_timeout=0");
        let locker =
            pbps_db::sqlite::Connection::open(tmp.path(), pbps_db::sqlite::OpenMode::ExistingOnly)
                .expect("second connection");
        locker.execute("BEGIN EXCLUSIVE", &[]).expect("lock file");
        now(conn.execute("SELECT name FROM sqlite_schema")).expect_err("the file is locked");
        (tmp, locker, conn)
    }

    #[test]
    fn absent_refuses_the_release_of_a_dropped_or_retyped_column_naming_the_engine() {
        type Asked = pbps_pg::Postgres;
        let (_tmp, mut conn) = TempDb::create();
        let dialect = pbps_pg::Postgres::new();
        let mut among_others = no_input_edit();
        among_others.push(column_retype());
        for changes in [vec![column_drop()], among_others] {
            let error = release::<Asked, Absent>(&dialect, &mut conn, changes)
                .expect_err("the readers of the column are not in the plan");
            assert_eq!(error.to_string(), ABSENT_RELEASE);
        }
        // Negative: a new expression and a change of persistence drop and
        // retype nothing.
        for changes in [Vec::new(), no_input_edit()] {
            let moved = release::<Asked, Absent>(&dialect, &mut conn, changes)
                .expect("no column to release");
            assert_eq!(moved, 0);
        }
    }

    #[test]
    fn postgres_reads_the_live_edges_of_a_dropped_or_retyped_column_before_it_orders() {
        let (_tmp, mut conn) = TempDb::create();
        let dialect = pbps_pg::Postgres::new();
        for changes in [vec![column_drop()], vec![column_retype()]] {
            let error = release::<_, <pbps_pg::Postgres as Features>::GeneratedColumns>(
                &dialect, &mut conn, changes,
            )
            .expect_err("a SQLite file holds no PostgreSQL edge");
            assert!(error.to_string().contains(FOREIGN_QUERY), "{error}");
        }
    }

    #[test]
    fn postgres_reads_no_edge_where_no_column_is_dropped_or_retyped() {
        let (_tmp, _locker, mut conn) = unreadable();
        let dialect = pbps_pg::Postgres::new();
        for changes in [Vec::new(), no_input_edit()] {
            let moved = release::<_, <pbps_pg::Postgres as Features>::GeneratedColumns>(
                &dialect, &mut conn, changes,
            )
            .expect("nothing to read");
            assert_eq!(moved, 0);
        }
    }

    #[test]
    fn sql_server_releases_no_generated_input_and_reads_nothing() {
        let (_tmp, _locker, mut conn) = unreadable();
        for changes in [vec![column_drop()], vec![column_retype()], no_input_edit()] {
            let moved = release::<_, <pbps_mssql::Mssql as Features>::GeneratedColumns>(
                &pbps_mssql::Mssql,
                &mut conn,
                changes,
            )
            .expect("SQL Server has no generated column to release");
            assert_eq!(moved, 0);
        }
    }

    #[test]
    fn sqlite_releases_no_generated_input_and_reads_nothing() {
        let (_tmp, _locker, mut conn) = unreadable();
        let dialect = pbps_sqlite::dialect::Sqlite::default();
        for changes in [vec![column_drop()], vec![column_retype()], no_input_edit()] {
            let moved = release::<_, <pbps_sqlite::dialect::Sqlite as Features>::GeneratedColumns>(
                &dialect, &mut conn, changes,
            )
            .expect("SQLite has no generated column to release");
            assert_eq!(moved, 0);
        }
    }
}
