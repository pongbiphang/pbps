use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
    path::Path,
};

use pbps_model::object_ref::Root;
use pbps_model::{ColumnType, ManagedType, TypeDescriptions, TypeRef};

use crate::{
    LoadError, SourceFile, Written,
    dto::{DependsOnDto, DomainTypeDto, EnumTypeDto, KindProbe},
    fmt::{SpelledDeps, render_check, render_depends_on, scalar},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadedType {
    pub name: TypeRef,
    pub definition: ManagedType,
    pub renamed_from: Option<TypeRef>,
    pub value_renames: BTreeMap<String, String>,
    /// The type's and its domain checks' `description:` (#2729).
    pub descriptions: TypeDescriptions,
    /// What this file's `depends_on:` says, kept out of `definition` like a
    /// table's: creation order is invisible in the database (ADR-0002).
    pub depends_on: Written,
}

pub fn load_type_str(path: &Path, text: &str) -> Result<LoadedType, Vec<LoadError>> {
    let fail = |message: String| {
        vec![LoadError::Yaml {
            path: path.into(),
            message,
        }]
    };
    let probe: KindProbe = serde_saphyr::from_str(text).map_err(|e| fail(e.to_string()))?;
    let mut value_renames = BTreeMap::new();
    let mut descriptions = TypeDescriptions::default();
    let (name, definition, renamed_from, depends_on): (_, _, _, DependsOnDto) =
        match (probe.enumeration, probe.domain) {
            (Some(_), None) => {
                let dto: EnumTypeDto =
                    serde_saphyr::from_str(text).map_err(|e| fail(e.to_string()))?;
                let mut seen = BTreeSet::new();
                let mut sources = BTreeSet::new();
                let mut values = Vec::new();
                for entry in dto.values {
                    let (value, from) = match entry {
                        crate::dto::EnumValueDto::Label(value) => (value, None),
                        crate::dto::EnumValueDto::Renamed(value) => {
                            (value.name, value.renamed_from)
                        }
                    };
                    if let Some(from) = from {
                        if !sources.insert(from.clone()) {
                            return Err(fail(format!(
                                "enum `{}`: two labels claim renamed_from `{}`",
                                pbps_model::escape::Escaped(&dto.name),
                                pbps_model::escape::Escaped(&from)
                            )));
                        }
                        value_renames.insert(value.clone(), from);
                    }
                    if !seen.insert(value.clone()) {
                        return Err(fail(format!(
                            "enum `{}` declares value `{}` twice",
                            pbps_model::escape::Escaped(&dto.name),
                            pbps_model::escape::Escaped(&value)
                        )));
                    }
                    values.push(value);
                }
                descriptions.description = dto.description.map(pbps_model::Text::from);
                (
                    dto.name,
                    ManagedType::Enum { values },
                    dto.renamed_from,
                    dto.depends_on,
                )
            }
            (None, Some(_)) => {
                let dto: DomainTypeDto =
                    serde_saphyr::from_str(text).map_err(|e| fail(e.to_string()))?;
                let base = dto
                    .base
                    .parse::<ColumnType>()
                    .map_err(|e| fail(e.to_string()))?;
                descriptions.description = dto.description.map(pbps_model::Text::from);
                let checks = crate::convert::convert_checks(dto.checks, &mut descriptions.checks)
                    .into_iter()
                    .map(|(name, check)| (name, check.expression))
                    .collect();
                let collation = dto
                    .collation
                    .map(|name| name.parse())
                    .transpose()
                    .map_err(|e: pbps_model::TypeParseError| fail(e.to_string()))?;
                (
                    dto.name,
                    ManagedType::Domain {
                        base,
                        not_null: dto.not_null,
                        default: dto.default,
                        checks,
                        collation,
                    },
                    dto.renamed_from,
                    dto.depends_on,
                )
            }
            _ => {
                return Err(fail(
                    "a type file declares exactly one of `enum:` or `domain:`".into(),
                ));
            }
        };
    let name: TypeRef = name
        .parse()
        .map_err(|e: pbps_model::TypeParseError| fail(e.to_string()))?;
    let renamed_from = renamed_from
        .map(|name| name.parse::<TypeRef>())
        .transpose()
        .map_err(|e| fail(e.to_string()))?;
    let mut errs = Vec::new();
    let depends_on = crate::convert::convert_depends_on(
        &SourceFile::new(path, text),
        depends_on,
        Some(Root::Type(name.clone())),
        &mut errs,
    );
    if !errs.is_empty() {
        return Err(errs);
    }
    Ok(LoadedType {
        name,
        definition,
        renamed_from,
        value_renames,
        descriptions,
        depends_on,
    })
}

pub fn render_type(name: &TypeRef, definition: &ManagedType) -> String {
    render_type_with_intents(name, definition, &[])
}

/// Pending rename annotations survive formatting until ids absorb them,
/// using the same one-shot intent rule as tables and roles (SPEC §6.2).
pub fn render_type_with_intents(
    name: &TypeRef,
    definition: &ManagedType,
    pending: &[pbps_model::Intent],
) -> String {
    render_type_with_value_renames(
        name,
        definition,
        pending,
        &BTreeMap::new(),
        &SpelledDeps::default(),
        &TypeDescriptions::default(),
    )
}

pub fn render_type_with_value_renames(
    name: &TypeRef,
    definition: &ManagedType,
    pending: &[pbps_model::Intent],
    value_renames: &BTreeMap<String, String>,
    depends_on: &SpelledDeps,
    descriptions: &TypeDescriptions,
) -> String {
    let mut out = format!(
        "{}: {}\n",
        definition.kind(),
        scalar(&name.raw().to_string())
    );
    for intent in pending {
        if let pbps_model::Intent::RenameType { from, to } = intent
            && to == name
        {
            let _ = writeln!(out, "renamed_from: {}", scalar(&from.raw().to_string()));
        }
    }
    render_depends_on(&mut out, &Root::Type(name.clone()), depends_on);
    if let Some(d) = &descriptions.description {
        let _ = writeln!(out, "description: {}", scalar(d.raw()));
    }
    match definition {
        ManagedType::Enum { values } => {
            let values: Vec<_> = values
                .iter()
                .map(|v| match value_renames.get(v) {
                    Some(from) => {
                        format!("{{name: {}, renamed_from: {}}}", scalar(v), scalar(from))
                    }
                    None => scalar(v),
                })
                .collect();
            let _ = writeln!(out, "values: [{}]", values.join(", "));
        }
        ManagedType::Domain {
            base,
            not_null,
            default,
            checks,
            collation,
        } => {
            let _ = writeln!(out, "type: {}", scalar(&base.raw().to_string()));
            if *not_null {
                out.push_str("not_null: true\n");
            }
            if let Some(name) = collation {
                let _ = writeln!(out, "collation: {}", scalar(&name.raw().to_string()));
            }
            if let Some(value) = default {
                let _ = writeln!(out, "default: {}", scalar(value));
            }
            if !checks.is_empty() {
                out.push_str("checks:\n");
                for (name, expression) in checks {
                    let description = descriptions.checks.get(name);
                    render_check(&mut out, "", name, expression, description);
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn label_annotations_round_trip_beside_schema_and_refuse_ambiguous_sources() {
        let yaml = "enum: app.e\nvalues: [{name: blue, renamed_from: sad}, ok]\n";
        let loaded = load_type_str(Path::new("enum.yml"), yaml).unwrap();
        let plain =
            load_type_str(Path::new("enum.yml"), "enum: app.e\nvalues: [blue, ok]\n").unwrap();
        assert_eq!(loaded.definition, plain.definition);
        assert_eq!(loaded.value_renames["blue"], "sad");
        let rendered = render_type_with_value_renames(
            &loaded.name,
            &loaded.definition,
            &[],
            &loaded.value_renames,
            &Default::default(),
            &Default::default(),
        );
        assert_eq!(
            load_type_str(Path::new("enum.yml"), &rendered).unwrap(),
            loaded
        );
        for yaml in [
            "enum: app.e\nvalues: [{name: blue, renamed_from: sad}, {name: red, renamed_from: sad}]\n",
            "enum: app.e\nvalues: [blue, {name: blue, renamed_from: sad}]\n",
            "enum: app.e\nvalues: [{name: blue, renamed_form: sad}]\n",
            "enum: app.e\nvalues: [{renamed_from: sad}]\n",
        ] {
            assert!(
                load_type_str(Path::new("enum.yml"), yaml).is_err(),
                "{yaml}"
            );
        }
    }

    #[test]
    fn declared_types_round_trip_ordered_labels_and_verbatim_domain_text() {
        for text in [
            "enum: app.mood\nvalues: [sad, 'no', 'null', '0x1f', '', \"line\\nend\"]\n",
            "domain: app.phone\ntype: varchar(20)\nnot_null: true\ncollation: pg_catalog.\"C\"\ndefault: \"'0'\"\nchecks:\n  phone_digits: \"VALUE ~ '^[0-9+ -]+$'\"\n",
        ] {
            let loaded = load_type_str(Path::new("type.yml"), text).unwrap();
            let output = render_type(&loaded.name, &loaded.definition);
            assert_eq!(
                loaded,
                load_type_str(Path::new("type.yml"), &output).unwrap()
            );
        }
    }

    /// A type's and a domain check's `description:` is read and written back, `""`
    /// apart from absent (#2729). Negatives: an unknown field beside it, a check
    /// mapping with no expression, and a description on an enum's label.
    #[test]
    fn type_and_domain_check_descriptions_round_trip() {
        let text = "domain: app.d\ndescription: \"the domain\"\ntype: integer\nchecks:\n  bare: \"VALUE > 0\"\n  empty:\n    expression: \"VALUE > 1\"\n    description: \"\"\n  said:\n    expression: \"VALUE > 2\"\n    description: \"two\\nlines\"\n";
        let loaded = load_type_str(Path::new("type.yml"), text).unwrap();
        let said = |t: Option<&pbps_model::Text>| t.map(|t| t.raw().to_owned());
        let held = &loaded.descriptions;
        assert_eq!(
            said(held.description.as_ref()).as_deref(),
            Some("the domain")
        );
        assert_eq!(said(held.checks.get("bare")), None);
        assert_eq!(said(held.checks.get("empty")).as_deref(), Some(""));
        assert_eq!(said(held.checks.get("said")).as_deref(), Some("two\nlines"));
        let enumeration = load_type_str(
            Path::new("type.yml"),
            "enum: app.e\ndescription: \"\"\nvalues: [a]\n",
        )
        .unwrap();
        for loaded in [loaded, enumeration] {
            let output = render_type_with_value_renames(
                &loaded.name,
                &loaded.definition,
                &[],
                &BTreeMap::new(),
                &Default::default(),
                &loaded.descriptions,
            );
            assert!(output.contains("description:"), "{output}");
            let again = load_type_str(Path::new("type.yml"), &output).unwrap();
            assert_eq!(loaded, again, "{output}");
        }
        let absent = load_type_str(Path::new("type.yml"), "enum: app.e\nvalues: [a]\n").unwrap();
        assert!(absent.descriptions.is_empty());
        for text in [
            "enum: app.e\nvalues: [a]\ndescriptions: x\n",
            "enum: app.e\nvalues: [{name: a, description: x}]\n",
            "domain: app.d\ntype: text\nchecks:\n  c:\n    description: x\n",
            "domain: app.d\ntype: text\nchecks:\n  c:\n    expression: \"VALUE <> ''\"\n    comment: x\n",
        ] {
            assert!(
                load_type_str(Path::new("type.yml"), text).is_err(),
                "{text}"
            );
        }
    }

    #[test]
    fn invalid_type_shapes_and_duplicate_labels_are_refused() {
        for text in [
            "enum: app.e\nvalues: [a]\nvaluess: [b]\n",
            "enum: app.e\ndomain: app.e\nvalues: [a]\n",
            "enum: app.e\nvalues: [a, a]\n",
            "enum: app.e\ntype: text\nvalues: [a]\n",
            "domain: app.d\ntype: text\nvalues: [a]\n",
            "domain: app.d\n",
            "enum: unqualified\nvalues: []\n",
            "enum: app.e[]\nvalues: []\n",
            "range: app.r\ntype: integer\n",
        ] {
            assert!(
                load_type_str(Path::new("type.yml"), text).is_err(),
                "{text}"
            );
        }
        assert!(load_type_str(Path::new("type.yml"), "enum: app.e\nvalues: []\n").is_ok());
    }

    #[test]
    fn two_type_files_cannot_declare_the_same_identity() {
        let dir = std::env::temp_dir().join(format!("pbps-types1635-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.yml"), "enum: APP.Mood\nvalues: [a]\n").unwrap();
        std::fs::write(dir.join("b.yml"), "domain: app.mood\ntype: text\n").unwrap();
        let errors = crate::load_schema_dir(&dir).unwrap_err();
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(
            errors
                .iter()
                .any(|e| e.to_string().contains("already declared")),
            "{errors:?}"
        );
    }
}
