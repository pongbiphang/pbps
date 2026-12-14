//! The transaction a plan's statements run in. Apply and the rehearsal both
//! open it here, from the statements, so neither chooses for itself: a table
//! rebuild's run with foreign keys off, behind the guard, and every other
//! plan's in the dialect's own (item 8 of #2950, DEC-2950.25).

use anyhow::Context as _;
use pbps_db::sqlite::{Committed, ForeignKeysOff};
use pbps_db::{Conn, DbError};
use pbps_dialect::{Statement, TransactionFraming};
use pbps_model::ChangeSet;
use pbps_sqlite::rehearsal::{self, Resolution};

pub(crate) enum PlanTransaction<'a> {
    Plain {
        conn: &'a mut Conn,
        framing: TransactionFraming,
    },
    Rebuilding {
        guard: ForeignKeysOff<'a>,
        /// What did not resolve before the first statement.
        before: Resolution,
    },
    /// An edit of a table's stored text (#3485): the dialect's transaction,
    /// whose statements turn a switch of the connection on.
    Editing {
        conn: Switched<'a>,
        framing: TransactionFraming,
    },
}

/// The connection of a transaction that edits a stored text. Where this is
/// dropped, after a commit, a rollback or a way out by neither, whatever is
/// still open is rolled back and `writable_schema`, which a rollback leaves on,
/// is turned off. A connection on which either fails is closed, so that an edit
/// nobody confirmed cannot be committed through it.
pub(crate) struct Switched<'a>(&'a mut Conn, TransactionFraming);

impl Drop for Switched<'_> {
    fn drop(&mut self) {
        if let Some(c) = self.0.sqlite() {
            // The rollback first: after a rollback alone a connection can
            // still answer the edited text, which the reset that follows
            // drops. With nothing left open, the rollback is no error.
            let ended = c.rollback(&self.1);
            let reset = pbps_sqlite::schema_edit::reset(c);
            if ended.is_err() || reset.is_err() {
                c.close();
            }
        }
    }
}

/// What a rebuild's verdict found that the plan would leave broken. The
/// transaction has been rolled back.
#[derive(Debug, thiserror::Error)]
#[error(
    "the plan leaves objects that no longer resolve:\n  {}\n\nNothing has been applied — the \
     transaction was rolled back.",
    .0.join("\n  ")
)]
pub(crate) struct Unresolved(pub(crate) Vec<String>);

/// A commit that took.
#[derive(Default)]
pub(crate) struct Closed {
    /// Why the connection had to be closed after it, where it had to.
    pub(crate) connection: Option<DbError>,
    /// What the verdict could not ask before the first statement, and so
    /// cannot call new.
    pub(crate) not_compared: Vec<String>,
}

impl<'a> PlanTransaction<'a> {
    pub(crate) async fn open(
        conn: &'a mut Conn,
        framing: TransactionFraming,
        statements: &[Statement],
    ) -> anyhow::Result<Self> {
        if statements
            .iter()
            .all(|statement| statement.rebuild.is_none())
        {
            // A framing of several statements can fail after the first has
            // opened a transaction.
            if let Err(error) = conn.begin(&framing).await {
                let _ = conn.rollback(&framing).await;
                return Err(error.into());
            }
            // Asked of the statements, so no caller chooses it: one look at
            // each, and nothing held for the plan that edits none.
            if statements
                .iter()
                .any(|statement| statement.schema_edit.is_some())
            {
                return Ok(Self::Editing {
                    conn: Switched(conn, framing.clone()),
                    framing,
                });
            }
            return Ok(Self::Plain { conn, framing });
        }
        let mut guard = conn.begin_without_foreign_keys(&framing)?;
        let before = guard
            .enforcing(rehearsal::resolution)
            .context("cannot ask what resolves before the rebuild")?;
        Ok(Self::Rebuilding { guard, before })
    }

    /// Whether this is a rebuild's transaction.
    pub(crate) fn rebuilds(&self) -> bool {
        matches!(self, Self::Rebuilding { .. })
    }

    pub(crate) fn conn(&mut self) -> &mut Conn {
        match self {
            Self::Plain { conn, .. } => conn,
            Self::Editing { conn, .. } => conn.0,
            Self::Rebuilding { guard, .. } => guard.conn(),
        }
    }

    /// Commits. A rebuild's transaction first takes its verdict, whoever asks
    /// for the commit: with foreign keys off the engine commits an orphan
    /// without a word, and there is no way to this commit around it. `changes`
    /// says which names the plan moved. Every `Err` has rolled back.
    pub(crate) async fn commit(self, changes: &ChangeSet) -> anyhow::Result<Closed> {
        match self {
            Self::Plain { conn, framing } => commit_plain(conn, &framing).await,
            Self::Editing { conn, framing } => commit_plain(conn.0, &framing).await,
            // Dropping the guard rolls back, so every early return does.
            Self::Rebuilding { mut guard, before } => {
                let compared = guard
                    .enforcing(|c| rehearsal::compare(c, &before, changes))
                    .context(
                        "cannot ask what resolves after the rebuild. Nothing has been applied — \
                         the transaction was rolled back.",
                    )?;
                if !compared.broken.is_empty() {
                    return Err(Unresolved(compared.broken).into());
                }
                let connection = match guard
                    .commit()
                    .context("the transaction could not be committed")?
                {
                    Committed::Restored => None,
                    Committed::ConnectionClosed(why) => Some(why),
                };
                Ok(Closed {
                    connection,
                    not_compared: compared.not_compared,
                })
            }
        }
    }

    /// Its own failure must not replace the one that asked for it.
    pub(crate) async fn rollback(self) {
        match self {
            Self::Plain { conn, framing } => {
                let _ = conn.rollback(&framing).await;
            }
            Self::Editing { conn, framing } => {
                let _ = conn.0.rollback(&framing).await;
            }
            Self::Rebuilding { guard, .. } => {
                let _ = guard.rollback();
            }
        }
    }
}

async fn commit_plain(conn: &mut Conn, framing: &TransactionFraming) -> anyhow::Result<Closed> {
    if let Err(error) = conn.commit(framing).await {
        let _ = conn.rollback(framing).await;
        return Err(anyhow::Error::new(error).context("the transaction could not be committed"));
    }
    Ok(Closed::default())
}

#[cfg(test)]
mod tests {
    use super::*;
    use pbps_dialect::Dialect as _;

    /// Fields drop in this order: the connection closes before its directory
    /// is removed.
    struct File {
        conn: Conn,
        _dir: Directory,
    }

    struct Directory(std::path::PathBuf);

    impl Drop for Directory {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn file(setup: &[impl AsRef<str>]) -> File {
        let dir = std::env::temp_dir().join(format!(
            "pbps-plan-transaction-{}-{:032x}",
            std::process::id(),
            rand::random::<u128>()
        ));
        std::fs::create_dir_all(&dir).expect("a temporary directory");
        let dir = Directory(dir);
        let path = dir.0.join("test.db");
        let mut conn = Conn::create(pbps_db::Driver::Sqlite, path.to_str().expect("UTF-8 path"))
            .expect("the file is created");
        run(async {
            for sql in setup.iter().map(AsRef::as_ref) {
                conn.execute(sql).await.expect(sql);
            }
        });
        File { conn, _dir: dir }
    }

    fn run<T>(future: impl std::future::Future<Output = T>) -> T {
        crate::db::runtime().unwrap().block_on(future)
    }

    fn marked() -> Statement {
        let mut statement = Statement::new("SELECT 1");
        statement.rebuild = Some(pbps_dialect::RebuildCheck {
            table: pbps_model::TableName::new("main", "t"),
            columns: Vec::new(),
            layout: Default::default(),
            statistics: false,
            max_rows: pbps_model::DEFAULT_REBUILD_MAX_ROWS,
            key_changes: false,
            sequence: None,
            new_key: None,
        });
        statement
    }

    /// The statements of an edit of the stored text of `table`.
    fn edit_of(table: &str) -> Vec<Statement> {
        let edit = pbps_model::StoredRetype {
            uid: pbps_model::Uid::derived(pbps_model::UidKind::Column, table, 1),
            column: "a".to_owned().into(),
            from: "varchar(10)".parse().expect("a type"),
            to: "text".parse().expect("a type"),
        };
        let change = pbps_model::Change::Table(pbps_model::TableChange::EditStoredTypes {
            uid: pbps_model::Uid::derived(pbps_model::UidKind::Table, table, 0),
            name: pbps_model::TableName::new("main", table),
            stored: format!("CREATE TABLE {table} (a varchar(10))"),
            columns: vec![edit],
        });
        let dialect = pbps_sqlite::dialect::Sqlite::default();
        let ordered = pbps_diff::order::singleton(
            pbps_model::PlannedChange::new(change),
            pbps_model::PlanMode::Transactional,
            &dialect,
        );
        let ordered: &dyn pbps_diff::order::PlanView<pbps_sqlite::dialect::Sqlite> = &ordered;
        pbps_dialect::lower::lower_all(ordered, &dialect)
            .expect("emits")
            .statements()
            .to_vec()
    }

    /// What every way out of an edit's transaction leaves: the switch off, no
    /// transaction open, and `a` of `table` read as `declared`.
    fn assert_left(conn: &mut Conn, table: &str, declared: &str, way: &str) {
        assert_eq!(number(conn, "PRAGMA writable_schema"), 0, "{way}");
        run(conn.begin(&framing())).expect(way);
        let read = format!("SELECT type FROM pragma_table_info('{table}')");
        let read = conn.sqlite().expect("SQLite").query(&read, &[]).expect(way);
        assert_eq!(read[0].text(0).expect(way), declared, "{way}: {table}");
        run(conn.rollback(&framing())).expect(way);
    }

    /// A rollback does not turn `writable_schema` off, so every way out of the
    /// transaction does: a commit, a rollback, and leaving by neither, which an
    /// unwind does too. None leaves the transaction open.
    #[test]
    fn the_switch_an_edit_turns_on_is_off_however_its_transaction_ends() {
        for way in ["commit", "rollback", "neither", "panic"] {
            let mut file = file(&["CREATE TABLE t (a varchar(10))"]);
            // Up to and including the write: the switch is on here.
            let statements = edit_of("t");
            run(async {
                let mut transaction = PlanTransaction::open(&mut file.conn, framing(), &statements)
                    .await
                    .expect("opens");
                for statement in &statements[..2] {
                    transaction
                        .conn()
                        .execute(&statement.sql)
                        .await
                        .expect("runs");
                }
                assert_eq!(number(transaction.conn(), "PRAGMA writable_schema"), 1);
                match way {
                    "commit" => {
                        transaction
                            .commit(&ChangeSet::default())
                            .await
                            .expect("commits");
                    }
                    "rollback" => transaction.rollback().await,
                    "neither" => drop(transaction),
                    _ => {
                        std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
                            let _held = transaction;
                            panic!("between the write and the confirm");
                        }))
                        .expect_err("unwinds");
                    }
                }
            });
            let declared = if way == "commit" {
                "TEXT"
            } else {
                "varchar(10)"
            };
            assert_left(&mut file.conn, "t", declared, way);
        }
    }

    /// A confirm has read the edited schema when it refuses, and the runs
    /// before it have confirmed theirs: none of it stays.
    #[test]
    fn a_refused_confirm_between_two_runs_leaves_nothing_of_either() {
        let tables = ["t", "u", "v"];
        for way in ["rollback", "neither"] {
            let mut file = file(&tables.map(|t| format!("CREATE TABLE {t} (a varchar(10))")));
            let mut statements: Vec<Statement> = tables.into_iter().flat_map(edit_of).collect();
            // The second run's confirm expects a type the edit does not write.
            let Some(pbps_dialect::SchemaEditCheck::Confirm(expected)) =
                statements[9].schema_edit.as_deref_mut()
            else {
                panic!("the second run's last statement confirms");
            };
            expected[0].types[0].1 = "integer".parse().expect("a type");
            run(async {
                let mut transaction = PlanTransaction::open(&mut file.conn, framing(), &statements)
                    .await
                    .expect("opens");
                let mut refused = None;
                for statement in &statements {
                    if let Some(check) = &statement.schema_edit {
                        let c = transaction.conn().sqlite().expect("SQLite");
                        if let Err(error) = pbps_sqlite::schema_edit::precheck(c, check) {
                            refused = Some(error.to_string());
                            break;
                        }
                    }
                    transaction
                        .conn()
                        .execute(&statement.sql)
                        .await
                        .expect("runs");
                }
                let refused = refused.expect("refused");
                assert!(refused.contains("is not read as `integer`"), "{refused}");
                match way {
                    "rollback" => transaction.rollback().await,
                    _ => drop(transaction),
                }
            });
            for table in tables {
                assert_left(&mut file.conn, table, "varchar(10)", way);
            }
        }
    }

    #[test]
    fn an_edit_whose_rollback_fails_closes_the_connection() {
        let mut file = file(&["CREATE TABLE t (a varchar(10))"]);
        let statements = edit_of("t");
        let failing = TransactionFraming {
            rollback: "ROLLBACK TO nowhere".into(),
            ..framing()
        };
        run(async {
            let mut transaction = PlanTransaction::open(&mut file.conn, failing, &statements)
                .await
                .expect("opens");
            for statement in &statements[..2] {
                transaction
                    .conn()
                    .execute(&statement.sql)
                    .await
                    .expect("runs");
            }
        });
        let refused = file.conn.sqlite().expect("SQLite").query("SELECT 1", &[]);
        let refused = refused.expect_err("closed").to_string();
        assert!(refused.contains("was closed"), "{refused}");
        // Closing ended the transaction: another writer takes the lock.
        let path = file._dir.0.join("test.db");
        let mut other = run(Conn::connect(
            pbps_db::Driver::Sqlite,
            path.to_str().expect("UTF-8 path"),
        ))
        .expect("opens");
        assert_left(&mut other, "t", "varchar(10)", "closed");
    }

    fn framing() -> TransactionFraming {
        pbps_sqlite::dialect::Sqlite::default().transaction_framing(&pbps_model::SessionZone::utc())
    }

    fn number(conn: &mut Conn, sql: &str) -> i64 {
        conn.sqlite().expect("SQLite").query(sql, &[]).expect(sql)[0]
            .integer(0)
            .expect(sql)
    }

    /// Opens a rebuild's transaction on a file made by `setup`, runs `plan` in
    /// it and commits: what the verdict found, and the file's tables after.
    fn committed(setup: &[&str], plan: &str) -> (Vec<String>, i64) {
        let mut file = file(setup);
        let tables = "SELECT count(*) FROM sqlite_schema";
        let broken = run(async {
            let mut transaction = PlanTransaction::open(&mut file.conn, framing(), &[marked()])
                .await
                .expect("opens");
            transaction.conn().execute(plan).await.expect(plan);
            let changes = ChangeSet {
                changes: Vec::new(),
            };
            match transaction.commit(&changes).await {
                Ok(_) => Vec::new(),
                Err(error) => error
                    .downcast_ref::<Unresolved>()
                    .unwrap_or_else(|| panic!("{error:#}"))
                    .0
                    .clone(),
            }
        });
        assert_eq!(number(&mut file.conn, "PRAGMA foreign_keys"), 1);
        (broken, number(&mut file.conn, tables))
    }

    const PARENT: &str = "CREATE TABLE p(id integer PRIMARY KEY)";
    const EMPTY_CHILD: &str = "CREATE TABLE c(p REFERENCES p(id))";

    /// SQLite compiles no key into a statement with enforcement off, so a
    /// parent gone from under an empty child goes unsaid there (#3265).
    #[test]
    fn a_parent_gone_from_under_an_empty_child_is_refused() {
        let (broken, tables) = committed(&[PARENT, EMPTY_CHILD], "DROP TABLE p");
        assert!(
            broken.iter().any(|line| line.contains("main.p")),
            "{broken:?}"
        );
        assert_eq!(tables, 2, "rolled back");
    }

    #[test]
    fn a_trigger_that_writes_into_a_child_with_no_parent_is_refused() {
        let orphan = "CREATE TABLE c(p REFERENCES nowhere(id))";
        let third = "CREATE TABLE t(x)";
        let trigger = "CREATE TRIGGER tr AFTER INSERT ON t BEGIN INSERT INTO c VALUES (new.x); END";
        let (broken, tables) = committed(&[orphan, third], trigger);
        assert!(
            broken
                .iter()
                .any(|line| line.contains("an insert into `t`")),
            "{broken:?}"
        );
        assert_eq!(tables, 2, "rolled back");

        // Negative: what was already broken before the plan is not the plan's.
        let (broken, tables) = committed(&[orphan, third], "CREATE TABLE u(x)");
        assert_eq!(broken, Vec::<String>::new());
        assert_eq!(tables, 3, "committed");
    }

    /// PR #3369 round 1, finding 3. The transaction of a rebuild asks with the
    /// connection `query_only`, where a failing group cannot be told apart by
    /// trigger: a healthy trigger the plan adds beside an old broken sibling of
    /// its event is charged with the old one's failure, and a valid plan is refused.
    #[test]
    fn a_healthy_trigger_added_beside_a_broken_sibling_in_a_rebuild_is_not_refused() {
        let setup = [
            "CREATE TABLE t(x)",
            "CREATE TABLE h(x)",
            "CREATE TRIGGER old AFTER INSERT ON t BEGIN INSERT INTO gone VALUES (1); END",
        ];
        let plan = "CREATE TRIGGER fresh AFTER INSERT ON t BEGIN INSERT INTO h VALUES (1); END";
        let (broken, tables) = committed(&setup, plan);
        assert_eq!(broken, Vec::<String>::new());
        assert_eq!(tables, 4, "committed");
    }

    #[test]
    fn a_cascade_that_reaches_a_broken_trigger_is_refused() {
        let setup = [
            PARENT,
            "CREATE TABLE c(p REFERENCES p(id) ON DELETE CASCADE)",
            "CREATE TABLE log(x)",
            "CREATE TRIGGER ct AFTER DELETE ON c BEGIN INSERT INTO log(x) VALUES (old.p); END",
            "CREATE TRIGGER pt AFTER DELETE ON p BEGIN SELECT 1; END",
        ];
        let (broken, tables) = committed(&setup, "DROP TABLE log");
        // The child's own trigger is seen either way; the parent's only where
        // the cascade is compiled, and then it is charged for a write that
        // reaches a trigger it does not own.
        assert!(
            broken.iter().any(|line| line.contains("a delete from `p`")),
            "{broken:?}"
        );
        assert_eq!(tables, 5, "rolled back");
    }

    #[test]
    fn only_a_rebuilds_statements_run_with_foreign_keys_off() {
        let mut file = file(&[PARENT]);
        for (statement, held) in [(marked(), 0), (Statement::new("SELECT 1"), 1)] {
            run(async {
                let mut transaction =
                    PlanTransaction::open(&mut file.conn, framing(), &[statement])
                        .await
                        .expect("opens");
                assert_eq!(number(transaction.conn(), "PRAGMA foreign_keys"), held);
                transaction.rollback().await;
            });
            assert_eq!(number(&mut file.conn, "PRAGMA foreign_keys"), 1);
        }
    }
}
