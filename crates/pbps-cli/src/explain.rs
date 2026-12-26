//! `pbps explain` — the reviewer's view of a saved plan (SPEC §14.1).
//!
//! # Who this is for
//!
//! Not the author of the change. The author has the declarations, the diff and
//! the MR. This is for whoever stands at the deployment gate holding
//! `plan.json` and deciding whether to type `--allow destructive`: a DBA, a
//! release manager, an auditor. They may have no checkout, no credentials and no
//! intention of reading T-SQL, and today the first human-facing artifact they
//! meet is effectively `plan.sql`.
//!
//! # Why it needs no connection
//!
//! Everything that decides the answer is already in the file: the changes, their
//! risk classes, the mode, the baseline it was computed against, and the
//! checksum that pins it to the apply. A command that needed credentials would
//! be a command the reviewer cannot run, which puts them back to being briefed
//! second-hand by the person asking for the approval.
//!
//! A target *may* be given, and then one more question can be answered — whether
//! that environment is mid-deployment, which no file can know. It stays optional
//! for the reason above.

use anyhow::Context as _;
use pbps_model::escape::Escaped;
use pbps_model::{PlanMode, PlanOrigin, RiskClass, SavedPlan};

use crate::engine::ReadStep;
use crate::report::{placeholder, shell_arg};

mod rehearsal;
pub use rehearsal::{
    RehearsalDetail, detail as rehearsal_detail, line as rehearsal_line, render as rehearsal_render,
};
mod resolver;
use crate::{db, output, report};

/// What `explain` found, for `--format json`.
///
/// Serialized rather than re-derived by a consumer: the optional UI of ADR-0006
/// renders exactly this, and a UI that recomputed "which risks apply" from the
/// change list would be a second implementation of the gate's own arithmetic.
#[derive(serde::Serialize, schemars::JsonSchema)]
pub struct Explanation {
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub dependencies: pbps_model::dependency::PlannedDependencies,
    /// Database-derived, with or without resolver evidence (#616). This
    /// does not assert that the target or risk approval is ready.
    pub applyable: bool,
    pub dialect: String,
    pub created_at: pbps_model::Text,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub git_sha: Option<pbps_model::Text>,
    pub baseline: pbps_model::Text,
    /// `transactional` or `staged`.
    pub mode: &'static str,
    /// The checksum `apply` will re-compute and refuse a mismatch on.
    pub checksum: String,
    pub change_count: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub type_routines: Vec<pbps_model::TypeRoutine>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub type_routine_approval: Option<String>,
    pub table_count: usize,
    /// Counted apart from tables: `Change::table()` returns a module's own name
    /// for a module change, so folding them together called a one-view plan
    /// "1 table" (ADR-0002 — they are different kinds of object).
    pub module_count: usize,
    /// Roles touched (ADR-0005).
    pub role_count: usize,
    pub risks: Vec<RiskDetail>,
    /// The exact command that approves this plan, `--allow` included — or, for
    /// a preview, the command that produces an applyable plan instead. Which
    /// one it is is [`Explanation::applyable`]. Empty when this build cannot
    /// enforce the plan's resolver evidence at apply, which no new plan changes.
    // That last sentence describes SQL Server evidence before #2144 and no
    // build leaves `approve_with` empty now. It stays because a doc comment is
    // the published envelope schema's description (`schemas/envelope.schema.json`):
    // rewording it is a new schema-set number for a sentence no consumer reads.
    pub approve_with: String,

    /// Set only when the plan path could not be spelled safely for every shell
    /// this line is read in, and `approve_with` therefore carries a
    /// `"<plan path>"` placeholder. The value is the path, verbatim.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plan_path: Option<String>,
    pub probes: Vec<String>,
    /// Whether a probe converts the stored values on a copy rather than
    /// counting them, which the text says (ADR-0021). The JSON names each
    /// check by its description already.
    #[serde(skip)]
    #[schemars(skip)]
    pub poured: bool,
    /// How many foreign keys are asked of the engine on empty shapes of their
    /// two ends. Such a key copies no row and counts none, so the text says
    /// what it is apart from a copy (DEC-3442.14).
    #[serde(skip)]
    #[schemars(skip)]
    pub keys: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub drop_requirements: Vec<String>,
    /// Checks the plan implies but that cannot be asked before it runs — a
    /// predicate over rows the plan itself writes, say. Kept apart from
    /// [`Explanation::probes`]: those are counted against the data before the
    /// first statement, these are left to the engine inside the apply, and a
    /// reviewer shown only the first list would read the second as absent
    /// (#478).
    pub unchecked: Vec<UncheckedDetail>,
    /// Statements the plan will run. Counted, not listed: the SQL is
    /// `plan --sql`'s job, and duplicating it here would invite a reviewer to
    /// read one and approve the other.
    pub statement_count: usize,
    /// Only present when a target was given.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target: Option<TargetState>,
    /// The sealed resolver evidence: present exactly when the plan is
    /// resolved (#1517). An ordinary plan carries no resolver provenance.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolver: Option<resolver::ResolverDetail>,
    /// The sealed rehearsal record (#2379): present when the plan was
    /// rehearsed or the rehearsal was turned off, absent when it was never
    /// asked for. Absence is not "rehearsed".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rehearsal: Option<rehearsal::RehearsalDetail>,
    /// The reviewed assertions that passed against the target while the plan
    /// was computed (#2401), in the order given. Present only if some were
    /// asked for: absence is not "all passed". An observation; apply runs none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub target_assertions: Vec<pbps_model::TargetAssertion>,
}

#[derive(serde::Serialize, schemars::JsonSchema)]
pub struct RiskDetail {
    pub class: &'static str,
    pub why: &'static str,
    pub changes: Vec<String>,
}

#[derive(serde::Serialize, schemars::JsonSchema)]
pub struct UncheckedDetail {
    /// The check, naming the object it is about.
    pub check: String,
    /// Why it cannot be asked before the plan runs.
    pub reason: String,
}

#[derive(serde::Serialize, schemars::JsonSchema)]
pub struct TargetState {
    pub environment: String,
    /// `ready`, `locked`, `mid-deployment`, `uninitialized`, `unreachable`,
    /// `unreadable` (connected, but the ledger could not be read) or
    /// `unconfigured`.
    pub state: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// What the reviewer asked this explanation to be about.
///
/// A target that could not even be resolved is carried rather than propagated,
/// because the file half of the explanation is the whole point of the command:
/// `target_state` already degrades an unreachable database to one line in the
/// report, and an unset `url_env` variable must not do worse than an unplugged
/// network cable.
pub enum Target {
    None,
    Reachable(db::Target),
    /// A bare `--db` connection string, before the plan has said which engine
    /// it was computed for.
    ///
    /// Two states rather than one because the order is forced: `explain` may
    /// run in a directory with no `pbps.yml`, so the driver can only come from
    /// the plan — and the plan is read inside [`cmd_explain`], after the
    /// command line has already been matched. Carrying the string until then is
    /// what keeps this command's promise to a reviewer holding nothing but a
    /// file.
    Connection(String),
    /// An environment that could not be resolved, and the engine it is
    /// configured for where that is known anyway: a readable `pbps.yml` names
    /// the dialect of an environment whose `url_env` is merely unset. Carried
    /// apart from the error, so an incompatible environment is still reported
    /// as one rather than offered in the approval command (DEC-562.1). `None` where
    /// the project, or the environment in it, is unknown.
    Unresolved {
        error: anyhow::Error,
        driver: Option<pbps_db::Driver>,
    },
}

impl From<anyhow::Result<db::Target>> for Target {
    fn from(r: anyhow::Result<db::Target>) -> Self {
        match r {
            Ok(t) => Target::Reachable(t),
            Err(error) => Target::Unresolved {
                error,
                driver: None,
            },
        }
    }
}

/// A target once the plan has said which engine it was computed for.
///
/// Bare strings are resolved here, and a mismatched target loses its connection
/// altogether. The distinction from an unresolved environment also prevents
/// approval guidance from naming an environment known to use the wrong engine.
enum Resolved {
    None,
    Reachable(db::Target),
    Unresolved(anyhow::Error),
    DialectMismatch(anyhow::Error),
}

impl Target {
    /// Binds optional context to the plan's driver before any connection.
    fn resolve(self, driver: pbps_db::Driver) -> Resolved {
        match self {
            Target::None => Resolved::None,
            Target::Connection(c) => Resolved::Reachable(db::target_from_connection(&c, driver)),
            Target::Reachable(t) if t.driver() != driver => mismatch(driver, t.driver()),
            Target::Reachable(t) => Resolved::Reachable(t),
            Target::Unresolved {
                driver: Some(configured),
                ..
            } if configured != driver => mismatch(driver, configured),
            Target::Unresolved { error, .. } => Resolved::Unresolved(error),
        }
    }
}

/// A known target engine that is not the plan's: reported, and never queried
/// or offered for approval.
fn mismatch(plan: pbps_db::Driver, configured: pbps_db::Driver) -> Resolved {
    Resolved::DialectMismatch(anyhow::anyhow!(
        "environment dialect mismatch: the plan requires {plan:?}, but the configured target \
         uses {configured:?}; the environment was not queried"
    ))
}

pub fn cmd_explain(
    path: &std::path::Path,
    target: Target,
    env: Option<&str>,
    json: bool,
) -> anyhow::Result<()> {
    // Read and checked before anything else, and reported through the envelope
    // when JSON was asked for: everything below can fail, and a failure that
    // escaped early left stdout empty — so a consumer got the converter's
    // generic "produced no output" instead of a report naming the bad plan.
    // Unanswerable, not a finding: `explain` was asked what this plan does and
    // could not read it, so it did not answer.
    let plan =
        output::or_unanswerable_at("explain", json, "plan.unreadable", path, read_plan(path))?;
    // The dialect comes from the *plan*, not from a pbps.yml. That is what lets
    // this command run in a directory that has no project at all — the reviewer
    // may have been handed nothing but the file. It is also more honest where a
    // project does exist: a plan computed for one engine must be explained as
    // that engine, not as whatever the local config happens to select.
    // Same envelope as an unreadable plan: this build cannot explain the file,
    // so it did not answer. Without this a plan naming an engine this binary has
    // no dialect for left stdout empty.
    let (driver, dialect) = output::or_unanswerable_at(
        "explain",
        json,
        "plan.unsupported-dialect",
        path,
        dialect_of(&plan),
    )?;
    // Now that the plan has named its engine, a bare `--db` becomes a target.
    let target = target.resolve(driver);
    // A preview must still be reviewable, but execution admission refuses
    // its origin. Keep descriptive validation and count-only observations;
    // this command never needs an executable certificate.
    output::or_unanswerable_at(
        "explain",
        json,
        "plan.inconsistent",
        path,
        pbps_diff::order::validate_saved_plan(&plan, dialect.as_ref()).map_err(anyhow::Error::from),
    )?;

    // The third failure the envelope has to survive, and the least obvious: a
    // plan that reads and deserializes fine can still carry a typed change the
    // emitter refuses (a `create_table` with no columns, say). The reviewer's
    // command must say so rather than print nothing.
    let explanation = output::or_unanswerable(
        "explain",
        json,
        "plan.unexplainable",
        explain(&plan, &dialect, path, &target, env),
    )?;
    let findings = findings(&plan, &explanation);

    if json {
        let report = output::Report::new("explain", findings, Some(&explanation));
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        // The findings are not echoed here. Every one of them is already a
        // section of the rendered explanation — the origin line, the execution
        // line, the risk table, the environment — and repeating them underneath
        // would train the reviewer to skip the bottom of the output, which is
        // where the approval command is.
        print!("{}", render(&plan, &explanation, dialect.as_ref()));
    }
    // Explaining a plan is not a gate. A plan full of destructive changes is
    // exactly what this command exists to describe well, and exiting non-zero on
    // one would make the reviewer's own tool look like a failure in their
    // terminal — the gate is `apply --allow`, which is where it belongs.
    Ok(())
}

/// Reads a plan file, refusing one this binary does not understand.
///
/// The version check is `apply`'s (see `deploy::cmd_apply`), made earlier. A
/// newer plan may carry semantics this build has no idea about, and explaining
/// it would quietly omit them — showing a reviewer an incomplete account of what
/// they are approving, and an approval command for an artifact `apply` will
/// refuse anyway. Better to say which version it is.
fn read_plan(path: &std::path::Path) -> anyhow::Result<SavedPlan> {
    let raw = std::fs::read_to_string(path)
        .with_context(|| format!("cannot read the plan `{}`", path.display()))?;
    let plan = crate::saved_plan::decode(&raw, path)?;
    crate::saved_plan::require_current(plan.version, path)?;
    crate::engine::validate_plan_analysis(&plan)?;
    Ok(plan)
}

/// The dialect this plan was computed for.
///
/// A plan names its own engine (`SavedPlan::dialect`) precisely so a plan
/// computed for one and applied to another is nonsense the file can catch;
/// reading it here is the same check, made earlier and without a connection.
fn dialect_of(
    plan: &SavedPlan,
) -> anyhow::Result<(pbps_db::Driver, crate::emission::SelectedDialect)> {
    // Deserialize the shared name, so another configured dialect must receive
    // an answer in both exhaustive selectors (DECISIONS 417), including here.
    let name: pbps_config::DialectName =
        serde_json::from_value(serde_json::Value::String(plan.dialect.clone())).map_err(|_| {
            anyhow::anyhow!(
                "this plan was computed for `{}`, which this build cannot explain",
                Escaped(&plan.dialect)
            )
        })?;
    Ok((db::driver_for(name), crate::dialect_for(name)))
}

fn explain(
    plan: &SavedPlan,
    selected: &crate::emission::SelectedDialect,
    path: &std::path::Path,
    target: &Resolved,
    env: Option<&str>,
) -> anyhow::Result<Explanation> {
    let dialect = selected.as_ref();
    let cs = &plan.changes;
    let names = pbps_model::plan_names::PlanNames::of(&cs.changes, &plan.ids)?;
    let (table_count, module_count) = report::touched(&names);
    let role_count = report::touched_roles(&names);

    let present = cs.risks();
    let risks: Vec<RiskDetail> = RiskClass::ALL
        .into_iter()
        .filter(|c| present.contains(c))
        .map(|class| RiskDetail {
            class: class.as_str(),
            why: class.why(),
            changes: cs
                .changes
                .iter()
                .filter(|p| p.risks.contains(&class))
                .map(|p| {
                    format!(
                        "{}  {}",
                        Escaped(&p.change.subject()),
                        report::describe_planned(p)
                    )
                })
                .collect(),
        })
        .collect();

    // A path no shell-quoting can carry safely becomes a placeholder, and the
    // literal value is printed on a line of its own where nothing can execute
    // it (see `shell_arg`). Better a command that has to be completed by hand
    // than one that redirects or runs something when it is pasted.
    //
    // `to_str`, not `display()`: on Unix a filename is bytes, and `display()`
    // substitutes U+FFFD for the ones that are not UTF-8. That character is not
    // in `shell_arg`'s bare set and is not one of its refusals either, so the
    // path came back neatly double-quoted — naming a *different* file, usually
    // one that does not exist. `explain` had read the real plan and would then
    // advertise a command that cannot open it. A path this cannot spell is in
    // the same position as one it cannot quote: the placeholder is the honest
    // answer, and the literal line below still shows the reader what was read.
    let literal = path.display().to_string();
    let plan_arg = path
        .to_str()
        .and_then(shell_arg)
        .unwrap_or_else(|| placeholder("plan path"));

    // An offline plan has no approval command, because there is nothing to
    // approve: `apply` refuses a `Preview` structurally, whatever target and
    // whatever `--allow` it is given (§7.3). Printing one anyway would have the
    // report contradict its own first line — which says the plan is a preview —
    // and hand the reviewer something that cannot work.
    let applyable = plan.origin.is_applyable();
    let approve = if applyable {
        // `apply` requires exactly one of --db / --env, so a command printed
        // without one fails the moment it is pasted. The environment's *name*
        // is used when there is one; a --db target contributes only its
        // redacted label, which is not a connection string and must never be
        // printed as if it were, so that case gets the placeholder too.
        let mut approve = format!(
            "pbps apply --env {} --plan {} --checksum {}",
            // A placeholder rather than a value, so it is not `shell_arg`'s
            // to quote — `placeholder` spells it for every shell at once.
            match env.filter(|_| !matches!(target, Resolved::DialectMismatch(_))) {
                Some(name) => shell_arg(name).unwrap_or_else(|| placeholder("environment")),
                None => placeholder("environment"),
            },
            plan_arg,
            plan.wire_fingerprint()
        );
        // The gated classes only: `grant-widen` is listed above for the
        // reviewer and never asked for by `apply` (ADR-0005).
        let gated = cs.gated_risks();
        if !gated.is_empty() {
            approve.push_str(&format!(
                " --allow {}",
                gated
                    .iter()
                    .map(|r| r.as_str())
                    .collect::<Vec<_>>()
                    .join(",")
            ));
        }
        if plan.mode == PlanMode::Staged {
            approve.push_str(" --staged");
        }
        approve
    } else {
        format!(
            "pbps plan --env {} --out {plan_arg}",
            placeholder("environment")
        )
    };

    let mut preflight = dialect.preflight(&names);
    // A conversion the engine judges on a copy carries the counts asked of
    // that copy, and each can refuse the apply on its own: they are listed
    // after it, as checks of their own (ADR-0021). A question only apply can
    // ask may be answered on a copy too, so it is explained with them.
    let is_key = |p: &pbps_dialect::Probe| p.pour.as_ref().is_some_and(|pour| pour.shape);
    let mut keys = preflight.probes.iter().filter(|p| is_key(p)).count();
    let mut poured = preflight
        .probes
        .iter()
        .any(|p| p.pour.is_some() && !is_key(p))
        || !preflight.at_apply.is_empty();
    let mut probes: Vec<String> = preflight
        .probes
        .drain(..)
        .flat_map(|p| {
            // A copy that refuses nothing asks nothing of its own: its counts
            // are the questions, so a key is not listed beside its own copy.
            let own = p.pour.as_ref().is_none_or(|pour| !pour.refusing.is_empty());
            let counts = p.pour.map(|pour| pour.counts).unwrap_or_default();
            // A count asked of a copy describes itself: it is not listed twice.
            let counts = counts.into_iter().map(|c| c.description).filter({
                let first = p.description.clone();
                move |d| !own || *d != first
            });
            own.then_some(p.description).into_iter().chain(counts)
        })
        .chain(preflight.at_apply.drain(..))
        .collect();
    if !plan.type_routines.is_empty() {
        poured = false;
        keys = 0;
        for description in probes.drain(..) {
            preflight.unchecked.push(pbps_dialect::Unchecked {
                description,
                reason: "requires reviewed type routines; checked only during apply (DEC-2181.2)"
                    .to_owned(),
            });
        }
    }
    Ok(Explanation {
        dependencies: plan.dependencies.clone(),
        type_routines: plan.type_routines.clone(),
        type_routine_approval: (!plan.type_routines.is_empty())
            .then(|| crate::pins::TYPE_ROUTINE_APPROVAL.to_owned()),
        applyable,
        dialect: plan.dialect.clone(),
        created_at: plan.created_at.clone(),
        git_sha: plan.git_sha.clone(),
        baseline: plan.baseline.description.clone(),
        mode: match plan.mode {
            PlanMode::Transactional => "transactional",
            PlanMode::Staged => "staged",
        },
        checksum: plan.wire_fingerprint(),
        change_count: cs.changes.len(),
        table_count,
        module_count,
        role_count,
        risks,
        approve_with: approve,
        plan_path: (plan_arg == placeholder("plan path")).then_some(literal),
        probes,
        poured,
        keys,
        drop_requirements: plan
            .changes
            .changes
            .iter()
            .filter_map(|p| p.drop_guard.as_ref())
            .flat_map(crate::report::required_rows)
            .collect(),
        unchecked: preflight
            .unchecked
            .into_iter()
            .map(|u| UncheckedDetail {
                check: u.description,
                reason: u.reason,
            })
            .collect(),
        statement_count: crate::emission::statement_count(&plan.changes, dialect, plan.mode)?,
        target: match target {
            Resolved::None => None,
            Resolved::Reachable(t) => Some(target_state(t)?),
            // Reported, not fatal, and phrased as what it is: the environment
            // was never reached because it was never resolved.
            Resolved::Unresolved(e) | Resolved::DialectMismatch(e) => Some(TargetState {
                environment: env.unwrap_or("the given target").to_owned(),
                state: "unconfigured",
                detail: Some(format!("{e:#}")),
            }),
        },
        resolver: match &plan.analysis {
            pbps_model::resolver::PlanAnalysis::Resolved(evidence) => {
                Some(resolver::detail(evidence))
            }
            pbps_model::resolver::PlanAnalysis::Ordinary => None,
        },
        rehearsal: plan.rehearsal.as_ref().map(rehearsal::detail),
        target_assertions: plan.target_assertions.clone(),
    })
}

/// The one question the file cannot answer.
fn target_state(target: &db::Target) -> anyhow::Result<TargetState> {
    // The lock is read first, and a held one wins. During an ordinary
    // transactional apply the newest ledger entry is a completed snapshot, so
    // `latest` alone reports `ready` — handing the reviewer an approval command
    // while the environment is being changed underneath them, which is the one
    // thing this check exists to prevent.
    // `?`, not `if let Ok(..)`. Discarding the error here would be the same
    // mistake this whole check exists to correct — a lock that could not be read
    // is not an absent lock — and it was made once already, in `doctor`, one
    // commit before this branch was written.
    // The runtime is built here rather than with `?` for the same reason
    // everything below degrades: `explain` always exits 0, so the one step
    // between "a target was given" and "the connection was tried" must not be
    // the one that can take the whole explanation down with it.
    let rt = match db::runtime() {
        Ok(rt) => rt,
        Err(e) => {
            return Ok(TargetState {
                environment: target.label.clone(),
                state: ReadStep::Connect.failed_state(),
                detail: Some(format!("{e:#}")),
            });
        }
    };
    let checked = rt.block_on(async {
        // Its own step, so that nothing asked of a server that answered can be
        // reported as the connection having failed (#1817).
        let mut conn = pbps_db::Conn::connect(target.driver(), target.connection())
            .await
            .map_err(|e| (ReadStep::Connect, e.into()))?;
        let at_ledger = |e: pbps_db::LedgerError| (ReadStep::Ledger, e);
        // The lock first. This used to ask about initialization first, because
        // `lock_holder` selected from `__pbps_lock` unconditionally and a
        // never-initialized database has neither table — so asking it first
        // turned "pbps has never touched this database" into a driver error and
        // then into `unreachable`. `lock_holder` now checks for its own table
        // and answers `None`, which removes that reason and leaves the ordering
        // hiding a real case: `dbo.__pbps_state` dropped by hand while a live
        // lock survives. `explain` labelled that target "uninitialized" and went
        // on printing the approval command, while an apply was in fact running.
        if let Some(lock) = crate::engine::lock_holder(&mut conn)
            .await
            .map_err(|e| at_ledger(e.into()))?
        {
            return Ok(Err(lock));
        }
        if !crate::engine::is_initialized(&mut conn)
            .await
            .map_err(|e| at_ledger(e.into()))?
        {
            return Err(at_ledger(pbps_db::LedgerError::NotInitialized));
        }
        crate::engine::latest(&mut conn)
            .await
            .map(Ok)
            .map_err(at_ledger)
    });
    Ok(target_from_read(&target.label, checked))
}

/// What the read of a target says, as the report words it.
///
/// Separate from the read so that a test can hand it a failure at either step.
fn target_from_read(
    label: &str,
    checked: Result<
        Result<Option<pbps_db::LedgerEntry>, pbps_db::LockInfo>,
        (ReadStep, pbps_db::LedgerError),
    >,
) -> TargetState {
    let label = label.to_owned();
    let (step, checked) = match checked {
        Ok(Err(lock)) => {
            return TargetState {
                environment: label,
                state: "locked",
                detail: Some(format!(
                    "an apply is running (held by {} since {}), so this environment is \
                     changing right now",
                    lock.locked_by, lock.locked_at
                )),
            };
        }
        Ok(Ok(entry)) => (ReadStep::Ledger, Ok(entry)),
        Err((step, e)) => (step, Err(e)),
    };
    match checked {
        Ok(Some(entry)) if entry.snapshot.staged.is_some() => {
            let progress = entry.snapshot.staged.as_ref().expect("just matched");
            TargetState {
                environment: label,
                state: "mid-deployment",
                detail: Some(format!(
                    "a staged apply stopped after {} of {} statement(s); finish it with \
                     `--staged --resume` before anything else is applied",
                    progress.completed, progress.total
                )),
            }
        }
        Ok(Some(_)) => TargetState {
            environment: label,
            state: "ready",
            detail: None,
        },
        Ok(None) => TargetState {
            environment: label,
            state: "uninitialized",
            detail: Some("this environment has a ledger but no entries".to_owned()),
        },
        // A database pbps has never touched is reachable, and saying otherwise
        // would send the reviewer to look at the network while the server sits
        // there answering. `latest` distinguishes "no ledger at all" from "a
        // ledger with no entries" precisely so callers can, and this one has to
        // — `uninitialized` is one of the states this report advertises.
        Err(pbps_db::LedgerError::NotInitialized) => TargetState {
            environment: label,
            state: "uninitialized",
            detail: Some("pbps has recorded no state in this database yet".to_owned()),
        },
        // Reported, not fatal: the file half of the explanation is the whole
        // point of the command and must survive a reviewer who has read access
        // to nothing. The step names the state, so a ledger that cannot be read
        // after the server answered is not called a connection failure (#1817).
        Err(e) => TargetState {
            environment: label,
            state: step.failed_state(),
            detail: Some(format!("{e}")),
        },
    }
}

fn findings(plan: &SavedPlan, e: &Explanation) -> Vec<output::Finding> {
    let mut out = Vec::new();
    if plan.origin == PlanOrigin::Preview {
        out.push(output::Finding::warning(
            "plan.preview",
            "this plan was computed offline; `apply` will refuse it. Only `pbps plan --db` \
             produces an applyable plan",
        ));
    }
    if plan.mode == PlanMode::Staged {
        out.push(output::Finding::warning(
            "plan.staged",
            "this plan runs outside a transaction, one statement at a time. A failure part-way \
             leaves the earlier statements applied and the environment mid-deployment",
        ));
    }
    for r in &e.risks {
        out.push(output::Finding::warning(
            "plan.risk",
            format!("{}: {} ({} change(s))", r.class, r.why, r.changes.len()),
        ));
    }
    // The analyzers' findings the plan carries (ADR-0008), under their own
    // ids: a reviewer reading the envelope sees what `plan` saw.
    for p in &plan.changes.changes {
        for f in &p.findings {
            out.push(crate::policy_finding(f));
        }
    }
    if let Some(t) = &e.target
        && t.state != "ready"
    {
        out.push(output::Finding::warning(
            "target.not-ready",
            match &t.detail {
                Some(d) => format!("{}: {} — {d}", t.environment, t.state),
                None => format!("{}: {}", t.environment, t.state),
            },
        ));
    }
    out
}

/// The reviewer's text report.
///
/// Prose is rendered at its producer (DEC-2084.1). Structured identity values
/// are escaped here, once, when placed beside that prose.
fn render(plan: &SavedPlan, e: &Explanation, dialect: &dyn pbps_dialect::Dialect) -> String {
    let mut out = String::from("Plan\n");
    out.push_str(&crate::dependencies::render(&plan.dependencies));
    out.push_str(&crate::pins::reviewed_sources(&plan.type_routines));
    out.push_str(&format!(
        "  origin      {}\n",
        match plan.origin {
            PlanOrigin::Database => "computed against the target environment — applyable",
            PlanOrigin::ResolvedDatabase =>
                "computed against the target with sealed resolver evidence — applyable",
            PlanOrigin::Preview => "computed offline — a preview; `apply` will refuse it",
        }
    ));
    if let Some(detail) = &e.resolver {
        out.push_str(&format!("  resolver    {}\n", resolver::line(detail)));
    }
    if let Some(detail) = &e.rehearsal {
        out.push_str(&format!("  rehearsal   {}\n", rehearsal::line(detail)));
    }
    if !e.target_assertions.is_empty() {
        out.push_str(&format!(
            "  assertions  {} passed against the target while planning; not run again at apply\n",
            e.target_assertions.len()
        ));
    }
    out.push_str(&format!("  dialect     {}\n", Escaped(&e.dialect)));
    out.push_str(&format!("  created     {}\n", e.created_at.shown()));
    if let Some(sha) = &e.git_sha {
        out.push_str(&format!("  git sha     {}\n", sha.shown()));
    }
    out.push_str(&format!("  baseline    {}\n", e.baseline.shown()));
    out.push_str(&format!(
        "  execution   {}\n",
        match plan.mode {
            PlanMode::Transactional =>
                "one transaction, all or nothing: a failure rolls the whole plan back",
            PlanMode::Staged =>
                "staged: outside a transaction, one statement at a time, each recorded",
        }
    ));
    // Printed because it is the thing that makes the approval mean something: it
    // is what `apply` recomputes, and a plan edited after this review no longer
    // matches it.
    out.push_str(&format!("  checksum    {}\n", e.checksum));
    if !plan.data.is_empty() {
        // The rows this plan leaves under management. Listed because it is
        // what the state recorded after the apply will cover — and a table
        // that appears here for the first time is one whose rows the
        // declarations are taking over.
        out.push_str(&format!(
            "  rows        {} table(s) under reference-data management afterwards: {}\n",
            plan.data.len(),
            plan.data
                .iter()
                .map(|(t, s)| format!("{} ({})", t.shown(), s.mode))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }

    out.push_str(&format!(
        "\nWhat it changes\n  {} change(s) across {}, {} statement(s).\n",
        e.change_count,
        report::objects(e.table_count, e.module_count, e.role_count),
        e.statement_count
    ));
    out.push_str(&report::changes_for(&plan.changes, dialect));

    if e.risks.is_empty() {
        out.push_str(
            "\nWhy it needs approval\n  No risk class applies; this plan needs no --allow.\n",
        );
    } else {
        out.push_str("\nWhy it needs approval\n");
        for r in &e.risks {
            out.push_str(&format!("  {:<12} {}\n", r.class, r.why));
            for c in &r.changes {
                out.push_str(&format!("               {}\n", c));
            }
        }
    }

    if !e.drop_requirements.is_empty() {
        out.push_str("\nRow requirements checked under the drop lock\n");
        for requirement in &e.drop_requirements {
            out.push_str(&format!("  - {requirement}\n"));
        }
    }
    out.push_str("\nChecks that run before the first statement\n");
    if e.probes.is_empty() && e.unchecked.is_empty() {
        // Not "everything is fine": a plan with nothing to probe is the ordinary
        // case, and phrasing it as reassurance would make the reviewer read a
        // silence as a clearance.
        if e.drop_requirements.is_empty() {
            out.push_str(
                "  None: no change in this plan has a hazard that today's data can answer.\n",
            );
        } else {
            out.push_str(
                "  No separate pre-flight probes; row requirements run under the drop lock.\n",
            );
        }
    } else if e.probes.is_empty() {
        out.push_str("  None can run: each check this plan implies is listed below.\n");
    } else {
        for p in &e.probes {
            out.push_str(&format!("  - {}\n", p));
        }
        // A conversion asked of the engine is not counted (ADR-0021): it
        // stops at the first value refused, with its SQLSTATE and no count.
        // Only a plan that has one is told so; SQL Server's probes count.
        let others = e.probes.len() > e.keys;
        out.push_str(if !others {
            ""
        } else if e.poured {
            "  Each counts the rows that would break, or, for a conversion, converts the stored\n  \
             values on a copy that is rolled back. A question about values an earlier step\n  \
             changes is counted on such a copy. A non-zero count, or a value the engine\n  \
             refuses, stops the apply before the first statement runs.\n"
        } else {
            "  Each counts the rows that would break. A non-zero count stops the apply before\n  \
             the first statement runs.\n"
        });
        if e.keys > 0 {
            out.push_str(if others {
                "  The columns of a new foreign key count nothing: they are asked of the engine on\n  \
                 empty shapes of its two ends that are rolled back, and a key the engine refuses\n  \
                 stops the apply before the first statement runs.\n"
            } else {
                "  The columns of a new foreign key are asked of the engine on empty shapes of its\n  \
                 two ends that are rolled back, with no row copied; a key the engine refuses stops\n  \
                 the apply before the first statement runs.\n"
            });
        }
    }
    if !e.unchecked.is_empty() {
        // Named as a gap, not folded into the list above: these were never
        // asked, and apply says so as it runs. A reviewer who met them first
        // in apply's warnings approved without seeing them (#478).
        out.push_str("\nChecks that cannot run before the plan\n");
        for u in &e.unchecked {
            out.push_str(&format!("  - {}: {}\n", u.check, u.reason));
        }
        out.push_str(
            "  Nothing counts these rows beforehand. The engine enforces each one when the\n  \
             apply reaches it, and a violation fails the apply at that statement.\n",
        );
    }

    if let Some(detail) = &e.resolver {
        out.push_str(&resolver::render(detail, &plan.changes));
    }
    if let Some(detail) = &e.rehearsal {
        out.push_str(&rehearsal::render(detail));
    }
    if !e.target_assertions.is_empty() {
        out.push_str("\nTarget assertions\n");
        for a in &e.target_assertions {
            out.push_str(&format!(
                "  {}  {}  sha256 {}\n",
                a.outcome.as_str(),
                a.path.shown(),
                Escaped(&a.sha256)
            ));
        }
        out.push_str(
            "  Each ran read-only against the target while this plan was computed and returned\n  \
             no rows. Nothing user-supplied runs at apply, so a row added after `plan` is not\n  \
             caught there. A changed file has another hash: plan again to see it.\n",
        );
    }

    out.push_str("\nThe environment\n");
    match &e.target {
        None => out.push_str(
            "  Not checked: no --db or --env was given. Whether the target is mid-deployment is\n  \
             the one question this file cannot answer; `pbps status` answers it.\n",
        ),
        Some(t) => {
            out.push_str(&format!("  {:<12} {}\n", t.environment, t.state));
            if let Some(d) = &t.detail {
                out.push_str(&format!("               {d}\n"));
            }
        }
    }

    if e.approve_with.is_empty() {
        out.push_str("\nThis plan cannot be applied by this build; there is no command to approve it with.\n");
    } else {
        out.push_str(&format!(
            "\n{}\n  {}\n",
            if e.applyable {
                "To approve and run it:"
            } else {
                "This plan cannot be applied. To produce one that can:"
            },
            e.approve_with
        ));
    }
    if let Some(literal) = &e.plan_path {
        out.push_str(&format!(
            "\n  {} is:\n    {literal}\n  \
             Quote it the way your own shell needs — it contains characters that no\n  \
             single spelling is safe for in POSIX shells, PowerShell and cmd alike.\n",
            placeholder("plan path")
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only the connection step is `unreachable`: a ledger read that fails
    /// after the server answered is `unreadable`, and an absent ledger is still
    /// the ordinary `uninitialized` (#1817). The detail carries the cause.
    #[test]
    fn a_target_whose_ledger_cannot_be_read_is_not_unreachable() {
        let state = |step, e: pbps_db::LedgerError| {
            let t = target_from_read("prod", Err((step, e)));
            (t.state, t.detail.unwrap_or_default())
        };
        let bad = || pbps_db::LedgerError::BadEntry {
            id: 4,
            message: "expected value at line 1".to_owned(),
        };
        let (s, detail) = state(ReadStep::Ledger, bad());
        assert_eq!(s, "unreadable");
        assert_eq!(
            detail,
            "ledger entry #4 is unreadable: expected value at line 1"
        );

        let denied = pbps_db::DbError::Driver {
            diagnostic: None,
            message: "permission denied for table __pbps_state".to_owned(),
            code: Some("42501".to_owned()),
        };
        let (s, detail) = state(ReadStep::Ledger, denied.into());
        assert_eq!(s, "unreadable");
        assert!(
            detail.contains("permission denied for table __pbps_state"),
            "{detail}"
        );

        // Negatives: a connection failure stays `unreachable`, and a missing
        // ledger stays `uninitialized` whichever step reported it.
        let (s, _) = state(ReadStep::Connect, bad());
        assert_eq!(s, "unreachable");
        let (s, _) = state(ReadStep::Ledger, pbps_db::LedgerError::NotInitialized);
        assert_eq!(s, "uninitialized");
        assert_eq!(
            target_from_read("prod", Ok(Ok(None))).state,
            "uninitialized"
        );
    }

    #[test]
    fn only_a_value_a_shell_would_reinterpret_is_quoted() {
        assert_eq!(shell_arg("plan.json").unwrap(), "plan.json");
        assert_eq!(
            shell_arg("/tmp/plans/plan.json").unwrap(),
            "/tmp/plans/plan.json"
        );
        assert_eq!(
            shell_arg("/tmp/release plans/plan.json").unwrap(),
            "\"/tmp/release plans/plan.json\""
        );
    }

    /// Windows short paths are full of `~`, which means home-directory
    /// expansion only at the *start* of a word. Treating it as unsafe outright
    /// would quote the ordinary case on a whole platform — which is exactly how
    /// this was found, by the Windows job.
    #[test]
    fn a_tilde_is_special_only_at_the_front() {
        assert_eq!(
            shell_arg("~/plans/plan.json").unwrap(),
            "\"~/plans/plan.json\""
        );
        assert_eq!(shell_arg("a~b.json").unwrap(), "a~b.json");
    }

    /// The correction to the fix above. Letting `\` through bare stopped
    /// Windows paths being quoted, which had the direction backwards: bare is
    /// the one form a POSIX shell reads the backslashes in, so
    /// `C:\Users\RUNNER~1\plan.json` pasted there arrives as
    /// `C:UsersRUNNER~1plan.json` — quietly a different, and usually absent,
    /// file.
    #[test]
    fn a_windows_path_is_quoted_rather_than_left_for_a_posix_shell_to_eat() {
        assert_eq!(
            shell_arg("C:\\Users\\RUNNER~1\\AppData\\Local\\Temp\\plan.json").unwrap(),
            "\"C:\\Users\\RUNNER~1\\AppData\\Local\\Temp\\plan.json\""
        );
        // A doubled backslash collapses to one inside POSIX double quotes, so
        // quoting cannot carry it either and there is nothing left to try.
        assert_eq!(shell_arg("\\\\server\\share\\plan.json"), None);
        // And a trailing one would escape the closing quote.
        assert_eq!(shell_arg("C:\\plans\\"), None);
    }

    /// A value beginning `-` cannot be carried in that position at all, so
    /// quoting is not an option and the placeholder is the only honest answer.
    /// Measured rather than assumed: `pbps explain --plan -plan.json` answers
    /// "unexpected argument '-p' found", and the shell strips quotes before
    /// clap sees the value, so `"-plan.json"` fares no better.
    ///
    /// `--plan=-plan.json` does work, and emitting every option in that form
    /// would carry these values. Not taken: it changes the shape of every
    /// advertised command, and every test that reads one, to buy an environment
    /// name or plan path that begins with a hyphen.
    #[test]
    fn a_leading_hyphen_is_refused_because_no_quoting_can_carry_it() {
        assert_eq!(shell_arg("-prod"), None);
        assert_eq!(shell_arg("-plan.json"), None);
        assert_eq!(shell_arg("--env"), None);
        // Only at the front: a hyphen anywhere else is an ordinary character,
        // and `blue-green` is a perfectly good environment name.
        assert_eq!(shell_arg("blue-green").unwrap(), "blue-green");
        assert_eq!(shell_arg("/tmp/a-b.json").unwrap(), "/tmp/a-b.json");
    }

    /// `@` is `~`'s shape one shell further out: in PowerShell a token
    /// *beginning* `@` in argument position is splatting, so `@args` emitted
    /// bare would be replaced by the current argument array rather than passed
    /// as the string it is. Quoting makes PowerShell read it literally, so
    /// unlike a leading hyphen this one is quoted rather than refused.
    #[test]
    fn a_leading_at_is_quoted_because_powershell_would_splat_it() {
        assert_eq!(shell_arg("@args").unwrap(), "\"@args\"");
        assert_eq!(shell_arg("@prod").unwrap(), "\"@prod\"");
        // Away from the front it means nothing anywhere, and this is an
        // ordinary environment name.
        assert_eq!(shell_arg("deploy@prod").unwrap(), "deploy@prod");
    }

    /// `!` is inert in a default `cmd` and expands *inside double quotes* under
    /// `setlocal enabledelayedexpansion`. Whether that is on is not knowable
    /// from here, so the safe reading is that it might be — a path or
    /// environment name carrying `!NAME!` would otherwise become a different
    /// value on the one shell where it is hardest to notice.
    #[test]
    fn a_delayed_expansion_mark_is_refused_rather_than_quoted() {
        assert_eq!(shell_arg("prod!PBPS_ENV!"), None);
        assert_eq!(shell_arg("/tmp/plans/a!b.json"), None);
        // The ordinary case is untouched.
        assert_eq!(
            shell_arg("/tmp/plans/ab.json").unwrap(),
            "/tmp/plans/ab.json"
        );
    }

    /// The cases no spelling covers. POSIX single quotes would make `$` and a
    /// backtick literal but **`cmd` does not treat `'` as quoting at all**, so
    /// `&`, `|`, `<` and `>` stay live inside them — an earlier version of this
    /// function used single quotes here and claimed it failed safe in `cmd`,
    /// which it did not. `None` means the caller prints the path on a line of
    /// its own instead, where nothing can execute it.
    #[test]
    fn a_value_no_shell_spelling_can_carry_is_refused_rather_than_guessed() {
        for value in [
            "/tmp/a&b/plan.json",
            "/tmp/a|b/plan.json",
            "/tmp/a<b/plan.json",
            "/tmp/a>b/plan.json",
            "C:\\plans\\a&b.json",
            "/tmp/$HOME/plan.json",
            "/tmp/$(id)/plan.json",
            "/tmp/`id`/plan.json",
            "/tmp/50%/plan.json",
            "/tmp/a^b/plan.json",
            "C:\\release plans\\",
        ] {
            assert!(
                shell_arg(value).is_none(),
                "{value} has no safe spelling and must not be guessed at"
            );
        }
    }

    /// The negative case: an empty value must not vanish into the command line
    /// as though the argument had not been given.
    #[test]
    fn an_empty_value_is_not_silently_dropped() {
        assert_eq!(shell_arg("").unwrap(), "\"\"");
    }
    #[test]
    fn explain_refuses_downgraded_required_analysis_before_showing_approval() {
        let path =
            std::env::temp_dir().join(format!("pbps614-explain-{}.json", rand::random::<u64>()));
        let mut plan = SavedPlan::new(
            pbps_model::PlanOrigin::Database,
            "postgres",
            "fixture",
            pbps_model::PlanBaseline {
                time_zone: None,
                description: "fixture".into(),
                checksum: "00".repeat(32),
                database_collation: None,
            },
            pbps_model::ChangeSet::default(),
            pbps_model::IdsFile::default(),
        );
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .unwrap();
        use std::io::Write;
        file.write_all(serde_json::to_string(&plan).unwrap().as_bytes())
            .unwrap();
        assert!(read_plan(&path).is_ok());
        plan.origin = pbps_model::PlanOrigin::ResolvedDatabase;
        std::fs::write(&path, serde_json::to_vec(&plan).unwrap()).unwrap();
        let result = read_plan(&path);
        std::fs::remove_file(path).unwrap();
        assert!(result.is_err());
    }

    /// A `NOT NULL` counted on a copy is both the probe and its only count
    /// (ADR-0021), and is one check to a reader.
    /// A check whose read set only apply can ask for is one check to a reader,
    /// and may be answered on a copy.
    #[test]
    fn a_check_left_to_apply_is_listed_once() {
        use pbps_model::{Change, ColumnChange, ConstraintChange, PlannedChange, Uid, UidKind};
        let table: pbps_model::TableName = "app.t".parse().unwrap();
        let uid = Uid::derived(UidKind::Column, "v", 0);
        let ty = |t: &str| t.parse::<pbps_model::ColumnType>().unwrap();
        let changes = [
            Change::Column(ColumnChange::AlterColumnType {
                uid: uid.clone(),
                column: table.column("v"),
                from: ty("bigint"),
                to: ty("integer"),
                from_nullable: true,
                to_nullable: true,
                from_collation: None,
                to_collation: None,
                through_external_partitions: false,
                using: None,
            }),
            Change::Constraint(ConstraintChange::AddCheck {
                table: table.clone(),
                name: "t_v_check".into(),
                constraint: pbps_model::CheckConstraint {
                    expression: "v > 0".into(),
                },
            }),
        ];
        let mut ids = pbps_model::IdsFile::default();
        ids.tables
            .insert(Uid::derived(UidKind::Table, "t", 0), table.clone());
        ids.columns.insert(uid, table.column("v"));
        let plan = SavedPlan::new(
            pbps_model::PlanOrigin::Database,
            "postgres",
            "fixture",
            pbps_model::PlanBaseline {
                time_zone: None,
                description: "fixture".into(),
                checksum: "00".repeat(32),
                database_collation: None,
            },
            pbps_model::ChangeSet {
                changes: changes.into_iter().map(PlannedChange::new).collect(),
            },
            ids,
        );
        let selected = crate::emission::SelectedDialect::Postgres(pbps_pg::Postgres::new());
        let path = std::path::Path::new("plan.json");
        let e = explain(&plan, &selected, path, &Resolved::None, None).unwrap();
        assert!(e.poured);
        let listed = |start: &str| e.probes.iter().filter(|p| p.starts_with(start)).count();
        assert_eq!(
            listed("rows that violate the new check t_v_check"),
            1,
            "{:?}",
            e.probes
        );
    }

    #[test]
    fn a_question_asked_of_a_copy_is_listed_once() {
        use pbps_model::{Change, ColumnChange, PlannedChange, Uid, UidKind};
        let table: pbps_model::TableName = "app.t".parse().unwrap();
        let uid = Uid::derived(UidKind::Column, "v", 0);
        let ty = |t: &str| t.parse::<pbps_model::ColumnType>().unwrap();
        let changes = [
            ColumnChange::AlterColumnType {
                uid: uid.clone(),
                column: table.column("v"),
                from: ty("bigint"),
                to: ty("integer"),
                from_nullable: true,
                to_nullable: true,
                from_collation: None,
                to_collation: None,
                through_external_partitions: false,
                using: None,
            },
            ColumnChange::AlterColumnNullability {
                uid: uid.clone(),
                column: table.column("v"),
                ty: ty("integer"),
                to_nullable: false,
                through_external_partitions: false,
                collation: None,
            },
        ];
        let mut ids = pbps_model::IdsFile::default();
        ids.tables
            .insert(Uid::derived(UidKind::Table, "t", 0), table.clone());
        ids.columns.insert(uid, table.column("v"));
        let plan = SavedPlan::new(
            pbps_model::PlanOrigin::Database,
            "postgres",
            "fixture",
            pbps_model::PlanBaseline {
                time_zone: None,
                description: "fixture".into(),
                checksum: "00".repeat(32),
                database_collation: None,
            },
            pbps_model::ChangeSet {
                changes: changes
                    .into_iter()
                    .map(|c| PlannedChange::new(Change::Column(c)))
                    .collect(),
            },
            ids,
        );
        let selected = crate::emission::SelectedDialect::Postgres(pbps_pg::Postgres::new());
        let path = std::path::Path::new("plan.json");
        let e = explain(&plan, &selected, path, &Resolved::None, None).unwrap();
        assert!(e.poured);
        let listed = |start: &str| e.probes.iter().filter(|p| p.starts_with(start)).count();
        assert_eq!(listed("existing NULLs in app.t.v,"), 1, "{:?}", e.probes);
        assert_eq!(listed("the conversion"), 1, "{:?}", e.probes);
    }

    #[test]
    fn a_key_on_a_copy_is_listed_once_and_not_called_a_conversion() {
        use pbps_model::{Change, ColumnChange, ConstraintChange, PlannedChange, Uid, UidKind};
        let table: pbps_model::TableName = "app.t".parse().unwrap();
        let uid = Uid::derived(UidKind::Column, "v", 0);
        let ty = |t: &str| t.parse::<pbps_model::ColumnType>().unwrap();
        let retype = Change::Column(ColumnChange::AlterColumnType {
            uid: uid.clone(),
            column: table.column("v"),
            from: ty("bigint"),
            to: ty("integer"),
            from_nullable: true,
            to_nullable: true,
            from_collation: None,
            to_collation: None,
            through_external_partitions: false,
            using: None,
        });
        let unique = Change::Constraint(ConstraintChange::AddUnique {
            table: table.clone(),
            name: "uq".into(),
            constraint: pbps_model::UniqueConstraint {
                columns: vec!["v".into()],
                storage_parameters: Default::default(),
                filegroup: None,
            },
            clustered: false,
        });
        let mut ids = pbps_model::IdsFile::default();
        ids.tables
            .insert(Uid::derived(UidKind::Table, "t", 0), table.clone());
        ids.columns.insert(uid, table.column("v"));
        let explained = |changes: Vec<Change>| {
            let plan = SavedPlan::new(
                pbps_model::PlanOrigin::Database,
                "postgres",
                "fixture",
                pbps_model::PlanBaseline {
                    time_zone: None,
                    description: "fixture".into(),
                    checksum: "00".repeat(32),
                    database_collation: None,
                },
                pbps_model::ChangeSet {
                    changes: changes.into_iter().map(PlannedChange::new).collect(),
                },
                ids.clone(),
            );
            let selected = crate::emission::SelectedDialect::Postgres(pbps_pg::Postgres::new());
            let path = std::path::Path::new("plan.json");
            explain(&plan, &selected, path, &Resolved::None, None).unwrap()
        };
        const KEY: &str = "rows that would collide under the new unique constraint uq";
        let e = explained(vec![retype, unique.clone()]);
        assert!(e.poured);
        let about: Vec<&String> = e.probes.iter().filter(|p| p.contains("uq")).collect();
        assert_eq!(about, [KEY], "{:?}", e.probes);
        // Negative: the same key with nothing converted before it copies
        // nothing.
        let alone = explained(vec![unique]);
        assert!(!alone.poured);
        assert_eq!(alone.probes, [KEY]);
    }

    /// A key asked of empty shapes is not a copy of the rows and counts none:
    /// the report says what it is, and keeps the copy sentence for plans that
    /// convert (DEC-3442.14).
    #[test]
    fn a_key_check_is_explained_as_a_key_and_not_as_a_copy() {
        use pbps_model::{Change, ColumnChange, ConstraintChange, PlannedChange, Uid, UidKind};
        let table: pbps_model::TableName = "app.t".parse().unwrap();
        let uid = Uid::derived(UidKind::Column, "v", 0);
        let ty = |t: &str| t.parse::<pbps_model::ColumnType>().unwrap();
        let retype = Change::Column(ColumnChange::AlterColumnType {
            uid: uid.clone(),
            column: table.column("v"),
            from: ty("bigint"),
            to: ty("integer"),
            from_nullable: true,
            to_nullable: true,
            from_collation: None,
            to_collation: None,
            through_external_partitions: false,
            using: None,
        });
        let key = Change::Constraint(ConstraintChange::AddForeignKey {
            table: table.clone(),
            name: "fk".into(),
            constraint: Box::new(pbps_model::ForeignKey {
                columns: vec!["r".into()],
                references_table: "app.p".parse().unwrap(),
                references_columns: vec!["id".into()],
                on_delete: Default::default(),
                on_update: Default::default(),
            }),
        });
        let mut ids = pbps_model::IdsFile::default();
        ids.tables
            .insert(Uid::derived(UidKind::Table, "t", 0), table.clone());
        ids.columns.insert(uid, table.column("v"));
        let report = |changes: Vec<Change>| {
            let plan = SavedPlan::new(
                pbps_model::PlanOrigin::Database,
                "postgres",
                "fixture",
                pbps_model::PlanBaseline {
                    time_zone: None,
                    description: "fixture".into(),
                    checksum: "00".repeat(32),
                    database_collation: None,
                },
                pbps_model::ChangeSet {
                    changes: changes.into_iter().map(PlannedChange::new).collect(),
                },
                ids.clone(),
            );
            let selected = crate::emission::SelectedDialect::Postgres(pbps_pg::Postgres::new());
            let path = std::path::Path::new("plan.json");
            let e = explain(&plan, &selected, path, &Resolved::None, None).unwrap();
            let text = render(&plan, &e, &pbps_pg::Postgres::new());
            (e, text)
        };
        const COPY: &str = "converts the stored\n  values on a copy that is rolled back";
        const SHAPES: &str = "empty shapes";
        // A key alone: no copy is spoken of, and the key is said to be asked of shapes.
        let (mut e, text) = report(vec![key.clone()]);
        assert!(!e.poured && e.keys == 1, "{:?}", e.probes);
        assert!(text.contains(SHAPES) && !text.contains(COPY), "{text}");
        assert!(
            text.contains("stops the apply before the first statement"),
            "{text}"
        );
        // Only the key check listed: nothing is said to be counted.
        e.probes
            .retain(|p| p.contains("columns of the new foreign key"));
        assert_eq!(e.probes.len(), 1, "{:?}", e.probes);
        let alone = render(
            &SavedPlan::new(
                pbps_model::PlanOrigin::Database,
                "postgres",
                "fixture",
                pbps_model::PlanBaseline {
                    time_zone: None,
                    description: "fixture".into(),
                    checksum: "00".repeat(32),
                    database_collation: None,
                },
                pbps_model::ChangeSet {
                    changes: vec![PlannedChange::new(key.clone())],
                },
                ids.clone(),
            ),
            &e,
            &pbps_pg::Postgres::new(),
        );
        assert!(
            alone.contains(SHAPES) && !alone.contains("Each counts"),
            "{alone}"
        );
        // A conversion and a key: both sentences.
        let (e, text) = report(vec![retype.clone(), key]);
        assert!(e.poured && e.keys == 1);
        assert!(text.contains(COPY) && text.contains(SHAPES), "{text}");
        // Negative: a conversion with no key keeps its text, and says nothing of keys.
        let (e, text) = report(vec![retype]);
        assert!(e.poured && e.keys == 0);
        assert!(text.contains(COPY) && !text.contains(SHAPES), "{text}");
    }
}
