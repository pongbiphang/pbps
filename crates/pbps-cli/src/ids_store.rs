//! Where identities are read from and written to: the identity tree under
//! `ids_dir` (#2600, design §3, §6).
//!
//! Every reader of identities goes through [`read_opt`], and every writer
//! through [`plan`] and [`TreeWrite::apply`] (or [`write`], which does both).
//! `IdsFile` stays the in-memory model; the tree is how it rests on disk.
//!
//! Absent, empty and unreadable are three different things here. A project with
//! no tree is a fresh project; a tree that cannot be listed or read is an
//! error, never "no identities".
//!
//! **The write is the sync of design §3.4.** [`plan`] decides the whole new
//! tree, every refusal included, before [`TreeWrite::apply`] writes the first
//! byte, and it proves the result reads back to the very mapping it was made
//! from. An identity keeps its file unless its declaration moved: then the file
//! is written at the path the declaration mirrors and the old one removed
//! (step 2). A dropped object keeps its file (step 4), and one a live
//! declaration now wants the path of is sent aside to `<name>.<uid>.json`
//! (step 5). A table that becomes, stops being, or changes parent as a
//! partition has its record moved between files (step 6). An identity the
//! mapping no longer has (a withdrawn rebuild takes its replacement's away) has
//! its file removed: the mapping is the resolver's to decide, and the proof
//! below that the tree reads back to it is what keeps the store honest. What is
//! still refused is a live declaration with no place.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, bail};
use pbps_config::Project;
use pbps_load::{DeclaredPaths, read_ids_tree};
use pbps_model::ids_tree::{self, Body, Placement, TableBody, TreeFile};
use pbps_model::{IdsFile, Uid, UidKind};

use crate::ids_cmd::{Dirs, declared_placement, shown};

// ------------------------------------------------------------------ read ----

/// The project's identities, or `None` for a fresh project that has none yet.
///
/// `None` is only ever "there is nothing", never "I could not look".
pub(crate) fn read_opt(project: &Project) -> anyhow::Result<Option<IdsFile>> {
    let dir = project.config.ids_dir();
    let tree = read_ids_tree(&project.ids_dir())?;
    if tree.is_empty() {
        return Ok(None);
    }
    ids_tree::assemble(&tree).map(Some).with_context(|| {
        format!(
            "identity tree `{}` is inconsistent",
            pbps_model::Text::new(dir.display().to_string()).shown()
        )
    })
}

/// A readable identity tree that holds something this reader does not
/// support (a symlink, a submodule, a file that is not `.json` text, bytes that
/// are not UTF-8). It is typed so a caller can tell it from a failure to read
/// Git at all: the first is a fact about the commit, which no repair of the
/// repository changes, and the second is the case a repair advice is for.
#[derive(Debug)]
pub(crate) struct UnsupportedIdentityEntry(String);

impl std::fmt::Display for UnsupportedIdentityEntry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for UnsupportedIdentityEntry {}

/// Every file git has under `ids_dir_rel` (as git names it) at `rev`, by path
/// relative to it, for reading history. A symlink, submodule or file that is
/// not a `.json` text file is refused, as the working-tree reader refuses it.
pub(crate) fn tree_at(
    root: &Path,
    rev: &str,
    ids_dir_rel: &str,
) -> anyhow::Result<BTreeMap<String, String>> {
    let below = format!("{ids_dir_rel}/");
    let mut files = BTreeMap::new();
    crate::baseline::git_objects::read_with(
        root,
        rev,
        ids_dir_rel,
        // The directory's own entry too: at a revision where `ids_dir` is a
        // symlink, a file or a submodule, the listing names that one entry and
        // nothing below it, which must not read as an empty tree.
        |path, _mode| path == ids_dir_rel || path.starts_with(&below),
        |path, mode, bytes| {
            let shown = pbps_model::Text::new(path.to_owned()).shown().to_string();
            let unsupported = |detail: String| anyhow::Error::new(UnsupportedIdentityEntry(detail));
            if path == ids_dir_rel {
                return Err(unsupported(format!(
                    "`{shown}` at `{rev}` is not a directory of identity files (git mode {mode})"
                )));
            }
            if !(matches!(mode, "100644" | "100755") && ids_tree::is_identity_file(path)) {
                return Err(unsupported(format!(
                    "`{shown}` at `{rev}` is not {}",
                    ids_tree::IDENTITY_FILE_RULE
                )));
            }
            let text = std::str::from_utf8(bytes)
                .map_err(|e| unsupported(format!("`{shown}` at `{rev}` is not UTF-8: {e}")))?;
            files.insert(path[below.len()..].to_owned(), text.to_owned());
            Ok(())
        },
    )?;
    Ok(files)
}

/// The files `plan` and the other commands must not write over: the project
/// file and every file of the tree that exists. A file of the tree not yet written is not listed, so every
/// command that writes somewhere the user names also calls
/// [`refuse_output_inside`].
///
/// A tree that cannot be listed is an error, not a tree with no files: the
/// files it hides are the ones an output could reach through a hard link, and
/// not every command that writes an output reads the identities first.
pub(crate) fn protected(project: &Project) -> anyhow::Result<Vec<PathBuf>> {
    let mut out = vec![project.config_file()];
    let tree = read_ids_tree(&project.ids_dir())?;
    out.extend(tree.keys().map(|rel| project.ids_dir().join(rel)));
    Ok(out)
}

/// Refuses an output destination inside the identity tree, whether or not the
/// file exists yet and however the path reaches it (a symlinked parent
/// included): a file written there becomes an identity file or collides with
/// one the next `plan` writes.
pub(crate) fn refuse_output_inside(project: &Project, destination: &Path) -> anyhow::Result<()> {
    // By the tree's own key: on a case-insensitive filesystem `.PBPS/IDS/x` is
    // inside `.pbps/ids`.
    let key = PathKey::probe(&project.ids_dir()).with_context(|| {
        format!(
            "cannot tell whether `{}` is case-sensitive",
            project.ids_dir().display()
        )
    })?;
    refuse_output_inside_keyed(project, destination, key)
}

fn refuse_output_inside_keyed(
    project: &Project,
    destination: &Path,
    key: PathKey,
) -> anyhow::Result<()> {
    let inside = key
        .strip_prefix(
            &crate::paths::absolute(destination)?,
            &crate::paths::absolute(&project.ids_dir())?,
        )
        .is_some();
    if inside {
        bail!(
            "`{}` is inside the identity tree `{}`, which only pbps writes; write it elsewhere",
            pbps_model::Text::new(destination.display().to_string()).shown(),
            pbps_model::Text::new(project.config.ids_dir().display().to_string()).shown()
        );
    }
    Ok(())
}

// ----------------------------------------------------------------- write ----

/// A write that cannot be made, decided before anything is written.
fn refused(detail: String) -> anyhow::Error {
    anyhow::anyhow!("cannot write the identity tree: {detail}; nothing was written")
}

/// How the filesystem the tree lives on tells paths apart (#2770). Every
/// collision decision of a write (the planner's, the read-back proof's, the
/// removal check's, the generated names') compares `of(path)`, never the raw
/// path: on a case-insensitive filesystem `Customer.json` and `customer.json`
/// are one file, and a comparison that calls them two loses one of them.
/// Where case is significant the key is the path itself.
///
/// Folding is lower-casing. What this key does not model is not answered here:
/// it is refused before any write or stated as a limit in SPEC 5.6 (DEC-3448.1);
/// `same_file` at removal time still asks the filesystem about aliases.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct PathKey {
    fold: bool,
}

impl PathKey {
    pub(crate) fn of(self, path: &str) -> String {
        if self.fold {
            path.to_lowercase()
        } else {
            path.to_owned()
        }
    }

    /// Whether two destinations of one write are two files although their
    /// portable keys (`ids_check::portable_key`) agree. Only one such pair
    /// exists: a case-only pair (`ids_check::case_only`, the predicate
    /// `validate` uses too), where this disk keeps case apart. That is
    /// `ids.case-collision`, which the tree may hold where case is significant
    /// (DEC-2600.10). Every other pair with one key, a canonically equivalent
    /// pair whose lowercase forms agree included, is one file on some disk that
    /// normalises names or ignores case; no probe answers normalisation
    /// (DEC-3448.1), and the tree is committed and checked out elsewhere, so
    /// such a pair is refused on every disk. `of` stays as it is for moves, the
    /// read-back proof and removals, which are about this disk's files.
    pub(crate) fn apart(self, a: &str, b: &str) -> bool {
        !self.fold && pbps_model::ids_check::case_only(a, b)
    }

    pub(crate) fn path(self, path: &Path) -> String {
        let text = path.to_string_lossy();
        // Where `\` separates too, `join("a/b")` keeps its `/` and
        // `parent().join(name)` adds a `\`: one path, two spellings. A key is
        // only ever compared, never opened, so it is spelled one way.
        #[cfg(windows)]
        let text = text.replace('\\', "/");
        self.of(&text)
    }

    /// What is left of `path` below `prefix`, comparing component by component
    /// by key (`Some("")`-like empty when they are equal); `None` when `path`
    /// is not `prefix` or below it.
    pub(crate) fn strip_prefix(self, path: &Path, prefix: &Path) -> Option<PathBuf> {
        let mut rest = path.components();
        for want in prefix.components() {
            let got = rest.next()?;
            if self.of(&got.as_os_str().to_string_lossy())
                != self.of(&want.as_os_str().to_string_lossy())
            {
                return None;
            }
        }
        Some(rest.as_path().to_path_buf())
    }

    /// [`strip_prefix`](Self::strip_prefix) for `/`-separated text, as git and
    /// the configuration spell paths.
    pub(crate) fn strip_prefix_str<'a>(self, path: &'a str, prefix: &str) -> Option<&'a str> {
        let head = path.get(..prefix.len())?;
        (self.of(head) == self.of(prefix)).then(|| &path[prefix.len()..])
    }

    /// The key of the filesystem under `dir` (or the nearest ancestor that
    /// exists, when the tree is not there yet). An answer that cannot be had is
    /// an error, never "case-sensitive": that guess is the one that loses files.
    pub(crate) fn probe(dir: &Path) -> std::io::Result<Self> {
        Self::probe_on(dir, &device_of)
    }

    /// [`probe`](Self::probe) with the device lookup given, so a mount boundary
    /// can be tested without a mount.
    fn probe_on(
        dir: &Path,
        device: &dyn Fn(&Path) -> std::io::Result<u64>,
    ) -> std::io::Result<Self> {
        let base = dir
            .ancestors()
            .find(|d| d.is_dir())
            .unwrap_or(Path::new("."));
        // Looked at without writing: `plan --check` must work on a read-only
        // checkout. The tree's own directory first; when it is empty, each
        // directory above it on the same device (the project directory holds
        // `pbps.yml`, so this normally answers). A directory on another device
        // is another filesystem and says nothing about this one. Case folding
        // can be set per directory (ext4 casefold, NTFS), so an ancestor's
        // answer is the best a read-only look can give, never a better one than
        // the directory's own.
        let here = device(base)?;
        for (depth, above) in base.ancestors().enumerate() {
            let above = if above.as_os_str().is_empty() {
                Path::new(".")
            } else {
                above
            };
            if depth > 0 && device(above).ok() != Some(here) {
                continue;
            }
            let entries = match std::fs::read_dir(above) {
                Ok(entries) => entries,
                // A directory above that cannot be listed offers nothing; the
                // tree's own must be readable.
                Err(e) if depth > 0 && e.kind() == std::io::ErrorKind::PermissionDenied => continue,
                Err(e) => return Err(e),
            };
            // One listing: the filesystem's own answer to which spellings exist.
            let listed: BTreeSet<String> = entries
                .map(|entry| entry.map(|e| e.file_name().to_string_lossy().into_owned()))
                .collect::<Result<_, _>>()?;
            for name in &listed {
                let twin = if name.to_uppercase() != *name {
                    name.to_uppercase()
                } else {
                    name.to_lowercase()
                };
                if twin == *name {
                    continue;
                }
                // Both spellings listed as entries: two files, a definite answer
                // (hard links or symlinks to one file do not make it fold: they
                // are two entries).
                if listed.contains(&twin) {
                    return Ok(Self { fold: false });
                }
                // Only one spelling listed: if the other still resolves, the
                // filesystem folds. Not followed through a link: the entry
                // itself is what is asked for.
                return match std::fs::symlink_metadata(above.join(&twin)) {
                    Ok(_) => Ok(Self { fold: true }),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self { fold: false }),
                    Err(e) => Err(e),
                };
            }
        }
        // Nothing to look at anywhere: make an entry, look for its twin, take it
        // away.
        let probe = base.join(format!(".PbpsCaseProbe{}", std::process::id()));
        match std::fs::write(&probe, b"") {
            Ok(()) => {}
            // This process cannot write here, so a write of the tree is refused
            // anyway; the key only decides what a check or a refusal says. Take
            // the answer that cannot lose a file: fold. The cost is a refusal
            // of two paths that differ only in case, on a directory that cannot
            // be written.
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::ReadOnlyFilesystem
                ) =>
            {
                return Ok(Self { fold: true });
            }
            Err(e) => return Err(e),
        }
        let found =
            std::fs::symlink_metadata(base.join(format!(".pbpscaseprobe{}", std::process::id())));
        std::fs::remove_file(&probe)?;
        match found {
            Ok(_) => Ok(Self { fold: true }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self { fold: false }),
            Err(e) => Err(e),
        }
    }

    /// A key that folds case whatever the disk says, for tests on Linux.
    #[cfg(test)]
    pub(crate) fn folding() -> Self {
        Self { fold: true }
    }
}

/// What one write changes, decided and checked, not yet written.
#[derive(Debug, Default)]
pub(crate) struct TreeWrite {
    dir: PathBuf,
    /// Files whose bytes change or that do not exist yet, by path relative to
    /// `dir`.
    files: BTreeMap<String, String>,
    /// Files that stop existing: the old path of an identity file that moved,
    /// and the own file of a table that became a partition.
    removals: Vec<String>,
    /// Entries the disk has under another spelling of the name a declaration
    /// asks for (`Customer.json` for `customer.json`), by the path wanted,
    /// parents before what they hold. Always empty where case is significant:
    /// there another spelling is another path, and the file moves.
    respell: Vec<String>,
    /// For each old path in `removals` whose own object has a new file under
    /// `files`: every path under `files` that now holds an identity the old file
    /// held (its own, its columns, its partition children, its moves). The old
    /// path is a copy only once all of them are placed, and the only copy of
    /// whichever is not (#3637): a file can hold several identities, and a child
    /// that detaches goes to a file of its own. An identity whose new file is not
    /// under `files` is on disk already, and a dropped one needs nothing, so
    /// neither is in the set. A removal with no file to take its content (a
    /// dropped file) is not here.
    moved: BTreeMap<String, BTreeSet<String>>,
    /// Whether the filesystem holding the tree folds case, as the plan decided.
    key: PathKey,
}

impl TreeWrite {
    /// The names a temp file or an aside must not take: every planned
    /// destination and each of its ancestors (a declaration may be called
    /// `.a.json.tmp/b.yml`), by key, on top of what already exists on disk.
    fn reserved_names(&self) -> BTreeSet<String> {
        self.files
            .keys()
            .chain(&self.respell)
            .flat_map(|rel| Path::new(rel).ancestors())
            .map(|a| self.key.path(&self.dir.join(a)))
            .collect()
    }

    /// Nothing to write, move or remove: the tree is what the mapping and the
    /// declarations say it should be.
    pub(crate) fn is_empty(&self) -> bool {
        self.files.is_empty() && self.removals.is_empty() && self.respell.is_empty()
    }

    /// A file this write removes and the one it writes in its place, when the
    /// two paths differ only in case. Where case is significant that is an
    /// ordinary move, and it is also what a checkout shows when the rename was
    /// made on a filesystem that ignores case and git did not record it:
    /// running `pbps plan` there again changes nothing, so `--check` says more.
    pub(crate) fn case_only_move(&self) -> Option<(&str, &str)> {
        self.removals.iter().find_map(|old| {
            let new = self
                .files
                .keys()
                .find(|new| new.to_lowercase() == old.to_lowercase())?;
            Some((old.as_str(), new.as_str()))
        })
    }

    /// Writes every file next to its final name first, and only then renames
    /// them into place, so a failure while writing leaves the tree as it was.
    /// What moved is removed after the new files are in place: a crash in
    /// between leaves both, never neither, and the next read names the
    /// duplicate (`ids.duplicate-uid`, remedy: delete the old file).
    ///
    /// A move can turn a file into a directory (`a.json` becomes
    /// `a.json/a.json`) or back. The old path then blocks the new one, so it
    /// is first renamed to a sibling `.pbps-aside<n>-<digest>-<token>`, which is not
    /// a `.json` file: a crash with an aside left makes the next read refuse and name
    /// that entry, which holds the only copy of the old file and is renamed
    /// back by hand. A crash before the aside leaves the tree as it was; after
    /// the new files are in place it leaves both copies; the aside is deleted
    /// together with the removals, last.
    ///
    /// A failure says how far the write got ([`Written`], read back with
    /// [`written_of`]): what was placed stays placed, so a caller cannot tell
    /// from the error's text whether anything is recorded.
    pub(crate) fn apply(&self) -> anyhow::Result<()> {
        let mut staged = Staged::default();
        let mut progress = Progress::default();
        let result = self.stage_and_place(&mut staged, &mut progress);
        // A stop between two placements: the old copies of the files placed so far
        // are established now, before the undo, from the set-asides that stay (the
        // pending files' are put back by it). An old file counts only once EVERY
        // file that holds one of its identities is placed: until then it may be the
        // only copy of one of them (a parent's file holds its children's). After a
        // whole placement every file is placed, so every removal is a candidate
        // and the rule is met by construction.
        if result.is_err() && !progress.placement_done && !progress.placed.is_empty() {
            let placed: Vec<PathBuf> = progress.placed.iter().map(|r| self.dir.join(r)).collect();
            let candidates: Vec<&String> = self
                .moved
                .iter()
                .filter(|(_, news)| news.iter().all(|new| progress.placed.contains(new)))
                .map(|(old, _)| old)
                .collect();
            progress.old_copies = self.old_copies(candidates, &placed, staged.kept_asides());
        }
        staged.settle(result).map_err(|cause| {
            anyhow::Error::new(WriteStopped {
                cause,
                written: progress.written(self),
            })
        })
    }

    /// Which of `candidates`, planned paths of old files, are old copies, and where
    /// each stands: the one rule both stops use, so a path is never named that has
    /// not passed it. What was set aside is where it went: the aside was made under
    /// the spelling of the new path, the candidate carries the old one, and they are
    /// compared by key. A path that is the very file this write placed is not an old
    /// copy. The plan never removes a path with the key of one it places; this asks
    /// the filesystem about the aliases the key does not model (another case table,
    /// Unicode normalisation).
    ///
    /// A candidate that could not be compared with a placed file is kept and says
    /// so (`differs` false): "cannot tell" is never "different", so it is neither
    /// advised for deletion nor removed.
    fn old_copies(
        &self,
        candidates: Vec<&String>,
        placed: &[PathBuf],
        asides: &[(PathBuf, PathBuf)],
    ) -> Vec<Candidate> {
        candidates
            .into_iter()
            .filter_map(|rel| {
                let path = redirected(&self.dir.join(rel), asides, self.key);
                let mut differs = true;
                for new in placed {
                    match same_file(&path, new) {
                        Sameness::Same => return None,
                        Sameness::Different => {}
                        Sameness::Unknown => differs = false,
                    }
                }
                Some(Candidate {
                    rel: rel.clone(),
                    path,
                    differs,
                })
            })
            .collect()
    }

    /// The body of [`apply`](Self::apply). Everything it stages is recorded in
    /// `staged`, which takes it away again if this returns an error before the
    /// first file is placed, and takes away only what is still pending after it.
    /// Nothing here undoes anything, so a `?` added later cannot skip the undo.
    fn stage_and_place(&self, staged: &mut Staged, progress: &mut Progress) -> anyhow::Result<()> {
        // Each file's path under the identity directory, its temp file and the
        // destination that is renamed to. The path travels with the pair, so that
        // what `progress` records as placed is the file that was placed.
        let mut files: Vec<(&String, PathBuf, PathBuf)> = Vec::new();
        // Names a temp file or an aside must not take: every planned
        // destination and each of its ancestors (a declaration may be called
        // like the temp file of another: `.pbps-tmp0-<digest>-<token>/b.yml`), on top
        // of what already exists on disk.
        let key = self.key;
        let mut reserved = self.reserved_names();
        for (rel, text) in &self.files {
            let path = self.dir.join(rel);
            let parent = path.parent().unwrap_or(Path::new("."));
            // An ancestor that is a file today is about to be a directory.
            let mut ancestor = self.dir.clone();
            for part in Path::new(rel)
                .parent()
                .into_iter()
                .flat_map(Path::components)
            {
                ancestor.push(part);
                if entry(&ancestor)?.is_some_and(|m| !m.is_dir()) {
                    staged.set_aside(&ancestor, &mut reserved, key)?;
                }
            }
            let mut missing: Vec<PathBuf> = Vec::new();
            // Raw is right: `parent` was built by joining onto `self.dir`.
            for d in parent.ancestors().take_while(|d| d.starts_with(&self.dir)) {
                // A link is followed, as `exists` did: a symlink to a
                // directory is a directory this write does not create.
                if followed(d)?.is_some() {
                    break;
                }
                missing.push(d.to_path_buf());
            }
            missing.reverse();
            // Recorded before the create: `create_dir_all` can make some of
            // them and then fail.
            staged.created(missing);
            std::fs::create_dir_all(parent)
                .with_context(|| format!("cannot create `{}`", parent.display()))?;
            let tmp = crate::ids_cmd::unused_sibling(&path, "tmp", "", &mut reserved, key)?;
            // Recorded before the write: `write` can create the file and then
            // fail (no space, an I/O error), and the undo must find what the
            // call may have left.
            staged.temp(&tmp);
            files.push((rel, tmp.clone(), path));
            if let Err(e) = write_staged(&tmp, text) {
                // Not this write's file: the undo must leave it.
                if e.kind() == std::io::ErrorKind::AlreadyExists {
                    staged.not_ours(&tmp);
                }
                return Err(e).with_context(|| format!("cannot write `{}`", tmp.display()));
            }
        }
        for (rel, tmp, path) in &files {
            // A directory the new file takes the place of (a move the other
            // way round).
            if entry(path)?.is_some_and(|m| m.is_dir()) {
                staged.set_aside(path, &mut reserved, key)?;
            }
            std::fs::rename(tmp, path)
                .map_err(anyhow::Error::new)
                .with_context(|| format!("cannot replace `{}`", path.display()))?;
            // From here the file stays whatever follows (both copies of what
            // moved, as after a crash); the rest of the temp files go, and the
            // directory the next file was to replace is put back.
            staged.placed(tmp);
            progress.placed.push((*rel).clone());
        }
        staged.commit();
        progress.placement_done = true;
        let placed: Vec<PathBuf> = files.iter().map(|(_, _, path)| path.clone()).collect();
        let asides = staged.asides();
        let old_copies = self.old_copies(self.removals.iter().collect(), &placed, asides);
        progress.old_copies.clone_from(&old_copies);
        let mut undecided = Vec::new();
        for Candidate { rel, path, differs } in &old_copies {
            // Not removed unless the comparison with every placed file was made and
            // said different: a spelling that may be a placed file is not deleted.
            if !differs {
                undecided.push(path);
                continue;
            }
            std::fs::remove_file(path)
                .with_context(|| format!("cannot remove `{}`", path.display()))?;
            progress.removed.push(rel.clone());
            // A directory a move emptied goes too; one that still holds
            // something stays. That covers a case-only directory rename
            // (`Sales/` to `sales/`, one directory on a case-insensitive
            // filesystem): the placed files are in it, so `remove_dir` refuses.
            prune_emptied_parents(path, &self.dir);
        }
        if !undecided.is_empty() {
            let shown: Vec<_> = undecided
                .iter()
                .map(|path| format!("`{}`", path.display()))
                .collect();
            bail!(
                "cannot tell whether {} is a file this write placed, so it was not removed",
                shown.join(", ")
            );
        }
        // A directory that stood at a destination is empty when it held only
        // empty directories: that is nothing to account for, so it goes. What
        // is left of anything else stays and is reported below. One place
        // decides it, so no caller has to know the shape.
        for (_, aside) in asides {
            if entry(aside)?.is_some_and(|m| m.is_dir()) {
                remove_empty_tree(aside)
                    .with_context(|| format!("cannot inspect `{}`", aside.display()))?;
            }
        }
        // An aside nothing removed holds a file the write did not account for:
        // keep it, and say where it is.
        let mut left = None;
        for (orig, aside) in asides {
            if entry(aside)?.is_some() {
                left = Some((orig, aside));
                break;
            }
        }
        if let Some((orig, aside)) = left {
            bail!(
                "`{}` was moved aside to `{}`, and the write did not remove what is there",
                orig.display(),
                aside.display()
            );
        }
        // Last: nothing waits on a spelling, so a failure here leaves a write
        // that is whole.
        self.respell_entries(&mut reserved)
    }

    /// Gives every entry in `respell` the spelling the plan wants.
    ///
    /// It runs after the write itself, so a failure here leaves a tree that
    /// holds everything and only spells an entry the old way: the next plan is
    /// this step alone.
    ///
    /// Where names fold, a rename onto another spelling of the same name is
    /// not something every filesystem performs (measured on Linux casefold: it
    /// reports success and changes nothing), and a replacing rename keeps the
    /// name that was there. A rename through a free name works wherever a
    /// rename does, so that is the one way taken. The name in the middle ends
    /// in `.json`, which the reader takes for a file and for a directory
    /// alike: a crash between the two renames leaves a tree that reads back to
    /// the same mapping, and the next plan moves each declared file from there
    /// to its place.
    fn respell_entries(&self, reserved: &mut BTreeSet<String>) -> anyhow::Result<()> {
        let key = self.key;
        let mut respelled = false;
        for rel in &self.respell {
            let wanted = self.dir.join(rel);
            let (Some(parent), Some(name)) =
                (wanted.parent(), wanted.file_name().and_then(|n| n.to_str()))
            else {
                continue;
            };
            // Asked of the directory, not assumed: the write above may have
            // made the entry anew under the wanted spelling (a file that became
            // a directory), or taken it away.
            let entries = match std::fs::read_dir(parent) {
                Ok(entries) => entries,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => {
                    return Err(e).with_context(|| format!("cannot list `{}`", parent.display()));
                }
            };
            let mut twins = Vec::new();
            for entry in entries {
                let found = entry
                    .with_context(|| format!("cannot list `{}`", parent.display()))?
                    .file_name()
                    .to_string_lossy()
                    .into_owned();
                if key.of(&found) == key.of(name) {
                    twins.push(found);
                }
            }
            // Two entries the key calls one name: this directory does not fold
            // them, whatever the key says, and neither is the other's spelling.
            let [found] = twins.as_slice() else {
                continue;
            };
            if found == name {
                continue;
            }
            let from = parent.join(found);
            let via = crate::ids_cmd::unused_sibling(&from, "respell", ".json", reserved, key)?;
            rename_through(&from, &via, &wanted)?;
            eprintln!(
                "note: `{}` is now spelled `{}`, as its declaration is",
                from.display(),
                wanted.display()
            );
            respelled = true;
        }
        if respelled {
            // Measured (git 2.53, `core.ignorecase` as `git init` sets it where
            // names fold): `git status` and `git add -A` see no change, and
            // `git mv` refuses a directory. Without this a checkout elsewhere
            // keeps the old spelling and `plan --check` there stays stale.
            eprintln!(
                "note: git may not record a change of case made on this filesystem; if `git \
                 status` does not show it, run `git rm -r -q --cached \"{dir}\"` and then `git \
                 add \"{dir}\"`",
                dir = self.dir.display()
            );
        }
        Ok(())
    }
}

/// Renames `from` to `wanted`, another spelling of its name, by way of `via`,
/// a free name beside it, and never onto an entry that is already there.
fn rename_through(from: &Path, via: &Path, wanted: &Path) -> anyhow::Result<()> {
    let cannot = || {
        format!(
            "the identity files are written, but `{}` could not be renamed to `{}`",
            from.display(),
            wanted.display()
        )
    };
    std::fs::rename(from, via).with_context(cannot)?;
    // Free now, where names fold. Anything still there is another entry, and
    // a rename onto it would replace it.
    let placed = match std::fs::symlink_metadata(wanted) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => std::fs::rename(via, wanted),
        Ok(_) => Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "another entry has that name",
        )),
        Err(e) => Err(e),
    };
    placed.map_err(|e| {
        let e = anyhow::Error::new(e).context(cannot());
        match std::fs::rename(via, from) {
            Ok(()) => e,
            Err(left) => e.context(format!(
                "`{}` is still at `{}` ({left}); rename it back",
                from.display(),
                via.display()
            )),
        }
    })
}

/// Refuses an identity directory reached through a symbolic link that lies in
/// the project, before anything is written (#2804).
///
/// `create_dir` and `create_dir_all` follow links. A linked `.pbps` would take
/// the identity files to the link's target, where the checkout's git does not
/// record them.
///
/// One rule, judged by real location and not by spelling: every component of
/// `ids_dir`, from its first, is looked at without being followed. A link is
/// refused when the real location of the directory it sits in is the project
/// root or below it. A link whose parent is outside the project is followed: a
/// checkout may live behind a link, and `../shared/ids` may be one.
/// Real locations are compared component-wise, so `proj-2` is not in `proj`.
/// `..` and `.` are never links; the parent of the next component is resolved
/// by `canonicalize`.
///
/// Absent, a directory, a link and unreadable differ. A component that is not
/// there is a directory the write will create, so it is not looked at again;
/// it is counted. A normal component below it adds one, `..` removes one and
/// `.` changes nothing. When the count is back at zero (`a/../.pbps` with `a`
/// absent) the walk looks at the filesystem again from the directory it had
/// reached, because creating `a` makes `a/..` that directory. A walk that ends
/// with the count above zero has found no link: nothing below exists. More
/// `..` than pending components is ordinary inspection of `..`. A component
/// that cannot be inspected, or whose parent cannot be resolved, is an error
/// that names it, never "no link". A component that is a file also ends the
/// walk: the write that follows refuses it with its own message. A refusal
/// names the link as the user spelled the path. A drive prefix and the root
/// are passed without being looked at: they are not entries of a directory.
pub(crate) fn refuse_linked_ids_dir(root: &Path, ids_dir: &Path) -> anyhow::Result<()> {
    use std::io::ErrorKind::{NotADirectory, NotFound};
    let shown = |path: &Path| pbps_model::escape::Escaped(&path.display().to_string()).to_string();
    // An empty path is the working directory, as `Project::load` reads it.
    let real = |path: &Path| {
        std::fs::canonicalize(if path.as_os_str().is_empty() {
            Path::new(".")
        } else {
            path
        })
        .with_context(|| format!("cannot inspect `{}`", shown(path)))
    };
    // `at` is the last directory that is really there; `spelled` is the path as
    // the user wrote it, for the message. They differ after a missing part.
    let mut at = PathBuf::new();
    let mut spelled = PathBuf::new();
    // Directories the write will create below `at`. Nothing is inspected while
    // there are any: a later `..` can leave them, and then `at` is the
    // directory the write is in, links and all.
    let mut pending = 0usize;
    for part in ids_dir.components() {
        spelled.push(part);
        // A drive prefix and the root are where a path starts, not entries of a
        // directory, so neither can be a link and there is nothing to inspect.
        // Windows refuses to look at a verbatim prefix alone (`\\?\C:`), and
        // `canonicalize` spells every path with one.
        if matches!(part, Component::Prefix(_) | Component::RootDir) {
            at.push(part);
            continue;
        }
        if pending > 0 {
            match part {
                Component::CurDir => {}
                Component::ParentDir => pending -= 1,
                Component::Prefix(_) | Component::RootDir | Component::Normal(_) => pending += 1,
            }
            continue;
        }
        let probe = at.join(part);
        match std::fs::symlink_metadata(&probe) {
            Ok(meta) if meta.file_type().is_symlink() => {
                if real(&at)?.starts_with(real(root)?) {
                    bail!(
                        "`{}` is a symbolic link, so the identity tree `{}` would be written where this project's git does not record it; replace the link with a real directory and run the command again; nothing was written",
                        shown(&spelled),
                        shown(ids_dir)
                    );
                }
            }
            Ok(meta) if meta.is_dir() => {}
            // A file, or a followed link to one: the write refuses it.
            Ok(_) => return Ok(()),
            Err(e) if e.kind() == NotFound => pending = 1,
            Err(e) if e.kind() == NotADirectory => return Ok(()),
            Err(e) => return Err(e).with_context(|| format!("cannot inspect `{}`", shown(&probe))),
        }
        if pending == 0 {
            at = probe;
        }
    }
    Ok(())
}

/// What `path` is, not followed through a link, or `None` when the filesystem
/// says it is not there. Only "not found" means absent: an entry that cannot be
/// looked at (a directory above it without search permission, an I/O error) is
/// an error naming it, never "nothing there". A write that read it as absent
/// would go on to create or rename over something nobody saw.
pub(crate) fn entry(path: &Path) -> anyhow::Result<Option<std::fs::Metadata>> {
    absent_is_none(std::fs::symlink_metadata(path), path)
}

/// [`entry`] through a link: what a link points at, `None` for a link whose
/// target is not there.
fn followed(path: &Path) -> anyhow::Result<Option<std::fs::Metadata>> {
    absent_is_none(std::fs::metadata(path), path)
}

fn absent_is_none(
    found: std::io::Result<std::fs::Metadata>,
    path: &Path,
) -> anyhow::Result<Option<std::fs::Metadata>> {
    match found {
        Ok(meta) => Ok(Some(meta)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("cannot inspect `{}`", path.display())),
    }
}

/// Removes the directories `path` sat in, from the nearest up, while they are
/// empty, and stops below `root`. One that still holds something stays, which
/// is how a case-only directory rename (one directory on a case-insensitive
/// filesystem) keeps the files placed in it.
pub(crate) fn prune_emptied_parents(path: &Path, root: &Path) {
    let mut parent = path.parent();
    // Raw is right: `path` comes from `root` (or an aside beside such a path),
    // so the prefix is `root` as spelled.
    while let Some(dir) = parent.filter(|d| *d != root && d.starts_with(root)) {
        if std::fs::remove_dir(dir).is_err() {
            break;
        }
        parent = dir.parent();
    }
}

/// Removes `dir` when it holds nothing but empty directories, however deep, and
/// says whether it did. A file, a symlink or any other entry keeps the whole
/// tree as it is (`Ok(false)`); an entry that cannot be read is an error, never
/// "empty".
pub(crate) fn remove_empty_tree(dir: &Path) -> std::io::Result<bool> {
    let mut empty = true;
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if std::fs::symlink_metadata(&path)?.is_dir() {
            empty &= remove_empty_tree(&path)?;
        } else {
            empty = false;
        }
    }
    if empty {
        std::fs::remove_dir(dir)?;
    }
    Ok(empty)
}

/// Where `path` is now: under its aside when it, or a directory above it, was
/// set aside, else where it was. Compared by key: the aside is named after the
/// new path's spelling and `path` carries the old one.
fn redirected(path: &Path, asides: &[(PathBuf, PathBuf)], key: PathKey) -> PathBuf {
    for (orig, aside) in asides {
        if let Some(rest) = key.strip_prefix(path, orig) {
            // `join("")` would add a trailing slash and make the file a directory.
            return if rest.as_os_str().is_empty() {
                aside.clone()
            } else {
                aside.join(rest)
            };
        }
    }
    path.to_path_buf()
}

/// Writes one temp file. Under test a fault can be armed (`tests::fail_write_number`)
/// that creates the file and then fails, as a full disk does part-way.
fn write_staged(tmp: &Path, text: &str) -> std::io::Result<()> {
    #[cfg(test)]
    if tests::fault_now() {
        crate::ids_cmd::create_exclusive(tmp, &text[..text.len() / 2])?;
        return Err(std::io::Error::other("injected: no space left on device"));
    }
    crate::ids_cmd::create_exclusive(tmp, text)
}

/// The device a path is on: `st_dev` on Unix. Elsewhere the volume (drive or
/// share prefix) stands in, as the standard library offers no volume serial.
fn device_of(path: &Path) -> std::io::Result<u64> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Ok(std::fs::metadata(path)?.dev())
    }
    #[cfg(not(unix))]
    {
        use std::hash::{Hash, Hasher};
        let full = std::fs::canonicalize(path)?;
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        full.components().next().hash(&mut hasher);
        Ok(hasher.finish())
    }
}

/// Whether two paths name one file or directory on disk, decided by the
/// filesystem (device and inode on Unix, the final path the system resolves
/// elsewhere), so a case-insensitive filesystem or a `..` in the path cannot
/// make a file look like two. A path the filesystem says does not exist is
/// nobody's twin; one it could not be asked about is not known to be anybody's
/// (`Unknown`), which is never read as different (#3637).
fn same_file(a: &Path, b: &Path) -> Sameness {
    #[cfg(unix)]
    let (x, y) = {
        use std::os::unix::fs::MetadataExt;
        let id = |path: &Path| std::fs::metadata(path).map(|m| (m.dev(), m.ino()));
        (id(a), id(b))
    };
    #[cfg(not(unix))]
    let (x, y) = (std::fs::canonicalize(a), std::fs::canonicalize(b));
    let absent =
        |r: &std::io::Result<_>| matches!(r, Err(e) if e.kind() == std::io::ErrorKind::NotFound);
    match (x, y) {
        (Ok(x), Ok(y)) if x == y => Sameness::Same,
        (Ok(_), Ok(_)) => Sameness::Different,
        (x, y) if absent(&x) || absent(&y) => Sameness::Different,
        _ => Sameness::Unknown,
    }
}

/// What the filesystem says of two paths: one file, two files, or nothing that
/// settles it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sameness {
    Same,
    Different,
    /// A path could not be inspected (not for being absent): neither answer.
    Unknown,
}

/// A planned removal that may be an old copy: where it stands, and whether it was
/// compared with every file this write placed and said different.
#[derive(Debug, Clone)]
struct Candidate {
    rel: String,
    path: PathBuf,
    differs: bool,
}

/// Owns what one write has staged and takes it away again when it is dropped
/// unless [`commit`](Self::commit) was called: the temp files, the directories
/// the write created, the entries it moved aside and, for `init`, the claim on
/// a directory. An early return cannot skip the undo, because there is no call
/// to forget (#2806: two `?` between "something is staged" and "the write is
/// whole" returned without one).
///
/// The write has two stages. Until the first file is placed everything is
/// undone. After it the placed files stay (both copies of what moved, as after
/// a crash, and the next read names the duplicate), so [`placed`](Self::placed)
/// moves the directories and asides made so far out of reach of the undo, and
/// only what is still pending is undone.
#[derive(Default)]
pub(crate) struct Staged {
    /// Temp files, from the moment they may exist.
    temps: Vec<PathBuf>,
    /// Directories this write created, outermost first.
    created: Vec<PathBuf>,
    /// `(original, aside)`: what was renamed out of the way.
    asides: Vec<(PathBuf, PathBuf)>,
    /// A directory created to claim it, removed with whatever it then holds.
    claim: Option<PathBuf>,
    /// How many of `created` and `asides` the last placed file made permanent.
    kept_created: usize,
    kept_asides: usize,
    /// Set once the write is whole or the undo ran; the drop then does nothing.
    settled: bool,
}

impl Staged {
    /// A temp file the write is about to create.
    pub(crate) fn temp(&mut self, tmp: &Path) {
        self.temps.push(tmp.to_owned());
    }

    /// `tmp` is a file this write did not create: the undo leaves it.
    fn not_ours(&mut self, tmp: &Path) {
        self.temps.retain(|t| t != tmp);
    }

    /// Directories the write is about to create, outermost first.
    pub(crate) fn created(&mut self, dirs: impl IntoIterator<Item = PathBuf>) {
        self.created.extend(dirs);
    }

    /// The directory the write is about to create to claim a place.
    pub(crate) fn claim(&mut self, dir: &Path) {
        self.claim = Some(dir.to_owned());
    }

    /// `tmp` has been renamed to its destination: it is no longer pending, and
    /// what was made before it stays.
    fn placed(&mut self, tmp: &Path) {
        // Raw is right: `tmp` is this very generated path, not a spelling of it.
        self.temps.retain(|t| t != tmp);
        self.kept_created = self.created.len();
        self.kept_asides = self.asides.len();
    }

    /// The write is whole: nothing is undone any more.
    pub(crate) fn commit(&mut self) {
        self.settled = true;
    }

    /// The pairs set aside so far, in order.
    fn asides(&self) -> &[(PathBuf, PathBuf)] {
        &self.asides
    }

    /// The pairs the last placed file made permanent: what a stop keeps.
    fn kept_asides(&self) -> &[(PathBuf, PathBuf)] {
        &self.asides[..self.kept_asides]
    }

    /// Renames `path` to an unused `.pbps-aside<n>-<digest>-<token>` sibling
    /// and records the pair.
    fn set_aside(
        &mut self,
        path: &Path,
        reserved: &mut BTreeSet<String>,
        key: PathKey,
    ) -> anyhow::Result<()> {
        let aside = crate::ids_cmd::unused_sibling(path, "aside", "", reserved, key)?;
        rename_aside(path, &aside).with_context(|| aside_context(path))?;
        self.asides.push((path.to_owned(), aside));
        Ok(())
    }

    /// Ends the write with `result`: a success commits, a failure is undone and
    /// carries what the undo could not take away, so the caller sees both.
    pub(crate) fn settle<T>(mut self, result: anyhow::Result<T>) -> anyhow::Result<T> {
        match result {
            Ok(value) => {
                self.commit();
                Ok(value)
            }
            Err(error) => Err(match self.undo() {
                Ok(()) => error,
                Err(left) => error.context(left),
            }),
        }
    }

    /// Takes away what is still pending, once.
    fn undo(&mut self) -> Result<(), String> {
        if std::mem::replace(&mut self.settled, true) {
            return Ok(());
        }
        let mut left = Vec::new();
        if let Err(e) = roll_back(
            &self.temps,
            &self.created[self.kept_created..],
            &self.asides[self.kept_asides..],
        ) {
            left.push(e);
        }
        // Last: nothing else can reach the claimed place while the rest is undone.
        if let Some(dir) = self.claim.take()
            && let Err(e) = std::fs::remove_dir_all(&dir)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            left.push(format!("could not remove `{}`: {e}", dir.display()));
        }
        if left.is_empty() {
            Ok(())
        } else {
            Err(left.join("; "))
        }
    }
}

/// A backstop for an owner that was dropped without settling (a panic): the
/// write is undone, and what could not be is said on stderr, as there is no
/// caller to hand it to.
impl Drop for Staged {
    fn drop(&mut self) {
        if let Err(left) = self.undo() {
            eprintln!("error: {left}");
        }
    }
}

/// What [`TreeWrite::apply`] had done when it stopped (#3497). Each file a write
/// places stays placed whatever fails after it, so "the write failed" does not
/// say whether anything is recorded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Written {
    /// No file was placed, and what was staged is taken away: the tree is as it was.
    Nothing,
    /// Some files are in place and the others are as they were, by path under the
    /// identity directory. `old` are the removals not carried out of the files
    /// already placed that moved. The old path of a file still pending is its only
    /// copy and is never in it.
    Partly {
        placed: Vec<String>,
        pending: Vec<String>,
        old: OldCopies,
    },
    /// Every file is in place and the failure came after: removing what moved, a
    /// leftover aside or a respelling. `old` are the removals not carried out
    /// (relative to the identity directory when inside it).
    Whole { old: OldCopies },
}

/// What a stopped write did not do about the old files of the files it moved: the
/// message states these as the write's own acts, in the past tense, and advises
/// nothing about any path (#3637). A proof made while the write runs is not a proof
/// when the message is read, so no path is claimed to stand or told to be deleted.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct OldCopies {
    unremoved: Vec<String>,
    left_alone: Vec<String>,
}

impl OldCopies {
    /// Planned removals not carried out, of old files whose content the write
    /// placed under new names (by the plan's `moved` rule, not by the disk).
    pub(crate) fn unremoved(&self) -> &[String] {
        &self.unremoved
    }

    /// Planned removals the write left alone because it could not tell the path
    /// from a file it had placed.
    pub(crate) fn left_alone(&self) -> &[String] {
        &self.left_alone
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.unremoved.is_empty() && self.left_alone.is_empty()
    }

    /// A path the filesystem says is absent is left out (an omission, not a claim).
    fn of<'a>(dir: &Path, candidates: impl Iterator<Item = &'a Candidate>) -> Self {
        let mut out = Self::default();
        for Candidate { path, differs, .. } in candidates {
            let shown = path.strip_prefix(dir).unwrap_or(path).display().to_string();
            match std::fs::symlink_metadata(path) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                _ if *differs => out.unremoved.push(shown),
                _ => out.left_alone.push(shown),
            }
        }
        out
    }

    /// An answer built by hand, for the tests of what callers say of it.
    #[cfg(test)]
    pub(crate) fn said(unremoved: Vec<String>, left_alone: Vec<String>) -> Self {
        Self {
            unremoved,
            left_alone,
        }
    }
}

/// How far a write got, kept while it runs.
#[derive(Default)]
struct Progress {
    placed: Vec<String>,
    placement_done: bool,
    /// The removals that are old copies, as `(planned path, where it stands)`; empty
    /// until the pass that establishes them has run.
    old_copies: Vec<Candidate>,
    /// The planned paths of those already removed.
    removed: Vec<String>,
}

impl Progress {
    fn written(&self, write: &TreeWrite) -> Written {
        // The old copies the write established and has not removed, where they stand.
        let old = OldCopies::of(
            &write.dir,
            self.old_copies
                .iter()
                .filter(|candidate| !self.removed.contains(&candidate.rel)),
        );
        if self.placement_done {
            return Written::Whole { old };
        }
        if self.placed.is_empty() {
            return Written::Nothing;
        }
        let pending = write
            .files
            .keys()
            .filter(|rel| !self.placed.contains(rel))
            .cloned()
            .collect();
        Written::Partly {
            placed: self.placed.clone(),
            pending,
            old,
        }
    }
}

/// The error of a write that stopped, with how far it got. It shows the cause
/// as the cause shows itself and has the cause's own chain below it, so a caller
/// that only prints the error prints what it always did.
#[derive(Debug)]
struct WriteStopped {
    cause: anyhow::Error,
    written: Written,
}

impl fmt::Display for WriteStopped {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.cause)
    }
}

impl std::error::Error for WriteStopped {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        std::error::Error::source(AsRef::<dyn std::error::Error + Send + Sync>::as_ref(
            &self.cause,
        ))
    }
}

/// An error of a write that stopped as `written`, for the tests of what callers say of it.
#[cfg(test)]
pub(crate) fn stopped(cause: anyhow::Error, written: Written) -> anyhow::Error {
    anyhow::Error::new(WriteStopped { cause, written })
}

/// How far the write that failed with `error` had got; `None` for an error that
/// did not come from [`TreeWrite::apply`], which says nothing either way.
pub(crate) fn written_of(error: &anyhow::Error) -> Option<&Written> {
    error
        .downcast_ref::<WriteStopped>()
        .map(|stopped| &stopped.written)
}

/// Renames one entry out of the way. Under test a fault can be armed
/// (`tests::fail_set_aside_number`) that fails the rename, as a permission or
/// I/O error would; no permission bit makes a same-directory rename fail.
fn rename_aside(path: &Path, aside: &Path) -> std::io::Result<()> {
    #[cfg(test)]
    if tests::set_aside_fault_now() {
        return Err(std::io::Error::other("injected: cannot rename"));
    }
    std::fs::rename(path, aside)
}

fn aside_context(path: &Path) -> String {
    format!(
        "cannot move `{}` aside to make room for the identity file that takes its place",
        path.display()
    )
}

/// Undoes a write that failed part-way: removes the temp files and the
/// directories the write created (innermost first, and only if empty), then
/// renames each aside back. A step that cannot be undone is not ignored: the
/// error says what is left where, which is what the next read's refusal names.
fn roll_back(
    temps: &[PathBuf],
    created: &[PathBuf],
    asides: &[(PathBuf, PathBuf)],
) -> Result<(), String> {
    let mut left = Vec::new();
    for tmp in temps {
        if let Err(e) = std::fs::remove_file(tmp)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            left.push(format!("could not remove `{}`: {e}", tmp.display()));
        }
    }
    for dir in created.iter().rev() {
        if let Err(e) = std::fs::remove_dir(dir)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            left.push(format!("could not remove `{}`: {e}", dir.display()));
        }
    }
    for (orig, aside) in asides.iter().rev() {
        if let Err(e) = std::fs::rename(aside, orig) {
            left.push(format!(
                "`{}` is still at `{}` ({e}); rename it back",
                orig.display(),
                aside.display()
            ));
        }
    }
    if left.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "the write could not be undone: {}",
            left.join("; ")
        ))
    }
}

/// What the tree on disk holds, by uid.
#[derive(Default)]
struct Existing {
    /// The file each table, role, type and extension owns.
    files: BTreeMap<Uid, (String, TreeFile)>,
    /// The table whose file holds each column record, live or dead.
    column_home: BTreeMap<Uid, Uid>,
    /// The table whose file holds each partition child's record.
    child_home: BTreeMap<Uid, Uid>,
    /// Each table file's column records in file order.
    order: BTreeMap<Uid, Vec<Uid>>,
}

fn index(tree: &BTreeMap<String, String>) -> anyhow::Result<Existing> {
    let mut out = Existing::default();
    for (rel, text) in tree {
        let file = ids_tree::parse(rel, text)
            .with_context(|| format!("identity file `{rel}` cannot be read"))?;
        if let Body::Table(t) = &file.body {
            out.order.insert(
                file.uid.clone(),
                t.columns.iter().map(|(u, _)| u.clone()).collect(),
            );
            for (column, _) in &t.columns {
                out.column_home.insert(column.clone(), file.uid.clone());
            }
            for (child, _) in &t.partitions {
                out.child_home.insert(child.clone(), file.uid.clone());
            }
        }
        out.files.insert(file.uid.clone(), (rel.clone(), file));
    }
    Ok(out)
}

/// The new tree for `after`, with every refusal decided and the result proved
/// to read back to `after`. Nothing is written.
///
/// `declared` is where each declaration is, taken from the same load that
/// produced `after`.
pub(crate) fn plan(
    project: &Project,
    after: &IdsFile,
    declared: &DeclaredPaths,
) -> anyhow::Result<TreeWrite> {
    // First, before the probe below, which may create a file in the directory
    // it finds.
    refuse_linked_ids_dir(&project.root, &project.ids_dir())?;
    let key = PathKey::probe(&project.ids_dir()).with_context(|| {
        format!(
            "cannot tell whether `{}` is case-sensitive",
            project.ids_dir().display()
        )
    })?;
    plan_keyed(project, after, declared, key)
}

/// [`plan`] with the path key given, so every case can run on any filesystem.
pub(crate) fn plan_keyed(
    project: &Project,
    after: &IdsFile,
    declared: &DeclaredPaths,
    key: PathKey,
) -> anyhow::Result<TreeWrite> {
    after
        .validate()
        .context("refusing to write inconsistent identities")?;
    let dirs = Dirs::of(project);
    let tree = read_ids_tree(&project.ids_dir())?;
    let existing = index(&tree)?;
    let wanted = declared_placement(&dirs, after, declared)?;
    let name_of = |uid: &Uid| -> String {
        let shown = |s: &dyn std::fmt::Display| s.to_string();
        let name = after
            .tables
            .get(uid)
            .map(|n| shown(&n.shown()))
            .or_else(|| after.roles.get(uid).map(|n| shown(&n.shown())))
            .or_else(|| after.types.get(uid).map(|n| shown(&n.shown())))
            .or_else(|| after.search.get(uid).map(|n| shown(&n.shown())))
            .or_else(|| after.extensions.get(uid).map(|n| shown(&n.shown())))
            .or_else(|| {
                after
                    .tombstones
                    .get(uid)
                    .map(|t| pbps_model::Text::new(t.was.clone()).shown().to_string())
            });
        name.unwrap_or_else(|| uid.to_string())
    };

    // Every uid that owns, or is held in, a file: live objects and dropped ones.
    let objects: BTreeSet<Uid> = after
        .tables
        .keys()
        .chain(after.roles.keys())
        .chain(after.types.keys())
        .chain(after.search.keys())
        .chain(after.extensions.keys())
        .chain(after.tombstones.keys().filter(|u| {
            matches!(
                u.kind(),
                UidKind::Table
                    | UidKind::Role
                    | UidKind::Type
                    | UidKind::Search
                    | UidKind::Extension
            )
        }))
        .cloned()
        .collect();
    // Where each object goes (design §3.4). A child lives in its parent's file
    // and has none of its own; everything else owns the file its declaration
    // mirrors, or the one it already has, and a dropped object keeps its.
    let mut children: BTreeMap<Uid, Uid> = BTreeMap::new();
    let mut want: BTreeMap<Uid, String> = BTreeMap::new();
    for uid in &objects {
        let live = !after.tombstones.contains_key(uid);
        let old = existing.files.get(uid).map(|(p, _)| p);
        if uid.kind() == UidKind::Table {
            // Step 6: a table that becomes, stops being, or changes parent as a
            // partition. A dropped child stays recorded where it was.
            // A table with no declaration of its own, live or dropped, stays
            // where the tree has it, as a primary identity keeps its file.
            let parent = if live {
                wanted.children.get(uid).or_else(|| {
                    (!wanted.paths.contains_key(uid))
                        .then(|| existing.child_home.get(uid))
                        .flatten()
                })
            } else {
                existing.child_home.get(uid)
            };
            if let Some(parent) = parent {
                children.insert(uid.clone(), parent.clone());
                continue;
            }
        }
        let path = match (live, wanted.paths.get(uid).or(old)) {
            (true, Some(path)) => path.clone(),
            (true, None) => {
                return Err(refused(format!(
                    "{} has no declaration to mirror and no file of its own",
                    name_of(uid)
                )));
            }
            // Step 4: a drop keeps the file it has. One the tree never held gets
            // the aside name: no YAML says where it goes.
            (false, _) => old.cloned().unwrap_or_else(|| aside_of(after, uid, 0)),
        };
        want.insert(uid.clone(), path);
    }
    // Step 5: the final destinations, checked once. Two objects may not share a
    // file (one portable key, unless `PathKey::apart` keeps them apart) and no
    // destination may be a directory above another (a
    // file cannot also be a directory). A dropped object in the way goes to its
    // aside name (`<name>.<uid>.json`) and the check runs again on the result,
    // since the aside is itself a destination that can collide; a name that does
    // is replaced by the next free one. Two live objects in conflict are two
    // declarations whose files cannot both exist, which the loader refuses.
    let dead = |u: &Uid| after.tombstones.contains_key(u);
    let mut spare: BTreeMap<Uid, usize> = BTreeMap::new();
    while let Some((first, second, same)) = first_conflict(&want, key) {
        let victim = if dead(&first) {
            first.clone()
        } else if dead(&second) {
            second.clone()
        } else if same && key.of(&want[&first]) != key.of(&want[&second]) {
            // Joined by normalisation, perhaps with case. Quoted with `Debug`,
            // which writes a combining mark as `\u{..}`: the two print alike
            // otherwise.
            return Err(refused(format!(
                "{} and {} are declared at `{:?}` and `{:?}`, which differ in Unicode \
                 normalisation; a file system that normalises names keeps one file \
                 (ids.normalization-collision), so rename one of the two YAML files",
                name_of(&first),
                name_of(&second),
                format!("{}/{}", dirs.ids, want[&first]),
                format!("{}/{}", dirs.ids, want[&second])
            )));
        } else if same {
            return Err(refused(format!(
                "{} and {} are both declared at `{}` and `{}`, which are one file here",
                name_of(&first),
                name_of(&second),
                shown(&dirs, &want[&first]),
                shown(&dirs, &want[&second])
            )));
        } else {
            return Err(refused(format!(
                "{} is declared at `{}` and {} below it at `{}`; a file cannot also be a \
                 directory, so rename one of the two YAML files",
                name_of(&first),
                shown(&dirs, &want[&first]),
                name_of(&second),
                shown(&dirs, &want[&second])
            )));
        };
        // The aside name; if the victim is already there and still collides,
        // the next one (`<name>.<uid>.1.json`, ...): a dropped object's aside is
        // nobody's choice, and the reader takes a file by its content.
        let mut n = spare.get(&victim).copied().unwrap_or(0);
        let mut path = aside_of(after, &victim, n);
        while path == want[&victim] {
            n += 1;
            path = aside_of(after, &victim, n);
        }
        spare.insert(victim.clone(), n);
        want.insert(victim, path);
    }
    // The spellings a declaration asks for. A file nobody declares (a dropped
    // object's, a live one's with no declaration) keeps the spelling it has.
    let asked: Vec<String> = want
        .iter()
        .filter(|(uid, path)| !dead(uid) && wanted.paths.get(*uid) == Some(*path))
        .map(|(_, path)| path.clone())
        .collect();
    let mut placement = Placement {
        paths: want,
        children,
        ..Placement::default()
    };
    // A column tombstone belongs to the file that held its record, even when
    // the table has been renamed since. A partition child has no file, so the
    // tombstones of its columns (dropped before it was attached) are kept in
    // its parent's: a tombstone names its column in full and needs no table
    // file of its own to say what it retired.
    let table_named: BTreeMap<String, &Uid> = after
        .tables
        .iter()
        .map(|(u, n)| (n.raw().to_string(), u))
        .chain(
            after
                .tombstones
                .iter()
                .filter(|(u, _)| u.kind() == UidKind::Table)
                .map(|(u, t)| (t.was.clone(), u)),
        )
        .collect();
    for (uid, tomb) in &after.tombstones {
        if uid.kind() != UidKind::Column {
            continue;
        }
        let home = existing.column_home.get(uid).or_else(|| {
            let column: pbps_model::ColumnRef = tomb.was.parse().ok()?;
            table_named.get(&column.table.raw().to_string()).copied()
        });
        if let Some(home) = home {
            let owner = placement.children.get(home).unwrap_or(home);
            placement.owners.insert(uid.clone(), owner.clone());
        }
    }
    // The record order: what is on disk, with a new column after its YAML
    // predecessor and a tombstone where it was.
    let mut retired = retired_by_file(after, &existing);
    for (uid, (_, file)) in &existing.files {
        if matches!(file.body, Body::Table(_)) {
            let columns = declared_columns(after, &wanted, &existing, uid);
            // `existing.files` is keyed by uid, so each file asks once: take its set.
            let retired = retired.remove(uid).unwrap_or_default();
            let on_disk = existing.order.get(uid).cloned().unwrap_or_default();
            placement.order.insert(
                uid.clone(),
                ids_tree::next_order(&on_disk, &columns, &retired),
            );
        }
    }
    for (uid, columns) in &wanted.order {
        placement
            .order
            .entry(uid.clone())
            .or_insert_with(|| columns.clone());
    }

    let new = ids_tree::split(after, &placement).map_err(|e| {
        // Name what the user can see: a bare uid says nothing about which
        // declaration cannot be recorded.
        if let ids_tree::TreeError::NoPath { uid } = &e {
            refused(format!(
                "{} ({uid}) has no identity file to be recorded in",
                name_of(uid)
            ))
        } else {
            anyhow::Error::new(e).context("cannot place the identities in files")
        }
    })?;
    // Which file is which is the filesystem's to say: a path the disk has
    // under another spelling of the same name is that file. It is not written
    // again beside itself and not removed as an old copy; what is left to do
    // for it is its spelling.
    let on_disk: BTreeMap<String, &String> =
        tree.iter().map(|(rel, text)| (key.of(rel), text)).collect();
    let kept: BTreeSet<String> = new.keys().map(|rel| key.of(rel)).collect();
    let removals: Vec<String> = tree
        .keys()
        .filter(|rel| !kept.contains(&key.of(rel)))
        .cloned()
        .collect();
    let names = disk_names(&tree, key);
    let respell = respellings(&names, &asked, key);
    // A file is written under the spelling the disk has for it, and for the
    // directories it is in. Where names fold that is where the write lands
    // anyway; said here, the plan is the same write on every filesystem, and
    // the spelling is left to the one step that changes it.
    let files: BTreeMap<String, String> = new
        .into_iter()
        .filter(|(rel, text)| on_disk.get(&key.of(rel)) != Some(&text))
        .map(|(rel, text)| (as_on_disk(&rel, &names, key), text))
        .collect();
    // The proof: what is on disk after the write reads back to what was asked
    // for. A tree that does not is never written. A spelling changes no file,
    // so the proof does not depend on it.
    let mut merged: BTreeMap<String, (String, String)> = tree
        .iter()
        .map(|(rel, text)| (key.of(rel), (rel.clone(), text.clone())))
        .collect();
    for (rel, text) in &files {
        merged.insert(key.of(rel), (rel.clone(), text.clone()));
    }
    for rel in &removals {
        merged.remove(&key.of(rel));
    }
    let merged: BTreeMap<String, String> = merged.into_values().collect();
    let back = ids_tree::assemble(&merged).context("the new tree does not read back")?;
    if &back != after {
        bail!("the new tree reads back to a different mapping; nothing was written");
    }
    // The old path of a file that moved, with the path the same object is now
    // placed at: the pairing is known here, where `want` and `existing` are.
    // An old file can hold several identities (a partitioned table's file holds its
    // children's), so the pairing is by uid: where each identity of a placed file
    // now lives, never by the text.
    // A write that removes nothing leaves no old file to pair: an addition or a
    // first adoption writes the whole schema, and reads none of it again here.
    let moved = if removals.is_empty() {
        BTreeMap::new()
    } else {
        moved_files(&removals, &files, &existing)?
    };
    Ok(TreeWrite {
        dir: project.ids_dir(),
        files,
        removals,
        respell,
        moved,
        key,
    })
}

/// The old path of each file that moved, with every path under `files` that now
/// holds one of its identities (`TreeWrite::moved`). An old file can hold several
/// identities (a partitioned table's file holds its children's), so the pairing is
/// by uid: where each identity of a placed file now lives, never by the text.
fn moved_files(
    removals: &[String],
    files: &BTreeMap<String, String>,
    existing: &Existing,
) -> anyhow::Result<BTreeMap<String, BTreeSet<String>>> {
    let removed: BTreeSet<&String> = removals.iter().collect();
    let mut home: BTreeMap<Uid, &String> = BTreeMap::new();
    for (rel, text) in files {
        let file = ids_tree::parse(rel, text).context("the new tree does not read back")?;
        for uid in held_uids(&file) {
            home.insert(uid, rel);
        }
    }
    Ok(existing
        .files
        .iter()
        .filter_map(|(uid, (old, file))| {
            // One rule for every direction (a move, a detach, an attach): an old file
            // is paired when its own identity is in a file this write writes, and with
            // every written file that holds one of its identities. Where the identity
            // went is read from the files written, never from the placement, so a
            // standalone table that becomes a partition child (its identity now in its
            // parent's file) is paired like the rest.
            home.get(uid)?;
            if !removed.contains(old) {
                return None;
            }
            let needed = held_uids(file)
                .into_iter()
                .filter_map(|held| home.get(&held).map(|rel| (*rel).clone()))
                .collect();
            Some((old.clone(), needed))
        })
        .collect())
}

/// Every identity a file holds: its object's, its columns', its partition
/// children's and the ones its moves, conversions and rebuilds record. The table's
/// sections are taken apart by name, with no rest pattern: a section added later
/// does not compile here until it is said whether it holds identities, since one
/// left out would let its file be named for deletion while it is the only copy.
fn held_uids(file: &TreeFile) -> Vec<Uid> {
    let mut held = vec![file.uid.clone()];
    if let Body::Table(TableBody {
        // The name, and the retirements keyed by a constraint's name: no uid.
        table: _,
        exclusions: _,
        columns,
        partitions,
        moves,
        conversions,
        rebuilds,
        partition_exclusions,
    }) = &file.body
    {
        held.extend(columns.iter().map(|(u, _)| u.clone()));
        held.extend(partitions.iter().map(|(u, _)| u.clone()));
        held.extend(moves.iter().map(|(u, _)| u.clone()));
        held.extend(conversions.iter().map(|(u, _)| u.clone()));
        held.extend(rebuilds.iter().map(|(u, _)| u.clone()));
        held.extend(partition_exclusions.iter().map(|(u, _)| u.clone()));
    }
    held
}

/// The entries the disk spells otherwise than a declaration asks, where the
/// filesystem takes both spellings for one name: by the path wanted, parents
/// before what they hold.
///
/// Where case is significant a path is its own key, so this is empty. Two
/// declarations can spell one directory two ways (`Sales/a.yml` beside
/// `sales/b.yml`, loaded from a filesystem that tells them apart); the spelling
/// on disk stays when either asks for it, so the answer cannot change from one
/// plan to the next.
fn respellings(names: &BTreeMap<String, String>, asked: &[String], key: PathKey) -> Vec<String> {
    let mut spelled: BTreeMap<String, Vec<&str>> = BTreeMap::new();
    for step in asked.iter().flat_map(|rel| steps(rel)) {
        spelled.entry(key.of(step)).or_default().push(step);
    }
    spelled
        .into_iter()
        .filter_map(|(folded, asked)| {
            let have = names.get(&folded)?;
            // The smallest, not the first: which declaration comes first is
            // no reason to prefer its spelling.
            let pick = asked.iter().min()?;
            (!asked.iter().any(|path| last_name(path) == have)).then(|| (*pick).to_owned())
        })
        .collect()
}

/// A path and every directory above it, outermost first.
fn steps(rel: &str) -> impl Iterator<Item = &str> {
    rel.match_indices('/')
        .map(|(at, _)| &rel[..at])
        .chain([rel])
}

fn last_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// What the disk calls every entry of the tree, file or directory, by the key
/// of its path.
fn disk_names(tree: &BTreeMap<String, String>, key: PathKey) -> BTreeMap<String, String> {
    let mut names = BTreeMap::new();
    for step in tree.keys().flat_map(|rel| steps(rel)) {
        names
            .entry(key.of(step))
            .or_insert_with(|| last_name(step).to_owned());
    }
    names
}

/// `rel` as the disk spells it, as far down as the disk has it.
fn as_on_disk(rel: &str, names: &BTreeMap<String, String>, key: PathKey) -> String {
    steps(rel)
        .map(|step| {
            names
                .get(&key.of(step))
                .map_or(last_name(step), String::as_str)
        })
        .collect::<Vec<_>>()
        .join("/")
}

/// The file a dropped object gets when no declaration names its place.
fn aside_of(after: &IdsFile, uid: &Uid, n: usize) -> String {
    let was = after
        .tombstones
        .get(uid)
        .map_or_else(|| uid.to_string(), |t| t.was.clone());
    let name = crate::ids_cmd::aside(&was, uid);
    match n {
        0 => name,
        // `<name>.<uid>.json` -> `<name>.<uid>.<n>.json`
        _ => format!("{}.{n}.json", name.trim_end_matches(".json")),
    }
}

/// The first two destinations that cannot both exist: the same file, or one a
/// directory above the other. `true` when they are the same file. Grouped by the
/// portable key, the validator's classes (`ids_check`), so the planner refuses
/// what `validate` reports, except a case-only pair where case is significant
/// ([`PathKey::apart`]).
fn first_conflict(want: &BTreeMap<Uid, String>, key: PathKey) -> Option<(Uid, Uid, bool)> {
    use pbps_model::ids_check::portable_key;
    let mut by_key: BTreeMap<String, Vec<(&Uid, &str)>> = BTreeMap::new();
    for (uid, path) in want {
        let group = by_key.entry(portable_key(path)).or_default();
        if let Some((other, _)) = group.iter().find(|(_, p)| !key.apart(p, path)) {
            return Some(((*other).clone(), uid.clone(), true));
        }
        group.push((uid, path.as_str()));
    }
    for (uid, path) in want {
        // Every directory above this destination, outermost first, cut from
        // the raw path: normalising changes byte offsets.
        for (at, _) in path.match_indices('/') {
            let dir = &path[..at];
            let mut files = by_key.get(&portable_key(dir)).into_iter().flatten();
            if let Some((above, _)) = files.find(|(_, p)| !key.apart(p, dir)) {
                return Some(((*above).clone(), uid.clone(), false));
            }
        }
    }
    None
}

/// Whether the tree on disk is not what `after` and the declarations in
/// `loaded` say it should be: a file to write, move or remove (design §3.5).
/// This is `plan --check`'s "stale", and it also sees a declaration that moved
/// or bytes that are not canonical when the mapping itself is unchanged.
///
/// The write it would take is returned, for what `--check` can say about it.
pub(crate) fn stale(
    project: &Project,
    after: &IdsFile,
    loaded: &pbps_load::Loaded,
) -> anyhow::Result<Option<TreeWrite>> {
    let paths = loaded.declared_paths(&project.schema_dir())?;
    let write = plan(project, after, &paths)?;
    Ok((!write.is_empty()).then_some(write))
}

/// The tombstones whose column record sits in each table file, grouped in one
/// pass over the tombstones. A filter per file would visit every tombstone once
/// per file, which grows with files times tombstones (#3557). A tombstone with
/// no record on disk is in no group, as it was in no file's filter.
fn retired_by_file<'a>(
    after: &IdsFile,
    existing: &'a Existing,
) -> BTreeMap<&'a Uid, BTreeSet<Uid>> {
    let mut out: BTreeMap<&Uid, BTreeSet<Uid>> = BTreeMap::new();
    for uid in after.tombstones.keys() {
        #[cfg(test)]
        TOMBSTONE_VISITS.with(|n| n.set(n.get() + 1));
        if let Some(file) = existing.column_home.get(uid) {
            out.entry(file).or_default().insert(uid.clone());
        }
    }
    out
}

// How many tombstones `retired_by_file` has visited on this thread, for the
// test that holds the visits to one per tombstone.
#[cfg(test)]
thread_local! {
    static TOMBSTONE_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The live columns of the table that owns `file`, in YAML order when its
/// declaration says, else in the order the file already has.
fn declared_columns(
    after: &IdsFile,
    wanted: &Placement,
    existing: &Existing,
    table: &Uid,
) -> Vec<Uid> {
    if let Some(order) = wanted.order.get(table) {
        return order.clone();
    }
    let Some(name) = after.tables.get(table) else {
        return Vec::new();
    };
    existing
        .order
        .get(table)
        .into_iter()
        .flatten()
        .filter(|u| after.columns.get(*u).is_some_and(|c| &c.table == name))
        .cloned()
        .collect()
}

/// The validator's findings for the tree on disk against the declarations in
/// `loaded`, as `validate` reports them.
///
/// Two codes are left to their own commands: a declaration with no identity
/// file yet is what `pbps plan` mints (and `plan --check` reports as stale), and
/// bytes that are merely not canonical are `pbps ids fmt --check`'s.
pub(crate) fn validator_findings(
    project: &Project,
    loaded: &pbps_load::Loaded,
) -> Vec<crate::output::Finding> {
    use pbps_model::ids_check::{self, Code, Input};
    let dirs = Dirs::of(project);
    let Ok(tree) = read_ids_tree(&project.ids_dir()) else {
        return Vec::new();
    };
    let Ok(paths) = loaded.declared_paths(&project.schema_dir()) else {
        return Vec::new();
    };
    let declared = crate::ids_cmd::declarations(&dirs, loaded, &paths);
    ids_check::check(&Input {
        layout: dirs.layout(),
        declared: &declared,
        ids: &tree,
    })
    .into_iter()
    .filter(|f| !matches!(f.code, Code::YamlWithoutIds | Code::NotCanonical))
    .map(|f| {
        crate::output::Finding::error(f.code.as_str(), f.message)
            .at(project.root().join(&f.path), None)
            .remedy(f.remedy)
    })
    .collect()
}

/// Plans and applies in one step, for the commands that already hold the
/// declarations on disk.
pub(crate) fn write(project: &Project, after: &IdsFile) -> anyhow::Result<()> {
    after
        .validate()
        .context("refusing to write inconsistent identities")?;
    let (_, paths) = crate::ids_cmd::load(project)?;
    plan(project, after, &paths)?.apply()
}

/// Writes `ids` as a tree for a test, each object at `<uid>.json` and with no
/// regard for any declaration: a unit test's fixture, not what `plan` writes.
#[cfg(test)]
pub(crate) fn write_ids_tree(project: &Project, ids: &IdsFile) {
    let mut placement = Placement::default();
    let uids = ids
        .tables
        .keys()
        .chain(ids.roles.keys())
        .chain(ids.types.keys())
        .chain(ids.search.keys())
        .chain(ids.extensions.keys())
        .chain(ids.tombstones.keys().filter(|u| {
            matches!(
                u.kind(),
                UidKind::Table
                    | UidKind::Role
                    | UidKind::Type
                    | UidKind::Search
                    | UidKind::Extension
            )
        }));
    for uid in uids {
        placement.paths.insert(uid.clone(), format!("{uid}.json"));
    }
    for (rel, text) in ids_tree::split(ids, &placement).unwrap() {
        crate::ids_cmd::write_atomic(&project.ids_dir().join(rel), &text).unwrap();
    }
}

#[cfg(test)]
pub(crate) mod tests;
