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
const COPY: &str = "pg_temp.pbps_pour";

/// A rebuilt type's replacement, made beside the copy and dropped with it.
const TYPE: &str = "pg_temp.pbps_pour_type";

/// Pages read per batch: 512 MB of the stored table at the default block size.
/// Measured on ten million rows, batches cost 6% more time than one pour, and
/// the copy stays a few hundred MB at most whatever the table's size.
const PAGES: i64 = 65_536;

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
fn batches(table: &str, tags: &[&str]) -> String {
    let relation = format!("{}::pg_catalog.regclass", value_literal(table));
    let tags = tags
        .iter()
        .map(|tag| value_literal(tag))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "WITH RECURSIVE tree(oid) AS (\n\
         \x20 SELECT {relation}::pg_catalog.oid\n\
         \x20 UNION ALL SELECT i.inhrelid FROM pg_catalog.pg_inherits AS i JOIN tree AS t ON i.inhparent = t.oid\n\
         ), sizes(p) AS (\n\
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
         \x20 CASE WHEN pg_catalog.row_security_active({relation}) THEN\n\
         \x20   'row security would hide rows from the copy'\n\
         \x20 WHEN EXISTS (SELECT FROM pg_catalog.pg_event_trigger AS e WHERE e.evtenabled <> 'D'\n\
         \x20   AND e.evtevent IN ('ddl_command_start', 'ddl_command_end')\n\
         \x20   AND (e.evttags IS NULL OR e.evttags && ARRAY[{tags}]::pg_catalog.text[]))\n\
         \x20 THEN 'an event trigger would run as the copy is made' END AS unasked\n\
         FROM cuts ORDER BY b;"
    )
}

/// The values of `value`, read from `table`, poured into a copy of type
/// `target`, as SQL spells it. `setup` runs first, in the read-write part: the
/// replacement a rebuilt type's copy needs, made by the commands `setup_tags`
/// name. `counts` are asked of the copy's column `v`.
pub(super) fn conversion(
    table: &str,
    target: &str,
    value: &str,
    setup: Vec<String>,
    setup_tags: &[&str],
    counts: Vec<Probe>,
) -> pbps_dialect::Pour {
    let tags: Vec<&str> = std::iter::once("CREATE TABLE AS")
        .chain(setup_tags.iter().copied())
        .collect();
    let mut before = vec!["SAVEPOINT pbps_pour;".to_owned()];
    before.extend(setup);
    before.push(format!(
        "CREATE TEMP TABLE pbps_pour AS SELECT CAST(NULL AS {target}) AS v WITH NO DATA;"
    ));
    before.push("SET TRANSACTION READ ONLY;".to_owned());
    pbps_dialect::Pour {
        framing: pbps_dialect::TransactionFraming {
            begin: "BEGIN ISOLATION LEVEL REPEATABLE READ;".into(),
            commit: "COMMIT;".into(),
            rollback: "ROLLBACK;".into(),
        },
        batches: batches(table, &tags),
        before,
        rows: format!(
            "INSERT INTO {COPY} (v) SELECT {value} FROM {table}\n\
             WHERE ctid >= pg_catalog.format('(%s,0)', $1::pg_catalog.int8)::pg_catalog.tid\n\
             \x20 AND ctid < pg_catalog.format('(%s,0)', $2::pg_catalog.int8)::pg_catalog.tid;"
        ),
        counts,
        // Left open, the savepoints nest, and past 64 the session's list of
        // subtransactions overflows; released, 200 batches left none (DEC-3442.1).
        after: vec![
            "ROLLBACK TO SAVEPOINT pbps_pour;".to_owned(),
            "RELEASE SAVEPOINT pbps_pour;".to_owned(),
        ],
        refusing: REFUSING,
    }
}

/// A domain rebuild's retype poured into its replacement, made in `pg_temp`
/// from the plan's own `Create` step (ADR-0021).
///
/// `None` keeps today's probe. An enum's removed labels stay an exact count,
/// which names the labels and the rows, and so does a base change that clears
/// host bits without an error (DEC-3442.2). A replacement that can refuse no
/// value keeps having none. A replacement built over
/// another replacement needs that one made first, which waits for the copy to
/// replay earlier steps.
#[allow(clippy::wildcard_enum_match_arm)] // Only the rebuild's own `Create` makes its replacement.
pub(super) fn rebuild(
    change: &Change,
    earlier: &[pbps_model::PlannedChange],
    table: &str,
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
    // On the domain's own path, as the plan's `Create` is, so its checks bind
    // the same functions. The path is put back to empty inside the batch,
    // whose rollback undoes both.
    let address = TableName::new("pg_temp", "pbps_pour_type");
    let sql = crate::emit::domain_sql(&address, definition).ok()?;
    let statement = crate::emit::scoped(&crate::Postgres::new(), name.schema(), &sql).ok()?;
    let setup = match statement.execution {
        Some(run) => run.commands.into_iter().chain(run.cleanup).collect(),
        None => vec![statement.sql],
    };
    // The values are assigned, as the plan's retype assigns them.
    let target = format!("{TYPE}{}", if *array { "[]" } else { "" });
    Some(Probe::poured(
        format!(
            "the conversion of {} to the rebuilt {}",
            column.shown(),
            name.shown()
        ),
        conversion(
            table,
            &target,
            quoted,
            setup,
            &["CREATE DOMAIN"],
            Vec::new(),
        ),
    ))
}

/// The NULLs the conversion leaves, for a target that is `NOT NULL`.
pub(super) fn nulls(column: &ColumnRef) -> Probe {
    count_probes::nulls(&COUNTS, column, COPY, "v")
}
