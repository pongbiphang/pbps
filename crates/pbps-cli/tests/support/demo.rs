//! The temporary project the `flow` and `flow_neutral` suites drive, and the
//! helpers both of them use.
//!
//! One copy, included by path from each target (#3270). A target need not use
//! all of it.
#![allow(dead_code)]

use std::path::PathBuf;
use std::process::{Command, Output};

use crate::envelope_archives;

pub(crate) const BIN: &str = env!("CARGO_BIN_EXE_pbps");

pub(crate) struct Demo {
    /// The project directory: where `pbps.yml` is.
    pub(crate) dir: PathBuf,
    /// The git working tree, which is the project directory unless the demo was
    /// built nested. Removed on drop, so it has to be tracked separately.
    pub(crate) root: PathBuf,
}

impl Demo {
    pub(crate) fn new(name: &str) -> Self {
        Self::nested(name, "")
    }

    /// A project `sub` levels below the repo root. `sub` empty puts them at the
    /// same place, which is the ordinary case.
    pub(crate) fn nested(name: &str, sub: &str) -> Self {
        let root = std::env::temp_dir().join(format!("pbps-flow-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dir = if sub.is_empty() {
            root.clone()
        } else {
            root.join(sub)
        };
        std::fs::create_dir_all(dir.join("schema")).unwrap();
        std::fs::write(dir.join("pbps.yml"), "dialect: mssql\n").unwrap();

        let d = Self { dir, root };
        d.git(&["init", "-q"]);
        d.git(&["config", "user.email", "d@e.f"]);
        d.git(&["config", "user.name", "demo"]);
        d
    }

    pub(crate) fn git(&self, args: &[&str]) {
        let out = Command::new("git")
            .arg("-C")
            .arg(&self.root)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?} failed");
    }

    pub(crate) fn commit(&self) {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-qm", "wip"]);
    }

    pub(crate) fn table(&self, body: &str) {
        std::fs::write(self.dir.join("schema/dbo.t.yml"), body).unwrap();
    }

    pub(crate) fn run(&self, args: &[&str]) -> Output {
        Command::new(BIN)
            .arg("--project")
            .arg(&self.dir)
            .args(args)
            .output()
            .unwrap()
    }

    pub(crate) fn run_with_env(&self, args: &[&str], env: &[(&str, &str)]) -> Output {
        Command::new(BIN)
            .arg("--project")
            .arg(&self.dir)
            .args(args)
            .envs(env.iter().copied())
            .output()
            .unwrap()
    }

    /// The identity tree's directory.
    pub(crate) fn ids_dir(&self) -> PathBuf {
        self.dir.join(".pbps/ids")
    }
}

impl Drop for Demo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

pub(crate) fn stdout(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

pub(crate) fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

pub(crate) fn code(o: &Output) -> i32 {
    o.status.code().unwrap_or(-1)
}

pub(crate) fn plan_checksum(path: &std::path::Path) -> String {
    let raw = std::fs::read_to_string(path).unwrap();
    serde_json::from_str::<pbps_model::SavedPlan>(&raw)
        .unwrap()
        .wire_fingerprint()
}

/// The command ran correctly and found something the user must act on.
///
/// Distinct from 1, which means the tool could not answer at all (SPEC §14.1).
/// Asserting the exact code rather than "non-zero" is the point: a pipeline
/// that treats an unreachable database the same as an invalid declaration wakes
/// the wrong person, and only a test can hold the two apart.
pub(crate) const FINDING: i32 = 2;

pub(crate) const ONE_COLUMN: &str =
    "table: dbo.t\ncolumns:\n  id: {type: bigint, nullable: false}\n";

impl Demo {
    pub(crate) fn module(&self, file: &str, body: &str) {
        std::fs::write(self.dir.join("schema").join(file), body).unwrap();
    }
}

pub(crate) const A_VIEW: &str =
    "view: dbo.active_t\ndefinition: |-\n  SELECT id FROM dbo.t WHERE id > 0\n";

/// Writes a minimal artifact for checks that do not require a logical change.
/// A staged fixture reaching content validation must supply one separately.
pub(crate) fn write_plan(d: &Demo, name: &str, mode: &str) -> PathBuf {
    let path = d.dir.join(name);
    // The number alone would be another development build's plan.
    let stamp = pbps_model::format::PLAN.stamp_members();
    let plan = format!(
        r#"{{
  {stamp},
  "origin": "database",
  "analysis": {{ "kind": "ordinary" }},
  "mode": "{mode}",
  "dialect": "mssql",
  "created_at": "2026-08-31T09:00:00Z",
  "baseline": {{ "description": "prod as queried (entry #1)", "checksum": "deadbeef" }},
  "changes": {{ "changes": [] }},
  "ids": {{ "version": 1, "tables": {{}}, "columns": {{}} }}
}}
"#
    );
    std::fs::write(&path, plan).unwrap();
    path
}

pub(crate) const LOOKUP: &str = "table: dbo.t
columns:
  code: {type: varchar(20), nullable: false}
  label: {type: nvarchar(50), nullable: false}
primary_key: [code]
data:
  mode: exact
  rows:
    new: {label: New}
";

pub(crate) const A_TABLE_AND_A_ROLE: [(&str, &str); 2] = [
    (
        "dbo.customer.yml",
        "table: dbo.customer\ncolumns:\n  id: {type: int, nullable: false}\nprimary_key: {name: pk_customer, columns: [id]}\n",
    ),
    (
        "app_reader.role.yml",
        "role: app_reader\ngrants:\n  dbo.customer: [select]\n",
    ),
];

impl Demo {
    pub(crate) fn files(&self, files: &[(&str, &str)]) {
        for (name, body) in files {
            std::fs::write(self.dir.join("schema").join(name), body).unwrap();
        }
    }
}

/// The published envelope schema, as this binary produces it.
///
/// Read from the checked-in copy rather than regenerated: a unit test already
/// pins the copy to the binary, so reading the file here checks the thing a
/// consumer actually fetches — and if the two ever part, the failure names the
/// stale file rather than appearing as a mysterious validation error.
pub(crate) fn envelope_schema() -> serde_json::Value {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("schemas")
        .join("envelope.schema.json");
    serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap()
}

/// Asserts that one command's JSON output is an envelope the published schema
/// accepts.
///
/// The whole document, not a sample of its fields: the point of publishing a
/// schema is that a consumer can trust every key in it, and a test that checked
/// three of them would let the fourth drift the moment somebody adds a field
/// without describing it.
#[track_caller]
pub(crate) fn envelope_matches_schema(
    validator: &jsonschema::Validator,
    label: &str,
    out: &Output,
) {
    let text = stdout(out);
    let value: serde_json::Value = serde_json::from_str(&text)
        .unwrap_or_else(|e| panic!("{label}: stdout is not JSON ({e}): {text}"));
    if let Err(e) = validator.validate(&value) {
        panic!("{label}: the envelope does not match the published schema: {e}\n{text}");
    }
    envelope_archives::assert_accepted_by_archives(&value, label);
    if matches!(label, "status" | "verify" | "explain" | "state list") {
        pbps_ui::contract::parse(label, &out.stdout, code(out)).unwrap_or_else(|e| {
            panic!("{label}: the independent UI consumer refused the CLI output: {e}\n{text}")
        });
    }
    // `oneOf` is satisfied by exactly one branch, and the branch is chosen by
    // `command`. Checking the field as well is what says the *right* branch
    // matched: a payload that happened to fit another command's shape would
    // otherwise validate and be read as that command's.
    assert_eq!(
        value["command"],
        serde_json::json!(label),
        "{label}: the envelope names another command"
    );
}
