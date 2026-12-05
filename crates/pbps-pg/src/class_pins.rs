//! The pins of the operator classes a plan's indexes name (DEC-2447.14).
//!
//! E's route for a type, run for a class through the kernel in
//! [`crate::provider`]: seal at plan, check before every statement, a
//! placeholder for a class of a package the plan itself brings and the proof of
//! it after the rehearsal. What is a class's own is how one is read
//! ([`crate::class_read`]), where a plan names one (an index or exclusion key),
//! and the two refusals only a class has: the default class spelled out and a
//! class for another type.

use std::collections::BTreeSet;

use pbps_db::{Conn, DbError};
use pbps_model::ConstraintChange;
use pbps_model::IndexChange;
use pbps_model::TableChange;
use pbps_model::escape::Escaped;
use pbps_model::{
    Change, ChangeSet, ColumnType, IndexColumn, IndexKey, ProviderKind, ProviderMember,
    ProviderPin, Schema, Table, TypeProvider,
};

use crate::class_read::{self, Class, ClassRead, Wanted};
use crate::pins::Within;
use crate::provider::{self, Noun, PinKind};

/// The words of a refusal about a class.
pub const CLASS: Noun = Noun {
    object: "operator class",
    consumer: "an index",
};

/// One place a qualified class is named: the class and the type of the column
/// it is the key of, where the key is a plain column.
#[derive(Debug, Clone)]
pub struct Use {
    pub wanted: Wanted,
    pub column: Option<ColumnType>,
    pub shown: String,
    /// What holds the key, as a message names it: "index `ix` on `app.docs`".
    pub holder: String,
}

fn uses_in_keys(
    keys: &[IndexColumn],
    method: &str,
    (holder, table): (String, &Table),
    out: &mut Vec<Use>,
) {
    for key in keys {
        let Some(class) = &key.opclass else { continue };
        let Some(schema) = class.schema() else {
            continue;
        };
        out.push(Use {
            wanted: Wanted {
                method: method.to_owned(),
                schema: schema.to_owned(),
                name: class.name().to_owned(),
            },
            column: match &key.key {
                IndexKey::Column(c) => table.columns.get(c).map(|c| c.ty.clone()),
                IndexKey::Expression(_) => None,
            },
            shown: class.shown().to_string(),
            holder: holder.clone(),
        });
    }
}

/// The qualified classes a table's indexes and exclusions name.
pub(crate) fn uses_in_table(name: &pbps_model::TableName, table: &Table, out: &mut Vec<Use>) {
    for (index_name, index) in &table.indexes {
        let holder = format!("index `{}` on `{}`", index_name.shown(), name.shown());
        uses_in_keys(&index.columns, index.method.as_str(), (holder, table), out);
    }
    for (constraint_name, constraint) in &table.exclude {
        let holder = format!(
            "exclusion constraint `{}` on `{}`",
            constraint_name.shown(),
            name.shown()
        );
        let keys: Vec<_> = constraint.keys.iter().map(|k| k.key.clone()).collect();
        uses_in_keys(&keys, constraint.method.as_str(), (holder, table), out);
    }
}

/// Every qualified class the desired schema names. The last schema is the
/// desired one; a class only the base names belongs to an index the plan drops.
#[must_use]
pub fn uses(schemas: &[&Schema]) -> Vec<Use> {
    let mut out = Vec::new();
    if let Some(desired) = schemas.last() {
        for (name, table) in &desired.tables {
            uses_in_table(name, table, &mut out);
        }
    }
    out
}

/// The classes the changes of a plan name, which a sealed plan must carry a pin
/// for (the check refuses a plan that names one it has no pin for).
// Only these four changes carry an index or an exclusion, or a table with them.
#[allow(clippy::wildcard_enum_match_arm)]
fn named_by(changes: &ChangeSet) -> BTreeSet<Wanted> {
    let mut out = Vec::new();
    for planned in &changes.changes {
        match &planned.change {
            Change::Index(IndexChange::AddIndex { index, .. }) => {
                uses_in_keys(
                    &index.columns,
                    index.method.as_str(),
                    (String::new(), &Table::default()),
                    &mut out,
                );
            }
            Change::Table(TableChange::CreateTable { name, table, .. }) => {
                uses_in_table(name, table, &mut out)
            }
            // A new exclusion constraint names the classes of its keys as an index does.
            Change::Constraint(ConstraintChange::SetExclusion {
                table,
                name,
                to: Some(x),
                ..
            }) => {
                let mut one = Table::default();
                one.exclude.insert(name.clone(), (**x).clone());
                uses_in_table(table, &one, &mut out);
            }
            Change::Index(IndexChange::BuildPartitionedIndex(build)) => {
                match &build.definition {
                    pbps_model::PartitionIndexDefinition::Index(index) => uses_in_keys(
                        &index.columns,
                        index.method.as_str(),
                        (String::new(), &Table::default()),
                        &mut out,
                    ),
                    // A parent's exclusion names its keys' classes as one added alone does.
                    pbps_model::PartitionIndexDefinition::Exclusion(x) => {
                        let mut one = Table::default();
                        one.exclude.insert(build.name.clone(), x.clone());
                        uses_in_table(&build.parent.name, &one, &mut out);
                    }
                    pbps_model::PartitionIndexDefinition::PrimaryKey(_)
                    | pbps_model::PartitionIndexDefinition::Unique(_) => {}
                }
            }
            _ => {}
        }
    }
    out.into_iter().map(|u| u.wanted).collect()
}

/// Types the class cannot take for certain: a plain scalar column under a class
/// for another concrete type. The engine's own answer ("does not accept data
/// type") comes only at the statement; this names it before any, and says
/// nothing for a type it cannot be sure of (a domain, an array, a polymorphic
/// class, a `varchar` under a `text` class, which is binary-coercible).
fn type_mismatch(class: &Class, column: &ColumnType) -> Option<String> {
    const SCALARS: &[&str] = &[
        "smallint",
        "integer",
        "bigint",
        "boolean",
        "text",
        "uuid",
        "jsonb",
        "json",
        "numeric",
        "real",
        "double precision",
        "date",
        "timestamp without time zone",
        "timestamp with time zone",
    ];
    let normal = crate::types::normalize(column).ok()?;
    if normal.is_array() || class.input_type.starts_with("any") {
        return None;
    }
    let base = normal.base.to_string();
    (SCALARS.contains(&base.as_str())
        && SCALARS.contains(&class.input_type.as_str())
        && base != class.input_type)
        .then_some(base)
}

/// A refusal about a class, with the first index or constraint that names it, so
/// that a plan which drops a package its declared index still uses says which one.
fn held_by(uses: &[Use], class: &Wanted, why: String) -> String {
    let mut holders: Vec<&str> = Vec::new();
    for used in uses
        .iter()
        .filter(|u| &u.wanted == class && !u.holder.is_empty())
    {
        if !holders.contains(&used.holder.as_str()) {
            holders.push(&used.holder);
        }
    }
    match holders.as_slice() {
        [] => why,
        [only] => format!("{why} (named by {only})"),
        [first, second] => {
            format!("{why} (named by {first} and {second})")
        }
        [first, second, rest @ ..] => {
            format!("{why} (named by {first}, {second} and {} more)", rest.len())
        }
    }
}

/// What a key may not do with a class that stands: spell out a default the
/// catalog reads back as the omission, or name a class for another type. Under
/// GiST and GIN a package's default is read back by name, so it is written so
/// (DEC-2448.10).
fn refuse_use(class: &Class, used: &Use) -> Result<(), String> {
    let read_by_name =
        class.extension.is_some() && matches!(class.wanted.method.as_str(), "gist" | "gin");
    if class.is_default && !read_by_name {
        return Err(format!(
            "the operator class `{}` is the default for `{}` under {}, and the catalog \
             prints a default and its omission alike; leave the class out of the key",
            used.shown,
            Escaped(&class.input_type),
            Escaped(&class.wanted.method)
        ));
    }
    if let Some(column) = &used.column
        && let Some(base) = type_mismatch(class, column)
    {
        return Err(format!(
            "the operator class `{}` is for `{}` and the key is a `{}` column; the engine \
             would refuse it at the statement",
            used.shown,
            Escaped(&class.input_type),
            Escaped(&base)
        ));
    }
    Ok(())
}

/// The kind of pin a class is, for the kernel in [`crate::provider`].
pub(crate) struct ClassPins;

impl PinKind for ClassPins {
    type Wanted = Wanted;
    type Item = Class;
    type Read = ClassRead;
    type Use = Use;
    const NOUN: Noun = CLASS;
    const KIND: ProviderKind = ProviderKind::Class;

    fn uses(schemas: &[&Schema]) -> Vec<Use> {
        uses(schemas)
    }
    fn used(used: &Use) -> &Wanted {
        &used.wanted
    }
    fn named_by(changes: &ChangeSet) -> BTreeSet<Wanted> {
        named_by(changes)
    }
    async fn read(conn: &mut Conn, within: Within, wanted: &[Wanted]) -> Vec<ClassRead> {
        class_read::read(conn, within, wanted).await
    }
    fn present(read: &ClassRead) -> Option<&Class> {
        match read {
            ClassRead::Present(class) => Some(class),
            ClassRead::Absent | ClassRead::Unreadable(_) => None,
        }
    }
    fn is_absent(read: &ClassRead) -> bool {
        matches!(read, ClassRead::Absent)
    }
    fn refusal(read: &ClassRead, wanted: &Wanted) -> Option<String> {
        read.refusal(wanted)
    }
    fn item_wanted(class: &Class) -> &Wanted {
        &class.wanted
    }
    fn extension(class: &Class) -> Option<&(String, String)> {
        class.extension.as_ref()
    }
    fn pin(class: &Class) -> ProviderPin {
        ProviderPin {
            kind: ProviderKind::Class,
            schema: class.wanted.schema.clone(),
            name: class.wanted.name.clone(),
            method: class.wanted.method.clone(),
            oid: class.oid,
            digest: class.digest.clone(),
            planned: false,
            provider: class
                .extension
                .as_ref()
                .map(|(extension, version)| TypeProvider {
                    extension: extension.clone(),
                    version: version.clone(),
                    moved_to: None,
                }),
        }
    }
    fn placeholder(wanted: &Wanted, provider: TypeProvider) -> ProviderPin {
        ProviderPin {
            kind: ProviderKind::Class,
            schema: wanted.schema.clone(),
            name: wanted.name.clone(),
            method: wanted.method.clone(),
            oid: 0,
            digest: String::new(),
            planned: true,
            provider: Some(provider),
        }
    }
    fn wanted_of(pin: &ProviderPin) -> Wanted {
        Wanted {
            method: pin.method.clone(),
            schema: pin.schema.clone(),
            name: pin.name.clone(),
        }
    }
    fn in_schema(wanted: &Wanted, schema: &str) -> Wanted {
        Wanted {
            schema: schema.to_owned(),
            ..wanted.clone()
        }
    }
    fn qualified(wanted: &Wanted) -> (&str, &str) {
        (&wanted.schema, &wanted.name)
    }
    fn held_by(uses: &[Use], wanted: &Wanted, why: String) -> String {
        held_by(uses, wanted, why)
    }
    fn refuse_uses(classes: &[&Class], uses: &[Use]) -> Result<(), String> {
        for used in uses {
            if let Some(class) = classes.iter().find(|c| c.wanted == used.wanted) {
                refuse_use(class, used).map_err(|why| {
                    if used.holder.is_empty() {
                        why
                    } else {
                        format!("{why} (named by {})", used.holder)
                    }
                })?;
            }
        }
        Ok(())
    }
    fn is_member(pin: &ProviderPin, member: &ProviderMember) -> bool {
        member.class == "operator class"
            && member.args.is_empty()
            && member.names == [pin.method.clone(), pin.schema.clone(), pin.name.clone()]
    }
}

/// Whether the desired schema names a class, or a package operator an exclusion
/// constraint uses: the selection [`seal`] reads. An engine that cannot read them
/// must refuse such a schema rather than seal nothing.
#[must_use]
pub fn uses_providers(schemas: &[&Schema]) -> bool {
    !uses(schemas).is_empty() || !crate::operator_pins::uses(schemas).is_empty()
}

/// Reads and checks every class the desired schema names, and every package operator an
/// exclusion constraint names, which are pinned beside them (DEC-2447.14, #2448 C1b): one list
/// in the plan, one set of calls for the engine.
pub async fn seal(
    conn: &mut Conn,
    schemas: &[&Schema],
    changes: &ChangeSet,
) -> Result<Vec<ProviderPin>, DbError> {
    seal_over(conn, schemas, Some(changes)).await
}

/// [`seal`] before a plan exists: the version rule waits for the plan's seal.
pub async fn review(conn: &mut Conn, schemas: &[&Schema]) -> Result<(), DbError> {
    seal_over(conn, schemas, None).await.map(|_| ())
}

async fn seal_over(
    conn: &mut Conn,
    schemas: &[&Schema],
    changes: Option<&ChangeSet>,
) -> Result<Vec<ProviderPin>, DbError> {
    let mut pins = provider::seal_kind::<ClassPins>(conn, schemas, changes).await?;
    pins.extend(crate::operator_pins::seal(conn, schemas, changes).await?);
    Ok(pins)
}

/// The proof after the rehearsal for each placeholder of a class or an operator
/// (DEC-2447.12).
pub fn proof(
    pins: &[ProviderPin],
    created: &[pbps_model::ExtensionPin],
    changed: &[pbps_model::ExtensionChangePin],
) -> Result<(), String> {
    crate::operator_pins::proof(pins, created, changed)?;
    provider::proof_kind::<ClassPins>(pins, created, changed)
}

/// Refuses a sealed plan whose classes or operators are not what it was sealed over.
pub async fn check(
    conn: &mut Conn,
    within: Within,
    expected: &[ProviderPin],
    changes: &ChangeSet,
) -> Result<(), DbError> {
    crate::operator_pins::check(conn, within, expected, changes).await?;
    provider::check_kind::<ClassPins>(conn, within, expected, changes).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use pbps_model::ConstraintChange;

    fn class(input: &str) -> Class {
        Class {
            wanted: Wanted {
                method: "gin".into(),
                schema: "ext".into(),
                name: "gin_trgm_ops".into(),
            },
            oid: 1,
            is_default: false,
            input_type: input.into(),
            extension: Some(("pg_trgm".into(), "1.6".into())),
            family_extension: Some("pg_trgm".into()),
            digest: "d".into(),
        }
    }

    fn column(text: &str) -> ColumnType {
        text.parse().unwrap()
    }

    #[test]
    fn a_scalar_under_a_class_for_another_scalar_is_named_and_a_coercible_one_is_not() {
        let trgm = class("text");
        assert_eq!(
            type_mismatch(&trgm, &column("integer")).as_deref(),
            Some("integer")
        );
        assert_eq!(type_mismatch(&trgm, &column("text")), None);
        // Binary-coercible to `text`: the engine takes it.
        assert_eq!(type_mismatch(&trgm, &column("varchar(20)")), None);
        // An array, or a class over any type, is the engine's to answer.
        assert_eq!(type_mismatch(&trgm, &column("integer[]")), None);
        assert_eq!(type_mismatch(&class("anyarray"), &column("integer")), None);
    }

    /// A new exclusion constraint names the classes of its keys as an index does (#2448 C1b):
    /// a package's class is pinned, an engine's or absent class is not, and a constraint the
    /// plan drops names none.
    #[test]
    fn a_new_exclusion_names_the_package_classes_of_its_keys() {
        let key = |class: Option<&str>| pbps_model::ExclusionKey {
            key: IndexColumn {
                key: IndexKey::Column("body".into()),
                descending: false,
                opclass: class.map(|c| c.parse().unwrap()),
                collation: None,
                opclass_parameters: Default::default(),
            },
            operator: pbps_model::OperatorRef::symbol("=").unwrap(),
        };
        let exclusion = |classes: &[Option<&str>]| pbps_model::ExclusionConstraint {
            method: pbps_model::IndexMethod::Gist,
            keys: classes.iter().map(|c| key(*c)).collect(),
            include: vec![],
            filter: None,
            storage_parameters: Default::default(),
            timing: pbps_model::ExclusionTiming::Immediate,
        };
        let set = |from, to| ChangeSet {
            changes: vec![pbps_model::PlannedChange::new(Change::Constraint(
                ConstraintChange::SetExclusion {
                    table: pbps_model::TableName::new("app", "docs"),
                    name: "no_similar".into(),
                    from,
                    to,
                    rehearsal: None,
                },
            ))],
        };
        let added = exclusion(&[Some("ext.gist_trgm_ops"), None]);
        let wanted = named_by(&set(None, Some(Box::new(added.clone()))));
        assert_eq!(wanted.len(), 1);
        let one = wanted.iter().next().unwrap();
        assert_eq!(
            (one.method.as_str(), one.schema.as_str(), one.name.as_str()),
            ("gist", "ext", "gist_trgm_ops")
        );
        assert!(named_by(&set(None, Some(Box::new(exclusion(&[None]))))).is_empty());
        assert!(named_by(&set(Some(Box::new(added.clone())), None)).is_empty());
        // A parent's exclusion built by a rebuild's recipe names its classes the same way
        // (DEC-2448.7); a recipe of another kind names none.
        let relation = |uid: &str, name: &str| pbps_model::RebuildRelation {
            uid: uid.parse().unwrap(),
            name: name.parse().unwrap(),
        };
        let recipe = |definition| ChangeSet {
            changes: vec![pbps_model::PlannedChange::new(Change::Index(
                pbps_model::IndexChange::BuildPartitionedIndex(Box::new(
                    pbps_model::BuildPartitionedIndex {
                        parent: relation("t_000001", "app.docs"),
                        name: "no_similar".into(),
                        definition,
                        clones: vec![pbps_model::PartitionIndexClone {
                            leaf: relation("t_000002", "app.docs_1"),
                            name: "docs_1_excl".into(),
                        }],
                    },
                )),
            ))],
        };
        assert_eq!(
            named_by(&recipe(pbps_model::PartitionIndexDefinition::Exclusion(
                added
            )))
            .len(),
            1
        );
        assert!(
            named_by(&recipe(pbps_model::PartitionIndexDefinition::Unique(
                pbps_model::UniqueConstraint {
                    columns: vec!["k".into()],
                    storage_parameters: Default::default(),
                    filegroup: None,
                }
            )))
            .is_empty()
        );
    }

    #[test]
    fn a_class_no_package_owns_is_refused_whatever_its_name() {
        let wanted = class("text").wanted;
        let mut lookalike = class("text");
        lookalike.extension = None;
        let refusal = ClassRead::Present(Box::new(lookalike))
            .refusal(&wanted)
            .unwrap();
        assert!(
            refusal.contains("not a member of any extension"),
            "{refusal}"
        );
        let mut other_family = class("text");
        other_family.family_extension = Some("other".into());
        assert!(
            ClassRead::Present(Box::new(other_family))
                .refusal(&wanted)
                .is_some()
        );
        assert_eq!(
            ClassRead::Present(Box::new(class("text"))).refusal(&wanted),
            None
        );
    }

    fn used(class: &Class, column: &str) -> Use {
        Use {
            wanted: class.wanted.clone(),
            column: Some(column.parse().unwrap()),
            shown: "ext.gin_trgm_ops".into(),
            holder: String::new(),
        }
    }

    /// A refusal about a class names the first index or constraint that uses it, so
    /// that dropping a package its declared index still names says which index.
    #[test]
    fn a_refusal_names_the_index_that_uses_the_class() {
        let wanted = class("text").wanted;
        let uses = [Use {
            holder: "index `docs_trgm` on `app.docs`".into(),
            ..used(&class("text"), "text")
        }];
        let named = held_by(&uses, &wanted, "no.".into());
        assert_eq!(named, "no. (named by index `docs_trgm` on `app.docs`)");
        // Every holder is named, the first two in full and the rest counted.
        let more = |names: &[&str]| -> Vec<Use> {
            names
                .iter()
                .map(|n| Use {
                    holder: format!("index `{n}`"),
                    ..used(&class("text"), "text")
                })
                .collect()
        };
        assert_eq!(
            held_by(&more(&["a", "b"]), &wanted, "no.".into()),
            "no. (named by index `a` and index `b`)"
        );
        assert_eq!(
            held_by(&more(&["a", "b", "c", "d"]), &wanted, "no.".into()),
            "no. (named by index `a`, index `b` and 2 more)"
        );
        // The same holder twice (two keys of one index) is named once.
        assert_eq!(
            held_by(&more(&["a", "a"]), &wanted, "no.".into()),
            "no. (named by index `a`)"
        );
        // Negative: a class no use names, and a use with no holder, add nothing.
        let other = Wanted {
            name: "other_ops".into(),
            ..wanted.clone()
        };
        assert_eq!(held_by(&uses, &other, "no.".into()), "no.");
        assert_eq!(
            held_by(&[used(&class("text"), "text")], &wanted, "no.".into()),
            "no."
        );
    }

    /// A default is spelled out only where the catalog reads it back by name: a
    /// package's under GiST or GIN (DEC-2448.10). A B-tree's, and one no package
    /// owns, are read back as no class, so naming them is refused. A class for
    /// another type is refused whatever it is.
    #[test]
    fn a_default_class_is_spelled_only_where_it_reads_back_by_name() {
        let mut trgm = class("text");
        assert_eq!(refuse_use(&trgm, &used(&trgm, "text")), Ok(()));
        let why = refuse_use(&trgm, &used(&trgm, "integer")).unwrap_err();
        assert!(why.contains("is for `text`"), "{why}");
        trgm.is_default = true;
        for method in ["gist", "gin"] {
            trgm.wanted.method = method.into();
            assert_eq!(refuse_use(&trgm, &used(&trgm, "text")), Ok(()), "{method}");
            let why = refuse_use(&trgm, &used(&trgm, "integer")).unwrap_err();
            assert!(why.contains("is for `text`"), "{why}");
        }
        let refused = |class: &Class| {
            let why = refuse_use(class, &used(class, "text")).unwrap_err();
            assert!(why.contains("leave the class out"), "{why}");
        };
        trgm.wanted.method = "btree".into();
        refused(&trgm);
        trgm.wanted.method = "gist".into();
        trgm.extension = None;
        refused(&trgm);
    }

    /// A placeholder is proved by the exact `{method, schema, name}` member of the
    /// package the plan creates, and by nothing that only shares a spelling.
    #[test]
    fn a_class_placeholder_is_proved_by_the_exact_member_of_the_package() {
        let pin = ClassPins::placeholder(
            &class("text").wanted,
            TypeProvider {
                extension: "pg_trgm".into(),
                version: "1.6".into(),
                moved_to: None,
            },
        );
        let manifest = |members: &[[&str; 3]]| pbps_model::ExtensionPin {
            uid: "e_aaaaaa".parse().unwrap(),
            name: "pg_trgm".into(),
            definition: pbps_model::Extension {
                schema: "ext".into(),
                version: "1.6".into(),
            },
            manifest: pbps_model::ExtensionProvider {
                definition: pbps_model::Extension {
                    schema: "ext".into(),
                    version: "1.6".into(),
                },
                requires: Default::default(),
                members: members
                    .iter()
                    .map(|m| ProviderMember {
                        class: "operator class".into(),
                        names: m.iter().map(|n| (*n).to_owned()).collect(),
                        args: Vec::new(),
                    })
                    .collect(),
            },
        };
        let listed = [manifest(&[["gin", "ext", "gin_trgm_ops"]])];
        assert_eq!(proof(std::slice::from_ref(&pin), &listed, &[]), Ok(()));
        // Negatives: another method, another schema, another name, an empty manifest.
        for other in [
            [["gist", "ext", "gin_trgm_ops"]],
            [["gin", "other", "gin_trgm_ops"]],
            [["gin", "ext", "gist_trgm_ops"]],
        ] {
            let why = proof(std::slice::from_ref(&pin), &[manifest(&other)], &[]).unwrap_err();
            assert!(why.contains("is not a member of the extension"), "{why}");
        }
        assert!(proof(std::slice::from_ref(&pin), &[], &[]).is_err());
        // A pin that is not a placeholder asks nothing of the manifest.
        let mut real = pin;
        real.planned = false;
        assert_eq!(proof(&[real], &[], &[]), Ok(()));
    }

    /// A class or an operator that stands through an update of its package must
    /// still be a member in the manifest the rehearsal sealed after it
    /// (DEC-2447.15).
    #[test]
    fn a_standing_class_or_operator_the_update_takes_out_of_its_package_is_refused() {
        let provider = TypeProvider {
            extension: "pg_trgm".into(),
            version: "1.5".into(),
            moved_to: None,
        };
        let standing = |kind, method: &str, name: &str| ProviderPin {
            kind,
            schema: "ext".into(),
            name: name.into(),
            method: method.into(),
            oid: 1,
            digest: "ab".repeat(32),
            planned: false,
            provider: Some(provider.clone()),
        };
        let definition = |version: &str| pbps_model::Extension {
            schema: "ext".into(),
            version: version.into(),
        };
        let manifest = |version: &str, members| pbps_model::ExtensionProvider {
            definition: definition(version),
            requires: Default::default(),
            members,
        };
        let member = |class: &str, names: &[&str]| ProviderMember {
            class: class.into(),
            names: names.iter().map(|n| (*n).to_owned()).collect(),
            args: Vec::new(),
        };
        let update = |after: Vec<ProviderMember>| pbps_model::ExtensionChangePin {
            uid: "e_aaaaaa".parse().unwrap(),
            name: "pg_trgm".into(),
            from: definition("1.5"),
            to: definition("1.6"),
            path: vec!["1.5".into(), "1.6".into()],
            before: manifest("1.5", Default::default()),
            after: manifest("1.6", after.into_iter().collect()),
            routines: Default::default(),
        };
        for (pin, listed) in [
            (
                standing(ProviderKind::Class, "gist", "gist_trgm_ops"),
                member("operator class", &["gist", "ext", "gist_trgm_ops"]),
            ),
            (
                standing(ProviderKind::Operator, "", "%"),
                member("operator", &["ext", "%"]),
            ),
        ] {
            let pins = std::slice::from_ref(&pin);
            assert_eq!(proof(pins, &[], &[update(vec![listed.clone()])]), Ok(()));
            let gone = proof(pins, &[], &[update(Vec::new())]).unwrap_err();
            assert!(gone.contains("is not a member of the extension"), "{gone}");
            // An update that also moves the package lists the member where it
            // goes, and no longer where it stands.
            let mut moving = pin.clone();
            moving.provider.as_mut().unwrap().moved_to = Some("moved".into());
            let mut there = listed.clone();
            // Both spellings put the schema second from the end.
            let at = there.names.len() - 2;
            there.names[at] = "moved".into();
            let moving = std::slice::from_ref(&moving);
            assert_eq!(proof(moving, &[], &[update(vec![there])]), Ok(()));
            assert!(proof(moving, &[], &[update(vec![listed])]).is_err());
        }
    }

    /// Once the update has run its digest is not compared, so what a plan would
    /// refuse is asked of the read itself: an operator with an overload outside
    /// the package, and a class whose family is (DEC-2447.15).
    #[test]
    fn what_no_plan_would_admit_is_refused_after_an_update_though_the_pin_matches() {
        use crate::operator_pins::OperatorPins;
        use crate::operator_read::{self, Operator, OperatorRead};
        use std::collections::BTreeMap;

        let definition = |version: &str| pbps_model::Extension {
            schema: "ext".into(),
            version: version.into(),
        };
        let changes = ChangeSet {
            changes: vec![pbps_model::PlannedChange::new(Change::Extension(
                pbps_model::ExtensionChange::UpdateExtension {
                    uid: "e_aaaaaa".parse().unwrap(),
                    name: "alpha".into(),
                    from: definition("1.0"),
                    to: definition("1.1"),
                    requires: Default::default(),
                    releases: Default::default(),
                },
            ))],
        };

        let class = |version: &str, family: Option<&str>, digest: &str| {
            ClassRead::Present(Box::new(Class {
                wanted: Wanted {
                    method: "btree".into(),
                    schema: "ext".into(),
                    name: "alpha_ops".into(),
                },
                oid: 1,
                is_default: false,
                input_type: "integer".into(),
                extension: Some(("alpha".into(), version.into())),
                family_extension: family.map(str::to_owned),
                digest: digest.into(),
            }))
        };
        let before = class("1.0", Some("alpha"), "a");
        let pin = ClassPins::pin(ClassPins::present(&before).unwrap());
        let judged = |read: ClassRead| {
            let key = ClassPins::wanted_of(&pin);
            provider::judge::<ClassPins>(&[&pin], &BTreeMap::from([(key, read)]), &changes)
                .map_err(|e| e.to_string())
        };
        assert_eq!(judged(before.clone()), Ok(()));
        assert_eq!(judged(class("1.1", Some("alpha"), "b")), Ok(()));
        let detached = judged(class("1.1", None, "b")).unwrap_err();
        assert!(
            detached.contains("changed since planning")
                && detached.contains("but its operator family does not"),
            "{detached}"
        );

        let operator = |version: &str, mixed: bool, digest: &str| {
            OperatorRead::Present(Box::new(Operator {
                wanted: operator_read::Wanted {
                    schema: "ext".into(),
                    symbol: "===".into(),
                },
                overloads: BTreeSet::from([2]),
                used: BTreeSet::new(),
                extension: Some(("alpha".into(), version.into())),
                mixed,
                digest: digest.into(),
            }))
        };
        let before = operator("1.0", false, "a");
        let pin = OperatorPins::pin(OperatorPins::present(&before).unwrap());
        let judged = |read: OperatorRead| {
            let key = OperatorPins::wanted_of(&pin);
            provider::judge::<OperatorPins>(&[&pin], &BTreeMap::from([(key, read)]), &changes)
                .map_err(|e| e.to_string())
        };
        assert_eq!(judged(operator("1.1", false, "b")), Ok(()));
        let mixed = judged(operator("1.1", true, "b")).unwrap_err();
        assert!(
            mixed.contains("do not all belong to one extension"),
            "{mixed}"
        );
    }

    /// A class that stands through an update and a move was never read: its pin
    /// is a placeholder. Once both statements have run it has no digest to be
    /// held to, but it is held to what a plan would admit and to its package. A
    /// placeholder this plan's update did not bring is not read at all.
    #[test]
    fn a_placeholder_an_update_brought_is_held_to_admission_and_its_package() {
        use std::collections::BTreeMap;

        let definition = |schema: &str, version: &str| pbps_model::Extension {
            schema: schema.into(),
            version: version.into(),
        };
        let update = |from: &str, to: &str| ChangeSet {
            changes: vec![pbps_model::PlannedChange::new(Change::Extension(
                pbps_model::ExtensionChange::UpdateExtension {
                    uid: "e_aaaaaa".parse().unwrap(),
                    name: "alpha".into(),
                    from: definition("ext", from),
                    to: definition("ext", to),
                    requires: Default::default(),
                    releases: Default::default(),
                },
            ))],
        };
        let wanted = Wanted {
            method: "btree".into(),
            schema: "moved".into(),
            name: "alpha_ops".into(),
        };
        let pin = ClassPins::placeholder(
            &wanted,
            TypeProvider {
                extension: "alpha".into(),
                version: "1.1".into(),
                moved_to: None,
            },
        );
        let brought = update("1.0", "1.1");
        assert!(provider::updated_placeholder(&pin, &brought).is_some());
        // Negatives: no change (a package this plan creates or only moves), an
        // update to another version, and a pin that was read.
        assert!(provider::updated_placeholder(&pin, &ChangeSet::default()).is_none());
        assert!(provider::updated_placeholder(&pin, &update("1.0", "1.2")).is_none());
        let read = ProviderPin {
            planned: false,
            ..pin.clone()
        };
        assert!(provider::updated_placeholder(&read, &brought).is_none());

        let class = |extension: Option<(&str, &str)>, family: Option<&str>| {
            ClassRead::Present(Box::new(Class {
                wanted: wanted.clone(),
                oid: 7,
                is_default: false,
                input_type: "integer".into(),
                extension: extension.map(|(e, v)| (e.into(), v.into())),
                family_extension: family.map(str::to_owned),
                digest: "anything".into(),
            }))
        };
        let judged = |read: ClassRead| {
            provider::judge::<ClassPins>(
                &[&pin],
                &BTreeMap::from([(wanted.clone(), read)]),
                &brought,
            )
            .map_err(|e| e.to_string())
        };
        assert_eq!(judged(class(Some(("alpha", "1.1")), Some("alpha"))), Ok(()));
        let detached = judged(class(Some(("alpha", "1.1")), None)).unwrap_err();
        assert!(
            detached.contains("`moved.alpha_ops`")
                && detached.contains("but its operator family does not"),
            "{detached}"
        );
        for gone in [
            class(Some(("beta", "1.1")), Some("beta")),
            class(Some(("alpha", "1.0")), Some("alpha")),
            ClassRead::Absent,
        ] {
            let error = judged(gone).unwrap_err();
            assert!(error.contains("changed since planning"), "{error}");
        }
    }
}
