//! The transaction that runs with foreign keys off, against a real SQLite: what
//! it lets a statement do, that every way out puts both switches back, and that
//! a connection on which that cannot be confirmed answers nothing again.

use std::borrow::Cow;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::time::Duration;

use pbps_dialect::TransactionFraming;
use rusqlite::hooks::{AuthAction, AuthContext, Authorization, TransactionOperation};

use super::{Committed, Connection};
use crate::{Conn, DbError, Driver};

const IMMEDIATE: TransactionFraming = TransactionFraming {
    begin: Cow::Borrowed("BEGIN IMMEDIATE"),
    commit: Cow::Borrowed("COMMIT"),
    rollback: Cow::Borrowed("ROLLBACK"),
};

/// A directory of this test's own, removed when it goes out of scope.
struct Dir(std::path::PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn file(conn_path: &Path) -> &str {
    conn_path.to_str().expect("a UTF-8 path")
}

fn created(sql: &str) -> (Dir, Conn) {
    let dir = std::env::temp_dir().join(format!("pbps-fkoff-{:032x}", rand::random::<u128>()));
    std::fs::create_dir(&dir).expect("a temporary directory");
    let mut conn = Conn::create(Driver::Sqlite, file(&dir.join("app.db"))).expect("creates");
    run(&mut conn, sql);
    (Dir(dir), conn)
}

fn open(dir: &Dir) -> Conn {
    Conn::create(Driver::Sqlite, file(&dir.0.join("app.db"))).expect("opens")
}

fn db(conn: &mut Conn) -> &mut Connection {
    conn.sqlite().expect("a SQLite connection")
}

fn run(conn: &mut Conn, sql: &str) {
    db(conn)
        .execute_batch(sql)
        .unwrap_or_else(|e| panic!("{sql}: {e}"));
}

fn number(conn: &mut Conn, sql: &str) -> i64 {
    db(conn).query(sql, &[]).expect("query")[0]
        .integer(0)
        .expect("integer")
}

/// `(foreign_keys, legacy_alter_table)`.
fn switches(conn: &mut Conn) -> (i64, i64) {
    (
        number(conn, "PRAGMA foreign_keys"),
        number(conn, "PRAGMA legacy_alter_table"),
    )
}

fn refused<T>(result: Result<T, DbError>) -> String {
    match result {
        Err(DbError::Refused(message)) => message,
        Err(other) => panic!("expected a refusal, got {other}"),
        Ok(_) => panic!("expected a refusal, got an answer"),
    }
}

const FAMILY: &str = "CREATE TABLE p(id INTEGER PRIMARY KEY);
    CREATE TABLE cascades(p INTEGER REFERENCES p ON DELETE CASCADE);
    CREATE TABLE nulls(p INTEGER REFERENCES p ON DELETE SET NULL);
    INSERT INTO p VALUES (1);
    INSERT INTO cascades VALUES (1);
    INSERT INTO nulls VALUES (1)";

const KEPT: [&str; 2] = [
    "SELECT count(*) FROM cascades WHERE p = 1",
    "SELECT count(*) FROM nulls WHERE p = 1",
];

#[test]
fn nothing_runs_once_the_guarded_transaction_has_ended() {
    let write = "INSERT INTO t VALUES (3)";
    for end in ["a rollback", "an automatic rollback", "within one batch"] {
        let (_dir, mut conn) = created("CREATE TABLE t(a UNIQUE); INSERT INTO t VALUES (1)");
        let mut guard = conn.begin_without_foreign_keys(&IMMEDIATE).expect("begins");
        // Negative: while the transaction is open, one statement or several run.
        run(guard.conn(), "INSERT INTO t VALUES (2); SELECT a FROM t");
        let refusal = match end {
            "a rollback" => {
                db(guard.conn()).rollback(&IMMEDIATE).expect("rolls back");
                db(guard.conn()).execute_batch(write)
            }
            "an automatic rollback" => {
                db(guard.conn())
                    .execute_batch("INSERT OR ROLLBACK INTO t VALUES (1)")
                    .expect_err("a duplicate");
                db(guard.conn()).execute_batch(write)
            }
            _ => {
                // The failing statement stops its batch: nothing after it runs.
                db(guard.conn())
                    .execute_batch(&format!("INSERT OR ROLLBACK INTO t VALUES (1); {write}"))
                    .expect_err("a duplicate");
                db(guard.conn()).execute_batch(write)
            }
        };
        assert!(refused(refusal).contains("already ended"), "{end}");
        let c = db(guard.conn());
        // The other accessor to the library's connection, asked directly.
        assert!(
            refused(c.inner_mut().map(drop)).contains("already ended"),
            "{end}"
        );
        for refusal in [
            c.execute(write, &[]).map(drop),
            c.query("SELECT a FROM t", &[]).map(drop),
            c.prepare_authorized(write, |_| Ok(())).map(drop),
            c.execute_batch("BEGIN"),
        ] {
            assert!(refused(refusal).contains("already ended"), "{end}");
        }
        drop(guard);
        assert_restored(&mut conn, end);
        assert_eq!(number(&mut conn, "SELECT count(*) FROM t"), 1, "{end}");
        run(&mut conn, write);
    }
}

#[test]
fn sql_on_a_held_connection_neither_ends_a_transaction_nor_sets_a_pragma() {
    let (_dir, mut conn) = created("CREATE TABLE t(a)");
    let mut guard = conn.begin_without_foreign_keys(&IMMEDIATE).expect("begins");
    for sql in [
        "COMMIT",
        "END",
        "ROLLBACK",
        "BEGIN",
        "ROLLBACK; INSERT INTO t VALUES (9)",
        "PRAGMA query_only = ON",
        "PRAGMA main.Query_Only(1)",
        "PRAGMA foreign_keys = ON",
        "PRAGMA writable_schema = ON",
    ] {
        let c = db(guard.conn());
        for error in [
            c.execute_batch(sql).expect_err(sql),
            c.query(sql, &[]).map(drop).expect_err(sql),
        ] {
            assert_eq!(
                error.server_error_code().as_deref(),
                Some("23"),
                "{sql}: {error}"
            );
        }
        // Refused while prepared: nothing of it is in effect.
        assert!(c.in_transaction(), "{sql}");
        assert_eq!(switches(guard.conn()), (0, 0), "{sql}");
        assert_eq!(number(guard.conn(), "PRAGMA query_only"), 0, "{sql}");
        assert_eq!(number(guard.conn(), "SELECT count(*) FROM t"), 0, "{sql}");
    }
    // Under another authorizer the rule still holds, and it is there after.
    let c = db(guard.conn());
    let asked = c.prepare_authorized("PRAGMA query_only = ON", |_| Ok(()));
    assert!(refused(asked).contains("foreign keys off"));
    assert_eq!(number(guard.conn(), "PRAGMA query_only"), 0);
    db(guard.conn())
        .execute_batch("COMMIT")
        .expect_err("still held");

    // Negative: DDL and DML run, savepoints too, and so does what only reads,
    // the engine's own modules' questions included.
    run(
        guard.conn(),
        "SAVEPOINT s; CREATE TABLE u(x); CREATE INDEX i ON u(x);
         ALTER TABLE u RENAME TO v; INSERT INTO t VALUES (1); RELEASE s;
         SAVEPOINT s; INSERT INTO t VALUES (2); ROLLBACK TO s; RELEASE s;
         CREATE VIRTUAL TABLE f USING fts5(body); CREATE VIRTUAL TABLE r USING rtree(id, a, b);
         SELECT * FROM f WHERE f MATCH 'x'; SELECT * FROM pragma_table_xinfo('t');
         PRAGMA main.table_xinfo(t); PRAGMA main.index_list(v); PRAGMA main.foreign_key_check(t)",
    );
    // SQLite checks a column added with a `CHECK`, or to a `STRICT` table, by
    // asking `pragma_quick_check` about the table itself.
    run(
        guard.conn(),
        "ALTER TABLE v ADD COLUMN y integer CHECK (y > 0);
         CREATE TABLE w(a integer) STRICT; ALTER TABLE w ADD COLUMN b integer",
    );
    assert!(matches!(guard.commit(), Ok(Committed::Restored)));
    assert_eq!(number(&mut conn, "SELECT count(*) FROM t"), 1);
    // And once the guard is gone the connection is as it was.
    run(
        &mut conn,
        "BEGIN; PRAGMA query_only = ON; COMMIT; PRAGMA query_only = OFF",
    );
}

#[test]
fn a_parent_can_be_dropped_without_touching_its_children() {
    let (_dir, mut conn) = created(FAMILY);
    let mut guard = conn.begin_without_foreign_keys(&IMMEDIATE).expect("begins");
    run(guard.conn(), "DROP TABLE p");
    assert!(matches!(guard.commit(), Ok(Committed::Restored)));
    for kept in KEPT {
        assert_eq!(number(&mut conn, kept), 1, "{kept}");
    }

    // Control: with foreign keys on, the same drop deletes one child's rows
    // and rewrites the other's.
    let (_dir, mut conn) = created(FAMILY);
    db(&mut conn).begin(&IMMEDIATE).expect("begins");
    run(&mut conn, "DROP TABLE p");
    db(&mut conn).commit(&IMMEDIATE).expect("commits");
    assert_eq!(number(&mut conn, "SELECT count(*) FROM cascades"), 0);
    assert_eq!(
        number(&mut conn, "SELECT count(*) FROM nulls WHERE p IS NULL"),
        1
    );

    // And a key with no action refuses it, which the guard does not either.
    const HELD: &str = "CREATE TABLE p(id INTEGER PRIMARY KEY); CREATE TABLE c(p REFERENCES p);
        INSERT INTO p VALUES (1); INSERT INTO c VALUES (1)";
    let (_dir, mut conn) = created(HELD);
    db(&mut conn).begin(&IMMEDIATE).expect("begins");
    let error = db(&mut conn)
        .execute_batch("DROP TABLE p")
        .expect_err("the child holds it");
    assert_eq!(error.server_error_code().as_deref(), Some("787"));
    db(&mut conn).rollback(&IMMEDIATE).expect("rolls back");
    let mut guard = conn.begin_without_foreign_keys(&IMMEDIATE).expect("begins");
    run(guard.conn(), "DROP TABLE p");
    guard.rollback().expect("rolls back");
    assert_eq!(number(&mut conn, "SELECT count(*) FROM p"), 1);
}

/// Why enforcement is turned off before `BEGIN`: inside a transaction the
/// pragma succeeds and changes nothing.
#[test]
fn the_foreign_key_pragma_is_ignored_inside_the_transaction() {
    let (_dir, mut conn) = created("CREATE TABLE t(a)");
    run(&mut conn, "BEGIN; PRAGMA foreign_keys = OFF");
    assert_eq!(switches(&mut conn), (1, 0));
    run(&mut conn, "ROLLBACK");

    // Negative: outside one it takes.
    run(&mut conn, "PRAGMA foreign_keys = OFF");
    assert_eq!(switches(&mut conn), (0, 0));
    run(&mut conn, "PRAGMA foreign_keys = ON");
    assert_eq!(switches(&mut conn), (1, 0));
}

/// What makes the restore the guard's: neither way of ending a transaction
/// resets either switch.
#[test]
fn neither_a_commit_nor_a_rollback_resets_either_switch() {
    for end in ["COMMIT", "ROLLBACK"] {
        let (_dir, mut conn) = created("CREATE TABLE t(a)");
        run(&mut conn, "PRAGMA foreign_keys = OFF");
        run(&mut conn, "BEGIN; PRAGMA legacy_alter_table = ON");
        run(&mut conn, end);
        assert_eq!(switches(&mut conn), (0, 1), "{end}");
    }
}

/// A guard that has also turned `legacy_alter_table` on.
fn legacy(conn: &mut Conn) -> super::ForeignKeysOff<'_> {
    let mut guard = conn.begin_without_foreign_keys(&IMMEDIATE).expect("begins");
    run(guard.conn(), "PRAGMA legacy_alter_table = ON");
    assert_eq!(switches(guard.conn()), (0, 1));
    guard
}

/// Both switches are back, nothing is open, and an ordinary transaction works.
fn assert_restored(conn: &mut Conn, after: &str) {
    assert_eq!(switches(conn), (1, 0), "{after}");
    assert!(!db(conn).in_transaction(), "{after}");
    db(conn).begin(&IMMEDIATE).expect(after);
    db(conn).commit(&IMMEDIATE).expect(after);
}

#[test]
fn both_settings_are_restored_after_every_exit() {
    let (_dir, mut conn) = created("CREATE TABLE t(a UNIQUE); INSERT INTO t VALUES (1)");
    let rows = "SELECT count(*) FROM t";

    let mut guard = legacy(&mut conn);
    run(guard.conn(), "INSERT INTO t VALUES (2)");
    assert!(matches!(guard.commit(), Ok(Committed::Restored)));
    assert_restored(&mut conn, "a commit");
    assert_eq!(number(&mut conn, rows), 2);

    let mut guard = legacy(&mut conn);
    run(guard.conn(), "INSERT INTO t VALUES (3)");
    guard.rollback().expect("rolls back");
    assert_restored(&mut conn, "a rollback");
    assert_eq!(number(&mut conn, rows), 2);

    let mut guard = legacy(&mut conn);
    run(guard.conn(), "INSERT INTO t VALUES (3)");
    drop(guard);
    assert_restored(&mut conn, "a drop");
    assert_eq!(number(&mut conn, rows), 2);

    let mut guard = legacy(&mut conn);
    db(guard.conn())
        .execute_batch("ALTER TABLE missing RENAME TO other")
        .expect_err("a failed rename");
    drop(guard);
    assert_restored(&mut conn, "a failed rename");

    // The statement ends the whole transaction by itself.
    let mut guard = legacy(&mut conn);
    db(guard.conn())
        .execute_batch("INSERT OR ROLLBACK INTO t VALUES (1)")
        .expect_err("a duplicate");
    assert!(!db(guard.conn()).in_transaction());
    let ended = db(guard.conn()).execute_batch("PRAGMA legacy_alter_table = OFF");
    assert!(refused(ended).contains("already ended"));
    guard.commit().expect_err("there is nothing to commit");
    assert_restored(&mut conn, "an automatic rollback");

    let unwound = catch_unwind::<_, ()>(AssertUnwindSafe(|| {
        let mut guard = legacy(&mut conn);
        run(guard.conn(), "INSERT INTO t VALUES (3)");
        panic!("while the guard is held");
    }));
    assert!(unwound.is_err());
    assert_restored(&mut conn, "a panic");
    assert_eq!(number(&mut conn, rows), 2);
}

#[test]
fn a_begin_that_fails_leaves_the_switches_restored() {
    let (dir, mut conn) = created("CREATE TABLE t(a)");
    let mut writer = open(&dir);
    db(&mut writer).begin(&IMMEDIATE).expect("holds the lock");
    let error = conn
        .begin_without_foreign_keys(&IMMEDIATE)
        .map(drop)
        .expect_err("busy");
    assert_eq!(error.server_error_code().as_deref(), Some("5"));
    assert_eq!(switches(&mut conn), (1, 0));
    db(&mut writer).rollback(&IMMEDIATE).expect("releases");
    assert_restored(&mut conn, "a failed begin");
}

/// Every kind of call on a connection, each of which must fail on a closed one.
async fn assert_unreachable(conn: &mut Conn) {
    assert!(conn.execute("SELECT 1").await.is_err());
    assert!(conn.begin(&IMMEDIATE).await.is_err());
    assert!(conn.commit(&IMMEDIATE).await.is_err());
    assert!(conn.begin_without_foreign_keys(&IMMEDIATE).is_err());
    let c = db(conn);
    assert!(!c.in_transaction());
    assert!(refused(c.query("SELECT 1", &[])).contains("was closed"));
    assert!(c.execute("DELETE FROM t", &[]).is_err());
    assert!(c.execute_batch("DELETE FROM t").is_err());
    assert!(c.main_database_file().is_err());
    assert!(c.set_busy_timeout(Duration::ZERO).is_err());
    assert!(c.prepare_authorized("SELECT 1", |_| Ok(())).is_err());
    assert!(c.version().is_err());
    assert!(c.size().is_err());
    assert!(c.copy_to_memory(1 << 30, Duration::ZERO).is_err());
}

fn deny(conn: &mut Conn, denied: fn(&AuthAction<'_>) -> bool) {
    db(conn)
        .inner_mut()
        .expect("open")
        .authorizer(Some(move |context: AuthContext<'_>| {
            if denied(&context.action) {
                Authorization::Deny
            } else {
                Authorization::Allow
            }
        }))
        .expect("an authorizer");
}

fn setting_foreign_keys(action: &AuthAction<'_>) -> bool {
    matches!(
        action,
        AuthAction::Pragma {
            pragma_name,
            pragma_value: Some(_),
        } if pragma_name.eq_ignore_ascii_case("foreign_keys")
    )
}

fn rolling_back(action: &AuthAction<'_>) -> bool {
    matches!(
        action,
        AuthAction::Transaction {
            operation: TransactionOperation::Rollback,
        }
    )
}

#[tokio::test]
async fn a_restore_that_cannot_be_confirmed_closes_the_connection() {
    const ONE: &str = "CREATE TABLE t(a); INSERT INTO t VALUES (1)";
    let rows = "SELECT count(*) FROM t";

    // Committed: the changes are there, so this is not a failure to commit.
    let (dir, mut conn) = created(ONE);
    let mut guard = conn.begin_without_foreign_keys(&IMMEDIATE).expect("begins");
    run(guard.conn(), "INSERT INTO t VALUES (2)");
    deny(guard.conn(), setting_foreign_keys);
    assert!(matches!(guard.commit(), Ok(Committed::ConnectionClosed(_))));
    assert_unreachable(&mut conn).await;
    assert_eq!(number(&mut open(&dir), rows), 2);

    // Rolled back, and by a drop.
    for by_drop in [false, true] {
        let (dir, mut conn) = created(ONE);
        let mut guard = conn.begin_without_foreign_keys(&IMMEDIATE).expect("begins");
        run(guard.conn(), "INSERT INTO t VALUES (2)");
        deny(guard.conn(), setting_foreign_keys);
        if by_drop {
            drop(guard);
        } else {
            guard.rollback().expect_err("not restored");
        }
        assert_unreachable(&mut conn).await;
        assert_eq!(number(&mut open(&dir), rows), 1);
    }

    // The pragma succeeds and is ignored, because the rollback failed and the
    // transaction is still open: only the read-back sees it. Closing ends the
    // transaction, so another writer gets the lock while `conn` is still held.
    let (dir, mut conn) = created(ONE);
    let mut guard = conn.begin_without_foreign_keys(&IMMEDIATE).expect("begins");
    run(guard.conn(), "INSERT INTO t VALUES (2)");
    deny(guard.conn(), rolling_back);
    guard
        .rollback()
        .expect_err("neither rolled back nor restored");
    assert_unreachable(&mut conn).await;
    let mut other = open(&dir);
    db(&mut other).begin(&IMMEDIATE).expect("the lock is free");
    assert_eq!(number(&mut other, rows), 1);
}

#[tokio::test]
async fn a_held_transaction_ends_only_through_its_guard() {
    let (_dir, mut conn) = created("CREATE TABLE t(a)");
    let mut guard = conn.begin_without_foreign_keys(&IMMEDIATE).expect("begins");
    run(guard.conn(), "INSERT INTO t VALUES (1)");
    assert!(refused(guard.conn().commit(&IMMEDIATE).await).contains("through its guard"));
    assert!(refused(guard.conn().begin(&IMMEDIATE).await).contains("through its guard"));
    assert!(db(guard.conn()).in_transaction());
    // A rollback records nothing and is let through; the guard still restores.
    guard.conn().rollback(&IMMEDIATE).await.expect("rolls back");
    // Nothing is open now, and a second guard would clear the first's hold as
    // it ended.
    let second = guard
        .conn()
        .begin_without_foreign_keys(&IMMEDIATE)
        .map(drop);
    assert!(refused(second).contains("through its guard"));
    assert!(refused(guard.conn().begin(&IMMEDIATE).await).contains("through its guard"));
    drop(guard);
    assert_restored(&mut conn, "a rollback on the connection");
    assert_eq!(number(&mut conn, "SELECT count(*) FROM t"), 0);

    // Negative: entering inside a caller's transaction is refused, and that
    // transaction is neither rolled back nor changed.
    conn.begin(&IMMEDIATE).await.expect("begins");
    run(&mut conn, "INSERT INTO t VALUES (2)");
    assert!(
        refused(conn.begin_without_foreign_keys(&IMMEDIATE).map(drop)).contains("already open")
    );
    assert!(db(&mut conn).in_transaction());
    assert_eq!(switches(&mut conn), (1, 0));
    conn.commit(&IMMEDIATE).await.expect("commits");
    assert_eq!(number(&mut conn, "SELECT count(*) FROM t"), 1);
}

/// The one setting a rebuild's statements change, however it is spelled.
/// Negative: every other pragma given a value is still refused, which
/// `sql_on_a_held_connection_neither_ends_a_transaction_nor_sets_a_pragma` pins.
#[test]
fn sql_on_a_held_connection_sets_legacy_alter_table() {
    let (_dir, mut conn) = created("CREATE TABLE t(a)");
    let mut guard = conn.begin_without_foreign_keys(&IMMEDIATE).expect("begins");
    for (sql, on) in [
        ("PRAGMA legacy_alter_table = ON", 1),
        ("PRAGMA legacy_alter_table = OFF", 0),
        ("PRAGMA main.Legacy_Alter_Table(1)", 1),
    ] {
        run(guard.conn(), sql);
        assert_eq!(switches(guard.conn()), (0, on), "{sql}");
    }
    guard.rollback().expect("rolls back");
    assert_restored(&mut conn, "a rollback with the setting left on");
}

/// What `ForeignKeysOff::enforcing` rests on: inside a transaction the
/// library's setting switches enforcement where the pragma does not. A bundled
/// SQLite that stops doing so fails here and not in an apply.
#[test]
fn the_library_setting_switches_enforcement_inside_a_transaction() {
    use rusqlite::config::DbConfig::SQLITE_DBCONFIG_ENABLE_FKEY;
    let (_dir, mut conn) =
        created("CREATE TABLE p(id INTEGER PRIMARY KEY); CREATE TABLE c(p REFERENCES p)");
    run(&mut conn, "BEGIN; PRAGMA foreign_keys = OFF");
    assert_eq!(number(&mut conn, "PRAGMA foreign_keys"), 1);
    let orphan = "INSERT INTO c VALUES (7)";
    for on in [false, true, false] {
        db(&mut conn)
            .inner_mut()
            .expect("open")
            .set_db_config(SQLITE_DBCONFIG_ENABLE_FKEY, on)
            .expect("set");
        assert_eq!(number(&mut conn, "PRAGMA foreign_keys"), i64::from(on));
        assert_eq!(db(&mut conn).execute_batch(orphan).is_err(), on, "{on}");
    }
    run(&mut conn, "ROLLBACK");
}

#[test]
fn a_question_with_enforcement_on_writes_nothing_and_leaves_it_off() {
    let (_dir, mut conn) = created(FAMILY);
    let mut guard = conn.begin_without_foreign_keys(&IMMEDIATE).expect("begins");
    guard
        .enforcing(|c| {
            assert_eq!(c.query("PRAGMA foreign_keys", &[])?[0].integer(0)?, 1);
            // Compiling a write is a question; running one is not.
            c.query("EXPLAIN DELETE FROM p", &[])?;
            for write in [
                "DELETE FROM p",
                "INSERT INTO p VALUES (2)",
                "UPDATE p SET id = 3",
                "CREATE TABLE u(x)",
                "DROP TABLE nulls",
                "CREATE TEMP TABLE u(x)",
                "PRAGMA query_only = OFF",
                "COMMIT",
            ] {
                assert!(c.execute_batch(write).is_err(), "{write}");
            }
            Ok(())
        })
        .expect("asked");
    assert_eq!(switches(guard.conn()), (0, 0));
    assert_eq!(number(guard.conn(), "PRAGMA query_only"), 0);
    run(guard.conn(), "DELETE FROM p");

    // A question that fails, and one that unwinds, leave it off as well.
    let failed: Result<(), DbError> =
        guard.enforcing(|c| c.query("SELECT * FROM missing", &[]).map(drop));
    assert!(failed.is_err());
    assert_eq!(number(guard.conn(), "PRAGMA foreign_keys"), 0);
    let unwound = catch_unwind(AssertUnwindSafe(|| {
        let _: Result<(), DbError> = guard.enforcing(|_| panic!("while asking"));
    }));
    assert!(unwound.is_err());
    assert_eq!(number(guard.conn(), "PRAGMA foreign_keys"), 0);
    assert_eq!(number(guard.conn(), "PRAGMA query_only"), 0);
    run(guard.conn(), "INSERT INTO p VALUES (5)");

    // Negative: on a transaction that has ended, nothing is asked.
    db(guard.conn()).rollback(&IMMEDIATE).expect("rolls back");
    let ended = guard.enforcing(|_| -> Result<(), DbError> { panic!("asked") });
    assert!(refused(ended).contains("already ended"));
    drop(guard);
    assert_restored(&mut conn, "an ended transaction");
    for kept in KEPT {
        assert_eq!(number(&mut conn, kept), 1, "{kept}");
    }
}

/// Turning `query_only` OFF, which is how a question is ended; turning it ON,
/// which is how one is begun, is let through.
fn ending_query_only(action: &AuthAction<'_>) -> bool {
    matches!(
        action,
        AuthAction::Pragma {
            pragma_name,
            pragma_value: Some(value),
        } if pragma_name.eq_ignore_ascii_case("query_only") && value.eq_ignore_ascii_case("OFF")
    )
}

/// A question asked of a connection that runs with enforcement as it is: the
/// same guard as `enforcing`, without its switch (#3587).
#[test]
fn a_plain_question_writes_nothing_and_leaves_enforcement_and_query_only_as_found() {
    for enforcement in [0, 1] {
        let (_dir, mut conn) = created(FAMILY);
        run(&mut conn, &format!("PRAGMA foreign_keys = {enforcement}"));
        run(&mut conn, "BEGIN IMMEDIATE");
        let asked = db(&mut conn)
            .asking(|c| {
                // Enforcement is the connection's own, not the question's.
                assert_eq!(
                    c.query("PRAGMA foreign_keys", &[])?[0].integer(0)?,
                    enforcement
                );
                assert_eq!(c.query("PRAGMA query_only", &[])?[0].integer(0)?, 1);
                c.query("EXPLAIN DELETE FROM p", &[])?;
                for write in [
                    "DELETE FROM p",
                    "INSERT INTO p VALUES (2)",
                    "CREATE TABLE u(x)",
                    "CREATE TEMP TABLE u(x)",
                ] {
                    assert!(c.execute_batch(write).is_err(), "{write}");
                }
                Ok(7)
            })
            .expect("asked");
        assert_eq!(asked, 7);
        assert_eq!(number(&mut conn, "PRAGMA foreign_keys"), enforcement);
        assert_eq!(number(&mut conn, "PRAGMA query_only"), 0);
        // Still the caller's open transaction, and it can write again.
        assert!(db(&mut conn).in_transaction());
        run(&mut conn, "INSERT INTO p VALUES (5)");

        // A question that fails and one that unwinds restore it too.
        let failed: Result<(), DbError> =
            db(&mut conn).asking(|c| c.query("SELECT * FROM missing", &[]).map(drop));
        assert!(failed.is_err());
        assert_eq!(number(&mut conn, "PRAGMA query_only"), 0);
        let unwound = catch_unwind(AssertUnwindSafe(|| {
            let _: Result<(), DbError> = db(&mut conn).asking(|_| panic!("while asking"));
        }));
        assert!(unwound.is_err());
        assert_eq!(number(&mut conn, "PRAGMA query_only"), 0);
        assert_eq!(number(&mut conn, "PRAGMA foreign_keys"), enforcement);
        run(&mut conn, "ROLLBACK");
    }

    // Negative: a connection that was already `query_only` is left so.
    let (_dir, mut conn) = created(FAMILY);
    run(&mut conn, "PRAGMA query_only = ON");
    db(&mut conn).asking(|_| Ok(())).expect("asked");
    assert_eq!(number(&mut conn, "PRAGMA query_only"), 1);
}

#[tokio::test]
async fn a_query_only_that_cannot_be_confirmed_restored_closes_the_connection() {
    // Negative: with nothing denied, the connection answers afterwards.
    let (_dir, mut conn) = created(FAMILY);
    db(&mut conn).asking(|_| Ok(())).expect("asked");
    assert_eq!(number(&mut conn, "SELECT count(*) FROM p"), 1);

    // The question is asked, and the connection that cannot be put back is
    // closed, whatever the question answered: the answer is not returned as
    // clean, and nothing runs on it again.
    deny(&mut conn, ending_query_only);
    let answered = db(&mut conn).asking(|_| Ok(1));
    assert!(answered.is_err());
    assert_unreachable_after_asking(&mut conn).await;
}

async fn assert_unreachable_after_asking(conn: &mut Conn) {
    assert!(conn.execute("SELECT 1").await.is_err());
    let c = db(conn);
    assert!(refused(c.query("SELECT 1", &[])).contains("was closed"));
    assert!(c.execute_batch("SELECT 1").is_err());
}
