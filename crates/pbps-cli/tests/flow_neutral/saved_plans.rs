//! Saved plans: `explain`, the checksum, and what is refused before a
//! connection.

use std::path::PathBuf;
use std::process::{Command, Output};

use crate::demo::{BIN, Demo, ONE_COLUMN, code, plan_checksum, stderr, stdout, write_plan};
use crate::risky_plan;

// ---- Saved-plan dialect and optional environment agreement ----

fn explain_dialect_plan(d: &Demo, dialect: &str) -> PathBuf {
    let path = write_plan(d, "dialect.json", "transactional");
    let mut plan: pbps_model::SavedPlan =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    plan.dialect = dialect.to_owned();
    std::fs::write(&path, serde_json::to_vec_pretty(&plan).unwrap()).unwrap();
    path
}

/// Count real TCP arrivals, then close each socket so a wrong connection does
/// not hang waiting for a database handshake. Matching targets below prove the
/// listener can observe both drivers; a diagnostic string alone cannot do so.
fn explain_connection_attempts(run: impl FnOnce(u16) -> Output) -> (Output, usize) {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    listener.set_nonblocking(true).unwrap();
    let (stop, stopped) = std::sync::mpsc::channel::<()>();
    let server = std::thread::spawn(move || {
        let mut attempts = 0;
        loop {
            match listener.accept() {
                Ok((socket, _)) => {
                    attempts += 1;
                    drop(socket);
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    // Drain arrivals before checking stop: a client can close
                    // quickly enough to finish before this thread is scheduled.
                    if !matches!(
                        stopped.try_recv(),
                        Err(std::sync::mpsc::TryRecvError::Empty)
                    ) {
                        return attempts;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
                Err(e) => panic!("connection witness failed: {e}"),
            }
        }
    });
    let output = run(port);
    drop(stop);
    (output, server.join().unwrap())
}

fn explain_dialect_connection(dialect: &str, port: u16) -> String {
    match dialect {
        "mssql" => format!(
            "Server=127.0.0.1,{port};Database=explain;User Id=u;Password=explain-secret;TrustServerCertificate=true"
        ),
        "postgres" => format!(
            "host=127.0.0.1 port={port} dbname=explain user=u password=explain-secret sslmode=disable connect_timeout=2"
        ),
        _ => panic!("the network controls exercise the two supported drivers"),
    }
}

#[test]
fn explain_dialects_refuse_mismatched_environments_without_connecting() {
    // Network-server dialect pairs (`explain_dialect_connection` opens a TCP listener;
    // SQLite cross-engine refusals are covered in `tests/flow_sqlite.rs`).
    for (plan_dialect, environment_dialect) in [("mssql", "postgres"), ("postgres", "mssql")] {
        let d = Demo::new(&format!("explain-dialects-mismatch-{plan_dialect}"));
        let plan = explain_dialect_plan(&d, plan_dialect);
        for format in ["text", "json"] {
            let (out, attempts) = explain_connection_attempts(|port| {
                let connection = explain_dialect_connection(environment_dialect, port);
                std::fs::write(
                    d.dir.join("pbps.yml"),
                    format!("dialect: {environment_dialect}\nenvironments:\n  wrong_engine:\n    url_env: PBPS_EXPLAIN_DIALECT_TARGET\n"),
                )
                .unwrap();
                Command::new(BIN)
                    .arg("--project")
                    .arg(&d.dir)
                    .env("PBPS_EXPLAIN_DIALECT_TARGET", &connection)
                    .args([
                        "explain",
                        "--plan",
                        plan.to_str().unwrap(),
                        "--env",
                        "wrong_engine",
                        "--format",
                        format,
                    ])
                    .output()
                    .unwrap()
            });
            let text = stdout(&out);
            assert_eq!(code(&out), 0, "{text}{}", stderr(&out));
            assert_eq!(
                attempts, 0,
                "a mismatched environment was contacted: {text}"
            );
            assert!(text.contains("dialect mismatch"), "{text}");
            assert!(text.contains("was not queried"), "{text}");
            assert!(
                text.contains("Mssql") && text.contains("Postgres"),
                "{text}"
            );
            assert!(!text.contains("explain-secret"), "{text}");
            assert!(stderr(&out).is_empty(), "{}", stderr(&out));
            let approval = if format == "json" {
                let report: serde_json::Value = serde_json::from_str(&text).unwrap();
                assert_eq!(report["command"], "explain", "{report}");
                assert_eq!(report["data"]["dialect"], plan_dialect, "{report}");
                assert_eq!(report["data"]["applyable"], true, "{report}");
                assert_eq!(report["data"]["checksum"], plan_checksum(&plan), "{report}");
                assert_eq!(
                    report["data"]["target"]["environment"], "wrong_engine",
                    "{report}"
                );
                assert_eq!(
                    report["data"]["target"]["state"], "unconfigured",
                    "{report}"
                );
                assert!(
                    report["findings"].as_array().unwrap().iter().any(|f| {
                        f["id"] == "target.not-ready"
                            && f["message"].as_str().unwrap().contains("dialect mismatch")
                    }),
                    "{report}"
                );
                report["data"]["approve_with"].as_str().unwrap().to_owned()
            } else {
                assert!(
                    text.contains(&format!("dialect     {plan_dialect}")),
                    "{text}"
                );
                assert!(
                    text.contains("What it changes") && text.contains(&plan_checksum(&plan)),
                    "{text}"
                );
                text.lines()
                    .find(|l| l.trim_start().starts_with("pbps apply"))
                    .unwrap()
                    .to_owned()
            };
            assert!(approval.contains("--env \"<environment>\""), "{approval}");
            assert!(!approval.contains("wrong_engine"), "{approval}");
        }
    }
}

/// #562: the same mismatch with the environment's secret unset. The project
/// still names the environment's engine, so the explanation reports the
/// mismatch and keeps the environment out of the approval command, rather
/// than calling it merely unconfigured and offering `--env wrong_engine`.
/// Controls: a matching engine with the secret unset, an unknown environment
/// and no project at all keep their file-only behavior.
#[test]
fn explain_dialects_refuse_a_mismatched_environment_whose_secret_is_unset() {
    let explain = |d: &Demo, plan: &std::path::Path, env: &str, format: &str| {
        Command::new(BIN)
            .arg("--project")
            .arg(&d.dir)
            .env_remove("PBPS_EXPLAIN_UNSET_TARGET")
            .args([
                "explain",
                "--plan",
                plan.to_str().unwrap(),
                "--env",
                env,
                "--format",
                format,
            ])
            .output()
            .unwrap()
    };
    let approval = |out: &Output, format: &str| -> String {
        let text = stdout(out);
        if format == "json" {
            let report: serde_json::Value = serde_json::from_str(&text).unwrap();
            report["data"]["approve_with"].as_str().unwrap().to_owned()
        } else {
            text.lines()
                .find(|l| l.trim_start().starts_with("pbps apply"))
                .unwrap()
                .to_owned()
        }
    };
    // Network-server dialect pairs; SQLite cross-engine cases are in `tests/flow_sqlite.rs`.
    for (plan_dialect, other) in [("mssql", "postgres"), ("postgres", "mssql")] {
        let d = Demo::new(&format!("explain-unset-{plan_dialect}"));
        let plan = explain_dialect_plan(&d, plan_dialect);
        for (project_dialect, mismatched) in [(other, true), (plan_dialect, false)] {
            std::fs::write(
                d.dir.join("pbps.yml"),
                format!(
                    "dialect: {project_dialect}\nenvironments:\n  target:\n    url_env: PBPS_EXPLAIN_UNSET_TARGET\n"
                ),
            )
            .unwrap();
            for format in ["text", "json"] {
                let out = explain(&d, &plan, "target", format);
                let text = stdout(&out);
                assert_eq!(code(&out), 0, "{text}{}", stderr(&out));
                let approve = approval(&out, format);
                if mismatched {
                    assert!(text.contains("dialect mismatch"), "{text}");
                    assert!(text.contains("was not queried"), "{text}");
                    assert!(approve.contains("--env \"<environment>\""), "{approve}");
                    assert!(!approve.contains("--env target "), "{approve}");
                } else {
                    // The matching engine keeps its current shape: unconfigured,
                    // and still the environment to approve against.
                    assert!(!text.contains("dialect mismatch"), "{text}");
                    assert!(text.contains("PBPS_EXPLAIN_UNSET_TARGET"), "{text}");
                    assert!(approve.contains("--env target "), "{approve}");
                }
            }
        }
        // An environment the project does not configure knows no engine.
        for format in ["text", "json"] {
            let out = explain(&d, &plan, "nosuch", format);
            assert!(
                !stdout(&out).contains("dialect mismatch"),
                "{}",
                stdout(&out)
            );
        }
        // And neither does a directory with no project.
        std::fs::remove_file(d.dir.join("pbps.yml")).unwrap();
        for format in ["text", "json"] {
            let out = explain(&d, &plan, "target", format);
            assert!(
                !stdout(&out).contains("dialect mismatch"),
                "{}",
                stdout(&out)
            );
        }
    }
}

#[test]
fn explain_dialects_keep_matching_and_bare_targets_connectable() {
    // Network-server dialects only (`explain_dialect_connection` speaks TCP).
    for dialect in ["mssql", "postgres"] {
        let d = Demo::new(&format!("explain-dialects-connect-{dialect}"));
        let plan = explain_dialect_plan(&d, dialect);
        for bare in [false, true] {
            for format in ["text", "json"] {
                let (out, attempts) = explain_connection_attempts(|port| {
                    let connection = explain_dialect_connection(dialect, port);
                    // A bare --db must use the plan even beside a project that
                    // names the other engine. --env must use a matching one.
                    let project_dialect = if bare {
                        if dialect == "mssql" {
                            "postgres"
                        } else {
                            "mssql"
                        }
                    } else {
                        dialect
                    };
                    std::fs::write(
                        d.dir.join("pbps.yml"),
                        format!("dialect: {project_dialect}\nenvironments:\n  matching_engine:\n    url_env: PBPS_EXPLAIN_DIALECT_TARGET\n"),
                    ).unwrap();
                    let (flag, target) = if bare {
                        ("--db", connection.as_str())
                    } else {
                        ("--env", "matching_engine")
                    };
                    Command::new(BIN)
                        .arg("--project")
                        .arg(&d.dir)
                        .env("PBPS_EXPLAIN_DIALECT_TARGET", &connection)
                        .args([
                            "explain",
                            "--plan",
                            plan.to_str().unwrap(),
                            flag,
                            target,
                            "--format",
                            format,
                        ])
                        .output()
                        .unwrap()
                });
                let text = stdout(&out);
                assert_eq!(code(&out), 0, "{text}{}", stderr(&out));
                assert!(
                    attempts > 0,
                    "the matching driver never reached the witness: {text}"
                );
                assert!(text.contains("unreachable"), "{text}");
                assert!(!text.contains("dialect mismatch"), "{text}");
                assert!(!text.contains("explain-secret"), "{text}");
                let approval = if format == "json" {
                    let report: serde_json::Value = serde_json::from_str(&text).unwrap();
                    assert_eq!(report["data"]["dialect"], dialect, "{report}");
                    assert_eq!(report["data"]["target"]["state"], "unreachable", "{report}");
                    report["data"]["approve_with"].as_str().unwrap().to_owned()
                } else {
                    text.lines()
                        .find(|l| l.trim_start().starts_with("pbps apply"))
                        .unwrap()
                        .to_owned()
                };
                let expected = if bare {
                    "--env \"<environment>\""
                } else {
                    "--env matching_engine"
                };
                assert!(approval.contains(expected), "{approval}");
            }
        }
    }
}

#[test]
fn explain_dialects_accept_every_configured_name_and_reject_unknown_plans() {
    let d = Demo::new("explain-dialects-names");
    std::fs::remove_file(d.dir.join("pbps.yml")).unwrap();
    // Enumerate the configuration's actual names instead of maintaining a
    // second support list that could miss a future configured dialect (#310).
    let schema = serde_json::to_value(schemars::schema_for!(pbps_config::DialectName)).unwrap();
    let names = schema["enum"].as_array().unwrap();
    assert!(!names.is_empty());
    for name in names {
        let dialect = name.as_str().unwrap();
        let plan = explain_dialect_plan(&d, dialect);
        for format in ["text", "json"] {
            let out = d.run(&[
                "explain",
                "--plan",
                plan.to_str().unwrap(),
                "--format",
                format,
            ]);
            let text = stdout(&out);
            assert_eq!(code(&out), 0, "{dialect}: {text}{}", stderr(&out));
            assert!(stderr(&out).is_empty());
            if format == "json" {
                let report: serde_json::Value = serde_json::from_str(&text).unwrap();
                assert_eq!(report["data"]["dialect"], dialect, "{report}");
                assert_eq!(report["data"]["checksum"], plan_checksum(&plan), "{report}");
                assert!(report["data"].get("target").is_none(), "{report}");
            } else {
                assert!(text.contains(&format!("dialect     {dialect}")), "{text}");
                assert!(text.contains("Not checked"), "{text}");
            }
        }
    }
    for dialect in ["unknown-engine", "MSSQL", "postgres ", ""] {
        let plan = explain_dialect_plan(&d, dialect);
        for format in ["text", "json"] {
            let out = d.run(&[
                "explain",
                "--plan",
                plan.to_str().unwrap(),
                "--format",
                format,
            ]);
            assert_eq!(code(&out), 1, "{}{}", stdout(&out), stderr(&out));
            let expected =
                format!("this plan was computed for `{dialect}`, which this build cannot explain");
            if format == "json" {
                let report: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
                assert_eq!(report["result"], "unanswerable", "{report}");
                assert_eq!(
                    report["findings"][0]["id"], "plan.unsupported-dialect",
                    "{report}"
                );
                assert_eq!(report["findings"][0]["message"], expected, "{report}");
                assert!(report["data"].is_null(), "{report}");
            } else {
                assert!(stderr(&out).contains(&expected), "{}", stderr(&out));
                assert!(stdout(&out).is_empty(), "{}", stdout(&out));
            }
        }
    }
}

/// The checksum shown to the reviewer is an input to apply, not merely an
/// audit value written afterwards. A different artifact must be rejected
/// before the target is contacted even when both files deserialize cleanly.
#[test]
fn apply_refuses_an_artifact_that_does_not_match_the_approved_checksum() {
    let d = Demo::new("apply-pin");
    d.table(ONE_COLUMN);
    let plan = write_plan(&d, "plan.json", "transactional");
    let actual = plan_checksum(&plan);
    let approved = if actual.starts_with('0') {
        "1".repeat(64)
    } else {
        "0".repeat(64)
    };

    let o = d.run(&[
        "apply",
        "--db",
        "Server=127.0.0.1,1;Database=nowhere;User Id=u;Password=p",
        "--plan",
        plan.to_str().unwrap(),
        "--checksum",
        &approved,
    ]);
    assert_eq!(code(&o), 1, "{}", stderr(&o));
    let err = stderr(&o);
    assert!(err.contains("approved checksum"), "{err}");
    assert!(err.contains("plan checksum now"), "{err}");
    assert!(
        !err.contains("connect"),
        "the target must not be contacted: {err}"
    );
}

/// `risks` is reviewer-facing redundant data. Recompute it from the typed
/// change so changing both the artifact and the command-line checksum cannot
/// turn a DROP into an ungated operation.
#[test]
fn apply_refuses_a_plan_whose_risks_were_removed() {
    let d = Demo::new("apply-risks");
    d.table(ONE_COLUMN);
    let plan_path = d.dir.join("riskless-drop.json");
    let plan = pbps_model::SavedPlan::new(
        pbps_model::PlanOrigin::Database,
        "mssql",
        "2026-09-04T00:00:00Z",
        pbps_model::PlanBaseline {
            time_zone: None,
            description: "test as queried".into(),
            checksum: "0".repeat(64),
            database_collation: None,
        },
        pbps_model::ChangeSet {
            changes: vec![pbps_model::PlannedChange {
                drop_guard: None,
                change: pbps_model::Change::Table(pbps_model::TableChange::DropTable {
                    uid: "t_aaaaaa".parse().unwrap(),
                    name: "dbo.t".parse().unwrap(),
                    detach_from: None,
                }),
                risks: Default::default(),
                strategy: Default::default(),
                findings: Default::default(),
                provenance: None,
                remarks: Vec::new(),
            }],
        },
        pbps_model::IdsFile::default(),
    );
    std::fs::write(&plan_path, serde_json::to_string_pretty(&plan).unwrap()).unwrap();
    let checksum = plan.wire_fingerprint();

    let o = d.run(&[
        "apply",
        "--db",
        "Server=127.0.0.1,1;Database=nowhere;User Id=u;Password=p",
        "--plan",
        plan_path.to_str().unwrap(),
        "--checksum",
        &checksum,
    ]);
    assert_eq!(code(&o), 1, "{}", stderr(&o));
    let err = stderr(&o);
    assert!(err.contains("inconsistent risks"), "{err}");
    assert!(err.contains("destructive"), "{err}");
    assert!(
        !err.contains("connect"),
        "the target must not be contacted: {err}"
    );
}

/// `on_apply_attempt` is the append-only audit fan-out of SPEC 8.1, so it has
/// to see the attempts that were *refused* as well as the ones that ran: a
/// stale `--checksum` is exactly the event an audit sink exists to record.
/// Once the file has been read as a plan there is an artifact to report on,
/// and every refusal after that point is an attempt against it; before that
/// point there is no checksum, so nothing is reported.
#[test]
fn a_refused_artifact_is_still_an_attempt_for_the_hook() {
    let d = Demo::new("refused-attempt-hook");
    // Keep a space in the path: removing the quotes would otherwise make this
    // test pass while restoring the `cmd.exe /C` bug it exists to catch.
    let hook_out = d.dir.join("apply hook.json");
    // This is the one hook test that reaches the Windows CI runner (the
    // others need a live server), and it has been wrong about that runner
    // twice: a double-quoted YAML scalar read the `C:\Users\...` backslashes
    // as escapes and refused the whole config, and `cat` is not on `cmd`'s
    // PATH there. So: a single-quoted scalar, and `more`, which is built in
    // and copies stdin to stdout when neither is a console.
    let capture = if cfg!(windows) {
        format!("more > \"{}\"", hook_out.display())
    } else {
        format!("cat > \"{}\"", hook_out.display())
    };
    std::fs::write(
        d.dir.join("pbps.yml"),
        format!("dialect: mssql\nhooks:\n  on_apply_attempt: '{capture}'\n"),
    )
    .unwrap();
    d.table(ONE_COLUMN);
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();
    d.table("table: dbo.t\ncolumns:\n  id: {type: bigint, nullable: false}\n  b: {type: int}\n");
    let plan = d.dir.join("preview.json");
    let previewed = d.run(&["plan", "--out", plan.to_str().unwrap()]);
    assert_eq!(code(&previewed), 0, "{}", stderr(&previewed));
    let checksum = plan_checksum(&plan);
    // A port nothing listens on: none of these may reach a connection, and one
    // that tried would fail instantly rather than waiting out a timeout.
    const NOWHERE: &str = "Server=127.0.0.1,1;Database=nowhere;User Id=u;Password=p";

    let hook = |what: &str, out: &Output| -> serde_json::Value {
        let raw = std::fs::read_to_string(&hook_out).unwrap_or_else(|e| {
            panic!(
                "{what}: the attempt hook did not run: {e}\nstderr was:\n{}",
                stderr(out)
            )
        });
        std::fs::remove_file(&hook_out).unwrap();
        serde_json::from_str(&raw).unwrap_or_else(|e| panic!("{what}: not JSON ({e}): {raw:?}"))
    };

    // The finding's case: the artifact is fine, the approval is not.
    let stale = d.run(&[
        "apply",
        "--db",
        NOWHERE,
        "--plan",
        plan.to_str().unwrap(),
        "--checksum",
        "0000000000000000000000000000000000000000000000000000000000000000",
    ]);
    assert_eq!(code(&stale), 1);
    assert!(
        stderr(&stale).contains("no longer matches the artifact approved"),
        "{}",
        stderr(&stale)
    );
    let event = hook("stale checksum", &stale);
    assert_eq!(event["outcome"], "failure", "{event}");
    assert_eq!(event["event"], "apply", "{event}");
    assert_eq!(
        event["checksum"], checksum,
        "the event carries the artifact's checksum, not the one typed: {event}"
    );
    assert_eq!(event["plan_path"], plan.to_str().unwrap(), "{event}");
    assert!(
        event["error"]
            .as_str()
            .is_some_and(|e| e.contains("no longer matches the artifact approved")),
        "{event}"
    );
    assert!(event.get("ledger_entry").is_none(), "{event}");

    // A refusal further down the same path — the preview check — reports too,
    // which is what makes this a property of the path and not of one check.
    let preview = d.run(&[
        "apply",
        "--db",
        NOWHERE,
        "--plan",
        plan.to_str().unwrap(),
        "--checksum",
        &checksum,
    ]);
    assert_eq!(code(&preview), 1);
    assert!(stderr(&preview).contains("preview"), "{}", stderr(&preview));
    let event = hook("preview refusal", &preview);
    assert_eq!(event["outcome"], "failure", "{event}");
    assert!(
        event["error"]
            .as_str()
            .is_some_and(|e| e.contains("preview")),
        "{event}"
    );

    // Before the file is a plan there is no artifact and no checksum, so there
    // is nothing for the event to be about.
    let not_a_plan = d.dir.join("not-a-plan.json");
    std::fs::write(&not_a_plan, "{\"version\": \"a string\"}\n").unwrap();
    let unreadable = d.run(&[
        "apply",
        "--db",
        NOWHERE,
        "--plan",
        not_a_plan.to_str().unwrap(),
        "--checksum",
        &checksum,
    ]);
    assert_eq!(code(&unreadable), 1);
    assert!(
        stderr(&unreadable).contains("is not a pbps plan"),
        "{}",
        stderr(&unreadable)
    );
    assert!(
        !hook_out.exists(),
        "a file that is not a plan has no checksum to report an attempt on"
    );
}

fn staged_cardinality_plan(dialect: &str, count: usize, staged: bool) -> pbps_model::SavedPlan {
    use pbps_model::TableChange;
    use pbps_model::{
        Change, ChangeSet, IdsFile, PlanBaseline, PlanOrigin, PlannedChange, SavedPlan,
    };

    let mut ids = IdsFile::default();
    let changes = [
        ("t_aaaaaa", "app.t", "archive.renamed"),
        ("t_bbbbbb", "app.u", "app.v"),
    ]
    .into_iter()
    .take(count)
    .map(|(uid, from, to)| {
        let uid: pbps_model::Uid = uid.parse().unwrap();
        let to: pbps_model::TableName = to.parse().unwrap();
        ids.tables.insert(uid.clone(), to.clone());
        PlannedChange::new(Change::Table(TableChange::RenameTable {
            uid,
            from: from.parse().unwrap(),
            to,
            defaults: Vec::new(),
        }))
    })
    .collect();
    let plan = SavedPlan::new(
        PlanOrigin::Database,
        dialect,
        "2026-09-15T00:00:00Z",
        PlanBaseline {
            time_zone: None,
            description: "cardinality fixture".into(),
            checksum: "0".repeat(64),
            database_collation: None,
        },
        ChangeSet { changes },
        ids,
    );
    if staged { plan.staged() } else { plan }
}

#[test]
fn saved_staged_cardinality_is_refused_before_connection() {
    // Network-server connection strings only; SQLite staged plans are in `tests/flow_sqlite.rs`.
    for (dialect, unreachable) in [
        (
            "mssql",
            "Server=127.0.0.1,1;Database=nowhere;User Id=u;Password=p",
        ),
        (
            "postgres",
            "host=127.0.0.1 port=1 user=postgres dbname=nowhere connect_timeout=1",
        ),
    ] {
        let d = Demo::new(&format!("staged-cardinality-{dialect}"));
        std::fs::write(d.dir.join("pbps.yml"), format!("dialect: {dialect}\n")).unwrap();
        let path = d.dir.join("plan.json");
        for count in [0, 2] {
            let plan = staged_cardinality_plan(dialect, count, true);
            std::fs::write(&path, serde_json::to_string_pretty(&plan).unwrap()).unwrap();
            let checksum = plan.wire_fingerprint();
            for resume in [false, true] {
                let mut args = vec![
                    "apply",
                    "--db",
                    unreachable,
                    "--plan",
                    path.to_str().unwrap(),
                    "--checksum",
                    &checksum,
                    "--staged",
                    "--allow",
                    "rename",
                ];
                if resume {
                    args.push("--resume");
                }
                let out = d.run(&args);
                let err = stderr(&out);
                assert_eq!(code(&out), 1, "{dialect}/{count}/{resume}: {err}");
                assert!(
                    err.contains("staged plan must contain exactly one logical change"),
                    "{err}"
                );
                assert!(err.contains(&format!("artifact has {count}")), "{err}");
                assert!(
                    !err.contains("connect"),
                    "refuse before contacting the target: {err}"
                );
            }
            let out = d.run(&[
                "explain",
                "--plan",
                path.to_str().unwrap(),
                "--format",
                "json",
            ]);
            assert_eq!(code(&out), 1, "{}", stderr(&out));
            let report: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
            assert_eq!(report["findings"][0]["id"], "plan.inconsistent");
            assert!(
                report["findings"][0]["message"]
                    .as_str()
                    .unwrap()
                    .contains("exactly one logical change")
            );
        }

        // One logical rename may emit two statements; transactional artifacts
        // retain both their empty and multiple-change forms.
        for (staged, count, statements) in [(true, 1, 2), (false, 0, 0), (false, 2, 3)] {
            let plan = staged_cardinality_plan(dialect, count, staged);
            std::fs::write(&path, serde_json::to_string_pretty(&plan).unwrap()).unwrap();
            let out = d.run(&[
                "explain",
                "--plan",
                path.to_str().unwrap(),
                "--format",
                "json",
            ]);
            assert_eq!(code(&out), 0, "{}{}", stdout(&out), stderr(&out));
            let report: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
            assert_eq!(report["data"]["statement_count"], statements, "{report}");
            if count > 0 {
                let checksum = plan.wire_fingerprint();
                let mut args = vec![
                    "apply",
                    "--db",
                    unreachable,
                    "--plan",
                    path.to_str().unwrap(),
                    "--checksum",
                    &checksum,
                    "--allow",
                    "rename",
                ];
                if staged {
                    args.push("--staged");
                }
                let out = d.run(&args);
                assert_eq!(code(&out), 1, "{}", stderr(&out));
                assert!(
                    stderr(&out).contains("connect"),
                    "valid cardinality must reach the target: {}",
                    stderr(&out)
                );
                assert!(
                    !stderr(&out).contains("exactly one logical change"),
                    "{}",
                    stderr(&out)
                );
            }
        }
    }
}

/// The mode lives in the file because that is what the deployment gate
/// approved; running whichever the operator typed would be the tool choosing
/// the loser of a disagreement.
#[test]
fn apply_refuses_a_mode_the_plan_does_not_declare() {
    let d = Demo::new("staged-mode");
    d.table(ONE_COLUMN);
    d.run(&["plan"]);

    let unreachable = "Server=127.0.0.1,1;Database=nowhere;User Id=u;Password=p";

    // A transactional plan applied with --staged.
    let plain = write_plan(&d, "plain.json", "transactional");
    let plain_checksum = plan_checksum(&plain);
    let o = d.run(&[
        "apply",
        "--db",
        unreachable,
        "--plan",
        plain.to_str().unwrap(),
        "--checksum",
        &plain_checksum,
        "--staged",
    ]);
    assert_eq!(code(&o), 1);
    assert!(stderr(&o).contains("transactional plan"), "{}", stderr(&o));

    // ...and a staged plan applied without it.
    let staged = d.dir.join("staged.json");
    std::fs::write(
        &staged,
        serde_json::to_string_pretty(&staged_cardinality_plan("mssql", 1, true)).unwrap(),
    )
    .unwrap();
    let staged_checksum = plan_checksum(&staged);
    let o = d.run(&[
        "apply",
        "--db",
        unreachable,
        "--plan",
        staged.to_str().unwrap(),
        "--checksum",
        &staged_checksum,
    ]);
    assert_eq!(code(&o), 1);
    assert!(stderr(&o).contains("staged plan"), "{}", stderr(&o));
    assert!(
        !stderr(&o).contains("connect"),
        "the refusal must happen before connecting: {}",
        stderr(&o)
    );
}

/// The first screenful has to say how big the plan is and what kind of trouble
/// it carries; a sixty-table plan and a one-table drop must not open the same
/// way.
#[test]
fn every_plan_opens_with_a_summary_of_its_size_and_risks() {
    let d = Demo::new("summary");
    risky_plan(&d);
    let out = stdout(&d.run(&["plan"]));

    assert!(out.contains("2 change(s) across 1 table(s)"), "{out}");
    assert!(out.contains("destructive"), "{out}");
    assert!(
        out.contains("data can be lost"),
        "the class must be explained, not just named: {out}"
    );
    // The summary comes before the change list, or it is not a summary.
    let summary_at = out.find("2 change(s) across").unwrap();
    let list_at = out.find("drop column pii").unwrap();
    assert!(summary_at < list_at, "{out}");
}

/// A plan with nothing risky in it must say so, rather than leaving the reader
/// to notice an absence.
#[test]
fn a_plan_with_no_risk_says_it_needs_no_allow() {
    let d = Demo::new("norisk");
    d.table(ONE_COLUMN);
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();
    d.table(
        "table: dbo.t\ncolumns:\n  id: {type: bigint, nullable: false}\n  extra: {type: int}\n",
    );

    let out = stdout(&d.run(&["plan"]));
    assert!(out.contains("needs no --allow"), "{out}");
    assert!(!out.contains("needs approval to apply"), "{out}");
    assert!(!out.contains("uniqueness guarantee"), "{out}");
}

/// `explain` is for the reviewer at the deployment gate: no checkout, no
/// credentials, and every question they have to answer in one place.
#[test]
fn explain_answers_the_reviewers_questions_without_a_connection() {
    let d = Demo::new("explain");
    let plan = risky_plan(&d);

    let o = d.run(&["explain", "--plan", plan.to_str().unwrap()]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let out = stdout(&o);

    // What, why, how, and the exact command that approves it.
    assert!(out.contains("drop column pii"), "{out}");
    assert!(out.contains("data can be lost"), "{out}");
    assert!(
        out.contains("one transaction, all or nothing"),
        "the execution mode must be stated: {out}"
    );
    // The risks are named with what each one means; the *approval command* is
    // asserted separately, on an applyable plan — this fixture is a preview,
    // which has nothing to approve.
    assert!(out.contains("destructive"), "{out}");
    assert!(out.contains("narrowing"), "{out}");
    assert!(out.contains("not-null"), "{out}");
    // The probes are what a reviewer most wants and cannot get from plan.sql.
    assert!(
        out.contains("Checks that run before the first statement"),
        "{out}"
    );
    assert!(out.contains("NOT NULL would reject"), "{out}");
    // SQL Server counts every probe, so no copy is spoken of (ADR-0021).
    assert!(
        out.contains("Each counts the rows that would break. A non-zero count stops")
            && !out.contains("on a copy"),
        "{out}"
    );
    // And the one thing the file cannot answer must be named as unanswered
    // rather than quietly omitted.
    assert!(out.contains("Not checked: no --db or --env"), "{out}");
}

/// An offline plan is a preview, and a reviewer must not be able to read this
/// output and believe they are approving something applyable (SPEC §7.3).
#[test]
fn explain_says_a_preview_is_a_preview() {
    let d = Demo::new("explainprev");
    let plan = risky_plan(&d);
    let out = stdout(&d.run(&["explain", "--plan", plan.to_str().unwrap()]));
    assert!(out.contains("`apply` will refuse it"), "{out}");

    let v: serde_json::Value = serde_json::from_str(&stdout(&d.run(&[
        "explain",
        "--plan",
        plan.to_str().unwrap(),
        "--format",
        "json",
    ])))
    .unwrap();
    assert_eq!(v["data"]["applyable"], false);
    assert_eq!(v["findings"][0]["id"], "plan.preview");
}

/// The checksum is what makes the approval mean something: it is what `apply`
/// recomputes, so the reviewer has to be shown the one they are approving.
#[test]
fn explain_json_carries_the_checksum_and_the_risk_detail() {
    let d = Demo::new("explainjson");
    let plan = risky_plan(&d);
    let o = d.run(&[
        "explain",
        "--plan",
        plan.to_str().unwrap(),
        "--format",
        "json",
    ]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();

    assert_eq!(v["command"], "explain");
    assert_eq!(v["data"]["mode"], "transactional");
    assert_eq!(v["data"]["change_count"], 2);
    assert_eq!(v["data"]["table_count"], 1);
    assert_eq!(v["data"]["checksum"].as_str().unwrap().len(), 64);
    assert_eq!(v["data"]["risks"][0]["class"], "destructive");
    assert!(!v["data"]["risks"][0]["why"].as_str().unwrap().is_empty());
    assert_eq!(v["data"]["probes"].as_array().unwrap().len(), 2);
    // Both of this plan's checks can be asked, so nothing is left unchecked;
    // the list is present and empty rather than missing (#478).
    assert_eq!(v["data"]["unchecked"], serde_json::json!([]));
    // No target was given, so the field must be absent rather than a guess.
    assert!(v["data"].get("target").is_none(), "{v}");
}

/// Explaining is not gating. A plan full of destructive changes is exactly what
/// this command exists to describe, and failing on one would make the
/// reviewer's own tool look broken in their terminal.
#[test]
fn explain_never_fails_on_a_risky_plan() {
    let d = Demo::new("explainexit");
    let plan = risky_plan(&d);
    assert_eq!(
        code(&d.run(&["explain", "--plan", plan.to_str().unwrap()])),
        0
    );

    // But a plan that is not there, or not a plan, is a tool failure.
    let o = d.run(&["explain", "--plan", "nowhere.json"]);
    assert_eq!(code(&o), 1, "{}", stderr(&o));
    std::fs::write(d.dir.join("junk.json"), "{\"nope\": 1}").unwrap();
    let o = d.run(&[
        "explain",
        "--plan",
        d.dir.join("junk.json").to_str().unwrap(),
    ]);
    assert_eq!(code(&o), 1, "{}", stderr(&o));
}

#[test]
fn explain_works_in_a_directory_with_no_project() {
    let d = Demo::new("explainbare");
    let plan = risky_plan(&d);

    let elsewhere = std::env::temp_dir().join(format!("pbps-reviewer-{}", std::process::id()));
    std::fs::create_dir_all(&elsewhere).unwrap();
    let o = Command::new(BIN)
        .arg("--project")
        .arg(&elsewhere)
        .args(["explain", "--plan", plan.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    assert!(stdout(&o).contains("drop column pii"), "{}", stdout(&o));
    let _ = std::fs::remove_dir_all(&elsewhere);
}

/// The approval command has to survive being pasted. `apply` requires exactly
/// one of --db / --env, so one printed without a target fails immediately —
/// which would make the single most important line of the report the one that
/// does not work.
#[test]
fn the_approval_command_explain_prints_carries_a_target() {
    let d = Demo::new("approvecmd");
    d.table(ONE_COLUMN);
    // An applyable plan, since a preview has no approval command at all.
    let plan = write_plan(&d, "target.json", "transactional");

    let out = stdout(&d.run(&["explain", "--plan", plan.to_str().unwrap()]));
    let line = out
        .lines()
        .find(|l| l.trim_start().starts_with("pbps apply"))
        .unwrap_or_else(|| panic!("no approval command in:\n{out}"));
    assert!(line.contains("--plan"), "{line}");
    // A redacted --db label is not a connection string and must never be
    // printed as though it were; the placeholder is the honest form.
    assert!(line.contains("--env \"<environment>\""), "{line}");
}

/// An offline plan cannot be applied at all — `apply` refuses a `Preview`
/// structurally, whatever target and whatever `--allow` (SPEC 7.3). Printing an
/// apply command anyway had the report contradict its own first line and hand
/// the reviewer something that cannot work.
#[test]
fn explain_offers_no_apply_command_for_a_preview() {
    let d = Demo::new("previewcmd");
    let plan = risky_plan(&d);
    let out = stdout(&d.run(&["explain", "--plan", plan.to_str().unwrap()]));

    assert!(!out.contains("pbps apply"), "{out}");
    assert!(out.contains("This plan cannot be applied"), "{out}");
    // And it says what to do instead, or the reviewer is left with a refusal
    // and no next step.
    assert!(out.contains("pbps plan --env"), "{out}");

    let v: serde_json::Value = serde_json::from_str(&stdout(&d.run(&[
        "explain",
        "--plan",
        plan.to_str().unwrap(),
        "--format",
        "json",
    ])))
    .unwrap();
    assert_eq!(v["data"]["applyable"], false);
    assert!(
        !v["data"]["approve_with"]
            .as_str()
            .unwrap()
            .contains("apply"),
        "{v}"
    );
}

/// The command is advertised as copy-pastable, so a plan under a path with a
/// space in it has to survive the paste rather than arrive at `apply` as two
/// arguments.
///
/// Only the space case is asserted end to end. Which *other* characters are
/// quoted is pinned by `explain`'s own unit tests, on values chosen rather than
/// inherited: an assertion that a plain path stays unquoted would depend on the
/// shape of the ambient temp directory, and on Windows that is
/// `C:\Users\RUNNER~1\...` — which is how the tilde rule was found in the first
/// place, one CI cycle too late.
#[test]
fn the_approval_command_quotes_a_path_a_shell_would_split() {
    let d = Demo::new("quotedpath");
    risky_plan(&d);
    let dir = d.dir.join("release plans");
    std::fs::create_dir_all(&dir).unwrap();
    let plan = dir.join("plan.json");
    std::fs::copy(d.dir.join("plan.json"), &plan).unwrap();

    let out = stdout(&d.run(&["explain", "--plan", plan.to_str().unwrap()]));
    let line = out
        .lines()
        .find(|l| l.trim_start().starts_with("pbps "))
        .unwrap_or_else(|| panic!("no command in:\n{out}"));
    assert!(line.contains('"'), "the path must be quoted: {line}");
    assert!(line.contains("release plans"), "{line}");
}

// ---- Seventh review round ----

/// `apply` refuses a plan whose version this build does not understand, and
/// `explain` must refuse it too. A newer plan may carry semantics this binary
/// has no idea about — explaining it would show a reviewer an incomplete
/// account of what they are approving, and an approval command for an artifact
/// `apply` will reject anyway.
#[test]
fn explain_refuses_a_plan_version_it_does_not_understand() {
    let d = Demo::new("planversion");
    d.table(ONE_COLUMN);
    let plan = write_plan(&d, "future.json", "transactional");

    // The same plan, one version ahead.
    let raw = std::fs::read_to_string(&plan).unwrap();
    let current = pbps_model::plan::CURRENT_VERSION;
    let bumped = raw.replace(
        &format!("\"version\": {current}"),
        &format!("\"version\": {}", current + 1),
    );
    assert_ne!(raw, bumped, "the fixture must carry a version to bump");
    std::fs::write(&plan, bumped).unwrap();

    let o = d.run(&["explain", "--plan", plan.to_str().unwrap()]);
    assert_eq!(code(&o), 1, "{}", stderr(&o));
    assert!(
        stderr(&o).contains(&format!("version {}", current + 1)),
        "{}",
        stderr(&o)
    );
    assert!(
        !stdout(&o).contains("pbps apply"),
        "a plan this build cannot read must not come with an approval command: {}",
        stdout(&o)
    );
}

/// The other direction, and the one that has a wrong answer waiting for it: a
/// plan written *before* this build. Its `baseline.checksum` came from the
/// fingerprint as it was, and `apply` recomputes that string from the live
/// database — so an artifact one version old would be reported as drift
/// against a database nobody had touched (DECISIONS 238), sending an operator
/// to reconcile a difference that does not exist. It is refused as a format
/// instead, before anything is connected to.
#[test]
fn apply_refuses_a_plan_written_before_this_format() {
    let d = Demo::new("planversionold");
    d.table(ONE_COLUMN);
    let plan = write_plan(&d, "stale.json", "transactional");

    let raw = std::fs::read_to_string(&plan).unwrap();
    let current = pbps_model::plan::CURRENT_VERSION;
    let older = raw.replace(
        &format!("\"version\": {current}"),
        &format!("\"version\": {}", current - 1),
    );
    assert_ne!(raw, older, "the fixture must carry a version to lower");
    std::fs::write(&plan, older).unwrap();

    let o = d.run(&[
        "apply",
        "--db",
        "Server=127.0.0.1,1;Database=nowhere;User Id=u;Password=p",
        "--plan",
        plan.to_str().unwrap(),
        "--checksum",
        &plan_checksum(&plan),
    ]);
    assert_eq!(code(&o), 1, "{}", stderr(&o));
    assert!(
        stderr(&o).contains(&format!("version {}", current - 1)),
        "{}",
        stderr(&o)
    );
    assert!(
        !stderr(&o).to_lowercase().contains("drift"),
        "a stale artifact must not be reported as a changed database: {}",
        stderr(&o)
    );
}

/// A path no shell-quoting can carry across POSIX shells, PowerShell and `cmd`
/// alike is printed on a line of its own instead of being guessed at. `cmd`
/// does not treat `'` as quoting, so `&` in a single-quoted path splits the
/// command there — the opposite of the "fails safe" it was claimed to be.
#[test]
fn an_unquotable_plan_path_is_shown_rather_than_inlined() {
    let d = Demo::new("unquotable");
    risky_plan(&d);
    let dir = d.dir.join("a&b");
    std::fs::create_dir_all(&dir).unwrap();
    let plan = dir.join("plan.json");
    std::fs::copy(d.dir.join("plan.json"), &plan).unwrap();

    let out = stdout(&d.run(&["explain", "--plan", plan.to_str().unwrap()]));
    let command = out
        .lines()
        .find(|l| l.trim_start().starts_with("pbps "))
        .unwrap_or_else(|| panic!("no command in:\n{out}"));
    assert!(command.contains("\"<plan path>\""), "{command}");
    assert!(
        !command.contains("a&b"),
        "the path must not be inlined at all: {command}"
    );
    // And it is shown, so the reviewer can still act on it.
    assert!(out.contains("\"<plan path>\" is:"), "{out}");
    assert!(out.contains("a&b"), "{out}");

    let v: serde_json::Value = serde_json::from_str(&stdout(&d.run(&[
        "explain",
        "--plan",
        plan.to_str().unwrap(),
        "--format",
        "json",
    ])))
    .unwrap();
    assert!(
        v["data"]["plan_path"].as_str().unwrap().contains("a&b"),
        "{v}"
    );
}

/// The file half of an explanation is the whole point of the command, and
/// `target_state` already degrades an unreachable database to one line in the
/// report. An unset `url_env` variable must not do worse than an unplugged
/// network cable — it did, suppressing the entire explanation.
#[test]
fn explain_still_explains_when_the_environment_variable_is_unset() {
    let d = Demo::new("explainunset");
    let plan = risky_plan(&d);
    std::fs::write(
        d.dir.join("pbps.yml"),
        "dialect: mssql\nenvironments:\n  prod:\n    url_env: PBPS_EXPLAIN_UNSET\n",
    )
    .unwrap();

    let o = d.run(&["explain", "--plan", plan.to_str().unwrap(), "--env", "prod"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let out = stdout(&o);
    // The explanation is all there.
    assert!(out.contains("drop column pii"), "{out}");
    assert!(out.contains("data can be lost"), "{out}");
    // And the target is reported as what it is, not silently omitted.
    assert!(out.contains("unconfigured"), "{out}");
    assert!(out.contains("PBPS_EXPLAIN_UNSET"), "{out}");

    let v: serde_json::Value = serde_json::from_str(&stdout(&d.run(&[
        "explain",
        "--plan",
        plan.to_str().unwrap(),
        "--env",
        "prod",
        "--format",
        "json",
    ])))
    .unwrap();
    assert_eq!(v["data"]["target"]["state"], "unconfigured", "{v}");
    assert_eq!(v["data"]["change_count"], 2, "{v}");
}

/// `explain`'s file half is the whole point of the command: the reviewer may
/// have been handed nothing but the plan. `--env` needs a project to resolve
/// the *name*, but that is a fact about the environment, not about the
/// explanation — and discovery failing suppressed the entire report.
#[test]
fn explain_still_explains_with_an_env_outside_a_project() {
    let d = Demo::new("explainnoproject");
    let plan = risky_plan(&d);
    let elsewhere = d.root.join("no-project");
    std::fs::create_dir_all(&elsewhere).unwrap();

    let o = Command::new(BIN)
        .arg("--project")
        .arg(&elsewhere)
        .args(["explain", "--plan", plan.to_str().unwrap(), "--env", "prod"])
        .output()
        .unwrap();
    // Still exit 0: explaining a plan is not a gate, whatever the target did.
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let out = stdout(&o);
    assert!(
        out.contains("dbo.customer"),
        "the plan must still be explained: {out}"
    );
    assert!(
        out.contains("prod"),
        "the environment must still be named, as unresolved: {out}"
    );
}

/// The negative case the refusals must not have swallowed: without `--check`,
/// both artifact flags still produce their files.
#[test]
fn the_artifact_flags_still_write_without_check() {
    let d = Demo::new("artifactswrite");
    d.table(ONE_COLUMN);

    let plan = d.dir.join("plan.json");
    let sql = d.dir.join("plan.sql");
    let o = d.run(&[
        "plan",
        "--out",
        plan.to_str().unwrap(),
        "--sql",
        sql.to_str().unwrap(),
    ]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    assert!(plan.is_file(), "no {}", plan.display());
    assert!(sql.is_file(), "no {}", sql.display());
}
