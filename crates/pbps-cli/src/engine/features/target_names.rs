//! Which names a connected plan's target already holds (DEC-2798.45).
//!
//! Three questions. `plan --db` asks, from the inventory it has just read,
//! whether a name the plan creates is already in use outside what the project
//! records, before the planning transaction opens. Bootstrap asks two of the
//! target before it writes a script: what holds the names an unnamed key's
//! index could take, and whether a literal read as naming a later relation
//! already resolves to one. The callers stay where they are.
//!
//! [`Postgres`] answers all three. It also holds the namespace read that the
//! catalog-name position makes inside the planning transaction
//! (`refuse_created_name_occupants`), which only PostgreSQL's position calls:
//! what it read is returned as [`NameFacts`] for that session to keep.
//! [`Mssql`] and [`Sqlite`] accept the first question, because each asks about
//! the names later in its plan, and refuse the other two in [`Absent`]'s words.
//! [`Absent`] is for an engine with no step: it refuses a plan that creates a
//! name, and both later-name questions.

use pbps_cli::resolver::server::PlanningDialect;
use pbps_db::Conn;
use pbps_db::catalog::LimitationTarget;
use pbps_dialect::Dialect as _;
use pbps_diff::order::PlanningPlan;
use pbps_model::{ChangeSet, TableName};

use super::Features;
use crate::dependents::{KeyNameHolder, LaterName};
use crate::engine::{NameFacts, Planned};

/// Whether engine `E` reads its target's names through this module. An engine
/// that asks about them elsewhere in its plan, or refuses the question, does
/// not.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) const fn is_present<E: Features>() -> bool {
    <E::TargetNames as Feature<E>>::PRESENT
}

/// Asking which names the target already holds.
#[allow(async_fn_in_trait)]
pub(crate) trait Feature<E: crate::emission::Engine + PlanningDialect> {
    const PRESENT: bool;

    /// Refuses a name this plan creates that the target already uses outside
    /// what the project records (#316, #320, #323, DEC-316.1). Asked before
    /// anything is checked against the plan, and before the planning
    /// transaction opens.
    ///
    /// An engine that asks it later, with the passes that order the plan,
    /// answers that nothing is refused here (SQL Server, #1077).
    fn refuse_occupied_relation_names(
        dialect: &E,
        changes: &ChangeSet,
        scoped: &pbps_diff::Scoped,
        unreadable: &[(LimitationTarget, String)],
        unmanaged_relations: &[TableName],
        label: &str,
    ) -> anyhow::Result<()>;

    /// What holds the names the unnamed keys of `prefixes` could take, in the
    /// key's schema and in any schema a later partition may be in (#1619,
    /// #1645). Bootstrap asks it of the target before it writes a script, to
    /// judge a literal that names a relation created only after it; the
    /// schedule of a connected plan asks the same of the same catalog. Neutral
    /// code judges the answer.
    ///
    /// Refuses when the engine has no step for it: an answer of "nothing holds
    /// them" from an engine that was never asked would let an index be named
    /// after a name the database already holds.
    async fn key_name_holders(
        dialect: &E,
        conn: &mut Conn,
        prefixes: &[(String, String)],
    ) -> anyhow::Result<Vec<KeyNameHolder>>;

    /// Whether a literal read as naming a later relation already resolves to
    /// one on the target, searching its schemas in order as the write path
    /// would (#1589). Refuses when the engine has no step for it, for the
    /// reason of [`Self::key_name_holders`].
    async fn later_name_resolves(
        dialect: &E,
        conn: &mut Conn,
        name: &LaterName,
    ) -> anyhow::Result<bool>;
}

/// Dispatches [`Feature::refuse_occupied_relation_names`] from a concrete `dialect` value.
pub(crate) fn refuse_occupied_relation_names<E: Features>(
    dialect: &E,
    changes: &ChangeSet,
    scoped: &pbps_diff::Scoped,
    unreadable: &[(LimitationTarget, String)],
    unmanaged_relations: &[TableName],
    label: &str,
) -> anyhow::Result<()> {
    E::TargetNames::refuse_occupied_relation_names(
        dialect,
        changes,
        scoped,
        unreadable,
        unmanaged_relations,
        label,
    )
}

/// Dispatches [`Feature::key_name_holders`] from a concrete `dialect` value.
pub(crate) async fn key_name_holders<E: Features>(
    dialect: &E,
    conn: &mut Conn,
    prefixes: &[(String, String)],
) -> anyhow::Result<Vec<KeyNameHolder>> {
    E::TargetNames::key_name_holders(dialect, conn, prefixes).await
}

/// Dispatches [`Feature::later_name_resolves`] from a concrete `dialect` value.
pub(crate) async fn later_name_resolves<E: Features>(
    dialect: &E,
    conn: &mut Conn,
    name: &LaterName,
) -> anyhow::Result<bool> {
    E::TargetNames::later_name_resolves(dialect, conn, name).await
}

/// Zero-size marker for engines with no step that asks their target's names.
/// Its answers are the removed provided methods'.
#[allow(dead_code, reason = "available for engines that use the shared answer")]
pub(crate) struct Absent;

impl Absent {
    /// What the namespace check reads: a table or view it creates, an index it
    /// names, and any other module it creates (a routine or trigger is
    /// compared with the unreadable modules, not only the relations).
    pub(in crate::engine) fn occupied_relation_names(
        engine: &str,
        changes: &ChangeSet,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            crate::deploy::created_relation_names(changes).is_empty()
                && !changes.changes.iter().any(|p| matches!(
                    p.change,
                    pbps_model::Change::Module(pbps_model::ModuleChange::CreateModule { .. })
                )),
            "{engine} has no step that checks whether a name this plan creates is already in use"
        );
        Ok(())
    }

    /// Only PostgreSQL names an unnamed key's index after what its schema
    /// holds, and resolves a literal along a search path.
    pub(in crate::engine) fn later_relation_question<T>(engine: &str) -> anyhow::Result<T> {
        anyhow::bail!(
            "{engine} has no step that asks what holds key names or whether a relation already \
             resolves on the target"
        )
    }
}

impl<E: crate::emission::Engine + PlanningDialect> Feature<E> for Absent {
    const PRESENT: bool = false;

    /// Neutral when the plan creates no relation name and no module; refuses
    /// when it does, naming the dialect.
    fn refuse_occupied_relation_names(
        dialect: &E,
        changes: &ChangeSet,
        _scoped: &pbps_diff::Scoped,
        _unreadable: &[(LimitationTarget, String)],
        _unmanaged_relations: &[TableName],
        _label: &str,
    ) -> anyhow::Result<()> {
        Self::occupied_relation_names(dialect.name(), changes)
    }

    /// Refuses, naming the dialect.
    async fn key_name_holders(
        dialect: &E,
        _conn: &mut Conn,
        _prefixes: &[(String, String)],
    ) -> anyhow::Result<Vec<KeyNameHolder>> {
        Self::later_relation_question(dialect.name())
    }

    /// Refuses, in the same words.
    async fn later_name_resolves(
        dialect: &E,
        _conn: &mut Conn,
        _name: &LaterName,
    ) -> anyhow::Result<bool> {
        Self::later_relation_question(dialect.name())
    }
}

impl From<pbps_pg::catalog::KeyNameHolder> for crate::dependents::KeyNameHolder {
    fn from(held: pbps_pg::catalog::KeyNameHolder) -> Self {
        let pbps_pg::catalog::KeyNameHolder {
            name,
            owner,
            primary_key,
            constraint,
            trigger,
            parent_trigger,
            clones_to_partitions,
        } = held;
        Self {
            name,
            owner,
            primary_key,
            constraint,
            trigger,
            parent_trigger,
            clones_to_partitions,
        }
    }
}

/// PostgreSQL reads its relation and type namespaces.
pub(crate) struct Postgres;

impl Postgres {
    /// Refuses a name this plan creates that a PostgreSQL relation-namespace
    /// entry outside the catalog inventory already holds (#951). SQL Server's
    /// `sys.objects` walk also orders the plan, so it runs after every pass that
    /// changes the plan:
    /// [`order_created_object_names`](crate::engine::plan_session::mssql::order_created_object_names).
    /// On PostgreSQL it first orders a cross-schema rename after the rename
    /// that moves a carried object's holder away (#1767, DEC-1957.2). What it
    /// read is returned, for [`NameFacts::order_and_refuse`] again once the
    /// module passes, which may plan the revision afresh in the differ's order,
    /// have run.
    /// Type occupants are retained here and refused only by that settled replay.
    #[allow(clippy::wildcard_enum_match_arm)] // Only type creators/renames add pg_type queries.
    pub(in crate::engine) async fn refuse_created_name_occupants<S: Clone>(
        conn: &mut Conn,
        cs: &mut PlanningPlan<S>,
        label: &str,
        plan: Planned<'_>,
    ) -> anyhow::Result<NameFacts> {
        // The names it creates, and those its table renames take on
        // their way (#1785 review).
        let mut asked = crate::deploy::created_relation_names(cs);
        asked.extend(crate::deploy::rename_claims(cs));
        let mut owners = crate::deploy::transferred_tables(cs);
        let mut detach_releases = std::collections::BTreeMap::new();
        let mut detach_retained = std::collections::BTreeMap::new();
        for change in &cs.changes {
            if let pbps_model::Change::Partition(pbps_model::PartitionChange::DetachPartition {
                uid,
                parent,
                names,
                ..
            }) = &change.change
            {
                let Some(table) = plan.base.ids.tables.get(uid) else {
                    continue;
                };
                owners.push(table.clone());
                let Some(parent) = plan
                    .desired
                    .ids
                    .tables
                    .iter()
                    .find(|(_, name)| *name == parent)
                    .and_then(|(id, _)| plan.base.ids.tables.get(id))
                else {
                    continue;
                };
                // A key no rename can give its declared kind is refused here,
                // with both constraints named, not at apply (#3142).
                let crossed =
                    pbps_pg::catalog::crossed_detach_keys(conn, table, parent, names).await?;
                crate::deploy::refuse_crossed_detach(table, parent, &crossed)?;
                let clones = pbps_pg::catalog::detach_clone_names(conn, table, parent).await?;
                let slots = crate::deploy::detach_clone_slots(uid, names, &clones);
                detach_releases.extend(slots.detach_releases);
                detach_retained.extend(slots.detach_retained);
            }
        }
        let history = pbps_model::plan_names::PlanNames::of(&cs.changes, plan.desired.ids)?;
        let constraints = crate::deploy::constraint_claims(cs, &history);
        let mut occupants =
            pbps_pg::catalog::relation_name_occupants(conn, &asked, &owners, &constraints).await?;
        // What a cross-schema rename carries lands on names of its own,
        // which something else may hold there now (#1749), a table or a
        // view included (#1765).
        let carried = crate::deploy::carried_names(cs, &occupants);
        let landing: Vec<TableName> = carried
            .iter()
            .filter(|n| !occupants.iter().any(|o| &o.name == *n))
            .cloned()
            .collect();
        for found in pbps_pg::catalog::relation_name_occupants(conn, &landing, &[], &[]).await? {
            if !occupants.contains(&found) {
                occupants.push(found);
            }
        }
        let mut at_names = carried;
        at_names.extend(crate::deploy::rename_claims(cs));
        at_names.extend(cs.changes.iter().flat_map(|p| {
            crate::deploy::sequence_names_claimed(&p.change)
                .into_iter()
                .map(|(name, _)| name)
        }));
        at_names.extend(
            cs.changes
                .iter()
                .filter(|p| {
                    matches!(
                        p.change,
                        pbps_model::Change::Partition(
                            pbps_model::PartitionChange::DetachPartition { .. }
                        )
                    )
                })
                .flat_map(|p| crate::deploy::relation_names_created(&p.change)),
        );
        let mut type_names = asked.clone();
        type_names.extend(cs.changes.iter().flat_map(|p| match &p.change {
            pbps_model::Change::Type(pbps_model::TypeChange::CreateType { name, .. }) => {
                vec![TableName::new(name.schema(), name.name())]
            }
            pbps_model::Change::Type(pbps_model::TypeChange::RenameType { from, to, .. }) => vec![
                TableName::new(to.schema(), to.name()),
                TableName::new(to.schema(), from.name()),
            ],
            _ => Vec::new(),
        }));
        let type_occupants = pbps_pg::catalog::type_names_at(conn, &type_names)
            .await?
            .into_iter()
            .filter(|name| {
                !plan.base.schema.tables.contains_key(name)
                    && !plan.base.schema.modules.iter().any(|(id, m)| {
                        m.kind == pbps_model::ModuleKind::View && id.object_name() == *name
                    })
                    && !plan
                        .base
                        .schema
                        .types
                        .keys()
                        .any(|t| t.schema() == name.schema && t.name() == name.name)
            })
            .collect();
        let facts = NameFacts {
            type_occupants,
            relations: pbps_pg::catalog::relations_at(conn, &at_names).await?,
            occupants,
            detach_releases,
            detach_retained,
        };
        facts.order_relations_and_refuse(cs, label, plan)?;
        Ok(facts)
    }

    /// Whether a literal [`crate::dependents::names_a_later_relation`] read as a
    /// later relation already resolves to one on the target, searching its
    /// schemas in order as the write path would (#1589).
    pub(in crate::engine) async fn resolves_now(
        conn: &mut Conn,
        name: &crate::dependents::LaterName,
    ) -> anyhow::Result<bool> {
        for schema in &name.searched {
            if pbps_pg::modules::relation_exists(conn, schema, &name.name)
                .await
                .map_err(|e| {
                    anyhow::anyhow!("looking up {schema}.{} on the target: {e}", name.name)
                })?
            {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

impl Feature<pbps_pg::Postgres> for Postgres {
    const PRESENT: bool = true;

    /// Compares the names the plan creates with what the inventory left
    /// unmanaged or could not read.
    fn refuse_occupied_relation_names(
        _dialect: &pbps_pg::Postgres,
        changes: &ChangeSet,
        scoped: &pbps_diff::Scoped,
        unreadable: &[(LimitationTarget, String)],
        unmanaged_relations: &[TableName],
        label: &str,
    ) -> anyhow::Result<()> {
        crate::deploy::refuse_occupied_names(
            changes,
            scoped,
            unreadable,
            unmanaged_relations,
            label,
        )
    }

    /// Reads what holds each candidate name.
    async fn key_name_holders(
        _dialect: &pbps_pg::Postgres,
        conn: &mut Conn,
        prefixes: &[(String, String)],
    ) -> anyhow::Result<Vec<KeyNameHolder>> {
        Ok(pbps_pg::catalog::key_name_holders(conn, prefixes)
            .await
            .map_err(|e| anyhow::anyhow!("reading what holds key names: {e}"))?
            .into_iter()
            .map(Into::into)
            .collect())
    }

    /// Looks the name up along the schemas it searches.
    async fn later_name_resolves(
        _dialect: &pbps_pg::Postgres,
        conn: &mut Conn,
        name: &LaterName,
    ) -> anyhow::Result<bool> {
        Self::resolves_now(conn, name).await
    }
}

/// SQL Server asks its namespace later, and has no later-name question.
pub(crate) struct Mssql;

impl Feature<pbps_mssql::Mssql> for Mssql {
    const PRESENT: bool = false;

    /// SQL Server's namespace is asked after the passes of the connected
    /// plan instead, with the walk that also orders it (#1077).
    fn refuse_occupied_relation_names(
        _dialect: &pbps_mssql::Mssql,
        _changes: &ChangeSet,
        _scoped: &pbps_diff::Scoped,
        _unreadable: &[(LimitationTarget, String)],
        _unmanaged_relations: &[TableName],
        _label: &str,
    ) -> anyhow::Result<()> {
        Ok(())
    }

    /// No step: [`Absent`]'s refusal, in this dialect's name.
    async fn key_name_holders(
        dialect: &pbps_mssql::Mssql,
        _conn: &mut Conn,
        _prefixes: &[(String, String)],
    ) -> anyhow::Result<Vec<KeyNameHolder>> {
        Absent::later_relation_question(dialect.name())
    }

    /// The same refusal.
    async fn later_name_resolves(
        dialect: &pbps_mssql::Mssql,
        _conn: &mut Conn,
        _name: &LaterName,
    ) -> anyhow::Result<bool> {
        Absent::later_relation_question(dialect.name())
    }
}

/// SQLite asks its whole file later, and has no later-name question.
pub(crate) struct Sqlite;

impl Feature<pbps_sqlite::dialect::Sqlite> for Sqlite {
    const PRESENT: bool = false;

    /// Asked later, of the whole file: this question exists for an engine
    /// whose catalog read can miss an object, and it is answered from what the
    /// model could not read. SQLite's `sqlite_schema` is readable whole, so
    /// [`PlanSession::check_names_against_catalog`](crate::engine::PlanSession::check_names_against_catalog),
    /// which runs next, sees every table, view and index there is, managed or
    /// not, and compares them by SQLite's own rule. A second answer here could
    /// only disagree with it. SQL Server answers the same way for the same
    /// reason.
    fn refuse_occupied_relation_names(
        _dialect: &pbps_sqlite::dialect::Sqlite,
        _changes: &ChangeSet,
        _scoped: &pbps_diff::Scoped,
        _unreadable: &[(LimitationTarget, String)],
        _unmanaged_relations: &[TableName],
        _label: &str,
    ) -> anyhow::Result<()> {
        Ok(())
    }

    /// No step: [`Absent`]'s refusal, in this dialect's name.
    async fn key_name_holders(
        dialect: &pbps_sqlite::dialect::Sqlite,
        _conn: &mut Conn,
        _prefixes: &[(String, String)],
    ) -> anyhow::Result<Vec<KeyNameHolder>> {
        Absent::later_relation_question(dialect.name())
    }

    /// The same refusal.
    async fn later_name_resolves(
        dialect: &pbps_sqlite::dialect::Sqlite,
        _conn: &mut Conn,
        _name: &LaterName,
    ) -> anyhow::Result<bool> {
        Absent::later_relation_question(dialect.name())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::plan_session::sqlite::test_support::{TempDb, locked_file, now};
    use pbps_config::DialectName;
    use pbps_model::{Change, IdsFile, PlannedChange, Schema, Table, TableChange, Uid, UidKind};
    use pbps_sqlite::dialect::Sqlite as Lite;
    use std::collections::BTreeSet;

    /// What a connection that is not PostgreSQL's says to a catalog read.
    const FOREIGN_QUERY: &str = "returning rows is not available on a SQLite connection";

    const fn present_of<E: Features>(_: &E) -> bool {
        is_present::<E>()
    }

    /// [`Feature::PRESENT`] of an answer no shipped engine need select.
    fn presence<F: Feature<Lite>>() -> bool {
        F::PRESENT
    }

    fn created(name: &str) -> ChangeSet {
        ChangeSet {
            changes: vec![PlannedChange::new(Change::Table(
                TableChange::CreateTable {
                    uid: Uid::derived(UidKind::Table, name, 0),
                    name: TableName::new("app", name),
                    table: Box::new(Table::default()),
                    beside_default: None,
                    moves_at_most: None,
                },
            ))],
        }
    }

    /// A target holding the table `app.t`, which the project does not record.
    fn holding_app_t() -> pbps_diff::Scoped {
        let mut live = Schema::default();
        live.tables
            .insert(TableName::new("app", "t"), Table::default());
        let scoped = pbps_diff::scope(
            &live,
            &IdsFile::default(),
            &BTreeSet::new(),
            &BTreeSet::new(),
        );
        assert_eq!(scoped.unmanaged, [TableName::new("app", "t")]);
        scoped
    }

    /// `dialect`'s answer for `changes` against [`holding_app_t`].
    fn occupied<E: Features>(dialect: &E, changes: &ChangeSet) -> anyhow::Result<()> {
        refuse_occupied_relation_names(dialect, changes, &holding_app_t(), &[], &[], "prod")
    }

    fn later(searched: &[&str]) -> LaterName {
        LaterName {
            what: "the default of `app.t.id`".to_owned(),
            searched: searched.iter().map(|s| (*s).to_owned()).collect(),
            name: "late".to_owned(),
        }
    }

    fn prefixes() -> Vec<(String, String)> {
        vec![("app".to_owned(), "t_pkey".to_owned())]
    }

    fn message<T>(result: anyhow::Result<T>) -> String {
        match result {
            Ok(_) => panic!("must not answer"),
            Err(error) => error.to_string(),
        }
    }

    /// Both later-name answers of `dialect` on a SQLite file that another
    /// connection holds under an exclusive lock, so that any read of it fails.
    fn later_questions_on_a_locked_file<E: Features>(dialect: &E) -> [String; 2] {
        let (_tmp, _locker, mut conn) = locked_file();
        [
            message(now(key_name_holders(dialect, &mut conn, &prefixes()))),
            message(now(later_name_resolves(
                dialect,
                &mut conn,
                &later(&["app"]),
            ))),
        ]
    }

    #[test]
    fn only_postgres_reads_its_targets_names_here() {
        assert!(is_present::<pbps_pg::Postgres>());
        assert!(!is_present::<pbps_mssql::Mssql>());
        assert!(!is_present::<Lite>());
        // No shipped engine selects `Absent`, so no engine below shows it.
        assert!(!presence::<Absent>());

        for &dialect in DialectName::ALL {
            let present =
                pbps_cli::with_plan_dialect!(crate::dialect_for(dialect), |d| { present_of(&d) });
            assert_eq!(present, dialect == DialectName::Postgres, "{dialect:?}");
        }
    }

    #[test]
    fn postgres_refuses_a_created_name_the_target_already_holds() {
        let engine = pbps_pg::Postgres::new();
        let said = message(occupied(&engine, &created("t")));
        for part in [
            "`prod` already uses 1 name(s) this plan would create",
            "table `app.t`: the database already has table `app.t`",
        ] {
            assert!(said.contains(part), "{part}\n{said}");
        }
        // Negative: a name nothing holds is free to create.
        occupied(&engine, &created("free")).expect("a free name");
    }

    #[test]
    fn sql_server_and_sqlite_leave_a_held_name_to_their_later_name_checks() {
        let held = created("t");
        occupied(&pbps_mssql::Mssql, &held).expect("SQL Server asks with its walk");
        occupied(&Lite::default(), &held).expect("SQLite asks its whole file");
        // Negative: the same plan against the same target is refused where
        // this question is the one that is asked.
        occupied(&pbps_pg::Postgres::new(), &held).expect_err("PostgreSQL asks here");
        <Absent as Feature<Lite>>::refuse_occupied_relation_names(
            &Lite::default(),
            &held,
            &holding_app_t(),
            &[],
            &[],
            "prod",
        )
        .expect_err("an engine with no step refuses");
    }

    #[test]
    fn absent_refuses_a_created_name_naming_the_dialect() {
        let ask = |changes: &ChangeSet| {
            <Absent as Feature<Lite>>::refuse_occupied_relation_names(
                &Lite::default(),
                changes,
                &holding_app_t(),
                &[],
                &[],
                "prod",
            )
        };
        // Refused whether or not the target holds the name: nothing asked it.
        assert_eq!(
            message(ask(&created("free"))),
            "sqlite has no step that checks whether a name this plan creates is already in use"
        );
        // Negative: a plan that creates no name asks nothing.
        ask(&ChangeSet::default()).expect("nothing to ask");
    }

    #[test]
    fn absent_refuses_both_later_name_questions_rather_than_answering_empty() {
        let (_tmp, _locker, mut conn) = locked_file();
        let engine = Lite::default();
        let refusal = "sqlite has no step that asks what holds key names or whether a relation \
                       already resolves on the target";
        // Even with nothing to ask about, there is no answer to give.
        assert_eq!(
            message(now(<Absent as Feature<Lite>>::key_name_holders(
                &engine,
                &mut conn,
                &[]
            ))),
            refusal
        );
        assert_eq!(
            message(now(<Absent as Feature<Lite>>::later_name_resolves(
                &engine,
                &mut conn,
                &later(&[])
            ))),
            refusal
        );
        // Negative: an engine that has the step answers the same empty
        // questions.
        let postgres = pbps_pg::Postgres::new();
        assert!(
            now(key_name_holders(&postgres, &mut conn, &[]))
                .expect("nothing wanted")
                .is_empty()
        );
        assert!(
            !now(later_name_resolves(&postgres, &mut conn, &later(&[]))).expect("nothing searched")
        );
    }

    #[test]
    fn sql_server_and_sqlite_refuse_the_later_name_questions_by_their_dialect_name() {
        for (engine, said) in [
            (
                "mssql",
                later_questions_on_a_locked_file(&pbps_mssql::Mssql),
            ),
            ("sqlite", later_questions_on_a_locked_file(&Lite::default())),
        ] {
            let refusal = format!(
                "{engine} has no step that asks what holds key names or whether a relation \
                 already resolves on the target"
            );
            assert_eq!(said, [refusal.clone(), refusal]);
        }
        // Negative: PostgreSQL's questions reach the connection instead.
        for said in later_questions_on_a_locked_file(&pbps_pg::Postgres::new()) {
            assert!(said.contains(FOREIGN_QUERY), "{said}");
        }
    }

    #[test]
    fn postgres_reports_unreadable_key_holders_and_reads_nothing_for_no_prefix() {
        let engine = pbps_pg::Postgres::new();
        let (_tmp, mut conn) = TempDb::create();
        let said = message(now(key_name_holders(&engine, &mut conn, &prefixes())));
        assert!(said.starts_with("reading what holds key names: "), "{said}");
        assert!(said.contains(FOREIGN_QUERY), "{said}");
        // Negative: with no prefix wanted the catalog is not read.
        let (_tmp, _locker, mut conn) = locked_file();
        let holders = now(key_name_holders(&engine, &mut conn, &[])).expect("nothing is read");
        assert!(holders.is_empty());
    }

    #[test]
    fn postgres_reports_an_unreadable_later_name_and_reads_nothing_with_no_schema_to_search() {
        let engine = pbps_pg::Postgres::new();
        let (_tmp, mut conn) = TempDb::create();
        let said = message(now(later_name_resolves(
            &engine,
            &mut conn,
            &later(&["app"]),
        )));
        assert!(
            said.starts_with("looking up app.late on the target: "),
            "{said}"
        );
        assert!(said.contains(FOREIGN_QUERY), "{said}");
        // Negative: with no schema searched nothing is read and nothing
        // resolves.
        let (_tmp, _locker, mut conn) = locked_file();
        let resolves =
            now(later_name_resolves(&engine, &mut conn, &later(&[]))).expect("nothing is read");
        assert!(!resolves);
    }
}
