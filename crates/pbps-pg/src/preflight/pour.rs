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
/// `ALTER` reaches them, so the page bound is the largest of them. The last
/// batch runs to the end of any of them, so a row added since the size was read
/// is not missed. Row security filters the copy without an error, so a table
/// it is active on is not poured at all (DEC-1172.3).
fn batches(table: &str) -> String {
    let relation = format!("{}::pg_catalog.regclass", value_literal(table));
    format!(
        "WITH RECURSIVE tree(oid) AS (\n\
         \x20 SELECT {relation}::pg_catalog.oid\n\
         \x20 UNION ALL SELECT i.inhrelid FROM pg_catalog.pg_inherits AS i JOIN tree AS t ON i.inhparent = t.oid\n\
         ), pages(n) AS (\n\
         \x20 SELECT COALESCE(pg_catalog.max(pg_catalog.pg_relation_size(t.oid)), 0)\n\
         \x20   / pg_catalog.current_setting('block_size')::pg_catalog.int8 FROM tree AS t\n\
         )\n\
         SELECT b AS first,\n\
         \x20 CASE WHEN b + {PAGES} > p.n THEN 4294967295 ELSE b + {PAGES} END::pg_catalog.int8 AS last,\n\
         \x20 CASE WHEN pg_catalog.row_security_active({relation}) THEN\n\
         \x20   'row security would hide rows from the copy' END AS unasked\n\
         FROM pages AS p, pg_catalog.generate_series(0::pg_catalog.int8, p.n, {PAGES}) AS b;"
    )
}

/// The values of `value`, read from `table`, poured into a copy of type
/// `target`, as SQL spells it. `setup` runs first, in the read-write part: the
/// replacement a rebuilt type's copy needs. `counts` are asked of the copy's
/// column `v`.
pub(super) fn conversion(
    table: &str,
    target: &str,
    value: &str,
    setup: Vec<String>,
    counts: Vec<Probe>,
) -> pbps_dialect::Pour {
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
        batches: batches(table),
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

/// A rebuild's retype poured into its replacement, made in `pg_temp` from the
/// plan's own `Create` step (ADR-0021).
///
/// `None` keeps today's probe where the stored values are not yet what the
/// retype meets, until the copy replays earlier steps: a label an earlier step
/// renames is stored under its old name now, and a replacement built over
/// another replacement needs that one made first.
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
    let renamed = earlier.iter().any(|p| {
        matches!(&p.change, Change::TypeValue(TypeValueChange::RenameEnumValue { uid: of, .. }) if of == uid)
    });
    if renamed {
        return None;
    }
    let definition = earlier.iter().find_map(|p| match &p.change {
        Change::TypeValue(TypeValueChange::EnumRebuild {
            uid: of,
            step: pbps_model::EnumRebuildStep::Create { definition, over: None, .. },
            ..
        }) if of == uid => Some(definition),
        _ => None,
    })?;
    let setup = match definition.as_ref() {
        pbps_model::ManagedType::Enum { values } => vec![format!(
            "CREATE TYPE {TYPE} AS ENUM ({});",
            values
                .iter()
                .map(|v| crate::emit::literal(v))
                .collect::<Vec<_>>()
                .join(", ")
        )],
        // On the domain's own path, as the plan's `Create` is, so its checks
        // bind the same functions. The path is put back to empty inside the
        // batch, whose rollback undoes both.
        pbps_model::ManagedType::Domain { .. } => {
            let address = TableName::new("pg_temp", "pbps_pour_type");
            let sql = crate::emit::domain_sql(&address, definition).ok()?;
            let statement = crate::emit::scoped(&crate::Postgres::new(), name.schema(), &sql).ok()?;
            match statement.execution {
                Some(run) => run.commands.into_iter().chain(run.cleanup).collect(),
                None => vec![statement.sql],
            }
        }
    };
    let target = format!("{TYPE}{}", if *array { "[]" } else { "" });
    // As the plan converts: a relabel through the label's text, a domain by
    // the engine's own assignment.
    let value = match values.as_ref() {
        pbps_model::ValueChange::Relabel { .. } => format!("{quoted}::pg_catalog.text::{target}"),
        pbps_model::ValueChange::Cast { .. } => quoted.to_owned(),
    };
    Some(Probe::poured(
        format!(
            "the conversion of {} to the rebuilt {}",
            column.shown(),
            name.shown()
        ),
        conversion(table, &target, &value, setup, Vec::new()),
    ))
}

/// The NULLs the conversion leaves, for a target that is `NOT NULL`.
pub(super) fn nulls(column: &ColumnRef) -> Probe {
    count_probes::nulls(&COUNTS, column, COPY, "v")
}
