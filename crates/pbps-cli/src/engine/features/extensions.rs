//! Connected package prerequisites, planning facts, and apply checks (DEC-2798.24).

use std::collections::{BTreeMap, BTreeSet};

use pbps_cli::resolver::server::PlanningDialect;
use pbps_db::{Conn, DbError};
use pbps_model::{
    ChangeSet, Extension, ExtensionProvider, Hints, IdsFile, ObjectLocalName, Schema,
};

use super::Features;
use crate::engine::ExtensionSeals;
use crate::rehearsal::connected::Manifests;

/// Whether engine `E` has packages to read and seal.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) const fn is_present<E: Features>() -> bool {
    <E::Extensions as Feature<E>>::PRESENT
}

/// Connected reads for the packages a plan relies on or changes.
#[allow(async_fn_in_trait)]
pub(crate) trait Feature<E: crate::emission::Engine + PlanningDialect> {
    const PRESENT: bool;

    /// The problems with the package state a scratch baseline would assume, one
    /// sentence each (empty when it holds exactly what `required` names). A
    /// scratch baseline may assume only package state the scratch actually
    /// holds. Neutral code refuses with all of them, joined.
    ///
    /// Required: whether an engine has packages at all is a fact about it, and
    /// an empty answer from an engine that was never asked would let a scratch
    /// stand in for a target whose packages it does not hold.
    async fn extension_prerequisites(
        dialect: &E,
        conn: &mut Conn,
        required: &BTreeMap<ObjectLocalName, Extension>,
    ) -> anyhow::Result<Vec<String>>;

    /// The sealed evidence of each package change the plan makes: the
    /// manifests the rehearsal read, the versions an update walks, and what a
    /// drop reaches (DEC-2447.6, DEC-2447.10). Reads the target and consumes the
    /// manifests, since a create the rehearsal did not capture is refused.
    ///
    /// Nothing when the plan changes no package; refuses when it does and the
    /// engine has no packages.
    async fn extension_seals(
        dialect: &E,
        conn: &mut Conn,
        changes: &ChangeSet,
        manifests: Manifests,
        declared: &Schema,
        ids: &IdsFile,
    ) -> anyhow::Result<ExtensionSeals>;

    /// Reads requirements, update paths, and moves before the text search read.
    async fn read_create_update_move_hints(
        dialect: &E,
        conn: &mut Conn,
        base: &Schema,
        declared: &Schema,
        recorded_ids: &IdsFile,
        resolved_ids: &IdsFile,
        hints: &mut Hints,
    ) -> anyhow::Result<()>;

    /// Reads drop facts after the text search read.
    async fn read_drop_hints(
        dialect: &E,
        conn: &mut Conn,
        base: &Schema,
        declared: &Schema,
        recorded_ids: &IdsFile,
        resolved_ids: &IdsFile,
        hints: &mut Hints,
    ) -> anyhow::Result<()>;
}

/// Dispatches [`Feature::extension_prerequisites`] from a concrete `dialect` value.
pub(crate) async fn extension_prerequisites<E: Features>(
    dialect: &E,
    conn: &mut Conn,
    required: &BTreeMap<ObjectLocalName, Extension>,
) -> anyhow::Result<Vec<String>> {
    E::Extensions::extension_prerequisites(dialect, conn, required).await
}

/// Dispatches [`Feature::extension_seals`] from a concrete `dialect` value.
pub(crate) async fn extension_seals<E: Features>(
    dialect: &E,
    conn: &mut Conn,
    changes: &ChangeSet,
    manifests: Manifests,
    declared: &Schema,
    ids: &IdsFile,
) -> anyhow::Result<ExtensionSeals> {
    E::Extensions::extension_seals(dialect, conn, changes, manifests, declared, ids).await
}

/// Dispatches the package reads before the text search read.
pub(crate) async fn read_create_update_move_hints<E: Features>(
    dialect: &E,
    conn: &mut Conn,
    base: &Schema,
    declared: &Schema,
    recorded_ids: &IdsFile,
    resolved_ids: &IdsFile,
    hints: &mut Hints,
) -> anyhow::Result<()> {
    E::Extensions::read_create_update_move_hints(
        dialect,
        conn,
        base,
        declared,
        recorded_ids,
        resolved_ids,
        hints,
    )
    .await
}

/// Dispatches the package drop read after the text search read.
pub(crate) async fn read_drop_hints<E: Features>(
    dialect: &E,
    conn: &mut Conn,
    base: &Schema,
    declared: &Schema,
    recorded_ids: &IdsFile,
    resolved_ids: &IdsFile,
    hints: &mut Hints,
) -> anyhow::Result<()> {
    E::Extensions::read_drop_hints(
        dialect,
        conn,
        base,
        declared,
        recorded_ids,
        resolved_ids,
        hints,
    )
    .await
}

/// Engines without packages accept an empty requirement and no package changes.
pub(crate) struct Absent;

impl<E: crate::emission::Engine + PlanningDialect> Feature<E> for Absent {
    const PRESENT: bool = false;

    async fn extension_prerequisites(
        _dialect: &E,
        _conn: &mut Conn,
        required: &BTreeMap<ObjectLocalName, Extension>,
    ) -> anyhow::Result<Vec<String>> {
        anyhow::ensure!(
            required.is_empty(),
            "PostgreSQL extension prerequisites are unsupported on {}",
            E::NAME
        );
        Ok(Vec::new())
    }

    async fn extension_seals(
        dialect: &E,
        _conn: &mut Conn,
        changes: &ChangeSet,
        _manifests: Manifests,
        _declared: &Schema,
        _ids: &IdsFile,
    ) -> anyhow::Result<ExtensionSeals> {
        let engine = dialect.name();
        anyhow::ensure!(
            !changes
                .changes
                .iter()
                .any(|p| matches!(p.change, pbps_model::Change::Extension(_))),
            "{engine} has no step that seals the packages a plan creates, updates, moves or drops"
        );
        Ok(ExtensionSeals::default())
    }

    async fn read_create_update_move_hints(
        _dialect: &E,
        _conn: &mut Conn,
        _base: &Schema,
        _declared: &Schema,
        _recorded_ids: &IdsFile,
        _resolved_ids: &IdsFile,
        _hints: &mut Hints,
    ) -> anyhow::Result<()> {
        Ok(())
    }

    async fn read_drop_hints(
        _dialect: &E,
        _conn: &mut Conn,
        _base: &Schema,
        _declared: &Schema,
        _recorded_ids: &IdsFile,
        _resolved_ids: &IdsFile,
        _hints: &mut Hints,
    ) -> anyhow::Result<()> {
        Ok(())
    }
}

/// PostgreSQL reads and seals package state.
pub(crate) struct Postgres;

impl Feature<pbps_pg::Postgres> for Postgres {
    const PRESENT: bool = true;

    async fn extension_prerequisites(
        _dialect: &pbps_pg::Postgres,
        conn: &mut Conn,
        required: &BTreeMap<ObjectLocalName, Extension>,
    ) -> anyhow::Result<Vec<String>> {
        Ok(pbps_pg::resolver::scratch::extension_prerequisites(conn, required).await?)
    }

    async fn extension_seals(
        _dialect: &pbps_pg::Postgres,
        conn: &mut Conn,
        changes: &ChangeSet,
        manifests: Manifests,
        declared: &Schema,
        ids: &IdsFile,
    ) -> anyhow::Result<ExtensionSeals> {
        let change_pins =
            crate::deploy::extension_change_pins(conn, changes, &manifests, declared).await?;
        let pins = crate::deploy::extension_pins(changes, manifests, declared, ids)?;
        let drops = crate::deploy::extension_drop_pins(conn, changes).await?;
        Ok(ExtensionSeals {
            changes: change_pins,
            pins,
            drops,
        })
    }

    async fn read_create_update_move_hints(
        _dialect: &pbps_pg::Postgres,
        conn: &mut Conn,
        base: &Schema,
        declared: &Schema,
        recorded_ids: &IdsFile,
        resolved_ids: &IdsFile,
        hints: &mut Hints,
    ) -> anyhow::Result<()> {
        hints.extension_requires =
            crate::deploy::extension_creates(conn, base, declared, resolved_ids).await?;
        hints.extension_updates =
            crate::deploy::extension_update_facts(conn, base, declared, recorded_ids, resolved_ids)
                .await?;
        hints.extension_moves =
            crate::deploy::extension_move_facts(conn, base, declared, recorded_ids, resolved_ids)
                .await?;
        Ok(())
    }

    async fn read_drop_hints(
        _dialect: &pbps_pg::Postgres,
        conn: &mut Conn,
        base: &Schema,
        declared: &Schema,
        recorded_ids: &IdsFile,
        resolved_ids: &IdsFile,
        hints: &mut Hints,
    ) -> anyhow::Result<()> {
        hints.extension_drops = crate::deploy::extension_drop_facts(
            conn,
            &crate::deploy::retired_extensions(base, declared, recorded_ids, resolved_ids),
        )
        .await?;
        Ok(())
    }
}

// The package gates reached from the statement hooks and opening checks
// already use PostgreSQL's provider. Comparisons and refusal wording stay at
// the existing CLI positions (DEC-2447.6, DEC-2447.8, DEC-2447.10).
impl Postgres {
    pub(crate) async fn vet_before_change(
        conn: &mut Conn,
        name: &str,
        pin: &pbps_model::ExtensionChangePin,
        from: &Extension,
        moving: bool,
    ) -> Result<(), DbError> {
        pbps_pg::extension_provider::vet_before_change(conn, name, pin, from, moving).await
    }

    pub(crate) async fn confirm_changed(
        conn: &mut Conn,
        name: &str,
        pin: &pbps_model::ExtensionChangePin,
        moving: bool,
    ) -> Result<(), DbError> {
        pbps_pg::extension_provider::confirm_changed(conn, name, pin, moving).await
    }

    pub(crate) async fn vet(
        conn: &mut Conn,
        name: &str,
        expected: &ExtensionProvider,
    ) -> Result<(), DbError> {
        pbps_pg::extension_provider::vet(conn, name, expected).await
    }

    pub(crate) async fn vet_before_drop(
        conn: &mut Conn,
        name: &str,
        pin: &pbps_model::ExtensionDropPin,
    ) -> Result<(), DbError> {
        pbps_pg::extension_provider::vet_before_drop(conn, name, pin).await
    }

    pub(crate) async fn confirm_dropped(conn: &mut Conn, name: &str) -> Result<(), DbError> {
        pbps_pg::extension_provider::confirm_dropped(conn, name).await
    }

    pub(crate) async fn drop_problems(
        conn: &mut Conn,
        names: &BTreeSet<String>,
    ) -> Result<Vec<String>, DbError> {
        pbps_pg::extension_provider::drop_problems(conn, names).await
    }

    pub(crate) async fn installed(conn: &mut Conn) -> Result<BTreeMap<String, Extension>, DbError> {
        pbps_pg::extension_provider::installed(conn).await
    }

    pub(crate) async fn update_problems(
        conn: &mut Conn,
        updates: &BTreeMap<String, (Extension, Extension)>,
        creating: &BTreeMap<String, Extension>,
    ) -> Result<Vec<String>, DbError> {
        pbps_pg::extension_provider::update_problems(conn, updates, creating).await
    }

    pub(crate) async fn move_problems(
        conn: &mut Conn,
        moves: &BTreeMap<String, (Extension, Extension)>,
        updating: &BTreeSet<String>,
    ) -> Result<Vec<String>, DbError> {
        pbps_pg::extension_provider::move_problems(conn, moves, updating).await
    }

    pub(crate) async fn target(
        conn: &mut Conn,
    ) -> Result<pbps_pg::extension_provider::Target, DbError> {
        pbps_pg::extension_provider::target(conn).await
    }

    pub(crate) fn create_problems(
        target: &pbps_pg::extension_provider::Target,
        name: &str,
        wanted: &Extension,
        pinned: &BTreeMap<String, Extension>,
    ) -> Vec<String> {
        pbps_pg::extension_provider::create_problems(target, name, wanted, pinned)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::plan_session::sqlite::test_support::{TempDb, now};
    use pbps_model::{Change, ExtensionChange, PlannedChange, Uid, UidKind};

    #[test]
    fn only_postgres_has_extensions() {
        assert!(is_present::<pbps_pg::Postgres>());
        assert!(!is_present::<pbps_mssql::Mssql>());
        assert!(!is_present::<pbps_sqlite::dialect::Sqlite>());
    }

    fn cube() -> Extension {
        Extension {
            schema: "public".into(),
            version: "1".into(),
        }
    }

    fn drop_cube() -> ChangeSet {
        ChangeSet {
            changes: vec![PlannedChange::new(Change::Extension(
                ExtensionChange::DropExtension {
                    uid: Uid::derived(UidKind::Extension, "cube", 0),
                    name: "cube".into(),
                    definition: cube(),
                    requirers: Default::default(),
                    releases: Default::default(),
                    index_releases: Default::default(),
                    search_releases: Default::default(),
                },
            ))],
        }
    }

    fn seal<E: Features>(
        dialect: &E,
        conn: &mut Conn,
        changes: &ChangeSet,
    ) -> anyhow::Result<ExtensionSeals> {
        now(extension_seals(
            dialect,
            conn,
            changes,
            Manifests::default(),
            &Schema::default(),
            &IdsFile::default(),
        ))
    }

    fn check_absent_accepts_no_packages<E: Features>(dialect: &E, conn: &mut Conn) {
        assert!(
            now(extension_prerequisites(dialect, conn, &BTreeMap::new()))
                .expect("nothing is required")
                .is_empty()
        );
        let seals = seal(dialect, conn, &ChangeSet::default()).expect("no package changes");
        assert!(seals.changes.is_empty());
        assert!(seals.pins.is_empty());
        assert!(seals.drops.is_empty());
    }

    #[test]
    fn absent_accepts_a_plan_with_no_packages() {
        let (_tmp, mut conn) = TempDb::create();
        check_absent_accepts_no_packages(&pbps_mssql::Mssql, &mut conn);
        check_absent_accepts_no_packages(&pbps_sqlite::dialect::Sqlite::default(), &mut conn);
    }

    #[test]
    fn absent_refuses_extension_prerequisites_naming_the_engine() {
        let (_tmp, mut conn) = TempDb::create();
        let required = BTreeMap::from([("cube".into(), cube())]);
        let mssql = now(extension_prerequisites(
            &pbps_mssql::Mssql,
            &mut conn,
            &required,
        ))
        .expect_err("SQL Server must refuse");
        let sqlite = now(extension_prerequisites(
            &pbps_sqlite::dialect::Sqlite::default(),
            &mut conn,
            &required,
        ))
        .expect_err("SQLite must refuse");
        assert_eq!(
            mssql.to_string(),
            "PostgreSQL extension prerequisites are unsupported on SQL Server"
        );
        assert_eq!(
            sqlite.to_string(),
            "PostgreSQL extension prerequisites are unsupported on SQLite"
        );
    }

    #[test]
    fn absent_refuses_sealing_a_package_change_naming_the_engine() {
        let (_tmp, mut conn) = TempDb::create();
        let changes = drop_cube();
        let mssql =
            seal(&pbps_mssql::Mssql, &mut conn, &changes).expect_err("SQL Server must refuse");
        let sqlite = seal(
            &pbps_sqlite::dialect::Sqlite::default(),
            &mut conn,
            &changes,
        )
        .expect_err("SQLite must refuse");
        assert_eq!(
            mssql.to_string(),
            "mssql has no step that seals the packages a plan creates, updates, moves or drops"
        );
        assert_eq!(
            sqlite.to_string(),
            "sqlite has no step that seals the packages a plan creates, updates, moves or drops"
        );
    }

    #[test]
    fn postgres_refuses_to_seal_a_create_without_its_rehearsed_manifest() {
        let (_tmp, mut conn) = TempDb::create();
        let changes = ChangeSet {
            changes: vec![PlannedChange::new(Change::Extension(
                ExtensionChange::CreateExtension {
                    uid: Uid::derived(UidKind::Extension, "cube", 0),
                    name: "cube".into(),
                    definition: cube(),
                    requires: Default::default(),
                },
            ))],
        };
        let error = seal(&pbps_pg::Postgres::new(), &mut conn, &changes)
            .expect_err("a package must have a rehearsed manifest");
        assert_eq!(
            error.to_string(),
            "the rehearsal read no members for extension `cube`, so the plan cannot pin it"
        );
    }
}
