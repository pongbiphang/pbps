//! First-run project creation (SPEC §14.2).
//!
//! `init` is deliberately separate from ordinary project discovery: it creates
//! the file discovery is looking for. More importantly, it stages a complete,
//! loadable project before making any of it visible. Onboarding is where a
//! network failure, an invalid path, or a loader mismatch is most likely; none
//! of those should leave a directory that merely looks initialized.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, bail};
use clap::Args;
use pbps_config::{Config, ConfigError, DialectName, Environment, Hooks, Project, Unmanaged};
use pbps_model::{IdsFile, Schema};

use crate::{context, db, paths::absolute};

/// Parses `--dialect` from [`DialectName::ALL`] so adding a fourth engine
/// cannot leave `init` accepting a stale hard-coded list.
#[derive(Clone, Debug)]
struct DialectParser;

impl clap::builder::TypedValueParser for DialectParser {
    type Value = DialectName;

    fn parse_ref(
        &self,
        cmd: &clap::Command,
        arg: Option<&clap::Arg>,
        value: &std::ffi::OsStr,
    ) -> Result<Self::Value, clap::Error> {
        // clap refuses a name outside the list, with its own message; the
        // lookup after it cannot miss, and says so without a panic if it does.
        let raw = clap::builder::PossibleValuesParser::new(
            DialectName::ALL.iter().map(|dialect| dialect.as_str()),
        )
        .parse_ref(cmd, arg, value)?;
        DialectName::ALL
            .iter()
            .copied()
            .find(|dialect| dialect.as_str() == raw)
            .ok_or_else(|| clap::Error::new(clap::error::ErrorKind::InvalidValue).with_cmd(cmd))
    }

    fn possible_values(
        &self,
    ) -> Option<Box<dyn Iterator<Item = clap::builder::PossibleValue> + '_>> {
        Some(Box::new(DialectName::ALL.iter().map(|dialect| {
            clap::builder::PossibleValue::new(dialect.as_str())
        })))
    }
}

/// Arguments for `pbps init`.
#[derive(Debug, Args)]
pub struct InitArgs {
    /// Database dialect for the new project
    #[arg(long, default_value = DialectName::Mssql.as_str(), value_parser = DialectParser)]
    dialect: DialectName,

    /// Add this named environment to pbps.yml
    #[arg(long, conflicts_with = "from")]
    env: Option<String>,

    /// Adopt this environment now by reverse-generating its declarations
    #[arg(long, value_name = "ENVIRONMENT")]
    from: Option<String>,

    /// Environment variable holding the connection string or SQLite database path (defaults to <ENV>_CONN)
    #[arg(long, value_name = "VARIABLE")]
    url_env: Option<String>,
}

/// Owns the staging tree until it has been installed.
///
/// Staging holds a complete project — pbps.yml, the identity file and every
/// declaration — inside the user's root, so a failure that leaves one behind
/// puts a second, invisible project beside theirs. Making that a `Drop` rather
/// than a line before each `return` is what keeps a later `?` from becoming the
/// one path that strands it: `preview` already was.
struct Staging(PathBuf);

impl Staging {
    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        // `commit` removes the tree itself on both of its paths, so on the
        // ordinary run this finds nothing and the error is the right thing to
        // discard.
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Keeps `schema/` in git when it holds no declarations yet.
const GITKEEP: &str = ".gitkeep";

/// What `commit` found where the declaration directory goes, so a rollback can
/// put back exactly what it displaced.
enum Displaced {
    Nothing,
    EmptyDirectory,
    /// The directory held only an empty `.gitkeep`, the file init writes
    /// itself. Nothing of the user's is in it, so putting it back is writing
    /// the same empty file again.
    GitKeep,
}

struct Prepared {
    schema: Schema,
    ids: IdsFile,
    config: Config,
    config_text: String,
    warnings: Vec<String>,
    unmanaged: Vec<pbps_db::catalog::UnmanagedModule>,
    /// Carried out of the pull so the staged declarations say which routines
    /// the adopted database lets `PUBLIC` execute — without it, the first
    /// plan this project produces closes them (ADR-0010 §5).
    public_execute: pbps_model::PublicExecute,
    /// The permissions the model cannot hold, carried for the same reason
    /// `cmd_pull` reports them (#308).
    ///
    /// Without them `init --from` writes declarations that silently omit a
    /// column-level grant or a `WITH GRANT OPTION`, prints a successful setup
    /// and suggests `baseline` — which then refuses the same database on the
    /// same facts (DECISIONS 95, 97, 110). Reported here, the adoption says
    /// what it could not take with it while the user is still looking at it.
    unexpressible: Vec<pbps_db::catalog::Unexpressible>,
}

/// Creates a project at `root` without requiring one to exist already.
pub fn cmd_init(root: &Path, args: &InitArgs) -> anyhow::Result<()> {
    let root = absolute(root)?;
    let dialect = args.dialect;

    let environment = args.from.as_ref().or(args.env.as_ref());
    if args.url_env.is_some() && environment.is_none() {
        bail!(
            "--url-env needs an environment; pass --env {} or --from {}",
            crate::report::placeholder("name"),
            crate::report::placeholder("name")
        );
    }
    if let Some(name) = environment {
        validate_environment_name(name)?;
    }
    let url_env = match environment {
        Some(name) => Some(match &args.url_env {
            Some(var) => var.clone(),
            None => default_url_env(name)?,
        }),
        None => None,
    };
    if let Some(var) = &url_env {
        validate_variable_name(var)?;
    }

    match Project::discover(&root) {
        Ok(project) => bail!(
            "`{}` is already inside the pbps project rooted at `{}`",
            root.display(),
            project.root.display()
        ),
        Err(ConfigError::NotFound { .. }) => {}
        Err(error) => return Err(error.into()),
    }
    refuse_existing(&root)?;

    let mut environments = BTreeMap::new();
    if let (Some(name), Some(var)) = (environment, &url_env) {
        environments.insert(
            name.clone(),
            Environment {
                url_env: var.clone(),
                description: None,
                resolve_with: None,
                fingerprint_key_env: None,
                fingerprint_key_file: None,
                rehearse: None,
            },
        );
    }
    let config = Config {
        dialect,
        databases: None,
        trusted_roles: Default::default(),
        pin_type_routines: false,
        schema_dir: PathBuf::from("schema"),
        ids_dir: None,
        environments,
        hooks: Hooks::default(),
        unmanaged: Unmanaged::Ignore,
        dev: None,
        resolvers: BTreeMap::new(),
        resolve_with: None,
        // Left to the default: a new project has no reference data yet, and a
        // number written into every generated pbps.yml is one more line to
        // explain in the first hour.
        max_data_rows: None,
        // The default bound suits a new project.
        max_preflight_copy_mb: None,
        // Like the line on `max_data_rows`: the default is twice the newest partition's
        // width, and a new project has no partitioned table to be ahead of.
        partition_runway: None,
        policies: None,
        consumers: Default::default(),
    };
    let config_text = render_config(&config);

    let (schema, ids, warnings, unmanaged, onboarding_notices, public_execute, unexpressible) =
        match (&args.from, &url_env) {
            (Some(_), Some(var)) => {
                let connection = std::env::var(var).with_context(|| {
                format!(
                    "cannot adopt the database because ${var} is not set.\nExport it, then run the same `pbps init --from ...` command again."
                )
            })?;
                // One record for every leave-out of this adoption: what a later pass answers for
                // (the keys to a table an earlier one took out) is read from it.
                let mut taken_out = crate::adopt::TakenOut::default();
                let mut pulled = db::runtime()?.block_on(async {
                    let mut conn =
                        pbps_db::Conn::connect(db::driver_for(config.dialect), &connection).await?;
                    let mut pulled =
                        crate::engine::introspect(&mut conn, crate::engine::Read::Snapshot).await?;
                    // As `pull` does without its flag: pg_partman's parents
                    // are declared with external partitions (#1533).
                    // `init` has no recorded identity to protect, so nothing here is refused.
                    crate::adopt::hand_over_external_partitions(
                        &mut conn,
                        &mut pulled,
                        &[],
                        &mut taken_out,
                    )
                    .await?;
                    Ok::<_, anyhow::Error>(pulled)
                })?;
                // As `pull` does, and before identities are minted for it:
                // what `validate` would refuse is left out and named, rather
                // than refusing the whole adoption over it (#902).
                // `init` selects no extension (it has no `--extension`), so
                // every package is unmanaged: a table of a type one provides
                // goes first, so its triggers follow it through the one
                // cleanup below (DEC-2447.12).
                crate::adopt::leave_out_unmanaged_providers(
                    &mut pulled,
                    &Default::default(),
                    &mut taken_out,
                );
                crate::adopt::leave_out_what_validate_refuses(
                    &mut pulled,
                    crate::dialect_for(config.dialect).as_ref(),
                    &mut taken_out,
                );
                crate::adopt::leave_out_cluster_roles_without_grants(
                    &mut pulled,
                    crate::dialect_for(config.dialect).as_ref(),
                );
                pulled
                    .onboarding_notices
                    .extend(crate::adopt::select_extensions(
                        &mut pulled.schema,
                        &Default::default(),
                    )?);
                let ids = mint_ids(&pulled.schema, &root)?;
                (
                    pulled.schema,
                    ids,
                    pulled
                        .warnings
                        .into_iter()
                        .chain(pulled.catalog_notices)
                        .collect(),
                    pulled.unmanaged_modules,
                    pulled.onboarding_notices,
                    pulled.public_execute,
                    pulled.unexpressible,
                )
            }
            (None, _) => (
                Schema::default(),
                IdsFile::default(),
                Vec::new(),
                Vec::new(),
                Vec::new(),
                Default::default(),
                Vec::new(),
            ),
            (Some(_), None) => unreachable!("--from always resolves a url variable"),
        };

    let prepared = Prepared {
        schema,
        ids,
        config,
        config_text,
        warnings,
        unmanaged,
        public_execute,
        unexpressible,
    };
    for notice in &onboarding_notices {
        eprintln!("warning: {}", notice);
    }
    for warning in &prepared.warnings {
        eprintln!("warning: {warning}");
    }
    // Every one of them, unfiltered, as `cmd_pull` reports them: this command
    // is writing the declarations rather than comparing them, so there is no
    // managed set yet for one to be somebody else's business (DECISIONS 176).
    for u in &prepared.unexpressible {
        eprintln!("warning: {}", u.what);
    }
    if !prepared.unmanaged.is_empty() {
        eprintln!(
            "note: {} object(s) in this database cannot be managed:",
            prepared.unmanaged.len()
        );
        for module in &prepared.unmanaged {
            eprintln!(
                "  {} {} — {}",
                module.kind,
                pbps_model::escape::Escaped(&module.target.to_string()),
                module.why
            );
        }
        eprintln!("  They are left untouched and do not appear in any plan.");
    }
    let stage = Staging(stage_project(&root, &prepared)?);
    preview(&root, stage.path())?;
    commit(&root, stage.path())?;

    println!("Initialized pbps project at `{}`.", root.display());
    let left_out = prepared.warnings.len() + prepared.unexpressible.len();
    if left_out > 0 {
        println!("{left_out} catalog item(s) could not be expressed; see the warnings above.");
    }
    if !prepared.unmanaged.is_empty() {
        println!(
            "{} module(s) were inventoried as unmanaged; pbps will leave them untouched.",
            prepared.unmanaged.len()
        );
    }
    match environment {
        Some(name) => {
            println!("Next: `pbps validate`");
            if args.from.is_some() {
                // The suggestion has to account for what was just reported:
                // `baseline` refuses a database holding a permission the
                // model cannot express (DECISIONS 110), so sending the user
                // straight to it would be sending them to the same refusal
                // on the same facts, one command later (#308).
                // Not the whole list: `baseline` refuses over the ones its
                // own cut keeps — a role the identity file manages, on a
                // securable inside the managed set (DECISIONS 176) — and the
                // generated config leaves everything else unmanaged. Telling
                // the operator to settle a `WITH GRANT OPTION` on somebody
                // else's materialized view would send them to revoke a
                // privilege that never reaches a plan.
                let settle = crate::deploy::permissions_the_managed_set_keeps(
                    &prepared.unexpressible,
                    &prepared.ids,
                    &crate::deploy::managed_modules(None, Some(&prepared.schema)),
                );
                let environment_arg = crate::report::env_arg(name);
                if settle.is_empty() {
                    println!(
                        "Then commit the generated files and initialize this database's ledger:\n  `pbps baseline --env {environment_arg} --reason initial-adoption`\nAfter editing a declaration, run `pbps plan --env {environment_arg} --out plan.json --sql plan.sql`."
                    );
                } else {
                    println!(
                        "Then settle the {} permission(s) above — `baseline` refuses a database holding one the declarations cannot express — and initialize this database's ledger:\n  `pbps baseline --env {environment_arg} --reason initial-adoption`\nAfter editing a declaration, run `pbps plan --env {environment_arg} --out plan.json --sql plan.sql`.",
                        settle.len()
                    );
                }
            } else {
                println!(
                    "To adopt the existing database first, run `pbps pull --env {environment_arg}`; otherwise add declarations under `schema/`.",
                    environment_arg = crate::report::env_arg(name)
                );
            }
        }
        None => println!(
            "Next: add declarations under `schema/`, then run `pbps validate` and `pbps plan`."
        ),
    }
    Ok(())
}

fn refuse_existing(root: &Path) -> anyhow::Result<()> {
    let config = root.join(pbps_config::CONFIG_FILE);
    if config.exists() {
        bail!(
            "`{}` already exists; this project is already initialized",
            config.display()
        );
    }
    // Before the claim creates `.pbps`: `create_dir_all` would follow a link
    // there and put the identity files outside the project (#2804).
    crate::ids_store::refuse_linked_ids_dir(root, &root.join(pbps_config::DEFAULT_IDS_DIR))?;
    // Whether anything is there at all, not whether it is empty: creating this
    // directory is the claim on the root (see `commit`), so another init's
    // leftover or a user's own directory must stop this one.
    let ids = root.join(pbps_config::DEFAULT_IDS_DIR);
    if std::fs::symlink_metadata(&ids).is_ok() {
        bail!(
            "`{}` already exists; init will not overwrite project data",
            ids.display()
        );
    }
    let schema = root.join("schema");
    if schema.is_dir() {
        // A lone, empty `.gitkeep` is the file init writes itself, so refusing
        // it would block the very layout init is about to produce. The
        // emptiness is the whole tolerance: a `.gitkeep` someone wrote into
        // holds their content, and init replaces this file with its own.
        for entry in std::fs::read_dir(&schema)? {
            let entry = entry?;
            if entry.file_name() == GITKEEP
                && entry.metadata().map(|m| m.len() == 0).unwrap_or(false)
            {
                continue;
            }
            bail!(
                "`{}` is not empty (it contains `{}`); init will not overwrite project data",
                schema.display(),
                entry.path().display()
            );
        }
    }
    if schema.exists() && !schema.is_dir() {
        bail!("`{}` exists but is not a directory", schema.display());
    }
    Ok(())
}

fn default_url_env(name: &str) -> anyhow::Result<String> {
    let mut out = String::with_capacity(name.len() + 5);
    for ch in name.chars() {
        match ch {
            'a'..='z' => out.push(ch.to_ascii_uppercase()),
            'A'..='Z' | '0'..='9' | '_' => out.push(ch),
            '-' => out.push('_'),
            _ => bail!("environment name `{name}` cannot be converted to a variable name"),
        }
    }
    out.push_str("_CONN");
    Ok(out)
}

fn validate_environment_name(name: &str) -> anyhow::Result<()> {
    let mut chars = name.chars();
    if !matches!(chars.next(), Some('a'..='z' | 'A'..='Z'))
        || !chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
    {
        bail!(
            "environment name `{name}` must start with a letter and contain only letters, digits, `_` or `-`"
        );
    }
    Ok(())
}

fn validate_variable_name(name: &str) -> anyhow::Result<()> {
    let mut chars = name.chars();
    if !matches!(chars.next(), Some('a'..='z' | 'A'..='Z' | '_'))
        || !chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
    {
        bail!(
            "environment variable `{name}` must start with a letter or `_` and contain only letters, digits or `_`"
        );
    }
    Ok(())
}

fn render_config(config: &Config) -> String {
    let mut out = format!(
        "# Generated by pbps {}; config schema 1.\ndialect: {}\n",
        env!("CARGO_PKG_VERSION"),
        config.dialect
    );
    // Named explicitly even though it is the default, so the project file says
    // where the identity tree lives.
    out.push_str(&format!("ids_dir: {}\n", pbps_config::DEFAULT_IDS_DIR));
    if !config.environments.is_empty() {
        out.push_str("environments:\n");
        for (name, environment) in &config.environments {
            out.push_str(&format!(
                "  {}:\n    url_env: {}\n",
                yaml_string(name),
                yaml_string(&environment.url_env)
            ));
        }
    }
    out
}

/// JSON string syntax is a valid YAML double-quoted scalar. Always quoting the
/// generated values is simpler and safer than maintaining a second copy of the
/// declaration renderer's null/bool/number detection here.
fn yaml_string(value: &str) -> String {
    serde_json::to_string(value).expect("serializing a string cannot fail")
}

fn mint_ids(schema: &Schema, root: &Path) -> anyhow::Result<IdsFile> {
    // Like a first `pbps pull` into a project without identities: init only
    // creates new projects. Render every blocker rather than count them; an
    // empty baseline with no intents makes
    // every *other* blocker kind unreachable, but `UnrepresentableName`
    // depends only on what the database handed back, and `init --from` is
    // exactly the second place that can happen (issue #108).
    pbps_diff::resolve(schema, &IdsFile::default(), &[], &context(root)?)
        .map(|resolved| resolved.ids)
        .map_err(|blockers| {
            anyhow::anyhow!(
                "init could not mint identities for the pulled schema:\n{}",
                crate::report::blockers(&blockers)
            )
        })
}

fn stage_project(root: &Path, prepared: &Prepared) -> anyhow::Result<PathBuf> {
    prepared
        .ids
        .validate()
        .context("cannot stage inconsistent identities")?;
    std::fs::create_dir_all(root)
        .with_context(|| format!("cannot create project directory `{}`", root.display()))?;
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let stage = root.join(format!(".pbps-init-{}-{nonce}", std::process::id()));
    let schema_dir = stage.join(&prepared.config.schema_dir);
    std::fs::create_dir_all(&schema_dir)
        .with_context(|| format!("cannot create staging directory `{}`", schema_dir.display()))?;

    let result = (|| -> anyhow::Result<()> {
        // git tracks files, not directories, so a project initialized with no
        // declarations would lose `schema/` on the first clone and every
        // command would then fail on a directory the user never deleted. The
        // loader only reads `.yml`/`.yaml`, so this file is invisible to it.
        std::fs::write(schema_dir.join(GITKEEP), "")
            .with_context(|| format!("cannot stage `{}`", schema_dir.join(GITKEEP).display()))?;

        crate::adopt::write_declarations(&schema_dir, &prepared.schema, &prepared.public_execute)?;
        std::fs::write(stage.join(pbps_config::CONFIG_FILE), &prepared.config_text)
            .context("cannot stage pbps.yml")?;
        // Validate from the serialized files, not the values that produced
        // them. This catches renderer/loader drift before the project appears.
        let project = Project::load(&stage.join(pbps_config::CONFIG_FILE))?;
        // The whole list, not the half this function used to enumerate: the
        // roles and rows a `pull --data` writes are checked by the checks that
        // own them, and a staged project that `pbps validate` would reject is
        // one this command must not leave behind (DECISIONS 141).
        let dialect = crate::dialect_for(project.config.dialect);
        let loaded = crate::adopt::check_staged(&project.schema_dir(), dialect.as_ref())?;
        // The generated `pbps.yml` sets no rule to `error`, so this refuses
        // nothing today; it is here so that the adoption and `validate` draw
        // the same line whatever the default rules become (DEC-919.1).
        for f in crate::adopt::refuse_policy_errors(&project, &loaded, dialect.as_ref())? {
            eprintln!("{}: {}", f.severity_word(), f.message);
        }
        if loaded.schema != prepared.schema {
            bail!("the staged declarations do not round-trip to the pulled schema");
        }
        // The identities go into the tree the declarations mirror, decided and
        // checked by the same writer `plan` uses, and read back from the files.
        crate::ids_store::plan(
            &project,
            &prepared.ids,
            &loaded.declared_paths(&project.schema_dir())?,
        )?
        .apply()?;
        let ids = crate::ids_store::read_opt(&project)?.unwrap_or_default();
        if ids != prepared.ids {
            bail!("the staged identity tree does not round-trip");
        }
        Ok(())
    })();

    if let Err(error) = result {
        let _ = std::fs::remove_dir_all(&stage);
        return Err(error);
    }
    Ok(stage)
}

fn preview(root: &Path, stage: &Path) -> anyhow::Result<()> {
    println!("Files to create:");
    let mut files = Vec::new();
    collect_files(stage, &mut files)?;
    files.sort();
    for path in files {
        let relative = path.strip_prefix(stage).unwrap_or(&path);
        println!("  {}", root.join(relative).display());
    }
    Ok(())
}

fn collect_files(dir: &Path, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            collect_files(&path, out)?;
        } else {
            out.push(path);
        }
    }
    Ok(())
}

/// Commits the staged tree with pbps.yml last.
///
/// Discovery treats pbps.yml as the marker that a project exists. Moving that
/// marker last means another process can observe either no project or the whole
/// project, never a config pointing at files that have not arrived yet.
fn commit(root: &Path, stage: &Path) -> anyhow::Result<()> {
    // Introspection may take minutes. Anything that appeared while it was
    // running belongs to the user or another init and must win. This recheck
    // catches directories and declarations; the file installs below are also
    // atomic no-replace operations, closing the race after this check.
    if let Err(error) = refuse_existing(root) {
        let _ = std::fs::remove_dir_all(stage);
        return Err(error.context("the project changed while init was preparing its output"));
    }

    let final_schema = root.join("schema");
    let staged_schema = stage.join("schema");
    let staged_ids = stage.join(pbps_config::DEFAULT_IDS_DIR);
    let final_ids = root.join(pbps_config::DEFAULT_IDS_DIR);

    // The identity directory is created first and released last: creating it
    // is the exclusive claim on this root. The recheck above cannot serialize two inits on its
    // own, because `rename` of a directory replaces an existing *empty* one on
    // Unix — both would believe they owned `schema`, and the loser's rollback
    // would delete the winner's declarations. `create_dir` fails when the
    // directory exists, atomically, which stops the loser here, before it has
    // touched anything; the tree's files then arrive by no-replace link.
    if let Err(error) = claim_identity_dir(&staged_ids, &final_ids) {
        let _ = std::fs::remove_dir_all(stage);
        return Err(error);
    }

    let mut displaced = Displaced::Nothing;
    let mut schema_moved = false;
    let result = (|| -> anyhow::Result<()> {
        if final_schema.is_dir() {
            let keep = final_schema.join(GITKEEP);
            // `refuse_existing` has already established that an empty
            // `.gitkeep` is the only thing this directory may hold, so removing
            // it removes a file init writes itself. A failure here needs no
            // branch: `remove_dir` below then reports the real obstacle.
            displaced = if keep.is_file() {
                let _ = std::fs::remove_file(&keep);
                Displaced::GitKeep
            } else {
                Displaced::EmptyDirectory
            };
            if let Err(source) = std::fs::remove_dir(&final_schema) {
                // The directory may have changed after the initial emptiness
                // check. Never remove its contents: they belong to the user.
                return Err(anyhow::Error::new(source).context(format!(
                    "cannot replace the empty declaration directory `{}`",
                    final_schema.display()
                )));
            }
        }

        std::fs::rename(&staged_schema, &final_schema).with_context(|| {
            format!(
                "cannot install declarations at `{}`",
                final_schema.display()
            )
        })?;
        schema_moved = true;

        install_file_no_replace(
            stage.join(pbps_config::CONFIG_FILE),
            &root.join(pbps_config::CONFIG_FILE),
        )?;
        Ok(())
    })();

    if let Err(error) = result {
        if schema_moved {
            let _ = std::fs::remove_dir_all(&final_schema);
        }
        match &displaced {
            Displaced::Nothing => {}
            Displaced::EmptyDirectory => {
                let _ = std::fs::create_dir(&final_schema);
            }
            Displaced::GitKeep => {
                let _ = std::fs::create_dir(&final_schema);
                let _ = std::fs::write(final_schema.join(GITKEEP), "");
            }
        }
        // Released last, so no other init can reach the schema move while this
        // rollback is undoing it.
        let _ = std::fs::remove_dir_all(&final_ids);
        let _ = std::fs::remove_dir_all(stage);
        return Err(error);
    }
    if let Err(error) = std::fs::remove_dir_all(stage) {
        eprintln!(
            "warning: project is complete, but staging directory `{}` could not be removed: {error}",
            stage.display()
        );
    }
    Ok(())
}

/// Claims `final_ids` by creating it, then installs the staged tree's files into
/// it. The directory is created even when the tree is empty: the claim is the
/// point. On any failure after the claim the directory is removed again: the
/// guard owns the claim, so a step added between the claim and the end cannot
/// leave it behind (a retry of `init` would refuse it as existing user data).
fn claim_identity_dir(staged: &Path, final_ids: &Path) -> anyhow::Result<()> {
    if let Some(parent) = final_ids.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("cannot create `{}`", parent.display()))?;
    }
    std::fs::create_dir(final_ids).map_err(|e| {
        let what = if e.kind() == std::io::ErrorKind::AlreadyExists {
            format!(
                "refusing to replace `{}`; it appeared while init was preparing its output",
                final_ids.display()
            )
        } else {
            format!("cannot create `{}`", final_ids.display())
        };
        anyhow::Error::new(e).context(what)
    })?;
    // Only a directory this call created is claimed; one that already existed
    // was refused above and is never removed.
    let mut guard = crate::ids_store::Staged::default();
    guard.claim(final_ids);
    let result = (|| -> anyhow::Result<()> {
        let mut files = Vec::new();
        if staged.is_dir() {
            collect_files(staged, &mut files)
                .with_context(|| format!("cannot list the staged `{}`", staged.display()))?;
        }
        for source in &files {
            let rel = source.strip_prefix(staged)?;
            let destination = final_ids.join(rel);
            if let Some(parent) = destination.parent() {
                std::fs::create_dir_all(parent)?;
            }
            install_file_no_replace(source, &destination)?;
        }
        Ok(())
    })();
    guard.settle(result)
}

/// Installs one staged file without ever replacing an existing destination.
///
/// Staging lives under the project root, so source and destination are on one
/// filesystem. A hard link is therefore an atomic create-if-absent on Unix and
/// Windows; unlike `rename`, it fails when another process created the target
/// during introspection. The staging link is removed with the staging tree once
/// every destination is installed.
fn install_file_no_replace(source: impl AsRef<Path>, destination: &Path) -> anyhow::Result<()> {
    let source = source.as_ref();
    std::fs::hard_link(source, destination).map_err(|source_error| {
        // The kind is the only honest witness. Probing `destination.exists()`
        // is both racy and wrong for the other failures: a filesystem with no
        // hard links (exFAT, SMB without the unix extensions) or an EPERM would
        // have been reported as an existing file that is not there.
        let context = if source_error.kind() == std::io::ErrorKind::AlreadyExists {
            format!(
                "refusing to replace `{}`; it appeared while init was preparing its output",
                destination.display()
            )
        } else {
            format!(
                "cannot install `{}` at `{}`.\ninit installs files with a hard link so that it can never replace existing data; a filesystem that does not support one cannot be initialized in place.",
                source.display(),
                destination.display()
            )
        };
        anyhow::Error::new(source_error).context(context)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn environment_names_have_deterministic_connection_variables() {
        assert_eq!(default_url_env("prod").unwrap(), "PROD_CONN");
        assert_eq!(default_url_env("qa-east").unwrap(), "QA_EAST_CONN");
    }

    #[test]
    fn unsafe_yaml_names_are_rejected() {
        assert!(validate_environment_name("prod: hacked").is_err());
        assert!(validate_environment_name("9prod").is_err());
        assert!(validate_variable_name("PROD-CONN").is_err());
    }

    #[test]
    fn generated_config_carries_tool_and_schema_versions() {
        let mut environments = BTreeMap::new();
        environments.insert(
            "null".to_owned(),
            Environment {
                url_env: "null".to_owned(),
                description: None,
                resolve_with: None,
                fingerprint_key_env: None,
                fingerprint_key_file: None,
                rehearse: None,
            },
        );
        let config = Config {
            dialect: DialectName::Mssql,
            databases: None,
            trusted_roles: Default::default(),
            pin_type_routines: false,
            schema_dir: PathBuf::from("schema"),
            ids_dir: None,
            environments,
            hooks: Hooks::default(),
            unmanaged: Unmanaged::Ignore,
            dev: None,
            resolvers: BTreeMap::new(),
            resolve_with: None,
            max_data_rows: None,
            max_preflight_copy_mb: None,
            partition_runway: None,
            policies: None,
            consumers: Default::default(),
        };
        let text = render_config(&config);
        assert!(text.contains(env!("CARGO_PKG_VERSION")), "{text}");
        assert!(text.contains("config schema 1"), "{text}");
        let parsed = Config::parse(&text, Path::new("pbps.yml")).unwrap();
        assert_eq!(parsed.environments["null"].url_env, "null");
        assert!(text.contains("\"null\""), "{text}");
    }

    #[test]
    fn a_parent_component_is_resolved_before_the_project_is_discovered() {
        // `Project::discover` walks this path's ancestors, so a lexical `..`
        // would put the project being escaped from on that walk.
        let root = std::env::temp_dir().join(format!("pbps-init-abs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("a/b")).unwrap();
        let real = root.canonicalize().unwrap();

        let resolved = absolute(&root.join("a/b/../newproj")).unwrap();
        assert_eq!(resolved, real.join("a/newproj"));
        assert!(
            !resolved.components().any(|c| c.as_os_str() == ".."),
            "{resolved:?}"
        );
        // A path that exists resolves to itself, and a genuinely nested one
        // still has the parent on its ancestor walk.
        assert_eq!(absolute(&root.join("a/b")).unwrap(), real.join("a/b"));
        assert_eq!(
            absolute(&root.join("a/b/deep/newproj")).unwrap(),
            real.join("a/b/deep/newproj")
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn staging_is_discarded_unless_it_was_installed() {
        let root = std::env::temp_dir().join(format!("pbps-init-staging-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let stage = root.join(".pbps-init-x");
        std::fs::create_dir_all(&stage).unwrap();
        std::fs::write(stage.join("pbps.yml"), "generated\n").unwrap();

        drop(Staging(stage.clone()));
        assert!(
            !stage.exists(),
            "a complete project must not be left in the user's root"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_link_failure_that_is_not_a_collision_reports_its_own_cause() {
        let root = std::env::temp_dir().join(format!("pbps-init-link-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let destination = root.join("pbps.yml");
        std::fs::write(&destination, "user data\n").unwrap();

        // Source missing and destination present: probing the destination would
        // blame a collision for a failure that is nothing of the kind, which is
        // exactly what a filesystem without hard links would also be told.
        let error = install_file_no_replace(root.join("absent"), &destination).unwrap_err();
        assert!(
            !error.to_string().contains("refusing to replace"),
            "{error:#}"
        );
        assert!(error.to_string().contains("cannot install"), "{error:#}");
        assert_eq!(
            std::fs::read_to_string(&destination).unwrap(),
            "user data\n"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_lone_gitkeep_does_not_look_like_project_data() {
        let root = std::env::temp_dir().join(format!("pbps-init-keep-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("schema")).unwrap();
        std::fs::write(root.join("schema").join(GITKEEP), "").unwrap();
        refuse_existing(&root).expect("init writes this file itself");

        // A `.gitkeep` someone wrote into holds their content, and init would
        // replace it, so it is project data like any other file.
        std::fs::write(root.join("schema").join(GITKEEP), "mine\n").unwrap();
        let error = refuse_existing(&root).unwrap_err();
        assert!(error.to_string().contains("is not empty"), "{error:#}");

        std::fs::write(root.join("schema").join(GITKEEP), "").unwrap();
        std::fs::write(root.join("schema").join("dbo.t.yml"), "table: dbo.t\n").unwrap();
        let error = refuse_existing(&root).unwrap_err();
        assert!(error.to_string().contains("is not empty"), "{error:#}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_rollback_puts_back_the_gitkeep_it_displaced() {
        let root = std::env::temp_dir().join(format!("pbps-init-keep-back-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let stage = root.join(".pbps-init-test");
        std::fs::create_dir_all(stage.join("schema")).unwrap();
        std::fs::create_dir_all(stage.join(".pbps/ids")).unwrap();
        std::fs::write(stage.join(".pbps/ids/x.json"), "generated ids\n").unwrap();
        // No staged pbps.yml, so the install fails after the schema move.
        std::fs::create_dir_all(root.join("schema")).unwrap();
        std::fs::write(root.join("schema").join(GITKEEP), "").unwrap();

        commit(&root, &stage).unwrap_err();
        assert!(
            root.join("schema").join(GITKEEP).is_file(),
            "the rollback must restore the layout it displaced"
        );
        assert!(!root.join(".pbps/ids").exists(), "claim not released");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_destination_that_appeared_is_never_replaced() {
        let root =
            std::env::temp_dir().join(format!("pbps-init-no-replace-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let staged = root.join("staged");
        let destination = root.join("pbps.yml");
        std::fs::write(&staged, "generated\n").unwrap();
        std::fs::write(&destination, "user data\n").unwrap();

        let error = install_file_no_replace(&staged, &destination).unwrap_err();
        assert!(
            error.to_string().contains("refusing to replace"),
            "{error:#}"
        );
        assert_eq!(
            std::fs::read_to_string(&destination).unwrap(),
            "user data\n"
        );
        assert_eq!(std::fs::read_to_string(&staged).unwrap(), "generated\n");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The recheck alone cannot serialize two inits: on Unix `rename` replaces
    /// an existing *empty* directory, so both could pass the recheck and both
    /// move `schema` — then the loser's rollback deletes the directory the
    /// winner had already installed, leaving pbps.yml and `.pbps/ids` with
    /// no `schema/` beside them.
    ///
    /// The staged directory is empty on purpose: that is what plain `pbps init`
    /// produces, and a populated one would make the second `rename` fail with
    /// ENOTEMPTY and hide the race.
    #[test]
    fn a_losing_init_never_removes_the_winners_declarations() {
        let root = std::env::temp_dir().join(format!("pbps-init-two-{}", std::process::id()));
        for round in 0..100 {
            let root = root.join(format!("round-{round}"));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(&root).unwrap();
            // The empty declaration directory init tolerates, which is exactly
            // what makes the directory move replace rather than fail.
            std::fs::create_dir(root.join("schema")).unwrap();

            let stages: Vec<PathBuf> = ["a", "b", "c", "d", "e", "f", "g", "h"]
                .iter()
                .map(|which| {
                    let stage = root.join(format!(".pbps-init-{which}"));
                    std::fs::create_dir_all(stage.join("schema")).unwrap();
                    std::fs::create_dir_all(stage.join(".pbps/ids")).unwrap();
                    std::fs::write(stage.join(".pbps/ids/x.json"), which).unwrap();
                    std::fs::write(stage.join("pbps.yml"), which).unwrap();
                    stage
                })
                .collect();

            let barrier = std::sync::Barrier::new(stages.len());
            let outcomes: Vec<bool> = std::thread::scope(|scope| {
                let handles: Vec<_> = stages
                    .iter()
                    .map(|stage| {
                        let (root, barrier) = (&root, &barrier);
                        scope.spawn(move || {
                            barrier.wait();
                            commit(root, stage).is_ok()
                        })
                    })
                    .collect();
                handles.into_iter().map(|h| h.join().unwrap()).collect()
            });

            assert_eq!(
                outcomes.iter().filter(|ok| **ok).count(),
                1,
                "exactly one init may claim the root, got {outcomes:?}"
            );
            // The winner's project must be whole: the reported failure left
            // pbps.yml and `.pbps/ids` behind with no `schema/`.
            let winner = std::fs::read_to_string(root.join("pbps.yml")).unwrap_or_else(|e| {
                panic!("round {round}: an init succeeded but left no config: {e}")
            });
            assert_eq!(
                std::fs::read_to_string(root.join(".pbps/ids/x.json")).ok(),
                Some(winner),
                "round {round}: the identity file does not belong to the init that won"
            );
            assert!(
                root.join("schema").is_dir(),
                "round {round}: the loser deleted the directory the winner installed"
            );
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_commit_recheck_discards_staging_not_new_user_data() {
        let root =
            std::env::temp_dir().join(format!("pbps-init-commit-race-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let stage = root.join(".pbps-init-test");
        std::fs::create_dir_all(stage.join("schema")).unwrap();
        std::fs::create_dir_all(stage.join(".pbps/ids")).unwrap();
        std::fs::write(stage.join(".pbps/ids/x.json"), "generated ids\n").unwrap();
        std::fs::write(stage.join("pbps.yml"), "generated config\n").unwrap();
        // Simulates a file created while a long catalog read was in progress.
        std::fs::write(root.join("pbps.yml"), "user config\n").unwrap();

        let error = commit(&root, &stage).unwrap_err();
        assert!(error.to_string().contains("project changed"), "{error:#}");
        assert_eq!(
            std::fs::read_to_string(root.join("pbps.yml")).unwrap(),
            "user config\n"
        );
        assert!(!stage.exists(), "staging must be discarded on the race");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A project directory with a staged project beside it, and a directory
    /// outside the project that a link can point at.
    #[cfg(unix)]
    fn linked_fixture(tag: &str) -> (PathBuf, PathBuf, PathBuf) {
        let base = std::env::temp_dir().join(format!("pbps-init-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (root, outside) = (base.join("project"), base.join("outside"));
        std::fs::create_dir_all(&outside).unwrap();
        let stage = root.join(".pbps-init-test");
        std::fs::create_dir_all(stage.join("schema")).unwrap();
        std::fs::create_dir_all(stage.join(".pbps/ids")).unwrap();
        std::fs::write(stage.join(".pbps/ids/x.json"), "generated ids\n").unwrap();
        std::fs::write(stage.join("pbps.yml"), "generated config\n").unwrap();
        (base, root, outside)
    }

    #[cfg(unix)]
    #[test]
    fn init_refuses_an_identity_tree_whose_parent_is_a_symlink_and_writes_nothing() {
        let (base, root, outside) = linked_fixture("linked-parent");
        std::os::unix::fs::symlink(&outside, root.join(".pbps")).unwrap();

        for error in [
            refuse_existing(&root).unwrap_err(),
            commit(&root, &root.join(".pbps-init-test")).unwrap_err(),
        ] {
            let text = format!("{error:#}");
            assert!(text.contains("is a symbolic link"), "{text}");
            assert!(
                text.contains(&root.join(".pbps").display().to_string()),
                "the refusal names the link: {text}"
            );
        }
        assert_eq!(
            std::fs::read_dir(&outside).unwrap().count(),
            0,
            "nothing was written through the link"
        );
        assert!(!root.join("pbps.yml").exists());
        assert!(!root.join("schema").exists());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[cfg(unix)]
    #[test]
    fn init_accepts_an_ordinary_existing_parent_of_the_identity_tree() {
        let (base, root, outside) = linked_fixture("ordinary-parent");
        std::fs::create_dir(root.join(".pbps")).unwrap();
        refuse_existing(&root).unwrap();
        commit(&root, &root.join(".pbps-init-test")).unwrap();
        assert_eq!(
            std::fs::read_to_string(root.join(".pbps/ids/x.json")).unwrap(),
            "generated ids\n"
        );
        assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[cfg(unix)]
    #[test]
    fn init_releases_its_claim_when_the_staged_tree_cannot_be_listed() {
        use std::os::unix::fs::PermissionsExt;
        let root = std::env::temp_dir().join(format!("pbps-init-claim-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let staged = root.join("stage/ids");
        let closed = staged.join("sub");
        std::fs::create_dir_all(&closed).unwrap();
        std::fs::write(closed.join("x.json"), "x").unwrap();
        std::fs::write(staged.join("y.json"), "y").unwrap();
        let final_ids = root.join(".pbps/ids");
        std::fs::set_permissions(&closed, std::fs::Permissions::from_mode(0o000)).unwrap();
        if std::fs::read_dir(&closed).is_ok() {
            // Root ignores permission bits, so the listing cannot be made to fail.
            std::fs::set_permissions(&closed, std::fs::Permissions::from_mode(0o755)).unwrap();
            let _ = std::fs::remove_dir_all(&root);
            return;
        }
        let error = claim_identity_dir(&staged, &final_ids).unwrap_err();
        std::fs::set_permissions(&closed, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(
            format!("{error:#}").contains("cannot list the staged"),
            "{error:#}"
        );
        assert!(!final_ids.exists(), "the claim is released");
        // A second init is not refused as existing user data, and installs.
        claim_identity_dir(&staged, &final_ids).unwrap();
        assert!(final_ids.join("sub/x.json").is_file());
        assert!(final_ids.join("y.json").is_file());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_claim_that_succeeds_keeps_the_directory_and_its_files() {
        let root = std::env::temp_dir().join(format!("pbps-init-claim-ok-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let staged = root.join("stage/ids");
        std::fs::create_dir_all(staged.join("sub")).unwrap();
        std::fs::write(staged.join("sub/x.json"), "x").unwrap();
        let final_ids = root.join(".pbps/ids");
        claim_identity_dir(&staged, &final_ids).unwrap();
        assert!(final_ids.join("sub/x.json").is_file());
        // An empty tree still claims the directory.
        let empty = root.join("none");
        let claimed = root.join("other/ids");
        claim_identity_dir(&empty, &claimed).unwrap();
        assert!(claimed.is_dir());
        // Negative: a directory that is already there is refused and kept.
        let error = claim_identity_dir(&staged, &final_ids).unwrap_err();
        assert!(
            format!("{error:#}").contains("refusing to replace"),
            "{error:#}"
        );
        assert!(
            final_ids.join("sub/x.json").is_file(),
            "the refusal removes nothing"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn init_dialect_parser_tracks_every_dialect_name_and_refuses_unknown() {
        use clap::Parser as _;
        #[derive(Debug, clap::Parser)]
        struct Wrap {
            #[command(flatten)]
            init: InitArgs,
        }
        for &dialect in DialectName::ALL {
            let parsed = Wrap::try_parse_from(["pbps", "--dialect", dialect.as_str()]).unwrap();
            assert_eq!(parsed.init.dialect, dialect);
        }
        // Negative: an unknown dialect is refused and every valid one is named.
        let err = Wrap::try_parse_from(["pbps", "--dialect", "oracle"])
            .unwrap_err()
            .to_string();
        for dialect in DialectName::ALL {
            assert!(err.contains(dialect.as_str()), "{dialect}: {err}");
        }
    }
}
