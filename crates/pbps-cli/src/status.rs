//! `pbps status` — one screen across every environment (SPEC §9.4).
//!
//! # Why there is nothing to host
//!
//! Every environment already self-reports: its ledger is in its own database
//! (§8.1). So the dashboard is a query, not a service — no agent, no cloud, no
//! state leaving the team's estate. Atlas answers this need with an agent
//! reporting to its own cloud; here the same answer costs one command.
//!
//! # Why it always exits zero
//!
//! `status` is a report, not a gate. An environment that has drifted is
//! information here and a failure in `pbps verify`, which is the command CI
//! runs and the one with an exit code that means something (see
//! [`crate::Found`]). Two commands failing on the same condition would
//! make the pipeline's intent ambiguous — and a `status` that failed because
//! one of six environments was unreachable would be useless for exactly the
//! situation it is best at.

use pbps_config::Project;
use pbps_db::Conn;

use crate::engine::ReadStep;
use crate::{db, output};

/// One environment's line. Serialized as-is for `--format json`, so anyone who
/// wants their own web view has a stable shape to render.
#[derive(Debug, serde::Serialize, schemars::JsonSchema)]
pub struct EnvStatus {
    pub environment: String,

    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<pbps_model::Text>,

    /// `ok`, `warning`, `policy`, `failed`, `staged`, `drift`, `uninitialized`,
    /// `unreachable`, `unreadable` (connected, but the ledger could not be
    /// read), `catalog-unreadable` (connected and the ledger read, but the
    /// catalog or the declared rows could not be) or `unconfigured`.
    pub state: &'static str,

    /// What went wrong, when something did. Never a connection string.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,

    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_entry: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub applied_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub git_sha: Option<pbps_model::Text>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub operator: Option<String>,

    /// Set when an apply is in progress, or when one died without releasing.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub locked_by: Option<String>,

    /// Set when the lock could not be read, so an absent `locked_by` means
    /// "not determined" rather than "no lock held".
    ///
    /// The same distinction `doctor` and `explain` make, and for the same
    /// reason: a lock that could not be read is not an absent lock, and telling
    /// an operator the environment is free when nobody looked is the one answer
    /// this row must never give.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lock_unknown: Option<String>,

    /// When this line was produced, by the reporting machine's clock.
    pub checked_at: String,

    /// Independently discovered verdicts that do not win the single-state
    /// human summary. They are omitted from the row because the stable JSON
    /// representation already exposes them through `findings`.
    #[serde(skip)]
    #[schemars(skip)]
    issues: Vec<StatusIssue>,

    /// What the drift verdict did not compare, because it belongs to a
    /// package the project does not manage (DEC-3286.1). Not a state: the
    /// environment is as recorded. In `findings` and in the human view.
    #[serde(skip)]
    #[schemars(skip)]
    left_out: Vec<String>,
}

#[derive(Debug)]
struct StatusIssue {
    state: &'static str,
    detail: String,
}

impl EnvStatus {
    /// A row for an environment whose read failed at `step`, in the state that
    /// step names (#1817).
    fn unread(
        environment: &str,
        step: crate::engine::ReadStep,
        error: impl std::error::Error + Send + Sync + 'static,
        checked_at: &str,
    ) -> Self {
        Self::failed(
            environment,
            step.failed_state(),
            operator_detail(error),
            checked_at,
        )
    }

    fn failed(environment: &str, state: &'static str, detail: String, checked_at: &str) -> Self {
        Self {
            environment: environment.to_owned(),
            description: None,
            state,
            detail: Some(detail),
            last_entry: None,
            last_kind: None,
            applied_at: None,
            git_sha: None,
            operator: None,
            locked_by: None,
            lock_unknown: None,
            checked_at: checked_at.to_owned(),
            issues: Vec::new(),
            left_out: Vec::new(),
        }
    }
}

pub fn cmd_status(project: &Project, json: bool) -> anyhow::Result<()> {
    if project.config.environments.is_empty() {
        // Still through the envelope when JSON was asked for. A consumer that
        // got prose here would have to special-case the one project shape it is
        // most likely to meet first — and it would meet it as a parse error,
        // which reads as "the tool broke" rather than "there is nothing to
        // report" (SPEC §9.8).
        if json {
            let report = output::Report::new(
                "status",
                vec![
                    output::Finding::warning(
                        "project.no-environments",
                        "no environments are configured",
                    )
                    .at(project.config_file(), None)
                    .remedy("add `environments:` to pbps.yml with `url_env:` naming the variable"),
                ],
                Some(Vec::<EnvStatus>::new()),
            );
            println!("{}", serde_json::to_string_pretty(&report)?);
            return Ok(());
        }
        println!(
            "No environments are configured. Add them to pbps.yml:\n\n\
             environments:\n  prod:\n    url_env: PROD_CONN\n\n\
             The variable name goes in the file, never the connection string or database path."
        );
        return Ok(());
    }
    let checked_at = crate::now();

    let rt = output::or_unanswerable("status", json, "runtime.unavailable", db::runtime())?;
    let mut rows = Vec::new();
    for (name, environment) in &project.config.environments {
        // Each environment is reported independently. One unreachable database
        // must not cost the operator the other five lines — being able to see
        // the whole estate at once is the entire point of the command.
        let connection = match environment.connection_string(name) {
            Ok(c) => c,
            Err(e) => {
                rows.push(EnvStatus::failed(
                    name,
                    "unconfigured",
                    e.to_string(),
                    &checked_at,
                ));
                continue;
            }
        };
        let mut row = rt.block_on(one(
            &connection,
            db::driver_for(project.config.dialect),
            name,
            &checked_at,
            project,
        ));
        row.description = environment.description.as_deref().map(Into::into);
        rows.push(row);
    }

    if json {
        let findings = findings(&rows);
        println!(
            "{}",
            serde_json::to_string_pretty(&output::Report::new("status", findings, Some(&rows)))?
        );
    } else {
        print!("{}", render(&rows));
    }
    Ok(())
}

/// The lock, as the two row fields carry it: who holds it, or why that could
/// not be determined.
///
/// `.ok().flatten()` here read an unreadable lock as no lock, which is the same
/// mistake this branch corrected in `doctor` and then in `explain`. Kept apart
/// from `state` on purpose: the ledger answered, so the row is still worth
/// printing — what is undetermined is only the lock.
///
/// A function rather than two copies of the match, because it is now asked at
/// two points in `one` and the copies would have to stay identical about which
/// of the two failure readings is the safe one.
async fn read_lock(conn: &mut Conn) -> (Option<String>, Option<String>) {
    match crate::engine::lock_holder(conn).await {
        Ok(held) => (
            held.map(|l| format!("{} since {}", l.locked_by, l.locked_at)),
            None,
        ),
        Err(e) => (None, Some(operator_detail(e))),
    }
}

/// An error as the operator reading `status` needs it: every frame of its
/// chain, joined, the way `main.rs` prints a command's own failure.
///
/// `{e}` alone is not that. A [`pbps_db::DbError::Context`] renders only this
/// tool's guidance and keeps the server's own sentence in `source()`, so that
/// ledger redaction can treat the two frames apart (DECISIONS 455, 456). That
/// split is for the ledger; `status` redacts nothing, and reading only the top
/// frame here dropped a catalog `40P01`'s diagnosis while keeping its retry
/// advice (#489).
///
/// No frame repeats: an error whose text already carries a source does not
/// also expose it through `source()` (`DbError::Connect` among them, #1018).
/// This once walked the chain itself to skip such a repeat (#1003); the error
/// types stopped repeating instead, which fixed every chain renderer at once.
fn operator_detail(e: impl std::error::Error + Send + Sync + 'static) -> String {
    format!("{:#}", anyhow::Error::new(e))
}

async fn one(
    connection: &str,
    driver: pbps_db::Driver,
    name: &str,
    checked_at: &str,
    project: &Project,
) -> EnvStatus {
    let unmanaged = project.config.unmanaged;
    let mut conn = match Conn::connect(driver, connection).await {
        Ok(c) => c,
        Err(e) => return EnvStatus::unread(name, ReadStep::Connect, e, checked_at),
    };

    let entry = match crate::engine::latest(&mut conn).await {
        Ok(Some(entry)) => entry,
        // The ledger exists and is empty, which is exactly what a *first*
        // `bootstrap` looks like while it runs: `state::lock` calls
        // `ensure_tables` before anything records a snapshot, so the lock is
        // taken and the ledger is still empty. Returning here without reading
        // it reported "uninitialized" and nothing else — hiding both the apply
        // in flight and the stale lock an interrupted first bootstrap leaves
        // behind, in the human view and the JSON alike.
        Ok(None) => {
            let mut row = EnvStatus::failed(
                name,
                "uninitialized",
                "the ledger exists but has no entries".to_owned(),
                checked_at,
            );
            (row.locked_by, row.lock_unknown) = read_lock(&mut conn).await;
            return row;
        }
        // And here too. `NotInitialized` means `dbo.__pbps_state` is absent,
        // and no path *the tool controls* takes a lock without `ensure_tables`
        // creating that table first — but a hand-dropped state table leaves the
        // lock behind, live row and all, which is the same half-present ledger
        // `doctor` already reports on. The next apply recreates the state table
        // and then fails to take the lock, so hiding it here costs the operator
        // the one line that explains that failure.
        //
        // Safe on a database pbps has never touched, because `lock_holder` now
        // asks whether the lock table exists first: absent answers `None`,
        // which is a different thing from unreadable, which stays an error.
        //
        // Not "never recorded" when it already holds declared objects: its
        // ledger may have been removed, and `baseline` would start the history
        // again without a word (DEC-3096.3). The declarations are read only
        // here, so a row whose ledger answers costs what it always has.
        Err(pbps_db::LedgerError::NotInitialized) => {
            let target = db::target_from_connection(connection, driver);
            let detail = crate::deploy::NoLedger::ask(project, &target, &mut conn)
                .await
                .described(None)
                .unwrap_or_else(|| "pbps has never recorded a state here".to_owned());
            let mut row = EnvStatus::failed(name, "uninitialized", detail, checked_at);
            (row.locked_by, row.lock_unknown) = read_lock(&mut conn).await;
            return row;
        }
        // The server answered, so this is a ledger that cannot be read, not a
        // connection that failed.
        Err(e) => return EnvStatus::unread(name, ReadStep::Ledger, e, checked_at),
    };

    let (locked_by, lock_unknown) = read_lock(&mut conn).await;

    let recorded_ids = entry.snapshot.ids.clone();
    let mut row = EnvStatus {
        environment: name.to_owned(),
        description: None,
        state: "ok",
        detail: None,
        last_entry: Some(entry.id),
        last_kind: Some(entry.snapshot.kind.to_string()),
        applied_at: Some(entry.applied_at.clone()),
        git_sha: entry.snapshot.git_sha.clone(),
        operator: Some(entry.snapshot.operator.clone()),
        locked_by,
        lock_unknown,
        checked_at: checked_at.to_owned(),
        issues: Vec::new(),
        left_out: Vec::new(),
    };

    if entry.snapshot.kind == pbps_model::StateKind::Failed {
        row.state = "failed";
        row.detail = Some(match &entry.snapshot.reason {
            // Preserve the existing opaque ledger-text contract, pinned against
            // b711ed34. Distinguishing it from rendered failures needs provenance.
            Some(reason) => format!("the last deployment attempt failed: {}", reason.raw()),
            None => "the last deployment attempt failed".to_owned(),
        });
    }

    // An environment sitting on a staged checkpoint is mid-deployment, and that
    // is the first thing an operator needs to know about it: `plan --db` and
    // `apply` both refuse until it is finished, so a screen that read "ok"
    // would leave them puzzled at the refusal.
    if let Some(progress) = &entry.snapshot.staged {
        record_staged(
            &mut row,
            name,
            progress.completed,
            progress.total,
            entry.snapshot.plan_checksum.as_deref(),
        );
    }

    // The drift verdict is the checksum, computed exactly as `verify` computes
    // it. Two commands that disagreed about whether an environment has drifted
    // would be worse than one of them not existing.
    let mut pulled = match crate::engine::introspect(&mut conn, crate::engine::Read::Snapshot).await
    {
        Ok(p) => p,
        Err(e) => {
            record_unread(&mut row, ReadStep::Catalog, operator_detail(e));
            return row;
        }
    };
    // As `verify` reads it (DEC-3286.1).
    let read_warnings = pulled.warnings.len();
    crate::adopt::leave_out_unmanaged_classes_held_by(&mut pulled, &recorded_ids);
    row.left_out = pulled.warnings.split_off(read_warnings);
    // Scoped by what was recorded, exactly as `verify` scopes it: two commands
    // that disagreed about which objects are managed would disagree about
    // whether an environment has drifted.
    let recorded_modules = recorded_modules(&entry);
    let mut scoped = pbps_diff::scope(
        &pulled.schema,
        &recorded_ids,
        &recorded_modules,
        &pbps_diff::external_parents(&entry.snapshot.schema),
    );
    crate::deploy::count_omitted_relations(&mut scoped, &pulled, &recorded_ids, &recorded_modules);
    // The rows too, under the recorded scope, as `verify` reads them. Only the
    // read happens here; what it means is decided beside every other catalog
    // fact, below, so that a read which failed cannot hide any of them.
    let read: std::collections::BTreeMap<_, _> = entry
        .snapshot
        .schema
        .data_scopes()
        .iter()
        .map(|(n, s)| (n.clone(), s.rows_to_read()))
        .collect();
    let rows = crate::engine::read_rows(
        &mut conn,
        &scoped.schema,
        &read,
        crate::engine::Read::Snapshot,
    )
    .await
    // `{:#}` on a fresh `anyhow::Error`, not `{e}` on the bare `RowsError`:
    // `status` is operator-facing output, the same audience `main.rs`'s own
    // `{e:#}` serves, not the ledger `ledger_safe_reason` guards — nothing
    // here is redacted. `RowsError::Read`'s own `Display` deliberately no
    // longer repeats its wrapped `DbError` (DECISIONS 455), so reading it
    // through only `{e}` now shows less than before; `{:#}` walks the chain
    // itself and joins every frame, the way this crate's other operator-
    // facing prints already do, so the driver's own sentence is unaffected.
    .map_err(|e| {
        format!(
            "the declared rows could not be read back: {:#}",
            anyhow::Error::new(e)
        )
    });
    record_catalog_findings(&mut row, &entry, &pulled, &scoped, rows, unmanaged);
    row
}

fn recorded_modules(
    entry: &pbps_db::LedgerEntry,
) -> std::collections::BTreeSet<pbps_model::ModuleId> {
    entry.snapshot.schema.modules.keys().cloned().collect()
}

/// Everything `status` concludes about an environment from its catalog and its
/// rows, once the connection work is done.
///
/// Each finding here is established independently of the others, and none of
/// them may erase another: an unexpressible permission, a row that moved, a
/// fact the projection cannot hold, an object `unmanaged: error` refuses, and a
/// row read that failed. Returning on whichever came first hid every check
/// after it (DECISIONS 159, 168); the last such return was the row read's, and
/// the inventory below it needs only the catalog, which had already succeeded
/// — so a read that failed was reported *instead of* a stray object rather
/// than beside it. The read's failure therefore lands last, through
/// `record_unread`, which keeps what is already on the row
/// (DECISIONS 192).
///
/// Sync and connection-free so that a test can hand it a read that failed.
fn record_catalog_findings(
    row: &mut EnvStatus,
    entry: &pbps_db::LedgerEntry,
    pulled: &pbps_db::catalog::Pulled,
    scoped: &pbps_diff::Scoped,
    rows: Result<pbps_model::ObservedRows, String>,
    unmanaged: pbps_config::Unmanaged,
) {
    let recorded_ids = &entry.snapshot.ids;
    let recorded_modules = recorded_modules(entry);
    let name = row.environment.clone();

    // A permission on a managed role that the declarations cannot hold is
    // drift to `verify` and stops every command that would record a state;
    // it lives beside the schema, not in it, so the checksum below cannot
    // see it. The same filter `verify` applies: an unmanaged role's grants
    // are its own business (DECISIONS 95, 125).
    let unexpressible =
        crate::deploy::unexpressible_permissions(pulled, recorded_ids, &recorded_modules);
    if !unexpressible.is_empty() {
        record_drift(row, entry.id, &name);
        record_status_issue(row, "drift", unexpressible.join("; "));
    }

    // What the scoped read itself refuses by name: a partition nobody
    // declared under a managed parent (#1170), or a partition of an external
    // parent with parts of its own or held by uid (#1533). `verify` and
    // `plan --db` refuse these, so `status` calls the environment drifted
    // too, never `ok` on an unchanged parent checksum (#1845).
    if !scoped.unexpressible.is_empty() {
        record_drift(row, entry.id, &name);
        record_status_issue(row, "drift", scoped.unexpressible.join("; "));
    }

    // A recorded text search object that is gone or changed: the checksum below leaves
    // the kind out, so without this `status` read `ok` where `verify` reads drift
    // (#2846, DEC-2855.1). From the scoped read, so a row read that failed hides nothing.
    let name_only = pbps_model::Schema::name_only_drift(&entry.snapshot.schema, &scoped.schema);
    if !name_only.is_empty() {
        record_drift(row, entry.id, &name);
        record_status_issue(
            row,
            "drift",
            name_only
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("; "),
        );
    }

    // Decided here and recorded in two places: drift right away, so that it
    // keeps outranking an `unmanaged: warn` on the row; a failure at the very
    // end, so that nothing established in between is dropped.
    let moved = rows
        .map_err(|why| (ReadStep::Catalog, why))
        .and_then(|rows| {
            // Cloned, because the inventories below still need `scoped` whole and
            // `with_observed_rows` takes the schema by value.
            scoped
                .schema
                .clone()
                .with_observed_rows(
                    &rows,
                    &entry.snapshot.schema.data_scopes(),
                    &entry.snapshot.schema,
                )
                // Two recorded spellings of one row: the recorded state cannot be
                // compared against the database, which is the same answer as a
                // read that failed, never "no drift". It is the recorded state
                // that cannot be used, so it is the ledger's step, not the
                // catalog's (DEC-3216.1).
                .map_err(|e| {
                    (
                        ReadStep::Ledger,
                        format!("the recorded rows cannot be compared: {e}"),
                    )
                })
                .map(|live_schema| {
                    pbps_model::drift_checksum(&live_schema, recorded_ids)
                        != pbps_model::drift_checksum(&entry.snapshot.schema, recorded_ids)
                })
        });
    if moved == Ok(true) {
        record_drift(row, entry.id, &name);
    }

    // The same inventory `verify` reports as unexpressible drift, including a
    // recorded module the catalog can no longer read back: one screen must not
    // call an environment clean where the other calls it drifted.
    let limitations = crate::deploy::managed_limitations(
        pulled,
        recorded_ids,
        &recorded_modules,
        &pbps_diff::external_parents(&entry.snapshot.schema),
    );
    if !limitations.is_empty() {
        record_status_issue(
            row,
            "drift",
            format!(
                "{} fact(s) inside the managed set could not be compared: {}",
                limitations.len(),
                limitations.join(", ")
            ),
        );
    }

    let unreadable = crate::deploy::unreadable_objects(pulled);
    // The record says which standalone sequences are pbps's, as `verify` reads it.
    let recorded_sequences = entry.snapshot.schema.sequences.keys().collect();
    let unmanaged_objects = crate::deploy::unmanaged_objects(
        scoped,
        &unreadable,
        recorded_ids,
        &recorded_modules,
        Some(&recorded_sequences),
    );
    if unmanaged != pbps_config::Unmanaged::Ignore && !unmanaged_objects.is_empty() {
        record_status_issue(
            row,
            if unmanaged == pbps_config::Unmanaged::Error {
                "policy"
            } else {
                "warning"
            },
            format!(
                "`unmanaged: {}` sees {} object(s) outside the managed set: {}",
                if unmanaged == pbps_config::Unmanaged::Error {
                    "error"
                } else {
                    "warn"
                },
                unmanaged_objects.len(),
                unmanaged_objects.join(", ")
            ),
        );
    }

    // Last, on top of everything above. A read that failed is reported as the
    // failure it is: never as "no drift", and never as the only thing wrong.
    if let Err((step, why)) = moved {
        record_unread(row, step, why);
    }
}

/// What a printed resume command puts after `--allow`: the risk classes the
/// plan was approved with, which the gate asks for again on `--resume`.
pub(crate) const RESUME_ALLOW: &str = "approved-risk-classes";

/// Makes an interrupted staged apply the primary human state while retaining
/// a failed ledger entry as a separate machine-readable finding.
fn record_staged(
    row: &mut EnvStatus,
    environment: &str,
    completed: usize,
    total: usize,
    checksum: Option<&str>,
) {
    let failure = row.detail.take();
    if row.state == "failed"
        && let Some(detail) = &failure
    {
        record_supplemental_issue(row, "failed", detail);
    }
    row.state = "staged";

    // Through `env_arg`, like every other command this tool prints. An
    // environment name is a YAML map key, so `US West` is valid, and
    // interpolated bare it becomes multiple arguments or executable syntax.
    //
    // A resume passes the risk gate again, so the command carries `--allow`
    // too: without it the one way forward offered here is refused for any
    // plan with a gated class — a staged plan's canonical rename among them.
    // The checkpoint does not record which classes were approved, so this is
    // a placeholder rather than the list, and a plan with none fills it with
    // nothing: `--allow ""` approves no class (#1203).
    let mut detail = format!(
        "a staged apply stopped after {completed} of {total} statement(s); continue it with \
         `pbps apply --staged --resume --env {} --plan ... --checksum {} --allow {}`, \
         naming the risk classes the plan was approved with (empty if it had none)",
        crate::report::env_arg(environment),
        checksum.map_or_else(
            || crate::report::placeholder("approved-checksum"),
            str::to_owned
        ),
        crate::report::placeholder(RESUME_ALLOW),
    );
    if let Some(failure) = failure {
        append_detail(&mut detail, &failure);
    }
    row.detail = Some(detail);
}

/// Adds an independently discovered state issue without hiding a staged apply
/// or another, more important verdict already on the row.
fn record_status_issue(row: &mut EnvStatus, state: &'static str, detail: String) {
    if row.state == "ok" {
        row.state = state;
        row.detail = Some(detail);
        return;
    }
    if row.state != state {
        record_supplemental_issue(row, state, &detail);
    }
    let previous = row.detail.take().unwrap_or_default();
    row.detail = Some(if previous.is_empty() {
        detail
    } else {
        format!("{previous} — {detail}")
    });
}

fn record_supplemental_issue(row: &mut EnvStatus, state: &'static str, detail: &str) {
    match row.issues.iter_mut().find(|issue| issue.state == state) {
        Some(issue) => append_detail(&mut issue.detail, detail),
        None => row.issues.push(StatusIssue {
            state,
            detail: detail.to_owned(),
        }),
    }
}

fn append_detail(existing: &mut String, detail: &str) {
    if !existing.is_empty() {
        existing.push_str(" — ");
    }
    existing.push_str(detail);
}

/// Makes a read that failed after the ledger was read the primary status,
/// in the state its step names, without discarding facts already established
/// from the ledger. In particular, a failed deployment is still failed when
/// the principal can read `__pbps_state` but not `sys.*`.
///
/// A row already in the state being recorded is not recorded again as an issue
/// beside itself (DEC-3216.1).
fn record_unread(row: &mut EnvStatus, step: ReadStep, detail: String) {
    let state = step.failed_state();
    let previous_state = row.state;
    let previous_detail = row.detail.take();
    let mut detail = detail;
    if previous_state != "ok"
        && previous_state != state
        && let Some(previous_detail) = &previous_detail
    {
        record_supplemental_issue(row, previous_state, previous_detail);
    }
    if let Some(previous_detail) = previous_detail {
        append_detail(&mut detail, &previous_detail);
    }
    row.state = state;
    row.detail = Some(detail);
}

/// Notes a checksum mismatch on a row, without ever displacing `staged`.
///
/// An environment sitting on a staged checkpoint is mid-deployment whatever
/// else is true of it: `plan --db` and a fresh `apply` both still refuse, and
/// the way out is `--resume` or a new baseline. Overwriting the word with
/// "drift" would send the operator to the drift workflow instead, which cannot
/// finish the deployment they are actually in.
fn record_drift(row: &mut EnvStatus, entry_id: i64, name: &str) {
    if row.state == "staged" {
        let arg = crate::report::env_arg(name);
        record_status_issue(
            row,
            "drift",
            format!(
                "it has moved since that checkpoint, which `pbps verify --env {arg}` will show"
            ),
        );
        return;
    }
    if row.state != "ok" {
        let arg = crate::report::env_arg(name);
        record_status_issue(
            row,
            "drift",
            format!(
                "the database no longer matches entry #{entry_id}; run `pbps verify --env {arg}`"
            ),
        );
        return;
    }
    row.state = "drift";
    let arg = crate::report::env_arg(name);
    row.detail = Some(format!(
        "the database no longer matches entry #{entry_id}; run `pbps verify --env {arg}`"
    ));
}

/// One line per environment, aligned so a wide estate stays scannable.
fn render(rows: &[EnvStatus]) -> String {
    let width = |f: fn(&EnvStatus) -> String| {
        rows.iter()
            .map(|r| f(r).chars().count())
            .max()
            .unwrap_or(0)
            .max(1)
    };
    let env_w = width(|r| r.environment.clone()).max("ENVIRONMENT".len());
    let state_w = width(|r| r.state.to_owned()).max("STATE".len());
    let when_w = width(|r| r.applied_at.clone().unwrap_or_default()).max("LAST RECORDED".len());

    let mut out = format!(
        "{:env_w$}  {:state_w$}  {:when_w$}  {:9}  {}\n",
        "ENVIRONMENT", "STATE", "LAST RECORDED", "GIT", "BY"
    );
    for r in rows {
        out.push_str(&format!(
            "{:env_w$}  {:state_w$}  {:when_w$}  {:9}  {}\n",
            r.environment,
            r.state,
            r.applied_at.as_deref().unwrap_or("-"),
            // Eight characters is what a person recognizes a commit by.
            // Cut before it is shown, so an escape is never cut in half.
            r.git_sha
                .as_ref()
                .map(|s| {
                    pbps_model::Text::new(s.raw().chars().take(8).collect::<String>())
                        .shown()
                        .to_string()
                })
                .unwrap_or_else(|| "-".to_owned()),
            r.operator.as_deref().unwrap_or("-"),
        ));
    }
    for r in rows {
        if let Some(detail) = &r.detail {
            out.push_str(&format!("\n  {}: {detail}\n", r.environment));
        }
        for omitted in &r.left_out {
            out.push_str(&format!("\n  {}: {omitted}\n", r.environment));
        }
        if let Some(lock) = &r.locked_by {
            // A lock is either an apply in flight or one that died. Both are
            // things an operator wants to know before they start typing.
            out.push_str(&format!("\n  {}: locked by {lock}\n", r.environment));
        }
        if let Some(why) = &r.lock_unknown {
            out.push_str(&format!(
                "\n  {}: could not tell whether an apply is running ({why})\n",
                r.environment
            ));
        }
    }
    out
}

/// The findings half of `status --format json`.
///
/// Extracted so it can be tested without a database: the disagreement it exists
/// to prevent — the human view warning about a lock the JSON view never
/// mentioned — is exactly the kind that only shows up when the two are compared,
/// and it was reachable only through a live server before this.
///
/// Every finding here is a warning, and deliberately so. `status` is a report,
/// not a gate (see the module header): it always exits 0, so a finding at error
/// severity would make `result` say the command failed while the exit code said
/// it succeeded. The per-environment truth is in `state`, which is the field a
/// consumer should key off.
fn findings(rows: &[EnvStatus]) -> Vec<output::Finding> {
    let mut out = Vec::new();
    for r in rows {
        if r.state != "ok" {
            out.push(status_finding(&r.environment, r.state, r.detail.as_deref()));
        }
        for issue in &r.issues {
            out.push(status_finding(
                &r.environment,
                issue.state,
                Some(&issue.detail),
            ));
        }
        for omitted in &r.left_out {
            out.push(output::Finding::warning(
                "state.left-out",
                format!("{}: {omitted}", r.environment),
            ));
        }
    }

    // A held lock is not a `state`: the environment's recorded state is whatever
    // the ledger says, and an apply running on top of it is a second,
    // independent fact — which is why the filter above cannot carry it. It still
    // has to reach `findings`, or a consumer keying off them alone is told
    // nothing about an environment where a new apply cannot start, while the
    // human view prints "locked by ..." in the same run.
    for r in rows {
        if let Some(lock) = &r.locked_by {
            out.push(output::Finding::warning(
                "state.locked",
                format!(
                    "{}: an apply is in progress (held by {lock}); a new one cannot start \
                     until it finishes or the lock is released",
                    r.environment
                ),
            ));
        }
        if let Some(why) = &r.lock_unknown {
            out.push(output::Finding::warning(
                "state.lock-unknown",
                format!(
                    "{}: whether an apply is in progress could not be determined ({why})",
                    r.environment
                ),
            ));
        }
    }
    out
}

fn status_finding(environment: &str, state: &'static str, detail: Option<&str>) -> output::Finding {
    let mut finding = output::Finding::warning(
        match state {
            "drift" => "state.drift",
            "policy" => "state.unmanaged-refused",
            "warning" => "state.unmanaged",
            "failed" => "state.failed",
            "staged" => "state.mid-deployment",
            "uninitialized" => "state.uninitialized",
            "unreachable" => "environment.unreachable",
            "unreadable" => "state.unreadable",
            // The ID `verify` gives a managed catalog or row read that failed.
            "catalog-unreadable" => "environment.unreadable",
            _ => "environment.unconfigured",
        },
        match detail {
            Some(detail) => format!("{environment}: {state} — {detail}"),
            None => format!("{environment}: {state}"),
        },
    );
    if state == "staged" {
        // Named, for the same reason as `doctor`'s: `apply` requires a target,
        // and `status` reports on several environments at once.
        finding = finding.remedy(format!(
            "pbps apply --env {} --plan {} --checksum {} --allow {} --staged --resume",
            crate::report::env_arg(environment),
            crate::report::placeholder("plan.json"),
            crate::report::placeholder("approved-checksum"),
            crate::report::placeholder(RESUME_ALLOW),
        ));
    }
    finding
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The server answering and the ledger not being readable is a different
    /// row from the server not answering, in the state and in the finding
    /// (#1817). `status` still exits 0, so both stay warnings.
    #[test]
    fn a_ledger_that_cannot_be_read_is_not_an_unreachable_environment() {
        let error = || pbps_db::LedgerError::BadEntry {
            id: 4,
            message: "expected value at line 1".to_owned(),
        };
        let unreadable = EnvStatus::unread("prod", ReadStep::Ledger, error(), "t");
        assert_eq!(unreadable.state, "unreadable");
        assert_eq!(
            unreadable.detail.as_deref(),
            Some("ledger entry #4 is unreadable: expected value at line 1")
        );
        let said = findings(std::slice::from_ref(&unreadable));
        assert_eq!(said.len(), 1, "{said:?}");
        assert_eq!(said[0].id, "state.unreadable");
        assert_eq!(said[0].severity, output::Severity::Warning);
        assert!(
            said[0]
                .message
                .starts_with("prod: unreadable — ledger entry #4")
        );

        // Negative: the connection step keeps `unreachable`.
        let unreachable = EnvStatus::unread("prod", ReadStep::Connect, error(), "t");
        assert_eq!(unreachable.state, "unreachable");
        let said = findings(std::slice::from_ref(&unreachable));
        assert_eq!(said[0].id, "environment.unreachable");
    }

    /// The catalog read failing after the ledger was read is its own state and
    /// finding, never `unreachable` (#3216, DEC-3216.1): the three steps name
    /// three states, and the ledger facts already on the row survive.
    #[test]
    fn a_catalog_that_cannot_be_read_is_neither_unreachable_nor_an_unreadable_ledger() {
        let state = |step: ReadStep| step.failed_state();
        assert_eq!(state(ReadStep::Connect), "unreachable");
        assert_eq!(state(ReadStep::Ledger), "unreadable");
        assert_eq!(state(ReadStep::Catalog), "catalog-unreadable");

        let mut r = row("prod", "ok");
        r.detail = None;
        r.last_entry = Some(7);
        record_unread(&mut r, ReadStep::Catalog, "permission denied".into());
        assert_eq!(r.state, "catalog-unreadable");
        assert_eq!(r.detail.as_deref(), Some("permission denied"));
        assert_eq!(r.last_entry, Some(7));
        let said = findings(std::slice::from_ref(&r));
        assert_eq!(said.len(), 1, "{said:?}");
        assert_eq!(said[0].id, "environment.unreadable");
        assert_eq!(said[0].severity, output::Severity::Warning);
        assert_eq!(
            said[0].message,
            "prod: catalog-unreadable — permission denied"
        );

        // Recorded twice, the state is not also its own supplemental issue.
        record_unread(&mut r, ReadStep::Catalog, "again".into());
        assert!(r.issues.is_empty(), "{r:?}");
    }

    /// A failed read of the rows is the catalog's step. Two recorded spellings
    /// of one row make the recorded state unusable, which is the ledger's: the
    /// catalog read was fine, and neither is `unreachable` (#3216).
    #[test]
    fn a_failed_row_read_is_the_catalogs_step_and_an_uncomparable_record_the_ledgers() {
        use pbps_model::{DataMode, ObservedTable, RowKey, TableData};
        let (mut entry, pulled, mut scoped) = stray_table();
        let read_failed = |entry: &pbps_db::LedgerEntry, scoped: &pbps_diff::Scoped| {
            let mut r = row("prod", "ok");
            record_catalog_findings(
                &mut r,
                entry,
                &pulled,
                scoped,
                Err("the declared rows could not be read back: denied".into()),
                pbps_config::Unmanaged::Ignore,
            );
            r
        };
        let r = read_failed(&entry, &scoped);
        assert_eq!(r.state, "catalog-unreadable");

        // The recorded state names `01` and `1`; the engine says one row.
        let table = |keys: &[&str]| pbps_model::Table {
            data: Some(TableData {
                mode: DataMode::Exact,
                rows: keys
                    .iter()
                    .map(|k| (RowKey::from(*k), Default::default()))
                    .collect(),
            }),
            ..Default::default()
        };
        let name: pbps_model::TableName = "dbo.surprise".parse().unwrap();
        entry
            .snapshot
            .schema
            .tables
            .insert(name.clone(), table(&["01", "1"]));
        scoped.schema.tables.insert(name.clone(), table(&[]));
        let mut seen = ObservedTable::default();
        for (alias, canonical) in [("01", "1"), ("1", "1")] {
            seen.aliases
                .insert(RowKey::from(alias), RowKey::from(canonical));
        }
        let rows = [(name, seen)].into_iter().collect();
        let mut r = row("prod", "ok");
        record_catalog_findings(
            &mut r,
            &entry,
            &pulled,
            &scoped,
            Ok(rows),
            pbps_config::Unmanaged::Ignore,
        );
        assert_eq!(r.state, "unreadable", "{r:?}");
        assert!(
            r.detail
                .as_deref()
                .unwrap()
                .starts_with("the recorded rows cannot be compared: "),
            "{r:?}"
        );
        let said = findings(&[r]);
        assert_eq!(said[0].id, "state.unreadable", "{said:?}");
    }

    /// Ready-phase review of PR #464 found this operator-facing path relying
    /// on `RowsError::Read`'s own `Display` to repeat the driver's sentence —
    /// exactly the shape DECISIONS 455's fourth addendum stopped that type
    /// from doing, on purpose, so `ledger_safe_reason` cannot be tricked into
    /// un-redacting it. `status` is not the ledger; it needs the sentence
    /// back a different way: `{:#}` on a fresh `anyhow::Error` walks the
    /// chain itself, the way `main.rs`'s own operator-facing print already
    /// does, so this is the same pattern rather than a new one.
    #[test]
    fn read_back_status_still_names_the_drivers_sentence() {
        let db = pbps_db::DbError::Driver {
            diagnostic: None,
            message: "permission denied for table t".to_owned(),
            code: Some("42501".to_owned()),
        };
        let err = pbps_db::catalog::RowsError::Read {
            table: pbps_model::TableName::new("app", "t"),
            source: Box::new(db),
        };
        let rendered = format!(
            "the declared rows could not be read back: {:#}",
            anyhow::Error::new(err)
        );
        assert!(
            rendered.contains("permission denied for table t"),
            "an operator running `status` is not the redaction `ledger_safe_reason` \
             guards against, and still needs the driver's own sentence: {rendered}"
        );
    }

    /// A catalog failure wrapped in this tool's own guidance keeps the
    /// server's sentence in both the human and the JSON detail, and the row
    /// stays unreadable, in the catalog's state (#489, #3216). Controls: an unwrapped driver failure and a
    /// refusal in the tool's own words render exactly as before, one frame.
    #[test]
    fn an_unreadable_catalog_keeps_the_servers_sentence_under_its_context() {
        let driver = || pbps_db::DbError::Driver {
            diagnostic: None,
            message: "deadlock detected: process 4711 waits for ShareLock".to_owned(),
            code: Some("40P01".to_owned()),
        };
        let cases = [
            (
                driver().context("the catalog read was chosen as a deadlock victim; retry"),
                vec![
                    "the catalog read was chosen as a deadlock victim; retry",
                    "deadlock detected: process 4711 waits for ShareLock",
                ],
            ),
            (
                driver(),
                vec!["deadlock detected: process 4711 waits for ShareLock"],
            ),
            (
                pbps_db::DbError::Refused("the catalog row vanished".to_owned()),
                vec!["the catalog row vanished"],
            ),
            // Its own text already ends with its source's: once, not twice
            // (#1003).
            (
                pbps_db::DbError::Connect {
                    addr: "db.test:5432".to_owned(),
                    reason: std::io::Error::new(
                        std::io::ErrorKind::ConnectionRefused,
                        "connection refused",
                    ),
                },
                vec!["cannot reach `db.test:5432`: connection refused"],
            ),
            // The same, wrapped in guidance: the guidance and the socket's
            // words each appear once.
            (
                pbps_db::DbError::Connect {
                    addr: "db.test:5432".to_owned(),
                    reason: std::io::Error::new(
                        std::io::ErrorKind::ConnectionRefused,
                        "connection refused",
                    ),
                }
                .context("add `sslmode=disable` on a network you trust"),
                vec![
                    "add `sslmode=disable` on a network you trust",
                    "cannot reach `db.test:5432`: connection refused",
                ],
            ),
        ];
        for (error, frames) in cases {
            let mut r = row("prod", "ok");
            r.detail = None;
            record_unread(&mut r, ReadStep::Catalog, operator_detail(error));
            assert_eq!(r.state, "catalog-unreadable");
            let detail = r.detail.clone().unwrap();
            // Every frame, once each, in order: nothing dropped, nothing
            // echoed by a wrapper that also printed its source.
            assert_eq!(detail, frames.join(": "));
            let human = render(std::slice::from_ref(&r));
            let json = serde_json::to_string(&output::Report::new(
                "status",
                findings(std::slice::from_ref(&r)),
                Some(&[&r]),
            ))
            .unwrap();
            for frame in &frames {
                assert!(human.contains(frame), "{frame} in {human}");
                assert!(json.contains(frame), "{frame} in {json}");
            }
        }
    }

    fn row(environment: &str, state: &'static str) -> EnvStatus {
        EnvStatus {
            environment: environment.into(),
            description: None,
            state,
            detail: None,
            last_entry: Some(7),
            last_kind: Some("apply".into()),
            applied_at: Some("2026-08-31T09:14:22.517".into()),
            git_sha: Some("bd4be7412ab9c0".into()),
            operator: Some("ci-deploy".into()),
            locked_by: None,
            lock_unknown: None,
            checked_at: "2026-08-31T09:20:00Z".into(),
            issues: Vec::new(),
            left_out: Vec::new(),
        }
    }

    /// Mid-deployment outranks drift: the operator needs `--resume`, and the
    /// drift workflow cannot finish a half-applied staged plan.
    #[test]
    fn a_staged_environment_stays_staged_when_it_also_drifts() {
        let mut r = row("prod", "staged");
        r.detail = Some("a staged apply stopped after 2 of 5 statement(s)".into());
        record_drift(&mut r, 7, "prod");
        assert_eq!(r.state, "staged");
        let detail = r.detail.as_deref().unwrap();
        assert!(detail.contains("2 of 5"), "{detail}");
        assert!(detail.contains("moved since that checkpoint"), "{detail}");
        let found = findings(&[r]);
        let ids: Vec<&str> = found.iter().map(|f| f.id.as_str()).collect();
        assert_eq!(ids, ["state.mid-deployment", "state.drift"]);
    }

    /// #1187: `--resume` passes the risk gate again, so a printed resume
    /// without `--allow` is refused for every plan with a gated class. Both
    /// the row's detail (which `--format json` carries too) and the finding's
    /// remedy name the approval.
    #[test]
    fn the_printed_resume_carries_the_approval_the_gate_asks_for_again() {
        for checksum in [None, Some("abc123")] {
            let mut r = row("prod", "ok");
            record_staged(&mut r, "prod", 1, 2, checksum);
            let detail = r.detail.clone().unwrap();
            assert!(
                detail.contains("--allow \"<approved-risk-classes>\"`"),
                "{detail}"
            );
            // A plan with no gated class fills the placeholder with nothing
            // (#1203), and the detail says so.
            assert!(detail.contains("(empty if it had none)"), "{detail}");
            let found = findings(&[r]);
            let remedy = found[0].remedy.as_deref().unwrap();
            assert!(
                remedy.contains("--allow \"<approved-risk-classes>\" --staged --resume"),
                "{remedy}"
            );
            for text in [detail.as_str(), remedy] {
                assert!(!crate::report::has_bare_placeholder(text), "{text}");
            }
        }
    }

    #[test]
    fn a_failed_staged_attempt_exposes_both_findings() {
        let mut r = row("prod", "failed");
        r.detail = Some("the last deployment attempt failed: denied".into());
        record_staged(&mut r, "prod", 2, 5, Some("abc123"));

        assert_eq!(r.state, "staged");
        let detail = r.detail.as_deref().unwrap();
        assert!(detail.contains("2 of 5"), "{detail}");
        assert!(detail.contains("attempt failed"), "{detail}");
        let found = findings(&[r]);
        let ids: Vec<&str> = found.iter().map(|f| f.id.as_str()).collect();
        assert_eq!(ids, ["state.mid-deployment", "state.failed"]);
    }

    #[test]
    fn an_ordinary_environment_is_marked_drifted() {
        let mut r = row("prod", "ok");
        record_drift(&mut r, 7, "prod");
        assert_eq!(r.state, "drift");
        assert!(r.detail.unwrap().contains("entry #7"));
    }

    #[test]
    fn a_failed_attempt_stays_visible_when_the_database_also_drifted() {
        let mut r = row("prod", "failed");
        r.detail = Some("the last deployment attempt failed: denied".into());
        record_drift(&mut r, 7, "prod");
        assert_eq!(r.state, "failed");
        let detail = r.detail.as_deref().unwrap();
        assert!(detail.contains("attempt failed"), "{detail}");
        assert!(detail.contains("no longer matches"), "{detail}");
        let found = findings(&[r]);
        let ids: Vec<&str> = found.iter().map(|f| f.id.as_str()).collect();
        assert_eq!(ids, ["state.failed", "state.drift"]);
    }

    #[test]
    fn a_failed_attempt_stays_visible_when_catalog_inspection_fails() {
        let mut r = row("prod", "failed");
        r.detail = Some("the last deployment attempt failed: denied".into());
        record_unread(
            &mut r,
            ReadStep::Catalog,
            "permission denied reading sys.tables".into(),
        );

        assert_eq!(r.state, "catalog-unreadable");
        let detail = r.detail.as_deref().unwrap();
        assert!(detail.contains("permission denied reading sys.tables"));
        assert!(detail.contains("deployment attempt failed"));
        let findings = findings(&[r]);
        let ids: Vec<&str> = findings.iter().map(|f| f.id.as_str()).collect();
        assert_eq!(ids, ["environment.unreadable", "state.failed"]);
        assert!(findings[1].message.contains("deployment attempt failed"));
    }

    #[test]
    fn an_unmanaged_refusal_reaches_findings_alongside_drift() {
        let mut r = row("prod", "ok");
        record_drift(&mut r, 7, "prod");
        record_status_issue(
            &mut r,
            "policy",
            "`unmanaged: error` sees dbo.surprise outside the managed set".into(),
        );

        let findings = findings(&[r]);
        let ids: Vec<&str> = findings.iter().map(|f| f.id.as_str()).collect();
        assert_eq!(ids, ["state.drift", "state.unmanaged-refused"]);
        assert!(findings[1].message.contains("dbo.surprise"));
    }

    /// #1845: what the scoped read refuses by name is drift to `status`, as
    /// it is to `verify`, even while the parent's checksum is unchanged and
    /// `unmanaged: ignore` reports no stray object.
    #[test]
    fn a_partition_the_scoped_read_refuses_is_drift() {
        use pbps_model::{PartitionBound, PartitionBy, PartitionOf, Table, TableName};
        let parent_name = TableName::new("app", "ev");
        let mut ids = pbps_model::IdsFile::default();
        ids.tables.insert(
            pbps_model::Uid::derived(pbps_model::UidKind::Table, "app.ev", 0),
            parent_name.clone(),
        );
        let parent = |external: bool| Table {
            partition_by: Some(PartitionBy {
                external,
                columns: vec!["id".into()],
                strategy: Default::default(),
            }),
            ..Table::default()
        };
        let partition = |own_check: bool| {
            let mut t = Table {
                partition_of: Some(PartitionOf {
                    parent: parent_name.clone(),
                    bound: PartitionBound::Default,
                    columns: Default::default(),
                }),
                ..Table::default()
            };
            if own_check {
                t.checks.insert(
                    "ck_own".into(),
                    pbps_model::CheckConstraint {
                        expression: "id > 0".into(),
                    },
                );
            }
            t
        };
        let status_of = |external: bool, part: Table| {
            let mut recorded = pbps_model::Schema::default();
            recorded
                .tables
                .insert(parent_name.clone(), parent(external));
            let entry = pbps_db::LedgerEntry {
                id: 9,
                applied_at: "2026-10-18T05:00:00.000".into(),
                snapshot: pbps_model::StateSnapshot::new(
                    pbps_model::StateKind::Apply,
                    "postgres",
                    recorded,
                    ids.clone(),
                    "ci-deploy",
                ),
            };
            let mut live = pbps_model::Schema::default();
            // A live read cannot say a parent's partitions are external; the
            // scope sets it from what is compared against.
            live.tables.insert(parent_name.clone(), parent(false));
            live.tables.insert(TableName::new("app", "ev_x"), part);
            let pulled = pbps_db::catalog::Pulled {
                schema: live,
                ..Default::default()
            };
            let external_parents = if external {
                [parent_name.clone()].into()
            } else {
                Default::default()
            };
            let scoped = pbps_diff::scope(
                &pulled.schema,
                &ids,
                &recorded_modules(&entry),
                &external_parents,
            );
            let mut r = row("prod", "ok");
            record_catalog_findings(
                &mut r,
                &entry,
                &pulled,
                &scoped,
                Ok(Default::default()),
                pbps_config::Unmanaged::Ignore,
            );
            r
        };

        // A partition nobody declared under a managed parent (#1170).
        let r = status_of(false, partition(false));
        assert_eq!(r.state, "drift", "{r:?}");
        assert!(
            r.detail.as_deref().unwrap_or_default().contains(
                "app.ev_x is a partition of the managed table app.ev and is not declared"
            ),
            "{r:?}"
        );
        // A partition of an external parent with a part of its own (#1533).
        let r = status_of(true, partition(true));
        assert_eq!(r.state, "drift", "{r:?}");
        assert!(
            r.detail
                .as_deref()
                .unwrap_or_default()
                .contains("whose partitions are external, and holds"),
            "{r:?}"
        );
        // Negative: an external partition only as its parent makes it.
        let r = status_of(true, partition(false));
        assert_eq!(r.state, "ok", "{r:?}");
    }

    /// `verify`, `status` and the `plan --db` gate read one report of the recorded objects
    /// of a kind held by name only (DEC-2855.1, #2846). The checksums leave the kind out,
    /// so `status` used to read `ok` where `verify` reads drift.
    #[test]
    fn a_recorded_text_search_object_that_is_gone_or_changed_is_drift() {
        use pbps_model::{SearchKind, SearchObject, SearchRef};
        let name = |text: &str| SearchRef::new(SearchKind::Dictionary, text.parse().unwrap());
        let dictionary = |template: &str| SearchObject::Dictionary {
            template: template.parse().unwrap(),
            options: Default::default(),
        };
        let status_of = |live: &[(&str, &str)]| {
            let mut recorded = pbps_model::Schema::default();
            recorded
                .search
                .insert(name("app.kept"), dictionary("pg_catalog.simple"));
            let entry = pbps_db::LedgerEntry {
                id: 9,
                applied_at: "2026-10-18T05:00:00.000".into(),
                snapshot: pbps_model::StateSnapshot::new(
                    pbps_model::StateKind::Apply,
                    "postgres",
                    recorded,
                    pbps_model::IdsFile::default(),
                    "ci-deploy",
                ),
            };
            let mut schema = pbps_model::Schema::default();
            for (object, template) in live {
                schema.search.insert(name(object), dictionary(template));
            }
            let pulled = pbps_db::catalog::Pulled {
                schema,
                ..Default::default()
            };
            let scoped = pbps_diff::scope(
                &pulled.schema,
                &entry.snapshot.ids,
                &recorded_modules(&entry),
                &Default::default(),
            );
            let mut r = row("prod", "ok");
            record_catalog_findings(
                &mut r,
                &entry,
                &pulled,
                &scoped,
                Ok(Default::default()),
                pbps_config::Unmanaged::Ignore,
            );
            r
        };
        let gone = status_of(&[]);
        assert_eq!(gone.state, "drift", "{gone:?}");
        assert!(
            gone.detail
                .as_deref()
                .unwrap_or_default()
                .contains("`app.kept` was recorded and is no longer in the database"),
            "{gone:?}"
        );
        let altered = status_of(&[("app.kept", "pg_catalog.synonym")]);
        assert_eq!(altered.state, "drift", "{altered:?}");
        // Negative: as recorded, and one nobody recorded beside it, are not drift.
        assert_eq!(status_of(&[("app.kept", "pg_catalog.simple")]).state, "ok");
        let extra = status_of(&[
            ("app.kept", "pg_catalog.simple"),
            ("app.made_later", "pg_catalog.simple"),
        ]);
        assert_eq!(extra.state, "ok", "{extra:?}");
    }

    /// A ledger entry that recorded an empty schema, and a catalog that has one
    /// table the entry never named.
    fn stray_table() -> (
        pbps_db::LedgerEntry,
        pbps_db::catalog::Pulled,
        pbps_diff::Scoped,
    ) {
        let entry = pbps_db::LedgerEntry {
            id: 7,
            applied_at: "2026-08-31T09:14:22.517".into(),
            snapshot: pbps_model::StateSnapshot::new(
                pbps_model::StateKind::Apply,
                "postgres",
                pbps_model::Schema::default(),
                pbps_model::IdsFile::default(),
                "ci-deploy",
            ),
        };
        let mut live = pbps_model::Schema::default();
        live.tables.insert(
            "dbo.surprise".parse().unwrap(),
            pbps_model::Table::default(),
        );
        let pulled = pbps_db::catalog::Pulled {
            baseline_evidence: None,
            schema: live,
            onboarding_notices: Vec::new(),
            catalog_notices: Vec::new(),
            extension_notices: std::collections::BTreeMap::new(),
            provided_types: std::collections::BTreeMap::new(),
            provided_classes: std::collections::BTreeMap::new(),
            warnings: Vec::new(),
            unexpressible: Vec::new(),
            limitations: Vec::new(),
            unmanaged_modules: Vec::new(),
            public_execute: Default::default(),
            owners: Default::default(),
            session_role: String::new().into(),
            unrevocable: Vec::new(),
            database_collation: None,
        };
        let scoped = pbps_diff::scope(
            &pulled.schema,
            &entry.snapshot.ids,
            &recorded_modules(&entry),
            &Default::default(),
        );
        (entry, pulled, scoped)
    }

    #[test]
    fn omitted_types_obey_the_status_unmanaged_policy() {
        use pbps_db::catalog::{Limitation, LimitationTarget};
        let (entry, mut pulled, _) = stray_table();
        pulled.schema.tables.clear();
        pulled.limitations.push(Limitation {
            target: LimitationTarget::Type(pbps_model::TableName::new("app", "_mood")),
            detail: "type name starts with `_`".into(),
        });
        let scoped = pbps_diff::scope(
            &pulled.schema,
            &entry.snapshot.ids,
            &Default::default(),
            &Default::default(),
        );
        for (policy, state, finding_id) in [
            (
                pbps_config::Unmanaged::Error,
                "policy",
                "state.unmanaged-refused",
            ),
            (pbps_config::Unmanaged::Warn, "warning", "state.unmanaged"),
            (pbps_config::Unmanaged::Ignore, "ok", ""),
        ] {
            let mut r = row("prod", "ok");
            record_catalog_findings(
                &mut r,
                &entry,
                &pulled,
                &scoped,
                Ok(Default::default()),
                policy,
            );
            assert_eq!(r.state, state, "{r:?}");
            let found = findings(&[r]);
            if policy == pbps_config::Unmanaged::Ignore {
                assert!(found.is_empty(), "{found:?}");
            } else {
                assert_eq!(found.len(), 1, "{found:?}");
                assert_eq!(found[0].id, finding_id);
                assert!(
                    found[0]
                        .message
                        .contains("type app._mood (type name starts with `_`)"),
                    "{found:?}"
                );
            }
        }
    }

    #[test]
    fn unmanaged_status_prose_shows_raw_inventory_names_once() {
        for (part, shown) in [
            (
                "a\nb\r\u{1b}[31m\\c\u{200b}",
                r"a\nb\r\u{1b}[31m\\c\u{200b}",
            ),
            ("名前_ünï", "名前_ünï"),
        ] {
            let (entry, mut pulled, _) = stray_table();
            let name = pbps_model::TableName::new("app", part);
            pulled.schema.tables = [(name, pbps_model::Table::default())].into();
            let scoped = pbps_diff::scope(
                &pulled.schema,
                &entry.snapshot.ids,
                &recorded_modules(&entry),
                &Default::default(),
            );
            let mut r = row("prod", "ok");
            record_catalog_findings(
                &mut r,
                &entry,
                &pulled,
                &scoped,
                Ok(Default::default()),
                pbps_config::Unmanaged::Warn,
            );
            let json = serde_json::to_value(&r).unwrap();
            assert_eq!(
                json["detail"],
                format!("`unmanaged: warn` sees 1 object(s) outside the managed set: app.{shown}")
            );
            assert!(render(std::slice::from_ref(&r)).contains(&format!("app.{shown}")));
            // The typed inventory is machine data; only its prose labels show names.
            let raw_names = serde_json::to_value(&scoped.unmanaged).unwrap();
            assert_eq!(raw_names[0], format!("app.{part}"));
            let findings_json = serde_json::to_value(findings(&[r])).unwrap();
            assert!(
                findings_json[0]["message"]
                    .as_str()
                    .unwrap()
                    .contains(&format!("app.{shown}"))
            );
        }
    }

    /// The row read is the last thing `status` reads, and the inventory after
    /// it needs only the catalog, which had already succeeded. A read that
    /// failed is reported beside the stray object, never instead of it.
    #[test]
    fn a_failed_row_read_keeps_an_unmanaged_object_visible() {
        let (entry, pulled, scoped) = stray_table();
        let mut r = row("prod", "ok");
        record_catalog_findings(
            &mut r,
            &entry,
            &pulled,
            &scoped,
            Err("the declared rows could not be read back: denied".into()),
            pbps_config::Unmanaged::Warn,
        );

        assert_eq!(r.state, "catalog-unreadable");
        let findings = findings(&[r]);
        let ids: Vec<&str> = findings.iter().map(|f| f.id.as_str()).collect();
        assert_eq!(ids, ["environment.unreadable", "state.unmanaged"]);
        assert!(findings[0].message.contains("denied"), "{findings:?}");
        assert!(findings[1].message.contains("dbo.surprise"), "{findings:?}");
    }

    /// The same, where the object is one `unmanaged: error` refuses: the
    /// refusal is the finding `plan --db` and `apply` will act on, and a
    /// read that failed does not lift it.
    #[test]
    fn a_failed_row_read_keeps_an_unmanaged_refusal_visible() {
        let (entry, pulled, scoped) = stray_table();
        let mut r = row("prod", "ok");
        record_catalog_findings(
            &mut r,
            &entry,
            &pulled,
            &scoped,
            Err("the recorded rows cannot be compared: two spellings".into()),
            pbps_config::Unmanaged::Error,
        );

        let findings = findings(&[r]);
        let ids: Vec<&str> = findings.iter().map(|f| f.id.as_str()).collect();
        assert_eq!(ids, ["environment.unreadable", "state.unmanaged-refused"]);
    }

    /// Negative case: the stray object is a finding only when the project asks
    /// for it, and a read that succeeded on a database that matches its entry
    /// leaves the row clean.
    #[test]
    fn a_clean_environment_stays_ok_when_the_stray_object_is_ignored() {
        let (entry, pulled, scoped) = stray_table();
        let mut r = row("prod", "ok");
        record_catalog_findings(
            &mut r,
            &entry,
            &pulled,
            &scoped,
            Ok(pbps_model::ObservedRows::default()),
            pbps_config::Unmanaged::Ignore,
        );

        assert_eq!(r.state, "ok", "{r:?}");
        assert!(r.issues.is_empty(), "{r:?}");
        assert!(findings(&[r]).is_empty());
    }

    #[test]
    fn the_table_lines_up_and_shortens_the_sha() {
        let out = render(&[row("prod", "ok"), row("staging-eu", "drift")]);
        let lines: Vec<&str> = out.lines().collect();
        assert!(lines[0].starts_with("ENVIRONMENT"), "{out}");
        assert_eq!(lines[1].len(), lines[2].len(), "columns must align:\n{out}");
        assert!(out.contains("bd4be741"), "{out}");
        assert!(!out.contains("bd4be7412ab9c0"), "{out}");
    }

    /// The finding this round found missing. A locked environment whose ledger
    /// is otherwise healthy has `state: "ok"`, so the state filter cannot see
    /// it — and the human view prints "locked by ..." in the same run. The two
    /// views disagreeing about whether an apply can start is the worst place
    /// for them to disagree.
    #[test]
    fn a_held_lock_reaches_the_findings_even_when_the_state_is_ok() {
        let mut r = row("prod", "ok");
        r.locked_by = Some("ci-deploy since 2026-08-31T09:19:00".into());
        let f = findings(&[r]);
        assert_eq!(f.len(), 1, "{f:?}");
        assert_eq!(f[0].id, "state.locked");
        assert!(f[0].message.contains("ci-deploy"), "{f:?}");
    }

    /// A lock that could not be read is not an absent lock — the same
    /// distinction `doctor` and `explain` make. Reporting the environment as
    /// free when nobody looked is the one answer this row must never give.
    #[test]
    fn a_lock_that_could_not_be_read_is_not_reported_as_no_lock() {
        let mut r = row("prod", "ok");
        r.lock_unknown = Some("permission denied on dbo.__pbps_lock".into());
        let f = findings(&[r]);
        assert_eq!(f.len(), 1, "{f:?}");
        assert_eq!(f[0].id, "state.lock-unknown");
        assert!(f[0].message.contains("permission denied"), "{f:?}");
    }

    /// What the verdict did not compare is said in both views, and leaves the
    /// state `ok` (DEC-3286.1).
    #[test]
    fn a_left_out_part_is_named_in_both_views_and_is_not_drift() {
        let mut r = row("prod", "ok");
        r.left_out = vec!["index `fuzzy` on `app.docs` was left out".into()];
        let found = findings(std::slice::from_ref(&r));
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].id, "state.left-out");
        assert_eq!(found[0].severity, output::Severity::Warning);
        assert!(found[0].message.contains("`fuzzy`"), "{found:?}");
        assert_eq!(r.state, "ok");
        assert!(render(&[r]).contains("prod: index `fuzzy` on `app.docs`"));
    }

    /// The negative case: a healthy, unlocked environment produces nothing.
    /// `status` exits 0 and a finding here would be the report crying wolf on
    /// the state it exists to confirm.
    #[test]
    fn a_healthy_unlocked_environment_produces_no_findings() {
        assert!(findings(&[row("prod", "ok")]).is_empty());
    }

    /// Both facts are independent, so both are reported: a locked environment
    /// that has also drifted is two different things an operator must act on.
    #[test]
    fn a_locked_environment_that_also_drifted_reports_both() {
        let mut r = row("prod", "drift");
        r.locked_by = Some("ci-deploy since 2026-08-31T09:19:00".into());
        let found = findings(&[r]);
        let ids: Vec<&str> = found.iter().map(|f| f.id.as_str()).collect();
        assert_eq!(ids, ["state.drift", "state.locked"]);
    }

    /// Every command this tool prints is copy-pastable or it is not printed.
    /// The `detail` strings advertise commands exactly as the remedies do, and
    /// were the one place that interpolated the environment name bare — so a
    /// name a shell would split, or one carrying a metacharacter, produced a
    /// line that does the wrong thing when pasted.
    #[test]
    fn a_command_inside_a_detail_quotes_the_environment_like_every_other() {
        // Only the drift path is reachable without a connection; the staged
        // detail is built inside `one()`. Asserting a hand-built string for it
        // would test the test, so that one is left to inspection — the two call
        // sites are a few lines apart and go through the same helper.
        let mut r = row("US West", "ok");
        record_drift(&mut r, 7, "US West");
        let detail = r.detail.unwrap();
        assert!(
            detail.contains("--env \"US West\""),
            "a name a shell would split must be quoted: {detail}"
        );

        // A name no spelling can carry becomes the placeholder rather than a
        // command that would run something when pasted.
        let mut r = row("prod&rm", "ok");
        record_drift(&mut r, 7, "prod&rm");
        let detail = r.detail.unwrap();
        assert!(
            detail.contains("--env \"<environment>\""),
            "an unquotable name must not be interpolated: {detail}"
        );
    }

    /// A short sha must not panic the slice that shortens a long one.
    #[test]
    fn a_short_sha_survives() {
        let mut r = row("prod", "ok");
        r.git_sha = Some("abc".into());
        assert!(render(&[r]).contains("abc"));
    }

    /// The recorded commit is database text. Shown, it is escaped and cut
    /// before the escape, so a character is never cut in half; the JSON keeps
    /// what was recorded (#2084).
    #[test]
    fn a_recorded_sha_is_shown_escaped_and_the_json_keeps_it() {
        let hostile = "ab\n\r\u{1b}[31mred\u{9b}2J";
        let mut r = row("prod", "ok");
        r.git_sha = Some(hostile.into());
        let out = render(std::slice::from_ref(&r));
        assert!(
            !out.chars().any(|c| c.is_control() && c != '\n'),
            "a raw control character in {out:?}"
        );
        assert_eq!(out.lines().count(), 2, "a value started a line:\n{out}");
        assert!(out.contains("ab\\n\\r\\u{1b}[31"), "{out}");
        let json = serde_json::to_string(&r).unwrap();
        assert!(
            json.contains(&serde_json::to_string(hostile).unwrap()),
            "{json}"
        );
        // Negative: a long Unicode sha is cut at a character, not a byte, and
        // is not rewritten.
        r.git_sha = Some("名前_ünï_0123456789".into());
        let out = render(&[r]);
        assert!(
            out.contains("名前_ünï_0 ") && !out.contains("名前_ünï_01"),
            "{out}"
        );
    }

    #[test]
    fn a_missing_value_shows_a_dash_not_a_blank() {
        let mut r = row("prod", "unreachable");
        r.applied_at = None;
        r.git_sha = None;
        r.operator = None;
        let out = render(&[r]);
        assert!(out.contains(" -  "), "{out}");
    }

    /// A lock is either an apply in flight or one that died; either way it is
    /// the first thing an operator needs before they start typing.
    #[test]
    fn a_lock_is_called_out_under_the_table() {
        let mut r = row("prod", "ok");
        r.locked_by = Some("ci-deploy since 2026-08-31T09:19:00".into());
        let out = render(&[r]);
        assert!(out.contains("locked by ci-deploy"), "{out}");
    }

    /// The JSON shape is what anyone rendering their own view depends on.
    #[test]
    fn json_omits_absent_fields_rather_than_nulling_them() {
        let mut r = row("prod", "ok");
        r.git_sha = None;
        let json = serde_json::to_string(&r).unwrap();
        assert!(!json.contains("git_sha"), "{json}");
        assert!(json.contains(r#""state":"ok""#), "{json}");
        assert!(json.contains(r#""environment":"prod""#), "{json}");
    }
}
