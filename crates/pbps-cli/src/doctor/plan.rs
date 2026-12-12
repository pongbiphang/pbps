//! `pbps doctor --plan <file>`: whether the account `apply` will use holds
//! every right the plan's statements spend (DEC-3443.1). Not part of
//! `plan --db`: the account that plans is often not the one that applies.

use std::collections::BTreeMap;
use std::path::Path;

use pbps_config::Project;
use pbps_db::doctor::{Asked, Demand, Demands, Holding, Remedy, Right, Securable};
use pbps_dialect::Statement;
use pbps_model::escape::Escaped;
use pbps_model::{Change, ObjectName};

use super::Requested;
use crate::output::{self, Finding};

const COMMAND: &str = "doctor";

/// What spends a demand: a statement, by its position in the plan, or the
/// read-back of the declared rows after the last one (decision 510).
type Spender = Option<usize>;

/// The demands of a plan, deduplicated, in apply order.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Walk {
    pub asked: Vec<Asked>,
    /// Per asked demand, what spends it, in apply order.
    pub spent_by: Vec<Vec<Spender>>,
    /// Ownership demands an earlier change's creation meets, with the
    /// statement that spends each.
    pub by_creation: Vec<(Demand, usize)>,
    /// Per change, its first statement and how many it has: a demand is
    /// named by its change's statements, not one of them, since the arm
    /// that states it does not say which statement spends it.
    pub spans: BTreeMap<usize, usize>,
    /// Where each asked demand stands in `asked`: a demand met again is
    /// found by this, not by a scan of every earlier one, which made a plan's
    /// walk quadratic in its demands.
    index: BTreeMap<Asked, usize>,
}

impl Walk {
    /// Asks `need` of the database as it stands before the plan: met by an
    /// earlier creation, or under the name an earlier rename moved it from.
    /// `own` is what the spending change itself creates.
    ///
    /// Returns where the demand stands in `asked`, or `None` where creation
    /// met it and it is only noted.
    fn take(
        &mut self,
        mut need: Demand,
        by: Spender,
        created: &Created,
        own: &[Securable],
        renamed: &Renames,
        regrants: &Regrants,
    ) -> Option<usize> {
        // The creations that own it are looked up by key, not found by a
        // scan of every creation: a plan creating N tables asked N demands
        // of N creations.
        let owners = need.on.owners();
        let by_creation = owners.iter().any(|o| created.contains_key(o));
        // A privilege stays asked even of what the plan creates, the
        // spending change included: creation gives ownership, and what its
        // owner holds besides is the deployer's default ACL, which may leave
        // it out (decision 484; measured on 16 and 18 for tables, sequences,
        // types, routines and schemas). Only what ownership itself gives is
        // met by creation.
        let privilege = matches!(need.right, Right::Privilege(_));
        // A grant on it is still asked, of the server alone: creation gives
        // the grant option, not a privilege the server does not have
        // (`MAINTAIN` before PostgreSQL 17).
        let grant = matches!(need.right, Right::GrantOption(_));
        if let (true, false, false, Some(at)) = (by_creation, privilege, grant, by) {
            self.by_creation.push((need, at));
            return None;
        }
        let created = by_creation || (privilege && own.iter().any(|c| owners.contains(c)));
        need.on = renamed.before(need.on);
        need.renaming = need.renaming.map(|r| r.before(|on| renamed.before(on)));
        // Only a change of a privilege this right asks of can have changed
        // it: an unrelated `GRANT` says nothing of a missing `SELECT`. The
        // grants that can are those on the securable or on what owns it,
        // looked up by key, not found by a scan of every grant.
        let regranted = (need.on.owners().iter())
            .filter_map(|on| regrants.get(on))
            .flatten()
            .filter(|(permissions, _)| need.right.affected_by(permissions))
            .map(|(_, role)| role.clone())
            .collect();
        let asked = Asked {
            demand: need,
            created,
            regranted,
        };
        match self.index.get(&asked) {
            Some(&i) => {
                self.spent_by[i].push(by);
                Some(i)
            }
            None => {
                let i = self.asked.len();
                self.index.insert(asked.clone(), i);
                self.asked.push(asked);
                self.spent_by.push(vec![by]);
                Some(i)
            }
        }
    }
}

/// What the plan has created so far, with how many times: a creation is
/// found by its key.
type Created = BTreeMap<Securable, usize>;

type Rename = (Securable, Securable);

/// The renames of the plan so far, found by what they rename. A rename
/// changes a securable only when it is the rename's target or sits on the
/// target's table (`before_rename`), so a demand reads those alone, newest
/// first, not every rename of the plan.
#[derive(Default)]
struct Renames {
    all: Vec<Rename>,
    /// Positions in `all`, ascending, by the target itself, by the table a
    /// rename of a relation moves, and by the table a rename of one of its
    /// columns moves. Kept apart: a table-only demand is moved by the
    /// first alone, so a table with many column renames costs it none.
    by_target: BTreeMap<Securable, Vec<usize>>,
    by_table: BTreeMap<ObjectName, Vec<usize>>,
    by_column: BTreeMap<ObjectName, Vec<usize>>,
}

impl Renames {
    fn push(&mut self, rename: Rename) {
        let at = self.all.len();
        self.by_target.entry(rename.1.clone()).or_default().push(at);
        if let Some(table) = rename.1.table() {
            let renames = if let Securable::Relation(_) = &rename.1 {
                &mut self.by_table
            } else {
                &mut self.by_column
            };
            renames.entry(table.clone()).or_default().push(at);
        }
        self.all.push(rename);
    }

    /// `on` as named before every rename so far: each that can matter,
    /// newest first, then the ones before it under the name it gave back.
    fn before(&self, mut on: Securable) -> Securable {
        let mut cursor = self.all.len();
        loop {
            let latest = |positions: Option<&Vec<usize>>| {
                let positions = positions?;
                let below = positions.partition_point(|&at| at < cursor);
                below.checked_sub(1).map(|i| positions[i])
            };
            let by_table = on.table().and_then(|t| latest(self.by_table.get(t)));
            let by_column = on
                .table()
                .filter(|_| on.names_columns())
                .and_then(|t| latest(self.by_column.get(t)));
            let Some(at) = latest(self.by_target.get(&on)).max(by_table).max(by_column) else {
                return on;
            };
            let (from, to) = &self.all[at];
            on = on.before_rename(from, to);
            cursor = at;
        }
    }
}

/// What an earlier `GRANT` or `REVOKE` in the plan changes, by the securable
/// it is on (as named before the plan), then the privileges it moves and its
/// grantee. A grant covers its securable and what that owns
/// (`Securable::owners`), so a demand looks up its own owners.
type Regrants = BTreeMap<
    Securable,
    Vec<(
        std::collections::BTreeSet<pbps_model::Permission>,
        pbps_model::RoleName,
    )>,
>;

type Permissions = std::collections::BTreeSet<pbps_model::Permission>;

/// The securable a `GRANT` or `REVOKE` changes what is held on: a table's
/// covers its columns and its own grants (`owned_through`).
fn regrant(
    change: &Change,
    renamed: &Renames,
) -> Option<(Securable, Permissions, pbps_model::RoleName)> {
    use pbps_model::{GrantChange, GrantTarget};
    let Change::Permission(
        GrantChange::Grant {
            role,
            target,
            permissions,
        }
        | GrantChange::Revoke {
            role,
            target,
            permissions,
        },
    ) = change
    else {
        return None;
    };
    let on = match target {
        GrantTarget::Object(o) => Securable::Relation(o.clone()),
        GrantTarget::Schema(s) => Securable::Schema(s.clone()),
        GrantTarget::Routine(r) => Securable::Routine(r.clone()),
        GrantTarget::Sequence(_) => Securable::Grant(target.clone()),
    };
    Some((renamed.before(on), permissions.clone(), role.clone()))
}

/// What an insert's `nextval` spends on the sequences of the `serial`
/// columns the plan created and the insert leaves out: the catalog, which
/// answers [`Securable::Numbered`], does not hold them yet. Each is asked as
/// created, of the deployer's default ACL.
fn new_sequences<'a>(need: &Demand, numbering: &'a Numbering) -> Vec<(Demand, &'a Securable)> {
    use pbps_dialect::{RowOperation, RowWrite};
    let Securable::Numbered(RowWrite {
        table,
        operation: RowOperation::Insert { columns },
    }) = &need.on
    else {
        return Vec::new();
    };
    (numbering.serials.get(table).into_iter().flatten())
        .filter(|s| {
            matches!(s, Securable::Grant(pbps_model::GrantTarget::Sequence(c))
                if &c.table == table && !columns.contains(&c.name))
        })
        .map(|s| (Demand::new(need.right.clone(), s.clone()), s))
        .collect()
}

/// Whose sequences an insert calls, as the walk has them at that point of the
/// plan, and what of the catalog's DEFAULTs it no longer holds. Every
/// sequence a change touches is one of three (DEC-3443.2): the one before the
/// change ([`Securable::Replaced`]), the one the change creates
/// ([`Securable::Grant`], asked as created), or the one it removes with its
/// DEFAULT (`gone`: left out of the catalog's answer).
#[derive(Default)]
struct Numbering {
    /// The sequences of the `serial` columns the plan has created and kept,
    /// by table: an insert reads its own table's, not every table's.
    serials: BTreeMap<ObjectName, Vec<Securable>>,
    /// The columns whose pre-plan DEFAULT the plan has removed or replaced,
    /// as column sets named as they are now, by table.
    gone: BTreeMap<ObjectName, Vec<Securable>>,
}

impl Numbering {
    /// An insert's catalog question, with each column whose pre-plan DEFAULT
    /// is gone counted as supplied: it calls nothing of the catalog's.
    fn ask(&self, mut on: Securable) -> Securable {
        if let Securable::Numbered(write) = &mut on
            && let pbps_dialect::RowOperation::Insert { columns } = &mut write.operation
        {
            for gone in self.gone.get(&write.table).into_iter().flatten() {
                if let Securable::Columns(_, names) = gone {
                    columns.extend(names.iter().cloned());
                }
            }
        }
        on
    }

    /// After a change: its removed DEFAULTs, then the sequences it creates.
    fn after(&mut self, gone: &[pbps_model::ColumnRef], made: &[pbps_model::ColumnRef]) {
        for column in gone {
            let sequence = Securable::Grant(pbps_model::GrantTarget::Sequence(column.clone()));
            if let Some(kept) = self.serials.get_mut(&column.table) {
                kept.retain(|s| *s != sequence);
            }
            let named = std::iter::once(column.name.clone()).collect();
            let columns = Securable::Columns(column.table.clone(), named);
            self.gone
                .entry(column.table.clone())
                .or_default()
                .push(columns);
        }
        for column in made {
            let table = column.table.clone();
            let sequence = Securable::Grant(pbps_model::GrantTarget::Sequence(column.clone()));
            self.serials.entry(table).or_default().push(sequence);
        }
    }

    /// Folded forward through a rename: what the plan created is named as it
    /// is now.
    fn renamed(&mut self, from: &Securable, to: &Securable) {
        // Only what sits on the renamed table changes, and a table rename
        // moves it to the new table's key.
        let Some(table) = from.table() else {
            return;
        };
        for map in [&mut self.serials, &mut self.gone] {
            for s in map.remove(table).unwrap_or_default() {
                let s = s.before_rename(to, from);
                if let Some(at) = s.table().cloned() {
                    map.entry(at).or_default().push(s);
                }
            }
        }
    }
}

/// Walks the changes in apply order. `steps` is each change's index and its
/// statements; `data` the tables whose rows are read back. `None` when the
/// engine states no demand for a change: not answered.
pub(crate) fn walk<'a>(
    changes: &[Change],
    steps: &[(usize, &[Statement])],
    data: impl Iterator<Item = &'a ObjectName>,
    demands: impl Fn(&Change, &[Statement]) -> Option<Demands>,
) -> Option<Walk> {
    walk_with(true, changes, steps, data, demands)
}

/// [`walk`], where `memoise` is off only for the test that compares it with
/// the construction of every demand it replaces.
fn walk_with<'a>(
    memoise: bool,
    changes: &[Change],
    steps: &[(usize, &[Statement])],
    data: impl Iterator<Item = &'a ObjectName>,
    demands: impl Fn(&Change, &[Statement]) -> Option<Demands>,
) -> Option<Walk> {
    let (mut walk, mut created, mut renamed) =
        (Walk::default(), Created::new(), Renames::default());
    let mut dropped_keys = std::collections::BTreeSet::new();
    let mut regrants = Regrants::new();
    // What a demand's answer depends on changes only where a step creates,
    // renames, grants or drops a key: the walk's generation. A table's
    // referrers asked again in the same generation are the demand already
    // asked, so the later deletes of it neither rebuild the demand nor
    // copy every dropped key into it.
    let mut generation = 0_usize;
    let mut referrers: BTreeMap<(usize, Right, ObjectName), usize> = BTreeMap::new();
    let mut numbering = Numbering::default();
    let mut position = 0;
    for (change, statements) in steps {
        let change = changes.get(*change)?;
        let d = demands(change, statements)?;
        let at = position;
        position += statements.len();
        if statements.is_empty() {
            continue;
        }
        walk.spans.insert(at, statements.len());
        let mut moved = false;
        for mut need in d.needs {
            let seen = if let Securable::Referrers(table, _) = &need.on
                && memoise
                && d.creates.is_empty()
            {
                Some((generation, need.right.clone(), table.clone()))
            } else {
                None
            };
            if let Some(&i) = seen.as_ref().and_then(|key| referrers.get(key)) {
                walk.spent_by[i].push(Some(at));
                continue;
            }
            if let Securable::Referrers(_, gone) = &mut need.on {
                gone.extend(dropped_keys.iter().cloned());
            }
            // Asked of the insert as it names its columns: a serial the
            // plan gave a new sequence is not one of the gone DEFAULTs.
            for (need, sequence) in new_sequences(&need, &numbering) {
                let own = std::slice::from_ref(sequence);
                walk.take(need, Some(at), &created, own, &renamed, &regrants);
            }
            need.on = numbering.ask(need.on);
            // The sequence a change gives up is not the one it creates.
            let own: &[Securable] = if let Securable::Replaced(_) = need.on {
                &[]
            } else {
                &d.creates
            };
            let at_index = walk.take(need, Some(at), &created, own, &renamed, &regrants);
            if let (Some(key), Some(i)) = (seen, at_index) {
                referrers.insert(key, i);
            }
        }
        if let Some((on, permissions, role)) = regrant(change, &renamed) {
            regrants.entry(on).or_default().push((permissions, role));
            moved = true;
        }
        moved |= !(d.creates.is_empty() && d.renames.is_empty() && d.drops_keys.is_empty());
        numbering.after(&d.defaults_gone, &d.serials);
        for (from, to) in d.renames {
            numbering.renamed(&from, &to);
            // One creation of the name moves; any other stays under it.
            match created.get_mut(&from) {
                Some(n) => {
                    *n -= 1;
                    if *n == 0 {
                        created.remove(&from);
                    }
                    *created.entry(to).or_default() += 1;
                }
                None => renamed.push((from, to)),
            }
        }
        for c in d.creates {
            *created.entry(c).or_default() += 1;
        }
        dropped_keys.extend(d.drops_keys);
        generation += usize::from(moved);
    }
    // The read-back names each table, so it needs its schema's `USAGE` too.
    for table in data {
        let read = Demand::new(
            Right::Privilege("SELECT"),
            Securable::Relation(table.clone()),
        );
        let usage = Demand::new(
            Right::Privilege("USAGE"),
            Securable::Schema(table.schema.clone()),
        );
        for need in [read, usage] {
            walk.take(need, None, &created, &[], &renamed, &regrants);
        }
    }
    Some(walk)
}

/// The walked plan, and each statement's first line for naming it.
struct Plan {
    walk: Walk,
    heads: Vec<String>,
}

/// What apply's pre-flight probes are listed from.
struct Probing {
    changes: Vec<pbps_model::PlannedChange>,
    ids: pbps_model::IdsFile,
    admission: pbps_dialect::routines::RoutineAdmission,
}

/// Reads, admits, lowers and walks the plan, offline: every refusal `apply`
/// would make before connecting is made here too. `None` when the engine
/// states no demands yet.
fn prepare(
    project: &Project,
    path: &Path,
    driver: pbps_db::Driver,
) -> anyhow::Result<Option<(Plan, Probing)>> {
    use anyhow::Context as _;
    let dialect = crate::dialect(project)?;
    let raw = std::fs::read_to_string(path)
        .with_context(|| format!("cannot read `{}`", path.display()))?;
    let plan = crate::saved_plan::decode(&raw, path)?;
    // Nothing runs here, so the file's own checksum stands for `--checksum`.
    let checksum = plan.wire_fingerprint();
    let engine = crate::engine::of(driver);
    pbps_cli::with_plan_dialect!(&dialect, |d| {
        let admitted = pbps_diff::order::admit(plan, d, path, &checksum)?;
        let lowered = crate::statements(&admitted, d)?;
        let mut steps = Vec::new();
        for group in lowered.groups() {
            let pbps_model::operation::Origin::Whole(change) = group.origin() else {
                anyhow::bail!("an admitted plan lowered into a part of a change");
            };
            steps.push((*change, group.statements()));
        }
        let changes: Vec<Change> = (admitted.changes.changes.iter())
            .map(|c| c.change.clone())
            .collect();
        let demands = |c: &Change, s: &[Statement]| engine.demands(c, s);
        let Some(walk) = walk(&changes, &steps, admitted.data.keys(), demands) else {
            return Ok(None);
        };
        let heads = lowered.statements().iter().map(|s| head(&s.sql)).collect();
        let probing = Probing {
            changes: admitted.changes.changes.clone(),
            ids: admitted.ids.clone(),
            // Apply's rule, but deferring: a routine only the review admits
            // is admitted by the plan's pins, which apply checks against the
            // database before each probe and this does not, and planning can
            // run an immutable one. Its probes are then not explained.
            admission: crate::pins::applying(project, &admitted).deferring(),
        };
        Ok(Some((Plan { walk, heads }, probing)))
    })
}

/// A statement's first line that is its own: the session settings an emitter
/// writes before it (`SET search_path`) name no change.
fn head(sql: &str) -> String {
    let lines: Vec<&str> = sql
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    let own = lines
        .iter()
        .find(|l| !l.starts_with("SET "))
        .or(lines.first());
    own.map_or("", |l| l).chars().take(72).collect()
}

/// `pbps doctor --plan <file>` against one target.
pub fn cmd_doctor_plan(
    project: &Project,
    one: Option<Requested>,
    path: &Path,
    json: bool,
) -> anyhow::Result<()> {
    let refuse = |id, message: String| -> anyhow::Result<()> {
        output::or_unanswerable(COMMAND, json, id, Err(anyhow::anyhow!(message)))
    };
    let Some(Requested { name, target }) = one else {
        let message = "`doctor --plan` checks the account one target applies with: \
                       pass --env <name> or --db <connection>";
        return refuse("environment.unconfigured", message.to_owned());
    };
    let target = output::or_unanswerable(COMMAND, json, "environment.unconfigured", target)?;
    let (driver, engine) = (target.driver(), crate::engine::of(target.driver()));
    let prepared = prepare(project, path, driver);
    let Some((plan, probing)) =
        output::or_unanswerable_at(COMMAND, json, "plan.unadmitted", path, prepared)?
    else {
        let message = format!("{} does not answer `doctor --plan` yet", engine.name());
        return refuse("permission.unknown", message);
    };
    let label = name.unwrap_or_else(|| target.label.clone());
    let rt = output::or_unanswerable(COMMAND, json, "runtime.unavailable", crate::db::runtime())?;
    let rights = rt.block_on(async {
        let mut conn = pbps_db::Conn::connect(driver, target.connection())
            .await
            .map_err(|e| {
                (
                    "environment.unreachable",
                    format!("{label}: {}", Escaped(&e.to_string())),
                )
            })?;
        let rights = engine.plan_rights(&mut conn, &plan.walk.asked).await;
        let unread = |e: pbps_db::DbError| {
            format!(
                "{label}: the rights could not be read: {}",
                Escaped(&e.to_string())
            )
        };
        let rights = rights.map_err(|e| ("permission.unknown", unread(e)))?;
        Ok((rights, explained(&mut conn, project, &probing).await))
    });
    let (rights, probes) = match rights {
        Ok(answered) => answered,
        Err((id, message)) => return refuse(id, message),
    };
    let subject = crate::engine::permission_subject(driver);
    let repair = Repair::of(driver);
    let mut findings: Vec<Finding> = (rights.every_apply.iter())
        .map(|(g, remedy)| {
            let (right, on, why) = (g.permission, Escaped(&g.securable), &g.why);
            let message = format!("{label}: the {subject} lacks {right} on {on} — {why}");
            repair.attach(Finding::error("permission.missing", message), remedy)
        })
        .collect();
    findings.extend(rights.every_apply_absent.iter().map(|(on, why)| {
        let message = format!("{label}: {} is not there — {why}", Escaped(on));
        Finding::error("securable.absent", message)
    }));
    findings.extend(findings_of(
        &plan,
        &rights.answers,
        &label,
        subject,
        &repair,
    ));
    findings.extend(held_by_creation(&plan, engine, &label));
    findings.extend(probe_findings(probes, &label, subject));
    let report = output::Report::<()>::plain(COMMAND, findings);
    if json {
        return report.emit_json();
    }
    print!("{}", output::human(&report.findings));
    if let Some(line) = closing(&report.findings, &label, subject) {
        println!("{line}");
    }
    report.outcome()
}

/// The human report's last line, when no finding blocks the plan. Every
/// right is claimed held only when no check was left undone and no advised
/// right is missing; otherwise it says what was not established. The exit
/// code is the findings' either way.
fn closing(findings: &[Finding], label: &str, subject: &str) -> Option<String> {
    if (findings.iter()).any(|f| f.severity == output::Severity::Error) {
        return None;
    }
    let count = |id: &str| findings.iter().filter(|f| f.id == id).count();
    let unchecked = count("preflight.unchecked") + count("permission.unverified");
    let advised = count("permission.advised");
    if unchecked + advised == 0 {
        return Some(format!(
            "{label}: the {subject} holds every right this plan spends"
        ));
    }
    let plural =
        |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
    let mut not_shown = Vec::new();
    if unchecked > 0 {
        not_shown.push(plural(
            unchecked,
            "check could not be made",
            "checks could not be made",
        ));
    }
    if advised > 0 {
        not_shown.push(plural(
            advised,
            "advised right is missing",
            "advised rights are missing",
        ));
    }
    Some(format!(
        "{label}: no blocking gap was found, but {} (see above)",
        not_shown.join(" and ")
    ))
}

/// Apply's own pre-flight probes, listed as apply lists them over the
/// state the ledger last recorded, and explained, never run (DEC-3443.1).
/// `None` without a recorded state: apply refuses that before any probe.
async fn explained(
    conn: &mut pbps_db::Conn,
    project: &Project,
    plan: &Probing,
) -> anyhow::Result<Option<crate::deploy::Explained>> {
    let Some(entry) = crate::engine::latest(conn).await? else {
        return Ok(None);
    };
    let stored = &entry.snapshot;
    let names = pbps_model::plan_names::PlanNames::of(&plan.changes, &plan.ids)?;
    let partitions = crate::deploy::probe_partitions(&stored.schema, &names);
    let sources = Some(pbps_model::operation::Snapshot {
        schema: &stored.schema,
        ids: &stored.ids,
    });
    let dialect = crate::dialect(project)?;
    let explained = pbps_cli::with_plan_dialect!(&dialect, |d| {
        let admission = &plan.admission;
        crate::deploy::explain_probes(conn, admission, d, &names, &partitions, sources).await?
    });
    Ok(Some(explained))
}

/// A probe the account may not read is a missing right: apply would leave
/// it unchecked, or refuse the plan where the probe is a conversion's. What
/// apply leaves unchecked is said, so a clean answer is not read as checked.
fn probe_findings(
    probes: anyhow::Result<Option<crate::deploy::Explained>>,
    label: &str,
    subject: &str,
) -> Vec<Finding> {
    let unchecked = |why: String| {
        let message = format!(
            "{label}: {}; `doctor --plan` does not check it either",
            Escaped(&why)
        );
        Finding::note("preflight.unchecked", message)
    };
    let explained = match probes {
        Ok(Some(explained)) => explained,
        Ok(None) => return Vec::new(),
        Err(e) => {
            let said = Escaped(&format!("{e:#}")).to_string();
            let message = format!("{label}: apply's pre-flight probes could not be listed: {said}");
            return vec![Finding::error("preflight.unknown", message)];
        }
    };
    let refused = explained.refused.iter().map(|what| {
        let message = format!(
            "{label}: the {subject} may not read what apply's pre-flight check of {what} \
             reads (SQLSTATE 42501) — it runs before any statement",
            what = Escaped(what)
        );
        // The engine's error names no statement a grant could be copied from.
        let remedy = "grant the account what that read needs on the table it names, then rerun \
                      `doctor --plan`";
        Finding::error("permission.missing", message).remedy(remedy)
    });
    refused
        .chain(explained.unchecked.iter().cloned().map(unchecked))
        .collect()
}

/// The statements that spend each demand, sorted and counted. A demand's
/// spenders are read only for a group that reports a finding, and once per
/// demand: a clean answer, however many deletes spend the demand and however
/// many tables it answers for, reads none.
#[derive(Default)]
struct Spent {
    by_demand: BTreeMap<usize, Vec<Spender>>,
    /// How many positions were collected, which a clean plan keeps at zero.
    collected: usize,
}

impl Spent {
    /// The first statement that spends any of `demands` and how many more do.
    fn first_and_more(&mut self, walk: &Walk, demands: &[usize]) -> (Spender, usize) {
        for &i in demands {
            if !self.by_demand.contains_key(&i) {
                let mut spent = walk.spent_by[i].clone();
                spent.sort_by_key(|s| s.unwrap_or(usize::MAX));
                spent.dedup();
                self.collected += spent.len();
                self.by_demand.insert(i, spent);
            }
        }
        if let [only] = demands {
            let spent = &self.by_demand[only];
            return (spent[0], spent.len() - 1);
        }
        let mut all: Vec<Spender> = (demands.iter())
            .flat_map(|i| self.by_demand[i].iter().copied())
            .collect();
        all.sort_by_key(|s| s.unwrap_or(usize::MAX));
        all.dedup();
        (all[0], all.len() - 1)
    }
}

/// One finding per right and securable, naming the first statement that
/// spends it and how many more do: a plan that alters one table ten times
/// asks for one remedy, not ten.
fn findings_of(
    plan: &Plan,
    answers: &[pbps_db::doctor::Answer],
    label: &str,
    subject: &str,
    repair: &Repair,
) -> Vec<Finding> {
    findings_counting(plan, answers, label, subject, repair, &mut Spent::default())
}

/// [`findings_of`], with the spenders it collected kept where a test reads
/// them.
fn findings_counting(
    plan: &Plan,
    answers: &[pbps_db::doctor::Answer],
    label: &str,
    subject: &str,
    repair: &Repair,
    spenders: &mut Spent,
) -> Vec<Finding> {
    // The demands behind each group, not their spenders: N deletes of M
    // referrers would be N positions in each of M groups.
    type Group<'a> = (Holding, bool, Vec<usize>, Option<&'a Remedy>);
    let mut grouped: BTreeMap<(&str, &str), Group<'_>> = BTreeMap::new();
    for a in answers {
        let Some(asked) = plan.walk.asked.get(a.asked) else {
            continue;
        };
        let key = (a.right.as_str(), a.on.as_str());
        let entry = grouped
            .entry(key)
            .or_insert((Holding::Held, true, Vec::new(), None));
        // The worst answer stands: absent, then missing, then held.
        entry.0 = entry.0.max(a.holding);
        entry.1 &= asked.demand.advised;
        entry.2.push(a.asked);
        entry.3 = entry.3.or(a.remedy.as_ref());
    }
    let mut out = Vec::new();
    for ((right, on), (holding, advised, mut demands, remedy)) in grouped {
        if holding == Holding::Held {
            continue;
        }
        demands.sort_unstable();
        demands.dedup();
        let (first, more) = spenders.first_and_more(&plan.walk, &demands);
        let why = spender(plan, first, more);
        // Names out of the plan are shown escaped, as a refusal shows them.
        let (right, on) = (Escaped(right), Escaped(on));
        let finding = match (holding, advised) {
            (Holding::Held, _) => continue,
            (Holding::Unverified, _) => Finding::note(
                "permission.unverified",
                format!(
                    "{label}: whether the {subject} holds {right} on {on} depends on an earlier \
                     GRANT or REVOKE in this plan to a role it inherits from, so it was not checked \
                     — {why}"
                ),
            ),
            (Holding::Unread, _) => Finding::note(
                "permission.unverified",
                format!(
                    "{label}: whether the {subject} holds {right} on {on} was not checked: \
                     whether the rename that spends it runs could not be read from the catalog \
                     — {why}"
                ),
            ),
            (Holding::Absent, _) => Finding::error(
                "securable.absent",
                format!("{label}: {on} is not there, so {right} cannot be held on it — {why}"),
            ),
            (Holding::Missing, true) => Finding::warning(
                "permission.advised",
                format!(
                    "{label}: the {subject} does not hold {right} on {on} — {why}; \
                     the statement runs and skips it"
                ),
            ),
            (Holding::Missing, false) => Finding::error(
                "permission.missing",
                format!("{label}: the {subject} lacks {right} on {on} — {why}"),
            ),
        };
        let missing = matches!(
            finding.id.as_str(),
            "permission.missing" | "permission.advised"
        );
        out.push(match (missing, remedy) {
            (true, Some(remedy)) => repair.attach(finding, remedy),
            _ => finding,
        });
    }
    out
}

/// How a remedy reaches a finding: the account is the quoted placeholder
/// every remedy prints, as the lock's remedy does.
struct Repair {
    principal: String,
    /// How to fill the placeholder in and run the statement.
    how: String,
}

impl Repair {
    fn of(driver: pbps_db::Driver) -> Self {
        let (principal, replaced) = crate::engine::remedy_principal(driver);
        let how = format!(
            "run the remedy as a role allowed to run it, {replaced}, then rerun doctor --plan"
        );
        Self { principal, how }
    }

    /// The finding with its remedy. A statement names the account, and the
    /// message says how to fill it in.
    fn attach(&self, finding: Finding, remedy: &Remedy) -> Finding {
        match remedy {
            Remedy::Instruction(text) => finding.remedy(text),
            Remedy::Statement { before, after } => {
                let message = format!("{}; {}", finding.message, self.how);
                Finding { message, ..finding }.remedy(format!("{before}{}{after}", self.principal))
            }
        }
    }
}

/// One note per right an earlier creation in the plan meets, spelled as the
/// engine spells its answers, never as the Rust value.
fn held_by_creation(
    plan: &Plan,
    engine: &dyn pbps_db::engine::Engine,
    label: &str,
) -> Vec<Finding> {
    let note = |(demand, at): &(Demand, usize)| {
        let why = spender(plan, Some(*at), 0);
        let message = match engine.spell_demand(demand) {
            // The engine spells a name as `GRANT` would, which leaves a control
            // character as it is; a message shows every name escaped.
            Some((right, on)) => format!(
                "{label}: {} on {} is held because an earlier statement creates it — {why}",
                Escaped(&right),
                Escaped(&on)
            ),
            None => format!(
                "{label}: a right is held because an earlier statement creates its securable — {why}"
            ),
        };
        Finding::note("permission.held-by-creation", message)
    };
    plan.walk.by_creation.iter().map(note).collect()
}

fn spender(plan: &Plan, first: Spender, more: usize) -> String {
    let first = match first {
        Some(at) => {
            // The statement's own first line, as the plan wrote it: a tab or
            // a carriage return in it would bend the report's line.
            let head = Escaped(plan.heads.get(at).map_or("", String::as_str));
            let (all, last) = (
                plan.heads.len(),
                at + plan.walk.spans.get(&at).unwrap_or(&1),
            );
            match last - at {
                0 | 1 => format!("statement {} of {all}: {head}", at + 1),
                _ => format!("statements {}–{last} of {all}: {head}", at + 1),
            }
        }
        None => "reading the declared rows back before the apply records them".to_owned(),
    };
    match more {
        0 => first,
        n => format!("{first} (and {n} more)"),
    }
}

#[cfg(test)]
#[path = "plan_tests.rs"]
mod tests;
