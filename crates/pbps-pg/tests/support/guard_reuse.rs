//! The row guard keeps its catalog statements for a transaction and executes
//! them before every row (#3234, DEC-3234.1). What the catalog holds between
//! two rows must still be what the second check judges.

use super::{Conn, TestDb, emit_schema, fresh, pull};
use pbps_dialect::{RowOperation, RowWrite, TransactionFraming};
use pbps_model::TableName;
use pbps_pg::admission::Admission;
use pbps_pg::data_triggers::{Guard, check, prepare};

fn framing() -> TransactionFraming {
    TransactionFraming {
        begin: "BEGIN;".into(),
        commit: "COMMIT;".into(),
        rollback: "ROLLBACK;".into(),
    }
}

/// A database holding `t_parent`, and `t_later`, which has a trigger and no
/// foreign key yet. `loose` and `word` are routines the predicate does not
/// admit: neither fixes its `search_path`.
struct Fixture {
    db: TestDb,
    s: String,
    guard: Guard,
}

impl Fixture {
    async fn new(tag: &str) -> Self {
        let s = emit_schema(tag);
        let mut db = TestDb::create(tag).await;
        fresh(&mut db, &s).await;
        for sql in [
            format!(
                "CREATE FUNCTION {s}.tg() RETURNS trigger LANGUAGE plpgsql SET search_path = pg_catalog AS $$ BEGIN RETURN NEW; END $$"
            ),
            format!(
                "CREATE FUNCTION {s}.loose(text) RETURNS boolean LANGUAGE plpgsql IMMUTABLE AS $$ BEGIN RETURN true; END $$"
            ),
            format!(
                "CREATE FUNCTION {s}.word() RETURNS text LANGUAGE plpgsql AS $$ BEGIN RETURN 'w'; END $$"
            ),
            format!("CREATE DOMAIN {s}.dom AS text"),
            format!("CREATE TABLE {s}.t_parent (code text PRIMARY KEY, label {s}.dom)"),
            format!("CREATE TABLE {s}.t_later (p text)"),
            format!(
                "CREATE TRIGGER later AFTER UPDATE OR DELETE ON {s}.t_later FOR EACH ROW EXECUTE FUNCTION {s}.tg()"
            ),
        ] {
            db.execute(&sql)
                .await
                .unwrap_or_else(|e| panic!("{sql}: {e}"));
        }
        let baseline = pull(&mut db).await.schema;
        db.begin(&framing()).await.unwrap();
        let guard = prepare(
            &mut db,
            &Admission::default(),
            &[],
            &baseline,
            &Default::default(),
        )
        .await
        .unwrap();
        Self { db, s, guard }
    }

    fn write(&self, operation: RowOperation) -> RowWrite {
        RowWrite {
            table: TableName::new(&self.s, "t_parent"),
            operation,
        }
    }

    fn insert(&self, columns: &[&str]) -> RowWrite {
        self.write(RowOperation::Insert {
            columns: columns.iter().map(|c| (*c).into()).collect(),
        })
    }

    async fn check(&mut self, write: &RowWrite) -> Result<(), String> {
        check(&mut self.db, &Admission::default(), write, &self.guard)
            .await
            .map_err(|e| format!("{e:?}"))
    }

    async fn run(&mut self, sql: &str) {
        let sql = sql.replace("{s}", &self.s);
        self.db
            .execute(&sql)
            .await
            .unwrap_or_else(|e| panic!("{sql}: {e}"));
    }

    /// Passes, refuses naming `expected` once `change` is made, and passes
    /// again once it is rolled back. The same write each time, so from the
    /// second call on the statements are the kept ones.
    async fn a_change_between_two_rows_is_judged(
        &mut self,
        write: &RowWrite,
        change: &str,
        expected: &str,
    ) {
        for _ in 0..2 {
            self.check(write).await.unwrap();
        }
        self.run("SAVEPOINT change").await;
        self.run(change).await;
        let refused = self.check(write).await.expect_err(change);
        assert!(refused.contains(expected), "{change}: {refused}");
        // A refusal from the predicate leaves the transaction usable, and the
        // guard's own path setting goes back with the savepoint.
        self.run("ROLLBACK TO SAVEPOINT change; RELEASE SAVEPOINT change")
            .await;
        self.check(write).await.unwrap();
    }

    async fn finish(mut self) {
        self.db.rollback(&framing()).await.unwrap();
        self.db.drop().await;
    }
}

#[tokio::test]
#[ignore = "needs a live PostgreSQL; set PBPS_TEST_PG_DB (see scripts/live-tests-pg.sh)"]
async fn a_trigger_added_between_two_inserted_rows_is_refused() {
    let mut f = Fixture::new("guard_reuse_trigger").await;
    let write = f.insert(&["code", "label"]);
    f.a_change_between_two_rows_is_judged(
        &write,
        "CREATE TRIGGER watch AFTER INSERT ON {s}.t_parent FOR EACH ROW EXECUTE FUNCTION {s}.tg()",
        "unsafe data trigger `watch`",
    )
    .await;
    f.finish().await;
}

#[tokio::test]
#[ignore = "needs a live PostgreSQL; set PBPS_TEST_PG_DB (see scripts/live-tests-pg.sh)"]
async fn a_check_added_between_two_inserted_rows_is_judged() {
    let mut f = Fixture::new("guard_reuse_check").await;
    let write = f.insert(&["code", "label"]);
    f.a_change_between_two_rows_is_judged(
        &write,
        "ALTER TABLE {s}.t_parent ADD CONSTRAINT ck CHECK ({s}.loose(code))",
        "loose",
    )
    .await;
    f.finish().await;
}

#[tokio::test]
#[ignore = "needs a live PostgreSQL; set PBPS_TEST_PG_DB (see scripts/live-tests-pg.sh)"]
async fn a_foreign_key_added_between_two_updated_rows_is_followed() {
    let mut f = Fixture::new("guard_reuse_update").await;
    let write = f.write(RowOperation::Update {
        columns: ["code".into()].into(),
    });
    f.a_change_between_two_rows_is_judged(
        &write,
        "ALTER TABLE {s}.t_later ADD CONSTRAINT fk FOREIGN KEY (p) REFERENCES {s}.t_parent (code) ON UPDATE CASCADE",
        "unsafe data trigger `later`",
    )
    .await;
    f.finish().await;
}

#[tokio::test]
#[ignore = "needs a live PostgreSQL; set PBPS_TEST_PG_DB (see scripts/live-tests-pg.sh)"]
async fn a_foreign_key_added_between_two_deleted_rows_is_followed() {
    let mut f = Fixture::new("guard_reuse_delete").await;
    let write = f.write(RowOperation::Delete);
    f.a_change_between_two_rows_is_judged(
        &write,
        "ALTER TABLE {s}.t_later ADD CONSTRAINT fk FOREIGN KEY (p) REFERENCES {s}.t_parent (code) ON DELETE CASCADE",
        "unsafe data trigger `later`",
    )
    .await;
    f.finish().await;
}

/// No lock the guard holds stops another session from changing a domain.
#[tokio::test]
#[ignore = "needs a live PostgreSQL; set PBPS_TEST_PG_DB (see scripts/live-tests-pg.sh)"]
async fn a_domain_default_another_session_commits_between_two_rows_is_judged() {
    let mut f = Fixture::new("guard_reuse_session").await;
    // `label` is left out, so its domain's default runs.
    let write = f.insert(&["code"]);
    for _ in 0..2 {
        f.check(&write).await.unwrap();
    }
    let mut other: Conn = f.db.second().await;
    other
        .execute(&format!(
            "ALTER DOMAIN {s}.dom SET DEFAULT {s}.word()",
            s = f.s
        ))
        .await
        .unwrap();
    let refused = f.check(&write).await.expect_err("the committed default");
    assert!(refused.contains("word"), "{refused}");
    drop(other);
    f.finish().await;
}

/// The text of the query holds the column list, so each list has a statement
/// of its own: one list's answer is never given for the other.
#[tokio::test]
#[ignore = "needs a live PostgreSQL; set PBPS_TEST_PG_DB (see scripts/live-tests-pg.sh)"]
async fn two_column_lists_on_one_table_are_each_judged_by_their_own_text() {
    let mut f = Fixture::new("guard_reuse_lists").await;
    f.run("ALTER DOMAIN {s}.dom SET DEFAULT {s}.word()").await;
    let both = f.insert(&["code", "label"]);
    let code_only = f.insert(&["code"]);
    f.run("SAVEPOINT lists").await;
    for _ in 0..2 {
        f.check(&both).await.unwrap();
        let refused = f.check(&code_only).await.expect_err("the default runs");
        assert!(refused.contains("word"), "{refused}");
    }
    f.finish().await;
}

/// A statement the server no longer holds is the server's error, never a pass,
/// and nothing kept outlives the transaction it was prepared in.
#[tokio::test]
#[ignore = "needs a live PostgreSQL; set PBPS_TEST_PG_DB (see scripts/live-tests-pg.sh)"]
async fn a_statement_the_server_dropped_is_an_error_and_is_not_kept_past_the_transaction() {
    let mut f = Fixture::new("guard_reuse_gone").await;
    let write = f.insert(&["code", "label"]);
    f.check(&write).await.unwrap();
    f.run("DEALLOCATE ALL").await;
    let error = check(&mut f.db, &Admission::default(), &write, &f.guard)
        .await
        .expect_err("the kept statement is gone");
    assert_eq!(
        error.server_error_code().as_deref(),
        Some("26000"),
        "{error}"
    );

    // The next transaction prepares its own.
    f.db.rollback(&framing()).await.unwrap();
    f.db.begin(&framing()).await.unwrap();
    f.check(&write).await.unwrap();
    // And so does the one after a commit, with the statements dropped between
    // the two, as a pooler or `DISCARD ALL` would.
    f.db.commit(&framing()).await.unwrap();
    f.run("DEALLOCATE ALL").await;
    f.db.begin(&framing()).await.unwrap();
    f.check(&write).await.unwrap();
    f.finish().await;
}
