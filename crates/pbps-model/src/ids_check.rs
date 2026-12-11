//! The identity-tree validator (#2600, design §4): every way a tree can be
//! wrong, as findings with stable codes, over the tree's text and the
//! declaration files it mirrors.
//!
//! It does no I/O. The caller lists the ids files (path relative to the ids
//! directory, to text) and the declarations, and gets back every finding, not
//! the first: a merge usually leaves several at once, and one run should show
//! all of them. [`assemble`] and the per-file [`parse`] stay the single
//! reader; this module only maps their refusals onto codes and adds the checks
//! that need more than one file or a declaration.

use std::collections::{BTreeMap, BTreeSet};

use unicode_normalization::UnicodeNormalization as _;

use crate::escape::Escaped;
use crate::ids::IdsError;
use crate::ids_tree::{Body, TreeError, TreeFile, assemble, parse, render};
use crate::uid::{Uid, UidKind};

/// A stable, documented code (DEC-2600.6). Scripts and CI match on
/// [`Code::as_str`], so a variant is never renamed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Code {
    YamlWithoutIds,
    Orphan,
    NameMismatch,
    DuplicateUid,
    DroppedButDeclared,
    LiveColumnInDropped,
    DuplicateName,
    PathCollision,
    CaseCollision,
    /// Two paths equal under [`portable_key`] that differ in Unicode
    /// normalisation, not only in case (DEC-3448.1).
    NormalizationCollision,
    ConflictMarkers,
    Malformed,
    SentinelMissing,
    Format,
    NotCanonical,
    /// A declaration whose identity file name would pass the file system's
    /// limit (DEC-2817.2).
    NameTooLong,
    /// `IdsFile::validate` refused the assembled mapping for a reason that has
    /// no code of its own (an orphan column, a bad rebuild, ...).
    InvalidMapping,
}

impl Code {
    pub fn as_str(self) -> &'static str {
        match self {
            Code::YamlWithoutIds => "ids.yaml-without-ids",
            Code::Orphan => "ids.orphan",
            Code::NameMismatch => "ids.name-mismatch",
            Code::DuplicateUid => "ids.duplicate-uid",
            Code::DroppedButDeclared => "ids.dropped-but-declared",
            Code::LiveColumnInDropped => "ids.live-column-in-dropped",
            Code::DuplicateName => "ids.duplicate-name",
            Code::PathCollision => "ids.path-collision",
            Code::CaseCollision => "ids.case-collision",
            Code::NormalizationCollision => "ids.normalization-collision",
            Code::ConflictMarkers => "ids.conflict-markers",
            Code::Malformed => "ids.malformed",
            Code::SentinelMissing => "ids.sentinel-missing",
            Code::Format => "ids.format",
            Code::NotCanonical => "ids.not-canonical",
            Code::NameTooLong => "ids.name-too-long",
            Code::InvalidMapping => "ids.invalid-mapping",
        }
    }
}

/// One thing wrong, with the file it is about and what to do next.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub code: Code,
    /// The ids file (or declaration, for a collision) as the user sees it.
    pub path: String,
    pub message: String,
    pub remedy: String,
}

/// A declaration file that carries an identity: a table, role, type or
/// extension. Modules and dependencies carry none and are not listed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Declaration {
    /// Project-relative path of the YAML file.
    pub yaml: String,
    pub kind: UidKind,
    /// The name the file declares (`schema.table`, a role, ...).
    pub name: String,
    /// The old name when the declaration carries `renamed_from`.
    pub renamed_from: Option<String>,
}

#[derive(Debug, Clone, Copy)]
pub struct Layout<'a> {
    /// Both project-relative with no trailing slash, e.g. `schema` and
    /// `.pbps/ids`.
    pub schema_dir: &'a str,
    pub ids_dir: &'a str,
}

pub struct Input<'a> {
    pub layout: Layout<'a>,
    pub declared: &'a [Declaration],
    /// Path relative to the ids directory, to the file's text.
    pub ids: &'a BTreeMap<String, String>,
}

/// The longest file name the common file systems accept (ext4, APFS, NTFS,
/// XFS, Btrfs), counted by [`name_len`]. A file system with a lower limit
/// still answers with its own error; probing for it is out of scope.
pub const NAME_LIMIT: usize = 255;

/// The key under which two paths cannot both exist on some file system pbps
/// supports: Unicode canonical caseless matching, with lowercase standing in for
/// case folding (NFD, lowercase, NFD). Two paths with one key are one file on a
/// file system that ignores case (NTFS, APFS), one that normalises (APFS), or
/// both, so a project holding both cannot be checked out everywhere
/// (DEC-3448.1).
///
/// Lowercase rather than full case folding, and canonical rather than
/// compatibility equivalence: lowercase is the folding the writer and every
/// earlier check already use, so `ids.case-collision` keeps its exact meaning,
/// and every default file system holds `ß` beside `ss` and `ﬁ` beside `fi`, so
/// refusing them would refuse projects that check out everywhere by default.
/// A directory with full case folding (ext4 or f2fs with `chattr +F`) joins
/// both pairs; that is a stated limit of the key (SPEC 5.6).
pub fn portable_key(path: &str) -> String {
    path.nfd()
        .collect::<String>()
        .to_lowercase()
        .nfd()
        .collect()
}

/// Whether two paths differ in case and in nothing else: equal under
/// lowercase, and not canonically equivalent. This is the one pair the tree may
/// hold where case is significant (`ids.case-collision`, DEC-2600.10), and the
/// one predicate `validate` and the planner share for it. A canonically
/// equivalent pair is excluded even when its lowercase forms agree: `İ`
/// (U+0130) and `I` with a combining dot above are one name on a file system
/// that normalises, whatever their case, so they are a normalisation collision
/// (DEC-3448.1).
pub fn case_only(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase() && !a.nfd().eq(b.nfd())
}

/// What [`name_len`] counts, for a message.
#[cfg(windows)]
const NAME_UNIT: &str = "UTF-16 code units";
#[cfg(not(windows))]
const NAME_UNIT: &str = "bytes";

/// A file name's length as the file system counts it: UTF-16 code units on
/// Windows (NTFS stores names that way, so bytes would refuse a non-ASCII
/// name it accepts, i.e. a valid project), bytes elsewhere.
pub fn name_len(name: &str) -> usize {
    #[cfg(windows)]
    {
        name.encode_utf16().count()
    }
    #[cfg(not(windows))]
    {
        name.len()
    }
}

/// A declaration whose identity file could not be named: `<stem>.yml` mirrors
/// to `<stem>.json`, one unit longer, so a `.yml` name at the limit has no
/// mirror. The mirror is refused rather than renamed (DEC-2817.2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NameTooLong {
    /// The declaration, as it was given to [`mirrored`].
    pub yaml: String,
    /// The length of the identity file's name, in [`name_len`] units.
    pub needs: usize,
}

impl NameTooLong {
    /// How much shorter the declaration's own file name has to be.
    pub fn excess(&self) -> usize {
        self.needs - NAME_LIMIT
    }

    pub fn remedy(&self) -> String {
        format!(
            "shorten the declaration's file name by at least {}",
            self.excess()
        )
    }
}

impl std::fmt::Display for NameTooLong {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "the identity file for {} would have a name of {} {NAME_UNIT}, over the limit of {NAME_LIMIT}",
            Escaped(&self.yaml),
            self.needs
        )
    }
}

/// What a declaration path mirrors to. The three outcomes stay apart so no
/// caller can build a mirror name without meeting the length rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mirror {
    /// Not a `.yml` or `.yaml` file under the schema directory.
    NotDeclaration,
    /// The ids path, relative to the ids directory.
    Fits(String),
    /// A declaration whose identity file name does not fit.
    TooLong(NameTooLong),
}

/// The ids path (relative to the ids directory) a declaration file mirrors:
/// `<schema_dir>/<rel>/<name>.yml` is `<rel>/<name>.json` (design §3.2). Only
/// the last component counts toward the length: a long directory path is not
/// a long file name.
pub fn mirrored(layout: Layout<'_>, yaml: &str) -> Mirror {
    let Some(rel) = yaml
        .strip_prefix(layout.schema_dir)
        .and_then(|r| r.strip_prefix('/'))
    else {
        return Mirror::NotDeclaration;
    };
    let Some(stem) = rel
        .strip_suffix(".yml")
        .or_else(|| rel.strip_suffix(".yaml"))
        .filter(|s| !s.is_empty())
    else {
        return Mirror::NotDeclaration;
    };
    let path = format!("{stem}.json");
    let needs = name_len(path.rsplit('/').next().unwrap_or(&path));
    if needs > NAME_LIMIT {
        Mirror::TooLong(NameTooLong {
            yaml: yaml.to_owned(),
            needs,
        })
    } else {
        Mirror::Fits(path)
    }
}

/// Checks the whole tree. Findings come back sorted by path and code, so a
/// run is reproducible.
pub fn check(input: &Input<'_>) -> Vec<Finding> {
    let mut run = Run {
        layout: input.layout,
        out: Vec::new(),
    };
    let parsed = run.read(input.ids);
    let clean = parsed.len() == input.ids.len();
    let unique = run.uids(&parsed);
    if clean && unique {
        run.mapping(input.ids, &parsed);
    }
    run.declarations(input, &parsed);
    run.collisions(input);
    run.out
        .sort_by(|a, b| (&a.path, a.code).cmp(&(&b.path, b.code)));
    run.out
}

struct Run<'a> {
    layout: Layout<'a>,
    out: Vec<Finding>,
}

impl Run<'_> {
    fn shown(&self, rel: &str) -> String {
        format!("{}/{rel}", self.layout.ids_dir)
    }

    fn add(&mut self, code: Code, path: String, message: String, remedy: &str) {
        self.out.push(Finding {
            code,
            path,
            message,
            remedy: remedy.to_owned(),
        });
    }

    /// Parses every file on its own and reports what each refusal means.
    fn read(&mut self, ids: &BTreeMap<String, String>) -> BTreeMap<String, TreeFile> {
        let mut parsed = BTreeMap::new();
        for (rel, text) in ids {
            let shown = self.shown(rel);
            match parse(&shown, text) {
                Ok(file) => {
                    if render(&file) != *text {
                        self.add(
                            Code::NotCanonical,
                            shown.clone(),
                            format!("{shown} is not in canonical form"),
                            "pbps ids fmt",
                        );
                    }
                    parsed.insert(rel.clone(), file);
                }
                Err(e) => self.refused(shown, e),
            }
        }
        parsed
    }

    fn refused(&mut self, shown: String, e: TreeError) {
        let message = e.to_string();
        let (code, remedy) = match &e {
            TreeError::ConflictMarkers { .. } => (
                Code::ConflictMarkers,
                "resolve the YAML, then `pbps ids resolve`",
            ),
            TreeError::SentinelMissing { .. } | TreeError::SentinelNotLast { .. } => (
                Code::SentinelMissing,
                "`pbps ids resolve`, or restore the file from git",
            ),
            TreeError::Format { .. } => (
                Code::Format,
                "`pbps ids resolve`, or restore the file from git",
            ),
            TreeError::DroppedWithLive { .. } => (Code::LiveColumnInDropped, "`pbps ids resolve`"),
            // A key repeated inside one file is a uid listed twice.
            TreeError::DuplicateKey { key, .. } if key.parse::<Uid>().is_ok() => (
                Code::DuplicateUid,
                "keep one entry, delete the other, run `pbps ids fmt`",
            ),
            TreeError::Malformed { .. }
            | TreeError::DuplicateKey { .. }
            | TreeError::KindMismatch { .. }
            | TreeError::DuplicateUid { .. }
            | TreeError::Misplaced { .. }
            | TreeError::BadName { .. }
            | TreeError::Ids(_)
            | TreeError::NoPath { .. }
            | TreeError::UnknownPath { .. }
            | TreeError::PathCollision { .. }
            | TreeError::UnownedTombstone { .. } => (
                Code::Malformed,
                "`pbps ids resolve`, or restore the file from git",
            ),
        };
        self.add(code, shown, message, remedy);
    }

    /// One uid in two files. Returns whether the tree is free of that.
    fn uids(&mut self, parsed: &BTreeMap<String, TreeFile>) -> bool {
        let mut seen: BTreeMap<(&'static str, Uid), Vec<String>> = BTreeMap::new();
        for (rel, file) in parsed {
            let mut claim = |section: &'static str, uid: &Uid| {
                seen.entry((section, uid.clone()))
                    .or_default()
                    .push(rel.clone());
            };
            claim("identity", &file.uid);
            if let Body::Table(t) = &file.body {
                for (u, _) in t.columns.iter().chain(&t.partitions) {
                    claim("identity", u);
                }
                t.moves.iter().for_each(|(u, _)| claim("moves", u));
                t.conversions
                    .iter()
                    .for_each(|(u, _)| claim("conversions", u));
                t.rebuilds.iter().for_each(|(u, _)| claim("rebuilds", u));
            }
        }
        let mut unique = true;
        for ((_, uid), paths) in seen.into_iter().filter(|(_, p)| p.len() > 1) {
            unique = false;
            let shown: Vec<String> = paths.iter().map(|p| self.shown(p)).collect();
            let message = match shown.as_slice() {
                [a, b] if a != b => format!("{uid} appears in {a} and {b}"),
                [a, ..] => format!("{uid} appears twice in {a}"),
                [] => continue,
            };
            self.add(
                Code::DuplicateUid,
                shown[0].clone(),
                message,
                "keep one entry, delete the other, run `pbps ids fmt`",
            );
        }
        unique
    }

    /// The assembled mapping: the checks `IdsFile` already owns.
    fn mapping(&mut self, ids: &BTreeMap<String, String>, parsed: &BTreeMap<String, TreeFile>) {
        let Err(e) = assemble(ids) else { return };
        let TreeError::Ids(inner) = &e else {
            // Every per-file refusal was reported above.
            return;
        };
        let owner = |uid: &Uid| -> String {
            parsed
                .iter()
                .find(|(_, f)| holds(f, uid))
                .map_or_else(|| "the identity tree".into(), |(p, _)| self.shown(p))
        };
        if let IdsError::DuplicateName { a, b, .. } = inner {
            let (pa, pb) = (owner(a), owner(b));
            let message = format!("{inner} (in {pa} and {pb})");
            self.add(
                Code::DuplicateName,
                pa,
                message,
                "delete one of the two entries",
            );
        } else {
            let path = invalid_uid(inner).map_or_else(|| "the identity tree".into(), owner);
            // A blank reason is in the committed file too when an older build
            // wrote it, so neither `resolve` nor git history removes it; only
            // a reason written into the record does (#3406).
            let remedy = match inner {
                IdsError::BlankReason { uid, record } => format!(
                    "write a reason with at least one non-whitespace character into the \
                     `reason` of the {record} recorded for {uid} in that file"
                ),
                IdsError::UnsupportedVersion { .. }
                | IdsError::LiveAndTombstoned { .. }
                | IdsError::DuplicateName { .. }
                | IdsError::KindMismatch { .. }
                | IdsError::OrphanColumn { .. }
                | IdsError::OrphanMove { .. }
                | IdsError::InvalidRebuild { .. }
                | IdsError::OrphanConversion { .. }
                | IdsError::OrphanExclusion { .. }
                | IdsError::InvalidExclusion { .. }
                | IdsError::InvalidConversion { .. }
                | IdsError::InvalidDropRequirement { .. }
                | IdsError::NotHeld { .. } => {
                    "`pbps ids resolve`, or restore the file from git".to_owned()
                }
            };
            self.add(Code::InvalidMapping, path, inner.to_string(), &remedy);
        }
    }

    /// The checks that compare the tree with the declarations.
    fn declarations(&mut self, input: &Input<'_>, parsed: &BTreeMap<String, TreeFile>) {
        let mut declared: BTreeMap<String, &Declaration> = BTreeMap::new();
        for d in input.declared {
            match mirrored(self.layout, &d.yaml) {
                Mirror::Fits(rel) => {
                    declared.entry(rel).or_insert(d);
                }
                // Reported once, here. Such a declaration has no ids path, so
                // it is left out of the pairing below: a "has no identity file"
                // finding for a file that cannot exist would bury the cause.
                Mirror::TooLong(e) => self.add(
                    Code::NameTooLong,
                    d.yaml.clone(),
                    e.to_string(),
                    &e.remedy(),
                ),
                Mirror::NotDeclaration => self.add(
                    Code::Malformed,
                    d.yaml.clone(),
                    format!(
                        "{} is not a .yml or .yaml file under {}",
                        Escaped(&d.yaml),
                        self.layout.schema_dir
                    ),
                    "move the declaration under the schema directory",
                ),
            }
        }
        // Live files nobody declares: orphans, or a file waiting to be moved.
        let unpaired: Vec<(&String, &TreeFile)> = parsed
            .iter()
            .filter(|(rel, f)| f.dropped.is_none() && !declared.contains_key(*rel))
            .collect();
        for (rel, file) in &unpaired {
            let (shown, name) = (self.shown(rel), name_of(file));
            self.add(
                Code::Orphan,
                shown.clone(),
                format!(
                    "{shown} names {} but no declaration is at its mirrored path",
                    Escaped(&name)
                ),
                "moved the file: `pbps plan`; removed it: `pbps drop <name> --reason ...`",
            );
        }
        for (rel, d) in &declared {
            let shown = self.shown(rel);
            let Some(file) = parsed.get(rel) else {
                if !input.ids.contains_key(rel) && !relocatable(d, &unpaired) {
                    self.add(
                        Code::YamlWithoutIds,
                        d.yaml.clone(),
                        format!(
                            "{} ({}) has no identity file at {shown}",
                            Escaped(&d.name),
                            d.yaml
                        ),
                        "pbps plan",
                    );
                }
                continue;
            };
            if file.dropped.is_some() {
                self.add(
                    Code::DroppedButDeclared,
                    shown.clone(),
                    format!("{shown} is marked dropped but {} exists", d.yaml),
                    "restore the table with a new uid (`pbps plan` after moving the old file aside), or remove the declaration",
                );
            } else if file.body.kind() != d.kind || !agrees(d, &name_of(file)) {
                self.add(
                    Code::NameMismatch,
                    shown.clone(),
                    format!(
                        "{shown} says {} but the declaration {} says {}",
                        Escaped(&name_of(file)),
                        d.yaml,
                        Escaped(&d.name)
                    ),
                    "`pbps rename <old> <new>`, or add `renamed_from`",
                );
            }
        }
    }

    /// Two declarations on one ids path, or two paths equal ignoring case or
    /// Unicode normalisation.
    fn collisions(&mut self, input: &Input<'_>) {
        let mut by_ids: BTreeMap<String, Vec<&str>> = BTreeMap::new();
        for d in input.declared {
            // A declaration with no mirror was reported by `declarations`.
            if let Mirror::Fits(rel) = mirrored(self.layout, &d.yaml) {
                by_ids.entry(rel).or_default().push(&d.yaml);
            }
        }
        for (rel, yamls) in by_ids.iter().filter(|(_, y)| y.len() > 1) {
            self.add(
                Code::PathCollision,
                yamls[0].to_owned(),
                format!("{} both map to {}", yamls.join(" and "), self.shown(rel)),
                "rename one",
            );
        }
        // A path cannot be both a file and the directory of another: `a.yml`
        // and `a.json/b.yml` map to `a.json` and `a.json/b.json`.
        for (rel, yamls) in &by_ids {
            let prefix = format!("{rel}/");
            if let Some((inner, inner_yamls)) = by_ids.range(prefix.clone()..).next()
                && inner.starts_with(&prefix)
            {
                self.add(
                    Code::PathCollision,
                    yamls[0].to_owned(),
                    format!(
                        "{} maps to {} and {} to {} below it: a file cannot also be a directory",
                        yamls[0],
                        self.shown(rel),
                        inner_yamls[0],
                        self.shown(inner)
                    ),
                    "rename one",
                );
            }
        }
        self.folded_directories(&by_ids);
        // Fold the ids paths, not the YAML paths: `a.yml` and `A.yaml` differ in
        // case and extension, yet map to `a.json` and `A.json`, which cannot
        // coexist on a case-insensitive checkout. The YAML tree is covered
        // too, since two YAML paths equal ignoring case map to paths that are.
        let mut folded: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        let declared = input
            .declared
            .iter()
            .filter_map(|d| match mirrored(self.layout, &d.yaml) {
                Mirror::Fits(rel) => Some(rel),
                Mirror::NotDeclaration | Mirror::TooLong(_) => None,
            });
        for rel in declared.chain(input.ids.keys().cloned()) {
            let shown = self.shown(&rel);
            folded
                .entry(shown.to_lowercase())
                .or_default()
                .insert(shown);
        }
        // Inside a lowercase class, spellings of one NFD form are canonically
        // equivalent, not case-only (`case_only`): `İ.json` beside `I` with a
        // combining dot lowercase alike, yet only normalisation joins them. The
        // class is a case collision only across its forms, so a pair is never
        // told as both (DEC-3448.1).
        for set in folded.values().filter(|s| s.len() > 1) {
            let mut forms: Vec<(String, Vec<&String>)> = Vec::new();
            for spelling in set {
                let form: String = spelling.nfd().collect();
                match forms.iter_mut().find(|(f, _)| *f == form) {
                    Some((_, same)) => same.push(spelling),
                    None => forms.push((form, vec![spelling])),
                }
            }
            if forms.len() > 1 {
                let list: Vec<&str> = forms.iter().map(|(_, s)| s[0].as_str()).collect();
                self.add(
                    Code::CaseCollision,
                    list[0].to_owned(),
                    format!("{} differ only in case", list.join(" and ")),
                    "rename one",
                );
            }
            for (_, same) in forms.iter().filter(|(_, s)| s.len() > 1) {
                self.normalization_collision(same);
            }
        }
        // The case classes above, joined by the portable key: two classes with
        // one key differ in Unicode normalisation. Built on the classes rather
        // than beside them, so `ids.case-collision` is decided as above and a
        // pair is never told as both (DEC-3448.1).
        let mut portable: BTreeMap<String, Vec<&String>> = BTreeMap::new();
        for (lower, set) in &folded {
            if let Some(first) = set.first() {
                portable.entry(portable_key(lower)).or_default().push(first);
            }
        }
        for list in portable.values().filter(|l| l.len() > 1) {
            self.normalization_collision(list);
        }
    }

    /// Reports spellings that are one name once Unicode normalisation is
    /// ignored.
    fn normalization_collision(&mut self, list: &[&String]) {
        // Quoted with `Debug`, which writes a combining mark as `\u{..}`: the
        // spellings print alike otherwise, and a message naming the same text
        // twice tells the reader nothing.
        let shown: Vec<String> = list.iter().map(|s| format!("{s:?}")).collect();
        self.add(
            Code::NormalizationCollision,
            list[0].clone(),
            format!(
                "{} differ in Unicode normalisation, so a file system that \
                 normalises names would keep only one of them",
                shown.join(" and ")
            ),
            "rename one",
        );
    }

    /// A file whose ids path is the directory of another only once case or
    /// normalisation is ignored: `a.yml` beside `A.json/b.yml`, or `é.yml`
    /// beside a decomposed `é.json/b.yml`. A file system that joins the two
    /// spellings cannot hold both. The raw prefix is the check above; this one
    /// reports each file once, under the code of what joins the two.
    fn folded_directories(&mut self, by_ids: &BTreeMap<String, Vec<&str>>) {
        let mut files: BTreeMap<String, Vec<&String>> = BTreeMap::new();
        for rel in by_ids.keys() {
            files.entry(portable_key(rel)).or_default().push(rel);
        }
        // Each file, with the first path found below a spelling of it.
        let mut found: BTreeMap<&String, (&String, &str)> = BTreeMap::new();
        for inner in by_ids.keys() {
            for (at, _) in inner.match_indices('/') {
                let dir = &inner[..at];
                for file in files.get(&portable_key(dir)).into_iter().flatten() {
                    if file.as_str() != dir {
                        found.entry(file).or_insert((inner, dir));
                    }
                }
            }
        }
        for (file, (inner, dir)) in found {
            let (yaml, inner_yaml) = (by_ids[file][0], by_ids[inner][0]);
            let (file_shown, inner_shown) = (self.shown(file), self.shown(inner));
            let (code, message) = if case_only(dir, file) {
                (
                    Code::CaseCollision,
                    format!(
                        "{yaml} maps to {file_shown} and {inner_yaml} to {inner_shown}: a file \
                         cannot also be the directory of another on a file system that ignores case"
                    ),
                )
            } else {
                // Quoted with `Debug`, which writes a combining mark as `\u{..}`.
                (
                    Code::NormalizationCollision,
                    format!(
                        "{yaml:?} maps to {file_shown:?} and {inner_yaml:?} to {inner_shown:?}: a \
                         file cannot also be the directory of another on a file system that \
                         normalises names"
                    ),
                )
            };
            self.add(code, yaml.to_owned(), message, "rename one");
        }
    }
}

fn name_of(file: &TreeFile) -> String {
    match &file.body {
        Body::Table(t) => t.table.clone(),
        Body::Role(n) | Body::Type(n) | Body::Search(n) | Body::Extension(n) => n.clone(),
    }
}

/// A rename in progress is not a mismatch: the declaration says the old name
/// out loud, and `pbps plan` updates the file.
fn agrees(d: &Declaration, recorded: &str) -> bool {
    d.name == recorded || d.renamed_from.as_deref() == Some(recorded)
}

/// Exactly one unpaired live file of the declaration's kind carries its name
/// (or its `renamed_from`): `pbps plan` relocates it, so the declaration is not
/// missing an identity (design §3.4 step 2).
fn relocatable(d: &Declaration, unpaired: &[(&String, &TreeFile)]) -> bool {
    unpaired
        .iter()
        .filter(|(_, f)| f.body.kind() == d.kind && agrees(d, &name_of(f)))
        .count()
        == 1
}

fn holds(file: &TreeFile, uid: &Uid) -> bool {
    file.uid == *uid
        || matches!(&file.body, Body::Table(t)
            if t.columns.iter().chain(&t.partitions).any(|(u, _)| u == uid)
                || t.rebuilds.iter().any(|(u, _)| u == uid))
}

fn invalid_uid(e: &IdsError) -> Option<&Uid> {
    match e {
        IdsError::LiveAndTombstoned { uid }
        | IdsError::KindMismatch { uid }
        | IdsError::OrphanColumn { uid, .. }
        | IdsError::OrphanMove { uid }
        | IdsError::InvalidRebuild { uid }
        | IdsError::OrphanConversion { uid }
        | IdsError::InvalidConversion { uid }
        | IdsError::OrphanExclusion { uid }
        | IdsError::InvalidExclusion { uid, .. }
        | IdsError::InvalidDropRequirement { uid }
        | IdsError::NotHeld { uid, .. }
        | IdsError::BlankReason { uid, .. } => Some(uid),
        IdsError::UnsupportedVersion { .. } | IdsError::DuplicateName { .. } => None,
    }
}

#[cfg(test)]
mod tests;
