//! A conversion judged by the engine: the stored values poured into an empty
//! copy of the new type, under a read-only transaction that is rolled back
//! (ADR-0021, DEC-3442.1).
//!
//! `INSERT` converts as the plan's `ALTER` does: both are assignments, and 35
//! value and type pairs gave the same value or the same SQLSTATE both ways on
//! 16 and 18. So no predicate here says what a type accepts. The copy is made
//! by `CREATE TABLE … AS … WITH NO DATA`, which evaluates nothing, and only
//! then does the transaction become read-only and the rows arrive: a function
//! that writes, or calls `nextval`, is refused by the engine (decision 537).

use super::*;

/// The copy, one per batch. The batch's rollback drops it with its file.
pub(super) const COPY: &str = "pg_temp.pbps_pour";

/// A rebuilt type's replacement, made beside the copy and dropped with it.
/// Numbered, one per column of a copy that takes one.
const TYPE: &str = "pbps_pour_type";

/// Pages read per batch: 512 MB of the stored table at the default block size.
/// Measured on ten million rows, batches cost 6% more time than one pour, and
/// the copy stays a few hundred MB at most whatever the table's size.
const PAGES: i64 = 65_536;

/// The most a copy poured whole may take, in MB, where `pbps.yml` sets no
/// `max_preflight_copy_mb` (ADR-0021).
pub(super) const COPY_BOUND_MB: u32 = 1024;

/// A value the change refuses: a data exception (class 22), an integrity
/// violation (class 23, a domain's check or a `NOT NULL`), a conversion the
/// engine does not have (0A000, `NaN` into an integer) or a result of the
/// wrong type (42804). The plan's own statement meets each of these too.
const REFUSING: &[&str] = &["22", "23", "0A000", "42804"];

/// The batches of `table`, by page, with a reason in place of bounds where the
/// question cannot be asked.
///
/// Partitions and inheritance children are read through the table, as the
/// `ALTER` reaches them, and one batch reads its page range from each of them.
/// So the ranges are cut where the pages read so far reach the next multiple
/// of [`PAGES`]: below `x`, the relations hold `F(x)`, the sum of each one's
/// pages up to `x`, which grows by one page for every relation still longer
/// than `x`. Each batch then reads [`PAGES`] whether the pages are spread over
/// many partitions or held by one, and there are as many batches as the pages
/// need. The last batch runs to the end of any of them, so a row added since
/// the sizes were read is not missed. Row security filters the copy without an
/// error, so a table it is active on is not poured at all (DEC-1172.3). Nor is
/// one whose copy would fire an event trigger on `tags`, the commands the pour
/// runs: it runs as the copy is made, before the batch turns read-only, and a
/// rollback does not undo all it does (DEC-3442.3). A trigger on other commands
/// fires on nothing the pour runs, so it leaves the question asked.
///
/// With `whole` the rows are compared with each other, so there is one batch
/// and every page is in it, and the copy is bounded ([`Whole`]).
fn batches(tables: &[String], tags: &[&str], whole: Option<&Whole<'_>>) -> String {
    let relations: Vec<String> = tables
        .iter()
        .map(|table| format!("{}::pg_catalog.regclass", value_literal(table)))
        .collect();
    // Several where the tree moves, and one of them may hold another.
    let (roots, union) = match relations.as_slice() {
        [one] => (format!("SELECT {one}::pg_catalog.oid"), "UNION ALL"),
        many => (
            format!(
                "SELECT pg_catalog.unnest(ARRAY[{}])::pg_catalog.oid",
                many.join(", ")
            ),
            "UNION",
        ),
    };
    let filtered = relations
        .iter()
        .map(|r| format!("pg_catalog.row_security_active({r})"))
        .collect::<Vec<_>>()
        .join(" OR ");
    let triggered = triggered(tags);
    let tree = format!(
        "WITH RECURSIVE tree(oid) AS (\n\
         \x20 {roots}\n\
         \x20 {union} SELECT i.inhrelid FROM pg_catalog.pg_inherits AS i JOIN tree AS t ON i.inhparent = t.oid\n\
         )"
    );
    let unasked = format!(
        "WHEN {filtered} THEN\n\
         \x20   'row security would hide rows from the copy'\n\
         \x20 WHEN {triggered}\n\
         \x20 THEN 'an event trigger would run as the copy is made'"
    );
    if let Some(whole) = whole {
        return whole.batch(&tree, &unasked, &relations.join(", "));
    }
    format!(
        "{tree}, sizes(p) AS (\n\
         \x20 SELECT pg_catalog.pg_relation_size(t.oid)\n\
         \x20   / pg_catalog.current_setting('block_size')::pg_catalog.int8 FROM tree AS t\n\
         ), knots(x, f, slope) AS (\n\
         \x20 SELECT 0::pg_catalog.int8, 0::pg_catalog.numeric, pg_catalog.count(*) FILTER (WHERE p > 0) FROM sizes\n\
         \x20 UNION\n\
         \x20 SELECT p, pg_catalog.sum(p) OVER w + (k.n - pg_catalog.count(*) OVER w) * p, k.n - pg_catalog.count(*) OVER w\n\
         \x20 FROM sizes, (SELECT pg_catalog.count(*) AS n FROM sizes) AS k WINDOW w AS (ORDER BY p)\n\
         ), cuts(b) AS (\n\
         \x20 SELECT 0::pg_catalog.int8\n\
         \x20 UNION\n\
         \x20 SELECT k.x + pg_catalog.ceil((c.t - k.f) / k.slope)::pg_catalog.int8\n\
         \x20 FROM (SELECT pg_catalog.generate_series(1, pg_catalog.ceil(pg_catalog.max(f) / {PAGES})::pg_catalog.int8 - 1)\n\
         \x20   * {PAGES}::pg_catalog.numeric AS t FROM knots) AS c,\n\
         \x20 LATERAL (SELECT * FROM knots WHERE f <= c.t AND slope > 0 ORDER BY x DESC LIMIT 1) AS k\n\
         )\n\
         SELECT b AS first,\n\
         \x20 COALESCE(pg_catalog.lead(b) OVER (ORDER BY b), 4294967295)::pg_catalog.int8 AS last,\n\
         \x20 CASE {unasked} END AS unasked\n\
         FROM cuts ORDER BY b;"
    )
}

/// What a copy poured whole is measured by.
struct Whole<'a> {
    bound_mb: u32,
    width: &'a Width,
}

impl Whole<'_> {
    /// The one batch, or the reason the copy is not made. The size on disk
    /// comes first: it needs no statistics, and tables under the bound are
    /// always asked. Over it, the copy is estimated as the rows the tables are
    /// said to hold times the width of what is copied. A partitioned parent has
    /// no storage and no rows of its own, so its partitions are summed, as the
    /// tree stands at this step. Widths are the poured relations' own: a role
    /// that may read a parent sees the parent's inherited statistics and not
    /// its partitions'.
    fn batch(&self, tree: &str, unasked: &str, relations: &str) -> String {
        let mb = self.bound_mb;
        let bytes = i64::from(mb) * 1024 * 1024;
        let Width { columns, extra } = self.width;
        let wanted = columns.len();
        let names = columns
            .iter()
            .map(|name| value_literal(name))
            .collect::<Vec<_>>()
            .join(", ");
        format!(
            "{tree}, held(bytes, rows, unread) AS (\n\
             \x20 SELECT COALESCE(pg_catalog.sum(pg_catalog.pg_table_size(t.oid)), 0),\n\
             \x20   COALESCE(pg_catalog.sum(c.reltuples::pg_catalog.float8) FILTER (WHERE c.relkind <> 'p'), 0),\n\
             \x20   COALESCE(pg_catalog.bool_or(c.reltuples < 0) FILTER (WHERE c.relkind <> 'p'), false)\n\
             \x20 FROM tree AS t JOIN pg_catalog.pg_class AS c ON c.oid = t.oid\n\
             ), wide(width, unread) AS (\n\
             \x20 SELECT 28 + {extra} + COALESCE(pg_catalog.max(w.width), 0),\n\
             \x20   COALESCE(pg_catalog.bool_or(w.found < {wanted}), false)\n\
             \x20 FROM pg_catalog.unnest(ARRAY[{relations}]::pg_catalog.oid[]) AS r(oid)\n\
             \x20 CROSS JOIN LATERAL (\n\
             \x20   SELECT pg_catalog.sum(s.avg_width) AS width, pg_catalog.count(*) AS found\n\
             \x20   FROM pg_catalog.pg_class AS c\n\
             \x20   JOIN pg_catalog.pg_namespace AS n ON n.oid = c.relnamespace\n\
             \x20   JOIN pg_catalog.pg_stats AS s ON s.schemaname = n.nspname AND s.tablename = c.relname\n\
             \x20   WHERE c.oid = r.oid AND s.attname = ANY(ARRAY[{names}]::pg_catalog.name[])\n\
             \x20     AND s.inherited = EXISTS (SELECT FROM pg_catalog.pg_inherits AS i WHERE i.inhparent = c.oid)\n\
             \x20 ) AS w\n\
             )\n\
             SELECT 0::pg_catalog.int8 AS first, 4294967295::pg_catalog.int8 AS last,\n\
             \x20 CASE {unasked}\n\
             \x20 WHEN h.bytes <= {bytes} THEN NULL\n\
             \x20 WHEN h.unread OR w.unread THEN\n\
             \x20   'its tables are larger than max_preflight_copy_mb ({mb} MB) and have no statistics to estimate a copy from'\n\
             \x20 WHEN h.rows * w.width > {bytes} THEN pg_catalog.format(\n\
             \x20   'its copy is estimated at %s MB, over max_preflight_copy_mb ({mb} MB)',\n\
             \x20   pg_catalog.ceil(h.rows * w.width / 1048576))\n\
             \x20 END AS unasked\n\
             FROM held AS h, wide AS w;"
        )
    }
}

/// Whether an event trigger would run for any of these commands.
pub(super) fn triggered(tags: &[&str]) -> String {
    let tags = tags
        .iter()
        .map(|tag| value_literal(tag))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "EXISTS (SELECT FROM pg_catalog.pg_event_trigger AS e WHERE e.evtenabled <> 'D'\n\
         \x20   AND e.evtevent IN ('ddl_command_start', 'ddl_command_end')\n\
         \x20   AND (e.evttags IS NULL OR e.evttags && ARRAY[{tags}]::pg_catalog.text[]))"
    )
}

/// A column of a copy whose values an earlier step or the question's own
/// change gives: `NULL` cast to its new type, which evaluates nothing.
pub(super) fn empty(ty: &str) -> String {
    format!("CAST(NULL AS {ty})")
}

/// A rebuilt type's replacement, made in `pg_temp` from the plan's own
/// definition.
pub(super) struct Replacement {
    pub(super) name: String,
    pub(super) setup: Vec<String>,
    /// The command that makes it, as an event trigger sees it.
    pub(super) tag: &'static str,
}

/// `None` where the definition cannot be spelled.
pub(super) fn replacement(
    definition: &pbps_model::ManagedType,
    schema: &str,
    index: usize,
) -> Option<Replacement> {
    let own = format!("{TYPE}_{index}");
    let name = format!("pg_temp.{own}");
    let address = TableName::new("pg_temp", own);
    let (setup, tag) = match definition {
        pbps_model::ManagedType::Enum { values } => {
            let labels: Vec<String> = values.iter().map(|v| value_literal(v)).collect();
            (
                vec![format!(
                    "CREATE TYPE {name} AS ENUM ({});",
                    labels.join(", ")
                )],
                "CREATE TYPE",
            )
        }
        // On the domain's own path, as the plan's `Create` is, so its checks
        // bind the same functions. The path is put back to empty inside the
        // batch, whose rollback undoes both.
        pbps_model::ManagedType::Domain { .. } => {
            let sql = crate::emit::domain_sql(&address, definition).ok()?;
            let statement = crate::emit::scoped(&crate::Postgres::new(), schema, &sql).ok()?;
            let setup = match statement.execution {
                Some(run) => run.commands.into_iter().chain(run.cleanup).collect(),
                None => vec![statement.sql],
            };
            (setup, "CREATE DOMAIN")
        }
    };
    Some(Replacement { name, setup, tag })
}

/// One column of a copy.
pub(super) struct CopyColumn {
    /// Its name on the copy, quoted.
    pub(super) name: String,
    /// What gives the copy its type: the stored column, or [`empty`].
    pub(super) shape: String,
    /// What the pour selects for it. `None` leaves it to its default, or
    /// `NULL`.
    pub(super) value: Option<String>,
    pub(super) default: Option<String>,
}

/// The copy a question is counted over: the rows read from the stored
/// relations, as the steps before it leave them.
pub(super) struct Shape {
    pub(super) source: replay::Relation,
    pub(super) columns: Vec<CopyColumn>,
    /// The types the copy needs, made before it, by the commands `tags` name.
    pub(super) setup: Vec<String>,
    pub(super) tags: Vec<&'static str>,
    pub(super) width: Width,
    /// The plan's own row writes, run on the copy once it is poured.
    pub(super) then: Vec<String>,
    /// Set where those writes add or change rows of the copy, which then has
    /// to be poured whole: an insert run for each batch of pages would be
    /// counted once per batch.
    pub(super) whole_mb: Option<u32>,
    /// The copy's column those writes find a row by, quoted. Set only where
    /// one of them does: the copy is indexed on it, or each would read all of
    /// the copy.
    pub(super) key: Option<String>,
}

/// How wide one row of a copy is, for the estimate its bound is held to.
#[derive(Default)]
pub(super) struct Width {
    /// The stored columns whose statistics give the width.
    pub(super) columns: Vec<String>,
    /// Bytes for the values no statistic covers: a literal default.
    pub(super) extra: usize,
}

/// Pours `shape` and asks `counts` of the copy. `refusing` names the states of
/// the pour that are the data's refusal of the question itself. `whole_mb` is
/// the bound of a copy whose rows are compared with each other: it is poured in
/// one batch, or not at all. A question each row answers for itself takes
/// none and goes in batches.
pub(super) fn pour(
    shape: Shape,
    counts: Vec<Probe>,
    refusing: &'static [&'static str],
    whole_mb: Option<u32>,
) -> Result<pbps_dialect::Pour, DialectError> {
    let Shape {
        source,
        columns,
        setup,
        tags,
        width,
        then,
        whole_mb: written_mb,
        key,
    } = shape;
    let mut commands: Vec<&str> = std::iter::once("CREATE TABLE AS")
        .chain(tags.iter().copied())
        .collect();
    let items: Vec<String> = columns
        .iter()
        .map(|c| format!("{} AS {}", c.shape, c.name))
        .collect();
    // A column read off the stored table keeps its type, length and collation;
    // a shape with none reads nothing.
    let from = if columns.iter().any(|c| c.shape == c.name) {
        format!(" FROM {}", source.sql(None)?)
    } else {
        String::new()
    };
    let mut before = vec!["SAVEPOINT pbps_pour;".to_owned()];
    before.extend(setup);
    before.push(format!(
        "CREATE TEMP TABLE pbps_pour AS SELECT {}{from} WITH NO DATA;",
        items.join(", ")
    ));
    for column in &columns {
        if let Some(default) = &column.default {
            before.push(format!(
                "ALTER TABLE {COPY} ALTER COLUMN {} SET DEFAULT ({default}\n);",
                column.name
            ));
            commands.push("ALTER TABLE");
        }
    }
    if let Some(key) = key {
        before.push(format!("CREATE INDEX ON {COPY} ({key});"));
        commands.push("CREATE INDEX");
    }
    before.push("SET TRANSACTION READ ONLY;".to_owned());
    let (names, values): (Vec<&str>, Vec<&str>) = columns
        .iter()
        .filter_map(|c| c.value.as_deref().map(|v| (c.name.as_str(), v)))
        .unzip();
    let names = if names.is_empty() {
        String::new()
    } else {
        format!(" ({})", names.join(", "))
    };
    // One space after `SELECT` where there is something to select.
    let values = values
        .iter()
        .enumerate()
        .map(|(i, v)| format!("{} {v}", if i == 0 { "" } else { "," }))
        .collect::<String>();
    let window = "ctid >= pg_catalog.format('(%s,0)', $1::pg_catalog.int8)::pg_catalog.tid\n\
                  \x20 AND ctid < pg_catalog.format('(%s,0)', $2::pg_catalog.int8)::pg_catalog.tid";
    let tables = source
        .tables
        .iter()
        .map(qualified)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(pbps_dialect::Pour {
        framing: pbps_dialect::TransactionFraming {
            begin: "BEGIN ISOLATION LEVEL REPEATABLE READ;".into(),
            commit: "COMMIT;".into(),
            rollback: "ROLLBACK;".into(),
        },
        batches: batches(
            &tables,
            &commands,
            whole_mb
                .or(written_mb)
                .map(|bound_mb| Whole {
                    bound_mb,
                    width: &width,
                })
                .as_ref(),
        ),
        before,
        rows: format!(
            "INSERT INTO {COPY}{names} SELECT{values} FROM {};",
            source.sql(Some(window))?
        ),
        then,
        counts,
        // Left open, the savepoints nest, and past 64 the session's list of
        // subtransactions overflows; released, 200 batches left none (DEC-3442.1).
        after: vec![
            "ROLLBACK TO SAVEPOINT pbps_pour;".to_owned(),
            "RELEASE SAVEPOINT pbps_pour;".to_owned(),
        ],
        refusing,
        shape: false,
    })
}

/// The values of `value`, read from `source`, poured into a copy of type
/// `target`, as SQL spells it. `setup` runs first, in the read-write part: the
/// replacement a rebuilt type's copy needs, made by the commands `setup_tags`
/// name. `counts` are asked of the copy's column `v`.
pub(super) fn conversion(
    source: replay::Relation,
    target: &str,
    value: &str,
    setup: Vec<String>,
    setup_tags: Vec<&'static str>,
    counts: Vec<Probe>,
) -> Result<pbps_dialect::Pour, DialectError> {
    let shape = Shape {
        source,
        columns: vec![CopyColumn {
            name: "v".to_owned(),
            shape: empty(target),
            value: Some(value.to_owned()),
            default: None,
        }],
        setup,
        tags: setup_tags,
        width: Width::default(),
        then: Vec::new(),
        whole_mb: None,
        key: None,
    };
    pour(shape, counts, REFUSING, None)
}

/// A domain rebuild's retype poured into its replacement, made in `pg_temp`
/// from the plan's own `Create` step (ADR-0021).
///
/// `None` keeps today's probe. An enum's removed labels stay an exact count,
/// which names the labels and the rows, and so does a base change that clears
/// host bits without an error (DEC-3442.2). A replacement that can refuse no
/// value keeps having none. A replacement built over another replacement needs
/// that one made first, which nothing here does.
#[allow(clippy::wildcard_enum_match_arm)] // Only the rebuild's own `Create` makes its replacement.
pub(super) fn rebuild(
    change: &Change,
    earlier: &[pbps_model::PlannedChange],
    source: replay::Relation,
    quoted: &str,
) -> Option<Probe> {
    let Change::TypeValue(TypeValueChange::EnumRebuild {
        uid,
        name,
        step:
            pbps_model::EnumRebuildStep::Retype {
                column,
                array,
                values,
                ..
            },
        ..
    }) = change
    else {
        return None;
    };
    let pbps_model::ValueChange::Cast { from, to, .. } = values.as_ref() else {
        return None;
    };
    if crate::types::changes_silently(from, to) {
        return None;
    }
    let definition = earlier.iter().find_map(|p| match &p.change {
        Change::TypeValue(TypeValueChange::EnumRebuild {
            uid: of,
            step:
                pbps_model::EnumRebuildStep::Create {
                    definition,
                    over: None,
                    ..
                },
            ..
        }) if of == uid => Some(definition),
        _ => None,
    })?;
    // A replacement with no check and no NOT NULL, over a base the stored
    // values always become, cannot refuse one: it had no probe before, and
    // pouring it would copy the table for nothing.
    if let pbps_model::ManagedType::Domain {
        checks, not_null, ..
    } = definition.as_ref()
        && checks.is_empty()
        && !*not_null
        && matches!(
            crate::Postgres::new().value_change(values, quoted).probe,
            pbps_dialect::ValueProbe::None
        )
    {
        return None;
    }
    let replacement = replacement(definition, name.schema(), 0)?;
    // The values are assigned, as the plan's retype assigns them.
    let target = format!("{}{}", replacement.name, if *array { "[]" } else { "" });
    let pour = conversion(
        source,
        &target,
        quoted,
        replacement.setup,
        vec![replacement.tag],
        Vec::new(),
    )
    .ok()?;
    Some(Probe::poured(
        format!(
            "the conversion of {} to the rebuilt {}",
            column.shown(),
            name.shown()
        ),
        pour,
    ))
}

/// The NULLs the conversion leaves, for a target that is `NOT NULL`.
pub(super) fn nulls(column: &ColumnRef) -> Probe {
    count_probes::nulls(&COUNTS, column, COPY, "v")
}
