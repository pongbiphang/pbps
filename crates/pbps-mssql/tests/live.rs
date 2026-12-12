//! The SPEC §11.5 invariants, run against a real SQL Server.
//!
//! Everything below `assemble` is covered by unit tests; what only a live server
//! can verify is the other half: that the catalog queries return the shapes the
//! raw structs expect, that the emitter's SQL is SQL the engine accepts, and
//! that the two agree with each other — bootstrap then introspect must return
//! the declared schema, and applying a planned migration must converge on the
//! target.
//!
//! These tests are `#[ignore]`d because they need a server. Run them with
//! `scripts/live-tests.sh`, or start a container yourself and:
//!
//! ```text
//! export PBPS_TEST_DB='Server=localhost,14330;User Id=sa;Password=...;TrustServerCertificate=true'
//! cargo test -p pbps-mssql --test live -- --ignored
//! ```
//!
//! Each test creates and drops its own database, so they can run in parallel
//! and a failed run leaves debris only in a throwaway container.
//!
//! On expression text (defaults, checks, filters): the engine does not store
//! what the user wrote — `amount > 0` becomes `([amount]>(0))`. The declarations
//! in these tests use the engine's stored spelling so that equality holds; the
//! differ-side lightweight normalization for arbitrary spellings is a Phase 3
//! concern (SPEC §8, decision 9).

#[cfg(test)]
use crate::certified_fixture::FixtureEmission as _;

use pbps_db::Conn;
use pbps_dialect::Dialect;
use pbps_model::{
    Clustered, Column, ColumnType, ForeignKey, Identity, IdsFile, Index, IndexColumn, Intent,
    PrimaryKey, ReferentialAction, Schema, StateSnapshot, Table, TableName, Uid, UniqueConstraint,
};
use pbps_mssql::Mssql;

#[path = "live/drop_requirements2400.rs"]
mod drop_requirements2400;

#[path = "live/predicate2400.rs"]
mod predicate2400;

#[path = "live/default_holders2455.rs"]
mod default_holders2455;

#[path = "live/binding_releases.rs"]
mod binding_releases;

#[path = "live/scratch2236.rs"]
mod scratch2236;

#[path = "live/staged2268.rs"]
mod staged2268;

#[path = "live/externals2269.rs"]
mod externals2269;

#[path = "live/authorization2143.rs"]
mod authorization2143;

#[path = "live/builtins2143.rs"]
mod builtins2143;

#[path = "live/deployer2267.rs"]
mod deployer2267;

#[path = "live/reconstruct2374.rs"]
mod reconstruct2374;

#[path = "live/apply2144.rs"]
mod apply2144;

#[path = "support/creation2469.rs"]
mod creation2469;

#[path = "support/assertions2401.rs"]
mod assertions2401;

#[path = "support/annotations2469.rs"]
mod annotations2469;

#[path = "support/commutation.rs"]
mod commutation;

#[path = "support/plan_names.rs"]
mod plan_names_tests;

#[path = "support/estimate.rs"]
mod estimate_tests;

#[path = "support/resolver.rs"]
mod resolver_tests;

#[path = "support/positional_preflight.rs"]
mod positional_preflight_tests;

#[path = "support/removal_names.rs"]
mod removal_names_tests;

#[path = "support/null_predelete.rs"]
mod null_predelete_tests;

#[path = "support/future_grants.rs"]
mod future_grants_tests;

#[tokio::test]
#[ignore = "needs live SQL Server"]
async fn an_authorized_migration_connection_failure_does_not_claim_missing_rights() {
    let mut db = TestDb::create("migration_disconnect445").await;
    pbps_mssql::state::ensure_tables(&mut db.conn)
        .await
        .unwrap();
    db.conn
        .execute("ALTER TABLE dbo.__pbps_state DROP COLUMN state_version, tables_count, modules_count, staged_completed, staged_total;")
        .await
        .unwrap();
    // Severity 20 closes the authorized session while its migration executes.
    db.conn.execute("CREATE TRIGGER disconnect_migration ON DATABASE FOR ALTER_TABLE AS RAISERROR ('migration connection failure fixture', 20, 1) WITH LOG;").await.unwrap();
    let error = pbps_mssql::state::ensure_tables(&mut db.conn)
        .await
        .unwrap_err();
    let message = error.to_string();
    assert!(
        message.contains("timeline-column migration failed"),
        "{message}"
    );
    assert!(!message.contains("right it reports"), "{message}");
    assert!(!message.contains("needs ALTER"), "{message}");
    assert!(
        !message.contains("migration connection failure fixture"),
        "{message}"
    );
    let source = std::error::Error::source(&error).unwrap().to_string();
    assert!(
        source.contains("migration connection failure fixture"),
        "{source}"
    );
    db.conn = connect_live(&conn_str()).await.unwrap();
    db.drop().await;
}

/// Opens a connection to the live SQL Server this suite runs against.
///
/// The driver is named here, once, rather than at each call site below: every
/// test in this file speaks to the container `scripts/live-tests.sh` starts,
/// and repeating that fact at each of them would say nothing the file header
/// does not already say. The PostgreSQL live suite is `pbps-pg`'s own, started
/// by `scripts/live-tests-pg.sh`.
async fn connect_live(connection: &str) -> Result<pbps_db::Conn, pbps_db::DbError> {
    pbps_db::Conn::connect(pbps_db::Driver::Mssql, connection).await
}

#[cfg(unix)]
fn capture_key() -> pbps_db::fingerprint::EnvironmentFingerprintKey {
    use std::io::Write as _;
    #[cfg(unix)]
    use std::os::unix::fs::OpenOptionsExt as _;
    let path = std::env::temp_dir().join(format!("pbps2375-key-{}-{}", std::process::id(), {
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    }));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    options.mode(0o600);
    let mut file = options.open(&path).unwrap();
    file.write_all(b"AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE=")
        .unwrap();
    drop(file);
    let key = pbps_db::fingerprint::EnvironmentFingerprintKey::from_file(&path).unwrap();
    std::fs::remove_file(path).unwrap();
    key
}

#[cfg(not(unix))]
fn capture_key() -> pbps_db::fingerprint::EnvironmentFingerprintKey {
    pbps_db::fingerprint::EnvironmentFingerprintKey::from_env("PBPS_TEST_FINGERPRINT_KEY")
        .expect("the LocalDB runner supplies the environment key")
}

fn conn_str() -> String {
    std::env::var("PBPS_TEST_DB").expect(
        "PBPS_TEST_DB is not set; these tests need a live SQL Server (see scripts/live-tests.sh)",
    )
}

#[tokio::test]
#[ignore = "needs live SQL Server"]
async fn signed_defaults_are_comparable_before_and_after_catalog_folding() {
    let mut db = TestDb::create("signed_defaults").await;
    for (index, (default, stored, value)) in [
        ("- 1", "((-1))", "-1"),
        ("+ 1", "((1))", "1"),
        ("-(-1)", "((1))", "1"),
        ("- /* c */ 1", "((-1))", "-1"),
        ("(-CAST('1' AS int))", "( -CONVERT([int],'1'))", "-1"),
        ("(-CAST('1'\tAS\tint))", "( -CONVERT([int],'1'))", "-1"),
        ("(-CAST('1'\nAS\nint))", "( -CONVERT([int],'1'))", "-1"),
        ("(-CONVERT(int,'1'))", "( -CONVERT([int],'1'))", "-1"),
        (
            "(-CAST('1.25' AS decimal(10,2)))",
            "( -CONVERT([decimal](10,2),'1.25'))",
            "-1.25",
        ),
        (
            "(-CONVERT(numeric(10,2),'1.25'))",
            "( -CONVERT([numeric](10,2),'1.25'))",
            "-1.25",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let column_type = if value == "-1.25" {
            "decimal(10,2)"
        } else {
            "int"
        };
        db.conn.execute(&format!("CREATE TABLE dbo.t{index} (n {column_type} DEFAULT {default}); INSERT dbo.t{index} DEFAULT VALUES;")).await.unwrap();
        let rows = db.conn.query(&format!("SELECT definition FROM sys.default_constraints WHERE parent_object_id=OBJECT_ID('dbo.t{index}')")).await.unwrap();
        assert_eq!(rows[0].try_get::<&str>("definition").unwrap(), Some(stored));
        assert!(pbps_mssql::rows::is_constant(default), "declared {default}");
        assert!(pbps_mssql::rows::is_constant(stored), "stored {stored}");
        let rows = db
            .conn
            .query(&format!(
                "SELECT CONVERT(varchar(20),n) AS n FROM dbo.t{index} WHERE n=({default})"
            ))
            .await
            .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].try_get::<&str>("n").unwrap(), Some(value));
    }
    // Keys travel as quoted data, so comments and groupings are not SQL
    // trivia here. Even tab/LF differ from the ASCII spaces after a sign.
    for (key, accepted) in [
        ("- 1", true),
        ("+  1", true),
        ("-\t1", false),
        ("-\n1", false),
        ("- /* c */ 1", false),
        ("-(-1)", false),
        ("- -1", false),
    ] {
        let rows = db.conn.query(&format!("SELECT CONVERT(varchar(30),TRY_CONVERT(int,N'{key}')) AS i, CONVERT(varchar(30),TRY_CONVERT(decimal(10,2),N'{key}')) AS d")).await.unwrap();
        for column in ["i", "d"] {
            assert_eq!(
                rows[0].try_get::<&str>(column).unwrap().is_some(),
                accepted,
                "{key:?} as {column}"
            );
        }
    }
    db.drop().await;
}

#[tokio::test]
#[ignore = "needs live SQL Server"]
async fn throwing_signed_defaults_do_not_break_explicit_row_reads() {
    use pbps_model::{RowKey, RowScope};
    let mut db = TestDb::create("signed_cast_safety").await;
    for (i, (default, safe)) in [
        ("-CAST('abc' AS int)", false),
        ("-CAST('256' AS tinyint)", false),
        ("-CAST('255' AS tinyint)", true),
        ("-CAST('-32768' AS smallint)", false),
        ("+CAST('-32768' AS smallint)", true),
        ("-CAST('-9223372036854775808' AS bigint)", false),
        ("+CAST('-9223372036854775808' AS bigint)", true),
        ("-CAST(1.25 AS int)", true),
        ("-CAST('1.25' AS int)", false),
        ("-CAST(CAST(1.5 AS money) AS int)", true),
        ("-CAST('9.995' AS decimal(3,2))", false),
        ("-CAST('9.994' AS decimal(3,2))", true),
        ("-CAST('922337203685477.5807' AS money)", true),
        ("-CAST('922337203685477.5808' AS money)", false),
        ("-CAST('-922337203685477.5808' AS money)", false),
        ("+CAST('-922337203685477.5808' AS money)", true),
        ("-CAST('214748.3647' AS smallmoney)", true),
        ("-CAST('214748.3648' AS smallmoney)", false),
        ("-CAST('214748.36475' AS smallmoney)", false),
        ("-CAST('-214748.3648' AS smallmoney)", false),
        ("+CAST('-214748.3648' AS smallmoney)", true),
        ("-CAST('-0.00005' AS money)", true),
        ("-CAST('+ 1' AS float)", false),
        ("-CAST('+-1' AS float)", false),
        ("-CAST('--1' AS real)", false),
        ("-CAST('1e38' AS real)", true),
        ("-CAST('1e39' AS real)", false),
        ("-CAST('1e308' AS float)", true),
        ("-CAST('1e309' AS float)", false),
        ("-CAST('1e-400' AS float)", true),
        ("-CAST('1e-100' AS real)", true),
        // Valid engine conversions outside the proof's grammar stay unknown.
        ("-CAST(CAST('1.25' AS float) AS int)", false),
        ("-CAST('$1' AS money)", false),
    ]
    .into_iter()
    .enumerate()
    {
        let name = TableName::new("dbo", format!("t{i}"));
        let approximate = default.contains("float") || default.contains("real");
        let column_type = if approximate {
            "float"
        } else {
            "decimal(38,10)"
        };
        db.conn.execute(&format!("CREATE TABLE dbo.t{i} (id int PRIMARY KEY, n {column_type} DEFAULT ({default})); INSERT dbo.t{i}(id,n) VALUES(1,1);")).await.unwrap();
        let mut table = Table::default();
        table
            .columns
            .insert("id".into(), Column::new("int".parse().unwrap()).not_null());
        let mut column = Column::new(column_type.parse().unwrap());
        // The catalog deparse is the spelling that broke actual row reads.
        let defaults = db.conn.query(&format!("SELECT definition FROM sys.default_constraints WHERE parent_object_id=OBJECT_ID('dbo.t{i}')")).await.unwrap();
        column.value_source = pbps_model::ValueSource::Default(
            defaults[0]
                .try_get::<&str>("definition")
                .unwrap()
                .unwrap()
                .to_owned(),
        );
        table.columns.insert("n".into(), column);
        table.primary_key = Some(PrimaryKey {
            name: None,
            columns: vec!["id".into()],
            storage_parameters: Default::default(),
            filegroup: None,
        });
        let read = |key| {
            pbps_mssql::rows::query(
                &name,
                &table,
                &RowScope::Keys([RowKey::from(key)].into_iter().collect()),
            )
            .unwrap()
            .unwrap()
        };
        let query = read("1");
        let rows = db
            .conn
            .query(&query.sql)
            .await
            .unwrap_or_else(|e| panic!("explicit row with {default}: {e}"));
        let (_, observed) = pbps_mssql::rows::decode(&name, &query, &rows[0]).unwrap();
        assert_eq!(
            pbps_mssql::rows::confirms_default(&table.columns["n"]),
            safe,
            "{default}"
        );
        assert_eq!(observed.unknown.contains("n"), !safe, "{default}");
        if safe {
            db.conn
                .execute(&format!("INSERT dbo.t{i}(id) VALUES(2);"))
                .await
                .unwrap_or_else(|e| panic!("proved default {default}: {e}"));
            // The cast proof concerns evaluation, not float-to-text style 3.
            // Ask directly for approximate values: that existing formatter
            // can itself throw for an otherwise valid stored float.
            if approximate {
                let rows = db
                    .conn
                    .query(&format!(
                        "SELECT COUNT(*) AS n FROM dbo.t{i} WHERE id=2 AND n=({default})"
                    ))
                    .await
                    .unwrap();
                assert_eq!(rows[0].try_get::<i32>("n").unwrap(), Some(1), "{default}");
                continue;
            }
            let query = read("2");
            let rows = db
                .conn
                .query(&query.sql)
                .await
                .unwrap_or_else(|e| panic!("default row with {default}: {e}; {}", query.sql));
            let (_, observed) = pbps_mssql::rows::decode(&name, &query, &rows[0]).unwrap();
            assert!(observed.at_default.contains("n"), "{default}");
        }
    }
    db.drop().await;
}

#[tokio::test]
#[ignore = "needs live SQL Server"]
async fn signed_defaults_are_compared_as_the_column_stores_them() {
    use pbps_model::{RowKey, RowScope};
    let mut db = TestDb::create("signed_cast_assignment").await;
    for (i, (ty, default, explicit)) in [
        ("varchar(10)", "-CAST('1' AS int)", "'abc'"),
        ("nvarchar(10)", "- /* c */ 1", "N'abc'"),
        ("char(10)", "+CAST('1' AS int)", "'abc'"),
        ("int", "-CAST('1.25' AS decimal(8,2))", "2"),
        ("decimal(8,1)", "-CAST('1.25' AS decimal(8,2))", "2"),
        ("varchar(10)", "NULL", "'abc'"),
    ]
    .into_iter()
    .enumerate()
    {
        let name = TableName::new("dbo", format!("t{i}"));
        db.conn.execute(&format!("CREATE TABLE dbo.t{i} (id int PRIMARY KEY, n {ty} DEFAULT ({default})); INSERT dbo.t{i}(id,n) VALUES(1,{explicit}),(3,NULL); INSERT dbo.t{i}(id) VALUES(2);")).await.unwrap();
        let mut table = Table::default();
        table
            .columns
            .insert("id".into(), Column::new("int".parse().unwrap()).not_null());
        let mut column = Column::new(ty.parse().unwrap());
        let defaults = db.conn.query(&format!("SELECT definition FROM sys.default_constraints WHERE parent_object_id=OBJECT_ID('dbo.t{i}')")).await.unwrap();
        column.value_source = pbps_model::ValueSource::Default(
            defaults[0]
                .try_get::<&str>("definition")
                .unwrap()
                .unwrap()
                .to_owned(),
        );
        table.columns.insert("n".into(), column);
        table.primary_key = Some(PrimaryKey {
            name: None,
            columns: vec!["id".into()],
            storage_parameters: Default::default(),
            filegroup: None,
        });
        for (key, at_default) in [("1", false), ("2", true), ("3", default == "NULL")] {
            let query = pbps_mssql::rows::query(
                &name,
                &table,
                &RowScope::Keys([RowKey::from(key)].into_iter().collect()),
            )
            .unwrap()
            .unwrap();
            let rows = db
                .conn
                .query(&query.sql)
                .await
                .unwrap_or_else(|e| panic!("{ty} default {default}, row {key}: {e}"));
            let (_, observed) = pbps_mssql::rows::decode(&name, &query, &rows[0]).unwrap();
            assert_eq!(
                observed.at_default.contains("n"),
                at_default,
                "{ty} {default} row {key}"
            );
            assert!(!observed.unknown.contains("n"));
        }
    }
    db.drop().await;
}

/// The read-back asks the question the write path asks. `emit::defaulted_cell`
/// holds a cell to its default as text under `COLLATE Latin1_General_BIN2` and
/// through the column's type; `rows::query` asked the same question with a
/// native `=` on the raw column, and a collation makes those two different
/// questions.
///
/// **On this engine it needs no unusual collation at all**, which is what makes
/// it worse here than on PostgreSQL, where the counterpart test has to
/// `CREATE COLLATION`: the server's *default* collation is case-insensitive,
/// and this suite's container runs on it. The first assertion measures that
/// rather than assuming it, so the test says why it is a test on a server
/// where the default ever changes.
///
/// What the old answer cost: the cell was marked at its default, so
/// `ObservedRow::as_seen_by` left it out of the read-back, the drift was not in
/// the observed state at all, and neither a connected plan nor `verify`
/// proposed to put the value back. A hand edit that changes only the case of a
/// defaulted cell was silently permanent.
#[tokio::test]
#[ignore = "needs live SQL Server"]
async fn a_cell_the_columns_collation_calls_equal_to_its_default_is_still_drift() {
    use pbps_model::{RowKey, RowScope, Value};
    let mut db = TestDb::create("ci_default").await;
    db.conn
        .execute(
            "CREATE TABLE dbo.status (code varchar(10) PRIMARY KEY, label varchar(20) DEFAULT \
             ('new')); INSERT dbo.status(code,label) VALUES('a','New'),('b','new');",
        )
        .await
        .unwrap();
    // The column's own comparison, which is the one the read-back used to
    // take. Measured here rather than assumed: it is true only because this
    // server's collation is case-insensitive.
    let native = db
        .conn
        .query(
            "SELECT CASE WHEN label = ('new') THEN 1 ELSE 0 END AS same, \
             CONVERT(nvarchar(200), SERVERPROPERTY('Collation')) AS collation \
             FROM dbo.status WHERE code = 'a'",
        )
        .await
        .unwrap();
    let collation = native[0]
        .try_get::<&str>("collation")
        .unwrap()
        .unwrap()
        .to_owned();
    assert_eq!(
        native[0].try_get::<i32>("same").unwrap().unwrap(),
        1,
        "this server's collation ({collation}) must call the two spellings equal, \
         or the test proves nothing"
    );

    let name = TableName::new("dbo", "status");
    let mut table = Table::default();
    table
        .columns
        .insert("code".into(), Column::new(ty("varchar(10)")).not_null());
    let mut label = Column::new(ty("varchar(20)"));
    // The engine's own rendering of the default, which is what `pull` writes.
    label.value_source = pbps_model::ValueSource::Default("('new')".into());
    table.columns.insert("label".into(), label);
    table.primary_key = Some(PrimaryKey {
        name: None,
        columns: vec!["code".into()],
        storage_parameters: Default::default(),
        filegroup: None,
    });

    for (key, at_default, stored) in [("a", false, "New"), ("b", true, "new")] {
        let query = pbps_mssql::rows::query(
            &name,
            &table,
            &RowScope::Keys([RowKey::from(key)].into_iter().collect()),
        )
        .unwrap()
        .unwrap();
        let rows = db.conn.query(&query.sql).await.unwrap();
        let (_, observed) = pbps_mssql::rows::decode(&name, &query, &rows[0]).unwrap();
        assert_eq!(
            observed.at_default.contains("label"),
            at_default,
            "row {key}"
        );
        assert!(!observed.unknown.contains("label"), "row {key}");
        assert_eq!(
            observed.cells.get("label"),
            Some(&Value::Text(stored.to_owned())),
            "row {key}"
        );
    }
    db.drop().await;
}

/// A `sql_variant` cell is the one where comparing rendered text alone would
/// hide a difference the engine keeps: the rendering writes the value and not
/// its base type. **Measured**, a variant holding `nvarchar` `N'1'` beside a
/// default of `int` `1` — the engine calls them different values and
/// `CONVERT(nvarchar(max), …)` calls them the same string.
///
/// The regression this pins is a wrong recording: read as at its default, the
/// cell leaves the read-back, and an application that replaced the number with
/// the string is drift no plan proposes to settle.
#[tokio::test]
#[ignore = "needs live SQL Server"]
async fn a_variant_that_renders_like_its_default_is_still_drift() {
    use pbps_model::{RowKey, RowScope};
    let mut db = TestDb::create("variant_default").await;
    db.conn
        .execute(
            "CREATE TABLE dbo.t (id int PRIMARY KEY, v sql_variant DEFAULT (1)); \
             INSERT dbo.t(id) VALUES(1); \
             INSERT dbo.t(id,v) VALUES(2, CONVERT(nvarchar(10), N'1'));",
        )
        .await
        .unwrap();
    // Both rows render the same text, and the engine calls only one of them
    // the default. Measured here rather than assumed.
    let rendered = db
        .conn
        .query(
            "SELECT CASE WHEN (SELECT CONVERT(nvarchar(max), v) FROM dbo.t WHERE id = 1) \
             = (SELECT CONVERT(nvarchar(max), v) FROM dbo.t WHERE id = 2) THEN 1 ELSE 0 END \
             AS same_text, \
             CASE WHEN (SELECT v FROM dbo.t WHERE id = 1) = (SELECT v FROM dbo.t WHERE id = 2) \
             THEN 1 ELSE 0 END AS same_value",
        )
        .await
        .unwrap();
    assert_eq!(rendered[0].try_get::<i32>("same_text").unwrap().unwrap(), 1);
    assert_eq!(
        rendered[0].try_get::<i32>("same_value").unwrap().unwrap(),
        0
    );

    let name = TableName::new("dbo", "t");
    let mut table = Table::default();
    table
        .columns
        .insert("id".into(), Column::new(ty("int")).not_null());
    let mut column = Column::new(ty("sql_variant"));
    column.value_source = pbps_model::ValueSource::Default("(1)".into());
    table.columns.insert("v".into(), column);
    table.primary_key = Some(PrimaryKey {
        name: None,
        columns: vec!["id".into()],
        storage_parameters: Default::default(),
        filegroup: None,
    });
    for (key, at_default) in [("1", true), ("2", false)] {
        let query = pbps_mssql::rows::query(
            &name,
            &table,
            &RowScope::Keys([RowKey::from(key)].into_iter().collect()),
        )
        .unwrap()
        .unwrap();
        let rows = db.conn.query(&query.sql).await.unwrap();
        let (_, observed) = pbps_mssql::rows::decode(&name, &query, &rows[0]).unwrap();
        assert_eq!(observed.at_default.contains("v"), at_default, "row {key}");
        assert!(!observed.unknown.contains("v"), "row {key}");
    }
    db.drop().await;
}

/// #530: a spatial cell whose SRID alone differs from its default is drift.
/// The well-known text both sides render drops the SRID, so the two rows below
/// read the same `ToString()`, and only the SRID conjunct tells them apart.
#[tokio::test]
#[ignore = "needs live SQL Server"]
async fn a_spatial_cell_whose_srid_alone_differs_from_its_default_is_still_drift() {
    use pbps_model::{RowKey, RowScope};
    // A default the reader compares is a literal (`confirms_default`), and a
    // spatial literal is text that converts with the type's default SRID:
    // 0 for `geometry`, 4326 for `geography`. The second row stores the same
    // point in another reference.
    for (base, other_srid) in [("geometry", 4326), ("geography", 4269)] {
        let mut db = TestDb::create(&format!("srid530_{base}")).await;
        let default = "('POINT (1 2)')".to_owned();
        db.conn
            .execute(&format!(
                "CREATE TABLE dbo.t (id int PRIMARY KEY, g {base} DEFAULT {default}); \
                 INSERT dbo.t(id) VALUES(1); \
                 INSERT dbo.t(id,g) VALUES(2, {base}::STGeomFromText('POINT (1 2)', {other_srid}));"
            ))
            .await
            .unwrap();
        // The premise, measured: the same text, two SRIDs.
        let rendered = db
            .conn
            .query(
                "SELECT CASE WHEN (SELECT g.ToString() FROM dbo.t WHERE id = 1) \
                 = (SELECT g.ToString() FROM dbo.t WHERE id = 2) THEN 1 ELSE 0 END AS same_text, \
                 CASE WHEN (SELECT g.STSrid FROM dbo.t WHERE id = 1) \
                 = (SELECT g.STSrid FROM dbo.t WHERE id = 2) THEN 1 ELSE 0 END AS same_srid",
            )
            .await
            .unwrap();
        assert_eq!(
            rendered[0].try_get::<i32>("same_text").unwrap().unwrap(),
            1,
            "{base}"
        );
        assert_eq!(
            rendered[0].try_get::<i32>("same_srid").unwrap().unwrap(),
            0,
            "{base}"
        );

        let name = TableName::new("dbo", "t");
        let mut table = Table::default();
        table
            .columns
            .insert("id".into(), Column::new(ty("int")).not_null());
        let mut column = Column::new(ty(base));
        column.value_source = pbps_model::ValueSource::Default(default.clone());
        table.columns.insert("g".into(), column);
        table.primary_key = Some(PrimaryKey {
            name: None,
            columns: vec!["id".into()],
            storage_parameters: Default::default(),
            filegroup: None,
        });
        for (key, at_default) in [("1", true), ("2", false)] {
            let query = pbps_mssql::rows::query(
                &name,
                &table,
                &RowScope::Keys([RowKey::from(key)].into_iter().collect()),
            )
            .unwrap()
            .unwrap();
            let rows = db.conn.query(&query.sql).await.unwrap();
            let (_, observed) = pbps_mssql::rows::decode(&name, &query, &rows[0]).unwrap();
            assert_eq!(
                observed.at_default.contains("g"),
                at_default,
                "{base} row {key}"
            );
            assert!(!observed.unknown.contains("g"), "{base} row {key}");
        }
        db.drop().await;
    }
}

/// The guard that asked "does this type have `=`?" outlived every native `=`
/// it guarded, and took six types with it: a cell of one was never asked about
/// its default, so it read back as one nobody can tell from its default and a
/// hand edit was drift no plan proposed to settle.
///
/// Every one of them renders as text, which is all the comparison needs. The
/// sweep that makes removing the guard safe is the other half: **measured**,
/// each of the six is `Msg 1919 … invalid for use as a key column in an index`
/// as a `PRIMARY KEY` and as a `UNIQUE`, so none can carry the native `=` this
/// dialect still writes on a key, and nothing can reference one either.
#[tokio::test]
#[ignore = "needs live SQL Server"]
async fn a_type_with_no_native_equality_is_read_back_against_its_default() {
    use pbps_model::{RowKey, RowScope};
    let mut db = TestDb::create("no_equality_default").await;
    for (i, (sql_ty, default, drifted)) in [
        ("xml", "('<a/>')", "'<b/>'"),
        ("text", "('new')", "'New'"),
        ("ntext", "(N'new')", "N'New'"),
        ("image", "(0x01)", "0x02"),
    ]
    .into_iter()
    .enumerate()
    {
        // None of the six may be a key column, so the key is a separate one.
        for (kind, statement) in [
            (
                "PRIMARY KEY",
                format!("CREATE TABLE dbo.k{i} (c {sql_ty} PRIMARY KEY)"),
            ),
            (
                "UNIQUE",
                format!("CREATE TABLE dbo.u{i} (c {sql_ty} UNIQUE)"),
            ),
        ] {
            let refused = db.conn.execute(&statement).await.expect_err(
                "a type with no comparison cannot be a key, which is what makes \
                 removing the guard safe",
            );
            assert!(
                refused.to_string().contains("1919")
                    || refused
                        .to_string()
                        .contains("invalid for use as a key column"),
                "{sql_ty} as {kind}: {refused}"
            );
        }

        db.conn
            .execute(&format!(
                "CREATE TABLE dbo.t{i} (id int PRIMARY KEY, n {sql_ty} DEFAULT {default}); \
                 INSERT dbo.t{i}(id) VALUES(1); \
                 INSERT dbo.t{i}(id,n) VALUES(2,{drifted});"
            ))
            .await
            .unwrap_or_else(|e| panic!("{sql_ty}: {e}"));
        let name = TableName::new("dbo", format!("t{i}"));
        let mut table = Table::default();
        table
            .columns
            .insert("id".into(), Column::new(ty("int")).not_null());
        let mut column = Column::new(ty(sql_ty));
        column.value_source = pbps_model::ValueSource::Default(default.to_owned());
        table.columns.insert("n".into(), column);
        table.primary_key = Some(PrimaryKey {
            name: None,
            columns: vec!["id".into()],
            storage_parameters: Default::default(),
            filegroup: None,
        });
        for (key, at_default) in [("1", true), ("2", false)] {
            let query = pbps_mssql::rows::query(
                &name,
                &table,
                &RowScope::Keys([RowKey::from(key)].into_iter().collect()),
            )
            .unwrap()
            .unwrap();
            let rows = db
                .conn
                .query(&query.sql)
                .await
                .unwrap_or_else(|e| panic!("{sql_ty} row {key}: {e}"));
            let (_, observed) = pbps_mssql::rows::decode(&name, &query, &rows[0]).unwrap();
            assert_eq!(
                observed.at_default.contains("n"),
                at_default,
                "{sql_ty} row {key}"
            );
            assert!(!observed.unknown.contains("n"), "{sql_ty} row {key}");
        }
    }
    db.drop().await;
}

#[tokio::test]
#[ignore = "needs live SQL Server"]
async fn an_unassignable_signed_default_is_unknown_not_null() {
    use pbps_model::{RowKey, RowScope};
    let mut db = TestDb::create("signed_target_safety").await;
    for (i, (ty, default, explicit, safe)) in [
        ("tinyint", "-CAST('255' AS tinyint)", "1", false),
        ("tinyint", "+CAST('255' AS tinyint)", "1", true),
        ("decimal(3,2)", "-CAST('9.995' AS decimal(5,3))", "1", false),
        ("decimal(3,2)", "-CAST('9.994' AS decimal(5,3))", "1", true),
        (
            "smallmoney",
            "+CAST('214748.3648' AS decimal(12,4))",
            "1",
            false,
        ),
        (
            "smallmoney",
            "-CAST('214748.3648' AS decimal(12,4))",
            "1",
            true,
        ),
        (
            "money",
            "+CAST('922337203685477.5808' AS decimal(20,4))",
            "1",
            false,
        ),
        ("nvarchar(1)", "-CAST('255' AS tinyint)", "N'a'", false),
        ("nchar(1)", "-CAST('255' AS tinyint)", "N'a'", false),
        // SQL Server emits '*' for the narrow non-Unicode conversion;
        // assignment and readback must agree rather than guess a width.
        ("varchar(1)", "-CAST('255' AS tinyint)", "'a'", true),
        ("char(1)", "-CAST('255' AS tinyint)", "'a'", true),
        ("nvarchar(4)", "-CAST('255' AS tinyint)", "N'a'", true),
        ("binary(1)", "-CAST('255' AS tinyint)", "0x02", true),
        ("varbinary(1)", "-CAST('255' AS tinyint)", "0x02", true),
        ("bit", "-CAST('255' AS tinyint)", "0", true),
        ("datetime", "-CAST('255' AS tinyint)", "'2026-01-01'", true),
        (
            "smalldatetime",
            "-CAST('255' AS tinyint)",
            "'2026-01-01'",
            false,
        ),
        ("sql_variant", "-CAST('255' AS tinyint)", "'abc'", true),
        ("real", "-CAST('1e39' AS float)", "1", false),
    ]
    .into_iter()
    .enumerate()
    {
        let name = TableName::new("dbo", format!("t{i}"));
        db.conn.execute(&format!("CREATE TABLE dbo.t{i} (id int PRIMARY KEY, n {ty} DEFAULT ({default})); INSERT dbo.t{i}(id,n) VALUES(1,{explicit}),(2,NULL);")).await.unwrap();
        let mut table = Table::default();
        table
            .columns
            .insert("id".into(), Column::new("int".parse().unwrap()).not_null());
        let mut column = Column::new(ty.parse().unwrap());
        let defaults = db.conn.query(&format!("SELECT definition FROM sys.default_constraints WHERE parent_object_id=OBJECT_ID('dbo.t{i}')")).await.unwrap();
        column.value_source = pbps_model::ValueSource::Default(
            defaults[0]
                .try_get::<&str>("definition")
                .unwrap()
                .unwrap()
                .to_owned(),
        );
        table.columns.insert("n".into(), column);
        table.primary_key = Some(PrimaryKey {
            name: None,
            columns: vec!["id".into()],
            storage_parameters: Default::default(),
            filegroup: None,
        });
        for key in ["1", "2"] {
            let query = pbps_mssql::rows::query(
                &name,
                &table,
                &RowScope::Keys([RowKey::from(key)].into_iter().collect()),
            )
            .unwrap()
            .unwrap();
            let rows = db
                .conn
                .query(&query.sql)
                .await
                .unwrap_or_else(|e| panic!("{ty} default {default}, row {key}: {e}"));
            let (_, observed) = pbps_mssql::rows::decode(&name, &query, &rows[0]).unwrap();
            assert!(!observed.at_default.contains("n"), "{ty} row {key}");
            assert_eq!(observed.unknown.contains("n"), !safe, "{ty} row {key}");
        }
        if safe {
            db.conn
                .execute(&format!("INSERT dbo.t{i}(id) VALUES(3);"))
                .await
                .unwrap();
            let query = pbps_mssql::rows::query(
                &name,
                &table,
                &RowScope::Keys([RowKey::from("3")].into_iter().collect()),
            )
            .unwrap()
            .unwrap();
            let rows = db.conn.query(&query.sql).await.unwrap();
            let (_, observed) = pbps_mssql::rows::decode(&name, &query, &rows[0]).unwrap();
            assert!(observed.at_default.contains("n"), "{ty}");
            assert!(!observed.unknown.contains("n"), "{ty}");
        }
    }
    db.drop().await;
}

#[tokio::test]
#[ignore = "needs live SQL Server"]
async fn signed_default_arrivals_compare_the_assigned_foreign_key() {
    use pbps_model::ColumnChange;
    use pbps_model::ConstraintChange;
    use pbps_model::RowChange;
    use pbps_model::{Cell, Change, ChangeSet, PlannedChange, RowKey, Value};
    let mut db = TestDb::create("signed_fk_assignment").await;
    for (i, (kind, default, old, next)) in [
        ("varchar(10)", "-CAST('01' AS int)", "-01", "-1"),
        ("nvarchar(10)", "-CAST('01' AS int)", "-01", "-1"),
        (
            "decimal(4,1)",
            "-CAST('1.25' AS decimal(4,2))",
            "-1.2",
            "-1.3",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let parent = TableName::new("dbo", format!("p{i}"));
        let child = TableName::new("dbo", format!("c{i}"));
        db.conn.execute(&format!("CREATE TABLE dbo.p{i}(k {kind} PRIMARY KEY); CREATE TABLE dbo.c{i}(id int PRIMARY KEY, k {kind} DEFAULT({default}) REFERENCES dbo.p{i}(k)); INSERT dbo.p{i} VALUES('{old}'),('{next}'); INSERT dbo.c{i} VALUES(1,'{old}');")).await.unwrap();
        let delete = |key: &str| {
            Change::Row(RowChange::DeleteRow {
                table: parent.clone(),
                key_column: "k".into(),
                key: RowKey::from(key),
                cause: pbps_model::change::DeleteCause::Undeclared,
                dropped: Default::default(),
                row: Default::default(),
                types: Default::default(),
                after_types: Default::default(),
                key_type: None,
            })
        };
        for legacy in [true, false] {
            let types = if legacy {
                Default::default()
            } else {
                [("k".into(), kind.parse().unwrap())].into_iter().collect()
            };
            let update = Change::Row(RowChange::UpdateRow {
                table: child.clone(),
                key_column: "id".into(),
                key: RowKey::from("1"),
                columns: [(
                    "k".into(),
                    (
                        Cell::Value(Value::Text(old.into())),
                        Cell::Default(default.into()),
                    ),
                )]
                .into_iter()
                .collect(),
                unchanged: Default::default(),
                types,
                after_types: Default::default(),
                key_type: None,
            });
            for (deleted, count) in [(old, 0), (next, 1)] {
                let cs = ChangeSet {
                    changes: vec![
                        PlannedChange::new(update.clone()),
                        PlannedChange::new(delete(deleted)),
                    ],
                };
                let probes = Mssql.fixture_preflight(&cs).probes;
                assert_eq!(probes.len(), 1);
                let rows = db.conn.query(&probes[0].sql).await.unwrap();
                assert_eq!(
                    rows[0].try_get_at::<i32>(0).unwrap(),
                    Some(count),
                    "update {kind} legacy={legacy}, delete {deleted}"
                );
            }
        }
        // The engine actually stores the distinct target key and accepts
        // the delete which the old raw numeric comparison refused.
        db.conn.execute(&format!("BEGIN TRANSACTION; UPDATE dbo.c{i} SET k=DEFAULT; DELETE dbo.p{i} WHERE k='{old}'; ROLLBACK;")).await.unwrap();
        db.conn.execute(&format!("DELETE dbo.c{i};")).await.unwrap();
        for legacy in [true, false] {
            let types = if legacy {
                Default::default()
            } else {
                [("k".into(), kind.parse().unwrap())].into_iter().collect()
            };
            let insert = Change::Row(RowChange::InsertRow {
                table: child.clone(),
                key_column: "id".into(),
                key: RowKey::from("1"),
                identity_key: false,
                row: Default::default(),
                defaults: [("k".into(), default.to_owned())].into_iter().collect(),
                types,
            });
            for (deleted, count) in [(old, 0), (next, 1)] {
                let cs = ChangeSet {
                    changes: vec![
                        PlannedChange::new(insert.clone()),
                        PlannedChange::new(delete(deleted)),
                    ],
                };
                let probes = Mssql.fixture_preflight(&cs).probes;
                assert_eq!(probes.len(), 1);
                let rows = db.conn.query(&probes[0].sql).await.unwrap();
                assert_eq!(
                    rows[0].try_get_at::<i32>(0).unwrap(),
                    Some(count),
                    "insert {kind} legacy={legacy}, delete {deleted}"
                );
            }
        }
        db.conn.execute(&format!("BEGIN TRANSACTION; INSERT dbo.c{i}(id) VALUES(1); DELETE dbo.p{i} WHERE k='{old}'; ROLLBACK;")).await.unwrap();
        // Backfill uses the same assignment before a new FK is probed.
        db.conn
            .execute(&format!(
                "CREATE TABLE dbo.b{i}(id int PRIMARY KEY); INSERT dbo.b{i} VALUES(1);"
            ))
            .await
            .unwrap();
        for (expression, count) in [(default, 0), ("-CAST('99' AS int)", 1)] {
            let mut column = Column::new(kind.parse().unwrap()).not_null();
            column.value_source = pbps_model::ValueSource::Default(expression.into());
            let cs = ChangeSet {
                changes: vec![
                    PlannedChange::new(Change::Column(ColumnChange::AddColumn {
                        uid: "c_aaaaaa".parse().unwrap(),
                        table: TableName::new("dbo", format!("b{i}")),
                        name: "k".into(),
                        column: Box::new(column),
                    })),
                    PlannedChange::new(Change::Constraint(ConstraintChange::AddForeignKey {
                        table: TableName::new("dbo", format!("b{i}")),
                        name: format!("fk_b{i}").into(),
                        constraint: Box::new(ForeignKey {
                            columns: vec!["k".into()],
                            references_table: parent.clone(),
                            references_columns: vec!["k".into()],
                            on_delete: ReferentialAction::NoAction,
                            on_update: ReferentialAction::NoAction,
                        }),
                    })),
                ],
            };
            let probes = Mssql.fixture_preflight(&cs).probes;
            let probe = probes
                .iter()
                .find(|p| p.sql.contains("NOT EXISTS"))
                .unwrap();
            let rows = db.conn.query(&probe.sql).await.unwrap();
            assert_eq!(
                rows[0].try_get_at::<i32>(0).unwrap(),
                Some(count),
                "backfill {kind} {expression}"
            );
        }
    }
    db.drop().await;
}

/// How long to wait before trying `CREATE DATABASE` again after `error` on
/// attempt `attempt`, or `None` to give up and report it (#1055).
///
/// `CREATE DATABASE` copies `model` under an exclusive lock on it, and this
/// binary's cases run in parallel against one server, so two creates at the
/// same moment collide: "Could not obtain exclusive lock on database 'model'.
/// Retry the operation later." The server's own advice is to retry, so this
/// does, and only for that code: any other failure, or 1807 past the bound,
/// is the test's to report.
fn model_lock_retry(error: &pbps_db::DbError, attempt: u64) -> Option<std::time::Duration> {
    const ATTEMPTS: u64 = 10;
    (error.server_error_code().as_deref() == Some("1807") && attempt < ATTEMPTS)
        .then(|| std::time::Duration::from_millis(200 * attempt))
}

/// `CREATE DATABASE`, retried past `model` lock contention (#1055).
async fn create_database(conn: &mut Conn, sql: &str) -> Result<(), pbps_db::DbError> {
    let mut attempt = 1;
    loop {
        match conn.execute(sql).await {
            Ok(_) => return Ok(()),
            Err(e) => match model_lock_retry(&e, attempt) {
                // A blocking sleep: the runtime here is the test's own, and
                // nothing else on it has to run while this one waits.
                Some(wait) => std::thread::sleep(wait),
                None => return Err(e),
            },
        }
        attempt += 1;
    }
}

/// `CREATE DATABASE` on `server` whose files carry a per-call suffix. Two
/// LocalDB instances of one Windows user share their default directories, so
/// the same database name on target and scratch would otherwise collide on
/// one `.mdf` (5170, measured on the Windows job). The database name, and
/// every option it inherits from model, are unchanged.
async fn create_database_apart(server: &str, name: &str) {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let files = format!(
        "{name}_{}",
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    );
    let sql = format!(
        "DECLARE @d nvarchar(4000) = CONVERT(nvarchar(4000), SERVERPROPERTY('InstanceDefaultDataPath')), \
         @l nvarchar(4000) = CONVERT(nvarchar(4000), SERVERPROPERTY('InstanceDefaultLogPath')); \
         DECLARE @s nvarchar(max) = N'CREATE DATABASE [{name}] ON (NAME = N''{name}'', \
         FILENAME = N''' + @d + N'{files}.mdf'') LOG ON (NAME = N''{name}_log'', \
         FILENAME = N''' + @l + N'{files}_log.ldf'');'; EXEC (@s);"
    );
    let mut conn = connect_live(server).await.unwrap();
    create_database(&mut conn, &sql).await.unwrap();
}

/// #1055: only Msg 1807 is retried, and only a bounded number of times;
/// every other failure is reported on the first attempt.
#[test]
fn only_model_lock_contention_is_retried_and_only_so_often() {
    let driver = |code: &str| pbps_db::DbError::Driver {
        diagnostic: None,
        message: "server text".into(),
        code: Some(code.into()),
    };
    let contention = driver("1807");
    assert!(model_lock_retry(&contention, 1).is_some());
    assert!(model_lock_retry(&contention, 9).is_some());
    assert!(model_lock_retry(&contention, 10).is_none(), "the bound");
    assert!(
        model_lock_retry(&driver("1801"), 1).is_none(),
        "database already exists"
    );
    assert!(
        model_lock_retry(&pbps_db::DbError::Refused("own".into()), 1).is_none(),
        "no server code"
    );
    assert!(
        model_lock_retry(&contention.context("guidance"), 1).is_some(),
        "the code is read through a context"
    );
}

/// Keeps a test's `SET SINGLE_USER WITH ROLLBACK IMMEDIATE` apart from the
/// estimate matrix tests' long batches (#669).
///
/// Every recorded Msg 596 killed an estimate matrix session in the middle of
/// its batch, within milliseconds of another test in this binary taking its
/// own database single-user. The session held no lock on that database, and
/// nothing in the matrix reads another database. The cause inside the engine
/// is not established, so the two are kept from overlapping. A teardown that
/// takes a database single-user holds this shared. The matrix batches hold it
/// exclusively, which also runs the two of them one after the other.
pub(crate) static SINGLE_USER_GATE: tokio::sync::RwLock<()> = tokio::sync::RwLock::const_new(());

fn test_database_name(tag: &str) -> String {
    use std::sync::atomic::{AtomicUsize, Ordering};

    // The pid separates test processes; the counter also separates callers
    // that accidentally share a tag, including collated and ordinary fixtures.
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let next = NEXT.fetch_add(1, Ordering::Relaxed);
    format!("pbps_test_{tag}_{}_{next}", std::process::id())
}

#[test]
fn reused_database_tags_stay_unique_within_and_between_threads() {
    assert_ne!(
        test_database_name("shared2327"),
        test_database_name("shared2327")
    );
    let names = std::thread::scope(|scope| {
        let first = scope.spawn(|| test_database_name("shared2327"));
        let second = scope.spawn(|| test_database_name("shared2327"));
        (first.join().unwrap(), second.join().unwrap())
    });
    assert_ne!(names.0, names.1);
}

/// A throwaway database that removes itself.
struct TestDb {
    name: String,
    conn: Conn,
}

impl TestDb {
    async fn create(tag: &str) -> TestDb {
        let name = test_database_name(tag);
        let mut conn = connect_live(&conn_str()).await.expect("connect");
        create_database(&mut conn, &format!("CREATE DATABASE [{name}];"))
            .await
            .expect("create database");
        conn.execute(&format!("USE [{name}];")).await.expect("use");
        TestDb { name, conn }
    }

    /// The same, with a default collation of the test's choosing (#1175).
    /// Set it at creation: a later ALTER needs exclusive database access even
    /// before the fixture has any objects (#2253).
    async fn create_collated(tag: &str, collation: &str) -> TestDb {
        let name = test_database_name(tag);
        let mut conn = connect_live(&conn_str()).await.expect("connect");
        create_database(
            &mut conn,
            &format!("CREATE DATABASE [{name}] COLLATE {collation};"),
        )
        .await
        .expect("create database");
        conn.execute(&format!("USE [{name}];")).await.expect("use");
        TestDb { name, conn }
    }

    async fn drop(mut self) {
        let _gate = SINGLE_USER_GATE.read().await;
        // Failure to clean up must not obscure the test's own verdict; the
        // container is throwaway anyway.
        let _ = self
            .conn
            .execute(&format!(
                "USE master; ALTER DATABASE [{0}] SET SINGLE_USER WITH ROLLBACK IMMEDIATE; DROP DATABASE [{0}];",
                self.name
            ))
            .await;
    }
}

/// Metadata binding follows the scratch database's catalog collation, not a
/// COLLATE on expression data. The advisory cannot know that collation.
#[tokio::test]
#[ignore = "needs live SQL Server"]
async fn insensitive_catalog_names_bind_computed_columns_before_checks_are_refused() {
    for (collation, expected_code) in [
        ("Latin1_General_100_CI_AI", "1764"),
        ("Latin1_General_100_CI_AS", "207"),
    ] {
        let mut db = TestDb::create_collated("computed_note2163", collation).await;
        let observations = async {
            let mut schema = Schema::default();
            let mut codes = Vec::new();
            for (index, (column, reference)) in [("café", "cafe"), ("cafe", "café")]
                .into_iter()
                .enumerate()
            {
                let table_name = format!("t{index}");
                db.conn
                    .execute(&format!(
                        "CREATE TABLE dbo.{table_name} (a int, [{column}] AS (a + 1));"
                    ))
                    .await?;
                let result = db.conn.execute(&format!(
                    "ALTER TABLE dbo.{table_name} ADD CONSTRAINT ck{index} CHECK ([{reference}] > 0);"
                )).await;
                codes.push(result.map_err(|error| (error.server_error_code(), error.to_string())));
                let mut table = Table::default();
                table.columns.insert("a".into(), Column::new("int".parse().unwrap()));
                table.computed.insert(column.into(), pbps_model::ComputedColumn {
                    expression: "a + 1".into(), persisted: false, not_null: false,
                });
                table.checks.insert(format!("ck{index}").into(), pbps_model::CheckConstraint {
                    expression: format!("[{reference}] > 0"),
                });
                schema.tables.insert(TableName::new("dbo", table_name), table);
            }
            // An unrelated ASCII column and a literal containing the computed
            // name do not read it, even on the insensitive catalog.
            db.conn.execute("ALTER TABLE dbo.t0 ADD CONSTRAINT ck_other CHECK (a > 0 AND N'cafe' <> N'café');").await?;
            if expected_code == "1764" {
                db.conn.execute("CREATE TABLE dbo.persisted (a int, [café] AS (a + 1) PERSISTED, CONSTRAINT ck_p CHECK (cafe > 0));").await?;
            }
            Ok::<_, pbps_db::DbError>((codes, Mssql.declaration_notes(&schema)))
        }.await;
        db.drop().await;
        let (codes, notes) = observations.expect("measure catalog binding");
        for result in codes {
            let (code, message) = result.expect_err("the engine must refuse this check");
            assert_eq!(
                code.as_deref(),
                Some(expected_code),
                "{collation}: {message}"
            );
        }
        assert_eq!(notes.len(), 2, "{collation}: {notes:?}");
        assert!(
            notes
                .iter()
                .all(|note| note.contains("1764") && note.contains("persisted: true"))
        );
    }
}

/// Drops a server login once the server has finished with its last session.
///
/// A client that drops its connection returns before the server tears the
/// session down, so an immediate `DROP LOGIN` can be refused with 15434 ("the
/// user is currently logged in") although the login is about to be free
/// (#2006). The refusal is retried, and only that code is: any other error is
/// the caller's to see at once. The code is matched, never the localized text.
/// The login's sessions are waited out rather than `KILL`ed, which would
/// reach a session this test did not close. The wait is bounded, so a session
/// that is really held still surfaces as the 15434 it is.
async fn drop_login_when_idle(conn: &mut Conn, login: &str) -> Result<(), pbps_db::DbError> {
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        match conn.execute(&format!("DROP LOGIN [{login}];")).await {
            Err(error)
                if error.server_error_code().as_deref() == Some("15434")
                    && tokio::time::Instant::now() < deadline =>
            {
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            }
            other => {
                other?;
                break;
            }
        }
    }
    let rows = conn
        .query(&format!("SELECT SUSER_ID(N'{login}') AS login_id;"))
        .await?;
    assert_eq!(rows.len(), 1, "verify removal of {login}");
    assert_eq!(
        rows[0].try_get::<i32>("login_id").unwrap(),
        None,
        "leaked login {login}"
    );
    Ok(())
}

/// Emits and executes every change of a plan, in plan order.
async fn apply(conn: &mut Conn, cs: &pbps_model::ChangeSet) {
    for p in &cs.changes {
        for stmt in Mssql.fixture_emit(&p.change, p.strategy).expect("emit") {
            conn.execute(&stmt.sql)
                .await
                .unwrap_or_else(|e| panic!("the engine rejected:\n{}\n{e}", stmt.sql));
        }
    }
}

/// The same, in one transaction the way `apply` runs a plan: the engine's
/// refusal comes back with the statement, and nothing before it stays.
async fn try_apply(conn: &mut Conn, cs: &pbps_model::ChangeSet) -> Result<(), String> {
    conn.begin(&Mssql.transaction_framing(&pbps_model::SessionZone::utc()))
        .await
        .expect("begin");
    for p in &cs.changes {
        for stmt in Mssql.fixture_emit(&p.change, p.strategy).expect("emit") {
            if let Err(e) = conn.execute(&stmt.sql).await {
                conn.rollback(&Mssql.transaction_framing(&pbps_model::SessionZone::utc()))
                    .await
                    .expect("rollback");
                return Err(format!("{}\n{e}", stmt.sql));
            }
        }
    }
    conn.commit(&Mssql.transaction_framing(&pbps_model::SessionZone::utc()))
        .await
        .expect("commit");
    Ok(())
}

/// The declared side normalized the way introspection reports it, so the two
/// can be compared with `==`.
fn normalized(schema: &Schema) -> Schema {
    let mut s = schema.clone();
    for table in s.tables.values_mut() {
        for col in table.columns.values_mut() {
            col.ty = Mssql.normalize_type(&col.ty).expect("normalize");
        }
    }
    s
}

fn ty(s: &str) -> ColumnType {
    s.parse().unwrap()
}

fn ctx() -> pbps_diff::Context {
    pbps_diff::Context {
        operator: "live-test".into(),
        today: "2026-08-31".into(),
    }
}

fn mint_ids(schema: &Schema, base: &IdsFile, intents: &[Intent]) -> IdsFile {
    pbps_diff::resolve(schema, base, intents, &ctx())
        .expect("resolve")
        .ids
}

fn plan(
    base_schema: &Schema,
    base_ids: &IdsFile,
    declared: &Schema,
    declared_ids: &IdsFile,
) -> pbps_model::ChangeSet {
    pbps_diff::diff(
        pbps_diff::Side {
            schema: base_schema,
            ids: base_ids,
        },
        pbps_diff::Side {
            schema: declared,
            ids: declared_ids,
        },
        &Mssql,
        &pbps_model::Hints::default(),
    )
    .expect("diff")
    .changes()
    .clone()
}

/// A schema using every construct the model can express.
fn rich_schema() -> Schema {
    let mut region = Table::default();
    region
        .columns
        .insert("region_id".into(), Column::new(ty("int")).not_null());
    region
        .columns
        .insert("name".into(), Column::new(ty("nvarchar(100)")).not_null());
    region.primary_key = Some(PrimaryKey {
        name: Some("pk_region".into()),
        columns: vec!["region_id".into()],
        storage_parameters: Default::default(),
        filegroup: None,
    });

    let mut customer = Table::default();
    let mut id = Column::new(ty("bigint")).not_null();
    id.value_source = pbps_model::ValueSource::Identity(Identity {
        seed: 1,
        increment: 1,
        options: Default::default(),
    });
    customer.columns.insert("id".into(), id);
    customer
        .columns
        .insert("email".into(), Column::new(ty("nvarchar(255)")));
    let mut status = Column::new(ty("tinyint")).not_null();
    status.value_source = pbps_model::ValueSource::Default("0".into());
    customer.columns.insert("status".into(), status);
    let mut amount = Column::new(ty("decimal(18,2)")).not_null();
    amount.value_source = pbps_model::ValueSource::Default("0.00".into());
    customer.columns.insert("amount".into(), amount);
    customer
        .columns
        .insert("notes".into(), Column::new(ty("nvarchar(max)")));
    customer.columns.insert(
        "created_at".into(),
        Column::new(ty("datetime2(3)")).not_null(),
    );
    customer
        .columns
        .insert("region_id".into(), Column::new(ty("int")));
    customer.primary_key = Some(PrimaryKey {
        name: Some("pk_customer".into()),
        columns: vec!["id".into()],
        storage_parameters: Default::default(),
        filegroup: None,
    });
    customer.unique.insert(
        "uq_customer_email".into(),
        UniqueConstraint {
            columns: vec!["email".into()],
            storage_parameters: Default::default(),
            filegroup: None,
        },
    );
    customer.foreign_keys.insert(
        "fk_customer_region".into(),
        ForeignKey {
            columns: vec!["region_id".into()],
            references_table: TableName::new("dbo", "region"),
            references_columns: vec!["region_id".into()],
            on_delete: ReferentialAction::SetNull,
            on_update: ReferentialAction::NoAction,
        },
    );
    customer.checks.insert(
        "ck_customer_amount".into(),
        pbps_model::CheckConstraint {
            // Stored spelling; see the module docs.
            expression: "[amount]>=(0)".into(),
        },
    );
    customer.indexes.insert(
        "ix_customer_region".into(),
        Index {
            columns: vec![
                IndexColumn {
                    key: pbps_model::IndexKey::Column("region_id".into()),
                    descending: false,
                    opclass: None,
                    collation: None,
                    opclass_parameters: Default::default(),
                },
                IndexColumn {
                    key: pbps_model::IndexKey::Column("created_at".into()),
                    descending: true,
                    opclass: None,
                    collation: None,
                    opclass_parameters: Default::default(),
                },
            ],
            include: vec!["status".into()],
            unique: false,
            filter: Some("[region_id] IS NOT NULL".into()),
            method: Default::default(),
            storage_parameters: Default::default(),
            filegroup: None,
        },
    );

    let mut schema = Schema::default();
    schema
        .tables
        .insert(TableName::new("dbo", "region"), region);
    schema
        .tables
        .insert(TableName::new("dbo", "customer"), customer);
    schema
}

/// SPEC §11.5 invariant 2: declarations -> bootstrap into an empty database ->
/// introspect -> equals the declared state. "The declarations are the database."
#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn bootstrap_then_introspect_returns_the_declared_schema() {
    let declared = rich_schema();
    let ids = mint_ids(&declared, &IdsFile::default(), &[]);
    let cs = plan(&Schema::default(), &IdsFile::default(), &declared, &ids);

    let mut db = TestDb::create("bootstrap").await;
    apply(&mut db.conn, &cs).await;

    let pulled = pbps_mssql::catalog::introspect(&mut db.conn)
        .await
        .expect("introspect");
    db.drop().await;

    assert!(pulled.warnings.is_empty(), "{:?}", pulled.warnings);
    assert_eq!(pulled.onboarding_notices.len(), 1);
    assert!(pulled.onboarding_notices[0].starts_with("source database default collation `"));
    assert!(pulled.limitations.is_empty());
    assert_eq!(pulled.schema, normalized(&declared));
}

/// The catalog keeps each dotted part as the engine spells it in every place
/// a table or column is named again: key and index members, and both ends of
/// a foreign key (#485). The pull regression in `flow.rs` asserts only the
/// identity refusal (DECISIONS 444), which the table and column inventory
/// alone still trigger; these fields are asserted here, before identity, as
/// the structured values themselves.
#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn dotted_names_survive_introspection_in_keys_indexes_and_foreign_keys() {
    use pbps_model::TableName;

    // The last row is the ordinary-name negative: the same shape, no dots, so
    // a spelling mangled for every name (not only a dotted one) fails too.
    for (tag, schema, table, column) in [
        ("dotschema", "schema.dot", "parent", "id"),
        ("dottable", "dbo", "table.dot", "id"),
        ("dotcolumn", "dbo", "parent", "column.dot"),
        ("nodot", "dbo", "parent", "id"),
    ] {
        let mut db = TestDb::create(tag).await;
        if schema != "dbo" {
            db.conn
                .execute(&format!("CREATE SCHEMA [{schema}];"))
                .await
                .expect("schema");
        }
        db.conn
            .execute(&format!(
                "CREATE TABLE [{schema}].[{table}] ([{column}] int NOT NULL, other int NOT NULL, \
                 CONSTRAINT pk_parent PRIMARY KEY ([{column}]));
                 CREATE INDEX ix_parent ON [{schema}].[{table}] ([{column}]) INCLUDE (other);
                 CREATE INDEX ix_include ON [{schema}].[{table}] (other) INCLUDE ([{column}]);
                 CREATE TABLE dbo.child ([{column}] int, \
                 CONSTRAINT fk_parent FOREIGN KEY ([{column}]) \
                 REFERENCES [{schema}].[{table}] ([{column}]));"
            ))
            .await
            .expect("tables");

        let pulled = pbps_mssql::catalog::introspect(&mut db.conn)
            .await
            .expect("introspect");
        db.drop().await;

        let parent_name = TableName::new(schema, table);
        let parent = pulled.schema.tables.get(&parent_name).unwrap_or_else(|| {
            panic!(
                "{tag}: `{parent_name}` in {:?}",
                pulled.schema.tables.keys(),
                parent_name = parent_name.shown()
            )
        });
        assert_eq!(
            parent.primary_key.as_ref().map(|pk| pk.columns.clone()),
            Some(vec![pbps_model::ColumnName::from(column)]),
            "{tag}: primary-key members"
        );
        let ix = &parent.indexes["ix_parent"];
        assert_eq!(
            ix.columns.iter().map(|c| c.key.text()).collect::<Vec<_>>(),
            [column],
            "{tag}: index key members"
        );
        assert_eq!(
            ix.include,
            [pbps_model::ColumnName::from("other")],
            "{tag}: included columns"
        );
        assert_eq!(
            parent.indexes["ix_include"].include,
            [pbps_model::ColumnName::from(column)],
            "{tag}: an included dotted column"
        );

        let child = &pulled.schema.tables[&TableName::new("dbo", "child")];
        let fk = &child.foreign_keys["fk_parent"];
        assert_eq!(
            fk.columns,
            [pbps_model::ColumnName::from(column)],
            "{tag}: referencing columns"
        );
        // Compared part by part, not as a joined string: `schema.dot`.`parent`
        // and `schema`.`dot.parent` join to the same text.
        assert_eq!(
            fk.references_table.schema, schema,
            "{tag}: referenced schema"
        );
        assert_eq!(fk.references_table.name, table, "{tag}: referenced table");
        assert_eq!(
            fk.references_columns,
            [pbps_model::ColumnName::from(column)],
            "{tag}: referenced columns"
        );
    }
}

/// SPEC §11.5 invariant 3, the most important one: a database in state A,
/// apply `plan(A -> B)`, introspect, equals B. The migration includes a column
/// rename, a widening, a tightened nullability with a new default, a dropped
/// column and a new index — the moves a real MR makes.
#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn applying_a_planned_migration_converges_on_the_target() {
    let a = rich_schema();
    let ids_a = mint_ids(&a, &IdsFile::default(), &[]);
    let bootstrap = plan(&Schema::default(), &IdsFile::default(), &a, &ids_a);

    let mut db = TestDb::create("converge").await;
    apply(&mut db.conn, &bootstrap).await;
    let state_a = pbps_mssql::catalog::introspect(&mut db.conn)
        .await
        .expect("introspect A");
    assert_eq!(
        state_a.schema,
        normalized(&a),
        "precondition: A bootstrapped"
    );

    // B: rename email -> contact_email, widen amount, drop notes, add a column
    // and an index, drop the old index.
    let mut b = a.clone();
    {
        let customer = b
            .tables
            .get_mut(&TableName::new("dbo", "customer"))
            .unwrap();
        let email = customer.columns.shift_remove("email").unwrap();
        customer.columns.insert("contact_email".into(), email);
        customer.unique.insert(
            "uq_customer_email".into(),
            UniqueConstraint {
                columns: vec!["contact_email".into()],
                storage_parameters: Default::default(),
                filegroup: None,
            },
        );
        customer.columns["amount"].ty = ty("decimal(19,4)");
        customer.columns.shift_remove("notes");
        customer
            .columns
            .insert("loyalty".into(), Column::new(ty("int")));
        customer.indexes.remove("ix_customer_region");
        customer.indexes.insert(
            "ix_customer_loyalty".into(),
            Index {
                columns: vec![IndexColumn {
                    key: pbps_model::IndexKey::Column("loyalty".into()),
                    descending: false,
                    opclass: None,
                    collation: None,
                    opclass_parameters: Default::default(),
                }],
                include: vec![],
                unique: false,
                filter: None,
                method: Default::default(),
                storage_parameters: Default::default(),
                filegroup: None,
            },
        );
    }
    let intents = [
        Intent::RenameColumn {
            table: TableName::new("dbo", "customer"),
            from: "email".into(),
            to: "contact_email".into(),
        },
        Intent::DropColumn {
            column: TableName::new("dbo", "customer").column("notes"),
            reason: "merged into the CRM".parse().unwrap(),
        },
    ];
    let ids_b = mint_ids(&b, &ids_a, &intents);

    // The plan is computed against the *introspected* A, exactly as Phase 3's
    // `plan --db` will do it — not against the declared A.
    let migration = plan(&state_a.schema, &ids_a, &b, &ids_b);
    assert!(
        migration.changes.iter().any(|p| matches!(
            p.change,
            pbps_model::Change::Column(pbps_model::ColumnChange::RenameColumn { .. })
        )),
        "the rename must plan as a rename, not a drop + add: {migration:?}"
    );

    apply(&mut db.conn, &migration).await;
    let state_b = pbps_mssql::catalog::introspect(&mut db.conn)
        .await
        .expect("introspect B");
    db.drop().await;

    assert!(state_b.warnings.is_empty(), "{:?}", state_b.warnings);
    assert_eq!(state_b.onboarding_notices.len(), 1);
    assert!(state_b.onboarding_notices[0].starts_with("source database default collation `"));
    assert!(state_b.limitations.is_empty());
    assert_eq!(state_b.schema, normalized(&b));

    // And having converged, the next plan must be empty — the fixpoint check.
    // The intents are the declarations' `renamed_from` annotations by now,
    // already recorded: as annotations they are absorbed. Handed over again as
    // current decisions they would be reported as renaming nothing (#973).
    let ids_b2 = pbps_diff::resolve_with_annotations(&b, &ids_b, &intents, intents.len(), &ctx())
        .expect("resolve")
        .ids;
    let again = plan(&state_b.schema, &ids_b2, &b, &ids_b2);
    assert!(
        again.is_empty(),
        "the plan after convergence must be empty: {again:?}"
    );
}

/// What the model cannot express comes back as warnings, never silently — on
/// tables created by hand the way a legacy database would have them.
#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn pull_warns_about_what_it_cannot_express() {
    let mut db = TestDb::create("warns").await;
    db.conn
        .execute(
            "CREATE TABLE dbo.legacy (
                 id int NOT NULL CONSTRAINT pk_legacy PRIMARY KEY,
                 price money NOT NULL,
                 qty int NOT NULL,
                 total AS (price * qty),
                 doc xml NULL,
                 code varchar(20) COLLATE Latin1_General_BIN2 NULL
             );",
        )
        .await
        .expect("create legacy");
    db.conn
        .execute(
            "CREATE TABLE dbo.plain (id int NOT NULL);
             CREATE CLUSTERED INDEX cx_plain ON dbo.plain (id);",
        )
        .await
        .expect("create plain");

    let pulled = pbps_mssql::catalog::introspect(&mut db.conn)
        .await
        .expect("introspect");
    db.drop().await;

    let legacy = &pulled.schema.tables[&TableName::new("dbo", "legacy")];
    assert!(legacy.columns.contains_key("doc"), "xml is expressible");
    // Expressible since #1174, in its own section and never as a column.
    assert!(
        !legacy.columns.contains_key("total") && legacy.computed.contains_key("total"),
        "the computed column must be held as one, not misdeclared"
    );
    assert!(
        !pulled.warnings.iter().any(|w| w.contains("total")),
        "{:?}",
        pulled.warnings
    );
    // Since #1178 a clustered rowstore index is declared as the table's
    // layout rather than warned about.
    assert_eq!(
        pulled.schema.tables[&TableName::new("dbo", "plain")].clustered,
        Some(pbps_model::Clustered::Index("cx_plain".into()))
    );
    assert!(
        !pulled.warnings.iter().any(|w| w.contains("cx_plain")),
        "{:?}",
        pulled.warnings
    );
    // Since #1175 a column pulled off a real server with an explicit COLLATE
    // is declared with it, rather than reported as #94 had it.
    assert_eq!(
        legacy.columns["code"]
            .collation
            .as_ref()
            .map(|c| c.as_str()),
        Some("Latin1_General_BIN2")
    );
    assert!(
        !pulled
            .warnings
            .iter()
            .any(|w| w.contains("Latin1_General_BIN2")),
        "{:?}",
        pulled.warnings
    );
}

#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn pull_reports_the_source_default_once_when_character_columns_exist() {
    for collation in ["Latin1_General_CI_AS", "Latin1_General_CS_AS"] {
        let mut db = TestDb::create_collated("default_collation", collation).await;
        db.conn
            .execute("CREATE TABLE dbo.numeric_only (amount int NULL);")
            .await
            .expect("create numeric control under the chosen default");
        let numeric = pbps_mssql::catalog::introspect(&mut db.conn)
            .await
            .expect("introspect numeric control");
        assert!(numeric.warnings.is_empty(), "{:?}", numeric.warnings);
        assert!(numeric.limitations.is_empty());
        assert!(numeric.onboarding_notices.is_empty());

        db.conn
            .execute(&format!(
                "CREATE TABLE dbo.characters (
                     inherited varchar(20) NULL,
                     explicit_default nvarchar(20) COLLATE {collation} NULL
                 );"
            ))
            .await
            .expect("create inherited and explicit matching collations");
        let rows = db.conn
            .query("SELECT collation_name FROM sys.columns WHERE object_id = OBJECT_ID('dbo.characters')")
            .await
            .expect("measure stored column collations");
        assert_eq!(rows.len(), 2);
        for row in rows {
            assert_eq!(
                row.try_get::<&str>("collation_name").unwrap(),
                Some(collation)
            );
        }
        let pulled = pbps_mssql::catalog::introspect(&mut db.conn)
            .await
            .expect("introspect matching character columns");
        db.drop().await;
        assert!(pulled.warnings.is_empty(), "{:?}", pulled.warnings);
        assert_eq!(pulled.onboarding_notices.len(), 1);
        assert!(
            pulled.onboarding_notices[0]
                .contains(&format!("source database default collation `{collation}`"))
        );
        assert!(pulled.limitations.is_empty(), "{:?}", pulled.limitations);
        assert_eq!(
            pulled.schema.tables[&TableName::new("dbo", "characters")]
                .columns
                .len(),
            2
        );
    }
}

/// #1438: a column the reader leaves out took nothing with it, so a key,
/// index, check or foreign key over it was declared and the pulled table then
/// failed validation. Measured here with an alias-typed column, which every
/// reader that can see the table also sees as one; the check's columns are the
/// engine's resolution, so `[m]` is the column and a literal `'m'` is not.
#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn an_object_over_a_left_out_column_is_left_out_with_it() {
    let mut db = TestDb::create("left_out1438").await;
    // Its own batch: a batch is compiled before any of it runs.
    db.conn
        .execute("CREATE TYPE dbo.money_t FROM decimal(10, 2) NULL;")
        .await
        .expect("create an alias type");
    db.conn
        .execute(
            "CREATE TABLE dbo.ch (id int NOT NULL PRIMARY KEY, a int NOT NULL, m decimal(10, 2) NULL, CONSTRAINT uq_ch_m UNIQUE (m));
             CREATE TABLE dbo.t (
                 id int NOT NULL CONSTRAINT pk_t PRIMARY KEY,
                 a int NOT NULL,
                 m dbo.money_t,
                 CONSTRAINT uq_t_a_m UNIQUE (a, m),
                 CONSTRAINT ck_m CHECK ([m] > 0),
                 CONSTRAINT ck_a CHECK (a <> LEN('m')),
                 CONSTRAINT fk_t_ch FOREIGN KEY (m) REFERENCES dbo.ch (m)
             );
             CREATE INDEX ix_a_with_m ON dbo.t (a) INCLUDE (m);
             CREATE INDEX ix_a ON dbo.t (a);
             CREATE TABLE dbo.u (
                 id int NOT NULL CONSTRAINT pk_u PRIMARY KEY NONCLUSTERED,
                 v dbo.money_t,
                 CONSTRAINT uq_u_v UNIQUE CLUSTERED (v)
             );
             ALTER TABLE dbo.ch ADD CONSTRAINT fk_ch_t FOREIGN KEY (a, m) REFERENCES dbo.t (a, m);",
        )
        .await
        .expect("create objects over an alias-typed column");
    let pulled = pbps_mssql::catalog::introspect(&mut db.conn)
        .await
        .expect("introspect objects over a left-out column");
    db.drop().await;

    let table = |name: &str| &pulled.schema.tables[&TableName::new("dbo", name)];
    for name in ["t", "u", "ch"] {
        let errors = pbps_mssql::validate::table(&TableName::new("dbo", name), table(name));
        assert!(errors.is_empty(), "{name}: {errors:?}");
    }
    let t = table("t");
    assert_eq!(
        t.columns.keys().cloned().collect::<Vec<_>>(),
        [
            pbps_model::ColumnName::from("id"),
            pbps_model::ColumnName::from("a")
        ]
    );
    assert_eq!(
        t.primary_key.as_ref().unwrap().columns,
        [pbps_model::ColumnName::from("id")]
    );
    assert!(t.unique.is_empty(), "{:?}", t.unique);
    assert_eq!(
        t.indexes
            .keys()
            .map(pbps_model::ObjectLocalName::raw)
            .collect::<Vec<_>>(),
        ["ix_a"]
    );
    assert_eq!(
        t.checks
            .keys()
            .map(pbps_model::ObjectLocalName::raw)
            .collect::<Vec<_>>(),
        ["ck_a"]
    );
    assert!(t.foreign_keys.is_empty(), "{:?}", t.foreign_keys);
    let u = table("u");
    assert!(u.primary_key.is_none() && u.unique.is_empty(), "{u:?}");
    assert!(table("ch").foreign_keys.is_empty());
    for (on, detail) in [
        (
            "t",
            "index `ix_a_with_m` is over column `m`, which was left out",
        ),
        (
            "t",
            "unique constraint `uq_t_a_m` is over column `m`, which was left out",
        ),
        (
            "t",
            "check constraint `ck_m` is over column `m`, which was left out",
        ),
        (
            "t",
            "foreign key `fk_t_ch` is over column `m`, which was left out",
        ),
        (
            "u",
            "unique constraint `uq_u_v` is over column `v`, which was left out",
        ),
        (
            "u",
            "primary key `pk_u` is nonclustered beside the clustered index `uq_u_v`",
        ),
        (
            "ch",
            "foreign key `fk_ch_t` references key `uq_t_a_m` of dbo.t",
        ),
    ] {
        assert!(
            pulled.limitations.iter().any(|l| {
                l.target.object_name() == TableName::new("dbo", on) && l.detail.contains(detail)
            }),
            "{detail}: {:?}",
            pulled.limitations
        );
    }
}

/// #2147, #2148: a computed column reading a left-out column, and a filtered
/// index whose filter alone reads one, go with it, and an index over that
/// computed column goes in turn. Laid out so a computed column's `column_id`
/// equals a filtered index's `index_id` (4): the engine's resolution reports
/// both readers under that one id, and only the stored definitions tell
/// which column each reads. The negative cases: the computed column and the
/// filtered index over the kept column stay.
#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn a_computed_column_or_filter_reading_a_left_out_column_goes_with_it() {
    let mut db = TestDb::create("left_out2147").await;
    db.conn
        .execute("CREATE TYPE dbo.money_t FROM decimal(10, 2) NULL;")
        .await
        .expect("create an alias type");
    db.conn
        .execute(
            "CREATE TABLE dbo.t (
                 id int NOT NULL CONSTRAINT pk_t PRIMARY KEY,
                 a int NULL,
                 m dbo.money_t,
                 c AS (m * 2),
                 e AS (a + 1)
             );
             CREATE INDEX ix_c ON dbo.t (c);
             CREATE INDEX ix_f ON dbo.t (a) WHERE m IS NOT NULL;
             CREATE INDEX ix_g ON dbo.t (a) WHERE a IS NOT NULL;",
        )
        .await
        .expect("create readers of an alias-typed column");
    let ids = db
        .conn
        .query(
            "SELECT (SELECT column_id FROM sys.columns
                      WHERE object_id = OBJECT_ID(N'dbo.t') AND name = N'c') AS c,
                    (SELECT index_id FROM sys.indexes
                      WHERE object_id = OBJECT_ID(N'dbo.t') AND name = N'ix_g') AS g;",
        )
        .await
        .expect("read the ids");
    let c: i32 = ids[0].try_get("c").unwrap().unwrap();
    let g: i32 = ids[0].try_get("g").unwrap().unwrap();
    assert_eq!((c, g), (4, 4), "the layout shares an id");
    let pulled = pbps_mssql::catalog::introspect(&mut db.conn)
        .await
        .expect("introspect readers of a left-out column");
    db.drop().await;

    let name = TableName::new("dbo", "t");
    let t = &pulled.schema.tables[&name];
    let errors = pbps_mssql::validate::table(&name, t);
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(
        t.columns.keys().cloned().collect::<Vec<_>>(),
        [
            pbps_model::ColumnName::from("id"),
            pbps_model::ColumnName::from("a")
        ]
    );
    assert_eq!(
        t.computed.keys().cloned().collect::<Vec<_>>(),
        [pbps_model::ColumnName::from("e")]
    );
    assert_eq!(
        t.indexes
            .keys()
            .map(pbps_model::ObjectLocalName::raw)
            .collect::<Vec<_>>(),
        ["ix_g"]
    );
    for detail in [
        "t.c: the computed column reads column `m`, which was left out",
        "index `ix_c` is over column `c`, which was left out",
        "index `ix_f` is over column `m`, which was left out",
    ] {
        assert!(
            pulled.limitations.iter().any(|l| l.detail.contains(detail)),
            "{detail}: {:?}",
            pulled.limitations
        );
    }
}

#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn omitted_character_columns_do_not_request_a_bootstrap_collation() {
    let mut db = TestDb::create("omitted_collation434").await;
    db.conn
        .execute(
            "CREATE TABLE dbo.numeric_only (amount int NULL);
             CREATE TABLE dbo.versioned (
                 id int NOT NULL PRIMARY KEY,
                 code varchar(20) NULL,
                 valid_from datetime2 GENERATED ALWAYS AS ROW START NOT NULL,
                 valid_to datetime2 GENERATED ALWAYS AS ROW END NOT NULL,
                 PERIOD FOR SYSTEM_TIME (valid_from, valid_to)
             ) WITH (SYSTEM_VERSIONING = ON (HISTORY_TABLE = dbo.versioned_history));
             -- A history layout of its own leaves the pair out (#1176).
             CREATE INDEX ix_extra ON dbo.versioned_history (id);",
        )
        .await
        .expect("create character columns only in omitted temporal/history tables");
    let rows = db.conn
        .query("SELECT t.temporal_type FROM sys.tables t JOIN sys.columns c ON c.object_id = t.object_id WHERE c.collation_name IS NOT NULL ORDER BY t.temporal_type;")
        .await
        .expect("measure both collated temporal inventories");
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].try_get::<u8>("temporal_type").unwrap(), Some(1));
    assert_eq!(rows[1].try_get::<u8>("temporal_type").unwrap(), Some(2));
    let temporal = pbps_mssql::catalog::introspect(&mut db.conn)
        .await
        .expect("introspect omitted temporal character columns");

    db.conn
        .execute("CREATE TYPE dbo.code_type FROM varchar(20) NULL;")
        .await
        .expect("create character alias type");
    db.conn
        .execute("ALTER TABLE dbo.numeric_only ADD alias_code dbo.code_type NULL;")
        .await
        .expect("add an omitted character column to a retained numeric table");
    let rows = db.conn
        .query("SELECT c.name FROM sys.columns c WHERE c.object_id = OBJECT_ID('dbo.numeric_only') AND c.collation_name IS NOT NULL;")
        .await
        .expect("measure the alias column's collation");
    assert_eq!(rows.len(), 1);
    let omitted = pbps_mssql::catalog::introspect(&mut db.conn)
        .await
        .expect("introspect omitted character columns on a retained table");

    // A character computed column is held since #1174, and is computed under
    // the database default wherever it is bootstrapped: it asks.
    db.conn
        .execute("ALTER TABLE dbo.numeric_only ADD computed_code AS CONVERT(varchar(20), amount);")
        .await
        .expect("add a held character computed column");
    let computed = pbps_mssql::catalog::introspect(&mut db.conn)
        .await
        .expect("introspect the held computed character column");

    db.conn
        .execute("ALTER TABLE dbo.numeric_only ADD declared_code varchar(20) NULL;")
        .await
        .expect("add an expressible character column");
    let declared = pbps_mssql::catalog::introspect(&mut db.conn)
        .await
        .expect("introspect the retained character control");
    db.drop().await;

    let numeric_name = TableName::new("dbo", "numeric_only");
    for pulled in [&temporal, &omitted, &computed, &declared] {
        assert_eq!(pulled.schema.tables.len(), 1);
        assert!(pulled.schema.tables.contains_key(&numeric_name));
        for name in ["versioned", "versioned_history"] {
            assert!(pulled.limitations.iter().any(|limitation| {
                limitation.target.object_name() == TableName::new("dbo", name)
                    && limitation.detail.contains("history table")
            }));
        }
        assert_eq!(pulled.warnings.len(), pulled.limitations.len());
    }
    assert!(
        temporal.onboarding_notices.is_empty(),
        "{:?}",
        temporal.onboarding_notices
    );
    assert!(
        omitted.onboarding_notices.is_empty(),
        "{:?}",
        omitted.onboarding_notices
    );
    assert_eq!(omitted.schema.tables[&numeric_name].columns.len(), 1);
    assert!(
        omitted.schema.tables[&numeric_name]
            .columns
            .contains_key("amount")
    );
    assert!(
        computed.schema.tables[&numeric_name]
            .computed
            .contains_key("computed_code")
    );
    assert_eq!(computed.onboarding_notices.len(), 1);
    assert_eq!(computed.limitations, omitted.limitations);
    assert!(omitted.limitations.iter().any(|limitation| {
        limitation.target.object_name() == numeric_name
            && limitation.detail.contains("alias_code")
            && limitation.detail.contains("user-defined type")
    }));
    assert_eq!(declared.limitations, omitted.limitations);
    assert_eq!(declared.onboarding_notices.len(), 1);
    assert!(declared.onboarding_notices[0].starts_with("source database default collation `"));
    assert!(
        declared.schema.tables[&numeric_name]
            .columns
            .contains_key("declared_code")
    );
}

#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn non_schema_bound_functions_defer_missing_table_resolution() {
    let mut db = TestDb::create("deferred_functions").await;
    for definition in [
        "CREATE FUNCTION dbo.fn_deferred() RETURNS int
         AS BEGIN RETURN (SELECT MAX(id) FROM dbo.absent_table); END;",
        "CREATE FUNCTION dbo.tf_deferred() RETURNS @rows TABLE (id int)
         AS BEGIN INSERT @rows SELECT id FROM dbo.absent_table; RETURN; END;",
    ] {
        db.conn
            .execute(definition)
            .await
            .expect("non-schema-bound FN and TF defer an absent table");
    }
    for definition in [
        "CREATE FUNCTION dbo.fn_bound() RETURNS int WITH SCHEMABINDING
         AS BEGIN RETURN (SELECT MAX(id) FROM dbo.absent_table); END;",
        "CREATE FUNCTION dbo.tf_bound() RETURNS @rows TABLE (id int)
         WITH SCHEMABINDING AS BEGIN
         INSERT @rows SELECT id FROM dbo.absent_table; RETURN; END;",
    ] {
        assert!(
            db.conn.execute(definition).await.is_err(),
            "schema binding must require the missing table: {definition}"
        );
    }
    let objects = db
        .conn
        .query(
            "SELECT o.name, RTRIM(o.type), m.is_schema_bound
             FROM sys.objects o JOIN sys.sql_modules m ON m.object_id = o.object_id
             WHERE o.name IN ('fn_deferred', 'tf_deferred', 'fn_bound', 'tf_bound')
             ORDER BY o.name;",
        )
        .await
        .expect("read actual function catalog objects");
    assert_eq!(objects.len(), 2);
    for (row, (name, kind)) in objects
        .iter()
        .zip([("fn_deferred", "FN"), ("tf_deferred", "TF")])
    {
        assert_eq!(row.try_get_at::<&str>(0).unwrap(), Some(name));
        assert_eq!(row.try_get_at::<&str>(1).unwrap(), Some(kind));
        assert_eq!(row.try_get_at::<bool>(2).unwrap(), Some(false));
    }
    let absent: i32 = db
        .conn
        .query("SELECT CASE WHEN OBJECT_ID(N'dbo.absent_table') IS NULL THEN 1 ELSE 0 END;")
        .await
        .unwrap()[0]
        .try_get_at(0)
        .unwrap()
        .unwrap();
    assert_eq!(absent, 1, "the fixture never creates the referenced table");
    let pulled = pbps_mssql::catalog::introspect(&mut db.conn)
        .await
        .expect("introspect functions with deferred references");
    db.drop().await;
    assert_eq!(pulled.schema.modules.len(), 2);
    for name in ["dbo.fn_deferred", "dbo.tf_deferred"] {
        assert!(pulled.schema.modules.contains_key(&name.parse().unwrap()));
    }
}

/// #1185: a ledger table (SQL Server 2022 and later) was read as an ordinary
/// one, with its hidden GENERATED ALWAYS columns as writable `bigint`s, and
/// its history table, its ledger view and every dropped ledger table the
/// engine retains were declared beside it. Bootstrap then created plain
/// tables, and an append-only table accepted updates.
#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn ledger_tables_their_history_and_their_views_are_not_pulled() {
    let mut db = TestDb::create("ledger1185").await;
    for statement in [
        "CREATE TABLE dbo.acct (id int NOT NULL CONSTRAINT pk_acct PRIMARY KEY, bal int NULL)
             WITH (SYSTEM_VERSIONING = ON, LEDGER = ON);",
        "CREATE TABLE dbo.audit_log (id int NOT NULL, msg nvarchar(100) NULL)
             WITH (LEDGER = ON (APPEND_ONLY = ON));",
        "CREATE TABLE dbo.gone (id int NOT NULL) WITH (LEDGER = ON (APPEND_ONLY = ON));",
        "DROP TABLE dbo.gone;",
        "CREATE TABLE dbo.plain (
             id int NOT NULL CONSTRAINT pk_plain PRIMARY KEY,
             v int NULL,
             acct_id int NULL CONSTRAINT fk_plain_acct REFERENCES dbo.acct (id)
         );",
        "CREATE VIEW dbo.v_acct AS SELECT id, bal FROM dbo.acct;",
    ] {
        db.conn.execute(statement).await.expect(statement);
    }
    // The engine names the history table, the dropped table and the dropped
    // ledger view by object id and GUID; read those names rather than guess.
    let names: Vec<String> = db
        .conn
        .query(
            "SELECT name FROM sys.tables WHERE ledger_type = 1 OR is_dropped_ledger_table = 1
             UNION ALL SELECT name FROM sys.views WHERE is_dropped_ledger_view = 1
             ORDER BY name;",
        )
        .await
        .expect("read the engine-named ledger objects")
        .iter()
        .map(|row| row.try_get::<&str>("name").unwrap().unwrap().to_owned())
        .collect();
    let pulled = pbps_mssql::catalog::introspect(&mut db.conn)
        .await
        .expect("introspect ledger catalog");
    db.drop().await;

    let [dropped_table, dropped_view, history] = names.as_slice() else {
        panic!("expected one dropped table, one dropped view and one history table: {names:?}");
    };
    assert!(dropped_table.starts_with("MSSQL_DroppedLedgerTable_gone_"));
    assert!(dropped_view.starts_with("MSSQL_DroppedLedgerView_gone_"));
    assert!(history.starts_with("MSSQL_LedgerHistoryFor_"));

    // The ordinary control table is still pulled, without its key into the
    // ledger table.
    assert_eq!(
        pulled.schema.tables.keys().collect::<Vec<_>>(),
        [&TableName::new("dbo", "plain")]
    );
    let plain = &pulled.schema.tables[&TableName::new("dbo", "plain")];
    assert_eq!(plain.columns.len(), 3);
    assert!(plain.foreign_keys.is_empty());
    for (name, kind) in [
        ("acct", "an updatable ledger table"),
        ("audit_log", "an append-only ledger table"),
        (history.as_str(), "a ledger history table"),
        (dropped_table.as_str(), "a dropped ledger table"),
    ] {
        assert!(
            pulled.limitations.iter().any(|l| {
                l.target.object_name() == TableName::new("dbo", name) && l.detail.contains(kind)
            }),
            "{name}: {:?}",
            pulled.limitations
        );
    }
    assert!(pulled.limitations.iter().any(|l| {
        l.target.object_name() == TableName::new("dbo", "plain")
            && l.detail.contains("fk_plain_acct")
            && l.detail.contains("ledger table dbo.acct")
    }));
    assert_eq!(pulled.limitations.len(), 5, "{:?}", pulled.limitations);

    // No ledger view and no view over a ledger table is declared; each is
    // inventoried for what it is.
    assert!(
        pulled.schema.modules.is_empty(),
        "{:?}",
        pulled.schema.modules
    );
    for view in ["acct_Ledger", "audit_log_Ledger", dropped_view.as_str()] {
        assert!(
            pulled.unmanaged_modules.iter().any(|module| {
                module.target.object_name() == TableName::new("dbo", view)
                    && module.why.contains("ledger view")
            }),
            "{view}: {:?}",
            pulled.unmanaged_modules
        );
    }
    assert!(pulled.unmanaged_modules.iter().any(|module| {
        module.target.object_name() == TableName::new("dbo", "v_acct")
            && module.why.contains("create-time-bound dependency")
    }));
    assert_eq!(
        pulled.unmanaged_modules.len(),
        4,
        "{:?}",
        pulled.unmanaged_modules
    );
}

/// #1199: a foreign key the engine bound to a standalone unique index that
/// pull leaves out was still declared, so bootstrap created it against no
/// candidate key and the engine refused it. Since #1178 a clustered unique
/// index is declared, so a foreign key into one is kept.
#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn a_foreign_key_into_a_left_out_unique_index_is_left_out_too() {
    let mut db = TestDb::create("fkindex1199").await;
    db.conn
        .execute(
            "CREATE TABLE dbo.p (id int NOT NULL, code int NOT NULL);
             CREATE UNIQUE CLUSTERED INDEX ux_p_code ON dbo.p (code);
             CREATE TABLE dbo.q (code int NOT NULL);
             CREATE UNIQUE INDEX ux_q_code ON dbo.q (code) WITH (IGNORE_DUP_KEY = ON);
             CREATE TABLE dbo.r (code int NOT NULL);
             CREATE UNIQUE INDEX ux_r_code ON dbo.r (code);
             CREATE TABLE dbo.ch (
                 p_code int NULL CONSTRAINT fk_ch_p REFERENCES dbo.p (code),
                 q_code int NULL CONSTRAINT fk_ch_q REFERENCES dbo.q (code),
                 r_code int NULL CONSTRAINT fk_ch_r REFERENCES dbo.r (code)
             );",
        )
        .await
        .expect("create tables with foreign keys into unique indexes");
    let pulled = pbps_mssql::catalog::introspect(&mut db.conn)
        .await
        .expect("introspect");
    db.drop().await;

    let ch = &pulled.schema.tables[&TableName::new("dbo", "ch")].foreign_keys;
    assert_eq!(
        ch.keys()
            .map(pbps_model::ObjectLocalName::raw)
            .collect::<Vec<_>>(),
        ["fk_ch_p", "fk_ch_r"]
    );
    assert_eq!(
        pulled.schema.tables[&TableName::new("dbo", "p")].clustered,
        Some(Clustered::Index("ux_p_code".into()))
    );
    assert!(
        pulled.limitations.iter().any(|l| {
            l.target.object_name() == TableName::new("dbo", "ch")
                && l.detail
                    .contains("foreign key `fk_ch_q` references unique index `ux_q_code` of dbo.q")
        }),
        "fk_ch_q: {:?}",
        pulled.limitations
    );
    assert!(
        pulled.schema.tables[&TableName::new("dbo", "r")]
            .indexes
            .contains_key("ux_r_code")
    );
    assert_eq!(pulled.limitations.len(), 2, "{:?}", pulled.limitations);
}

/// `sys.indexes.type` of every index on `table`, by name (`None` for the
/// heap row): the physical layout, read from the catalog itself rather than
/// through the reader under test.
async fn index_types(conn: &mut Conn, table: &str) -> std::collections::BTreeMap<String, u8> {
    conn.query_with(
        "SELECT ISNULL(name, N'(heap)') AS name, type FROM sys.indexes \
         WHERE object_id = OBJECT_ID(@P1)",
        &[table.into()],
    )
    .await
    .expect("read sys.indexes")
    .iter()
    .map(|row| {
        (
            row.try_get::<&str>("name").unwrap().unwrap().to_owned(),
            row.try_get::<u8>("type").unwrap().unwrap(),
        )
    })
    .collect()
}

/// A system-versioned table and its history are read as one table and
/// rebuilt in an empty database from the declaration alone, with versioning
/// on, its retention, and the history layout the engine builds; a row
/// updated on the rebuild lands in its history (#1176). A pair whose history
/// has a layout of its own, and anything bound to a history, stay out by
/// name.
/// The connected temporal capability check's two catalog reads, which a
/// server with retention never needs for a plan, run here against one (#1502):
/// the probe answers yes, and the versioned tables are the current tables
/// alone, not their histories or a table with a period only. A 2016 server,
/// which would answer no, is not in the live matrix.
#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn the_temporal_capability_reads_answer_on_a_server_with_retention() {
    let mut db = TestDb::create("temporal1502").await;
    for statement in [
        "CREATE TABLE dbo.versioned (
             id int NOT NULL CONSTRAINT pk_versioned PRIMARY KEY,
             vf datetime2 GENERATED ALWAYS AS ROW START NOT NULL,
             vt datetime2 GENERATED ALWAYS AS ROW END NOT NULL,
             PERIOD FOR SYSTEM_TIME (vf, vt)
         ) WITH (SYSTEM_VERSIONING = ON (HISTORY_TABLE = dbo.versioned_history));",
        "CREATE TABLE dbo.period_only (
             id int NOT NULL CONSTRAINT pk_period_only PRIMARY KEY,
             vf datetime2 GENERATED ALWAYS AS ROW START NOT NULL,
             vt datetime2 GENERATED ALWAYS AS ROW END NOT NULL,
             PERIOD FOR SYSTEM_TIME (vf, vt)
         );",
        "CREATE TABLE dbo.plain (id int NOT NULL);",
    ] {
        db.conn.execute(statement).await.expect(statement);
    }
    let has = pbps_mssql::temporal::has_history_retention(&mut db.conn)
        .await
        .expect("probe");
    let versioned = pbps_mssql::temporal::system_versioned_tables(&mut db.conn)
        .await
        .expect("read the versioned tables");
    db.drop().await;
    assert!(has, "17.0 keeps a finite retention");
    assert_eq!(
        versioned,
        std::collections::BTreeSet::from([TableName::new("dbo", "versioned")])
    );
}

#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn system_versioned_tables_round_trip_through_an_empty_database() {
    let mut db = TestDb::create("temporal1176").await;
    for statement in [
        "CREATE SCHEMA hist;",
        "CREATE TABLE dbo.parent (id int NOT NULL CONSTRAINT pk_parent PRIMARY KEY);",
        "CREATE TABLE dbo.named (
             id int NOT NULL CONSTRAINT pk_named PRIMARY KEY,
             v nvarchar(20) NULL,
             -- A key the plan creates beside the table (#1501 review).
             parent_id int NULL CONSTRAINT fk_named_parent REFERENCES dbo.parent (id),
             vf datetime2 GENERATED ALWAYS AS ROW START
                 CONSTRAINT df_named_vf DEFAULT SYSUTCDATETIME() NOT NULL,
             vt datetime2 GENERATED ALWAYS AS ROW END NOT NULL,
             PERIOD FOR SYSTEM_TIME (vf, vt)
         ) WITH (SYSTEM_VERSIONING = ON (HISTORY_TABLE = hist.named_history,
                                         HISTORY_RETENTION_PERIOD = 6 MONTHS));",
        "CREATE TABLE dbo.anon (
             id int NOT NULL CONSTRAINT pk_anon PRIMARY KEY,
             vf datetime2(3) GENERATED ALWAYS AS ROW START HIDDEN NOT NULL,
             vt datetime2(3) GENERATED ALWAYS AS ROW END HIDDEN NOT NULL,
             PERIOD FOR SYSTEM_TIME (vf, vt)
         ) WITH (SYSTEM_VERSIONING = ON);",
        "CREATE TABLE dbo.period_only (
             id int NOT NULL CONSTRAINT pk_period_only PRIMARY KEY,
             vf datetime2 GENERATED ALWAYS AS ROW START NOT NULL,
             vt datetime2 GENERATED ALWAYS AS ROW END NOT NULL,
             PERIOD FOR SYSTEM_TIME (vf, vt)
         );",
        // Two pairs whose history is not the engine's own layout.
        "CREATE TABLE dbo.indexed (
             id int NOT NULL CONSTRAINT pk_indexed PRIMARY KEY,
             vf datetime2 GENERATED ALWAYS AS ROW START NOT NULL,
             vt datetime2 GENERATED ALWAYS AS ROW END NOT NULL,
             PERIOD FOR SYSTEM_TIME (vf, vt)
         ) WITH (SYSTEM_VERSIONING = ON (HISTORY_TABLE = dbo.indexed_history));",
        "CREATE INDEX ix_extra ON dbo.indexed_history (id);",
        "CREATE TABLE dbo.heap_history (id int NOT NULL, vf datetime2 NOT NULL,
                                        vt datetime2 NOT NULL);",
        "CREATE TABLE dbo.heaped (
             id int NOT NULL CONSTRAINT pk_heaped PRIMARY KEY,
             vf datetime2 GENERATED ALWAYS AS ROW START NOT NULL,
             vt datetime2 GENERATED ALWAYS AS ROW END NOT NULL,
             PERIOD FOR SYSTEM_TIME (vf, vt)
         ) WITH (SYSTEM_VERSIONING = ON (HISTORY_TABLE = dbo.heap_history));",
        "CREATE VIEW dbo.v_named AS SELECT id, v FROM dbo.named;",
        "CREATE VIEW dbo.v_named_history AS SELECT id, v FROM hist.named_history;",
    ] {
        db.conn.execute(statement).await.expect(statement);
    }
    let engine_named: String = db
        .conn
        .query("SELECT OBJECT_NAME(history_table_id) AS h FROM sys.tables WHERE name = 'anon';")
        .await
        .expect("read the engine-named history")[0]
        .try_get::<&str>("h")
        .unwrap()
        .unwrap()
        .to_owned();
    assert!(
        engine_named.starts_with("MSSQL_TemporalHistoryFor_"),
        "{engine_named}"
    );
    let pulled = pbps_mssql::catalog::introspect(&mut db.conn)
        .await
        .expect("introspect temporal tables");
    db.drop().await;

    let table = |name: &str| &pulled.schema.tables[&TableName::new("dbo", name)];
    let st = |name: &str| table(name).system_time.clone().expect(name);
    assert_eq!(
        st("named"),
        pbps_model::SystemTime {
            start: "vf".into(),
            end: "vt".into(),
            hidden: false,
            versioning: Some(pbps_model::SystemVersioning {
                history: TableName::new("hist", "named_history"),
                retention: Some("6 months".parse().unwrap()),
            }),
        }
    );
    assert!(matches!(
        table("named").columns["vf"].value_source,
        pbps_model::ValueSource::Default(_)
    ));
    assert!(!table("named").columns["vf"].nullable);
    assert!(st("anon").hidden);
    assert_eq!(
        st("anon").versioning.map(|v| (v.history, v.retention)),
        Some((TableName::new("dbo", &engine_named), None))
    );
    assert!(
        pulled
            .onboarding_notices
            .iter()
            .any(|n| n.contains(&engine_named) && n.contains("explicitly")),
        "{:?}",
        pulled.onboarding_notices
    );
    assert_eq!(st("period_only").versioning, None);
    // A history is never a table of its own.
    for history in [
        TableName::new("hist", "named_history"),
        TableName::new("dbo", &engine_named),
    ] {
        assert!(
            !pulled.schema.tables.contains_key(&history),
            "{history}",
            history = history.shown()
        );
    }
    // A history of its own layout keeps its pair out, both named.
    for (name, says) in [
        ("indexed", "has an index other than `ix_indexed_history`"),
        ("indexed_history", "the history table of dbo.indexed"),
        ("heaped", "has no clustered index"),
        ("heap_history", "the history table of dbo.heaped"),
    ] {
        assert!(
            !pulled
                .schema
                .tables
                .contains_key(&TableName::new("dbo", name))
        );
        assert!(
            pulled.limitations.iter().any(|l| {
                l.target.object_name() == TableName::new("dbo", name) && l.detail.contains(says)
            }),
            "{name}: {:?}",
            pulled.limitations
        );
    }
    assert_eq!(pulled.limitations.len(), 4, "{:?}", pulled.limitations);
    // A view of the table is the table's; a view of its history is not.
    let views: Vec<String> = pulled
        .schema
        .modules
        .keys()
        .map(|id| id.raw().to_string())
        .collect();
    assert_eq!(views, ["dbo.v_named"]);
    assert!(
        pulled.unmanaged_modules.iter().any(|m| {
            m.target.object_name() == TableName::new("dbo", "v_named_history")
                && m.why.contains("temporal")
        }),
        "{:?}",
        pulled.unmanaged_modules
    );

    // Rebuilt in an empty database from the declaration alone.
    let mut schema = pulled.schema.clone();
    schema.modules.clear();
    let ids = mint_ids(&schema, &IdsFile::default(), &[]);
    let bootstrap = plan(&Schema::default(), &IdsFile::default(), &schema, &ids);
    let mut target = TestDb::create("temporal1176_target").await;
    // pbps creates no schema: the history's is the operator's, like a
    // table's, and `doctor` asks for it.
    target
        .conn
        .execute("CREATE SCHEMA hist;")
        .await
        .expect("create the history's schema");
    try_apply(&mut target.conn, &bootstrap)
        .await
        .unwrap_or_else(|e| panic!("bootstrap refused: {e}"));
    let again = pbps_mssql::catalog::introspect(&mut target.conn)
        .await
        .expect("introspect the rebuild");
    let replan = plan(&again.schema, &ids, &schema, &ids);
    // The engine's own reading of the rebuild, not only the reader's.
    let catalog: Vec<(String, u8, String, i32, String)> = target
        .conn
        .query(
            "SELECT t.name, t.temporal_type, ISNULL(OBJECT_SCHEMA_NAME(t.history_table_id) + '.'
                    + OBJECT_NAME(t.history_table_id), N'-') AS h,
                    ISNULL(t.history_retention_period, 0) AS rp,
                    ISNULL((SELECT TOP 1 i.name FROM sys.indexes i
                             WHERE i.object_id = t.history_table_id), N'-') AS ix
               FROM sys.tables t WHERE t.temporal_type <> 1 ORDER BY t.name;",
        )
        .await
        .expect("read the rebuilt pairs")
        .iter()
        .map(|row| {
            (
                row.try_get::<&str>("name").unwrap().unwrap().to_owned(),
                row.try_get::<u8>("temporal_type").unwrap().unwrap(),
                row.try_get::<&str>("h").unwrap().unwrap().to_owned(),
                row.try_get::<i32>("rp").unwrap().unwrap(),
                row.try_get::<&str>("ix").unwrap().unwrap().to_owned(),
            )
        })
        .collect();
    // A replaced row lands in the history, under the engine's period.
    for statement in [
        "INSERT INTO dbo.named (id, v) VALUES (1, N'one');",
        "UPDATE dbo.named SET v = N'uno' WHERE id = 1;",
    ] {
        target.conn.execute(statement).await.expect(statement);
    }
    // Counted in the history itself: an insert and an update within one
    // tick of the clock leave a history row of zero length, which `FOR
    // SYSTEM_TIME ALL` does not return.
    let versions = target
        .conn
        .query(
            "SELECT (SELECT COUNT(*) FROM hist.named_history WHERE v = N'one') AS kept,
                    (SELECT COUNT(*) FROM dbo.named WHERE v = N'uno') AS now;",
        )
        .await
        .expect("read the versions");
    let counts = (
        versions[0].try_get::<i32>("kept").unwrap().unwrap(),
        versions[0].try_get::<i32>("now").unwrap().unwrap(),
    );
    target.drop().await;

    assert!(again.limitations.is_empty(), "{:?}", again.limitations);
    assert_eq!(again.schema, schema);
    assert!(replan.changes.is_empty(), "{replan:?}");
    let pair = |name: &str| catalog.iter().find(|c| c.0 == name).cloned().unwrap();
    assert_eq!(
        pair("named"),
        (
            "named".into(),
            2,
            "hist.named_history".into(),
            6,
            "ix_named_history".into()
        )
    );
    assert_eq!(
        pair("anon"),
        (
            "anon".into(),
            2,
            format!("dbo.{engine_named}"),
            -1,
            format!("ix_{engine_named}")
        )
    );
    assert_eq!(pair("period_only").1, 0);
    assert_eq!(counts, (1, 1));
}

/// The rights a nullable column added to a system-versioned table needs
/// (#1177, #1520 review): ALTER on the table's schema and on the history's,
/// which a least-privilege deployer holds on its managed schemas and `doctor`
/// asks for, the history's included (DEC-1176.1). Not CONTROL on either table:
/// the login below holds none, and the column reaches the history. Without
/// ALTER on the history's schema the engine refuses it, and the plan rolls
/// back.
#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn a_temporal_column_is_added_with_alter_on_both_schemas_and_no_control() {
    let mut db = TestDb::create("temporal1177_rights").await;
    let login = format!("pbps_tc_{}", std::process::id());
    // Not a secret: a login for one test in a throwaway container.
    let password = "pbpsLeastPrivilege!1";
    let as_login = least_privilege_login(&mut db, &login, password).await;
    for statement in [
        "CREATE SCHEMA other;",
        "CREATE TABLE app.t (id int NOT NULL CONSTRAINT pk_t PRIMARY KEY,
             vf datetime2 GENERATED ALWAYS AS ROW START NOT NULL,
             vt datetime2 GENERATED ALWAYS AS ROW END NOT NULL,
             PERIOD FOR SYSTEM_TIME (vf, vt))
         WITH (SYSTEM_VERSIONING = ON (HISTORY_TABLE = app.t_history));",
        "CREATE TABLE app.u (id int NOT NULL CONSTRAINT pk_u PRIMARY KEY,
             vf datetime2 GENERATED ALWAYS AS ROW START NOT NULL,
             vt datetime2 GENERATED ALWAYS AS ROW END NOT NULL,
             PERIOD FOR SYSTEM_TIME (vf, vt))
         WITH (SYSTEM_VERSIONING = ON (HISTORY_TABLE = other.u_history));",
    ] {
        db.conn.execute(statement).await.expect(statement);
    }
    let pulled = pbps_mssql::catalog::introspect(&mut db.conn)
        .await
        .expect("introspect the pairs");
    let mut lp = connect_live(&as_login).await.expect("connect as the login");
    let control = holds_at_object_scope(&mut lp, "app.t", "CONTROL").await;
    let with_note = |table: &str| {
        let mut schema = pulled.schema.clone();
        schema
            .tables
            .get_mut(&TableName::new("app", table))
            .unwrap()
            .columns
            .insert("note".into(), pbps_model::Column::new(ty("int")));
        schema
    };
    let ids = mint_ids(&pulled.schema, &IdsFile::default(), &[]);
    let mut outcome = Vec::new();
    for table in ["t", "u"] {
        let declared = with_note(table);
        let declared_ids = mint_ids(&declared, &ids, &[]);
        let cs = plan(&pulled.schema, &ids, &declared, &declared_ids);
        outcome.push(try_apply(&mut lp, &cs).await);
    }
    let columns = db
        .conn
        .query(
            "SELECT CONVERT(int, ISNULL(COL_LENGTH('app.t_history', 'note'), 0)) AS t_hist,
                    CONVERT(int, ISNULL(COL_LENGTH('app.u', 'note'), 0)) AS u_cur;",
        )
        .await
        .expect("read the columns");
    let t_hist = columns[0].try_get::<i32>("t_hist").unwrap().unwrap();
    let u_cur = columns[0].try_get::<i32>("u_cur").unwrap().unwrap();
    drop(lp);
    db.drop().await;
    drop_login(&login).await;

    assert!(!control, "the premise: the login holds no CONTROL on app.t");
    outcome[0]
        .as_ref()
        .unwrap_or_else(|e| panic!("ALTER on both schemas suffices: {e}"));
    assert!(t_hist > 0, "the column reached the history");
    let refused = outcome[1]
        .as_ref()
        .expect_err("no ALTER on the history's schema");
    assert!(refused.contains("u_history"), "{refused}");
    assert_eq!(u_cur, 0, "the refused plan rolled back");
}

/// #1186 found a key's backing index layout was never read, so bootstrap
/// turned a heap's nonclustered primary key clustered and swapped a
/// nonclustered primary key with a clustered unique constraint; it left both
/// out. Since #1178 the table's `clustered` selector declares them, and the
/// declaration survives an empty-database rebuild with the same physical
/// layout — read back from `sys.indexes`, not only through the reader.
#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn every_rowstore_layout_round_trips_through_an_empty_database() {
    let mut db = TestDb::create("keys1178").await;
    db.conn
        .execute(
            "CREATE TABLE dbo.h (id int NOT NULL CONSTRAINT pk_h PRIMARY KEY NONCLUSTERED (id));
             CREATE TABLE dbo.u (
                 id int NOT NULL, code int NOT NULL,
                 CONSTRAINT pk_u PRIMARY KEY NONCLUSTERED (id),
                 CONSTRAINT uq_u_code UNIQUE CLUSTERED (code)
             );
             CREATE TABLE dbo.x (
                 id int NOT NULL CONSTRAINT pk_x PRIMARY KEY NONCLUSTERED,
                 at datetime2 NOT NULL,
                 note int NULL
             );
             CREATE CLUSTERED INDEX cx_x_at ON dbo.x (at DESC, id);
             CREATE INDEX ix_x_note ON dbo.x (note);
             CREATE TABLE dbo.k (at datetime2 NOT NULL);
             CREATE UNIQUE CLUSTERED INDEX cx_k ON dbo.k (at);
             CREATE TABLE dbo.c (
                 id int NOT NULL CONSTRAINT pk_c PRIMARY KEY,
                 code int NOT NULL CONSTRAINT uq_c_code UNIQUE
             );
             CREATE TABLE dbo.child (
                 id int NOT NULL,
                 h_id int NULL CONSTRAINT fk_child_h REFERENCES dbo.h (id),
                 u_id int NULL CONSTRAINT fk_child_u REFERENCES dbo.u (id),
                 u_code int NULL CONSTRAINT fk_child_u_code REFERENCES dbo.u (code),
                 c_id int NULL CONSTRAINT fk_child_c REFERENCES dbo.c (id)
             );",
        )
        .await
        .expect("create keyed tables");
    let pulled = pbps_mssql::catalog::introspect(&mut db.conn)
        .await
        .expect("introspect keyed tables");
    db.drop().await;
    assert!(pulled.limitations.is_empty(), "{:?}", pulled.limitations);

    let table = |name: &str| &pulled.schema.tables[&TableName::new("dbo", name)];
    assert_eq!(table("h").clustered, Some(Clustered::Heap));
    assert_eq!(
        table("u").clustered,
        Some(Clustered::Unique("uq_u_code".into()))
    );
    assert_eq!(
        table("x").clustered,
        Some(Clustered::Index("cx_x_at".into()))
    );
    assert_eq!(table("k").clustered, Some(Clustered::Index("cx_k".into())));
    assert!(table("k").indexes["cx_k"].unique);
    // The default is not spelled: a clustered key, and a heap with no key.
    assert_eq!(table("c").clustered, None);
    assert_eq!(table("child").clustered, None);
    assert_eq!(
        table("child")
            .foreign_keys
            .keys()
            .map(pbps_model::ObjectLocalName::raw)
            .collect::<Vec<_>>(),
        ["fk_child_c", "fk_child_h", "fk_child_u", "fk_child_u_code"]
    );

    // Rebuilt in an empty database from the declaration alone.
    let ids = mint_ids(&pulled.schema, &IdsFile::default(), &[]);
    let bootstrap = plan(
        &Schema::default(),
        &IdsFile::default(),
        &pulled.schema,
        &ids,
    );
    let mut target = TestDb::create("keys1178_target").await;
    try_apply(&mut target.conn, &bootstrap)
        .await
        .unwrap_or_else(|e| panic!("bootstrap refused: {e}"));
    let again = pbps_mssql::catalog::introspect(&mut target.conn)
        .await
        .expect("introspect the rebuild");
    let mut physical = std::collections::BTreeMap::new();
    for t in ["h", "u", "x", "k", "c"] {
        physical.insert(t, index_types(&mut target.conn, &format!("dbo.{t}")).await);
    }
    let replan = plan(&again.schema, &ids, &pulled.schema, &ids);
    target.drop().await;

    assert_eq!(again.schema, pulled.schema);
    assert!(replan.changes.is_empty(), "{replan:?}");
    let types = |t: &str| {
        physical[t]
            .iter()
            .map(|(n, ty)| (n.as_str(), *ty))
            .collect::<Vec<_>>()
    };
    assert_eq!(types("h"), [("(heap)", 0), ("pk_h", 2)]);
    assert_eq!(types("u"), [("pk_u", 2), ("uq_u_code", 1)]);
    assert_eq!(types("x"), [("cx_x_at", 1), ("ix_x_note", 2), ("pk_x", 2)]);
    assert_eq!(types("k"), [("cx_k", 1)]);
    assert_eq!(types("c"), [("pk_c", 1), ("uq_c_code", 2)]);
}

/// A table, key or index on a filegroup that is not the database's default is
/// declared with its `filegroup`, and only an indexed view's index, whose
/// placement the declarations do not hold, draws a report-only notice; the same
/// shapes on the default write nothing, even when the default is not PRIMARY
/// (#2813, DEC-2813.1, which replaces #1227's notice for tables, keys and
/// indexes). A nonclustered object writes its own filegroup only where it is
/// not beside its table's rows. The default is `sys.filegroups.is_default` on
/// the object's own data space, so moving the default moves which objects are
/// written.
#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn an_off_default_filegroup_is_declared_and_only_a_view_index_is_noticed() {
    let mut db = TestDb::create("filegroup1227").await;
    let name = db.name.clone();
    for fg in ["fgx", "fgd"] {
        db.conn
            .execute(&format!(
                "ALTER DATABASE [{name}] ADD FILEGROUP {fg};
                 ALTER DATABASE [{name}] ADD FILE (NAME='{name}_{fg}',
                     FILENAME='/var/opt/mssql/data/{name}_{fg}.ndf') TO FILEGROUP {fg};"
            ))
            .await
            .expect("add a filegroup");
    }
    db.conn
        .execute(
            "-- On a filegroup that is not the default.
             CREATE TABLE dbo.n_heap (id int NOT NULL) ON fgx;
             CREATE TABLE dbo.n_cpk (id int NOT NULL,
                 CONSTRAINT pk_n_cpk PRIMARY KEY CLUSTERED (id)) ON fgx;
             CREATE TABLE dbo.n_mem (id int NOT NULL, v int NOT NULL, w int NOT NULL,
                 CONSTRAINT pk_n_mem PRIMARY KEY CLUSTERED (id));
             CREATE INDEX ix_n_mem ON dbo.n_mem (v) ON fgx;
             ALTER TABLE dbo.n_mem ADD CONSTRAINT uq_n_mem UNIQUE NONCLUSTERED (w) ON fgx;
             CREATE INDEX ix_n_mem_plain ON dbo.n_mem (v, w);
             -- Controls: the default filegroup, PRIMARY for now.
             CREATE TABLE dbo.p_heap (id int NOT NULL);
             CREATE TABLE dbo.p_cpk (id int NOT NULL, v int NOT NULL,
                 CONSTRAINT pk_p_cpk PRIMARY KEY CLUSTERED (id));
             CREATE INDEX ix_p_cpk ON dbo.p_cpk (v);
             -- Indexed views: one index on fgx, one on the default.
             CREATE TABLE dbo.v_base (id int NOT NULL, v int NOT NULL);
             EXEC(N'CREATE VIEW dbo.v_off WITH SCHEMABINDING AS SELECT id, v FROM dbo.v_base');
             EXEC(N'CREATE VIEW dbo.v_on WITH SCHEMABINDING AS SELECT id, v FROM dbo.v_base');
             CREATE UNIQUE CLUSTERED INDEX ux_v_off ON dbo.v_off (id) ON fgx;
             CREATE UNIQUE CLUSTERED INDEX ux_v_on ON dbo.v_on (id);",
        )
        .await
        .expect("create the tables");

    async fn physical(db: &mut TestDb) -> std::collections::BTreeMap<String, (String, bool)> {
        db.conn
            .query(
                "SELECT o.name AS tbl, ISNULL(i.name, N'(heap)') AS idx, ds.name AS fg,
                        CONVERT(int, f.is_default) AS dflt
                   FROM sys.objects o
                   JOIN sys.indexes i ON i.object_id = o.object_id AND o.type IN ('U', 'V')
                   JOIN sys.data_spaces ds ON ds.data_space_id = i.data_space_id
                   JOIN sys.filegroups f ON f.data_space_id = ds.data_space_id
                  ORDER BY o.name, i.index_id;",
            )
            .await
            .expect("read the placements")
            .iter()
            .map(|r| {
                (
                    format!(
                        "{}.{}",
                        r.try_get::<&str>("tbl").unwrap().unwrap(),
                        r.try_get::<&str>("idx").unwrap().unwrap()
                    ),
                    (
                        r.try_get::<&str>("fg").unwrap().unwrap().to_owned(),
                        r.try_get::<i32>("dflt").unwrap().unwrap() == 1,
                    ),
                )
            })
            .collect()
    }
    let placed = physical(&mut db).await;
    for (obj, fg, default) in [
        ("n_heap.(heap)", "fgx", false),
        ("n_cpk.pk_n_cpk", "fgx", false),
        ("n_mem.pk_n_mem", "PRIMARY", true),
        ("n_mem.ix_n_mem", "fgx", false),
        ("n_mem.uq_n_mem", "fgx", false),
        ("n_mem.ix_n_mem_plain", "PRIMARY", true),
        ("p_heap.(heap)", "PRIMARY", true),
        ("p_cpk.ix_p_cpk", "PRIMARY", true),
        ("v_off.ux_v_off", "fgx", false),
        ("v_on.ux_v_on", "PRIMARY", true),
    ] {
        assert_eq!(placed[obj], (fg.to_owned(), default), "premise: {obj}");
    }

    let first = pbps_mssql::catalog::introspect(&mut db.conn)
        .await
        .expect("introspect");
    let declared = |p: &pbps_db::catalog::Pulled| {
        p.schema
            .tables
            .keys()
            .map(|t| t.name.to_string())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        declared(&first),
        ["n_cpk", "n_heap", "n_mem", "p_cpk", "p_heap", "v_base"]
    );
    // Both views are declared, with their indexes.
    assert_eq!(
        first.schema.modules.len(),
        2,
        "{:?}",
        first.unmanaged_modules
    );
    // Declared as they were, not omitted and not a managed-set limitation.
    let n_mem = &first.schema.tables[&TableName::new("dbo", "n_mem")];
    assert!(n_mem.indexes.contains_key("ix_n_mem"));
    assert!(n_mem.unique.contains_key("uq_n_mem"));
    assert!(first.limitations.is_empty(), "{:?}", first.limitations);
    assert!(first.warnings.is_empty(), "{:?}", first.warnings);
    let fg = |f: &Option<pbps_model::Filegroup>| f.as_ref().map(|f| f.to_string());
    let table =
        |p: &pbps_db::catalog::Pulled, n: &str| p.schema.tables[&TableName::new("dbo", n)].clone();
    // Rows on fgx: the table says so once, and its clustered key says nothing.
    assert_eq!(
        fg(&table(&first, "n_heap").filegroup).as_deref(),
        Some("fgx")
    );
    let cpk = table(&first, "n_cpk");
    assert_eq!(fg(&cpk.filegroup).as_deref(), Some("fgx"));
    assert_eq!(fg(&cpk.primary_key.as_ref().unwrap().filegroup), None);
    // Rows on the default: only the objects elsewhere say where they are.
    assert_eq!(fg(&n_mem.filegroup), None);
    assert_eq!(
        fg(&n_mem.indexes["ix_n_mem"].filegroup).as_deref(),
        Some("fgx")
    );
    assert_eq!(
        fg(&n_mem.unique["uq_n_mem"].filegroup).as_deref(),
        Some("fgx")
    );
    assert_eq!(fg(&n_mem.indexes["ix_n_mem_plain"].filegroup), None);
    // Negative: the controls on the default write nothing.
    for control in ["p_heap", "p_cpk"] {
        assert_eq!(fg(&table(&first, control).filegroup), None, "{control}");
    }
    assert_eq!(
        fg(&table(&first, "p_cpk").indexes["ix_p_cpk"].filegroup),
        None
    );
    // A view's index is still only noticed, one notice per view.
    assert_eq!(
        first.catalog_notices,
        [
            "dbo.v_off: index `ux_v_off` sits on a filegroup other than the database's \
             default; the declarations do not hold a filegroup, so a bootstrap places it on \
             the target's default filegroup"
        ]
    );

    // A default that is not PRIMARY: its objects draw nothing, and PRIMARY,
    // now an ordinary filegroup, does.
    db.conn
        .execute(&format!(
            "ALTER DATABASE [{name}] MODIFY FILEGROUP fgd DEFAULT;
             CREATE TABLE dbo.d_heap (id int NOT NULL);
             CREATE TABLE dbo.d_cpk (id int NOT NULL, v int NOT NULL,
                 CONSTRAINT pk_d_cpk PRIMARY KEY CLUSTERED (id));
             CREATE INDEX ix_d_cpk ON dbo.d_cpk (v);"
        ))
        .await
        .expect("move the default filegroup");
    let placed = physical(&mut db).await;
    for (obj, fg, default) in [
        ("d_heap.(heap)", "fgd", true),
        ("d_cpk.pk_d_cpk", "fgd", true),
        ("d_cpk.ix_d_cpk", "fgd", true),
        ("p_heap.(heap)", "PRIMARY", false),
        ("n_heap.(heap)", "fgx", false),
    ] {
        assert_eq!(placed[obj], (fg.to_owned(), default), "premise: {obj}");
    }
    let second = pbps_mssql::catalog::introspect(&mut db.conn)
        .await
        .expect("introspect");
    db.drop().await;

    assert_eq!(
        declared(&second),
        [
            "d_cpk", "d_heap", "n_cpk", "n_heap", "n_mem", "p_cpk", "p_heap", "v_base"
        ]
    );
    // PRIMARY is an ordinary filegroup now, so what is on it is written, and
    // what is on the new default is not.
    assert_eq!(
        fg(&table(&second, "p_heap").filegroup).as_deref(),
        Some("PRIMARY")
    );
    let p_cpk = table(&second, "p_cpk");
    assert_eq!(fg(&p_cpk.filegroup).as_deref(), Some("PRIMARY"));
    assert_eq!(fg(&p_cpk.indexes["ix_p_cpk"].filegroup), None);
    // Negative: the default draws nothing, however it is named.
    for on_default in ["d_heap", "d_cpk"] {
        let t = table(&second, on_default);
        assert_eq!(fg(&t.filegroup), None, "{on_default}");
        assert!(
            t.indexes.values().all(|i| i.filegroup.is_none()),
            "{on_default}"
        );
    }
    // n_mem's rows are on PRIMARY now; its fgx members name fgx, and the one
    // beside the rows says nothing.
    let n_mem = table(&second, "n_mem");
    assert_eq!(fg(&n_mem.filegroup).as_deref(), Some("PRIMARY"));
    assert_eq!(
        fg(&n_mem.indexes["ix_n_mem"].filegroup).as_deref(),
        Some("fgx")
    );
    assert_eq!(fg(&n_mem.indexes["ix_n_mem_plain"].filegroup), None);
    // Both views' indexes are off the default now, and each is noticed.
    let all = second.catalog_notices.join("\n");
    for noticed in ["v_off", "v_on"] {
        assert!(
            all.contains(&format!("dbo.{noticed}: ")),
            "{noticed}: {all}"
        );
    }
    assert!(!all.contains("dbo.n_"), "{all}");
    assert!(second.limitations.is_empty(), "{:?}", second.limitations);
}

/// A table whose rows sit on a partition scheme is left out whole and its
/// holder named, and a key or index on a scheme of its own over ordinary rows
/// is left out alone; none of them is declared as the plain object bootstrap
/// would build unpartitioned (#1227, DEC-1227.1, which replaces #1209's partial
/// adoption). Measured on 17.0: a scheme shows as data space type `PS` on the
/// heap's or clustered index's row and on a secondary's own row, and a
/// secondary can sit on a filegroup beside partitioned rows or on a scheme
/// beside ordinary ones, so each object's own row is read. The fixture is
/// proved physically before anything is asserted about the reader.
#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn partition_scheme_placement_is_named_and_never_declared_as_plain() {
    let mut db = TestDb::create("partition1227").await;
    db.conn
        .execute(
            "CREATE PARTITION FUNCTION pf (int) AS RANGE RIGHT FOR VALUES (10, 20);
             CREATE PARTITION SCHEME ps AS PARTITION pf ALL TO ([PRIMARY]);
             CREATE PARTITION FUNCTION pf1 (int) AS RANGE RIGHT FOR VALUES ();
             CREATE PARTITION SCHEME ps1 AS PARTITION pf1 ALL TO ([PRIMARY]);",
        )
        .await
        .expect("create the partition schemes: ALL TO PRIMARY, and one partition");
    db.conn
        .execute(
            "-- Rows on a scheme: every kind of holder.
             CREATE TABLE dbo.cpk (id int NOT NULL, v int NOT NULL,
                 CONSTRAINT pk_cpk PRIMARY KEY CLUSTERED (id)) ON ps (id);
             CREATE INDEX ix_cpk_fg ON dbo.cpk (v) ON [PRIMARY];
             CREATE TABLE dbo.heap_bare (id int NOT NULL) ON ps (id);
             CREATE TABLE dbo.heap_nc (id int NOT NULL,
                 CONSTRAINT pk_heap_nc PRIMARY KEY NONCLUSTERED (id)) ON ps (id);
             CREATE TABLE dbo.cu (id int NOT NULL,
                 CONSTRAINT uq_cu UNIQUE CLUSTERED (id) ON ps (id));
             CREATE TABLE dbo.cx (id int NOT NULL, v int NOT NULL,
                 CONSTRAINT pk_cx PRIMARY KEY NONCLUSTERED (id, v) ON [PRIMARY]);
             CREATE CLUSTERED INDEX cx_cx ON dbo.cx (v) ON ps (v);
             CREATE TABLE dbo.one (id int NOT NULL,
                 CONSTRAINT pk_one PRIMARY KEY CLUSTERED (id)) ON ps1 (id);
             CREATE TABLE dbo.multi (id int NOT NULL, v int NOT NULL,
                 CONSTRAINT pk_multi PRIMARY KEY CLUSTERED (id)) ON ps (id);
             CREATE INDEX ix_multi ON dbo.multi (v) ON ps (v);
             -- Ordinary rows with members on a scheme of their own.
             CREATE TABLE dbo.ord (id int NOT NULL, v int NOT NULL, w int NOT NULL, u int NOT NULL,
                 CONSTRAINT pk_ord PRIMARY KEY CLUSTERED (id));
             CREATE INDEX ix_ord ON dbo.ord (v) ON ps (v);
             CREATE UNIQUE INDEX ux_ord ON dbo.ord (w) ON ps (w);
             ALTER TABLE dbo.ord ADD CONSTRAINT uq_ord UNIQUE NONCLUSTERED (u) ON ps (u);
             CREATE INDEX ix_ord_fg ON dbo.ord (v, w);
             CREATE TABLE dbo.ord_heap (id int NOT NULL,
                 CONSTRAINT pk_ord_heap PRIMARY KEY NONCLUSTERED (id) ON ps (id));
             CREATE TABLE dbo.ord_one (id int NOT NULL, v int NOT NULL,
                 CONSTRAINT pk_ord_one PRIMARY KEY CLUSTERED (id));
             -- The same member name on another table is another index.
             CREATE INDEX ix_ord ON dbo.ord_one (v) ON ps1 (v);
             -- Controls: the same shapes on a filegroup.
             CREATE TABLE dbo.plain_cpk (id int NOT NULL, v int NOT NULL,
                 CONSTRAINT pk_plain_cpk PRIMARY KEY CLUSTERED (id));
             CREATE INDEX ix_plain ON dbo.plain_cpk (v);
             CREATE TABLE dbo.plain_heap (id int NOT NULL,
                 CONSTRAINT pk_plain_heap PRIMARY KEY NONCLUSTERED (id));
             CREATE TABLE dbo.plain_bare (id int NOT NULL);
             -- Dependents of what is left out.
             CREATE TABLE dbo.child (id int NOT NULL,
                 a int NULL CONSTRAINT fk_child_cpk REFERENCES dbo.cpk (id),
                 b int NULL CONSTRAINT fk_child_ux REFERENCES dbo.ord (w),
                 c int NULL CONSTRAINT fk_child_plain REFERENCES dbo.plain_cpk (id));",
        )
        .await
        .expect("create the tables");

    // The premise, read from the catalog: where each object really sits.
    let sit = db
        .conn
        .query(
            "SELECT o.name AS tbl, ISNULL(i.name, N'(heap)') AS idx, ds.type AS space
               FROM sys.tables o
               JOIN sys.indexes i ON i.object_id = o.object_id
               JOIN sys.data_spaces ds ON ds.data_space_id = i.data_space_id
              ORDER BY o.name, i.index_id;",
        )
        .await
        .expect("read the placements");
    let placement: std::collections::BTreeMap<(String, String), String> = sit
        .iter()
        .map(|r| {
            (
                (
                    r.try_get::<&str>("tbl").unwrap().unwrap().to_owned(),
                    r.try_get::<&str>("idx").unwrap().unwrap().to_owned(),
                ),
                r.try_get::<&str>("space").unwrap().unwrap().to_owned(),
            )
        })
        .collect();
    let space = |t: &str, i: &str| placement[&(t.to_owned(), i.to_owned())].as_str();
    for (t, i) in [
        ("cpk", "pk_cpk"),
        ("heap_bare", "(heap)"),
        ("heap_nc", "(heap)"),
        ("heap_nc", "pk_heap_nc"),
        ("cu", "uq_cu"),
        ("cx", "cx_cx"),
        ("one", "pk_one"),
        ("multi", "ix_multi"),
        ("ord", "ix_ord"),
        ("ord", "ux_ord"),
        ("ord", "uq_ord"),
        ("ord_heap", "pk_ord_heap"),
        ("ord_one", "ix_ord"),
    ] {
        assert_eq!(space(t, i), "PS", "premise: {t}.{i}");
    }
    for (t, i) in [
        ("cpk", "ix_cpk_fg"),
        ("cx", "pk_cx"),
        ("ord", "pk_ord"),
        ("ord", "ix_ord_fg"),
        ("ord_heap", "(heap)"),
        ("plain_cpk", "pk_plain_cpk"),
        ("plain_cpk", "ix_plain"),
        ("plain_heap", "pk_plain_heap"),
        ("plain_bare", "(heap)"),
    ] {
        assert_eq!(space(t, i), "FG", "premise: {t}.{i}");
    }

    let pulled = pbps_mssql::catalog::introspect(&mut db.conn)
        .await
        .expect("introspect");
    db.drop().await;

    let tables: Vec<String> = pulled
        .schema
        .tables
        .keys()
        .map(|t| t.name.to_string())
        .collect();
    assert_eq!(
        tables,
        [
            "child",
            "ord",
            "ord_heap",
            "ord_one",
            "plain_bare",
            "plain_cpk",
            "plain_heap"
        ],
        "{:?}",
        pulled.warnings
    );
    let t = |name: &str| &pulled.schema.tables[&TableName::new("dbo", name)];
    // Only the member goes; the table, its other members and its default
    // layout stay.
    assert_eq!(
        t("ord").indexes.keys().map(|k| k.raw()).collect::<Vec<_>>(),
        ["ix_ord_fg"]
    );
    assert!(t("ord").unique.is_empty());
    assert!(t("ord").primary_key.is_some());
    assert_eq!(t("ord_heap").primary_key, None);
    assert_eq!(t("ord_heap").clustered, None);
    assert!(t("ord_one").indexes.is_empty());
    assert!(t("ord_one").primary_key.is_some());
    // Negative: the same shapes on a filegroup are declared as they were.
    assert!(t("plain_cpk").primary_key.is_some());
    assert!(t("plain_cpk").indexes.contains_key("ix_plain"));
    assert_eq!(t("plain_heap").clustered, Some(Clustered::Heap));
    assert_eq!(t("plain_bare").clustered, None);
    // No foreign key is left naming what was left out.
    assert_eq!(
        t("child")
            .foreign_keys
            .keys()
            .map(pbps_model::ObjectLocalName::raw)
            .collect::<Vec<_>>(),
        ["fk_child_plain"]
    );

    let relation = |name: &str| {
        pbps_mssql::introspect::LimitationTarget::Relation(TableName::new("dbo", name))
    };
    let said = |name: &str| {
        pulled
            .limitations
            .iter()
            .filter(|l| l.target == relation(name))
            .map(|l| l.detail.clone())
            .collect::<Vec<_>>()
    };
    for (table, holder) in [
        ("cpk", "(clustered primary key `pk_cpk`)"),
        ("heap_bare", "(a heap)"),
        ("heap_nc", "(a heap)"),
        ("cu", "(clustered unique constraint `uq_cu`)"),
        ("cx", "(clustered index `cx_cx`)"),
        ("one", "(clustered primary key `pk_one`)"),
        ("multi", "(clustered primary key `pk_multi`)"),
    ] {
        let prefix = format!("dbo.{table}: its rows are on a partition scheme {holder}");
        assert_eq!(
            said(table)
                .iter()
                .filter(|d| d.starts_with(&prefix))
                .count(),
            1,
            "{table}: {:?}",
            said(table)
        );
    }
    // A key or index of the table on a scheme of its own is named with it.
    for (table, also) in [
        (
            "heap_nc",
            "also on a partition scheme: primary key `pk_heap_nc`",
        ),
        ("multi", "also on a partition scheme: index `ix_multi`"),
    ] {
        assert!(
            said(table).iter().any(|d| d.contains(also)),
            "{table}: {:?}",
            said(table)
        );
    }
    for (table, what) in [
        ("ord", "unique constraint `uq_ord` is on a partition scheme"),
        ("ord", "index `ix_ord` is on a partition scheme"),
        ("ord", "unique index `ux_ord` is on a partition scheme"),
        (
            "ord_heap",
            "primary key `pk_ord_heap` is on a partition scheme",
        ),
        ("ord_one", "index `ix_ord` is on a partition scheme"),
        (
            "child",
            "foreign key `fk_child_cpk` references partitioned table dbo.cpk",
        ),
        (
            "child",
            "foreign key `fk_child_ux` references unique index `ux_ord` of dbo.ord",
        ),
    ] {
        assert!(
            said(table).iter().any(|d| d.contains(what)),
            "{table}: {what}: {:?}",
            said(table)
        );
    }
    // Ordinary members and tables are never called partitioned.
    let all = pulled.warnings.join("\n");
    for ordinary in [
        "ix_ord_fg",
        "ix_plain",
        "pk_plain_cpk",
        "pk_plain_heap",
        "ix_cpk_fg",
    ] {
        assert!(
            !all.contains(&format!("`{ordinary}` is on a partition")),
            "{ordinary}: {all}"
        );
    }
    assert_eq!(said("plain_cpk"), Vec::<String>::new());
}

/// Runs every probe of a plan and returns (description, count) pairs.
async fn probe_counts(conn: &mut Conn, cs: &pbps_model::ChangeSet) -> Vec<(String, i32)> {
    let mut counts = Vec::new();
    for probe in Mssql.fixture_preflight(cs).probes {
        let rows = conn
            .query(&probe.sql)
            .await
            .unwrap_or_else(|e| panic!("the engine rejected a probe:\n{}\n{e}", probe.sql));
        counts.push((probe.description, rows[0].try_get_at(0).unwrap().unwrap()));
    }
    counts
}

/// A column collated away from its database's default is declared with its
/// collation and rebuilt with it on a database whose default is another one,
/// keeping what `=` means there; a column under the default follows the new
/// database's (#1175, the acceptance's round trip).
#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn a_collated_column_round_trips_onto_a_database_with_another_default() {
    let mut source = TestDb::create_collated("coll_src", "Latin1_General_CI_AS").await;
    source
        .conn
        .execute(
            "CREATE TABLE dbo.t (
                 code varchar(10) COLLATE Latin1_General_CS_AS NOT NULL CONSTRAINT pk_t PRIMARY KEY,
                 note varchar(10) NULL,
                 u nvarchar(10) COLLATE Latin1_General_BIN2 NULL
             );",
        )
        .await
        .expect("create");
    let pulled = pbps_mssql::catalog::introspect(&mut source.conn)
        .await
        .expect("introspect");
    source.drop().await;
    assert!(pulled.limitations.is_empty(), "{:?}", pulled.limitations);
    let t = &pulled.schema.tables[&TableName::new("dbo", "t")];
    let collation = |c: &str| {
        t.columns[c]
            .collation
            .as_ref()
            .map(|c| c.as_str().to_owned())
    };
    assert_eq!(collation("code").as_deref(), Some("Latin1_General_CS_AS"));
    assert_eq!(collation("u").as_deref(), Some("Latin1_General_BIN2"));
    assert_eq!(collation("note"), None);

    let ids = mint_ids(&pulled.schema, &IdsFile::default(), &[]);
    let bootstrap = plan(
        &Schema::default(),
        &IdsFile::default(),
        &pulled.schema,
        &ids,
    );
    let mut target = TestDb::create_collated("coll_dst", "Latin1_General_100_CS_AS_SC_UTF8").await;
    try_apply(&mut target.conn, &bootstrap)
        .await
        .unwrap_or_else(|e| panic!("bootstrap refused: {e}"));
    let again = pbps_mssql::catalog::introspect(&mut target.conn)
        .await
        .expect("introspect the rebuild");
    target
        .conn
        .execute("INSERT dbo.t (code, note) VALUES ('ABC', 'x');")
        .await
        .expect("insert");
    let matched = target
        .conn
        .query("SELECT COUNT(*) AS n FROM dbo.t WHERE code = 'abc';")
        .await
        .expect("compare");
    let physical = target
        .conn
        .query(
            "SELECT name, collation_name FROM sys.columns
              WHERE object_id = OBJECT_ID('dbo.t') ORDER BY column_id;",
        )
        .await
        .expect("catalog");
    target.drop().await;
    assert_eq!(again.schema, pulled.schema);
    // Still case-sensitive: the declaration kept the source's semantics.
    assert_eq!(matched[0].try_get::<i32>("n").unwrap(), Some(0));
    let physical: Vec<(String, String)> = physical
        .iter()
        .map(|r| {
            (
                r.try_get::<&str>("name").unwrap().unwrap().to_owned(),
                r.try_get::<&str>("collation_name")
                    .unwrap()
                    .unwrap()
                    .to_owned(),
            )
        })
        .collect();
    assert_eq!(
        physical,
        [
            ("code".to_owned(), "Latin1_General_CS_AS".to_owned()),
            (
                "note".to_owned(),
                "Latin1_General_100_CS_AS_SC_UTF8".to_owned()
            ),
            ("u".to_owned(), "Latin1_General_BIN2".to_owned()),
        ]
    );
}

/// A collation change on a populated key column, with a foreign key into
/// it: the key, the foreign key and the check come down and go back up
/// around the `ALTER`, every row stays, and nothing is left to plan. A
/// nullability change on a collated column keeps its collation, where an
/// `ALTER COLUMN` without `COLLATE` resets it (#1175).
#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn a_collation_change_rebuilds_its_dependents_and_keeps_the_rows() {
    let mut db = TestDb::create_collated("coll_change", "Latin1_General_CI_AS").await;
    db.conn
        .execute(
            "CREATE TABLE dbo.p (
                 code varchar(10) NOT NULL CONSTRAINT pk_p PRIMARY KEY,
                 label nvarchar(20) COLLATE Latin1_General_CS_AS NULL,
                 CONSTRAINT ck_p CHECK (code <> '')
             );
             CREATE TABLE dbo.c (
                 id int NOT NULL CONSTRAINT pk_c PRIMARY KEY,
                 p_code varchar(10) NULL CONSTRAINT fk_c_p REFERENCES dbo.p (code)
             );
             INSERT dbo.p VALUES ('abc', N'A'), ('XYZ', N'B');
             INSERT dbo.c VALUES (1, 'abc'), (2, 'XYZ');",
        )
        .await
        .expect("create populated tables");
    let start = pbps_mssql::catalog::introspect(&mut db.conn)
        .await
        .expect("introspect");
    let ids = mint_ids(&start.schema, &IdsFile::default(), &[]);
    let mut declared = start.schema.clone();
    let cs = Some(pbps_model::Collation::new("Latin1_General_CS_AS"));
    for (table, column) in [("p", "code"), ("c", "p_code")] {
        declared
            .tables
            .get_mut(&TableName::new("dbo", table))
            .unwrap()
            .columns
            .get_mut(column)
            .unwrap()
            .collation = cs.clone();
    }
    // And a nullability change on a column that keeps its collation.
    declared
        .tables
        .get_mut(&TableName::new("dbo", "p"))
        .unwrap()
        .columns
        .get_mut("label")
        .unwrap()
        .nullable = false;
    let step = plan(&start.schema, &ids, &declared, &ids);
    let kinds: Vec<String> = step
        .changes
        .iter()
        .map(|p| {
            format!("{:?}", p.change)
                .split_whitespace()
                .next()
                .unwrap()
                .to_owned()
        })
        .collect();
    for kind in [
        "DropForeignKey",
        "SetPrimaryKey",
        "DropCheck",
        "AlterColumnType",
    ] {
        assert!(kinds.iter().any(|k| k == kind), "{kind}: {kinds:?}");
    }
    let counts = probe_counts(&mut db.conn, &step).await;
    assert!(counts.iter().all(|(_, n)| *n == 0), "{counts:?}");
    try_apply(&mut db.conn, &step)
        .await
        .unwrap_or_else(|e| panic!("the collation change was refused: {e}"));
    let after = pbps_mssql::catalog::introspect(&mut db.conn)
        .await
        .expect("introspect after");
    let rows = db
        .conn
        .query("SELECT (SELECT COUNT(*) FROM dbo.p) AS p, (SELECT COUNT(*) FROM dbo.c) AS c")
        .await
        .unwrap();
    let orphan = db.conn.execute("INSERT dbo.c VALUES (3, 'ABC');").await;
    db.drop().await;
    assert_eq!(after.schema, declared);
    assert!(
        plan(&after.schema, &ids, &declared, &ids)
            .changes
            .is_empty()
    );
    assert_eq!(rows[0].try_get::<i32>("p").unwrap(), Some(2));
    assert_eq!(rows[0].try_get::<i32>("c").unwrap(), Some(2));
    // Case-sensitive now: `ABC` is not the parent `abc`, and the foreign key
    // that was rebuilt refuses it.
    assert!(
        orphan.is_err(),
        "fk_c_p no longer enforced, or still case-blind"
    );
}

/// Before a collation change runs, its probes count what it would lose or
/// collide: a non-Unicode column's characters its new code page cannot hold,
/// and keys the new collation calls equal (#1175).
#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn a_collation_change_is_counted_before_it_can_lose_or_collide() {
    let mut db = TestDb::create_collated("coll_probe", "Latin1_General_CI_AS").await;
    db.conn
        .execute(
            "CREATE TABLE dbo.w (id int NOT NULL CONSTRAINT pk_w PRIMARY KEY, v varchar(5) NULL);
             INSERT dbo.w VALUES (1, 'ééééé'), (2, 'abc');
             CREATE TABLE dbo.k (code varchar(10) COLLATE Latin1_General_CS_AS NOT NULL
                                  CONSTRAINT uq_k UNIQUE);
             INSERT dbo.k VALUES ('abc'), ('ABC'), ('x');",
        )
        .await
        .expect("create");
    let start = pbps_mssql::catalog::introspect(&mut db.conn)
        .await
        .expect("introspect");
    let ids = mint_ids(&start.schema, &IdsFile::default(), &[]);
    let mut declared = start.schema.clone();
    declared
        .tables
        .get_mut(&TableName::new("dbo", "w"))
        .unwrap()
        .columns
        .get_mut("v")
        .unwrap()
        .collation = Some(pbps_model::Collation::new(
        "Latin1_General_100_CI_AS_SC_UTF8",
    ));
    declared
        .tables
        .get_mut(&TableName::new("dbo", "k"))
        .unwrap()
        .columns
        .get_mut("code")
        .unwrap()
        .collation = None;
    let step = plan(&start.schema, &ids, &declared, &ids);
    let counts = probe_counts(&mut db.conn, &step).await;
    let refused = try_apply(&mut db.conn, &step).await;
    db.drop().await;
    let by = |needle: &str| {
        counts
            .iter()
            .find(|(d, _)| d.contains(needle))
            .unwrap_or_else(|| panic!("no probe mentioning `{needle}` in {counts:?}"))
            .1
    };
    assert_eq!(by("dbo.w.v"), 1, "{counts:?}");
    assert_eq!(by("uq_k"), 2, "{counts:?}");
    // And the engine agrees: the rebuilt unique constraint is refused.
    assert!(refused.is_err());
}

/// A foreign key added between a parent and a child the plan brings to one
/// collation is probed under it (#1247 review). Compared bare, the two old
/// collations were a collation conflict and the probe failed; under the
/// target, a child `a` has no parent `A`, as the engine then agrees.
#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn a_foreign_key_between_recollated_columns_is_probed_under_their_new_collation() {
    let mut db = TestDb::create_collated("coll_fk", "Latin1_General_CI_AS").await;
    db.conn
        .execute(
            "CREATE TABLE dbo.p (code varchar(10) COLLATE Latin1_General_CS_AS NOT NULL
                                  CONSTRAINT pk_p PRIMARY KEY);
             CREATE TABLE dbo.c (id int NOT NULL CONSTRAINT pk_c PRIMARY KEY, code varchar(10) NULL);
             INSERT dbo.p VALUES ('A');
             INSERT dbo.c VALUES (1, 'A'), (2, 'a');",
        )
        .await
        .expect("create");
    let start = pbps_mssql::catalog::introspect(&mut db.conn)
        .await
        .expect("introspect");
    let ids = mint_ids(&start.schema, &IdsFile::default(), &[]);
    let mut declared = start.schema.clone();
    let child = declared
        .tables
        .get_mut(&TableName::new("dbo", "c"))
        .unwrap();
    child.columns.get_mut("code").unwrap().collation =
        Some(pbps_model::Collation::new("Latin1_General_CS_AS"));
    child.foreign_keys.insert(
        "fk_c_p".into(),
        ForeignKey {
            columns: vec!["code".into()],
            references_table: TableName::new("dbo", "p"),
            references_columns: vec!["code".into()],
            on_delete: ReferentialAction::NoAction,
            on_update: ReferentialAction::NoAction,
        },
    );
    let step = plan(&start.schema, &ids, &declared, &ids);
    let counts = probe_counts(&mut db.conn, &step).await;
    let refused = try_apply(&mut db.conn, &step).await;
    db.conn.execute("DELETE dbo.c WHERE id = 2;").await.unwrap();
    let clean = probe_counts(&mut db.conn, &step).await;
    let applied = try_apply(&mut db.conn, &step).await;
    db.drop().await;
    let orphans = |counts: &[(String, i32)]| {
        counts
            .iter()
            .find(|(d, _)| d.contains("fk_c_p"))
            .unwrap_or_else(|| panic!("no probe for fk_c_p in {counts:?}"))
            .1
    };
    assert_eq!(orphans(&counts), 1, "{counts:?}");
    assert!(refused.is_err(), "the engine refuses the orphan too");
    assert_eq!(orphans(&clean), 0, "{clean:?}");
    applied.unwrap_or_else(|e| panic!("the valid plan was refused: {e}"));
}

/// A new UTF-8 `varchar` column on a database whose default is a legacy code
/// page keeps `中` and `?` apart, so a unique key over the two planned values
/// is not reported as a collision (#1247 review).
#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn a_new_column_s_planned_values_are_keyed_under_its_collation() {
    use pbps_model::{DataMode, Row, RowKey, TableData, Value};
    let mut db = TestDb::create_collated("coll_proj", "SQL_Latin1_General_CP1_CI_AS").await;
    db.conn
        .execute(
            // Empty: the plan inserts both rows, so its values are the only
            // ones the new key holds.
            "CREATE TABLE dbo.t (code varchar(10) NOT NULL CONSTRAINT pk_t PRIMARY KEY);",
        )
        .await
        .expect("create");
    let start = pbps_mssql::catalog::introspect(&mut db.conn)
        .await
        .expect("introspect");
    let ids = mint_ids(&start.schema, &IdsFile::default(), &[]);
    let declare = |collation: Option<&str>| {
        let mut declared = start.schema.clone();
        let t = declared
            .tables
            .get_mut(&TableName::new("dbo", "t"))
            .unwrap();
        let mut label = Column::new(ty("varchar(10)"));
        label.collation = collation.map(pbps_model::Collation::new);
        t.columns.insert("label".into(), label);
        t.unique.insert(
            "uq_t_label".into(),
            UniqueConstraint {
                columns: vec!["label".into()],
                storage_parameters: Default::default(),
                filegroup: None,
            },
        );
        let row = |v: &str| {
            [("label".into(), Value::Text(v.into()))]
                .into_iter()
                .collect::<Row>()
        };
        t.data = Some(TableData {
            mode: DataMode::Exact,
            rows: [
                (RowKey::from("a"), row("中")),
                (RowKey::from("b"), row("?")),
            ]
            .into_iter()
            .collect(),
        });
        let declared_ids = mint_ids(&declared, &ids, &[]);
        plan(&start.schema, &ids, &declared, &declared_ids)
    };
    let utf8 = probe_counts(
        &mut db.conn,
        &declare(Some("Latin1_General_100_CI_AS_SC_UTF8")),
    )
    .await;
    // Negative: under the legacy default the engine itself reads both as `?`,
    // and both rows are counted.
    let legacy = probe_counts(&mut db.conn, &declare(None)).await;
    db.drop().await;
    let collisions = |counts: &[(String, i32)]| {
        counts
            .iter()
            .find(|(d, _)| d.contains("uq_t_label"))
            .unwrap_or_else(|| panic!("no probe for uq_t_label in {counts:?}"))
            .1
    };
    assert_eq!(collisions(&utf8), 0, "{utf8:?}");
    assert_eq!(collisions(&legacy), 2, "{legacy:?}");
}

/// A UTF-8 `varchar` cell on a database whose default is a legacy code page is
/// compared under the column's own collation wherever a literal is converted
/// into it (#1247 review): the insert's guard holding it to its `N'中'`
/// default, the read-back asking whether it stands at that default, and the
/// update's guard across the retype that made the column UTF-8. Under the
/// database default each of those reads `中` as `?`, and the first and last
/// refuse the valid plan while the second reports drift nobody made.
#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn a_literal_is_converted_under_the_utf8_column_it_is_compared_with() {
    use pbps_model::{DataMode, Row, RowKey, TableData, Value};
    const UTF8: &str = "Latin1_General_100_CI_AS_SC_UTF8";
    let declare = |label: &str, note: &str| {
        let mut t = Table::default();
        t.columns
            .insert("code".into(), Column::new(ty("varchar(20)")).not_null());
        let mut label_column = Column::new(ty(label));
        if label.starts_with("varchar") {
            label_column.collation = Some(pbps_model::Collation::new(UTF8));
        }
        t.columns.insert("label".into(), label_column);
        t.columns
            .insert("note".into(), Column::new(ty("nvarchar(50)")));
        let mut tag = Column::new(ty("varchar(10)"));
        tag.collation = Some(pbps_model::Collation::new(UTF8));
        tag.value_source = pbps_model::ValueSource::Default("(N'中')".into());
        t.columns.insert("tag".into(), tag);
        t.primary_key = Some(PrimaryKey {
            name: None,
            columns: vec!["code".into()],
            storage_parameters: Default::default(),
            filegroup: None,
        });
        // `tag` left to its default.
        t.data = Some(TableData {
            mode: DataMode::Exact,
            rows: [(
                RowKey::from("k"),
                [
                    ("label".into(), Value::Text("中".into())),
                    ("note".into(), Value::Text(note.into())),
                ]
                .into_iter()
                .collect::<Row>(),
            )]
            .into_iter()
            .collect(),
        });
        let mut s = Schema::default();
        s.tables.insert(TableName::new("dbo", "t"), t);
        s
    };
    let mut db = TestDb::create_collated("coll_lent", "SQL_Latin1_General_CP1_CI_AS").await;

    let first = declare("nvarchar(10)", "first");
    let ids = mint_ids(&first, &IdsFile::default(), &[]);
    let inserted = try_apply(
        &mut db.conn,
        &plan(&Schema::default(), &IdsFile::default(), &first, &ids),
    )
    .await;

    let scopes = first.data_scopes();
    let read: std::collections::BTreeMap<TableName, pbps_model::RowScope> = scopes
        .iter()
        .map(|(n, s)| (n.clone(), s.rows_to_read()))
        .collect();
    let live = pbps_mssql::catalog::introspect(&mut db.conn)
        .await
        .expect("introspect")
        .schema;
    let observed = pbps_mssql::catalog::read_rows(&mut db.conn, &live, &read)
        .await
        .expect("read rows");
    let live = live.with_observed_rows(&observed, &scopes, &first).unwrap();

    let second = declare("varchar(10)", "second");
    let second_ids = mint_ids(&second, &ids, &[]);
    let updated = try_apply(&mut db.conn, &plan(&first, &ids, &second, &second_ids)).await;
    let rows = db
        .conn
        .query(
            "SELECT COUNT(*) FROM dbo.t WHERE label = N'中' AND tag = N'中' AND note = N'second';",
        )
        .await
        .expect("count");
    let stored: i32 = rows[0].try_get_at(0).unwrap().unwrap();
    db.drop().await;

    inserted.unwrap_or_else(|e| panic!("the insert was refused: {e}"));
    assert_eq!(
        live.tables[&TableName::new("dbo", "t")].data,
        first.tables[&TableName::new("dbo", "t")].data,
        "a cell at its default read back as another value"
    );
    updated.unwrap_or_else(|e| panic!("the update across the retype was refused: {e}"));
    assert_eq!(stored, 1);
}

/// A foreign key between two tables this plan creates is probed under the
/// collation both declare, not the database's (#1247 review). On a
/// case-sensitive database with case-insensitive key columns, a child `a`
/// has its parent in `A`, as the created key will agree.
#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn a_key_between_created_tables_is_probed_under_their_declared_collation() {
    use pbps_model::{DataMode, Row, RowKey, TableData, Value};
    let mut db = TestDb::create_collated("coll_created", "Latin1_General_CS_AS").await;
    let declare = |collation: Option<&str>| {
        let column = || {
            let mut c = Column::new(ty("varchar(10)")).not_null();
            c.collation = collation.map(pbps_model::Collation::new);
            c
        };
        let mut parent = Table::default();
        parent.columns.insert("code".into(), column());
        parent.primary_key = Some(PrimaryKey {
            name: None,
            columns: vec!["code".into()],
            storage_parameters: Default::default(),
            filegroup: None,
        });
        parent.data = Some(TableData {
            mode: DataMode::Exact,
            rows: [(RowKey::from("A"), Row::default())].into_iter().collect(),
        });
        let mut child = Table::default();
        child
            .columns
            .insert("id".into(), Column::new(ty("int")).not_null());
        child.columns.insert("code".into(), column());
        child.primary_key = Some(PrimaryKey {
            name: None,
            columns: vec!["id".into()],
            storage_parameters: Default::default(),
            filegroup: None,
        });
        child.foreign_keys.insert(
            "fk_c_p".into(),
            ForeignKey {
                columns: vec!["code".into()],
                references_table: TableName::new("dbo", "p"),
                references_columns: vec!["code".into()],
                on_delete: ReferentialAction::NoAction,
                on_update: ReferentialAction::NoAction,
            },
        );
        child.data = Some(TableData {
            mode: DataMode::Exact,
            rows: [(
                RowKey::from("1"),
                [("code".into(), Value::Text("a".into()))]
                    .into_iter()
                    .collect::<Row>(),
            )]
            .into_iter()
            .collect(),
        });
        let mut s = Schema::default();
        s.tables.insert(TableName::new("dbo", "p"), parent);
        s.tables.insert(TableName::new("dbo", "c"), child);
        let ids = mint_ids(&s, &IdsFile::default(), &[]);
        plan(&Schema::default(), &IdsFile::default(), &s, &ids)
    };
    let insensitive = declare(Some("Latin1_General_CI_AS"));
    let counts = probe_counts(&mut db.conn, &insensitive).await;
    // Negative: under the case-sensitive default, `a` has no parent.
    let sensitive = probe_counts(&mut db.conn, &declare(None)).await;
    let applied = try_apply(&mut db.conn, &insensitive).await;
    db.drop().await;
    let orphans = |counts: &[(String, i32)]| {
        counts
            .iter()
            .find(|(d, _)| d.contains("fk_c_p"))
            .unwrap_or_else(|| panic!("no probe for fk_c_p in {counts:?}"))
            .1
    };
    assert_eq!(orphans(&counts), 0, "{counts:?}");
    assert_eq!(orphans(&sensitive), 1, "{sensitive:?}");
    applied.unwrap_or_else(|e| panic!("the engine refused the plan the probe passed: {e}"));
}

/// A column that changes type and keeps a named collation is probed under
/// it (#1247 review): a UTF-8 `nvarchar` becoming a UTF-8 `varchar` holds the
/// `中` a planned update writes, where a conversion under the legacy default
/// makes it `?` and a collision with the stored `?`.
#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn a_retype_that_keeps_its_collation_is_probed_under_it() {
    use pbps_model::{DataMode, Row, RowKey, TableData, Value};
    const UTF8: &str = "Latin1_General_100_CI_AS_SC_UTF8";
    let mut db = TestDb::create_collated("coll_kept", "SQL_Latin1_General_CP1_CI_AS").await;
    db.conn
        .execute(&format!(
            "CREATE TABLE dbo.t (id int NOT NULL CONSTRAINT pk_t PRIMARY KEY,
                                 n nvarchar(10) COLLATE {UTF8} NULL CONSTRAINT uq_t_n UNIQUE);
             INSERT dbo.t VALUES (1, N'a'), (2, N'?');"
        ))
        .await
        .expect("create");
    let mut start = pbps_mssql::catalog::introspect(&mut db.conn)
        .await
        .expect("introspect")
        .schema;
    let rows = |one: &str| TableData {
        mode: DataMode::Exact,
        rows: [("1", one), ("2", "?")]
            .into_iter()
            .map(|(k, n)| {
                (
                    RowKey::from(k),
                    [("n".into(), Value::Text(n.into()))]
                        .into_iter()
                        .collect::<Row>(),
                )
            })
            .collect(),
    };
    let t = TableName::new("dbo", "t");
    start.tables.get_mut(&t).unwrap().data = Some(rows("a"));
    let ids = mint_ids(&start, &IdsFile::default(), &[]);
    let declare = |one: &str| {
        let mut declared = start.clone();
        let table = declared.tables.get_mut(&t).unwrap();
        table.columns.get_mut("n").unwrap().ty = ty("varchar(10)");
        table.data = Some(rows(one));
        plan(&start, &ids, &declared, &ids)
    };
    let kept = declare("中");
    let counts = probe_counts(&mut db.conn, &kept).await;
    // Negative: a planned `?` beside the stored one is a real collision.
    let duplicate = probe_counts(&mut db.conn, &declare("?")).await;
    let applied = try_apply(&mut db.conn, &kept).await;
    db.drop().await;
    let collisions = |counts: &[(String, i32)]| {
        counts
            .iter()
            .find(|(d, _)| d.contains("uq_t_n"))
            .unwrap_or_else(|| panic!("no probe for uq_t_n in {counts:?}"))
            .1
    };
    assert_eq!(collisions(&counts), 0, "{counts:?}");
    assert_eq!(collisions(&duplicate), 2, "{duplicate:?}");
    applied.unwrap_or_else(|e| panic!("the engine refused the plan the probe passed: {e}"));
}

/// A default is assigned under the collation of the column it fills
/// (#1247 review): a UTF-8 column added with `DEFAULT N'中'` backfills the row
/// already in the table with `中`, which the new UTF-8 parent holds, where a
/// conversion under the legacy default first would have made it `?`.
#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn an_added_column_s_default_is_assigned_under_its_collation() {
    use pbps_model::{DataMode, Row, RowKey, TableData};
    const UTF8: &str = "Latin1_General_100_CI_AS_SC_UTF8";
    let mut db = TestDb::create_collated("coll_backfill", "SQL_Latin1_General_CP1_CI_AS").await;
    db.conn
        .execute(
            "CREATE TABLE dbo.c (id int NOT NULL CONSTRAINT pk_c PRIMARY KEY);
             INSERT dbo.c VALUES (1);",
        )
        .await
        .expect("create");
    let start = pbps_mssql::catalog::introspect(&mut db.conn)
        .await
        .expect("introspect");
    let ids = mint_ids(&start.schema, &IdsFile::default(), &[]);
    let declare = |parent_key: &str| {
        let mut declared = start.schema.clone();
        let mut parent = Table::default();
        let mut code = Column::new(ty("varchar(10)")).not_null();
        code.collation = Some(pbps_model::Collation::new(UTF8));
        parent.columns.insert("code".into(), code);
        parent.primary_key = Some(PrimaryKey {
            name: None,
            columns: vec!["code".into()],
            storage_parameters: Default::default(),
            filegroup: None,
        });
        parent.data = Some(TableData {
            mode: DataMode::Exact,
            rows: [(RowKey::from(parent_key), Row::default())]
                .into_iter()
                .collect(),
        });
        declared.tables.insert(TableName::new("dbo", "p"), parent);
        let child = declared
            .tables
            .get_mut(&TableName::new("dbo", "c"))
            .unwrap();
        let mut reference = Column::new(ty("varchar(10)")).not_null();
        reference.collation = Some(pbps_model::Collation::new(UTF8));
        reference.value_source = pbps_model::ValueSource::Default("(N'中')".into());
        child.columns.insert("code".into(), reference);
        child.foreign_keys.insert(
            "fk_c_p".into(),
            ForeignKey {
                columns: vec!["code".into()],
                references_table: TableName::new("dbo", "p"),
                references_columns: vec!["code".into()],
                on_delete: ReferentialAction::NoAction,
                on_update: ReferentialAction::NoAction,
            },
        );
        let declared_ids = mint_ids(&declared, &ids, &[]);
        plan(&start.schema, &ids, &declared, &declared_ids)
    };
    let matching = declare("中");
    let counts = probe_counts(&mut db.conn, &matching).await;
    // Negative: a parent that does not hold the default leaves the row an
    // orphan.
    let missing = probe_counts(&mut db.conn, &declare("x")).await;
    let applied = try_apply(&mut db.conn, &matching).await;
    db.drop().await;
    let orphans = |counts: &[(String, i32)]| {
        counts
            .iter()
            .find(|(d, _)| d.contains("fk_c_p"))
            .unwrap_or_else(|| panic!("no probe for fk_c_p in {counts:?}"))
            .1
    };
    assert_eq!(orphans(&counts), 0, "{counts:?}");
    assert_eq!(orphans(&missing), 1, "{missing:?}");
    applied.unwrap_or_else(|e| panic!("the engine refused the plan the probe passed: {e}"));
}

/// A declared value in a UTF-8 `varchar` column on a database whose default
/// is a legacy code page is spelled as the column stores it, not as the
/// default would: `中` is not reported as misspelt (#1247 review).
#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn a_value_is_spelled_under_its_columns_collation() {
    use pbps_model::{DataMode, Row, RowKey, TableData, Value};
    let mut db = TestDb::create_collated("coll_spell", "SQL_Latin1_General_CP1_CI_AS").await;
    let mut t = Table::default();
    t.columns
        .insert("code".into(), Column::new(ty("varchar(10)")).not_null());
    let mut label = Column::new(ty("varchar(10)"));
    label.collation = Some(pbps_model::Collation::new(
        "Latin1_General_100_CI_AS_SC_UTF8",
    ));
    t.columns.insert("label".into(), label);
    t.primary_key = Some(PrimaryKey {
        name: None,
        columns: vec!["code".into()],
        storage_parameters: Default::default(),
        filegroup: None,
    });
    t.data = Some(TableData {
        mode: DataMode::Exact,
        rows: [(
            RowKey::from("k"),
            [("label".into(), Value::Text("中".into()))]
                .into_iter()
                .collect::<Row>(),
        )]
        .into_iter()
        .collect(),
    });
    let mut schema = Schema::default();
    schema.tables.insert(TableName::new("dbo", "t"), t.clone());
    let spellings = pbps_mssql::catalog::misspelt(&mut db.conn, &schema, &Default::default())
        .await
        .expect("ask the engine");
    // Negative: the same value in a column under the legacy default is `?`.
    let mut plain = t;
    plain.columns.get_mut("label").unwrap().collation = None;
    let mut schema = Schema::default();
    schema.tables.insert(TableName::new("dbo", "t"), plain);
    let legacy = pbps_mssql::catalog::misspelt(&mut db.conn, &schema, &Default::default())
        .await
        .expect("ask the engine");
    db.drop().await;
    assert!(spellings.misspelt.is_empty(), "{:?}", spellings.misspelt);
    assert_eq!(legacy.misspelt.len(), 1, "{:?}", legacy.misspelt);
}

/// DEC-1883.1: a date is taken as the one value it reads only once every
/// `DATEFORMAT` and, where it names a month, every language has been asked.
/// Under a `polski` session `28 listopad 2018` reads as November, and as
/// October under `hrvatski`, which no `DATEFORMAT` shows; `01/02/2026`
/// differs between `mdy` and `dmy`. Both are reported with the other reading
/// and left out of `misspelt`, while `20260201` reads one way everywhere and
/// is handed back with its reading. The contrasts leave the session as it
/// came.
#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn a_date_read_differently_by_another_language_or_order_is_ambiguous() {
    use pbps_model::{DataMode, Row, RowKey, TableData, Value};
    let mut db = TestDb::create("temporal_lang").await;
    let mut t = Table::default();
    t.columns
        .insert("code".into(), Column::new(ty("varchar(10)")).not_null());
    t.columns.insert("d".into(), Column::new(ty("date")));
    t.primary_key = Some(PrimaryKey {
        name: None,
        columns: vec!["code".into()],
        storage_parameters: Default::default(),
        filegroup: None,
    });
    let row = |d: &str| {
        [("d".into(), Value::Text(d.into()))]
            .into_iter()
            .collect::<Row>()
    };
    t.data = Some(TableData {
        mode: DataMode::Exact,
        rows: [
            (RowKey::from("named"), row("28 listopad 2018")),
            (RowKey::from("ordered"), row("01/02/2026")),
            (RowKey::from("plain"), row("20260201")),
        ]
        .into_iter()
        .collect(),
    });
    let mut schema = Schema::default();
    schema.tables.insert(TableName::new("dbo", "t"), t);
    db.conn
        .execute("SET LANGUAGE N'polski';")
        .await
        .expect("set the session language");
    let found = pbps_mssql::catalog::misspelt(&mut db.conn, &schema, &Default::default())
        .await
        .expect("ask the engine");
    let left = db
        .conn
        .query("SELECT @@LANGUAGE;")
        .await
        .expect("read the session language");
    let language: Option<&str> = left[0].try_get_at(0).expect("a language");
    let language = language.map(str::to_owned);
    db.drop().await;

    let ambiguous = &found.ambiguous;
    let read_also = |declared: &str, pinned: &str, other: &str, under: &str| {
        ambiguous.iter().any(|a| {
            a.declared == declared
                && a.pinned.as_deref() == Some(pinned)
                && a.otherwise.iter().any(|(r, u)| r == other && u == under)
        })
    };
    assert!(
        read_also(
            "28 listopad 2018",
            "2018-11-28",
            "2018-10-28",
            "LANGUAGE hrvatski"
        ),
        "{ambiguous:?}"
    );
    // `polski` reads day first.
    assert!(
        read_also("01/02/2026", "2026-02-01", "2026-01-02", "DATEFORMAT mdy"),
        "{ambiguous:?}"
    );
    // Negative: one reading everywhere is not ambiguous, and is handed back.
    assert!(
        !ambiguous.iter().any(|a| a.declared == "20260201"),
        "{ambiguous:?}"
    );
    let misspelt: Vec<(&str, Option<&str>, bool)> = found
        .misspelt
        .iter()
        .map(|m| (m.declared.as_str(), m.canonical.as_deref(), m.temporal))
        .collect();
    assert_eq!(misspelt, [("20260201", Some("2026-02-01"), true)]);
    assert_eq!(language.as_deref(), Some("polski"));
}

/// A collation the server lacks is named before any statement runs, and a
/// known one in another case is not (#1175).
#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn an_unknown_collation_is_named_before_it_is_used() {
    let mut conn = connect_live(&conn_str()).await.expect("connect");
    let unknown = pbps_mssql::catalog::unknown_collations(
        &mut conn,
        &[
            "latin1_general_cs_as".to_owned(),
            "No_Such_Collation".to_owned(),
        ],
    )
    .await
    .expect("ask");
    // Asked on a database whose default folds `i` to `İ` (#1247 review):
    // uppercased under that default, `latin1_general_ci_as` matched nothing.
    let mut db = TestDb::create_collated("coll_tr", "Turkish_100_CI_AS").await;
    let turkish = pbps_mssql::catalog::unknown_collations(
        &mut db.conn,
        &[
            "latin1_general_ci_as".to_owned(),
            "No_Such_Collation".to_owned(),
        ],
    )
    .await;
    db.drop().await;
    assert_eq!(unknown, ["No_Such_Collation"]);
    assert_eq!(turkish.expect("ask"), ["No_Such_Collation"]);
}

/// A key of a type with no collation is grouped without one: `COLLATE` on a
/// `decimal` or an `int` expression is 447, so a probe that appended one threw
/// instead of counting (#1247 review). Once as a declared `decimal` key, whose
/// spellings are asked about, and once as a collated `varchar` key retyped to
/// `int`, which gives its collation up rather than moving it.
#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn a_key_of_a_type_with_no_collation_is_grouped_without_one() {
    use pbps_model::{DataMode, RowKey, TableData};
    let mut db = TestDb::create("coll_nokey").await;

    let decimal_keyed = |keys: &[&str]| {
        let mut t = Table::default();
        t.columns
            .insert("code".into(), Column::new(ty("decimal(5,2)")).not_null());
        t.primary_key = Some(PrimaryKey {
            name: None,
            columns: vec!["code".into()],
            storage_parameters: Default::default(),
            filegroup: None,
        });
        t.data = Some(TableData {
            mode: DataMode::Exact,
            rows: keys
                .iter()
                .map(|k| (RowKey::from(*k), Default::default()))
                .collect(),
        });
        let mut s = Schema::default();
        s.tables.insert(TableName::new("dbo", "d"), t);
        s
    };
    let distinct = pbps_mssql::catalog::misspelt(
        &mut db.conn,
        &decimal_keyed(&["1.5", "2.5"]),
        &Default::default(),
    )
    .await;
    // Negative: two spellings of one decimal are still one key.
    let colliding = pbps_mssql::catalog::misspelt(
        &mut db.conn,
        &decimal_keyed(&["1.5", "1.50"]),
        &Default::default(),
    )
    .await;

    db.conn
        .execute(
            "CREATE TABLE dbo.r (id int NOT NULL CONSTRAINT pk_r PRIMARY KEY,
                                 n varchar(10) COLLATE Latin1_General_CS_AS NULL
                                   CONSTRAINT uq_r_n UNIQUE);
             INSERT dbo.r VALUES (1, '1'), (2, '2');",
        )
        .await
        .expect("create");
    let start = pbps_mssql::catalog::introspect(&mut db.conn)
        .await
        .expect("introspect");
    let ids = mint_ids(&start.schema, &IdsFile::default(), &[]);
    let mut declared = start.schema.clone();
    let n = declared
        .tables
        .get_mut(&TableName::new("dbo", "r"))
        .unwrap()
        .columns
        .get_mut("n")
        .unwrap();
    n.ty = ty("int");
    n.collation = None;
    let step = plan(&start.schema, &ids, &declared, &ids);
    let clean = probe_counts(&mut db.conn, &step).await;
    // Negative: `01` becomes the `1` another row already holds.
    db.conn
        .execute("UPDATE dbo.r SET n = '01' WHERE id = 2;")
        .await
        .unwrap();
    let dup = probe_counts(&mut db.conn, &step).await;
    db.drop().await;

    let distinct = distinct.unwrap_or_else(|e| panic!("the decimal key was not asked about: {e}"));
    assert!(distinct.conflicts.is_empty(), "{:?}", distinct.conflicts);
    let colliding =
        colliding.unwrap_or_else(|e| panic!("the decimal key was not asked about: {e}"));
    assert_eq!(colliding.conflicts.len(), 1, "{:?}", colliding.conflicts);
    let collisions = |counts: &[(String, i32)]| {
        counts
            .iter()
            .find(|(d, _)| d.contains("uq_r_n"))
            .unwrap_or_else(|| panic!("no probe for uq_r_n in {counts:?}"))
            .1
    };
    assert_eq!(collisions(&clean), 0, "{clean:?}");
    assert_eq!(collisions(&dup), 2, "{dup:?}");
}

/// A key the plan adds as the clustered index spells `CLUSTERED`, so a
/// clustered index nobody declared stops the plan instead of turning the key
/// nonclustered underneath it. Measured before the keyword was spelled: the
/// same `PRIMARY KEY` beside an existing clustered index was created
/// silently as `type = 2`, and the recording said the key was clustered.
#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn a_clustered_key_meeting_an_undeclared_clustered_index_is_refused() {
    let mut db = TestDb::create("stray1178").await;
    db.conn
        .execute(
            "CREATE TABLE dbo.s (id int NOT NULL, v int NULL);
             CREATE CLUSTERED INDEX cx_stray ON dbo.s (v);",
        )
        .await
        .expect("create a table with a stray clustered index");
    let table: TableName = "dbo.s".parse().unwrap();
    let cs = pbps_model::ChangeSet {
        changes: vec![pbps_model::PlannedChange::new(
            pbps_model::Change::Constraint(pbps_model::ConstraintChange::SetPrimaryKey {
                table: table.clone(),
                from: None,
                to: Some(PrimaryKey {
                    name: Some("pk_s".into()),
                    columns: vec!["id".into()],
                    storage_parameters: Default::default(),
                    filegroup: None,
                }),
                nonclustered: false,
            }),
        )],
    };
    let refused = try_apply(&mut db.conn, &cs).await;
    let types = index_types(&mut db.conn, "dbo.s").await;
    db.drop().await;
    let e = refused.expect_err("a second clustered index is refused");
    assert!(
        e.contains("1902") || e.contains("more than one clustered index"),
        "{e}"
    );
    assert!(!types.contains_key("pk_s"), "{types:?}");
}

/// Moving the clustered index between the key, a UNIQUE constraint, an
/// index and none, on populated tables with a foreign key into the key: each
/// step is planned from the read-back, applied in one transaction, keeps
/// every row and the foreign key, and leaves nothing to plan.
#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn the_clustered_index_moves_between_objects_and_keeps_the_rows() {
    let mut db = TestDb::create("move1178").await;
    db.conn
        .execute(
            "CREATE TABLE dbo.p (
                 id int NOT NULL CONSTRAINT pk_p PRIMARY KEY,
                 code int NOT NULL CONSTRAINT uq_p_code UNIQUE,
                 v int NULL
             );
             CREATE INDEX ix_p_v ON dbo.p (v);
             CREATE TABLE dbo.q (
                 id int NOT NULL CONSTRAINT pk_q PRIMARY KEY,
                 p_id int NOT NULL CONSTRAINT fk_q_p REFERENCES dbo.p (id)
             );
             INSERT dbo.p VALUES (1, 10, 100), (2, 20, 200), (3, 30, 300);
             INSERT dbo.q VALUES (1, 1), (2, 3);",
        )
        .await
        .expect("create populated tables");
    let start = pbps_mssql::catalog::introspect(&mut db.conn)
        .await
        .expect("introspect");
    let ids = mint_ids(&start.schema, &IdsFile::default(), &[]);
    let p: TableName = "dbo.p".parse().unwrap();
    let mut current = start.schema.clone();
    let mut seen = Vec::new();
    for (layout, expected) in [
        (
            Some(Clustered::Index("ix_p_v".into())),
            [("ix_p_v", 1), ("pk_p", 2), ("uq_p_code", 2)],
        ),
        (
            Some(Clustered::Heap),
            [("ix_p_v", 2), ("pk_p", 2), ("uq_p_code", 2)],
        ),
        (
            Some(Clustered::Unique("uq_p_code".into())),
            [("ix_p_v", 2), ("pk_p", 2), ("uq_p_code", 1)],
        ),
        (None, [("ix_p_v", 2), ("pk_p", 1), ("uq_p_code", 2)]),
    ] {
        let mut declared = start.schema.clone();
        declared.tables.get_mut(&p).unwrap().clustered = layout.clone();
        let step = plan(&current, &ids, &declared, &ids);
        assert!(!step.changes.is_empty(), "{layout:?}");
        try_apply(&mut db.conn, &step)
            .await
            .unwrap_or_else(|e| panic!("{layout:?} refused: {e}"));
        let read = pbps_mssql::catalog::introspect(&mut db.conn)
            .await
            .expect("introspect after the step");
        assert_eq!(read.schema, declared, "{layout:?}");
        assert!(
            plan(&read.schema, &ids, &declared, &ids).changes.is_empty(),
            "{layout:?}"
        );
        let types = index_types(&mut db.conn, "dbo.p").await;
        let types: Vec<_> = types
            .iter()
            .filter(|(n, _)| n.as_str() != "(heap)")
            .map(|(n, t)| (n.as_str().to_owned(), *t))
            .collect();
        assert_eq!(
            types,
            expected
                .iter()
                .map(|(n, t)| (n.to_string(), *t))
                .collect::<Vec<_>>(),
            "{layout:?}"
        );
        let rows = db
            .conn
            .query("SELECT (SELECT COUNT(*) FROM dbo.p) AS p, (SELECT COUNT(*) FROM dbo.q) AS q")
            .await
            .unwrap();
        seen.push((
            rows[0].try_get::<i32>("p").unwrap(),
            rows[0].try_get::<i32>("q").unwrap(),
        ));
        current = read.schema;
    }
    // The referencing table's key survived every rebuild of the one it
    // points at, still enforced.
    let orphan = db.conn.execute("INSERT dbo.q VALUES (9, 99);").await;
    db.drop().await;
    assert_eq!(seen, vec![(Some(3), Some(2)); 4]);
    assert!(orphan.is_err(), "fk_q_p no longer enforced");
    assert!(
        current.tables[&TableName::new("dbo", "q")]
            .foreign_keys
            .contains_key("fk_q_p")
    );
}

/// A versioned pair the reader cannot hold stays out, its history with it,
/// and so does everything bound to either; a period with versioning off is
/// held, and its old history is an ordinary table (#1176).
#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn temporal_tables_and_their_history_are_not_pulled_as_ordinary_tables() {
    let mut db = TestDb::create("temporal").await;
    db.conn
        .execute(
            "CREATE TABLE dbo.plain (
             id int NOT NULL,
             versioned_id int NULL
         );
         CREATE TABLE dbo.versioned (
             id int NOT NULL PRIMARY KEY,
             valid_from datetime2 GENERATED ALWAYS AS ROW START NOT NULL,
             valid_to datetime2 GENERATED ALWAYS AS ROW END NOT NULL,
             PERIOD FOR SYSTEM_TIME (valid_from, valid_to)
         ) WITH (SYSTEM_VERSIONING = ON (HISTORY_TABLE = dbo.versioned_history));
         -- A history layout of its own leaves the pair out (#1176).
         CREATE INDEX ix_extra ON dbo.versioned_history (id);
         CREATE TABLE dbo.disabled (
             id int NOT NULL PRIMARY KEY,
             valid_from datetime2 GENERATED ALWAYS AS ROW START NOT NULL,
             valid_to datetime2 GENERATED ALWAYS AS ROW END NOT NULL,
             PERIOD FOR SYSTEM_TIME (valid_from, valid_to)
         ) WITH (SYSTEM_VERSIONING = ON (HISTORY_TABLE = dbo.disabled_history));
         ALTER TABLE dbo.disabled SET (SYSTEM_VERSIONING = OFF);
         ALTER TABLE dbo.plain ADD CONSTRAINT fk_plain_versioned
             FOREIGN KEY (versioned_id) REFERENCES dbo.versioned(id);",
        )
        .await
        .expect("create temporal table and history");
    for (view, source) in [
        ("v_versioned", "versioned"),
        ("v_versioned_chain", "v_versioned"),
    ] {
        db.conn
            .execute(&format!(
                "CREATE VIEW dbo.{view} AS SELECT id FROM dbo.{source};"
            ))
            .await
            .expect("create temporal-dependent view");
    }
    db.conn
        .execute(
            "CREATE TRIGGER dbo.tr_v_versioned_chain ON dbo.v_versioned_chain
             INSTEAD OF INSERT AS SELECT 1;",
        )
        .await
        .expect("create trigger on temporal-dependent view");
    for definition in [
        "CREATE FUNCTION dbo.fn_versioned() RETURNS int WITH SCHEMABINDING
         AS BEGIN RETURN (SELECT MAX(id) FROM dbo.versioned); END;",
        "CREATE FUNCTION dbo.tf_versioned() RETURNS @rows TABLE (id int)
         WITH SCHEMABINDING AS BEGIN
         INSERT @rows SELECT id FROM dbo.versioned; RETURN; END;",
    ] {
        db.conn
            .execute(definition)
            .await
            .expect("create schema-bound temporal-dependent function");
    }
    db.conn
        .execute(
            "ALTER TABLE dbo.plain ADD CONSTRAINT df_plain_temporal_fn
             DEFAULT dbo.fn_versioned() FOR versioned_id;
             ALTER TABLE dbo.plain ADD CONSTRAINT ck_plain_temporal_fn
             CHECK (dbo.fn_versioned() >= 0);",
        )
        .await
        .expect("create constraints calling omitted function");
    for table in ["versioned", "disabled", "plain"] {
        db.conn
            .execute(&format!(
                "CREATE TRIGGER dbo.tr_{table} ON dbo.{table} AFTER INSERT AS SELECT 1;"
            ))
            .await
            .expect("create trigger");
    }
    let pulled = pbps_mssql::catalog::introspect(&mut db.conn)
        .await
        .expect("introspect temporal catalog");
    db.drop().await;

    // A period with versioning off is held since #1176; its old history is
    // an ordinary table.
    assert_eq!(pulled.schema.tables.len(), 3);
    assert_eq!(
        pulled.schema.tables[&TableName::new("dbo", "disabled")]
            .system_time
            .as_ref()
            .map(|st| st.versioning.is_none()),
        Some(true)
    );
    assert!(
        pulled
            .schema
            .tables
            .contains_key(&TableName::new("dbo", "plain"))
    );
    assert!(
        pulled
            .schema
            .tables
            .contains_key(&TableName::new("dbo", "disabled_history"))
    );
    // With versioning off, the history is an ordinary table, and the
    // clustered index the engine gave it is declared as its layout (#1178)
    // rather than reported, as it was when clustered indexes were
    // unmodelled.
    let history = &pulled.schema.tables[&TableName::new("dbo", "disabled_history")];
    assert!(
        matches!(&history.clustered, Some(Clustered::Index(n)) if history.indexes.contains_key(n)),
        "{history:?}"
    );
    assert_eq!(pulled.limitations.len(), 5, "{:?}", pulled.limitations);
    let modules: Vec<String> = pulled
        .schema
        .modules
        .keys()
        .map(|id| id.raw().to_string())
        .collect();
    assert_eq!(modules, ["dbo.disabled.tr_disabled", "dbo.plain.tr_plain"]);
    assert_eq!(pulled.unmanaged_modules.len(), 6);
    assert!(pulled.unmanaged_modules.iter().any(|module| {
        module.target.object_name() == TableName::new("dbo", "tr_versioned")
            && module.why.contains("system versioning")
    }));
    for view in ["v_versioned", "v_versioned_chain"] {
        assert!(pulled.unmanaged_modules.iter().any(|module| {
            module.target.object_name() == TableName::new("dbo", view)
                && module.why.contains("create-time-bound dependency")
        }));
    }
    assert!(pulled.unmanaged_modules.iter().any(|module| {
        module.target.object_name() == TableName::new("dbo", "tr_v_versioned_chain")
            && module.why.contains("another omitted module")
    }));
    for function in ["fn_versioned", "tf_versioned"] {
        assert!(pulled.unmanaged_modules.iter().any(|module| {
            module.target.object_name() == TableName::new("dbo", function)
                && module.why.contains("create-time-bound dependency")
        }));
    }
    for name in ["versioned", "versioned_history"] {
        assert!(
            pulled.limitations.iter().any(|l| {
                l.target.object_name() == TableName::new("dbo", name)
                    && l.detail.contains("history table")
            }),
            "{:?}",
            pulled.limitations
        );
    }
    assert!(pulled.limitations.iter().any(|limitation| {
        limitation.target.object_name() == TableName::new("dbo", "plain")
            && limitation.detail.contains("fk_plain_versioned")
            && limitation.detail.contains("dbo.versioned")
    }));
    assert!(pulled.limitations.iter().any(|limitation| {
        limitation.target.object_name() == TableName::new("dbo", "plain")
            && limitation.detail.contains("ck_plain_temporal_fn")
            && limitation.detail.contains(
                "omitted temporal, ledger, partitioned or unreadable-placement object or module",
            )
    }));
    assert!(pulled.limitations.iter().any(|limitation| {
        limitation.target.object_name() == TableName::new("dbo", "plain")
            && limitation.detail.contains("df_plain_temporal_fn")
            && limitation.detail.contains(
                "omitted temporal, ledger, partitioned or unreadable-placement object or module",
            )
    }));
    assert!(
        pulled.schema.tables[&TableName::new("dbo", "plain")]
            .foreign_keys
            .is_empty()
    );
    assert!(
        pulled.schema.tables[&TableName::new("dbo", "plain")]
            .checks
            .is_empty()
    );
    assert_eq!(
        pulled.schema.tables[&TableName::new("dbo", "plain")].columns["versioned_id"].value_source,
        pbps_model::ValueSource::None
    );
}

/// A columnstore or XML index has the same catalog shape as a rowstore one and
/// is not `type = 1`, so the clustered flag alone called it an ordinary index
/// and `pull` wrote it into the declarations as one — bootstrapping a B-tree
/// where the database had a columnstore, or a `CREATE INDEX` the engine cannot
/// run. The engine is asked here because the shape of the catalog rows these
/// indexes produce is the whole question (issue #89).
#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn an_index_whose_physical_kind_the_model_cannot_hold_is_never_adopted_as_a_plain_one() {
    let mut db = TestDb::create("kinds").await;
    db.conn
        .execute(
            "CREATE TABLE dbo.wide (id int NOT NULL, note nvarchar(50) NULL);
             CREATE NONCLUSTERED COLUMNSTORE INDEX ncci_wide ON dbo.wide (id, note);
             CREATE INDEX ix_wide_note ON dbo.wide (note);",
        )
        .await
        .expect("create wide");
    db.conn
        .execute(
            "CREATE TABLE dbo.archive (id int NOT NULL, note nvarchar(50) NULL);
             CREATE CLUSTERED COLUMNSTORE INDEX cci_archive ON dbo.archive;",
        )
        .await
        .expect("create archive");
    // The same, with a nonclustered key beside the columnstore (#1209
    // review): declared without it, the key would read as a heap's.
    db.conn
        .execute(
            "CREATE TABLE dbo.keyed_archive (
                 id int NOT NULL CONSTRAINT pk_keyed_archive PRIMARY KEY NONCLUSTERED,
                 note nvarchar(50) NULL
             );
             CREATE CLUSTERED COLUMNSTORE INDEX cci_keyed ON dbo.keyed_archive;",
        )
        .await
        .expect("create keyed archive");
    db.conn
        .execute(
            "CREATE TABLE dbo.docs (
                 id int NOT NULL CONSTRAINT pk_docs PRIMARY KEY CLUSTERED,
                 doc xml NULL
             );
             CREATE PRIMARY XML INDEX pxi_docs ON dbo.docs (doc);",
        )
        .await
        .expect("create docs");

    let pulled = pbps_mssql::catalog::introspect(&mut db.conn)
        .await
        .expect("introspect");
    db.drop().await;

    let indexes = |schema: &str, table: &str| {
        pulled.schema.tables[&TableName::new(schema, table)]
            .indexes
            .keys()
            .map(|name| name.raw().to_owned())
            .collect::<Vec<_>>()
    };
    // The negative case: the one kind the model does hold is still adopted.
    assert_eq!(indexes("dbo", "wide"), ["ix_wide_note"]);
    assert!(indexes("dbo", "archive").is_empty());
    assert!(indexes("dbo", "docs").is_empty());
    let keyed = &pulled.schema.tables[&TableName::new("dbo", "keyed_archive")];
    assert_eq!(keyed.primary_key, None);
    assert_eq!(keyed.clustered, None);
    assert!(
        pulled
            .warnings
            .iter()
            .any(|w| w.contains("pk_keyed_archive") && w.contains("cci_keyed")),
        "{:?}",
        pulled.warnings
    );

    let said = pulled.warnings.join("\n");
    for (name, kind) in [
        ("ncci_wide", "columnstore"),
        ("cci_archive", "columnstore"),
        ("pxi_docs", "XML"),
    ] {
        assert!(
            pulled
                .warnings
                .iter()
                .any(|w| w.contains(name) && w.contains(kind)),
            "{name} was not reported as {kind}: {said}"
        );
    }
}

/// A permission row whose joined securable name is NULL is reported, not
/// dropped (issue #93) — but a grant on a *system* object must not become one
/// of those: its `major_id` is absent from `sys.objects` and present in
/// `sys.all_objects`, so the narrower join called an ordinary
/// `GRANT SELECT ON sys.objects` unnameable, and a reported grant with no
/// target refuses every connected command. The engine is asked because which
/// catalog view holds the row is the whole question.
#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn a_grant_on_a_system_object_is_reported_with_its_name_not_as_unnameable() {
    let mut db = TestDb::create("nameless").await;
    db.conn
        .execute(
            "CREATE TABLE dbo.customer (id int NOT NULL);
             CREATE ROLE app_reader;
             GRANT SELECT ON dbo.customer TO app_reader;
             GRANT SELECT ON OBJECT::sys.objects TO app_reader;",
        )
        .await
        .expect("create the role and its grants");

    let pulled = pbps_mssql::catalog::introspect(&mut db.conn)
        .await
        .expect("introspect");
    db.drop().await;

    let said = format!("{:?}", pulled.unexpressible);
    // The negative case: the ordinary table is adopted either way.
    let targets: Vec<String> = pulled.schema.roles["app_reader"]
        .grants
        .keys()
        .map(|name| name.raw().to_string())
        .collect();
    assert_eq!(targets, ["dbo.customer"], "{said}");
    // The system object is not a table pbps models, so the grant on it is
    // reported rather than adopted — but *with* its target, which is what the
    // managed-set filter needs to discard it as somebody else's object. Named
    // nowhere, it was a targetless report, and those refuse every command.
    let system_grant: Vec<&pbps_mssql::introspect::Unexpressible> = pulled
        .unexpressible
        .iter()
        .filter(|u| {
            u.target
                == Some(pbps_model::GrantTarget::Object(
                    pbps_model::ObjectName::new("sys", "objects"),
                ))
        })
        .collect();
    assert_eq!(system_grant.len(), 1, "{said}");
    assert!(
        !pulled
            .unexpressible
            .iter()
            .any(|u| u.what.contains("cannot name")),
        "a grant the catalog can name was reported as unnameable: {said}"
    );
}

/// ADR-0002: modules are not managed, but a pull that does not even see them
/// tells the user the database is covered when half of it is not.
#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn pull_reads_every_kind_of_module_back() {
    let mut db = TestDb::create("modules").await;
    db.conn
        .execute("CREATE TABLE dbo.t (id int NOT NULL, flag bit NULL);")
        .await
        .expect("create table");
    // Each in its own batch: CREATE VIEW and CREATE PROCEDURE must each begin
    // their own.
    for sql in [
        "CREATE VIEW dbo.v_active AS SELECT id FROM dbo.t WHERE flag = 1;",
        "CREATE PROCEDURE dbo.sp_touch AS SELECT 1;",
        "CREATE FUNCTION dbo.fn_double(@n int) RETURNS int AS BEGIN RETURN @n * 2 END;",
        "CREATE TRIGGER dbo.tr_t ON dbo.t AFTER INSERT AS SELECT 1;",
        // A bound view is managed (DEC-2329.1). Two that cannot be, and must
        // be reported rather than lost: an option the model has no place for,
        // and an encrypted module, which has no readable definition at all.
        "CREATE VIEW dbo.v_bound WITH SCHEMABINDING AS SELECT id FROM dbo.t;",
        "CREATE VIEW dbo.v_meta WITH VIEW_METADATA AS SELECT id FROM dbo.t;",
        "CREATE PROCEDURE dbo.sp_secret WITH ENCRYPTION AS SELECT 1;",
    ] {
        db.conn
            .execute(sql)
            .await
            .unwrap_or_else(|e| panic!("{sql}\n{e}"));
    }

    let pulled = pbps_mssql::catalog::introspect(&mut db.conn)
        .await
        .expect("introspect");
    db.drop().await;

    let mut managed: Vec<String> = pulled
        .schema
        .modules
        .keys()
        .map(|id| id.raw().to_string())
        .collect();
    managed.sort();
    assert_eq!(
        managed,
        [
            "dbo.fn_double",
            "dbo.sp_touch",
            "dbo.t.tr_t",
            "dbo.v_active",
            "dbo.v_bound"
        ],
        "every readable module kind must come back managed, the trigger under its table (ADR-0009 §1)"
    );

    // The body, not the whole CREATE: the prefix is the emitter's, and keeping
    // it would make every declaration compare unequal to the database it came
    // from.
    let view =
        &pulled.schema.modules[&pbps_model::ModuleId::Named(TableName::new("dbo", "v_active"))];
    assert_eq!(view.definition, "SELECT id FROM dbo.t WHERE flag = 1;");
    assert!(!view.options.schemabinding);
    let bound =
        &pulled.schema.modules[&pbps_model::ModuleId::Named(TableName::new("dbo", "v_bound"))];
    assert!(bound.options.schemabinding);
    assert_eq!(bound.definition, "SELECT id FROM dbo.t;");
    // The trigger's table is its key's, not a field beside it (ADR-0009 §1).
    let trigger_id = pbps_model::ModuleId::Trigger {
        on: TableName::new("dbo", "t"),
        name: "tr_t".to_owned(),
    };
    assert!(
        pulled.schema.modules.contains_key(&trigger_id),
        "a pulled trigger is keyed by its table: {:?}",
        pulled.schema.modules.keys().collect::<Vec<_>>()
    );

    let unmanaged: Vec<String> = pulled
        .unmanaged_modules
        .iter()
        .map(|m| m.target.to_string())
        .collect();
    assert_eq!(
        unmanaged,
        ["dbo.sp_secret".to_owned(), "dbo.v_meta".to_owned()]
    );

    // The table itself still came through untouched.
    assert!(
        pulled
            .schema
            .tables
            .contains_key(&TableName::new("dbo", "t"))
    );
}

/// The round trip modules stand on (ADR-0002): what the emitter sends, the
/// engine stores, and introspection reads back must be the definition that was
/// declared — or every apply would be followed by drift, for ever.
/// A bare name resolves in the view's own schema and then in `dbo`, and
/// nowhere else — measured, `a.x AS SELECT * FROM z` reads `dbo.z` with
/// `b.z` present and is refused with only `b.z` present. So the alias `x` in
/// `b.z` is no mention of `a.x`; read as one, it closed a cycle that created
/// `a.x` over a view that did not exist yet.
#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn a_bare_name_in_another_schema_is_not_an_edge() {
    let mut db = TestDb::create("path_order").await;
    for schema in ["a", "b"] {
        db.conn
            .execute(&format!("CREATE SCHEMA {schema}"))
            .await
            .expect("a schema");
    }
    let mut declared = Schema::default();
    for (name, definition) in [("a.x", "SELECT * FROM b.z"), ("b.z", "SELECT 1 AS x")] {
        declared.modules.insert(
            pbps_model::ModuleId::Named(name.parse().unwrap()),
            pbps_model::Module {
                kind: pbps_model::ModuleKind::View,
                description: None,
                definition: definition.to_owned(),
                options: Default::default(),
            },
        );
    }
    let ids = mint_ids(&declared, &IdsFile::default(), &[]);
    let cs = plan(&Schema::default(), &IdsFile::default(), &declared, &ids);
    let created: Vec<String> = cs
        .changes
        .iter()
        .filter_map(|c| {
            if let pbps_model::Change::Module(pbps_model::ModuleChange::CreateModule {
                id, ..
            }) = &c.change
            {
                Some(id.raw().to_string())
            } else {
                None
            }
        })
        .collect();
    assert_eq!(
        created,
        vec!["b.z".to_owned(), "a.x".to_owned()],
        "the view that is selected from comes first, whatever its columns are called"
    );
    apply(&mut db.conn, &cs).await;
    let rows = db
        .conn
        .query("SELECT x FROM a.x")
        .await
        .expect("the view over the view");
    assert_eq!(rows.len(), 1);
    db.drop().await;
}

/// Measured: `FROM select` is refused and `FROM [select]` names the view, so
/// the keyword that opens every view mentions no view named `select`. Read
/// as a mention, it drew an edge from `z` to `select`; with `select`
/// selecting from `z`, a cycle, and `select` was created first — over a view
/// that did not exist yet.
#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn a_view_named_by_a_reserved_word_is_created_after_the_view_it_selects_from() {
    let mut db = TestDb::create("reserved_order").await;
    let mut declared = Schema::default();
    for (name, definition) in [
        ("dbo.select", "SELECT * FROM dbo.z"),
        ("dbo.z", "select 1 AS x"),
    ] {
        declared.modules.insert(
            pbps_model::ModuleId::Named(name.parse().unwrap()),
            pbps_model::Module {
                kind: pbps_model::ModuleKind::View,
                description: None,
                definition: definition.to_owned(),
                options: Default::default(),
            },
        );
    }
    let ids = mint_ids(&declared, &IdsFile::default(), &[]);
    let cs = plan(&Schema::default(), &IdsFile::default(), &declared, &ids);
    let created: Vec<String> = cs
        .changes
        .iter()
        .filter_map(|c| {
            if let pbps_model::Change::Module(pbps_model::ModuleChange::CreateModule {
                id, ..
            }) = &c.change
            {
                Some(id.raw().to_string())
            } else {
                None
            }
        })
        .collect();
    assert_eq!(
        created,
        vec!["dbo.z".to_owned(), "dbo.select".to_owned()],
        "the view that is selected from comes first, whatever its keywords spell"
    );
    apply(&mut db.conn, &cs).await;
    let rows = db
        .conn
        .query("SELECT x FROM dbo.[select]")
        .await
        .expect("the view over the view");
    assert_eq!(rows.len(), 1);
    db.drop().await;
}

#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn a_module_applied_then_read_back_equals_what_was_declared() {
    let mut db = TestDb::create("module_roundtrip").await;
    db.conn
        .execute("CREATE TABLE dbo.customer (id int NOT NULL, legacy_code varchar(10) NULL);")
        .await
        .expect("create table");

    let mut declared = Schema::default();
    declared.tables.insert(
        TableName::new("dbo", "customer"),
        pbps_model::Table::default(),
    );
    let modules = [
        (
            "dbo.active_customer",
            pbps_model::ModuleKind::View,
            None,
            "SELECT id\nFROM dbo.customer\nWHERE legacy_code IS NULL",
        ),
        (
            "dbo.sp_touch_customer",
            pbps_model::ModuleKind::Procedure,
            None,
            "@id int\nAS\nUPDATE dbo.customer SET legacy_code = NULL WHERE id = @id;",
        ),
        (
            "dbo.fn_customer_count",
            pbps_model::ModuleKind::Function,
            None,
            "()\nRETURNS int\nAS\nBEGIN RETURN (SELECT COUNT(*) FROM dbo.customer); END",
        ),
        (
            "dbo.tr_customer_audit",
            pbps_model::ModuleKind::Trigger,
            Some("dbo.customer"),
            "AFTER INSERT\nAS SELECT 1;",
        ),
    ];
    for (name, kind, on, definition) in modules {
        let name: pbps_model::ObjectName = name.parse().unwrap();
        let id = match on {
            Some(table) => pbps_model::ModuleId::Trigger {
                on: table.parse().unwrap(),
                name: name.name.clone(),
            },
            None => pbps_model::ModuleId::Named(name),
        };
        declared.modules.insert(
            id,
            pbps_model::Module {
                kind,
                description: None,
                definition: definition.to_owned(),
                options: Default::default(),
            },
        );
    }

    // Apply exactly what the emitter produces, statement by statement.
    for (id, module) in &declared.modules {
        let sql = pbps_mssql::emit::module_definition(id, module).expect("emit");
        db.conn
            .execute(&sql)
            .await
            .unwrap_or_else(|e| panic!("the engine rejected:\n{sql}\n{e}"));
    }

    let pulled = pbps_mssql::catalog::introspect(&mut db.conn)
        .await
        .expect("introspect");
    db.drop().await;

    assert_eq!(
        pulled.schema.modules, declared.modules,
        "the stored definition must read back as the declaration that produced it"
    );

    // And therefore the differ sees nothing: a module that came back different
    // would be re-stated on every plan, which is drift that never goes quiet.
    let ids = mint_ids(&declared, &IdsFile::default(), &[]);
    let cs = plan(&pulled.schema, &ids, &declared, &ids);
    assert!(
        cs.changes.iter().all(|c| c.change.module_id().is_none()),
        "no module change should be planned: {:?}",
        cs.changes
    );
}

// ---------------------------------------------------------------------------
// Phase 3: the ledger, the lock, the transaction promise, and the queries that
// only a real catalog can answer.
// ---------------------------------------------------------------------------

fn snapshot(kind: pbps_model::StateKind, schema: &Schema, ids: &IdsFile) -> StateSnapshot {
    StateSnapshot::new(kind, "mssql", schema.clone(), ids.clone(), "live-test")
}

async fn rows_in(conn: &mut Conn, table: &str) -> i32 {
    conn.query(&format!("SELECT COUNT(*) AS n FROM {table};"))
        .await
        .unwrap()[0]
        .try_get::<i32>("n")
        .unwrap()
        .unwrap()
}

async fn ordinary_rows(conn: &mut Conn) -> i32 {
    conn.query("SELECT COUNT(*) AS n FROM dbo.__pbps_state;")
        .await
        .unwrap()[0]
        .try_get::<i32>("n")
        .unwrap()
        .unwrap()
}

/// Review of #962: under `CONCAT_NULL_YIELDS_NULL OFF`, which a server's `user
/// options` can make every session's default, `NULL + N'|'` is `N'|'`. The
/// spelling checks append that sentinel, so without their `IS NOT NULL` guard an
/// absent ledger read as misspelt and a fresh database could not be recorded to.
#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn an_absent_ledger_is_not_misspelt_when_null_concatenation_is_off() {
    let mut db = TestDb::create("concat_null962").await;
    db.conn
        .execute("SET CONCAT_NULL_YIELDS_NULL OFF;")
        .await
        .unwrap();
    let schema = Schema::default();
    let ids = IdsFile::default();
    pbps_mssql::state::record(
        &mut db.conn,
        &snapshot(pbps_model::StateKind::Apply, &schema, &ids),
    )
    .await
    .expect("a fresh ledger is created and recorded to");
    pbps_mssql::state::lock(&mut db.conn, "live-test")
        .await
        .unwrap();
    assert!(pbps_mssql::state::unlock(&mut db.conn).await.unwrap());
    db.drop().await;
}

/// #1188: `locked_by` is `NVARCHAR(256)`, measured in UTF-16 code units, so a
/// holder budgeted in characters overflowed it for a name outside the Basic
/// Multilingual Plane, and the lock — and with it a valid apply — failed. The
/// widest holder pbps renders is taken, and read back whole.
#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn the_widest_rendered_holder_fits_the_lock_column() {
    let mut db = TestDb::create("lock_width1188").await;
    let operator = "\u{1F600}".repeat(300);
    let name = "\u{1F600}".repeat(64);
    let holder = pbps_db::LockHolder {
        operator: &operator,
        host: Some(&"\u{1F600}".repeat(64)),
        pid: u32::MAX,
        ci_job: Some(&"\u{1F600}".repeat(64)),
        application_name: &name,
    }
    .render();
    let taken = pbps_mssql::state::lock(&mut db.conn, &holder).await;
    let read = pbps_mssql::state::lock_holder(&mut db.conn).await;
    db.drop().await;
    taken.expect("the widest rendered holder is taken");
    let read = read.unwrap().expect("the lock is held");
    assert_eq!(read.locked_by, holder);
    assert!(
        read.session_lookup
            .as_deref()
            .is_some_and(|lookup| lookup.contains(&format!("program_name = N'{name}'"))),
        "{read:?}"
    );
}

/// #894: the same fold for the ordinary ledger. On a case-insensitive database
/// `OBJECT_ID(N'dbo.__pbps_state')` resolves to a project's own
/// `dbo.__PBPS_STATE`, so `ensure_tables` skipped creating the ledger and every
/// write landed on the project's table. Each of the ledger's own tables built
/// under a folded spelling, with the ledger's exact columns and a row, is now
/// refused by name before `ensure_tables`, `record`, `lock`, `prune` or `unlock`
/// writes anything, and the project's rows stay.
#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn a_project_table_the_collation_folds_onto_an_ordinary_ledger_name_is_refused() {
    let schema = Schema::default();
    let ids = IdsFile::default();
    for (folded, create) in [
        // #954: a trailing space resolves onto the name on every collation.
        (
            "__pbps_state ",
            "CREATE TABLE dbo.[__pbps_state ] (
                 id BIGINT IDENTITY(1,1) NOT NULL PRIMARY KEY,
                 applied_at DATETIME2(3) NOT NULL DEFAULT SYSUTCDATETIME(),
                 kind VARCHAR(16) NOT NULL, git_sha VARCHAR(40) NULL, plan_checksum CHAR(64) NULL,
                 state_json NVARCHAR(MAX) NOT NULL, operator NVARCHAR(128) NOT NULL,
                 reason NVARCHAR(1000) NULL, state_version INT NULL, tables_count INT NULL,
                 modules_count INT NULL, staged_completed INT NULL, staged_total INT NULL);
             INSERT INTO dbo.[__pbps_state ] (kind, state_json, operator)
                  VALUES ('apply', N'mine', N'them');",
        ),
        (
            "__pbps_lock ",
            "CREATE TABLE dbo.[__pbps_lock ] (
                 id INT NOT NULL PRIMARY KEY CHECK (id = 1),
                 locked_by NVARCHAR(256) NOT NULL,
                 locked_at DATETIME2(3) NOT NULL DEFAULT SYSUTCDATETIME());
             INSERT INTO dbo.[__pbps_lock ] (id, locked_by) VALUES (1, N'them');",
        ),
        (
            "__PBPS_STATE",
            "CREATE TABLE dbo.__PBPS_STATE (
                 id BIGINT IDENTITY(1,1) NOT NULL PRIMARY KEY,
                 applied_at DATETIME2(3) NOT NULL DEFAULT SYSUTCDATETIME(),
                 kind VARCHAR(16) NOT NULL, git_sha VARCHAR(40) NULL, plan_checksum CHAR(64) NULL,
                 state_json NVARCHAR(MAX) NOT NULL, operator NVARCHAR(128) NOT NULL,
                 reason NVARCHAR(1000) NULL, state_version INT NULL, tables_count INT NULL,
                 modules_count INT NULL, staged_completed INT NULL, staged_total INT NULL);
             INSERT INTO dbo.__PBPS_STATE (kind, state_json, operator)
                  VALUES ('apply', N'mine', N'them');",
        ),
        (
            "__PBPS_LOCK",
            "CREATE TABLE dbo.__PBPS_LOCK (
                 id INT NOT NULL PRIMARY KEY CHECK (id = 1),
                 locked_by NVARCHAR(256) NOT NULL,
                 locked_at DATETIME2(3) NOT NULL DEFAULT SYSUTCDATETIME());
             INSERT INTO dbo.__PBPS_LOCK (id, locked_by) VALUES (1, N'them');",
        ),
    ] {
        let mut db = TestDb::create("ledger_folded894").await;
        db.conn.execute(create).await.expect("the project's table");
        let table = format!("dbo.[{folded}]");
        let before = rows_in(&mut db.conn, &table).await;

        let ensured = pbps_mssql::state::ensure_tables(&mut db.conn)
            .await
            .map(|()| 0)
            .map_err(|e| e.to_string());
        let recorded = pbps_mssql::state::record(
            &mut db.conn,
            &snapshot(pbps_model::StateKind::Apply, &schema, &ids),
        )
        .await
        .map_err(|e| e.to_string());
        let locked = pbps_mssql::state::lock(&mut db.conn, "live-test")
            .await
            .map(|()| 0)
            .map_err(|e| e.to_string());
        let unlocked = pbps_mssql::state::unlock(&mut db.conn)
            .await
            .map(|_| 0)
            .map_err(|e| e.to_string());
        for (what, result) in [
            ("ensure_tables", ensured),
            ("record", recorded),
            ("lock", locked),
            ("unlock", unlocked),
        ] {
            let error = result.expect_err(what);
            assert!(error.contains(folded), "{what}: {error}");
        }
        assert_eq!(
            rows_in(&mut db.conn, &table).await,
            before,
            "the project's {folded} was written to"
        );
        db.drop().await;
    }

    // `prune` answers `is_initialized` through the folded name as well, so it
    // reaches its DELETE unless the same gate refuses first.
    let mut db = TestDb::create("ledger_folded894p").await;
    db.conn
        .execute(
            "CREATE TABLE dbo.__PBPS_STATE (
                 id BIGINT IDENTITY(1,1) NOT NULL PRIMARY KEY,
                 applied_at DATETIME2(3) NOT NULL DEFAULT SYSUTCDATETIME(),
                 kind VARCHAR(16) NOT NULL, git_sha VARCHAR(40) NULL, plan_checksum CHAR(64) NULL,
                 state_json NVARCHAR(MAX) NOT NULL, operator NVARCHAR(128) NOT NULL,
                 reason NVARCHAR(1000) NULL, state_version INT NULL, tables_count INT NULL,
                 modules_count INT NULL, staged_completed INT NULL, staged_total INT NULL);
             INSERT INTO dbo.__PBPS_STATE (kind, state_json, operator)
                  VALUES ('apply', N'a', N'them'), ('apply', N'b', N'them');",
        )
        .await
        .unwrap();
    let pruned = pbps_mssql::state::prune(&mut db.conn, 0)
        .await
        .expect_err("prune through a folded occupant")
        .to_string();
    assert!(pruned.contains("__PBPS_STATE"), "{pruned}");
    assert_eq!(rows_in(&mut db.conn, "dbo.__PBPS_STATE").await, 2);
    db.drop().await;
}

/// #894's negative control: on a case-sensitive database `dbo.__PBPS_STATE` is
/// a different table, `OBJECT_ID` is exact, and the ledger is created and
/// written beside it as usual.
#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn a_differently_cased_table_on_a_case_sensitive_database_is_not_the_ledger() {
    let mut db = TestDb::create_collated("ledger_cs894", "Latin1_General_CS_AS").await;
    db.conn
        .execute(
            "CREATE TABLE dbo.__PBPS_STATE (id int NOT NULL);
             INSERT INTO dbo.__PBPS_STATE VALUES (7);",
        )
        .await
        .unwrap();
    let schema = Schema::default();
    let ids = IdsFile::default();
    pbps_mssql::state::record(
        &mut db.conn,
        &snapshot(pbps_model::StateKind::Apply, &schema, &ids),
    )
    .await
    .expect("the ledger is created beside the project's table");
    pbps_mssql::state::lock(&mut db.conn, "live-test")
        .await
        .unwrap();
    assert!(pbps_mssql::state::unlock(&mut db.conn).await.unwrap());
    assert_eq!(ordinary_rows(&mut db.conn).await, 1);
    assert_eq!(rows_in(&mut db.conn, "dbo.__PBPS_STATE").await, 1);
    db.drop().await;
}

/// Issue #496's premise, pinned: every constraint is a schema object beside
/// tables, views, routines and triggers, so `check_constraint_names` refuses
/// what the engine would. An index is not in the namespace, and another schema
/// is another namespace. A pair differing only in case collides where the
/// collation folds it and not where it does not; validation compares exactly,
/// and leaves that pair to this loud refusal.
#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn constraints_share_a_schemas_namespace_with_tables_and_routines() {
    let mut db = TestDb::create("constraintns496").await;
    for batch in [
        "IF SCHEMA_ID(N'app') IS NULL EXEC(N'CREATE SCHEMA app;');",
        "EXEC(N'CREATE SCHEMA other;');",
        "CREATE TABLE app.p (id int PRIMARY KEY); CREATE TABLE app.t (id int);
         CREATE TABLE app.a (id int CONSTRAINT c CHECK (id > 0)); CREATE TABLE app.b (id int);",
        "EXEC(N'CREATE VIEW app.v AS SELECT 1 AS x;');",
        "EXEC(N'CREATE PROCEDURE app.pr AS SELECT 1;');",
    ] {
        db.conn.execute(batch).await.expect(batch);
    }
    for (sql, refused) in [
        (
            "CREATE TABLE app.x1 (id int CONSTRAINT c CHECK (id > 0));",
            true,
        ),
        (
            "CREATE TABLE app.x2 (pid int CONSTRAINT c REFERENCES app.p(id));",
            true,
        ),
        (
            "CREATE TABLE app.x3 (id int CONSTRAINT t PRIMARY KEY);",
            true,
        ),
        ("CREATE TABLE app.x4 (id int CONSTRAINT v UNIQUE);", true),
        (
            "CREATE TABLE app.x5 (id int CONSTRAINT pr CHECK (id > 0));",
            true,
        ),
        (
            "CREATE TABLE app.x6 (id int CONSTRAINT x6 PRIMARY KEY);",
            true,
        ),
        ("CREATE INDEX c ON app.b (id);", false),
        (
            "CREATE TABLE other.x7 (id int CONSTRAINT c CHECK (id > 0));",
            false,
        ),
        // The pinned default collation is case-insensitive.
        (
            "CREATE TABLE app.x8 (id int CONSTRAINT C CHECK (id > 0));",
            true,
        ),
    ] {
        let result = db.conn.execute(sql).await;
        assert_eq!(result.is_err(), refused, "{sql}: {result:?}");
    }
    db.drop().await;

    let mut db = TestDb::create_collated("constraintns496cs", "Latin1_General_CS_AS").await;
    db.conn
        .execute(
            "CREATE TABLE dbo.a (id int CONSTRAINT c CHECK (id > 0));
             CREATE TABLE dbo.b (id int CONSTRAINT C CHECK (id > 0));",
        )
        .await
        .expect("constraint names differing in case are two names here");
    db.drop().await;
}

/// #969: the default names `pbps` generates are in the schema's constraint
/// namespace (DEC-496.1), and `dbo.a_b.c` and `dbo.a.b_c` once both spelled
/// `DF_a_b_c`, so the second `CREATE TABLE` was refused (Msg 1750). Both are
/// now created from what the emitter writes, and each default carries the
/// `DF_pbps_` name it was given.
#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn two_columns_whose_names_join_to_one_string_both_get_their_defaults() {
    let mut db = TestDb::create("defaultnames969").await;
    let with_default = |column: &str| {
        let mut t = Table::default();
        let mut c = Column::new(ty("int")).not_null();
        c.value_source = pbps_model::ValueSource::Default("0".into());
        t.columns.insert(column.into(), c);
        t
    };
    let cs = pbps_model::ChangeSet {
        changes: vec![
            pbps_model::PlannedChange::new(pbps_model::Change::Table(
                pbps_model::TableChange::CreateTable {
                    uid: "t_ab0001".parse().unwrap(),
                    name: TableName::new("dbo", "a_b"),
                    table: Box::new(with_default("c")),
                    beside_default: None,
                    moves_at_most: None,
                },
            )),
            pbps_model::PlannedChange::new(pbps_model::Change::Table(
                pbps_model::TableChange::CreateTable {
                    uid: "t_ab0002".parse().unwrap(),
                    name: TableName::new("dbo", "a"),
                    table: Box::new(with_default("b_c")),
                    beside_default: None,
                    moves_at_most: None,
                },
            )),
        ],
    };
    apply(&mut db.conn, &cs).await;
    let rows = db
        .conn
        .query(
            "SELECT OBJECT_NAME(parent_object_id) AS t, name FROM sys.default_constraints \
             ORDER BY t;",
        )
        .await
        .unwrap();
    let names: Vec<(String, String)> = rows
        .iter()
        .map(|r| {
            (
                r.try_get::<&str>("t").unwrap().unwrap().to_owned(),
                r.try_get::<&str>("name").unwrap().unwrap().to_owned(),
            )
        })
        .collect();
    assert_eq!(names.len(), 2, "{names:?}");
    assert_eq!(names[0], ("a".to_owned(), "DF_pbps_a_b_c".to_owned()));
    assert!(names[1].1.starts_with("DF_pbps_a_b_c_"), "{names:?}");
    db.drop().await;
}

/// #975: a rename left a generated default under the name built from the old
/// table or column, so a new table declared under the old name, or a new column
/// under the old column name, generated that name again and was refused (Msg
/// 1750). Each generated default now follows its table and column, and a
/// default under a name `pbps` never chose keeps it.
#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn a_renamed_tables_and_columns_generated_defaults_follow_them() {
    use pbps_model::ColumnChange;
    use pbps_model::TableChange;
    use pbps_model::{Change, ChangeSet, PlannedChange};
    let mut db = TestDb::create("defaultrename975").await;
    let defaulted = |columns: &[&str]| {
        let mut t = Table::default();
        for column in columns {
            let mut c = Column::new(ty("int")).not_null();
            c.value_source = pbps_model::ValueSource::Default("0".into());
            t.columns.insert((*column).into(), c);
        }
        t
    };
    let create = |uid: &str, name: &str, columns: &[&str]| {
        PlannedChange::new(Change::Table(TableChange::CreateTable {
            uid: uid.parse().unwrap(),
            name: name.parse().unwrap(),
            table: Box::new(defaulted(columns)),
            beside_default: None,
            moves_at_most: None,
        }))
    };
    // A table renamed, and a new one under its old name, in one plan.
    apply(
        &mut db.conn,
        &ChangeSet {
            changes: vec![create("t_aaa001", "dbo.t", &["c"])],
        },
    )
    .await;
    apply(
        &mut db.conn,
        &ChangeSet {
            changes: vec![
                PlannedChange::new(Change::Table(TableChange::RenameTable {
                    uid: "t_aaa001".parse().unwrap(),
                    from: "dbo.t".parse().unwrap(),
                    to: "dbo.u".parse().unwrap(),
                    defaults: vec!["c".into()],
                })),
                create("t_aaa002", "dbo.t", &["c"]),
            ],
        },
    )
    .await;

    // A column renamed, and a new column under its old name, in two plans.
    apply(
        &mut db.conn,
        &ChangeSet {
            changes: vec![PlannedChange::new(Change::Column(
                ColumnChange::RenameColumn {
                    uid: "t_aaa002".parse().unwrap(),
                    table: "dbo.t".parse().unwrap(),
                    from: "c".into(),
                    to: "d".into(),
                    table_was: None,
                },
            ))],
        },
    )
    .await;
    let mut c = Column::new(ty("int")).not_null();
    c.value_source = pbps_model::ValueSource::Default("0".into());
    apply(
        &mut db.conn,
        &ChangeSet {
            changes: vec![PlannedChange::new(Change::Column(
                ColumnChange::AddColumn {
                    uid: "t_aaa002".parse().unwrap(),
                    table: "dbo.t".parse().unwrap(),
                    name: "c".into(),
                    column: Box::new(c),
                },
            ))],
        },
    )
    .await;

    // Review of #988: a target name another object already holds is left
    // alone, and the rename it follows still runs. The default moves to its
    // digested name rather than keeping the old one (#981, DEC-981.1).
    db.conn
        .execute("CREATE TABLE dbo.DF_pbps_w_c (id int);")
        .await
        .unwrap();
    apply(
        &mut db.conn,
        &ChangeSet {
            changes: vec![PlannedChange::new(Change::Table(
                TableChange::RenameTable {
                    uid: "t_aaa001".parse().unwrap(),
                    from: "dbo.u".parse().unwrap(),
                    to: "dbo.w".parse().unwrap(),
                    defaults: vec!["c".into()],
                },
            ))],
        },
    )
    .await;

    // Review of #988: when the table rename had to leave the default under
    // the old table's name, the column rename that follows still finds it,
    // and a new table under the old name can take that name back.
    apply(
        &mut db.conn,
        &ChangeSet {
            changes: vec![create("t_aaa004", "dbo.p", &["a"])],
        },
    )
    .await;
    db.conn
        .execute("CREATE TABLE dbo.DF_pbps_q_a (id int);")
        .await
        .unwrap();
    apply(
        &mut db.conn,
        &ChangeSet {
            changes: vec![
                PlannedChange::new(Change::Table(TableChange::RenameTable {
                    uid: "t_aaa004".parse().unwrap(),
                    from: "dbo.p".parse().unwrap(),
                    to: "dbo.q".parse().unwrap(),
                    defaults: vec!["a".into()],
                })),
                PlannedChange::new(Change::Column(ColumnChange::RenameColumn {
                    uid: "t_aaa004".parse().unwrap(),
                    table: "dbo.q".parse().unwrap(),
                    from: "a".into(),
                    to: "b".into(),
                    table_was: Some("dbo.p".parse().unwrap()),
                })),
                create("t_aaa005", "dbo.p", &["a"]),
            ],
        },
    )
    .await;

    // A default under a hand-written name is left as it is.
    db.conn
        .execute("CREATE TABLE dbo.legacy (c int NOT NULL CONSTRAINT DF_legacy_c DEFAULT 0);")
        .await
        .unwrap();
    apply(
        &mut db.conn,
        &ChangeSet {
            changes: vec![PlannedChange::new(Change::Table(
                TableChange::RenameTable {
                    uid: "t_aaa003".parse().unwrap(),
                    from: "dbo.legacy".parse().unwrap(),
                    to: "dbo.adopted".parse().unwrap(),
                    defaults: vec!["c".into()],
                },
            ))],
        },
    )
    .await;

    let rows = db
        .conn
        .query(
            "SELECT OBJECT_SCHEMA_NAME(parent_object_id) + N'.' + OBJECT_NAME(parent_object_id) \
             + N'.' + COL_NAME(parent_object_id, parent_column_id) AS c, name \
             FROM sys.default_constraints ORDER BY c;",
        )
        .await
        .unwrap();
    let mut names: Vec<(String, String)> = rows
        .iter()
        .map(|r| {
            (
                r.try_get::<&str>("c").unwrap().unwrap().to_owned(),
                r.try_get::<&str>("name").unwrap().unwrap().to_owned(),
            )
        })
        .collect();
    // The digest is the column's, so only its shape is asserted.
    let fallback = names
        .iter_mut()
        .find(|(column, _)| column == "dbo.w.c")
        .expect("dbo.w.c keeps a default");
    assert!(
        fallback.1.starts_with("DF_pbps_w_c_") && fallback.1.len() > "DF_pbps_w_c_".len(),
        "{fallback:?}"
    );
    fallback.1 = "DF_pbps_w_c_<digest>".to_owned();
    assert_eq!(
        names,
        [
            ("dbo.adopted.c".to_owned(), "DF_legacy_c".to_owned()),
            ("dbo.p.a".to_owned(), "DF_pbps_p_a".to_owned()),
            ("dbo.q.b".to_owned(), "DF_pbps_q_b".to_owned()),
            ("dbo.t.c".to_owned(), "DF_pbps_t_c".to_owned()),
            ("dbo.t.d".to_owned(), "DF_pbps_t_d".to_owned()),
            ("dbo.w.c".to_owned(), "DF_pbps_w_c_<digest>".to_owned()),
        ]
    );
    db.drop().await;
}

/// #981 (review of #988): a column rename whose generated default cannot take
/// its new name, because another object holds it, used to leave the default
/// under its old name. A new column under the old name, later in the same
/// plan, then generated exactly that name and was refused (Msg 2714). The
/// default moves to its digested name instead, which frees the old one.
#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn a_default_whose_new_name_is_taken_frees_its_old_one() {
    use pbps_model::ColumnChange;
    use pbps_model::TableChange;
    use pbps_model::{Change, ChangeSet, PlannedChange};
    let mut db = TestDb::create("defaultfallback981").await;
    // `t`, whose generated names are short, and `order_items`, whose
    // generated names are already digested: its fallback is a digest seeded
    // differently, not the taken name again (review of #1200).
    for (table, uid) in [("dbo.t", "t_aaa981"), ("dbo.order_items", "t_aab981")] {
        let name: pbps_model::TableName = table.parse().unwrap();
        let mut t = Table::default();
        let mut c = Column::new(ty("int")).not_null();
        c.value_source = pbps_model::ValueSource::Default("0".into());
        t.columns.insert("c".into(), c.clone());
        apply(
            &mut db.conn,
            &ChangeSet {
                changes: vec![PlannedChange::new(Change::Table(
                    TableChange::CreateTable {
                        uid: uid.parse().unwrap(),
                        name: name.clone(),
                        table: Box::new(t),
                        beside_default: None,
                        moves_at_most: None,
                    },
                ))],
            },
        )
        .await;
        // The name the renamed column's default would take is held.
        let target = pbps_mssql::emit::default_constraint_name(&name, "d");
        db.conn
            .execute(&format!(
                "CREATE TABLE dbo.[{target}] (id int);",
                // Preserve raw comparison-label or fixture SQL bytes in test data.
                target = target.raw(),
            ))
            .await
            .unwrap();
        apply(
            &mut db.conn,
            &ChangeSet {
                changes: vec![
                    PlannedChange::new(Change::Column(ColumnChange::RenameColumn {
                        uid: uid.parse().unwrap(),
                        table: name.clone(),
                        from: "c".into(),
                        to: "d".into(),
                        table_was: None,
                    })),
                    PlannedChange::new(Change::Column(ColumnChange::AddColumn {
                        uid: uid.parse().unwrap(),
                        table: name.clone(),
                        name: "c".into(),
                        column: Box::new(c),
                    })),
                ],
            },
        )
        .await;
        let rows = db
            .conn
            .query(&format!(
                "SELECT COL_NAME(parent_object_id, parent_column_id) AS c, name \
                 FROM sys.default_constraints \
                 WHERE parent_object_id = OBJECT_ID(N'{table}') ORDER BY c;"
            ))
            .await
            .unwrap();
        let names: Vec<(String, String)> = rows
            .iter()
            .map(|r| {
                (
                    r.try_get::<&str>("c").unwrap().unwrap().to_owned(),
                    r.try_get::<&str>("name").unwrap().unwrap().to_owned(),
                )
            })
            .collect();
        assert_eq!(
            names,
            [
                (
                    "c".to_owned(),
                    pbps_mssql::emit::default_constraint_name(&name, "c").into_raw()
                ),
                (
                    "d".to_owned(),
                    pbps_mssql::emit::fallback_default_constraint_name(&name, "d").into_raw()
                ),
            ],
            "{table}"
        );
    }
    db.drop().await;
}

/// #991: a generated default is found by its column as well as its table and
/// name. A default someone wrote by hand on another column, under exactly the
/// name `pbps` would generate for the renamed one, is not that column's, and
/// a column or table rename leaves it as it is.
#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn a_hand_written_default_on_another_column_is_not_renamed_with_this_one() {
    use pbps_model::ColumnChange;
    use pbps_model::TableChange;
    use pbps_model::{Change, ChangeSet, PlannedChange};
    let mut db = TestDb::create("defaultcolumn991").await;
    db.conn
        .execute(
            "CREATE TABLE dbo.t (a int NULL, b int NOT NULL CONSTRAINT DF_pbps_t_a DEFAULT 0); \
             CREATE TABLE dbo.s (a int NULL, b int NOT NULL CONSTRAINT DF_pbps_s_a DEFAULT 0);",
        )
        .await
        .unwrap();
    apply(
        &mut db.conn,
        &ChangeSet {
            changes: vec![
                PlannedChange::new(Change::Column(ColumnChange::RenameColumn {
                    uid: "t_aaa991".parse().unwrap(),
                    table: "dbo.t".parse().unwrap(),
                    from: "a".into(),
                    to: "c".into(),
                    table_was: None,
                })),
                // A table rename names the columns that carry a generated
                // default; `a` is named here to put the lookup on the spot.
                PlannedChange::new(Change::Table(TableChange::RenameTable {
                    uid: "t_aaa992".parse().unwrap(),
                    from: "dbo.s".parse().unwrap(),
                    to: "dbo.r".parse().unwrap(),
                    defaults: vec!["a".into()],
                })),
            ],
        },
    )
    .await;
    let rows = db
        .conn
        .query(
            "SELECT OBJECT_NAME(parent_object_id) + N'.' \
             + COL_NAME(parent_object_id, parent_column_id) AS c, name \
             FROM sys.default_constraints ORDER BY c;",
        )
        .await
        .unwrap();
    let names: Vec<(String, String)> = rows
        .iter()
        .map(|r| {
            (
                r.try_get::<&str>("c").unwrap().unwrap().to_owned(),
                r.try_get::<&str>("name").unwrap().unwrap().to_owned(),
            )
        })
        .collect();
    assert_eq!(
        names,
        [
            ("r.b".to_owned(), "DF_pbps_s_a".to_owned()),
            ("t.b".to_owned(), "DF_pbps_t_a".to_owned()),
        ]
    );
    db.drop().await;
}

/// SPEC §8.1: the whole state goes in and comes back out unchanged. Everything
/// downstream — drift, the plan checksum, `status` — reads this row, so a
/// serialization that lost a field would make every one of them quietly wrong.
#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn the_ledger_returns_exactly_what_was_recorded() {
    let mut db = TestDb::create("ledger").await;
    let schema = normalized(&rich_schema());
    let ids = mint_ids(&schema, &IdsFile::default(), &[]);

    // A database with no ledger must say so, not fail with "invalid object
    // name": the remedy is `baseline`, and only this distinction can print it.
    assert!(matches!(
        pbps_mssql::state::latest(&mut db.conn).await,
        Err(pbps_db::LedgerError::NotInitialized)
    ));

    let mut first = snapshot(pbps_model::StateKind::Baseline, &schema, &ids);
    first.reason = Some("adopting the database as it stands".into());
    first.git_sha = Some("bd4be74".into());
    let id = pbps_mssql::state::record(&mut db.conn, &first)
        .await
        .expect("record");

    let back = pbps_mssql::state::latest(&mut db.conn)
        .await
        .expect("latest")
        .expect("an entry");
    assert_eq!(back.id, id);
    assert_eq!(
        back.snapshot, first,
        "the snapshot must survive the round trip"
    );
    // The server's clock, formatted as ISO 8601 by the query. Not a fixed
    // width: style 126 leaves out a zero fraction, so a clock landing on a
    // whole second reads 19 characters, not 23 (#796).
    assert!(is_iso_126(&back.applied_at), "{}", back.applied_at);

    // Recording again must append, never overwrite: the ledger is a history.
    let second = snapshot(pbps_model::StateKind::Apply, &Schema::default(), &ids);
    let second_id = pbps_mssql::state::record(&mut db.conn, &second)
        .await
        .expect("record again");
    assert!(second_id > id);
    assert_eq!(
        pbps_mssql::state::latest(&mut db.conn)
            .await
            .unwrap()
            .unwrap()
            .snapshot
            .kind,
        pbps_model::StateKind::Apply
    );

    let kept = pbps_mssql::state::prune(&mut db.conn, 1)
        .await
        .expect("prune");
    assert_eq!(kept, 1, "one old entry removed");
    let history = pbps_mssql::state::history(&mut db.conn, 10).await.unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(
        history[0].id, second_id,
        "the newest is the one that survives"
    );

    db.drop().await;
}

/// What `CONVERT(varchar(23), <datetime2(3)>, 126)` produces: a date, `T`, a
/// time, and a three-digit fraction only when the fraction is not zero.
fn is_iso_126(text: &str) -> bool {
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let (whole, fraction) = match text.split_once('.') {
        Some((whole, fraction)) => (whole, Some(fraction)),
        None => (text, None),
    };
    let Some((date, time)) = whole.split_once('T') else {
        return false;
    };
    let date: Vec<&str> = date.split('-').collect();
    let time: Vec<&str> = time.split(':').collect();
    date.len() == 3
        && [4, 2, 2]
            .iter()
            .zip(&date)
            .all(|(n, part)| part.len() == *n && digits(part))
        && time.len() == 3
        && time.iter().all(|part| part.len() == 2 && digits(part))
        && fraction.is_none_or(|f| f.len() == 3 && digits(f) && f != "000")
}

/// The helper itself: what the engine renders passes, and nearby shapes do
/// not, so a test using it cannot pass on a malformed timestamp (#796).
#[test]
fn the_iso_126_shape_accepts_both_renderings_and_nothing_near_them() {
    assert!(is_iso_126("2026-09-23T00:01:13"));
    assert!(is_iso_126("2026-09-23T00:01:13.001"));
    for wrong in [
        "2026-09-23T00:01:13.000",
        "2026-09-23T00:01:13.01",
        "2026-09-23 00:01:13",
        "2026-9-23T00:01:13",
        "2026-09-23T00:01",
        "23.09.2026 00:01:13.517",
        "",
    ] {
        assert!(!is_iso_126(wrong), "{wrong}");
    }
}

/// #796. The ledger and the lock store `datetime2(3)` and are read through
/// `CONVERT(..., 126)`, which renders a zero fraction as nothing at all. A
/// test that assumed 23 characters failed whenever the server's clock landed
/// on a whole second. Fixed values, written over the server's own, go through
/// every read path, with and without a fraction and across a year boundary,
/// and each must read back exactly as the engine renders it.
#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn ledger_and_lock_timestamps_read_back_with_or_without_a_fraction() {
    let mut db = TestDb::create("ledgertime").await;
    let schema = normalized(&rich_schema());
    let ids = mint_ids(&schema, &IdsFile::default(), &[]);
    let cases = [
        ("2026-09-23T00:01:13.000", "2026-09-23T00:01:13"),
        ("2026-09-23T00:01:13.001", "2026-09-23T00:01:13.001"),
        ("2026-12-31T23:59:59.999", "2026-12-31T23:59:59.999"),
        ("2027-01-01T00:00:00.000", "2027-01-01T00:00:00"),
    ];
    let mut recorded = Vec::new();
    for (stored, _) in &cases {
        let entry = snapshot(pbps_model::StateKind::Apply, &schema, &ids);
        let id = pbps_mssql::state::record(&mut db.conn, &entry)
            .await
            .expect("record");
        db.conn
            .execute(&format!(
                "UPDATE dbo.__pbps_state SET applied_at = '{stored}' WHERE id = {id};"
            ))
            .await
            .unwrap();
        recorded.push((id, entry));
    }
    let history = pbps_mssql::state::history(&mut db.conn, 10).await.unwrap();
    let timeline = pbps_mssql::state::timeline(&mut db.conn, 10).await.unwrap();
    for ((id, entry), (stored, rendered)) in recorded.iter().zip(&cases) {
        let read = history
            .iter()
            .find(|row| row.id == *id)
            .unwrap_or_else(|| panic!("entry {id} is in the history"));
        assert_eq!(read.applied_at, *rendered, "history, stored {stored}");
        assert_eq!(read.snapshot, *entry, "the snapshot survives beside it");
        let line = timeline
            .iter()
            .find(|row| row.id == *id)
            .unwrap_or_else(|| panic!("entry {id} is in the timeline"));
        assert_eq!(line.applied_at, *rendered, "timeline, stored {stored}");
        assert!(is_iso_126(rendered), "{rendered}");
    }
    // `latest` is the newest id, whatever its clock says.
    let newest = pbps_mssql::state::latest(&mut db.conn)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(newest.id, recorded.last().unwrap().0);
    assert_eq!(newest.applied_at, cases.last().unwrap().1);

    // The lock's time goes through the same conversion.
    pbps_mssql::state::lock(&mut db.conn, "ledgertime-test")
        .await
        .expect("lock");
    for (stored, rendered) in &cases {
        db.conn
            .execute(&format!(
                "UPDATE dbo.__pbps_lock SET locked_at = '{stored}';"
            ))
            .await
            .unwrap();
        let held = pbps_mssql::state::lock_holder(&mut db.conn)
            .await
            .unwrap()
            .expect("the lock is held");
        assert_eq!(held.locked_at, *rendered, "lock, stored {stored}");
    }
    assert!(pbps_mssql::state::unlock(&mut db.conn).await.unwrap());

    db.drop().await;
}

/// ADR-0003: a staged apply's checkpoint is what makes a mid-way failure
/// visible rather than mysterious, and what `--resume` starts from. It only
/// does that if the marker survives `state_json` — the `kind` column and the
/// progress have to come back exactly as they went in.
#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn a_staged_checkpoint_survives_the_ledger() {
    let mut db = TestDb::create("staged").await;
    let schema = normalized(&rich_schema());
    let ids = mint_ids(&schema, &IdsFile::default(), &[]);

    let mut checkpoint = snapshot(pbps_model::StateKind::Staged, &schema, &ids);
    checkpoint.plan_checksum = Some("a".repeat(64));
    checkpoint.staged = Some(pbps_model::StagedProgress {
        completed: 1,
        total: 2,
        last_statement: "CREATE INDEX [ix_live] ON [dbo].[customer] ([email] ASC);".into(),
    });
    pbps_mssql::state::record(&mut db.conn, &checkpoint)
        .await
        .expect("record the checkpoint");

    let back = pbps_mssql::state::latest(&mut db.conn)
        .await
        .expect("latest")
        .expect("an entry");
    assert_eq!(back.snapshot, checkpoint);
    let progress = back.snapshot.staged.expect("the progress marker");
    assert!(!progress.is_finished());

    // The closing entry carries no marker, and its absence is what tells every
    // later command the environment is no longer mid-deployment.
    let done = snapshot(pbps_model::StateKind::Apply, &schema, &ids);
    pbps_mssql::state::record(&mut db.conn, &done)
        .await
        .expect("record the finish");
    assert!(
        pbps_mssql::state::latest(&mut db.conn)
            .await
            .unwrap()
            .unwrap()
            .snapshot
            .staged
            .is_none()
    );

    db.drop().await;
}

/// A cross-schema rename is two statements, and a staged apply checkpoints
/// between them. The name the table carries in that gap is what the checkpoint
/// has to record, and the emitter is the only thing that can say what it is
/// (`Statement::renames`) — so what it says had better be what the engine did.
///
/// Only a real server can answer that: a unit test would be comparing the
/// emitter against itself.
#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn a_cross_schema_rename_stops_where_the_emitter_says_it_does() {
    let mut db = TestDb::create("rename_gap").await;
    db.conn
        .execute("CREATE SCHEMA [sales];")
        .await
        .expect("create the target schema");
    db.conn
        .execute("CREATE TABLE [dbo].[customer] ([id] int NOT NULL);")
        .await
        .expect("create the table");

    let statements = Mssql
        .fixture_emit(
            &pbps_model::Change::Table(pbps_model::TableChange::RenameTable {
                uid: "t_a9k2mq".parse().unwrap(),
                from: "dbo.customer".parse().unwrap(),
                to: "sales.client".parse().unwrap(),
                defaults: Vec::new(),
            }),
            pbps_model::Strategy::default(),
        )
        .expect("emit");
    assert_eq!(statements.len(), 2, "a cross-schema rename takes both");

    // Run only the first, exactly as a staged apply that stopped there would
    // have, and ask the catalog what the table is called now.
    db.conn
        .execute(&statements[0].sql)
        .await
        .expect("transfer the table");
    let pulled = pbps_mssql::catalog::introspect(&mut db.conn)
        .await
        .expect("introspect");
    let names: Vec<TableName> = pulled.schema.tables.keys().cloned().collect();

    let (from, to) = &statements[0].renames[0];
    assert_eq!(from, &"dbo.customer".parse::<TableName>().unwrap());
    assert_eq!(
        names,
        vec![to.clone()],
        "the emitter said the table would be at `{to}`; the catalog says `{names:?}`",
        to = to.shown()
    );

    // And the second statement finishes the move it declared.
    db.conn
        .execute(&statements[1].sql)
        .await
        .expect("rename the table");
    let pulled = pbps_mssql::catalog::introspect(&mut db.conn)
        .await
        .expect("introspect");
    assert_eq!(
        pulled.schema.tables.keys().cloned().collect::<Vec<_>>(),
        vec![statements[1].renames[0].1.clone()]
    );

    db.drop().await;
}

/// SPEC §8.1: `__pbps_lock` stops two pipelines applying at once. The gate is
/// the insert itself, not a preceding read — a check-then-insert would let two
/// runners through the check together.
#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn the_lock_admits_one_holder_at_a_time() {
    let mut db = TestDb::create("lock").await;

    pbps_mssql::state::lock(&mut db.conn, "runner-a")
        .await
        .expect("first lock");

    match pbps_mssql::state::lock(&mut db.conn, "runner-b").await {
        Err(pbps_db::LedgerError::Locked(info)) => {
            assert_eq!(info.locked_by, "runner-a", "the holder must be named");
            assert!(!info.locked_at.is_empty());
        }
        other => panic!("the second holder must be refused, got {other:?}"),
    }

    assert!(pbps_mssql::state::unlock(&mut db.conn).await.unwrap());
    assert!(
        !pbps_mssql::state::unlock(&mut db.conn).await.unwrap(),
        "releasing a lock nobody holds is not an error, but it is not a release either"
    );
    pbps_mssql::state::lock(&mut db.conn, "runner-b")
        .await
        .expect("the lock is free again");

    db.drop().await;
}

/// SPEC §7.5, the promise the whole apply model rests on: one plan, one
/// transaction, all or nothing. Only a real engine can show that a statement
/// failing halfway leaves nothing behind — and only with XACT_ABORT ON, without
/// which SQL Server would keep the transaction alive and let the earlier
/// statements commit.
#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn a_failed_statement_rolls_the_whole_plan_back() {
    let mut db = TestDb::create("rollback").await;
    db.conn
        .execute("CREATE TABLE dbo.t (id int NOT NULL);")
        .await
        .expect("create");

    db.conn
        .begin(&Mssql.transaction_framing(&pbps_model::SessionZone::utc()))
        .await
        .expect("begin");
    db.conn
        .execute("ALTER TABLE dbo.t ADD good nvarchar(10) NULL;")
        .await
        .expect("the first statement succeeds");
    assert!(
        db.conn
            .execute("ALTER TABLE dbo.t ADD bad nosuchtype;")
            .await
            .is_err(),
        "the second statement must fail"
    );
    db.conn
        .rollback(&Mssql.transaction_framing(&pbps_model::SessionZone::utc()))
        .await
        .expect("rollback");

    let pulled = pbps_mssql::catalog::introspect(&mut db.conn)
        .await
        .expect("introspect");
    let t = &pulled.schema.tables[&TableName::new("dbo", "t")];
    assert!(
        !t.columns.contains_key("good"),
        "the successful statement must have gone too: {:?}",
        t.columns.keys().collect::<Vec<_>>()
    );

    db.drop().await;
}

/// SPEC §7.4: a SCHEMABINDING view blocks a rename outright, and the report has
/// to say so before anything runs rather than letting the engine refuse
/// mid-apply. The dependency queries are the half no unit test can cover.
#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn rename_impact_finds_the_dependencies_that_block() {
    use pbps_mssql::impact::{RenameTarget, rename_impact};

    let mut db = TestDb::create("impact").await;
    db.conn
        .execute(
            "CREATE TABLE dbo.customer (
                 id int NOT NULL CONSTRAINT pk_customer PRIMARY KEY,
                 email nvarchar(255) NULL,
                 amount decimal(18,2) NOT NULL
                     CONSTRAINT ck_customer_amount CHECK (amount >= 0)
             );",
        )
        .await
        .expect("create table");
    for sql in [
        "CREATE VIEW dbo.v_plain AS SELECT id, email FROM dbo.customer;",
        "CREATE VIEW dbo.v_bound WITH SCHEMABINDING AS SELECT id, email FROM dbo.customer;",
        "CREATE INDEX ix_customer_email ON dbo.customer (email);",
    ] {
        db.conn
            .execute(sql)
            .await
            .unwrap_or_else(|e| panic!("{sql}\n{e}"));
    }

    let target = RenameTarget::Column("dbo.customer.email".parse().unwrap());
    let report = rename_impact(&mut db.conn, &target).await.expect("impact");

    assert_eq!(
        report
            .blocking
            .iter()
            .map(|r| r.name.as_str())
            .collect::<Vec<_>>(),
        ["dbo.v_bound"],
        "only the schema-bound view blocks: {report:?}"
    );
    assert!(
        report.advisory.iter().any(|r| r.name == "dbo.v_plain"),
        "the ordinary view still breaks and must be listed: {report:?}"
    );
    assert!(
        report
            .advisory
            .iter()
            .any(|r| r.name == "ix_customer_email"),
        "an index whose name embeds the column is naming drift: {report:?}"
    );
    // The check names `amount`, not `email`; a report that flagged it would be
    // a report nobody reads.
    assert!(
        !report
            .advisory
            .iter()
            .any(|r| r.name == "ck_customer_amount"),
        "unrelated constraints must not be reported: {report:?}"
    );

    db.drop().await;
}

/// Impact runs before either rename statement. A column rename therefore has
/// to query the pre-rename table even though the plan carries the declared,
/// post-rename table (DECISIONS 416). Otherwise every dependency query joins
/// against NULL and a SCHEMABINDING blocker comes back as an empty report.
#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn a_column_rename_on_a_renamed_table_still_finds_its_blocker() {
    use pbps_model::ColumnChange;
    use pbps_model::TableChange;
    use pbps_model::{Change, ChangeSet, PlannedChange};
    use pbps_mssql::impact::{RenameTarget, rename_impact};

    let mut db = TestDb::create("impact_table_column_rename").await;
    db.conn
        .execute("CREATE TABLE dbo.client (id int NOT NULL, email nvarchar(255) NULL);")
        .await
        .expect("create table");
    db.conn
        .execute(
            "CREATE VIEW dbo.v_bound_client WITH SCHEMABINDING \
             AS SELECT id, email FROM dbo.client;",
        )
        .await
        .expect("create view");

    let changes = ChangeSet {
        changes: vec![
            PlannedChange::new(Change::Table(TableChange::RenameTable {
                uid: "t_aaaaaa".parse().unwrap(),
                from: "dbo.client".parse().unwrap(),
                to: "dbo.customer".parse().unwrap(),
                defaults: Vec::new(),
            })),
            PlannedChange::new(Change::Column(ColumnChange::RenameColumn {
                uid: "c_aaaaaa".parse().unwrap(),
                table: "dbo.customer".parse().unwrap(),
                from: "email".into(),
                to: "contact_email".into(),
                table_was: None,
            })),
        ],
    };
    let after = pbps_model::IdsFile {
        tables: [("t_aaaaaa".parse().unwrap(), "dbo.customer".parse().unwrap())].into(),
        columns: [(
            "c_aaaaaa".parse().unwrap(),
            "dbo.customer.contact_email".parse().unwrap(),
        )]
        .into(),
        ..Default::default()
    };
    let names = pbps_model::plan_names::PlanNames::of(&changes.changes, &after).unwrap();
    let target = pbps_mssql::impact::rename_targets(&names)
        .into_iter()
        .find(|target| matches!(target, RenameTarget::Column(_)))
        .expect("column rename target");
    assert_eq!(target.to_string(), "column dbo.client.email");

    let report = rename_impact(&mut db.conn, &target).await.expect("impact");
    assert_eq!(
        report
            .blocking
            .iter()
            .map(|r| r.name.as_str())
            .collect::<Vec<_>>(),
        ["dbo.v_bound_client"],
        "the pre-rename table's schema-bound view must block: {report:?}"
    );

    db.drop().await;
}

/// The question the offline tests cannot answer: which form `OBJECT_ID`
/// actually resolves.
///
/// Asserted **both ways** on the same table, because the fix rests on the bare
/// form being the broken one. A test of the quoted form alone would pass just
/// as well if `OBJECT_ID` accepted both, and then the bug it is pinning would
/// not exist and neither would the reason for the change.
///
/// The name carries an embedded **period**, not a space. `OBJECT_ID` splits its
/// argument on periods and is otherwise tolerant, so `N'dbo.cust omer'` finds
/// the table and a test built on a space would have passed with the fix
/// reverted — the shape of test this project keeps catching. A period makes
/// the bare form a three-part name, `dbo`.`cust`.`omer`, which names a
/// different object entirely.
#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn object_id_resolves_a_quoted_name_and_not_the_bare_one() {
    let mut db = TestDb::create("object_id_form").await;
    db.conn
        .execute("CREATE TABLE dbo.[cust.omer] (id int NOT NULL);")
        .await
        .expect("create table");

    // Asked as `IS NULL`, so each answer is a plain `int` the seam already
    // reads rather than a nullable one.
    let quoted: i32 = db
        .conn
        .query("SELECT CASE WHEN OBJECT_ID(N'[dbo].[cust.omer]') IS NULL THEN 0 ELSE 1 END;")
        .await
        .expect("quoted")[0]
        .try_get_at(0)
        .unwrap()
        .unwrap();
    assert_eq!(
        quoted, 1,
        "the quoted form is the one the fix sends, and it has to resolve"
    );

    let bare: i32 = db
        .conn
        .query("SELECT CASE WHEN OBJECT_ID(N'dbo.cust.omer') IS NULL THEN 0 ELSE 1 END;")
        .await
        .expect("bare")[0]
        .try_get_at(0)
        .unwrap()
        .unwrap();
    assert_eq!(
        bare, 0,
        "the bare form resolving would mean this bug never existed"
    );

    db.drop().await;
}

/// The bug itself, end to end: a table whose name needs quoting still reports
/// the SCHEMABINDING view that blocks its rename.
///
/// Before the fix `OBJECT_ID` returned NULL here, every dependency query joined
/// against NULL, and the report came back **empty** — which reads as "nothing
/// depends on this". Empty is the dangerous answer, not a loud failure, which
/// is why this needs a real server and its own test.
///
/// The period again, and for the same reason: with a space in the name the
/// bare form still resolves, so this test would have passed against the code
/// it is meant to catch.
#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn a_table_name_needing_quoting_still_reports_what_blocks_its_rename() {
    use pbps_mssql::impact::{RenameTarget, rename_impact};

    let mut db = TestDb::create("impact_quoted").await;
    db.conn
        .execute("CREATE TABLE dbo.[cust.omer] (id int NOT NULL, email nvarchar(255) NULL);")
        .await
        .expect("create table");
    db.conn
        .execute(
            "CREATE VIEW dbo.v_bound_odd WITH SCHEMABINDING \
             AS SELECT id, email FROM dbo.[cust.omer];",
        )
        .await
        .expect("create view");

    let target = RenameTarget::Table(pbps_model::TableName::new("dbo", "cust.omer"));
    let report = rename_impact(&mut db.conn, &target).await.expect("impact");

    assert!(
        !report.is_empty(),
        "an empty report here is the bug: it reads as `nothing depends on this`"
    );
    assert_eq!(
        report
            .blocking
            .iter()
            .map(|r| r.name.as_str())
            .collect::<Vec<_>>(),
        ["dbo.v_bound_odd"],
        "the schema-bound view blocks the rename and must be reported: {report:?}"
    );

    db.drop().await;
}

/// SPEC §7.5: the probes have to count what the engine would actually refuse.
/// Their whole value is the number they report, and only real rows can show
/// that the number is right.
#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn preflight_probes_count_what_the_engine_would_refuse() {
    use pbps_model::ColumnChange;
    use pbps_model::ConstraintChange;
    use pbps_model::{Change, ChangeSet, PlannedChange};

    let mut db = TestDb::create("probes").await;
    db.conn
        .execute(
            "CREATE TABLE dbo.region (region_id int NOT NULL CONSTRAINT pk_region PRIMARY KEY);
             CREATE TABLE dbo.customer (
                 id int NOT NULL,
                 email nvarchar(255) NULL,
                 region_id int NULL,
                 amount decimal(18,2) NOT NULL
             );",
        )
        .await
        .expect("create");
    db.conn
        .execute(
            "INSERT INTO dbo.region VALUES (1);
             INSERT INTO dbo.customer VALUES
                 (1, 'a@example.com', 1, 10.00),
                 (2, NULL,            1, -5.00),
                 (3, NULL,            99, 20.00),
                 (1, 'a@example.com', 1, 30.00);",
        )
        .await
        .expect("insert");

    let cs = ChangeSet {
        changes: vec![
            PlannedChange::new(Change::Column(ColumnChange::AlterColumnNullability {
                uid: "c_aaaaaa".parse().unwrap(),
                column: "dbo.customer.email".parse().unwrap(),
                ty: ty("nvarchar(255)"),
                to_nullable: false,
                through_external_partitions: false,
                collation: None,
            })),
            PlannedChange::new(Change::Constraint(ConstraintChange::AddCheck {
                table: TableName::new("dbo", "customer"),
                name: "ck_customer_amount".into(),
                constraint: pbps_model::CheckConstraint {
                    expression: "[amount] >= 0".into(),
                },
            })),
            PlannedChange::new(Change::Constraint(ConstraintChange::AddForeignKey {
                table: TableName::new("dbo", "customer"),
                name: "fk_customer_region".into(),
                constraint: Box::new(ForeignKey {
                    columns: vec!["region_id".into()],
                    references_table: TableName::new("dbo", "region"),
                    references_columns: vec!["region_id".into()],
                    on_delete: ReferentialAction::NoAction,
                    on_update: ReferentialAction::NoAction,
                }),
            })),
            PlannedChange::new(Change::Constraint(ConstraintChange::AddUnique {
                table: TableName::new("dbo", "customer"),
                name: "uq_customer_id".into(),
                constraint: UniqueConstraint {
                    columns: vec!["id".into()],
                    storage_parameters: Default::default(),
                    filegroup: None,
                },
                clustered: false,
            })),
        ],
    };

    let mut counts = Vec::new();
    for probe in Mssql.fixture_preflight(&cs).probes {
        let rows = db
            .conn
            .query(&probe.sql)
            .await
            .unwrap_or_else(|e| panic!("the engine rejected a probe:\n{}\n{e}", probe.sql));
        let n: i32 = rows[0].try_get_at(0).unwrap().unwrap();
        counts.push((probe.description, n));
    }
    db.drop().await;

    let by = |needle: &str| {
        counts
            .iter()
            .find(|(d, _)| d.contains(needle))
            .unwrap_or_else(|| panic!("no probe mentioning `{needle}` in {counts:?}"))
            .1
    };
    assert_eq!(by("NULLs"), 2, "two rows have a NULL email: {counts:?}");
    assert_eq!(by("check"), 1, "one row has a negative amount: {counts:?}");
    assert_eq!(by("parent"), 1, "one row points at region 99: {counts:?}");
    // Rows, not groups: two rows share id 1.
    assert_eq!(by("collide"), 2, "{counts:?}");
}

/// Issue #142: `sysname` carries no argument, so a narrowing into it used to
/// fall through to the generic `TRY_CONVERT` probe — which truncates into a
/// `sysname` target instead of returning NULL. Measured on this image:
/// `TRY_CONVERT(sysname, REPLICATE(N'x', 129))` returns 128 `x` characters,
/// not NULL, so the old probe reported zero blockers for a value the engine's
/// own `ALTER` refuses with error 2628. The fix reads `sysname`'s real
/// `nvarchar(128)` capacity instead of falling through, and this pins that
/// against the same server: 129 plain characters must be counted and
/// refused, 128 must pass both the probe and the `ALTER`.
///
/// Trailing spaces may be discarded; astral characters occupy two UTF-16
/// units. The explicit SC-collation matrix below also pins that boundary when
/// the database's LEN counts each surrogate pair only once (DECISIONS 493).
#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn narrowing_to_sysname_probes_the_alias_real_capacity() {
    use pbps_model::ColumnChange;
    use pbps_model::{Change, ChangeSet, PlannedChange};

    let mut db = TestDb::create("sysname_probe").await;

    let plan = || ChangeSet {
        changes: vec![PlannedChange::new(Change::Column(
            ColumnChange::AlterColumnType {
                uid: "c_aaaaaa".parse().unwrap(),
                column: "dbo.t.v".parse().unwrap(),
                from: ty("nvarchar(200)"),
                to: ty("sysname"),
                from_nullable: true,
                to_nullable: true,
                through_external_partitions: false,
                from_collation: None,
                to_collation: None,
                using: None,
            },
        ))],
    };

    let emoji = "\u{1F600}"; // one astral character: two UTF-16 code units.
    for (label, value, alter_succeeds) in [
        ("129 plain characters", "x".repeat(129), false),
        ("128 plain characters", "x".repeat(128), true),
        (
            "128 characters plus a trailing space",
            format!("{}{}", "x".repeat(128), " "),
            true,
        ),
        (
            "64 non-BMP characters (128 UTF-16 units)",
            emoji.repeat(64),
            true,
        ),
        (
            "65 non-BMP characters (130 UTF-16 units)",
            emoji.repeat(65),
            false,
        ),
    ] {
        db.conn
            .execute("DROP TABLE IF EXISTS dbo.t; CREATE TABLE dbo.t (v nvarchar(200) NULL);")
            .await
            .unwrap_or_else(|e| panic!("{label}: fixture: {e}"));
        db.conn
            .execute_with(
                "INSERT INTO dbo.t (v) VALUES (@P1);",
                &[pbps_db::Param::from(value.as_str())],
            )
            .await
            .unwrap_or_else(|e| panic!("{label}: insert: {e}"));

        let mut counts = Vec::new();
        for probe in Mssql.fixture_preflight(&plan()).probes {
            let rows = db.conn.query(&probe.sql).await.unwrap_or_else(|e| {
                panic!("{label}: the engine rejected a probe:\n{}\n{e}", probe.sql)
            });
            let n: i32 = rows[0].try_get_at(0).unwrap().unwrap();
            counts.push((probe.description, n));
        }
        let blocked = counts
            .iter()
            .find(|(d, _)| d.contains("too long"))
            .unwrap_or_else(|| panic!("{label}: no `too long` probe in {counts:?}"))
            .1;
        assert_eq!(blocked, i32::from(!alter_succeeds), "{label}: {counts:?}");
        assert!(
            !counts
                .iter()
                .any(|(d, _)| d.starts_with("values in") && !d.contains("too long")),
            "{label}: fell through to the truncating TRY_CONVERT probe: {counts:?}"
        );

        let result = db
            .conn
            .execute("ALTER TABLE dbo.t ALTER COLUMN v sysname NULL;")
            .await;
        assert_eq!(
            result.is_ok(),
            alter_succeeds,
            "{label}: the ALTER's own verdict was {result:?}"
        );
        if let Err(error) = result {
            assert_eq!(
                error.server_error_code().as_deref(),
                Some("2628"),
                "{label}: {error}"
            );
        }
    }

    db.drop().await;
}

/// A binary source is measured in bytes; 200 bytes of UTF-16 text fit in
/// sysname's 256-byte capacity. Keep the original false-blocker control beside
/// the over-capacity and padding matrix below (DECISIONS 493).
#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn narrowing_a_varbinary_source_to_sysname_is_not_falsely_blocked() {
    use pbps_model::ColumnChange;
    use pbps_model::{Change, ChangeSet, PlannedChange};

    let mut db = TestDb::create("sysname_varbin").await;
    db.conn
        .execute(
            "CREATE TABLE dbo.t (v varbinary(200) NULL); \
             INSERT INTO dbo.t (v) VALUES \
             (CAST(REPLICATE(CAST(N'x' AS nvarchar(1)), 100) AS varbinary(200)));",
        )
        .await
        .expect("fixture");

    // Measured: this 200-byte value is exactly 100 UTF-16 characters once
    // `CONVERT` reinterprets the bytes, well inside `sysname`'s 128 — but the
    // broken shape asked `LEN` of the *binary* column, which reports 200.
    let rows = db
        .conn
        .query("SELECT LEN(v), DATALENGTH(v) FROM dbo.t;")
        .await
        .unwrap();
    let len_of_varbinary: i32 = rows[0].try_get_at(0).unwrap().unwrap();
    let bytes: i32 = rows[0].try_get_at(1).unwrap().unwrap();
    assert_eq!((len_of_varbinary, bytes), (200, 200));

    let cs = ChangeSet {
        changes: vec![PlannedChange::new(Change::Column(
            ColumnChange::AlterColumnType {
                uid: "c_aaaaaa".parse().unwrap(),
                column: "dbo.t.v".parse().unwrap(),
                from: ty("varbinary(200)"),
                to: ty("sysname"),
                from_nullable: true,
                to_nullable: true,
                through_external_partitions: false,
                from_collation: None,
                to_collation: None,
                using: None,
            },
        ))],
    };
    for probe in Mssql.fixture_preflight(&cs).probes {
        let rows = db
            .conn
            .query(&probe.sql)
            .await
            .unwrap_or_else(|e| panic!("the engine rejected a probe:\n{}\n{e}", probe.sql));
        let n: i32 = rows[0].try_get_at(0).unwrap().unwrap();
        assert_eq!(n, 0, "{}: reported a blocker: {n}", probe.description);
    }

    db.conn
        .execute("ALTER TABLE dbo.t ALTER COLUMN v sysname NULL;")
        .await
        .unwrap_or_else(|e| panic!("the ALTER a clean probe promised was refused: {e}"));
    let rows = db.conn.query("SELECT LEN(v) FROM dbo.t;").await.unwrap();
    let len_after: i32 = rows[0].try_get_at(0).unwrap().unwrap();
    assert_eq!(len_after, 100);

    db.drop().await;
}

// Keep the probe and actual ALTER on exactly the same stored value. Collect
// verdicts until after cleanup so a reverted-probe failure leaves no database.
async fn unicode_capacity_verdict(
    db: &mut TestDb,
    from: &str,
    source_collation: &str,
    to: &str,
    value: &str,
) -> (i32, Result<(), String>) {
    use pbps_model::ColumnChange;
    use pbps_model::{Change, ChangeSet, PlannedChange};
    db.conn
        .execute(&format!(
            "DROP TABLE IF EXISTS dbo.t; CREATE TABLE dbo.t(v {from}{source_collation} NULL);"
        ))
        .await
        .expect("create capacity fixture");
    // A separate batch avoids binding the INSERT against the preceding
    // fixture's type when this iteration changes the source family.
    db.conn
        .execute(&format!("INSERT dbo.t(v) VALUES ({value});"))
        .await
        .expect("insert capacity fixture");
    let changes = ChangeSet {
        changes: vec![PlannedChange::new(Change::Column(
            ColumnChange::AlterColumnType {
                uid: "c_aaaaaa".parse().unwrap(),
                column: "dbo.t.v".parse().unwrap(),
                from: ty(from),
                to: ty(to),
                from_nullable: true,
                to_nullable: true,
                through_external_partitions: false,
                from_collation: None,
                to_collation: None,
                using: None,
            },
        ))],
    };
    let preflight = Mssql.fixture_preflight(&changes);
    assert_eq!(preflight.probes.len(), 1, "{from} -> {to}");
    let probe = &preflight.probes[0];
    let rows = db
        .conn
        .query(&probe.sql)
        .await
        .unwrap_or_else(|error| panic!("{from} -> {to}: {}: {error}", probe.sql));
    let blocked = rows[0].try_get_at::<i32>(0).unwrap().unwrap();
    let result = db
        .conn
        .execute(&format!("ALTER TABLE dbo.t ALTER COLUMN v {to} NULL;"))
        .await
        .map(|_| ())
        .map_err(|error| {
            error
                .server_error_code()
                .unwrap_or_else(|| error.to_string())
        });
    (blocked, result)
}

#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn unicode_capacity_matches_alter_under_supplementary_character_collations() {
    let mut db =
        TestDb::create_collated("unicode_capacity461", "Latin1_General_100_CI_AS_SC_UTF8").await;
    let rows = db.conn
        .query("SELECT LEN(CONVERT(nvarchar(max),0x3DD800DE)), DATALENGTH(CONVERT(nvarchar(max),0x3DD800DE));")
        .await
        .expect("measure astral character units");
    assert_eq!(rows[0].try_get_at::<i64>(0).unwrap(), Some(1));
    assert_eq!(rows[0].try_get_at::<i64>(1).unwrap(), Some(4));
    let mut verdicts = Vec::new();
    for to in ["sysname", "nvarchar(128)", "nchar(128)"] {
        for (from, collation) in [
            ("nvarchar(300)", ""),
            ("nchar(300)", ""),
            ("varchar(600)", " COLLATE Latin1_General_100_CI_AS_SC_UTF8"),
            // SQL Server rejects legacy ntext under SC/UTF8 collations.
            ("ntext", " COLLATE Latin1_General_100_CI_AS"),
        ] {
            for (value, fits) in [
                ("REPLICATE(CONVERT(nvarchar(max),0x3DD800DE),64)", true),
                ("REPLICATE(CONVERT(nvarchar(max),0x3DD800DE),65)", false),
                ("REPLICATE(CONVERT(nvarchar(max),0x3DD800DE),64)+N' '", true),
                ("REPLICATE(N'x',128)", true),
                ("REPLICATE(N'x',129)", false),
                ("REPLICATE(N'x',128)+N' '", true),
                ("N''", true),
                ("NULL", true),
            ] {
                let result = unicode_capacity_verdict(&mut db, from, collation, to, value).await;
                verdicts.push((format!("{from} -> {to}: {value}"), fits, result));
            }
        }
    }
    db.drop().await;
    for (label, fits, (blocked, alter)) in verdicts {
        assert_eq!(alter.is_ok(), fits, "{label}: ALTER {alter:?}");
        if !fits {
            assert_eq!(
                alter.as_ref().err().map(String::as_str),
                Some("2628"),
                "{label}"
            );
        }
        assert_eq!(blocked, i32::from(!fits), "{label}: ALTER {alter:?}");
    }
}

#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn binary_unicode_capacity_preserves_zero_padding_and_rejects_nonzero_suffixes() {
    let mut db = TestDb::create("binary_capacity472").await;
    let mut verdicts = Vec::new();
    for to in ["sysname", "nvarchar(128)", "nchar(128)"] {
        for from in ["binary(600)", "varbinary(600)", "varbinary(max)"] {
            for (value, bounded_fits, max_fits) in [
                ("CONVERT(varbinary(max),REPLICATE(N'x',100))", true, true),
                ("CONVERT(varbinary(max),REPLICATE(N'x',128))", true, true),
                ("CONVERT(varbinary(max),REPLICATE(N'x',129))", false, false),
                (
                    "CONVERT(varbinary(max),REPLICATE(N'x',128)+N' ')",
                    false,
                    true,
                ),
                (
                    "CONVERT(varbinary(max),REPLICATE(N'x',128))+0x0000",
                    true,
                    false,
                ),
                (
                    "CONVERT(varbinary(max),REPLICATE(N'x',128))+0x00",
                    true,
                    false,
                ),
                (
                    "CONVERT(varbinary(max),REPLICATE(N'x',128))+0x01",
                    false,
                    false,
                ),
                (
                    "CONVERT(varbinary(max),REPLICATE(N'x',128))+0x0001",
                    false,
                    false,
                ),
                ("0x", true, true),
                ("NULL", true, true),
            ] {
                let fits = if from == "varbinary(max)" {
                    max_fits
                } else {
                    bounded_fits
                };
                let result = unicode_capacity_verdict(&mut db, from, "", to, value).await;
                verdicts.push((format!("{from} -> {to}: {value}"), fits, result));
            }
        }
        // Other non-character sources must retain ordinary conversion checks.
        let result = unicode_capacity_verdict(&mut db, "int", "", to, "42").await;
        verdicts.push((format!("int -> {to}"), true, result));
    }
    db.drop().await;
    for (label, fits, (blocked, alter)) in verdicts {
        assert_eq!(alter.is_ok(), fits, "{label}: ALTER {alter:?}");
        if !fits {
            assert_eq!(
                alter.as_ref().err().map(String::as_str),
                Some("2628"),
                "{label}"
            );
        }
        assert_eq!(blocked, i32::from(!fits), "{label}: ALTER {alter:?}");
    }
}

/// A default this engine fills every row from is not counted as a missing
/// value.
///
/// `has_required_add_value_source` is lexical and deliberately conservative:
/// it asks "could this expression mean NULL?" by looking for the word, and
/// `NULLIF` is one of the words. Measured, `NULLIF(1, 2)` fills every row and
/// `NULLIF(1, 1)` is refused — one word, both answers — so the count is kept
/// only for a value this crate can read without running anything. The negative
/// cases are the point: no default and a literal `NULL` must still be counted,
/// or the fix would be a probe switched off.
#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn a_default_this_engine_fills_every_row_from_is_not_counted_as_missing() {
    let mut db = TestDb::create("addvalue").await;
    let name = TableName::new("dbo", "t");

    // (default, rows the probe counts, whether the engine refuses the ALTER)
    for (default, counted_rows, engine_refuses) in [
        // The engine evaluates it to `1` and takes the change.
        (Some("NULLIF(1, 2)"), None, false),
        // An expression this crate will not evaluate: no probe, rather than a
        // guess in either direction (DECISIONS 124's rule).
        (Some("NULLIF(1, 1)"), None, true),
        // Both halves the count still exists for.
        (Some("NULL"), Some(3), true),
        (None, Some(3), true),
        // #297: a commented `NULL` is still `NULL`, and still refused.
        (Some("NULL /* reason */"), Some(3), true),
        (
            Some("(/* a /* nested */ comment */ NULL) -- reason"),
            Some(3),
            true,
        ),
        // And a comment that only says NULL is no value at all.
        (Some("1 /* NULL */"), None, false),
    ] {
        db.conn
            .execute(
                "DROP TABLE IF EXISTS dbo.t;
                 CREATE TABLE dbo.t (id int);
                 INSERT INTO dbo.t VALUES (1), (2), (3);",
            )
            .await
            .expect("the fixture");

        let mut before = Table::default();
        before.columns.insert("id".into(), Column::new(ty("int")));
        let mut after = before.clone();
        let mut added = Column::new(ty("int")).not_null();
        added.value_source = default.map_or(pbps_model::ValueSource::None, |text| {
            pbps_model::ValueSource::Default(text.into())
        });
        after.columns.insert("c".into(), added);

        let mut base = Schema::default();
        base.tables.insert(name.clone(), before);
        let mut declared = Schema::default();
        declared.tables.insert(name.clone(), after);
        let base_ids = mint_ids(&base, &IdsFile::default(), &[]);
        let ids = mint_ids(&declared, &base_ids, &[]);
        let cs = plan(&base, &base_ids, &declared, &ids);

        let mut measured = Vec::new();
        for probe in Mssql.fixture_preflight(&cs).probes {
            let rows = db
                .conn
                .query(&probe.sql)
                .await
                .unwrap_or_else(|e| panic!("the engine rejected a probe:\n{}\n{e}", probe.sql));
            let n: i32 = rows[0].try_get_at(0).unwrap().unwrap();
            measured.push((probe.description, n));
        }
        let missing: Vec<i32> = measured
            .iter()
            .filter(|(description, _)| description.contains("no value for the new NOT NULL column"))
            .map(|(_, n)| *n)
            .collect();
        assert_eq!(
            missing,
            counted_rows.map_or_else(Vec::new, |n| vec![n]),
            "default {default:?}: {measured:#?}"
        );

        // And the engine's own verdict on the very change the probe judged.
        let refused = db
            .conn
            .execute(&format!(
                "ALTER TABLE dbo.t ADD c int NOT NULL{}",
                default.map_or(String::new(), |d| format!(" DEFAULT {d}"))
            ))
            .await
            .err();
        assert_eq!(
            refused.is_some(),
            engine_refuses,
            "default {default:?}: the engine said {refused:?}"
        );
    }

    db.drop().await;
}

/// A character count cannot answer whether a Unicode value survives the
/// target code page, or whether it fits a UTF-8 target's byte bound. The
/// round-trip probe must count both before ALTER changes or refuses them.
#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn unicode_to_varchar_probes_character_loss() {
    use pbps_model::ColumnChange;
    use pbps_model::{Change, ChangeSet, PlannedChange};

    let plan = |column: &str, from: &str, to: &str| ChangeSet {
        changes: vec![PlannedChange::new(Change::Column(
            ColumnChange::AlterColumnType {
                uid: "c_aaaaaa".parse().unwrap(),
                column: column.parse().unwrap(),
                from: ty(from),
                to: ty(to),
                from_nullable: true,
                to_nullable: true,
                through_external_partitions: false,
                from_collation: None,
                to_collation: None,
                using: None,
            },
        ))],
    };
    async fn counts(conn: &mut Conn, plan: &ChangeSet) -> std::collections::BTreeMap<String, i32> {
        let mut counts = std::collections::BTreeMap::new();
        for probe in Mssql.fixture_preflight(plan).probes {
            let rows = conn
                .query(&probe.sql)
                .await
                .unwrap_or_else(|e| panic!("the engine rejected a probe:\n{}\n{e}", probe.sql));
            counts.insert(probe.description, rows[0].try_get_at(0).unwrap().unwrap());
        }
        counts
    }
    let count = |counts: &std::collections::BTreeMap<String, i32>, needle: &str| {
        *counts
            .iter()
            .find(|(description, _)| description.contains(needle))
            .unwrap_or_else(|| panic!("no probe mentioning `{needle}` in {counts:?}"))
            .1
    };

    // The legacy database code page cannot represent the three characters.
    // They fit varchar(20), so the old LEN-only probe reported clean while
    // ALTER stored three question marks.
    let mut legacy = TestDb::create("unicode_narrow_legacy").await;
    legacy
        .conn
        .execute(
            "CREATE TABLE dbo.t (label nvarchar(20) NULL);\n\
             INSERT dbo.t VALUES (N'王小明');\n\
             CREATE TABLE dbo.old_text (label ntext NULL);\n\
             INSERT dbo.old_text VALUES (N'王小明');\n\
             CREATE TABLE dbo.max_text (label nvarchar(20) NULL);\n\
             INSERT dbo.max_text VALUES (N'王小明');\n\
             CREATE TABLE dbo.system_name (label sysname NULL);\n\
             INSERT dbo.system_name VALUES (N'王小明');\n\
             CREATE TABLE dbo.legacy_text_target (label nvarchar(20) NULL);\n\
             INSERT dbo.legacy_text_target VALUES (N'王小明');\n\
             CREATE TABLE dbo.alias_target (label nvarchar(20) NULL);\n\
             INSERT dbo.alias_target VALUES (N'王小明');\n\
             CREATE TABLE dbo.utf8_source (label varchar(20) COLLATE Latin1_General_100_CI_AS_SC_UTF8 NULL);\n\
             INSERT dbo.utf8_source VALUES (N'王小明');\n\
             CREATE TABLE dbo.utf8_widening (label varchar(20) COLLATE Latin1_General_100_CI_AS_SC_UTF8 NULL);\n\
             INSERT dbo.utf8_widening VALUES (N'王小明');\n\
             CREATE TABLE dbo.legacy_code_page_text (label text COLLATE Chinese_PRC_CI_AS NULL);\n\
             INSERT dbo.legacy_code_page_text VALUES (N'王小明');",
        )
        .await
        .unwrap();
    let measured = counts(
        &mut legacy.conn,
        &plan("dbo.t.label", "nvarchar(20)", "varchar(20)"),
    )
    .await;
    assert_eq!(count(&measured, "too long"), 0, "{measured:?}");
    assert_eq!(
        count(&measured, "changed when converted"),
        1,
        "{measured:?}"
    );
    legacy
        .conn
        .execute("ALTER TABLE dbo.t ALTER COLUMN label varchar(20) NULL;")
        .await
        .unwrap();
    let rows = legacy.conn.query("SELECT label FROM dbo.t;").await.unwrap();
    let changed: &str = rows[0].try_get_at(0).unwrap().unwrap();
    assert_eq!(changed, "???");
    let measured = counts(
        &mut legacy.conn,
        &plan("dbo.old_text.label", "ntext", "varchar(20)"),
    )
    .await;
    assert_eq!(count(&measured, "too long"), 0, "{measured:?}");
    assert_eq!(
        count(&measured, "changed when converted"),
        1,
        "{measured:?}"
    );
    legacy
        .conn
        .execute("ALTER TABLE dbo.old_text ALTER COLUMN label varchar(20) NULL;")
        .await
        .unwrap();
    let rows = legacy
        .conn
        .query("SELECT label FROM dbo.old_text;")
        .await
        .unwrap();
    let changed: &str = rows[0].try_get_at(0).unwrap().unwrap();
    assert_eq!(changed, "???");
    let measured = counts(
        &mut legacy.conn,
        &plan("dbo.max_text.label", "nvarchar(20)", "varchar(max)"),
    )
    .await;
    assert_eq!(measured.len(), 1, "{measured:?}");
    assert_eq!(
        count(&measured, "changed when converted"),
        1,
        "{measured:?}"
    );
    legacy
        .conn
        .execute("ALTER TABLE dbo.max_text ALTER COLUMN label varchar(max) NULL;")
        .await
        .unwrap();
    let rows = legacy
        .conn
        .query("SELECT label FROM dbo.max_text;")
        .await
        .unwrap();
    let changed: &str = rows[0].try_get_at(0).unwrap().unwrap();
    assert_eq!(changed, "???");
    let measured = counts(
        &mut legacy.conn,
        &plan("dbo.system_name.label", "sysname", "varchar(max)"),
    )
    .await;
    assert_eq!(measured.len(), 1, "{measured:?}");
    assert_eq!(
        count(&measured, "changed when converted"),
        1,
        "{measured:?}"
    );
    legacy
        .conn
        .execute("ALTER TABLE dbo.system_name ALTER COLUMN label varchar(max) NULL;")
        .await
        .unwrap();
    let rows = legacy
        .conn
        .query("SELECT label FROM dbo.system_name;")
        .await
        .unwrap();
    let changed: &str = rows[0].try_get_at(0).unwrap().unwrap();
    assert_eq!(changed, "???");
    let measured = counts(
        &mut legacy.conn,
        &plan("dbo.legacy_text_target.label", "nvarchar(20)", "text"),
    )
    .await;
    assert_eq!(measured.len(), 1, "{measured:?}");
    assert_eq!(
        count(&measured, "changed when converted"),
        1,
        "{measured:?}"
    );
    legacy
        .conn
        .execute("ALTER TABLE dbo.legacy_text_target ALTER COLUMN label text NULL;")
        .await
        .unwrap();
    let rows = legacy
        .conn
        .query("SELECT CONVERT(varchar(max), label) FROM dbo.legacy_text_target;")
        .await
        .unwrap();
    let changed: &str = rows[0].try_get_at(0).unwrap().unwrap();
    assert_eq!(changed, "???");
    let measured = counts(
        &mut legacy.conn,
        &plan(
            "dbo.alias_target.label",
            "nvarchar(20)",
            "character varying(max)",
        ),
    )
    .await;
    assert_eq!(measured.len(), 1, "{measured:?}");
    assert_eq!(
        count(&measured, "changed when converted"),
        1,
        "{measured:?}"
    );
    legacy
        .conn
        .execute("ALTER TABLE dbo.alias_target ALTER COLUMN label varchar(max) NULL;")
        .await
        .unwrap();
    let rows = legacy
        .conn
        .query("SELECT label FROM dbo.alias_target;")
        .await
        .unwrap();
    let changed: &str = rows[0].try_get_at(0).unwrap().unwrap();
    assert_eq!(changed, "???");
    let measured = counts(
        &mut legacy.conn,
        &plan("dbo.utf8_source.label", "varchar(20)", "varchar(10)"),
    )
    .await;
    assert_eq!(count(&measured, "too long"), 0, "{measured:?}");
    assert_eq!(
        count(&measured, "changed when converted"),
        1,
        "{measured:?}"
    );
    legacy
        .conn
        .execute("ALTER TABLE dbo.utf8_source ALTER COLUMN label varchar(10) NULL;")
        .await
        .unwrap();
    let rows = legacy
        .conn
        .query("SELECT label FROM dbo.utf8_source;")
        .await
        .unwrap();
    let changed: &str = rows[0].try_get_at(0).unwrap().unwrap();
    assert_eq!(changed, "???");
    let measured = counts(
        &mut legacy.conn,
        &plan("dbo.utf8_widening.label", "varchar(20)", "varchar(max)"),
    )
    .await;
    assert_eq!(measured.len(), 1, "{measured:?}");
    assert_eq!(
        count(&measured, "changed when converted"),
        1,
        "{measured:?}"
    );
    legacy
        .conn
        .execute("ALTER TABLE dbo.utf8_widening ALTER COLUMN label varchar(max) NULL;")
        .await
        .unwrap();
    let rows = legacy
        .conn
        .query("SELECT label FROM dbo.utf8_widening;")
        .await
        .unwrap();
    let changed: &str = rows[0].try_get_at(0).unwrap().unwrap();
    assert_eq!(changed, "???");
    let measured = counts(
        &mut legacy.conn,
        &plan("dbo.legacy_code_page_text.label", "text", "varchar(max)"),
    )
    .await;
    assert_eq!(measured.len(), 1, "{measured:?}");
    assert_eq!(
        count(&measured, "changed when converted"),
        1,
        "{measured:?}"
    );
    legacy
        .conn
        .execute("ALTER TABLE dbo.legacy_code_page_text ALTER COLUMN label varchar(max) NULL;")
        .await
        .unwrap();
    let rows = legacy
        .conn
        .query("SELECT label FROM dbo.legacy_code_page_text;")
        .await
        .unwrap();
    let changed: &str = rows[0].try_get_at(0).unwrap().unwrap();
    assert_eq!(changed, "???");
    legacy.drop().await;

    // Under a UTF-8 database default the characters survive, but varchar(4)
    // holds only the first three-byte character. LEN still answers 3 <= 4;
    // the round trip catches the byte truncation that makes ALTER refuse.
    let mut utf8 =
        TestDb::create_collated("unicode_narrow_utf8", "Latin1_General_100_CI_AS_SC_UTF8").await;
    utf8.conn
        .execute(
            "CREATE TABLE dbo.t (label nvarchar(20) NULL);\n\
             INSERT dbo.t VALUES (N'王小明');",
        )
        .await
        .unwrap();
    let measured = counts(
        &mut utf8.conn,
        &plan("dbo.t.label", "nvarchar(20)", "varchar(4)"),
    )
    .await;
    assert_eq!(count(&measured, "too long"), 0, "{measured:?}");
    assert_eq!(
        count(&measured, "changed when converted"),
        1,
        "{measured:?}"
    );
    let err = utf8
        .conn
        .execute("ALTER TABLE dbo.t ALTER COLUMN label varchar(4) NULL;")
        .await
        .unwrap_err();
    assert!(err.to_string().contains("2628"), "{err}");
    utf8.drop().await;
}

/// A unique index is a constraint, and a *filtered* one constrains only the
/// rows its predicate keeps. Both halves are claims about this engine, and
/// both decide whether a valid plan is refused, so the engine answers them:
/// the index that must fail is created and fails, and the one that must
/// succeed is created and succeeds.
///
/// Ignoring the filter would have reported the two duplicates below and
/// refused a plan SQL Server accepts without complaint.
#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn a_unique_index_is_probed_and_a_filtered_one_only_over_the_rows_it_keeps() {
    use pbps_model::IndexChange;
    use pbps_model::{Change, ChangeSet, PlannedChange};

    let mut db = TestDb::create("uniqidx").await;
    db.conn
        .execute(
            "CREATE TABLE dbo.customer (
                 id int NOT NULL,
                 email nvarchar(255) NULL,
                 deleted_at datetime2 NULL
             );
             INSERT INTO dbo.customer VALUES
                 (1, N'a@example.com', NULL),
                 (2, N'b@example.com', NULL),
                 (3, N'c@example.com', '2020-01-01'),
                 (4, N'c@example.com', '2020-01-01');",
        )
        .await
        .expect("create");

    let index = |unique: bool, filter: Option<&str>| {
        Change::Index(IndexChange::AddIndex {
            table: TableName::new("dbo", "customer"),
            name: "ix_customer_email".into(),
            index: Box::new(Index {
                columns: vec![IndexColumn {
                    key: pbps_model::IndexKey::Column("email".into()),
                    descending: false,
                    opclass: None,
                    collation: None,
                    opclass_parameters: Default::default(),
                }],
                include: Vec::new(),
                unique,
                filter: filter.map(str::to_owned),
                method: Default::default(),
                storage_parameters: Default::default(),
                filegroup: None,
            }),
            clustered: false,
            rehearsal: None,
        })
    };
    let one = |change: Change| ChangeSet {
        changes: vec![PlannedChange::new(change)],
    };

    // A plain index constrains nothing, so there is nothing to count.
    assert!(
        Mssql
            .fixture_preflight(&one(index(false, None)))
            .probes
            .is_empty(),
        "a plain index is not probed"
    );

    let probes = Mssql.fixture_preflight(&one(index(true, None))).probes;
    assert_eq!(probes.len(), 1, "{probes:?}");
    let rows = db
        .conn
        .query(&probes[0].sql)
        .await
        .unwrap_or_else(|e| panic!("the engine rejected a probe:\n{}\n{e}", probes[0].sql));
    let n: i32 = rows[0].try_get_at(0).unwrap().unwrap();
    // Rows, not groups: the two rows sharing c@example.com.
    assert_eq!(n, 2, "{}", probes[0].sql);

    let filtered = Mssql
        .fixture_preflight(&one(index(true, Some("[deleted_at] IS NULL"))))
        .probes;
    assert_eq!(filtered.len(), 1, "{filtered:?}");
    let rows = db
        .conn
        .query(&filtered[0].sql)
        .await
        .unwrap_or_else(|e| panic!("the engine rejected a probe:\n{}\n{e}", filtered[0].sql));
    let n: i32 = rows[0].try_get_at(0).unwrap().unwrap();
    assert_eq!(
        n, 0,
        "the duplicates are both deleted, so the filter exempts them: {}",
        filtered[0].sql
    );

    // What the engine does with the same two statements, which is the whole
    // reason either count is worth reporting.
    let refused = db
        .conn
        .execute("CREATE UNIQUE INDEX ix_a ON dbo.customer (email);")
        .await;
    assert!(
        refused.is_err(),
        "the unfiltered index must fail on the duplicates the probe counted"
    );
    db.conn
        .execute("CREATE UNIQUE INDEX ix_b ON dbo.customer (email) WHERE deleted_at IS NULL;")
        .await
        .expect("the filtered index exempts the deleted duplicates and is created");

    db.drop().await;
}

/// A filtered index's predicate is the user's text, and its literals are
/// coerced to the type the column has *when the query runs*. `AddIndex` runs
/// after `AlterColumnType`, so a probe taken before the retype asks a
/// different question from the one the engine will answer — and asks it in the
/// direction that refuses a valid plan.
///
/// Live because both halves are claims about this engine's comparison
/// precedence, and DECISIONS 152 is the record of the last time believing
/// those without measuring them was wrong.
#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn a_filtered_predicate_reads_a_retyped_column_through_the_type_it_has_now() {
    use pbps_model::ColumnChange;
    use pbps_model::IndexChange;
    use pbps_model::{Change, ChangeSet, PlannedChange};

    let mut db = TestDb::create("uniqidxretype").await;
    db.conn
        .execute(
            "CREATE TABLE dbo.customer (
                 id int NOT NULL,
                 email nvarchar(255) NULL,
                 flag int NULL
             );
             INSERT INTO dbo.customer VALUES
                 (1, N'a@example.com', 1),
                 (2, N'a@example.com', 1);",
        )
        .await
        .expect("create");

    // What the predicate keeps while `flag` is still `int`: the literal is
    // converted to `int`, so `1 = 1` and both duplicates are in the filtered
    // set. A probe taken now counts a collision.
    let rows = db
        .conn
        .query("SELECT COUNT(*) FROM dbo.customer WHERE flag = '01';")
        .await
        .expect("count over the stored type");
    let before: i32 = rows[0].try_get_at(0).unwrap().unwrap();
    assert_eq!(before, 2, "'01' is converted to int and matches flag = 1");

    db.conn
        .execute("ALTER TABLE dbo.customer ALTER COLUMN flag varchar(2);")
        .await
        .expect("retype");

    // What it keeps afterwards: string comparison, and `'1'` is not `'01'`.
    let rows = db
        .conn
        .query("SELECT COUNT(*) FROM dbo.customer WHERE flag = '01';")
        .await
        .expect("count over the new type");
    let after: i32 = rows[0].try_get_at(0).unwrap().unwrap();
    assert_eq!(
        after, 0,
        "'1' does not equal '01' once the column is varchar"
    );

    // So the plan is valid: the engine creates the index over no rows at all.
    db.conn
        .execute("CREATE UNIQUE INDEX ix_flagged ON dbo.customer (email) WHERE flag = '01';")
        .await
        .expect("the retyped column exempts both duplicates and the index is created");

    // Which is why the probe is not taken at all when the plan retypes a
    // column of the table: the count it could produce here is 2, and 2 refuses
    // the plan the engine just accepted.
    let probes = Mssql
        .fixture_preflight(&ChangeSet {
            changes: vec![
                PlannedChange::new(Change::Column(ColumnChange::AlterColumnType {
                    uid: "c_bbbbbb".parse().unwrap(),
                    column: TableName::new("dbo", "customer").column("flag"),
                    from: ColumnType::simple("int"),
                    to: ColumnType::new("varchar", vec![pbps_model::TypeArg::Int(2)]),
                    from_nullable: true,
                    to_nullable: true,
                    through_external_partitions: false,
                    from_collation: None,
                    to_collation: None,
                    using: None,
                })),
                PlannedChange::new(Change::Index(IndexChange::AddIndex {
                    table: TableName::new("dbo", "customer"),
                    name: "ix_flagged".into(),
                    index: Box::new(Index {
                        columns: vec![IndexColumn {
                            key: pbps_model::IndexKey::Column("email".into()),
                            descending: false,
                            opclass: None,
                            collation: None,
                            opclass_parameters: Default::default(),
                        }],
                        include: Vec::new(),
                        unique: true,
                        filter: Some("flag = '01'".into()),
                        method: Default::default(),
                        storage_parameters: Default::default(),
                        filegroup: None,
                    }),
                    clustered: false,
                    rehearsal: None,
                })),
            ],
        })
        .probes;
    assert!(
        !probes.iter().any(|p| p.description.contains("collide")),
        "{probes:?}"
    );

    db.drop().await;
}

/// `order_key` runs every row change before every constraint a plan adds, so
/// the rows a `UNIQUE` or a `PRIMARY KEY` will meet are the ones the plan
/// leaves. Counting the rows standing now refused a plan that deletes its own
/// duplicate first (DECISIONS 175).
///
/// Live because the fix is a claim about what this engine counts: the probes
/// now group over a derived table that subtracts the plan's deletes and unions
/// its inserts, and only a real server can say the number that comes back is
/// the number `ADD CONSTRAINT` would refuse.
#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn a_key_probe_counts_the_rows_the_plan_will_leave() {
    use pbps_model::ConstraintChange;
    use pbps_model::RowChange;
    use pbps_model::{Change, ChangeSet, PlannedChange};

    let mut db = TestDb::create("keyafter").await;
    db.conn
        .execute(
            "CREATE TABLE dbo.customer (code varchar(20) NOT NULL, email nvarchar(255) NULL);
             INSERT INTO dbo.customer VALUES ('keep', 'a@example.com'), ('dup', 'a@example.com');",
        )
        .await
        .expect("create");

    let unique = PlannedChange::new(Change::Constraint(ConstraintChange::AddUnique {
        table: TableName::new("dbo", "customer"),
        name: "uq_email".into(),
        constraint: UniqueConstraint {
            columns: vec!["email".into()],
            storage_parameters: Default::default(),
            filegroup: None,
        },
        clustered: false,
    }));
    let delete = PlannedChange::new(Change::Row(RowChange::DeleteRow {
        table: TableName::new("dbo", "customer"),
        key_column: "code".into(),
        key: pbps_model::RowKey::from("dup"),
        cause: pbps_model::change::DeleteCause::Undeclared,
        dropped: Default::default(),
        row: Default::default(),
        types: Default::default(),
        after_types: Default::default(),
        key_type: None,
    }));

    let count = |changes: Vec<PlannedChange>| {
        let cs = ChangeSet { changes };
        Mssql
            .fixture_preflight(&cs)
            .probes
            .into_iter()
            .find(|p| p.description.contains("collide"))
            .map(|p| p.sql)
    };
    let standing = count(vec![unique.clone()]).expect("a probe");
    let after_delete = count(vec![delete, unique]).expect("a probe");

    let mut counted = Vec::new();
    for sql in [&standing, &after_delete] {
        let rows = db
            .conn
            .query(sql)
            .await
            .unwrap_or_else(|e| panic!("the engine rejected a probe:\n{sql}\n{e}"));
        counted.push(rows[0].try_get_at::<i32>(0).unwrap().unwrap());
    }
    let (now, left) = (counted[0], counted[1]);
    db.drop().await;

    // Two rows share an address today, and the engine would refuse both.
    assert_eq!(now, 2, "{standing}");
    // The plan deletes one of them first, and then there is nothing to refuse.
    assert_eq!(left, 0, "{after_delete}");
}

/// A probe runs before the first statement, so a column the same plan is
/// *adding* is not there to be read — and every probe over one was
/// `Msg 207, Invalid column name`, which the runner reports as unchecked and
/// the apply then proceeds past (DECISIONS 124, 171).
///
/// Live because every claim in that fix is a claim about this engine: that
/// naming the column throws, that `ADD col NULL DEFAULT x` leaves the existing
/// rows NULL while `NOT NULL DEFAULT` backfills them, and that the counts the
/// substituted probes report are the ones the constraints would refuse. A unit
/// test can only check that the SQL says what I think it says.
#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn probes_over_a_column_this_plan_adds_run_and_count_what_the_engine_refuses() {
    use pbps_model::ColumnChange;
    use pbps_model::ConstraintChange;
    use pbps_model::{Change, ChangeSet, PlannedChange};

    let mut db = TestDb::create("addedcol").await;
    db.conn
        .execute(
            "CREATE TABLE dbo.region (region_id varchar(10) NOT NULL CONSTRAINT pk_r PRIMARY KEY);
             CREATE TABLE dbo.customer (id int NOT NULL);
             INSERT INTO dbo.region VALUES ('eu');
             INSERT INTO dbo.customer VALUES (1), (2), (3);",
        )
        .await
        .expect("create");

    let add = |nullable: bool, default: Option<&str>| {
        let mut column = pbps_model::Column::new(ty("varchar(10)"));
        column.nullable = nullable;
        column.value_source = default.map_or(pbps_model::ValueSource::None, |text| {
            pbps_model::ValueSource::Default(text.into())
        });
        PlannedChange::new(Change::Column(ColumnChange::AddColumn {
            uid: "c_cccccc".parse().unwrap(),
            table: TableName::new("dbo", "customer"),
            name: "region_id".into(),
            column: Box::new(column),
        }))
    };
    let unique = PlannedChange::new(Change::Constraint(ConstraintChange::AddUnique {
        table: TableName::new("dbo", "customer"),
        name: "uq_region".into(),
        constraint: UniqueConstraint {
            columns: vec!["region_id".into()],
            storage_parameters: Default::default(),
            filegroup: None,
        },
        clustered: false,
    }));
    let fk = PlannedChange::new(Change::Constraint(ConstraintChange::AddForeignKey {
        table: TableName::new("dbo", "customer"),
        name: "fk_customer_region".into(),
        constraint: Box::new(ForeignKey {
            columns: vec!["region_id".into()],
            references_table: TableName::new("dbo", "region"),
            references_columns: vec!["region_id".into()],
            on_delete: ReferentialAction::NoAction,
            on_update: ReferentialAction::NoAction,
        }),
    }));

    let mut counts = Vec::new();
    for (label, changes) in [
        // Nullable: the engine backfills nothing, so all three rows are NULL —
        // exempt from the foreign key, and one NULL too many for the unique.
        (
            "nullable",
            vec![add(true, Some("'zz'")), unique.clone(), fk.clone()],
        ),
        // NOT NULL with a constant default: all three rows are backfilled with
        // it, so all three collide and all three reference a real parent.
        (
            "backfilled",
            vec![add(false, Some("'eu'")), unique.clone(), fk.clone()],
        ),
        // The same, pointing at a parent row that is not there.
        ("orphaned", vec![add(false, Some("'us'")), unique, fk]),
    ] {
        for probe in Mssql.fixture_preflight(&ChangeSet { changes }).probes {
            let rows = db.conn.query(&probe.sql).await.unwrap_or_else(|e| {
                panic!("the engine rejected a probe ({label}):\n{}\n{e}", probe.sql)
            });
            let n: i32 = rows[0].try_get_at(0).unwrap().unwrap();
            counts.push((label, probe.description, n));
        }
    }
    db.drop().await;

    let by = |label: &str, needle: &str| {
        counts
            .iter()
            .find(|(l, d, _)| *l == label && d.contains(needle))
            .unwrap_or_else(|| panic!("no `{needle}` probe for {label} in {counts:?}"))
            .2
    };
    // Three rows share one value, whichever value it is: the unique refuses
    // all three, and `GROUP BY` cannot be asked — every row agrees.
    assert_eq!(by("nullable", "collide"), 3, "{counts:?}");
    assert_eq!(by("backfilled", "collide"), 3, "{counts:?}");
    // NULL references are the ones a foreign key exempts.
    assert_eq!(by("nullable", "parent"), 0, "{counts:?}");
    assert_eq!(by("backfilled", "parent"), 0, "{counts:?}");
    // And the backfilled value that has no parent row is three orphans.
    assert_eq!(by("orphaned", "parent"), 3, "{counts:?}");
}

#[tokio::test]
#[ignore = "needs live SQL Server"]
async fn doctor_requires_alter_only_until_the_existing_ledger_is_migrated() {
    use pbps_mssql::{doctor, state};
    let mut db = TestDb::create("doctor_migration").await;
    state::ensure_tables(&mut db.conn).await.unwrap();
    db.conn.execute("ALTER TABLE dbo.__pbps_state DROP COLUMN state_version, tables_count, modules_count, staged_completed, staged_total;
        CREATE USER migration_deployer WITHOUT LOGIN;
        GRANT CREATE TABLE, CREATE VIEW, CREATE PROCEDURE, CREATE FUNCTION TO migration_deployer;
        GRANT SELECT ON sys.sql_expression_dependencies TO migration_deployer;
        GRANT SELECT, INSERT, DELETE ON dbo.__pbps_state TO migration_deployer;
        GRANT SELECT, INSERT, DELETE ON dbo.__pbps_lock TO migration_deployer;").await.unwrap();
    db.conn.execute("REVOKE SELECT, INSERT, DELETE ON dbo.__pbps_state FROM migration_deployer; EXECUTE AS USER = 'migration_deployer';").await.unwrap();
    let hidden = doctor::permissions(
        &mut db.conn,
        &[],
        &[],
        &Default::default(),
        &doctor::GrantTargets::default(),
        &doctor::DataTables::new(),
        &Default::default(),
        &IdsFile::default(),
    )
    .await
    .unwrap();
    assert!(
        !hidden
            .ledger_objects
            .contains_key(&doctor::ledger_tables()[0])
    );
    assert!(
        !hidden.ledger_migration_needed,
        "hidden metadata must not be interpreted as missing columns"
    );
    assert!(!doctor::missing(&hidden).is_empty(), "hidden is not ready");
    db.conn
        .execute("REVERT; GRANT SELECT, INSERT, DELETE ON dbo.__pbps_state TO migration_deployer;")
        .await
        .unwrap();
    for (alter, migrated) in [(false, false), (true, false), (false, true)] {
        if alter {
            db.conn
                .execute("GRANT ALTER ON dbo.__pbps_state TO migration_deployer;")
                .await
                .unwrap();
        }
        if migrated {
            db.conn
                .execute("REVOKE ALTER ON dbo.__pbps_state FROM migration_deployer;")
                .await
                .unwrap();
        }
        db.conn
            .execute("EXECUTE AS USER = 'migration_deployer';")
            .await
            .unwrap();
        let held = doctor::permissions(
            &mut db.conn,
            &[],
            &[],
            &Default::default(),
            &doctor::GrantTargets::default(),
            &doctor::DataTables::new(),
            &Default::default(),
            &IdsFile::default(),
        )
        .await
        .unwrap();
        assert_eq!(held.ledger_migration_needed, !migrated);
        let gaps = doctor::missing(&held);
        if !alter && !migrated {
            assert_eq!(gaps.len(), 1, "{gaps:?}");
            assert_eq!(gaps[0].permission, "ALTER");
            assert_eq!(gaps[0].securable(), "OBJECT::[dbo].[__pbps_state]");
            assert!(state::ensure_tables(&mut db.conn).await.is_err());
        } else {
            assert!(gaps.is_empty(), "{gaps:?}");
            state::ensure_tables(&mut db.conn)
                .await
                .expect("the reported right authorizes migration, and is spent afterwards");
        }
        db.conn.execute("REVERT;").await.unwrap();
    }
    db.drop().await;
}

/// #1644: a schema-scoped account, holding `VIEW DEFINITION` on its schema and
/// nothing database-wide, reads what depends on what. Under it
/// `sys.sql_expression_dependencies` returns no row at all; the per-object
/// functions answer, as for `sa`:
/// - the pull leaves out a view over a ledger table, which a module the
///   omission closure could not see would have kept;
/// - a column rename reports only the modules that read that column, every
///   column (`SELECT *`), and blocks only on a `SCHEMABINDING` one that reads
///   it; a table rename reports them all.
/// The column rule is also why the report no longer blocks the rename of a
/// column a schema-bound module does not read, which SQL Server allows.
///
/// And a module that no longer binds — its column renamed or dropped — stops
/// neither read: the functions raise Msg 207 and 2020 for it, which the reads
/// catch, keeping its rows. It is counted as reading every column, since
/// which ones it names cannot be told.
#[tokio::test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
async fn a_schema_scoped_account_reads_what_depends_on_what() {
    use pbps_model::TableName;
    use pbps_mssql::impact::{DependencyRead, RenameTarget, rename_impact, rename_impact_reading};
    let mut db = TestDb::create("deps1644").await;
    for statement in [
        "CREATE TABLE dbo.acct (id int NOT NULL CONSTRAINT pk_acct PRIMARY KEY, bal int NULL)
             WITH (SYSTEM_VERSIONING = ON, LEDGER = ON);",
        "CREATE VIEW dbo.v_acct AS SELECT id, bal FROM dbo.acct;",
        "CREATE TABLE dbo.k (id int NOT NULL CONSTRAINT pk_k PRIMARY KEY, a int NULL, b int NULL);",
        "CREATE VIEW dbo.k_a AS SELECT id, a FROM dbo.k;",
        "CREATE VIEW dbo.k_star AS SELECT * FROM dbo.k;",
        "CREATE PROCEDURE dbo.k_pb AS SELECT b FROM dbo.k;",
        "CREATE FUNCTION dbo.k_sb () RETURNS int WITH SCHEMABINDING AS \
         BEGIN RETURN (SELECT COUNT(a) FROM dbo.k) END;",
        "CREATE TABLE dbo.rp (id int NOT NULL CONSTRAINT pk_rp PRIMARY KEY, a int NULL, \
         gone int NULL);",
        "CREATE PROCEDURE dbo.rp_stale AS SELECT a FROM dbo.rp;",
        "CREATE VIEW dbo.rp_gone AS SELECT gone FROM dbo.rp;",
        "EXEC sp_rename 'dbo.rp.a', 'a2', 'COLUMN';",
        "ALTER TABLE dbo.rp DROP COLUMN gone;",
    ] {
        db.conn.execute(statement).await.expect(statement);
    }
    let login = format!("pbps_deps_{}", std::process::id());
    // Not a secret: this login exists for the length of one test inside a
    // throwaway container, and it is dropped below.
    let password = "pbpsLeastPrivilege!1";
    db.conn
        .execute(&format!(
            "USE master; \
             IF SUSER_ID('{login}') IS NOT NULL DROP LOGIN [{login}]; \
             CREATE LOGIN [{login}] WITH PASSWORD = '{password}', CHECK_POLICY = OFF; \
             USE [{0}]; \
             CREATE USER [{login}] FOR LOGIN [{login}]; \
             GRANT VIEW DEFINITION, SELECT ON SCHEMA::dbo TO [{login}];",
            db.name
        ))
        .await
        .expect("create the login");
    let base = conn_str();
    let as_login = base
        .split(';')
        .filter(|p| {
            let k = p
                .split('=')
                .next()
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase();
            !matches!(
                k.as_str(),
                "user id" | "uid" | "password" | "pwd" | "database"
            )
        })
        .collect::<Vec<_>>()
        .join(";");
    let as_login = format!(
        "{as_login};User Id={login};Password={password};Database={}",
        db.name
    );
    let mut lp = connect_live(&as_login).await.expect("connect as the login");
    // The premise: the catalog view is silent for this account.
    let rows = lp
        .query("SELECT COUNT(*) AS n FROM sys.sql_expression_dependencies;")
        .await;
    assert!(
        rows.map_or(true, |r| r[0].try_get::<i32>("n").ok().flatten() == Some(0)),
        "the test's premise is wrong: the view answers this account"
    );

    let pulled = pbps_mssql::catalog::introspect(&mut lp)
        .await
        .expect("introspect as the login");
    assert!(
        !pulled
            .schema
            .modules
            .keys()
            .any(|m| m.object_name() == TableName::new("dbo", "v_acct")),
        "{:?}",
        pulled.schema.modules.keys().collect::<Vec<_>>()
    );
    assert!(
        pulled.unmanaged_modules.iter().any(|module| {
            module.target.object_name() == TableName::new("dbo", "v_acct")
                && module.why.contains("create-time-bound dependency")
        }),
        "{:?}",
        pulled.unmanaged_modules
    );

    let names = |list: &[pbps_db::impact::Referrer]| -> Vec<String> {
        let mut out: Vec<String> = list.iter().map(|r| r.name.clone()).collect();
        out.sort();
        out
    };
    let report = rename_impact(&mut lp, &RenameTarget::Column("dbo.k.b".parse().unwrap()))
        .await
        .expect("impact of b");
    assert_eq!(
        names(&report.advisory),
        ["dbo.k_pb", "dbo.k_star"],
        "{report:?}"
    );
    // `k_sb` reads `a` only: SQL Server renames `b` under it.
    assert!(report.blocking.is_empty(), "{report:?}");
    let report = rename_impact(&mut lp, &RenameTarget::Column("dbo.k.a".parse().unwrap()))
        .await
        .expect("impact of a");
    assert_eq!(
        names(&report.advisory),
        ["dbo.k_a", "dbo.k_star"],
        "{report:?}"
    );
    assert_eq!(names(&report.blocking), ["dbo.k_sb"], "{report:?}");
    let report = rename_impact(&mut lp, &RenameTarget::Table("dbo.k".parse().unwrap()))
        .await
        .expect("impact of the table");
    assert_eq!(
        names(&report.advisory),
        ["dbo.k_a", "dbo.k_pb", "dbo.k_star"],
        "{report:?}"
    );
    assert_eq!(names(&report.blocking), ["dbo.k_sb"], "{report:?}");
    // As `sa` too, whose catalog view row of `0` for `k_sb` made every column
    // rename of `dbo.k` read as blocked.
    let report = rename_impact(
        &mut db.conn,
        &RenameTarget::Column("dbo.k.b".parse().unwrap()),
    )
    .await
    .expect("impact of b as sa");
    assert!(report.blocking.is_empty(), "{report:?}");
    // The two that no longer bind, for a column neither names.
    let report = rename_impact(&mut lp, &RenameTarget::Column("dbo.rp.id".parse().unwrap()))
        .await
        .expect("impact over modules that no longer bind");
    assert_eq!(
        names(&report.advisory),
        ["dbo.rp_gone", "dbo.rp_stale"],
        "{report:?}"
    );
    // The view's read, which SQL Server 2008 to 2012 take: refused by name
    // for this account, which the view answers with nothing.
    let refused = rename_impact_reading(
        &mut lp,
        &RenameTarget::Column("dbo.k.b".parse().unwrap()),
        DependencyRead::Catalog,
    )
    .await
    .expect_err("the view's read without database VIEW DEFINITION");
    assert!(
        refused.to_string().contains("database VIEW DEFINITION"),
        "{refused}"
    );
    // With it (`sa`), every referrer that is not schema-bound is counted, as
    // the view records no columns for them, and the schema-bound one only for
    // the column it names.
    for (column, blocking) in [("b", &[][..]), ("a", &["dbo.k_sb"][..])] {
        let report = rename_impact_reading(
            &mut db.conn,
            &RenameTarget::Column(format!("dbo.k.{column}").parse().unwrap()),
            DependencyRead::Catalog,
        )
        .await
        .expect("the view's read as sa");
        assert_eq!(
            names(&report.advisory),
            ["dbo.k_a", "dbo.k_pb", "dbo.k_star"],
            "{column}: {report:?}"
        );
        assert_eq!(names(&report.blocking), blocking, "{column}: {report:?}");
    }
    let report = rename_impact_reading(
        &mut db.conn,
        &RenameTarget::Table("dbo.k".parse().unwrap()),
        DependencyRead::Catalog,
    )
    .await
    .expect("the view's read of the table as sa");
    assert_eq!(
        names(&report.advisory),
        ["dbo.k_a", "dbo.k_pb", "dbo.k_star"],
        "{report:?}"
    );
    assert_eq!(names(&report.blocking), ["dbo.k_sb"], "{report:?}");
    // The engine agrees about `b`: renamed under the schema-bound `k_sb`.
    db.conn
        .execute("EXEC sp_rename 'dbo.k.b', 'b2', 'COLUMN';")
        .await
        .expect("SQL Server renames a column a schema-bound module does not read");

    drop(lp);
    db.drop().await;
    drop_login(&login).await;
}

/// A module's reference into another database is not an edge to the local
/// object that happens to hold the same id (#1644). The dependency functions
/// keep the other database's `referenced_id` where the catalog view has
/// `NULL`, and ids repeat across databases: the first table of each fresh one
/// gets the same id. Read as local, the reference made a view over the other
/// database's table look bound to a local ledger table, and the pull left it
/// out; and a view joining both tables read as naming the ledger table's
/// column with the other table's column id. A three-part name into this
/// database still is a reference.
#[tokio::test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
async fn a_reference_into_another_database_is_not_a_local_edge() {
    use pbps_model::TableName;
    use pbps_mssql::impact::{RenameTarget, rename_impact};
    let mut far = TestDb::create("deps1644far").await;
    far.conn
        .execute("CREATE TABLE dbo.far (id int NOT NULL, c int NULL);")
        .await
        .expect("the other database's table");
    let mut db = TestDb::create("deps1644near").await;
    let other = far.name.clone();
    let near = db.name.clone();
    for statement in [
        "CREATE TABLE dbo.acct (id int NOT NULL CONSTRAINT pk_acct PRIMARY KEY, bal int NULL)
             WITH (SYSTEM_VERSIONING = ON, LEDGER = ON);"
            .to_owned(),
        format!("CREATE VIEW dbo.v_far AS SELECT id, c FROM [{other}].dbo.far;"),
        format!(
            "CREATE VIEW dbo.v_both AS SELECT a.id FROM dbo.acct a \
             JOIN [{other}].dbo.far f ON f.id = a.id WHERE f.c > 0;"
        ),
        format!("CREATE VIEW dbo.v_self AS SELECT id, bal FROM [{near}].dbo.acct;"),
    ] {
        db.conn.execute(&statement).await.expect(&statement);
    }
    let ids = db
        .conn
        .query(&format!(
            "SELECT CASE WHEN OBJECT_ID(N'[{other}].dbo.far') = OBJECT_ID(N'dbo.acct') \
             THEN 1 ELSE 0 END AS same;"
        ))
        .await
        .expect("compare the ids");
    assert_eq!(
        ids[0].try_get::<i32>("same").unwrap(),
        Some(1),
        "the test's premise is wrong: the two tables no longer share an id"
    );

    let pulled = pbps_mssql::catalog::introspect(&mut db.conn)
        .await
        .expect("introspect");
    let omitted = |name: &str| {
        pulled.unmanaged_modules.iter().any(|module| {
            module.target.object_name() == TableName::new("dbo", name)
                && module.why.contains("create-time-bound dependency")
        })
    };
    assert!(!omitted("v_far"), "{:?}", pulled.unmanaged_modules);
    assert!(omitted("v_self"), "{:?}", pulled.unmanaged_modules);

    // `far.c` is column 2, as `acct.bal` is.
    let report = rename_impact(
        &mut db.conn,
        &RenameTarget::Column("dbo.acct.bal".parse().unwrap()),
    )
    .await
    .expect("impact of bal");
    let mut advisory: Vec<_> = report.advisory.iter().map(|r| r.name.as_str()).collect();
    advisory.sort();
    // `acct_Ledger` is the ledger view SQL Server made for the table.
    assert_eq!(advisory, ["dbo.acct_Ledger", "dbo.v_self"], "{report:?}");
    assert!(report.blocking.is_empty(), "{report:?}");

    db.drop().await;
    far.drop().await;
}

/// #1704: a `DENY SELECT` in `master` on the referenced-entities function is
/// a readiness gap named at that function (DEC-1704.1). `public` holds the
/// grant there, so the schema-scoped login is ready until the deny; with it,
/// the pull fails rather than reading a schema, and `doctor` names the
/// function. #1717: the same deny on the referencing-entities function, read
/// only by an apply that renames, is advice, and that rename's impact read
/// refuses by name, saying where the deny lives (DEC-1717.1). With the denies
/// removed the login is ready again.
#[tokio::test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
async fn a_denied_dependency_function_is_a_readiness_gap() {
    let mut db = TestDb::create("doctordepfn").await;
    let login = format!("pbps_df_{}", std::process::id());
    // Not a secret: this login exists for the length of one test inside a
    // throwaway container, and it is dropped below.
    let password = "pbpsDependencyFn!1";
    db.conn
        .execute(&format!(
            "USE master; \
             IF USER_ID('{login}') IS NOT NULL DROP USER [{login}]; \
             IF SUSER_ID('{login}') IS NOT NULL DROP LOGIN [{login}]; \
             CREATE LOGIN [{login}] WITH PASSWORD = '{password}', CHECK_POLICY = OFF; \
             CREATE USER [{login}] FOR LOGIN [{login}];"
        ))
        .await
        .expect("create login");
    // What `a_schema_scoped_grant_satisfies_the_readiness_check` grants, and
    // a view, so the pull has a module whose dependencies it asks.
    db.conn
        .execute(&format!(
            "USE [{0}]; \
             CREATE TABLE dbo.t (a int); \
             EXEC (N'CREATE VIEW dbo.v AS SELECT a FROM dbo.t'); \
             CREATE USER [{login}] FOR LOGIN [{login}]; \
             GRANT VIEW DEFINITION, SELECT, INSERT, DELETE, ALTER, REFERENCES \
             ON SCHEMA::dbo TO [{login}]; \
             GRANT CREATE TABLE, CREATE VIEW, CREATE PROCEDURE, CREATE FUNCTION TO [{login}];",
            db.name
        ))
        .await
        .expect("grant");
    let base = conn_str();
    let as_login = base
        .split(';')
        .filter(|p| {
            let k = p
                .split('=')
                .next()
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase();
            !matches!(
                k.as_str(),
                "user id" | "uid" | "password" | "pwd" | "database"
            )
        })
        .collect::<Vec<_>>()
        .join(";");
    let as_login = format!(
        "{as_login};User Id={login};Password={password};Database={}",
        db.name
    );
    let mut lp = connect_live(&as_login).await.expect("connect as the login");
    assert_eq!(schema_scoped_report(&mut lp).await.0, Vec::<String>::new());
    pbps_mssql::catalog::introspect(&mut lp)
        .await
        .expect("the pull reads as the login");

    use pbps_mssql::impact::{RenameTarget, rename_impact};
    let rename = RenameTarget::Table("dbo.t".parse().unwrap());
    let referencing = "SELECT on OBJECT::[sys].[dm_sql_referencing_entities]";

    // The referenced-entities function: a gap, named at it.
    db.conn
        .execute(&format!(
            "USE master; DENY SELECT ON sys.dm_sql_referenced_entities TO [{login}];"
        ))
        .await
        .expect("deny");
    drop(lp);
    let mut lp = connect_live(&as_login).await.expect("reconnect");
    let (gaps, _) = schema_scoped_report(&mut lp).await;
    assert_eq!(
        gaps,
        ["SELECT on OBJECT::[sys].[dm_sql_referenced_entities]"]
    );
    // A table's impact read asks only the referencing function, so it reads;
    // a column's asks this one too, and refuses naming it (#1717 review).
    rename_impact(&mut lp, &rename)
        .await
        .expect("a table's impact read does not ask the denied function");
    let refused = rename_impact(&mut lp, &RenameTarget::Column("dbo.t.a".parse().unwrap()))
        .await
        .expect_err("a column's impact read asks it")
        .to_string();
    assert!(
        refused.contains("sys.dm_sql_referenced_entities"),
        "{refused}"
    );
    assert!(
        !refused.contains("sys.dm_sql_referencing_entities"),
        "{refused}"
    );
    db.conn
        .execute(&format!(
            "USE master; REVOKE SELECT ON sys.dm_sql_referenced_entities FROM [{login}];"
        ))
        .await
        .expect("revoke the deny");

    // The referencing-entities function, read only by an apply that renames:
    // advice, and that rename's impact read refuses by name (#1717).
    drop(lp);
    let mut lp = connect_live(&as_login).await.expect("reconnect");
    let (_, advice) = schema_scoped_report(&mut lp).await;
    assert!(!advice.iter().any(|a| a == referencing), "{advice:?}");
    rename_impact(&mut lp, &rename)
        .await
        .expect("the rename's impact reads as the login");
    db.conn
        .execute(&format!(
            "USE master; DENY SELECT ON sys.dm_sql_referencing_entities TO [{login}];"
        ))
        .await
        .expect("deny");
    drop(lp);
    let mut lp = connect_live(&as_login).await.expect("reconnect");
    let (gaps, advice) = schema_scoped_report(&mut lp).await;
    assert_eq!(gaps, Vec::<String>::new());
    assert!(advice.iter().any(|a| a == referencing), "{advice:?}");
    let refused = rename_impact(&mut lp, &rename)
        .await
        .expect_err("the rename's impact read refuses under the deny")
        .to_string();
    for said in ["sys.dm_sql_referencing_entities", "a DENY there", "master"] {
        assert!(refused.contains(said), "{said}: {refused}");
    }
    assert!(!refused.contains("229"), "{refused}");
    db.conn
        .execute(&format!(
            "USE master; REVOKE SELECT ON sys.dm_sql_referencing_entities FROM [{login}];"
        ))
        .await
        .expect("revoke the deny");

    // The pull asks the referenced-entities function, and fails under its
    // deny rather than reading a schema without the edges.
    db.conn
        .execute(&format!(
            "USE master; DENY SELECT ON sys.dm_sql_referenced_entities TO [{login}];"
        ))
        .await
        .expect("deny");
    drop(lp);
    let mut lp = connect_live(&as_login).await.expect("reconnect");
    let refused = pbps_mssql::catalog::introspect(&mut lp)
        .await
        .expect_err("the pull fails under the deny");
    assert!(
        refused.to_string().contains("dm_sql_referenced_entities"),
        "{refused}"
    );
    db.conn
        .execute(&format!(
            "USE master; REVOKE SELECT ON sys.dm_sql_referenced_entities FROM [{login}];"
        ))
        .await
        .expect("revoke the deny");

    // Negative: with the denies gone, ready again.
    drop(lp);
    let mut lp = connect_live(&as_login).await.expect("reconnect");
    assert_eq!(schema_scoped_report(&mut lp).await.0, Vec::<String>::new());
    drop(lp);
    db.drop().await;
    let mut admin = connect_live(&conn_str()).await.expect("connect");
    admin
        .execute(&format!(
            "USE master; IF USER_ID(N'{login}') IS NOT NULL DROP USER [{login}];"
        ))
        .await
        .expect("drop owned master user");
    drop_login(&login).await;
}

/// `doctor`'s gaps and advice for a login managing `dbo` only, each as
/// `permission on securable`.
async fn schema_scoped_report(lp: &mut pbps_db::Conn) -> (Vec<String>, Vec<String>) {
    let held = pbps_mssql::doctor::permissions(
        lp,
        &[],
        &["dbo".to_owned()],
        &Default::default(),
        &pbps_mssql::doctor::GrantTargets::default(),
        &pbps_mssql::doctor::DataTables::new(),
        &Default::default(),
        &pbps_model::IdsFile::default(),
    )
    .await
    .expect("read permissions");
    let render = |gaps: Vec<pbps_mssql::doctor::Gap>| {
        gaps.iter()
            .map(|g| format!("{} on {}", g.permission, g.securable()))
            .collect()
    };
    (
        render(pbps_mssql::doctor::missing(&held)),
        render(pbps_mssql::doctor::advised(&held)),
    )
}

/// The permission check against a real least-privilege login.
///
/// This is the shape the check exists for and the shape no unit test can
/// verify: `sa` holds `CONTROL`, which used to short-circuit the whole list —
/// that is how three permission bugs survived the first live test, and the
/// shortcut has since been removed for a fourth reason (see
/// `a_deny_beats_control_and_the_readiness_check_sees_it`). It is also the only way
/// to find out whether `HAS_PERMS_BY_NAME` really answers the question — that
/// a grant on a *schema* satisfies a requirement the earlier version asked for
/// on the database, and reported as missing.
#[tokio::test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
async fn a_schema_scoped_grant_satisfies_the_readiness_check() {
    let mut db = TestDb::create("doctorperm").await;
    let login = format!("pbps_lp_{}", std::process::id());
    // Not a secret: this login exists for the length of one test inside a
    // throwaway container, and it is dropped below.
    let password = "pbpsLeastPrivilege!1";

    db.conn
        .execute(&format!(
            "USE master; \
             IF SUSER_ID('{login}') IS NOT NULL DROP LOGIN [{login}]; \
             CREATE LOGIN [{login}] WITH PASSWORD = '{password}', CHECK_POLICY = OFF;"
        ))
        .await
        .expect("create login");
    // Exactly what a careful DBA would grant, and nothing more: the schema-scoped
    // permissions on the schema, the four CREATEs at the database (SQL Server
    // will not grant them lower), and no database-wide ALTER or SELECT at all.
    // Not `SELECT` on `sys.sql_expression_dependencies` either: only the
    // hidden-referrer proof reads it since #1644, so it is advice.
    db.conn
        .execute(&format!(
            "USE [{0}]; \
             CREATE USER [{login}] FOR LOGIN [{login}]; \
             GRANT VIEW DEFINITION, SELECT, INSERT, DELETE, ALTER, REFERENCES \
             ON SCHEMA::dbo TO [{login}]; \
             GRANT CREATE TABLE, CREATE VIEW, CREATE PROCEDURE, CREATE FUNCTION TO [{login}];",
            db.name
        ))
        .await
        .expect("grant");

    let base = conn_str();
    let as_login = base
        .split(';')
        .filter(|p| {
            let k = p
                .split('=')
                .next()
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase();
            !matches!(
                k.as_str(),
                "user id" | "uid" | "password" | "pwd" | "database"
            )
        })
        .collect::<Vec<_>>()
        .join(";");
    let as_login = format!(
        "{as_login};User Id={login};Password={password};Database={}",
        db.name
    );

    let mut lp = connect_live(&as_login).await.expect("connect as the login");
    let held = pbps_mssql::doctor::permissions(
        &mut lp,
        &[],
        &["dbo".to_owned()],
        &Default::default(),
        &pbps_mssql::doctor::GrantTargets::default(),
        &pbps_mssql::doctor::DataTables::new(),
        &Default::default(),
        &pbps_model::IdsFile::default(),
    )
    .await
    .expect("read permissions");

    // The point of the whole change: none of these are held on the *database*,
    // which is what the first version of this check asked about.
    assert!(
        !held.database.contains("ALTER"),
        "the test's own premise is wrong if this login has database-wide ALTER: {held:?}"
    );
    assert!(!held.database.contains("CONTROL"), "{held:?}");
    let gaps = pbps_mssql::doctor::missing(&held);
    assert!(
        gaps.is_empty(),
        "a correctly granted least-privilege login was reported as missing: {gaps:?}"
    );
    // Ready, and advised the two grants the hidden-referrer proof needs
    // (#1644): database `VIEW DEFINITION` and `SELECT` on the view.
    let advice: Vec<String> = pbps_mssql::doctor::advised(&held)
        .iter()
        .map(|g| format!("{} on {}", g.permission, g.securable()))
        .collect();
    assert_eq!(
        advice,
        [
            "VIEW DEFINITION on the database",
            "SELECT on OBJECT::[sys].[sql_expression_dependencies]"
        ],
        "{held:?}"
    );
    // Holding both, no advice.
    db.conn
        .execute(&format!(
            "USE [{}]; GRANT VIEW DEFINITION TO [{login}]; \
             GRANT SELECT ON sys.sql_expression_dependencies TO [{login}];",
            db.name
        ))
        .await
        .expect("grant the advised");
    drop(lp);
    let mut lp = connect_live(&as_login).await.expect("reconnect");
    let held = pbps_mssql::doctor::permissions(
        &mut lp,
        &[],
        &["dbo".to_owned()],
        &Default::default(),
        &pbps_mssql::doctor::GrantTargets::default(),
        &pbps_mssql::doctor::DataTables::new(),
        &Default::default(),
        &pbps_model::IdsFile::default(),
    )
    .await
    .expect("read permissions");
    let advice = pbps_mssql::doctor::advised(&held);
    assert!(advice.is_empty(), "{advice:?}");

    // The negative case, and the dangerous one: it can take the deployment lock
    // but not release it. `apply` would commit the schema change and only then
    // fail, leaving a stale lock for the next pipeline.
    db.conn
        .execute(&format!(
            "USE [{}]; REVOKE DELETE ON SCHEMA::dbo FROM [{login}];",
            db.name
        ))
        .await
        .expect("revoke");
    drop(lp);
    let mut lp = connect_live(&as_login).await.expect("reconnect");
    let held = pbps_mssql::doctor::permissions(
        &mut lp,
        &[],
        &["dbo".to_owned()],
        &Default::default(),
        &pbps_mssql::doctor::GrantTargets::default(),
        &pbps_mssql::doctor::DataTables::new(),
        &Default::default(),
        &pbps_model::IdsFile::default(),
    )
    .await
    .expect("read permissions");
    let gaps = pbps_mssql::doctor::missing(&held);
    assert_eq!(gaps.len(), 1, "{gaps:?}");
    assert_eq!(gaps[0].permission, "DELETE");
    assert_eq!(gaps[0].securable(), "SCHEMA::[dbo]");

    // And the narrowest shape of all: the ledger tables exist, and INSERT and
    // DELETE are granted on *those two objects* rather than on the schema. Only
    // an object-scope question can see that grant; a schema-scope one reports
    // it missing, which is the same over-demand at one level further down.
    // Before the ledger exists, creating it needs ALTER on its schema on top of
    // the database-level CREATE TABLE. This is the case a `doctor` that said
    // "ready" would strand at the first `ensure_tables`, so it is checked
    // against a real server rather than reasoned about.
    db.conn
        .execute(&format!(
            "USE [{}]; REVOKE ALTER ON SCHEMA::dbo FROM [{login}];",
            db.name
        ))
        .await
        .expect("revoke alter");
    drop(lp);
    let mut lp = connect_live(&as_login).await.expect("reconnect");
    // As a project that manages `app`, so the gap can only be the ledger's own
    // creation requirement and not the ordinary managed-schema `ALTER`.
    let held = pbps_mssql::doctor::permissions(
        &mut lp,
        &[],
        &["app".to_owned()],
        &Default::default(),
        &pbps_mssql::doctor::GrantTargets::default(),
        &pbps_mssql::doctor::DataTables::new(),
        &Default::default(),
        &pbps_model::IdsFile::default(),
    )
    .await
    .expect("read permissions");
    let gaps = pbps_mssql::doctor::missing(&held);
    assert!(
        gaps.iter()
            .any(|g| g.permission == "ALTER" && g.securable() == "SCHEMA::[dbo]"),
        "an account that cannot create the ledger must not pass readiness: {gaps:?}"
    );
    db.conn
        .execute(&format!(
            "USE [{}]; GRANT ALTER ON SCHEMA::dbo TO [{login}];",
            db.name
        ))
        .await
        .expect("restore alter");

    pbps_mssql::state::ensure_tables(&mut db.conn)
        .await
        .expect("create the ledger");
    db.conn
        .execute(&format!(
            "USE [{0}]; \
             REVOKE INSERT, DELETE ON SCHEMA::dbo FROM [{login}]; \
             GRANT INSERT, DELETE ON OBJECT::dbo.__pbps_state TO [{login}]; \
             GRANT INSERT, DELETE ON OBJECT::dbo.__pbps_lock TO [{login}];",
            db.name
        ))
        .await
        .expect("grant on the ledger objects");
    drop(lp);
    let mut lp = connect_live(&as_login).await.expect("reconnect");
    let held = pbps_mssql::doctor::permissions(
        &mut lp,
        &[],
        &["dbo".to_owned()],
        &Default::default(),
        &pbps_mssql::doctor::GrantTargets::default(),
        &pbps_mssql::doctor::DataTables::new(),
        &Default::default(),
        &pbps_model::IdsFile::default(),
    )
    .await
    .expect("read permissions");
    assert!(
        !held.schemas["dbo"].contains("INSERT"),
        "the premise is wrong if the schema grant survived the revoke: {held:?}"
    );
    let gaps = pbps_mssql::doctor::missing(&held);
    assert!(
        gaps.is_empty(),
        "a grant on the ledger objects alone was reported as missing: {gaps:?}"
    );

    // Half a ledger: one table dropped by hand, the other still carrying its
    // object grants. The scope has to be chosen per table — object where the
    // table is, schema where it is not — because the grant that will cover the
    // one `ensure_tables` is about to recreate can only be the schema's. Asking
    // once for the pair let this account pass readiness and then be denied on
    // the state read, so it is checked against a real server.
    db.conn
        .execute(&format!("USE [{0}]; DROP TABLE dbo.__pbps_state;", db.name))
        .await
        .expect("drop the state table");
    drop(lp);
    let mut lp = connect_live(&as_login).await.expect("reconnect");
    let held = pbps_mssql::doctor::permissions(
        &mut lp,
        &[],
        &["dbo".to_owned()],
        &Default::default(),
        &pbps_mssql::doctor::GrantTargets::default(),
        &pbps_mssql::doctor::DataTables::new(),
        &Default::default(),
        &pbps_model::IdsFile::default(),
    )
    .await
    .expect("read permissions");
    assert_eq!(
        held.ledger_objects.len(),
        1,
        "the premise: exactly one ledger table survives: {held:?}"
    );
    let gaps = pbps_mssql::doctor::missing(&held);
    // INSERT and DELETE only: this login still holds `SELECT ON SCHEMA::dbo`
    // from the top of the test, so the ledger read is genuinely satisfied and
    // reporting it would be the over-demand, not the fix. The unit test covers
    // all three by clearing the schema grants outright.
    for permission in ["INSERT", "DELETE"] {
        assert!(
            gaps.iter()
                .any(|g| g.permission == permission && g.securable() == "SCHEMA::[dbo]"),
            "{permission} for the table still to be created was not asked for: {gaps:?}"
        );
    }
    // The surviving table is still answered where its grant actually sits, or
    // the account would be told to re-grant what it already holds.
    assert!(
        !gaps
            .iter()
            .any(|g| g.securable() == "OBJECT::[dbo].[__pbps_lock]"),
        "{gaps:?}"
    );

    // Restored for the checks below: recreating the table also drops the object
    // grants that were on the old one.
    pbps_mssql::state::ensure_tables(&mut db.conn)
        .await
        .expect("recreate the ledger");
    db.conn
        .execute(&format!(
            "USE [{0}]; GRANT INSERT, DELETE ON OBJECT::dbo.__pbps_state TO [{login}];",
            db.name
        ))
        .await
        .expect("re-grant on the recreated state table");

    // And once the ledger exists, the creation permission is spent: writing rows
    // needs INSERT and DELETE, not ALTER. Asked as a project that manages `app`
    // rather than `dbo` — with `dbo` managed, ALTER there is required for the
    // ordinary reason and this would say nothing.
    db.conn
        .execute(&format!(
            "USE [{}]; REVOKE ALTER ON SCHEMA::dbo FROM [{login}];",
            db.name
        ))
        .await
        .expect("revoke alter again");
    drop(lp);
    let mut lp = connect_live(&as_login).await.expect("reconnect");
    let held = pbps_mssql::doctor::permissions(
        &mut lp,
        &[],
        &["app".to_owned()],
        &Default::default(),
        &pbps_mssql::doctor::GrantTargets::default(),
        &pbps_mssql::doctor::DataTables::new(),
        &Default::default(),
        &pbps_model::IdsFile::default(),
    )
    .await
    .expect("read permissions");
    let gaps = pbps_mssql::doctor::missing(&held);
    assert!(
        !gaps.iter().any(|g| g.permission == "ALTER"),
        "ALTER on the ledger schema must not be demanded once it exists: {gaps:?}"
    );

    // A declared schema spelled differently from the catalog. On a
    // case-insensitive database `App` and `app` are the same schema, and the
    // server says so — but the answer used to come back under the *catalog's*
    // spelling, so the caller looked up the name it asked with and missed.
    // `doctor` then called an existing schema absent and advised creating it.
    // Its own batch: `CREATE SCHEMA` must be the first statement in one, so it
    // cannot share a batch with the `USE`.
    db.conn
        .execute(&format!("USE [{}];", db.name))
        .await
        .expect("use");
    db.conn
        .execute("CREATE SCHEMA [app];")
        .await
        .expect("create app schema");
    let held = pbps_mssql::doctor::permissions(
        &mut lp,
        &[],
        &["App".to_owned()],
        &Default::default(),
        &pbps_mssql::doctor::GrantTargets::default(),
        &pbps_mssql::doctor::DataTables::new(),
        &Default::default(),
        &pbps_model::IdsFile::default(),
    )
    .await
    .expect("read permissions");
    assert!(
        held.absent_schemas.is_empty(),
        "a schema that exists under another casing must not be reported absent: {held:?}"
    );
    assert!(
        held.schemas.contains_key("App"),
        "the answer must come back under the requested spelling: {held:?}"
    );

    // A declared schema the database does not have. Only a real `sys.schemas`
    // can answer this, and it is the case `doctor` used to pass in silence:
    // nothing in the tool emits `CREATE SCHEMA`, so the first
    // `CREATE TABLE [nowhere].[...]` would have failed right after a clean
    // readiness report.
    let held = pbps_mssql::doctor::permissions(
        &mut lp,
        &[],
        &["nowhere".to_owned()],
        &Default::default(),
        &pbps_mssql::doctor::GrantTargets::default(),
        &pbps_mssql::doctor::DataTables::new(),
        &Default::default(),
        &pbps_model::IdsFile::default(),
    )
    .await
    .expect("read permissions");
    assert!(
        held.absent_schemas.contains("nowhere"),
        "a declared schema the database lacks must be reported: {held:?}"
    );
    assert!(
        !held.absent_schemas.contains("dbo"),
        "the ledger's schema is not a declaration problem: {held:?}"
    );

    drop(lp);
    let name = db.name.clone();
    db.drop().await;
    drop_login(&login).await;
    let _ = name;
}

/// A declared `exact` table with one row and one correctable column, which is
/// what `app.t` below is: the demand travels through `DataDemand::of`, the one
/// place a declaration is read, rather than being hand-made here.
fn seeded_table() -> pbps_mssql::doctor::DataDemand {
    seeded_table_with(&["label"])
}

/// The same, with the correctable columns named — the set an emitted `UPDATE`
/// could reach, and therefore the set the permission has to cover.
fn seeded_table_with(columns: &[&str]) -> pbps_mssql::doctor::DataDemand {
    declared_table(pbps_model::DataMode::Exact, columns)
}

/// The same declaration under `mode: ensure`: its rows are inserted and
/// corrected and never removed, so no emitted statement is a `DELETE` and
/// nothing about it demands the count that precedes one.
fn ensured_table() -> pbps_mssql::doctor::DataDemand {
    declared_table(pbps_model::DataMode::Ensure, &["label"])
}

/// One declared table with one row, read through `DataDemand::of` — the one
/// place a declaration is turned into the statements it could emit.
fn declared_table(mode: pbps_model::DataMode, columns: &[&str]) -> pbps_mssql::doctor::DataDemand {
    let ty: pbps_model::ColumnType = "varchar(20)".parse().unwrap();
    let mut t = pbps_model::schema::Table {
        primary_key: Some(pbps_model::schema::PrimaryKey {
            name: None,
            columns: vec!["code".into()],
            storage_parameters: Default::default(),
            filegroup: None,
        }),
        data: Some(pbps_model::TableData {
            mode,
            rows: [(
                pbps_model::RowKey("a".to_owned()),
                pbps_model::Row(Default::default()),
            )]
            .into_iter()
            .collect(),
        }),
        ..Default::default()
    };
    t.columns
        .insert("code".into(), pbps_model::Column::new(ty.clone()));
    for column in columns {
        t.columns
            .insert((*column).into(), pbps_model::Column::new(ty.clone()));
    }
    pbps_mssql::doctor::DataDemand::of(&t).expect("a table with a declared row demands something")
}

/// The readiness question for one project's declared data tables, asked the
/// way `doctor` asks it.
async fn data_permissions(
    conn: &mut Conn,
    data: &pbps_mssql::doctor::DataTables,
) -> pbps_mssql::doctor::Held {
    pbps_mssql::doctor::permissions(
        conn,
        &[],
        &["app".to_owned()],
        &Default::default(),
        &pbps_mssql::doctor::GrantTargets::default(),
        data,
        &Default::default(),
        &pbps_model::IdsFile::default(),
    )
    .await
    .expect("read permissions")
}

// Object-level controls need target identities but no column fallback.
fn reference_names(objects: &[pbps_model::ObjectName]) -> pbps_db::doctor::ReferencedColumns {
    objects
        .iter()
        .cloned()
        .map(|object| (object, Default::default()))
        .collect()
}

/// The readiness question for one project's foreign-key targets outside the
/// managed schemas, asked the way `doctor` asks it.
async fn referenced_permissions(
    conn: &mut Conn,
    referenced: &pbps_db::doctor::ReferencedColumns,
) -> pbps_mssql::doctor::Held {
    pbps_mssql::doctor::permissions(
        conn,
        &[],
        &["app".to_owned()],
        referenced,
        &pbps_mssql::doctor::GrantTargets::default(),
        &pbps_mssql::doctor::DataTables::new(),
        &Default::default(),
        &pbps_model::IdsFile::default(),
    )
    .await
    .expect("read permissions")
}

/// The gaps as the report spells them, sorted so an assertion names the whole
/// set rather than whichever one came first.
fn named_gaps(held: &pbps_mssql::doctor::Held) -> Vec<String> {
    let mut out: Vec<String> = pbps_mssql::doctor::missing(held)
        .iter()
        .map(|g| format!("{} on {}", g.permission, g.securable()))
        .collect();
    out.sort();
    out
}

/// Reference data needs DML that `ALTER ON SCHEMA` does not confer, and it is
/// authorized on the **table** — both measured on the engine rather than
/// reasoned about.
///
/// This is the shape no unit test can settle. Three claims here are about SQL
/// Server: that an account granted everything `doctor` asked of a project with
/// no `data:` block still cannot write a declared row; that a grant on the
/// table alone satisfies the object question and not the schema one; and that
/// a `DENY` on the table refuses the statement while the schema grant still
/// answers 1. The only way to know any of them is to hold the grants and try
/// the statement.
///
/// The managed schema here is `app`, not `dbo`: the ledger's own `INSERT` and
/// `DELETE` on `dbo` would otherwise cover the very gap this is about.
#[tokio::test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
async fn declared_rows_need_dml_that_alter_on_the_schema_does_not_confer() {
    let mut db = TestDb::create("doctordata").await;
    let login = format!("pbps_dml_{}", std::process::id());
    // Not a secret: this login exists for the length of one test inside a
    // throwaway container, and it is dropped below.
    let password = "pbpsLeastPrivilege!1";

    db.conn
        .execute(&format!(
            "USE master; \
             IF SUSER_ID('{login}') IS NOT NULL DROP LOGIN [{login}]; \
             CREATE LOGIN [{login}] WITH PASSWORD = '{password}', CHECK_POLICY = OFF;"
        ))
        .await
        .expect("create login");
    // Exactly the list `doctor` printed before reference data was on it: the
    // managed permissions on `app`, the ledger's own on `dbo` (the tables do
    // not exist yet, so those fall back to the schema), the four database
    // `CREATE`s, and the database-wide `VIEW DEFINITION` the count before a
    // reference-data `DELETE` asks for (DECISIONS 505). No DML anywhere near
    // `app`.
    // `CREATE SCHEMA` has to be first in its batch, so it travels inside an
    // `EXEC`, which gives it one of its own.
    db.conn
        .execute(&format!(
            "USE [{0}]; \
             EXEC(N'CREATE SCHEMA app;'); \
             CREATE USER [{login}] FOR LOGIN [{login}]; \
             GRANT VIEW DEFINITION, SELECT, ALTER, REFERENCES ON SCHEMA::app TO [{login}]; \
             GRANT SELECT, INSERT, DELETE, ALTER ON SCHEMA::dbo TO [{login}]; \
             GRANT CREATE TABLE, CREATE VIEW, CREATE PROCEDURE, CREATE FUNCTION TO [{login}]; \
             GRANT SELECT ON sys.sql_expression_dependencies TO [{login}]; \
             GRANT VIEW DEFINITION TO [{login}];",
            db.name
        ))
        .await
        .expect("grant");
    // The table the declaration would carry rows for, created by the owner so
    // that the login's failure below is about DML and not about the DDL.
    db.conn
        .execute(
            "CREATE TABLE app.t (code varchar(20) NOT NULL PRIMARY KEY, \
             label nvarchar(50) NOT NULL); INSERT INTO app.t VALUES ('a', N'A');",
        )
        .await
        .expect("create the data table");

    let base_no_credentials = conn_str()
        .split(';')
        .filter(|p| {
            let k = p
                .split('=')
                .next()
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase();
            !matches!(
                k.as_str(),
                "user id" | "uid" | "password" | "pwd" | "database"
            )
        })
        .collect::<Vec<_>>()
        .join(";");
    let as_login = format!(
        "{base_no_credentials};User Id={login};Password={password};Database={}",
        db.name
    );
    let mut lp = connect_live(&as_login).await.expect("connect as the login");

    // The premise, measured: `ALTER` on the schema lets this login change the
    // table's shape and still refuses every row statement on it. Three
    // separate refusals, because the three permissions are granted separately
    // and a single one would not say which of them `ALTER` covers.
    lp.execute("ALTER TABLE app.t ADD note nvarchar(10) NULL;")
        .await
        .expect("ALTER on the schema really does authorize the DDL");
    for statement in [
        "INSERT INTO app.t (code, label) VALUES ('b', N'B');",
        "UPDATE app.t SET label = N'B' WHERE code = 'a';",
        "DELETE FROM app.t WHERE code = 'a';",
    ] {
        let refused = lp.execute(statement).await;
        assert!(
            refused.is_err(),
            "ALTER on the schema must not confer DML, but `{statement}` succeeded"
        );
    }

    // With no `data:` block the account is ready, which is what makes every
    // assertion below about reference data and not about a grant this test
    // forgot.
    let none = pbps_mssql::doctor::DataTables::new();
    let held = data_permissions(&mut lp, &none).await;
    let gaps = pbps_mssql::doctor::missing(&held);
    assert!(
        gaps.is_empty(),
        "a project declaring no row was reported as missing: {gaps:?}"
    );

    // Declaring rows in `app.t`, the three refusals above become three gaps,
    // on the table — the report the operator needed before `apply` took the
    // lock.
    let exact: pbps_mssql::doctor::DataTables = [("app.t".parse().unwrap(), seeded_table())]
        .into_iter()
        .collect();
    let held = data_permissions(&mut lp, &exact).await;
    assert_eq!(
        named_gaps(&held),
        [
            "DELETE on OBJECT::[app].[t]",
            "INSERT on OBJECT::[app].[t]",
            "UPDATE on OBJECT::[app].[t]",
        ],
        "{held:?}"
    );

    // Granted on the **table** and nowhere wider — the shape a careful DBA
    // reaches for, and the one a schema-scoped question calls a gap. The
    // account is ready and the row statements run.
    db.conn
        .execute(&format!(
            "USE [{0}]; GRANT INSERT, UPDATE, DELETE ON app.t TO [{login}];",
            db.name
        ))
        .await
        .expect("grant the DML on the table");
    drop(lp);
    let mut lp = connect_live(&as_login).await.expect("reconnect");
    let held = data_permissions(&mut lp, &exact).await;
    assert!(
        !held.schemas["app"].contains("INSERT"),
        "the premise: nothing is held on the schema: {held:?}"
    );
    let gaps = pbps_mssql::doctor::missing(&held);
    assert!(gaps.is_empty(), "{gaps:?}");
    for statement in [
        "INSERT INTO app.t (code, label) VALUES ('b', N'B');",
        "UPDATE app.t SET label = N'B' WHERE code = 'a';",
        "DELETE FROM app.t WHERE code = 'a';",
    ] {
        lp.execute(statement)
            .await
            .unwrap_or_else(|e| panic!("`{statement}` was still refused: {e}"));
    }

    // The converse, and the worse direction: the whole schema granted with the
    // one table denied. A schema-scoped question answers 1 and would report
    // ready; the statement really fails. Only the object question sees it.
    db.conn
        .execute(&format!(
            "USE [{0}]; \
             REVOKE INSERT, UPDATE, DELETE ON app.t FROM [{login}]; \
             GRANT INSERT, UPDATE, DELETE ON SCHEMA::app TO [{login}]; \
             DENY INSERT ON app.t TO [{login}];",
            db.name
        ))
        .await
        .expect("grant the schema and deny the table");
    drop(lp);
    let mut lp = connect_live(&as_login).await.expect("reconnect");
    let held = data_permissions(&mut lp, &exact).await;
    assert!(
        held.schemas["app"].contains("INSERT"),
        "the premise: the schema grant stands: {held:?}"
    );
    assert!(
        lp.execute("INSERT INTO app.t (code, label) VALUES ('c', N'C');")
            .await
            .is_err(),
        "the premise: the DENY really refuses the statement"
    );
    assert_eq!(
        named_gaps(&held),
        ["INSERT on OBJECT::[app].[t]"],
        "{held:?}"
    );

    // A table this deployment has still to create: no object to ask about, so
    // the question falls back to its schema — every first deployment of a
    // project that seeds rows. `app` carries the DML here, so it is ready.
    let unbuilt: pbps_mssql::doctor::DataTables =
        [("app.unbuilt".parse().unwrap(), seeded_table())]
            .into_iter()
            .collect();
    let held = data_permissions(&mut lp, &unbuilt).await;
    assert!(
        held.data_objects.is_empty(),
        "a table that is not there has no object row: {held:?}"
    );
    let gaps = pbps_mssql::doctor::missing(&held);
    assert!(gaps.is_empty(), "the schema grant covers it: {gaps:?}");

    // And with the schema's DML gone, that same fallback is what reports the
    // gap — at the schema, the only place a grant can sit before the table
    // exists.
    db.conn
        .execute(&format!(
            "USE [{0}]; REVOKE INSERT, UPDATE, DELETE ON SCHEMA::app FROM [{login}];",
            db.name
        ))
        .await
        .expect("revoke the schema DML");
    drop(lp);
    let mut lp = connect_live(&as_login).await.expect("reconnect");
    let held = data_permissions(&mut lp, &unbuilt).await;
    assert_eq!(
        named_gaps(&held),
        [
            "DELETE on SCHEMA::[app]",
            "INSERT on SCHEMA::[app]",
            "UPDATE on SCHEMA::[app]",
        ],
        "{held:?}"
    );

    drop(lp);
    drop_login(&login).await;
    db.drop().await;
}

/// Every object name `doctor` asks about is the *declared* one
/// (`crates/pbps-cli/src/doctor.rs`), and a pending rename has not
/// necessarily reached a given environment yet. `sp_rename` keeps a `GRANT`
/// or a `DENY` with the object rather than with the name it was asked under
/// (measured on the pinned image, issue #133) — so a question asked under the
/// declared name finds nothing there and silently falls back to the schema: a
/// careful DBA's object-level grant reads as a gap it does not have, and an
/// object-level `DENY` that really blocks the deployment does not.
///
/// This environment holds `app.old_name`; the project's own ids file already
/// calls the same uid `app.new_name` — the rename a `plan` would emit, not
/// yet applied here. `doctor` reads the declared side and asks about
/// `app.new_name`; the login's grant and deny below are on `app.old_name`, so
/// only the resolution this test measures can connect the two.
#[tokio::test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
async fn a_grant_on_a_renamed_objects_current_name_is_seen_under_the_declared_one() {
    let mut db = TestDb::create("doctorrename").await;
    let login = format!("pbps_rn_{}", std::process::id());
    // Not a secret: this login exists for the length of one test inside a
    // throwaway container, and it is dropped below.
    let password = "pbpsLeastPrivilege!1";
    let as_login = least_privilege_login(&mut db, &login, password).await;

    // The physical table this environment actually has, still under its
    // current name: the rename this test is about has not been applied here.
    db.conn
        .execute(
            "CREATE TABLE app.old_name (code varchar(20) NOT NULL PRIMARY KEY, \
             label nvarchar(50) NOT NULL);",
        )
        .await
        .expect("create the table under its current name");

    // The environment's own recorded ids say this uid is `app.old_name`
    // here. The project's ids file already moved the same uid to
    // `app.new_name` — a plan applied to some other environment, or simply
    // staged and not yet run against this one.
    let uid: Uid = "t_renam1".parse().expect("a well-formed table uid");
    let mut recorded_ids = IdsFile::default();
    recorded_ids
        .tables
        .insert(uid.clone(), "app.old_name".parse().unwrap());
    let mut project_ids = IdsFile::default();
    project_ids
        .tables
        .insert(uid, "app.new_name".parse().unwrap());
    pbps_mssql::state::record(
        &mut db.conn,
        &snapshot(
            pbps_model::StateKind::Apply,
            &Schema::default(),
            &recorded_ids,
        ),
    )
    .await
    .expect("record the environment's own state");

    // Declared under the *new* name — the way `doctor` reads it off the
    // declarations, which already name the rename's destination.
    let data: pbps_mssql::doctor::DataTables = [("app.new_name".parse().unwrap(), seeded_table())]
        .into_iter()
        .collect();

    // Granted on the table alone, under its *current* name — the shape a
    // careful DBA reaches for, and the only name this environment has ever
    // had for the object.
    db.conn
        .execute(&format!(
            "USE [{0}]; GRANT INSERT, UPDATE, DELETE ON app.old_name TO [{login}];",
            db.name
        ))
        .await
        .expect("grant the DML on the object's current name");

    let mut lp = connect_live(&as_login).await.expect("connect as the login");
    let held = pbps_mssql::doctor::permissions(
        &mut lp,
        &[],
        &["app".to_owned()],
        &Default::default(),
        &pbps_mssql::doctor::GrantTargets::default(),
        &data,
        &Default::default(),
        &project_ids,
    )
    .await
    .expect("read permissions");
    assert!(
        !held.schemas["app"].contains("INSERT"),
        "the premise: nothing is held on the schema: {held:?}"
    );
    let gaps = pbps_mssql::doctor::missing(&held);
    assert!(
        gaps.is_empty(),
        "a grant on the object's current name must be seen, though the \
         declarations already call it something else: {gaps:?}"
    );

    // The converse, and the worse direction: the whole schema granted, with a
    // `DENY` on the object's current name. Asked under the declared name —
    // which the object does not answer to here — the question would find
    // nothing to deny and fall back to the schema, reporting ready while the
    // statement really fails.
    db.conn
        .execute(&format!(
            "USE [{0}]; \
             REVOKE INSERT, UPDATE, DELETE ON app.old_name FROM [{login}]; \
             GRANT INSERT, UPDATE, DELETE ON SCHEMA::app TO [{login}]; \
             DENY INSERT ON app.old_name TO [{login}];",
            db.name
        ))
        .await
        .expect("grant the schema and deny the object's current name");
    drop(lp);
    let mut lp = connect_live(&as_login).await.expect("reconnect");
    let held = pbps_mssql::doctor::permissions(
        &mut lp,
        &[],
        &["app".to_owned()],
        &Default::default(),
        &pbps_mssql::doctor::GrantTargets::default(),
        &data,
        &Default::default(),
        &project_ids,
    )
    .await
    .expect("read permissions");
    assert!(
        held.schemas["app"].contains("INSERT"),
        "the premise: the schema grant stands: {held:?}"
    );
    assert!(
        lp.execute("INSERT INTO app.old_name (code, label) VALUES ('a', N'A');")
            .await
            .is_err(),
        "the premise: the DENY on the object's current name really refuses the statement"
    );
    assert_eq!(
        named_gaps(&held),
        ["INSERT on OBJECT::[app].[old_name]"],
        "a DENY on the object's current name must be a gap on that object, resolved \
         from the declared one, not silently answered by the schema grant: {held:?}"
    );

    // And the rename really happens: `sp_rename` keeps the `DENY` with the
    // object, not with the name, so the same statement is refused under the
    // new name too — the failure `doctor` exists to catch before `apply`
    // gets there, not after.
    db.conn
        .execute("EXEC sp_rename 'app.old_name', 'new_name';")
        .await
        .expect("rename the table");
    drop(lp);
    let mut lp = connect_live(&as_login)
        .await
        .expect("reconnect after the rename");
    assert!(
        lp.execute("INSERT INTO app.new_name (code, label) VALUES ('a', N'A');")
            .await
            .is_err(),
        "sp_rename keeps the DENY with the object: the INSERT must still be \
         refused under its new name"
    );

    drop(lp);
    drop_login(&login).await;
    db.drop().await;
}

/// The collision the resolution above has to refuse, not just the resolution
/// itself: a rename frees the name the departing identity carried, and the
/// same plan can declare a *new* table under that freed name before the
/// rename has reached this environment. Both declared names — `app.new_name`
/// (the rename's destination) and `app.old_name` (the fresh declaration
/// reusing what the rename frees) — resolve through the project's own ids to
/// `app.old_name`, the one physical table this environment actually has.
///
/// Asking under the shared name and keying the answer by it once collapsed
/// one of the two declarations' distinct DML demands into the other's map
/// entry (issue #133 round 2, `Preserve distinct demands when a rename
/// source is reused`); this test pins that `app.new_name`'s demand is
/// answered by the object it resolves to, and `app.old_name`'s own demand —
/// which this resolution cannot safely ask about, since the name is already
/// confirmed to be a different identity's object — still falls back to the
/// schema and is still reported, not silently dropped.
#[tokio::test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
async fn a_renamed_and_a_reused_name_keep_their_own_distinct_demands() {
    let mut db = TestDb::create("doctorreuse").await;
    let login = format!("pbps_ru_{}", std::process::id());
    let password = "pbpsLeastPrivilege!1";
    let as_login = least_privilege_login(&mut db, &login, password).await;

    // The one physical table this environment has, still under its current
    // name — the rename this test is about has not been applied here, and
    // there never was a second physical table under the name it frees.
    db.conn
        .execute(
            "CREATE TABLE app.old_name (code varchar(20) NOT NULL PRIMARY KEY, \
             label nvarchar(50) NOT NULL);",
        )
        .await
        .expect("create the table under its current name");

    // Object-level INSERT alone — not UPDATE, not DELETE, and nothing on the
    // schema — so a gap reported against the wrong securable or read from
    // the wrong identity's answer is distinguishable from one reported
    // correctly.
    db.conn
        .execute(&format!(
            "USE [{0}]; GRANT INSERT ON app.old_name TO [{login}];",
            db.name
        ))
        .await
        .expect("grant INSERT on the object's current name");

    let uid1: Uid = "t_renam1".parse().expect("a well-formed table uid");
    let uid2: Uid = "t_frees2".parse().expect("a well-formed table uid");
    let mut recorded_ids = IdsFile::default();
    recorded_ids
        .tables
        .insert(uid1.clone(), "app.old_name".parse().unwrap());
    let mut project_ids = IdsFile::default();
    project_ids
        .tables
        .insert(uid1, "app.new_name".parse().unwrap());
    project_ids
        .tables
        .insert(uid2, "app.old_name".parse().unwrap());
    pbps_mssql::state::record(
        &mut db.conn,
        &snapshot(
            pbps_model::StateKind::Apply,
            &Schema::default(),
            &recorded_ids,
        ),
    )
    .await
    .expect("record the environment's own state");

    // Both declared, under their own names: the rename's destination, and
    // the fresh declaration reusing the name it frees.
    let data: pbps_mssql::doctor::DataTables = [
        ("app.new_name".parse().unwrap(), seeded_table()),
        ("app.old_name".parse().unwrap(), seeded_table()),
    ]
    .into_iter()
    .collect();

    let mut lp = connect_live(&as_login).await.expect("connect as the login");
    let held = pbps_mssql::doctor::permissions(
        &mut lp,
        &[],
        &["app".to_owned()],
        &Default::default(),
        &pbps_mssql::doctor::GrantTargets::default(),
        &data,
        &Default::default(),
        &project_ids,
    )
    .await
    .expect("read permissions");
    assert!(
        held.schemas["app"].is_disjoint(
            &["INSERT", "UPDATE", "DELETE"]
                .into_iter()
                .map(str::to_owned)
                .collect()
        ),
        "the premise: nothing is held on the schema: {held:?}"
    );

    let mut named: Vec<String> = pbps_mssql::doctor::missing(&held)
        .iter()
        .map(|g| format!("{} on {}", g.permission, g.securable()))
        .collect();
    named.sort();
    assert_eq!(
        named,
        [
            // `app.new_name`'s own demand, answered by the object it
            // actually resolves to — proof it was not collapsed into
            // `app.old_name`'s entry or lost to it. Only INSERT was granted
            // on the object, so UPDATE and DELETE are its gaps here.
            "DELETE on OBJECT::[app].[old_name]",
            // `app.old_name`'s own demand, which could not be asked about
            // at object scope at all — the name is already confirmed to be
            // `app.new_name`'s current object — so all three fall back to
            // the schema instead of silently vanishing or reading the other
            // identity's INSERT as if it were its own.
            "DELETE on SCHEMA::[app]",
            "INSERT on SCHEMA::[app]",
            "UPDATE on OBJECT::[app].[old_name]",
            "UPDATE on SCHEMA::[app]",
        ],
        "{:?}",
        pbps_mssql::doctor::missing(&held)
    );

    drop(lp);
    drop_login(&login).await;
    db.drop().await;
}

/// The same collision, reachable through a declared grant target instead of
/// a declared data table: `grant_targets()` resolves `granted.objects`
/// exactly the way `data` is resolved above, and the same rename-frees-a-
/// name-a-new-declaration-reuses shape can collide there too. GRANTED has no
/// schema-scope fallback the way the data requirements do, so the target
/// this resolution cannot safely ask about must be an unconditional gap —
/// not silently dropped, and not answered from the other identity's object.
#[tokio::test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
async fn a_granted_target_whose_name_is_reused_is_an_unconditional_gap() {
    let mut db = TestDb::create("doctorgtreuse").await;
    let login = format!("pbps_gr_{}", std::process::id());
    let password = "pbpsLeastPrivilege!1";
    let as_login = least_privilege_login(&mut db, &login, password).await;

    db.conn
        .execute(
            "CREATE TABLE app.old_name (code varchar(20) NOT NULL PRIMARY KEY, \
             label nvarchar(50) NOT NULL); \
             CREATE ROLE app_writer;",
        )
        .await
        .expect("create the table and the managed role");
    // The role holds CONTROL on the one physical object, under its current
    // name — a careful DBA's grant, on the object the rename has not
    // reached here yet.
    db.conn
        .execute(&format!(
            "USE [{0}]; \
             GRANT CONTROL ON app.old_name TO app_writer; \
             GRANT CREATE ROLE, ALTER ANY ROLE TO [{login}]; \
             ALTER ROLE app_writer ADD MEMBER [{login}];",
            db.name
        ))
        .await
        .expect("grant CONTROL on the object's current name and add the login");

    let uid1: Uid = "t_renam3".parse().expect("a well-formed table uid");
    let uid2: Uid = "t_frees4".parse().expect("a well-formed table uid");
    let mut recorded_ids = IdsFile::default();
    recorded_ids
        .tables
        .insert(uid1.clone(), "app.old_name".parse().unwrap());
    let mut project_ids = IdsFile::default();
    project_ids
        .tables
        .insert(uid1, "app.new_name".parse().unwrap());
    project_ids
        .tables
        .insert(uid2, "app.old_name".parse().unwrap());
    pbps_mssql::state::record(
        &mut db.conn,
        &snapshot(
            pbps_model::StateKind::Apply,
            &Schema::default(),
            &recorded_ids,
        ),
    )
    .await
    .expect("record the environment's own state");

    // Both declared as grant targets, under their own names: the rename's
    // destination, and the fresh declaration reusing the name it frees.
    let targets = pbps_mssql::doctor::GrantTargets {
        permissions: Default::default(),
        objects: vec![
            "app.new_name".parse().unwrap(),
            "app.old_name".parse().unwrap(),
        ],
        schemas: vec![],
        roles: vec!["app_writer".to_owned().into()],
        ..Default::default()
    };

    let mut lp = connect_live(&as_login).await.expect("connect as the login");
    let held = pbps_mssql::doctor::permissions(
        &mut lp,
        &[],
        &["app".to_owned()],
        &Default::default(),
        &targets,
        &pbps_mssql::doctor::DataTables::new(),
        &Default::default(),
        &project_ids,
    )
    .await
    .expect("read permissions");

    let mut named: Vec<String> = pbps_mssql::doctor::missing(&held)
        .iter()
        .map(|g| format!("{} on {}", g.permission, g.securable()))
        .collect();
    named.sort();
    assert_eq!(
        named,
        // `app.new_name`'s own target is answered by the object it actually
        // resolves to and is fully granted there, so it reports no gap.
        // `app.old_name`'s own target could not be safely asked about at
        // all, so it is an unconditional CONTROL gap under its own declared
        // name — not silently dropped, and not answered by `app.new_name`'s
        // CONTROL as if it were its own.
        ["CONTROL on OBJECT::[app].[old_name]"],
        "{:?}",
        pbps_mssql::doctor::missing(&held)
    );

    drop(lp);
    drop_login(&login).await;
    db.drop().await;
}

/// The second door into the same collision, round 2's own review found
/// (issue #133 round 3): a rename to `app.new_name` frees `app.Old_Name`,
/// and the same plan declares a new `app.old_name` — three different Rust
/// strings. Measured directly here rather than assumed: this container's
/// default collation is `SQL_Latin1_General_CP1_CI_AS`, case-insensitive,
/// so `OBJECT_ID`/`HAS_PERMS_BY_NAME` read `app.Old_Name` and `app.old_name`
/// as the *same* securable — a claim check that trusted Rust's exact `Eq`
/// would never see this collision, and the new table would silently inherit
/// the departing identity's permissions answer.
#[tokio::test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests-pg.sh)"]
async fn a_case_differing_reused_name_collides_under_the_servers_default_collation() {
    let mut db = TestDb::create("doctorcasereuse").await;
    let login = format!("pbps_cs_{}", std::process::id());
    let password = "pbpsLeastPrivilege!1";
    let as_login = least_privilege_login(&mut db, &login, password).await;

    // The one physical table this environment has, spelled with the case
    // the recorded ids remember it under.
    db.conn
        .execute(
            "CREATE TABLE app.Old_Name (code varchar(20) NOT NULL PRIMARY KEY, \
             label nvarchar(50) NOT NULL);",
        )
        .await
        .expect("create the table under its current, mixed-case name");

    // Measured, not assumed: the server really does read the two spellings
    // as one object on this container.
    let same_object: i32 = db
        .conn
        .query("SELECT CASE WHEN OBJECT_ID('app.Old_Name') = OBJECT_ID('app.old_name') THEN 1 ELSE 0 END;")
        .await
        .expect("compare the two spellings")[0]
        .try_get_at(0)
        .unwrap()
        .unwrap();
    assert_eq!(
        same_object, 1,
        "the premise this test measures: the server's default collation \
         must read `app.Old_Name` and `app.old_name` as one object"
    );

    // Object-level INSERT alone, spelled the way the recorded ids remember
    // it — not UPDATE, not DELETE, and nothing on the schema.
    db.conn
        .execute(&format!(
            "USE [{0}]; GRANT INSERT ON app.Old_Name TO [{login}];",
            db.name
        ))
        .await
        .expect("grant INSERT on the object's current, mixed-case name");

    let uid1: Uid = "t_ccc333".parse().expect("a well-formed table uid");
    let uid2: Uid = "t_ddd444".parse().expect("a well-formed table uid");
    let mut recorded_ids = IdsFile::default();
    recorded_ids
        .tables
        .insert(uid1.clone(), "app.Old_Name".parse().unwrap());
    let mut project_ids = IdsFile::default();
    project_ids
        .tables
        .insert(uid1, "app.new_name".parse().unwrap());
    project_ids
        .tables
        .insert(uid2, "app.old_name".parse().unwrap());
    pbps_mssql::state::record(
        &mut db.conn,
        &snapshot(
            pbps_model::StateKind::Apply,
            &Schema::default(),
            &recorded_ids,
        ),
    )
    .await
    .expect("record the environment's own state");

    let data: pbps_mssql::doctor::DataTables = [
        ("app.new_name".parse().unwrap(), seeded_table()),
        ("app.old_name".parse().unwrap(), seeded_table()),
    ]
    .into_iter()
    .collect();

    let mut lp = connect_live(&as_login).await.expect("connect as the login");
    let held = pbps_mssql::doctor::permissions(
        &mut lp,
        &[],
        &["app".to_owned()],
        &Default::default(),
        &pbps_mssql::doctor::GrantTargets::default(),
        &data,
        &Default::default(),
        &project_ids,
    )
    .await
    .expect("read permissions");

    let mut named: Vec<String> = pbps_mssql::doctor::missing(&held)
        .iter()
        .map(|g| format!("{} on {}", g.permission, g.securable()))
        .collect();
    named.sort();
    assert_eq!(
        named,
        [
            // `app.new_name`'s own demand, answered by the object it
            // actually resolves to. Only INSERT was granted, so UPDATE and
            // DELETE are its gaps here.
            "DELETE on OBJECT::[app].[Old_Name]",
            // `app.old_name`'s own demand: its resolution collides, under
            // this server's collation, with `app.new_name`'s confirmed
            // claim on `app.Old_Name`, so it could not be asked about at
            // object scope at all and falls back to the schema instead of
            // silently reading the other identity's INSERT as its own.
            "DELETE on SCHEMA::[app]",
            "INSERT on SCHEMA::[app]",
            "UPDATE on OBJECT::[app].[Old_Name]",
            "UPDATE on SCHEMA::[app]",
        ],
        "{:?}",
        pbps_mssql::doctor::missing(&held)
    );

    drop(lp);
    drop_login(&login).await;
    db.drop().await;
}

/// #676: whether an added column reuses a recorded column's name is the
/// database collation's answer. On an accent-insensitive database `cafe` is
/// `café`, which no fold in Rust would say; on a case-sensitive one `Label` is
/// not `label`. Only the same table's names are compared.
#[tokio::test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
async fn a_reused_column_name_is_found_by_the_databases_collation() {
    for (collation, recorded, added, reused) in [
        ("SQL_Latin1_General_CP1_CI_AI", "café", "cafe", true),
        ("SQL_Latin1_General_CP1_CI_AS", "label", "LABEL", true),
        ("Latin1_General_CS_AS", "label", "Label", false),
    ] {
        let mut db = TestDb::create_collated("doctorcolumn676", collation).await;
        let found = pbps_mssql::catalog::tables_reusing_a_column_name(
            &mut db.conn,
            &[(0, added.to_owned()), (1, "other".to_owned())],
            &[(0, recorded.to_owned()), (1, recorded.to_owned())],
        )
        .await
        .expect("the comparison");
        let expected: std::collections::BTreeSet<usize> = if reused {
            [0].into_iter().collect()
        } else {
            Default::default()
        };
        assert_eq!(found, expected, "{collation}: {recorded} / {added}");
        db.drop().await;
    }
}

/// #384: the claim check asks the engine, not a Rust fold. On an
/// accent-insensitive database `app.café` and `app.cafe` are one securable,
/// which `to_lowercase` kept apart. With a rename freeing `app.café` and a new
/// `app.cafe` declared, the new table must not be asked about under the
/// departing identity's object. On a case-sensitive database, the control,
/// `app.Old_Name` and `app.old_name` are two tables, and the new one is asked
/// about as itself.
#[tokio::test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
async fn a_reused_name_collides_by_the_databases_collation_not_by_a_case_fold() {
    for (collation, old, new_decl, collides) in [
        ("SQL_Latin1_General_CP1_CI_AI", "app.café", "app.cafe", true),
        (
            "Latin1_General_CS_AS",
            "app.Old_Name",
            "app.old_name",
            false,
        ),
    ] {
        let mut db = TestDb::create_collated("doctorcollation384", collation).await;
        db.conn
            .execute("IF SCHEMA_ID(N'app') IS NULL EXEC(N'CREATE SCHEMA app;');")
            .await
            .expect("the app schema");
        let (schema, old_table) = old.split_once('.').unwrap();
        let (_, new_table) = new_decl.split_once('.').unwrap();
        db.conn
            .execute(&format!(
                "CREATE TABLE [{schema}].[{old_table}] (code varchar(20) NOT NULL PRIMARY KEY, \
                 label nvarchar(50) NOT NULL);"
            ))
            .await
            .expect("the departing identity's table");
        if !collides {
            // A different table here: the control asks about it as itself.
            db.conn
                .execute(&format!(
                    "CREATE TABLE [{schema}].[{new_table}] (code varchar(20) NOT NULL \
                     PRIMARY KEY, label nvarchar(50) NOT NULL);"
                ))
                .await
                .expect("the arriving identity's own table");
        }
        let uid1: Uid = "t_eee555".parse().unwrap();
        let uid2: Uid = "t_fff666".parse().unwrap();
        let mut recorded_ids = IdsFile::default();
        recorded_ids
            .tables
            .insert(uid1.clone(), old.parse().unwrap());
        let mut project_ids = IdsFile::default();
        project_ids
            .tables
            .insert(uid1, "app.new_name".parse().unwrap());
        project_ids.tables.insert(uid2, new_decl.parse().unwrap());
        pbps_mssql::state::record(
            &mut db.conn,
            &snapshot(
                pbps_model::StateKind::Apply,
                &Schema::default(),
                &recorded_ids,
            ),
        )
        .await
        .expect("record the environment's own state");
        let data: pbps_mssql::doctor::DataTables = [
            ("app.new_name".parse().unwrap(), seeded_table()),
            (new_decl.parse().unwrap(), seeded_table()),
        ]
        .into_iter()
        .collect();
        let held = pbps_mssql::doctor::permissions(
            &mut db.conn,
            &[],
            &["app".to_owned()],
            &Default::default(),
            &pbps_mssql::doctor::GrantTargets::default(),
            &data,
            &Default::default(),
            &project_ids,
        )
        .await
        .expect("read permissions");
        let arriving: pbps_model::ObjectName = new_decl.parse().unwrap();
        let departing: pbps_model::ObjectName = old.parse().unwrap();
        let asked: Vec<&pbps_model::ObjectName> = held.data_objects.keys().collect();
        assert!(
            asked.contains(&&departing),
            "{collation}: the confirmed rename is asked under the recorded name: {asked:?}"
        );
        assert_eq!(
            asked.contains(&&arriving),
            !collides,
            "{collation}: {new_decl} beside a recorded {old}: {asked:?}"
        );
        db.drop().await;
    }
}

/// #673: which names are one securable is the collation's answer, so on a
/// case-insensitive database a foreign-key target spelled `app.T` beside a
/// declared `app.t`, and a catalog child `app.kid` of a declared `app.Kid`, are
/// managed tables. They were asked about a second time under their other
/// spelling. On a case-sensitive database they are different tables, and are
/// asked about.
#[tokio::test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
async fn a_managed_table_under_another_spelling_is_not_asked_about_twice() {
    for (collation, one_securable) in [
        ("SQL_Latin1_General_CP1_CI_AS", true),
        ("Latin1_General_CS_AS", false),
    ] {
        let mut db = TestDb::create_collated("doctorspelling673", collation).await;
        db.conn
            .execute("IF SCHEMA_ID(N'app') IS NULL EXEC(N'CREATE SCHEMA app;');")
            .await
            .expect("the app schema");
        db.conn
            .execute(
                "CREATE TABLE app.t (code varchar(20) NOT NULL PRIMARY KEY, \
                 label nvarchar(50) NOT NULL); INSERT INTO app.t VALUES ('a', N'A');
                 CREATE TABLE app.kid (id int NOT NULL PRIMARY KEY, \
                 parent varchar(20) NULL REFERENCES app.t(code));",
            )
            .await
            .expect("the parent and its child");
        let managed: Vec<pbps_model::ObjectName> =
            vec!["app.t".parse().unwrap(), "app.Kid".parse().unwrap()];
        let mut referenced = pbps_mssql::doctor::ReferencedColumns::new();
        referenced.insert(
            "app.T".parse().unwrap(),
            ["code".into()].into_iter().collect(),
        );
        let data: pbps_mssql::doctor::DataTables = [("app.t".parse().unwrap(), seeded_table())]
            .into_iter()
            .collect();
        let held = pbps_mssql::doctor::permissions(
            &mut db.conn,
            &managed,
            &["app".to_owned()],
            &referenced,
            &pbps_mssql::doctor::GrantTargets::default(),
            &data,
            &Default::default(),
            &IdsFile::default(),
        )
        .await
        .expect("read permissions");
        let target: pbps_model::ObjectName = "app.T".parse().unwrap();
        assert_eq!(
            held.referenced_objects.contains_key(&target),
            !one_securable,
            "{collation}: the foreign-key target: {:?}",
            held.referenced_objects
        );
        let child = pbps_mssql::doctor::Securable::Object("app.kid".parse().unwrap());
        assert_eq!(
            held.delete_children.contains_key(&child),
            !one_securable,
            "{collation}: the delete count's child: {:?}",
            held.delete_children
        );
        db.drop().await;
    }
}

/// The count that runs *before* a reference-data `DELETE` refuses until it can
/// prove the row-level security policy catalog readable, and `doctor` has to
/// say which read that is (DECISIONS 468, 505).
///
/// Nothing here can be settled without the engine. Whether `VIEW DEFINITION` on
/// the managed schema lets a policy in another schema be seen, what the count
/// really does to an account holding everything `doctor` used to ask for, and —
/// the half a database `GRANT` cannot fix — whether an effective object or
/// schema metadata `DENY` still stops it, are all claims about SQL Server. Each
/// state below is measured twice: the gap `doctor` reports, and the refusal the
/// real probe and the emitted guard meet under the same permissions.
///
/// The parent is in `app`, the child in a schema this project does not manage,
/// and the policy in a third — the arrangement `Needed::Managed`'s schema-scoped
/// `VIEW DEFINITION` cannot see, and the reason the requirement is asked at the
/// database.
#[tokio::test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
async fn a_declaration_that_removes_rows_is_told_which_policy_catalog_read_its_count_needs() {
    use pbps_model::RowChange;
    use pbps_model::{Change, ChangeSet, PlannedChange, RowKey, change::DeleteCause};

    let mut db = TestDb::create("doctorrls").await;
    let login = format!("pbps_rls_{}", std::process::id());
    // Not a secret: this login exists for the length of one test inside a
    // throwaway container, and it is dropped below.
    let password = "pbpsLeastPrivilege!1";
    let as_login = least_privilege_login(&mut db, &login, password).await;
    let role = format!("{login}_readers");

    // The declared table, with the row DML granted on it, so that every gap
    // below is about the catalog read and not about a permission the setup
    // forgot.
    db.conn
        .execute(
            "CREATE TABLE app.t (code varchar(20) NOT NULL PRIMARY KEY, \
             label nvarchar(50) NOT NULL); INSERT INTO app.t VALUES ('a', N'A');",
        )
        .await
        .expect("create the declared table");
    db.conn
        .execute(&format!(
            "GRANT INSERT, UPDATE, DELETE ON app.t TO [{login}]; \
             CREATE ROLE [{role}]; ALTER ROLE [{role}] ADD MEMBER [{login}];"
        ))
        .await
        .expect("grant the row DML and make the role");
    // `CREATE SCHEMA` and `CREATE FUNCTION` each have to be first in a batch.
    db.conn
        .execute("EXEC(N'CREATE SCHEMA kid;'); EXEC(N'CREATE SCHEMA sec;');")
        .await
        .expect("create the unmanaged schemas");
    db.conn
        .execute(
            "CREATE TABLE kid.child (id int NOT NULL PRIMARY KEY, \
             parent varchar(20) NULL REFERENCES app.t(code) ON DELETE CASCADE, \
             owner_id int NOT NULL); INSERT INTO kid.child VALUES (1, 'a', 1);",
        )
        .await
        .expect("create the referencing child");
    // The read the count makes of that child (`Needed::DeleteChild`, issue
    // #515). Granted here so that the gap this test is about is the
    // policy-catalog one: the child is a real demand of this fixture's own
    // declaration, and it has its own test.
    db.conn
        .execute(&format!(
            "USE [{0}]; GRANT SELECT ON OBJECT::kid.child TO [{login}];",
            db.name
        ))
        .await
        .expect("grant the child's read");
    db.conn
        .execute(
            "CREATE FUNCTION sec.only_owner(@owner_id int) RETURNS TABLE WITH SCHEMABINDING \
             AS RETURN SELECT 1 AS allowed \
             WHERE @owner_id = CONVERT(int, SESSION_CONTEXT(N'visible_owner'));",
        )
        .await
        .expect("create the predicate");
    db.conn
        .execute(
            "CREATE SECURITY POLICY sec.children \
             ADD FILTER PREDICATE sec.only_owner(owner_id) ON kid.child WITH (STATE=ON);",
        )
        .await
        .expect("create the policy");
    // The filter hides the child from every session, `sa` included, so the
    // owner's own count below has to opt into seeing it. That the deployer
    // cannot is the point of the fixture; that this connection can is what
    // makes "the child is still there" a real observation.
    db.conn
        .execute("EXEC sys.sp_set_session_context @key=N'visible_owner', @value=1;")
        .await
        .expect("see the child from this connection");

    let deletion = Change::Row(RowChange::DeleteRow {
        table: TableName::new("app", "t"),
        key_column: "code".into(),
        key: RowKey::from("a"),
        cause: DeleteCause::Undeclared,
        dropped: Default::default(),
        row: Default::default(),
        types: Default::default(),
        after_types: Default::default(),
        key_type: None,
    });
    let probe_sql = Mssql
        .fixture_preflight(&ChangeSet {
            changes: vec![PlannedChange::new(deletion.clone())],
        })
        .probes
        .remove(0)
        .sql;
    let guard_sql = Mssql
        .fixture_emit(&deletion, Default::default())
        .unwrap()
        .remove(0)
        .sql;

    // The policy's own id, which is all the report can offer for it: the `DENY`
    // below is what takes its name away — measured on the pinned image,
    // `OBJECT_NAME` answers NULL for it, and a grant on its schema does not
    // bring the name back. Read here as the owner, so the assertion names the
    // right object rather than whatever id came back.
    let rows = db
        .conn
        .query("SELECT OBJECT_ID(N'sec.children') AS id;")
        .await
        .expect("read the policy's id");
    let policy_id: i32 = rows[0]
        .try_get("id")
        .expect("id")
        .expect("the policy is there");

    let exact: pbps_mssql::doctor::DataTables = [("app.t".parse().unwrap(), seeded_table())]
        .into_iter()
        .collect();
    // The same table declared `mode: ensure`: rows inserted and corrected, none
    // removed. No `DELETE` is ever emitted for it, so the count never runs and
    // this broad database grant must not be demanded (the over-demand this
    // requirement is gated to avoid).
    let ensure: pbps_mssql::doctor::DataTables = [("app.t".parse().unwrap(), ensured_table())]
        .into_iter()
        .collect();

    for (state, change, expected_gaps, refusal) in [
        (
            // Everything `doctor` asked for before this requirement existed:
            // the base minus the one grant this requirement added to it.
            "nothing granted at the database",
            format!("REVOKE VIEW DEFINITION TO [{login}];"),
            vec!["VIEW DEFINITION on the database".to_owned()],
            "requires database VIEW DEFINITION",
        ),
        (
            // Granted, and the count gets past the visibility proof to the
            // answer it exists to give: an enabled FILTER predicate.
            "database VIEW DEFINITION granted",
            format!("GRANT VIEW DEFINITION TO [{login}];"),
            vec![],
            "row-level security FILTER predicate",
        ),
        (
            // The half the database grant cannot fix (DECISIONS 460).
            "a direct metadata DENY on the policy",
            format!("DENY VIEW DEFINITION ON OBJECT::sec.children TO [{login}];"),
            vec![format!(
                "VIEW DEFINITION on OBJECT::<unnameable: id {policy_id}>"
            )],
            "metadata DENY",
        ),
        (
            // And reached through a role, which is how a real deployment
            // account collects one.
            "a role-inherited metadata DENY on the policy's schema",
            format!(
                "REVOKE VIEW DEFINITION ON OBJECT::sec.children FROM [{login}]; \
                 DENY VIEW DEFINITION ON SCHEMA::sec TO [{role}];"
            ),
            vec!["VIEW DEFINITION on SCHEMA::[sec]".to_owned()],
            "metadata DENY",
        ),
    ] {
        db.conn
            .execute(&change)
            .await
            .unwrap_or_else(|e| panic!("{state}: {e}"));
        let mut lp = connect_live(&as_login)
            .await
            .unwrap_or_else(|e| panic!("{state}: connect as the login: {e}"));

        let held = data_permissions(&mut lp, &exact).await;
        assert_eq!(named_gaps(&held), expected_gaps, "{state}: {held:?}");
        // The same account, the same server, a declaration that removes no
        // row: neither the database read nor a denial is reported, because
        // neither is needed.
        let held = data_permissions(&mut lp, &ensure).await;
        assert!(
            named_gaps(&held).is_empty(),
            "{state}: a declaration that emits no DELETE was asked for the \
             delete count's catalog read: {held:?}"
        );

        // What the account really meets, which is what makes the report above
        // a readiness answer rather than a guess.
        let counted = lp
            .query(&probe_sql)
            .await
            .map(|_| ())
            .map_err(|e| e.to_string());
        assert!(
            counted.as_ref().is_err_and(|e| e.contains(refusal)),
            "{state}: {counted:?}"
        );
        let guarded = lp
            .execute(&guard_sql)
            .await
            .map(|_| ())
            .map_err(|e| e.to_string());
        assert!(
            guarded.as_ref().is_err_and(|e| e.contains(refusal)),
            "{state}: {guarded:?}"
        );
        drop(lp);
        // Read as the owner: the deployer cannot see this table at all, and a
        // cascade that ran would have taken the row with it.
        let rows = db
            .conn
            .query("SELECT COUNT(*) AS n FROM kid.child WHERE parent = 'a';")
            .await
            .expect("count the child");
        let n: i32 = rows[0].try_get("n").expect("n").expect("a count");
        assert_eq!(n, 1, "{state}: the hidden child was cascaded away");
    }

    drop_login(&login).await;
    db.drop().await;
}

/// The base a least-privilege login needs before any of the questions this
/// file asks about reference data: the managed permissions on `app`, the
/// ledger's own on `dbo`, the four database `CREATE`s, and the database-wide
/// `VIEW DEFINITION` the count before a reference-data `DELETE` asks for
/// (DECISIONS 505). Everything the tests below then add or take away is DML,
/// so a gap they report is about the grant under test and not about a
/// permission the setup forgot.
///
/// `CREATE SCHEMA` has to be first in its batch, so it travels inside an
/// `EXEC`, which gives it one of its own.
async fn least_privilege_login(db: &mut TestDb, login: &str, password: &str) -> String {
    db.conn
        .execute(&format!(
            "USE master; \
             IF SUSER_ID('{login}') IS NOT NULL DROP LOGIN [{login}]; \
             CREATE LOGIN [{login}] WITH PASSWORD = '{password}', CHECK_POLICY = OFF;"
        ))
        .await
        .expect("create login");
    db.conn
        .execute(&format!(
            "USE [{0}]; \
             EXEC(N'CREATE SCHEMA app;'); \
             CREATE USER [{login}] FOR LOGIN [{login}]; \
             GRANT VIEW DEFINITION, SELECT, ALTER, REFERENCES ON SCHEMA::app TO [{login}]; \
             GRANT SELECT, INSERT, DELETE, ALTER ON SCHEMA::dbo TO [{login}]; \
             GRANT CREATE TABLE, CREATE VIEW, CREATE PROCEDURE, CREATE FUNCTION TO [{login}]; \
             GRANT SELECT ON sys.sql_expression_dependencies TO [{login}]; \
             GRANT VIEW DEFINITION TO [{login}];",
            db.name
        ))
        .await
        .expect("grant the base");
    let base_no_credentials = conn_str()
        .split(';')
        .filter(|p| {
            let k = p
                .split('=')
                .next()
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase();
            !matches!(
                k.as_str(),
                "user id" | "uid" | "password" | "pwd" | "database"
            )
        })
        .collect::<Vec<_>>()
        .join(";");
    format!(
        "{base_no_credentials};User Id={login};Password={password};Database={}",
        db.name
    )
}

/// Whether this connection's account holds a permission on an object at
/// **object** scope, asked the plain way — the premise every assertion below
/// rests on, read from the engine rather than assumed.
async fn holds_at_object_scope(conn: &mut Conn, object: &str, permission: &str) -> bool {
    let rows = conn
        .query(&format!(
            "SELECT HAS_PERMS_BY_NAME('{object}', 'OBJECT', '{permission}') AS held;"
        ))
        .await
        .expect("ask the object question");
    let row = rows.first().expect("one row");
    let held: i32 = row.try_get("held").expect("held").unwrap_or(-1);
    held == 1
}

/// A column-level `GRANT` is a grant, and the readiness check has to see it.
///
/// SQL Server authorizes `UPDATE` column by column. An account granted exactly
/// the columns a declaration writes holds nothing at object scope — the object
/// question answers 0 — and its `UPDATE` runs. `doctor` used to report that as
/// a gap it did not have, and the remedy it printed (`GRANT UPDATE ON app.t`)
/// widened a deliberately narrow grant.
///
/// Nothing here can be settled without the engine. That the object question
/// answers 0 under a column grant, that the column question answers 1, that
/// the statement really runs, and — the case that decides which column list to
/// ask about — that a column added *after* a column-level grant is not covered
/// by it while one added after an object-level grant is.
#[tokio::test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
async fn a_column_level_grant_is_seen_where_the_object_level_answer_is_zero() {
    let mut db = TestDb::create("doctorcol").await;
    let login = format!("pbps_col_{}", std::process::id());
    // Not a secret: this login exists for the length of one test inside a
    // throwaway container, and it is dropped below.
    let password = "pbpsLeastPrivilege!1";
    let as_login = least_privilege_login(&mut db, &login, password).await;

    // Created by the owner, so that the login's refusals below are about DML
    // and not about the DDL.
    db.conn
        .execute(
            "CREATE TABLE app.t (code varchar(20) NOT NULL PRIMARY KEY, \
             label nvarchar(50) NULL, note nvarchar(50) NULL); \
             INSERT INTO app.t VALUES ('a', N'A', N'N');",
        )
        .await
        .expect("create the data table");
    // `INSERT` and `DELETE` on the object, so `UPDATE` is the only permission
    // in question — those two SQL Server does not take at column scope at all.
    // Then `UPDATE` on exactly the two columns the declaration can correct.
    db.conn
        .execute(&format!(
            "USE [{0}]; \
             GRANT INSERT, DELETE ON app.t TO [{login}]; \
             GRANT UPDATE ON app.t(label) TO [{login}]; \
             GRANT UPDATE ON app.t(note) TO [{login}];",
            db.name
        ))
        .await
        .expect("grant the column-level UPDATE");

    let declared: pbps_mssql::doctor::DataTables = [(
        "app.t".parse().unwrap(),
        seeded_table_with(&["label", "note"]),
    )]
    .into_iter()
    .collect();
    let mut lp = connect_live(&as_login).await.expect("connect as the login");
    // The premise: nothing at object scope, and the statement runs anyway.
    assert!(
        !holds_at_object_scope(&mut lp, "app.t", "UPDATE").await,
        "the premise: a column-level grant answers 0 at object scope"
    );
    lp.execute("UPDATE app.t SET label = N'B', note = N'M' WHERE code = 'a';")
        .await
        .expect("the premise: the column grant really authorizes the UPDATE");
    let held = data_permissions(&mut lp, &declared).await;
    assert!(
        held.data_objects[&"app.t".parse::<pbps_model::ObjectName>().unwrap()].contains("UPDATE"),
        "the column-level grant is what the object question answers with: {held:?}"
    );
    let gaps = pbps_mssql::doctor::missing(&held);
    assert!(gaps.is_empty(), "{gaps:?}");

    // One writable column short of the declaration, and it is a gap again —
    // reported on the object, which is where the operator's `GRANT` goes.
    // `doctor` never sees a plan, so "held on some column" is not a question
    // it could act on: the `UPDATE` may name any of them.
    db.conn
        .execute(&format!(
            "USE [{0}]; REVOKE UPDATE ON app.t(note) FROM [{login}];",
            db.name
        ))
        .await
        .expect("revoke one column");
    drop(lp);
    let mut lp = connect_live(&as_login).await.expect("reconnect");
    assert!(
        lp.execute("UPDATE app.t SET note = N'X' WHERE code = 'a';")
            .await
            .is_err(),
        "the premise: the revoked column really refuses the statement"
    );
    let held = data_permissions(&mut lp, &declared).await;
    assert_eq!(
        named_gaps(&held),
        ["UPDATE on OBJECT::[app].[t]"],
        "{held:?}"
    );

    // The column a plan is about to add. It is not in the catalog, so a
    // column list taken from there would say "every column is granted" and
    // call this ready for an `UPDATE` that will name a column the account
    // holds nothing on. Asked as *declared*, it answers 0.
    db.conn
        .execute(&format!(
            "USE [{0}]; GRANT UPDATE ON app.t(note) TO [{login}];",
            db.name
        ))
        .await
        .expect("restore the second column");
    let adds_a_column: pbps_mssql::doctor::DataTables = [(
        "app.t".parse().unwrap(),
        seeded_table_with(&["label", "note", "extra"]),
    )]
    .into_iter()
    .collect();
    drop(lp);
    let mut lp = connect_live(&as_login).await.expect("reconnect");
    assert!(
        pbps_mssql::doctor::missing(&data_permissions(&mut lp, &declared).await).is_empty(),
        "the premise: the two existing columns are granted again"
    );
    assert_eq!(
        named_gaps(&data_permissions(&mut lp, &adds_a_column).await),
        ["UPDATE on OBJECT::[app].[t]"],
        "a declared column that is not there yet is not granted either"
    );

    // And that gap is the truth, not caution: the column-level grants do not
    // reach a column added after them, and the object-level grant does.
    db.conn
        .execute("ALTER TABLE app.t ADD extra nvarchar(50) NULL;")
        .await
        .expect("add the column the declaration names");
    drop(lp);
    let mut lp = connect_live(&as_login).await.expect("reconnect");
    assert!(
        lp.execute("UPDATE app.t SET extra = N'X' WHERE code = 'a';")
            .await
            .is_err(),
        "a column-level grantee is refused the column added after its grants"
    );
    assert_eq!(
        named_gaps(&data_permissions(&mut lp, &adds_a_column).await),
        ["UPDATE on OBJECT::[app].[t]"],
        "the same gap, now that the column exists and is ungranted"
    );
    db.conn
        .execute(&format!(
            "USE [{0}]; GRANT UPDATE ON app.t TO [{login}];",
            db.name
        ))
        .await
        .expect("grant UPDATE on the object");
    drop(lp);
    let mut lp = connect_live(&as_login).await.expect("reconnect");
    lp.execute("UPDATE app.t SET extra = N'X' WHERE code = 'a';")
        .await
        .expect("an object-level grantee reaches a column added after the grant");
    let gaps = pbps_mssql::doctor::missing(&data_permissions(&mut lp, &adds_a_column).await);
    assert!(gaps.is_empty(), "{gaps:?}");

    drop(lp);
    drop_login(&login).await;
    db.drop().await;
}

#[tokio::test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB"]
async fn referenced_column_subsets_match_the_foreign_key_and_its_probe() {
    use pbps_model::ConstraintChange;
    use pbps_model::{Change, ChangeSet, PlannedChange};
    let mut db = TestDb::create("refsubset195").await;
    let login = format!("pbps_refsubset195_{}", std::process::id());
    let as_login = least_privilege_login(&mut db, &login, "pbpsLeastPrivilege!1").await;
    db.conn.execute(&format!(
        "EXEC(N'CREATE SCHEMA shared');
         CREATE TABLE shared.parent (code int NOT NULL PRIMARY KEY, alt int NOT NULL UNIQUE, label nvarchar(50));
         CREATE TABLE app.child (code int, alt int);
         INSERT shared.parent VALUES (1, 2, N'private');
         INSERT app.child VALUES (1, 2);
         GRANT SELECT, REFERENCES ON shared.parent(code, alt) TO [{login}];"
    )).await.unwrap();
    let target: pbps_model::ObjectName = "shared.parent".parse().unwrap();
    let referenced: pbps_db::doctor::ReferencedColumns = [(
        target.clone(),
        ["code".into(), "alt".into()].into_iter().collect(),
    )]
    .into_iter()
    .collect();
    let changes = ChangeSet {
        changes: ["code", "alt"]
            .into_iter()
            .map(|column| {
                PlannedChange::new(Change::Constraint(ConstraintChange::AddForeignKey {
                    table: "app.child".parse().unwrap(),
                    name: format!("fk_{column}").into(),
                    constraint: Box::new(ForeignKey {
                        columns: vec![column.into()],
                        references_table: target.clone(),
                        references_columns: vec![column.into()],
                        on_delete: ReferentialAction::NoAction,
                        on_update: ReferentialAction::NoAction,
                    }),
                }))
            })
            .collect(),
    };
    let mut lp = connect_live(&as_login).await.unwrap();
    let object_select = holds_at_object_scope(&mut lp, "shared.parent", "SELECT").await;
    let unrelated = lp.query("SELECT label FROM shared.parent").await;
    let ready = named_gaps(&referenced_permissions(&mut lp, &referenced).await);
    let probes = Mssql.fixture_preflight(&changes).probes;
    let mut counts = Vec::new();
    for probe in &probes {
        let rows = lp.query(&probe.sql).await.unwrap();
        counts.push(rows[0].try_get_at::<i32>(0).unwrap().unwrap());
    }
    apply(&mut lp, &changes).await;
    lp.execute("ALTER TABLE app.child DROP CONSTRAINT fk_code, fk_alt;")
        .await
        .unwrap();

    db.conn
        .execute(&format!(
            "REVOKE REFERENCES ON shared.parent(alt) FROM [{login}];"
        ))
        .await
        .unwrap();
    let missing_references = named_gaps(&referenced_permissions(&mut lp, &referenced).await);
    let alt_statement = &Mssql
        .fixture_emit(&changes.changes[1].change, Default::default())
        .unwrap()[0]
        .sql;
    let refused_key = lp.execute(alt_statement).await;
    db.conn.execute(&format!("GRANT REFERENCES ON shared.parent(alt) TO [{login}]; REVOKE SELECT ON shared.parent(alt) FROM [{login}];")).await.unwrap();
    let missing_select = named_gaps(&referenced_permissions(&mut lp, &referenced).await);
    let refused_probe = lp.query(&probes[1].sql).await;
    db.conn
        .execute(&format!("GRANT SELECT ON shared.parent(alt) TO [{login}];"))
        .await
        .unwrap();

    // A malformed target name returns NULL, unlike an ordinary absent name's 0.
    // The public permission request must fail closed for either answer.
    let invalid_column = "x".repeat(129);
    let rows = lp
        .query_with(
            "SELECT HAS_PERMS_BY_NAME('shared.parent', 'OBJECT', 'SELECT', @P1, 'COLUMN') AS held",
            &[pbps_db::Param::from(invalid_column.as_str())],
        )
        .await
        .unwrap();
    let invalid_answer = rows[0].try_get::<i32>("held").unwrap();
    let mut invalid = referenced.clone();
    invalid
        .get_mut(&target)
        .unwrap()
        .insert(invalid_column.into());
    let invalid_gaps = named_gaps(&referenced_permissions(&mut lp, &invalid).await);
    let mut unknown = referenced.clone();
    unknown
        .get_mut(&target)
        .unwrap()
        .insert("missing'; --".into());
    let unknown_gaps = named_gaps(&referenced_permissions(&mut lp, &unknown).await);
    let empty = reference_names(std::slice::from_ref(&target));
    let empty_gaps = named_gaps(&referenced_permissions(&mut lp, &empty).await);
    let absent = [(
        "shared.absent".parse().unwrap(),
        ["code".into()].into_iter().collect(),
    )]
    .into_iter()
    .collect();
    let absent_gaps = named_gaps(&referenced_permissions(&mut lp, &absent).await);
    let restored = named_gaps(&referenced_permissions(&mut lp, &referenced).await);

    // Client drop does not wait for the server to release the login. Drop the
    // database first to terminate its sessions, then use best-effort login cleanup
    // so a disconnect race cannot hide the permission assertions below.
    drop(lp);
    db.drop().await;
    drop_login(&login).await;
    assert!(!object_select);
    assert!(
        unrelated.is_err(),
        "the unrelated label must really be ungranted"
    );
    assert!(ready.is_empty(), "{ready:?}");
    assert_eq!(
        counts,
        [0, 0],
        "both emitted probes must run with only their named columns"
    );
    assert_eq!(
        missing_references,
        ["REFERENCES on OBJECT::[shared].[parent]"]
    );
    assert!(
        refused_key.is_err(),
        "a missing required REFERENCES grant must block the emitted key"
    );
    assert_eq!(missing_select, ["SELECT on OBJECT::[shared].[parent]"]);
    assert!(
        refused_probe.is_err(),
        "a missing required SELECT grant must block the emitted probe"
    );
    let both = [
        "REFERENCES on OBJECT::[shared].[parent]",
        "SELECT on OBJECT::[shared].[parent]",
    ];
    assert_eq!(
        unknown_gaps, both,
        "an unreadable named column cannot become a grant"
    );
    assert_eq!(
        invalid_answer, None,
        "the malformed column must really answer NULL"
    );
    assert_eq!(invalid_gaps, both, "NULL cannot become a grant");
    assert_eq!(empty_gaps, both, "an empty subset cannot prove readiness");
    assert_eq!(
        absent_gaps,
        [
            "REFERENCES on OBJECT::[shared].[absent]",
            "SELECT on OBJECT::[shared].[absent]"
        ]
    );
    assert!(restored.is_empty(), "{restored:?}");
}

/// The same grant, on a securable whose columns pbps does not declare: a
/// foreign-key target outside the managed schemas.
///
/// Both columns are explicitly referenced here. `SELECT` and `REFERENCES`
/// granted column by column cover that demand; one required column short
/// remains a gap.
#[tokio::test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
async fn every_explicitly_referenced_column_needs_its_grant() {
    let mut db = TestDb::create("doctorrefcol").await;
    let login = format!("pbps_refcol_{}", std::process::id());
    let password = "pbpsLeastPrivilege!1";
    let as_login = least_privilege_login(&mut db, &login, password).await;
    db.conn
        .execute(
            "EXEC(N'CREATE SCHEMA shared;'); \
             CREATE TABLE shared.parent (code varchar(20) NOT NULL PRIMARY KEY, \
             label nvarchar(50) NULL);",
        )
        .await
        .expect("create the referenced table");

    let referenced = [(
        "shared.parent".parse().unwrap(),
        ["code".into(), "label".into()].into_iter().collect(),
    )]
    .into_iter()
    .collect();

    // Every column of the parent, and nothing at object scope.
    db.conn
        .execute(&format!(
            "USE [{0}]; \
             GRANT SELECT, REFERENCES ON shared.parent(code) TO [{login}]; \
             GRANT SELECT, REFERENCES ON shared.parent(label) TO [{login}];",
            db.name
        ))
        .await
        .expect("grant column by column");
    let mut lp = connect_live(&as_login).await.expect("connect as the login");
    assert!(
        !holds_at_object_scope(&mut lp, "shared.parent", "SELECT").await,
        "the premise: a column-level grant answers 0 at object scope"
    );
    lp.execute("SELECT 1 FROM shared.parent;")
        .await
        .expect("the premise: the probe this permission is for really runs");
    let gaps = pbps_mssql::doctor::missing(&referenced_permissions(&mut lp, &referenced).await);
    assert!(gaps.is_empty(), "{gaps:?}");

    // One requested column short: the probe needs that column, so an absent
    // grant is a gap — and it is reported on the object, where the `GRANT`
    // goes.
    db.conn
        .execute(&format!(
            "USE [{0}]; REVOKE SELECT ON shared.parent(label) FROM [{login}];",
            db.name
        ))
        .await
        .expect("revoke one column");
    drop(lp);
    let mut lp = connect_live(&as_login).await.expect("reconnect");
    let held = referenced_permissions(&mut lp, &referenced).await;
    assert_eq!(
        named_gaps(&held),
        ["SELECT on OBJECT::[shared].[parent]"],
        "{held:?}"
    );

    drop(lp);
    drop_login(&login).await;
    db.drop().await;
}

/// `DENY` at a narrower securable beats an inherited `CONTROL`, and the
/// readiness check has to see it.
///
/// `missing` used to return early on `CONTROL` at the database. The reasoning
/// was that `CONTROL` implies everything below it — true of grants, and beside
/// the point, because the inputs are `HAS_PERMS_BY_NAME` answers that already
/// account for inheritance. So the shortcut bought nothing for an owner and
/// discarded the only answer that matters here.
///
/// Only a real server can settle it: whether `fn_my_permissions` still lists
/// `CONTROL` under a `DENY`, whether the scoped question answers 0, and whether
/// the DDL actually fails are three separate facts, and the shortcut was built
/// on the first one alone.
#[tokio::test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
async fn a_deny_beats_control_and_the_readiness_check_sees_it() {
    let mut db = TestDb::create("doctordeny").await;
    let login = format!("pbps_ctl_{}", std::process::id());
    // Not a secret: this login exists for the length of one test inside a
    // throwaway container, and it is dropped below.
    let password = "pbpsControl!1";

    db.conn
        .execute(&format!(
            "USE master;              IF SUSER_ID('{login}') IS NOT NULL DROP LOGIN [{login}];              CREATE LOGIN [{login}] WITH PASSWORD = '{password}', CHECK_POLICY = OFF;"
        ))
        .await
        .expect("create login");
    db.conn
        .execute(&format!("USE [{}];", db.name))
        .await
        .expect("use");
    db.conn
        .execute("CREATE SCHEMA [app];")
        .await
        .expect("create app schema");
    db.conn
        .execute(&format!(
            "CREATE USER [{login}] FOR LOGIN [{login}]; GRANT CONTROL TO [{login}];"
        ))
        .await
        .expect("grant control");

    let base = conn_str();
    let as_login = base
        .split(';')
        .filter(|p| {
            let k = p
                .split('=')
                .next()
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase();
            !matches!(
                k.as_str(),
                "user id" | "uid" | "password" | "pwd" | "database"
            )
        })
        .collect::<Vec<_>>()
        .join(";");
    let as_login = format!(
        "{as_login};User Id={login};Password={password};Database={}",
        db.name
    );

    // The premise: an owner is clean, and is clean *without* the shortcut —
    // its scoped answers come back full on their own.
    let mut lp = connect_live(&as_login).await.expect("connect as the login");
    let held = pbps_mssql::doctor::permissions(
        &mut lp,
        &[],
        &["app".to_owned()],
        &Default::default(),
        &pbps_mssql::doctor::GrantTargets::default(),
        &pbps_mssql::doctor::DataTables::new(),
        &Default::default(),
        &pbps_model::IdsFile::default(),
    )
    .await
    .expect("read permissions");
    assert!(
        held.database.contains("CONTROL"),
        "the test's premise is wrong if this login lacks CONTROL: {held:?}"
    );
    assert!(
        pbps_mssql::doctor::missing(&held).is_empty(),
        "an owner must not be reported as missing anything: {:?}",
        pbps_mssql::doctor::missing(&held)
    );

    db.conn
        .execute(&format!("DENY ALTER ON SCHEMA::app TO [{login}];"))
        .await
        .expect("deny");
    drop(lp);
    let mut lp = connect_live(&as_login).await.expect("reconnect");
    let held = pbps_mssql::doctor::permissions(
        &mut lp,
        &[],
        &["app".to_owned()],
        &Default::default(),
        &pbps_mssql::doctor::GrantTargets::default(),
        &pbps_mssql::doctor::DataTables::new(),
        &Default::default(),
        &pbps_model::IdsFile::default(),
    )
    .await
    .expect("read permissions");
    // All three facts, because the old shortcut was built on the first alone.
    assert!(
        held.database.contains("CONTROL"),
        "CONTROL is still listed under a DENY, which is the trap: {held:?}"
    );
    assert!(
        !held.schemas["app"].contains("ALTER"),
        "the scoped question has to see the DENY: {held:?}"
    );
    let denied = lp.execute("CREATE TABLE app.denied_probe (id int);").await;
    assert!(
        denied.is_err(),
        "the premise is wrong if the DDL succeeds under the DENY"
    );

    let gaps = pbps_mssql::doctor::missing(&held);
    assert!(
        gaps.iter()
            .any(|g| g.permission == "ALTER" && g.securable() == "SCHEMA::[app]"),
        "an account that cannot alter its managed schema must not pass readiness: {gaps:?}"
    );

    drop(lp);
    db.drop().await;
    drop_login(&login).await;
}

/// A lock table the caller may not read is not an absent one.
///
/// SQL Server's metadata-visibility rules hide an object from a principal with
/// no permission on it, so the `OBJECT_ID` guard this replaced answered "absent"
/// for a table that exists and holds a live lock — turning "not authorized to
/// look" into "no lock", which is the one direction this tool must never round
/// in. `HAS_PERMS_BY_NAME` does not separate them either: it answers 0 for both.
///
/// Only a real server settles which of those three questions can tell the cases
/// apart, which is why this test exists at all rather than a unit one.
#[tokio::test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
async fn a_lock_table_that_cannot_be_read_is_not_an_absent_one() {
    let mut db = TestDb::create("lockvisibility").await;
    let login = format!("pbps_viz_{}", std::process::id());
    // Not a secret: this login exists for the length of one test inside a
    // throwaway container, and it is dropped below.
    let password = "pbpsVisibility!1";

    db.conn
        .execute(&format!(
            "USE master; \
             IF SUSER_ID('{login}') IS NOT NULL DROP LOGIN [{login}]; \
             CREATE LOGIN [{login}] WITH PASSWORD = '{password}', CHECK_POLICY = OFF;"
        ))
        .await
        .expect("create login");
    db.conn
        .execute(&format!("USE [{}];", db.name))
        .await
        .expect("use");
    pbps_mssql::state::ensure_tables(&mut db.conn)
        .await
        .expect("create the ledger");
    pbps_mssql::state::lock(&mut db.conn, "the-invisible-holder")
        .await
        .expect("take the lock");
    // The state table is readable, the lock table is not. That is the shape a
    // half-granted deployment account really has, and `doctor` exists to catch
    // it — but only if the lock read reports rather than shrugs.
    db.conn
        .execute(&format!(
            "CREATE USER [{login}] FOR LOGIN [{login}]; \
             GRANT SELECT ON dbo.__pbps_state TO [{login}];"
        ))
        .await
        .expect("grant on the state table only");

    let base = conn_str();
    let as_login = base
        .split(';')
        .filter(|p| {
            let k = p
                .split('=')
                .next()
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase();
            !matches!(
                k.as_str(),
                "user id" | "uid" | "password" | "pwd" | "database"
            )
        })
        .collect::<Vec<_>>()
        .join(";");
    let as_login = format!(
        "{as_login};User Id={login};Password={password};Database={}",
        db.name
    );

    let mut lp = connect_live(&as_login).await.expect("connect as the login");
    // The premise, stated rather than assumed: the catalog really does hide the
    // table from this principal, so the old guard really would have said absent.
    let hidden = lp
        .query(
            "SELECT CASE WHEN OBJECT_ID(N'dbo.__pbps_lock', N'U') IS NULL THEN 0 ELSE 1 END \
             AS present;",
        )
        .await
        .expect("ask the catalog");
    let present: i32 = hidden[0].try_get("present").expect("present").unwrap_or(1);
    assert_eq!(present, 0, "the premise is wrong if the table is visible");

    let answer = pbps_mssql::state::lock_holder(&mut lp).await;
    assert!(
        answer.is_err(),
        "a lock that cannot be read must not be reported as absent: {answer:?}"
    );

    // And the other half, on the same connection: a table that genuinely is not
    // there still answers "no lock" rather than failing, which is what keeps a
    // first run quiet.
    db.conn
        .execute("DROP TABLE dbo.__pbps_lock;")
        .await
        .expect("drop the lock table");
    drop(lp);
    let mut lp = connect_live(&as_login).await.expect("reconnect");
    assert!(
        pbps_mssql::state::lock_holder(&mut lp)
            .await
            .expect("an absent lock table is not an error")
            .is_none()
    );

    drop(lp);
    db.drop().await;
    drop_login(&login).await;
}

/// The ledger table has the same metadata-visibility fault the lock table had.
///
/// `is_initialized` asked `OBJECT_ID(N'dbo.__pbps_state', N'U') IS NULL`, and a
/// principal with no permission on an existing ledger gets NULL from it — the
/// answer an absent table gives. Every caller then reported the environment as
/// never initialized: `doctor` said `uninitialized`, `explain` offered
/// `bootstrap`, and `state list` printed an empty history for a database with
/// years of it. Measured on this server, `HAS_PERMS_BY_NAME` answers 0 for both
/// cases as well; only attempting the statement separates them, 208 from 229.
///
/// Live for the same reason as its sibling above: what the catalog hides and
/// what the statement returns is a question only a real server answers.
#[tokio::test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
async fn a_ledger_that_cannot_be_read_is_not_an_uninitialized_one() {
    let mut db = TestDb::create("statevisibility").await;
    let login = format!("pbps_sviz_{}", std::process::id());
    // Not a secret: this login exists for the length of one test inside a
    // throwaway container, and it is dropped below.
    let password = "pbpsStateVisibility!1";

    db.conn
        .execute(&format!(
            "USE master; \
             IF SUSER_ID('{login}') IS NOT NULL DROP LOGIN [{login}]; \
             CREATE LOGIN [{login}] WITH PASSWORD = '{password}', CHECK_POLICY = OFF;"
        ))
        .await
        .expect("create login");
    db.conn
        .execute(&format!("USE [{}];", db.name))
        .await
        .expect("use");
    pbps_mssql::state::ensure_tables(&mut db.conn)
        .await
        .expect("create the ledger");
    // The user exists and may connect; nothing is granted on `__pbps_state`.
    db.conn
        .execute(&format!("CREATE USER [{login}] FOR LOGIN [{login}];"))
        .await
        .expect("create the user");

    let base = conn_str();
    let base_no_credentials = base
        .split(';')
        .filter(|p| {
            let k = p
                .split('=')
                .next()
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase();
            !matches!(
                k.as_str(),
                "user id" | "uid" | "password" | "pwd" | "database"
            )
        })
        .collect::<Vec<_>>()
        .join(";");
    let as_login = format!(
        "{base_no_credentials};User Id={login};Password={password};Database={}",
        db.name
    );

    let mut lp = connect_live(&as_login).await.expect("connect as the login");
    // The premise, stated rather than assumed: the catalog really does hide the
    // ledger from this principal, so the old guard really would have said absent.
    let hidden = lp
        .query(
            "SELECT CASE WHEN OBJECT_ID(N'dbo.__pbps_state', N'U') IS NULL THEN 0 ELSE 1 END \
             AS present;",
        )
        .await
        .expect("ask the catalog");
    let present: i32 = hidden[0].try_get("present").expect("present").unwrap_or(1);
    assert_eq!(present, 0, "the premise is wrong if the table is visible");

    let answer = pbps_mssql::state::is_initialized(&mut lp).await;
    assert!(
        answer.is_err(),
        "a ledger that cannot be read must not be reported as absent: {answer:?}"
    );
    // And the readers built on it report rather than shrug.
    assert!(
        matches!(
            pbps_mssql::state::timeline(&mut lp, 10).await,
            Err(pbps_db::LedgerError::Db(_))
        ),
        "the timeline of an unreadable ledger is an error, not an empty list"
    );

    // The other half, on a database that genuinely has no ledger: still
    // `false`, which is what keeps a first run quiet.
    let mut fresh = TestDb::create("statevisibilitynone").await;
    fresh
        .conn
        .execute(&format!(
            "CREATE USER [{login}] FOR LOGIN [{login}]; GRANT CONTROL TO [{login}];"
        ))
        .await
        .expect("create the user");
    let as_login_fresh = format!(
        "{base_no_credentials};User Id={login};Password={password};Database={}",
        fresh.name
    );
    let mut none = connect_live(&as_login_fresh).await.expect("connect");
    assert!(
        !pbps_mssql::state::is_initialized(&mut none)
            .await
            .expect("an absent ledger is not an error"),
        "an absent ledger is absent"
    );

    drop(lp);
    drop(none);
    fresh.drop().await;
    db.drop().await;
    drop_login(&login).await;
}

/// A foreign key into a schema the project does not manage.
///
/// `validate` accepts one whose target is undeclared — the target is somebody
/// else's table — but the emitter still writes `REFERENCES [shared].[parent]`,
/// which SQL Server authorizes on *that* table, and the pre-flight probe for
/// the change reads it. Neither is covered by any question about the managed
/// schemas, so a login could pass `doctor` and fail during `apply`.
///
/// Live because the whole question is what a real server authorizes: only it
/// can say that `ALTER` on `app` does not carry `REFERENCES` on `shared.parent`.
#[tokio::test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
async fn a_foreign_key_into_an_unmanaged_schema_needs_permission_on_its_target() {
    let mut db = TestDb::create("fkacross").await;
    let login = format!("pbps_fk_{}", std::process::id());
    // Not a secret: this login exists for the length of one test inside a
    // throwaway container, and it is dropped below.
    let password = "pbpsForeignKey!1";

    db.conn
        .execute(&format!(
            "USE master; \
             IF SUSER_ID('{login}') IS NOT NULL DROP LOGIN [{login}]; \
             CREATE LOGIN [{login}] WITH PASSWORD = '{password}', CHECK_POLICY = OFF;"
        ))
        .await
        .expect("create login");
    db.conn
        .execute(&format!("USE [{}];", db.name))
        .await
        .expect("use");
    // `CREATE SCHEMA` must be the first statement in its batch, so one each.
    db.conn.execute("CREATE SCHEMA [app];").await.expect("app");
    db.conn
        .execute("CREATE SCHEMA [shared];")
        .await
        .expect("shared");
    db.conn
        .execute(
            "CREATE TABLE shared.parent (id bigint NOT NULL CONSTRAINT pk_parent PRIMARY KEY);",
        )
        .await
        .expect("the unmanaged parent table");
    // Everything a project managing `app` needs, and nothing at all on
    // `shared` — the shape a DBA produces when told "grant them their schema".
    db.conn
        .execute(&format!(
            "CREATE USER [{login}] FOR LOGIN [{login}]; \
             GRANT VIEW DEFINITION, SELECT, INSERT, DELETE, ALTER, REFERENCES \
             ON SCHEMA::app TO [{login}]; \
             GRANT VIEW DEFINITION, SELECT, INSERT, DELETE, ALTER, REFERENCES \
             ON SCHEMA::dbo TO [{login}]; \
             GRANT CREATE TABLE, CREATE VIEW, CREATE PROCEDURE, CREATE FUNCTION TO [{login}]; \
             GRANT SELECT ON sys.sql_expression_dependencies TO [{login}];"
        ))
        .await
        .expect("grant");

    let base = conn_str();
    let as_login = base
        .split(';')
        .filter(|p| {
            let k = p
                .split('=')
                .next()
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase();
            !matches!(
                k.as_str(),
                "user id" | "uid" | "password" | "pwd" | "database"
            )
        })
        .collect::<Vec<_>>()
        .join(";");
    let as_login = format!(
        "{as_login};User Id={login};Password={password};Database={}",
        db.name
    );

    let mut lp = connect_live(&as_login).await.expect("connect as the login");
    // The premise: with no foreign key out of `app`, this login is ready. If it
    // were not, the assertion below would pass for the wrong reason.
    let held = pbps_mssql::doctor::permissions(
        &mut lp,
        &[],
        &["app".to_owned()],
        &Default::default(),
        &pbps_mssql::doctor::GrantTargets::default(),
        &pbps_mssql::doctor::DataTables::new(),
        &Default::default(),
        &pbps_model::IdsFile::default(),
    )
    .await
    .expect("read permissions");
    assert!(
        pbps_mssql::doctor::missing(&held).is_empty(),
        "the premise is wrong if this login is short of something else: {:?}",
        pbps_mssql::doctor::missing(&held)
    );

    // And with one, the target it points at is asked about.
    let held = pbps_mssql::doctor::permissions(
        &mut lp,
        &[],
        &["app".to_owned()],
        &reference_names(&["shared.parent".parse().unwrap()]),
        &pbps_mssql::doctor::GrantTargets::default(),
        &pbps_mssql::doctor::DataTables::new(),
        &Default::default(),
        &pbps_model::IdsFile::default(),
    )
    .await
    .expect("read permissions");
    let gaps = pbps_mssql::doctor::missing(&held);
    for permission in ["REFERENCES", "SELECT"] {
        assert!(
            gaps.iter()
                .any(|g| g.permission == permission && g.securable() == "OBJECT::[shared].[parent]"),
            "{permission} on the referenced table was not reported: {gaps:?}"
        );
    }

    // Granted on the object alone — the narrowest thing a DBA can do — and the
    // report goes quiet. A schema-scoped question could not see this grant.
    db.conn
        .execute(&format!(
            "GRANT REFERENCES, SELECT ON OBJECT::shared.parent TO [{login}];"
        ))
        .await
        .expect("grant on the object");
    drop(lp);
    let mut lp = connect_live(&as_login).await.expect("reconnect");
    let held = pbps_mssql::doctor::permissions(
        &mut lp,
        &[],
        &["app".to_owned()],
        &reference_names(&["shared.parent".parse().unwrap()]),
        &pbps_mssql::doctor::GrantTargets::default(),
        &pbps_mssql::doctor::DataTables::new(),
        &Default::default(),
        &pbps_model::IdsFile::default(),
    )
    .await
    .expect("read permissions");
    assert!(
        pbps_mssql::doctor::missing(&held).is_empty(),
        "an object-scoped grant on the target must satisfy it: {:?}",
        pbps_mssql::doctor::missing(&held)
    );

    drop(lp);
    db.drop().await;
    drop_login(&login).await;
}

/// ADR-0004 against the engine: the DML the emitter writes, in the order the
/// differ sorts it, on a real table. Three things only a live server can say:
/// that `SET IDENTITY_INSERT` around an insert pins an `IDENTITY` key and
/// leaves the switch off for the next table; that `SET ... = DEFAULT` makes
/// the engine evaluate the column's default; and that a parent row deleted
/// *after* the child row moved away from it is an order the foreign key
/// accepts — the shape that, the other way round, `ON DELETE CASCADE` would
/// have swallowed silently.
#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn reference_data_reaches_the_engine_in_an_order_it_accepts() {
    use pbps_model::{DataMode, Row, RowKey, TableData, Value};

    fn rows(rows: &[(&str, &[(&str, Value)])]) -> std::collections::BTreeMap<RowKey, Row> {
        rows.iter()
            .map(|(k, cells)| {
                (
                    RowKey::from(*k),
                    cells
                        .iter()
                        .map(|(c, v)| ((*c).into(), v.clone()))
                        .collect::<Row>(),
                )
            })
            .collect()
    }
    let text = |s: &str| Value::Text(s.to_owned());

    // `status`: a varchar key, and a NOT NULL label with a default.
    let mut status = Table::default();
    status
        .columns
        .insert("code".into(), Column::new(ty("varchar(20)")).not_null());
    let mut label = Column::new(ty("nvarchar(50)")).not_null();
    label.value_source = pbps_model::ValueSource::Default("'Unlabelled'".to_owned());
    status.columns.insert("label".into(), label);
    status.primary_key = Some(PrimaryKey {
        name: None,
        columns: vec!["code".into()],
        storage_parameters: Default::default(),
        filegroup: None,
    });
    status.data = Some(TableData {
        mode: DataMode::Exact,
        rows: rows(&[
            ("new", &[("label", text("New"))]),
            ("old", &[("label", text("Old"))]),
        ]),
    });

    // `kind`: an IDENTITY key, and a foreign key to `status`.
    let mut kind = Table::default();
    let mut id = Column::new(ty("int")).not_null();
    id.value_source = pbps_model::ValueSource::Identity(pbps_model::Identity {
        seed: 1,
        increment: 1,
        options: Default::default(),
    });
    kind.columns.insert("id".into(), id);
    kind.columns.insert(
        "status_code".into(),
        Column::new(ty("varchar(20)")).not_null(),
    );
    kind.primary_key = Some(PrimaryKey {
        name: None,
        columns: vec!["id".into()],
        storage_parameters: Default::default(),
        filegroup: None,
    });
    kind.foreign_keys.insert(
        "fk_kind_status".into(),
        pbps_model::ForeignKey {
            columns: vec!["status_code".into()],
            references_table: TableName::new("dbo", "status"),
            references_columns: vec!["code".into()],
            on_delete: Default::default(),
            on_update: Default::default(),
        },
    );
    // Key 7, not 1: the first identity value the engine would hand out is 1,
    // so a pinned 1 proves nothing.
    kind.data = Some(TableData {
        mode: DataMode::Exact,
        rows: rows(&[("7", &[("status_code", text("old"))])]),
    });

    let mut declared = Schema::default();
    declared
        .tables
        .insert(TableName::new("dbo", "status"), status);
    declared.tables.insert(TableName::new("dbo", "kind"), kind);
    let ids = mint_ids(&declared, &IdsFile::default(), &[]);

    let mut db = TestDb::create("refdata").await;
    apply(
        &mut db.conn,
        &plan(&Schema::default(), &IdsFile::default(), &declared, &ids),
    )
    .await;

    async fn count(conn: &mut Conn, sql: &str) -> i32 {
        let rows = conn
            .query(sql)
            .await
            .unwrap_or_else(|e| panic!("the engine rejected:\n{sql}\n{e}"));
        rows[0].try_get_at(0).unwrap().unwrap()
    }

    assert_eq!(
        count(&mut db.conn, "SELECT COUNT(*) FROM dbo.status;").await,
        2
    );
    assert_eq!(
        count(
            &mut db.conn,
            "SELECT COUNT(*) FROM dbo.kind WHERE id = 7 AND status_code = 'old';"
        )
        .await,
        1,
        "the IDENTITY key must be pinned to the declared value"
    );

    // The second revision: `old` leaves `status`, `new` stops writing its
    // label (so it takes the default), kind 7 moves to `new`, and kind 9
    // arrives. The delete of `old` is only acceptable after kind 7 has moved.
    let mut next = declared.clone();
    next.tables
        .get_mut(&TableName::new("dbo", "status"))
        .unwrap()
        .data = Some(TableData {
        mode: DataMode::Exact,
        rows: rows(&[("new", &[])]),
    });
    next.tables
        .get_mut(&TableName::new("dbo", "kind"))
        .unwrap()
        .data = Some(TableData {
        mode: DataMode::Exact,
        rows: rows(&[
            ("7", &[("status_code", text("new"))]),
            ("9", &[("status_code", text("new"))]),
        ]),
    });
    let next_ids = mint_ids(&next, &ids, &[]);
    let second = plan(&declared, &ids, &next, &next_ids);

    // The plan holds each row to what it recorded (DECISIONS 122): `new`
    // was `New` when the plan was made, and a hand edit in between — the
    // checksum pins the state only up to the moment `apply` reads it — is
    // met by the statement, which names the row and rolls the plan back.
    // A change of case alone is a change, as it is to the drift check.
    for edited in ["Fresh", "NEW"] {
        db.conn
            .execute(&format!(
                "UPDATE dbo.status SET label = N'{edited}' WHERE code = 'new';"
            ))
            .await
            .expect("a hand edit after the plan");
        let err = try_apply(&mut db.conn, &second)
            .await
            .expect_err("the row is not as the plan recorded it");
        assert!(
            err.contains("dbo.status row `new` is not as the plan recorded it"),
            "{err}"
        );
        assert_eq!(
            count(
                &mut db.conn,
                "SELECT COUNT(*) FROM dbo.status WHERE code = 'old';"
            )
            .await,
            1,
            "nothing of the plan stays after the refusal"
        );
    }
    // A row deleted in between, the same way: a `DELETE` is held to the
    // row's existence.
    db.conn
        .execute("UPDATE dbo.status SET label = N'New' WHERE code = 'new';")
        .await
        .expect("the edit undone");
    let ghost = pbps_model::ChangeSet {
        changes: vec![pbps_model::PlannedChange::new(pbps_model::Change::Row(
            pbps_model::RowChange::DeleteRow {
                table: TableName::new("dbo", "status"),
                key_column: "code".into(),
                key: RowKey::from("ghost"),
                cause: pbps_model::change::DeleteCause::Undeclared,
                dropped: Default::default(),
                row: std::collections::BTreeMap::new(),
                types: std::collections::BTreeMap::new(),
                after_types: Default::default(),
                key_type: None,
            },
        ))],
    };
    let err = try_apply(&mut db.conn, &ghost)
        .await
        .expect_err("a row already gone is a baseline the plan was not reviewed against");
    assert!(
        err.contains("dbo.status row `ghost` is not as the plan recorded it"),
        "{err}"
    );
    // As recorded, the plan goes through.
    try_apply(&mut db.conn, &second)
        .await
        .expect("the rows are as the plan recorded them");

    assert_eq!(
        count(
            &mut db.conn,
            "SELECT COUNT(*) FROM dbo.status WHERE code = 'new' AND label = N'Unlabelled';"
        )
        .await,
        1,
        "`= DEFAULT` must make the engine evaluate the column's default"
    );
    assert_eq!(
        count(&mut db.conn, "SELECT COUNT(*) FROM dbo.status;").await,
        1,
        "`old` must be gone"
    );
    assert_eq!(
        count(
            &mut db.conn,
            "SELECT COUNT(*) FROM dbo.kind WHERE status_code = 'new' AND id IN (7, 9);"
        )
        .await,
        2
    );
    // And the switch is off again: an ordinary insert must let the engine
    // assign the key, which it cannot while IDENTITY_INSERT is on.
    db.conn
        .execute("INSERT INTO dbo.kind (status_code) VALUES ('new');")
        .await
        .expect("IDENTITY_INSERT must be off after the plan");

    db.drop().await;
}

/// The connected half of ADR-0004 against the engine: the rows a plan wrote
/// come back in the canonical form the declaration used, a hand edit and a
/// rogue row are seen, an `ensure` read stays inside its keys, and the
/// pre-delete probe counts what the catalog says still points at the row —
/// through dynamic SQL only a real server can validate.
#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn declared_rows_read_back_as_declared_and_hand_edits_are_seen() {
    use pbps_model::{DataMode, Row, RowKey, RowScope, TableData, Value};

    fn rows(rows: &[(&str, &[(&str, Value)])]) -> std::collections::BTreeMap<RowKey, Row> {
        rows.iter()
            .map(|(k, cells)| {
                (
                    RowKey::from(*k),
                    cells
                        .iter()
                        .map(|(c, v)| ((*c).into(), v.clone()))
                        .collect::<Row>(),
                )
            })
            .collect()
    }
    let text = |s: &str| Value::Text(s.to_owned());

    // `status`: a varchar key, a NOT NULL label with a default, an int that
    // may be NULL, and a `decimal` the declaration has to spell as the engine
    // does.
    let mut status = Table::default();
    status
        .columns
        .insert("code".into(), Column::new(ty("varchar(20)")).not_null());
    let mut label = Column::new(ty("nvarchar(50)")).not_null();
    label.value_source = pbps_model::ValueSource::Default("'Unlabelled'".to_owned());
    status.columns.insert("label".into(), label);
    status.columns.insert("rank".into(), Column::new(ty("int")));
    status
        .columns
        .insert("pct".into(), Column::new(ty("decimal(5,2)")));
    // Named, so the whole table compares equal below: the engine invents a
    // name for an unnamed key and the read-back reports it.
    status.primary_key = Some(PrimaryKey {
        name: Some("pk_status".into()),
        columns: vec!["code".into()],
        storage_parameters: Default::default(),
        filegroup: None,
    });
    status.data = Some(TableData {
        mode: DataMode::Exact,
        rows: rows(&[
            (
                "new",
                &[
                    ("label", text("New")),
                    ("rank", Value::Int(1)),
                    ("pct", text("1.50")),
                ],
            ),
            // Everything defaulted or NULL: the canonical read-back is `{}`.
            ("old", &[]),
        ]),
    });

    // `kind`: an IDENTITY key, a foreign key to `status`, under `ensure`.
    let mut kind = Table::default();
    let mut id = Column::new(ty("int")).not_null();
    id.value_source = pbps_model::ValueSource::Identity(Identity {
        seed: 1,
        increment: 1,
        options: Default::default(),
    });
    kind.columns.insert("id".into(), id);
    kind.columns.insert(
        "status_code".into(),
        Column::new(ty("varchar(20)")).not_null(),
    );
    kind.primary_key = Some(PrimaryKey {
        name: None,
        columns: vec!["id".into()],
        storage_parameters: Default::default(),
        filegroup: None,
    });
    kind.foreign_keys.insert(
        "fk_kind_status".into(),
        ForeignKey {
            columns: vec!["status_code".into()],
            references_table: TableName::new("dbo", "status"),
            references_columns: vec!["code".into()],
            on_delete: Default::default(),
            on_update: Default::default(),
        },
    );
    kind.data = Some(TableData {
        mode: DataMode::Ensure,
        rows: rows(&[("7", &[("status_code", text("old"))])]),
    });

    let mut declared = Schema::default();
    declared
        .tables
        .insert(TableName::new("dbo", "status"), status);
    declared.tables.insert(TableName::new("dbo", "kind"), kind);
    let ids = mint_ids(&declared, &IdsFile::default(), &[]);

    let mut db = TestDb::create("readback").await;
    apply(
        &mut db.conn,
        &plan(&Schema::default(), &IdsFile::default(), &declared, &ids),
    )
    .await;

    let scopes = declared.data_scopes();
    let read: std::collections::BTreeMap<TableName, RowScope> = scopes
        .iter()
        .map(|(n, s)| (n.clone(), s.rows_to_read()))
        .collect();
    let live = pbps_mssql::catalog::introspect(&mut db.conn)
        .await
        .expect("introspect")
        .schema;
    let observed = pbps_mssql::catalog::read_rows(&mut db.conn, &live, &read)
        .await
        .expect("read rows");
    let live = live
        .with_observed_rows(&observed, &scopes, &declared)
        .unwrap();

    // What was declared is what comes back — `1.50` as the engine spells a
    // decimal(5,2), the defaulted label omitted, the NULLs omitted.
    assert_eq!(
        live.tables[&TableName::new("dbo", "status")].data,
        declared.tables[&TableName::new("dbo", "status")].data
    );
    assert_eq!(
        live.tables[&TableName::new("dbo", "kind")].data,
        declared.tables[&TableName::new("dbo", "kind")].data
    );
    // The whole thing: the rows make no difference to the schema equality
    // that the drift check is built on.
    assert_eq!(
        live.tables[&TableName::new("dbo", "status")],
        normalized(&declared).tables[&TableName::new("dbo", "status")]
    );

    // Hand edits: a changed label, a NULL where the default was, a rogue row
    // in the `exact` table, and an application row in the `ensure` table.
    db.conn
        .execute(
            "UPDATE dbo.status SET label = N'Ancient', rank = 9 WHERE code = 'old';\n\
             INSERT INTO dbo.status (code) VALUES ('rogue');\n\
             INSERT INTO dbo.kind (status_code) VALUES ('new');",
        )
        .await
        .expect("hand edits");
    let again = pbps_mssql::catalog::introspect(&mut db.conn)
        .await
        .expect("introspect")
        .schema;
    let observed = pbps_mssql::catalog::read_rows(&mut db.conn, &again, &read)
        .await
        .expect("read rows");
    let again = again
        .with_observed_rows(&observed, &scopes, &declared)
        .unwrap();

    let status_rows = &again.tables[&TableName::new("dbo", "status")]
        .data
        .as_ref()
        .unwrap()
        .rows;
    assert_eq!(
        status_rows[&RowKey::from("old")],
        [
            ("label".into(), text("Ancient")),
            ("rank".into(), Value::Int(9))
        ]
        .into_iter()
        .collect::<Row>()
    );
    assert!(status_rows.contains_key(&RowKey::from("rogue")));
    // `ensure` reads its keys and nothing else: the application's own row is
    // invisible, exactly as the mode promises.
    let kind_rows = &again.tables[&TableName::new("dbo", "kind")]
        .data
        .as_ref()
        .unwrap()
        .rows;
    assert_eq!(kind_rows.len(), 1, "{kind_rows:?}");

    // As drift: the differ phrases the hand edits as changes from the recorded
    // state to the live one.
    let drift = pbps_diff::diff_partial(
        pbps_diff::Side {
            schema: &live,
            ids: &ids,
        },
        pbps_diff::Side {
            schema: &again,
            ids: &pbps_diff::observed_ids(&again, &ids),
        },
        &Mssql,
        &pbps_model::Hints::default(),
    );
    assert!(drift.errors.is_empty(), "{:?}", drift.errors);
    let described: Vec<String> = drift
        .changes
        .changes
        .iter()
        .map(|p| format!("{:?}", p.change))
        .collect();
    assert!(
        described
            .iter()
            .any(|d| d.starts_with("UpdateRow") && d.contains("old")),
        "{described:?}"
    );
    assert!(
        described
            .iter()
            .any(|d| d.starts_with("InsertRow") && d.contains("rogue")),
        "{described:?}"
    );
    assert_eq!(drift.changes.changes.len(), 2, "{described:?}");

    // The pre-delete probe, against the catalog: kind 7 points at `old`, so
    // deleting `old` is refused with a count of one — and a plan that moves
    // kind 7 first is not.
    let probe_for = |cs: &pbps_model::ChangeSet| {
        Mssql
            .fixture_preflight(cs)
            .probes
            .into_iter()
            .find(|p| p.description.contains("row `old`"))
            .expect("the delete carries a probe")
    };
    let delete =
        pbps_model::PlannedChange::new(pbps_model::Change::Row(pbps_model::RowChange::DeleteRow {
            table: TableName::new("dbo", "status"),
            key_column: "code".into(),
            key: RowKey::from("old"),
            cause: pbps_model::change::DeleteCause::Undeclared,
            dropped: Default::default(),
            row: std::collections::BTreeMap::new(),
            types: std::collections::BTreeMap::new(),
            after_types: Default::default(),
            key_type: None,
        }));
    let alone = pbps_model::ChangeSet {
        changes: vec![delete.clone()],
    };
    let probe = probe_for(&alone);
    let n: i32 = db
        .conn
        .query(&probe.sql)
        .await
        .unwrap_or_else(|e| panic!("the engine rejected the probe:\n{}\n{e}", probe.sql))[0]
        .try_get_at(0)
        .unwrap()
        .unwrap();
    assert_eq!(n, 1, "kind 7 still points at `old`");

    // A foreign key this plan takes away first is not a reason to refuse the
    // delete: `DropForeignKey` and `DropTable` both sort before `DeleteRow`,
    // so by the time the delete runs the constraint is gone and the child
    // row references nothing (DECISIONS 128).
    for (removal, why) in [
        (
            pbps_model::Change::Constraint(pbps_model::ConstraintChange::DropForeignKey {
                table: TableName::new("dbo", "kind"),
                name: "fk_kind_status".into(),
            }),
            "the constraint this plan drops first counts nothing",
        ),
        (
            pbps_model::Change::Table(pbps_model::TableChange::DropTable {
                uid: "t_bbbbbb".parse().unwrap(),
                name: TableName::new("dbo", "kind"),
                detach_from: None,
            }),
            "nor does a key held by a table this plan drops first",
        ),
    ] {
        let cs = pbps_model::ChangeSet {
            changes: vec![pbps_model::PlannedChange::new(removal), delete.clone()],
        };
        let probe = probe_for(&cs);
        let n: i32 = db
            .conn
            .query(&probe.sql)
            .await
            .unwrap_or_else(|e| panic!("the engine rejected the probe:\n{}\n{e}", probe.sql))[0]
            .try_get_at(0)
            .unwrap()
            .unwrap();
        assert_eq!(n, 0, "{why}");
    }
    // A different constraint of the same name on another table leaves this
    // one counted: the exclusion names the table too.
    let elsewhere = pbps_model::ChangeSet {
        changes: vec![
            pbps_model::PlannedChange::new(pbps_model::Change::Constraint(
                pbps_model::ConstraintChange::DropForeignKey {
                    table: TableName::new("other", "kind"),
                    name: "fk_kind_status".into(),
                },
            )),
            delete.clone(),
        ],
    };
    let probe = probe_for(&elsewhere);
    let n: i32 = db
        .conn
        .query(&probe.sql)
        .await
        .unwrap_or_else(|e| panic!("the engine rejected the probe:\n{}\n{e}", probe.sql))[0]
        .try_get_at(0)
        .unwrap()
        .unwrap();
    assert_eq!(
        n, 1,
        "another table's constraint of the same name is not this one"
    );

    let moved = pbps_model::ChangeSet {
        changes: vec![
            pbps_model::PlannedChange::new(pbps_model::Change::Row(
                pbps_model::RowChange::UpdateRow {
                    unchanged: Default::default(),
                    types: Default::default(),
                    after_types: Default::default(),
                    table: TableName::new("dbo", "kind"),
                    key_column: "id".into(),
                    key: RowKey::from("7"),
                    columns: [(
                        "status_code".into(),
                        (
                            pbps_model::Cell::Value(text("old")),
                            pbps_model::Cell::Value(text("new")),
                        ),
                    )]
                    .into_iter()
                    .collect(),
                    key_type: None,
                },
            )),
            delete,
        ],
    };
    let probe = probe_for(&moved);
    let n: i32 = db
        .conn
        .query(&probe.sql)
        .await
        .unwrap_or_else(|e| panic!("the engine rejected the probe:\n{}\n{e}", probe.sql))[0]
        .try_get_at(0)
        .unwrap()
        .unwrap();
    assert_eq!(n, 0, "a row the plan moves is not counted");

    // An update that sets the referencing column to the *same* key under
    // another spelling — `OLD` for `old`, one key to a case-insensitive
    // collation — moves nothing, and the engine, not this crate, is the one
    // that knows. Counted.
    let same_key = pbps_model::ChangeSet {
        changes: vec![
            pbps_model::PlannedChange::new(pbps_model::Change::Row(
                pbps_model::RowChange::UpdateRow {
                    unchanged: Default::default(),
                    types: Default::default(),
                    after_types: Default::default(),
                    table: TableName::new("dbo", "kind"),
                    key_column: "id".into(),
                    key: RowKey::from("7"),
                    columns: [(
                        "status_code".into(),
                        (
                            pbps_model::Cell::Value(text("old")),
                            pbps_model::Cell::Value(text("OLD")),
                        ),
                    )]
                    .into_iter()
                    .collect(),
                    key_type: None,
                },
            )),
            moved.changes[1].clone(),
        ],
    };
    let probe = probe_for(&same_key);
    let n: i32 = db
        .conn
        .query(&probe.sql)
        .await
        .unwrap_or_else(|e| panic!("the engine rejected the probe:\n{}\n{e}", probe.sql))[0]
        .try_get_at(0)
        .unwrap()
        .unwrap();
    assert_eq!(
        n, 1,
        "`OLD` is `old` to the engine: the row still points at it"
    );

    // An update that sets some other column of kind 7 leaves it pointing at
    // `old`: still counted. The first cut excluded every updated row, and
    // under ON DELETE CASCADE that was a silent delete.
    db.conn
        .execute("ALTER TABLE dbo.kind ADD note nvarchar(10) NULL;")
        .await
        .expect("a column the update can set");
    let elsewhere = pbps_model::ChangeSet {
        changes: vec![
            pbps_model::PlannedChange::new(pbps_model::Change::Row(
                pbps_model::RowChange::UpdateRow {
                    unchanged: Default::default(),
                    types: Default::default(),
                    after_types: Default::default(),
                    table: TableName::new("dbo", "kind"),
                    key_column: "id".into(),
                    key: RowKey::from("7"),
                    columns: [(
                        "note".into(),
                        (
                            pbps_model::Cell::Value(Value::Null),
                            pbps_model::Cell::Value(text("x")),
                        ),
                    )]
                    .into_iter()
                    .collect(),
                    key_type: None,
                },
            )),
            moved.changes[1].clone(),
        ],
    };
    let probe = probe_for(&elsewhere);
    let n: i32 = db
        .conn
        .query(&probe.sql)
        .await
        .unwrap_or_else(|e| panic!("the engine rejected the probe:\n{}\n{e}", probe.sql))[0]
        .try_get_at(0)
        .unwrap()
        .unwrap();
    assert_eq!(n, 1, "a row updated elsewhere still points at `old`");

    // Rows this plan puts *onto* `old`. The count is of what is stored, and
    // inserts and updates both run before the deletes, so neither is visible
    // to a probe that only looks at the table: with ON DELETE CASCADE the
    // engine would take the new row straight back out, the apply would
    // succeed, and the next plan would propose it all over again.
    let insert_onto = |code: &str| pbps_model::ChangeSet {
        changes: vec![
            moved.changes[0].clone(),
            pbps_model::PlannedChange::new(pbps_model::Change::Row(
                pbps_model::RowChange::InsertRow {
                    table: TableName::new("dbo", "kind"),
                    key_column: "id".into(),
                    identity_key: true,
                    key: RowKey::from("9"),
                    defaults: Default::default(),
                    types: Default::default(),
                    row: [("status_code".into(), text(code))]
                        .into_iter()
                        .collect::<Row>(),
                },
            )),
            moved.changes[1].clone(),
        ],
    };
    // The same insert with the column left to its default: the plan carries
    // the default, and the engine compares it like any spelled value
    // (DECISIONS 117).
    let insert_defaulted = |default: &str| pbps_model::ChangeSet {
        changes: vec![
            moved.changes[0].clone(),
            pbps_model::PlannedChange::new(pbps_model::Change::Row(
                pbps_model::RowChange::InsertRow {
                    table: TableName::new("dbo", "kind"),
                    key_column: "id".into(),
                    identity_key: true,
                    key: RowKey::from("9"),
                    defaults: [("status_code".into(), default.to_owned())]
                        .into_iter()
                        .collect(),
                    types: Default::default(),
                    row: Row::default(),
                },
            )),
            moved.changes[1].clone(),
        ],
    };
    for (cs, want, why) in [
        (
            insert_onto("old"),
            1,
            "an inserted child pointing at `old` is counted, though it is not there yet",
        ),
        (
            insert_defaulted("('old')"),
            1,
            "a child left to a default of `old` lands on the row being deleted",
        ),
        (
            insert_defaulted("(N'OLD')"),
            1,
            "the engine reads the default, spelling and all",
        ),
        (
            insert_defaulted("('new')"),
            0,
            "a default naming another parent blocks nothing",
        ),
        // The engine decides which spellings are one key here too.
        (
            insert_onto("OLD"),
            1,
            "`OLD` is `old` to the engine: the insert lands on the row being deleted",
        ),
        (
            insert_onto("new"),
            0,
            "an insert onto another parent blocks nothing",
        ),
    ] {
        let probe = probe_for(&cs);
        let n: i32 = db
            .conn
            .query(&probe.sql)
            .await
            .unwrap_or_else(|e| panic!("the engine rejected the probe:\n{}\n{e}", probe.sql))[0]
            .try_get_at(0)
            .unwrap()
            .unwrap();
        assert_eq!(n, want, "{why}");
    }

    // A default the probe cannot evaluate — not a literal, though it may
    // well be the deleted key — was treated as no arrival, and the cascade
    // took the child. Refused now where the catalog says a foreign key to
    // the table spans the column, by a second probe (DECISIONS 124); a
    // column no key spans is nobody's business.
    let refusal_for = |cs: &pbps_model::ChangeSet| {
        Mssql
            .fixture_preflight(cs)
            .probes
            .into_iter()
            .find(|p| p.description.contains("cannot evaluate"))
    };
    let unprobeable = insert_defaulted("(CONVERT(varchar(20), 'old'))");
    let probe = refusal_for(&unprobeable).expect("the write is refused, not dropped");
    let n: i32 = db
        .conn
        .query(&probe.sql)
        .await
        .unwrap_or_else(|e| panic!("the engine rejected the probe:\n{}\n{e}", probe.sql))[0]
        .try_get_at(0)
        .unwrap()
        .unwrap();
    assert_eq!(
        n, 1,
        "fk_kind_status spans status_code: {}",
        probe.description
    );
    assert!(
        probe.description.contains("status_code (row `9`)"),
        "{}",
        probe.description
    );
    // The same filtering the count does: a key this plan takes away before
    // the deletes cannot carry a default onto the deleted row, so refusing
    // the write for it would refuse a plan the engine accepts (128).
    let mut without_the_key = unprobeable.clone();
    without_the_key.changes.insert(
        0,
        pbps_model::PlannedChange::new(pbps_model::Change::Constraint(
            pbps_model::ConstraintChange::DropForeignKey {
                table: TableName::new("dbo", "kind"),
                name: "fk_kind_status".into(),
            },
        )),
    );
    let probe = refusal_for(&without_the_key).expect("the probe is still built");
    let n: i32 = db
        .conn
        .query(&probe.sql)
        .await
        .unwrap_or_else(|e| panic!("the engine rejected the probe:\n{}\n{e}", probe.sql))[0]
        .try_get_at(0)
        .unwrap()
        .unwrap();
    assert_eq!(n, 0, "the only key spanning the column is going first");
    // And the whole child table going takes its keys with it.
    let mut without_the_table = unprobeable.clone();
    without_the_table.changes.insert(
        0,
        pbps_model::PlannedChange::new(pbps_model::Change::Table(
            pbps_model::TableChange::DropTable {
                uid: "t_cccccc".parse().unwrap(),
                name: TableName::new("dbo", "kind"),
                detach_from: None,
            },
        )),
    );
    assert!(
        refusal_for(&without_the_table).is_none(),
        "a table this plan drops first has nothing left to refuse"
    );

    let elsewhere = pbps_model::ChangeSet {
        changes: vec![
            moved.changes[0].clone(),
            pbps_model::PlannedChange::new(pbps_model::Change::Row(
                pbps_model::RowChange::InsertRow {
                    table: TableName::new("dbo", "kind"),
                    key_column: "id".into(),
                    identity_key: true,
                    key: RowKey::from("9"),
                    defaults: [("note".into(), "(CONVERT(nvarchar(10), 'x'))".to_owned())]
                        .into_iter()
                        .collect(),
                    types: Default::default(),
                    row: [("status_code".into(), text("new"))]
                        .into_iter()
                        .collect::<Row>(),
                },
            )),
            moved.changes[1].clone(),
        ],
    };
    let probe = refusal_for(&elsewhere).expect("asked, since the plan cannot know the keys");
    let n: i32 = db
        .conn
        .query(&probe.sql)
        .await
        .unwrap_or_else(|e| panic!("the engine rejected the probe:\n{}\n{e}", probe.sql))[0]
        .try_get_at(0)
        .unwrap()
        .unwrap();
    assert_eq!(n, 0, "no key spans `note`");
    assert!(
        refusal_for(&insert_defaulted("(NULL)")).is_none(),
        "NULL names no row"
    );

    // The same shape through an update: a stored row pointing elsewhere that
    // this plan moves *onto* `old`. Found by sweeping the insert case, not
    // reported.
    db.conn
        .execute(
            "SET IDENTITY_INSERT dbo.kind ON;\n\
             INSERT INTO dbo.kind (id, status_code) VALUES (42, 'new');\n\
             SET IDENTITY_INSERT dbo.kind OFF;",
        )
        .await
        .expect("a child pointing somewhere else");
    let update_onto = |code: &str| pbps_model::ChangeSet {
        changes: vec![
            moved.changes[0].clone(),
            pbps_model::PlannedChange::new(pbps_model::Change::Row(
                pbps_model::RowChange::UpdateRow {
                    unchanged: Default::default(),
                    types: Default::default(),
                    after_types: Default::default(),
                    table: TableName::new("dbo", "kind"),
                    key_column: "id".into(),
                    key: RowKey::from("42"),
                    columns: [(
                        "status_code".into(),
                        (
                            pbps_model::Cell::Value(text("new")),
                            pbps_model::Cell::Value(text(code)),
                        ),
                    )]
                    .into_iter()
                    .collect(),
                    key_type: None,
                },
            )),
            moved.changes[1].clone(),
        ],
    };
    for (cs, want, why) in [
        (
            update_onto("old"),
            1,
            "a row moved onto `old` is counted, though it is stored elsewhere",
        ),
        (
            update_onto("rogue"),
            0,
            "a row moved onto another parent blocks nothing",
        ),
    ] {
        let probe = probe_for(&cs);
        let n: i32 = db
            .conn
            .query(&probe.sql)
            .await
            .unwrap_or_else(|e| panic!("the engine rejected the probe:\n{}\n{e}", probe.sql))[0]
            .try_get_at(0)
            .unwrap()
            .unwrap();
        assert_eq!(n, want, "{why}");
    }

    // A foreign key need not target the primary key. The probe filtered the
    // catalog to `rc.name = <the key column>`, so a child referencing some
    // other unique key of the same parent row was left out of the query
    // altogether — and `ON DELETE CASCADE` would take it, unreported, in an
    // unmanaged application table as easily as a declared one.
    // One batch per statement: SQL Server compiles a whole batch before it
    // runs any of it, so a column added and used in the same one is
    // "Invalid column name".
    for sql in [
        "ALTER TABLE dbo.status ADD alt int NULL;",
        "UPDATE dbo.status SET alt = CASE code WHEN 'old' THEN 1 WHEN 'new' THEN 2 ELSE 3 END;",
        "ALTER TABLE dbo.status ADD CONSTRAINT uq_status_alt UNIQUE (alt);",
        "CREATE TABLE dbo.alt_child (\n\
             id int NOT NULL CONSTRAINT pk_alt_child PRIMARY KEY,\n\
             alt int NULL CONSTRAINT fk_alt_child REFERENCES dbo.status (alt) ON DELETE CASCADE\n\
         );",
        "INSERT INTO dbo.alt_child (id, alt) VALUES (1, 1), (2, 2);",
    ] {
        db.conn
            .execute(sql)
            .await
            .unwrap_or_else(|e| panic!("an alternate key and a child for it:\n{sql}\n{e}"));
    }
    let probe = probe_for(&moved);
    let n: i32 = db
        .conn
        .query(&probe.sql)
        .await
        .unwrap_or_else(|e| panic!("the engine rejected the probe:\n{}\n{e}", probe.sql))[0]
        .try_get_at(0)
        .unwrap()
        .unwrap();
    assert_eq!(
        n, 1,
        "alt_child 1 references `old` through uq_status_alt, and the delete would cascade into it"
    );
    // And the child that references a *different* parent row through the
    // same alternate key is not counted: the probe reads the row being
    // deleted, not the constraint.
    db.conn
        .execute("DELETE FROM dbo.alt_child WHERE id = 1;")
        .await
        .expect("leave only the child of another row");
    let probe = probe_for(&moved);
    let n: i32 = db
        .conn
        .query(&probe.sql)
        .await
        .unwrap_or_else(|e| panic!("the engine rejected the probe:\n{}\n{e}", probe.sql))[0]
        .try_get_at(0)
        .unwrap()
        .unwrap();
    assert_eq!(n, 0, "alt_child 2 references `new`, which is not going");
    db.conn
        .execute("DROP TABLE dbo.alt_child;")
        .await
        .expect("out of the way of the checks below");

    // A foreign key is a tuple. Counted per column, a child on the surviving
    // parent `(1, 2)` matched the deleted `(1, 1)` by its first column, and
    // every delete of a row with a composite alternate key was refused
    // (DECISIONS 121). `(grp, sub)`: old (1, 1), new (1, 2), rogue (2, 1).
    for sql in [
        "ALTER TABLE dbo.status ADD grp int NULL, sub int NULL;",
        "UPDATE dbo.status SET grp = CASE code WHEN 'rogue' THEN 2 ELSE 1 END, \
         sub = CASE code WHEN 'new' THEN 2 ELSE 1 END;",
        "ALTER TABLE dbo.status ADD CONSTRAINT uq_status_pair UNIQUE (grp, sub);",
        "CREATE TABLE dbo.pair_child (\n\
             id int NOT NULL CONSTRAINT pk_pair_child PRIMARY KEY,\n\
             grp int NULL,\n\
             sub int NULL,\n\
             CONSTRAINT fk_pair_child FOREIGN KEY (grp, sub) REFERENCES dbo.status (grp, sub) \
         ON DELETE CASCADE\n\
         );",
        "INSERT INTO dbo.pair_child (id, grp, sub) VALUES (1, 1, 1), (2, 1, 2), (3, 2, 1), (4, 1, NULL);",
    ] {
        db.conn.execute(sql).await.unwrap_or_else(|e| {
            panic!("a composite alternate key and children for it:\n{sql}\n{e}")
        });
    }
    let pair_update = |id: &str, cells: &[(&str, Value)]| {
        pbps_model::PlannedChange::new(pbps_model::Change::Row(pbps_model::RowChange::UpdateRow {
            unchanged: Default::default(),
            types: Default::default(),
            after_types: Default::default(),
            table: TableName::new("dbo", "pair_child"),
            key_column: "id".into(),
            key: RowKey::from(id),
            columns: cells
                .iter()
                .map(|(c, v)| {
                    (
                        (*c).into(),
                        (
                            pbps_model::Cell::Value(Value::Null),
                            pbps_model::Cell::Value(v.clone()),
                        ),
                    )
                })
                .collect(),
            key_type: None,
        }))
    };
    let pair_insert = |id: &str, cells: &[(&str, Value)]| {
        pbps_model::PlannedChange::new(pbps_model::Change::Row(pbps_model::RowChange::InsertRow {
            table: TableName::new("dbo", "pair_child"),
            key_column: "id".into(),
            identity_key: false,
            key: RowKey::from(id),
            defaults: Default::default(),
            types: Default::default(),
            row: cells
                .iter()
                .map(|(c, v)| ((*c).into(), v.clone()))
                .collect::<Row>(),
        }))
    };
    let with = |change: pbps_model::PlannedChange| pbps_model::ChangeSet {
        changes: vec![moved.changes[0].clone(), change, moved.changes[1].clone()],
    };
    let int = Value::Int;
    for (cs, want, why) in [
        (
            pbps_model::ChangeSet {
                changes: moved.changes.clone(),
            },
            1,
            "pair_child 1 on (1, 1) references `old`; 2 on (1, 2), 3 on (2, 1) and 4 on (1, NULL) do not",
        ),
        (
            with(pair_update("1", &[("sub", int(2))])),
            0,
            "pair_child 1 moved to (1, 2) is not counted",
        ),
        (
            with(pair_update("1", &[("grp", int(2)), ("sub", int(1))])),
            0,
            "an update setting both columns is one tuple: (2, 1) is `rogue`",
        ),
        (
            with(pair_update("1", &[("sub", Value::Null)])),
            0,
            "a tuple set to (1, NULL) no longer references the deleted parent",
        ),
        (
            with(pair_update("2", &[("sub", int(1))])),
            2,
            "pair_child 2 moved onto (1, 1) is counted beside 1",
        ),
        (
            with(pair_update("3", &[("grp", int(1))])),
            2,
            "pair_child 3 moved onto (1, 1) by its first column is counted",
        ),
        (
            with(pair_update("4", &[("sub", int(1))])),
            2,
            "pair_child 4 references nothing while `sub` is NULL, and is counted once set onto (1, 1)",
        ),
        (
            with(pair_insert("5", &[("grp", int(1)), ("sub", int(1))])),
            2,
            "an inserted child on (1, 1) is counted",
        ),
        (
            with(pair_insert("5", &[("grp", int(1)), ("sub", int(2))])),
            1,
            "an inserted child on (1, 2) is not",
        ),
        (
            with(pair_insert("5", &[("grp", int(1))])),
            1,
            "an inserted child with `sub` left to NULL references nothing",
        ),
    ] {
        let probe = probe_for(&cs);
        let n: i32 = db
            .conn
            .query(&probe.sql)
            .await
            .unwrap_or_else(|e| panic!("the engine rejected the probe:\n{}\n{e}", probe.sql))[0]
            .try_get_at(0)
            .unwrap()
            .unwrap();
        assert_eq!(n, want, "{why}");
    }
    db.conn
        .execute("DROP TABLE dbo.pair_child;")
        .await
        .expect("out of the way of the checks below");

    // A table that has lost its key is unreadable, not empty.
    db.conn
        .execute("ALTER TABLE dbo.kind DROP CONSTRAINT fk_kind_status; DECLARE @pk sysname = (SELECT name FROM sys.key_constraints WHERE parent_object_id = OBJECT_ID('dbo.status') AND type = 'PK'); EXEC('ALTER TABLE dbo.status DROP CONSTRAINT ' + @pk);")
        .await
        .expect("drop the key");
    let keyless = pbps_mssql::catalog::introspect(&mut db.conn)
        .await
        .expect("introspect")
        .schema;
    let err = pbps_mssql::catalog::read_rows(&mut db.conn, &keyless, &read)
        .await
        .expect_err("rows without a key cannot be read");
    assert!(err.to_string().contains("dbo.status"), "{err}");

    db.drop().await;
}

/// `NOCHECK CONSTRAINT` leaves a foreign key in the catalog and stops the
/// engine enforcing it. Measured here rather than assumed: with the
/// constraint disabled the parent delete succeeds, the child row stays, and
/// the `ON DELETE CASCADE` does not run — so counting those children refused
/// a delete the engine allows, and refused it for ever (DECISIONS 144).
#[tokio::test]
#[ignore = "needs a SQL Server; see scripts/live-tests.sh"]
async fn a_disabled_foreign_key_neither_cascades_nor_blocks_a_delete() {
    use pbps_model::RowKey;

    let mut db = TestDb::create("nocheck").await;
    for sql in [
        "CREATE TABLE dbo.status (code varchar(10) NOT NULL CONSTRAINT pk_status PRIMARY KEY);",
        "CREATE TABLE dbo.kind (\n\
             id int NOT NULL CONSTRAINT pk_kind PRIMARY KEY,\n\
             status_code varchar(10) NULL CONSTRAINT fk_kind_status\n\
                 REFERENCES dbo.status (code) ON DELETE CASCADE\n\
         );",
        "INSERT INTO dbo.status (code) VALUES ('old');",
        "INSERT INTO dbo.kind (id, status_code) VALUES (1, 'old');",
        "ALTER TABLE dbo.kind NOCHECK CONSTRAINT fk_kind_status;",
    ] {
        db.conn
            .execute(sql)
            .await
            .unwrap_or_else(|e| panic!("{sql}\n{e}"));
    }

    let delete = pbps_model::Change::Row(pbps_model::RowChange::DeleteRow {
        table: TableName::new("dbo", "status"),
        key_column: "code".into(),
        key: RowKey::from("old"),
        cause: pbps_model::change::DeleteCause::Undeclared,
        dropped: Default::default(),
        row: std::collections::BTreeMap::new(),
        types: std::collections::BTreeMap::new(),
        after_types: Default::default(),
        key_type: None,
    });
    let cs = pbps_model::ChangeSet {
        changes: vec![pbps_model::PlannedChange::new(delete.clone())],
    };

    // The probe counts nothing: the child is there, but nothing enforces the
    // constraint that would take it.
    let probe = Mssql
        .fixture_preflight(&cs)
        .probes
        .into_iter()
        .find(|p| p.description.contains("row `old`"))
        .expect("the delete carries a probe");
    let n: i32 = db.conn.query(&probe.sql).await.expect("probe")[0]
        .try_get_at(0)
        .unwrap()
        .unwrap();
    assert_eq!(
        n, 0,
        "a disabled foreign key is not one the engine enforces"
    );

    // And the delete's own guard agrees, so the statement runs.
    let stmts = Mssql
        .fixture_emit(&delete, Default::default())
        .expect("emit");
    db.conn
        .execute(&stmts[0].sql)
        .await
        .expect("the engine allows this delete, so pbps must too");

    // What the engine actually did, measured rather than assumed: the child
    // row is still there, uncascaded.
    let left: i32 = db
        .conn
        .query("SELECT COUNT(*) FROM dbo.kind;")
        .await
        .expect("count")[0]
        .try_get_at(0)
        .unwrap()
        .unwrap();
    assert_eq!(left, 1, "a disabled cascade does not run");

    db.drop().await;
}

/// The baseline checksum pins the state up to the moment `apply` reads it,
/// and the delete runs later still. A row an application session rewrote in
/// between was, until the delete carried the recorded row in its predicate,
/// removed as if it were the reviewed one — `@@ROWCOUNT = 1` and all
/// (DECISIONS 143).
#[tokio::test]
#[ignore = "needs a SQL Server; see scripts/live-tests.sh"]
async fn a_row_rewritten_after_the_plan_was_made_is_not_deleted_as_the_reviewed_one() {
    use pbps_model::{Cell, RowKey, Value};

    let mut db = TestDb::create("late_write").await;
    for sql in [
        "CREATE TABLE dbo.status (\n\
             code varchar(10) NOT NULL CONSTRAINT pk_status PRIMARY KEY,\n\
             label nvarchar(50) NULL,\n\
             rank int NULL\n\
         );",
        "INSERT INTO dbo.status (code, label, rank) VALUES ('old', N'Old', 1);",
    ] {
        db.conn
            .execute(sql)
            .await
            .unwrap_or_else(|e| panic!("{sql}\n{e}"));
    }

    let delete = pbps_model::Change::Row(pbps_model::RowChange::DeleteRow {
        table: TableName::new("dbo", "status"),
        key_column: "code".into(),
        key: RowKey::from("old"),
        cause: pbps_model::change::DeleteCause::Undeclared,
        dropped: Default::default(),
        row: [
            ("label".into(), Cell::Value(Value::Text("Old".to_owned()))),
            ("rank".into(), Cell::Value(Value::Int(1))),
        ]
        .into_iter()
        .collect(),
        types: [("label".into(), ty("nvarchar")), ("rank".into(), ty("int"))]
            .into_iter()
            .collect(),
        after_types: Default::default(),
        key_type: None,
    });
    let sql = Mssql
        .fixture_emit(&delete, Default::default())
        .expect("emit")[0]
        .sql
        .clone();

    // Another connection, as an application would: the row is rewritten
    // after the plan was reviewed and before the delete runs.
    let mut other = connect_live(&conn_str()).await.expect("second connection");
    other
        .execute(&format!("USE [{}];", db.name))
        .await
        .expect("use");
    other
        .execute("UPDATE dbo.status SET label = N'Renamed by the application' WHERE code = 'old';")
        .await
        .expect("an application rewrites the row");

    let err = db
        .conn
        .execute(&sql)
        .await
        .expect_err("the delete refuses a row that is not the one reviewed");
    assert!(
        err.to_string()
            .contains("changed or deleted since the plan was made"),
        "{err}"
    );

    let mut c = connect_live(&conn_str()).await.expect("connect");
    c.execute(&format!("USE [{}];", db.name))
        .await
        .expect("use");
    let n: i32 = c
        .query("SELECT COUNT(*) FROM dbo.status WHERE code = 'old';")
        .await
        .expect("count")[0]
        .try_get_at(0)
        .unwrap()
        .unwrap();
    assert_eq!(n, 1, "the application's row is still there");

    // Put it back as the plan recorded it, and the same statement deletes it.
    c.execute("UPDATE dbo.status SET label = N'Old' WHERE code = 'old';")
        .await
        .expect("restore");
    db.conn
        .execute(&sql)
        .await
        .expect("the reviewed row is deleted");
    let n: i32 = c
        .query("SELECT COUNT(*) FROM dbo.status WHERE code = 'old';")
        .await
        .expect("count")[0]
        .try_get_at(0)
        .unwrap()
        .unwrap();
    assert_eq!(n, 0, "and it is gone");

    db.drop().await;
}

/// The preflight probe counts before the first statement; the delete runs
/// later. A child row committed in between was, until the delete carried a
/// guard of its own, taken silently by `ON DELETE CASCADE` — and the closing
/// snapshot then recorded the damage as a success (DECISIONS 129).
#[tokio::test]
#[ignore = "needs a SQL Server; see scripts/live-tests.sh"]
async fn a_child_row_that_arrives_after_the_probe_is_not_cascaded_away() {
    use pbps_model::RowKey;

    let mut db = TestDb::create("late_child").await;
    for sql in [
        "CREATE TABLE dbo.status (code varchar(10) NOT NULL CONSTRAINT pk_status PRIMARY KEY);",
        "CREATE TABLE dbo.kind (\n\
             id int NOT NULL CONSTRAINT pk_kind PRIMARY KEY,\n\
             status_code varchar(10) NULL CONSTRAINT fk_kind_status\n\
                 REFERENCES dbo.status (code) ON DELETE CASCADE\n\
         );",
        "INSERT INTO dbo.status (code) VALUES ('old');",
    ] {
        db.conn
            .execute(sql)
            .await
            .unwrap_or_else(|e| panic!("{sql}\n{e}"));
    }

    let delete = pbps_model::Change::Row(pbps_model::RowChange::DeleteRow {
        table: TableName::new("dbo", "status"),
        key_column: "code".into(),
        key: RowKey::from("old"),
        cause: pbps_model::change::DeleteCause::Undeclared,
        dropped: Default::default(),
        row: std::collections::BTreeMap::new(),
        types: std::collections::BTreeMap::new(),
        after_types: Default::default(),
        key_type: None,
    });
    let cs = pbps_model::ChangeSet {
        changes: vec![pbps_model::PlannedChange::new(delete.clone())],
    };

    // The probe, run where `apply` runs it: nothing references the row.
    let probe = Mssql
        .fixture_preflight(&cs)
        .probes
        .into_iter()
        .find(|p| p.description.contains("row `old`"))
        .expect("the delete carries a probe");
    let n: i32 = db.conn.query(&probe.sql).await.expect("probe")[0]
        .try_get_at(0)
        .unwrap()
        .unwrap();
    assert_eq!(n, 0, "the probe sees no child, and the plan is approved");

    // Another connection, as an application would: a child row arrives and
    // commits between the probe and the delete.
    let mut other = connect_live(&conn_str()).await.expect("second connection");
    other
        .execute(&format!("USE [{}];", db.name))
        .await
        .expect("use");
    other
        .execute("INSERT INTO dbo.kind (id, status_code) VALUES (1, 'old');")
        .await
        .expect("a child arrives after the probe");

    let stmts = Mssql
        .fixture_emit(&delete, Default::default())
        .expect("emit");
    assert_eq!(stmts.len(), 1);
    let err = db
        .conn
        .execute(&stmts[0].sql)
        .await
        .expect_err("the delete refuses what the probe never saw");
    assert!(
        err.to_string()
            .contains("arrived after this plan was checked"),
        "{err}"
    );

    let count = |sql: &'static str| async {
        let mut c = connect_live(&conn_str()).await.expect("connect");
        c.execute(&format!("USE [{}];", db.name))
            .await
            .expect("use");
        let n: i32 = c.query(sql).await.expect("count")[0]
            .try_get_at(0)
            .unwrap()
            .unwrap();
        n
    };
    assert_eq!(
        count("SELECT COUNT(*) FROM dbo.kind;").await,
        1,
        "the child is still there, not cascaded away"
    );
    assert_eq!(
        count("SELECT COUNT(*) FROM dbo.status WHERE code = 'old';").await,
        1,
        "and so is the row the delete was about"
    );
    // The failed guard leaves no transaction open on the connection: a
    // staged apply runs each statement outside one, and an abandoned
    // `BEGIN TRANSACTION` would hold its locks until the process ended.
    let open: i32 = db
        .conn
        .query("SELECT @@TRANCOUNT;")
        .await
        .expect("trancount")[0]
        .try_get_at(0)
        .unwrap()
        .unwrap();
    assert_eq!(open, 0, "the CATCH rolled its own transaction back");

    // With the child gone the same statement runs, so the guard refuses only
    // what it has to.
    other
        .execute("DELETE FROM dbo.kind;")
        .await
        .expect("take the child away");
    db.conn
        .execute(&stmts[0].sql)
        .await
        .expect("nothing references the row now");
    assert_eq!(
        count("SELECT COUNT(*) FROM dbo.status WHERE code = 'old';").await,
        0,
        "the delete went through"
    );

    db.drop().await;
}

/// The key collisions the engine finds in one declaration's rows.
async fn conflicts(conn: &mut Conn, schema: Schema) -> Vec<String> {
    pbps_mssql::catalog::misspelt(conn, &schema, &Default::default())
        .await
        .expect("ask the engine")
        .conflicts
        .iter()
        .map(|c| format!("{c:?}"))
        .collect()
}

/// Whether two declared keys are one row is the *key column's* question.
/// The collision query compares `VALUES` literals, which carry the database's
/// default collation, so a column collated differently was answered about a
/// collation that is not its own — in one direction refusing two valid keys,
/// in the other letting two spellings of one row through to a pair of inserts
/// the primary key refuses (DECISIONS 131).
///
/// Since #1175 the answer is the column's *declared* collation: what the
/// column has once the plan has run, whatever it is called or has now. So
/// the rename case DECISIONS 148 read the catalog for, and a table the plan
/// creates, are answered the same way as a standing one.
#[tokio::test]
#[ignore = "needs a SQL Server; see scripts/live-tests.sh"]
async fn key_collisions_are_judged_by_the_key_column_s_own_collation() {
    use pbps_model::{DataMode, Row, RowKey, TableData, Value};

    let mut db = TestDb::create_collated("keycollation", "Latin1_General_CS_AS").await;
    let declared_with = |name: &TableName, collation: Option<&str>| {
        let mut t = Table::default();
        let mut code = Column::new(ty("varchar(10)")).not_null();
        code.collation = collation.map(pbps_model::Collation::new);
        t.columns.insert("code".into(), code);
        t.columns
            .insert("label".into(), Column::new(ty("nvarchar(50)")).not_null());
        t.primary_key = Some(PrimaryKey {
            name: None,
            columns: vec!["code".into()],
            storage_parameters: Default::default(),
            filegroup: None,
        });
        t.data = Some(TableData {
            mode: DataMode::Exact,
            rows: ["a", "A"]
                .into_iter()
                .map(|k| {
                    (
                        RowKey::from(k),
                        [("label".into(), Value::Text(format!("row {k}")))]
                            .into_iter()
                            .collect::<Row>(),
                    )
                })
                .collect(),
        });
        let mut schema = Schema::default();
        schema.tables.insert(name.clone(), t);
        schema
    };

    // A case-insensitive key in a case-sensitive database: one row. Whether
    // the table stands, is created by the plan, or is renamed by it.
    for name in ["ci", "not_yet", "ci_renamed"] {
        let found = conflicts(
            &mut db.conn,
            declared_with(&TableName::new("dbo", name), Some("Latin1_General_CI_AS")),
        )
        .await;
        assert_eq!(found.len(), 1, "{name}: `a` and `A` are one row: {found:?}");
    }
    // A key under the database's own collation: two rows.
    let found = conflicts(
        &mut db.conn,
        declared_with(&TableName::new("dbo", "cs"), None),
    )
    .await;
    assert!(
        found.is_empty(),
        "a case-sensitive column holds both: {found:?}"
    );
    db.drop().await;

    // And the other direction, where the old query refused two valid keys:
    // a case-sensitive column in a database whose default is not.
    let mut ci_db = TestDb::create_collated("keycollation_ci", "Latin1_General_CI_AS").await;
    let found = conflicts(
        &mut ci_db.conn,
        declared_with(&TableName::new("dbo", "cs"), Some("Latin1_General_CS_AS")),
    )
    .await;
    let under_default = conflicts(
        &mut ci_db.conn,
        declared_with(&TableName::new("dbo", "cs"), None),
    )
    .await;
    ci_db.drop().await;
    assert!(
        found.is_empty(),
        "the column holds `a` and `A` apart: {found:?}"
    );
    assert_eq!(under_default.len(), 1, "{under_default:?}");
}

/// The engine reporting a successful write is not the same as the row being
/// what the plan says. An `AFTER` trigger runs inside the statement, and one
/// that rewrites the row, or puts a deleted one back, left `apply` reading
/// the result back, recording it, and reporting success — `verify` then clean
/// against a state nobody declared, and every plan after it proposing the
/// same change (DECISIONS 132).
#[tokio::test]
#[ignore = "needs a SQL Server; see scripts/live-tests.sh"]
async fn a_trigger_that_undoes_a_row_write_rolls_the_statement_back() {
    use pbps_model::{Cell, Row, RowKey, Value};

    let mut db = TestDb::create("triggers").await;
    for sql in [
        "CREATE TABLE dbo.status (\n\
             code varchar(10) NOT NULL CONSTRAINT pk_status PRIMARY KEY,\n\
             label nvarchar(50) NULL\n\
         );",
        "INSERT INTO dbo.status (code, label) VALUES ('old', 'Old');",
    ] {
        db.conn
            .execute(sql)
            .await
            .unwrap_or_else(|e| panic!("{sql}\n{e}"));
    }

    let table = TableName::new("dbo", "status");
    let insert = |key: &str| {
        pbps_model::Change::Row(pbps_model::RowChange::InsertRow {
            table: table.clone(),
            key_column: "code".into(),
            identity_key: false,
            key: RowKey::from(key),
            defaults: Default::default(),
            types: Default::default(),
            row: [("label".into(), Value::Text("New".to_owned()))]
                .into_iter()
                .collect::<Row>(),
        })
    };
    let update = |from: &str, to: &str| {
        pbps_model::Change::Row(pbps_model::RowChange::UpdateRow {
            table: table.clone(),
            key_column: "code".into(),
            key: RowKey::from("old"),
            columns: [(
                "label".into(),
                (
                    Cell::Value(Value::Text(from.to_owned())),
                    Cell::Value(Value::Text(to.to_owned())),
                ),
            )]
            .into_iter()
            .collect(),
            unchanged: Default::default(),
            types: [("label".into(), ty("nvarchar(50)"))].into_iter().collect(),
            after_types: Default::default(),
            key_type: None,
        })
    };
    let delete = pbps_model::Change::Row(pbps_model::RowChange::DeleteRow {
        table: table.clone(),
        key_column: "code".into(),
        key: RowKey::from("old"),
        cause: pbps_model::change::DeleteCause::Undeclared,
        dropped: Default::default(),
        row: std::collections::BTreeMap::new(),
        types: std::collections::BTreeMap::new(),
        after_types: Default::default(),
        key_type: None,
    });
    let sql_of = |change: &pbps_model::Change| {
        let stmts = Mssql
            .fixture_emit(change, Default::default())
            .expect("emit");
        assert_eq!(stmts.len(), 1, "{stmts:?}");
        stmts[0].sql.clone()
    };
    let db_name = db.name.clone();
    let label_of = |code: &'static str| {
        let db_name = db_name.clone();
        async move {
            let mut c = connect_live(&conn_str()).await.expect("connect");
            c.execute(&format!("USE [{db_name}];")).await.expect("use");
            let rows = c
                .query(&format!(
                    "SELECT label FROM dbo.status WHERE code = '{code}';"
                ))
                .await
                .expect("read the row");
            rows.first()
                .map(|r| r.try_get::<&str>("label").unwrap().unwrap().to_owned())
        }
    };

    // Nothing in the way: the postcondition refuses only what it has to.
    for (change, why) in [
        (insert("new"), "an ordinary insert"),
        (update("Old", "Ancient"), "an ordinary update"),
    ] {
        let sql = sql_of(&change);
        db.conn
            .execute(&sql)
            .await
            .unwrap_or_else(|e| panic!("{why} is refused:\n{sql}\n{e}"));
    }

    // A trigger that quietly rewrites whatever was just written.
    db.conn
        .execute(
            "CREATE TRIGGER dbo.undo ON dbo.status AFTER INSERT, UPDATE AS\n\
             BEGIN\n\
               SET NOCOUNT ON;\n\
               UPDATE dbo.status SET label = N'Undone'\n\
                WHERE code IN (SELECT code FROM inserted);\n\
             END;",
        )
        .await
        .expect("a trigger that rewrites what was written");

    for (change, why) in [
        (update("Ancient", "Newer"), "an update the trigger rewrote"),
        (insert("third"), "an insert the trigger rewrote"),
    ] {
        let sql = sql_of(&change);
        let err = db
            .conn
            .execute(&sql)
            .await
            .err()
            .unwrap_or_else(|| panic!("{why} was taken for this plan's own result:\n{sql}"));
        assert!(
            err.to_string().contains("is not what this plan wrote"),
            "{why}: {err}"
        );
    }
    assert_eq!(
        label_of("old").await.as_deref(),
        Some("Ancient"),
        "the update rolled back, trigger and all"
    );
    assert_eq!(
        label_of("third").await,
        None,
        "and so did the insert: the row is not there"
    );
    // The connection is left clean: a staged apply runs each statement
    // outside a transaction, and an abandoned one would hold its locks.
    let open: i32 = db
        .conn
        .query("SELECT @@TRANCOUNT;")
        .await
        .expect("trancount")[0]
        .try_get_at(0)
        .unwrap()
        .unwrap();
    assert_eq!(open, 0, "the CATCH rolled its own transaction back");

    // A column the row left to the table is held to that default too: the
    // trigger rewrites `note`, which the insert never names (DECISIONS 133).
    db.conn
        .execute("ALTER TABLE dbo.status ADD note nvarchar(50) NULL CONSTRAINT df_note DEFAULT N'plain';")
        .await
        .expect("a defaulted column the insert omits");
    db.conn
        .execute("DROP TRIGGER dbo.undo;")
        .await
        .expect("take the rewriting trigger off");
    db.conn
        .execute(
            "CREATE TRIGGER dbo.rewrite_note ON dbo.status AFTER INSERT AS\n\
             BEGIN\n\
               SET NOCOUNT ON;\n\
               UPDATE dbo.status SET note = N'rewritten'\n\
                WHERE code IN (SELECT code FROM inserted);\n\
             END;",
        )
        .await
        .expect("a trigger that rewrites a defaulted column");
    let defaulted = pbps_model::Change::Row(pbps_model::RowChange::InsertRow {
        table: table.clone(),
        key_column: "code".into(),
        identity_key: false,
        key: RowKey::from("fourth"),
        defaults: [("note".into(), "(N'plain')".to_owned())]
            .into_iter()
            .collect(),
        types: [("note".into(), ty("nvarchar(50)"))].into_iter().collect(),
        row: [("label".into(), Value::Text("New".to_owned()))]
            .into_iter()
            .collect::<Row>(),
    });
    let sql = sql_of(&defaulted);
    let err = db
        .conn
        .execute(&sql)
        .await
        .err()
        .unwrap_or_else(|| panic!("a rewritten default was taken for the plan's own:\n{sql}"));
    assert!(
        err.to_string().contains("is not what this plan wrote"),
        "{err}"
    );
    assert_eq!(
        label_of("fourth").await,
        None,
        "the insert rolled back, default and all"
    );
    db.conn
        .execute("DROP TRIGGER dbo.rewrite_note;")
        .await
        .expect("and without the trigger the same insert goes in");
    db.conn.execute(&sql).await.expect("the ordinary case");

    // A column the table gives no default is left at NULL, and the row is
    // held to that: the trigger writes `memo`, which the insert never names
    // and no default touches (DECISIONS 136).
    db.conn
        .execute("ALTER TABLE dbo.status ADD memo nvarchar(50) NULL;")
        .await
        .expect("a column with no default the insert omits");
    db.conn
        .execute(
            "CREATE TRIGGER dbo.write_memo ON dbo.status AFTER INSERT AS\n\
             BEGIN\n\
               SET NOCOUNT ON;\n\
               UPDATE dbo.status SET memo = N'written'\n\
                WHERE code IN (SELECT code FROM inserted);\n\
             END;",
        )
        .await
        .expect("a trigger that fills a column left to nothing");
    let left_null = pbps_model::Change::Row(pbps_model::RowChange::InsertRow {
        table: table.clone(),
        key_column: "code".into(),
        identity_key: false,
        key: RowKey::from("fifth"),
        defaults: [("note".into(), "(N'plain')".to_owned())]
            .into_iter()
            .collect(),
        types: [
            ("note".into(), ty("nvarchar(50)")),
            ("memo".into(), ty("nvarchar(50)")),
        ]
        .into_iter()
        .collect(),
        row: [("label".into(), Value::Text("New".to_owned()))]
            .into_iter()
            .collect::<Row>(),
    });
    let sql = sql_of(&left_null);
    let err = db
        .conn
        .execute(&sql)
        .await
        .err()
        .unwrap_or_else(|| panic!("a filled-in NULL was taken for the plan's own:\n{sql}"));
    assert!(
        err.to_string().contains("is not what this plan wrote"),
        "{err}"
    );
    assert_eq!(label_of("fifth").await, None, "the insert rolled back");
    db.conn
        .execute("DROP TRIGGER dbo.write_memo;")
        .await
        .expect("and without the trigger the same insert goes in");
    db.conn.execute(&sql).await.expect("the ordinary case");

    // A rewrite the column's own collation calls equal — the test database
    // is case-insensitive — is still a rewrite: the row is held by the
    // rendering that reads it back, under a binary collation, for a spelled
    // cell and for a defaulted one alike (DECISIONS 137).
    let collation: String = db
        .conn
        .query("SELECT CONVERT(nvarchar(128), DATABASEPROPERTYEX(DB_NAME(), 'Collation'));")
        .await
        .expect("collation")[0]
        .try_get_at::<&str>(0)
        .unwrap()
        .unwrap()
        .to_owned();
    assert!(
        collation.contains("_CI_"),
        "this case needs a case-insensitive database; got {collation}"
    );
    let spelled = pbps_model::Change::Row(pbps_model::RowChange::InsertRow {
        table: table.clone(),
        key_column: "code".into(),
        identity_key: false,
        key: RowKey::from("sixth"),
        defaults: [("note".into(), "(N'plain')".to_owned())]
            .into_iter()
            .collect(),
        types: [
            ("label".into(), ty("nvarchar(50)")),
            ("note".into(), ty("nvarchar(50)")),
            ("memo".into(), ty("nvarchar(50)")),
        ]
        .into_iter()
        .collect(),
        row: [("label".into(), Value::Text("New".to_owned()))]
            .into_iter()
            .collect::<Row>(),
    });
    let sql = sql_of(&spelled);
    for (trigger, why) in [
        (
            "CREATE TRIGGER dbo.fold_label ON dbo.status AFTER INSERT AS\n\
             BEGIN\n\
               SET NOCOUNT ON;\n\
               UPDATE dbo.status SET label = LOWER(label)\n\
                WHERE code IN (SELECT code FROM inserted);\n\
             END;",
            "a spelled cell rewritten in case alone",
        ),
        (
            "CREATE TRIGGER dbo.fold_note ON dbo.status AFTER INSERT AS\n\
             BEGIN\n\
               SET NOCOUNT ON;\n\
               UPDATE dbo.status SET note = UPPER(note)\n\
                WHERE code IN (SELECT code FROM inserted);\n\
             END;",
            "a defaulted cell rewritten in case alone",
        ),
    ] {
        db.conn.execute(trigger).await.expect(why);
        let err = db
            .conn
            .execute(&sql)
            .await
            .err()
            .unwrap_or_else(|| panic!("{why} was taken for the plan's own:\n{sql}"));
        assert!(
            err.to_string().contains("is not what this plan wrote"),
            "{why}: {err}"
        );
        assert_eq!(
            label_of("sixth").await,
            None,
            "{why}: the insert rolled back"
        );
        let name = trigger.split_whitespace().nth(2).unwrap();
        db.conn
            .execute(&format!("DROP TRIGGER {name};"))
            .await
            .expect("take the folding trigger off");
    }
    db.conn
        .execute(&sql)
        .await
        .expect("and without a trigger the same insert goes in");

    // An update is held to the cells it leaves alone as well, before and
    // after: a trigger rewriting `note`, which the update never sets, and a
    // hand edit to `memo` since the plan was made are both refused
    // (DECISIONS 136).
    db.conn
        .execute("UPDATE dbo.status SET note = N'plain', memo = NULL WHERE code = 'old';")
        .await
        .expect("the row as the plan recorded it");
    let whole_row = pbps_model::Change::Row(pbps_model::RowChange::UpdateRow {
        table: table.clone(),
        key_column: "code".into(),
        key: RowKey::from("old"),
        columns: [(
            "label".into(),
            (
                Cell::Value(Value::Text("Ancient".to_owned())),
                Cell::Value(Value::Text("Newer".to_owned())),
            ),
        )]
        .into_iter()
        .collect(),
        unchanged: [
            ("note".into(), Cell::Value(Value::Text("plain".to_owned()))),
            ("memo".into(), Cell::Value(Value::Null)),
        ]
        .into_iter()
        .collect(),
        types: [
            ("label".into(), ty("nvarchar(50)")),
            ("note".into(), ty("nvarchar(50)")),
            ("memo".into(), ty("nvarchar(50)")),
        ]
        .into_iter()
        .collect(),
        after_types: Default::default(),
        key_type: None,
    });
    let sql = sql_of(&whole_row);
    db.conn
        .execute(
            "CREATE TRIGGER dbo.rewrite_note_on_update ON dbo.status AFTER UPDATE AS\n\
             BEGIN\n\
               SET NOCOUNT ON;\n\
               UPDATE dbo.status SET note = N'rewritten'\n\
                WHERE code IN (SELECT code FROM inserted);\n\
             END;",
        )
        .await
        .expect("a trigger that rewrites a cell the update leaves alone");
    let err = db.conn.execute(&sql).await.err().unwrap_or_else(|| {
        panic!("a rewritten untouched cell was taken for the plan's own:\n{sql}")
    });
    assert!(
        err.to_string().contains("is not what this plan wrote"),
        "{err}"
    );
    assert_eq!(
        label_of("old").await.as_deref(),
        Some("Ancient"),
        "the update rolled back, trigger and all"
    );
    db.conn
        .execute("DROP TRIGGER dbo.rewrite_note_on_update;")
        .await
        .expect("take the rewriting trigger off");
    db.conn
        .execute("UPDATE dbo.status SET memo = N'edited' WHERE code = 'old';")
        .await
        .expect("a hand edit to a cell the plan does not set");
    let err =
        db.conn.execute(&sql).await.err().unwrap_or_else(|| {
            panic!("a hand-edited untouched cell was overwritten around:\n{sql}")
        });
    assert!(
        err.to_string().contains("is not as the plan recorded it"),
        "{err}"
    );
    db.conn
        .execute("UPDATE dbo.status SET memo = NULL WHERE code = 'old';")
        .await
        .expect("the row as recorded again");
    db.conn
        .execute(&sql)
        .await
        .expect("and with the whole row as recorded, the update goes through");
    assert_eq!(label_of("old").await.as_deref(), Some("Newer"));

    // A column this same plan adds and populates has no recorded cell to
    // hold the row to *before* the write — but `AddColumn` has already run by
    // the time the row changes do, so the row is answerable for it after
    // (DECISIONS 140). Held by the base's types alone, this cell was checked
    // by nothing at all and a trigger rewriting it read back as the plan's
    // own result.
    db.conn
        .execute("ALTER TABLE dbo.status ADD tier nvarchar(20) NULL;")
        .await
        .expect("the column this plan adds");
    let added = pbps_model::Change::Row(pbps_model::RowChange::UpdateRow {
        table: table.clone(),
        key_column: "code".into(),
        key: RowKey::from("old"),
        columns: [
            (
                "label".into(),
                (
                    Cell::Value(Value::Text("Newer".to_owned())),
                    Cell::Value(Value::Text("Newest".to_owned())),
                ),
            ),
            // The differ's `before` for a column the base lacks: NULL by
            // convention, not something the base recorded.
            (
                "tier".into(),
                (
                    Cell::Value(Value::Null),
                    Cell::Value(Value::Text("gold".to_owned())),
                ),
            ),
        ]
        .into_iter()
        .collect(),
        unchanged: Default::default(),
        types: [("label".into(), ty("nvarchar(50)"))].into_iter().collect(),
        after_types: [("tier".into(), ty("nvarchar(20)"))].into_iter().collect(),
        key_type: None,
    });
    let sql = sql_of(&added);
    db.conn
        .execute(
            "CREATE TRIGGER dbo.rewrite_tier_on_update ON dbo.status AFTER UPDATE AS\n\
             BEGIN\n\
               SET NOCOUNT ON;\n\
               UPDATE dbo.status SET tier = N'bronze'\n\
                WHERE code IN (SELECT code FROM inserted);\n\
             END;",
        )
        .await
        .expect("a trigger that rewrites the column this plan just added");
    let err =
        db.conn.execute(&sql).await.err().unwrap_or_else(|| {
            panic!("a rewritten added cell was taken for the plan's own:\n{sql}")
        });
    assert!(
        err.to_string().contains("is not what this plan wrote"),
        "{err}"
    );
    assert_eq!(
        label_of("old").await.as_deref(),
        Some("Newer"),
        "the update rolled back, trigger and all"
    );
    db.conn
        .execute("DROP TRIGGER dbo.rewrite_tier_on_update;")
        .await
        .expect("take the rewriting trigger off");
    // And nothing holds the added column *before* the write: whatever
    // `AddColumn` left there — here the engine's NULL, but a `NOT NULL` add
    // leaves the default — is not a cell the base recorded.
    db.conn
        .execute("UPDATE dbo.status SET tier = N'silver' WHERE code = 'old';")
        .await
        .expect("something in the column the plan is about to set");
    db.conn
        .execute(&sql)
        .await
        .expect("the added column is not part of the precondition");
    assert_eq!(label_of("old").await.as_deref(), Some("Newest"));

    // And the same for a delete a trigger undoes.
    // `CREATE TRIGGER` must be the first statement of its batch.
    db.conn
        .execute(
            "CREATE TRIGGER dbo.put_back ON dbo.status AFTER DELETE AS\n\
             BEGIN\n\
               SET NOCOUNT ON;\n\
               INSERT INTO dbo.status (code, label) SELECT code, label FROM deleted;\n\
             END;",
        )
        .await
        .expect("a trigger that puts a deleted row back");
    let sql = sql_of(&delete);
    let err = db
        .conn
        .execute(&sql)
        .await
        .err()
        .unwrap_or_else(|| panic!("the delete was taken for this plan's own result:\n{sql}"));
    assert!(
        err.to_string()
            .contains("is back after this plan deleted it"),
        "{err}"
    );
    assert_eq!(
        label_of("old").await.as_deref(),
        Some("Newest"),
        "the row is still there, and still what it was"
    );

    db.drop().await;
}

/// `validate` accepts a schema target it cannot see inside, and this tool
/// never creates a schema — so a grant on one the database does not have is a
/// statement the engine refuses, with everything before it committed under
/// `apply --staged` (DECISIONS 134).
#[tokio::test]
#[ignore = "needs a SQL Server; see scripts/live-tests.sh"]
async fn a_grant_on_a_schema_the_database_does_not_have_is_counted_before_it_runs() {
    let mut db = TestDb::create("grantschema").await;
    db.conn
        .execute("CREATE SCHEMA app;")
        .await
        .expect("one schema that is there");

    let grant = |schema: &str| pbps_model::ChangeSet {
        changes: vec![pbps_model::PlannedChange::new(
            pbps_model::Change::Permission(pbps_model::GrantChange::Grant {
                role: "reader".to_owned().into(),
                target: pbps_model::GrantTarget::Schema(schema.to_owned()),
                permissions: [pbps_model::Permission::Select].into_iter().collect(),
            }),
        )],
    };
    for (schema, want, why) in [
        (
            "legacy",
            1,
            "a schema nobody created is the plan's own mistake",
        ),
        ("app", 0, "and one that is there blocks nothing"),
        // The engine decides what one name is, here as everywhere else — and
        // it also decides how it spells that name. `APP` grants successfully
        // on a case-insensitive database and reads back as `app`, so a plan
        // that wrote it would revoke one spelling and grant the other for
        // ever; the probe counts it (DECISIONS 142).
        (
            "APP",
            1,
            "`APP` is `app` to this database, and `app` is how it would read back",
        ),
    ] {
        let cs = grant(schema);
        let probe = Mssql
            .fixture_preflight(&cs)
            .probes
            .into_iter()
            .find(|p| p.description.contains(schema))
            .unwrap_or_else(|| panic!("the grant on `{schema}` carries a probe"));
        let n: i32 = db
            .conn
            .query(&probe.sql)
            .await
            .unwrap_or_else(|e| panic!("the engine rejected the probe:\n{}\n{e}", probe.sql))[0]
            .try_get_at(0)
            .unwrap()
            .unwrap();
        assert_eq!(n, want, "{why}");
    }

    // A revoke names a securable the same way, and fails on a missing one
    // the same way. An object target is declared, so it exists or this plan
    // creates it: no probe, and none wanted.
    let object = pbps_model::ChangeSet {
        changes: vec![pbps_model::PlannedChange::new(
            pbps_model::Change::Permission(pbps_model::GrantChange::Revoke {
                role: "reader".to_owned().into(),
                target: pbps_model::GrantTarget::Object(TableName::new("app", "t")),
                permissions: [pbps_model::Permission::Select].into_iter().collect(),
            }),
        )],
    };
    assert!(
        Mssql.fixture_preflight(&object).probes.is_empty(),
        "an object target carries no probe"
    );

    db.drop().await;
}

/// The MAX style-3 conversion path can overflow even for -255. Canonical
/// text comes from the engine, and must preserve each stored binary value.
#[tokio::test]
#[ignore = "needs a SQL Server; see scripts/live-tests.sh"]
async fn finite_floats_render_round_trip_and_keep_row_guards_effective() {
    use pbps_model::{DataMode, Row, RowKey, RowScope, TableData, Value};

    let mut db = TestDb::create("float_render").await;
    for base in ["real", "float"] {
        let name = TableName::new("dbo", base);
        db.conn
            .execute(&format!(
                "CREATE TABLE dbo.[{base}] (id int PRIMARY KEY, n {base} NULL);"
            ))
            .await
            .unwrap();
        let mut values = vec![
            "-255",
            "255",
            "-1",
            "1",
            "0",
            "-0",
            "0.1",
            "-0.1",
            "16777215",
            "16777216",
            "16777217",
            "1.000000059604644775390625",
            "1.00000011920928955078125",
        ];
        values.extend(if base == "float" {
            vec![
                "1.7976931348623157e308",
                "-1.7976931348623157e308",
                "2.2250738585072014e-308",
                "-2.2250738585072014e-308",
                "9007199254740991",
                "9007199254740992",
                "9007199254740993",
                "1.0000000000000002",
            ]
        } else {
            vec![
                "3.4028234663852886e38",
                "-3.4028234663852886e38",
                "1.1754943508222875e-38",
                "-1.1754943508222875e-38",
            ]
        });
        for (id, value) in values.iter().enumerate() {
            db.conn
                .execute(&format!(
                    "INSERT dbo.[{base}] VALUES ({id}, CONVERT({base}, '{value}'));"
                ))
                .await
                .unwrap();
        }
        db.conn
            .execute(&format!(
                "INSERT dbo.[{base}] VALUES ({}, NULL);",
                values.len()
            ))
            .await
            .unwrap();
        let engine = db.conn.query(&format!("SELECT CONVERT(nvarchar(99), id) AS id, CONVERT(nvarchar(99), n, 3) AS n, CASE WHEN n = CONVERT({base}, CONVERT(varchar(99), n, 3)) OR n IS NULL THEN 1 ELSE 0 END AS same FROM dbo.[{base}];")).await.unwrap();
        let mut table = Table::default();
        table
            .columns
            .insert("id".into(), Column::new(ty("int")).not_null());
        table.columns.insert("n".into(), Column::new(ty(base)));
        table.primary_key = Some(PrimaryKey {
            name: None,
            columns: vec!["id".into()],
            storage_parameters: Default::default(),
            filegroup: None,
        });
        table.data = Some(TableData {
            mode: DataMode::Exact,
            rows: engine
                .iter()
                .map(|row| {
                    assert_eq!(row.try_get::<i32>("same").unwrap(), Some(1));
                    let value = row
                        .try_get::<&str>("n")
                        .unwrap()
                        .map(|s| ("n".into(), Value::Text(s.into())));
                    (
                        RowKey::from(row.try_get::<&str>("id").unwrap().unwrap()),
                        value.into_iter().collect::<Row>(),
                    )
                })
                .collect(),
        });
        let mut declared = Schema::default();
        declared.tables.insert(name.clone(), table);
        let scopes = declared.data_scopes();
        let read = [(
            name.clone(),
            RowScope::Every {
                known: Default::default(),
            },
        )]
        .into_iter()
        .collect();
        let observed = pbps_mssql::catalog::read_rows(&mut db.conn, &declared, &read)
            .await
            .expect("all finite values render");
        let back = declared
            .clone()
            .with_observed_rows(&observed, &scopes, &declared)
            .unwrap();
        assert_eq!(back.tables[&name].data, declared.tables[&name].data);
        assert!(
            pbps_mssql::catalog::misspelt(&mut db.conn, &declared, &Default::default())
                .await
                .unwrap()
                .misspelt
                .is_empty()
        );

        let ids = mint_ids(&declared, &IdsFile::default(), &[]);
        let mut target = declared.clone();
        target
            .tables
            .get_mut(&name)
            .unwrap()
            .data
            .as_mut()
            .unwrap()
            .rows
            .remove(&RowKey::from("0"));
        let changes = plan(&declared, &ids, &target, &ids);
        // A changed stored value must still fail the deletion's stale guard.
        db.conn
            .execute(&format!("UPDATE dbo.[{base}] SET n=256 WHERE id=0;"))
            .await
            .unwrap();
        let error = try_apply(&mut db.conn, &changes).await.unwrap_err();
        assert!(error.contains("changed or deleted"), "{error}");
        db.conn
            .execute(&format!("UPDATE dbo.[{base}] SET n=-255 WHERE id=0;"))
            .await
            .unwrap();
        apply(&mut db.conn, &changes).await;
    }
    db.drop().await;
}

/// `money` and `smallmoney` hold four decimal places, and the default
/// conversion style renders two. Read that way, `1.0001` came back `1.00`:
/// `pull` wrote a declaration for a value the table does not hold, and
/// `verify` compared two truncations and called them equal. Measured here
/// rather than reasoned about (DECISIONS 115).
#[tokio::test]
#[ignore = "needs a SQL Server; see scripts/live-tests.sh"]
async fn money_reads_back_with_the_four_decimals_it_holds() {
    use pbps_model::{DataMode, Row, RowKey, RowScope, TableData, Value};

    let text = |s: &str| Value::Text(s.to_owned());
    let mut t = Table::default();
    t.columns
        .insert("id".into(), Column::new(ty("int")).not_null());
    t.columns
        .insert("m".into(), Column::new(ty("money")).not_null());
    t.columns
        .insert("sm".into(), Column::new(ty("smallmoney")).not_null());
    t.primary_key = Some(PrimaryKey {
        name: None,
        columns: vec!["id".into()],
        storage_parameters: Default::default(),
        filegroup: None,
    });
    // The engine's own spelling, which the spelling probe already forces a
    // declaration to use (101): four decimals, always.
    t.data = Some(TableData {
        mode: DataMode::Exact,
        rows: [(
            RowKey::from("1"),
            [("m".into(), text("1.0001")), ("sm".into(), text("2.5678"))]
                .into_iter()
                .collect::<Row>(),
        )]
        .into_iter()
        .collect(),
    });
    let name = TableName::new("dbo", "money_t");
    let mut declared = Schema::default();
    declared.tables.insert(name.clone(), t);
    let ids = mint_ids(&declared, &IdsFile::default(), &[]);

    let mut db = TestDb::create("money").await;
    apply(
        &mut db.conn,
        &plan(&Schema::default(), &IdsFile::default(), &declared, &ids),
    )
    .await;

    let scopes = declared.data_scopes();
    let read: std::collections::BTreeMap<TableName, RowScope> = scopes
        .iter()
        .map(|(n, s)| (n.clone(), s.rows_to_read()))
        .collect();
    let live = pbps_mssql::catalog::introspect(&mut db.conn)
        .await
        .expect("introspect")
        .schema;
    let observed = pbps_mssql::catalog::read_rows(&mut db.conn, &live, &read)
        .await
        .expect("read rows");
    let back = live
        .with_observed_rows(&observed, &scopes, &declared)
        .unwrap();
    let row = &back.tables[&name].data.as_ref().unwrap().rows[&RowKey::from("1")];
    let cell = |c: &str| {
        row.columns()
            .find(|(n, _)| n.raw() == c)
            .map(|(_, v)| v.clone())
    };
    // The fourth decimal survives. Under the default style these were
    // `1.00` and `2.57`, and the declaration above would have been silently
    // rewritten to them.
    assert_eq!(cell("m"), Some(text("1.0001")), "{row:?}");
    assert_eq!(cell("sm"), Some(text("2.5678")), "{row:?}");
    // Which is the property that matters: the read agrees with the
    // declaration, so the drift check has nothing to say.
    assert_eq!(back.tables[&name].data, declared.tables[&name].data);

    db.drop().await;
}

/// The catalog cannot tell `label: Unlabelled` from an omitted `label`, so
/// each side reads the cell in its own spelling — and a default the engine
/// would have to run (`NEXT VALUE FOR`, `SYSUTCDATETIME()`) is never put in
/// the read: the first is not even legal in a `CASE`, and both would run once
/// per row of a drift check. Measured here rather than reasoned about.
#[tokio::test]
#[ignore = "needs a SQL Server; see scripts/live-tests.sh"]
async fn an_explicit_default_stays_explicit_and_a_volatile_default_is_never_run() {
    use pbps_model::{DataMode, Row, RowKey, RowScope, TableData, Value};

    let text = |s: &str| Value::Text(s.to_owned());
    let mut t = Table::default();
    t.columns
        .insert("id".into(), Column::new(ty("int")).not_null());
    let mut label = Column::new(ty("nvarchar(50)")).not_null();
    label.value_source = pbps_model::ValueSource::Default("'Unlabelled'".to_owned());
    t.columns.insert("label".into(), label);
    let mut seq = Column::new(ty("int")).not_null();
    // In the engine's spelling, as every default has to be (§8.2): the
    // catalog stores `NEXT VALUE FOR [dbo].[seq]` whatever was written.
    seq.value_source = pbps_model::ValueSource::Default("NEXT VALUE FOR [dbo].[seq]".to_owned());
    t.columns.insert("seq".into(), seq);
    let mut stamp = Column::new(ty("datetime2")).not_null();
    stamp.value_source = pbps_model::ValueSource::Default("sysutcdatetime()".to_owned());
    t.columns.insert("stamp".into(), stamp);
    t.primary_key = Some(PrimaryKey {
        name: Some("pk_t".into()),
        columns: vec!["id".into()],
        storage_parameters: Default::default(),
        filegroup: None,
    });
    let rows = |cells: &[(&str, &[(&str, Value)])]| -> std::collections::BTreeMap<RowKey, Row> {
        cells
            .iter()
            .map(|(k, cs)| {
                (
                    RowKey::from(*k),
                    cs.iter()
                        .map(|(c, v)| ((*c).into(), v.clone()))
                        .collect::<Row>(),
                )
            })
            .collect()
    };
    t.data = Some(TableData {
        mode: DataMode::Exact,
        rows: rows(&[
            // Written explicitly, and equal to the default.
            ("1", &[("label", text("Unlabelled"))]),
            // Omitted: the default, whatever it is.
            ("2", &[]),
        ]),
    });
    let name = TableName::new("dbo", "t");
    let mut declared = Schema::default();
    declared.tables.insert(name.clone(), t);
    let ids = mint_ids(&declared, &IdsFile::default(), &[]);

    let mut db = TestDb::create("voldefault").await;
    db.conn
        .execute("CREATE SEQUENCE dbo.seq START WITH 100 INCREMENT BY 1;")
        .await
        .expect("sequence");
    apply(
        &mut db.conn,
        &plan(&Schema::default(), &IdsFile::default(), &declared, &ids),
    )
    .await;

    let scopes = declared.data_scopes();
    let read: std::collections::BTreeMap<TableName, RowScope> = scopes
        .iter()
        .map(|(n, s)| (n.clone(), s.rows_to_read()))
        .collect();
    let live = pbps_mssql::catalog::introspect(&mut db.conn)
        .await
        .expect("introspect")
        .schema;
    let observed = pbps_mssql::catalog::read_rows(&mut db.conn, &live, &read)
        .await
        .expect("a table with a NEXT VALUE FOR default reads back");

    // The sequence was consumed by the two inserts and by nothing else: a
    // read that evaluated the default would have advanced it further.
    let next: i32 = db
        .conn
        .query("SELECT CAST(current_value AS int) AS v FROM sys.sequences WHERE name = 'seq';")
        .await
        .expect("sequence state")[0]
        .try_get("v")
        .expect("v")
        .expect("v");
    assert_eq!(next, 101, "two inserts, no evaluation in the read");

    // As the declarations see it: what was declared is what comes back,
    // explicit `label` included, and the two volatile cells omitted.
    let as_declared = live
        .clone()
        .with_observed_rows(&observed, &scopes, &declared)
        .unwrap();
    assert_eq!(as_declared.tables[&name].data, declared.tables[&name].data);
    // As `pull` sees it, with no rows of its own: the label, which the
    // engine confirmed at its default, is omitted; the sequence value and
    // the stamp, whose defaults were never asked about, are kept — a
    // generated value is a value the block has to carry.
    let pulled = live
        .with_observed_rows(&observed, &scopes, &Schema::default())
        .unwrap();
    for (key, row) in &pulled.tables[&name].data.as_ref().unwrap().rows {
        let columns: Vec<&str> = row.columns().map(|(c, _)| c.raw()).collect();
        assert_eq!(columns, ["seq", "stamp"], "row {key}");
    }
    // And the differ, measured against the declared reading, has nothing to
    // say about the rows — which is the property the whole thing exists for.
    let cs = pbps_diff::diff_partial(
        pbps_diff::Side {
            schema: &as_declared,
            ids: &ids,
        },
        pbps_diff::Side {
            schema: &declared,
            ids: &ids,
        },
        &Mssql,
        &pbps_model::Hints::default(),
    );
    assert!(cs.errors.is_empty(), "{:?}", cs.errors);
    let rows_changed: Vec<String> = cs
        .changes
        .changes
        .iter()
        .filter(|p| p.change.table() == Some(&name))
        .map(|p| format!("{:?}", p.change))
        .collect();
    assert_eq!(rows_changed, Vec::<String>::new());

    db.drop().await;
}

/// The engine spells an `int` key `1`; the declaration wrote `01`. Whether
/// they name the same row is the engine's call (§8.2), and it has to be the
/// same call the DML makes with `WHERE [id] = N'01'` — so the read asks it,
/// and each side gets its rows back under its own spelling. Before this, an
/// `exact` block of `01` planned an insert of `01` and a delete of `1` on
/// every connected plan, and an `ensure` block could not find its row.
#[tokio::test]
#[ignore = "needs a SQL Server; see scripts/live-tests.sh"]
async fn a_declared_key_keeps_its_spelling_when_the_engine_spells_it_differently() {
    use pbps_model::{DataMode, Row, RowKey, RowScope, TableData, Value};

    let text = |s: &str| Value::Text(s.to_owned());
    let table_with = |mode: DataMode, keys: &[&str]| {
        let mut t = Table::default();
        t.columns
            .insert("id".into(), Column::new(ty("int")).not_null());
        t.columns
            .insert("label".into(), Column::new(ty("nvarchar(50)")).not_null());
        t.primary_key = Some(PrimaryKey {
            name: Some("pk_k".into()),
            columns: vec!["id".into()],
            storage_parameters: Default::default(),
            filegroup: None,
        });
        t.data = Some(TableData {
            mode,
            rows: keys
                .iter()
                .map(|k| {
                    (
                        RowKey::from(*k),
                        [("label".into(), text(&format!("row {k}")))]
                            .into_iter()
                            .collect::<Row>(),
                    )
                })
                .collect(),
        });
        t
    };
    let name = TableName::new("dbo", "k");
    let mut declared = Schema::default();
    declared
        .tables
        .insert(name.clone(), table_with(DataMode::Exact, &["01", "7"]));
    let ids = mint_ids(&declared, &IdsFile::default(), &[]);

    let mut db = TestDb::create("keyspelling").await;
    apply(
        &mut db.conn,
        &plan(&Schema::default(), &IdsFile::default(), &declared, &ids),
    )
    .await;

    let read_under = |schema: &Schema| {
        let scopes = schema.data_scopes();
        let read: std::collections::BTreeMap<TableName, RowScope> = scopes
            .iter()
            .map(|(n, s)| (n.clone(), s.rows_to_read()))
            .collect();
        (scopes, read)
    };
    let (scopes, read) = read_under(&declared);
    let live = pbps_mssql::catalog::introspect(&mut db.conn)
        .await
        .expect("introspect")
        .schema;
    let observed = pbps_mssql::catalog::read_rows(&mut db.conn, &live, &read)
        .await
        .expect("read rows");
    // The engine's spelling, and the alias the read asked about.
    let seen = &observed[&name];
    let keys: Vec<String> = seen.rows.keys().map(ToString::to_string).collect();
    assert_eq!(keys, ["1", "7"]);
    assert_eq!(seen.aliases[&RowKey::from("01")], RowKey::from("1"));

    // As declared: the declaration's own spelling, and nothing to plan.
    let as_declared = live
        .clone()
        .with_observed_rows(&observed, &scopes, &declared)
        .unwrap();
    assert_eq!(as_declared.tables[&name].data, declared.tables[&name].data);
    let cs = pbps_diff::diff_partial(
        pbps_diff::Side {
            schema: &as_declared,
            ids: &ids,
        },
        pbps_diff::Side {
            schema: &declared,
            ids: &ids,
        },
        &Mssql,
        &pbps_model::Hints::default(),
    );
    assert!(cs.errors.is_empty(), "{:?}", cs.errors);
    let rows_changed: Vec<String> = cs
        .changes
        .changes
        .iter()
        .filter(|p| p.change.table() == Some(&name))
        .map(|p| format!("{:?}", p.change))
        .collect();
    assert_eq!(rows_changed, Vec::<String>::new());

    // As `pull` sees it — a scope that spells no key — the engine's spelling.
    let unspelled: pbps_model::DataScopes = scopes
        .iter()
        .map(|(n, s)| {
            (
                n.clone(),
                pbps_model::DataScope {
                    mode: s.mode,
                    keys: Default::default(),
                },
            )
        })
        .collect();
    let pulled = live
        .clone()
        .with_observed_rows(&observed, &unspelled, &Schema::default())
        .unwrap();
    let keys: Vec<String> = pulled.tables[&name]
        .data
        .as_ref()
        .unwrap()
        .rows
        .keys()
        .map(ToString::to_string)
        .collect();
    assert_eq!(keys, ["1", "7"]);

    // An `ensure` block that names `01` finds its row through the alias.
    let mut ensured = Schema::default();
    ensured
        .tables
        .insert(name.clone(), table_with(DataMode::Ensure, &["01"]));
    let (scopes, read) = read_under(&ensured);
    let observed = pbps_mssql::catalog::read_rows(&mut db.conn, &live, &read)
        .await
        .expect("read rows");
    let as_ensured = live
        .with_observed_rows(&observed, &scopes, &ensured)
        .unwrap();
    assert_eq!(as_ensured.tables[&name].data, ensured.tables[&name].data);

    // The other half of what the offline note promises (issue #528). The
    // *spelling* is aliased — `01` above was read back as `1` and reported as
    // nothing — while the *conversion* is not: a key this `int` column cannot
    // read at all is what `plan --db` refuses, and the note may promise only
    // that. Measured beside the alias so the two cannot drift apart.
    let mut unconvertible = Schema::default();
    unconvertible
        .tables
        .insert(name.clone(), table_with(DataMode::Exact, &["nope"]));
    let found = pbps_mssql::catalog::misspelt(&mut db.conn, &unconvertible, &Default::default())
        .await
        .expect("read the spellings");
    let refused: Vec<String> = found
        .misspelt
        .iter()
        .filter(|m| m.column.is_none())
        .map(|m| m.key.to_string())
        .collect();
    assert_eq!(refused, ["nope"], "{found:?}");
    assert!(
        found.misspelt[0].canonical.is_none(),
        "the column could not read it at all: {found:?}"
    );

    db.drop().await;
}

#[tokio::test]
#[ignore = "needs a SQL Server; see scripts/live-tests.sh"]
async fn a_pinned_union_keeps_recorded_key_spelling_and_default_cells() {
    use pbps_model::{DataMode, DataScope, DataScopes, Row, RowKey, TableData, Value};

    let mut db = TestDb::create("preferred_key_spelling").await;
    db.conn.execute(
        "CREATE TABLE dbo.k (code varchar(20) COLLATE Latin1_General_100_CI_AS NOT NULL PRIMARY KEY, \
         label nvarchar(50) NOT NULL DEFAULT N'New'); INSERT dbo.k(code) VALUES ('new');",
    ).await.unwrap();
    let name = TableName::new("dbo", "k");
    let live = pbps_mssql::catalog::introspect(&mut db.conn)
        .await
        .unwrap()
        .schema;
    let explicit: Row = [("label".into(), Value::Text("New".into()))]
        .into_iter()
        .collect();
    let mut recorded = live.clone();
    recorded.tables.get_mut(&name).unwrap().data = Some(TableData {
        mode: DataMode::Exact,
        rows: [(RowKey::from("new"), explicit.clone())]
            .into_iter()
            .collect(),
    });
    let mut declared = live.clone();
    declared.tables.get_mut(&name).unwrap().data = Some(TableData {
        mode: DataMode::Exact,
        rows: [(RowKey::from("NEW"), Row::default())]
            .into_iter()
            .collect(),
    });
    let union = DataScope::of(recorded.tables[&name].data.as_ref().unwrap())
        .union(DataScope::of(declared.tables[&name].data.as_ref().unwrap()));
    let scopes: DataScopes = [(name.clone(), union.clone())].into_iter().collect();
    let read = [(name.clone(), union.rows_to_read())].into_iter().collect();
    let observed = pbps_mssql::catalog::read_rows(&mut db.conn, &live, &read)
        .await
        .unwrap();
    assert_eq!(
        observed[&name].aliases[&RowKey::from("NEW")],
        RowKey::from("new")
    );
    assert!(
        observed[&name].rows[&RowKey::from("new")]
            .at_default
            .contains("label")
    );
    let pinned = live
        .clone()
        .with_observed_rows(&observed, &scopes, &recorded)
        .unwrap();
    assert_eq!(pinned.tables[&name].data, recorded.tables[&name].data);
    let ids = mint_ids(&recorded, &IdsFile::default(), &[]);
    let checksum = pbps_model::plan::state_checksum(&pinned, &ids);
    assert_eq!(checksum, pbps_model::plan::state_checksum(&recorded, &ids));

    let base =
        pbps_model::data::plan_base(&live, &observed, &recorded.data_scopes(), &declared).unwrap();
    assert_eq!(base.tables[&name].data, declared.tables[&name].data);
    // A fresh read of the same union must reproduce the approved baseline.
    let reread = pbps_mssql::catalog::read_rows(&mut db.conn, &live, &read)
        .await
        .unwrap();
    let unchanged = live
        .clone()
        .with_observed_rows(&reread, &scopes, &recorded)
        .unwrap();
    assert_eq!(checksum, pbps_model::plan::state_checksum(&unchanged, &ids));
    // The reference determines spelling, never the observed value: real drift
    // must still move the checksum when the row now differs from its default.
    db.conn
        .execute("UPDATE dbo.k SET label = N'Changed' WHERE code = 'new'")
        .await
        .unwrap();
    let reread = pbps_mssql::catalog::read_rows(&mut db.conn, &live, &read)
        .await
        .unwrap();
    let changed = live
        .with_observed_rows(&reread, &scopes, &recorded)
        .unwrap();
    assert_ne!(checksum, pbps_model::plan::state_checksum(&changed, &ids));
    db.drop().await;
}

/// Roles against the engine (ADR-0005): the plan's `CREATE ROLE` and `GRANT`
/// are accepted, the catalog reads the role and its grants back exactly, a
/// hand-made `GRANT` and a `DENY` are seen for what they are, and a rename
/// goes through `ALTER ROLE ... WITH NAME` with the membership — the one thing
/// the declarations cannot restore — still attached afterwards.
#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn roles_and_grants_round_trip_and_a_rename_keeps_the_members() {
    use pbps_model::{GrantTarget, Permission, Role};

    let mut customer = Table::default();
    customer
        .columns
        .insert("id".into(), Column::new(ty("int")).not_null());
    customer.primary_key = Some(PrimaryKey {
        name: Some("pk_customer".into()),
        columns: vec!["id".into()],
        storage_parameters: Default::default(),
        filegroup: None,
    });
    let mut reader = Role::default();
    reader.grants.insert(
        GrantTarget::Object(TableName::new("dbo", "customer")),
        [Permission::Select, Permission::ViewDefinition]
            .into_iter()
            .collect(),
    );
    reader.grants.insert(
        GrantTarget::Schema("dbo".to_owned()),
        [Permission::Execute].into_iter().collect(),
    );
    let mut declared = Schema::default();
    declared
        .tables
        .insert(TableName::new("dbo", "customer"), customer);
    declared
        .roles
        .insert("app_reader".to_owned().into(), reader.clone());
    let ids = mint_ids(&declared, &IdsFile::default(), &[]);
    assert_eq!(ids.roles.len(), 1);

    let mut db = TestDb::create("roles").await;
    apply(
        &mut db.conn,
        &plan(&Schema::default(), &IdsFile::default(), &declared, &ids),
    )
    .await;

    let pulled = pbps_mssql::catalog::introspect(&mut db.conn)
        .await
        .expect("introspect");
    assert_eq!(pulled.warnings, Vec::<String>::new());
    assert_eq!(pulled.schema.roles.get("app_reader"), Some(&reader));
    // Scoped by the ids file, the live state is the declaration.
    let scoped = pbps_diff::scope(
        &pulled.schema,
        &ids,
        &Default::default(),
        &Default::default(),
    );
    assert_eq!(scoped.schema.roles, declared.roles);
    assert!(
        scoped.unmanaged_roles.is_empty(),
        "{:?}",
        scoped.unmanaged_roles
    );

    // Hand edits: a grant nobody declared, and a DENY, which is not modelled
    // and must be reported rather than folded into anything.
    db.conn
        .execute(
            "GRANT INSERT ON OBJECT::dbo.customer TO app_reader;\n\
             DENY DELETE ON OBJECT::dbo.customer TO app_reader;\n\
             GRANT UPDATE ON OBJECT::dbo.customer TO app_reader WITH GRANT OPTION;\n\
             GRANT CREATE TABLE TO app_reader;",
        )
        .await
        .expect("hand edits");
    let again = pbps_mssql::catalog::introspect(&mut db.conn)
        .await
        .expect("introspect");
    // A database-level grant is class 0 in the catalog, which the read once
    // filtered out before anything could report it; measured here as the
    // engine records it (DECISIONS 105).
    assert!(
        again
            .unexpressible
            .iter()
            .any(|u| u.role == "app_reader".into()
                && u.what.contains("CREATE TABLE on the database")),
        "{:?}",
        again.unexpressible
    );
    // The DENY is not a warning: a managed role that gained one has changed,
    // and the sets that remain would compare equal (DECISIONS 97).
    assert!(
        again
            .unexpressible
            .iter()
            .any(|u| u.role == "app_reader".into() && u.what.contains("DENY DELETE")),
        "{:?}",
        again.unexpressible
    );
    // WITH GRANT OPTION is wider than any grant a declaration can spell: it
    // is not folded into the set (that read a widened role as clean) and it
    // is reported as unexpressible, where a drift check has to see it
    // (DECISIONS 95). The catalog spells the state `W`; measured here.
    assert!(
        again
            .unexpressible
            .iter()
            .any(|u| u.role == "app_reader".into()
                && u.what.contains("UPDATE")
                && u.what.contains("WITH GRANT OPTION")),
        "{:?}",
        again.unexpressible
    );
    assert!(
        !again.schema.roles["app_reader"]
            .grants
            .get(&"dbo.customer".parse().unwrap())
            .is_some_and(|g| g.contains(&Permission::Update)),
        "the widened grant must not read as the plain one"
    );
    let live = pbps_diff::scope(
        &again.schema,
        &ids,
        &Default::default(),
        &Default::default(),
    )
    .schema;
    let drift = pbps_diff::diff_partial(
        pbps_diff::Side {
            schema: &scoped.schema,
            ids: &ids,
        },
        pbps_diff::Side {
            schema: &live,
            ids: &pbps_diff::observed_ids(&live, &ids),
        },
        &Mssql,
        &pbps_model::Hints::default(),
    );
    assert!(drift.errors.is_empty(), "{:?}", drift.errors);
    let described: Vec<String> = drift
        .changes
        .changes
        .iter()
        .map(|p| format!("{:?}", p.change))
        .collect();
    assert_eq!(described.len(), 1, "{described:?}");
    assert!(
        described[0].starts_with("Grant") && described[0].contains("Insert"),
        "{described:?}"
    );

    // Membership is the environment's own. A user without a login is enough
    // to hold it, and it has to survive the rename.
    db.conn
        .execute(
            "CREATE USER pbps_member WITHOUT LOGIN;\n\
             ALTER ROLE app_reader ADD MEMBER pbps_member;",
        )
        .await
        .expect("a member");
    let mut renamed = declared.clone();
    let role = renamed.roles.remove("app_reader").unwrap();
    renamed.roles.insert("reader".to_owned().into(), role);
    let renamed_ids = mint_ids(
        &renamed,
        &ids,
        &[Intent::RenameRole {
            from: "app_reader".to_owned().into(),
            to: "reader".to_owned().into(),
        }],
    );
    assert_eq!(renamed_ids.roles, {
        let mut r = ids.roles.clone();
        for v in r.values_mut() {
            *v = "reader".to_owned().into();
        }
        r
    });
    let cs = plan(&scoped.schema, &ids, &renamed, &renamed_ids);
    let statements: Vec<String> = cs
        .changes
        .iter()
        .flat_map(|p| Mssql.fixture_emit(&p.change, p.strategy).expect("emit"))
        .map(|s| s.sql)
        .collect();
    assert_eq!(
        statements,
        ["ALTER ROLE [app_reader] WITH NAME = [reader];"],
        "a rename is one ALTER, never a drop"
    );
    apply(&mut db.conn, &cs).await;
    let members = db
        .conn
        .query(
            "SELECT COUNT(*) FROM sys.database_role_members rm \
             JOIN sys.database_principals r ON r.principal_id = rm.role_principal_id \
             JOIN sys.database_principals m ON m.principal_id = rm.member_principal_id \
             WHERE r.name = 'reader' AND m.name = 'pbps_member';",
        )
        .await
        .expect("members");
    let n: i32 = members[0].try_get_at(0).unwrap().unwrap();
    assert_eq!(n, 1, "the member must still hold the renamed role");

    // Dropping the role while it has a member: the connected plan lists the
    // member and removes it first, and the engine then accepts the drop.
    let found = pbps_mssql::catalog::role_members(&mut db.conn)
        .await
        .expect("members");
    assert_eq!(found.get("reader"), Some(&vec!["pbps_member".into()]));
    let drop = pbps_model::ChangeSet {
        changes: vec![pbps_model::PlannedChange::new(pbps_model::Change::Role(
            pbps_model::RoleChange::DropRole {
                uid: renamed_ids.roles.keys().next().unwrap().clone(),
                name: "reader".to_owned().into(),
                members: found["reader"].clone(),
            },
        ))],
    };
    apply(&mut db.conn, &drop).await;
    let left = db
        .conn
        .query("SELECT COUNT(*) FROM sys.database_principals WHERE name = 'reader';")
        .await
        .expect("query");
    let n: i32 = left[0].try_get_at(0).unwrap().unwrap();
    assert_eq!(n, 0, "the role is gone");
    // The negative case, against the engine: without the members listed the
    // drop is refused, which is the failure the listing exists to avoid.
    db.conn
        .execute("CREATE ROLE stuck; ALTER ROLE stuck ADD MEMBER pbps_member;")
        .await
        .expect("a role with a member");
    assert!(
        db.conn.execute("DROP ROLE stuck;").await.is_err(),
        "the engine must refuse to drop a role that has members"
    );

    // The permission rule `validate` applies is the engine's, measured here
    // on the pair the rule exists for (DECISIONS 89): a table is not
    // executed, and the engine says so with Msg 4606 rather than by ignoring
    // it — a staged apply would have committed everything before this.
    db.conn
        .execute("CREATE ROLE perm_probe;")
        .await
        .expect("a role to grant to");
    let refused = db
        .conn
        .execute("GRANT EXECUTE ON dbo.customer TO perm_probe;")
        .await;
    assert!(
        refused.is_err(),
        "the engine must refuse EXECUTE on a table: {refused:?}"
    );
    db.conn
        .execute("GRANT SELECT ON dbo.customer TO perm_probe; DROP ROLE perm_probe;")
        .await
        .expect("the permission a table does take");

    // Ownership is the other thing the engine refuses to drop a role over,
    // and the plan has to see it before anything runs.
    db.conn
        .execute("CREATE ROLE owner_role; EXEC('CREATE SCHEMA owned AUTHORIZATION owner_role');")
        .await
        .expect("a role that owns a schema");
    let owned = pbps_mssql::catalog::role_owned_securables(&mut db.conn)
        .await
        .expect("owned securables");
    assert_eq!(
        owned.get("owner_role"),
        Some(&vec!["SCHEMA::owned".to_owned()])
    );
    assert_eq!(
        owned.get("stuck"),
        None,
        "owning nothing is absent, not empty"
    );
    assert!(
        db.conn.execute("DROP ROLE owner_role;").await.is_err(),
        "the engine must refuse to drop a role that owns a schema"
    );
    // A schema is one class of many. The first list named the ones that
    // came to mind and missed a role that owns another role; the check now
    // covers every class the catalog records an owner for (DECISIONS 88),
    // and three of them are measured here — the one that was missed, a
    // Service Broker object, and a schema-scoped one whose owner is only
    // recorded when it differs from the schema's.
    db.conn
        .execute(
            "CREATE ROLE owned_role AUTHORIZATION owner_role; \
             CREATE MESSAGE TYPE owned_mt AUTHORIZATION owner_role VALIDATION = NONE; \
             CREATE XML SCHEMA COLLECTION owned_xsc AS \
             N'<schema xmlns=\"http://www.w3.org/2001/XMLSchema\" targetNamespace=\"urn:x\">\
             <element name=\"r\" type=\"string\"/></schema>'; \
             ALTER AUTHORIZATION ON XML SCHEMA COLLECTION::dbo.owned_xsc TO owner_role;",
        )
        .await
        .expect("a role that owns a role, a message type and an XML schema collection");
    let owned = pbps_mssql::catalog::role_owned_securables(&mut db.conn)
        .await
        .expect("owned securables");
    assert_eq!(
        owned.get("owner_role"),
        Some(&vec![
            "MESSAGE TYPE::owned_mt".to_owned(),
            "ROLE::owned_role".to_owned(),
            "SCHEMA::owned".to_owned(),
            "XML SCHEMA COLLECTION::dbo.owned_xsc".to_owned(),
        ])
    );
    // The negative case, against the engine: with everything but the role
    // handed back, owning a role alone still blocks the drop — and handing
    // that back too is what lets it through, so the list was the whole
    // reason.
    db.conn
        .execute(
            "ALTER AUTHORIZATION ON SCHEMA::owned TO dbo; \
             ALTER AUTHORIZATION ON MESSAGE TYPE::owned_mt TO dbo; \
             ALTER AUTHORIZATION ON XML SCHEMA COLLECTION::dbo.owned_xsc TO dbo;",
        )
        .await
        .expect("ownership moved back");
    assert!(
        db.conn.execute("DROP ROLE owner_role;").await.is_err(),
        "the engine must refuse to drop a role that owns another role"
    );
    db.conn
        .execute("ALTER AUTHORIZATION ON ROLE::owned_role TO dbo; DROP ROLE owner_role;")
        .await
        .expect("a role that owns nothing can be dropped");

    db.drop().await;
}

#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn recorded_last_table_keeps_its_schema_in_the_readiness_check() {
    let mut db = TestDb::create("doctorrecordedtable").await;
    db.conn.execute("EXEC('CREATE SCHEMA legacy'); CREATE TABLE legacy.t (id int NOT NULL); CREATE USER deployer WITHOUT LOGIN; GRANT VIEW DEFINITION TO deployer;").await.unwrap();
    pbps_mssql::state::ensure_tables(&mut db.conn)
        .await
        .unwrap();
    db.conn
        .execute("GRANT SELECT ON SCHEMA::dbo TO deployer;")
        .await
        .unwrap();
    let mut recorded = Schema::default();
    recorded
        .tables
        .insert(TableName::new("legacy", "t"), Table::default());
    pbps_mssql::state::record(
        &mut db.conn,
        &StateSnapshot::new(
            pbps_model::StateKind::Apply,
            "mssql",
            recorded,
            IdsFile::default(),
            "live-test",
        ),
    )
    .await
    .unwrap();

    db.conn
        .execute("EXECUTE AS USER = 'deployer';")
        .await
        .unwrap();
    let held = pbps_mssql::doctor::permissions(
        &mut db.conn,
        &[],
        &[],
        &Default::default(),
        &Default::default(),
        &Default::default(),
        &Default::default(),
        &pbps_model::IdsFile::default(),
    )
    .await
    .unwrap();
    db.conn.execute("REVERT;").await.unwrap();
    assert!(
        pbps_mssql::doctor::missing(&held)
            .iter()
            .any(|gap| gap.permission == "ALTER" && gap.securable() == "SCHEMA::[legacy]"),
        "{held:?}"
    );
    assert!(held.absent_schemas.is_empty());

    // Once the last table's drop is recorded, its surviving schema is no
    // longer managed and must not keep demanding ALTER forever.
    db.conn.execute("DROP TABLE legacy.t;").await.unwrap();
    let mut ids = IdsFile::default();
    ids.tombstones.insert(
        "t_aaaaaa".parse().unwrap(),
        pbps_model::Tombstone {
            require: None,
            was: "legacy.t".to_owned(),
            dropped_at: "2026-01-01".to_owned(),
            reason: "retired".to_owned(),
            operator: "live-test".to_owned(),
        },
    );
    pbps_mssql::state::record(
        &mut db.conn,
        &StateSnapshot::new(
            pbps_model::StateKind::Apply,
            "mssql",
            Schema::default(),
            ids,
            "live-test",
        ),
    )
    .await
    .unwrap();
    db.conn
        .execute("EXECUTE AS USER = 'deployer';")
        .await
        .unwrap();
    let held = pbps_mssql::doctor::permissions(
        &mut db.conn,
        &[],
        &[],
        &Default::default(),
        &Default::default(),
        &Default::default(),
        &Default::default(),
        &pbps_model::IdsFile::default(),
    )
    .await
    .unwrap();
    db.conn.execute("REVERT;").await.unwrap();
    assert!(!held.schemas.contains_key("legacy"), "{held:?}");
    assert!(
        !held.schemas.contains_key("dbo"),
        "ledger schema alone is not managed"
    );
    db.drop().await;
}

/// `doctor` and roles (ADR-0005): a least-privilege login that can deploy
/// tables is not ready to deploy a role — and the gaps are reported where the
/// grants have to go, at the database for the role itself and on the securable
/// for the `GRANT`. Only a real `HAS_PERMS_BY_NAME` can say whether `CONTROL`
/// at object scope is answered the way this code expects.
#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn the_readiness_check_asks_for_role_permissions_only_where_a_role_is_granted() {
    let mut db = TestDb::create("doctorrole").await;
    let login = format!("pbps_lr_{}", std::process::id());
    let password = "pbpsLeastPrivilege!1";
    db.conn
        .execute(&format!(
            "USE master; \
             IF SUSER_ID('{login}') IS NOT NULL DROP LOGIN [{login}]; \
             CREATE LOGIN [{login}] WITH PASSWORD = '{password}', CHECK_POLICY = OFF;"
        ))
        .await
        .expect("create login");
    db.conn
        .execute(&format!(
            "USE [{0}]; \
             CREATE TABLE dbo.customer (id int NOT NULL PRIMARY KEY); \
             CREATE USER [{login}] FOR LOGIN [{login}]; \
             GRANT VIEW DEFINITION, SELECT, INSERT, DELETE, ALTER, REFERENCES \
             ON SCHEMA::dbo TO [{login}]; \
             GRANT CREATE TABLE, CREATE VIEW, CREATE PROCEDURE, CREATE FUNCTION TO [{login}]; \
             GRANT SELECT ON sys.sql_expression_dependencies TO [{login}];",
            db.name
        ))
        .await
        .expect("grant");

    let base = conn_str();
    let as_login = base
        .split(';')
        .filter(|p| {
            let k = p
                .split('=')
                .next()
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase();
            !matches!(
                k.as_str(),
                "user id" | "uid" | "password" | "pwd" | "database"
            )
        })
        .collect::<Vec<_>>()
        .join(";");
    let as_login = format!(
        "{as_login};User Id={login};Password={password};Database={}",
        db.name
    );
    let mut lp = connect_live(&as_login).await.expect("connect as the login");

    // The control: with no role declared, this account is ready.
    let held = pbps_mssql::doctor::permissions(
        &mut lp,
        &[],
        &["dbo".to_owned()],
        &Default::default(),
        &pbps_mssql::doctor::GrantTargets::default(),
        &pbps_mssql::doctor::DataTables::new(),
        &Default::default(),
        &pbps_model::IdsFile::default(),
    )
    .await
    .expect("read permissions");
    assert!(
        pbps_mssql::doctor::missing(&held).is_empty(),
        "{:?}",
        pbps_mssql::doctor::missing(&held)
    );

    // With a role granted on the table and on the schema: three gaps, each
    // where the grant has to go.
    let targets = pbps_mssql::doctor::GrantTargets {
        permissions: Default::default(),
        objects: vec!["dbo.customer".parse().unwrap()],
        schemas: vec!["dbo".to_owned()],
        roles: vec![],
        ..Default::default()
    };
    let held = pbps_mssql::doctor::permissions(
        &mut lp,
        &[],
        &["dbo".to_owned()],
        &Default::default(),
        &targets,
        &pbps_mssql::doctor::DataTables::new(),
        &Default::default(),
        &pbps_model::IdsFile::default(),
    )
    .await
    .expect("read permissions");
    let gaps = pbps_mssql::doctor::missing(&held);
    let mut where_missing: Vec<String> = gaps
        .iter()
        .map(|g| format!("{} on {}", g.permission, g.securable()))
        .collect();
    where_missing.sort();
    assert_eq!(
        where_missing,
        [
            "ALTER ANY ROLE on the database",
            "CONTROL on OBJECT::[dbo].[customer]",
            "CONTROL on SCHEMA::[dbo]",
            "CREATE ROLE on the database",
        ],
        "{gaps:?}"
    );

    // A managed role that holds a grant the declarations no longer name: the
    // next plan revokes it, so the securable it is on is asked about too —
    // in another schema, so the schema-scoped CONTROL below does not cover
    // it by accident.
    // `CREATE SCHEMA` has to be a batch of its own.
    db.conn
        .execute(&format!(
            "USE [{0}]; EXEC('CREATE SCHEMA legacy');",
            db.name
        ))
        .await
        .expect("a schema outside the declarations");
    db.conn
        .execute(&format!(
            "USE [{0}]; \
             CREATE TABLE legacy.archive (id int NOT NULL PRIMARY KEY); \
             CREATE ROLE app_reader; \
             GRANT SELECT ON legacy.archive TO app_reader; \
             GRANT SELECT ON SCHEMA::legacy TO app_reader;",
            db.name
        ))
        .await
        .expect("a role with a grant outside the declarations");
    // The login cannot see `app_reader`'s grants in the catalog — metadata
    // visibility hides a securable from an account with no permission on it,
    // which is exactly the account being checked — so the recorded state is
    // where the check has to read them from.
    let mut recorded = Schema::default();
    let mut app_reader = pbps_model::Role::default();
    app_reader.grants.insert(
        pbps_model::GrantTarget::Object(TableName::new("legacy", "archive")),
        [pbps_model::Permission::Select].into_iter().collect(),
    );
    app_reader.grants.insert(
        pbps_model::GrantTarget::Schema("legacy".to_owned()),
        [pbps_model::Permission::Select].into_iter().collect(),
    );
    recorded
        .roles
        .insert("app_reader".to_owned().into(), app_reader);
    pbps_mssql::state::ensure_tables(&mut db.conn)
        .await
        .expect("ledger");
    pbps_mssql::state::record(
        &mut db.conn,
        &StateSnapshot::new(
            pbps_model::StateKind::Apply,
            "mssql",
            recorded,
            IdsFile::default(),
            "live-test",
        ),
    )
    .await
    .expect("record the state with the role");
    let managed = pbps_mssql::doctor::GrantTargets {
        permissions: Default::default(),
        roles: vec!["app_reader".to_owned().into()],
        ..targets.clone()
    };
    let held = pbps_mssql::doctor::permissions(
        &mut lp,
        &[],
        &["dbo".to_owned()],
        &Default::default(),
        &managed,
        &pbps_mssql::doctor::DataTables::new(),
        &Default::default(),
        &pbps_model::IdsFile::default(),
    )
    .await
    .expect("read permissions");
    let gaps = pbps_mssql::doctor::missing(&held);
    let mut where_missing: Vec<String> = gaps
        .iter()
        .map(|g| format!("{} on {}", g.permission, g.securable()))
        .collect();
    where_missing.sort();
    assert_eq!(
        where_missing,
        [
            "ALTER ANY ROLE on the database",
            "CONTROL on OBJECT::[dbo].[customer]",
            "CONTROL on OBJECT::[legacy].[archive]",
            "CONTROL on SCHEMA::[dbo]",
            "CONTROL on SCHEMA::[legacy]",
            "CREATE ROLE on the database",
        ],
        "{gaps:?}"
    );

    // A schema a role is granted on that the database does not have is
    // reported as absent, not silently unasked: the GRANT would fail.
    let nowhere = pbps_mssql::doctor::GrantTargets {
        permissions: Default::default(),
        schemas: vec!["dbo".to_owned(), "nowhere".to_owned()],
        ..targets.clone()
    };
    let held = pbps_mssql::doctor::permissions(
        &mut lp,
        &[],
        &["dbo".to_owned()],
        &Default::default(),
        &nowhere,
        &pbps_mssql::doctor::DataTables::new(),
        &Default::default(),
        &pbps_model::IdsFile::default(),
    )
    .await
    .expect("read permissions");
    assert_eq!(
        held.absent_schemas.iter().cloned().collect::<Vec<_>>(),
        ["nowhere"]
    );

    // Granted exactly what the gaps name, the account is ready — and CONTROL
    // on the schema covers the object inside it, which is the inheritance
    // `HAS_PERMS_BY_NAME` has to account for.
    db.conn
        .execute(&format!(
            "USE [{0}]; \
             GRANT CREATE ROLE, ALTER ANY ROLE TO [{login}]; \
             GRANT CONTROL ON SCHEMA::dbo TO [{login}]; \
             GRANT CONTROL ON SCHEMA::legacy TO [{login}];",
            db.name
        ))
        .await
        .expect("grant the role permissions");
    let held = pbps_mssql::doctor::permissions(
        &mut lp,
        &[],
        &["dbo".to_owned()],
        &Default::default(),
        &managed,
        &pbps_mssql::doctor::DataTables::new(),
        &Default::default(),
        &pbps_model::IdsFile::default(),
    )
    .await
    .expect("read permissions");
    assert!(
        pbps_mssql::doctor::missing(&held).is_empty(),
        "{:?}",
        pbps_mssql::doctor::missing(&held)
    );

    drop(lp);
    db.drop().await;
    drop_login(&login).await;
}

/// A revision that retypes a column *and* changes one of its declared rows
/// still holds that row to what the plan recorded (DECISIONS 149).
///
/// Only a live server can answer this. `AlterColumnType` sorts before every
/// row change, so by the time the `UPDATE` or `DELETE` runs the column holds
/// the value the engine converted, and the recorded text is the old type's
/// spelling of it. 146 read that as "neither type can compare it" and dropped
/// the predicate — which dropped the stale-row guard on exactly the cell a
/// concurrent session is most likely to have moved. The predicate now asks the
/// engine to run the same conversion on the recorded text, and what has to be
/// measured is that the answer matches for an untouched row and does not for
/// an edited one, across the renderings that carry a style.
#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn a_row_write_across_a_retyped_column_still_holds_the_recorded_row() {
    use pbps_model::{DataMode, Row, RowKey, TableData, Value};

    fn rows(rows: &[(&str, &[(&str, Value)])]) -> std::collections::BTreeMap<RowKey, Row> {
        rows.iter()
            .map(|(k, cells)| {
                (
                    RowKey::from(*k),
                    cells
                        .iter()
                        .map(|(c, v)| ((*c).into(), v.clone()))
                        .collect::<Row>(),
                )
            })
            .collect()
    }
    let text = |s: &str| Value::Text(s.to_owned());

    // `pct` is `decimal(5,2)` and `since` a `varchar(10)`: two renderings that
    // need a style to come back, and two conversions that lose something.
    let table = |pct: &str, since: &str, rs: &[(&str, &[(&str, Value)])]| {
        let mut t = Table::default();
        t.columns
            .insert("code".into(), Column::new(ty("varchar(20)")).not_null());
        t.columns.insert("pct".into(), Column::new(ty(pct)));
        t.columns.insert("since".into(), Column::new(ty(since)));
        t.columns
            .insert("note".into(), Column::new(ty("nvarchar(50)")));
        t.primary_key = Some(PrimaryKey {
            name: None,
            columns: vec!["code".into()],
            storage_parameters: Default::default(),
            filegroup: None,
        });
        t.data = Some(TableData {
            mode: DataMode::Exact,
            rows: rows(rs),
        });
        let mut s = Schema::default();
        s.tables.insert(TableName::new("dbo", "t"), t);
        s
    };

    let first = table(
        "decimal(5,2)",
        "varchar(10)",
        &[
            (
                "keep",
                &[
                    ("pct", text("1.50")),
                    ("since", text("2026-09-03")),
                    ("note", text("first")),
                ],
            ),
            (
                "drop",
                &[
                    ("pct", text("2.75")),
                    ("since", text("2026-09-01")),
                    ("note", text("doomed")),
                ],
            ),
        ],
    );
    let ids = mint_ids(&first, &IdsFile::default(), &[]);

    let mut db = TestDb::create("retyped_row").await;
    apply(
        &mut db.conn,
        &plan(&Schema::default(), &IdsFile::default(), &first, &ids),
    )
    .await;

    // The second revision does all three at once: retype both columns, change
    // `keep`'s note, and stop declaring `drop`.
    let second = table(
        "int",
        "date",
        &[(
            "keep",
            &[
                ("pct", text("1")),
                ("since", text("2026-09-03")),
                ("note", text("second")),
            ],
        )],
    );
    let second_ids = mint_ids(&second, &ids, &[]);
    let changes = plan(&first, &ids, &second, &second_ids);

    async fn one(conn: &mut Conn, sql: &str) -> i32 {
        let rows = conn
            .query(sql)
            .await
            .unwrap_or_else(|e| panic!("the engine rejected:\n{sql}\n{e}"));
        rows[0].try_get_at(0).unwrap().unwrap()
    }

    // A cell another session moves after the plan was read, on the column the
    // plan retypes, in the row the plan updates and in the row it deletes.
    // Under 146 both went through: the `ALTER` converted the new value and the
    // row change overwrote or removed it with nothing saying so.
    for (key, column, edit) in [
        ("keep", "pct", "pct = 9.25"),
        ("keep", "since", "since = '2026-01-01'"),
        ("drop", "pct", "pct = 9.25"),
        ("drop", "since", "since = '2026-01-01'"),
    ] {
        db.conn
            .execute(&format!("UPDATE dbo.t SET {edit} WHERE code = '{key}';"))
            .await
            .expect("a hand edit after the plan");
        let err = try_apply(&mut db.conn, &changes)
            .await
            .expect_err("the row is not as the plan recorded it");
        assert!(
            err.contains(&format!("dbo.t row `{key}` is not as the plan recorded it")),
            "a {column} edit under a retyped column was not seen:\n{err}"
        );
        assert_eq!(
            one(
                &mut db.conn,
                "SELECT COUNT(*) FROM dbo.t WHERE code = 'drop';"
            )
            .await,
            1,
            "nothing of the plan stays after the refusal"
        );
        // Put it back the way the plan recorded it, in the type the column
        // still has, so the next case starts from the reviewed baseline.
        db.conn
            .execute(
                "UPDATE dbo.t SET pct = 1.50, since = '2026-09-03' WHERE code = 'keep';\n\
                 UPDATE dbo.t SET pct = 2.75, since = '2026-09-01' WHERE code = 'drop';",
            )
            .await
            .expect("the edits undone");
    }

    // And with the rows as the plan recorded them, the same plan goes through:
    // the conversion the predicate asks for is the one the `ALTER` ran, so an
    // untouched row still matches after it.
    try_apply(&mut db.conn, &changes)
        .await
        .expect("the rows are as the plan recorded them");
    assert_eq!(
        one(
            &mut db.conn,
            "SELECT COUNT(*) FROM dbo.t WHERE code = 'keep' AND pct = 1 \
             AND since = '2026-09-03' AND note = N'second';"
        )
        .await,
        1,
        "the update must have run against the converted row"
    );
    assert_eq!(
        one(
            &mut db.conn,
            "SELECT COUNT(*) FROM dbo.t WHERE code = 'drop';"
        )
        .await,
        0,
        "the undeclared row must have been deleted"
    );

    db.drop().await;
}

/// A plan that repairs the data and *then* adds the foreign key is a plan the
/// engine accepts, and the probe must agree with it (DECISIONS 151).
///
/// The probe reads the tables before a statement has run, and
/// `AddForeignKey` sorts after every row change — so a probe built from what
/// is stored answers about a state that will not exist. Only a live server can
/// settle both halves at once: that the query the probe now writes runs, and
/// that its count is the number of rows the `ALTER TABLE ... ADD CONSTRAINT`
/// actually refuses when the plan's own row changes have gone first.
#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn a_new_foreign_key_is_probed_against_the_rows_the_plan_will_leave() {
    use pbps_model::ColumnChange;
    use pbps_model::ConstraintChange;
    use pbps_model::RowChange;
    use pbps_model::TableChange;
    use pbps_model::{Cell, Change, ChangeSet, PlannedChange, RowKey, Value};

    let mut db = TestDb::create("fkprobe").await;
    db.conn
        .execute(
            "CREATE TABLE dbo.region (code varchar(10) NOT NULL CONSTRAINT pk_region PRIMARY KEY);
             CREATE TABLE dbo.customer (
                 code varchar(10) NOT NULL CONSTRAINT pk_customer PRIMARY KEY,
                 region_code varchar(10) NULL
             );
             INSERT INTO dbo.region VALUES ('here');
             INSERT INTO dbo.customer VALUES
                 ('stays',    'here'),
                 ('arriving', 'eu'),
                 ('repaired', 'nowhere'),
                 ('doomed',   'nowhere'),
                 ('exempt',   NULL);",
        )
        .await
        .expect("seed");

    let fk = Change::Constraint(ConstraintChange::AddForeignKey {
        table: TableName::new("dbo", "customer"),
        name: "fk_customer_region".into(),
        constraint: Box::new(pbps_model::ForeignKey {
            columns: vec!["region_code".into()],
            references_table: TableName::new("dbo", "region"),
            references_columns: vec!["code".into()],
            on_delete: ReferentialAction::NoAction,
            on_update: ReferentialAction::NoAction,
        }),
    });
    let text = |s: &str| Cell::Value(Value::Text(s.to_owned()));

    // The three repairs the plan makes before the constraint is created: the
    // missing parent arrives, one orphan is pointed at it, and one goes.
    let repairs = vec![
        PlannedChange::new(Change::Row(RowChange::InsertRow {
            table: TableName::new("dbo", "region"),
            key_column: "code".into(),
            identity_key: false,
            key: RowKey::from("eu"),
            row: pbps_model::Row::default(),
            defaults: Default::default(),
            types: Default::default(),
        })),
        PlannedChange::new(Change::Row(RowChange::UpdateRow {
            table: TableName::new("dbo", "customer"),
            key_column: "code".into(),
            key: RowKey::from("repaired"),
            columns: [("region_code".into(), (text("nowhere"), text("here")))]
                .into_iter()
                .collect(),
            unchanged: Default::default(),
            types: Default::default(),
            after_types: Default::default(),
            key_type: None,
        })),
        PlannedChange::new(Change::Row(RowChange::DeleteRow {
            table: TableName::new("dbo", "customer"),
            key_column: "code".into(),
            key: RowKey::from("doomed"),
            cause: pbps_model::change::DeleteCause::Undeclared,
            dropped: Default::default(),
            row: Default::default(),
            types: Default::default(),
            after_types: Default::default(),
            key_type: None,
        })),
    ];

    async fn count(conn: &mut Conn, cs: &ChangeSet) -> i32 {
        let probes = Mssql.fixture_preflight(cs).probes;
        let probe = probes
            .iter()
            .find(|p| p.description.contains("parent"))
            .unwrap_or_else(|| panic!("no foreign-key probe in {probes:?}"));
        let rows = conn
            .query(&probe.sql)
            .await
            .unwrap_or_else(|e| panic!("the engine rejected a probe:\n{}\n{e}", probe.sql));
        rows[0].try_get_at(0).unwrap().unwrap()
    }

    // The constraint alone, against the data as it stands: three orphans.
    // `exempt` is NULL and the rule lets it through.
    let alone = ChangeSet {
        changes: vec![PlannedChange::new(fk.clone())],
    };
    assert_eq!(count(&mut db.conn, &alone).await, 3);

    // The same constraint in the plan that repairs the data first: none. This
    // is the count that used to be 3, refusing a plan the engine accepts.
    let mut whole = repairs.clone();
    whole.push(PlannedChange::new(fk.clone()));
    let whole = ChangeSet { changes: whole };
    assert_eq!(
        count(&mut db.conn, &whole).await,
        0,
        "a plan that repairs its own orphans must not be refused"
    );

    // And the engine agrees, which is the only thing that settles it: run the
    // plan's own statements in order and the constraint is created.
    apply(&mut db.conn, &whole).await;
    assert_eq!(count(&mut db.conn, &alone).await, 0, "the data is repaired");

    // The other direction, on the repaired table: a child row the plan itself
    // inserts, pointing nowhere, is counted — where a probe reading only what
    // is stored sees an empty table's worth of nothing.
    db.conn
        .execute("ALTER TABLE dbo.customer DROP CONSTRAINT fk_customer_region;")
        .await
        .expect("drop the constraint");
    let orphan_arriving = ChangeSet {
        changes: vec![
            PlannedChange::new(Change::Row(RowChange::InsertRow {
                table: TableName::new("dbo", "customer"),
                key_column: "code".into(),
                identity_key: false,
                key: RowKey::from("newcomer"),
                row: [("region_code".into(), Value::Text("mars".into()))]
                    .into_iter()
                    .collect(),
                defaults: Default::default(),
                types: Default::default(),
            })),
            PlannedChange::new(fk),
        ],
    };
    assert_eq!(
        count(&mut db.conn, &orphan_arriving).await,
        1,
        "a row the plan inserts with no parent is one the constraint refuses"
    );

    // A parent this plan *creates*: the probe has no stored branch to take
    // its column names from, so a literal projection comes first. Unnamed, the
    // engine refuses the whole probe (Msg 8155) and preflight reports it as
    // unchecked — which under `apply --staged` means the table and its rows
    // commit before the constraint fails (DECISIONS 152).
    let mut lookup = Table::default();
    lookup
        .columns
        .insert("code".into(), Column::new(ty("varchar(10)")).not_null());
    let to_a_new_parent = ChangeSet {
        changes: vec![
            PlannedChange::new(Change::Table(TableChange::CreateTable {
                uid: "t_bbbbbb".parse().unwrap(),
                name: TableName::new("dbo", "tier"),
                table: Box::new(lookup),
                beside_default: None,
                moves_at_most: None,
            })),
            PlannedChange::new(Change::Row(RowChange::InsertRow {
                table: TableName::new("dbo", "tier"),
                key_column: "code".into(),
                identity_key: false,
                key: RowKey::from("here"),
                row: pbps_model::Row::default(),
                defaults: Default::default(),
                types: Default::default(),
            })),
            PlannedChange::new(Change::Constraint(ConstraintChange::AddForeignKey {
                table: TableName::new("dbo", "customer"),
                name: "fk_customer_tier".into(),
                constraint: Box::new(pbps_model::ForeignKey {
                    columns: vec!["region_code".into()],
                    references_table: TableName::new("dbo", "tier"),
                    references_columns: vec!["code".into()],
                    on_delete: ReferentialAction::NoAction,
                    on_update: ReferentialAction::NoAction,
                }),
            })),
        ],
    };
    // It runs at all, which is the half only the engine can settle, and it
    // counts correctly: `stays` and `repaired` both hold `here`, which the
    // plan inserts into the new table, `exempt` is NULL — and `arriving`
    // still holds `eu`, which the new table will not have.
    assert_eq!(count(&mut db.conn, &to_a_new_parent).await, 1);

    // And the type half, in the direction that makes the probe *pass* a plan
    // the engine refuses. The child column is `int` holding `1`; the plan
    // retypes it to `varchar` and moves the row to `01`, against a parent
    // holding `'1'`. As `int` the two are one value; as `varchar` they are
    // not, and it is the `varchar` the constraint will compare. Left to
    // `UNION ALL`'s own type precedence the planned `N'01'` becomes integer
    // `1`, the probe counts none, and the `ALTER TABLE ... ADD CONSTRAINT`
    // then fails (DECISIONS 152).
    db.conn
        .execute(
            "DELETE FROM dbo.customer;\n\
             DELETE FROM dbo.region;\n\
             ALTER TABLE dbo.customer ALTER COLUMN region_code int;\n\
             INSERT INTO dbo.region VALUES ('1');\n\
             INSERT INTO dbo.customer VALUES ('typed', 1);",
        )
        .await
        .expect("a key the two types spell differently");
    let retyping = ChangeSet {
        changes: vec![
            PlannedChange::new(Change::Column(ColumnChange::AlterColumnType {
                uid: "c_bbbbbb".parse().unwrap(),
                column: "dbo.customer.region_code".parse().unwrap(),
                from: ty("int"),
                to: ty("varchar(10)"),
                from_nullable: true,
                to_nullable: true,
                through_external_partitions: false,
                from_collation: None,
                to_collation: None,
                using: None,
            })),
            PlannedChange::new(Change::Row(RowChange::UpdateRow {
                table: TableName::new("dbo", "customer"),
                key_column: "code".into(),
                key: RowKey::from("typed"),
                columns: [("region_code".into(), (text("1"), text("01")))]
                    .into_iter()
                    .collect(),
                unchanged: Default::default(),
                types: Default::default(),
                after_types: Default::default(),
                key_type: None,
            })),
            PlannedChange::new(Change::Constraint(ConstraintChange::AddForeignKey {
                table: TableName::new("dbo", "customer"),
                name: "fk_customer_region2".into(),
                constraint: Box::new(pbps_model::ForeignKey {
                    columns: vec!["region_code".into()],
                    references_table: TableName::new("dbo", "region"),
                    references_columns: vec!["code".into()],
                    on_delete: ReferentialAction::NoAction,
                    on_update: ReferentialAction::NoAction,
                }),
            })),
        ],
    };
    assert_eq!(
        count(&mut db.conn, &retyping).await,
        1,
        "`01` is not `1` in the type the column will have"
    );
    // And the engine agrees, which is what makes the count the right one.
    let err = try_apply(&mut db.conn, &retyping)
        .await
        .expect_err("the constraint cannot be created over this row");
    assert!(err.contains("fk_customer_region2"), "{err}");

    // And a parent this plan creates with no declared rows at all: it will
    // hold none, so every non-NULL child reference is an orphan. Read as "no
    // question" this probe was not asked at all (DECISIONS 164).
    let mut bare = Table::default();
    bare.columns
        .insert("code".into(), Column::new(ty("varchar(10)")).not_null());
    let to_an_empty_parent = ChangeSet {
        changes: vec![
            PlannedChange::new(Change::Table(TableChange::CreateTable {
                uid: "t_cccccc".parse().unwrap(),
                name: TableName::new("dbo", "band"),
                table: Box::new(bare),
                beside_default: None,
                moves_at_most: None,
            })),
            PlannedChange::new(Change::Constraint(ConstraintChange::AddForeignKey {
                table: TableName::new("dbo", "customer"),
                name: "fk_customer_band".into(),
                constraint: Box::new(pbps_model::ForeignKey {
                    columns: vec!["region_code".into()],
                    references_table: TableName::new("dbo", "band"),
                    references_columns: vec!["code".into()],
                    on_delete: ReferentialAction::NoAction,
                    on_update: ReferentialAction::NoAction,
                }),
            })),
        ],
    };
    // `dbo.customer` holds one row whose `region_code` is non-NULL, and no
    // `dbo.band` will ever hold it.
    assert_eq!(count(&mut db.conn, &to_an_empty_parent).await, 1);

    db.drop().await;
}

/// An object name is spelled for `HAS_PERMS_BY_NAME` by the server, with
/// `QUOTENAME` on each part. Joined on the client with a dot and passed as
/// one string, `dbo.a.b` split at the wrong dot and answered 0, and
/// `dbo.x]y` did not parse and answered NULL — measured on the pinned image,
/// as `sa`, which holds `CONTROL` on both — so `doctor` reported a gap the
/// account did not have. Three names, one per shape the review named, on
/// each of the three object-scope questions; and an object that is not
/// there is still a gap, so the quoting did not turn absence into silence.
#[tokio::test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
async fn an_object_name_holding_a_dot_or_a_bracket_is_asked_about_as_named() {
    let mut db = TestDb::create("doctorquote").await;
    db.conn
        .execute(
            "CREATE TABLE dbo.[a.b] (id int NOT NULL PRIMARY KEY); \
             CREATE TABLE dbo.[x]]y] (id int NOT NULL PRIMARY KEY); \
             CREATE TABLE dbo.[order-items] (id int NOT NULL PRIMARY KEY); \
             CREATE ROLE app; \
             GRANT SELECT ON OBJECT::dbo.[a.b] TO app;",
        )
        .await
        .expect("create the oddly named tables and a role granted on one");

    let dot: pbps_model::ObjectName = pbps_model::ObjectName::new("dbo", "a.b");
    let bracket = pbps_model::ObjectName::new("dbo", "x]y");
    let hyphen = pbps_model::ObjectName::new("dbo", "order-items");
    let absent = pbps_model::ObjectName::new("dbo", "nope");
    let targets = pbps_mssql::doctor::GrantTargets {
        permissions: Default::default(),
        objects: vec![hyphen.clone(), absent.clone()],
        schemas: vec![],
        // The role's own grant on `dbo.[a.b]` reaches the question through
        // the catalog, spelled by `sys.objects`, not by these declarations.
        roles: vec!["app".to_owned().into()],
        ..Default::default()
    };
    let held = pbps_mssql::doctor::permissions(
        &mut db.conn,
        &[],
        &["dbo".to_owned()],
        &reference_names(std::slice::from_ref(&bracket)),
        &targets,
        &pbps_mssql::doctor::DataTables::new(),
        &Default::default(),
        &pbps_model::IdsFile::default(),
    )
    .await
    .expect("read permissions");

    for name in [&dot, &hyphen] {
        assert!(
            matches!(held.granted_objects.get(name), Some(pbps_mssql::doctor::GrantedAt::Object(rights)) if rights.contains("CONTROL")),
            "{name}: {held:?}",
            name = name.shown()
        );
    }
    assert!(held.referenced_objects[&bracket].contains("REFERENCES"));
    let gaps = pbps_mssql::doctor::missing(&held);
    for name in [&dot, &hyphen, &bracket] {
        assert!(
            !gaps
                .iter()
                .any(|g| g.securable == pbps_mssql::doctor::Securable::Object(name.clone())),
            "a gap on a permission `sa` holds, on {name}: {gaps:?}",
            name = name.shown()
        );
    }
    // Absent is still a gap: the object question asks every named target.
    assert!(
        gaps.iter().any(|g| g.permission == "CONTROL"
            && g.securable == pbps_mssql::doctor::Securable::Object(absent.clone())),
        "an object that is not there must still be reported: {gaps:?}"
    );

    db.drop().await;
}

/// A managed role granted on more tables than one statement can name. At
/// two bound slots per object, about a thousand objects crossed the
/// server's 2,100-parameter limit and the whole permission read failed, so
/// `doctor` reported `permission.unknown` for an estate it could have
/// checked. Asked in chunks, every table comes back, none twice, and `sa`
/// holds `CONTROL` on all of them.
#[tokio::test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
async fn a_role_granted_on_more_tables_than_one_statement_holds_is_read_whole() {
    let mut db = TestDb::create("doctorchunk").await;
    const TABLES: usize = 1_100;
    // One batch per hundred tables: a single batch of 1,100 statements is
    // slow to parse and says nothing the smaller ones do not.
    for start in (0..TABLES).step_by(100) {
        let mut batch = String::new();
        for i in start..(start + 100).min(TABLES) {
            batch.push_str(&format!(
                "CREATE TABLE dbo.[many_{i}] (id int NOT NULL PRIMARY KEY); "
            ));
        }
        db.conn.execute(&batch).await.expect("create tables");
    }
    let objects: Vec<pbps_model::ObjectName> = (0..TABLES)
        .map(|i| pbps_model::ObjectName::new("dbo", format!("many_{i}")))
        .collect();
    let targets = pbps_mssql::doctor::GrantTargets {
        permissions: Default::default(),
        objects: objects.clone(),
        schemas: vec![],
        roles: vec![],
        ..Default::default()
    };
    let held = pbps_mssql::doctor::permissions(
        &mut db.conn,
        &[],
        &["dbo".to_owned()],
        &reference_names(&objects),
        &targets,
        &pbps_mssql::doctor::DataTables::new(),
        &Default::default(),
        &pbps_model::IdsFile::default(),
    )
    .await
    .expect("a list past one statement's worth of parameters must still be read");

    assert_eq!(
        held.granted_objects.len(),
        TABLES,
        "every declared target is asked about"
    );
    assert_eq!(
        held.referenced_objects.len(),
        TABLES,
        "and every referenced one"
    );
    for o in &objects {
        assert!(
            matches!(&held.granted_objects[o], pbps_mssql::doctor::GrantedAt::Object(rights) if rights.contains("CONTROL")),
            "`sa` holds CONTROL on {o}: {:?}",
            held.granted_objects[o],
            o = o.shown()
        );
    }
    let gaps = pbps_mssql::doctor::missing(&held);
    assert!(
        !gaps
            .iter()
            .any(|g| matches!(g.securable, pbps_mssql::doctor::Securable::Object(_))),
        "no gap on an object `sa` holds everything on: {gaps:?}"
    );

    db.drop().await;
}

/// Where the parameter limit really sits, measured. The server says 2,100;
/// a statement bound through `sp_executesql` spends two of those on its own
/// `@stmt` and `@params`, so the last count a query may bind is 2,098.
/// `doctor::MAX_PARAMETERS` cites this test.
#[tokio::test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
async fn a_query_may_bind_two_fewer_parameters_than_the_server_names() {
    let mut db = TestDb::create("paramlimit").await;
    let probe = |n: usize| {
        let slots: Vec<String> = (1..=n).map(|i| format!("(@P{i})")).collect();
        let sql = format!(
            "SELECT COUNT(*) AS n FROM (VALUES {}) AS v(x);",
            slots.join(", ")
        );
        let params: Vec<pbps_db::Param<'static>> =
            (0..n).map(|_| pbps_db::Param::from("x")).collect();
        (sql, params)
    };
    let (sql, params) = probe(2098);
    db.conn
        .query_with(&sql, &params)
        .await
        .expect("2,098 bound parameters are accepted");
    let (sql, params) = probe(2099);
    let err = db
        .conn
        .query_with(&sql, &params)
        .await
        .err()
        .expect("2,099 are refused");
    assert!(format!("{err}").contains("2100"), "{err}");
    db.drop().await;
}

/// sysname's length belongs to the alias. Safe changes must preserve a value
/// at the source boundary, and shortening past it must still require approval.
#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn sysname_risk_matches_the_engines_length_boundary() {
    use pbps_dialect::TypeChangeRisk;

    let mut db = TestDb::create("sysname_capacity").await;
    for (from, length, to, expected) in [
        ("sysname", 128, "nvarchar(10)", TypeChangeRisk::Narrowing),
        ("sysname", 128, "nvarchar(128)", TypeChangeRisk::Safe),
        ("nvarchar(50)", 50, "sysname", TypeChangeRisk::Safe),
        ("nvarchar(128)", 128, "sysname", TypeChangeRisk::Safe),
        ("nvarchar(129)", 129, "sysname", TypeChangeRisk::Narrowing),
    ] {
        db.conn
            .execute(&format!(
                "CREATE TABLE dbo.alias_capacity (v {from} NULL); \
             INSERT dbo.alias_capacity VALUES (REPLICATE(N'界', {length}));"
            ))
            .await
            .expect("create and fill source");
        let result = db
            .conn
            .execute(&format!(
                "ALTER TABLE dbo.alias_capacity ALTER COLUMN v {to} NULL;"
            ))
            .await;
        match expected {
            TypeChangeRisk::Safe => {
                result.unwrap_or_else(|e| panic!("{from} -> {to}: {e}"));
                let rows = db
                    .conn
                    .query("SELECT v FROM dbo.alias_capacity;")
                    .await
                    .unwrap();
                let value: &str = rows[0].try_get_at(0).unwrap().unwrap();
                assert_eq!(value, "界".repeat(length), "{from} -> {to}");
            }
            TypeChangeRisk::Narrowing => {
                let error = result.expect_err("the boundary value must not fit");
                assert_eq!(
                    error.server_error_code().as_deref(),
                    Some("2628"),
                    "{error}"
                );
            }
            TypeChangeRisk::Incompatible => unreachable!("these pairs are length changes"),
        }
        assert_eq!(
            Mssql.type_change_risk(&ty(from), &ty(to)),
            expected,
            "{from} -> {to}"
        );
        db.conn
            .execute("DROP TABLE dbo.alias_capacity;")
            .await
            .unwrap();
    }
    db.drop().await;
}

/// SQL equality can ignore the extra zero bytes, so compare the bytes sent
/// back to the application and their hash when judging whether data changed.
#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn fixed_binary_growth_changes_the_payload_and_requires_approval() {
    use pbps_dialect::TypeChangeRisk;

    let mut db = TestDb::create("binary_padding").await;
    for (from, to, padded, risk) in [
        ("binary(8)", "binary(16)", true, TypeChangeRisk::Narrowing),
        ("binary(8)", "varbinary(16)", false, TypeChangeRisk::Safe),
        ("varbinary(8)", "varbinary(16)", false, TypeChangeRisk::Safe),
    ] {
        db.conn
            .execute(&format!(
                "CREATE TABLE dbo.binary_payload (v {from} NULL); \
             INSERT dbo.binary_payload VALUES (0x0102030405060708); \
             ALTER TABLE dbo.binary_payload ALTER COLUMN v {to} NULL;"
            ))
            .await
            .expect("alter binary payload");
        let rows = db
            .conn
            .query(
                "SELECT CONVERT(varchar(max),v,2), DATALENGTH(v), \
             CASE WHEN HASHBYTES('SHA2_256',v) = HASHBYTES('SHA2_256',0x0102030405060708) \
                  THEN 1 ELSE 0 END, \
             CASE WHEN v = 0x0102030405060708 THEN 1 ELSE 0 END \
             FROM dbo.binary_payload;",
            )
            .await
            .unwrap();
        let payload: &str = rows[0].try_get_at(0).unwrap().unwrap();
        let bytes: i32 = rows[0].try_get_at(1).unwrap().unwrap();
        let same_hash: i32 = rows[0].try_get_at(2).unwrap().unwrap();
        let equal: i32 = rows[0].try_get_at(3).unwrap().unwrap();
        assert_eq!(
            payload,
            if padded {
                "01020304050607080000000000000000"
            } else {
                "0102030405060708"
            }
        );
        assert_eq!(bytes, if padded { 16 } else { 8 });
        assert_eq!(same_hash, i32::from(!padded));
        assert_eq!(
            equal, 1,
            "SQL equality alone does not prove byte preservation"
        );
        assert_eq!(
            Mssql.type_change_risk(&ty(from), &ty(to)),
            risk,
            "{from} -> {to}"
        );
        db.conn
            .execute("DROP TABLE dbo.binary_payload;")
            .await
            .unwrap();
    }
    db.drop().await;
}

/// #954: SQL Server pads `=` and `IN` operands even under
/// `Latin1_General_BIN2`, so the pull's ledger filter hid a project's
/// `dbo.[__pbps_state ]` as if it were the ledger. Each ledger name with a
/// trailing space is a project's table and stays in the pull.
#[tokio::test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
async fn the_pull_keeps_a_project_table_named_like_the_ledger_with_a_trailing_space() {
    let mut db = TestDb::create("paddedpull954").await;
    db.conn
        .execute(
            "CREATE TABLE dbo.[__pbps_state ] (id int NOT NULL);
             CREATE TABLE dbo.[__pbps_lock ] (id int NOT NULL);",
        )
        .await
        .expect("the project's tables");
    let pulled = pbps_mssql::catalog::introspect(&mut db.conn)
        .await
        .expect("introspect");
    db.drop().await;
    let names = pulled.schema.tables.keys().cloned().collect::<Vec<_>>();
    for theirs in ["__pbps_state ", "__pbps_lock "] {
        assert!(
            names.contains(&TableName::new("dbo", theirs)),
            "a project's own table must be in the pull: {theirs:?} in {names:?}"
        );
    }
}

/// The pull hides this tool's own two tables and nothing else that looks like
/// them. `NOT LIKE '\_\_pbps\_%'` also hid `dbo.__pbps_customers`, and the bare
/// names still hid `app.__pbps_state`; no rule refuses either declaration, so
/// the pull reported a table that is there as absent and the next plan tried to
/// create it again (issue #170).
///
/// The ledger here is the real one, created by `ensure_tables` rather than by
/// hand, so the test asserts against the names this tool actually installs.
#[tokio::test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
async fn the_pull_hides_this_tools_two_tables_and_not_a_projects_own() {
    let mut db = TestDb::create("ourtables").await;
    pbps_mssql::state::ensure_tables(&mut db.conn)
        .await
        .expect("create the ledger");
    // The lock table goes, so its name in another case can be a project's own
    // table below without colliding with it on a case-insensitive database.
    db.conn
        .execute("DROP TABLE dbo.__pbps_lock;")
        .await
        .expect("drop the lock table");
    // Its own batch: SQL Server wants `CREATE SCHEMA` first in one.
    db.conn
        .execute("CREATE SCHEMA app;")
        .await
        .expect("create the schema");
    db.conn
        .execute(
            "CREATE TABLE dbo.__pbps_customers (id int NOT NULL);
             -- The ledger's own names, in a schema that is not the ledger's.
             CREATE TABLE app.__pbps_state (id int NOT NULL);
             CREATE TABLE app.__pbps_lock (id int NOT NULL);
             -- A ledger name in another case, which validation accepts.
             CREATE TABLE dbo.__PBPS_LOCK (id int NOT NULL);",
        )
        .await
        .expect("create a project's own tables");
    // That table only proves the filter's spelling rule on a database whose
    // collation would otherwise fold it onto the ledger's name.
    let folds = db
        .conn
        .query(
            "SELECT CONVERT(int, CASE WHEN N'A' = N'a' COLLATE DATABASE_DEFAULT \
             THEN 1 ELSE 0 END) AS folds;",
        )
        .await
        .expect("read the collation");
    assert_eq!(folds[0].try_get::<i32>("folds").unwrap(), Some(1));

    let pulled = pbps_mssql::catalog::introspect(&mut db.conn)
        .await
        .expect("introspect");
    db.drop().await;

    let names = pulled.schema.tables.keys().cloned().collect::<Vec<_>>();
    for theirs in [
        TableName::new("dbo", "__pbps_customers"),
        TableName::new("app", "__pbps_state"),
        TableName::new("app", "__pbps_lock"),
        TableName::new("dbo", "__PBPS_LOCK"),
    ] {
        assert!(
            names.contains(&theirs),
            "a project's own table must be in the pull: {theirs:?} in {names:?}"
        );
    }
    // The negative case, and the reason the filter exists: introspecting the
    // ledger would make the first plan after a snapshot propose dropping it.
    assert!(
        !names.contains(&TableName::new("dbo", "__pbps_state"))
            && !names.contains(&TableName::new("dbo", "__pbps_lock")),
        "this tool's own tables must never enter the managed set: {names:?}"
    );
}

/// A column that has a default and changes type is three statements, in one
/// order: the old default out, the type changed, the new default in.
///
/// This engine is where the middle phase is forced. **Measured**, `ALTER TABLE
/// … ALTER COLUMN n bigint` is refused while any default constraint stands on
/// the column — 5074, "the object 'df_dn2' is dependent on column 'n'", with
/// 4922 behind it — and the *nullability* form of the same statement is
/// accepted, so the dependency belongs to the type change rather than to
/// `ALTER COLUMN`. PostgreSQL accepts the type change and refuses the other
/// end, a default the old type cannot read, which is why the ordering is the
/// differ's and not a dialect's (DECISIONS 271).
///
/// The plan is run through `try_apply`, in one transaction, because that is
/// how a refusal reaches an operator: the statement and the engine's word, and
/// nothing before it left standing.
#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn a_retyped_column_gives_up_its_old_default_before_the_type_moves() {
    let with = |t: &str, d: &str| Column {
        value_source: pbps_model::ValueSource::Default(d.to_owned()),
        ..Column::new(ty(t))
    };
    let table_of = |c: Column| {
        let mut t = Table::default();
        t.columns.insert("n".into(), c);
        let mut s = Schema::default();
        s.tables.insert(TableName::new("dbo", "retyped"), t);
        s
    };
    let a = table_of(with("int", "40000"));
    let b = table_of(with("smallint", "1"));
    let ids_a = mint_ids(&a, &IdsFile::default(), &[]);
    let ids_b = mint_ids(&b, &ids_a, &[]);

    let mut db = TestDb::create("retyped").await;
    apply(
        &mut db.conn,
        &plan(&Schema::default(), &IdsFile::default(), &a, &ids_a),
    )
    .await;
    let refused = try_apply(&mut db.conn, &plan(&a, &ids_a, &b, &ids_b)).await;
    let state = pbps_mssql::catalog::introspect(&mut db.conn)
        .await
        .expect("introspect");
    db.drop().await;

    assert_eq!(refused, Ok(()), "the plan has to apply");
    assert_eq!(state.schema, normalized(&b));
}

#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn trailing_default_comments_preserve_row_default_answers() {
    use pbps_model::{RowKey, RowScope};
    let mut db = TestDb::create("commented_row_default").await;
    db.conn.execute("CREATE TABLE dbo.t (id int PRIMARY KEY, n int DEFAULT (1 -- why\n)); INSERT dbo.t(id,n) VALUES (1,1),(2,2),(3,NULL);").await.unwrap();
    let name = TableName::new("dbo", "t");
    let mut table = Table::default();
    table
        .columns
        .insert("id".into(), Column::new(ty("int")).not_null());
    let mut column = Column::new(ty("int"));
    // Use declaration text: catalog normalization discards the comment.
    column.value_source = pbps_model::ValueSource::Default("1 -- why".into());
    table.columns.insert("n".into(), column);
    table.primary_key = Some(PrimaryKey {
        name: None,
        columns: vec!["id".into()],
        storage_parameters: Default::default(),
        filegroup: None,
    });
    for (key, at_default) in [("1", true), ("2", false), ("3", false)] {
        let query = pbps_mssql::rows::query(
            &name,
            &table,
            &RowScope::Keys([RowKey::from(key)].into_iter().collect()),
        )
        .unwrap()
        .unwrap();
        let rows = db
            .conn
            .query(&query.sql)
            .await
            .expect("comment must not consume CASE syntax");
        let (_, observed) = pbps_mssql::rows::decode(&name, &query, &rows[0]).unwrap();
        assert_eq!(observed.at_default.contains("n"), at_default, "row {key}");
        assert!(!observed.unknown.contains("n"), "row {key}");
    }
    db.drop().await;
}

#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn trailing_default_comments_preserve_insert_guards() {
    let mut db = TestDb::create("commented_insert_default").await;
    db.conn
        .execute("CREATE TABLE dbo.t (id int PRIMARY KEY, n int DEFAULT (1));")
        .await
        .unwrap();
    let change = pbps_model::Change::Row(pbps_model::RowChange::InsertRow {
        table: TableName::new("dbo", "t"),
        key_column: "id".into(),
        identity_key: false,
        key: pbps_model::RowKey::from("1"),
        row: Default::default(),
        defaults: [("n".into(), "1 -- why".into())].into_iter().collect(),
        types: [("n".into(), ty("int"))].into_iter().collect(),
    });
    let sql = Mssql.fixture_emit(&change, Default::default()).unwrap();
    db.conn
        .execute(&sql[0].sql)
        .await
        .expect("a valid defaulted insert must apply");
    db.conn.execute("DELETE dbo.t;").await.unwrap();
    db.conn
        .execute(
            "CREATE TRIGGER dbo.rewrite_default ON dbo.t AFTER INSERT AS UPDATE dbo.t SET n = 2;",
        )
        .await
        .unwrap();
    let error = db
        .conn
        .execute(&sql[0].sql)
        .await
        .expect_err("rewriting the default must still be refused");
    assert!(
        error.to_string().contains("is not what this plan wrote"),
        "{error}"
    );
    db.drop().await;
}

/// A declared expression ending in a line comment reaches the engine with the
/// emitter's own syntax intact.
///
/// The declaration is valid — measured, SQL Server accepts every one of these
/// with its closer on the next line and refuses it on the same one — so
/// without the newline this is a valid plan the tool cannot apply, and the
/// refusal arrives from the server at `apply` rather than from the gate.
///
/// What is pinned is that all three expressions arrived and none of them took
/// the syntax behind it away. It cannot be pinned by reading the comments back:
/// the engine stores the parsed expression, so `DEFAULT (0 -- why)` comes back
/// as `((0))` with the comment gone. Only running the statements shows this.
#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn an_expression_ending_in_a_line_comment_still_applies() {
    let mut t = Table::default();
    t.columns
        .insert("id".into(), Column::new(ty("int")).not_null());
    let mut status = Column::new(ty("tinyint")).not_null();
    status.value_source = pbps_model::ValueSource::Default("0 -- the default status".into());
    t.columns.insert("status".into(), status);
    t.columns
        .insert("amount".into(), Column::new(ty("int")).not_null());
    t.primary_key = Some(PrimaryKey {
        name: Some("pk_commented".into()),
        columns: vec!["id".into()],
        storage_parameters: Default::default(),
        filegroup: None,
    });
    t.checks.insert(
        "ck_commented_amount".into(),
        pbps_model::CheckConstraint {
            expression: "[amount]>=(0) -- never negative".into(),
        },
    );
    t.indexes.insert(
        "ix_commented_status".into(),
        Index {
            columns: vec![IndexColumn {
                key: pbps_model::IndexKey::Column("status".into()),
                descending: false,
                opclass: None,
                collation: None,
                opclass_parameters: Default::default(),
            }],
            include: Vec::new(),
            unique: false,
            filter: Some("[status] IS NOT NULL -- only the set ones".into()),
            method: Default::default(),
            storage_parameters: Default::default(),
            filegroup: None,
        },
    );
    let mut declared = Schema::default();
    declared
        .tables
        .insert(TableName::new("dbo", "commented"), t);
    let ids = mint_ids(&declared, &IdsFile::default(), &[]);

    // And the same expressions through the sites a *later* plan uses: a
    // default added on its own, and a check added on its own.
    let mut later = declared.clone();
    let table = later
        .tables
        .get_mut(&TableName::new("dbo", "commented"))
        .expect("table");
    table
        .columns
        .get_mut("amount")
        .expect("column")
        .value_source = pbps_model::ValueSource::Default("1 -- and this one is added later".into());
    table.checks.insert(
        "ck_commented_status".into(),
        pbps_model::CheckConstraint {
            expression: "[status]>=(0) -- added later too".into(),
        },
    );
    let ids_later = mint_ids(&later, &ids, &[]);

    let mut db = TestDb::create("commented").await;
    let bootstrap = try_apply(
        &mut db.conn,
        &plan(&Schema::default(), &IdsFile::default(), &declared, &ids),
    )
    .await;
    let added = try_apply(&mut db.conn, &plan(&declared, &ids, &later, &ids_later)).await;
    let state = pbps_mssql::catalog::introspect(&mut db.conn)
        .await
        .expect("introspect");
    db.drop().await;

    assert_eq!(bootstrap, Ok(()), "the bootstrap has to apply");
    assert_eq!(added, Ok(()), "the later plan has to apply");
    // The engine keeps none of the comments, so what came back is the parsed
    // expression — three of them, which is the point: each arrived whole.
    let pulled = state
        .schema
        .tables
        .get(&TableName::new("dbo", "commented"))
        .expect("the table was created");
    assert_eq!(
        pulled.columns["status"].value_source,
        pbps_model::ValueSource::Default("0".into()),
        "the column default arrived"
    );
    assert_eq!(
        pulled.columns["amount"].value_source,
        pbps_model::ValueSource::Default("1".into()),
        "the default added later arrived"
    );
    assert_eq!(
        pulled.checks["ck_commented_amount"].expression, "[amount]>=(0)",
        "the check arrived"
    );
    assert_eq!(
        pulled.checks["ck_commented_status"].expression, "[status]>=(0)",
        "the check added later arrived"
    );
    assert_eq!(
        pulled.indexes["ix_commented_status"].filter.as_deref(),
        Some("[status] IS NOT NULL"),
        "the index filter arrived"
    );
}

/// `timestamp` is eight bytes and is not a binary column: the engine refuses
/// `ALTER COLUMN` on either end of it, by number.
///
/// Both errors are here because they are two different refusals — 4928 names
/// the column's *current* type and 4927 names the one asked for — and a fix
/// that caught only one direction would pass a test that asked only about the
/// other.
///
/// The last assertion is the reason `preflight` builds no probe for these:
/// the conversion a probe would ask about *succeeds*. `TRY_CONVERT` finds
/// nothing wrong with the values, so a probe over them counts zero rows and
/// prints as a pass under a statement that will not compile. The prohibition
/// is on the column, not on the data, and only the classification can carry
/// it.
#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn a_timestamp_column_cannot_be_altered_into_or_out_of() {
    use pbps_dialect::TypeChangeRisk;

    let mut db = TestDb::create("timestamp_alter").await;
    db.conn
        .execute(
            "CREATE TABLE dbo.rv (id int NOT NULL, v rowversion, b varbinary(8) NULL); \
             INSERT dbo.rv (id, b) VALUES (1, 0xAB);",
        )
        .await
        .expect("create the probe table");

    // Out of the type. `varbinary(8)` is the exact capacity `sys.types`
    // reports for `timestamp`, which is the pair a capacity-based classifier
    // calls Safe.
    let error = db
        .conn
        .execute("ALTER TABLE dbo.rv ALTER COLUMN v varbinary(8) NULL;")
        .await
        .expect_err("SQL Server does not alter a timestamp column");
    assert_eq!(
        error.server_error_code().as_deref(),
        Some("4928"),
        "{error}"
    );

    // Into it.
    let error = db
        .conn
        .execute("ALTER TABLE dbo.rv ALTER COLUMN b timestamp;")
        .await
        .expect_err("SQL Server does not alter a column into timestamp");
    assert_eq!(
        error.server_error_code().as_deref(),
        Some("4927"),
        "{error}"
    );

    // Restating the same type only to change nullability is still an ALTER
    // COLUMN that names `timestamp`, so both of its spellings are refused.
    for statement in [
        "ALTER TABLE dbo.rv ALTER COLUMN v timestamp NOT NULL;",
        "ALTER TABLE dbo.rv ALTER COLUMN v rowversion NULL;",
    ] {
        let error = db
            .conn
            .execute(statement)
            .await
            .expect_err("SQL Server refuses a nullability-only timestamp alteration");
        assert_eq!(
            error.server_error_code().as_deref(),
            Some("4927"),
            "{statement}: {error}"
        );
    }

    // CREATE accepts and stores the nullable spelling. The declaration is
    // valid; only a later attempt to change its nullability is impossible.
    db.conn
        .execute("CREATE TABLE dbo.rv_nullable (id int NOT NULL, v rowversion NULL);")
        .await
        .expect("SQL Server accepts rowversion NULL at CREATE time");
    let rows = db
        .conn
        .query(
            "SELECT c.is_nullable FROM sys.columns c \
             WHERE c.object_id = OBJECT_ID('dbo.rv_nullable') AND c.name = 'v';",
        )
        .await
        .unwrap();
    let nullable: bool = rows[0].try_get_at(0).unwrap().unwrap();
    assert!(
        nullable,
        "SQL Server stores an explicitly nullable rowversion"
    );

    // Nothing moved: a refusal that left the column half-changed would make
    // the risk classification the least of the problems.
    let rows = db
        .conn
        .query(
            "SELECT t.name FROM sys.columns c JOIN sys.types t \
             ON t.user_type_id = c.user_type_id \
             WHERE c.object_id = OBJECT_ID('dbo.rv') AND c.name = 'v';",
        )
        .await
        .unwrap();
    let name: &str = rows[0].try_get_at(0).unwrap().unwrap();
    assert_eq!(name, "timestamp");

    // What the dialect says about the same two changes, and about the identity
    // — which is not a change and must stay Safe however it is spelled, or
    // every plan against a table with a `rowversion` grows a change nobody
    // asked for.
    for (from, to, expected) in [
        ("timestamp", "varbinary(8)", TypeChangeRisk::Incompatible),
        ("varbinary(8)", "timestamp", TypeChangeRisk::Incompatible),
        ("rowversion", "varbinary(8)", TypeChangeRisk::Incompatible),
        ("timestamp", "timestamp", TypeChangeRisk::Safe),
        ("rowversion", "timestamp", TypeChangeRisk::Safe),
    ] {
        assert_eq!(
            Mssql.type_change_risk(&ty(from), &ty(to)),
            expected,
            "{from} -> {to}"
        );
    }

    // The conversion is legal; the alteration is not. This is why no probe can
    // stand in for the classification — the query below is exactly the one
    // `conversion_probe` used to build for this change, and it answers zero.
    let rows = db
        .conn
        .query(
            "SELECT COUNT(*) AS n FROM dbo.rv \
             WHERE b IS NOT NULL AND TRY_CONVERT(timestamp, b) IS NULL;",
        )
        .await
        .unwrap();
    let unconvertible: i32 = rows[0].try_get_at(0).unwrap().unwrap();
    assert_eq!(
        unconvertible, 0,
        "the probe was supposed to be useless here; if it can see the \
         prohibition, the classification is not the only thing carrying it"
    );

    db.conn
        .execute("DROP TABLE dbo.rv_nullable; DROP TABLE dbo.rv;")
        .await
        .unwrap();
    db.drop().await;
}

/// Digit counts hide both integer overflow and fractional binary rounding.
#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn numeric_capacity_requires_approval_for_overflow_and_changed_values() {
    use pbps_dialect::TypeChangeRisk;
    let mut db = TestDb::create("numeric_loss").await;
    for (from, to, value) in [
        ("decimal(3,0)", "tinyint", "999"),
        ("decimal(2,0)", "tinyint", "-1"),
        ("decimal(5,0)", "smallint", "99999"),
        ("decimal(10,0)", "int", "9999999999"),
        ("decimal(19,0)", "bigint", "9999999999999999999"),
        ("decimal(10,4)", "smallmoney", "999999.9999"),
        ("decimal(19,4)", "money", "999999999999999.9999"),
    ] {
        db.conn.execute(&format!(
            "CREATE TABLE dbo.numeric_loss (v {from}); INSERT dbo.numeric_loss VALUES ({value});"
        )).await.unwrap();
        db.conn
            .execute(&format!(
                "ALTER TABLE dbo.numeric_loss ALTER COLUMN v {to};"
            ))
            .await
            .expect_err("the source boundary must overflow the target");
        assert_eq!(
            Mssql.type_change_risk(&ty(from), &ty(to)),
            TypeChangeRisk::Narrowing,
            "{from} -> {to}"
        );
        db.conn
            .execute("DROP TABLE dbo.numeric_loss;")
            .await
            .unwrap();
    }
    for (from, to, value) in [
        ("decimal(2,1)", "real", "0.1"),
        ("decimal(8,0)", "real", "16777217"),
        ("decimal(16,0)", "float", "9007199254740993"),
    ] {
        db.conn.execute(&format!(
            "CREATE TABLE dbo.numeric_loss (v {from}); INSERT dbo.numeric_loss VALUES ({value});              ALTER TABLE dbo.numeric_loss ALTER COLUMN v {to};"
        )).await.unwrap();
        // Compare in an exact domain: comparing to a float would convert the
        // expected value to the same rounded float and conceal the loss.
        let rows = db.conn.query(&format!(
            "SELECT CAST(CASE WHEN CONVERT(decimal(38,20), v) =              CONVERT(decimal(38,20), {value}) THEN 1 ELSE 0 END AS int) FROM dbo.numeric_loss;"
        )).await.unwrap();
        assert_eq!(
            rows[0].try_get_at::<i32>(0).unwrap(),
            Some(0),
            "{from} -> {to}"
        );
        assert_eq!(
            Mssql.type_change_risk(&ty(from), &ty(to)),
            TypeChangeRisk::Narrowing
        );
        db.conn
            .execute("DROP TABLE dbo.numeric_loss;")
            .await
            .unwrap();
    }
    db.drop().await;
}

#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn numeric_capacity_safe_alters_preserve_both_endpoints() {
    use pbps_dialect::TypeChangeRisk;
    let mut db = TestDb::create("numeric_safe").await;
    for (from, to, min, max) in [
        ("bit", "tinyint", "0", "1"),
        ("tinyint", "decimal(3,0)", "0", "255"),
        ("decimal(4,0)", "smallint", "-9999", "9999"),
        ("decimal(9,0)", "int", "-999999999", "999999999"),
        (
            "decimal(18,0)",
            "bigint",
            "-999999999999999999",
            "999999999999999999",
        ),
        (
            "bigint",
            "decimal(19,0)",
            "-9223372036854775808",
            "9223372036854775807",
        ),
        ("decimal(9,4)", "smallmoney", "-99999.9999", "99999.9999"),
        (
            "decimal(18,4)",
            "money",
            "-99999999999999.9999",
            "99999999999999.9999",
        ),
        ("smallmoney", "money", "-214748.3648", "214748.3647"),
        (
            "money",
            "decimal(19,4)",
            "-922337203685477.5808",
            "922337203685477.5807",
        ),
        ("smallint", "real", "-32768", "32767"),
        ("int", "float", "-2147483648", "2147483647"),
        ("decimal(7,0)", "real", "-9999999", "9999999"),
        (
            "decimal(15,0)",
            "float",
            "-999999999999999",
            "999999999999999",
        ),
    ] {
        assert_eq!(
            Mssql.type_change_risk(&ty(from), &ty(to)),
            TypeChangeRisk::Safe,
            "{from} -> {to}"
        );
        db.conn.execute(&format!(
            "CREATE TABLE dbo.numeric_safe (v {from}, expected decimal(38,4));              INSERT dbo.numeric_safe VALUES ({min}, {min}), ({max}, {max});              ALTER TABLE dbo.numeric_safe ALTER COLUMN v {to};"
        )).await.unwrap_or_else(|e| panic!("{from} -> {to}: {e}"));
        let rows = db.conn.query(
            "SELECT COUNT(*) FROM dbo.numeric_safe WHERE CONVERT(decimal(38,4), v) <> expected;"
        ).await.unwrap();
        assert_eq!(
            rows[0].try_get_at::<i32>(0).unwrap(),
            Some(0),
            "{from} -> {to}"
        );
        db.conn
            .execute("DROP TABLE dbo.numeric_safe;")
            .await
            .unwrap();
    }
    db.drop().await;
}

// ---------------------------------------------------------------------------
// Issue #103: the timeline reads projected columns, not `state_json`.
// ---------------------------------------------------------------------------

/// The `dbo.__pbps_state` DDL from before issue #103's migration — no
/// `state_version`/`tables_count`/`modules_count`/`staged_completed`/
/// `staged_total`. Kept as a literal rather than derived from `CREATE_STATE`,
/// because the whole point of this test is to meet the table the way a
/// database upgraded across this change actually does.
const PRE_103_CREATE_STATE: &str = "\
CREATE TABLE dbo.__pbps_state (
    id            BIGINT IDENTITY(1,1) NOT NULL
                  CONSTRAINT pk___pbps_state PRIMARY KEY,
    applied_at    DATETIME2(3)   NOT NULL
                  CONSTRAINT df___pbps_state_applied_at DEFAULT SYSUTCDATETIME(),
    kind          VARCHAR(16)    NOT NULL,
    git_sha       VARCHAR(40)    NULL,
    plan_checksum CHAR(64)       NULL,
    state_json    NVARCHAR(MAX)  NOT NULL,
    operator      NVARCHAR(128)  NOT NULL,
    reason        NVARCHAR(1000) NULL
);";

/// A `__pbps_state` created before issue #103 is migrated in place by
/// `ensure_tables`, a row it already held keeps listing its counts through
/// the JSON fallback, and a row recorded afterwards reads them from the new
/// columns instead — the three shapes `ensure_tables` now has to tolerate
/// (a database upgraded across this change is exactly a live example of the
/// first).
#[tokio::test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
async fn a_pre_issue_103_ledger_is_migrated_in_place_and_legacy_rows_still_list_their_counts() {
    let mut db = TestDb::create("migrate103").await;
    db.conn
        .execute(PRE_103_CREATE_STATE)
        .await
        .expect("create the pre-#103 ledger");

    // A row written the way a pre-#103 build wrote it: the six original
    // columns only, nothing in the five this PR adds.
    let schema = normalized(&rich_schema());
    let ids = mint_ids(&schema, &IdsFile::default(), &[]);
    let legacy = snapshot(pbps_model::StateKind::Apply, &schema, &ids);
    let legacy_json = serde_json::to_string(&legacy).expect("serialize");
    db.conn
        .execute_with(
            "INSERT INTO dbo.__pbps_state (kind, git_sha, plan_checksum, state_json, operator, \
             reason) VALUES (@P1, @P2, @P3, @P4, @P5, @P6);",
            &[
                "apply".into(),
                None::<&str>.into(),
                None::<&str>.into(),
                legacy_json.as_str().into(),
                "pre-103-operator".into(),
                None::<&str>.into(),
            ],
        )
        .await
        .expect("write the legacy row by hand");

    // The migration: idempotent, and safe to call twice.
    pbps_mssql::state::ensure_tables(&mut db.conn)
        .await
        .expect("migrate");
    pbps_mssql::state::ensure_tables(&mut db.conn)
        .await
        .expect("migrate again");

    let columns = db
        .conn
        .query(
            "SELECT COL_LENGTH('dbo.__pbps_state', 'state_version') AS c1,
                    COL_LENGTH('dbo.__pbps_state', 'tables_count') AS c2,
                    COL_LENGTH('dbo.__pbps_state', 'modules_count') AS c3,
                    COL_LENGTH('dbo.__pbps_state', 'staged_completed') AS c4,
                    COL_LENGTH('dbo.__pbps_state', 'staged_total') AS c5;",
        )
        .await
        .expect("ask the catalog");
    for i in 0..5 {
        assert!(
            columns[0].try_get_at::<i32>(i).unwrap().is_some(),
            "column {i} was not added by the migration"
        );
    }

    // The legacy row: read through the fallback, its counts still correct.
    let rows = pbps_mssql::state::timeline(&mut db.conn, 10)
        .await
        .expect("timeline");
    assert_eq!(rows.len(), 1);
    let state = rows[0].state.as_ref().expect("the legacy row parses");
    assert_eq!(state.tables, schema.tables.len());
    assert_eq!(state.modules, schema.modules.len());
    assert_eq!(state.version, legacy.version);

    // A row recorded after the migration: its counts come from the columns,
    // not a re-parse — checked directly against the ledger's own columns
    // rather than inferred from a timing difference.
    let fresh_id = pbps_mssql::state::record(&mut db.conn, &legacy)
        .await
        .expect("record");
    let row = db
        .conn
        .query_with(
            "SELECT state_version, tables_count, modules_count FROM dbo.__pbps_state \
             WHERE id = @P1;",
            &[fresh_id.into()],
        )
        .await
        .expect("read back");
    assert_eq!(
        row[0].try_get_at::<i32>(1).unwrap(),
        Some(schema.tables.len() as i32),
        "tables_count must be populated by record, not left NULL"
    );
    assert_eq!(
        row[0].try_get_at::<i32>(2).unwrap(),
        Some(schema.modules.len() as i32)
    );

    let rows = pbps_mssql::state::timeline(&mut db.conn, 10)
        .await
        .expect("timeline");
    assert_eq!(rows.len(), 2);
    assert!(rows[0].state.is_ok());
    assert!(rows[1].state.is_ok());

    db.drop().await;
}

/// The sharp test issue #103 names: a fully-migrated ledger whose
/// `state_json` this login may not see still answers `state list`, because
/// [`pbps_mssql::state::SELECT_TIMELINE`] never asks for that column.
#[tokio::test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
async fn a_fully_migrated_ledger_answers_the_timeline_without_reading_state_json() {
    let mut db = TestDb::create("denied103").await;
    let schema = normalized(&rich_schema());
    let ids = mint_ids(&schema, &IdsFile::default(), &[]);
    let snap = snapshot(pbps_model::StateKind::Apply, &schema, &ids);
    pbps_mssql::state::record(&mut db.conn, &snap)
        .await
        .expect("record");

    let login = format!("pbps_denied103_{}", std::process::id());
    let password = "pbpsDenied103!1";
    db.conn
        .execute(&format!(
            "USE master; \
             IF SUSER_ID('{login}') IS NOT NULL DROP LOGIN [{login}]; \
             CREATE LOGIN [{login}] WITH PASSWORD = '{password}', CHECK_POLICY = OFF;"
        ))
        .await
        .expect("create login");
    db.conn
        .execute(&format!("USE [{}];", db.name))
        .await
        .expect("use");
    db.conn
        .execute(&format!(
            "CREATE USER [{login}] FOR LOGIN [{login}]; \
             GRANT SELECT ON dbo.__pbps_state TO [{login}]; \
             DENY SELECT ON dbo.__pbps_state(state_json) TO [{login}];"
        ))
        .await
        .expect("grant table SELECT and deny the one column");

    let base = conn_str();
    let base_no_credentials = base
        .split(';')
        .filter(|p| {
            let k = p
                .split('=')
                .next()
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase();
            !matches!(
                k.as_str(),
                "user id" | "uid" | "password" | "pwd" | "database"
            )
        })
        .collect::<Vec<_>>()
        .join(";");
    let as_login = format!(
        "{base_no_credentials};User Id={login};Password={password};Database={}",
        db.name
    );
    let mut lp = connect_live(&as_login).await.expect("connect as the login");

    // The premise: this principal really cannot read `state_json`.
    let denied = lp.query("SELECT state_json FROM dbo.__pbps_state;").await;
    assert!(
        denied.is_err(),
        "the premise is wrong if state_json is readable"
    );

    // And yet the timeline succeeds, with the right counts.
    let rows = pbps_mssql::state::timeline(&mut lp, 10)
        .await
        .expect("state list must succeed without reading state_json");
    assert_eq!(rows.len(), 1);
    let state = rows[0].state.as_ref().expect("read from the columns");
    assert_eq!(state.tables, schema.tables.len());
    assert_eq!(state.modules, schema.modules.len());

    drop(lp);
    db.drop().await;
    drop_login(&login).await;
}

/// Builds a login that can read and write `dbo.__pbps_state` and
/// `dbo.__pbps_lock` — the ordinary deployment grant, per `doctor` today —
/// but deliberately holds no `ALTER` anywhere, and returns a connection
/// string for it. The caller creates both tables (in whatever shape it wants
/// migrated) before calling this, so `CREATE_STATE`/`CREATE_LOCK`'s
/// `IF OBJECT_ID(...) IS NULL` guards see an existing object and never ask
/// this login for `CREATE TABLE`.
async fn login_without_alter(db: &mut TestDb, login: &str, password: &str) -> String {
    db.conn
        .execute(&format!(
            "USE master; \
             IF SUSER_ID('{login}') IS NOT NULL DROP LOGIN [{login}]; \
             CREATE LOGIN [{login}] WITH PASSWORD = '{password}', CHECK_POLICY = OFF;"
        ))
        .await
        .expect("create login");
    db.conn
        .execute(&format!(
            "USE [{0}]; \
             CREATE USER [{login}] FOR LOGIN [{login}]; \
             GRANT SELECT, INSERT, DELETE ON dbo.__pbps_state TO [{login}]; \
             GRANT SELECT, INSERT, DELETE ON dbo.__pbps_lock TO [{login}];",
            db.name
        ))
        .await
        .expect("grant SELECT/INSERT/DELETE, and nothing wider");
    let base_no_credentials = conn_str()
        .split(';')
        .filter(|p| {
            let k = p
                .split('=')
                .next()
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase();
            !matches!(
                k.as_str(),
                "user id" | "uid" | "password" | "pwd" | "database"
            )
        })
        .collect::<Vec<_>>()
        .join(";");
    format!(
        "{base_no_credentials};User Id={login};Password={password};Database={}",
        db.name
    )
}

async fn drop_login(login: &str) {
    let mut admin = connect_live(&conn_str()).await.expect("connect");
    admin.execute("USE master;").await.expect("use master");
    drop_login_when_idle(&mut admin, login)
        .await
        .unwrap_or_else(|error| panic!("remove owned login {login}: {error}"));
}

/// Condition 4's ruling, pinned: a login that can read and write the ledger
/// but cannot `ALTER` it meets a pre-#103 `__pbps_state` and is refused by
/// name, not by a bare driver error. The diagnostic points to `doctor`'s
/// migration readiness check while retaining the engine's original refusal.
#[tokio::test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
async fn a_login_without_alter_is_refused_by_name_on_a_pre_migration_ledger() {
    let mut db = TestDb::create("noaltermigrate103").await;
    db.conn
        .execute(PRE_103_CREATE_STATE)
        .await
        .expect("create the pre-#103 ledger");
    // Pre-create the lock table too, in the shape `ensure_tables` itself
    // would create it, so `CREATE_LOCK`'s guard sees it and never asks this
    // login for `CREATE TABLE` — the failure under test is the migration
    // ALTER, not a different permission this test did not mean to exercise.
    db.conn
        .execute(
            "CREATE TABLE dbo.__pbps_lock (\
                 id INT NOT NULL CONSTRAINT pk___pbps_lock PRIMARY KEY \
                     CONSTRAINT ck___pbps_lock_single CHECK (id = 1), \
                 locked_by NVARCHAR(256) NOT NULL, \
                 locked_at DATETIME2(3) NOT NULL \
                     CONSTRAINT df___pbps_lock_locked_at DEFAULT SYSUTCDATETIME());",
        )
        .await
        .expect("create the lock table");

    let login = format!("pbps_noalter103_{}", std::process::id());
    let password = "pbpsNoAlter103!1";
    let as_login = login_without_alter(&mut db, &login, password).await;
    let mut lp = connect_live(&as_login).await.expect("connect as the login");

    let err = pbps_mssql::state::ensure_tables(&mut lp)
        .await
        .expect_err("a login without ALTER cannot migrate a pre-#103 ledger");
    let message = err.to_string();
    assert!(
        message.contains("dbo.__pbps_state is missing the timeline columns"),
        "the error must name the ledger: {message}"
    );
    assert!(
        message.contains("state_version")
            && message.contains("tables_count")
            && message.contains("modules_count")
            && message.contains("staged_completed")
            && message.contains("staged_total"),
        "the error must name the columns: {message}"
    );
    assert!(
        message.contains("needs ALTER on dbo.__pbps_state"),
        "the error must name the right needed: {message}"
    );
    assert!(
        message.contains("Run `pbps doctor`")
            && message.contains("obtain the ALTER right it reports"),
        "the error must recommend the current readiness check: {message}"
    );
    assert!(
        !message.contains("until that is fixed") && !message.contains("asks for today"),
        "the error must not describe doctor as incomplete: {message}"
    );
    assert!(!message.contains("Cannot find the object"), "{message}");
    assert!(
        std::error::Error::source(&err)
            .unwrap()
            .to_string()
            .contains("Cannot find the object")
            && err.server_error_code().as_deref() == Some("1088"),
        "the original engine error and code must survive: {err:?}"
    );

    drop(lp);
    db.drop().await;
    drop_login(&login).await;
}

/// The other half of condition 4's ruling: the same login, meeting a ledger
/// that is already migrated, succeeds — because `ADD_TIMELINE_COLUMNS`'s
/// `IF COL_LENGTH(...) IS NULL` guard is false and `ALTER` is never asked
/// for. This is what stops the ruling above from demanding a right nobody
/// needs once the one-time migration has already run.
#[tokio::test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
async fn a_login_without_alter_succeeds_on_an_already_migrated_ledger() {
    let mut db = TestDb::create("noalterok103").await;
    // An owner-run `ensure_tables` first, so both tables exist and already
    // carry the timeline columns before the low-privilege login ever
    // connects.
    pbps_mssql::state::ensure_tables(&mut db.conn)
        .await
        .expect("migrate as the owner");

    let login = format!("pbps_noalterok103_{}", std::process::id());
    let password = "pbpsNoAlterOk103!1";
    let as_login = login_without_alter(&mut db, &login, password).await;
    let mut lp = connect_live(&as_login).await.expect("connect as the login");

    pbps_mssql::state::ensure_tables(&mut lp)
        .await
        .expect("a login without ALTER succeeds once the ledger is already migrated");

    drop(lp);
    db.drop().await;
    drop_login(&login).await;
}

/// Finding 1 from #353's round-1 review: `state list` is a read and must
/// succeed against a ledger nobody has migrated yet, without ever calling
/// `ensure_tables` — the same path `engine::timeline` actually takes. The
/// condition-3 test above (`a_pre_issue_103_ledger_is_migrated_in_place...`)
/// calls `ensure_tables` before `timeline`, which is exactly why the original
/// version of this change never caught the bug this test pins: the first
/// `SELECT_TIMELINE` against a table with none of the five new columns dies
/// outright with "invalid column name", not per-row through the fallback.
#[tokio::test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
async fn timeline_answers_a_never_migrated_ledger_without_ever_calling_ensure_tables() {
    let mut db = TestDb::create("nevermigrated103").await;
    db.conn
        .execute(PRE_103_CREATE_STATE)
        .await
        .expect("create the pre-#103 ledger");

    let schema = normalized(&rich_schema());
    let ids = mint_ids(&schema, &IdsFile::default(), &[]);
    let legacy = snapshot(pbps_model::StateKind::Apply, &schema, &ids);
    let legacy_json = serde_json::to_string(&legacy).expect("serialize");
    db.conn
        .execute_with(
            "INSERT INTO dbo.__pbps_state (kind, git_sha, plan_checksum, state_json, operator, \
             reason) VALUES (@P1, @P2, @P3, @P4, @P5, @P6);",
            &[
                "apply".into(),
                None::<&str>.into(),
                None::<&str>.into(),
                legacy_json.as_str().into(),
                "pre-103-operator".into(),
                None::<&str>.into(),
            ],
        )
        .await
        .expect("write a row the way a pre-#103 build would, on a table it never migrated");

    // No `ensure_tables` call anywhere above this line — that omission is
    // the whole point of the test.
    let rows = pbps_mssql::state::timeline(&mut db.conn, 10)
        .await
        .expect("state list must succeed against a ledger nobody has migrated yet");
    assert_eq!(rows.len(), 1);
    let state = rows[0]
        .state
        .as_ref()
        .expect("the row parses through the fallback");
    assert_eq!(state.tables, schema.tables.len());
    assert_eq!(state.modules, schema.modules.len());
    assert_eq!(state.version, legacy.version);

    db.drop().await;
}

/// A row another development build recorded at this build's number is refused
/// by the reader of the latest row, with the remedy, and is still listed by the
/// timeline, which has only the projected number (DEC-2412.2).
#[tokio::test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
async fn a_row_from_another_development_build_is_refused_by_latest_and_still_listed() {
    let mut db = TestDb::create("foreignbuild2412").await;
    let schema = normalized(&rich_schema());
    let ids = mint_ids(&schema, &IdsFile::default(), &[]);

    let ok = snapshot(pbps_model::StateKind::Apply, &schema, &ids);
    pbps_mssql::state::record(&mut db.conn, &ok)
        .await
        .expect("record this build's row");
    let mut foreign = snapshot(pbps_model::StateKind::Apply, &schema, &ids);
    foreign.format_fingerprint = Some("ab".repeat(32));
    // The recorder refuses the fingerprint and writes nothing (DEC-3406.1).
    let refused = pbps_mssql::state::record(&mut db.conn, &foreign)
        .await
        .expect_err("another build's row is not recorded");
    assert!(
        matches!(refused, pbps_db::LedgerError::BadEntry { id: 0, .. }),
        "{refused:?}"
    );
    let before = pbps_mssql::state::timeline(&mut db.conn, 10)
        .await
        .expect("timeline");
    assert_eq!(before.len(), 1, "the refused row was not written");
    // So the other build's row is made by hand: a row this build recorded,
    // then given the other fingerprint. The projected number does not change.
    let id = pbps_mssql::state::record(&mut db.conn, &ok)
        .await
        .expect("record the row to rewrite");
    let foreign_json = serde_json::to_string(&foreign).expect("serialize");
    db.conn
        .execute_with(
            "UPDATE dbo.__pbps_state SET state_json = @P1 WHERE id = @P2",
            &[foreign_json.as_str().into(), id.into()],
        )
        .await
        .expect("rewrite the row as another build would have written it");

    match pbps_mssql::state::latest(&mut db.conn).await {
        Err(pbps_db::LedgerError::BadEntry { message, .. }) => {
            assert!(message.contains("different development build"), "{message}");
            assert!(message.contains("pbps baseline --reason ..."), "{message}");
        }
        other => panic!("the newest row is another build's and must be refused: {other:?}"),
    }
    let rows = pbps_mssql::state::timeline(&mut db.conn, 10)
        .await
        .expect("timeline");
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|row| row.state.is_ok()), "{rows:?}");

    db.drop().await;
}

/// Finding 2 from #353's round-1 review: a row a newer pbps wrote populates
/// the projected columns like any other row, and the projected path must
/// refuse it exactly as [`pbps_model::StateSnapshot::read_json`]'s JSON
/// fallback already refuses the same version — never present it as ordinary
/// data with counts. The positive case sits beside it: a row at a version
/// this build reads is not refused.
///
/// This build's own recorder never writes such a row: it refuses the number
/// and leaves the ledger as it was, which the test asserts first.
#[tokio::test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
async fn a_projected_row_from_a_newer_pbps_is_unsupported_not_ordinary_data() {
    let mut db = TestDb::create("futureversion103").await;
    let schema = normalized(&rich_schema());
    let ids = mint_ids(&schema, &IdsFile::default(), &[]);

    let ok = snapshot(pbps_model::StateKind::Apply, &schema, &ids);
    pbps_mssql::state::record(&mut db.conn, &ok)
        .await
        .expect("record a row at a version this build reads");

    let mut future = snapshot(pbps_model::StateKind::Apply, &schema, &ids);
    future.version = pbps_model::state::CURRENT_VERSION + 1;
    // The recorder refuses the number and writes nothing (DEC-3406.1).
    let refused = pbps_mssql::state::record(&mut db.conn, &future)
        .await
        .expect_err("a row at another number is not recorded");
    assert!(
        matches!(refused, pbps_db::LedgerError::BadEntry { id: 0, .. }),
        "{refused:?}"
    );
    let before = pbps_mssql::state::timeline(&mut db.conn, 10)
        .await
        .expect("timeline");
    assert_eq!(before.len(), 1, "the refused row was not written");

    // So the newer build's row is made by hand: a row this build recorded,
    // then given the newer number in both places a recorder writes it.
    let id = pbps_mssql::state::record(&mut db.conn, &ok)
        .await
        .expect("record the row to rewrite");
    let future_json = serde_json::to_string(&future).expect("serialize");
    db.conn
        .execute_with(
            "UPDATE dbo.__pbps_state SET state_json = @P1, state_version = @P2 WHERE id = @P3",
            &[
                future_json.as_str().into(),
                (pbps_model::state::CURRENT_VERSION as i32 + 1).into(),
                id.into(),
            ],
        )
        .await
        .expect("rewrite the row as a newer pbps would have written it");

    let rows = pbps_mssql::state::timeline(&mut db.conn, 10)
        .await
        .expect("timeline itself must still succeed; only the one row is refused");
    assert_eq!(rows.len(), 2);

    let future_row = rows
        .iter()
        .find(|r| r.state.as_ref().is_err())
        .expect("the future-version row is the one that is refused");
    assert!(matches!(
        future_row.state,
        Err(pbps_model::Unreadable::UnsupportedVersion(_))
    ));

    let ok_row = rows
        .iter()
        .find(|r| r.state.as_ref().is_ok())
        .expect("the supported-version row is not refused");
    let state = ok_row.state.as_ref().unwrap();
    assert_eq!(state.tables, schema.tables.len());
    assert_eq!(state.modules, schema.modules.len());

    db.drop().await;
}

/// Round-3 review finding on #103's own PR: a row a newer pbps wrote may
/// populate a count in a shape this build cannot even parse — the version
/// gate must still be what refuses it, not a decode failure on a column this
/// build never gets to trust. Before `TimelineState::from_projected` existed,
/// the JSON fallback's `read_json` checked the version before it touched the
/// rest of the document at all; this pins that the projected path keeps the
/// same ordering rather than decoding `tables_count` first and failing the
/// whole call.
#[tokio::test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
async fn an_unparseable_count_beside_an_unsupported_version_is_still_refused_by_version() {
    let mut db = TestDb::create("futureversion103b").await;
    pbps_mssql::state::ensure_tables(&mut db.conn)
        .await
        .expect("migrate");

    // Written by hand, not through `record()`: `record()` only ever writes
    // what `saturating_i32` produces, which is never negative — this row is
    // shaped the way a *different*, newer pbps build might write one, not
    // the way this build ever would.
    db.conn
        .execute_with(
            "INSERT INTO dbo.__pbps_state \
             (kind, git_sha, plan_checksum, state_json, operator, reason, \
              state_version, tables_count, modules_count, staged_completed, staged_total) \
             VALUES ('apply', NULL, NULL, @P1, 'live-test', NULL, @P2, @P3, 0, NULL, NULL)",
            &[
                "{}".into(),
                (pbps_model::state::CURRENT_VERSION as i32 + 1).into(),
                (-1_i32).into(),
            ],
        )
        .await
        .expect("write a row shaped like a future pbps's, by hand");

    let rows = pbps_mssql::state::timeline(&mut db.conn, 10)
        .await
        .expect("the whole call must still succeed — only the one row is refused");
    assert_eq!(rows.len(), 1);
    assert!(
        matches!(
            rows[0].state,
            Err(pbps_model::Unreadable::UnsupportedVersion(_))
        ),
        "refused by version, not failed by a count this build was never meant to trust"
    );

    db.drop().await;
}

/// Round-4 review finding on #103's own PR: `record` only ever writes
/// `staged_completed`/`staged_total` together or leaves both NULL together —
/// driven from the JSON side's `Option<StagedProgress>`, where the pair is
/// one field, not two, and cannot come apart. The two ledger columns are
/// independently nullable and can still represent a pair no write path
/// produces; this pins that such a row is refused as `Malformed`, not
/// silently read as "not staged" the same as a genuine `(NULL, NULL)`.
#[tokio::test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
async fn a_half_populated_staged_pair_is_malformed_not_silently_unstaged() {
    let mut db = TestDb::create("halfstaged103").await;
    pbps_mssql::state::ensure_tables(&mut db.conn)
        .await
        .expect("migrate");

    // Written by hand: no write path in this crate ever leaves exactly one
    // of the pair NULL.
    db.conn
        .execute_with(
            "INSERT INTO dbo.__pbps_state \
             (kind, git_sha, plan_checksum, state_json, operator, reason, \
              state_version, tables_count, modules_count, staged_completed, staged_total) \
             VALUES ('apply', NULL, NULL, @P1, 'live-test', NULL, @P2, 2, 1, @P3, NULL)",
            &[
                "{}".into(),
                (pbps_model::state::CURRENT_VERSION as i32).into(),
                3_i32.into(),
            ],
        )
        .await
        .expect("write a row with a half-populated staged pair, by hand");

    let rows = pbps_mssql::state::timeline(&mut db.conn, 10)
        .await
        .expect("the whole call must still succeed — only the one row is refused");
    assert_eq!(rows.len(), 1);
    assert!(
        matches!(rows[0].state, Err(pbps_model::Unreadable::Malformed(_))),
        "an inconsistent staged pair must be refused, never read as \"not staged\""
    );

    db.drop().await;
}

/// #372: a value `record` never writes, in one row, is that row's
/// `Unreadable::Malformed` — not a `BadRow` that `?`s out of `projected_row`
/// and takes the whole `timeline()` batch with it (DECISIONS 218,
/// DEC-372.1). One row per route into the failure: a negative count, a NULL
/// count (which failed one step earlier, at the "must not be NULL" read), a
/// negative staged count, and a negative `state_version`, which is carried
/// like the counts. The well-formed row beside them is read as ever.
#[tokio::test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
async fn a_malformed_timeline_row_is_refused_alone_and_the_rest_are_read() {
    let mut db = TestDb::create("badrows372").await;
    pbps_mssql::state::ensure_tables(&mut db.conn)
        .await
        .expect("migrate");

    // Written by hand, not through `record()`, which never produces any of
    // these shapes. The reason names each row, since `timeline` orders them.
    for (reason, version, tables, modules, completed, total) in [
        ("well-formed", "CUR", "2", "1", "NULL", "NULL"),
        ("negative tables_count", "CUR", "-1", "1", "NULL", "NULL"),
        ("null modules_count", "CUR", "2", "NULL", "NULL", "NULL"),
        ("negative staged_completed", "CUR", "2", "1", "-1", "3"),
        ("negative state_version", "-1", "2", "1", "NULL", "NULL"),
    ] {
        let version = if version == "CUR" {
            (pbps_model::state::CURRENT_VERSION as i32).to_string()
        } else {
            version.to_owned()
        };
        db.conn
            .execute_with(
                &format!(
                    "INSERT INTO dbo.__pbps_state \
                     (kind, git_sha, plan_checksum, state_json, operator, reason, \
                      state_version, tables_count, modules_count, staged_completed, staged_total) \
                     VALUES ('apply', NULL, NULL, @P1, 'live-test', @P2, \
                     {version}, {tables}, {modules}, {completed}, {total})"
                ),
                &["{}".into(), reason.into()],
            )
            .await
            .unwrap_or_else(|e| panic!("write the `{reason}` row by hand: {e}"));
    }

    let rows = pbps_mssql::state::timeline(&mut db.conn, 10)
        .await
        .expect("the whole call must still succeed — only the bad rows are refused");
    assert_eq!(rows.len(), 5);
    for row in &rows {
        let reason = row
            .reason
            .as_ref()
            .map(pbps_model::Text::raw)
            .unwrap_or_default();
        match (reason, &row.state) {
            ("well-formed", Ok(state)) => {
                assert_eq!((state.tables, state.modules), (2, 1), "{reason}");
            }
            ("well-formed", Err(e)) => panic!("the well-formed row was refused: {e:?}"),
            (_, Err(pbps_model::Unreadable::Malformed(why))) => {
                let column = reason.split(' ').nth(1).unwrap();
                assert!(why.contains(column), "{reason}: {why}");
            }
            (_, other) => panic!("{reason}: expected Malformed, got {other:?}"),
        }
    }

    db.drop().await;
}

/// Finding 4 from #353's round-1 review: `select_legacy_state_json` binds
/// one parameter per legacy id, and SQL Server refuses more than
/// [`pbps_mssql::doctor`]'s measured `MAX_PARAMETERS` (2,098) in one request.
/// Until a deployer has run a deployment after upgrading, every row on a
/// long-lived ledger is legacy, so `state list --limit` above that ceiling
/// against such a ledger is the realistic case, not an exotic one — this
/// inserts enough legacy rows to cross it in a single bulk statement, and
/// asks for more than the ceiling in one `timeline` call.
#[tokio::test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
async fn the_legacy_fallback_batches_past_sql_servers_parameter_ceiling() {
    let mut db = TestDb::create("manylegacy103").await;
    db.conn
        .execute(PRE_103_CREATE_STATE)
        .await
        .expect("create the pre-#103 ledger");

    // One row's worth of `state_json`, reused for every row: this test is
    // about the count of legacy ids the fallback has to ask for, not about
    // what each row's recorded state says.
    let schema = normalized(&rich_schema());
    let ids = mint_ids(&schema, &IdsFile::default(), &[]);
    let legacy = snapshot(pbps_model::StateKind::Apply, &schema, &ids);
    let legacy_json = serde_json::to_string(&legacy).expect("serialize");

    // More than SQL Server's 2,098-user-parameter ceiling, so the setup
    // itself is inserted in chunks well under that same ceiling (one bound
    // parameter per row here) — this loop is not what the test is about, and
    // must not trip the very limit the assertion below exists to cross.
    const ROWS: usize = 2200;
    const INSERT_CHUNK: usize = 1000;
    let mut inserted = 0;
    while inserted < ROWS {
        let chunk = INSERT_CHUNK.min(ROWS - inserted);
        let mut sql = String::from(
            "INSERT INTO dbo.__pbps_state \
             (kind, git_sha, plan_checksum, state_json, operator, reason) VALUES ",
        );
        let mut params: Vec<pbps_db::Param<'_>> = Vec::with_capacity(chunk);
        for i in 0..chunk {
            if i > 0 {
                sql.push_str(", ");
            }
            let p = i + 1;
            sql.push_str(&format!(
                "('apply', NULL, NULL, @P{p}, 'bulk-legacy-operator', NULL)"
            ));
            params.push(legacy_json.as_str().into());
        }
        sql.push(';');
        db.conn
            .execute_with(&sql, &params)
            .await
            .expect("bulk-insert a chunk of legacy rows");
        inserted += chunk;
    }

    // No `ensure_tables` call: every one of these rows is legacy on a table
    // that has never been migrated, exactly like the case above.
    let rows = pbps_mssql::state::timeline(&mut db.conn, ROWS as u32)
        .await
        .expect("state list must succeed past the parameter ceiling, batched or not");
    assert_eq!(rows.len(), ROWS);
    assert!(
        rows.iter().all(|r| r.state.is_ok()),
        "every legacy row must parse, not just the ones inside one batch"
    );

    db.drop().await;
}

#[tokio::test]
#[ignore = "needs a live mssql"]
async fn constraint_name_validation_preserves_legal_index_sharing() {
    let mut db = TestDb::create("constraint_names179").await;
    let s = "dbo";
    let conn = &mut db.conn;
    let name = TableName::new(s, "child");
    conn.execute(&format!("CREATE TABLE {s}.parent (id int PRIMARY KEY); CREATE TABLE {s}.child (id int NOT NULL, CONSTRAINT shared CHECK (id > 0)); CREATE INDEX shared ON {s}.child(id)")).await.unwrap();
    let mut table = Table::default();
    table
        .columns
        .insert("id".into(), Column::new("int".parse().unwrap()).not_null());
    table.checks.insert(
        "shared".into(),
        pbps_model::CheckConstraint {
            expression: "id > 0".into(),
        },
    );
    table.indexes.insert(
        "shared".into(),
        Index {
            columns: vec![IndexColumn {
                key: pbps_model::IndexKey::Column("id".into()),
                descending: false,
                opclass: None,
                collation: None,
                opclass_parameters: Default::default(),
            }],
            include: vec![],
            unique: false,
            filter: None,
            method: Default::default(),
            storage_parameters: Default::default(),
            filegroup: None,
        },
    );
    assert!(Mssql.validate_table(&name, &table).is_empty());
    table.foreign_keys.insert(
        "shared".into(),
        ForeignKey {
            columns: vec!["id".into()],
            references_table: TableName::new(s, "parent"),
            references_columns: vec!["id".into()],
            on_delete: ReferentialAction::NoAction,
            on_update: ReferentialAction::NoAction,
        },
    );
    let problems = Mssql.validate_table(&name, &table);
    assert_eq!(problems.len(), 1, "{problems:?}");
    let problem = problems[0].to_string();
    for expected in ["foreign key", "check constraint", "shared"] {
        assert!(problem.contains(expected), "{problem}");
    }
    let error = conn
        .execute(&format!(
            "ALTER TABLE {s}.child ADD CONSTRAINT shared FOREIGN KEY (id) REFERENCES {s}.parent(id)"
        ))
        .await
        .unwrap_err();
    assert_eq!(
        error.server_error_code().as_deref(),
        Some("2714"),
        "{error}"
    );
    let fk = table.foreign_keys.remove("shared").unwrap();
    table.foreign_keys.insert("fk_child".into(), fk);
    assert!(Mssql.validate_table(&name, &table).is_empty());
    conn.execute(&format!(
        "ALTER TABLE {s}.child ADD CONSTRAINT fk_child FOREIGN KEY (id) REFERENCES {s}.parent(id)"
    ))
    .await
    .unwrap();
    db.drop().await;
}

#[tokio::test]
#[ignore = "needs a live database; run the engine's live-test script"]
async fn referenced_key_guards_use_actual_bindings_and_prior_removals() {
    use pbps_model::ConstraintChange;
    use pbps_model::IndexChange;
    use pbps_model::TableChange;
    use pbps_model::{Change, ChangeSet, PlannedChange, TableName};
    let db = TestDb::create("key_guard177").await;
    let mut conn = connect_live(&format!(
        "{};Database={}",
        conn_str().trim_end_matches(';'),
        db.name
    ))
    .await
    .unwrap();
    conn.begin(&Mssql.transaction_framing(&pbps_model::SessionZone::utc()))
        .await
        .unwrap();
    conn.execute("CREATE TABLE dbo.parent (id integer NOT NULL, CONSTRAINT old_key UNIQUE(id)); CREATE TABLE dbo.child (id integer CONSTRAINT child_fk REFERENCES dbo.parent(id)); ALTER TABLE dbo.parent ADD CONSTRAINT other_key UNIQUE(id);").await.unwrap();
    let parent = TableName::new("dbo", "parent");
    let child = TableName::new("dbo", "child");
    let drop_key = |name: &str| {
        Change::Constraint(ConstraintChange::DropUnique {
            table: parent.clone(),
            name: name.into(),
        })
    };
    let plan = |changes: Vec<Change>| ChangeSet {
        changes: changes.into_iter().map(PlannedChange::new).collect(),
    };
    conn.execute("CREATE TABLE dbo.indexed (id integer NOT NULL); CREATE UNIQUE INDEX standalone_key ON dbo.indexed(id); CREATE TABLE dbo.index_child (id integer CONSTRAINT index_fk REFERENCES dbo.indexed(id)); CREATE UNIQUE INDEX other_standalone ON dbo.indexed(id); CREATE INDEX ordinary_index ON dbo.indexed(id); CREATE UNIQUE INDEX filtered_index ON dbo.indexed(id) WHERE id > 0;").await.unwrap();
    let drop_index = |name: &str| {
        Change::Index(IndexChange::DropIndex {
            table: TableName::new("dbo", "indexed"),
            name: name.into(),
        })
    };
    for (name, blocked) in [
        ("standalone_key", true),
        ("other_standalone", false),
        ("ordinary_index", false),
        ("filtered_index", false),
    ] {
        let reports = fixture_key_drop_blockers(&mut conn, &plan(vec![drop_index(name)]))
            .await
            .unwrap();
        assert_eq!(
            reports.iter().any(|r| !r.blocking.is_empty()),
            blocked,
            "{name}: {reports:?}"
        );
    }
    let removed = plan(vec![
        Change::Constraint(ConstraintChange::DropForeignKey {
            table: TableName::new("dbo", "index_child"),
            name: "index_fk".into(),
        }),
        drop_index("standalone_key"),
    ]);
    assert!(
        fixture_key_drop_blockers(&mut conn, &removed)
            .await
            .unwrap()
            .iter()
            .all(|r| r.blocking.is_empty())
    );
    assert!(
        fixture_key_drop_blockers(&mut conn, &plan(vec![drop_index("missing")]))
            .await
            .is_err()
    );
    let reports = fixture_key_drop_blockers(&mut conn, &plan(vec![drop_key("other_key")]))
        .await
        .unwrap();
    assert!(
        reports.iter().all(|r| r.blocking.is_empty()),
        "the other key has the same columns but no binding: {reports:?}"
    );
    let reports = fixture_key_drop_blockers(&mut conn, &plan(vec![drop_key("old_key")]))
        .await
        .unwrap();
    assert_eq!(reports.len(), 1);
    assert!(
        reports[0].blocking.iter().any(|b| b.contains("child_fk")),
        "{reports:?}"
    );
    let fk = Change::Constraint(ConstraintChange::DropForeignKey {
        table: child.clone(),
        name: "child_fk".into(),
    });
    let reports =
        fixture_key_drop_blockers(&mut conn, &plan(vec![fk.clone(), drop_key("old_key")]))
            .await
            .unwrap();
    assert!(reports.iter().all(|r| r.blocking.is_empty()), "{reports:?}");
    let reports = fixture_key_drop_blockers(&mut conn, &plan(vec![drop_key("old_key"), fk]))
        .await
        .unwrap();
    assert!(
        !reports[0].blocking.is_empty(),
        "a later FK removal does not clear an earlier key drop"
    );
    let renamed_parent = TableName::new("dbo", "renamed_parent");
    let renamed_child = TableName::new("dbo", "renamed_child");
    let renamed = plan(vec![
        Change::Table(TableChange::RenameTable {
            uid: "t_aaaaaa".parse().unwrap(),
            from: parent.clone(),
            to: renamed_parent.clone(),
            defaults: Vec::new(),
        }),
        Change::Table(TableChange::RenameTable {
            uid: "t_bbbbbb".parse().unwrap(),
            from: child.clone(),
            to: renamed_child.clone(),
            defaults: Vec::new(),
        }),
        Change::Constraint(ConstraintChange::DropForeignKey {
            table: renamed_child,
            name: "child_fk".into(),
        }),
        Change::Constraint(ConstraintChange::DropUnique {
            table: renamed_parent,
            name: "old_key".into(),
        }),
    ]);
    assert!(
        fixture_key_drop_blockers(&mut conn, &renamed)
            .await
            .unwrap()
            .iter()
            .all(|r| r.blocking.is_empty())
    );
    assert!(
        fixture_key_drop_blockers(&mut conn, &plan(vec![drop_key("missing")]))
            .await
            .is_err(),
        "an absent existing key is not a successful dependency read"
    );
    conn.execute("CREATE USER key_guard177_reader WITHOUT LOGIN; GRANT VIEW DEFINITION, ALTER ON OBJECT::dbo.parent TO key_guard177_reader; GRANT VIEW DEFINITION, ALTER ON OBJECT::dbo.indexed TO key_guard177_reader; EXECUTE AS USER='key_guard177_reader';").await.unwrap();
    assert!(
        fixture_key_drop_blockers(&mut conn, &plan(vec![drop_index("ordinary_index")]))
            .await
            .unwrap()
            .is_empty(),
        "an ordinary index drop does not need database metadata grants"
    );
    assert!(
        fixture_key_drop_blockers(&mut conn, &plan(vec![drop_index("filtered_index")]))
            .await
            .expect(
                "a filtered unique index cannot back an FK and needs no database metadata grant"
            )
            .is_empty()
    );
    conn.execute("DROP INDEX filtered_index ON dbo.indexed; CREATE UNIQUE INDEX filtered_index ON dbo.indexed(id) WHERE id > 0;")
        .await
        .expect("the deployment account can replace the filtered index with parent-only grants");
    assert!(
        fixture_key_drop_blockers(&mut conn, &plan(vec![drop_index("standalone_key")]))
            .await
            .unwrap_err()
            .to_string()
            .contains("database VIEW DEFINITION")
    );
    let hidden = fixture_key_drop_blockers(&mut conn, &plan(vec![drop_key("old_key")]))
        .await
        .unwrap_err();
    assert!(
        hidden.to_string().contains("database VIEW DEFINITION"),
        "{hidden}"
    );
    conn.execute("REVERT; GRANT VIEW DEFINITION TO key_guard177_reader; EXECUTE AS USER='key_guard177_reader';").await.unwrap();
    let visible = fixture_key_drop_blockers(&mut conn, &plan(vec![drop_key("old_key")]))
        .await
        .unwrap();
    assert!(!visible[0].blocking.is_empty());
    conn.execute("REVERT").await.unwrap();
    conn.execute("CREATE ROLE key_guard177_denied; ALTER ROLE key_guard177_denied ADD MEMBER key_guard177_reader;").await.unwrap();
    for principal in ["key_guard177_reader", "key_guard177_denied"] {
        conn.execute(&format!("DENY VIEW DEFINITION ON OBJECT::dbo.child TO {principal}; EXECUTE AS USER='key_guard177_reader';")).await.unwrap();
        let denied = fixture_key_drop_blockers(&mut conn, &plan(vec![drop_key("old_key")]))
            .await
            .unwrap_err();
        assert!(denied.to_string().contains("metadata DENY"), "{denied}");
        conn.execute(&format!(
            "REVERT; REVOKE VIEW DEFINITION ON OBJECT::dbo.child FROM {principal};"
        ))
        .await
        .unwrap();
    }
    conn.execute("DENY VIEW DEFINITION ON OBJECT::dbo.child TO public")
        .await
        .unwrap();
    let owner = fixture_key_drop_blockers(&mut conn, &plan(vec![drop_key("old_key")]))
        .await
        .unwrap();
    assert!(
        !owner[0].blocking.is_empty(),
        "the owner still reads the actual FK despite a public denial"
    );
    conn.rollback(&Mssql.transaction_framing(&pbps_model::SessionZone::utc()))
        .await
        .unwrap();
    drop(conn);
    db.drop().await;
}

/// A foreign key this project does not declare is named before the widening
/// the engine is going to refuse (issue #503).
///
/// A bounded `varchar`/`nvarchar`/`varbinary` widening keeps its key and its
/// index, so the plan carries no key drop for the loop above to inspect, and
/// the differ's own retype maintenance recreates only the keys inside the
/// managed projection. An inbound key from a table this project does not
/// declare is therefore nobody's question until the statement runs. Measured
/// on 17.0.4075.5: `ALTER TABLE ... ALTER COLUMN` fails with 5074 naming the
/// constraint and then 4922, in both directions of the key, and the same
/// column with no key on it widens (DECISIONS 515).
#[tokio::test]
#[ignore = "needs a live database; run the engine's live-test script"]
async fn an_undeclared_key_on_a_retyped_column_is_named_before_the_widening() {
    use pbps_model::ColumnChange;
    use pbps_model::ConstraintChange;
    use pbps_model::TableChange;
    use pbps_model::{Change, ChangeSet, PlannedChange, TableName};
    let db = TestDb::create("retype503").await;
    let mut conn = connect_live(&format!(
        "{};Database={}",
        conn_str().trim_end_matches(';'),
        db.name
    ))
    .await
    .unwrap();
    conn.execute("EXEC(N'CREATE SCHEMA ext;');").await.unwrap();
    // Outside a transaction, deliberately: the premise below is a statement
    // the engine refuses, and a refused statement inside a transaction takes
    // the fixture down with it (`SET XACT_ABORT ON`). The database is thrown
    // away at the end instead.
    //
    // One family per pair: the managed parent holding the key, an undeclared
    // child pointing at it, and a lone table whose column carries no key at
    // all — the control that says the refusal is about the key and not about
    // the widening.
    for (family, spelling) in [
        ("varchar", "varchar(10)"),
        ("nvarchar", "nvarchar(10)"),
        ("varbinary", "varbinary(10)"),
    ] {
        conn.execute(&format!(
            "CREATE TABLE dbo.p_{family} (code {spelling} NOT NULL CONSTRAINT pk_{family} PRIMARY KEY); \
             CREATE TABLE ext.c_{family} (id int NOT NULL PRIMARY KEY, code {spelling} NOT NULL \
               CONSTRAINT fk_{family} FOREIGN KEY REFERENCES dbo.p_{family}(code)); \
             CREATE TABLE dbo.solo_{family} (code {spelling} NOT NULL CONSTRAINT pk_solo_{family} PRIMARY KEY);"
        ))
        .await
        .unwrap();
    }
    let plan = |changes: Vec<Change>| ChangeSet {
        changes: changes.into_iter().map(PlannedChange::new).collect(),
    };
    let widen = |table: &str, column: &str, spelling: &str, wider: &str| {
        Change::Column(ColumnChange::AlterColumnType {
            uid: "c_aaaaaa".parse().unwrap(),
            column: format!("{table}.{column}").parse().unwrap(),
            from: ty(spelling),
            to: ty(wider),
            from_nullable: false,
            to_nullable: false,
            through_external_partitions: false,
            from_collation: None,
            to_collation: None,
            using: None,
        })
    };
    for (family, spelling, wider) in [
        ("varchar", "varchar(10)", "varchar(20)"),
        ("nvarchar", "nvarchar(10)", "nvarchar(20)"),
        ("varbinary", "varbinary(10)", "varbinary(20)"),
    ] {
        // The premise, from the engine: the widening this plan asks for is the
        // one the engine refuses while the undeclared key stands.
        let refused = conn
            .execute(&format!(
                "ALTER TABLE dbo.p_{family} ALTER COLUMN code {wider} NOT NULL;"
            ))
            .await
            .unwrap_err();
        // 5074 is what the driver surfaces: the engine raises it first, naming
        // the constraint, and follows it with the general 4922.
        assert_eq!(
            refused.server_error_code().as_deref(),
            Some("5074"),
            "{refused}"
        );
        let reports = fixture_key_drop_blockers(
            &mut conn,
            &plan(vec![widen(
                &format!("dbo.p_{family}"),
                "code",
                spelling,
                wider,
            )]),
        )
        .await
        .unwrap();
        assert_eq!(
            reports
                .iter()
                .flat_map(|r| r.blocking.iter())
                .cloned()
                .collect::<Vec<_>>(),
            [format!("foreign key `fk_{family}` on ext.c_{family}")],
            "{family}: the undeclared child and its key are named: {reports:?}"
        );
        // The child side of the same key refuses the same way, so it is
        // reported the same way.
        let child = fixture_key_drop_blockers(
            &mut conn,
            &plan(vec![widen(
                &format!("ext.c_{family}"),
                "code",
                spelling,
                wider,
            )]),
        )
        .await
        .unwrap();
        assert!(
            child.iter().any(|r| r
                .blocking
                .contains(&format!("foreign key `fk_{family}` on ext.c_{family}"))),
            "{family}: the key blocks its own child's column too: {child:?}"
        );
        // The controls. A column with no key on it is not reported, and it
        // really does widen; and a plan that takes the key away first — which
        // is what the differ writes for a key it declares — is not reported
        // either.
        let solo = fixture_key_drop_blockers(
            &mut conn,
            &plan(vec![widen(
                &format!("dbo.solo_{family}"),
                "code",
                spelling,
                wider,
            )]),
        )
        .await
        .unwrap();
        assert!(
            solo.iter().all(|r| r.blocking.is_empty()),
            "{family}: a column no key names is not blocked: {solo:?}"
        );
        conn.execute(&format!(
            "ALTER TABLE dbo.solo_{family} ALTER COLUMN code {wider} NOT NULL;"
        ))
        .await
        .expect("the control widens, so the refusal above is the key's doing");
        let dropped = fixture_key_drop_blockers(
            &mut conn,
            &plan(vec![
                Change::Constraint(ConstraintChange::DropForeignKey {
                    table: TableName::new("ext", format!("c_{family}")),
                    name: format!("fk_{family}").into(),
                }),
                widen(&format!("dbo.p_{family}"), "code", spelling, wider),
            ]),
        )
        .await
        .unwrap();
        assert!(
            dropped.iter().all(|r| r.blocking.is_empty()),
            "{family}: a key this plan removes first blocks nothing: {dropped:?}"
        );
    }
    // The name the check asks the catalog about is the one the environment
    // has, not the one the declarations reached: a rename runs at rank 3 and
    // the retype at 9, so a plan carrying both must reverse the rename before
    // it can find the key.
    let renamed = plan(vec![
        Change::Table(TableChange::RenameTable {
            uid: "t_aaaaaa".parse().unwrap(),
            from: TableName::new("dbo", "p_varchar"),
            to: TableName::new("dbo", "p_renamed"),
            defaults: Vec::new(),
        }),
        Change::Column(ColumnChange::RenameColumn {
            uid: "c_bbbbbb".parse().unwrap(),
            table: TableName::new("dbo", "p_renamed"),
            from: "code".into(),
            to: "renamed".into(),
            table_was: None,
        }),
        Change::Column(ColumnChange::AlterColumnType {
            uid: "c_bbbbbb".parse().unwrap(),
            column: "dbo.p_renamed.renamed".parse().unwrap(),
            from: ty("varchar(10)"),
            to: ty("varchar(20)"),
            from_nullable: false,
            to_nullable: false,
            through_external_partitions: false,
            from_collation: None,
            to_collation: None,
            using: None,
        }),
    ]);
    let reports = fixture_key_drop_blockers(&mut conn, &renamed)
        .await
        .unwrap();
    assert_eq!(
        reports
            .iter()
            .flat_map(|r| r.blocking.iter())
            .cloned()
            .collect::<Vec<_>>(),
        ["foreign key `fk_varchar` on ext.c_varchar".to_owned()],
        "the pre-rename name is what the catalog is asked about: {reports:?}"
    );
    // A column the catalog does not have is a failed read, not a report of no
    // dependencies — the same rule the key side already follows.
    let absent = fixture_key_drop_blockers(
        &mut conn,
        &plan(vec![widen(
            "dbo.p_varchar",
            "missing",
            "varchar(10)",
            "varchar(20)",
        )]),
    )
    .await
    .unwrap_err();
    assert!(
        absent
            .to_string()
            .contains("absent from the readable catalog"),
        "{absent}"
    );
    // And the visibility rule the key side established holds here too: an
    // account that cannot see outside its own tables is refused rather than
    // told there is nothing there.
    conn.execute(
        "CREATE USER retype503_reader WITHOUT LOGIN; \
         GRANT VIEW DEFINITION, ALTER ON OBJECT::dbo.p_varchar TO retype503_reader; \
         EXECUTE AS USER='retype503_reader';",
    )
    .await
    .unwrap();
    let hidden = fixture_key_drop_blockers(
        &mut conn,
        &plan(vec![widen(
            "dbo.p_varchar",
            "code",
            "varchar(10)",
            "varchar(20)",
        )]),
    )
    .await
    .unwrap_err();
    assert!(
        hidden.to_string().contains("database VIEW DEFINITION"),
        "{hidden}"
    );
    conn.execute("REVERT").await.unwrap();
    drop(conn);
    db.drop().await;
}

#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn retyping_preserves_adopted_defaults_and_leaves_absence_absent() {
    let mut db = TestDb::create("retype_defaults180").await;
    db.conn.execute("CREATE TABLE dbo.[retype't] ([n]]x] int CONSTRAINT [df']]x] DEFAULT (1), other int DEFAULT (2), absent int);").await.unwrap();
    let before = pbps_mssql::catalog::introspect(&mut db.conn)
        .await
        .unwrap()
        .schema;
    let names = db
        .conn
        .query("SELECT name FROM sys.default_constraints ORDER BY name")
        .await
        .unwrap()
        .iter()
        .map(|r| r.try_get::<&str>("name").unwrap().unwrap().to_owned())
        .collect::<Vec<_>>();
    let mut after = before.clone();
    for table in after.tables.values_mut() {
        for column in table.columns.values_mut() {
            column.ty = ty("bigint");
        }
    }
    let ids = mint_ids(&before, &IdsFile::default(), &[]);
    let changes = plan(&before, &ids, &after, &ids);
    assert_eq!(
        changes.changes.len(),
        3,
        "unchanged defaults stay part of their column"
    );
    let result = try_apply(&mut db.conn, &changes).await;
    let observed = pbps_mssql::catalog::introspect(&mut db.conn)
        .await
        .unwrap()
        .schema;
    let actual_names = db
        .conn
        .query("SELECT name FROM sys.default_constraints ORDER BY name")
        .await
        .unwrap()
        .iter()
        .map(|r| r.try_get::<&str>("name").unwrap().unwrap().to_owned())
        .collect::<Vec<_>>();
    let inserted = db
        .conn
        .execute("INSERT dbo.[retype't] DEFAULT VALUES;")
        .await;
    let rows = db
        .conn
        .query("SELECT [n]]x] AS n, other, absent FROM dbo.[retype't]")
        .await
        .unwrap();
    db.drop().await;
    assert_eq!(result, Ok(()));
    assert_eq!(observed, after);
    assert!(plan(&observed, &ids, &after, &ids).is_empty());
    assert_eq!(
        actual_names, names,
        "both adopted and server-generated names survive"
    );
    inserted.unwrap();
    assert_eq!(rows[0].try_get::<i64>("n").unwrap(), Some(1));
    assert_eq!(rows[0].try_get::<i64>("other").unwrap(), Some(2));
    assert_eq!(rows[0].try_get::<i64>("absent").unwrap(), None);
}

#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn a_failed_retype_restores_the_default_it_temporarily_removed() {
    let mut db = TestDb::create("retype_default_rollback180").await;
    db.conn
        .execute("CREATE TABLE dbo.t (n int CONSTRAINT df_n DEFAULT 1); INSERT dbo.t VALUES (300);")
        .await
        .unwrap();
    let before = pbps_mssql::catalog::introspect(&mut db.conn)
        .await
        .unwrap()
        .schema;
    let mut after = before.clone();
    after
        .tables
        .get_mut(&TableName::new("dbo", "t"))
        .unwrap()
        .columns["n"]
        .ty = ty("tinyint");
    let ids = mint_ids(&before, &IdsFile::default(), &[]);
    let result = try_apply(&mut db.conn, &plan(&before, &ids, &after, &ids)).await;
    let observed = pbps_mssql::catalog::introspect(&mut db.conn)
        .await
        .unwrap()
        .schema;
    let insert = db.conn.execute("INSERT dbo.t DEFAULT VALUES;").await;
    let values = db
        .conn
        .query("SELECT n FROM dbo.t ORDER BY n")
        .await
        .unwrap();
    db.drop().await;
    assert!(
        result.is_err(),
        "the out-of-range stored row must refuse the conversion"
    );
    assert_eq!(observed, before);
    insert.unwrap();
    assert_eq!(values[0].try_get::<i32>("n").unwrap(), Some(1));
    assert_eq!(values[1].try_get::<i32>("n").unwrap(), Some(300));
}

#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn retyped_keys_checks_indexes_and_foreign_keys_converge_and_still_enforce() {
    use pbps_model::Change;
    use pbps_model::ConstraintChange;
    use pbps_model::IndexChange;
    let mut db = TestDb::create("retype_dependents180").await;
    db.conn.execute("CREATE TABLE dbo.p (id int NOT NULL CONSTRAINT pk_p PRIMARY KEY, u int CONSTRAINT uq_p UNIQUE, x int, CONSTRAINT ck_p CHECK(id > 0), CONSTRAINT fk_self FOREIGN KEY(u) REFERENCES dbo.p(id)); CREATE INDEX ix_key ON dbo.p(u); CREATE INDEX ix_include ON dbo.p(x) INCLUDE(id); CREATE INDEX ix_filter ON dbo.p(x) WHERE id > 0; CREATE INDEX ix_unrelated ON dbo.p(x); CREATE TABLE dbo.c (n int CONSTRAINT fk_c REFERENCES dbo.p(id)); INSERT dbo.p VALUES(1,1,7); INSERT dbo.c VALUES(1);").await.unwrap();
    let before = pbps_mssql::catalog::introspect(&mut db.conn)
        .await
        .unwrap()
        .schema;
    let mut after = before.clone();
    let parent = after.tables.get_mut(&TableName::new("dbo", "p")).unwrap();
    parent.columns["id"].ty = ty("bigint");
    parent.columns["u"].ty = ty("bigint");
    after
        .tables
        .get_mut(&TableName::new("dbo", "c"))
        .unwrap()
        .columns["n"]
        .ty = ty("bigint");
    let ids = mint_ids(&before, &IdsFile::default(), &[]);
    let changes = plan(&before, &ids, &after, &ids);
    assert!(!changes.changes.iter().any(
        |p| matches!(&p.change, Change::Index(IndexChange::DropIndex { name, .. }) if name.raw() == "ix_unrelated")
    ));
    assert_eq!(
        changes
            .changes
            .iter()
            .filter(|p| matches!(
                &p.change,
                Change::Constraint(ConstraintChange::DropForeignKey { .. })
            ))
            .count(),
        2
    );
    let result = try_apply(&mut db.conn, &changes).await;
    let observed = pbps_mssql::catalog::introspect(&mut db.conn)
        .await
        .unwrap()
        .schema;
    let fk_refused = db.conn.execute("INSERT dbo.c VALUES(2)").await.is_err();
    let check_refused = db
        .conn
        .execute("INSERT dbo.p VALUES(-1,NULL,7)")
        .await
        .is_err();
    let unique_refused = db.conn.execute("INSERT dbo.p VALUES(2,1,7)").await.is_err();
    db.drop().await;
    assert_eq!(result, Ok(()));
    assert_eq!(observed, after);
    assert!(plan(&observed, &ids, &after, &ids).is_empty());
    assert!(fk_refused && check_refused && unique_refused);
}

#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn widening_a_referenced_string_keeps_its_key_but_rebuilds_the_fk_and_filter() {
    use pbps_model::Change;
    use pbps_model::ConstraintChange;
    use pbps_model::IndexChange;
    let mut db = TestDb::create("retype_width180").await;
    db.conn.execute("CREATE TABLE dbo.p (n varchar(10) NOT NULL CONSTRAINT pk_p PRIMARY KEY, x int, CONSTRAINT ck_p CHECK(n <> '')); CREATE INDEX ix_n ON dbo.p(n); CREATE INDEX ix_filter ON dbo.p(x) WHERE n IS NOT NULL; CREATE TABLE dbo.c (n varchar(10) CONSTRAINT fk_c REFERENCES dbo.p(n)); INSERT dbo.p VALUES('one',1); INSERT dbo.c VALUES('one');").await.unwrap();
    let before = pbps_mssql::catalog::introspect(&mut db.conn)
        .await
        .unwrap()
        .schema;
    let mut after = before.clone();
    after
        .tables
        .get_mut(&TableName::new("dbo", "p"))
        .unwrap()
        .columns["n"]
        .ty = ty("varchar(20)");
    after
        .tables
        .get_mut(&TableName::new("dbo", "c"))
        .unwrap()
        .columns["n"]
        .ty = ty("varchar(20)");
    let ids = mint_ids(&before, &IdsFile::default(), &[]);
    let changes = plan(&before, &ids, &after, &ids);
    assert_eq!(changes.changes.len(), 6, "{changes:?}");
    assert!(!changes.changes.iter().any(|p| matches!(
        &p.change,
        Change::Constraint(ConstraintChange::SetPrimaryKey { .. }) | Change::Constraint(ConstraintChange::DropCheck { .. })
    ) || matches!(&p.change, Change::Index(IndexChange::DropIndex { name, .. }) if name.raw() == "ix_n")));
    let result = try_apply(&mut db.conn, &changes).await;
    let observed = pbps_mssql::catalog::introspect(&mut db.conn)
        .await
        .unwrap()
        .schema;
    let refused = db
        .conn
        .execute("INSERT dbo.c VALUES('missing')")
        .await
        .is_err();
    db.drop().await;
    assert_eq!(result, Ok(()));
    assert_eq!(observed, after);
    assert!(refused);
}

#[test]
fn retype_dependency_plans_preserve_identity_and_do_not_duplicate_explicit_changes() {
    use pbps_model::ConstraintChange;
    use pbps_model::{Change, CheckConstraint, Hints};
    let parent_name = TableName::new("dbo", "p");
    let child_name = TableName::new("dbo", "c");
    let mut parent = Table::default();
    parent
        .columns
        .insert("n".into(), Column::new(ty("int")).not_null());
    parent
        .columns
        .insert("other".into(), Column::new(ty("int")));
    parent.primary_key = Some(PrimaryKey {
        name: None,
        columns: vec!["n".into()],
        storage_parameters: Default::default(),
        filegroup: None,
    });
    parent.unique.insert(
        "uq".into(),
        UniqueConstraint {
            columns: vec!["n".into()],
            storage_parameters: Default::default(),
            filegroup: None,
        },
    );
    parent.checks.insert(
        "ck".into(),
        CheckConstraint {
            expression: "n > 0".into(),
        },
    );
    let mut child = Table::default();
    child.columns.insert("n".into(), Column::new(ty("int")));
    child.foreign_keys.insert(
        "fk".into(),
        ForeignKey {
            columns: vec!["n".into()],
            references_table: parent_name.clone(),
            references_columns: vec!["n".into()],
            on_delete: ReferentialAction::NoAction,
            on_update: ReferentialAction::NoAction,
        },
    );
    let mut before = Schema::default();
    before.tables.insert(parent_name.clone(), parent);
    before.tables.insert(child_name.clone(), child);
    let ids = mint_ids(&before, &IdsFile::default(), &[]);
    assert!(plan(&before, &ids, &before, &ids).is_empty());
    let mut after = before.clone();
    after.tables.get_mut(&parent_name).unwrap().columns["n"].ty = ty("bigint");
    after.tables.get_mut(&child_name).unwrap().columns["n"].ty = ty("bigint");
    // The default trait answer adds no dependency maintenance on other engines.
    let other = pbps_diff::diff(
        pbps_diff::Side {
            schema: &before,
            ids: &ids,
        },
        pbps_diff::Side {
            schema: &after,
            ids: &ids,
        },
        &pbps_dialect::MinimalDialect,
        &Hints::default(),
    )
    .unwrap();
    assert_eq!(other.changes.len(), 2);
    for explicit in [false, true] {
        let mut wanted = after.clone();
        if explicit {
            let parent = wanted.tables.get_mut(&parent_name).unwrap();
            parent
                .unique
                .get_mut("uq")
                .unwrap()
                .columns
                .push("other".into());
            parent.checks.clear();
            wanted
                .tables
                .get_mut(&child_name)
                .unwrap()
                .foreign_keys
                .get_mut("fk")
                .unwrap()
                .on_delete = ReferentialAction::Cascade;
        }
        let changes = plan(&before, &ids, &wanted, &ids);
        let count =
            |test: fn(&Change) -> bool| changes.changes.iter().filter(|p| test(&p.change)).count();
        assert_eq!(
            count(|c| matches!(
                c,
                Change::Constraint(ConstraintChange::DropForeignKey { .. })
            )),
            1
        );
        assert_eq!(
            count(|c| matches!(
                c,
                Change::Constraint(ConstraintChange::AddForeignKey { .. })
            )),
            1
        );
        assert_eq!(
            count(|c| matches!(c, Change::Constraint(ConstraintChange::DropUnique { .. }))),
            1
        );
        assert_eq!(
            count(|c| matches!(c, Change::Constraint(ConstraintChange::AddUnique { .. }))),
            1
        );
        assert_eq!(
            count(|c| matches!(c, Change::Constraint(ConstraintChange::DropCheck { .. }))),
            1
        );
        assert_eq!(
            count(|c| matches!(c, Change::Constraint(ConstraintChange::AddCheck { .. }))),
            usize::from(!explicit)
        );
        assert!(matches!(
            changes.changes[0].change,
            Change::Constraint(ConstraintChange::DropForeignKey { .. })
        ));
        assert!(matches!(
            changes.changes.last().unwrap().change,
            Change::Constraint(ConstraintChange::AddForeignKey { .. })
        ));
    }
    let new_parent = TableName::new("dbo", "renamed");
    let mut renamed = after.tables.remove(&parent_name).unwrap();
    let column = renamed.columns.shift_remove("n").unwrap();
    renamed.columns.insert("wide".into(), column);
    renamed.primary_key.as_mut().unwrap().columns = vec!["wide".into()];
    renamed.unique.get_mut("uq").unwrap().columns = vec!["wide".into()];
    renamed.checks.get_mut("ck").unwrap().expression = "wide > 0".into();
    after.tables.insert(new_parent.clone(), renamed);
    let fk = after
        .tables
        .get_mut(&child_name)
        .unwrap()
        .foreign_keys
        .get_mut("fk")
        .unwrap();
    fk.references_table = new_parent.clone();
    fk.references_columns = vec!["wide".into()];
    let renamed_ids = mint_ids(
        &after,
        &ids,
        &[
            Intent::RenameTable {
                from: parent_name,
                to: new_parent.clone(),
            },
            Intent::RenameColumn {
                table: new_parent.clone(),
                from: "n".into(),
                to: "wide".into(),
            },
        ],
    );
    let changes = plan(&before, &ids, &after, &renamed_ids);
    assert!(changes.changes.iter().any(|p| matches!(&p.change,
        Change::Constraint(ConstraintChange::SetPrimaryKey { table, from: None, to: Some(key), .. })
        if table == &new_parent && key.columns == [pbps_model::ColumnName::from("wide")])));
    assert!(changes.changes.iter().any(|p| matches!(&p.change,
        Change::Constraint(ConstraintChange::AddForeignKey { constraint, .. }) if constraint.references_table == new_parent
            && constraint.references_columns == [pbps_model::ColumnName::from("wide")])));
}

#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn unmodelled_check_and_unique_write_behavior_is_inventoried_before_rebuild() {
    let mut db = TestDb::create("retype_enforcement180").await;
    for (suffix, setup, expected) in [
        (
            "check_disabled",
            "ALTER TABLE dbo.t NOCHECK CONSTRAINT ck;",
            "check constraint `ck`",
        ),
        (
            "check_untrusted",
            "ALTER TABLE dbo.t NOCHECK CONSTRAINT ck; ALTER TABLE dbo.t CHECK CONSTRAINT ck;",
            "check constraint `ck`",
        ),
        (
            "check_replication",
            "ALTER TABLE dbo.t DROP CONSTRAINT ck; ALTER TABLE dbo.t ADD CONSTRAINT ck CHECK NOT FOR REPLICATION (n > 0);",
            "check constraint `ck`",
        ),
        (
            "unique_disabled",
            "CREATE UNIQUE INDEX ux ON dbo.t(n); ALTER INDEX ux ON dbo.t DISABLE;",
            "unique index `ux`",
        ),
        (
            "unique_ignore",
            "CREATE UNIQUE INDEX ux ON dbo.t(n,x) WITH (IGNORE_DUP_KEY=ON);",
            "unique index `ux`",
        ),
        (
            "pk_ignore",
            "ALTER TABLE dbo.t ADD CONSTRAINT pk PRIMARY KEY(n) WITH (IGNORE_DUP_KEY=ON);",
            "key constraint `pk`",
        ),
        (
            "uq_ignore",
            "ALTER TABLE dbo.t ADD CONSTRAINT uq UNIQUE(n,x) WITH (IGNORE_DUP_KEY=ON);",
            "key constraint `uq`",
        ),
        (
            "uq_disabled",
            "ALTER TABLE dbo.t ADD CONSTRAINT uq UNIQUE(n); ALTER INDEX uq ON dbo.t DISABLE;",
            "key constraint `uq`",
        ),
    ] {
        db.conn
            .execute(
                "CREATE TABLE dbo.t(n int NOT NULL CONSTRAINT ck CHECK(n > 0), x int NOT NULL);",
            )
            .await
            .unwrap();
        db.conn.execute(setup).await.unwrap();
        let pulled = pbps_mssql::catalog::introspect(&mut db.conn).await.unwrap();
        db.conn.execute("DROP TABLE dbo.t").await.unwrap();
        assert_eq!(
            pulled.limitations.len(),
            1,
            "{suffix}: {:?}",
            pulled.limitations
        );
        assert!(
            pulled.limitations[0].detail.contains(expected),
            "{suffix}: {:?}",
            pulled.limitations
        );
        assert_eq!(
            pulled.limitations[0].target.object_name(),
            TableName::new("dbo", "t")
        );
    }
    // Access-path-only differences retain the existing storage-policy boundary.
    db.conn.execute("CREATE TABLE dbo.t(n int NOT NULL CONSTRAINT pk PRIMARY KEY, v int CONSTRAINT uq UNIQUE, CONSTRAINT ck CHECK(n > 0)); CREATE INDEX ix ON dbo.t(n); ALTER INDEX ix ON dbo.t DISABLE;").await.unwrap();
    let ordinary = pbps_mssql::catalog::introspect(&mut db.conn).await.unwrap();
    db.drop().await;
    assert!(
        ordinary.limitations.is_empty(),
        "{:?}",
        ordinary.limitations
    );
    let t = &ordinary.schema.tables[&TableName::new("dbo", "t")];
    assert!(
        t.primary_key.is_some()
            && t.unique.contains_key("uq")
            && t.checks.contains_key("ck")
            && t.indexes.contains_key("ix")
    );
}

#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn retyping_an_included_column_recreates_fks_bound_to_its_unique_index() {
    use pbps_model::Change;
    use pbps_model::ConstraintChange;
    let mut db = TestDb::create("retype_included_fk180").await;
    let mut results = Vec::new();
    for unique in [false, true] {
        db.conn
            .execute("CREATE TABLE dbo.p (x int NOT NULL, n int);")
            .await
            .unwrap();
        if !unique {
            db.conn
                .execute("ALTER TABLE dbo.p ADD CONSTRAINT uq_p UNIQUE(x)")
                .await
                .unwrap();
        }
        db.conn.execute(&format!("CREATE {}INDEX ix_p ON dbo.p(x) INCLUDE(n); CREATE TABLE dbo.c (x int CONSTRAINT fk_c REFERENCES dbo.p(x)); INSERT dbo.p VALUES(1,7); INSERT dbo.c VALUES(1);", if unique { "UNIQUE " } else { "" })).await.unwrap();
        let before = pbps_mssql::catalog::introspect(&mut db.conn)
            .await
            .unwrap()
            .schema;
        let mut after = before.clone();
        after
            .tables
            .get_mut(&TableName::new("dbo", "p"))
            .unwrap()
            .columns["n"]
            .ty = ty("bigint");
        let ids = mint_ids(&before, &IdsFile::default(), &[]);
        let changes = plan(&before, &ids, &after, &ids);
        let fk_drops = changes
            .changes
            .iter()
            .filter(|p| {
                matches!(
                    p.change,
                    Change::Constraint(ConstraintChange::DropForeignKey { .. })
                )
            })
            .count();
        let result = try_apply(&mut db.conn, &changes).await;
        let observed = pbps_mssql::catalog::introspect(&mut db.conn)
            .await
            .unwrap()
            .schema;
        let refused = db.conn.execute("INSERT dbo.c VALUES(2)").await.is_err();
        db.conn
            .execute("DROP TABLE dbo.c; DROP TABLE dbo.p;")
            .await
            .unwrap();
        results.push((
            unique,
            fk_drops,
            result,
            observed == after,
            plan(&observed, &ids, &after, &ids).is_empty(),
            refused,
        ));
    }
    db.drop().await;
    for (unique, fk_drops, result, converged, next_empty, enforced) in results {
        assert_eq!(fk_drops, usize::from(unique));
        assert_eq!(result, Ok(()));
        assert!(converged && next_empty && enforced);
    }
}

/// A planned NULL breaks the child's reference before the parent delete.
/// Omitting that comparable value retains the stored reference in the probe.
#[tokio::test]
#[ignore = "needs live SQL Server"]
async fn a_child_this_plan_sets_to_null_is_not_counted_against_its_parents_delete() {
    use pbps_model::{DataMode, Row, RowKey, TableData, Value};

    async fn count(conn: &mut Conn, sql: &str) -> i32 {
        conn.query(sql).await.expect("count")[0]
            .try_get_at(0)
            .unwrap()
            .unwrap()
    }

    let parent = TableName::new("dbo", "parent");
    let child = TableName::new("dbo", "child");
    let mut p = Table::default();
    p.columns
        .insert("code".into(), Column::new(ty("varchar(20)")).not_null());
    p.primary_key = Some(PrimaryKey {
        name: None,
        columns: vec!["code".into()],
        storage_parameters: Default::default(),
        filegroup: None,
    });
    let mut c = p.clone();
    c.columns
        .insert("parent".into(), Column::new(ty("varchar(20)")));
    c.foreign_keys.insert(
        "fk_child".into(),
        ForeignKey {
            columns: vec!["parent".into()],
            references_table: parent.clone(),
            references_columns: vec!["code".into()],
            on_delete: ReferentialAction::NoAction,
            on_update: ReferentialAction::NoAction,
        },
    );
    p.data = Some(TableData {
        mode: DataMode::Exact,
        rows: [
            (RowKey::from("old"), Row::default()),
            (RowKey::from("keep"), Row::default()),
        ]
        .into_iter()
        .collect(),
    });
    c.data = Some(TableData {
        mode: DataMode::Exact,
        rows: [(
            RowKey::from("c1"),
            [("parent".into(), Value::Text("old".into()))]
                .into_iter()
                .collect(),
        )]
        .into_iter()
        .collect(),
    });
    let mut before = Schema::default();
    before.tables.insert(parent.clone(), p);
    before.tables.insert(child.clone(), c);
    let ids = mint_ids(&before, &IdsFile::default(), &[]);
    let mut db = TestDb::create("delete_null207").await;
    apply(
        &mut db.conn,
        &plan(&Schema::default(), &IdsFile::default(), &before, &ids),
    )
    .await;

    let mut after = before.clone();
    after
        .tables
        .get_mut(&parent)
        .unwrap()
        .data
        .as_mut()
        .unwrap()
        .rows
        .remove(&RowKey::from("old"));
    // Negative control: a child this plan leaves on the parent still blocks it.
    let blocked = plan(&before, &ids, &after, &ids);
    let blocked_probe = Mssql
        .fixture_preflight(&blocked)
        .probes
        .into_iter()
        .find(|p| p.description.contains("row `old`"))
        .expect("delete probe");
    let blocked_count = count(&mut db.conn, &blocked_probe.sql).await;
    let blocked_apply = try_apply(&mut db.conn, &blocked).await;

    // The same literal also reaches inserted-row arrival checks. A new NULL
    // reference must not be mistaken for an arrival on the deleted parent.
    after
        .tables
        .get_mut(&child)
        .unwrap()
        .data
        .as_mut()
        .unwrap()
        .rows
        .extend(["c1", "c2"].map(|key| {
            (
                RowKey::from(key),
                [("parent".into(), Value::Null)].into_iter().collect(),
            )
        }));
    let changes = plan(&before, &ids, &after, &ids);
    let probes = Mssql.fixture_preflight(&changes).probes;
    let mut counts = Vec::new();
    for probe in &probes {
        counts.push((
            probe.description.clone(),
            count(&mut db.conn, &probe.sql).await,
        ));
    }
    // Execute the real ordered statements, including their transactional guards.
    let applied = try_apply(&mut db.conn, &changes).await;
    let old = count(
        &mut db.conn,
        "SELECT COUNT(*) FROM dbo.parent WHERE code = 'old';",
    )
    .await;
    let keep = count(
        &mut db.conn,
        "SELECT COUNT(*) FROM dbo.parent WHERE code = 'keep';",
    )
    .await;
    let nulled = count(
        &mut db.conn,
        "SELECT COUNT(*) FROM dbo.child WHERE code IN ('c1', 'c2') AND parent IS NULL;",
    )
    .await;
    db.drop().await;

    assert_eq!(blocked_count, 1, "an unchanged child must still be counted");
    let refusal = blocked_apply.expect_err("the unchanged child blocks the delete");
    assert!(
        refusal.contains("arrived after this plan was checked"),
        "{refusal}"
    );
    assert!(
        counts
            .iter()
            .any(|(description, _)| description.contains("row `old`")),
        "{counts:?}"
    );
    assert!(
        counts.iter().all(|(_, n)| *n == 0),
        "the row this plan sets to NULL must leave the pre-delete count: {counts:?}"
    );
    assert!(applied.is_ok(), "{applied:?}");
    assert_eq!(
        (old, keep, nulled),
        (0, 1, 2),
        "only the planned parent disappears and both children hold NULL"
    );
}

/// A deploy that skips a revision: `note` was dropped in one, and the next
/// renamed `label` into the name it gave up. The differ has to hand the engine
/// the drop first, and the engine is what says so (issue #398).
///
/// Both orders are run here, on one table: the reversed one inside a
/// transaction that rolls back, so its refusal is evidence rather than debris,
/// and the planned one for real. Reverting the ordering fix makes the planned
/// order the reversed one, and this test fails on the engine's own message.
#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn a_dropped_columns_name_is_free_before_the_rename_that_reuses_it() {
    let table = |columns: &[(&str, &str)]| {
        let mut t = Table::default();
        for (name, spec) in columns {
            let column = Column::new(ty(spec));
            t.columns.insert(
                (*name).into(),
                if *name == "code" {
                    column.not_null()
                } else {
                    column
                },
            );
        }
        // Named, so the introspected key is comparable with the declared
        // one: an unnamed key comes back wearing the engine's own
        // `PK__s__357D4CF8…`.
        t.primary_key = Some(PrimaryKey {
            name: Some("pk_s".into()),
            columns: vec!["code".into()],
            storage_parameters: Default::default(),
            filegroup: None,
        });
        t
    };
    let named = TableName::new("dbo", "s");
    let schema_of = |t: Table| {
        let mut s = Schema::default();
        s.tables.insert(named.clone(), t);
        s
    };
    // The three declarations of the history: the deployed one, the revision
    // nobody deployed, and the one this plan is for.
    // The two columns differ on purpose: identical ones would let the closing
    // apply guard's own half of this pass for the wrong reason, with nothing
    // for its comparison to disagree about (DECISIONS 474).
    let base = schema_of(table(&[
        ("code", "varchar(20)"),
        ("label", "nvarchar(50)"),
        ("note", "int"),
    ]));
    let intermediate = schema_of(table(&[("code", "varchar(20)"), ("label", "nvarchar(50)")]));
    let declared = schema_of(table(&[("code", "varchar(20)"), ("note", "nvarchar(50)")]));

    let base_ids = mint_ids(&base, &IdsFile::default(), &[]);
    let intermediate_ids = mint_ids(
        &intermediate,
        &base_ids,
        &[Intent::DropColumn {
            column: named.column("note"),
            reason: "gone".parse().unwrap(),
        }],
    );
    let declared_ids = mint_ids(
        &declared,
        &intermediate_ids,
        &[Intent::RenameColumn {
            table: named.clone(),
            from: "label".into(),
            to: "note".into(),
        }],
    );

    let mut db = TestDb::create("reused_column_name398").await;
    apply(
        &mut db.conn,
        &plan(&Schema::default(), &IdsFile::default(), &base, &base_ids),
    )
    .await;
    let state = pbps_mssql::catalog::introspect(&mut db.conn)
        .await
        .expect("introspect the baseline");

    let migration = plan(&state.schema, &base_ids, &declared, &declared_ids);
    let at = |f: fn(&pbps_model::Change) -> bool| {
        migration
            .changes
            .iter()
            .position(|p| f(&p.change))
            .unwrap_or_else(|| panic!("{migration:?}"))
    };
    let drop_at = at(
        |c| matches!(c, pbps_model::Change::Column(pbps_model::ColumnChange::DropColumn { column, .. }) if column.name == "note".into()),
    );
    let rename_at = at(
        |c| matches!(c, pbps_model::Change::Column(pbps_model::ColumnChange::RenameColumn { to, .. }) if to.raw() == "note"),
    );
    assert!(
        drop_at < rename_at,
        "the drop must free the name first: {migration:?}"
    );

    // The order the differ used to emit, refused by the engine and rolled
    // back: `Msg 15335`, measured here rather than quoted.
    let mut reversed = migration.clone();
    reversed.changes.reverse();
    let refused = try_apply(&mut db.conn, &reversed)
        .await
        .expect_err("the engine must refuse the rename while the old column holds the name");
    assert!(
        refused.contains("already in use as a COLUMN name"),
        "{refused}"
    );

    apply(&mut db.conn, &migration).await;
    let after = pbps_mssql::catalog::introspect(&mut db.conn)
        .await
        .expect("introspect the result");
    db.drop().await;
    assert_eq!(after.schema, normalized(&declared));
}

#[path = "live/row_security.rs"]
mod row_security;

#[path = "live/self_reference.rs"]
mod self_reference;

#[path = "live/key_spelling.rs"]
mod key_spelling;

#[path = "live/doctor_select.rs"]
mod doctor_select;

#[path = "live/capture2141.rs"]
mod capture2141;

#[path = "live/binding619.rs"]
mod binding619;

#[path = "live/last_column2963.rs"]
mod last_column2963;

/// #351. Every declared and recorded schema used to be bound into one
/// schema-permission statement, so an estate with more schemas than the
/// server's parameter ceiling read the whole schema answer as unreadable. The
/// read is now asked in pieces, and each schema is answered exactly once.
#[tokio::test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
async fn doctor_reads_the_permissions_of_more_schemas_than_one_statement_can_bind() {
    let mut db = TestDb::create("schemachunks").await;
    // Past the ceiling on its own, before the permission names are counted.
    let count = 2_150;
    db.conn
        .execute(&format!(
            "DECLARE @i int = 0; DECLARE @s nvarchar(100); \
             WHILE @i < {count} BEGIN \
               SET @s = N'CREATE SCHEMA [s' + CAST(@i AS nvarchar(10)) + N']'; \
               EXEC (@s); \
               SET @i += 1; \
             END"
        ))
        .await
        .expect("create the schemas");
    let schemas: Vec<String> = (0..count).map(|i| format!("s{i}")).collect();
    let held = pbps_mssql::doctor::permissions(
        &mut db.conn,
        &[],
        &schemas,
        &Default::default(),
        &pbps_mssql::doctor::GrantTargets::default(),
        &pbps_mssql::doctor::DataTables::new(),
        &Default::default(),
        &pbps_model::IdsFile::default(),
    )
    .await
    .expect("the schema answer is readable however many schemas there are");
    assert!(held.absent_schemas.is_empty(), "{:?}", held.absent_schemas);
    for schema in &schemas {
        let perms = held
            .schemas
            .get(schema)
            .unwrap_or_else(|| panic!("{schema} was not asked about"));
        // The administrator holds everything, so an empty set would be a
        // schema whose rows went missing between the pieces.
        assert!(perms.contains("ALTER"), "{schema}: {perms:?}");
    }
    assert!(pbps_mssql::doctor::missing(&held).is_empty());

    // The same two lists on the grant side: schemas a role is granted on, and
    // the managed roles themselves, each past the ceiling alone.
    let granted = pbps_mssql::doctor::GrantTargets {
        schemas: schemas.clone(),
        roles: (0..count).map(|i| format!("r{i}").into()).collect(),
        ..Default::default()
    };
    let held = pbps_mssql::doctor::permissions(
        &mut db.conn,
        &[],
        &[],
        &Default::default(),
        &granted,
        &pbps_mssql::doctor::DataTables::new(),
        &Default::default(),
        &pbps_model::IdsFile::default(),
    )
    .await
    .expect("the grant-side answer is readable however many schemas and roles there are");
    for schema in &schemas {
        assert!(
            held.granted_schemas.contains_key(schema),
            "{schema} was not asked about"
        );
    }
    db.drop().await;
}

/// #352. A recorded table the project now declares in another schema is an
/// identity-preserving move, `ALTER SCHEMA dest TRANSFER`, which needs
/// `CONTROL` on the table and `ALTER` on the destination and nothing on the
/// source. `doctor` must not demand the managed schema set on that source.
/// The same recorded table with no declaration is a drop, and still does.
#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn a_moved_table_does_not_keep_its_source_schema_managed_but_a_dropped_one_does() {
    let mut db = TestDb::create("doctormovedtable").await;
    db.conn
        .execute(
            "EXEC('CREATE SCHEMA legacy'); EXEC('CREATE SCHEMA modern'); \
             CREATE TABLE legacy.t (id int NOT NULL); \
             CREATE USER deployer WITHOUT LOGIN; GRANT VIEW DEFINITION TO deployer; \
             GRANT CONTROL ON legacy.t TO deployer; GRANT ALTER ON SCHEMA::modern TO deployer;",
        )
        .await
        .unwrap();
    pbps_mssql::state::ensure_tables(&mut db.conn)
        .await
        .unwrap();
    // The ledger has to be readable, or neither call sees a recorded table
    // at all and the drop negative below would pass for the wrong reason.
    db.conn
        .execute("GRANT SELECT ON SCHEMA::dbo TO deployer;")
        .await
        .unwrap();
    let uid: pbps_model::Uid = "t_aaaaaa".parse().unwrap();
    let mut recorded = Schema::default();
    recorded
        .tables
        .insert(TableName::new("legacy", "t"), Table::default());
    let mut recorded_ids = IdsFile::default();
    recorded_ids
        .tables
        .insert(uid.clone(), TableName::new("legacy", "t"));
    pbps_mssql::state::record(
        &mut db.conn,
        &StateSnapshot::new(
            pbps_model::StateKind::Apply,
            "mssql",
            recorded,
            recorded_ids,
            "live-test",
        ),
    )
    .await
    .unwrap();

    let mut moved_ids = IdsFile::default();
    moved_ids
        .tables
        .insert(uid.clone(), TableName::new("modern", "t"));
    db.conn
        .execute("EXECUTE AS USER = 'deployer';")
        .await
        .unwrap();
    let moved = pbps_mssql::doctor::permissions(
        &mut db.conn,
        &[TableName::new("modern", "t")],
        &["modern".to_owned()],
        &Default::default(),
        &Default::default(),
        &Default::default(),
        &Default::default(),
        &moved_ids,
    )
    .await
    .unwrap();
    let dropped = pbps_mssql::doctor::permissions(
        &mut db.conn,
        &[],
        &[],
        &Default::default(),
        &Default::default(),
        &Default::default(),
        &Default::default(),
        &IdsFile::default(),
    )
    .await
    .unwrap();
    // Measured, not assumed: this account can make the move with what it
    // holds, and nothing on `legacy` is part of that.
    let transferred = db
        .conn
        .execute("ALTER SCHEMA modern TRANSFER legacy.t;")
        .await;
    db.conn.execute("REVERT;").await.unwrap();
    transferred.expect("CONTROL on the table and ALTER on the destination make the move");

    assert!(!moved.schemas.contains_key("legacy"), "{moved:?}");
    assert!(
        !pbps_mssql::doctor::missing(&moved)
            .iter()
            .any(|gap| gap.securable() == "SCHEMA::[legacy]"),
        "{moved:?}"
    );
    // The negative: no declaration keeps the table, so it is a drop, and its
    // schema is still asked for the managed set.
    assert!(
        pbps_mssql::doctor::missing(&dropped)
            .iter()
            .any(|gap| gap.permission == "ALTER" && gap.securable() == "SCHEMA::[legacy]"),
        "{dropped:?}"
    );
    db.drop().await;
}

/// #355. A recorded view, procedure or function that the declarations no
/// longer name is a pending `DROP` in its schema, as a recorded table is. When
/// it is the last managed object there, `doctor` must still ask for `ALTER` on
/// that schema. Once the drop is recorded, the schema is no longer managed.
#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn a_recorded_module_keeps_its_schema_in_the_readiness_check_until_its_drop() {
    for (kind, name, create) in [
        (
            pbps_model::ModuleKind::View,
            "legacy.v",
            "CREATE VIEW legacy.v AS SELECT 1 AS x",
        ),
        (
            pbps_model::ModuleKind::Procedure,
            "legacy.p",
            "CREATE PROCEDURE legacy.p AS SELECT 1",
        ),
        (
            pbps_model::ModuleKind::Function,
            "legacy.f",
            "CREATE FUNCTION legacy.f() RETURNS int AS BEGIN RETURN 1 END",
        ),
    ] {
        let mut db = TestDb::create("doctorrecordedmodule").await;
        db.conn
            .execute(
                "EXEC('CREATE SCHEMA legacy'); CREATE USER deployer WITHOUT LOGIN; \
                 GRANT VIEW DEFINITION TO deployer;",
            )
            .await
            .unwrap();
        db.conn
            .execute(&format!("EXEC('{}')", create.replace('\'', "''")))
            .await
            .unwrap();
        pbps_mssql::state::ensure_tables(&mut db.conn)
            .await
            .unwrap();
        // Readable, or the recorded state is invisible and the check below
        // would pass for the wrong reason.
        db.conn
            .execute("GRANT SELECT ON SCHEMA::dbo TO deployer;")
            .await
            .unwrap();
        let mut recorded = Schema::default();
        recorded.modules.insert(
            pbps_model::ModuleId::Named(name.parse().unwrap()),
            pbps_model::Module {
                kind,
                description: None,
                definition: create.to_owned(),
                options: Default::default(),
            },
        );
        pbps_mssql::state::record(
            &mut db.conn,
            &StateSnapshot::new(
                pbps_model::StateKind::Apply,
                "mssql",
                recorded,
                IdsFile::default(),
                "live-test",
            ),
        )
        .await
        .unwrap();
        let held = doctor_as_deployer(&mut db.conn).await;
        assert!(
            pbps_mssql::doctor::missing(&held)
                .iter()
                .any(|gap| gap.permission == "ALTER" && gap.securable() == "SCHEMA::[legacy]"),
            "{name}: {held:?}"
        );

        // The drop is recorded: the schema is no longer this project's.
        pbps_mssql::state::record(
            &mut db.conn,
            &StateSnapshot::new(
                pbps_model::StateKind::Apply,
                "mssql",
                Schema::default(),
                IdsFile::default(),
                "live-test",
            ),
        )
        .await
        .unwrap();
        let held = doctor_as_deployer(&mut db.conn).await;
        assert!(!held.schemas.contains_key("legacy"), "{name}: {held:?}");
        db.drop().await;
    }
}

/// `doctor::permissions` for a project that declares nothing, asked as the
/// `deployer` user.
async fn doctor_as_deployer(conn: &mut Conn) -> pbps_mssql::doctor::Held {
    conn.execute("EXECUTE AS USER = 'deployer';").await.unwrap();
    let held = pbps_mssql::doctor::permissions(
        conn,
        &[],
        &[],
        &Default::default(),
        &Default::default(),
        &Default::default(),
        &Default::default(),
        &IdsFile::default(),
    )
    .await
    .unwrap();
    conn.execute("REVERT;").await.unwrap();
    held
}

/// #898: two pipelines initializing the same empty database at once both
/// succeed. Unserialized, the loser's `CREATE TABLE` failed with Msg 2714 on 37
/// of 300 calls over 150 races, so twenty races miss the old failure with odds
/// under one in a hundred.
#[tokio::test]
#[ignore = "needs live SQL Server"]
async fn two_pipelines_initializing_the_ledger_at_once_both_succeed() {
    for round in 0..20 {
        let db = TestDb::create(&format!("ledger_race898_{round}")).await;
        let target = format!("{};Database={}", conn_str(), db.name);
        let mut a = connect_live(&target).await.unwrap();
        let mut b = connect_live(&target).await.unwrap();
        let (first, second) = tokio::join!(
            pbps_mssql::state::ensure_tables(&mut a),
            pbps_mssql::state::ensure_tables(&mut b)
        );
        let present = pbps_mssql::state::is_initialized(&mut a).await;
        drop(a);
        drop(b);
        db.drop().await;
        first.unwrap_or_else(|e| panic!("round {round}, first creator: {e}"));
        second.unwrap_or_else(|e| panic!("round {round}, second creator: {e}"));
        assert!(present.unwrap(), "round {round}: no ledger afterwards");
    }
}

/// The lock that serializes the creates is taken inside a transaction the
/// batch opens itself. When a create fails outside any caller's transaction,
/// that transaction must not outlive the batch: a session left inside it
/// would hold the lock and every later statement's locks until it closed.
/// A view in the lock table's name makes the create fail deterministically.
#[tokio::test]
#[ignore = "needs live SQL Server"]
async fn a_refused_ledger_create_leaves_no_transaction_open() {
    let mut db = TestDb::create("ledger_refused898").await;
    db.conn
        .execute("CREATE VIEW dbo.__pbps_lock AS SELECT 1 AS id;")
        .await
        .unwrap();
    let e = pbps_mssql::state::ensure_tables(&mut db.conn)
        .await
        .expect_err("a view is not the lock table");
    assert_eq!(e.server_error_code().as_deref(), Some("2714"), "{e}");
    let rows = db
        .conn
        .query("SELECT @@TRANCOUNT AS open_transactions, OBJECT_ID(N'dbo.__pbps_state', N'U') AS state_table;")
        .await
        .unwrap();
    assert_eq!(
        rows[0].try_get::<i32>("open_transactions").unwrap(),
        Some(0)
    );
    // The ledger created in the same batch went with the refusal: nothing
    // half-initialized is left for the next command to read as a ledger.
    assert_eq!(rows[0].try_get::<i32>("state_table").unwrap(), None);
    db.drop().await;
}

/// `record` runs inside the apply's transaction, so the serialized create
/// nests in it. Its `COMMIT` must not end the caller's transaction, and the
/// caller's rollback must still take the ledger with it.
#[tokio::test]
#[ignore = "needs live SQL Server"]
async fn the_ledger_created_inside_a_callers_transaction_follows_that_transaction() {
    let mut db = TestDb::create("ledger_nested898").await;
    db.conn
        .execute("SET XACT_ABORT ON; BEGIN TRANSACTION;")
        .await
        .unwrap();
    pbps_mssql::state::ensure_tables(&mut db.conn)
        .await
        .unwrap();
    let rows = db
        .conn
        .query("SELECT @@TRANCOUNT AS open_transactions;")
        .await
        .unwrap();
    assert_eq!(
        rows[0].try_get::<i32>("open_transactions").unwrap(),
        Some(1)
    );
    db.conn.execute("ROLLBACK TRANSACTION;").await.unwrap();
    assert!(
        !pbps_mssql::state::is_initialized(&mut db.conn)
            .await
            .unwrap()
    );
    db.drop().await;
}

/// The engine claim behind #1363, pinned for the ordering audit (#1351):
/// tightening a column to NOT NULL is refused (5074) while an index covers it
/// as a key, an `INCLUDE` column or in a filter's predicate, or a UNIQUE
/// constraint does, and inside a `varchar` widening that keeps its index
/// alone. A CHECK naming it, the child side of a foreign key and a DEFAULT do
/// not block it. Relaxing is accepted under each but a filtered index whose
/// predicate names the column (#1363).
#[tokio::test]
#[ignore = "needs live SQL Server"]
async fn tightening_nullability_is_refused_by_what_indexes_the_column() {
    let mut db = TestDb::create("tighten_nullability1351").await;
    db.conn
        .execute(
            "CREATE TABLE dbo.p (k int NOT NULL CONSTRAINT pk_p PRIMARY KEY); \
             INSERT dbo.p VALUES (5); \
             CREATE TABLE dbo.t (id int NOT NULL CONSTRAINT pk_t PRIMARY KEY, \
               k_ix int NULL, k_inc int NULL, k_filt int NULL, \
               k_uq int NULL CONSTRAINT uq_t UNIQUE, \
               k_ck int NULL CONSTRAINT ck_t CHECK (k_ck > 0), \
               k_fk int NULL CONSTRAINT fk_t REFERENCES dbo.p (k), \
               k_df int NULL CONSTRAINT df_t DEFAULT 1, \
               n_ix int NOT NULL, n_filt int NOT NULL, v varchar(10) NULL); \
             CREATE INDEX ix_k ON dbo.t (k_ix); \
             CREATE INDEX ix_inc ON dbo.t (id) INCLUDE (k_inc); \
             CREATE INDEX ix_filt ON dbo.t (id) WHERE k_filt > 0; \
             CREATE INDEX ix_n ON dbo.t (n_ix); \
             CREATE INDEX ix_nfilt ON dbo.t (id) WHERE n_filt > 0; \
             CREATE INDEX ix_v ON dbo.t (v); \
             INSERT dbo.t VALUES (1, 5, 5, 5, 5, 5, 5, 5, 5, 5, 'abc');",
        )
        .await
        .expect("the fixture");
    for column in ["k_ix", "k_inc", "k_filt", "k_uq"] {
        let e = db
            .conn
            .execute(&format!(
                "ALTER TABLE dbo.t ALTER COLUMN {column} int NOT NULL;"
            ))
            .await
            .expect_err(column);
        assert!(e.to_string().contains("5074"), "{column}: {e}");
    }
    for column in ["k_ck", "k_fk", "k_df"] {
        db.conn
            .execute(&format!(
                "ALTER TABLE dbo.t ALTER COLUMN {column} int NOT NULL;"
            ))
            .await
            .unwrap_or_else(|e| panic!("{column}: {e}"));
    }
    let e = db
        .conn
        .execute("ALTER TABLE dbo.t ALTER COLUMN v varchar(20) NOT NULL;")
        .await
        .expect_err("a widening that tightens");
    assert!(e.to_string().contains("5074"), "{e}");
    db.conn
        .execute("ALTER TABLE dbo.t ALTER COLUMN v varchar(20) NULL;")
        .await
        .expect("a widening alone keeps its index");
    db.conn
        .execute("ALTER TABLE dbo.t ALTER COLUMN n_ix int NULL;")
        .await
        .expect("relaxing under an index");
    let e = db
        .conn
        .execute("ALTER TABLE dbo.t ALTER COLUMN n_filt int NULL;")
        .await
        .expect_err("relaxing under a filter");
    assert!(e.to_string().contains("5074"), "{e}");
    db.drop().await;
}

mod plan_fixture {
    include!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../pbps-dialect/tests/support/preflight.rs"
    ));
}
use plan_fixture::FixturePreflight as _;

async fn fixture_key_drop_blockers(
    conn: &mut pbps_db::Conn,
    changes: &pbps_model::ChangeSet,
) -> Result<Vec<pbps_db::impact::DropReport>, pbps_db::impact::ImpactError> {
    let ids = plan_fixture::ids(changes);
    let names = pbps_model::plan_names::PlanNames::of(&changes.changes, &ids).unwrap();
    pbps_mssql::impact::key_drop_blockers(conn, &names).await
}

/// The differ emits one rename per UID when comparing its before/after maps;
/// it does not currently produce a repeated-UID chain. Exercise the actual
/// target/report consumer with a consistent typed plan, whose index supports
/// such chains, without claiming this fixture came from the planner (#1860).
#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn rename_chains_report_each_identity_once_without_changing_dependency_decisions() {
    use pbps_model::ColumnChange;
    use pbps_model::TableChange;
    use pbps_model::{Change, IdsFile, PlannedChange, plan_names::PlanNames};
    use pbps_mssql::impact::{RenameTarget, rename_impact, rename_targets};

    let mut db = TestDb::create("impact_chain1860").await;
    db.conn
        .execute("CREATE TABLE dbo.client (id int NOT NULL, email nvarchar(255) NULL);")
        .await
        .unwrap();
    db.conn
        .execute("CREATE VIEW dbo.v_client WITH SCHEMABINDING AS SELECT id, email FROM dbo.client;")
        .await
        .unwrap();
    let table = |from: &str, to: &str| {
        PlannedChange::new(Change::Table(TableChange::RenameTable {
            uid: "t_aaaaaa".parse().unwrap(),
            from: from.parse().unwrap(),
            to: to.parse().unwrap(),
            defaults: vec![],
        }))
    };
    let column = |owner: &str, from: &str, to: &str| {
        PlannedChange::new(Change::Column(ColumnChange::RenameColumn {
            uid: "c_aaaaaa".parse().unwrap(),
            table: owner.parse().unwrap(),
            from: from.into(),
            to: to.into(),
            table_was: None,
        }))
    };
    let changes = [
        table("dbo.client", "dbo.tmp"),
        column("dbo.tmp", "email", "intermediate"),
        table("dbo.tmp", "dbo.customer"),
        column("dbo.customer", "intermediate", "contact"),
    ];
    let after = IdsFile {
        tables: [("t_aaaaaa".parse().unwrap(), "dbo.customer".parse().unwrap())].into(),
        columns: [(
            "c_aaaaaa".parse().unwrap(),
            "dbo.customer.contact".parse().unwrap(),
        )]
        .into(),
        ..Default::default()
    };
    let names = PlanNames::of(&changes, &after).unwrap();
    let targets = rename_targets(&names);
    let expected_targets = [
        RenameTarget::Table("dbo.client".parse().unwrap()),
        RenameTarget::Column("dbo.client.email".parse().unwrap()),
    ];
    // Like deploy::preflight, read one report per selected target. Compare the
    // whole report with the ordinary stored-address read, not just its count.
    for dependent_exists in [true, false] {
        let mut expected = Vec::new();
        for target in &expected_targets {
            expected.push(rename_impact(&mut db.conn, target).await.unwrap());
        }
        let mut reports = Vec::new();
        for target in &targets {
            reports.push(rename_impact(&mut db.conn, target).await.unwrap());
        }
        assert_eq!(
            reports.len(),
            2,
            "one report per identity, not per rename step"
        );
        assert_eq!(
            reports, expected,
            "classification and the accept/refuse decision must agree"
        );
        if dependent_exists {
            assert_eq!(
                reports[1]
                    .blocking
                    .iter()
                    .map(|r| r.name.as_str())
                    .collect::<Vec<_>>(),
                ["dbo.v_client"],
                "the same schema-bound dependency must refuse the rename"
            );
        } else {
            assert!(
                reports.iter().all(|r| r.blocking.is_empty()),
                "removing the blocker must still permit the rename"
            );
        }
        if dependent_exists {
            db.conn.execute("DROP VIEW dbo.v_client;").await.unwrap();
        } else {
            assert!(
                reports.iter().all(|r| r.is_empty()),
                "no dependency remains: {reports:?}"
            );
        }
    }
    db.drop().await;
}

#[tokio::test]
#[ignore = "needs live SQL Server"]
async fn role_names_refuse_backslash_and_ffff_but_preserve_controls_unicode_and_width() {
    let mut db = TestDb::create("role_chars2232").await;
    for (bad, code) in [('\\', "15006"), ('\u{ffff}', "1055")] {
        for (prefix, suffix) in [("", ""), ("", "reader"), ("app", "reader"), ("app", "")] {
            let name = pbps_model::RoleName::from(format!("{prefix}{bad}{suffix}"));
            let errors = Mssql.validate_role(&name, &Default::default(), &Schema::default());
            assert_eq!(errors.len(), 1, "{name:?}: {errors:?}");
            let quoted = Mssql.quote_ident(name.raw()).unwrap();
            let error = db
                .conn
                .execute(&format!("CREATE ROLE {quoted};"))
                .await
                .unwrap_err();
            assert_eq!(
                error.server_error_code().as_deref(),
                Some(code),
                "{name:?}: {error}"
            );
        }
    }
    let names = [
        "reader\nline",
        "reader\rline",
        "reader\u{1b}[31m",
        "reader\u{9b}2J",
        "reader\u{202e}名前",
        "名前",
        "😀",
        "\u{fffe}",
        "\u{fdd0}",
        "\u{1fffe}",
        "\u{10ffff}",
        "fullwidth＼reader",
        "small﹨reader",
        "fullwidth］reader",
        "reader's]role",
        "app.reader",
        "/reader",
        "#reader",
        "##reader",
        "@reader",
        " ",
        "\t",
        "\n",
    ];
    for raw in names.into_iter().map(str::to_owned).chain([
        "a".repeat(128),
        "名".repeat(128),
        "😀".repeat(64),
        "]".repeat(128),
    ]) {
        let name = pbps_model::RoleName::from(raw);
        let errors = Mssql.validate_role(&name, &Default::default(), &Schema::default());
        assert!(errors.is_empty(), "{name:?}: {errors:?}");
        let quoted = Mssql.quote_ident(name.raw()).unwrap();
        db.conn
            .execute(&format!("CREATE ROLE {quoted};"))
            .await
            .unwrap();
        // Read the one newly created role without comparing names under the
        // catalog collation: controls and lookalikes must keep their raw bytes.
        let rows = db.conn.query("SELECT name FROM sys.database_principals WHERE type = 'R' AND is_fixed_role = 0 AND principal_id <> DATABASE_PRINCIPAL_ID(N'public');").await.unwrap();
        assert_eq!(rows.len(), 1, "{name:?}");
        assert_eq!(
            rows[0].try_get::<&str>("name").unwrap(),
            Some(name.raw()),
            "{name:?}"
        );
        db.conn
            .execute(&format!("DROP ROLE {quoted};"))
            .await
            .unwrap();
    }
    for raw in [
        "a".repeat(129),
        "名".repeat(129),
        "😀".repeat(65),
        format!("{}a", "😀".repeat(64)),
    ] {
        let name = pbps_model::RoleName::from(raw);
        assert_eq!(
            Mssql
                .validate_role(&name, &Default::default(), &Schema::default())
                .len(),
            1
        );
        assert!(Mssql.quote_ident(name.raw()).is_err());
        // Bypass only the quoter's width guard to measure the engine's bound.
        let quoted = format!("[{}]", name.raw().replace(']', "]]"));
        let error = db
            .conn
            .execute(&format!("CREATE ROLE {quoted};"))
            .await
            .unwrap_err();
        assert_eq!(
            error.server_error_code().as_deref(),
            Some("103"),
            "{name:?}: {error}"
        );
    }
    db.drop().await;
}

#[tokio::test]
#[ignore = "needs live SQL Server"]
async fn role_catalog_keeps_raw_owner_grantee_and_grantor_identity() {
    let mut db = TestDb::create("role_name").await;
    let owner = pbps_model::RoleName::from("role\nowner\r\u{1b}[31m\u{9b}\u{202e}名前");
    let reader = pbps_model::RoleName::from("role\nreader\r\u{1b}[31m\u{9b}\u{202e}名前");
    let qo = pbps_mssql::Mssql.quote_ident(owner.raw()).unwrap();
    let qr = pbps_mssql::Mssql.quote_ident(reader.raw()).unwrap();
    db.conn
        .execute(&format!("CREATE ROLE {qo}; CREATE ROLE {qr};"))
        .await
        .unwrap();
    db.conn
        .execute(&format!("CREATE SCHEMA role_names AUTHORIZATION {qo};"))
        .await
        .unwrap();
    db.conn.execute(&format!("CREATE TABLE role_names.t (id int); GRANT SELECT ON SCHEMA::role_names TO {qr} AS {qo}; ALTER ROLE {qo} ADD MEMBER {qr};")).await.unwrap();
    let pulled = pbps_mssql::catalog::introspect(&mut db.conn).await.unwrap();
    assert!(
        pulled.schema.roles[reader.raw()]
            .grants
            .contains_key(&"schema::role_names".parse().unwrap())
    );
    assert!(
        !pulled
            .schema
            .roles
            .contains_key(reader.shown().to_string().as_str())
    );
    let auth = pbps_mssql::resolver::authorization::read(&mut db.conn, &["role_names".into()])
        .await
        .unwrap();
    assert_eq!(auth.schemas["role_names"].owner, owner);
    assert!(
        auth.schemas["role_names"]
            .grants
            .iter()
            .any(|g| g.grantee == reader && g.grantor == owner)
    );
    let members = pbps_mssql::catalog::role_members(&mut db.conn)
        .await
        .unwrap();
    assert_eq!(members[owner.raw()], vec![reader.clone()]);
    let owned = pbps_mssql::catalog::role_owned_securables(&mut db.conn)
        .await
        .unwrap();
    assert!(owned.contains_key(owner.raw()));
    let absent = pbps_model::RoleName::from(reader.shown().to_string());
    assert_eq!(
        pbps_mssql::catalog::held_principals(&mut db.conn, &[reader.clone(), absent])
            .await
            .unwrap(),
        vec![reader]
    );
    db.drop().await;
}

/// A memory-optimized table whose indexes are only hash or nonclustered is
/// still pulled (#1227): its base row is a heap row on no `sys.data_spaces` row
/// (`data_space_id = 0`, measured on 17.0), which reads as the in-memory space,
/// neither a scheme nor an unreadable placement. A review feared such a table
/// has no base row at all and would be left out as unreadable; the premise
/// below is the measurement that it does have one, and the pull is what would
/// change if the engine ever stopped answering it. A disk table is the control.
#[tokio::test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
async fn a_memory_optimized_table_with_only_a_hash_key_is_pulled_not_left_out() {
    let mut db = TestDb::create("memopt1227").await;
    let name = db.name.clone();
    db.conn
        .execute(&format!(
            "ALTER DATABASE [{name}] ADD FILEGROUP mo CONTAINS MEMORY_OPTIMIZED_DATA;
             ALTER DATABASE [{name}] ADD FILE (NAME='{name}_mo',
                 FILENAME='/var/opt/mssql/data/{name}_mo') TO FILEGROUP mo;"
        ))
        .await
        .expect("add a memory-optimized filegroup");
    db.conn
        .execute(
            "CREATE TABLE dbo.mo_hash (id int NOT NULL
                 PRIMARY KEY NONCLUSTERED HASH WITH (BUCKET_COUNT = 64), v int NULL)
                 WITH (MEMORY_OPTIMIZED = ON, DURABILITY = SCHEMA_AND_DATA);
             CREATE TABLE dbo.mo_nc (id int NOT NULL PRIMARY KEY NONCLUSTERED, v int NULL)
                 WITH (MEMORY_OPTIMIZED = ON, DURABILITY = SCHEMA_ONLY);
             CREATE TABLE dbo.plain_cpk (id int NOT NULL PRIMARY KEY, v int NULL);",
        )
        .await
        .expect("create the tables");

    // The premise: no clustered index, a heap row on data space 0, and no
    // `sys.data_spaces` row for it, for the memory-optimized tables only.
    let bases = db
        .conn
        .query(
            "SELECT t.name AS tbl, CONVERT(int, t.is_memory_optimized) AS mo,
                    b.index_id, b.data_space_id,
                    CONVERT(int, CASE WHEN ds.data_space_id IS NULL THEN 0 ELSE 1 END) AS has_space
               FROM sys.tables t
               JOIN sys.indexes b ON b.object_id = t.object_id AND b.index_id IN (0, 1)
               LEFT JOIN sys.data_spaces ds ON ds.data_space_id = b.data_space_id
              ORDER BY t.name",
        )
        .await
        .expect("read the bases");
    let seen: Vec<(String, i32, i32, i32, i32)> = bases
        .iter()
        .map(|r| {
            (
                r.try_get::<&str>("tbl").unwrap().unwrap().to_owned(),
                r.try_get::<i32>("mo").unwrap().unwrap(),
                r.try_get::<i32>("index_id").unwrap().unwrap(),
                r.try_get::<i32>("data_space_id").unwrap().unwrap(),
                r.try_get::<i32>("has_space").unwrap().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        seen,
        [
            ("mo_hash".to_owned(), 1, 0, 0, 0),
            ("mo_nc".to_owned(), 1, 0, 0, 0),
            ("plain_cpk".to_owned(), 0, 1, 1, 1),
        ]
    );

    let pulled = pbps_mssql::catalog::introspect(&mut db.conn)
        .await
        .expect("introspect");
    let declared: Vec<_> = pulled
        .schema
        .tables
        .keys()
        .map(|t| t.name.to_string())
        .collect();
    let said = format!("{:?} {:?}", pulled.limitations, pulled.catalog_notices);
    assert_eq!(declared, ["mo_hash", "mo_nc", "plain_cpk"], "{said}");
    // Neither unreadable nor partitioned, and no filegroup notice for them.
    assert!(!said.contains("cannot be read"), "{said}");
    assert!(!said.contains("partition"), "{said}");
    assert!(
        !said.contains("mo_hash") || !said.contains("filegroup"),
        "{said}"
    );
    db.drop().await;
}

#[cfg(test)]
mod certified_fixture {
    include!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../pbps-diff/tests/support/emission.rs"
    ));
}
