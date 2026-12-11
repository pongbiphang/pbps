//! Safe, deterministic filenames for generated declarations.
//!
//! Declaration filenames carry no meaning to the loader, but generated names
//! still need three properties: ordinary identifiers should stay readable,
//! different database names must not collide, and no legal quoted identifier
//! may become a path component. In particular, SQL Server accepts `/` and `..`
//! inside quoted identifiers; joining either spelling directly would let a pull
//! or init write outside `schema/`.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use anyhow::bail;
use pbps_model::kinds::{self, SchemaKind};
use pbps_model::{ModuleKind, ObjectName};
use sha2::{Digest as _, Sha256};

/// Leaves the common case readable and percent-encodes every byte that could
/// make the component ambiguous or meaningful to a filesystem.
fn component(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-') {
            out.push(char::from(*byte));
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

/// Windows resolves these stems as devices even with an extension appended, so
/// `CON.customer.yml` cannot be created there. They are legal quoted SQL Server
/// schema names, and only the leading stem is interpreted, so the escape is
/// applied to the schema component alone.
///
/// The first byte is percent-encoded rather than prefixed: `component` emits
/// `%` only for bytes outside its safe alphabet, and the escaped byte is
/// alphanumeric, so no other identifier can encode to the same string. The
/// escape is unconditional — declarations are written into git and must resolve
/// to the same filename on every platform that checks the repository out.
fn escape_reserved_stem(encoded: String) -> String {
    const RESERVED: [&str; 24] = [
        "CON", "PRN", "AUX", "NUL", "COM0", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7",
        "COM8", "COM9", "LPT0", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8",
        "LPT9",
    ];
    if !RESERVED.iter().any(|r| encoded.eq_ignore_ascii_case(r)) {
        return encoded;
    }
    let (first, rest) = encoded.split_at(1);
    format!("%{:02X}{rest}", first.as_bytes()[0])
}

/// The file a role is written to: `roles/<name>.yml`, with the same encoding
/// as an object name's components and the same hashed fallback.
///
/// A directory of its own, not a suffix. `<name>.role.yml` was the first
/// cut, and a table `app_reader.role` produces exactly `app_reader.role.yml`,
/// so `pull` wrote the role over the table without a word. No table file is
/// ever written under `roles/` (a table's file is `<schema>.<name>.yml` at
/// the top), so the two can no longer name one path. The loader reads
/// every `.yml` under the schema directory and tells a role by its content,
/// so a hand-written role file elsewhere still loads.
pub fn role_path(dir: &Path, name: &pbps_model::RoleName) -> anyhow::Result<PathBuf> {
    let readable = format!("{}.yml", escape_reserved_stem(component(name.raw())));
    let file = if readable.len() <= NAME_BUDGET {
        readable
    } else {
        let stem = hashed_stem(&[name.raw().as_bytes(), b"\0role"]);
        format!("{stem}.yml")
    };
    let roles = dir.join("roles");
    let path = roles.join(&file);
    if path.parent() != Some(roles.as_path()) {
        bail!("refusing to write `{file}` outside `{}`", roles.display());
    }
    Ok(path)
}

pub fn extension_path(dir: &Path, name: &pbps_model::ObjectLocalName) -> PathBuf {
    let encoded = escape_reserved_stem(component(name.raw()));
    dir.join("extensions").join(format!("{encoded}.yml"))
}

/// The longest file name the tree writes for a name it derives. A file name may
/// be 255 bytes on the common filesystems; the margin leaves room for a suffix
/// added later (`.json` beside a `.yml`, a numbered aside).
pub(crate) const NAME_BUDGET: usize = 240;

/// `~pbps-<sha256 hex>`: the stem a name too long for [`NAME_BUDGET`] falls back
/// to. `parts` are hashed as one byte string, so a caller keeps its own domain
/// tag and separators. `~` is deliberately outside `component`'s safe alphabet
/// (a literal one becomes `%7E`) and the identity-tree asides replace it, so no
/// readable name can ever occupy this namespace.
pub(crate) fn hashed_stem(parts: &[&[u8]]) -> String {
    format!("~pbps-{}", digest_hex(parts))
}

/// The SHA-256 of `parts` taken as one byte string, in lower-case hex (64
/// characters). The one hasher of every name the tree derives from another.
pub(crate) fn digest_hex(parts: &[&[u8]]) -> String {
    let mut hasher = Sha256::new();
    for part in parts {
        hasher.update(part);
    }
    format!("{:x}", hasher.finalize())
}

fn filename(name: &ObjectName, kind: Option<ModuleKind>) -> String {
    filename_of(&name.schema, &name.name, kind)
}

pub fn type_path(dir: &Path, name: &pbps_model::TypeRef) -> anyhow::Result<PathBuf> {
    let readable = format!(
        "{}.{}.type.yml",
        escape_reserved_stem(component(name.schema())),
        component(name.name())
    );
    let file = if readable.len() <= NAME_BUDGET {
        readable
    } else {
        let raw = name.raw().to_string();
        format!("{}.type.yml", hashed_stem(&[raw.as_bytes(), b"\0type"]))
    };
    Ok(dir.join(file))
}

/// The file a text search object is written to: `<schema>.<name>.textsearch-config.yml`
/// or `.textsearch-dictionary.yml` (#2728). The kind is in the name because a
/// configuration and a dictionary commonly share one.
pub fn search_path(dir: &Path, name: &pbps_model::SearchRef) -> anyhow::Result<PathBuf> {
    let suffix = match name.kind {
        pbps_model::SearchKind::Config => "textsearch-config.yml",
        pbps_model::SearchKind::Dictionary => "textsearch-dictionary.yml",
    };
    let readable = format!(
        "{}.{}.{suffix}",
        escape_reserved_stem(component(name.name.schema())),
        component(name.name.name())
    );
    let file = if readable.len() <= NAME_BUDGET {
        readable
    } else {
        let raw = name.raw().to_string();
        format!("{}.{suffix}", hashed_stem(&[raw.as_bytes(), b"\0search"]))
    };
    Ok(dir.join(file))
}

/// The file a standalone sequence is written to: `<schema>.<name>.sequence.yml` (#2721).
/// A table of the same name would be `<schema>.<name>.yml`, and the dot inside a name is
/// encoded, so no table and no sequence can be written to one path.
pub fn sequence_path(dir: &Path, name: &ObjectName) -> anyhow::Result<PathBuf> {
    let readable = format!(
        "{}.{}.sequence.yml",
        escape_reserved_stem(component(&name.schema)),
        component(&name.name)
    );
    let file = if readable.len() <= 240 {
        readable
    } else {
        let mut hasher = Sha256::new();
        hasher.update(name.raw().to_string().as_bytes());
        hasher.update(b"\0sequence");
        format!("~pbps-{:x}.sequence.yml", hasher.finalize())
    };
    Ok(dir.join(file))
}

/// The file a module is written to, under its whole identity.
///
/// The whole identity, because anything less lets `pull` write one
/// declaration over another (ADR-0009 §1, DECISIONS 200). A routine carries
/// its argument types — `app.f(integer)` and `app.f(text)` are two
/// declarations — and a trigger carries its table, because `audit` on
/// `app.orders` and `audit` on `app.customers` are two more. `component`
/// percent-encodes the parentheses, commas and the separating dot, so the
/// name stays one path component.
pub fn module_path(
    directory: &Path,
    id: &pbps_model::ModuleId,
    kind: ModuleKind,
) -> anyhow::Result<PathBuf> {
    let name = id.object_name();
    let stem = match id {
        pbps_model::ModuleId::Named(n) => n.name.clone(),
        pbps_model::ModuleId::Routine(r) => {
            let spelled: Vec<String> = r.args.iter().map(|arg| arg.raw().to_owned()).collect();
            format!("{}({})", r.name.name, spelled.join(","))
        }
        // The table's own name only: its schema is `name.schema`, which the
        // filename already carries, and repeating it would make
        // `app.app.orders.audit`.
        pbps_model::ModuleId::Trigger { on, name } => format!("{}.{}", on.name, name),
    };
    let path = directory.join(filename_of(&name.schema, &stem, Some(kind)));
    if path.parent() != Some(directory) {
        bail!(
            "generated declaration path for `{id}` escaped `{}`",
            directory.display(),
            id = id.shown()
        );
    }
    Ok(path)
}

fn filename_of(schema: &str, name: &str, kind: Option<ModuleKind>) -> String {
    let kind_suffix = kind.map(|k| format!(".{}", k.as_str())).unwrap_or_default();
    let readable = format!(
        "{}.{}{}.yml",
        escape_reserved_stem(component(schema)),
        component(name),
        kind_suffix
    );
    // SQL Server identifiers can be long Unicode strings. Percent-encoding all
    // their bytes may exceed a filesystem's 255-byte filename limit; in that
    // rare case a full SHA-256 keeps the name deterministic and collision-safe.
    if readable.len() <= NAME_BUDGET {
        return readable;
    }

    let kind_name = kind.map(ModuleKind::as_str).unwrap_or("table");
    // `~` is deliberately outside `component`'s safe alphabet (a literal one
    // becomes `%7E`), so no readable schema/object pair can ever occupy this
    // hashed namespace.
    let stem = hashed_stem(&[
        schema.as_bytes(),
        b"\0",
        name.as_bytes(),
        b"\0",
        kind_name.as_bytes(),
    ]);
    format!("{stem}{kind_suffix}.yml")
}

/// Returns a declaration path whose parent is exactly `directory`.
pub fn path(
    directory: &Path,
    name: &ObjectName,
    kind: Option<ModuleKind>,
) -> anyhow::Result<PathBuf> {
    let path = directory.join(filename(name, kind));
    if path.parent() != Some(directory) {
        // This should be unreachable because `filename` emits one encoded
        // component. Keep the check at the write boundary: a later refactor of
        // the encoding must fail closed instead of reopening path traversal.
        bail!(
            "generated declaration path for `{name}` escaped `{}`",
            directory.display(),
            name = name.shown()
        );
    }
    Ok(path)
}

/// Where the declarations of one kind are written, and what a human calls
/// each of them.
///
/// Answered once per kind, so that [`paths_of`] walks every kind a schema
/// holds: a kind with no answer here does not compile, where a loop that was
/// not told about it wrote its files without checking their names (#2878).
trait Files: SchemaKind {
    fn files(
        directory: &Path,
        objects: &BTreeMap<Self::Key, Self::Value>,
        out: &mut Vec<(String, PathBuf)>,
    ) -> anyhow::Result<()>;
}

impl Files for kinds::Extensions {
    fn files(
        directory: &Path,
        objects: &BTreeMap<Self::Key, Self::Value>,
        out: &mut Vec<(String, PathBuf)>,
    ) -> anyhow::Result<()> {
        for name in objects.keys() {
            out.push((
                format!("extension {}", name.shown()),
                extension_path(directory, name),
            ));
        }
        Ok(())
    }
}

impl Files for kinds::Types {
    fn files(
        directory: &Path,
        objects: &BTreeMap<Self::Key, Self::Value>,
        out: &mut Vec<(String, PathBuf)>,
    ) -> anyhow::Result<()> {
        for name in objects.keys() {
            out.push((
                format!("type {}", name.shown()),
                type_path(directory, name)?,
            ));
        }
        Ok(())
    }
}

impl Files for kinds::Search {
    fn files(
        directory: &Path,
        objects: &BTreeMap<Self::Key, Self::Value>,
        out: &mut Vec<(String, PathBuf)>,
    ) -> anyhow::Result<()> {
        for name in objects.keys() {
            out.push((name.shown().to_string(), search_path(directory, name)?));
        }
        Ok(())
    }
}

impl Files for kinds::Sequences {
    fn files(
        directory: &Path,
        objects: &BTreeMap<Self::Key, Self::Value>,
        out: &mut Vec<(String, PathBuf)>,
    ) -> anyhow::Result<()> {
        for name in objects.keys() {
            out.push((
                format!("sequence {}", name.shown()),
                sequence_path(directory, name)?,
            ));
        }
        Ok(())
    }
}

impl Files for kinds::Tables {
    fn files(
        directory: &Path,
        objects: &BTreeMap<Self::Key, Self::Value>,
        out: &mut Vec<(String, PathBuf)>,
    ) -> anyhow::Result<()> {
        // A partition is written in its parent's file, not one of its own
        // (#1170).
        for (name, table) in objects {
            if table.partition_of.is_some() {
                continue;
            }
            out.push((
                name.shown().to_string(),
                path(directory, &name.clone(), None)?,
            ));
        }
        Ok(())
    }
}

impl Files for kinds::Modules {
    fn files(
        directory: &Path,
        objects: &BTreeMap<Self::Key, Self::Value>,
        out: &mut Vec<(String, PathBuf)>,
    ) -> anyhow::Result<()> {
        for (id, module) in objects {
            out.push((
                format!("{id} ({})", module.kind.as_str(), id = id.shown()),
                module_path(directory, id, module.kind)?,
            ));
        }
        Ok(())
    }
}

impl Files for kinds::Roles {
    fn files(
        directory: &Path,
        objects: &BTreeMap<Self::Key, Self::Value>,
        out: &mut Vec<(String, PathBuf)>,
    ) -> anyhow::Result<()> {
        for name in objects.keys() {
            out.push((
                format!("role {name}", name = name.shown(),),
                role_path(directory, name)?,
            ));
        }
        Ok(())
    }
}

/// Every file a schema's declarations are written to, each under the name a
/// human calls the thing.
pub fn paths_of(
    directory: &Path,
    schema: &pbps_model::Schema,
) -> anyhow::Result<Vec<(String, PathBuf)>> {
    let mut out = Vec::new();
    pbps_model::each_kind!(|K| <K as Files>::files(directory, K::of(schema), &mut out)?);
    Ok(out)
}

/// Refuses two declarations whose files differ only in case or Unicode
/// normalisation, before either is written.
///
/// A case-sensitive database holds `Reader` beside `reader`, and their
/// encoded filenames differ only in case; on a case-insensitive filesystem
/// the second `pull` wrote over the first, with the identity file still
/// naming both — declarations that cannot round-trip, and nothing said. The
/// encoding cannot fix this by itself: a declaration is written into git and
/// has to resolve to the same file on every platform that checks the
/// repository out, so the refusal is unconditional rather than a property of
/// the filesystem underneath (DECISIONS 135). The key is the identity tree's
/// own ([`pbps_model::ids_check::portable_key`]), so a name that `pull` writes is
/// never one `validate` then refuses (DEC-3448.1).
pub fn refuse_folded_paths(paths: &[(String, PathBuf)]) -> anyhow::Result<()> {
    let mut by_folded: std::collections::BTreeMap<String, Vec<(&str, &Path)>> =
        std::collections::BTreeMap::new();
    for (label, path) in paths {
        by_folded
            .entry(pbps_model::ids_check::portable_key(&path.to_string_lossy()))
            .or_default()
            .push((label, path));
    }
    let clashing: Vec<String> = by_folded
        .iter()
        .filter(|(_, labels)| labels.len() > 1)
        .map(|(_, entries)| {
            let labels = entries.iter().map(|(label, _)| *label).collect::<Vec<_>>();
            let files = entries
                .iter()
                .map(|(_, path)| format!("`{}`", path.display()))
                .collect::<Vec<_>>();
            format!("{} -> {}", labels.join(", "), files.join(", "))
        })
        .collect();
    if !clashing.is_empty() {
        bail!(
            "{} declaration file name(s) differ only in case or Unicode normalisation, \
             and a filesystem that ignores either would keep one of each:\n  {}\n\
             Rename one side in the database, or declare only one of them.",
            clashing.len(),
            clashing.join("\n  ")
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A trigger's table is half of its identity (ADR-0009 §1), so two
    /// triggers named `audit` on different tables in one schema are two
    /// declarations. One filename for both would have `pull` write the second
    /// over the first, and the next plan would drop the trigger whose file
    /// vanished — the identity this phase added, undone on the way to disk.
    #[test]
    fn same_named_triggers_on_different_tables_get_different_files() {
        let dir = Path::new("/tmp/schema");
        let orders: pbps_model::ModuleId = "app.orders.audit".parse().unwrap();
        let customers: pbps_model::ModuleId = "app.customers.audit".parse().unwrap();
        let a = module_path(dir, &orders, ModuleKind::Trigger).unwrap();
        let b = module_path(dir, &customers, ModuleKind::Trigger).unwrap();
        assert_ne!(a, b, "one file for two triggers");
        // And the table is what distinguishes them, not a hash nobody can read
        // back to the declaration it came from.
        assert!(a.to_string_lossy().contains("orders"), "{}", a.display());
        assert!(b.to_string_lossy().contains("customers"), "{}", b.display());
    }

    /// A case-sensitive database holds `Reader` beside `reader`; the files
    /// they encode to differ only in case, and one filesystem in two keeps
    /// only one of them.
    #[test]
    fn two_declarations_whose_files_differ_only_in_case_are_refused() {
        let dir = Path::new("/tmp/schema");
        let mut schema = pbps_model::Schema::default();
        for name in ["dbo.Customer", "dbo.customer", "dbo.order"] {
            schema
                .tables
                .insert(name.parse().unwrap(), pbps_model::Table::default());
        }
        schema
            .roles
            .insert("Reader".to_owned().into(), pbps_model::Role::default());
        schema
            .roles
            .insert("reader".to_owned().into(), pbps_model::Role::default());
        for name in ["app.mood", "app.\"Mood\""] {
            schema.types.insert(
                name.parse().unwrap(),
                pbps_model::ManagedType::Enum { values: vec![] },
            );
        }

        let paths = paths_of(dir, &schema).unwrap();
        let err = refuse_folded_paths(&paths).unwrap_err().to_string();
        assert!(err.contains("3 declaration file name(s)"), "{err}");
        assert!(err.contains("dbo.Customer, dbo.customer"), "{err}");
        assert!(err.contains("role Reader, role reader"), "{err}");
        assert!(
            err.contains("app.mood.type.yml") && err.contains("app.Mood.type.yml"),
            "{err}"
        );
        // The one that collides with nothing is not named.
        assert!(!err.contains("dbo.order"), "{err}");

        // And the ordinary case says nothing: a role and a table of one name
        // live in different directories, and always did.
        let mut plain = pbps_model::Schema::default();
        plain
            .tables
            .insert("dbo.reader".parse().unwrap(), pbps_model::Table::default());
        plain
            .roles
            .insert("reader".to_owned().into(), pbps_model::Role::default());
        refuse_folded_paths(&paths_of(dir, &plain).unwrap()).expect("no collision");
    }

    /// The key is the identity tree's, so two files that only a normalising
    /// filesystem joins are refused like a case pair. `pull` percent-encodes
    /// every non-ASCII byte of a name, so its own names never meet this; the
    /// directory they sit in is the user's, and the function is given paths.
    #[test]
    fn two_files_differing_only_in_unicode_normalisation_are_refused() {
        let pair = |a: &str, b: &str| {
            [a, b].map(|stem| {
                (
                    stem.to_owned(),
                    Path::new("schema").join(format!("{stem}.yml")),
                )
            })
        };
        let err = refuse_folded_paths(&pair("\u{e9}", "e\u{301}"))
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("1 declaration file name(s) differ only in case or Unicode normalisation"),
            "{err}"
        );
        // A different letter is a different file everywhere.
        refuse_folded_paths(&pair("\u{e9}", "e")).expect("no collision");
    }

    /// `app_reader.role` is a legal table name whose file used to be the
    /// role `app_reader`'s file; `pull` then wrote one over the other.
    /// The walk is over every kind and in the order a schema is written
    /// out, so the labels of a collision read in that order (#2878).
    #[test]
    fn the_files_of_every_kind_are_listed_in_the_order_a_schema_is_written() {
        let dir = Path::new("schema");
        let mut schema = pbps_model::Schema::default();
        schema
            .roles
            .insert("reader".to_owned().into(), pbps_model::Role::default());
        schema
            .tables
            .insert("dbo.t".parse().unwrap(), pbps_model::Table::default());
        schema.types.insert(
            "app.mood".parse().unwrap(),
            pbps_model::ManagedType::Enum { values: vec![] },
        );
        schema.extensions.insert(
            pbps_model::name::ObjectLocalName::new("citext"),
            pbps_model::Extension {
                schema: "public".into(),
                version: "1.6".into(),
            },
        );
        let labels: Vec<String> = paths_of(dir, &schema)
            .unwrap()
            .into_iter()
            .map(|(label, _)| label)
            .collect();
        assert_eq!(
            labels,
            ["extension citext", "type app.mood", "dbo.t", "role reader"]
        );
        // A kind with nothing in it lists nothing, and an empty schema no file.
        assert!(
            paths_of(dir, &pbps_model::Schema::default())
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn a_role_file_cannot_share_a_path_with_any_table_file() {
        let dir = Path::new("schema");
        let role = role_path(dir, &pbps_model::RoleName::from("app_reader")).unwrap();
        assert_eq!(role, dir.join("roles").join("app_reader.yml"));
        let table = path(dir, &"app_reader.role".parse().unwrap(), None).unwrap();
        assert_ne!(role, table);
        assert_eq!(table, dir.join("app_reader.role.yml"));
        // A role named after a table's file still lands beside the roles.
        let role = role_path(dir, &pbps_model::RoleName::from("dbo.customer")).unwrap();
        assert!(role.starts_with(dir.join("roles")), "{}", role.display());
    }

    #[test]
    fn ordinary_names_stay_readable() {
        let dir = Path::new("schema");
        assert_eq!(
            path(dir, &ObjectName::new("dbo", "customer"), None).unwrap(),
            dir.join("dbo.customer.yml")
        );
    }

    #[test]
    fn path_components_can_never_escape_the_declaration_directory() {
        let dir = Path::new("stage/schema");
        let name = ObjectName::new("../../existing", "../victim");
        let generated = path(dir, &name, Some(ModuleKind::View)).unwrap();
        assert_eq!(generated.parent(), Some(dir));
        assert_eq!(
            generated.file_name().unwrap().to_string_lossy(),
            "%2E%2E%2F%2E%2E%2Fexisting.%2E%2E%2Fvictim.view.yml"
        );
    }

    #[test]
    fn separators_inside_identifiers_do_not_create_filename_collisions() {
        let dir = Path::new("schema");
        let a = path(dir, &ObjectName::new("a.b", "c"), None).unwrap();
        let b = path(dir, &ObjectName::new("a", "b.c"), None).unwrap();
        assert_ne!(a, b);
    }

    #[test]
    fn long_identifiers_fit_in_one_filesystem_component() {
        let dir = Path::new("schema");
        let name = ObjectName::new("資料".repeat(128), "表".repeat(128));
        let generated = path(dir, &name, None).unwrap();
        assert!(generated.file_name().unwrap().len() <= NAME_BUDGET);
        assert_eq!(generated.parent(), Some(dir));
    }

    #[test]
    fn windows_device_stems_never_lead_a_generated_filename() {
        let dir = Path::new("schema");
        for reserved in ["CON", "con", "PRN", "AUX", "nul", "COM1", "lpt9"] {
            let generated = path(dir, &ObjectName::new(reserved, "customer"), None).unwrap();
            let stem = generated.file_name().unwrap().to_string_lossy().to_string();
            let leading = stem.split('.').next().unwrap().to_string();
            assert!(
                !leading.eq_ignore_ascii_case(reserved),
                "`{reserved}` still leads `{stem}`"
            );
            assert!(leading.starts_with('%'), "{stem}");
        }

        // The escape must not swallow names that merely start with a device
        // name, and must not collide with any other identifier: `%43` can only
        // come from this escape, because `C` is inside `component`'s alphabet.
        assert_eq!(
            path(dir, &ObjectName::new("CONTROL", "customer"), None).unwrap(),
            dir.join("CONTROL.customer.yml")
        );
        assert_eq!(
            path(dir, &ObjectName::new("CON", "customer"), None).unwrap(),
            dir.join("%43ON.customer.yml")
        );
        // Only the leading stem is interpreted by Windows, so an object named
        // after a device stays readable.
        assert_eq!(
            path(dir, &ObjectName::new("dbo", "CON"), None).unwrap(),
            dir.join("dbo.CON.yml")
        );
    }

    #[test]
    fn hashed_names_cannot_collide_with_the_readable_namespace() {
        let long = ObjectName::new("資料".repeat(128), "表".repeat(128));
        let hashed = filename(&long, Some(ModuleKind::View));
        assert!(hashed.starts_with("~pbps-"), "{hashed}");

        // Recreate the old collision shape: a table whose schema and name make
        // the hashed module filename when joined with dots. The leading `~` is
        // percent-encoded on the readable path, so the two stay distinct.
        let stem = hashed
            .strip_prefix('~')
            .unwrap()
            .strip_suffix(".view.yml")
            .unwrap();
        let readable = filename(&ObjectName::new(format!("~{stem}"), "view"), None);
        assert_ne!(hashed, readable);
        assert!(readable.starts_with("%7E"), "{readable}");
    }
    /// A sequence is written beside a table of its name under a path of its own, and a name
    /// too long for a file is hashed to a name that is still a sequence's (#2721).
    #[test]
    fn a_sequence_is_written_to_a_path_no_table_of_its_name_shares() {
        let dir = Path::new("schema");
        let name: ObjectName = "app.order_no".parse().unwrap();
        let sequence = sequence_path(dir, &name).unwrap();
        assert_eq!(sequence, dir.join("app.order_no.sequence.yml"));
        assert_ne!(sequence, path(dir, &name, None).unwrap());
        // Negative: a table whose own name ends in `.sequence` is another file, because the
        // dot inside a name is encoded.
        let table: ObjectName = ObjectName::new("app", "order_no.sequence");
        assert_ne!(path(dir, &table, None).unwrap(), sequence);
        let long: ObjectName = ObjectName::new("app", "n".repeat(240));
        let hashed = sequence_path(dir, &long).unwrap();
        assert!(
            hashed.to_string_lossy().ends_with(".sequence.yml"),
            "{hashed:?}"
        );
        assert!(hashed.file_name().unwrap().len() <= 240);
    }

    /// A configuration and a dictionary of one name are two files, the kind in the name, and a
    /// name too long for a file is hashed to a name that still tells the kinds apart (#2728).
    #[test]
    fn a_text_search_object_is_written_under_its_kind_as_well_as_its_name() {
        let dir = Path::new("schema");
        let of = |kind, name: &str| {
            search_path(
                dir,
                &pbps_model::SearchRef::new(kind, name.parse().unwrap()),
            )
            .unwrap()
        };
        let config = of(pbps_model::SearchKind::Config, "app.russian");
        let dictionary = of(pbps_model::SearchKind::Dictionary, "app.russian");
        assert_eq!(config, dir.join("app.russian.textsearch-config.yml"));
        assert_eq!(
            dictionary,
            dir.join("app.russian.textsearch-dictionary.yml")
        );
        let long = format!("app.{}", "n".repeat(240));
        let (a, b) = (
            of(pbps_model::SearchKind::Config, &long),
            of(pbps_model::SearchKind::Dictionary, &long),
        );
        assert_ne!(a, b);
        assert!(
            a.to_string_lossy().ends_with(".textsearch-config.yml"),
            "{a:?}"
        );
        assert!(
            b.to_string_lossy().ends_with(".textsearch-dictionary.yml"),
            "{b:?}"
        );
        assert!(a.file_name().unwrap().len() <= NAME_BUDGET);
    }
}
