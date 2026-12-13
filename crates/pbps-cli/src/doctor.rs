//! `pbps doctor` — is this project, and this environment, ready (SPEC §14.1)?
//!
//! # The problem it solves
//!
//! Connection, engine edition, paths and ledger readiness each used
//! to fail later, at a different command, one at a time. A user setting pbps up
//! against their first database learned about them in the order the commands
//! happened to need them — often across five runs and two days, each ending in a
//! message about a different subsystem.
//!
//! # Two rules it keeps
//!
//! **It reimplements nothing.** The declaration checks are
//! [`crate::validate_findings`], the same function `validate` runs. A readiness
//! command that disagreed with `validate` about whether the declarations are
//! valid would be worse than one that never looked.
//!
//! **It writes nothing.** This is the command someone runs when they are not yet
//! sure what they are pointed at, which is quite possibly production. So the
//! server is only asked, and the ledger is read rather than created.
//!
//! **It does not predict what the deployment account may do** (DEC-3443.1). It
//! shows the account it connected as and checks nothing about its privileges:
//! the engine checks each statement, and `apply` reports what it refuses. What
//! the account needs is written down once, in SPEC 9.5.
//!
//! The one thing it reads of a managed table's rows is whether one is there
//! (#1789, DEC-1789.2): a range-partitioned table whose series is about to run
//! out, and a DEFAULT partition holding rows of a partition not created yet,
//! are warnings. A plan reads no data (SPEC 7.2), so they are `doctor`'s.

use pbps_config::Project;
use pbps_db::Conn;
#[cfg(all(test, unix))]
use pbps_db::fingerprint::FingerprintKey;

use crate::{db, output};

/// A path projection, deliberately before any declaration/identity/DB read.
#[derive(serde::Serialize, schemars::JsonSchema)]
pub struct InputPaths {
    pub mode: InputPathMode,
    pub project_file: String,
    pub declarations: String,
    pub identity_dir: String,
}

#[derive(serde::Serialize, schemars::JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum InputPathMode {
    PathsOnly,
}

// The default report stays byte-shape compatible. Only the explicit new flag
// selects the path projection; zero table counts would falsely imply a load.
#[derive(serde::Serialize, schemars::JsonSchema)]
#[serde(untagged)]
#[allow(dead_code)]
pub enum DoctorData {
    Readiness(Diagnosis),
    Paths(InputPaths),
}

pub fn input_paths(project: &Project, json: bool) -> anyhow::Result<()> {
    let data = InputPaths {
        mode: InputPathMode::PathsOnly,
        project_file: project.config_file().display().to_string(),
        declarations: project.schema_dir().display().to_string(),
        identity_dir: project.ids_dir().display().to_string(),
    };
    if json {
        output::Report::new("doctor", Vec::new(), Some(data)).emit_json()
    } else {
        println!(
            "Project: {}\nDeclarations: {}\nIdentity: {}",
            data.project_file, data.declarations, data.identity_dir
        );
        Ok(())
    }
}

/// Everything `doctor` learned, for `--format json`.
#[derive(serde::Serialize, schemars::JsonSchema)]
pub struct Diagnosis {
    pub project_file: String,
    pub declarations: String,
    pub identity_dir: String,
    pub dialect: &'static str,
    pub tables: usize,
    pub modules: usize,
    /// Whether git is available: the default baseline and the operator name both
    /// come from it.
    pub git: bool,
    pub environments: Vec<EnvDiagnosis>,
}

#[derive(serde::Serialize, schemars::JsonSchema)]
pub struct EnvDiagnosis {
    pub environment: String,
    /// `ready`, `mid-deployment`, `uninitialized`, `locked`, `lock-unknown`,
    /// `unreachable`, `unreadable` (connected, but the ledger could not be
    /// read), `catalog-unreadable` (the ledger read, but the database's
    /// schemas did not) or `unconfigured`.
    pub state: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub server_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub edition: Option<String>,
    /// The account the connection runs as, shown and not checked (DEC-3443.1).
    /// Absent where the engine has no accounts, or the question failed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    /// Whether `strategy: online` can be honoured here (ADR-0003 decision 3).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub supports_online: Option<bool>,

    /// Whether this server accepts `CREATE OR ALTER`, which every module
    /// statement depends on (ADR-0002).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub supports_create_or_alter: Option<bool>,
    /// Advisory resolver requirements observed on this target. No resolver is
    /// contacted or provisioned, and no compatibility or binding is certified.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolver: Option<pbps_db::resolver::Discovery>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolver_discovery_unknown: Option<String>,
    /// Declared schemas this database does not have.
    ///
    /// Nothing in the tool emits `CREATE SCHEMA`, so a plan declaring
    /// `app.customer` against a database with no `app` fails on its first
    /// statement. Empty also where the question failed, which `state` and an
    /// `environment.unreadable` finding then say.
    ///
    /// `default` beside `skip_serializing_if`, on a type that is only ever
    /// serialized: it is what tells `schemars` the field is optional. Without
    /// it the published schema *required* a field the good news omits, so the
    /// envelope a healthy `doctor` prints failed its own contract
    /// (DECISIONS 223).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub absent_schemas: Vec<String>,

    /// Set when the version or edition could not be read, so an absent
    /// `supports_create_or_alter` means "not determined" rather than "fine".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub server_capabilities_unknown: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,

    /// The name this environment can be handed back as, after `--env`, and
    /// `None` when the caller named a database with `--db`.
    ///
    /// Separate from `environment`, which is what to *print*: for a `--db`
    /// target that is `db::redact`'s `server/database`, which is not a name
    /// `pbps.yml` knows, so a remedy spelling `--env` with it cannot be run
    /// (DECISIONS 197). Not serialized: for an `--env` target it repeats
    /// `environment`, and for a `--db` one there is nothing to say — the
    /// envelope stays as it was.
    #[serde(skip)]
    env_name: Option<String>,

    /// What the check of the ledger's tables against what pbps creates
    /// established (issue #313): its differences, reported as
    /// `ledger.untrusted`, or that it could not run, reported as
    /// `ledger.unknown` (#853). Not serialized: the finding carries it, and
    /// the envelope's published schema stays as it was.
    #[serde(skip)]
    ledger: LedgerCheck,

    /// Why the database's schemas could not be read, or `None` where they
    /// were, or nothing was asked. Not serialized: `detail` and the finding
    /// carry it.
    #[serde(skip)]
    #[schemars(skip)]
    schemas_unread: Option<String>,

    /// What the partitioned parents' runway and DEFAULT questions found
    /// (#1789, DEC-1789.2). Not serialized, like the ledger check: the
    /// findings carry it, and the published schema stays as it was.
    #[serde(skip)]
    #[schemars(skip)]
    partitions: PartitionCheck,

    /// For a database with no ledger, what it holds of the declarations, as
    /// the `state.uninitialized` note says it (#3096, DEC-3096.3). `None` for
    /// one that holds none, or that has a ledger. Not serialized, like the
    /// partitions: the finding carries it.
    #[serde(skip)]
    #[schemars(skip)]
    no_ledger: Option<String>,
}

/// What asking the partitioned parents established. Absent, empty and
/// unreadable are three different things here too: a parent the question
/// found nothing to say about is in no list, and one that could not be read
/// is a finding of its own.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
enum PartitionCheck {
    /// Nothing was asked: the project declares no such parent, or the
    /// environment was never reached.
    #[default]
    NotChecked,
    Checked(pbps_db::doctor::RunwayReport),
    /// Asking stopped before any parent was answered, for this reason.
    Unreadable(String),
}

/// What the ledger check established. One of three, because they need three
/// different answers: a difference established is a ledger no command will
/// write to, and its remedy is to restore or replace it; a check that could
/// not run established nothing, and that remedy would destroy a healthy
/// ledger on the strength of a dropped connection (#853). Absent, empty and
/// unreadable are three different things.
#[derive(Debug, Clone, PartialEq, Eq)]
enum LedgerCheck {
    /// Nothing was asked: the environment was never reached.
    NotChecked,
    /// The check ran; these are the differences it found, none if it found
    /// none.
    Checked(Vec<String>),
    /// The check could not run, for this reason — source-free, as
    /// [`crate::engine::ledger_safe_reason`] renders it.
    Unreadable(String),
}

impl LedgerCheck {
    fn of(result: Result<Vec<String>, pbps_db::DbError>) -> Self {
        match result {
            Ok(problems) => Self::Checked(problems),
            Err(error) => Self::Unreadable(crate::engine::ledger_safe_reason(&error.into())),
        }
    }
}

impl EnvDiagnosis {
    /// A diagnosis of an environment nothing has been read from yet.
    ///
    /// Every field is the value that means **not determined**, which is what
    /// makes this safe to share between the three callers: the type already
    /// distinguishes "not determined" from "none" everywhere it matters
    /// (`server_capabilities_unknown` beside an absent `supports_*`), so
    /// starting from here cannot make an unread answer look like a good one.
    /// Written out three times before, which is three places to forget a new
    /// field in — and forgetting one here means shipping a default, not a
    /// compile error.
    fn unknown(environment: String, env_name: Option<String>, state: &'static str) -> Self {
        Self {
            environment,
            env_name,
            state,
            server_version: None,
            edition: None,
            account: None,
            supports_online: None,
            supports_create_or_alter: None,
            resolver: None,
            resolver_discovery_unknown: None,
            absent_schemas: Vec::new(),
            server_capabilities_unknown: None,
            detail: None,
            ledger: LedgerCheck::NotChecked,
            schemas_unread: None,
            partitions: PartitionCheck::NotChecked,
            no_ledger: None,
        }
    }

    /// The environment whose connection string could not be resolved at all.
    ///
    /// Distinct from `unreachable`: nothing was attempted, because there was
    /// nothing to attempt it against. An unset `url_env` variable is the
    /// commonest first-run problem there is, and it has its own remedy.
    fn unconfigured(environment: String, env_name: Option<String>, detail: String) -> Self {
        Self {
            detail: Some(detail),
            ..Self::unknown(environment, env_name, "unconfigured")
        }
    }

    /// Adds a cause to `detail` beside what is already there.
    ///
    /// `detail` is one slot that several independent reads write to. Assigned,
    /// a failed lock read wrote over the cause of a failed catalog read a few
    /// lines above it, and only the second survived into the human view and
    /// the JSON. Every write in `examine` goes through here so there is no
    /// second spelling that overwrites (`status` keeps its causes the same
    /// way).
    fn note(&mut self, cause: String) {
        append_cause(&mut self.detail, cause);
    }

    /// Whether `doctor` could not finish checking this environment (any of the
    /// seven unanswerable states/reads).
    fn is_unanswerable(&self) -> bool {
        matches!(
            self.state,
            "unreachable" | "unreadable" | "unconfigured" | "lock-unknown"
        ) || self.schemas_unread.is_some()
            || matches!(self.ledger, LedgerCheck::Unreadable(_))
            || self.server_capabilities_unknown.is_some()
            || self.resolver_discovery_unknown.is_some()
    }
}

/// One target named on the command line, resolved or not.
///
/// The resolution is carried rather than unwrapped by the caller because
/// failing to resolve is itself something `doctor` diagnoses: an unset
/// `url_env` variable is the commonest first-run problem, and it has a finding
/// and a remedy here.
pub struct Requested {
    /// The `--env` name, when that is how the target was given.
    pub name: Option<String>,
    pub target: anyhow::Result<db::Target>,
}

/// Key diagnosis observes only the requested environments (DEC-964.1).
mod keys;
#[cfg(all(test, unix))]
use keys::fingerprint_key_findings;

pub fn cmd_doctor(project: &Project, one: Option<Requested>, json: bool) -> anyhow::Result<()> {
    let dialect = output::or_unanswerable(
        "doctor",
        json,
        "project.unsupported-dialect",
        crate::dialect(project),
    )?;
    let (mut findings, counts) = crate::validate_findings(project, dialect.as_ref(), None);
    // Read once for the whole estate, like the declarations: it is the
    // project's own identity mapping, unaffected by which environment is
    // being asked about. What changes per environment is which physical name
    // each uid currently has *there* — that half comes from each
    // environment's own recorded state (DECISIONS 439).
    let ids = crate::read_ids(project).unwrap_or_default();
    // Declarations that do not load leave nothing to ask about, which is not a
    // silence: they are already reported as findings above.
    let loaded = crate::load_quiet(project).ok();
    let declared = Declared {
        schemas: loaded
            .as_ref()
            .map(|loaded| declared_schemas(&loaded.schema))
            .unwrap_or_default(),
        ids,
        partitioned: loaded
            .as_ref()
            .map(|loaded| pbps_db::doctor::PartitionedParent::all(&loaded.schema))
            .unwrap_or_default(),
        partition_runway: project
            .config
            .partition_runway
            .as_ref()
            .map(pbps_config::PartitionRunway::text),
        loaded,
        dialect: project.config.dialect,
    };

    // "No identity yet, the first plan mints one" is true of a fresh project,
    // and only of one: a tree that cannot be read is the finding above, not news.
    if matches!(crate::ids_store::read_opt(project), Ok(None)) {
        findings.push(
            output::Finding::note(
                "project.no-identity-file",
                "no identity tree yet; the first `pbps plan` mints one",
            )
            .at(project.ids_dir(), None)
            .remedy("pbps plan"),
        );
    }
    let root = project.root();
    let git = db::in_checkout(root);
    if !git {
        // A warning rather than an error: an air-gapped host applying an
        // exported plan legitimately has no checkout (see `db::git_sha`). What
        // it costs is the default baseline and a real operator name, and the
        // user should hear that before the ledger records "unknown".
        findings.push(output::Finding::warning(
            "project.no-git",
            "not inside a git checkout: `plan` has no default baseline (pass --base) and the \
             ledger will record the operator as `unknown`",
        ));
    } else if db::git_sha(root).is_none() {
        // A checkout with no commits: the remedy is the first commit, not
        // installing git, and conflating the two sends the user to the wrong
        // place.
        findings.push(
            output::Finding::note(
                "project.no-commits",
                "this checkout has no commits yet, so `plan`'s default baseline is empty and \
                 everything reads as newly created",
            )
            .remedy("git add -A && git commit"),
        );
    }

    // The fingerprint key is checked without a connection, for the requested
    // environment or, with no target, for every configured one: a `--db`
    // target names no environment and so no key.
    let project_driver = db::driver_for(project.config.dialect);
    let mut render_driver = project_driver;
    findings.extend(keys::for_request(project, one.as_ref(), project_driver));

    let mut environments = Vec::new();
    if let Some(Requested { name, target }) = one {
        // The engine the remedies speak for: the one connected to, and the
        // project's own when no connection could even be formed.
        let driver = target.as_ref().map_or(project_driver, |t| t.driver());
        render_driver = driver;
        let d = match target {
            Ok(target) => {
                // Named by the environment when there is one, and by the
                // *redacted* label otherwise — `db::redact` gives
                // server/database, never the connection string CI passed in.
                // The name is kept as well as printed: only it can go back
                // after `--env` in a remedy (DECISIONS 197).
                let label = name.clone().unwrap_or_else(|| target.label.clone());
                let rt =
                    output::or_unanswerable("doctor", json, "runtime.unavailable", db::runtime())?;
                rt.block_on(examine(
                    &label,
                    name.as_deref(),
                    target.connection(),
                    target.driver(),
                    &declared,
                ))
            }
            Err(e) => EnvDiagnosis::unconfigured(
                name.clone()
                    .unwrap_or_else(|| "the given target".to_owned()),
                name,
                format!("{e:#}"),
            ),
        };
        findings.extend(env_findings(
            &d,
            counts.modules > 0,
            dialect.as_ref(),
            driver,
        ));
        environments.push(d);
    } else if project.config.environments.is_empty() {
        findings.push(
            output::Finding::warning(
                "project.no-environments",
                "no environments are configured, so nothing connected can be checked",
            )
            .remedy("add `environments:` to pbps.yml with `url_env:` naming the variable"),
        );
    } else {
        let names: Vec<String> = project.config.environments.keys().cloned().collect();
        // Refused before connecting rather than after: the failure is about the
        // project, not the environment, and reporting it once beats reporting it
        // per environment.
        let rt = output::or_unanswerable("doctor", json, "runtime.unavailable", db::runtime())?;
        for name in names {
            let d = match project.connection_string(&name) {
                // Every environment here is a key of `pbps.yml`, so each one is
                // a name a remedy may hand back after `--env`.
                Ok(conn) => rt.block_on(examine(
                    &name,
                    Some(&name),
                    &conn,
                    db::driver_for(project.config.dialect),
                    &declared,
                )),
                // Each environment is examined independently. One misconfigured
                // variable must not cost the operator the other five answers —
                // being able to see the whole estate at once is what makes this
                // command worth running before a deployment.
                Err(e) => {
                    EnvDiagnosis::unconfigured(name.clone(), Some(name.clone()), e.to_string())
                }
            };
            findings.extend(env_findings(
                &d,
                counts.modules > 0,
                dialect.as_ref(),
                db::driver_for(project.config.dialect),
            ));
            environments.push(d);
        }
    }

    let report = output::Report::new(
        "doctor",
        findings,
        Some(Diagnosis {
            project_file: project.config_file().display().to_string(),
            declarations: project.schema_dir().display().to_string(),
            identity_dir: project.ids_dir().display().to_string(),
            dialect: counts.dialect,
            tables: counts.tables,
            modules: counts.modules,
            git,
            environments,
        }),
    );

    // Marked before it is printed, so the JSON and the exit code say the same
    // thing: the converter in `scripts/` maps `result` straight to its own exit
    // code, and a report that read `findings` while the process exited 1 would
    // route an unreachable database to the author of the schema change.
    let report = if unanswerable(&report) > 0 {
        report.unanswerable()
    } else {
        report
    };

    if json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        print!("{}", render(&report, render_driver));
    }
    outcome(&report)
}

fn is_unanswerable_finding(f: &output::Finding) -> bool {
    f.severity == output::Severity::Error
        && matches!(
            f.id.as_str(),
            "environment.unreachable"
                | "state.unreadable"
                | "environment.unconfigured"
                | "environment.unreadable"
                | "ledger.unknown"
                | "state.lock-unknown"
                | "server.capabilities-unknown"
                | "resolver.discovery-unknown"
        )
}

/// How many environments could not be checked (not how many findings).
fn unanswerable(report: &output::Report<Diagnosis>) -> usize {
    if let Some(diagnosis) = &report.data {
        let count = diagnosis
            .environments
            .iter()
            .filter(|env| env.is_unanswerable())
            .count();
        if count > 0 {
            return count;
        }
    }
    // No environment is marked, yet a finding says a check went unanswered:
    // count the findings, so the exit code never reads that as "all checked".
    report
        .findings
        .iter()
        .filter(|f| is_unanswerable_finding(f))
        .count()
}

/// Which of the three exit codes this report ends on (SPEC §9.8).
///
/// The default — any error finding means 2 — is wrong for this one command.
/// `doctor` asks "is this environment ready", and for an unreachable or
/// unconfigured target it did not *answer* that question: it could not look.
/// That is exit 1, "the command could not answer", and the distinction is the
/// whole reason the three codes exist — a pipeline running `doctor --env prod`
/// must route a firewall or a missing credential to whoever runs CI, not to the
/// author of the schema change.
///
/// Everything else it found — invalid declarations, a schema the database
/// lacks, an environment mid-deployment — it found by looking, so those stay
/// at 2.
fn outcome(report: &output::Report<Diagnosis>) -> anyhow::Result<()> {
    let unanswerable = unanswerable(report);
    if unanswerable > 0 {
        // The detail is already in the report above; this line is what `main`
        // prints after "error:", so it names the count rather than repeating one
        // environment's message as though it were the only one.
        anyhow::bail!("{unanswerable} environment(s) could not be checked; see the report above");
    }
    report.outcome()
}

/// The schemas the declarations need the database to have: those of declared
/// tables, their history tables and modules, and those a declared role grant
/// names, directly or through its target.
fn declared_schemas(schema: &pbps_model::Schema) -> Vec<String> {
    // No `..`: a new kind must say here whether its schema is one to ask about
    // (#2878).
    let pbps_model::Schema {
        tables,
        modules,
        roles,
        // Not asked here today.
        types: _,
        search: _,
        sequences: _,
        // A package lives in no schema.
        extensions: _,
        // A type's comment is no object of its own.
        type_descriptions: _,
    } = schema;
    let mut out: std::collections::BTreeSet<String> =
        tables.keys().map(|t| t.schema.clone()).collect();
    out.extend(modules.keys().map(|m| m.schema().to_owned()));
    // A history table is created in its own schema, which may be another
    // (#1176): the same `CREATE TABLE` needs it to exist.
    out.extend(tables.values().filter_map(|t| {
        t.system_time
            .as_ref()
            .and_then(|st| st.versioning.as_ref())
            .map(|v| v.history.schema.clone())
    }));
    for target in roles.values().flat_map(|role| role.grants.keys()) {
        out.insert(match target {
            pbps_model::GrantTarget::Object(o) => o.schema.clone(),
            pbps_model::GrantTarget::Routine(r) => r.name.schema.clone(),
            pbps_model::GrantTarget::Sequence(c) => c.table.schema.clone(),
            pbps_model::GrantTarget::Schema(s) => s.clone(),
        });
    }
    out.into_iter().collect()
}

/// Adds a cause to a slot beside what is already there.
///
/// The version read and the edition read fail independently and each has a
/// cause; assigned, the second wrote over the first, and the finding they
/// share carried one reason for two failures. The one spelling of "keep
/// what an earlier read established": `EnvDiagnosis::note` goes through it
/// for `detail`, and it is joined the way `status` joins its causes, so the
/// two commands read alike.
fn append_cause(slot: &mut Option<String>, cause: String) {
    match slot {
        Some(existing) => {
            existing.push_str(" — ");
            existing.push_str(&cause);
        }
        None => *slot = Some(cause),
    }
}

/// What the connected questions need from the declarations, read once for the
/// whole estate.
///
/// One value rather than parameters travelling together: they are derived from
/// the same load and are handed on unchanged to every environment.
struct Declared {
    /// The schemas the declarations need ([`declared_schemas`]).
    schemas: Vec<String>,
    /// The project's own identity mapping (declared name -> uid), read once.
    ///
    /// Every name the declarations hold is the declared one — the name a
    /// pending rename has not necessarily reached in any given environment
    /// yet. This is the other half of resolving it to the name an environment
    /// actually has (DECISIONS 439).
    ids: pbps_model::IdsFile,
    /// The RANGE-partitioned parents whose runway is asked about, and the
    /// ranges the declarations give them (#1789, DEC-1789.2).
    partitioned: Vec<pbps_db::doctor::PartitionedParent>,
    /// `partition_runway:` as written, or `None` for the default.
    partition_runway: Option<String>,
    /// The declarations themselves, for what a database with no ledger holds
    /// of them. `None` when they do not load.
    loaded: Option<pbps_load::Loaded>,
    dialect: pbps_config::DialectName,
}

/// Everything one environment can be asked without writing to it.
async fn examine(
    name: &str,
    env_name: Option<&str>,
    connection: &str,
    driver: pbps_db::Driver,
    declared: &Declared,
) -> EnvDiagnosis {
    // `unreachable` until a connection says otherwise: every early return below
    // is a database that could not be read, and the state each of them leaves
    // behind has to say so rather than inherit an optimistic default.
    let mut d = EnvDiagnosis::unknown(
        name.to_owned(),
        env_name.map(ToOwned::to_owned),
        crate::engine::ReadStep::Connect.failed_state(),
    );
    let mut conn = match Conn::connect(driver, connection).await {
        Ok(c) => c,
        Err(e) => {
            // `redact` has already reduced the label; the driver's own message
            // names an address and a cause, never the string it was given.
            d.note(e.to_string());
            return d;
        }
    };

    // `.ok()` and `if let Ok` would be the third instance in this function of
    // an error read as good news: with the version or the capabilities
    // unread, `supports_create_or_alter` is never computed, so the 2016-SP1
    // gate does not run — and `doctor` could still say `ready` for a server
    // that will reject every module statement in the plan.
    match crate::engine::server_version(&mut conn).await {
        Ok(v) => d.server_version = Some(v),
        Err(e) => append_cause(&mut d.server_capabilities_unknown, format!("{e}")),
    }
    // The version is handed on because on one engine the version *and* the
    // edition together decide `supports_create_or_alter` (see the seam).
    match crate::engine::capabilities(&mut conn, d.server_version.as_deref()).await {
        Err(e) => append_cause(&mut d.server_capabilities_unknown, format!("{e}")),
        Ok(caps) => {
            d.supports_online = Some(caps.supports_online);
            d.supports_create_or_alter = caps.supports_create_or_alter;
            // `None` is an engine with one edition, and the report then
            // simply has no edition line; a read that failed is the `Err`
            // above, with its cause.
            d.edition = caps.edition;
        }
    }
    // Shown and not checked, so a question that failed leaves it out and says
    // nothing about readiness (DEC-3443.1).
    d.account = crate::engine::account(&mut conn).await.ok().flatten();
    if crate::engine::has_resolver(driver) {
        match crate::engine::resolver_discovery(&mut conn).await {
            Ok(discovery) => d.resolver = Some(discovery),
            Err(error) => {
                // Catalog diagnostics are not allowed to echo source supplied by
                // the server. Preserve a source-free cause/code, as ledger does.
                d.resolver_discovery_unknown =
                    Some(crate::engine::ledger_safe_reason(&error.into()));
            }
        }
    }
    // Before the ledger is written to, the question `ensure_tables` refuses
    // on (issue #313). A check that could not run is not a clean ledger.
    d.ledger = LedgerCheck::of(crate::engine::ledger_problems(&mut conn).await);
    // The declared schemas this database does not have. A read that failed is
    // not "none absent": the cause is kept and the answer is undetermined.
    match crate::engine::absent_schemas(&mut conn, &declared.schemas).await {
        Ok(absent) => d.absent_schemas = absent,
        Err(e) => {
            let why = e.to_string();
            d.note(format!("could not read the database's schemas: {why}"));
            d.schemas_unread = Some(why);
        }
    }

    // The partitioned parents' runway and DEFAULT rows (#1789, DEC-1789.2):
    // two advisory questions, so a failure to ask them is a warning of its
    // own and never a reason the environment is not ready.
    if !declared.partitioned.is_empty() {
        let ask = pbps_db::doctor::RunwayAsk {
            parents: &declared.partitioned,
            horizon: declared.partition_runway.as_deref(),
        };
        d.partitions = match crate::engine::partition_runway(&mut conn, &ask, &declared.ids).await {
            Ok(report) => PartitionCheck::Checked(report),
            Err(error) => PartitionCheck::Unreadable(error.to_string()),
        };
    }

    // The ledger last, because it is the only question whose answer changes
    // between two runs a minute apart, and it is the one that decides the state.
    //
    // The lock is asked **first**, ahead of `is_initialized`. It used to be
    // asked only when the state table existed, because `lock_holder` selected
    // from `__pbps_lock` unconditionally and a never-initialized database has
    // neither table. It now checks for its own table and answers `None`, so the
    // ordering that guarded against that is no longer needed — and it was
    // hiding the half-present ledger this command already reports on elsewhere:
    // `dbo.__pbps_state` dropped by hand while a live lock survives. `doctor`
    // called that "uninitialized" and could exit 0, with the next apply blocked
    // by a lock nothing had mentioned.
    let lock = crate::engine::lock_holder(&mut conn).await;
    d.state = match lock {
        // A lock this could not read is not an absent lock. Falling through
        // here let a denied or damaged `__pbps_lock` be reported as `ready` —
        // `doctor` saying no deployment is active without ever having
        // established it.
        Err(e) => {
            d.note(format!("could not read the deployment lock: {e}"));
            "lock-unknown"
        }
        Ok(Some(lock)) => {
            d.note(format!(
                "held by {} since {}; an apply is running, or one died without releasing",
                lock.locked_by, lock.locked_at
            ));
            "locked"
        }
        Ok(None) => match crate::engine::is_initialized(&mut conn).await {
            Ok(false) => {
                d.no_ledger = held_without_ledger(&mut conn, connection, driver, declared).await;
                "uninitialized"
            }
            Ok(true) => match crate::engine::latest(&mut conn).await {
                Ok(Some(entry)) if entry.snapshot.staged.is_some() => {
                    let p = entry.snapshot.staged.as_ref().expect("just matched");
                    d.note(format!(
                        "a staged apply stopped after {} of {} statement(s)",
                        p.completed, p.total
                    ));
                    "mid-deployment"
                }
                Ok(Some(_)) => "ready",
                Ok(None) => "uninitialized",
                // The connection above succeeded, so a ledger that cannot be
                // read is not an unreachable environment (#1817).
                Err(e) => {
                    d.note(format!("could not read the ledger: {e}"));
                    crate::engine::ReadStep::Ledger.failed_state()
                }
            },
            Err(e) => {
                d.note(format!("could not read the ledger: {e}"));
                crate::engine::ReadStep::Ledger.failed_state()
            }
        },
    };
    // `ready` claims the catalog too. A state the ledger or the lock decided
    // says more than this one, and keeps its name (DEC-3216.1).
    if d.schemas_unread.is_some() && d.state == "ready" {
        d.state = crate::engine::ReadStep::Catalog.failed_state();
    }
    d
}

/// What a database with no ledger holds of the declarations, said as
/// `NoLedger` says it (DEC-3096.3), or `None` when it holds none.
///
/// Declarations that do not load are an answer of their own, not an empty
/// database: they are already a finding above, and this note says the
/// question went unasked.
async fn held_without_ledger(
    conn: &mut Conn,
    connection: &str,
    driver: pbps_db::Driver,
    declared: &Declared,
) -> Option<String> {
    let read = match &declared.loaded {
        Some(loaded) => {
            let dialect = crate::dialect_for(declared.dialect);
            // `load_quiet` keeps a routine's argument types as declared, and
            // the catalog spells them as the engine does: unnormalized, a
            // PostgreSQL `app.f(int)` matches no `app.f(integer)` and a
            // database holding it reads as empty. The other commands read through `load`, which
            // normalizes the same way and refuses a collision with this text.
            let mut loaded = loaded.clone();
            let collisions = crate::routine_ids_as_the_dialect_spells_them(
                &mut loaded.schema,
                &mut loaded.hints,
                dialect.as_ref(),
            );
            if collisions.is_empty() {
                let target = crate::db::target_from_connection(connection, driver);
                crate::deploy::held_objects(conn, &loaded, &declared.ids, dialect.as_ref(), &target)
                    .await
            } else {
                Err(anyhow::anyhow!(
                    "the declarations have {} problem(s)",
                    collisions.len()
                ))
            }
        }
        None => Err(anyhow::anyhow!("the declarations do not load")),
    };
    crate::deploy::NoLedger::from_read(read).described(None)
}

/// How a remedy names this environment on the command line.
///
/// `baseline`, `apply` and `unlock` each require exactly one of `--db` and
/// `--env`, so a remedy without one fails the moment it is pasted. Which one it
/// may be is not the diagnosis's display name: for a `--db` target that name is
/// `db::redact`'s `server/database`, and `--env` takes a key of `pbps.yml`, so
/// spelling it there produced a command that resolves to nothing. The caller
/// who gave a connection string is handed the flag they used, with the string
/// itself left as a placeholder — it carries the password, and this text goes
/// to CI logs and tickets (DECISIONS 197).
fn target_arg(d: &EnvDiagnosis) -> String {
    match &d.env_name {
        // Quoted: an environment name is a YAML map key, so `US West` is valid
        // and interpolated verbatim becomes two arguments.
        Some(name) => format!("--env {}", crate::report::env_arg(name)),
        None => format!("--db {}", crate::report::placeholder("connection string")),
    }
}

fn env_findings(
    d: &EnvDiagnosis,
    declares_modules: bool,
    dialect: &dyn pbps_dialect::Dialect,
    driver: pbps_db::Driver,
) -> Vec<output::Finding> {
    let mut out = Vec::new();
    match d.state {
        // Unreachable and unconfigured are errors: this is the command whose
        // whole job is to answer "can I deploy from here", and it cannot.
        "unreachable" => out.push(
            output::Finding::error(
                "environment.unreachable",
                format!(
                    "{}: {}",
                    d.environment,
                    d.detail.as_deref().unwrap_or("cannot connect")
                ),
            )
            .remedy(crate::engine::unreachable_remedy(driver)),
        ),
        // Unanswerable like `unreachable`, but the server answered: what failed
        // is reading its ledger, so the remedy is to look at the ledger, not at
        // the network (#1817).
        "unreadable" => out.push(
            output::Finding::error(
                "state.unreadable",
                format!(
                    "{}: {}",
                    d.environment,
                    d.detail
                        .as_deref()
                        .unwrap_or("the ledger could not be read")
                ),
            )
            .remedy(format!("pbps state list {}", target_arg(d))),
        ),
        "unconfigured" => out.push(output::Finding::error(
            "environment.unconfigured",
            format!(
                "{}: {}",
                d.environment,
                d.detail.as_deref().unwrap_or("no connection string")
            ),
        )),
        // Not an error: a database pbps has never touched is the ordinary state
        // of the environment someone is about to adopt, and telling them it is
        // broken would be wrong on their first run.
        // A note still when it holds declared objects: whether its ledger was
        // removed is not something this can establish, and the text says both
        // (DEC-3096.3).
        "uninitialized" => out.push(
            output::Finding::note(
                "state.uninitialized",
                match &d.no_ledger {
                    Some(held) => format!("{}: {held}", d.environment),
                    None => format!("{}: pbps has recorded no state here yet", d.environment),
                },
            )
            // Every per-environment remedy names the target the way the caller
            // named it (`target_arg`); this one is aimed at a first-time user,
            // who has the least standing to work out why a pasted command
            // resolves to nothing.
            .remedy(format!(
                "pbps baseline {} --reason \"adopting this environment\"",
                target_arg(d)
            )),
        ),
        "mid-deployment" => out.push(
            output::Finding::error(
                "state.mid-deployment",
                format!(
                    "{}: {}",
                    d.environment,
                    d.detail
                        .as_deref()
                        .unwrap_or("a staged apply is unfinished")
                ),
            )
            .remedy(format!(
                "pbps apply {} --plan {} --checksum {} --allow {} --staged --resume",
                target_arg(d),
                crate::report::placeholder("plan.json"),
                crate::report::placeholder("approved-checksum"),
                crate::report::placeholder(crate::status::RESUME_ALLOW),
            )),
        ),
        // Unanswerable, like `unreadable`: `doctor` could not establish
        // whether a deployment is running, and "probably not" is not an answer
        // this command is allowed to give. The message carries the engine's
        // error; the remedy names what reading the lock takes, and nothing is
        // computed about why this read failed (DEC-3443.1).
        "lock-unknown" => out.push(
            output::Finding::error(
                "state.lock-unknown",
                format!(
                    "{}: {}",
                    d.environment,
                    d.detail
                        .as_deref()
                        .unwrap_or("the deployment lock could not be read")
                ),
            )
            .remedy(crate::engine::lock_read_remedy(driver)),
        ),
        // An error, not a warning. `doctor` answers "can I deploy from here",
        // and while the lock is held an apply is refused — so a readiness check
        // that passed would be answering a different question than the one it
        // was asked. Whether the holder is a live deployment or a process that
        // died is exactly what the remedy is for; both mean "not now".
        "locked" => out.push(
            output::Finding::error(
                "state.locked",
                format!(
                    "{}: {}",
                    d.environment,
                    d.detail.as_deref().unwrap_or("the lock is held")
                ),
            )
            .remedy(format!(
                "if no apply is running: pbps unlock {}",
                target_arg(d)
            )),
        ),
        _ => {}
    }
    if let Some(why) = &d.resolver_discovery_unknown {
        out.push(
            output::Finding::error(
                "resolver.discovery-unknown",
                format!(
                    "{}: resolver environment discovery could not be completed ({why})",
                    d.environment
                ),
            )
            .remedy("check target connectivity and catalog-read permissions, then rerun doctor"),
        );
    }
    if let Some(why) = &d.server_capabilities_unknown {
        out.push(output::Finding::error(
            "server.capabilities-unknown",
            format!(
                "{}: {}",
                d.environment,
                crate::engine::capabilities_unknown_message(driver, why)
            ),
        ));
    }
    match &d.ledger {
        LedgerCheck::Checked(problems) if !problems.is_empty() => out.push(
            output::Finding::error(
                "ledger.untrusted",
                format!(
                    "{}: the ledger tables are not the ones pbps creates, so no command will \
                     write to them: {}",
                    d.environment,
                    problems.join("; ")
                ),
            )
            .remedy(
                "if this build of pbps made them and they were changed by hand, restore them; \
                 otherwise, whether another build of pbps made them or someone else did, save \
                 any rows you still need, drop them and let pbps create its own, and keep \
                 CREATE on the ledger's schema away from untrusted roles",
            ),
        ),
        // Unanswerable: nothing about the tables was established, so nothing
        // about them is to be repaired — the remedy is to ask again, never to
        // restore or drop.
        LedgerCheck::Unreadable(why) => out.push(
            output::Finding::error(
                "ledger.unknown",
                format!(
                    "{}: the ledger tables could not be checked against the ones pbps creates \
                     ({why}), so whether they can be trusted is undetermined; no difference
                     was established",
                    d.environment
                ),
            )
            .remedy("check target connectivity and catalog-read permissions, then rerun doctor"),
        ),
        LedgerCheck::Checked(_) | LedgerCheck::NotChecked => {}
    }
    if let Some(why) = &d.schemas_unread {
        out.push(
            output::Finding::error(
                "environment.unreadable",
                format!(
                    "{}: whether this database has the declared schemas could not be read \
                     ({why})",
                    d.environment
                ),
            )
            .remedy("check target connectivity and catalog-read permissions, then rerun doctor"),
        );
    }
    for schema in &d.absent_schemas {
        // An error, not a note: nothing in this tool creates a schema, so the
        // first `CREATE TABLE [schema].[...]` fails. `doctor` exiting 0 here
        // was the readiness command clearing a deployment it could see would
        // break.
        let mut finding = output::Finding::error(
            "schema.absent",
            format!(
                "{}: the declarations use schema `{schema}`, which this database does not \
                 have — pbps never creates a schema, so the first table in it will fail",
                d.environment
            ),
        );
        // Through the dialect's own quoting, exactly like the emitter. A remedy
        // is advertised as copy-pastable, so an unescaped `]` in a schema name
        // turns one statement into several — the same lesson `shell_arg`
        // learned three times, in SQL instead of a shell. Where the name cannot
        // be quoted at all, no command is offered rather than a broken one: the
        // message already names the schema.
        let visible = schema.replace('\\', "");
        if pbps_model::escape::Escaped(&visible).to_string() == visible
            && let Ok(quoted) = dialect.quote_ident(schema)
        {
            finding = finding.remedy(format!("CREATE SCHEMA {quoted};"));
        }
        out.push(finding);
    }
    // Only when this project actually has modules. The emitter writes
    // `CREATE OR ALTER` for every one of them and for nothing else, so on a
    // project of plain tables an old server is perfectly deployable — and a
    // readiness error there would be the check crying wolf.
    if declares_modules && d.supports_create_or_alter == Some(false) {
        out.push(
            output::Finding::error(
                "server.no-create-or-alter",
                format!(
                    "{}: this server predates SQL Server 2016 SP1, so it will reject the \
                     `CREATE OR ALTER` every module statement uses (ADR-0002). This project \
                     declares module(s), so an apply would fail here",
                    d.environment
                ),
            )
            .remedy("upgrade the server to 2016 SP1 or later, or remove the declared modules"),
        );
    }
    out.extend(partition_findings(d));
    if d.supports_online == Some(false) && crate::engine::online_depends_on_the_edition(driver) {
        out.push(output::Finding::note(
            "edition.no-online",
            format!(
                "{}: this edition has no online index operations, so `strategy: online` cannot \
                 be honoured here",
                d.environment
            ),
        ));
    }
    out
}

/// How many declared partitions a finding names before it counts the rest.
const NAMED: usize = 3;

/// The partitioned parents' findings (#1789, DEC-1789.2), all warnings: a
/// series about to run out, or rows in the DEFAULT, stops no deployment, and a
/// question that could not be asked is not a clean bill either.
fn partition_findings(d: &EnvDiagnosis) -> Vec<output::Finding> {
    use pbps_db::doctor::{DefaultRows, Reach, Runway};
    let recheck = || format!("pbps doctor {}", target_arg(d));
    let parent_arg = |parent: &pbps_model::ObjectName| {
        crate::report::shell_arg(&parent.raw().to_string())
            .unwrap_or_else(|| crate::report::placeholder("table"))
    };
    let report = match &d.partitions {
        PartitionCheck::NotChecked => return Vec::new(),
        PartitionCheck::Unreadable(why) => {
            return vec![
                output::Finding::warning(
                    "doctor.partition-runway-unknown",
                    format!(
                        "{}: whether the partitioned tables' series run out, and whether their \
                         DEFAULT partitions hold rows, could not be checked ({why}); that is \
                         undetermined, not fine",
                        d.environment
                    ),
                )
                .remedy(recheck()),
            ];
        }
        PartitionCheck::Checked(report) => report,
    };
    let mut out = Vec::new();
    for found in &report.parents {
        let parent = &found.parent;
        match &found.runway {
            None => {}
            Some(Runway::Short(short)) => {
                let reach = match &short.reach {
                    Reach::Until(value) => format!("to `{value}` at least"),
                    Reach::Beyond(edge) => format!(
                        "past {edge}, which only a partition with no upper end (MAXVALUE) reaches"
                    ),
                    Reach::Partitions(1) => {
                        "for 1 partition, the one holding the newest rows".to_owned()
                    }
                    Reach::Partitions(n) => {
                        format!("for {n} partitions, counting the one holding the newest rows")
                    }
                };
                let past = match &short.default {
                    Some(default) => {
                        format!(
                            "rows past it land in the DEFAULT partition {default}",
                            default = default.shown()
                        )
                    }
                    None => "rows past it are refused, as no partition takes them".to_owned(),
                };
                let (declared, remedy) = if short.declared_covers {
                    (
                        " The declarations already reach that far, so what is missing is a plan \
                         applied here.",
                        format!("pbps plan {}", target_arg(d)),
                    )
                } else {
                    (
                        "",
                        format!(
                            "pbps partitions extend {} --every {} --until {}",
                            parent_arg(parent),
                            short
                                .every
                                .clone()
                                .unwrap_or_else(|| crate::report::placeholder("step")),
                            crate::report::placeholder("end")
                        ),
                    )
                };
                out.push(
                    output::Finding::warning(
                        "doctor.partition-runway",
                        format!(
                            "{}: {parent}'s partitions end at `{}`, which is short of the horizon \
                             ({}): its newest rows are in the partition from `{}`, so the series \
                             should run {reach}, and {past}.{declared}",
                            d.environment,
                            short.frontier,
                            short.horizon,
                            short.held_from,
                            parent = parent.shown()
                        ),
                    )
                    .remedy(remedy),
                );
            }
            Some(Runway::Unknown(why)) => out.push(
                output::Finding::warning(
                    "doctor.partition-runway-unknown",
                    format!(
                        "{}: whether {parent}'s partitions run out could not be determined \
                         ({why}); that is undetermined, not fine",
                        d.environment,
                        parent = parent.shown()
                    ),
                )
                .remedy(recheck()),
            ),
        }
        match &found.default_rows {
            None => {}
            Some(DefaultRows::Held {
                default,
                missing,
                holding,
            }) => {
                // The partitions that hold rows when the read could say; the
                // ones that might otherwise.
                let (shown, which) = if holding.is_empty() {
                    (missing, "one of the partitions")
                } else {
                    (holding, "the range of")
                };
                let named: Vec<String> = shown
                    .iter()
                    .take(NAMED)
                    .map(|name| name.shown().to_string())
                    .collect();
                let more = shown.len().saturating_sub(NAMED);
                let names = if more == 0 {
                    named.join(", ")
                } else {
                    format!("{}, and {more} more", named.join(", "))
                };
                out.push(
                    output::Finding::warning(
                        "doctor.partition-default-rows",
                        format!(
                            "{}: {default} holds rows inside {which} {names}, which {parent}'s \
                             declarations give and this database does not have yet. Creating \
                             a partition moves its rows out of the DEFAULT (DEC-1547.1), and only \
                             as far as `pbps move-rows` allowed (DEC-1788.1)",
                            d.environment,
                            default = default.shown(),
                            parent = parent.shown()
                        ),
                    )
                    .remedy(format!(
                        "pbps move-rows {} --max-rows {} --reason {}",
                        // Only a partition the read proved holds a row is named.
                        // When it could not say, `shown` is the candidates, and
                        // naming the first would send a human to record a move
                        // for a range that may hold nothing; the placeholder
                        // leaves the choice to them, the message lists the
                        // candidates.
                        holding
                            .first()
                            .map_or_else(|| crate::report::placeholder("partition"), parent_arg),
                        crate::report::placeholder("max-rows"),
                        "\"\""
                    )),
                );
            }
            Some(DefaultRows::Unknown(why)) => out.push(
                output::Finding::warning(
                    "doctor.partition-default-rows-unknown",
                    format!(
                        "{}: whether {parent}'s DEFAULT partition holds rows of partitions not \
                         created yet could not be determined ({why}); that is undetermined, not \
                         fine",
                        d.environment,
                        parent = parent.shown()
                    ),
                )
                .remedy(recheck()),
            ),
        }
    }
    out
}

fn render(report: &output::Report<Diagnosis>, driver: pbps_db::Driver) -> String {
    let Some(d) = &report.data else {
        return String::new();
    };
    let mut out = String::from("Project\n");
    out.push_str(&format!("  config        {}\n", d.project_file));
    out.push_str(&format!("  declarations  {}\n", d.declarations));
    out.push_str(&format!("  identity      {}\n", d.identity_dir));
    out.push_str(&format!(
        "  dialect       {} — {} table(s), {} module(s)\n",
        d.dialect, d.tables, d.modules
    ));
    out.push_str(&format!(
        "  git           {}\n",
        if d.git { "yes" } else { "no" }
    ));

    let version_label = crate::engine::version_label(driver);
    let show_resolver = crate::engine::has_resolver(driver);
    if !d.environments.is_empty() {
        out.push_str("\nEnvironments\n");
        for e in &d.environments {
            out.push_str(&format!("  {:<14} {}\n", e.environment, e.state));
            if let Some(v) = &e.server_version {
                out.push_str(&format!("                 {version_label:<7} {v}\n"));
            }
            if let Some(ed) = &e.edition {
                out.push_str(&format!("                 edition {ed}\n"));
            }
            if let Some(account) = &e.account {
                out.push_str(&format!(
                    "                 account {}\n",
                    pbps_model::escape::Escaped(account)
                ));
            }
            if show_resolver && let Some(resolver) = &e.resolver {
                render_resolver(&mut out, resolver);
            }
            if e.supports_create_or_alter == Some(false) {
                out.push_str("                 no CREATE OR ALTER (pre-2016 SP1)\n");
            }
            if let Some(dd) = &e.detail {
                out.push_str(&format!("                 {dd}\n"));
            }
        }
    }

    out.push_str("\nFindings\n");
    if report.findings.is_empty() {
        out.push_str("  Nothing to report; this project is ready.\n");
    } else {
        out.push_str(&output::human(&report.findings));
    }
    out
}

fn render_resolver(out: &mut String, discovery: &pbps_db::resolver::Discovery) {
    use pbps_db::resolver::{Candidate, Observation};
    out.push_str("                 resolver compatibility: unverified (read-only discovery)\n");
    out.push_str("                 session_* values describe the introspection connection, not qualified deployment settings\n");
    for (key, fact) in &discovery.observations {
        let value = match fact {
            Observation::Observed { value } => value.as_str(),
            Observation::NotReported => "not reported (absent, hidden or unsupported)",
            Observation::Unknown { reason } => reason.as_str(),
        };
        out.push_str(&format!("                   {key}: {value}\n"));
    }
    if let Some(extensions) = &discovery.extensions {
        out.push_str(&format!(
            "                   installed extensions: {} (catalog inventory only)\n",
            extensions.len()
        ));
        for extension in extensions {
            out.push_str(&format!(
                "                     {} {} in {}\n",
                extension.name, extension.version, extension.schema
            ));
        }
    }
    match &discovery.candidate {
        Candidate::Suggested { image } => out.push_str(&format!(
            "                   suggested image: {image} (not acquired or verified)\n"
        )),
        Candidate::Unavailable { reason } => out.push_str(&format!(
            "                   no image suggestion: {reason}\n"
        )),
    }
    for (key, fact) in &discovery.qualification {
        if let Observation::Unknown { reason } = fact {
            out.push_str(&format!("                   unknown {key}: {reason}\n"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// DEC-952.1: a loaded key is named by its identifier, a configured key
    /// that fails is an error, and none configured is only a note.
    #[cfg(unix)]
    #[test]
    fn each_environments_fingerprint_key_is_reported_by_id_error_or_note() {
        let dir = std::env::temp_dir().join(format!(
            "pbps-doctor-key-{}",
            pbps_model::Uid::generate(pbps_model::UidKind::Table)
        ));
        std::fs::create_dir(&dir).unwrap();
        let key = FingerprintKey::generate();
        let good = dir.join("good.key");
        std::fs::write(&good, &key).unwrap();
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&good, std::fs::Permissions::from_mode(0o600)).unwrap();
        let yaml = format!(
            "dialect: postgres\nenvironments:\n  \
             good: {{ url_env: A, fingerprint_key_file: {} }}\n  \
             broken: {{ url_env: B, fingerprint_key_file: {} }}\n  \
             bare: {{ url_env: C }}\n",
            good.display(),
            dir.join("absent.key").display()
        );
        let project = Project {
            root: dir.clone(),
            config: pbps_config::Config::parse(&yaml, std::path::Path::new("pbps.yml")).unwrap(),
        };
        let names: Vec<String> = ["good", "broken", "bare"].map(String::from).to_vec();
        let findings = fingerprint_key_findings(&project, &names);
        let id = FingerprintKey::parse(&key, "k").unwrap().id();
        assert_eq!(findings[0].severity, output::Severity::Note);
        assert!(
            findings[0].message.contains(id.as_str()),
            "{:?}",
            findings[0]
        );
        assert!(
            !findings[0].message.contains(&key),
            "the key itself is never printed"
        );
        assert_eq!(findings[1].severity, output::Severity::Error);
        assert!(findings[1].message.contains("broken"), "{:?}", findings[1]);
        assert_eq!(findings[2].severity, output::Severity::Note);
        assert_eq!(findings[2].id, "environment.no-fingerprint-key");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_declared_schemas_are_those_of_objects_and_of_grant_targets() {
        let mut schema = pbps_model::Schema::default();
        schema
            .tables
            .insert("app.t".parse().unwrap(), pbps_model::Table::default());
        let role = pbps_model::Role {
            grants: [
                pbps_model::GrantTarget::Schema("reports".to_owned()),
                pbps_model::GrantTarget::Object("shared.v".parse().unwrap()),
                pbps_model::GrantTarget::Object("app.other".parse().unwrap()),
            ]
            .into_iter()
            .map(|target| (target, Default::default()))
            .collect(),
            ..Default::default()
        };
        schema.roles.insert("reader".into(), role);
        assert_eq!(declared_schemas(&schema), ["app", "reports", "shared"]);
        // Negative: nothing declared asks about nothing.
        assert!(declared_schemas(&pbps_model::Schema::default()).is_empty());
    }

    fn absent(schema: &str) -> EnvDiagnosis {
        EnvDiagnosis {
            absent_schemas: vec![schema.to_owned()],
            ..EnvDiagnosis::unknown("prod".to_owned(), Some("prod".to_owned()), "ready")
        }
    }

    fn remedy(schema: &str) -> Option<String> {
        env_findings(
            &absent(schema),
            false,
            &pbps_mssql::Mssql,
            pbps_db::Driver::Mssql,
        )
        .into_iter()
        .find(|f| f.id == "schema.absent")
        .and_then(|f| f.remedy)
    }

    /// A ledger that cannot be read after the connection was made is neither
    /// `unreachable` nor answerable: it is its own state, with its own finding,
    /// and it still exits 1 like every question `doctor` could not answer
    /// (#1817). The connection failure keeps its state and finding.
    #[test]
    fn an_unreadable_ledger_is_unanswerable_without_being_unreachable() {
        use crate::engine::ReadStep;
        let sqlite = pbps_sqlite::dialect::Sqlite::default();
        let unreadable = |step: ReadStep| {
            let mut d =
                EnvDiagnosis::unknown("prod".into(), Some("prod".into()), step.failed_state());
            d.note("could not read the ledger: ledger entry #4 is unreadable: bad json".to_owned());
            d
        };

        let d = unreadable(ReadStep::Ledger);
        assert_eq!(d.state, "unreadable");
        assert!(d.is_unanswerable());
        let findings = env_findings(&d, false, &sqlite, pbps_db::Driver::Postgres);
        assert_eq!(findings.len(), 1, "{findings:?}");
        assert_eq!(findings[0].id, "state.unreadable");
        assert_eq!(findings[0].severity, output::Severity::Error);
        assert!(is_unanswerable_finding(&findings[0]));
        assert_eq!(
            findings[0].message,
            "prod: could not read the ledger: ledger entry #4 is unreadable: bad json"
        );
        assert_eq!(
            findings[0].remedy.as_deref(),
            Some("pbps state list --env prod")
        );

        // Negative: a connection that failed is still `unreachable`, with the
        // connection remedy and not the ledger one.
        let d = unreadable(ReadStep::Connect);
        assert_eq!(d.state, "unreachable");
        assert!(d.is_unanswerable());
        let findings = env_findings(&d, false, &sqlite, pbps_db::Driver::Postgres);
        assert_eq!(findings.len(), 1, "{findings:?}");
        assert_eq!(findings[0].id, "environment.unreachable");
    }

    /// The schema read and the lock read fail independently, and each has a
    /// cause. One slot assigned twice kept only the second, so the operator
    /// saw the verdict of the first with the reason of the other.
    #[test]
    fn a_later_failed_read_keeps_the_cause_of_an_earlier_one() {
        let mut d =
            EnvDiagnosis::unknown("prod".to_owned(), Some("prod".to_owned()), "unreachable");
        // In `examine`'s order: schemas first, the lock last.
        d.schemas_unread = Some("denied on sys.schemas".to_owned());
        d.note("could not read the database's schemas: denied on sys.schemas".to_owned());
        d.note("could not read the deployment lock: denied on dbo.__pbps_lock".to_owned());
        d.state = "lock-unknown";

        let detail = d.detail.as_deref().unwrap();
        assert!(detail.contains("denied on sys.schemas"), "{detail}");
        assert!(detail.contains("denied on dbo.__pbps_lock"), "{detail}");
        // And the first cause still comes first, in the order it was found.
        assert!(
            detail.find("sys.schemas") < detail.find("__pbps_lock"),
            "{detail}"
        );
        let findings = env_findings(&d, false, &pbps_mssql::Mssql, pbps_db::Driver::Mssql);
        let ids: Vec<&str> = findings.iter().map(|f| f.id.as_str()).collect();
        assert!(ids.contains(&"environment.unreadable"), "{ids:?}");
        assert!(ids.contains(&"state.lock-unknown"), "{ids:?}");
        // The state finding carries the whole detail, both causes included.
        let lock = findings
            .iter()
            .find(|f| f.id == "state.lock-unknown")
            .unwrap();
        assert!(lock.message.contains("sys.schemas"), "{}", lock.message);
        assert!(lock.message.contains("__pbps_lock"), "{}", lock.message);
    }

    /// DEC-3443.1: a lock that could not be read carries the engine's error,
    /// and its remedy names what reading it takes. No statement is computed
    /// for this account, and the remedy does not send the operator back to
    /// the command that printed it.
    #[test]
    fn a_failed_lock_read_names_what_reading_it_takes() {
        let diagnosed = |state: &'static str| {
            let mut d = EnvDiagnosis::unknown("prod".to_owned(), Some("prod".to_owned()), state);
            d.note("could not read the deployment lock: permission denied".to_owned());
            d
        };
        let findings = |d: &EnvDiagnosis, driver: pbps_db::Driver| match driver {
            pbps_db::Driver::Mssql => env_findings(d, false, &pbps_mssql::Mssql, driver),
            pbps_db::Driver::Postgres => env_findings(d, false, &pbps_pg::Postgres::new(), driver),
            pbps_db::Driver::Sqlite => {
                env_findings(d, false, &pbps_sqlite::dialect::Sqlite::default(), driver)
            }
        };
        for (driver, table) in [
            (pbps_db::Driver::Postgres, "public.__pbps_lock"),
            (pbps_db::Driver::Mssql, "dbo.__pbps_lock"),
            (pbps_db::Driver::Sqlite, "main.__pbps_lock"),
        ] {
            let all = findings(&diagnosed("lock-unknown"), driver);
            assert_eq!(all.len(), 1, "{driver:?}: {all:?}");
            let lock = &all[0];
            assert_eq!(lock.id, "state.lock-unknown");
            assert_eq!(lock.severity, output::Severity::Error);
            assert!(is_unanswerable_finding(lock));
            assert!(
                lock.message.contains("permission denied"),
                "{}",
                lock.message
            );
            let remedy = lock.remedy.as_deref().unwrap();
            assert!(remedy.contains(table), "{driver:?}: {remedy}");
            assert!(remedy.contains("SPEC 9.5"), "{driver:?}: {remedy}");
            assert!(
                !remedy.contains("GRANT ") && !remedy.contains("pbps doctor"),
                "{driver:?}: {remedy}"
            );
            assert!(
                !crate::report::has_bare_placeholder(remedy),
                "{driver:?}: {remedy}"
            );
            // Negative: a lock that was read has no such finding.
            assert!(
                findings(&diagnosed("ready"), driver).is_empty(),
                "{driver:?}"
            );
        }
    }

    /// DEC-3443.1: a schema query that failed is not "no schema is absent". It
    /// is unanswerable, where an absent schema is an answer.
    #[test]
    fn a_failed_schema_read_is_unanswerable_and_an_absent_schema_is_not() {
        let mut d = EnvDiagnosis::unknown(
            "prod".to_owned(),
            Some("prod".to_owned()),
            crate::engine::ReadStep::Catalog.failed_state(),
        );
        d.schemas_unread = Some("connection closed".to_owned());
        assert!(d.is_unanswerable());
        let pg = pbps_pg::Postgres::new();
        let findings = env_findings(&d, false, &pg, pbps_db::Driver::Postgres);
        assert_eq!(findings.len(), 1, "{findings:?}");
        assert_eq!(findings[0].id, "environment.unreadable");
        assert_eq!(findings[0].severity, output::Severity::Error);
        assert!(is_unanswerable_finding(&findings[0]));
        assert!(
            findings[0].message.contains("connection closed"),
            "{}",
            findings[0].message
        );

        // Negative: an absent schema was found by looking.
        let found = absent("app");
        assert!(!found.is_unanswerable());
        let findings = env_findings(&found, false, &pg, pbps_db::Driver::Postgres);
        assert_eq!(findings.len(), 1, "{findings:?}");
        assert_eq!(findings[0].id, "schema.absent");
        assert!(!is_unanswerable_finding(&findings[0]));
    }

    /// Issue #313: a ledger that is not the one pbps creates is an error with
    /// every difference in it; a matching one says nothing.
    #[test]
    fn an_untrusted_ledger_is_an_error_naming_each_difference() {
        let mut d = EnvDiagnosis::unknown("prod".to_owned(), Some("prod".to_owned()), "ready");
        d.ledger = LedgerCheck::of(Ok(vec![
            "public.__pbps_lock has trigger t, which pbps did not create".to_owned(),
            "public.__pbps_state is owned by `mallory`".to_owned(),
        ]));
        let findings = env_findings(
            &d,
            false,
            &pbps_pg::Postgres::new(),
            pbps_db::Driver::Postgres,
        );
        let ledger = findings
            .iter()
            .find(|f| f.id == "ledger.untrusted")
            .unwrap_or_else(|| panic!("{findings:?}"));
        assert_eq!(ledger.severity, output::Severity::Error);
        assert!(ledger.message.contains("trigger t"), "{}", ledger.message);
        assert!(ledger.message.contains("mallory"), "{}", ledger.message);

        d.ledger = LedgerCheck::of(Ok(Vec::new()));
        assert!(
            !env_findings(
                &d,
                false,
                &pbps_pg::Postgres::new(),
                pbps_db::Driver::Postgres
            )
            .iter()
            .any(|f| f.id == "ledger.untrusted")
        );
    }

    /// #853: a ledger check that could not run established nothing. It is
    /// `ledger.unknown`, which `doctor` cannot answer past — never
    /// `ledger.untrusted`, whose remedy of restoring or dropping the tables
    /// would destroy a healthy ledger over a dropped connection — and the
    /// server's own words do not reach the finding.
    #[test]
    fn an_unreadable_ledger_check_is_unknown_not_untrusted() {
        let mut d = EnvDiagnosis::unknown("prod".to_owned(), Some("prod".to_owned()), "ready");
        d.ledger = LedgerCheck::of(Err(pbps_db::DbError::Driver {
            diagnostic: None,
            message: "canceling statement: secret-marker".to_owned(),
            code: Some("57014".to_owned()),
        }));
        let findings = env_findings(
            &d,
            false,
            &pbps_pg::Postgres::new(),
            pbps_db::Driver::Postgres,
        );
        assert!(
            findings.iter().all(|f| f.id != "ledger.untrusted"),
            "{findings:?}"
        );
        let unknown: Vec<_> = findings
            .iter()
            .filter(|f| f.id == "ledger.unknown")
            .collect();
        assert_eq!(unknown.len(), 1, "{findings:?}");
        let ledger = unknown[0];
        assert_eq!(ledger.severity, output::Severity::Error);
        assert!(ledger.message.contains("57014"), "{}", ledger.message);
        assert!(
            !ledger.message.contains("secret-marker"),
            "{}",
            ledger.message
        );
        let remedy = ledger.remedy.as_deref().unwrap_or_default();
        assert!(
            !remedy.contains("drop") && !remedy.contains("restore"),
            "{remedy}"
        );

        // Could not look, so the command could not answer: exit 1, not the
        // 2 of a ledger it looked at and distrusted.
        let report = output::Report::<Diagnosis>::new("doctor", findings, None);
        assert_eq!(unanswerable(&report), 1);
        let error = outcome(&report).unwrap_err();
        assert!(error.downcast_ref::<crate::Found>().is_none(), "{error}");

        // An established difference still is a finding, not an unknown.
        d.ledger = LedgerCheck::of(Ok(vec!["public.__pbps_lock has trigger t".to_owned()]));
        let findings = env_findings(
            &d,
            false,
            &pbps_pg::Postgres::new(),
            pbps_db::Driver::Postgres,
        );
        assert!(
            findings.iter().all(|f| f.id != "ledger.unknown"),
            "{findings:?}"
        );
        let report = output::Report::<Diagnosis>::new("doctor", findings, None);
        assert_eq!(unanswerable(&report), 0);
        let error = outcome(&report).unwrap_err();
        assert!(error.downcast_ref::<crate::Found>().is_some(), "{error}");
    }

    /// An engine that gave no answer to a question `doctor` requires is
    /// unknown, not ready: the trait's default is an `Err`, and each `Err`
    /// lands on a finding that stops the readiness claim. A third engine
    /// cannot reach "ready" through a question it never answered.
    #[test]
    fn a_required_question_an_engine_never_answered_is_unknown_and_not_ready() {
        use pbps_db::engine::not_answered;
        let mut d = EnvDiagnosis::unknown("prod".to_owned(), Some("prod".to_owned()), "ready");
        d.ledger = LedgerCheck::of(Err(not_answered("the ledger diagnostics", "Stub")));
        append_cause(
            &mut d.server_capabilities_unknown,
            not_answered("the server version", "Stub").to_string(),
        );
        let findings = env_findings(
            &d,
            false,
            &pbps_pg::Postgres::new(),
            pbps_db::Driver::Postgres,
        );
        for id in ["ledger.unknown", "server.capabilities-unknown"] {
            let found = findings.iter().find(|f| f.id == id);
            let found = found.unwrap_or_else(|| panic!("{id} missing: {findings:?}"));
            assert_eq!(found.severity, output::Severity::Error, "{id}");
            assert!(found.message.contains("is not answered for Stub"), "{id}");
        }
        let report = output::Report::<Diagnosis>::new("doctor", findings, None);
        // Two unknowns, each an unanswerable finding: the command could not
        // answer, which is never the established difference of a `Found`. This
        // report carries no diagnosis, so the findings are what is counted.
        assert_eq!(unanswerable(&report), 2);
        let error = outcome(&report).unwrap_err();
        assert!(error.downcast_ref::<crate::Found>().is_none(), "{error}");
    }

    /// The advisory partition question is the other direction: an engine
    /// without it gets a warning that says so, which neither fails the
    /// environment nor reads as a clean runway.
    #[test]
    fn a_partition_runway_not_available_is_a_warning_and_not_a_clean_bill() {
        let mut d = EnvDiagnosis::unknown("prod".to_owned(), Some("prod".to_owned()), "ready");
        d.partitions = PartitionCheck::Unreadable(
            pbps_db::engine::partition_runway_not_available("Stub").to_string(),
        );
        let findings = partition_findings(&d);
        assert_eq!(findings.len(), 1, "{findings:?}");
        assert_eq!(findings[0].severity, output::Severity::Warning);
        assert!(
            findings[0]
                .message
                .contains("partition runway is not available for Stub: ")
        );
        assert!(findings[0].message.contains("undetermined, not fine"));
    }

    /// The first cause is not decorated: a diagnosis with one thing to say
    /// says it plainly.
    #[test]
    fn a_single_cause_is_written_as_it_is() {
        let mut d =
            EnvDiagnosis::unknown("prod".to_owned(), Some("prod".to_owned()), "unreachable");
        d.note("cannot connect".to_owned());
        assert_eq!(d.detail.as_deref(), Some("cannot connect"));
    }

    /// #817: the finding for an unread server version speaks the connected
    /// engine's language. PostgreSQL has no `CREATE OR ALTER` gate and no
    /// edition-gated online index operations, so it was told about features
    /// its version does not decide. Through the real `env_findings`, for both
    /// drivers, with the cause carried through verbatim.
    #[test]
    fn capability_read_failures_use_the_connected_engines_words() {
        let only = |findings: &[output::Finding]| -> output::Finding {
            let matched: Vec<&output::Finding> = findings
                .iter()
                .filter(|f| f.id == "server.capabilities-unknown")
                .collect();
            assert_eq!(matched.len(), 1, "{findings:?}");
            matched[0].clone()
        };
        let mut d = EnvDiagnosis::unknown("prod".to_owned(), Some("prod".to_owned()), "ready");
        d.server_capabilities_unknown = Some("version probe failed".to_owned());

        let mssql = only(&env_findings(
            &d,
            true,
            &pbps_mssql::Mssql,
            pbps_db::Driver::Mssql,
        ));
        assert_eq!(mssql.severity, output::Severity::Error);
        assert_eq!(
            mssql.message,
            "prod: this server's version or edition could not be read (version probe failed), \
             so whether it accepts `CREATE OR ALTER` and online index operations is undetermined"
        );

        // PostgreSQL's capabilities are static: both are supported, there is
        // no edition, and the version read alone failed. Neither the flags nor
        // the missing edition may hide the error or turn into another finding.
        d.supports_online = Some(true);
        d.supports_create_or_alter = Some(true);
        for declares_modules in [true, false] {
            let findings = env_findings(
                &d,
                declares_modules,
                &pbps_pg::Postgres::new(),
                pbps_db::Driver::Postgres,
            );
            let pg = only(&findings);
            assert_eq!(pg.severity, output::Severity::Error);
            assert!(
                pg.message.starts_with(
                    "prod: this PostgreSQL server's version could not be read \
                     (version probe failed)"
                ),
                "{}",
                pg.message
            );
            assert!(pg.message.contains("`MAINTAIN`"), "{}", pg.message);
            for foreign in ["CREATE OR ALTER", "online", "edition"] {
                assert!(!pg.message.contains(foreign), "{foreign}: {}", pg.message);
            }
            assert!(
                findings
                    .iter()
                    .all(|f| f.id != "server.no-create-or-alter" && f.id != "edition.no-online"),
                "{findings:?}"
            );
        }

        // A cause is the read's own error, whatever words it uses: it goes
        // through as it is and does not change which engine's text is used.
        let cause = "SQLSTATE 42501: permission denied;\nSQL Server's `CREATE OR ALTER`?";
        d.server_capabilities_unknown = Some(cause.to_owned());
        let pg = only(&env_findings(
            &d,
            false,
            &pbps_pg::Postgres::new(),
            pbps_db::Driver::Postgres,
        ));
        assert!(pg.message.contains(&format!("({cause})")), "{}", pg.message);
        assert!(
            pg.message.contains("PostgreSQL server's version"),
            "{}",
            pg.message
        );

        // The negative: no cause, no finding, on either network-server engine,
        // even with the version and the edition both absent.
        d.server_capabilities_unknown = None;
        d.server_version = None;
        d.edition = None;
        for driver in crate::engine::server_drivers() {
            let dialect = crate::engine::apply_session::selected(driver);
            let findings = env_findings(&d, false, dialect.as_ref(), driver);
            assert!(
                findings
                    .iter()
                    .all(|f| f.id != "server.capabilities-unknown"),
                "{driver:?}: {findings:?}"
            );
        }
    }

    /// The version read and the edition read fail independently, and each
    /// has a cause. One slot assigned twice kept only the second, so the one
    /// finding they share named a reason for half of what went wrong.
    #[test]
    fn a_failed_edition_read_keeps_the_cause_of_a_failed_version_read() {
        let mut d = EnvDiagnosis::unknown("prod".to_owned(), Some("prod".to_owned()), "ready");
        // In `examine`'s order: the version, then the edition.
        append_cause(
            &mut d.server_capabilities_unknown,
            "SERVERPROPERTY('ProductVersion') was NULL".to_owned(),
        );
        append_cause(
            &mut d.server_capabilities_unknown,
            "SERVERPROPERTY('Edition') was NULL".to_owned(),
        );
        let why = d.server_capabilities_unknown.as_deref().unwrap();
        assert!(why.contains("ProductVersion"), "{why}");
        assert!(why.contains("'Edition'"), "{why}");
        assert!(why.find("ProductVersion") < why.find("'Edition'"), "{why}");

        let findings = env_findings(&d, false, &pbps_mssql::Mssql, pbps_db::Driver::Mssql);
        let unknown: Vec<&output::Finding> = findings
            .iter()
            .filter(|f| f.id == "server.capabilities-unknown")
            .collect();
        assert_eq!(unknown.len(), 1, "{findings:?}");
        assert!(
            unknown[0].message.contains("ProductVersion"),
            "{}",
            unknown[0].message
        );
        assert!(
            unknown[0].message.contains("'Edition'"),
            "{}",
            unknown[0].message
        );
    }

    /// One cause is written plainly.
    #[test]
    fn a_single_capability_cause_is_written_as_it_is() {
        let mut slot = None;
        append_cause(&mut slot, "cannot read".to_owned());
        assert_eq!(slot.as_deref(), Some("cannot read"));
    }

    /// The remedy is advertised as copy-pastable, so it goes through the
    /// dialect's own quoting. An unescaped `]` turns one statement into several
    /// — the lesson `shell_arg` learned three times, in SQL this time.
    #[test]
    fn the_create_schema_remedy_is_quoted_by_the_dialect() {
        assert_eq!(remedy("app").as_deref(), Some("CREATE SCHEMA [app];"));
        assert_eq!(
            remedy("sales]archive").as_deref(),
            Some("CREATE SCHEMA [sales]]archive];")
        );
        // The shape that made this urgent: pasted unescaped it would run a
        // second statement. Counting semicolons is the wrong property — this
        // name contains two of its own, and they are harmless *inside* the
        // brackets. The property that matters is that the whole name is one
        // identifier, which is exactly "unescaping the interior gives the name
        // back".
        let name = "x]; DROP TABLE audit;--";
        let crafted = remedy(name).unwrap();
        let interior = crafted
            .strip_prefix("CREATE SCHEMA [")
            .and_then(|r| r.strip_suffix("];"))
            .unwrap_or_else(|| panic!("not a single quoted identifier: {crafted}"));
        assert_eq!(interior.replace("]]", "]"), name, "{crafted}");
    }

    /// A name the dialect cannot quote at all gets no command rather than a
    /// broken one. The message already names the schema, so nothing is lost.
    #[test]
    fn a_schema_name_that_cannot_be_quoted_is_offered_no_command() {
        assert_eq!(remedy("with\0nul"), None);
        // And the finding itself is still reported.
        assert!(
            env_findings(
                &absent("with\0nul"),
                false,
                &pbps_mssql::Mssql,
                pbps_db::Driver::Mssql
            )
            .iter()
            .any(|f| f.id == "schema.absent")
        );
    }

    #[test]
    fn schema_commands_preserve_raw_unicode_and_backslashes_and_refuse_controls() {
        for name in ["a\u{1b}[31mb", "a\rb", "a\u{9b}b", "a\u{200b}b"] {
            assert_eq!(remedy(name), None, "{name:?}");
        }
        assert_eq!(
            remedy(r"one\backslash").as_deref(),
            Some(r"CREATE SCHEMA [one\backslash];")
        );
        assert_eq!(remedy("名前").as_deref(), Some("CREATE SCHEMA [名前];"));
    }

    /// The three per-environment remedies, for a target named each way.
    ///
    /// `--env` takes a key of `pbps.yml`, and a `--db` target has none: its
    /// display name is `db::redact`'s `server/database`, so a remedy spelling
    /// `--env` with it named an environment that does not exist. Measured
    /// before the fix: `doctor --db "Server=localhost,14330;...;Database=master"`
    /// offered `pbps baseline --env "localhost,14330/master" --reason ...`
    /// (DECISIONS 197).
    fn remedies(d: &EnvDiagnosis) -> Vec<String> {
        env_findings(d, true, &pbps_mssql::Mssql, pbps_db::Driver::Mssql)
            .into_iter()
            .filter_map(|f| f.remedy)
            .collect()
    }

    fn diagnosed(env_name: Option<&str>, state: &'static str) -> EnvDiagnosis {
        EnvDiagnosis::unknown(
            "localhost,14330/app".to_owned(),
            env_name.map(ToOwned::to_owned),
            state,
        )
    }

    #[test]
    fn a_db_target_is_offered_no_remedy_it_cannot_run() {
        for state in ["uninitialized", "mid-deployment", "locked"] {
            let from_db = remedies(&diagnosed(None, state));
            assert!(
                !from_db.is_empty(),
                "{state} still has to offer a remedy: {from_db:?}"
            );
            for r in &from_db {
                assert!(!r.contains("--env"), "{state}: {r}");
                // And what replaces it is the flag this caller used, with the
                // string itself left out: it carries the password.
                assert!(r.contains("--db \"<connection string>\""), "{state}: {r}");
                assert!(!r.contains("localhost,14330/app"), "{state}: {r}");
            }
        }
    }

    /// Every placeholder a remedy carries is quoted: bare, `<plan.json>` is a
    /// redirection when pasted, and `--checksum <approved-checksum>` left a
    /// file called `--checksum` behind (measured with bash 5).
    #[test]
    fn no_remedy_carries_a_placeholder_a_shell_would_redirect() {
        for env in [None, Some("prod"), Some("US West"), Some("prod&rm")] {
            for state in [
                "uninitialized",
                "mid-deployment",
                "locked",
                "lock-unknown",
                "unreachable",
            ] {
                for r in remedies(&diagnosed(env, state)) {
                    assert!(
                        !crate::report::has_bare_placeholder(&r),
                        "{env:?} {state}: {r}"
                    );
                }
            }
        }
        let staged = remedies(&diagnosed(None, "mid-deployment"));
        assert!(
            staged[0].contains(
                "--plan \"<plan.json>\" --checksum \"<approved-checksum>\" \
                 --allow \"<approved-risk-classes>\""
            ),
            "{staged:?}"
        );
    }

    /// The other half: an `--env` target keeps the name, quoted, because an
    /// environment name is a YAML map key and `US West` is valid.
    #[test]
    fn an_env_target_keeps_the_name_it_was_given() {
        let held = remedies(&diagnosed(Some("US West"), "locked"));
        assert_eq!(held.len(), 1, "{held:?}");
        assert!(held[0].contains(r#"--env "US West""#), "{held:?}");
        assert!(!held[0].contains("--db"), "{held:?}");
    }
    // -- The partitioned parents' findings (#1789, DEC-1789.2) ---------------

    fn partitioned(report: pbps_db::doctor::RunwayReport) -> EnvDiagnosis {
        let mut d = EnvDiagnosis::unknown("prod".to_owned(), Some("prod".to_owned()), "ready");
        d.partitions = PartitionCheck::Checked(report);
        d
    }

    fn name(text: &str) -> pbps_model::ObjectName {
        text.parse().unwrap()
    }

    fn short(declared_covers: bool, default: Option<&str>) -> pbps_db::doctor::Runway {
        pbps_db::doctor::Runway::Short(pbps_db::doctor::ShortRunway {
            frontier: "2027-01-01".to_owned(),
            held_from: "2026-12-01".to_owned(),
            reach: pbps_db::doctor::Reach::Until("2027-02-01".to_owned()),
            horizon: "twice the newest partition's width".to_owned(),
            every: Some("1month".to_owned()),
            declared_covers,
            default: default.map(name),
        })
    }

    fn parent_findings(d: &EnvDiagnosis) -> Vec<output::Finding> {
        partition_findings(d)
    }

    /// A short runway is a warning, and a warning leaves the environment as
    /// ready as it was: the finding is the only thing it changes.
    #[test]
    fn a_short_runway_is_a_warning_that_names_the_generator() {
        let d = partitioned(pbps_db::doctor::RunwayReport {
            parents: vec![pbps_db::doctor::ParentRunway {
                parent: name("app.ev"),
                runway: Some(short(false, Some("app.ev_default"))),
                default_rows: None,
            }],
        });
        let findings = parent_findings(&d);
        assert_eq!(findings.len(), 1, "{findings:?}");
        let finding = &findings[0];
        assert_eq!(finding.id, "doctor.partition-runway");
        assert_eq!(finding.severity, output::Severity::Warning);
        assert_eq!(d.state, "ready");
        for named in [
            "prod: app.ev's partitions end at `2027-01-01`",
            "twice the newest partition's width",
            "the partition from `2026-12-01`",
            "to `2027-02-01` at least",
            "land in the DEFAULT partition app.ev_default",
        ] {
            assert!(
                finding.message.contains(named),
                "{named:?} in {}",
                finding.message
            );
        }
        let remedy = finding.remedy.as_deref().unwrap();
        assert_eq!(
            remedy,
            "pbps partitions extend app.ev --every 1month --until \"<end>\""
        );
        assert!(!crate::report::has_bare_placeholder(remedy), "{remedy}");
        // Without a DEFAULT the rows are refused, and the message says so.
        let no_default = partitioned(pbps_db::doctor::RunwayReport {
            parents: vec![pbps_db::doctor::ParentRunway {
                parent: name("app.ev"),
                runway: Some(short(false, None)),
                default_rows: None,
            }],
        });
        assert!(
            parent_findings(&no_default)[0]
                .message
                .contains("rows past it are refused"),
        );
    }

    /// When the declarations already reach the horizon, the series is not
    /// missing a declaration: a plan has not been applied here.
    #[test]
    fn declarations_that_already_reach_the_horizon_are_remedied_by_a_plan() {
        let d = partitioned(pbps_db::doctor::RunwayReport {
            parents: vec![pbps_db::doctor::ParentRunway {
                parent: name("app.ev"),
                runway: Some(short(true, None)),
                default_rows: None,
            }],
        });
        let finding = &parent_findings(&d)[0];
        assert_eq!(finding.remedy.as_deref(), Some("pbps plan --env prod"));
        assert!(
            finding.message.contains("a plan applied here"),
            "{}",
            finding.message
        );
        assert!(!finding.message.contains("extend"), "{}", finding.message);
    }

    /// A horizon whose target is past the key's axis names the edge it
    /// passes and never a target value, which does not exist (#2036). The
    /// declarations that reach it are a plan to apply.
    #[test]
    fn a_horizon_past_the_keys_axis_names_the_edge_and_not_a_target() {
        for (edge, said) in [
            (
                "year 9999, the last the calendar supports",
                "should run past year 9999, the last the calendar supports, which only a \
                 partition with no upper end (MAXVALUE) reaches, and",
            ),
            (
                "the largest integer value, 2147483647",
                "should run past the largest integer value, 2147483647, which only a \
                 partition with no upper end (MAXVALUE) reaches, and",
            ),
        ] {
            let mut runway = short(true, None);
            if let pbps_db::doctor::Runway::Short(short) = &mut runway {
                short.reach = pbps_db::doctor::Reach::Beyond(edge.to_owned());
            }
            let d = partitioned(pbps_db::doctor::RunwayReport {
                parents: vec![pbps_db::doctor::ParentRunway {
                    parent: name("app.ev"),
                    runway: Some(runway),
                    default_rows: None,
                }],
            });
            let findings = parent_findings(&d);
            assert_eq!(findings.len(), 1, "{findings:?}");
            let finding = &findings[0];
            assert_eq!(finding.id, "doctor.partition-runway");
            assert_eq!(finding.severity, output::Severity::Warning);
            assert!(finding.message.contains(said), "{}", finding.message);
            assert!(
                finding.message.contains("a plan applied here")
                    && !finding.message.contains("at least"),
                "{}",
                finding.message
            );
            assert_eq!(finding.remedy.as_deref(), Some("pbps plan --env prod"));
        }
    }

    /// The step the remedy needs is the newest partition's, and one that has
    /// no spelling is a placeholder rather than a guess.
    #[test]
    fn a_width_the_generator_cannot_spell_is_a_placeholder() {
        let mut runway = short(false, None);
        if let pbps_db::doctor::Runway::Short(short) = &mut runway {
            short.every = None;
            short.reach = pbps_db::doctor::Reach::Partitions(3);
        }
        let d = partitioned(pbps_db::doctor::RunwayReport {
            parents: vec![pbps_db::doctor::ParentRunway {
                parent: name("app.ev"),
                runway: Some(runway),
                default_rows: None,
            }],
        });
        let finding = &parent_findings(&d)[0];
        assert!(
            finding
                .message
                .contains("for 3 partitions, counting the one holding the newest rows"),
            "{}",
            finding.message
        );
        let remedy = finding.remedy.as_deref().unwrap();
        assert!(remedy.contains("--every \"<step>\""), "{remedy}");
        assert!(!crate::report::has_bare_placeholder(remedy), "{remedy}");
    }

    #[test]
    fn rows_in_the_default_name_the_move_that_takes_them() {
        let missing: Vec<_> = (1..=5)
            .map(|m| name(&format!("app.ev_2027_{m:02}")))
            .collect();
        let held = |holding: Vec<pbps_model::ObjectName>| {
            partitioned(pbps_db::doctor::RunwayReport {
                parents: vec![pbps_db::doctor::ParentRunway {
                    parent: name("app.ev"),
                    runway: None,
                    default_rows: Some(pbps_db::doctor::DefaultRows::Held {
                        default: name("app.ev_rest"),
                        missing: missing.clone(),
                        holding,
                    }),
                }],
            })
        };
        // Which partition holds rows, when the read could say: that one is
        // named, and it is the one the remedy moves.
        let findings = parent_findings(&held(vec![name("app.ev_2027_03")]));
        assert_eq!(findings.len(), 1, "{findings:?}");
        let finding = &findings[0];
        assert_eq!(finding.id, "doctor.partition-default-rows");
        assert_eq!(finding.severity, output::Severity::Warning);
        for named in [
            "app.ev_rest holds rows inside the range of app.ev_2027_03, which app.ev's",
            "DEC-1547.1",
            "`pbps move-rows`",
        ] {
            assert!(
                finding.message.contains(named),
                "{named:?} in {}",
                finding.message
            );
        }
        let remedy = finding.remedy.as_deref().unwrap();
        assert_eq!(
            remedy,
            "pbps move-rows app.ev_2027_03 --max-rows \"<max-rows>\" --reason \"\""
        );
        assert!(!crate::report::has_bare_placeholder(remedy), "{remedy}");
        // When it could not, the declared partitions it might be are named,
        // a few and a count, but the remedy names none of them: the first is
        // an arbitrary one, and the range may hold no row (#1926).
        let finding = &parent_findings(&held(Vec::new()))[0];
        assert!(
            finding.message.contains(
                "holds rows inside one of the partitions app.ev_2027_01, app.ev_2027_02, \
                 app.ev_2027_03, and 2 more, which"
            ),
            "{}",
            finding.message
        );
        let remedy = finding.remedy.as_deref().unwrap();
        assert_eq!(
            remedy,
            "pbps move-rows \"<partition>\" --max-rows \"<max-rows>\" --reason \"\""
        );
        assert!(!crate::report::has_bare_placeholder(remedy), "{remedy}");
        // No candidate is recorded as the target, whichever it is.
        for candidate in &missing {
            assert!(
                !remedy.contains(&candidate.raw().to_string()),
                "{candidate} in {remedy}",
                candidate = candidate.shown()
            );
        }
        // Several holding partitions: the first of them is named, not a
        // placeholder, and not a partition that was only a candidate.
        let finding =
            &parent_findings(&held(vec![name("app.ev_2027_04"), name("app.ev_2027_02")]))[0];
        assert_eq!(
            finding.remedy.as_deref(),
            Some("pbps move-rows app.ev_2027_04 --max-rows \"<max-rows>\" --reason \"\"")
        );
    }

    /// Absent, empty and unreadable are three different things. An unreadable
    /// answer is a finding of its own, never silence, and each question
    /// reports for itself.
    #[test]
    fn a_question_that_could_not_be_answered_is_its_own_finding() {
        let d = partitioned(pbps_db::doctor::RunwayReport {
            parents: vec![pbps_db::doctor::ParentRunway {
                parent: name("app.ev"),
                runway: Some(pbps_db::doctor::Runway::Unknown(
                    "permission denied for table ev".to_owned(),
                )),
                default_rows: Some(pbps_db::doctor::DefaultRows::Unknown(
                    "canceling statement due to statement timeout".to_owned(),
                )),
            }],
        });
        let findings = parent_findings(&d);
        let ids: Vec<&str> = findings.iter().map(|f| f.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "doctor.partition-runway-unknown",
                "doctor.partition-default-rows-unknown"
            ]
        );
        assert!(
            findings
                .iter()
                .all(|f| f.severity == output::Severity::Warning)
        );
        assert!(
            findings[0]
                .message
                .contains("permission denied for table ev")
        );
        assert!(findings[0].message.contains("undetermined, not fine"));
        assert!(findings[1].message.contains("statement timeout"));
        assert_eq!(
            findings[0].remedy.as_deref(),
            Some("pbps doctor --env prod")
        );
        // The whole read failing is one finding for the environment.
        let mut d = EnvDiagnosis::unknown("prod".to_owned(), Some("prod".to_owned()), "ready");
        d.partitions = PartitionCheck::Unreadable("cannot read recorded identities".to_owned());
        let findings = parent_findings(&d);
        assert_eq!(findings.len(), 1, "{findings:?}");
        assert_eq!(findings[0].id, "doctor.partition-runway-unknown");
        assert!(
            findings[0]
                .message
                .contains("cannot read recorded identities")
        );
    }

    /// Negative: nothing asked, and nothing found, report nothing. A covered
    /// horizon is a parent with no entry in the report.
    #[test]
    fn a_covered_horizon_and_a_question_not_asked_report_nothing() {
        let d = EnvDiagnosis::unknown("prod".to_owned(), Some("prod".to_owned()), "ready");
        assert!(parent_findings(&d).is_empty());
        let d = partitioned(pbps_db::doctor::RunwayReport::default());
        assert!(parent_findings(&d).is_empty());
        assert!(
            env_findings(
                &d,
                false,
                &pbps_pg::Postgres::new(),
                pbps_db::Driver::Postgres
            )
            .is_empty()
        );
    }

    /// A parent whose name cannot be written in a shell without quoting still
    /// gets a remedy that pastes, or a placeholder that says what to fill in.
    #[test]
    fn a_parent_name_the_shell_would_misread_is_not_pasted_bare() {
        let d = partitioned(pbps_db::doctor::RunwayReport {
            parents: vec![pbps_db::doctor::ParentRunway {
                parent: name("app.\"a b$c\""),
                runway: Some(short(false, None)),
                default_rows: None,
            }],
        });
        let remedy = parent_findings(&d)[0].remedy.clone().unwrap();
        assert!(!remedy.contains("$c"), "{remedy}");
        assert!(!crate::report::has_bare_placeholder(&remedy), "{remedy}");
    }

    #[test]
    fn unanswerable_counts_environments_not_findings_across_every_engine() {
        let diag = |environments: Vec<EnvDiagnosis>| Diagnosis {
            project_file: "pbps.yml".into(),
            declarations: "schema".into(),
            identity_dir: ".pbps/ids".into(),
            dialect: "postgres",
            tables: 0,
            modules: 0,
            git: true,
            environments,
        };
        // One environment with two independent unanswerable failures counts as 1.
        let make_one = || {
            let mut one = EnvDiagnosis::unknown("local".into(), Some("local".into()), "ready");
            one.schemas_unread = Some("schema probe failed".into());
            one.server_capabilities_unknown = Some("version probe failed".into());
            one
        };
        let one = make_one();
        let findings = env_findings(
            &one,
            false,
            &pbps_pg::Postgres::new(),
            pbps_db::Driver::Postgres,
        );
        assert_eq!(
            findings
                .iter()
                .filter(|f| is_unanswerable_finding(f))
                .count(),
            2,
            "fixture must produce two unanswerable findings on one environment"
        );
        let report = output::Report::new("doctor", findings, Some(diag(vec![one])));
        assert_eq!(unanswerable(&report), 1);
        let err = outcome(&report).unwrap_err().to_string();
        assert!(
            err.contains("1 environment(s) could not be checked"),
            "{err}"
        );

        // Two unanswerable environments (with 3 total unanswerable findings) plus
        // one healthy environment count as 2.
        let one = make_one();
        let two = EnvDiagnosis::unknown("staging".into(), Some("staging".into()), "unreachable");
        let ready = EnvDiagnosis::unknown("prod".into(), Some("prod".into()), "ready");
        let mut mixed_findings = env_findings(
            &one,
            false,
            &pbps_pg::Postgres::new(),
            pbps_db::Driver::Postgres,
        );
        mixed_findings.extend(env_findings(
            &two,
            false,
            &pbps_pg::Postgres::new(),
            pbps_db::Driver::Postgres,
        ));
        mixed_findings.extend(env_findings(
            &ready,
            false,
            &pbps_pg::Postgres::new(),
            pbps_db::Driver::Postgres,
        ));
        let report =
            output::Report::new("doctor", mixed_findings, Some(diag(vec![one, two, ready])));
        assert_eq!(unanswerable(&report), 2);
        let err = outcome(&report).unwrap_err().to_string();
        assert!(
            err.contains("2 environment(s) could not be checked"),
            "{err}"
        );

        // Negative: an environment with a checked schema gap is exit 2 (Found),
        // not an unanswerable environment.
        let lacking = absent("app");
        let lacking_findings = env_findings(
            &lacking,
            false,
            &pbps_sqlite::dialect::Sqlite::default(),
            pbps_db::Driver::Sqlite,
        );
        let report = output::Report::new("doctor", lacking_findings, Some(diag(vec![lacking])));
        assert_eq!(unanswerable(&report), 0);
        assert!(
            outcome(&report)
                .unwrap_err()
                .downcast_ref::<crate::Found>()
                .is_some()
        );
    }

    #[test]
    fn doctor_rendering_and_findings_use_the_sqlite_profile_without_server_or_resolver_noise() {
        let mut env = EnvDiagnosis::unknown("local".into(), Some("local".into()), "ready");
        env.server_version = Some("SQLite 3.54.1".into());
        env.supports_online = Some(false);
        env.supports_create_or_alter = None;
        // Even if a discovery value were carried, an engine without a resolver
        // omits the resolver-discovery block when rendered.
        env.resolver = Some(pbps_db::engine::discovery_not_available("SQLite"));

        let sqlite = pbps_sqlite::dialect::Sqlite::default();
        let findings = env_findings(&env, true, &sqlite, pbps_db::Driver::Sqlite);
        assert!(
            findings.is_empty(),
            "healthy SQLite env with supports_online=false must emit no edition/module findings: {findings:?}"
        );

        // Negative: SQL Server still emits `edition.no-online` when `supports_online` is false.
        let mssql_findings = env_findings(&env, false, &pbps_mssql::Mssql, pbps_db::Driver::Mssql);
        assert!(
            mssql_findings.iter().any(|f| f.id == "edition.no-online"),
            "{mssql_findings:?}"
        );

        let report = output::Report::new(
            "doctor",
            findings,
            Some(Diagnosis {
                project_file: "pbps.yml".into(),
                declarations: "schema".into(),
                identity_dir: ".pbps/ids".into(),
                dialect: "sqlite",
                tables: 1,
                modules: 0,
                git: true,
                environments: vec![env],
            }),
        );
        let rendered = render(&report, pbps_db::Driver::Sqlite);
        assert!(
            rendered.contains("                 library SQLite 3.54.1\n"),
            "{rendered}"
        );
        assert!(!rendered.contains("server  SQLite"), "{rendered}");
        assert!(!rendered.contains("resolver compatibility:"), "{rendered}");
        assert!(!rendered.contains("no image suggestion:"), "{rendered}");
        assert!(!rendered.contains("unknown binding-adapter"), "{rendered}");
        assert!(
            rendered.contains("Nothing to report; this project is ready."),
            "{rendered}"
        );

        // Negative: a server engine still renders `server  ` and the resolver block.
        let pg_rendered = render(&report, pbps_db::Driver::Postgres);
        assert!(
            pg_rendered.contains("                 server  SQLite 3.54.1\n"),
            "{pg_rendered}"
        );
        assert!(
            pg_rendered.contains("resolver compatibility: unverified"),
            "{pg_rendered}"
        );

        // Unreachable SQLite file names the path, existence, and permissions —
        // never host or firewall.
        let unreachable =
            EnvDiagnosis::unknown("local".into(), Some("local".into()), "unreachable");
        let unreachable_findings =
            env_findings(&unreachable, false, &sqlite, pbps_db::Driver::Sqlite);
        let remedy = unreachable_findings[0].remedy.as_deref().unwrap();
        assert!(
            remedy.contains("path") && remedy.contains("exists") && remedy.contains("permissions"),
            "{remedy}"
        );
        assert!(
            !remedy.contains("host") && !remedy.contains("firewall"),
            "{remedy}"
        );
        // Negative: server engines keep the host/firewall remedy.
        let server_remedy = env_findings(
            &unreachable,
            false,
            &pbps_pg::Postgres::new(),
            pbps_db::Driver::Postgres,
        )[0]
        .remedy
        .clone()
        .unwrap();
        assert!(
            server_remedy.contains("host") && server_remedy.contains("firewall"),
            "{server_remedy}"
        );

        // The account is shown where there is one, escaped, and SQLite has
        // none to show.
        let mut shown = EnvDiagnosis::unknown("local".into(), Some("local".into()), "ready");
        let rendered_with = |env: EnvDiagnosis| {
            let report = output::Report::new(
                "doctor",
                Vec::new(),
                Some(Diagnosis {
                    project_file: "pbps.yml".into(),
                    declarations: "schema".into(),
                    identity_dir: ".pbps/ids".into(),
                    dialect: "postgres",
                    tables: 0,
                    modules: 0,
                    git: true,
                    environments: vec![env],
                }),
            );
            render(&report, pbps_db::Driver::Postgres)
        };
        assert!(!rendered.contains("account "), "{rendered}");
        shown.account = Some("deploy\nrole".to_owned());
        let with = rendered_with(shown);
        assert!(
            with.contains("                 account deploy\\nrole\n"),
            "{with}"
        );
    }
}
