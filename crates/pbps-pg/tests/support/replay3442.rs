//! A `NOT NULL` or a conversion asked after earlier steps of a plan, judged by
//! the engine over what those steps leave (ADR-0021, #3442). Each answer is held against the
//! plan's own statements run on the same rows.

use super::*;
use pbps_db::ProbeAnswer;
use pbps_dialect::{Preflight, Probe};
use pbps_model::plan_names::PlanNames;
use pbps_model::{
    Change, ChangeSet, Column, ColumnChange, ColumnRef, EnumRebuildStep, ManagedType,
    PartitionChange, Partitions, PlannedChange, TypeValueChange, Uid, UidKind, ValueChange,
    ValueSource,
};
use std::collections::BTreeSet;

/// PostgreSQL 18 and 16: the answers are the engine's, so both are asked.
fn servers() -> [String; 2] {
    [
        conn_str(),
        std::env::var("PBPS_TEST_PG_OLD_DB").expect("the PostgreSQL 16 fixture"),
    ]
}

async fn on(server: &str) -> Conn {
    Conn::connect(Driver::Postgres, server)
        .await
        .expect("connect to the live server")
}

fn set(changes: Vec<Change>) -> ChangeSet {
    ChangeSet {
        changes: changes.into_iter().map(PlannedChange::new).collect(),
    }
}

/// One identity per spelling, so that two steps naming a column mean one.
fn uid(column: &str) -> Uid {
    Uid::derived(UidKind::Column, column, 0)
}

fn retype(table: &TableName, column: &str, from: &str, to: &str, using: Option<&str>) -> Change {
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

fn add(table: &TableName, name: &str, of: &str, source: ValueSource) -> Change {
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

fn tighten(table: &TableName, column: &str, of: &str) -> Change {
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
    Postgres::new().preflight_with_conversions(&names, partitions, None, certified)
}

fn plain(changes: &ChangeSet) -> Preflight {
    preflight(changes, &Default::default(), &Default::default())
}

fn nulls_in<'a>(report: &'a Preflight, column: &ColumnRef) -> &'a Probe {
    let about = format!("existing NULLs in {},", column.shown());
    report
        .probes
        .iter()
        .find(|p| p.description.starts_with(&about))
        .unwrap_or_else(|| panic!("{about} {report:#?}"))
}

/// The rows the engine counts as `NULL` for the new `NOT NULL` on `column`.
async fn nulls(conn: &mut Conn, report: &Preflight, column: &ColumnRef) -> i64 {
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
async fn engine_takes(conn: &mut Conn, statements: &str) -> Result<(), String> {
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

async fn temporary_objects(conn: &mut Conn) -> String {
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
        conn.execute(&format!(
            "CREATE SEQUENCE {s}.seen;
             CREATE FUNCTION {s}.counting(integer) RETURNS bigint LANGUAGE sql IMMUTABLE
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
        holder.execute("ROLLBACK").await.unwrap();
        assert_eq!(temporary_objects(&mut conn).await, "0");
        drop_schema(&mut conn, s).await;
    }
}
