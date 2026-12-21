//! Running a plan's probes and statements, and vetting extension changes
//! around them.

use super::*;
use crate::engine::ApplySession as _;
use crate::engine::apply_session::Execution;
use crate::engine::features::{Features, conversions, table_expressions, type_pin_replay};

// The extension statement and pin gates already use PostgreSQL's provider.
type PostgresExtensions = <pbps_pg::Postgres as Features>::Extensions;

/// What this plan implies about the data, asked of the engine (SPEC §7.5).
///
/// **Pins its own session**, and does not take the caller's word for it. A
/// probe reads a rendering, parses a plan literal and parses the operator's own
/// declared expression, and all three are decided by settings the framing pins
/// — which used to be established only *after* this ran (DECISIONS 415). A
/// second `SET` batch costs nothing; a probe answered under the wrong settings
/// refuses a plan this engine takes.
/// `partitions` is the relation as the database stands before the plan: the
/// read whose checksum matched the plan's baseline (DEC-1699.1).
#[cfg(test)]
pub(super) async fn run_probes(
    conn: &mut Conn,
    dialect: &dyn pbps_dialect::Dialect,
    names: &pbps_model::plan_names::PlanNames<'_>,
    partitions: &pbps_model::Partitions,
    sources: Option<pbps_model::operation::Snapshot<'_>>,
    approved: Option<&crate::pins::Approved<'_>>,
) -> anyhow::Result<()> {
    run_probes_observed(
        conn,
        &pbps_dialect::routines::RoutineAdmission::default(),
        dialect,
        names,
        partitions,
        sources,
        approved,
        None,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn run_probes_observed(
    conn: &mut Conn,
    admission: &pbps_dialect::routines::RoutineAdmission,
    dialect: &dyn pbps_dialect::Dialect,
    names: &pbps_model::plan_names::PlanNames<'_>,
    partitions: &pbps_model::Partitions,
    sources: Option<pbps_model::operation::Snapshot<'_>>,
    approved: Option<&crate::pins::Approved<'_>>,
    progress: Option<&services::Progress>,
) -> anyhow::Result<()> {
    pin_session(conn, dialect).await?;
    // A recorded conversion's expression is judged before any probe evaluates
    // it: the probe would run non-built-in code as the deployer, unvetted.
    let mark = admission.mark();
    let selected = crate::engine::apply_session::selected(conn.driver());
    let immutable = pbps_cli::with_plan_dialect!(&selected, |session| {
        conversions::vet(session, conn, admission, names.changes()).await?
    });
    for (index, step) in names.changes().iter().enumerate() {
        let Some(guard) = &step.drop_guard else {
            continue;
        };
        // The UID survives renames and address reuse. Never fall back to an
        // address when the target has no stored evidence for this identity.
        let table = names
            .table_at(&guard.table_uid, pbps_model::plan_names::At::Start)
            .ok_or_else(|| {
                anyhow::anyhow!("the requirement's table identity has no stored target")
            })?;
        for requirement in guard.requirements.values() {
            let columns = pbps_cli::with_plan_dialect!(&selected, |session| {
                session
                    .requirement(conn, admission, table, &requirement.predicate)
                    .await?
            });
            pbps_diff::drop_requirements::check_columns(guard, index, names, &columns)
                .map_err(anyhow::Error::msg)?;
        }
    }
    // The expressions the plan gives a table are evaluated by the probes too, so
    // they are judged first. One that is not admitted yet, or cannot be bound
    // before the plan creates what it uses, is left to the check just before its
    // statement, and every probe of the plan is skipped with it, not run
    // unjudged.
    let table_unjudged = pbps_cli::with_plan_dialect!(&selected, |session| {
        table_expressions::table_sites(session, conn, admission, names.changes()).await
    });
    // Two notices, because the two skips end differently. An unjudged
    // expression can be met at apply, after the approval: nothing runs the
    // skipped probes later. A reliance on the review alone is met only at plan
    // time: no probe evaluates the expression before the human has read the
    // source, and apply runs the probes after the approval (DEC-2563.2).
    let skipped = if table_unjudged {
        Some(
            "Pre-flight: no data probe ran, because an expression cannot be judged yet: it cannot be bound yet, or it calls a routine that is not admitted yet. The probes are skipped, not deferred: only the expression is judged, just before its statement, and the rest is left to the checks the engine and the statements themselves make during the apply.",
        )
    } else if admission.relied_since(mark) {
        Some(
            "Pre-flight: the probes are unchecked until source review, because an expression, conversion or requirement calls a routine that only `pin_type_routines` admits; apply runs them after the approval.",
        )
    } else {
        None
    };
    if let Some(message) = skipped {
        services::notice(progress, "apply.preflight", message.to_owned());
        return Ok(());
    }
    let mut failures = Vec::new();
    let mut passed = 0usize;
    let mut unchecked = 0usize;
    let mut at_apply = 0usize;
    // Keys asked of empty shapes copy no row, so they are counted apart from
    // the questions a copy answers and said in their own words (DEC-3442.14).
    let mut keys_at_apply = 0usize;
    let mut say = |description: &str, counts: &[&str], answer: &pbps_db::ProbeAnswer| match word(
        description,
        counts,
        answer,
    ) {
        Worded::Fails(lines) => failures.extend(lines),
        Worded::Passed => passed += 1,
        Worded::Unchecked(warning) => {
            unchecked += 1;
            eprintln!("warning: {warning}");
        }
        Worded::AtApply => at_apply += 1,
    };
    // What a check reads is asked of the engine on an empty shape, which is
    // DDL: only an approved plan asks, as only it makes a copy (DEC-2563.2).
    let mut facts = pbps_dialect::ApplyFacts {
        immutable,
        ..Default::default()
    };
    if let Some(approved) = approved {
        facts.copy_bound_mb = approved.project.config.max_preflight_copy_mb;
        facts.reads = pbps_cli::with_plan_dialect!(&selected, |session| {
            conversions::reads(session, conn, admission, names, partitions, sources).await?
        });
        approved
            .check(conn, crate::pins::Check::BeforeProbes)
            .await?;
    }
    let report = dialect.preflight_with_facts(names, partitions, sources, &facts);
    for description in &report.at_apply {
        say(description, &[], &pbps_db::ProbeAnswer::AtApply);
    }
    for skipped in &report.unchecked {
        say(
            &skipped.description,
            &[],
            &pbps_db::ProbeAnswer::unchecked(skipped.reason.clone()),
        );
    }
    for probe in &report.probes {
        // A probe can still legitimately fail to run — a check whose expression
        // names a column this plan renames, say, since expression text is never
        // rewritten by substitution. That is not a violation and it is not
        // silence either: the engine enforces the constraint inside the
        // transaction, where a failure rolls everything back.
        if let Some(approved) = approved {
            approved
                .check(conn, crate::pins::Check::BeforeProbes)
                .await?;
        }
        if let Some(pour) = &probe.pour {
            let counts: Vec<&str> = pour.counts.iter().map(|c| c.description.as_str()).collect();
            // A copy runs the deployer's casts and a domain's checks, so it is
            // made only once the plan is approved: `plan --db` makes none and
            // stays read-only (ADR-0021, as DEC-2563.2 for expressions).
            let Some(approved) = approved else {
                match AtApplyKind::of(pour) {
                    AtApplyKind::Key => keys_at_apply += 1,
                    AtApplyKind::Copy => {
                        say(&probe.description, &counts, &pbps_db::ProbeAnswer::AtApply);
                    }
                }
                continue;
            };
            // Opening or closing the copy's transaction failing stops the
            // apply, as `probe_query`'s framing does (DECISIONS 537).
            let answer = conn
                .pour(pour)
                .await
                .context("could not open or close the transaction a pre-flight copy is made in")?;
            approved
                .check(conn, crate::pins::Check::BeforeProbes)
                .await?;
            say(&probe.description, &counts, &answer);
            continue;
        }
        let answer = probe_query(conn, dialect, &probe.sql).await?;
        if let Some(approved) = approved {
            approved
                .check(conn, crate::pins::Check::BeforeProbes)
                .await?;
        }
        say(
            &probe.description,
            &[probe.description.as_str()],
            &counted(answer, probe.refuses_when_it_fails),
        );
    }
    if !failures.is_empty() {
        bail!(
            "the data will not accept this plan, and nothing has been changed:\n  {}",
            failures.join("\n  ")
        );
    }
    if passed > 0 {
        services::notice(
            progress,
            "apply.preflight",
            format!("Pre-flight: {passed} probe(s) passed against the live data."),
        );
    }
    for sentence in at_apply_notices(at_apply, keys_at_apply) {
        services::notice(progress, "apply.preflight", sentence);
    }
    if unchecked > 0 {
        // Said on stdout as well as in the warnings above: an operator reading
        // "3 probes passed" while a fourth went unchecked has been told
        // something true and something misleading in the same breath.
        services::notice(
            progress,
            "apply.preflight",
            format!(
                "Pre-flight: {unchecked} probe(s) could not be checked here; the engine enforces \
             them inside the transaction."
            ),
        );
    }

    // "No probe" is not "no risk". Saying so keeps the operator's attention
    // where the approval already put it, rather than letting a clean pre-flight
    // read as a clean bill of health.
    let unprobed: Vec<&str> = names
        .changes()
        .iter()
        .flat_map(|change| change.risks.iter().copied())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .filter(|r| {
            matches!(
                r,
                pbps_model::RiskClass::Rename | pbps_model::RiskClass::Destructive
            )
        })
        .map(|r| r.as_str())
        .collect();
    if !unprobed.is_empty() {
        services::notice(
            progress,
            "apply.preflight",
            format!(
                "Pre-flight: {} risk(s) cannot be probed and rest on the approval alone.",
                unprobed.join(", ")
            ),
        );
    }
    Ok(())
}

/// One probe, in the dialect's probe transaction when it has one.
///
/// The outer `Result` is the framing, the inner one the probe. A probe the
/// engine refuses — a `nextval` in a `CHECK`, under `READ ONLY` — is an
/// unchecked probe and the caller says so. A framing that cannot open or
/// close is not: a transaction left open would carry the plan's own `BEGIN`
/// inside it, where PostgreSQL only warns, so it stops the apply instead
/// (DECISIONS 537).
pub(super) async fn probe_query(
    conn: &mut Conn,
    dialect: &dyn pbps_dialect::Dialect,
    sql: &str,
) -> anyhow::Result<Result<Vec<pbps_db::Row>, pbps_db::DbError>> {
    let Some(framing) = dialect.probe_framing() else {
        return Ok(conn.query(sql).await);
    };
    conn.begin(&framing)
        .await
        .context("could not open the transaction a pre-flight probe runs in")?;
    let rows = conn.query(sql).await;
    conn.rollback(&framing)
        .await
        .context("could not close the transaction a pre-flight probe ran in")?;
    Ok(rows)
}

/// A counting probe's answer as a [`pbps_db::ProbeAnswer`]: what
/// `probe_query` returned, for a probe whose failure refuses the plan when
/// `refuses` is set.
fn counted(
    answer: Result<Vec<pbps_db::Row>, pbps_db::DbError>,
    refuses: bool,
) -> pbps_db::ProbeAnswer {
    match answer {
        // A query that answered but whose count cannot be read is in exactly
        // the same position as one that failed: nobody looked. Defaulting to
        // zero read that silence as "no rows violate this", the one answer a
        // gate must never give by accident.
        Ok(rows) => match rows
            .first()
            .and_then(|r| r.try_get_at::<i32>(0).ok().flatten())
        {
            Some(n) => pbps_db::ProbeAnswer::Counted {
                totals: vec![i64::from(n)],
                complete: true,
            },
            None => pbps_db::ProbeAnswer::unchecked("it returned no readable count"),
        },
        // The server's text is left out: it quotes the value it could not
        // convert, and this failure may be recorded (DECISIONS 455).
        Err(e) if refuses => pbps_db::ProbeAnswer::Refused {
            sqlstate: e
                .server_error_code()
                .unwrap_or_else(|| "unknown".to_owned()),
        },
        Err(e) => pbps_db::ProbeAnswer::unchecked(e.to_string()),
    }
}

/// How one probe's answer is said.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Worded {
    /// The lines of a refusal: the plan does not run.
    Fails(Vec<String>),
    /// Every count is zero.
    Passed,
    /// The warning that nothing was learnt; the engine enforces the change.
    Unchecked(String),
    /// Asked at apply, on a copy this run does not make.
    AtApply,
}

/// Which kind of question a pour is, for what `plan --db` says of it: a key is
/// asked of empty shapes and copies no row, anything else is asked of a copy.
/// One rule, read off [`pbps_dialect::Pour::shape`], also read by `explain`.
#[derive(Debug, PartialEq, Eq)]
enum AtApplyKind {
    Copy,
    Key,
}

impl AtApplyKind {
    fn of(pour: &pbps_dialect::Pour) -> Self {
        if pour.shape { Self::Key } else { Self::Copy }
    }
}

/// What `plan --db` says of the questions only apply can ask. A question a
/// copy answers says so; a key asked of empty shapes copies no row and is said
/// apart, in its own words, so that neither reads as the other (DEC-3442.14).
/// Each is said only when its count is non-zero.
fn at_apply_notices(copies: usize, keys: usize) -> Vec<String> {
    let mut said = Vec::new();
    if copies > 0 {
        said.push(format!(
            "Pre-flight: {copies} question(s) are asked of the engine at apply, on a \
             rolled-back copy of the rows; the plan makes no copy."
        ));
    }
    if keys > 0 {
        said.push(format!(
            "Pre-flight: {keys} foreign key(s) are asked of the engine at apply, on \
             empty shapes of their two ends that are rolled back; no row is copied."
        ));
    }
    said
}

/// Words one probe's answer, the same way for apply and `plan --db`, text and
/// JSON (#3570). `counts` names what each of the answer's totals counts, in
/// order. A count read before a pour stopped is a lower bound and says "at
/// least"; a refusal names its SQLSTATE and never the server's text
/// (DECISIONS 455).
pub(crate) fn word(description: &str, counts: &[&str], answer: &pbps_db::ProbeAnswer) -> Worded {
    let unchecked = |reason: &str| {
        Worded::Unchecked(format!(
            "could not check {description} ({reason}); the engine will enforce it during the apply"
        ))
    };
    match answer {
        pbps_db::ProbeAnswer::Refused { sqlstate } => Worded::Fails(vec![format!(
            "{description} fails on a stored row (SQLSTATE {sqlstate})"
        )]),
        pbps_db::ProbeAnswer::Rejected { sqlstate } => Worded::Fails(vec![format!(
            "{description} are refused by the engine as a key (SQLSTATE {sqlstate})"
        )]),
        pbps_db::ProbeAnswer::Unchecked { reason } => unchecked(reason),
        pbps_db::ProbeAnswer::AtApply => Worded::AtApply,
        pbps_db::ProbeAnswer::Counted { totals, complete } => {
            let bound = if *complete { "" } else { "at least " };
            let lines: Vec<String> = counts
                .iter()
                .zip(totals)
                .filter(|(_, total)| **total > 0)
                .map(|(count, total)| format!("{bound}{total} {count}"))
                .collect();
            if !lines.is_empty() {
                Worded::Fails(lines)
            } else if *complete {
                Worded::Passed
            } else {
                // A stop with nothing counted before it is not a pass: the
                // rows past the stop were never read.
                unchecked("the copy stopped before every row was read")
            }
        }
    }
}

/// §7.5: a plan containing a non-transactional statement fails before it runs.
pub(super) fn reject_non_transactional(
    statements: &[pbps_dialect::Statement],
) -> anyhow::Result<()> {
    // The statement is SQL out of the plan's names, and a quoted identifier may
    // hold a line break or a terminal sequence; it is shown escaped, with the
    // layout around it the tool's own (DEC-2032.1, #2035).
    let offenders: Vec<String> = statements
        .iter()
        .filter(|s| !s.transactional)
        .map(|s| pbps_model::escape::Escaped(&s.sql).to_string())
        .collect();
    if offenders.is_empty() {
        return Ok(());
    }
    bail!(
        "{} statement(s) in this plan cannot run inside a transaction, and \"one plan, one \
         transaction\" is not negotiable:\n  {}\n\
         Isolate the change in a revision of its own and plan it with `pbps plan --db --staged`, \n\
         which runs it statement by statement with a checkpoint in the ledger (ADR-0003).",
        offenders.len(),
        offenders.join("\n  ")
    )
}

/// The statements as one transaction: all or nothing (SPEC §7.5), left
/// **open** for the caller.
///
/// The rollback is attempted on every failure path and its own error is
/// deliberately not allowed to replace the original one — the statement that
/// broke is what the operator needs to see.
///
/// What follows an apply is the read-back that becomes the recorded state and
/// the ledger entry that records it, and both belong inside this transaction.
/// Committing first left a window another session could write in — a declared
/// row edited, a managed role's grant changed — and the read-back would take
/// that in and record it as this plan's own result: `apply` reporting success,
/// `verify` clean against the newly blessed state, and only the next connected
/// plan proposing the declaration back (DECISIONS 147). It also makes the
/// ledger entry as atomic as the change it describes, where before a failure
/// to write it left the environment changed with nothing saying so.
///
/// [`finish_transaction`] is what closes it, on both paths.
pub(super) async fn execute_transaction_body<D: crate::engine::ApplySession>(
    conn: &mut Conn,
    dialect: &D,
    statements: &crate::emission::LoweredPlan,
    type_pins: &crate::engine::Prerequisites,
    changes: &pbps_model::ChangeSet,
    trusted: &BTreeSet<pbps_model::RoleName>,
) -> anyhow::Result<()> {
    conn.begin(&dialect.transaction_framing(&pin_zone(conn)))
        .await
        .context("cannot open a transaction")?;
    let within = pbps_db::TransactionOwner::CallersTransaction;
    type_pin_replay::recheck_prerequisites(dialect, conn, type_pins, changes, trusted, within)
        .await?;
    // One state for the body: under `Execution::Transactional` the hooks read
    // the default evidence and write none, so it is the state each statement
    // got when it was made afresh.
    let mut state = D::State::default();
    for position in 0..statements.len() {
        type_pin_replay::recheck_prerequisites(dialect, conn, type_pins, changes, trusted, within)
            .await?;
        execute_statement_with_session(
            dialect, conn, statements, position, &mut state, None, changes, trusted, None,
        )
        .await?;
    }
    Ok(())
}

pub(super) async fn execute_statements<D: crate::engine::ApplySession>(
    conn: &mut Conn,
    dialect: &D,
    session: &mut D::State,
    statements: &crate::emission::LoweredPlan,
    reviewed: &crate::pins::Approved<'_>,
    progress: Option<&services::Progress>,
) -> anyhow::Result<()> {
    for position in 0..statements.len() {
        execute_statement_with_session(
            dialect,
            conn,
            statements,
            position,
            session,
            Some(reviewed),
            &reviewed.plan.changes,
            &reviewed.project.config.trusted_roles,
            progress,
        )
        .await?;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn execute_statement_with_session<D: crate::engine::ApplySession>(
    session: &D,
    conn: &mut Conn,
    statements: &crate::emission::LoweredPlan,
    position: usize,
    state: &mut D::State,
    reviewed: Option<&crate::pins::Approved<'_>>,
    changes: &pbps_model::ChangeSet,
    trusted: &BTreeSet<pbps_model::RoleName>,
    progress: Option<&services::Progress>,
) -> anyhow::Result<()> {
    let stmt = &statements[position];
    if let Some(approved) = reviewed {
        crate::pins::check_with_session(
            session,
            conn,
            approved,
            crate::pins::Check::BeforeStatements {
                executed: &statements[..position],
            },
        )
        .await
        .context("Nothing has been applied — the transaction was rolled back.")?;
    }
    let admission = reviewed.map_or_else(
        || pbps_dialect::routines::RoutineAdmission::without_review(trusted.iter().cloned()),
        crate::pins::Approved::admission,
    );
    session
        .before_transactional_statement(
            conn,
            &admission,
            stmt,
            &session.evidence(state).data_guard,
            reviewed.map(|a| a.plan),
        )
        .await?;
    if let Some(progress) = progress {
        progress.started.set(true);
    }
    if let Err(e) = crate::engine::send_statement(conn, stmt).await {
        // `.context()`, not `anyhow::anyhow!("...{e}")`: interpolating the
        // driver error into the message text would bake its `Display`
        // into an opaque string with no error left inside to find. Kept
        // as the source instead, `e` survives in this anyhow::Error's
        // chain, which is what lets `crate::engine::ledger_safe_reason`
        // downcast to `DbError::Driver` and redact only that frame later —
        // the server's sentence still reaches the operator through the
        // top-level context here plus `{:#}` at the CLI's own top level
        // (DECISIONS 455).
        // Which statement of how many, and the server's code: what is left to
        // say of a refusal nothing predicted (DEC-3443.1).
        let code = crate::engine::server_code_to_name(conn.driver(), e.server_error_code())
            .map(|code| format!(", server code {code}"))
            .unwrap_or_default();
        return Err(anyhow::Error::new(e).context(format!(
            "the database rejected this statement, and the whole plan was rolled back \
             (statement {} of {}{code}):\n{}",
            position + 1,
            statements.len(),
            stmt.sql
        )));
    }
    session
        .after_statement(
            state,
            conn,
            &admission,
            stmt,
            reviewed.map(|a| a.plan),
            changes,
            &statements[..=position],
            Execution::Transactional,
        )
        .await?;
    Ok(())
}

/// What an extension statement is held to before it runs, by what it does:
/// a drop's manifest and reach (DEC-2447.8), an update's manifest, versions
/// and dependents (DEC-2447.10). An install is vetted after only.
pub(crate) async fn vet_before_extension(
    conn: &mut Conn,
    extension: &pbps_dialect::ExtensionStatement,
    plan: Option<&pbps_model::SavedPlan>,
) -> anyhow::Result<()> {
    use pbps_dialect::ExtensionPhase;
    match &extension.phase {
        ExtensionPhase::Create => Ok(()),
        ExtensionPhase::Drop => {
            let pins = plan.map_or(&[][..], |p| p.extension_drops.as_slice());
            vet_before_extension_drop(conn, extension, pins).await
        }
        ExtensionPhase::Update { from } | ExtensionPhase::SetSchema { from } => {
            let pin = sealed_change(plan, extension, "vetted")?;
            let moving = matches!(extension.phase, ExtensionPhase::SetSchema { .. });
            PostgresExtensions::vet_before_change(conn, extension.name.raw(), pin, from, moving)
                .await
                .map_err(|error| {
                    anyhow::Error::new(error)
                        .context("nothing was changed and nothing was recorded")
                })
        }
    }
}

/// The pin a package change was sealed with, which every update and move of the
/// plan has (admission demands it, so a miss here is a plan that did not come
/// through it).
pub(super) fn sealed_change<'a>(
    plan: Option<&'a pbps_model::SavedPlan>,
    extension: &pbps_dialect::ExtensionStatement,
    what: &str,
) -> anyhow::Result<&'a pbps_model::ExtensionChangePin> {
    plan.into_iter()
        .flat_map(|p| p.extension_changes.iter())
        .find(|p| p.uid == extension.uid && p.name == extension.name)
        .ok_or_else(|| {
            anyhow::anyhow!(
                "extension `{}` has no pinned manifest in the plan, so its change cannot be {what}",
                extension.name.shown()
            )
        })
}

/// What it is held to right after, before its transaction commits.
pub(crate) async fn vet_after_extension(
    conn: &mut Conn,
    extension: &pbps_dialect::ExtensionStatement,
    plan: Option<&pbps_model::SavedPlan>,
) -> anyhow::Result<()> {
    use pbps_dialect::ExtensionPhase;
    match &extension.phase {
        ExtensionPhase::Create => {
            let pins = plan.map_or(&[][..], |p| p.extension_pins.as_slice());
            vet_installed_extension(conn, extension, pins).await
        }
        ExtensionPhase::Drop => confirm_extension_dropped(conn, extension).await,
        ExtensionPhase::Update { .. } | ExtensionPhase::SetSchema { .. } => {
            let pin = sealed_change(plan, extension, "confirmed")?;
            let moving = matches!(extension.phase, ExtensionPhase::SetSchema { .. });
            PostgresExtensions::confirm_changed(conn, extension.name.raw(), pin, moving)
                .await
                .map_err(|error| {
                    anyhow::Error::new(error)
                        .context("the change was rolled back and nothing was recorded")
                })
        }
    }
}

/// Holds what a `CREATE EXTENSION` just installed to the manifest the plan was
/// approved over. Called before the transaction that ran it commits, so any
/// difference, unreadable read or missing pin takes the install back with it
/// and records nothing (DEC-2447.6).
pub(super) async fn vet_installed_extension(
    conn: &mut Conn,
    installed: &pbps_dialect::ExtensionStatement,
    pins: &[pbps_model::ExtensionPin],
) -> anyhow::Result<()> {
    let pin = pins
        .iter()
        .find(|p| p.uid == installed.uid && p.name == installed.name)
        .ok_or_else(|| {
            anyhow::anyhow!(
                "extension `{}` has no pinned manifest in the plan, so what it installed cannot be vetted",
                installed.name.shown()
            )
        })?;
    PostgresExtensions::vet(conn, installed.name.raw(), &pin.manifest)
        .await
        .map_err(|error| {
            anyhow::Error::new(error)
                .context("the install was rolled back and nothing was recorded")
        })
}

/// The check before a `DROP EXTENSION` runs, in the statement's own
/// transaction: the manifest and the objects outside it must be what the plan
/// was approved over, and a pin must exist (DEC-2447.8).
pub(crate) async fn vet_before_extension_drop(
    conn: &mut Conn,
    dropped: &pbps_dialect::ExtensionStatement,
    pins: &[pbps_model::ExtensionDropPin],
) -> anyhow::Result<()> {
    let pin = pins
        .iter()
        .find(|p| p.uid == dropped.uid && p.name == dropped.name)
        .ok_or_else(|| {
            anyhow::anyhow!(
                "extension `{}` has no pinned manifest in the plan, so what its drop reaches cannot be vetted",
                dropped.name.shown()
            )
        })?;
    PostgresExtensions::vet_before_drop(conn, dropped.name.raw(), pin)
        .await
        .map_err(|error| {
            anyhow::Error::new(error).context("nothing was dropped and nothing was recorded")
        })
}

/// The check right after a `DROP EXTENSION`, before its transaction commits:
/// the package and everything reachable from it are gone, or the drop is taken
/// back with the rest (DEC-2447.8).
pub(super) async fn confirm_extension_dropped(
    conn: &mut Conn,
    dropped: &pbps_dialect::ExtensionStatement,
) -> anyhow::Result<()> {
    PostgresExtensions::confirm_dropped(conn, dropped.name.raw())
        .await
        .map_err(|error| {
            anyhow::Error::new(error).context("the drop was rolled back and nothing was recorded")
        })
}

/// The opening check of an apply that installs packages, under the lock: the
/// target must still be one the plan was made against, with the same sentences
/// the planner gives. Nothing has run when it refuses.
pub(crate) async fn recheck_extension_creates(
    conn: &mut Conn,
    plan: &pbps_model::SavedPlan,
) -> anyhow::Result<()> {
    if !plan.extension_drops.is_empty() {
        // Each package this plan drops is still installed as it was pinned: the
        // planner's sentences, before a statement runs.
        let names: BTreeSet<String> = plan
            .extension_drops
            .iter()
            .map(|p| p.name.raw().to_owned())
            .collect();
        let mut problems = PostgresExtensions::drop_problems(conn, &names).await?;
        let held = PostgresExtensions::installed(conn).await?;
        for pin in &plan.extension_drops {
            if held
                .get(pin.name.raw())
                .is_some_and(|d| *d != pin.definition)
            {
                problems.push(format!(
                    "extension `{}` is no longer installed as it was planned",
                    pin.name.shown()
                ));
            }
        }
        anyhow::ensure!(
            problems.is_empty(),
            "nothing was applied: {}",
            problems.join("; ")
        );
    }
    if !plan.extension_changes.is_empty() {
        // Each package this plan updates or moves is still installed as it was
        // pinned, and the engine still has the path, with the planner's
        // sentences.
        let (mut updates, mut moves) = (BTreeMap::new(), BTreeMap::new());
        for planned in &plan.changes.changes {
            if let pbps_model::Change::Extension(pbps_model::ExtensionChange::UpdateExtension {
                name,
                from,
                to,
                ..
            }) = &planned.change
            {
                updates.insert(name.raw().to_owned(), (from.clone(), to.clone()));
            } else if let pbps_model::Change::Extension(
                pbps_model::ExtensionChange::SetExtensionSchema { name, from, to, .. },
            ) = &planned.change
            {
                moves.insert(name.raw().to_owned(), (from.clone(), to.clone()));
            }
        }
        let creating: BTreeMap<String, pbps_model::Extension> = plan
            .extension_pins
            .iter()
            .map(|p| (p.name.raw().to_owned(), p.definition.clone()))
            .collect();
        let mut problems = PostgresExtensions::update_problems(conn, &updates, &creating).await?;
        problems.extend(
            PostgresExtensions::move_problems(conn, &moves, &updates.keys().cloned().collect())
                .await?,
        );
        anyhow::ensure!(
            problems.is_empty(),
            "nothing was applied: {}",
            problems.join("; ")
        );
    }
    if plan.extension_pins.is_empty() {
        return Ok(());
    }
    let target = PostgresExtensions::target(conn).await?;
    let pinned: BTreeMap<String, pbps_model::Extension> = plan
        .extension_pins
        .iter()
        .map(|p| (p.name.raw().to_owned(), p.definition.clone()))
        .collect();
    let problems: Vec<String> = plan
        .extension_pins
        .iter()
        .flat_map(|p| {
            PostgresExtensions::create_problems(&target, p.name.raw(), &p.definition, &pinned)
        })
        .collect();
    anyhow::ensure!(
        problems.is_empty(),
        "nothing was applied: {}",
        problems.join("; ")
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{AtApplyKind, Worded, at_apply_notices, word};
    use pbps_db::ProbeAnswer;

    const CONVERSION: &str = "the conversion of app.t.v";
    const COUNTS: [&str; 2] = ["existing NULLs in app.t.v", "duplicates in app.t.k"];

    /// Every kind of answer is worded by its kind, through the one function
    /// apply and `plan --db` share: a count is a number, a count read before a
    /// stop says "at least", a refusal names its SQLSTATE, a question left to
    /// apply is tallied as one (#3570).
    /// The one rule that tells a key from a copy is the pour's own `shape`.
    #[test]
    fn a_pour_is_a_key_only_when_it_is_asked_of_shapes() {
        let pour = |shape: bool| pbps_dialect::Pour {
            framing: pbps_dialect::TransactionFraming {
                begin: "BEGIN;".into(),
                commit: "COMMIT;".into(),
                rollback: "ROLLBACK;".into(),
            },
            batches: String::new(),
            before: Vec::new(),
            rows: String::new(),
            then: Vec::new(),
            counts: Vec::new(),
            after: Vec::new(),
            refusing: &[],
            shape,
        };
        assert_eq!(AtApplyKind::of(&pour(true)), AtApplyKind::Key);
        assert_eq!(AtApplyKind::of(&pour(false)), AtApplyKind::Copy);
    }

    /// A key is said apart from a copy, and each only when it is asked.
    #[test]
    fn a_key_at_apply_is_not_said_to_be_a_copy_of_the_rows() {
        let only_keys = at_apply_notices(0, 2);
        assert_eq!(only_keys.len(), 1, "{only_keys:?}");
        assert!(only_keys[0].contains("2 foreign key(s) are asked of the engine at apply"));
        assert!(!only_keys[0].contains("copy of the rows"), "{only_keys:?}");
        let both = at_apply_notices(3, 1);
        assert_eq!(both.len(), 2, "{both:?}");
        assert!(both[0].contains("3 question(s)") && both[0].contains("copy of the rows"));
        assert!(both[1].contains("1 foreign key(s)") && !both[1].contains("copy of the rows"));
        // Negative: nothing asked says nothing, and a conversion alone keeps
        // today's sentence exactly.
        assert!(at_apply_notices(0, 0).is_empty());
        assert_eq!(
            at_apply_notices(3, 0),
            [
                "Pre-flight: 3 question(s) are asked of the engine at apply, on a rolled-back copy of \
              the rows; the plan makes no copy."
            ]
        );
    }

    #[test]
    fn every_answer_is_worded_by_its_kind() {
        let cases = [
            (
                ProbeAnswer::Counted {
                    totals: vec![3, 2],
                    complete: false,
                },
                Worded::Fails(vec![
                    "at least 3 existing NULLs in app.t.v".to_owned(),
                    "at least 2 duplicates in app.t.k".to_owned(),
                ]),
            ),
            (
                ProbeAnswer::Refused {
                    sqlstate: "22003".to_owned(),
                },
                Worded::Fails(vec![
                    "the conversion of app.t.v fails on a stored row (SQLSTATE 22003)".to_owned(),
                ]),
            ),
            (
                ProbeAnswer::unchecked("SQLSTATE 57014"),
                Worded::Unchecked(
                    "could not check the conversion of app.t.v (SQLSTATE 57014); the engine \
                     will enforce it during the apply"
                        .to_owned(),
                ),
            ),
            (ProbeAnswer::AtApply, Worded::AtApply),
            (
                ProbeAnswer::Rejected {
                    sqlstate: "42P21".to_owned(),
                },
                Worded::Fails(vec![
                    "the conversion of app.t.v are refused by the engine as a key (SQLSTATE 42P21)"
                        .to_owned(),
                ]),
            ),
            (
                ProbeAnswer::Counted {
                    totals: vec![0, 0],
                    complete: true,
                },
                Worded::Passed,
            ),
        ];
        for (answer, expected) in cases {
            assert_eq!(word(CONVERSION, &COUNTS, &answer), expected, "{answer:?}");
        }
    }

    /// Negative: a count from a pour that read every batch stays a plain
    /// number, and only the non-zero counts are said.
    #[test]
    fn a_complete_count_is_a_plain_number() {
        let worded = word(
            CONVERSION,
            &COUNTS,
            &ProbeAnswer::Counted {
                totals: vec![0, 4],
                complete: true,
            },
        );
        assert_eq!(
            worded,
            Worded::Fails(vec!["4 duplicates in app.t.k".to_owned()])
        );
    }

    /// Negative: a stop with nothing counted before it is never a pass, since
    /// the rows past the stop were never read.
    #[test]
    fn an_incomplete_count_of_nothing_is_unchecked_and_not_passed() {
        let worded = word(
            CONVERSION,
            &COUNTS,
            &ProbeAnswer::Counted {
                totals: vec![0, 0],
                complete: false,
            },
        );
        assert!(
            matches!(&worded, Worded::Unchecked(w) if w.contains("stopped before every row was read")),
            "{worded:?}"
        );
    }
}
