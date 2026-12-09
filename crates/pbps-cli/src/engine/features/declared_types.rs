//! Holding the types a project declares to their pins (DEC-2798.32), and
//! validating what a plan does to a domain (DEC-2798.33).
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
//! A domain is validated at further positions. Connected planning reports the
//! standing `NOT VALID` checks of the domains the target holds, vets declared
//! `CHECK` and `DEFAULT` code on the resolver's scratch, and reads what a
//! tightened domain validates. Apply reads the last again inside its
//! transaction, and in the census of a staged run that is not a resume.
//!
//! [`Postgres`] answers all of it. [`Mssql`] and [`Sqlite`] declare no type: in
//! planning both refuse, naming the engine, a declared type that would be
//! pinned and a tightened domain. At apply SQL Server reads and compares
//! nothing, while SQLite refuses in its own words a plan that carries
//! declared-type pins and a statement that leaves a type to vet. Asked about
//! domains, SQL Server answers that there is nothing to scan, no check standing
//! and no code to vet. SQLite refuses a tightened domain at apply, the question
//! about standing checks, and declared domain code, and otherwise answers
//! nothing. The module therefore has no `Absent`.

use std::collections::BTreeMap;

use pbps_cli::resolver::server::PlanningDialect;
use pbps_db::Conn;
use pbps_dialect::Dialect as _;
use pbps_dialect::routines::RoutineAdmission;
use pbps_dialect::{DeclaredTypeStatement, Statement};
use pbps_model::{ChangeSet, DeclaredTypePin, IdsFile, ManagedType, SavedPlan, Schema, Uid};

use super::Features;
use crate::engine::ConnectedCheck;
use crate::engine::apply_session::sqlite::refuse_if;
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

/// A `NOT VALID` check of a standing domain, as a position reports it.
///
/// The shape of `pbps_pg::domain_alter::NotValid`, owned by the pipeline's
/// side of the seam so that no engine crate's type appears in `plan_db.rs`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StandingNotValid {
    pub domain: pbps_model::TypeRef,
    pub check: String,
    /// The statement that validates it, for a person to run.
    pub remedy: String,
}

/// The answer of the declared-domain code vet, for neutral code to act on: a
/// refusal ends the plan with a finding after the scratch is confirmed gone.
pub(crate) enum DomainCode {
    /// The plan declares no domain code, or the engine has no domains.
    NotAsked,
    /// The scratch vet passed.
    Passed(ConnectedCheck),
    /// The code was refused.
    Refused(crate::output::Finding),
    /// The scratch could not answer; apply vets the code in its transaction.
    Unavailable {
        row: ConnectedCheck,
        /// The policy-controlled warning, when the project asks for one.
        finding: Option<pbps_model::Finding>,
    },
}

/// Whether engine `E` pins declared types. An engine that only refuses them, or
/// passes what it was given, does not.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) const fn is_present<E: Features>() -> bool {
    <E::DeclaredTypes as Feature<E>>::PRESENT
}

/// Pinning the declared types of a plan, holding apply to the pins, and
/// validating what the plan does to a domain.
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

    /// What a tightened domain validates, and a refusal where the engine would
    /// refuse (DEC-1635.8). `None` when no domain in the plan gains a check or
    /// `NOT NULL`, so a plan without one reports nothing new, and `None` from an
    /// engine with no domain.
    async fn check_domain_alterations(
        dialect: &E,
        conn: &mut Conn,
        changes: &ChangeSet,
        stored: &IdsFile,
    ) -> anyhow::Result<Option<ConnectedCheck>>;

    /// The `NOT VALID` checks of the domains standing in the database. The
    /// pipeline asks only when the base holds a domain.
    ///
    /// An engine with domains and no step to read their checks must refuse:
    /// that is not "none stand".
    async fn standing_not_valid_domain_checks(
        dialect: &E,
        conn: &mut Conn,
    ) -> anyhow::Result<Vec<StandingNotValid>>;

    /// Vets the `CHECK` and `DEFAULT` code of the domains the plan declares on
    /// the resolver's scratch, before the plan is sealed (DEC-2309.1). The
    /// verdict is returned for neutral code to act on, since a refusal ends the
    /// plan with a finding and the scratch has to be confirmed gone first.
    ///
    /// `NotAsked` when the plan declares no domain code, and always from an
    /// engine with no domain; an engine with no step to vet declared code
    /// refuses it.
    async fn declared_domain_code(
        dialect: &E,
        scratch: Option<&mut crate::resolution::Entry<'_>>,
        conn: &mut Conn,
        target: &crate::db::Target,
        project: &pbps_config::Project,
        desired: pbps_diff::Side<'_>,
        changes: &ChangeSet,
    ) -> anyhow::Result<DomainCode>;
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

/// Dispatches [`Feature::check_domain_alterations`] from a concrete `dialect`
/// value.
pub(crate) async fn check_domain_alterations<E: Features>(
    dialect: &E,
    conn: &mut Conn,
    changes: &ChangeSet,
    stored: &IdsFile,
) -> anyhow::Result<Option<ConnectedCheck>> {
    E::DeclaredTypes::check_domain_alterations(dialect, conn, changes, stored).await
}

/// Dispatches [`Feature::standing_not_valid_domain_checks`] from a concrete
/// `dialect` value.
pub(crate) async fn standing_not_valid_domain_checks<E: Features>(
    dialect: &E,
    conn: &mut Conn,
) -> anyhow::Result<Vec<StandingNotValid>> {
    E::DeclaredTypes::standing_not_valid_domain_checks(dialect, conn).await
}

/// Dispatches [`Feature::declared_domain_code`] from a concrete `dialect`
/// value.
pub(crate) async fn declared_domain_code<E: Features>(
    dialect: &E,
    scratch: Option<&mut crate::resolution::Entry<'_>>,
    conn: &mut Conn,
    target: &crate::db::Target,
    project: &pbps_config::Project,
    desired: pbps_diff::Side<'_>,
    changes: &ChangeSet,
) -> anyhow::Result<DomainCode> {
    E::DeclaredTypes::declared_domain_code(
        dialect, scratch, conn, target, project, desired, changes,
    )
    .await
}

/// Whether the plan gives a domain a check or NOT NULL it did not have: the
/// change whose scan `check_domain_alterations` reports.
fn tightens_a_domain(changes: &ChangeSet) -> bool {
    changes.changes.iter().any(|p| {
        matches!(
            p.change,
            pbps_model::Change::TypeValue(pbps_model::TypeValueChange::AlterDomain {
                half: pbps_model::DomainHalf::Tighten,
                ..
            })
        )
    })
}

/// What an engine with no step for declared types holds planning to: it refuses,
/// naming itself, the declared types `declared_type_pins` would pin, and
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
        pbps_diff::identity::type_refs::declared_type_pins(read_back, recorded_ids, declared, ids)
            .is_empty(),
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
        dialect: &pbps_pg::Postgres,
        conn: &mut Conn,
        read_back: &Schema,
        recorded_ids: &IdsFile,
        declared: &Schema,
        ids: &IdsFile,
        changes: &ChangeSet,
    ) -> anyhow::Result<DeclaredTypes> {
        let pins = pbps_diff::identity::type_refs::declared_type_pins(
            read_back,
            recorded_ids,
            declared,
            ids,
        );
        let validation =
            Self::check_domain_alterations(dialect, conn, changes, recorded_ids).await?;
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

    /// Lists the tables each tightened domain validates, and refuses where
    /// PostgreSQL would (DEC-1635.8). Planning asks it and apply asks it again.
    async fn check_domain_alterations(
        _dialect: &pbps_pg::Postgres,
        conn: &mut Conn,
        changes: &ChangeSet,
        stored: &IdsFile,
    ) -> anyhow::Result<Option<ConnectedCheck>> {
        if !tightens_a_domain(changes) {
            return Ok(None);
        }
        let tightened = pbps_pg::domain_alter::census(conn, changes, stored)
            .await
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        let message = tightened
            .scans
            .iter()
            .map(|(domain, tables)| {
                if tables.is_empty() {
                    format!("{} validates no table (no column uses it)", domain.shown())
                } else {
                    format!(
                        "{} validates every row of {} under a lock held to commit",
                        domain.shown(),
                        tables.join(", ")
                    )
                }
            })
            .chain(tightened.unscanned.iter().map(|domain| {
                format!(
                    "{} validates no row (its checks are added NOT VALID: revalidate: skip)",
                    domain.shown()
                )
            }))
            .collect::<Vec<_>>()
            .join("; ");
        Ok(Some(ConnectedCheck {
            name: "domain-validation",
            engine: "PostgreSQL",
            status: "listed",
            message,
        }))
    }

    /// Reads the `NOT VALID` checks of the domains standing in the database.
    ///
    /// PostgreSQL has them.
    async fn standing_not_valid_domain_checks(
        _dialect: &pbps_pg::Postgres,
        conn: &mut Conn,
    ) -> anyhow::Result<Vec<StandingNotValid>> {
        Ok(pbps_pg::domain_alter::not_valid(conn)
            .await
            .map_err(|e| anyhow::anyhow!("{e}"))?
            .into_iter()
            .map(|found| StandingNotValid {
                domain: found.domain,
                check: found.check,
                remedy: found.remedy,
            })
            .collect())
    }

    /// Vets the code on the scratch, when the plan declares some and there is a
    /// scratch to vet it on.
    async fn declared_domain_code(
        _dialect: &pbps_pg::Postgres,
        scratch: Option<&mut crate::resolution::Entry<'_>>,
        conn: &mut Conn,
        target: &crate::db::Target,
        project: &pbps_config::Project,
        desired: pbps_diff::Side<'_>,
        changes: &ChangeSet,
    ) -> anyhow::Result<DomainCode> {
        use crate::resolution::domain::{Verdict, needed, vet};
        // The declared domain `CHECK` and `DEFAULT` code is vetted on the
        // resolver's scratch before the plan is sealed: PostgreSQL has domains.
        let Some(entry) = scratch.filter(|_| needed(changes)) else {
            return Ok(DomainCode::NotAsked);
        };
        Ok(match vet(entry, conn, target, project, desired).await {
            Verdict::Passed => DomainCode::Passed(ConnectedCheck {
                name: "declared-domain-code",
                engine: "PostgreSQL",
                status: "checked",
                message: "Declared domain CHECK and DEFAULT code passed the advisory scratch vet; apply repeats its own in-transaction vet.".into(),
            }),
            Verdict::Refused(finding) => DomainCode::Refused(finding),
            Verdict::Unavailable(finding) => DomainCode::Unavailable {
                row: ConnectedCheck {
                    name: "declared-domain-code",
                    engine: "PostgreSQL",
                    status: "deferred",
                    message: "Scratch could not answer the advisory domain-code vet; apply vets CHECK and DEFAULT code in its transaction.".into(),
                },
                finding,
            },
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

    /// SQL Server has no domain.
    async fn check_domain_alterations(
        _dialect: &pbps_mssql::Mssql,
        _conn: &mut Conn,
        _changes: &ChangeSet,
        _stored: &IdsFile,
    ) -> anyhow::Result<Option<ConnectedCheck>> {
        Ok(None)
    }

    /// Reads the `NOT VALID` checks of the domains standing in the database.
    ///
    /// SQL Server has no domains, so it answers none.
    async fn standing_not_valid_domain_checks(
        _dialect: &pbps_mssql::Mssql,
        _conn: &mut Conn,
    ) -> anyhow::Result<Vec<StandingNotValid>> {
        Ok(Vec::new())
    }

    /// SQL Server has no domains.
    async fn declared_domain_code(
        _dialect: &pbps_mssql::Mssql,
        _scratch: Option<&mut crate::resolution::Entry<'_>>,
        _conn: &mut Conn,
        _target: &crate::db::Target,
        _project: &pbps_config::Project,
        _desired: pbps_diff::Side<'_>,
        _changes: &ChangeSet,
    ) -> anyhow::Result<DomainCode> {
        Ok(DomainCode::NotAsked)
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

    /// Does not exist on this engine: SQLite has no domains; refuses if a plan
    /// tightens one.
    async fn check_domain_alterations(
        _dialect: &pbps_sqlite::dialect::Sqlite,
        _conn: &mut Conn,
        changes: &ChangeSet,
        _stored: &IdsFile,
    ) -> anyhow::Result<Option<ConnectedCheck>> {
        refuse_if(tightens_a_domain(changes), "SQLite has no domains to alter")?;
        Ok(None)
    }

    /// Refused: the engine has no step to read a domain's checks, which is not
    /// "none stand".
    async fn standing_not_valid_domain_checks(
        dialect: &pbps_sqlite::dialect::Sqlite,
        _conn: &mut Conn,
    ) -> anyhow::Result<Vec<StandingNotValid>> {
        anyhow::bail!(
            "{} has no step that reads the NOT VALID checks of its domains",
            dialect.name()
        )
    }

    /// `NotAsked`, after refusing the declared domain code that
    /// `resolution::domain::needed` selects.
    async fn declared_domain_code(
        dialect: &pbps_sqlite::dialect::Sqlite,
        _scratch: Option<&mut crate::resolution::Entry<'_>>,
        _conn: &mut Conn,
        _target: &crate::db::Target,
        _project: &pbps_config::Project,
        _desired: pbps_diff::Side<'_>,
        changes: &ChangeSet,
    ) -> anyhow::Result<DomainCode> {
        anyhow::ensure!(
            !crate::resolution::domain::needed(changes),
            "{} has no step that vets the CHECK and DEFAULT code of a declared domain",
            dialect.name()
        );
        Ok(DomainCode::NotAsked)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::plan_session::sqlite::test_support::{TempDb, now};
    use pbps_config::DialectName;
    use pbps_db::Driver;
    use pbps_model::{
        Change, DomainHalf, PlanBaseline, PlanOrigin, PlannedChange, TypeChange, TypeRef,
        TypeValueChange, UidKind,
    };

    const UNPINNED: &str = "plan has no declared type pin for uid";
    const SQLITE_SCAN: &str = "SQLite has no domains to alter";
    const SQLITE_STANDING: &str =
        "sqlite has no step that reads the NOT VALID checks of its domains";
    const SQLITE_CODE: &str =
        "sqlite has no step that vets the CHECK and DEFAULT code of a declared domain";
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

    fn project() -> pbps_config::Project {
        pbps_config::Project {
            root: std::path::PathBuf::from("."),
            config: pbps_config::Config::parse(
                "dialect: postgres\n",
                std::path::Path::new("pbps.yml"),
            )
            .expect("config"),
        }
    }

    /// Checks, before the probes, a plan holding `pins` over a recorded scope
    /// that requires `required`.
    fn replay<E: Features>(
        dialect: &E,
        conn: &mut Conn,
        pins: &[DeclaredTypePin],
        required: &[Uid],
    ) -> anyhow::Result<()> {
        let project = project();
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

    /// A plan creating a domain whose only code, if any, is `default`.
    fn creating(default: Option<&str>) -> ChangeSet {
        ChangeSet {
            changes: vec![PlannedChange::new(Change::Type(TypeChange::CreateType {
                uid: type_uid(),
                name: type_name(),
                definition: Box::new(domain(default, None)),
            }))],
        }
    }

    /// Asks, as apply does, what the domains `changes` tightens validate.
    fn scanned<E: Features>(
        dialect: &E,
        conn: &mut Conn,
        changes: &ChangeSet,
    ) -> anyhow::Result<Option<ConnectedCheck>> {
        now(check_domain_alterations(
            dialect,
            conn,
            changes,
            &IdsFile::default(),
        ))
    }

    fn standing<E: Features>(
        dialect: &E,
        conn: &mut Conn,
    ) -> anyhow::Result<Vec<StandingNotValid>> {
        now(standing_not_valid_domain_checks(dialect, conn))
    }

    /// Asks for the vet of the code `changes` declares, handing over a scratch
    /// entry when `scratched`.
    fn vetted<E: Features>(
        dialect: &E,
        conn: &mut Conn,
        changes: &ChangeSet,
        scratched: bool,
    ) -> anyhow::Result<DomainCode> {
        let project = project();
        let target = crate::db::target_from_connection("unused.db", Driver::Sqlite);
        let selection = pbps_config::resolver::ResolverSelection {
            name: "local".into(),
            source: pbps_config::resolver::SelectionSource::Cli,
            profile: pbps_config::resolver::ResolverProfile::Server {
                same_instance: None,
                url_env: "PBPS_UNUSED".into(),
                standard: None,
                externals: None,
                outside_writes: Default::default(),
            },
            status: pbps_config::resolver::SelectionStatus::NotAcquired,
        };
        let mut entry = crate::resolution::Entry::new(&selection, &project, &target);
        let (schema, ids) = (Schema::default(), IdsFile::default());
        now(declared_domain_code(
            dialect,
            scratched.then_some(&mut entry),
            conn,
            &target,
            &project,
            pbps_diff::Side {
                schema: &schema,
                ids: &ids,
            },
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

    #[test]
    fn postgres_does_not_pass_a_tightened_domain_it_cannot_scan() {
        let postgres = pbps_pg::Postgres::new();
        let (_tmp, mut conn) = TempDb::create();
        // The connection holds no PostgreSQL catalog.
        scanned(&postgres, &mut conn, &altering(DomainHalf::Tighten))
            .expect_err("an unread domain is not one that validates nothing");
        // Negative: a plan that tightens nothing reads nothing and reports no row.
        for changes in [altering(DomainHalf::Loosen), ChangeSet::default()] {
            let row = scanned(&postgres, &mut conn, &changes).expect("nothing to scan");
            assert!(row.is_none(), "{row:?}");
        }
    }

    #[test]
    fn postgres_does_not_report_unread_standing_checks_as_none() {
        let (_tmp, mut conn) = TempDb::create();
        standing(&pbps_pg::Postgres::new(), &mut conn)
            .expect_err("an unreadable catalog is not one without NOT VALID checks");
    }

    #[test]
    fn postgres_vets_domain_code_only_with_a_scratch_and_defers_one_it_cannot_ask() {
        let postgres = pbps_pg::Postgres::new();
        let (_tmp, mut conn) = TempDb::create();
        // The connection has no PostgreSQL identity, so the scratch cannot answer.
        let answer = vetted(&postgres, &mut conn, &creating(Some("1")), true)
            .expect("an unanswered vet is a verdict, not an error");
        let DomainCode::Unavailable { row, finding } = answer else {
            panic!("an unanswered vet must not pass or refuse the code");
        };
        assert_eq!(
            (row.name, row.engine, row.status),
            ("declared-domain-code", "PostgreSQL", "deferred")
        );
        assert_eq!(
            row.message,
            "Scratch could not answer the advisory domain-code vet; apply vets CHECK and DEFAULT \
             code in its transaction."
        );
        assert!(finding.is_some(), "the default policy warns");
        // Negative: without a scratch, or without code, nothing is asked.
        for (changes, scratched) in [
            (creating(Some("1")), false),
            (creating(None), true),
            (ChangeSet::default(), true),
        ] {
            let answer = vetted(&postgres, &mut conn, &changes, scratched).expect("not asked");
            assert!(matches!(answer, DomainCode::NotAsked));
        }
    }

    #[test]
    fn sql_server_answers_every_domain_question_with_nothing() {
        let mssql = pbps_mssql::Mssql;
        let (_tmp, mut conn) = TempDb::create();
        let row = scanned(&mssql, &mut conn, &altering(DomainHalf::Tighten))
            .expect("apply passes a tightened domain");
        assert!(row.is_none(), "{row:?}");
        assert!(
            standing(&mssql, &mut conn)
                .expect("no check stands")
                .is_empty()
        );
        for scratched in [false, true] {
            let answer = vetted(&mssql, &mut conn, &creating(Some("1")), scratched)
                .expect("no code is vetted");
            assert!(matches!(answer, DomainCode::NotAsked));
        }
    }

    #[test]
    fn sqlite_refuses_to_apply_a_tightened_domain() {
        let sqlite = pbps_sqlite::dialect::Sqlite::default();
        let (_tmp, mut conn) = TempDb::create();
        let refusal = scanned(&sqlite, &mut conn, &altering(DomainHalf::Tighten))
            .expect_err("a tightened domain cannot be scanned");
        assert_eq!(refusal.to_string(), SQLITE_SCAN);
        // Negative: loosening, or changing nothing, passes without a row.
        for changes in [altering(DomainHalf::Loosen), ChangeSet::default()] {
            let row = scanned(&sqlite, &mut conn, &changes).expect("nothing to scan");
            assert!(row.is_none(), "{row:?}");
        }
    }

    #[test]
    fn sqlite_refuses_the_standing_domain_check_question_rather_than_answer_none() {
        let (_tmp, mut conn) = TempDb::create();
        let refusal = standing(&pbps_sqlite::dialect::Sqlite::default(), &mut conn)
            .expect_err("an unasked question is not one without NOT VALID checks");
        assert_eq!(refusal.to_string(), SQLITE_STANDING);
    }

    #[test]
    fn sqlite_refuses_declared_domain_code_with_or_without_a_scratch() {
        let sqlite = pbps_sqlite::dialect::Sqlite::default();
        let (_tmp, mut conn) = TempDb::create();
        for scratched in [false, true] {
            let Err(refusal) = vetted(&sqlite, &mut conn, &creating(Some("1")), scratched) else {
                panic!("code nothing can vet must be refused");
            };
            assert_eq!(refusal.to_string(), SQLITE_CODE);
        }
        // Negative: a domain with no code, and an empty plan, are not vetted.
        for changes in [creating(None), ChangeSet::default()] {
            let answer = vetted(&sqlite, &mut conn, &changes, false).expect("no code to vet");
            assert!(matches!(answer, DomainCode::NotAsked));
        }
    }
}
