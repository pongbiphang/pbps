//! What logical replication consumers see of a plan's data changes
//! (DEC-2798.41).
//!
//! A change to the rows already in a table can reach a subscriber, or the
//! consumer of a logical slot, in a way the plan's statements do not say. A
//! connected plan answers two rows about that: `logical_slots`, the slots that
//! will decode the rows a new partition takes from its DEFAULT (DEC-1788.1),
//! and `numbered_column_fills`, the publications and slots that will miss the
//! numbers a new identity or `serial` column gives the rows already there
//! (DEC-1890.1). Neither refuses what it lists. Each final-order position asks
//! the two after its drop blockers, the slots first; the positions stay where
//! they are.
//!
//! [`Postgres`] reads its slots and publications. [`Mssql`] answers that
//! neither row applies. [`Sqlite`] answers the same, and refuses a partition
//! change, a partition made beside a DEFAULT and a numbered column, which its
//! model does not hold. [`Absent`] is for an engine with no step: it refuses
//! the changes the two rows are about, and otherwise answers that they do not
//! apply.

use pbps_cli::resolver::server::PlanningDialect;
use pbps_db::Conn;
use pbps_model::{ChangeSet, IdsFile, TableName};

use super::Features;
use crate::engine::ConnectedCheck;
use crate::engine::plan_session::defaults::{self, not_applicable};

/// Whether engine `E` lists logical replication consumers. An engine that only
/// says why it has none to list, or refuses the input, does not.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) const fn is_present<E: Features>() -> bool {
    <E::LogicalReplication as Feature<E>>::PRESENT
}

/// Saying which logical replication consumers a plan's data changes reach.
#[allow(async_fn_in_trait)]
pub(crate) trait Feature<E: crate::emission::Engine + PlanningDialect> {
    const PRESENT: bool;

    /// The `logical_slots` row: who decodes the rows this plan moves out of a
    /// DEFAULT partition.
    async fn logical_slots(
        dialect: &E,
        conn: &mut Conn,
        changes: &ChangeSet,
    ) -> anyhow::Result<ConnectedCheck>;

    /// The `numbered_column_fills` row: who misses the numbers a new identity
    /// or `serial` column gives the rows already there. `ids` finds the name
    /// the catalog has each table by.
    async fn numbered_column_fills(
        dialect: &E,
        conn: &mut Conn,
        changes: &ChangeSet,
        ids: &IdsFile,
    ) -> anyhow::Result<ConnectedCheck>;
}

/// Dispatches [`Feature::logical_slots`] from a concrete `dialect` value.
pub(crate) async fn logical_slots<E: Features>(
    dialect: &E,
    conn: &mut Conn,
    changes: &ChangeSet,
) -> anyhow::Result<ConnectedCheck> {
    E::LogicalReplication::logical_slots(dialect, conn, changes).await
}

/// Dispatches [`Feature::numbered_column_fills`] from a concrete `dialect` value.
pub(crate) async fn numbered_column_fills<E: Features>(
    dialect: &E,
    conn: &mut Conn,
    changes: &ChangeSet,
    ids: &IdsFile,
) -> anyhow::Result<ConnectedCheck> {
    E::LogicalReplication::numbered_column_fills(dialect, conn, changes, ids).await
}

/// Zero-size marker for engines with no step that lists replication consumers.
/// Its answers are the provided final-order position's.
#[allow(dead_code, reason = "available for engines that use the shared answer")]
pub(crate) struct Absent;

#[cfg_attr(
    not(test),
    allow(dead_code, reason = "no shipped engine names `Absent` here")
)]
impl Absent {
    pub(in crate::engine) fn check_logical_slots(
        engine: &'static str,
        changes: &ChangeSet,
    ) -> anyhow::Result<ConnectedCheck> {
        anyhow::ensure!(
            !changes.changes.iter().any(|p| matches!(
                p.change,
                pbps_model::Change::Table(pbps_model::TableChange::CreateTable {
                    beside_default: Some(_),
                    ..
                })
            )),
            "{engine} has no step that lists the logical slots that would decode the rows a new partition takes from its DEFAULT"
        );
        Ok(not_applicable(
            engine,
            "logical_slots",
            "the plan makes no partition beside a DEFAULT",
        ))
    }

    pub(in crate::engine) fn check_numbered_column_fills(
        engine: &'static str,
        changes: &ChangeSet,
    ) -> anyhow::Result<ConnectedCheck> {
        anyhow::ensure!(
            !changes.changes.iter().any(|p| matches!(
                &p.change,
                pbps_model::Change::Column(pbps_model::ColumnChange::AddColumn { column, .. })
                    if matches!(
                        column.value_source,
                        pbps_model::ValueSource::Identity(_) | pbps_model::ValueSource::Sequence(_)
                    )
            )),
            "{engine} has no step that lists the publications and slots that would miss the numbers a new identity or serial column gives the rows already there"
        );
        Ok(not_applicable(
            engine,
            "numbered_column_fills",
            "the plan adds no identity or serial column",
        ))
    }
}

impl<E: crate::emission::Engine + PlanningDialect> Feature<E> for Absent {
    const PRESENT: bool = false;

    /// Refuses a partition made beside a DEFAULT, which takes rows from it.
    async fn logical_slots(
        _dialect: &E,
        _conn: &mut Conn,
        changes: &ChangeSet,
    ) -> anyhow::Result<ConnectedCheck> {
        Self::check_logical_slots(E::NAME, changes)
    }

    /// Refuses a new identity or sequence column, which numbers the rows there.
    async fn numbered_column_fills(
        _dialect: &E,
        _conn: &mut Conn,
        changes: &ChangeSet,
        _ids: &IdsFile,
    ) -> anyhow::Result<ConnectedCheck> {
        Self::check_numbered_column_fills(E::NAME, changes)
    }
}

/// PostgreSQL's publications and logical slots, read from its catalog.
pub(crate) struct Postgres;

impl Feature<pbps_pg::Postgres> for Postgres {
    const PRESENT: bool = true;

    /// The logical replication slots that would decode the rows this plan moves
    /// out of a DEFAULT partition (#1788), listed and never refused: a slot's
    /// consumer may take a delete and an insert in its stride, and whether it
    /// does is what the operator allowing the move answers. A publication is
    /// another matter, refused by the pre-flight, since a subscriber is known to
    /// lose the rows. Asked only of a plan that makes a partition beside a
    /// DEFAULT; whether it moves any row is the apply's to count.
    async fn logical_slots(
        _dialect: &pbps_pg::Postgres,
        conn: &mut Conn,
        changes: &ChangeSet,
    ) -> anyhow::Result<ConnectedCheck> {
        let moving: Vec<String> = changes
            .changes
            .iter()
            .filter_map(|p| {
                if let pbps_model::Change::Table(pbps_model::TableChange::CreateTable {
                    name,
                    beside_default: Some(default),
                    ..
                }) = &p.change
                {
                    Some(format!(
                        "{default} into {name}",
                        default = default.shown(),
                        name = name.shown()
                    ))
                } else {
                    None
                }
            })
            .collect();
        if moving.is_empty() {
            return Ok(ConnectedCheck {
                name: "logical_slots",
                engine: "PostgreSQL",
                status: "not_applicable",
                message: "this plan makes no partition beside a DEFAULT, so it moves no rows"
                    .to_owned(),
            });
        }
        let slots = pbps_pg::impact::logical_slots(conn).await?;
        Ok(slots_listed(&moving, &slots))
    }

    /// What logical decoding misses of a plan's identity or `serial` column
    /// added to a table already there (#1890, DEC-1890.1), listed and never
    /// refused. The engine numbers every row already there in the table's
    /// rewrite, and measured on 18.6 that rewrite reaches no stream: a
    /// `test_decoding` slot shows an empty transaction, a `pgoutput` slot nothing,
    /// and a subscriber keeps the new column empty for those rows, while a row
    /// inserted afterwards arrives with its number. So the publications over the
    /// table and the database's logical slots are named, for whoever answers for
    /// their consumers. A table the plan creates is empty when made: it has no
    /// `AddColumn`, and its rows stream as they come.
    async fn numbered_column_fills(
        _dialect: &pbps_pg::Postgres,
        conn: &mut Conn,
        changes: &ChangeSet,
        ids: &pbps_model::IdsFile,
    ) -> anyhow::Result<ConnectedCheck> {
        use pbps_model::plan_names::At;
        let names = pbps_model::plan_names::PlanNames::of(&changes.changes, ids)?;
        let mut fills: Vec<(TableName, pbps_model::ColumnName)> = Vec::new();
        for (i, p) in changes.changes.iter().enumerate() {
            let pbps_model::Change::Column(pbps_model::ColumnChange::AddColumn {
                table,
                name,
                column,
                ..
            }) = &p.change
            else {
                continue;
            };
            let numbered = match column.value_source {
                pbps_model::ValueSource::Identity(_) | pbps_model::ValueSource::Sequence(_) => true,
                pbps_model::ValueSource::None
                | pbps_model::ValueSource::Default(_)
                | pbps_model::ValueSource::Generated(_) => false,
            };
            // The table under the name the catalog has it by now, after a
            // rename this plan may run first; none for one the plan creates.
            if let (true, Some(live)) = (numbered, names.stored(table, At::Before(i))) {
                fills.push((live, name.clone()));
            }
        }
        if fills.is_empty() {
            return Ok(ConnectedCheck {
                name: "numbered_column_fills",
                engine: "PostgreSQL",
                status: "not_applicable",
                message: "this plan adds no identity or serial column to a table already there"
                    .to_owned(),
            });
        }
        let mut publications = Vec::new();
        for (table, _) in &fills {
            if !publications
                .iter()
                .any(|(t, _): &(TableName, _)| t == table)
            {
                let found = pbps_pg::impact::publications_of(conn, table).await?;
                publications.push((table.clone(), found));
            }
        }
        let slots = pbps_pg::impact::logical_slots(conn).await?;
        Ok(fills_listed(&fills, &publications, &slots))
    }
}

/// [`logical_slots`]' answer over what the catalog said. Measured on 16 and
/// 18 with `test_decoding`: a move decodes as the DEFAULT's delete and the
/// new partition's insert.
fn slots_listed(moving: &[String], slots: &[(String, String)]) -> ConnectedCheck {
    let message = if slots.is_empty() {
        format!(
            "no logical replication slot on this database would decode the rows moved from {}",
            moving.join(", ")
        )
    } else {
        format!(
            "logical replication slot(s) {} on this database will decode each row moved from {} \
             as a delete and an insert",
            slots
                .iter()
                .map(|(slot, plugin)| format!(
                    "{} ({})",
                    pbps_model::escape::Escaped(slot),
                    pbps_model::escape::Escaped(plugin)
                ))
                .collect::<Vec<_>>()
                .join(", "),
            moving.join(", ")
        )
    };
    ConnectedCheck {
        name: "logical_slots",
        engine: "PostgreSQL",
        status: if slots.is_empty() { "passed" } else { "listed" },
        message,
    }
}

/// [`numbered_column_fills`]' answer over what the catalog said.
fn fills_listed(
    fills: &[(TableName, pbps_model::ColumnName)],
    publications: &[(TableName, Vec<(String, bool)>)],
    slots: &[(String, String)],
) -> ConnectedCheck {
    let columns = fills
        .iter()
        .map(|(table, column)| format!("{}.{}", table.shown(), column.shown()))
        .collect::<Vec<_>>()
        .join(", ");
    let mut streams = Vec::new();
    let mut clauses = Vec::new();
    for (table, found) in publications {
        let mut whole = Vec::new();
        for (name, lists_columns) in found {
            if *lists_columns {
                clauses.push(format!(
                    "publication {} over {} lists its columns, so it publishes none of the \
                     added column(s) until they are added to its list",
                    pbps_model::escape::Escaped(name),
                    table.shown()
                ));
            } else {
                whole.push(pbps_model::escape::Escaped(name).to_string());
            }
        }
        if !whole.is_empty() {
            streams.push(format!(
                "publication(s) {} over {}",
                whole.join(", "),
                table.shown()
            ));
        }
    }
    if !slots.is_empty() {
        streams.push(format!(
            "logical replication slot(s) {} on this database",
            slots
                .iter()
                .map(|(slot, plugin)| format!(
                    "{} ({})",
                    pbps_model::escape::Escaped(slot),
                    pbps_model::escape::Escaped(plugin)
                ))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    if !streams.is_empty() {
        clauses.insert(
            0,
            format!(
                "{} will not carry those numbers, and a consumer keeps them empty until it takes \
                 a new snapshot of the table",
                streams.join("; ")
            ),
        );
    }
    let (status, message) = if clauses.is_empty() {
        (
            "passed",
            format!(
                "no publication or logical replication slot would miss the numbers {columns} \
                 gives the rows already there"
            ),
        )
    } else {
        (
            "listed",
            format!(
                "{columns} numbers the rows already there in a table rewrite, which logical \
                 decoding does not stream: {}",
                clauses.join("; ")
            ),
        )
    };
    ConnectedCheck {
        name: "numbered_column_fills",
        engine: "PostgreSQL",
        status,
        message,
    }
}

/// SQL Server's model moves no rows into a partition and reads no logical
/// decoding.
pub(crate) struct Mssql;

impl Feature<pbps_mssql::Mssql> for Mssql {
    const PRESENT: bool = false;

    /// SQL Server has no partition this model moves rows into.
    async fn logical_slots(
        _dialect: &pbps_mssql::Mssql,
        _conn: &mut Conn,
        _changes: &ChangeSet,
    ) -> anyhow::Result<ConnectedCheck> {
        Ok(ConnectedCheck {
            name: "logical_slots",
            engine: "SQL Server",
            status: "not_applicable",
            message: "SQL Server has no partition this model moves rows into".to_owned(),
        })
    }

    /// SQL Server has no logical decoding this model reads.
    async fn numbered_column_fills(
        _dialect: &pbps_mssql::Mssql,
        _conn: &mut Conn,
        _changes: &ChangeSet,
        _ids: &IdsFile,
    ) -> anyhow::Result<ConnectedCheck> {
        Ok(ConnectedCheck {
            name: "numbered_column_fills",
            engine: "SQL Server",
            status: "not_applicable",
            message: "SQL Server has no logical decoding this model reads".to_owned(),
        })
    }
}

/// SQLite has neither, and refuses the changes that would need one. Neither
/// answer reads the file, so neither checks the connection: SQLite's position
/// has done that before it asks.
pub(crate) struct Sqlite;

impl Feature<pbps_sqlite::dialect::Sqlite> for Sqlite {
    const PRESENT: bool = false;

    /// Refuses a partition change or a partition made beside a DEFAULT.
    async fn logical_slots(
        _dialect: &pbps_sqlite::dialect::Sqlite,
        _conn: &mut Conn,
        changes: &ChangeSet,
    ) -> anyhow::Result<ConnectedCheck> {
        use pbps_model::{Change, TableChange};
        let no_slots = "SQLite has no partitions or logical replication slots";
        anyhow::ensure!(
            !changes.changes.iter().any(|p| matches!(
                p.change,
                Change::Table(TableChange::CreateTable {
                    beside_default: Some(_),
                    ..
                }) | Change::Partition(_)
            )),
            "{no_slots}"
        );
        Ok(defaults::not_applicable(
            "SQLite",
            "logical_slots",
            no_slots,
        ))
    }

    /// Refuses a new identity or sequence column.
    async fn numbered_column_fills(
        _dialect: &pbps_sqlite::dialect::Sqlite,
        _conn: &mut Conn,
        changes: &ChangeSet,
        _ids: &IdsFile,
    ) -> anyhow::Result<ConnectedCheck> {
        use pbps_model::{Change, ColumnChange, ValueSource};
        let no_num = "SQLite has no identity or sequence columns and no logical decoding";
        anyhow::ensure!(
            !changes.changes.iter().any(|p| matches!(
                &p.change,
                Change::Column(ColumnChange::AddColumn { column, .. })
                    if matches!(column.value_source, ValueSource::Identity(_) | ValueSource::Sequence(_))
            )),
            "{no_num}"
        );
        Ok(defaults::not_applicable(
            "SQLite",
            "numbered_column_fills",
            no_num,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::plan_session::sqlite::test_support::{TempDb, now};
    use crate::engine::plan_session::{FinalOrderChecks, Frame, PlanSession};
    use pbps_config::DialectName;
    use pbps_model::{
        Change, Column, ColumnChange, Identity, IndexChange, OwnedSequence, PartitionChange,
        PlannedChange, Schema, StateKind, StateSnapshot, Table, TableChange, Uid, UidKind,
        ValueSource,
    };

    /// An engine that does not exist, for the answers that take only its name.
    const THIRD: &str = "thirdsql";

    /// What a connection that is not PostgreSQL's says to the slot read.
    const FOREIGN_SLOTS: &str = "a query returning rows is not available on a SQLite connection";

    /// What it says to the publication read, which binds the table's name.
    const FOREIGN_PUBLICATIONS: &str =
        "a parameterized query returning rows is not available on a SQLite connection";

    fn plan(changes: Vec<Change>) -> ChangeSet {
        ChangeSet {
            changes: changes.into_iter().map(PlannedChange::new).collect(),
        }
    }

    fn create_table(name: &str, beside: Option<&str>) -> Change {
        Change::Table(TableChange::CreateTable {
            uid: Uid::derived(UidKind::Table, name, 0),
            name: name.parse().unwrap(),
            table: Box::new(Table::default()),
            beside_default: beside.map(|name| name.parse().unwrap()),
            moves_at_most: None,
        })
    }

    /// A partition made beside `app.d`, which takes rows from it.
    fn beside_default() -> Change {
        create_table("app.p", Some("app.d"))
    }

    fn add_column(table: &str, source: ValueSource) -> Change {
        let mut column = Column::new("int".parse().unwrap());
        column.value_source = source;
        Change::Column(ColumnChange::AddColumn {
            uid: Uid::derived(UidKind::Column, &format!("{table}.n"), 0),
            table: table.parse().unwrap(),
            name: "n".into(),
            column: Box::new(column),
        })
    }

    fn identity(table: &str) -> Change {
        add_column(table, ValueSource::Identity(Identity::new(1, 1)))
    }

    fn sequence(table: &str) -> Change {
        add_column(table, ValueSource::Sequence(OwnedSequence::serial()))
    }

    fn detach() -> Change {
        Change::Partition(PartitionChange::DetachPartition {
            uid: Uid::derived(UidKind::Table, "app.q", 0),
            table: "app.q".parse().unwrap(),
            parent: "app.t".parse().unwrap(),
            names: Vec::new(),
            shape: Box::new(Table::default()),
        })
    }

    /// Changes that move no row and number none.
    fn plain_changes() -> Vec<Change> {
        vec![
            create_table("app.u", None),
            add_column("app.t", ValueSource::None),
        ]
    }

    fn plain() -> ChangeSet {
        plan(plain_changes())
    }

    fn slots<E: Features>(dialect: &E, changes: &ChangeSet) -> anyhow::Result<ConnectedCheck> {
        let (_tmp, mut conn) = TempDb::create();
        now(logical_slots(dialect, &mut conn, changes))
    }

    fn fills<E: Features>(dialect: &E, changes: &ChangeSet) -> anyhow::Result<ConnectedCheck> {
        let (_tmp, mut conn) = TempDb::create();
        let ids = crate::plan_fixture::ids(changes);
        now(numbered_column_fills(dialect, &mut conn, changes, &ids))
    }

    /// A row as its name, engine, status and message.
    fn fields(row: ConnectedCheck) -> (&'static str, &'static str, &'static str, String) {
        (row.name, row.engine, row.status, row.message)
    }

    fn row(
        name: &'static str,
        engine: &'static str,
        message: &str,
    ) -> (&'static str, &'static str, &'static str, String) {
        (name, engine, "not_applicable", message.to_owned())
    }

    fn refusal(answer: anyhow::Result<ConnectedCheck>) -> String {
        answer.expect_err("the change is refused").to_string()
    }

    /// `dialect`'s final-order checks of `changes` on a SQLite connection,
    /// against a recorded state that holds nothing.
    fn final_order<E: PlanSession>(
        dialect: &E,
        changes: Vec<Change>,
    ) -> anyhow::Result<FinalOrderChecks> {
        let (_tmp, mut conn) = TempDb::create();
        let changes = plan(changes);
        let ids = crate::plan_fixture::ids(&changes);
        let schema = Schema::default();
        let stored_ids = IdsFile::default();
        let recorded = pbps_diff::Side {
            schema: &schema,
            ids: &stored_ids,
        };
        let written = pbps_diff::Side {
            schema: &schema,
            ids: &ids,
        };
        let hints = pbps_model::Hints::default();
        let baseline = StateSnapshot::new(
            StateKind::Baseline,
            pbps_dialect::Dialect::name(dialect),
            schema.clone(),
            stored_ids.clone(),
            "test",
        );
        let frame = Frame {
            label: "test.db",
            recorded,
            written,
            base: recorded,
            declared: written,
            hints: &hints,
            baseline: &baseline,
        };
        now(dialect.check_final_order(&E::State::default(), &mut conn, &changes, frame))
    }

    const fn present_of<E: Features>(_: &E) -> bool {
        is_present::<E>()
    }

    #[test]
    fn only_postgres_lists_logical_replication_consumers() {
        assert!(is_present::<pbps_pg::Postgres>());
        assert!(!is_present::<pbps_mssql::Mssql>());
        assert!(!is_present::<pbps_sqlite::dialect::Sqlite>());

        for &dialect in DialectName::ALL {
            let present =
                pbps_cli::with_plan_dialect!(crate::dialect_for(dialect), |d| { present_of(&d) });
            assert_eq!(present, dialect == DialectName::Postgres, "{dialect:?}");
        }
    }

    #[test]
    fn absent_answers_that_neither_row_applies_where_a_plan_moves_and_numbers_nothing() {
        assert_eq!(
            fields(Absent::check_logical_slots(THIRD, &plain()).unwrap()),
            row(
                "logical_slots",
                THIRD,
                "thirdsql has no step for this check: the plan makes no partition beside a \
                 DEFAULT"
            )
        );
        assert_eq!(
            fields(Absent::check_numbered_column_fills(THIRD, &plain()).unwrap()),
            row(
                "numbered_column_fills",
                THIRD,
                "thirdsql has no step for this check: the plan adds no identity or serial column"
            )
        );
        // The trait's answers name the engine that asks.
        let engine = pbps_sqlite::dialect::Sqlite::default();
        let (_tmp, mut conn) = TempDb::create();
        let slots = now(<Absent as Feature<_>>::logical_slots(
            &engine,
            &mut conn,
            &plain(),
        ))
        .unwrap();
        assert_eq!(slots.engine, "SQLite");
        let fills = now(<Absent as Feature<_>>::numbered_column_fills(
            &engine,
            &mut conn,
            &plain(),
            &IdsFile::default(),
        ))
        .unwrap();
        assert_eq!(fills.engine, "SQLite");
    }

    #[test]
    fn absent_refuses_the_move_and_the_numbers_it_cannot_list() {
        let moved = plan(vec![beside_default()]);
        assert_eq!(
            refusal(Absent::check_logical_slots(THIRD, &moved)),
            "thirdsql has no step that lists the logical slots that would decode the rows a new \
             partition takes from its DEFAULT"
        );
        for numbered in [identity("app.t"), sequence("app.t")] {
            let numbered = plan(vec![numbered]);
            assert_eq!(
                refusal(Absent::check_numbered_column_fills(THIRD, &numbered)),
                "thirdsql has no step that lists the publications and slots that would miss the \
                 numbers a new identity or serial column gives the rows already there"
            );
            // Negative: each answers only for its own change.
            Absent::check_logical_slots(THIRD, &numbered).unwrap();
        }
        Absent::check_numbered_column_fills(THIRD, &moved).unwrap();

        let engine = pbps_sqlite::dialect::Sqlite::default();
        let (_tmp, mut conn) = TempDb::create();
        let slots = now(<Absent as Feature<_>>::logical_slots(
            &engine, &mut conn, &moved,
        ));
        assert!(refusal(slots).starts_with("SQLite has no step that lists the logical slots"));
        let fills = now(<Absent as Feature<_>>::numbered_column_fills(
            &engine,
            &mut conn,
            &plan(vec![identity("app.t")]),
            &IdsFile::default(),
        ));
        assert!(refusal(fills).starts_with("SQLite has no step that lists the publications"));
    }

    #[test]
    fn sql_server_answers_both_rows_without_reading_even_where_a_plan_moves_and_numbers_rows() {
        let engine = pbps_mssql::Mssql;
        for changes in [
            plan(Vec::new()),
            plan(vec![beside_default(), identity("app.t"), detach()]),
        ] {
            assert_eq!(
                fields(slots(&engine, &changes).unwrap()),
                row(
                    "logical_slots",
                    "SQL Server",
                    "SQL Server has no partition this model moves rows into"
                )
            );
            assert_eq!(
                fields(fills(&engine, &changes).unwrap()),
                row(
                    "numbered_column_fills",
                    "SQL Server",
                    "SQL Server has no logical decoding this model reads"
                )
            );
        }
    }

    #[test]
    fn sqlite_answers_that_neither_row_applies_where_a_plan_moves_and_numbers_nothing() {
        let engine = pbps_sqlite::dialect::Sqlite::default();
        assert_eq!(
            fields(slots(&engine, &plain()).unwrap()),
            row(
                "logical_slots",
                "SQLite",
                "SQLite has no step for this check: SQLite has no partitions or logical \
                 replication slots"
            )
        );
        assert_eq!(
            fields(fills(&engine, &plain()).unwrap()),
            row(
                "numbered_column_fills",
                "SQLite",
                "SQLite has no step for this check: SQLite has no identity or sequence columns \
                 and no logical decoding"
            )
        );
    }

    #[test]
    fn sqlite_refuses_a_partition_change_under_the_replication_sentence() {
        let engine = pbps_sqlite::dialect::Sqlite::default();
        for change in [beside_default(), detach()] {
            assert_eq!(
                refusal(slots(&engine, &plan(vec![change]))),
                "SQLite has no partitions or logical replication slots"
            );
        }
        // Negative: a numbered column is the other answer's to refuse.
        slots(&engine, &plan(vec![identity("app.t")])).unwrap();
    }

    #[test]
    fn sqlite_refuses_a_new_identity_or_sequence_column() {
        let engine = pbps_sqlite::dialect::Sqlite::default();
        for change in [identity("app.t"), sequence("app.t")] {
            assert_eq!(
                refusal(fills(&engine, &plan(vec![change]))),
                "SQLite has no identity or sequence columns and no logical decoding"
            );
        }
        // Negative: a partition is the other answer's to refuse.
        fills(&engine, &plan(vec![beside_default(), detach()])).unwrap();
    }

    #[test]
    fn postgres_reads_nothing_where_a_plan_moves_and_numbers_no_rows() {
        let engine = pbps_pg::Postgres::new();
        // The last plan numbers a column of a table it creates, which holds no
        // row when the column is made.
        for changes in [
            plan(Vec::new()),
            plain(),
            plan(vec![create_table("app.u", None), identity("app.u")]),
        ] {
            assert_eq!(
                fields(slots(&engine, &changes).unwrap()),
                row(
                    "logical_slots",
                    "PostgreSQL",
                    "this plan makes no partition beside a DEFAULT, so it moves no rows"
                )
            );
            assert_eq!(
                fields(fills(&engine, &changes).unwrap()),
                row(
                    "numbered_column_fills",
                    "PostgreSQL",
                    "this plan adds no identity or serial column to a table already there"
                )
            );
        }
    }

    #[test]
    fn postgres_reads_the_target_for_the_rows_a_plan_moves_or_numbers() {
        let engine = pbps_pg::Postgres::new();
        let moved = plan(vec![beside_default()]);
        let error = refusal(slots(&engine, &moved));
        assert!(error.starts_with(FOREIGN_SLOTS), "{error}");
        // Negative: a move numbers nothing, and numbers move nothing.
        fills(&engine, &moved).expect("no publication is read");
        for numbered in [identity("app.t"), sequence("app.t")] {
            let numbered = plan(vec![numbered]);
            let error = refusal(fills(&engine, &numbered));
            assert!(error.starts_with(FOREIGN_PUBLICATIONS), "{error}");
            slots(&engine, &numbered).expect("no slot is read");
        }
    }

    #[test]
    fn postgres_asks_the_slots_before_the_numbered_fills_at_the_final_order() {
        let engine = pbps_pg::Postgres::new();
        let refused = |changes| {
            final_order(&engine, changes)
                .expect_err("the target is read")
                .to_string()
        };
        let error = refused(vec![identity("app.t"), beside_default()]);
        assert!(error.starts_with(FOREIGN_SLOTS), "{error}");
        // Each is asked: either change alone reaches its own read.
        let error = refused(vec![beside_default()]);
        assert!(error.starts_with(FOREIGN_SLOTS), "{error}");
        let error = refused(vec![identity("app.t")]);
        assert!(error.starts_with(FOREIGN_PUBLICATIONS), "{error}");
        // A drop's dependencies are read before either row: the numbered
        // column's publication read is not what fails here.
        let drop = Change::Index(IndexChange::DropIndex {
            table: "app.t".parse().unwrap(),
            name: "ix".into(),
        });
        let error = refused(vec![identity("app.t"), drop]);
        assert!(error.contains(FOREIGN_SLOTS), "{error}");
        // Negative: a plan that reaches neither passes, with both rows.
        let checks = final_order(&engine, plain_changes()).expect("nothing to read");
        assert_eq!(checks.logical_slots.name, "logical_slots");
        assert_eq!(checks.numbered_column_fills.name, "numbered_column_fills");
        assert_eq!(checks.logical_slots.engine, "PostgreSQL");
        assert_eq!(checks.numbered_column_fills.engine, "PostgreSQL");
    }

    #[test]
    fn sql_server_takes_both_rows_from_the_feature_at_the_final_order() {
        let checks = final_order(
            &pbps_mssql::Mssql,
            vec![beside_default(), identity("app.t")],
        )
        .expect("no key is dropped, so nothing is read");
        assert_eq!(
            fields(checks.logical_slots),
            row(
                "logical_slots",
                "SQL Server",
                "SQL Server has no partition this model moves rows into"
            )
        );
        assert_eq!(
            fields(checks.numbered_column_fills),
            row(
                "numbered_column_fills",
                "SQL Server",
                "SQL Server has no logical decoding this model reads"
            )
        );
    }

    #[test]
    fn sqlite_asks_the_slots_before_the_numbered_fills_after_its_drop_blockers() {
        let engine = pbps_sqlite::dialect::Sqlite::default();
        let refused = |changes| {
            final_order(&engine, changes)
                .expect_err("the plan is refused")
                .to_string()
        };
        assert_eq!(
            refused(vec![
                identity("main.t"),
                create_table("main.p", Some("main.d"))
            ]),
            "SQLite has no partitions or logical replication slots"
        );
        assert_eq!(
            refused(vec![identity("main.t")]),
            "SQLite has no identity or sequence columns and no logical decoding"
        );
        // A drop the target cannot answer for is refused before either.
        let drop = Change::Table(TableChange::DropTable {
            uid: Uid::derived(UidKind::Table, "main.gone", 0),
            name: "main.gone".parse().unwrap(),
            detach_from: None,
        });
        let moved = create_table("main.p", Some("main.d"));
        let error = refused(vec![identity("main.t"), moved, drop]);
        assert!(error.contains("main.gone"), "{error}");
        // Negative: a plan that reaches neither passes, with both rows.
        let checks =
            final_order(&engine, vec![create_table("main.u", None)]).expect("nothing to refuse");
        assert_eq!(checks.logical_slots.status, "not_applicable");
        assert_eq!(checks.numbered_column_fills.status, "not_applicable");
    }

    /// A logical slot on the database is listed with its plugin, by the
    /// moves it would decode, and never refused; none is a pass that still
    /// names the move (#1788).
    #[test]
    fn logical_slots_are_listed_not_refused() {
        let moving = vec!["app.ev_rest into app.ev_2025".to_owned()];
        let listed = slots_listed(
            &moving,
            &[
                ("cdc".to_owned(), "pgoutput".to_owned()),
                ("debezium".to_owned(), "decoderbufs".to_owned()),
            ],
        );
        assert_eq!(listed.status, "listed");
        assert_eq!(
            listed.message,
            "logical replication slot(s) cdc (pgoutput), debezium (decoderbufs) on this \
             database will decode each row moved from app.ev_rest into app.ev_2025 as a delete \
             and an insert"
        );
        // Negative: no slot is not a listing.
        let none = slots_listed(&moving, &[]);
        assert_eq!(none.status, "passed");
        assert!(
            none.message.contains("no logical replication slot")
                && none.message.contains("app.ev_rest into app.ev_2025"),
            "{}",
            none.message
        );
    }

    #[test]
    fn numbered_column_fill_messages_are_shown_once_in_every_format() {
        const RAW: &str = "name\nline\r\u{1b}[31m\u{9b}\\\u{202e}名前";
        const SHOWN: &str = r"name\nline\r\u{1b}[31m\u{9b}\\\u{202e}名前";
        let table = TableName::new("app", RAW);
        let fills = [(table.clone(), RAW.into())];
        for listed in [false, true] {
            let publications = if listed {
                vec![(
                    table.clone(),
                    vec![("whole".into(), false), ("cols".into(), true)],
                )]
            } else {
                Vec::new()
            };
            let check = fills_listed(&fills, &publications, &[]);
            assert_eq!(check.status, if listed { "listed" } else { "passed" });
            let expected = |name: &str| {
                if listed {
                    format!(
                        "app.{name}.{name} numbers the rows already there in a table rewrite, \
                         which logical decoding does not stream: publication(s) whole over \
                         app.{name} will not carry those numbers, and a consumer keeps them \
                         empty until it takes a new snapshot of the table; publication cols over \
                         app.{name} lists its columns, so it publishes none of the added \
                         column(s) until they are added to its list"
                    )
                } else {
                    format!(
                        "no publication or logical replication slot would miss the numbers \
                         app.{name}.{name} gives the rows already there"
                    )
                }
            };
            assert_eq!(check.message, expected(SHOWN));
            assert_eq!(
                serde_json::to_value(&check).unwrap()["message"],
                expected(SHOWN)
            );
            // An escaped-looking identifier is a different column, not an alias.
            let literal = fills_listed(&[(table.clone(), SHOWN.into())], &publications, &[]);
            assert_ne!(literal.message, check.message);
        }
    }

    /// A numbered column added to a table already there names each
    /// publication over the table and each logical slot, and refuses
    /// nothing; with neither it passes, still naming the column (#1890).
    #[test]
    fn a_numbered_column_fill_lists_the_streams_that_miss_it() {
        let t: TableName = "app.t".parse().unwrap();
        let u: TableName = "app.u".parse().unwrap();
        let fills = vec![(t.clone(), "n".into()), (u.clone(), "m".into())];
        let listed = fills_listed(
            &fills,
            &[
                (
                    t.clone(),
                    vec![
                        ("cdc".into(), false),
                        ("cols".into(), true),
                        ("every".into(), false),
                    ],
                ),
                (u.clone(), Vec::new()),
            ],
            &[("debezium".to_owned(), "pgoutput".to_owned())],
        );
        assert_eq!(listed.status, "listed");
        assert_eq!(
            listed.message,
            "app.t.n, app.u.m numbers the rows already there in a table rewrite, which logical \
             decoding does not stream: publication(s) cdc, every over app.t; logical \
             replication slot(s) debezium (pgoutput) on this database will not carry those \
             numbers, and a consumer keeps them empty until it takes a new snapshot of the table; \
             publication cols over app.t lists its columns, so it publishes none of the added \
             column(s) until they are added to its list"
        );
        let columns_only = fills_listed(
            &fills[..1],
            &[(t.clone(), vec![("cols".into(), true)])],
            &[],
        );
        assert_eq!(columns_only.status, "listed");
        assert!(columns_only.message.contains(
            "publication cols over app.t lists its columns, so it publishes none of the added \
             column(s) until they are added to its list"
        ));
        assert!(!columns_only.message.contains("new snapshot"));
        let slots_only = fills_listed(
            &fills[..1],
            &[(t.clone(), Vec::new())],
            &[("s".to_owned(), "test_decoding".to_owned())],
        );
        assert_eq!(slots_only.status, "listed");
        // Negative: no publication and no slot is a pass, not a listing.
        let none = fills_listed(&fills[..1], &[(t, Vec::new())], &[]);
        assert_eq!(none.status, "passed");
        assert_eq!(
            none.message,
            "no publication or logical replication slot would miss the numbers app.t.n gives \
             the rows already there"
        );
    }
}
