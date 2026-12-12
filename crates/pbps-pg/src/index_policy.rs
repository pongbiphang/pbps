//! What PostgreSQL's engine admits for an index key under a method's policy
//! (DEC-2448.1).
//!
//! The capability data is the model's ([`pbps_model::storage::MethodPolicy`]):
//! the loader and the differ read it without a dialect. What is PostgreSQL's
//! own is the reading of it against a key: which column types a method is held
//! over and which operator classes are the engine's own. `validate` (a
//! declaration) and `introspect` (a pull) both ask here, so a method added to
//! the table is admitted by both or by neither, and the two cannot drift.

use pbps_model::storage::{KeyType, MethodPolicy};
use pbps_model::{Column, IndexMethod, ManagedType, OpClassRef, Schema};

/// Why a key's operator class is not one this model holds for the method.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ClassProblem {
    /// The method is held under each type's default class only.
    DefaultOnly,
    /// The method's default class, spelled out: a declaration leaves it out
    /// so one index has one spelling.
    DefaultSpelledOut,
    /// A class of the engine's own that this model does not hold here.
    NotHeld,
    /// A class a schema owns, under a method that holds none a package
    /// provides (BRIN: no package does, DEC-2447.14).
    Outside,
}

/// `None` where `class` is a class this model holds for `policy`'s method over
/// a key of type `key` (the entry of the method's key types the column is, from
/// [`key_type_of`]). A method held by key type reads a class against that type:
/// `jsonb_path_ops` is not a class for a `tsvector`. A key whose type the method
/// does not hold has no class to judge: the type is what is refused, once
/// (DEC-1984.1).
pub(crate) fn class_problem(
    policy: &MethodPolicy,
    class: &OpClassRef,
    key: Option<&KeyType>,
) -> Option<ClassProblem> {
    let Some(name) = class.as_bare() else {
        // A qualified class is held when a managed package provides it; whether
        // one does is the plan's pin to prove (DEC-2447.14), not the policy's.
        return (!policy.provider_classes).then_some(ClassProblem::Outside);
    };
    let (default, classes) = match (policy.key_types.is_empty(), key) {
        (true, _) => (None, policy.classes),
        (false, Some(key)) => (Some(key.default_class), key.classes),
        (false, None) => return None,
    };
    if classes.is_empty() && default.is_none() {
        return Some(ClassProblem::DefaultOnly);
    }
    if default == Some(name) {
        return Some(ClassProblem::DefaultSpelledOut);
    }
    (!classes.contains(&name)).then_some(ClassProblem::NotHeld)
}

/// Whether a key names a class a managed package provides, given the schema of
/// the class (`None` for the engine's own bare class). The one rule behind both
/// the declaration and the pull (DEC-2447.14): the class, pinned against the
/// package, is what says the key is one the engine takes (`gin_trgm_ops` over
/// `text`, or over an expression), so the method's key-type and expression gates,
/// which are for the engine's own classes, do not apply to it.
pub(crate) fn provider_class(policy: &MethodPolicy, class_schema: Option<&str>) -> bool {
    policy.provider_classes && class_schema.is_some()
}

/// [`provider_class`] for a declared key.
pub(crate) fn provider_key(policy: &MethodPolicy, key: &pbps_model::IndexColumn) -> bool {
    provider_class(policy, key.opclass.as_ref().and_then(|c| c.schema()))
}

/// [`provider_class`] for a pulled key, whose class is the catalog's `schema.name`
/// text (empty for the default, `pg_catalog.` for the engine's own).
pub(crate) fn provider_class_text(policy: &MethodPolicy, class: &str) -> bool {
    provider_class(
        policy,
        (!class.is_empty() && !class.starts_with("pg_catalog.")).then_some(class),
    )
}

/// Whether an expression key is held: the method holds expression keys, or the key
/// names a class a package provides. Asked by the declaration and by the pull, so
/// a declaration this model accepts is one the pull reads back (a GIN expression
/// under `gin_trgm_ops` is, a GIN expression under no class is not).
pub(crate) fn holds_expression_key(policy: &MethodPolicy, provider: bool) -> bool {
    policy.expression_keys || provider
}

/// [`class_problem`] for an expression key, whose type the model cannot read: a
/// method held by key type judges the class against every key type's, and the
/// engine against the expression's own. The type's default is spelled out as
/// for a column, because the catalog reads it back as no class (DEC-2449.2).
pub(crate) fn expression_class_problem(
    policy: &MethodPolicy,
    class: &OpClassRef,
) -> Option<ClassProblem> {
    let (Some(name), false) = (class.as_bare(), policy.key_types.is_empty()) else {
        return class_problem(policy, class, None);
    };
    if policy.key_types.iter().any(|k| k.default_class == name) {
        return Some(ClassProblem::DefaultSpelledOut);
    }
    (!policy.key_types.iter().any(|k| k.classes.contains(&name))).then_some(ClassProblem::NotHeld)
}

/// The key type of `policy` that `column` is: its normalised base type, and not
/// an array of it, whose base is the element's (#1525 review). `None` where the
/// method is not held by key type, or holds none of this column's.
pub(crate) fn key_type_of(policy: &MethodPolicy, column: &Column) -> Option<&'static KeyType> {
    let ty = crate::types::normalize(&column.ty).ok()?;
    (!ty.is_array())
        .then(|| policy.key_types.iter().find(|k| k.base == ty.base))
        .flatten()
}

/// Whether `column` is of a type the method is held over, where it is held by
/// type at all.
pub(crate) fn holds_key_type(policy: &MethodPolicy, column: &Column) -> bool {
    policy.key_types.is_empty() || key_type_of(policy, column).is_some()
}

/// How a message names the types a method is held over, e.g. "`jsonb` or
/// `tsvector` columns".
pub(crate) fn key_scope(policy: &MethodPolicy) -> String {
    if policy.key_types.is_empty() {
        return "columns".to_owned();
    }
    let types: Vec<String> = policy
        .key_types
        .iter()
        .map(|k| format!("`{}`", k.base))
        .collect();
    format!("{} columns", types.join(" or "))
}

/// The classes a message offers for a key of type `key` (every key type's, where
/// it is not known): the default (by leaving the class out) and the held ones,
/// as the user writes them.
pub(crate) fn offered(policy: &MethodPolicy, key: Option<&KeyType>) -> String {
    let mut words: Vec<String> = Vec::new();
    let mut add = |default: Option<&str>, classes: &[&str]| {
        for word in default
            .map(|d| format!("`{d}`"))
            .into_iter()
            .chain(classes.iter().map(|c| format!("`pg_catalog.{c}`")))
        {
            if !words.contains(&word) {
                words.push(word);
            }
        }
    };
    match (policy.key_types.is_empty(), key) {
        (true, _) => add(None, policy.classes),
        (false, Some(key)) => add(Some(key.default_class), key.classes),
        (false, None) => policy
            .key_types
            .iter()
            .for_each(|k| add(Some(k.default_class), k.classes)),
    }
    words.join(" or ")
}

/// The default operator classes packages give a type that has no engine class a
/// bare key would reach, under GiST and GIN, as 16.15 and 18.6 hold them
/// (DEC-2448.10). Only the types this model declares are listed.
const PACKAGE_DEFAULTS: &[(IndexMethod, &str, &str, &str)] = {
    use IndexMethod::{Gin, Gist};
    &[
        (Gist, "smallint", "btree_gist", "gist_int2_ops"),
        (Gist, "integer", "btree_gist", "gist_int4_ops"),
        (Gist, "bigint", "btree_gist", "gist_int8_ops"),
        (Gist, "numeric", "btree_gist", "gist_numeric_ops"),
        (Gist, "real", "btree_gist", "gist_float4_ops"),
        (Gist, "double precision", "btree_gist", "gist_float8_ops"),
        (Gist, "boolean", "btree_gist", "gist_bool_ops"),
        (Gist, "character", "btree_gist", "gist_bpchar_ops"),
        (Gist, "character varying", "btree_gist", "gist_text_ops"),
        (Gist, "text", "btree_gist", "gist_text_ops"),
        (Gist, "bytea", "btree_gist", "gist_bytea_ops"),
        (Gist, "date", "btree_gist", "gist_date_ops"),
        (
            Gist,
            "time without time zone",
            "btree_gist",
            "gist_time_ops",
        ),
        (Gist, "time with time zone", "btree_gist", "gist_timetz_ops"),
        (
            Gist,
            "timestamp without time zone",
            "btree_gist",
            "gist_timestamp_ops",
        ),
        (
            Gist,
            "timestamp with time zone",
            "btree_gist",
            "gist_timestamptz_ops",
        ),
        (Gist, "interval", "btree_gist", "gist_interval_ops"),
        (Gist, "uuid", "btree_gist", "gist_uuid_ops"),
        (Gist, "macaddr", "btree_gist", "gist_macaddr_ops"),
        (Gist, "enum", "btree_gist", "gist_enum_ops"),
        (Gist, "integer[]", "intarray", "gist__int_ops"),
        (Gin, "smallint", "btree_gin", "int2_ops"),
        (Gin, "integer", "btree_gin", "int4_ops"),
        (Gin, "bigint", "btree_gin", "int8_ops"),
        (Gin, "numeric", "btree_gin", "numeric_ops"),
        (Gin, "real", "btree_gin", "float4_ops"),
        (Gin, "double precision", "btree_gin", "float8_ops"),
        (Gin, "boolean", "btree_gin", "bool_ops"),
        (Gin, "character", "btree_gin", "bpchar_ops"),
        (Gin, "character varying", "btree_gin", "varchar_ops"),
        (Gin, "text", "btree_gin", "text_ops"),
        (Gin, "bytea", "btree_gin", "bytea_ops"),
        (Gin, "date", "btree_gin", "date_ops"),
        (Gin, "time without time zone", "btree_gin", "time_ops"),
        (Gin, "time with time zone", "btree_gin", "timetz_ops"),
        (
            Gin,
            "timestamp without time zone",
            "btree_gin",
            "timestamp_ops",
        ),
        (
            Gin,
            "timestamp with time zone",
            "btree_gin",
            "timestamptz_ops",
        ),
        (Gin, "interval", "btree_gin", "interval_ops"),
        (Gin, "uuid", "btree_gin", "uuid_ops"),
        (Gin, "inet", "btree_gin", "inet_ops"),
        (Gin, "cidr", "btree_gin", "cidr_ops"),
        (Gin, "macaddr", "btree_gin", "macaddr_ops"),
        (Gin, "enum", "btree_gin", "enum_ops"),
        // A package's own type, which it holds in its own schema.
        (Gist, "hstore", "hstore", "gist_hstore_ops"),
        (Gin, "hstore", "hstore", "gin_hstore_ops"),
        (Gist, "ltree", "ltree", "gist_ltree_ops"),
        (Gist, "ltree[]", "ltree", "gist__ltree_ops"),
        (Gist, "cube", "cube", "gist_cube_ops"),
        (Gist, "seg", "seg", "gist_seg_ops"),
    ]
};

/// The package default class a bare column key stands on.
pub(crate) struct PackageDefault<'a> {
    pub(crate) package: &'static str,
    pub(crate) class: &'static str,
    /// Where the project declares the package, so where the class is.
    pub(crate) schema: Option<&'a str>,
}

/// The package default a bare key over `column` under `method` stands on. A type
/// of a package's own is that package's only where the project declares the
/// package in the type's schema: a type of the user's that shares the name is not.
pub(crate) fn package_default<'a>(
    method: IndexMethod,
    column: &Column,
    declared: &'a Schema,
) -> Option<PackageDefault<'a>> {
    let ty = crate::types::normalize(&column.ty).ok()?;
    let own = ty.type_ref();
    let mut name = match own {
        None => ty.base.clone(),
        Some(reference)
            if matches!(
                declared.types.get(reference),
                Some(ManagedType::Enum { .. })
            ) =>
        {
            "enum".to_owned()
        }
        Some(reference) => reference.name().to_owned(),
    };
    if ty.is_array() {
        name.push_str("[]");
    }
    let &(_, _, package, class) = PACKAGE_DEFAULTS
        .iter()
        .find(|(m, held, ..)| *m == method && *held == name)?;
    let schema = declared
        .extensions
        .iter()
        .find(|(name, _)| name.raw() == package)
        .map(|(_, extension)| extension.schema.as_str());
    let packaged_type = name.strip_suffix("[]").unwrap_or(&name) == package;
    if packaged_type && own.map(pbps_model::TypeRef::schema) != schema.filter(|_| own.is_some()) {
        return None;
    }
    Some(PackageDefault {
        package,
        class,
        schema,
    })
}

/// The refusal of each key, read back from an engine that built it, that names a
/// class where the declaration names none, when the class is a package's default
/// (DEC-3296.1). `validate` cannot say this of an expression, whose type it
/// cannot read offline; where the engine built the key, its type is known and so
/// is the class, and the class is the one thing to write.
///
/// `declared` and `stored` are the keys of one index or exclusion, in order. A
/// pair counts only when the declaration gives no class and the engine's is a
/// schema's own and a default in [`PACKAGE_DEFAULTS`] under `method`: any other
/// difference between the two is not this one's to name, so it stays what it was.
pub(crate) fn unnamed_package_default_class<'a>(
    method: IndexMethod,
    declared: impl IntoIterator<Item = &'a pbps_model::IndexColumn>,
    stored: impl IntoIterator<Item = &'a pbps_model::IndexColumn>,
) -> Vec<pbps_dialect::UnnamedDefaultClass> {
    declared
        .into_iter()
        .zip(stored)
        .filter_map(|(declared, stored)| {
            let class = stored
                .opclass
                .as_ref()
                .filter(|_| declared.opclass.is_none())?;
            class.schema()?;
            let &(_, _, package, name) = PACKAGE_DEFAULTS
                .iter()
                .find(|(m, _, _, name)| *m == method && *name == class.name())?;
            Some(pbps_dialect::UnnamedDefaultClass {
                reason: unnamed_reason(method, declared.key.text(), name, package),
                class: class.clone(),
            })
        })
        .collect()
}

/// Why a key that names no class is refused where its default is a package's:
/// one sentence for the key the engine built and for the key it only typed
/// (DEC-3296.1), ending where the class to write begins.
pub(crate) fn unnamed_reason(method: IndexMethod, key: &str, class: &str, package: &str) -> String {
    format!(
        "key `{}` names no operator class, and under {} its default is `{}` of the extension \
         `{}`, which is written by name",
        pbps_model::escape::Escaped(key),
        method.as_str().to_ascii_uppercase(),
        pbps_model::escape::Escaped(class),
        pbps_model::escape::Escaped(package),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn class(text: &str) -> OpClassRef {
        text.parse().unwrap()
    }

    /// A B-tree key is held under its type's default class only: every class
    /// named for one is a problem, the engine's own or a schema's (DEC-1169.1).
    #[test]
    fn a_btree_key_holds_no_named_class() {
        let policy = IndexMethod::Btree.policy();
        for text in ["text_pattern_ops", "pg_catalog.text_pattern_ops"] {
            assert_eq!(
                class_problem(policy, &class(text), None),
                Some(ClassProblem::DefaultOnly),
                "{text}"
            );
        }
        // A provider's class is the pin's to prove under a method that holds one.
        assert_eq!(class_problem(policy, &class("ext.int4_ops"), None), None);
        assert_eq!(
            class_problem(IndexMethod::Brin.policy(), &class("ext.int4_ops"), None),
            Some(ClassProblem::Outside)
        );
    }

    fn column(ty: &str) -> Column {
        Column::new(ty.parse().unwrap())
    }

    /// GIN over `jsonb` holds `jsonb_path_ops`, and its default only by being
    /// left out; a class of the same name in another schema is another class.
    #[test]
    fn a_gin_key_holds_its_path_class_and_not_its_default_or_a_namesake() {
        let policy = IndexMethod::Gin.policy();
        let jsonb = key_type_of(policy, &column("jsonb"));
        assert!(jsonb.is_some());
        assert_eq!(class_problem(policy, &class("jsonb_path_ops"), jsonb), None);
        assert_eq!(
            class_problem(policy, &class("pg_catalog.jsonb_path_ops"), jsonb),
            None
        );
        assert_eq!(
            class_problem(policy, &class("jsonb_ops"), jsonb),
            Some(ClassProblem::DefaultSpelledOut)
        );
        assert_eq!(
            class_problem(policy, &class("array_ops"), jsonb),
            Some(ClassProblem::NotHeld)
        );
        // A namesake of an engine class in another schema is a provider's class
        // to be proved, never the engine's.
        assert_eq!(
            class_problem(policy, &class("app.jsonb_path_ops"), jsonb),
            None
        );
    }

    /// GIN over `tsvector` holds its one class, `tsvector_ops`, as the default
    /// only: naming it is refused as `jsonb_ops` is, and another type's class is
    /// not one of its classes (DEC-1984.1).
    #[test]
    fn a_gin_tsvector_key_holds_its_default_only_and_no_other_types_class() {
        let policy = IndexMethod::Gin.policy();
        let tsvector = key_type_of(policy, &column("tsvector"));
        assert_eq!(tsvector.map(|k| k.default_class), Some("tsvector_ops"));
        assert_eq!(
            class_problem(policy, &class("tsvector_ops"), tsvector),
            Some(ClassProblem::DefaultSpelledOut)
        );
        assert_eq!(
            class_problem(policy, &class("pg_catalog.tsvector_ops"), tsvector),
            Some(ClassProblem::DefaultSpelledOut)
        );
        // Negatives: `jsonb_path_ops` is jsonb's, `jsonb_ops` and `tsvector_ops`
        // each the other's default.
        for other in ["jsonb_path_ops", "jsonb_ops", "array_ops"] {
            assert_eq!(
                class_problem(policy, &class(other), tsvector),
                Some(ClassProblem::NotHeld),
                "{other}"
            );
        }
        let jsonb = key_type_of(policy, &column("jsonb"));
        assert_eq!(
            class_problem(policy, &class("tsvector_ops"), jsonb),
            Some(ClassProblem::NotHeld)
        );
        // A type the method does not hold has no class to judge: the type is
        // what is refused.
        assert_eq!(class_problem(policy, &class("tsvector_ops"), None), None);
        // A schema's class is the pin's to prove, as for jsonb.
        assert_eq!(
            class_problem(policy, &class("app.tsvector_ops"), tsvector),
            None
        );
    }

    /// The key types are the method's, and an array of one is not it.
    #[test]
    fn the_key_types_are_the_policys_and_never_an_array_of_one() {
        let gin = IndexMethod::Gin.policy();
        assert!(holds_key_type(gin, &column("jsonb")));
        assert!(holds_key_type(gin, &column("tsvector")));
        assert!(!holds_key_type(gin, &column("jsonb[]")));
        assert!(!holds_key_type(gin, &column("tsvector[]")));
        assert!(!holds_key_type(gin, &column("text")));
        assert!(!holds_key_type(gin, &column("tsquery")));
        assert!(!holds_key_type(gin, &column("inet")));
        assert!(holds_key_type(IndexMethod::Btree.policy(), &column("text")));
        assert!(key_type_of(IndexMethod::Btree.policy(), &column("text")).is_none());
    }

    /// One rule for the declaration and the pull: a key naming a package's class is
    /// held where the method would not hold it, an expression key included; a key
    /// naming the engine's class, or none, is held as the method holds it. BRIN
    /// holds no package class, so nothing lifts its gates.
    #[test]
    fn a_package_class_lifts_the_expression_gate_for_the_declaration_and_the_pull_alike() {
        let gin = IndexMethod::Gin.policy();
        let brin = IndexMethod::Brin.policy();
        assert!(!holds_expression_key(gin, false));
        assert!(holds_expression_key(gin, true));
        assert!(holds_expression_key(IndexMethod::Btree.policy(), false));
        // The declared and the pulled spelling of the same class agree.
        let key = |class: Option<&str>| pbps_model::IndexColumn {
            key: pbps_model::IndexKey::Expression("lower(body)".into()),
            descending: false,
            opclass: class.map(|c| c.parse().unwrap()),
            collation: None,
            opclass_parameters: Default::default(),
        };
        for (declared, pulled) in [
            (Some("ext.gin_trgm_ops"), "ext.gin_trgm_ops"),
            (
                Some("pg_catalog.jsonb_path_ops"),
                "pg_catalog.jsonb_path_ops",
            ),
            (Some("jsonb_path_ops"), "pg_catalog.jsonb_path_ops"),
            (None, ""),
        ] {
            assert_eq!(
                provider_key(gin, &key(declared)),
                provider_class_text(gin, pulled),
                "{declared:?} / {pulled:?}"
            );
        }
        assert!(provider_class_text(gin, "ext.gin_trgm_ops"));
        // Negatives: the engine's class, the default, and a method with none.
        assert!(!provider_class_text(gin, "pg_catalog.jsonb_path_ops"));
        assert!(!provider_class_text(gin, ""));
        assert!(!provider_class_text(brin, "ext.int4_ops"));
        assert!(!provider_key(brin, &key(Some("ext.int4_ops"))));
        assert!(!holds_expression_key(
            gin,
            provider_class_text(gin, "pg_catalog.jsonb_path_ops")
        ));
    }

    #[test]
    fn messages_name_what_the_policy_offers() {
        let gin = IndexMethod::Gin.policy();
        let of = |ty: &str| key_type_of(gin, &column(ty));
        assert_eq!(
            offered(gin, of("jsonb")),
            "`jsonb_ops` or `pg_catalog.jsonb_path_ops`"
        );
        assert_eq!(offered(gin, of("tsvector")), "`tsvector_ops`");
        assert_eq!(
            offered(gin, None),
            "`jsonb_ops` or `pg_catalog.jsonb_path_ops` or `tsvector_ops`"
        );
        assert_eq!(
            key_scope(IndexMethod::Gin.policy()),
            "`jsonb` or `tsvector` columns"
        );
        assert_eq!(key_scope(IndexMethod::Btree.policy()), "columns");
    }
    fn expression(text: &str, class: Option<&str>) -> pbps_model::IndexColumn {
        pbps_model::IndexColumn {
            key: pbps_model::IndexKey::Expression(text.to_owned()),
            descending: false,
            opclass: class.map(class_ref),
            collation: None,
            opclass_parameters: Default::default(),
        }
    }

    fn class_ref(text: &str) -> OpClassRef {
        text.parse().unwrap()
    }

    /// A key the declaration leaves without a class, which the engine built on
    /// a package's default, is named with the class to write (DEC-3296.1).
    #[test]
    fn a_bare_key_the_engine_built_on_a_packages_default_is_named() {
        let said = unnamed_package_default_class(
            IndexMethod::Gist,
            &[expression("room + 0", None)],
            &[expression("room + 0", Some("ext.gist_int4_ops"))],
        )
        .remove(0);
        assert_eq!(said.class, class("ext.gist_int4_ops"));
        assert!(
            said.reason.contains("`btree_gist`") && said.reason.contains("GIST"),
            "{said:?}"
        );
        // The key that is out of line is the one named, not the first.
        let mut said = unnamed_package_default_class(
            IndexMethod::Gin,
            &[
                expression("a", Some("pg_catalog.jsonb_ops")),
                expression("b + 0", None),
            ],
            &[
                expression("a", Some("pg_catalog.jsonb_ops")),
                expression("b + 0", Some("ext.int4_ops")),
            ],
        );
        assert_eq!(said.len(), 1, "{said:?}");
        let said = said.remove(0);
        assert!(said.reason.contains("`b + 0`"), "{said:?}");
        assert_eq!(said.class, class("ext.int4_ops"));
        // Every key that is out of line, in the order of the keys.
        let classes: Vec<_> = unnamed_package_default_class(
            IndexMethod::Gist,
            &[expression("a + 0", None), expression("b || ''", None)],
            &[
                expression("a + 0", Some("ext.gist_int4_ops")),
                expression("b || ''", Some("ext.gist_text_ops")),
            ],
        )
        .into_iter()
        .map(|said| said.class)
        .collect();
        assert_eq!(
            classes,
            [class("ext.gist_int4_ops"), class("ext.gist_text_ops")]
        );
    }

    /// Negatives: a class written by the declaration, a key the engine left on
    /// its own default, a class no package default is, another method's default
    /// and keys that do not pair up are none of this refusal's to name.
    #[test]
    fn only_a_packages_default_under_its_own_method_is_named() {
        let bare = [expression("room + 0", None)];
        let named = |class: &str| [expression("room + 0", Some(class))];
        let said =
            |method, declared: &[pbps_model::IndexColumn], stored: &[pbps_model::IndexColumn]| {
                unnamed_package_default_class(method, declared, stored)
            };
        // The declaration names the class: nothing is unnamed.
        assert_eq!(
            said(
                IndexMethod::Gist,
                &named("ext.gist_int4_ops"),
                &named("ext.gist_int4_ops")
            ),
            []
        );
        // The engine's own default reads back as no class.
        assert_eq!(said(IndexMethod::Gist, &bare, &bare), []);
        assert_eq!(said(IndexMethod::Gist, &bare, &named("range_ops")), []);
        // A schema's class that is no default in the table (`pg_trgm`'s).
        assert_eq!(
            said(IndexMethod::Gist, &bare, &named("ext.gist_trgm_ops")),
            []
        );
        // The class is another method's default.
        assert_eq!(
            said(IndexMethod::Gin, &bare, &named("ext.gist_int4_ops")),
            []
        );
        // Nothing to pair.
        assert_eq!(said(IndexMethod::Gist, &bare, &[]), []);
        assert_eq!(
            said(IndexMethod::Gist, &[], &named("ext.gist_int4_ops")),
            []
        );
    }
}
