//! `pbps doctor --plan <file>`: whether the account `apply` will use holds
//! every right the plan's statements spend (DEC-3443.1).
//!
//! It reads the plan through the checks `apply` makes (`saved_plan::decode`,
//! then `admit` with the file's own checksum, since nothing runs here), lowers
//! it as `apply` does, and asks the engine each change's demand, stated beside
//! its emitter (DEC-3443.2). Not part of `plan --db`: the account that plans
//! is often not the one that applies.
//!
//! The walk is in apply order. A securable an earlier change creates is owned
//! by the apply login, so a later ownership demand on it is met and never
//! asked; a privilege on a table it creates is asked of the deployer's default
//! ACL (decision 484). A later demand on a renamed securable is asked of the
//! name the database has now.

use std::collections::BTreeMap;
use std::path::Path;

use pbps_config::Project;
use pbps_db::doctor::{Asked, Demand, Demands, Holding, Right, Securable};
use pbps_dialect::Statement;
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
}

impl Walk {
    fn spend(&mut self, asked: Asked, by: Spender) {
        match self.asked.iter().position(|a| *a == asked) {
            Some(i) => self.spent_by[i].push(by),
            None => {
                self.asked.push(asked);
                self.spent_by.push(vec![by]);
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
    demands: impl Fn(&Change) -> Option<Demands>,
) -> Option<Walk> {
    let mut walk = Walk::default();
    let mut created: Vec<Securable> = Vec::new();
    let mut renamed: Vec<(Securable, Securable)> = Vec::new();
    let mut dropped_keys = std::collections::BTreeSet::new();
    let mut position = 0;
    for (change, statements) in steps {
        let mut d = demands(changes.get(*change)?)?;
        let at = position;
        position += statements.len();
        if statements.is_empty() {
            continue;
        }
        // The guard counts the rows a drop requirement forbids, reading the
        // table it drops (DEC-2400.2).
        for guard in statements.iter().filter_map(|s| s.drop_guard.as_ref()) {
            d.needs.push(Demand::new(
                Right::Privilege("SELECT"),
                Securable::Relation(guard.table.clone()),
            ));
            d.needs.push(Demand::new(
                Right::Privilege("USAGE"),
                Securable::Schema(guard.table.schema.clone()),
            ));
        }
        for mut need in d.needs {
            if let Securable::Referrers(_, gone) = &mut need.on {
                gone.extend(dropped_keys.iter().cloned());
            }
            let by_creation = created.iter().any(|c| need.on.owned_through(c));
            if by_creation && !is_table_privilege(&need) {
                walk.by_creation.push((need, at));
                continue;
            }
            need.on = before_renames(&need.on, &renamed);
            walk.spend(
                Asked {
                    demand: need,
                    created: by_creation,
                },
                Some(at),
            );
        }
        for (from, to) in d.renames {
            match created.iter_mut().find(|c| **c == from) {
                Some(c) => *c = to,
                None => renamed.push((from, to)),
            }
        }
        created.extend(d.creates);
        dropped_keys.extend(d.drops_keys);
    }
    for table in data {
        let need = Demand::new(
            Right::Privilege("SELECT"),
            Securable::Relation(table.clone()),
        );
        let by_creation = created.iter().any(|c| need.on.owned_through(c));
        let on = before_renames(&need.on, &renamed);
        let asked = Asked {
            demand: Demand { on, ..need },
            created: by_creation,
        };
        walk.spend(asked, None);
    }
    Some(walk)
}

/// A privilege on a table's rows, which its owner can revoke from itself
/// (decision 484): asked even of a table the plan creates.
fn is_table_privilege(demand: &Demand) -> bool {
    matches!(demand.right, Right::Privilege(_))
        && matches!(
            demand.on,
            Securable::Relation(_) | Securable::Columns(..) | Securable::Referrers(..)
        )
}

fn before_renames(on: &Securable, renamed: &[(Securable, Securable)]) -> Securable {
    renamed
        .iter()
        .rev()
        .fold(on.clone(), |on, (from, to)| on.before_rename(from, to))
}

/// What the plan's statements are, for naming the one that spends a right.
struct Plan {
    walk: Walk,
    heads: Vec<String>,
}

/// Reads, admits, lowers and walks the plan, offline: every refusal `apply`
/// would make before connecting is made here too. `None` when the engine
/// states no demands yet.
fn prepare(
    project: &Project,
    path: &Path,
    driver: pbps_db::Driver,
) -> anyhow::Result<Option<Plan>> {
    use anyhow::Context as _;
    let dialect = crate::dialect(project)?;
    let raw = std::fs::read_to_string(path)
        .with_context(|| format!("cannot read `{}`", path.display()))?;
    let plan = crate::saved_plan::decode(&raw, path)?;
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
        let changes: Vec<Change> = admitted
            .changes
            .changes
            .iter()
            .map(|c| c.change.clone())
            .collect();
        let Some(walk) = walk(&changes, &steps, admitted.data.keys(), |c| {
            engine.demands(c)
        }) else {
            return Ok(None);
        };
        let heads = lowered
            .statements()
            .iter()
            .map(|s| {
                s.sql
                    .lines()
                    .find(|l| !l.trim().is_empty())
                    .unwrap_or("")
                    .trim()
                    .chars()
                    .take(72)
                    .collect()
            })
            .collect();
        Ok(Some(Plan { walk, heads }))
    })
}

/// `pbps doctor --plan <file>` against one target.
pub fn cmd_doctor_plan(
    project: &Project,
    one: Option<Requested>,
    path: &Path,
    json: bool,
) -> anyhow::Result<()> {
    let Some(Requested { name, target }) = one else {
        let refusal = anyhow::anyhow!(
            "`doctor --plan` checks the account one target applies with: pass --env <name> or --db <connection>"
        );
        return output::or_unanswerable(COMMAND, json, "environment.unconfigured", Err(refusal));
    };
    let target = output::or_unanswerable(COMMAND, json, "environment.unconfigured", target)?;
    let driver = target.driver();
    let plan = output::or_unanswerable_at(
        COMMAND,
        json,
        "plan.unadmitted",
        path,
        prepare(project, path, driver),
    )?;
    let Some(plan) = plan else {
        let name = crate::engine::of(driver).name();
        let refusal = anyhow::anyhow!("{name} does not answer `doctor --plan` yet");
        return output::or_unanswerable(COMMAND, json, "permission.unknown", Err(refusal));
    };
    let label = name.unwrap_or_else(|| target.label.clone());
    let rt = output::or_unanswerable(COMMAND, json, "runtime.unavailable", crate::db::runtime())?;
    let rights = rt.block_on(async {
        let mut conn = pbps_db::Conn::connect(driver, target.connection())
            .await
            .map_err(|e| ("environment.unreachable", format!("{label}: {e}")))?;
        crate::engine::of(driver)
            .plan_rights(&mut conn, &plan.walk.asked)
            .await
            .map_err(|e| {
                (
                    "permission.unknown",
                    format!("{label}: the rights could not be read: {e}"),
                )
            })
    });
    let rights = match rights {
        Ok(rights) => rights,
        Err((id, message)) => {
            return output::or_unanswerable(COMMAND, json, id, Err(anyhow::anyhow!(message)));
        }
    };
    let subject = crate::engine::permission_subject(driver);
    let mut findings: Vec<Finding> = rights
        .every_apply
        .iter()
        .map(|g| {
            Finding::error(
                "permission.missing",
                format!(
                    "{label}: the {subject} lacks {} on {} — {}",
                    g.permission, g.securable, g.why
                ),
            )
        })
        .collect();
    findings.extend(findings_of(&plan, &rights.answers, &label, subject));
    let report = output::Report::<()>::plain(COMMAND, findings);
    if json {
        return report.emit_json();
    }
    print!("{}", output::human(&report.findings));
    if !report.has_errors() {
        println!("{label}: the {subject} holds every right this plan spends");
    }
    report.outcome()
}

/// One finding per right and securable, naming the first statement that
/// spends it and how many more do: a plan that alters one table ten times
/// asks for one remedy, not ten.
fn findings_of(
    plan: &Plan,
    answers: &[pbps_db::doctor::Answer],
    label: &str,
    subject: &str,
) -> Vec<Finding> {
    let mut grouped: BTreeMap<(&str, &str), (Holding, bool, Vec<Spender>)> = BTreeMap::new();
    for a in answers {
        let Some(asked) = plan.walk.asked.get(a.asked) else {
            continue;
        };
        let entry = grouped.entry((a.right.as_str(), a.on.as_str())).or_insert((
            Holding::Held,
            true,
            Vec::new(),
        ));
        // The worst answer stands: absent, then missing, then held.
        let rank = |h: Holding| match h {
            Holding::Held => 0,
            Holding::Missing => 1,
            Holding::Absent => 2,
        };
        if rank(a.holding) > rank(entry.0) {
            entry.0 = a.holding;
        }
        entry.1 &= asked.demand.advised;
        entry.2.extend(&plan.walk.spent_by[a.asked]);
    }
    let mut out = Vec::new();
    for ((right, on), (holding, advised, mut spent)) in grouped {
        spent.sort_by_key(|s| s.unwrap_or(usize::MAX));
        spent.dedup();
        let why = spender(plan, spent[0], spent.len() - 1);
        out.push(match (holding, advised) {
            (Holding::Held, _) => continue,
            (Holding::Absent, _) => Finding::error(
                "securable.absent",
                format!("{label}: {on} is not there, so {right} cannot be held on it — {why}"),
            ),
            (Holding::Missing, true) => Finding::warning(
                "permission.advised",
                format!("{label}: the {subject} does not hold {right} on {on} — {why}; the statement runs and skips it"),
            ),
            (Holding::Missing, false) => Finding::error(
                "permission.missing",
                format!("{label}: the {subject} lacks {right} on {on} — {why}"),
            ),
        });
    }
    for (demand, at) in &plan.walk.by_creation {
        out.push(Finding::note(
            "permission.held-by-creation",
            format!(
                "{label}: {:?} on {:?} is held because an earlier statement creates it — {}",
                demand.right,
                demand.on,
                spender(plan, Some(*at), 0)
            ),
        ));
    }
    out
}

fn spender(plan: &Plan, first: Spender, more: usize) -> String {
    let first = match first {
        Some(at) => format!(
            "statement {} of {}: {}",
            at + 1,
            plan.heads.len(),
            plan.heads.get(at).map_or("", String::as_str)
        ),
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
