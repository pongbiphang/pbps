//! `validate` and the rules a declaration is refused by.

use crate::demo::{A_VIEW, Demo, FINDING, LOOKUP, ONE_COLUMN, code, stderr, stdout};

#[test]
fn narrowing_a_type_is_reported_as_a_risk() {
    let d = Demo::new("narrow");
    d.table("table: dbo.t\ncolumns:\n  a: {type: nvarchar(200)}\n");
    d.run(&["plan"]);
    d.commit();

    d.table("table: dbo.t\ncolumns:\n  a: {type: nvarchar(50)}\n");
    let o = d.run(&["plan"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let s = stdout(&o);
    assert!(s.contains("narrowing"), "{s}");
    assert!(
        s.contains("--allow narrowing"),
        "the user must be told how to approve it: {s}"
    );
}

#[test]
fn adding_a_required_column_to_an_existing_table_is_gated() {
    let d = Demo::new("add-required");
    d.table(ONE_COLUMN);
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();

    d.table(
        "table: dbo.t\ncolumns:\n  id: {type: bigint, nullable: false}\n  required: {type: int, nullable: false}\n",
    );
    let o = d.run(&["plan"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let text = stdout(&o);
    assert!(text.contains("not-null"), "{text}");
    assert!(text.contains("--allow not-null"), "{text}");
}

#[test]
fn a_null_default_does_not_bypass_the_required_column_gate() {
    let d = Demo::new("add-required-null-default");
    d.table(ONE_COLUMN);
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();

    d.table(
        "table: dbo.t\ncolumns:\n  id: {type: bigint, nullable: false}\n  required: {type: int, nullable: false, default: \"CAST(NULL AS int)\"}\n",
    );
    let o = d.run(&["plan"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let text = stdout(&o);
    assert!(text.contains("not-null"), "{text}");
    assert!(text.contains("--allow not-null"), "{text}");
}

#[test]
fn an_invalid_declaration_is_rejected() {
    let d = Demo::new("invalid");
    d.table("table: no_schema_prefix\ncolumns:\n  a: {type: int}\n");
    let o = d.run(&["validate"]);
    assert_eq!(code(&o), FINDING);
}

/// The dialect's type knowledge reaches diff: two spellings of one type are not
/// a change, and validate rejects a type the engine does not have.
#[test]
fn respelling_a_type_produces_no_plan() {
    let d = Demo::new("plan-respell");
    d.table(ONE_COLUMN);
    let o = d.run(&["plan"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    d.commit();

    d.table("table: dbo.t\ncolumns:\n  id: {type: BIGINT, nullable: false}\n");
    let o = d.run(&["plan"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    assert!(
        stdout(&o).contains("No changes against HEAD ("),
        "{}",
        stdout(&o)
    );
}

/// A narrowing type change carries the narrowing risk into the printed plan.
#[test]
fn a_narrowing_change_is_flagged_in_the_plan() {
    let d = Demo::new("plan-narrowing");
    d.table("table: dbo.t\ncolumns:\n  name: {type: 'nvarchar(100)'}\n");
    let o = d.run(&["plan"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    d.commit();

    d.table("table: dbo.t\ncolumns:\n  name: {type: 'nvarchar(50)'}\n");
    let o = d.run(&["plan"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let out = stdout(&o);
    assert!(out.contains("[narrowing]"), "{out}");
    assert!(out.contains("--allow narrowing"), "{out}");
}

/// ADR-0003: a typo must not silently become a no-op.
#[test]
fn an_unknown_strategy_key_is_rejected() {
    let d = Demo::new("strategy-typo");
    d.table("table: dbo.t\nstrategy:\n  onlnie: true\ncolumns:\n  id: {type: int}\n");
    let o = d.run(&["validate"]);
    assert_ne!(code(&o), 0);
    assert!(stderr(&o).contains("onlnie"), "{}", stderr(&o));
}

/// Modules carry no data, so they carry no identity: a removed one is a drop
/// that needs no tombstone and no reason — but it still faces the gate, because
/// what it destroys is the validity of whatever depends on it.
#[test]
fn a_removed_module_drops_without_intent_but_needs_approval() {
    let d = Demo::new("module-drop");
    d.table(ONE_COLUMN);
    d.module("v.yml", A_VIEW);
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();

    std::fs::remove_file(d.dir.join("schema/v.yml")).unwrap();
    let o = d.run(&["plan"]);
    assert_eq!(
        code(&o),
        0,
        "a module drop must not need intent recorded first: {}",
        stderr(&o)
    );
    assert!(stdout(&o).contains("- drop view"), "{}", stdout(&o));
    assert!(stdout(&o).contains("--allow destructive"), "{}", stdout(&o));
    assert!(
        !crate::idtree::text(&d.dir).contains("active_t"),
        "a module must never enter the identity file"
    );
}

/// Reindenting a definition is not a change. A tool that re-stated every view
/// on every deploy would teach reviewers to skim the plan.
#[test]
fn reformatting_a_definition_is_not_a_change() {
    let d = Demo::new("module-noop");
    d.table(ONE_COLUMN);
    d.module("v.yml", A_VIEW);
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();

    d.module(
        "v.yml",
        "view: dbo.active_t\ndefinition: |-\n  SELECT id\n  FROM dbo.t\n  WHERE id > 0\n",
    );
    let o = d.run(&["plan"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    assert!(
        stdout(&o).contains("No changes against HEAD ("),
        "{}",
        stdout(&o)
    );
}

/// A trigger has to name a table that is actually managed here, or pbps would
/// be maintaining a trigger on an object it knows nothing about.
#[test]
fn a_trigger_on_an_undeclared_table_is_refused() {
    let d = Demo::new("module-trigger");
    d.table(ONE_COLUMN);
    d.module(
        "trg.yml",
        "trigger: dbo.trg_audit\non: dbo.absent\ndefinition: |-\n  AFTER INSERT AS SELECT 1;\n",
    );
    let o = d.run(&["validate"]);
    assert_ne!(code(&o), 0);
    assert!(stderr(&o).contains("not declared here"), "{}", stderr(&o));
}

/// `depends_on:` lists that close a cycle ask for two orders at once, and a
/// plan in name order would break one without saying which: refused by name
/// before anything is planned (#2083, DEC-2083.1). The same views with the
/// cycle opened plan.
#[test]
fn a_depends_on_cycle_is_refused_before_planning() {
    let d = Demo::new("depcycle");
    d.table(ONE_COLUMN);
    for (name, on) in [("a", "c"), ("b", "a"), ("c", "b")] {
        d.module(
            &format!("dbo.{name}.yml"),
            &format!(
                "view: dbo.{name}\ndepends_on: [dbo.{on}]\ndefinition: |-\n  SELECT id FROM dbo.t\n"
            ),
        );
    }
    let o = d.run(&["plan"]);
    assert_ne!(code(&o), 0, "{}", stdout(&o));
    assert!(
        stderr(&o).contains("`dbo.a`, `dbo.b`, `dbo.c` close a cycle"),
        "{}",
        stderr(&o)
    );
    assert!(
        !d.dir.join("plans").exists()
            || std::fs::read_dir(d.dir.join("plans"))
                .unwrap()
                .next()
                .is_none()
    );

    d.module(
        "dbo.a.yml",
        "view: dbo.a\ndefinition: |-\n  SELECT id FROM dbo.t\n",
    );
    let o = d.run(&["plan"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));

    // A view listing itself is a cycle of one, refused the same way by an
    // offline plan (#2189 review).
    d.module(
        "dbo.a.yml",
        "view: dbo.a\ndepends_on: [dbo.a]\ndefinition: |-\n  SELECT id FROM dbo.t\n",
    );
    let o = d.run(&["plan"]);
    assert_ne!(code(&o), 0, "{}", stdout(&o));
    assert!(
        stderr(&o).contains("`dbo.a` lists itself"),
        "{}",
        stderr(&o)
    );
    d.module(
        "dbo.a.yml",
        "view: dbo.a\ndefinition: |-\n  SELECT id FROM dbo.t\n",
    );

    // Negative: a revision that reverses a committed edge. The baseline's
    // `b -> a` is not carried beside the declared `a -> b` while `b` is
    // still declared, so nothing closes (#2083 review).
    d.commit();
    d.module(
        "dbo.a.yml",
        "view: dbo.a\ndepends_on: [dbo.b]\ndefinition: |-\n  SELECT id FROM dbo.t\n",
    );
    d.module(
        "dbo.b.yml",
        "view: dbo.b\ndefinition: |-\n  SELECT id FROM dbo.t\n",
    );
    let o = d.run(&["plan"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
}

#[test]
fn dropping_a_unique_constraint_explains_data_and_uniqueness_risks() {
    let d = Demo::new("unique-risk-explanation");
    d.table(&format!("{ONE_COLUMN}unique:\n  uq_id: [id]\n"));
    let first = d.run(&["plan"]);
    assert_eq!(code(&first), 0, "{}", stderr(&first));
    d.commit();
    d.table(ONE_COLUMN);
    let path = d.dir.join("unique-drop.json");
    let plan = d.run(&["plan", "--out", path.to_str().unwrap()]);
    assert_eq!(code(&plan), 0, "{}", stderr(&plan));
    let out = stdout(&plan);
    assert!(out.contains("1 change(s)"), "{out}");
    assert!(out.contains("- unique constraint uq_id"), "{out}");
    assert!(out.contains("--allow destructive"), "{out}");
    let summary = out
        .lines()
        .find(|line| line.trim_start().starts_with("destructive"))
        .expect("the destructive class is explained in the summary");
    let advice = out
        .lines()
        .find(|line| line.contains("Some of them are destructive"))
        .expect("the approval advice explains the destructive risk");
    for explanation in [summary, advice] {
        assert!(explanation.contains("data"), "{explanation}");
        assert!(
            explanation.contains("uniqueness guarantee"),
            "{explanation}"
        );
        assert!(!explanation.contains("will lose data"), "{explanation}");
        assert!(!explanation.contains("data is lost"), "{explanation}");
    }
    let explained = d.run(&["explain", "--plan", path.to_str().unwrap()]);
    assert_eq!(code(&explained), 0, "{}", stderr(&explained));
    assert!(
        stdout(&explained).contains("uniqueness guarantee"),
        "{}",
        stdout(&explained)
    );
    let json = d.run(&[
        "explain",
        "--plan",
        path.to_str().unwrap(),
        "--format",
        "json",
    ]);
    assert_eq!(code(&json), 0, "{}", stderr(&json));
    let v: serde_json::Value = serde_json::from_str(&stdout(&json)).unwrap();
    let risks = v["data"]["risks"].as_array().unwrap();
    assert_eq!(risks.len(), 1, "{v}");
    assert_eq!(risks[0]["class"], "destructive");
    let why = risks[0]["why"].as_str().unwrap();
    assert!(
        why.contains("data can be lost") && why.contains("uniqueness guarantee"),
        "{why}"
    );
}

/// The hole the `on:` constraint opened, and the reason every branch has to
/// name the other kinds: `trigger` + `on` + `view` is disqualified from the
/// view branch by `on`, so with the trigger branch saying nothing about `view`
/// it matched exactly one branch — which is what `oneOf` calls valid.
/// `convert_module` refuses it, so an editor was blessing a file `pbps
/// validate` rejects.
#[test]
fn the_module_schema_refuses_a_second_kind_beside_a_trigger() {
    let d = Demo::new("modulekinds");
    d.table(ONE_COLUMN);

    for body in [
        "trigger: dbo.tr\non: dbo.t\nview: dbo.v\ndefinition: |-\n  AFTER INSERT AS SELECT 1\n",
        "view: dbo.v\ntrigger: dbo.tr\ndefinition: |-\n  SELECT id FROM dbo.t\n",
    ] {
        d.module("dbo.two.yml", body);
        let o = d.run(&["validate"]);
        assert_eq!(code(&o), 2, "{body}: {}", stderr(&o));
        assert!(
            stderr(&o).contains("2 objects at once"),
            "{body}: {}",
            stderr(&o)
        );
    }
}

/// The other direction, and why the exclusions are `{"type": "null"}` rather
/// than `false`: YAML writes `procedure:` with nothing after it, serde reads
/// that as absent, and the loader accepts the file. `false` would have made the
/// schema stricter than the tool — a smaller failure than blessing what the
/// tool refuses, but the same disagreement.
#[test]
fn an_empty_kind_key_is_absent_to_both_the_loader_and_the_schema() {
    let d = Demo::new("modulenullkey");
    d.table(ONE_COLUMN);

    for body in [
        "view: dbo.v\nprocedure:\ndefinition: |-\n  SELECT id FROM dbo.t\n",
        "view: dbo.v\non:\ndefinition: |-\n  SELECT id FROM dbo.t\n",
        "trigger: dbo.tr\non: dbo.t\nview:\ndefinition: |-\n  AFTER INSERT AS SELECT 1\n",
    ] {
        d.module("dbo.one.yml", body);
        let o = d.run(&["validate"]);
        assert_eq!(code(&o), 0, "{body}: {}", stderr(&o));
    }
}

/// `Change::table()` returns a module's own name for a module change, so
/// counting its distinct values called a one-view plan "1 table". Modules are a
/// different kind of object (ADR-0002) and are counted apart.
#[test]
fn a_plan_of_modules_is_not_reported_as_a_plan_of_tables() {
    let d = Demo::new("modulecount");
    d.table(ONE_COLUMN);
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();
    d.module("v.yml", A_VIEW);

    let out = stdout(&d.run(&["plan"]));
    assert!(out.contains("1 module(s)"), "{out}");
    assert!(!out.contains("1 table(s)"), "a view is not a table: {out}");

    let v: serde_json::Value =
        serde_json::from_str(&stdout(&d.run(&["plan", "--format", "json"]))).unwrap();
    assert_eq!(v["data"]["modules"], 1, "{v}");
    assert_eq!(v["data"]["tables"], 0, "{v}");
}

/// And a plan touching both says both, rather than folding one into the other's
/// count.
#[test]
fn a_plan_touching_tables_and_modules_counts_them_separately() {
    let d = Demo::new("bothcount");
    d.table(ONE_COLUMN);
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();
    d.table(
        "table: dbo.t\ncolumns:\n  id: {type: bigint, nullable: false}\n  extra: {type: int}\n",
    );
    d.module("v.yml", A_VIEW);

    let out = stdout(&d.run(&["plan"]));
    assert!(out.contains("1 table(s) and 1 module(s)"), "{out}");
}

/// Removing a row from an `exact` declaration deletes it — and the plan says
/// so behind the `data-delete` gate rather than in the SQL alone.
#[test]
fn removing_a_row_from_an_exact_table_is_gated() {
    let d = Demo::new("datadelete");
    d.table(LOOKUP);
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();

    d.table(&LOOKUP.replace("    new: {label: New}\n", ""));
    let o = d.run(&["plan"]);
    let out = stdout(&o);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    assert!(out.contains("row new"), "{out}");
    assert!(out.contains("data-delete"), "the gate must be named: {out}");
}

/// The negative case, and the promise `ensure` makes: pbps never removes what
/// it did not declare in a table the application also writes to.
#[test]
fn removing_a_row_from_an_ensure_table_deletes_nothing() {
    let d = Demo::new("dataensure");
    let ensure = LOOKUP.replace("mode: exact", "mode: ensure");
    d.table(&ensure);
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();

    d.table(&ensure.replace("    new: {label: New}\n", ""));
    let o = d.run(&["plan"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    assert!(!stdout(&o).contains("row new"), "{}", stdout(&o));

    // The positive control, without which this test would also pass if
    // `ensure` mode planned nothing at all: adding a row still works.
    d.table(&ensure.replace(
        "    new: {label: New}\n",
        "    new: {label: New}\n    later: {label: Later}\n",
    ));
    let o = d.run(&["plan"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    assert!(stdout(&o).contains("row later"), "{}", stdout(&o));
}

/// `validate` reports the model's own rules against the file, so the user sees
/// the declaration rather than a constraint violation halfway through an apply.
#[test]
fn a_data_block_without_a_primary_key_fails_validate() {
    let d = Demo::new("datanokey");
    d.table(&LOOKUP.replace("primary_key: [code]\n", ""));
    let o = d.run(&["validate"]);
    assert_eq!(code(&o), FINDING, "{}", stdout(&o));
    let text = format!("{}{}", stdout(&o), stderr(&o));
    assert!(text.contains("primary key"), "{text}");
}

/// A warning, never a refusal: the tool says a thousand rows does not look like
/// reference data, and leaves the judgement with the project.
#[test]
fn an_oversized_data_block_warns_but_still_plans() {
    let d = Demo::new("datalarge");
    std::fs::write(d.dir.join("pbps.yml"), "dialect: mssql\nmax_data_rows: 2\n").unwrap();
    let rows: String = (0..3)
        .map(|i| format!("    r{i}: {{label: R{i}}}\n"))
        .collect();
    d.table(&format!(
        "table: dbo.t\ncolumns:\n  code: {{type: varchar(20), nullable: false}}\n  label: {{type: nvarchar(50), nullable: false}}\nprimary_key: [code]\ndata:\n  mode: exact\n  rows:\n{rows}"
    ));

    let o = d.run(&["validate", "--format", "json"]);
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    // The `data.max-rows` policy rule, with `max_data_rows` as its default
    // parameter (ADR-0008).
    let warning = v["findings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["id"] == "data.max-rows")
        .expect("the row-count warning remains alongside dialect notes");
    assert_eq!(warning["severity"], "warning", "{v}");
    // A warning is not a finding the pipeline must act on.
    assert_eq!(code(&o), 0, "{}", stdout(&o));
    assert_eq!(code(&d.run(&["plan"])), 0);
}

/// `plan --db` and `bootstrap` hand statements to a database that is not a
/// rehearsal, and used to ask none of the questions `validate` asks: a role
/// granting `execute` on a table reached an applyable plan, and its `GRANT` —
/// ordered after every table, row and module statement — would fail on a
/// database those statements had already changed (DECISIONS 141).
///
/// Offline on purpose: the refusal happens before the connection is opened,
/// so the unreachable address in the environment is the assertion. Without
/// the check the command gets as far as failing to connect.
#[test]
fn a_connected_plan_refuses_a_declaration_validate_would_reject() {
    let d = Demo::new("plan-db-validates");
    d.table(
        "table: dbo.customer\ncolumns:\n  id: {type: int, nullable: false}\nprimary_key: [id]\n",
    );
    std::fs::create_dir_all(d.dir.join("schema").join("roles")).unwrap();
    std::fs::write(
        d.dir.join("schema").join("roles").join("app_reader.yml"),
        "role: app_reader\ngrants:\n  dbo.customer: [execute]\n",
    )
    .unwrap();
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();

    // 127.0.0.1:1 answers nothing; reaching it at all is the failure.
    let unreachable = "Server=127.0.0.1,1;User Id=sa;Password=no;TrustServerCertificate=true";
    for command in [
        vec!["plan", "--db", unreachable],
        vec!["bootstrap", "--db", unreachable],
    ] {
        let o = d.run(&command);
        assert_ne!(code(&o), 0, "{}", stdout(&o));
        assert!(
            stderr(&o).contains("`execute` does not apply to `dbo.customer`"),
            "{command:?}: {}",
            stderr(&o)
        );
        assert!(
            !stderr(&o).contains("127.0.0.1"),
            "the declarations are refused before anything is connected to: {}",
            stderr(&o)
        );
    }
}

/// A naming rule set to `error` fails `validate` with the rule's own id, and
/// a suppression with a reason takes it back out — until its expiry.
#[test]
fn a_naming_policy_fails_validate_and_a_suppression_lifts_it_until_it_expires() {
    let d = Demo::new("policynaming");
    d.table("table: dbo.t\ncolumns:\n  CustomerId: {type: int}\n");
    std::fs::write(
        d.dir.join("pbps.yml"),
        "dialect: mssql\npolicies:\n  rules:\n    naming.column: {severity: error, pattern: \"[a-z_]+\"}\n",
    )
    .unwrap();
    let o = d.run(&["validate", "--format", "json"]);
    assert_eq!(code(&o), FINDING, "{}", stdout(&o));
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(v["findings"][0]["id"], "naming.column", "{v}");
    assert_eq!(v["findings"][0]["severity"], "error", "{v}");
    assert!(
        v["findings"][0]["message"]
            .as_str()
            .unwrap()
            .contains("`CustomerId`"),
        "{v}"
    );

    std::fs::write(
        d.dir.join("pbps.yml"),
        "dialect: mssql\npolicies:\n  rules:\n    naming.column: {severity: error, pattern: \"[a-z_]+\"}\n  suppress:\n    - rule: naming.column\n      on: dbo.t\n      reason: inherited\n      until: 2999-01-01\n",
    )
    .unwrap();
    let o = d.run(&["validate"]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));

    // Expired: the finding is back at its configured severity.
    std::fs::write(
        d.dir.join("pbps.yml"),
        "dialect: mssql\npolicies:\n  rules:\n    naming.column: {severity: error, pattern: \"[a-z_]+\"}\n  suppress:\n    - rule: naming.column\n      on: dbo.t\n      reason: inherited\n      until: 2000-01-01\n",
    )
    .unwrap();
    assert_eq!(code(&d.run(&["validate"])), FINDING);

    // And a block with a typo is refused by name rather than configuring
    // nothing: `naming.colum` silently doing nothing would be worse than the
    // rule having never been written.
    std::fs::write(
        d.dir.join("pbps.yml"),
        "dialect: mssql\npolicies:\n  rules:\n    naming.colum: error\n",
    )
    .unwrap();
    let o = d.run(&["validate", "--format", "json"]);
    assert_eq!(code(&o), FINDING);
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(v["findings"][0]["id"], "policy.invalid", "{v}");
    assert!(
        v["findings"][0]["message"]
            .as_str()
            .unwrap()
            .contains("naming.colum"),
        "{v}"
    );
}

/// The plan point: adding and dropping in one table is the expand/contract
/// lint, shown under the change at the project's severity — and at `error`
/// the plan is refused before any file is written.
#[test]
fn the_expand_contract_lint_is_shown_in_the_plan_and_at_error_refuses_it() {
    let d = Demo::new("policyplan");
    d.table("table: dbo.t\ncolumns:\n  id: {type: int}\n  old: {type: int}\n");
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();
    // Not a rename: an add plus a drop, recorded as such.
    d.table("table: dbo.t\ncolumns:\n  id: {type: int}\n  added: {type: int}\n");
    let o = d.run(&["drop", "dbo.t.old", "--reason", "gone"]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));

    let o = d.run(&["plan"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let out = stdout(&o);
    assert!(out.contains("warning: change.expand-contract"), "{out}");
    assert!(out.contains("- drop column old"), "{out}");

    // The same plan carries the finding into the saved artifact.
    let plan = d.dir.join("plan.json");
    assert_eq!(code(&d.run(&["plan", "--out", plan.to_str().unwrap()])), 0);
    let saved = std::fs::read_to_string(&plan).unwrap();
    assert!(saved.contains("change.expand-contract"), "{saved}");
    let o = d.run(&[
        "explain",
        "--plan",
        plan.to_str().unwrap(),
        "--format",
        "json",
    ]);
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert!(
        v["findings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["id"] == "change.expand-contract"),
        "{v}"
    );

    // Raised to error: refused, with nothing written.
    std::fs::write(
        d.dir.join("pbps.yml"),
        "dialect: mssql\npolicies:\n  rules:\n    change.expand-contract: error\n",
    )
    .unwrap();
    let refused = d.dir.join("refused.json");
    let o = d.run(&["plan", "--out", refused.to_str().unwrap()]);
    assert_eq!(code(&o), FINDING, "{}{}", stdout(&o), stderr(&o));
    assert!(stderr(&o).contains("policy"), "{}", stderr(&o));
    assert!(!refused.exists(), "a refused plan must not be written");
    let o = d.run(&["plan", "--format", "json"]);
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(v["result"], "findings", "{v}");
    assert!(
        v["findings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["id"] == "change.expand-contract" && f["severity"] == "error"),
        "{v}"
    );

    // Off: gone, and the plan is produced.
    std::fs::write(
        d.dir.join("pbps.yml"),
        "dialect: mssql\npolicies:\n  rules:\n    change.expand-contract: off\n",
    )
    .unwrap();
    let o = d.run(&["plan"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    assert!(!stdout(&o).contains("expand-contract"), "{}", stdout(&o));
}

/// `--since` evaluates the declaration rules for the objects whose identity
/// changed since the revision, so an estate can adopt a rule one table at a
/// time — and a rename counts as changed under both names.
/// `--since` reads the declarations at a revision through git, whose pathspec
/// resolves against the current directory while `<rev>:<path>` resolves
/// against the repository root. A project in a subdirectory listed nothing,
/// so every table read as changed and an error-level rule failed on the
/// legacy names `--since` exists to leave alone. Its sibling `load_from_git`
/// already carried the `--full-tree` for this; the second instance is the
/// shape.
#[test]
fn validate_since_reads_the_revision_from_the_repository_root() {
    let d = Demo::nested("policysince-nested", "db/app");
    std::fs::write(
        d.dir.join("pbps.yml"),
        "dialect: mssql\npolicies:\n  rules:\n    naming.table: {severity: error, pattern: \"[a-z_]+\"}\n",
    )
    .unwrap();
    d.table("table: dbo.OldTable\ncolumns:\n  id: {type: int}\n");
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();

    // Nothing changed since HEAD, so nothing is evaluated — though the name
    // fails the rule, which the plain `validate` confirms.
    assert_eq!(code(&d.run(&["validate"])), FINDING, "the rule does fail");
    let o = d.run(&["validate", "--since", "HEAD"]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));

    // And a table that did change is still seen, from the same subdirectory.
    std::fs::write(
        d.dir.join("schema").join("dbo.NewTable.yml"),
        "table: dbo.NewTable\ncolumns:\n  id: {type: int}\n",
    )
    .unwrap();
    assert_eq!(code(&d.run(&["plan"])), 0);
    let o = d.run(&["validate", "--since", "HEAD", "--format", "json"]);
    assert_eq!(code(&o), FINDING);
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    let messages: Vec<&str> = v["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["message"].as_str().unwrap())
        .collect();
    assert_eq!(messages.len(), 1, "{v}");
    assert!(messages[0].contains("NewTable"), "{v}");
}

/// A revision `--since` cannot resolve is a mistake, not an empty history.
///
/// Read as empty it is the loudest possible wrong answer: `changed_subjects`
/// marks every object changed, so a gradual-adoption rule fails declarations
/// nobody touched, and `plan` proposes creating the entire schema. The one
/// unresolvable revision that *is* the empty baseline is `HEAD` in a
/// repository with no commits.
#[test]
fn an_unknown_revision_is_refused_rather_than_read_as_empty() {
    let d = Demo::new("since-unknown");
    d.table("table: dbo.OldTable\ncolumns:\n  id: {type: int}\n");
    // Before the first commit HEAD does not resolve either, and that one is
    // the empty baseline: a repository with no previous version.
    assert_eq!(
        code(&d.run(&["plan"])),
        0,
        "an unborn HEAD is still the empty baseline"
    );
    d.commit();

    for args in [
        vec!["validate", "--since", "no-such-rev"],
        vec!["plan", "--since", "no-such-rev"],
    ] {
        let o = d.run(&args);
        let msg = format!("{}{}", stdout(&o), stderr(&o));
        assert_ne!(code(&o), 0, "{args:?} must not succeed: {msg}");
        assert!(msg.contains("no-such-rev"), "{args:?}: {msg}");
        assert!(msg.contains("not a revision"), "{args:?}: {msg}");
    }

    // The revision that does exist still works, and says nothing changed.
    let o = d.run(&["validate", "--since", "HEAD"]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
}

/// `git ls-tree --name-only` C-quotes any path outside ASCII with
/// `core.quotePath` at its default — measured: `schéma/dbo.t.yml` comes back
/// as `"sch\303\251ma/dbo.t.yml"`, and `git show <rev>:<that>` answers
/// `fatal: path ... does not exist`. So every historical read of a
/// declaration under such a path failed, on a repository that is perfectly
/// well formed (DECISIONS 180).
#[test]
fn a_declaration_under_a_non_ascii_path_is_readable_at_a_revision() {
    let d = Demo::new("unicodepath");
    std::fs::remove_file(d.dir.join("schema/dbo.t.yml")).ok();
    let file = d.dir.join("schema").join("dbo.té.yml");
    std::fs::write(&file, "table: dbo.te\ncolumns:\n  id: {type: int}\n").unwrap();
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();

    // Something has to have changed, or neither command reads the old tree
    // at all and the bug hides behind the short circuit.
    std::fs::write(
        &file,
        "table: dbo.te\ncolumns:\n  id: {type: int}\n  note: {type: nvarchar(50)}\n",
    )
    .unwrap();
    assert_eq!(code(&d.run(&["plan"])), 0);

    // The baseline is that revision's declarations. Skipped, it is *empty* —
    // and an empty baseline is not an error: the plan reports every table as
    // newly created and exits 0, which is the silence this codebase exists to
    // refuse (absent, empty and unreadable are three different things).
    let o = d.run(&["plan"]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    let out = format!("{}{}", stdout(&o), stderr(&o));
    assert!(!out.contains("baseline is empty"), "{out}");
    assert!(!out.contains("0 objects"), "{out}");
    // The revision holds the table, so the plan against it is the one column
    // that was added — not a `CREATE TABLE`.
    assert!(out.contains("note"), "{out}");
    assert!(!out.contains("create table"), "{out}");

    // And `validate --since` copies the same listing out to a scratch
    // directory: the second reader, and it had the same bug. Skipped there,
    // the revision looks empty and every object reads as changed.
    let o = d.run(&["validate", "--since", "HEAD"]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
}

#[test]
fn validate_since_evaluates_only_what_changed() {
    let d = Demo::new("policysince");
    std::fs::write(
        d.dir.join("pbps.yml"),
        "dialect: mssql\npolicies:\n  rules:\n    naming.table: {severity: error, pattern: \"[a-z_]+\"}\n",
    )
    .unwrap();
    d.table("table: dbo.OldTable\ncolumns:\n  id: {type: int}\n");
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();

    // Untouched since HEAD: nothing is evaluated, though the name fails the rule.
    assert_eq!(code(&d.run(&["validate"])), FINDING, "the rule does fail");
    let o = d.run(&["validate", "--since", "HEAD"]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));

    // A new table is changed.
    std::fs::write(
        d.dir.join("schema").join("dbo.NewTable.yml"),
        "table: dbo.NewTable\ncolumns:\n  id: {type: int}\n",
    )
    .unwrap();
    assert_eq!(code(&d.run(&["plan"])), 0);
    let o = d.run(&["validate", "--since", "HEAD", "--format", "json"]);
    assert_eq!(code(&o), FINDING);
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    let messages: Vec<&str> = v["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["message"].as_str().unwrap())
        .collect();
    assert_eq!(messages.len(), 1, "{v}");
    assert!(messages[0].contains("NewTable"), "{v}");

    // A table changed in content only — same uid, same name, same columns,
    // one type widened — is the object the revision touched, and identity
    // alone never saw it: `--since` accepted an error-level rule on it. (A
    // new column would mint a uid and count as identity; a type does not.)
    d.commit();
    let o = d.run(&["validate", "--since", "HEAD"]);
    assert_eq!(
        code(&o),
        0,
        "committed: nothing changed since HEAD {}",
        stderr(&o)
    );
    d.table("table: dbo.OldTable\ncolumns:\n  id: {type: bigint}\n");
    assert_eq!(code(&d.run(&["plan"])), 0);
    let o = d.run(&["validate", "--since", "HEAD", "--format", "json"]);
    assert_eq!(code(&o), FINDING, "{}{}", stdout(&o), stderr(&o));
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    let messages: Vec<&str> = v["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["message"].as_str().unwrap())
        .collect();
    assert_eq!(messages.len(), 1, "{v}");
    assert!(messages[0].contains("OldTable"), "{v}");
}

/// A plan a policy refuses writes nothing at all — the identity file included.
///
/// ADR-0008 says an `error` refuses to produce the plan before any file is
/// written, and the identity file is a file. Minting a uid and then refusing
/// left the identity file changed for a plan that does not exist, so the next
/// run compared against identities no reviewed plan ever used (DECISIONS 154).
#[test]
fn a_policy_refusal_leaves_the_identity_file_alone() {
    let d = Demo::new("policyids");
    d.table("table: dbo.t\ncolumns:\n  note: {type: nvarchar(100)}\n");
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();
    let before = crate::idtree::text(&d.dir);

    // One revision that both narrows a column — which the rule below refuses —
    // and adds a table, which is what mints a new uid.
    d.table("table: dbo.t\ncolumns:\n  note: {type: nvarchar(50)}\n");
    std::fs::write(
        d.dir.join("schema/dbo.u.yml"),
        "table: dbo.u\ncolumns:\n  id: {type: int}\n",
    )
    .unwrap();
    std::fs::write(
        d.dir.join("pbps.yml"),
        "dialect: mssql\npolicies:\n  rules:\n    change.narrowing-on-data: error\n",
    )
    .unwrap();

    let o = d.run(&["plan", "--format", "json"]);
    assert_eq!(code(&o), FINDING, "{}{}", stdout(&o), stderr(&o));
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert!(
        v["findings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["id"] == "change.narrowing-on-data" && f["severity"] == "error"),
        "{v}"
    );

    let after = crate::idtree::text(&d.dir);
    assert_eq!(
        before, after,
        "a refused plan must leave the identity file as it found it"
    );
    assert!(!after.contains("dbo.u"), "{after}");

    // And with the rule at its default the same revision goes through, so the
    // guard above is about the refusal and not about the write being broken.
    std::fs::write(d.dir.join("pbps.yml"), "dialect: mssql\n").unwrap();
    assert_eq!(code(&d.run(&["plan"])), 0);
    let after = crate::idtree::text(&d.dir);
    assert!(after.contains("dbo.u"), "{after}");
}

/// A revision that moved `schema_dir` is read at the paths *it* used.
///
/// The historical tree is listed at today's `schema_dir` and the identity tree
/// at today's `ids_dir`, so a revision that kept them elsewhere read
/// as an empty baseline: `plan` proposes creating the whole schema, and
/// `validate --since` marks every object changed — failing a gradual-adoption
/// policy on declarations nobody touched (DECISIONS 155).
#[test]
fn a_baseline_is_read_at_the_paths_its_own_revision_used() {
    let d = Demo::new("movedpaths");
    // The first revision keeps its declarations *nested*, which is the shape
    // that matters below: when the whole `legacy/` tree is gone, a path
    // conversion that asks git about the historical directory has to run it
    // inside a parent that does not exist either (DECISIONS 166).
    std::fs::create_dir_all(d.dir.join("legacy/schema")).unwrap();
    std::fs::write(
        d.dir.join("legacy/schema/dbo.t.yml"),
        "table: dbo.t\ncolumns:\n  note: {type: nvarchar(100)}\n",
    )
    .unwrap();
    std::fs::write(
        d.dir.join("pbps.yml"),
        "dialect: mssql\nschema_dir: legacy/schema\nids_dir: legacy/ids\n",
    )
    .unwrap();
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();

    // The second moves them, and says so in its own `pbps.yml`.
    std::fs::create_dir_all(d.dir.join("db/tables")).unwrap();
    std::fs::rename(
        d.dir.join("legacy/schema/dbo.t.yml"),
        d.dir.join("db/tables/dbo.t.yml"),
    )
    .unwrap();
    std::fs::rename(d.dir.join("legacy/ids"), d.dir.join("db/ids")).unwrap();
    std::fs::write(
        d.dir.join("pbps.yml"),
        "dialect: mssql\nschema_dir: db/tables\nids_dir: db/ids\n",
    )
    .unwrap();

    // Against the previous revision, the only change is where the files live —
    // which is not a schema change at all.
    let o = d.run(&["plan"]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    assert!(
        !stdout(&o).contains("create table"),
        "moving the files is not creating the schema: {}",
        stdout(&o)
    );
    assert!(
        !stderr(&o).contains("the baseline is empty"),
        "the previous revision has declarations, at its own path: {}",
        stderr(&o)
    );

    // Even when the old tree is gone from the working copy entirely — parent
    // directory and all, which is what makes the git question unanswerable.
    std::fs::remove_dir_all(d.dir.join("legacy")).unwrap();
    let o = d.run(&["plan"]);
    assert_eq!(
        code(&o),
        0,
        "the old declarations directory is gone from the working tree: {}{}",
        stdout(&o),
        stderr(&o)
    );
    assert!(!stdout(&o).contains("create table"), "{}", stdout(&o));

    // And `--since` agrees: nothing about `dbo.t` changed, so a rule that
    // would fail it is not evaluated against it.
    d.commit();
    std::fs::write(
        d.dir.join("pbps.yml"),
        "dialect: mssql\nschema_dir: db/tables\nids_dir: db/ids\n\
         policies:\n  rules:\n    naming.table: {severity: error, pattern: \"^x_\"}\n",
    )
    .unwrap();
    let o = d.run(&["validate", "--since", "HEAD~1"]);
    assert_eq!(
        code(&o),
        0,
        "a table the revision did not touch must not be judged: {}{}",
        stdout(&o),
        stderr(&o)
    );
}

#[test]
fn constraint_name_collisions_are_refused_before_connecting_on_both_dialects() {
    // Network-server dialects with `app.` schema and TCP targets (SQLite allows only `main`).
    for (dialect, unreachable) in [
        (
            "mssql",
            "Server=127.0.0.1,1;User Id=sa;Password=no;TrustServerCertificate=true",
        ),
        (
            "postgres",
            "host=127.0.0.1 port=1 user=postgres password=no dbname=none",
        ),
    ] {
        let d = Demo::new(&format!("constraint-names-{dialect}"));
        std::fs::write(d.dir.join("pbps.yml"), format!("dialect: {dialect}\n")).unwrap();
        let declaration = "table: app.t\ncolumns:\n  id: {type: int, nullable: false}\nprimary_key: [id]\nchecks:\n  shared: id > 0\nforeign_keys:\n  shared:\n    columns: [id]\n    references: app.t(id)\n";
        d.table(declaration);
        assert_eq!(code(&d.run(&["plan"])), 0);
        d.commit();
        for command in [
            vec!["validate"],
            vec!["plan", "--db", unreachable],
            vec!["bootstrap", "--db", unreachable],
        ] {
            let out = d.run(&command);
            assert_ne!(code(&out), 0, "{dialect} {command:?}: {}", stdout(&out));
            let message = format!("{}{}", stdout(&out), stderr(&out));
            for expected in ["foreign key", "check constraint", "`shared`"] {
                assert!(
                    message.contains(expected),
                    "{dialect} {command:?}: {message}"
                );
            }
            assert!(
                !message.contains("127.0.0.1"),
                "must refuse before connecting: {message}"
            );
        }
        d.table(&declaration.replace("foreign_keys:\n  shared:", "foreign_keys:\n  fk_t:"));
        let out = d.run(&["validate"]);
        assert_eq!(code(&out), 0, "{dialect}: {}{}", stdout(&out), stderr(&out));
    }
}

/// Only an engine with packages says a bare expression key's class was not
/// asked. Both refuse the declaration offline and open no connection; the one
/// that has packages adds that `plan --db` does not ask the target which class
/// the key takes (DEC-3296.1).
#[test]
fn only_an_engine_with_packages_reports_a_bare_keys_class_as_not_asked() {
    for (dialect, method, unreachable, asks) in [
        (
            "mssql",
            "gist",
            "Server=127.0.0.1,1;User Id=sa;Password=no;TrustServerCertificate=true",
            false,
        ),
        (
            "postgres",
            // PostgreSQL refuses a GiST key offline only by its class, which it
            // cannot know there; a GIN one it refuses without it.
            "gin",
            "host=127.0.0.1 port=1 user=postgres password=no dbname=none",
            true,
        ),
    ] {
        let d = Demo::new(&format!("bare-key-asked-{dialect}"));
        std::fs::write(d.dir.join("pbps.yml"), format!("dialect: {dialect}\n")).unwrap();
        d.table(&format!(
            "table: app.t\ncolumns:\n  id: {{type: int, nullable: false}}\nprimary_key: [id]\n\
             indexes:\n  ix:\n    method: {method}\n    keys:\n      - {{expression: \"id + 0\"}}\n"
        ));
        let out = d.run(&["plan", "--db", unreachable, "--format", "json"]);
        let message = format!("{}{}", stdout(&out), stderr(&out));
        assert_ne!(code(&out), 0, "{dialect}: {message}");
        assert!(message.contains("dialect.rejected"), "{dialect}: {message}");
        assert_eq!(
            message.contains("plan.operator-class-unasked"),
            asks,
            "{dialect}: {message}"
        );
    }
}

/// A project of every dialect with `parent(id)` and a `child` whose foreign key
/// references `parent` as `references` says (#3348).
fn fk_project(tag: &str, dialect: &str, schema: &str, references: &str, parent_key: &str) -> Demo {
    let d = Demo::new(&format!("fk-reference-{tag}-{dialect}"));
    std::fs::write(d.dir.join("pbps.yml"), format!("dialect: {dialect}\n")).unwrap();
    std::fs::write(
        d.dir.join("schema/parent.yml"),
        format!(
            "table: {schema}.parent\ncolumns:\n  id: {{type: int, nullable: false}}\n\
             primary_key: [{parent_key}]\n"
        ),
    )
    .unwrap();
    std::fs::write(
        d.dir.join("schema/child.yml"),
        format!(
            "table: {schema}.child\ncolumns:\n  id: {{type: int, nullable: false}}\n  \
             pid: {{type: int, nullable: false}}\nprimary_key: [id]\nforeign_keys:\n  \
             fk_child_parent:\n    columns: [pid]\n    references: {references}\n"
        ),
    )
    .unwrap();
    d
}

fn findings(d: &Demo) -> Vec<String> {
    let o = d.run(&["validate", "--format", "json"]);
    let report: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    report["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["message"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn a_foreign_key_to_an_undeclared_column_of_a_declared_table_is_refused() {
    for (dialect, schema) in [("postgres", "app"), ("mssql", "dbo")] {
        let d = fk_project(
            "undeclared",
            dialect,
            schema,
            &format!("{schema}.parent(pid)"),
            "id",
        );
        let o = d.run(&["validate"]);
        assert_eq!(code(&o), FINDING, "{dialect}: {}", stderr(&o));
        let said = findings(&d);
        assert_eq!(said.len(), 1, "{dialect}: {said:?}");
        for part in [
            &format!("{schema}.child"),
            "foreign key `fk_child_parent`",
            "`pid`",
            &format!("`{schema}.parent`"),
            "which that table does not declare",
        ] {
            assert!(said[0].contains(part), "{dialect}: {part}: {said:?}");
        }
        // Facts, no remedy: the sentence ends at what the table does not declare.
        assert!(
            said[0].ends_with("which that table does not declare"),
            "{dialect}: {said:?}"
        );
    }
}

#[test]
fn a_foreign_key_to_a_declared_column_still_validates() {
    for (dialect, schema) in [("postgres", "app"), ("mssql", "dbo"), ("sqlite", "main")] {
        let d = fk_project(
            "declared",
            dialect,
            schema,
            &format!("{schema}.parent(id)"),
            "id",
        );
        let o = d.run(&["validate"]);
        assert_eq!(code(&o), 0, "{dialect}: {}", stderr(&o));
    }
}

#[test]
fn a_foreign_key_to_a_table_outside_the_project_still_validates() {
    for (dialect, schema) in [("postgres", "app"), ("mssql", "dbo")] {
        let d = fk_project(
            "outside",
            dialect,
            schema,
            &format!("{schema}.elsewhere(pid)"),
            "id",
        );
        let o = d.run(&["validate"]);
        assert_eq!(code(&o), 0, "{dialect}: {}", stderr(&o));
    }
}

/// A name that differs only in case is another name here, as it is to the checks of
/// a table's own key columns: both refuse it.
#[test]
fn a_foreign_key_column_that_differs_only_in_case_is_judged_as_a_key_column_is() {
    for (dialect, schema) in [("postgres", "app"), ("mssql", "dbo")] {
        let d = fk_project(
            "case-fk",
            dialect,
            schema,
            &format!("{schema}.parent(ID)"),
            "id",
        );
        assert_eq!(code(&d.run(&["validate"])), FINDING, "{dialect}");
        let reference = findings(&d);
        assert!(reference[0].contains("`ID`"), "{dialect}: {reference:?}");
        // The same spelling in the parent's own primary key is refused alike.
        let d = fk_project(
            "case-pk",
            dialect,
            schema,
            &format!("{schema}.parent(id)"),
            "ID",
        );
        assert_eq!(code(&d.run(&["validate"])), FINDING, "{dialect}");
        let key = findings(&d);
        assert!(key[0].contains("`ID`"), "{dialect}: {key:?}");
    }
}

/// SQLite refuses it by its own rule, and says so once: the check of #3348 does not
/// add a second finding for the same mistake.
#[test]
fn sqlite_refuses_a_foreign_key_to_an_undeclared_column_once_and_in_its_own_words() {
    let d = fk_project("once", "sqlite", "main", "main.parent(pid)", "id");
    assert_eq!(code(&d.run(&["validate"])), FINDING);
    let said = findings(&d);
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].contains("foreign key mismatch"), "{said:?}");
}
