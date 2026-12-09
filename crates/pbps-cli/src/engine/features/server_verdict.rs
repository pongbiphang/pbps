//! What the connected server says of running a plan (DEC-2798.43).
//!
//! `plan --db` asks it at the server-limits position, and apply asks it again at
//! its pre-flight, because nothing binds a saved plan to an environment. The
//! answer is an [`EditionVerdict`]: the `strategy: online` hints the server
//! refuses, what it runs, and warnings. The positions stay where they are: the
//! planning one also answers for system-versioned tables, which are
//! [`super::system_versioning`]'s, and PostgreSQL's apply one asks
//! [`super::unlogged_relations`] first. The census called this `edition_limits`, but only SQL
//! Server's answer is about an edition.
//!
//! [`Postgres`] answers that nothing is refused and reads nothing. [`Mssql`]
//! reads the server's edition. [`Sqlite`] checks the connection, the library and
//! the ledger, and at apply whether the file can be written, and refuses every
//! `strategy: online`. [`Absent`] is for an engine with no step: it refuses a
//! plan with an online hint or a rewrite that depends on the edition, and
//! otherwise answers that nothing is refused.

use pbps_cli::resolver::server::PlanningDialect;
use pbps_db::{Conn, DbError};
use pbps_model::ChangeSet;

use super::Features;
use crate::engine::EditionVerdict;
use crate::engine::plan_session::sqlite::sqlite_conn;

/// Whether engine `E` asks its server anything about a plan. An engine that only
/// answers that nothing is refused, or refuses the input, does not.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) const fn is_present<E: Features>() -> bool {
    <E::ServerVerdict as Feature<E>>::PRESENT
}

/// Asking the connected server what it can take of a plan.
#[allow(async_fn_in_trait)]
pub(crate) trait Feature<E: crate::emission::Engine + PlanningDialect> {
    const PRESENT: bool;

    /// The verdict `plan --db` turns into findings and refusals. A failure to
    /// ask is an error.
    async fn at_plan(
        dialect: &E,
        conn: &mut Conn,
        changes: &ChangeSet,
    ) -> anyhow::Result<EditionVerdict>;

    /// The verdict asked again where a saved plan runs.
    async fn at_apply(
        dialect: &E,
        conn: &mut Conn,
        changes: &ChangeSet,
    ) -> anyhow::Result<EditionVerdict>;
}

/// Dispatches [`Feature::at_plan`] from a concrete `dialect` value.
pub(crate) async fn at_plan<E: Features>(
    dialect: &E,
    conn: &mut Conn,
    changes: &ChangeSet,
) -> anyhow::Result<EditionVerdict> {
    E::ServerVerdict::at_plan(dialect, conn, changes).await
}

/// Dispatches [`Feature::at_apply`] from a concrete `dialect` value.
pub(crate) async fn at_apply<E: Features>(
    dialect: &E,
    conn: &mut Conn,
    changes: &ChangeSet,
) -> anyhow::Result<EditionVerdict> {
    E::ServerVerdict::at_apply(dialect, conn, changes).await
}

/// Zero-size marker for engines with no step that asks their server. Its answer
/// is the provided planning position's, and the same at apply, so that an apply
/// neither refuses what the plan accepted nor accepts what it refused.
#[allow(dead_code, reason = "available for engines that use the shared answer")]
pub(crate) struct Absent;

#[cfg_attr(
    not(test),
    allow(dead_code, reason = "no shipped engine names `Absent` here")
)]
impl Absent {
    pub(in crate::engine) fn check(
        engine: &'static str,
        changes: &ChangeSet,
    ) -> anyhow::Result<EditionVerdict> {
        // Any online hint is refused, as SQLite's own step refuses it: which
        // changes would carry `ONLINE` is what SQL Server's emitter answers, so a
        // neutral answer cannot ask it (DEC-2798.48).
        anyhow::ensure!(
            !changes.changes.iter().any(|p| {
                p.strategy.online
                    || pbps_model::column_adds::not_null_with_default(&p.change).is_some()
            }),
            "{engine} has no step that asks the server which of the plan's online hints and rewrites its edition changes"
        );
        Ok(EditionVerdict {
            refused_online: Vec::new(),
            runs: engine.to_owned(),
            warnings: Vec::new(),
        })
    }
}

impl<E: crate::emission::Engine + PlanningDialect> Feature<E> for Absent {
    const PRESENT: bool = false;

    /// Refuses a plan that asks something edition-bound, naming the dialect.
    async fn at_plan(
        dialect: &E,
        _conn: &mut Conn,
        changes: &ChangeSet,
    ) -> anyhow::Result<EditionVerdict> {
        Self::check(dialect.name(), changes)
    }

    /// The planning answer again.
    async fn at_apply(
        dialect: &E,
        _conn: &mut Conn,
        changes: &ChangeSet,
    ) -> anyhow::Result<EditionVerdict> {
        Self::check(dialect.name(), changes)
    }
}

/// PostgreSQL has no edition to ask its server about.
pub(crate) struct Postgres;

impl Postgres {
    /// No editions, so no hint is refused for one and no addition is
    /// metadata-only elsewhere and a rewrite here: whether a PostgreSQL change
    /// rewrites the table is the type's question, and the pure dialect answers
    /// it at plan time (ADR-0012, `pbps_pg::estimate`).
    fn edition_verdict() -> EditionVerdict {
        EditionVerdict {
            refused_online: Vec::new(),
            runs: "PostgreSQL".to_owned(),
            warnings: Vec::new(),
        }
    }
}

impl Feature<pbps_pg::Postgres> for Postgres {
    const PRESENT: bool = false;

    /// Nothing is refused, and the server is not asked.
    async fn at_plan(
        _dialect: &pbps_pg::Postgres,
        _conn: &mut Conn,
        _changes: &ChangeSet,
    ) -> anyhow::Result<EditionVerdict> {
        Ok(Self::edition_verdict())
    }

    /// The planning answer again.
    async fn at_apply(
        _dialect: &pbps_pg::Postgres,
        _conn: &mut Conn,
        _changes: &ChangeSet,
    ) -> anyhow::Result<EditionVerdict> {
        Ok(Self::edition_verdict())
    }
}

/// SQL Server's edition decides what of a plan it can run.
pub(crate) struct Mssql;

impl Mssql {
    /// Asks the server about a plan's edition-dependent questions, the only
    /// place they can be answered honestly: the edition is a connection-time
    /// fact, and nothing binds a saved plan to an environment. Apply asks it
    /// again (`ApplySession::preflight_limits`).
    async fn edition_verdict(
        conn: &mut Conn,
        changes: &ChangeSet,
    ) -> Result<EditionVerdict, DbError> {
        let edition = pbps_mssql::edition::edition(conn).await?;
        Ok(EditionVerdict {
            refused_online: pbps_mssql::edition::online_not_supported(changes, &edition),
            runs: edition.name().to_owned(),
            warnings: pbps_mssql::edition::size_of_data_warnings(changes, &edition),
        })
    }
}

impl Feature<pbps_mssql::Mssql> for Mssql {
    const PRESENT: bool = true;

    /// Reads the edition and judges the plan by it.
    async fn at_plan(
        _dialect: &pbps_mssql::Mssql,
        conn: &mut Conn,
        changes: &ChangeSet,
    ) -> anyhow::Result<EditionVerdict> {
        Ok(Self::edition_verdict(conn, changes).await?)
    }

    /// Reads the edition of the server the plan is about to run on.
    async fn at_apply(
        _dialect: &pbps_mssql::Mssql,
        conn: &mut Conn,
        changes: &ChangeSet,
    ) -> anyhow::Result<EditionVerdict> {
        Ok(Self::edition_verdict(conn, changes).await?)
    }
}

/// SQLite's connection, library, ledger and file decide what of a plan runs.
pub(crate) struct Sqlite;

impl Sqlite {
    /// Shared connection, library, ledger and `strategy: online` preflight for
    /// both [`PlanSession::server_limits`](crate::engine::PlanSession::server_limits)
    /// (`Stage::Plan`) and
    /// [`ApplySession::preflight_limits`](crate::engine::ApplySession::preflight_limits)
    /// (`Stage::Apply`), so the two gates cannot drift.
    fn preflight_verdict(
        dialect: &pbps_sqlite::dialect::Sqlite,
        conn: &mut Conn,
        changes: &ChangeSet,
        stage: pbps_sqlite::preflight::Stage,
    ) -> anyhow::Result<EditionVerdict> {
        let c = sqlite_conn(conn)?;
        let online: Vec<String> = changes
            .changes
            .iter()
            .filter(|p| p.strategy.online)
            .map(|p| pbps_model::escape::Escaped(&p.change.subject()).to_string())
            .collect();
        if !online.is_empty() {
            anyhow::bail!(
                "SQLite does not support `strategy: online` (requested for {}); remove \
                 `strategy: online` and plan again",
                online.join(", ")
            );
        }
        let verdict = pbps_sqlite::preflight::before_apply(c, changes, dialect.floor(), stage)?;
        if !verdict.problems.is_empty() {
            anyhow::bail!("{}", pbps_sqlite::preflight::refusal(&verdict.problems));
        }
        Ok(EditionVerdict {
            refused_online: Vec::new(),
            runs: format!("SQLite {}", c.version()?),
            warnings: verdict.notes,
        })
    }
}

impl Feature<pbps_sqlite::dialect::Sqlite> for Sqlite {
    const PRESENT: bool = true;

    /// Every check but whether the file can be written.
    async fn at_plan(
        dialect: &pbps_sqlite::dialect::Sqlite,
        conn: &mut Conn,
        changes: &ChangeSet,
    ) -> anyhow::Result<EditionVerdict> {
        Self::preflight_verdict(dialect, conn, changes, pbps_sqlite::preflight::Stage::Plan)
    }

    /// The same checks and the probe that the file can be written.
    async fn at_apply(
        dialect: &pbps_sqlite::dialect::Sqlite,
        conn: &mut Conn,
        changes: &ChangeSet,
    ) -> anyhow::Result<EditionVerdict> {
        Self::preflight_verdict(dialect, conn, changes, pbps_sqlite::preflight::Stage::Apply)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::plan_session::sqlite::test_support::{TempDb, locked_file, now};
    use crate::engine::{ApplySession as _, PlanSession as _};
    use pbps_config::DialectName;
    use pbps_model::{
        Change, Column, ColumnChange, ConstraintChange, ForeignKey, IdsFile, PlanBaseline,
        PlanOrigin, PlannedChange, ReferentialAction, SavedPlan, Strategy, SystemTime, Table,
        TableChange, TableName, TablePropertyChange, Uid, UidKind,
    };
    use pbps_sqlite::dialect::Sqlite as Lite;

    /// What a connection that is not a server's says to a catalog read.
    const FOREIGN_QUERY: &str = "returning rows is not available on a SQLite connection";

    /// `Absent`'s refusal as an engine whose dialect is `sqlite` words it.
    const ABSENT_REFUSAL: &str = "sqlite has no step that asks the server which of the plan's \
                                  online hints and rewrites its edition changes";

    const fn present_of<E: Features>(_: &E) -> bool {
        is_present::<E>()
    }

    fn uid(kind: UidKind, name: &str) -> Uid {
        Uid::derived(kind, name, 0)
    }

    fn table() -> TableName {
        TableName::new("main", "t")
    }

    fn set(changes: Vec<PlannedChange>) -> ChangeSet {
        ChangeSet { changes }
    }

    fn online(change: Change) -> PlannedChange {
        let mut planned = PlannedChange::new(change);
        planned.strategy = Strategy {
            online: true,
            ..Default::default()
        };
        planned
    }

    fn added(nullable: bool) -> Change {
        let mut column = Column::new("integer".parse().expect("type"));
        column.nullable = nullable;
        column.value_source = pbps_model::ValueSource::Default("0".into());
        Change::Column(ColumnChange::AddColumn {
            uid: uid(UidKind::Column, "main.t.n"),
            table: table(),
            name: "n".into(),
            column: Box::new(column),
        })
    }

    fn retype() -> Change {
        Change::Column(ColumnChange::AlterColumnType {
            uid: uid(UidKind::Column, "main.t.v"),
            column: "main.t.v".parse().expect("column"),
            from: "integer".parse().expect("type"),
            to: "bigint".parse().expect("type"),
            from_nullable: true,
            to_nullable: true,
            through_external_partitions: false,
            from_collation: None,
            to_collation: None,
            using: None,
        })
    }

    fn persistence(unlogged: bool) -> Change {
        Change::TableProperty(TablePropertyChange::SetTablePersistence {
            uid: uid(UidKind::Table, "main.t"),
            table: table(),
            unlogged,
        })
    }

    fn dropped() -> Change {
        Change::Table(TableChange::DropTable {
            uid: uid(UidKind::Table, "main.t"),
            name: table(),
            detach_from: None,
        })
    }

    fn temporal_table() -> Change {
        Change::Table(TableChange::CreateTable {
            uid: uid(UidKind::Table, "main.hist"),
            name: TableName::new("main", "hist"),
            table: Box::new(Table {
                system_time: Some(SystemTime {
                    start: "valid_from".into(),
                    end: "valid_to".into(),
                    hidden: false,
                    versioning: None,
                }),
                ..Default::default()
            }),
            beside_default: None,
            moves_at_most: None,
        })
    }

    /// A key SQL Server asks its server about, and no other engine does.
    fn cascading_key() -> Change {
        Change::Constraint(ConstraintChange::AddForeignKey {
            table: table(),
            name: "fk".into(),
            constraint: Box::new(ForeignKey {
                columns: vec!["a".into()],
                references_table: TableName::new("main", "parent"),
                references_columns: vec!["id".into()],
                on_delete: ReferentialAction::Cascade,
                on_update: Default::default(),
            }),
        })
    }

    fn saved(dialect: &str, changes: ChangeSet, ids: IdsFile) -> SavedPlan {
        SavedPlan::new(
            PlanOrigin::Database,
            dialect,
            "2026-01-01T00:00:00Z",
            PlanBaseline {
                description: "test".into(),
                checksum: "0".repeat(64),
                database_collation: None,
                time_zone: None,
            },
            changes,
            ids,
        )
    }

    fn nothing_refused(runs: &str) -> EditionVerdict {
        EditionVerdict {
            refused_online: Vec::new(),
            runs: runs.to_owned(),
            warnings: Vec::new(),
        }
    }

    /// `dialect`'s planning and apply answers on a SQLite file that another
    /// connection holds under an exclusive lock, so that any read of it fails.
    fn on_a_locked_file<E: Features>(
        dialect: &E,
        changes: &ChangeSet,
    ) -> [anyhow::Result<EditionVerdict>; 2] {
        let (_tmp, _locker, mut conn) = locked_file();
        [
            now(at_plan(dialect, &mut conn, changes)),
            now(at_apply(dialect, &mut conn, changes)),
        ]
    }

    /// `Absent`'s own two answers, asked as an engine whose dialect is SQLite's.
    fn absent_on_a_locked_file(changes: &ChangeSet) -> [anyhow::Result<EditionVerdict>; 2] {
        let (_tmp, _locker, mut conn) = locked_file();
        let dialect = Lite::default();
        [
            now(<Absent as Feature<Lite>>::at_plan(
                &dialect, &mut conn, changes,
            )),
            now(<Absent as Feature<Lite>>::at_apply(
                &dialect, &mut conn, changes,
            )),
        ]
    }

    /// A directory nothing can be made in until this is dropped, so that SQLite
    /// cannot make a journal beside the file in it. `None` where this process
    /// ignores directory permissions, as `pbps-sqlite`'s own tests allow for.
    #[cfg(unix)]
    struct Protected(std::path::PathBuf);

    #[cfg(unix)]
    impl Protected {
        fn around(file: &std::path::Path) -> Option<Self> {
            use std::os::unix::fs::PermissionsExt;
            let dir = file.parent().expect("a directory").to_path_buf();
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555)).expect("chmod");
            let protected = Self(dir);
            let probe = protected.0.join("probe");
            if std::fs::File::create(&probe).is_ok() {
                std::fs::remove_file(&probe).expect("removed");
                eprintln!("skipped: this process ignores directory permissions");
                return None;
            }
            Some(protected)
        }
    }

    #[cfg(unix)]
    impl Drop for Protected {
        fn drop(&mut self) {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o755));
        }
    }

    #[test]
    fn only_sql_server_and_sqlite_ask_their_server_about_a_plan() {
        assert!(!is_present::<pbps_pg::Postgres>());
        assert!(is_present::<pbps_mssql::Mssql>());
        assert!(is_present::<Lite>());

        for &dialect in DialectName::ALL {
            let present =
                pbps_cli::with_plan_dialect!(crate::dialect_for(dialect), |d| { present_of(&d) });
            assert_eq!(present, dialect != DialectName::Postgres, "{dialect:?}");
        }
    }

    #[test]
    fn absent_refuses_nothing_without_an_online_hint_or_a_rewrite_and_names_the_dialect() {
        // A nullable addition rewrites no row, and a persistence change with no
        // hint asks nothing.
        let plain = set(vec![
            PlannedChange::new(added(true)),
            PlannedChange::new(persistence(false)),
        ]);
        for answer in absent_on_a_locked_file(&plain) {
            // The dialect's spelling, as the provided position said it, and not
            // the display name.
            assert_eq!(answer.expect("nothing is asked"), nothing_refused("sqlite"));
        }
    }

    #[test]
    fn absent_refuses_an_edition_bound_change_at_both_stages() {
        for changes in [
            set(vec![online(retype())]),
            // Any online hint, even on a change SQL Server's emitter writes no
            // `ONLINE` for: SQLite's own step refuses it too (DEC-2798.48).
            set(vec![online(persistence(false))]),
            set(vec![PlannedChange::new(added(false))]),
        ] {
            for answer in absent_on_a_locked_file(&changes) {
                let message = answer.expect_err("no step asks").to_string();
                assert_eq!(message, ABSENT_REFUSAL);
            }
        }
        // Negative: the same retype without the hint is not edition-bound here.
        for answer in absent_on_a_locked_file(&set(vec![PlannedChange::new(retype())])) {
            answer.expect("no hint, no rewrite");
        }
    }

    #[test]
    fn postgres_refuses_nothing_and_asks_its_server_nothing() {
        let changes = set(vec![online(retype()), PlannedChange::new(added(false))]);
        for answer in on_a_locked_file(&pbps_pg::Postgres::new(), &changes) {
            assert_eq!(answer.expect("nothing"), nothing_refused("PostgreSQL"));
        }
        // Negative: an answer that reads cannot pass on this connection.
        for answer in on_a_locked_file(&pbps_mssql::Mssql, &changes) {
            answer.expect_err("SQL Server reads");
        }
    }

    #[test]
    fn sql_server_reads_the_edition_at_both_stages_and_never_assumes_one() {
        // Negative: a plan that asks nothing of the edition is still not
        // answered without it.
        for changes in [set(Vec::new()), set(vec![online(retype())])] {
            for answer in on_a_locked_file(&pbps_mssql::Mssql, &changes) {
                let message = answer.expect_err("the edition is read").to_string();
                assert!(message.contains(FOREIGN_QUERY), "{message}");
            }
        }
    }

    #[test]
    fn sqlite_answers_with_its_library_and_the_floor_note_at_both_stages() {
        let (_tmp, mut conn) = TempDb::create();
        let empty = set(Vec::new());
        let dialect = Lite::default();
        for verdict in [
            now(at_plan(&dialect, &mut conn, &empty)).expect("plan"),
            now(at_apply(&dialect, &mut conn, &empty)).expect("apply"),
        ] {
            assert!(verdict.refused_online.is_empty());
            assert!(verdict.runs.starts_with("SQLite 3."), "{}", verdict.runs);
            assert_eq!(verdict.warnings.len(), 1, "{:?}", verdict.warnings);
            assert!(
                verdict.warnings[0].contains("floor"),
                "{:?}",
                verdict.warnings
            );
        }
        // Negative: a floor the library does not exceed has nothing to note.
        let high = Lite::with_floor(pbps_sqlite::Version::new(3, 99, 0));
        let verdict = now(at_plan(&high, &mut conn, &empty)).expect("plan");
        assert!(verdict.warnings.is_empty(), "{:?}", verdict.warnings);
    }

    #[test]
    fn sqlite_refuses_an_online_hint_and_a_bad_setting_at_both_stages() {
        let (_tmp, mut conn) = TempDb::create();
        let dialect = Lite::default();
        let hinted = set(vec![online(dropped())]);
        let subject = dropped().subject();
        let expected = format!(
            "SQLite does not support `strategy: online` (requested for {}); remove \
             `strategy: online` and plan again",
            pbps_model::escape::Escaped(&subject)
        );
        for answer in [
            now(at_plan(&dialect, &mut conn, &hinted)),
            now(at_apply(&dialect, &mut conn, &hinted)),
        ] {
            assert_eq!(answer.expect_err("refused").to_string(), expected);
        }

        let empty = set(Vec::new());
        now(conn.execute("PRAGMA legacy_alter_table = ON")).expect("set pragma");
        for answer in [
            now(at_plan(&dialect, &mut conn, &empty)),
            now(at_apply(&dialect, &mut conn, &empty)),
        ] {
            let message = answer.expect_err("a bad setting").to_string();
            assert!(
                message.contains("legacy_alter_table") && message.contains("Nothing was changed"),
                "{message}"
            );
        }
        // Negative: the setting put back, the same plan passes.
        now(conn.execute("PRAGMA legacy_alter_table = OFF")).expect("restore pragma");
        now(at_apply(&dialect, &mut conn, &empty)).expect("clean again");
    }

    #[cfg(unix)]
    #[test]
    fn sqlite_refuses_a_file_that_cannot_be_written_at_apply_only() {
        let (tmp, mut conn) = TempDb::create();
        let dialect = Lite::default();
        let empty = set(Vec::new());
        let Some(protected) = Protected::around(tmp.path()) else {
            return;
        };
        now(at_plan(&dialect, &mut conn, &empty)).expect("a plan writes nothing");
        let refused = now(at_apply(&dialect, &mut conn, &empty))
            .expect_err("no journal can be made")
            .to_string();
        assert!(refused.contains("write-protected"), "{refused}");
        // Negative: with the directory writable again, apply passes.
        drop(protected);
        now(at_apply(&dialect, &mut conn, &empty)).expect("writable");
    }

    #[test]
    fn postgres_server_limits_takes_the_verdict_and_asks_no_temporal_question() {
        let (_tmp, _locker, mut conn) = locked_file();
        let changes = set(vec![
            online(retype()),
            PlannedChange::new(temporal_table()),
            PlannedChange::new(cascading_key()),
        ]);
        let limits = now(pbps_pg::Postgres::new().server_limits(&mut conn, &changes))
            .expect("nothing is read or refused");
        assert_eq!(limits.edition, nothing_refused("PostgreSQL"));
        // Negative: the temporal changes are neither refused nor listed.
        assert!(limits.temporal.is_empty(), "{:?}", limits.temporal);
    }

    #[test]
    fn postgres_preflight_takes_the_verdict_beside_its_unlogged_checks() {
        let (_tmp, _locker, mut conn) = locked_file();
        let dialect = pbps_pg::Postgres::new();
        let empty = saved("postgres", set(Vec::new()), IdsFile::default());
        let verdict = now(dialect.preflight_limits(&mut conn, &empty)).expect("nothing to check");
        assert_eq!(verdict, nothing_refused("PostgreSQL"));
        // Negative: the verdict does not stand in for the check before it.
        let changes = set(vec![PlannedChange::new(persistence(true))]);
        let ids = crate::plan_fixture::ids(&changes);
        let unlogged = saved("postgres", changes, ids);
        let message = format!(
            "{:#}",
            now(dialect.preflight_limits(&mut conn, &unlogged))
                .expect_err("the publications are read")
        );
        assert!(
            message.contains("cannot read the publications"),
            "{message}"
        );
    }

    #[test]
    fn sql_server_positions_both_ask_the_server_for_its_edition() {
        let (_tmp, _locker, mut conn) = locked_file();
        let dialect = pbps_mssql::Mssql;
        // A plan with no temporal question, so only the edition can be read.
        let empty = set(Vec::new());
        let at_the_limits = now(dialect.server_limits(&mut conn, &empty))
            .expect_err("the edition is read")
            .to_string();
        let at_the_preflight =
            now(dialect.preflight_limits(&mut conn, &saved("mssql", empty, IdsFile::default())))
                .expect_err("the edition is read")
                .to_string();
        for message in [at_the_limits, at_the_preflight] {
            assert!(message.contains(FOREIGN_QUERY), "{message}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn sqlite_positions_each_ask_their_own_stage() {
        let (tmp, mut conn) = TempDb::create();
        let dialect = Lite::default();
        let empty = set(Vec::new());
        let plan = saved("sqlite", set(Vec::new()), IdsFile::default());
        let Some(_protected) = Protected::around(tmp.path()) else {
            return;
        };
        now(dialect.server_limits(&mut conn, &empty)).expect("a plan writes nothing");
        // Negative: the apply, over the same file, must be able to write it.
        let refused = now(dialect.preflight_limits(&mut conn, &plan))
            .expect_err("no journal can be made")
            .to_string();
        assert!(refused.contains("write-protected"), "{refused}");
    }

    #[test]
    fn sqlite_server_limits_refuses_the_online_hint_before_the_temporal_table() {
        let (_tmp, mut conn) = TempDb::create();
        let dialect = Lite::default();
        let both = set(vec![
            PlannedChange::new(temporal_table()),
            online(dropped()),
        ]);
        let first = now(dialect.server_limits(&mut conn, &both))
            .expect_err("refused")
            .to_string();
        assert!(first.contains("`strategy: online`"), "{first}");
        // Negative: without the hint the temporal table is what refuses.
        let temporal = set(vec![PlannedChange::new(temporal_table())]);
        let second = now(dialect.server_limits(&mut conn, &temporal))
            .expect_err("refused")
            .to_string();
        assert_eq!(second, "SQLite does not support system-versioned tables");
    }
}
