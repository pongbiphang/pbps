//! `pbps ids fmt | resolve` (#2600, design §5).
//!
//! Two commands that act on the identity tree; the reading and writing every
//! other command does goes through `ids_store`. Nothing here chooses an identity for the user: `resolve` merges by uid and
//! refuses what the resolved YAML cannot decide, and there is no `--take`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use clap::Subcommand;
use pbps_config::Project;
use pbps_load::{DeclaredPaths, Loaded, load_schema_dir, read_ids_tree};
use pbps_model::diagnostic::Declaration as Source;
use pbps_model::ids_check::{self, Declaration, Input, Layout, Mirror};
use pbps_model::ids_merge::{self, YamlView};
use pbps_model::ids_tree::{self, Placement};
use pbps_model::{IdsFile, Intent, Uid, UidKind};

#[derive(Subcommand)]
pub(crate) enum IdsCommand {
    /// Rewrite every identity file to its canonical bytes
    ///
    /// The meaning never changes. `--check` lists the files that differ and
    /// exits non-zero without writing.
    Fmt {
        /// List non-canonical files instead of rewriting them
        #[arg(long)]
        check: bool,
    },

    /// Merge identity files git left unmerged, after the YAML conflicts are resolved
    ///
    /// Reads base, ours and theirs from the index and merges by uid. A record
    /// the two sides changed differently is decided by the resolved YAML where
    /// it can say (the name it declares) and otherwise refused, naming the uid
    /// and both sides. Writes canonical bytes and stages nothing: `git add`
    /// the ids directory and commit.
    Resolve,
}

pub(crate) fn run(project: &Project, command: IdsCommand) -> anyhow::Result<()> {
    match command {
        IdsCommand::Fmt { check } => fmt(project, check),
        IdsCommand::Resolve => resolve(project),
    }
}

// ---------------------------------------------------------------- shared ----

/// `a/./b/` as `a/b`: the project-relative spelling the validator matches on.
pub(crate) fn spelled(path: &Path) -> String {
    path.components()
        .filter(|c| !matches!(c, std::path::Component::CurDir))
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/")
}

pub(crate) struct Dirs {
    pub(crate) schema: String,
    pub(crate) ids: String,
}

impl Dirs {
    pub(crate) fn of(project: &Project) -> Self {
        Self {
            schema: spelled(&project.config.schema_dir),
            ids: spelled(&project.config.ids_dir()),
        }
    }
    pub(crate) fn layout(&self) -> Layout<'_> {
        Layout {
            schema_dir: &self.schema,
            ids_dir: &self.ids,
        }
    }
    /// The ids path (relative to the ids directory) of a declaration file. A
    /// declaration whose identity file name would not fit is refused here, with
    /// the facts `validate` reports for it, before any command writes
    /// (DEC-2817.2).
    pub(crate) fn mirrored(&self, rel_yaml: &str) -> anyhow::Result<String> {
        match ids_check::mirrored(self.layout(), &format!("{}/{rel_yaml}", self.schema)) {
            Mirror::Fits(path) => Ok(path),
            Mirror::TooLong(e) => bail!("{e}; {}", e.remedy()),
            Mirror::NotDeclaration => {
                bail!("`{rel_yaml}` is not a .yml or .yaml declaration")
            }
        }
    }
}

pub(crate) fn load(project: &Project) -> anyhow::Result<(Loaded, DeclaredPaths)> {
    let dir = project.schema_dir();
    let loaded = load_schema_dir(&dir).map_err(|errors| {
        anyhow::anyhow!(
            "the declarations do not load; fix them first:\n{}",
            errors
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("\n")
        )
    })?;
    let paths = loaded.declared_paths(&dir)?;
    Ok((loaded, paths))
}

/// A name beside `path` for a temp file, an aside or a respelling step
/// (`.pbps-<kind><n>-<digest>-<token><tail>`, `n` counting from 0) that nothing
/// uses: not on disk, and not in `reserved`, the planned destinations and their
/// ancestors, which a later step of the same write may still create. The pick
/// is added to `reserved`. `tail` ends the name, for one the reader must still
/// take (`.json`).
///
/// `digest` is the first 16 hex characters of the SHA-256 of `kind` and
/// `path`'s file name (its raw bytes, not a lossy string). It makes the name
/// distinct per entry: a name that was only a stem and a counter would be
/// `.pbps-tmp0` for every destination in the directory, so two writes of
/// different files made at the same time would both see it absent, write it,
/// and one would rename the other's bytes into its own file. `n` is still what
/// tells apart names that are taken on disk or in `reserved`.
///
/// `token` is 16 random hex digits drawn once per call. It tells apart two
/// writers of the same entry (#2820): testing that a name is absent reserves
/// nothing, so both could pick it. It is a token and not an exclusive create
/// because an aside and a respelling step are rename targets that can be
/// directories (DEC-2820.1).
///
/// The name does not embed `path`'s own name, only its digest, so its length
/// is bounded whatever `path` is called: `.pbps-` (6) + `kind` + `n` (at most
/// 20 digits) + `-` + 16 + `-` + 16 + `tail`. A file name may be 255 bytes, and
/// a name built by adding to a declaration's mirror (`.<name>.respell0.json`)
/// passes that limit for a long one.
///
/// Only "not found" means free. A candidate that cannot be inspected (a
/// directory without search permission, an I/O error) is an error naming it:
/// reading it as unused would send the write on to a create or rename that
/// fails for the same reason, or worse, onto an entry nobody looked at.
pub(crate) fn unused_sibling(
    path: &Path,
    kind: &str,
    tail: &str,
    reserved: &mut BTreeSet<String>,
    key: crate::ids_store::PathKey,
) -> anyhow::Result<PathBuf> {
    let parent = path.parent().unwrap_or(Path::new("."));
    let digest = name_digest(path, kind);
    let token = format!("{:016x}", name_token());
    let mut n = 0usize;
    loop {
        let candidate = parent.join(format!(".pbps-{kind}{n}-{digest}-{token}{tail}"));
        if reserved.contains(&key.path(&candidate)) {
            n += 1;
            continue;
        }
        // Only "not found" means free (`ids_store::entry`): a candidate that
        // cannot be looked at is an error naming it, since reading it as unused
        // would send the write on to a create or rename that fails for the
        // same reason, or onto an entry nobody looked at.
        if crate::ids_store::entry(&candidate)
            .with_context(|| format!("cannot choose a name for a {kind} file"))?
            .is_none()
        {
            // Where a second writer gets in: judged free, not yet claimed.
            #[cfg(test)]
            crate::ids_store::tests::after_name_judged_free(&candidate);
            reserved.insert(key.path(&candidate));
            return Ok(candidate);
        }
        n += 1;
    }
}

/// Random in production; fixed under test unless a test sets another.
#[cfg(not(test))]
fn name_token() -> u64 {
    rand::random()
}

#[cfg(test)]
fn name_token() -> u64 {
    crate::ids_store::tests::token_now()
}

/// The 16 hex characters that tell the transient names of different entries
/// apart: the SHA-256 of the kind and the entry's file name as the operating
/// system spells it. A name that is not UTF-8 is hashed as it is, so two such
/// names do not fall together through a lossy conversion.
fn name_digest(path: &Path, kind: &str) -> String {
    let name = path.file_name().unwrap_or_default().as_encoded_bytes();
    let mut digest =
        crate::declaration_file::digest_hex(&[b"pbps-transient\0", kind.as_bytes(), b"\0", name]);
    digest.truncate(16);
    digest
}

/// Creates `path` and fails if it exists. A plain write would truncate another
/// writer's temp; the token makes a shared name impossible, this is the backstop.
///
/// A file that stands in for another is born with no more than the owner bits
/// of `within`, so it is never open to someone the original is closed to.
pub(crate) fn create_exclusive(
    path: &Path,
    text: &str,
    within: Option<&std::fs::Permissions>,
) -> std::io::Result<()> {
    use std::io::Write as _;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    if let Some(within) = within {
        use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
        options.mode(within.mode() & 0o700);
    }
    #[cfg(not(unix))]
    let _ = within;
    options.open(path)?.write_all(text.as_bytes())
}

/// Writes through a temporary name in the same directory, so a crash leaves
/// either the old file or the new one (design §2.4 rule 4).
pub(crate) fn write_atomic(path: &Path, text: &str) -> anyhow::Result<()> {
    let dir = path.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir).with_context(|| format!("cannot create `{}`", dir.display()))?;
    let tmp = unused_sibling(path, "tmp", "", &mut BTreeSet::new(), Default::default())?;
    let written = create_exclusive(&tmp, text, None);
    // Not this call's file: refuse, and leave it for its owner.
    if let Err(taken) = &written
        && taken.kind() == std::io::ErrorKind::AlreadyExists
    {
        bail!(
            "cannot write `{}`: it exists already ({taken})",
            tmp.display()
        );
    }
    // A temp file this call made is not left behind when it fails: the reader
    // refuses a stray entry in the tree.
    let result = written
        .with_context(|| format!("cannot write `{}`", tmp.display()))
        .and_then(|()| {
            std::fs::rename(&tmp, path)
                .with_context(|| format!("cannot replace `{}`", path.display()))
        });
    if let Err(e) = result {
        return Err(match std::fs::remove_file(&tmp) {
            Ok(()) => e,
            Err(gone) if gone.kind() == std::io::ErrorKind::NotFound => e,
            Err(left) => e.context(format!("and could not remove `{}`: {left}", tmp.display())),
        });
    }
    Ok(())
}

pub(crate) fn shown(dirs: &Dirs, rel: &str) -> String {
    pbps_model::Text::new(format!("{}/{rel}", dirs.ids))
        .shown()
        .to_string()
}

fn read_tree(project: &Project) -> anyhow::Result<BTreeMap<String, String>> {
    read_ids_tree(&project.ids_dir()).map_err(Into::into)
}

// ----------------------------------------------------------------- place ----

/// The file name a dropped object keeps when no YAML names its place
/// (design §3.4 step 5): its last name and its uid.
pub(crate) fn aside(was: &str, uid: &Uid) -> String {
    let safe: String = was
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    // Windows keeps these names for devices whatever follows the first dot, so
    // `aux.r_1.json` cannot be created there. A declaration cannot be called
    // that on Windows either, and its file mirrors it; this name is ours.
    let stem = safe.split('.').next().unwrap_or_default();
    let numbered = |port: &str| {
        stem.len() == 4
            && stem[..3].eq_ignore_ascii_case(port)
            && stem.as_bytes()[3].is_ascii_digit()
    };
    let device = ["con", "prn", "aux", "nul"]
        .iter()
        .any(|d| stem.eq_ignore_ascii_case(d))
        || numbered("com")
        || numbered("lpt");
    let guard = if device { "_" } else { "" };
    let readable = format!("{guard}{safe}.{uid}.json");
    // The same limit and fallback as `pull`'s declaration names: an object name
    // near 255 bytes would otherwise name a file the filesystem refuses. The
    // uid keeps the hashed name unique and the reader takes a file by its
    // content, so the name carries no meaning. `~` is not in `safe`'s alphabet
    // (it becomes `_`), so no readable name can take a hashed one.
    if readable.len() <= crate::declaration_file::NAME_BUDGET {
        return readable;
    }
    let stem = crate::declaration_file::hashed_stem(&[was.as_bytes(), b"\0aside"]);
    format!("{stem}.{uid}.json")
}

/// Where the declarations say each identity lives: the mirrored path of the
/// file that declares it, a partition child's parent, and a table's columns in
/// YAML order. Identities with no declaration are simply absent from it: `plan`
/// keeps the file they already have.
pub(crate) fn declared_placement(
    dirs: &Dirs,
    ids: &IdsFile,
    paths: &DeclaredPaths,
) -> anyhow::Result<Placement> {
    // Built once: a lookup per declaration over the file itself is quadratic
    // in the schema (#1870).
    let index = ids.index();
    let mut placement = Placement::default();
    for (source, file) in &paths.files {
        // A declaration with no identity yet gets one from `plan`.
        let Some(uid) = source.uid_in(&index) else {
            continue;
        };
        placement
            .paths
            .insert(uid.clone(), dirs.mirrored(&file.path)?);
        if let Source::Table(name) = source {
            let order = file.columns.iter().filter_map(|column| {
                ids.columns
                    .iter()
                    .find(|(_, c)| c.table == *name && c.name == *column)
                    .map(|(u, _)| u.clone())
            });
            placement.order.insert(uid.clone(), order.collect());
        }
    }
    for (child, parent) in &paths.children {
        if let (Some(c), Some(p)) = (index.table_uid(child), index.table_uid(parent)) {
            placement.children.insert(c.clone(), p.clone());
        }
    }
    Ok(placement)
}

// ------------------------------------------------------------------- fmt ----

fn fmt(project: &Project, check: bool) -> anyhow::Result<()> {
    let dirs = Dirs::of(project);
    let tree = read_tree(project)?;
    let (mut changes, mut broken) = (Vec::new(), Vec::new());
    for (rel, text) in &tree {
        match ids_tree::parse(rel, text) {
            Ok(file) => {
                let canonical = ids_tree::render(&file);
                if &canonical != text {
                    changes.push((rel, canonical));
                }
            }
            Err(e) => broken.push(format!("{}: {e}", shown(&dirs, rel))),
        }
    }
    if !broken.is_empty() {
        for line in &broken {
            eprintln!("{line}");
        }
        bail!(
            "{} identity file(s) cannot be read, so none was rewritten; restore them from git or run `pbps ids resolve`",
            broken.len()
        );
    }
    if check {
        for (rel, _) in &changes {
            println!("{}", shown(&dirs, rel));
        }
        if !changes.is_empty() {
            bail!(
                "{} identity file(s) are not canonical; run `pbps ids fmt`",
                changes.len()
            );
        }
        return Ok(());
    }
    // After the `--check` return, which writes nothing and stays a read.
    crate::ids_store::refuse_linked_ids_dir(&project.root, &project.ids_dir())?;
    for (rel, canonical) in &changes {
        write_atomic(&project.ids_dir().join(rel), canonical)?;
        println!("rewrote {}", shown(&dirs, rel));
    }
    Ok(())
}

// --------------------------------------------------------------- resolve ----

fn has_markers(text: &str) -> bool {
    text.lines()
        .any(|l| l.starts_with("<<<<<<< ") || l.starts_with(">>>>>>> ") || l == "=======")
}

/// The old name a `renamed_from` gives a declaration, if it carries one.
fn renamed_from(loaded: &Loaded, kind: UidKind, name: &str) -> Option<String> {
    loaded.intents.iter().find_map(|intent| {
        let (from, to) = if let Intent::RenameTable { from, to } = intent
            && kind == UidKind::Table
        {
            (from.raw().to_string(), to.raw().to_string())
        } else if let Intent::RenameRole { from, to } = intent
            && kind == UidKind::Role
        {
            (from.raw().to_owned(), to.raw().to_owned())
        } else if let Intent::RenameType { from, to } = intent
            && kind == UidKind::Type
        {
            (from.raw().to_string(), to.raw().to_string())
        } else if let Intent::RenameSearch { from, to } = intent
            && kind == UidKind::Search
        {
            (from.raw().to_string(), to.raw().to_string())
        } else {
            return None;
        };
        (to == name).then_some(from)
    })
}

/// The declarations as the validator wants them: project-relative path, kind,
/// name, and the `renamed_from` they carry.
pub(crate) fn declarations(
    dirs: &Dirs,
    loaded: &Loaded,
    paths: &DeclaredPaths,
) -> Vec<Declaration> {
    paths
        .files
        .iter()
        .filter_map(|(source, file)| {
            let (kind, name) = source.identity()?;
            Some(Declaration {
                yaml: format!("{}/{}", dirs.schema, file.path),
                renamed_from: renamed_from(loaded, kind, &name),
                kind,
                name,
            })
        })
        .collect()
}

fn unmerged(project: &Project, dirs: &Dirs) -> anyhow::Result<BTreeMap<String, [bool; 3]>> {
    let out = crate::baseline::git(project.root(), &["ls-files", "-u", "-z", "--", &dirs.ids])
        .context("cannot list unmerged files (is this a git repository?)")?;
    let key = crate::ids_store::PathKey::probe(&project.ids_dir()).with_context(|| {
        format!(
            "cannot tell whether `{}` is case-sensitive",
            project.ids_dir().display()
        )
    })?;
    let mut stages: BTreeMap<String, [bool; 3]> = BTreeMap::new();
    for entry in out.split('\0').filter(|e| !e.is_empty()) {
        let (meta, path) = entry
            .split_once('\t')
            .context("unexpected `git ls-files` output")?;
        let stage: usize = meta
            .rsplit(' ')
            .next()
            .and_then(|s| s.parse().ok())
            .context("unexpected stage")?;
        // By the tree's key: git spells the path as the index has it, the
        // configuration as the user typed it, and on a case-insensitive
        // filesystem those may differ in case.
        if let Some(rel) = key.strip_prefix_str(path, &format!("{}/", dirs.ids)) {
            stages.entry(rel.to_owned()).or_default()[stage - 1] = true;
        }
    }
    Ok(stages)
}

fn resolve(project: &Project) -> anyhow::Result<()> {
    let dirs = Dirs::of(project);
    // First, before `unmerged` probes the directory (a probe can create a file),
    // and before any merge is written through a linked parent (#2804).
    crate::ids_store::refuse_linked_ids_dir(&project.root, &project.ids_dir())?;
    // Section 5, step 1: the YAML first. The ids conflict only where the YAML
    // does, so the declarations are what decides a clash, and they must be
    // settled before anything is decided by them.
    let files = pbps_load::schema_files(&project.schema_dir())
        .with_context(|| format!("cannot list `{}`", project.schema_dir().display()))?;
    let marked: Vec<String> = files
        .iter()
        .filter(|f| std::fs::read_to_string(f).is_ok_and(|t| has_markers(&t)))
        .map(|f| f.display().to_string())
        .collect();
    if !marked.is_empty() {
        bail!(
            "these declaration files still have merge conflict markers; resolve the YAML first:\n  {}",
            marked.join("\n  ")
        );
    }
    let (loaded, paths) = load(project)?;
    let mut views: BTreeMap<String, YamlView> = BTreeMap::new();
    for (source, file) in &paths.files {
        let Some((_, name)) = source.identity() else {
            continue;
        };
        views.insert(
            dirs.mirrored(&file.path)?,
            YamlView {
                name: Some(name),
                columns: file.columns.iter().map(|c| c.raw().to_owned()).collect(),
            },
        );
    }

    let mut merged = BTreeMap::new();
    let mut refusals: Vec<String> = Vec::new();
    for (rel, present) in unmerged(project, &dirs)? {
        let git_path = format!("{}/{rel}", dirs.ids);
        // The same rule as every other reader of the tree: a conflicted
        // `x.json.aside` is refused, not parsed.
        if !ids_tree::is_identity_file(&rel) {
            refusals.push(format!(
                "{git_path}: is not {}",
                ids_tree::IDENTITY_FILE_RULE
            ));
            continue;
        }
        let stage = |n: usize| -> anyhow::Result<Option<ids_tree::TreeFile>> {
            if !present[n - 1] {
                return Ok(None);
            }
            let text =
                // `./` makes the path relative to the project, which is where git
            // runs; a bare path is relative to the repository root, and in a
            // subdirectory that names another project's file or none.
            crate::baseline::git(project.root(), &["show", &format!(":{n}:./{git_path}")])?;
            Ok(Some(ids_tree::parse(&rel, &text)?))
        };
        let (base, ours, theirs) = match (stage(1), stage(2), stage(3)) {
            (Ok(b), Ok(o), Ok(t)) => (b, o, t),
            (b, o, t) => {
                for e in [b.err(), o.err(), t.err()].into_iter().flatten() {
                    refusals.push(format!("{git_path}: {e}"));
                }
                continue;
            }
        };
        let view = views.get(&rel).cloned().unwrap_or_default();
        match ids_merge::merge(base.as_ref(), ours.as_ref(), theirs.as_ref(), &view) {
            Ok(file) => {
                merged.insert(rel, file);
            }
            Err(conflicts) => {
                for c in conflicts {
                    refusals.push(format!(
                        "{git_path}: {} {} differs: ours {}, theirs {}\n  fix: {}",
                        c.section, c.uid, c.ours, c.theirs, c.remedy
                    ));
                }
            }
        }
    }
    // All or nothing: a half-resolved tree is worse than a conflicted one.
    if !refusals.is_empty() {
        for line in &refusals {
            eprintln!("{line}");
        }
        bail!(
            "{} conflict(s) the YAML cannot decide; nothing was written",
            refusals.len()
        );
    }
    for (rel, file) in &merged {
        let path = project.ids_dir().join(rel);
        match file {
            Some(file) => write_atomic(&path, &ids_tree::render(file))?,
            None => {
                std::fs::remove_file(&path)
                    .with_context(|| format!("cannot remove `{}`", path.display()))?;
                // The directories its last member leaves empty go too, as the
                // write's own removals do.
                crate::ids_store::prune_emptied_parents(&path, &project.ids_dir());
            }
        }
        println!(
            "{} {}",
            if file.is_some() { "merged" } else { "removed" },
            shown(&dirs, rel)
        );
    }

    // Section 5, step 3: the validator over what is on disk now. The sync that
    // creates, relocates and drops files is `plan`'s (PR 5); what it would do
    // shows here as findings, with `pbps plan` as the remedy.
    let tree = read_tree(project)?;
    let declared = declarations(&dirs, &loaded, &paths);
    let findings = ids_check::check(&Input {
        layout: dirs.layout(),
        declared: &declared,
        ids: &tree,
    });
    for f in &findings {
        println!(
            "{} {}: {}\n  fix: {}",
            f.code.as_str(),
            f.path,
            f.message,
            f.remedy
        );
    }
    if !findings.is_empty() {
        bail!("{} finding(s) remain after the merge", findings.len());
    }
    if merged.is_empty() {
        println!("no unmerged identity files; the tree is consistent");
    } else {
        println!("resolved; now `git add {}` and commit", dirs.ids);
    }
    Ok(())
}
