//! Holding the types a project declares to their pins (DEC-2798.32).
//!
//! Connected planning seals a pin for each declared type: the definition the
//! project declares and the one the plan found. Wherever apply checks pins, it
//! requires one for each declared type and compares them with the database.
//! Before the statements run it reads the physical definitions of the pinned
//! types, whose domain `DEFAULT`s the movement check expects, and it compares
//! what each declared-type statement left inside the transaction that ran it.
//! What apply read lives here for one apply attempt. The positions that call
//! these stay where they are.
//!
//! Domain validation (what a tightened domain validates, the standing
//! `NOT VALID` checks and the scratch vet of declared domain code) is still
//! answered by the two session traits, and moves into this module in the next
//! change.
//!
//! [`Postgres`] answers all of it. [`Mssql`] and [`Sqlite`] declare no type: in
//! planning both refuse, naming the engine, a declared type that would be
//! pinned and a tightened domain. At apply SQL Server reads and compares
//! nothing, while SQLite refuses in its own words a plan that carries
//! declared-type pins and a statement that leaves a type to vet. The module
//! therefore has no `Absent`.

use std::collections::BTreeMap;

use pbps_cli::resolver::server::PlanningDialect;
use pbps_db::Conn;
use pbps_dialect::Dialect as _;
use pbps_dialect::routines::RoutineAdmission;
use pbps_dialect::{DeclaredTypeStatement, Statement};
use pbps_model::{ChangeSet, DeclaredTypePin, IdsFile, ManagedType, SavedPlan, Schema, Uid};

use super::Features;
use crate::engine::apply_session::sqlite::refuse_if;
use crate::engine::plan_session::postgres::check_domain_alterations;
use crate::engine::{ConnectedCheck, tightens_a_domain};
use crate::pins::{Approved, Check};

/// What one apply attempt carries between this feature's positions for engine
/// `E`.
pub(crate) type Evidence<E> = <<E as Features>::DeclaredTypes as Feature<E>>::Evidence;

/// The declared types a plan is pinned to and the rows about them.
#[derive(Debug, Default)]
pub(crate) struct DeclaredTypes {
    pub pins: Vec<pbps_model::DeclaredTypePin>,
    /// What a domain the plan tightens validates (DEC-1635.8).
    pub validation: Option<ConnectedCheck>,
    /// The row saying declared domain code is vetted inside apply, for a plan
    /// that declares some. Neutral code adds it unless the scratch vet already
    /// left a row of that name.
    pub deferred_domain_code: Option<ConnectedCheck>,
}

/// Whether engine `E` pins declared types. An engine that only refuses them, or
/// passes what it was given, does not.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) const fn is_present<E: Features>() -> bool {
    <E::DeclaredTypes as Feature<E>>::PRESENT
}

/// Pinning the declared types of a plan, and holding apply to the pins.
#[allow(async_fn_in_trait)]
pub(crate) trait Feature<E: crate::emission::Engine + PlanningDialect> {
    const PRESENT: bool;

    /// What one attempt keeps from reading the types' physical definitions to
    /// judging what moved; zero-sized on an engine that declares no type.
    type Evidence: Default;

    /// The physical definitions, by type identity, that the movement check
    /// expects; empty where none was read.
    fn physical_defaults<'s>(
        dialect: &E,
        state: &'s Self::Evidence,
    ) -> &'s BTreeMap<Uid, ManagedType>;

    /// Checks the declared types a plan relies on against the pins it holds.
    ///
    /// Required: an engine that was never asked must not read as one whose
    /// declared types need no pin.
    async fn declared_type_replay(
        dialect: &E,
        conn: &mut Conn,
        approved: &Approved<'_>,
        at: Check<'_>,
    ) -> anyhow::Result<()>;

    /// Reads the physical defaults of the declared types the plan pins into this
    /// attempt's evidence, where `owner` says who owns the transaction the read
    /// runs in.
    ///
    /// Required: whether an engine declares types at all is a fact about it,
    /// and an answer from an engine that was never asked would leave a declared
    /// type's default to be compared as if the database had none.
    async fn capture_physical_defaults(
        dialect: &E,
        state: &mut Self::Evidence,
        conn: &mut Conn,
        plan: &SavedPlan,
        owner: pbps_db::TransactionOwner,
    ) -> anyhow::Result<()>;

    /// Compares the declared type a statement left with what the catalog holds,
    /// inside the transaction that ran it: `pins` are what the plan pinned and
    /// `executed` the statements that ran before it.
    ///
    /// Required: a declared type the engine did not compare must not read as
    /// verified.
    async fn vet_declared_type(
        dialect: &E,
        conn: &mut Conn,
        statement: &DeclaredTypeStatement,
        admission: &RoutineAdmission,
        pins: &[DeclaredTypePin],
        changes: &ChangeSet,
        executed: &[Statement],
    ) -> anyhow::Result<()>;

    /// The declared types the plan is pinned to, and what the target says of
    /// the domains it tightens (DEC-1635.8). Also the deferred row for
    /// declared domain code that apply vets inside its own transaction, when
    /// the plan declares some.
    ///
    /// An engine that declares no type answers nothing when the plan declares
    /// no type and tightens no domain, and refuses when it does.
    async fn declared_types(
        dialect: &E,
        conn: &mut Conn,
        read_back: &Schema,
        recorded_ids: &IdsFile,
        declared: &Schema,
        ids: &IdsFile,
        changes: &ChangeSet,
    ) -> anyhow::Result<DeclaredTypes>;
}

/// Dispatches [`Feature::physical_defaults`] from a concrete `dialect` value.
pub(crate) fn physical_defaults<'s, E: Features>(
    dialect: &E,
    state: &'s Evidence<E>,
) -> &'s BTreeMap<Uid, ManagedType> {
    E::DeclaredTypes::physical_defaults(dialect, state)
}

/// Dispatches [`Feature::declared_type_replay`] from a concrete `dialect`
/// value.
pub(crate) async fn declared_type_replay<E: Features>(
    dialect: &E,
    conn: &mut Conn,
    approved: &Approved<'_>,
    at: Check<'_>,
) -> anyhow::Result<()> {
    E::DeclaredTypes::declared_type_replay(dialect, conn, approved, at).await
}

/// Dispatches [`Feature::capture_physical_defaults`] from a concrete `dialect`
/// value.
pub(crate) async fn capture_physical_defaults<E: Features>(
    dialect: &E,
    state: &mut Evidence<E>,
    conn: &mut Conn,
    plan: &SavedPlan,
    owner: pbps_db::TransactionOwner,
) -> anyhow::Result<()> {
    E::DeclaredTypes::capture_physical_defaults(dialect, state, conn, plan, owner).await
}

/// Dispatches [`Feature::vet_declared_type`] from a concrete `dialect` value.
pub(crate) async fn vet_declared_type<E: Features>(
    dialect: &E,
    conn: &mut Conn,
    statement: &DeclaredTypeStatement,
    admission: &RoutineAdmission,
    pins: &[DeclaredTypePin],
    changes: &ChangeSet,
    executed: &[Statement],
) -> anyhow::Result<()> {
    E::DeclaredTypes::vet_declared_type(
        dialect, conn, statement, admission, pins, changes, executed,
    )
    .await
}

/// Dispatches [`Feature::declared_types`] from a concrete `dialect` value.
pub(crate) async fn declared_types<E: Features>(
    dialect: &E,
    conn: &mut Conn,
    read_back: &Schema,
    recorded_ids: &IdsFile,
    declared: &Schema,
    ids: &IdsFile,
    changes: &ChangeSet,
) -> anyhow::Result<DeclaredTypes> {
    E::DeclaredTypes::declared_types(
        dialect,
        conn,
        read_back,
        recorded_ids,
        declared,
        ids,
        changes,
    )
    .await
}

/// What an engine with no step for declared types holds planning to: it refuses,
/// naming itself, the declared types `type_refs::declared::seal` would pin, and
/// a domain the plan tightens (`tightens_a_domain`).
fn refuse_declared_types(
    engine: &str,
    read_back: &Schema,
    recorded_ids: &IdsFile,
    declared: &Schema,
    ids: &IdsFile,
    changes: &ChangeSet,
) -> anyhow::Result<()> {
    anyhow::ensure!(
        pbps_pg::type_refs::declared::seal(read_back, recorded_ids, declared, ids).is_empty(),
        "{engine} has no step that pins the types a plan declares"
    );
    anyhow::ensure!(
        !tightens_a_domain(changes),
        "{engine} has no step that reads what a tightened domain validates"
    );
    Ok(())
}

/// The physical definitions of an engine that declares no type.
static NO_DEFAULTS: BTreeMap<Uid, ManagedType> = BTreeMap::new();

/// PostgreSQL seals the pins, compares them with the database around the
/// statements, and keeps the physical definitions it read.
pub(crate) struct Postgres;

impl Feature<pbps_pg::Postgres> for Postgres {
    const PRESENT: bool = true;

    type Evidence = pbps_pg::type_refs::declared::DomainDefaults;

    /// What [`Feature::capture_physical_defaults`] read.
    fn physical_defaults<'s>(
        _dialect: &pbps_pg::Postgres,
        state: &'s Self::Evidence,
    ) -> &'s BTreeMap<Uid, ManagedType> {
        state
    }

    /// PostgreSQL requires a pin for every declared type and compares each with
    /// the database.
    async fn declared_type_replay(
        _dialect: &pbps_pg::Postgres,
        conn: &mut Conn,
        approved: &Approved<'_>,
        at: Check<'_>,
    ) -> anyhow::Result<()> {
        let Approved {
            project,
            plan,
            managed,
            ..
        } = *approved;
        crate::pins::require_declared_types(
            &managed.declared_types,
            &plan.declared_type_pins,
            &plan.changes,
        )?;
        pbps_pg::type_refs::declared::check(
            conn,
            &plan.declared_type_pins,
            &crate::pins::applying(project, plan),
            at.within(),
            matches!(
                at,
                Check::BeforeRecording { .. }
                    | Check::BeforeCommit { .. }
                    | Check::BeforeClosing { .. }
            ),
            &plan.changes,
            at.executed(),
        )
        .await?;
        Ok(())
    }

    /// Reads them from the catalog and the plan's own changes.
    async fn capture_physical_defaults(
        _dialect: &pbps_pg::Postgres,
        state: &mut Self::Evidence,
        conn: &mut Conn,
        plan: &SavedPlan,
        owner: pbps_db::TransactionOwner,
    ) -> anyhow::Result<()> {
        *state = pbps_pg::type_refs::declared::capture_defaults(
            conn,
            &plan.declared_type_pins,
            &plan.changes,
            owner,
        )
        .await?;
        Ok(())
    }

    /// Compares the type with the catalog and vets the routines its input runs.
    async fn vet_declared_type(
        _dialect: &pbps_pg::Postgres,
        conn: &mut Conn,
        statement: &DeclaredTypeStatement,
        admission: &RoutineAdmission,
        pins: &[DeclaredTypePin],
        changes: &ChangeSet,
        executed: &[Statement],
    ) -> anyhow::Result<()> {
        pbps_pg::type_refs::declared::vet(conn, statement, admission, pins, changes, executed)
            .await?;
        Ok(())
    }

    /// Seals the pins, reads what a tightened domain validates, and defers
    /// declared domain code to apply.
    async fn declared_types(
        _dialect: &pbps_pg::Postgres,
        conn: &mut Conn,
        read_back: &Schema,
        recorded_ids: &IdsFile,
        declared: &Schema,
        ids: &IdsFile,
        changes: &ChangeSet,
    ) -> anyhow::Result<DeclaredTypes> {
        let pins = pbps_pg::type_refs::declared::seal(read_back, recorded_ids, declared, ids);
        let validation = check_domain_alterations(conn, changes, recorded_ids).await?;
        let deferred_domain_code = pins
            .iter()
            .any(|pin| {
                matches!(&pin.definition, pbps_model::ManagedType::Domain { default, checks, .. }
                    if default.is_some() || !checks.is_empty())
            })
            .then(|| ConnectedCheck {
                name: "declared-domain-code",
                engine: "PostgreSQL",
                status: "deferred",
                message: "Declared domain checks and defaults are vetted inside apply, immediately after their type statements.".into(),
            });
        Ok(DeclaredTypes {
            pins,
            validation,
            deferred_domain_code,
        })
    }
}

/// SQL Server declares no type: apply passes, and planning refuses one.
pub(crate) struct Mssql;

impl Feature<pbps_mssql::Mssql> for Mssql {
    const PRESENT: bool = false;

    type Evidence = ();

    /// Empty: SQL Server reads no physical definition.
    fn physical_defaults<'s>(
        _dialect: &pbps_mssql::Mssql,
        _state: &'s Self::Evidence,
    ) -> &'s BTreeMap<Uid, ManagedType> {
        &NO_DEFAULTS
    }

    /// SQL Server has no declared-type pin, so there is nothing to check.
    async fn declared_type_replay(
        _dialect: &pbps_mssql::Mssql,
        _conn: &mut Conn,
        _approved: &Approved<'_>,
        _at: Check<'_>,
    ) -> anyhow::Result<()> {
        Ok(())
    }

    /// SQL Server declares no type, so no physical default is read.
    async fn capture_physical_defaults(
        _dialect: &pbps_mssql::Mssql,
        _state: &mut Self::Evidence,
        _conn: &mut Conn,
        _plan: &SavedPlan,
        _owner: pbps_db::TransactionOwner,
    ) -> anyhow::Result<()> {
        Ok(())
    }

    /// SQL Server declares no type, so no statement leaves one to compare.
    async fn vet_declared_type(
        _dialect: &pbps_mssql::Mssql,
        _conn: &mut Conn,
        _statement: &DeclaredTypeStatement,
        _admission: &RoutineAdmission,
        _pins: &[DeclaredTypePin],
        _changes: &ChangeSet,
        _executed: &[Statement],
    ) -> anyhow::Result<()> {
        Ok(())
    }

    /// Nothing, after refusing a declared type or a tightened domain.
    async fn declared_types(
        dialect: &pbps_mssql::Mssql,
        _conn: &mut Conn,
        read_back: &Schema,
        recorded_ids: &IdsFile,
        declared: &Schema,
        ids: &IdsFile,
        changes: &ChangeSet,
    ) -> anyhow::Result<DeclaredTypes> {
        refuse_declared_types(
            dialect.name(),
            read_back,
            recorded_ids,
            declared,
            ids,
            changes,
        )?;
        Ok(DeclaredTypes::default())
    }
}

/// SQLite declares no type: apply and planning both refuse one.
pub(crate) struct Sqlite;

impl Feature<pbps_sqlite::dialect::Sqlite> for Sqlite {
    const PRESENT: bool = false;

    type Evidence = ();

    /// Empty: SQLite reads no physical definition.
    fn physical_defaults<'s>(
        _dialect: &pbps_sqlite::dialect::Sqlite,
        _state: &'s Self::Evidence,
    ) -> &'s BTreeMap<Uid, ManagedType> {
        &NO_DEFAULTS
    }

    /// Does not exist on this engine: SQLite declares no user-defined types,
    /// so no declared-type pins exist to replay (refused if a plan carries any).
    async fn declared_type_replay(
        _dialect: &pbps_sqlite::dialect::Sqlite,
        _conn: &mut Conn,
        approved: &Approved<'_>,
        _at: Check<'_>,
    ) -> anyhow::Result<()> {
        refuse_if(
            !approved.plan.declared_type_pins.is_empty()
                || !approved.managed.declared_types.is_empty(),
            "SQLite declares no types, so a plan carrying declared-type pins was not built for it",
        )
    }

    /// Does not exist on this engine: SQLite declares no user-defined types,
    /// so there are no physical type defaults to capture.
    async fn capture_physical_defaults(
        _dialect: &pbps_sqlite::dialect::Sqlite,
        _state: &mut Self::Evidence,
        _conn: &mut Conn,
        plan: &SavedPlan,
        _owner: pbps_db::TransactionOwner,
    ) -> anyhow::Result<()> {
        refuse_if(
            !plan.declared_type_pins.is_empty(),
            "SQLite declares no types, so a plan carrying declared-type pins was not built for it",
        )
    }

    /// Does not exist on this engine: SQLite declares no types, so no
    /// statement of its own carries a `DeclaredTypeStatement` (only called
    /// when one is present, so refuse by name).
    async fn vet_declared_type(
        _dialect: &pbps_sqlite::dialect::Sqlite,
        _conn: &mut Conn,
        _statement: &DeclaredTypeStatement,
        _admission: &RoutineAdmission,
        _pins: &[DeclaredTypePin],
        _changes: &ChangeSet,
        _executed: &[Statement],
    ) -> anyhow::Result<()> {
        anyhow::bail!(
            "SQLite declares no types, so no statement of its own leaves a declared type to vet"
        )
    }

    /// Nothing, after refusing a declared type or a tightened domain.
    async fn declared_types(
        dialect: &pbps_sqlite::dialect::Sqlite,
        _conn: &mut Conn,
        read_back: &Schema,
        recorded_ids: &IdsFile,
        declared: &Schema,
        ids: &IdsFile,
        changes: &ChangeSet,
    ) -> anyhow::Result<DeclaredTypes> {
        refuse_declared_types(
            dialect.name(),
            read_back,
            recorded_ids,
            declared,
            ids,
            changes,
        )?;
        Ok(DeclaredTypes::default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::plan_session::sqlite::test_support::{TempDb, now};
    use pbps_config::DialectName;
    use pbps_db::Driver;
    use pbps_model::{
        Change, DomainHalf, PlanBaseline, PlanOrigin, PlannedChange, TypeRef, TypeValueChange,
        UidKind,
    };

    const UNPINNED: &str = "plan has no declared type pin for uid";
    const SQLITE_PINS: &str =
        "SQLite declares no types, so a plan carrying declared-type pins was not built for it";
    const SQLITE_STATEMENT: &str =
        "SQLite declares no types, so no statement of its own leaves a declared type to vet";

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

    fn domain(default: Option<&str>, check: Option<&str>) -> ManagedType {
        ManagedType::Domain {
            base: "integer".parse().expect("base type"),
            not_null: false,
            default: default.map(Into::into),
            checks: check
                .map(|text| ("positive".into(), text.into()))
                .into_iter()
                .collect(),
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

    fn pin() -> DeclaredTypePin {
        DeclaredTypePin {
            uid: type_uid(),
            name: type_name(),
            definition: enumeration(),
            before: None,
        }
    }

    /// A plan whose one change alters a domain, marked as the `half` it is. The
    /// added check is what makes the PostgreSQL read look at the target.
    fn altering(half: DomainHalf) -> ChangeSet {
        ChangeSet {
            changes: vec![PlannedChange::new(Change::TypeValue(
                TypeValueChange::AlterDomain {
                    uid: type_uid(),
                    name: type_name(),
                    from: Box::new(domain(None, None)),
                    to: Box::new(domain(None, Some("VALUE > 0"))),
                    half,
                },
            ))],
        }
    }

    fn saved(pins: &[DeclaredTypePin]) -> SavedPlan {
        let mut plan = SavedPlan::new(
            PlanOrigin::Database,
            "postgres",
            "2026-01-01T00:00:00Z",
            PlanBaseline {
                description: "fixture".into(),
                checksum: "0".repeat(64),
                database_collation: None,
                time_zone: None,
            },
            ChangeSet::default(),
            IdsFile::default(),
        );
        plan.declared_type_pins = pins.to_vec();
        plan
    }

    /// Checks, before the probes, a plan holding `pins` over a recorded scope
    /// that requires `required`.
    fn replay<E: Features>(
        dialect: &E,
        conn: &mut Conn,
        pins: &[DeclaredTypePin],
        required: &[Uid],
    ) -> anyhow::Result<()> {
        let project = pbps_config::Project {
            root: std::path::PathBuf::from("."),
            config: pbps_config::Config::parse(
                "dialect: postgres\n",
                std::path::Path::new("pbps.yml"),
            )
            .expect("config"),
        };
        let target = crate::db::target_from_connection("unused.db", Driver::Sqlite);
        let plan = saved(pins);
        let managed = crate::pins::Managed {
            modules: Default::default(),
            references: Default::default(),
            declared_types: required.iter().cloned().collect(),
        };
        let approved = Approved {
            project: &project,
            target: &target,
            plan: &plan,
            managed: &managed,
        };
        now(declared_type_replay(
            dialect,
            conn,
            &approved,
            Check::BeforeProbes,
        ))
    }

    fn capture<E: Features>(
        dialect: &E,
        conn: &mut Conn,
        state: &mut Evidence<E>,
        pins: &[DeclaredTypePin],
    ) -> anyhow::Result<()> {
        now(capture_physical_defaults(
            dialect,
            state,
            conn,
            &saved(pins),
            pbps_db::TransactionOwner::OwnTransaction,
        ))
    }

    /// Vets a statement that created the pinned type.
    fn vet<E: Features>(dialect: &E, conn: &mut Conn) -> anyhow::Result<()> {
        let statement = DeclaredTypeStatement {
            uid: type_uid(),
            name: type_name(),
            definition: Some(enumeration()),
            altered: false,
            after_vet: None,
        };
        now(vet_declared_type(
            dialect,
            conn,
            &statement,
            &RoutineAdmission::default(),
            &[pin()],
            &ChangeSet::default(),
            &[],
        ))
    }

    /// Plans `declared` over an empty recorded schema.
    fn planned<E: Features>(
        dialect: &E,
        conn: &mut Conn,
        declared: &Schema,
        ids: &IdsFile,
        changes: &ChangeSet,
    ) -> anyhow::Result<DeclaredTypes> {
        now(declared_types(
            dialect,
            conn,
            &Schema::default(),
            &IdsFile::default(),
            declared,
            ids,
            changes,
        ))
    }

    fn is_empty(answer: &DeclaredTypes) -> bool {
        answer.pins.is_empty()
            && answer.validation.is_none()
            && answer.deferred_domain_code.is_none()
    }

    fn refuses_what_it_cannot_pin<E: Features>(dialect: &E, engine: &str) {
        let (_tmp, mut conn) = TempDb::create();
        let (empty, no_ids, none) = (Schema::default(), IdsFile::default(), ChangeSet::default());
        let nothing = planned(dialect, &mut conn, &empty, &no_ids, &none)
            .expect("a plan without types has none to pin");
        assert!(is_empty(&nothing), "{nothing:?}");

        let (declared, ids) = declaring(enumeration());
        let refusal = planned(dialect, &mut conn, &declared, &ids, &none)
            .expect_err("a declared type cannot go unpinned");
        assert_eq!(
            refusal.to_string(),
            format!("{engine} has no step that pins the types a plan declares")
        );
        // Negative: a declared type the ids file does not name is not pinned.
        let unnamed = planned(dialect, &mut conn, &declared, &no_ids, &none)
            .expect("an unnamed type is not pinned");
        assert!(is_empty(&unnamed), "{unnamed:?}");

        let tighten = altering(DomainHalf::Tighten);
        let refusal = planned(dialect, &mut conn, &empty, &no_ids, &tighten)
            .expect_err("a tightened domain cannot go unread");
        assert_eq!(
            refusal.to_string(),
            format!("{engine} has no step that reads what a tightened domain validates")
        );
        // Negative: loosening a domain scans nothing.
        let loosen = altering(DomainHalf::Loosen);
        let loosened = planned(dialect, &mut conn, &empty, &no_ids, &loosen)
            .expect("loosening a domain is not refused");
        assert!(is_empty(&loosened), "{loosened:?}");
    }

    #[test]
    fn only_postgres_pins_declared_types() {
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
    fn postgres_pins_each_declared_type_and_defers_only_domain_code() {
        let postgres = pbps_pg::Postgres::new();
        let (_tmp, mut conn) = TempDb::create();
        let none = ChangeSet::default();
        for definition in [domain(Some("1"), None), domain(None, Some("VALUE > 0"))] {
            let (declared, ids) = declaring(definition);
            let answer = planned(&postgres, &mut conn, &declared, &ids, &none)
                .expect("nothing tightens, so nothing is read");
            assert_eq!(answer.pins.len(), 1);
            assert_eq!(answer.pins[0].uid, type_uid());
            assert!(answer.validation.is_none());
            let row = answer.deferred_domain_code.expect("domain code is vetted");
            assert_eq!(
                (row.name, row.engine, row.status),
                ("declared-domain-code", "PostgreSQL", "deferred")
            );
            assert_eq!(
                row.message,
                "Declared domain checks and defaults are vetted inside apply, immediately after \
                 their type statements."
            );
        }
        // Negative: a type with no code defers no vet.
        for definition in [enumeration(), domain(None, None)] {
            let (declared, ids) = declaring(definition);
            let answer = planned(&postgres, &mut conn, &declared, &ids, &none).expect("pinned");
            assert_eq!(answer.pins.len(), 1);
            assert!(answer.deferred_domain_code.is_none());
        }
    }

    #[test]
    fn postgres_does_not_report_an_unread_tightened_domain_as_validated() {
        let postgres = pbps_pg::Postgres::new();
        let (_tmp, mut conn) = TempDb::create();
        let (empty, ids) = (Schema::default(), IdsFile::default());
        // The connection holds no PostgreSQL catalog.
        planned(
            &postgres,
            &mut conn,
            &empty,
            &ids,
            &altering(DomainHalf::Tighten),
        )
        .expect_err("an unreadable domain is not one that validates nothing");
        let loosened = planned(
            &postgres,
            &mut conn,
            &empty,
            &ids,
            &altering(DomainHalf::Loosen),
        )
        .expect("loosening a domain reads nothing");
        assert!(is_empty(&loosened), "{loosened:?}");
    }

    #[test]
    fn postgres_requires_a_pin_for_every_declared_type() {
        let postgres = pbps_pg::Postgres::new();
        let (_tmp, mut conn) = TempDb::create();
        let refusal = replay(&postgres, &mut conn, &[], &[type_uid()])
            .expect_err("a declared type without a pin is refused")
            .to_string();
        assert!(refusal.starts_with(UNPINNED), "{refusal}");
        // Negative: a scope that declares no type needs no pin and no read.
        replay(&postgres, &mut conn, &[], &[]).expect("nothing declared is nothing to check");
    }

    #[test]
    fn postgres_does_not_pass_pins_it_cannot_compare() {
        let (_tmp, mut conn) = TempDb::create();
        let refusal = replay(
            &pbps_pg::Postgres::new(),
            &mut conn,
            &[pin()],
            &[type_uid()],
        )
        .expect_err("an unreadable catalog is not a matching one")
        .to_string();
        assert!(!refusal.starts_with(UNPINNED), "{refusal}");
    }

    #[test]
    fn postgres_hands_the_movement_check_only_the_defaults_it_captured() {
        let postgres = pbps_pg::Postgres::new();
        let (_tmp, mut conn) = TempDb::create();
        let mut state = Evidence::<pbps_pg::Postgres>::default();
        assert!(physical_defaults(&postgres, &state).is_empty());
        state.insert(type_uid(), domain(Some("1"), None));
        assert_eq!(
            physical_defaults(&postgres, &state).get(&type_uid()),
            Some(&domain(Some("1"), None))
        );
        // A plan without pins reads nothing, and leaves no earlier answer.
        capture(&postgres, &mut conn, &mut state, &[]).expect("nothing pinned");
        assert!(physical_defaults(&postgres, &state).is_empty());
    }

    #[test]
    fn postgres_does_not_replace_its_defaults_with_an_unread_catalog() {
        let postgres = pbps_pg::Postgres::new();
        let (_tmp, mut conn) = TempDb::create();
        let mut state = Evidence::<pbps_pg::Postgres>::default();
        state.insert(type_uid(), domain(Some("1"), None));
        capture(&postgres, &mut conn, &mut state, &[pin()])
            .expect_err("an unreadable catalog holds no definition");
        assert_eq!(physical_defaults(&postgres, &state).len(), 1);
    }

    #[test]
    fn postgres_does_not_pass_a_type_statement_it_cannot_compare() {
        let (_tmp, mut conn) = TempDb::create();
        vet(&pbps_pg::Postgres::new(), &mut conn)
            .expect_err("an unread type must not read as verified");
    }

    #[test]
    fn sql_server_compares_no_declared_type_at_apply() {
        let mssql = pbps_mssql::Mssql;
        let (_tmp, mut conn) = TempDb::create();
        replay(&mssql, &mut conn, &[pin()], &[type_uid()]).expect("nothing is compared");
        replay(&mssql, &mut conn, &[], &[type_uid()]).expect("no pin is required");
        capture(&mssql, &mut conn, &mut (), &[pin()]).expect("nothing is read");
        vet(&mssql, &mut conn).expect("nothing is vetted");
        assert!(physical_defaults(&mssql, &()).is_empty());
    }

    #[test]
    fn sql_server_refuses_to_plan_a_declared_type_or_a_tightened_domain() {
        refuses_what_it_cannot_pin(&pbps_mssql::Mssql, "mssql");
    }

    #[test]
    fn sqlite_refuses_declared_types_at_apply() {
        let sqlite = pbps_sqlite::dialect::Sqlite::default();
        let (_tmp, mut conn) = TempDb::create();
        // Either the plan's pins or the recorded scope is enough to refuse.
        for (pins, required) in [(vec![pin()], vec![]), (vec![], vec![type_uid()])] {
            let refusal = replay(&sqlite, &mut conn, &pins, &required)
                .expect_err("a declared type cannot be replayed");
            assert_eq!(refusal.to_string(), SQLITE_PINS);
        }
        let refusal = capture(&sqlite, &mut conn, &mut (), &[pin()])
            .expect_err("a pinned type has no physical default to capture");
        assert_eq!(refusal.to_string(), SQLITE_PINS);
        let refusal = vet(&sqlite, &mut conn).expect_err("no statement leaves a type");
        assert_eq!(refusal.to_string(), SQLITE_STATEMENT);
        // Negative: a plan without declared types passes.
        replay(&sqlite, &mut conn, &[], &[]).expect("nothing to replay");
        capture(&sqlite, &mut conn, &mut (), &[]).expect("nothing to capture");
        assert!(physical_defaults(&sqlite, &()).is_empty());
    }

    #[test]
    fn sqlite_refuses_to_plan_a_declared_type_or_a_tightened_domain() {
        refuses_what_it_cannot_pin(&pbps_sqlite::dialect::Sqlite::default(), "sqlite");
    }
}
