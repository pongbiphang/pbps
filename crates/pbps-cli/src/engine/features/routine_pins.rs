//! The routine reads behind a plan's routine pins (DEC-2798.37).
//!
//! A routine outside the managed set can still run inside an apply, so a plan
//! pins every one that a role short of a superuser could replace, and apply
//! compares them again (DEC-319.1). A routine that only a review admits, such as
//! one on the input path of a referenced type, is shown and pinned too, and
//! apply reads it again by its identifier (DEC-2181.2). [`crate::pins`] keeps
//! the order of these checks, the digests and the comparisons. This module holds
//! the reads it asks an engine for: the set a plan seals, the same set and the
//! selected routines that apply compares, and the roots on the input paths of a
//! plan's types. Type sealing and bootstrap's recheck use the root readers here
//! too. Every read runs when it is asked, and nothing is kept between two of
//! them.
//!
//! [`Postgres`] answers from its catalog. [`Mssql`] and [`Sqlite`] pin no
//! routine: each answers that there is no pin set, and refuses to read selected
//! routines in its own words. Neither has an input root: each answers none, and
//! refuses the opt-in or a type pin, again in its own words. SQLite's two
//! answers about the pin set also check the connection, so the two differ in
//! more than words and the module has no `Absent`.

use std::collections::BTreeSet;

use pbps_cli::resolver::server::PlanningDialect;
use pbps_db::{Conn, DbError};
use pbps_dialect::routines::{AfterUpdate, Read};
use pbps_model::{ChangeSet, TypeRoutine};

use super::Features;
use crate::engine::apply_session::sqlite::refuse_if;
use crate::engine::plan_session::sqlite::sqlite_conn;
use crate::pins::{Approved, Check};

/// Whether engine `E` pins routines. An engine that only answers that it pins
/// none, or refuses, does not.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) const fn is_present<E: Features>() -> bool {
    <E::RoutinePins as Feature<E>>::PRESENT
}

/// Reading the routines a plan pins, and the input roots it holds for review.
#[allow(async_fn_in_trait)]
pub(crate) trait Feature<E: crate::emission::Engine + PlanningDialect> {
    const PRESENT: bool;

    /// Reads the routines a plan pins against replacement (DEC-319.1), in a
    /// transaction of its own. `None` is the engine's statement that it pins no
    /// routine, which [`crate::pins::seal`] reads as "nothing to seal".
    ///
    /// Required: whether an engine's roles can replace a routine is a fact about
    /// it, and an answer from an engine that was never asked would seal a plan
    /// over routines nothing pinned.
    async fn pinned_routines(dialect: &E, conn: &mut Conn) -> Result<Option<Read>, DbError>;

    /// Reads the routines `roots` name, with their sources, where `at` says who
    /// owns the transaction the read runs in: the routines a plan's type input
    /// paths would run, to compare with what the plan pinned (DEC-2181.2).
    ///
    /// Required: an engine that pins no routine refuses by name. An empty read
    /// from one never asked would let a pin check pass over routines nothing
    /// read.
    async fn selected_rows(
        dialect: &E,
        conn: &mut Conn,
        at: Check<'_>,
        roots: &[i64],
    ) -> Result<(Read, Vec<TypeRoutine>), DbError>;

    /// Reads the routines a plan pins against replacement (DEC-319.1), where
    /// `at` says who owns the transaction the read runs in. `None` is the
    /// engine's statement that it pins no routine, which a caller reads as
    /// "nothing to check".
    ///
    /// Required, for the reason of [`Self::selected_rows`].
    async fn replaceable_rows(
        dialect: &E,
        conn: &mut Conn,
        at: Check<'_>,
    ) -> Result<Option<Read>, DbError>;

    /// Of `members`, each a pinned routine's OID with the package whose sealed
    /// manifest lists it, those a package drop of `changes` has removed
    /// (DEC-2448.11). Required, for the reason of [`Self::selected_rows`]: an
    /// engine that pins no routine answers that none is retired, so nothing is
    /// left out of a comparison.
    async fn retired_rows(
        dialect: &E,
        conn: &mut Conn,
        members: &[(i64, &str)],
        changes: &ChangeSet,
    ) -> Result<BTreeSet<i64>, DbError>;

    /// Once the database holds `package` at the `version` a plan updates it
    /// to, which routines are its members and which of `asked` still exist
    /// (DEC-2447.15). `None` before that, and for an engine that pins no
    /// routine, so nothing is left out of a comparison. Required, for the reason
    /// of [`Self::selected_rows`].
    async fn updated_rows(
        dialect: &E,
        conn: &mut Conn,
        package: &str,
        version: &str,
        asked: &[i64],
    ) -> Result<Option<AfterUpdate>, DbError>;

    /// Reads the potential path of every pinned type, including unchanged
    /// columns, as the roots of the routines a type's input would run. Required,
    /// for the reason of
    /// [`replay_type_pins`](super::type_pin_replay::Feature::replay_type_pins).
    async fn reviewed_input_roots(
        dialect: &E,
        conn: &mut Conn,
        approved: &Approved<'_>,
        at: Check<'_>,
    ) -> anyhow::Result<BTreeSet<i64>>;
}

/// Dispatches [`Feature::pinned_routines`] from a concrete `dialect` value.
pub(crate) async fn pinned_routines<E: Features>(
    dialect: &E,
    conn: &mut Conn,
) -> Result<Option<Read>, DbError> {
    E::RoutinePins::pinned_routines(dialect, conn).await
}

/// Dispatches [`Feature::selected_rows`] from a concrete `dialect` value.
pub(crate) async fn selected_rows<E: Features>(
    dialect: &E,
    conn: &mut Conn,
    at: Check<'_>,
    roots: &[i64],
) -> Result<(Read, Vec<TypeRoutine>), DbError> {
    E::RoutinePins::selected_rows(dialect, conn, at, roots).await
}

/// Dispatches [`Feature::replaceable_rows`] from a concrete `dialect` value.
pub(crate) async fn replaceable_rows<E: Features>(
    dialect: &E,
    conn: &mut Conn,
    at: Check<'_>,
) -> Result<Option<Read>, DbError> {
    E::RoutinePins::replaceable_rows(dialect, conn, at).await
}

/// Dispatches [`Feature::retired_rows`] from a concrete `dialect` value.
pub(crate) async fn retired_rows<E: Features>(
    dialect: &E,
    conn: &mut Conn,
    members: &[(i64, &str)],
    changes: &ChangeSet,
) -> Result<BTreeSet<i64>, DbError> {
    E::RoutinePins::retired_rows(dialect, conn, members, changes).await
}

/// Dispatches [`Feature::updated_rows`] from a concrete `dialect` value.
pub(crate) async fn updated_rows<E: Features>(
    dialect: &E,
    conn: &mut Conn,
    package: &str,
    version: &str,
    asked: &[i64],
) -> Result<Option<AfterUpdate>, DbError> {
    E::RoutinePins::updated_rows(dialect, conn, package, version, asked).await
}

/// Dispatches [`Feature::reviewed_input_roots`] from a concrete `dialect` value.
pub(crate) async fn reviewed_input_roots<E: Features>(
    dialect: &E,
    conn: &mut Conn,
    approved: &Approved<'_>,
    at: Check<'_>,
) -> anyhow::Result<BTreeSet<i64>> {
    E::RoutinePins::reviewed_input_roots(dialect, conn, approved, at).await
}

/// PostgreSQL pins the routines of its catalog.
pub(crate) struct Postgres;

impl Postgres {
    /// Reads the roots only a review admits on the input paths of `pins`, and
    /// refuses a path that is not eligible.
    pub(super) async fn type_input_routines(
        conn: &mut Conn,
        pins: &[pbps_model::TypePin],
        trusted: &BTreeSet<pbps_model::RoleName>,
        pin_routines: bool,
        inside: bool,
    ) -> anyhow::Result<BTreeSet<i64>> {
        let within = if inside {
            pbps_db::TransactionOwner::CallersTransaction
        } else {
            pbps_db::TransactionOwner::OwnTransaction
        };
        // Where each type is now: a placeholder names a type the plan itself
        // brings and is not read, and a type its package's move carried is
        // found under the name the move gave it (DEC-2447.12).
        let references = pbps_pg::type_refs::current_references(conn, within, pins).await?;
        let admission =
            pbps_dialect::routines::RoutineAdmission::new(trusted.iter().cloned(), pin_routines);
        Ok(pbps_pg::type_refs::input_routines(conn, within, &references, &admission).await?)
    }
}

impl Feature<pbps_pg::Postgres> for Postgres {
    const PRESENT: bool = true;

    /// Reads the routines from `pg_proc`, in a transaction of its own.
    async fn pinned_routines(
        _dialect: &pbps_pg::Postgres,
        conn: &mut Conn,
    ) -> Result<Option<Read>, DbError> {
        pbps_pg::pins::read(conn, pbps_db::TransactionOwner::OwnTransaction)
            .await
            .map(Some)
    }

    /// Reads the routines the roots name from `pg_proc`, with their sources.
    async fn selected_rows(
        _dialect: &pbps_pg::Postgres,
        conn: &mut Conn,
        at: Check<'_>,
        roots: &[i64],
    ) -> Result<(Read, Vec<TypeRoutine>), DbError> {
        pbps_pg::pins::selected(conn, at.within(), roots).await
    }

    /// Reads the routines from `pg_proc`, under the check's transaction owner.
    async fn replaceable_rows(
        _dialect: &pbps_pg::Postgres,
        conn: &mut Conn,
        at: Check<'_>,
    ) -> Result<Option<Read>, DbError> {
        pbps_pg::pins::read(conn, at.within()).await.map(Some)
    }

    /// Asks the catalog which members the plan's package drops have removed.
    async fn retired_rows(
        _dialect: &pbps_pg::Postgres,
        conn: &mut Conn,
        members: &[(i64, &str)],
        changes: &ChangeSet,
    ) -> Result<BTreeSet<i64>, DbError> {
        pbps_pg::type_refs::retired_routines(conn, members, changes).await
    }

    /// Asks the catalog what an update the plan runs has left of the package.
    async fn updated_rows(
        _dialect: &pbps_pg::Postgres,
        conn: &mut Conn,
        package: &str,
        version: &str,
        asked: &[i64],
    ) -> Result<Option<AfterUpdate>, DbError> {
        pbps_pg::type_refs::updated_routines(conn, package, version, asked).await
    }

    /// Reads the input roots of the plan's type pins, under the check's transaction owner.
    async fn reviewed_input_roots(
        _dialect: &pbps_pg::Postgres,
        conn: &mut Conn,
        approved: &Approved<'_>,
        at: Check<'_>,
    ) -> anyhow::Result<BTreeSet<i64>> {
        let pins = pbps_pg::type_refs::standing(
            conn,
            &approved.plan.type_pins,
            &approved.plan.changes,
            &approved.plan.extension_drops,
        )
        .await?;
        Self::type_input_routines(
            conn,
            &pins,
            &approved.project.config.trusted_roles,
            approved.plan.pin_type_routines,
            matches!(at.within(), pbps_db::TransactionOwner::CallersTransaction),
        )
        .await
    }
}

/// SQL Server pins no routine (DEC-319.1).
pub(crate) struct Mssql;

/// Its `trusted_roles` sibling is in `type_prerequisites`.
const PIN_ROUTINES_REFUSAL: &str = "pin_type_routines is supported only on PostgreSQL";

impl Mssql {
    /// Answers no root when there is no type pin and no opt-in, and refuses otherwise.
    pub(super) fn type_input_routines(
        pins: &[pbps_model::TypePin],
        pin_routines: bool,
    ) -> anyhow::Result<BTreeSet<i64>> {
        if !pin_routines && pins.is_empty() {
            Ok(BTreeSet::new())
        } else {
            anyhow::bail!("{PIN_ROUTINES_REFUSAL}")
        }
    }
}

impl Feature<pbps_mssql::Mssql> for Mssql {
    const PRESENT: bool = false;

    /// Answers that no routine is pinned.
    async fn pinned_routines(
        _dialect: &pbps_mssql::Mssql,
        _conn: &mut Conn,
    ) -> Result<Option<Read>, DbError> {
        Ok(None)
    }

    /// Refuses: no plan of SQL Server's own holds routines to read back.
    async fn selected_rows(
        _dialect: &pbps_mssql::Mssql,
        _conn: &mut Conn,
        _at: Check<'_>,
        _roots: &[i64],
    ) -> Result<(Read, Vec<TypeRoutine>), DbError> {
        Err(DbError::Refused(
            "SQL Server pins no routine, so there is none to read for a plan's type input paths"
                .to_owned(),
        ))
    }

    /// Answers that no routine is pinned.
    async fn replaceable_rows(
        _dialect: &pbps_mssql::Mssql,
        _conn: &mut Conn,
        _at: Check<'_>,
    ) -> Result<Option<Read>, DbError> {
        Ok(None)
    }

    /// Answers that no package is updated.
    async fn updated_rows(
        _dialect: &pbps_mssql::Mssql,
        _conn: &mut Conn,
        _package: &str,
        _version: &str,
        _asked: &[i64],
    ) -> Result<Option<AfterUpdate>, DbError> {
        Ok(None)
    }

    /// Answers that nothing is retired.
    async fn retired_rows(
        _dialect: &pbps_mssql::Mssql,
        _conn: &mut Conn,
        _members: &[(i64, &str)],
        _changes: &ChangeSet,
    ) -> Result<BTreeSet<i64>, DbError> {
        Ok(BTreeSet::new())
    }

    /// Answers no root, or refuses a plan that opts in or holds a type pin.
    async fn reviewed_input_roots(
        _dialect: &pbps_mssql::Mssql,
        _conn: &mut Conn,
        approved: &Approved<'_>,
        _at: Check<'_>,
    ) -> anyhow::Result<BTreeSet<i64>> {
        Self::type_input_routines(&approved.plan.type_pins, approved.plan.pin_type_routines)
    }
}

/// SQLite has no stored routines.
pub(crate) struct Sqlite;

impl Feature<pbps_sqlite::dialect::Sqlite> for Sqlite {
    const PRESENT: bool = false;

    /// Answers that no routine is pinned, once the connection is SQLite's.
    async fn pinned_routines(
        _dialect: &pbps_sqlite::dialect::Sqlite,
        conn: &mut Conn,
    ) -> Result<Option<Read>, DbError> {
        let _ = sqlite_conn(conn)?;
        Ok(None)
    }

    /// Refuses: the signature has no "no routines" value, only a refusal.
    async fn selected_rows(
        _dialect: &pbps_sqlite::dialect::Sqlite,
        _conn: &mut Conn,
        _at: Check<'_>,
        _roots: &[i64],
    ) -> Result<(Read, Vec<TypeRoutine>), DbError> {
        Err(DbError::Refused(
            "SQLite has no stored routines and pins none, so there is none to read for a plan's \
             type input paths"
                .to_owned(),
        ))
    }

    /// Answers that no routine is pinned, once the connection is SQLite's.
    async fn replaceable_rows(
        _dialect: &pbps_sqlite::dialect::Sqlite,
        conn: &mut Conn,
        _at: Check<'_>,
    ) -> Result<Option<Read>, DbError> {
        let _ = sqlite_conn(conn)?;
        Ok(None)
    }

    /// Answers that no package is updated, once the connection is SQLite's.
    async fn updated_rows(
        _dialect: &pbps_sqlite::dialect::Sqlite,
        conn: &mut Conn,
        _package: &str,
        _version: &str,
        _asked: &[i64],
    ) -> Result<Option<AfterUpdate>, DbError> {
        let _ = sqlite_conn(conn)?;
        Ok(None)
    }

    /// Answers that nothing is retired, once the connection is SQLite's.
    async fn retired_rows(
        _dialect: &pbps_sqlite::dialect::Sqlite,
        conn: &mut Conn,
        _members: &[(i64, &str)],
        _changes: &ChangeSet,
    ) -> Result<BTreeSet<i64>, DbError> {
        let _ = sqlite_conn(conn)?;
        Ok(BTreeSet::new())
    }

    /// Refuses a plan that opts in or holds a type pin, and otherwise answers no root.
    async fn reviewed_input_roots(
        _dialect: &pbps_sqlite::dialect::Sqlite,
        _conn: &mut Conn,
        approved: &Approved<'_>,
        _at: Check<'_>,
    ) -> anyhow::Result<BTreeSet<i64>> {
        refuse_if(
            approved.plan.pin_type_routines || !approved.plan.type_pins.is_empty(),
            "SQLite has no type input routines to review",
        )?;
        Ok(BTreeSet::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::plan_session::sqlite::test_support::{TempDb, now};
    use crate::pins::Managed;
    use pbps_config::DialectName;
    use pbps_db::Driver;
    use pbps_dialect::Dialect as _;
    use pbps_model::{
        IdsFile, PlanBaseline, PlanOrigin, ProviderKind, ProviderPin, RoleName, RoutinePins,
        SavedPlan, TypePin,
    };

    const MSSQL_SELECTED: &str =
        "SQL Server pins no routine, so there is none to read for a plan's type input paths";
    const MSSQL_PIN: &str = "pin_type_routines is supported only on PostgreSQL";
    const SQLITE_SELECTED: &str = "SQLite has no stored routines and pins none, so there is none to read for a plan's type input paths";
    const SQLITE_ROOTS: &str = "SQLite has no type input routines to review";

    /// What a connection that is not PostgreSQL says to a read that opens its
    /// own transaction, and to one that queries in the caller's.
    const FOREIGN_BEGIN: &str = "opening a SQLite transaction";
    const FOREIGN_QUERY: &str = "returning rows is not available on a SQLite connection";

    /// A check under each transaction owner, the caller's second.
    const CHECKS: [Check<'static>; 2] = [
        Check::BeforeProbes,
        Check::BeforeStatements { executed: &[] },
    ];

    /// [`CHECKS`], each with what a read under its owner meets on SQLite.
    fn checks_and_failures() -> impl Iterator<Item = (Check<'static>, &'static str)> {
        CHECKS.into_iter().zip([FOREIGN_BEGIN, FOREIGN_QUERY])
    }

    const fn present_of<E: Features>(_: &E) -> bool {
        is_present::<E>()
    }

    fn mood_pin() -> TypePin {
        TypePin {
            schema: "app".into(),
            name: "mood".into(),
            oid: 1,
            kind: "enum".into(),
            digest: "ab".repeat(32),
            provider: None,
        }
    }

    fn class_pin() -> ProviderPin {
        ProviderPin {
            kind: ProviderKind::Class,
            schema: "ext".into(),
            name: "citext_ops".into(),
            method: "btree".into(),
            oid: 1,
            digest: "ab".repeat(32),
            planned: false,
            provider: None,
        }
    }

    fn saved(dialect: &str) -> SavedPlan {
        SavedPlan::new(
            PlanOrigin::Database,
            dialect,
            "2026-01-01T00:00:00Z",
            PlanBaseline {
                description: "test.db".into(),
                checksum: "0".repeat(64),
                database_collation: None,
                time_zone: None,
            },
            ChangeSet::default(),
            IdsFile::default(),
        )
    }

    /// A project whose `pbps.yml` agrees with `plan` about routines and roles.
    fn project_of(plan: &SavedPlan) -> pbps_config::Project {
        let yaml = format!("dialect: {}\n", plan.dialect);
        let mut config =
            pbps_config::Config::parse(&yaml, std::path::Path::new("pbps.yml")).expect("config");
        config.pin_type_routines = plan.pin_type_routines;
        config.trusted_roles.clone_from(&plan.trusted_roles);
        pbps_config::Project {
            root: std::path::PathBuf::from("."),
            config,
        }
    }

    fn approved<T>(plan: &SavedPlan, run: impl FnOnce(&Approved<'_>) -> T) -> T {
        let project = project_of(plan);
        let target = crate::db::target_from_connection("unused.db", Driver::Sqlite);
        let managed = Managed {
            modules: BTreeSet::new(),
            references: BTreeSet::new(),
            declared_types: BTreeSet::new(),
        };
        run(&Approved {
            project: &project,
            target: &target,
            plan,
            managed: &managed,
        })
    }

    fn roots<E: Features>(
        dialect: &E,
        conn: &mut Conn,
        plan: &SavedPlan,
        at: Check<'_>,
    ) -> anyhow::Result<BTreeSet<i64>> {
        approved(plan, |approved| {
            now(reviewed_input_roots(dialect, conn, approved, at))
        })
    }

    fn refusal<T>(result: anyhow::Result<T>) -> String {
        match result {
            Ok(_) => panic!("the read must refuse"),
            Err(error) => error.to_string(),
        }
    }

    /// The pin set, the replaceable set under each owner, and the selected
    /// read's refusal, for an engine that pins no routine.
    fn assert_pins_no_routine<E: Features>(dialect: &E, selected: &str) {
        let (_tmp, mut conn) = TempDb::create();
        let pinned = now(pinned_routines(dialect, &mut conn)).expect("no pin set");
        assert!(pinned.is_none());
        for at in CHECKS {
            let read = now(replaceable_rows(dialect, &mut conn, at)).expect("no pin set");
            assert!(read.is_none());
            // Negative: a read of named routines is never answered as empty.
            for roots in [&[][..], &[1]] {
                match now(selected_rows(dialect, &mut conn, at, roots)) {
                    Err(DbError::Refused(why)) => assert_eq!(why, selected),
                    other => panic!("the selected read must refuse: {other:?}"),
                }
            }
        }
    }

    /// No root while there is neither the opt-in nor a type pin, and `expected`
    /// with either.
    fn assert_roots_empty_or_refused<E: Features>(dialect: &E, expected: &str) {
        let (_tmp, mut conn) = TempDb::create();
        for at in CHECKS {
            let mut plan = saved(dialect.name());
            // Negative: neither another kind of pin nor a trusted role asks for
            // a root.
            plan.provider_pins = vec![class_pin()];
            plan.trusted_roles = [RoleName::new("reporting")].into();
            let none = roots(dialect, &mut conn, &plan, at).expect("nothing to read");
            assert!(none.is_empty());
            for (opted, pinned) in [(true, false), (false, true), (true, true)] {
                let mut plan = saved(dialect.name());
                plan.pin_type_routines = opted;
                plan.type_pins = pinned.then(mood_pin).into_iter().collect();
                assert_eq!(refusal(roots(dialect, &mut conn, &plan, at)), expected);
            }
        }
    }

    #[test]
    fn only_postgres_pins_routines() {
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
    fn postgres_reads_the_pin_set_in_a_transaction_of_its_own() {
        let (_tmp, mut conn) = TempDb::create();
        let postgres = pbps_pg::Postgres::new();
        // The connection holds no PostgreSQL catalog: the read may not answer,
        // and never that nothing is pinned.
        let failed = now(pinned_routines(&postgres, &mut conn))
            .expect_err("nothing was read")
            .to_string();
        assert!(failed.contains(FOREIGN_BEGIN), "{failed}");
    }

    #[test]
    fn postgres_reads_the_replaceable_set_under_the_checks_owner() {
        let postgres = pbps_pg::Postgres::new();
        for (at, expected) in checks_and_failures() {
            // A failed read in the caller's transaction leaves its savepoint, so
            // each has a connection of its own.
            let (_tmp, mut conn) = TempDb::create();
            let failed = now(replaceable_rows(&postgres, &mut conn, at))
                .expect_err("nothing was read")
                .to_string();
            assert!(failed.contains(expected), "{failed}");
        }
    }

    /// What an update has left is read from the target: an engine that pins no
    /// routine says there is nothing to release, and a failed read is never
    /// that answer.
    #[test]
    fn a_failed_read_of_what_an_update_left_is_not_an_answer() {
        let (_tmp, mut conn) = TempDb::create();
        let postgres = pbps_pg::Postgres::new();
        let failed = now(updated_rows(&postgres, &mut conn, "hstore", "1.8", &[1]))
            .expect_err("nothing was read")
            .to_string();
        assert!(failed.contains("SQLite"), "{failed}");
        let (_tmp, mut conn) = TempDb::create();
        for read in [
            now(updated_rows(
                &pbps_mssql::Mssql,
                &mut conn,
                "hstore",
                "1.8",
                &[1],
            )),
            now(updated_rows(
                &pbps_sqlite::dialect::Sqlite::default(),
                &mut conn,
                "hstore",
                "1.8",
                &[1],
            )),
        ] {
            assert!(read.expect("no pin set").is_none());
        }
    }

    #[test]
    fn postgres_reads_the_selected_routines_under_the_checks_owner() {
        let postgres = pbps_pg::Postgres::new();
        for (at, expected) in checks_and_failures() {
            // Even no root is read from the target.
            for roots in [&[][..], &[1]] {
                let (_tmp, mut conn) = TempDb::create();
                let failed = now(selected_rows(&postgres, &mut conn, at, roots))
                    .expect_err("nothing was read")
                    .to_string();
                assert!(failed.contains(expected), "{failed}");
            }
        }
    }

    #[test]
    fn postgres_reads_the_input_roots_of_a_type_pin_under_the_given_owner() {
        let postgres = pbps_pg::Postgres::new();
        let mut plan = saved(postgres.name());
        plan.type_pins = vec![mood_pin()];
        let unread = |why: &str| format!("the type `app.mood` could not be read ({why}");
        let unqueried = format!("a query {FOREIGN_QUERY}");
        for (at, why) in CHECKS.into_iter().zip([FOREIGN_BEGIN, &unqueried]) {
            let (_tmp, mut conn) = TempDb::create();
            let failed = refusal(roots(&postgres, &mut conn, &plan, at));
            assert!(failed.contains(&unread(why)), "{failed}");
        }
        // The reader that sealing and the recheck share, under either owner.
        for (inside, why) in [(false, FOREIGN_BEGIN), (true, &unqueried)] {
            let (_tmp, mut conn) = TempDb::create();
            let failed = refusal(now(Postgres::type_input_routines(
                &mut conn,
                &plan.type_pins,
                &BTreeSet::new(),
                false,
                inside,
            )));
            assert!(failed.contains(&unread(why)), "{failed}");
        }
    }

    #[test]
    fn sql_server_pins_no_routine_and_refuses_to_read_selected_ones() {
        assert_pins_no_routine(&pbps_mssql::Mssql, MSSQL_SELECTED);
    }

    #[test]
    fn sql_server_has_no_input_root_and_refuses_the_opt_in_and_a_type_pin() {
        assert_eq!(PIN_ROUTINES_REFUSAL, MSSQL_PIN);
        assert_roots_empty_or_refused(&pbps_mssql::Mssql, MSSQL_PIN);
    }

    #[test]
    fn sqlite_pins_no_routine_and_refuses_to_read_selected_ones() {
        assert_pins_no_routine(&pbps_sqlite::dialect::Sqlite::default(), SQLITE_SELECTED);
    }

    #[test]
    fn sqlite_has_no_input_root_and_refuses_the_opt_in_and_a_type_pin() {
        assert_roots_empty_or_refused(&pbps_sqlite::dialect::Sqlite::default(), SQLITE_ROOTS);
    }

    #[test]
    fn the_pin_seal_and_the_pin_check_ask_the_feature() {
        fn check<E: crate::engine::ApplySession>(
            dialect: &E,
            plan: &SavedPlan,
        ) -> anyhow::Result<()> {
            let (_tmp, mut conn) = TempDb::create();
            approved(plan, |approved| {
                now(crate::pins::check_with_session(
                    dialect,
                    &mut conn,
                    approved,
                    Check::BeforeProbes,
                ))
            })
        }
        fn seal<E: crate::engine::PlanSession>(dialect: &E) -> anyhow::Result<Option<RoutinePins>> {
            let (_tmp, mut conn) = TempDb::create();
            let plan = saved(dialect.name());
            let target = crate::db::target_from_connection("unused.db", Driver::Sqlite);
            now(crate::pins::seal(
                dialect,
                &mut conn,
                &project_of(&plan),
                &target,
                &BTreeSet::new(),
            ))
        }

        let sqlite = pbps_sqlite::dialect::Sqlite::default();
        // The seal reads the pin set.
        let failed = refusal(seal(&pbps_pg::Postgres::new()));
        assert!(
            failed.contains("could not read the routines this plan pins"),
            "{failed}"
        );
        assert!(seal(&sqlite).expect("no pin set").is_none());
        // The check reads the input roots.
        let mut plan = saved(sqlite.name());
        plan.pin_type_routines = true;
        assert_eq!(refusal(check(&sqlite, &plan)), SQLITE_ROOTS);
        let mut plan = saved(pbps_mssql::Mssql.name());
        plan.pin_type_routines = true;
        assert_eq!(refusal(check(&pbps_mssql::Mssql, &plan)), MSSQL_PIN);
        // The check reads the selected routines of a plan that pinned them.
        let mut plan = saved(pbps_mssql::Mssql.name());
        plan.type_routine_pins = Some(RoutinePins {
            key_id: "k".into(),
            server_version: Default::default(),
            routines: Default::default(),
        });
        let refused = refusal(check(&pbps_mssql::Mssql, &plan));
        assert!(refused.contains(MSSQL_SELECTED), "{refused}");
        // Negative: with no pin to compare, the check ends without a refusal.
        check(&sqlite, &saved(sqlite.name())).expect("nothing is pinned");
    }
}
