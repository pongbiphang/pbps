//! Comparing a target with the external prerequisites a plan was sealed
//! against, before more of it runs on them (DEC-2798.36).
//!
//! A plan relies on types it does not manage, on operator classes and operators
//! a package provides, and on the `trusted_roles` it was made under. The target
//! can change between the seal and the run. Apply's check of an approved plan
//! holds the plan's `trusted_roles` to the project's and its pins to the
//! recorded requirements, and then replays the pins against the target.
//! Bootstrap has no saved plan, so it rechecks the pins it has just sealed:
//! before its transaction begins, when it opens, before every statement and
//! before it records. Every read runs again, under the transaction owner it is
//! given, and nothing is kept between two of them. The positions that call these
//! stay where they are. Sealing the pins is
//! [`type_prerequisites`](super::type_prerequisites)'s.
//!
//! [`Postgres`] answers both from its catalog. [`Mssql`] and [`Sqlite`] have no
//! such prerequisite: each passes a plan and a seal that hold nothing, and
//! refuses a held pin in its own words. Their replays refuse `trusted_roles`
//! too. At the recheck SQL Server passes the roles that SQLite refuses, so the
//! two differ in more than words and the module has no `Absent`.

use std::collections::BTreeSet;

use pbps_cli::resolver::server::PlanningDialect;
use pbps_db::Conn;
use pbps_model::{ChangeSet, RoleName, SavedPlan};

use super::{Features, routine_pins};
use crate::engine::Prerequisites;
use crate::engine::apply_session::sqlite::refuse_if;
use crate::pins::{Approved, Check};

/// Whether engine `E` replays type prerequisites. An engine that only refuses
/// them, or passes what it was given, does not.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) const fn is_present<E: Features>() -> bool {
    <E::TypePinReplay as Feature<E>>::PRESENT
}

/// Comparing a target with the type prerequisites a saved plan or a bootstrap
/// holds.
#[allow(async_fn_in_trait)]
pub(crate) trait Feature<E: crate::emission::Engine + PlanningDialect> {
    const PRESENT: bool;

    /// Refuses changed type prerequisites before replay proceeds; neutral code
    /// has already refused a changed `trusted_roles` and a type without a pin.
    /// `within` says who owns the transaction the reads run in.
    ///
    /// Required: an engine that was never asked must not read as one whose plan
    /// carries no type prerequisite.
    async fn replay_type_pins(
        dialect: &E,
        conn: &mut Conn,
        plan: &SavedPlan,
        trusted: &BTreeSet<RoleName>,
        within: pbps_db::TransactionOwner,
    ) -> anyhow::Result<()>;

    /// Reads the prerequisites again and refuses what changed since `expected`
    /// was sealed: before the transaction begins, when it opens, before every
    /// statement and before the recording. `within` says who owns the
    /// transaction the reads run in.
    ///
    /// Required: whether an engine has type prerequisites at all is a fact about
    /// it, and an engine that was never asked must not read as one whose
    /// prerequisites cannot have changed.
    async fn recheck_prerequisites(
        dialect: &E,
        conn: &mut Conn,
        expected: &Prerequisites,
        changes: &ChangeSet,
        trusted: &BTreeSet<RoleName>,
        within: pbps_db::TransactionOwner,
    ) -> anyhow::Result<()>;
}

/// Holds a saved plan's type prerequisites to the project and the target, in
/// three steps and in this order: refuses `trusted_roles` that differ from the
/// project's, then a recorded external type the plan holds no pin for, and only
/// then asks the engine to replay the pins ([`Feature::replay_type_pins`]). The
/// first two steps are the same for every engine, so no engine answers this.
pub(crate) async fn external_catalog<E: Features>(
    dialect: &E,
    conn: &mut Conn,
    approved: &Approved<'_>,
    at: Check<'_>,
) -> anyhow::Result<()> {
    let plan = approved.plan;
    let trusted = &approved.project.config.trusted_roles;
    if &plan.trusted_roles != trusted {
        anyhow::bail!("trusted_roles changed since planning; plan again against the database");
    }
    require_type_pins(&plan.type_pins, &approved.managed.references)?;
    replay_type_pins(dialect, conn, plan, trusted, at.within()).await
}

/// Dispatches [`Feature::replay_type_pins`] from a concrete `dialect` value.
async fn replay_type_pins<E: Features>(
    dialect: &E,
    conn: &mut Conn,
    plan: &SavedPlan,
    trusted: &BTreeSet<RoleName>,
    within: pbps_db::TransactionOwner,
) -> anyhow::Result<()> {
    E::TypePinReplay::replay_type_pins(dialect, conn, plan, trusted, within).await
}

/// Dispatches [`Feature::recheck_prerequisites`] from a concrete `dialect` value.
pub(crate) async fn recheck_prerequisites<E: Features>(
    dialect: &E,
    conn: &mut Conn,
    expected: &Prerequisites,
    changes: &ChangeSet,
    trusted: &BTreeSet<RoleName>,
    within: pbps_db::TransactionOwner,
) -> anyhow::Result<()> {
    E::TypePinReplay::recheck_prerequisites(dialect, conn, expected, changes, trusted, within).await
}

/// Requirements already classified as external cannot borrow a lifecycle name.
fn require_type_pins(
    pins: &[pbps_model::TypePin],
    required: &BTreeSet<pbps_model::TypeRef>,
) -> anyhow::Result<()> {
    for reference in required {
        if !pins
            .iter()
            .any(|pin| pin.schema == reference.schema() && pin.name == reference.name())
        {
            anyhow::bail!(
                "plan has no type pin for `{reference}`; plan again against the database",
                reference = reference.shown(),
            );
        }
    }
    Ok(())
}

/// PostgreSQL compares the types and providers a plan relies on with its
/// catalog.
pub(crate) struct Postgres;

impl Feature<pbps_pg::Postgres> for Postgres {
    const PRESENT: bool = true;

    /// Holds the trusted roles to the target, then the plan's type and provider pins.
    async fn replay_type_pins(
        _dialect: &pbps_pg::Postgres,
        conn: &mut Conn,
        plan: &SavedPlan,
        trusted: &BTreeSet<RoleName>,
        within: pbps_db::TransactionOwner,
    ) -> anyhow::Result<()> {
        pbps_pg::type_refs::trusted_roles(conn, trusted).await?;
        pbps_pg::type_refs::check(
            conn,
            within,
            &plan.type_pins,
            &plan.declared_type_pins,
            &plan.changes,
            &plan.extension_drops,
        )
        .await?;
        pbps_pg::class_pins::check(conn, within, &plan.provider_pins, &plan.changes).await?;
        Ok(())
    }

    /// Compares the type and provider pins again, then holds each input path eligible.
    async fn recheck_prerequisites(
        _dialect: &pbps_pg::Postgres,
        conn: &mut Conn,
        expected: &Prerequisites,
        changes: &ChangeSet,
        trusted: &BTreeSet<RoleName>,
        within: pbps_db::TransactionOwner,
    ) -> anyhow::Result<()> {
        // Only bootstrap rechecks prerequisites, and it drops no package.
        pbps_pg::type_refs::check(conn, within, &expected.types, &[], changes, &[]).await?;
        pbps_pg::class_pins::check(conn, within, &expected.providers, changes).await?;
        routine_pins::Postgres::type_input_routines(
            conn,
            &expected.types,
            trusted,
            false,
            matches!(within, pbps_db::TransactionOwner::CallersTransaction),
        )
        .await?;
        Ok(())
    }
}

/// SQL Server has no type prerequisite, and refuses one in its own words.
pub(crate) struct Mssql;

impl Feature<pbps_mssql::Mssql> for Mssql {
    const PRESENT: bool = false;

    /// Refuses a plan with a type pin, a provider pin or a trusted role.
    async fn replay_type_pins(
        _dialect: &pbps_mssql::Mssql,
        _conn: &mut Conn,
        plan: &SavedPlan,
        trusted: &BTreeSet<RoleName>,
        _within: pbps_db::TransactionOwner,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            plan.type_pins.is_empty() && plan.provider_pins.is_empty() && trusted.is_empty(),
            "this SQL Server plan carries PostgreSQL type prerequisites"
        );
        Ok(())
    }

    /// Refuses a sealed type or provider pin, and passes any trusted role.
    async fn recheck_prerequisites(
        _dialect: &pbps_mssql::Mssql,
        _conn: &mut Conn,
        expected: &Prerequisites,
        _changes: &ChangeSet,
        _trusted: &BTreeSet<RoleName>,
        _within: pbps_db::TransactionOwner,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            expected.types.is_empty() && expected.providers.is_empty(),
            "SQL Server does not support type references"
        );
        Ok(())
    }
}

/// SQLite has no type prerequisite and no trusted role.
pub(crate) struct Sqlite;

impl Feature<pbps_sqlite::dialect::Sqlite> for Sqlite {
    const PRESENT: bool = false;

    /// Refuses a plan with a type pin, a provider pin or a trusted role.
    async fn replay_type_pins(
        _dialect: &pbps_sqlite::dialect::Sqlite,
        _conn: &mut Conn,
        plan: &SavedPlan,
        trusted: &BTreeSet<RoleName>,
        _within: pbps_db::TransactionOwner,
    ) -> anyhow::Result<()> {
        refuse_if(
            !plan.type_pins.is_empty() || !plan.provider_pins.is_empty() || !trusted.is_empty(),
            "this SQLite plan carries PostgreSQL type prerequisites",
        )
    }

    /// Refuses a sealed type or provider pin, or a trusted role.
    async fn recheck_prerequisites(
        _dialect: &pbps_sqlite::dialect::Sqlite,
        _conn: &mut Conn,
        expected: &Prerequisites,
        _changes: &ChangeSet,
        trusted: &BTreeSet<RoleName>,
        _within: pbps_db::TransactionOwner,
    ) -> anyhow::Result<()> {
        refuse_if(
            !expected.types.is_empty() || !expected.providers.is_empty() || !trusted.is_empty(),
            "SQLite does not support type, provider or trusted-role prerequisites",
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::plan_session::sqlite::test_support::{TempDb, now};
    use crate::pins::Managed;
    use pbps_config::DialectName;
    use pbps_db::{Driver, TransactionOwner};
    use pbps_dialect::Dialect as _;
    use pbps_model::{
        Change, IdsFile, PlanBaseline, PlanOrigin, PlannedChange, ProviderKind, ProviderPin,
        TableChange, TableName, TypePin, TypeRef, Uid, UidKind,
    };

    const TRUSTED_CHANGED: &str =
        "trusted_roles changed since planning; plan again against the database";
    const NO_PIN: &str = "plan has no type pin for `app.mood`; plan again against the database";
    const MSSQL_REPLAY: &str = "this SQL Server plan carries PostgreSQL type prerequisites";
    const MSSQL_RECHECK: &str = "SQL Server does not support type references";
    const SQLITE_REPLAY: &str = "this SQLite plan carries PostgreSQL type prerequisites";
    const SQLITE_RECHECK: &str =
        "SQLite does not support type, provider or trusted-role prerequisites";

    /// What a connection that is not PostgreSQL says to a read that opens its
    /// own transaction, and to one that queries in the caller's.
    const FOREIGN_BEGIN: &str = "opening a SQLite transaction";
    const FOREIGN_QUERY: &str = "returning rows is not available on a SQLite connection";
    /// What PostgreSQL's comparison of the provider pins says of a held class
    /// it cannot read: the class is not found as it was sealed.
    const CLASS_CHANGED: &str = "the operator class `ext.citext_ops` changed since planning";

    const OWNERS: [TransactionOwner; 2] = [
        TransactionOwner::OwnTransaction,
        TransactionOwner::CallersTransaction,
    ];

    const fn present_of<E: Features>(_: &E) -> bool {
        is_present::<E>()
    }

    fn nobody() -> BTreeSet<RoleName> {
        BTreeSet::new()
    }

    fn somebody() -> BTreeSet<RoleName> {
        [RoleName::new("reporting")].into()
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

    /// What a bootstrap seal or a saved plan can hold: a type pin, a provider
    /// pin and a trusted role, each present or not.
    struct Held {
        pins: Prerequisites,
        trusted: BTreeSet<RoleName>,
    }

    fn held(types: bool, providers: bool, trusted: bool) -> Held {
        Held {
            pins: Prerequisites {
                types: types.then(mood_pin).into_iter().collect(),
                providers: providers.then(class_pin).into_iter().collect(),
            },
            trusted: if trusted { somebody() } else { nobody() },
        }
    }

    fn saved(dialect: &str, held: &Held) -> SavedPlan {
        let mut plan = SavedPlan::new(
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
        );
        plan.type_pins.clone_from(&held.pins.types);
        plan.provider_pins.clone_from(&held.pins.providers);
        plan.trusted_roles.clone_from(&held.trusted);
        plan
    }

    fn replay<E: Features>(
        dialect: &E,
        conn: &mut Conn,
        held: &Held,
        within: TransactionOwner,
    ) -> anyhow::Result<()> {
        let plan = saved(dialect.name(), held);
        now(replay_type_pins(
            dialect,
            conn,
            &plan,
            &held.trusted,
            within,
        ))
    }

    fn recheck<E: Features>(
        dialect: &E,
        conn: &mut Conn,
        held: &Held,
        within: TransactionOwner,
    ) -> anyhow::Result<()> {
        now(recheck_prerequisites(
            dialect,
            conn,
            &held.pins,
            &ChangeSet::default(),
            &held.trusted,
            within,
        ))
    }

    /// A plan that creates a table with a column of the external `app.mood`.
    fn creating_a_column_of_mood() -> ChangeSet {
        let mut table = pbps_model::Table::default();
        let column = pbps_model::Column::new("app.mood".parse().expect("type name"));
        table.columns.insert("m".into(), column);
        let create = Change::Table(TableChange::CreateTable {
            uid: Uid::derived(UidKind::Table, "app.t", 0),
            name: TableName::new("app", "t"),
            table: Box::new(table),
            beside_default: None,
            moves_at_most: None,
        });
        ChangeSet {
            changes: vec![PlannedChange::new(create)],
        }
    }

    /// Runs `run` for a project whose `pbps.yml` trusts the roles of `project`,
    /// over `plan`, where the recorded scope requires a pin for each of
    /// `required`.
    fn approved<T>(
        project: &BTreeSet<RoleName>,
        plan: &SavedPlan,
        required: &[&str],
        run: impl FnOnce(&Approved<'_>) -> T,
    ) -> T {
        let yaml = format!("dialect: {}\n", plan.dialect);
        let mut config =
            pbps_config::Config::parse(&yaml, std::path::Path::new("pbps.yml")).expect("config");
        config.trusted_roles.clone_from(project);
        let project = pbps_config::Project {
            root: std::path::PathBuf::from("."),
            config,
        };
        let target = crate::db::target_from_connection("unused.db", Driver::Sqlite);
        let managed = Managed {
            modules: BTreeSet::new(),
            references: required
                .iter()
                .map(|name| name.parse::<TypeRef>().expect("type name"))
                .collect(),
            declared_types: BTreeSet::new(),
        };
        run(&Approved {
            project: &project,
            target: &target,
            plan,
            managed: &managed,
        })
    }

    fn refusal(result: anyhow::Result<()>) -> String {
        match result {
            Ok(()) => panic!("the replay must refuse"),
            Err(error) => error.to_string(),
        }
    }

    #[test]
    fn only_postgres_replays_type_prerequisites() {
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
    fn every_external_identity_requires_its_own_pin() {
        let required = ["app.mood".parse().unwrap()].into();
        assert!(require_type_pins(&[], &required).is_err());
        let pin = pbps_model::TypePin {
            schema: "app".into(),
            name: "mood".into(),
            oid: 1,
            kind: "enum".into(),
            digest: "ab".repeat(32),
            provider: None,
        };
        require_type_pins(std::slice::from_ref(&pin), &required).unwrap();
        let other = pbps_model::TypePin {
            name: "other".into(),
            ..pin
        };
        assert!(require_type_pins(&[other], &required).is_err());
        require_type_pins(&[], &BTreeSet::new()).unwrap();
    }

    #[test]
    fn changed_trusted_roles_are_refused_before_a_missing_pin_and_both_before_the_engine() {
        fn check<E: Features>(dialect: &E, engines: &str) {
            let (_tmp, mut conn) = TempDb::create();
            let mut replayed = |project: &BTreeSet<RoleName>, held: &Held, required: &[&str]| {
                let plan = saved(dialect.name(), held);
                approved(project, &plan, required, |approved| {
                    now(external_catalog(
                        dialect,
                        &mut conn,
                        approved,
                        Check::BeforeProbes,
                    ))
                })
            };
            // All three would refuse: the roles differ, no pin covers the
            // requirement, and the plan holds what only PostgreSQL has.
            for (project, planned) in [(somebody(), false), (nobody(), true)] {
                let refused = refusal(replayed(
                    &project,
                    &held(false, true, planned),
                    &["app.mood"],
                ));
                assert_eq!(refused, TRUSTED_CHANGED);
            }
            // The roles agree.
            let refused = refusal(replayed(
                &somebody(),
                &held(false, true, true),
                &["app.mood"],
            ));
            assert_eq!(refused, NO_PIN);
            // So does the pin: the engine's answer is what is left.
            let refused = refusal(replayed(
                &somebody(),
                &held(true, false, true),
                &["app.mood"],
            ));
            assert!(refused.contains(engines), "{refused}");
        }

        check(&pbps_mssql::Mssql, MSSQL_REPLAY);
        check(&pbps_sqlite::dialect::Sqlite::default(), SQLITE_REPLAY);
        // PostgreSQL's answer reads the target, which this connection is not.
        check(&pbps_pg::Postgres::new(), FOREIGN_QUERY);

        // Negative: a plan that holds and requires nothing passes both guards
        // and an engine with nothing to read.
        let (_tmp, mut conn) = TempDb::create();
        let sqlite = pbps_sqlite::dialect::Sqlite::default();
        let plan = saved(sqlite.name(), &held(false, false, false));
        approved(&nobody(), &plan, &[], |approved| {
            now(external_catalog(
                &sqlite,
                &mut conn,
                approved,
                Check::BeforeProbes,
            ))
        })
        .expect("nothing to replay");
    }

    #[test]
    fn postgres_replays_against_the_target_and_never_from_the_plan_alone() {
        let (_tmp, mut conn) = TempDb::create();
        let postgres = pbps_pg::Postgres::new();
        // The connection holds no PostgreSQL catalog. A plan with something to
        // ask it, a trusted role or a pin, may not be replayed, and not by
        // another engine's refusal.
        for (within, read) in OWNERS.into_iter().zip([FOREIGN_BEGIN, FOREIGN_QUERY]) {
            for (types, providers, trusted, expected) in [
                (true, false, false, read),
                (false, true, false, CLASS_CHANGED),
                (false, false, true, FOREIGN_QUERY),
            ] {
                let held = held(types, providers, trusted);
                let failed = refusal(replay(&postgres, &mut conn, &held, within));
                assert!(failed.contains(expected), "{failed}");
            }
            // Nothing pinned and nobody trusted is nothing sent (DEC-3234.1).
            let held = held(false, false, false);
            replay(&postgres, &mut conn, &held, within).expect("nothing to ask");
        }
    }

    #[test]
    fn postgres_rechecks_each_kind_of_pin_and_reads_under_the_given_owner() {
        let (_tmp, mut conn) = TempDb::create();
        let postgres = pbps_pg::Postgres::new();
        for (within, read) in OWNERS.into_iter().zip([FOREIGN_BEGIN, FOREIGN_QUERY]) {
            for (types, providers, expected) in [(true, false, read), (false, true, CLASS_CHANGED)]
            {
                let held = held(types, providers, false);
                let failed = refusal(recheck(&postgres, &mut conn, &held, within));
                assert!(failed.contains(expected), "{failed}");
            }
        }
    }

    #[test]
    fn postgres_recheck_holds_the_changes_to_the_sealed_pins_before_it_reads_one() {
        let (_tmp, mut conn) = TempDb::create();
        let postgres = pbps_pg::Postgres::new();
        let changes = creating_a_column_of_mood();
        for (within, read) in OWNERS.into_iter().zip([FOREIGN_BEGIN, FOREIGN_QUERY]) {
            let mut rechecked = |held: &Held| {
                refusal(now(recheck_prerequisites(
                    &postgres,
                    &mut conn,
                    &held.pins,
                    &changes,
                    &held.trusted,
                    within,
                )))
            };
            let failed = rechecked(&held(false, false, false));
            assert!(failed.contains(NO_PIN), "{failed}");
            // Negative: with the pin held, the failure is the read's.
            let failed = rechecked(&held(true, false, false));
            assert!(failed.contains(read), "{failed}");
        }
    }

    #[test]
    fn sql_server_replay_refuses_each_prerequisite_and_passes_none() {
        let (_tmp, mut conn) = TempDb::create();
        let mssql = pbps_mssql::Mssql;
        for within in OWNERS {
            for (types, providers, trusted) in [
                (true, false, false),
                (false, true, false),
                (false, false, true),
            ] {
                let held = held(types, providers, trusted);
                let refused = refusal(replay(&mssql, &mut conn, &held, within));
                assert_eq!(refused, MSSQL_REPLAY);
            }
            replay(&mssql, &mut conn, &held(false, false, false), within).expect("nothing held");
        }
    }

    #[test]
    fn sql_server_recheck_refuses_each_pin_and_passes_trusted_roles() {
        let (_tmp, mut conn) = TempDb::create();
        let mssql = pbps_mssql::Mssql;
        for within in OWNERS {
            for (types, providers, trusted) in [
                (true, false, false),
                (false, true, false),
                (true, false, true),
            ] {
                let held = held(types, providers, trusted);
                let refused = refusal(recheck(&mssql, &mut conn, &held, within));
                assert_eq!(refused, MSSQL_RECHECK);
            }
            // The roles SQLite's recheck refuses are nothing to this one.
            for trusted in [false, true] {
                let held = held(false, false, trusted);
                recheck(&mssql, &mut conn, &held, within).expect("no pin held");
            }
        }
    }

    #[test]
    fn sqlite_replay_refuses_each_prerequisite_and_passes_none() {
        let (_tmp, mut conn) = TempDb::create();
        let sqlite = pbps_sqlite::dialect::Sqlite::default();
        for within in OWNERS {
            for (types, providers, trusted) in [
                (true, false, false),
                (false, true, false),
                (false, false, true),
            ] {
                let held = held(types, providers, trusted);
                let refused = refusal(replay(&sqlite, &mut conn, &held, within));
                assert_eq!(refused, SQLITE_REPLAY);
            }
            replay(&sqlite, &mut conn, &held(false, false, false), within).expect("nothing held");
        }
    }

    #[test]
    fn sqlite_recheck_refuses_each_pin_and_trusted_roles() {
        let (_tmp, mut conn) = TempDb::create();
        let sqlite = pbps_sqlite::dialect::Sqlite::default();
        for within in OWNERS {
            for (types, providers, trusted) in [
                (true, false, false),
                (false, true, false),
                (false, false, true),
            ] {
                let held = held(types, providers, trusted);
                let refused = refusal(recheck(&sqlite, &mut conn, &held, within));
                assert_eq!(refused, SQLITE_RECHECK);
            }
            recheck(&sqlite, &mut conn, &held(false, false, false), within).expect("nothing held");
        }
    }

    #[test]
    fn an_approved_plans_check_replays_its_prerequisites() {
        fn position<E: crate::engine::ApplySession>(
            dialect: &E,
            held: &Held,
        ) -> anyhow::Result<()> {
            let (_tmp, mut conn) = TempDb::create();
            let plan = saved(dialect.name(), held);
            approved(&held.trusted, &plan, &[], |approved| {
                now(crate::pins::check_with_session(
                    dialect,
                    &mut conn,
                    approved,
                    Check::BeforeProbes,
                ))
            })
        }

        let sqlite = pbps_sqlite::dialect::Sqlite::default();
        let refused = refusal(position(&sqlite, &held(false, true, false)));
        assert_eq!(refused, SQLITE_REPLAY);
        let refused = refusal(position(&pbps_mssql::Mssql, &held(false, true, false)));
        assert_eq!(refused, MSSQL_REPLAY);
        // Negative: with nothing held, the check goes on to the routines.
        position(&sqlite, &held(false, false, false)).expect("nothing to replay");
    }
}
