//! The command line itself: which arguments are accepted, and how a refusal
//! is reported.

use std::process::Command;

use crate::demo::{
    BIN, Demo, FINDING, ONE_COLUMN, code, envelope_matches_schema, envelope_schema, plan_checksum,
    stderr, stdout, write_plan,
};
use crate::risky_plan;

#[test]
fn a_directory_without_a_project_file_is_reported_clearly() {
    let dir = std::env::temp_dir().join(format!("pbps-noproj-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let o = Command::new(BIN)
        .arg("--project")
        .arg(&dir)
        .arg("validate")
        .output()
        .unwrap();
    assert_eq!(code(&o), 1);
    assert!(stderr(&o).contains("pbps.yml"), "{}", stderr(&o));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn docs_names_the_formats_it_has() {
    let d = Demo::new("docs-bad-format");
    d.table(ONE_COLUMN);
    let o = d.run(&["docs", "--format", "pdf"]);
    assert_ne!(code(&o), 0);
    assert!(stderr(&o).contains("markdown"), "{}", stderr(&o));
}

// ---- Phase 3.5: staged apply (ADR-0003 decision 2) ----

/// Staged execution is a property of a plan that is going to be applied, and an
/// offline plan never is. Accepting the flag there would write "staged" into a
/// preview nobody can apply.
#[test]
fn staged_needs_a_target() {
    let d = Demo::new("staged-offline");
    d.table(ONE_COLUMN);
    let o = d.run(&["plan", "--staged"]);
    assert_eq!(code(&o), 1);
    assert!(stderr(&o).contains("--db or --env"), "{}", stderr(&o));
}

/// `--resume` continues a staged apply, so asking for it on a transactional one
/// is a mistake worth naming rather than quietly ignoring.
#[test]
fn resume_without_staged_is_refused() {
    let d = Demo::new("staged-resume");
    d.table(ONE_COLUMN);
    d.run(&["plan"]);
    let plain = write_plan(&d, "plain.json", "transactional");
    let o = d.run(&[
        "apply",
        "--db",
        "Server=127.0.0.1,1;Database=nowhere;User Id=u;Password=p",
        "--plan",
        plain.to_str().unwrap(),
        "--checksum",
        &plan_checksum(&plain),
        "--resume",
    ]);
    assert_ne!(code(&o), 0);
}

/// A rehearsal answers a preview's question; `plan --db` produces the artifact
/// the deployment gate approves. Combining them would invite a dev-verified
/// plan to be read as a target-verified one.
#[test]
fn dev_and_db_are_refused_together() {
    let d = Demo::new("dev-and-db");
    d.table(ONE_COLUMN);
    let o = d.run(&[
        "plan",
        "--db",
        "Server=127.0.0.1,1;Database=nowhere;User Id=u;Password=p",
        "--dev",
        "docker://mcr.microsoft.com/mssql/server:2022-latest",
    ]);
    assert_eq!(code(&o), 1);
    assert!(stderr(&o).contains("separately"), "{}", stderr(&o));
}

/// `--check` never connects, so pairing it with a target is a mistake worth
/// naming rather than quietly resolving one way or the other.
#[test]
fn plan_check_and_db_are_refused_together() {
    let d = Demo::new("checkdb");
    d.table(ONE_COLUMN);
    let o = d.run(&["plan", "--check", "--db", "Server=x;Database=y"]);
    assert_eq!(code(&o), 1);
    assert!(stderr(&o).contains("--check"), "{}", stderr(&o));
}

/// `--check` is the file check CI runs: it changes nothing and connects to
/// nothing. Refusing an explicit `--dev` is not enough — a `dev:` block in
/// pbps.yml would otherwise start a container behind the same command.
#[test]
fn check_mode_ignores_a_configured_dev_database() {
    let d = Demo::new("checkdev");
    std::fs::write(
        d.dir.join("pbps.yml"),
        "dialect: mssql\ndev:\n  url_env: PBPS_NO_SUCH_VARIABLE\n",
    )
    .unwrap();
    d.table(ONE_COLUMN);
    d.run(&["plan"]);
    d.commit();

    // The variable is deliberately unset: reaching `dev::spec` at all fails on
    // it, so a pass proves the dev database was never resolved.
    let o = d.run(&["plan", "--check"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    assert!(
        !stderr(&o).contains("PBPS_NO_SUCH_VARIABLE"),
        "{}",
        stderr(&o)
    );

    // The flag is still refused outright, because asking for one explicitly and
    // being silently ignored is worse than being told.
    let o = d.run(&["plan", "--check", "--dev", "docker://mssql"]);
    assert_eq!(code(&o), 1);
    assert!(stderr(&o).contains("--check"), "{}", stderr(&o));
}

/// The negative case the split exists for: a project that cannot be found is a
/// tool failure, not a finding, and the two must not share an exit code — a
/// drift-watch pipeline routes them to different people (SPEC §14.1).
#[test]
fn a_broken_declaration_and_a_missing_project_have_different_exit_codes() {
    let d = Demo::new("codes");
    d.table("table: no_schema_prefix\ncolumns:\n  a: {type: int}\n");
    assert_eq!(code(&d.run(&["validate"])), FINDING);

    let nowhere = std::env::temp_dir().join(format!("pbps-none-{}", std::process::id()));
    std::fs::create_dir_all(&nowhere).unwrap();
    let o = Command::new(BIN)
        .arg("--project")
        .arg(&nowhere)
        .arg("validate")
        .output()
        .unwrap();
    assert_eq!(code(&o), 1, "{}", stderr(&o));
    let _ = std::fs::remove_dir_all(&nowhere);
}

/// `--format text` was the spelling the connected commands took before `human`
/// became the one word across all of them; a pipeline already passing it must
/// not break to gain a synonym.
#[test]
fn text_is_still_accepted_as_a_name_for_human() {
    let d = Demo::new("alias");
    d.table(ONE_COLUMN);
    assert_eq!(code(&d.run(&["validate", "--format", "text"])), 0);
    assert_eq!(code(&d.run(&["validate", "--format", "human"])), 0);
}

// ---- Phase 3.1: editor schemas, completions, man pages ----

/// All three answer without a project. Requiring one would mean a user could
/// not install completions until after they had succeeded at the thing
/// completions are meant to help them do.
#[test]
fn the_integration_commands_need_no_project() {
    let nowhere = std::env::temp_dir().join(format!("pbps-noproj-{}", std::process::id()));
    std::fs::create_dir_all(&nowhere).unwrap();
    let run = |args: &[&str]| {
        Command::new(BIN)
            .arg("--project")
            .arg(&nowhere)
            .args(args)
            .output()
            .unwrap()
    };

    let o = run(&["schema"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(v["title"], "pbps declaration");

    let o = run(&["schema", "--kind", "config"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    assert!(stdout(&o).contains("dialect"), "{}", stdout(&o));

    for shell in ["bash", "zsh", "fish", "powershell"] {
        let o = run(&["completions", shell]);
        assert_eq!(code(&o), 0, "{shell}: {}", stderr(&o));
        assert!(stdout(&o).contains("pbps"), "{shell}");
    }

    let man = nowhere.join("man");
    let o = run(&["man", "--out", man.to_str().unwrap()]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    // One page per command: a single page documenting all of them is the page
    // nobody reads, and `man pbps-apply` is what an operator types.
    assert!(man.join("pbps.1").exists());
    assert!(man.join("pbps-apply.1").exists());
    assert!(man.join("pbps-doctor.1").exists());

    let _ = std::fs::remove_dir_all(&nowhere);
}

/// The schema exists to catch a typo before `validate` does, and that only
/// works if it refuses what the loader refuses.
#[test]
fn the_declaration_schema_describes_what_the_loader_accepts() {
    let d = Demo::new("schema");
    let o = d.run(&["schema"]);
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();

    let table = &v["$defs"]["TableDto"];
    assert_eq!(table["additionalProperties"], serde_json::json!(false));
    // `columns` has no default in the loader, so the schema must require it —
    // an editor that accepted a table with no columns would bless a file every
    // later command fails on.
    let required: Vec<&str> = table["required"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_str().unwrap())
        .collect();
    assert!(required.contains(&"table"), "{table}");
    assert!(required.contains(&"columns"), "{table}");
    // And the one-shot annotation must be describable, or an editor flags what
    // the format documents.
    assert!(table["properties"].get("renamed_from").is_some(), "{table}");
    assert!(table["properties"].get("strategy").is_some(), "{table}");
}

/// The schema's whole justification is that it accepts exactly what the loader
/// accepts. A module file names one kind; a file with none, or with two, is
/// refused by `convert_module`, so the schema has to refuse it too or an editor
/// blesses a declaration `validate` cannot load.
#[test]
fn the_module_schema_demands_exactly_one_kind() {
    let d = Demo::new("moduleschema");
    let v: serde_json::Value = serde_json::from_str(&stdout(&d.run(&["schema"]))).unwrap();
    let branches = v["$defs"]["ModuleDto"]["oneOf"].as_array().unwrap();

    assert_eq!(branches.len(), 4, "{v}");
    for kind in ["view", "procedure", "function"] {
        let branch = branches
            .iter()
            .find(|b| b["required"] == serde_json::json!([kind]))
            .unwrap_or_else(|| panic!("no branch for {kind}: {v}"));
        // The type is pinned as well as the presence: `required` is satisfied
        // by an explicit null, which YAML writes as often as not (`view:` with
        // nothing after it), and the loader reads that as absent.
        assert_eq!(branch["properties"][kind]["type"], "string", "{branch}");
        // `on:` names the table a trigger fires on, and the loader rejects it
        // on everything else. Left optional here, the published schema blessed
        // a view with one — a document `pbps validate` refuses.
        assert_eq!(branch["properties"]["on"]["type"], "null", "{branch}");
        // And the other three kind keys, or `oneOf` stops doing the work it was
        // chosen for: with only `on:` constrained, `trigger` + `on` + `view`
        // was disqualified from this branch and unconstrained in the trigger
        // one, so it matched exactly one branch and was blessed.
        for other in ["view", "procedure", "function", "trigger"] {
            if other == kind {
                continue;
            }
            assert_eq!(branch["properties"][other]["type"], "null", "{branch}");
        }
    }
    // And the trigger branch requires it, which the loader also does: a trigger
    // that does not say which table it is on is refused.
    let trigger = branches
        .iter()
        .find(|b| b["required"] == serde_json::json!(["trigger", "on"]))
        .unwrap_or_else(|| panic!("no trigger branch requiring `on`: {v}"));
    assert_eq!(
        trigger["properties"]["trigger"]["type"], "string",
        "{trigger}"
    );
    assert_eq!(trigger["properties"]["on"]["type"], "string", "{trigger}");
    for other in ["view", "procedure", "function"] {
        assert_eq!(trigger["properties"][other]["type"], "null", "{trigger}");
    }
}

// ---- Twenty-first review round ----

/// `db::target` refuses both flags for every other command; `explain`'s
/// project-free path bypassed that resolver and silently preferred `--db`
/// while still printing `--env` in the approval command. The reviewer would
/// validate one database and paste a command that applies to another.
#[test]
fn explain_refuses_a_db_and_an_env_together() {
    let d = Demo::new("explainbothtargets");
    let plan = risky_plan(&d);

    let o = d.run(&[
        "explain",
        "--plan",
        plan.to_str().unwrap(),
        "--db",
        "Server=x;Database=y",
        "--env",
        "prod",
    ]);
    assert_ne!(code(&o), 0, "{}", stdout(&o));
    assert!(
        stderr(&o).contains("pass one of them"),
        "the refusal must be the shared one, not a connection failure: {}",
        stderr(&o)
    );
    // And nothing was explained: an approval command naming the wrong target
    // is the specific harm here.
    assert!(
        !stdout(&o).contains("pbps apply"),
        "no approval command may be printed: {}",
        stdout(&o)
    );
}

/// `--check` is the read-only file check CI runs, and "read-only" has to hold
/// for the artifact flags too. With a current identity file the command fell
/// through to the unconditional `--out` / `--sql` writes, so a job that meant
/// to check wrote a plan and a script — and a later reviewer had an artifact no
/// deployment ever produced.
///
/// Refused rather than skipped: silently not writing leaves the previous run's
/// file on disk, and the job then reviews a stale one instead of none.
#[test]
fn check_mode_refuses_the_flags_that_would_write_a_file() {
    let d = Demo::new("checkwrites");
    d.table(ONE_COLUMN);
    // Planned and committed first, so the identity file is current: that is the
    // state in which the writes used to be reached.
    d.run(&["plan"]);
    d.commit();

    for flag in ["--out", "--sql"] {
        let path = d
            .dir
            .join(format!("artifact{}", flag.trim_start_matches('-')));
        let o = d.run(&["plan", "--check", flag, path.to_str().unwrap()]);
        assert_eq!(code(&o), 1, "{flag}: {}", stderr(&o));
        assert!(stderr(&o).contains("--check"), "{flag}: {}", stderr(&o));
        assert!(!path.exists(), "{flag} wrote {} anyway", path.display());
    }
}

/// `state list --limit 0` is refused, because an empty answer would be a lie.
///
/// `TOP (0)` returns no rows against a full ledger, and the command reads an
/// empty result as an empty ledger — so a zero limit would have it report "a
/// first apply has not finished" about an environment with years of history.
/// Offline: the refusal is `clap`'s, before anything connects, which is the
/// point — no database is needed to know that nobody means it.
#[test]
fn state_list_refuses_a_limit_of_zero() {
    let d = Demo::new("statelimit");
    d.table(ONE_COLUMN);

    let o = d.run(&[
        "state",
        "list",
        "--db",
        "Server=127.0.0.1,1",
        "--limit",
        "0",
    ]);
    assert_eq!(code(&o), 2, "clap refuses the value: {}", stderr(&o));
    assert!(
        stderr(&o).contains("--limit") && stderr(&o).contains('0'),
        "the message names the flag and the value: {}",
        stderr(&o)
    );
    // And the other end, for the same reason in the other direction: the count
    // reaches the server as a signed integer, and `as i32` turned four billion
    // into -1 — a query the server refuses, reported as a failure to read the
    // history rather than as the typo it is.
    let huge = d.run(&[
        "state",
        "list",
        "--db",
        "Server=127.0.0.1,1",
        "--limit",
        "4294967295",
    ]);
    assert_eq!(code(&huge), 2, "{}", stderr(&huge));
    assert!(
        stderr(&huge).contains("2147483647"),
        "the message names the boundary: {}",
        stderr(&huge)
    );

    // And one is accepted, so the refusal is the boundary and not the flag.
    let one = d.run(&[
        "state",
        "list",
        "--db",
        "Server=127.0.0.1,1",
        "--limit",
        "1",
    ]);
    assert_ne!(
        code(&one),
        2,
        "a limit of one is a question, not a usage error: {}",
        stderr(&one)
    );
}

#[test]
fn connected_plan_json_help_distinguishes_summary_from_saved_artifact() {
    let out = Command::new(BIN).args(["plan", "--help"]).output().unwrap();
    assert_eq!(code(&out), 0);
    let help = stdout(&out);
    assert!(
        help.contains("With --db/--env, JSON reports change counts"),
        "{help}"
    );
    assert!(help.contains("separate saved plan"), "{help}");
    assert!(help.contains("pbps explain --plan"), "{help}");
    assert!(!help.contains("Not accepted with --db/--env"), "{help}");
}

#[test]
fn test_input_refusals_use_the_published_envelope_without_runtime_acquisition() {
    let d = Demo::new("test1165-envelope");
    let out = d.run(&["test", "--format", "json"]);
    assert_eq!(code(&out), 2);
    let validator = jsonschema::validator_for(&envelope_schema()).unwrap();
    envelope_matches_schema(&validator, "test", &out);
    let value: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(value["data"]["run_id"].is_null());
    assert!(value["data"]["input"].is_null());
    assert!(value["data"]["unavailable"]["run_id"].is_string());
    assert!(value["data"].get("plan").is_none());
    let previous = serde_json::from_str(include_str!(
        "../fixtures/published-schemas/82/envelope.schema.json"
    ))
    .unwrap();
    assert!(
        !jsonschema::validator_for(&previous)
            .unwrap()
            .is_valid(&value),
        "the new command requires DEC-1734.1's new archive floor"
    );
}

#[cfg(not(target_os = "linux"))]
#[test]
fn test_cleanup_refuses_an_unsupported_ownership_platform_with_an_envelope() {
    let d = Demo::new("test1165-platform");
    let out = Command::new(BIN)
        .args(["test", "--cleanup", "--format", "json"])
        .env("XDG_STATE_HOME", &d.dir)
        .output()
        .unwrap();
    assert_eq!(code(&out), 1);
    let value: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(value["result"], "unanswerable");
    assert_eq!(value["data"]["cleanup_confirmed"], false);
}
