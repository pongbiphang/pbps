//! Report-only census for SQL Server (#2794, DEC-2794.1): the objects of kinds the
//! model does not hold, named by `pull` and by a connected plan as
//! `plan.unheld-object`, and never part of schema state. The sentence for one is
//! the one PostgreSQL's census prints (`pbps_db::catalog::unheld_notice`).
use pbps_db::{Conn, DbError};

use crate::catalog::{get, opt};

/// A kind the census names: the label an object is named by, the plural a notice
/// about hidden objects lists it by, and how the statement reads it. One list
/// serves the query, the decoder, the notice and the support table, so a kind
/// cannot be named in one and missing from another, and a kind's label cannot be
/// put on another kind's rows.
pub(crate) struct Kind {
    pub label: &'static str,
    pub plural: &'static str,
    /// The view that lists it, as `o`, with its filter.
    from: &'static str,
    /// Whether it is in a schema; a database trigger is not.
    in_schema: bool,
    /// What makes one a shipped object, as a 0 or a 1.
    system: &'static str,
    /// The view a server may lack.
    needs: Needs,
}

/// What a kind's view needs of the server.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Needs {
    /// On every server the pull reads.
    Nothing,
    /// `sys.sequences`, from 2012.
    Sequences,
    /// `sys.security_policies`, from 2016.
    SecurityPolicies,
}

pub(crate) const KINDS: &[Kind] = &[
    Kind {
        label: "sequence",
        plural: "sequences",
        from: "sys.sequences o",
        in_schema: true,
        system: "o.is_ms_shipped",
        needs: Needs::Sequences,
    },
    Kind {
        label: "synonym",
        plural: "synonyms",
        from: "sys.synonyms o",
        in_schema: true,
        system: "o.is_ms_shipped",
        needs: Needs::Nothing,
    },
    Kind {
        label: "user-defined table type",
        plural: "user-defined table types",
        from: "sys.table_types o",
        in_schema: true,
        system: "1 - o.is_user_defined",
        needs: Needs::Nothing,
    },
    Kind {
        label: "security policy",
        plural: "security policies",
        from: "sys.security_policies o",
        in_schema: true,
        system: "o.is_ms_shipped",
        needs: Needs::SecurityPolicies,
    },
    Kind {
        label: "database DDL trigger",
        plural: "database DDL triggers",
        from: "sys.triggers o",
        in_schema: false,
        system: "o.is_ms_shipped",
        needs: Needs::Nothing,
    },
];

/// Which of the views a server has: `sys.sequences` from 2012, `sys.security_policies`
/// from 2016. The other three exist on every server the pull reads.
#[derive(Clone, Copy)]
pub(crate) struct Views {
    pub sequences: bool,
    pub security_policies: bool,
}

/// One object as the query returned it, before any of it is excluded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawCensusObject {
    pub kind: String,
    /// `None` for a database trigger, which has no schema.
    pub schema: Option<String>,
    pub name: String,
    /// A shipped object (`is_ms_shipped`), or a table type that is not user-defined.
    pub system: bool,
}

/// The statement: one row per object, shipped ones included, so that what is
/// excluded is decided in one place (`notices`) and a row that cannot be read is
/// an error there and not a missing line here. Each arm is built from its
/// [`Kind`]; a view the server lacks is left out of the union.
pub(crate) fn query(views: Views) -> String {
    let arms: Vec<String> = KINDS
        .iter()
        .filter(|kind| match kind.needs {
            Needs::Nothing => true,
            Needs::Sequences => views.sequences,
            Needs::SecurityPolicies => views.security_policies,
        })
        .map(|kind| {
            let (schema, source) = if kind.in_schema {
                (
                    "s.name",
                    format!(
                        "{} JOIN sys.schemas s ON s.schema_id = o.schema_id",
                        kind.from
                    ),
                )
            } else {
                // A database trigger: the same view lists a table's triggers.
                ("NULL", format!("{} WHERE o.parent_class = 0", kind.from))
            };
            format!(
                "SELECT N'{}' AS kind, {schema} AS schema_name, o.name AS object_name, \
                 CONVERT(bit, {}) AS system FROM {source}",
                kind.label, kind.system
            )
        })
        .collect();
    arms.join("\nUNION ALL\n") + ";"
}

/// Reads the census. A statement that fails is the caller's error: it is never
/// read as nothing there. A row that is not one of the kinds, or has no name, is
/// refused here too.
pub(crate) async fn read(conn: &mut Conn, views: Views) -> Result<Vec<RawCensusObject>, DbError> {
    let mut found = Vec::new();
    for row in conn.query(&query(views)).await? {
        found.push(RawCensusObject {
            kind: get::<&str>(&row, "kind")?.to_owned(),
            schema: opt::<&str>(&row, "schema_name")?.map(str::to_owned),
            name: get::<&str>(&row, "object_name")?.to_owned(),
            system: get(&row, "system")?,
        });
    }
    checked(&found)?;
    Ok(found)
}

/// Every field of every row is checked, including a row that will be excluded:
/// a row that cannot be read is never an empty census (as on PostgreSQL).
pub(crate) fn checked(rows: &[RawCensusObject]) -> Result<(), DbError> {
    for row in rows {
        if !KINDS.iter().any(|kind| kind.label == row.kind) {
            return Err(DbError::BadRow(format!(
                "the census read an object of kind `{}`, which is not one it asks for",
                pbps_model::escape::Escaped(&row.kind)
            )));
        }
        if row.name.is_empty() || row.schema.as_deref() == Some("") {
            return Err(DbError::BadRow(format!(
                "a census object of kind `{}` has an empty name",
                row.kind
            )));
        }
    }
    Ok(())
}

/// Whether this login holds database `VIEW DEFINITION`, asked as the dependency
/// read asks it (`catalog::require_dependency_catalog`): anything but a 1 is
/// "not granted". Without it a catalog view lists only the objects the login may
/// see, and says nothing of the others, so what it returns cannot be told from
/// "none" (not an error on SQL Server).
pub(crate) async fn view_definition_granted(conn: &mut Conn) -> Result<bool, DbError> {
    let rows = conn
        .query("SELECT HAS_PERMS_BY_NAME(DB_NAME(), 'DATABASE', 'VIEW DEFINITION') AS granted;")
        .await?;
    Ok(rows
        .first()
        .map(|row| opt::<i32>(row, "granted"))
        .transpose()?
        .flatten()
        == Some(1))
}

/// The notice for a login that cannot see every object, or nothing. The one place
/// that decides what "not granted" means: refusing it instead is a change here.
pub(crate) fn hidden_notice(view_hidden: bool) -> Option<String> {
    view_hidden.then(|| {
        let plurals: Vec<&str> = KINDS.iter().map(|kind| kind.plural).collect();
        format!(
            "this login does not hold database VIEW DEFINITION, so objects it cannot see are \
             not named: {} may exist unseen",
            plurals.join(", ")
        )
    })
}

/// One sentence per object that is not shipped, and the notice for what a login
/// cannot see. An object is named as `schema.name`, or by its name alone where it
/// has no schema.
pub(crate) fn notices(rows: &[RawCensusObject], view_hidden: bool) -> Vec<String> {
    let mut out: Vec<String> = rows
        .iter()
        .filter(|row| !row.system)
        .map(|row| {
            let identity = match &row.schema {
                Some(schema) => format!("{schema}.{}", row.name),
                None => row.name.clone(),
            };
            pbps_db::catalog::unheld_notice(&row.kind, &identity)
        })
        .collect();
    out.extend(hidden_notice(view_hidden));
    out.sort();
    out.dedup();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn object(kind: &str, schema: Option<&str>, name: &str, system: bool) -> RawCensusObject {
        RawCensusObject {
            kind: kind.to_owned(),
            schema: schema.map(str::to_owned),
            name: name.to_owned(),
            system,
        }
    }

    #[test]
    fn a_shipped_object_is_not_named_and_a_user_one_is() {
        let rows = [
            object("synonym", Some("dbo"), "shipped_syn", true),
            object("synonym", Some("app"), "mine", false),
            object("database DDL trigger", None, "audit", false),
        ];
        let said = notices(&rows, false);
        assert_eq!(
            said,
            [
                "database DDL trigger `audit` is not held by this model; it is left out of the pull and schema comparison",
                "synonym `app.mine` is not held by this model; it is left out of the pull and schema comparison",
            ]
        );
        // Negative: nothing read, nothing named.
        assert!(notices(&[], false).is_empty());
    }

    #[test]
    fn the_hidden_notice_is_one_sentence_listing_every_kind_and_only_when_hidden() {
        let said = notices(&[], true);
        assert_eq!(said.len(), 1, "{said:?}");
        for kind in KINDS {
            assert!(
                said[0].contains(kind.plural),
                "{} in {}",
                kind.plural,
                said[0]
            );
        }
        assert!(said[0].contains("VIEW DEFINITION"), "{}", said[0]);
        assert!(notices(&[], false).is_empty());
        // The objects it can see are still named beside it.
        let both = notices(&[object("sequence", Some("app"), "s", false)], true);
        assert_eq!(both.len(), 2, "{both:?}");
    }

    #[test]
    fn a_row_that_cannot_be_read_is_an_error_even_when_it_would_be_excluded() {
        assert!(checked(&[object("synonym", Some("dbo"), "s", true)]).is_ok());
        assert!(checked(&[]).is_ok());
        for bad in [
            object("view", Some("dbo"), "v", true),
            object("synonym", Some("dbo"), "", true),
            object("synonym", Some(""), "s", false),
        ] {
            assert!(checked(std::slice::from_ref(&bad)).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn the_query_names_every_kind_and_leaves_out_a_view_the_server_lacks() {
        let all = query(Views {
            sequences: true,
            security_policies: true,
        });
        for kind in KINDS {
            assert!(
                all.contains(&format!("N'{}'", kind.label)),
                "{}",
                kind.label
            );
        }
        let old = query(Views {
            sequences: false,
            security_policies: false,
        });
        assert!(!old.contains("sys.sequences") && !old.contains("sys.security_policies"));
        assert!(old.contains("sys.synonyms") && old.contains("sys.table_types"));
        assert!(old.contains("parent_class = 0"));
        // Each arm reads its own kind's view: a label is never on another's rows.
        for (label, view) in [
            ("sequence", "sys.sequences"),
            ("synonym", "sys.synonyms"),
            ("user-defined table type", "sys.table_types"),
            ("security policy", "sys.security_policies"),
            ("database DDL trigger", "sys.triggers"),
        ] {
            let arm = all
                .split("UNION ALL")
                .find(|arm| arm.contains(&format!("N'{label}'")))
                .unwrap_or_else(|| panic!("no arm for {label}"));
            assert!(arm.contains(&format!("FROM {view} o")), "{label}: {arm}");
        }
    }

    #[test]
    fn the_support_table_records_the_kinds_the_census_names() {
        use pbps_dialect::support::{Engine, Tier, records};
        let mut recorded: Vec<&str> = records(Engine::SqlServer)
            .filter(|r| !r.census.is_empty())
            .flat_map(|r| r.census.iter().copied())
            .collect();
        recorded.sort_unstable();
        let mut named: Vec<&str> = KINDS.iter().map(|kind| kind.label).collect();
        named.sort_unstable();
        assert_eq!(recorded, named);
        assert!(
            records(Engine::SqlServer)
                .filter(|r| !r.census.is_empty())
                .all(|r| r.tier == Tier::Named)
        );
    }
}
