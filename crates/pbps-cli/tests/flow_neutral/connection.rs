//! Naming a database: connection settings, and what is refused or reported
//! before or without reaching one.

use std::process::Command;

use crate::demo::{BIN, Demo, FINDING, ONE_COLUMN, code, stderr, stdout};

/// An offline plan is a preview and the file has to say so in its own terms
/// (SPEC §7.3): `apply` decides by reading `origin`, not by noticing that
/// something is missing.
#[test]
fn plan_writes_a_preview_plan_as_json() {
    let d = Demo::new("out");
    d.table(ONE_COLUMN);
    d.run(&["plan"]);
    d.commit();

    d.table("table: dbo.t\ncolumns:\n  id: {type: bigint, nullable: false}\n  b: {type: int}\n");
    let out = d.dir.join("plan.json");
    let o = d.run(&["plan", "--out", out.to_str().unwrap()]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));

    let json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&out).unwrap()).unwrap();
    assert_eq!(json["changes"]["changes"][0]["op"], "add_column");
    assert_eq!(json["origin"], "preview");
    assert_eq!(json["dialect"], "mssql");
    // The identity mapping travels with the plan, so an apply needs nothing
    // else; and the baseline carries the fingerprint apply compares against.
    assert!(json["ids"]["tables"].is_object(), "{json}");
    assert_eq!(
        json["baseline"]["checksum"].as_str().unwrap().len(),
        64,
        "{json}"
    );
}

#[test]
fn pull_accepts_the_pristine_identity_file_created_by_init() {
    let dir = std::env::temp_dir().join(format!("pbps-init-pull-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let init = Command::new(BIN)
        .arg("--project")
        .arg(&dir)
        .args(["init", "--env", "source"])
        .output()
        .unwrap();
    assert_eq!(code(&init), 0, "{}", stderr(&init));

    let pull = Command::new(BIN)
        .arg("--project")
        .arg(&dir)
        .args([
            "pull",
            "--db",
            "Server=127.0.0.1,1;Database=nowhere;User Id=u;Password=p",
        ])
        .output()
        .unwrap();
    assert_eq!(code(&pull), 1);
    let err = stderr(&pull);
    assert!(!err.contains("already has declarations"), "{err}");
    assert!(err.contains("cannot reach"), "pull should connect: {err}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A project whose declarations directory is its own root, or a directory
/// above it, is refused by name (#739). That layout read `pbps.yml` itself as
/// a declaration and failed on its first key, a message that pointed nowhere
/// near the cause. Every command that loads the project refuses it the same
/// way, and moving the declarations into a subdirectory is the whole remedy.
#[test]
fn a_project_whose_schema_dir_holds_it_is_refused_by_name() {
    let d = Demo::new("rootschema739");
    d.table("table: dbo.t\ncolumns:\n  id: {type: int, nullable: false}\n");
    std::fs::write(d.dir.join("pbps.yml"), "dialect: mssql\nschema_dir: .\n").unwrap();
    for args in [&["validate"][..], &["plan"][..]] {
        let o = d.run(args);
        assert_ne!(code(&o), 0, "{args:?}: {}", stdout(&o));
        let err = stderr(&o);
        assert!(
            err.contains("`schema_dir`")
                && err.contains("the project root or a directory above it"),
            "{args:?}: {err}"
        );
        assert!(!err.contains("a declaration file starts with"), "{err}");
    }
    std::fs::write(d.dir.join("pbps.yml"), "dialect: mssql\n").unwrap();
    let o = d.run(&["validate"]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));

    // A committed revision is read from git's tree, where `a/..` can only be
    // the project root: the baseline refuses it by the same rule, rather than
    // listing the whole tree as declarations (review on #1548).
    std::fs::write(
        d.dir.join("pbps.yml"),
        "dialect: mssql\nschema_dir: \"a/..\"\n",
    )
    .unwrap();
    d.commit();
    std::fs::write(d.dir.join("pbps.yml"), "dialect: mssql\n").unwrap();
    let o = d.run(&["plan"]);
    assert_ne!(code(&o), 0, "{}", stdout(&o));
    let err = stderr(&o);
    assert!(
        err.contains("`schema_dir`") && err.contains("the project root or a directory above it"),
        "{err}"
    );
}

/// The historical half of the rule above, for a project below the repository
/// root. A committed `schema_dir: schema/../..` there composes to the
/// repository root, which is not the project root but holds it, so it is
/// refused by name too rather than reaching `git ls-tree` as an empty
/// pathspec, which git rejects (review on #1548). The spelling has a name in
/// it on purpose: `Config::parse` refuses a bare `..` itself, and would answer
/// before the baseline's own check is reached.
#[test]
fn a_historical_schema_dir_above_a_nested_project_is_refused_by_name() {
    let d = Demo::new("aboveschema739");
    let nested = d.dir.join("db");
    std::fs::create_dir_all(nested.join("schema")).unwrap();
    std::fs::write(
        nested.join("schema/dbo.t.yml"),
        "table: dbo.t\ncolumns:\n  id: {type: int, nullable: false}\n",
    )
    .unwrap();
    std::fs::write(
        nested.join("pbps.yml"),
        "dialect: mssql\nschema_dir: \"schema/../..\"\n",
    )
    .unwrap();
    d.commit();
    std::fs::write(nested.join("pbps.yml"), "dialect: mssql\n").unwrap();
    let o = Command::new(BIN)
        .arg("--project")
        .arg(&nested)
        .arg("plan")
        .output()
        .unwrap();
    assert_ne!(code(&o), 0, "{}", stdout(&o));
    let err = stderr(&o);
    assert!(
        err.contains("`schema_dir`") && err.contains("the project root or a directory above it"),
        "{err}"
    );
    assert!(!err.contains("pathspec"), "{err}");
}

/// An ids file that names only roles is identity state too: a role-only
/// project whose declaration directory is empty (a role file deleted by
/// mistake, say) must not have its `r_` mapping replaced by an unforced pull.
#[test]
fn pull_refuses_to_overwrite_role_identities() {
    let d = Demo::new("pull-refuse-roles");
    let mut ids = pbps_model::IdsFile::default();
    ids.roles
        .insert("r_aaaaaa".parse().unwrap(), "app_reader".into());
    crate::idtree::write(&d.dir, &ids);
    let o = d.run(&[
        "pull",
        "--db",
        "Server=nowhere.invalid,1433;Database=x;User Id=u;Password=p",
    ]);
    assert_eq!(code(&o), 1, "{}{}", stdout(&o), stderr(&o));
    let err = stderr(&o);
    assert!(err.contains("already has declarations"), "{err}");
    assert!(!err.contains("nowhere.invalid"), "{err}");
}

/// The air-gap promise of §9.1: with no dev database configured, `plan` does
/// exactly what it always did and says nothing about one.
#[test]
fn a_plan_without_a_dev_database_never_mentions_one() {
    let d = Demo::new("dev-absent");
    d.table(ONE_COLUMN);
    let o = d.run(&["plan"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    assert!(!stdout(&o).contains("rehearsal"), "{}", stdout(&o));
}

/// `dev.url_env` names the variable, never the string. An unset one has to say
/// which variable and offer the flag, or a developer is left guessing.
#[test]
fn an_unset_dev_variable_names_itself() {
    let d = Demo::new("dev-env");
    std::fs::write(
        d.dir.join("pbps.yml"),
        "dialect: mssql\ndev:\n  url_env: PBPS_DEV_CONN_ABSENT\n",
    )
    .unwrap();
    d.table(ONE_COLUMN);
    let o = d.run(&["plan"]);
    assert_eq!(code(&o), 1);
    assert!(
        stderr(&o).contains("PBPS_DEV_CONN_ABSENT"),
        "{}",
        stderr(&o)
    );
}

/// A project with no environments must explain how to add one rather than
/// print an empty table.
#[test]
fn status_without_environments_says_how_to_configure_them() {
    let d = Demo::new("noenv");
    d.table(ONE_COLUMN);
    let o = d.run(&["status"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let out = String::from_utf8_lossy(&o.stdout);
    assert!(out.contains("url_env"), "{out}");
}

/// The point of the command: everything wrong with the project in one run,
/// rather than one thing per command over two days.
#[test]
fn doctor_reports_the_project_and_never_writes() {
    let d = Demo::new("doctor");
    d.table(ONE_COLUMN);
    d.commit();

    let o = d.run(&["doctor"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let out = stdout(&o);
    assert!(out.contains("pbps.yml"), "{out}");
    assert!(out.contains("1 table(s)"), "{out}");
    assert!(
        out.contains("no environments are configured"),
        "an unconfigured estate must be said out loud: {out}"
    );
    // Nothing this command does may create the identity file: it is the command
    // someone runs when they are not yet sure what they are pointed at.
    assert!(!d.ids_dir().exists(), "doctor must not write");
}

/// `doctor` runs `validate` rather than a second copy of it, so a broken
/// declaration has to reach the report with the same id `validate` gives it.
#[test]
fn doctor_reports_the_same_finding_validate_would() {
    let d = Demo::new("doctorvalidate");
    d.table("table: dbo.t\ncolumns:\n  id: {type: jsonb}\n");

    let doctored: serde_json::Value =
        serde_json::from_str(&stdout(&d.run(&["doctor", "--format", "json"]))).unwrap();
    let validated: serde_json::Value =
        serde_json::from_str(&stdout(&d.run(&["validate", "--format", "json"]))).unwrap();

    assert_eq!(doctored["findings"][0]["id"], "dialect.rejected");
    assert_eq!(
        doctored["findings"][0]["message"], validated["findings"][0]["message"],
        "the two must not be able to disagree"
    );
    assert_eq!(code(&d.run(&["doctor"])), FINDING);
}

/// An environment naming a variable nobody exported is the single most common
/// first-run failure, and it must not take the rest of the report down with it.
#[test]
fn doctor_names_an_unset_connection_variable_without_echoing_anything() {
    let d = Demo::new("doctorenv");
    d.table(ONE_COLUMN);
    std::fs::write(
        d.dir.join("pbps.yml"),
        "dialect: mssql\nenvironments:\n  prod:\n    url_env: PBPS_DOCTOR_UNSET\n",
    )
    .unwrap();

    let o = d.run(&["doctor"]);
    // Exit 1, not 2: `doctor` could not look at this environment, so it did not
    // answer its own question about it (SPEC 9.8, and see `doctor::outcome`).
    assert_eq!(code(&o), 1, "{}", stderr(&o));
    let out = stdout(&o);
    assert!(out.contains("PBPS_DOCTOR_UNSET"), "{out}");
    assert!(out.contains("unconfigured"), "{out}");
    // The project half of the report still ran.
    assert!(out.contains("1 table(s)"), "{out}");
}

/// The negative case for the split: a checkout with no commits and no checkout
/// at all have different remedies, and one message for both sends the user to
/// the wrong one.
#[test]
fn doctor_tells_an_empty_checkout_from_no_checkout() {
    let d = Demo::new("doctorgit");
    d.table(ONE_COLUMN);

    let out = stdout(&d.run(&["doctor"]));
    assert!(out.contains("no commits yet"), "{out}");
    assert!(out.contains("git add -A && git commit"), "{out}");
    assert!(!out.contains("not inside a git checkout"), "{out}");

    d.commit();
    let out = stdout(&d.run(&["doctor"]));
    assert!(!out.contains("no commits yet"), "{out}");
}

/// A project with no environments is the shape a consumer meets first, and it
/// must not be the one that arrives as a parse error (SPEC 9.8).
#[test]
fn status_json_stays_json_when_there_are_no_environments() {
    let d = Demo::new("statusempty");
    d.table(ONE_COLUMN);

    let o = d.run(&["status", "--format", "json"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(v["command"], "status");
    assert_eq!(v["data"].as_array().unwrap().len(), 0);
    assert_eq!(v["findings"][0]["id"], "project.no-environments");
    // Still `ok`: status is a report, not a gate, and it always exits 0.
    assert_eq!(v["result"], "ok");
}

// ---- Third review round ----

/// `doctor` asks "is this environment ready", and for an unreachable target it
/// did not answer that question — it could not look. That is exit 1, not 2, or
/// a pipeline routes a firewall to the author of the schema change (SPEC 9.8).
#[test]
fn doctor_exits_one_when_it_could_not_look_and_two_when_it_looked() {
    let d = Demo::new("doctorexit");
    // Could not look: the variable naming the connection string is not set.
    d.table(ONE_COLUMN);
    std::fs::write(
        d.dir.join("pbps.yml"),
        "dialect: mssql\nenvironments:\n  prod:\n    url_env: PBPS_DOCTOR_EXIT_UNSET\n",
    )
    .unwrap();
    let o = d.run(&["doctor"]);
    assert_eq!(code(&o), 1, "{}", stderr(&o));
    // The finding is still in the report; only the exit code differs.
    assert!(stdout(&o).contains("unconfigured"), "{}", stdout(&o));

    // Looked, and found something: a declaration the dialect rejects, with no
    // environments to be unreachable.
    std::fs::write(d.dir.join("pbps.yml"), "dialect: mssql\n").unwrap();
    d.table("table: dbo.t\ncolumns:\n  id: {type: jsonb}\n");
    assert_eq!(code(&d.run(&["doctor"])), FINDING);
}

/// `baseline`, `apply` and `unlock` each require exactly one of --db / --env, so
/// a per-environment remedy without one is a command that fails when pasted —
/// and these are aimed at whoever is meeting the environment for the first time.
#[test]
fn every_per_environment_remedy_names_its_environment() {
    let d = Demo::new("remedyenv");
    d.table(ONE_COLUMN);
    std::fs::write(
        d.dir.join("pbps.yml"),
        "dialect: mssql\nenvironments:\n  prod:\n    url_env: PBPS_REMEDY_UNSET\n",
    )
    .unwrap();

    let v: serde_json::Value =
        serde_json::from_str(&stdout(&d.run(&["doctor", "--format", "json"]))).unwrap();
    for f in v["findings"].as_array().unwrap() {
        let Some(remedy) = f["remedy"].as_str() else {
            continue;
        };
        if !remedy.starts_with("pbps ") && !remedy.contains(": pbps ") {
            continue;
        }
        // Every pbps command named in a per-environment remedy needs a target.
        if ["baseline", "apply", "unlock"]
            .iter()
            .any(|c| remedy.contains(&format!("pbps {c}")))
        {
            assert!(remedy.contains("--env "), "{remedy}");
        }
    }
}

/// An unset `url_env` variable is the commonest first-run problem, and `doctor`
/// has a diagnosis for it. Failing at `target.resolve` instead made the
/// single-environment path — the one a person onboarding actually types — the
/// one that answered worst.
#[test]
fn doctor_env_diagnoses_an_unset_variable_rather_than_failing_at_resolution() {
    let d = Demo::new("doctorenvunset");
    d.table(ONE_COLUMN);
    std::fs::write(
        d.dir.join("pbps.yml"),
        "dialect: mssql\nenvironments:\n  prod:\n    url_env: PBPS_DOCTOR_ENV_UNSET\n",
    )
    .unwrap();

    let o = d.run(&["doctor", "--env", "prod", "--format", "json"]);
    assert_eq!(code(&o), 1, "{}", stderr(&o));
    let v: serde_json::Value = serde_json::from_str(&stdout(&o))
        .unwrap_or_else(|e| panic!("stdout was not JSON ({e}): {}", stdout(&o)));
    assert_eq!(v["result"], "unanswerable");
    assert_eq!(v["data"]["environments"][0]["environment"], "prod");
    assert_eq!(v["data"]["environments"][0]["state"], "unconfigured");
    assert!(
        v["findings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["id"] == "environment.unconfigured"
                && f["message"]
                    .as_str()
                    .unwrap()
                    .contains("PBPS_DOCTOR_ENV_UNSET")),
        "{v}"
    );
    // The project half of the report still ran.
    assert_eq!(v["data"]["tables"], 1, "{v}");
}

// ---- Eleventh review round ----

/// Environment names are YAML map keys, so `US West` is a valid one — and
/// interpolated verbatim into a copy-pastable remedy it becomes two arguments.
#[test]
fn a_remedy_quotes_an_environment_name_a_shell_would_split() {
    let d = Demo::new("remedyquote");
    d.table(ONE_COLUMN);
    std::fs::write(
        d.dir.join("pbps.yml"),
        "dialect: mssql\nenvironments:\n  \"US West\":\n    url_env: PBPS_REMEDY_QUOTE_UNSET\n",
    )
    .unwrap();

    let v: serde_json::Value =
        serde_json::from_str(&stdout(&d.run(&["doctor", "--format", "json"]))).unwrap();
    for f in v["findings"].as_array().unwrap() {
        let Some(remedy) = f["remedy"].as_str() else {
            continue;
        };
        if !remedy.contains("--env ") {
            continue;
        }
        assert!(
            remedy.contains("--env \"US West\""),
            "an environment name a shell would split must be quoted: {remedy}"
        );
    }
}

/// The last two pre-existing instances of "an absence read as good news",
/// closed after the review stopped rather than left as a follow-up.
///
/// `pull`'s guard is the only thing between an unforced pull and the user's
/// declarations, and it read three different "I do not know" answers as
/// "there is nothing here": a failed listing, and a declarations path that
/// exists but is not a directory.
///
/// Only the second is reachable from a test — a listing that fails on a real
/// directory needs permissions this suite cannot rely on, since it may run as
/// root. That one is fixed by inspection and carries no test; saying so is
/// better than a test that passes down the path that already worked.
#[test]
fn pull_refuses_when_it_cannot_tell_whether_declarations_exist() {
    let d = Demo::new("pullunlistable");
    // A file where the declarations directory should be.
    std::fs::remove_dir_all(d.dir.join("schema")).unwrap();
    std::fs::write(d.dir.join("schema"), "not a directory\n").unwrap();

    // The guard runs before anything connects, so the unreachable server in the
    // connection string is never contacted — and must not be what fails.
    let o = d.run(&["pull", "--db", "Server=x;Database=y"]);
    assert_ne!(code(&o), 0, "{}", stdout(&o));
    assert!(
        stderr(&o).contains("is not a directory"),
        "the refusal must name the real problem, not a connection failure: {}",
        stderr(&o)
    );
    // And it must not have begun overwriting anything.
    assert!(
        d.dir.join("schema").is_file(),
        "pull must not have touched the declarations path"
    );
}

// ---- Twenty-sixth review round ----

/// The config schema's justification is the declaration schema's: it accepts
/// exactly what the tool accepts. `dev::spec` requires exactly one backend and
/// refuses both `dev: {}` and a block naming two, so a schema that left the
/// derive's shape alone blessed a pbps.yml no `plan` can run.
#[test]
fn the_config_schema_demands_exactly_one_dev_backend() {
    let d = Demo::new("devschema");
    let v: serde_json::Value =
        serde_json::from_str(&stdout(&d.run(&["schema", "--kind", "config"]))).unwrap();
    let branches = v["$defs"]["Dev"]["oneOf"].as_array().unwrap();

    assert_eq!(branches.len(), 3, "{v}");
    let sources = ["docker", "url_env", "resolver"];
    for key in sources {
        let branch = branches
            .iter()
            .find(|b| b["required"] == serde_json::json!([key]))
            .unwrap_or_else(|| panic!("no branch for {key}: {v}"));
        // The type is pinned as well as the presence: `required` is satisfied
        // by an explicit null, which YAML writes as `docker:` with nothing
        // after it, and serde reads that as absent.
        assert_eq!(branch["properties"][key]["type"], "string", "{branch}");
        // And the other key is constrained, not merely unrequired: `required`
        // alone accepts a block naming both, which `dev::spec` refuses. Pinned
        // to null rather than `false` for the reason the module branches are:
        // `url_env:` written empty is absent to serde, so the block resolves.
        for other in sources.into_iter().filter(|other| *other != key) {
            assert_eq!(branch["properties"][other]["type"], "null", "{branch}");
        }
    }
}

/// The other half of that property, from the tool's side: the two shapes the
/// schema now refuses are the two the CLI refuses. Asserted against a real
/// `plan`, because a schema pinned only to itself would keep agreeing with a
/// loader that had changed underneath it.
#[test]
fn a_dev_block_naming_neither_or_both_backends_is_refused() {
    for (name, block) in [
        ("devneither", "dev: {}\n"),
        ("devboth", "dev:\n  docker: img\n  url_env: PBPS_DEV_URL\n"),
    ] {
        let d = Demo::new(name);
        std::fs::write(d.dir.join("pbps.yml"), format!("dialect: mssql\n{block}")).unwrap();
        d.table(ONE_COLUMN);

        let o = d.run(&["plan", "--format", "json"]);
        assert_eq!(code(&o), 1, "{name}: {}", stderr(&o));
        let v: serde_json::Value = serde_json::from_str(&stdout(&o))
            .unwrap_or_else(|e| panic!("{name}: stdout was not JSON ({e}): {}", stdout(&o)));
        assert_eq!(v["findings"][0]["id"], "rehearsal.unavailable", "{v}");
    }
}
