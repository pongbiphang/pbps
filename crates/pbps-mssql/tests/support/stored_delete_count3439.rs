//! What a reference-row delete counts on SQL Server (#3439, DEC-3439.1): the
//! stored rows that reference it directly, whatever the key's delete action,
//! less the rows the same plan deletes.

use super::null_predelete_tests::{changes, rolled_back};
use super::*;
use pbps_model::{Change, RowChange};

fn delete(table: &str, key: &str) -> Change {
    Change::Row(RowChange::DeleteRow {
        table: TableName::new("dbo", table),
        key_column: "id".into(),
        key: key.into(),
        cause: pbps_model::change::DeleteCause::Undeclared,
        row: Default::default(),
        dropped: Default::default(),
        types: Default::default(),
        after_types: Default::default(),
        key_type: None,
    })
}

#[tokio::test]
#[ignore = "needs live SQL Server"]
async fn a_delete_counts_its_stored_children_whatever_the_delete_action() {
    let mut db = TestDb::create("stored_count3439").await;
    db.conn
        .execute(
            "CREATE TABLE dbo.p (id int PRIMARY KEY);
             CREATE TABLE dbo.mid (id int PRIMARY KEY,
                 p int NULL REFERENCES dbo.p(id) ON DELETE CASCADE);
             CREATE TABLE dbo.leaf (id int PRIMARY KEY,
                 m int NULL REFERENCES dbo.mid(id) ON DELETE CASCADE);
             CREATE TABLE dbo.nulled (id int PRIMARY KEY,
                 p int NULL REFERENCES dbo.p(id) ON DELETE SET NULL);
             CREATE TABLE dbo.kept (id int PRIMARY KEY,
                 p int NULL REFERENCES dbo.p(id) ON DELETE NO ACTION);
             INSERT dbo.p VALUES (1), (2), (3), (4);
             INSERT dbo.mid VALUES (10, 1), (11, 1);
             INSERT dbo.leaf VALUES (100, 10), (101, 10), (102, 11);
             INSERT dbo.nulled VALUES (20, 2);
             INSERT dbo.kept VALUES (30, 3);",
        )
        .await
        .unwrap();

    // Each plan with the count of each of its deletes, in the plan's order.
    let cases: [(&str, Vec<(Change, i32)>); 8] = [
        ("a cascade chain, its top", vec![(delete("p", "1"), 2)]),
        (
            "a cascade chain, its middle",
            vec![(delete("mid", "10"), 2)],
        ),
        ("a child set to null", vec![(delete("p", "2"), 1)]),
        ("a child with no action", vec![(delete("p", "3"), 1)]),
        ("no child", vec![(delete("p", "4"), 0)]),
        (
            "some of the children in the same plan",
            vec![(delete("mid", "11"), 1), (delete("p", "1"), 1)],
        ),
        (
            "the chain without its last level",
            vec![
                (delete("mid", "10"), 2),
                (delete("mid", "11"), 1),
                (delete("p", "1"), 0),
            ],
        ),
        (
            "the whole chain in one plan",
            vec![
                (delete("leaf", "100"), 0),
                (delete("leaf", "101"), 0),
                (delete("leaf", "102"), 0),
                (delete("mid", "10"), 0),
                (delete("mid", "11"), 0),
                (delete("p", "1"), 0),
            ],
        ),
    ];
    let mut observations = Vec::new();
    for (case, steps) in cases {
        let (steps, expected): (Vec<Change>, Vec<i32>) = steps.into_iter().unzip();
        let cs = changes(steps);
        let counts = probe_counts(&mut db.conn, &cs).await;
        let applied = rolled_back(&mut db.conn, &cs).await;
        observations.push((case, expected, counts, applied));
    }
    db.drop().await;
    for (case, expected, counts, applied) in observations {
        assert_eq!(
            counts.iter().map(|(_, n)| *n).collect::<Vec<_>>(),
            expected,
            "{case}: {counts:?}"
        );
        // The delete's own guard refuses exactly what the count refuses.
        assert_eq!(
            applied.is_ok(),
            expected.iter().all(|n| *n == 0),
            "{case}: {applied:?}"
        );
    }
}
