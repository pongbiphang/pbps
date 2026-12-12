//! Fixed catalog SQL for the owned capture. Identifier interpolation comes
//! only from the qualified adapter layouts, never from retained SQL or a
//! target-supplied object name. All source-bearing results stay in memory.

use super::properties::{self, Field, Uncovered};
use super::render::Selection;

type Result<T> = std::result::Result<T, Uncovered>;

/// Whether this login may ask each provider for its current version. A server
/// can revoke EXECUTE on either function from PUBLIC, and the engine checks it
/// when the statement starts, a branch never taken included, so a login
/// without it must not be sent the name (measured on 16 and 18).
#[derive(Debug, Clone, Copy)]
pub(super) struct Providers {
    pub(super) collation: bool,
    pub(super) database: bool,
}

pub(super) const PROVIDERS: &str = "\
SELECT pg_catalog.has_function_privilege('pg_catalog.pg_collation_actual_version(oid)', 'EXECUTE')::pg_catalog.text AS collations,
       pg_catalog.has_function_privilege('pg_catalog.pg_database_collation_actual_version(oid)', 'EXECUTE')::pg_catalog.text AS database_default";

/// The first pass, which renders nothing, takes no `rendering`.
pub(super) fn batch(major: u32, rendering: Option<(&Selection, Providers)>) -> Result<String> {
    let mut parts = Vec::new();
    for &class in properties::CLASSES {
        let selected = rendering.map_or_else(
            || "false".to_owned(),
            |(selection, _)| selection.predicate(class),
        );
        let mut columns = Vec::new();
        let mut definitions = Vec::new();
        for &(name, kind) in properties::fields(class, major)? {
            let qualified = format!("c.{name}");
            let field = properties::field(class, name, kind)?;
            let expression = match field {
                // regproc's JSON output is a live-cache name. Read the number
                // and resolve it against this snapshot's pg_proc instead.
                _ if matches!(kind, "oid" | "regproc") => format!("{qualified}::oid::bigint"),
                _ if matches!(kind, "oidvector" | "_oid") => {
                    format!("{qualified}::oid[]::bigint[]")
                }
                _ if kind == "int2vector" => format!("{qualified}::smallint[]"),
                // A non-null missing-value array may call a user-defined
                // output routine. The first pass records presence only; its
                // element type must qualify before rendering the second pass.
                _ if kind == "anyarray" => {
                    format!(
                        "CASE WHEN {qualified} IS NULL THEN NULL WHEN {selected} THEN pg_catalog.to_jsonb({qualified}) ELSE 'true'::jsonb END"
                    )
                }
                Field::Scalar
                | Field::Reference(_)
                | Field::References(_)
                | Field::Columns(_)
                | Field::Column(_)
                | Field::Definition
                | Field::Authorization
                | Field::Physical
                | Field::Address => qualified.clone(),
            };
            columns.push(format!("'{name}', {expression}"));
            if field == Field::Definition {
                let definition = if rendering.is_some() {
                    let renderer = renderer(class, name)?;
                    format!(
                        "CASE WHEN {qualified} IS NULL OR {qualified}::text = '<>' OR NOT ({selected}) THEN NULL ELSE {renderer} END"
                    )
                } else {
                    "NULL".to_owned()
                };
                definitions.push(format!("'{name}', {definition}"));
            }
        }
        if let Some(function) = provider_version(class) {
            // The provider's current version is outside MVCC. False is the
            // raw/unselected marker; NULL is a qualified provider absence;
            // the object is a version this login may not ask for.
            let actual = if let Some((_, providers)) = rendering {
                let may_ask = if class == "pg_collation" {
                    providers.collation
                } else {
                    providers.database
                };
                let version = if may_ask {
                    format!("pg_catalog.to_jsonb(pg_catalog.{function}(c.oid))")
                } else {
                    "pg_catalog.jsonb_build_object('unreadable', true)".into()
                };
                format!("CASE WHEN {selected} THEN {version} ELSE 'false'::jsonb END")
            } else {
                "'false'::jsonb".into()
            };
            definitions.push(format!("'actual_provider_version', {actual}"));
        }
        if let Some(definition) = complete_definition(class) {
            let definition = if rendering.is_some() {
                format!("CASE WHEN {selected} THEN {definition} ELSE NULL END")
            } else {
                "NULL".into()
            };
            definitions.push(format!("'complete', {definition}"));
        }
        columns.push(format!(
            "'__definitions', pg_catalog.jsonb_build_object({})",
            definitions.join(", ")
        ));
        let row = format!("pg_catalog.jsonb_build_object({})", columns.join(", "));
        let witness = row_witness(class, major)?;
        // The rendering pass reads the selected rows alone: an unselected
        // row renders nothing, so it is the first pass's row unchanged and
        // the caller keeps that one (#1538).
        let filter = clause(class, rendering.map(|_| selected.as_str()));
        // A marker represents an empty but successfully read catalog. Each
        // following row is fetched through the same snapshot cursor; a large
        // unrelated catalog must not become one oversized JSON value.
        parts.push(format!("SELECT '{class}' AS part, NULL::text AS body, NULL::text AS witness UNION ALL SELECT '{class}', {row}::text, {witness}::text FROM pg_catalog.{class} c {filter}"));
    }
    Ok(parts.join("\nUNION ALL\n"))
}

pub(super) fn witness(major: u32) -> Result<String> {
    properties::CLASSES
        .iter()
        .map(|class| {
            let witness = row_witness(class, major)?;
            Ok(format!("SELECT '{class}' AS part, NULL::text AS witness UNION ALL SELECT '{class}', {witness}::text FROM pg_catalog.{class} c {}", clause(class, None)))
        })
        .collect::<Result<Vec<_>>>()
        .map(|parts| parts.join("\nUNION ALL\n"))
}

fn row_witness(class: &str, major: u32) -> Result<String> {
    if class != "pg_roles" {
        // MVCC coordinates detect change-and-restore within this capture.
        // They never enter fingerprints or target/scratch identity matching.
        return Ok("pg_catalog.jsonb_build_array(c.ctid::text, c.xmin::text)".into());
    }
    // The public view has no tuple version. Compare every qualified public
    // value and complete membership in the same fresh cursor snapshot instead
    // of requiring pg_authid/password access. This equality check does not
    // certify a change-and-restore interval (DEC-882.1).
    let columns = properties::fields(class, major)?
        .iter()
        .filter(|(name, _)| *name != "rolpassword")
        .map(|(name, _)| format!("'{name}', c.{name}"))
        .collect::<Vec<_>>()
        .join(", ");
    Ok(format!("pg_catalog.jsonb_build_object({columns})"))
}

/// The rows a class is read for, and, in the rendering pass, the selection
/// on top of them. Each predicate is grouped whole before the next is
/// joined: `pg_db_role_setting`'s is a disjunction, and an ungrouped `AND`
/// would bind only its second half (#1538 review).
fn clause(class: &str, selected: Option<&str>) -> String {
    let scope = match class {
        "pg_database" => Some("c.datname = current_database()"),
        "pg_db_role_setting" => Some(
            "c.setdatabase = 0 OR c.setdatabase = (SELECT oid FROM pg_catalog.pg_database WHERE datname = current_database())",
        ),
        _ => None,
    };
    let predicates = scope
        .into_iter()
        .chain(selected)
        .map(|predicate| format!("({predicate})"))
        .collect::<Vec<_>>();
    if predicates.is_empty() {
        String::new()
    } else {
        format!("WHERE {}", predicates.join(" AND "))
    }
}

fn renderer(class: &str, field: &str) -> Result<&'static str> {
    Ok(match (class, field) {
        ("pg_class", "relpartbound") => "pg_catalog.pg_get_expr(c.relpartbound, c.oid, false)",
        ("pg_type", "typdefaultbin") => "pg_catalog.pg_get_expr(c.typdefaultbin, 0, false)",
        ("pg_proc", "proargdefaults") => "pg_catalog.pg_get_expr(c.proargdefaults, 0, false)",
        ("pg_proc", "prosqlbody") => "pg_catalog.pg_get_functiondef(c.oid)",
        ("pg_rewrite", "ev_action" | "ev_qual") => "pg_catalog.pg_get_ruledef(c.oid, false)",
        ("pg_attrdef", "adbin") => "pg_catalog.pg_get_expr(c.adbin, c.adrelid, false)",
        ("pg_constraint", "conbin") => "pg_catalog.pg_get_constraintdef(c.oid, false)",
        ("pg_index", "indexprs" | "indpred") => {
            "pg_catalog.pg_get_indexdef(c.indexrelid, 0, false)"
        }
        ("pg_partitioned_table", "partexprs") => {
            "pg_catalog.pg_get_expr(c.partexprs, c.partrelid, false)"
        }
        ("pg_policy", "polqual") => "pg_catalog.pg_get_expr(c.polqual, c.polrelid, false)",
        ("pg_policy", "polwithcheck") => {
            "pg_catalog.pg_get_expr(c.polwithcheck, c.polrelid, false)"
        }
        ("pg_trigger", "tgqual") => "pg_catalog.pg_get_triggerdef(c.oid, false)",
        _ => return Err(Uncovered::Definition),
    })
}

fn complete_definition(class: &str) -> Option<&'static str> {
    match class {
        "pg_proc" => Some(
            "CASE WHEN c.prokind IN ('f', 'p') THEN pg_catalog.pg_get_functiondef(c.oid) ELSE NULL END",
        ),
        "pg_rewrite" => Some("pg_catalog.pg_get_ruledef(c.oid, false)"),
        "pg_constraint" => Some("pg_catalog.pg_get_constraintdef(c.oid, false)"),
        "pg_index" => Some("pg_catalog.pg_get_indexdef(c.indexrelid, 0, false)"),
        "pg_trigger" => Some("pg_catalog.pg_get_triggerdef(c.oid, false)"),
        _ => None,
    }
}

fn provider_version(class: &str) -> Option<&'static str> {
    match class {
        "pg_collation" => Some("pg_collation_actual_version"),
        "pg_database" => Some("pg_database_collation_actual_version"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ASKED: Providers = Providers {
        collation: true,
        database: true,
    };

    /// The engine checks EXECUTE when the statement starts, so a login that
    /// may not ask must not be sent the name in any branch.
    #[test]
    fn a_login_that_may_not_ask_a_provider_is_not_sent_its_function() {
        let selection = Selection::default();
        for (collation, database) in [(true, true), (false, true), (true, false), (false, false)] {
            let providers = Providers {
                collation,
                database,
            };
            let sql = batch(18, Some((&selection, providers))).unwrap();
            let names = |function: &str| sql.contains(&format!("pg_catalog.{function}("));
            assert_eq!(names("pg_collation_actual_version"), collation);
            assert_eq!(names("pg_database_collation_actual_version"), database);
            assert_eq!(sql.contains("'unreadable'"), !(collation && database));
        }
    }

    #[test]
    fn every_expression_property_has_an_engine_renderer_and_unknown_versions_refuse() {
        for major in [16, 18] {
            assert!(batch(major, None).is_ok());
            assert!(batch(major, Some((&Selection::default(), ASKED))).is_ok());
        }
        assert_eq!(
            batch(17, Some((&Selection::default(), ASKED))),
            Err(Uncovered::Version)
        );
        assert_eq!(
            renderer("pg_proc", "future_tree"),
            Err(Uncovered::Definition)
        );
    }
}
