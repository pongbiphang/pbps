//! How the engine reads every declared value back (DEC-2798.44).
//!
//! A plan asks before anything is written: a value the engine would store in
//! another spelling gives a plan that never converges, and one it cannot read a
//! plan that never applies (DECISIONS 101, 106). The answer is a [`Spellings`]:
//! cells and keys, keys the engine takes as one, partition bounds and LIST
//! values, partitions' own defaults, and literals with two readings. The census
//! called this `row_spelling`, but rows are one part of that answer.
//!
//! [`PlanSession::misspelt`](crate::engine::PlanSession::misspelt) stays a
//! position, because it hands this capability the type review's flag, which an
//! earlier position keeps in the session.
//!
//! [`Postgres`] and [`Mssql`] ask their server. [`Sqlite`] reads nothing: it
//! refuses declared rows and partitions, and otherwise answers empty. There is
//! no `Absent`: every engine reads back what it stores, and there is no neutral
//! answer to what that is.

use pbps_cli::resolver::server::PlanningDialect;
use pbps_db::Conn;
use pbps_db::catalog::{CatalogNames, RowsError, Spellings};
use pbps_model::Schema;

use super::Features;

/// Whether engine `E` asks its server how it reads a value. An engine that only
/// refuses the input or answers empty does not.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) const fn is_present<E: Features>() -> bool {
    <E::ValueSpellings as Feature<E>>::PRESENT
}

/// Reading declared values back as the engine would store them.
#[allow(async_fn_in_trait)]
pub(crate) trait Feature<E: crate::emission::Engine + PlanningDialect> {
    const PRESENT: bool;

    /// Asks the engine how it reads every declared value (DECISIONS 101, 106).
    /// Required: every engine reads back what it stores, and there is no
    /// neutral answer to what that is.
    ///
    /// `type_routines_need_review` says that a routine a declared type's input
    /// path calls still awaits review, so a probe that would run it is left
    /// unasked (DEC-2181.2).
    async fn misspelt(
        dialect: &E,
        conn: &mut Conn,
        schema: &Schema,
        at: &CatalogNames,
        type_routines_need_review: bool,
    ) -> Result<Spellings, RowsError>;
}

/// Dispatches [`Feature::misspelt`] from a concrete `dialect` value.
pub(crate) async fn misspelt<E: Features>(
    dialect: &E,
    conn: &mut Conn,
    schema: &Schema,
    at: &CatalogNames,
    type_routines_need_review: bool,
) -> Result<Spellings, RowsError> {
    E::ValueSpellings::misspelt(dialect, conn, schema, at, type_routines_need_review).await
}

/// PostgreSQL reads each value back on the server.
pub(crate) struct Postgres;

impl Feature<pbps_pg::Postgres> for Postgres {
    const PRESENT: bool = true;

    /// Asks the server, leaving a partition's own default unasked while a
    /// routine awaits review.
    async fn misspelt(
        _dialect: &pbps_pg::Postgres,
        conn: &mut Conn,
        schema: &Schema,
        at: &CatalogNames,
        type_routines_need_review: bool,
    ) -> Result<Spellings, RowsError> {
        pbps_pg::catalog::misspelt(conn, schema, at, type_routines_need_review).await
    }
}

/// SQL Server reads each value back on the server.
pub(crate) struct Mssql;

impl Feature<pbps_mssql::Mssql> for Mssql {
    const PRESENT: bool = true;

    /// Asks the server; SQL Server has no type review for a probe to wait for.
    async fn misspelt(
        _dialect: &pbps_mssql::Mssql,
        conn: &mut Conn,
        schema: &Schema,
        at: &CatalogNames,
        _type_routines_need_review: bool,
    ) -> Result<Spellings, RowsError> {
        pbps_mssql::catalog::misspelt(conn, schema, at).await
    }
}

/// SQLite's model holds no value whose spelling it reads back yet.
pub(crate) struct Sqlite;

impl Feature<pbps_sqlite::dialect::Sqlite> for Sqlite {
    const PRESENT: bool = false;

    /// SQLite has no partitions and no session-dependent date/time types, and
    /// declared reference-data rows are not built on SQLite yet. An empty
    /// [`Spellings`] is honest only when no table declares rows or partitions;
    /// any table that does is refused by name rather than answered empty.
    async fn misspelt(
        _dialect: &pbps_sqlite::dialect::Sqlite,
        _conn: &mut Conn,
        schema: &Schema,
        _at: &CatalogNames,
        _type_routines_need_review: bool,
    ) -> Result<Spellings, RowsError> {
        for (name, table) in &schema.tables {
            if table.data.is_some() {
                return Err(RowsError::Unreadable {
                    table: name.clone(),
                    why: "declared row spellings are not checked on SQLite yet".into(),
                });
            }
            if table.partition_of.is_some() || table.partition_by.is_some() {
                return Err(RowsError::Unreadable {
                    table: name.clone(),
                    why: "SQLite has no partitions, so partition bound spellings do not apply"
                        .into(),
                });
            }
        }
        Ok(Spellings::default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::PlanSession;
    use crate::engine::plan_session::sqlite::test_support::{locked_file, now};
    use pbps_config::DialectName;
    use pbps_model::{
        Column, DataMode, PartitionBound, PartitionOf, PrimaryKey, Row, RowKey, Table, TableData,
        TableName,
    };

    /// What a connection that is not a server's says to a catalog read.
    const FOREIGN_QUERY: &str = "returning rows is not available on a SQLite connection";

    const NO_ROWS: &str = "declared row spellings are not checked on SQLite yet";
    const NO_PARTITIONS: &str =
        "SQLite has no partitions, so partition bound spellings do not apply";

    const fn present_of<E: Features>(_: &E) -> bool {
        is_present::<E>()
    }

    fn name() -> TableName {
        TableName::new("main", "items")
    }

    /// A schema of one table with an integer key, as `change` leaves it.
    fn schema(change: impl FnOnce(&mut Table)) -> Schema {
        let mut table = Table::default();
        table.columns.insert(
            "id".into(),
            Column::new("integer".parse().expect("column type")),
        );
        table.primary_key = Some(PrimaryKey {
            name: None,
            columns: vec!["id".into()],
            storage_parameters: Default::default(),
            filegroup: None,
        });
        change(&mut table);
        let mut schema = Schema::default();
        schema.tables.insert(name(), table);
        schema
    }

    fn plain() -> Schema {
        schema(|_| {})
    }

    fn rows(table: &mut Table) {
        table.data = Some(TableData {
            mode: DataMode::Ensure,
            rows: [(RowKey::from("1"), Row(Default::default()))].into(),
        });
    }

    fn with_rows() -> Schema {
        schema(rows)
    }

    fn partition(table: &mut Table) {
        table.partition_of = Some(PartitionOf {
            parent: TableName::new("main", "parent"),
            bound: PartitionBound::Default,
            columns: Default::default(),
        });
    }

    /// `dialect`'s answer on a SQLite file that another connection holds under
    /// an exclusive lock, so that any read of it fails.
    fn on_a_locked_file<E: Features>(
        dialect: &E,
        declared: &Schema,
        review: bool,
    ) -> Result<Spellings, RowsError> {
        let (_tmp, _locker, mut conn) = locked_file();
        now(misspelt(
            dialect,
            &mut conn,
            declared,
            &CatalogNames::new(),
            review,
        ))
    }

    /// What the position of `session` answers on the same kind of file.
    fn at_the_position<S: PlanSession>(
        session: &S,
        declared: &Schema,
    ) -> Result<Spellings, RowsError> {
        let (_tmp, _locker, mut conn) = locked_file();
        now(session.misspelt(
            &S::State::default(),
            &mut conn,
            declared,
            &CatalogNames::new(),
        ))
    }

    /// The table and the whole error of a read that failed.
    fn failed_read(answer: Result<Spellings, RowsError>) -> (TableName, String) {
        match answer {
            Err(RowsError::Read { table, source }) => (table, source.to_string()),
            other => panic!("expected a failed read, got {other:?}"),
        }
    }

    fn refused(answer: Result<Spellings, RowsError>) -> (TableName, String) {
        match answer {
            Err(RowsError::Unreadable { table, why }) => (table, why),
            other => panic!("expected a refusal, got {other:?}"),
        }
    }

    #[test]
    fn only_the_server_engines_ask_how_they_read_a_value() {
        assert!(is_present::<pbps_pg::Postgres>());
        assert!(is_present::<pbps_mssql::Mssql>());
        assert!(!is_present::<pbps_sqlite::dialect::Sqlite>());

        for &dialect in DialectName::ALL {
            let present =
                pbps_cli::with_plan_dialect!(crate::dialect_for(dialect), |d| { present_of(&d) });
            assert_eq!(present, dialect != DialectName::Sqlite, "{dialect:?}");
        }
    }

    #[test]
    fn postgres_asks_its_server_and_never_answers_empty_without_it() {
        let engine = pbps_pg::Postgres::new();
        for review in [false, true] {
            // Negative: not even a schema that declares nothing to ask about is
            // answered without the server.
            let (_, error) = failed_read(on_a_locked_file(&engine, &plain(), review));
            assert!(error.contains(FOREIGN_QUERY), "{error}");
        }
    }

    #[test]
    fn sql_server_asks_its_server_how_it_reads_a_declared_row() {
        let (table, error) = failed_read(on_a_locked_file(&pbps_mssql::Mssql, &with_rows(), false));
        assert_eq!(table, name());
        assert!(error.contains(FOREIGN_QUERY), "{error}");
        // Negative: with no row declared there is nothing to ask the server.
        let answer = on_a_locked_file(&pbps_mssql::Mssql, &plain(), false).expect("no query");
        assert_eq!(answer, Spellings::default());
    }

    #[test]
    fn sqlite_answers_empty_for_plain_tables_without_reading_its_file() {
        let engine = pbps_sqlite::dialect::Sqlite::default();
        for review in [false, true] {
            let answer = on_a_locked_file(&engine, &plain(), review).expect("nothing is read");
            assert_eq!(answer, Spellings::default());
        }
        // Negative: an answer that asks a server cannot pass on this connection.
        on_a_locked_file(&pbps_pg::Postgres::new(), &plain(), false).expect_err("PostgreSQL reads");
    }

    #[test]
    fn sqlite_refuses_declared_rows_and_partitions_by_table_rather_than_answering_empty() {
        let engine = pbps_sqlite::dialect::Sqlite::default();
        let partitioned = schema(|table| {
            table.partition_by = Some(pbps_model::PartitionBy {
                strategy: Default::default(),
                columns: vec!["id".into()],
                external: false,
            });
        });
        // A table with both is refused for its rows, which are looked at first.
        let both = schema(|table| {
            rows(table);
            partition(table);
        });
        for (declared, why) in [
            (with_rows(), NO_ROWS),
            (schema(partition), NO_PARTITIONS),
            (partitioned, NO_PARTITIONS),
            (both, NO_ROWS),
        ] {
            let (table, said) = refused(on_a_locked_file(&engine, &declared, false));
            assert_eq!(table, name());
            assert_eq!(said, why);
        }
        // Negative: the same table with neither is answered.
        on_a_locked_file(&engine, &plain(), false).expect("nothing to refuse");
    }

    #[test]
    fn the_postgres_position_asks_postgres() {
        let (_, error) = failed_read(at_the_position(&pbps_pg::Postgres::new(), &plain()));
        assert!(error.contains(FOREIGN_QUERY), "{error}");
        // Negative: the same schema asks SQLite's position nothing.
        at_the_position(&pbps_sqlite::dialect::Sqlite::default(), &plain())
            .expect("nothing is read");
    }

    #[test]
    fn the_sql_server_position_asks_sql_server() {
        let (table, error) = failed_read(at_the_position(&pbps_mssql::Mssql, &with_rows()));
        assert_eq!(table, name());
        assert!(error.contains(FOREIGN_QUERY), "{error}");
        // Negative: with no row declared its position has nothing to ask.
        let answer = at_the_position(&pbps_mssql::Mssql, &plain()).expect("no query");
        assert_eq!(answer, Spellings::default());
    }
}
