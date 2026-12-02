//! What a plan that leaves a table or partition `UNLOGGED` asks (DEC-2798.46).
//!
//! A crash empties an unlogged relation and replication leaves it out, so a
//! plan that leaves one can put rows under a permanent table's key that a crash
//! would take away, or fail halfway on a table a publication lists. `plan --db`
//! asks at the catalog-name position and apply asks again at its pre-flight,
//! because the target may have changed since. The positions stay where they
//! are.
//!
//! [`Postgres`] reads the target's referencing keys, then its publications.
//! [`Sqlite`] has no unlogged table and refuses from the plan alone; its
//! session's name walk asks it. [`Absent`] is for an engine with no step: it
//! refuses from the plan alone too, naming the engine. SQL Server selects it:
//! its dialect refuses to declare an unlogged table, and its positions do not
//! ask.

use pbps_cli::resolver::server::PlanningDialect;
use pbps_db::Conn;
use pbps_model::{ChangeSet, IdsFile, TableName};

use super::Features;

/// Whether engine `E` reads its target about unlogged relations. An engine
/// that only refuses them does not.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) const fn is_present<E: Features>() -> bool {
    <E::UnloggedRelations as Feature<E>>::PRESENT
}

/// Asking what stands against the relations a plan leaves unlogged.
#[allow(async_fn_in_trait)]
pub(crate) trait Feature<E: crate::emission::Engine + PlanningDialect> {
    const PRESENT: bool;

    /// Refuses what the target, or the engine, cannot take of the tables and
    /// partitions this plan leaves unlogged. `ids` finds the name the catalog
    /// has each by, and a `staged` plan commits between its statements. A
    /// failed read is an error, never "nothing stands against them".
    async fn refuse(
        dialect: &E,
        conn: &mut Conn,
        changes: &ChangeSet,
        ids: &IdsFile,
        staged: bool,
    ) -> anyhow::Result<()>;
}

/// Dispatches [`Feature::refuse`] from a concrete `dialect` value.
pub(crate) async fn refuse<E: Features>(
    dialect: &E,
    conn: &mut Conn,
    changes: &ChangeSet,
    ids: &IdsFile,
    staged: bool,
) -> anyhow::Result<()> {
    E::UnloggedRelations::refuse(dialect, conn, changes, ids, staged).await
}

/// Zero-size marker for engines with no step that checks unlogged relations.
/// Its answer is the second refusal of the provided catalog-name position.
pub(crate) struct Absent;

impl Absent {
    /// Refuses a plan that leaves a table or partition unlogged.
    pub(in crate::engine) fn refuse_unlogged(
        engine: &str,
        changes: &ChangeSet,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            !crate::deploy::leaves_something_unlogged(changes),
            "{engine} has no step that checks the foreign keys and publications of a table or partition this plan creates, attaches or makes unlogged"
        );
        Ok(())
    }
}

impl<E: crate::emission::Engine + PlanningDialect> Feature<E> for Absent {
    const PRESENT: bool = false;

    /// Neutral when the plan leaves nothing unlogged; refuses when it does,
    /// naming the dialect.
    async fn refuse(
        dialect: &E,
        _conn: &mut Conn,
        changes: &ChangeSet,
        _ids: &IdsFile,
        _staged: bool,
    ) -> anyhow::Result<()> {
        Self::refuse_unlogged(dialect.name(), changes)
    }
}

/// PostgreSQL asks its catalog what stands against an unlogged relation.
pub(crate) struct Postgres;

impl Postgres {
    /// Refuses an `UNLOGGED` partition this plan creates under a parent that a
    /// permanent table outside the declarations references (#1595,
    /// DEC-1595.1), asked of the catalog in the caller's transaction. A failed
    /// read is an error, never "no referencers": the engine accepts the
    /// partition, so nothing later would catch what this missed. Apply asks it
    /// again.
    async fn refuse_unlogged_partition_referencers(
        conn: &mut Conn,
        cs: &ChangeSet,
        ids: &pbps_model::IdsFile,
        staged: bool,
    ) -> anyhow::Result<()> {
        // Each parent under the name the catalog has it by: the partition names
        // it as declared, after a rename this plan may run first (#1613, #1690).
        let names = pbps_model::plan_names::PlanNames::of(&cs.changes, ids)?;
        let parents = crate::deploy::stored_unlogged_parents(&names);
        if parents.is_empty() {
            return Ok(());
        }
        let referencers = pbps_pg::catalog::permanent_referencers(conn, &parents)
            .await
            .map_err(|e| {
                anyhow::Error::new(e).context(
                    "cannot read the foreign keys that reference a parent this plan adds an unlogged \
                     partition to",
                )
            })?;
        crate::deploy::refuse_permanent_referencers(cs, &names, &referencers, staged)
    }

    /// Refuses making a table unlogged while a publication names it (#1489,
    /// DEC-1489.1), asked of the catalog in the caller's transaction. A failed
    /// read is an error, never "unpublished". Apply asks it again.
    async fn refuse_published_unlogged(
        conn: &mut Conn,
        cs: &ChangeSet,
        ids: &pbps_model::IdsFile,
    ) -> anyhow::Result<()> {
        let names = pbps_model::plan_names::PlanNames::of(&cs.changes, ids)?;
        let made_unlogged = crate::deploy::tables_made_unlogged(&names);
        if made_unlogged.is_empty() {
            return Ok(());
        }
        let stored: Vec<TableName> = made_unlogged.iter().map(|(_, s)| s.clone()).collect();
        let naming = pbps_pg::catalog::publications_naming(conn, &stored)
            .await
            .map_err(|e| {
                anyhow::Error::new(e)
                    .context("cannot read the publications of a table this plan makes unlogged")
            })?;
        crate::deploy::refuse_published_unlogged(&made_unlogged, &naming)
    }
}

impl Feature<pbps_pg::Postgres> for Postgres {
    const PRESENT: bool = true;

    /// The referencing keys first, then the publications. Neither is read when
    /// the plan leaves nothing of its kind unlogged.
    async fn refuse(
        _dialect: &pbps_pg::Postgres,
        conn: &mut Conn,
        changes: &ChangeSet,
        ids: &IdsFile,
        staged: bool,
    ) -> anyhow::Result<()> {
        Self::refuse_unlogged_partition_referencers(conn, changes, ids, staged).await?;
        Self::refuse_published_unlogged(conn, changes, ids).await
    }
}

/// SQLite has no unlogged table.
pub(crate) struct Sqlite;

impl Sqlite {
    /// Refuses a plan that leaves a table or partition unlogged, from the plan
    /// alone. SQLite's name walk calls it at both of the positions that walk.
    pub(in crate::engine) fn refuse_declared(changes: &ChangeSet) -> anyhow::Result<()> {
        anyhow::ensure!(
            !crate::deploy::leaves_something_unlogged(changes),
            "SQLite does not support unlogged tables"
        );
        Ok(())
    }
}

impl Feature<pbps_sqlite::dialect::Sqlite> for Sqlite {
    const PRESENT: bool = false;

    /// [`Self::refuse_declared`]: nothing is read, and the connection is not
    /// checked.
    async fn refuse(
        _dialect: &pbps_sqlite::dialect::Sqlite,
        _conn: &mut Conn,
        changes: &ChangeSet,
        _ids: &IdsFile,
        _staged: bool,
    ) -> anyhow::Result<()> {
        Self::refuse_declared(changes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::plan_session::sqlite::test_support::{TempDb, locked_file, now};
    use crate::engine::{ApplySession as _, Frame, PlanSession};
    use pbps_config::DialectName;
    use pbps_model::{
        Change, PartitionBound, PartitionOf, PlanBaseline, PlanOrigin, PlannedChange, SavedPlan,
        Schema, StateKind, StateSnapshot, Table, TableChange, TablePropertyChange, Uid, UidKind,
    };
    use pbps_sqlite::dialect::Sqlite as Lite;

    /// What a connection that is not PostgreSQL's says to a catalog read.
    const FOREIGN_QUERY: &str = "returning rows is not available on a SQLite connection";
    const REFERENCERS: &str = "cannot read the foreign keys that reference a parent this plan \
                               adds an unlogged partition to";
    const PUBLICATIONS: &str = "cannot read the publications of a table this plan makes unlogged";
    const SQLITE_REFUSAL: &str = "SQLite does not support unlogged tables";

    const fn present_of<E: Features>(_: &E) -> bool {
        is_present::<E>()
    }

    /// [`Feature::PRESENT`] of an answer no shipped engine need select.
    fn presence<F: Feature<Lite>>() -> bool {
        F::PRESENT
    }

    fn persistence(unlogged: bool) -> Change {
        Change::TableProperty(TablePropertyChange::SetTablePersistence {
            uid: Uid::derived(UidKind::Table, "app.t", 0),
            table: TableName::new("app", "t"),
            unlogged,
        })
    }

    fn partition(unlogged: bool) -> Change {
        Change::Table(TableChange::CreateTable {
            uid: Uid::derived(UidKind::Table, "app.p", 0),
            name: TableName::new("app", "p"),
            table: Box::new(Table {
                unlogged,
                partition_of: Some(PartitionOf {
                    parent: TableName::new("app", "ev"),
                    bound: PartitionBound::Default,
                    columns: Default::default(),
                }),
                ..Default::default()
            }),
            beside_default: None,
            moves_at_most: None,
        })
    }

    fn planned(changes: Vec<Change>) -> (ChangeSet, IdsFile) {
        let changes = ChangeSet {
            changes: changes.into_iter().map(PlannedChange::new).collect(),
        };
        let ids = crate::plan_fixture::ids(&changes);
        (changes, ids)
    }

    /// `dialect`'s answer for `changes` on a SQLite file that another
    /// connection holds under an exclusive lock, so that any read of it fails.
    fn on_a_locked_file<E: Features>(dialect: &E, changes: Vec<Change>) -> anyhow::Result<()> {
        let (_tmp, _locker, mut conn) = locked_file();
        let (changes, ids) = planned(changes);
        now(refuse(dialect, &mut conn, &changes, &ids, false))
    }

    fn message(result: anyhow::Result<()>) -> String {
        format!("{:#}", result.expect_err("must not pass"))
    }

    /// The catalog-name position's answer, then the catalog-order position's
    /// where the first passed.
    fn name_positions<E: PlanSession>(
        dialect: &E,
        conn: &mut Conn,
        changes: Vec<Change>,
    ) -> (anyhow::Result<()>, anyhow::Result<()>) {
        let (changes, ids) = planned(changes);
        let schema = Schema::default();
        let side = pbps_diff::Side {
            schema: &schema,
            ids: &ids,
        };
        let hints = pbps_model::Hints::default();
        let baseline = StateSnapshot::new(
            StateKind::Baseline,
            pbps_dialect::Dialect::name(dialect),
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
        let mut state = <E as PlanSession>::State::default();
        let mut plan = pbps_diff::order::propose(changes);
        let names =
            now(dialect.check_names_against_catalog(&mut state, conn, &mut plan, frame, false));
        let order = now(dialect.order_by_catalog(&mut state, conn, &mut plan, frame)).map(|_| ());
        (names, order)
    }

    fn saved(changes: Vec<Change>) -> SavedPlan {
        let (changes, ids) = planned(changes);
        SavedPlan::new(
            PlanOrigin::Database,
            "postgres",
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

    #[test]
    fn only_postgres_reads_its_target_about_unlogged_relations() {
        assert!(is_present::<pbps_pg::Postgres>());
        assert!(!is_present::<pbps_mssql::Mssql>());
        assert!(!is_present::<Lite>());
        assert!(!presence::<Absent>());

        for &dialect in DialectName::ALL {
            let present =
                pbps_cli::with_plan_dialect!(crate::dialect_for(dialect), |d| { present_of(&d) });
            assert_eq!(present, dialect == DialectName::Postgres, "{dialect:?}");
        }
    }

    #[test]
    fn postgres_reads_nothing_for_a_plan_that_leaves_nothing_unlogged() {
        let engine = pbps_pg::Postgres::new();
        on_a_locked_file(&engine, vec![persistence(false), partition(false)])
            .expect("nothing is read");
        // Negative: a table left unlogged is asked about.
        on_a_locked_file(&engine, vec![persistence(true)]).expect_err("the catalog is read");
    }

    #[test]
    fn postgres_asks_about_referencing_keys_before_publications() {
        let engine = pbps_pg::Postgres::new();
        // Both are asked of this plan, and the keys come first.
        let said = message(on_a_locked_file(
            &engine,
            vec![persistence(true), partition(true)],
        ));
        assert!(said.starts_with(REFERENCERS), "{said}");
        assert!(said.contains(FOREIGN_QUERY), "{said}");
        // Negative: with no unlogged partition only the publications are read.
        let said = message(on_a_locked_file(&engine, vec![persistence(true)]));
        assert!(said.starts_with(PUBLICATIONS), "{said}");
        assert!(said.contains(FOREIGN_QUERY), "{said}");
    }

    #[test]
    fn sqlite_refuses_an_unlogged_relation_from_the_plan_alone() {
        let engine = Lite::default();
        for change in [persistence(true), partition(true)] {
            assert_eq!(
                message(on_a_locked_file(&engine, vec![change])),
                SQLITE_REFUSAL
            );
        }
        // Negative: what stays logged passes.
        on_a_locked_file(&engine, vec![persistence(false), partition(false)])
            .expect("nothing is unlogged");
    }

    #[test]
    fn absent_refuses_an_unlogged_relation_naming_the_dialect() {
        let refusal = |engine: &str| {
            format!(
                "{engine} has no step that checks the foreign keys and publications of a table \
                 or partition this plan creates, attaches or makes unlogged"
            )
        };
        let (_tmp, _locker, mut conn) = locked_file();
        for change in [persistence(true), partition(true)] {
            let (changes, ids) = planned(vec![change]);
            let said = message(now(<Absent as Feature<Lite>>::refuse(
                &Lite::default(),
                &mut conn,
                &changes,
                &ids,
                false,
            )));
            assert_eq!(said, refusal("sqlite"));
        }
        // SQL Server selects this answer, under its own dialect's name.
        assert_eq!(
            message(on_a_locked_file(
                &pbps_mssql::Mssql,
                vec![persistence(true)]
            )),
            refusal("mssql")
        );
        // Negative: a plan that leaves nothing unlogged asks nothing.
        on_a_locked_file(&pbps_mssql::Mssql, vec![persistence(false)])
            .expect("nothing is unlogged");
    }

    #[test]
    fn postgres_planning_and_preflight_both_ask_about_unlogged_relations() {
        let (_tmp, _locker, mut conn) = locked_file();
        let dialect = pbps_pg::Postgres::new();
        // A change of persistence names nothing, so the first read of the
        // planning position is the unlogged one.
        let (planning, _) = name_positions(&dialect, &mut conn, vec![persistence(true)]);
        let said = message(planning);
        assert!(said.starts_with(PUBLICATIONS), "{said}");
        let plan = saved(vec![persistence(true), partition(true)]);
        let said = message(now(dialect.preflight_limits(&mut conn, &plan)).map(|_| ()));
        assert!(said.starts_with(REFERENCERS), "{said}");
        // Negative: neither reads for a plan that leaves nothing unlogged.
        let (planning, _) = name_positions(&dialect, &mut conn, vec![persistence(false)]);
        planning.expect("nothing is read");
        now(dialect.preflight_limits(&mut conn, &saved(vec![persistence(false)])))
            .expect("nothing is read");
    }

    #[test]
    fn sqlite_name_positions_refuse_an_unlogged_table_once_the_inventory_is_read() {
        let dialect = Lite::default();
        let (_tmp, mut conn) = TempDb::create();
        let (names, order) = name_positions(&dialect, &mut conn, vec![persistence(true)]);
        assert_eq!(message(names), SQLITE_REFUSAL);
        assert_eq!(message(order), SQLITE_REFUSAL);
        // On a file that cannot be read the inventory's failure comes first.
        let (_tmp, _locker, mut locked) = locked_file();
        let (names, order) = name_positions(&dialect, &mut locked, vec![persistence(true)]);
        for answer in [names, order] {
            let said = message(answer);
            assert!(!said.contains("unlogged"), "{said}");
        }
        // Negative: an empty plan passes both positions.
        let (names, order) = name_positions(&dialect, &mut conn, Vec::new());
        names.expect("nothing to refuse");
        order.expect("nothing to order");
    }
}
