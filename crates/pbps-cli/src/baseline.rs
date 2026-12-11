//! Where "the current state" comes from.
//!
//! Attribute changes (type, nullability, …) can only be computed against a
//! baseline, and the identity file deliberately stores only uid-to-name, from
//! which attributes cannot be derived. There are three sources, in this order of
//! precedence:
//!
//! 1. `--base <file>`: an explicitly named state snapshot. It is **never read or
//!    written automatically** — it is an escape hatch for environments without
//!    git (export-style checkouts, air-gapped archives), not a second artifact to
//!    maintain.
//! 2. A revision in git (`HEAD` by default). What the baseline is stays obvious,
//!    and `--since v1.2.0` reads as "since that release".
//! 3. An empty baseline. Everything is listed as newly created, which is correct
//!    on a first run but dangerous if mistaken for a real plan, so it is always
//!    said out loud.
//!
//! Whichever it is, anything computed offline is a **preview**. A plan that is
//! actually going to be applied to an environment must be based on that
//! environment's database as queried (Phase 3).

pub(crate) mod ancestry;
pub(crate) mod git_objects;

use anyhow::Context as _;
use std::path::{Path, PathBuf};
use std::process::Command;

use pbps_config::Project;
use pbps_model::{IdsFile, Schema, StateSnapshot, ValidIds};

#[derive(Debug, Clone)]
pub enum Source {
    File(PathBuf),
    Git { rev: String },
    Empty,
}

/// A baseline state, together with a human-readable note about where it came
/// from.
///
/// Identity and state have to travel together: without the ids, uid matching is
/// impossible and a rename degrades into a drop plus an add.
pub struct Baseline {
    pub schema: Schema,
    pub ids: ValidIds,
    /// The annotations that travelled beside that revision's declarations.
    ///
    /// `depends_on:` supplies ordering edges the identifier scan cannot find,
    /// so rebuilding the baseline without them can fail on valid declarations.
    /// Git baselines read them from historical files. State-file baselines read
    /// the snapshot's recorded edges. Both carry the historical declaration side.
    pub hints: pbps_model::Hints,
    /// What the baseline's objects were declared as when last written, where
    /// the baseline is a recorded state (ADR-0009 §2.2, ADR-0013 §4). A git
    /// baseline *is* declarations, so it records nothing here and is compared
    /// as it is.
    pub declared: pbps_model::Declared,
    pub description: String,
    /// Provenance for plan-time consumer retirement evidence, not a schema input.
    pub git_sha: Option<pbps_model::Text>,
    /// An empty baseline has to be flagged, or "everything is new" reads as a
    /// real plan.
    pub is_empty_fallback: bool,
    /// A git revision that declares objects but records no identity for any of
    /// them is, for identities, an empty baseline: every object reads as new
    /// and a rename recorded since is not followed. It is said, not refused,
    /// because the ordinary first use is exactly this revision: YAML written
    /// and committed before the first `plan` (DEC-3406.4).
    pub records_no_identities: bool,
}

pub fn load(
    project: &Project,
    source: &Source,
    dialect: &dyn pbps_dialect::Dialect,
) -> anyhow::Result<Baseline> {
    match source {
        Source::File(path) => {
            let text = std::fs::read_to_string(path).map_err(|e| {
                anyhow::anyhow!("cannot read baseline file `{}`: {e}", path.display())
            })?;
            // `from_json`, not `from_str` then `check_version`: a snapshot
            // from a version this build does not read is refused by its
            // version and the remedy that goes with it, rather than by
            // whichever field of its older shape serde reached first.
            let snap = crate::artifact::decode(&text, StateSnapshot::from_json)
                .with_context(|| format!("baseline file `{}`", path.display()))?;
            if let Err(why) = snap.check_dialect(dialect.name(), "project") {
                anyhow::bail!("`{}` {why}", path.display());
            }
            let ids = snap
                .ids
                .validated()
                .and_then(|ids| {
                    ids.check_held_by(&snap.schema)?;
                    Ok(ids)
                })
                .with_context(|| {
                    format!(
                        "baseline file `{}`: its identity mapping is inconsistent",
                        path.display()
                    )
                })?;
            let mut hints = pbps_model::Hints::default();
            // Match a Git baseline: offline planning records this historical
            // declaration side, and rehearsal rebuilds the baseline under it.
            hints.annotations.declare(snap.object_deps.to_deps());
            Ok(Baseline {
                schema: snap.schema,
                ids,
                hints,
                declared: snap.declared,
                description: format!("baseline file {}", path.display()),
                git_sha: snap.git_sha,
                is_empty_fallback: false,
                records_no_identities: false,
            })
        }
        // Reads use a pinned commit, but every failure must retain the revision
        // the caller named, including errors raised by the Git-object reader.
        Source::Git { rev } => load_from_git(project, rev, dialect).with_context(|| {
            format!(
                "cannot read baseline at `{}`",
                pbps_model::escape::Escaped(rev)
            )
        }),
        Source::Empty => Ok(Baseline {
            schema: Schema::default(),
            ids: IdsFile::default().validated()?,
            hints: pbps_model::Hints::default(),
            declared: pbps_model::Declared::default(),
            description: "empty baseline".into(),
            git_sha: None,
            is_empty_fallback: true,
            records_no_identities: false,
        }),
    }
}

/// Picks the default source: `HEAD` inside a git repo, an empty baseline
/// otherwise.
pub fn default_source(project: &Project) -> Source {
    if in_git_repo(&project.root) {
        Source::Git {
            rev: "HEAD".to_owned(),
        }
    } else {
        Source::Empty
    }
}

fn in_git_repo(dir: &Path) -> bool {
    git(dir, &["rev-parse", "--show-toplevel"]).is_ok()
}

/// Whether `rev` names a commit in the repository at `root`.
fn resolves(root: &Path, rev: &str) -> bool {
    git(
        root,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("{rev}^{{commit}}"),
        ],
    )
    .is_ok()
}

/// Called only for a `rev` that does not resolve: `Ok(())` when that is the
/// empty-baseline case, an error when it is a name somebody got wrong.
///
/// Absent, empty and unreadable are three different things. A repository
/// with no commits has no previous version, so `HEAD` not resolving there
/// means every declaration is genuinely new. Any other unresolvable
/// revision is a mistake, and the empty baseline is the loudest possible
/// wrong answer to it: `plan` proposes creating the entire schema, and
/// `--since` marks every object changed, so gradual-adoption policies fail
/// declarations nobody has touched (DECISIONS 113).
fn refuse_unknown_revision(root: &Path, rev: &str) -> anyhow::Result<()> {
    if rev != "HEAD" || resolves(root, "HEAD") {
        // Only a failed lookup needs this diagnostic; successful historical
        // reads must not pay for another Git process.
        let shallow = if git(root, &["rev-parse", "--is-shallow-repository"])
            .is_ok_and(|answer| answer.trim() == "true")
        {
            ancestry::SHALLOW_REMEDY
        } else {
            ""
        };
        anyhow::bail!(
            "`{rev}` is not a revision this repository has.\n\
             Name one that exists, or leave it out to compare against `HEAD`.{shallow}",
            rev = pbps_model::escape::Escaped(rev),
        );
    }
    Ok(())
}

/// Where this project kept its declarations and its identity tree *at* `rev`.
///
/// A revision that moved `schema_dir` or `ids_dir` recorded the move in its
/// own `pbps.yml`, and reading its tree at today's paths looks for the
/// declarations somewhere they have never been: the listing comes back empty
/// and the identity tree missing, so every object reads as new. `plan` calls
/// that "the baseline is empty" and warns; `validate --since` calls every
/// table and role changed, and a gradual-adoption policy then fails
/// declarations nobody has touched (DECISIONS 155).
///
/// Falling back to today's paths where that revision has no `pbps.yml` is the
/// right answer and not a guess: the project did not exist yet, so nothing it
/// holds is at any path. A `pbps.yml` that is *there* and does not parse is an
/// error — reading past it would silently be the bug this exists to fix.
fn paths_at(project: &Project, rev: &str) -> anyhow::Result<(String, String)> {
    let root = &project.root;
    let here = || {
        Ok::<_, anyhow::Error>((
            relative_to(&project.schema_dir())?,
            under(&relative_to(root)?, &project.config.ids_dir())?,
        ))
    };
    let config_rel = relative_to(&project.config_file())?;
    let Ok(text) = git(root, &["show", &format!("{rev}:{config_rel}")]) else {
        return here();
    };
    let config = pbps_config::Config::parse(&text, &project.config_file())
        .map_err(|e| anyhow::anyhow!("`{config_rel}` at `{rev}` does not parse: {e}"))?;
    paths_from(&config, &config_rel, &relative_to(root)?, rev)
}

/// Read an exact historical config through the same checked Git-object reader
/// as declarations. A missing file is not a failed read or an invalid config.
pub(crate) fn config_at(
    project: &Project,
    rev: &str,
) -> anyhow::Result<Option<pbps_config::Config>> {
    let relative = relative_to(&project.config_file())?;
    // The recursive reader omits an empty tree. Check the exact entry first so
    // a directory or symlink named pbps.yml is not mistaken for an absent file.
    let entry = git(
        &project.root,
        &["ls-tree", "--full-tree", "-z", rev, "--", &relative],
    )
    .with_context(|| format!("cannot read `{relative}` at `{rev}`"))?;
    if entry.is_empty() {
        return Ok(None);
    }
    anyhow::ensure!(
        entry.starts_with("100644 blob ") || entry.starts_with("100755 blob "),
        "`{relative}` at `{rev}` is not a regular config file"
    );
    let mut config = None;
    git_objects::read_with(
        &project.root,
        rev,
        &relative,
        |path, _| path == relative,
        |path, mode, bytes| {
            anyhow::ensure!(
                matches!(mode, "100644" | "100755"),
                "`{path}` at `{rev}` is not a regular config file"
            );
            let text = std::str::from_utf8(bytes).context("historical config is not UTF-8")?;
            config = Some(
                pbps_config::Config::parse(text, &project.config_file())
                    .map_err(|e| anyhow::anyhow!("`{path}` at `{rev}` does not parse: {e}"))?,
            );
            Ok(())
        },
    )?;
    Ok(config)
}

/// The declarations directory and identity directory `config` names, as git
/// names them, for the revision `config` was read at. `prefix` is the project root's
/// path inside the repository.
pub(crate) fn paths_from(
    config: &pbps_config::Config,
    config_rel: &str,
    prefix: &str,
    rev: &str,
) -> anyhow::Result<(String, String)> {
    // The config's paths are relative to the project root; git's are relative
    // to the repo root. Composed from the *root's* prefix rather than asked of
    // each path, because a path an old revision used may not exist in the
    // working tree at all — `legacy/schema` after a move to `schema` — and
    // `relative_to` answers by running git inside the path's own parent. The
    // project root is the one directory that is always there (DECISIONS 166).
    let schema = under(prefix, &config.schema_dir)?;
    // A historical config is read from git's tree, where a path resolves only
    // by its spelling, so this is the lexical half of the rule `pbps-config`
    // applies (#739): the declarations directory may not be the project root
    // or a directory above it, either of which holds `pbps.yml`. In a
    // revision `a/..` is the root and `../..` may be the repository root, so
    // both are refused here; on disk a symlink can lead them elsewhere, which
    // is why `Config::parse` does not judge them by spelling.
    let holds =
        |dir: &str| dir.is_empty() || prefix == dir || prefix.starts_with(&format!("{dir}/"));
    if holds(&schema) {
        anyhow::bail!(
            "`schema_dir` in `{config_rel}` at `{rev}` is the project root or a directory \
             above it, so it would read `pbps.yml` as a declaration; declarations live in a \
             subdirectory of the project, such as `schema/` (the default)"
        );
    }
    Ok((schema, under(prefix, &config.ids_dir())?))
}

/// A path the config states, relative to the project root, as the path git
/// wants: relative to the repository root, with `/` separators.
///
/// `.` is the project root itself, which is the prefix alone. No config path
/// can be that any more for the declarations (#739) or the identity tree, so
/// no caller here receives the empty pathspec.
pub(crate) fn under(prefix: &str, path: &Path) -> anyhow::Result<String> {
    use std::path::Component;

    let mut parts: Vec<&str> = prefix.split('/').filter(|part| !part.is_empty()).collect();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            // Resolved against the prefix, not dropped. A project in a
            // subdirectory may quite reasonably have kept its declarations
            // beside it — `../shared/schema` — and silently discarding the
            // `..` pointed the read at `<project>/shared/schema`, a path the
            // repository does not have. `plan --base` and `validate --since`
            // then read an empty baseline and called every object new
            // (DECISIONS 167).
            Component::ParentDir => {
                if parts.pop().is_none() {
                    anyhow::bail!(
                        "`{}` reaches outside the repository, and git has no name for it",
                        path.display()
                    );
                }
            }
            Component::Normal(part) => match part.to_str() {
                Some(part) => parts.push(part),
                None => anyhow::bail!("`{}` is not valid UTF-8", path.display()),
            },
            // An absolute path is not repo-relative and never can be.
            Component::RootDir | Component::Prefix(_) => anyhow::bail!(
                "`{}` is an absolute path; paths in `pbps.yml` are relative to the project",
                path.display()
            ),
        }
    }
    Ok(parts.join("/"))
}

fn load_from_git(
    project: &Project,
    rev: &str,
    dialect: &dyn pbps_dialect::Dialect,
) -> anyhow::Result<Baseline> {
    let root = &project.root;
    git(root, &["rev-parse", "--show-toplevel"]).map_err(|e| {
        anyhow::anyhow!(
            "this is not a git working tree; name a baseline file with --base instead: {e}"
        )
    })?;

    // A brand-new repo has no commits, so HEAD does not resolve. That is not an
    // error, it just means there is no previous version yet: fall back to an empty
    // baseline and say so. A revision that does not resolve for any *other*
    // reason is refused rather than read as empty — `--since` and `--base` both
    // arrive here carrying whatever the user typed (113).
    if !resolves(root, rev) {
        refuse_unknown_revision(root, rev)?;
        return Ok(Baseline {
            schema: Schema::default(),
            ids: IdsFile::default().validated()?,
            hints: pbps_model::Hints::default(),
            declared: pbps_model::Declared::default(),
            description: format!(
                "empty baseline (`{rev}` does not exist yet; this repo has no commits)"
            ),
            is_empty_fallback: true,
            records_no_identities: false,
            git_sha: None,
        });
    }

    let pinned = git(
        root,
        &["rev-parse", "--verify", &format!("{rev}^{{commit}}")],
    )?;
    let revision_label = rev;
    let rev = pinned.trim();

    // git paths are relative to the repo root, whereas the declarations
    // directory is relative to the project root — and it is *that* revision's
    // directory, not today's, or a revision that moved it reads as empty.
    let (rel, ids_dir_rel) = paths_at(project, rev)?;

    let mut schema = Schema::default();
    let mut hints = pbps_model::Hints::default();
    let mut count = 0usize;
    // Each file's annotations wait for the whole revision, as they do when
    // today's files are loaded: what a spelling means needs every declaration.
    let mut annotated = Vec::new();
    let mut external = pbps_model::dependency::Dependencies::default();
    git_objects::read(root, rev, &rel, |path, text| {
        let loaded = pbps_load::load_file_str(Path::new(path), text);
        // Every kind of file may carry annotations, so they are read through
        // the one accessor and not in the arm of a kind (DEC-2469.8).
        if let Ok(file) = &loaded
            && !file.depends_on().spelled.is_empty()
        {
            annotated.push((path.to_owned(), file.depends_on().clone()));
        }
        match loaded {
            Ok(pbps_load::LoadedFile::Table(t)) => {
                let t = *t;
                schema.tables.insert(t.name, t.table);
                // Each a table of its own, as the declarations load them
                // (#1170): left out, every standing partition read as absent
                // and its own changes went unplanned (#1737 review).
                for (child, table) in t.partitions {
                    schema.tables.insert(child, table);
                }
                count += 1;
            }
            // A module has no identity to reconstruct, so the baseline needs
            // nothing from it but the state itself (ADR-0002).
            Ok(pbps_load::LoadedFile::Module(m)) => {
                schema.modules.insert(m.id, m.module);
                count += 1;
            }
            // A role's identity is in the ids file at that revision, which the
            // caller reads separately; the baseline needs only the state.
            Ok(pbps_load::LoadedFile::Role(r)) => {
                schema.roles.insert(r.name, r.role);
                count += 1;
            }
            Ok(pbps_load::LoadedFile::Extension(e)) => {
                schema.extensions.insert(e.name, e.definition);
                count += 1;
            }
            Ok(pbps_load::LoadedFile::Type(t)) => {
                schema.insert_type(t.name, t.definition, t.descriptions);
                count += 1;
            }
            Ok(pbps_load::LoadedFile::Search(s)) => {
                schema.search.insert(s.name, s.definition);
                count += 1;
            }
            Ok(pbps_load::LoadedFile::Sequence(s)) => {
                schema.sequences.insert(s.name, s.definition);
                count += 1;
            }
            // Dependencies describe assumptions, never baseline schema state.
            // They are kept only to read that revision's annotations.
            Ok(pbps_load::LoadedFile::Dependency(d)) => {
                external.insert(d.name, d.declaration);
            }
            Err(errs) => {
                // The baseline is a historical version. Its being broken should not
                // halt current work, but it does have to be reported.
                anyhow::bail!(
                    "`{path}` at `{revision_label}` does not parse (the baseline version itself is broken): {}",
                    errs.first().map(ToString::to_string).unwrap_or_default()
                );
            }
        }
        Ok(())
    })?;

    // That revision's annotations are read the way today's are (DEC-2469.8).
    // A spelling its own declarations refuse is the baseline's own defect,
    // reported like a file that does not parse: recorded as parsed, an
    // ambiguous `table::app.t` would order a removal against the wrong object.
    // The same-file rule is not asked here. It says where an annotation is
    // written, never what it means.
    {
        let registry = pbps_model::object_ref::Registry::new(&schema);
        for (path, written) in annotated {
            if let Some(message) =
                pbps_load::refused_spellings(&registry, &external, &written).first()
            {
                anyhow::bail!(
                    "`{path}` at `{revision_label}` is refused (the baseline version itself is broken): {message}"
                );
            }
            hints.annotations.declare(written.deps);
        }
    }

    // The historical side gets the routine-identity pass the current side
    // gets, or a routine respelled since — `f(int)` then, `f(integer)` now,
    // one object to the engine — is two keys and a destructive plan for an
    // object that did not change (ADR-0009 §1). A collision at that revision
    // is the baseline's own defect, reported like a file that does not parse.
    let collisions =
        crate::routine_ids_as_the_dialect_spells_them(&mut schema, &mut hints, dialect);
    if !collisions.is_empty() {
        anyhow::bail!(
            "the declarations at `{revision_label}` name one routine twice (the baseline version itself is \
             broken): {}",
            collisions.join("; ")
        );
    }

    // This baseline is declarations, unlike a snapshot: it gets the same
    // implied grants as the current files (DEC-1892.1).
    dialect.implied_grants(&mut schema);

    // The identities must come from the same revision: using the current ones as
    // the baseline would hide renames. Under that revision's own path, for the
    // reason `paths_at` gives.
    let ids = ids_from(&project.root, rev, &ids_dir_rel, revision_label)?;
    let records_no_identities = declares_identities(&schema) && *ids == IdsFile::default();

    Ok(Baseline {
        schema,
        ids,
        hints,
        declared: pbps_model::Declared::default(),
        description: format!("git {revision_label} ({count} objects)"),
        git_sha: Some(rev.into()),
        is_empty_fallback: count == 0,
        records_no_identities,
    })
}

/// Whether `schema` declares an object that the identity mapping keys by uid.
/// Only those make an empty mapping a loss: a revision of views and routines
/// alone records no identity because it has none to record.
fn declares_identities(schema: &Schema) -> bool {
    // No `..`: a new kind must say here whether it holds an identity (#2878).
    let Schema {
        tables,
        roles,
        types,
        extensions,
        search,
        // Sequences take identities with the part that creates one (#2721).
        sequences: _,
        // Modules carry no identity (ADR-0009 §1).
        modules: _,
        // A type's comment is no object of its own.
        type_descriptions: _,
    } = schema;
    !(tables.is_empty()
        && roles.is_empty()
        && types.is_empty()
        && extensions.is_empty()
        && search.is_empty())
}

/// The identities as they were at `rev`.
///
/// Empty when that revision has none — a first run — which is the right
/// answer rather than a failure: everything is new against it.
pub fn ids_at(project: &Project, rev: &str) -> anyhow::Result<ValidIds> {
    let (_, ids_dir_rel) = paths_at(project, rev)?;
    ids_from(&project.root, rev, &ids_dir_rel, rev)
}

/// What a person can do about identity history Git cannot read (#1814).
///
/// The remedy forbids the one "fix" within reach: regenerating the identity
/// files from the declarations, which reads every renamed object as a drop
/// and a create. Absent history is not this case; it is a first run.
const IDENTITY_READ_REMEDY: &str = "Restore the Git object (`git fsck` names what is damaged; \
    `git fetch` it from the remote or copy it from another clone) or make `git` run here, then \
    run this again. Do not regenerate the identity files: that would give every object a new \
    identity.";

/// A failed read of identity history, with the revision it was read at and,
/// for a failure to read Git, the remedy. `what` is the action that failed, in the words of
/// "cannot <what> at `<revision>`". The revision is whatever the caller
/// typed, so it is shown escaped like every other name in a message.
fn identity_read_failed(what: &str, label: &str, cause: &anyhow::Error) -> anyhow::Error {
    let label = pbps_model::escape::Escaped(label);
    // A readable tree that holds something unsupported is a fact about the
    // commit, not a damaged repository; advice to restore objects or make git
    // run cannot fix it, so it keeps its own words (found by type, never by
    // matching the message).
    if cause
        .downcast_ref::<crate::ids_store::UnsupportedIdentityEntry>()
        .is_some()
    {
        return anyhow::anyhow!("cannot {what} at `{label}`: {cause:#}");
    }
    anyhow::anyhow!("cannot {what} at `{label}`: {cause:#}\n{IDENTITY_READ_REMEDY}")
}

/// The identities at `rev`, under the tree path already resolved for that
/// revision. A revision with no tree is a first run, which is empty and not a
/// failure. Absent, empty and unreadable stay three things: a listing or a read
/// that fails is an error, never "no identities".
fn ids_from(root: &Path, rev: &str, ids_dir_rel: &str, label: &str) -> anyhow::Result<ValidIds> {
    // A name that does not resolve is the empty baseline only for an unborn
    // `HEAD`; any other is a mistake, and says so in the words callers expect.
    if !resolves(root, rev) {
        refuse_unknown_revision(root, rev)?;
        return Ok(IdsFile::default().validated()?);
    }
    let tree = crate::ids_store::tree_at(root, rev, ids_dir_rel)
        .map_err(|e| identity_read_failed("read the identity tree", label, &e))?;
    if tree.is_empty() {
        return Ok(IdsFile::default().validated()?);
    }
    pbps_model::ids_tree::assemble(&tree)
        .with_context(|| format!("the identity tree at `{label}` is inconsistent"))?
        .validated()
        .with_context(|| format!("the identity tree at `{label}` is inconsistent"))
}

/// The objects whose identity differs between `before` and `now`, as a policy
/// finding names them: a table under either of its names, a column's table,
/// a role as `role <name>` (ADR-0008 decision 7).
///
/// By uid, not by file: a renamed table counts as changed under both names,
/// and a file moved between directories does not count at all.
pub fn changed_subjects(
    before: &IdsFile,
    now: &IdsFile,
    before_schema: &pbps_model::Schema,
    now_schema: &pbps_model::Schema,
) -> std::collections::BTreeSet<String> {
    let mut out = std::collections::BTreeSet::new();
    for (uid, name) in before.tables.iter().chain(&now.tables) {
        if before.tables.get(uid) != now.tables.get(uid) {
            out.insert(name.raw().to_string());
        }
    }
    for (uid, column) in before.columns.iter().chain(&now.columns) {
        if before.columns.get(uid) != now.columns.get(uid) {
            out.insert(column.table.raw().to_string());
        }
    }
    for (uid, role) in before.roles.iter().chain(&now.roles) {
        if before.roles.get(uid) != now.roles.get(uid) {
            out.insert(format!("role {role}", role = role.raw(),));
        }
    }
    for (uid, name) in before.types.iter().chain(&now.types) {
        if before.types.get(uid) != now.types.get(uid) {
            // Raw grouping key, never diagnostic prose.
            let mut key = String::from("type ");
            key.push_str(&name.raw().to_string());
            out.insert(key);
        }
    }
    // The declarations themselves, matched through the uid so a rename does
    // not hide a change behind it: a table that kept its name and gained an
    // index, changed a type or grew its `data:` block is the object the
    // revision touched, and identity alone never saw it. Indexed once, not
    // scanned per table and role (#1870).
    let now_names = now.index();
    // No `..`: a new kind must say here whether a change to it is a subject (#2878).
    let pbps_model::Schema {
        tables,
        types,
        type_descriptions,
        roles,
        // Not asked here today.
        extensions: _,
        search: _,
        // Sequences take identities with the part that creates one (#2721).
        sequences: _,
        // Modules carry no identity (ADR-0009 §1).
        modules: _,
    } = now_schema;
    for (name, table) in tables {
        let was = now_names
            .table_uid(name)
            .and_then(|uid| before.tables.get(uid))
            .and_then(|old_name| before_schema.tables.get(old_name));
        if was != Some(table) {
            out.insert(name.raw().to_string());
        }
    }
    for (name, definition) in types {
        let old_name = now_names
            .type_uid(name)
            .and_then(|uid| before.types.get(uid));
        let was = old_name.and_then(|old| before_schema.types.get(old));
        let described = old_name.and_then(|old| before_schema.type_descriptions.get(old));
        if was != Some(definition) || described != type_descriptions.get(name) {
            // Raw grouping key, never diagnostic prose.
            let mut key = String::from("type ");
            key.push_str(&name.raw().to_string());
            out.insert(key);
        }
    }
    for (name, role) in roles {
        let was = now_names
            .role_uid(name)
            .and_then(|uid| before.roles.get(uid))
            .and_then(|old_name| before_schema.roles.get(old_name));
        if was != Some(role) {
            out.insert(format!("role {name}", name = name.raw(),));
        }
    }
    out
}

/// The declarations as they were at `rev`: every file under the schema
/// directory at that revision, checked out into a scratch directory and read
/// by the ordinary loader, so `--since` compares what a reader of that commit
/// would have seen. A revision with no declarations is an empty schema, which
/// makes everything new — the right answer for a project's first policy run.
pub fn schema_at(
    project: &Project,
    rev: &str,
    dialect: &dyn pbps_dialect::Dialect,
) -> anyhow::Result<pbps_model::Schema> {
    let root = &project.root;
    // A revision that does not exist yet is the empty schema, the same answer
    // `load_from_git` gives; anything else git refuses is an error, not "no
    // declarations" — an unreadable tree read as an empty one would call
    // every table new (113). The comment said so before the code did.
    if !resolves(root, rev) {
        refuse_unknown_revision(root, rev)?;
        return Ok(pbps_model::Schema::default());
    }
    // That revision's own declarations directory, for the reason `paths_at`
    // gives — this is the second reader of a historical tree, and both have to
    // ask the same question of it.
    let (dir_rel, _) = paths_at(project, rev)?;
    let scratch = std::env::temp_dir().join(format!(
        "pbps-since-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&scratch)
        .with_context(|| format!("cannot create `{}`", scratch.display()))?;
    let result = (|| {
        // Both historical readers consume the same validated object stream.
        git_objects::read(root, rev, &dir_rel, |path, text| {
            let inside = path.strip_prefix(dir_rel.as_str()).unwrap_or(path);
            let inside = inside.trim_start_matches('/');
            let target = scratch.join(inside);
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(&target, text)?;
            Ok(())
        })?;
        let mut loaded = pbps_load::load_schema_dir(&scratch).map_err(|errs| {
            anyhow::anyhow!(
                "the declarations at `{rev}` do not load: {}",
                errs.iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join("; ")
            )
        })?;
        // The same pass `load_from_git` runs, for the same reason: the two
        // readers of a historical tree have to see the identities the current
        // side sees, or a respelled routine reads as a changed subject.
        let collisions = crate::routine_ids_as_the_dialect_spells_them(
            &mut loaded.schema,
            &mut loaded.hints,
            dialect,
        );
        if !collisions.is_empty() {
            anyhow::bail!(
                "the declarations at `{rev}` name one routine twice: {}",
                collisions.join("; ")
            );
        }
        Ok(loaded.schema)
    })();
    let _ = std::fs::remove_dir_all(&scratch);
    result
}

/// Rewrites a path relative to the repo root, which is what git's path arguments
/// are resolved against.
///
/// # Why git is asked instead of the path being computed
///
/// The obvious version canonicalizes the path and strips the toplevel prefix.
/// That works on Linux and silently produces nonsense on Windows: `canonicalize`
/// returns a `\\?\` verbatim path while `rev-parse --show-toplevel` returns a
/// plain one, and a temp directory arrives in 8.3 short form (`RUNNER~1`) on one
/// side and long form on the other. The prefix then never matches, an absolute
/// path reaches `git show`, and what comes back is the root tree rather than the
/// blob — which parses as neither YAML nor JSON, so the failure surfaces as
/// "the identity file is malformed" a long way from its cause.
///
/// `rev-parse --show-prefix` asks git for the same answer in git's own terms, so
/// only git's notion of the path has to be right.
pub(crate) fn relative_to(path: &Path) -> anyhow::Result<String> {
    // A directory can be asked about directly, and has to be: the project root
    // is asked about this way, and its parent is normally outside the worktree,
    // where asking git would fail on a perfectly valid project. Everything else
    // is resolved through its parent, because the path itself may not exist yet
    // (a first run has no identity file).
    if path.is_dir() {
        let prefix = git(path, &["rev-parse", "--show-prefix"])?;
        // At the repo root the prefix is empty, which is the right pathspec for
        // "everything"; otherwise it ends in a slash that git does not need.
        return Ok(prefix.trim().trim_end_matches('/').to_owned());
    }
    let Some(name) = path.file_name() else {
        anyhow::bail!("`{}` names no file", path.display());
    };
    // A project discovered as a bare `pbps.yml` has an empty root, so the parent
    // comes out empty rather than absent: that is the current directory.
    let dir = match path.parent() {
        Some(d) if !d.as_os_str().is_empty() => d,
        _ => Path::new("."),
    };
    let prefix = git(dir, &["rev-parse", "--show-prefix"])?;
    // `--show-prefix` is empty at the repo root and otherwise ends in a slash.
    Ok(format!("{}{}", prefix.trim(), name.to_string_lossy()))
}

pub(crate) fn git_command(dir: &Path) -> Command {
    let mut command = Command::new("git");
    command.arg("-C").arg(dir);
    command
}

pub(crate) fn git(dir: &Path, args: &[&str]) -> anyhow::Result<String> {
    let out = git_command(dir)
        .args(args)
        .output()
        .map_err(|e| anyhow::anyhow!("cannot run git: {e}"))?;
    if !out.status.success() {
        anyhow::bail!("{}", String::from_utf8_lossy(&out.stderr).trim().to_owned());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

#[cfg(test)]
mod tests {

    #[test]
    fn role_subject_keys_keep_raw_identity_and_definition_changes_distinct() {
        use super::*;
        let raw = "role\nline\\path\u{202e}名前";
        let shown = r"role\nline\\path\u{202e}名前";
        let name = pbps_model::RoleName::from(raw);
        let lookalike = pbps_model::RoleName::from(shown);
        let before = IdsFile {
            roles: [("r_aaaaaa".parse().unwrap(), name.clone())].into(),
            ..Default::default()
        };
        let mut now = before.clone();
        now.roles
            .insert("r_aaaaaa".parse().unwrap(), lookalike.clone());
        assert_eq!(
            changed_subjects(&before, &now, &Default::default(), &Default::default()),
            [format!("role {raw}"), format!("role {shown}")].into()
        );
        let schema = pbps_model::Schema {
            roles: [
                (name.clone(), Default::default()),
                (lookalike, Default::default()),
            ]
            .into(),
            ..Default::default()
        };
        let mut both = before.clone();
        both.roles.insert("r_bbbbbb".parse().unwrap(), shown.into());
        let mut changed = schema.clone();
        changed.roles.get_mut(&name).unwrap().description = Some("changed".into());
        assert_eq!(
            changed_subjects(&both, &both, &schema, &changed),
            [format!("role {raw}")].into()
        );
        assert!(changed_subjects(&both, &both, &schema, &schema).is_empty());
    }
    #[test]
    fn changed_subject_keys_keep_raw_table_and_column_ownership_names() {
        use super::*;
        let part = "a\nb\\c\u{200b}";
        let name = pbps_model::TableName::new("app", part);
        let mut ids = IdsFile::default();
        ids.tables.insert("t_aaaaaa".parse().unwrap(), name.clone());
        assert_eq!(
            changed_subjects(
                &IdsFile::default(),
                &ids,
                &Default::default(),
                &Default::default()
            ),
            [format!("app.{part}")].into()
        );
        let mut columns = ids.clone();
        columns
            .columns
            .insert("c_aaaaaa".parse().unwrap(), name.column(part));
        assert_eq!(
            changed_subjects(&ids, &columns, &Default::default(), &Default::default()),
            [format!("app.{part}")].into()
        );
        let mut schema = pbps_model::Schema::default();
        schema.tables.insert(name, Default::default());
        assert_eq!(
            changed_subjects(&ids, &ids, &Default::default(), &schema),
            [format!("app.{part}")].into()
        );
        assert!(changed_subjects(&columns, &columns, &schema, &schema).is_empty());
    }

    /// A revision that changed only a type's `description` touched the type (#2729).
    /// Negative: the same description on both sides.
    #[test]
    fn a_type_changed_in_its_description_only_is_a_changed_subject() {
        let mut ids = IdsFile::default();
        ids.types
            .insert("y_000001".parse().unwrap(), "app.e".parse().unwrap());
        let described = |text: &str| {
            let mut schema = Schema::default();
            schema.insert_type(
                "app.e".parse().unwrap(),
                pbps_model::ManagedType::Enum { values: vec![] },
                pbps_model::TypeDescriptions {
                    description: Some(text.into()),
                    ..Default::default()
                },
            );
            schema
        };
        let changed = changed_subjects(&ids, &ids, &described("a"), &described("b"));
        assert_eq!(changed.into_iter().collect::<Vec<_>>(), ["type app.e"]);
        assert!(changed_subjects(&ids, &ids, &described("a"), &described("a")).is_empty());
    }

    /// A path an old revision configured, as git names it. The `..` case is
    /// the one that matters: a project in a subdirectory may keep its
    /// declarations beside it, and dropping the `..` pointed the read at a
    /// path the repository does not have (DECISIONS 167).
    #[test]
    fn a_configured_path_is_composed_against_the_project_prefix() {
        let under = |prefix: &str, path: &str| super::under(prefix, Path::new(path));
        assert_eq!(under("apps/db", "schema").unwrap(), "apps/db/schema");
        assert_eq!(under("apps/db", "./schema").unwrap(), "apps/db/schema");
        assert_eq!(
            under("apps/db", "../shared/schema").unwrap(),
            "apps/shared/schema"
        );
        assert_eq!(under("apps/db", "../../schema").unwrap(), "schema");
        // `.` is the prefix alone: the config refuses it as a `schema_dir`
        // (#739), but the helper still answers it for any other caller.
        assert_eq!(under("apps/db", ".").unwrap(), "apps/db");
        assert_eq!(under("", "schema").unwrap(), "schema");
        assert_eq!(under("", ".").unwrap(), "");
        // And the two that have no repo-relative name at all.
        assert!(under("apps", "../../outside").is_err());
        assert!(under("apps", "/etc/passwd").is_err());
    }
    use super::*;
    use pbps_model::{Column, ColumnType, Schema, Table};
    use std::str::FromStr;

    fn table(cols: &[&str]) -> Table {
        let mut t = Table::default();
        for c in cols {
            t.columns.insert(
                (*c).into(),
                Column::new(ColumnType::from_str("int").unwrap()),
            );
        }
        t
    }

    /// A rename is a change under both names; a content change with the
    /// same identity is a change too — the case identity alone never saw.
    #[test]
    fn a_table_changed_in_content_only_is_a_changed_subject() {
        let uid: pbps_model::Uid = "t_aaaaaa".parse().unwrap();
        let mut before_ids = IdsFile::default();
        before_ids
            .tables
            .insert(uid.clone(), "dbo.t".parse().unwrap());
        let now_ids = before_ids.clone();
        let mut before = Schema::default();
        before
            .tables
            .insert("dbo.t".parse().unwrap(), table(&["id"]));
        let mut now = before.clone();
        assert!(
            changed_subjects(&before_ids, &now_ids, &before, &now).is_empty(),
            "untouched"
        );
        now.tables
            .insert("dbo.t".parse().unwrap(), table(&["id", "added"]));
        let changed = changed_subjects(&before_ids, &now_ids, &before, &now);
        assert_eq!(changed.into_iter().collect::<Vec<_>>(), ["dbo.t"]);

        // Renamed and unchanged inside: both names, through the uid.
        let mut renamed_ids = before_ids.clone();
        renamed_ids.tables.insert(uid, "dbo.t2".parse().unwrap());
        let mut renamed = Schema::default();
        renamed
            .tables
            .insert("dbo.t2".parse().unwrap(), table(&["id"]));
        let changed = changed_subjects(&before_ids, &renamed_ids, &before, &renamed);
        assert_eq!(changed.into_iter().collect::<Vec<_>>(), ["dbo.t", "dbo.t2"]);
    }
}
