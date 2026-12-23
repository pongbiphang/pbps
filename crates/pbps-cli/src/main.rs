//! `pbps` — declarative database schema version control.

use crate::emission::Engine as _;
use pbps_diff::order::{PlanningPlan, finish};
mod adopt;
mod artifact;
mod baseline;
mod computed_order;
mod cost;
mod db;
mod declaration_file;
mod dependencies;
mod dependents;
mod deploy;
mod dev;
mod doctor;
use pbps_cli::emission;
mod drop_requirement;
mod engine;
mod explain;
mod externals_draft;
mod fmt_paths;
mod fmt_write;
mod hooks;
mod ids_cmd;
mod ids_store;
mod init;
mod integration;
mod intent_batch;
mod key;
mod object_order;
mod output;
mod partitions;
mod paths;
mod pins;
mod plan_assert;
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "#1165 PR D wires the `test` command")
)]
mod plan_test;
mod plan_transaction;
mod prompt;
mod publication;
mod reason_input;
mod rehearsal;
mod rename_files;
mod rename_state;
mod report;
mod resolution;
mod retirements;
mod row_security;
mod saved_plan;
mod state_data_work;
mod state_history;
mod state_list;
mod status;
#[cfg(test)]
mod test_pg;
#[cfg(test)]
#[path = "../../pbps-model/tests/support/plan_ids.rs"]
mod test_plan_ids;
#[cfg_attr(
    any(not(test), not(target_os = "linux")),
    expect(
        dead_code,
        reason = "#1165 PR D wires the `test` command; only Linux builds its tests"
    )
)]
mod test_scratch;

#[cfg(test)]
fn fixture_ordered<D: Dialect + ?Sized>(
    cs: pbps_model::ChangeSet,
    dialect: &D,
) -> pbps_diff::order::AdmittedPlan<D> {
    let wire = pbps_model::SavedPlan::new(
        pbps_model::PlanOrigin::Database,
        dialect.name(),
        "2026-10-22",
        pbps_model::PlanBaseline {
            description: "fixture".into(),
            checksum: "fixture".into(),
            database_collation: None,
            time_zone: None,
        },
        cs,
        IdsFile::default(),
    );
    let approved = wire.wire_fingerprint();
    pbps_diff::order::admit(
        wire,
        dialect,
        std::path::Path::new("fixture.json"),
        &approved,
    )
    .unwrap()
}

/// The command ran correctly and found something the user must act on.
///
/// Not a failure of the tool, so it must not look like one. A scheduled
/// drift-watch pipeline (SPEC §10) needs to tell "the database moved" from "the
/// tool could not reach it": the first pages the schema owner, the second pages
/// whoever runs CI. One exit code for both would send every alert to the wrong
/// person half the time — and the same split holds for every read-only command,
/// which is why this is not specific to drift (SPEC §14.1).
///
/// Three codes in total: 0 success, [`EXIT_FINDING`] a finding, 1 anything that
/// stopped the tool from answering.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct Found(String);

impl Found {
    /// A finding whose detail has already been printed.
    ///
    /// The empty message is load-bearing: [`main`] prints nothing for it, so a
    /// report that has already listed twelve problems is not followed by a
    /// thirteenth line restating that there were problems.
    pub fn reported() -> Self {
        Found(String::new())
    }

    /// A finding whose one-line summary is the whole of the output.
    pub fn new(message: impl Into<String>) -> Self {
        Found(message.into())
    }
}

/// Keep the differ's reasons until the caller chooses human or JSON output.
/// A count-only anyhow error loses both the affected objects and their remedies.
#[derive(Debug, thiserror::Error)]
#[error("{} change(s) cannot be expressed", .0.len())]
pub struct Unexpressible(Vec<pbps_diff::DiffError>);

/// Says each difference `plan` cannot express, in the form asked for.
///
/// Structured, not wrapped through `or_unanswerable`: there is one error per
/// change, and collapsing them into a single message would throw away the
/// column name that is the whole remedy. Each becomes its own finding, carrying
/// the id a future `policies:` block can re-weight. The findings `plan` had
/// gathered before the refusal follow them, as `plan --db` keeps its own
/// (#1703); the human form printed those as it went.
fn report_unexpressible(
    json: bool,
    errors: Vec<pbps_diff::DiffError>,
    beside: Vec<output::Finding>,
) -> Unexpressible {
    let errors = Unexpressible(errors);
    if json {
        let mut findings = errors.findings();
        findings.extend(beside);
        output::unanswerable("plan", findings);
    } else {
        errors.print_human();
    }
    errors
}

/// What an offline plan could not read, as notes a JSON consumer keys on: the
/// same evidence the human report gives (SPEC §9.8).
fn skipped_notes(
    skipped: &[pbps_diff::order::deployment::schedule::Skipped],
) -> impl Iterator<Item = output::Finding> + '_ {
    skipped
        .iter()
        .map(|skip| output::Finding::note(skip.id(), skip.to_string()))
}

/// The note that `renamed_from` annotations the identity file holds are now
/// redundant, with the `fmt` that strips them.
fn say_redundant_annotations(json: bool, findings: &mut Vec<output::Finding>) {
    findings.push(
        output::Finding::note(
            "fmt.redundant-annotation",
            "the `renamed_from` annotation(s) absorbed into the identity file are now redundant",
        )
        .remedy("pbps fmt"),
    );
    if !json {
        println!("run `pbps fmt` to strip the now-redundant `renamed_from` annotation(s)");
    }
}

impl Unexpressible {
    fn findings(&self) -> Vec<output::Finding> {
        self.0
            .iter()
            .map(|error| output::Finding::error("change.unexpressible", error.to_string()))
            .collect()
    }

    fn print_human(&self) {
        for error in &self.0 {
            eprintln!("  {error}");
        }
    }
}

/// The exit code for [`Found`].
const EXIT_FINDING: i32 = 2;

use std::borrow::Cow;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, bail};
use clap::{Args, CommandFactory as _, Parser, Subcommand};
use intent_batch::IntentBatch;

use pbps_config::{DialectName, Project};
use pbps_dialect::Dialect;
use pbps_diff::{Context, RenameSource, Side};
use pbps_model::{ColumnRef, IdsFile, Intent, Schema, TableName};

#[derive(Parser)]
#[command(
    name = "pbps",
    version,
    about = "Declarative database schema version control"
)]
pub struct Cli {
    /// Project directory. Existing commands search upwards for pbps.yml; init
    /// creates it here. Defaults to the current directory.
    #[arg(long, global = true)]
    project: Option<PathBuf>,

    /// Never ask a question, even on a terminal.
    ///
    /// It declines the prompt; it can never answer one. No flag may supply
    /// rename or drop intent (SPEC §14.3), so this only ever makes the run more
    /// conservative — which is why it is safe to put in a shell alias.
    #[arg(long, global = true)]
    no_input: bool,

    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum TestAction {
    /// Maintain the fixtures a test manifest pins
    Fixtures {
        #[command(subcommand)]
        action: FixtureAction,
    },
}

#[derive(Subcommand)]
enum FixtureAction {
    /// Advance one fixture's pin, only if its edited SQL leaves the same data and allocators
    Repin {
        /// The fixture's name in the manifest
        name: String,
        /// The full commit id to advance the pin to
        #[arg(long)]
        at: String,
        #[arg(long)]
        manifest: Option<PathBuf>,
        #[arg(long, default_value = "human")]
        format: OutputFormat,
    },
}

/// Arguments of `pbps plan`.
#[derive(Args)]
struct PlanArgs {
    /// Compute an applyable plan against this environment as queried
    #[command(flatten)]
    target: TargetArgs,

    /// Which git revision to use as the baseline
    #[arg(long, default_value = "HEAD")]
    since: String,

    /// Use the named state snapshot as the baseline instead (for use without git)
    #[arg(long, conflicts_with = "since")]
    base: Option<PathBuf>,

    /// CI mode: change no files, and fail if the identity file is out of date
    #[arg(long)]
    check: bool,

    /// Write the change set out as JSON
    #[arg(long)]
    out: Option<PathBuf>,

    /// Write the plan as a SQL script (a preview; never hand-edited)
    #[arg(long)]
    sql: Option<PathBuf>,

    /// Plan one logical change for a staged apply: run outside a transaction,
    /// one statement at a time, with a checkpoint in the ledger. Needs --db/--env
    #[arg(long)]
    staged: bool,

    /// Rehearse the plan against a throwaway engine: "docker://<image>", or a
    /// connection string to a server pbps may create a scratch database on
    #[arg(long)]
    dev: Option<String>,

    /// Skip configured dev rehearsal while still resolving and recording ids
    #[arg(long)]
    no_dev: bool,

    /// Select a named resolver for PostgreSQL target planning. When needed, it
    /// resolves bindings and publishes a plan for transactional apply, which
    /// rechecks the saved evidence. SQL Server resolution and SQLite are
    /// refused by name
    #[arg(long, value_name = "PROFILE")]
    resolve_with: Option<String>,

    /// Skip the rehearsal of a connected plan (on the selected resolver's
    /// scratch, or in process for SQLite), and seal the plan as not rehearsed.
    /// Needs --db/--env; the same switch as `rehearse: false` under an
    /// environment
    #[arg(long)]
    no_rehearse: bool,

    /// Run this reviewed read-only SQL assertion against the target while
    /// planning (repeatable; needs --db/--env). Zero rows is a pass; a plan
    /// is written only if every one passes. The login comes from
    /// PBPS_ASSERTION_CONN, never from --db. Recorded in the plan; never
    /// run again at apply
    #[arg(long = "assert", value_name = "FILE")]
    assertions: Vec<PathBuf>,

    /// human (default) or json. With --db/--env, JSON reports change counts,
    /// connected checks and findings. --out writes the separate saved plan
    /// accepted by apply; inspect it with `pbps explain --plan`
    #[arg(long, default_value = "human")]
    format: OutputFormat,
}

#[derive(Subcommand)]
enum Command {
    /// Test a candidate in an owned disposable server database; writes no plan file
    #[command(args_conflicts_with_subcommands = true)]
    Test {
        #[arg(long, conflicts_with = "cleanup")]
        manifest: Option<PathBuf>,
        /// Reconcile owned leftovers without loading project or SQL inputs
        #[arg(long)]
        cleanup: bool,
        #[arg(long, default_value = "human")]
        format: OutputFormat,
        #[command(subcommand)]
        action: Option<TestAction>,
    },
    /// Record several explicit rename/drop decisions together, or none
    // Keep large argument construction in its own frame, as for drop options:
    // clap startup must fit Windows' 1 MiB main stack (#2493, #2523).
    Intent(Box<intent_batch::BatchArgs>),

    /// Browse local read views of environments, drift, saved plans and history
    Ui,

    /// Create a new project, optionally adopting an existing database
    Init(init::InitArgs),

    /// Compare the declarations against a baseline and produce a change plan
    // Boxed like `Intent`: the flags are many, and an inline payload grew `Command`
    // past the Windows stack-size bound (command_stack_tests).
    Plan(Box<PlanArgs>),

    /// Print the JSON Schema for the declaration format or for pbps.yml
    ///
    /// For editors, including air-gapped ones: `pbps schema --kind declaration
    /// --out .pbps-declaration.schema.json` needs no network and no service.
    Schema {
        /// declaration (default) or config
        #[arg(long, default_value = "declaration")]
        kind: integration::SchemaKind,

        /// Where to write. Defaults to standard output
        #[arg(long, short)]
        out: Option<PathBuf>,
    },

    /// Print a shell completion script
    Completions {
        /// bash, zsh, fish, elvish or powershell
        shell: clap_complete::Shell,
    },

    /// Write one man page per command into a directory
    Man {
        #[arg(long, short, default_value = "man")]
        out: PathBuf,
    },

    /// Check whether this project and its environments are ready
    Doctor {
        /// Check only this target. Without one, every configured environment.
        /// `--db` is what CI passes from a secret, as for every other connected
        /// command
        #[command(flatten)]
        target: TargetArgs,

        /// human (default) or json
        #[arg(long, default_value = "human")]
        format: OutputFormat,

        /// Resolve project input paths without loading declarations or contacting environments
        #[arg(long, conflicts_with_all = ["db", "env"])]
        paths_only: bool,
    },

    /// Explain a saved plan to whoever has to approve it
    Explain {
        /// The plan.json written by `pbps plan --out`
        #[arg(long)]
        plan: PathBuf,

        /// Optionally check whether that environment is mid-deployment — the one
        /// question the plan file cannot answer
        #[command(flatten)]
        target: TargetArgs,

        /// human (default) or json
        #[arg(long, default_value = "human")]
        format: OutputFormat,
    },

    /// Check that the declarations are valid, without comparing to a baseline
    Validate {
        /// human (default) or json
        #[arg(long, default_value = "human")]
        format: OutputFormat,

        /// Evaluate the policy rules only for objects changed since this git
        /// revision, so a large estate can adopt a rule gradually
        #[arg(long)]
        since: Option<String>,
    },

    /// Rewrite the declarations in canonical form
    Fmt {
        /// Declaration files to format; with none, every declaration file
        paths: Vec<PathBuf>,

        /// Only check; exit non-zero if any file needs rewriting, and change nothing
        #[arg(long)]
        check: bool,

        /// human (default) or json
        #[arg(long, default_value = "human")]
        format: OutputFormat,
    },

    /// Record a column rename
    Rename {
        /// The old fully qualified column name, e.g. dbo.customer.customer_name
        from: String,
        /// The new column name, without the table
        to: String,
    },

    /// Record a table rename
    RenameTable { from: String, to: String },

    /// Record a column drop
    Drop {
        /// The fully qualified column name, e.g. dbo.customer.national_id
        column: String,
        /// Why it is being dropped; required for audit
        #[arg(long)]
        reason: pbps_model::Reason,
        // Build these shared options in their own frame: adding them inline to
        // the command tree overflowed Windows' 1 MiB main stack even at startup.
        #[command(flatten)]
        requirement: Box<drop_requirement::Args>,
    },

    /// Record a table drop
    DropTable {
        table: String,
        #[arg(long)]
        reason: pbps_model::Reason,
        #[command(flatten)]
        requirement: Box<drop_requirement::Args>,
    },

    /// Record a database role rename (ADR-0005)
    RenameRole { from: String, to: String },

    /// Record a database role drop
    DropRole {
        role: String,
        /// Why it is being dropped; required for audit
        #[arg(long)]
        reason: pbps_model::Reason,
    },

    /// Record an extension drop: the package, every member of it (a table of its
    /// own included, with its rows) and anything marked as depending on it
    /// (DEC-2447.8)
    DropExtension {
        extension: String,
        /// Why it is being dropped; required for audit
        #[arg(long)]
        reason: pbps_model::Reason,
    },

    /// Record a text search configuration or dictionary drop (DEC-2728.2)
    DropSearch {
        /// `config app.docs` or `dictionary app.words`
        search: String,
        /// Why it is being dropped; required for audit
        #[arg(long)]
        reason: pbps_model::Reason,
    },

    /// Record an exclusion constraint drop: the guarantee it enforced is given
    /// up, and the retirement is what lets a plan drop it (DEC-2448.4)
    DropExclusion {
        /// The table that holds it, e.g. app.booking
        table: String,
        /// The constraint's name
        name: String,
        /// Why it is being dropped; required for audit
        #[arg(long)]
        reason: pbps_model::Reason,
        /// The git revision whose declarations still hold the constraint: the
        /// record keeps the definition it retires. After the declarations that
        /// dropped it were committed, name the revision before them
        #[arg(long, default_value = "HEAD")]
        since: String,
    },

    /// Allow a new range partition to take its rows from the DEFAULT partition
    /// beside it (#1788)
    MoveRows {
        /// The new range partition, e.g. app.events_2030
        table: String,
        /// The most rows the move may take; above it, the apply refuses and
        /// moves nothing
        #[arg(long, value_parser = clap::value_parser!(u64).range(1..))]
        max_rows: u64,
        /// Why moving the rows is acceptable here; required for audit
        #[arg(long)]
        reason: pbps_model::Reason,
    },

    /// Record how a column's values are converted when its type changes in a
    /// way the engine cannot do by itself (#2331)
    Convert {
        /// The fully qualified column, e.g. app.orders.amount
        column: String,
        /// The expression that makes the new value from the column's old one,
        /// e.g. `amount::integer`. `-` reads it from standard input
        #[arg(long)]
        using: String,
        /// The type the column has where this conversion applies. Defaults to
        /// its type in the declarations at HEAD
        #[arg(long)]
        from: Option<String>,
    },

    /// Approve a blocking partitioned-table rewrite, or withdraw an approval
    ///
    /// Approving switches the table's identities in the identity file at once;
    /// commit it with the declarations. `--withdraw` is the offline inverse.
    RebuildTable {
        table: String,
        /// The most rows the rewrite may copy
        #[arg(long, value_parser = clap::value_parser!(u64).range(1..),
              required_unless_present = "withdraw", conflicts_with = "withdraw")]
        max_rows: Option<u64>,
        /// Why a blocking rewrite is acceptable here; required for audit
        #[arg(
            long,
            required_unless_present = "withdraw",
            conflicts_with = "withdraw"
        )]
        reason: Option<pbps_model::Reason>,
        /// Restore the source identities and drop the approval, in the file only
        #[arg(long)]
        withdraw: bool,
    },

    /// Generate the declarations of a partitioned table's next partitions
    Partitions {
        #[command(subcommand)]
        command: PartitionsCommand,
    },

    /// Draft a resolver's files from the target
    Resolver {
        #[command(subcommand)]
        command: ResolverCommand,
    },

    /// Render documentation and an ERD from the declarations
    Docs {
        /// markdown, html or erd
        #[arg(long, default_value = "markdown")]
        format: pbps_docs::Format,

        /// Where to write. Defaults to standard output
        #[arg(long, short)]
        out: Option<PathBuf>,

        /// Heading for the document
        #[arg(long, default_value = "Database schema")]
        title: String,
    },

    /// Reverse-generate declarations from an existing database
    Pull {
        #[command(flatten)]
        target: TargetArgs,

        /// Overwrite existing declarations and identity file
        #[arg(long)]
        force: bool,

        /// Also declare this table's rows as reference data (`data: exact`);
        /// repeatable
        #[arg(long = "data", value_name = "TABLE")]
        data: Vec<String>,

        /// Declare this partitioned parent's partitions external: another
        /// tool creates and drops them, and pbps manages the parent alone;
        /// repeatable. pg_partman's parents are found without it
        #[arg(long = "partitions-external", value_name = "TABLE")]
        partitions_external: Vec<String>,

        /// Select this installed extension for management (exact schema/version); repeatable
        #[arg(long = "extension", value_name = "NAME")]
        extensions: Vec<String>,
    },

    /// Run a saved plan against the environment it was computed for
    Apply {
        #[command(flatten)]
        target: TargetArgs,

        /// The plan.json written by `pbps plan --db --out`
        #[arg(long)]
        plan: PathBuf,

        /// SHA-256 printed by `pbps explain` for the artifact the deployment
        /// gate approved
        #[arg(long, value_parser = plan_checksum_arg)]
        checksum: String,

        /// Risk classes this deployment is approved for, comma-separated; an
        /// empty value, or none at all, approves none
        //
        // Valueless as well as empty: Windows PowerShell 5.1 drops an empty
        // `""` argument on its way to a native program, so the printed resume
        // filled with nothing arrives as `--allow --staged` (#1203).
        #[arg(long, value_delimiter = ',', num_args = 0..=1, default_missing_value = "")]
        allow: Vec<AllowedRisk>,

        /// Apply a staged plan: outside a transaction, one statement at a time
        #[arg(long)]
        staged: bool,

        /// Continue a staged apply that stopped part-way through
        #[arg(long, requires = "staged")]
        resume: bool,
    },

    /// Check the live database against its recorded state
    Verify {
        #[command(flatten)]
        target: TargetArgs,

        /// text (default) or json
        #[arg(long, default_value = "human")]
        format: OutputFormat,
    },

    /// Compare the declarations with a live database, without its ledger
    ///
    /// Reads the catalog and writes nothing: no ledger is needed and none is
    /// created. Objects are paired by name. Roles, grants, row security and
    /// declared rows are not compared. Exit 0 when nothing differs, 2 when
    /// something does, 1 when the question could not be answered.
    Diff {
        #[command(flatten)]
        target: TargetArgs,

        /// text (default) or json
        #[arg(long, default_value = "human")]
        format: OutputFormat,
    },

    /// Record the database's current state in its ledger
    Snapshot {
        #[command(flatten)]
        target: TargetArgs,

        /// Record even when the database differs from the last recorded state
        #[arg(long)]
        force: bool,
    },

    /// Take the database as it stands as the new starting point
    Baseline {
        #[command(flatten)]
        target: TargetArgs,

        /// Why the difference is not being pursued; required for audit
        #[arg(long)]
        reason: pbps_model::Reason,
    },

    /// Build the whole schema from the declarations, into an empty database
    Bootstrap {
        #[command(flatten)]
        target: TargetArgs,

        /// Write the CREATE script here (useful with no database at all)
        #[arg(long)]
        sql: Option<PathBuf>,

        /// Create the SQLite database file if it does not exist yet
        #[arg(long)]
        create: bool,
    },

    /// Maintenance of the in-database state ledger
    State {
        #[command(subcommand)]
        command: StateCommand,
    },

    /// The identity tree under `ids_dir`: format, resolve (#2600)
    Ids {
        #[command(subcommand)]
        command: ids_cmd::IdsCommand,
    },

    /// Fingerprint keys for engine-assisted planning (DEC-952.1)
    Key {
        #[command(subcommand)]
        command: KeyCommand,
    },

    /// One screen across every configured environment
    Status {
        /// text (default) or json
        #[arg(long, default_value = "human")]
        format: OutputFormat,
    },

    /// Release a lock left behind by a process that died mid-apply
    Unlock {
        #[command(flatten)]
        target: TargetArgs,
    },
}

impl Command {
    /// The command name to put in an envelope, when this invocation asked for
    /// JSON and speaks one.
    ///
    /// Matched exhaustively on purpose: a new read-only command with a
    /// `--format` flag has to be added here, and the compiler says so. A
    /// wildcard arm is how the other escapes in this pattern stayed hidden for
    /// eleven review rounds.
    fn json_envelope(&self) -> Option<&'static str> {
        let (name, format) = match self {
            Command::Test {
                action:
                    Some(TestAction::Fixtures {
                        action: FixtureAction::Repin { format, .. },
                    }),
                ..
            } => ("test", *format),
            Command::Test { format, .. } => ("test", *format),
            Command::Plan(args) => ("plan", args.format),
            Command::Doctor { format, .. } => ("doctor", *format),
            Command::Validate { format, .. } => ("validate", *format),
            Command::Fmt { format, .. } => ("fmt", *format),
            Command::Verify { format, .. } => ("verify", *format),
            Command::Diff { format, .. } => ("diff", *format),
            Command::Status { format, .. } => ("status", *format),
            // Everything else either speaks no envelope (the write commands,
            // `docs`, the intent commands) or returns before discovery.
            // `explain` never reaches discovery: it returns above, with an
            // undiscoverable project reported as an unresolved *target* rather
            // than as a failure of the whole command.
            Command::Explain { .. }
            | Command::Intent(_)
            | Command::Init(_)
            | Command::Schema { .. }
            | Command::Completions { .. }
            | Command::Man { .. }
            | Command::Rename { .. }
            | Command::RenameTable { .. }
            | Command::Drop { .. }
            | Command::DropTable { .. }
            | Command::RenameRole { .. }
            | Command::DropRole { .. }
            | Command::DropExtension { .. }
            | Command::DropSearch { .. }
            | Command::DropExclusion { .. }
            | Command::MoveRows { .. }
            | Command::Convert { .. }
            | Command::RebuildTable { .. }
            | Command::Partitions { .. }
            | Command::Resolver { .. }
            | Command::Docs { .. }
            | Command::Ui
            | Command::Pull { .. }
            | Command::Apply { .. }
            | Command::Snapshot { .. }
            | Command::Baseline { .. }
            | Command::Bootstrap { .. }
            | Command::Unlock { .. }
            | Command::Ids { .. }
            | Command::Key { .. } => return None,
            // The one subcommand that speaks an envelope. Matched on its own
            // rather than folded into the arm above, because a project that
            // cannot be discovered has to reach a `state list --format json`
            // consumer as a finding and not as prose on stderr.
            Command::State {
                command: StateCommand::List { format, .. },
            } => ("state list", *format),
            Command::State {
                command: StateCommand::Show { format, .. },
            } => ("state show", *format),
            Command::State {
                command: StateCommand::Diff { format, .. },
            } => ("state diff", *format),
            Command::State {
                command: StateCommand::Export { format, .. },
            } => ("state export", *format),
            Command::State {
                command: StateCommand::RecordDataWork(args),
            } => ("state record-data-work", args.format),
            Command::State {
                command: StateCommand::Prune { .. },
            } => return None,
        };
        (format == OutputFormat::Json).then_some(name)
    }
}

#[derive(Subcommand)]
enum PartitionsCommand {
    /// Declare the range partitions that carry a table's series on to a later
    /// end (#1789)
    ///
    /// The series starts where the table's last declared range ends and runs
    /// in whole steps to --until, every partition named for its lower bound
    /// and its bound spelled as the engine prints it. Only the table's file
    /// changes; nothing is created until `plan` and `apply`, and a run that
    /// finds the series already there writes nothing.
    Extend {
        /// The partitioned table, e.g. app.events
        table: String,

        /// The step: `1month`, `7day`, `1week` or `1year` for a date or time
        /// key, a plain count such as `1000` for an integer key
        #[arg(long)]
        every: String,

        /// Where the series ends, exclusive, spelled as a full value of the
        /// key as the engine prints it: `2028-01-01`, `2028-01-01 00:00:00`,
        /// `2028-01-01 00:00:00+00` or `5000`
        #[arg(long)]
        until: String,

        /// Where the first partition starts, spelled as --until is; only for
        /// a table that declares no range yet
        #[arg(long)]
        from: Option<String>,
    },
}

#[derive(Subcommand)]
enum ResolverCommand {
    /// Draft an externals file from the target, for review (#1778)
    ///
    /// Reads, from the target's recorded dependencies, the objects outside
    /// the managed set that the deployed managed objects depend on, with the
    /// shapes those need in turn, and writes them as SQL: tables with their
    /// columns and keys, views as shape views of their output columns,
    /// enums, domains, composite types and extensions. Routines are listed
    /// by signature and never written; casts, operators, collations and
    /// operator classes are listed for writing by hand. Prints the draft
    /// unless --out names a new file.
    Externals {
        #[command(flatten)]
        target: TargetArgs,

        /// Also draft every unmanaged object in this schema, for references
        /// only undeployed declarations make; repeatable
        #[arg(long = "schema", value_name = "NAME")]
        schemas: Vec<String>,

        /// Write the draft to this file instead of stdout; an existing file
        /// is refused without --force
        #[arg(long)]
        out: Option<PathBuf>,

        /// Replace an existing --out file; never one a resolver entry or the
        /// project already uses
        #[arg(long, requires = "out")]
        force: bool,
    },
}

#[derive(Subcommand)]
enum KeyCommand {
    /// Print a new random fingerprint key, or write it to a new owner-only file
    Generate {
        /// Write the key to this new file (mode 0600) instead of stdout; an
        /// existing file is never overwritten
        #[arg(long)]
        out: Option<PathBuf>,
    },
}

#[derive(Subcommand)]
enum StateCommand {
    /// Record external data work without executing it or changing managed state
    RecordDataWork(Box<state_data_work::RecordDataWorkArgs>),

    /// Show this environment's history, newest first
    List {
        #[command(flatten)]
        target: TargetArgs,

        /// How many entries to show; 1 or more
        ///
        /// Zero is refused rather than accepted as "none": `TOP (0)` returns
        /// no rows against a full ledger, and the command reads an empty
        /// result as an empty ledger — which would report "a first apply has
        /// not finished" about an environment with years of history. The
        /// reading is sound exactly while at least one row was asked for, so
        /// the flag is what guarantees it (SPEC §9.8; absent, empty and
        /// unreadable are three answers).
        ///
        /// The top of the range is `TOP`'s own: the count reaches the server
        /// as a signed integer, and a number the server cannot hold is
        /// refused here rather than saturated behind the user's back — asking
        /// for four billion entries is a typo, and answering it with fifty is
        /// worse than saying so.
        #[arg(
            long,
            default_value_t = pbps_db::ledger::DEFAULT_KEEP,
            value_parser = clap::value_parser!(u32).range(1..=i32::MAX as i64),
        )]
        limit: u32,

        /// text (default) or json
        #[arg(long, default_value = "human")]
        format: OutputFormat,
    },

    /// Show the full snapshot and metadata recorded by one ledger entry
    Show {
        #[arg(value_parser = clap::value_parser!(i64).range(1..))]
        id: i64,
        #[command(flatten)]
        target: TargetArgs,
        #[arg(long, default_value = "human")]
        format: OutputFormat,
    },
    /// Compare two recorded states; the destination defaults to the newest entry
    Diff {
        #[arg(value_parser = clap::value_parser!(i64).range(1..))]
        from: i64,
        #[arg(value_parser = clap::value_parser!(i64).range(1..))]
        to: Option<i64>,
        #[command(flatten)]
        target: TargetArgs,
        #[arg(long, default_value = "human")]
        format: OutputFormat,
    },
    /// Write historical declarations for review and a new forward plan
    Export {
        #[arg(value_parser = clap::value_parser!(i64).range(1..))]
        id: i64,
        #[command(flatten)]
        target: TargetArgs,
        /// Replace existing declarations, including removing stale declaration files
        #[arg(long)]
        force: bool,
        #[arg(long, default_value = "human")]
        format: OutputFormat,
    },

    /// Delete all but the newest snapshots
    Prune {
        #[command(flatten)]
        target: TargetArgs,

        /// How many to keep
        #[arg(long, default_value_t = pbps_db::ledger::DEFAULT_KEEP)]
        keep: u32,
    },
}

/// Canonical SHA-256 spelling used by the review gate.
fn plan_checksum_arg(value: &str) -> Result<String, String> {
    if value.len() != 64 || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("a plan checksum must be exactly 64 hexadecimal characters".to_owned());
    }
    Ok(value.to_ascii_lowercase())
}

/// How a read-only command should speak.
///
/// `text` is kept as an alias for `human`: it is what the connected commands
/// took before this became the one spelling across all of them (SPEC §14.1),
/// and a pipeline that already passes it should not break to gain a synonym.
#[derive(Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
enum OutputFormat {
    #[value(name = "human", alias = "text")]
    Human,
    Json,
}

/// Which database to act on.
///
/// Two ways in, and they are not interchangeable in practice: `--db` is what CI
/// passes from a secret, and `--env` is what a human types. Neither is a default
/// for the other — see [`db::target`].
#[derive(Args)]
struct TargetArgs {
    /// Connection string (SQL Server / PostgreSQL) or SQLite database file path
    #[arg(long)]
    db: Option<String>,

    /// Name of an environment declared in pbps.yml
    #[arg(long)]
    env: Option<String>,
}

impl TargetArgs {
    fn resolve(&self, project: &Project) -> anyhow::Result<db::Target> {
        db::target(project, self.db.as_deref(), self.env.as_deref())
    }
}

// Keep the whole CLI off platform defaults, notably Windows' 1 MiB main
// stack. 8 MiB matches the measured Linux main stack with room for debug
// command-tree walks and platform codegen differences (DEC-2571.1).
const CLI_STACK_SIZE: usize = 8 * 1024 * 1024;

fn run_on_cli_thread(
    task: impl FnOnce() -> anyhow::Result<()> + Send + 'static,
) -> anyhow::Result<()> {
    std::thread::Builder::new()
        .name("pbps-cli".into())
        .stack_size(CLI_STACK_SIZE)
        .spawn(task)
        .context("could not start the CLI worker thread")?
        .join()
        .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
}

fn main() {
    if let Err(e) = run_on_cli_thread(run) {
        if let Some(found) = e.downcast_ref::<Found>() {
            // A report that already listed what it found prints nothing more;
            // repeating "error: drift found" underneath it would add noise, not
            // information.
            let message = found.to_string();
            if !message.is_empty() {
                eprintln!("{message}");
            }
            std::process::exit(EXIT_FINDING);
        }
        eprintln!("error: {e:#}");
        std::process::exit(1);
    }
}

fn run() -> anyhow::Result<()> {
    let mut cli = Cli::try_parse().unwrap_or_else(|mut error| {
        if error.context().any(|(kind, value)| {
            // The usage names the binary as invoked (`pbps.exe` on Windows),
            // so look for the subcommand word, not "pbps intent".
            kind == clap::error::ContextKind::Usage
                && value
                    .to_string()
                    .split_whitespace()
                    .any(|word| word == "intent")
        }) {
            error.insert(
                clap::error::ContextKind::Suggested,
                clap::error::ContextValue::StyledStrs(vec![
                    intent_batch::SINGLE_REASON_HELP.into(),
                ]),
            );
        }
        error.exit()
    });
    if let Command::Drop {
        reason,
        requirement,
        ..
    }
    | Command::DropTable {
        reason,
        requirement,
        ..
    } = &mut cli.command
        && let Some(expression) = &mut requirement.require
    {
        let resolved = if expression == "-" && reason.as_ref() == "-" {
            Err("--reason and --require cannot both read standard input".into())
        } else {
            using_expression(expression, &mut std::io::stdin().lock())
                .map_err(|e| e.replace("conversion expression", "row requirement"))
        };
        *expression = resolved.unwrap_or_else(|message: String| {
            Cli::command()
                .error(clap::error::ErrorKind::ValueValidation, message)
                .exit()
        });
    }
    if let Command::Drop { reason, .. }
    | Command::DropTable { reason, .. }
    | Command::DropRole { reason, .. }
    | Command::DropExtension { reason, .. }
    | Command::DropSearch { reason, .. }
    | Command::DropExclusion { reason, .. }
    | Command::MoveRows { reason, .. }
    | Command::RebuildTable {
        reason: Some(reason),
        ..
    } = &mut cli.command
    {
        reason_input::resolve(reason).unwrap_or_else(|error| {
            Cli::command()
                .error(clap::error::ErrorKind::ValueValidation, error)
                .exit()
        });
    }
    // Commands that create audit metadata reject a misconfigured CI identity
    // before discovery, file writes or connections (DEC-2330.1). Read-only
    // commands can still inspect history while that configuration is repaired.
    match &cli.command {
        Command::Init(_)
        | Command::Plan(_)
        | Command::Apply { .. }
        | Command::Pull { .. }
        | Command::Snapshot { .. }
        | Command::Baseline { .. }
        | Command::Bootstrap { .. }
        | Command::Intent(_)
        | Command::Rename { .. }
        | Command::RenameTable { .. }
        | Command::RenameRole { .. }
        | Command::Drop { .. }
        | Command::DropTable { .. }
        | Command::DropRole { .. }
        | Command::DropExtension { .. }
        | Command::DropSearch { .. }
        | Command::DropExclusion { .. }
        | Command::MoveRows { .. }
        | Command::Convert { .. }
        | Command::RebuildTable { .. }
        | Command::State {
            command: StateCommand::RecordDataWork(_),
        } => {
            operator_override(std::env::var("PBPS_OPERATOR"))?;
        }
        Command::Doctor { .. }
        | Command::Validate { .. }
        | Command::Fmt { .. }
        | Command::Verify { .. }
        | Command::Diff { .. }
        | Command::Status { .. }
        | Command::Explain { .. }
        | Command::Schema { .. }
        | Command::Completions { .. }
        | Command::Man { .. }
        | Command::Partitions { .. }
        | Command::Resolver { .. }
        | Command::Docs { .. }
        | Command::Ui
        | Command::Unlock { .. }
        | Command::Ids { .. }
        | Command::Key { .. }
        | Command::State { .. }
        | Command::Test { .. } => {}
    }
    // Validate the heterogeneous option pairs before even discovering a
    // project. A blank reason in the last pair must not admit an earlier one.
    let batch = if let Command::Intent(args) = &cli.command {
        Some(args.parse().unwrap_or_else(|error| {
            Cli::command()
                .error(
                    clap::error::ErrorKind::ValueValidation,
                    format!("{error:#}"),
                )
                .exit()
        }))
    } else {
        None
    };
    // The expression is read, and refused if blank, before the project is
    // discovered, so an unedited remedy changes nothing (DEC-2331.1).
    let conversion = if let Command::Convert { using, .. } = &cli.command {
        Some(
            using_expression(using, &mut std::io::stdin().lock()).unwrap_or_else(|message| {
                Cli::command()
                    .error(clap::error::ErrorKind::ValueValidation, message)
                    .exit()
            }),
        )
    } else {
        None
    };
    let start = match &cli.project {
        Some(p) => p.clone(),
        None => std::env::current_dir()?,
    };

    // `init` is the one command whose job is to create pbps.yml, so making it
    // pass discovery first would turn the first-run path into an impossibility.
    // Every other command keeps the ordinary upward discovery behaviour.
    if let Command::Init(args) = &cli.command {
        return init::cmd_init(&start, args);
    }
    // Like `init`, these three answer without a project. Requiring one would
    // mean a user could not get completions installed until after they had
    // succeeded at the thing completions are meant to help them do.
    //
    // Written as three `if let`s rather than one match with a catch-all: the
    // catch-all is what `wildcard_enum_match_arm` exists to refuse, and here it
    // would be right to refuse it — a new command that needs no project would
    // otherwise fall silently into "discover a project first".
    if let Command::Schema { kind, out } = &cli.command {
        return integration::cmd_schema(*kind, out.as_deref());
    }
    if let Command::Completions { shell } = &cli.command {
        return integration::cmd_completions(*shell);
    }
    if let Command::Man { out } = &cli.command {
        return integration::cmd_man(out);
    }
    // A key belongs to an environment, but making one needs no project: it is
    // generated before the pbps.yml that names it may exist.
    if let Command::Key {
        command: KeyCommand::Generate { out },
    } = &cli.command
    {
        return key::cmd_generate(out.as_deref());
    }
    // `explain` needs a project only to look an --env name up in pbps.yml. The
    // reviewer this command exists for may have been handed nothing but
    // plan.json, in a directory with no project at all — and the plan carries
    // its own dialect, so there is nothing else to discover. Requiring a
    // checkout here would break the command's one promise.
    if let Command::Explain {
        plan,
        target,
        format,
    } = &cli.command
    {
        // Every form of `explain` returns here, including `--env`. The `--env`
        // form does need a project — the name only means something inside a
        // `pbps.yml` — but that is a fact about the *environment*, not about
        // the explanation, whose file half is the entire point of the command
        // and must survive a reviewer with no checkout. Discovery failing used
        // to suppress the whole report, the same mistake an unset `url_env`
        // made one layer down and for the same reason.
        let resolved = match (&target.db, &target.env) {
            // Refused, not silently preferred, exactly as `db::target` refuses
            // it for every other command. Taking `--db` and ignoring `--env`
            // would check one target and print an approval command naming the
            // other — the reviewer validates one database and pastes a command
            // that applies to a different one. That is the single worst thing
            // this command can produce.
            (Some(_), Some(_)) => {
                // Through the envelope like every other refusal this command
                // can make. Added as a bare `return` one round earlier, which
                // reintroduced the escape the rest of `explain` had just been
                // cured of — a new refusal is still an answer the consumer has
                // to be able to read.
                return output::or_unanswerable(
                    "explain",
                    *format == OutputFormat::Json,
                    "target.conflicting",
                    Err(anyhow::anyhow!(
                        "--db and --env name the same thing; pass one of them"
                    )),
                );
            }
            (Some(db), None) => explain::Target::Connection(db.clone()),
            // A configured environment's engine is the project's, known before
            // its secret is read: an unset `url_env` must not hide that the
            // environment is the wrong engine for this plan (DEC-562.1). An unknown
            // environment or an unreadable project knows no engine at all.
            (None, Some(name)) => match Project::discover(&start) {
                Ok(project) => match target.resolve(&project) {
                    Ok(resolved) => explain::Target::Reachable(resolved),
                    Err(error) => explain::Target::Unresolved {
                        error,
                        driver: project
                            .environment(name)
                            .ok()
                            .map(|_| db::driver_for(project.config.dialect)),
                    },
                },
                Err(e) => explain::Target::from(Err(anyhow::Error::from(e))),
            },
            (None, None) => explain::Target::None,
        };
        return explain::cmd_explain(
            plan,
            resolved,
            target.env.as_deref(),
            *format == OutputFormat::Json,
        );
    }
    if let Command::Test {
        action:
            Some(TestAction::Fixtures {
                action:
                    FixtureAction::Repin {
                        name,
                        at,
                        manifest,
                        format,
                    },
            }),
        ..
    } = &cli.command
    {
        return plan_test::repin(
            &start,
            name,
            at,
            manifest.as_deref(),
            *format == OutputFormat::Json,
        );
    }
    if let Command::Test {
        manifest,
        cleanup,
        format,
        action: None,
    } = &cli.command
    {
        return plan_test::command(
            &start,
            manifest.as_deref(),
            *cleanup,
            *format == OutputFormat::Json,
        );
    }
    // Discovery is the one failure no command body can catch: it happens before
    // dispatch, so `validate --format json` in a directory with no readable
    // `pbps.yml` printed nothing at all and the converter reported its own
    // generic "produced no output". It is also the first failure a new user
    // meets. Which command was asked for, and whether it wanted JSON, is known
    // here — which is all the envelope needs.
    let project = match cli.command.json_envelope() {
        Some(command) => output::or_unanswerable(
            command,
            true,
            "project.undiscoverable",
            Project::discover(&start).map_err(anyhow::Error::from),
        )?,
        None => Project::discover(&start)?,
    };

    match cli.command {
        Command::Test { .. } => unreachable!("test dispatches before target discovery"),
        Command::Ui => {
            use base64::Engine as _;
            use sha2::Digest as _;
            use std::io::Write as _;
            let style_hash = base64::engine::general_purpose::STANDARD.encode(
                sha2::Sha256::digest(pbps_docs::html::style_contents().as_bytes()),
            );
            let viewer = pbps_ui::Viewer::bind(pbps_ui::Config {
                executable: std::env::current_exe()?,
                project: project.root.clone(),
                token: rand::random(),
                docs_style_hash: style_hash,
            })?;
            println!("{}", viewer.url());
            std::io::stdout().flush()?;
            // Say at launch what the viewer can change: plan and apply
            // everywhere (#1025), compose on Linux only (#494, #471). A plan
            // or apply it started shares this terminal, so Ctrl-C reaches it
            // too, exactly as it would reach `pbps apply` (DEC-1025.3).
            eprintln!(
                "{}",
                if cfg!(target_os = "linux") {
                    "Local viewer: read views; Compose change can commit a reviewed change to a new branch and push it; Plan & apply can run plan and apply with the checksum your deployment gate approved. Press Ctrl-C to stop; it also interrupts a running plan or apply."
                } else {
                    if cfg!(windows) {
                        "Local viewer: read views; Plan & apply can run plan and apply with the checksum your deployment gate approved (compose requires Linux: run pbps ui inside WSL, with the project in the WSL filesystem). Press Ctrl-C to stop; it also interrupts a running plan or apply."
                    } else {
                        "Local viewer: read views; Plan & apply can run plan and apply with the checksum your deployment gate approved (compose requires Linux). Press Ctrl-C to stop; it also interrupts a running plan or apply."
                    }
                }
            );
            viewer.serve()?;
            Ok(())
        }
        Command::Init(_)
        | Command::Schema { .. }
        | Command::Completions { .. }
        | Command::Man { .. }
        | Command::Key { .. }
        | Command::Explain { .. } => {
            unreachable!("these return before project discovery")
        }
        Command::Plan(args) => {
            let PlanArgs {
                target,
                since,
                base,
                check,
                out,
                sql,
                staged,
                dev,
                no_dev,
                resolve_with,
                no_rehearse,
                assertions,
                format,
            } = *args;
            // Every refusal below goes through the envelope, not `bail!`. These
            // are flag validations, so they run *before* `cmd_plan` and its
            // JSON handling — which is exactly why they escaped it. A consumer
            // told "produced no output" cannot say which flags contradicted.
            let json = format == OutputFormat::Json;
            //
            // `Infallible` rather than `()`: `bail!` diverged, and replacing it
            // with a call that merely *usually* returns `Err` would let a later
            // edit fall through a refusal into the work it refuses. With this
            // signature the compiler knows `refuse(..)?` cannot continue.
            let refuse = |message: &str| -> anyhow::Result<std::convert::Infallible> {
                output::or_unanswerable(
                    "plan",
                    json,
                    "flags.conflicting",
                    Err(anyhow::anyhow!("{message}")),
                )
            };
            if no_dev && dev.is_some() {
                refuse("--no-dev skips rehearsal and cannot be combined with --dev")?;
            }
            // Two commands under one name, because to a user they are one
            // question asked in two places (SPEC §7.3): the MR wants a preview,
            // the deployment wants the plan for that environment.
            if target.db.is_some() || target.env.is_some() {
                if no_dev {
                    refuse(
                        "--no-dev controls offline preview rehearsal; it cannot take --db or --env",
                    )?;
                }
                if check {
                    refuse(
                        "--check is the CI file check; it never connects, so it cannot take --db",
                    )?;
                }
                if base.is_some() {
                    refuse("--base and --db name two different baselines; pass one of them")?;
                }
                if dev.is_some() {
                    // A rehearsal answers "would this compile and converge",
                    // which is a preview's question. `plan --db` produces the
                    // artifact the deployment gate approves, and mixing the two
                    // would invite a dev-verified plan to be read as a
                    // target-verified one (SPEC §9.3).
                    refuse(
                        "--dev rehearses a preview and --db computes the plan for a real \
                         environment; run them separately",
                    )?;
                }
                refuse_aliased_outputs(
                    &project,
                    out.as_deref(),
                    sql.as_deref(),
                    None,
                    &assertions,
                    json,
                )?;
                let driver = db::driver_for(project.config.dialect);
                if let Err(finding) = refuse_plan_resolver(
                    driver,
                    &project,
                    resolve_with.as_deref(),
                    target.env.as_deref(),
                ) {
                    let report = output::Report::plain("plan", vec![finding]);
                    if json {
                        return report.emit_json();
                    }
                    eprint!("{}", output::human(&report.findings));
                    return report.outcome();
                }
                let resolver_selection = match project
                    .config
                    .select_resolver(resolve_with.as_deref(), target.env.as_deref())
                {
                    Ok(selection) => selection,
                    Err(error) => {
                        let report = output::Report::plain("plan", vec![
                            output::Finding::error("resolver.selection", error.to_string())
                                .remedy("Select a profile declared under resolvers in pbps.yml with --resolve-with <profile>."),
                        ]);
                        if json {
                            return report.emit_json();
                        }
                        eprint!("{}", output::human(&report.findings));
                        return report.outcome();
                    }
                };
                let target = output::or_unanswerable(
                    "plan",
                    json,
                    "environment.unconfigured",
                    target.resolve(&project),
                )?;
                // Read and hashed before any connection: a missing variable or
                // file stops here, naming what to fix (DEC-2401.4). Engines
                // without plan target assertions refuse before the variable is
                // demanded.
                let selected = match plan_assert::Selection::prepare_for(
                    target.driver(),
                    project.root(),
                    &assertions,
                    std::env::var(plan_assert::CONNECTION_VARIABLE),
                ) {
                    Ok(selected) => selected,
                    Err(findings) => {
                        let report = output::Report::plain("plan", findings);
                        if json {
                            return report.emit_json();
                        }
                        eprint!("{}", output::human(&report.findings));
                        return report.outcome();
                    }
                };
                let mut carried = Vec::new();
                let planned = deploy::cmd_plan_db(
                    &project,
                    &target,
                    out.as_deref(),
                    sql.as_deref(),
                    staged,
                    json,
                    resolver_selection,
                    no_rehearse,
                    selected.as_ref(),
                    &mut carried,
                );
                // A typed refusal already emitted its findings envelope. Only
                // operational failures need the unanswerable wrapper (DECISIONS 485).
                if planned.as_ref().is_err_and(|e| e.is::<Found>()) {
                    return planned;
                }
                if !json
                    && let Err(error) = &planned
                    && let Some(errors) = error.downcast_ref::<Unexpressible>()
                {
                    errors.print_human();
                }
                // With what the plan had gathered beside the failure (#1703).
                return connected_plan_outcome(json, planned, carried);
            }
            if !assertions.is_empty() {
                refuse(
                    "--assert runs SQL against the target while planning, so it needs the target: pass --db or --env",
                )?;
            }
            if resolve_with.is_some() {
                refuse(
                    "--resolve-with selects a resolver for target planning; pass --db or --env. Offline previews and --check never use a resolver",
                )?;
            }
            if no_rehearse {
                refuse(
                    "--no-rehearse turns off the rehearsal of a connected plan; pass --db or --env. Offline previews rehearse only with --dev, and --no-dev skips it",
                )?;
            }
            if staged {
                // Staged execution is a property of a plan that is going to be
                // applied, and an offline plan never is (SPEC §7.3).
                refuse(
                    "--staged describes how a plan is applied, so it needs the target: pass --db or --env",
                )?;
            }
            // `--check` changes nothing and connects to nothing, so it
            // contradicts every flag that produces an artifact or opens a
            // connection. All three are refused here, together, for one reason:
            // the `--dev` half used to be a `bail!` deep inside `cmd_plan`
            // (after the writes), which left `--format json` with empty stdout,
            // and the `--out` / `--sql` half was not refused at all — a
            // supposedly read-only check wrote the files whenever the identity
            // file happened to be current.
            //
            // Refused rather than skipped: silently not writing a file CI asked
            // for leaves the previous run's plan.sql on disk, and the job then
            // reviews an artifact no run produced.
            if check {
                if dev.is_some() {
                    refuse(
                        "--check is the CI file check; it connects to nothing, so it cannot take --dev",
                    )?;
                }
                if out.is_some() {
                    refuse("--check changes no files, so it cannot take --out")?;
                }
                if sql.is_some() {
                    refuse("--check changes no files, so it cannot take --sql")?;
                }
            }
            let source = match base {
                Some(p) => baseline::Source::File(p),
                None if since == "HEAD" => baseline::default_source(&project),
                None => baseline::Source::Git { rev: since },
            };
            cmd_plan(
                &project,
                &source,
                PlanOptions {
                    check,
                    out: out.as_deref(),
                    sql: sql.as_deref(),
                    dev: dev.as_deref(),
                    no_dev,
                    assertions: &assertions,
                    // `--check` is the CI file check and changes nothing, so it
                    // must not be able to ask a question either: a prompt there
                    // would hang a pipeline on a run that was supposed to be
                    // read-only.
                    may_prompt: !cli.no_input && !check,
                    format,
                },
            )
        }
        Command::Apply {
            target,
            plan,
            checksum,
            allow,
            staged,
            resume,
        } => {
            let target = target.resolve(&project)?;
            deploy::cmd_apply(
                &project,
                &target,
                &deploy::ApplyRequest {
                    plan_path: &plan,
                    approved_checksum: &checksum,
                    allow: &allow.into_iter().filter_map(|a| a.0).collect(),
                    staged,
                    resume,
                },
            )
        }
        Command::Doctor {
            target,
            format,
            paths_only,
        } => {
            if paths_only {
                return doctor::input_paths(&project, format == OutputFormat::Json);
            }
            // The only connected command whose target is optional: with none it
            // surveys every configured environment, which is what makes it
            // worth running before a deployment.
            //
            // A resolution failure is *not* propagated here. An unset `url_env`
            // variable is the most common first-run problem there is, and
            // `doctor` has a diagnosis for it — `unconfigured`, with the remedy
            // — which the all-environments path already produced. Failing at
            // `?` instead made the single-environment path, the one a person
            // onboarding actually types, the one that answered worst.
            let one = match (&target.db, &target.env) {
                (None, None) => None,
                _ => Some(doctor::Requested {
                    name: target.env.clone(),
                    target: target.resolve(&project),
                }),
            };
            doctor::cmd_doctor(&project, one, format == OutputFormat::Json)
        }
        Command::Validate { format, since } => cmd_validate(&project, format, since.as_deref()),
        Command::Fmt {
            paths,
            check,
            format,
        } => cmd_fmt(&project, &paths, check, format),
        Command::Ids { command } => ids_cmd::run(&project, command),
        Command::Intent(_) => cmd_intent(&project, batch.expect("validated before discovery")),
        Command::Rename { from, to } => {
            let col: ColumnRef = from.parse()?;
            cmd_intent(
                &project,
                Intent::RenameColumn {
                    table: col.table.clone(),
                    from: col.name,
                    to: to.into(),
                }
                .into(),
            )
        }
        Command::RenameTable { from, to } => cmd_intent(
            &project,
            Intent::RenameTable {
                from: from.parse()?,
                to: to.parse()?,
            }
            .into(),
        ),
        Command::Drop {
            column,
            reason,
            requirement,
        } => drop_requirement::record(
            &project,
            Intent::DropColumn {
                column: column.parse()?,
                reason,
            },
            &requirement.target,
            requirement.require.as_deref(),
            requirement.clear_require,
        ),
        Command::DropTable {
            table,
            reason,
            requirement,
        } => drop_requirement::record(
            &project,
            Intent::DropTable {
                table: table.parse::<TableName>()?,
                reason,
            },
            &requirement.target,
            requirement.require.as_deref(),
            requirement.clear_require,
        ),
        Command::RenameRole { from, to } => cmd_intent(
            &project,
            Intent::RenameRole {
                from: from.into(),
                to: to.into(),
            }
            .into(),
        ),
        Command::DropRole { role, reason } => cmd_intent(
            &project,
            Intent::DropRole {
                role: role.into(),
                reason,
            }
            .into(),
        ),
        Command::DropExtension { extension, reason } => cmd_intent(
            &project,
            Intent::DropExtension {
                name: extension.into(),
                reason,
            }
            .into(),
        ),
        Command::DropSearch { search, reason } => cmd_intent(
            &project,
            Intent::DropSearch {
                name: search.parse().map_err(anyhow::Error::msg)?,
                reason,
            }
            .into(),
        ),
        Command::DropExclusion {
            table,
            name,
            reason,
            since,
        } => cmd_drop_exclusion(
            &project,
            Intent::DropExclusion {
                table: table.parse::<TableName>()?,
                name: name.into(),
                reason,
            },
            since,
        ),
        Command::MoveRows {
            table,
            max_rows,
            reason,
        } => cmd_intent(
            &project,
            Intent::MoveRows {
                table: table.parse::<TableName>()?,
                max_rows,
                reason,
            }
            .into(),
        ),
        Command::Convert { column, from, .. } => cmd_convert(
            &project,
            &column.parse()?,
            conversion
                .as_deref()
                .context("the conversion expression was not read")?,
            from.as_deref(),
        ),
        Command::RebuildTable {
            table,
            max_rows,
            reason,
            withdraw,
        } => match (max_rows, reason) {
            (Some(max_rows), Some(reason)) => {
                cmd_rebuild_table(&project, &table.parse()?, max_rows, &reason)
            }
            _ if withdraw => cmd_withdraw_rebuild(&project, &table.parse()?),
            _ => unreachable!("clap requires the cap and the reason unless withdrawing"),
        },
        Command::Partitions {
            command:
                PartitionsCommand::Extend {
                    table,
                    every,
                    until,
                    from,
                },
        } => partitions::cmd_extend(&project, &table, &every, &until, from.as_deref()),
        Command::Resolver {
            command:
                ResolverCommand::Externals {
                    target,
                    schemas,
                    out,
                    force,
                },
        } => {
            let driver = db::driver_for(project.config.dialect);
            if !engine::has_resolver(driver) {
                engine::refuse_externals_draft_unsupported(driver)?;
            }
            let target = target.resolve(&project)?;
            externals_draft::cmd_externals(&project, &target, &schemas, out.as_deref(), force)
        }
        Command::Pull {
            target,
            force,
            data,
            partitions_external,
            extensions,
        } => cmd_pull(
            &project,
            &target,
            force,
            &data,
            &partitions_external,
            &extensions,
        ),
        Command::Docs { format, out, title } => cmd_docs(&project, format, out.as_deref(), &title),
        Command::Verify { target, format } => {
            let json = format == OutputFormat::Json;
            // Resolving the target reads `url_env`, and an unset variable is the
            // commonest first-run failure. It happens before the command body,
            // so without this it would escape the envelope the command promises.
            let target = output::or_unanswerable(
                "verify",
                json,
                "environment.unconfigured",
                target.resolve(&project),
            )?;
            deploy::cmd_verify(&project, &target, json)
        }
        Command::Diff { target, format } => {
            let json = format == OutputFormat::Json;
            // As for `verify`: an unset `url_env` is answered in the envelope.
            let target = output::or_unanswerable(
                "diff",
                json,
                "environment.unconfigured",
                target.resolve(&project),
            )?;
            deploy::cmd_live_diff(&project, &target, json)
        }
        Command::Snapshot { target, force } => {
            let target = target.resolve(&project)?;
            deploy::cmd_snapshot(&project, &target, force)
        }
        Command::Baseline { target, reason } => {
            let target = target.resolve(&project)?;
            deploy::cmd_baseline(&project, &target, &reason)
        }
        Command::Bootstrap {
            target,
            sql,
            create,
        } => {
            // The only command with an optional target: writing the script needs
            // no database, and on an air-gapped host there is not one to give.
            let target = match (&target.db, &target.env) {
                (None, None) => None,
                _ => Some(target.resolve(&project)?),
            };
            if let Some(path) = sql.as_deref() {
                ids_store::refuse_output_inside(&project, path)?;
            }
            deploy::cmd_bootstrap(&project, target.as_ref(), sql.as_deref(), create)
        }
        Command::State { command } => match command {
            StateCommand::RecordDataWork(args) => state_data_work::cmd_record(&project, *args),
            StateCommand::List {
                target,
                limit,
                format,
            } => {
                let json = format == OutputFormat::Json;
                // Through the envelope, like every other step that can fail
                // before the command has anything to report: an unset
                // `url_env` variable must not leave a JSON consumer with an
                // empty stdout (SPEC §9.8).
                let target = output::or_unanswerable(
                    "state list",
                    json,
                    "environment.unresolved",
                    target.resolve(&project),
                )?;
                state_list::cmd_state_list(&target, limit, json)
            }
            StateCommand::Show { id, target, format } => {
                let json = format == OutputFormat::Json;
                let target = output::or_unanswerable(
                    "state show",
                    json,
                    "environment.unresolved",
                    target.resolve(&project),
                )?;
                state_history::cmd_show(&target, id, json)
            }
            StateCommand::Diff {
                from,
                to,
                target,
                format,
            } => {
                let json = format == OutputFormat::Json;
                let target = output::or_unanswerable(
                    "state diff",
                    json,
                    "environment.unresolved",
                    target.resolve(&project),
                )?;
                state_history::cmd_diff(&project, &target, from, to, json)
            }
            StateCommand::Export {
                id,
                target,
                force,
                format,
            } => {
                let json = format == OutputFormat::Json;
                let target = output::or_unanswerable(
                    "state export",
                    json,
                    "environment.unresolved",
                    target.resolve(&project),
                )?;
                state_history::cmd_export(&project, &target, id, force, json)
            }
            StateCommand::Prune { target, keep } => {
                let target = target.resolve(&project)?;
                deploy::cmd_prune(&target, keep)
            }
        },
        Command::Status { format } => status::cmd_status(&project, format == OutputFormat::Json),
        Command::Unlock { target } => {
            let target = target.resolve(&project)?;
            deploy::cmd_unlock(&target)
        }
    }
}

/// Renders documentation from the declarations, offline (SPEC §9.4).
///
/// The identities are read but not required: without them there is simply no
/// graveyard section. Documentation must not become the one command that fails
/// on a project that has never run `plan`.
fn cmd_docs(
    project: &Project,
    format: pbps_docs::Format,
    out: Option<&std::path::Path>,
    title: &str,
) -> anyhow::Result<()> {
    let loaded = load(project, dialect(project)?.as_ref())?;
    let ids = read_ids_opt(project)?.unwrap_or_default();
    let rendered = pbps_docs::render(&loaded.schema, &ids, format, title);

    match out {
        Some(path) => {
            ids_store::refuse_output_inside(project, path)?;
            std::fs::write(path, &rendered)
                .with_context(|| format!("cannot write `{}`", path.display()))?;
            // To stderr: stdout may be the document itself when --out is absent,
            // and a progress line in a piped file would corrupt it.
            eprintln!("wrote {} ({})", path.display(), format.as_str());
        }
        None => print!("{rendered}"),
    }
    Ok(())
}

/// Reverse-generates declarations from a live database — the adoption path.
///
/// `pull` designates one source-of-truth environment (SPEC §9.2): everything the
/// database has and the model can express becomes YAML, everything it cannot
/// express is printed as a warning. Existing identities survive exact-name
/// matches; a disappearance still needs the user's recorded intent.
///
/// Every refusal `pull` makes before it writes is made in one order, here, so
/// that two independent errors are always said in the same order and a new
/// refusal has one place to go (DEC-2042.1; DEC-1983.1, #2027):
///
/// 1. the command line: the table names of `--data` and `--partitions-external`;
/// 2. the project: the `policies:` block, the identity file, the overwrite guard;
/// 3. the target: `--db` with `--env`, no target, an unknown environment, an
///    unset `url_env` variable, which are facts about this machine;
/// 4. the database, last: the connection and everything read from it.
///
/// The order runs from what a user can see in their own command and files to
/// what only the machine or a round trip can tell. Discovering the project
/// precedes all of it, in `run`, as for every command.
fn cmd_pull(
    project: &Project,
    target: &TargetArgs,
    force: bool,
    data: &[String],
    partitions_external: &[String],
    extensions: &[String],
) -> anyhow::Result<()> {
    refuse_pull_flags(
        db::driver_for(project.config.dialect),
        data,
        partitions_external,
        extensions,
    )?;
    // 1. Parsed before anything else: a misspelt table name is a fact about
    // the command line alone, and it should cost neither a look at the
    // project's rules and files nor a round trip to find out.
    let data: Vec<TableName> = data
        .iter()
        .map(|raw| {
            raw.parse::<TableName>()
                .map_err(|e| anyhow::anyhow!("--data {raw}: {e}"))
        })
        .collect::<anyhow::Result<_>>()?;
    let partitions_external: Vec<TableName> = partitions_external
        .iter()
        .map(|raw| {
            raw.parse::<TableName>()
                .map_err(|e| anyhow::anyhow!("--partitions-external {raw}: {e}"))
        })
        .collect::<anyhow::Result<_>>()?;

    // 2. The project's rules must be runnable before they can be asked about
    // what is pulled, and an invalid `policies:` block (`validate` reports it
    // as `policy.invalid`) is refused first among the project's own facts: a
    // `--force` pull is refused for it just the same, so the overwrite guard's
    // advice to re-run with `--force` would only lead to a second refusal.
    // Before the target, which is a fact about this machine and not the project
    // (#2027).
    refuse_invalid_policies(project, "the declarations a pull would write")?;

    let dir = project.schema_dir();
    // Force authorizes replacing declarations, not forgetting identity. Read
    // before connecting so damaged history cannot become a fresh adoption
    // (DEC-1790.1).
    let existing_ids = read_ids_opt(project).context(
        "pull cannot preserve identities; restore the identity files from git, or deliberately \
         remove it only when starting a new adoption",
    )?;
    let mut would_overwrite = false;
    let overwrite_message = "this project already has declarations; pull would overwrite them.\n\
         Re-run with --force if that is what you want, or pull into a fresh project and merge.";
    if !force {
        // A listing that *failed* is not an empty directory. This guard is the
        // only thing standing between an unforced `pull` and the user's
        // declarations, so reading "I could not look" as "there is nothing
        // there" is the one mistake it must not make — the consequence is
        // overwriting files nobody ever saw.
        let existing = if dir.is_dir() {
            pbps_load::schema_files(&dir)
                .with_context(|| format!("cannot list `{}`", dir.display()))?
        } else if dir.exists() {
            // Present and not a directory: the project is misconfigured, and
            // "there are no declarations here" is not the right reading of it.
            // Taken as one, an unforced pull would go on to create the
            // directory beside it or fail halfway through writing.
            bail!(
                "`{}` exists and is not a directory; pbps cannot tell what declarations this \
                 project has",
                dir.display()
            );
        } else {
            // Genuinely absent, which is the ordinary adoption case: a project
            // that has never had declarations is exactly what `pull` is for.
            Vec::new()
        };
        // `init` deliberately creates a versioned empty identity file. That is
        // still a pristine project, not user data for pull to overwrite. A
        // non-empty or malformed file remains a hard stop before connecting.
        let identities_exist = existing_ids.as_ref().is_some_and(|ids| {
            !ids.tables.is_empty()
                || !ids.columns.is_empty()
                || !ids.roles.is_empty()
                || !ids.types.is_empty()
                || !ids.search.is_empty()
                || !ids.extensions.is_empty()
                || !ids.tombstones.is_empty()
        });
        if !existing.is_empty() || identities_exist {
            // Recorded types need the catalog's named absence/omission refusal
            // even on an unforced pull, before the generic overwrite advice.
            if existing_ids.as_ref().is_none_or(|ids| ids.types.is_empty()) {
                bail!("{overwrite_message}");
            }
            would_overwrite = true;
        }
    }

    let protected_inputs = ids_store::protected(project)?;
    let extension_scope =
        adopt::extension_scope(&dir, existing_ids.as_ref(), extensions, &protected_inputs)?;

    // Annotated because `db::connect` widens the block's error to `anyhow`:
    // it carries the "cannot connect to the database" context every other
    // plain-propagating command gets, and `introspect`'s own `DbError` cannot
    // hold that.
    let dialect = dialect(project)?;
    // 3. Resolved only now, with every fact of the command line and the
    // project already said: it reads the environment's `url_env` variable,
    // which is the one thing here that depends on the machine.
    let target = target.resolve(project)?;
    // Every table a leave-out pass takes out, with its reason (DEC-3498.2).
    let mut taken_out = adopt::TakenOut::default();
    let mut pulled = db::runtime()?.block_on(async {
        let mut conn = db::connect(&target).await?;
        let mut pulled =
            crate::engine::introspect(&mut conn, crate::engine::Read::Snapshot).await?;
        // Before the rows are read: a table `validate` would refuse is left
        // out and named like any other object (DEC-902.1), whether or not
        // `--data` asked for its rows — so the rows of a table that will not
        // be declared are neither read nor able to stop the pull (DEC-921.1).
        // First: what is written of a parent whose partitions another tool
        // makes is the parent alone, and the leave-outs below then judge what
        // is written (#1533).
        adopt::hand_over_external_partitions(
            &mut conn,
            &mut pulled,
            &partitions_external,
            &mut taken_out,
        )
        .await?;
        let read_before: std::collections::BTreeSet<TableName> =
            pulled.schema.tables.keys().cloned().collect();
        // Before the validate leave-out, so what hangs off such a table (its
        // triggers, a role's grants) goes through that one cleanup.
        adopt::leave_out_unmanaged_providers(&mut pulled, &extension_scope, &mut taken_out);
        adopt::leave_out_what_validate_refuses(&mut pulled, dialect.as_ref(), &mut taken_out);
        adopt::leave_out_cluster_roles_without_grants(&mut pulled, dialect.as_ref());
        // `--data`: the table's rows become a `data: exact` block (ADR-0004),
        // in the engine's own spelling — which is the spelling a declaration
        // has to use to compare equal against this database from now on.
        let mut data = data;
        data.retain(|name| {
            let left_out = read_before.contains(name) && !pulled.schema.tables.contains_key(name);
            if left_out {
                pulled.warnings.push(format!(
                    "--data {name}: its rows were not read, because the table itself was left \
                     out above",
                    name = name.shown()
                ));
            }
            !left_out
        });
        for name in &data {
            if !pulled.schema.tables.contains_key(name) {
                anyhow::bail!(
                    "--data {name}: this database has no such table",
                    name = name.shown()
                );
            }
        }
        let read: std::collections::BTreeMap<TableName, pbps_model::RowScope> = data
            .iter()
            .map(|t| {
                (
                    t.clone(),
                    pbps_model::RowScope::Every {
                        known: Default::default(),
                    },
                )
            })
            .collect();
        let rows = crate::engine::read_rows(
            &mut conn,
            &pulled.schema,
            &read,
            crate::engine::Read::Snapshot,
        )
        .await?;
        // The declared types a row's enum cell is judged against (DEC-2346.2).
        let declared = pulled.schema.clone();
        for (name, rows) in rows {
            if let Some(table) = pulled.schema.tables.get_mut(&name) {
                table.data = Some(pbps_model::TableData {
                    mode: pbps_model::DataMode::Exact,
                    // No declaration to spell the cells: one at its default
                    // is written omitted, which is the shortest true block.
                    rows: rows
                        .rows
                        .into_iter()
                        .map(|(k, r)| (k, r.as_seen_by(None)))
                        .collect(),
                });
                // What was just built has to pass `validate`, or `pull` would
                // report success about files the next command refuses — a
                // binary cell, say (DECISIONS 70). Refused here, before any
                // declaration is written.
                // Both halves of `validate`: the model's rules for a block
                // (a non-key IDENTITY column the rows must not set, say)
                // and the dialect's.
                let mut problems: Vec<String> = pbps_model::data::check(&name, table);
                problems.extend(
                    dialect
                        .validate_table_in_schema(&name, table, Default::default(), &declared)
                        .iter()
                        .map(ToString::to_string),
                );
                if !problems.is_empty() {
                    anyhow::bail!(
                        "--data {name}: this table's rows cannot be declared as a `data:` \
                         block:\n{}",
                        problems
                            .iter()
                            .map(|e| format!("  - {e}"))
                            .collect::<Vec<_>>()
                            .join("\n"),
                        name = name.shown()
                    );
                }
            }
        }
        Ok::<_, anyhow::Error>(pulled)
    })?;

    let extension_notices = adopt::select_extensions(&mut pulled.schema, &extension_scope)?;
    for notice in &pulled.onboarding_notices {
        eprintln!("warning: {}", notice);
    }
    for warning in pulled.warnings.iter().chain(&pulled.catalog_notices) {
        eprintln!("warning: {warning}");
    }
    // A role's permission the model cannot hold: for `pull` a warning like
    // the others, since nothing is being compared yet; for `verify` the same
    // fact is drift (DECISIONS 97).
    // Every one of them, unfiltered: `pull` is writing the declarations, not
    // comparing them, so there is no managed set yet to be somebody else's
    // business (DECISIONS 176 filters where there is one).
    for u in &pulled.unexpressible {
        eprintln!("warning: {}", u.what);
    }
    // What pbps cannot manage it still names (ADR-0002): an encrypted module or
    // one whose shape the emitter cannot reproduce is left alone, and a pull
    // that stayed quiet about it would tell the user the database is fully
    // covered when it is not.
    if !pulled.unmanaged_modules.is_empty() {
        eprintln!(
            "note: {} object(s) in this database cannot be managed:",
            pulled.unmanaged_modules.len()
        );
        for m in &pulled.unmanaged_modules {
            eprintln!(
                "  {} {} — {}",
                m.kind,
                pbps_model::escape::Escaped(&m.target.to_string()),
                m.why
            );
        }
        eprintln!(
            "  They are left untouched: pbps will neither change nor drop them, and they do not appear in any plan."
        );
    }

    let ids = existing_ids.clone().unwrap_or_default();
    // What the pull left out of a recorded name, with its reason: hidden, not absent.
    let left_out = adopt::left_out_of_recorded(&pulled, &ids, &taken_out);
    let resolution =
        pbps_diff::resolve_pulled(&pulled.schema, &ids, &left_out, &context(project.root())?);
    if let Err(blockers) = &resolution {
        // Only missing human intent permits publishing declarations. An
        // unrepresentable name must still fail before writing anything (#108).
        if !blockers.iter().all(|b| {
            matches!(
                b,
                pbps_diff::Blocker::AmbiguousTables { .. }
                    | pbps_diff::Blocker::AmbiguousColumns { .. }
                    | pbps_diff::Blocker::AmbiguousRoles { .. }
                    | pbps_diff::Blocker::DropTableNeedsReason { .. }
                    | pbps_diff::Blocker::DropColumnNeedsReason { .. }
                    | pbps_diff::Blocker::DropRoleNeedsReason { .. }
            )
        }) {
            bail!(
                "pull could not mint identities:\n{}",
                report::blockers(blockers)
            );
        }
    }

    if would_overwrite {
        bail!("{overwrite_message}");
    }

    // Staged first, outside the project, and loaded back through the checks
    // `validate` runs: an unforced pull into a fresh project and a forced one
    // over an old one both have to end with files the next command accepts,
    // and the only way to know that before touching the project is to have
    // asked about the files themselves (#902).
    let stage = adopt::Stage::new("pull")?;
    let staged = adopt::write_declarations(stage.path(), &pulled.schema, &pulled.public_execute)?;
    let loaded =
        adopt::check_staged(stage.path(), dialect.as_ref()).context("pull wrote nothing")?;
    // And the project's own rules, as `validate` evaluates them: a pull into a
    // project whose `pbps.yml` sets a rule to `error` must not leave behind
    // files that rule refuses (DECISIONS 114, DEC-919.1).
    for f in adopt::refuse_policy_errors(project, &loaded, dialect.as_ref())? {
        eprintln!("{}: {}", f.severity_word(), f.message);
    }
    let copies: Vec<_> = staged
        .iter()
        .map(|source| {
            source
                .strip_prefix(stage.path())
                .map(|relative| (source.clone(), dir.join(relative)))
        })
        .collect::<Result<_, _>>()?;
    let written: std::collections::BTreeSet<_> =
        copies.iter().map(|(_, path)| path.clone()).collect();
    // Same reading as the guard above, for the same reason in the other
    // direction: a failed listing that came back empty would silently skip the
    // cleanup and leave two files declaring one name. List before publishing
    // so a read failure also leaves the project untouched.
    let present = match std::fs::metadata(&dir) {
        Ok(_) => pbps_load::schema_files(&dir),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            // A dangling directory link is present, not an empty destination.
            match std::fs::symlink_metadata(&dir) {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
                Ok(_) => bail!(
                    "`{}` is a dangling link",
                    pbps_model::Text::new(dir.display().to_string()).shown()
                ),
                Err(error) => Err(error),
            }
        }
        Err(error) => Err(error),
    }
    .with_context(|| {
        format!(
            "cannot list `{}`",
            pbps_model::Text::new(dir.display().to_string()).shown()
        )
    })?;
    let removed: Vec<_> = present
        .iter()
        .filter(|path| !written.contains(*path))
        .cloned()
        .collect();
    let root = paths::absolute(&dir)?;
    // Force replaces declarations, never config or identity inputs reached
    // through an output name or one of the entries about to be removed.
    for path in written.iter().chain(&present) {
        paths::refuse_declaration_path(path, &root, &protected_inputs)?;
        ids_store::refuse_output_inside(project, path)?;
    }
    // The identity tree is decided, and every refusal of it made, before any
    // declaration is published: a pull that cannot record its identities must
    // not leave declarations for them behind. Keep unchanged files byte-exact.
    //
    // Planned whether or not the mapping changed: `--force` can publish a
    // declaration at another path than the one the project kept it at (a
    // renamed file, a differently cased alias), and its identity file then has
    // to move with it. A plan with nothing to do is empty and writes nothing.
    let tree_write = match &resolution {
        Ok(res) => Some(ids_store::plan(
            project,
            &res.ids,
            &loaded.declared_paths(stage.path())?,
        )?),
        Err(_) => None,
    };
    // What a forced pull did not write, it removes. Leaving it would be worse
    // than deleting it: a declaration for an object that is gone plans its
    // recreation, and a view that became a procedure would leave
    // `dbo.x.view.yml` beside `dbo.x.procedure.yml` — two files declaring one
    // name, which `validate` refuses and every later load fails on. `--force`
    // already means "replace my declarations with this database"; this is the
    // rest of that sentence.
    //
    // Rename old entries aside before copying: aliases must not survive cleanup,
    // and a failed copy must leave the old declarations recoverable (DEC-2351.1).
    if let Some(note) = publication::publish(&dir, &present, &copies)? {
        eprintln!("warning: {note}");
    }
    if !removed.is_empty() {
        eprintln!(
            "removed {} declaration file(s) this pull did not write — the object is gone from this \
             database, or was left out above:",
            removed.len()
        );
        for p in &removed {
            eprintln!("  {}", p.display());
        }
    }

    println!("{}", adopt::pulled_line(&pulled.schema, &dir));
    for notice in extension_notices {
        println!("{notice}");
    }
    let left_out =
        pulled.warnings.len() + pulled.catalog_notices.len() + pulled.unexpressible.len();
    if left_out > 0 {
        println!(
            "{left_out} thing(s) could not be expressed and were left out; see the warnings above."
        );
    }
    let res = match resolution {
        Ok(res) => res,
        Err(blockers) => {
            eprintln!("{}", report::blockers(&blockers));
            return Err(Found::new(format!(
                "Declarations were updated, but `{}` is unchanged. Record explicit rename/drop \
                 intent, then review and commit the files. Pull does not update database history \
                 or accept drift.",
                project.ids_dir().display()
            ))
            .into());
        }
    };
    if let Some(write) = tree_write {
        write.apply()?;
    }
    let minted = res.created_tables.len()
        + res.added_columns.len()
        + res.created_roles.len()
        + res.ids.types.len().saturating_sub(ids.types.len())
        + res.ids.search.len().saturating_sub(ids.search.len())
        + res
            .ids
            .extensions
            .len()
            .saturating_sub(ids.extensions.len());
    let kept = ids.tables.len()
        + ids.columns.len()
        + ids.roles.len()
        + ids.types.len()
        + ids.search.len()
        + ids.extensions.len();
    println!("Preserved {kept} existing identities; minted {minted} new identities.");
    println!(
        "Next: review and commit these files. Pull does not update database history or accept \
         drift; use `pbps plan --db <connection>` to compare with the recorded state."
    );
    Ok(())
}

/// What the policy rules need besides the block (ADR-0008), including the
/// dialect's deprecated types, which the policy crate cannot know itself
/// (DEC-1869.1). The clock is read here, once, for a command that evaluates
/// the rules once; a command that compares two evaluations reads it itself and
/// calls [`policy_context_at`] (DEC-1943.1).
fn policy_context(
    project: &Project,
    dialect: &dyn Dialect,
    connected: bool,
) -> pbps_policy::Context {
    policy_context_at(project, dialect, connected, unix_seconds())
}

/// [`policy_context`] at an instant the caller chose.
///
/// A suppression's `until` is compared with today's date, so two evaluations
/// that each read the clock can straddle the instant one expires: a finding
/// suppressed in the first set is live in the second, and a command that
/// subtracts one set from the other counts it as new. Sharing the instant is
/// what makes two evaluations comparable (DEC-1943.1).
fn policy_context_at(
    project: &Project,
    dialect: &dyn Dialect,
    connected: bool,
    now: i64,
) -> pbps_policy::Context {
    pbps_policy::Context {
        now,
        max_rows: project
            .config
            .max_data_rows
            .unwrap_or(pbps_model::data::DEFAULT_MAX_ROWS),
        connected,
        only: None,
        deprecated_types: dialect.deprecated_types(),
    }
}

/// Runs the plan rules, attaches each finding to its change, and returns them
/// as envelope findings for the command's own report.
///
/// A block with problems contributes nothing here: `validate` reports the
/// problems, and evaluating half a block would report against rules the
/// project did not manage to configure.
pub fn attach_policy_findings<S: Clone>(
    cs: &mut PlanningPlan<S>,
    project: &Project,
    dialect: &dyn Dialect,
    connected: bool,
    before: Side<'_>,
    after: Side<'_>,
    baseline_revision: Option<&pbps_model::Text>,
) -> Vec<output::Finding> {
    let (out, steps) = policy_findings(
        cs,
        project,
        dialect,
        connected,
        before,
        after,
        baseline_revision,
    );
    if let Some(steps) = steps {
        pbps_diff::order::writebacks::findings(cs, &steps);
    }
    out
}

/// Evaluate the same rules before either route writes findings to its plan.
fn policy_findings(
    cs: &pbps_model::ChangeSet,
    project: &Project,
    dialect: &dyn Dialect,
    connected: bool,
    before: Side<'_>,
    after: Side<'_>,
    baseline_revision: Option<&pbps_model::Text>,
) -> (
    Vec<output::Finding>,
    Option<Vec<(usize, pbps_model::Finding)>>,
) {
    let policies = project.config.policies();
    if !policies.check().is_empty() {
        return (
            vec![
                output::Finding::error(
                    "policy.invalid",
                    "the `policies:` block in pbps.yml has problems; `pbps validate` lists them",
                )
                .at(project.config_file(), None),
            ],
            None,
        );
    }
    let ctx = policy_context(project, dialect, connected);
    let mut out = Vec::new();
    let sides = [
        pbps_policy::consumers::Side {
            schema: before.schema,
            ids: before.ids,
        },
        pbps_policy::consumers::Side {
            schema: after.schema,
            ids: after.ids,
        },
    ];
    let bound =
        match pbps_policy::consumers::Bindings::resolve(&project.config.consumers, &sides, &|id| {
            policy_module_id(id, dialect)
        }) {
            Ok(bound) => bound,
            Err(errors) => {
                return (
                    errors
                        .into_iter()
                        .map(|message| {
                            output::Finding::error("consumer.invalid", message)
                                .at(project.config_file(), None)
                        })
                        .collect(),
                    None,
                );
            }
        };
    let mut findings = pbps_policy::plan(cs, &policies, &ctx);
    findings.extend(pbps_policy::consumers::plan(
        cs,
        &bound,
        &sides,
        &policies,
        &ctx,
        &pbps_diff::schema_diff::restoration_comparison(before, after, dialect),
    ));
    findings.extend(retirements::findings(
        cs,
        project,
        dialect,
        &ctx,
        [before, after],
        baseline_revision,
    ));
    for (_, finding) in &findings {
        out.push(policy_finding(finding));
    }
    (out, Some(findings))
}

#[cfg(test)]
mod consumer_contract_tests {
    use super::*;
    use pbps_model::ColumnChange;
    use pbps_model::ConstraintChange;
    use pbps_model::IndexChange;
    use pbps_model::ModuleChange;
    use pbps_model::PartitionChange;
    use pbps_model::TypeValueChange;
    use pbps_model::{
        Change, ChangeSet, IdsFile, Module, ModuleKind, ModuleOptions, PlannedChange, Schema,
    };
    use pbps_policy::consumers::{Bindings, Consumer, Consumers, Side};

    #[test]
    fn rebuilt_domains_share_column_effects_through_derived_domains() {
        use pbps_model::{Column, ColumnType, ManagedType, Table, TableName, Uid};
        let domain = |base: &str,
                      not_null,
                      default: Option<&str>,
                      check: Option<&str>,
                      coll: Option<&str>| ManagedType::Domain {
            base: base.parse().unwrap(),
            not_null,
            default: default.map(str::to_owned),
            checks: check.into_iter().map(|s| ("ck".into(), s.into())).collect(),
            collation: coll.map(|s| s.parse().unwrap()),
        };
        let plain = |base| domain(base, false, None, None, None);
        let dialect = dialect_for(DialectName::Postgres);
        let table: TableName = "app.t".parse().unwrap();
        let t: Uid = "t_aaaaaa".parse().unwrap();
        let c: Uid = "c_aaaaaa".parse().unwrap();
        let ctx = pbps_policy::Context {
            now: 0,
            max_rows: 1000,
            connected: false,
            only: None,
            deprecated_types: &[],
        };
        // Literal cells are reader/writer findings. Every domain row forces
        // a rebuild; the safe widening isolates the accompanying attributes.
        for (label, from, to, expected) in [
            (
                "narrowing",
                plain("varchar(80)"),
                plain("varchar(20)"),
                [true, true],
            ),
            (
                "widening",
                plain("varchar(20)"),
                plain("varchar(80)"),
                [false, false],
            ),
            (
                "collation",
                plain("text"),
                domain("text", false, None, None, Some("pg_catalog.\"C\"")),
                [true, true],
            ),
            (
                "CHECK added",
                plain("varchar(20)"),
                domain("varchar(80)", false, None, Some("length(VALUE) > 0"), None),
                [false, true],
            ),
            (
                "CHECK replaced",
                domain("varchar(20)", false, None, Some("length(VALUE) > 0"), None),
                domain("varchar(80)", false, None, Some("length(VALUE) > 1"), None),
                [false, true],
            ),
            (
                "CHECK removed",
                domain("varchar(20)", false, None, Some("length(VALUE) > 0"), None),
                plain("varchar(80)"),
                [false, false],
            ),
            (
                "NOT NULL tightened",
                plain("varchar(20)"),
                domain("varchar(80)", true, None, None, None),
                [false, true],
            ),
            (
                "nullability loosened",
                domain("varchar(20)", true, None, None, None),
                plain("varchar(80)"),
                [true, false],
            ),
            (
                "DEFAULT replaced",
                domain("varchar(20)", false, Some("'a'"), None, None),
                domain("varchar(80)", false, Some("'b'"), None, None),
                [false, true],
            ),
            (
                "DEFAULT removed",
                domain("varchar(20)", false, Some("'a'"), None, None),
                plain("varchar(80)"),
                [false, true],
            ),
            (
                "enum removed",
                ManagedType::Enum {
                    values: vec!["a".into(), "b".into()],
                },
                ManagedType::Enum {
                    values: vec!["b".into()],
                },
                [true, true],
            ),
            (
                "enum reordered",
                ManagedType::Enum {
                    values: vec!["a".into(), "b".into()],
                },
                ManagedType::Enum {
                    values: vec!["b".into(), "a".into()],
                },
                [false, false],
            ),
        ] {
            for ty in [
                "app.root",
                "app.derived",
                "app.nested",
                "app.other",
                "integer",
            ] {
                let mut shape = Table::default();
                shape
                    .columns
                    .insert("v".into(), Column::new(ty.parse::<ColumnType>().unwrap()));
                let before = Schema {
                    tables: [(table.clone(), shape)].into(),
                    types: [
                        ("app.root".parse().unwrap(), from.clone()),
                        ("app.derived".parse().unwrap(), plain("app.root")),
                        ("app.nested".parse().unwrap(), plain("app.derived")),
                        ("app.other".parse().unwrap(), plain("integer")),
                    ]
                    .into(),
                    ..Default::default()
                };
                let mut after = before.clone();
                after.types.insert("app.root".parse().unwrap(), to.clone());
                let ids = IdsFile {
                    tables: [(t.clone(), table.clone())].into(),
                    columns: [(c.clone(), table.column("v"))].into(),
                    types: ["root", "derived", "nested", "other"]
                        .into_iter()
                        .enumerate()
                        .map(|(i, n)| {
                            (
                                format!("y_{i:06}").parse().unwrap(),
                                format!("app.{n}").parse().unwrap(),
                            )
                        })
                        .collect(),
                    ..Default::default()
                };
                let base = pbps_diff::Side {
                    schema: &before,
                    ids: &ids,
                };
                let desired = pbps_diff::Side {
                    schema: &after,
                    ids: &ids,
                };
                let diff = pbps_diff::schema_diff::diff(
                    base,
                    desired,
                    dialect.as_ref(),
                    &Default::default(),
                )
                .unwrap_or_else(|e| panic!("{label}/{ty}: {e:?}"));
                let cs = ChangeSet {
                    changes: diff
                        .changes()
                        .changes
                        .iter()
                        .map(|p| {
                            let mut p = p.clone();
                            p.risks = dialect.change_risks(&p.change);
                            p
                        })
                        .collect(),
                };
                assert!(
                    cs.changes.iter().any(|p| matches!(
                        &p.change,
                        Change::TypeValue(TypeValueChange::EnumRebuild { .. })
                    )),
                    "{label}/{ty}: {cs:?}"
                );
                let sides = [
                    Side {
                        schema: &before,
                        ids: &ids,
                    },
                    Side {
                        schema: &after,
                        ids: &ids,
                    },
                ];
                for (writes, expect) in [false, true].into_iter().zip(expected) {
                    let consumers: Consumers = [(
                        "client".into(),
                        Consumer {
                            uses: if writes {
                                vec![]
                            } else {
                                vec!["app.t.v".into()]
                            },
                            writes: if writes {
                                vec!["app.t.v".into()]
                            } else {
                                vec![]
                            },
                            ..Default::default()
                        },
                    )]
                    .into();
                    let bound = Bindings::resolve(&consumers, &sides, &Clone::clone).unwrap();
                    let findings = pbps_policy::consumers::plan(
                        &cs,
                        &bound,
                        &sides,
                        &Default::default(),
                        &ctx,
                        &pbps_diff::schema_diff::restoration_comparison(
                            base,
                            desired,
                            dialect.as_ref(),
                        ),
                    );
                    let related = !["app.other", "integer"].contains(&ty);
                    assert_eq!(
                        !findings.is_empty(),
                        expect && related,
                        "{label}/{ty}, writes={writes}: {findings:?}"
                    );
                    assert!(findings.iter().all(|(_, f)| f.id == "consumer.unproven"));
                }
            }
        }
    }

    #[test]
    fn restored_parts_share_the_differs_decisions_for_each_dialect() {
        use pbps_model::{
            CheckConstraint, Column, ColumnType, ComputedColumn, ForeignKey, Index, IndexColumn,
            IndexKey, Part, PrimaryKey, ReferentialAction, Table, TableName, Uid, UniqueConstraint,
        };
        let table: TableName = "app.t".parse().unwrap();
        let parent: TableName = "app.parent".parse().unwrap();
        let renamed: TableName = "app.renamed".parse().unwrap();
        let owner: Uid = "t_aaaaaa".parse().unwrap();
        let reference: Uid = "t_bbbbbb".parse().unwrap();
        let key = || IndexColumn {
            key: IndexKey::Column("old".into()),
            descending: false,
            opclass: None,
            collation: None,
            opclass_parameters: Default::default(),
        };
        let ctx = pbps_policy::Context {
            now: 0,
            max_rows: 1000,
            connected: false,
            only: None,
            deprecated_types: &[],
        };
        for kind in [
            Part::Computed,
            Part::PrimaryKey,
            Part::Unique,
            Part::Check,
            Part::ForeignKey,
            Part::Index,
        ] {
            let mut shape = Table::default();
            for column in ["old", "other"] {
                let mut spec = Column::new(ColumnType::simple("integer"));
                spec.nullable = false;
                shape.columns.insert(column.into(), spec);
            }
            match kind {
                Part::Computed => {
                    shape.computed.insert(
                        "derived".into(),
                        ComputedColumn {
                            expression: "old + 1".into(),
                            persisted: true,
                            not_null: true,
                        },
                    );
                }
                Part::PrimaryKey => {
                    shape.primary_key = Some(PrimaryKey {
                        name: Some("PK__generated".into()),
                        columns: vec!["old".into()],
                        storage_parameters: Default::default(),
                        filegroup: None,
                    })
                }
                Part::Unique => {
                    shape.unique.insert(
                        "uq".into(),
                        UniqueConstraint {
                            columns: vec!["old".into()],
                            storage_parameters: Default::default(),
                            filegroup: None,
                        },
                    );
                }
                Part::Check => {
                    shape.checks.insert(
                        "ck".into(),
                        CheckConstraint {
                            expression: "old > 0".into(),
                        },
                    );
                }
                Part::ForeignKey => {
                    shape.foreign_keys.insert(
                        "fk".into(),
                        ForeignKey {
                            columns: vec!["old".into()],
                            references_table: parent.clone(),
                            references_columns: vec!["old".into()],
                            on_delete: Default::default(),
                            on_update: Default::default(),
                        },
                    );
                }
                Part::Index => {
                    shape.indexes.insert(
                        "ix".into(),
                        Index {
                            columns: vec![key()],
                            include: vec![],
                            unique: true,
                            filter: None,
                            method: Default::default(),
                            storage_parameters: Default::default(),
                            filegroup: None,
                        },
                    );
                }
                Part::Policy | Part::Exclusion => unreachable!(),
            }
            let mut referenced = Table {
                columns: shape.columns.clone(),
                ..Default::default()
            };
            referenced.primary_key = Some(PrimaryKey {
                name: None,
                columns: vec!["old".into()],
                storage_parameters: Default::default(),
                filegroup: None,
            });
            let before = Schema {
                tables: [(table.clone(), shape.clone()), (parent.clone(), referenced)].into(),
                ..Default::default()
            };
            let old = IdsFile {
                tables: [
                    (owner.clone(), table.clone()),
                    (reference.clone(), parent.clone()),
                ]
                .into(),
                columns: [
                    ("c_aaaaaa".parse().unwrap(), table.column("old")),
                    ("c_bbbbbb".parse().unwrap(), table.column("other")),
                ]
                .into(),
                ..Default::default()
            };
            let mut canonical = before.clone();
            let mut new = old.clone();
            let after = canonical.tables.get_mut(&table).unwrap();
            match kind {
                // The catalog infers NOT NULL; its absence in YAML is not a change.
                Part::Computed => after.computed.get_mut("derived").unwrap().not_null = false,
                // The declaration leaves a generated constraint name to the engine.
                Part::PrimaryKey => after.primary_key.as_mut().unwrap().name = None,
                // Parameter-only edits keep the same unique restriction.
                Part::Unique => {
                    after
                        .unique
                        .get_mut("uq")
                        .unwrap()
                        .storage_parameters
                        .insert("fillfactor".into(), "80".into());
                }
                Part::Index => {
                    after
                        .indexes
                        .get_mut("ix")
                        .unwrap()
                        .storage_parameters
                        .insert("fillfactor".into(), "80".into());
                }
                // Rename remapping belongs to the differ, including referenced UIDs.
                Part::ForeignKey => {
                    after.foreign_keys.get_mut("fk").unwrap().references_table = renamed.clone();
                    let shape = canonical.tables.remove(&parent).unwrap();
                    canonical.tables.insert(renamed.clone(), shape);
                    new.tables.insert(reference.clone(), renamed.clone());
                }
                Part::Check => {}
                Part::Policy | Part::Exclusion => unreachable!(),
            }
            for changed in [false, true] {
                let mut desired = canonical.clone();
                let after = desired.tables.get_mut(&table).unwrap();
                if changed {
                    match kind {
                        Part::Computed => {
                            after.computed.get_mut("derived").unwrap().expression =
                                "other + 1".into()
                        }
                        Part::PrimaryKey => {
                            after.primary_key.as_mut().unwrap().columns = vec!["other".into()]
                        }
                        Part::Unique => {
                            after.unique.get_mut("uq").unwrap().columns = vec!["other".into()]
                        }
                        Part::Check => {
                            after.checks.get_mut("ck").unwrap().expression = "old > 10".into()
                        }
                        Part::ForeignKey => {
                            after.foreign_keys.get_mut("fk").unwrap().on_delete =
                                ReferentialAction::Cascade
                        }
                        Part::Index => {
                            after.indexes.get_mut("ix").unwrap().columns[0].key =
                                IndexKey::Column("other".into())
                        }
                        Part::Policy | Part::Exclusion => unreachable!(),
                    }
                }
                let restoration = match kind {
                    Part::Computed => Change::Column(ColumnChange::DropComputedColumn {
                        table: table.clone(),
                        name: "derived".into(),
                        computed: shape.computed["derived"].clone(),
                    }),
                    Part::PrimaryKey => Change::Constraint(ConstraintChange::SetPrimaryKey {
                        table: table.clone(),
                        from: None,
                        to: after.primary_key.clone(),
                        nonclustered: !after.primary_key_is_clustered(),
                    }),
                    Part::Unique => Change::Constraint(ConstraintChange::AddUnique {
                        table: table.clone(),
                        name: "uq".into(),
                        constraint: after.unique["uq"].clone(),
                        clustered: after.unique_is_clustered("uq"),
                    }),
                    // The physical rebuild can carry the engine's expression spelling.
                    Part::Check => Change::Constraint(ConstraintChange::AddCheck {
                        table: table.clone(),
                        name: "ck".into(),
                        constraint: CheckConstraint {
                            expression: if changed { "old > 10" } else { "((old)>(0))" }.into(),
                        },
                    }),
                    Part::ForeignKey => Change::Constraint(ConstraintChange::AddForeignKey {
                        table: table.clone(),
                        name: "fk".into(),
                        constraint: Box::new(after.foreign_keys["fk"].clone()),
                    }),
                    Part::Index => Change::Index(IndexChange::AddIndex {
                        table: table.clone(),
                        name: "ix".into(),
                        index: Box::new(after.indexes["ix"].clone()),
                        clustered: after.index_is_clustered("ix"),
                        rehearsal: None,
                    }),
                    Part::Policy | Part::Exclusion => unreachable!(),
                };
                let mut changes = vec![PlannedChange::new(restoration)];
                if kind == Part::Computed {
                    changes.push(PlannedChange::new(Change::Column(
                        ColumnChange::AddComputedColumn {
                            table: table.clone(),
                            name: "derived".into(),
                            computed: after.computed["derived"].clone(),
                        },
                    )));
                }
                let cs = ChangeSet { changes };
                let consumers: Consumers = [(
                    "report".into(),
                    Consumer {
                        uses: if kind == Part::Computed {
                            vec!["app.t.derived".into()]
                        } else {
                            vec![]
                        },
                        writes: if kind != Part::Computed {
                            vec!["app.t".into()]
                        } else {
                            vec![]
                        },
                        ..Default::default()
                    },
                )]
                .into();
                let sides = [
                    Side {
                        schema: &before,
                        ids: &old,
                    },
                    Side {
                        schema: &desired,
                        ids: &new,
                    },
                ];
                let bound = Bindings::resolve(&consumers, &sides, &Clone::clone).unwrap();
                for &engine in DialectName::ALL {
                    let dialect = dialect_for(engine);
                    let compare = pbps_diff::schema_diff::restoration_comparison(
                        pbps_diff::Side {
                            schema: &before,
                            ids: &old,
                        },
                        pbps_diff::Side {
                            schema: &desired,
                            ids: &new,
                        },
                        dialect.as_ref(),
                    );
                    let findings = pbps_policy::consumers::plan(
                        &cs,
                        &bound,
                        &sides,
                        &pbps_policy::Policies::default(),
                        &ctx,
                        &compare,
                    );
                    assert_eq!(
                        findings.is_empty(),
                        !changed,
                        "{kind:?}, changed={changed}, {engine:?}: {findings:?}"
                    );
                    assert!(findings.iter().all(|(_, f)| f.id == "consumer.unproven"
                        && f.severity == pbps_model::Severity::Error));
                    assert!(
                        !compare(&cs.changes[0].change, None),
                        "a table part without its owner cannot be unchanged"
                    );
                }
            }
        }
    }

    #[test]
    fn ordinary_defaults_restored_around_a_routine_rebuild_keep_their_contract() {
        defaults_around_rebuild(false);
    }

    #[test]
    fn partition_defaults_restored_around_a_routine_rebuild_keep_their_contract() {
        defaults_around_rebuild(true);
    }

    fn defaults_around_rebuild(partition: bool) {
        use pbps_model::{
            Column, ColumnType, PartitionBound, PartitionColumn, PartitionOf, Table, TableName,
            Uid, ValueSource,
        };
        let parent: TableName = "app.parent".parse().unwrap();
        let table: TableName = "app.t".parse().unwrap();
        let owner: Uid = "t_aaaaaa".parse().unwrap();
        let column: Uid = "c_aaaaaa".parse().unwrap();
        let mut shape = Table::default();
        let mut spec = Column::new(ColumnType::simple("integer"));
        spec.value_source = ValueSource::Default("app.f()".into());
        shape.columns.insert("old".into(), spec);
        let mut before = Schema::default();
        if partition {
            before.tables.insert(parent.clone(), shape);
            shape = Table {
                partition_of: Some(PartitionOf {
                    parent: parent.clone(),
                    bound: PartitionBound::Default,
                    columns: [(
                        "old".into(),
                        PartitionColumn {
                            default: Some("app.f()".into()),
                            not_null: false,
                        },
                    )]
                    .into(),
                }),
                ..Default::default()
            };
        }
        before.tables.insert(table.clone(), shape);
        let mut ids = IdsFile {
            tables: [(owner.clone(), table.clone())].into(),
            columns: [(
                column.clone(),
                if partition {
                    parent.column("old")
                } else {
                    table.column("old")
                },
            )]
            .into(),
            ..Default::default()
        };
        if partition {
            ids.tables
                .insert("t_bbbbbb".parse().unwrap(), parent.clone());
        }
        let consumers: Consumers = [(
            "writer".into(),
            Consumer {
                writes: vec!["app.t.old".into()],
                ..Default::default()
            },
        )]
        .into();
        let ctx = pbps_policy::Context {
            now: 0,
            max_rows: 1000,
            connected: false,
            only: None,
            deprecated_types: &[],
        };
        for changed in [false, true] {
            let mut after = before.clone();
            let desired = if changed { "app.f() + 1" } else { "app.f()" };
            let shape = after.tables.get_mut(&table).unwrap();
            if partition {
                shape
                    .partition_of
                    .as_mut()
                    .unwrap()
                    .columns
                    .get_mut("old")
                    .unwrap()
                    .default = Some(desired.into());
            } else {
                shape.columns.get_mut("old").unwrap().value_source =
                    ValueSource::Default(desired.into());
            }
            let id: pbps_model::ModuleId = "app.f".parse().unwrap();
            let default_change = |from, to| {
                if partition {
                    Change::Partition(PartitionChange::SetPartitionDefault {
                        uid: owner.clone(),
                        table: table.clone(),
                        parent: parent.clone(),
                        column: "old".into(),
                        from,
                        to,
                        fallback: Some("app.f()".into()),
                    })
                } else {
                    Change::Column(ColumnChange::AlterColumnDefault {
                        uid: column.clone(),
                        column: table.column("old"),
                        from,
                        to,
                    })
                }
            };
            let cs = ChangeSet {
                changes: vec![
                    PlannedChange::new(default_change(Some("app.f()".into()), None)),
                    PlannedChange::new(Change::Module(ModuleChange::DropModule {
                        id: id.clone(),
                        kind: ModuleKind::Function,
                    })),
                    PlannedChange::new(Change::Module(ModuleChange::CreateModule {
                        id,
                        module: Box::new(Module {
                            kind: ModuleKind::Function,
                            definition: "new body".into(),
                            description: None,
                            options: ModuleOptions::default(),
                        }),
                    })),
                    PlannedChange::new(default_change(None, Some(desired.into()))),
                ],
            };
            let sides = [
                Side {
                    schema: &before,
                    ids: &ids,
                },
                Side {
                    schema: &after,
                    ids: &ids,
                },
            ];
            let bound = Bindings::resolve(&consumers, &sides, &Clone::clone).unwrap();
            for &engine in DialectName::ALL {
                let dialect = dialect_for(engine);
                let compare = pbps_diff::schema_diff::restoration_comparison(
                    pbps_diff::Side {
                        schema: &before,
                        ids: &ids,
                    },
                    pbps_diff::Side {
                        schema: &after,
                        ids: &ids,
                    },
                    dialect.as_ref(),
                );
                let findings = pbps_policy::consumers::plan(
                    &cs,
                    &bound,
                    &sides,
                    &pbps_policy::Policies::default(),
                    &ctx,
                    &compare,
                );
                assert_eq!(
                    findings.is_empty(),
                    !changed,
                    "partition={partition}, changed={changed}, {engine:?}: {findings:?}"
                );
                assert!(findings.iter().all(|(_, f)| f.id == "consumer.unproven"));
                // Missing owners and columns are not a successful comparison.
                let absent = IdsFile::default();
                let unavailable = pbps_diff::schema_diff::restoration_comparison(
                    pbps_diff::Side {
                        schema: &before,
                        ids: &absent,
                    },
                    pbps_diff::Side {
                        schema: &after,
                        ids: &ids,
                    },
                    dialect.as_ref(),
                );
                assert!(!unavailable(&cs.changes[0].change, Some(&owner)));
            }
        }
    }

    #[test]
    fn restored_modules_use_the_differs_equivalence_for_each_dialect() {
        let id: pbps_model::ModuleId = "app.restored".parse().unwrap();
        let module = Module {
            kind: ModuleKind::View,
            definition: "SELECT old, other FROM app.t".into(),
            description: None,
            options: ModuleOptions::default(),
        };
        let before = Schema {
            modules: [(id.clone(), module.clone())].into(),
            ..Default::default()
        };
        let consumers: Consumers = [(
            "report".into(),
            Consumer {
                uses: vec!["app.restored".into()],
                ..Default::default()
            },
        )]
        .into();
        let ids = IdsFile::default();
        let ctx = pbps_policy::Context {
            now: 0,
            max_rows: 1000,
            connected: false,
            only: None,
            deprecated_types: &[],
        };
        for &engine in DialectName::ALL {
            let dialect = dialect_for(engine);
            for (case, restored, compatible) in [
                (
                    "description",
                    Module {
                        description: Some("report".into()),
                        ..module.clone()
                    },
                    true,
                ),
                (
                    "formatting",
                    Module {
                        definition: "SELECT old,\n    other\nFROM app.t".into(),
                        ..module.clone()
                    },
                    true,
                ),
                (
                    "body",
                    Module {
                        definition: "SELECT old FROM app.t".into(),
                        ..module.clone()
                    },
                    false,
                ),
            ] {
                let after = Schema {
                    modules: [(id.clone(), restored.clone())].into(),
                    ..Default::default()
                };
                let sides = [
                    Side {
                        schema: &before,
                        ids: &ids,
                    },
                    Side {
                        schema: &after,
                        ids: &ids,
                    },
                ];
                let bound = Bindings::resolve(&consumers, &sides, &Clone::clone).unwrap();
                let cs = ChangeSet {
                    changes: vec![
                        PlannedChange::new(Change::Module(ModuleChange::DropModule {
                            id: id.clone(),
                            kind: module.kind,
                        })),
                        PlannedChange::new(Change::Module(ModuleChange::CreateModule {
                            id: id.clone(),
                            module: Box::new(restored),
                        })),
                    ],
                };
                let findings = pbps_policy::consumers::plan(
                    &cs,
                    &bound,
                    &sides,
                    &pbps_policy::Policies::default(),
                    &ctx,
                    &pbps_diff::schema_diff::restoration_comparison(
                        pbps_diff::Side {
                            schema: &before,
                            ids: &ids,
                        },
                        pbps_diff::Side {
                            schema: &after,
                            ids: &ids,
                        },
                        dialect.as_ref(),
                    ),
                );
                assert_eq!(
                    findings.is_empty(),
                    compatible,
                    "{case} restoration: {engine:?} {findings:?}"
                );
                assert!(findings.iter().all(|(_, f)| f.id == "consumer.unproven"
                    && f.severity == pbps_model::Severity::Error));
            }
        }
    }
}

/// A rule's finding as the envelope carries it: the rule id is the finding id.
pub fn policy_finding(f: &pbps_model::Finding) -> output::Finding {
    // A saved plan can supply this prose without going through its producers.
    // Keep already shown names and tool backslashes (DEC-2084.1), but make raw
    // controls in hand-made findings inert without changing the sealed plan.
    let message = f
        .message
        .split('\\')
        .map(|part| pbps_model::escape::Escaped(part).to_string())
        .collect::<Vec<_>>()
        .join("\\");
    match f.severity {
        pbps_model::Severity::Error => output::Finding::error(f.id.clone(), message),
        pbps_model::Severity::Warning => output::Finding::warning(f.id.clone(), message),
        pbps_model::Severity::Note => output::Finding::note(f.id.clone(), message),
    }
}

/// The dialect implementation this project is configured for.
///
/// Still a `Result`, though nothing refuses today: every caller threads it
/// through `or_unanswerable` under `project.unsupported-dialect`, and that is
/// the finding a third dialect gets while its crate is being built.
fn dialect(project: &Project) -> anyhow::Result<emission::SelectedDialect> {
    Ok(dialect_for(project.config.dialect))
}

/// The dialect implementation for a configured name. One of two places in
/// this crate that names an engine to choose it; `db::driver_for` is the
/// other, and `engine` routes by what the connection turned out to be.
pub(crate) fn dialect_for(name: DialectName) -> emission::SelectedDialect {
    match name {
        DialectName::Mssql => emission::SelectedDialect::Mssql(pbps_mssql::Mssql),
        DialectName::Postgres => emission::SelectedDialect::Postgres(pbps_pg::Postgres::new()),
        DialectName::Sqlite => {
            emission::SelectedDialect::Sqlite(pbps_sqlite::dialect::Sqlite::default())
        }
    }
}

/// The project's declarations directory, or the load error every command gives
/// for a project that has none. One check, so a command that lists the files
/// itself (`rename`) reports it as `validate` and `plan` do.
///
/// Absent, not a directory and unreadable are three different things: only the
/// first two are "no declarations directory". `Path::is_dir` is false for a
/// metadata error too, so a symlink loop or a parent the user cannot traverse
/// would have been reported as a missing directory, and the user told to create
/// what is there. Any other error is reported as it is.
pub(crate) fn declarations_dir(project: &Project) -> Result<PathBuf, Vec<pbps_load::LoadError>> {
    let dir = project.schema_dir();
    let missing = || std::io::Error::new(std::io::ErrorKind::NotFound, "no declarations directory");
    let source = match std::fs::metadata(&dir) {
        Ok(found) if found.is_dir() => return Ok(dir),
        Ok(_) => missing(),
        // A component of the path that is a file cannot hold the directory either.
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
            ) =>
        {
            missing()
        }
        Err(error) => error,
    };
    Err(vec![pbps_load::LoadError::Io { path: dir, source }])
}

/// Loads the declarations, returning every error in one pass.
///
/// Silent, because `validate` has to decide how to render these — as miette
/// diagnostics or as JSON findings — and a helper that had already printed them
/// would leave it choosing between saying nothing and saying it twice.
pub(crate) fn load_quiet(
    project: &Project,
) -> Result<pbps_load::Loaded, Vec<pbps_load::LoadError>> {
    let dir = declarations_dir(project)?;
    let mut loaded = pbps_load::load_schema_dir(&dir)?;
    // Both the quiet planning path and the ordinary loader compare this side.
    // The marker has no declaration spelling, so validation can ignore it.
    dialect_for(project.config.dialect).implied_grants(&mut loaded.schema);
    Ok(loaded)
}

/// The exact text of every declaration file, in the order the loader lists them: what a
/// question asked of a person is asked from, so that an answer is valid for these bytes
/// and no others (DEC-3325.7).
pub(crate) type DeclarationTexts = Vec<(PathBuf, String)>;

pub(crate) fn declaration_texts(
    project: &Project,
) -> Result<DeclarationTexts, Vec<pbps_load::LoadError>> {
    let dir = declarations_dir(project)?;
    let io = |path: PathBuf| move |source| vec![pbps_load::LoadError::Io { path, source }];
    pbps_load::schema_files(&dir)
        .map_err(io(dir))?
        .into_iter()
        .map(|path| match std::fs::read_to_string(&path) {
            Ok(text) => Ok((path, text)),
            Err(source) => Err(io(path)(source)),
        })
        .collect()
}

/// [`load_quiet`], and with `keep` the very texts it was made from: read once, and the
/// project built from them, so that the question asked of a person has no second look
/// with a window of its own. Only an interactive plan keeps them; the rest reads as before.
fn load_quiet_from(
    project: &Project,
    keep: bool,
) -> Result<(pbps_load::Loaded, Option<DeclarationTexts>), Vec<pbps_load::LoadError>> {
    if !keep {
        return load_quiet(project).map(|loaded| (loaded, None));
    }
    let texts = declaration_texts(project)?;
    let mut loaded = pbps_load::load_schema_files(&texts)?;
    dialect_for(project.config.dialect).implied_grants(&mut loaded.schema);
    Ok((loaded, Some(texts)))
}

fn policy_module_id(id: &pbps_model::ModuleId, dialect: &dyn Dialect) -> pbps_model::ModuleId {
    match id {
        pbps_model::ModuleId::Routine(r) => {
            pbps_model::ModuleId::Routine(pbps_model::RoutineId::new(
                r.name.clone(),
                r.args
                    .iter()
                    .map(|a| {
                        dialect
                            .normalize_routine_arg(a)
                            .unwrap_or_else(|_| a.clone())
                    })
                    .collect(),
            ))
        }
        other @ (pbps_model::ModuleId::Named(_) | pbps_model::ModuleId::Trigger { .. }) => {
            other.clone()
        }
    }
}

/// Every routine identity in the dialect's own spelling of its argument types.
///
/// The loader is dialect-free, so `app.f(int, text)` arrives spelled as it was
/// written; the engine identifies that routine as `app.f(integer,text)`
/// (ADR-0009 §1, measured), and a key in the declaration's spelling would make
/// the same object compare unequal to the one read back. The same pass as
/// column types get, one layer up — and `normalize_routine_arg`, never
/// `normalize_type`: routine identity discards the modifiers a column keeps.
///
/// A type the dialect cannot normalize is left as written, for the reason
/// `pbps_dialect::compared` gives: it is already a finding, and
/// rewriting what a message quotes would name something the file does not.
///
/// Two declarations that spell one identity are reported rather than merged:
/// on an engine that discards type modifiers, `app.f(varchar(10))` and
/// `app.f(varchar(20))` are one function (ADR-0009 §1, measured; DECISIONS
/// 199), and a map
/// that kept the second would leave the first a module nobody plans for.
/// Returns one message per such pair, and no message otherwise.
#[must_use]
pub(crate) fn routine_ids_as_the_dialect_spells_them(
    schema: &mut pbps_model::Schema,
    hints: &mut pbps_model::Hints,
    dialect: &dyn Dialect,
) -> Vec<String> {
    let spell = |id: &pbps_model::ModuleId| policy_module_id(id, dialect);
    let mut problems = Vec::new();
    let mut modules: std::collections::BTreeMap<pbps_model::ModuleId, pbps_model::Module> =
        std::collections::BTreeMap::new();
    let mut spelled_by: std::collections::BTreeMap<pbps_model::ModuleId, pbps_model::ModuleId> =
        std::collections::BTreeMap::new();
    for (id, module) in &schema.modules {
        let key = spell(id);
        if let Some(first) = spelled_by.get(&key) {
            problems.push(format!(
                "`{first}` and `{id}` are one object to {}, which identifies a routine by \
                 argument type and discards the modifiers: both are `{key}`",
                dialect.name(),
                first = first.shown(),
                id = id.shown(),
                key = key.shown()
            ));
            continue;
        }
        spelled_by.insert(key.clone(), id.clone());
        modules.insert(key, module.clone());
    }
    schema.modules = modules;
    hints.annotations.declared = hints.annotations.declared.map_modules(spell);
    // Every set keyed by a module identity goes through the same pass, and
    // this one is keyed by it too. A declaration spelling `app.f(int)` has
    // its module key rewritten to `app.f(integer)` above; an opt-in left in
    // the file's spelling would then match nothing, and the differ reads a
    // miss as "close this routine to PUBLIC" — the declaration applied as
    // its own opposite. Two spellings that collapse to one identity merge
    // here rather than being reported again: the module loop above has
    // already named that pair, and saying it twice tells a reader nothing
    // new.
    hints.public_execute = hints.public_execute.iter().map(&spell).collect();
    // And for the same reason the skips: left in the file's spelling, a
    // `revalidate: skip` would match no rebuilt routine and its checks would
    // be validated after all (#3383 review).
    hints.annotations.revalidate_skips = std::mem::take(&mut hints.annotations.revalidate_skips)
        .into_iter()
        .map(|(id, reason)| (spell(&id), reason))
        .collect();
    for (name, role) in schema.roles.iter_mut() {
        // Two targets that spell one routine are reported, as two modules
        // are: a map that kept the later permission set would drop the
        // earlier one, and the next plan would revoke what the declaration
        // grants. Both spellings are named, since "one of these" is not a
        // finding anyone can act on.
        let mut grants: std::collections::BTreeMap<
            pbps_model::GrantTarget,
            std::collections::BTreeSet<pbps_model::Permission>,
        > = std::collections::BTreeMap::new();
        let mut spelled_from: std::collections::BTreeMap<
            pbps_model::GrantTarget,
            &pbps_model::GrantTarget,
        > = std::collections::BTreeMap::new();
        for (target, permissions) in &role.grants {
            let spelled = match target {
                pbps_model::GrantTarget::Routine(r) => {
                    match spell(&pbps_model::ModuleId::Routine(r.clone())) {
                        pbps_model::ModuleId::Routine(spelled) => {
                            pbps_model::GrantTarget::Routine(spelled)
                        }
                        // `spell` maps a routine to a routine; the other
                        // arms are unreachable rather than meaningful.
                        other @ (pbps_model::ModuleId::Named(_)
                        | pbps_model::ModuleId::Trigger { .. }) => {
                            pbps_model::GrantTarget::Object(other.object_name())
                        }
                    }
                }
                other @ (pbps_model::GrantTarget::Object(_)
                | pbps_model::GrantTarget::Schema(_)
                | pbps_model::GrantTarget::Sequence(_)) => other.clone(),
            };
            if let Some(first) = spelled_from.get(&spelled) {
                problems.push(format!(
                    "role {name}: `{first}` and `{target}` are one object to {}, which identifies \
                     a routine by argument type and discards the modifiers: both are `{spelled}`; \
                     grant it once",
                    dialect.name(),
                    name = name.shown(),
                    first = first.shown(),
                    target = target.shown(),
                    spelled = spelled.shown(),
                ));
                continue;
            }
            spelled_from.insert(spelled.clone(), target);
            grants.insert(spelled, permissions.clone());
        }
        role.grants = grants;
    }
    problems
}

/// Loads the declarations, printing every error in one pass.
///
/// Every command that plans, applies or writes files goes through here, and so
/// through the routine-identity pass: a `Loaded` that the dialect has not
/// spelled keys a routine as its file wrote it, and the same object read back
/// from the engine would not match (ADR-0009 §1). The offline `plan` and the
/// git baseline run the same pass on their own, because each needs the
/// declarations before it knows the dialect. `doctor`'s `load_quiet` callers
/// that ask only which schemas and object names a project mentions skip it,
/// since an argument list is part of neither answer; its grant scope, which
/// is keyed by routine identity, runs it (#566).
fn load(project: &Project, dialect: &dyn Dialect) -> anyhow::Result<pbps_load::Loaded> {
    let loaded = load_quiet(project).map_err(load_failed)?;
    spelled_by(loaded, dialect)
}

fn load_failed(errs: Vec<pbps_load::LoadError>) -> anyhow::Error {
    let findings = errs.iter().map(load_finding).collect();
    for e in errs {
        print_load_error(e);
    }
    // The typed findings ride on the error, so a JSON report of it names each file and
    // reason as `plan`'s own load does (`output::failure_findings`).
    anyhow::Error::new(output::LoadProblems(findings))
}

/// [`load`] over declarations the caller has parsed, which may not be on disk yet.
fn load_parsed<'a>(
    project: &Project,
    dialect: &dyn Dialect,
    files: impl IntoIterator<Item = (&'a Path, &'a pbps_load::LoadedFile)>,
) -> anyhow::Result<pbps_load::Loaded> {
    let mut loaded = pbps_load::load_schema_parsed(files).map_err(load_failed)?;
    dialect_for(project.config.dialect).implied_grants(&mut loaded.schema);
    spelled_by(loaded, dialect)
}

/// The routine-identity pass every loaded project goes through.
fn spelled_by(
    mut loaded: pbps_load::Loaded,
    dialect: &dyn Dialect,
) -> anyhow::Result<pbps_load::Loaded> {
    loaded.sources = loaded
        .sources
        .into_iter()
        .map(|(owner, path)| {
            let owner = match owner {
                pbps_model::diagnostic::Declaration::Module(pbps_model::ModuleId::Routine(r)) => {
                    pbps_model::diagnostic::Declaration::Module(pbps_model::ModuleId::Routine(
                        pbps_model::RoutineId::new(
                            r.name,
                            r.args
                                .into_iter()
                                .map(|a| dialect.normalize_routine_arg(&a).unwrap_or(a))
                                .collect(),
                        ),
                    ))
                }
                other @ (pbps_model::diagnostic::Declaration::Table(_)
                | pbps_model::diagnostic::Declaration::Module(_)
                | pbps_model::diagnostic::Declaration::Extension(_)
                | pbps_model::diagnostic::Declaration::Type(_)
                | pbps_model::diagnostic::Declaration::Search(_)
                | pbps_model::diagnostic::Declaration::Sequence(_)
                | pbps_model::diagnostic::Declaration::Role(_)) => other,
            };
            (owner, path)
        })
        .collect();
    let collisions =
        routine_ids_as_the_dialect_spells_them(&mut loaded.schema, &mut loaded.hints, dialect);
    if !collisions.is_empty() {
        for c in &collisions {
            eprintln!("error: {c}");
        }
        anyhow::bail!("the declarations have {} problem(s)", collisions.len());
    }
    Ok(loaded)
}

/// `revalidate: skip` on an engine whose plans have no way to put a check back
/// without validating it: the key would be read and then ignored, and the
/// checks validated after all, so it is refused by name instead (DEC-2563.14,
/// #3397).
///
/// A question about the declarations being planned, asked where the other
/// engine refusals are (`declaration_problems`, `validate`, and offline `plan`
/// before it writes anything), and never of a past revision, which cannot be
/// edited: not in the routine-identity pass, which `baseline` runs on one and
/// which reports what it finds as a name collision, and not of a commit
/// `plan test` replays (`replayable_declaration_problems`) (#3410 review).
pub(crate) fn revalidate_skip_problems(
    hints: &pbps_model::Hints,
    dialect: &dyn Dialect,
) -> Vec<(&'static str, String)> {
    if dialect.puts_checks_back_unvalidated() {
        return Vec::new();
    }
    hints
        .annotations
        .revalidate_skips
        .keys()
        .map(|id| {
            (
                "dialect.rejected",
                format!(
                    "`{}` declares `revalidate: skip`, which only PostgreSQL supports: {} \
                     validates every check it puts back; remove the key",
                    id.shown(),
                    dialect.name()
                ),
            )
        })
        .collect()
}

/// The words of a reference that only PostgreSQL has an object for: an enum
/// or domain, a sequence, a row policy, row-level security, an exclusion
/// constraint. SQL Server cannot declare any of them, so a dependency naming
/// one is refused for that reason, not as an unknown target (DEC-2469.8).
const POSTGRES_ONLY_REFERENCE_WORDS: &[&str] =
    &["type", "sequence", "policy", "row_security", "exclusion"];

/// The findings on `depends_on:` annotations, under the two codes the module
/// checks have always used. A module-to-module finding keeps its text; a
/// reference of another kind is judged by the registry and mapped onto the
/// same codes, so nothing a user scripts against changes (#2469).
fn annotation_findings(
    schema: &pbps_model::Schema,
    annotations: &pbps_model::object_ref::Annotations,
    dialect: &dyn Dialect,
) -> Vec<(&'static str, String)> {
    let mut out = Vec::new();
    // A reference to something this engine does not have is named for that,
    // and the edge is then not judged again as an unknown target.
    let mut annotations = annotations.clone();
    // By name, and deliberately: the list and the sentence below are about
    // PostgreSQL's own objects (DEC-2469.8), not about a capability another
    // engine could answer for. An engine that gains one of these objects
    // needs its own list here, which no flag on the dialect would give it.
    if dialect.name() != "postgres" {
        let foreign = |reference: &pbps_model::object_ref::ObjectRef| {
            reference
                .words()
                .any(|word| POSTGRES_ONLY_REFERENCE_WORDS.contains(&word))
        };
        for (owner, targets) in &annotations.declared.0 {
            for reference in std::iter::once(owner).chain(targets).filter(|r| foreign(r)) {
                out.push((
                    "schema.unknown-dependency",
                    format!(
                        "`{}` names an object only PostgreSQL has, and {} cannot declare it",
                        reference.shown(),
                        dialect.name()
                    ),
                ));
            }
        }
        annotations.declared.0 = std::mem::take(&mut annotations.declared.0)
            .into_iter()
            .filter(|(owner, _)| !foreign(owner))
            .map(|(owner, targets)| (owner, targets.into_iter().filter(|t| !foreign(t)).collect()))
            .collect();
    }
    let modules = annotations.declared.modules();
    // A `depends_on:` naming a module nobody declared is silently a no-op in
    // the ordering, so nothing else would ever say so.
    for problem in pbps_model::module::check_dependencies(schema, &modules) {
        out.push(("schema.unknown-dependency", problem));
    }
    // And lists that close a cycle: no order honours them, and the plan would
    // break one without saying which (#2083).
    for problem in pbps_model::module::check_dependency_cycles(schema, &modules) {
        out.push(("schema.dependency-cycle", problem));
    }
    for problem in annotations.extended_problems(schema) {
        let code = if matches!(problem, pbps_model::object_ref::Problem::Cycle(_)) {
            "schema.dependency-cycle"
        } else {
            "schema.unknown-dependency"
        };
        out.push((code, problem.to_string()));
    }
    out
}

/// Every declaration problem `validate` reports as an error, as
/// `(finding id, message)` pairs.
///
/// One list, because there were three: `validate` checked the dialect, the
/// name collisions, the grant targets and the rows; `init` checked the first
/// two of those on the project it had just staged; and the two commands that
/// hand statements to a real database — `plan --db` and `bootstrap` — checked
/// none of them. A role granting `execute` on a table therefore reached a
/// staged plan, and its `GRANT`, ordered after every table, row and module
/// statement, failed on a database those statements had already changed.
/// The questions belong to the declarations, not to the command that reads
/// them (DECISIONS 141).
pub(crate) fn declaration_problems(
    loaded: &pbps_load::Loaded,
    dialect: &dyn Dialect,
) -> Vec<(&'static str, String)> {
    let mut out = replayable_declaration_problems(loaded, dialect);
    out.extend(revalidate_skip_problems(&loaded.hints, dialect));
    out
}

/// The questions of `declaration_problems` that also hold for a past
/// revision, which cannot be edited: all of them but the refusals of a key a
/// past commit may carry from before the rule, today `revalidate: skip`
/// (DEC-2563.14). `plan test` replays its pinned commits through this one.
pub(crate) fn replayable_declaration_problems(
    loaded: &pbps_load::Loaded,
    dialect: &dyn Dialect,
) -> Vec<(&'static str, String)> {
    declaration_problems_with_sources(loaded, dialect, &Default::default())
}

fn declaration_problems_with_sources(
    loaded: &pbps_load::Loaded,
    dialect: &dyn Dialect,
    conflicts: &pbps_load::SourceConflicts,
) -> Vec<(&'static str, String)> {
    let schema = &loaded.schema;
    // Every family needs dialect validation before any connected command writes.
    let Schema {
        tables,
        types,
        search,
        sequences,
        modules,
        roles,
        extensions,
        type_descriptions,
    } = schema;
    let mut out = dependencies::problems(&loaded.dependencies, dialect);
    if !dialect.has_extensions() {
        for name in extensions.keys() {
            out.push((
                "dialect.rejected",
                format!(
                    "extension `{}`: PostgreSQL extensions are unsupported on {}",
                    name.shown(),
                    dialect.name()
                ),
            ));
        }
    }
    for (name, definition) in types {
        for error in dialect.validate_type(name, definition) {
            out.push((
                "dialect.rejected",
                format!("type `{}`: {error}", name.shown()),
            ));
        }
    }
    // As a table's, which the dialect checks: a comment is text, which holds no NUL
    // (#2729).
    if dialect.holds_descriptions() {
        for (name, held) in type_descriptions {
            let mut texts = held.description.iter().chain(held.checks.values());
            if texts.any(|text| text.raw().contains('\0')) {
                out.push((
                    "dialect.rejected",
                    format!(
                        "type `{}`: a `description` holds a NUL character, which a comment cannot",
                        name.shown()
                    ),
                ));
            }
        }
    }
    for (name, definition) in search {
        for error in dialect.validate_search(name, definition, schema) {
            out.push(("dialect.rejected", format!("{}: {error}", name.shown())));
        }
    }
    for (name, definition) in sequences {
        for error in dialect.validate_sequence(name, definition, schema) {
            out.push((
                "dialect.rejected",
                format!("sequence `{}`: {error}", name.shown()),
            ));
        }
    }
    // Three layers, all reported in the same pass: the loader checks shape, the
    // dialect checks what the engine will refuse (a nullable PK column, an
    // IDENTITY on nvarchar), and the whole-schema checks below see what no
    // single declaration can.
    for (name, table) in tables {
        let sources = pbps_model::diagnostic::ColumnSources::new(conflicts.get(name));
        for e in dialect.validate_table_in_schema(name, table, sources, schema) {
            out.push((
                "dialect.rejected",
                format!("{name}: {e}", name = name.shown()),
            ));
        }
        // A partition's own checks and indexes, against the columns it has
        // from its parent (#1577). A missing parent is `check_partitions`'s.
        if let Some((parent_name, parent)) = table
            .partition_of
            .as_ref()
            .and_then(|of| schema.tables.get_key_value(&of.parent))
        {
            let parent_sources =
                pbps_model::diagnostic::ColumnSources::new(conflicts.get(parent_name));
            for e in dialect.validate_partition_with_sources(name, table, parent, parent_sources) {
                out.push((
                    "dialect.rejected",
                    format!("{name}: {e}", name = name.shown()),
                ));
            }
        }
    }
    for (name, module) in modules {
        for e in dialect.validate_module_in_schema(name, module, schema) {
            out.push((
                "dialect.rejected",
                format!("{name}: {e}", name = name.shown()),
            ));
        }
    }
    // Two problems only the whole schema can see: a module named after a
    // table, and a trigger on a table nobody declares. Both would otherwise
    // surface as an engine error at apply time, on a database that is
    // already half-changed.
    for problem in pbps_model::module::check_names(schema) {
        out.push(("schema.name-collision", problem));
    }
    // And every refusal of two things holding one name where tables keep theirs,
    // which only the dialect can answer (ADR-0009 §1): a module and a table, a
    // history table (#1176), an index, a key, a sequence or a generated name
    // (issue #176), and on SQL Server a constraint (issue #496). One list, so a
    // command that must not hand a table such a name asks exactly this.
    let (collisions, shapes) = pbps_dialect::name_problems(schema, dialect, conflicts);
    for problem in collisions.into_iter().chain(shapes) {
        out.push(("schema.name-collision", problem));
    }
    // And a foreign key to a history, which has no key to reference (#1513).
    for problem in pbps_dialect::check_history_references(schema, dialect) {
        out.push(("dialect.rejected", problem));
    }
    // And a partition's parent and bound (#1170).
    for problem in pbps_dialect::check_partitions(schema) {
        out.push(("dialect.rejected", problem));
    }
    // And a trigger the engine refuses on a system-versioned table (#1176).
    for problem in pbps_dialect::check_system_time_triggers(schema, dialect) {
        out.push(("dialect.rejected", problem));
    }
    // And a fifth: a foreign key between two columns of different collations,
    // which SQL Server refuses (1757) and only the whole schema can see
    // (#1175).
    // Offline, only two named collations that differ: an absent one is
    // the target's default, and whether that matches a named one is asked
    // again once `plan --db` knows it.
    for problem in schema.foreign_key_collation_problems(false) {
        out.push(("dialect.rejected", problem));
    }
    // Roles (ADR-0005): a grant on an object nobody declares is the
    // foreign-key-target rule applied to permissions.
    for problem in pbps_model::role::check(schema) {
        out.push(("schema.grant-target", problem));
    }
    for (name, role) in roles {
        for e in dialect.validate_role(name, role, schema) {
            out.push((
                "dialect.rejected",
                format!("role {name}: {e}", name = name.shown(),),
            ));
        }
    }
    // And a third: a `depends_on:` that names nothing declared or closes a
    // cycle (the checks are in `annotation_findings`).
    out.extend(annotation_findings(
        schema,
        &loaded.hints.annotations,
        dialect,
    ));
    // Reference data (ADR-0004). Model rules, not engine rules — a row's
    // key is its identity in every dialect — so they come from the model
    // rather than from `validate_table`.
    for (name, table) in tables {
        let sources = pbps_model::diagnostic::ColumnSources::new(conflicts.get(name));
        for problem in pbps_model::data::check_with_sources(name, table, sources) {
            out.push(("schema.data-invalid", problem));
        }
    }
    out
}

/// Renders one load error the way a person should see it.
///
/// The loader's own diagnostics already carry the source excerpt and the caret,
/// so they are rendered rather than reduced to their message — the JSON view
/// takes the reduced form instead, because a caret is not something a consumer
/// can act on.
fn print_load_error(e: pbps_load::LoadError) {
    eprintln!("{:?}", miette::Report::new(e));
}

/// One load error as a typed finding.
fn load_finding(e: &pbps_load::LoadError) -> output::Finding {
    let f = output::Finding::error(e.id(), e.to_string());
    match e.path() {
        Some(p) => f.at(p, e.line()),
        None => f,
    }
}

/// Reads the identity file, or `None` when the project has none yet.
///
/// The distinction matters to `validate`, which must not claim to have checked a
/// file that is not there. Everything else wants [`read_ids`], for which "absent"
/// and "empty" are the same thing.
fn read_ids_opt(project: &Project) -> anyhow::Result<Option<IdsFile>> {
    ids_store::read_opt(project)
}

fn read_ids(project: &Project) -> anyhow::Result<IdsFile> {
    Ok(read_ids_opt(project)?.unwrap_or_default())
}

fn write_ids(project: &Project, ids: &IdsFile) -> anyhow::Result<()> {
    ids_store::write(project, ids)
}

fn context(root: &std::path::Path) -> anyhow::Result<Context> {
    Ok(Context {
        operator: operator(root)?,
        today: today(),
    })
}

/// Everything `validate` checks, as findings.
///
/// Extracted so `doctor` can run the same checks rather than a second, drifting
/// copy of them (SPEC §14.1). A readiness command that disagreed with `validate`
/// about whether the declarations are valid would be worse than one that never
/// looked.
pub fn validate_findings(
    project: &Project,
    dialect: &dyn Dialect,
    since: Option<&str>,
) -> (Vec<output::Finding>, ValidateData) {
    let inspected = declarations_dir(project).and_then(|dir| pbps_load::inspect_schema_dir(&dir));
    match inspected {
        Ok(mut inspected) => inspected.inspect(|loaded, conflicts| {
            validate_inspected(project, dialect, since, Ok(loaded), conflicts)
        }),
        Err(errors) => {
            validate_inspected(project, dialect, since, Err(&errors), &Default::default())
        }
    }
}

fn validate_inspected(
    project: &Project,
    dialect: &dyn Dialect,
    since: Option<&str>,
    mut loaded: Result<&mut pbps_load::Loaded, &Vec<pbps_load::LoadError>>,
    source_conflicts: &pbps_load::SourceConflicts,
) -> (Vec<output::Finding>, ValidateData) {
    // Both halves run before either is allowed to fail. A bad merge produces a
    // broken declaration *and* a scrambled identity file together, and the rule
    // everywhere else in this tool is to report every problem in one pass rather
    // than fix-one-run-again.
    // Spelled by the dialect here as `load` does it, so that `validate` sees
    // the identities every other command will: two declarations this engine
    // reads as one routine are a problem `validate` has to report, not one it
    // discovers by planning (ADR-0009 §1).
    let mut collisions = Vec::new();
    if let Ok(l) = &mut loaded {
        collisions = routine_ids_as_the_dialect_spells_them(&mut l.schema, &mut l.hints, dialect);
    }
    // Identity consistency is validate's job too (SPEC §5.3): two branches each
    // adding a same-named column merge cleanly at the line level — two uids, two
    // lines — so no git conflict flags it, and only a check can.
    let ids = read_ids_opt(project);

    let mut findings = Vec::new();
    if let Err(errs) = &loaded {
        findings.extend(errs.iter().map(load_finding));
    }
    findings.extend(
        collisions
            .into_iter()
            .map(|c| output::Finding::error("schema.name-collision", c)),
    );

    // Three layers, all reported in the same pass: the loader checks shape, the
    // dialect checks what the engine will refuse (a nullable PK column, an
    // IDENTITY on nvarchar), and the identity file checks below stand alone.
    if let Ok(l) = &loaded {
        // The same list every command that reads declarations asks for; the
        // size warning below is the `data.max-rows` policy rule, with
        // `max_data_rows` as its default parameter.
        findings.extend(
            declaration_problems_with_sources(l, dialect, source_conflicts)
                .into_iter()
                .chain(revalidate_skip_problems(&l.hints, dialect))
                .map(|(id, problem)| output::Finding::error(id, problem)),
        );
        // And what the dialect could *not* answer here. `validate` is offline
        // (SPEC §9.1), and a command that reports clean about a question it
        // never asked is the silence CLAUDE.md's own rule is about: absent,
        // empty and unreadable are three different answers. A note, not a
        // finding against the declarations — nothing here is wrong with them.
        findings.extend(
            dialect
                .declaration_notes(&l.schema)
                .into_iter()
                .map(|note| output::Finding::note("dialect.not-checked", note)),
        );

        // The project's own rules (ADR-0008): the declaration point. The block
        // itself is checked first — a misspelled rule id that configured
        // nothing would be the silent failure this mechanism exists to replace.
        findings.extend(
            pbps_policy::consumers::validate(&project.config.consumers, &l.schema, &|id| {
                policy_module_id(id, dialect)
            })
            .into_iter()
            .map(|message| {
                output::Finding::error("consumer.invalid", message).at(project.config_file(), None)
            }),
        );
        let policies = project.config.policies();
        for problem in policies.check() {
            findings.push(
                output::Finding::error("policy.invalid", problem).at(project.config_file(), None),
            );
        }
        let only = match since {
            None => None,
            Some(rev) => match (
                baseline::ids_at(project, rev).and_then(|ids| {
                    baseline::schema_at(project, rev, dialect).map(|schema| (ids, schema))
                }),
                read_ids_opt(project),
            ) {
                (Ok((before, before_schema)), Ok(now)) => {
                    let mut changed = baseline::changed_subjects(
                        &before,
                        &now.unwrap_or_default(),
                        &before_schema,
                        &l.schema,
                    );
                    // The checked baseline cannot contain a source conflict.
                    // Recovery's `None` can equal its old ordinary column,
                    // but the supplied conflicting declaration did change.
                    changed.extend(source_conflicts.keys().map(|name| name.raw().to_string()));
                    Some(changed)
                }
                (Err(e), _) => {
                    findings.push(output::Finding::error(
                        "baseline.unreadable",
                        format!("--since {rev}: {e:#}"),
                    ));
                    Some(Default::default())
                }
                // An unreadable identity file is already reported below.
                (_, Err(_)) => Some(Default::default()),
            },
        };
        findings.extend(declaration_policy_findings(
            project,
            dialect,
            &l.schema,
            only,
            unix_seconds(),
        ));
    }
    if let Err(e) = &ids {
        findings.push(
            output::Finding::error("identity.inconsistent", format!("{e:#}"))
                .at(project.ids_dir(), None),
        );
    }
    // The tree against the declarations it mirrors: an identity file whose
    // declaration is gone (a merge that deleted the YAML must also carry the
    // drop), a name that disagrees, a duplicate. Design §4.2. It runs with no
    // tree yet too: the checks that need only the declarations (a path two
    // declarations share, a name too long to mirror) must not wait for `plan`
    // to write the first file and then refuse it (DEC-2817.2).
    if let (Ok(_), Ok(l)) = (&ids, &loaded) {
        findings.extend(ids_store::validator_findings(project, l));
    }

    let data = ValidateData {
        dialect: dialect.name(),
        tables: loaded.as_ref().map(|l| l.schema.tables.len()).unwrap_or(0),
        columns: loaded
            .as_ref()
            .map(|l| l.schema.tables.values().map(|t| t.columns.len()).sum())
            .unwrap_or(0),
        modules: loaded.as_ref().map(|l| l.schema.modules.len()).unwrap_or(0),
        identity: match &ids {
            Ok(Some(i)) => Some(IdentityCounts {
                tables: i.tables.len(),
                columns: i.columns.len(),
                tombstones: i.tombstones.len(),
            }),
            _ => None,
        },
    };
    (findings, data)
}

/// The project's declaration rules over `schema` (ADR-0008): the half of
/// `validate` that asks what the project's `policies:` think of the
/// declarations. `only` narrows it to the named objects, as `--since` does.
///
/// `now` is the instant the rules are asked at, in Unix seconds. It is an
/// argument, not read here, so that a command which compares two trees asks
/// both at the same instant: a suppression expiring between two reads would
/// otherwise show up as a finding the change added (DEC-1943.1).
///
/// One function for `validate` and for every command that writes declarations
/// and must not hand the next `validate` a finding it could have named first
/// (`partitions extend`, #1904, DEC-1941.1). A second copy of this would drift in what it
/// spells, which is how a rule is bypassed by an alias.
pub(crate) fn declaration_policy_findings(
    project: &Project,
    dialect: &dyn Dialect,
    schema: &Schema,
    only: Option<std::collections::BTreeSet<String>>,
    now: i64,
) -> Vec<output::Finding> {
    raw_declaration_policy_findings(project, dialect, schema, only, now)
        .into_iter()
        .map(declaration_finding)
        .collect()
}

/// Declaration messages are comparison data for the partition generator.
/// Keep their original bytes until its (id, message) comparison is complete.
pub(crate) fn raw_declaration_policy_findings(
    project: &Project,
    dialect: &dyn Dialect,
    schema: &Schema,
    only: Option<std::collections::BTreeSet<String>>,
    now: i64,
) -> Vec<pbps_model::Finding> {
    let policies = project.config.policies();
    let mut ctx = policy_context_at(project, dialect, false, now);
    ctx.only = only;
    // Types in the dialect's own spelling, because the policy crate is
    // dialect-agnostic on purpose and a rule that names a type sees
    // whatever the declaration wrote. `national text` *is* `ntext` to SQL
    // Server, and the default-on deprecated-type rule was bypassed by the
    // alias. The boundary stays where it was: the dialect says what a
    // type is, the policy says what to think of it (DECISIONS 187).
    let spelled = pbps_dialect::compared::spelled(schema, dialect);
    pbps_policy::declarations(&spelled, &policies, &ctx)
}

/// Show one opaque declaration key, after any comparison of that key.
/// Plan findings already contain prose; declaration findings retain raw data.
pub(crate) fn declaration_finding(mut finding: pbps_model::Finding) -> output::Finding {
    finding.message = pbps_model::escape::Escaped(&finding.message).to_string();
    policy_finding(&finding)
}

/// Refuses a command that writes declarations while the `policies:` block is
/// itself invalid, naming each problem as `validate` does (`policy.invalid`).
///
/// The evaluator skips a rule it cannot run, so a block with
/// `naming.table: {severity: error}` and no pattern yields no finding for a
/// name that rule would refuse, and `pbps_policy::declarations` has nothing to
/// say about the rest either way. A command that took that empty answer would
/// write files `validate` then refuses, from a question it never asked: absent,
/// empty and unreadable are three answers (DEC-1942.1, DEC-1983.1). The check
/// is `Policies::check`, the one `validate` uses.
///
/// `checked_against` finishes the sentence "so the project's rules cannot be
/// checked against ..." for the command that asks, so that `partitions extend`
/// and `pull` read alike and a second copy of the message cannot drift.
pub(crate) fn refuse_invalid_policies(
    project: &Project,
    checked_against: &str,
) -> anyhow::Result<()> {
    let invalid: Vec<String> = project
        .config
        .policies()
        .check()
        .into_iter()
        .map(|problem| format!("  - policy.invalid: {problem}"))
        .collect();
    if invalid.is_empty() {
        return Ok(());
    }
    bail!(
        "the `policies:` block in `{}` has {} problem(s), so the project's rules cannot be \
         checked against {checked_against}; nothing was written. Fix them first (`pbps \
         validate` lists them):\n{}",
        project.config_file().display(),
        invalid.len(),
        invalid.join("\n")
    )
}

fn cmd_validate(
    project: &Project,
    format: OutputFormat,
    since: Option<&str>,
) -> anyhow::Result<()> {
    // `postgres` is an accepted `DialectName` with no implementation yet, so
    // this is a reachable failure on a perfectly valid project — and it escaped
    // before the JSON branch, leaving stdout empty.
    let dialect = output::or_unanswerable_at(
        "validate",
        format == OutputFormat::Json,
        "project.unsupported-dialect",
        project.config_file(),
        dialect(project),
    )?;
    let (findings, data) = validate_findings(project, dialect.as_ref(), since);
    let report = output::Report::new("validate", findings, Some(data));

    if format == OutputFormat::Json {
        return report.emit_json();
    }

    // The human view keeps the loader's own diagnostics, which quote the source
    // and point a caret at the value. Reducing them to the finding's one-line
    // message here would throw away the part that makes them worth having.
    let load_errors: Vec<&output::Finding> = report
        .findings
        .iter()
        .filter(|f| f.id.starts_with("load."))
        .collect();
    if !load_errors.is_empty() {
        // Re-loading to render is cheap and keeps one collection point for the
        // checks; the alternative is `validate_findings` returning the raw
        // errors as well and every other caller ignoring them.
        if let Err(errs) = load_quiet(project) {
            for e in errs {
                print_load_error(e);
            }
        }
    }
    let unlocated: Vec<output::Finding> = report
        .findings
        .iter()
        .filter(|f| !f.id.starts_with("load."))
        .cloned()
        .collect();
    eprint!("{}", output::human(&unlocated));

    if let Some(d) = &report.data {
        // A note is not a problem with the declarations — it says what this
        // run could not check — so it prints beside "declarations are valid"
        // rather than instead of it.
        let unresolved = unlocated
            .iter()
            .any(|f| f.severity != output::Severity::Note);
        if load_errors.is_empty() && !unresolved {
            println!(
                "Declarations are valid for {}: {} table(s), {} column(s), {} module(s).",
                d.dialect, d.tables, d.columns, d.modules
            );
        }
        match &d.identity {
            Some(i) => println!(
                "Identity file is consistent: {} table uid(s), {} column uid(s), {} tombstone(s).",
                i.tables, i.columns, i.tombstones
            ),
            None if !report
                .findings
                .iter()
                .any(|f| f.id == "identity.inconsistent") =>
            {
                println!(
                    "No identity file yet at `{}`; run `pbps plan` to create it.",
                    project.ids_dir().display()
                )
            }
            None => {}
        }
    }

    report.outcome()
}

/// What `validate` counted, for `--format json`.
///
/// Present even when the run failed: a consumer showing "3 of 40 tables are
/// broken" needs the 40, and a payload that vanished on failure would make the
/// only interesting case the one with no context.
#[derive(serde::Serialize, schemars::JsonSchema)]
pub struct ValidateData {
    pub dialect: &'static str,
    pub tables: usize,
    pub columns: usize,
    pub modules: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub identity: Option<IdentityCounts>,
}

#[derive(serde::Serialize, schemars::JsonSchema)]
pub struct IdentityCounts {
    pub tables: usize,
    pub columns: usize,
    pub tombstones: usize,
}

/// The names `fmt` judges a `renamed_from` against: every table, role and type
/// any readable file of the project declares, and every module, which no intent
/// reads. An unreadable or unparseable file contributes nothing here.
///
/// It is not the merged project: a partition is not in `tables`, because
/// `RenameSource::of` would then judge more `renamed_from` annotations
/// redeclared. The modules are what the spelling of a `depends_on:` reference
/// needs: `Registry::parse` asks the schema only whether a module of that name
/// is declared (DEC-2469.8).
fn fmt_declared(files: &[PathBuf]) -> Schema {
    let mut declared = Schema::default();
    // One file at a time: only the names are kept, not every file read.
    for path in files {
        let text = std::fs::read_to_string(path).ok();
        if let Some(loaded) = text.and_then(|text| pbps_load::load_file_str(path, &text).ok()) {
            declared = fmt_names(declared, [Cow::Owned(loaded)]);
        }
    }
    declared
}

/// [`fmt_declared`] over files already read, added to `declared`. A file the
/// caller owns is moved into the schema; one it keeps is cloned once, so a
/// caller that drops its files (`partitions extend`) never holds a second copy of
/// a large definition, such as a table's reference rows.
fn fmt_names<'a>(
    mut declared: Schema,
    files: impl IntoIterator<Item = Cow<'a, pbps_load::LoadedFile>>,
) -> Schema {
    for loaded in files {
        match loaded.into_owned() {
            pbps_load::LoadedFile::Table(t) => {
                declared.tables.insert(t.name, t.table);
            }
            pbps_load::LoadedFile::Role(r) => {
                declared.roles.insert(r.name, r.role);
            }
            pbps_load::LoadedFile::Extension(e) => {
                declared.extensions.insert(e.name, e.definition);
            }
            pbps_load::LoadedFile::Type(t) => {
                declared.insert_type(t.name, t.definition, t.descriptions);
            }
            pbps_load::LoadedFile::Search(s) => {
                declared.search.insert(s.name, s.definition);
            }
            pbps_load::LoadedFile::Sequence(s) => {
                declared.sequences.insert(s.name, s.definition);
            }
            pbps_load::LoadedFile::Module(m) => {
                declared.modules.insert(m.id, m.module);
            }
            pbps_load::LoadedFile::Dependency(_) => {}
        }
    }
    declared
}

/// Writes a declaration file in place: the file keeps its owner, group, mode,
/// ACLs and links, which a new file beside it would not. `fmt` and `rename` both
/// write through this, so they cannot disagree (DEC-3325.3).
fn write_declaration(path: &Path, text: &str) -> anyhow::Result<()> {
    // Escaped: the message is printed as it is, and a file name may hold a line
    // break (`fmt` printed the raw path before).
    std::fs::write(path, text)
        .with_context(|| format!("cannot write `{}`", rename_files::shown(path)))
}

/// Why a file is not what was read from it.
const CHANGED_AFTER_READ: &str = "it changed after it was read";

/// Reads the file again: `None` when it still holds what was read from it, and
/// what it holds now when it does not. One read for both answers, so a caller
/// that wants to know what the file became (`fmt`) does not read it twice and
/// is not given a second copy of the comparison.
fn reread(path: &Path, original: &str) -> anyhow::Result<Option<String>> {
    let now = std::fs::read_to_string(path).context("cannot read it again")?;
    Ok((now != original).then_some(now))
}

/// The file still holds what was read from it.
fn still_holds(path: &Path, original: &str) -> anyhow::Result<()> {
    anyhow::ensure!(reread(path, original)?.is_none(), "{CHANGED_AFTER_READ}");
    Ok(())
}

/// A table's file as `fmt` writes it, and the one-shot annotations that
/// writing drops because the ids file has absorbed them.
///
/// One function for `fmt` and for every command that rewrites a table's file
/// (`partitions extend`, #1789): a command that rendered its own way would
/// leave a file `fmt --check` then calls not canonical.
fn canonical_table(
    t: &pbps_load::LoadedTable,
    ids: &IdsFile,
    declared: &Schema,
    registry: &pbps_model::object_ref::Registry<'_>,
) -> (String, Vec<Intent>) {
    // Judged against the declared names, because a `renamed_from`
    // whose source is declared again records a rename that
    // happened and a new object that has since taken the vacated
    // name -- not a rename still waiting. A column source is in
    // this file; a table source is in another, which is why the
    // names are the project's (#404).
    let (pending, absorbed): (Vec<Intent>, Vec<Intent>) = t
        .intents
        .iter()
        .cloned()
        .partition(|i| !pbps_diff::intent_is_absorbed(i, ids, RenameSource::of(i, declared)));
    let partitions: Vec<(&TableName, &pbps_model::Table)> =
        t.partitions.iter().map(|(n, p)| (n, p)).collect();
    (
        pbps_load::render_partitioned(
            &t.name,
            &t.table,
            &partitions,
            &pending,
            t.strategy.as_ref(),
            &pbps_load::SpelledDeps::new(registry, &t.depends_on.deps),
        ),
        absorbed,
    )
}

/// One file as `fmt` writes it, and the one-shot annotations that writing
/// drops because the ids file has absorbed them.
///
/// Every command that rewrites a declaration renders through here: one that
/// rendered its own way would leave a file `fmt --check` then refuses.
fn canonical_file(
    loaded: &pbps_load::LoadedFile,
    ids: &IdsFile,
    declared: &Schema,
    registry: &pbps_model::object_ref::Registry<'_>,
) -> (String, Vec<Intent>) {
    match loaded {
        pbps_load::LoadedFile::Dependency(d) => (
            pbps_load::render_dependency(&d.name, &d.declaration),
            Vec::new(),
        ),
        pbps_load::LoadedFile::Extension(e) => (
            pbps_load::render_extension(&e.name, &e.definition),
            Vec::new(),
        ),
        pbps_load::LoadedFile::Type(t) => {
            let intents = t.renamed_from.iter().map(|from| Intent::RenameType {
                from: from.clone(),
                to: t.name.clone(),
            });
            let (pending, absorbed): (Vec<Intent>, Vec<Intent>) = intents.partition(|intent| {
                !pbps_diff::intent_is_absorbed(intent, ids, RenameSource::of(intent, declared))
            });
            (
                pbps_load::render_type_with_value_renames(
                    &t.name,
                    &t.definition,
                    &pending,
                    &t.value_renames,
                    &pbps_load::SpelledDeps::new(registry, &t.depends_on.deps),
                    &t.descriptions,
                ),
                absorbed,
            )
        }
        // A text search object's `renamed_from:` is partitioned as a type's is: kept
        // while pending, stripped once the identity file holds it (DEC-2728.5). A
        // sequence carries none (#2721): a rename is recorded intent with the part
        // that adds it.
        pbps_load::LoadedFile::Search(s) => {
            let intents = s.renamed_from.iter().map(|from| Intent::RenameSearch {
                from: from.clone(),
                to: s.name.clone(),
            });
            let (pending, absorbed): (Vec<Intent>, Vec<Intent>) = intents.partition(|intent| {
                !pbps_diff::intent_is_absorbed(intent, ids, RenameSource::of(intent, declared))
            });
            (
                pbps_load::render_search(&s.name, &s.definition, &pending),
                absorbed,
            )
        }
        pbps_load::LoadedFile::Sequence(s) => (
            pbps_load::render_sequence(&s.name, &s.definition),
            Vec::new(),
        ),
        pbps_load::LoadedFile::Module(m) => (
            // A module has no one-shot annotations to absorb: it carries no
            // identity, so there is no rename intent to record (ADR-0002).
            pbps_load::render_module(
                &m.id,
                &m.module,
                &pbps_load::SpelledDeps::new(registry, &m.depends_on.deps),
                m.public_execute,
                m.revalidate_skip.as_deref(),
            ),
            Vec::new(),
        ),
        pbps_load::LoadedFile::Table(t) => canonical_table(t, ids, declared, registry),
        pbps_load::LoadedFile::Role(r) => {
            let (pending, absorbed): (Vec<Intent>, Vec<Intent>) =
                r.intents.iter().cloned().partition(|i| {
                    !pbps_diff::intent_is_absorbed(i, ids, RenameSource::of(i, declared))
                });
            (
                pbps_load::render_role(
                    &r.name,
                    &r.role,
                    &pending,
                    &pbps_load::SpelledDeps::new(registry, &r.depends_on.deps),
                ),
                absorbed,
            )
        }
    }
}

struct FmtInput {
    path: PathBuf,
    original: String,
    loaded: pbps_load::LoadedFile,
}

/// The writer receives only parsed inputs, all from the same reads used to
/// judge their names. No input failure may follow a source rewrite (DEC-1802.1).
fn stage_fmt_inputs(files: &[PathBuf]) -> Result<Vec<FmtInput>, Vec<pbps_load::LoadError>> {
    let mut staged = Vec::new();
    let mut errors = Vec::new();
    for path in files {
        match std::fs::read_to_string(path) {
            Ok(original) => match pbps_load::load_file_str(path, &original) {
                Ok(loaded) => staged.push(FmtInput {
                    path: path.clone(),
                    original,
                    loaded,
                }),
                Err(found) => errors.extend(found),
            },
            Err(source) => errors.push(pbps_load::LoadError::Io {
                path: path.clone(),
                source,
            }),
        }
    }
    if errors.is_empty() {
        Ok(staged)
    } else {
        Err(errors)
    }
}

/// The same completed-change notes belong on success and write failure. A
/// failure cannot erase the rewrites or annotations the user must review.
fn fmt_change_findings(
    changed: &[(PathBuf, Vec<Intent>)],
    check: bool,
    named: bool,
) -> Vec<output::Finding> {
    let mut findings = Vec::new();
    for (path, _) in changed {
        findings.push(if check {
            output::Finding::error("fmt.not-canonical", "not in canonical form")
                .at(path, None)
                .remedy(fmt_write::remedy(path, named))
        } else {
            output::Finding::note("fmt.rewritten", "rewritten in canonical form").at(path, None)
        });
    }
    // An absorbed annotation can also be a typo naming a source that never
    // existed. The ids file cannot distinguish them, so deletion is never silent.
    if !check {
        for (path, absorbed) in changed {
            for intent in absorbed {
                findings.push(
                    output::Finding::note(
                        "fmt.annotation-dropped",
                        format!("dropped a redundant annotation: {}", report::intent(intent)),
                    )
                    .at(path, None),
                );
            }
        }
    }
    findings
}

/// Canonicalizes every declaration file, or only those `paths` names.
///
/// This rewrites each file in full, so ordinary YAML comments are lost —
/// explanatory prose belongs in a `description` field (SPEC §4.2, "the tool owns
/// the file format").
fn cmd_fmt(
    project: &Project,
    paths: &[PathBuf],
    check: bool,
    format: OutputFormat,
) -> anyhow::Result<()> {
    let dir = project.schema_dir();
    let json = format == OutputFormat::Json;
    let files = output::or_unanswerable(
        "fmt",
        json,
        "load.io",
        pbps_load::schema_files(&dir).with_context(|| format!("cannot list `{}`", dir.display())),
    )?;

    // Stripping a redundant `renamed_from` is fmt's job, not plan's: plan writes
    // only the ids file and never the user's YAML (SPEC §6.2). Redundancy is
    // judged against the ids file, so it is read here — an annotation whose fact
    // is not absorbed yet must survive the rewrite.
    //
    // A broken identity file must not stop fmt, though. Canonicalizing YAML does
    // not depend on identity, and a conflicted ids file is precisely the moment a
    // user reaches for fmt; treating it as "nothing absorbed" keeps every
    // annotation, which is the safe direction. `validate` and `plan` still refuse
    // to run on it, so the corruption is not swallowed.
    let mut findings: Vec<output::Finding> = Vec::new();
    let ids = match read_ids(project) {
        Ok(ids) => ids,
        Err(e) => {
            findings.push(
                output::Finding::warning(
                    "identity.unreadable",
                    format!("{e:#}; every `renamed_from` will be kept until it is fixed"),
                )
                .at(project.ids_dir(), None)
                .remedy("pbps validate"),
            );
            IdsFile::default()
        }
    };

    let staged = stage_fmt_inputs(&files).map_err(|errors| {
        if json {
            let mut failed: Vec<_> = errors
                .iter()
                .map(|error| match error {
                    pbps_load::LoadError::Io { path, source } => {
                        output::Finding::error(error.id(), format!("{error}: {source}"))
                            .at(path, None)
                    }
                    pbps_load::LoadError::Yaml { .. } | pbps_load::LoadError::Semantic(_) => {
                        load_finding(error)
                    }
                })
                .collect();
            failed.append(&mut findings);
            output::unanswerable("fmt", failed);
        } else {
            eprint!("{}", output::human(&findings));
            for error in errors {
                print_load_error(error);
            }
        }
        anyhow::anyhow!("cannot format declarations with unreadable or invalid input")
    })?;

    // Which files are written. Chosen after every declaration was read, so a
    // listed file can be identified on disk; it narrows nothing above or below
    // but the write, because a file's canonical text depends on the others.
    let named = !paths.is_empty();
    let chosen: Option<std::collections::BTreeSet<&PathBuf>> = if named {
        let selected = fmt_paths::select(&files, &dir, paths).map_err(|mut refused| {
            let count = refused.len();
            if json {
                refused.append(&mut findings);
                output::unanswerable("fmt", refused);
            } else {
                eprint!("{}", output::human(&findings));
                eprint!("{}", output::human(&refused));
            }
            anyhow::anyhow!(
                "refused {count} path(s); nothing was {}",
                if check { "checked" } else { "written" }
            )
        })?;
        Some(selected.into_iter().map(|index| &files[index]).collect())
    } else {
        None
    };
    let judged = chosen
        .as_ref()
        .map_or(files.len(), std::collections::BTreeSet::len);

    // A table's, role's or type's rename source may be declared in another file (#404).
    // Use the staged declarations, never a second read with different contents.
    let declared = fmt_names(
        Schema::default(),
        staged.iter().map(|input| Cow::Borrowed(&input.loaded)),
    );
    // Spells every `depends_on:` reference, so a shorthand is written only where
    // the project's own reader reads it back. That needs the modules `declared`
    // now holds, not the partitions it lacks (see `fmt_declared`).
    let registry = pbps_model::object_ref::Registry::new(&declared);

    // Rendered whole before the first write, so the writes are all that is left
    // between a file's re-read and its replacement (#3362). Under `--check` only
    // what the report needs is kept as each file is compared: the text read and
    // the text rendered are dropped, as they were before.
    let mut rendered_files: Vec<fmt_write::Rewrite> = Vec::new();
    let mut not_canonical: Vec<(PathBuf, Vec<Intent>)> = Vec::new();
    for FmtInput {
        path,
        original,
        loaded,
    } in staged
    {
        if chosen
            .as_ref()
            .is_some_and(|chosen| !chosen.contains(&path))
        {
            continue;
        }
        let (rendered, absorbed) = canonical_file(&loaded, &ids, &declared, &registry);
        if rendered == original {
            continue;
        }
        if check {
            not_canonical.push((path, absorbed));
        } else {
            rendered_files.push(fmt_write::Rewrite {
                path,
                original,
                text: rendered,
                absorbed,
            });
        }
    }
    // The names and the identity are not read again, and the writes can be many.
    drop(registry);
    drop(declared);
    let fmt_write::Written {
        changed,
        skipped,
        failed,
    } = if check {
        fmt_write::Written {
            changed: not_canonical,
            skipped: Vec::new(),
            failed: None,
        }
    } else {
        fmt_write::write(rendered_files)
    };
    if let Some((path, error)) = failed {
        findings.extend(fmt_change_findings(&changed, false, named));
        findings.extend(fmt_write::skipped_findings(&skipped, named));
        if json {
            findings.insert(
                0,
                output::Finding::error("load.io", format!("{error:#}")).at(&path, None),
            );
            output::unanswerable("fmt", findings);
        } else {
            eprint!("{}", output::human(&findings));
            for (written, _) in &changed {
                println!("rewrote {}", written.display());
            }
        }
        return Err(error);
    }
    findings.extend(fmt_change_findings(&changed, check, named));
    // After the rewrites it sits beside, so a run that skipped a file ends on an
    // error and the exit status is not success.
    findings.extend(fmt_write::skipped_findings(&skipped, named));

    let report = output::Report::new(
        "fmt",
        findings,
        Some(FmtData {
            checked: judged,
            changed: changed.len(),
            mode: if check { "check" } else { "write" },
        }),
    );
    if format == OutputFormat::Json {
        return report.emit_json();
    }

    eprint!("{}", output::human(&report.findings));
    if changed.is_empty() && skipped.is_empty() {
        println!("All {judged} file(s) are already in canonical form.");
        return report.outcome();
    }
    if check {
        let same = if named { " with the same paths" } else { "" };
        return Err(Found::new(format!(
            "{} file(s) are not in canonical form; run `pbps fmt`{same}",
            changed.len()
        ))
        .into());
    }
    for (p, _absorbed) in &changed {
        println!("rewrote {}", p.display());
    }
    report.outcome()
}

/// What `fmt` looked at, for `--format json`.
#[derive(serde::Serialize, schemars::JsonSchema)]
pub struct FmtData {
    checked: usize,
    changed: usize,
    /// `check` or `write`. The findings mean different things in each, and a
    /// consumer must not have to infer which ran from their severity.
    mode: &'static str,
}

/// A rewrite needs the committed source shape as well as names. Keep it out of
/// name-only inference: an allow word cannot authorize replacement identities.
fn cmd_rebuild_table(
    project: &Project,
    table: &TableName,
    max_rows: u64,
    reason: &pbps_model::Reason,
) -> anyhow::Result<()> {
    engine::require_command_feature(
        db::driver_for(project.config.dialect),
        engine::CommandFeature::TableRebuild,
    )?;
    let dialect = dialect(project)?;
    if !dialect.rebuilds_tables() {
        bail!("rebuild-table is only supported for PostgreSQL");
    }
    let loaded = load(project, dialect.as_ref())?;
    let problems = declaration_problems(&loaded, dialect.as_ref());
    if !problems.is_empty() {
        bail!(
            "{}",
            problems
                .iter()
                .map(|(_, why)| why.as_str())
                .collect::<Vec<_>>()
                .join("\n")
        );
    }
    if !loaded.intents.is_empty() {
        bail!("resolve declaration identity annotations before recording a rebuild");
    }
    let ids = read_ids(project)?;
    let baseline = baseline::load(
        project,
        &baseline::Source::Git { rev: "HEAD".into() },
        dialect.as_ref(),
    )?;
    let updated = pbps_diff::rebuild::record(
        pbps_diff::Side {
            schema: &baseline.schema,
            ids: &baseline.ids,
        },
        &loaded.schema,
        &ids,
        table,
        max_rows,
        reason,
        &context(project.root())?,
        dialect.as_ref(),
    )?;
    if updated == ids {
        println!("The identity file is unchanged; this rebuild intent is already recorded.");
    } else {
        write_ids(project, &updated)?;
        println!("updated {}", project.ids_dir().display());
    }
    println!(
        "Approved a blocking rewrite and switched its identities; commit the declarations and identities, then plan against the database."
    );
    Ok(())
}

/// The offline inverse of [`cmd_rebuild_table`]: nothing is read from a
/// database, and an environment that already applied the rewrite refuses by
/// name at its next plan (DEC-2298.12).
fn cmd_withdraw_rebuild(project: &Project, table: &TableName) -> anyhow::Result<()> {
    engine::require_command_feature(
        db::driver_for(project.config.dialect),
        engine::CommandFeature::TableRebuild,
    )?;
    let ids = read_ids(project)?;
    let updated = pbps_diff::rebuild::withdraw(&ids, table)?;
    write_ids(project, &updated)?;
    println!("updated {}", project.ids_dir().display());
    println!(
        "Restored the source identities of {}. Revert its declarations to the source shape as well; \
         `git revert` of the approval commit does both.",
        table.shown()
    );
    Ok(())
}

fn refuse_plan_resolver(
    driver: pbps_db::Driver,
    project: &Project,
    resolve_with: Option<&str>,
    env: Option<&str>,
) -> Result<(), output::Finding> {
    let requested = resolve_with.is_some()
        || project.config.resolve_with.is_some()
        || env
            .and_then(|n| project.config.environments.get(n))
            .is_some_and(|e| e.resolve_with.is_some());
    if requested
        && let Some(why) =
            engine::unsupported_command_feature(driver, engine::CommandFeature::Resolver)
    {
        return Err(output::Finding::error("resolver.unsupported", why));
    }
    Ok(())
}

fn refuse_pull_flags(
    driver: pbps_db::Driver,
    data: &[String],
    partitions_external: &[String],
    extensions: &[String],
) -> anyhow::Result<()> {
    use engine::CommandFeature as F;
    for (present, feature) in [
        (!data.is_empty(), F::ManagedData),
        (!partitions_external.is_empty(), F::Partitions),
        (!extensions.is_empty(), F::Extensions),
    ] {
        if present {
            engine::require_command_feature(driver, feature)?;
        }
    }
    Ok(())
}

fn refuse_unsupported_intents(driver: pbps_db::Driver, intents: &[Intent]) -> anyhow::Result<()> {
    use engine::CommandFeature as F;
    for intent in intents {
        let feature = match intent {
            Intent::RenameColumn { .. }
            | Intent::RenameTable { .. }
            | Intent::DropColumn { .. }
            | Intent::DropTable { .. } => continue,
            Intent::RenameRole { .. } | Intent::DropRole { .. } => F::Roles,
            Intent::RenameType { .. } | Intent::DropType { .. } => F::DeclaredTypes,
            Intent::DropExtension { .. } => F::Extensions,
            Intent::RenameSearch { .. } | Intent::DropSearch { .. } => F::TextSearch,
            Intent::DropExclusion { .. } => F::ExclusionConstraints,
            Intent::MoveRows { .. } => F::Partitions,
        };
        engine::require_command_feature(driver, feature)?;
    }
    Ok(())
}

/// The expression `--using` names: its text, or standard input for `-`.
///
/// Read to the end as UTF-8 with exactly one final line ending removed -- the
/// one `echo` or a here-document adds -- and nothing else changed, because an
/// expression's inner spacing and line breaks are its author's. Blank is a usage
/// error like any other missing intent, and so is input that is not text.
fn using_expression(raw: &str, stdin: &mut impl std::io::Read) -> Result<String, String> {
    let text = if raw == "-" {
        let mut bytes = Vec::new();
        stdin
            .read_to_end(&mut bytes)
            .map_err(|e| format!("cannot read the expression from standard input: {e}"))?;
        let mut text = String::from_utf8(bytes)
            .map_err(|_| "the expression on standard input is not UTF-8".to_owned())?;
        if text.ends_with("\r\n") {
            text.truncate(text.len() - 2);
        } else if text.ends_with('\n') {
            text.pop();
        }
        text
    } else {
        raw.to_owned()
    };
    if text.trim().is_empty() {
        return Err("the conversion expression is blank".to_owned());
    }
    Ok(text)
}

/// Records a conversion. It reads the declarations and the base in git, never a
/// database: what the column was is a fact of the repository, and what it
/// becomes is the person's to say (DEC-2331.1).
fn cmd_convert(
    project: &Project,
    column: &ColumnRef,
    using: &str,
    from: Option<&str>,
) -> anyhow::Result<()> {
    let dialect = dialect(project)?;
    if !dialect.records_conversions() {
        bail!(
            "convert is only supported for PostgreSQL: `{}` has no `USING` clause for column \
             type conversions (ADR-0012 section 5)",
            dialect.name()
        );
    }
    let loaded = load(project, dialect.as_ref())?;
    let problems = declaration_problems(&loaded, dialect.as_ref());
    if !problems.is_empty() {
        bail!(
            "{}",
            problems
                .iter()
                .map(|(_, why)| why.as_str())
                .collect::<Vec<_>>()
                .join("\n")
        );
    }
    if !loaded.intents.is_empty() {
        bail!("resolve declaration identity annotations before recording a conversion");
    }
    let ids = read_ids(project)?;
    let baseline = baseline::load(
        project,
        &baseline::Source::Git { rev: "HEAD".into() },
        dialect.as_ref(),
    )?;
    let updated = pbps_diff::conversion::record(
        Side {
            schema: &baseline.schema,
            ids: &baseline.ids,
        },
        &loaded.schema,
        &ids,
        column,
        using,
        from,
        &context(project.root())?,
        dialect.as_ref(),
    )?;
    if updated == ids {
        println!("The identity file is unchanged; this conversion is already recorded.");
    } else {
        write_ids(project, &updated)?;
        println!("updated {}", project.ids_dir().display());
    }
    Ok(())
}

/// Records one exclusion constraint's retirement. The record keeps the
/// definition it retires, which only the baseline still holds once the
/// declarations have dropped it, so this resolves against the checked-in
/// baseline as `convert` and `rebuild-table` do, at the revision `--since` names
/// (DEC-2448.4).
fn cmd_drop_exclusion(project: &Project, intent: Intent, since: String) -> anyhow::Result<()> {
    refuse_unsupported_intents(
        db::driver_for(project.config.dialect),
        std::slice::from_ref(&intent),
    )?;
    let dialect = dialect(project)?;
    let loaded = load(project, dialect.as_ref())?;
    if !loaded.intents.is_empty() {
        bail!("resolve declaration identity annotations before recording an exclusion drop");
    }
    let ids = read_ids(project)?;
    let baseline = baseline::load(
        project,
        &baseline::Source::Git { rev: since },
        dialect.as_ref(),
    )?;
    match pbps_diff::resolve_with_annotations_against(
        &loaded.schema,
        &ids,
        std::slice::from_ref(&intent),
        0,
        Side {
            schema: &baseline.schema,
            ids: &baseline.ids,
        },
        &context(project.root())?,
    ) {
        Ok(res) if res.ids == ids => {
            println!("The identity file is unchanged; this retirement is already recorded.");
            Ok(())
        }
        Ok(res) => {
            write_ids(project, &res.ids)?;
            println!("updated {}", project.ids_dir().display());
            Ok(())
        }
        Err(blockers) => {
            eprintln!(
                "{}",
                report::blockers_with_intents(&blockers, std::slice::from_ref(&intent))
            );
            Err(Found::new("identity could not be resolved").into())
        }
    }
}

/// Resolves every supplied decision together; only a complete answer is written.
fn cmd_intent(project: &Project, batch: IntentBatch) -> anyhow::Result<()> {
    cmd_intent_with(project, batch, |_| Ok(()))
}

fn cmd_intent_with(
    project: &Project,
    batch: IntentBatch,
    update: impl FnOnce(&mut pbps_diff::Resolution) -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    let supplied = batch.into_vec();
    refuse_unsupported_intents(db::driver_for(project.config.dialect), &supplied)?;
    let ids = read_ids(project)?;
    // A rename the walk can carry reads and rewrites the declarations; every
    // other intent only reads them, as before.
    let (mut loaded, rewrite) = if rename_files::carries(&supplied) {
        let (loaded, rewrite) = rename_files::plan_rewrite(project, &ids, &supplied, None)?;
        if rewrite.is_stopped() {
            rewrite.show_refused();
            return Err(Found::reported().into());
        }
        (loaded, Some(rewrite))
    } else {
        (load(project, dialect(project)?.as_ref())?, None)
    };
    let annotation_count = loaded.intents.len();
    let mut intents = std::mem::take(&mut loaded.intents);
    intents.extend(supplied.iter().cloned());

    match pbps_diff::resolve_with_annotations(
        &loaded.schema,
        &ids,
        &intents,
        annotation_count,
        &context(project.root())?,
    ) {
        Ok(mut res) => {
            pbps_diff::conversion::prune(&mut res.ids, &loaded.schema, dialect(project)?.as_ref());
            update(&mut res)?;
            if res.ids == ids {
                println!(
                    "The identity file is unchanged; these intents may have taken effect already."
                );
                return Ok(());
            }
            // The identity tree is planned from the declarations as they will
            // stand, so a refusal it can make is made before anything is written.
            let tree = ids_store::plan(
                project,
                &res.ids,
                &loaded.declared_paths(&project.schema_dir())?,
            )
            .inspect_err(|_| {
                if let Some(rewrite) = &rewrite {
                    rewrite.show_refused();
                }
            })?;
            // Declarations first, identity last: a run that stops between the
            // two leaves the rename pending, and the same command finishes it.
            let report = rewrite.map(rename_files::apply_rewrite).transpose()?;
            tree.apply().map_err(|error| {
                let records = rename_files::Records::of(&supplied);
                rename_files::identity_failed(report.as_ref(), error, records)
            })?;
            if let Some(report) = &report {
                report.print_changes();
            }
            println!("updated {}", project.ids_dir().display());
            if let Some(report) = &report {
                report.print_remainder(project)?;
            }
            Ok(())
        }
        Err(blockers) => {
            eprintln!("{}", report::blockers_with_intents(&blockers, &supplied));
            if let Some(rewrite) = &rewrite {
                rewrite.show_refused();
            }
            Err(Found::new("identity could not be resolved").into())
        }
    }
}

/// Resolves identity, asking the user when there is one and a question to ask.
///
/// The prompt of SPEC §6.3 is a convenience wrapper over §6.1: what it produces
/// is exactly the intents `pbps rename` and `pbps drop` produce, resolved by the
/// same call. So a declined or impossible prompt has nothing to undo — it falls
/// through to §6.4's copy-pastable commands, which is also the behaviour with no
/// terminal at all.
///
/// # Why this loops
///
/// One blocker is not one question. A table that lost two columns and gained two
/// reaches here as a single `AmbiguousColumns` holding all four names, and
/// answering it names one pair — the other pair is still ambiguous. Asking once
/// per blocker would therefore make a two-column rename impossible to complete
/// interactively *and* throw away the answer already given, which is the worst
/// of both. So each round of answers is folded in and identity re-resolved, and
/// whatever is still ambiguous is asked again.
fn resolve_with_intent(
    project: &Project,
    loaded: &pbps_load::Loaded,
    ids: &IdsFile,
    baseline: pbps_diff::Side<'_>,
    may_prompt: bool,
    quiet: bool,
    asked: Option<&[(PathBuf, String)]>,
) -> anyhow::Result<Resolved> {
    let mut intents = loaded.intents.clone();
    let annotation_count = loaded.intents.len();
    let original = match pbps_diff::identity::resolve_with_baseline(
        &loaded.schema,
        ids,
        &intents,
        annotation_count,
        baseline,
        &context(project.root())?,
    ) {
        Ok(r) => return Ok(Resolved::Done(Box::new(r))),
        Err(b) => b,
    };
    let mut blockers = original.clone();

    if may_prompt && prompt::interactive() {
        // What the questions are asked from: the texts `plan` read them from, which every
        // answer is compared with, byte for byte, before it is written.
        let asked = asked.unwrap_or_default();
        if prompt::offers_carrying_rename(&blockers) {
            eprintln!("{}", prompt::CARRY_NOTICE);
        }
        // The copy-pastable commands are *not* printed above the prompt. They
        // are the no-TTY answer (§6.4), and offering to do the thing while
        // telling the user to go and type it is one instruction too many.
        while let Some(answers) = prompt::ask(&blockers) {
            let before = intents.len();
            intents.extend(answers);
            if intents.len() == before {
                // A round that asked and learned nothing. Nothing here produces
                // that today, but looping forever on a blocker with no choices
                // would be a hang rather than a bug report.
                break;
            }
            // Re-resolved from scratch rather than patched: the answers are
            // ordinary intents, and running them through the same call is what
            // makes the prompt a wrapper rather than a second implementation of
            // identity resolution.
            match pbps_diff::identity::resolve_with_baseline(
                &loaded.schema,
                ids,
                &intents,
                annotation_count,
                baseline,
                &context(project.root())?,
            ) {
                Ok(r) => {
                    // A rename answered here carries its names, as the command does:
                    // declarations first, identity last, and a refusal of the carry
                    // (a file that is not canonical) leaves nothing recorded, so the
                    // user is back where they started with the reason named.
                    let answered = &intents[annotation_count..];
                    match rename_files::carry_answers(project, ids, asked, answered, &r.ids, quiet)?
                    {
                        rename_files::Carry::Stale => {
                            say_answers_are_stale(quiet);
                            return Ok(Resolved::Reload);
                        }
                        rename_files::Carry::Refused => break,
                        rename_files::Carry::Recorded(report) => {
                            if quiet {
                                // Nothing is printed under `--format json`, so what
                                // is left to edit rides into the restarted plan's
                                // report instead of being lost with this one.
                                output::carry(report.into_left());
                                return Ok(Resolved::Reload);
                            }
                            report.print_changes();
                            println!("updated {}", project.ids_dir().display());
                            report.print_remainder(project)?;
                            // The plan is made from the files as they now are.
                            return Ok(Resolved::Reload);
                        }
                        rename_files::Carry::Nothing => {}
                    }
                    // Written now, so the answers survive whatever the rest of
                    // this plan does. They are the user's decisions, and losing
                    // them to a later failure would mean asking again.
                    // Silently: the caller compares against the pre-prompt
                    // mapping and prints one "updated" line, and two messages
                    // about one file would read as two files.
                    //
                    // Through the envelope like the caller's own write: this
                    // is a *second* path to the same file, reached only from
                    // an interactive session, and wrapping the caller's alone
                    // left this one escaping. `quiet` is the JSON flag under
                    // another name — the caller passes it so nothing prints
                    // above a prompt.
                    //
                    // Only for the declarations and identities the question was asked from: the
                    // carry above compared them, and `record_uncarried` does for an
                    // answer that carries nothing (a drop, a type).
                    if !rename_files::record_uncarried(project, ids, asked, &r.ids, quiet)? {
                        say_answers_are_stale(quiet);
                        return Ok(Resolved::Reload);
                    }
                    return Ok(Resolved::Done(Box::new(r)));
                }
                Err(again) => blockers = again,
            }
        }
        // Declined, or answered with something that is not an option. Falling
        // through to the no-TTY output rather than exiting quietly: the user
        // still needs the commands, and they may well have stopped because they
        // wanted to think about it somewhere other than a prompt.
        //
        // The commands printed are for the *original* blockers, not whatever is
        // left after a partial round. Nothing was recorded, so the user is back
        // where they started — and a list covering only the questions they had
        // not reached yet would silently omit the ones they had.
        eprintln!("\nNothing was recorded.");
        blockers = original;
    }
    // Silent when the caller is going to render these itself — as JSON, where a
    // prose report on stderr beside a JSON document on stdout would be two
    // descriptions of one failure.
    if !quiet {
        eprintln!("{}", report::blockers(&blockers));
    }
    Ok(Resolved::Blocked(blockers))
}

/// An answer is valid for the bytes that produced the question: when the
/// declarations differ at the moment it would be recorded, nothing is, and the plan
/// asks again from the files as they are (DEC-3325.7).
fn say_answers_are_stale(quiet: bool) {
    if !quiet {
        eprintln!(
            "The declarations changed while you were answering, so nothing was recorded. \
             Asking again from the files as they are now."
        );
    }
}

/// What came of resolving identity for a plan.
enum Resolved {
    Done(Box<pbps_diff::Resolution>),
    Blocked(Vec<pbps_diff::Blocker>),
    /// An answer rewrote declarations: the plan starts again from the files, with
    /// what the rewrite left for the user to edit.
    Reload,
}

/// What `plan` produced, for `--format json`.
///
/// The changes are counted rather than listed: the typed change set is what
/// `--out` writes, and `explain` is what renders it. Two spellings of the same
/// list, one of them abbreviated, is how a consumer comes to read the wrong one.
#[derive(serde::Serialize, schemars::JsonSchema)]
pub struct PlanData {
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    dependencies: pbps_model::dependency::PlannedDependencies,
    baseline: String,
    /// The zone a connected plan read every offset-less date/time value in,
    /// and the one its apply pins and requires (DEC-1916.1). Absent offline
    /// and on an engine with no session time zone.
    #[serde(skip_serializing_if = "Option::is_none")]
    time_zone: Option<String>,
    changes: usize,
    tables: usize,
    /// Counted apart from tables: a module change's `Change::table()` is the
    /// module's own name, so folding them together called a one-view plan
    /// "1 table" (ADR-0002).
    modules: usize,
    roles: usize,
    risks: Vec<&'static str>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    connected_checks: Vec<engine::ConnectedCheck>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    type_routines: Vec<pbps_model::TypeRoutine>,
    #[serde(skip_serializing_if = "Option::is_none")]
    type_routine_approval: Option<String>,
    /// Each step a planning rule added, with what it serves and why
    /// (DEC-1958.3). Reported, never sealed: the saved plan does not carry
    /// it. Absent when no rule added a step.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    origins: Vec<report::StepOrigin>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cost: Option<cost::CostReport>,
    /// Selected policy only, outside the saved artifact and its evidence.
    #[serde(skip_serializing_if = "Option::is_none")]
    resolver_selection: Option<pbps_config::resolver::ResolverSelection>,
    /// Why a selected resolver was not needed (DEC-1515.1). Absent when none
    /// is selected: that plan was never assessed.
    #[serde(skip_serializing_if = "Option::is_none")]
    resolver_assessment: Option<resolution::ResolverAssessment>,
    /// How the plan was rehearsed on a scratch engine, or that the rehearsal
    /// was turned off (#2379). Absent when no scratch entry was configured.
    #[serde(skip_serializing_if = "Option::is_none")]
    rehearsal: Option<explain::RehearsalDetail>,
    /// The reviewed assertions that passed against the target while planning
    /// (#2401): an observation, not re-run at apply. Absent when none was asked.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    target_assertions: Vec<pbps_model::TargetAssertion>,
}

/// What an offline `plan` was asked to do.
///
/// Grouped rather than passed one by one: the list grew past the point where a
/// call site reads as anything but a row of booleans, and `cmd_plan(.., true,
/// false, ..)` is how the wrong flag gets wired to the wrong behaviour.
struct PlanOptions<'a> {
    check: bool,
    out: Option<&'a std::path::Path>,
    sql: Option<&'a std::path::Path>,
    dev: Option<&'a str>,
    no_dev: bool,
    /// Inputs the plan's artifacts must not be written over.
    assertions: &'a [PathBuf],
    /// False when there is no terminal, when `--no-input` was given, and always
    /// under `--check` — the read-only CI check must not be able to ask a
    /// question, or a pipeline hangs on one nobody can see.
    may_prompt: bool,
    format: OutputFormat,
}

/// Guard both planning paths before anything else (the connected one in dispatch,
/// the offline one at each start of `cmd_plan`) so refusals precede identity writes
/// and connections, and are not wrapped in a second JSON envelope by the
/// connected command's operational-error handler (DEC-1800.1).
fn refuse_aliased_outputs(
    project: &Project,
    out: Option<&Path>,
    sql: Option<&Path>,
    base: Option<&Path>,
    assertions: &[PathBuf],
    json: bool,
) -> anyhow::Result<()> {
    if out.is_none() && sql.is_none() {
        return Ok(());
    }
    let distinct = |destination: &Path, protected: &Path| -> anyhow::Result<()> {
        let aliases = output::or_unanswerable_at(
            "plan",
            json,
            "plan.unwritable",
            destination,
            paths::same_file(destination, protected),
        )?;
        if aliases {
            return output::or_unanswerable_at(
                "plan",
                json,
                "flags.conflicting",
                protected,
                Err(anyhow::anyhow!(
                    "output `{}` aliases `{}`; choose a distinct artifact destination",
                    destination.display(),
                    protected.display(),
                )),
            );
        }
        Ok(())
    };
    if let (Some(out), Some(sql)) = (out, sql) {
        distinct(out, sql)?;
    }
    let mut inputs = ids_store::protected(project)?;
    // The ordinary loader owns declaration-enumeration errors and runs before
    // writes or connection. An unreadable directory must not become a clean plan.
    if let Ok(files) = pbps_load::schema_files(&project.schema_dir()) {
        inputs.extend(files);
    }
    inputs.extend(base.map(Path::to_owned));
    // Use the SQL reader's resolution, including its working-directory base.
    // Selection::prepare owns unusable inputs; keep their original paths here
    // so even an absent assertion cannot also be an artifact destination.
    inputs.extend(
        assertions
            .iter()
            .map(|path| plan_test::files::resolve(path).unwrap_or_else(|_| path.clone())),
    );
    // Replacing a key invalidates plans already sealed under it, including
    // plans for environments this invocation does not select.
    for environment in project.config.environments.values() {
        if let Some(path) = &environment.fingerprint_key_file {
            inputs.push(project.root.join(path));
        }
    }
    for profile in project.config.resolvers.values() {
        let (pbps_config::resolver::ResolverProfile::Docker { externals, .. }
        | pbps_config::resolver::ResolverProfile::Server { externals, .. }) = profile;
        if let Some(path) = externals {
            inputs.push(project.root.join(path));
        }
    }
    for destination in [out, sql].into_iter().flatten() {
        for input in &inputs {
            distinct(destination, input)?;
        }
    }
    // After the aliases, which name the exact file: nothing else the user names
    // may be written inside the identity tree either, whether or not the file
    // is there yet.
    for destination in [out, sql].into_iter().flatten() {
        output::or_unanswerable_at(
            "plan",
            json,
            "flags.conflicting",
            destination,
            ids_store::refuse_output_inside(project, destination),
        )?;
    }
    Ok(())
}

fn cmd_plan(
    project: &Project,
    source: &baseline::Source,
    opts: PlanOptions<'_>,
) -> anyhow::Result<()> {
    let PlanOptions {
        check,
        out,
        sql,
        dev,
        no_dev,
        assertions,
        may_prompt,
        format,
    } = opts;
    // Decided first. Everything below can fail, and a failure that escaped
    // before this was decided printed prose to stderr and nothing to stdout —
    // so a consumer asking for JSON got "pbps produced no output" instead of the
    // typed `load.*` findings it was owed.
    let json = format == OutputFormat::Json;

    // Here and not in dispatch: a plan that starts again after an answer reads the
    // declarations anew, and one that appeared at an artifact's path meanwhile must
    // be refused as it would have been at the start, not written over.
    let base = match source {
        baseline::Source::File(path) => Some(path.as_path()),
        baseline::Source::Git { .. } | baseline::Source::Empty => None,
    };
    refuse_aliased_outputs(project, out, sql, base, assertions, json)?;

    let (mut loaded, asked) = match load_quiet_from(project, may_prompt && prompt::interactive()) {
        Ok(l) => l,
        Err(errs) => {
            let count = errs.len();
            // Unanswerable rather than a finding: `plan`'s question is "what
            // changes", and with declarations it cannot read it did not answer
            // that. The parse errors are still the findings — the user needs
            // them either way — and the exit code is 1 in both formats, as it
            // was before this branch existed. `validate` is the command whose
            // question *is* "are these valid", and there they are a finding.
            if json {
                output::unanswerable("plan", errs.iter().map(load_finding).collect());
            } else {
                for e in errs {
                    print_load_error(e);
                }
            }
            bail!("the declarations have {count} problem(s)");
        }
    };
    // The identity file is read here for the same reason the declarations were
    // above: `?` on it escaped before serialization, so a malformed or
    // inconsistent ids file left stdout empty. Wrapping only `load` fixed half
    // of one problem.
    let ids = output::or_unanswerable_at(
        "plan",
        json,
        "identity.unreadable",
        project.ids_dir(),
        read_ids(project),
    )?;
    let dialect = output::or_unanswerable(
        "plan",
        json,
        "project.unsupported-dialect",
        dialect(project),
    )?;
    pbps_cli::with_plan_dialect!(dialect, |dialect| {
        // The declarations were loaded before the dialect was known, so the
        // routine-identity pass `load` runs comes here instead — on this side now,
        // and on the baseline inside `baseline::load`. Skipped on either side, a
        // routine written `f(int)` at the baseline and `f(integer)` now would be
        // two keys, and the plan a drop and a create of an unchanged object.
        let mut collisions = routine_ids_as_the_dialect_spells_them(
            &mut loaded.schema,
            &mut loaded.hints,
            dialect.as_ref(),
        );
        // Offline previews must refuse fixed sequence-name collisions before
        // resolving ids or writing artifacts, just as connected plans do (DEC-1898.1).
        collisions.extend(pbps_dialect::check_fixed_sequence_names(
            &loaded.schema,
            dialect.as_ref(),
        ));
        if !collisions.is_empty() {
            if json {
                output::unanswerable(
                    "plan",
                    collisions
                        .iter()
                        .map(|c| output::Finding::error("schema.name-collision", c.clone()))
                        .collect(),
                );
            } else {
                for c in &collisions {
                    eprintln!("error: {c}");
                }
            }
            bail!("the declarations have {} problem(s)", collisions.len());
        }
        // Dependencies live outside Schema, so the differ cannot reject their
        // dialect or types before this preview writes identities and artifacts.
        // Asked after the routine-identity pass, as `validate` asks them, so a
        // routine is named in the dialect's spelling here too (#3397).
        let mut problems = dependencies::problems(&loaded.dependencies, dialect.as_ref());
        problems.extend(revalidate_skip_problems(&loaded.hints, dialect.as_ref()));
        if !problems.is_empty() {
            let report = output::Report::plain(
                "plan",
                problems
                    .into_iter()
                    .map(|(id, problem)| output::Finding::error(id, problem))
                    .collect(),
            );
            if json {
                return report.emit_json();
            }
            eprint!("{}", output::human(&report.findings));
            return report.outcome();
        }

        let mut findings: Vec<output::Finding> = Vec::new();
        for notice in crate::row_security::binding_notices(&loaded.schema) {
            if !json {
                eprintln!("warning: {notice}");
            }
            findings.push(output::Finding::warning(
                "plan.policy-bindings-unchecked",
                notice,
            ));
        }
        for notice in engine::unchecked_filegroups(&loaded.schema) {
            if !json {
                eprintln!("warning: {notice}");
            }
            findings.push(output::Finding::warning("plan.filegroup-unchecked", notice));
        }

        // A `--base` that is missing, malformed or of an unsupported version is a
        // failure of the *input*, not of the plan: the command never got as far as
        // comparing anything, so it is unanswerable rather than a finding.
        let base = output::or_unanswerable(
            "plan",
            json,
            "baseline.unreadable",
            baseline::load(project, source, dialect.as_ref()),
        )?;

        // The differ's baseline below overlays what was declared on the read-back
        // (ADR-0013 §4); an exclusion's recorded retirement is judged against the
        // same text, not the engine's respelling (DEC-2448.4).
        let identity_base = base.declared.overlay(&base.schema);
        let res = match resolve_with_intent(
            project,
            &loaded,
            &ids,
            pbps_diff::Side {
                schema: &identity_base,
                ids: &base.ids,
            },
            may_prompt,
            json,
            asked.as_deref(),
        )? {
            Resolved::Done(r) => *r,
            Resolved::Reload => {
                return cmd_plan(
                    project,
                    source,
                    PlanOptions {
                        check,
                        out,
                        sql,
                        dev,
                        no_dev,
                        assertions,
                        may_prompt,
                        format,
                    },
                );
            }
            Resolved::Blocked(blockers) => {
                // A finding, not a tool failure: pbps did its job and is asking a
                // question only a human can answer (SPEC §6.1). CI must be able to
                // tell that apart from "the tool broke".
                if json {
                    let report = output::Report::new(
                        "plan",
                        report::blocker_findings(&blockers),
                        None::<PlanData>,
                    );
                    return report.emit_json();
                }
                return Err(Found::new(
                "some changes could not be decided automatically; express the intent with the commands above and retry",
            )
            .into());
            }
        };

        // A record that no longer applies goes with this write: the declared
        // type has moved on, so an environment still on the old one needs a
        // conversion for the new pair and is refused by name until it has one
        // (DEC-2331.1).
        let mut res = res;
        pbps_diff::conversion::prune(&mut res.ids, &loaded.schema, dialect.as_ref());
        // Stale is the tree not being what the mapping and the declarations say
        // (design §3.5): a changed mapping, but also a declaration that moved or
        // bytes that are not canonical when the mapping is unchanged. A plan that
        // cannot be made is refused by name, as `plan` refuses it, rather than
        // reported as stale: running `pbps plan` would not help.
        // The tree is judged first: a layout that cannot exist must be named even
        // when the mapping also changed.
        let tree_stale = output::or_unanswerable_at(
            "plan",
            json,
            "identity.unwritable",
            project.ids_dir(),
            ids_store::stale(project, &res.ids, &loaded),
        )?;
        let stale = res.ids != ids || tree_stale.is_some();
        if stale && check {
            let mut message = format!(
                "the identity file is out of date; run `pbps plan` locally and commit `{}` along with your changes",
                project.ids_dir().display()
            );
            // The one stale tree `pbps plan` does not mend where the rename was
            // made: there the files are already right and only git is behind.
            if let Some((old, new)) = tree_stale.as_ref().and_then(|w| w.case_only_move()) {
                message.push_str(&format!(
                    ". `{old}` and `{new}` differ only in case: if the rename was made on a \
                     filesystem that ignores case, git did not record it; there, run `git rm -r \
                     -q --cached \"{dir}\"` and then `git add \"{dir}\"`",
                    dir = project.ids_dir().display()
                ));
            }
            if json {
                let report = output::Report::new(
                    "plan",
                    vec![
                        output::Finding::error("identity.stale", message)
                            .at(project.ids_dir(), None)
                            .remedy("pbps plan"),
                    ],
                    None::<PlanData>,
                );
                return report.emit_json();
            }
            return Err(Found::new(message).into());
        }
        // The write itself waits for the policy gate below. `error` refuses the
        // plan "before any file is written" (ADR-0008), and the identity files are
        // files: minting a uid and then refusing left them changed for a
        // plan that does not exist, so the next run compared against identities no
        // reviewed plan ever used (DECISIONS 154).
        let ids_to_write = stale.then(|| res.ids.clone());

        // plan never rewrites the user's YAML (SPEC §6.2), so without this line
        // nothing tells the author that the annotations they had absorbed are now
        // redundant — and CI's `pbps fmt --check` fails on exactly that, with no local
        // signal that anything was left undone. Said of the identity file `fmt`
        // reads: what it holds on disk now, whatever this run ends in, and below,
        // what this run writes into it. A refused plan writes nothing.
        let absorbed = |held: &IdsFile| {
            loaded.intents.iter().any(|i| {
                pbps_diff::intent_is_absorbed(i, held, RenameSource::of(i, &loaded.schema))
            })
        };
        let absorbed_on_disk = absorbed(&ids);
        if absorbed_on_disk {
            say_redundant_annotations(json, &mut findings);
        }

        if base.is_empty_fallback {
            let mut message = format!(
                "the baseline is empty ({}). Everything will be listed as newly created, which is not a real plan against an existing database.",
                base.description
            );
            if !loaded.schema.extensions.is_empty() {
                message = format!(
                    "the baseline is empty ({}). Ordinary objects are listed as newly created; extension declarations are unverified prerequisites. This is not a real plan against an existing database.",
                    base.description
                );
            }
            if json {
                findings.push(output::Finding::warning("baseline.empty", message));
            } else {
                eprintln!("warning: {message}");
            }
        }
        if base.records_no_identities {
            let message = format!(
                "the baseline ({}) records no identity for the objects it declares, so every object is listed as newly created and a rename recorded since then is not followed.",
                base.description
            );
            let remedy = "compare with a revision that holds the identity files (`--since <rev>`), or commit them";
            if json {
                findings.push(
                    output::Finding::warning("baseline.no-identities", message).remedy(remedy),
                );
            } else {
                eprintln!("warning: {message}\n  {remedy}");
            }
        }

        // Drop ordering is computed over the *baseline's* modules, so it needs the
        // annotations that travelled with that revision. A module this revision
        // removes declares no `depends_on:` any more, and the edge it recorded is
        // one the identifier scan could not find — so without this the drops fall
        // back to name order and can remove a dependency before its dependent.
        // Only a removed module's: a module still declared owns its current
        // `depends_on:`, and one that dropped an edge has dropped it. Carried
        // across, the old edge beside a reversed new one made a cycle the
        // declarations do not hold, which is refused (#2083 review). `plan --db`
        // carries the snapshot's the same way.
        let mut hints = loaded.hints.clone();
        hints
            .annotations
            .record(base.hints.annotations.declared.clone());

        // A snapshot baseline is a read-back, and the engine respells what it
        // stores; where the snapshot recorded what was declared, that is what the
        // declarations are compared against (ADR-0013 §4). A git baseline records
        // nothing and the overlay leaves it as it is.
        hints.record_row_defaults(&base.schema);
        let mut base_schema = base.declared.overlay(&base.schema);
        let mut base_ids = (*base.ids).clone();
        if base.is_empty_fallback {
            // With no historical model this is an authoring preview, not a
            // request to install packages. Connected commands must verify the
            // exact prerequisites before recording them (DEC-2447.2).
            let (prerequisites, prerequisite_ids) = pbps_diff::bootstrap_base(Side {
                schema: &loaded.schema,
                ids: &res.ids,
            });
            base_schema.extensions = prerequisites.extensions;
            base_ids.extensions = prerequisite_ids.extensions;
        }
        let base_ids = base_ids.validated()?;
        // A snapshot is a read, which knows the sequence names it leaves out; a
        // git baseline is declarations, which do not (#1631).
        if let baseline::Source::File(_) = source {
            pbps_dialect::name_read_sequences(&mut base_schema, dialect.as_ref());
        }
        let cs = pbps_diff::diff(
            Side {
                schema: &base_schema,
                ids: &base_ids,
            },
            Side {
                schema: &loaded.schema,
                ids: &res.ids,
            },
            dialect.as_ref(),
            &hints,
        )
        .map_err(|errors| report_unexpressible(json, errors, std::mem::take(&mut findings)))?;

        // A type change the engine refuses without a conversion: asked of a
        // person when there is one to ask, and named with the command to run
        // when there is not. Recorded, then planned again from the files, so
        // the plan is the one the record produces and not a patched copy.
        let needed = pbps_diff::conversion::needed(&cs.changes().changes, dialect.as_ref());
        if !needed.is_empty() {
            if may_prompt && prompt::interactive() {
                let ctx = context(project.root())?;
                if let Some(answers) = prompt::ask_conversions(&needed) {
                    let mut next = res.ids.clone();
                    for (need, using) in &answers {
                        pbps_diff::conversion::answer(
                            &mut next,
                            need,
                            using,
                            &ctx,
                            dialect.as_ref(),
                        )?;
                    }
                    output::or_unanswerable(
                        "plan",
                        json,
                        "identity.unwritable",
                        write_ids(project, &next),
                    )?;
                    println!("updated {}", project.ids_dir().display());
                    return cmd_plan(
                        project,
                        source,
                        PlanOptions {
                            check,
                            out,
                            sql,
                            dev,
                            no_dev,
                            assertions,
                            may_prompt,
                            format,
                        },
                    );
                }
                eprintln!("\nNothing was recorded.");
            }
            let findings: Vec<output::Finding> = needed
                .iter()
                .map(|need| {
                    let command = format!("pbps convert {} --using -", need.column.shown());
                    output::Finding::error(
                        "plan.conversion-required",
                        format!(
                            "{} changes from `{}` to `{}`, which the engine cannot convert by \
                             itself, and no conversion is recorded for it. Record the expression \
                             that makes the new value from the old one (it is read from standard \
                             input, so it needs no shell quoting), then plan again",
                            need.column.shown(),
                            pbps_model::escape::Escaped(&need.from),
                            pbps_model::escape::Escaped(&need.to),
                        ),
                    )
                    .remedy(command)
                })
                .collect();
            if json {
                return output::Report::new("plan", findings, None::<PlanData>).emit_json();
            }
            eprint!("{}", output::human(&findings));
            return Err(Found::new(
                "a type change needs a recorded conversion; record it with the command above and retry",
            )
            .into());
        }

        // The order `plan --db` would give these declarations with no catalog to
        // read (#1598): what a new table calls goes ahead of it. The passes that
        // need the target's catalog stay `plan --db`'s, and are named when they
        // matter. A refusal is the one `plan --db` gives, before any file is
        // written.
        let scheduled = output::or_unanswerable(
            "plan",
            json,
            "plan.unorderable",
            dependents::schedule::schedule(
                finish::standalone(cs),
                &dependents::schedule::Declarations {
                    schema: &loaded.schema,
                    sources: dependents::Sources {
                        before: Side {
                            schema: &base_schema,
                            ids: &base_ids,
                        },
                        after: &res.ids,
                    },
                    annotations: &hints.annotations,
                },
                &dependents::schedule::Facts::default(),
                dialect.as_ref(),
            )
            .map_err(anyhow::Error::from),
        )?;
        let skipped = scheduled.skipped;
        let mut cs = scheduled.changes;
        findings.extend(deploy::type_replacement_warnings(
            &base_ids,
            &res.ids,
            cs.changes(),
            json,
        ));

        // The plan rules (ADR-0008): attached to the changes they are about, so
        // the plan file carries them to `explain`, and reported here at the
        // severity the project chose. An `error` refuses to produce the plan —
        // nothing below writes a file for it — and never reaches `apply`.
        let policy = attach_policy_findings(
            &mut cs,
            project,
            dialect.as_ref(),
            false,
            Side {
                schema: &base_schema,
                ids: &base_ids,
            },
            Side {
                schema: &loaded.schema,
                ids: &res.ids,
            },
            base.git_sha.as_ref(),
        );
        let refused = policy.iter().any(|f| f.severity == output::Severity::Error);
        let policy_from = findings.len();
        findings.extend(policy);
        let finished = offline_order_outcome(
            json,
            finish::offline(
                cs,
                finish::Inputs {
                    before: Side {
                        schema: &base_schema,
                        ids: &base_ids,
                    },
                    after: Side {
                        schema: &loaded.schema,
                        ids: &res.ids,
                    },
                    modules: &hints.annotations.modules(&loaded.schema),
                },
                dialect.as_ref(),
            ),
        )?;
        let cs = finished.changes();

        // Asked here and in `plan --db`, of the list as it will run: the passes
        // above add steps the differ's list does not hold (DEC-3439.1).
        let refused_deletes = pbps_diff::refuse_deletes_beside_reference_changes(
            Side {
                schema: &base_schema,
                ids: &base_ids,
            },
            Side {
                schema: &loaded.schema,
                ids: &res.ids,
            },
            &cs.changes,
            // No target, so names are compared as written.
            &[],
            &report::describe_planned,
        );
        if !refused_deletes.is_empty() {
            // The rest were printed as they were found. The policy's findings
            // and what the preview could not read are rendered with the plan,
            // which a refused delete never reaches.
            if json {
                findings.extend(skipped_notes(&skipped));
            } else {
                eprint!("{}", output::human(&findings[policy_from..]));
                for skip in &skipped {
                    eprintln!("  {skip}");
                }
            }
            return Err(report_unexpressible(json, refused_deletes, findings).into());
        }

        // Now that the plan is known to be one this project allows. The identity
        // file is the artifact `plan` exists to maintain — it is what the MR
        // reviews and what every later comparison matches by uid — so failing to
        // write it is as much a failure of the command as failing to write
        // `--out`.
        if let Some(minted) = ids_to_write.filter(|_| !refused) {
            output::or_unanswerable(
                "plan",
                json,
                "identity.unwritable",
                write_ids(project, &minted),
            )?;
            if !json {
                println!("updated {}", project.ids_dir().display());
            }
            if !absorbed_on_disk && absorbed(&minted) {
                say_redundant_annotations(json, &mut findings);
            }
        }

        if !json {
            println!("Baseline: {}", base.description);
            let revision = match source {
                baseline::Source::Git { rev } => {
                    base.git_sha.as_ref().map(|sha| (rev.as_str(), sha.raw()))
                }
                baseline::Source::File(_) | baseline::Source::Empty => None,
            };
            print!(
                "{}",
                report::offline_plan(
                    cs,
                    &pbps_model::plan_names::PlanNames::of(&cs.changes, &res.ids)?,
                    revision,
                    &base.description,
                )
            );
            // What the target's catalog would add to the order, and an offline
            // plan cannot: who a dropped role is taken from, what depends on a
            // dropped module. Saying so keeps "none listed" from reading as
            // "none".
            for skip in &skipped {
                println!("\n  {skip}");
            }
        }
        // And in JSON, as a note a consumer can key on: the same evidence in both
        // reports (SPEC §9.8), so a preview's silence about a catalog fact is
        // never read as "nothing there".
        if json {
            findings.extend(skipped_notes(&skipped));
        }

        // ADR-0003 decision 3: whether ONLINE exists is an edition question, and an
        // offline plan has no edition to ask. Saying so is the honest form of a
        // preview — the alternative is a plan.sql that reads as verified and turns
        // out to be Enterprise-only at the deployment gate. Only where the engine
        // has that question (#1614).
        let online_unverified = crate::engine::online_depends_on_the_edition(
            crate::db::driver_for(project.config.dialect),
        ) && cs.changes.iter().any(|c| c.strategy.online);
        if online_unverified && json {
            findings.push(output::Finding::note(
            "strategy.online-unverified",
            "`strategy: online` is emitted unverified: online index operations are Enterprise-only, \
             and only `pbps plan --db` can read the target's edition",
        ));
        }
        if online_unverified && !json {
            println!(
                "\n  `strategy: online` is emitted here unverified: online index operations are \n  \
             Enterprise-only, and only `pbps plan --db` can read the target's edition."
            );
        }

        if refused {
            if json {
                let report = output::Report::new("plan", findings, None::<PlanData>);
                return report.emit_json();
            }
            return Err(Found::new(
                "a policy set to `error` refuses this plan; fix the declarations, or suppress the \
             rule in pbps.yml with a reason",
            )
            .into());
        }

        // A table rebuild is made of what only the database holds, so a preview
        // could neither be rendered nor applied. Said after the identity file
        // is written, which the plan against the database reads.
        let unplanned = pbps_diff::unplanned_rebuilds(
            Side {
                schema: &base_schema,
                ids: &base_ids,
            },
            Side {
                schema: &loaded.schema,
                ids: &res.ids,
            },
            dialect.as_ref(),
            &cs.changes,
        );
        if !unplanned.is_empty() {
            let message = format!(
                "a table rebuild is planned only against a database, and this plan needs one of \
                 {}: run `pbps plan --db` (or `--env`)",
                unplanned
                    .iter()
                    .map(|(table, change)| format!("`{}` ({change})", table.shown()))
                    .collect::<Vec<_>>()
                    .join(", ")
            );
            if json {
                findings.push(output::Finding::error("plan.rebuild-offline", message));
                let report = output::Report::new("plan", findings, None::<PlanData>);
                return report.emit_json();
            }
            return Err(Found::new(message).into());
        }

        let ordered = finished.ordered(pbps_model::PlanMode::Transactional, dialect.as_ref());
        let cs = ordered.changes();

        let dependencies = pbps_model::dependency::unexamined(&loaded.dependencies);
        if !json {
            print!("{}", crate::dependencies::render(&dependencies));
        }

        if let Some(path) = out {
            // Written as a `SavedPlan` marked `Preview`, not as a bare change set:
            // §7.3's "a plan computed offline is never accepted by apply" has to be
            // a property of the artifact. A file that merely lacked a checksum
            // would invite someone to add one.
            let mut plan = pbps_model::SavedPlan::new(
                pbps_model::PlanOrigin::Preview,
                dialect.name(),
                now(),
                pbps_model::PlanBaseline {
                    time_zone: None,
                    description: base.description.as_str().into(),
                    checksum: pbps_model::state_checksum(&base.schema, &base.ids),
                    database_collation: None,
                },
                cs.clone(),
                res.ids.clone(),
            );
            plan.object_deps = loaded
                .hints
                .annotations
                .wire()
                .map_err(anyhow::Error::msg)?;
            plan.dependencies = dependencies.clone();
            plan.trusted_roles = project.config.trusted_roles.clone();
            plan.git_sha = db::git_sha(project.root());
            let plan = pbps_diff::order::seal(ordered.clone(), plan)?;
            // The artifact is the deliverable, so failing to write it is a failure
            // of the whole command — but it is still the *command* that could not
            // finish, not a finding about the declarations. A read-only or missing
            // parent directory is the ordinary way this happens in CI.
            output::or_unanswerable("plan", json, "plan.unwritable", write_plan(path, &plan))?;
            if !json {
                println!(
                    "\nwrote {} (a preview; `apply` will refuse it)",
                    path.display()
                );
            }
        }

        // A package this plan would install has no scratch to read its members
        // from here, so no manifest to pin. The preview above shows the create
        // (and `--out` marks it unapplyable), so that a first plan can still
        // mint the identity; a script or a dev rehearsal of it would run the
        // package's install script unvetted, so each refuses by name, and
        // `plan --db` plans it (DEC-2447.6).
        let unsealed = || -> anyhow::Result<()> {
            match deploy::created_extensions(cs).next() {
                Some(name) => bail!(
                    "{}",
                    pbps_diff::DiffError::ExtensionCreateNeedsDatabase { name: name.clone() }
                ),
                None => Ok(()),
            }
        };
        if sql.is_some() {
            output::or_unanswerable("plan", json, "plan.unrenderable", unsealed())?;
        }
        if let Some(path) = sql {
            // Rendering can fail for the same reason `explain` can — a typed change
            // the emitter refuses — and writing for the same reason `--out` can.
            // Both leave the command unable to produce what it was asked for.
            let script = output::or_unanswerable(
                "plan",
                json,
                "plan.unwritable",
                render_sql(&ordered, &dialect, &base.description),
            )?;
            output::or_unanswerable(
                "plan",
                json,
                "plan.unwritable",
                std::fs::write(path, script)
                    .with_context(|| format!("cannot write `{}`", path.display())),
            )?;
            if !json {
                println!("wrote {}", path.display());
            }
        }

        // The dev database is optional and is asked last: everything above is what
        // a plan produces with no engine in the room, and it must be identical
        // whether or not one is available (SPEC §9.3).
        // `--check --dev` is refused at the flag site, through the envelope. The
        // `dev:` block in pbps.yml is a different question and has to be *skipped*
        // rather than refused, or a project that configures one could never run
        // `plan --check` at all. Either way --check must not start a container or
        // open a connection: it is the read-only file check CI runs.
        // A rehearsal that could not be *set up* — no docker, a dev database that
        // does not answer — is unanswerable, distinct from one that ran and found
        // the plan does not converge (a finding, below). Confusing the two would
        // tell CI the plan is wrong when the rehearsal never happened.
        // The files written above stay written; a rehearsal that does not pass
        // names them as unverified (DEC-1920.1).
        let written: Vec<&std::path::Path> = out.iter().chain(sql.iter()).copied().collect();
        let dev_spec = if check || no_dev {
            None
        } else {
            dev::unverified_on_failure(
                json,
                &written,
                "rehearsal.unavailable",
                dev::spec(project, dev),
            )?
        };
        if let Some(spec) = dev_spec {
            // The two refusals below also stop the rehearsal after `--out` was
            // written, so they name the file like any other (DEC-1920.1).
            dev::unverified_on_failure(json, &written, "plan.unrenderable", unsealed())?;
            // Rendered first, and wrapped in its own right. As an argument it was
            // evaluated *before* the wrapper was entered, so an emitter refusal
            // here escaped exactly the envelope the call around it was added to
            // guarantee. A `?` inside an argument list is invisible at a glance,
            // which is why this is a separate statement now.
            let statements = dev::unverified_on_failure(
                json,
                &written,
                "plan.unrenderable",
                statements(&ordered, &dialect),
            )?;
            let rehearsal = dev::unverified_on_failure(
                json,
                &written,
                "rehearsal.unavailable",
                dev::rehearse(
                    &spec,
                    if base.is_empty_fallback {
                        &base_schema
                    } else {
                        &base.schema
                    },
                    &base_ids,
                    &base.hints,
                    &loaded.schema,
                    &res.ids,
                    &statements,
                    &dialect,
                    &loaded.hints,
                ),
            )?;
            // Run in both formats. Skipping it in JSON mode made an output-format
            // choice silently disable a validation the project had asked for — a
            // plan that does not converge would have come back `result: "ok"`.
            if json {
                findings.push(output::Finding::note(
                    "rehearsal.separation",
                    "Separation from production is operator-vouched.",
                ));
                if rehearsal.externals_staged {
                    findings.push(output::Finding::note("rehearsal.externals", "Externals were staged before the baseline and not compared with any target."));
                }
                for d in &rehearsal.structural {
                    findings.push(output::Finding::error(
                        "rehearsal.does-not-converge",
                        format!("after applying the plan, the database still differs: {d}"),
                    ));
                }
                for d in &rehearsal.spelling {
                    findings.push(
                    output::Finding::warning(
                        "rehearsal.spelling",
                        format!(
                            "the engine stores this differently, costing one rebuilt constraint \
                             per apply until the declaration is written in its stored form: {d}"
                        ),
                    )
                    .remedy("rewrite the declaration in the form shown"),
                );
                }
                if !rehearsal.converged() {
                    findings.extend(dev::output_unverified(&written));
                }
            } else {
                print!("{}", report::rehearsal(&rehearsal));
                if !rehearsal.converged() {
                    return Err(Found::new(dev::with_unverified_lines(
                        "the plan does not converge on the declarations (SPEC §11.5 invariant 3); the \
                         differences above are what would be left behind",
                        &written,
                    ))
                    .into());
                }
            }
        }

        if json {
            let names = pbps_model::plan_names::PlanNames::of(&cs.changes, &res.ids)?;
            let (tables, modules) = report::touched(&names);
            // What a dev rehearsal's scratch acquisition found left by runs
            // killed earlier (#2410).
            let findings = findings
                .into_iter()
                .chain(deploy::recovery_findings())
                .collect();
            let report = output::Report::new(
                "plan",
                findings,
                Some(PlanData {
                    dependencies,
                    baseline: base.description.clone(),
                    time_zone: None,
                    changes: cs.changes.len(),
                    tables,
                    modules,
                    roles: report::touched_roles(&names),
                    risks: cs.risks().iter().map(|r| r.as_str()).collect(),
                    connected_checks: Vec::new(),
                    type_routines: Vec::new(),
                    type_routine_approval: None,
                    origins: report::origins(cs),
                    cost: None,
                    resolver_selection: None,
                    resolver_assessment: None,
                    rehearsal: None,
                    target_assertions: Vec::new(),
                }),
            );
            // A non-converging rehearsal is an error finding, so `outcome` exits 2
            // here exactly as `Found` does in the human path.
            return report.emit_json();
        }
        Ok(())
    })
}

/// Writes a plan file. A trailing newline, so it never shows
/// "\ No newline at end of file" when a reviewer diffs two of them.
fn write_plan(
    path: &std::path::Path,
    plan: &impl pbps_diff::order::ArtifactView,
) -> anyhow::Result<()> {
    std::fs::write(path, rendered_plan(plan)?)
        .with_context(|| format!("cannot write `{}`", path.display()))
}

/// A plan file's contents, as [`write_plan`] writes them.
fn rendered_plan(plan: &(impl pbps_diff::order::ArtifactView + ?Sized)) -> anyhow::Result<String> {
    Ok(format!("{}\n", serde_json::to_string_pretty(plan.wire())?))
}

/// Renders the change set as one SQL script.
///
/// An offline plan is a preview (SPEC §7.3): the header says so, so a script
/// that escapes into a chat or a ticket still carries its own warning label.
fn render_sql<D: emission::Engine>(
    cs: &(dyn pbps_diff::order::PlanView<D> + 'static),
    dialect: &D,
    baseline: &str,
) -> anyhow::Result<String> {
    // An offline plan is never staged: `--staged` needs a target.
    let statements = statements(cs, dialect)?;
    // No target to ask: UTC, as before, until #1918 gives a preview the
    // declared zone or a refusal (DEC-1916.1).
    sql_script(
        &statements,
        baseline,
        &pbps_model::SessionZone::offline_utc(),
    )
}

/// [`render_sql`]'s text for statements already emitted, pinned to `zone`.
///
/// Apart so a command that learns the zone only once it connects — a
/// bootstrap with a target — emits early, where an emitter's refusal still
/// stops it, and renders once the zone is known (DEC-1916.1).
pub(crate) fn sql_script(
    statements: &impl emission::Script,
    baseline: &str,
    zone: &pbps_model::SessionZone,
) -> anyhow::Result<String> {
    Ok(format!(
        "-- Generated by pbps against baseline: {baseline}\n-- A preview, not an applyable plan. Never hand-edit this file.\n\n{}",
        statements.render(zone)?
    ))
}

/// Emits every change of a plan, in plan order.
///
/// The whole plan is emitted before anything runs. A change the dialect cannot
/// express must stop the apply at statement zero, not halfway through — which is
/// the same reason `plan` renders the SQL rather than the executor doing it one
/// change at a time.
pub(crate) fn statements<D: emission::Engine>(
    plan: &(dyn pbps_diff::order::PlanView<D> + 'static),
    dialect: &D,
) -> anyhow::Result<emission::LoweredPlan> {
    dialect
        .lower(plan)
        .map_err(|error| anyhow::anyhow!("cannot render a change as SQL: {error}"))
}

/// Prepare a plan's statement-count emission once. Staged resume checks keep
/// this function across positions, so engine context is not rebuilt per row.
pub(crate) fn emitter<'a, D: emission::Engine>(
    dialect: &'a D,
    plan: &'a (dyn pbps_diff::order::PlanView<D> + 'static),
    mode: pbps_model::PlanMode,
) -> impl Fn(usize) -> anyhow::Result<Vec<pbps_dialect::Statement>> + 'a {
    let emit = pbps_dialect::PlanDialect::prepare_emission(dialect, plan, mode);
    move |position| {
        emit(position).map_err(|e| anyhow::anyhow!("cannot render a change as SQL: {e}"))
    }
}

/// Validates the parts of a saved artifact that must not be trusted merely
/// because they deserialize.
///
/// Risks are redundant on purpose: they make the reviewed file readable, while
/// the typed change remains the authority. Re-deriving them here prevents an
/// edited `risks: []` from turning a DROP into an ungated operation. Type-change
/// risk needs dialect knowledge, exactly as it did when the differ produced the
/// plan.
#[cfg(test)]
pub(crate) fn validate_saved_plan(
    plan: &pbps_model::SavedPlan,
    dialect: &dyn Dialect,
) -> anyhow::Result<()> {
    pbps_diff::order::validate_saved_plan(plan, dialect).map_err(anyhow::Error::from)
}

/// Validate only new explicit attribution; legacy local fallback stays intact.
/// `Reason` supplies the nonblank invariant without changing persisted history
/// or trimming meaningful operator text (DEC-2330.1).
fn operator_override(
    value: Result<String, std::env::VarError>,
) -> anyhow::Result<Option<pbps_model::Reason>> {
    match value {
        Ok(value) => pbps_model::Reason::new(value).map(Some).map_err(|_| {
            Found::new("error: PBPS_OPERATOR must not be empty or whitespace-only").into()
        }),
        Err(std::env::VarError::NotPresent) => Ok(None),
        Err(std::env::VarError::NotUnicode(_)) => {
            Err(Found::new("error: PBPS_OPERATOR must contain valid Unicode text").into())
        }
    }
}

/// Explicit CI attribution, otherwise git's `user.name`, then `$USER`, whole.
///
/// Not bounded here: a tombstone carries it into the identity file, which has
/// no column to fit, and each engine's ledger cuts it to its own column in its
/// own unit when it records (#1205).
fn operator(root: &std::path::Path) -> anyhow::Result<String> {
    if let Some(operator) = operator_override(std::env::var("PBPS_OPERATOR"))? {
        return Ok(operator.as_ref().to_owned());
    }
    Ok(std::process::Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["config", "user.name"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .filter(|s| !s.is_empty())
        .or_else(|| std::env::var("USER").ok())
        .unwrap_or_else(|| "unknown".to_owned()))
}

/// One value of `apply --allow`: a risk class, or nothing (#1203).
///
/// Empty is accepted so a printed resume command has one shape for every plan:
/// `status` and `doctor` cannot know a checkpoint's classes and print
/// `--allow "<approved-risk-classes>"`, and a plan with none fills that with
/// nothing. An empty value approves no class, so it widens nothing; an
/// unknown name is still refused.
#[derive(Debug, Clone)]
struct AllowedRisk(Option<pbps_model::RiskClass>);

impl std::str::FromStr for AllowedRisk {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        if s.is_empty() {
            return Ok(Self(None));
        }
        s.parse().map(|class| Self(Some(class)))
    }
}

/// This machine's name, for the lock row (#1188); `None` when none can be read.
///
/// The environment where a shell or Windows sets it, else the kernel's own
/// answer. On every Unix that is `uname`: macOS has no `/proc` and no
/// `/etc/hostname`, and its shells export no `HOSTNAME`, so reading files left
/// every lock taken from a Mac without a host (#3418). A missing name is left
/// out of the row rather than guessed.
fn host_name() -> Option<String> {
    host_name_from(|key| std::env::var(key).ok(), kernel_host_name)
}

fn host_name_from(
    read: impl Fn(&str) -> Option<String>,
    kernel: impl FnOnce() -> Option<String>,
) -> Option<String> {
    let usable = |name: String| Some(name.trim().to_owned()).filter(|name| !name.is_empty());
    ["HOSTNAME", "COMPUTERNAME"]
        .into_iter()
        .find_map(|key| read(key).and_then(usable))
        .or_else(|| kernel().and_then(usable))
}

#[cfg(unix)]
fn kernel_host_name() -> Option<String> {
    rustix::system::uname()
        .nodename()
        .to_str()
        .ok()
        .map(str::to_owned)
}

/// Windows names the machine in `COMPUTERNAME`, which is read first.
#[cfg(not(unix))]
fn kernel_host_name() -> Option<String> {
    None
}

/// The CI job this process runs in, for the lock row (#1188): the identifier
/// each system's own UI searches by. `None` outside the systems named here.
fn ci_job() -> Option<String> {
    ci_job_from(|key| std::env::var(key).ok())
}

fn ci_job_from(read: impl Fn(&str) -> Option<String>) -> Option<String> {
    let var = |key| read(key).filter(|v: &String| !v.is_empty());
    if let Some(run) = var("GITHUB_RUN_ID") {
        return Some(match var("GITHUB_RUN_ATTEMPT") {
            Some(attempt) => format!("GitHub Actions run {run} attempt {attempt}"),
            None => format!("GitHub Actions run {run}"),
        });
    }
    if let Some(job) = var("CI_JOB_ID") {
        return Some(format!("GitLab job {job}"));
    }
    var("BUILD_TAG").map(|tag| format!("Jenkins {tag}"))
}

/// Today's date in UTC, as `YYYY-MM-DD`.
///
/// No date library is pulled in: this is the only thing needed from one, and this
/// tool gets audited, where a shorter dependency tree is worth more. The
/// algorithm is Howard Hinnant's civil_from_days.
fn today() -> String {
    let (y, m, d) = civil_from_days(unix_seconds().div_euclid(86_400));
    format!("{y:04}-{m:02}-{d:02}")
}

/// Now in UTC, as `YYYY-MM-DDTHH:MM:SSZ`.
///
/// Used to stamp plans and drift reports — always by the *client's* clock,
/// which is why the ledger's `applied_at` is set by the server instead: two CI
/// runners disagreeing about the time would make an environment's history
/// unorderable, and only the server has one clock for everyone.
fn now() -> String {
    let secs = unix_seconds();
    let (y, m, d) = civil_from_days(secs.div_euclid(86_400));
    let rem = secs.rem_euclid(86_400);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

pub(crate) fn unix_seconds() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

// Existing byte oracles keep raw snapshots as their expected/observed data.
// Every actual transformation still goes through the real non-executable
// input and stage APIs; this helper cannot construct an OrderedPlan.
#[cfg(test)]
pub(crate) fn test_planning<T>(
    snapshot: &mut pbps_model::ChangeSet,
    stage: impl FnOnce(&mut pbps_diff::order::PlanningPlan) -> T,
) -> T {
    let mut plan = pbps_diff::order::propose(snapshot.clone());
    let result = stage(&mut plan);
    *snapshot = plan.changes().clone();
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Where the one text value of the declared table's one reference row lives.
    fn row_text(file: &pbps_load::LoadedFile) -> *const u8 {
        let pbps_load::LoadedFile::Table(t) = file else {
            panic!("a table file");
        };
        let rows = &t.table.data.as_ref().expect("reference rows").rows;
        match rows.values().next().and_then(|row| row.0.values().next()) {
            Some(pbps_model::Value::Text(text)) => text.as_ptr(),
            other => panic!("a text value, not {other:?}"),
        }
    }

    /// `partitions extend` reads each file, takes its names and drops it: it must
    /// not hold a second copy of a large definition, so an owned file is moved into
    /// the names. A file the caller keeps is cloned, as `fmt` and `rename` need.
    #[test]
    fn fmt_names_moves_an_owned_file_and_clones_one_the_caller_keeps() {
        let text = "table: app.t\ncolumns:\n  id: {type: int, nullable: false}\n  label: {type: text}\n\
                    primary_key: [id]\ndata:\n  mode: ensure\n  rows:\n    a: {label: kept}\n";
        let file = pbps_load::load_file_str(Path::new("t.yml"), text).unwrap();
        let name: TableName = "app.t".parse().unwrap();
        let held = row_text(&file);

        let kept = fmt_names(Schema::default(), [Cow::Borrowed(&file)]);
        assert_ne!(held, schema_text(&kept, &name), "a retained file is cloned");
        assert_eq!(held, row_text(&file), "and still holds its own");

        let moved = fmt_names(Schema::default(), [Cow::Owned(file)]);
        assert_eq!(held, schema_text(&moved, &name), "an owned file is moved");
        // Negative: a file of no name to keep leaves the schema empty either way.
        let dependency = pbps_load::load_file_str(
            Path::new("d.yml"),
            "dependency: otherdb.dbo.t\nkind: table\ncolumns:\n  id: {type: int}\n",
        )
        .unwrap();
        assert_eq!(
            fmt_names(Schema::default(), [Cow::Owned(dependency)]),
            Schema::default()
        );
    }

    fn schema_text(schema: &Schema, name: &TableName) -> *const u8 {
        let rows = &schema.tables[name].data.as_ref().unwrap().rows;
        match rows.values().next().and_then(|row| row.0.values().next()) {
            Some(pbps_model::Value::Text(text)) => text.as_ptr(),
            other => panic!("a text value, not {other:?}"),
        }
    }

    #[test]
    fn cli_worker_has_stack_headroom_from_a_one_mib_caller() {
        const CHILD: &str = "PBPS_TEST_CLI_STACK_2571";
        if let Ok(mode) = std::env::var(CHILD) {
            // Only the isolated child can overflow; leave the parent suite's
            // core policy and stack defaults alone.
            #[cfg(unix)]
            rustix::process::setrlimit(
                rustix::process::Resource::Core,
                rustix::process::Rlimit {
                    current: Some(0),
                    maximum: Some(0),
                },
            )
            .unwrap();
            std::thread::Builder::new()
                .stack_size(1024 * 1024)
                .spawn(move || {
                    if mode == "sized" {
                        run_on_cli_thread(|| {
                            assert_eq!(std::thread::current().name(), Some("pbps-cli"));
                            stack_headroom_probe();
                            Ok(())
                        })
                        .unwrap();
                    } else {
                        assert_eq!(mode, "small");
                        stack_headroom_probe();
                    }
                })
                .unwrap()
                .join()
                .unwrap();
            return;
        }
        for (mode, success) in [("sized", true), ("small", false)] {
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "tests::cli_worker_has_stack_headroom_from_a_one_mib_caller",
                    "--nocapture",
                ])
                .env(CHILD, mode)
                .output()
                .unwrap();
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert_eq!(output.status.success(), success, "{mode}: {stderr}");
            if !success {
                assert!(stderr.contains("overflowed its stack"), "{stderr}");
            }
        }
    }

    // Pin stack headroom rather than a platform-specific clap overflow
    // threshold: codegen can move that threshold on unrelated changes.
    #[inline(never)]
    fn stack_headroom_probe() {
        let mut bytes = [0_u8; 2 * 1024 * 1024];
        std::hint::black_box(&mut bytes);
    }

    #[test]
    fn cli_worker_preserves_findings_errors_and_panic_payloads() {
        for error in [
            anyhow::Error::new(Found::new("a finding")),
            anyhow::anyhow!("a failure"),
        ] {
            let message = error.to_string();
            let finding = error.is::<Found>();
            let returned = run_on_cli_thread(move || Err(error)).unwrap_err();
            assert_eq!(returned.to_string(), message);
            assert_eq!(returned.is::<Found>(), finding);
        }
        let panic =
            std::panic::catch_unwind(|| run_on_cli_thread(|| std::panic::panic_any(2571_usize)))
                .unwrap_err();
        assert_eq!(*panic.downcast::<usize>().unwrap(), 2571);
    }

    #[test]
    fn identity_writes_refuse_invalid_mappings_before_touching_the_tree() {
        let stage = adopt::Stage::new("invalid-identity-write").unwrap();
        let config = stage.path().join("pbps.yml");
        std::fs::write(&config, "dialect: postgres\nids_dir: nested/ids\n").unwrap();
        let project = Project::load(&config).unwrap();
        let mut invalid = IdsFile::default();
        invalid
            .tables
            .insert("t_aaaaaa".parse().unwrap(), "app.t".parse().unwrap());
        invalid
            .tables
            .insert("t_bbbbbb".parse().unwrap(), "app.t".parse().unwrap());
        assert!(
            write_ids(&project, &invalid)
                .unwrap_err()
                .to_string()
                .contains("inconsistent")
        );
        assert!(!project.ids_dir().exists());
        std::fs::create_dir(project.schema_dir()).unwrap();
        write_ids(&project, &IdsFile::default()).unwrap();
        assert_eq!(read_ids(&project).unwrap(), IdsFile::default());
    }

    #[test]
    fn declared_loaders_imply_serial_access_only_for_postgres() {
        use pbps_model::Permission;
        let stage = adopt::Stage::new("serial-load").unwrap();
        std::fs::create_dir(stage.path().join("schema")).unwrap();
        std::fs::write(
            stage.path().join("schema/t.yml"),
            "table: app.t\ncolumns:\n  id: {type: serial}\n",
        )
        .unwrap();
        std::fs::write(
            stage.path().join("schema/r.yml"),
            "role: writer\ngrants:\n  schema::app: [usage]\n  app.t: [insert]\n",
        )
        .unwrap();
        let config = stage.path().join("pbps.yml");
        for engine in DialectName::ALL.iter().map(|d| d.as_str()) {
            std::fs::write(&config, format!("dialect: {engine}\n")).unwrap();
            let project = Project::load(&config).unwrap();
            let dialect = dialect(&project).unwrap();
            for loaded in [
                load_quiet(&project).unwrap(),
                load(&project, dialect.as_ref()).unwrap(),
            ] {
                let held = &loaded.schema.roles["writer"].grants[&"app.t".parse().unwrap()];
                assert_eq!(
                    held.contains(&Permission::SerialSequences),
                    engine == "postgres"
                );
                if engine == "postgres" {
                    assert!(declaration_problems(&loaded, dialect.as_ref()).is_empty());
                }
            }
        }
    }

    /// Offline, a foreign key between a column with no collation and one
    /// naming a collation is not refused: it is valid exactly when the named
    /// one is the target's default, which only `plan --db` knows (#1247
    /// review). Two named collations that differ are refused (1757).
    #[test]
    fn a_foreign_key_collation_is_refused_offline_only_when_both_sides_name_one() {
        let load = |child_collation: &str| {
            let parent = pbps_load::load_table_str(
                std::path::Path::new("p.yml"),
                "table: dbo.p\ncolumns:\n  code:\n    type: varchar(10)\n    nullable: false\n    collation: Latin1_General_CI_AS\nprimary_key: [code]\n",
            )
            .unwrap();
            let child = pbps_load::load_table_str(
                std::path::Path::new("c.yml"),
                &format!(
                    "table: dbo.c\ncolumns:\n  code:\n    type: varchar(10)\n{child_collation}foreign_keys:\n  fk_c_p:\n    columns: [code]\n    references: dbo.p(code)\n"
                ),
            )
            .unwrap();
            let mut schema = pbps_model::Schema::default();
            schema.tables.insert(parent.name, parent.table);
            schema.tables.insert(child.name, child.table);
            pbps_load::Loaded {
                sources: Default::default(),
                dependencies: Default::default(),
                schema,
                intents: Vec::new(),
                hints: Default::default(),
            }
        };
        let dialect = pbps_mssql::Mssql;
        let fk = |l: &pbps_load::Loaded| {
            declaration_problems(l, &dialect)
                .into_iter()
                .filter(|(_, m)| m.contains("fk_c_p"))
                .count()
        };
        assert_eq!(
            fk(&load("")),
            0,
            "absent facing named is the connected plan's question"
        );
        assert_eq!(fk(&load("    collation: Latin1_General_CS_AS\n")), 1);
        assert_eq!(fk(&load("    collation: latin1_general_ci_as\n")), 0);
    }

    /// A NUL in a type's or a domain check's `description` is refused before any
    /// connection, as a table's is (#2729). Negatives: plain text, and an engine
    /// that holds no descriptions.
    #[test]
    fn a_nul_in_a_types_description_is_refused() {
        let load = |own: &str, check: &str| {
            let mut descriptions = pbps_model::TypeDescriptions {
                description: Some(own.into()),
                ..Default::default()
            };
            descriptions.checks.insert("c".into(), check.into());
            let mut schema = pbps_model::Schema::default();
            schema.insert_type(
                "app.d".parse().unwrap(),
                pbps_model::ManagedType::Domain {
                    base: "integer".parse().unwrap(),
                    not_null: false,
                    default: None,
                    checks: [("c".into(), "VALUE > 0".to_owned())].into(),
                    collation: None,
                },
                descriptions,
            );
            pbps_load::Loaded {
                sources: Default::default(),
                dependencies: Default::default(),
                schema,
                intents: Vec::new(),
                hints: Default::default(),
            }
        };
        let refused = |l: &pbps_load::Loaded, dialect: &dyn Dialect| {
            declaration_problems(l, dialect)
                .into_iter()
                .filter(|(_, m)| m.contains("holds a NUL character"))
                .count()
        };
        let pg = pbps_pg::Postgres::new();
        assert_eq!(refused(&load("a\0b", "c"), &pg), 1);
        assert_eq!(refused(&load("a", "c\0"), &pg), 1);
        assert_eq!(refused(&load("a", "c"), &pg), 0);
        assert_eq!(refused(&load("a\0b", "c"), &pbps_mssql::Mssql), 0);
    }

    /// The declaration pass refuses a foreign key to a declared history
    /// before any plan is made, and leaves one to the versioned table alone
    /// (#1513).
    #[test]
    fn declaration_problems_refuse_a_foreign_key_to_a_history() {
        let load = |references: &str| {
            let versioned = pbps_load::load_table_str(
                std::path::Path::new("t.yml"),
                "table: dbo.t\ncolumns:\n  id: {type: int, nullable: false}\n  vf: {type: datetime2(7), nullable: false}\n  vt: {type: datetime2(7), nullable: false}\n\nprimary_key: [id]\n\nsystem_time:\n  period: [vf, vt]\n  versioning:\n    history: dbo.t_history\n",
            )
            .unwrap();
            let child = pbps_load::load_table_str(
                std::path::Path::new("c.yml"),
                &format!(
                    "table: dbo.c\ncolumns:\n  t_id: {{type: int, nullable: false}}\nforeign_keys:\n  fk_c_t:\n    columns: [t_id]\n    references: {references}(id)\n"
                ),
            )
            .unwrap();
            let mut schema = pbps_model::Schema::default();
            schema.tables.insert(versioned.name, versioned.table);
            schema.tables.insert(child.name, child.table);
            pbps_load::Loaded {
                sources: Default::default(),
                dependencies: Default::default(),
                schema,
                intents: Vec::new(),
                hints: Default::default(),
            }
        };
        let refused = |l: &pbps_load::Loaded| {
            declaration_problems(l, &pbps_mssql::Mssql)
                .into_iter()
                .filter(|(id, m)| *id == "dialect.rejected" && m.contains("no key a foreign key"))
                .count()
        };
        assert_eq!(refused(&load("dbo.t_history")), 1);
        assert_eq!(refused(&load("dbo.t")), 0);
    }

    /// #1203: a printed resume fills `--allow "<approved-risk-classes>"`
    /// with nothing for a plan that has no gated class, so an empty value
    /// parses and approves none; an unknown class is still refused.
    #[test]
    fn an_empty_allow_approves_nothing_and_an_unknown_one_is_still_refused() {
        use clap::Parser;
        let checksum = "a".repeat(64);
        let allowed = |value: &str| {
            Cli::try_parse_from([
                "pbps",
                "apply",
                "--db",
                "x",
                "--plan",
                "p.json",
                "--checksum",
                &checksum,
                "--allow",
                value,
                "--staged",
                "--resume",
            ])
            .map(|cli| {
                let Command::Apply { allow, .. } = cli.command else {
                    panic!("`pbps apply` parsed as another command");
                };
                allow.into_iter().filter_map(|a| a.0).collect::<Vec<_>>()
            })
        };
        assert_eq!(allowed("").unwrap(), vec![]);
        // What Windows PowerShell 5.1 hands over for `--allow ""`: the empty
        // argument dropped, so the next flag follows `--allow` directly.
        let valueless = Cli::try_parse_from([
            "pbps",
            "apply",
            "--db",
            "x",
            "--plan",
            "p.json",
            "--checksum",
            &checksum,
            "--allow",
            "--staged",
            "--resume",
        ])
        .unwrap();
        let Command::Apply {
            allow,
            staged,
            resume,
            ..
        } = valueless.command
        else {
            panic!("`pbps apply` parsed as another command");
        };
        assert!(allow.into_iter().all(|a| a.0.is_none()));
        assert!(staged && resume);
        assert_eq!(
            allowed("rename,").unwrap(),
            vec![pbps_model::RiskClass::Rename]
        );
        assert_eq!(
            allowed("rename,destructive").unwrap(),
            vec![
                pbps_model::RiskClass::Rename,
                pbps_model::RiskClass::Destructive
            ]
        );
        let refused = allowed("bogus").unwrap_err().to_string();
        assert!(refused.contains("unknown risk class `bogus`"), "{refused}");
    }

    /// #1188: the lock row names the CI job by the identifier each system
    /// searches by, and nothing outside the systems named.
    #[test]
    fn the_ci_job_is_named_by_the_systems_own_identifier() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |key: &str| {
                pairs
                    .iter()
                    .find(|(k, _)| *k == key)
                    .map(|(_, v)| (*v).to_owned())
            }
        };
        for (pairs, expected) in [
            (
                &[("GITHUB_RUN_ID", "99"), ("GITHUB_RUN_ATTEMPT", "2")][..],
                Some("GitHub Actions run 99 attempt 2"),
            ),
            (
                &[("GITHUB_RUN_ID", "99")][..],
                Some("GitHub Actions run 99"),
            ),
            (&[("CI_JOB_ID", "7")][..], Some("GitLab job 7")),
            (
                &[("BUILD_TAG", "jenkins-app-12")][..],
                Some("Jenkins jenkins-app-12"),
            ),
            (&[("GITHUB_RUN_ID", ""), ("CI", "true")][..], None),
            (&[][..], None),
        ] {
            assert_eq!(ci_job_from(env(pairs)).as_deref(), expected, "{pairs:?}");
        }
    }

    #[test]
    fn the_host_is_the_kernels_name_when_the_environment_has_none() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |key: &str| {
                pairs
                    .iter()
                    .find(|(k, _)| *k == key)
                    .map(|(_, v)| (*v).to_owned())
            }
        };
        let kernel = |name: Option<&'static str>| move || name.map(str::to_owned);
        for (pairs, from_kernel, expected) in [
            (&[][..], Some("mac.local"), Some("mac.local")),
            (&[("HOSTNAME", "box\n")][..], Some("mac.local"), Some("box")),
            (&[("COMPUTERNAME", "WIN")][..], None, Some("WIN")),
            (
                &[("HOSTNAME", "  ")][..],
                Some("mac.local"),
                Some("mac.local"),
            ),
            // Absent and blank are both "no name": never a guessed one.
            (&[][..], None, None),
            (&[("HOSTNAME", "")][..], Some(" \n"), None),
        ] {
            assert_eq!(
                host_name_from(env(pairs), kernel(from_kernel)).as_deref(),
                expected,
                "{pairs:?} {from_kernel:?}"
            );
        }
    }

    /// The process's own answer, with the environment emptied: on every Unix
    /// the kernel has a name, so a lock row taken there carries one.
    #[cfg(unix)]
    #[test]
    fn a_unix_kernel_always_names_this_host() {
        let name = host_name_from(|_| None, kernel_host_name);
        assert!(name.is_some_and(|name| !name.is_empty()));
    }

    /// The one input to a risk that the artifact itself supplies, and so the
    /// one the re-derivation cannot check: `change_risks` reads `origin`,
    /// agrees with whatever the file says, and an edit to `created` over a
    /// rebuild turns a gated revocation into an ungated one while the emitted
    /// SQL still revokes (DECISIONS 517).
    ///
    /// The negative cases are the point, and the changed kind is the one that
    /// is easy to get wrong: a `DropModule` plus a `CreateModule` of the same
    /// identity is a routine that existed a statement earlier.
    #[test]
    fn a_public_decision_is_believed_only_where_the_plan_bears_out_its_origin() {
        use pbps_model::GrantChange;
        use pbps_model::{Change, PublicAccess, RoutineOrigin};

        // What the differ writes, each of the three shapes.
        assert!(pg_verdict(vec![create(), decided(RoutineOrigin::Created)]).is_ok());
        assert!(pg_verdict(vec![alter(), decided(RoutineOrigin::Rebuilt)]).is_ok());
        assert!(
            pg_verdict(vec![drop_it(), create(), decided(RoutineOrigin::Rebuilt)]).is_ok(),
            "a changed kind is a rebuild"
        );

        // The edit the gate is about: an existing routine relabelled as
        // fresh, which derives no risk and still emits the revoke.
        let e = pg_verdict(vec![alter(), decided(RoutineOrigin::Created)])
            .expect_err("a rebuild claiming to be a create")
            .to_string();
        assert!(e.contains("app.f(integer)"), "{e}");
        assert!(e.contains("this plan rebuilds that routine"), "{e}");
        assert!(
            pg_verdict(vec![drop_it(), create(), decided(RoutineOrigin::Created)]).is_err(),
            "a changed kind claiming to be a create"
        );
        // And the other direction, which would demand a flag for nothing.
        assert!(pg_verdict(vec![create(), decided(RoutineOrigin::Rebuilt)]).is_err());
        // A decision with nothing to accompany is refused rather than
        // guessed at; the differ never writes one.
        let e = pg_verdict(vec![decided(RoutineOrigin::Created)])
            .expect_err("a standalone decision")
            .to_string();
        assert!(
            e.contains("no change in this plan creates or rebuilds it"),
            "{e}"
        );
        // Two of them settle nothing between them.
        let e = pg_verdict(vec![
            create(),
            decided(RoutineOrigin::Created),
            Change::Permission(GrantChange::PublicExecution {
                routine: "app.f(integer)".parse().unwrap(),
                access: PublicAccess::Kept,
                origin: RoutineOrigin::Created,
            }),
        ])
        .expect_err("two decisions on one routine")
        .to_string();
        assert!(e.contains("a plan settles that once"), "{e}");
    }

    /// The cheaper attack on the same artifact, and the one that leaves
    /// nothing inconsistent behind: delete the decision. The `CreateModule`
    /// still derives the risks it always did, so every other check passes,
    /// and the routine is created holding the engine's default — which
    /// `verify` cannot report, because what `PUBLIC` holds is never compared
    /// (DECISIONS 371). An absence is not evidence of a decision.
    ///
    /// Both halves of "asked of the dialect" are negative cases here: SQL
    /// Server grants no such default, and nothing but a routine has an
    /// `EXECUTE` privilege to decide about.
    #[test]
    fn a_routine_this_plan_builds_must_carry_a_public_decision() {
        use pbps_model::ModuleChange;
        use pbps_model::{Change, ModuleKind, RoutineOrigin};

        for silent in [vec![create()], vec![alter()]] {
            let e = pg_verdict(silent)
                .expect_err("a routine built with no decision")
                .to_string();
            assert!(e.contains("app.f(integer)"), "{e}");
            assert!(e.contains("settles nothing about that"), "{e}");
        }
        // A routine this plan only removes is not one it brings into being.
        assert!(pg_verdict(vec![drop_it()]).is_ok());
        // Nothing but a routine has an `EXECUTE` privilege to settle.
        assert!(
            pg_verdict(vec![Change::Module(ModuleChange::CreateModule {
                id: "app.v".parse().unwrap(),
                module: Box::new(pbps_model::Module {
                    kind: ModuleKind::View,
                    description: None,
                    definition: "AS SELECT 1 AS one".into(),
                    options: Default::default(),
                }),
            })])
            .is_ok()
        );
        // And an engine that grants no such default has no decision to make,
        // so the same plan is complete there.
        let mut cs = pbps_model::ChangeSet::default();
        cs.changes.push(pbps_model::PlannedChange::new(create()));
        assert!(
            pbps_diff::order::public_execution_decisions_match_their_modules(
                &cs,
                dialect_for(DialectName::Mssql).as_ref()
            )
            .is_ok()
        );
        // The decision itself still has to add up there, if one is present.
        cs.changes.push(pbps_model::PlannedChange::new(decided(
            RoutineOrigin::Rebuilt,
        )));
        assert!(
            pbps_diff::order::public_execution_decisions_match_their_modules(
                &cs,
                dialect_for(DialectName::Mssql).as_ref()
            )
            .is_err()
        );
    }

    /// A refusal that names a routine out of a saved plan shows it escaped: a
    /// routine's name may hold a line break or a terminal sequence, and each of
    /// the three refusals prints it in a sentence of the tool's own
    /// (DEC-2032.1, #2035). Negative: a Unicode name is shown as it is.
    #[test]
    fn a_refusal_naming_a_routine_shows_its_name_escaped() {
        use pbps_model::GrantChange;
        use pbps_model::ModuleChange;
        use pbps_model::{Change, PublicAccess, RoutineOrigin};
        const HOSTILE: &str = "f\n\u{1b}[31mred\r\u{202e}";
        const SHOWN: &str = "f\\n\\u{1b}[31mred\\r\\u{202e}";
        let routine = |name: &str| format!("app.{name}(integer)");
        let create = |name: &str| {
            Change::Module(ModuleChange::CreateModule {
                id: routine(name).parse().unwrap(),
                module: routine_module(),
            })
        };
        let decide = |name: &str, origin| {
            Change::Permission(GrantChange::PublicExecution {
                routine: routine(name).parse().unwrap(),
                access: PublicAccess::Revoked,
                origin,
            })
        };
        for (what, changes) in [
            (
                "two decisions",
                vec![
                    create(HOSTILE),
                    decide(HOSTILE, RoutineOrigin::Created),
                    decide(HOSTILE, RoutineOrigin::Created),
                ],
            ),
            (
                "a decision the plan does not bear out",
                vec![create(HOSTILE), decide(HOSTILE, RoutineOrigin::Rebuilt)],
            ),
            ("no decision at all", vec![create(HOSTILE)]),
        ] {
            let e = pg_verdict(changes).expect_err(what).to_string();
            assert!(
                !e.chars().any(|c| c.is_control() && c != '\n'),
                "{what}: {e:?}"
            );
            assert!(e.contains(&format!("app.{SHOWN}(integer)")), "{what}: {e}");
            // Only the sentence's own break: the name started no line.
            assert_eq!(e.lines().count(), 2, "{what}: {e}");
        }
        let e = pg_verdict(vec![create("名前_ünï")])
            .expect_err("no decision")
            .to_string();
        assert!(e.contains("app.名前_ünï(integer)"), "{e}");
    }

    fn routine_module() -> Box<pbps_model::Module> {
        Box::new(pbps_model::Module {
            kind: pbps_model::ModuleKind::Function,
            description: None,
            definition: "(integer) RETURNS integer LANGUAGE sql AS $$ SELECT $1 $$".into(),
            options: Default::default(),
        })
    }

    fn create() -> pbps_model::Change {
        pbps_model::Change::Module(pbps_model::ModuleChange::CreateModule {
            id: "app.f(integer)".parse().unwrap(),
            module: routine_module(),
        })
    }

    fn alter() -> pbps_model::Change {
        pbps_model::Change::Module(pbps_model::ModuleChange::AlterModule {
            id: "app.f(integer)".parse().unwrap(),
            module: routine_module(),
            edit: pbps_model::ModuleEdit::Rebuild,
            restate: Default::default(),
        })
    }

    fn drop_it() -> pbps_model::Change {
        pbps_model::Change::Module(pbps_model::ModuleChange::DropModule {
            id: "app.f(integer)".parse().unwrap(),
            kind: pbps_model::ModuleKind::Function,
        })
    }

    fn decided(origin: pbps_model::RoutineOrigin) -> pbps_model::Change {
        pbps_model::Change::Permission(pbps_model::GrantChange::PublicExecution {
            routine: "app.f(integer)".parse().unwrap(),
            access: pbps_model::PublicAccess::Revoked,
            origin,
        })
    }

    fn pg_verdict(
        changes: Vec<pbps_model::Change>,
    ) -> Result<(), pbps_diff::order::AdmissionError> {
        let mut cs = pbps_model::ChangeSet::default();
        cs.changes
            .extend(changes.into_iter().map(pbps_model::PlannedChange::new));
        pbps_diff::order::public_execution_decisions_match_their_modules(
            &cs,
            dialect_for(DialectName::Postgres).as_ref(),
        )
    }

    #[test]
    fn registry_findings_use_the_two_module_codes_and_leave_module_text_alone() {
        use pbps_model::object_ref::{Annotations, ObjectDeps};
        let pg = dialect_for(DialectName::Postgres);
        let mut schema = pbps_model::Schema::default();
        schema
            .tables
            .insert("app.t".parse().unwrap(), pbps_model::Table::default());
        for name in ["app.v", "app.w"] {
            schema.modules.insert(
                name.parse().unwrap(),
                pbps_model::Module {
                    kind: pbps_model::ModuleKind::View,
                    definition: "SELECT 1".into(),
                    description: None,
                    options: Default::default(),
                },
            );
        }
        let deps = |rows: &[(&str, &str)]| Annotations {
            declared: ObjectDeps(
                rows.iter()
                    .map(|(o, t)| (o.parse().unwrap(), [t.parse().unwrap()].into()))
                    .collect(),
            ),
            ..Default::default()
        };
        // A target that is not declared, and a cycle through a table.
        let unknown = annotation_findings(
            &schema,
            &deps(&[("module::app.v", "table::app.nope")]),
            pg.as_ref(),
        );
        assert!(
            matches!(unknown.as_slice(), [("schema.unknown-dependency", why)] if why.contains("table::app.nope")),
            "{unknown:?}"
        );
        let cycle = annotation_findings(
            &schema,
            &deps(&[
                ("module::app.v", "table::app.t"),
                ("table::app.t", "module::app.v"),
            ]),
            pg.as_ref(),
        );
        assert!(
            cycle
                .iter()
                .any(|(code, _)| *code == "schema.dependency-cycle"),
            "{cycle:?}"
        );
        // Negative: module-only findings keep the text the module checks give.
        let ghost = annotation_findings(
            &schema,
            &deps(&[("module::app.v", "module::app.ghost")]),
            pg.as_ref(),
        );
        assert!(
            matches!(ghost.as_slice(), [("schema.unknown-dependency", why)]
                if why.contains("which is not a declared module")),
            "{ghost:?}"
        );
        assert!(
            annotation_findings(
                &schema,
                &deps(&[("module::app.v", "module::app.w")]),
                pg.as_ref()
            )
            .is_empty()
        );
        // A table that depends on a missing module is nobody's module edge:
        // the registry reports it, once, under the same code.
        let mixed = annotation_findings(
            &schema,
            &deps(&[("table::app.t", "module::app.ghost")]),
            pg.as_ref(),
        );
        assert!(
            matches!(mixed.as_slice(), [("schema.unknown-dependency", why)] if why.contains("module::app.ghost")),
            "{mixed:?}"
        );
        // SQL Server names what only PostgreSQL has as such, once, and does not
        // judge the same edge again as an unknown target. Every word on the
        // list is refused as an owner and as a target; PostgreSQL has no such
        // refusal, and a portable reference is not caught by it.
        let ms = dialect_for(DialectName::Mssql);
        for foreign in [
            "type::app.mood",
            "sequence::app.t.id",
            "policy::app.t.p",
            "row_security::app.t",
            "exclusion::app.t.x",
            "check::type::app.d.c",
        ] {
            for rows in [[("module::app.v", foreign)], [(foreign, "module::app.v")]] {
                let found = annotation_findings(&schema, &deps(&rows), ms.as_ref());
                assert!(
                    matches!(found.as_slice(), [("schema.unknown-dependency", why)]
                        if why.contains("only PostgreSQL has") && why.contains(foreign)),
                    "{foreign}: {found:?}"
                );
            }
        }
        let portable = annotation_findings(
            &schema,
            &deps(&[("module::app.v", "table::app.t")]),
            ms.as_ref(),
        );
        assert!(portable.is_empty(), "{portable:?}");
        let on_postgres = annotation_findings(
            &schema,
            &deps(&[("module::app.v", "type::app.mood")]),
            pg.as_ref(),
        );
        assert!(
            !on_postgres
                .iter()
                .any(|(_, why)| why.contains("only PostgreSQL has")),
            "{on_postgres:?}"
        );
    }

    /// Everything keyed by a routine identity is rewritten together, or the
    /// halves stop matching. The loader is dialect-free, so a declaration may
    /// spell `app.f(int)`; the module key becomes `app.f(integer)`, and an
    /// opt-in or a dependency edge left in the file's spelling would match
    /// nothing afterwards.
    ///
    /// The opt-in is the one where a miss is not merely a lost annotation:
    /// the differ reads "not in the set" as the closed answer, so the plan
    /// would revoke `PUBLIC`'s execution from a routine whose declaration
    /// asked to keep it — the declaration applied as its own opposite.
    #[test]
    fn every_routine_keyed_hint_is_rewritten_with_the_module_keys() {
        let dialect = dialect_for(DialectName::Postgres);
        let written: pbps_model::ModuleId = "app.f(int)".parse().unwrap();
        let spelled: pbps_model::ModuleId = "app.f(integer)".parse().unwrap();
        let helper: pbps_model::ModuleId = "app.h(int8)".parse().unwrap();

        let mut schema = pbps_model::Schema::default();
        for id in [&written, &helper] {
            schema.modules.insert(
                id.clone(),
                pbps_model::Module {
                    kind: pbps_model::ModuleKind::Function,
                    description: None,
                    definition: "() RETURNS integer LANGUAGE sql AS $$ SELECT 1 $$".into(),
                    options: Default::default(),
                },
            );
        }
        let mut hints = pbps_model::Hints::default();
        hints.public_execute.insert(written.clone());
        hints
            .annotations
            .revalidate_skips
            .insert(written.clone(), "grandfathered".to_owned());
        hints
            .annotations
            .declare_module(written.clone(), [helper.clone()].into_iter().collect());

        let collisions =
            routine_ids_as_the_dialect_spells_them(&mut schema, &mut hints, dialect.as_ref());
        assert!(collisions.is_empty(), "{collisions:?}");

        let helper_spelled: pbps_model::ModuleId = "app.h(bigint)".parse().unwrap();
        assert!(schema.modules.contains_key(&spelled));
        assert!(schema.modules.contains_key(&helper_spelled));
        // The point of the test: the opt-in answers to the key the differ
        // will look it up by, not the one the file used.
        assert!(
            hints.public_execute.contains(&spelled),
            "{:?}",
            hints.public_execute
        );
        assert!(!hints.public_execute.contains(&written));
        assert_eq!(
            hints
                .annotations
                .revalidate_skips
                .get(&spelled)
                .map(String::as_str),
            Some("grandfathered")
        );
        assert!(!hints.annotations.revalidate_skips.contains_key(&written));
        assert_eq!(
            hints
                .annotations
                .declared
                .modules()
                .get(&spelled)
                .map(|d| d.iter().collect::<Vec<_>>()),
            Some(vec![&helper_spelled])
        );
    }

    #[test]
    fn revalidate_skip_is_refused_by_name_where_only_postgresql_honours_it() {
        let f: pbps_model::ModuleId = "app.f".parse().unwrap();
        for (name, refused) in [
            (DialectName::Postgres, false),
            (DialectName::Mssql, true),
            (DialectName::Sqlite, true),
        ] {
            let dialect = dialect_for(name);
            let mut schema = pbps_model::Schema::default();
            let mut hints = pbps_model::Hints::default();
            hints
                .annotations
                .revalidate_skips
                .insert(f.clone(), "measured".to_owned());
            let problems = revalidate_skip_problems(&hints, dialect.as_ref());
            assert_eq!(!problems.is_empty(), refused, "{name:?}: {problems:?}");
            if refused {
                assert_eq!(problems[0].0, "dialect.rejected", "{problems:?}");
                assert!(problems[0].1.contains("app.f"), "{problems:?}");
                assert!(problems[0].1.contains("revalidate: skip"), "{problems:?}");
            }
            // The routine-identity pass, which also reads past revisions,
            // does not refuse it: a revision committed with the key stays
            // readable (#3410 review).
            assert!(
                routine_ids_as_the_dialect_spells_them(&mut schema, &mut hints, dialect.as_ref())
                    .is_empty(),
                "{name:?}"
            );
            // Negative: no skip, nothing to refuse on any engine.
            let hints = pbps_model::Hints::default();
            assert!(revalidate_skip_problems(&hints, dialect.as_ref()).is_empty());
        }
    }

    #[test]
    fn saved_add_column_risks_use_the_selected_dialect_and_reject_edits() {
        use pbps_model::ColumnChange;
        use pbps_model::{
            Change, ChangeSet, Column, IdsFile, PlanBaseline, PlanOrigin, PlannedChange, RiskClass,
            SavedPlan, Uid, UidKind,
        };

        for &name in DialectName::ALL {
            let dialect = dialect_for(name);
            for default in [Some("zz.null\u{301}x()"), None, Some("NULL")] {
                let mut column = Column::new("integer".parse().unwrap()).not_null();
                column.value_source = default.map_or(pbps_model::ValueSource::None, |text| {
                    pbps_model::ValueSource::Default(text.into())
                });
                let mut planned = PlannedChange::new(Change::Column(ColumnChange::AddColumn {
                    uid: Uid::generate(UidKind::Column),
                    table: "app.t".parse().unwrap(),
                    name: "added".into(),
                    column: Box::new(column),
                }));
                planned.risks = dialect.change_risks(&planned.change);
                let mut plan = SavedPlan::new(
                    PlanOrigin::Database,
                    dialect.name(),
                    "2026-09-12T00:00:00Z",
                    PlanBaseline {
                        time_zone: None,
                        description: "test".into(),
                        checksum: "a".repeat(64),
                        database_collation: None,
                    },
                    ChangeSet {
                        changes: vec![planned],
                    },
                    IdsFile::default(),
                );
                assert!(
                    validate_saved_plan(&plan, dialect.as_ref()).is_ok(),
                    "{default:?}"
                );
                let risks = &mut plan.changes.changes[0].risks;
                if !risks.remove(&RiskClass::NotNull) {
                    risks.insert(RiskClass::NotNull);
                }
                assert!(
                    validate_saved_plan(&plan, dialect.as_ref())
                        .unwrap_err()
                        .to_string()
                        .contains("inconsistent risks")
                );
            }
        }
    }

    #[test]
    fn saved_creation_part_risks_require_a_preceding_create_of_the_same_table() {
        use pbps_model::ColumnChange;
        use pbps_model::PartitionChange;
        use pbps_model::RowChange;
        use pbps_model::TableChange;
        use pbps_model::{
            Change, ChangeSet, IdsFile, PlanBaseline, PlanOrigin, PlannedChange, Provenance,
            RiskClass, SavedPlan, Table, TableName,
        };
        let dialect = pbps_pg::Postgres::new().with_server_version(180_000);
        let name = TableName::new("app", "t");
        let table: Table = serde_json::from_str(
            r#"{"columns":{"id":{"type":"integer","nullable":true},"g":{"type":"integer","nullable":true,"generated":{"expression":"NULL::integer","stored":true}}}}"#,
        ).unwrap();
        let create = PlannedChange::new(Change::Table(TableChange::CreateTable {
            uid: "t_015030".parse().unwrap(),
            name: name.clone(),
            table: Box::new(table),
            beside_default: None,
            moves_at_most: None,
        }));
        let mut expression =
            PlannedChange::new(Change::Column(ColumnChange::AlterColumnExpression {
                uid: "c_015032".parse().unwrap(),
                column: name.column("g"),
                from: "NULL::integer".into(),
                to: "id * 2".into(),
            }));
        expression.risks.clear();
        expression.provenance = Some(Provenance {
            rule: pbps_diff::order::generated::RULE,
            role: pbps_model::AddedRole::SplitPart,
            source: "app.t".into(),
            reason: "creation expression".into(),
        });
        let mut ids = IdsFile::default();
        ids.tables.insert("t_015030".parse().unwrap(), name.clone());
        ids.columns
            .insert("c_015031".parse().unwrap(), name.column("id"));
        ids.columns
            .insert("c_015032".parse().unwrap(), name.column("g"));
        let mut plan = SavedPlan::new(
            PlanOrigin::Database,
            dialect.name(),
            "2026-10-19T00:00:00Z",
            PlanBaseline {
                time_zone: None,
                description: "creation risk context".into(),
                checksum: "a".repeat(64),
                database_collation: None,
            },
            ChangeSet {
                changes: vec![create, expression],
            },
            ids,
        );
        let encoded = serde_json::to_string(&plan).unwrap();
        plan = serde_json::from_str(&encoded).unwrap();
        validate_saved_plan(&plan, &dialect)
            .expect("the typed CREATE proves the empty-table context");
        plan.changes.changes[1].risks.insert(RiskClass::Narrowing);
        assert!(
            validate_saved_plan(&plan, &dialect)
                .unwrap_err()
                .to_string()
                .contains("inconsistent risks")
        );
        plan.changes.changes[1].risks.clear();
        let write = PlannedChange::new(Change::Row(RowChange::InsertRow {
            table: name.clone(),
            key_column: "id".into(),
            identity_key: false,
            key: "1".into(),
            row: pbps_model::Row::default(),
            defaults: Default::default(),
            types: Default::default(),
        }));
        let mut reordered = plan.clone();
        reordered.changes.changes.insert(1, write.clone());
        assert!(
            validate_saved_plan(&reordered, &dialect)
                .unwrap_err()
                .to_string()
                .contains("inconsistent risks")
        );
        reordered.changes.changes[2]
            .risks
            .insert(RiskClass::Narrowing);
        validate_saved_plan(&reordered, &dialect)
            .expect("a row before installation retains narrowing");
        let mut safe_rows = plan.clone();
        safe_rows.changes.changes.push(write);
        validate_saved_plan(&safe_rows, &dialect)
            .expect("rows after installation retain creation context");
        let mut attached = plan.clone();
        let child = TableName::new("app", "child");
        let child_uid = "t_015036".parse().unwrap();
        attached.ids.tables.insert(child_uid, child.clone());
        let attach = PlannedChange::new(Change::Partition(PartitionChange::AttachPartition {
            uid: attached.ids.table_uid(&child).unwrap().clone(),
            table: child,
            parent: name.clone(),
            bound: pbps_model::PartitionBound::Default,
            key: vec!["id".into()],
            shape: Box::new(Table::default()),
            rehearsal: None,
        }));
        attached.changes.changes.insert(1, attach.clone());
        let encoded = serde_json::to_vec(&attached).unwrap();
        attached = serde_json::from_slice(&encoded).unwrap();
        assert!(
            validate_saved_plan(&attached, &dialect)
                .unwrap_err()
                .to_string()
                .contains("inconsistent risks"),
            "attached standing rows retain narrowing"
        );
        attached.changes.changes[2]
            .risks
            .insert(RiskClass::Narrowing);
        validate_saved_plan(&attached, &dialect)
            .expect("attachment before installation retains narrowing");
        attached.changes.changes.remove(1);
        attached.changes.changes[1].risks.clear();
        attached.changes.changes.push(attach);
        validate_saved_plan(&attached, &dialect)
            .expect("attachment after installation preserves empty creation");
        let mut different = plan.clone();
        let other = TableName::new("app", "other");
        if let Change::Table(TableChange::CreateTable { uid, name, .. }) =
            &mut different.changes.changes[0].change
        {
            *uid = "t_015033".parse().unwrap();
            *name = other.clone();
        }
        different
            .ids
            .tables
            .insert("t_015033".parse().unwrap(), other.clone());
        different
            .ids
            .columns
            .insert("c_015034".parse().unwrap(), other.column("id"));
        different
            .ids
            .columns
            .insert("c_015035".parse().unwrap(), other.column("g"));
        assert!(
            validate_saved_plan(&different, &dialect)
                .unwrap_err()
                .to_string()
                .contains("inconsistent risks"),
            "an unrelated CREATE proves nothing about a standing table"
        );
        let mut filled = plan.clone();
        if let Change::Table(TableChange::CreateTable { beside_default, .. }) =
            &mut filled.changes.changes[0].change
        {
            *beside_default = Some(TableName::new("app", "old_default"));
        }
        assert!(
            validate_saved_plan(&filled, &dialect)
                .unwrap_err()
                .to_string()
                .contains("inconsistent risks"),
            "a CREATE that moves standing rows cannot prove an empty table"
        );
        plan.changes.changes.remove(0);
        plan.changes.changes[0].provenance = Some(Provenance {
            rule: pbps_diff::order::generated::RULE,
            role: pbps_model::AddedRole::SplitPart,
            source: "app.t".into(),
            reason: "forged creation context".into(),
        });
        assert!(
            validate_saved_plan(&plan, &dialect)
                .unwrap_err()
                .to_string()
                .contains("inconsistent risks"),
            "forged provenance cannot remove a standing expression's narrowing risk"
        );
        plan.changes.changes[0].risks.insert(RiskClass::Narrowing);
        validate_saved_plan(&plan, &dialect).expect("a standing expression retains narrowing");
    }

    #[test]
    fn row_security_saved_plans_refuse_incomplete_creations_and_partition_payloads() {
        use pbps_model::PartitionChange;
        use pbps_model::TableChange;
        use pbps_model::{
            Change, ChangeSet, IdsFile, PlanBaseline, PlanOrigin, PlannedChange, SavedPlan, Table,
        };
        for &engine in DialectName::ALL {
            let dialect = dialect_for(engine);
            for kind in 0..3 {
                for security in 0..4 {
                    let mut shape = Table::default();
                    match security {
                        1 => shape.row_security.enabled = true,
                        2 => shape.row_security.forced = true,
                        3 => {
                            shape
                                .row_policies
                                .insert("p".into(), pbps_model::RowPolicy::default());
                        }
                        _ => {}
                    }
                    let table = "app.t".parse().unwrap();
                    let uid = "t_117200".parse().unwrap();
                    let change = match kind {
                        0 => Change::Table(TableChange::CreateTable {
                            uid,
                            name: table,
                            table: Box::new(shape),
                            beside_default: None,
                            moves_at_most: None,
                        }),
                        1 => Change::Partition(PartitionChange::AttachPartition {
                            uid,
                            table,
                            parent: "app.parent".parse().unwrap(),
                            bound: pbps_model::PartitionBound::Default,
                            key: vec![],
                            shape: Box::new(shape),
                            rehearsal: None,
                        }),
                        _ => Change::Partition(PartitionChange::DetachPartition {
                            uid,
                            table,
                            parent: "app.parent".parse().unwrap(),
                            names: vec![],
                            shape: Box::new(shape),
                        }),
                    };
                    // This tests policy completeness, so its table creation
                    // needs the ordinary valid final identity mapping first.
                    let mut ids = IdsFile::default();
                    if kind == 0 {
                        ids.tables
                            .insert("t_117200".parse().unwrap(), "app.t".parse().unwrap());
                    }
                    let mut planned = PlannedChange::new(change);
                    planned.risks = dialect.change_risks(&planned.change);
                    let plan = SavedPlan::new(
                        PlanOrigin::Database,
                        dialect.name(),
                        "2026-10-18T00:00:00Z",
                        PlanBaseline {
                            time_zone: None,
                            description: "test".into(),
                            checksum: "a".repeat(64),
                            database_collation: None,
                        },
                        ChangeSet {
                            changes: vec![planned],
                        },
                        ids,
                    );
                    // Exercise artifact deserialization, not just the builder.
                    let plan =
                        serde_json::from_str(&serde_json::to_string(&plan).unwrap()).unwrap();
                    let result = validate_saved_plan(&plan, dialect.as_ref());
                    if security == 0 {
                        result.unwrap();
                    } else {
                        let message = result.unwrap_err().to_string();
                        assert!(message.contains("app.t"), "{message}");
                        assert!(
                            message.contains("row-security") || message.contains("row security"),
                            "{message}"
                        );
                    }
                }
            }
        }
    }

    /// `pull` draws its size line from the rule, not from the field that is
    /// only the rule's default: raising the threshold, lowering it and
    /// turning the rule off each has to reach `pull`, or it warns about files
    /// `validate` accepts and stays quiet about files it rejects.
    #[test]
    fn plan_checksums_are_exact_and_canonical() {
        assert_eq!(plan_checksum_arg(&"A".repeat(64)).unwrap(), "a".repeat(64));
        assert!(plan_checksum_arg(&"a".repeat(63)).is_err());
        assert!(plan_checksum_arg(&format!("{}g", "a".repeat(63))).is_err());
    }

    #[test]
    fn civil_from_days_matches_known_dates() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(19_000), (2022, 1, 8));
        // Leap day.
        assert_eq!(civil_from_days(20_513), (2026, 3, 1));
        assert_eq!(civil_from_days(20_512), (2026, 2, 28));
    }

    #[test]
    fn today_has_the_expected_shape() {
        let t = today();
        assert_eq!(t.len(), 10, "{t}");
        assert!(t.starts_with("20"), "{t}");
    }

    /// The timestamp goes into plan files and drift reports that other tools
    /// parse, so the shape is part of the contract.
    #[test]
    fn now_is_an_iso_instant_in_utc() {
        let n = now();
        assert_eq!(n.len(), 20, "{n}");
        assert!(n.ends_with('Z'), "{n}");
        assert_eq!(&n[..10], today(), "{n}");
        assert_eq!(&n[10..11], "T", "{n}");
        // Every field in range; a naive modulo elsewhere would show up as an
        // hour of 24 exactly once a day.
        let (h, m, s) = (&n[11..13], &n[14..16], &n[17..19]);
        assert!(h.parse::<u32>().unwrap() < 24, "{n}");
        assert!(m.parse::<u32>().unwrap() < 60, "{n}");
        assert!(s.parse::<u32>().unwrap() < 60, "{n}");
    }

    /// One edited module, with the `PUBLIC` decision a rebuilt routine owes
    /// where `decided` says so, admitted under its own checksum as `apply`
    /// admits it.
    fn admit_module_edit(
        dialect: &dyn Dialect,
        kind: pbps_model::ModuleKind,
        id: &str,
        edit: pbps_model::ModuleEdit,
        decided: bool,
    ) -> Result<(), String> {
        admit_restated_edit(dialect, kind, id, edit, &Default::default(), decided)
    }

    fn admit_restated_edit(
        dialect: &dyn Dialect,
        kind: pbps_model::ModuleKind,
        id: &str,
        edit: pbps_model::ModuleEdit,
        restate: &pbps_model::ModuleRestate,
        decided: bool,
    ) -> Result<(), String> {
        use pbps_model::{Change, ModuleChange};

        let mut changes = vec![Change::Module(ModuleChange::AlterModule {
            id: id.parse().unwrap(),
            module: Box::new(edited_module(kind)),
            edit,
            restate: restate.clone(),
        })];
        if decided {
            changes.push(decided_closed(id));
        }
        admit_changes(dialect, changes)
    }

    fn edited_module(kind: pbps_model::ModuleKind) -> pbps_model::Module {
        pbps_model::Module {
            kind,
            description: None,
            definition: "SELECT 1".into(),
            options: Default::default(),
        }
    }

    fn decided_closed(id: &str) -> pbps_model::Change {
        use pbps_model::{Change, GrantChange, ModuleId, PublicAccess, RoutineOrigin};
        let ModuleId::Routine(routine) = id.parse().unwrap() else {
            panic!("only a routine is decided");
        };
        Change::Permission(GrantChange::PublicExecution {
            routine,
            access: PublicAccess::Revoked,
            origin: RoutineOrigin::Rebuilt,
        })
    }

    fn admit_changes(
        dialect: &dyn Dialect,
        changes: Vec<pbps_model::Change>,
    ) -> Result<(), String> {
        use pbps_model::{ChangeSet, IdsFile, PlanBaseline, PlanOrigin, PlannedChange, SavedPlan};

        let changes = changes.into_iter().map(PlannedChange::new).collect();
        let plan = SavedPlan::new(
            PlanOrigin::Database,
            dialect.name(),
            "2026-12-13T00:00:00Z",
            PlanBaseline {
                time_zone: None,
                description: "test".into(),
                checksum: "a".repeat(64),
                database_collation: None,
            },
            ChangeSet { changes },
            IdsFile::default(),
        );
        let checksum = plan.wire_fingerprint();
        pbps_diff::order::admit(plan, dialect, Path::new("plan.json"), &checksum)
            .map(drop)
            .map_err(|refusal| refusal.to_string())
    }

    fn module_edit_refusal(
        id: &str,
        recorded: &str,
        engine: &str,
        performed: &str,
    ) -> Result<(), String> {
        Err(format!(
            "`alter_module` on `{id}` records the edit `{recorded}`, and {engine} performs \
             `{performed}`.\nRecompute the plan with `pbps plan --db ... --out ...` on this \
             build and review the new artifact for approval."
        ))
    }

    /// An emitter performs one module edit per engine whatever the change
    /// says, so admission holds each `AlterModule` to it (#3438). The one
    /// other edit is a PostgreSQL routine's replace, which its emitter writes
    /// and `apply` asks the target about again; a view or a trigger labelled so
    /// would owe no decision and still be dropped and created.
    #[test]
    fn saved_admission_holds_postgres_to_the_edits_it_performs() {
        use pbps_model::{ModuleEdit, ModuleKind};
        let pg = pbps_pg::Postgres::new();
        let f = "app.f(integer)";
        for kind in [ModuleKind::Function, ModuleKind::Procedure] {
            assert_eq!(
                admit_module_edit(&pg, kind, f, ModuleEdit::Rebuild, true),
                Ok(())
            );
            assert_eq!(
                admit_module_edit(&pg, kind, f, ModuleEdit::Replace, false),
                Ok(())
            );
        }
        for (kind, id) in [
            (ModuleKind::View, "app.v"),
            (ModuleKind::Trigger, "app.t.x"),
        ] {
            assert_eq!(
                admit_module_edit(&pg, kind, id, ModuleEdit::Replace, false),
                module_edit_refusal(id, "replace", "postgres", "rebuild")
            );
        }
    }

    /// The catalog checks of a rebuild leave out every module the plan replaces,
    /// by identity. A rebuild or a drop of the same routine beside the replace
    /// would lose its grants and owner with nothing asked (#3558 review).
    #[test]
    fn saved_admission_refuses_a_second_change_of_a_replaced_module() {
        use pbps_model::{Change, ModuleChange, ModuleEdit, ModuleKind::Function};
        let pg = pbps_pg::Postgres::new();
        let f = "app.f(integer)";
        let altered = |id: &str, edit| {
            Change::Module(ModuleChange::AlterModule {
                id: id.parse().unwrap(),
                module: Box::new(edited_module(Function)),
                edit,
                restate: Default::default(),
            })
        };
        let replaced = || altered(f, ModuleEdit::Replace);
        let dropped = || {
            Change::Module(ModuleChange::DropModule {
                id: f.parse().unwrap(),
                kind: Function,
            })
        };
        let created = || {
            Change::Module(ModuleChange::CreateModule {
                id: f.parse().unwrap(),
                module: Box::new(edited_module(Function)),
            })
        };
        for beside in [
            vec![altered(f, ModuleEdit::Rebuild), decided_closed(f)],
            vec![dropped(), created(), decided_closed(f)],
            vec![dropped()],
            vec![replaced()],
        ] {
            let mut first = vec![replaced()];
            first.extend(beside.clone());
            let mut last = beside;
            last.push(replaced());
            for changes in [first, last] {
                let why = admit_changes(&pg, changes).unwrap_err();
                assert!(
                    why.contains("`alter_module` on `app.f(integer)` replaces it in place"),
                    "{why}"
                );
            }
        }
        // Negative: a rebuild of a sibling overload is another module.
        let sibling = "app.f(text)";
        assert_eq!(
            admit_changes(
                &pg,
                vec![
                    replaced(),
                    altered(sibling, ModuleEdit::Rebuild),
                    decided_closed(sibling),
                ],
            ),
            Ok(())
        );
    }

    /// Only the proven replace writes a statement that restates anything, so a
    /// list recorded on any other edit would be approved and never performed.
    #[test]
    fn saved_admission_refuses_a_restatement_no_statement_would_write() {
        use pbps_model::{ModuleEdit, ModuleKind::Function, ModuleKind::View};
        let restate = pbps_model::ModuleRestate {
            depends_on_extensions: [pbps_model::ObjectLocalName::from("plpgsql")].into(),
        };
        let pg = pbps_pg::Postgres::new();
        let f = "app.f(integer)";
        assert_eq!(
            admit_restated_edit(&pg, Function, f, ModuleEdit::Replace, &restate, false),
            Ok(())
        );
        for refused in [
            admit_restated_edit(&pg, Function, f, ModuleEdit::Rebuild, &restate, true),
            admit_restated_edit(
                &pbps_mssql::Mssql,
                View,
                "dbo.v",
                ModuleEdit::Replace,
                &restate,
                false,
            ),
        ] {
            let why = refused.unwrap_err();
            assert!(why.contains("something to restate"), "{why}");
        }
    }

    #[test]
    fn saved_admission_refuses_a_rebuild_that_sql_server_would_replace() {
        use pbps_model::{ModuleEdit, ModuleKind::Function};
        let mssql = pbps_mssql::Mssql;
        assert_eq!(
            admit_module_edit(&mssql, Function, "dbo.f", ModuleEdit::Replace, false),
            Ok(())
        );
        assert_eq!(
            admit_module_edit(&mssql, Function, "dbo.f", ModuleEdit::Rebuild, false),
            module_edit_refusal("dbo.f", "rebuild", "mssql", "replace")
        );
    }

    #[test]
    fn saved_admission_refuses_a_rebuild_that_sqlite_would_replace() {
        use pbps_model::{ModuleEdit, ModuleKind::View};
        let sqlite = pbps_sqlite::dialect::Sqlite::default();
        assert_eq!(
            admit_module_edit(&sqlite, View, "main.v", ModuleEdit::Replace, false),
            Ok(())
        );
        assert_eq!(
            admit_module_edit(&sqlite, View, "main.v", ModuleEdit::Rebuild, false),
            module_edit_refusal("main.v", "rebuild", "sqlite", "replace")
        );
    }
}

#[cfg(test)]
mod plan_fixture {
    include!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../pbps-dialect/tests/support/plan_ids.rs"
    ));
    pub fn chain() -> (ChangeSet, IdsFile) {
        let table_uid: Uid = "t_aaaaaa".parse().unwrap();
        let column_uid: Uid = "c_aaaaaa".parse().unwrap();
        let table = |name| pbps_model::TableName::new("app", name);
        let renamed_table = |from, to| {
            Change::Table(TableChange::RenameTable {
                uid: table_uid.clone(),
                from: table(from),
                to: table(to),
                defaults: vec![],
            })
        };
        let renamed_column = |from: &str, to: &str| {
            Change::Column(ColumnChange::RenameColumn {
                uid: column_uid.clone(),
                table: table("final_table"),
                from: from.into(),
                to: to.into(),
                table_was: Some(table("original_table")),
            })
        };
        let changes = ChangeSet {
            changes: vec![
                renamed_table("original_table", "temporary_table"),
                renamed_table("temporary_table", "final_table"),
                renamed_column("original_column", "temporary_column"),
                renamed_column("temporary_column", "final_column"),
            ]
            .into_iter()
            .map(pbps_model::PlannedChange::new)
            .collect(),
        };
        let ids = IdsFile {
            tables: [(table_uid, table("final_table"))].into(),
            columns: [(column_uid, table("final_table").column("final_column"))].into(),
            ..IdsFile::default()
        };
        (changes, ids)
    }
}

#[cfg(test)]
mod certified_fixture {
    include!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../pbps-diff/tests/support/emission.rs"
    ));
}

#[cfg(test)]
mod declaration_source_tests {
    #[test]
    fn validated_source_paths_follow_normalized_routine_identities() {
        let root = std::env::temp_dir().join(format!("pbps-cli-sources-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir(root.as_path().join("schema")).unwrap();
        let file = root.as_path().join("schema/unrelated.yaml");
        std::fs::write(
            &file,
            "function: app.f(int)\ndefinition: (integer) RETURNS integer LANGUAGE sql RETURN 1\n",
        )
        .unwrap();
        let project = pbps_config::Project {
            root: root.as_path().into(),
            config: pbps_config::Config::parse(
                "dialect: postgres\n",
                &root.as_path().join("pbps.yml"),
            )
            .unwrap(),
        };
        let loaded = super::load(&project, &pbps_pg::Postgres::new()).unwrap();
        let key = pbps_model::diagnostic::Declaration::Module("app.f(integer)".parse().unwrap());
        assert_eq!(loaded.sources[&key], file);
        assert!(
            !loaded
                .sources
                .contains_key(&pbps_model::diagnostic::Declaration::Module(
                    "app.f(int)".parse().unwrap()
                ))
        );
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[cfg(test)]
mod command_stack_tests {
    use clap::Parser as _;
    use std::mem::{size_of, size_of_val};

    // clap's generated constructors need larger frames than their final values.
    // x86_64 Linux: Command is 128 bytes with Intent and Plan boxed; their
    // payloads are 8 versus 192 (Intent) and about 200 (Plan, once `--assert`
    // joined its flags: Command was 224 unboxed and failed Windows at 248).
    // Windows' Command is larger because paths are wider.
    // Allow that enum size, but check the payload too: another variant can hide
    // its growth. The 128-byte payload budget still rejects unboxing by 64 bytes.
    #[test]
    fn top_level_commands_keep_a_bounded_inline_payload() {
        let bytes = size_of::<super::Command>();
        assert!(
            bytes <= 28 * size_of::<usize>(),
            "Command grew to {bytes} bytes; box large command arguments"
        );
        let cli =
            super::Cli::try_parse_from(["pbps", "intent", "--drop", "app.t.a", "reason"]).unwrap();
        let super::Command::Intent(args) = cli.command else {
            panic!("expected intent command");
        };
        let bytes = size_of_val(&args);
        assert!(
            bytes <= 16 * size_of::<usize>(),
            "Intent payload grew to {bytes} bytes; box large command arguments"
        );
        let cli = super::Cli::try_parse_from([
            "pbps", "plan", "--assert", "a.sql", "--assert", "b.sql", "--format", "json",
        ])
        .unwrap();
        let super::Command::Plan(args) = cli.command else {
            panic!("expected plan command");
        };
        // Boxing must not change what parses: the flag stays repeatable.
        assert_eq!(args.assertions.len(), 2);
        let bytes = size_of_val(&args);
        assert!(
            bytes <= 16 * size_of::<usize>(),
            "Plan payload grew to {bytes} bytes; box large command arguments"
        );
    }

    // x86_64 Linux: StateCommand is 80 bytes boxed versus 176 unboxed. This
    // 128-byte bound passed on Windows too and rejects unboxing by 48 bytes.
    #[test]
    fn nested_state_commands_keep_a_bounded_inline_payload() {
        let bytes = size_of::<super::StateCommand>();
        assert!(
            bytes <= 16 * size_of::<usize>(),
            "StateCommand grew to {bytes} bytes; box large command arguments"
        );
    }
}

fn offline_order_outcome<T>(
    json: bool,
    order: Result<T, pbps_diff::order::finish::FinishError>,
) -> anyhow::Result<T> {
    output::or_unanswerable("plan", json, "plan.unorderable", order.map_err(Into::into))
}

fn connected_plan_outcome(
    json: bool,
    planned: anyhow::Result<()>,
    carried: Vec<output::Finding>,
) -> anyhow::Result<()> {
    output::or_unanswerable_beside("plan", json, "plan.failed", planned, carried)
}

#[cfg(test)]
mod final_order_test;
#[cfg(test)]
use final_order_test::final_order_refusal;

#[cfg(test)]
mod final_order_envelope_tests {
    use super::*;
    use pbps_diff::order::finish::FinishError;

    fn json_from_child(
        test: &str,
        map: impl FnOnce() -> anyhow::Error,
    ) -> Option<serde_json::Value> {
        let child_marker = "PBPS_TEST_FINAL_ORDER_ENVELOPE_CHILD";
        if std::env::var_os(child_marker).is_some() {
            let error = map();
            assert!(error.is::<FinishError>(), "{error:#}");
            return None;
        }
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", test, "--nocapture"])
            .env(child_marker, "1")
            .output()
            .unwrap();
        let stdout = String::from_utf8(output.stdout).unwrap();
        assert!(output.status.success(), "{stdout} {:?}", output.stderr);
        let start = stdout.find('{').expect("the command emitted a JSON object");
        let end = stdout.rfind('}').unwrap();
        Some(serde_json::from_str(&stdout[start..=end]).unwrap())
    }

    #[test]
    fn offline_final_order_reports_plan_unorderable() {
        if let Some(report) = json_from_child(
            "final_order_envelope_tests::offline_final_order_reports_plan_unorderable",
            || offline_order_outcome::<()>(true, Err(final_order_refusal())).unwrap_err(),
        ) {
            let finding = &report["findings"][0];
            assert_eq!(finding["id"], "plan.unorderable");
            let message = finding["message"].as_str().unwrap();
            assert!(
                message.contains("app.first") && message.contains("app.second"),
                "{message}"
            );
        }
        let error = offline_order_outcome::<()>(false, Err(final_order_refusal())).unwrap_err();
        assert!(error.is::<FinishError>());
    }

    #[test]
    fn connected_final_order_reports_plan_failed_and_preserves_warnings() {
        if let Some(report) = json_from_child(
            "final_order_envelope_tests::connected_final_order_reports_plan_failed_and_preserves_warnings",
            || {
                connected_plan_outcome(
                    true,
                    Err(final_order_refusal().into()),
                    vec![output::Finding::warning(
                        "fixture.warning",
                        "earlier warning",
                    )],
                )
                .unwrap_err()
            },
        ) {
            assert_eq!(report["findings"][0]["id"], "plan.failed");
            assert_eq!(report["findings"][1]["id"], "fixture.warning");
            let message = report["findings"][0]["message"].as_str().unwrap();
            assert!(
                message.contains("app.first") && message.contains("app.second"),
                "{message}"
            );
        }
    }
}
