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
    Change::Column(ColumnChange::RenameColumn {
        uid: uid(to),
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
        // The tree as the plan's snapshot states it.
        let mut stored = pbps_model::Schema::default();
        stored
            .tables
            .insert(p.clone(), pbps_model::Table::default());
        stored.tables.insert(
            p_1.clone(),
            pbps_model::Table {
                partition_of: Some(pbps_model::PartitionOf {
                    parent: p.clone(),
                    bound: pbps_model::PartitionBound::Default,
                    columns: Default::default(),
                }),
                ..pbps_model::Table::default()
            },
        );
        let partitions = Partitions::of(&stored);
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
