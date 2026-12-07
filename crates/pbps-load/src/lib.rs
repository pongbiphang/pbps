//! Loading, diagnosing and canonically rendering the declaration files.
//!
//! This is the only product crate that depends on a YAML library directly
//! (`pbps-config` also does, because it has to read `pbps.yml`). Every other
//! crate goes through here, which keeps replacing the YAML implementation a
//! bounded piece of work — see
//! [`docs/ADR-0001`](../../../docs/ADR-0001-yaml-crate.md).

pub mod convert;
mod declared;
mod dependencies;
pub mod dto;
pub mod error;
mod extensions;
pub mod fmt;
mod managed_types;
pub mod project;
mod search;
mod sequence;
pub use extensions::{LoadedExtension, load_extension_str, render_extension};
pub use search::{LoadedSearch, load_search_str, render_search};
pub use sequence::{LoadedSequence, load_sequence_str, render_sequence};

use std::path::Path;

use pbps_model::{Hints, Schema, TableName};

pub use convert::{LoadedModule, LoadedRole, LoadedTable, Written};
pub use dependencies::{LoadedDependency, load_dependency_str, render_dependency};
pub use error::{LoadError, Semantic, SourceFile};
pub use fmt::{SpelledDeps, render, render_module, render_partitioned, render_role};
pub use managed_types::{
    LoadedType, load_type_str, render_type, render_type_with_intents,
    render_type_with_value_renames,
};
pub use pbps_model::Intent;

/// The result of loading an entire `schema/` directory.
///
/// The state, one-shot intent and persistent annotations stay separate.
/// Source paths travel beside all three, never in semantic equality or saved
/// artifacts — see inviolable constraint 1.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Loaded {
    pub sources: DeclarationSourceIndex,
    pub dependencies: pbps_model::dependency::Dependencies,
    pub schema: Schema,
    pub intents: Vec<Intent>,
    /// Only what was declared; absence means the default.
    pub hints: Hints,
}

/// Paths captured by the successful checked load, never reconstructed later.
pub type DeclarationSourceIndex =
    std::collections::BTreeMap<pbps_model::diagnostic::Declaration, std::path::PathBuf>;

/// Rejected source declarations, retained only for the diagnostic visitor.
/// The checked load APIs never return these beside a usable schema.
pub use pbps_model::diagnostic::SourceConflicts;

/// A recovery tree is exposed through a diagnostic visitor; checked loading
/// still rejects its conflicting sources. This keeps a refusal from hiding independent
/// dialect findings in the rest of the project.
pub struct DiagnosticSchema {
    loaded: Loaded,
    conflicts: SourceConflicts,
}

impl DiagnosticSchema {
    pub fn inspect<R>(&mut self, visitor: impl FnOnce(&mut Loaded, &SourceConflicts) -> R) -> R {
        visitor(&mut self.loaded, &self.conflicts)
    }
}

pub fn inspect_schema_dir(dir: &Path) -> Result<DiagnosticSchema, Vec<LoadError>> {
    let mut conflicts = SourceConflicts::new();
    let loaded = collect_schema_dir(dir, |path| {
        let text = read(path)?;
        let probe: dto::KindProbe = serde_saphyr::from_str(&text).map_err(|e| {
            vec![LoadError::Yaml {
                path: path.to_owned(),
                message: e.to_string(),
            }]
        })?;
        if probe.table.is_none() {
            return load_file_str(path, &text);
        }
        let raw: dto::TableDto = serde_saphyr::from_str(&text).map_err(|e| {
            vec![LoadError::Yaml {
                path: path.to_owned(),
                message: e.to_string(),
            }]
        })?;
        let (table, sources) =
            convert::convert_for_diagnostics(&SourceFile::new(path, &text), raw)?;
        if !sources.is_empty() {
            conflicts.insert(table.name.clone(), sources);
        }
        Ok(LoadedFile::Table(Box::new(table)))
    })?;
    Ok(DiagnosticSchema { loaded, conflicts })
}

/// What one declaration file turned out to hold.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoadedFile {
    Extension(Box<LoadedExtension>),
    Dependency(Box<LoadedDependency>),
    Type(Box<LoadedType>),
    Search(Box<LoadedSearch>),
    Sequence(Box<LoadedSequence>),
    Table(Box<LoadedTable>),
    Module(Box<LoadedModule>),
    Role(Box<LoadedRole>),
}

impl LoadedFile {
    /// The `depends_on:` of the file, whatever its kind: the one place a
    /// consumer reads it, so the merge and the baseline reader cannot differ.
    /// A kind with no address for an annotation (an extension, a text-search
    /// object, a dependency) cannot carry one: its DTO has no such field.
    pub fn depends_on(&self) -> &Written {
        static NONE: Written = Written {
            deps: pbps_model::object_ref::ObjectDeps(Vec::new()),
            spelled: Vec::new(),
        };
        match self {
            Self::Table(t) => &t.depends_on,
            Self::Module(m) => &m.depends_on,
            Self::Role(r) => &r.depends_on,
            Self::Type(t) => &t.depends_on,
            Self::Extension(_) | Self::Dependency(_) | Self::Search(_) | Self::Sequence(_) => &NONE,
        }
    }
}

/// Loads one table from a string. `path` is used only in diagnostics.
pub fn load_table_str(path: &Path, text: &str) -> Result<LoadedTable, Vec<LoadError>> {
    let src = SourceFile::new(path, text);
    let dto: dto::TableDto = serde_saphyr::from_str(text).map_err(|e| {
        vec![LoadError::Yaml {
            path: path.to_owned(),
            message: e.to_string(),
        }]
    })?;
    convert::convert(&src, dto)
}

/// Loads one module from a string. `path` is used only in diagnostics.
pub fn load_module_str(path: &Path, text: &str) -> Result<LoadedModule, Vec<LoadError>> {
    let src = SourceFile::new(path, text);
    let dto: dto::ModuleDto = serde_saphyr::from_str(text).map_err(|e| {
        vec![LoadError::Yaml {
            path: path.to_owned(),
            message: e.to_string(),
        }]
    })?;
    convert::convert_module(&src, dto)
}

/// Loads one role from a string. `path` is used only in diagnostics.
pub fn load_role_str(path: &Path, text: &str) -> Result<LoadedRole, Vec<LoadError>> {
    let src = SourceFile::new(path, text);
    let dto: dto::RoleDto = serde_saphyr::from_str(text).map_err(|e| {
        vec![LoadError::Yaml {
            path: path.to_owned(),
            message: e.to_string(),
        }]
    })?;
    convert::convert_role(&src, dto)
}

/// Loads one file of any kind.
///
/// The leading key decides, and it is read in a pass of its own: trying the
/// table shape first and falling back on failure would answer a misspelled
/// `colunms:` with a complaint about a missing `definition:`.
pub fn load_file_str(path: &Path, text: &str) -> Result<LoadedFile, Vec<LoadError>> {
    let probe: dto::KindProbe = serde_saphyr::from_str(text).map_err(|e| {
        vec![LoadError::Yaml {
            path: path.to_owned(),
            message: e.to_string(),
        }]
    })?;
    if probe.extension.is_some() {
        return load_extension_str(path, text).map(|e| LoadedFile::Extension(Box::new(e)));
    }
    if probe.dependency.is_some() {
        return load_dependency_str(path, text).map(|d| LoadedFile::Dependency(Box::new(d)));
    }
    if probe.enumeration.is_some() || probe.domain.is_some() {
        return load_type_str(path, text).map(|t| LoadedFile::Type(Box::new(t)));
    }
    if probe.text_search_config.is_some() || probe.text_search_dictionary.is_some() {
        return load_search_str(path, text).map(|s| LoadedFile::Search(Box::new(s)));
    }
    if probe.sequence.is_some() {
        return load_sequence_str(path, text).map(|s| LoadedFile::Sequence(Box::new(s)));
    }
    if probe.table.is_some() {
        return load_table_str(path, text).map(|t| LoadedFile::Table(Box::new(t)));
    }
    if probe.role.is_some() {
        return load_role_str(path, text).map(|r| LoadedFile::Role(Box::new(r)));
    }
    if probe.view.is_some()
        || probe.procedure.is_some()
        || probe.function.is_some()
        || probe.trigger.is_some()
    {
        return load_module_str(path, text).map(|m| LoadedFile::Module(Box::new(m)));
    }
    Err(vec![LoadError::Yaml {
        path: path.to_owned(),
        message: "a declaration file starts with `table:`, `view:`, `procedure:`, `function:`, \
                  `trigger:`, `extension:`, `role:`, `enum:`, `domain:`, `text_search_config:`, \
                  `text_search_dictionary:`, `sequence:` or `dependency:`"
            .to_owned(),
    }])
}

pub fn load_file(path: &Path) -> Result<LoadedFile, Vec<LoadError>> {
    let text = read(path)?;
    load_file_str(path, &text)
}

pub fn load_table_file(path: &Path) -> Result<LoadedTable, Vec<LoadError>> {
    let text = read(path)?;
    load_table_str(path, &text)
}

fn read(path: &Path) -> Result<String, Vec<LoadError>> {
    std::fs::read_to_string(path).map_err(|source| {
        vec![LoadError::Io {
            path: path.to_owned(),
            source,
        }]
    })
}

/// Loads a whole directory.
///
/// File names carry no meaning — the object's name comes from the leading key
/// inside the file. That lets users split things into subdirectories by topic
/// without tying file names to object names.
///
/// Tables and modules share one `seen` map because SQL Server keeps them in one
/// namespace per schema: a view named after a table is a collision the engine
/// would only report at apply time, on a database that is already half-changed.
/// "You declared this twice, and here is the other one."
///
/// One spelling for tables, modules and roles alike: which namespace a name
/// was already taken in is decided by the caller, and the message reads the
/// same whichever it was.
fn already(path: &std::path::Path, what: &str, first: &std::path::Path) -> LoadError {
    LoadError::Yaml {
        path: path.to_owned(),
        message: format!("{what} was already declared in `{}`", first.display()),
    }
}

pub fn load_schema_dir(dir: &Path) -> Result<Loaded, Vec<LoadError>> {
    collect_schema_dir(dir, load_file)
}

/// [`load_schema_dir`] for declarations already in memory: the files of a git
/// revision, or working files whose bytes were hashed when they were read.
/// The same cross-file checks run; the paths only name the files in
/// diagnostics and order them.
pub fn load_schema_files(files: &[(std::path::PathBuf, String)]) -> Result<Loaded, Vec<LoadError>> {
    let texts: std::collections::BTreeMap<&Path, &str> = files
        .iter()
        .map(|(path, text)| (path.as_path(), text.as_str()))
        .collect();
    // Sorted, as the directory form's listing is, so diagnostics keep one order.
    collect_files(
        texts.keys().map(|path| (*path).to_owned()).collect(),
        |path| load_file_str(path, texts[path]),
    )
}

/// [`load_schema_files`] for declarations already parsed, which a caller may have
/// changed: the same cross-file checks run, and nothing is parsed again.
pub fn load_schema_parsed<'a>(
    files: impl IntoIterator<Item = (&'a Path, &'a LoadedFile)>,
) -> Result<Loaded, Vec<LoadError>> {
    // Sorted, as the other forms list them, so diagnostics keep one order.
    let parsed: std::collections::BTreeMap<&Path, &LoadedFile> = files.into_iter().collect();
    collect_files(
        parsed.keys().map(|path| (*path).to_owned()).collect(),
        |path| Ok(parsed[path].clone()),
    )
}

fn collect_schema_dir(
    dir: &Path,
    load: impl FnMut(&Path) -> Result<LoadedFile, Vec<LoadError>>,
) -> Result<Loaded, Vec<LoadError>> {
    let mut files = Vec::new();
    collect_yaml_files(dir, &mut files).map_err(|source| {
        vec![LoadError::Io {
            path: dir.to_owned(),
            source,
        }]
    })?;
    // Directory enumeration order is platform-dependent; sorting is what makes
    // the order of diagnostics stable.
    files.sort();
    collect_files(files, load)
}

fn collect_files(
    files: Vec<std::path::PathBuf>,
    mut load: impl FnMut(&Path) -> Result<LoadedFile, Vec<LoadError>>,
) -> Result<Loaded, Vec<LoadError>> {
    let mut loaded = Loaded::default();
    let mut errs = Vec::new();
    let mut seen_tables: std::collections::BTreeMap<TableName, std::path::PathBuf> =
        std::collections::BTreeMap::new();
    // Modules are counted apart from tables, and by their whole identity:
    // whether a table and a module may share a name is the engine's answer,
    // not the loader's — on PostgreSQL a table `app.f` and a function
    // `app.f(int)` are two objects (ADR-0009 §1) — and two overloads of one
    // function are two declarations, not a file declared twice.
    // `pbps_dialect::check_module_names` asks the engine the other question.
    let mut seen_modules: std::collections::BTreeMap<pbps_model::ModuleId, std::path::PathBuf> =
        std::collections::BTreeMap::new();
    // Roles live in their own namespace — a role and a table may share a
    // word — so they are checked for duplicates among themselves.
    let mut seen_roles: std::collections::BTreeMap<pbps_model::RoleName, std::path::PathBuf> =
        std::collections::BTreeMap::new();
    let mut seen_types: std::collections::BTreeMap<pbps_model::TypeRef, std::path::PathBuf> =
        std::collections::BTreeMap::new();
    let mut seen_search: std::collections::BTreeMap<pbps_model::SearchRef, std::path::PathBuf> =
        std::collections::BTreeMap::new();
    // A sequence is in the relation namespace with tables and views, but whether a sequence
    // and a table may share a name is the engine's answer, as for modules: the dialect's
    // `validate_sequence` asks it. Here only the same sequence declared twice is refused.
    let mut seen_sequences: std::collections::BTreeMap<pbps_model::ObjectName, std::path::PathBuf> =
        std::collections::BTreeMap::new();
    let mut seen_dependencies: std::collections::BTreeMap<
        pbps_model::dependency::DependencyName,
        std::path::PathBuf,
    > = std::collections::BTreeMap::new();

    // Each file's annotations wait for the whole project: whether an owner is
    // this file's to name needs every declaration. A file refused below leaves
    // `errs` non-empty, so what waits here is never used then.
    let mut annotated: Vec<(std::path::PathBuf, Written)> = Vec::new();

    for path in files {
        let file = match load(&path) {
            Ok(f) => f,
            Err(mut e) => {
                errs.append(&mut e);
                continue;
            }
        };
        if !file.depends_on().spelled.is_empty() {
            annotated.push((path.clone(), file.depends_on().clone()));
        }

        let file = match file {
            LoadedFile::Dependency(d) => {
                if let Some(first) = seen_dependencies.get(&d.name) {
                    errs.push(already(
                        &path,
                        &format!("dependency `{}`", d.name.shown()),
                        first,
                    ));
                    continue;
                }
                seen_dependencies.insert(d.name.clone(), path);
                loaded.dependencies.insert(d.name, d.declaration);
                continue;
            }
            LoadedFile::Extension(e) => {
                let key = pbps_model::diagnostic::Declaration::Extension(e.name.clone());
                if let Some(first) = loaded.sources.get(&key) {
                    errs.push(already(
                        &path,
                        &format!("extension `{}`", e.name.shown()),
                        first,
                    ));
                    continue;
                }
                loaded.sources.insert(key, path);
                loaded.schema.extensions.insert(e.name, e.definition);
                continue;
            }
            LoadedFile::Type(t) => {
                if let Some(first) = seen_types.get(&t.name) {
                    errs.push(already(&path, &format!("type `{}`", t.name.shown()), first));
                    continue;
                }
                loaded.sources.insert(
                    pbps_model::diagnostic::Declaration::Type(t.name.clone()),
                    path.clone(),
                );
                seen_types.insert(t.name.clone(), path);
                if let Some(from) = t.renamed_from {
                    loaded.intents.push(Intent::RenameType {
                        from,
                        to: t.name.clone(),
                    });
                }
                if !t.value_renames.is_empty() {
                    loaded
                        .hints
                        .enum_value_renames
                        .insert(t.name.clone(), t.value_renames);
                }
                loaded
                    .schema
                    .insert_type(t.name, t.definition, t.descriptions);
                continue;
            }
            LoadedFile::Search(s) => {
                if let Some(first) = seen_search.get(&s.name) {
                    errs.push(already(&path, &s.name.shown().to_string(), first));
                    continue;
                }
                loaded.sources.insert(
                    pbps_model::diagnostic::Declaration::Search(s.name.clone()),
                    path.clone(),
                );
                seen_search.insert(s.name.clone(), path);
                if let Some(from) = s.renamed_from {
                    loaded.intents.push(Intent::RenameSearch {
                        from,
                        to: s.name.clone(),
                    });
                }
                loaded.schema.search.insert(s.name, s.definition);
                continue;
            }
            LoadedFile::Sequence(s) => {
                if let Some(first) = seen_sequences.get(&s.name) {
                    errs.push(already(
                        &path,
                        &format!("sequence `{}`", s.name.shown()),
                        first,
                    ));
                    continue;
                }
                loaded.sources.insert(
                    pbps_model::diagnostic::Declaration::Sequence(s.name.clone()),
                    path.clone(),
                );
                seen_sequences.insert(s.name.clone(), path);
                loaded.schema.sequences.insert(s.name, s.definition);
                continue;
            }
            LoadedFile::Table(t) => {
                if let Some(first) = seen_tables.get(&t.name) {
                    errs.push(already(&path, &format!("`{}`", t.name.shown()), first));
                    continue;
                }
                // A partition is a table too, declared in its parent's file
                // (#1170): its name is taken there, once.
                let mut taken = false;
                for (child, _) in &t.partitions {
                    if let Some(first) = seen_tables.get(child) {
                        errs.push(already(
                            &path,
                            &format!("`{child}`", child = child.shown()),
                            first,
                        ));
                        taken = true;
                    }
                }
                if taken {
                    continue;
                }
                for (child, _) in &t.partitions {
                    loaded.sources.insert(
                        pbps_model::diagnostic::Declaration::Table(child.clone()),
                        path.clone(),
                    );
                    seen_tables.insert(child.clone(), path.clone());
                }
                loaded.sources.insert(
                    pbps_model::diagnostic::Declaration::Table(t.name.clone()),
                    path.clone(),
                );
                seen_tables.insert(t.name.clone(), path);
                LoadedFile::Table(t)
            }
            LoadedFile::Module(m) => {
                if let Some(first) = seen_modules.get(&m.id) {
                    errs.push(already(&path, &format!("`{}`", m.id.shown()), first));
                    continue;
                }
                loaded.sources.insert(
                    pbps_model::diagnostic::Declaration::Module(m.id.clone()),
                    path.clone(),
                );
                seen_modules.insert(m.id.clone(), path);
                LoadedFile::Module(m)
            }
            LoadedFile::Role(r) => {
                let mut r = *r;
                if let Some(first) = seen_roles.get(&r.name) {
                    errs.push(already(&path, &format!("role `{}`", r.name.shown()), first));
                    continue;
                }
                loaded.sources.insert(
                    pbps_model::diagnostic::Declaration::Role(r.name.clone()),
                    path.clone(),
                );
                seen_roles.insert(r.name.clone(), path);
                loaded.intents.append(&mut r.intents);
                loaded.schema.roles.insert(r.name, r.role);
                continue;
            }
        };

        match file {
            LoadedFile::Table(t) => {
                let mut t = *t;
                loaded.intents.append(&mut t.intents);
                if let Some(s) = t.strategy {
                    loaded.hints.strategies.insert(t.name.clone(), s);
                }
                loaded.schema.tables.insert(t.name, t.table);
                for (child, table) in t.partitions {
                    loaded.schema.tables.insert(child, table);
                }
            }
            LoadedFile::Module(m) => {
                let m = *m;
                if let Some(reason) = &m.revalidate_skip {
                    loaded
                        .hints
                        .annotations
                        .revalidate_skips
                        .insert(m.id.clone(), reason.clone());
                }
                if m.public_execute {
                    loaded.hints.public_execute.insert(m.id.clone());
                }
                loaded.schema.modules.insert(m.id, m.module);
            }
            // Merged above, in its own namespace.
            LoadedFile::Extension(_)
            | LoadedFile::Role(_)
            | LoadedFile::Type(_)
            | LoadedFile::Search(_)
            | LoadedFile::Sequence(_)
            | LoadedFile::Dependency(_) => {}
        }
    }

    if errs.is_empty() {
        declare_annotations(&mut loaded, annotated, &mut errs);
    }
    if errs.is_empty() {
        Ok(loaded)
    } else {
        Err(errs)
    }
}

/// Puts every file's `depends_on:` into the project's declared annotations,
/// once the project is whole (DEC-2469.8).
///
/// A file may only give an owner it declares: the owner of a table's
/// column, default or partition is found through the declaration the registry
/// names for it, and that declaration's file is compared with this one. The
/// source index already maps a partition to its parent's file, so one test
/// covers a table, a partition, a domain part and a view index without a rule
/// per kind. An owner nobody declares is not refused here: validation names it
/// with the code every other unknown reference has.
///
/// These errors carry no span, because the text of the file is gone by now;
/// they are reported like a duplicate declaration is.
fn declare_annotations(
    loaded: &mut Loaded,
    annotated: Vec<(std::path::PathBuf, Written)>,
    errs: &mut Vec<LoadError>,
) {
    let registry = pbps_model::object_ref::Registry::new(&loaded.schema);
    for (path, written) in annotated {
        let before = errs.len();
        for message in refused_spellings(&registry, &loaded.dependencies, &written) {
            errs.push(LoadError::Yaml {
                path: path.clone(),
                message,
            });
        }
        for (owner, _) in &written.deps.0 {
            let Ok(declaration) = registry.declaration(owner) else {
                continue;
            };
            match loaded.sources.get(declaration) {
                Some(file) if *file == path => {}
                other => errs.push(LoadError::Yaml {
                    path: path.clone(),
                    message: format!(
                        "`depends_on` key `{}` is not declared in this file{}; \
                         write it in the file that declares it",
                        owner.shown(),
                        other.map_or_else(String::new, |f| format!(" but in `{}`", f.display())),
                    ),
                }),
            }
        }
        if errs.len() == before {
            loaded.hints.annotations.declare(written.deps);
        }
    }
}

/// What the whole project refuses in one file's `depends_on:` spellings
/// (DEC-2469.8): a typed spelling that is also a declared module's legacy
/// name, and a name that is an assumption outside the database.
///
/// It is its own function because two readers ask it. The loader asks it of
/// today's files, and `plan --since` asks it of an older revision's: read
/// without it, that revision's `table::app.t` would silently mean the table
/// where its own declarations made it ambiguous.
pub fn refused_spellings(
    registry: &pbps_model::object_ref::Registry<'_>,
    external: &pbps_model::dependency::Dependencies,
    written: &Written,
) -> Vec<String> {
    written
        .spelled
        .iter()
        .filter_map(|spelling| {
            use pbps_model::object_ref::{ObjectRef, ParseRefusal, Problem};
            let refusal = registry.parse(spelling, external).err()?;
            // A spelling fixes only an ambiguity: the entry names a real object
            // that two readings share, and `object::` says which. Decided from
            // the variant, never from the words. An object outside the database
            // is not brought here by any spelling, and an unparsed entry names
            // nothing.
            let remedy = match (&refusal, spelling.parse::<ObjectRef>()) {
                (ParseRefusal::Declared(Problem::Ambiguous(_)), Ok(named)) => {
                    format!(
                        "; to keep what it names, write `{}`",
                        registry.spell(&named)
                    )
                }
                _ => String::new(),
            };
            Some(format!("`depends_on` item `{spelling}`: {refusal}{remedy}"))
        })
        .collect()
}

/// Lists every declaration file under a directory, in a stable order.
///
/// `fmt` has to work file by file and cannot use [`load_schema_dir`]'s merged
/// result.
pub fn schema_files(dir: &Path) -> std::io::Result<Vec<std::path::PathBuf>> {
    let mut files = Vec::new();
    collect_yaml_files(dir, &mut files)?;
    files.sort();
    Ok(files)
}

fn collect_yaml_files(dir: &Path, out: &mut Vec<std::path::PathBuf>) -> std::io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            collect_yaml_files(&path, out)?;
        } else if matches!(
            path.extension().and_then(|s| s.to_str()),
            Some("yml") | Some("yaml")
        ) {
            out.push(path);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {

    #[test]
    fn hostile_role_declarations_round_trip_names_grant_keys_and_rename_intent() {
        let name = pbps_model::RoleName::from("role\nline\\\u{202e}名前");
        let before = pbps_model::RoleName::from(name.shown().to_string());
        let role = pbps_model::Role {
            grants: [(
                pbps_model::GrantTarget::Schema(name.raw().into()),
                [pbps_model::Permission::Usage].into(),
            )]
            .into(),
            ..Default::default()
        };
        let intents = vec![pbps_model::Intent::RenameRole {
            from: before.clone(),
            to: name.clone(),
        }];
        let yaml = fmt::render_role(&name, &role, &intents, &Default::default());
        let LoadedFile::Role(loaded) = load_file_str(Path::new("role.yml"), &yaml).unwrap() else {
            panic!("expected role")
        };
        assert_eq!(loaded.name, name);
        assert_eq!(loaded.role, role);
        assert_eq!(loaded.intents, intents);
        assert_ne!(loaded.name, before);
        assert!(
            load_file_str(
                Path::new("role.yml"),
                "role: r\ngrants:\n  schema::app: [unknown]\n"
            )
            .is_err()
        );
    }

    use super::*;
    use pbps_model::{ReferentialAction, TypeArg};

    fn p() -> &'static Path {
        Path::new("schema/dbo.customer.yml")
    }

    fn load(text: &str) -> LoadedTable {
        match load_table_str(p(), text) {
            Ok(t) => t,
            Err(e) => panic!("expected the load to succeed, got: {}", render(&e)),
        }
    }

    fn errors(text: &str) -> Vec<LoadError> {
        load_table_str(p(), text).expect_err("expected the load to fail")
    }

    #[test]
    fn conflicting_value_sources_never_leave_the_checked_loader() {
        let fields = [
            "default: '7'",
            "identity: [1, 1]",
            "generated: {expression: 'a * 2', stored: true}",
        ];
        for mask in 0u32..8 {
            let sources = fields
                .iter()
                .enumerate()
                .filter(|(bit, _)| mask & (1 << bit) != 0)
                .map(|(_, field)| *field)
                .collect::<Vec<_>>()
                .join(", ");
            let text = format!(
                "table: app.t\ncolumns:\n  a: {{type: int}}\n  g: {{type: int, {sources}}}\n"
            );
            let loaded = load_table_str(p(), &text);
            if mask.count_ones() < 2 {
                assert!(loaded.is_ok(), "{sources}: {loaded:?}");
            } else {
                let errors = loaded.unwrap_err();
                assert_eq!(errors.len(), 1);
                assert!(errors[0].to_string().contains("app.t.g"));
                assert!(
                    errors[0]
                        .to_string()
                        .contains("only one of default, identity, a `serial` type or generated")
                );
            }
        }
    }

    /// #410: a dotted column name and a malformed type on the same column
    /// are two independent problems, and one load reports both. A type error
    /// used to `continue` before the name was checked, so the bad name only
    /// surfaced on the next validation cycle. Each alone still reports only
    /// itself, and a column with neither loads.
    #[test]
    fn a_dotted_column_name_and_a_bad_type_are_both_reported_in_one_load() {
        let both = errors("table: dbo.t\ncolumns:\n  \"a.b\": {type: \"int(\"}\n");
        let text = render(&both);
        assert_eq!(both.len(), 2, "{text}");
        assert!(
            text.contains("column `a.b`"),
            "the name is reported: {text}"
        );
        assert!(
            text.contains("unclosed parenthesis"),
            "the type is reported: {text}"
        );

        let name = errors("table: dbo.t\ncolumns:\n  \"a.b\": {type: int}\n");
        assert_eq!(name.len(), 1, "{}", render(&name));
        assert!(render(&name).contains("column `a.b`"));

        let ty = errors("table: dbo.t\ncolumns:\n  ab: {type: \"int(\"}\n");
        assert_eq!(ty.len(), 1, "{}", render(&ty));
        assert!(render(&ty).contains("unclosed parenthesis"));

        load_table_str(p(), "table: dbo.t\ncolumns:\n  ab: {type: int}\n")
            .expect("a plain name and a valid type load");
    }

    fn render(errs: &[LoadError]) -> String {
        errs.iter()
            .map(|e| format!("{e:?}: {e}"))
            .collect::<Vec<_>>()
            .join("\n")
    }

    const FULL: &str = r#"
table: dbo.customer
description: Customer master
columns:
  customer_id:
    type: bigint
    nullable: false
    identity: [1, 1]
  full_name:
    type: NVARCHAR(100)
    nullable: false
    description: The customer's full name
  email:
    type: nvarchar(255)
  region_id:
    type: int
  balance:
    type: bigint
    nullable: false
    default: "0"
  legacy_code:
    type: varchar(20)
    deprecated: superseded by email as the identifier
primary_key: [customer_id]
unique:
  uq_customer_email: [email]
foreign_keys:
  fk_customer_region:
    columns: [region_id]
    references: dbo.region(region_id)
    on_delete: cascade
checks:
  ck_customer_balance: balance >= 0
indexes:
  ix_customer_name:
    columns: [full_name, customer_id desc]
    include: [email]
    unique: true
    where: legacy_code IS NULL
"#;

    #[test]
    fn full_document_loads() {
        let t = load(FULL);
        assert_eq!(t.name.raw().to_string(), "dbo.customer");
        assert_eq!(
            t.table.description.as_ref().map(pbps_model::Text::raw),
            Some("Customer master")
        );
        assert_eq!(t.table.columns.len(), 6);
    }

    /// Column order decides the CREATE TABLE layout, so it must follow the
    /// document rather than alphabetical order.
    #[test]
    fn column_order_follows_the_document() {
        let t = load(FULL);
        assert_eq!(
            t.table.columns.keys().cloned().collect::<Vec<_>>(),
            [
                pbps_model::ColumnName::from("customer_id"),
                pbps_model::ColumnName::from("full_name"),
                pbps_model::ColumnName::from("email"),
                pbps_model::ColumnName::from("region_id"),
                pbps_model::ColumnName::from("balance"),
                pbps_model::ColumnName::from("legacy_code")
            ]
        );
    }

    /// `serial` and its numbered aliases stand for an integer type and an
    /// owned sequence; a `sequence:` beside any other type is an error, and a
    /// `serial` that is not the whole bare type is left for the dialect to
    /// refuse (#1631).
    #[test]
    fn a_serial_spelling_is_an_integer_with_an_owned_sequence() {
        for (spelled, integer) in [
            ("serial", "integer"),
            ("SERIAL4", "integer"),
            ("bigserial", "bigint"),
            ("serial8", "bigint"),
            ("smallserial", "smallint"),
            ("serial2", "smallint"),
        ] {
            let t = load(&format!(
                "table: app.t\ncolumns:\n  id: {{type: {spelled}}}\n"
            ));
            let id = &t.table.columns["id"];
            assert_eq!(id.ty.raw().to_string(), integer, "{spelled}");
            assert_eq!(
                id.value_source,
                pbps_model::ValueSource::Sequence(pbps_model::OwnedSequence::serial()),
                "{spelled}"
            );
            assert!(!id.nullable, "{spelled}");
        }
        let refused =
            errors("table: app.t\ncolumns:\n  id: {type: integer, sequence: {start: 5}}\n");
        assert_eq!(refused.len(), 1, "{}", render(&refused));
        assert!(
            render(&refused).contains("not a serial type"),
            "{}",
            render(&refused)
        );
        // `nullable:` that is there is a boolean, on a serial and off one:
        // an explicit null is not the key left out.
        for spelled in ["null", "~", ""] {
            for ty in ["serial", "integer"] {
                let doc =
                    format!("table: app.t\ncolumns:\n  id: {{type: {ty}, nullable: {spelled}}}\n");
                let refused = errors(&doc);
                assert!(!refused.is_empty(), "{ty}, `nullable: {spelled}` was read");
            }
        }
        // Its default is its sequence's: a `default:` beside it is a second
        // value source.
        let twice = errors("table: app.t\ncolumns:\n  id: {type: serial, default: '1'}\n");
        assert!(
            render(&twice).contains("only one of default, identity, a `serial` type or generated"),
            "{}",
            render(&twice)
        );
        let array = load("table: app.t\ncolumns:\n  ids: {type: 'serial[]'}\n");
        assert_eq!(
            array.table.columns["ids"].value_source,
            pbps_model::ValueSource::None
        );
        assert_eq!(array.table.columns["ids"].ty.raw().to_string(), "serial[]");
        // The negative case: an ordinary integer is not given a sequence.
        let plain = load("table: app.t\ncolumns:\n  id: {type: integer}\n");
        assert_eq!(
            plain.table.columns["id"].value_source,
            pbps_model::ValueSource::None
        );
        assert!(plain.table.columns["id"].nullable);
    }

    #[test]
    fn nullable_defaults_to_true() {
        let t = load(FULL);
        assert!(t.table.columns["email"].nullable);
        assert!(!t.table.columns["customer_id"].nullable);
    }

    /// Type case is normalized at load time, or diff would invent changes that
    /// are not there.
    #[test]
    fn types_are_normalised_on_load() {
        let t = load(FULL);
        let ty = &t.table.columns["full_name"].ty;
        assert_eq!(ty.base, "nvarchar");
        assert_eq!(ty.args, vec![TypeArg::Int(100)]);
        assert_eq!(ty.raw().to_string(), "nvarchar(100)");
    }

    #[test]
    fn identity_and_deprecated_are_carried() {
        let t = load(FULL);
        let pbps_model::ValueSource::Identity(id) = t.table.columns["customer_id"].value_source
        else {
            panic!("identity fixture")
        };
        assert_eq!((id.seed, id.increment), (1, 1));
        assert_eq!(
            t.table.columns["legacy_code"]
                .deprecated
                .as_ref()
                .map(pbps_model::Text::raw),
            Some("superseded by email as the identifier")
        );
    }

    #[test]
    fn constraints_and_indexes_are_parsed() {
        let t = load(FULL);
        assert_eq!(
            t.table.primary_key.as_ref().unwrap().columns,
            [pbps_model::ColumnName::from("customer_id")]
        );
        assert_eq!(
            t.table.unique["uq_customer_email"].columns,
            [pbps_model::ColumnName::from("email")]
        );

        let fk = &t.table.foreign_keys["fk_customer_region"];
        assert_eq!(fk.references_table.raw().to_string(), "dbo.region");
        assert_eq!(
            fk.references_columns,
            [pbps_model::ColumnName::from("region_id")]
        );
        assert_eq!(fk.on_delete, ReferentialAction::Cascade);

        let ix = &t.table.indexes["ix_customer_name"];
        assert!(ix.unique);
        assert_eq!(ix.include, [pbps_model::ColumnName::from("email")]);
        assert_eq!(ix.filter.as_deref(), Some("legacy_code IS NULL"));
        assert_eq!(
            ix.columns[0].key.column().map(pbps_model::ColumnName::raw),
            Some("full_name")
        );
        assert!(!ix.columns[0].descending);
        assert!(
            ix.columns[1].descending,
            "`customer_id desc` should be descending"
        );
    }

    /// Named primary keys have to be supported, or reverse generation via pull
    /// would lose the existing constraint name.
    #[test]
    fn primary_key_accepts_both_shapes() {
        let unnamed = load("table: dbo.t\ncolumns:\n  a: {type: int}\nprimary_key: [a]\n");
        assert_eq!(unnamed.table.primary_key.unwrap().name, None);

        let named = load(
            "table: dbo.t\ncolumns:\n  a: {type: int}\nprimary_key:\n  name: pk_t\n  columns: [a]\n",
        );
        assert_eq!(
            named
                .table
                .primary_key
                .unwrap()
                .name
                .as_ref()
                .map(pbps_model::ObjectLocalName::raw),
            Some("pk_t")
        );
    }

    // ---- intent extraction ----

    /// renamed_from is a one-shot annotation and must not enter the model, or the
    /// same state would compare unequal depending on whether it is present.
    #[test]
    fn rename_intent_is_extracted_not_stored() {
        let t = load(
            "table: dbo.customer\ncolumns:\n  full_name:\n    type: nvarchar(100)\n    renamed_from: customer_name\n",
        );
        assert_eq!(
            t.intents,
            vec![Intent::RenameColumn {
                table: "dbo.customer".parse().unwrap(),
                from: "customer_name".into(),
                to: "full_name".into(),
            }]
        );

        // The same declaration must produce the same Table with or without the
        // annotation.
        let without =
            load("table: dbo.customer\ncolumns:\n  full_name:\n    type: nvarchar(100)\n");
        assert_eq!(t.table, without.table);
        assert!(without.intents.is_empty());
    }

    #[test]
    fn table_rename_intent_is_extracted() {
        let t = load("table: dbo.client\nrenamed_from: dbo.customer\ncolumns:\n  a: {type: int}\n");
        assert_eq!(
            t.intents,
            vec![Intent::RenameTable {
                from: "dbo.customer".parse().unwrap(),
                to: "dbo.client".parse().unwrap(),
            }]
        );
    }

    /// A text search file's `renamed_from:` becomes the intent of its own kind and stays out
    /// of the model (DEC-2728.5). Negative: a file without one records none.
    #[test]
    fn a_text_search_rename_is_intent_of_the_files_own_kind() {
        let files = |text: &str| {
            load_schema_files(&[(std::path::PathBuf::from("d.yml"), text.to_owned())]).unwrap()
        };
        let loaded = files(
            "text_search_dictionary: app.new\ntemplate: pg_catalog.simple\nrenamed_from: app.old\n",
        );
        assert_eq!(
            loaded.intents,
            vec![Intent::RenameSearch {
                from: "dictionary app.old".parse().unwrap(),
                to: "dictionary app.new".parse().unwrap(),
            }]
        );
        assert_eq!(loaded.schema.search.len(), 1);
        let plain = files("text_search_dictionary: app.new\ntemplate: pg_catalog.simple\n");
        assert!(plain.intents.is_empty());
    }

    // ---- negative cases ----

    #[test]
    fn unqualified_table_name_is_rejected() {
        let e = errors("table: customer\ncolumns:\n  a: {type: int}\n");
        assert!(render(&e).contains("invalid table name"), "{}", render(&e));
    }

    #[test]
    fn invalid_type_is_rejected() {
        let e = errors("table: dbo.t\ncolumns:\n  a:\n    type: \"nvarchar(100\"\n");
        assert!(render(&e).contains("invalid type"), "{}", render(&e));
    }

    #[test]
    fn misspelled_field_is_rejected() {
        let e = errors("table: dbo.t\ncolumns:\n  a:\n    type: int\n    nulable: false\n");
        assert!(render(&e).contains("nulable"), "{}", render(&e));
    }

    /// Silently swallowing a duplicate column would let the declaration and the
    /// database diverge without a sound (see ADR-0001).
    #[test]
    fn duplicate_column_is_rejected() {
        let e = errors("table: dbo.t\ncolumns:\n  a: {type: int}\n  a: {type: bigint}\n");
        assert!(render(&e).contains("duplicate"), "{}", render(&e));
    }

    /// A column name is a YAML mapping key, never parsed as a `.`-joined
    /// string the way `table:` is, so nothing stopped a `.` from reaching
    /// `ColumnRef`'s own serialized form — `dbo.t.a.b`, which reads back as
    /// four segments, the same shape a mistyped five-part name produces. The
    /// error must name the column and the file, not surface far away as an
    /// unreadable ids file or plan (issue #108).
    #[test]
    fn column_name_containing_the_separator_is_rejected_at_load() {
        let e = errors("table: dbo.t\ncolumns:\n  \"a.b\": {type: int}\n");
        assert!(render(&e).contains("a.b"), "{}", render(&e));
        assert_eq!(
            e[0].path(),
            Some(p()),
            "the error must point at the file the column was declared in"
        );
    }

    #[test]
    fn malformed_foreign_key_target_is_rejected() {
        let e = errors(
            "table: dbo.t\ncolumns:\n  a: {type: int}\nforeign_keys:\n  fk:\n    columns: [a]\n    references: dbo.region\n",
        );
        assert!(
            render(&e).contains("invalid foreign key target"),
            "{}",
            render(&e)
        );
    }

    #[test]
    fn malformed_index_direction_is_rejected() {
        // A third part has to be a direction, and a class a plain identifier;
        // a second part that is neither a direction nor an identifier is
        // neither (DEC-1169.1).
        for columns in ["[a jsonb_path_ops sideways]", "[\"a b-c\"]", "[a b c d]"] {
            let e = errors(&format!(
                "table: dbo.t\ncolumns:\n  a: {{type: int}}\nindexes:\n  ix:\n    columns: {columns}\n"
            ));
            assert!(
                render(&e).contains("invalid index column"),
                "{columns}: {}",
                render(&e)
            );
        }
    }

    /// Expression keys load from `keys:`, one mapping each and in order, and
    /// the writer puts an index with one back under `keys:`; an index of
    /// columns alone stays under `columns:` (DEC-1169.2). Naming both lists,
    /// a key with both or neither, and an empty expression are refused.
    #[test]
    fn expression_keys_load_from_keys_and_round_trip() {
        let text = "table: app.t\ncolumns:\n  id: {type: integer}\n  email: {type: text}\n\
                    indexes:\n  ix:\n    keys:\n      - expression: \"lower(email)\"\n\
                    \x20       order: desc\n      - column: id\n";
        let t = load(text);
        let ix = &t.table.indexes["ix"];
        assert_eq!(
            ix.columns[0].key,
            pbps_model::IndexKey::Expression("lower(email)".into())
        );
        assert!(ix.columns[0].descending);
        assert_eq!(ix.columns[1].key, pbps_model::IndexKey::Column("id".into()));
        // A text of what Rust calls whitespace is not refused here: a
        // non-breaking space is an identifier character to PostgreSQL, and
        // the dialect's lexis decides (DECISIONS 504).
        let nbsp = load(
            "table: app.t\ncolumns:\n  id: {type: integer}\nindexes:\n  ix:\n    keys:\n      - {expression: \"\u{a0}\"}\n",
        );
        assert_eq!(
            nbsp.table.indexes["ix"].columns[0].key,
            pbps_model::IndexKey::Expression("\u{a0}".into())
        );
        let written = crate::render(&t.name, &t.table, &[], None);
        assert!(written.contains("    keys:\n"), "{written}");
        assert!(!written.contains("columns: ["), "{written}");
        assert_eq!(load(&written).table, t.table);

        for (keys, expected) in [
            (
                "    columns: [id]\n    keys:\n      - column: id\n",
                "both `columns:` and `keys:`",
            ),
            (
                "    keys:\n      - {column: id, expression: \"id + 1\"}\n",
                "not both",
            ),
            (
                "    keys:\n      - {order: desc}\n",
                "a column or an expression",
            ),
            ("    keys:\n      - {expression: \"\"}\n", "empty"),
        ] {
            let e = errors(&format!(
                "table: app.t\ncolumns:\n  id: {{type: integer}}\nindexes:\n  ix:\n{keys}"
            ));
            assert!(render(&e).contains(expected), "{expected}: {}", render(&e));
        }
    }

    /// A method and an operator class load, and the writer puts them back in
    /// the order they were read: PostgreSQL's own, class before direction
    /// (DEC-1169.1). Absent, each is the default a declaration has always meant.
    #[test]
    fn an_index_method_and_operator_class_round_trip() {
        let text = "table: app.doc\ncolumns:\n  body: {type: jsonb}\n  tags: {type: jsonb}\n  n: {type: int}\n\
                    indexes:\n  ix_body:\n    method: gin\n    columns: [body, tags jsonb_path_ops]\n\
                    \x20 ix_n:\n    columns: [n desc]\n";
        let t = load(text);
        let gin = &t.table.indexes["ix_body"];
        assert_eq!(gin.method, pbps_model::IndexMethod::Gin);
        assert_eq!(gin.columns[0].opclass, None);
        assert_eq!(
            gin.columns[1].opclass,
            Some(pbps_model::OpClassRef::bare("jsonb_path_ops"))
        );
        assert!(!gin.columns[1].descending);
        // Negative: no method is the B-tree, and no class is the default one.
        let plain = &t.table.indexes["ix_n"];
        assert_eq!(plain.method, pbps_model::IndexMethod::Btree);
        assert_eq!(plain.columns[0].opclass, None);
        assert!(plain.columns[0].descending);

        let written = crate::render(&t.name, &t.table, &[], None);
        assert!(written.contains("    method: gin\n"), "{written}");
        assert!(
            written.contains("columns: [body, tags jsonb_path_ops]"),
            "{written}"
        );
        assert_eq!(written.matches("method:").count(), 1, "{written}");
        assert_eq!(load(&written).table, t.table);

        // All three parts, class then direction.
        let both = load(
            "table: app.t\ncolumns:\n  a: {type: text}\nindexes:\n  ix:\n    columns: [a text_pattern_ops desc]\n",
        );
        let key = &both.table.indexes["ix"].columns[0];
        assert_eq!(
            key.opclass,
            Some(pbps_model::OpClassRef::bare("text_pattern_ops"))
        );
        assert!(key.descending);
    }

    /// A qualified class parses and is held for the dialect to refuse;
    /// `pg_catalog.x` is the bare `x`, and the writer puts each back as it is
    /// spelled canonically (DEC-2448.1).
    #[test]
    fn a_qualified_operator_class_loads_and_pg_catalog_is_the_bare_class() {
        let text = "table: app.doc\ncolumns:\n  a: {type: text}\n  b: {type: jsonb}\nindexes:\n\
                    \x20 ix_a:\n    keys:\n      - {column: a, opclass: ext.my_ops}\n\
                    \x20 ix_b:\n    method: gin\n    columns: [b pg_catalog.jsonb_path_ops]\n";
        let t = load(text);
        let own = t.table.indexes["ix_a"].columns[0].opclass.as_ref().unwrap();
        assert_eq!((own.schema(), own.name()), (Some("ext"), "my_ops"));
        let engine = t.table.indexes["ix_b"].columns[0].opclass.as_ref().unwrap();
        assert_eq!(engine.as_bare(), Some("jsonb_path_ops"));
        let written = crate::render(&t.name, &t.table, &[], None);
        assert!(written.contains("columns: [a ext.my_ops]"), "{written}");
        assert!(written.contains("columns: [b jsonb_path_ops]"), "{written}");
        assert_eq!(load(&written).table, t.table);
        // A quoted name with a space cannot be a word of `columns:`, so the
        // writer takes `keys:` for it and it still round-trips.
        let spaced = load(
            "table: app.t\ncolumns:\n  a: {type: text}\nindexes:\n  ix:\n    keys:\n\
             \x20     - {column: a, opclass: 'ext.\"My Ops\"'}\n",
        );
        let written = crate::render(&spaced.name, &spaced.table, &[], None);
        assert!(written.contains("keys:"), "{written}");
        assert_eq!(load(&written).table, spaced.table);
    }

    /// Negative: a bare name that is not an identifier, and a malformed
    /// qualified one, are refused as before (DEC-1169.1, DEC-2448.1).
    #[test]
    fn a_malformed_operator_class_is_still_refused() {
        for (keys, expected) in [
            ("    columns: [a bad-class]\n", "not an operator class name"),
            (
                "    keys:\n      - {column: a, opclass: 'a.b.c'}\n",
                "not an operator class name",
            ),
            (
                "    keys:\n      - {column: a, opclass: 'ext.'}\n",
                "not an operator class name",
            ),
        ] {
            let e = errors(&format!(
                "table: app.t\ncolumns:\n  a: {{type: text}}\nindexes:\n  ix:\n{keys}"
            ));
            assert!(render(&e).contains(expected), "{keys}: {}", render(&e));
        }
    }

    /// A column key's `pg_catalog` collation is held bare, `pg_catalog.` is the
    /// same collation, and it writes back under `keys:` (DEC-2448.2).
    #[test]
    fn a_key_collation_is_held_bare_and_written_back() {
        for spelled in ["C", "pg_catalog.C", "\"pg_catalog.C\""] {
            let t = load(&format!(
                "table: app.t\ncolumns:\n  a: {{type: text}}\nindexes:\n  ix:\n    keys:\n\
                 \x20     - {{column: a, collation: {spelled}}}\n"
            ));
            assert_eq!(
                t.table.indexes["ix"].columns[0].collation.as_deref(),
                Some("C"),
                "{spelled}"
            );
        }
        let t = load(
            "table: app.t\ncolumns:\n  a: {type: text}\nindexes:\n  ix:\n    keys:\n\
             \x20     - {column: a, collation: C}\n",
        );
        let written = fmt::render(&t.name, &t.table, &t.intents, t.strategy.as_ref());
        assert!(written.contains("collation: C"), "{written}");
        assert_eq!(
            load(&written).table.indexes["ix"].columns[0]
                .collation
                .as_deref(),
            Some("C")
        );
        let without = load(
            "table: app.t\ncolumns:\n  a: {type: text}\nindexes:\n  ix:\n    keys:\n\
             \x20     - {column: a}\n",
        );
        assert_eq!(without.table.indexes["ix"].columns[0].collation, None);
    }

    /// Negative: a collation of another schema, `default`, an empty or quoted
    /// name are refused by name at load.
    #[test]
    fn a_key_collation_the_model_cannot_hold_is_refused_by_name() {
        for (spelled, expected) in [
            ("other.mine", "another schema"),
            ("default", "leave it out"),
            ("pg_catalog.default", "leave it out"),
            ("\"\"", "not the name"),
        ] {
            let e = errors(&format!(
                "table: app.t\ncolumns:\n  a: {{type: text}}\nindexes:\n  ix:\n    keys:\n\
                 \x20     - {{column: a, collation: {spelled}}}\n"
            ));
            assert!(render(&e).contains(expected), "{spelled}: {}", render(&e));
        }
    }

    /// BRIN loads as a method with its two options in their canonical spelling,
    /// and a key's `opclass_parameters:` in the canonical spelling of its class's
    /// family (DEC-2449.2); an option the method or the class does not have, one
    /// out of the engine's bounds, and parameters with no class are refused at
    /// load.
    #[test]
    fn brin_loads_with_its_options_and_a_key_s_class_parameters() {
        let t = load(
            "table: app.t\ncolumns:\n  a: {type: integer}\nindexes:\n  ix:\n    method: brin\n    \
             columns: [a]\n    storage_parameters: {pages_per_range: 32, autosummarize: yes}\n",
        );
        let ix = &t.table.indexes["ix"];
        assert_eq!(ix.method, pbps_model::IndexMethod::Brin);
        assert_eq!(ix.storage_parameters["pages_per_range"], "32");
        assert_eq!(ix.storage_parameters["autosummarize"], "true");
        // A value is read by the engine's rules: octal `040` is 32, `3.0e1` is 30.
        let t = load(
            "table: app.t\ncolumns:\n  a: {type: integer}\n  b: {type: integer}\nindexes:\n  ix:\n    \
             method: brin\n    keys:\n      - {column: a, opclass: int4_minmax_multi_ops, \
             opclass_parameters: {values_per_range: '040'}}\n      - {column: b, opclass: \
             pg_catalog.int4_bloom_ops, opclass_parameters: {n_distinct_per_range: 3.0e1, \
             false_positive_rate: 1e-2}}\n",
        );
        let keys = &t.table.indexes["ix"].columns;
        assert_eq!(keys[0].opclass_parameters["values_per_range"], "32");
        assert_eq!(keys[1].opclass_parameters["n_distinct_per_range"], "30");
        assert_eq!(keys[1].opclass_parameters["false_positive_rate"], "0.01");
        for (class, parameters, expected) in [
            (
                "int4_minmax_multi_ops",
                "values_per_range: 7",
                "outside 8 to 256",
            ),
            (
                "int4_minmax_multi_ops",
                "values_per_range: 257",
                "outside 8 to 256",
            ),
            (
                "int4_minmax_multi_ops",
                "values_per_range: 8.5.1",
                "not a value",
            ),
            (
                "int4_minmax_multi_ops",
                "n_distinct_per_range: 4",
                "takes `values_per_range`",
            ),
            (
                "int4_bloom_ops",
                "values_per_range: 16",
                "takes `n_distinct_per_range`",
            ),
            (
                "int4_bloom_ops",
                "n_distinct_per_range: -1.5",
                "outside -1 to",
            ),
            (
                "int4_bloom_ops",
                "n_distinct_per_range: 2147483648",
                "outside -1 to",
            ),
            (
                "int4_bloom_ops",
                "false_positive_rate: 0.00009",
                "outside 0.0001 to 0.25",
            ),
            (
                "int4_bloom_ops",
                "false_positive_rate: 0.2501",
                "outside 0.0001 to 0.25",
            ),
            (
                "int4_bloom_ops",
                "false_positive_rate: 'nan'",
                "not a value",
            ),
            (
                "int4_bloom_ops",
                "false_positive_rate: 'inf'",
                "not a value",
            ),
            // A class that is no family's, or a schema's, takes none.
            (
                "int4_minmax_ops",
                "values_per_range: 16",
                "takes no options",
            ),
            (
                "ext.int4_bloom_ops",
                "false_positive_rate: 0.01",
                "takes no options",
            ),
        ] {
            let e = errors(&format!(
                "table: app.t\ncolumns:\n  a: {{type: integer}}\nindexes:\n  ix:\n    method: brin\n    \
                 keys:\n      - {{column: a, opclass: {class}, opclass_parameters: {{{parameters}}}}}\n"
            ));
            assert!(
                render(&e).contains(expected),
                "{class} {parameters}: {}",
                render(&e)
            );
        }
        let e = errors(
            "table: app.t\ncolumns:\n  a: {type: integer}\nindexes:\n  ix:\n    method: brin\n    \
             keys:\n      - {column: a, opclass_parameters: {values_per_range: 8}}\n",
        );
        assert!(
            render(&e).contains("names its `opclass:`"),
            "{}",
            render(&e)
        );
        for (parameter, value) in [
            ("fillfactor", "70"),
            ("pages_per_range", "0"),
            ("pages_per_range", "131073"),
        ] {
            let e = errors(&format!(
                "table: app.t\ncolumns:\n  a: {{type: integer}}\nindexes:\n  ix:\n    method: brin\n    \
                 columns: [a]\n    storage_parameters: {{{parameter}: {value}}}\n"
            ));
            assert!(
                render(&e).contains(parameter),
                "{parameter}={value}: {}",
                render(&e)
            );
        }
    }

    /// GiST loads as a method; the methods that belong to later parts of #2449 are
    /// still refused at load, naming what was written.
    #[test]
    fn gist_loads_and_spgist_and_hash_are_refused_by_name() {
        let t = load(
            "table: app.t\ncolumns:\n  a: {type: tsvector}\nindexes:\n  ix:\n    method: gist\n    columns: [a]\n",
        );
        assert_eq!(t.table.indexes["ix"].method, pbps_model::IndexMethod::Gist);
        for method in ["spgist", "hash"] {
            let e = errors(&format!(
                "table: app.t\ncolumns:\n  a: {{type: text}}\nindexes:\n  ix:\n    method: {method}\n    columns: [a]\n"
            ));
            assert!(render(&e).contains(method), "{method}: {}", render(&e));
        }
    }

    const EXCLUDED: &str = "table: app.t\ncolumns:\n  a: {type: integer}\n  b: {type: integer}\n  \
        ip: {type: inet}\n  note: {type: text}\nexclude:\n";

    /// An `exclude:` entry loads into the model with its method, keys, operators,
    /// payload, predicate, parameters and timing, and writes back as the same
    /// constraint (DEC-2448.3).
    #[test]
    fn an_exclusion_constraint_loads_and_writes_back() {
        let text = format!(
            "{EXCLUDED}  no_overlap:\n    method: gist\n    keys:\n      \
             - {{expression: \"int4range(a, b, '[)')\", operator: \"&&\"}}\n      \
             - {{column: ip, opclass: inet_ops, operator: pg_catalog.&&}}\n    include: [note]\n    \
             where: a > 0\n    storage_parameters: {{fillfactor: 70}}\n    deferrable: true\n    \
             initially: deferred\n  one_per_a:\n    method: btree\n    keys:\n      - {{column: a, operator: \"=\"}}\n"
        );
        let t = load(&text);
        let x = &t.table.exclude["no_overlap"];
        assert_eq!(x.method, pbps_model::IndexMethod::Gist);
        assert_eq!(x.keys.len(), 2);
        assert_eq!(
            x.keys[0].key.key.expression(),
            Some("int4range(a, b, '[)')")
        );
        assert_eq!(
            x.keys[1].key.opclass.as_ref().and_then(|c| c.as_bare()),
            Some("inet_ops")
        );
        assert_eq!(x.keys[1].operator.raw().to_string(), "&&");
        assert_eq!(x.include.len(), 1);
        assert_eq!(x.filter.as_deref(), Some("a > 0"));
        assert_eq!(x.storage_parameters["fillfactor"], "70");
        assert_eq!(x.timing, pbps_model::ExclusionTiming::DeferrableDeferred);
        assert_eq!(
            t.table.exclude["one_per_a"].timing,
            pbps_model::ExclusionTiming::Immediate
        );
        let written = fmt::render(&t.name, &t.table, &t.intents, t.strategy.as_ref());
        assert!(
            written.contains("exclude:") && written.contains("operator: \"&&\"")
                || written.contains("operator: '&&'")
                || written.contains("operator: &&"),
            "{written}"
        );
        assert_eq!(load(&written).table, t.table, "{written}");
        // `deferrable` alone is immediate until said otherwise.
        let t = load(&format!(
            "{EXCLUDED}  x:\n    method: btree\n    keys:\n      - {{column: a, operator: \"=\"}}\n    \
             deferrable: true\n"
        ));
        assert_eq!(
            t.table.exclude["x"].timing,
            pbps_model::ExclusionTiming::DeferrableImmediate
        );
    }

    /// Negative: everything an exclusion declaration cannot say is refused at load
    /// by name, never defaulted or ignored (DEC-2448.3).
    #[test]
    fn an_exclusion_constraint_that_cannot_be_held_is_refused_at_load() {
        let key = "    keys:\n      - {column: a, operator: \"=\"}\n";
        for (body, expected) in [
            // No default method: the engine's default is not GiST.
            (format!("  x:\n{key}"), "method"),
            ("  x:\n    method: btree\n".to_owned(), "keys"),
            (
                "  x:\n    method: btree\n    keys:\n      - {column: a}\n".to_owned(),
                "operator",
            ),
            (
                "  x:\n    method: btree\n    keys:\n      - {column: a, operator: \"ext.and\"}\n"
                    .to_owned(),
                "operator symbol",
            ),
            (
                "  x:\n    method: btree\n    keys:\n      - {column: a, operator: \"= ; DROP\"}\n"
                    .to_owned(),
                "operator symbol",
            ),
            (
                "  x:\n    method: btree\n    keys:\n      - {column: a, expression: \"b\", operator: \"=\"}\n"
                    .to_owned(),
                "not both",
            ),
            (format!("  x:\n    method: btree\n{key}    not_valid: true\n"), "not_valid"),
            (format!("  x:\n    method: btree\n{key}    enforced: false\n"), "enforced"),
            (
                format!("  x:\n    method: btree\n{key}    initially: deferred\n"),
                "not deferrable",
            ),
            (
                format!("  x:\n    method: btree\n{key}    storage_parameters: {{buffering: on}}\n"),
                "storage parameter",
            ),
        ] {
            let e = errors(&format!("{EXCLUDED}{body}"));
            assert!(render(&e).contains(expected), "{body}: {}", render(&e));
        }
    }

    /// Report every problem at once, rather than fix-one-run-again.
    #[test]
    fn multiple_errors_are_all_reported() {
        let e = errors(
            "table: dbo.t\ncolumns:\n  a:\n    type: \"int(\"\n  b:\n    type: \"varchar(\"\n",
        );
        assert_eq!(
            e.len(),
            2,
            "both type errors should be reported together: {}",
            render(&e)
        );
    }

    // ---- modules (ADR-0002) ----

    const A_VIEW: &str =
        "view: dbo.active_customer\ndefinition: |-\n  SELECT customer_id FROM dbo.customer\n";

    fn load_module(text: &str) -> LoadedModule {
        match load_module_str(Path::new("schema/dbo.v.yml"), text) {
            Ok(m) => m,
            Err(e) => panic!("expected the load to succeed, got: {}", render(&e)),
        }
    }

    #[test]
    fn the_leading_key_decides_the_kind_and_the_name() {
        let m = load_module(A_VIEW);
        assert_eq!(m.id.raw().to_string(), "dbo.active_customer");
        assert_eq!(m.module.kind, pbps_model::ModuleKind::View);
        assert_eq!(
            m.module.definition.trim(),
            "SELECT customer_id FROM dbo.customer"
        );
        assert!(m.id.attached_to().is_none());

        for (text, kind) in [
            (
                "procedure: dbo.p\ndefinition: AS SELECT 1\n",
                pbps_model::ModuleKind::Procedure,
            ),
            (
                "function: dbo.f\ndefinition: () RETURNS int AS BEGIN RETURN 1 END\n",
                pbps_model::ModuleKind::Function,
            ),
            (
                "trigger: dbo.t\non: dbo.customer\ndefinition: AFTER INSERT AS SELECT 1\n",
                pbps_model::ModuleKind::Trigger,
            ),
        ] {
            assert_eq!(load_module(text).module.kind, kind);
        }
    }

    /// The file keeps the two lines it always had — `trigger: app.audit` and
    /// `on: app.orders` — and they fold into one identity (ADR-0009 §1). No
    /// declaration written for the old model has to change.
    #[test]
    fn a_trigger_file_loads_to_an_identity_holding_its_table() {
        let m = load_module(
            "trigger: app.audit\non: app.orders\ndefinition: AFTER INSERT AS SELECT 1\n",
        );
        assert_eq!(
            m.id,
            pbps_model::ModuleId::Trigger {
                on: "app.orders".parse().unwrap(),
                name: "audit".to_owned()
            }
        );
        assert_eq!(m.id.raw().to_string(), "app.orders.audit");
        assert_eq!(m.id.attached_to().unwrap().raw().to_string(), "app.orders");
    }

    /// A trigger's schema is its table's — SQL Server puts it there and
    /// PostgreSQL gives it none — so two spellings that disagree are a
    /// declaration whose halves mean different things, not one to resolve
    /// silently.
    #[test]
    fn a_trigger_named_in_another_schema_than_its_table_is_refused() {
        let e = load_module_str(
            Path::new("m.yml"),
            "trigger: other.audit\non: app.orders\ndefinition: AFTER INSERT AS SELECT 1\n",
        )
        .expect_err("the two schemas disagree");
        assert!(render(&e).contains("lives in the schema"), "{}", render(&e));
        assert!(render(&e).contains("app.audit"), "{}", render(&e));
    }

    /// A signature in the name is a routine identity, and the argument types
    /// are lifted out of it — never parsed from `definition`, which keeps its
    /// parameter names, modes and defaults (ADR-0009 §1).
    #[test]
    fn a_function_declared_with_a_signature_loads_to_a_routine() {
        let m = load_module(
            "function: app.f(int, text)\ndefinition: (a integer, b text) RETURNS int AS $$ SELECT 1 $$\n",
        );
        let pbps_model::ModuleId::Routine(r) = &m.id else {
            panic!("not a routine: {:?}", m.id);
        };
        assert_eq!(r.name.raw().to_string(), "app.f");
        assert_eq!(
            r.args
                .iter()
                .map(|arg| arg.raw().to_owned())
                .collect::<Vec<_>>(),
            ["int", "text"]
        );
        assert_eq!(m.id.raw().to_string(), "app.f(int,text)");

        // And one that takes nothing keeps its parentheses: `app.g()` is a
        // routine, `app.g` is a name in the table namespace.
        let none = load_module("function: app.g()\ndefinition: () RETURNS int AS $$ SELECT 1 $$\n");
        assert!(matches!(none.id, pbps_model::ModuleId::Routine(_)));
        assert_eq!(none.id.raw().to_string(), "app.g()");
    }

    /// The one line that keeps the engine's default `EXECUTE` to `PUBLIC`
    /// (issue #318, ADR-0010 §5). Absent is the closed answer, so the common
    /// declaration needs nothing — and `false` says the same thing out loud,
    /// which a reader may want written down.
    #[test]
    fn a_routine_says_whether_public_may_execute_it_and_the_default_is_no() {
        let open = load_module(
            "function: app.f(int)\npublic_execute: true\ndefinition: (a integer) RETURNS int AS $$ SELECT 1 $$\n",
        );
        assert!(open.public_execute);
        for text in [
            "function: app.f(int)\ndefinition: (a integer) RETURNS int AS $$ SELECT 1 $$\n",
            "function: app.f(int)\npublic_execute: false\ndefinition: (a integer) RETURNS int AS $$ SELECT 1 $$\n",
        ] {
            assert!(!load_module(text).public_execute, "{text}");
        }
    }

    /// `revalidate: skip` on a routine (#2563 slice 3): the reason is held
    /// beside the module, never in it, so the module still compares equal to
    /// the one the catalog holds, and `fmt` writes it back as it was.
    #[test]
    fn a_routine_may_skip_revalidation_with_a_reason_that_fmt_keeps() {
        let text = "function: app.ok(text)\nrevalidate:\n  skip: old rows are grandfathered\n\
                    definition: (t text) RETURNS boolean AS $$ SELECT true $$\n";
        let m = load_module(text);
        assert_eq!(
            m.revalidate_skip.as_deref(),
            Some("old rows are grandfathered")
        );
        let plain = load_module(
            "function: app.ok(text)\ndefinition: (t text) RETURNS boolean AS $$ SELECT true $$\n",
        );
        assert_eq!(plain.revalidate_skip, None);
        assert_eq!(m.module, plain.module, "not part of what the module is");
        let rendered = render_module(
            &m.id,
            &m.module,
            &Default::default(),
            false,
            m.revalidate_skip.as_deref(),
        );
        assert_eq!(load_module(&rendered).revalidate_skip, m.revalidate_skip);
        assert_eq!(
            rendered,
            text.replace("definition: (t", "\ndefinition: |-\n  (t")
        );
    }

    /// Negative cases: no reason, an empty one, an unknown key, or a module
    /// that is not a routine. Each is refused rather than read as nothing.
    #[test]
    fn revalidate_needs_a_reason_and_a_routine() {
        for (text, expected) in [
            (
                "function: app.f()\nrevalidate:\n  skip: \"  \"\ndefinition: () RETURNS int AS $$ SELECT 1 $$\n",
                "needs a reason",
            ),
            (
                "function: app.f()\nrevalidate: {}\ndefinition: () RETURNS int AS $$ SELECT 1 $$\n",
                "skip",
            ),
            (
                "function: app.f()\nrevalidate:\n  skip: x\n  later: y\ndefinition: () RETURNS int AS $$ SELECT 1 $$\n",
                "later",
            ),
            (
                "view: app.v\nrevalidate:\n  skip: x\ndefinition: SELECT 1\n",
                "meaningless on a view",
            ),
        ] {
            let e = load_module_str(Path::new("m.yml"), text).expect_err(text);
            assert!(render(&e).contains(expected), "{text}: {}", render(&e));
        }
    }

    /// `public_execute:` on anything but a routine would read as a security
    /// control and do nothing: a view is selected from and a trigger is
    /// invoked by nobody, so neither has an `EXECUTE` privilege to leave
    /// standing. Refused, like `on:` on a view.
    #[test]
    fn only_a_routine_may_say_public_execute() {
        for text in [
            "view: dbo.v\npublic_execute: true\ndefinition: SELECT 1\n",
            "trigger: app.audit\non: app.orders\npublic_execute: false\ndefinition: AFTER INSERT AS SELECT 1\n",
        ] {
            let e = load_module_str(Path::new("m.yml"), text).expect_err(text);
            assert!(render(&e).contains("public_execute"), "{}", render(&e));
            assert!(
                render(&e).contains("procedure or a function"),
                "{}",
                render(&e)
            );
        }
        // And the two kinds that do have one are accepted.
        assert!(
            load_module(
                "procedure: app.p()\npublic_execute: true\ndefinition: () LANGUAGE sql AS $$ SELECT 1 $$\n"
            )
            .public_execute
        );
    }

    /// A view's `WITH SCHEMABINDING` is a key of its own, and absent means off
    /// (DEC-2329.1).
    #[test]
    fn a_view_declares_schemabinding_and_absent_means_off() {
        let bound = load_module("view: dbo.v\nschemabinding: true\ndefinition: SELECT 1\n");
        assert!(bound.module.options.schemabinding);
        for text in [
            "view: dbo.v\nschemabinding: false\ndefinition: SELECT 1\n",
            "view: dbo.v\ndefinition: SELECT 1\n",
        ] {
            assert!(!load_module(text).module.options.schemabinding, "{text}");
        }
    }

    /// A function states the option in its own header, and the other kinds have
    /// none: a `schemabinding:` key there would read as a guarantee and do
    /// nothing, so it is refused.
    #[test]
    fn only_a_view_may_say_schemabinding() {
        for (text, hint) in [
            (
                "function: dbo.f\nschemabinding: true\ndefinition: (@x int) RETURNS int AS BEGIN RETURN 1 END\n",
                "own header",
            ),
            (
                "procedure: dbo.p\nschemabinding: true\ndefinition: AS SELECT 1\n",
                "only a view",
            ),
            (
                "trigger: dbo.trg\non: dbo.t\nschemabinding: false\ndefinition: AFTER INSERT AS SELECT 1\n",
                "only a view",
            ),
        ] {
            let e = load_module_str(Path::new("m.yml"), text).expect_err(text);
            assert!(render(&e).contains("`schemabinding:`"), "{}", render(&e));
            assert!(render(&e).contains(hint), "{}", render(&e));
        }
    }

    /// An indexed view declares its indexes as a table does, and names the
    /// clustered one (DEC-2329.3); nothing but a view may.
    #[test]
    fn a_view_declares_indexes_and_only_a_view_may() {
        let m = load_module(
            "view: dbo.v\nschemabinding: true\nclustered: ux\nindexes:\n  ux: {columns: [id], unique: true}\n  ix: {columns: [a desc], include: [b]}\ndefinition: SELECT id, a, b FROM dbo.t\n",
        );
        let options = &m.module.options;
        assert_eq!(options.clustered.as_ref().map(|c| c.raw()), Some("ux"));
        assert_eq!(options.indexes.len(), 2);
        assert!(options.indexes[&pbps_model::ObjectLocalName::from("ux")].unique);
        assert!(options.indexes[&pbps_model::ObjectLocalName::from("ix")].columns[0].descending);
        for text in [
            "function: dbo.f\nindexes:\n  ux: {columns: [id]}\ndefinition: (@x int) RETURNS int AS BEGIN RETURN 1 END\n",
            "procedure: dbo.p\nclustered: ux\ndefinition: AS SELECT 1\n",
        ] {
            let e = load_module_str(Path::new("m.yml"), text).expect_err(text);
            assert!(
                render(&e).contains("only a view can be indexed"),
                "{}",
                render(&e)
            );
        }
    }

    /// `on:` on anything but a trigger would read as if it did something.
    #[test]
    fn only_a_trigger_may_name_a_table_in_a_file() {
        let e = load_module_str(
            Path::new("m.yml"),
            "view: dbo.v\non: dbo.customer\ndefinition: SELECT 1\n",
        )
        .expect_err("a view has no table");
        assert!(render(&e).contains("only a trigger"), "{}", render(&e));
    }

    /// A file has to be one object. Two leading keys is not a shape the tool
    /// can guess its way through, and guessing is what it exists not to do.
    #[test]
    fn a_file_declaring_two_objects_is_rejected() {
        let e = load_module_str(
            Path::new("m.yml"),
            "view: dbo.v\nprocedure: dbo.p\ndefinition: AS SELECT 1\n",
        )
        .expect_err("two leading keys must not load");
        assert!(render(&e).contains("2 objects at once"), "{}", render(&e));
    }

    #[test]
    fn a_file_with_no_leading_key_says_which_keys_exist() {
        let e = load_file_str(Path::new("m.yml"), "definition: AS SELECT 1\n")
            .expect_err("a file with no leading key must not load");
        assert!(render(&e).contains("`view:`"), "{}", render(&e));
    }

    #[test]
    fn a_misspelled_module_field_is_rejected() {
        let e = load_module_str(Path::new("m.yml"), "view: dbo.v\ndefinitoin: SELECT 1\n")
            .expect_err("a typo must not load");
        assert!(render(&e).contains("definitoin"), "{}", render(&e));
    }

    /// The dispatch reads the leading key in a pass of its own, so a typo
    /// inside a table file is reported as a table problem — not as a module
    /// missing its `definition:`.
    #[test]
    fn dispatch_reports_the_error_of_the_kind_that_was_declared() {
        let e = load_file_str(
            Path::new("t.yml"),
            "table: dbo.t\ncolunms:\n  a: {type: int}\n",
        )
        .expect_err("a typo must not load");
        assert!(render(&e).contains("colunms"), "{}", render(&e));
        assert!(!render(&e).contains("definition"), "{}", render(&e));
    }

    // ---- directory loading ----

    #[test]
    fn directory_load_merges_tables_and_rejects_duplicates() {
        let dir = std::env::temp_dir().join(format!("pbps-load-{}", std::process::id()));
        let nested = dir.join("raw");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::write(
            dir.join("a.yml"),
            "table: dbo.customer\ncolumns:\n  a: {type: int}\n",
        )
        .unwrap();
        std::fs::write(
            nested.join("b.yaml"),
            "table: dbo.region\ncolumns:\n  a: {type: int}\n",
        )
        .unwrap();

        std::fs::write(nested.join("v.yml"), A_VIEW).unwrap();

        let loaded = load_schema_dir(&dir).unwrap();
        assert_eq!(
            loaded.schema.tables.len(),
            2,
            "subdirectories should be scanned recursively"
        );
        assert_eq!(
            loaded.schema.modules.len(),
            1,
            "modules load from the same directory as tables"
        );

        // A view named after a table loads here and is refused by the
        // dialect, not by the loader: whether the two share a namespace is
        // the engine's answer (ADR-0009 §1), and on PostgreSQL a table
        // `dbo.customer` and a function `dbo.customer(int)` are two objects.
        // `pbps_dialect::check_module_names` is where the refusal lives now,
        // and `a_module_named_after_a_table_is_refused` in the CLI's flow
        // tests holds `validate` to still making it.
        std::fs::write(
            dir.join("clash.yml"),
            "view: dbo.customer\ndefinition: SELECT 1\n",
        )
        .unwrap();
        let with_clash = load_schema_dir(&dir).expect("the loader has no namespace rule");
        assert_eq!(with_clash.schema.tables.len(), 2);
        assert_eq!(with_clash.schema.modules.len(), 2);
        std::fs::remove_file(dir.join("clash.yml")).unwrap();

        // Two files declaring one module, though, is the loader's own
        // question, and the answer does not depend on any engine.
        std::fs::write(
            dir.join("v2.yml"),
            "view: dbo.active_customer\ndefinition: SELECT 2\n",
        )
        .unwrap();
        let e = load_schema_dir(&dir).unwrap_err();
        assert!(
            render(&e).contains("was already declared"),
            "{}",
            render(&e)
        );
        std::fs::remove_file(dir.join("v2.yml")).unwrap();

        // File names carry no meaning, so two files declaring one table must be
        // rejected.
        std::fs::write(
            dir.join("c.yml"),
            "table: dbo.customer\ncolumns:\n  a: {type: int}\n",
        )
        .unwrap();
        let e = load_schema_dir(&dir).unwrap_err();
        assert!(
            render(&e).contains("was already declared"),
            "{}",
            render(&e)
        );

        std::fs::remove_dir_all(&dir).unwrap();
    }

    // ---- roles (ADR-0005) ----

    const A_ROLE: &str = "role: app_reader\ndescription: Read-only access\n\ngrants:\n  dbo.customer: [select, view-definition]\n  \"schema::app\": [execute]\n";

    #[test]
    fn a_role_file_loads_and_renders_canonically() {
        let f = load_file_str(Path::new("schema/app_reader.role.yml"), A_ROLE).unwrap();
        let LoadedFile::Role(r) = f else {
            panic!("not a role: {f:?}");
        };
        assert_eq!(r.name, "app_reader".into());
        assert_eq!(
            r.role.description.as_ref().map(pbps_model::Text::raw),
            Some("Read-only access")
        );
        let customer = &r.role.grants[&"dbo.customer".parse().unwrap()];
        assert!(customer.contains(&pbps_model::Permission::ViewDefinition));
        assert!(r.intents.is_empty());
        // Sorted on the way out, so declaration order never shows as a diff.
        assert_eq!(
            render_role(&r.name, &r.role, &[], &Default::default()),
            A_ROLE
        );
    }

    #[test]
    fn a_role_rename_is_intent_not_state_and_survives_fmt_while_pending() {
        let text = "role: app_reader\nrenamed_from: reader\n";
        let f = load_file_str(Path::new("r.yml"), text).unwrap();
        let LoadedFile::Role(r) = f else {
            panic!("not a role: {f:?}");
        };
        assert_eq!(
            r.intents,
            vec![Intent::RenameRole {
                from: "reader".into(),
                to: "app_reader".into()
            }]
        );
        assert_eq!(r.role, pbps_model::Role::default());
        assert_eq!(
            render_role(&r.name, &r.role, &r.intents, &Default::default()),
            text
        );
        assert_eq!(
            render_role(&r.name, &r.role, &[], &Default::default()),
            "role: app_reader\n"
        );
    }

    /// Files already parsed load as the same project as their texts do, with the
    /// same cross-file refusals.
    #[test]
    fn parsed_files_load_as_their_texts_do_and_a_duplicate_is_still_refused() {
        let texts = [
            ("a.yml", "table: app.a\ncolumns:\n  id: {type: integer}\n"),
            ("b.yml", "table: app.b\ncolumns:\n  id: {type: integer}\n"),
        ];
        let parsed = |texts: &[(&str, &str)]| -> Vec<(std::path::PathBuf, LoadedFile)> {
            texts
                .iter()
                .map(|(name, text)| {
                    let path = std::path::PathBuf::from(name);
                    let file = load_file_str(&path, text).unwrap();
                    (path, file)
                })
                .collect()
        };
        let from_texts = load_schema_files(
            &texts.map(|(name, text)| (std::path::PathBuf::from(name), text.to_owned())),
        )
        .unwrap();
        let files = parsed(&texts);
        let from_parsed =
            load_schema_parsed(files.iter().map(|(path, file)| (path.as_path(), file))).unwrap();
        assert_eq!(from_parsed.schema, from_texts.schema);
        assert_eq!(from_parsed.sources, from_texts.sources);

        let twice = parsed(&[texts[0], ("c.yml", texts[0].1)]);
        let refused = load_schema_parsed(twice.iter().map(|(path, file)| (path.as_path(), file)))
            .unwrap_err();
        assert!(refused[0].to_string().contains("already declared"));
    }

    /// A `sequence:` file is told by its leading key, loads into `Schema.sequences` with its
    /// source recorded, and the same sequence in two files is one declaration twice. A key
    /// the model has nowhere to put is refused (the counter above all).
    #[test]
    fn a_sequence_file_is_told_by_its_leading_key_and_declared_twice_is_refused() {
        let file = |name: &str, text: &str| (std::path::PathBuf::from(name), text.to_owned());
        let loaded = load_schema_files(&[
            file(
                "a.yml",
                "sequence: app.order_no\ntype: integer\nstart: 100\n",
            ),
            file("b.yml", "table: app.t\ncolumns:\n  id: {type: integer}\n"),
        ])
        .unwrap();
        let name: pbps_model::ObjectName = "app.order_no".parse().unwrap();
        assert_eq!(loaded.schema.sequences[&name].start, 100);
        assert!(
            loaded
                .sources
                .contains_key(&pbps_model::diagnostic::Declaration::Sequence(name.clone()))
        );
        assert_eq!(loaded.schema.tables.len(), 1);
        let twice = load_schema_files(&[
            file("a.yml", "sequence: app.order_no\n"),
            file("c.yml", "sequence: app.order_no\nstart: 5\n"),
        ])
        .unwrap_err();
        assert!(
            twice[0].to_string().contains("sequence `app.order_no`")
                && twice[0].to_string().contains("already declared"),
            "{twice:?}"
        );
        // Negative: the counter has no field, so a file that sets it is refused by name.
        let errs =
            load_file_str(Path::new("s.yml"), "sequence: app.s\nlast_value: 7\n").unwrap_err();
        assert!(errs[0].to_string().contains("last_value"), "{errs:?}");
    }

    #[test]
    fn a_role_with_a_dotted_name_loads_and_an_unknown_permission_is_refused() {
        // `[app.reader]` is a legal principal name; a role is not in a
        // schema, but the dot is the name's, and `pull` writes it back as is.
        let f = load_file_str(Path::new("r.yml"), "role: app.reader\n").unwrap();
        match f {
            LoadedFile::Role(r) => assert_eq!(r.name, "app.reader".into()),
            other @ (LoadedFile::Table(_)
            | LoadedFile::Module(_)
            | LoadedFile::Extension(_)
            | LoadedFile::Type(_)
            | LoadedFile::Search(_)
            | LoadedFile::Sequence(_)
            | LoadedFile::Dependency(_)) => {
                panic!("not a role: {other:?}")
            }
        }
        let errs = load_file_str(Path::new("r.yml"), "role: r\ngrants:\n  dbo.t: [control]\n")
            .unwrap_err();
        assert!(errs[0].to_string().contains("control"), "{errs:?}");
        let errs =
            load_file_str(Path::new("r.yml"), "role: r\ngrants:\n  dbo.t: []\n").unwrap_err();
        assert!(errs[0].to_string().contains("no permission"), "{errs:?}");
        let errs =
            load_file_str(Path::new("r.yml"), "role: r\ngrants:\n  t: [select]\n").unwrap_err();
        assert!(errs[0].to_string().contains("grant target"), "{errs:?}");
    }

    /// Two spellings of one target are one map key once parsed, and the
    /// map kept whichever came last: `select` on `SCHEMA::app` vanished
    /// behind `execute` on `schema::app`, and the next connected plan
    /// revoked it (DECISIONS 126).
    ///
    /// Only the prefix has two spellings. 126 counted surrounding whitespace
    /// as a third, and the engine disagrees: measured, `[ app]` and `[app]`
    /// are two schemas, so those are two targets and the case below asserts
    /// they both survive (DECISIONS 178).
    #[test]
    fn two_spellings_of_one_grant_target_are_refused_not_merged() {
        // The prefix is the only part with two spellings.
        let (a, b) = ("SCHEMA::app", "schema::app");
        let text = format!("role: r\ngrants:\n  \"{a}\": [select]\n  \"{b}\": [execute]\n");
        let errs = load_file_str(Path::new("r.yml"), &text).unwrap_err();
        let rendered = render(&errs);
        assert!(
            rendered.contains("name the same grant target"),
            "{a} / {b}: {rendered}"
        );
        // And a target whose name differs only by padding is a *different*
        // securable, so both are kept with their own permissions.
        let loaded = load_file_str(
            Path::new("r.yml"),
            "role: r\ngrants:\n  \"schema:: app\": [select]\n  \"schema::app\": [execute]\n",
        )
        .expect("two schemas, not two spellings of one");
        let LoadedFile::Role(role) = loaded else {
            panic!("a role file");
        };
        assert_eq!(role.role.grants.len(), 2, "{:?}", role.role.grants);

        // One spelling, twice, is the YAML duplicate the parser refuses.
        let errs = load_file_str(
            Path::new("r.yml"),
            "role: r\ngrants:\n  dbo.t: [select]\n  dbo.t: [execute]\n",
        )
        .unwrap_err();
        assert!(render(&errs).contains("duplicate"), "{}", render(&errs));
    }

    #[test]
    fn two_files_declaring_one_role_are_refused_but_a_role_may_share_a_tables_word() {
        let dir = std::env::temp_dir().join(format!("pbps-load-roles-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.yml"), "role: customer\n").unwrap();
        std::fs::write(
            dir.join("b.yml"),
            "table: dbo.customer\ncolumns:\n  id: {type: int}\n",
        )
        .unwrap();
        let loaded = load_schema_dir(&dir).unwrap();
        assert!(loaded.schema.roles.contains_key("customer"));
        assert!(loaded.schema.tables.len() == 1);

        std::fs::write(dir.join("c.yml"), "role: customer\n").unwrap();
        let errs = load_schema_dir(&dir).unwrap_err();
        assert!(errs[0].to_string().contains("already declared"), "{errs:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod source_index_tests {
    use super::*;
    use pbps_model::diagnostic::Declaration;
    #[test]
    fn checked_loading_preserves_actual_paths_without_reconstructing_names() {
        let dir = std::env::temp_dir().join(format!("pbps-source-index-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let table = dir.as_path().join("unrelated-file.yml");
        let module = dir.as_path().join("another-name.yaml");
        std::fs::write(&table, "table: app.t\ncolumns:\n  id: {type: int}\n").unwrap();
        std::fs::write(&module, "view: app.v\ndefinition: SELECT 1 AS n\n").unwrap();
        let loaded = load_schema_dir(dir.as_path()).unwrap();
        assert_eq!(
            loaded.sources[&Declaration::Table("app.t".parse().unwrap())],
            table
        );
        assert_eq!(
            loaded.sources[&Declaration::Module("app.v".parse().unwrap())],
            module
        );
        assert_eq!(loaded.sources.len(), 2);
        std::fs::write(
            dir.as_path().join("duplicate.yml"),
            "view: app.v\ndefinition: SELECT 2 AS n\n",
        )
        .unwrap();
        assert!(load_schema_dir(dir.as_path()).is_err());
        assert!(Loaded::default().sources.is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[cfg(test)]
mod depends_on_tests;
#[cfg(test)]
mod object_ref_tests;

pub use declared::{DeclaredFile, DeclaredPathError, DeclaredPaths};
pub use project::{DatabaseDirs, LoadedDatabases, ProjectLoadError, load_databases, read_ids_tree};
