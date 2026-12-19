//! Rebuilding a partitioned table under an approved rebuild (DEC-2798.38).
//!
//! PostgreSQL moves a partitioned table to a shape it cannot take in place by
//! building a second tree and copying the rows into it, under an intent the
//! project records first (DEC-2298.1). The engine is asked three things about
//! such a plan: whether it may run the way it was asked to, which the staging
//! gate asks; what the rebuild expands to inside the planning transaction,
//! which the schedule asks; and whether the source is still the one the plan was
//! made over, which apply asks as its transaction opens. The positions that call
//! these stay where they are.
//!
//! [`Postgres`] answers all of it. [`Mssql`] and [`Sqlite`] rebuild no table.
//! SQL Server refuses a staged rebuild and refuses to expand one, and holds no
//! window. SQLite refuses a rebuild at each of the three. The two differ, so the
//! module has no `Absent`.

use pbps_cli::resolver::server::PlanningDialect;
use pbps_db::Conn;
use pbps_dialect::routines::RoutineAdmission;
use pbps_diff::order::{PlanningPlan, RouteState};
use pbps_model::{Change, ChangeSet, Hints, PartitionChange};

use super::Features;
use crate::engine::apply_session::sqlite::refuse_if;
use crate::engine::{ConnectedCheck, RebuildVerification};

/// Whether engine `E` rebuilds partitioned tables. An engine that only refuses a
/// rebuild, or passes what it was given, does not.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) const fn is_present<E: Features>() -> bool {
    <E::TableRebuilds as Feature<E>>::PRESENT
}

/// Planning and applying a rebuild of a partitioned table, and refusing one the
/// engine cannot carry out.
#[allow(async_fn_in_trait)]
pub(crate) trait Feature<E: crate::emission::Engine + PlanningDialect> {
    const PRESENT: bool;

    /// Refuses a plan whose table rebuild cannot run the way the plan is to
    /// run: the table rebuild's part of the staging gate
    /// (`require_transactional_rebuilds`).
    fn require_transactional(dialect: &E, changes: &ChangeSet, staged: bool) -> anyhow::Result<()>;

    /// Holds the source of each partitioned-table rebuild still and recertifies,
    /// before the first statement, that the shape and the dependency closure the
    /// plan was made over are the ones now there.
    ///
    /// Required: an engine that was never asked must not read as one with no
    /// window to hold.
    async fn rebuild_window(
        dialect: &E,
        conn: &mut Conn,
        admission: &RoutineAdmission,
        before: pbps_diff::Side<'_>,
        changes: &ChangeSet,
    ) -> anyhow::Result<()>;

    /// Expands the plan's table rebuild into its parts inside the planning
    /// transaction. Returns the expanded plan, the `blocking_rewrite` row, and
    /// the verification the finished order is held to.
    ///
    /// The schedule asks only for a plan that holds a rebuild. An engine that
    /// plans none refuses.
    async fn expand_table_rebuild<S: RouteState<E>>(
        dialect: &E,
        conn: &mut Conn,
        admission: &RoutineAdmission,
        changes: PlanningPlan<S>,
        before: pbps_diff::Side<'_>,
        desired: pbps_diff::Side<'_>,
        hints: &Hints,
    ) -> anyhow::Result<(PlanningPlan<S::Output>, ConnectedCheck, RebuildVerification)>;
}

/// Dispatches [`Feature::require_transactional`] from a concrete `dialect` value.
pub(crate) fn require_transactional<E: Features>(
    dialect: &E,
    changes: &ChangeSet,
    staged: bool,
) -> anyhow::Result<()> {
    E::TableRebuilds::require_transactional(dialect, changes, staged)
}

/// Dispatches [`Feature::rebuild_window`] from a concrete `dialect` value.
pub(crate) async fn rebuild_window<E: Features>(
    dialect: &E,
    conn: &mut Conn,
    admission: &RoutineAdmission,
    before: pbps_diff::Side<'_>,
    changes: &ChangeSet,
) -> anyhow::Result<()> {
    E::TableRebuilds::rebuild_window(dialect, conn, admission, before, changes).await
}

/// Dispatches [`Feature::expand_table_rebuild`] from a concrete `dialect` value.
pub(crate) async fn expand_table_rebuild<E: Features, S: RouteState<E>>(
    dialect: &E,
    conn: &mut Conn,
    admission: &RoutineAdmission,
    changes: PlanningPlan<S>,
    before: pbps_diff::Side<'_>,
    desired: pbps_diff::Side<'_>,
    hints: &Hints,
) -> anyhow::Result<(PlanningPlan<S::Output>, ConnectedCheck, RebuildVerification)> {
    E::TableRebuilds::expand_table_rebuild(
        dialect, conn, admission, changes, before, desired, hints,
    )
    .await
}

/// Whether the plan rebuilds a partitioned table. One predicate for the staging
/// gate, the window and the schedules, so that they cannot select different
/// plans.
pub(crate) fn has_partition_rebuild(changes: &ChangeSet) -> bool {
    changes.changes.iter().any(|p| {
        matches!(
            p.change,
            Change::Partition(PartitionChange::RebuildPartitionedTable(_))
        )
    })
}

/// PostgreSQL and SQL Server refuse a table rebuild only in a staged run.
fn refuse_staged_rebuild(changes: &ChangeSet, staged: bool) -> anyhow::Result<()> {
    anyhow::ensure!(
        !staged || !has_partition_rebuild(changes),
        "table rebuild requires transactional mode; --staged is unsupported"
    );
    Ok(())
}

/// PostgreSQL rebuilds partitioned tables.
pub(crate) struct Postgres;

impl Feature<pbps_pg::Postgres> for Postgres {
    const PRESENT: bool = true;

    /// A rebuild keeps its locks, checks and DDL in one transaction.
    fn require_transactional(
        _dialect: &pbps_pg::Postgres,
        changes: &ChangeSet,
        staged: bool,
    ) -> anyhow::Result<()> {
        refuse_staged_rebuild(changes, staged)
    }

    /// Locks each rebuild's source, recertifies it and observes its rows again.
    async fn rebuild_window(
        _dialect: &pbps_pg::Postgres,
        conn: &mut Conn,
        admission: &RoutineAdmission,
        before: pbps_diff::Side<'_>,
        changes: &ChangeSet,
    ) -> anyhow::Result<()> {
        pbps_pg::rebuild::window(conn, admission, before, changes).await?;
        Ok(())
    }

    /// A table rebuild expands at the existing connected continuation.
    async fn expand_table_rebuild<S: RouteState<pbps_pg::Postgres>>(
        dialect: &pbps_pg::Postgres,
        conn: &mut Conn,
        admission: &RoutineAdmission,
        changes: PlanningPlan<S>,
        before: pbps_diff::Side<'_>,
        desired: pbps_diff::Side<'_>,
        hints: &Hints,
    ) -> anyhow::Result<(PlanningPlan<S::Output>, ConnectedCheck, RebuildVerification)> {
        let (links, cap) = changes
            .changes
            .first()
            .and_then(|p| {
                if let pbps_model::Change::Partition(
                    pbps_model::PartitionChange::RebuildPartitionedTable(r),
                ) = &p.change
                {
                    Some((r.earlier.len() + 1, r.cap()))
                } else {
                    None
                }
            })
            .ok_or_else(|| anyhow::anyhow!("missing qualified rebuild root"))?;
        let (changes, observed, verification) =
            pbps_pg::rebuild::plan(conn, admission, changes, before, desired, hints, dialect)
                .await?;
        Ok((
            changes,
            ConnectedCheck {
                name: "blocking_rewrite",
                engine: "PostgreSQL",
                status: if observed.is_some() {
                    "checked"
                } else {
                    "unchecked"
                },
                message: match observed {
                    Some((rows, bytes)) => format!(
                        "blocking rewrite composed over {links} approved links: {rows} observed rows, max_rows {cap}, {bytes} total bytes; about twice the disk space while both trees exist; the full copy is written to WAL and can delay replicas",
                    ),
                    None => format!(
                        "blocking rewrite composed over {links} approved links, max_rows {cap}: the rows were not observed because a conversion routine awaits source review; apply observes them before copying; about twice the disk space while both trees exist; the full copy is written to WAL and can delay replicas",
                    ),
                },
            },
            verification,
        ))
    }
}

/// Only the PostgreSQL differ plans a table rebuild.
const TABLE_REBUILD_REFUSAL: &str = "this engine does not support table rebuilds";

/// SQL Server rebuilds no partitioned table.
pub(crate) struct Mssql;

impl Feature<pbps_mssql::Mssql> for Mssql {
    const PRESENT: bool = false;

    /// A staged rebuild is refused here as on PostgreSQL.
    fn require_transactional(
        _dialect: &pbps_mssql::Mssql,
        changes: &ChangeSet,
        staged: bool,
    ) -> anyhow::Result<()> {
        refuse_staged_rebuild(changes, staged)
    }

    /// The lock-and-recertify window belongs to PostgreSQL's rebuild, which
    /// reads a dependency closure from its catalog; this engine has none.
    async fn rebuild_window(
        _dialect: &pbps_mssql::Mssql,
        _conn: &mut Conn,
        _admission: &RoutineAdmission,
        _before: pbps_diff::Side<'_>,
        _changes: &ChangeSet,
    ) -> anyhow::Result<()> {
        Ok(())
    }

    /// Refuses: this engine plans no table rebuild.
    async fn expand_table_rebuild<S: RouteState<pbps_mssql::Mssql>>(
        _dialect: &pbps_mssql::Mssql,
        _conn: &mut Conn,
        _admission: &RoutineAdmission,
        _changes: PlanningPlan<S>,
        _before: pbps_diff::Side<'_>,
        _desired: pbps_diff::Side<'_>,
        _hints: &Hints,
    ) -> anyhow::Result<(PlanningPlan<S::Output>, ConnectedCheck, RebuildVerification)> {
        anyhow::bail!("{TABLE_REBUILD_REFUSAL}")
    }
}

/// SQLite has no partitioned table to rebuild.
pub(crate) struct Sqlite;

impl Feature<pbps_sqlite::dialect::Sqlite> for Sqlite {
    const PRESENT: bool = false;

    /// Refuses a partitioned-table rebuild staged or not, as the engine has no
    /// partitions, and a staged table rebuild or edit of a stored text: the
    /// statements of each are one transaction (DEC-2950.24, #3485).
    fn require_transactional(
        _dialect: &pbps_sqlite::dialect::Sqlite,
        changes: &ChangeSet,
        staged: bool,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            !staged
                || !changes.changes.iter().any(|planned| matches!(
                    planned.change,
                    Change::Table(pbps_model::TableChange::RebuildTable { .. })
                )),
            "a table rebuild requires a transactional plan; --staged is unsupported"
        );
        anyhow::ensure!(
            !staged
                || !changes.changes.iter().any(|planned| matches!(
                    planned.change,
                    Change::Table(pbps_model::TableChange::EditStoredTypes { .. })
                )),
            pbps_sqlite::schema_edit::STAGED_REFUSED
        );
        anyhow::ensure!(
            !has_partition_rebuild(changes),
            "SQLite does not support partitioned-table rebuilds"
        );
        Ok(())
    }

    /// There is no window to hold; refuses if a plan carries a rebuild.
    async fn rebuild_window(
        _dialect: &pbps_sqlite::dialect::Sqlite,
        _conn: &mut Conn,
        _admission: &RoutineAdmission,
        _before: pbps_diff::Side<'_>,
        changes: &ChangeSet,
    ) -> anyhow::Result<()> {
        refuse_if(
            has_partition_rebuild(changes),
            "SQLite does not support partitioned-table rebuilds",
        )
    }

    /// Refuses: SQLite plans no partitioned-table rebuild.
    async fn expand_table_rebuild<S: RouteState<pbps_sqlite::dialect::Sqlite>>(
        _dialect: &pbps_sqlite::dialect::Sqlite,
        _conn: &mut Conn,
        _admission: &RoutineAdmission,
        _changes: PlanningPlan<S>,
        _before: pbps_diff::Side<'_>,
        _desired: pbps_diff::Side<'_>,
        _hints: &Hints,
    ) -> anyhow::Result<(PlanningPlan<S::Output>, ConnectedCheck, RebuildVerification)> {
        anyhow::bail!("SQLite does not support partitioned-table rebuilds")
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use super::*;
    use crate::engine::Frame;
    use crate::engine::plan_session::PlanSession;
    use crate::engine::plan_session::sqlite::test_support::{TempDb, now};
    use pbps_config::DialectName;
    use pbps_model::{
        CopyTableRows, IdsFile, ModuleId, PlannedChange, Rebuild, RebuildIdentities,
        RebuildPartitionedTable, RebuildRelation, RoleChange, RoleName, Schema, StateKind,
        StateSnapshot, TableChange, TableName, Uid, UidKind,
    };

    const STAGED: &str = "table rebuild requires transactional mode; --staged is unsupported";
    const SQL_SERVER: &str = "this engine does not support table rebuilds";
    const SQLITE: &str = "SQLite does not support partitioned-table rebuilds";
    /// PostgreSQL's expansion, before it reads anything.
    const NO_ROOT: &str = "missing qualified rebuild root";
    /// The PostgreSQL library's expansion, before it reads anything.
    const NOT_ALONE: &str = "a rebuild must be planned on its own";
    /// What a connection that is not PostgreSQL says to a query.
    const FOREIGN_QUERY: &str = "returning rows is not available on a SQLite connection";

    const fn present_of<E: Features>(_: &E) -> bool {
        is_present::<E>()
    }

    fn table() -> TableName {
        TableName::new("app", "p")
    }

    fn uid() -> Uid {
        Uid::derived(UidKind::Table, "app.p", 0)
    }

    fn change_set(changes: impl IntoIterator<Item = Change>) -> ChangeSet {
        ChangeSet {
            changes: changes.into_iter().map(PlannedChange::new).collect(),
        }
    }

    fn rebuild() -> Change {
        let identities = || RebuildIdentities {
            tables: BTreeMap::new(),
            columns: BTreeMap::new(),
        };
        Change::Partition(PartitionChange::RebuildPartitionedTable(Box::new(
            RebuildPartitionedTable {
                table: table(),
                intent: Rebuild {
                    source: identities(),
                    replacement: identities(),
                    replacement_root: Uid::derived(UidKind::Table, "app.p_new", 0),
                    continues: BTreeMap::new(),
                    target_checksum: "0".repeat(64),
                    max_rows: 0,
                    allowed_at: "2026-01-01T00:00:00Z".into(),
                    reason: pbps_model::Reason::new("test").expect("reason"),
                    operator: "test".into(),
                    types: BTreeMap::new(),
                    conversions: BTreeMap::new(),
                    exclusions: BTreeMap::new(),
                },
                earlier: Vec::new(),
                before: BTreeMap::new(),
                after: BTreeMap::new(),
            },
        )))
    }

    /// The part of an expanded rebuild that PostgreSQL's window holds.
    fn copy_rows() -> Change {
        let relation = || RebuildRelation {
            uid: uid(),
            name: table(),
        };
        Change::Partition(PartitionChange::CopyTableRows(Box::new(CopyTableRows {
            source: relation(),
            target: relation(),
            columns: Vec::new(),
            source_partitions: Vec::new(),
            target_partitions: Vec::new(),
            max_rows: 0,
        })))
    }

    fn create_table() -> Change {
        Change::Table(TableChange::CreateTable {
            uid: Uid::derived(UidKind::Table, "app.t", 0),
            name: TableName::new("app", "t"),
            table: Default::default(),
            beside_default: None,
            moves_at_most: None,
        })
    }

    fn refusal<T>(result: anyhow::Result<T>) -> String {
        match result {
            Ok(_) => panic!("expected a refusal"),
            Err(error) => format!("{error:#}"),
        }
    }

    fn window<E: Features>(dialect: &E, changes: &ChangeSet) -> anyhow::Result<()> {
        let (_tmp, mut conn) = TempDb::create();
        let schema = Schema::default();
        let ids = IdsFile::default();
        let before = pbps_diff::Side {
            schema: &schema,
            ids: &ids,
        };
        now(rebuild_window(
            dialect,
            &mut conn,
            &RoutineAdmission::default(),
            before,
            changes,
        ))
    }

    /// Expands `changes` on a connection that is not PostgreSQL. The recorded
    /// identities know the rebuilt table, as the library requires of them.
    fn expand<E: Features>(dialect: &E, changes: Vec<Change>) -> anyhow::Result<()> {
        let (_tmp, mut conn) = TempDb::create();
        let schema = Schema::default();
        let mut ids = IdsFile::default();
        ids.tables.insert(uid(), table());
        let side = pbps_diff::Side {
            schema: &schema,
            ids: &ids,
        };
        now(expand_table_rebuild(
            dialect,
            &mut conn,
            &RoutineAdmission::default(),
            pbps_diff::order::propose(change_set(changes)),
            side,
            side,
            &Hints::default(),
        ))
        .map(|_| ())
    }

    /// The schedule position of `dialect`, over a file that holds nothing.
    fn schedule<E: PlanSession>(dialect: &E, changes: Vec<Change>) -> anyhow::Result<()> {
        let (_tmp, mut conn) = TempDb::create();
        let schema = Schema::default();
        let mut ids = IdsFile::default();
        ids.tables.insert(uid(), table());
        let side = pbps_diff::Side {
            schema: &schema,
            ids: &ids,
        };
        let hints = Hints::default();
        let baseline = StateSnapshot::new(
            StateKind::Baseline,
            dialect.name(),
            schema.clone(),
            ids.clone(),
            "test",
        );
        let frame = Frame {
            label: "test.db",
            recorded: side,
            written: side,
            base: side,
            declared: side,
            hints: &hints,
            baseline: &baseline,
        };
        let mut state = E::State::default();
        let again = |_: &BTreeSet<ModuleId>| -> anyhow::Result<PlanningPlan> {
            anyhow::bail!("unexpected second diff")
        };
        now(dialect.schedule(
            &mut state,
            &mut conn,
            pbps_diff::order::propose(change_set(changes)),
            frame,
            None,
            &again,
        ))
        .map(|_| ())
    }

    #[test]
    fn only_postgres_rebuilds_partitioned_tables() {
        assert!(is_present::<pbps_pg::Postgres>());
        assert!(!is_present::<pbps_mssql::Mssql>());
        assert!(!is_present::<pbps_sqlite::dialect::Sqlite>());

        for &dialect in DialectName::ALL {
            let present =
                pbps_cli::with_plan_dialect!(crate::dialect_for(dialect), |d| { present_of(&d) });
            match dialect {
                DialectName::Postgres => {
                    assert!(present, "PostgreSQL must implement table_rebuilds")
                }
                DialectName::Mssql => assert!(!present, "SQL Server rebuilds no table"),
                DialectName::Sqlite => assert!(!present, "SQLite rebuilds no table"),
            }
        }
    }

    /// A table rebuild's statements are one transaction (DEC-2950.24).
    #[test]
    fn sqlite_refuses_a_table_rebuild_staged_and_takes_it_transactional() {
        let rebuilt = change_set([Change::Table(pbps_model::TableChange::RebuildTable {
            restated: Vec::new(),
            rowid: Default::default(),
            uid: "t_000001".parse().expect("a uid"),
            name: pbps_model::TableName::new("main", "t"),
            before: Box::default(),
            after: Box::default(),
            layout: Box::default(),
            statistics: false,
            max_rows: pbps_model::DEFAULT_REBUILD_MAX_ROWS,
        })]);
        let dialect = pbps_sqlite::dialect::Sqlite::default();
        require_transactional(&dialect, &rebuilt, false).expect("transactional");
        let refused = require_transactional(&dialect, &rebuilt, true)
            .expect_err("staged")
            .to_string();
        assert!(
            refused.contains("requires a transactional plan"),
            "{refused}"
        );
        // Negative: a staged plan without one passes.
        require_transactional(&dialect, &change_set([create_table()]), true).expect("passes");
    }

    #[test]
    fn only_a_partitioned_table_rebuild_counts_as_a_rebuild() {
        assert!(has_partition_rebuild(&change_set([rebuild()])));
        assert!(has_partition_rebuild(&change_set([
            create_table(),
            rebuild()
        ])));
        // Negative: neither a part of an expanded rebuild nor another change.
        assert!(!has_partition_rebuild(&change_set([
            copy_rows(),
            create_table()
        ])));
        assert!(!has_partition_rebuild(&ChangeSet::default()));
    }

    #[test]
    fn postgres_and_sql_server_refuse_a_rebuild_only_in_a_staged_run() {
        let postgres = pbps_pg::Postgres::new();
        let rebuilt = change_set([rebuild()]);
        assert_eq!(
            refusal(require_transactional(&postgres, &rebuilt, true)),
            STAGED
        );
        assert_eq!(
            refusal(require_transactional(&pbps_mssql::Mssql, &rebuilt, true)),
            STAGED
        );
        require_transactional(&postgres, &rebuilt, false).expect("unstaged");
        require_transactional(&pbps_mssql::Mssql, &rebuilt, false).expect("unstaged");
        let plain = change_set([create_table()]);
        require_transactional(&postgres, &plain, true).expect("no rebuild");
        require_transactional(&pbps_mssql::Mssql, &plain, true).expect("no rebuild");
    }

    #[test]
    fn sqlite_refuses_a_rebuild_staged_or_not() {
        let sqlite = pbps_sqlite::dialect::Sqlite::default();
        for staged in [false, true] {
            let rebuilt = change_set([rebuild()]);
            assert_eq!(
                refusal(require_transactional(&sqlite, &rebuilt, staged)),
                SQLITE
            );
            let plain = change_set([create_table()]);
            require_transactional(&sqlite, &plain, staged).expect("no rebuild");
        }
    }

    #[test]
    fn postgres_holds_the_source_of_a_rows_copy_and_nothing_without_one() {
        let postgres = pbps_pg::Postgres::new();
        // The lock is the window's first statement, and no other engine has it.
        let refused = refusal(window(&postgres, &change_set([copy_rows()])));
        assert!(refused.contains("LOCK"), "{refused}");
        window(&postgres, &change_set([create_table()])).expect("nothing to hold");
        window(&postgres, &ChangeSet::default()).expect("nothing to hold");
    }

    #[test]
    fn sql_server_holds_no_rebuild_window() {
        window(&pbps_mssql::Mssql, &change_set([rebuild(), copy_rows()])).expect("no window");
        window(&pbps_mssql::Mssql, &ChangeSet::default()).expect("no window");
    }

    #[test]
    fn sqlite_refuses_a_rebuild_at_the_window_and_passes_other_plans() {
        let sqlite = pbps_sqlite::dialect::Sqlite::default();
        assert_eq!(
            refusal(window(&sqlite, &change_set([create_table(), rebuild()]))),
            SQLITE
        );
        window(&sqlite, &change_set([create_table()])).expect("no rebuild");
        window(&sqlite, &ChangeSet::default()).expect("no rebuild");
    }

    #[test]
    fn postgres_expands_a_qualified_rebuild_root_against_the_target() {
        let postgres = pbps_pg::Postgres::new();
        assert_eq!(
            refusal(expand(&postgres, vec![create_table(), rebuild()])),
            NO_ROOT
        );
        assert_eq!(refusal(expand(&postgres, Vec::new())), NO_ROOT);
        assert_eq!(
            refusal(expand(&postgres, vec![rebuild(), create_table()])),
            NOT_ALONE
        );
        let refused = refusal(expand(&postgres, vec![rebuild()]));
        assert!(refused.contains(FOREIGN_QUERY), "{refused}");
    }

    #[test]
    fn sql_server_and_sqlite_refuse_to_expand_a_rebuild() {
        let sqlite = pbps_sqlite::dialect::Sqlite::default();
        assert_eq!(
            refusal(expand(&pbps_mssql::Mssql, vec![rebuild()])),
            SQL_SERVER
        );
        assert_eq!(refusal(expand(&sqlite, vec![rebuild()])), SQLITE);
    }

    #[test]
    fn postgres_schedules_a_plan_with_a_rebuild_through_the_expansion() {
        let postgres = pbps_pg::Postgres::new();
        let refused = refusal(schedule(&postgres, vec![create_table(), rebuild()]));
        assert_eq!(refused, NO_ROOT);
        // Negative: without a rebuild the schedule reads module dependents.
        let refused = refusal(schedule(&postgres, vec![create_table()]));
        assert!(
            refused != NO_ROOT && refused.contains(FOREIGN_QUERY),
            "{refused}"
        );
    }

    #[test]
    fn sql_server_schedules_no_rebuild_and_refuses_it_before_it_reads_the_target() {
        let refused = refusal(schedule(
            &pbps_mssql::Mssql,
            vec![create_table(), rebuild()],
        ));
        assert_eq!(refused, SQL_SERVER);
        // Negative: a plan with no rebuild and nothing to read is scheduled.
        schedule(&pbps_mssql::Mssql, Vec::new()).expect("nothing to read");
    }

    #[test]
    fn sqlite_schedules_no_rebuild_and_refuses_it_before_the_roles_of_the_plan() {
        let sqlite = pbps_sqlite::dialect::Sqlite::default();
        let role = || {
            Change::Role(RoleChange::CreateRole {
                uid: Uid::derived(UidKind::Role, "reader", 0),
                name: RoleName::new("reader"),
            })
        };
        assert_eq!(refusal(schedule(&sqlite, vec![role(), rebuild()])), SQLITE);
        // Negative: without a rebuild the next refusal is the roles'.
        let refused = refusal(schedule(&sqlite, vec![role()]));
        assert!(
            refused != SQLITE && refused.contains("scheduling role changes"),
            "{refused}"
        );
        schedule(&sqlite, Vec::new()).expect("nothing to read");
    }
}
