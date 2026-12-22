//! Helpers that were copied byte for byte into several support modules (#3270).
//! Each of the two roots (`flow.rs`, `flow_pg.rs`) declares this file once; a support module
//! takes what it uses with `use crate::cli_helpers::{..}`. The names it reaches in the root
//! (`stdout`, `Demo`, ...) are the root's own.
#![allow(dead_code)]
use crate::{BIN, Demo, code, stderr, stdout};
use serde_json::Value;
use std::io::Write;
use std::process::{Command, Output, Stdio};

pub(crate) fn engines(mut check: impl FnMut(&str, &str)) {
    for (server, image) in [
        ("PBPS_TEST_PG_OLD_DB", "PBPS_TEST_PG_OLD_SCRATCH_IMAGE"),
        ("PBPS_TEST_PG_DB", "PBPS_TEST_PG_SCRATCH_IMAGE"),
    ] {
        let read = |variable| std::env::var(variable).expect(variable);
        check(&read(server), &read(image));
    }
}

pub(crate) fn servers(mut check: impl FnMut(&str)) {
    for variable in ["PBPS_TEST_PG_OLD_DB", "PBPS_TEST_PG_DB"] {
        check(&std::env::var(variable).expect(variable));
    }
}

pub(crate) fn success(d: &Demo, args: &[&str]) {
    let out = d.run(args);
    assert_eq!(code(&out), 0, "{args:?}: {}{}", stdout(&out), stderr(&out));
}

pub(crate) fn said(output: &Output) -> String {
    format!("{}{}", stdout(output), stderr(output))
}

pub(crate) fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

pub(crate) fn with_stdin(d: &Demo, args: &[&str], input: &[u8]) -> Output {
    let mut child = Command::new(BIN)
        .arg("--project")
        .arg(&d.dir)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    child.wait_with_output().unwrap()
}

pub(crate) fn ok(out: Output) -> Output {
    assert_eq!(code(&out), 0, "{}{}", stdout(&out), stderr(&out));
    out
}

pub(crate) fn succeeded_stderr(out: &Output) {
    assert_eq!(code(out), 0, "{}", stderr(out));
}

pub(crate) fn plan_and_commit(d: &Demo) {
    ok(d.run(&["plan"]));
    d.commit();
}

pub(crate) fn plan_no_dev_and_commit(d: &Demo) {
    ok(d.run(&["plan", "--no-dev"]));
    d.commit();
}

pub(crate) fn schema(pg: bool) -> &'static str {
    if pg { "app" } else { "dbo" }
}

pub(crate) fn no_changes(out: &Output) {
    assert_eq!(code(out), 0, "{}", said(out));
    assert!(stdout(out).contains("No changes"), "{}", said(out));
}

pub(crate) fn ledger(pg: bool) -> &'static str {
    if pg {
        "public.__pbps_state"
    } else {
        "dbo.__pbps_state"
    }
}

pub(crate) fn credentials(connection: &str, name: &str, password: &str, pg: bool) -> String {
    // The live-fixture contract uses simple keyword/ADO strings. Replace both
    // credentials so the negative control cannot silently retain the admin.
    if pg {
        let base = connection
            .split_whitespace()
            .filter(|part| !part.starts_with("user=") && !part.starts_with("password="))
            .collect::<Vec<_>>()
            .join(" ");
        format!("{base} user={name} password={password}")
    } else {
        let base = connection
            .split(';')
            .filter(|part| {
                !part.trim().is_empty()
                    && !part.split_once('=').is_some_and(|(key, _)| {
                        matches!(
                            key.trim().to_lowercase().as_str(),
                            "user id" | "uid" | "user" | "password" | "pwd"
                        )
                    })
            })
            .collect::<Vec<_>>()
            .join(";");
        format!("{base};User Id={name};Password={password}")
    }
}

pub(crate) fn phase<'a>(v: &'a Value, name: &str) -> &'a Value {
    v["data"]["phases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["phase"] == name)
        .unwrap()
}

/// What the next run reports, in the plan's JSON findings.
pub(crate) fn recovered(output: &Output) -> Vec<String> {
    let report: serde_json::Value = serde_json::from_str(&stdout(output))
        .unwrap_or_else(|e| panic!("not JSON ({e}): {}", said(output)));
    report["findings"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|finding| finding["id"] == "scratch.recovered")
        .map(|finding| finding["message"].as_str().unwrap().to_owned())
        .collect()
}

/// The scratch containers the process `pid` started, by name.
pub(crate) fn containers_of(pid: u32) -> Vec<String> {
    let out = Command::new("docker")
        .args([
            "ps",
            "--all",
            "--no-trunc",
            "--filter",
            "label=pbps.resolver=scratch",
            "--format",
            "{{.Names}} {{.Label \"pbps.resolver.process\"}}",
        ])
        .output()
        .expect("docker");
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|line| line.split_once(' '))
        .filter(|(_, process)| process.starts_with(&format!("{pid}-")))
        .map(|(name, _)| name.to_owned())
        .collect()
}

pub(crate) fn exists(name: &str) -> bool {
    Command::new("docker")
        .args(["container", "inspect", name])
        .output()
        .expect("docker")
        .status
        .success()
}

pub(crate) fn declare(d: &Demo, name: &str, text: &str) {
    std::fs::write(d.dir.join("schema").join(name), text).unwrap();
}
