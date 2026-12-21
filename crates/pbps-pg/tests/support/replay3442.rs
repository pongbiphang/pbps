//! A `NOT NULL`, a conversion, a `CHECK` or a key asked after earlier steps of a plan,
//! judged by the engine over what those steps leave (ADR-0021, #3442). Each
//! answer is held against the plan's own statements run on the same rows.

use super::*;
use pbps_db::ProbeAnswer;
use pbps_dialect::{Preflight, Probe};
use pbps_model::plan_names::PlanNames;
use pbps_model::{
    Change, ChangeSet, CheckConstraint, Column, ColumnChange, ColumnRef, ConstraintChange,
    EnumRebuildStep, Generated, IndexChange, ManagedType, PartitionChange, Partitions,
    PlannedChange, TypeValueChange, Uid, UidKind, ValueChange, ValueSource,
};
use std::collections::BTreeSet;

/// PostgreSQL 18 and 16: the answers are the engine's, so both are asked.
pub(super) fn servers() -> [String; 2] {
    [
        conn_str(),
        std::env::var("PBPS_TEST_PG_OLD_DB").expect("the PostgreSQL 16 fixture"),
    ]
}

pub(super) async fn on(server: &str) -> Conn {
    Conn::connect(Driver::Postgres, server)
        .await
        .expect("connect to the live server")
}

pub(super) fn set(changes: Vec<Change>) -> ChangeSet {
    ChangeSet {
        changes: changes.into_iter().map(PlannedChange::new).collect(),
    }
}

/// One identity per spelling, so that two steps naming a column mean one.
pub(super) fn uid(column: &str) -> Uid {
    Uid::derived(UidKind::Column, column, 0)
}

pub(super) fn retype(
    table: &TableName,
    column: &str,
    from: &str,
    to: &str,
    using: Option<&str>,
) -> Change {
    Change::Column(ColumnChange::AlterColumnType {
        uid: uid(column),
        column: table.column(column),
        from: ty(from),
        to: ty(to),
        from_nullable: true,
        to_nullable: true,
        from_collation: None,
        to_collation: None,
        through_external_partitions: false,
        using: using.map(str::to_owned),
    })
}

pub(super) fn add(table: &TableName, name: &str, of: &str, source: ValueSource) -> Change {
    Change::Column(ColumnChange::AddColumn {
        uid: uid(name),
        table: table.clone(),
        name: name.into(),
        column: Box::new(Column {
            value_source: source,
            ..Column::new(ty(of))
        }),
    })
}

fn rename(table: &TableName, from: &str, to: &str) -> Change {
    renamed(table, to, from, to)
}

/// One rename of the column `uid(of)`, which `of` spells by its last name.
fn renamed(table: &TableName, of: &str, from: &str, to: &str) -> Change {
    Change::Column(ColumnChange::RenameColumn {
        uid: uid(of),
        table: table.clone(),
        table_was: None,
        from: from.into(),
        to: to.into(),
    })
}

pub(super) fn tighten(table: &TableName, column: &str, of: &str) -> Change {
    Change::Column(ColumnChange::AlterColumnNullability {
        uid: uid(column),
        column: table.column(column),
        ty: ty(of),
        to_nullable: false,
        through_external_partitions: false,
        collation: None,
    })
}

/// `child` as a partition of `parent`, as the plan's snapshot states it.
fn tree(parent: &TableName, child: &TableName) -> Partitions {
    let mut stored = pbps_model::Schema::default();
    stored
        .tables
        .insert(parent.clone(), pbps_model::Table::default());
    stored.tables.insert(
        child.clone(),
        pbps_model::Table {
            partition_of: Some(pbps_model::PartitionOf {
                parent: parent.clone(),
                bound: pbps_model::PartitionBound::Default,
                columns: Default::default(),
            }),
            ..pbps_model::Table::default()
        },
    );
    Partitions::of(&stored)
}

/// The pre-flight as apply runs it, `certified` naming the columns whose
/// recorded conversion the engine's catalog calls `IMMUTABLE`.
fn preflight(
    changes: &ChangeSet,
    partitions: &Partitions,
    certified: &BTreeSet<ColumnRef>,
) -> Preflight {
    let ids = plan_fixture::ids(changes);
    let names = PlanNames::of(&changes.changes, &ids).unwrap();
    let facts = pbps_dialect::ApplyFacts {
        immutable: certified.clone(),
        ..Default::default()
    };
    Postgres::new().preflight_with_facts(&names, partitions, None, &facts)
}

fn plain(changes: &ChangeSet) -> Preflight {
    preflight(changes, &Default::default(), &Default::default())
}

pub(super) fn nulls_in<'a>(report: &'a Preflight, column: &ColumnRef) -> &'a Probe {
    let about = format!("existing NULLs in {},", column.shown());
    report
        .probes
        .iter()
        .find(|p| p.description.starts_with(&about))
        .unwrap_or_else(|| panic!("{about} {report:#?}"))
}

/// The rows the engine counts as `NULL` for the new `NOT NULL` on `column`.
pub(super) async fn nulls(conn: &mut Conn, report: &Preflight, column: &ColumnRef) -> i64 {
    let probe = nulls_in(report, column).clone();
    let described = probe.description.clone();
    measure(conn, std::slice::from_ref(&probe))
        .await
        .into_iter()
        // A pour reports itself and then its counts.
        .rfind(|(description, _)| *description == described)
        .expect("a count")
        .1
}

/// Whether the engine takes `statements`, rolled back either way.
pub(super) async fn engine_takes(conn: &mut Conn, statements: &str) -> Result<(), String> {
    conn.execute("BEGIN").await.unwrap();
    let ran = conn.execute(statements).await;
    conn.execute("ROLLBACK").await.unwrap();
    ran.map_err(|e| sqlstate(&e).to_owned())
}

/// The `NULL`s `column` holds once the engine has run `statements`.
async fn nulls_after(conn: &mut Conn, statements: &str, table: &str, column: &str) -> String {
    conn.execute("BEGIN").await.unwrap();
    conn.execute(statements).await.unwrap();
    let counted = text(
        conn,
        &format!("SELECT count(*)::text FROM {table} WHERE {column} IS NULL"),
    )
    .await;
    conn.execute("ROLLBACK").await.unwrap();
    counted
}

pub(super) async fn temporary_objects(conn: &mut Conn) -> String {
    text(
        conn,
        "SELECT ((SELECT count(*) FROM pg_catalog.pg_class WHERE relpersistence = 't') \
         + (SELECT count(*) FROM pg_catalog.pg_type WHERE typname LIKE 'pbps\\_pour%'))::text",
    )
    .await
}

#[tokio::test]
#[ignore = "needs live PostgreSQL 16 and 18; run scripts/live-tests-pg.sh"]
async fn a_not_null_after_a_conversion_is_judged_on_the_converted_values() {
    for server in servers() {
        let mut conn = on(&server).await;
        let s = "replay3442_converted";
        fresh(&mut conn, s).await;
        conn.execute(&format!(
            "CREATE TABLE {s}.items (v numeric, w numeric) WITH (fillfactor = 10);
             INSERT INTO {s}.items SELECT g, g FROM pg_catalog.generate_series(1, 2000) AS g;
             INSERT INTO {s}.items VALUES (-1, NULL);"
        ))
        .await
        .unwrap();
        let t = TableName::new(s, "items");
        // `v` holds no stored NULL and one converted one; `w` the reverse.
        let to_null = "NULLIF(v::bigint, -1)";
        let filled = "COALESCE(w::bigint, 0)";
        let changes = set(vec![
            retype(&t, "v", "numeric", "bigint", Some(to_null)),
            retype(&t, "w", "numeric", "bigint", Some(filled)),
            tighten(&t, "v", "bigint"),
            tighten(&t, "w", "bigint"),
        ]);
        let report = preflight(
            &changes,
            &Default::default(),
            &[t.column("v"), t.column("w")].into(),
        );
        assert!(nulls_in(&report, &t.column("v")).pour.is_some());
        // One page per batch: the row that converts to NULL is in the last.
        let mut pour = *nulls_in(&report, &t.column("v")).pour.clone().unwrap();
        pour.batches = pour.batches.replace("65536", "1");
        assert!(conn.query(&pour.batches).await.unwrap().len() > 3);
        assert_eq!(
            conn.pour(&pour).await.unwrap(),
            ProbeAnswer::Counted {
                totals: vec![1],
                complete: true
            }
        );
        assert_eq!(nulls(&mut conn, &report, &t.column("w")).await, 0);
        let alter = format!(
            "ALTER TABLE {s}.items ALTER COLUMN v TYPE bigint USING {to_null};
             ALTER TABLE {s}.items ALTER COLUMN w TYPE bigint USING {filled};"
        );
        assert_eq!(
            engine_takes(
                &mut conn,
                &format!("{alter} ALTER TABLE {s}.items ALTER COLUMN v SET NOT NULL;")
            )
            .await,
            Err("23502".to_owned())
        );
        assert_eq!(
            engine_takes(
                &mut conn,
                &format!("{alter} ALTER TABLE {s}.items ALTER COLUMN w SET NOT NULL;")
            )
            .await,
            Ok(())
        );
        assert_eq!(temporary_objects(&mut conn).await, "0");
        drop_schema(&mut conn, s).await;
    }
}

#[tokio::test]
#[ignore = "needs live PostgreSQL 16 and 18; run scripts/live-tests-pg.sh"]
async fn an_added_columns_not_null_is_counted_over_what_fills_it() {
    for server in servers() {
        let mut conn = on(&server).await;
        let s = "replay3442_added";
        fresh(&mut conn, s).await;
        conn.execute(&format!(
            "CREATE TABLE {s}.p (id integer) PARTITION BY RANGE (id);
             CREATE TABLE {s}.p_1 PARTITION OF {s}.p FOR VALUES FROM (0) TO (10);
             CREATE TABLE {s}.p_2 PARTITION OF {s}.p FOR VALUES FROM (10) TO (20);
             INSERT INTO {s}.p VALUES (1), (2), (3), (11);"
        ))
        .await
        .unwrap();
        let p = TableName::new(s, "p");
        let p_1 = TableName::new(s, "p_1");
        let partitions = tree(&p, &p_1);
        // A partition's own `NOT NULL` on a column its parent adds.
        let own = |column: &str| {
            Change::Partition(PartitionChange::SetPartitionNotNull {
                uid: "t_aaaaaa".parse().unwrap(),
                table: p_1.clone(),
                column: column.into(),
                not_null: true,
            })
        };
        let changes = set(vec![
            add(&p, "note", "text", ValueSource::None),
            add(
                &p,
                "state",
                "text",
                ValueSource::Default("'new'::text".into()),
            ),
            own("note"),
            own("state"),
        ]);
        let report = preflight(&changes, &partitions, &Default::default());
        assert_eq!(nulls(&mut conn, &report, &p_1.column("note")).await, 3);
        assert_eq!(nulls(&mut conn, &report, &p_1.column("state")).await, 0);
        let steps = format!(
            "ALTER TABLE {s}.p ADD COLUMN note text;
             ALTER TABLE {s}.p ADD COLUMN state text DEFAULT ('new'::text);"
        );
        for (column, taken) in [("note", false), ("state", true)] {
            let ran = engine_takes(
                &mut conn,
                &format!("{steps} ALTER TABLE {s}.p_1 ALTER COLUMN {column} SET NOT NULL;"),
            )
            .await;
            assert_eq!(ran.is_ok(), taken, "{column}: {ran:?}");
        }
        // What the copy cannot know is unchecked by name.
        let identity = ValueSource::Identity(pbps_model::Identity {
            seed: 1,
            increment: 1,
            options: Default::default(),
        });
        for (source, of, why) in [
            (identity, "bigint", "the plan numbers it"),
            (
                ValueSource::Default("now()".into()),
                "timestamptz",
                "not known to give the same value again",
            ),
        ] {
            let changes = set(vec![add(&p, "seen", of, source), own("seen")]);
            let report = preflight(&changes, &partitions, &Default::default());
            assert!(report.probes.is_empty(), "{report:#?}");
            assert!(
                report.unchecked.iter().any(|u| u.reason.contains(why)),
                "{why}: {report:#?}"
            );
        }
        assert_eq!(temporary_objects(&mut conn).await, "0");
        drop_schema(&mut conn, s).await;
    }
}

#[tokio::test]
#[ignore = "needs live PostgreSQL 16 and 18; run scripts/live-tests-pg.sh"]
async fn a_recorded_conversion_of_a_renamed_column_is_asked_of_the_engine() {
    for server in servers() {
        let mut conn = on(&server).await;
        let s = "replay3442_renamed";
        fresh(&mut conn, s).await;
        conn.execute(&format!(
            "CREATE TABLE {s}.items (cost integer);
             INSERT INTO {s}.items VALUES (1), (100000);"
        ))
        .await
        .unwrap();
        let t = TableName::new(s, "items");
        let using = "price::smallint";
        let changes = set(vec![
            rename(&t, "cost", "price"),
            retype(&t, "price", "integer", "smallint", Some(using)),
        ]);
        let report = plain(&changes);
        let pour = report
            .probes
            .iter()
            .find_map(|p| p.pour.as_deref())
            .unwrap_or_else(|| panic!("poured: {report:#?}"));
        assert_eq!(
            conn.pour(pour).await.unwrap(),
            ProbeAnswer::Refused {
                sqlstate: "22003".to_owned()
            }
        );
        let steps = format!(
            "ALTER TABLE {s}.items RENAME COLUMN cost TO price;
             ALTER TABLE {s}.items ALTER COLUMN price TYPE smallint USING {using};"
        );
        assert_eq!(
            engine_takes(&mut conn, &steps).await,
            Err("22003".to_owned())
        );
        // Negative: without the row that does not fit, the same copy takes all.
        conn.execute(&format!("DELETE FROM {s}.items WHERE cost > 1"))
            .await
            .unwrap();
        assert!(matches!(
            conn.pour(pour).await.unwrap(),
            ProbeAnswer::Counted { complete: true, .. }
        ));
        assert_eq!(temporary_objects(&mut conn).await, "0");
        drop_schema(&mut conn, s).await;
    }
}

#[tokio::test]
#[ignore = "needs live PostgreSQL 16 and 18; run scripts/live-tests-pg.sh"]
async fn a_retype_after_a_rename_is_asked_of_the_column_under_its_old_name() {
    for server in servers() {
        let mut conn = on(&server).await;
        let s = "replay3442_retyped";
        fresh(&mut conn, s).await;
        conn.execute(&format!(
            "CREATE TABLE {s}.p (id integer, cost integer) PARTITION BY RANGE (id);
             CREATE TABLE {s}.p_1 PARTITION OF {s}.p FOR VALUES FROM (0) TO (10);
             INSERT INTO {s}.p VALUES (1, NULL), (2, 5);
             CREATE DOMAIN {s}.amount AS integer;
             CREATE TABLE {s}.d (cost {s}.amount);
             INSERT INTO {s}.d VALUES (1), (-1);"
        ))
        .await
        .unwrap();
        let p = TableName::new(s, "p");
        let p_1 = TableName::new(s, "p_1");
        // A partition's own `NOT NULL`, after its parent's rename and retype.
        let changes = set(vec![
            rename(&p, "cost", "price"),
            retype(&p, "price", "integer", "bigint", None),
            Change::Partition(PartitionChange::SetPartitionNotNull {
                uid: "t_aaaaaa".parse().unwrap(),
                table: p_1.clone(),
                column: "price".into(),
                not_null: true,
            }),
        ]);
        let report = preflight(&changes, &tree(&p, &p_1), &Default::default());
        assert_eq!(nulls(&mut conn, &report, &p_1.column("price")).await, 1);
        let steps = format!(
            "ALTER TABLE {s}.p RENAME COLUMN cost TO price;
             ALTER TABLE {s}.p ALTER COLUMN price TYPE bigint;"
        );
        assert_eq!(
            engine_takes(
                &mut conn,
                &format!("{steps} ALTER TABLE {s}.p_1 ALTER COLUMN price SET NOT NULL;")
            )
            .await,
            Err("23502".to_owned())
        );
        // A domain rebuild after a rename, over a value the new one refuses.
        let d = TableName::new(s, "d");
        let of: Uid = "y_000002".parse().unwrap();
        let step = |step| {
            Change::TypeValue(TypeValueChange::EnumRebuild {
                uid: of.clone(),
                name: format!("{s}.amount").parse().unwrap(),
                tmp: format!("{s}.pbps_rebuild_y_000002").parse().unwrap(),
                step,
            })
        };
        let changes = set(vec![
            rename(&d, "cost", "price"),
            step(EnumRebuildStep::Create {
                definition: Box::new(ManagedType::Domain {
                    base: ty("integer"),
                    not_null: false,
                    default: None,
                    checks: [("positive".into(), "VALUE > 0".to_owned())].into(),
                    collation: None,
                }),
                removed: Vec::new(),
                ordinal: 0,
                over: None,
                why: None,
            }),
            step(EnumRebuildStep::Retype {
                column_uid: uid("price"),
                column: d.column("price"),
                to: ty(&format!("{s}.amount")),
                array: false,
                values: Box::new(ValueChange::Cast {
                    from: ty("integer"),
                    to: ty("integer"),
                    arrays: 0,
                    using: None,
                }),
            }),
        ]);
        let report = plain(&changes);
        let pour = report
            .probes
            .iter()
            .find_map(|p| p.pour.as_deref())
            .unwrap_or_else(|| panic!("poured: {report:#?}"));
        assert_eq!(
            conn.pour(pour).await.unwrap(),
            ProbeAnswer::Refused {
                sqlstate: "23514".to_owned()
            }
        );
        assert_eq!(temporary_objects(&mut conn).await, "0");
        drop_schema(&mut conn, s).await;
    }
}

#[tokio::test]
#[ignore = "needs live PostgreSQL 16 and 18; run scripts/live-tests-pg.sh"]
async fn a_retype_after_a_swap_reads_the_column_the_swap_left_there() {
    for server in servers() {
        let mut conn = on(&server).await;
        let s = "replay3442_swapped";
        fresh(&mut conn, s).await;
        // One `NULL` under `a` and two under `b`.
        conn.execute(&format!(
            "CREATE TABLE {s}.items (a integer, b integer, c integer);
             INSERT INTO {s}.items VALUES (1, NULL, 0), (2, NULL, 0), (3, 0, 0), (NULL, 5, 0);"
        ))
        .await
        .unwrap();
        let t = TableName::new(s, "items");
        let table = format!("{s}.items");
        let swap = || {
            [
                renamed(&t, "b", "a", "tmp"),
                renamed(&t, "a", "b", "a"),
                renamed(&t, "b", "tmp", "b"),
            ]
        };
        let swapped = format!(
            "ALTER TABLE {table} RENAME COLUMN a TO tmp;
             ALTER TABLE {table} RENAME COLUMN b TO a;
             ALTER TABLE {table} RENAME COLUMN tmp TO b;"
        );
        let changes = set(swap()
            .into_iter()
            .chain([
                retype(&t, "a", "integer", "bigint", None),
                tighten(&t, "a", "bigint"),
            ])
            .collect());
        let report = plain(&changes);
        assert_eq!(nulls(&mut conn, &report, &t.column("a")).await, 2);
        let steps = format!("{swapped} ALTER TABLE {table} ALTER COLUMN a TYPE bigint;");
        assert_eq!(nulls_after(&mut conn, &steps, &table, "a").await, "2");
        // A recorded conversion reading a column it does not convert.
        let using = "NULLIF(a, 0)";
        let changes = set(swap()
            .into_iter()
            .chain([
                retype(&t, "c", "integer", "bigint", Some(using)),
                tighten(&t, "c", "bigint"),
            ])
            .collect());
        let report = preflight(&changes, &Default::default(), &[t.column("c")].into());
        assert_eq!(nulls(&mut conn, &report, &t.column("c")).await, 3);
        let steps =
            format!("{swapped} ALTER TABLE {table} ALTER COLUMN c TYPE bigint USING {using};");
        assert_eq!(nulls_after(&mut conn, &steps, &table, "c").await, "3");
        assert_eq!(temporary_objects(&mut conn).await, "0");
        drop_schema(&mut conn, s).await;
    }
}

#[tokio::test]
#[ignore = "needs live PostgreSQL 16 and 18; run scripts/live-tests-pg.sh"]
async fn a_not_null_after_an_enum_rebuild_is_counted_over_the_replacement() {
    for server in servers() {
        let mut conn = on(&server).await;
        let s = "replay3442_enum";
        fresh(&mut conn, s).await;
        conn.execute(&format!(
            "CREATE TYPE {s}.state AS ENUM ('a', 'b');
             CREATE TABLE {s}.items (state {s}.state, states {s}.state[]);
             INSERT INTO {s}.items VALUES ('a', '{{a}}'), (NULL, '{{b}}'), ('b', NULL), (NULL, NULL);"
        ))
        .await
        .unwrap();
        let t = TableName::new(s, "items");
        let of: Uid = "y_000001".parse().unwrap();
        let step = |step| {
            Change::TypeValue(TypeValueChange::EnumRebuild {
                uid: of.clone(),
                name: format!("{s}.state").parse().unwrap(),
                tmp: format!("{s}.pbps_rebuild_y_000001").parse().unwrap(),
                step,
            })
        };
        let moved = |column: &str, array: bool| {
            let named = format!("{s}.state{}", if array { "[]" } else { "" });
            step(EnumRebuildStep::Retype {
                column_uid: uid(column),
                column: t.column(column),
                to: ty(&named),
                array,
                values: Box::new(ValueChange::Relabel {
                    removed: Vec::new(),
                }),
            })
        };
        let changes = set(vec![
            step(EnumRebuildStep::Create {
                definition: Box::new(ManagedType::Enum {
                    values: vec!["b".into(), "a".into()],
                }),
                removed: Vec::new(),
                ordinal: 0,
                over: None,
                why: None,
            }),
            moved("state", false),
            moved("states", true),
            tighten(&t, "state", &format!("{s}.state")),
            tighten(&t, "states", &format!("{s}.state[]")),
        ]);
        let report = plain(&changes);
        assert_eq!(nulls(&mut conn, &report, &t.column("state")).await, 2);
        assert_eq!(nulls(&mut conn, &report, &t.column("states")).await, 2);
        assert_eq!(temporary_objects(&mut conn).await, "0");
        drop_schema(&mut conn, s).await;
    }
}

/// `inet` to `cidr` changes values without an error, so its recorded
/// expression is asked of the stored rows and not of a copy.
#[tokio::test]
#[ignore = "needs live PostgreSQL 16 and 18; run scripts/live-tests-pg.sh"]
async fn a_stored_using_probe_reads_the_columns_the_renames_left() {
    for server in servers() {
        let mut conn = on(&server).await;
        let s = "replay3442_stored";
        fresh(&mut conn, s).await;
        conn.execute(&format!(
            "CREATE TABLE {s}.items (m integer, n integer, c inet);
             INSERT INTO {s}.items VALUES (24, 99, '10.0.0.1');"
        ))
        .await
        .unwrap();
        let t = TableName::new(s, "items");
        let table = format!("{s}.items");
        let swap = vec![
            renamed(&t, "n", "m", "tmp"),
            renamed(&t, "m", "n", "m"),
            renamed(&t, "n", "tmp", "n"),
        ];
        let swapped = format!(
            "ALTER TABLE {table} RENAME COLUMN m TO tmp;
             ALTER TABLE {table} RENAME COLUMN n TO m;
             ALTER TABLE {table} RENAME COLUMN tmp TO n;"
        );
        let renamed_only = vec![rename(&t, "m", "bits")];
        let renaming = format!("ALTER TABLE {table} RENAME COLUMN m TO bits;");
        // What the engine does with the plan, and what the questions answer.
        let mut seen = Vec::new();
        for (label, values, changes, steps, using) in [
            // The swapped-in `m` holds 99, which no mask takes.
            ("swap", "24, 99", &swap, &swapped, "set_masklen(c, m)"),
            // The reverse: the engine takes it.
            ("swap back", "99, 24", &swap, &swapped, "set_masklen(c, m)"),
            (
                "rename",
                "24, 99",
                &renamed_only,
                &renaming,
                "set_masklen(c, bits)",
            ),
            (
                "renamed value refused",
                "99, 24",
                &renamed_only,
                &renaming,
                "set_masklen(c, bits)",
            ),
        ] {
            conn.execute(&format!("UPDATE {table} SET (m, n) = ({values})"))
                .await
                .unwrap();
            let changes = set(changes
                .iter()
                .cloned()
                .chain([retype(&t, "c", "inet", "cidr", Some(using))])
                .collect());
            let report = plain(&changes);
            let mut answered = Vec::new();
            for probe in &report.probes {
                assert!(probe.pour.is_none(), "{probe:#?}");
                answered.push(match conn.query(&probe.sql).await {
                    Ok(rows) => Ok(rows[0].try_get_at::<i32>(0).unwrap().unwrap()),
                    Err(error) => {
                        assert!(probe.refuses_when_it_fails, "{probe:#?} {error}");
                        Err(error.server_error_code().unwrap_or_default())
                    }
                });
            }
            let engine = engine_takes(
                &mut conn,
                &format!("{steps} ALTER TABLE {table} ALTER COLUMN c TYPE cidr USING {using};"),
            )
            .await;
            seen.push((label, engine, answered));
        }
        assert_eq!(
            seen,
            [
                (
                    "swap",
                    Err("22023".to_owned()),
                    vec![Err("22023".to_owned())]
                ),
                ("swap back", Ok(()), vec![Ok(0)]),
                ("rename", Ok(()), vec![Ok(0)]),
                (
                    "renamed value refused",
                    Err("22023".to_owned()),
                    vec![Err("22023".to_owned())]
                ),
            ]
        );
        drop_schema(&mut conn, s).await;
    }
}

/// ADR-0021 acceptance 4 and 5: the pour waits for no lock a reader would not,
/// and nothing it runs moves a sequence, also through a function declared
/// `IMMUTABLE` that is not.
#[tokio::test]
#[ignore = "needs live PostgreSQL 16 and 18; run scripts/live-tests-pg.sh"]
async fn a_replay_reads_beside_writers_locks_moves_no_sequence_and_leaves_no_copy() {
    for server in servers() {
        let mut conn = on(&server).await;
        let s = "replay3442_quiet";
        fresh(&mut conn, s).await;
        // With its path fixed it is admitted, so a copy does call it.
        conn.execute(&format!(
            "CREATE SEQUENCE {s}.seen;
             CREATE FUNCTION {s}.counting(integer) RETURNS bigint LANGUAGE sql IMMUTABLE
               SET search_path = ''
               AS $$ SELECT pg_catalog.nextval('{s}.seen') $$;
             CREATE TABLE {s}.items (qty integer);
             INSERT INTO {s}.items VALUES (1), (2);"
        ))
        .await
        .unwrap();
        let t = TableName::new(s, "items");
        let changes = set(vec![
            retype(
                &t,
                "qty",
                "integer",
                "bigint",
                Some(&format!("{s}.counting(qty)")),
            ),
            tighten(&t, "qty", "bigint"),
        ]);
        // `EXCLUSIVE` conflicts with everything stronger than `ACCESS SHARE`.
        let mut holder = on(&server).await;
        holder
            .execute(&format!("BEGIN; LOCK TABLE {s}.items IN EXCLUSIVE MODE;"))
            .await
            .unwrap();
        conn.execute("SET lock_timeout = '2s'").await.unwrap();
        let report = preflight(&changes, &Default::default(), &[t.column("qty")].into());
        let pour = nulls_in(&report, &t.column("qty")).pour.clone().unwrap();
        let answer = conn.pour(&pour).await.unwrap();
        // The pour calls the function, and `READ ONLY` stops it.
        assert!(
            matches!(&answer, ProbeAnswer::Unchecked { reason } if reason.contains("25006")),
            "{answer:?}"
        );
        assert_eq!(
            text(&mut conn, &format!("SELECT is_called::text FROM {s}.seen")).await,
            "false"
        );
        // The shape and the ask take no stronger lock, and nothing of the ask
        // runs a function of constant arguments, which planning would.
        let changes = set(vec![
            retype(&t, "qty", "integer", "bigint", None),
            check(&t, "ck_constant", &format!("qty > {s}.counting(1)")),
        ]);
        let report = asking(&mut conn, &changes, &[]).await;
        left(&report, "ck_constant", "depend on more than the row");
        assert_eq!(
            text(&mut conn, &format!("SELECT is_called::text FROM {s}.seen")).await,
            "false"
        );
        holder.execute("ROLLBACK").await.unwrap();
        assert_eq!(temporary_objects(&mut conn).await, "0");
        drop_schema(&mut conn, s).await;
    }
}

pub(super) fn check(table: &TableName, name: &str, expression: &str) -> Change {
    Change::Constraint(ConstraintChange::AddCheck {
        table: table.clone(),
        name: name.into(),
        constraint: CheckConstraint {
            expression: expression.to_owned(),
        },
    })
}

/// The pre-flight as apply runs it over a new check, the read sets asked of the
/// engine first. `columns` are the stored ones no step names: a real plan's
/// identities hold every column of a table.
async fn asking(conn: &mut Conn, changes: &ChangeSet, columns: &[ColumnRef]) -> Preflight {
    let mut ids = plan_fixture::ids(changes);
    for column in columns {
        let spelled = column.name.raw().to_string();
        ids.columns
            .entry(uid(&spelled))
            .or_insert_with(|| column.clone());
    }
    let names = PlanNames::of(&changes.changes, &ids).unwrap();
    let facts = pbps_dialect::ApplyFacts {
        reads: pbps_pg::ask_reads(conn, &Default::default(), &names, &Default::default(), None)
            .await
            .expect("the shape's transaction opens and closes"),
        ..Default::default()
    };
    Postgres::new().preflight_with_facts(&names, &Default::default(), None, &facts)
}

pub(super) fn of_check<'a>(report: &'a Preflight, name: &str) -> &'a Probe {
    let about = format!("new check {name}");
    report
        .probes
        .iter()
        .find(|p| p.description.ends_with(&about))
        .unwrap_or_else(|| panic!("{about}: {report:#?}"))
}

/// The rows the check `name` is told break it.
pub(super) async fn broken(conn: &mut Conn, report: &Preflight, name: &str) -> i64 {
    let probe = of_check(report, name).clone();
    let described = probe.description.clone();
    measure(conn, std::slice::from_ref(&probe))
        .await
        .into_iter()
        // A pour reports itself and then its counts.
        .rfind(|(description, _)| *description == described)
        .expect("a count")
        .1
}

/// The check `name` is asked of no row, and says `why`.
pub(super) fn left(report: &Preflight, name: &str, why: &str) {
    let about = format!("new check {name} ");
    assert!(
        report
            .probes
            .iter()
            .all(|p| !p.description.ends_with(&format!("new check {name}"))),
        "{report:#?}"
    );
    assert!(
        report
            .unchecked
            .iter()
            .any(|u| u.description.starts_with(&about) && u.reason.contains(why)),
        "{name}, {why}: {report:#?}"
    );
}

/// Whether the engine takes a check of `predicate` on `table` after `steps`.
async fn check_taken(
    conn: &mut Conn,
    steps: &str,
    table: &str,
    predicate: &str,
) -> Result<(), String> {
    engine_takes(
        conn,
        &format!("{steps} ALTER TABLE {table} ADD CHECK ({predicate});"),
    )
    .await
}

#[tokio::test]
#[ignore = "needs live PostgreSQL 16 and 18; run scripts/live-tests-pg.sh"]
async fn a_check_after_a_conversion_is_judged_on_the_converted_values() {
    for server in servers() {
        let mut conn = on(&server).await;
        let s = "replay3442_check_converted";
        fresh(&mut conn, s).await;
        conn.execute(&format!(
            "CREATE TABLE {s}.items (id integer, price numeric(10,2), qty integer);
             INSERT INTO {s}.items VALUES (1, 1.50, 1), (2, 2.25, 1);"
        ))
        .await
        .unwrap();
        let t = TableName::new(s, "items");
        let table = format!("{s}.items");
        let converted = [
            // Broken by every stored value, and by no converted one.
            ("ck_round", "price = round(price)", true, 0),
            // Broken by every converted value, and by no stored one.
            ("ck_not_two", "items.price <> 2", false, 2),
            // Reads nothing the conversion changes.
            ("ck_qty", "qty > 0", true, 0),
        ];
        let changes =
            set(
                std::iter::once(retype(&t, "price", "numeric(10,2)", "numeric(10,0)", None))
                    .chain(
                        converted
                            .iter()
                            .map(|(name, predicate, ..)| check(&t, name, predicate)),
                    )
                    .collect(),
            );
        let report = asking(&mut conn, &changes, &[t.column("id"), t.column("qty")]).await;
        assert!(of_check(&report, "ck_round").pour.is_some());
        assert!(of_check(&report, "ck_qty").pour.is_none(), "{report:#?}");
        let alter = format!("ALTER TABLE {table} ALTER COLUMN price TYPE numeric(10,0);");
        for (name, predicate, taken, rows) in converted {
            assert_eq!(broken(&mut conn, &report, name).await, rows, "{name}");
            let ran = check_taken(&mut conn, &alter, &table, predicate).await;
            assert_eq!(ran.is_ok(), taken, "{name}: {ran:?}");
        }
        assert_eq!(temporary_objects(&mut conn).await, "0");
        drop_schema(&mut conn, s).await;
    }
}

#[tokio::test]
#[ignore = "needs live PostgreSQL 16 and 18; run scripts/live-tests-pg.sh"]
async fn a_replayed_check_finds_a_row_in_the_last_batch() {
    for server in servers() {
        let mut conn = on(&server).await;
        let s = "replay3442_check_batches";
        fresh(&mut conn, s).await;
        conn.execute(&format!(
            "CREATE TABLE {s}.items (v numeric) WITH (fillfactor = 10);
             INSERT INTO {s}.items SELECT g FROM pg_catalog.generate_series(1, 2000) AS g;
             INSERT INTO {s}.items VALUES (-1);"
        ))
        .await
        .unwrap();
        let t = TableName::new(s, "items");
        let changes = set(vec![
            retype(&t, "v", "numeric", "bigint", None),
            check(&t, "ck_positive", "v > 0"),
        ]);
        let report = asking(&mut conn, &changes, &[]).await;
        let mut pour = *of_check(&report, "ck_positive")
            .pour
            .clone()
            .expect("poured");
        pour.batches = pour.batches.replace("65536", "1");
        assert!(conn.query(&pour.batches).await.unwrap().len() > 3);
        for totals in [1, 0] {
            assert_eq!(
                conn.pour(&pour).await.unwrap(),
                ProbeAnswer::Counted {
                    totals: vec![totals],
                    complete: true
                }
            );
            // Negative: without that row the same copy finds nothing.
            conn.execute(&format!("DELETE FROM {s}.items WHERE v < 0"))
                .await
                .unwrap();
        }
        drop_schema(&mut conn, s).await;
    }
}

#[tokio::test]
#[ignore = "needs live PostgreSQL 16 and 18; run scripts/live-tests-pg.sh"]
async fn a_check_naming_swapped_columns_is_judged_on_what_the_swap_leaves() {
    for server in servers() {
        let mut conn = on(&server).await;
        let s = "replay3442_check_swapped";
        fresh(&mut conn, s).await;
        conn.execute(&format!(
            "CREATE TABLE {s}.items (a integer, b integer);
             INSERT INTO {s}.items VALUES (5, 1), (6, 2), (1, 9);"
        ))
        .await
        .unwrap();
        let t = TableName::new(s, "items");
        let table = format!("{s}.items");
        let changes = set(vec![
            renamed(&t, "b", "a", "tmp"),
            renamed(&t, "a", "b", "a"),
            renamed(&t, "b", "tmp", "b"),
            check(&t, "ck_order", "a > b"),
        ]);
        let report = asking(&mut conn, &changes, &[]).await;
        // Two rows break it after the swap, one before.
        assert_eq!(broken(&mut conn, &report, "ck_order").await, 2);
        let swapped = format!(
            "ALTER TABLE {table} RENAME COLUMN a TO tmp;
             ALTER TABLE {table} RENAME COLUMN b TO a;
             ALTER TABLE {table} RENAME COLUMN tmp TO b;
             DELETE FROM {table} WHERE a > b;"
        );
        assert_eq!(
            check_taken(&mut conn, &swapped, &table, "a <= b").await,
            Ok(()),
            "the two rows left are the ones counted"
        );
        drop_schema(&mut conn, s).await;
    }
}

#[tokio::test]
#[ignore = "needs live PostgreSQL 16 and 18; run scripts/live-tests-pg.sh"]
async fn added_renamed_and_generated_columns_are_read_as_the_plan_leaves_them() {
    for server in servers() {
        let mut conn = on(&server).await;
        let s = "replay3442_check_added";
        fresh(&mut conn, s).await;
        conn.execute(&format!(
            "CREATE TABLE {s}.items (id integer, cost integer, qty integer);
             INSERT INTO {s}.items VALUES (1, 5, 1), (2, -5, 7), (3, 0, 9);"
        ))
        .await
        .unwrap();
        let t = TableName::new(s, "items");
        let table = format!("{s}.items");
        let checks = [
            ("ck_renamed", "price >= 0", 1),
            ("ck_default", "state <> 'new' OR price > 0", 2),
            // `NULL OR false` is `NULL`, which a check takes.
            ("ck_null", "note = 'x' OR price > 0", 0),
            ("ck_generated", "twice < 14", 2),
            // Only added columns: the pour selects nothing and counts every
            // row.
            ("ck_only_added", "state <> 'new'", 3),
        ];
        let changes = set([
            rename(&t, "cost", "price"),
            add(
                &t,
                "state",
                "text",
                ValueSource::Default("'new'::text".into()),
            ),
            add(&t, "note", "text", ValueSource::None),
            add(
                &t,
                "twice",
                "integer",
                ValueSource::Generated(Generated {
                    expression: "qty * 2".into(),
                    stored: true,
                }),
            ),
        ]
        .into_iter()
        .chain(
            checks
                .iter()
                .map(|(name, predicate, _)| check(&t, name, predicate)),
        )
        .collect());
        let report = asking(&mut conn, &changes, &[t.column("id"), t.column("qty")]).await;
        assert!(
            of_check(&report, "ck_renamed").pour.is_none(),
            "{report:#?}"
        );
        let steps = format!(
            "ALTER TABLE {table} RENAME COLUMN cost TO price;
             ALTER TABLE {table} ADD COLUMN state text DEFAULT ('new'::text);
             ALTER TABLE {table} ADD COLUMN note text;
             ALTER TABLE {table} ADD COLUMN twice integer GENERATED ALWAYS AS (qty * 2) STORED;"
        );
        for (name, predicate, rows) in checks {
            assert_eq!(broken(&mut conn, &report, name).await, rows, "{name}");
            let ran = check_taken(&mut conn, &steps, &table, predicate).await;
            assert_eq!(ran.is_ok(), rows == 0, "{name}: {ran:?}");
        }
        assert_eq!(temporary_objects(&mut conn).await, "0");
        drop_schema(&mut conn, s).await;
    }
}

#[tokio::test]
#[ignore = "needs live PostgreSQL 16 and 18; run scripts/live-tests-pg.sh"]
async fn a_check_after_an_enum_rebuild_is_judged_in_the_new_label_order() {
    for server in servers() {
        let mut conn = on(&server).await;
        let s = "replay3442_check_enum";
        fresh(&mut conn, s).await;
        conn.execute(&format!(
            "CREATE TYPE {s}.state AS ENUM ('a', 'b');
             CREATE TABLE {s}.items (state {s}.state, was {s}.state, states {s}.state[]);
             INSERT INTO {s}.items VALUES ('a', 'a', '{{a}}'), ('b', 'a', '{{b}}'),
               ('b', 'b', '{{b}}');"
        ))
        .await
        .unwrap();
        let t = TableName::new(s, "items");
        let of: Uid = "y_000001".parse().unwrap();
        let step = |step| {
            Change::TypeValue(TypeValueChange::EnumRebuild {
                uid: of.clone(),
                name: format!("{s}.state").parse().unwrap(),
                tmp: format!("{s}.pbps_rebuild_y_000001").parse().unwrap(),
                step,
            })
        };
        let moved = |column: &str, array: bool| {
            let named = format!("{s}.state{}", if array { "[]" } else { "" });
            step(EnumRebuildStep::Retype {
                column_uid: uid(column),
                column: t.column(column),
                to: ty(&named),
                array,
                values: Box::new(ValueChange::Relabel {
                    removed: Vec::new(),
                }),
            })
        };
        let changes = set(vec![
            step(EnumRebuildStep::Create {
                definition: Box::new(ManagedType::Enum {
                    values: vec!["b".into(), "a".into()],
                }),
                removed: Vec::new(),
                ordinal: 0,
                over: None,
                why: None,
            }),
            moved("state", false),
            moved("was", false),
            moved("states", true),
            // Under the new order only `a` is greater than `b`.
            check(&t, "ck_order", "state > 'b'"),
            check(&t, "ck_first", "states[1] > 'b'"),
            // Two columns of the rebuilt type compare with each other.
            check(&t, "ck_pair", "state >= was AND state = ANY (states)"),
        ]);
        let report = asking(&mut conn, &changes, &[]).await;
        assert_eq!(broken(&mut conn, &report, "ck_order").await, 2);
        assert_eq!(broken(&mut conn, &report, "ck_first").await, 2);
        assert_eq!(broken(&mut conn, &report, "ck_pair").await, 1);
        assert_eq!(temporary_objects(&mut conn).await, "0");
        drop_schema(&mut conn, s).await;
    }
}

#[tokio::test]
#[ignore = "needs live PostgreSQL 16 and 18; run scripts/live-tests-pg.sh"]
async fn a_check_after_a_detach_does_not_count_the_detached_rows() {
    for server in servers() {
        let mut conn = on(&server).await;
        let s = "replay3442_check_detached";
        fresh(&mut conn, s).await;
        conn.execute(&format!(
            "CREATE TABLE {s}.p (id integer) PARTITION BY RANGE (id);
             CREATE TABLE {s}.p_1 PARTITION OF {s}.p FOR VALUES FROM (0) TO (10);
             CREATE TABLE {s}.p_2 PARTITION OF {s}.p FOR VALUES FROM (10) TO (20);
             INSERT INTO {s}.p VALUES (1), (-0), (11), (12);"
        ))
        .await
        .unwrap();
        let p = TableName::new(s, "p");
        let (p_1, p_2) = (TableName::new(s, "p_1"), TableName::new(s, "p_2"));
        let parent = pbps_model::Table {
            partition_by: Some(pbps_model::PartitionBy {
                strategy: Default::default(),
                columns: vec!["id".into()],
                external: false,
            }),
            columns: [("id".into(), Column::new(ty("integer")))]
                .into_iter()
                .collect(),
            ..Default::default()
        };
        let member = pbps_model::Table {
            partition_of: Some(pbps_model::PartitionOf {
                parent: p.clone(),
                bound: pbps_model::PartitionBound::Default,
                columns: Default::default(),
            }),
            ..Default::default()
        };
        let mut stored = pbps_model::Schema::default();
        stored.tables.insert(p.clone(), parent.clone());
        stored.tables.insert(p_1.clone(), member.clone());
        stored.tables.insert(p_2.clone(), member);
        let mut ids = pbps_model::IdsFile::default();
        for (of, name) in [("t_aaaaaa", &p), ("t_bbbbbb", &p_1), ("t_cccccc", &p_2)] {
            ids.tables.insert(of.parse().unwrap(), name.clone());
        }
        ids.columns
            .insert("c_aaaaaa".parse().unwrap(), p.column("id"));
        let mut after = ids.clone();
        after
            .columns
            .insert("c_cccccc".parse().unwrap(), p_2.column("id"));
        let detach = Change::Partition(PartitionChange::DetachPartition {
            uid: "t_cccccc".parse().unwrap(),
            table: p_2.clone(),
            parent: p.clone(),
            names: Vec::new(),
            shape: Box::new(pbps_model::Table {
                partition_by: None,
                ..parent
            }),
        });
        // Broken only by the rows that leave with the detached partition.
        let predicate = "id < 10";
        for detaching in [true, false] {
            let mut steps = vec![check(&p, "ck_low", predicate)];
            if detaching {
                steps.insert(0, detach.clone());
            }
            let changes = set(steps);
            let held = if detaching { &after } else { &ids };
            let names = PlanNames::of(&changes.changes, held).unwrap();
            let partitions = Partitions::of(&stored).renamed(&names);
            let before = pbps_model::operation::Snapshot {
                schema: &stored,
                ids: &ids,
            };
            let facts = pbps_dialect::ApplyFacts {
                reads: pbps_pg::ask_reads(
                    &mut conn,
                    &Default::default(),
                    &names,
                    &partitions,
                    Some(before),
                )
                .await
                .unwrap(),
                ..Default::default()
            };
            let report =
                Postgres::new().preflight_with_facts(&names, &partitions, Some(before), &facts);
            let rows = if detaching { 0 } else { 2 };
            assert_eq!(broken(&mut conn, &report, "ck_low").await, rows);
            let steps = if detaching {
                format!("ALTER TABLE {s}.p DETACH PARTITION {s}.p_2;")
            } else {
                String::new()
            };
            let ran = check_taken(&mut conn, &steps, &format!("{s}.p"), predicate).await;
            assert_eq!(ran.is_ok(), detaching, "{ran:?}");
        }
        drop_schema(&mut conn, s).await;
    }
}

/// A rewrite of a label changes the text stored rows give, which no copy made
/// before it holds.
#[tokio::test]
#[ignore = "needs live PostgreSQL 16 and 18; run scripts/live-tests-pg.sh"]
async fn a_check_on_relabelled_values_is_not_refused_on_the_old_ones() {
    for server in servers() {
        let mut conn = on(&server).await;
        let s = "replay3442_check_relabelled";
        fresh(&mut conn, s).await;
        conn.execute(&format!(
            "CREATE TYPE {s}.e AS ENUM ('old');
             CREATE DOMAIN {s}.once AS {s}.e;
             CREATE DOMAIN {s}.twice AS {s}.once;
             CREATE TABLE {s}.items (id integer, s {s}.e, held {s}.twice[]);
             INSERT INTO {s}.items VALUES (1, 'old', '{{old}}');"
        ))
        .await
        .unwrap();
        let t = TableName::new(s, "items");
        let table = format!("{s}.items");
        let relabel = Change::TypeValue(TypeValueChange::RenameEnumValue {
            uid: "y_000001".parse().unwrap(),
            name: format!("{s}.e").parse().unwrap(),
            from: "old".into(),
            to: "new".into(),
            ordinal: 0,
            retained: Vec::new(),
            definition: Box::new(ManagedType::Enum {
                values: vec!["new".into()],
            }),
        });
        let changes = set(vec![
            relabel,
            // Taken by the engine, and broken by the labels stored today.
            check(&t, "ck_gone", "s::text <> 'old'"),
            // Refused by the engine, and kept by the labels stored today.
            check(&t, "ck_new", "s::text <> 'new'"),
            // The enum is under two domains and an array.
            check(&t, "ck_held", "held::text <> '{old}'"),
            check(&t, "ck_id", "id > 0"),
        ]);
        let columns = [t.column("id"), t.column("s"), t.column("held")];
        let report = asking(&mut conn, &changes, &columns).await;
        for name in ["ck_gone", "ck_new", "ck_held"] {
            left(&report, name, "renames labels");
        }
        assert_eq!(broken(&mut conn, &report, "ck_id").await, 0);
        let relabelled = format!("ALTER TYPE {s}.e RENAME VALUE 'old' TO 'new';");
        for (predicate, taken) in [("s::text <> 'old'", true), ("s::text <> 'new'", false)] {
            let ran = check_taken(&mut conn, &relabelled, &table, predicate).await;
            assert_eq!(ran.is_ok(), taken, "{predicate}: {ran:?}");
        }
        drop_schema(&mut conn, s).await;
    }
}

#[tokio::test]
#[ignore = "needs live PostgreSQL 16 and 18; run scripts/live-tests-pg.sh"]
async fn what_the_copy_cannot_know_is_unchecked_by_name() {
    for server in servers() {
        let mut conn = on(&server).await;
        let s = "replay3442_check_unknown";
        fresh(&mut conn, s).await;
        conn.execute(&format!(
            "CREATE TABLE {s}.items (id integer, qty integer);
             INSERT INTO {s}.items SELECT g, g FROM pg_catalog.generate_series(1, 10) AS g;"
        ))
        .await
        .unwrap();
        let t = TableName::new(s, "items");
        let identity = ValueSource::Identity(pbps_model::Identity {
            seed: 1,
            increment: 1,
            options: Default::default(),
        });
        let changes = set(vec![
            retype(&t, "qty", "integer", "bigint", None),
            add(&t, "seq", "bigint", identity),
            add(
                &t,
                "seen",
                "timestamptz",
                ValueSource::Default("now()".into()),
            ),
            check(&t, "ck_identity", "seq < 5"),
            check(&t, "ck_now", "seen IS NOT NULL"),
            check(&t, "ck_row", "items IS NOT NULL"),
            check(&t, "ck_system", "tableoid <> 0"),
        ]);
        let report = asking(&mut conn, &changes, &[t.column("id")]).await;
        for (name, why) in [
            ("ck_identity", "the plan numbers it"),
            ("ck_now", "not known to give the same value again"),
            ("ck_row", "the whole row"),
            ("ck_system", "the whole row or a system column"),
        ] {
            left(&report, name, why);
        }
        drop_schema(&mut conn, s).await;
    }
}

/// The shape is DDL, and what an event trigger does survives the rollback, so
/// none is made where one would run (DEC-3442.3).
#[tokio::test]
#[ignore = "needs a live PostgreSQL; run scripts/live-tests-pg.sh"]
async fn an_event_trigger_keeps_the_shape_unmade() {
    let mut db = TestDb::create("replay3442_trigger").await;
    let conn = &mut db.conn;
    conn.execute(
        "CREATE SEQUENCE public.seen;
         CREATE TABLE public.items (qty integer);
         INSERT INTO public.items VALUES (1);
         CREATE FUNCTION public.counting() RETURNS event_trigger LANGUAGE plpgsql
           AS $$ BEGIN PERFORM pg_catalog.nextval('public.seen'); END $$;
         CREATE EVENT TRIGGER counting ON ddl_command_start WHEN TAG IN ('ALTER TABLE')
           EXECUTE FUNCTION public.counting();",
    )
    .await
    .unwrap();
    let t = TableName::new("public", "items");
    let changes = set(vec![
        retype(&t, "qty", "integer", "bigint", None),
        check(&t, "ck_qty", "qty > 0"),
    ]);
    let report = asking(conn, &changes, &[]).await;
    left(&report, "ck_qty", "event trigger");
    conn.execute(
        "DROP EVENT TRIGGER counting;
         CREATE EVENT TRIGGER rewriting ON table_rewrite EXECUTE FUNCTION public.counting();",
    )
    .await
    .unwrap();
    let report = asking(conn, &changes, &[]).await;
    assert_eq!(
        text(conn, "SELECT is_called::text FROM public.seen").await,
        "false"
    );
    left(&report, "ck_qty", "event trigger");
    db.drop().await;
}

/// A retype can give a check's call another overload than the one apply's vet
/// judged over the stored table. A copy evaluates only an admitted binding.
#[tokio::test]
#[ignore = "needs live PostgreSQL 16 and 18; run scripts/live-tests-pg.sh"]
async fn a_retype_onto_an_unadmitted_overload_leaves_the_check_unevaluated() {
    for server in servers() {
        let mut conn = on(&server).await;
        let s = "replay3442_check_overload";
        let owner = "replay3442_overload_owner";
        fresh(&mut conn, s).await;
        conn.execute(&format!(
            "DROP ROLE IF EXISTS {owner}; CREATE ROLE {owner} NOLOGIN;
             CREATE TABLE {s}.items (id integer, v integer);
             INSERT INTO {s}.items VALUES (1, 1), (2, -1);
             CREATE FUNCTION {s}.valid(integer) RETURNS boolean LANGUAGE sql IMMUTABLE
               RETURN $1 > 0;
             CREATE FUNCTION {s}.valid(bigint) RETURNS boolean LANGUAGE plpgsql
               SET search_path = ''
               AS $$ BEGIN RAISE EXCEPTION USING ERRCODE = '22023'; END $$;
             ALTER FUNCTION {s}.valid(bigint) OWNER TO {owner};"
        ))
        .await
        .unwrap();
        let t = TableName::new(s, "items");
        let changes = set(vec![
            retype(&t, "v", "integer", "bigint", None),
            check(&t, "ck_valid", &format!("{s}.valid(v)")),
        ]);
        let report = asking(&mut conn, &changes, &[t.column("id")]).await;
        // The overload raises, so a count that called it is one nothing reads.
        for pour in report.probes.iter().filter_map(|p| p.pour.as_ref()) {
            let answer = format!("{:?}", conn.pour(pour).await.unwrap());
            assert!(!answer.contains("no readable count"), "called: {answer}");
        }
        left(
            &report,
            "ck_valid",
            "its binding over what the earlier steps leave is not admitted",
        );

        // One overload, which both bindings reach: admitted, and left for
        // being a user's routine past a retype (DEC-3442.10).
        conn.execute(&format!(
            "DROP FUNCTION {s}.valid(bigint);
             DROP FUNCTION {s}.valid(integer);
             CREATE FUNCTION {s}.valid(numeric) RETURNS boolean LANGUAGE sql IMMUTABLE
               RETURN $1 > 0;"
        ))
        .await
        .unwrap();
        let report = asking(&mut conn, &changes, &[t.column("id")]).await;
        left(&report, "ck_valid", "depend on more than the row");
        drop_schema(&mut conn, s).await;
        conn.execute(&format!("DROP ROLE {owner}")).await.unwrap();
    }
}

/// How the pre-flight answers the check `name`: counted, or why not.
fn outcome(report: &Preflight, name: &str) -> String {
    let about = format!("new check {name} ");
    report
        .unchecked
        .iter()
        .find(|u| u.description.starts_with(&about))
        .map_or_else(
            || {
                of_check(report, name);
                "counted".to_owned()
            },
            |u| u.reason.clone(),
        )
}

/// A check reaches types, labels and code that no column of its `conkey`
/// shows. A copy holds those as they were before the earlier steps.
#[tokio::test]
#[ignore = "needs live PostgreSQL 16 and 18; run scripts/live-tests-pg.sh"]
async fn a_check_reaching_past_its_columns_is_not_judged_on_what_the_plan_replaces() {
    const NAMED: &str = "it names a type an earlier step rebuilds, which a copy cannot hold";
    const LABELS: &str = "an earlier step renames labels of an enum it reads";
    const IMPURE: &str = "its answer may depend on more than the row";
    const TAIL: &str = ", which a copy cannot reproduce";
    for server in servers() {
        let mut conn = on(&server).await;
        let s = "replay3442_check_reached";
        fresh(&mut conn, s).await;
        conn.execute(&format!(
            "CREATE TYPE {s}.state AS ENUM ('a', 'b');
             CREATE TYPE {s}.other AS ENUM ('x');
             CREATE FUNCTION {s}.b_is_first(integer) RETURNS boolean LANGUAGE plpgsql
               SET search_path = ''
               AS $$ BEGIN RETURN $1 >= 0 AND enum_first(NULL::{s}.state)::text = 'b'; END $$;
             CREATE TABLE {s}.items (state {s}.state, qty integer);
             INSERT INTO {s}.items VALUES ('a', 0), ('b', 1);"
        ))
        .await
        .unwrap();
        let t = TableName::new(s, "items");
        let table = format!("{s}.items");
        let of: Uid = "y_000001".parse().unwrap();
        let step = |step| {
            Change::TypeValue(TypeValueChange::EnumRebuild {
                uid: of.clone(),
                name: format!("{s}.state").parse().unwrap(),
                tmp: format!("{s}.pbps_rebuild_y_000001").parse().unwrap(),
                step,
            })
        };
        let rebuilt = [
            // The catalog records the type of the first two; only the tree
            // names the array constructor's.
            (
                "ck_typeof",
                format!("pg_typeof(state) = pg_typeof(NULL::{s}.state)"),
                NAMED,
            ),
            (
                "ck_reg",
                format!("pg_typeof(state) = '{s}.state'::regtype"),
                NAMED,
            ),
            (
                "ck_array",
                format!("enum_first((ARRAY[]::{s}.state[])[1]) IS NOT NULL"),
                NAMED,
            ),
            // Its body names the type, which no catalog row records.
            ("ck_call", format!("{s}.b_is_first(qty)"), IMPURE),
            (
                "ck_beside",
                format!("qty > 0 AND 'x'::{s}.other IS NOT NULL"),
                "counted",
            ),
        ];
        let mut changes = vec![
            step(EnumRebuildStep::Create {
                definition: Box::new(ManagedType::Enum {
                    values: vec!["b".into(), "a".into()],
                }),
                removed: Vec::new(),
                ordinal: 0,
                over: None,
                why: None,
            }),
            step(EnumRebuildStep::Retype {
                column_uid: uid("state"),
                column: t.column("state"),
                to: ty(&format!("{s}.state")),
                array: false,
                values: Box::new(ValueChange::Relabel {
                    removed: Vec::new(),
                }),
            }),
        ];
        changes.extend(rebuilt.iter().map(|(name, p, _)| check(&t, name, p)));
        let report = asking(&mut conn, &set(changes), &[t.column("qty")]).await;
        let answered: Vec<_> = rebuilt
            .iter()
            .map(|(name, ..)| (*name, outcome(&report, name).replace(TAIL, "")))
            .collect();
        let expected: Vec<_> = rebuilt
            .iter()
            .map(|(name, _, why)| (*name, (*why).to_owned()))
            .collect();
        assert_eq!(answered, expected);
        assert_eq!(broken(&mut conn, &report, "ck_beside").await, 1);
        let steps = format!(
            "CREATE TYPE {s}.next AS ENUM ('b', 'a');
             ALTER TABLE {table} ALTER COLUMN state TYPE {s}.next USING state::text::{s}.next;
             DROP TYPE {s}.state;
             ALTER TYPE {s}.next RENAME TO state;"
        );
        for (name, predicate, why) in &rebuilt {
            if *why != "counted" {
                let ran = check_taken(&mut conn, &steps, &table, predicate).await;
                assert!(ran.is_ok(), "{name}: {ran:?}");
            }
        }
        drop_schema(&mut conn, s).await;

        fresh(&mut conn, s).await;
        conn.execute(&format!(
            "CREATE TYPE {s}.e AS ENUM ('old');
             CREATE TYPE {s}.other AS ENUM ('x');
             CREATE TYPE {s}.held AS (m {s}.e);
             CREATE TYPE {s}.span AS RANGE (subtype = {s}.e);
             CREATE DOMAIN {s}.labelled AS text CHECK (VALUE = enum_first(NULL::{s}.e)::text);
             CREATE FUNCTION {s}.first_is_new(bigint) RETURNS boolean LANGUAGE plpgsql
               SET search_path = ''
               AS $$ BEGIN RETURN $1 > 0 AND enum_first(NULL::{s}.e)::text = 'new'; END $$;
             CREATE FUNCTION {s}.above_one(bigint) RETURNS boolean LANGUAGE plpgsql
               IMMUTABLE SET search_path = '' AS $$ BEGIN RETURN $1 > 1; END $$;
             CREATE TYPE {s}.boxed AS (d {s}.labelled);
             CREATE FUNCTION {s}.same_while_new(integer, integer) RETURNS boolean LANGUAGE plpgsql
               SET search_path = ''
               AS $$ BEGIN RETURN $1 = $2 AND enum_first(NULL::{s}.e)::text = 'new'; END $$;
             CREATE OPERATOR {s}.=== (
               FUNCTION = {s}.same_while_new, LEFTARG = integer, RIGHTARG = integer);
             CREATE TABLE {s}.items (qty integer, held {s}.held, span {s}.span);
             INSERT INTO {s}.items
               VALUES (1, ROW('old'), '[old,old]'), (2, ROW('old'), '[old,old]');"
        ))
        .await
        .unwrap();
        let relabelled = [
            (
                "ck_first",
                format!("qty > 0 AND enum_first(NULL::{s}.e)::text = 'new'"),
                LABELS,
            ),
            // Its `conkey` column is a composite that holds the enum.
            (
                "ck_field",
                "qty > 0 AND held::text = '(new)'".into(),
                LABELS,
            ),
            // Likewise a range: `lower(span)` would show the enum in the tree.
            (
                "ck_range",
                "qty > 0 AND span::text = '[new,new]'".into(),
                LABELS,
            ),
            // Reading the text checks the domain inside, with no node for it.
            (
                "ck_input",
                format!("qty > 0 AND ('(' || left('new' || qty, 3) || ')')::{s}.boxed IS NOT NULL"),
                IMPURE,
            ),
            (
                "ck_operator",
                format!("qty::integer OPERATOR({s}.===) qty::integer"),
                IMPURE,
            ),
            ("ck_routine", format!("{s}.first_is_new(qty)"), IMPURE),
            (
                "ck_domain",
                format!("qty > 0 AND 'new'::{s}.labelled IS NOT NULL"),
                IMPURE,
            ),
            (
                "ck_beside",
                format!("qty > 1 AND 'x'::{s}.other IS NOT NULL"),
                "counted",
            ),
        ];
        let relabel = Change::TypeValue(TypeValueChange::RenameEnumValue {
            uid: "y_000002".parse().unwrap(),
            name: format!("{s}.e").parse().unwrap(),
            from: "old".into(),
            to: "new".into(),
            ordinal: 0,
            retained: Vec::new(),
            definition: Box::new(ManagedType::Enum {
                values: vec!["new".into()],
            }),
        });
        let widened = retype(&t, "qty", "integer", "bigint", None);
        let mut changes = vec![relabel, widened.clone()];
        changes.extend(relabelled.iter().map(|(name, p, _)| check(&t, name, p)));
        let report = asking(
            &mut conn,
            &set(changes),
            &[t.column("held"), t.column("span")],
        )
        .await;
        let answered: Vec<_> = relabelled
            .iter()
            .map(|(name, ..)| (*name, outcome(&report, name).replace(TAIL, "")))
            .collect();
        let expected: Vec<_> = relabelled
            .iter()
            .map(|(name, _, why)| (*name, (*why).to_owned()))
            .collect();
        assert_eq!(answered, expected);
        assert_eq!(broken(&mut conn, &report, "ck_beside").await, 1);
        let steps = format!(
            "ALTER TYPE {s}.e RENAME VALUE 'old' TO 'new';
             ALTER TABLE {table} ALTER COLUMN qty TYPE bigint;"
        );
        for (name, predicate, why) in &relabelled {
            if *why != "counted" {
                let ran = check_taken(&mut conn, &steps, &table, predicate).await;
                assert!(ran.is_ok(), "{name}: {ran:?}");
            }
        }

        // Nor is a user's routine counted past a retype with no label renamed.
        let changes = set(vec![
            widened,
            check(&t, "ck_above", &format!("{s}.above_one(qty)")),
        ]);
        let report = asking(&mut conn, &changes, &[]).await;
        left(&report, "ck_above", IMPURE);
        drop_schema(&mut conn, s).await;
    }
}

/// A check whose answer the row alone may not decide is counted over no copy,
/// and after no retype; where the stored rows answer without a replay, they
/// still do (DEC-3442.10).
#[tokio::test]
#[ignore = "needs live PostgreSQL 16 and 18; run scripts/live-tests-pg.sh"]
async fn a_check_that_reads_more_than_its_row_is_answered_as_without_a_replay() {
    const IMPURE: &str =
        "its answer may depend on more than the row, which a copy cannot reproduce";
    const ENV: &str = "current_setting('transaction_read_only') = 'off'";
    for server in servers() {
        let mut conn = on(&server).await;
        let s = "replay3442_impure";
        fresh(&mut conn, s).await;
        conn.execute(&format!(
            "CREATE TYPE {s}.state AS ENUM ('old', 'x');
             CREATE TYPE {s}.other AS ENUM ('a');
             CREATE DOMAIN {s}.writable AS text CHECK (pg_catalog.{ENV});
             CREATE FUNCTION {s}.body(bigint) RETURNS boolean LANGUAGE sql IMMUTABLE
               RETURN $1 > 0 AND pg_catalog.{ENV};
             CREATE FUNCTION {s}.positive(bigint) RETURNS boolean LANGUAGE sql IMMUTABLE
               RETURN $1 > 0;
             CREATE FUNCTION {s}.same(bigint, bigint) RETURNS boolean LANGUAGE sql IMMUTABLE
               RETURN $1 = $2;
             CREATE OPERATOR {s}.=== (FUNCTION = {s}.same, LEFTARG = bigint, RIGHTARG = bigint);
             CREATE FUNCTION {s}.ranked({s}.other) RETURNS integer LANGUAGE sql IMMUTABLE
               SET search_path = '' AS $$ SELECT 1 $$;
             CREATE CAST ({s}.other AS integer) WITH FUNCTION {s}.ranked({s}.other);
             CREATE FUNCTION {s}.order8(bigint, bigint) RETURNS integer LANGUAGE sql IMMUTABLE
               SET search_path = '' AS $$ SELECT pg_catalog.btint8cmp($1, $2) $$;
             CREATE OPERATOR {s}.<<< (FUNCTION = pg_catalog.int8lt,
               LEFTARG = bigint, RIGHTARG = bigint);
             CREATE OPERATOR CLASS {s}.ordered FOR TYPE bigint USING btree AS
               OPERATOR 1 {s}.<<<, FUNCTION 1 {s}.order8(bigint, bigint);
             CREATE TABLE {s}.items (qty integer, state {s}.state, at timestamptz, name text);
             CREATE TABLE {s}.beside (other integer);
             INSERT INTO {s}.items
               VALUES (1, 'old', '2020-01-01', 'a'), (2, 'old', '2020-01-01', 'b');
             INSERT INTO {s}.beside VALUES (1);"
        ))
        .await
        .unwrap();
        let t = TableName::new(s, "items");
        let beside = TableName::new(s, "beside");
        let columns = [
            t.column("qty"),
            t.column("state"),
            t.column("at"),
            t.column("name"),
            beside.column("other"),
        ];
        let answers = |report: &Preflight, checks: &[(&str, String, &str)]| {
            let answered: Vec<_> = checks
                .iter()
                .map(|(name, ..)| (*name, outcome(report, name)))
                .collect();
            let expected: Vec<_> = checks
                .iter()
                .map(|(name, _, why)| (*name, (*why).to_owned()))
                .collect();
            assert_eq!(answered, expected);
        };

        let retyped = [
            ("ck_env", format!("qty > 0 AND {ENV}"), IMPURE),
            // Only the engine sees an output function.
            ("ck_text", "state::text <> 'x'".into(), IMPURE),
            ("ck_now", "at < now()".into(), IMPURE),
            // Only the judge sees a domain's check, and past a body's label.
            (
                "ck_domain",
                format!("name::{s}.writable IS NOT NULL"),
                IMPURE,
            ),
            ("ck_body", format!("{s}.body(qty)"), IMPURE),
            // A user's routine, however honest its label: a function, an
            // operator's and a cast's.
            ("ck_positive", format!("{s}.positive(qty)"), IMPURE),
            ("ck_operator", format!("qty OPERATOR({s}.===) qty"), IMPURE),
            (
                "ck_cast",
                format!("qty > 0 AND 'a'::{s}.other::integer = 1"),
                IMPURE,
            ),
            // A row comparison runs its family's support function, which no
            // node names.
            (
                "ck_row",
                format!("ROW(qty, qty) OPERATOR({s}.<<<) ROW(qty + 1, qty + 1)"),
                IMPURE,
            ),
            ("ck_state", "state <> 'x'".into(), "counted"),
            ("ck_broken", "qty > 1".into(), "counted"),
        ];
        let widened = retype(&t, "qty", "integer", "bigint", None);
        let mut changes = vec![widened];
        changes.extend(retyped.iter().map(|(name, p, _)| check(&t, name, p)));
        // No step reaches this table: the stored rows are counted, as without
        // a read set.
        changes.push(check(&beside, "ck_beside", &format!("other > 0 AND {ENV}")));
        let report = asking(&mut conn, &set(changes), &columns).await;
        answers(&report, &retyped);
        assert_eq!(broken(&mut conn, &report, "ck_broken").await, 1);
        assert!(of_check(&report, "ck_beside").pour.is_none());
        let steps = format!("ALTER TABLE {s}.items ALTER COLUMN qty TYPE bigint;");
        for (name, predicate, why) in &retyped {
            if *why != "counted" {
                let ran = check_taken(&mut conn, &steps, &format!("{s}.items"), predicate).await;
                assert!(ran.is_ok(), "{name}: {ran:?}");
            }
        }

        // Only a label renamed: the stored rows answer, as without a replay.
        let relabel = Change::TypeValue(TypeValueChange::RenameEnumValue {
            uid: "y_000003".parse().unwrap(),
            name: format!("{s}.other").parse().unwrap(),
            from: "a".into(),
            to: "b".into(),
            ordinal: 0,
            retained: Vec::new(),
            definition: Box::new(ManagedType::Enum {
                values: vec!["b".into()],
            }),
        });
        let renamed = [
            ("ck_positive", format!("{s}.positive(qty)"), "counted"),
            ("ck_now", "qty > 1 AND at < now()".into(), "counted"),
        ];
        let mut changes = vec![relabel];
        changes.extend(renamed.iter().map(|(name, p, _)| check(&t, name, p)));
        let report = asking(&mut conn, &set(changes), &columns[..4]).await;
        answers(&report, &renamed);
        let probe = of_check(&report, "ck_now");
        assert!(
            probe.pour.is_none()
                && probe
                    .sql
                    .contains(&format!("FROM \"{s}\".\"items\" WHERE NOT (")),
            "{probe:#?}"
        );
        assert_eq!(broken(&mut conn, &report, "ck_now").await, 1);

        // A generated column the copy would compute is held to the same.
        let generated = |name: &str, of: &str, expression: String| {
            add(
                &t,
                name,
                of,
                ValueSource::Generated(Generated {
                    expression,
                    stored: true,
                }),
            )
        };
        let report = asking(
            &mut conn,
            &set(vec![
                generated("note", "text", format!("(name)::{s}.writable")),
                generated("twice", "integer", "qty * 2".into()),
                generated("flag", "boolean", format!("{s}.positive(qty)")),
                check(&t, "ck_note", "note <> 'z'"),
                check(&t, "ck_twice", "twice > 2"),
                check(&t, "ck_flag", "flag"),
            ]),
            &columns[..4],
        )
        .await;
        left(&report, "ck_note", IMPURE);
        left(&report, "ck_flag", IMPURE);
        assert_eq!(broken(&mut conn, &report, "ck_twice").await, 1);
        drop_schema(&mut conn, s).await;
    }
}

/// The plan's statement binds a check on its table's schema, and a count runs
/// the same text on the empty path. Where a function of that schema takes an
/// argument more closely than the built-in, the two call different code.
#[tokio::test]
#[ignore = "needs live PostgreSQL 16 and 18; run scripts/live-tests-pg.sh"]
async fn a_check_the_copy_would_bind_differently_is_unchecked_by_name() {
    const OTHER: &str = "the copy would bind it to other routines than the plan's statement";
    const IMPURE: &str =
        "its answer may depend on more than the row, which a copy cannot reproduce";
    for server in servers() {
        let mut conn = on(&server).await;
        let s = "replay3442_check_bound";
        fresh(&mut conn, s).await;
        conn.execute(&format!(
            "CREATE FUNCTION {s}.lower(varchar) RETURNS text LANGUAGE sql IMMUTABLE
               SET search_path = '' AS $$ SELECT 'mine'::pg_catalog.text $$;
             CREATE FUNCTION {s}.only_here(varchar) RETURNS boolean LANGUAGE sql IMMUTABLE
               SET search_path = '' AS $$ SELECT $1 OPERATOR(pg_catalog.<>) 'zz' $$;
             CREATE TABLE {s}.items (v text);
             CREATE TABLE {s}.kept (k varchar, spare integer);
             CREATE TABLE {s}.made (g varchar);
             INSERT INTO {s}.items VALUES ('X'), ('keep');
             INSERT INTO {s}.kept VALUES ('X', 1), ('keep', 2);
             INSERT INTO {s}.made VALUES ('X'), ('keep');"
        ))
        .await
        .unwrap();
        let items = TableName::new(s, "items");
        let kept = TableName::new(s, "kept");
        let made = TableName::new(s, "made");
        let computed = |name: &str, expression: &str| {
            add(
                &made,
                name,
                "text",
                ValueSource::Generated(Generated {
                    expression: expression.into(),
                    stored: true,
                }),
            )
        };
        let qualified = format!("{s}.lower(v) = 'mine' AND v = 'keep'");
        let checks = [
            (&items, "ck_shadowed", "lower(v) = 'mine'", OTHER),
            // It does not bind at all on the empty path.
            (&items, "ck_only_here", "only_here(v)", OTHER),
            // Bound alike, and left for calling a user's routine past a retype.
            (&items, "ck_qualified", qualified.as_str(), IMPURE),
            (&items, "ck_built_in", "upper(v) = 'KEEP'", "counted"),
            // No conversion and no rename: the stored rows would be counted
            // where the bindings agree.
            (&kept, "ck_kept", "lower(k) = 'mine'", OTHER),
            (&kept, "ck_kept_plain", "upper(k) = 'KEEP'", "counted"),
        ];
        let mut changes = vec![
            retype(&items, "v", "text", "varchar", None),
            Change::Column(ColumnChange::DropColumn {
                uid: uid("spare"),
                column: kept.column("spare"),
            }),
            computed("low", "lower(g)"),
            computed("up", "upper(g)"),
        ];
        changes.extend(checks.iter().map(|(t, name, p, _)| check(t, name, p)));
        changes.push(check(&made, "ck_low", "low = 'mine'"));
        changes.push(check(&made, "ck_up", "up = 'KEEP'"));
        let report = asking(
            &mut conn,
            &set(changes),
            &[kept.column("k"), made.column("g")],
        )
        .await;

        let generated = format!("column `low`: {OTHER}");
        let expected: Vec<_> = checks
            .iter()
            .map(|(_, name, _, why)| (*name, (*why).to_owned()))
            .chain([("ck_low", generated), ("ck_up", "counted".to_owned())])
            .collect();
        let answered: Vec<_> = expected
            .iter()
            .map(|(name, _)| (*name, outcome(&report, name)))
            .collect();
        assert_eq!(answered, expected);
        for name in ["ck_built_in", "ck_kept_plain", "ck_up"] {
            assert_eq!(broken(&mut conn, &report, name).await, 1, "{name}");
        }

        // The engine takes what was left, on the path the plan writes on.
        let path = format!("SET LOCAL search_path = {s}, pg_temp;");
        for (t, name, predicate, why) in checks {
            if why != OTHER {
                continue;
            }
            let step = if *t == items {
                format!("ALTER TABLE {s}.items ALTER COLUMN v TYPE varchar;")
            } else {
                format!("ALTER TABLE {s}.kept DROP COLUMN spare;")
            };
            let table = format!("{s}.{}", t.name);
            let ran = check_taken(&mut conn, &format!("{path} {step}"), &table, predicate).await;
            assert!(ran.is_ok(), "{name}: {ran:?}");
        }
        let steps = format!(
            "{path} ALTER TABLE {s}.made ADD COLUMN low text
               GENERATED ALWAYS AS (lower(g)) STORED;"
        );
        let ran = check_taken(&mut conn, &steps, &format!("{s}.made"), "low = 'mine'").await;
        assert!(ran.is_ok(), "{ran:?}");
        drop_schema(&mut conn, s).await;
    }
}

pub(super) fn unique(table: &TableName, columns: &[&str]) -> Change {
    Change::Constraint(ConstraintChange::AddUnique {
        table: table.clone(),
        name: "uq".into(),
        constraint: pbps_model::UniqueConstraint {
            columns: columns.iter().map(|c| (*c).into()).collect(),
            storage_parameters: Default::default(),
            filegroup: None,
        },
        clustered: false,
    })
}

fn primary(table: &TableName, column: &str) -> Change {
    Change::Constraint(ConstraintChange::SetPrimaryKey {
        table: table.clone(),
        from: None,
        to: Some(pbps_model::PrimaryKey {
            name: None,
            columns: vec![column.into()],
            storage_parameters: Default::default(),
            filegroup: None,
        }),
        nonclustered: false,
    })
}

fn filtered(table: &TableName, column: &str, predicate: &str) -> Change {
    Change::Index(IndexChange::AddIndex {
        table: table.clone(),
        name: "uq".into(),
        index: Box::new(pbps_model::Index {
            columns: vec![pbps_model::IndexColumn {
                key: pbps_model::IndexKey::Column(column.into()),
                descending: false,
                opclass: None,
                collation: None,
                opclass_parameters: Default::default(),
            }],
            include: Vec::new(),
            unique: true,
            filter: Some(predicate.to_owned()),
            method: Default::default(),
            storage_parameters: Default::default(),
            filegroup: None,
        }),
        clustered: false,
        rehearsal: None,
    })
}

/// The rows the report's one key is told would collide.
pub(super) async fn collisions(conn: &mut Conn, report: &Preflight) -> i64 {
    let counts = measure(conn, &report.probes).await;
    one(&counts, "rows that would collide")
}

/// No count of the report's key is asked, and one reason says `why`.
pub(super) fn unasked(report: &Preflight, why: &str) {
    assert!(
        report.probes.iter().all(|p| !p.description.contains(" uq")),
        "{report:#?}"
    );
    assert!(
        report.unchecked.iter().any(|u| u.reason.contains(why)),
        "{why}: {report:#?}"
    );
}

/// The copy the report's key is counted over.
pub(super) fn key_copy(report: &Preflight) -> pbps_dialect::Pour {
    let probe = report
        .probes
        .iter()
        .find(|p| p.description.ends_with(" compares"))
        .unwrap_or_else(|| panic!("{report:#?}"));
    *probe.pour.clone().expect("poured")
}

/// `pour` with its bound of 1,024 MB replaced by `bytes`.
fn bounded(pour: &pbps_dialect::Pour, bytes: i64) -> pbps_dialect::Pour {
    let mut pour = pour.clone();
    assert!(pour.batches.contains("1073741824"), "{}", pour.batches);
    pour.batches = pour.batches.replace("1073741824", &bytes.to_string());
    pour
}

#[tokio::test]
#[ignore = "needs live PostgreSQL 16 and 18; run scripts/live-tests-pg.sh"]
async fn a_key_after_a_conversion_is_counted_on_the_converted_values() {
    for server in servers() {
        let mut conn = on(&server).await;
        let s = "replay3442_key_converted";
        fresh(&mut conn, s).await;
        conn.execute(&format!(
            "CREATE TABLE {s}.items (v numeric);
             INSERT INTO {s}.items VALUES (1.04), (1.01), (2), (NULL), (NULL);"
        ))
        .await
        .unwrap();
        let t = TableName::new(s, "items");
        for (to, colliding) in [("numeric(10,0)", 2), ("numeric(10,2)", 0)] {
            let changes = set(vec![
                retype(&t, "v", "numeric", to, None),
                unique(&t, &["v"]),
            ]);
            let report = asking(&mut conn, &changes, &[]).await;
            assert_eq!(collisions(&mut conn, &report).await, colliding, "{to}");
            let ran = engine_takes(
                &mut conn,
                &format!(
                    "ALTER TABLE {s}.items ALTER COLUMN v TYPE {to};
                     ALTER TABLE {s}.items ADD CONSTRAINT uq UNIQUE (v);"
                ),
            )
            .await;
            assert_eq!(ran.err(), (colliding > 0).then(|| "23505".to_owned()));
        }
        assert_eq!(temporary_objects(&mut conn).await, "0");
        drop_schema(&mut conn, s).await;
    }
}

#[tokio::test]
#[ignore = "needs live PostgreSQL 16 and 18; run scripts/live-tests-pg.sh"]
async fn a_key_after_a_recorded_conversion_counts_what_the_plan_stores() {
    for server in servers() {
        let mut conn = on(&server).await;
        let s = "replay3442_key_recorded";
        fresh(&mut conn, s).await;
        conn.execute(&format!(
            "CREATE TABLE {s}.items (id integer, v integer);
             INSERT INTO {s}.items VALUES (1, 1), (2, 11), (3, 5), (4, 5);"
        ))
        .await
        .unwrap();
        let t = TableName::new(s, "items");
        let columns = [t.column("id"), t.column("v")];
        // The first folds distinct values together; the second tells the
        // stored duplicates apart.
        for (using, colliding) in [("v % 10", 4), ("id * 1", 0)] {
            let changes = set(vec![
                retype(&t, "v", "integer", "bigint", Some(using)),
                unique(&t, &["v"]),
            ]);
            let report = preflight(&changes, &Default::default(), &[columns[1].clone()].into());
            assert_eq!(collisions(&mut conn, &report).await, colliding, "{using}");
            let ran = engine_takes(
                &mut conn,
                &format!(
                    "ALTER TABLE {s}.items ALTER COLUMN v TYPE bigint USING {using};
                     ALTER TABLE {s}.items ADD CONSTRAINT uq UNIQUE (v);"
                ),
            )
            .await;
            assert_eq!(ran.err(), (colliding > 0).then(|| "23505".to_owned()));
            // Not certified, it may give other values when the plan runs.
            unasked(&plain(&changes), "may give another value");
        }
        assert_eq!(temporary_objects(&mut conn).await, "0");
        drop_schema(&mut conn, s).await;
    }
}

#[tokio::test]
#[ignore = "needs live PostgreSQL 16 and 18; run scripts/live-tests-pg.sh"]
async fn a_key_over_an_added_generated_column_counts_what_it_computes() {
    for server in servers() {
        let mut conn = on(&server).await;
        let s = "replay3442_key_generated";
        fresh(&mut conn, s).await;
        conn.execute(&format!(
            "CREATE TABLE {s}.items (qty integer);
             INSERT INTO {s}.items VALUES (1), (3), (2);
             CREATE FUNCTION {s}.kept(integer) RETURNS integer LANGUAGE sql IMMUTABLE
               AS 'SELECT $1';"
        ))
        .await
        .unwrap();
        let t = TableName::new(s, "items");
        let held = [t.column("qty")];
        let computed = |expression: String| {
            set(vec![
                add(
                    &t,
                    "g",
                    "integer",
                    ValueSource::Generated(Generated {
                        expression,
                        stored: true,
                    }),
                ),
                unique(&t, &["g"]),
            ])
        };
        for (expression, colliding) in [("qty % 2", 2), ("qty * 2", 0)] {
            let report = asking(&mut conn, &computed(expression.to_owned()), &held).await;
            assert_eq!(collisions(&mut conn, &report).await, colliding);
            let ran = engine_takes(
                &mut conn,
                &format!(
                    "ALTER TABLE {s}.items ADD COLUMN g integer
                       GENERATED ALWAYS AS ({expression}) STORED;
                     ALTER TABLE {s}.items ADD CONSTRAINT uq UNIQUE (g);"
                ),
            )
            .await;
            assert_eq!(ran.err(), (colliding > 0).then(|| "23505".to_owned()));
        }
        // A user routine's label is not what makes a value repeat.
        let report = asking(&mut conn, &computed(format!("{s}.kept(qty)")), &held).await;
        unasked(&report, "is not admitted");
        assert_eq!(temporary_objects(&mut conn).await, "0");
        drop_schema(&mut conn, s).await;
    }
}

#[tokio::test]
#[ignore = "needs live PostgreSQL 16 and 18; run scripts/live-tests-pg.sh"]
async fn a_primary_key_after_a_conversion_counts_its_nulls_and_duplicates() {
    for server in servers() {
        let mut conn = on(&server).await;
        let s = "replay3442_key_primary";
        fresh(&mut conn, s).await;
        conn.execute(&format!(
            "CREATE TABLE {s}.dirty (v numeric);
             INSERT INTO {s}.dirty VALUES (1.04), (1.01), (NULL);
             CREATE TABLE {s}.clean (v numeric);
             INSERT INTO {s}.clean VALUES (1.04), (2.01);"
        ))
        .await
        .unwrap();
        for (name, colliding, nulls) in [("dirty", 2, 1), ("clean", 0, 0)] {
            let t = TableName::new(s, name);
            let changes = set(vec![
                retype(&t, "v", "numeric", "numeric(10,0)", None),
                primary(&t, "v"),
            ]);
            let report = asking(&mut conn, &changes, &[]).await;
            let counts = measure(&mut conn, &report.probes).await;
            assert_eq!(one(&counts, "rows that would collide"), colliding);
            assert_eq!(one(&counts, "existing NULLs in"), nulls, "{counts:#?}");
            let ran = engine_takes(
                &mut conn,
                &format!(
                    "ALTER TABLE {s}.{name} ALTER COLUMN v TYPE numeric(10,0);
                     ALTER TABLE {s}.{name} ADD PRIMARY KEY (v);"
                ),
            )
            .await;
            assert_eq!(ran.is_ok(), colliding + nulls == 0, "{ran:?}");
        }
        assert_eq!(temporary_objects(&mut conn).await, "0");
        drop_schema(&mut conn, s).await;
    }
}

#[tokio::test]
#[ignore = "needs live PostgreSQL 16 and 18; run scripts/live-tests-pg.sh"]
async fn a_key_after_a_detach_does_not_count_the_detached_rows() {
    for server in servers() {
        let mut conn = on(&server).await;
        let s = "replay3442_key_detached";
        let p = TableName::new(s, "p");
        let (first, moving) = (TableName::new(s, "p_1"), TableName::new(s, "p_2"));
        let columns = || {
            [("id", "integer"), ("v", "integer")]
                .into_iter()
                .map(|(name, of)| (name.into(), Column::new(ty(of))))
                .collect()
        };
        let parent = pbps_model::Table {
            partition_by: Some(pbps_model::PartitionBy {
                strategy: Default::default(),
                columns: vec!["id".into()],
                external: false,
            }),
            columns: columns(),
            ..Default::default()
        };
        let member = pbps_model::Table {
            partition_of: Some(pbps_model::PartitionOf {
                parent: p.clone(),
                bound: pbps_model::PartitionBound::Default,
                columns: Default::default(),
            }),
            ..Default::default()
        };
        for attaching in [false, true] {
            fresh(&mut conn, s).await;
            let second = if attaching {
                format!("CREATE TABLE {s}.p_2 (id integer, v integer);")
            } else {
                format!("CREATE TABLE {s}.p_2 PARTITION OF {s}.p FOR VALUES FROM (10) TO (20);")
            };
            // Only the moving table holds duplicates.
            conn.execute(&format!(
                "CREATE TABLE {s}.p (id integer, v integer) PARTITION BY RANGE (id);
                 CREATE TABLE {s}.p_1 PARTITION OF {s}.p FOR VALUES FROM (0) TO (10);
                 {second}
                 INSERT INTO {s}.p_1 VALUES (1, 1), (2, 1);
                 INSERT INTO {s}.p_2 VALUES (11, 5), (11, 5);"
            ))
            .await
            .unwrap();
            let mut stored = pbps_model::Schema::default();
            stored.tables.insert(p.clone(), parent.clone());
            stored.tables.insert(first.clone(), member.clone());
            stored.tables.insert(
                moving.clone(),
                if attaching {
                    pbps_model::Table {
                        partition_by: None,
                        ..parent.clone()
                    }
                } else {
                    member.clone()
                },
            );
            let mut ids = pbps_model::IdsFile::default();
            for (of, name) in [
                ("t_aaaaaa", &p),
                ("t_bbbbbb", &first),
                ("t_cccccc", &moving),
            ] {
                ids.tables.insert(of.parse().unwrap(), name.clone());
            }
            ids.columns
                .insert("c_aaaaaa".parse().unwrap(), p.column("id"));
            ids.columns
                .insert("c_bbbbbb".parse().unwrap(), p.column("v"));
            let mut after = ids.clone();
            for (of, column) in [("c_cccccc", "id"), ("c_dddddd", "v")] {
                let own = if attaching { &mut ids } else { &mut after };
                own.columns
                    .insert(of.parse().unwrap(), moving.column(column));
            }
            let step = Change::Partition(if attaching {
                PartitionChange::AttachPartition {
                    uid: "t_cccccc".parse().unwrap(),
                    table: moving.clone(),
                    parent: p.clone(),
                    bound: pbps_model::PartitionBound::Default,
                    key: Vec::new(),
                    shape: Box::new(member.clone()),
                    rehearsal: None,
                }
            } else {
                PartitionChange::DetachPartition {
                    uid: "t_cccccc".parse().unwrap(),
                    table: moving.clone(),
                    parent: p.clone(),
                    names: Vec::new(),
                    shape: Box::new(pbps_model::Table {
                        partition_by: None,
                        ..parent.clone()
                    }),
                }
            });
            let changes = set(vec![step, unique(&p, &["id", "v"])]);
            let names = PlanNames::of(&changes.changes, &after).unwrap();
            let partitions = Partitions::of(&stored).renamed(&names);
            let before = pbps_model::operation::Snapshot {
                schema: &stored,
                ids: &ids,
            };
            let report = Postgres::new().preflight_with_facts(
                &names,
                &partitions,
                Some(before),
                &Default::default(),
            );
            let colliding = if attaching { 2 } else { 0 };
            assert_eq!(collisions(&mut conn, &report).await, colliding);
            let moved = if attaching {
                format!("ALTER TABLE {s}.p ATTACH PARTITION {s}.p_2 FOR VALUES FROM (10) TO (20);")
            } else {
                format!("ALTER TABLE {s}.p DETACH PARTITION {s}.p_2;")
            };
            let ran = engine_takes(
                &mut conn,
                &format!("{moved} ALTER TABLE {s}.p ADD CONSTRAINT uq UNIQUE (id, v);"),
            )
            .await;
            assert_eq!(ran.err(), attaching.then(|| "23505".to_owned()));
        }
        drop_schema(&mut conn, s).await;
    }
}

#[tokio::test]
#[ignore = "needs live PostgreSQL 16 and 18; run scripts/live-tests-pg.sh"]
async fn a_filtered_unique_index_after_a_rename_keeps_its_predicate() {
    for server in servers() {
        let mut conn = on(&server).await;
        let s = "replay3442_key_filtered";
        fresh(&mut conn, s).await;
        conn.execute(&format!(
            "CREATE TABLE {s}.items (k integer, cost integer, note text);
             INSERT INTO {s}.items VALUES (1, 1, 'a'), (1, 2, 'b'), (2, -1, 'c'), (2, -2, 'd');
             CREATE FUNCTION {s}.positive(integer) RETURNS boolean LANGUAGE sql IMMUTABLE
               AS 'SELECT $1 > 0';
             CREATE DOMAIN {s}.reading AS text
               CHECK (current_setting('transaction_read_only') = 'on');"
        ))
        .await
        .unwrap();
        let t = TableName::new(s, "items");
        let held = [t.column("k"), t.column("cost"), t.column("note")];
        // A renamed column has its identity from the step, by its final name.
        let beside = [t.column("k"), t.column("note")];
        for (predicate, colliding) in [("price > 0", 2), ("price > 1", 0)] {
            let changes = set(vec![
                rename(&t, "cost", "price"),
                filtered(&t, "k", predicate),
            ]);
            let report = asking(&mut conn, &changes, &beside).await;
            assert_eq!(collisions(&mut conn, &report).await, colliding);
            let ran = engine_takes(
                &mut conn,
                &format!(
                    "ALTER TABLE {s}.items RENAME COLUMN cost TO price;
                     CREATE UNIQUE INDEX uq ON {s}.items (k) WHERE {predicate};"
                ),
            )
            .await;
            assert_eq!(ran.err(), (colliding > 0).then(|| "23505".to_owned()));
        }
        // An added column the predicate does not read leaves the stored rows
        // to answer it.
        let changes = set(vec![
            add(&t, "extra", "text", ValueSource::None),
            filtered(&t, "k", "cost > 0"),
        ]);
        let report = asking(&mut conn, &changes, &held).await;
        assert_eq!(collisions(&mut conn, &report).await, 2);
        // A user routine after a conversion, and a domain whose check passes
        // only where nothing can be written: the build refuses the second,
        // which a count over a copy would call clean.
        for (predicate, why) in [
            (format!("{s}.positive(cost::integer)"), "is not admitted"),
            (
                format!("(note::{s}.reading) IS NOT NULL"),
                "more than the row",
            ),
        ] {
            let changes = set(vec![
                retype(&t, "cost", "integer", "bigint", None),
                filtered(&t, "k", &predicate),
            ]);
            let report = asking(&mut conn, &changes, &held).await;
            unasked(&report, why);
        }
        let ran = engine_takes(
            &mut conn,
            &format!(
                "CREATE UNIQUE INDEX uq ON {s}.items (k) WHERE (note::{s}.reading) IS NOT NULL;"
            ),
        )
        .await;
        assert_eq!(ran.err(), Some("23514".to_owned()));
        assert_eq!(temporary_objects(&mut conn).await, "0");
        drop_schema(&mut conn, s).await;
    }
}

#[tokio::test]
#[ignore = "needs live PostgreSQL 16 and 18; run scripts/live-tests-pg.sh"]
async fn a_unique_key_over_the_copy_bound_is_unchecked_while_the_conversion_is_judged() {
    for server in servers() {
        let mut conn = on(&server).await;
        let s = "replay3442_key_bound";
        fresh(&mut conn, s).await;
        // A few megabytes on disk, of which the key is a few kilobytes.
        conn.execute(&format!(
            "CREATE TABLE {s}.items (v varchar(20), pad text) WITH (autovacuum_enabled = false);
             INSERT INTO {s}.items
               SELECT g, repeat('x', 1000) FROM pg_catalog.generate_series(1, 2000) AS g;"
        ))
        .await
        .unwrap();
        let t = TableName::new(s, "items");
        let changes = set(vec![
            retype(&t, "v", "varchar(20)", "varchar(10)", None),
            unique(&t, &["v"]),
        ]);
        let report = asking(&mut conn, &changes, &[]).await;
        let pour = key_copy(&report);
        let reason = |answer: ProbeAnswer| match answer {
            ProbeAnswer::Unchecked { reason } => reason,
            other @ (ProbeAnswer::Counted { .. }
            | ProbeAnswer::Refused { .. }
            | ProbeAnswer::Rejected { .. }
            | ProbeAnswer::AtApply) => panic!("{other:?}"),
        };
        let counted = ProbeAnswer::Counted {
            totals: vec![0],
            complete: true,
        };
        // Under the bound on disk, it is asked without statistics.
        assert_eq!(conn.pour(&pour).await.unwrap(), counted);
        // Over it, the estimate needs them.
        let why = reason(conn.pour(&bounded(&pour, 1 << 20)).await.unwrap());
        assert!(why.contains("no statistics"), "{why}");
        conn.execute(&format!("ANALYZE {s}.items;")).await.unwrap();
        // The copy of the key alone is under it, though the table is not.
        assert_eq!(conn.pour(&bounded(&pour, 1 << 20)).await.unwrap(), counted);
        let why = reason(conn.pour(&bounded(&pour, 32 << 10)).await.unwrap());
        assert!(
            why.contains("estimated at") && why.contains("max_preflight_copy_mb"),
            "{why}"
        );
        // The conversion answers row by row, so no size stops it.
        let converted = report
            .probes
            .iter()
            .find(|p| p.description.starts_with("the conversion of"))
            .and_then(|p| p.pour.as_deref())
            .expect("poured");
        assert!(
            !converted.batches.contains("1073741824"),
            "{}",
            converted.batches
        );
        assert!(matches!(
            conn.pour(converted).await.unwrap(),
            ProbeAnswer::Counted { complete: true, .. }
        ));
        // With nothing converted first, the stored table is counted and
        // nothing is copied.
        let alone = asking(&mut conn, &set(vec![unique(&t, &["v"])]), &[t.column("v")]).await;
        assert!(alone.probes.iter().all(|p| p.pour.is_none()), "{alone:#?}");
        assert_eq!(temporary_objects(&mut conn).await, "0");
        drop_schema(&mut conn, s).await;
    }
}

#[tokio::test]
#[ignore = "needs live PostgreSQL 16 and 18; run scripts/live-tests-pg.sh"]
async fn a_partitioned_tables_leaves_are_summed_against_the_copy_bound() {
    for server in servers() {
        let mut conn = on(&server).await;
        let s = "replay3442_key_leaves";
        fresh(&mut conn, s).await;
        conn.execute(&format!(
            "CREATE TABLE {s}.p (id integer, v text) PARTITION BY RANGE (id);
             CREATE TABLE {s}.p_1 PARTITION OF {s}.p FOR VALUES FROM (0) TO (10000);
             CREATE TABLE {s}.p_2 PARTITION OF {s}.p FOR VALUES FROM (10000) TO (20000);
             INSERT INTO {s}.p SELECT g, repeat('x', 1000) || g
               FROM pg_catalog.generate_series(1, 2000) AS g;
             INSERT INTO {s}.p SELECT 10000 + g, repeat('x', 1000) || g
               FROM pg_catalog.generate_series(1, 2000) AS g;
             ANALYZE {s}.p;"
        ))
        .await
        .unwrap();
        let bound: i64 = 3 << 20;
        // Each partition alone is under the bound, and the two are not.
        assert_eq!(
            text(
                &mut conn,
                &format!(
                    "SELECT (max(b) < {bound} AND sum(b) > {bound})::text FROM (
                       SELECT pg_catalog.pg_table_size(c) AS b FROM pg_catalog.unnest(
                         ARRAY['{s}.p_1', '{s}.p_2']::pg_catalog.regclass[]) AS c) AS sizes"
                )
            )
            .await,
            "true"
        );
        let t = TableName::new(s, "p");
        let changes = set(vec![
            retype(&t, "v", "text", "varchar(2000)", None),
            unique(&t, &["id", "v"]),
        ]);
        let report = asking(&mut conn, &changes, &[t.column("id")]).await;
        let pour = key_copy(&report);
        let ProbeAnswer::Unchecked { reason } = conn.pour(&bounded(&pour, bound)).await.unwrap()
        else {
            panic!("the leaves together are over the bound");
        };
        assert!(reason.contains("estimated at"), "{reason}");
        assert!(matches!(
            conn.pour(&pour).await.unwrap(),
            ProbeAnswer::Counted { complete: true, .. }
        ));
        drop_schema(&mut conn, s).await;
    }
}

#[tokio::test]
#[ignore = "needs live PostgreSQL 16 and 18; run scripts/live-tests-pg.sh"]
async fn a_key_copy_under_row_security_or_an_event_trigger_is_unchecked() {
    for server in servers() {
        let mut conn = on(&server).await;
        let s = "replay3442_key_filtered_rows";
        let owner = "replay3442_key_owner";
        fresh(&mut conn, s).await;
        conn.execute(&format!(
            "DROP ROLE IF EXISTS {owner}; CREATE ROLE {owner} NOLOGIN;
             CREATE TABLE {s}.items (v integer);
             INSERT INTO {s}.items VALUES (1), (1);
             ALTER TABLE {s}.items OWNER TO {owner};
             GRANT USAGE ON SCHEMA {s} TO {owner};
             ALTER TABLE {s}.items ENABLE ROW LEVEL SECURITY;
             ALTER TABLE {s}.items FORCE ROW LEVEL SECURITY;"
        ))
        .await
        .unwrap();
        let t = TableName::new(s, "items");
        let changes = set(vec![
            retype(&t, "v", "integer", "bigint", None),
            unique(&t, &["v"]),
        ]);
        let report = asking(&mut conn, &changes, &[]).await;
        let pour = key_copy(&report);
        assert_eq!(
            conn.pour(&pour).await.unwrap(),
            ProbeAnswer::Counted {
                totals: vec![2],
                complete: true
            }
        );
        conn.execute(&format!("SET ROLE {owner}")).await.unwrap();
        let ProbeAnswer::Unchecked { reason } = conn.pour(&pour).await.unwrap() else {
            panic!("row security filters the owner");
        };
        assert!(reason.contains("row security"), "{reason}");
        conn.execute("RESET ROLE").await.unwrap();
        drop_schema(&mut conn, s).await;
        conn.execute(&format!("DROP ROLE {owner}")).await.unwrap();
    }
    let mut db = TestDb::create("replay3442_key_trigger").await;
    let conn = &mut db.conn;
    conn.execute(
        "CREATE TABLE public.items (v integer);
         CREATE SEQUENCE public.seen;
         CREATE FUNCTION public.counting() RETURNS event_trigger LANGUAGE plpgsql
           AS $$ BEGIN PERFORM pg_catalog.nextval('public.seen'); END $$;
         CREATE EVENT TRIGGER counting ON ddl_command_start WHEN TAG IN ('CREATE TABLE AS')
           EXECUTE FUNCTION public.counting();",
    )
    .await
    .unwrap();
    let t = TableName::new("public", "items");
    let changes = set(vec![
        retype(&t, "v", "integer", "bigint", None),
        unique(&t, &["v"]),
    ]);
    let report = asking(conn, &changes, &[]).await;
    let ProbeAnswer::Unchecked { reason } = conn.pour(&key_copy(&report)).await.unwrap() else {
        panic!("an event trigger would run");
    };
    assert!(reason.contains("event trigger"), "{reason}");
    assert_eq!(
        text(conn, "SELECT is_called::text FROM public.seen").await,
        "false"
    );
    db.drop().await;
}
