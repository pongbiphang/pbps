//! System-versioned temporal tables and history-table checks (#1176, #1502,
//! #1625, DEC-2798.20).
//!
//! SQL Server checks foreign keys to declared history tables under the
//! database's collation, refuses temporal options the server edition/version
//! lacks, and checks that planned history table names are not already held by
//! another object. Engines without system-versioned tables declare [`Absent`]:
//! neutral when no table or plan uses system versioning, refusing otherwise
//! naming the engine.

use std::collections::BTreeSet;

use pbps_cli::resolver::server::PlanningDialect;
use pbps_db::Conn;
use pbps_model::{ChangeSet, Schema, TableName};

use super::Features;

/// A history-table name a plan creates that the database already holds under
/// something else, which the engine would take as the history rather than
/// refuse (#1176).
pub(crate) struct TakenHistoryName {
    /// The system-versioned table that names it.
    pub table: TableName,
    /// The name as the plan spells it.
    pub history: TableName,
    /// What holds it, as the engine's catalog names the kind.
    pub kind: String,
    /// The name as the catalog spells it, which the database's collation may
    /// match to `history` without being equal to it.
    pub name: TableName,
}

/// Whether engine `E` implements this feature rather than [`Absent`].
///
/// Projects through `E` so parity tests avoid `E0283` when
/// `E::SystemVersioning` normalizes to the blanket `impl<E> Feature<E> for Absent`.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) const fn is_present<E: Features>() -> bool {
    <E::SystemVersioning as Feature<E>>::PRESENT
}

/// Connected checks for system-versioned temporal tables and history tables.
#[allow(async_fn_in_trait)]
pub(crate) trait Feature<E: crate::emission::Engine + PlanningDialect> {
    /// Compile-time marker read by [`is_present`] for parity tests (`true` for
    /// real implementations, `false` for [`Absent`]).
    const PRESENT: bool;

    /// Refuses a foreign key to a declared history under another spelling of
    /// its name, which only the database's collation can join (#1625).
    async fn refuse_history_references_alike(
        dialect: &E,
        conn: &mut Conn,
        declared: &Schema,
    ) -> anyhow::Result<()>;

    /// Refuses what this server cannot take of a system-versioned table, before
    /// the first statement (#1502).
    async fn refuse_unsupported(
        dialect: &E,
        conn: &mut Conn,
        changes: &ChangeSet,
    ) -> anyhow::Result<()>;

    /// The history-table names `names`, which `changes` create (#1176), that
    /// the database still holds when the plan creates them.
    async fn taken_history_names(
        dialect: &E,
        conn: &mut Conn,
        changes: &ChangeSet,
        names: &[TableName],
    ) -> anyhow::Result<Vec<TakenHistoryName>>;
}

/// Dispatches [`Feature::refuse_history_references_alike`] from a concrete
/// `dialect` value.
pub(crate) async fn refuse_history_references_alike<E: Features>(
    dialect: &E,
    conn: &mut Conn,
    declared: &Schema,
) -> anyhow::Result<()> {
    E::SystemVersioning::refuse_history_references_alike(dialect, conn, declared).await
}

/// Dispatches [`Feature::refuse_unsupported`] from a concrete `dialect` value.
pub(crate) async fn refuse_unsupported<E: Features>(
    dialect: &E,
    conn: &mut Conn,
    changes: &ChangeSet,
) -> anyhow::Result<()> {
    E::SystemVersioning::refuse_unsupported(dialect, conn, changes).await
}

/// Dispatches [`Feature::taken_history_names`] from a concrete `dialect` value.
pub(crate) async fn taken_history_names<E: Features>(
    dialect: &E,
    conn: &mut Conn,
    changes: &ChangeSet,
    names: &[TableName],
) -> anyhow::Result<Vec<TakenHistoryName>> {
    E::SystemVersioning::taken_history_names(dialect, conn, changes, names).await
}

/// Zero-size marker for engines without system-versioned tables.
pub(crate) struct Absent;

impl<E: crate::emission::Engine + PlanningDialect> Feature<E> for Absent {
    const PRESENT: bool = false;

    async fn refuse_history_references_alike(
        _dialect: &E,
        _conn: &mut Conn,
        declared: &Schema,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            !declared.tables.values().any(|t| t
                .system_time
                .as_ref()
                .and_then(|s| s.versioning.as_ref())
                .is_some()),
            "{} has no step that checks a foreign key to a system-versioned history under the database's collation",
            E::NAME
        );
        Ok(())
    }

    /// Asked of the table itself and not through SQL Server's
    /// `pbps_model::temporal::needs_the_question`, which is also true of every cascading
    /// foreign key (a SQL Server 2016 limit) and would refuse an ordinary table.
    async fn refuse_unsupported(
        _dialect: &E,
        _conn: &mut Conn,
        changes: &ChangeSet,
    ) -> anyhow::Result<()> {
        for planned in &changes.changes {
            if let pbps_model::Change::Table(pbps_model::TableChange::CreateTable { table, .. }) =
                &planned.change
                && table.system_time.is_some()
            {
                anyhow::bail!("{} does not support system-versioned tables", E::NAME);
            }
        }
        Ok(())
    }

    async fn taken_history_names(
        _dialect: &E,
        _conn: &mut Conn,
        _changes: &ChangeSet,
        names: &[TableName],
    ) -> anyhow::Result<Vec<TakenHistoryName>> {
        anyhow::ensure!(
            names.is_empty(),
            "{} has no system-versioned tables or history tables",
            E::NAME
        );
        Ok(Vec::new())
    }
}

/// SQL Server's system-versioned table and history checks.
pub(crate) struct Mssql;

impl Mssql {
    /// The system-versioned tables of a plan that this server cannot take, each
    /// named; empty when it takes them all. Nothing is read for a plan that asks
    /// no such question. `plan --db` reports the answer as a finding, and apply
    /// refuses on it.
    pub(in crate::engine) async fn unsupported_temporal(
        conn: &mut Conn,
        changes: &ChangeSet,
    ) -> anyhow::Result<Vec<String>> {
        if !pbps_model::temporal::needs_the_question(changes) {
            return Ok(Vec::new());
        }
        if pbps_mssql::temporal::has_history_retention(conn).await? {
            return Ok(Vec::new());
        }
        let versioned = if pbps_mssql::temporal::needs_the_catalog(changes) {
            pbps_mssql::temporal::system_versioned_tables(conn).await?
        } else {
            Default::default()
        };
        Ok(pbps_mssql::temporal::refused_without_retention(
            changes, &versioned,
        ))
    }
}

impl Feature<pbps_mssql::Mssql> for Mssql {
    const PRESENT: bool = true;

    async fn refuse_history_references_alike(
        dialect: &pbps_mssql::Mssql,
        conn: &mut Conn,
        declared: &Schema,
    ) -> anyhow::Result<()> {
        let histories: Vec<&TableName> = declared
            .tables
            .values()
            .filter_map(|t| t.system_time.as_ref()?.versioning.as_ref())
            .map(|v| &v.history)
            .collect();
        // A key to a history as written is the offline check's, already refused.
        let referenced: BTreeSet<&TableName> = declared
            .tables
            .values()
            .flat_map(|t| t.foreign_keys.values())
            .map(|fk| &fk.references_table)
            .filter(|r| !histories.contains(r))
            .collect();
        if histories.is_empty() || referenced.is_empty() {
            return Ok(());
        }
        let names: Vec<TableName> = histories
            .iter()
            .copied()
            .chain(referenced)
            .cloned()
            .collect();
        let alike = pbps_mssql::catalog::object_names_alike(conn, &names).await?;
        let problems = pbps_dialect::history_references_under(declared, dialect, |a, b| {
            a == b
                || alike
                    .iter()
                    .any(|(x, y)| (x == a && y == b) || (x == b && y == a))
        });
        if !problems.is_empty() {
            anyhow::bail!(
                "the declarations have a foreign key the engine refuses (13565):\n  {}",
                problems.join("\n  ")
            );
        }
        Ok(())
    }

    async fn refuse_unsupported(
        _dialect: &pbps_mssql::Mssql,
        conn: &mut Conn,
        changes: &ChangeSet,
    ) -> anyhow::Result<()> {
        match crate::engine::temporal_refusal(&Self::unsupported_temporal(conn, changes).await?) {
            Some(refusal) => Err(anyhow::anyhow!(refusal)),
            None => Ok(()),
        }
    }

    /// SQL Server takes an existing table whose columns match as the history,
    /// rows and all, where any other `CREATE` would be refused (measured on
    /// 17.0), so it is asked. The occupants are read from `sys.objects` and
    /// walked in the order the plan runs, so an object the plan drops or renames
    /// away first frees its name.
    async fn taken_history_names(
        _dialect: &pbps_mssql::Mssql,
        conn: &mut Conn,
        changes: &ChangeSet,
        names: &[TableName],
    ) -> anyhow::Result<Vec<TakenHistoryName>> {
        let held = pbps_mssql::catalog::object_name_occupants(conn, names, &[]).await?;
        Ok(crate::deploy::blocking_history_occupants(changes, &held)
            .into_iter()
            .map(|(table, history, occupant)| TakenHistoryName {
                table,
                history,
                kind: occupant.kind.clone(),
                name: occupant.name.clone(),
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::plan_session::sqlite::test_support::{TempDb, locked_file, now};
    use pbps_config::DialectName;
    use pbps_model::{
        Change, Column, ConstraintChange, ForeignKey, PlannedChange, ReferentialAction, SystemTime,
        SystemVersioning, Table, TableChange, Uid, UidKind,
    };

    /// What a connection that is not a server's says to a catalog read.
    const FOREIGN_QUERY: &str = "returning rows is not available on a SQLite connection";

    const fn present_of<E: Features>(_: &E) -> bool {
        is_present::<E>()
    }

    /// A foreign key added with `on_delete`; only a cascading one is a question
    /// for a server without history retention.
    fn added_key(on_delete: ReferentialAction) -> ChangeSet {
        ChangeSet {
            changes: vec![PlannedChange::new(Change::Constraint(
                ConstraintChange::AddForeignKey {
                    table: TableName::new("app", "child"),
                    name: "fk_parent".into(),
                    constraint: Box::new(ForeignKey {
                        columns: vec!["parent_id".into()],
                        references_table: TableName::new("app", "parent"),
                        references_columns: vec!["id".into()],
                        on_delete,
                        on_update: Default::default(),
                    }),
                },
            ))],
        }
    }

    #[test]
    fn sql_server_reads_nothing_for_a_plan_with_no_temporal_question() {
        let (_tmp, _locker, mut conn) = locked_file();
        for plain in [ChangeSet::default(), added_key(Default::default())] {
            let listed = now(Mssql::unsupported_temporal(&mut conn, &plain))
                .expect("the server is not asked");
            assert!(listed.is_empty(), "{listed:?}");
            now(refuse_unsupported(&pbps_mssql::Mssql, &mut conn, &plain))
                .expect("nothing to refuse");
        }
        // Negative: a plan with a question is not answered without the server.
        let asking = added_key(ReferentialAction::Cascade);
        now(Mssql::unsupported_temporal(&mut conn, &asking)).expect_err("the server is asked");
    }

    #[test]
    fn sql_server_asks_its_server_about_a_temporal_question_and_never_assumes_support() {
        let (_tmp, _locker, mut conn) = locked_file();
        let asking = added_key(ReferentialAction::Cascade);
        let listed = now(Mssql::unsupported_temporal(&mut conn, &asking))
            .expect_err("an unread server is not one that takes the plan")
            .to_string();
        let refused = now(refuse_unsupported(&pbps_mssql::Mssql, &mut conn, &asking))
            .expect_err("apply asks the same")
            .to_string();
        for message in [listed, refused] {
            assert!(message.contains(FOREIGN_QUERY), "{message}");
        }
        // Negative: an engine without the question accepts the same key.
        now(refuse_unsupported(
            &pbps_pg::Postgres::new(),
            &mut conn,
            &asking,
        ))
        .expect("PostgreSQL takes a cascading key");
    }

    #[test]
    fn mssql_implements_system_versioning_and_other_engines_declare_absent() {
        assert!(is_present::<pbps_mssql::Mssql>());
        assert!(!is_present::<pbps_pg::Postgres>());
        assert!(!is_present::<pbps_sqlite::dialect::Sqlite>());

        // Exhaustive over DialectName::ALL so a fourth engine must declare its parity here.
        for &dialect in DialectName::ALL {
            let present =
                pbps_cli::with_plan_dialect!(crate::dialect_for(dialect), |d| { present_of(&d) });
            match dialect {
                DialectName::Mssql => {
                    assert!(present, "SQL Server must implement system_versioning")
                }
                DialectName::Postgres => assert!(!present, "PostgreSQL must declare Absent"),
                DialectName::Sqlite => assert!(!present, "SQLite must declare Absent"),
            }
        }
    }

    #[test]
    fn absent_is_neutral_for_plain_schemas_and_plans_including_cascading_keys() {
        let (_tmp, mut conn) = TempDb::create();
        let pg = pbps_pg::Postgres::new();
        let sqlite = pbps_sqlite::dialect::Sqlite::default();
        let empty_schema = Schema::default();

        let mut child = Table::default();
        child.columns.insert(
            "parent_id".into(),
            Column::new("integer".parse().expect("column type")),
        );
        child.foreign_keys.insert(
            "fk_parent".into(),
            ForeignKey {
                columns: vec!["parent_id".into()],
                references_table: TableName::new("app", "parent"),
                references_columns: vec!["id".into()],
                on_delete: ReferentialAction::Cascade,
                on_update: Default::default(),
            },
        );
        let cascading = ChangeSet {
            changes: vec![PlannedChange::new(Change::Table(
                TableChange::CreateTable {
                    uid: Uid::derived(UidKind::Table, "app.child", 0),
                    name: TableName::new("app", "child"),
                    table: Box::new(child),
                    beside_default: None,
                    moves_at_most: None,
                },
            ))],
        };

        now(refuse_history_references_alike(
            &pg,
            &mut conn,
            &empty_schema,
        ))
        .expect("PostgreSQL accepts schema without system-versioned tables");
        now(refuse_unsupported(&pg, &mut conn, &cascading))
            .expect("PostgreSQL accepts cascading key without system_time");
        assert!(
            now(taken_history_names(&pg, &mut conn, &cascading, &[]))
                .expect("PostgreSQL returns empty for no history names")
                .is_empty()
        );

        now(refuse_history_references_alike(
            &sqlite,
            &mut conn,
            &empty_schema,
        ))
        .expect("SQLite accepts schema without system-versioned tables");
        now(refuse_unsupported(&sqlite, &mut conn, &cascading))
            .expect("SQLite accepts cascading key without system_time");
        assert!(
            now(taken_history_names(&sqlite, &mut conn, &cascading, &[]))
                .expect("SQLite returns empty for no history names")
                .is_empty()
        );
    }

    #[test]
    fn absent_refuses_system_versioned_inputs_naming_the_engine() {
        let (_tmp, mut conn) = TempDb::create();
        let pg = pbps_pg::Postgres::new();
        let sqlite = pbps_sqlite::dialect::Sqlite::default();

        let temporal_table = Table {
            system_time: Some(SystemTime {
                start: "valid_from".into(),
                end: "valid_to".into(),
                hidden: false,
                versioning: Some(SystemVersioning {
                    history: TableName::new("app", "t_history"),
                    retention: None,
                }),
            }),
            ..Default::default()
        };
        let mut schema = Schema::default();
        schema
            .tables
            .insert(TableName::new("app", "t"), temporal_table.clone());
        let temporal_plan = ChangeSet {
            changes: vec![PlannedChange::new(Change::Table(
                TableChange::CreateTable {
                    uid: Uid::derived(UidKind::Table, "app.t", 0),
                    name: TableName::new("app", "t"),
                    table: Box::new(temporal_table),
                    beside_default: None,
                    moves_at_most: None,
                },
            ))],
        };
        let history = [TableName::new("app", "t_history")];

        let pg_alike = now(refuse_history_references_alike(&pg, &mut conn, &schema))
            .expect_err("PostgreSQL must refuse system-versioned schema")
            .to_string();
        assert!(
            pg_alike.contains("PostgreSQL") && pg_alike.contains("system-versioned history"),
            "{pg_alike}"
        );
        let pg_unsupported = now(refuse_unsupported(&pg, &mut conn, &temporal_plan))
            .expect_err("PostgreSQL must refuse system-versioned table plan")
            .to_string();
        assert_eq!(
            pg_unsupported,
            "PostgreSQL does not support system-versioned tables"
        );
        let pg_taken = now(taken_history_names(
            &pg,
            &mut conn,
            &temporal_plan,
            &history,
        ))
        .err()
        .expect("PostgreSQL must refuse non-empty history names")
        .to_string();
        assert_eq!(
            pg_taken,
            "PostgreSQL has no system-versioned tables or history tables"
        );

        let sqlite_alike = now(refuse_history_references_alike(&sqlite, &mut conn, &schema))
            .expect_err("SQLite must refuse system-versioned schema")
            .to_string();
        assert!(
            sqlite_alike.contains("SQLite") && sqlite_alike.contains("system-versioned history"),
            "{sqlite_alike}"
        );
        let sqlite_unsupported = now(refuse_unsupported(&sqlite, &mut conn, &temporal_plan))
            .expect_err("SQLite must refuse system-versioned table plan")
            .to_string();
        assert_eq!(
            sqlite_unsupported,
            "SQLite does not support system-versioned tables"
        );
        let sqlite_taken = now(taken_history_names(
            &sqlite,
            &mut conn,
            &temporal_plan,
            &history,
        ))
        .err()
        .expect("SQLite must refuse non-empty history names")
        .to_string();
        assert_eq!(
            sqlite_taken,
            "SQLite has no system-versioned tables or history tables"
        );
    }
}
