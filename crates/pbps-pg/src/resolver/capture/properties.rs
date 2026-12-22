//! Versioned property coverage for PostgreSQL resolution prerequisites.
//!
//! Every catalog field has an explicit disposition: retained scalar, logical
//! object reference, engine-rendered expression, authorization metadata or
//! physical bookkeeping. The last two are not fingerprinted; candidate
//! identity alone is never the property's fingerprint (ADR-0016, decision 9).
//!
//! Authorization metadata (owners, ACLs and their shared-dependency and
//! initial-privilege rows) does not change what a creation binds: measured on
//! PostgreSQL 16 and 18, revoking EXECUTE on the chosen overload, changing its
//! owner or revoking every table privilege leaves each binding unchanged. The
//! one authorization input that does, the deployer's schema USAGE, is the
//! engine-computed `AuthorizationCondition` (DEC-1274.1). Fingerprinting the
//! metadata would force a planner to predict PostgreSQL's ACL, grantor and
//! owner-dependency results for every object a plan touches.

use super::logical::{self, Catalog, Row};
use pbps_db::resolver::capture::ObjectIdentity;
use pbps_db::resolver::capture::rules::{Coverage, unclassified};
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub(super) const RULE: &str = "postgres-catalog-inputs-v3";
pub(super) const CLASSES: &[&str] = &[
    "pg_namespace",
    "pg_class",
    "pg_attribute",
    "pg_type",
    "pg_proc",
    "pg_operator",
    "pg_cast",
    "pg_collation",
    "pg_language",
    "pg_extension",
    "pg_roles",
    "pg_auth_members",
    "pg_db_role_setting",
    "pg_rewrite",
    "pg_attrdef",
    "pg_constraint",
    "pg_index",
    "pg_sequence",
    "pg_range",
    "pg_enum",
    "pg_aggregate",
    "pg_am",
    "pg_amop",
    "pg_amproc",
    "pg_opclass",
    "pg_opfamily",
    "pg_partitioned_table",
    "pg_policy",
    "pg_trigger",
    "pg_database",
    "pg_parameter_acl",
    "pg_tablespace",
    "pg_inherits",
    "pg_ts_parser",
    "pg_ts_template",
    "pg_ts_dict",
    "pg_ts_config",
    "pg_ts_config_map",
    "pg_depend",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Field {
    Scalar,
    Reference(&'static str),
    References(&'static str),
    Columns(&'static str),
    Column(&'static str),
    Authorization,
    Definition,
    Physical,
    Address,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Uncovered {
    Version,
    Class,
    Field,
    Reference,
    Definition,
}

type Result<T> = std::result::Result<T, Uncovered>;

impl From<logical::Uncovered> for Uncovered {
    fn from(_: logical::Uncovered) -> Self {
        Self::Reference
    }
}

pub(super) fn fields(class: &str, major: u32) -> Result<&'static [(&'static str, &'static str)]> {
    if !matches!(major, 16 | 18) {
        return Err(Uncovered::Version);
    }
    layout(class, major).ok_or(Uncovered::Class)
}

/// Selecting known columns alone cannot notice a newly added catalog
/// property. Compare the snapshot's own complete relation descriptors before
/// accepting any property fingerprint, including changes within a major.
pub(super) fn qualify_layout(catalog: &Catalog, major: u32) -> Result<()> {
    let namespaces = catalog.rows.get("pg_namespace").ok_or(Uncovered::Class)?;
    let namespace = namespaces
        .iter()
        .find(|row| logical::string(row, "nspname") == Ok("pg_catalog"))
        .ok_or(Uncovered::Class)?;
    let namespace = logical::number(namespace, "oid")?;
    let relations = catalog.rows.get("pg_class").ok_or(Uncovered::Class)?;
    let attributes = catalog.rows.get("pg_attribute").ok_or(Uncovered::Class)?;
    let mut columns: BTreeMap<u32, Vec<(i32, String, String, u32)>> = BTreeMap::new();
    for attribute in attributes {
        let number = logical::signed(attribute, "attnum")?;
        if number <= 0 || attribute.get("attisdropped") == Some(&Value::Bool(true)) {
            continue;
        }
        let type_row = catalog.row("pg_type", logical::number(attribute, "atttypid")?)?;
        columns
            .entry(logical::number(attribute, "attrelid")?)
            .or_default()
            .push((
                number,
                logical::string(attribute, "attname")?.into(),
                logical::string(type_row, "typname")?.into(),
                logical::number(type_row, "typnamespace")?,
            ));
    }
    for entries in columns.values_mut() {
        entries.sort();
    }
    for &class in CLASSES {
        let mut found = relations.iter().filter(|row| {
            logical::number(row, "relnamespace") == Ok(namespace)
                && logical::string(row, "relname") == Ok(class)
        });
        let relation = found.next().ok_or(Uncovered::Class)?;
        if found.next().is_some() {
            return Err(Uncovered::Class);
        }
        let actual = columns
            .get(&logical::number(relation, "oid")?)
            .ok_or(Uncovered::Class)?;
        let expected = fields(class, major)?;
        if actual.len() != expected.len()
            || unclassified(
                actual.iter().zip(expected),
                |((_, name, kind, ns), (n, k))| {
                    (name == n && kind == k && *ns == namespace)
                        .then(|| field_coverage(class, name, kind))
                        .flatten()
                },
            )
            .next()
            .is_some()
        {
            return Err(Uncovered::Field);
        }
    }
    Ok(())
}

// Coverage does not reinterpret values: normalization and the frozen layout
// remain engine-owned, including the strict default for unknown OID fields.
fn field_coverage(class: &str, name: &str, kind: &str) -> Option<Coverage> {
    field(class, name, kind).ok().map(|field| match field {
        Field::Authorization => Coverage::WithReason(
            "authorization metadata does not determine creation bindings (DEC-1274.1)",
        ),
        Field::Physical => {
            Coverage::WithReason("physical bookkeeping is not a resolution prerequisite (ADR-0016)")
        }
        Field::Scalar
        | Field::Reference(_)
        | Field::References(_)
        | Field::Columns(_)
        | Field::Column(_)
        | Field::Definition
        | Field::Address => Coverage::Classified,
    })
}

/// Field names come from a qualified layout, never a target-supplied SQL
/// identifier. The reference map is semantic: an `oid` suffix is no proof
/// that a number refers to an object, nor which catalog owns it.
pub(super) fn field(class: &str, name: &str, kind: &str) -> Result<Field> {
    use Field::*;
    if name == "oid" {
        return Ok(Physical);
    }
    let physical = match class {
        // Storage locations, planner statistics, vacuum horizons and hints
        // change without changing resolution. Live membership is captured
        // separately; relnatts includes dropped physical attribute slots.
        "pg_class" => [
            "relfilenode",
            "relpages",
            "reltuples",
            "relallvisible",
            "relallfrozen",
            "reltoastrelid",
            "relnatts",
            "relchecks",
            "relhasindex",
            "relhasrules",
            "relhastriggers",
            "relhassubclass",
            "relrewrite",
            "relfrozenxid",
            "relminmxid",
        ]
        .contains(&name),
        "pg_attribute" => ["attnum", "attcacheoff", "attstattarget"].contains(&name),
        "pg_database" => ["datfrozenxid", "datminmxid"].contains(&name),
        // This is always a masked placeholder in the public view. Reading
        // pg_authid's password hash is neither required nor permitted here.
        "pg_roles" => name == "rolpassword",
        "pg_index" => name == "indcheckxmin",
        _ => false,
    };
    if physical {
        return Ok(Physical);
    }
    if kind == "_aclitem"
        || matches!(
            (class, name),
            ("pg_namespace", "nspowner")
                | ("pg_class", "relowner")
                | ("pg_type", "typowner")
                | ("pg_proc", "proowner")
                | ("pg_operator", "oprowner")
                | ("pg_collation", "collowner")
                | ("pg_language", "lanowner")
                | ("pg_extension", "extowner")
                | ("pg_opclass", "opcowner")
                | ("pg_opfamily", "opfowner")
                | ("pg_ts_dict", "dictowner")
                | ("pg_ts_config", "cfgowner")
                | ("pg_tablespace", "spcowner")
                | ("pg_database", "datdba")
        )
    {
        return Ok(Authorization);
    }
    if kind == "pg_node_tree" {
        return Ok(Definition);
    }
    if class == "pg_depend" {
        return Ok(Address);
    }
    let reference = match (class, name) {
        ("pg_auth_members", "roleid" | "member" | "grantor")
        | ("pg_db_role_setting", "setrole") => Some("pg_authid"),
        ("pg_class", "relnamespace")
        | ("pg_type", "typnamespace")
        | ("pg_proc", "pronamespace")
        | ("pg_operator", "oprnamespace")
        | ("pg_collation", "collnamespace")
        | ("pg_extension", "extnamespace")
        | ("pg_constraint", "connamespace")
        | ("pg_opclass", "opcnamespace")
        | ("pg_opfamily", "opfnamespace")
        | ("pg_ts_parser", "prsnamespace")
        | ("pg_ts_template", "tmplnamespace")
        | ("pg_ts_dict", "dictnamespace")
        | ("pg_ts_config", "cfgnamespace") => Some("pg_namespace"),
        ("pg_class", "reltype" | "reloftype")
        | ("pg_attribute", "atttypid")
        | ("pg_type", "typelem" | "typarray" | "typbasetype")
        | ("pg_proc", "prorettype" | "provariadic")
        | ("pg_operator", "oprleft" | "oprright" | "oprresult")
        | ("pg_cast", "castsource" | "casttarget")
        | ("pg_constraint", "contypid")
        | ("pg_sequence", "seqtypid")
        | ("pg_range", "rngtypid" | "rngsubtype" | "rngmultitypid")
        | ("pg_enum", "enumtypid")
        | ("pg_aggregate", "aggtranstype" | "aggmtranstype")
        | ("pg_amop", "amoplefttype" | "amoprighttype")
        | ("pg_amproc", "amproclefttype" | "amprocrighttype")
        | ("pg_opclass", "opcintype" | "opckeytype") => Some("pg_type"),
        ("pg_inherits", "inhrelid" | "inhparent")
        | ("pg_attribute", "attrelid")
        | ("pg_type", "typrelid")
        | ("pg_rewrite", "ev_class")
        | ("pg_attrdef", "adrelid")
        | ("pg_constraint", "conrelid" | "conindid" | "confrelid")
        | ("pg_index", "indexrelid" | "indrelid")
        | ("pg_sequence", "seqrelid")
        | ("pg_partitioned_table", "partrelid" | "partdefid")
        | ("pg_policy", "polrelid")
        | ("pg_trigger", "tgrelid" | "tgconstrrelid" | "tgconstrindid") => Some("pg_class"),
        (
            "pg_type",
            "typsubscript" | "typinput" | "typoutput" | "typreceive" | "typsend" | "typmodin"
            | "typmodout" | "typanalyze",
        )
        | ("pg_proc", "prosupport")
        | ("pg_operator", "oprcode" | "oprrest" | "oprjoin")
        | ("pg_cast", "castfunc")
        | ("pg_language", "lanplcallfoid" | "laninline" | "lanvalidator")
        | ("pg_range", "rngcanonical" | "rngsubdiff")
        | (
            "pg_aggregate",
            "aggfnoid" | "aggtransfn" | "aggfinalfn" | "aggcombinefn" | "aggserialfn"
            | "aggdeserialfn" | "aggmtransfn" | "aggminvtransfn" | "aggmfinalfn",
        )
        | ("pg_am", "amhandler")
        | ("pg_amproc", "amproc")
        | ("pg_ts_parser", "prsstart" | "prstoken" | "prsend" | "prsheadline" | "prslextype")
        | ("pg_ts_template", "tmplinit" | "tmpllexize")
        | ("pg_trigger", "tgfoid") => Some("pg_proc"),
        ("pg_operator", "oprcom" | "oprnegate")
        | ("pg_aggregate", "aggsortop")
        | ("pg_amop", "amopopr") => Some("pg_operator"),
        ("pg_attribute", "attcollation")
        | ("pg_type", "typcollation")
        | ("pg_range", "rngcollation") => Some("pg_collation"),
        ("pg_proc", "prolang") => Some("pg_language"),
        ("pg_class", "relam")
        | ("pg_amop", "amopmethod")
        | ("pg_opclass", "opcmethod")
        | ("pg_opfamily", "opfmethod") => Some("pg_am"),
        ("pg_amop", "amopfamily" | "amopsortfamily")
        | ("pg_amproc", "amprocfamily")
        | ("pg_opclass", "opcfamily") => Some("pg_opfamily"),
        ("pg_range", "rngsubopc") => Some("pg_opclass"),
        ("pg_ts_dict", "dicttemplate") => Some("pg_ts_template"),
        ("pg_ts_config", "cfgparser") => Some("pg_ts_parser"),
        ("pg_ts_config_map", "mapcfg") => Some("pg_ts_config"),
        ("pg_ts_config_map", "mapdict") => Some("pg_ts_dict"),
        ("pg_constraint", "conparentid") | ("pg_trigger", "tgconstraint") => Some("pg_constraint"),
        ("pg_trigger", "tgparentid") => Some("pg_trigger"),
        ("pg_db_role_setting", "setdatabase") => Some("pg_database"),
        // Placement references retain their logical identity. Whether scratch
        // can reproduce a nondefault location is a reconstruction question.
        ("pg_class", "reltablespace") | ("pg_database", "dattablespace") => Some("pg_tablespace"),
        _ => None,
    };
    if let Some(class) = reference {
        return Ok(Reference(class));
    }
    match (class, name) {
        ("pg_proc", "proargtypes" | "proallargtypes" | "protrftypes") => Ok(References("pg_type")),
        ("pg_extension", "extconfig") => Ok(References("pg_class")),
        ("pg_constraint", "conpfeqop" | "conppeqop" | "conffeqop" | "conexclop") => {
            Ok(References("pg_operator"))
        }
        ("pg_index", "indcollation") | ("pg_partitioned_table", "partcollation") => {
            Ok(References("pg_collation"))
        }
        ("pg_index", "indclass") | ("pg_partitioned_table", "partclass") => {
            Ok(References("pg_opclass"))
        }
        ("pg_policy", "polroles") => Ok(References("pg_authid")),
        ("pg_constraint", "conkey") => Ok(Columns("conrelid")),
        ("pg_constraint", "confkey" | "confdelsetcols") => Ok(Columns("confrelid")),
        ("pg_index", "indkey") => Ok(Columns("indrelid")),
        // Per-key DESC / NULLS FIRST flags, not attribute numbers.
        ("pg_index", "indoption") => Ok(Scalar),
        ("pg_partitioned_table", "partattrs") => Ok(Columns("partrelid")),
        ("pg_trigger", "tgattr") => Ok(Columns("tgrelid")),
        ("pg_attrdef", "adnum") => Ok(Column("adrelid")),
        _ if matches!(
            kind,
            "oid" | "regproc" | "oidvector" | "_oid" | "int2vector"
        ) =>
        {
            Err(Uncovered::Field)
        }
        _ => Ok(Scalar),
    }
}

/// An internal constraint trigger's definition without its OID-bearing name.
/// Only the name token of the `CREATE CONSTRAINT TRIGGER` prefix is
/// replaced: the same spelling elsewhere, such as a relation named after a
/// trigger, is the relation's and stays. `pg_get_triggerdef` quotes the name
/// as an identifier, so `RI_ConstraintTrigger_...` always appears quoted
/// (measured on 16 and 18); any other shape refuses.
fn without_trigger_name(rendered: &str, name: &str) -> Result<String> {
    const PREFIX: &str = "CREATE CONSTRAINT TRIGGER ";
    let rest = rendered.strip_prefix(PREFIX).ok_or(Uncovered::Definition)?;
    let quoted = format!("\"{}\"", name.replace('"', "\"\""));
    let tail = [quoted.as_str(), name]
        .into_iter()
        .find_map(|token| rest.strip_prefix(token)?.strip_prefix(' '))
        .ok_or(Uncovered::Definition)?;
    Ok(format!("{PREFIX}<internal constraint trigger> {tail}"))
}

/// A column's options as the user set them (DEC-3624.1): the engine's own key
/// is left out, and a column left with none is the NULL a column without
/// options reads as. Servers of one family disagree on whether the key is
/// written at all, and where it is its number differs from one relation to the
/// next, so a capture that kept it would differ from its own recreation. Done
/// on the value and not in the read, because the read hands every field over
/// as the catalog's own `to_jsonb` and the layout check compares those kinds.
fn without_engine_option(value: &Value) -> Result<Value> {
    if value.is_null() {
        return Ok(Value::Null);
    }
    let kept = value
        .as_array()
        .ok_or(Uncovered::Field)?
        .iter()
        .map(|option| {
            option
                .as_str()
                .ok_or(Uncovered::Field)
                .map(|text| (option, text))
        })
        .filter(|entry| {
            entry.as_ref().map_or(true, |(_, text)| {
                text.split('=').next() != Some(crate::catalog::engine_column_option_key!())
            })
        })
        .map(|entry| entry.map(|(option, _)| option.clone()))
        .collect::<Result<Vec<_>>>()?;
    Ok(if kept.is_empty() {
        Value::Null
    } else {
        Value::Array(kept)
    })
}

fn reference(catalog: &Catalog, class: &str, value: &Value) -> Result<Value> {
    let oid = value
        .as_u64()
        .and_then(|n| u32::try_from(n).ok())
        .ok_or(Uncovered::Reference)?;
    if oid == 0 {
        return Ok(Value::Null);
    }
    // The built-in default tablespace is an engine-defined logical name;
    // capture reads pg_tablespace before using this path, like other classes.
    Ok(serde_json::to_value(catalog.object(class, oid)?).expect("object identity serializes"))
}

fn column(catalog: &Catalog, row: &Row, owner: &str, value: &Value) -> Result<Value> {
    let attribute = value
        .as_i64()
        .and_then(|n| i32::try_from(n).ok())
        .ok_or(Uncovered::Reference)?;
    if attribute == 0 {
        return Ok(Value::Null);
    } // index expression slot
    Ok(
        serde_json::to_value(catalog.column(logical::number(row, owner)?, attribute)?)
            .expect("column identity serializes"),
    )
}

pub(super) fn normalize(
    catalog: &Catalog,
    class: &str,
    row: &Row,
    major: u32,
) -> Result<BTreeMap<String, Value>> {
    let layout = fields(class, major)?;
    if row.len() != layout.len() + 1 || !row.contains_key("__definitions") {
        return Err(Uncovered::Field);
    }
    let definitions = row["__definitions"]
        .as_object()
        .ok_or(Uncovered::Definition)?;
    let mut expected_definitions: Vec<_> = layout
        .iter()
        .filter(|(_, kind)| *kind == "pg_node_tree")
        .map(|(name, _)| *name)
        .collect();
    let complete = matches!(
        class,
        "pg_proc" | "pg_rewrite" | "pg_constraint" | "pg_index" | "pg_trigger"
    );
    if complete {
        expected_definitions.push("complete");
    }
    let provider = matches!(class, "pg_collation" | "pg_database");
    if provider {
        expected_definitions.push("actual_provider_version");
    }
    if definitions.len() != expected_definitions.len()
        || expected_definitions
            .iter()
            .any(|key| !definitions.contains_key(*key))
    {
        return Err(Uncovered::Definition);
    }
    let mut output = BTreeMap::new();
    if provider {
        let actual = &definitions["actual_provider_version"];
        // A version this login may not ask for is recorded as that, never as
        // the NULL of a provider that has none (DEC-3437.1).
        let unreadable = *actual == serde_json::json!({"unreadable": true});
        if !unreadable
            && !actual.is_null()
            && !actual.as_str().is_some_and(|value| !value.is_empty())
        {
            return Err(Uncovered::Definition);
        }
        output.insert("actual_provider_version".into(), actual.clone());
    }
    if class == "pg_class" {
        // SELECT * and named-composite input depend on live column order.
        // Dropped physical slots do not; ordinal OIDs/attnums never survive.
        output.insert(
            "column_order".into(),
            serde_json::to_value(catalog.ordered_columns(logical::number(row, "oid")?)?)
                .expect("column identities serialize"),
        );
    }
    // An internal constraint trigger's name embeds its OID; its identity is
    // its relation, constraint and function instead (logical.rs). The name is
    // neither a property nor part of its rendered definition.
    let oid_named = class == "pg_trigger" && logical::internal_constraint_trigger(row)?;
    if complete {
        let mut definition = definitions["complete"].clone();
        let required = class != "pg_proc" || matches!(logical::string(row, "prokind")?, "f" | "p");
        if required && !definition.as_str().is_some_and(|s| !s.is_empty()) {
            return Err(Uncovered::Definition);
        }
        if !required && !definition.is_null() {
            return Err(Uncovered::Definition);
        }
        if oid_named {
            let name = logical::string(row, "tgname")?;
            let rendered = definition.as_str().ok_or(Uncovered::Definition)?;
            definition = Value::String(without_trigger_name(rendered, name)?);
        }
        output.insert("engine_definition".to_owned(), definition);
    }
    for &(name, kind) in layout {
        if oid_named && name == "tgname" {
            continue;
        }
        let value = row.get(name).ok_or(Uncovered::Field)?;
        let normalized = match field(class, name, kind)? {
            Field::Physical | Field::Authorization => continue,
            Field::Scalar if (class, name) == ("pg_attribute", "attoptions") => {
                without_engine_option(value)?
            }
            Field::Scalar => {
                // The raw pass uses a boolean presence marker instead of
                // invoking an unqualified array element's output function.
                // That marker is not a canonical property or a verifier.
                if kind == "anyarray" && !value.is_null() && !value.is_array() {
                    return Err(Uncovered::Definition);
                }
                value.clone()
            }
            Field::Reference(class) => reference(catalog, class, value)?,
            Field::References(class) => {
                if value.is_null() {
                    Value::Null
                } else {
                    Value::Array(
                        value
                            .as_array()
                            .ok_or(Uncovered::Reference)?
                            .iter()
                            .map(|v| reference(catalog, class, v))
                            .collect::<Result<Vec<_>>>()?,
                    )
                }
            }
            Field::Column(owner) => column(catalog, row, owner, value)?,
            Field::Columns(owner) => {
                if value.is_null() {
                    Value::Null
                } else {
                    Value::Array(
                        value
                            .as_array()
                            .ok_or(Uncovered::Reference)?
                            .iter()
                            .map(|v| column(catalog, row, owner, v))
                            .collect::<Result<Vec<_>>>()?,
                    )
                }
            }
            Field::Definition => {
                let definition = definitions.get(name).ok_or(Uncovered::Definition)?;
                // A present private node must have its complete engine output.
                // pg_node_tree's <> is the engine's explicit null node.
                let absent = value.is_null() || value.as_str() == Some("<>");
                if !absent && !definition.as_str().is_some_and(|s| !s.is_empty()) {
                    return Err(Uncovered::Definition);
                }
                if absent && !definition.is_null() {
                    return Err(Uncovered::Definition);
                }
                definition.clone()
            }
            Field::Address => return Err(Uncovered::Class),
        };
        output.insert(name.to_owned(), normalized);
    }
    Ok(output)
}

/// Dependency and extension-membership identities are composed from logical
/// object/subobject addresses. Catalog OIDs and object OIDs are only lookup
/// keys and do not survive normalization.
pub(super) fn address_row(
    catalog: &Catalog,
    class: &str,
    row: &Row,
    major: u32,
) -> Result<(ObjectIdentity, BTreeMap<String, Value>)> {
    let layout = fields(class, major)?;
    if row.len() != layout.len() + 1
        || row.get("__definitions") != Some(&json!({}))
        || layout.iter().any(|(field, _)| !row.contains_key(*field))
    {
        return Err(Uncovered::Field);
    }
    let (object, reference, kind) = match class {
        "pg_depend" => (
            catalog.address(
                logical::number(row, "classid")?,
                logical::number(row, "objid")?,
                logical::signed(row, "objsubid")?,
            )?,
            Some(catalog.address(
                logical::number(row, "refclassid")?,
                logical::number(row, "refobjid")?,
                logical::signed(row, "refobjsubid")?,
            )?),
            logical::string(row, "deptype")?,
        ),
        _ => return Err(Uncovered::Class),
    };
    let mut signature = vec![object];
    signature.extend(reference);
    let identity = ObjectIdentity {
        class: class.into(),
        name: vec![kind.into()],
        signature,
    };
    Ok((identity, BTreeMap::new()))
}

include!("catalog_fields.rs");

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_qualified_reference_column_has_an_explicit_disposition() {
        for major in [16, 18] {
            let unknown_classes: Vec<_> = unclassified(CLASSES, |class| {
                fields(class, major).ok().map(|_| Coverage::Classified)
            })
            .collect();
            assert!(unknown_classes.is_empty(), "PG{major} {unknown_classes:?}");
            for class in CLASSES {
                let unknown: Vec<_> =
                    unclassified(fields(class, major).unwrap(), |(name, kind)| {
                        field_coverage(class, name, kind)
                    })
                    .collect();
                assert!(unknown.is_empty(), "PG{major} {class}: {unknown:?}");
            }
        }
        assert_eq!(field("pg_proc", "future_ref", "oid"), Err(Uncovered::Field));
        assert_eq!(fields("pg_proc", 17), Err(Uncovered::Version));
        assert_eq!(fields("pg_future", 18), Err(Uncovered::Class));
    }

    /// Only the trigger's own name token is normalized, as
    /// `pg_get_triggerdef` renders it on 16 and 18. A relation spelled like
    /// the trigger keeps its spelling, and a definition of any other shape
    /// is refused rather than half-normalized.
    #[test]
    fn only_the_internal_trigger_name_token_is_normalized() {
        let name = "RI_ConstraintTrigger_a_1780903";
        let rendered = |relation: &str| {
            format!(
                "CREATE CONSTRAINT TRIGGER \"{name}\" AFTER DELETE ON app.\"{relation}\" \
                 FROM app.c NOT DEFERRABLE INITIALLY IMMEDIATE FOR EACH ROW \
                 EXECUTE FUNCTION \"RI_FKey_noaction_del\"()"
            )
        };
        assert_eq!(
            without_trigger_name(&rendered("p"), name).unwrap(),
            rendered("p").replace(&format!("\"{name}\""), "<internal constraint trigger>")
        );
        let collided = without_trigger_name(&rendered(name), name).unwrap();
        assert!(collided.starts_with("CREATE CONSTRAINT TRIGGER <internal constraint trigger> "));
        assert!(collided.contains(&format!("ON app.\"{name}\"")));
        for wrong in [
            rendered("p").replace("CREATE CONSTRAINT", "CREATE"),
            rendered("p").replace(name, "RI_ConstraintTrigger_a_1"),
        ] {
            assert!(without_trigger_name(&wrong, name).is_err(), "{wrong}");
        }
    }

    /// DEC-3624.1: the engine's own key is not a property of the column.
    #[test]
    fn a_columns_options_are_fingerprinted_without_the_engines_own_key() {
        let of = |value: Value| without_engine_option(&value).unwrap();
        assert_eq!(of(json!(["pg_attver=1"])), Value::Null);
        assert_eq!(of(json!(["pg_attver=1"])), of(Value::Null));
        assert_eq!(
            of(json!(["pg_attver=1", "n_distinct=5"])),
            of(json!(["n_distinct=5"]))
        );
        assert_eq!(
            of(json!(["n_distinct=5", "pg_attver=2"])),
            of(json!(["pg_attver=9", "n_distinct=5"]))
        );
        // Negative: a user's option is a property, and a longer name is not the key.
        assert_ne!(of(json!(["n_distinct=5"])), Value::Null);
        assert_ne!(of(json!(["pg_attver_x=1"])), Value::Null);
        // An answer of another shape is refused, not read as no options.
        assert_eq!(
            without_engine_option(&json!("pg_attver=1")),
            Err(Uncovered::Field)
        );
        assert_eq!(without_engine_option(&json!([1])), Err(Uncovered::Field));
    }

    #[test]
    fn owners_and_acls_are_authorization_metadata_not_prerequisites() {
        for (class, name, kind) in [
            ("pg_class", "relowner", "oid"),
            ("pg_class", "relacl", "_aclitem"),
            ("pg_proc", "proowner", "oid"),
            ("pg_proc", "proacl", "_aclitem"),
            ("pg_namespace", "nspowner", "oid"),
            ("pg_namespace", "nspacl", "_aclitem"),
            ("pg_type", "typowner", "oid"),
            ("pg_attribute", "attacl", "_aclitem"),
            ("pg_database", "datdba", "oid"),
        ] {
            assert_eq!(
                field(class, name, kind),
                Ok(Field::Authorization),
                "{class}.{name}"
            );
        }
        // Role catalogs keep their references: membership and role settings
        // are the deployer's context, and they are never transitioned.
        assert_eq!(
            field("pg_auth_members", "roleid", "oid"),
            Ok(Field::Reference("pg_authid"))
        );
        assert_eq!(
            field("pg_proc", "prorettype", "oid"),
            Ok(Field::Reference("pg_type"))
        );
        for class in ["pg_shdepend", "pg_init_privs", "pg_default_acl"] {
            assert!(
                !CLASSES.contains(&class),
                "{class} is not a prerequisite class"
            );
        }
    }
}

#[cfg(test)]
#[path = "translation2162_tests.rs"]
mod translation2162;
