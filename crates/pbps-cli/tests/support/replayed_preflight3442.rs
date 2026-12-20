//! `apply` judges a new check or key on a copy of what the plan's earlier steps
//! leave, asking the engine which columns a check reads (ADR-0021, #3442).

use super::*;

const BEFORE: &str = "table: app.t\ncolumns:\n  id: {type: integer, nullable: false}\n  \
     price: {type: \"numeric(10,2)\"}\nprimary_key: [id]\n";

fn after(predicate: &str) -> String {
    format!(
        "{}checks:\n  ck_price: \"{predicate}\"\n",
        BEFORE.replace("numeric(10,2)", "numeric(10,0)")
    )
}

fn a_check_after_a_conversion_is_judged_before_apply_runs_anything(pg: Pg) {
    let own = OwnDatabase::new(&pg.url(), "replayed-check");
    let db = own.connection();
    on_server(db, "CREATE SCHEMA app");
    let d = Demo::new(&format!("replayed-check-{}", pg.major()));
    d.table(BEFORE);
    succeeds(d.run(&["plan"]));
    d.commit();
    succeeds(d.run(&["bootstrap", "--db", db]));
    on_server(db, "INSERT INTO app.t VALUES (1, 1.50), (2, 2.25)");
    let planned = |predicate: &str, name: &str| {
        d.table(&after(predicate));
        succeeds(d.run(&["plan"]));
        d.commit();
        let path = d.dir.join(name);
        succeeds(d.run(&["plan", "--db", db, "--out", path.to_str().unwrap()]));
        path
    };

    let apply = |path: &std::path::Path| {
        let checksum = plan_checksum(path);
        d.run(&[
            "apply",
            "--db",
            db,
            "--plan",
            path.to_str().unwrap(),
            "--checksum",
            &checksum,
            "--allow",
            "narrowing",
            "--allow",
            "constraint",
        ])
    };

    // Broken by no stored value, and by both converted ones: both round to 2.
    let path = planned("price <> 2", "refused.plan.json");
    // `explain` asks no engine, so it names the check as one of the questions.
    let explained = succeeds(d.run(&["explain", "--plan", path.to_str().unwrap()]));
    assert!(
        stdout(&explained).contains("rows that violate the new check ck_price"),
        "{}",
        stdout(&explained)
    );
    let refused = apply(&path);
    assert_ne!(code(&refused), 0);
    assert!(
        stderr(&refused).contains("2 rows that violate the new check ck_price")
            && stderr(&refused).contains("nothing has been changed"),
        "{}{}",
        stdout(&refused),
        stderr(&refused)
    );
    assert_eq!(
        scalar(db, "SELECT count(*) FROM app.t WHERE price <> 2"),
        2,
        "the stored values are as they were"
    );

    // Broken by every stored value, and by no converted one.
    let path = planned("price = round(price)", "applied.plan.json");
    let applied = apply(&path);
    assert_eq!(
        code(&applied),
        0,
        "{}{}",
        stdout(&applied),
        stderr(&applied)
    );
    assert_eq!(scalar(db, "SELECT count(*) FROM app.t WHERE price = 2"), 2);
}

fn a_key_after_a_conversion_is_refused_before_apply_runs_anything(pg: Pg) {
    let own = OwnDatabase::new(&pg.url(), "replayed-key");
    let db = own.connection();
    on_server(db, "CREATE SCHEMA app");
    let d = Demo::new(&format!("replayed-key-{}", pg.major()));
    d.table(BEFORE);
    succeeds(d.run(&["plan"]));
    d.commit();
    succeeds(d.run(&["bootstrap", "--db", db]));
    // Distinct as stored, and one value once converted.
    on_server(db, "INSERT INTO app.t VALUES (1, 1.50), (2, 2.25)");
    d.table(&format!(
        "{}unique:\n  uq_price: [price]\n",
        BEFORE.replace("numeric(10,2)", "numeric(10,0)")
    ));
    succeeds(d.run(&["plan"]));
    d.commit();
    let path = d.dir.join("refused.plan.json");
    succeeds(d.run(&["plan", "--db", db, "--out", path.to_str().unwrap()]));
    // `explain` asks no engine, and lists the key once.
    let explained = succeeds(d.run(&["explain", "--plan", path.to_str().unwrap()]));
    let listed = stdout(&explained)
        .matches("rows that would collide under the new unique constraint uq_price")
        .count();
    assert_eq!(listed, 1, "{}", stdout(&explained));
    let checksum = plan_checksum(&path);
    let refused = d.run(&[
        "apply",
        "--db",
        db,
        "--plan",
        path.to_str().unwrap(),
        "--checksum",
        &checksum,
        "--allow",
        "narrowing",
        "--allow",
        "constraint",
    ]);
    assert_ne!(code(&refused), 0);
    assert!(
        stderr(&refused)
            .contains("2 rows that would collide under the new unique constraint uq_price")
            && stderr(&refused).contains("nothing has been changed"),
        "{}{}",
        stdout(&refused),
        stderr(&refused)
    );
    assert_eq!(
        scalar(db, "SELECT count(*) FROM app.t WHERE price <> round(price)"),
        2,
        "the stored values are as they were"
    );

    // Under the project's bound no copy is made: the key is named unchecked,
    // and the engine refuses it inside the apply's transaction.
    std::fs::write(
        d.dir.join("pbps.yml"),
        "dialect: postgres\nmax_preflight_copy_mb: 0\n",
    )
    .unwrap();
    let refused = d.run(&[
        "apply",
        "--db",
        db,
        "--plan",
        path.to_str().unwrap(),
        "--checksum",
        &checksum,
        "--allow",
        "narrowing",
        "--allow",
        "constraint",
    ]);
    assert_ne!(code(&refused), 0);
    assert!(
        stderr(&refused).contains("max_preflight_copy_mb (0 MB)")
            && !stderr(&refused).contains("2 rows that would collide"),
        "{}{}",
        stdout(&refused),
        stderr(&refused)
    );
    assert_eq!(
        scalar(db, "SELECT count(*) FROM app.t WHERE price <> round(price)"),
        2,
        "the apply rolled back"
    );
}

on_both_servers! {
    a_check_after_a_conversion_is_judged_before_apply_runs_anything_on_both_servers =>
        a_check_after_a_conversion_is_judged_before_apply_runs_anything,
    a_key_after_a_conversion_is_refused_before_apply_runs_anything_on_both_servers =>
        a_key_after_a_conversion_is_refused_before_apply_runs_anything,
}
