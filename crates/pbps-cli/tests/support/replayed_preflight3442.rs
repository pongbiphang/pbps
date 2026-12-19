//! `apply` asks the engine which columns a new check reads, and judges it on
//! a copy of what the plan's earlier steps leave (ADR-0021, #3442).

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

on_both_servers! {
    a_check_after_a_conversion_is_judged_before_apply_runs_anything_on_both_servers =>
        a_check_after_a_conversion_is_judged_before_apply_runs_anything,
}
