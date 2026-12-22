//! Properties of objects the pull holds that the declarations cannot express
//! (#168), named in the report-only notices beside the census (DEC-168.1).
//!
//! A notice never leaves the object out of the pull and never becomes a
//! managed-set limitation: a tuned database commonly sets a statistics target
//! or clusters a table, `pbps` never resets these on an existing database,
//! and refusing such a table would block adoption for a property nothing
//! here would change.
use crate::introspect::{RawConstraintComment, RawTypeComment};
use pbps_db::DbError;
use serde_json::Value;
use std::collections::BTreeMap;

/// One row per property, in one statement with the rest of the catalog batch.
/// `identity` and `type` are the engine's own (`pg_identify_object`);
/// `detail` is the value that is not held, when there is one.
///
/// What is not reported: system objects (`oid < 16384`), temporary and TOAST
/// schemas, and the members of an extension (the package owns them, which the
/// census already names), and whatever a session's temporary schema owns.
///
/// That last rule matters for comments on types and constraints: their class
/// is not `pg_class`, so the relation filter does not see them. Such an
/// object vanishes when its session's backend exits. If the exit falls
/// between this scan and `pg_identify_object`, the row would lose its
/// identity and `notices` would refuse the whole pull (DEC-2681.1). The member
/// closure is the census's, restated here because the two statements are
/// separate parts of the batch.
pub(super) const QUERY: &str = concat!(
    "\nWITH RECURSIVE ",
    session_owned_cte!(),
    r#", extension_members(classid, objid) AS (
    SELECT classid, objid FROM pg_catalog.pg_depend WHERE deptype = 'e'
    UNION
    SELECT d.classid, d.objid FROM extension_members e JOIN pg_catalog.pg_depend d
      ON d.refclassid = e.classid AND d.refobjid = e.objid AND d.deptype IN ('i', 'a')
), engine_keys(key) AS (
    -- The column option keys the engine writes by itself: the keys every column
    -- of every system view carries. No statement sets a column option on a view
    -- (measured on 16.16 and 18.6), so a key all of them hold is not the user's.
    -- A server with no system view columns has no group at all, so it has no
    -- engine key: the rule never says "everything is the engine's".
    SELECT pg_catalog.split_part(o, '=', 1)
      FROM (SELECT a.attoptions
              FROM pg_catalog.pg_class c
              JOIN pg_catalog.pg_attribute a ON a.attrelid = c.oid AND a.attnum > 0
             WHERE c.relkind = 'v' AND c.oid < 16384
               AND c.relnamespace = 'pg_catalog'::pg_catalog.regnamespace) s,
           pg_catalog.unnest(s.attoptions) o
     GROUP BY 1
    HAVING pg_catalog.count(*) = (SELECT pg_catalog.count(*)
              FROM pg_catalog.pg_class c
              JOIN pg_catalog.pg_attribute a ON a.attrelid = c.oid AND a.attnum > 0
             WHERE c.relkind = 'v' AND c.oid < 16384
               AND c.relnamespace = 'pg_catalog'::pg_catalog.regnamespace)
), relations(oid, relkind, relpersistence) AS (
    SELECT c.oid, c.relkind, c.relpersistence
      FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
     WHERE c.oid >= 16384 AND n.nspname !~ '^pg_(toast|temp)'
       AND NOT EXISTS (SELECT 1 FROM extension_members e
                        WHERE e.classid = 'pg_catalog.pg_class'::regclass AND e.objid = c.oid)
), found(kind, classid, objid, objsubid, detail) AS (
    -- S1, S5: a column's, or an index column's, statistics target. 16 stores
    -- the default as -1, 18 as NULL.
    SELECT 'statistics', 'pg_catalog.pg_class'::regclass, a.attrelid, a.attnum::int4,
           NULLIF(a.attstattarget, -1)::text
      FROM pg_catalog.pg_attribute a JOIN relations r ON r.oid = a.attrelid
     WHERE a.attnum > 0 AND NOT a.attisdropped AND r.relkind IN ('r', 'p', 'i', 'I')
       AND NULLIF(a.attstattarget, -1) IS NOT NULL
    UNION ALL
    -- S2: the index CLUSTER follows.
    SELECT 'clustered index', 'pg_catalog.pg_class'::regclass, x.indexrelid, 0, NULL
      FROM pg_catalog.pg_index x JOIN relations r ON r.oid = x.indexrelid
     WHERE x.indisclustered
    UNION ALL
    -- S3: column options such as n_distinct, without the keys the engine writes
    -- itself (#3624), in their stored order. A column left with none is not reported.
    SELECT 'column options', 'pg_catalog.pg_class'::regclass, a.attrelid, a.attnum::int4, kept.opts
      FROM pg_catalog.pg_attribute a JOIN relations r ON r.oid = a.attrelid
     CROSS JOIN LATERAL (
           SELECT pg_catalog.array_to_string(ARRAY(
                    SELECT u.o FROM pg_catalog.unnest(a.attoptions) WITH ORDINALITY u(o, n)
                     WHERE pg_catalog.split_part(u.o, '=', 1)
                           NOT IN (SELECT key FROM engine_keys)
                     ORDER BY u.n), ', ') AS opts) kept
     WHERE a.attnum > 0 AND NOT a.attisdropped AND r.relkind IN ('r', 'p')
       AND a.attoptions IS NOT NULL AND kept.opts <> ''
    UNION ALL
    -- S4: an UNLOGGED sequence that belongs to a column (a standalone one is
    -- the census's).
    SELECT 'unlogged sequence', 'pg_catalog.pg_class'::regclass, r.oid, 0, NULL
      FROM relations r
     WHERE r.relkind = 'S' AND r.relpersistence = 'u'
       AND EXISTS (SELECT 1 FROM pg_catalog.pg_depend d
                    WHERE d.classid = 'pg_catalog.pg_class'::regclass AND d.objid = r.oid
                      AND d.refclassid = 'pg_catalog.pg_class'::regclass
                      AND d.refobjsubid > 0 AND d.deptype IN ('a', 'i'))
    UNION ALL
    -- S6: ALTER ... DEPENDS ON EXTENSION.
    SELECT 'depends on extension', d.classid, d.objid, d.objsubid, e.extname::text
      FROM pg_catalog.pg_depend d
      JOIN pg_catalog.pg_extension e
        ON d.refclassid = 'pg_catalog.pg_extension'::regclass AND e.oid = d.refobjid
     WHERE d.deptype = 'x' AND d.objid >= 16384
    UNION ALL
    -- S11: comments (the census names an extension's own).
    SELECT 'comment', d.classoid, d.objoid, d.objsubid, NULL
      FROM pg_catalog.pg_description d
     WHERE d.objoid >= 16384 AND d.classoid <> 'pg_catalog.pg_extension'::regclass
    UNION ALL
    -- S12: security labels.
    SELECT 'security label', l.classoid, l.objoid, l.objsubid, l.provider
      FROM pg_catalog.pg_seclabel l
     WHERE l.objoid >= 16384
)
SELECT f.kind, i.type, i.identity, f.detail,
       NULLIF(k.conrelid, 0)::int8 AS table_oid,
       k.contype::text AS part_kind, k.conname::text AS part_name,
       n.nspname::text AS type_schema, y.typname::text AS type_name
  FROM found f CROSS JOIN LATERAL pg_catalog.pg_identify_object(f.classid, f.objid, f.objsubid) i
  -- Which of these comments the pull holds is the assembly's to say (#3305): a
  -- constraint's, an enum's and a domain's row carries what it knows the object by.
  LEFT JOIN pg_catalog.pg_constraint k
    ON f.kind = 'comment' AND f.classid = 'pg_catalog.pg_constraint'::regclass
   AND k.oid = f.objid
  LEFT JOIN pg_catalog.pg_type y
    ON f.kind = 'comment'
   AND ((f.classid = 'pg_catalog.pg_type'::regclass AND y.oid = f.objid
         AND y.typtype IN ('e', 'd'))
        OR y.oid = k.contypid)
  LEFT JOIN pg_catalog.pg_namespace n ON n.oid = y.typnamespace
 WHERE NOT EXISTS (SELECT 1 FROM extension_members e WHERE e.classid = f.classid AND e.objid = f.objid)
   AND NOT EXISTS (SELECT 1 FROM session_owned s WHERE s.classid = f.classid AND s.objid = f.objid)
   AND NOT (f.classid = 'pg_catalog.pg_class'::regclass AND f.kind IN ('comment', 'security label')
            AND NOT EXISTS (SELECT 1 FROM relations r WHERE r.oid = f.objid))
   -- The held kinds (#2729) draw no notice. A table's comment, and its columns' (a
   -- partition's columns are its parent's, which it does not declare).
   AND NOT (f.classid = 'pg_catalog.pg_class'::regclass AND f.kind = 'comment'
            AND EXISTS (SELECT 1 FROM pg_catalog.pg_class c
                         WHERE c.oid = f.objid AND c.relkind IN ('r', 'p')
                           AND (f.objsubid = 0 OR NOT c.relispartition)))
   -- A table's index, but not a partition's clone of its parent's, and not the index behind
   -- a key or exclusion constraint, whose comment is another than the constraint's.
   AND NOT (f.classid = 'pg_catalog.pg_class'::regclass AND f.kind = 'comment' AND f.objsubid = 0
            AND EXISTS (SELECT 1 FROM pg_catalog.pg_index x
                          JOIN pg_catalog.pg_class i ON i.oid = x.indexrelid
                          JOIN pg_catalog.pg_class t ON t.oid = x.indrelid
                         WHERE x.indexrelid = f.objid AND t.relkind IN ('r', 'p')
                           AND NOT i.relispartition
                           AND NOT EXISTS (SELECT 1 FROM pg_catalog.pg_constraint k
                                            WHERE k.conindid = x.indexrelid
                                              AND k.conrelid = x.indrelid
                                              AND k.contype IN ('p', 'u', 'x'))))
"#
);

/// How many examples a grouped notice names before it counts the rest.
const EXAMPLES: usize = 3;

/// What [`QUERY`] found: the notices, and the comments on constraints, enums and domains,
/// which are notices only where the assembly holds none of them.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Found {
    pub(super) notices: Vec<String>,
    pub(super) constraint_comments: Vec<RawConstraintComment>,
    pub(super) type_comments: Vec<RawTypeComment>,
    /// The identities of the other comments this model does not hold, by object type. Not
    /// yet a notice: the assembly names the ones it left out as well, one line per type.
    pub(super) comments: BTreeMap<String, Vec<String>>,
}

/// The notice for the comments on `ty` that the pull does not hold. `None` for none.
pub(crate) fn comment_notice(ty: &str, identities: Vec<String>) -> Option<String> {
    (!identities.is_empty()).then(|| grouped_notice("comment", ty, identities))
}

fn grouped_notice(kind: &str, ty: &str, mut identities: Vec<String>) -> String {
    identities.sort();
    identities.dedup();
    let shown: Vec<_> = identities
        .iter()
        .take(EXAMPLES)
        .map(|i| format!("`{}`", pbps_model::escape::Escaped(i)))
        .collect();
    let more = match identities.len().saturating_sub(EXAMPLES) {
        0 => String::new(),
        n => format!(" and {n} more"),
    };
    let issue = if kind == "comment" {
        "; they are not written back (#2729)"
    } else {
        ""
    };
    format!(
        "{} {kind}(s) on {ty}: {}{more} are not held by this model{issue}",
        identities.len(),
        shown.join(", "),
    )
}

/// The notices for the rows [`QUERY`] returned: one per object for a property
/// of an object, one per object type for comments and security labels (a
/// documented database has thousands, and a line each would bury the rest).
pub(super) fn notices(rows: &[Value]) -> Result<Found, DbError> {
    let mut out = Vec::new();
    let mut constraint_comments = Vec::new();
    let mut type_comments = Vec::new();
    let mut comments: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut grouped: BTreeMap<(&'static str, String), Vec<String>> = BTreeMap::new();
    for row in rows {
        // Every field is decoded for every row: an unreadable row is never an
        // empty report.
        let kind = super::text(row, "kind")?;
        let ty = super::text(row, "type")?;
        let detail = super::optional_text(row, "detail")?;
        let table_oid = super::CatalogFields::integer(row, "table_oid")?;
        let part_kind = super::optional_text(row, "part_kind")?;
        let part_name = super::optional_text(row, "part_name")?;
        let type_schema = super::optional_text(row, "type_schema")?;
        let type_name = super::optional_text(row, "type_name")?;
        let identity = super::optional_text(row, "identity")?.ok_or_else(|| {
            DbError::Refused(format!(
                "the catalog changed while it was being read: an object with {kind} \
                 was there when the catalog was scanned and gone when its identity was resolved.\n\
                 Something applied DDL to this database during the pull. \
                 Run it again when the other change has finished.",
                kind = pbps_model::escape::Escaped(&kind),
            ))
        })?;
        let id = pbps_model::escape::Escaped(&identity);
        let detail_of = || {
            detail
                .clone()
                .map(|d| pbps_model::escape::Escaped(&d).to_string())
                .ok_or_else(|| DbError::BadRow(format!("a `{kind}` row without its value")))
        };
        match kind.as_str() {
            "statistics" => out.push(format!(
                "{ty} `{id}` has STATISTICS {}, which the declarations do not hold",
                detail_of()?
            )),
            "clustered index" => out.push(format!(
                "index `{id}` is the one CLUSTER follows, which the declarations do not hold"
            )),
            "column options" => out.push(format!(
                "{ty} `{id}` has the options `{}`, which the declarations do not hold",
                detail_of()?
            )),
            "unlogged sequence" => out.push(format!(
                "sequence `{id}` is UNLOGGED, which the declarations do not hold: its position \
                 is reset after a crash, and one created from them would keep it"
            )),
            "depends on extension" => out.push(format!(
                "{ty} `{id}` depends on the extension `{}` (DEPENDS ON EXTENSION), which the \
                 declarations do not hold: dropping the extension would drop it",
                detail_of()?
            )),
            "comment" => {
                let kind_of = |kind: &str| {
                    super::first_char(kind).ok_or_else(|| {
                        DbError::BadRow("a comment on a constraint of no kind".into())
                    })
                };
                match (table_oid, part_kind, part_name, type_schema, type_name) {
                    (None, None, None, None, None) => {
                        comments.entry(ty).or_default().push(identity.clone());
                    }
                    (Some(table_oid), Some(part_kind), Some(name), None, None) => {
                        constraint_comments.push(RawConstraintComment {
                            table_oid,
                            kind: kind_of(&part_kind)?,
                            name,
                            identity: identity.clone(),
                        });
                    }
                    (None, part_kind, part_name, Some(type_schema), Some(type_name)) => {
                        let constraint = match (part_kind, part_name) {
                            (None, None) => None,
                            (Some(kind), Some(name)) => Some((kind_of(&kind)?, name)),
                            _ => {
                                return Err(DbError::BadRow(
                                    "a comment row that names only part of its constraint".into(),
                                ));
                            }
                        };
                        type_comments.push(RawTypeComment {
                            type_schema,
                            type_name,
                            constraint,
                            object_type: ty,
                            identity: identity.clone(),
                        });
                    }
                    _ => {
                        return Err(DbError::BadRow(
                            "a comment row that names only part of its object".into(),
                        ));
                    }
                }
            }
            "security label" => grouped
                .entry(("security label", ty))
                .or_default()
                .push(identity.clone()),
            other => {
                return Err(DbError::BadRow(format!(
                    "an unheld-property row of the unknown kind `{}`",
                    pbps_model::escape::Escaped(other)
                )));
            }
        }
    }
    for ((kind, ty), identities) in grouped {
        out.push(grouped_notice(kind, &ty, identities));
    }
    out.sort();
    out.dedup();
    Ok(Found {
        notices: out,
        constraint_comments,
        type_comments,
        comments,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn row(kind: &str, ty: &str, identity: &str, detail: Option<&str>) -> Value {
        json!({"kind": kind, "type": ty, "identity": identity, "detail": detail,
               "table_oid": null, "part_kind": null, "part_name": null,
               "type_schema": null, "type_name": null})
    }

    /// A table constraint's, a domain constraint's and an enum's or domain's own comment is
    /// handed to the assembly and no notice yet (#3305). Negatives: any other is named here,
    /// and a row that names only part of its object is an error.
    #[test]
    fn a_constraints_or_types_comment_is_left_to_the_assembly() {
        let mut of_table = row("comment", "table constraint", "ck on app.t", None);
        of_table["table_oid"] = json!(7);
        of_table["part_kind"] = json!("c");
        of_table["part_name"] = json!("ck");
        let mut of_domain = row("comment", "domain constraint", "ck on app.d", None);
        of_domain["part_kind"] = json!("c");
        of_domain["part_name"] = json!("ck");
        of_domain["type_schema"] = json!("app");
        of_domain["type_name"] = json!("d");
        let mut of_type = row("comment", "type", "app.d", None);
        of_type["type_schema"] = json!("app");
        of_type["type_name"] = json!("d");
        let other = row("comment", "type", "app.composite", None);
        let found = notices(&[of_table.clone(), of_domain.clone(), of_type, other]).unwrap();
        assert_eq!(
            found.constraint_comments,
            [RawConstraintComment {
                table_oid: 7,
                kind: 'c',
                name: "ck".to_owned(),
                identity: "ck on app.t".to_owned(),
            }]
        );
        let on_type =
            |constraint: Option<(char, &str)>, object_type: &str, identity: &str| RawTypeComment {
                type_schema: "app".to_owned(),
                type_name: "d".to_owned(),
                constraint: constraint.map(|(kind, name)| (kind, name.to_owned())),
                object_type: object_type.to_owned(),
                identity: identity.to_owned(),
            };
        assert_eq!(
            found.type_comments,
            [
                on_type(Some(('c', "ck")), "domain constraint", "ck on app.d"),
                on_type(None, "type", "app.d"),
            ]
        );
        // Not yet a notice either: the assembly names what it leaves out of a type too.
        assert!(found.notices.is_empty(), "{found:?}");
        assert_eq!(
            found.comments,
            [("type".to_owned(), vec!["app.composite".to_owned()])].into()
        );
        for (whole, keys) in [
            (&of_table, &["table_oid", "part_kind", "part_name"][..]),
            (
                &of_domain,
                &["part_kind", "part_name", "type_schema", "type_name"][..],
            ),
        ] {
            for key in keys {
                let mut partial = whole.clone();
                partial[*key] = Value::Null;
                assert!(notices(&[partial]).is_err(), "{key} null");
                let mut missing = whole.clone();
                missing.as_object_mut().unwrap().remove(*key);
                assert!(notices(&[missing]).is_err(), "{key} missing");
            }
        }
    }

    /// A column's options are named as the query handed them over, in order; a row with no
    /// value is an error, never an empty notice (#3624).
    #[test]
    fn column_options_are_named_as_handed_over_and_never_empty() {
        let found = notices(&[row(
            "column options",
            "table column",
            "app.t.b",
            Some("n_distinct=5, fillfactor=70"),
        )])
        .unwrap()
        .notices;
        assert_eq!(
            found,
            [
                "table column `app.t.b` has the options `n_distinct=5, fillfactor=70`, \
              which the declarations do not hold"
            ]
        );
        let mut no_value = row("column options", "table column", "app.t.b", None);
        assert!(notices(&[no_value.clone()]).is_err());
        no_value["detail"] = json!("");
        // An empty text is the query's to leave out; the reader does not invent a notice
        // nor drop it.
        assert_eq!(notices(&[no_value]).unwrap().notices.len(), 1);
    }

    #[test]
    fn each_property_is_named_with_its_value_and_the_object_stays_pulled() {
        let found = notices(&[
            row("statistics", "table column", "app.t.v", Some("500")),
            row("clustered index", "index", "app.t_v", None),
            row(
                "column options",
                "table column",
                "app.t.v",
                Some("n_distinct=100"),
            ),
            row("unlogged sequence", "sequence", "app.t_id_seq", None),
            row(
                "depends on extension",
                "function",
                "app.f()",
                Some("pgcrypto"),
            ),
        ])
        .unwrap()
        .notices;
        let all = found.join("\n");
        for needle in [
            "table column `app.t.v` has STATISTICS 500, which the declarations do not hold",
            "index `app.t_v` is the one CLUSTER follows",
            "has the options `n_distinct=100`",
            "its position is reset after a crash",
            "depends on the extension `pgcrypto`",
        ] {
            assert!(all.contains(needle), "{needle}\n{all}");
        }
        assert!(
            !all.contains("left out"),
            "a property is named, an object is not dropped:\n{all}"
        );
    }

    #[test]
    fn comments_and_labels_are_counted_per_type_with_a_few_examples() {
        let rows: Vec<_> = (0..5)
            .map(|n| row("comment", "table", &format!("app.t{n}"), None))
            .chain([row("security label", "table", "app.t0", Some("selinux"))])
            .collect();
        let found = notices(&rows).unwrap();
        assert_eq!(found.notices.len(), 1, "{found:?}");
        assert!(
            found.notices[0].contains("1 security label(s) on table"),
            "{found:?}"
        );
        let comment = comment_notice("table", found.comments["table"].clone()).unwrap();
        assert!(
            comment.contains("5 comment(s) on table")
                && comment.contains("`app.t0`, `app.t1`, `app.t2` and 2 more")
                && comment.contains("#2729"),
            "{comment}"
        );
    }

    #[test]
    fn an_unreadable_or_unknown_row_is_an_error_not_an_empty_report() {
        assert_eq!(notices(&[]).unwrap(), Found::default());
        let good = row("statistics", "table column", "app.t.v", Some("500"));
        for key in ["kind", "type", "identity", "detail"] {
            let mut missing = good.clone();
            missing.as_object_mut().unwrap().remove(key);
            assert!(notices(&[missing]).is_err(), "{key} missing");
        }
        let mut lost = good.clone();
        lost["identity"] = Value::Null;
        assert!(
            notices(&[lost])
                .unwrap_err()
                .to_string()
                .contains("the catalog changed while it was being read")
        );
        let mut no_value = good.clone();
        no_value["detail"] = Value::Null;
        assert!(
            notices(&[no_value]).is_err(),
            "a statistics row needs its value"
        );
        assert!(notices(&[row("future", "table", "app.t", None)]).is_err());
    }
    #[tokio::test]
    #[ignore = "needs live PostgreSQL 16; set PBPS_TEST_PG_OLD_DB"]
    async fn every_unheld_property_is_named_and_its_object_still_pulled_on_pg16() {
        named_and_pulled("PBPS_TEST_PG_OLD_DB").await;
    }

    #[tokio::test]
    #[ignore = "needs live PostgreSQL 18; set PBPS_TEST_PG_DB"]
    async fn every_unheld_property_is_named_and_its_object_still_pulled_on_pg18() {
        named_and_pulled("PBPS_TEST_PG_DB").await;
    }

    /// One probe per note: each property is created on the engine, the whole
    /// database is pulled, and the notice must be printed while the table it
    /// belongs to is still in the pull and none of it became a limitation.
    /// (A security label needs a label provider the fixtures do not load; its
    /// text is pinned by the unit test above.)
    async fn named_and_pulled(variable: &str) {
        use pbps_db::{Conn, Driver};

        // (setup, text of the notice, the table that must still be pulled)
        let cases: &[(&str, &str, Option<&str>)] = &[
            (
                "CREATE TABLE app.s1 (id int PRIMARY KEY, v text);
                 ALTER TABLE app.s1 ALTER COLUMN v SET STATISTICS 500",
                "table column `app.s1.v` has STATISTICS 500, which the declarations do not hold",
                Some("s1"),
            ),
            (
                "CREATE TABLE app.s5 (id int PRIMARY KEY, v text);
                 CREATE INDEX s5_e ON app.s5 ((v || 'x'));
                 ALTER INDEX app.s5_e ALTER COLUMN 1 SET STATISTICS 400",
                "has STATISTICS 400, which the declarations do not hold",
                Some("s5"),
            ),
            (
                "CREATE TABLE app.s2 (id int PRIMARY KEY, v int);
                 CREATE INDEX s2_v ON app.s2 (v); CLUSTER app.s2 USING s2_v",
                "index `app.s2_v` is the one CLUSTER follows",
                Some("s2"),
            ),
            (
                "CREATE TABLE app.s3 (id int PRIMARY KEY, v int);
                 ALTER TABLE app.s3 ALTER COLUMN v SET (n_distinct = 100)",
                "`app.s3.v` has the options `n_distinct=100`",
                Some("s3"),
            ),
            (
                "CREATE TABLE app.s4 (id int GENERATED ALWAYS AS IDENTITY PRIMARY KEY);
                 ALTER SEQUENCE app.s4_id_seq SET UNLOGGED",
                "sequence `app.s4_id_seq` is UNLOGGED, which the declarations do not hold: its \
                 position is reset after a crash",
                Some("s4"),
            ),
            (
                "CREATE FUNCTION app.s6() RETURNS int LANGUAGE sql AS 'select 1';
                 ALTER FUNCTION app.s6() DEPENDS ON EXTENSION plpgsql",
                "depends on the extension `plpgsql`",
                None,
            ),
            (
                "CREATE CONVERSION app.s8 FOR 'UTF8' TO 'LATIN1' FROM utf8_to_iso8859_1",
                "conversion `app.s8` is not held by this model",
                None,
            ),
            (
                "CREATE FOREIGN DATA WRAPPER s9_fdw; CREATE SERVER s9_srv FOREIGN DATA WRAPPER s9_fdw;
                 CREATE USER MAPPING FOR CURRENT_USER SERVER s9_srv",
                "foreign data wrapper `s9_fdw` is not held by this model",
                None,
            ),
            (
                "SELECT 1",
                "foreign server `s9_srv` is not held by this model",
                None,
            ),
            (
                "CREATE LANGUAGE s10_lang HANDLER plpgsql_call_handler",
                "procedural language `s10_lang` is not held by this model",
                None,
            ),
            (
                "CREATE TABLE app.s11 (id int PRIMARY KEY, v int);
                 COMMENT ON TABLE app.s11 IS 'a'; COMMENT ON COLUMN app.s11.v IS 'b';
                 CREATE INDEX s11_ix ON app.s11 (v); COMMENT ON INDEX app.s11_ix IS 'c';
                 COMMENT ON INDEX app.s11_pkey IS 'the index behind the key'",
                "`app.s11_pkey`",
                Some("s11"),
            ),
            (
                "CREATE TABLE app.s12 (id int, v int) PARTITION BY RANGE (id);
                 CREATE TABLE app.s12_1 PARTITION OF app.s12 FOR VALUES FROM (0) TO (10);
                 CREATE INDEX s12_parents ON app.s12 (id);
                 CREATE INDEX s12_own ON app.s12_1 (v);
                 CREATE MATERIALIZED VIEW app.s12_m AS SELECT id FROM app.s12;
                 CREATE INDEX s12_mx ON app.s12_m (id);
                 COMMENT ON INDEX app.s12_parents IS 'held';
                 COMMENT ON INDEX app.s12_own IS 'held';
                 COMMENT ON INDEX app.s12_1_id_idx IS 'a clone';
                 COMMENT ON INDEX app.s12_mx IS 'on a materialized view'",
                "comment(s) on index:",
                Some("s12"),
            ),
            (
                "CREATE TABLE app.s13 (id int, v int, CONSTRAINT s13_pk PRIMARY KEY (id),
                    CONSTRAINT s13_ck CHECK (v > 0),
                    CONSTRAINT s13_fk FOREIGN KEY (v) REFERENCES app.s11 (id))
                    PARTITION BY RANGE (id);
                 CREATE TABLE app.s13_1 PARTITION OF app.s13 FOR VALUES FROM (0) TO (10);
                 ALTER TABLE app.s13_1 ADD CONSTRAINT s13_own CHECK (v < 100);
                 CREATE TABLE app.s13_x (u int, CONSTRAINT s13_uq UNIQUE (u),
                    CONSTRAINT s13_ex EXCLUDE USING btree (u WITH =));
                 COMMENT ON CONSTRAINT s13_pk ON app.s13 IS 'held';
                 COMMENT ON CONSTRAINT s13_ck ON app.s13 IS 'held';
                 COMMENT ON CONSTRAINT s13_fk ON app.s13 IS 'held';
                 COMMENT ON CONSTRAINT s13_own ON app.s13_1 IS 'held';
                 COMMENT ON CONSTRAINT s13_uq ON app.s13_x IS 'held';
                 COMMENT ON CONSTRAINT s13_ex ON app.s13_x IS 'held';
                 COMMENT ON CONSTRAINT s13_1_pkey ON app.s13_1 IS 'a clone';
                 COMMENT ON CONSTRAINT s13_ck ON app.s13_1 IS 'inherited'",
                "comment(s) on table constraint:",
                Some("s13"),
            ),
            (
                "CREATE TYPE app.s15_e AS ENUM ('a'); COMMENT ON TYPE app.s15_e IS 'held';
                 CREATE DOMAIN app.s15_d AS int CONSTRAINT s15_ck CHECK (VALUE > 0);
                 COMMENT ON DOMAIN app.s15_d IS 'held';
                 COMMENT ON CONSTRAINT s15_ck ON DOMAIN app.s15_d IS 'held';
                 CREATE TYPE app.s15_c AS (a int); COMMENT ON TYPE app.s15_c IS 'composite';
                 CREATE TYPE app._s15_legacy AS ENUM ('a');
                 COMMENT ON TYPE app._s15_legacy IS 'an enum the model cannot hold'",
                "2 comment(s) on type: `app._s15_legacy`, `app.s15_c`",
                None,
            ),
        ];
        let server = std::env::var(variable).expect("the pinned PostgreSQL fixture");
        let mut admin = Conn::connect(Driver::Postgres, &server).await.unwrap();
        let database = format!("pbps_s168_{}", std::process::id());
        admin
            .execute(&format!("CREATE DATABASE {database} TEMPLATE template0"))
            .await
            .unwrap();
        let mut conn = Conn::connect(Driver::Postgres, &format!("{server} dbname={database}"))
            .await
            .unwrap();
        let outcome = async {
            conn.execute("CREATE SCHEMA app").await.unwrap();
            conn.execute("CREATE TABLE app.plain (id int PRIMARY KEY, v text)")
                .await
                .unwrap();
            for (setup, ..) in cases {
                conn.execute(setup)
                    .await
                    .unwrap_or_else(|e| panic!("{setup}: {e:?}"));
            }
            // PostgreSQL 18 holds a NOT NULL as a constraint with a comment of its own; 16
            // has no such constraint to comment on.
            if variable == "PBPS_TEST_PG_DB" {
                conn.execute(
                    "CREATE TABLE app.s14 (v int CONSTRAINT s14_nn NOT NULL);
                     COMMENT ON CONSTRAINT s14_nn ON app.s14 IS 'not held';
                     CREATE DOMAIN app.s16_d AS int CONSTRAINT s16_nn NOT NULL;
                     COMMENT ON CONSTRAINT s16_nn ON DOMAIN app.s16_d IS 'not held'",
                )
                .await
                .unwrap();
            }
            super::super::introspect(&mut conn).await
        }
        .await;
        // The same pull by an ordinary role. A deployer, and the rehearsal's
        // confined account, are not superusers. A census that reads a
        // superuser-only catalog (pg_user_mapping holds secret options) would
        // fail every non-superuser pull and plan.
        let reader = format!("pbps_s168_reader_{}", std::process::id());
        admin
            .execute(&format!(
                "CREATE ROLE {reader} LOGIN PASSWORD 'reader' NOSUPERUSER"
            ))
            .await
            .unwrap();
        let ordinary = async {
            let mut conn = Conn::connect(
                Driver::Postgres,
                &format!("{server} dbname={database} user={reader} password=reader"),
            )
            .await?;
            super::super::introspect(&mut conn).await
        }
        .await;
        admin
            .execute(&format!("DROP DATABASE {database} WITH (FORCE)"))
            .await
            .unwrap();
        admin.execute(&format!("DROP ROLE {reader}")).await.unwrap();
        let pulled = outcome.unwrap();
        let ordinary =
            ordinary.unwrap_or_else(|e| panic!("{variable}: an ordinary role cannot pull: {e:?}"));
        let ordinary_notices = ordinary.catalog_notices.join("\n");
        for needle in ["foreign server `s9_srv`", "user mapping `"] {
            assert!(
                ordinary_notices.contains(needle),
                "{variable}: an ordinary role's pull misses `{needle}` in\n{ordinary_notices}"
            );
        }
        let notices = pulled.catalog_notices.join("\n");
        for &(_, notice, table) in cases {
            assert!(
                notices.contains(notice),
                "{variable}: missing `{notice}` in\n{notices}"
            );
            if let Some(table) = table {
                let name = pbps_model::TableName::new("app", table);
                assert!(
                    pulled.schema.tables.contains_key(&name),
                    "{variable}: `app.{table}` must still be pulled"
                );
            }
        }
        // A column that holds no option is not reported, and the one that holds
        // `n_distinct` is reported alone (#3624): a server that writes a key of
        // its own into every column adds no line for the others.
        assert!(
            !notices.contains("`app.s3.id`"),
            "{variable}: a column with no option drew a notice:\n{notices}"
        );
        assert_eq!(
            pulled
                .catalog_notices
                .iter()
                .filter(|n| n.contains("has the options"))
                .count(),
            1,
            "{variable}: one column holds an option:\n{notices}"
        );
        assert!(
            !notices.contains("`app.plain"),
            "a table without the properties draws no notice:\n{notices}"
        );
        // The held kinds draw no notice (#2729): not a table's comment, a column's, or an
        // index's on a table, a partitioned parent or a partition's own. The index behind a
        // key, a partition's clone and a materialized view's index are named.
        let indexes = pulled
            .catalog_notices
            .iter()
            .find(|n| n.contains(" comment(s) on index:"))
            .unwrap_or_else(|| panic!("{variable}: no index comment notice in\n{notices}"));
        for named in ["`app.s11_pkey`", "`app.s12_1_id_idx`", "`app.s12_mx`"] {
            assert!(indexes.contains(named), "{variable}: {named}: {indexes}");
        }
        assert!(
            !notices.contains("on table:")
                && !notices.contains("on table column:")
                && ["s11_ix", "s12_parents", "s12_own"]
                    .iter()
                    .all(|held| !notices.contains(held)),
            "a held comment drew a notice:\n{notices}"
        );
        // Of the constraints', only the clone's, the inherited check's and 18's NOT NULL's.
        let constraints = pulled
            .catalog_notices
            .iter()
            .find(|n| n.contains(" comment(s) on table constraint:"))
            .unwrap_or_else(|| panic!("{variable}: no constraint comment notice in\n{notices}"));
        let named: &[&str] = if variable == "PBPS_TEST_PG_DB" {
            &[
                "`s13_1_pkey on app.s13_1`",
                "`s13_ck on app.s13_1`",
                "`s14_nn on app.s14`",
            ]
        } else {
            &["`s13_1_pkey on app.s13_1`", "`s13_ck on app.s13_1`"]
        };
        assert!(
            constraints.starts_with(&format!("{} comment(s)", named.len())),
            "{variable}: {constraints}"
        );
        for named in named {
            assert!(
                constraints.contains(named),
                "{variable}: {named}: {constraints}"
            );
        }
        // An enum's, a domain's and a domain check's comment draws no notice; 18's domain
        // NOT NULL's does.
        assert!(
            ["s15_e", "s15_d", "s15_ck"]
                .iter()
                .all(|held| !notices.contains(held)),
            "a held type comment drew a notice:\n{notices}"
        );
        assert_eq!(
            notices.contains("`s16_nn on app.s16_d`"),
            variable == "PBPS_TEST_PG_DB",
            "{variable}: {notices}"
        );
        // A note, never a managed-set limitation: no plan may refuse a table for it.
        assert!(
            !pulled.warnings.iter().any(|w| w.contains("STATISTICS")
                || w.contains("CLUSTER")
                || w.contains("UNLOGGED")),
            "{:?}",
            pulled.warnings
        );
    }

    // Comments on objects another session's temporary schema owns, and on the
    // reader's own (DEC-2681.1). A type's or constraint's comment row is not
    // in `pg_class`, so only the session-owned rule keeps it out. Without that
    // rule, a session ending mid-read would refuse the whole pull.
    const TEMPORARY_COMMENTS: &str = "\
        CREATE TYPE pg_temp.p2681_en AS ENUM ('a'); \
        COMMENT ON TYPE pg_temp.p2681_en IS 'temporary enum'; \
        CREATE TYPE pg_temp.p2681_comp AS (a int); \
        COMMENT ON TYPE pg_temp.p2681_comp IS 'temporary composite'; \
        CREATE TEMP TABLE p2681_t (id int CONSTRAINT p2681_ck CHECK (id > 0), \
                                   CONSTRAINT p2681_pk PRIMARY KEY (id)); \
        COMMENT ON CONSTRAINT p2681_ck ON p2681_t IS 'temporary check'; \
        COMMENT ON CONSTRAINT p2681_pk ON p2681_t IS 'temporary key'; \
        CREATE DOMAIN pg_temp.p2681_dom AS int CONSTRAINT p2681_dck CHECK (VALUE > 0); \
        COMMENT ON CONSTRAINT p2681_dck ON DOMAIN pg_temp.p2681_dom IS 'temporary domain check'; \
        COMMENT ON COLUMN p2681_t.id IS 'temporary column'";

    #[tokio::test]
    #[ignore = "needs live PostgreSQL 16; set PBPS_TEST_PG_OLD_DB"]
    async fn p2681_temporary_objects_draw_no_property_notice_on_pg16() {
        temporary_comments("PBPS_TEST_PG_OLD_DB").await;
    }

    #[tokio::test]
    #[ignore = "needs live PostgreSQL 18; set PBPS_TEST_PG_DB"]
    async fn p2681_temporary_objects_draw_no_property_notice_on_pg18() {
        temporary_comments("PBPS_TEST_PG_DB").await;
    }

    async fn read_properties(conn: &mut pbps_db::Conn) -> Vec<Value> {
        let rows = conn
            .query(&format!(
                "SELECT COALESCE(pg_catalog.jsonb_agg(pg_catalog.to_jsonb(r) \
                 ORDER BY kind, identity), '[]'::jsonb)::text AS payload FROM ({QUERY}) r"
            ))
            .await
            .unwrap();
        serde_json::from_str(&super::super::text(&rows[0], "payload").unwrap()).unwrap()
    }

    async fn temporary_comments(variable: &str) {
        use pbps_db::{Conn, Driver};

        let server = std::env::var(variable).expect("the pinned PostgreSQL fixture");
        let mut reader = Conn::connect(Driver::Postgres, &server).await.unwrap();
        let mut other = Conn::connect(Driver::Postgres, &server).await.unwrap();
        let schema = format!("p2681_{}", std::process::id());
        // The control: the same kinds of comment on persistent objects are named.
        reader
            .execute(&format!(
                "DROP SCHEMA IF EXISTS {schema} CASCADE; CREATE SCHEMA {schema}; \
                 CREATE TYPE {schema}.kept AS ENUM ('a'); \
                 COMMENT ON TYPE {schema}.kept IS 'persistent enum'; \
                 CREATE DOMAIN {schema}.kd AS int CONSTRAINT kept_ck CHECK (VALUE > 0); \
                 COMMENT ON CONSTRAINT kept_ck ON DOMAIN {schema}.kd IS 'persistent check'"
            ))
            .await
            .unwrap();
        other.execute(TEMPORARY_COMMENTS).await.unwrap();
        reader.execute(TEMPORARY_COMMENTS).await.unwrap();
        let rows = read_properties(&mut reader).await;
        // The temporary objects must really exist while the query reads.
        let held = reader
            .query(
                "SELECT count(*)::int8 AS n FROM pg_catalog.pg_description d \
                 JOIN pg_catalog.pg_type t ON d.classoid = 'pg_catalog.pg_type'::regclass \
                  AND t.oid = d.objoid WHERE t.typname = 'p2681_en'",
            )
            .await
            .unwrap();
        let held = super::super::number(&held[0], "n").unwrap();
        drop(other);
        reader
            .execute(&format!("DROP SCHEMA {schema} CASCADE"))
            .await
            .unwrap();
        assert_eq!(held, 2, "both sessions' temporary enums carry a comment");
        let identities: Vec<&str> = rows
            .iter()
            .filter(|r| r["kind"] == "comment")
            .map(|r| r["identity"].as_str().unwrap_or("<null>"))
            .collect();
        assert!(
            identities.iter().all(|i| !i.contains("pg_temp")),
            "a temporary object's comment drew a notice: {identities:?}"
        );
        for kept in [format!("{schema}.kept"), format!("kept_ck on {schema}.kd")] {
            assert!(
                identities.contains(&kept.as_str()),
                "the persistent `{kept}` comment must still be named: {identities:?}"
            );
        }
    }
}
