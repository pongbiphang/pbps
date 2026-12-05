//! Sealing the external types a plan relies on, with the providers of the
//! classes and operators its schemas name, and proving the ones a package of
//! the plan is expected to bring (DEC-2798.35).
//!
//! A plan relies on types it does not manage and on operator classes and
//! operators a package provides. Each is sealed to what the target holds, and
//! the routines a sealed type's input path would run are read with it, because
//! such a routine has to be admitted, by trust or by a review (DEC-2181.2).
//! Bootstrap seals the declarations and refuses one that only a review would
//! admit. Connected planning seals the declarations before it reads their
//! values on the target, seals the two sides of its first diff to learn whether
//! a routine needs review, and seals the recorded baseline and the written
//! declarations for the pins the saved plan carries. A type or a class the plan
//! expects its own package to bring cannot be read yet, so its placeholder is
//! proved against the package evidence once the rehearsal has it
//! (DEC-2447.12). The positions that call these stay where they are. Comparing a
//! target with sealed pins again is
//! [`type_pin_replay`](super::type_pin_replay)'s.
//!
//! [`Postgres`] answers all of it. [`Mssql`] and [`Sqlite`] have no such
//! prerequisite: each refuses `trusted_roles` and `pin_type_routines`, in its
//! own words, and otherwise seals nothing; each also refuses to prove a pin.
//! SQLite further refuses a declared type at bootstrap, and a referenced type or
//! a package's operator class where it seals the plan's pins. The two differ in
//! words and in what they refuse, so the module has no `Absent`.

use std::collections::BTreeSet;

use pbps_cli::resolver::server::PlanningDialect;
use pbps_db::Conn;
use pbps_dialect::Dialect as _;
use pbps_model::{
    ChangeSet, ExtensionChangePin, ExtensionPin, ProviderPin, RoleName, Schema, TypePin,
};

use super::{Features, routine_pins};
use crate::engine::Prerequisites;
use crate::engine::apply_session::sqlite::refuse_if;

/// What sealing read of the type and provider prerequisites, at bootstrap or for
/// a connected plan: the pins to hold the target to, and the roots of the
/// routines a sealed type's input path would run. Facts only: what to do with a
/// root is neutral code's decision, because bootstrap refuses it, while
/// planning has it reviewed and pinned.
pub(crate) struct SealedPrerequisites {
    pub pins: Prerequisites,
    pub input_roots: BTreeSet<i64>,
}

/// Whether engine `E` seals type prerequisites. An engine that only refuses
/// them, or passes what it was given, does not.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) const fn is_present<E: Features>() -> bool {
    <E::TypePrerequisites as Feature<E>>::PRESENT
}

/// Sealing a plan's type and provider prerequisites, and proving the ones a
/// package is expected to bring.
#[allow(async_fn_in_trait)]
pub(crate) trait Feature<E: crate::emission::Engine + PlanningDialect> {
    const PRESENT: bool;

    /// Seals the type and provider prerequisites of `declared` and reads the
    /// roots of the routines a declared type's input path would run, as
    /// bootstrap does at its probe and on its execution connection. One
    /// implementation for the sealing and the read, so the two cannot disagree
    /// about what was sealed; the returned facts are bootstrap's to refuse.
    ///
    /// Required: whether an engine has type prerequisites at all is a fact about
    /// it, and an empty answer from an engine that was never asked would let a
    /// bootstrap build over types nothing sealed.
    async fn seal_prerequisites(
        dialect: &E,
        conn: &mut Conn,
        declared: &Schema,
        changes: &ChangeSet,
        trusted: &BTreeSet<RoleName>,
        pin_routines: bool,
    ) -> anyhow::Result<SealedPrerequisites>;

    /// Seals the type prerequisites of the declarations before connected
    /// planning reads the target further, and says whether the routines a
    /// type's input path calls still need review.
    ///
    /// An engine with no step to seal them must refuse `trusted_roles` and
    /// `pin_type_routines` when used: "unused" is not "ignored".
    async fn seal_declared_type_pins(
        dialect: &E,
        conn: &mut Conn,
        declared: &Schema,
        trusted: &BTreeSet<RoleName>,
        pin_routines: bool,
    ) -> anyhow::Result<bool>;

    /// Seals the type prerequisites of the ordinary plan, from the base and
    /// the declarations and the first diff, and says whether the routines the
    /// types' input paths call still need review (DEC-2181.2). Neutral code
    /// reads the answer, so it is a return value and not state.
    ///
    /// `false` when `trusted_roles` and `pin_type_routines` are unused; an
    /// engine with no step to seal them refuses either when used.
    async fn seal_plan_type_review(
        dialect: &E,
        conn: &mut Conn,
        base: pbps_diff::Side<'_>,
        desired: pbps_diff::Side<'_>,
        changes: &ChangeSet,
        trusted: &BTreeSet<RoleName>,
        pin_routines: bool,
    ) -> anyhow::Result<bool>;

    /// The pins the saved plan carries for the types and classes it references,
    /// and the roots of the routines those types' input paths run, which the
    /// position seals next.
    ///
    /// Nothing pinned when the plan references no type or class; an engine with
    /// no step to read them refuses when it does.
    async fn seal_plan_prerequisites(
        dialect: &E,
        conn: &mut Conn,
        base: pbps_diff::Side<'_>,
        desired: pbps_diff::Side<'_>,
        changes: &ChangeSet,
        trusted: &BTreeSet<RoleName>,
        pin_routines: bool,
    ) -> anyhow::Result<SealedPrerequisites>;

    /// Holds the pins the plan expects its own packages to bring to the
    /// manifests the rehearsal found (DEC-2447.12).
    ///
    /// Nothing to prove when no pin is planned; an engine with no step to prove
    /// one refuses it.
    fn prove_plan_pins(
        dialect: &E,
        type_pins: &[TypePin],
        provider_pins: &[ProviderPin],
        extension_pins: &[ExtensionPin],
        extension_changes: &[ExtensionChangePin],
    ) -> Result<(), String>;
}

/// Dispatches [`Feature::seal_prerequisites`] from a concrete `dialect` value.
pub(crate) async fn seal_prerequisites<E: Features>(
    dialect: &E,
    conn: &mut Conn,
    declared: &Schema,
    changes: &ChangeSet,
    trusted: &BTreeSet<RoleName>,
    pin_routines: bool,
) -> anyhow::Result<SealedPrerequisites> {
    E::TypePrerequisites::seal_prerequisites(
        dialect,
        conn,
        declared,
        changes,
        trusted,
        pin_routines,
    )
    .await
}

/// Dispatches [`Feature::seal_declared_type_pins`] from a concrete `dialect` value.
pub(crate) async fn seal_declared_type_pins<E: Features>(
    dialect: &E,
    conn: &mut Conn,
    declared: &Schema,
    trusted: &BTreeSet<RoleName>,
    pin_routines: bool,
) -> anyhow::Result<bool> {
    E::TypePrerequisites::seal_declared_type_pins(dialect, conn, declared, trusted, pin_routines)
        .await
}

/// Dispatches [`Feature::seal_plan_type_review`] from a concrete `dialect` value.
pub(crate) async fn seal_plan_type_review<E: Features>(
    dialect: &E,
    conn: &mut Conn,
    base: pbps_diff::Side<'_>,
    desired: pbps_diff::Side<'_>,
    changes: &ChangeSet,
    trusted: &BTreeSet<RoleName>,
    pin_routines: bool,
) -> anyhow::Result<bool> {
    E::TypePrerequisites::seal_plan_type_review(
        dialect,
        conn,
        base,
        desired,
        changes,
        trusted,
        pin_routines,
    )
    .await
}

/// Dispatches [`Feature::seal_plan_prerequisites`] from a concrete `dialect` value.
pub(crate) async fn seal_plan_prerequisites<E: Features>(
    dialect: &E,
    conn: &mut Conn,
    base: pbps_diff::Side<'_>,
    desired: pbps_diff::Side<'_>,
    changes: &ChangeSet,
    trusted: &BTreeSet<RoleName>,
    pin_routines: bool,
) -> anyhow::Result<SealedPrerequisites> {
    E::TypePrerequisites::seal_plan_prerequisites(
        dialect,
        conn,
        base,
        desired,
        changes,
        trusted,
        pin_routines,
    )
    .await
}

/// Dispatches [`Feature::prove_plan_pins`] from a concrete `dialect` value.
pub(crate) fn prove_plan_pins<E: Features>(
    dialect: &E,
    type_pins: &[TypePin],
    provider_pins: &[ProviderPin],
    extension_pins: &[ExtensionPin],
    extension_changes: &[ExtensionChangePin],
) -> Result<(), String> {
    E::TypePrerequisites::prove_plan_pins(
        dialect,
        type_pins,
        provider_pins,
        extension_pins,
        extension_changes,
    )
}

/// Both `trusted_roles` and `pin_type_routines` are PostgreSQL features; an
/// engine that has no step for them must not read "unused" from "ignored".
/// The answer is that no routine needs review.
fn type_review(
    engine: &str,
    trusted: &BTreeSet<RoleName>,
    pin_routines: bool,
) -> anyhow::Result<bool> {
    anyhow::ensure!(
        trusted.is_empty(),
        "trusted_roles is not supported by {engine}: it has no step that seals type prerequisites"
    );
    anyhow::ensure!(
        !pin_routines,
        "pin_type_routines is not supported by {engine}: it has no step that reads type input routines"
    );
    Ok(false)
}

/// The proofs every pin the plan holds would be put to. Any pin at all is
/// refused: which of them are planned placeholders is the engine's to say.
fn plan_pins(
    engine: &str,
    type_pins: &[TypePin],
    provider_pins: &[ProviderPin],
    extension_pins: &[ExtensionPin],
    extension_changes: &[ExtensionChangePin],
) -> Result<(), String> {
    if type_pins.is_empty()
        && provider_pins.is_empty()
        && extension_pins.is_empty()
        && extension_changes.is_empty()
    {
        Ok(())
    } else {
        Err(format!(
            "{engine} has no step that proves the pins a plan holds against its packages"
        ))
    }
}

/// PostgreSQL seals the types and providers a plan relies on, and proves the
/// ones its packages bring.
pub(crate) struct Postgres;

impl Postgres {
    async fn seal_type_pins(
        conn: &mut Conn,
        schemas: &[&Schema],
        changes: &ChangeSet,
        trusted: &BTreeSet<RoleName>,
        pin_routines: bool,
    ) -> anyhow::Result<Prerequisites> {
        let pins = pbps_pg::type_refs::seal(conn, schemas, changes, trusted).await?;
        routine_pins::Postgres::type_input_routines(conn, &pins, trusted, pin_routines, false)
            .await?;
        let providers = pbps_pg::class_pins::seal(conn, schemas, changes).await?;
        Ok(Prerequisites {
            types: pins,
            providers,
        })
    }

    /// The sealing and the read of the routines each sealed type's input path
    /// would run, as one step: planning keeps whether any needs review, bootstrap
    /// refuses them. The roots are read twice, as the pipeline always read them:
    /// once inside the seal, whose failure refuses, and again here for the answer.
    async fn seal_with_input_roots(
        conn: &mut Conn,
        declared: &Schema,
        changes: &ChangeSet,
        trusted: &BTreeSet<RoleName>,
        pin_routines: bool,
    ) -> anyhow::Result<(Prerequisites, BTreeSet<i64>)> {
        let pins = Self::seal_type_pins(conn, &[declared], changes, trusted, pin_routines).await?;
        let roots = routine_pins::Postgres::type_input_routines(
            conn,
            &pins.types,
            trusted,
            pin_routines,
            false,
        )
        .await?;
        Ok((pins, roots))
    }

    async fn seal_plan_type_pins(
        conn: &mut Conn,
        base: pbps_diff::Side<'_>,
        desired: pbps_diff::Side<'_>,
        changes: &ChangeSet,
        trusted: &BTreeSet<RoleName>,
        pin_routines: bool,
    ) -> anyhow::Result<Prerequisites> {
        let pins = pbps_pg::type_refs::seal_sides(conn, base, desired, changes, trusted).await?;
        routine_pins::Postgres::type_input_routines(conn, &pins, trusted, pin_routines, false)
            .await?;
        let providers =
            pbps_pg::class_pins::seal(conn, &[base.schema, desired.schema], changes).await?;
        Ok(Prerequisites {
            types: pins,
            providers,
        })
    }
}

impl Feature<pbps_pg::Postgres> for Postgres {
    const PRESENT: bool = true;

    /// Seals the declarations and returns the input roots beside the pins.
    async fn seal_prerequisites(
        _dialect: &pbps_pg::Postgres,
        conn: &mut Conn,
        declared: &Schema,
        changes: &ChangeSet,
        trusted: &BTreeSet<RoleName>,
        pin_routines: bool,
    ) -> anyhow::Result<SealedPrerequisites> {
        let (pins, input_roots) =
            Self::seal_with_input_roots(conn, declared, changes, trusted, pin_routines).await?;
        Ok(SealedPrerequisites { pins, input_roots })
    }

    /// Seals the declarations with no change, and answers whether any input root needs review.
    async fn seal_declared_type_pins(
        _dialect: &pbps_pg::Postgres,
        conn: &mut Conn,
        declared: &Schema,
        trusted: &BTreeSet<RoleName>,
        pin_routines: bool,
    ) -> anyhow::Result<bool> {
        // No plan yet, so no version is judged here: the plan's seal judges
        // each use once it knows what the plan adds and updates (DEC-2447.15).
        let types = pbps_pg::type_refs::review(conn, &[declared], trusted).await?;
        let roots =
            routine_pins::Postgres::type_input_routines(conn, &types, trusted, pin_routines, false)
                .await?;
        pbps_pg::class_pins::review(conn, &[declared]).await?;
        Ok(!roots.is_empty())
    }

    /// Seals both sides, and answers whether any input root needs review.
    async fn seal_plan_type_review(
        _dialect: &pbps_pg::Postgres,
        conn: &mut Conn,
        base: pbps_diff::Side<'_>,
        desired: pbps_diff::Side<'_>,
        changes: &ChangeSet,
        trusted: &BTreeSet<RoleName>,
        pin_routines: bool,
    ) -> anyhow::Result<bool> {
        let pins =
            Self::seal_plan_type_pins(conn, base, desired, changes, trusted, pin_routines).await?;
        Ok(!routine_pins::Postgres::type_input_routines(
            conn,
            &pins.types,
            trusted,
            pin_routines,
            false,
        )
        .await?
        .is_empty())
    }

    /// Seals both sides and returns the input roots beside the pins.
    async fn seal_plan_prerequisites(
        _dialect: &pbps_pg::Postgres,
        conn: &mut Conn,
        base: pbps_diff::Side<'_>,
        desired: pbps_diff::Side<'_>,
        changes: &ChangeSet,
        trusted: &BTreeSet<RoleName>,
        pin_routines: bool,
    ) -> anyhow::Result<SealedPrerequisites> {
        let pins =
            Self::seal_plan_type_pins(conn, base, desired, changes, trusted, pin_routines).await?;
        let input_roots = routine_pins::Postgres::type_input_routines(
            conn,
            &pins.types,
            trusted,
            pin_routines,
            false,
        )
        .await?;
        Ok(SealedPrerequisites { pins, input_roots })
    }

    /// Proves each planned type, class and operator against the package evidence.
    fn prove_plan_pins(
        _dialect: &pbps_pg::Postgres,
        type_pins: &[TypePin],
        provider_pins: &[ProviderPin],
        extension_pins: &[ExtensionPin],
        extension_changes: &[ExtensionChangePin],
    ) -> Result<(), String> {
        // A type the plan expects its own package to bring must be one the
        // rehearsal found in that package (DEC-2447.12).
        pbps_pg::type_refs::provider_proof(type_pins, extension_pins, extension_changes)?;
        pbps_pg::class_pins::proof(provider_pins, extension_pins, extension_changes)
    }
}

/// SQL Server has no type prerequisite, and refuses the PostgreSQL settings in
/// its own words.
pub(crate) struct Mssql;

/// SQL Server has no `trusted_roles`; its wording is its own, not SQLite's.
const TRUSTED_ROLES_REFUSAL: &str = "trusted_roles is supported only on PostgreSQL";

impl Mssql {
    fn seal_type_pins(trusted: &BTreeSet<RoleName>) -> anyhow::Result<Prerequisites> {
        if trusted.is_empty() {
            Ok(Prerequisites::default())
        } else {
            anyhow::bail!("{TRUSTED_ROLES_REFUSAL}")
        }
    }

    /// The sealing, then the read it feeds: the order of the two refusals is the
    /// order of the two steps. The roots are empty or refused, because the engine
    /// has no input routine to read.
    fn seal_with_input_roots(
        trusted: &BTreeSet<RoleName>,
        pin_routines: bool,
    ) -> anyhow::Result<(Prerequisites, BTreeSet<i64>)> {
        let pins = Self::seal_type_pins(trusted)?;
        let roots = routine_pins::Mssql::type_input_routines(&pins.types, pin_routines)?;
        Ok((pins, roots))
    }
}

impl Feature<pbps_mssql::Mssql> for Mssql {
    const PRESENT: bool = false;

    /// Refuses either setting; otherwise nothing is sealed and no root is read.
    async fn seal_prerequisites(
        _dialect: &pbps_mssql::Mssql,
        _conn: &mut Conn,
        _declared: &Schema,
        _changes: &ChangeSet,
        trusted: &BTreeSet<RoleName>,
        pin_routines: bool,
    ) -> anyhow::Result<SealedPrerequisites> {
        let (pins, input_roots) = Self::seal_with_input_roots(trusted, pin_routines)?;
        Ok(SealedPrerequisites { pins, input_roots })
    }

    /// Refuses either setting; otherwise no routine needs review.
    async fn seal_declared_type_pins(
        _dialect: &pbps_mssql::Mssql,
        _conn: &mut Conn,
        _declared: &Schema,
        trusted: &BTreeSet<RoleName>,
        pin_routines: bool,
    ) -> anyhow::Result<bool> {
        Self::seal_with_input_roots(trusted, pin_routines)?;
        Ok(false)
    }

    /// Refuses either setting; otherwise no routine needs review.
    async fn seal_plan_type_review(
        _dialect: &pbps_mssql::Mssql,
        _conn: &mut Conn,
        _base: pbps_diff::Side<'_>,
        _desired: pbps_diff::Side<'_>,
        _changes: &ChangeSet,
        trusted: &BTreeSet<RoleName>,
        pin_routines: bool,
    ) -> anyhow::Result<bool> {
        let pins = Self::seal_type_pins(trusted)?;
        Ok(!routine_pins::Mssql::type_input_routines(&pins.types, pin_routines)?.is_empty())
    }

    /// Refuses either setting; otherwise nothing, whatever the sides and changes hold.
    async fn seal_plan_prerequisites(
        _dialect: &pbps_mssql::Mssql,
        _conn: &mut Conn,
        _base: pbps_diff::Side<'_>,
        _desired: pbps_diff::Side<'_>,
        _changes: &ChangeSet,
        trusted: &BTreeSet<RoleName>,
        pin_routines: bool,
    ) -> anyhow::Result<SealedPrerequisites> {
        // The sealing step refuses `trusted_roles`; the routine pins that
        // follow refuse `pin_type_routines` in their own words.
        let pins = Self::seal_type_pins(trusted)?;
        let input_roots = routine_pins::Mssql::type_input_routines(&pins.types, pin_routines)?;
        Ok(SealedPrerequisites { pins, input_roots })
    }

    /// Passes a plan with no pin and no package evidence, and refuses any other.
    fn prove_plan_pins(
        dialect: &pbps_mssql::Mssql,
        type_pins: &[TypePin],
        provider_pins: &[ProviderPin],
        extension_pins: &[ExtensionPin],
        extension_changes: &[ExtensionChangePin],
    ) -> Result<(), String> {
        plan_pins(
            dialect.name(),
            type_pins,
            provider_pins,
            extension_pins,
            extension_changes,
        )
    }
}

/// SQLite has no type prerequisite, no declared type and no operator class of a
/// package.
pub(crate) struct Sqlite;

impl Feature<pbps_sqlite::dialect::Sqlite> for Sqlite {
    const PRESENT: bool = false;

    /// Refuses either setting and any declared type; otherwise nothing is sealed.
    async fn seal_prerequisites(
        _dialect: &pbps_sqlite::dialect::Sqlite,
        _conn: &mut Conn,
        declared: &Schema,
        _changes: &ChangeSet,
        trusted: &BTreeSet<RoleName>,
        pin_routines: bool,
    ) -> anyhow::Result<SealedPrerequisites> {
        // Bootstrap's refusals name the product, where planning's name the dialect.
        type_review("SQLite", trusted, pin_routines)?;
        refuse_if(
            !declared.types.is_empty(),
            "SQLite does not support declared types",
        )?;
        Ok(SealedPrerequisites {
            pins: Prerequisites::default(),
            input_roots: BTreeSet::new(),
        })
    }

    /// Refuses either setting, naming the dialect; otherwise no routine needs review.
    async fn seal_declared_type_pins(
        dialect: &pbps_sqlite::dialect::Sqlite,
        _conn: &mut Conn,
        _declared: &Schema,
        trusted: &BTreeSet<RoleName>,
        pin_routines: bool,
    ) -> anyhow::Result<bool> {
        type_review(dialect.name(), trusted, pin_routines)
    }

    /// Refuses either setting, naming the dialect; otherwise no routine needs review.
    async fn seal_plan_type_review(
        dialect: &pbps_sqlite::dialect::Sqlite,
        _conn: &mut Conn,
        _base: pbps_diff::Side<'_>,
        _desired: pbps_diff::Side<'_>,
        _changes: &ChangeSet,
        trusted: &BTreeSet<RoleName>,
        pin_routines: bool,
    ) -> anyhow::Result<bool> {
        type_review(dialect.name(), trusted, pin_routines)
    }

    /// Refuses either setting, a referenced type and a package's operator class;
    /// otherwise nothing is pinned.
    async fn seal_plan_prerequisites(
        dialect: &pbps_sqlite::dialect::Sqlite,
        _conn: &mut Conn,
        base: pbps_diff::Side<'_>,
        desired: pbps_diff::Side<'_>,
        changes: &ChangeSet,
        trusted: &BTreeSet<RoleName>,
        pin_routines: bool,
    ) -> anyhow::Result<SealedPrerequisites> {
        // What the seal reads of the plan, after the settings: the types it
        // references from outside (`type_refs::external_references`), and the
        // classes and operators its schemas name (`class_pins::uses_providers`).
        let engine = dialect.name();
        type_review(engine, trusted, pin_routines)?;
        anyhow::ensure!(
            pbps_pg::type_refs::external_references(base, desired, changes).is_empty(),
            "{engine} has no step that seals the types a plan references"
        );
        anyhow::ensure!(
            !pbps_pg::class_pins::uses_providers(&[base.schema, desired.schema]),
            "{engine} has no step that seals the operator classes a plan's indexes use"
        );
        // `pin_type_routines` is refused above and the plan names no type, so no
        // type's input has a routine to read.
        Ok(SealedPrerequisites {
            pins: Prerequisites::default(),
            input_roots: BTreeSet::new(),
        })
    }

    /// Passes a plan with no pin and no package evidence, and refuses any other.
    fn prove_plan_pins(
        dialect: &pbps_sqlite::dialect::Sqlite,
        type_pins: &[TypePin],
        provider_pins: &[ProviderPin],
        extension_pins: &[ExtensionPin],
        extension_changes: &[ExtensionChangePin],
    ) -> Result<(), String> {
        plan_pins(
            dialect.name(),
            type_pins,
            provider_pins,
            extension_pins,
            extension_changes,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::plan_session::sqlite::test_support::{TempDb, now};
    use crate::engine::plan_session::{Frame, PlanSession, SealedFacts};
    use pbps_config::DialectName;
    use pbps_db::Driver;
    use pbps_model::{
        Change, Extension, ExtensionProvider, IdsFile, ManagedType, PlannedChange, ProviderKind,
        ProviderMember, StateKind, StateSnapshot, TableChange, TableName, TypeProvider, UidKind,
    };

    const MSSQL_TRUSTED: &str = "trusted_roles is supported only on PostgreSQL";
    const MSSQL_PIN: &str = "pin_type_routines is supported only on PostgreSQL";
    const SQLITE_BOOTSTRAP_TRUSTED: &str =
        "trusted_roles is not supported by SQLite: it has no step that seals type prerequisites";
    const SQLITE_BOOTSTRAP_PIN: &str = "pin_type_routines is not supported by SQLite: it has no step that reads type input routines";
    const SQLITE_TRUSTED: &str =
        "trusted_roles is not supported by sqlite: it has no step that seals type prerequisites";
    const SQLITE_PIN: &str = "pin_type_routines is not supported by sqlite: it has no step that reads type input routines";
    const SQLITE_DECLARED: &str = "SQLite does not support declared types";
    const SQLITE_REFERENCED: &str = "sqlite has no step that seals the types a plan references";
    const SQLITE_CLASSES: &str =
        "sqlite has no step that seals the operator classes a plan's indexes use";
    const ROUTINE_PINS: &str = "could not read the routines this plan pins";

    const fn present_of<E: Features>(_: &E) -> bool {
        is_present::<E>()
    }

    fn nobody() -> BTreeSet<RoleName> {
        BTreeSet::new()
    }

    fn somebody() -> BTreeSet<RoleName> {
        [RoleName::new("reporting")].into()
    }

    fn table_name() -> TableName {
        TableName::new("app", "t")
    }

    fn one_table(table: pbps_model::Table) -> Schema {
        let mut schema = Schema::default();
        schema.tables.insert(table_name(), table);
        schema
    }

    /// A column of a type the schema does not declare: a reference to seal.
    fn referencing() -> Schema {
        let mut table = pbps_model::Table::default();
        let column = pbps_model::Column::new("app.mood".parse().expect("type name"));
        table.columns.insert("m".into(), column);
        one_table(table)
    }

    fn declaring() -> Schema {
        let mut schema = Schema::default();
        schema.types.insert(
            "app.mood".parse().expect("type name"),
            ManagedType::Enum {
                values: vec!["ok".into()],
            },
        );
        schema
    }

    fn index_column(opclass: Option<&str>) -> pbps_model::IndexColumn {
        pbps_model::IndexColumn {
            key: pbps_model::IndexKey::Column("body".into()),
            descending: false,
            opclass: opclass.map(|class| class.parse().expect("operator class")),
            collation: None,
            opclass_parameters: Default::default(),
        }
    }

    fn indexed(class: &str) -> Schema {
        let mut table = pbps_model::Table::default();
        table.indexes.insert(
            "i".into(),
            pbps_model::Index {
                columns: vec![index_column(Some(class))],
                include: Vec::new(),
                unique: false,
                filter: None,
                method: Default::default(),
                storage_parameters: Default::default(),
                filegroup: None,
            },
        );
        one_table(table)
    }

    fn excluding(operator: pbps_model::OperatorRef) -> Schema {
        let mut table = pbps_model::Table::default();
        table.exclude.insert(
            "x".into(),
            pbps_model::ExclusionConstraint {
                method: pbps_model::IndexMethod::Gist,
                keys: vec![pbps_model::ExclusionKey {
                    key: index_column(None),
                    operator,
                }],
                include: Vec::new(),
                filter: None,
                storage_parameters: Default::default(),
                timing: pbps_model::ExclusionTiming::Immediate,
            },
        );
        one_table(table)
    }

    /// What a seal of both sides reads: an empty base, and a desired schema with
    /// the changes that create its table.
    struct Sides {
        desired: Schema,
        ids: IdsFile,
        changes: ChangeSet,
    }

    fn creating(desired: Schema) -> Sides {
        let changes = ChangeSet {
            changes: desired
                .tables
                .iter()
                .map(|(name, table)| {
                    PlannedChange::new(Change::Table(TableChange::CreateTable {
                        uid: pbps_model::Uid::derived(UidKind::Table, "app.t", 0),
                        name: name.clone(),
                        table: Box::new(table.clone()),
                        beside_default: None,
                        moves_at_most: None,
                    }))
                })
                .collect(),
        };
        let ids = crate::plan_fixture::ids(&changes);
        Sides {
            desired,
            ids,
            changes,
        }
    }

    /// Sides that between them hold everything a seal could read.
    fn everything() -> [Sides; 4] {
        [
            creating(Schema::default()),
            creating(referencing()),
            creating(indexed("ext.trgm_ops")),
            creating(declaring()),
        ]
    }

    fn refusal<T>(result: anyhow::Result<T>) -> String {
        match result {
            Ok(_) => panic!("the seal must refuse"),
            Err(error) => error.to_string(),
        }
    }

    fn nothing(sealed: &SealedPrerequisites) -> bool {
        sealed.pins == Prerequisites::default() && sealed.input_roots.is_empty()
    }

    fn at_bootstrap<E: Features>(
        dialect: &E,
        conn: &mut Conn,
        sides: &Sides,
        trusted: &BTreeSet<RoleName>,
        pin: bool,
    ) -> anyhow::Result<SealedPrerequisites> {
        now(seal_prerequisites(
            dialect,
            conn,
            &sides.desired,
            &sides.changes,
            trusted,
            pin,
        ))
    }

    fn for_declarations<E: Features>(
        dialect: &E,
        conn: &mut Conn,
        sides: &Sides,
        trusted: &BTreeSet<RoleName>,
        pin: bool,
    ) -> anyhow::Result<bool> {
        now(seal_declared_type_pins(
            dialect,
            conn,
            &sides.desired,
            trusted,
            pin,
        ))
    }

    fn for_review<E: Features>(
        dialect: &E,
        conn: &mut Conn,
        sides: &Sides,
        trusted: &BTreeSet<RoleName>,
        pin: bool,
    ) -> anyhow::Result<bool> {
        let empty = Schema::default();
        now(seal_plan_type_review(
            dialect,
            conn,
            pbps_diff::Side {
                schema: &empty,
                ids: &sides.ids,
            },
            pbps_diff::Side {
                schema: &sides.desired,
                ids: &sides.ids,
            },
            &sides.changes,
            trusted,
            pin,
        ))
    }

    fn for_the_saved_plan<E: Features>(
        dialect: &E,
        conn: &mut Conn,
        sides: &Sides,
        trusted: &BTreeSet<RoleName>,
        pin: bool,
    ) -> anyhow::Result<SealedPrerequisites> {
        let empty = Schema::default();
        now(seal_plan_prerequisites(
            dialect,
            conn,
            pbps_diff::Side {
                schema: &empty,
                ids: &sides.ids,
            },
            pbps_diff::Side {
                schema: &sides.desired,
                ids: &sides.ids,
            },
            &sides.changes,
            trusted,
            pin,
        ))
    }

    fn type_pin(kind: &str, provider: Option<TypeProvider>) -> TypePin {
        TypePin {
            schema: "ext".into(),
            name: "citext".into(),
            oid: 0,
            kind: kind.into(),
            digest: String::new(),
            provider,
        }
    }

    fn class_pin(planned: bool, provider: Option<TypeProvider>) -> ProviderPin {
        ProviderPin {
            kind: ProviderKind::Class,
            schema: "ext".into(),
            name: "citext_ops".into(),
            method: "btree".into(),
            oid: 0,
            digest: String::new(),
            planned,
            provider,
        }
    }

    fn from_citext() -> Option<TypeProvider> {
        Some(TypeProvider {
            extension: "citext".into(),
            version: "1.6".into(),
            moved_to: None,
        })
    }

    fn package() -> Extension {
        Extension {
            schema: "ext".into(),
            version: "1.6".into(),
        }
    }

    fn manifest(members: Vec<ProviderMember>) -> ExtensionProvider {
        ExtensionProvider {
            definition: package(),
            requires: Default::default(),
            members: members.into_iter().collect(),
        }
    }

    /// The evidence of a plan that creates `citext` with `members`.
    fn created(members: Vec<ProviderMember>) -> ExtensionPin {
        ExtensionPin {
            uid: "e_aaaaaa".parse().expect("uid"),
            name: "citext".into(),
            definition: package(),
            manifest: manifest(members),
        }
    }

    fn changed() -> ExtensionChangePin {
        ExtensionChangePin {
            uid: "e_aaaaaa".parse().expect("uid"),
            name: "citext".into(),
            from: package(),
            to: package(),
            path: Vec::new(),
            before: manifest(Vec::new()),
            after: manifest(Vec::new()),
            routines: Default::default(),
        }
    }

    fn member(class: &str, names: &[&str]) -> ProviderMember {
        ProviderMember {
            class: class.into(),
            names: names.iter().map(|name| (*name).into()).collect(),
            args: Vec::new(),
        }
    }

    /// Each kind of evidence a plan can hold, alone.
    fn assert_refuses_any_evidence<E: Features>(dialect: &E) {
        prove_plan_pins(dialect, &[], &[], &[], &[]).expect("nothing to prove");
        let expected = format!(
            "{} has no step that proves the pins a plan holds against its packages",
            dialect.name()
        );
        let refused = [
            prove_plan_pins(dialect, &[type_pin("enum", None)], &[], &[], &[]),
            prove_plan_pins(dialect, &[], &[class_pin(false, None)], &[], &[]),
            prove_plan_pins(dialect, &[], &[], &[created(Vec::new())], &[]),
            prove_plan_pins(dialect, &[], &[], &[], &[changed()]),
        ];
        for result in refused {
            assert_eq!(result, Err(expected.clone()));
        }
    }

    /// Runs the plan seal's position for a project whose `pbps.yml` adds
    /// `settings`. `baseline` and `written` are the schemas of the two sides the
    /// seal reads; every other side of the frame references a type, so a
    /// position that read one of those would be refused where the engine cannot
    /// seal it. With `reviewed`, a site left one routine for review, which the
    /// routine seal after the prerequisites has to read from the target.
    fn seal_facts<E: PlanSession>(
        dialect: &E,
        conn: &mut Conn,
        settings: &str,
        baseline: Schema,
        written: &Sides,
        reviewed: bool,
    ) -> anyhow::Result<SealedFacts> {
        let yaml = format!("dialect: {}\n{settings}", dialect.name());
        let project = pbps_config::Project {
            root: std::path::PathBuf::from("."),
            config: pbps_config::Config::parse(&yaml, std::path::Path::new("pbps.yml"))
                .expect("config"),
        };
        let target = crate::db::target_from_connection("unused.db", Driver::Sqlite);
        let other = referencing();
        let hints = pbps_model::Hints::default();
        let snapshot = StateSnapshot::new(
            StateKind::Baseline,
            dialect.name(),
            baseline,
            written.ids.clone(),
            "test",
        );
        let unread = pbps_diff::Side {
            schema: &other,
            ids: &written.ids,
        };
        let frame = Frame {
            label: "test.db",
            recorded: unread,
            written: pbps_diff::Side {
                schema: &written.desired,
                ids: &written.ids,
            },
            base: unread,
            declared: unread,
            hints: &hints,
            baseline: &snapshot,
        };
        let state = E::State::default();
        if reviewed {
            state.as_ref().review([1]);
        }
        now(dialect.seal_plan_facts(
            &state,
            conn,
            &project,
            &target,
            frame,
            &written.changes,
            &Default::default(),
        ))
    }

    #[test]
    fn only_postgres_seals_type_prerequisites() {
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
    fn postgres_seals_against_the_target_and_never_from_the_plan_alone() {
        let (_tmp, mut conn) = TempDb::create();
        let postgres = pbps_pg::Postgres::new();
        // The connection holds no PostgreSQL catalog. Whatever has something to
        // ask it, a trusted role or an external type or class, may not be
        // answered, and not by another engine's refusal of the settings.
        // The sides in `everything`: nothing declared, a referenced type, a
        // package's operator class, and types the project declares itself.
        for (sides, external) in everything().iter().zip([false, true, true, false]) {
            for (trusted, pin) in [(nobody(), false), (somebody(), true)] {
                let asks = external || !trusted.is_empty();
                let answers = [
                    at_bootstrap(&postgres, &mut conn, sides, &trusted, pin).map(drop),
                    for_declarations(&postgres, &mut conn, sides, &trusted, pin).map(drop),
                    for_review(&postgres, &mut conn, sides, &trusted, pin).map(drop),
                    for_the_saved_plan(&postgres, &mut conn, sides, &trusted, pin).map(drop),
                ];
                for answer in answers {
                    if !asks {
                        // Nothing to ask is nothing sent (DEC-3234.1).
                        answer.expect("no role and no external object");
                        continue;
                    }
                    let failure = refusal(answer);
                    assert!(!failure.contains("supported"), "{failure}");
                    assert!(!failure.contains("has no step"), "{failure}");
                }
            }
        }
    }

    #[test]
    fn postgres_proves_a_planned_pin_only_from_a_package_the_plan_brings() {
        let postgres = pbps_pg::Postgres::new();
        let prove = |types: &[TypePin], classes: &[ProviderPin], extensions: &[ExtensionPin]| {
            prove_plan_pins(&postgres, types, classes, extensions, &[])
        };
        let planned_type = type_pin("planned", from_citext());
        let planned_class = class_pin(true, from_citext());
        let brings_type = member("type", &["ext.citext"]);
        let brings_class = member("operator class", &["btree", "ext", "citext_ops"]);

        prove(&[], &[], &[]).expect("nothing to prove");
        // A pin that was read from the target needs no package.
        prove(&[type_pin("base", None)], &[class_pin(false, None)], &[])
            .expect("nothing is planned");
        let missing = prove(std::slice::from_ref(&planned_type), &[], &[]).unwrap_err();
        assert!(missing.contains("neither creates nor changes"), "{missing}");
        let missing = prove(&[], std::slice::from_ref(&planned_class), &[]).unwrap_err();
        assert!(missing.contains("operator class"), "{missing}");
        // The package has to list that member, not merely be created.
        let without = created(vec![brings_class.clone()]);
        let absent = prove(std::slice::from_ref(&planned_type), &[], &[without]).unwrap_err();
        assert!(absent.contains("is not a member"), "{absent}");
        let without = created(vec![brings_type.clone()]);
        let absent = prove(&[], std::slice::from_ref(&planned_class), &[without]).unwrap_err();
        assert!(absent.contains("is not a member"), "{absent}");
        prove(
            &[planned_type],
            &[planned_class],
            &[created(vec![brings_type, brings_class])],
        )
        .expect("the package brings both");
    }

    #[test]
    fn sql_server_refuses_trusted_roles_before_pinned_routines_at_every_seal() {
        let (_tmp, mut conn) = TempDb::create();
        let mssql = pbps_mssql::Mssql;
        let sides = creating(declaring());
        for (trusted, pin, expected) in [
            (somebody(), false, MSSQL_TRUSTED),
            (nobody(), true, MSSQL_PIN),
            (somebody(), true, MSSQL_TRUSTED),
        ] {
            let refusals = [
                refusal(at_bootstrap(&mssql, &mut conn, &sides, &trusted, pin)),
                refusal(for_declarations(&mssql, &mut conn, &sides, &trusted, pin)),
                refusal(for_review(&mssql, &mut conn, &sides, &trusted, pin)),
                refusal(for_the_saved_plan(&mssql, &mut conn, &sides, &trusted, pin)),
            ];
            for refused in refusals {
                assert_eq!(refused, expected);
            }
        }
    }

    #[test]
    fn sql_server_seals_nothing_when_neither_setting_is_used() {
        let (_tmp, mut conn) = TempDb::create();
        let mssql = pbps_mssql::Mssql;
        // What PostgreSQL would read, and SQLite refuse, asks nothing here.
        for sides in everything() {
            let sealed = at_bootstrap(&mssql, &mut conn, &sides, &nobody(), false);
            assert!(nothing(&sealed.expect("nothing to seal")));
            let review = for_declarations(&mssql, &mut conn, &sides, &nobody(), false);
            assert!(!review.expect("nothing to seal"));
            let review = for_review(&mssql, &mut conn, &sides, &nobody(), false);
            assert!(!review.expect("nothing to seal"));
            let sealed = for_the_saved_plan(&mssql, &mut conn, &sides, &nobody(), false);
            assert!(nothing(&sealed.expect("nothing to seal")));
        }
    }

    #[test]
    fn sql_server_passes_no_evidence_and_refuses_a_held_pin() {
        assert_refuses_any_evidence(&pbps_mssql::Mssql);
    }

    #[test]
    fn sqlite_bootstrap_refuses_the_settings_naming_the_product() {
        let (_tmp, mut conn) = TempDb::create();
        let sqlite = pbps_sqlite::dialect::Sqlite::default();
        // The settings come first, ahead of the declared type beside them.
        let sides = creating(declaring());
        for (trusted, pin, expected) in [
            (somebody(), false, SQLITE_BOOTSTRAP_TRUSTED),
            (nobody(), true, SQLITE_BOOTSTRAP_PIN),
            (somebody(), true, SQLITE_BOOTSTRAP_TRUSTED),
        ] {
            let refused = refusal(at_bootstrap(&sqlite, &mut conn, &sides, &trusted, pin));
            assert_eq!(refused, expected);
        }
    }

    #[test]
    fn sqlite_planning_refuses_the_settings_naming_the_dialect() {
        let (_tmp, mut conn) = TempDb::create();
        let sqlite = pbps_sqlite::dialect::Sqlite::default();
        // The settings come first, ahead of the reference beside them.
        let sides = creating(referencing());
        for (trusted, pin, expected) in [
            (somebody(), false, SQLITE_TRUSTED),
            (nobody(), true, SQLITE_PIN),
            (somebody(), true, SQLITE_TRUSTED),
        ] {
            let refusals = [
                refusal(for_declarations(&sqlite, &mut conn, &sides, &trusted, pin)),
                refusal(for_review(&sqlite, &mut conn, &sides, &trusted, pin)),
                refusal(for_the_saved_plan(
                    &sqlite, &mut conn, &sides, &trusted, pin,
                )),
            ];
            for refused in refusals {
                assert_eq!(refused, expected);
            }
        }
        for sides in everything() {
            let review = for_declarations(&sqlite, &mut conn, &sides, &nobody(), false);
            assert!(!review.expect("no setting to refuse"));
            let review = for_review(&sqlite, &mut conn, &sides, &nobody(), false);
            assert!(!review.expect("no setting to refuse"));
        }
    }

    #[test]
    fn sqlite_refuses_a_declared_type_at_bootstrap() {
        let (_tmp, mut conn) = TempDb::create();
        let sqlite = pbps_sqlite::dialect::Sqlite::default();
        let declared = creating(declaring());
        let refused = refusal(at_bootstrap(
            &sqlite,
            &mut conn,
            &declared,
            &nobody(),
            false,
        ));
        assert_eq!(refused, SQLITE_DECLARED);
        // A reference declares nothing, and is the dialect's to refuse.
        for sides in [creating(Schema::default()), creating(referencing())] {
            let sealed = at_bootstrap(&sqlite, &mut conn, &sides, &nobody(), false);
            assert!(nothing(&sealed.expect("no type is declared")));
        }
    }

    #[test]
    fn sqlite_refuses_to_seal_a_referenced_type_for_the_saved_plan() {
        let (_tmp, mut conn) = TempDb::create();
        let sqlite = pbps_sqlite::dialect::Sqlite::default();
        let sides = creating(referencing());
        let refused = refusal(for_the_saved_plan(
            &sqlite,
            &mut conn,
            &sides,
            &nobody(),
            false,
        ));
        assert_eq!(refused, SQLITE_REFERENCED);
        // Negative: a plan that references nothing pins nothing.
        let sealed = for_the_saved_plan(
            &sqlite,
            &mut conn,
            &creating(Schema::default()),
            &nobody(),
            false,
        );
        assert!(nothing(&sealed.expect("nothing is referenced")));
    }

    #[test]
    fn sqlite_refuses_to_seal_a_package_operator_class_and_not_the_engines_own() {
        let (_tmp, mut conn) = TempDb::create();
        let sqlite = pbps_sqlite::dialect::Sqlite::default();
        let packaged = pbps_model::OperatorRef::in_schema("ext", "&&").expect("operator");
        let own = pbps_model::OperatorRef::symbol("&&").expect("operator");
        // A package operator in an exclusion constraint is a use of its own.
        for schema in [indexed("ext.trgm_ops"), excluding(packaged)] {
            let sides = creating(schema);
            let refused = refusal(for_the_saved_plan(
                &sqlite,
                &mut conn,
                &sides,
                &nobody(),
                false,
            ));
            assert_eq!(refused, SQLITE_CLASSES);
        }
        // Negative: the method's own class and the engine's own operator name
        // no package.
        for schema in [indexed("text_ops"), excluding(own)] {
            let sides = creating(schema);
            let sealed = for_the_saved_plan(&sqlite, &mut conn, &sides, &nobody(), false);
            assert!(nothing(&sealed.expect("no package is named")));
        }
    }

    #[test]
    fn sqlite_passes_no_evidence_and_refuses_a_held_pin() {
        assert_refuses_any_evidence(&pbps_sqlite::dialect::Sqlite::default());
    }

    #[test]
    fn planning_positions_ask_the_feature_about_the_declarations() {
        fn position<E: PlanSession>(
            dialect: &E,
            conn: &mut Conn,
            trusted: &BTreeSet<RoleName>,
        ) -> anyhow::Result<()> {
            let mut state = E::State::default();
            now(dialect.seal_declared_type_pins(
                &mut state,
                conn,
                &Schema::default(),
                trusted,
                false,
            ))
        }

        let (_tmp, mut conn) = TempDb::create();
        let sqlite = pbps_sqlite::dialect::Sqlite::default();
        let refused = refusal(position(&sqlite, &mut conn, &somebody()));
        assert_eq!(refused, SQLITE_TRUSTED);
        position(&sqlite, &mut conn, &nobody()).expect("no setting is used");
        let refused = refusal(position(&pbps_mssql::Mssql, &mut conn, &somebody()));
        assert_eq!(refused, MSSQL_TRUSTED);
        position(&pbps_mssql::Mssql, &mut conn, &nobody()).expect("no setting is used");
        // PostgreSQL's seal reads the target, which this connection is not, and
        // sends nothing when there is no role and no type to ask about.
        let postgres = pbps_pg::Postgres::new();
        position(&postgres, &mut conn, &somebody()).expect_err("the role was not read");
        position(&postgres, &mut conn, &nobody()).expect("nothing to ask");
    }

    #[test]
    fn the_plan_seal_refuses_a_prerequisite_before_it_seals_a_routine() {
        fn check<E: PlanSession>(dialect: &E, settings: &str, expected: &str) {
            let (_tmp, mut conn) = TempDb::create();
            let empty = creating(Schema::default());
            // With a routine left to seal, which would fail on this target, the
            // prerequisite is still the refusal.
            for reviewed in [false, true] {
                let refused = refusal(seal_facts(
                    dialect,
                    &mut conn,
                    settings,
                    Schema::default(),
                    &empty,
                    reviewed,
                ));
                assert_eq!(refused, expected);
            }
            // Negative: nothing to refuse seals no fact, and goes on to read the
            // routine a site left.
            let facts = seal_facts(dialect, &mut conn, "", Schema::default(), &empty, false)
                .expect("nothing to seal");
            assert!(facts.type_pins.is_empty() && facts.provider_pins.is_empty());
            assert!(facts.reviewed.0.is_empty() && facts.reviewed.1.is_none());
            assert!(facts.routine_pins.is_none());
            let unread = refusal(seal_facts(
                dialect,
                &mut conn,
                "",
                Schema::default(),
                &empty,
                true,
            ));
            assert_ne!(unread, expected);
        }

        check(
            &pbps_sqlite::dialect::Sqlite::default(),
            "trusted_roles: [reporting]\n",
            SQLITE_TRUSTED,
        );
        check(
            &pbps_sqlite::dialect::Sqlite::default(),
            "pin_type_routines: true\n",
            SQLITE_PIN,
        );
        check(
            &pbps_mssql::Mssql,
            "trusted_roles: [reporting]\n",
            MSSQL_TRUSTED,
        );
        check(&pbps_mssql::Mssql, "pin_type_routines: true\n", MSSQL_PIN);

        // PostgreSQL's prerequisites fail on this target before the position
        // reaches the routines.
        let (_tmp, mut conn) = TempDb::create();
        let failed = refusal(seal_facts(
            &pbps_pg::Postgres::new(),
            &mut conn,
            "trusted_roles: [reporting]\n",
            Schema::default(),
            &creating(Schema::default()),
            true,
        ));
        assert!(!failed.contains(ROUTINE_PINS), "{failed}");
    }

    #[test]
    fn the_plan_seal_reads_the_recorded_baseline_and_the_written_declarations() {
        let (_tmp, mut conn) = TempDb::create();
        let sqlite = pbps_sqlite::dialect::Sqlite::default();
        let empty = creating(Schema::default());
        let written = creating(referencing());
        for (baseline, sides) in [(referencing(), &empty), (Schema::default(), &written)] {
            let refused = refusal(seal_facts(&sqlite, &mut conn, "", baseline, sides, false));
            assert_eq!(refused, SQLITE_REFERENCED);
        }
        // Negative: `seal_facts` puts a reference on every other side.
        seal_facts(&sqlite, &mut conn, "", Schema::default(), &empty, false)
            .expect("neither side read references a type");
    }
}
