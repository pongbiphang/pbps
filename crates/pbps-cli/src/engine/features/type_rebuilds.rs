//! Rebuilding a declared type under the columns that hold it (DEC-2798.34).
//!
//! PostgreSQL cannot remove or reorder an enum's labels in place, so a plan
//! creates a replacement, retypes the columns and swaps the names
//! (DEC-1635.7); a domain it cannot alter in place is rebuilt the same way
//! (DEC-1635.9). Connected planning reads what that needs of the target: before
//! the differ writes the change, each enum's comment and which domains an array
//! holds; before the schedule, the modules over a rebuilt enum; and, once the
//! plan is ordered, how many rows an enum retype would strand. Apply counts the
//! dependents again as its transaction opens and in the census of a staged run.
//! The positions that call these stay where they are.
//!
//! [`Postgres`] answers all of it. [`Mssql`] and [`Sqlite`] rebuild no type.
//! SQL Server answers that there is nothing to read, count or refuse. SQLite
//! refuses an enum rebuild at apply and before the schedule, a retype that could
//! strand rows, and a base type whose facts it would have to read; otherwise it
//! answers nothing. No two engines give the same whole answer, so the module has
//! no `Absent`.

use std::collections::BTreeSet;

use pbps_cli::resolver::server::PlanningDialect;
use pbps_db::Conn;
use pbps_dialect::Dialect as _;
use pbps_dialect::routines::RoutineAdmission;
use pbps_model::{Change, ChangeSet, Hints, IdsFile, ModuleId, Schema};

use super::Features;
use crate::deploy::services::Progress;
use crate::engine::apply_session::sqlite::{has_change, refuse_if};
use crate::engine::plan_session::Frame;

/// Whether engine `E` rebuilds declared types. An engine that only refuses a
/// rebuild, or passes what it was given, does not.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) const fn is_present<E: Features>() -> bool {
    <E::TypeRebuilds as Feature<E>>::PRESENT
}

/// Reading what a type rebuild needs of the target, and refusing a rebuild the
/// engine cannot carry out.
#[allow(async_fn_in_trait)]
pub(crate) trait Feature<E: crate::emission::Engine + PlanningDialect> {
    const PRESENT: bool;

    /// Recounts, where the plan runs, the dependents of the enums it rebuilds: a
    /// dependent that appeared on an enum after the plan was made is refused by
    /// name before the first statement (DEC-1635.7). Inside the apply's own
    /// transaction, after the lock.
    ///
    /// Required: an engine that was never asked must not read as one with no enum
    /// to rebuild.
    async fn check_enum_rebuild_census(
        dialect: &E,
        conn: &mut Conn,
        changes: &ChangeSet,
        stored: &IdsFile,
        resuming: bool,
    ) -> anyhow::Result<()>;

    /// Adds to `hints` what rebuilding a type of the base needs of the target
    /// and the differ cannot see: each enum's comment, which the replacement
    /// carries, and the domains an array holds, which are rebuilt where another
    /// domain is tightened in place (DEC-1635.7, DEC-1635.9).
    ///
    /// An engine with no step to read them must refuse a base that declares a
    /// type: that is not "no facts".
    async fn read_type_hints(
        dialect: &E,
        conn: &mut Conn,
        base: &Schema,
        recorded_ids: &IdsFile,
        hints: &mut Hints,
    ) -> anyhow::Result<()>;

    /// The modules a plan must rebuild around the enums it rebuilds and does not
    /// yet, found in the planning transaction (DEC-1635.7).
    ///
    /// What stands on a rebuilt enum comes down and goes back through the module
    /// rebuild, and anything else is refused by name. Only PostgreSQL has enums
    /// to rebuild; SQL Server has no module to add.
    async fn enum_dependents_before_schedule(
        dialect: &E,
        conn: &mut Conn,
        changes: &ChangeSet,
        declared: Option<&Schema>,
        recorded_ids: &IdsFile,
    ) -> anyhow::Result<BTreeSet<ModuleId>>;

    /// Counts, by the same probes apply runs, the rows a type rebuild's retype
    /// asks about — a removed label, a narrower domain base, a duplicate under
    /// a new collation — so the plan is refused by name and with a count before
    /// anything is written (DEC-1635.7, DEC-1635.9, DEC-3442.6).
    /// `Ok(None)` when the plan asks nothing of the rows; the outer error is
    /// the plan's names failing to resolve, and the inner result is the
    /// probes' own, which neutral code keeps until it has recorded the notes
    /// the probes made.
    ///
    /// Refuses (as the probes' result) a plan that retypes an enum when the
    /// engine has no step to count them.
    async fn probe_stranded_rows(
        dialect: &E,
        conn: &mut Conn,
        admission: &RoutineAdmission,
        changes: &ChangeSet,
        frame: Frame<'_>,
        progress: Option<&Progress>,
    ) -> anyhow::Result<Option<anyhow::Result<()>>>;
}

/// Dispatches [`Feature::check_enum_rebuild_census`] from a concrete `dialect` value.
pub(crate) async fn check_enum_rebuild_census<E: Features>(
    dialect: &E,
    conn: &mut Conn,
    changes: &ChangeSet,
    stored: &IdsFile,
    resuming: bool,
) -> anyhow::Result<()> {
    E::TypeRebuilds::check_enum_rebuild_census(dialect, conn, changes, stored, resuming).await
}

/// Dispatches [`Feature::read_type_hints`] from a concrete `dialect` value.
pub(crate) async fn read_type_hints<E: Features>(
    dialect: &E,
    conn: &mut Conn,
    base: &Schema,
    recorded_ids: &IdsFile,
    hints: &mut Hints,
) -> anyhow::Result<()> {
    E::TypeRebuilds::read_type_hints(dialect, conn, base, recorded_ids, hints).await
}

/// Dispatches [`Feature::enum_dependents_before_schedule`] from a concrete `dialect` value.
pub(crate) async fn enum_dependents_before_schedule<E: Features>(
    dialect: &E,
    conn: &mut Conn,
    changes: &ChangeSet,
    declared: Option<&Schema>,
    recorded_ids: &IdsFile,
) -> anyhow::Result<BTreeSet<ModuleId>> {
    E::TypeRebuilds::enum_dependents_before_schedule(dialect, conn, changes, declared, recorded_ids)
        .await
}

/// Dispatches [`Feature::probe_stranded_rows`] from a concrete `dialect` value.
pub(crate) async fn probe_stranded_rows<E: Features>(
    dialect: &E,
    conn: &mut Conn,
    admission: &RoutineAdmission,
    changes: &ChangeSet,
    frame: Frame<'_>,
    progress: Option<&Progress>,
) -> anyhow::Result<Option<anyhow::Result<()>>> {
    E::TypeRebuilds::probe_stranded_rows(dialect, conn, admission, changes, frame, progress).await
}

/// Whether the plan retypes an enum so that rows could be stranded: a cast that
/// changes the labels' meaning, or a relabel that removes one. SQLite, which
/// cannot count them, refuses only then; PostgreSQL asks its dialect instead.
fn enum_retype_strands_rows(changes: &ChangeSet) -> bool {
    changes.changes.iter().any(|p| {
        matches!(&p.change, pbps_model::Change::TypeValue(pbps_model::TypeValueChange::EnumRebuild {
            step: pbps_model::EnumRebuildStep::Retype { values, .. }, ..
        }) if match values.as_ref() {
            pbps_model::ValueChange::Cast { from, to, .. } => from != to,
            pbps_model::ValueChange::Relabel { removed } => !removed.is_empty(),
        })
    })
}

/// PostgreSQL rebuilds enums and domains.
pub(crate) struct Postgres;

impl Feature<pbps_pg::Postgres> for Postgres {
    const PRESENT: bool = true;

    /// Takes the census again when the plan rebuilds an enum.
    async fn check_enum_rebuild_census(
        _dialect: &pbps_pg::Postgres,
        conn: &mut Conn,
        changes: &ChangeSet,
        stored: &IdsFile,
        resuming: bool,
    ) -> anyhow::Result<()> {
        if !changes.changes.iter().any(|p| {
            matches!(
                p.change,
                pbps_model::Change::TypeValue(pbps_model::TypeValueChange::EnumRebuild { .. })
            )
        }) {
            return Ok(());
        }
        pbps_pg::type_rebuild::census(conn, changes, None, stored, resuming)
            .await
            .map(|_| ())
            .map_err(|e| anyhow::anyhow!("{e}"))
    }

    /// Reads the comments of the base's enums and the domains an array holds.
    async fn read_type_hints(
        _dialect: &pbps_pg::Postgres,
        conn: &mut Conn,
        base: &Schema,
        recorded_ids: &IdsFile,
        hints: &mut Hints,
    ) -> anyhow::Result<()> {
        let types: Vec<_> = base.types.keys().cloned().collect();
        hints.enum_comments = pbps_pg::type_rebuild::comments(conn, &types).await?;
        let domains: Vec<_> = base
            .types
            .iter()
            .filter(|(_, ty)| matches!(ty, pbps_model::ManagedType::Domain { .. }))
            .filter_map(|(name, _)| Some((recorded_ids.type_uid(name)?.clone(), name.clone())))
            .collect();
        hints.domain_array_holders = pbps_pg::domain_alter::array_holders(conn, &domains).await?;
        Ok(())
    }

    /// The modules the census finds to rebuild; nothing is read without an enum rebuild.
    async fn enum_dependents_before_schedule(
        _dialect: &pbps_pg::Postgres,
        conn: &mut Conn,
        changes: &ChangeSet,
        declared: Option<&Schema>,
        before: &IdsFile,
    ) -> anyhow::Result<BTreeSet<ModuleId>> {
        if !changes.changes.iter().any(|p| {
            matches!(
                p.change,
                pbps_model::Change::TypeValue(pbps_model::TypeValueChange::EnumRebuild { .. })
            )
        }) {
            return Ok(BTreeSet::new());
        }
        let census = pbps_pg::type_rebuild::census(conn, changes, declared, before, false)
            .await
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        Ok(census.rebuild)
    }

    /// Runs apply's probes when the dialect says a rebuild asks something.
    async fn probe_stranded_rows(
        dialect: &pbps_pg::Postgres,
        conn: &mut Conn,
        admission: &RoutineAdmission,
        changes: &ChangeSet,
        frame: Frame<'_>,
        progress: Option<&Progress>,
    ) -> anyhow::Result<Option<anyhow::Result<()>>> {
        // What a rebuild asks of the rows is asked now, by the same probes the
        // apply runs, so the plan is refused by name and with a count before
        // anything is written (DEC-1635.7, DEC-1635.9). What is judged on a
        // copy is the exception: the plan makes no copy, and apply asks it
        // before anything runs (ADR-0021).
        let retypes = changes.changes.iter().any(|p| {
            matches!(
                &p.change,
                pbps_model::Change::TypeValue(pbps_model::TypeValueChange::EnumRebuild {
                    step: pbps_model::EnumRebuildStep::Retype { .. },
                    ..
                })
            )
        });
        if !retypes {
            return Ok(None);
        }
        let names = pbps_model::plan_names::PlanNames::of(&changes.changes, frame.written.ids)?;
        let partitions = crate::deploy::probe_partitions(frame.recorded.schema, &names);
        let before = pbps_model::operation::Snapshot {
            schema: frame.recorded.schema,
            ids: frame.recorded.ids,
        };
        if !dialect
            .preflight_with_sources(&names, &partitions, before)
            .rebuild_asks
        {
            return Ok(None);
        }
        Ok(Some(
            crate::deploy::run_probes_observed(
                conn,
                admission,
                dialect,
                &names,
                &partitions,
                Some(before),
                None,
                progress,
            )
            .await,
        ))
    }
}

/// SQL Server rebuilds no type.
pub(crate) struct Mssql;

impl Feature<pbps_mssql::Mssql> for Mssql {
    const PRESENT: bool = false;

    /// SQL Server has no enum to rebuild.
    async fn check_enum_rebuild_census(
        _dialect: &pbps_mssql::Mssql,
        _conn: &mut Conn,
        _changes: &ChangeSet,
        _stored: &IdsFile,
        _resuming: bool,
    ) -> anyhow::Result<()> {
        Ok(())
    }

    /// SQL Server has no such type, so it adds no hint.
    async fn read_type_hints(
        _dialect: &pbps_mssql::Mssql,
        _conn: &mut Conn,
        _base: &Schema,
        _recorded_ids: &IdsFile,
        _hints: &mut Hints,
    ) -> anyhow::Result<()> {
        Ok(())
    }

    /// SQL Server has no enum, so no module stands on one.
    async fn enum_dependents_before_schedule(
        _dialect: &pbps_mssql::Mssql,
        _conn: &mut Conn,
        _changes: &ChangeSet,
        _declared: Option<&Schema>,
        _recorded_ids: &IdsFile,
    ) -> anyhow::Result<BTreeSet<ModuleId>> {
        Ok(BTreeSet::new())
    }

    /// SQL Server has neither enums nor domains, so no row is stranded.
    async fn probe_stranded_rows(
        _dialect: &pbps_mssql::Mssql,
        _conn: &mut Conn,
        _admission: &RoutineAdmission,
        _changes: &ChangeSet,
        _frame: Frame<'_>,
        _progress: Option<&Progress>,
    ) -> anyhow::Result<Option<anyhow::Result<()>>> {
        Ok(None)
    }
}

/// SQLite declares no type, so it rebuilds none.
pub(crate) struct Sqlite;

impl Feature<pbps_sqlite::dialect::Sqlite> for Sqlite {
    const PRESENT: bool = false;

    /// Refuses a plan that carries an enum rebuild: SQLite has no enum types.
    async fn check_enum_rebuild_census(
        _dialect: &pbps_sqlite::dialect::Sqlite,
        _conn: &mut Conn,
        changes: &ChangeSet,
        _stored: &IdsFile,
        _resuming: bool,
    ) -> anyhow::Result<()> {
        let rebuilds = has_change(changes, |c| {
            matches!(
                c,
                Change::TypeValue(pbps_model::TypeValueChange::EnumRebuild { .. })
            )
        });
        refuse_if(rebuilds, "SQLite has no enum types to rebuild")
    }

    /// Refuses a base type, whose facts are unread rather than absent. The
    /// position's combined guard refuses first, so this refusal is what a caller
    /// of this answer alone gets.
    async fn read_type_hints(
        dialect: &pbps_sqlite::dialect::Sqlite,
        _conn: &mut Conn,
        base: &Schema,
        _recorded_ids: &IdsFile,
        _hints: &mut Hints,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            base.types.is_empty(),
            "{} has no step that reads the target facts a type or an extension change needs",
            dialect.name()
        );
        Ok(())
    }

    /// No module, after refusing an enum rebuild.
    async fn enum_dependents_before_schedule(
        dialect: &pbps_sqlite::dialect::Sqlite,
        _conn: &mut Conn,
        changes: &ChangeSet,
        _declared: Option<&Schema>,
        _recorded_ids: &IdsFile,
    ) -> anyhow::Result<BTreeSet<ModuleId>> {
        anyhow::ensure!(
            !changes.changes.iter().any(|p| matches!(
                p.change,
                pbps_model::Change::TypeValue(pbps_model::TypeValueChange::EnumRebuild { .. })
            )),
            "{} has no step that reads what depends on an enum this plan rebuilds",
            dialect.name()
        );
        Ok(BTreeSet::new())
    }

    /// Refuses, as the probes' result, a retype that could strand rows.
    async fn probe_stranded_rows(
        dialect: &pbps_sqlite::dialect::Sqlite,
        _conn: &mut Conn,
        _admission: &RoutineAdmission,
        changes: &ChangeSet,
        _frame: Frame<'_>,
        _progress: Option<&Progress>,
    ) -> anyhow::Result<Option<anyhow::Result<()>>> {
        Ok(enum_retype_strands_rows(changes).then(|| {
            Err(anyhow::anyhow!(
                "{} has no step that counts the rows an enum retype or a narrower domain base strands",
                dialect.name()
            ))
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::plan_session::PlanSession as _;
    use crate::engine::plan_session::sqlite::test_support::{TempDb, now};
    use pbps_config::DialectName;
    use pbps_model::{
        Change, ColumnName, ColumnRef, ColumnType, DomainHalf, EnumRebuildStep, Extension,
        ManagedType, PlannedChange, StateKind, StateSnapshot, TableName, TypeRef, TypeValueChange,
        Uid, UidKind, ValueChange,
    };

    const SQLITE_CENSUS: &str = "SQLite has no enum types to rebuild";
    const SQLITE_FACTS: &str =
        "sqlite has no step that reads the target facts a type or an extension change needs";
    const SQLITE_DEPENDENTS: &str =
        "sqlite has no step that reads what depends on an enum this plan rebuilds";
    const SQLITE_STRANDED: &str =
        "sqlite has no step that counts the rows an enum retype or a narrower domain base strands";

    const fn present_of<E: Features>(_: &E) -> bool {
        is_present::<E>()
    }

    fn type_name() -> TypeRef {
        "app.mood".parse().expect("type name")
    }

    fn type_uid() -> Uid {
        Uid::derived(UidKind::Type, "app.mood", 0)
    }

    fn enumeration() -> ManagedType {
        ManagedType::Enum {
            values: vec!["ok".into()],
        }
    }

    fn domain() -> ManagedType {
        ManagedType::Domain {
            base: "integer".parse().expect("base type"),
            not_null: false,
            default: None,
            checks: Default::default(),
            collation: None,
        }
    }

    /// A schema declaring `definition`, with the ids file that names it.
    fn declaring(definition: ManagedType) -> (Schema, IdsFile) {
        let mut schema = Schema::default();
        schema.types.insert(type_name(), definition);
        let mut ids = IdsFile::default();
        ids.types.insert(type_uid(), type_name());
        (schema, ids)
    }

    fn plan(changes: impl IntoIterator<Item = Change>) -> ChangeSet {
        ChangeSet {
            changes: changes.into_iter().map(PlannedChange::new).collect(),
        }
    }

    fn rebuild(step: EnumRebuildStep) -> Change {
        Change::TypeValue(TypeValueChange::EnumRebuild {
            uid: type_uid(),
            name: type_name(),
            tmp: "app.mood_new".parse().expect("type name"),
            step,
        })
    }

    fn create(removed: &[&str]) -> Change {
        rebuild(EnumRebuildStep::Create {
            definition: Box::new(enumeration()),
            removed: removed.iter().map(|label| (*label).into()).collect(),
            ordinal: 0,
            over: None,
            why: None,
        })
    }

    fn column_uid() -> Uid {
        Uid::derived(UidKind::Column, "app.t.a", 0)
    }

    fn column() -> ColumnRef {
        TableName::new("app", "t").column(ColumnName::from("a"))
    }

    /// The identities of the table and column the retypes change.
    fn retyped_ids() -> IdsFile {
        let mut ids = IdsFile::default();
        ids.tables.insert(
            Uid::derived(UidKind::Table, "app.t", 0),
            TableName::new("app", "t"),
        );
        ids.columns.insert(column_uid(), column());
        ids
    }

    fn retype(values: ValueChange) -> Change {
        rebuild(EnumRebuildStep::Retype {
            column_uid: column_uid(),
            column: column(),
            to: ColumnType::reference(type_name()),
            array: false,
            values: Box::new(values),
        })
    }

    fn relabel(removed: &[&str]) -> ValueChange {
        ValueChange::Relabel {
            removed: removed.iter().map(|label| (*label).into()).collect(),
        }
    }

    fn cast(from: &str, to: &str) -> ValueChange {
        ValueChange::Cast {
            from: from.parse().expect("leaf type"),
            to: to.parse().expect("leaf type"),
            arrays: 0,
            using: None,
        }
    }

    /// A type change that rebuilds nothing.
    fn domain_alteration() -> Change {
        Change::TypeValue(TypeValueChange::AlterDomain {
            uid: type_uid(),
            name: type_name(),
            from: Box::new(domain()),
            to: Box::new(domain()),
            half: DomainHalf::Tighten,
        })
    }

    /// Plans that rebuild no enum.
    fn rebuilding_nothing() -> [ChangeSet; 2] {
        [ChangeSet::default(), plan([domain_alteration()])]
    }

    /// Plans that rebuild an enum, found behind another change.
    fn rebuilding() -> [ChangeSet; 2] {
        [
            plan([domain_alteration(), create(&[])]),
            plan([domain_alteration(), retype(relabel(&[]))]),
        ]
    }

    /// Retypes after which a row could hold a value the column no longer takes.
    fn stranding() -> [ChangeSet; 2] {
        [
            plan([domain_alteration(), retype(relabel(&["sad"]))]),
            plan([domain_alteration(), retype(cast("integer", "text"))]),
        ]
    }

    /// Plans that strand no row: no retype, or one that keeps every value. A
    /// removed label counts at the retype, not at the replacement's creation.
    fn stranding_nothing() -> [ChangeSet; 5] {
        [
            ChangeSet::default(),
            plan([domain_alteration()]),
            plan([create(&["sad"])]),
            plan([retype(relabel(&[]))]),
            plan([retype(cast("text", "text"))]),
        ]
    }

    /// Asks the probe about `changes` over empty schemas named by `ids`.
    fn probe<E: Features>(
        dialect: &E,
        conn: &mut Conn,
        ids: &IdsFile,
        changes: &ChangeSet,
    ) -> anyhow::Result<Option<anyhow::Result<()>>> {
        let schema = Schema::default();
        let hints = Hints::default();
        let baseline = StateSnapshot::new(
            StateKind::Baseline,
            dialect.name(),
            Schema::default(),
            IdsFile::default(),
            "test",
        );
        let side = pbps_diff::Side {
            schema: &schema,
            ids,
        };
        let frame = Frame {
            label: "test.db",
            recorded: side,
            written: side,
            base: side,
            declared: side,
            hints: &hints,
            baseline: &baseline,
        };
        now(probe_stranded_rows(
            dialect,
            conn,
            &RoutineAdmission::default(),
            changes,
            frame,
            None,
        ))
    }

    fn untouched(hints: &Hints) -> bool {
        !hints.target_read
            && hints.enum_comments.is_empty()
            && hints.domain_array_holders.is_empty()
    }

    #[test]
    fn only_postgres_rebuilds_declared_types() {
        assert!(is_present::<pbps_pg::Postgres>());
        assert!(!is_present::<pbps_mssql::Mssql>());
        assert!(!is_present::<pbps_sqlite::dialect::Sqlite>());

        for &dialect in DialectName::ALL {
            let present =
                pbps_cli::with_plan_dialect!(crate::dialect_for(dialect), |d| { present_of(&d) });
            match dialect {
                DialectName::Postgres => assert!(present),
                DialectName::Mssql | DialectName::Sqlite => assert!(!present),
            }
        }
    }

    #[test]
    fn postgres_recounts_dependents_only_for_a_plan_that_rebuilds_an_enum() {
        let (_tmp, mut conn) = TempDb::create();
        let postgres = pbps_pg::Postgres::new();
        for resuming in [false, true] {
            for changes in rebuilding_nothing() {
                now(check_enum_rebuild_census(
                    &postgres,
                    &mut conn,
                    &changes,
                    &IdsFile::default(),
                    resuming,
                ))
                .expect("no enum rebuild leaves nothing to count");
            }
            for changes in rebuilding() {
                // The connection holds no PostgreSQL catalog: a census that
                // cannot be taken is not a clean one.
                let error = now(check_enum_rebuild_census(
                    &postgres,
                    &mut conn,
                    &changes,
                    &IdsFile::default(),
                    resuming,
                ))
                .expect_err("an enum rebuild must be counted")
                .to_string();
                assert_ne!(error, SQLITE_CENSUS);
            }
        }
    }

    #[test]
    fn postgres_does_not_report_unread_type_facts_as_none() {
        let (_tmp, mut conn) = TempDb::create();
        let postgres = pbps_pg::Postgres::new();
        let mut hints = Hints::default();
        now(read_type_hints(
            &postgres,
            &mut conn,
            &Schema::default(),
            &IdsFile::default(),
            &mut hints,
        ))
        .expect("a base without a type has no fact to read");
        assert!(untouched(&hints));
        for definition in [enumeration(), domain()] {
            let (base, ids) = declaring(definition);
            now(read_type_hints(
                &postgres, &mut conn, &base, &ids, &mut hints,
            ))
            .expect_err("an unreadable catalog does not say there is no fact");
        }
    }

    #[test]
    fn postgres_reads_dependents_only_for_a_plan_that_rebuilds_an_enum() {
        let (_tmp, mut conn) = TempDb::create();
        let postgres = pbps_pg::Postgres::new();
        let declared = Schema::default();
        for changes in rebuilding_nothing() {
            let found = now(enum_dependents_before_schedule(
                &postgres,
                &mut conn,
                &changes,
                Some(&declared),
                &IdsFile::default(),
            ))
            .expect("no enum rebuild leaves nothing to read");
            assert!(found.is_empty());
        }
        for changes in rebuilding() {
            let error = now(enum_dependents_before_schedule(
                &postgres,
                &mut conn,
                &changes,
                Some(&declared),
                &IdsFile::default(),
            ))
            .expect_err("unread dependents are not no dependents")
            .to_string();
            assert_ne!(error, SQLITE_DEPENDENTS);
        }
    }

    #[test]
    fn postgres_probes_only_where_the_dialect_says_a_rebuild_asks() {
        let (_tmp, mut conn) = TempDb::create();
        let postgres = pbps_pg::Postgres::new();
        // Without a retype no name is resolved and nothing is asked.
        for changes in [
            ChangeSet::default(),
            plan([domain_alteration()]),
            plan([create(&["sad"])]),
        ] {
            assert!(
                probe(&postgres, &mut conn, &IdsFile::default(), &changes)
                    .expect("nothing to probe")
                    .is_none()
            );
        }
        let onto = |checks: &[&str]| {
            rebuild(EnumRebuildStep::Create {
                definition: Box::new(ManagedType::Domain {
                    base: "integer".parse().expect("base type"),
                    not_null: false,
                    default: None,
                    checks: checks
                        .iter()
                        .map(|expression| ("positive".into(), (*expression).to_owned()))
                        .collect(),
                    collation: None,
                }),
                removed: Vec::new(),
                ordinal: 0,
                over: None,
                why: None,
            })
        };
        let same_base = |checks| plan([onto(checks), retype(cast("integer", "integer"))]);
        for changes in [
            plan([retype(relabel(&[]))]),
            plan([retype(cast("text", "text"))]),
            same_base(&[]),
        ] {
            assert!(
                probe(&postgres, &mut conn, &retyped_ids(), &changes)
                    .expect("the plan's names resolve")
                    .is_none(),
                "{changes:?}"
            );
        }
        for changes in stranding().into_iter().chain([same_base(&["VALUE > 0"])]) {
            let error = probe(&postgres, &mut conn, &retyped_ids(), &changes)
                .expect("the plan's names resolve")
                .expect("the rows are asked about")
                .expect_err("rows that cannot be counted are not zero rows");
            assert_eq!(
                error.to_string(),
                "the session settings this dialect's statements depend on could not be set"
            );
            // Names that do not resolve are the position's own error, not a
            // probe result to be kept until later.
            assert!(probe(&postgres, &mut conn, &IdsFile::default(), &changes).is_err());
        }
    }

    #[test]
    fn postgres_planning_positions_ask_the_target_about_a_type_rebuild() {
        let (_tmp, mut conn) = TempDb::create();
        let postgres = pbps_pg::Postgres::new();
        let (base, ids) = declaring(enumeration());
        let mut hints = Hints::default();
        now(postgres.type_rebuild_hints(&mut conn, &base, &base, &ids, &ids, &mut hints))
            .expect_err("the position reads the facts of a base type");
        for changes in rebuilding() {
            now(postgres.read_before_schedule(&mut conn, &changes, &base, &ids))
                .expect_err("the position reads what depends on a rebuilt enum");
        }
    }

    #[test]
    fn sql_server_has_nothing_to_read_count_or_refuse_for_a_type_rebuild() {
        let (_tmp, mut conn) = TempDb::create();
        let sql_server = pbps_mssql::Mssql;
        let (base, ids) = declaring(enumeration());
        for changes in rebuilding().into_iter().chain(stranding()) {
            for resuming in [false, true] {
                now(check_enum_rebuild_census(
                    &sql_server,
                    &mut conn,
                    &changes,
                    &ids,
                    resuming,
                ))
                .expect("SQL Server has no enum to count");
            }
            let found = now(enum_dependents_before_schedule(
                &sql_server,
                &mut conn,
                &changes,
                Some(&base),
                &ids,
            ))
            .expect("SQL Server has no enum to depend on");
            assert!(found.is_empty());
            assert!(
                probe(&sql_server, &mut conn, &IdsFile::default(), &changes)
                    .expect("nothing to probe")
                    .is_none()
            );
            let reads = now(sql_server.read_before_schedule(&mut conn, &changes, &base, &ids))
                .expect("the position has no enum to read for");
            assert!(reads.enum_rebuild.is_empty());
        }
        let mut hints = Hints::default();
        now(read_type_hints(
            &sql_server,
            &mut conn,
            &base,
            &ids,
            &mut hints,
        ))
        .expect("SQL Server adds no hint");
        now(sql_server.type_rebuild_hints(&mut conn, &base, &base, &ids, &ids, &mut hints))
            .expect("nor does its position");
        assert!(untouched(&hints));
    }

    #[test]
    fn sqlite_refuses_to_apply_an_enum_rebuild() {
        let (_tmp, mut conn) = TempDb::create();
        let sqlite = pbps_sqlite::dialect::Sqlite::default();
        for resuming in [false, true] {
            for changes in rebuilding() {
                let error = now(check_enum_rebuild_census(
                    &sqlite,
                    &mut conn,
                    &changes,
                    &IdsFile::default(),
                    resuming,
                ))
                .expect_err("SQLite cannot rebuild an enum")
                .to_string();
                assert_eq!(error, SQLITE_CENSUS);
            }
            for changes in rebuilding_nothing() {
                now(check_enum_rebuild_census(
                    &sqlite,
                    &mut conn,
                    &changes,
                    &IdsFile::default(),
                    resuming,
                ))
                .expect("no enum rebuild is nothing to refuse");
            }
        }
    }

    #[test]
    fn sqlite_does_not_report_the_facts_of_a_base_type_as_none() {
        let (_tmp, mut conn) = TempDb::create();
        let sqlite = pbps_sqlite::dialect::Sqlite::default();
        let mut hints = Hints::default();
        for definition in [enumeration(), domain()] {
            let (base, ids) = declaring(definition);
            let error = now(read_type_hints(&sqlite, &mut conn, &base, &ids, &mut hints))
                .expect_err("SQLite cannot read a type's facts")
                .to_string();
            assert_eq!(error, SQLITE_FACTS);
        }
        now(read_type_hints(
            &sqlite,
            &mut conn,
            &Schema::default(),
            &IdsFile::default(),
            &mut hints,
        ))
        .expect("a base without a type has no fact to read");
        assert!(untouched(&hints));
    }

    #[test]
    fn sqlite_hint_position_keeps_its_combined_guard_ahead_of_the_type_answer() {
        let (_tmp, mut conn) = TempDb::create();
        let sqlite = pbps_sqlite::dialect::Sqlite::default();
        let (typed, ids) = declaring(enumeration());
        let mut packaged = Schema::default();
        packaged.extensions.insert(
            "citext".into(),
            Extension {
                schema: "ext".into(),
                version: "1.6".into(),
            },
        );
        let empty = Schema::default();
        let mut hints = Hints::default();
        // A type or a package of the base, and a declared package: the last two
        // are refused although the type answer alone passes them.
        for (base, declared) in [(&typed, &empty), (&packaged, &empty), (&empty, &packaged)] {
            let error =
                now(sqlite.type_rebuild_hints(&mut conn, base, declared, &ids, &ids, &mut hints))
                    .expect_err("SQLite cannot read these facts")
                    .to_string();
            assert_eq!(error, SQLITE_FACTS);
        }
        now(read_type_hints(
            &sqlite, &mut conn, &packaged, &ids, &mut hints,
        ))
        .expect("a package is not this capability's to refuse");
        // A type that is only declared asks for no fact of the target.
        now(sqlite.type_rebuild_hints(&mut conn, &empty, &typed, &ids, &ids, &mut hints))
            .expect("an empty base without packages asks nothing");
        assert!(untouched(&hints));
    }

    #[test]
    fn sqlite_refuses_to_schedule_an_enum_rebuild() {
        let (_tmp, mut conn) = TempDb::create();
        let sqlite = pbps_sqlite::dialect::Sqlite::default();
        for changes in rebuilding() {
            let error = now(enum_dependents_before_schedule(
                &sqlite,
                &mut conn,
                &changes,
                Some(&Schema::default()),
                &IdsFile::default(),
            ))
            .expect_err("SQLite cannot read what depends on an enum")
            .to_string();
            assert_eq!(error, SQLITE_DEPENDENTS);
        }
        for changes in rebuilding_nothing() {
            let found = now(enum_dependents_before_schedule(
                &sqlite,
                &mut conn,
                &changes,
                Some(&Schema::default()),
                &IdsFile::default(),
            ))
            .expect("no enum rebuild is nothing to refuse");
            assert!(found.is_empty());
        }
    }

    #[test]
    fn sqlite_refuses_only_a_retype_that_can_strand_rows() {
        let (_tmp, mut conn) = TempDb::create();
        let sqlite = pbps_sqlite::dialect::Sqlite::default();
        for changes in stranding() {
            let error = probe(&sqlite, &mut conn, &IdsFile::default(), &changes)
                .expect("the refusal is the probes' result")
                .expect("the rows are asked about")
                .expect_err("SQLite cannot count them")
                .to_string();
            assert_eq!(error, SQLITE_STRANDED);
        }
        for changes in stranding_nothing() {
            assert!(
                probe(&sqlite, &mut conn, &IdsFile::default(), &changes)
                    .expect("nothing to probe")
                    .is_none()
            );
        }
    }
}
