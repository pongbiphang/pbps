//! Carrying a rename into the declaration files (DEC-3325.1 to DEC-3325.5).
//!
//! The user renamed a declaration's own key and told pbps with `rename`,
//! `rename-table` or `rename-role`. The other places that used the old name are
//! rewritten here, before the identity files record the rename.
//!
//! Nothing is written until the whole answer is known: the caller resolves
//! identity on what [`plan_rewrite`] returns, and only then calls
//! [`apply_rewrite`].
//!
//! Only the safety of the write can refuse it: a file that is not canonical, or
//! one that would not read back. What the walk leaves as written is listed, and
//! whether the result is valid is `validate`'s to say (DEC-3325.4).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use anyhow::Context as _;
use pbps_config::Project;
use pbps_load::LoadedFile;
use pbps_model::diagnostic::Declaration;
use pbps_model::name_slots::{self, Dangling, Holder};
use pbps_model::object_ref::{ObjectDeps, Registry, Root};
use pbps_model::{ColumnRef, IdsFile, Intent, ModuleId, Schema, TableName};

use crate::ids_store::Staged;
use crate::{FmtInput, Found, output, report};

/// More files than this and the remedy is plain `pbps fmt`: a command nobody
/// reads is not a command anybody checks before running.
const FMT_NAMES_AT_MOST: usize = 20;

/// Whether any of these intents renames a kind of name declarations refer to.
///
/// A type or a text search object is renamed without carrying: its references
/// are not walked yet.
pub(crate) fn carries(intents: &[Intent]) -> bool {
    intents.iter().any(|intent| match intent {
        Intent::RenameColumn { .. } | Intent::RenameTable { .. } | Intent::RenameRole { .. } => {
            true
        }
        Intent::RenameType { .. }
        | Intent::RenameSearch { .. }
        | Intent::DropType { .. }
        | Intent::DropTable { .. }
        | Intent::DropColumn { .. }
        | Intent::DropRole { .. }
        | Intent::DropExtension { .. }
        | Intent::DropSearch { .. }
        | Intent::DropExclusion { .. }
        | Intent::MoveRows { .. } => false,
    })
}

/// What a rename will write, decided and checked, not yet written.
pub(crate) struct Rewrite {
    /// New contents, by the path the declaration was read from.
    files: Vec<(PathBuf, String)>,
    /// Why nothing may be written, if anything says so.
    refused: Vec<output::Finding>,
    report: Report,
}

/// What the user is told once the rename is recorded.
pub(crate) struct Report {
    /// One line per rename, then one per file it changed.
    changes: Vec<String>,
    /// What is left for the user to edit by hand.
    left: Vec<output::Finding>,
    /// The old names, for the sentence about SQL text.
    old_names: BTreeSet<String>,
}

impl Report {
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
pub(crate) fn plan_rewrite(
    project: &Project,
    ids: &IdsFile,
    intents: &[Intent],
) -> anyhow::Result<(pbps_load::Loaded, Rewrite)> {
    let dialect = crate::dialect(project)?;
    let dialect = dialect.as_ref();
    let dir = project.schema_dir();
    let paths = pbps_load::schema_files(&dir)
        .with_context(|| format!("cannot list `{}`", dir.display()))?;
    let staged = crate::stage_fmt_inputs(&paths).map_err(crate::load_failed)?;
    let originals: Vec<(PathBuf, String)> = staged
        .iter()
        .map(|input| (input.path.clone(), input.original.clone()))
        .collect();
    let before = crate::load_texts(project, dialect, &originals)?;

    let mut rule = Dangling::new(&before.schema, intents);
    let trigger_text = dialect.trigger_table_is_in_text();
    let mut walked: Vec<LoadedFile> = staged.iter().map(|input| input.loaded.clone()).collect();
    let moved = walk(&mut walked, !trigger_text, &mut rule);
    let mut left = remainder(&staged, &moved, trigger_text, &rule);
    let mut refused = Vec::new();
    // Each file the walk changed, as it should now read.
    let changed: Vec<(usize, LoadedFile)> = walked
        .into_iter()
        .enumerate()
        .filter(|(index, walked)| *walked != staged[*index].loaded)
        .collect();

    // `fmt`'s own view of the names, before and after: a file is canonical, and
    // is rewritten, exactly as `pbps fmt` would judge it.
    let names_before = crate::fmt_names(staged.iter().map(|input| &input.loaded));
    let names_after = crate::fmt_names(staged.iter().enumerate().map(|(index, input)| {
        changed
            .iter()
            .find(|(at, _)| *at == index)
            .map_or(&input.loaded, |(_, walked)| walked)
    }));
    let registry_before = Registry::new(&names_before);
    let registry_after = Registry::new(&names_after);

    let mut files = Vec::new();
    let mut uncanonical = Vec::new();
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
            Ok(read) if read == *walked => files.push((input.path.clone(), rendered)),
            Ok(_) => refused.push(unreadable_result(
                &input.path,
                "it would read back as something else",
            )),
            Err(errors) => {
                for error in errors {
                    refused.push(unreadable_result(&input.path, &error.to_string()));
                }
            }
        }
    }
    if !uncanonical.is_empty() {
        refused.push(not_canonical(project, &uncanonical));
    }

    let after = if files.is_empty() {
        before.clone()
    } else {
        let mut texts = originals;
        for (path, text) in &files {
            if let Some(entry) = texts.iter_mut().find(|(p, _)| p == path) {
                entry.1.clone_from(text);
            }
        }
        crate::load_texts(project, dialect, &texts)?
    };

    let holders = holders(staged.iter().map(|input| &input.loaded));
    let mut changes = Vec::new();
    let mut old_names = BTreeSet::new();
    for intent in intents {
        let Some(renamed) = Renamed::of(intent) else {
            continue;
        };
        let declared_in = before
            .sources
            .get(&renamed.declaration)
            .map(|path| format!(" (already in {})", shown_in(project, path)))
            .unwrap_or_default();
        changes.push(format!("{} -> {}{declared_in}", renamed.old, renamed.new));
        let mut places: BTreeMap<usize, BTreeSet<&str>> = BTreeMap::new();
        for (holder, old, slot) in &rule.rewritten {
            if *old == renamed.root
                && let Some(index) = holders.get(holder)
            {
                places.entry(*index).or_default().insert(slot);
            }
        }
        for (index, slots) in places {
            let slots: Vec<&str> = slots.into_iter().collect();
            changes.push(format!(
                "  {}: {}",
                shown_in(project, &staged[index].path),
                slots.join(", ")
            ));
        }
        left.extend(contracts(project, intent, &renamed));
        old_names.insert(renamed.leaf);
    }

    Ok((
        after,
        Rewrite {
            files,
            refused,
            report: Report {
                changes,
                left,
                old_names,
            },
        },
    ))
}

/// Writes the declarations. Every file is staged beside its name before the
/// first one is replaced, so running out of room writes nothing; a failure
/// between two renames leaves a project the same command finishes.
pub(crate) fn apply_rewrite(rewrite: Rewrite) -> anyhow::Result<Report> {
    if !rewrite.refused.is_empty() {
        eprint!("{}", output::human(&rewrite.refused));
        return Err(Found::new("nothing was written").into());
    }
    let mut staged = Staged::default();
    let mut written = Vec::new();
    match replace(&rewrite.files, &mut staged, &mut written) {
        Ok(()) => {
            staged.commit();
            Ok(rewrite.report)
        }
        Err((path, error)) => {
            let error = staged.settle::<()>(Err(error)).expect_err("an error stays");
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

fn replace(
    files: &[(PathBuf, String)],
    staged: &mut Staged,
    written: &mut Vec<PathBuf>,
) -> Result<(), (PathBuf, anyhow::Error)> {
    let mut pending = Vec::new();
    let mut reserved = BTreeSet::new();
    for (path, text) in files {
        let stage = |staged: &mut Staged, reserved: &mut BTreeSet<String>| -> anyhow::Result<_> {
            // A link stays a link: what it points at is replaced.
            let target = std::fs::canonicalize(path).context("cannot resolve the file")?;
            let mode = std::fs::metadata(&target)
                .context("cannot inspect the file")?
                .permissions();
            let tmp =
                crate::ids_cmd::unused_sibling(&target, "tmp", "", reserved, Default::default())?;
            // Recorded before the write, which can create the file and then fail.
            staged.temp(&tmp);
            crate::ids_cmd::create_exclusive(&tmp, text).context("cannot write beside it")?;
            std::fs::set_permissions(&tmp, mode).context("cannot keep the file's mode")?;
            Ok((tmp, target))
        };
        let (tmp, target) = stage(staged, &mut reserved).map_err(|e| (path.clone(), e))?;
        pending.push((path, tmp, target));
    }
    for (path, tmp, target) in pending {
        std::fs::rename(&tmp, &target)
            .context("cannot replace the file")
            .map_err(|e| (path.clone(), e))?;
        staged.placed(&tmp);
        written.push(path.clone());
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

/// The file each [`Holder`] is in. A list's position counts the files that have
/// one, in order, as [`walk`] gives them to the walk.
fn holders<'a>(files: impl Iterator<Item = &'a LoadedFile>) -> BTreeMap<Holder, usize> {
    let mut holders = BTreeMap::new();
    let mut lists = 0;
    for (index, loaded) in files.enumerate() {
        match loaded {
            LoadedFile::Table(t) => {
                holders.insert(Holder::Table(t.name.clone()), index);
                for (child, _) in &t.partitions {
                    holders.insert(Holder::Table(child.clone()), index);
                }
            }
            LoadedFile::Role(r) => {
                holders.insert(Holder::Role(r.name.clone()), index);
            }
            LoadedFile::Module(m) => {
                holders.insert(Holder::Module(m.id.clone()), index);
            }
            LoadedFile::Type(_) => {}
            LoadedFile::Extension(_)
            | LoadedFile::Dependency(_)
            | LoadedFile::Search(_)
            | LoadedFile::Sequence(_) => continue,
        }
        holders.insert(Holder::Dependencies(lists), index);
        lists += 1;
    }
    holders
}

/// Walks every file's names in one call, so that two triggers in two files that
/// would meet are seen. The walk gets the files' own objects, not the loaded
/// project's: loading adds grants no file wrote. Gives the modules that moved.
fn walk(
    files: &mut [LoadedFile],
    triggers: bool,
    rule: &mut Dangling<'_>,
) -> BTreeMap<ModuleId, ModuleId> {
    let mut schema = Schema::default();
    for loaded in files.iter() {
        match loaded {
            LoadedFile::Table(t) => {
                schema.tables.insert(t.name.clone(), t.table.clone());
                for (child, table) in &t.partitions {
                    schema.tables.insert(child.clone(), table.clone());
                }
            }
            LoadedFile::Role(r) => {
                schema.roles.insert(r.name.clone(), r.role.clone());
            }
            LoadedFile::Module(m) => {
                schema.modules.insert(m.id.clone(), m.module.clone());
            }
            LoadedFile::Type(_)
            | LoadedFile::Extension(_)
            | LoadedFile::Dependency(_)
            | LoadedFile::Search(_)
            | LoadedFile::Sequence(_) => {}
        }
    }
    let mut lists: Vec<&mut ObjectDeps> = files.iter_mut().filter_map(depends_on).collect();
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
    moved
}

/// Everything the walk left as written, file by file: a name the declarations
/// have again, an entry that would have met another, a trigger whose text names
/// its table, and the `depends_on:` lists that name a trigger left behind.
fn remainder(
    staged: &[FmtInput],
    moved: &BTreeMap<ModuleId, ModuleId>,
    trigger_text: bool,
    rule: &Dangling<'_>,
) -> Vec<output::Finding> {
    let holders = holders(staged.iter().map(|input| &input.loaded));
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
    for (index, old, slot) in in_files(&rule.kept) {
        left.push(
            output::Finding::warning(
                "rename.name-kept",
                format!(
                    "`{}` in `{slot}` is left as written: the declarations have it again",
                    shown_root(&old)
                ),
            )
            .at(&staged[index].path, None),
        );
    }
    for (index, old, slot) in in_files(&rule.clashed) {
        left.push(
            output::Finding::warning(
                "rename.entry-left",
                format!(
                    "`{}` in `{slot}` is left as written: another entry there has, or would get, \
                     the same name",
                    shown_root(&old)
                ),
            )
            .at(&staged[index].path, None),
        );
    }
    // A trigger still on a table that moved is the user's to change, and so is
    // whatever names it in a `depends_on:`: those lines read correctly until
    // then, so nothing else would mention them.
    let mut behind = Vec::new();
    for input in staged {
        let LoadedFile::Module(m) = &input.loaded else {
            continue;
        };
        let ModuleId::Trigger { on, name } = &m.id else {
            continue;
        };
        if moved.contains_key(&m.id) {
            continue;
        }
        let Some(new) = rule.moved_trigger_table(on) else {
            continue;
        };
        let name = pbps_model::escape::Escaped(name);
        behind.push((&m.id, format!("{}.{name}", on.shown())));
        // One left because its new identity is taken is already listed above.
        if trigger_text {
            left.push(
                output::Finding::warning(
                    "rename.trigger-table",
                    format!(
                        "trigger `{name}` is on `{}`, now `{}`; its definition names the table \
                         too, so change `on:` and the `ON` clause together",
                        on.shown(),
                        new.shown()
                    ),
                )
                .at(&input.path, None),
            );
        }
    }
    for input in staged {
        let mut loaded = input.loaded.clone();
        let Some(deps) = depends_on(&mut loaded) else {
            continue;
        };
        let named: BTreeSet<&str> = deps
            .0
            .iter()
            .flat_map(|(owner, targets)| std::iter::once(owner).chain(targets))
            .filter_map(|reference| match &reference.root {
                Root::Module(id) => behind
                    .iter()
                    .find(|(left, _)| *left == id)
                    .map(|(_, shown)| shown.as_str()),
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

/// One rename, in the words the report uses.
struct Renamed {
    old: String,
    new: String,
    /// The old name alone, as SQL text would most likely spell it.
    leaf: String,
    root: Root,
    declaration: Declaration,
}

impl Renamed {
    fn of(intent: &Intent) -> Option<Self> {
        match intent {
            Intent::RenameColumn { table, from, to } => Some(Self {
                old: format!("{}.{}", table.shown(), from.shown()),
                new: to.shown().to_string(),
                leaf: from.shown().to_string(),
                root: Root::Column(ColumnRef::new(table.clone(), from)),
                declaration: Declaration::Table(table.clone()),
            }),
            Intent::RenameTable { from, to } => Some(Self {
                old: from.shown().to_string(),
                new: to.shown().to_string(),
                leaf: pbps_model::escape::Escaped(&from.name).to_string(),
                root: Root::Table(from.clone()),
                declaration: Declaration::Table(to.clone()),
            }),
            Intent::RenameRole { from, to } => Some(Self {
                old: from.shown().to_string(),
                new: to.shown().to_string(),
                leaf: from.shown().to_string(),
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
fn contracts(project: &Project, intent: &Intent, renamed: &Renamed) -> Vec<output::Finding> {
    let names_old = |text: &str| match intent {
        Intent::RenameTable { from, .. } => {
            text.parse::<TableName>().is_ok_and(|t| t == *from)
                || text.parse::<ColumnRef>().is_ok_and(|c| c.table == *from)
        }
        Intent::RenameColumn { table, from, .. } => text
            .parse::<ColumnRef>()
            .is_ok_and(|c| c.table == *table && c.name == *from),
        Intent::RenameRole { from, .. } => text.strip_prefix("role ") == Some(from.raw()),
        Intent::RenameType { .. }
        | Intent::RenameSearch { .. }
        | Intent::DropType { .. }
        | Intent::DropTable { .. }
        | Intent::DropColumn { .. }
        | Intent::DropRole { .. }
        | Intent::DropExtension { .. }
        | Intent::DropSearch { .. }
        | Intent::DropExclusion { .. }
        | Intent::MoveRows { .. } => false,
    };
    let mut at = Vec::new();
    for (name, consumer) in &project.config.consumers {
        for (key, entries) in [("uses", &consumer.uses), ("writes", &consumer.writes)] {
            if entries.iter().any(|entry| names_old(entry)) {
                at.push(format!(
                    "consumers.{}.{key}",
                    pbps_model::escape::Escaped(name)
                ));
            }
        }
    }
    if let Some(policies) = &project.config.policies {
        for suppression in &policies.suppress {
            if suppression.on.as_deref().is_some_and(&names_old) {
                at.push(format!(
                    "policies.suppress `{}`",
                    pbps_model::escape::Escaped(&suppression.rule)
                ));
            }
        }
    }
    at.into_iter()
        .map(|at| {
            output::Finding::warning(
                "rename.contract",
                format!("`{at}` still names `{}`; edit it by hand", renamed.old),
            )
            .at(project.root().join("pbps.yml"), None)
        })
        .collect()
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

fn shown(path: &Path) -> String {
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
