//! What commands write: the envelope, the documents, and where they go.

use std::process::Command;

#[cfg(unix)]
use crate::demo::write_plan;
use crate::demo::{
    BIN, Demo, FINDING, ONE_COLUMN, code, envelope_matches_schema, envelope_schema, stderr, stdout,
};
use crate::risky_plan;

#[test]
fn fmt_normalises_and_check_mode_never_writes() {
    let d = Demo::new("fmt");
    let messy = "table:    dbo.t\ncolumns:\n  id: {type: BIGINT, nullable: false}\n";
    d.table(messy);

    let o = d.run(&["fmt", "--check"]);
    assert_eq!(
        code(&o),
        FINDING,
        "a file that is not canonical should exit as a finding"
    );
    assert_eq!(
        std::fs::read_to_string(d.dir.join("schema/dbo.t.yml")).unwrap(),
        messy,
        "--check must never write a file"
    );

    assert_eq!(code(&d.run(&["fmt"])), 0);
    let after = std::fs::read_to_string(d.dir.join("schema/dbo.t.yml")).unwrap();
    assert!(
        after.contains("type: bigint"),
        "the type should be normalized: {after}"
    );
    assert_eq!(
        code(&d.run(&["fmt", "--check"])),
        0,
        "it should pass once rewritten"
    );
}

/// A file the tool writes must read back: a bare `no` is a boolean to YAML.
#[test]
fn fmt_quotes_scalars_that_yaml_would_misread() {
    let d = Demo::new("quote");
    d.table("table: dbo.t\ncolumns:\n  id: {type: int, default: no, description: 0123}\n");
    assert_eq!(code(&d.run(&["fmt"])), 0);

    let after = std::fs::read_to_string(d.dir.join("schema/dbo.t.yml")).unwrap();
    assert!(after.contains(r#"default: "no""#), "{after}");
    assert!(after.contains(r#"description: "0123""#), "{after}");

    // It reads back, and the values are unchanged.
    let o = d.run(&["validate"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
}

/// Written with explicit `\n` rather than a `\`-continued literal: Rust strips
/// the leading whitespace of a continued line, which silently unindents YAML.
const DOCUMENTED: &str = concat!(
    "table: dbo.t\n",
    "description: A documented table.\n",
    "strategy:\n",
    "  online: true\n",
    "columns:\n",
    "  id: {type: bigint, nullable: false, description: Surrogate key.}\n",
    "  old: {type: int, deprecated: use id instead}\n",
    "primary_key: [id]\n",
);

#[test]
fn docs_renders_markdown_to_stdout_by_default() {
    let d = Demo::new("docs-md");
    d.table(DOCUMENTED);
    let o = d.run(&["docs"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let out = stdout(&o);
    assert!(out.contains("A documented table."), "{out}");
    assert!(out.contains("Surrogate key."), "{out}");
    assert!(out.contains("## Do not use"), "{out}");
    assert!(out.contains("use id instead"), "{out}");
    assert!(out.contains("```mermaid"), "{out}");
}

/// The air-gap rule applies to artifacts too: a page that needs the network to
/// look right is not self-contained.
#[test]
fn docs_html_is_one_self_contained_file() {
    let d = Demo::new("docs-html");
    d.table(DOCUMENTED);
    let path = d.dir.join("schema.html");
    let o = d.run(&["docs", "--format", "html", "--out", path.to_str().unwrap()]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));

    let html = std::fs::read_to_string(&path).unwrap();
    assert!(html.starts_with("<!doctype html>"), "{html}");
    for forbidden in ["http://", "https://", "<script", "<link", "src="] {
        assert!(!html.contains(forbidden), "found `{forbidden}` in the page");
    }
    // Progress goes to stderr so a piped document is never corrupted.
    assert!(stdout(&o).is_empty(), "stdout: {}", stdout(&o));
}

#[test]
fn docs_html_keeps_roles_and_grants_for_both_dialects() {
    // Only dialects with `role:` declarations and schema grants (SQLite has neither).
    for (dialect, schema, schema_permission) in
        [("mssql", "dbo", "select"), ("postgres", "public", "usage")]
    {
        let d = Demo::new(&format!("docs-roles-{dialect}"));
        std::fs::write(d.dir.join("pbps.yml"), format!("dialect: {dialect}\n")).unwrap();
        d.table(&format!(
            "table: {schema}.customer\ncolumns:\n  id: {{type: bigint, nullable: false}}\n"
        ));
        let role = d.dir.join("schema/reporter.yml");
        std::fs::write(&role, format!(
            "role: 報表_reader\ndescription: 'Read-only <retail> & reporting'\ngrants:\n  {schema}.customer: [select]\n  schema::{schema}: [{schema_permission}]\n"
        )).unwrap();
        let empty_role = d.dir.join("schema/pending.yml");
        std::fs::write(&empty_role, "role: pending_access\ngrants: {}\n").unwrap();
        let valid = d.run(&["validate"]);
        assert_eq!(code(&valid), 0, "{}", stderr(&valid));
        let output = d.run(&["docs", "--format", "html"]);
        assert_eq!(code(&output), 0, "{}", stderr(&output));
        let html = stdout(&output);
        for expected in [
            "<h2>Roles</h2>",
            "報表_reader",
            "Read-only &lt;retail&gt; &amp; reporting",
            "pending_access",
            "No grants.",
        ] {
            assert!(
                html.contains(expected),
                "{dialect} missing {expected}: {html}"
            );
        }
        assert!(
            html.contains(&format!("<code>{schema}.customer</code></td><td>select")),
            "{html}"
        );
        assert!(
            html.contains(&format!(
                "<code>schema::{schema}</code></td><td>{schema_permission}"
            )),
            "{html}"
        );
        let path = d.dir.join("schema.html");
        let saved = d.run(&["docs", "--format", "html", "--out", path.to_str().unwrap()]);
        assert_eq!(code(&saved), 0, "{}", stderr(&saved));
        assert_eq!(std::fs::read_to_string(path).unwrap(), html);
        assert!(stdout(&saved).is_empty());
        assert!(!d.ids_dir().exists());
        std::fs::remove_file(role).unwrap();
        std::fs::remove_file(empty_role).unwrap();
        let without_roles = d.run(&["docs", "--format", "html"]);
        assert_eq!(code(&without_roles), 0, "{}", stderr(&without_roles));
        assert!(!stdout(&without_roles).contains("<h2>Roles</h2>"));
    }
}

/// Identical declarations must produce byte-identical files, or every docs run
/// would show up as a diff.
#[test]
fn docs_output_is_deterministic() {
    let d = Demo::new("docs-determinism");
    d.table(DOCUMENTED);
    let first = stdout(&d.run(&["docs"]));
    for _ in 0..3 {
        assert_eq!(stdout(&d.run(&["docs"])), first);
    }
    assert!(!first.is_empty());
}

/// A project that has never run `plan` has no ids file; documentation must not
/// be the one command that fails on it.
#[test]
fn docs_works_before_the_ids_file_exists() {
    let d = Demo::new("docs-no-ids");
    d.table(ONE_COLUMN);
    assert!(!d.ids_dir().exists());
    let o = d.run(&["docs", "--format", "erd"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    assert!(stdout(&o).starts_with("erDiagram"), "{}", stdout(&o));
}

/// Unlike `renamed_from`, a strategy is persistent: fmt must not quietly turn an
/// online alter into a blocking one.
#[test]
fn fmt_preserves_the_strategy_block() {
    let d = Demo::new("fmt-strategy");
    d.table(DOCUMENTED);
    let o = d.run(&["fmt"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let text = std::fs::read_to_string(d.dir.join("schema/dbo.t.yml")).unwrap();
    assert!(text.contains("strategy:\n  online: true"), "{text}");

    // And it is a fixpoint: a second fmt changes nothing.
    let o = d.run(&["fmt", "--check"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
}

/// `fmt` owns the file format for modules too, and a definition is exactly the
/// kind of text YAML quoting mangles.
#[test]
fn fmt_canonicalises_a_module_file() {
    let d = Demo::new("module-fmt");
    d.table(ONE_COLUMN);
    d.module(
        "v.yml",
        "view: dbo.active_t\ndefinition: \"SELECT id FROM dbo.t\"\n",
    );
    let o = d.run(&["fmt"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let written = std::fs::read_to_string(d.dir.join("schema/v.yml")).unwrap();
    assert!(written.contains("definition: |-"), "{written}");
    assert_eq!(
        code(&d.run(&["fmt", "--check"])),
        0,
        "fmt is not idempotent"
    );
}

// ---- Phase 3.1: one machine-readable shape, and three exit codes ----

/// The whole point of the JSON view is that a frontend can point at the line
/// without re-parsing a rendered diagnostic.
#[test]
fn validate_json_carries_the_id_the_file_and_the_line() {
    let d = Demo::new("vjson");
    // A semantic error rather than a dialect one: only the loader has a span,
    // because the dialect is span-free by design (constraint 1 in CLAUDE.md).
    // A second word alone now loads as an operator class (DEC-1169.1), so the
    // malformed key needs a third word that is not a direction.
    d.table("table: dbo.t\ncolumns:\n  id: {type: bigint}\nindexes:\n  ix:\n    columns: [id some_class sideways]\n");

    let o = d.run(&["validate", "--format", "json"]);
    assert_eq!(code(&o), FINDING, "{}", stderr(&o));
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();

    assert_eq!(v["schema_version"], 1);
    assert_eq!(v["command"], "validate");
    assert_eq!(v["result"], "findings");
    let f = &v["findings"][0];
    assert_eq!(f["id"], "load.semantic", "{v}");
    assert_eq!(f["severity"], "error");
    assert!(
        f["location"]["file"]
            .as_str()
            .unwrap()
            .ends_with("dbo.t.yml"),
        "{v}"
    );
    assert_eq!(f["location"]["line"], 6, "{v}");
}

/// A successful run must still produce the envelope: a consumer that only ever
/// sees JSON when something is wrong cannot tell "clean" from "did not run".
#[test]
fn validate_json_of_a_clean_project_is_ok_with_no_findings() {
    let d = Demo::new("vjsonok");
    d.table(ONE_COLUMN);

    let o = d.run(&["validate", "--format", "json"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(v["result"], "ok");
    assert_eq!(v["findings"].as_array().unwrap().len(), 0);
    assert_eq!(v["data"]["tables"], 1);
    assert_eq!(v["data"]["dialect"], "mssql");
}

/// `fmt --check` and `fmt` answer the same question and must not need two
/// parsers; `mode` is what separates "must be fixed" from "was fixed".
#[test]
fn fmt_json_names_each_file_and_which_mode_ran() {
    let d = Demo::new("fjson");
    d.table("table:  dbo.t\ncolumns:\n  id:  {type: BIGINT}\n");
    let other = d.dir.join("schema").join("other.yml");
    std::fs::write(&other, "table: dbo.other\ncolumns: {id: {type: BIGINT}}\n").unwrap();
    let paths = [d.dir.join("schema").join("dbo.t.yml"), other];
    let original: Vec<_> = paths.iter().map(|p| std::fs::read(p).unwrap()).collect();

    let o = d.run(&["fmt", "--check", "--format", "json"]);
    assert_eq!(code(&o), FINDING, "{}", stderr(&o));
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(v["data"]["mode"], "check");
    assert_eq!(v["findings"][0]["id"], "fmt.not-canonical");
    assert_eq!(v["findings"][0]["remedy"], "pbps fmt");
    assert_eq!(v["data"]["checked"], 2);
    assert_eq!(v["data"]["changed"], 2);
    for (path, original) in paths.iter().zip(original) {
        assert_eq!(std::fs::read(path).unwrap(), original);
    }

    let o = d.run(&["fmt", "--format", "json"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(v["data"]["mode"], "write");
    assert_eq!(v["result"], "ok", "a file that was fixed is not a finding");
    assert_eq!(v["findings"][0]["id"], "fmt.rewritten");
    assert_eq!(v["findings"][0]["severity"], "note");
    assert_eq!(v["data"]["checked"], 2);
    assert_eq!(v["data"]["changed"], 2);
    assert_eq!(v["findings"].as_array().unwrap().len(), paths.len());
    for path in paths {
        assert!(
            v["findings"]
                .as_array()
                .unwrap()
                .iter()
                .any(|f| { std::path::Path::new(f["location"]["file"].as_str().unwrap()) == path })
        );
    }
}

/// A clean plan still produces the envelope, with the shape of the change set
/// as data — a consumer that only ever sees JSON when something is wrong cannot
/// tell "clean" from "did not run".
#[test]
fn plan_json_of_a_clean_run_carries_the_change_summary() {
    let d = Demo::new("planjsonok");
    d.table(ONE_COLUMN);
    let o = d.run(&["plan", "--format", "json"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(v["result"], "ok");
    assert_eq!(v["data"]["changes"], 1);
    assert_eq!(v["data"]["tables"], 1);
    // The empty baseline is a warning, not silence: everything reading as newly
    // created is the one thing most easily mistaken for a real plan.
    assert_eq!(v["findings"][0]["id"], "baseline.empty");
}

// ---- Fifth review round ----

/// The envelope's `result` is what `scripts/findings-to-github.py` maps to its
/// own exit code — a pipe loses the producer's status. Two values could not
/// express "could not answer", so the converter turned `doctor`'s exit 1 into a
/// 2 and routed an unreachable database to the author of the schema change.
#[test]
fn the_envelope_result_matches_the_exit_code_the_command_used() {
    let d = Demo::new("resultcode");
    d.table(ONE_COLUMN);

    // Could not answer.
    std::fs::write(
        d.dir.join("pbps.yml"),
        "dialect: mssql\nenvironments:\n  prod:\n    url_env: PBPS_RESULT_UNSET\n",
    )
    .unwrap();
    let o = d.run(&["doctor", "--format", "json"]);
    assert_eq!(code(&o), 1, "{}", stderr(&o));
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(v["result"], "unanswerable");

    // Answered, and found something.
    std::fs::write(d.dir.join("pbps.yml"), "dialect: mssql\n").unwrap();
    d.table("table: dbo.t\ncolumns:\n  id: {type: jsonb}\n");
    let o = d.run(&["doctor", "--format", "json"]);
    assert_eq!(code(&o), FINDING, "{}", stderr(&o));
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(v["result"], "findings");

    // Answered, nothing to act on.
    d.table(ONE_COLUMN);
    let o = d.run(&["validate", "--format", "json"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(v["result"], "ok");
}

/// `fmt` on a file it cannot parse has not decided whether that file is
/// canonical — it never got to look. The findings are the parse errors; the
/// routing is "the tool could not run".
#[test]
fn fmt_on_an_unparseable_file_is_unanswerable_not_a_finding() {
    let d = Demo::new("fmtunparseable");
    d.table("table: dbo.t\ncolumns: [this is not a mapping\n");

    let o = d.run(&["fmt", "--check", "--format", "json"]);
    assert_eq!(code(&o), 1, "{}", stderr(&o));
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(v["result"], "unanswerable");
    assert!(
        v["findings"][0]["id"]
            .as_str()
            .unwrap()
            .starts_with("load."),
        "{v}"
    );
}

/// Everything in `plan` can fail before it reaches the point of serializing,
/// and a failure that escaped early printed prose to stderr and nothing to
/// stdout — so a consumer asking for JSON got "pbps produced no output" instead
/// of the typed findings it was owed.
#[test]
fn plan_json_emits_an_envelope_even_when_the_declarations_do_not_load() {
    let d = Demo::new("planearly");
    d.table("table: dbo.t\ncolumns: [unclosed\n");

    let o = d.run(&["plan", "--check", "--format", "json"]);
    // Exit 1 in both formats: `plan`'s question is "what changes", and with
    // declarations it cannot read it did not answer that. `validate` is the
    // command whose question *is* validity, and there the same errors are a
    // finding.
    assert_eq!(code(&o), 1, "{}", stderr(&o));
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(v["command"], "plan");
    assert_eq!(v["result"], "unanswerable");
    assert_eq!(v["findings"][0]["id"], "load.yaml");
    assert!(
        v["findings"][0]["location"]["file"]
            .as_str()
            .unwrap()
            .ends_with("dbo.t.yml"),
        "{v}"
    );
    // The human format still says the same thing, the same way it always did.
    assert_eq!(code(&d.run(&["plan", "--check"])), 1);
}

/// The one-envelope contract holds for the failures too. A missing or malformed
/// plan left stdout empty, so the converter reported its own generic "produced
/// no output" instead of a report naming the bad file.
#[test]
fn explain_json_emits_an_envelope_when_the_plan_cannot_be_read() {
    let d = Demo::new("explainbadplan");
    d.table(ONE_COLUMN);

    for plan in ["nowhere.json", "junk.json"] {
        if plan == "junk.json" {
            std::fs::write(d.dir.join(plan), "{\"nope\": 1}").unwrap();
        }
        let path = d.dir.join(plan);
        let o = d.run(&[
            "explain",
            "--plan",
            path.to_str().unwrap(),
            "--format",
            "json",
        ]);
        assert_eq!(code(&o), 1, "{plan}: {}", stderr(&o));
        let v: serde_json::Value = serde_json::from_str(&stdout(&o))
            .unwrap_or_else(|e| panic!("{plan}: stdout was not JSON ({e}): {}", stdout(&o)));
        assert_eq!(v["command"], "explain");
        assert_eq!(v["result"], "unanswerable", "{v}");
        assert_eq!(v["findings"][0]["id"], "plan.unreadable");
    }
}

/// `verify` could not answer, so it must say so through the envelope like every
/// other read-only command — not leave stdout empty for the converter to
/// report as its own generic failure.
#[test]
fn verify_json_emits_an_envelope_when_it_cannot_connect() {
    let d = Demo::new("verifyjson");
    d.table(ONE_COLUMN);

    let o = d.run(&[
        "verify",
        "--db",
        "Server=127.0.0.1,1;Database=nope;User Id=u;Password=p;TrustServerCertificate=true",
        "--format",
        "json",
    ]);
    assert_eq!(code(&o), 1, "{}", stderr(&o));
    let v: serde_json::Value = serde_json::from_str(&stdout(&o))
        .unwrap_or_else(|e| panic!("stdout was not JSON ({e}): {}", stdout(&o)));
    assert_eq!(v["command"], "verify");
    assert_eq!(v["result"], "unanswerable");
    assert_eq!(v["findings"][0]["id"], "environment.unreachable");
    // And still no connection string anywhere in it.
    assert!(!stdout(&o).contains("Password"), "{}", stdout(&o));
}

// ---- The sweep: every fallible step before a JSON branch ----
//
// The findings above arrived one command at a time, each one an error escaping
// through `?` before its command reached the envelope. Rather than wait for the
// rest to be reported, `output::or_unanswerable` was introduced and every such
// step in every read-only command routed through it. These are the sites that
// sweep found; they are grouped because they are one bug, not four.

/// Resolving the target happens in the dispatcher, before the command body, so
/// an unset `url_env` — the commonest first-run failure — escaped even though
/// the body itself was careful.
#[test]
fn verify_json_emits_an_envelope_when_the_environment_variable_is_unset() {
    let d = Demo::new("verifyunset");
    d.table(ONE_COLUMN);
    std::fs::write(
        d.dir.join("pbps.yml"),
        "dialect: mssql\nenvironments:\n  prod:\n    url_env: PBPS_VERIFY_UNSET\n",
    )
    .unwrap();

    let o = d.run(&["verify", "--env", "prod", "--format", "json"]);
    assert_eq!(code(&o), 1, "{}", stderr(&o));
    let v: serde_json::Value = serde_json::from_str(&stdout(&o))
        .unwrap_or_else(|e| panic!("stdout was not JSON ({e}): {}", stdout(&o)));
    assert_eq!(v["command"], "verify");
    assert_eq!(v["result"], "unanswerable");
    assert_eq!(v["findings"][0]["id"], "environment.unconfigured");
}

/// Listing the declarations is the step before `fmt` has anything at all to
/// say. A declarations path that is not a directory is a misconfigured
/// `pbps.yml`, not a formatting finding — but it still has to arrive as one.
#[test]
fn fmt_json_emits_an_envelope_when_the_declarations_cannot_be_listed() {
    let d = Demo::new("fmtunlistable");
    // A file where the schema directory should be: the listing fails for a
    // reason the user can act on, which is the case worth reporting. Permission
    // bits would not do — the test suite may run as root.
    std::fs::remove_dir_all(d.dir.join("schema")).unwrap();
    std::fs::write(d.dir.join("schema"), "not a directory\n").unwrap();

    let o = d.run(&["fmt", "--format", "json"]);
    assert_eq!(code(&o), 1, "{}", stderr(&o));
    let v: serde_json::Value = serde_json::from_str(&stdout(&o))
        .unwrap_or_else(|e| panic!("stdout was not JSON ({e}): {}", stdout(&o)));
    assert_eq!(v["command"], "fmt");
    assert_eq!(v["result"], "unanswerable");
    assert_eq!(v["findings"][0]["id"], "load.io");
}

/// The last upstream site in the escaping-`?` pattern, and the only one no
/// command body could have caught: project discovery runs before dispatch. Its
/// failure is also the very first one a new user meets.
#[test]
fn every_json_command_emits_an_envelope_when_the_project_cannot_be_discovered() {
    let d = Demo::new("nodiscovery");
    // A directory that is not a project and has no project above it: `pbps.yml`
    // is removed and the search must not escape into the repository this test
    // suite itself lives in.
    std::fs::remove_file(d.dir.join("pbps.yml")).unwrap();

    for command in [
        vec!["validate"],
        vec!["plan", "--check"],
        vec!["fmt", "--check"],
        vec!["doctor"],
        vec!["status"],
    ] {
        let mut args = command.clone();
        args.extend(["--format", "json"]);
        let o = d.run(&args);
        assert_eq!(code(&o), 1, "{command:?}: {}", stderr(&o));
        let v: serde_json::Value = serde_json::from_str(&stdout(&o))
            .unwrap_or_else(|e| panic!("{command:?}: stdout was not JSON ({e}): {}", stdout(&o)));
        assert_eq!(v["command"], command[0], "{v}");
        assert_eq!(v["result"], "unanswerable", "{v}");
        assert_eq!(v["findings"][0]["id"], "project.undiscoverable", "{v}");
    }
}

/// The negative half: a command that speaks no envelope must not grow one, and
/// the human format must stay human. A JSON envelope on stdout where a script
/// expects a rendered document would be a new bug, not a fix.
#[test]
fn a_command_without_an_envelope_does_not_gain_one_from_the_discovery_wrapper() {
    let d = Demo::new("nodiscoveryhuman");
    std::fs::remove_file(d.dir.join("pbps.yml")).unwrap();

    for args in [vec!["validate"], vec!["docs"], vec!["unlock", "--env", "x"]] {
        let o = d.run(&args);
        assert_ne!(code(&o), 0, "{args:?}");
        assert!(
            !stdout(&o).trim_start().starts_with('{'),
            "{args:?} printed an envelope on stdout: {}",
            stdout(&o)
        );
    }
}

// ---- Sixteenth review round ----

/// A plan that reads and deserializes perfectly can still carry a typed change
/// the emitter refuses — a `create_table` whose table has no columns. That is a
/// third, later failure than the two `cmd_explain` already handled, and it left
/// the reviewer's own command printing nothing at all.
#[test]
fn explain_json_emits_an_envelope_when_a_plan_cannot_be_rendered() {
    let d = Demo::new("explainunrenderable");
    d.table(ONE_COLUMN);
    d.commit();
    let plan = d.dir.join("plan.json");
    assert_eq!(code(&d.run(&["plan", "--out", plan.to_str().unwrap()])), 0);
    let raw = std::fs::read_to_string(&plan).unwrap();
    let mut v: serde_json::Value = serde_json::from_str(&raw).unwrap();

    // Empty the created table's columns. The plan stays a structurally valid,
    // current-version plan that deserializes cleanly — which is the point: the
    // two earlier guards both pass, and only the emitter can refuse it.
    let changes = v["changes"]["changes"].as_array_mut().unwrap();
    let target = changes
        .iter_mut()
        .find(|c| c["op"] == "create_table")
        .expect("the plan should create a table");
    target["table"]["columns"] = serde_json::json!({});
    let broken = d.dir.join("broken.json");
    std::fs::write(&broken, serde_json::to_string_pretty(&v).unwrap()).unwrap();

    let o = d.run(&[
        "explain",
        "--plan",
        broken.to_str().unwrap(),
        "--format",
        "json",
    ]);
    assert_ne!(code(&o), 0, "{}", stderr(&o));
    let v: serde_json::Value = serde_json::from_str(&stdout(&o))
        .unwrap_or_else(|e| panic!("stdout was not JSON ({e}): {}", stdout(&o)));
    assert_eq!(v["command"], "explain");
    assert_eq!(v["result"], "unanswerable", "{v}");
    // Specifically the *third* guard, not one of the two that already existed:
    // a plan.unreadable here would mean the fixture is broken in a way that
    // never reaches the emitter, and the test would pass without testing this.
    assert_eq!(v["findings"][0]["id"], "plan.unexplainable", "{v}");
}

// ---- Seventeenth review round ----

/// A `--base` that is missing, malformed or of an unsupported version is a
/// failure of the *input*: the command never got as far as comparing anything.
/// It escaped before the JSON branch, so an offline `plan` in CI printed
/// nothing at all for the commonest way of pointing it at the wrong file.
#[test]
fn plan_json_emits_an_envelope_when_the_baseline_cannot_be_read() {
    let d = Demo::new("planbadbase");
    d.table(ONE_COLUMN);
    // The identity check runs first, so the project has to be settled or the
    // test would pass on a `identity.stale` finding instead — a different
    // envelope, from a different guard.
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();

    for base in ["nowhere.json", "junk.json"] {
        if base == "junk.json" {
            std::fs::write(d.dir.join(base), "not a state snapshot").unwrap();
        }
        let path = d.dir.join(base);
        let o = d.run(&[
            "plan",
            "--check",
            "--base",
            path.to_str().unwrap(),
            "--format",
            "json",
        ]);
        assert_eq!(code(&o), 1, "{base}: {}", stderr(&o));
        let v: serde_json::Value = serde_json::from_str(&stdout(&o))
            .unwrap_or_else(|e| panic!("{base}: stdout was not JSON ({e}): {}", stdout(&o)));
        assert_eq!(v["command"], "plan");
        assert_eq!(v["result"], "unanswerable", "{v}");
        assert_eq!(v["findings"][0]["id"], "baseline.unreadable", "{v}");
    }
}

/// The artifact is the deliverable, so a `--out` that cannot be written is a
/// failure of the whole command — and it escaped before the JSON branch. A
/// missing parent directory is the ordinary way this happens in CI.
#[test]
fn plan_json_emits_an_envelope_when_the_artifact_cannot_be_written() {
    let d = Demo::new("planunwritable");
    d.table(ONE_COLUMN);
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();

    let nowhere = d.dir.join("no/such/dir/plan.json");
    for flag in ["--out", "--sql"] {
        let o = d.run(&["plan", flag, nowhere.to_str().unwrap(), "--format", "json"]);
        assert_eq!(code(&o), 1, "{flag}: {}", stderr(&o));
        let v: serde_json::Value = serde_json::from_str(&stdout(&o))
            .unwrap_or_else(|e| panic!("{flag}: stdout was not JSON ({e}): {}", stdout(&o)));
        assert_eq!(v["command"], "plan");
        assert_eq!(v["result"], "unanswerable", "{v}");
        assert_eq!(v["findings"][0]["id"], "plan.unwritable", "{v}");
    }
}

// ---- Twenty-second review round ----

/// The refusal added one round earlier was a bare `return`, which put back the
/// escape the rest of `explain` had just been cured of. A new refusal is still
/// an answer, and a consumer has to be able to read it.
#[test]
fn explain_json_emits_an_envelope_when_the_target_flags_conflict() {
    let d = Demo::new("explainbothjson");
    let plan = risky_plan(&d);

    let o = d.run(&[
        "explain",
        "--plan",
        plan.to_str().unwrap(),
        "--db",
        "Server=x;Database=y",
        "--env",
        "prod",
        "--format",
        "json",
    ]);
    assert_ne!(code(&o), 0, "{}", stdout(&o));
    let v: serde_json::Value = serde_json::from_str(&stdout(&o))
        .unwrap_or_else(|e| panic!("stdout was not JSON ({e}): {}", stdout(&o)));
    assert_eq!(v["command"], "explain");
    assert_eq!(v["result"], "unanswerable", "{v}");
    assert_eq!(v["findings"][0]["id"], "target.conflicting", "{v}");
}

/// Flag validations run before `cmd_plan` and its JSON handling, which is
/// exactly why they escaped the envelope. A consumer told "produced no output"
/// cannot say which flags contradicted each other.
#[test]
fn plan_json_emits_an_envelope_when_the_flags_contradict() {
    let d = Demo::new("planflags");
    d.table(ONE_COLUMN);
    d.commit();

    for args in [
        vec!["plan", "--check", "--db", "Server=x;Database=y"],
        vec!["plan", "--staged"],
    ] {
        let mut argv = args.clone();
        argv.extend(["--format", "json"]);
        let o = d.run(&argv);
        assert_eq!(code(&o), 1, "{args:?}: {}", stderr(&o));
        let v: serde_json::Value = serde_json::from_str(&stdout(&o))
            .unwrap_or_else(|e| panic!("{args:?}: stdout was not JSON ({e}): {}", stdout(&o)));
        assert_eq!(v["command"], "plan");
        assert_eq!(v["result"], "unanswerable", "{v}");
        assert_eq!(v["findings"][0]["id"], "flags.conflicting", "{v}");
    }
}

/// The same three refusals through `--format json`. The `--dev` half used to be
/// a `bail!` deep inside the command, after the artifact writes, so a consumer
/// asking for JSON got an empty stdout and the converter's generic "no output"
/// — which names no flag and so cannot be acted on.
#[test]
fn check_mode_refusals_reach_the_json_envelope() {
    let d = Demo::new("checkwritesjson");
    d.table(ONE_COLUMN);
    d.run(&["plan"]);
    d.commit();

    let artifact = d.dir.join("artifact.json");
    for args in [
        vec!["plan", "--check", "--dev", "docker://mssql"],
        vec!["plan", "--check", "--out", artifact.to_str().unwrap()],
        vec!["plan", "--check", "--sql", artifact.to_str().unwrap()],
    ] {
        let mut argv = args.clone();
        argv.extend(["--format", "json"]);
        let o = d.run(&argv);
        assert_eq!(code(&o), 1, "{args:?}: {}", stderr(&o));
        let v: serde_json::Value = serde_json::from_str(&stdout(&o))
            .unwrap_or_else(|e| panic!("{args:?}: stdout was not JSON ({e}): {}", stdout(&o)));
        assert_eq!(v["command"], "plan");
        assert_eq!(v["result"], "unanswerable", "{v}");
        assert_eq!(v["findings"][0]["id"], "flags.conflicting", "{v}");
        assert!(!artifact.exists(), "{args:?} wrote the artifact anyway");
    }
}

#[test]
fn an_offline_plan_still_speaks_json() {
    let d = Demo::new("planofflinejson");
    d.table(ONE_COLUMN);
    let o = d.run(&["plan", "--format", "json"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(v["command"], "plan");
    assert_eq!(v["result"], "ok", "{v}");
    assert!(v["data"].get("connected_checks").is_none(), "{v}");
}

/// A file whose name holds a byte that is not valid UTF-8.
///
/// `#[cfg(unix)]` says the *API* can spell the name; it does not say the
/// filesystem will store one. Linux passes the bytes through, so the two tests
/// below are real coverage there and in CI; macOS's APFS validates them and
/// fails the create with `EILSEQ`. Those tests are therefore **`ignore`d on
/// macOS**, where the harness counts and prints them as such, rather than
/// skipped at runtime: a runtime skip that returns `Ok` is a test the harness
/// reports as passing with its assertions never run, and an `eprintln!` from
/// a passing test is captured, so nobody would ever see it.
///
/// Everywhere else the create must succeed. Any error — `ENOSPC`, `EMFILE`, a
/// filesystem nobody expected — fails the test, because a filesystem that
/// cannot produce the input is exactly the thing the `ignore` above is for,
/// and anything else is a broken test environment that must not read as
/// coverage.
#[cfg(unix)]
fn non_utf8_path(dir: &std::path::Path, bytes: &[u8]) -> std::path::PathBuf {
    use std::os::unix::ffi::OsStrExt as _;

    let path = dir.join(std::ffi::OsStr::from_bytes(bytes));
    std::fs::write(&path, b"").unwrap_or_else(|e| {
        panic!(
            "cannot create a non-UTF-8 filename at {} ({e}); if this filesystem cannot hold \
             one, the test belongs behind a cfg `ignore`, not a runtime skip",
            dir.display()
        )
    });
    path
}

/// On Unix a filename is bytes, and `Path::display()` substitutes U+FFFD for
/// the ones that are not UTF-8. That character is not in `shell_arg`'s bare set
/// and is not one of its refusals either, so a lossy path came back neatly
/// double-quoted — naming a *different* file, usually one that does not exist.
/// `explain` had read the real plan and would then advertise a command that
/// cannot open it.
///
/// Unix-only because no other platform can produce the input.
#[cfg(unix)]
#[cfg_attr(
    target_os = "macos",
    ignore = "APFS refuses a filename that is not valid UTF-8 (EILSEQ); the input cannot exist here"
)]
#[test]
fn a_plan_path_that_is_not_utf8_becomes_the_placeholder() {
    let d = Demo::new("lossypath");
    d.table(ONE_COLUMN);
    // An *applyable* plan: `explain` prints no approval command for a preview,
    // by design, so a preview would pass this test without exercising anything.
    let src = write_plan(&d, "src.json", "transactional");
    // 0xFF is not valid UTF-8 in any position.
    let lossy = non_utf8_path(&d.dir, b"plan-\xff-.json");
    std::fs::copy(&src, &lossy).unwrap();

    let o = Command::new(BIN)
        .arg("--project")
        .arg(&d.dir)
        .arg("explain")
        .arg("--plan")
        .arg(&lossy)
        .output()
        .unwrap();
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let out = stdout(&o);

    // It read the real file, which is the premise: the report is about this
    // plan, and only the *command* it advertises was wrong.
    assert!(
        out.contains("prod as queried (entry #1)"),
        "the plan itself was not read:\n{out}"
    );
    let line = out
        .lines()
        .find(|l| l.trim_start().starts_with("pbps apply"))
        .unwrap_or_else(|| panic!("no approval command in:\n{out}"));
    assert!(
        line.contains("\"<plan path>\""),
        "a path that cannot be spelled must not be advertised: {line}"
    );
    // And the literal is still shown, on a line of its own, so the reader can
    // see what was read even though it cannot be pasted.
    assert!(out.contains("\"<plan path>\" is:"), "{out}");
}

// ---- Thirty-first review round ----

/// The other place round 30's lossy path went, and the worse one: serde's
/// `Path` impl **fails** on a path that is not UTF-8, so a `PathBuf` in
/// `Location.file` made that failure the whole envelope's. `explain --plan
/// <non-UTF-8> --format json` on an unreadable plan printed nothing at all and
/// exited 1 with `error: path contains invalid UTF-8 characters` — the
/// one-envelope contract broken by the envelope itself.
///
/// `Location.file` is a `String` now, built with `to_str`, and the location is
/// dropped when the path cannot be spelled. Dropping the pointer keeps the
/// finding; a lossy pointer would name a different file.
#[cfg(unix)]
#[cfg_attr(
    target_os = "macos",
    ignore = "APFS refuses a filename that is not valid UTF-8 (EILSEQ); the input cannot exist here"
)]
#[test]
fn an_unreadable_plan_at_a_non_utf8_path_still_produces_an_envelope() {
    let d = Demo::new("lossyenvelope");
    d.table(ONE_COLUMN);
    let bad = non_utf8_path(&d.dir, b"bad-\xff-.json");
    std::fs::write(&bad, "{ not json").unwrap();

    let o = Command::new(BIN)
        .arg("--project")
        .arg(&d.dir)
        .arg("explain")
        .arg("--plan")
        .arg(&bad)
        .args(["--format", "json"])
        .output()
        .unwrap();

    assert_eq!(code(&o), 1, "{}", stderr(&o));
    let v: serde_json::Value = serde_json::from_str(&stdout(&o))
        .unwrap_or_else(|e| panic!("stdout was not JSON ({e}): {:?}", stdout(&o)));
    assert_eq!(v["command"], "explain");
    assert_eq!(v["result"], "unanswerable", "{v}");
    assert_eq!(v["findings"][0]["id"], "plan.unreadable", "{v}");
    // No location rather than a lossy one: a consumer keying off
    // `location.file` would open the wrong file, or none.
    assert!(v["findings"][0]["location"].is_null(), "{v}");

    // The negative case in the same shape: an ordinary path still carries its
    // location, so the fix did not simply stop reporting them.
    let ok = d.dir.join("also-bad.json");
    std::fs::write(&ok, "{ not json").unwrap();
    let o = d.run(&[
        "explain",
        "--plan",
        ok.to_str().unwrap(),
        "--format",
        "json",
    ]);
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(v["findings"][0]["id"], "plan.unreadable", "{v}");
    assert!(
        v["findings"][0]["location"]["file"]
            .as_str()
            .is_some_and(|f| f.ends_with("also-bad.json")),
        "{v}"
    );
}

/// Every offline command that speaks the envelope emits one the published
/// schema accepts.
///
/// This is the contract ADR-0015 decision 1 rests on: the UI parses envelopes
/// and nothing else, so a payload that grows a field the schema does not
/// describe is a UI that cannot read its own tool. The connected commands are
/// covered by the live test below, and `explain` by the one after it, so that
/// every branch of the schema is exercised by output some command actually
/// produced.
#[test]
fn every_offline_envelope_matches_the_published_schema() {
    let validator = jsonschema::validator_for(&envelope_schema()).expect("the schema compiles");

    let d = Demo::new("envelope-offline");
    d.table("table: dbo.t\ncolumns:\n  id: { type: int, nullable: false }\nprimary_key: [id]\n");
    d.commit();

    let plan = d.dir.join("p.json");
    for (label, args) in [
        ("validate", vec!["validate", "--format", "json"]),
        ("fmt", vec!["fmt", "--check", "--format", "json"]),
        ("plan", vec!["plan", "--format", "json"]),
        ("doctor", vec!["doctor", "--format", "json"]),
        (
            "plan",
            vec!["plan", "--out", plan.to_str().unwrap(), "--format", "json"],
        ),
        (
            "explain",
            vec![
                "explain",
                "--plan",
                plan.to_str().unwrap(),
                "--format",
                "json",
            ],
        ),
    ] {
        envelope_matches_schema(&validator, label, &d.run(&args));
    }

    // The unhappy shapes too. An envelope a command emits only when something
    // is wrong is the one a consumer meets on its worst day, and it is exactly
    // the shape nobody looks at while adding a field.
    let broken = Demo::new("envelope-offline-broken");
    broken.table("table: dbo.t\ncolumns:\n  id: { type: nonsense }\n");
    broken.commit();
    envelope_matches_schema(
        &validator,
        "validate",
        &broken.run(&["validate", "--format", "json"]),
    );
    envelope_matches_schema(
        &validator,
        "status",
        // No environments configured: `status`'s one-finding envelope, with no
        // `data` at all.
        &broken.run(&["status", "--format", "json"]),
    );
}

/// The published schema refuses an envelope from a version it does not describe.
///
/// SPEC §9.8 says `schema_version` is the version of the envelope alone and
/// that it moves when a consumer would have to change. A schema that accepted
/// any integer there said "fine" about precisely the case the field exists to
/// refuse: a later envelope, with fields this document does not describe, read
/// by a consumer written against this one. Pinned, the mismatch is a validation
/// error the consumer already handles rather than a silent misreading.
#[test]
fn an_envelope_from_a_later_version_is_refused_by_this_schema() {
    let validator = jsonschema::validator_for(&envelope_schema()).expect("the schema compiles");
    let d = Demo::new("envelope-version");
    d.table("table: dbo.t\ncolumns:\n  id: { type: int, nullable: false }\nprimary_key: [id]\n");
    d.commit();

    let o = d.run(&["validate", "--format", "json"]);
    let mut v: serde_json::Value = serde_json::from_str(&stdout(&o)).expect("JSON");
    // The premise: as emitted, it validates.
    validator
        .validate(&v)
        .expect("the envelope this build emits");

    let now = v["schema_version"].as_u64().expect("a version");
    v["schema_version"] = serde_json::json!(now + 1);
    assert!(
        validator.validate(&v).is_err(),
        "a later envelope must not validate against this document: {v}"
    );
    // And not merely because the number changed: the same envelope with the
    // version it was emitted with is accepted again, so the refusal is the
    // version and nothing else.
    v["schema_version"] = serde_json::json!(now);
    validator.validate(&v).expect("unchanged again");
}

/// Every command name in the schema is one this binary can produce, and every
/// command that emits an envelope is in the schema.
///
/// The list in `envelope_branches!` is written by hand, and a hand-written list
/// beside a `--format json` flag is exactly the pair that drifts: a new command
/// ships with the flag, nothing describes its payload, and the UI meets it as a
/// parse error. `--help` is the other side of the pair, and it is generated.
#[test]
fn the_schema_describes_every_command_that_emits_an_envelope() {
    let schema = envelope_schema();
    let described: std::collections::BTreeSet<String> = schema["oneOf"]
        .as_array()
        .expect("oneOf is a list")
        .iter()
        .map(|b| {
            let r = b["$ref"].as_str().expect("a branch is a $ref");
            schema["$defs"][r.trim_start_matches("#/$defs/")]["properties"]["command"]["const"]
                .as_str()
                .expect("each branch pins its command")
                .to_owned()
        })
        .collect();

    // Discovered from `--help`, not from a second list here: a command with a
    // `--format` option that takes `json` is a command that emits an envelope,
    // and `docs`, whose `--format` names a document format, is the one
    // deliberate exception.
    //
    // Read section by section rather than by scanning the whole page: the
    // first attempt matched any help text containing the two words, and
    // `pbps schema` — whose `--kind` lists a value documented as "the
    // `--format json` envelope" — came back as a command that emits one.
    fn help(args: &[&str]) -> String {
        String::from_utf8_lossy(
            &Command::new(BIN)
                .args(args)
                .arg("--help")
                .output()
                .unwrap()
                .stdout,
        )
        .into_owned()
    }

    /// The names listed under `Commands:`, which is where clap puts
    /// subcommands and nothing else.
    fn subcommands(help: &str) -> Vec<String> {
        let mut out = Vec::new();
        let mut inside = false;
        for line in help.lines() {
            if line.starts_with("Commands:") {
                inside = true;
                continue;
            }
            if inside && !line.starts_with("  ") {
                break;
            }
            if let Some(name) = inside
                .then(|| line.split_whitespace().next())
                .flatten()
                .filter(|n| *n != "help")
            {
                out.push(name.to_owned());
            }
        }
        out
    }

    /// Whether this command takes `--format json` — an option line, not a
    /// mention of the words somewhere in a description.
    fn takes_format_json(help: &str) -> bool {
        help.lines().any(|l| l.trim_start().starts_with("--format")) && help.contains("json")
    }

    let mut emitting = std::collections::BTreeSet::new();
    let top = help(&[]);
    for name in subcommands(&top) {
        if name == "docs" {
            continue;
        }
        let page = help(&[&name]);
        if takes_format_json(&page) {
            emitting.insert(name.clone());
        }
        for sub in subcommands(&page) {
            if takes_format_json(&help(&[&name, &sub])) {
                emitting.insert(format!("{name} {sub}"));
            }
        }
    }

    assert_eq!(
        described, emitting,
        "the envelope schema and the commands with `--format json` have parted"
    );
}

#[test]
fn state_history_setup_failures_keep_the_single_json_envelope() {
    let d = Demo::new("history-setup2289");
    std::fs::remove_file(d.dir.join("pbps.yml")).unwrap();
    for command in ["show", "diff", "export"] {
        let out = d.run(&["state", command, "1", "--format", "json"]);
        assert_eq!(code(&out), 1, "{}{}", stdout(&out), stderr(&out));
        let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(report["command"], format!("state {command}"));
        assert_eq!(report["result"], "unanswerable");
        assert!(report.get("data").is_none());
    }
}
