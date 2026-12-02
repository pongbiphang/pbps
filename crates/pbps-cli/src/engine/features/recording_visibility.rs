//! The proof a recording asks before it takes missing objects out of a state
//! (DEC-2798.47).
//!
//! `bootstrap`, `baseline` and a forced `snapshot` record the uids of what the
//! database holds, not every uid the ids file names (DEC-1600.1, DEC-1606.1).
//! A table or role the catalog read did not return is taken out of the state
//! only once the engine proves it is absent and not merely out of sight of this
//! login. The recordings narrow the held identities with the roles the answer
//! returns.
//!
//! [`Postgres`] answers that nothing is hidden. [`Mssql`] proves the tables
//! visible and the roles absent. [`Sqlite`] compares the catalog, which hides
//! no table, and refuses roles. The module has no `Absent`: the method is
//! required, and an answer from an engine nobody asked would read as "proven
//! absent", recording a hidden table as one that is gone (as
//! [`handover_catalog`](super::handover_catalog)'s answers are required for the
//! reason of
//! [`standing_scan_checks`](super::staged_attach::standing_scan_checks)).
//!
//! The role half of SQL Server's proof is this module's and not
//! [`database_principals`](super::database_principals)': it is the second
//! question of the one proof, and that module's `Postgres` refuses every
//! question where this one must answer.

use pbps_cli::resolver::server::PlanningDialect;
use pbps_db::{Conn, DbError};
use pbps_model::{RoleName, TableName};

use super::Features;
use crate::engine::apply_session::sqlite::refuse_if;
use crate::engine::plan_session::sqlite::sqlite_conn;

/// Whether engine `E` proves absence by reading its catalog. `Postgres` does
/// not, because a role reads every row of its catalog: that is no statement
/// that PostgreSQL cannot record.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) const fn is_present<E: Features>() -> bool {
    <E::RecordingVisibility as Feature<E>>::PRESENT
}

/// Proving that what a recording takes out of the state is absent.
#[allow(async_fn_in_trait)]
pub(crate) trait Feature<E: crate::emission::Engine + PlanningDialect> {
    /// Whether the engine proves absence by a catalog read.
    const PRESENT: bool;

    /// What the database holds, for a recording that takes missing objects out
    /// of the state (#1600, #1606): proves the tables the catalog read did not
    /// return are absent and not hidden, then returns the roles it proves
    /// absent. Neutral code narrows the held identities with the returned
    /// roles afterwards.
    ///
    /// The tables come first, as the recordings asked them: a refusal about a
    /// table is the one an operator reads when both a table and a role are
    /// hidden from the login.
    ///
    /// Required, and not one shared body: the three engines share nothing but
    /// the order. Whether a missing object can be hidden from the login is a
    /// fact about the engine's catalog views, and an answer from an engine that
    /// was never asked would record a hidden table as one that is gone.
    async fn recording_absence(
        dialect: &E,
        conn: &mut Conn,
        missing: &[TableName],
        missing_roles: &[RoleName],
    ) -> anyhow::Result<Vec<RoleName>>;
}

/// Dispatches [`Feature::recording_absence`] from a concrete `dialect` value.
pub(crate) async fn recording_absence<E: Features>(
    dialect: &E,
    conn: &mut Conn,
    missing: &[TableName],
    missing_roles: &[RoleName],
) -> anyhow::Result<Vec<RoleName>> {
    E::RecordingVisibility::recording_absence(dialect, conn, missing, missing_roles).await
}

/// PostgreSQL hides nothing from a role, so it reads nothing.
pub(crate) struct Postgres;

impl Feature<pbps_pg::Postgres> for Postgres {
    const PRESENT: bool = false;

    /// Nothing is hidden, with no read and no connection check.
    async fn recording_absence(
        _dialect: &pbps_pg::Postgres,
        _conn: &mut Conn,
        _missing: &[TableName],
        _missing_roles: &[RoleName],
    ) -> anyhow::Result<Vec<RoleName>> {
        // A role reads every row of `pg_class`, so no table is hidden from it. A
        // missing role is the cluster's, which a plan refuses rather than
        // creates, so taking its uid out of the state would change no plan.
        Ok(Vec::new())
    }
}

/// SQL Server filters its catalog views by metadata visibility, so it proves.
pub(crate) struct Mssql;

impl Feature<pbps_mssql::Mssql> for Mssql {
    const PRESENT: bool = true;

    /// Proves the tables visible, then the roles absent.
    async fn recording_absence(
        _dialect: &pbps_mssql::Mssql,
        conn: &mut Conn,
        missing: &[TableName],
        missing_roles: &[RoleName],
    ) -> anyhow::Result<Vec<RoleName>> {
        Self::prove_tables_absent(conn, missing).await?;
        Self::absent_roles(conn, missing_roles).await
    }
}

impl Mssql {
    /// Proves the tables a catalog read did not return are absent, not hidden,
    /// before a state records them as missing (#1600). On SQL Server `sys.tables`
    /// is filtered by metadata visibility, so a table under an effective `DENY
    /// VIEW DEFINITION`, or in a schema this login cannot view, returns no row
    /// and reads as missing. Recorded as missing, its uid would leave the state
    /// and the table the managed set, silently. The proof is DEC-1192.1's.
    async fn prove_tables_absent(conn: &mut Conn, missing: &[TableName]) -> anyhow::Result<()> {
        if missing.is_empty() {
            return Ok(());
        }
        let mut schemas: Vec<String> = missing.iter().map(|t| t.schema.clone()).collect();
        schemas.sort();
        schemas.dedup();
        pbps_mssql::catalog::prove_schemas_visible(conn, &schemas)
            .await
            .map_err(|e| Self::absence_unproven(missing, e))
    }

    /// The roles a recording may take out of the state: those the catalog read
    /// did not return and the database proves it lacks (#1606). On SQL Server
    /// `sys.database_principals` is filtered by metadata visibility, so a role
    /// hidden from this login reads as missing; recorded as missing, its uid
    /// would leave the state and the next plan create a role that exists. A name
    /// the database still resolves refuses the command by name instead
    /// (DEC-1606.1).
    async fn absent_roles(conn: &mut Conn, missing: &[RoleName]) -> anyhow::Result<Vec<RoleName>> {
        if missing.is_empty() {
            return Ok(Vec::new());
        }
        let held = pbps_mssql::catalog::held_principals(conn, missing).await?;
        if !held.is_empty() {
            anyhow::bail!(
                "cannot record role(s) {} as missing: the database holds a principal by that name \
                 this login cannot see; record the state with a login that can see it, so a role \
                 hidden from this one is not taken for one that is gone",
                held.iter()
                    .map(|name| name.shown().to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        }
        Ok(missing.to_vec())
    }

    /// Why the SQL Server absence proof refused. The source error is kept as one,
    /// never interpolated: a driver frame has to reach `ledger_safe_reason`
    /// intact to be redacted, and a failed bootstrap records this (DECISIONS 455,
    /// #1605 review).
    fn absence_unproven(missing: &[TableName], error: DbError) -> anyhow::Error {
        let names: Vec<String> = missing
            .iter()
            .map(|name| name.shown().to_string())
            .collect();
        anyhow::Error::new(error).context(format!(
            "cannot record {} as missing; record the state with a login that can see those \
             schemas, so a table hidden from this one is not taken for one that is gone",
            names.join(", ")
        ))
    }
}

/// SQLite hides no table from a connection, so it compares the catalog.
pub(crate) struct Sqlite;

impl Feature<pbps_sqlite::dialect::Sqlite> for Sqlite {
    const PRESENT: bool = true;

    /// Exists in `pbps-sqlite` already: SQLite's catalog hides no table from a
    /// connection, so when `missing` is non-empty we verify via
    /// `pbps_sqlite::catalog` (matching whether a transaction is open) that
    /// none of `missing` is present in `main`. SQLite has no roles, so a
    /// non-empty `missing_roles` is refused rather than answered empty.
    async fn recording_absence(
        _dialect: &pbps_sqlite::dialect::Sqlite,
        conn: &mut Conn,
        missing: &[TableName],
        missing_roles: &[RoleName],
    ) -> anyhow::Result<Vec<RoleName>> {
        let c = sqlite_conn(conn)?;
        if !missing.is_empty() {
            let pulled = if c.in_transaction() {
                pbps_sqlite::catalog::introspect_within_transaction(c)?
            } else {
                pbps_sqlite::catalog::introspect(c)?
            };
            let present: Vec<String> = missing
                .iter()
                .filter(|w| {
                    pulled.schema.tables.keys().any(|f| {
                        pbps_sqlite::ident::same(&w.schema, &f.schema)
                            && pbps_sqlite::ident::same(&w.name, &f.name)
                    })
                })
                .map(|t| t.shown().to_string())
                .collect();
            if !present.is_empty() {
                anyhow::bail!(
                    "cannot record table(s) {} as missing: SQLite's catalog still holds them",
                    present.join(", ")
                );
            }
        }
        refuse_if(
            !missing_roles.is_empty(),
            "SQLite has no roles, so missing roles cannot be recorded",
        )?;
        Ok(Vec::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::ledger_safe_reason;
    use crate::engine::plan_session::sqlite::test_support::{TempDb, locked_file, now};
    use pbps_config::DialectName;
    use pbps_sqlite::dialect::Sqlite as Lite;

    /// What a connection that is not a server's says to a catalog query.
    const FOREIGN_QUERY: &str = "a query returning rows is not available on a SQLite connection";

    const fn present_of<E: Features>(_: &E) -> bool {
        is_present::<E>()
    }

    fn other_t() -> TableName {
        TableName::new("other", "t")
    }

    fn app() -> RoleName {
        RoleName::new("app")
    }

    /// `dialect`'s answer to `missing` and `roles` on a SQLite file that another
    /// connection holds under an exclusive lock, so that any read of it fails.
    fn on_a_locked_file<E: Features>(
        dialect: &E,
        missing: &[TableName],
        roles: &[RoleName],
    ) -> anyhow::Result<Vec<RoleName>> {
        let (_tmp, _locker, mut conn) = locked_file();
        now(recording_absence(dialect, &mut conn, missing, roles))
    }

    #[test]
    fn only_sql_server_and_sqlite_prove_absence_by_a_read() {
        assert!(!is_present::<pbps_pg::Postgres>());
        assert!(is_present::<pbps_mssql::Mssql>());
        assert!(is_present::<Lite>());

        for &dialect in DialectName::ALL {
            let present =
                pbps_cli::with_plan_dialect!(crate::dialect_for(dialect), |d| { present_of(&d) });
            assert_eq!(present, dialect != DialectName::Postgres, "{dialect:?}");
        }
    }

    #[test]
    fn postgres_hides_nothing_and_reads_nothing_for_tables_or_roles() {
        let gone = on_a_locked_file(&pbps_pg::Postgres::new(), &[other_t()], &[app()])
            .expect("nothing is read");
        // A role the cluster owns is not proven absent either, so no uid leaves
        // the state.
        assert!(gone.is_empty());
        // Negative: an answer that reads cannot pass the same request here.
        on_a_locked_file(&pbps_mssql::Mssql, &[other_t()], &[]).expect_err("SQL Server reads");
        on_a_locked_file(&Lite::default(), &[other_t()], &[]).expect_err("SQLite reads");
    }

    #[test]
    fn sql_server_reads_nothing_when_nothing_is_missing() {
        let gone = on_a_locked_file(&pbps_mssql::Mssql, &[], &[]).expect("nothing is read");
        assert!(gone.is_empty());
        // Negative: a missing table or a missing role is read.
        on_a_locked_file(&pbps_mssql::Mssql, &[other_t()], &[]).expect_err("the table is proven");
        on_a_locked_file(&pbps_mssql::Mssql, &[], &[app()]).expect_err("the role is asked");
    }

    #[test]
    fn sql_server_refuses_a_table_it_cannot_prove_before_it_asks_about_a_role() {
        let (_tmp, mut conn) = TempDb::create();
        let error = now(recording_absence(
            &pbps_mssql::Mssql,
            &mut conn,
            &[other_t()],
            &[app()],
        ))
        .expect_err("the proof is read on a connection that is no server's");
        let shown = format!("{error:#}");
        assert!(
            shown.contains("cannot record other.t as missing"),
            "{shown}"
        );
        assert!(shown.contains(FOREIGN_QUERY), "{shown}");
        // Negative: the role question was never asked, so its refusal does not
        // speak.
        assert!(!shown.contains("role(s)"), "{shown}");

        // The role's own question, asked alone, fails in the driver's words with
        // no table prefix.
        let alone = now(recording_absence(
            &pbps_mssql::Mssql,
            &mut conn,
            &[],
            &[app()],
        ))
        .expect_err("the role is asked");
        assert!(alone.to_string().contains(FOREIGN_QUERY), "{alone}");
        assert!(!alone.to_string().contains("cannot record"), "{alone}");
    }

    /// #1605 review: the absence proof's refusal keeps a driver failure as
    /// its source, so a failed bootstrap's ledger row is redacted still, and
    /// the operator reads both the refusal and its cause.
    #[test]
    fn an_unproven_absence_keeps_its_driver_frame_redactable() {
        let refused = Mssql::absence_unproven(
            &["other.t".parse().unwrap()],
            DbError::Driver {
                diagnostic: None,
                message: "server says super-secret-abc".to_owned(),
                code: Some("229".to_owned()),
            },
        );
        let recorded = ledger_safe_reason(&refused);
        assert!(!recorded.contains("super-secret-abc"), "{recorded}");
        assert!(
            recorded.contains("cannot record other.t as missing"),
            "{recorded}"
        );
        assert!(recorded.contains("229"), "{recorded}");
        // Negative: what the operator reads still names the cause.
        assert!(format!("{refused:#}").contains("super-secret-abc"));
    }

    #[test]
    fn recording_absence_accepts_absent_tables_and_refuses_present_ones_or_roles() {
        let (_tmp, mut conn) = TempDb::create();
        now(conn.execute("CREATE TABLE present (id INTEGER PRIMARY KEY)")).expect("table");
        let dialect = Lite::default();

        let gone = now(recording_absence(
            &dialect,
            &mut conn,
            &[TableName::new("main", "gone")],
            &[],
        ))
        .expect("absent table passes");
        assert!(gone.is_empty());

        // Also works inside an open transaction (as baseline and bootstrap call it).
        now(conn.begin(&pbps_sqlite::TRANSACTION)).expect("begin");
        assert!(
            now(recording_absence(
                &dialect,
                &mut conn,
                &[TableName::new("main", "gone")],
                &[]
            ))
            .expect("absent inside tx")
            .is_empty()
        );
        // Negative: a table still present in SQLite (matched ASCII case-insensitively) is refused.
        let still_there = now(recording_absence(
            &dialect,
            &mut conn,
            &[TableName::new("main", "PRESENT")],
            &[],
        ))
        .unwrap_err();
        assert!(
            still_there.to_string().contains("SQLite")
                && still_there.to_string().contains("PRESENT"),
            "{still_there}"
        );
        now(conn.rollback(&pbps_sqlite::TRANSACTION)).expect("rollback");

        // Negative: non-empty missing_roles is refused naming SQLite.
        let roles_err = now(recording_absence(&dialect, &mut conn, &[], &[app()])).unwrap_err();
        assert!(roles_err.to_string().contains("SQLite"), "{roles_err}");
    }

    #[test]
    fn sqlite_reads_nothing_when_nothing_is_missing() {
        let gone = on_a_locked_file(&Lite::default(), &[], &[]).expect("nothing is read");
        assert!(gone.is_empty());
        // Negative: a missing table is read, and the read is what fails.
        let error = on_a_locked_file(&Lite::default(), &[TableName::new("main", "gone")], &[])
            .expect_err("the catalog is read");
        assert!(!error.to_string().contains("still holds"), "{error}");
    }

    #[test]
    fn sqlite_refuses_missing_roles_without_reading_its_file() {
        let error = on_a_locked_file(&Lite::default(), &[], &[app()]).expect_err("no roles");
        assert_eq!(
            error.to_string(),
            "SQLite has no roles, so missing roles cannot be recorded"
        );
        // Negative: PostgreSQL's answer to the same request is not a refusal.
        on_a_locked_file(&pbps_pg::Postgres::new(), &[], &[app()]).expect("nothing is hidden");
    }

    #[test]
    fn sqlite_refuses_a_present_table_before_a_missing_role() {
        let (_tmp, mut conn) = TempDb::create();
        now(conn.execute("CREATE TABLE present (id INTEGER PRIMARY KEY)")).expect("table");
        let error = now(recording_absence(
            &Lite::default(),
            &mut conn,
            &[TableName::new("main", "present")],
            &[app()],
        ))
        .expect_err("the table is held");
        assert_eq!(
            error.to_string(),
            "cannot record table(s) main.present as missing: SQLite's catalog still holds them"
        );
        // Negative: the same table gone leaves the role's refusal to speak.
        let error = now(recording_absence(
            &Lite::default(),
            &mut conn,
            &[TableName::new("main", "gone")],
            &[app()],
        ))
        .expect_err("the role is refused");
        assert!(error.to_string().contains("SQLite has no roles"), "{error}");
    }
}
