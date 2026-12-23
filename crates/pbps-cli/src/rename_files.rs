//! Carrying a rename into the declaration files (DEC-3325.1 to DEC-3325.5).
//!
//! The user renamed a declaration's own key and told pbps with `rename`,
//! `rename-table` or `rename-role`. The other places that used the old name are
//! rewritten here, before the identity files record the rename.
//!
//! Nothing is written until the whole answer is known: the caller resolves
//! identity on what [`plan_rewrite`] returns, plans the identity write from the
//! project that returns, and only then calls [`apply_rewrite`]; the identity
//! files are written after it.
//!
//! Only the safety of the write can refuse it: a file that is not canonical, or
//! one that would not read back. What the walk leaves as written is listed, and
//! whether the result is valid is `validate`'s to say (DEC-3325.4).

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use anyhow::Context as _;
use pbps_config::Project;
use pbps_load::LoadedFile;
use pbps_model::diagnostic::Declaration;
use pbps_model::name_slots::{self, Dangling, Holder};
use pbps_model::object_ref::{ObjectDeps, ObjectRef, Registry, Root};
use pbps_model::{ColumnRef, IdsFile, Intent, ModuleId, Schema, Table, TableName};

use crate::{FmtInput, Found, output, rename_state, report};

/// More files than this and the remedy is plain `pbps fmt`: a command nobody
/// reads is not a command anybody checks before running.
const FMT_NAMES_AT_MOST: usize = 20;

/// Whether any of these intents renames a kind of name declarations refer to.
///
/// A type or a text search object is renamed without carrying: its references
/// are not walked yet.
pub(crate) fn carries(intents: &[Intent]) -> bool {
    intents.iter().any(|intent| Renamed::of(intent).is_some())
}

/// What a rename will write, decided and checked, not yet written.
///
/// Every way out of the command ends in one of two calls on it: [`apply_rewrite`]
/// where identity resolved, or [`Rewrite::show_refused`] where something else
/// refused first. So what the rewrite would have refused is never learned of a
/// run later, and nothing is written in either case until identity is settled.
pub(crate) struct Rewrite {
    files: Vec<Carried>,
    /// Every declaration the decision was made from, as read, in [`Carried::index`]
    /// order; all are rechecked before the first write (DEC-3325.3).
    inputs: Vec<(PathBuf, String)>,
    /// Why nothing may be written, if anything says so.
    refused: Vec<output::Finding>,
    /// The refusal is of the rename itself, decided before any file was changed in
    /// memory (`rename_state`): identity is not asked, and nothing is read further.
    stopped: bool,
    /// The declarations are not what the question was asked from: the answer is for
    /// other bytes, and nothing was decided.
    stale: bool,
    report: Report,
}

/// One declaration file to replace.
struct Carried {
    /// Its place among the files read, in the order they were read.
    index: usize,
    path: PathBuf,
    text: String,
    /// What `text` reads back as; the project the rename leaves is made of it. It
    /// equals the walked file as edges, but only it holds the spellings `text`
    /// has, which the cross-file check reads.
    read: LoadedFile,
}

impl Rewrite {
    /// Prints what the rewrite refuses, beside another refusal that came first
    /// (an identity blocker, an identity tree it cannot plan). Nothing is written
    /// whichever refuses, so the user learns of every step to take, `pbps fmt`
    /// among them, in one run.
    pub(crate) fn show_refused(&self) {
        eprint!("{}", output::human(&self.refused));
    }

    /// Whether the rename was refused for what it is, so that the identity
    /// resolver's wording of the same state would only repeat it worse.
    pub(crate) fn is_stopped(&self) -> bool {
        self.stopped
    }

    /// Whether the declarations changed since they were read to ask the question.
    pub(crate) fn is_stale(&self) -> bool {
        self.stale
    }

    /// Nothing decided and nothing to write: a refusal made before any file was
    /// changed in memory, or an answer to a question about other files.
    fn halted(refused: Vec<output::Finding>, stale: bool) -> Self {
        Self {
            files: Vec::new(),
            inputs: Vec::new(),
            refused,
            stopped: true,
            stale,
            report: Report {
                changes: Vec::new(),
                left: Vec::new(),
                old_names: BTreeSet::new(),
                written: Vec::new(),
            },
        }
    }

    /// Whether anything forbids the write: what [`apply_rewrite`] would refuse.
    pub(crate) fn is_refused(&self) -> bool {
        !self.refused.is_empty()
    }
}

/// What the user is told once the rename is recorded.
pub(crate) struct Report {
    /// One line per rename, then one per file it changed.
    changes: Vec<String>,
    /// What is left for the user to edit by hand.
    left: Vec<output::Finding>,
    /// The old names, for the sentence about SQL text.
    old_names: BTreeSet<String>,
    /// The declarations written, set by [`apply_rewrite`]: what the user is told
    /// of when the identity files cannot be written after them.
    written: Vec<PathBuf>,
}

impl Report {
    /// What the walk left for the user to edit, for a caller that cannot print it.
    pub(crate) fn into_left(self) -> Vec<output::Finding> {
        self.left
    }

    pub(crate) fn print_changes(&self) {
        for line in &self.changes {
            println!("{line}");
        }
    }

    /// What the walk left, then what `validate` refuses in the project as it
    /// now stands, then the SQL text nobody looked at.
    ///
    /// Asked after the write, of the same function `validate` runs, so the two
    /// cannot disagree. The rename is recorded whatever it says: this is the
    /// list of what to finish, not a refusal (DEC-3325.4).
    pub(crate) fn print_remainder(&self, project: &Project) -> anyhow::Result<()> {
        eprint!("{}", output::human(&self.left));
        let dialect = crate::dialect(project)?;
        let (findings, _) = crate::validate_findings(project, dialect.as_ref(), None);
        let errors: Vec<output::Finding> = findings
            .into_iter()
            .filter(|finding| finding.severity == output::Severity::Error)
            .collect();
        if !errors.is_empty() {
            eprintln!("`validate` still reports:");
            eprint!("{}", output::human(&errors));
        }
        if !self.old_names.is_empty() {
            let names: Vec<String> = self.old_names.iter().map(|n| format!("`{n}`")).collect();
            println!(
                "pbps does not rewrite SQL text. Look for {} in views, checks, defaults, \
                 filters and routine bodies.",
                names.join(", ")
            );
        }
        Ok(())
    }
}

/// Reads every declaration once, carries the renames into the ones that still
/// use an old name, and loads the project as those files would then say it.
///
/// `asked_from` is the text of every declaration the question was asked from, where an
/// answer is what is carried: the files are read here, and if their bytes are not those,
/// the answer is for other bytes and nothing is decided (the rewrite is stale). Bytes,
/// not meaning: the meaning of a project ignores what still decides it, a column's place
/// in its table and every comment.
pub(crate) fn plan_rewrite(
    project: &Project,
    ids: &IdsFile,
    intents: &[Intent],
    asked_from: Option<&[(PathBuf, String)]>,
) -> anyhow::Result<(pbps_load::Loaded, Rewrite)> {
    let dialect = crate::dialect(project)?;
    let dialect = dialect.as_ref();
    let dir = crate::declarations_dir(project).map_err(crate::load_failed)?;
    let paths = pbps_load::schema_files(&dir)
        .with_context(|| format!("cannot list `{}`", dir.display()))?;
    let staged = crate::stage_fmt_inputs(&paths).map_err(crate::load_failed)?;
    // From the files as parsed, not read and parsed again.
    let mut before = crate::load_parsed(
        project,
        dialect,
        staged
            .iter()
            .map(|input| (input.path.as_path(), &input.loaded)),
    )?;

    if asked_from.is_some_and(|asked| {
        asked.len() != staged.len()
            || asked
                .iter()
                .zip(&staged)
                .any(|((path, text), input)| *path != input.path || *text != input.original)
    }) {
        return Ok((before, Rewrite::halted(Vec::new(), true)));
    }
    // What each rename is, from the files already read. A refusal writes nothing.
    let renamed: Vec<Option<Renamed>> = intents.iter().map(Renamed::of).collect();
    let decided = rename_state::decide_all(&staged, ids, &renamed, &before.intents, |path| {
        shown_in(project, path)
    });
    if !decided.refused.is_empty() {
        return Ok((before, Rewrite::halted(decided.refused, false)));
    }
    let mut walked: Vec<LoadedFile> = staged.iter().map(|input| input.loaded.clone()).collect();
    // A rename the command makes: the declaration's own key changes first, in the
    // files and in the declared schema the walk asks, and the walk and the writer
    // then see what they see when the user edited the key (DEC-3325.6).
    rename_state::apply(&decided.changes, &mut walked, &mut before.schema);
    let mut rule = Dangling::new(&before.schema, intents);
    let trigger_text = dialect.trigger_table_is_in_text();
    let (moved, holders) = walk(&mut walked, !trigger_text, &mut rule);
    let mut left = remainder(&staged, &holders, &moved, trigger_text, &rule);
    let mut refused = Vec::new();
    // Each file the walk changed, by its place among the files: nothing that
    // asks about one file searches the rest.
    let changed: BTreeMap<usize, LoadedFile> = walked
        .into_iter()
        .enumerate()
        .filter(|(index, walked)| *walked != staged[*index].loaded)
        .collect();

    let mut files = Vec::new();
    let mut uncanonical = Vec::new();
    // Nothing to render with is built when the walk changed no file.
    if !changed.is_empty() {
        // `fmt`'s own view of the names, before and after: a file is canonical, and
        // is rewritten, exactly as `pbps fmt` would judge it.
        let names_before = crate::fmt_names(
            Schema::default(),
            staged.iter().map(|i| Cow::Borrowed(&i.loaded)),
        );
        let names_after = crate::fmt_names(
            Schema::default(),
            staged
                .iter()
                .enumerate()
                .map(|(index, input)| Cow::Borrowed(changed.get(&index).unwrap_or(&input.loaded))),
        );
        let registry_before = Registry::new(&names_before);
        let registry_after = Registry::new(&names_after);

        for (index, walked) in &changed {
            let input = &staged[*index];
            // A rewrite renders the whole file, so a comment or a layout `fmt`
            // would change must be the user's to give up, by running `fmt`.
            let as_written =
                crate::canonical_file(&input.loaded, ids, &names_before, &registry_before).0;
            if as_written != input.original {
                uncanonical.push(input.path.clone());
                continue;
            }
            let rendered = crate::canonical_file(walked, ids, &names_after, &registry_after).0;
            // Read back before writing: the file must say what was meant, whatever
            // the renderer or a name's spelling does.
            match pbps_load::load_file_str(&input.path, &rendered) {
                Ok(read) if read == *walked => files.push(Carried {
                    index: *index,
                    path: input.path.clone(),
                    text: rendered,
                    read,
                }),
                Ok(_) => refused.push(unreadable_result(
                    &input.path,
                    "it would read back as something else",
                )),
                Err(errors) => refused.extend(
                    errors
                        .iter()
                        .map(|error| unreadable_result(&input.path, &error.to_string())),
                ),
            }
        }
    }
    if !uncanonical.is_empty() {
        refused.push(not_canonical(project, &uncanonical));
    }

    // What each old name rewrote, by file, grouped once for every rename.
    let mut places: BTreeMap<&Root, BTreeMap<usize, BTreeSet<&str>>> = BTreeMap::new();
    for (holder, old, slot) in &rule.rewritten {
        if let Some(index) = holders.get(holder) {
            places
                .entry(old)
                .or_default()
                .entry(*index)
                .or_default()
                .insert(slot);
        }
    }
    // A contract spells the table as it was, whatever the batch calls it now.
    let table_renames: BTreeMap<TableName, TableName> = intents
        .iter()
        .filter_map(|intent| {
            let Intent::RenameTable { from, to } = intent else {
                return None;
            };
            Some((from.clone(), to.clone()))
        })
        .collect();
    let mut changes = Vec::new();
    let mut old_names = BTreeSet::new();
    for (at, (intent, renamed)) in intents.iter().zip(renamed).enumerate() {
        let Some(renamed) = renamed else {
            continue;
        };
        // Only a name the user changed first was already in its file.
        let declared_in = before
            .sources
            .get(&renamed.declaration)
            .filter(|_| decided.forms[at] != rename_state::Form::Command)
            .map(|path| format!(" (already in {})", shown_in(project, path)))
            .unwrap_or_default();
        changes.push(format!("{} -> {}{declared_in}", renamed.old, renamed.new));
        for (index, slots) in places.get(&renamed.root).into_iter().flatten() {
            let slots: Vec<&str> = slots.iter().copied().collect();
            changes.push(format!(
                "  {}: {}",
                shown_in(project, &staged[*index].path),
                slots.join(", ")
            ));
        }
        if let Intent::RenameTable { from, to } = intent
            && let Some(path) = before
                .sources
                .get(&Declaration::Table(from.clone()))
                .or_else(|| before.sources.get(&Declaration::Table(to.clone())))
            && let Some(note) = file_name_note(path, from, to)
        {
            changes.push(note);
        }
        left.extend(contracts(
            project,
            &before.schema.tables,
            &table_renames,
            &renamed,
        ));
        old_names.insert(renamed.leaf);
    }

    // The project those files would then say: the rewritten ones as they read back.
    // Not built while a refusal is pending: it would mix files rewritten with
    // files that are not, and its load error would hide the refusal the user can act on.
    let after = if files.is_empty() || !refused.is_empty() {
        before
    } else {
        let read: BTreeMap<usize, &LoadedFile> =
            files.iter().map(|file| (file.index, &file.read)).collect();
        crate::load_parsed(
            project,
            dialect,
            staged.iter().enumerate().map(|(index, input)| {
                let loaded = read.get(&index).copied().unwrap_or(&input.loaded);
                (input.path.as_path(), loaded)
            }),
        )?
    };

    // Asked once, of the project the bytes about to be written read back as, and of no
    // other schema: the keys changed and the references the walk carried are both in it
    // (a carried reference can itself make a collision), and what is asked is what
    // `validate` will say of the result. A name `validate` refuses there (a table on a
    // name a view, index, sequence or constraint holds, a name the batch's own derived
    // names meet, two renames that meet each other) refuses the rename whole with
    // `validate`'s own sentences. Nothing is compared with the project before: one that
    // already holds such a collision is one no plan can be made of, so the lead sentence
    // is true whichever the case. Not asked while another refusal is pending, whose
    // files were not read back.
    if refused.is_empty() {
        // In the order found, each sentence once: membership by a set, so that a schema with
        // many collisions is not compared sentence by sentence against all before it.
        let mut seen = std::collections::BTreeSet::new();
        let mut said: Vec<String> = Vec::new();
        for problem in pbps_dialect::name_collisions(&after.schema, dialect, &Default::default()) {
            if seen.insert(problem.clone()) {
                said.push(problem);
            }
        }
        if !said.is_empty() {
            let message = format!(
                "With this rename the declarations hold a name `validate` refuses:\n  {}",
                said.join("\n  ")
            );
            let refused = vec![output::Finding::error("rename.new-exists", message)];
            return Ok((after, Rewrite::halted(refused, false)));
        }
    }

    Ok((
        after,
        Rewrite {
            files,
            // Moved, not copied: the texts `staged` already owns.
            inputs: staged.into_iter().map(|i| (i.path, i.original)).collect(),
            refused,
            stopped: false,
            stale: false,
            report: Report {
                changes,
                left,
                old_names,
                written: Vec::new(),
            },
        },
    ))
}

/// Writes the declarations in place, the way `fmt` does, and no identity file:
/// those are written after, so a run that stops part-way is finished by the same
/// command (DEC-3325.3).
pub(crate) fn apply_rewrite(rewrite: Rewrite) -> anyhow::Result<Report> {
    if !rewrite.refused.is_empty() {
        rewrite.show_refused();
        return Err(Found::new("nothing was written").into());
    }
    let mut written = Vec::new();
    match replace(&rewrite.files, &rewrite.inputs, &mut written) {
        Ok(()) => Ok(Report {
            written,
            ..rewrite.report
        }),
        Err((path, error)) => {
            let before = if written.is_empty() {
                "no declaration was written".to_owned()
            } else {
                let list: Vec<String> = written.iter().map(|p| shown(p)).collect();
                format!("already written: {}", list.join(", "))
            };
            eprint!(
                "{}",
                output::human(&[output::Finding::error(
                    "rename.write-failed",
                    format!(
                        "{error:#}; {before}; the rename is not recorded, so run the same \
                         command again"
                    ),
                )
                .at(path, None)])
            );
            anyhow::bail!("a declaration could not be written")
        }
    }
}

/// Records the identity an answer that carries nothing resolved, if the declarations
/// are still the bytes the question was asked from: they are read once more for that, on
/// the interactive path only (the cost the carry's own second read already has).
/// `false` means they changed, and nothing was recorded.
pub(crate) fn record_uncarried(
    project: &Project,
    ids: &IdsFile,
    asked_from: &[(PathBuf, String)],
    resolved: &IdsFile,
    quiet: bool,
) -> anyhow::Result<bool> {
    let now = output::or_unanswerable_beside(
        "plan",
        quiet,
        "rename.unstageable",
        crate::declaration_texts(project).map_err(crate::load_failed),
        Vec::new(),
    )?;
    if now != asked_from || identities_moved(project, ids, quiet)? {
        return Ok(false);
    }
    output::or_unanswerable(
        "plan",
        quiet,
        "identity.unwritable",
        crate::write_ids(project, resolved),
    )?;
    Ok(true)
}

/// Whether the recorded identities are no longer the ones the question was asked
/// from. An answer is resolved against that reading and written over the files, so a
/// decision another run recorded meanwhile (a drop of the very column) would be
/// overwritten by it; like changed declarations, it makes the answer stale.
fn identities_moved(project: &Project, asked: &IdsFile, quiet: bool) -> anyhow::Result<bool> {
    let now = output::or_unanswerable_beside(
        "plan",
        quiet,
        "rename.unstageable",
        crate::read_ids(project),
        Vec::new(),
    )?;
    Ok(now != *asked)
}

/// What came of carrying the renames a person answered at the prompt.
pub(crate) enum Carry {
    /// No answer renames a column, table or role: only the identity is recorded.
    Nothing,
    /// A declaration forbids the carry; what it says was printed, and nothing was
    /// written or recorded.
    Refused,
    /// The declarations and the identity files are written, in that order.
    Recorded(Report),
    /// The declarations are not what the question was asked from: the answer was
    /// given about other bytes, so nothing was written or recorded, and the plan
    /// asks again from the files as they are.
    Stale,
}

/// Carries what the prompt's answers rename, and records them.
///
/// The order is the command's: everything that can refuse does so first (a file
/// that is not canonical, a result that does not read back, an identity tree that
/// cannot be planned), so a refusal leaves the declarations and the identity files
/// as they were; then the declarations, then the identity files, so that a run
/// that stops between them is finished by asking again (DEC-3325.3). Recording
/// first, as the prompt did, left the plan to fail on the names it had not carried.
///
/// The answer is valid for the bytes that produced the question, `asked_from`: the
/// files are read once more to carry it, and if they differ nothing is decided.
pub(crate) fn carry_answers(
    project: &Project,
    ids: &IdsFile,
    asked_from: &[(PathBuf, String)],
    answered: &[Intent],
    resolved: &IdsFile,
    quiet: bool,
) -> anyhow::Result<Carry> {
    if !carries(answered) {
        return Ok(Carry::Nothing);
    }
    // Nothing is written yet, so under `--format json` a failure staging the answer (the
    // rename makes a short reference ambiguous, a file changed under the read) is the
    // plan's structured failure, not prose beside an empty stdout.
    let (after, rewrite) = output::or_unanswerable_beside(
        "plan",
        quiet,
        "rename.unstageable",
        plan_rewrite(project, ids, answered, Some(asked_from)),
        Vec::new(),
    )?;
    if rewrite.is_stale() || identities_moved(project, ids, quiet)? {
        return Ok(Carry::Stale);
    }
    if rewrite.is_refused() {
        rewrite.show_refused();
        // Beside the blockers of a JSON report, where the human reads it on stderr.
        if quiet {
            output::carry(rewrite.refused.clone());
        }
        return Ok(Carry::Refused);
    }
    // Nothing is written yet, so a tree that cannot be planned (two declarations that
    // map to one identity path) is a refusal like the others, and the prompt falls
    // through to the commands; a failure after the first write stays an error.
    let planned = after
        .declared_paths(&project.schema_dir())
        .map_err(anyhow::Error::from)
        .and_then(|paths| crate::ids_store::plan(project, resolved, &paths));
    let tree = match planned {
        Ok(tree) => tree,
        Err(error) => {
            let finding = output::Finding::error("rename.identity-tree", format!("{error:#}"));
            eprint!("{}", output::human(std::slice::from_ref(&finding)));
            if quiet {
                output::carry(vec![finding]);
            }
            return Ok(Carry::Refused);
        }
    };
    let report = apply_rewrite(rewrite)?;
    output::or_unanswerable("plan", quiet, "identity.unwritable", tree.apply())
        .map_err(|error| identity_failed(Some(&report), error, answered))?;
    Ok(Carry::Recorded(report))
}

/// What the identity files' failing to be written means after the declarations
/// were. How far the write got is a fact of the error (`ids_store::written_of`),
/// not a guess: a file the write placed stays placed (#3497).
///
/// - Nothing placed: the rename is carried in the declarations and not recorded, and
///   the same command finishes it, as it does when a declaration cannot be written
///   (DEC-3325.3). With no declaration written there is nothing to add, and the
///   error is the bare one it has always been.
/// - Some placed: the batch is partly recorded, and the same batch is refused for the
///   renames that are (DEC-3325.3), so the command is repeated with only the others.
/// - All placed: the failure came after, every rename is recorded, and what is left
///   to do is what the error names, and the removals it did not carry out are stated
///   as facts of the write, with no advice about a path (DEC-3637.1).
pub(crate) fn identity_failed(
    report: Option<&Report>,
    error: anyhow::Error,
    intents: &[Intent],
) -> anyhow::Error {
    let declared: Vec<PathBuf> = report
        .map(|report| report.written.clone())
        .unwrap_or_default();
    // The words come from the intents the command records, here and nowhere else:
    // a caller hands over what it recorded and cannot choose the word (#3637).
    let Some(said) = identity_failure(&declared, &error, Records::of(intents)) else {
        return error;
    };
    eprint!(
        "{}",
        output::human(&[output::Finding::error("rename.identity-write-failed", said)])
    );
    anyhow::anyhow!("the identity files could not be written")
}

/// What a command's identity write records, for the words of its failure: the
/// command that only renames says "rename", as it always did; any other intent
/// (a drop, a requirement) or a mix says "decision", which is true of all of them
/// (#3637).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Records {
    Renames,
    Decisions,
}

impl Records {
    /// `Renames` only where every intent is a rename the walk carries.
    fn of(intents: &[Intent]) -> Self {
        if !intents.is_empty() && intents.iter().all(|i| Renamed::of(i).is_some()) {
            Self::Renames
        } else {
            Self::Decisions
        }
    }

    fn noun(self) -> &'static str {
        match self {
            Self::Renames => "rename",
            Self::Decisions => "decision",
        }
    }
}

/// The sentence for a failed identity write after `declared` were written, or
/// `None` where the bare error says all there is.
fn identity_failure(
    declared: &[PathBuf],
    error: &anyhow::Error,
    records: Records,
) -> Option<String> {
    use crate::ids_store::{OldCopies, Written};
    let noun = records.noun();
    let list = |names: &[String]| {
        names
            .iter()
            .map(|name| output::shown_path(name, cfg!(windows)))
            .collect::<Vec<_>>()
            .join(", ")
    };
    // What the write did not do about the old files of the files it moved, as its
    // own acts in the past tense. No advice about a path, no claim that one stands,
    // no promise of what another command says of one: the write's proof of a path
    // is of the past by the time this is read (DEC-3637.1).
    let old_copies = |old: &OldCopies| {
        let mut said = String::new();
        if !old.unremoved().is_empty() {
            said.push_str(&format!(
                "; the write did not remove these old files, whose content it had written \
                 under new names: {}",
                list(old.unremoved())
            ));
        }
        if !old.left_alone().is_empty() {
            said.push_str(&format!(
                "; it left {} alone, since it could not tell it from a file it had placed",
                list(old.left_alone())
            ));
        }
        if !old.is_empty() {
            said.push_str(
                "; a tree that holds one identity in two files is refused when it is read",
            );
        }
        said
    };
    let mut said = format!("{error:#}");
    if !declared.is_empty() {
        let files: Vec<String> = declared.iter().map(|p| shown(p)).collect();
        said.push_str(&format!("; already written: {}", files.join(", ")));
    }
    match crate::ids_store::written_of(error) {
        Some(Written::Nothing) if !declared.is_empty() => {
            said.push_str(&format!(
                "; the {noun} is not recorded, so run the same command again"
            ));
        }
        Some(Written::Nothing) => return None,
        Some(Written::Partly {
            placed,
            pending,
            old,
        }) => {
            said.push_str(&format!(
                "; identity files written: {}; not written: {}; the {noun}s in the written \
                 files are recorded",
                list(placed),
                list(pending)
            ));
            said.push_str(&old_copies(old));
            if old.is_empty() {
                said.push_str(&format!(
                    ", so run the command again with only the {noun}s not yet recorded"
                ));
            } else {
                said.push_str(&format!(
                    "; once the tree reads, run the command again with only the {noun}s not yet \
                     recorded"
                ));
            }
        }
        Some(Written::Whole { old }) => {
            said.push_str(&format!(
                "; every identity file is written, so the {noun} is recorded and there is \
                 nothing to run again"
            ));
            said.push_str(&old_copies(old));
        }
        // An error that did not come from the identity writer says nothing about
        // how far it got, and neither does this.
        None if !declared.is_empty() => {}
        None => return None,
    }
    Some(said)
}

fn replace(
    files: &[Carried],
    inputs: &[(PathBuf, String)],
    written: &mut Vec<PathBuf>,
) -> Result<(), (PathBuf, anyhow::Error)> {
    // Once, before the first write, over every declaration the decision was made
    // from: what changed meanwhile is refused, nothing written. It narrows the
    // window and cannot close it (DEC-3325.3).
    for (path, original) in inputs {
        crate::still_holds(path, original).map_err(|e| (path.clone(), e))?;
    }
    for file in files {
        let original = &inputs[file.index].1;
        if let Err(error) = crate::write_declaration(&file.path, &file.text) {
            // A file that could not be opened is as it was. Only one that holds
            // something else may be cut short: its original is written back once.
            let put = if crate::still_holds(&file.path, original).is_ok() {
                "the file is as it was"
            } else if crate::write_declaration(&file.path, original).is_ok() {
                "its original was put back"
            } else {
                "its original could not be put back, so restore it from git"
            };
            return Err((file.path.clone(), anyhow::anyhow!("{error:#}; {put}")));
        }
        written.push(file.path.clone());
    }
    Ok(())
}

/// The tables, roles and modules one file declares, and its `depends_on:` list.
/// None of the other kinds names a table, a column or a role outside SQL text.
fn depends_on(loaded: &mut LoadedFile) -> Option<&mut ObjectDeps> {
    match loaded {
        LoadedFile::Table(t) => Some(&mut t.depends_on.deps),
        LoadedFile::Module(m) => Some(&mut m.depends_on.deps),
        LoadedFile::Role(r) => Some(&mut r.depends_on.deps),
        LoadedFile::Type(t) => Some(&mut t.depends_on.deps),
        LoadedFile::Extension(_)
        | LoadedFile::Dependency(_)
        | LoadedFile::Search(_)
        | LoadedFile::Sequence(_) => None,
    }
}

/// Walks every file's names in one call, so that two triggers in two files that
/// would meet are seen. The walk gets the files' own objects, not the loaded
/// project's: loading adds grants no file wrote. Gives the modules that moved,
/// and the file each [`Holder`] is in (a list's position counts the files that
/// have one, in order, as the walk is given them).
fn walk(
    files: &mut [LoadedFile],
    triggers: bool,
    rule: &mut Dangling<'_>,
) -> (BTreeMap<ModuleId, ModuleId>, BTreeMap<Holder, usize>) {
    let mut schema = Schema::default();
    let mut holders = BTreeMap::new();
    for (index, loaded) in files.iter().enumerate() {
        match loaded {
            LoadedFile::Table(t) => {
                schema.tables.insert(t.name.clone(), t.table.clone());
                holders.insert(Holder::Table(t.name.clone()), index);
                for (child, table) in &t.partitions {
                    schema.tables.insert(child.clone(), table.clone());
                    holders.insert(Holder::Table(child.clone()), index);
                }
            }
            LoadedFile::Role(r) => {
                schema.roles.insert(r.name.clone(), r.role.clone());
                holders.insert(Holder::Role(r.name.clone()), index);
            }
            LoadedFile::Module(m) => {
                schema.modules.insert(m.id.clone(), m.module.clone());
                holders.insert(Holder::Module(m.id.clone()), index);
            }
            LoadedFile::Type(_)
            | LoadedFile::Extension(_)
            | LoadedFile::Dependency(_)
            | LoadedFile::Search(_)
            | LoadedFile::Sequence(_) => {}
        }
    }
    let (at, mut lists): (Vec<usize>, Vec<&mut ObjectDeps>) = files
        .iter_mut()
        .enumerate()
        .filter_map(|(index, loaded)| Some((index, depends_on(loaded)?)))
        .unzip();
    holders.extend(
        at.into_iter()
            .enumerate()
            .map(|(list, index)| (Holder::Dependencies(list), index)),
    );
    let moved = name_slots::project_slots(&mut schema, &mut lists, triggers, rule);
    for list in lists {
        // The loader's order, so the read-back compares like with like.
        list.0.sort();
    }
    for loaded in files {
        match loaded {
            LoadedFile::Table(t) => {
                if let Some(table) = schema.tables.remove(&t.name) {
                    t.table = table;
                }
                for (child, table) in &mut t.partitions {
                    if let Some(walked) = schema.tables.remove(child) {
                        *table = walked;
                    }
                }
            }
            LoadedFile::Role(r) => {
                if let Some(role) = schema.roles.remove(&r.name) {
                    r.role = role;
                }
            }
            LoadedFile::Module(m) => {
                if let Some(new) = moved.get(&m.id) {
                    m.id = new.clone();
                }
            }
            LoadedFile::Type(_)
            | LoadedFile::Extension(_)
            | LoadedFile::Dependency(_)
            | LoadedFile::Search(_)
            | LoadedFile::Sequence(_) => {}
        }
    }
    (moved, holders)
}

/// Everything the walk left as written, file by file: a name the declarations
/// have again, an entry that would have met another, a trigger whose text names
/// its table, and the `depends_on:` lists that name a trigger left behind.
fn remainder(
    staged: &[FmtInput],
    holders: &BTreeMap<Holder, usize>,
    moved: &BTreeMap<ModuleId, ModuleId>,
    trigger_text: bool,
    rule: &Dangling<'_>,
) -> Vec<output::Finding> {
    // A place is told once for each file, however many objects there hold it.
    let in_files = |places: &BTreeSet<name_slots::Place>| -> BTreeSet<(usize, Root, String)> {
        places
            .iter()
            .filter_map(|(holder, old, slot)| {
                Some((*holders.get(holder)?, old.clone(), slot.clone()))
            })
            .collect()
    };
    let mut left = Vec::new();
    let line = |path: &PathBuf, code, name: String, slot: &str, why: &str| {
        let what = format!("`{name}` in `{slot}` is left as written: {why}");
        output::Finding::warning(code, what).at(path, None)
    };
    let again = "the declarations have it again";
    for (places, code, why) in [
        (&rule.kept, "rename.name-kept", again),
        (
            &rule.clashed,
            "rename.entry-left",
            "another entry there has, or would get, the same name",
        ),
    ] {
        for (index, old, slot) in in_files(places) {
            left.push(line(
                &staged[index].path,
                code,
                shown_root(&old),
                &slot,
                why,
            ));
        }
    }
    // A trigger still on a table that moved is the user's to change, and so is
    // whatever names it in a `depends_on:`: those lines read correctly until
    // then, so nothing else would mention them.
    let mut behind: BTreeMap<&ModuleId, String> = BTreeMap::new();
    for input in staged {
        let LoadedFile::Module(m) = &input.loaded else {
            continue;
        };
        let ModuleId::Trigger { on, name } = &m.id else {
            continue;
        };
        let moved_to = rule.moved_trigger_table(on);
        // Or its old table name is declared again, and it may mean that one.
        let stays = moved_to.is_some() || rule.trigger_table_held_again(on);
        if moved.contains_key(&m.id) || !stays {
            continue;
        }
        let name = pbps_model::escape::Escaped(name);
        behind.insert(&m.id, format!("{}.{name}", on.shown()));
        // Where the walk was asked about the trigger, it listed what it left.
        if trigger_text {
            left.push(match moved_to {
                Some(new) => output::Finding::warning(
                    "rename.trigger-table",
                    format!(
                        "trigger `{name}` is on `{}`, now `{}`; its definition names the table \
                         too, so change `on:` and the `ON` clause together",
                        on.shown(),
                        new.shown()
                    ),
                )
                .at(&input.path, None),
                None => line(
                    &input.path,
                    "rename.name-kept",
                    on.shown().to_string(),
                    "on",
                    again,
                ),
            });
        }
    }
    if behind.is_empty() {
        return left;
    }
    for input in staged {
        // Only what the file spells: its targets and its owner keys. The owner of
        // a list-form `depends_on:` is the declaration itself, which the file
        // writes nowhere, so a line that told the user to change it would point
        // at nothing.
        let named: BTreeSet<&str> = (input.loaded.depends_on().spelled)
            .iter()
            .filter_map(|text| text.parse::<ObjectRef>().ok())
            .filter_map(|reference| match &reference.root {
                Root::Module(id) => behind.get(id).map(String::as_str),
                Root::Table(_) | Root::Column(_) | Root::Role(_) | Root::Type(_) => None,
            })
            .collect();
        for trigger in named {
            left.push(
                output::Finding::warning(
                    "rename.trigger-reference",
                    format!(
                        "`depends_on` names trigger `{trigger}`, which is left as written; change \
                         this line when you change the trigger"
                    ),
                )
                .at(&input.path, None),
            );
        }
    }
    left
}

/// One rename of a column, table or role: the one description of its kind, for the
/// report and for deciding what the rename is (`rename_state`).
pub(crate) struct Renamed {
    /// The kind of name, as the contract lines say it.
    pub(crate) kind: &'static str,
    pub(crate) old: String,
    pub(crate) new: String,
    /// The old name alone, as SQL text would most likely spell it.
    pub(crate) leaf: String,
    /// The table a column is in, as the user spells it.
    pub(crate) scope: Option<String>,
    /// The change of the declaration's own key this rename is.
    pub(crate) change: rename_state::Change,
    root: Root,
    declaration: Declaration,
}

impl Renamed {
    pub(crate) fn of(intent: &Intent) -> Option<Self> {
        match intent {
            Intent::RenameColumn { table, from, to } => Some(Self {
                kind: "column",
                old: format!("{}.{}", table.shown(), from.shown()),
                new: to.shown().to_string(),
                leaf: from.shown().to_string(),
                scope: Some(table.shown().to_string()),
                change: rename_state::Change::Column {
                    table: table.clone(),
                    from: from.clone(),
                    to: to.clone(),
                },
                root: Root::Column(ColumnRef::new(table.clone(), from)),
                declaration: Declaration::Table(table.clone()),
            }),
            Intent::RenameTable { from, to } => Some(Self {
                kind: "table",
                old: from.shown().to_string(),
                new: to.shown().to_string(),
                leaf: pbps_model::escape::Escaped(&from.name).to_string(),
                scope: None,
                change: rename_state::Change::Table {
                    from: from.clone(),
                    to: to.clone(),
                },
                root: Root::Table(from.clone()),
                declaration: Declaration::Table(to.clone()),
            }),
            Intent::RenameRole { from, to } => Some(Self {
                kind: "role",
                old: from.shown().to_string(),
                new: to.shown().to_string(),
                leaf: from.shown().to_string(),
                scope: None,
                change: rename_state::Change::Role {
                    from: from.clone(),
                    to: to.clone(),
                },
                root: Root::Role(from.clone()),
                declaration: Declaration::Role(to.clone()),
            }),
            Intent::RenameType { .. }
            | Intent::RenameSearch { .. }
            | Intent::DropType { .. }
            | Intent::DropTable { .. }
            | Intent::DropColumn { .. }
            | Intent::DropRole { .. }
            | Intent::DropExtension { .. }
            | Intent::DropSearch { .. }
            | Intent::DropExclusion { .. }
            | Intent::MoveRows { .. } => None,
        }
    }
}

/// `pbps.yml` names tables and columns too. It is the project's policy, not a
/// declaration, so it is only listed.
fn contracts(
    project: &Project,
    tables: &BTreeMap<TableName, Table>,
    table_renames: &BTreeMap<TableName, TableName>,
    renamed: &Renamed,
) -> Vec<output::Finding> {
    // A partition's columns are its root's: an entry may spell either.
    let root = |table: &TableName| {
        pbps_model::partitions::ancestor_chain(table, tables)
            .and_then(|chain| chain.last().map(|(root, _)| (*root).clone()))
            .unwrap_or_else(|| table.clone())
    };
    let names_old = |text: &str| match &renamed.root {
        Root::Table(from) => {
            text.parse::<TableName>().is_ok_and(|t| t == *from)
                || text.parse::<ColumnRef>().is_ok_and(|c| c.table == *from)
        }
        // The renamed column's table is the one the declarations have now, and an
        // entry still spells the one the same batch renamed away from: it is an
        // entry of the column as much as of the table, and each rename says so.
        Root::Column(column) => text.parse::<ColumnRef>().is_ok_and(|c| {
            let table = table_renames.get(&c.table).unwrap_or(&c.table);
            c.name == column.name && root(table) == root(&column.table)
        }),
        Root::Role(from) => text.strip_prefix("role ") == Some(from.raw()),
        // `Renamed::of` makes no other kind.
        Root::Type(_) | Root::Module(_) => false,
    };
    // Each line names the entry as it is written in `pbps.yml`, which is what the
    // user can find and edit: not the declaration's name, which a partition's
    // column spelled by its root, or a column whose table the same batch renames,
    // would not match. One line per matching entry, so every place is listed; two
    // entries of a list with the same text are one place.
    let named = |at: String, entries: Vec<&str>| {
        let mut seen = BTreeSet::new();
        entries
            .into_iter()
            .filter(|entry| names_old(entry) && seen.insert(*entry))
            .map(|entry| (at.clone(), pbps_model::escape::Escaped(entry).to_string()))
            .collect::<Vec<_>>()
    };
    let mut at: Vec<(String, String)> = Vec::new();
    if let Root::Role(role) = &renamed.root
        && project.config.trusted_roles.contains(role)
    {
        at.push(("trusted_roles".to_owned(), role.shown().to_string()));
    }
    for (name, consumer) in &project.config.consumers {
        for (key, entries) in [("uses", &consumer.uses), ("writes", &consumer.writes)] {
            at.extend(named(
                format!("consumers.{}.{key}", pbps_model::escape::Escaped(name)),
                entries.iter().map(String::as_str).collect(),
            ));
        }
    }
    if let Some(policies) = &project.config.policies {
        for suppression in &policies.suppress {
            at.extend(named(
                format!(
                    "policies.suppress `{}`",
                    pbps_model::escape::Escaped(&suppression.rule)
                ),
                suppression.on.as_deref().into_iter().collect(),
            ));
        }
    }
    at.into_iter()
        .map(|(at, names)| {
            output::Finding::warning(
                "rename.contract",
                // Which rename it is about: a batch can rename a table and its column,
                // and an entry of both is one line for each, told apart by this.
                format!(
                    "`{at}` still names `{names}` ({} `{}` is now `{}`); edit it by hand",
                    renamed.kind, renamed.old, renamed.new
                ),
            )
            .at(project.root().join("pbps.yml"), None)
        })
        .collect()
}

/// The YAML file keeps its name: file names mean nothing to the loader, and the
/// identity file follows the YAML file's name, not the table's (SPEC 5.1). A file
/// named for the old table is told once, so the user can move it when they like and
/// run `plan`, which moves the identity file after it.
///
/// Named for it means the file's stem *is* the old name: the whole `schema.table`
/// always, its table part only when that is what changed. A name that merely holds
/// the table's, a `t` in `parent.yml`, says nothing about the table.
fn file_name_note(path: &Path, from: &TableName, to: &TableName) -> Option<String> {
    let (stem, file) = (
        path.file_stem()?.to_string_lossy(),
        path.file_name()?.to_string_lossy(),
    );
    let says_old =
        stem == from.shown().to_string() || (from.name != to.name && stem == from.name.as_str());
    says_old.then(|| {
        format!(
            "the file is still `{}`; rename it if you like, then run `pbps plan`",
            pbps_model::escape::Escaped(&file)
        )
    })
}

fn unreadable_result(path: &Path, why: &str) -> output::Finding {
    output::Finding::error(
        "rename.unreadable-result",
        format!(
            "the renamed names cannot be written here: {}; edit the file by hand",
            pbps_model::escape::Escaped(why)
        ),
    )
    .at(path, None)
}

fn not_canonical(project: &Project, files: &[PathBuf]) -> output::Finding {
    let list: Vec<String> = files
        .iter()
        .map(|path| format!("`{}`", shown_in(project, path)))
        .collect();
    output::Finding::error(
        "rename.not-canonical",
        format!(
            "this rename has to change {}, not in canonical form; run the command below, \
             then this one again",
            list.join(", ")
        ),
    )
    .remedy(fmt_line(project, files))
}

/// The `pbps fmt` command that makes these files canonical, and never a wider
/// one than the user can see (DEC-3342.1).
fn fmt_line(project: &Project, files: &[PathBuf]) -> String {
    let argument = |path: &Path, name: &str| {
        path.to_str()
            .and_then(report::shell_arg)
            .unwrap_or_else(|| report::placeholder(name))
    };
    let cwd = std::env::current_dir().ok();
    let mut line = String::from("pbps");
    // Needed exactly where the command run from here would not find this
    // project by itself.
    let found_from_here = cwd
        .as_deref()
        .and_then(|cwd| Project::discover(cwd).ok())
        .and_then(|found| std::fs::canonicalize(found.root()).ok())
        .zip(std::fs::canonicalize(project.root()).ok())
        .is_some_and(|(found, this)| found == this);
    if !found_from_here {
        line.push_str(" --project ");
        line.push_str(&argument(project.root(), "project"));
    }
    line.push_str(" fmt");
    if files.len() <= FMT_NAMES_AT_MOST {
        for path in files {
            let relative = cwd
                .as_deref()
                .and_then(|cwd| path.strip_prefix(cwd).ok())
                .unwrap_or(path);
            line.push(' ');
            line.push_str(&argument(relative, "file"));
        }
    }
    line
}

pub(crate) fn shown(path: &Path) -> String {
    output::shown_path(&path.display().to_string(), cfg!(windows))
}

/// A project file as the report names it: from the project's root.
fn shown_in(project: &Project, path: &Path) -> String {
    shown(path.strip_prefix(project.root()).unwrap_or(path))
}

fn shown_root(root: &Root) -> String {
    match root {
        Root::Table(table) => table.shown().to_string(),
        Root::Column(column) => column.name.shown().to_string(),
        Root::Role(role) => role.shown().to_string(),
        // The walk records only the three kinds it renames.
        Root::Type(_) | Root::Module(_) => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A directory holding each of `names` as it was read, and the rewrite that
    /// replaces each with `<name> rewritten`.
    fn rewrite(tag: &str, names: &[&str]) -> (PathBuf, Rewrite) {
        let dir =
            std::env::temp_dir().join(format!("pbps-rename-files-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let inputs: Vec<(PathBuf, String)> = names
            .iter()
            .map(|name| {
                let path = dir.join(name);
                std::fs::write(&path, format!("{name} as read")).unwrap();
                (path, format!("{name} as read"))
            })
            .collect();
        let files = inputs
            .iter()
            .enumerate()
            .map(|(index, (path, _))| Carried {
                index,
                path: path.clone(),
                text: format!("{} rewritten", names[index]),
                read: pbps_load::load_file_str(path, "role: reader\n").unwrap(),
            })
            .collect();
        let report = Report {
            changes: Vec::new(),
            left: Vec::new(),
            old_names: BTreeSet::new(),
            written: Vec::new(),
        };
        let refused = Vec::new();
        (
            dir.clone(),
            Rewrite {
                files,
                inputs,
                refused,
                stopped: false,
                stale: false,
                report,
            },
        )
    }

    fn read(dir: &Path, name: &str) -> String {
        std::fs::read_to_string(dir.join(name)).unwrap()
    }

    fn entries(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn a_file_edited_after_it_was_read_is_not_replaced() {
        let (dir, rewrite) = rewrite("edited", &["a.yml", "b.yml"]);
        std::fs::write(dir.join("b.yml"), "b edited by hand").unwrap();
        assert!(apply_rewrite(rewrite).is_err());
        // Nothing was written, not even the file that had not changed.
        assert_eq!(read(&dir, "a.yml"), "a.yml as read");
        assert_eq!(read(&dir, "b.yml"), "b edited by hand");
        assert_eq!(entries(&dir), ["a.yml", "b.yml"]);
    }

    /// The decision was made from every declaration read, not only those that are
    /// rewritten: `b.yml` holds the user's `table:` edit and needs no rewrite.
    #[test]
    fn a_declaration_that_is_read_and_not_rewritten_is_rechecked_too() {
        let (dir, mut rewrite) = rewrite("input", &["a.yml", "b.yml"]);
        rewrite.files.truncate(1);
        std::fs::write(dir.join("b.yml"), "b edited back").unwrap();
        assert!(apply_rewrite(rewrite).is_err());
        assert_eq!(read(&dir, "a.yml"), "a.yml as read");
        assert_eq!(read(&dir, "b.yml"), "b edited back");
    }

    #[test]
    fn a_file_that_still_holds_what_was_read_is_replaced_and_leaves_no_temp() {
        let (dir, rewrite) = rewrite("unchanged", &["a.yml", "b.yml"]);
        // Saved again with the same bytes: nothing was lost.
        std::fs::write(dir.join("b.yml"), "b.yml as read").unwrap();
        apply_rewrite(rewrite).unwrap();
        assert_eq!(read(&dir, "a.yml"), "a.yml rewritten");
        assert_eq!(read(&dir, "b.yml"), "b.yml rewritten");
        assert_eq!(entries(&dir), ["a.yml", "b.yml"]);
    }

    /// What stays true of a file written in place, and would not of a new one
    /// beside it: its inode (so owner, group, ACLs), its hard links and a link.
    #[cfg(unix)]
    #[test]
    fn a_file_keeps_its_inode_its_hard_links_and_a_link_to_it() {
        use std::os::unix::fs::MetadataExt as _;
        let (dir, mut rewrite) = rewrite("inode", &["a.yml", "b.yml"]);
        let inode = std::fs::metadata(dir.join("a.yml")).unwrap().ino();
        std::fs::hard_link(dir.join("a.yml"), dir.join("hard.yml")).unwrap();
        let link = dir.join("link.yml");
        std::os::unix::fs::symlink(dir.join("b.yml"), &link).unwrap();
        rewrite.files[1].path = link.clone();
        apply_rewrite(rewrite).unwrap();
        assert_eq!(std::fs::metadata(dir.join("a.yml")).unwrap().ino(), inode);
        assert_eq!(read(&dir, "hard.yml"), "a.yml rewritten");
        assert!(std::fs::symlink_metadata(&link).unwrap().is_symlink());
        assert_eq!(read(&dir, "b.yml"), "b.yml rewritten");
        assert_eq!(entries(&dir), ["a.yml", "b.yml", "hard.yml", "link.yml"]);
    }

    /// The commonest failure is a file that cannot be opened. Nothing of it was
    /// written, so it is said to be as it was, not to need `git`. The two arms
    /// for a file cut short (put back, could not be) need a write that fails
    /// midway, which no test makes without a hook larger than the fix.
    #[cfg(unix)]
    #[test]
    fn a_read_only_file_is_reported_as_unchanged_and_not_as_needing_git() {
        use std::os::unix::fs::PermissionsExt as _;
        let (dir, rewrite) = rewrite("failed", &["a.yml", "b.yml"]);
        let shut = dir.join("b.yml");
        std::fs::set_permissions(&shut, std::fs::Permissions::from_mode(0o444)).unwrap();
        if std::fs::OpenOptions::new().write(true).open(&shut).is_ok() {
            return; // root: no file is closed to it
        }
        let mut written = Vec::new();
        let (path, error) = replace(&rewrite.files, &rewrite.inputs, &mut written).unwrap_err();
        assert_eq!(path, shut);
        assert_eq!(written, [dir.join("a.yml")]);
        let error = format!("{error:#}");
        assert!(error.contains("the file is as it was"), "{error}");
        assert!(!error.contains("git"), "{error}");
        // Negative: a plain name is printed as it is.
        assert!(error.contains("b.yml") && !error.contains('\\'), "{error}");
        assert_eq!(read(&dir, "a.yml"), "a.yml rewritten");
        assert_eq!(read(&dir, "b.yml"), "b.yml as read");
    }

    /// The write error is printed as it is, so a file name with a line break
    /// must not start a line of its own in it.
    #[cfg(unix)]
    #[test]
    fn a_file_name_with_a_line_break_is_escaped_in_the_write_error() {
        use std::os::unix::fs::PermissionsExt as _;
        let (dir, rewrite) = rewrite("newline", &["a.yml", "b\nc.yml"]);
        let shut = dir.join("b\nc.yml");
        std::fs::set_permissions(&shut, std::fs::Permissions::from_mode(0o444)).unwrap();
        if std::fs::OpenOptions::new().write(true).open(&shut).is_ok() {
            return; // root: no file is closed to it
        }
        let (_, error) = replace(&rewrite.files, &rewrite.inputs, &mut Vec::new()).unwrap_err();
        let error = format!("{error:#}");
        assert!(error.contains(r"b\nc.yml"), "{error}");
        assert!(!error.contains('\n'), "{error}");
    }

    /// A SQLite project with one table whose column is recorded, as a user has it
    /// after the first `plan`.
    fn recorded(tag: &str) -> Project {
        let dir = std::env::temp_dir().join(format!("pbps-carry-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("schema")).unwrap();
        std::fs::write(dir.join("pbps.yml"), "dialect: sqlite\n").unwrap();
        std::fs::write(
            dir.join("schema/parent.yml"),
            "table: main.parent\ncolumns:\n  id: {type: integer, nullable: false}\n  \
             code: {type: text}\nprimary_key: [id]\nunique:\n  uq: [code]\n",
        )
        .unwrap();
        let project = Project::load(&dir.join("pbps.yml")).unwrap();
        crate::cmd_fmt(&project, &[], false, crate::OutputFormat::Human).unwrap();
        let (loaded, ids) = state(&project);
        let ctx = crate::context(project.root()).unwrap();
        let first = pbps_diff::resolve_with_annotations(
            &loaded.schema,
            &ids,
            &loaded.intents,
            loaded.intents.len(),
            &ctx,
        )
        .unwrap();
        crate::write_ids(&project, &first.ids).unwrap();
        project
    }

    fn state(project: &Project) -> (pbps_load::Loaded, IdsFile) {
        let dialect = crate::dialect(project).unwrap();
        let loaded = crate::load(project, dialect.as_ref()).unwrap();
        (loaded, crate::read_ids(project).unwrap())
    }

    /// What the prompt gives back for the key being edited, and what resolving
    /// identity with those answers records.
    fn answered(
        project: &Project,
        typed: &str,
    ) -> (crate::DeclarationTexts, IdsFile, Vec<Intent>, IdsFile) {
        let (loaded, ids) = state(project);
        let asked = crate::declaration_texts(project).unwrap();
        let ctx = crate::context(project.root()).unwrap();
        let count = loaded.intents.len();
        let blockers =
            pbps_diff::resolve_with_annotations(&loaded.schema, &ids, &loaded.intents, count, &ctx)
                .unwrap_err();
        let answers = crate::prompt::ask_from(&blockers, typed.as_bytes()).unwrap();
        let mut intents = loaded.intents.clone();
        intents.extend(answers.iter().cloned());
        let resolved =
            pbps_diff::resolve_with_annotations(&loaded.schema, &ids, &intents, count, &ctx)
                .unwrap();
        (asked, ids, answers, resolved.ids)
    }

    fn tree(project: &Project) -> Vec<(PathBuf, Vec<u8>)> {
        let mut out = Vec::new();
        let mut stack = vec![project.root().to_path_buf()];
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    stack.push(path);
                } else {
                    out.push((path.clone(), std::fs::read(path).unwrap()));
                }
            }
        }
        out.sort();
        out
    }

    #[test]
    fn an_answered_rename_carries_the_names() {
        let project = recorded("carries");
        let file = project.schema_dir().join("parent.yml");
        let text = std::fs::read_to_string(&file).unwrap();
        std::fs::write(&file, text.replace("  code:", "  note:")).unwrap();
        let (asked, ids, answers, resolved) = answered(&project, "1\n");
        let Carry::Recorded(report) =
            carry_answers(&project, &ids, &asked, &answers, &resolved, true).unwrap()
        else {
            panic!("the answer renames a column");
        };
        let carried = std::fs::read_to_string(&file).unwrap();
        // The unique key followed the answer; and the identity files hold the rename.
        assert!(carried.contains("uq: [note]"), "{carried}");
        assert!(!carried.contains("code"), "{carried}");
        assert!(
            report
                .changes
                .iter()
                .any(|line| line.contains("main.parent.code -> note"))
        );
        assert_eq!(crate::read_ids(&project).unwrap(), resolved);
        // Negative: nothing else of the project was touched.
        let (loaded, _) = state(&project);
        assert!(
            loaded
                .schema
                .tables
                .values()
                .all(|t| t.columns.contains_key("note"))
        );
    }

    #[test]
    fn a_non_canonical_file_records_nothing() {
        let project = recorded("uncanonical");
        let file = project.schema_dir().join("parent.yml");
        let text = std::fs::read_to_string(&file).unwrap();
        std::fs::write(
            &file,
            format!("# kept by hand\n{}", text.replace("  code:", "  note:")),
        )
        .unwrap();
        let (asked, ids, answers, resolved) = answered(&project, "1\n");
        let before = tree(&project);
        let carry = carry_answers(&project, &ids, &asked, &answers, &resolved, true).unwrap();
        assert!(matches!(carry, Carry::Refused));
        // Neither the declaration nor the identity files changed by a byte.
        assert_eq!(tree(&project), before);
        assert_eq!(crate::read_ids(&project).unwrap(), ids);
    }

    #[test]
    fn an_answered_drop_changes_no_declaration() {
        let project = recorded("drop");
        let file = project.schema_dir().join("parent.yml");
        let text = std::fs::read_to_string(&file).unwrap();
        std::fs::write(&file, text.replace("  code:", "  note:")).unwrap();
        let (asked, ids, answers, resolved) = answered(&project, "2\nno longer needed\n");
        let before = tree(&project);
        let carry = carry_answers(&project, &ids, &asked, &answers, &resolved, true).unwrap();
        assert!(matches!(carry, Carry::Nothing));
        assert_eq!(tree(&project), before);
    }

    /// The prompt's answer to a column under a table whose declaration says
    /// `renamed_from:` finds the column where it is recorded, under the old table.
    #[test]
    fn an_answered_column_under_a_pending_table_rename_carries_its_names() {
        let project = recorded("pending-table");
        let file = project.schema_dir().join("parent.yml");
        let text = std::fs::read_to_string(&file).unwrap();
        std::fs::write(
            &file,
            text.replace(
                "table: main.parent",
                "table: main.master\nrenamed_from: main.parent",
            )
            .replace("  code:", "  note:"),
        )
        .unwrap();
        let (asked, ids, answers, resolved) = answered(&project, "1\n");
        let Carry::Recorded(_) =
            carry_answers(&project, &ids, &asked, &answers, &resolved, true).unwrap()
        else {
            panic!("the answer renames a column of a table that is itself being renamed");
        };
        let carried = std::fs::read_to_string(&file).unwrap();
        assert!(carried.contains("uq: [note]"), "{carried}");
        assert!(carried.contains("renamed_from: main.parent"), "{carried}");
    }

    /// The answer is valid for the bytes that produced the question. A declaration
    /// that was changed back while the person thought is not the one they were asked
    /// about: carrying the answer would rename a key they never saw.
    #[test]
    fn an_answer_for_declarations_that_changed_meanwhile_writes_and_records_nothing() {
        let project = recorded("stale");
        let file = project.schema_dir().join("parent.yml");
        let text = std::fs::read_to_string(&file).unwrap();
        std::fs::write(&file, text.replace("  code:", "  note:")).unwrap();
        let (asked, ids, answers, resolved) = answered(&project, "1\n");
        // Changed back between the question and the answer.
        std::fs::write(&file, &text).unwrap();
        let before = tree(&project);
        let carry = carry_answers(&project, &ids, &asked, &answers, &resolved, true).unwrap();
        assert!(matches!(carry, Carry::Stale));
        assert_eq!(tree(&project), before);
        assert_eq!(crate::read_ids(&project).unwrap(), ids);
        // Positive: the same answer on the files it was asked of is carried.
        std::fs::write(&file, text.replace("  code:", "  note:")).unwrap();
        let carry = carry_answers(&project, &ids, &asked, &answers, &resolved, true).unwrap();
        assert!(matches!(carry, Carry::Recorded(_)));
    }

    /// Two declarations that map to one identity path cannot be planned. Nothing is
    /// written at that point, so it is a refusal like the others: its own text is
    /// printed, and the prompt falls through to the commands.
    #[test]
    fn an_identity_tree_that_cannot_be_planned_is_a_refusal_not_an_error() {
        let project = recorded("clash");
        let dir = project.schema_dir();
        let file = dir.join("parent.yml");
        let text = std::fs::read_to_string(&file).unwrap();
        std::fs::write(&file, text.replace("  code:", "  note:")).unwrap();
        std::fs::write(
            dir.join("other.yml"),
            "table: main.other\ncolumns:\n  id: {type: integer, nullable: false}\nprimary_key: \
             [id]\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("other.yaml"),
            "table: main.another\ncolumns:\n  id: {type: integer, nullable: false}\nprimary_key: \
             [id]\n",
        )
        .unwrap();
        let (asked, ids, answers, resolved) = answered(&project, "1\n");
        let before = tree(&project);
        let carry = carry_answers(&project, &ids, &asked, &answers, &resolved, true)
            .expect("a refusal, not an error");
        assert!(matches!(carry, Carry::Refused));
        assert_eq!(tree(&project), before);
    }

    /// The same rule for an answer that carries nothing: a drop answered, the file
    /// changed back while the person typed. Nothing is recorded (no tombstone for a
    /// column the file declares); the same answer on unchanged files is recorded.
    #[test]
    fn a_drop_answered_for_declarations_that_changed_meanwhile_records_nothing() {
        let project = recorded("stale-drop");
        let file = project.schema_dir().join("parent.yml");
        let text = std::fs::read_to_string(&file).unwrap();
        std::fs::write(&file, text.replace("  code:", "  note:")).unwrap();
        let (asked, ids, _answers, resolved) = answered(&project, "2\ngone\n");
        assert_ne!(resolved, ids);
        std::fs::write(&file, &text).unwrap();
        let before = tree(&project);
        assert!(!record_uncarried(&project, &ids, &asked, &resolved, true).unwrap());
        assert_eq!(tree(&project), before);
        assert_eq!(crate::read_ids(&project).unwrap(), ids);
        // Positive: the files as they were asked of record the answer.
        std::fs::write(&file, text.replace("  code:", "  note:")).unwrap();
        assert!(record_uncarried(&project, &ids, &asked, &resolved, true).unwrap());
        assert_eq!(crate::read_ids(&project).unwrap(), resolved);
    }

    /// The answer is valid for the recorded identities it was asked from, too. Another
    /// run that records a drop of the column while the person thinks leaves the
    /// declarations byte for byte the same; the rename answered must not be carried
    /// over that decision, nor a second drop recorded over it. **Negative**: with the
    /// identities as they were asked of, both answers are taken.
    #[test]
    fn an_answer_for_identities_that_changed_meanwhile_writes_and_records_nothing() {
        let project = recorded("stale-ids");
        let file = project.schema_dir().join("parent.yml");
        let text = std::fs::read_to_string(&file).unwrap();
        std::fs::write(&file, text.replace("  code:", "  note:")).unwrap();
        let (asked, ids, answers, resolved) = answered(&project, "1\n");
        let (_, _, _, dropped) = answered(&project, "2\ngone\n");
        assert_ne!(dropped, ids);
        // Recorded by another run between the question and the answer.
        crate::write_ids(&project, &dropped).unwrap();
        let before = tree(&project);
        let carry = carry_answers(&project, &ids, &asked, &answers, &resolved, true).unwrap();
        assert!(matches!(carry, Carry::Stale));
        assert!(!record_uncarried(&project, &ids, &asked, &resolved, true).unwrap());
        assert_eq!(tree(&project), before);
        assert_eq!(crate::read_ids(&project).unwrap(), dropped);
        // Negative: asked of the identities as they are, the rename is carried.
        crate::write_ids(&project, &ids).unwrap();
        let carry = carry_answers(&project, &ids, &asked, &answers, &resolved, true).unwrap();
        assert!(matches!(carry, Carry::Recorded(_)));
    }

    /// The answer is valid for the bytes, not for what they mean: a column moved within its
    /// table and a comment added are the same project to the loader (equal as maps, and as
    /// text the user did not read) and different files, and either changes what the plan
    /// goes on from. Both stale checks compare bytes; the same bytes are not stale.
    #[test]
    fn a_reordered_column_or_a_comment_made_meanwhile_is_stale_for_both_answers() {
        let project = recorded("bytes");
        let file = project.schema_dir().join("parent.yml");
        let text = std::fs::read_to_string(&file).unwrap();
        std::fs::write(&file, text.replace("  code:", "  note:")).unwrap();
        let (asked, ids, answers, resolved) = answered(&project, "1\n");
        let asked_text = std::fs::read_to_string(&file).unwrap();
        // A comment, which meaning ignores.
        std::fs::write(&file, format!("# thought about it\n{asked_text}")).unwrap();
        let carry = carry_answers(&project, &ids, &asked, &answers, &resolved, true).unwrap();
        assert!(matches!(carry, Carry::Stale));
        assert!(!record_uncarried(&project, &ids, &asked, &resolved, true).unwrap());
        // The two columns swapped, which an ordered map's equality ignores.
        let mut lines: Vec<&str> = asked_text.lines().collect();
        let place = lines
            .iter()
            .position(|l| l.trim_start().starts_with("note:"))
            .unwrap();
        lines.swap(place, place - 1);
        std::fs::write(&file, lines.join("\n") + "\n").unwrap();
        assert!(!record_uncarried(&project, &ids, &asked, &resolved, true).unwrap());
        assert!(matches!(
            carry_answers(&project, &ids, &asked, &answers, &resolved, true).unwrap(),
            Carry::Stale
        ));
        assert_eq!(crate::read_ids(&project).unwrap(), ids);
        // Positive: the bytes it was asked of record it.
        std::fs::write(&file, &asked_text).unwrap();
        assert!(record_uncarried(&project, &ids, &asked, &resolved, true).unwrap());
    }

    /// The list a rename asks before it writes is the one `validate` asks, and it holds the
    /// pass for a partition's own trigger named like one its parent clones onto it (#1632):
    /// declarations with that collision are refused by both, or by neither.
    #[test]
    fn the_collisions_a_rename_refuses_include_a_partitions_cloned_trigger_name() {
        let found = |parent_trigger: &str| {
            let trigger = |definition: String| pbps_model::Module {
                kind: pbps_model::ModuleKind::Trigger,
                description: None,
                definition,
                options: Default::default(),
            };
            let mut schema = pbps_model::Schema::default();
            schema
                .tables
                .insert("app.p".parse().unwrap(), pbps_model::Table::default());
            schema.tables.insert(
                "app.p1".parse().unwrap(),
                pbps_model::Table {
                    partition_of: Some(pbps_model::PartitionOf {
                        parent: "app.p".parse().unwrap(),
                        bound: pbps_model::PartitionBound::Default,
                        columns: Default::default(),
                    }),
                    ..Default::default()
                },
            );
            schema.modules.insert(
                "app.p.audit".parse().unwrap(),
                trigger(format!("{parent_trigger} EXECUTE FUNCTION app.f()")),
            );
            schema.modules.insert(
                "app.p1.audit".parse().unwrap(),
                trigger("BEFORE UPDATE ON app.p1 FOR EACH ROW EXECUTE FUNCTION app.f()".to_owned()),
            );
            pbps_dialect::name_collisions(&schema, &pbps_pg::Postgres::new(), &Default::default())
        };
        let got = found("BEFORE INSERT ON app.p FOR EACH ROW");
        assert_eq!(got.len(), 1, "{got:?}");
        assert!(got[0].contains("trigger `audit` on `app.p1`"), "{got:?}");
        // Negative: a statement trigger is not cloned, so its name is free.
        let none = found("AFTER INSERT ON app.p FOR EACH STATEMENT");
        assert_eq!(none, Vec::<String>::new());
    }

    /// What a caller says of a write that stopped as `written` after `declared`.
    fn said_after(declared: &[&str], written: Option<crate::ids_store::Written>) -> Option<String> {
        said_for(Records::Renames, declared, written)
    }

    fn said_for(
        records: Records,
        declared: &[&str],
        written: Option<crate::ids_store::Written>,
    ) -> Option<String> {
        let declared: Vec<PathBuf> = declared.iter().map(PathBuf::from).collect();
        let cause = anyhow::anyhow!("cannot create `ids`");
        let error = match written {
            Some(written) => crate::ids_store::stopped(cause, written),
            None => cause,
        };
        identity_failure(&declared, &error, records)
    }

    #[test]
    fn a_failure_before_any_placement_keeps_the_sentence_it_always_had() {
        use crate::ids_store::Written;
        assert_eq!(
            said_after(&["schema/a.yml"], Some(Written::Nothing)).as_deref(),
            Some(
                "cannot create `ids`; already written: schema/a.yml; the rename is not \
                 recorded, so run the same command again"
            )
        );
        // Negative: with no declaration written there is nothing to add.
        assert_eq!(said_after(&[], Some(Written::Nothing)), None);
    }

    #[test]
    fn a_partly_written_batch_is_told_to_repeat_only_the_renames_not_yet_recorded() {
        use crate::ids_store::Written;
        let said = said_after(
            &["schema/a.yml"],
            Some(Written::Partly {
                placed: vec!["child.json".to_owned()],
                pending: vec!["parent.json".to_owned()],
                old: Default::default(),
            }),
        )
        .unwrap();
        assert_eq!(
            said,
            "cannot create `ids`; already written: schema/a.yml; identity files written: \
             child.json; not written: parent.json; the renames in the written files are \
             recorded, so run the command again with only the renames not yet recorded"
        );
        assert!(!said.contains("the rename is not recorded"), "{said}");
        // Said even where no declaration was rewritten: the identity files alone are partly recorded.
        let alone = said_after(
            &[],
            Some(Written::Partly {
                placed: vec!["a.json".to_owned()],
                pending: vec!["b.json".to_owned()],
                old: Default::default(),
            }),
        )
        .unwrap();
        assert!(!alone.contains("already written"), "{alone}");
        assert!(
            alone.contains("identity files written: a.json; not written: b.json"),
            "{alone}"
        );
    }

    #[test]
    fn a_write_that_failed_after_placing_every_file_says_the_rename_is_recorded() {
        use crate::ids_store::Written;
        let said = said_after(
            &[],
            Some(Written::Whole {
                old: crate::ids_store::OldCopies::said(vec!["old.json".to_owned()], vec![]),
            }),
        )
        .unwrap();
        assert_eq!(
            said,
            "cannot create `ids`; every identity file is written, so the rename is recorded \
             and there is nothing to run again; the write did not remove these old files, whose \
             content it had written under new names: old.json; a tree that holds one identity \
             in two files is refused when it is read"
        );
        // Negative: with nothing left standing it names no copy.
        let clean = said_after(
            &[],
            Some(Written::Whole {
                old: Default::default(),
            }),
        )
        .unwrap();
        assert!(!clean.contains("old files"), "{clean}");
    }

    #[test]
    fn an_error_that_is_not_the_writers_claims_nothing_about_how_far_it_got() {
        assert_eq!(said_after(&[], None), None);
        let said = said_after(&["schema/a.yml"], None).unwrap();
        assert_eq!(said, "cannot create `ids`; already written: schema/a.yml");
    }

    #[test]
    fn a_command_that_records_more_than_renames_does_not_say_rename() {
        use crate::ids_store::{OldCopies, Written};
        let partly = Written::Partly {
            placed: vec!["a.json".to_owned()],
            pending: vec!["b.json".to_owned()],
            old: OldCopies::default(),
        };
        let whole = Written::Whole {
            old: OldCopies::default(),
        };
        for written in [Written::Nothing, partly.clone(), whole.clone()] {
            let said = said_for(Records::Decisions, &["schema/a.yml"], Some(written)).unwrap();
            assert!(!said.contains("rename"), "{said}");
            assert!(said.contains("decision"), "{said}");
        }
        // Negative: a rename-only batch reads as it did.
        for written in [Written::Nothing, partly, whole] {
            let said = said_for(Records::Renames, &["schema/a.yml"], Some(written)).unwrap();
            assert!(said.contains("rename"), "{said}");
            assert!(!said.contains("decision"), "{said}");
        }
    }

    #[test]
    fn the_words_follow_the_intents_of_the_command() {
        let table = Intent::RenameTable {
            from: "app.a".parse().unwrap(),
            to: "app.b".parse().unwrap(),
        };
        let drop = Intent::DropRole {
            role: "r".into(),
            reason: "gone".parse().unwrap(),
        };
        assert_eq!(Records::of(std::slice::from_ref(&table)), Records::Renames);
        assert_eq!(Records::of(std::slice::from_ref(&drop)), Records::Decisions);
        assert_eq!(Records::of(&[table, drop]), Records::Decisions);
        assert_eq!(Records::of(&[]), Records::Decisions);
    }

    /// The interactive `plan` path records what `carry_answers` is given, and a prompt
    /// can answer a rename and a drop in one run: that batch is carried (a rename is in
    /// it) and is worded "decision" (#3637). The failing write has no seam there, since
    /// the message goes to stderr and the call returns the bare error, so the pick of
    /// the words is pinned as the function `carry_answers` calls.
    #[test]
    fn an_interactive_batch_with_a_rename_and_a_drop_is_carried_and_worded_decision() {
        let answers = [
            Intent::RenameTable {
                from: "app.a".parse().unwrap(),
                to: "app.b".parse().unwrap(),
            },
            Intent::DropRole {
                role: "r".into(),
                reason: "gone".parse().unwrap(),
            },
        ];
        assert!(carries(&answers));
        assert_eq!(Records::of(&answers), Records::Decisions);
        assert_eq!(Records::of(&answers[..1]), Records::Renames);
    }

    const FACT: &str = "a tree that holds one identity in two files is refused when it is read";

    #[test]
    fn a_partial_stop_states_the_removals_it_did_not_make_and_what_it_left_alone() {
        use crate::ids_store::{OldCopies, Written};
        let partly = |old| {
            said_after(
                &["schema/a.yml"],
                Some(Written::Partly {
                    placed: vec!["new.json".to_owned()],
                    pending: vec!["b.json".to_owned()],
                    old,
                }),
            )
            .unwrap()
        };
        let head = "cannot create `ids`; already written: schema/a.yml; identity files \
                    written: new.json; not written: b.json; the renames in the written files \
                    are recorded";
        assert_eq!(
            partly(OldCopies::said(vec!["old.json".to_owned()], vec![])),
            format!(
                "{head}; the write did not remove these old files, whose content it had \
                 written under new names: old.json; {FACT}; once the tree reads, run the \
                 command again with only the renames not yet recorded"
            )
        );
        assert_eq!(
            partly(OldCopies::said(vec![], vec!["maybe.json".to_owned()])),
            format!(
                "{head}; it left maybe.json alone, since it could not tell it from a file it \
                 had placed; {FACT}; once the tree reads, run the command again with only the \
                 renames not yet recorded"
            )
        );
        assert_eq!(
            partly(OldCopies::said(
                vec!["a.json".to_owned(), "b/c.json.pbps-aside".to_owned()],
                vec!["maybe.json".to_owned()]
            )),
            format!(
                "{head}; the write did not remove these old files, whose content it had \
                 written under new names: a.json, b/c.json.pbps-aside; it left maybe.json \
                 alone, since it could not tell it from a file it had placed; {FACT}; once the \
                 tree reads, run the command again with only the renames not yet recorded"
            )
        );
        // Negative: nothing left unremoved keeps the sentence it had.
        assert_eq!(
            partly(OldCopies::default()),
            format!("{head}, so run the command again with only the renames not yet recorded")
        );
    }

    /// No message the writer can produce advises about a path, says one stands, or
    /// says what another command will say of it (#3637).
    fn advises(said: &str) -> bool {
        ["delete", "still stand", "the next read names"]
            .iter()
            .any(|word| said.contains(word))
    }

    #[test]
    fn no_message_after_a_failed_identity_write_advises_about_a_path() {
        use crate::ids_store::{OldCopies, Written};
        let olds = [
            OldCopies::default(),
            OldCopies::said(vec!["old.json".to_owned()], vec![]),
            OldCopies::said(vec![], vec!["maybe.json".to_owned()]),
            OldCopies::said(vec!["a.json".to_owned()], vec!["b.json".to_owned()]),
        ];
        let mut seen = 0;
        for old in olds {
            for declared in [&[][..], &["schema/a.yml"][..]] {
                for records in [Records::Renames, Records::Decisions] {
                    let writes = [
                        Written::Nothing,
                        Written::Partly {
                            placed: vec!["n.json".to_owned()],
                            pending: vec!["p.json".to_owned()],
                            old: old.clone(),
                        },
                        Written::Whole { old: old.clone() },
                    ];
                    for written in writes {
                        if let Some(said) = said_for(records, declared, Some(written)) {
                            seen += 1;
                            assert!(!advises(&said), "{said}");
                        }
                    }
                }
            }
        }
        assert!(seen > 10, "the scan saw {seen} messages");
        // Negative: the helper catches each planted word.
        for planted in ["delete it", "it still stands", "the next read names it"] {
            assert!(advises(planted), "{planted}");
        }
    }
}
