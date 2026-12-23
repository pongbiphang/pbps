//! End-to-end CLI flow tests for `dialect: sqlite` (#2950).
//!
//! Runs the real `pbps` binary against real temporary SQLite files with no
//! containers and no `#[ignore]`. Every test creates its own isolated temp
//! directory via `std::env::temp_dir()`, never removes an open database file,
//! and makes no assumption about platform path separators. Only the test of a
//! write-protected directory sets Unix permissions, and it is Unix-only.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

use pbps_model::{IdsFile, StateKind, StateSnapshot};

const BIN: &str = env!("CARGO_BIN_EXE_pbps");

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "pbps-flow-sqlite-{tag}-{}-{id}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self { path }
    }

    fn join(&self, rel: impl AsRef<Path>) -> PathBuf {
        self.path.join(rel)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

struct SqliteProject {
    dir: TempDir,
    root: PathBuf,
    db: PathBuf,
}

impl SqliteProject {
    fn new(tag: &str) -> Self {
        let dir = TempDir::new(tag);
        let root = dir.join("proj");
        let db = dir.join("app.db");
        let init = run_pbps(
            &dir.path,
            &[
                "--project",
                root.to_str().unwrap(),
                "init",
                "--dialect",
                "sqlite",
                "--env",
                "local",
            ],
            &[],
        );
        assert_eq!(code(&init), 0, "init failed: {}", stderr(&init));
        Self { dir, root, db }
    }

    fn write_schema(&self, name: &str, yaml: &str) {
        std::fs::write(self.root.join("schema").join(name), yaml).unwrap();
    }

    fn remove_schema(&self, name: &str) {
        std::fs::remove_file(self.root.join("schema").join(name)).unwrap();
    }

    fn pbps(&self, args: &[&str]) -> Output {
        self.pbps_with_env(args, &[])
    }

    fn pbps_with_env(&self, args: &[&str], envs: &[(&str, &str)]) -> Output {
        let mut full = vec!["--project", self.root.to_str().unwrap()];
        full.extend_from_slice(args);
        run_pbps(&self.dir.path, &full, envs)
    }

    fn db_str(&self) -> &str {
        self.db.to_str().unwrap()
    }

    fn bootstrap_starter(&self) {
        self.write_schema("main.items.yml", ITEMS_TABLE);
        let plan = self.pbps(&["plan"]);
        assert_eq!(code(&plan), 0, "offline plan failed: {}", stderr(&plan));
        let boot = self.pbps(&["bootstrap", "--db", self.db_str(), "--create"]);
        assert_eq!(code(&boot), 0, "bootstrap failed: {}", stderr(&boot));
    }
}

const ITEMS_TABLE: &str = "\
table: main.items
columns:
  id:
    type: integer
    nullable: false
  name:
    type: text
    nullable: false
primary_key: [id]
";

const ITEMS_VIEW: &str = "\
view: main.v_items
definition: |-
  SELECT id, name FROM main.items
";

fn run_pbps(cwd: &Path, args: &[&str], envs: &[(&str, &str)]) -> Output {
    let mut cmd = Command::new(BIN);
    cmd.current_dir(cwd)
        .arg("--no-input")
        .args(args)
        .env_remove("LOCAL_CONN")
        .env_remove("PBPS_ASSERTION_CONN");
    for (k, v) in envs {
        cmd.env(k, v);
    }
    cmd.output().unwrap()
}

fn code(output: &Output) -> i32 {
    output.status.code().unwrap_or(-1)
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn plan_checksum(plan_path: &Path) -> String {
    let raw = std::fs::read_to_string(plan_path).unwrap();
    let plan: pbps_model::SavedPlan = serde_json::from_str(&raw).unwrap();
    plan.wire_fingerprint()
}

fn exec_sqlite(db: &Path, sql: &str) {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let mut conn = pbps_db::Conn::connect(pbps_db::Driver::Sqlite, db.to_str().unwrap())
            .await
            .unwrap();
        conn.execute(sql).await.unwrap();
    });
}

/// Only PostgreSQL records what a parent's new index leaves of a partition's own
/// (DEC-1671.3). A plan of another engine that holds such a record is refused
/// before any statement, SQLite's and SQL Server's alike.
#[test]
fn a_plan_holding_a_parents_addition_record_is_refused_on_sqlite_and_sql_server() {
    use pbps_model::adoption::{AdditionRehearsal, PartitionOwns, RelationIndex};
    let p = SqliteProject::new("record1671");
    p.bootstrap_starter();
    p.write_schema(
        "main.items.yml",
        &format!("{ITEMS_TABLE}indexes:\n  ix_name:\n    columns: [name]\n"),
    );
    assert_eq!(code(&p.pbps(&["plan"])), 0);
    let plan_file = p.dir.join("index.plan.json");
    let planned = p.pbps(&[
        "plan",
        "--db",
        p.db_str(),
        "--out",
        plan_file.to_str().unwrap(),
    ]);
    assert_eq!(code(&planned), 0, "{}", stderr(&planned));
    let saved: pbps_model::SavedPlan =
        serde_json::from_str(&std::fs::read_to_string(&plan_file).unwrap()).unwrap();
    let mut recorded = saved.clone();
    let mut additions = 0;
    for planned in &mut recorded.changes.changes {
        if let pbps_model::Change::Index(pbps_model::IndexChange::AddIndex { rehearsal, .. }) =
            &mut planned.change
        {
            *rehearsal = Some(Box::new(AdditionRehearsal {
                partitions: vec![PartitionOwns {
                    table: pbps_model::TableName::new("main", "part"),
                    own: vec![RelationIndex {
                        name: "part_own".into(),
                        index: "CREATE INDEX part_own".into(),
                        constraint: None,
                    }],
                    adopted: Default::default(),
                    beside: ["part_own".into()].into(),
                }],
            }));
            additions += 1;
        }
    }
    assert_eq!(additions, 1);
    let apply = |dir: &SqliteProject, plan: &pbps_model::SavedPlan, db: &str| {
        let path = dir.dir.join("edited.plan.json");
        std::fs::write(&path, serde_json::to_string_pretty(plan).unwrap()).unwrap();
        let checksum = plan_checksum(&path);
        dir.pbps(&[
            "apply",
            "--db",
            db,
            "--plan",
            path.to_str().unwrap(),
            "--checksum",
            &checksum,
        ])
    };
    let refused = apply(&p, &recorded, p.db_str());
    assert_ne!(code(&refused), 0);
    assert!(
        stderr(&refused).contains("invalid parent rehearsal on main.items"),
        "{}",
        stderr(&refused)
    );

    // The same record in a SQL Server plan, refused before any connection.
    let other = SqliteProject::new("record1671-mssql");
    std::fs::write(other.root.join("pbps.yml"), "dialect: mssql\n").unwrap();
    let mut server = recorded.clone();
    server.dialect = "mssql".into();
    let unreachable = "Server=tcp:127.0.0.1,1;User Id=nobody;Password=none;Database=none";
    let refused = apply(&other, &server, unreachable);
    assert_ne!(code(&refused), 0);
    assert!(
        stderr(&refused).contains("invalid parent rehearsal on main.items"),
        "{}",
        stderr(&refused)
    );

    // Without the record the plan is the one that was written, and applies.
    let applied = apply(&p, &saved, p.db_str());
    assert_eq!(code(&applied), 0, "{}", stderr(&applied));
}

#[test]
fn init_validates_plans_bootstraps_and_adopts_from_existing_sqlite_db() {
    let ws = TempDir::new("init");
    let proj = ws.join("fresh");

    // 1. `init --dialect sqlite --env local` creates project files and never a database.
    let init = run_pbps(
        &ws.path,
        &[
            "--project",
            proj.to_str().unwrap(),
            "init",
            "--dialect",
            "sqlite",
            "--env",
            "local",
        ],
        &[],
    );
    assert_eq!(code(&init), 0, "{}", stderr(&init));
    let config = std::fs::read_to_string(proj.join("pbps.yml")).unwrap();
    assert!(config.contains("dialect: sqlite"), "{config}");
    assert!(config.contains("LOCAL_CONN"), "{config}");
    assert!(proj.join("schema/.gitkeep").is_file());
    assert!(proj.join(".pbps/ids").is_dir());

    // Validates, plans, and bootstraps via relative path in CWD using env var.
    let validate = run_pbps(
        &ws.path,
        &["--project", proj.to_str().unwrap(), "validate"],
        &[],
    );
    assert_eq!(code(&validate), 0, "{}", stderr(&validate));
    let plan = run_pbps(
        &ws.path,
        &["--project", proj.to_str().unwrap(), "plan"],
        &[],
    );
    assert_eq!(code(&plan), 0, "{}", stderr(&plan));

    let rel_db = "relative.db";
    let abs_db = ws.join(rel_db);
    assert!(!abs_db.exists(), "init must never create a database");

    // Bootstrap without `--create` refuses and creates nothing.
    let missing = run_pbps(
        &ws.path,
        &[
            "--project",
            proj.to_str().unwrap(),
            "bootstrap",
            "--env",
            "local",
        ],
        &[("LOCAL_CONN", rel_db)],
    );
    assert_ne!(code(&missing), 0);
    assert!(
        stderr(&missing).contains("--create"),
        "{}",
        stderr(&missing)
    );
    assert!(
        !abs_db.exists(),
        "bootstrap without --create must not create a file"
    );

    // Bootstrap with `--create` creates the file relative to CWD and succeeds.
    let boot = run_pbps(
        &ws.path,
        &[
            "--project",
            proj.to_str().unwrap(),
            "bootstrap",
            "--env",
            "local",
            "--create",
        ],
        &[("LOCAL_CONN", rel_db)],
    );
    assert_eq!(code(&boot), 0, "{}", stderr(&boot));
    assert!(abs_db.is_file(), "relative path resolves against CWD");

    // Populate a table + view in the database, then test `init --dialect sqlite --from local`.
    exec_sqlite(
        &abs_db,
        "CREATE TABLE main.accounts (id INTEGER PRIMARY KEY NOT NULL, email TEXT NOT NULL);
         CREATE VIEW main.v_accounts AS SELECT id, email FROM main.accounts;",
    );
    let adopted = ws.join("adopted");
    let from = run_pbps(
        &ws.path,
        &[
            "--project",
            adopted.to_str().unwrap(),
            "init",
            "--dialect",
            "sqlite",
            "--from",
            "local",
        ],
        &[("LOCAL_CONN", rel_db)],
    );
    assert_eq!(code(&from), 0, "{}", stderr(&from));
    let adopted_validate = run_pbps(
        &ws.path,
        &["--project", adopted.to_str().unwrap(), "validate"],
        &[],
    );
    assert_eq!(code(&adopted_validate), 0, "{}", stderr(&adopted_validate));
    assert!(
        stdout(&adopted_validate).contains("1 table(s)")
            && stdout(&adopted_validate).contains("1 module(s)"),
        "{}",
        stdout(&adopted_validate)
    );

    // Negative: unknown `--dialect` is refused and lists all supported dialects including sqlite.
    let bad = run_pbps(
        &ws.path,
        &[
            "--project",
            ws.join("bad").to_str().unwrap(),
            "init",
            "--dialect",
            "oracle",
        ],
        &[],
    );
    assert_eq!(code(&bad), 2);
    let err = stderr(&bad);
    for d in pbps_config::DialectName::ALL.iter().map(|d| d.as_str()) {
        assert!(err.contains(d), "expected `{d}` in clap error: {err}");
    }
}

#[test]
fn bootstrap_plan_rehearsal_apply_verify_explain_and_status_end_to_end() {
    let p = SqliteProject::new("lifecycle");
    p.write_schema("main.items.yml", ITEMS_TABLE);
    assert_eq!(code(&p.pbps(&["validate"])), 0);
    assert_eq!(code(&p.pbps(&["plan"])), 0);

    // Negative: bootstrap without `--create` on a missing file refuses and creates nothing.
    let no_create = p.pbps(&["bootstrap", "--db", p.db_str()]);
    assert_eq!(code(&no_create), 1);
    assert!(
        stderr(&no_create).contains("--create"),
        "{}",
        stderr(&no_create)
    );
    assert!(!p.db.exists());

    // Bootstrap with `--create` creates the file and records entry #1.
    let boot = p.pbps(&["bootstrap", "--db", p.db_str(), "--create"]);
    assert_eq!(code(&boot), 0, "{}", stderr(&boot));
    assert!(p.db.is_file());
    assert!(stdout(&boot).contains("entry #1"), "{}", stdout(&boot));

    // Verify clean.
    let verify = p.pbps(&["verify", "--db", p.db_str()]);
    assert_eq!(code(&verify), 0, "{}", stderr(&verify));

    // Add a column and a view, plan with default in-process rehearsal.
    p.write_schema(
        "main.items.yml",
        "\
table: main.items
columns:
  id:
    type: integer
    nullable: false
  name:
    type: text
    nullable: false
  notes:
    type: text
    nullable: true
primary_key: [id]
",
    );
    p.write_schema("main.v_items.yml", ITEMS_VIEW);
    assert_eq!(code(&p.pbps(&["plan"])), 0);
    let plan_file = p.dir.join("add.plan.json");
    let planned = p.pbps(&[
        "plan",
        "--db",
        p.db_str(),
        "--out",
        plan_file.to_str().unwrap(),
    ]);
    assert_eq!(code(&planned), 0, "{}", stderr(&planned));
    assert!(
        stdout(&planned).contains("converged (in-process scratch)"),
        "{}",
        stdout(&planned)
    );

    // `explain` in human and JSON modes shows in-process rehearsal and library version.
    let exp_text = p.pbps(&["explain", "--plan", plan_file.to_str().unwrap()]);
    assert_eq!(code(&exp_text), 0, "{}", stderr(&exp_text));
    assert!(
        stdout(&exp_text).contains("converged (in-process scratch)"),
        "{}",
        stdout(&exp_text)
    );
    let exp_json = p.pbps(&[
        "explain",
        "--plan",
        plan_file.to_str().unwrap(),
        "--format",
        "json",
    ]);
    assert_eq!(code(&exp_json), 0, "{}", stderr(&exp_json));
    let explained: serde_json::Value = serde_json::from_slice(&exp_json.stdout).unwrap();
    assert_eq!(explained["data"]["dialect"], "sqlite");
    assert_eq!(explained["data"]["rehearsal"]["outcome"], "converged");
    assert_eq!(explained["data"]["rehearsal"]["scratch"], "in-process");
    assert!(
        explained["data"]["rehearsal"]["library"]
            .as_str()
            .is_some_and(|lib| lib.starts_with("SQLite ")),
        "{explained}"
    );

    // `--no-rehearse` seals rehearsal off.
    let noreh_file = p.dir.join("noreh.plan.json");
    let noreh = p.pbps(&[
        "plan",
        "--db",
        p.db_str(),
        "--no-rehearse",
        "--out",
        noreh_file.to_str().unwrap(),
    ]);
    assert_eq!(code(&noreh), 0, "{}", stderr(&noreh));
    let noreh_json = p.pbps(&[
        "explain",
        "--plan",
        noreh_file.to_str().unwrap(),
        "--format",
        "json",
    ]);
    assert_eq!(code(&noreh_json), 0, "{}", stderr(&noreh_json));
    let noreh_val: serde_json::Value = serde_json::from_slice(&noreh_json.stdout).unwrap();
    assert_eq!(noreh_val["data"]["rehearsal"]["outcome"], "off");
    assert!(noreh_val["data"]["rehearsal"].get("library").is_none());

    // Negative: wrong checksum is refused by `apply`.
    let bad_chk = "0".repeat(64);
    let bad_apply = p.pbps(&[
        "apply",
        "--db",
        p.db_str(),
        "--plan",
        plan_file.to_str().unwrap(),
        "--checksum",
        &bad_chk,
    ]);
    assert_ne!(code(&bad_apply), 0);

    // Apply with real checksum succeeds and prints preflight floor warning + entry #2.
    let chk = plan_checksum(&plan_file);
    let applied = p.pbps(&[
        "apply",
        "--db",
        p.db_str(),
        "--plan",
        plan_file.to_str().unwrap(),
        "--checksum",
        &chk,
    ]);
    assert_eq!(code(&applied), 0, "{}", stderr(&applied));
    assert!(
        stdout(&applied).contains("entry #2"),
        "{}",
        stdout(&applied)
    );

    // Verify clean after apply, and `status` reports environment ok.
    assert_eq!(code(&p.pbps(&["verify", "--db", p.db_str()])), 0);
    let status = p.pbps_with_env(
        &["status", "--format", "json"],
        &[("LOCAL_CONN", p.db_str())],
    );
    assert_eq!(code(&status), 0, "{}", stderr(&status));
    let status_val: serde_json::Value = serde_json::from_slice(&status.stdout).unwrap();
    let row = &status_val["data"][0];
    assert_eq!(row["environment"], "local", "{status_val}");
    assert_eq!(row["state"], "ok", "{status_val}");

    // Negative: live drift makes `verify` exit 2.
    exec_sqlite(&p.db, "ALTER TABLE main.items ADD COLUMN rogue TEXT;");
    let drifted = p.pbps(&["verify", "--db", p.db_str()]);
    assert_eq!(
        code(&drifted),
        2,
        "expected drift exit 2: {}",
        stderr(&drifted)
    );
}

#[test]
fn rehearsal_refuses_broken_view_and_writes_no_plan() {
    let p = SqliteProject::new("rehearsal-fail");
    p.bootstrap_starter();
    p.write_schema(
        "main.v_broken.yml",
        "view: main.v_broken\ndefinition: |-\n  SELECT id FROM main.does_not_exist\n",
    );
    let plan_file = p.dir.join("broken.plan.json");
    let out = p.pbps(&[
        "plan",
        "--db",
        p.db_str(),
        "--out",
        plan_file.to_str().unwrap(),
    ]);
    assert_ne!(
        code(&out),
        0,
        "rehearsal must refuse view over missing table"
    );
    assert!(
        !plan_file.exists(),
        "failed rehearsal must not write a plan"
    );
    let combined = format!("{}\n{}", stdout(&out), stderr(&out));
    assert!(
        combined.contains("does_not_exist") || combined.contains("rehearsal"),
        "{combined}"
    );
}

#[test]
fn doctor_reports_ready_sqlite_library_and_path_remedy_when_missing() {
    let p = SqliteProject::new("doctor");
    p.bootstrap_starter();

    let ok = p.pbps_with_env(&["doctor", "--env", "local"], &[("LOCAL_CONN", p.db_str())]);
    assert_eq!(
        code(&ok),
        0,
        "stdout={}\nstderr={}",
        stdout(&ok),
        stderr(&ok)
    );
    let out = stdout(&ok);
    assert!(out.contains("library"), "expected library label:\n{out}");
    assert!(out.contains("SQLite "), "{out}");
    assert!(
        !out.contains("fingerprint key"),
        "no PG fingerprint note:\n{out}"
    );
    assert!(
        !out.contains("resolver compatibility"),
        "no resolver noise:\n{out}"
    );

    // Negative: missing file is reported as unreachable with a path remedy, never host/firewall.
    let missing = p.dir.join("missing.db");
    let bad = p.pbps_with_env(
        &["doctor", "--env", "local"],
        &[("LOCAL_CONN", missing.to_str().unwrap())],
    );
    assert_ne!(code(&bad), 0);
    let combined = format!("{}\n{}", stdout(&bad), stderr(&bad));
    assert!(
        !combined.contains("firewall"),
        "server wording leaked:\n{combined}"
    );
    assert!(!missing.exists(), "doctor must never create a missing file");
}

#[test]
fn pull_round_trips_tables_views_indexes_and_refuses_overwrite_without_force() {
    let p = SqliteProject::new("pull");
    p.write_schema(
        "main.items.yml",
        "\
table: main.items
columns:
  id:
    type: integer
    nullable: false
  sku:
    type: text
    nullable: false
primary_key: [id]
indexes:
  idx_items_sku:
    columns: [sku]
    unique: true
",
    );
    p.write_schema(
        "main.v_items.yml",
        "view: main.v_items\ndefinition: |-\n  SELECT id, sku FROM main.items\n",
    );
    assert_eq!(code(&p.pbps(&["plan"])), 0);
    assert_eq!(
        code(&p.pbps(&["bootstrap", "--db", p.db_str(), "--create"])),
        0
    );

    // Pull into a fresh initialized SQLite project.
    let pulled_proj = p.dir.join("pulled");
    assert_eq!(
        code(&run_pbps(
            &p.dir.path,
            &[
                "--project",
                pulled_proj.to_str().unwrap(),
                "init",
                "--dialect",
                "sqlite",
            ],
            &[],
        )),
        0
    );
    let pull = run_pbps(
        &p.dir.path,
        &[
            "--project",
            pulled_proj.to_str().unwrap(),
            "pull",
            "--db",
            p.db_str(),
        ],
        &[],
    );
    assert_eq!(code(&pull), 0, "{}", stderr(&pull));
    assert_eq!(
        code(&run_pbps(
            &p.dir.path,
            &["--project", pulled_proj.to_str().unwrap(), "validate"],
            &[],
        )),
        0
    );

    // Negative: second pull without `--force` refuses because declarations already exist.
    let second = run_pbps(
        &p.dir.path,
        &[
            "--project",
            pulled_proj.to_str().unwrap(),
            "pull",
            "--db",
            p.db_str(),
        ],
        &[],
    );
    assert_ne!(code(&second), 0);
    assert!(stderr(&second).contains("--force"), "{}", stderr(&second));

    // `--force` succeeds; after `baseline`, `plan --db` produces 0 changes (round-trip convergence).
    let forced = run_pbps(
        &p.dir.path,
        &[
            "--project",
            pulled_proj.to_str().unwrap(),
            "pull",
            "--db",
            p.db_str(),
            "--force",
        ],
        &[],
    );
    assert_eq!(code(&forced), 0, "{}", stderr(&forced));
    let adopt_base = run_pbps(
        &p.dir.path,
        &[
            "--project",
            pulled_proj.to_str().unwrap(),
            "baseline",
            "--db",
            p.db_str(),
            "--reason",
            "pulled-roundtrip",
        ],
        &[],
    );
    assert_eq!(code(&adopt_base), 0, "{}", stderr(&adopt_base));
    let plan = run_pbps(
        &p.dir.path,
        &[
            "--project",
            pulled_proj.to_str().unwrap(),
            "plan",
            "--db",
            p.db_str(),
        ],
        &[],
    );
    assert_eq!(code(&plan), 0, "{}", stderr(&plan));
    assert!(stdout(&plan).contains("No changes"), "{}", stdout(&plan));
}

#[test]
fn state_list_show_diff_snapshot_baseline_and_unlock_work_end_to_end() {
    let p = SqliteProject::new("state-unlock");
    p.bootstrap_starter();

    // Evolve once so there are 2 ledger entries.
    p.write_schema(
        "main.items.yml",
        "\
table: main.items
columns:
  id:
    type: integer
    nullable: false
  name:
    type: text
    nullable: false
  tag:
    type: text
    nullable: true
primary_key: [id]
",
    );
    assert_eq!(code(&p.pbps(&["plan"])), 0);
    let plan_file = p.dir.join("evolve.plan.json");
    assert_eq!(
        code(&p.pbps(&[
            "plan",
            "--db",
            p.db_str(),
            "--out",
            plan_file.to_str().unwrap()
        ])),
        0
    );
    let chk = plan_checksum(&plan_file);
    assert_eq!(
        code(&p.pbps(&[
            "apply",
            "--db",
            p.db_str(),
            "--plan",
            plan_file.to_str().unwrap(),
            "--checksum",
            &chk,
        ])),
        0
    );

    // `state list`, `state show 1`, `state diff 1 2`.
    let list = p.pbps(&["state", "list", "--db", p.db_str(), "--format", "json"]);
    assert_eq!(code(&list), 0, "{}", stderr(&list));
    let list_val: serde_json::Value = serde_json::from_slice(&list.stdout).unwrap();
    assert_eq!(list_val["data"]["entries"].as_array().unwrap().len(), 2);

    let show = p.pbps(&["state", "show", "1", "--db", p.db_str(), "--format", "json"]);
    assert_eq!(code(&show), 0, "{}", stderr(&show));
    let show_val: serde_json::Value = serde_json::from_slice(&show.stdout).unwrap();
    assert_eq!(show_val["data"]["entry"]["id"], 1);

    let diff = p.pbps(&["state", "diff", "1", "2", "--db", p.db_str()]);
    assert_eq!(code(&diff), 0, "{}", stderr(&diff));
    assert!(stdout(&diff).contains("tag"), "{}", stdout(&diff));

    // Negative: `state show 999` refuses.
    let missing_entry = p.pbps(&["state", "show", "999", "--db", p.db_str()]);
    assert_ne!(code(&missing_entry), 0);

    // `snapshot` on clean DB succeeds; drifted DB refuses without `--force` and succeeds with it.
    let snap_ok = p.pbps(&["snapshot", "--db", p.db_str()]);
    assert_eq!(code(&snap_ok), 0, "{}", stderr(&snap_ok));
    exec_sqlite(&p.db, "ALTER TABLE main.items ADD COLUMN extra TEXT;");
    let snap_drift = p.pbps(&["snapshot", "--db", p.db_str()]);
    assert_ne!(code(&snap_drift), 0);
    let snap_force = p.pbps(&["snapshot", "--db", p.db_str(), "--force"]);
    assert_eq!(code(&snap_force), 0, "{}", stderr(&snap_force));

    // `baseline --reason` adopts a separate pre-existing SQLite file.
    let adopt_db = p.dir.join("preexisting.db");
    {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let mut conn =
                pbps_db::Conn::create(pbps_db::Driver::Sqlite, adopt_db.to_str().unwrap())
                    .unwrap();
            conn.execute(
                "CREATE TABLE main.items (id INTEGER NOT NULL, name TEXT NOT NULL, tag TEXT, PRIMARY KEY (id));",
            )
            .await
            .unwrap();
        });
    }
    let baseline = p.pbps(&[
        "baseline",
        "--db",
        adopt_db.to_str().unwrap(),
        "--reason",
        "initial-adoption",
    ]);
    assert_eq!(code(&baseline), 0, "{}", stderr(&baseline));
    assert_eq!(
        code(&p.pbps(&["verify", "--db", adopt_db.to_str().unwrap()])),
        0
    );

    // `unlock`: unheld reports not locked; planted lock row is cleared by `unlock`.
    let unlock_idle = p.pbps(&["unlock", "--db", p.db_str()]);
    assert_eq!(code(&unlock_idle), 0, "{}", stderr(&unlock_idle));
    exec_sqlite(
        &p.db,
        "INSERT INTO main.__pbps_lock (id, locked_by, locked_at, proof, token) VALUES (1, 'stuck-holder', '2026-01-01T00:00:00Z', 'row', 'tok-1');",
    );
    let unlock_held = p.pbps(&["unlock", "--db", p.db_str()]);
    assert_eq!(code(&unlock_held), 0, "{}", stderr(&unlock_held));
    assert!(
        stdout(&unlock_held).contains("stuck-holder") || stdout(&unlock_held).contains("Cleared"),
        "{}",
        stdout(&unlock_held)
    );
}

/// The names one query answers, as text.
fn names(db: &Path, sql: &str) -> Vec<String> {
    let file =
        pbps_db::sqlite::Connection::open(db, pbps_db::sqlite::OpenMode::ExistingOnly).unwrap();
    file.query(sql, &[])
        .unwrap()
        .iter()
        .map(|r| r.text(0).unwrap().to_string())
        .collect()
}

fn ledger_tables(db: &Path) -> Vec<String> {
    names(
        db,
        "SELECT name FROM sqlite_schema WHERE type = 'table' \
         AND substr(name, 1, 7) = '__pbps_' ORDER BY name",
    )
}

/// An ORM's push drops the tables it does not know, pbps's ledger among them
/// (#3096, DEC-3096.2). The apply of a plan saved before that is refused before
/// anything writes. It used to take the lock first, which made the ledger's
/// tables again, and then refused as "a ledger but no entries".
#[test]
fn an_apply_on_a_file_whose_ledger_was_dropped_refuses_and_creates_nothing() {
    let p = SqliteProject::new("ledger-dropped");
    p.bootstrap_starter();
    let ledger = ["__pbps_environment", "__pbps_lock", "__pbps_state"];
    assert_eq!(ledger_tables(&p.db), ledger, "the premise");
    let save = |extra: &str, out: &str| {
        p.write_schema(
            "main.items.yml",
            &ITEMS_TABLE.replace(
                "primary_key: [id]\n",
                &format!("{extra}primary_key: [id]\n"),
            ),
        );
        assert_eq!(code(&p.pbps(&["plan"])), 0);
        let plan = p.dir.join(out);
        let made = p.pbps(&["plan", "--db", p.db_str(), "--out", plan.to_str().unwrap()]);
        assert_eq!(code(&made), 0, "{}", stderr(&made));
        let checksum = plan_checksum(&plan);
        (plan, checksum)
    };
    let apply = |plan: &Path, checksum: &str| {
        p.pbps(&[
            "apply",
            "--db",
            p.db_str(),
            "--plan",
            plan.to_str().unwrap(),
            "--checksum",
            checksum,
        ])
    };
    let note = "  note:\n    type: text\n    nullable: true\n";
    let tag = "  tag:\n    type: text\n    nullable: true\n";
    let columns = "SELECT name FROM pragma_table_info('items') ORDER BY name";

    // Negative: the check is whether the recorded state is there, not whether
    // every ledger table is. A file that lost only its lock table still
    // applies, and the lock table is made again as on first use.
    let (plan, checksum) = save(note, "note.plan.json");
    exec_sqlite(&p.db, "DROP TABLE main.__pbps_lock;");
    let applied = apply(&plan, &checksum);
    assert_eq!(code(&applied), 0, "{}", stderr(&applied));
    assert_eq!(ledger_tables(&p.db), ledger);
    assert_eq!(names(&p.db, columns), ["id", "name", "note"]);

    // The whole ledger gone, as an ORM's push leaves it.
    let (plan, checksum) = save(&format!("{note}{tag}"), "tag.plan.json");
    for table in ledger {
        exec_sqlite(&p.db, &format!("DROP TABLE main.{table};"));
    }
    assert!(ledger_tables(&p.db).is_empty(), "the premise");
    let refused = apply(&plan, &checksum);
    assert_eq!(code(&refused), 1, "{}", stderr(&refused));
    let text = stderr(&refused);
    for phrase in [
        "has no pbps ledger",
        "as queried (entry #2)",
        "were removed after the plan was made",
        "not the database the plan was made against",
        "Nothing was changed",
        "pbps baseline",
    ] {
        assert!(text.contains(phrase), "missing {phrase:?} in {text}");
    }
    assert!(!text.contains("has a ledger but no entries"), "{text}");
    assert!(
        ledger_tables(&p.db).is_empty(),
        "the refused apply created ledger tables: {:?}",
        ledger_tables(&p.db)
    );
    assert_eq!(names(&p.db, columns), ["id", "name", "note"]);
}

/// The same for `snapshot` without `--force`: refused on a file with no ledger
/// before the lock, which made the ledger's tables (DEC-3096.2).
#[test]
fn a_snapshot_refused_on_a_file_without_a_ledger_creates_nothing() {
    let p = SqliteProject::new("snapshot-no-ledger");
    p.bootstrap_starter();
    for table in ledger_tables(&p.db) {
        exec_sqlite(&p.db, &format!("DROP TABLE main.{table};"));
    }
    assert!(ledger_tables(&p.db).is_empty(), "the premise");
    let refused = p.pbps(&["snapshot", "--db", p.db_str()]);
    assert_eq!(code(&refused), 1, "{}", stderr(&refused));
    assert!(
        stderr(&refused).contains("pbps has never recorded a state for"),
        "{}",
        stderr(&refused)
    );
    assert!(
        ledger_tables(&p.db).is_empty(),
        "the refused snapshot created ledger tables: {:?}",
        ledger_tables(&p.db)
    );

    // Negative: `--force` records the first state, and so makes the ledger.
    let forced = p.pbps(&["snapshot", "--db", p.db_str(), "--force"]);
    assert_eq!(code(&forced), 0, "{}", stderr(&forced));
    assert_eq!(
        ledger_tables(&p.db),
        ["__pbps_environment", "__pbps_lock", "__pbps_state"]
    );
    let list = p.pbps(&["state", "list", "--db", p.db_str(), "--format", "json"]);
    assert_eq!(code(&list), 0, "{}", stderr(&list));
    let list: serde_json::Value = serde_json::from_slice(&list.stdout).unwrap();
    assert_eq!(
        list["data"]["entries"].as_array().unwrap().len(),
        1,
        "{list}"
    );
}

/// A file that holds declared objects but no ledger is not a new one: its
/// ledger may have been removed, and `baseline` would start the history again
/// without a word. `status`, `doctor`, `plan` and `verify` each say both
/// possibilities (#3096, DEC-3096.3).
#[test]
fn a_file_holding_declared_objects_without_a_ledger_is_named_both_ways() {
    let p = SqliteProject::new("no-ledger-holds");
    p.bootstrap_starter();
    for table in ledger_tables(&p.db) {
        exec_sqlite(&p.db, &format!("DROP TABLE main.{table};"));
    }
    assert!(ledger_tables(&p.db).is_empty(), "the premise");
    // An undeclared table is not counted, and `unmanaged: error` does not turn
    // the question into "could not be read": the read ignores the policy.
    exec_sqlite(
        &p.db,
        "CREATE TABLE main.other (id INTEGER NOT NULL PRIMARY KEY);",
    );
    let config = p.root.join("pbps.yml");
    let mut text = std::fs::read_to_string(&config).unwrap();
    assert!(
        text.ends_with('\n') && !text.contains("unmanaged:"),
        "{text}"
    );
    text.push_str("unmanaged: error\n");
    std::fs::write(&config, text).unwrap();
    let env = [("LOCAL_CONN", p.db_str())];
    let said = |o: &Output| format!("{}{}", stdout(o), stderr(o));
    let both = |text: &str| {
        for phrase in [
            "has no pbps ledger, but holds 1 of the declared object(s): main.items",
            "Either pbps never managed it, or its ledger was removed",
            "pbps baseline --reason ...",
        ] {
            assert!(text.contains(phrase), "missing {phrase:?} in {text}");
        }
        assert!(!text.contains("never recorded a state here"), "{text}");
        assert!(!text.contains("recorded no state here yet"), "{text}");
    };

    both(&said(&p.pbps_with_env(&["status"], &env)));
    let json = p.pbps_with_env(&["status", "--format", "json"], &env);
    let json: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap();
    assert_eq!(json["data"][0]["state"], "uninitialized", "{json}");
    both(&said(&p.pbps_with_env(&["doctor", "--env", "local"], &env)));
    let plan = p.pbps(&["plan", "--db", p.db_str()]);
    assert_eq!(code(&plan), 1, "{}", said(&plan));
    both(&said(&plan));
    // `bootstrap` would refuse a file that holds a declared table.
    assert!(!said(&plan).contains("pbps bootstrap"), "{}", said(&plan));
    let verify = p.pbps(&["verify", "--db", p.db_str()]);
    assert_ne!(code(&verify), 0, "{}", said(&verify));
    both(&said(&verify));
    assert!(
        ledger_tables(&p.db).is_empty(),
        "a reader created ledger tables: {:?}",
        ledger_tables(&p.db)
    );

    // Negative: with the declared table gone too, the file is new, and each
    // keeps the wording of a new database.
    exec_sqlite(&p.db, "DROP TABLE main.items;");
    let new = |o: &Output, phrase: &str| {
        assert!(
            said(o).contains(phrase),
            "missing {phrase:?} in {}",
            said(o)
        );
        assert!(
            !said(o).contains("has no pbps ledger, but holds"),
            "{}",
            said(o)
        );
    };
    new(
        &p.pbps_with_env(&["status"], &env),
        "pbps has never recorded a state here",
    );
    new(
        &p.pbps_with_env(&["doctor", "--env", "local"], &env),
        "pbps has recorded no state here yet",
    );
    new(
        &p.pbps(&["plan", "--db", p.db_str()]),
        "pbps has never recorded a state here",
    );
    new(
        &p.pbps(&["verify", "--db", p.db_str()]),
        "pbps has never recorded a state here",
    );

    // A declaration the identity file does not name yet still counts, by its
    // declared name: the file holding only it is not new either.
    p.write_schema(
        "main.extra.yml",
        "table: main.extra\ncolumns:\n  id:\n    type: integer\n    nullable: false\nprimary_key: [id]\n",
    );
    // The premise: the identity files name `items` and not `extra`.
    let mut ids = String::new();
    let mut dirs = vec![p.root.join(".pbps/ids")];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                dirs.push(path);
            } else {
                ids.push_str(&std::fs::read_to_string(path).unwrap());
            }
        }
    }
    assert!(ids.contains("items") && !ids.contains("extra"), "{ids}");
    exec_sqlite(
        &p.db,
        "CREATE TABLE main.extra (id INTEGER NOT NULL PRIMARY KEY);",
    );
    for o in [
        p.pbps_with_env(&["status"], &env),
        p.pbps_with_env(&["doctor", "--env", "local"], &env),
        p.pbps(&["verify", "--db", p.db_str()]),
    ] {
        assert!(
            said(&o)
                .contains("has no pbps ledger, but holds 1 of the declared object(s): main.extra"),
            "{}",
            said(&o)
        );
    }
    // And so does one the catalog cannot read: SQLite takes a bare identifier
    // as a default, and pbps's reader leaves that table out with a limitation.
    p.write_schema(
        "main.odd.yml",
        "table: main.odd\ncolumns:\n  id:\n    type: integer\n    nullable: false\nprimary_key: [id]\n",
    );
    exec_sqlite(
        &p.db,
        "CREATE TABLE main.odd (id INTEGER NOT NULL PRIMARY KEY, a int DEFAULT foo);",
    );
    for o in [
        p.pbps_with_env(&["status"], &env),
        p.pbps_with_env(&["doctor", "--env", "local"], &env),
        p.pbps(&["verify", "--db", p.db_str()]),
    ] {
        assert!(
            said(&o).contains(
                "has no pbps ledger, but holds 2 of the declared object(s): main.extra, main.odd"
            ),
            "{}",
            said(&o)
        );
    }
    // `plan` never reaches the question: it refuses an identity file that
    // does not name a declaration first, as it always has.
    let plan = p.pbps(&["plan", "--db", p.db_str()]);
    assert!(
        said(&plan).contains("the identity file is out of date"),
        "{}",
        said(&plan)
    );
}

#[test]
fn rename_and_guarded_drop_work_end_to_end_and_refuse_violating_rows() {
    let p = SqliteProject::new("rename-drop");
    p.write_schema(
        "main.items.yml",
        "\
table: main.items
columns:
  id:
    type: integer
    nullable: false
  old_name:
    type: text
    nullable: false
  obsolete:
    type: text
    nullable: true
primary_key: [id]
",
    );
    assert_eq!(code(&p.pbps(&["plan"])), 0);
    assert_eq!(
        code(&p.pbps(&["bootstrap", "--db", p.db_str(), "--create"])),
        0
    );

    // Insert a row that violates the drop requirement (`obsolete IS NULL`).
    exec_sqlite(
        &p.db,
        "INSERT INTO main.items (id, old_name, obsolete) VALUES (1, 'widget', 'still-used');",
    );

    // Step 1: rename `old_name` -> `title` in YAML, then record `rename`.
    p.write_schema(
        "main.items.yml",
        "\
table: main.items
columns:
  id:
    type: integer
    nullable: false
  title:
    type: text
    nullable: false
  obsolete:
    type: text
    nullable: true
primary_key: [id]
",
    );
    let ren = p.pbps(&["rename", "main.items.old_name", "title"]);
    assert_eq!(code(&ren), 0, "rename failed: {}", stderr(&ren));

    // Step 2: remove `obsolete` in YAML, then record `drop --require`.
    p.write_schema(
        "main.items.yml",
        "\
table: main.items
columns:
  id:
    type: integer
    nullable: false
  title:
    type: text
    nullable: false
primary_key: [id]
",
    );
    let drp = p.pbps(&[
        "drop",
        "main.items.obsolete",
        "--reason",
        "column retired",
        "--require",
        "obsolete IS NULL",
        "--db",
        p.db_str(),
    ]);
    assert_eq!(code(&drp), 0, "drop --require failed: {}", stderr(&drp));

    assert_eq!(code(&p.pbps(&["plan"])), 0);
    let plan_file = p.dir.join("ren-drop.plan.json");

    // Negative 1: default in-process rehearsal runs on a page copy holding live rows,
    // so the violating row blocks `plan --db` before any plan file is written.
    let reh_blocked = p.pbps(&[
        "plan",
        "--db",
        p.db_str(),
        "--out",
        plan_file.to_str().unwrap(),
    ]);
    assert_ne!(code(&reh_blocked), 0, "rehearsal must catch violating row");
    assert!(
        stderr(&reh_blocked).contains("obsolete IS NULL")
            && stderr(&reh_blocked).contains("1 row(s)"),
        "{}",
        stderr(&reh_blocked)
    );
    assert!(!plan_file.exists(), "failed rehearsal must not write plan");

    // Clear the violating row so `plan --db` (rehearsed) succeeds.
    exec_sqlite(&p.db, "UPDATE main.items SET obsolete = NULL;");
    let planned = p.pbps(&[
        "plan",
        "--db",
        p.db_str(),
        "--out",
        plan_file.to_str().unwrap(),
    ]);
    assert_eq!(code(&planned), 0, "{}", stderr(&planned));
    let chk = plan_checksum(&plan_file);

    // Negative 2: without `--allow destructive`, apply refuses the drop.
    let denied = p.pbps(&[
        "apply",
        "--db",
        p.db_str(),
        "--plan",
        plan_file.to_str().unwrap(),
        "--checksum",
        &chk,
    ]);
    assert_ne!(code(&denied), 0);

    // Negative 3: a violating row arriving before `apply` still blocks inside apply's tx.
    exec_sqlite(
        &p.db,
        "UPDATE main.items SET obsolete = 'arrived-before-apply';",
    );
    let blocked = p.pbps(&[
        "apply",
        "--db",
        p.db_str(),
        "--plan",
        plan_file.to_str().unwrap(),
        "--checksum",
        &chk,
        "--allow",
        "destructive,rename",
    ]);
    assert_ne!(code(&blocked), 0, "violating row must block guarded drop");
    assert!(
        stderr(&blocked).contains("obsolete IS NULL"),
        "{}",
        stderr(&blocked)
    );

    // Clear the violating value and apply succeeds!
    exec_sqlite(&p.db, "UPDATE main.items SET obsolete = NULL;");
    let ok = p.pbps(&[
        "apply",
        "--db",
        p.db_str(),
        "--plan",
        plan_file.to_str().unwrap(),
        "--checksum",
        &chk,
        "--allow",
        "destructive,rename",
    ]);
    assert_eq!(code(&ok), 0, "{}", stderr(&ok));
    assert_eq!(code(&p.pbps(&["verify", "--db", p.db_str()])), 0);

    // Table rename end-to-end: update YAML first, then record `rename-table`.
    p.remove_schema("main.items.yml");
    p.write_schema(
        "main.products.yml",
        "\
table: main.products
columns:
  id:
    type: integer
    nullable: false
  title:
    type: text
    nullable: false
primary_key: [id]
",
    );
    let ren_tbl = p.pbps(&["rename-table", "main.items", "main.products"]);
    assert_eq!(
        code(&ren_tbl),
        0,
        "rename-table failed: {}",
        stderr(&ren_tbl)
    );
    assert_eq!(code(&p.pbps(&["plan"])), 0);
    let ren_plan = p.dir.join("ren-table.plan.json");
    assert_eq!(
        code(&p.pbps(&[
            "plan",
            "--db",
            p.db_str(),
            "--out",
            ren_plan.to_str().unwrap(),
        ])),
        0
    );
    let ren_chk = plan_checksum(&ren_plan);
    let ren_apply = p.pbps(&[
        "apply",
        "--db",
        p.db_str(),
        "--plan",
        ren_plan.to_str().unwrap(),
        "--checksum",
        &ren_chk,
        "--allow",
        "rename",
    ]);
    assert_eq!(code(&ren_apply), 0, "{}", stderr(&ren_apply));
    assert_eq!(code(&p.pbps(&["verify", "--db", p.db_str()])), 0);
}

/// `main.items` with `name` retyped, which no statement of SQLite's does.
const ITEMS_RETYPED: &str = "\
table: main.items
columns:
  id:
    type: integer
    nullable: false
  name:
    type: integer
    nullable: false
primary_key: [id]
";

const ITEMS_TRIGGER: &str = "\
trigger: main.items_audit
on: main.items
definition: AFTER INSERT ON items BEGIN SELECT 1; END
";

/// The starter file with two rows, one of them a number held as text.
fn starter_with_rows(tag: &str) -> SqliteProject {
    let p = SqliteProject::new(tag);
    p.bootstrap_starter();
    exec_sqlite(&p.db, "INSERT INTO items VALUES (1, '7'), (2, 'x')");
    p
}

#[test]
fn a_retype_is_planned_as_a_table_rebuild_and_applied() {
    let p = starter_with_rows("rebuild-retype");
    p.write_schema("main.items.yml", ITEMS_RETYPED);
    let (plan, said) = planned(&p, "retype.plan.json", &[]);
    assert!(said.contains("rebuild table main.items"), "{said}");
    let line = "(done by the rebuild above; the table rebuild converts each value by the column's \
                new type affinity, and nothing checks the result)";
    assert!(said.contains(line), "{said}");
    assert!(said.contains("nothing checks the result"), "{said}");
    let explained = p.pbps(&["explain", "--plan", plan.to_str().unwrap()]);
    assert!(stdout(&explained).contains(line), "{}", stdout(&explained));

    let gated = apply_saved(&p, &plan, "");
    assert_ne!(code(&gated), 0, "a rebuild needs its --allow");
    applies_and_settles(&p, &plan, "narrowing,table-rebuild");
    assert_eq!(
        names(
            &p.db,
            "SELECT id || ':' || name || ':' || typeof(name) FROM items ORDER BY id"
        ),
        ["1:7:integer", "2:x:text"]
    );
}

const PARTS_INDEXED: &str = "indexes:\n  parts_name: {columns: [name]}\n";
const KID_OF_PARTS: &str =
    "foreign_keys:\n  kid_part:\n    columns: [part]\n    references: main.parts(id)\n";

/// `main.parts` with an index, a trigger and a child's key to it, and rows
/// whose rowids are their own.
fn parts_with_a_child(tag: &str) -> SqliteProject {
    let p = SqliteProject::new(tag);
    p.write_schema(
        "main.parts_audit.yml",
        "trigger: main.parts_audit\non: main.parts\ndefinition: AFTER INSERT ON parts BEGIN SELECT 1; END\n",
    );
    declare(&p, &parts("varchar(10)"), &[]);
    assert_eq!(code(&p.pbps(&["plan"])), 0);
    let boot = p.pbps(&["bootstrap", "--db", p.db_str(), "--create"]);
    assert_eq!(code(&boot), 0, "{}", stderr(&boot));
    exec_sqlite(
        &p.db,
        "INSERT INTO parts VALUES (7, 'seven'), (3, 'three'); INSERT INTO kid VALUES (1, 7)",
    );
    p
}

fn parts(name: &str) -> [(&'static str, &'static str, &'static str); 2] {
    let columns = match name {
        "varchar(10)" => "  name: {type: varchar(10)}\n",
        "text" => "  name: {type: text}\n",
        "integer" => "  name: {type: integer}\n",
        other => panic!("{other}"),
    };
    [
        ("parts", columns, PARTS_INDEXED),
        ("kid", "  part: {type: integer}\n", KID_OF_PARTS),
    ]
}

/// The stored text of `table`, and the counter of the schema's changes.
fn stored(db: &Path, table: &str) -> (Vec<String>, Vec<String>) {
    (
        names(
            db,
            &format!("SELECT sql FROM sqlite_schema WHERE name = '{table}'"),
        ),
        names(db, "SELECT schema_version || '' FROM pragma_schema_version"),
    )
}

/// A retype within one affinity edits the stored text: no row is written, and
/// the index, the trigger and the key to the table stand, which would each
/// refuse or be lost in a rebuild.
#[test]
fn a_retype_that_moves_no_value_edits_the_stored_text_and_rewrites_no_row() {
    let p = parts_with_a_child("edit-retype");
    let others = "SELECT sql FROM sqlite_schema WHERE name <> 'parts' AND name NOT LIKE '__pbps%' \
                  ORDER BY name";
    let rows = "SELECT rowid || ':' || name FROM parts ORDER BY rowid";
    let (before, held, cookie) = (
        names(&p.db, others),
        names(&p.db, rows),
        stored(&p.db, "parts").1,
    );
    declare(&p, &parts("text"), &[]);

    let (plan, said) = planned(&p, "edit.plan.json", &[]);
    let line = "~ edit the stored types of main.parts: name varchar(10) -> text (no row is \
                rewritten)";
    assert!(said.contains(line), "{said}");
    assert!(said.contains("[schema-text]"), "{said}");
    assert!(!said.contains("rebuild table"), "{said}");
    let explained = p.pbps(&["explain", "--plan", plan.to_str().unwrap()]);
    assert!(stdout(&explained).contains(line), "{}", stdout(&explained));
    let staged = p.pbps(&["plan", "--db", p.db_str(), "--staged"]);
    assert_ne!(code(&staged), 0);
    assert!(
        stderr(&staged).contains("transactional"),
        "{}",
        stderr(&staged)
    );

    let gated = apply_saved(&p, &plan, "");
    assert_ne!(code(&gated), 0, "the edit needs its --allow");
    assert!(stderr(&gated).contains("schema-text"), "{}", stderr(&gated));
    applies_and_settles(&p, &plan, "schema-text");

    assert_eq!(names(&p.db, rows), held);
    assert_eq!(names(&p.db, others), before);
    assert_ne!(
        stored(&p.db, "parts").1,
        cookie,
        "other connections read again"
    );
    let now = &stored(&p.db, "parts").0[0];
    assert!(now.contains("text") && !now.contains("varchar"), "{now}");
    assert_eq!(names(&p.db, "PRAGMA integrity_check"), ["ok"]);
    assert!(names(&p.db, "SELECT \"table\" FROM pragma_foreign_key_check").is_empty());
}

/// A `depends_on` line that puts an edited column after a new index is followed
/// by the plan and by its statements: the edit of the first table stays before
/// the index, the other comes after it, and each is an edit of its own (#3485).
#[test]
fn an_edit_a_line_puts_after_an_index_is_planned_and_applied_after_it() {
    let p = SqliteProject::new("edit-ordered-apart");
    let x = |ty: &str| format!("  x: {{type: {ty}}}\n");
    let k = "  k: {type: integer}\n";
    let declared = |ty: &str, indexes: &str| {
        let x = x(ty);
        declare(&p, &[("a", &x, ""), ("b", &x, ""), ("c", k, indexes)], &[]);
    };
    declared("varchar(10)", "");
    assert_eq!(code(&p.pbps(&["plan"])), 0);
    let boot = p.pbps(&["bootstrap", "--db", p.db_str(), "--create"]);
    assert_eq!(code(&boot), 0, "{}", stderr(&boot));

    declared("text", "indexes:\n  c_k: {columns: [k]}\n");
    let b = p.root.join("schema/main.b.yml");
    let annotated = std::fs::read_to_string(&b).unwrap().replace(
        "columns:\n",
        "depends_on:\n  \"column::main.b.x\": [\"index::main.c.c_k\"]\ncolumns:\n",
    );
    std::fs::write(&b, annotated).unwrap();

    let (plan, _) = planned(&p, "apart.plan.json", &[]);
    let json: serde_json::Value = serde_json::from_slice(&std::fs::read(&plan).unwrap()).unwrap();
    let steps: Vec<_> = json["changes"]["changes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| (c["op"].as_str().unwrap(), c["name"].as_str().unwrap()))
        .collect();
    assert_eq!(
        steps,
        [
            ("edit_stored_types", "main.a"),
            ("add_index", "c_k"),
            ("edit_stored_types", "main.b"),
        ]
    );
    // Five statements an edit, and the index between them.
    let explained = stdout(&p.pbps(&["explain", "--plan", plan.to_str().unwrap()]));
    assert!(explained.contains("11 statement(s)"), "{explained}");

    applies_and_settles(&p, &plan, "schema-text");
    for table in ["a", "b"] {
        let now = &stored(&p.db, table).0[0];
        assert!(now.contains("text") && !now.contains("varchar"), "{now}");
    }
}

/// An object named like a pragma's table-valued function answers in its place
/// in a `FROM` (DEC-2994.1): the edit asks the statements, and is not refused
/// for what the database holds.
#[test]
fn an_edit_is_not_shadowed_by_tables_named_like_pragma_functions() {
    let p = parts_with_a_child("edit-shadowed");
    exec_sqlite(
        &p.db,
        "CREATE TABLE pragma_table_xinfo (name, type); \
         CREATE TABLE pragma_quick_check (quick_check); \
         CREATE TABLE pragma_writable_schema (writable_schema)",
    );
    declare(&p, &parts("text"), &[]);
    let (plan, _) = planned(&p, "edit.plan.json", &[]);
    applies_and_settles(&p, &plan, "schema-text");
    let now = &stored(&p.db, "parts").0[0];
    assert!(!now.contains("varchar"), "{now}");
}

/// What fails after the write leaves the text and the counter as they were, and
/// a text that moved since planning is not written over.
#[test]
fn an_edit_that_cannot_finish_leaves_the_stored_text_as_it_was() {
    let p = parts_with_a_child("edit-undone");
    declare(&p, &parts("text"), &[]);
    let (plan, _) = planned(&p, "edit.plan.json", &[]);

    // A comment in the text is nothing the model holds, so no drift is seen.
    let text = stored(&p.db, "parts").0[0].replace("CREATE TABLE", "CREATE /* kept */ TABLE");
    exec_sqlite(
        &p.db,
        &format!(
            "PRAGMA writable_schema = ON; UPDATE sqlite_schema SET sql = '{}' WHERE name = \
             'parts'; PRAGMA writable_schema = RESET",
            text.replace('\'', "''")
        ),
    );
    let before = stored(&p.db, "parts");
    let refused = apply_saved(&p, &plan, "schema-text");
    assert_ne!(code(&refused), 0);
    assert!(
        stderr(&refused).contains("not the one the plan was made against"),
        "{}",
        stderr(&refused)
    );
    assert_eq!(stored(&p.db, "parts"), before);

    // Planned again over the text as it stands, with a row only a scan finds.
    exec_sqlite(
        &p.db,
        "CREATE TABLE IF NOT EXISTS probe (x); DROP TABLE probe; PRAGMA ignore_check_constraints = ON; \
         UPDATE parts SET name = NULL WHERE 0",
    );
    let (plan, _) = planned(&p, "again.plan.json", &[]);
    applies_and_settles(&p, &plan, "schema-text");
    assert!(stored(&p.db, "parts").0[0].contains("/* kept */"));
}

/// A row the table's own check refuses, written around it: the last statement's
/// scan fails after the text was written.
#[test]
fn an_edit_whose_scan_fails_is_rolled_back() {
    let columns = |ty: &str| format!("  n: {{type: {ty}}}\n");
    let rest = "checks:\n  positive: {expression: n > 0}\n";
    let p = built_from("edit-scan", &[("t", &columns("int"), rest)]);
    exec_sqlite(
        &p.db,
        "PRAGMA ignore_check_constraints = ON; INSERT INTO t VALUES (1, -1); \
         PRAGMA ignore_check_constraints = OFF",
    );
    let before = stored(&p.db, "t");
    declare(&p, &[("t", &columns("bigint"), rest)], &[]);
    // The rehearsal asks the same checks of its copy.
    let (rc, said, wrote) = plan_db(&p, "rehearsed.plan.json");
    assert_ne!(rc, 0, "{said}");
    assert!(said.contains("quick_check") && !wrote, "{said}");
    assert_eq!(stored(&p.db, "t"), before);
    let (plan, _) = planned(&p, "edit.plan.json", &["--no-rehearse"]);
    let refused = apply_saved(&p, &plan, "schema-text");
    assert_ne!(code(&refused), 0);
    assert!(
        stderr(&refused).contains("quick_check"),
        "{}",
        stderr(&refused)
    );
    assert_eq!(stored(&p.db, "t"), before);
    assert_eq!(
        names(
            &p.db,
            "SELECT type FROM pragma_table_xinfo('t') WHERE name = 'n'"
        ),
        ["INT"]
    );
}

/// A key no longer holds a table from a rebuild (DEC-2950.43): where another
/// table of the plan needs one, the keyed table's retype is rebuilt with it, and
/// the trigger it holds is written again with it (DEC-2950.44). Negative: the
/// words of the old refusals are gone.
#[test]
fn a_keyed_table_retyped_beside_a_rebuild_is_rebuilt_with_its_trigger() {
    let p = parts_with_a_child("edit-beside");
    declare(&p, &parts("text"), &[]);
    let other = [("other", "  v: {type: text}\n", "")];
    declare(&p, &other, &[]);
    assert_eq!(code(&p.pbps(&["plan"])), 0);
    let (plan, _) = planned(&p, "first.plan.json", &[]);
    applies_and_settles(&p, &plan, "schema-text");

    // The other table's rebuild takes the edit away from this one's retype.
    declare(&p, &parts("varchar(10)"), &[]);
    declare(&p, &[("other", "  v: {type: integer}\n", "")], &[]);
    let (rc, said, wrote) = plan_db(&p, "both.plan.json");
    assert_eq!(rc, 0, "{said}");
    assert!(wrote, "{said}");
    assert!(said.contains("trigger `parts_audit`"), "{said}");
    assert!(
        !said.contains("not built yet")
            && !said.contains("need no rebuild")
            && !said.contains("does not restore yet"),
        "{said}"
    );
}

#[test]
fn a_strict_table_or_a_generated_column_is_refused_before_any_plan() {
    for (tag, made, named) in [
        (
            "edit-strict",
            "CREATE TABLE t (id integer NOT NULL, n int, PRIMARY KEY (id)) STRICT",
            "STRICT",
        ),
        (
            "edit-generated",
            "CREATE TABLE t (id integer NOT NULL, n int AS (id), PRIMARY KEY (id))",
            "generated",
        ),
    ] {
        let p = built_from(tag, &[("t", "  n: {type: int}\n", "")]);
        let before = "SELECT sql FROM sqlite_schema WHERE name = 't'";
        exec_sqlite(&p.db, &format!("DROP TABLE t; {made}"));
        let held = names(&p.db, before);
        declare(&p, &[("t", "  n: {type: integer}\n", "")], &[]);
        let (rc, said, wrote) = plan_db(&p, "kept.plan.json");
        assert_ne!(rc, 0, "{said}");
        assert!(!wrote, "{said}");
        assert!(!said.contains("edit the stored types"), "{said}");
        assert!(said.contains(named), "{named}: {said}");
        assert_eq!(names(&p.db, before), held);
    }
}

/// An offline plan reads no database, so it cannot say what a rebuild writes
/// back, and names where one is planned instead. Negative: a change SQLite does
/// in place is planned offline as before.
#[test]
fn an_offline_plan_refuses_a_change_that_needs_a_rebuild() {
    let p = starter_with_rows("rebuild-offline");
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .current_dir(&p.root)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {}", stderr(&out));
    };
    git(&["init", "-q"]);
    git(&["add", "-A"]);
    git(&["commit", "-q", "-m", "baseline"]);

    let index = "indexes:\n  ix_name: {columns: [name]}\n";
    p.write_schema("main.items.yml", &format!("{ITEMS_TABLE}{index}"));
    let in_place = p.pbps(&["plan"]);
    assert_eq!(code(&in_place), 0, "{}", stderr(&in_place));

    p.write_schema("main.items.yml", &format!("{ITEMS_RETYPED}{index}"));
    let preview = p.dir.join("preview.plan.json");
    let out = p.pbps(&["plan", "--out", preview.to_str().unwrap()]);
    let said = format!("{}\n{}", stdout(&out), stderr(&out));
    assert_ne!(code(&out), 0, "{said}");
    assert!(
        said.contains(
            "a table rebuild is planned only against a database, and this plan needs one of \
             `main.items` (alter column type): run `pbps plan --db` (or `--env`)"
        ),
        "{said}"
    );
    assert!(!preview.exists(), "no preview that could not be applied");
    let out = p.pbps(&["plan", "--format", "json"]);
    assert_ne!(code(&out), 0);
    assert!(
        stdout(&out).contains("plan.rebuild-offline"),
        "{}",
        stdout(&out)
    );
    // The same project plans it against the database.
    let (rc, said, wrote) = {
        let file = p.dir.join("connected.plan.json");
        let out = p.pbps(&["plan", "--db", p.db_str(), "--out", file.to_str().unwrap()]);
        let said = format!("{}\n{}", stdout(&out), stderr(&out));
        (code(&out), said, file.exists())
    };
    assert_eq!(rc, 0, "{said}");
    assert!(wrote && said.contains("rebuild table main.items"), "{said}");
}

/// The rebuild drops the table and its triggers with it, and writes again each
/// one the plan leaves standing from the text the database stores, so the
/// trigger is there afterwards, byte for byte (DEC-2950.44). One the
/// plan drops first is dropped and not written again; a change in place of the
/// same table does not ask.
#[test]
fn a_trigger_is_written_again_by_a_rebuild_and_not_when_the_plan_drops_it() {
    let p = SqliteProject::new("rebuild-trigger");
    p.write_schema("main.items_audit.yml", ITEMS_TRIGGER);
    p.bootstrap_starter();

    p.write_schema(
        "main.items.yml",
        &ITEMS_TABLE.replace("primary_key:", "  note:\n    type: text\nprimary_key:"),
    );
    let (plan, said) = {
        assert_eq!(code(&p.pbps(&["plan"])), 0);
        planned(&p, "in-place.plan.json", &[])
    };
    assert!(!said.contains("rebuild table"), "{said}");
    applies_and_settles(&p, &plan, "");

    let trigger = "SELECT sql FROM sqlite_schema WHERE type = 'trigger' AND name = 'items_audit'";
    let held = names(&p.db, trigger);
    assert_eq!(held.len(), 1);
    let retyped = ITEMS_RETYPED.replace("primary_key:", "  note:\n    type: text\nprimary_key:");
    p.write_schema("main.items.yml", &retyped);
    let (rc, said, wrote) = plan_db(&p, "kept.plan.json");
    assert_eq!(rc, 0, "{said}");
    assert!(wrote && said.contains("rebuild table main.items"), "{said}");
    assert!(
        said.contains("written again from their stored text: trigger `items_audit`"),
        "{said}"
    );
    applies_and_settles(
        &p,
        &p.dir.join("kept.plan.json"),
        "destructive,narrowing,table-rebuild",
    );
    assert_eq!(names(&p.db, trigger), held, "the stored text is the same");

    // Negative: the plan that drops the trigger writes it again no more.
    p.remove_schema("main.items_audit.yml");
    let dropped = ITEMS_TABLE.replace("primary_key:", "  note:\n    type: text\nprimary_key:");
    p.write_schema("main.items.yml", &dropped);
    let (rc, said, _) = plan_db(&p, "dropped.plan.json");
    assert_eq!(rc, 0, "{said}");
    assert!(
        !said.contains("written again from their stored text"),
        "{said}"
    );
}

/// Tripwire for #2950 item D, index half: an index the reader leaves out (an
/// expression as a key, a collation on a key) makes the whole file a partial
/// schema, and `plan --db` refuses it before any plan is made, so no command
/// reaches a rebuild of a table that holds one. When this refusal is lifted, the
/// rebuild must restate such an index from its stored text (DEC-2950.44), and
/// this test is where that shows. Negative: an index the reader holds is planned.
#[test]
fn an_index_the_reader_leaves_out_refuses_the_plan_before_any_rebuild() {
    for (what, index, reason) in [
        (
            "expression",
            "CREATE INDEX items_lower ON items(lower(name))",
            "index `items_lower` is left out: it has an expression as a key, which is not read",
        ),
        (
            "collation",
            "CREATE INDEX items_nocase ON items(name COLLATE NOCASE)",
            "index `items_nocase` is left out: its key `name` has the collation `NOCASE`",
        ),
    ] {
        let p = starter_with_rows(&format!("rebuild-left-out-{what}"));
        exec_sqlite(&p.db, index);
        p.write_schema("main.items.yml", ITEMS_RETYPED);
        let (rc, said, wrote) = plan_db(&p, "leftout.plan.json");
        assert_ne!(rc, 0, "{what}: {said}");
        assert!(!wrote, "{what}: {said}");
        assert!(
            said.contains("cannot be represented")
                && said.contains("Refusing to compare, plan from, or record a partial schema")
                && said.contains(reason),
            "{what}: {said}"
        );
    }
    let p = starter_with_rows("rebuild-left-out-none");
    exec_sqlite(&p.db, "CREATE INDEX items_name ON items(name)");
    p.write_schema("main.items.yml", ITEMS_RETYPED);
    let (_, said, _) = plan_db(&p, "held.plan.json");
    assert!(!said.contains("partial schema"), "{said}");
}

/// A trigger no declaration holds, on a rebuilt table, is written again from the
/// text the database stores: the plan lists it, the database holds it as it was,
/// and it still fires (DEC-2950.44). An index the reader leaves out never gets
/// here: a file that has one is refused before any plan is made, so those are
/// pinned where the plan is read, in `pbps-sqlite`. Negative: a plan that
/// rebuilds nothing says nothing of the kind.
#[test]
fn indexes_and_triggers_nothing_declares_survive_a_rebuild_and_the_plan_lists_them() {
    let p = starter_with_rows("rebuild-restated");
    exec_sqlite(
        &p.db,
        "CREATE TABLE audit(v text); \
         CREATE TRIGGER items_t AFTER INSERT ON items BEGIN INSERT INTO audit VALUES (new.name); END",
    );
    let own = "SELECT name || ': ' || sql FROM sqlite_schema WHERE name = 'items_t'";
    let held = names(&p.db, own);
    assert_eq!(held.len(), 1);
    p.write_schema("main.items.yml", ITEMS_RETYPED);
    let (rc, said, wrote) = plan_db(&p, "restated.plan.json");
    assert_eq!(rc, 0, "{said}");
    assert!(wrote, "{said}");
    assert!(
        said.contains(
            "written again from their stored text: trigger `items_t`; before the commit every \
             insert, update and delete of every table is compiled again, and a plan that leaves \
             one failing that compiled before is refused"
        ),
        "{said}"
    );
    let applied = apply_saved(
        &p,
        &p.dir.join("restated.plan.json"),
        "destructive,narrowing,table-rebuild",
    );
    assert_eq!(
        code(&applied),
        0,
        "{}{}",
        stdout(&applied),
        stderr(&applied)
    );
    assert_eq!(names(&p.db, own), held, "each is stored as it was");
    exec_sqlite(&p.db, "INSERT INTO items VALUES (3, 4)");
    assert_eq!(names(&p.db, "SELECT v FROM audit"), ["4"]);

    // Negative: nothing is rebuilt, so nothing is written again.
    let q = starter_with_rows("rebuild-restated-none");
    exec_sqlite(
        &q.db,
        "CREATE TRIGGER items_t AFTER INSERT ON items BEGIN SELECT 1; END",
    );
    let (_, said) = {
        assert_eq!(code(&q.pbps(&["plan"])), 0);
        planned(&q, "none.plan.json", &[])
    };
    assert!(!said.contains("written again"), "{said}");
}

/// A column an index the model does not hold names, dropped in the plan, is
/// refused in the engine's words, which name the index; the database is as it was.
#[test]
fn a_plan_that_drops_the_column_an_undeclared_index_names_is_refused_by_the_index() {
    let p = starter_with_rows("rebuild-restated-drop");
    exec_sqlite(
        &p.db,
        "ALTER TABLE items ADD COLUMN note text; \
         CREATE INDEX items_note ON items(lower(note))",
    );
    p.write_schema("main.items.yml", ITEMS_RETYPED);
    let (rc, said, wrote) = plan_db(&p, "dropcol.plan.json");
    assert_ne!(rc, 0, "{said}");
    assert!(!wrote, "{said}");
    assert!(said.contains("items_note"), "{said}");
    assert_eq!(
        names(&p.db, "SELECT name FROM pragma_table_info('items')"),
        ["id", "name", "note"]
    );
}

/// A table renamed in the plan that holds a trigger the rebuild would write
/// again is refused: the engine rewrites the stored text at the rename, in a
/// quoting that cannot be predicted. Two plans do it. Negative: the same
/// table with no such object is rebuilt under its new name.
#[test]
fn a_renamed_table_that_holds_a_restated_object_is_refused_and_one_without_is_not() {
    let rename = |p: &SqliteProject| {
        committed(p);
        p.remove_schema("main.items.yml");
        p.write_schema(
            "main.things.yml",
            &ITEMS_RETYPED.replace("main.items", "main.things"),
        );
        let out = p.pbps(&["intent", "--rename-table", "main.items", "main.things"]);
        assert_eq!(code(&out), 0, "{}", stderr(&out));
        p.pbps(&["plan"]);
        let file = p.dir.join("renamed.plan.json");
        p.pbps(&["plan", "--db", p.db_str(), "--out", file.to_str().unwrap()])
    };
    let p = starter_with_rows("rebuild-restated-rename");
    exec_sqlite(
        &p.db,
        "CREATE TRIGGER items_t AFTER INSERT ON items BEGIN SELECT 1; END",
    );
    let out = rename(&p);
    let said = format!("{}{}", stdout(&out), stderr(&out));
    assert_ne!(code(&out), 0, "{said}");
    assert!(
        said.contains("the plan renames the table and it holds trigger `items_t`")
            && said.contains("rename it in one plan and rebuild it in the next"),
        "{said}"
    );
    let q = starter_with_rows("rebuild-restated-rename-none");
    let out = rename(&q);
    assert_eq!(code(&out), 0, "{}{}", stdout(&out), stderr(&out));
}

/// A key to the table, one the model holds and one it does not, refuses nothing
/// (DEC-2950.43); a table over the row cap refuses by name while the plan is
/// made.
#[test]
fn a_rebuild_is_refused_over_the_row_cap_and_not_for_a_key_to_the_table() {
    let p = starter_with_rows("rebuild-refused");
    exec_sqlite(
        &p.db,
        "CREATE TABLE kid (item integer REFERENCES items(id) DEFERRABLE INITIALLY DEFERRED)",
    );
    p.write_schema("main.items.yml", ITEMS_RETYPED);
    let (rc, said, wrote) = plan_db(&p, "key.plan.json");
    assert_eq!(rc, 0, "{said}");
    assert!(wrote && !said.contains("not built yet"), "{said}");

    exec_sqlite(
        &p.db,
        "DROP TABLE kid; \
         WITH RECURSIVE n(i) AS (SELECT 3 UNION ALL SELECT i + 1 FROM n WHERE i <= 1000000) \
         INSERT INTO items SELECT i, 'x' FROM n",
    );
    let (rc, said, wrote) = plan_db(&p, "rows.plan.json");
    assert_ne!(rc, 0, "{said}");
    assert!(said.contains("1000001 rows") && !wrote, "{said}");
}

/// `change.narrowing-on-data` set to `error` stops each way a column becomes the
/// rowid, a retype or not, and the rebuild's line says which and what the copy
/// refuses. Negative: giving the rowid up is planned under the same rule, and its
/// line refuses nothing.
#[test]
fn the_narrowing_rule_stops_every_way_a_column_becomes_the_rowid() {
    let table = |ty: &str, key: &str| {
        let key = if key.is_empty() {
            String::new()
        } else {
            format!("primary_key: [{key}]\n")
        };
        format!(
            "table: main.t\ncolumns:\n  k: {{type: {ty}, nullable: false}}\n  \
             j: {{type: integer, nullable: false}}\n{key}"
        )
    };
    let takes =
        |c: &str| format!("{c} becomes the rowid, so each row's rowid is replaced by its value");
    let gives = |c: &str| format!("{c} stops being the rowid, so it no longer numbers a new row");
    for (tag, was, now, lines, stopped) in [
        (
            "retype",
            ("int", "k"),
            ("integer", "k"),
            vec![takes("k")],
            true,
        ),
        (
            "from-text",
            ("text", "k"),
            ("integer", "k"),
            vec![takes("k")],
            true,
        ),
        (
            "spelling",
            ("integer(5)", "k"),
            ("integer", "k"),
            vec![takes("k")],
            true,
        ),
        (
            "key",
            ("integer", ""),
            ("integer", "k"),
            vec![takes("k")],
            true,
        ),
        (
            "moved",
            ("integer", "k"),
            ("integer", "j"),
            vec![takes("j"), gives("k")],
            true,
        ),
        (
            "out",
            ("integer", "k"),
            ("int", "k"),
            vec![gives("k")],
            false,
        ),
        (
            "unkeyed",
            ("integer", "k"),
            ("integer", ""),
            vec![gives("k")],
            false,
        ),
    ] {
        let p = SqliteProject::new(&format!("rowid-{tag}"));
        p.write_schema("main.t.yml", &table(was.0, was.1));
        assert_eq!(code(&p.pbps(&["plan"])), 0);
        let boot = p.pbps(&["bootstrap", "--db", p.db_str(), "--create"]);
        assert_eq!(code(&boot), 0, "{}", stderr(&boot));
        exec_sqlite(&p.db, "INSERT INTO t VALUES (50, 3)");
        p.write_schema("main.t.yml", &table(now.0, now.1));
        let (_, said) = planned(&p, "noted.plan.json", &[]);
        for line in &lines {
            assert!(said.contains(line), "{tag}: {said}");
        }
        // On the rebuild's own line: a change of the key alone has no retype
        // beside it to say so.
        let rebuild = said
            .lines()
            .find(|line| line.contains("~ rebuild table main.t"))
            .unwrap_or_else(|| panic!("{tag}: {said}"));
        assert_eq!(
            rebuild.contains("the rebuild refuses a NULL or a value that is no integer"),
            stopped,
            "{tag}: {said}"
        );
        assert_eq!(
            said.contains("[narrowing, table-rebuild]"),
            stopped,
            "{tag}: {said}"
        );
        assert!(
            !(stopped && said.contains("no stored value changes")),
            "{tag}: {said}"
        );
        // Its retype says what the copy checks, not that nothing does.
        assert!(
            !(stopped && said.contains("type affinity")),
            "{tag}: {said}"
        );
        assert!(
            tag != "from-text"
                || said.contains(
                    "(done by the rebuild above; the table rebuild converts the column's value to \
                     an integer"
                ),
            "{tag}: {said}"
        );
        std::fs::write(
            p.root.join("pbps.yml"),
            "dialect: sqlite\npolicies:\n  rules:\n    change.narrowing-on-data: error\n",
        )
        .unwrap();
        let file = p.dir.join("ruled.plan.json");
        let out = p.pbps(&["plan", "--db", p.db_str(), "--out", file.to_str().unwrap()]);
        let said = format!("{}\n{}", stdout(&out), stderr(&out));
        assert_eq!(code(&out) != 0, stopped, "{tag}: {said}");
        assert_eq!(!file.exists(), stopped, "{tag}: {said}");
        assert_eq!(
            said.contains("k: becomes the rowid of its table"),
            stopped && tag != "moved",
            "{tag}: {said}"
        );
        assert!(!said.contains("nothing checks the result"), "{tag}: {said}");
    }
}

/// A project whose table `old` is older than `young`, both of one `text` column,
/// with the indexes each is given, deployed.
fn two_tables(tag: &str, old: &[&str], young: &[&str]) -> SqliteProject {
    let p = SqliteProject::new(tag);
    p.write_schema("main.old.yml", &indexed("old", "text", old));
    assert_eq!(code(&p.pbps(&["plan"])), 0);
    let boot = p.pbps(&["bootstrap", "--db", p.db_str(), "--create"]);
    assert_eq!(code(&boot), 0, "{}", stderr(&boot));
    p.write_schema("main.young.yml", &indexed("young", "text", young));
    assert_eq!(code(&p.pbps(&["plan"])), 0);
    let (plan, _) = planned(&p, "young.plan.json", &[]);
    applies_and_settles(&p, &plan, "");
    p
}

fn indexed(table: &str, ty: &str, indexes: &[&str]) -> String {
    let mut text = format!(
        "table: main.{table}\ncolumns:\n  id: {{type: integer, nullable: false}}\n  \
         v: {{type: {ty}}}\nprimary_key: [id]\n"
    );
    if !indexes.is_empty() {
        text.push_str("indexes:\n");
        for index in indexes {
            text.push_str(&format!("  {index}: {{columns: [v]}}\n"));
        }
    }
    text
}

/// Rebuilds run oldest table first, except where one takes an index name another
/// still holds: then the one that frees it goes first, whole, in one deployment.
#[test]
fn a_rebuild_that_takes_an_index_name_runs_after_the_one_that_frees_it() {
    for (tag, was, now, first) in [
        (
            "younger-to-older",
            (&[][..], &["ix"][..]),
            (&["ix"][..], &[][..]),
            "young",
        ),
        (
            "older-to-younger",
            (&["ix"][..], &[][..]),
            (&[][..], &["ix"][..]),
            "old",
        ),
        (
            "no-handover",
            (&["a"][..], &["b"][..]),
            (&["a"][..], &["b"][..]),
            "old",
        ),
    ] {
        let p = two_tables(&format!("handover-{tag}"), was.0, was.1);
        p.write_schema("main.old.yml", &indexed("old", "integer", now.0));
        p.write_schema("main.young.yml", &indexed("young", "integer", now.1));
        assert_eq!(code(&p.pbps(&["plan"])), 0);
        let (plan, said) = planned(&p, "handover.plan.json", &[]);
        let at = |table: &str| {
            said.find(&format!("rebuild table main.{table} "))
                .unwrap_or_else(|| panic!("{tag}: {said}"))
        };
        assert_eq!(at("old") < at("young"), first == "old", "{tag}: {said}");
        applies_and_settles(&p, &plan, "table-rebuild,destructive,narrowing");
    }
}

/// The same for a name a table the plan drops holds: its drop goes first.
#[test]
fn a_rebuild_that_takes_an_index_name_of_a_dropped_table_runs_after_the_drop() {
    let p = two_tables("handover-dropped", &[], &["ix"]);
    p.write_schema("main.old.yml", &indexed("old", "integer", &["ix"]));
    p.remove_schema("main.young.yml");
    let out = p.pbps(&["drop-table", "main.young", "--reason", "gone"]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    assert_eq!(code(&p.pbps(&["plan"])), 0);
    let (plan, said) = planned(&p, "dropped.plan.json", &[]);
    applies_and_settles(&p, &plan, "table-rebuild,destructive,narrowing");
    assert!(said.contains("rebuild table main.old "), "{said}");
}

/// Two tables that swap names have no order: each waits for the other, and the
/// plan is refused by both their names.
#[test]
fn rebuilds_that_swap_index_names_are_refused_by_name() {
    let p = two_tables("handover-swap", &["a"], &["b"]);
    p.write_schema("main.old.yml", &indexed("old", "integer", &["b"]));
    p.write_schema("main.young.yml", &indexed("young", "integer", &["a"]));
    assert_eq!(code(&p.pbps(&["plan"])), 0);
    let file = p.dir.join("swap.plan.json");
    let out = p.pbps(&["plan", "--db", p.db_str(), "--out", file.to_str().unwrap()]);
    let said = format!("{}\n{}", stdout(&out), stderr(&out));
    assert_eq!(code(&out), 1, "{said}");
    assert!(
        said.contains("no order runs this plan's table rebuilds")
            && said.contains("`main.old`")
            && said.contains("`main.young`"),
        "{said}"
    );
    assert!(!file.exists(), "{said}");
}

/// A deployed table `main.t` whose `column` the declarations hold under a new
/// identity: dropped in a revision never deployed, then declared again as
/// `now`. `without` leaves the column out, and may declare `z` in its place.
fn replaced_column(tag: &str, was: &str, without: &str, now: &str, column: &str) -> SqliteProject {
    let p = SqliteProject::new(tag);
    p.write_schema("main.t.yml", &format!("table: main.t\n{was}"));
    assert_eq!(code(&p.pbps(&["plan"])), 0);
    let boot = p.pbps(&["bootstrap", "--db", p.db_str(), "--create"]);
    assert_eq!(code(&boot), 0, "{}", stderr(&boot));
    let dropped = |column: &str| {
        let out = p.pbps(&[
            "drop",
            &format!("main.t.{column}"),
            "--reason",
            "for a while",
        ]);
        assert_eq!(code(&out), 0, "{}", stderr(&out));
        assert_eq!(code(&p.pbps(&["plan"])), 0);
    };
    p.write_schema("main.t.yml", &format!("table: main.t\n{without}"));
    dropped(column);
    p.write_schema("main.t.yml", &format!("table: main.t\n{now}"));
    if without.contains("  z:") {
        dropped("z");
    } else {
        assert_eq!(code(&p.pbps(&["plan"])), 0);
    }
    p
}

/// A rebuild keeps its table's statistics, whatever else the plan drops, and
/// statistics lost after the plan are refused.
#[test]
fn a_rebuild_beside_a_dropped_table_keeps_its_own_statistics() {
    let table = |ty: &str, index: &str| {
        format!(
            "columns:\n  id: {{type: integer, nullable: false}}\n  v: {{type: {ty}}}\n\
             primary_key: [id]\nindexes:\n  {index}: {{columns: [v]}}\n"
        )
    };
    let two_tables = |tag: &str, analyzed: &[&str]| {
        let p = SqliteProject::new(tag);
        for (name, index) in [("dst", "ix_dst"), ("src", "ix_src")] {
            let yaml = format!("table: main.{name}\n{}", table("text", index));
            p.write_schema(&format!("main.{name}.yml"), &yaml);
        }
        assert_eq!(code(&p.pbps(&["plan"])), 0);
        let boot = p.pbps(&["bootstrap", "--db", p.db_str(), "--create"]);
        assert_eq!(code(&boot), 0, "{}", stderr(&boot));
        exec_sqlite(&p.db, "INSERT INTO src VALUES (1, '1'), (2, '2')");
        exec_sqlite(&p.db, "INSERT INTO dst VALUES (3, '3')");
        for name in analyzed {
            exec_sqlite(&p.db, &format!("ANALYZE {name}"));
        }
        p
    };
    let ran = |p: &SqliteProject, args: &[&str]| {
        let out = p.pbps(args);
        assert_eq!(code(&out), 0, "{args:?}: {}", stderr(&out));
    };

    let p = two_tables("rebuild-keeps-its-name", &["dst"]);
    std::fs::remove_file(p.root.join("schema/main.src.yml")).unwrap();
    ran(&p, &["drop-table", "main.src", "--reason", "done with"]);
    let yaml = format!("table: main.dst\n{}", table("integer", "ix_dst"));
    p.write_schema("main.dst.yml", &yaml);
    let (plan, said) = planned(&p, "kept.plan.json", &[]);
    assert!(said.contains("rebuild table main.dst"), "{said}");
    let held = names(&p.db, STATS);
    exec_sqlite(&p.db, "DELETE FROM sqlite_stat1");
    let refused = apply_saved(&p, &plan, "destructive,narrowing,table-rebuild");
    assert_ne!(code(&refused), 0);
    assert!(
        stderr(&refused).contains("it has no statistics and had some"),
        "{}",
        stderr(&refused)
    );
    exec_sqlite(&p.db, "ANALYZE dst");
    applies_and_settles(&p, &plan, "destructive,narrowing,table-rebuild");
    assert_eq!(names(&p.db, STATS), held);
}

/// `columns` are the declarations of everything but `id`; `rest` what follows
/// the key.
fn renaming_table(name: &str, columns: &str, rest: &str) -> String {
    format!(
        "table: main.{name}\ncolumns:\n  id: {{type: integer, nullable: false}}\n{columns}\
         primary_key: [id]\n{rest}"
    )
}

/// A project over a file built from `tables`, each a name, columns and rest.
fn built_from(tag: &str, tables: &[(&str, &str, &str)]) -> SqliteProject {
    let p = SqliteProject::new(tag);
    declare(&p, tables, &[]);
    assert_eq!(code(&p.pbps(&["plan"])), 0);
    let boot = p.pbps(&["bootstrap", "--db", p.db_str(), "--create"]);
    assert_eq!(code(&boot), 0, "{}", stderr(&boot));
    p
}

/// Writes `tables` and records each rename of a column.
fn declare(p: &SqliteProject, tables: &[(&str, &str, &str)], renames: &[(&str, &str)]) {
    for (name, columns, rest) in tables {
        p.write_schema(
            &format!("main.{name}.yml"),
            &renaming_table(name, columns, rest),
        );
    }
    for (from, to) in renames {
        let out = p.pbps(&["rename", from, to]);
        assert_eq!(code(&out), 0, "{}", stderr(&out));
    }
}

/// `main.t` with `a` and `b` and one row, deployed.
fn a_and_b(tag: &str, rest: &str) -> SqliteProject {
    let p = built_from(
        tag,
        &[("t", "  a: {type: integer}\n  b: {type: text}\n", rest)],
    );
    exec_sqlite(&p.db, "INSERT INTO t VALUES (1, 2, 'x')");
    committed(&p);
    p
}

/// Commits the project as it is deployed: what an offline plan compares with.
fn committed(p: &SqliteProject) {
    for args in [
        &["init", "-q"][..],
        &["add", "-A"],
        &["commit", "-q", "--allow-empty", "-m", "deployed"],
    ] {
        let out = Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .current_dir(&p.root)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {}", stderr(&out));
    }
}

/// The plan of the declarations is refused in `words`, offline and against the
/// database alike, and no plan file is written.
fn refused_beside(p: &SqliteProject, words: &str) {
    let out = p.pbps(&["plan"]);
    let said = format!("{}{}", stdout(&out), stderr(&out));
    assert_ne!(code(&out), 0, "{said}");
    assert!(said.contains(words), "{said}");
    refused_against_the_database(p, words);
}

fn refused_against_the_database(p: &SqliteProject, words: &str) {
    let file = p.dir.join("refused.plan.json");
    let out = p.pbps(&["plan", "--db", p.db_str(), "--out", file.to_str().unwrap()]);
    let said = format!("{}{}", stdout(&out), stderr(&out));
    assert_ne!(code(&out), 0, "{said}");
    assert!(said.contains(words), "{said}");
    assert!(!file.exists(), "{words}");
}

/// One of two plans that make a refused difference: planned, applied, verified
/// and committed.
fn one_plan(p: &SqliteProject, file: &str, allow: &str) {
    // Records the identities of what is declared anew. Where the plan needs a
    // rebuild this preview is refused, after it has written them.
    p.pbps(&["plan"]);
    let (plan, _) = planned(p, file, &[]);
    applies_and_settles(p, &plan, allow);
    committed(p);
}

fn dropped(p: &SqliteProject, object: &str) {
    let out = p.pbps(&["drop", object, "--reason", "gone"]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
}

/// The refusal of a column named like the rowid, whole (DEC-3544.10): the
/// engine's fact, and what a rebuild would do to the readers of the name. No
/// route, no promise of a later plan.
fn no_rebuild_for(change: &str, column: &str) -> String {
    let (verb, with, reads) = if change == "add" {
        (
            "adding",
            "with",
            "the column where it read the row's number",
        )
    } else {
        (
            "dropping",
            "without",
            "the row's number where it read the column",
        )
    };
    format!(
        "{verb} the column `main.t.{column}`: SQLite refuses to {change} a column named rowid, \
         _rowid_ or oid, and no rebuild is planned for it, because in a table rebuilt {with} such \
         a column a check, an index predicate, a view or a trigger of the table that spells the \
         name reads {reads} (DEC-3544.10)"
    )
}

/// A renamed column is no change a rebuild is refused beside (DEC-3544.9): one
/// plan makes what the two plans make, the rename first.
#[test]
fn a_renamed_column_beside_a_retype_is_planned_in_one_plan() {
    let renamed = "  a: {type: text}\n  z: {type: text}\n";
    let p = a_and_b("one-rename", "");
    declare(&p, &[("t", renamed, "")], &[("main.t.b", "z")]);
    one_plan(
        &p,
        "rename-retype.plan.json",
        "rename,narrowing,table-rebuild",
    );
    assert_eq!(names(&p.db, "SELECT z || typeof(a) FROM t"), ["xtext"]);
}

/// A table with no key of its own, so that a row's rowid is no column's value;
/// a view over it, and a trigger on another table that reads it.
fn read_from_elsewhere(tag: &str) -> SqliteProject {
    let p = SqliteProject::new(tag);
    declare_read_table(&p, "integer", "", "");
    p.write_schema(
        "main.u.yml",
        "table: main.u\ncolumns:\n  k: {type: integer}\n",
    );
    p.write_schema(
        "main.log.yml",
        "table: main.log\ncolumns:\n  v: {type: text}\n",
    );
    p.write_schema(
        "main.v.yml",
        "view: main.v\ndefinition: |-\n  SELECT a, b FROM main.t\n",
    );
    p.write_schema(
        "main.u_log.yml",
        "trigger: main.u_log\non: main.u\ndefinition: AFTER INSERT ON u BEGIN INSERT INTO log \
         SELECT b FROM t WHERE a = NEW.k; END\n",
    );
    assert_eq!(code(&p.pbps(&["plan"])), 0);
    let boot = p.pbps(&["bootstrap", "--db", p.db_str(), "--create"]);
    assert_eq!(code(&boot), 0, "{}", stderr(&boot));
    exec_sqlite(
        &p.db,
        "INSERT INTO t(rowid, a, b) VALUES (7, 1, 'x'), (40, 2, 'y')",
    );
    committed(&p);
    p
}

/// `main.t` of [`read_from_elsewhere`], with `a` of type `a`, then `columns`,
/// and `checks` beside its own.
fn declare_read_table(p: &SqliteProject, a: &str, columns: &str, checks: &str) {
    p.write_schema(
        "main.t.yml",
        &format!(
            "table: main.t\ncolumns:\n  a: {{type: {a}}}\n  b: {{type: text}}\n{columns}\
             indexes:\n  t_a: {{columns: [a], where: \"b <> 'z'\"}}\n\
             checks:\n  ck_b: {{expression: \"b <> ''\"}}\n{checks}"
        ),
    );
}

/// What the database of [`read_from_elsewhere`] holds and answers, with its
/// trigger fired once.
fn readings(p: &SqliteProject) -> Vec<Vec<String>> {
    exec_sqlite(&p.db, "INSERT INTO u VALUES (2)");
    [
        "SELECT sql FROM sqlite_schema WHERE sql IS NOT NULL \
         AND substr(name, 1, 7) <> '__pbps_' ORDER BY name",
        "SELECT rowid || ':' || quote(a) || quote(b) || quote(c) || quote(d) || quote(e) \
         FROM t ORDER BY rowid",
        "SELECT name FROM pragma_table_xinfo('t')",
        "SELECT a || b FROM v ORDER BY a",
        "SELECT v FROM log",
    ]
    .iter()
    .map(|sql| names(&p.db, sql))
    .collect()
}

/// Columns added beside what needs the table rebuilt are made by one plan, and
/// it leaves what the two plans leave: the column first, then the rebuild
/// (DEC-3544.1). One of them is declared under another spelling of its type,
/// takes a default and refuses NULL; one has a default that `ADD COLUMN` and an
/// insert read apart.
#[test]
fn one_plan_adds_columns_beside_a_rebuild_as_the_two_plans_do() {
    let columns = "  c: {type: character varying(10), nullable: false, default: \"'k'\"}\n  \
                   d: {type: integer}\n  e: {type: text, default: \"1.00\"}\n";
    let check = "  ck_c: {expression: \"c <> ''\"}\n";

    let one = read_from_elsewhere("one-add");
    declare_read_table(&one, "text", columns, check);
    // Records the new columns; offline, the rebuild itself is refused after.
    one.pbps(&["plan"]);
    let (plan, said) = planned(&one, "one.plan.json", &[]);
    assert!(said.contains("rebuild table main.t"), "{said}");
    applies_and_settles(&one, &plan, "narrowing,constraint,table-rebuild");

    let two = read_from_elsewhere("two-add");
    declare_read_table(&two, "integer", columns, "");
    one_plan(&two, "column.plan.json", "");
    declare_read_table(&two, "text", columns, check);
    one_plan(
        &two,
        "rebuild.plan.json",
        "narrowing,constraint,table-rebuild",
    );

    let made = readings(&one);
    assert_eq!(made, readings(&two));
    assert_eq!(made[1], ["7:'1''x''k'NULL'1.00'", "40:'2''y''k'NULL'1.00'"]);
    assert_eq!(made[2], ["a", "b", "c", "d", "e"]);
    assert_eq!(made[4], ["y"]);
}

/// One declaration of `main.t`: the type of `a`, the spec of `b`, the spec of
/// `c` where it stands, the rest of the file, and what the plan that makes it
/// may be allowed.
type Step<'a> = (&'a str, &'a str, Option<&'a str>, &'a str, &'a str);

const B_TEXT: &str = "{type: text}";
const C_TEXT: &str = "{type: text}";
const ROWS: &str = "INSERT INTO t(rowid, a, b, c) VALUES (7, 1, 'x', 'p'), (40, 2, 'y', 'q')";

fn declare_step(p: &SqliteProject, (a, b, c, rest, _): Step) {
    // A `c` spec that begins with `^` stands first among the columns.
    let (first, last) = match c {
        Some(c) if c.starts_with('^') => (format!("  c: {}\n", &c[1..]), String::new()),
        Some(c) => (String::new(), format!("  c: {c}\n")),
        None => (String::new(), String::new()),
    };
    p.write_schema(
        "main.t.yml",
        &format!("table: main.t\ncolumns:\n{first}  a: {{type: {a}}}\n  b: {b}\n{last}{rest}"),
    );
}

/// The file a drop beside a rebuild starts from: `main.t(a, b, c)` as `start`
/// declares it, `others` beside it, and `rows` in it, deployed.
fn with_a_column_to_drop(
    tag: &str,
    rows: &str,
    start: Step,
    others: &[(&str, &str)],
) -> SqliteProject {
    let p = SqliteProject::new(tag);
    declare_step(&p, start);
    deployed(p, rows, others)
}

/// `p`, whose `main.t` is declared, deployed with `others` beside it and `rows`.
fn deployed(p: SqliteProject, rows: &str, others: &[(&str, &str)]) -> SqliteProject {
    p.write_schema(
        "main.u.yml",
        "table: main.u\ncolumns:\n  k: {type: integer}\n",
    );
    for (file, yaml) in others {
        p.write_schema(file, yaml);
    }
    assert_eq!(code(&p.pbps(&["plan"])), 0);
    let boot = p.pbps(&["bootstrap", "--db", p.db_str(), "--create"]);
    assert_eq!(code(&boot), 0, "{}", stderr(&boot));
    exec_sqlite(&p.db, rows);
    committed(&p);
    p
}

/// Each step as a plan of its own, applied, verified and committed. The column
/// leaves the declarations with a recorded reason.
fn made_by(p: &SqliteProject, steps: &[Step]) {
    let mut standing = true;
    for (at, step) in steps.iter().enumerate() {
        declare_step(p, *step);
        if standing && step.2.is_none() {
            dropped(p, "main.t.c");
        }
        standing = step.2.is_some();
        one_plan(p, &format!("step{at}.plan.json"), step.4);
    }
}

/// What a database holds and answers after a drop: every stored text, the rows
/// with their rowids, the columns, and what the engine's own checks find.
fn after_a_drop(p: &SqliteProject, more: &[&str]) -> Vec<Vec<String>> {
    exec_sqlite(&p.db, "INSERT INTO u VALUES (2)");
    [
        "SELECT sql FROM sqlite_schema WHERE sql IS NOT NULL \
         AND substr(name, 1, 7) <> '__pbps_' ORDER BY name",
        "SELECT rowid || ':' || quote(a) || quote(b) FROM t ORDER BY rowid",
        "SELECT name FROM pragma_table_xinfo('t')",
        "SELECT count(*) || '' FROM pragma_foreign_key_check",
        "SELECT integrity_check FROM pragma_integrity_check",
        "SELECT name || '=' || seq FROM sqlite_sequence WHERE substr(name, 1, 7) <> '__pbps_'",
    ]
    .iter()
    .chain(more)
    .map(|sql| {
        if sql.contains("sqlite_sequence")
            && names(
                &p.db,
                "SELECT name FROM sqlite_schema WHERE name = 'sqlite_sequence'",
            )
            .is_empty()
        {
            return Vec::new();
        }
        names(&p.db, sql)
    })
    .collect()
}

/// The one plan and the two plans, each on a file of its own: what they leave
/// is the same, and is returned.
fn one_against_two(
    tag: &str,
    rows: &str,
    start: Step,
    others: &[(&str, &str)],
    one: &[Step],
    two: &[Step],
    more: &[&str],
) -> Vec<Vec<String>> {
    let first = with_a_column_to_drop(&format!("{tag}-one"), rows, start, others);
    made_by(&first, one);
    let second = with_a_column_to_drop(&format!("{tag}-two"), rows, start, others);
    made_by(&second, two);
    let made = after_a_drop(&first, more);
    assert_eq!(made, after_a_drop(&second, more), "{tag}");
    made
}

/// A view and an index over the dropped column are taken down ahead of the
/// block that drops it and rebuilds the table, in an order the plan's own check
/// finds right, and the plan applies (DEC-3544.2).
#[test]
fn a_column_dropped_beside_a_rebuild_has_its_readers_taken_down_around_the_block() {
    let view = (
        "main.vc.yml",
        "view: main.vc\ndefinition: |-\n  SELECT a, c FROM main.t\n",
    );
    let index = "indexes:\n  ic: {columns: [c]}\n";
    let start = ("integer", B_TEXT, Some(C_TEXT), index, "");
    let p = with_a_column_to_drop("drop-order", ROWS, start, &[view]);
    p.remove_schema("main.vc.yml");
    let end = (
        "text",
        B_TEXT,
        None,
        "",
        "destructive,narrowing,table-rebuild",
    );
    declare_step(&p, end);
    dropped(&p, "main.t.c");
    let (plan, said) = planned(&p, "order.plan.json", &[]);
    assert_eq!(
        plan_steps(&plan),
        [
            "drop_module main.vc",
            "rebuild_table main.t",
            "drop_index main.t",
            "drop_column ?",
            "alter_column_type ?"
        ],
        "{said}"
    );
    applies_and_settles(&p, &plan, end.4);
}

const REBUILD: &str = "destructive,narrowing,constraint,table-rebuild";
const B_DEFAULT: &str = "{type: text, default: \"'z'\"}";
const UNIQUE_B: &str = "unique:\n  uq: [b]\n";
const UNIQUE_C: &str = "unique:\n  uq: [c]\n";
const KEY_C: &str = "primary_key: [c]\n";
const KEY_B: &str = "primary_key: [b]\n";
const INDEX_C: &str = "indexes:\n  ic: {columns: [c]}\n";
const FK_A: &str = "foreign_keys:\n  fk:\n    columns: [a]\n    references: main.p(id)\n";

/// A column dropped beside what needs the table rebuilt is made by one plan, and
/// it leaves what the two plans leave: the column first, then the rebuild; and,
/// where a key, a unique constraint or an index holds the column, the rebuild
/// first and then the column (DEC-3544.2).
#[test]
fn one_plan_drops_a_column_beside_a_rebuild_as_the_two_plans_do() {
    let start = |a, b, rest| (a, b, Some(C_TEXT), rest, "");
    // Row 2: the rebuild's reason lies over other columns.
    let two = |first: Step<'static>, second: Step<'static>| vec![first, second];
    let parent = (
        "main.p.yml",
        "table: main.p\ncolumns:\n  id: {type: integer, nullable: false}\nprimary_key: [id]\n",
    );
    let rows_p = ["INSERT INTO p VALUES (1), (2)", ROWS].join("; ");
    let row2 = [
        (
            "retype",
            ROWS,
            start("integer", B_TEXT, ""),
            ("text", B_TEXT, None, "", REBUILD),
            ("integer", B_TEXT, None, "", "destructive"),
            vec![],
        ),
        (
            "default-set",
            ROWS,
            start("integer", B_TEXT, ""),
            ("integer", B_DEFAULT, None, "", REBUILD),
            ("integer", B_TEXT, None, "", "destructive"),
            vec![],
        ),
        (
            "default-dropped",
            ROWS,
            start("integer", B_DEFAULT, ""),
            ("integer", B_TEXT, None, "", REBUILD),
            ("integer", B_DEFAULT, None, "", "destructive"),
            vec![],
        ),
        (
            "unique-added",
            ROWS,
            start("integer", B_TEXT, ""),
            ("integer", B_TEXT, None, UNIQUE_B, REBUILD),
            ("integer", B_TEXT, None, "", "destructive"),
            vec![],
        ),
        (
            "unique-removed",
            ROWS,
            start("integer", B_TEXT, UNIQUE_B),
            ("integer", B_TEXT, None, "", REBUILD),
            ("integer", B_TEXT, None, UNIQUE_B, "destructive"),
            vec![],
        ),
        (
            "key-added",
            ROWS,
            start("integer", B_TEXT, ""),
            ("integer", B_TEXT, None, KEY_B, REBUILD),
            ("integer", B_TEXT, None, "", "destructive"),
            vec![],
        ),
        (
            "foreign-key-added",
            &rows_p,
            start("integer", B_TEXT, ""),
            ("integer", B_TEXT, None, FK_A, REBUILD),
            ("integer", B_TEXT, None, "", "destructive"),
            vec![parent],
        ),
    ];
    for (tag, rows, start, one, first, others) in row2 {
        let made = one_against_two(
            &format!("r2-{tag}"),
            rows,
            start,
            &others,
            &[one],
            &two(first, one),
            &[],
        );
        assert_eq!(made[2], ["a", "b"], "{tag}");
        assert_eq!(made[3], ["0"], "{tag}");
        assert_eq!(made[4], ["ok"], "{tag}");
    }
}

/// What holds the column and goes with it: the rebuild comes first, which
/// writes the table with the column still there and without the key, the unique
/// constraint or the index, and the column is dropped from the rebuilt table
/// (DEC-3544.2). Rowids stay what they were, the column that was the rowid
/// included.
#[test]
fn one_plan_drops_the_column_a_key_holds_as_the_two_plans_do() {
    let held = |tag: &str, rows: &str, c: &'static str, rest: &'static str, a: &'static str| {
        let start: Step = ("integer", B_TEXT, Some(c), rest, "");
        let end: Step = (a, B_TEXT, None, "", REBUILD);
        let first: Step = (a, B_TEXT, Some(c), "", REBUILD);
        let then: Step = (a, B_TEXT, None, "", "destructive");
        one_against_two(tag, rows, start, &[], &[end], &[first, then], &[])
    };
    for (tag, c, rest) in [
        ("unique", C_TEXT, UNIQUE_C),
        ("key", "{type: text, nullable: false}", KEY_C),
        ("index", C_TEXT, INDEX_C),
        ("unique-first", "^{type: text}", UNIQUE_C),
        (
            "predicate",
            C_TEXT,
            "indexes:\n  ip: {columns: [b], where: \"c > 'a'\"}\n",
        ),
        (
            "check",
            C_TEXT,
            "checks:\n  ck: {expression: \"c <> ''\"}\n",
        ),
    ] {
        for a in ["integer", "text"] {
            let made = held(&format!("r5-{tag}-{a}"), ROWS, c, rest, a);
            assert_eq!(made[1].len(), 2, "{tag}");
            assert_eq!(made[2], ["a", "b"], "{tag}");
            assert_eq!(made[3], ["0"], "{tag}");
            assert_eq!(made[4], ["ok"], "{tag}");
        }
    }
    // The column is the rowid: the rows keep the numbers it held.
    let alias = "{type: integer, nullable: false}";
    let rows = "INSERT INTO t(a, b, c) VALUES (1, 'x', 7), (2, 'y', 40)";
    let made = held("r5-rowid-alias", rows, alias, KEY_C, "integer");
    assert_eq!(made[1], ["7:1'x'", "40:2'y'"]);
}

/// The words a plan is refused in, planned or applied, and the database as it
/// stood: a refusal changes nothing.
fn refused_at_plan_or_apply(p: &SqliteProject, file: &str, allow: &str) -> String {
    let before = after_a_drop(p, &[]);
    let plan = p.dir.join(file);
    let out = p.pbps(&["plan", "--db", p.db_str(), "--out", plan.to_str().unwrap()]);
    let mut said = format!("{}{}", stdout(&out), stderr(&out));
    if code(&out) == 0 {
        let applied = apply_saved(p, &plan, allow);
        assert_ne!(code(&applied), 0, "{said}");
        said = format!("{}{}", stdout(&applied), stderr(&applied));
    }
    assert_eq!(
        after_a_drop(p, &[]),
        before,
        "a refusal changes nothing: {said}"
    );
    said
}

/// What holds the dropped column in a check or an index predicate that stays,
/// the one plan refuses as the first of two plans does: at the plan, in the same
/// words, with nothing changed (DEC-3272.1, DEC-3544.2).
#[test]
fn a_kept_reader_of_the_dropped_column_refuses_the_one_plan_as_it_refuses_the_two() {
    let check = "checks:\n  ck: {expression: \"c <> b\"}\n";
    let quoted = "checks:\n  ck: {expression: \"\\\"c\\\" <> b\"}\n";
    let predicate = "indexes:\n  ip: {columns: [b], where: \"c > 'a'\"}\n";
    for (tag, rest, words) in [
        (
            "check",
            check,
            "column `c` is dropped while the check holds it",
        ),
        (
            "check-quoted",
            quoted,
            "column `c` is dropped while the check holds it",
        ),
        (
            "predicate",
            predicate,
            "column `c` is dropped while the index holds it",
        ),
    ] {
        let start: Step = ("integer", B_TEXT, Some(C_TEXT), rest, "");
        let one = with_a_column_to_drop(&format!("kept-{tag}-one"), ROWS, start, &[]);
        declare_step(&one, ("text", B_TEXT, None, rest, ""));
        dropped(&one, "main.t.c");
        let by_one = refused_at_plan_or_apply(&one, "one.plan.json", REBUILD);
        let two = with_a_column_to_drop(&format!("kept-{tag}-two"), ROWS, start, &[]);
        declare_step(&two, ("integer", B_TEXT, None, rest, ""));
        dropped(&two, "main.t.c");
        let by_two = refused_at_plan_or_apply(&two, "two.plan.json", "destructive");
        assert!(by_one.contains(words), "{tag}: {by_one}");
        assert!(by_two.contains(words), "{tag}: {by_two}");
    }
}

/// What SQLite's `DROP COLUMN` does not notice, a view that reads `"c"` in
/// double quotes (now the text `c`), is refused after the one plan and after the
/// first of two alike, in the same words, with nothing changed (DEC-3187.1; it
/// was left reading the string `c` before, #3187).
#[test]
fn a_view_that_reads_the_dropped_column_in_quotes_is_refused_by_one_plan_and_by_two() {
    let view = (
        "main.vq.yml",
        "view: main.vq\ndefinition: |-\n  SELECT \"c\" AS x FROM main.t\n",
    );
    let start: Step = ("integer", B_TEXT, Some(C_TEXT), "", "");
    let words = "the view `vq` cannot be selected from after the plan: no such column";
    let one = with_a_column_to_drop("quoted-refused-one", ROWS, start, &[view]);
    declare_step(&one, ("text", B_TEXT, None, "", REBUILD));
    dropped(&one, "main.t.c");
    let by_one = refused_at_plan_or_apply(&one, "one.plan.json", REBUILD);
    let two = with_a_column_to_drop("quoted-refused-two", ROWS, start, &[view]);
    declare_step(&two, ("integer", B_TEXT, None, "", "destructive"));
    dropped(&two, "main.t.c");
    let by_two = refused_at_plan_or_apply(&two, "two.plan.json", "destructive");
    assert!(by_one.contains(words), "{by_one}");
    assert!(by_two.contains(words), "{by_two}");
}

/// A check that reads the dropped column by a quoted name holding a double
/// quote holds it as much as one that spells it bare: the drop waits behind the
/// rebuild, and one plan leaves what two leave (DEC-3544.2).
#[test]
fn a_column_a_check_reads_by_a_quoted_name_is_dropped_behind_the_rebuild() {
    let name = "b\"c";
    let columns = |a: &str, tail: &str| {
        format!("table: main.t\ncolumns:\n  a: {{type: {a}}}\n  b: {{type: text}}\n{tail}")
    };
    let held =
        format!("  '{name}': {{type: text}}\nchecks:\n  ck: {{expression: '\"b\"\"c\" <> b'}}\n");
    let make = |tag: &str| {
        let p = SqliteProject::new(tag);
        p.write_schema("main.t.yml", &columns("integer", &held));
        deployed(
            p,
            "INSERT INTO t(rowid, a, b, \"b\"\"c\") VALUES (7, 1, 'x', 'p'), (40, 2, 'y', 'q')",
            &[],
        )
    };
    let gone = format!("main.t.{name}");
    let one = make("quoted-one");
    one.write_schema("main.t.yml", &columns("text", ""));
    dropped(&one, &gone);
    one_plan(&one, "one.plan.json", REBUILD);
    let two = make("quoted-two");
    two.write_schema(
        "main.t.yml",
        &columns(
            "integer",
            &held.replace("checks:\n  ck: {expression: '\"b\"\"c\" <> b'}\n", ""),
        ),
    );
    two.write_schema(
        "main.t.yml",
        &columns("text", &format!("  '{name}': {{type: text}}\n")),
    );
    one_plan(&two, "first.plan.json", REBUILD);
    two.write_schema("main.t.yml", &columns("text", ""));
    dropped(&two, &gone);
    one_plan(&two, "second.plan.json", "destructive");
    assert_eq!(after_a_drop(&one, &[]), after_a_drop(&two, &[]));
    assert_eq!(after_a_drop(&one, &[])[2], ["a", "b"]);
}

/// What a database holds after the plans, for comparing one plan with two.
fn standing(p: &SqliteProject) -> Vec<Vec<String>> {
    [
        "SELECT sql FROM sqlite_schema WHERE sql IS NOT NULL \
         AND substr(name, 1, 7) <> '__pbps_' ORDER BY name",
        "SELECT rowid || ':' || quote(b) FROM t ORDER BY rowid",
        "SELECT name FROM pragma_table_xinfo('t')",
        "SELECT count(*) || '' FROM pragma_foreign_key_check",
        "SELECT integrity_check FROM pragma_integrity_check",
    ]
    .iter()
    .map(|sql| names(&p.db, sql))
    .collect()
}

/// The database as it now stands, made by hand behind the files, is the state
/// the ledger records.
fn adopt_behind_the_file(p: SqliteProject) -> SqliteProject {
    let out = p.pbps(&["baseline", "--db", p.db_str(), "--reason", "by hand"]);
    assert_eq!(code(&out), 0, "{}{}", stdout(&out), stderr(&out));
    committed(&p);
    p
}

const PARENT_YAML: &str =
    "table: main.p\ncolumns:\n  id: {type: integer, nullable: false}\nprimary_key: [id]\n";

/// The foreign key of the dropped column is one the same plan's rebuild takes
/// away before the column goes, named or not, at table or column level: the
/// drop check judges the column against the table the rebuild writes and not
/// against the key's catalog name, which an unnamed key does not have
/// (DEC-3544.2).
#[test]
fn a_foreign_key_the_rebuild_removes_does_not_block_the_drop_of_its_column() {
    let parent = "CREATE TABLE p (id INTEGER PRIMARY KEY); INSERT INTO p VALUES (1), (2); ";
    let shapes = [
        ("column-level", "a INTEGER REFERENCES p(id), b TEXT"),
        (
            "table-level",
            "a INTEGER, b TEXT, FOREIGN KEY (a) REFERENCES p(id)",
        ),
        (
            "named",
            "a INTEGER, b TEXT, CONSTRAINT fk_a FOREIGN KEY (a) REFERENCES p(id)",
        ),
    ];
    let yaml = |columns: &str| format!("table: main.t\ncolumns:\n{columns}");
    let (a, b) = ("  a: {type: integer}\n", "  b: {type: text}\n");
    for (shape, ddl) in shapes {
        // The table is made again by hand behind the file, which declares it
        // without a key: the database holds a key the file never named.
        let make = |tag: &str| {
            let p = SqliteProject::new(&format!("{tag}-{shape}"));
            p.write_schema("main.t.yml", &yaml(&format!("{a}{b}")));
            adopt_behind_the_file(deployed(
                p,
                &format!(
                    "DROP TABLE t; DROP TABLE p; {parent}CREATE TABLE t ({ddl}); \
                     INSERT INTO t(a, b) VALUES (1, 'x'), (2, 'y');"
                ),
                &[("main.p.yml", PARENT_YAML)],
            ))
        };
        let one = make("fk-one");
        one.write_schema("main.t.yml", &yaml(b));
        dropped(&one, "main.t.a");
        one_plan(&one, "one.plan.json", &format!("{REBUILD},not-null"));
        let two = make("fk-two");
        one_plan(&two, "first.plan.json", &format!("{REBUILD},not-null"));
        two.write_schema("main.t.yml", &yaml(b));
        dropped(&two, "main.t.a");
        one_plan(&two, "second.plan.json", "destructive");
        assert_eq!(standing(&one), standing(&two), "{shape}");
        assert_eq!(standing(&one)[2], ["b"], "{shape}");
    }
}

/// A blocker the rebuild does not remove still refuses the drop: a view nobody
/// declares reads the column whatever is written to the table.
#[test]
fn a_reader_the_rebuild_does_not_remove_still_blocks_the_drop_beside_it() {
    let p = SqliteProject::new("fk-reader");
    p.write_schema(
        "main.t.yml",
        "table: main.t\ncolumns:\n  a: {type: integer}\n  b: {type: integer}\n",
    );
    let p = adopt_behind_the_file(deployed(p, "CREATE VIEW v_a AS SELECT a FROM t;", &[]));
    p.write_schema("main.t.yml", "table: main.t\ncolumns:\n  b: {type: text}\n");
    dropped(&p, "main.t.a");
    refused_against_the_database(&p, "view `main.v_a`");
}

/// A key over the added column is what needs the rebuild, and one plan makes
/// both. Over rows its default leaves alike, the rehearsal refuses the plan.
#[test]
fn one_plan_adds_a_column_and_the_key_over_it() {
    let columns = "  a: {type: integer}\n  b: {type: text}\n  c: {type: text}\n";
    let key = "unique:\n  uq: [c]\n";
    let held = "SELECT sql FROM sqlite_schema WHERE name = 't'";
    let p = a_and_b("add-key", "");
    exec_sqlite(&p.db, "INSERT INTO t VALUES (2, 3, 'w')");
    declare(&p, &[("t", columns, key)], &[]);
    one_plan(&p, "key.plan.json", "constraint,table-rebuild");
    assert_eq!(
        names(
            &p.db,
            "SELECT \"unique\" || origin FROM pragma_index_list('t')"
        ),
        ["1u"]
    );
    assert_eq!(
        names(&p.db, "SELECT id || ':' || quote(c) FROM t ORDER BY id"),
        ["1:NULL", "2:NULL"]
    );

    let p = a_and_b("add-key-alike", "");
    exec_sqlite(&p.db, "INSERT INTO t VALUES (2, 3, 'w')");
    let before = names(&p.db, held);
    let alike = "  a: {type: integer}\n  b: {type: text}\n  c: {type: text, default: \"'k'\"}\n";
    declare(&p, &[("t", alike, key)], &[]);
    p.pbps(&["plan"]);
    refused_against_the_database(&p, "UNIQUE constraint failed");
    assert_eq!(names(&p.db, held), before);
}

/// The steps of the plan at `plan`, each its kind and the table it changes.
fn plan_steps(plan: &Path) -> Vec<String> {
    let json: serde_json::Value = serde_json::from_slice(&std::fs::read(plan).unwrap()).unwrap();
    json["changes"]["changes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| {
            let table = c["table"]
                .as_str()
                .or_else(|| c["name"].as_str())
                .or_else(|| c["id"].as_str())
                .unwrap_or("?");
            [c["op"].as_str().unwrap(), " ", table].concat()
        })
        .collect()
}

/// A column added beside a retype the stored text takes: the edit goes first,
/// being made against the text the plan read, and no row is rewritten. A column
/// only a rebuild adds is refused there still (DEC-3544.1).
#[test]
fn a_column_added_beside_a_retype_in_place_follows_the_edit() {
    let p = parts_with_a_child("edit-add");
    let rows = "SELECT rowid || ':' || name FROM parts ORDER BY rowid";
    let held = names(&p.db, rows);
    let declared = |note: &str| {
        let columns = format!("  name: {{type: text}}\n  note: {note}\n");
        declare(&p, &[("parts", &columns, PARTS_INDEXED)], &[]);
    };
    // A required column is the rebuild's to write (DEC-3544.5), and the copy of
    // a table that holds rows refuses it in the engine's words.
    declared("{type: text, nullable: false}");
    assert_eq!(code(&p.pbps(&["plan"])), 0);
    refused_against_the_database(&p, "NOT NULL constraint failed");

    declared("{type: text}");
    let (plan, said) = planned(&p, "edit.plan.json", &[]);
    assert!(!said.contains("rebuild table"), "{said}");
    assert_eq!(
        plan_steps(&plan),
        ["edit_stored_types main.parts", "add_column main.parts"]
    );
    applies_and_settles(&p, &plan, "schema-text");
    assert_eq!(names(&p.db, rows), held);
    assert_eq!(
        names(&p.db, "SELECT name FROM pragma_table_xinfo('parts')"),
        ["id", "name", "note"]
    );
    let now = &stored(&p.db, "parts").0[0];
    assert!(now.contains("text") && !now.contains("varchar"), "{now}");
}

/// A `depends_on` line holds one table's edit behind a new index: the column
/// added to that table waits for the edit, and the other table's stays where the
/// sort put it (DEC-3485.1, DEC-3544.1).
#[test]
fn a_column_added_beside_an_edit_a_line_holds_back_waits_for_it() {
    let p = SqliteProject::new("edit-add-held");
    let k = "  k: {type: integer}\n";
    let columns = |ty: &str, more: &str| format!("  x: {{type: {ty}}}\n{more}");
    let declared = |x: &str, indexes: &str| {
        declare(&p, &[("a", x, ""), ("b", x, ""), ("c", k, indexes)], &[]);
    };
    declared(&columns("varchar(10)", ""), "");
    assert_eq!(code(&p.pbps(&["plan"])), 0);
    let boot = p.pbps(&["bootstrap", "--db", p.db_str(), "--create"]);
    assert_eq!(code(&boot), 0, "{}", stderr(&boot));

    declared(
        &columns("text", "  y: {type: integer}\n"),
        "indexes:\n  c_k: {columns: [k]}\n",
    );
    let b = p.root.join("schema/main.b.yml");
    let annotated = std::fs::read_to_string(&b).unwrap().replace(
        "columns:\n",
        "depends_on:\n  \"column::main.b.x\": [\"index::main.c.c_k\"]\ncolumns:\n",
    );
    std::fs::write(&b, annotated).unwrap();

    assert_eq!(code(&p.pbps(&["plan"])), 0);
    let (plan, _) = planned(&p, "held.plan.json", &[]);
    assert_eq!(
        plan_steps(&plan),
        [
            "edit_stored_types main.a",
            "add_column main.a",
            "add_index main.c",
            "edit_stored_types main.b",
            "add_column main.b",
        ]
    );
    applies_and_settles(&p, &plan, "schema-text");
}

/// An added column can take the name a kept text already spells, which SQLite
/// reads as that column from then on. One plan beside a rebuild leaves what the
/// two plans leave; refusing it is #3540's question, not this pair's
/// (DEC-3544.1).
#[test]
fn a_name_an_added_column_takes_is_read_alike_by_one_plan_and_two() {
    let seen = "SELECT x FROM v";
    let with_view = |tag: &str| {
        let p = a_and_b(tag, "");
        p.write_schema(
            "main.v.yml",
            "view: main.v\ndefinition: |-\n  SELECT \"label\" AS x FROM main.t\n",
        );
        one_plan(&p, "view.plan.json", "");
        assert_eq!(names(&p.db, seen), ["label"]);
        p
    };
    let table = |a: &str| {
        format!(
            "  a: {{type: {a}}}\n  b: {{type: text}}\n  label: {{type: text, default: \"'z'\"}}\n"
        )
    };

    let one = with_view("capture-one");
    declare(&one, &[("t", &table("text"), "")], &[]);
    one_plan(&one, "one.plan.json", "narrowing,table-rebuild");
    let two = with_view("capture-two");
    declare(&two, &[("t", &table("integer"), "")], &[]);
    one_plan(&two, "column.plan.json", "");
    declare(&two, &[("t", &table("text"), "")], &[]);
    one_plan(&two, "rebuild.plan.json", "narrowing,table-rebuild");

    assert_eq!(names(&one.db, seen), ["z"]);
    assert_eq!(names(&two.db, seen), ["z"]);
}

/// No refusal names a route: a column only a rebuild adds or drops is refused by
/// what it would do.
#[test]
fn a_refusal_beside_a_column_change_promises_no_route() {
    let both = "  a: {type: integer}\n  b: {type: text}\n";
    let c = "  a: {type: integer}\n  b: {type: text}\n  c: {type: text}\n";

    // A new column with a foreign key on it: the column stands beside a
    // rebuild (DEC-3544.1) and the rebuild of a table with such a key is planned
    // (DEC-2950.43); the key is the rebuild's part.
    let p = a_and_b("route-new-reference", "");
    declare(&p, &[("t", c, "")], &[]);
    assert_eq!(code(&p.pbps(&["plan"])), 0);
    let key = "foreign_keys:\n  fk:\n    columns: [c]\n    references: main.t(id)\n";
    declare(&p, &[("t", c, key)], &[]);
    one_plan(&p, "reference.plan.json", "constraint,table-rebuild");

    // A column `ADD COLUMN` does not take as declared is the rebuild's to write
    // (DEC-3544.6).
    // (`NOT NULL` with no default is not here: the rebuild writes it, DEC-3544.5.)
    let p = a_and_b("route-now", "");
    declare(&p, &[("t", c, "")], &[]);
    assert_eq!(code(&p.pbps(&["plan"])), 0);
    let as_declared = format!("{both}  c: {{type: text, default: CURRENT_TIMESTAMP}}\n");
    declare(&p, &[("t", &as_declared, "")], &[]);
    one_plan(&p, "now.plan.json", "table-rebuild");

    // A name of the rowid, which no statement adds or drops.
    // Nothing committed: the offline plan has no baseline to refuse against,
    // and records the identity the connected one reads.
    let columns = "  a: {type: integer}\n  b: {type: text}\n";
    let p = built_from("route-add-rowid", &[("t", columns, "")]);
    let rowid = format!("{both}  rowid: {{type: integer}}\n");
    declare(&p, &[("t", &rowid, "")], &[]);
    assert_eq!(code(&p.pbps(&["plan"])), 0);
    refused_against_the_database(&p, &no_rebuild_for("add", "rowid"));
    let p = SqliteProject::new("route-drop-rowid");
    std::fs::File::create(&p.db).unwrap();
    exec_sqlite(
        &p.db,
        "CREATE TABLE t(id integer NOT NULL, rowid text, PRIMARY KEY (id))",
    );
    declare(&p, &[("t", "  rowid: {type: text}\n", "")], &[]);
    assert_eq!(code(&p.pbps(&["plan"])), 0);
    let adopted = p.pbps(&["baseline", "--db", p.db_str(), "--reason", "adopt"]);
    assert_eq!(code(&adopted), 0, "{}", stderr(&adopted));
    committed(&p);
    declare(&p, &[("t", "", "")], &[]);
    dropped(&p, "main.t.rowid");
    refused_beside(&p, &no_rebuild_for("drop", "rowid"));

    // A column replaced under its name by one only a rebuild could add: the
    // table's only column has no order the engine performs. (One `ADD COLUMN`
    // takes is planned: DEC-3544.3.)
    let was = "columns:\n  k: {type: text}\n";
    let without = "columns:\n  z: {type: text}\n";
    let now = "columns:\n  k: {type: text, default: CURRENT_TIMESTAMP}\n";
    let p = replaced_column("route-sole", was, without, now, "k");
    refused_against_the_database(&p, "replaces every one of its columns");
}

/// A column named `rowid`, `_rowid_` or `oid` is refused when added or dropped,
/// alone and beside a rebuild, with the engine's fact and what a rebuild would do
/// to the readers of the name, and with no route and no "not built yet"
/// (DEC-3544.10). The offline plan says it first where a baseline is committed;
/// the connected plan, which an offline refusal leaves no identity for, is
/// reached through a baseline that is not committed, as the rows above are.
/// Negatives: an ordinary column beside the same unique is planned and is given
/// none of these words, and a table created with such a column is planned,
/// applied and verified (no refusal exists for it).
#[test]
fn a_column_named_like_the_rowid_is_refused_by_the_engines_fact() {
    let ab = "  a: {type: integer}\n  b: {type: text}\n";
    for name in ["rowid", "_rowid_", "oid", "RowId"] {
        let added = format!("{ab}  {name}: {{type: integer}}\n");
        for (rest, beside) in [("", "alone"), (UNIQUE_B, "beside a rebuild")] {
            let said = no_rebuild_for("add", name);
            // Offline, against the committed baseline.
            let p = a_and_b(&format!("rowid-off-{name}-{}", rest.len()), "");
            declare(&p, &[("t", &added, rest)], &[]);
            let out = p.pbps(&["plan"]);
            let text = format!("{}{}", stdout(&out), stderr(&out));
            assert_ne!(code(&out), 0, "{name} {beside}: {text}");
            assert!(text.contains(&said), "{name} {beside}: {text}");
            assert!(!text.contains("not built yet"), "{name} {beside}: {text}");
            // Against the database.
            let p = built_from(&format!("rowid-db-{name}-{}", rest.len()), &[("t", ab, "")]);
            declare(&p, &[("t", &added, rest)], &[]);
            assert_eq!(code(&p.pbps(&["plan"])), 0, "{name} {beside}");
            refused_against_the_database(&p, &said);
        }
        // A drop, alone and beside a rebuild.
        for (rest, beside) in [("", "alone"), (UNIQUE_B, "beside a rebuild")] {
            let p = built_from(
                &format!("rowid-drop-{name}-{}", rest.len()),
                &[("t", &added, "")],
            );
            committed(&p);
            declare(&p, &[("t", ab, rest)], &[]);
            dropped(&p, &format!("main.t.{name}"));
            refused_beside(&p, &no_rebuild_for("drop", name));
            let _ = beside;
        }
    }
    // An ordinary column beside the same unique is no such refusal.
    let p = a_and_b("rowid-ordinary", "");
    declare(
        &p,
        &[("t", &format!("{ab}  c: {{type: integer}}\n"), UNIQUE_B)],
        &[],
    );
    one_plan(&p, "ordinary.plan.json", "constraint,table-rebuild");
    // A table created with such a column is planned, applied and verified.
    let p = SqliteProject::new("rowid-created");
    declare(
        &p,
        &[("t", "  rowid: {type: integer}\n  oid: {type: text}\n", "")],
        &[],
    );
    assert_eq!(code(&p.pbps(&["plan"])), 0);
    let boot = p.pbps(&["bootstrap", "--db", p.db_str(), "--create"]);
    assert_eq!(code(&boot), 0, "{}", stderr(&boot));
    let verified = p.pbps(&["verify", "--db", p.db_str()]);
    assert_eq!(code(&verified), 0, "{}", stderr(&verified));
}

/// Negatives of the refusals above: over the same names and columns, each
/// change that needs a rebuild is planned, applied and verified.
#[test]
fn a_rebuild_over_the_same_names_and_columns_is_planned_and_applied() {
    let was = "  a: {type: integer, nullable: false}\n  b: {type: integer, nullable: false}\n";
    let table = |columns: &str, key: &str, rest: &str| {
        format!("table: main.t\ncolumns:\n{columns}primary_key: [{key}]\n{rest}")
    };
    for (tag, now, allow) in [
        (
            "alias",
            table(
                &was.replacen("integer", "character varying(10)", 1),
                "a",
                "",
            ),
            "narrowing,table-rebuild",
        ),
        (
            "default",
            table(
                &was.replacen("nullable: false}", "nullable: false, default: \"7\"}", 1),
                "a",
                "",
            ),
            "table-rebuild",
        ),
        (
            "nullability",
            table(&was.replace("integer, nullable: false", "text"), "a", ""),
            "narrowing,table-rebuild",
        ),
        (
            "key-moved",
            table(was, "b", ""),
            "destructive,constraint,narrowing,table-rebuild",
        ),
        (
            "constraint",
            table(was, "a", "unique:\n  uq: [b]\n"),
            "constraint,table-rebuild",
        ),
    ] {
        let p = SqliteProject::new(&format!("same-columns-{tag}"));
        p.write_schema("main.t.yml", &table(was, "a", ""));
        assert_eq!(code(&p.pbps(&["plan"])), 0);
        let boot = p.pbps(&["bootstrap", "--db", p.db_str(), "--create"]);
        assert_eq!(code(&boot), 0, "{}", stderr(&boot));
        exec_sqlite(&p.db, "INSERT INTO t VALUES (1, 2)");
        p.write_schema("main.t.yml", &now);
        let (plan, said) = planned(&p, "same.plan.json", &[]);
        assert!(said.contains("rebuild table main.t "), "{tag}: {said}");
        applies_and_settles(&p, &plan, allow);
    }
}

const CHILD_OF_ITEMS: &str = "\
table: main.child
columns:
  id:
    type: integer
    nullable: false
  item_id:
    type: integer
    nullable: false
  code:
    type: text
    nullable: false
primary_key: [id]
unique:
  child_code: [code]
foreign_keys:
  fk_item:
    columns: [item_id]
    references: main.items(id)
";

/// What `plan --db` says, and whether it wrote the plan.
fn plan_db(p: &SqliteProject, name: &str) -> (i32, String, bool) {
    // The offline plan mints the identities of what was declared since.
    p.pbps(&["plan"]);
    let file = p.dir.join(name);
    let out = p.pbps(&["plan", "--db", p.db_str(), "--out", file.to_str().unwrap()]);
    let said = format!("{}\n{}", stdout(&out), stderr(&out));
    (code(&out), said, file.exists())
}

/// The differ plans a new table's foreign keys apart from its `CREATE`, and
/// SQLite writes them inside it, so the plan holds a change no statement of
/// its own does and no rebuild is needed: the drop-blocker check must not take
/// it for one (#3475 review, round 1).
#[test]
fn a_new_table_with_a_foreign_key_to_a_table_that_stands_is_planned() {
    let p = SqliteProject::new("new-child-existing-parent");
    p.bootstrap_starter();
    p.write_schema("main.child.yml", CHILD_OF_ITEMS);
    let (rc, said, wrote) = plan_db(&p, "child.plan.json");
    assert_eq!(rc, 0, "{said}");
    assert!(wrote, "{said}");
    assert!(!said.to_ascii_lowercase().contains("rebuild"), "{said}");
}

#[test]
fn a_new_table_with_a_foreign_key_to_a_new_table_is_planned() {
    let p = SqliteProject::new("new-child-new-parent");
    p.bootstrap_starter();
    p.write_schema(
        "main.parent.yml",
        "\
table: main.parent
columns:
  id:
    type: integer
    nullable: false
primary_key: [id]
unique:
  parent_id: [id]
",
    );
    p.write_schema(
        "main.child.yml",
        &CHILD_OF_ITEMS.replace("main.items(id)", "main.parent(id)"),
    );
    let (rc, said, wrote) = plan_db(&p, "child.plan.json");
    assert_eq!(rc, 0, "{said}");
    assert!(wrote, "{said}");
}

/// The other side of the same rule: a key added to a table that already
/// stands takes a rebuild, which a table with a foreign key gets like any other
/// (DEC-2950.43), here a key to the table itself.
#[test]
fn a_foreign_key_added_to_a_table_that_stands_is_planned_and_applied() {
    let p = SqliteProject::new("key-on-existing");
    p.write_schema(
        "main.items.yml",
        "\
table: main.items
columns:
  id:
    type: integer
    nullable: false
  other:
    type: integer
    nullable: true
primary_key: [id]
",
    );
    assert_eq!(code(&p.pbps(&["plan"])), 0);
    assert_eq!(
        code(&p.pbps(&["bootstrap", "--db", p.db_str(), "--create"])),
        0
    );
    exec_sqlite(&p.db, "INSERT INTO items VALUES (1, NULL), (2, 1)");
    p.write_schema(
        "main.items.yml",
        "\
table: main.items
columns:
  id:
    type: integer
    nullable: false
  other:
    type: integer
    nullable: true
primary_key: [id]
foreign_keys:
  fk_self:
    columns: [other]
    references: main.items(id)
",
    );
    let (rc, said, wrote) = plan_db(&p, "key.plan.json");
    assert_eq!(rc, 0, "{said}");
    assert!(wrote && !said.contains("not built yet"), "{said}");
    let plan = p.dir.join("key.plan.json");
    applies_and_settles(&p, &plan, "constraint,table-rebuild");
    // Negative: the key is enforced after the rebuild.
    let (held, _) = outcome(&p.db, "INSERT INTO items VALUES (3, 99)", "SELECT 'x'");
    assert!(
        !held,
        "an orphan row is refused by the key the rebuild wrote"
    );
}

/// A file holding `main.items`, keyed by text so that its rowids are its own,
/// and `main.tags`, whose key deletes with its item; and a saved plan that
/// rebuilds `main.items`. The differ plans no rebuild of a table with foreign
/// keys yet (item 8 of #2950), so the plan is the one that adds a column, with a
/// rebuild written before it by hand, which makes the addition its part.
struct HandRebuild {
    p: SqliteProject,
    plan: pbps_model::SavedPlan,
    uid: pbps_model::Uid,
    name: pbps_model::TableName,
    before: pbps_model::Table,
    after: pbps_model::Table,
    /// What the file held when the plan was made, beside the model: the order
    /// of the table's parts, and whether it had statistics.
    baseline: pbps_sqlite::rebuild::RebuildBaseline,
    /// Rebuilds of other tables, before and after this one's.
    earlier: Vec<pbps_model::Change>,
    later: Vec<pbps_model::Change>,
    /// The queries whose answers are the rows the file holds.
    rows: Vec<&'static str>,
}

const ITEM_ROWS: [&str; 2] = [
    "SELECT rowid || ':' || code || ':' || ifnull(name, '-') FROM items ORDER BY rowid",
    "SELECT id || ':' || item FROM tags ORDER BY id",
];

/// What `pbps` reads of the table `table` of the file.
/// The rowid columns a rebuild head states, asked as the differ asks them.
fn rowid_of(before: &pbps_model::Table, after: &pbps_model::Table) -> pbps_model::RowidColumns {
    use pbps_dialect::Dialect as _;
    let dialect = pbps_sqlite::dialect::Sqlite::default();
    pbps_model::RowidColumns::between(dialect.rowid_column(before), dialect.rowid_column(after))
}

fn read_table(db: &Path, table: &str) -> pbps_model::Table {
    let mut file =
        pbps_db::sqlite::Connection::open(db, pbps_db::sqlite::OpenMode::ExistingOnly).unwrap();
    let pulled = pbps_sqlite::catalog::introspect(&mut file).unwrap();
    pulled.schema.tables[&pbps_model::TableName::new("main", table)].clone()
}

fn read_baseline(db: &Path, table: &str) -> pbps_sqlite::rebuild::RebuildBaseline {
    let file =
        pbps_db::sqlite::Connection::open(db, pbps_db::sqlite::OpenMode::ExistingOnly).unwrap();
    pbps_sqlite::rebuild::baseline(&file, table, table)
        .unwrap()
        .expect("the table is there")
}

/// Statements of the test's own, on a connection that does not enforce keys.
fn batch(db: &Path, sql: &str) {
    let file =
        pbps_db::sqlite::Connection::open(db, pbps_db::sqlite::OpenMode::ExistingOnly).unwrap();
    file.execute_batch(&["PRAGMA foreign_keys = OFF; ", sql].concat())
        .unwrap_or_else(|e| panic!("{sql}: {e}"));
}

/// The answer to `statement` and then to `query`, on a copy of the file with
/// foreign keys enforced, so that asking changes nothing.
fn outcome(db: &Path, statement: &str, query: &str) -> (bool, Vec<String>) {
    let copy = db.with_extension("asked");
    std::fs::copy(db, &copy).unwrap();
    let file =
        pbps_db::sqlite::Connection::open(&copy, pbps_db::sqlite::OpenMode::ExistingOnly).unwrap();
    file.execute_batch("PRAGMA foreign_keys = ON").unwrap();
    let done = file.execute_batch(statement).is_ok();
    drop(file);
    let rows = names(&copy, query);
    std::fs::remove_file(&copy).unwrap();
    (done, rows)
}

/// The plan that adds the column `note` to the one table whose declaration the
/// caller has just given it, after any renames, with that table's name, identity and new column.
fn added_note(
    p: &SqliteProject,
) -> (
    pbps_model::SavedPlan,
    pbps_model::TableName,
    pbps_model::Uid,
    pbps_model::ColumnName,
    pbps_model::Column,
) {
    let added = p.pbps(&["plan"]);
    assert_eq!(code(&added), 0, "{}", stderr(&added));
    let (file, _) = planned(p, "note.plan.json", &[]);
    let plan: pbps_model::SavedPlan =
        serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    let added = plan.changes.changes.len() - renames(&plan);
    assert_eq!(added, 1, "renames and one change: {:?}", plan.changes);
    let added = plan.changes.changes.last().expect("a change");
    let pbps_model::Change::Column(pbps_model::ColumnChange::AddColumn {
        table,
        name,
        column,
        ..
    }) = &added.change
    else {
        panic!("an added column: {added:?}");
    };
    let (table, name, column) = (table.clone(), name.clone(), (**column).clone());
    let uid = uid_of(&plan, &table);
    (plan, table, uid, name, column)
}

/// How many table renames the plan starts with. A rebuild runs after them.
fn renames(plan: &pbps_model::SavedPlan) -> usize {
    let rename = |planned: &&pbps_model::PlannedChange| {
        matches!(
            planned.change,
            pbps_model::Change::Table(pbps_model::TableChange::RenameTable { .. })
        )
    };
    plan.changes.changes.iter().take_while(rename).count()
}

fn uid_of(plan: &pbps_model::SavedPlan, table: &pbps_model::TableName) -> pbps_model::Uid {
    plan.ids
        .tables
        .iter()
        .find_map(|(uid, held)| (held == table).then(|| uid.clone()))
        .expect("the table's identity")
}

const REBUILT: &str = "\
table: main.items
columns:
  code:
    type: text
    nullable: false
  name:
    type: text
    nullable: false
primary_key: [code]
unique:
  items_name: [name]
indexes:
  items_by_name:
    columns: [name]
";

const TAGS: &str = "\
table: main.tags
columns:
  id:
    type: integer
    nullable: false
  item:
    type: text
primary_key: [id]
foreign_keys:
  tags_item:
    columns: [item]
    references: main.items(code)
    on_delete: cascade
";

const SEEDED: [&str; 3] = [
    "INSERT INTO items (rowid, code, name) VALUES (17, 'a', 'a')",
    "INSERT INTO items (rowid, code, name) VALUES (40, 'b', 'b')",
    "INSERT INTO tags (id, item) VALUES (1, 'a'), (2, 'b')",
];

impl HandRebuild {
    fn new(tag: &str, tags: &str) -> Self {
        Self::holding(tag, tags, "text", SEEDED)
    }

    /// With `name` of another type, and rows of its own.
    fn holding(tag: &str, tags: &str, name_type: &str, rows: [&str; 3]) -> Self {
        let items = REBUILT.replace(
            "  name:\n    type: text",
            &["  name:\n    type: ", name_type].concat(),
        );
        let p = SqliteProject::new(tag);
        p.write_schema("main.items.yml", &items);
        p.write_schema("main.tags.yml", tags);
        let first = p.pbps(&["plan"]);
        assert_eq!(code(&first), 0, "{}", stderr(&first));
        let boot = p.pbps(&["bootstrap", "--db", p.db_str(), "--create"]);
        assert_eq!(code(&boot), 0, "{}", stderr(&boot));
        for row in rows {
            exec_sqlite(&p.db, row);
        }
        p.write_schema(
            "main.items.yml",
            &items.replace(
                "primary_key: [code]\n",
                "  note:\n    type: text\nprimary_key: [code]\n",
            ),
        );
        let (plan, name_of_table, uid, name, column) = added_note(&p);
        let required = |ty: &str| {
            let mut column = pbps_model::Column::new(ty.parse().unwrap());
            column.nullable = false;
            column
        };
        let mut before = pbps_model::Table::default();
        before.columns.insert("code".into(), required("text"));
        before.columns.insert("name".into(), required(name_type));
        before.primary_key = Some(pbps_model::PrimaryKey {
            name: None,
            columns: vec!["code".into()],
            filegroup: None,
            storage_parameters: Default::default(),
        });
        before.unique.insert(
            "items_name".into(),
            pbps_model::UniqueConstraint {
                columns: vec!["name".into()],
                storage_parameters: Default::default(),
                filegroup: None,
            },
        );
        before.indexes.insert("items_by_name".into(), by("name"));
        let mut after = before.clone();
        after.columns.insert(name, column);
        let baseline = read_baseline(&p.db, "items");
        Self {
            p,
            plan,
            uid,
            name: name_of_table,
            before,
            after,
            baseline,
            earlier: Vec::new(),
            later: Vec::new(),
            rows: ITEM_ROWS.to_vec(),
        }
    }

    /// A file holding `main.p`, the table `main.t` and `others`, where `remake`
    /// then writes `t` again so that its parts stand in an order of the test's;
    /// and a saved plan that rebuilds `t` with the column `note` added. `t` is
    /// its declaration's columns and the rest of it.
    fn ordered(tag: &str, t: [&str; 2], others: &[(&str, &str)], remake: &str) -> Self {
        let p = SqliteProject::new(tag);
        p.write_schema(
            "main.p.yml",
            "table: main.p\ncolumns:\n  id:\n    type: integer\n    nullable: false\n\
             primary_key: [id]\n",
        );
        p.write_schema("main.t.yml", &t.concat());
        for (file, yaml) in others {
            p.write_schema(file, yaml);
        }
        let first = p.pbps(&["plan"]);
        assert_eq!(code(&first), 0, "{}", stderr(&first));
        let boot = p.pbps(&["bootstrap", "--db", p.db_str(), "--create"]);
        assert_eq!(code(&boot), 0, "{}", stderr(&boot));
        batch(&p.db, remake);
        p.write_schema(
            "main.t.yml",
            &[t[0], "  note:\n    type: text\n", t[1]].concat(),
        );
        let (plan, name, uid, note, column) = added_note(&p);
        let before = read_table(&p.db, "t");
        let mut after = before.clone();
        after.columns.insert(note, column);
        let baseline = read_baseline(&p.db, "t");
        Self {
            p,
            plan,
            uid,
            name,
            before,
            after,
            baseline,
            earlier: Vec::new(),
            later: Vec::new(),
            rows: vec!["SELECT quote(a) || ':' || quote(b) FROM t ORDER BY rowid"],
        }
    }

    /// A file holding `main.t` with rows and statistics, and a saved plan that
    /// renames it to `main.{to}` and rebuilds it with the column `note` added.
    fn renamed(tag: &str, to: &str) -> Self {
        let p = SqliteProject::new(tag);
        let declared = |name: &str, note: &str| ["table: main.", name, &AB[13..], note].concat();
        p.write_schema("main.t.yml", &declared("t", ""));
        let first = p.pbps(&["plan"]);
        assert_eq!(code(&first), 0, "{}", stderr(&first));
        let boot = p.pbps(&["bootstrap", "--db", p.db_str(), "--create"]);
        assert_eq!(code(&boot), 0, "{}", stderr(&boot));
        batch(&p.db, "INSERT INTO t VALUES (1, 1), (2, 2); ANALYZE t");
        p.remove_schema("main.t.yml");
        p.write_schema(
            &["main.", to, ".yml"].concat(),
            &declared(to, "  note:\n    type: text\n"),
        );
        let renamed = p.pbps(&["rename-table", "main.t", &["main.", to].concat()]);
        assert_eq!(code(&renamed), 0, "{}", stderr(&renamed));
        let (plan, name, uid, note, column) = added_note(&p);
        assert_ne!(renames(&plan), 0, "{:?}", plan.changes);
        let before = read_table(&p.db, "t");
        let mut after = before.clone();
        after.columns.insert(note, column);
        let file =
            pbps_db::sqlite::Connection::open(&p.db, pbps_db::sqlite::OpenMode::ExistingOnly)
                .unwrap();
        let baseline = pbps_sqlite::rebuild::baseline(&file, "t", to)
            .unwrap()
            .expect("the table is there");
        drop(file);
        Self {
            p,
            plan,
            uid,
            name,
            before,
            after,
            baseline,
            earlier: Vec::new(),
            later: Vec::new(),
            rows: vec!["SELECT quote(a) || ':' || quote(b) FROM t ORDER BY rowid"],
        }
    }

    /// Reads again what the file holds beside the model, for a test that has
    /// changed it before the plan is taken to be made.
    fn read(&mut self) {
        self.baseline = read_baseline(&self.p.db, &self.name.name);
    }

    /// A rebuild of `table` with nothing changed.
    fn again(&self, table: &str) -> pbps_model::Change {
        let name = pbps_model::TableName::new("main", table);
        let held = read_table(&self.p.db, table);
        let baseline = read_baseline(&self.p.db, table);
        pbps_model::Change::Table(pbps_model::TableChange::RebuildTable {
            restated: Vec::new(),
            rowid: rowid_of(&held, &held),
            uid: uid_of(&self.plan, &name),
            name,
            before: Box::new(held.clone()),
            after: Box::new(held),
            layout: Box::new(baseline.layout),
            statistics: baseline.statistics,
            max_rows: pbps_model::DEFAULT_REBUILD_MAX_ROWS,
        })
    }

    /// The change that lets `name` hold NULL, which SQLite writes only by
    /// rebuilding.
    fn loosen(&mut self) {
        let column = self.name.column("name");
        let uid = self
            .plan
            .ids
            .columns
            .iter()
            .find_map(|(uid, held)| (*held == column).then(|| uid.clone()))
            .expect("the column's identity");
        self.after.columns["name"].nullable = true;
        self.part(pbps_model::Change::Column(
            pbps_model::ColumnChange::AlterColumnNullability {
                uid,
                column,
                ty: "text".parse().unwrap(),
                to_nullable: true,
                collation: None,
                through_external_partitions: false,
            },
        ));
    }

    /// Adds a part; the caller has made the same difference in `after`.
    fn part(&mut self, change: pbps_model::Change) {
        self.plan
            .changes
            .changes
            .push(pbps_model::PlannedChange::new(change));
    }

    fn apply(&self) -> Output {
        self.apply_allowing("table-rebuild,destructive,constraint,narrowing")
    }

    fn apply_allowing(&self, allow: &str) -> Output {
        apply_saved(&self.p, &self.saved(), allow)
    }

    /// The plan with its rebuilds, written to a file.
    fn saved(&self) -> PathBuf {
        let mut plan = self.plan.clone();
        let rebuild = pbps_model::Change::Table(pbps_model::TableChange::RebuildTable {
            restated: Vec::new(),
            rowid: rowid_of(&self.before, &self.after),
            uid: self.uid.clone(),
            name: self.name.clone(),
            before: Box::new(self.before.clone()),
            after: Box::new(self.after.clone()),
            layout: Box::new(self.baseline.layout.clone()),
            statistics: self.baseline.statistics,
            max_rows: pbps_model::DEFAULT_REBUILD_MAX_ROWS,
        });
        let first = self.earlier.iter().cloned().chain([rebuild]);
        let head = renames(&plan);
        for (at, change) in (head..).zip(first) {
            plan.changes
                .changes
                .insert(at, pbps_model::PlannedChange::new(change));
        }
        let later = self.later.iter().cloned();
        plan.changes
            .changes
            .extend(later.map(pbps_model::PlannedChange::new));
        let path = self.p.dir.join("rebuild.plan.json");
        std::fs::write(&path, serde_json::to_string_pretty(&plan).unwrap()).unwrap();
        path
    }

    /// What the file holds: its schema's text and both tables' rows.
    fn held(&self) -> Vec<String> {
        let mut held = schema_text(&self.p.db);
        for sql in &self.rows {
            held.extend(names(&self.p.db, sql));
        }
        held
    }

    fn refused(&self, words: &[&str]) {
        let held = self.held();
        let said = self.apply();
        assert_ne!(code(&said), 0, "{}", stdout(&said));
        for word in words {
            assert!(stderr(&said).contains(word), "{word}: {}", stderr(&said));
        }
        assert_eq!(self.held(), held, "the file is as it was");
    }
}

fn by(column: &str) -> pbps_model::Index {
    pbps_model::Index {
        columns: vec![pbps_model::IndexColumn {
            key: pbps_model::IndexKey::Column(column.into()),
            descending: false,
            opclass: None,
            collation: None,
            opclass_parameters: Default::default(),
        }],
        include: Vec::new(),
        unique: false,
        filter: None,
        method: Default::default(),
        storage_parameters: Default::default(),
        filegroup: None,
    }
}

#[test]
fn a_rebuild_keeps_the_rows_their_rowids_the_indexes_and_a_cascading_childs_rows() {
    let mut r = HandRebuild::new("rebuild-runs", TAGS);
    r.loosen();
    // The gate comes first: a rebuild is a risk of its own.
    let held = r.held();
    let unapproved = r.apply_allowing("destructive,constraint,narrowing");
    assert_ne!(code(&unapproved), 0, "{}", stdout(&unapproved));
    assert!(
        stderr(&unapproved).contains("table-rebuild"),
        "{}",
        stderr(&unapproved)
    );
    assert_eq!(r.held(), held, "the file is as it was");
    let applied = r.apply();
    assert_eq!(code(&applied), 0, "{}", stderr(&applied));
    assert_eq!(
        names(
            &r.p.db,
            "SELECT rowid || ':' || code || ':' || name FROM items ORDER BY rowid"
        ),
        ["17:a:a", "40:b:b"]
    );
    // Dropping the parent with enforcement on would have deleted these.
    assert_eq!(
        names(&r.p.db, "SELECT id || ':' || item FROM tags ORDER BY id"),
        ["1:a", "2:b"]
    );
    assert_eq!(
        names(
            &r.p.db,
            "SELECT name FROM sqlite_schema WHERE type = 'index' AND sql IS NOT NULL"
        ),
        ["items_by_name"]
    );
    assert_eq!(
        names(
            &r.p.db,
            "SELECT name || ':' || \"notnull\" FROM pragma_table_info('items')"
        ),
        ["code:1", "name:0", "note:0"]
    );
    r.p.write_schema(
        "main.items.yml",
        &REBUILT.replace(
            "    type: text\n    nullable: false\nprimary_key",
            "    type: text\n  note:\n    type: text\nprimary_key",
        ),
    );
    let verified = r.p.pbps(&["verify", "--db", r.p.db_str()]);
    assert_eq!(code(&verified), 0, "{}", stdout(&verified));
}

/// The index is created after the copy, the drop and the rename, so its failure
/// is as late as a statement's gets.
#[test]
fn a_statement_that_fails_inside_a_rebuild_leaves_the_file_as_it_was() {
    let mut r = HandRebuild::new("rebuild-fails", TAGS);
    let mut index = by("name");
    index.filter = Some("nope = 1".into());
    r.after.indexes.insert("items_bad".into(), index.clone());
    r.part(pbps_model::Change::Index(
        pbps_model::IndexChange::AddIndex {
            table: r.name.clone(),
            name: "items_bad".into(),
            index: Box::new(index),
            clustered: false,
            rehearsal: None,
        },
    ));
    r.refused(&["no such column: nope"]);
}

/// The text `'1'` matches the number `1.0` and not the text `'1.0'`, so the
/// retype orphans the child's rows. Nothing refuses them on the way: the keys
/// are off, and the declarations still hold. The verdict does.
#[test]
fn a_rebuild_that_breaks_another_tables_key_is_refused_by_name() {
    let tags = TAGS.replace("main.items(code)", "main.items(name)");
    let mut r = HandRebuild::holding(
        "rebuild-orphans",
        &tags,
        "real",
        [
            "INSERT INTO items (rowid, code, name) VALUES (17, 'a', 1)",
            "INSERT INTO items (rowid, code, name) VALUES (40, 'b', 2)",
            "INSERT INTO tags (id, item) VALUES (1, '1'), (2, '2')",
        ],
    );
    let column = r.name.column("name");
    let uid = r
        .plan
        .ids
        .columns
        .iter()
        .find_map(|(uid, held)| (*held == column).then(|| uid.clone()))
        .expect("the column's identity");
    r.after.columns["name"].ty = "text".parse().unwrap();
    r.part(pbps_model::Change::Column(
        pbps_model::ColumnChange::AlterColumnType {
            uid,
            column,
            from: "real".parse().unwrap(),
            to: "text".parse().unwrap(),
            from_nullable: false,
            to_nullable: false,
            from_collation: None,
            to_collation: None,
            through_external_partitions: false,
            using: None,
        },
    ));
    let retyped = r.plan.changes.changes.last_mut().expect("the part");
    retyped.risks.insert(pbps_model::RiskClass::Narrowing);
    // Statistics no `ANALYZE` of these rows would write, so that one which
    // stayed would show. The verdict runs after the rebuild's `ANALYZE`.
    batch(
        &r.p.db,
        "ANALYZE items; UPDATE sqlite_stat1 SET stat = '999 9' WHERE tbl = 'items'",
    );
    r.read();
    let statistics = names(&r.p.db, STATS);
    r.refused(&["no longer resolve", "tags(item) -> items(name)"]);
    assert_eq!(names(&r.p.db, STATS), statistics);
}

/// A part drops nothing in place, so what refuses a dropped unique constraint
/// in place says nothing here; the database read back still refuses the key
/// that is left over nothing unique.
#[test]
fn a_rebuild_that_leaves_out_the_constraint_another_tables_key_needs_is_refused() {
    let tags = TAGS.replace("main.items(code)", "main.items(name)");
    let mut r = HandRebuild::new("rebuild-unkeyed", &tags);
    r.after.unique.remove("items_name");
    r.part(pbps_model::Change::Constraint(
        pbps_model::ConstraintChange::DropUnique {
            table: r.name.clone(),
            name: "items_name".into(),
        },
    ));
    r.refused(&["tags_item", "foreign key mismatch"]);
}

#[test]
fn a_rebuild_that_would_lose_a_trigger_is_refused_before_it_starts() {
    let mut r = HandRebuild::new("rebuild-trigger", TAGS);
    r.loosen();
    exec_sqlite(
        &r.p.db,
        "CREATE TRIGGER kept AFTER INSERT ON items BEGIN SELECT 1; END",
    );
    r.refused(&["the trigger `kept` is on the table and the plan does not list it"]);
}

/// Without the rebuild's mark a plan is staged or exported as any other, so
/// both still refuse it.
#[test]
fn a_staged_rebuild_is_refused_before_anything_runs() {
    let r = HandRebuild::new("rebuild-staged", TAGS);
    let mut staged = r.plan.clone();
    staged.mode = pbps_model::PlanMode::Staged;
    staged.changes.changes = vec![pbps_model::PlannedChange::new(pbps_model::Change::Table(
        pbps_model::TableChange::RebuildTable {
            restated: Vec::new(),
            rowid: rowid_of(&r.before, &r.before),
            uid: r.uid.clone(),
            name: r.name.clone(),
            before: Box::new(r.before.clone()),
            after: Box::new(r.before.clone()),
            layout: Box::new(r.baseline.layout.clone()),
            statistics: false,
            max_rows: pbps_model::DEFAULT_REBUILD_MAX_ROWS,
        },
    ))];
    let path = r.p.dir.join("staged.plan.json");
    std::fs::write(&path, serde_json::to_string_pretty(&staged).unwrap()).unwrap();
    let held = r.held();
    let checksum = plan_checksum(&path);
    let said = r.p.pbps(&[
        "apply",
        "--db",
        r.p.db_str(),
        "--plan",
        path.to_str().unwrap(),
        "--checksum",
        &checksum,
        "--allow",
        "table-rebuild",
        "--staged",
    ]);
    assert_ne!(code(&said), 0, "{}", stdout(&said));
    assert!(
        stderr(&said).contains("a table rebuild requires a transactional plan"),
        "{}",
        stderr(&said)
    );
    assert_eq!(r.held(), held);
}

/// `t(a, b)` with what `rest` declares of it.
const AB: &str = "table: main.t\ncolumns:\n  a:\n    type: integer\n  b:\n    type: integer\n";

/// Writes `t` again as `create` says, keeping the rows `rows`, with the
/// `indexes` made in that order.
fn remake(create: &str, rows: &str, indexes: &str) -> String {
    format!("DROP TABLE t; {create}; INSERT INTO t (a, b) VALUES {rows}; {indexes}")
}

/// Applies the rebuild and asks that `statement` answers as it did before it:
/// the rebuild kept the order that decides it.
fn kept(r: &HandRebuild, statement: &str, query: &str) -> (bool, Vec<String>) {
    let before = outcome(&r.p.db, statement, query);
    let applied = r.apply();
    assert_eq!(code(&applied), 0, "{}", stderr(&applied));
    assert!(
        names(&r.p.db, "SELECT name FROM pragma_table_info('t')").contains(&"note".to_owned()),
        "the table was written again"
    );
    assert_eq!(outcome(&r.p.db, statement, query), before, "{statement}");
    before
}

#[test]
fn a_rebuild_leaves_a_delete_over_two_keys_of_one_child_as_it_was() {
    let rest = "foreign_keys:\n  \
                by_a:\n    columns: [a]\n    references: main.p(id)\n    on_delete: restrict\n  \
                on_b:\n    columns: [b]\n    references: main.p(id)\n    on_delete: cascade\n";
    // The file declares the cascading key first, against the order of the names.
    let create = "CREATE TABLE t (a integer, b integer, \
                  CONSTRAINT on_b FOREIGN KEY (b) REFERENCES p(id) ON DELETE CASCADE, \
                  CONSTRAINT by_a FOREIGN KEY (a) REFERENCES p(id) ON DELETE RESTRICT)";
    let remade = ["INSERT INTO p VALUES (1); ", &remake(create, "(1, 1)", "")].concat();
    let r = HandRebuild::ordered("order-keys", [AB, rest], &[], &remade);
    let delete = "DELETE FROM p";
    let (allowed, _) = kept(&r, delete, "SELECT quote(a) FROM t");
    assert!(
        !allowed,
        "refused by the cascade's own restriction, as before"
    );

    // Negative: carried the other way round, it is not the file's order.
    let mut r = HandRebuild::ordered("order-keys-moved", [AB, rest], &[], &remade);
    r.baseline.layout.foreign_keys.reverse();
    r.refused(&["its foreign keys", "plan again", "nothing was changed"]);
}

/// An upsert with no target updates the row of the rule checked first, which
/// is the one made last.
#[test]
fn a_rebuild_leaves_an_untargeted_upsert_on_the_row_it_updated() {
    let upsert = "INSERT INTO t (a, b) VALUES (1, 2) ON CONFLICT DO UPDATE SET b = b + 10";
    let query = "SELECT a || ':' || b FROM t ORDER BY a";
    let rows = "(1, 1), (2, 2)";
    let plain = "CREATE TABLE t (a integer, b integer)";
    let index = |name: &str| {
        format!(
            "  {name}:\n    columns: [{name_column}]\n    unique: true\n",
            name_column = if name == "ib" { "b" } else { "a" }
        )
    };
    let rest = ["indexes:\n", &index("ia"), &index("ib"), &index("ic")].concat();
    let on = |name: &str| {
        let column = if name == "ib" { "b" } else { "a" };
        format!("CREATE UNIQUE INDEX {name} ON t ({column});")
    };
    // Each made in an order that is not that of the names, the last over the
    // other column than the last name's.
    for (tag, made) in [
        ("order-indexes", ["ic", "ia", "ib"]),
        ("order-indexes-apart", ["ia", "ib", "ic"]),
        ("order-indexes-twin", ["ib", "ic", "ia"]),
    ] {
        let remade = remake(plain, rows, &made.map(on).concat());
        let r = HandRebuild::ordered(tag, [AB, &rest], &[], &remade);
        kept(&r, upsert, query);
        assert_eq!(
            names(
                &r.p.db,
                "SELECT name FROM sqlite_schema WHERE type = 'index' ORDER BY rowid"
            )
            .iter()
            .filter(|name| name.starts_with('i'))
            .collect::<Vec<_>>(),
            made
        );
    }

    // A key that is not the rowid made after a unique constraint.
    let keyed = "table: main.t\ncolumns:\n  a:\n    type: integer\n  b:\n    type: text\n    \
                 nullable: false\n";
    let rest = "primary_key: [b]\nunique:\n  ua: [a]\n";
    let create = "CREATE TABLE t (a integer, b text NOT NULL, CONSTRAINT ua UNIQUE (a), \
                  PRIMARY KEY (b))";
    let remade = remake(create, "(1, '1'), (2, '2')", "");
    let r = HandRebuild::ordered("order-key-after", [keyed, rest], &[], &remade);
    let upsert = "INSERT INTO t (a, b) VALUES (1, '2') ON CONFLICT DO UPDATE SET a = a + 10";
    let covered = "SELECT l.name || ':' || i.name FROM pragma_index_list('t') AS l, \
                   pragma_index_info(l.name) AS i ORDER BY 1";
    let indexed = names(&r.p.db, covered);
    assert_eq!(
        indexed,
        ["sqlite_autoindex_t_1:a", "sqlite_autoindex_t_2:b"]
    );
    let (_, updated) = kept(&r, upsert, query);
    assert_eq!(names(&r.p.db, covered), indexed);
    assert_eq!(updated, ["1:1", "12:2"], "the primary key's row");
    assert_eq!(
        names(
            &r.p.db,
            "SELECT name FROM pragma_index_list('t') ORDER BY seq"
        ),
        ["sqlite_autoindex_t_2", "sqlite_autoindex_t_1"]
    );
}

/// `OR IGNORE` skips the row at the first check that fails, so a later one
/// that would raise is never reached.
#[test]
fn a_rebuild_leaves_checks_asked_in_the_order_they_were() {
    let rest = "checks:\n  r: \"abs(a) > 0\"\n  z: \"a > 0\"\n";
    let create = "CREATE TABLE t (a integer, b integer, CONSTRAINT z CHECK (a > 0), \
                  CONSTRAINT r CHECK (abs(a) > 0))";
    let r = HandRebuild::ordered(
        "order-checks",
        [AB, rest],
        &[],
        &remake(create, "(1, 1)", ""),
    );
    let insert = "INSERT OR IGNORE INTO t (a, b) VALUES (-9223372036854775808, 2)";
    let (skipped, rows) = kept(&r, insert, "SELECT quote(a) FROM t");
    assert!(skipped, "the row is skipped, not an error");
    assert_eq!(rows, ["1"]);
}

#[test]
fn a_file_whose_order_moved_after_planning_is_refused_unchanged() {
    let rest = "indexes:\n  ia:\n    columns: [a]\n  ib:\n    columns: [b]\n";
    let made = remake(
        "CREATE TABLE t (a integer, b integer)",
        "(1, 1)",
        "CREATE INDEX ib ON t (b); CREATE INDEX ia ON t (a);",
    );
    let r = HandRebuild::ordered("order-moved", [AB, rest], &[], &made);
    batch(&r.p.db, "DROP INDEX ib; CREATE INDEX ib ON t (b)");
    r.refused(&["its indexes", "plan again", "nothing was changed"]);
}

/// A second child of `p` that follows `t`, so which of the two is newer shows.
const Y: (&str, &str) = (
    "main.y.yml",
    "table: main.y\ncolumns:\n  p:\n    type: integer\n  t:\n    type: integer\nforeign_keys:\n  \
     y_p:\n    columns: [p]\n    references: main.p(id)\n    on_delete: restrict\n  \
     y_t:\n    columns: [t]\n    references: main.t(a)\n    on_delete: cascade\n",
);

fn two_children(tag: &str) -> HandRebuild {
    let rest = "unique:\n  ua: [a]\nforeign_keys:\n  \
                t_p:\n    columns: [a]\n    references: main.p(id)\n    on_delete: cascade\n";
    // `bootstrap` makes `t` before `y`, and the rows go in after both.
    let rows = "INSERT INTO p VALUES (1); INSERT INTO t (a, b) VALUES (1, 1); \
                INSERT INTO y VALUES (1, 1)";
    let mut r = HandRebuild::ordered(tag, [AB, rest], &[Y], rows);
    assert_eq!(
        names(
            &r.p.db,
            "SELECT name FROM sqlite_schema WHERE type = 'table' AND name IN ('t', 'y') \
             ORDER BY rowid"
        ),
        ["t", "y"]
    );
    r.rows.push("SELECT quote(p) FROM y");
    r
}

#[test]
fn a_rebuild_that_would_change_which_connected_child_is_newer_is_refused_naming_both() {
    let r = two_children("order-tables");
    r.refused(&[
        "`main.t` and `main.y` both have foreign keys to `p`",
        "`y` was made after `t`",
        "nothing was changed",
    ]);
}

#[test]
fn connected_children_rebuilt_in_the_order_they_were_made_keep_their_delete() {
    let mut r = two_children("order-tables-both");
    r.later = vec![r.again("y")];
    let delete = "DELETE FROM p";
    kept(&r, delete, "SELECT quote(a) FROM t");

    // Negative: the other way round would make `t` the newer.
    let mut r = two_children("order-tables-turned");
    r.earlier = vec![r.again("y")];
    r.refused(&["`y` was made after `t`"]);
}

/// The children above with nothing between them, and a plan that creates a
/// trigger on `on` after the rebuild.
fn two_children_and_a_trigger(tag: &str, on: &str) -> HandRebuild {
    const APART: (&str, &str) = (
        "main.y.yml",
        "table: main.y\ncolumns:\n  p:\n    type: integer\nforeign_keys:\n  \
         y_p:\n    columns: [p]\n    references: main.p(id)\n    on_delete: cascade\n",
    );
    let rest = "unique:\n  ua: [a]\nforeign_keys:\n  \
                t_p:\n    columns: [a]\n    references: main.p(id)\n    on_delete: cascade\n";
    let rows = "INSERT INTO p VALUES (1); INSERT INTO t (a, b) VALUES (1, 1); \
                INSERT INTO y VALUES (1)";
    let mut r = HandRebuild::ordered(tag, [AB, rest], &[APART], rows);
    r.rows.push("SELECT quote(p) FROM y");
    r.later = vec![pbps_model::Change::Module(
        pbps_model::ModuleChange::CreateModule {
            id: pbps_model::ModuleId::Trigger {
                on: pbps_model::ObjectName::new("main", on),
                name: "sees".into(),
            },
            module: Box::new(pbps_model::Module {
                kind: pbps_model::ModuleKind::Trigger,
                description: None,
                options: Default::default(),
                definition: format!("AFTER DELETE ON {on} BEGIN SELECT 1; END"),
            }),
        },
    )];
    r
}

#[test]
fn a_trigger_the_plan_creates_is_there_when_the_order_of_the_children_is_asked() {
    let r = two_children_and_a_trigger("order-trigger", "y");
    r.refused(&[
        "`main.t` and `main.y` both have foreign keys to `p`",
        "`y` was made after `t`",
        "nothing was changed",
    ]);

    // Negative: on a table neither child reaches, it changes nothing.
    let r = two_children_and_a_trigger("order-trigger-elsewhere", "p");
    let applied = r.apply();
    assert_eq!(code(&applied), 0, "{}", stderr(&applied));
}

const STATS: &str =
    "SELECT tbl || ':' || ifnull(idx, '-') || ':' || stat FROM sqlite_stat1 ORDER BY 1";

#[test]
fn a_table_that_had_statistics_has_them_after_its_rebuild_and_the_plan_shows_it() {
    let mut r = HandRebuild::new("rebuild-statistics", TAGS);
    r.loosen();
    batch(&r.p.db, "ANALYZE items");
    r.read();
    assert!(r.baseline.statistics);
    let held = names(&r.p.db, STATS);
    assert!(!held.is_empty());
    let shown =
        r.p.pbps(&["explain", "--plan", r.saved().to_str().unwrap()]);
    assert_eq!(code(&shown), 0, "{}", stderr(&shown));
    assert!(stdout(&shown).contains("ANALYZE"), "{}", stdout(&shown));
    let applied = r.apply();
    assert_eq!(code(&applied), 0, "{}", stderr(&applied));
    assert_eq!(names(&r.p.db, STATS), held);

    // Negative: with none before, none are made, and the table of them neither.
    let mut r = HandRebuild::new("rebuild-no-statistics", TAGS);
    r.loosen();
    let shown =
        r.p.pbps(&["explain", "--plan", r.saved().to_str().unwrap()]);
    assert_eq!(code(&shown), 0, "{}", stderr(&shown));
    assert!(!stdout(&shown).contains("ANALYZE"), "{}", stdout(&shown));
    let applied = r.apply();
    assert_eq!(code(&applied), 0, "{}", stderr(&applied));
    assert!(
        names(
            &r.p.db,
            "SELECT name FROM sqlite_schema WHERE name LIKE 'sqlite_stat%'"
        )
        .is_empty()
    );
}

/// What stands under the old name is orphaned by the rename, or, where only the
/// case changes, still read by the planner. The rebuild loses neither, so it
/// adds none beside them.
#[test]
fn a_renamed_table_is_rebuilt_and_the_statistics_under_its_old_name_stay_as_they_were() {
    for (tag, to) in [("rebuild-renamed", "u"), ("rebuild-recased", "T")] {
        let r = HandRebuild::renamed(tag, to);
        assert!(!r.baseline.statistics, "{to}");
        let held = names(&r.p.db, STATS);
        assert!(held.iter().all(|row| row.starts_with("t:")), "{held:?}");
        assert!(!held.is_empty());
        let applied = r.apply_allowing("rename,table-rebuild");
        assert_eq!(code(&applied), 0, "{}", stderr(&applied));
        assert_eq!(names(&r.p.db, STATS), held, "{to}");
        assert_eq!(
            names(
                &r.p.db,
                &["SELECT name FROM pragma_table_info('", to, "')"].concat()
            ),
            ["a", "b", "note"]
        );
    }
}

/// `ANALYZE` writes no row for an empty table, so old ones are not replaced
/// (DEC-3291.4).
#[test]
fn a_table_emptied_since_it_was_analyzed_is_rebuilt_with_no_statistics() {
    let mut r = HandRebuild::new("rebuild-emptied", TAGS);
    r.loosen();
    batch(
        &r.p.db,
        "ANALYZE items; DELETE FROM tags; DELETE FROM items",
    );
    r.read();
    assert!(r.baseline.statistics);
    let applied = r.apply();
    assert_eq!(code(&applied), 0, "{}", stderr(&applied));
    assert!(names(&r.p.db, STATS).is_empty());
}

#[test]
fn statistics_gained_after_planning_are_refused() {
    let mut r = HandRebuild::new("rebuild-statistics-gained", TAGS);
    r.loosen();
    batch(&r.p.db, "ANALYZE items");
    r.refused(&["has statistics and had none", "nothing was changed"]);
}

#[test]
fn server_only_commands_and_flags_refuse_by_name_on_sqlite() {
    let p = SqliteProject::new("server-only");
    p.bootstrap_starter();
    let db = p.db_str().to_owned();

    let cases: Vec<(&str, Vec<&str>)> = vec![
        (
            "plan --resolve-with",
            vec!["plan", "--db", &db, "--resolve-with", "scratch"],
        ),
        (
            "plan --resolve-with --no-rehearse",
            vec![
                "plan",
                "--db",
                &db,
                "--resolve-with",
                "scratch",
                "--no-rehearse",
            ],
        ),
        (
            "plan --assert",
            vec!["plan", "--db", &db, "--assert", "missing.sql"],
        ),
        ("plan --dev", vec!["plan", "--dev", "docker://postgres:18"]),
        ("rename-role", vec!["rename-role", "old_r", "new_r"]),
        (
            "drop-role",
            vec!["drop-role", "old_r", "--reason", "cleanup"],
        ),
        (
            "drop-extension",
            vec!["drop-extension", "citext", "--reason", "cleanup"],
        ),
        (
            "drop-search",
            vec!["drop-search", "config main.docs", "--reason", "cleanup"],
        ),
        (
            "drop-exclusion",
            vec!["drop-exclusion", "main.items", "ex1", "--reason", "cleanup"],
        ),
        (
            "move-rows",
            vec![
                "move-rows",
                "main.items",
                "--max-rows",
                "10",
                "--reason",
                "cleanup",
            ],
        ),
        (
            "convert",
            vec!["convert", "main.items.name", "--using", "name"],
        ),
        (
            "rebuild-table",
            vec![
                "rebuild-table",
                "main.items",
                "--max-rows",
                "10",
                "--reason",
                "cleanup",
            ],
        ),
        (
            "rebuild-table --withdraw",
            vec!["rebuild-table", "main.items", "--withdraw"],
        ),
        (
            "partitions extend",
            vec![
                "partitions",
                "extend",
                "main.items",
                "--every",
                "1month",
                "--until",
                "2028-01-01",
            ],
        ),
        ("resolver externals", vec!["resolver", "externals"]),
        ("test", vec!["test"]),
        (
            "test fixtures repin",
            vec![
                "test",
                "fixtures",
                "repin",
                "--at",
                "0000000000000000000000000000000000000000",
                "foo",
            ],
        ),
        (
            "pull --data",
            vec!["pull", "--db", &db, "--data", "main.items"],
        ),
        (
            "pull --partitions-external",
            vec!["pull", "--db", &db, "--partitions-external", "main.items"],
        ),
        (
            "pull --extension",
            vec!["pull", "--db", &db, "--extension", "citext"],
        ),
        (
            "intent --drop-role",
            vec!["intent", "--drop-role", "old_r", "cleanup"],
        ),
        (
            "intent --rename-type",
            vec!["intent", "--rename-type", "main.e1", "main.e2"],
        ),
    ];

    for (label, args) in &cases {
        let out = p.pbps(args);
        assert_ne!(code(&out), 0, "{label} unexpectedly succeeded");
        let combined = format!("{}\n{}", stdout(&out), stderr(&out));
        assert!(
            combined.to_ascii_lowercase().contains("sqlite"),
            "{label} refusal did not name SQLite:\n{combined}"
        );
    }

    // Negative (the mirror refusal): `bootstrap --create` is refused on server engines by name.
    for (dialect, engine_word) in [("postgres", "PostgreSQL"), ("mssql", "SQL Server")] {
        let server_proj = p.dir.join(format!("srv-{dialect}"));
        std::fs::create_dir_all(server_proj.join("schema")).unwrap();
        std::fs::write(
            server_proj.join("pbps.yml"),
            format!("dialect: {dialect}\n"),
        )
        .unwrap();
        let out = run_pbps(
            &p.dir.path,
            &[
                "--project",
                server_proj.to_str().unwrap(),
                "bootstrap",
                "--db",
                "Server=127.0.0.1,1;Database=x",
                "--create",
            ],
            &[],
        );
        assert_ne!(code(&out), 0);
        assert!(
            stderr(&out).contains(engine_word) && stderr(&out).contains("--create"),
            "{dialect}: {}",
            stderr(&out)
        );
    }
}

#[test]
fn plan_base_refuses_snapshots_from_other_engines_and_accepts_sqlite() {
    let ws = TempDir::new("snapshot-dialect");

    let make_project = |dialect: &str, file: &str, yaml: &str| {
        let root = ws.join(dialect);
        std::fs::create_dir_all(root.join("schema")).unwrap();
        std::fs::write(root.join("pbps.yml"), format!("dialect: {dialect}\n")).unwrap();
        std::fs::write(root.join("schema").join(file), yaml).unwrap();
        let loaded = pbps_load::load_schema_dir(&root.join("schema")).unwrap();
        let snap = StateSnapshot::new(
            StateKind::Apply,
            dialect,
            loaded.schema,
            IdsFile::default(),
            "flow-sqlite-test",
        );
        let snap_path = ws.join(format!("{dialect}.state.json"));
        std::fs::write(&snap_path, serde_json::to_string_pretty(&snap).unwrap()).unwrap();
        (root, snap_path)
    };

    let (sqlite_root, sqlite_snap) = make_project("sqlite", "main.items.yml", ITEMS_TABLE);
    let (pg_root, pg_snap) = make_project(
        "postgres",
        "app.items.yml",
        "table: app.items\ncolumns:\n  id: { type: integer, nullable: false }\nprimary_key: [id]\n",
    );
    let (ms_root, ms_snap) = make_project(
        "mssql",
        "dbo.items.yml",
        "table: dbo.items\ncolumns:\n  id: { type: int, nullable: false }\nprimary_key: [id]\n",
    );

    // Every cross-engine pair involving SQLite is refused naming both engines.
    for (src_name, snap, dst_name, dst_root) in [
        ("sqlite", &sqlite_snap, "postgres", &pg_root),
        ("sqlite", &sqlite_snap, "mssql", &ms_root),
        ("postgres", &pg_snap, "sqlite", &sqlite_root),
        ("mssql", &ms_snap, "sqlite", &sqlite_root),
    ] {
        let out = run_pbps(
            &ws.path,
            &[
                "--project",
                dst_root.to_str().unwrap(),
                "plan",
                "--base",
                snap.to_str().unwrap(),
            ],
            &[],
        );
        assert_ne!(code(&out), 0, "{src_name} -> {dst_name} should refuse");
        let err = stderr(&out);
        assert!(
            err.contains(src_name) && err.contains(dst_name),
            "{src_name} -> {dst_name}: expected both engine names in:\n{err}"
        );
    }

    // Positive: SQLite snapshot against SQLite project succeeds.
    let ok = run_pbps(
        &ws.path,
        &[
            "--project",
            sqlite_root.to_str().unwrap(),
            "plan",
            "--base",
            sqlite_snap.to_str().unwrap(),
        ],
        &[],
    );
    assert_eq!(code(&ok), 0, "{}", stderr(&ok));
}

#[test]
fn mistyped_db_path_never_creates_a_file_across_every_command() {
    let p = SqliteProject::new("no-create");
    p.bootstrap_starter();

    // Prepare a real saved plan for `apply` and `explain --db`.
    p.write_schema(
        "main.items.yml",
        "\
table: main.items
columns:
  id:
    type: integer
    nullable: false
  name:
    type: text
    nullable: false
  note:
    type: text
    nullable: true
primary_key: [id]
",
    );
    assert_eq!(code(&p.pbps(&["plan"])), 0);
    let plan_file = p.dir.join("change.plan.json");
    assert_eq!(
        code(&p.pbps(&[
            "plan",
            "--db",
            p.db_str(),
            "--out",
            plan_file.to_str().unwrap()
        ])),
        0
    );
    let chk = plan_checksum(&plan_file);
    let plan_s = plan_file.to_str().unwrap().to_owned();

    let commands: Vec<(&str, Vec<String>)> = vec![
        ("bootstrap (no --create)", vec!["bootstrap".into()]),
        ("plan", vec!["plan".into()]),
        (
            "apply",
            vec![
                "apply".into(),
                "--plan".into(),
                plan_s.clone(),
                "--checksum".into(),
                chk.clone(),
            ],
        ),
        ("verify", vec!["verify".into()]),
        ("doctor", vec!["doctor".into()]),
        ("pull", vec!["pull".into()]),
        ("snapshot", vec!["snapshot".into()]),
        (
            "baseline",
            vec!["baseline".into(), "--reason".into(), "test".into()],
        ),
        ("unlock", vec!["unlock".into()]),
        (
            "explain --db",
            vec!["explain".into(), "--plan".into(), plan_s.clone()],
        ),
        ("state list", vec!["state".into(), "list".into()]),
        (
            "state show",
            vec!["state".into(), "show".into(), "1".into()],
        ),
        (
            "state diff",
            vec!["state".into(), "diff".into(), "1".into()],
        ),
        (
            "state export",
            vec!["state".into(), "export".into(), "1".into()],
        ),
        (
            "state prune",
            vec!["state".into(), "prune".into(), "--keep".into(), "1".into()],
        ),
    ];

    for (idx, (label, base_args)) in commands.iter().enumerate() {
        let missing = p.dir.join(format!("typo-{idx}.db"));
        let mut args: Vec<&str> = base_args.iter().map(String::as_str).collect();
        args.push("--db");
        args.push(missing.to_str().unwrap());
        let out = p.pbps(&args);
        // `explain` always exits 0 by design (SPEC §9.6) and reports the target
        // unreachable; every other connected command exits non-zero.
        if *label == "explain --db" {
            assert_eq!(
                code(&out),
                0,
                "explain --db should exit 0: {}",
                stderr(&out)
            );
        } else {
            assert_ne!(code(&out), 0, "{label} should fail on missing file");
        }
        assert!(
            !missing.exists(),
            "{label} created a file for a mistyped --db path!"
        );
    }

    // Negative: special SQLite strings (`""`, `":memory:"`, `"file:..."`) are also refused cleanly.
    for bad in ["", ":memory:", "file:should-not-create.db"] {
        let out = p.pbps(&["plan", "--db", bad]);
        assert_ne!(code(&out), 0, "expected refusal for `{bad}`");
        assert!(
            !stderr(&out).contains("open_in_memory"),
            "internal API name leaked for `{bad}`: {}",
            stderr(&out)
        );
    }
    assert!(!p.dir.join("should-not-create.db").exists());
}

#[test]
fn validate_matches_every_declared_object_kind_in_the_sqlite_support_table() {
    // Pins the SQLite column of `docs/STATUS.md` against real `pbps validate`:
    // `table:`, `view:` and `trigger:` succeed (a trigger is held in part);
    // all other declaration kinds are refused.
    let ok = SqliteProject::new("support-ok");
    ok.write_schema("main.items.yml", ITEMS_TABLE);
    ok.write_schema("main.v_items.yml", ITEMS_VIEW);
    ok.write_schema(
        "tr.yml",
        "trigger: main.tr\non: main.items\ndefinition: AFTER INSERT ON items BEGIN SELECT 1; END\n",
    );
    let out = ok.pbps(&["validate"]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));

    let refused_kinds: &[(&str, &str)] = &[
        ("procedure", "procedure: main.p\ndefinition: SELECT 1\n"),
        ("function", "function: main.f\ndefinition: SELECT 1\n"),
        (
            "extension",
            "extension: citext\nschema: main\nversion: \"1.6\"\n",
        ),
        ("role", "role: reader\n"),
        ("enum", "enum: main.mood\nvalues: [happy, sad]\n"),
        ("domain", "domain: main.posint\ntype: integer\n"),
        (
            "text_search_config",
            "text_search_config: main.docs\nparser: default\n",
        ),
        (
            "text_search_dictionary",
            "text_search_dictionary: main.dict\ntemplate: simple\n",
        ),
        ("sequence", "sequence: main.seq\ntype: bigint\n"),
        (
            "dependency",
            "dependency: other.main.ext\nkind: table\ncolumns:\n  id: { type: integer, nullable: false }\n",
        ),
    ];

    for (kind, yaml) in refused_kinds {
        let proj = SqliteProject::new(&format!("support-{kind}"));
        proj.write_schema("main.items.yml", ITEMS_TABLE);
        proj.write_schema(&format!("{kind}.yml"), yaml);
        let out = proj.pbps(&["validate"]);
        assert_ne!(
            code(&out),
            0,
            "`{kind}:` must be refused by SQLite validate; stdout={}",
            stdout(&out)
        );
    }

    // Negative: non-`main` schema and `data:` are refused naming sqlite.
    for (tag, yaml) in [
        (
            "non-main",
            "table: app.items\ncolumns:\n  id: { type: integer, nullable: false }\nprimary_key: [id]\n",
        ),
        (
            "data",
            "table: main.items\ncolumns:\n  id: { type: integer, nullable: false }\nprimary_key: [id]\ndata:\n  mode: exact\n  rows:\n    - { id: 1 }\n",
        ),
    ] {
        let proj = SqliteProject::new(&format!("support-{tag}"));
        proj.write_schema("main.items.yml", yaml);
        let out = proj.pbps(&["validate"]);
        assert_ne!(code(&out), 0, "{tag} must be refused");
        let combined = format!("{}\n{}", stdout(&out), stderr(&out));
        assert!(
            combined.to_ascii_lowercase().contains("sqlite"),
            "{tag} refusal did not name sqlite:\n{combined}"
        );
    }
}

/// SQLite keeps a view's text without its `;` and without the line ending a
/// `definition: |` block closes with, and neither the apply's read-back nor
/// the next plan may call that a change.
#[test]
fn a_view_declared_with_a_terminator_and_a_closing_line_ending_applies_and_verifies_clean() {
    let p = SqliteProject::new("view-block");
    p.bootstrap_starter();
    p.write_schema(
        "main.v_items.yml",
        "view: main.v_items\ndefinition: |\n  SELECT id\n    FROM main.items;\n",
    );
    assert_eq!(code(&p.pbps(&["plan"])), 0);
    let plan_file = p.dir.join("view.plan.json");
    let planned = p.pbps(&[
        "plan",
        "--db",
        p.db_str(),
        "--out",
        plan_file.to_str().unwrap(),
    ]);
    assert_eq!(code(&planned), 0, "{}", stderr(&planned));
    let chk = plan_checksum(&plan_file);
    let applied = p.pbps(&[
        "apply",
        "--db",
        p.db_str(),
        "--plan",
        plan_file.to_str().unwrap(),
        "--checksum",
        &chk,
    ]);
    assert_eq!(
        code(&applied),
        0,
        "{}{}",
        stdout(&applied),
        stderr(&applied)
    );
    let verify = p.pbps(&["verify", "--db", p.db_str()]);
    assert_eq!(code(&verify), 0, "{}", stderr(&verify));
    let again = p.pbps(&["plan", "--db", p.db_str()]);
    assert!(stdout(&again).contains("No changes"), "{}", stdout(&again));

    // Negative: another body is a change, not layout.
    p.write_schema(
        "main.v_items.yml",
        "view: main.v_items\ndefinition: |\n  SELECT name\n    FROM main.items\n",
    );
    assert_eq!(code(&p.pbps(&["plan"])), 0);
    let changed = p.pbps(&["plan", "--db", p.db_str()]);
    assert!(
        !stdout(&changed).contains("No changes"),
        "{}",
        stdout(&changed)
    );
}

/// `plan --db` counts the connected checks that do not apply on one line
/// instead of printing each (#3097), and the count is the number of such rows
/// the JSON form of the same command keeps. Negative: no such row is printed
/// on its own, and every other row still is.
#[test]
fn plan_db_counts_the_checks_that_do_not_apply_and_json_keeps_each_row() {
    let p = SqliteProject::new("folded-checks");
    p.bootstrap_starter();
    let human = p.pbps(&["plan", "--db", p.db_str()]);
    assert_eq!(code(&human), 0, "{}", stderr(&human));
    let shown = stdout(&human);
    assert!(shown.contains("No changes"), "{shown}");
    let json = p.pbps(&["plan", "--db", p.db_str(), "--format", "json"]);
    assert_eq!(code(&json), 0, "{}", stderr(&json));
    let report: serde_json::Value = serde_json::from_str(&stdout(&json)).unwrap();
    let rows = report["data"]["connected_checks"].as_array().unwrap();
    let folded: Vec<&serde_json::Value> = rows
        .iter()
        .filter(|row| row["status"] == "not_applicable")
        .collect();
    assert!(folded.len() > 1, "{report}");
    let line = format!(
        "{} connected checks do not apply to this plan on SQLite (`--format json` lists each)",
        folded.len()
    );
    assert_eq!(
        shown
            .lines()
            .filter(|l| l.contains("connected check"))
            .collect::<Vec<_>>(),
        [line.as_str()],
        "{shown}"
    );
    for row in rows {
        let own = format!(
            "{}: {}",
            row["name"].as_str().unwrap(),
            row["message"].as_str().unwrap()
        );
        assert_eq!(
            shown.lines().any(|l| l == own),
            row["status"] != "not_applicable",
            "{own}: {shown}"
        );
    }
}

/// The fenced blocks of `lang` in a Markdown page, each with the path that
/// starts the paragraph before it (`` `db/schema/x.yml`: ``), when one does.
fn labelled_blocks<'a>(page: &'a str, lang: &str) -> Vec<(Option<&'a str>, String)> {
    let (mut out, mut paragraph, mut previous) = (Vec::new(), Vec::new(), Vec::new());
    let mut lines = page.lines();
    while let Some(line) = lines.next() {
        if let Some(found) = line.strip_prefix("```").filter(|l| !l.is_empty()) {
            let body: Vec<&str> = lines.by_ref().take_while(|l| *l != "```").collect();
            let before = if paragraph.is_empty() {
                &previous
            } else {
                &paragraph
            };
            let label = before
                .first()
                .and_then(|l: &&str| l.strip_prefix('`'))
                .and_then(|l| l.split('`').next());
            if found == lang {
                out.push((label, body.join("\n") + "\n"));
            }
            (paragraph, previous) = (Vec::new(), Vec::new());
        } else if line.trim().is_empty() {
            if !paragraph.is_empty() {
                previous = std::mem::take(&mut paragraph);
            }
        } else {
            paragraph.push(line);
        }
    }
    out
}

/// `docs/ORM.md` tells drizzle-kit and Prisma users to leave pbps's ledger out
/// of their models by its table names: drizzle-kit's `tablesFilter` names each
/// ledger table, and Prisma's `@@ignore` goes on each ledger model. A ledger
/// table renamed or added would leave the page silently wrong: the filter would
/// let a table through, or Prisma would keep a model the page never says to
/// ignore, and the next `db push` would drop it. A pattern in place of the
/// names would be wrong the other way: pbps accepts an application table
/// called `__pbps_custom`, and `__pbps_*` hides it. So the page's own example
/// is bootstrapped beside such a table, the ledger is what pbps created that
/// nothing declared, and both of the page's lists must be exactly the ledger.
/// The negative cases: the page's `pbps_settings` and the added
/// `__pbps_custom` stay the application's.
#[test]
fn the_orm_guide_leaves_out_exactly_the_ledger_tables_and_keeps_application_tables_named_like_them()
{
    let page =
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/ORM.md"))
            .unwrap();
    let p = SqliteProject::new("orm-guide");
    let mut declared = Vec::new();
    for (label, body) in labelled_blocks(&page, "yaml") {
        let file = label
            .and_then(|l| l.strip_prefix("db/schema/"))
            .unwrap_or_else(|| {
                panic!("a yaml block of the page names no declaration file: {body}")
            });
        p.write_schema(file, &body);
        declared.push(
            file.trim_end_matches(".yml")
                .trim_start_matches("main.")
                .to_string(),
        );
    }
    declared.sort();
    assert_eq!(declared, ["pbps_settings", "posts", "users"]);
    p.write_schema(
        "main.__pbps_custom.yml",
        "table: main.__pbps_custom\ncolumns:\n  id:\n    type: integer\n    nullable: false\nprimary_key: [id]\n",
    );
    declared.push("__pbps_custom".to_string());
    let plan = p.pbps(&["plan"]);
    assert_eq!(code(&plan), 0, "{}", stderr(&plan));
    let boot = p.pbps(&["bootstrap", "--db", p.db_str(), "--create"]);
    assert_eq!(code(&boot), 0, "{}", stderr(&boot));

    let file =
        pbps_db::sqlite::Connection::open(&p.db, pbps_db::sqlite::OpenMode::ExistingOnly).unwrap();
    let tables: Vec<String> = file
        .query(
            "SELECT name FROM sqlite_schema WHERE type = 'table' AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\' ORDER BY name",
            &[],
        )
        .unwrap()
        .iter()
        .map(|r| r.text(0).unwrap().to_string())
        .collect();
    for table in &declared {
        assert!(
            tables.contains(table),
            "{table} was not created: {tables:?}"
        );
    }
    let ledger: Vec<&str> = tables
        .iter()
        .map(String::as_str)
        .filter(|t| !declared.iter().any(|d| d == t))
        .collect();
    assert!(!ledger.is_empty(), "{tables:?}");

    let filter = labelled_blocks(&page, "ts")
        .into_iter()
        .find_map(|(_, body)| {
            let at = body.find("tablesFilter: [")? + "tablesFilter: [".len();
            let list = body[at..].split(']').next()?;
            let mut names: Vec<String> = list
                .split(',')
                .map(|entry| {
                    entry
                        .trim()
                        .trim_matches('"')
                        .trim_start_matches('!')
                        .to_string()
                })
                .collect();
            names.sort();
            Some(names)
        })
        .expect("the page's drizzle-kit configuration has a tablesFilter");
    assert_eq!(
        filter, ledger,
        "the page's drizzle-kit filter must name every ledger table, and nothing else"
    );

    // Naming a table in the prose is not enough: what keeps it out of the
    // Prisma client is the `@@ignore` under its `@@map`, in the block the user
    // copies.
    let prisma: String = labelled_blocks(&page, "prisma")
        .into_iter()
        .map(|(_, body)| body)
        .collect();
    let mut ignored: Vec<&str> = prisma
        .split("@@map(\"")
        .skip(1)
        .filter_map(|rest| {
            let (table, after) = rest.split_once("\")")?;
            after.trim_start().starts_with("@@ignore").then_some(table)
        })
        .collect();
    ignored.sort();
    assert_eq!(
        ignored, ledger,
        "the page's Prisma blocks must put @@ignore under the @@map of every ledger table, and of nothing else: {prisma}"
    );
}

/// A file an application made: tables, a view, and the triggers that keep it, a
/// body of several statements ending in `CASE ... END` among them.
const TRIGGERED_FILE: &str = "\
CREATE TABLE orders (id integer NOT NULL PRIMARY KEY, status text NOT NULL, updated_at integer);
CREATE TABLE audit (id integer NOT NULL, note text);
CREATE VIEW open_orders AS SELECT id, status FROM orders WHERE status = 'open';
CREATE TRIGGER order_added AFTER INSERT ON orders FOR EACH ROW
BEGIN
  INSERT INTO audit VALUES (new.id, 'added; really');
END;
CREATE TRIGGER order_touch AFTER UPDATE OF status ON orders
FOR EACH ROW WHEN new.status <> old.status
BEGIN
  UPDATE orders SET updated_at = unixepoch() WHERE id = new.id;
  SELECT CASE WHEN new.status = 'done' THEN 'END' END;
END;
CREATE TRIGGER IF NOT EXISTS open_add INSTEAD OF INSERT ON open_orders
BEGIN
  INSERT INTO orders (id, status) VALUES (new.id, 'open');
END; -- the engine keeps nothing after this END
";

/// The three triggers of [`TRIGGERED_FILE`]: the table or view each is on, and
/// its name.
const TRIGGERS: [(&str, &str); 3] = [
    ("orders", "order_added"),
    ("orders", "order_touch"),
    ("open_orders", "open_add"),
];

fn trigger_file(p: &SqliteProject, (on, name): (&str, &str)) -> PathBuf {
    p.root.join("schema").join(trigger_name((on, name)))
}

/// The name of the file a trigger is declared in.
fn trigger_name((on, name): (&str, &str)) -> String {
    format!("main.{on}%2E{name}.trigger.yml")
}

/// [`TRIGGERED_FILE`], pulled into a project and adopted.
fn adopted_triggers(tag: &str) -> SqliteProject {
    adopted(tag, TRIGGERED_FILE)
}

/// A database an application made with `file`, pulled into a project and
/// adopted.
fn adopted(tag: &str, file: &str) -> SqliteProject {
    let p = SqliteProject::new(tag);
    {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let mut conn = pbps_db::Conn::create(pbps_db::Driver::Sqlite, p.db_str()).unwrap();
            conn.execute(file).await.unwrap();
        });
    }
    let pulled = p.pbps(&["pull", "--db", p.db_str()]);
    assert_eq!(code(&pulled), 0, "{}", stderr(&pulled));
    let said = format!("{}{}", stdout(&pulled), stderr(&pulled));
    assert!(!said.contains("is not read"), "{said}");
    let valid = p.pbps(&["validate"]);
    assert_eq!(code(&valid), 0, "{}", stderr(&valid));
    let adopted = p.pbps(&["baseline", "--db", p.db_str(), "--reason", "adopted"]);
    assert_eq!(code(&adopted), 0, "{}", stderr(&adopted));
    p
}

fn schema_text(db: &Path) -> Vec<String> {
    names(
        db,
        "SELECT sql FROM sqlite_schema WHERE sql IS NOT NULL \
         AND substr(tbl_name, 1, 7) <> '__pbps_' ORDER BY type, name",
    )
}

/// `pull` writes one `trigger:` declaration for each trigger of the file, and
/// planning that pull against the same file changes nothing.
#[test]
fn pull_writes_each_trigger_and_a_plan_of_the_pull_against_the_same_file_is_empty() {
    let p = adopted_triggers("trigger-pull");
    for (on, name) in TRIGGERS {
        let text = std::fs::read_to_string(trigger_file(&p, (on, name))).expect(name);
        assert!(text.contains(&format!("trigger: main.{name}\n")), "{text}");
        assert!(text.contains(&format!("on: main.{on}\n")), "{text}");
    }
    // The body that ends in `CASE ... END` is whole.
    let touch = std::fs::read_to_string(trigger_file(&p, TRIGGERS[1])).unwrap();
    assert!(
        touch.contains("SELECT CASE WHEN new.status = 'done' THEN 'END' END;"),
        "{touch}"
    );
    let plan_file = p.dir.join("same.plan.json");
    let planned = p.pbps(&[
        "plan",
        "--db",
        p.db_str(),
        "--out",
        plan_file.to_str().unwrap(),
    ]);
    assert_eq!(code(&planned), 0, "{}", stderr(&planned));
    assert!(
        stdout(&planned).contains("No changes"),
        "{}",
        stdout(&planned)
    );
    let verified = p.pbps(&["verify", "--db", p.db_str()]);
    assert_eq!(
        code(&verified),
        0,
        "{}{}",
        stdout(&verified),
        stderr(&verified)
    );
    // Negative: a change to the file outside the tool is drift, so the
    // comparison above reads the triggers.
    exec_sqlite(
        &p.db,
        "DROP TRIGGER order_added; CREATE TRIGGER order_added AFTER INSERT ON orders \
         FOR EACH ROW BEGIN INSERT INTO audit VALUES (new.id, 'changed'); END;",
    );
    let drifted = p.pbps(&["verify", "--db", p.db_str()]);
    assert_eq!(
        code(&drifted),
        2,
        "{}{}",
        stdout(&drifted),
        stderr(&drifted)
    );
    assert!(
        stdout(&drifted).contains("order_added"),
        "{}",
        stdout(&drifted)
    );
}

/// Rewrites a declaration of the project, `from` to `to`.
fn edit_schema(p: &SqliteProject, file: &str, from: &str, to: &str) {
    let path = p.root.join("schema").join(file);
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains(from), "{file} lacks {from:?}:\n{text}");
    std::fs::write(&path, text.replace(from, to)).unwrap();
}

/// The saved plan a refusal would have left, if it had written one.
fn refused_plan(p: &SqliteProject) -> String {
    let plan = p.dir.join("refused.plan.json");
    let out = p.pbps(&["plan", "--db", p.db_str(), "--out", plan.to_str().unwrap()]);
    let said = format!("{}{}", stdout(&out), stderr(&out));
    assert_eq!(code(&out), 1, "{said}");
    assert!(!plan.exists(), "a refused plan is not written:\n{said}");
    said
}

/// A saved plan of the project against its file: the plan file and what was
/// said while it was made.
fn planned(p: &SqliteProject, name: &str, extra: &[&str]) -> (PathBuf, String) {
    let plan = p.dir.join(name);
    let mut args = vec!["plan", "--db", p.db_str(), "--out", plan.to_str().unwrap()];
    args.extend_from_slice(extra);
    let out = p.pbps(&args);
    let said = format!("{}{}", stdout(&out), stderr(&out));
    assert_eq!(code(&out), 0, "{said}");
    (plan, said)
}

fn apply_saved(p: &SqliteProject, plan: &Path, allow: &str) -> Output {
    let checksum = plan_checksum(plan);
    let mut args = vec![
        "apply",
        "--db",
        p.db_str(),
        "--plan",
        plan.to_str().unwrap(),
        "--checksum",
        &checksum,
    ];
    if !allow.is_empty() {
        args.extend_from_slice(&["--allow", allow]);
    }
    p.pbps(&args)
}

/// Applies the plan, and holds the file to the declarations: no drift, and
/// nothing left to plan.
fn applies_and_settles(p: &SqliteProject, plan: &Path, allow: &str) {
    let applied = apply_saved(p, plan, allow);
    assert_eq!(
        code(&applied),
        0,
        "{}{}",
        stdout(&applied),
        stderr(&applied)
    );
    let verified = p.pbps(&["verify", "--db", p.db_str()]);
    assert_eq!(
        code(&verified),
        0,
        "{}{}",
        stdout(&verified),
        stderr(&verified)
    );
    let (_, said) = planned(p, "after.plan.json", &[]);
    assert!(said.contains("No changes"), "{said}");
}

const ORDER_ADDED: &str = "main.orders%2Eorder_added.trigger.yml";
const ORDER_TOUCH: &str = "main.orders%2Eorder_touch.trigger.yml";
const OPEN_ADD: &str = "main.open_orders%2Eopen_add.trigger.yml";

/// An edit is one drop and one create in no gated class, a drop is
/// destructive, and a create says that the trigger will run.
#[test]
fn a_trigger_is_edited_dropped_and_created_through_the_gate() {
    let p = adopted_triggers("trigger-change");

    edit_schema(&p, ORDER_ADDED, "added; really", "added; truly");
    // Staged, the trigger would be absent between two commits.
    let staged = p.pbps(&["plan", "--db", p.db_str(), "--staged"]);
    assert_eq!(code(&staged), 1, "{}", stderr(&staged));
    assert!(
        stderr(&staged).contains("main.orders.order_added")
            && stderr(&staged).contains("without --staged")
            && !stderr(&staged).contains("VIEW"),
        "{}",
        stderr(&staged)
    );
    let (edit, said) = planned(&p, "edit.plan.json", &[]);
    assert!(
        said.contains("restate trigger") && said.contains("needs no --allow"),
        "{said}"
    );
    applies_and_settles(&p, &edit, "");
    exec_sqlite(&p.db, "INSERT INTO orders VALUES (1, 'new', 0)");
    assert_eq!(names(&p.db, "SELECT note FROM audit"), ["added; truly"]);

    let kept = std::fs::read_to_string(p.root.join("schema").join(ORDER_ADDED)).unwrap();
    p.remove_schema(ORDER_ADDED);
    let (drop, said) = planned(&p, "drop.plan.json", &[]);
    assert!(
        said.contains("drop trigger") && said.contains("--allow destructive"),
        "{said}"
    );
    // Negative: the drop asks for the approval a lost column asks for.
    assert_ne!(code(&apply_saved(&p, &drop, "")), 0);
    applies_and_settles(&p, &drop, "destructive");
    assert!(
        names(
            &p.db,
            "SELECT name FROM sqlite_schema WHERE name = 'order_added'"
        )
        .is_empty()
    );

    p.write_schema(ORDER_ADDED, &kept);
    // A staged run takes a create: nothing is absent that was there.
    let (_, said) = planned(&p, "staged.plan.json", &["--staged"]);
    assert!(said.contains("create trigger"), "{said}");
    let (create, said) = planned(&p, "create.plan.json", &[]);
    assert!(
        said.contains("create trigger (runs on writes to its table or view from now on)")
            && said.contains("needs no --allow"),
        "{said}"
    );
    applies_and_settles(&p, &create, "");

    // A new database takes the triggers from nothing, and a preview writes them.
    let sql = p.dir.join("preview.sql");
    let preview = p.pbps(&["plan", "--sql", sql.to_str().unwrap()]);
    assert_eq!(code(&preview), 0, "{}", stderr(&preview));
    let fresh = p.dir.join("fresh.db");
    let boot = p.pbps(&["bootstrap", "--db", fresh.to_str().unwrap(), "--create"]);
    assert_eq!(code(&boot), 0, "{}", stderr(&boot));
    assert_eq!(
        names(
            &fresh,
            "SELECT name FROM sqlite_schema WHERE type = 'trigger' \
             AND substr(tbl_name, 1, 7) <> '__pbps_' ORDER BY name"
        ),
        ["open_add", "order_added", "order_touch"]
    );
}

/// Declares the orders table's `status` as `state`, in the table and the view
/// over it, and records the rename.
fn rename_status(p: &SqliteProject) {
    edit_schema(p, "main.orders.yml", "status", "state");
    edit_schema(
        p,
        "main.open_orders.view.yml",
        "SELECT id, status FROM orders WHERE status",
        "SELECT id, state AS status FROM orders WHERE state",
    );
    let renamed = p.pbps(&["rename", "main.orders.status", "state"]);
    assert_eq!(code(&renamed), 0, "{}", stderr(&renamed));
}

#[test]
fn a_rename_with_the_triggers_updated_applies_and_the_next_plan_is_empty() {
    let p = adopted_triggers("trigger-rename-column");
    rename_status(&p);
    edit_schema(&p, ORDER_TOUCH, "UPDATE OF status", "UPDATE OF state");
    edit_schema(
        &p,
        ORDER_TOUCH,
        "new.status <> old.status",
        "new.state <> old.state",
    );
    edit_schema(&p, ORDER_TOUCH, "new.status = 'done'", "new.state = 'done'");
    edit_schema(&p, OPEN_ADD, "(id, status)", "(id, state)");
    let (plan, said) = planned(&p, "rename.plan.json", &[]);
    assert!(said.contains("--allow rename\n"), "{said}");
    applies_and_settles(&p, &plan, "rename");
    exec_sqlite(&p.db, "INSERT INTO open_orders (id) VALUES (7)");
    assert_eq!(names(&p.db, "SELECT state FROM orders"), ["open"]);

    // A table rename restates the triggers that write it, in no gated class of
    // their own.
    let p = adopted_triggers("trigger-rename-table");
    edit_schema(&p, "main.audit.yml", "main.audit", "main.log");
    let renamed = p.pbps(&["rename-table", "main.audit", "main.log"]);
    assert_eq!(code(&renamed), 0, "{}", stderr(&renamed));
    // Negative: the trigger that still writes `audit` is refused by name.
    let said = refused_plan(&p);
    assert!(
        said.contains("main.orders.order_added") && said.contains("renames the table"),
        "{said}"
    );
    edit_schema(&p, ORDER_ADDED, "INTO audit", "INTO log");
    let (plan, said) = planned(&p, "table.plan.json", &[]);
    assert!(said.contains("--allow rename\n"), "{said}");
    applies_and_settles(&p, &plan, "rename");
}

/// `order_added` writes `audit` with no column list. Once a column of `audit`
/// goes, its insert has a value too many, which names nothing the plan removes:
/// the rehearsal, which compiles the write, refuses the plan.
#[test]
fn a_trigger_the_differ_cannot_judge_is_refused_by_the_rehearsal() {
    let p = adopted_triggers("trigger-rehearsed");
    edit_schema(&p, "main.audit.yml", "  note:\n    type: text\n", "");
    let dropped = p.pbps(&["drop", "main.audit.note", "--reason", "gone"]);
    assert_eq!(code(&dropped), 0, "{}", stderr(&dropped));
    let before = schema_text(&p.db);
    let plan = p.dir.join("stale.plan.json");
    let out = p.pbps(&["plan", "--db", p.db_str(), "--out", plan.to_str().unwrap()]);
    let said = format!("{}{}", stdout(&out), stderr(&out));
    // A finding, as every refusal of a rehearsal is.
    assert_eq!(code(&out), 2, "{said}");
    assert!(!plan.exists(), "{said}");
    assert!(
        said.contains("the trigger `order_added` on `orders` does not compile after the plan"),
        "{said}"
    );
    assert_eq!(schema_text(&p.db), before);
    // Negative: with the trigger updated too, the same plan is written.
    edit_schema(&p, ORDER_ADDED, "(new.id, 'added; really')", "(new.id)");
    planned(&p, "ok.plan.json", &[]);
}

/// The trigger reads `orders.kept` after a table no declaration holds. The
/// differ asks about one error at a time, and that table's comes first.
const BEHIND_FILE: &str = "\
CREATE TABLE orders (id integer, kept integer);
CREATE TABLE audit (id integer, kept integer);
CREATE TRIGGER reads AFTER INSERT ON audit BEGIN SELECT 1 FROM extra; SELECT orders.kept FROM orders; END;
";

/// [`BEHIND_FILE`], adopted, with the table the trigger reads first made after.
fn adopted_behind(tag: &str) -> SqliteProject {
    let p = adopted(tag, BEHIND_FILE);
    exec_sqlite(&p.db, "CREATE TABLE extra (x integer)");
    p
}

/// A view with the one trigger that takes an update of both its columns.
const VIEW_TRIGGER_FILE: &str = "\
CREATE TABLE orders (id integer NOT NULL PRIMARY KEY, status text NOT NULL);
CREATE VIEW open_orders AS SELECT id, status FROM orders;
CREATE TRIGGER open_upd INSTEAD OF UPDATE OF id, status ON open_orders
BEGIN
  UPDATE orders SET status = new.status WHERE id = old.id;
END;
";

/// A plan that cuts a view's trigger so that it no longer serves the update of a
/// column says so as a note (#3405), and goes on: the cut is what was declared. A
/// plan that drops the trigger says nothing of the writes it served.
#[test]
fn a_view_trigger_the_plan_cuts_is_noted_and_one_it_drops_is_not() {
    let p = adopted("view-trigger-cut", VIEW_TRIGGER_FILE);
    let name = trigger_name(("open_orders", "open_upd"));
    edit_schema(&p, &name, "UPDATE OF id, status", "UPDATE OF id");
    let out = p.pbps(&[
        "plan",
        "--db",
        p.db_str(),
        "--out",
        p.dir.join("cut.plan.json").to_str().unwrap(),
    ]);
    let said = format!("{}{}", stdout(&out), stderr(&out));
    assert_eq!(code(&out), 0, "{said}");
    assert!(
        said.contains(
            "note: an update of `open_orders` (setting `status`) is refused after the plan, \
             though the view took it before it: the plan changed the trigger `open_upd` so that \
             it no longer fires for it"
        ),
        "{said}"
    );
    // Negative: the trigger dropped, and nothing of what it served is said.
    let q = adopted("view-trigger-dropped", VIEW_TRIGGER_FILE);
    std::fs::remove_file(trigger_file(&q, ("open_orders", "open_upd"))).unwrap();
    let out = q.pbps(&[
        "plan",
        "--db",
        q.db_str(),
        "--out",
        q.dir.join("drop.plan.json").to_str().unwrap(),
    ]);
    let said = format!("{}{}", stdout(&out), stderr(&out));
    assert_eq!(code(&out), 0, "{said}");
    assert!(!said.contains("is refused after the plan"), "{said}");
}

/// A database with a trigger already broken (it writes a table that does not
/// exist) and another of the same table and the same write that works until a
/// column goes.
const HIDDEN_FILE: &str = "\
CREATE TABLE orders (id integer);
CREATE TABLE log (id integer);
CREATE TABLE audit (id integer, kept integer);
CREATE TRIGGER a_old AFTER INSERT ON orders BEGIN INSERT INTO ghost VALUES (new.id); END;
CREATE TRIGGER b_added AFTER INSERT ON orders BEGIN INSERT INTO audit VALUES (new.id, 1); END;
";

/// One trigger broken before the plan hid every other trigger of its write that
/// the plan breaks (#3347): the rehearsal compared the write, and the write
/// failed before as it fails after. The plan mends `a_old` and drops the column
/// `b_added` writes without naming it, and is refused by `b_added`'s name; the
/// trigger the plan mended is not charged to it.
#[test]
fn a_broken_trigger_does_not_hide_the_one_a_plan_breaks() {
    let p = adopted("trigger-hidden", HIDDEN_FILE);
    edit_schema(&p, "main.audit.yml", "  kept:\n    type: integer\n", "");
    let dropped = p.pbps(&["drop", "main.audit.kept", "--reason", "gone"]);
    assert_eq!(code(&dropped), 0, "{}", stderr(&dropped));
    edit_schema(
        &p,
        &trigger_name(("orders", "a_old")),
        "INTO ghost",
        "INTO log",
    );
    let before = schema_text(&p.db);
    let plan = p.dir.join("hidden.plan.json");
    let out = p.pbps(&["plan", "--db", p.db_str(), "--out", plan.to_str().unwrap()]);
    let said = format!("{}{}", stdout(&out), stderr(&out));
    assert_eq!(code(&out), 2, "{said}");
    assert!(!plan.exists(), "{said}");
    assert!(
        said.contains("the trigger `b_added` on `orders` does not compile after the plan"),
        "{said}"
    );
    // `a_old` was broken before the plan: a note, and not charged to the plan.
    assert!(
        said.contains(
            "pre-existing unresolved object on scratch copy: trigger `a_old` on `orders`"
        ),
        "{said}"
    );
    assert!(
        !said.contains("the trigger `a_old` on `orders` does not compile"),
        "{said}"
    );
    assert_eq!(schema_text(&p.db), before);
    // Negative: with `b_added` updated too, the plan is written.
    edit_schema(
        &p,
        &trigger_name(("orders", "b_added")),
        "INSERT INTO audit VALUES (new.id, 1)",
        "INSERT INTO audit VALUES (new.id)",
    );
    planned(&p, "ok.plan.json", &[]);
}

/// A trigger that may mean the column the plan drops for good is not made again
/// around the drop: made again, it would apply broken and say nothing. Left
/// standing, the rehearsal refuses the plan, and without it the engine refuses
/// the drop at the apply, changing nothing.
#[test]
fn a_trigger_left_with_a_column_the_plan_drops_is_refused_and_nothing_changes() {
    let p = adopted_behind("trigger-left-drop");
    edit_schema(&p, "main.orders.yml", "  kept:\n    type: integer\n", "");
    let dropped = p.pbps(&["drop", "main.orders.kept", "--reason", "gone"]);
    assert_eq!(code(&dropped), 0, "{}", stderr(&dropped));
    let before = schema_text(&p.db);
    let with = p.dir.join("rehearsed.plan.json");
    let out = p.pbps(&["plan", "--db", p.db_str(), "--out", with.to_str().unwrap()]);
    assert_eq!(code(&out), 2, "{}{}", stdout(&out), stderr(&out));
    assert!(!with.exists());
    let (plan, said) = planned(&p, "unrehearsed.plan.json", &["--no-rehearse"]);
    assert!(
        !said.contains("drop trigger") && !said.contains("create trigger"),
        "{said}"
    );
    let applied = apply_saved(&p, &plan, "destructive");
    let said = format!("{}{}", stdout(&applied), stderr(&applied));
    assert_ne!(code(&applied), 0, "{said}");
    assert!(
        said.contains("error in trigger reads after drop column"),
        "{said}"
    );
    assert_eq!(schema_text(&p.db), before, "{said}");
}

/// The trigger reads `t.b` as a bare double-quoted name, which SQLite reads as a
/// string once the column is gone (#3166).
const QUOTED_FILE: &str = "\
CREATE TABLE t (a integer, b integer);
CREATE TABLE u (a integer, b integer);
CREATE TABLE log (y integer);
CREATE TRIGGER g AFTER INSERT ON u BEGIN INSERT INTO log SELECT \"b\" FROM t WHERE new.b IS NOT NULL; END;
";

/// Neither the engine nor the rehearsal refuses it, so the differ does, of a
/// plan made against the database too: nothing is written and nothing recorded.
#[test]
fn a_connected_plan_that_turns_a_triggers_quoted_name_into_a_string_is_refused() {
    for (tag, from, to, command, said_so) in [
        (
            "trigger-quoted-drop",
            "  b:\n    type: integer\n",
            "",
            ["drop", "main.t.b", "--reason", "gone"].as_slice(),
            "drops the column `main.t.b`",
        ),
        (
            "trigger-quoted-rename",
            "  b:\n",
            "  c:\n",
            ["rename", "main.t.b", "c"].as_slice(),
            "renames the column `main.t.b`",
        ),
    ] {
        let p = adopted(tag, QUOTED_FILE);
        edit_schema(&p, "main.t.yml", from, to);
        let recorded = p.pbps(command);
        assert_eq!(code(&recorded), 0, "{}", stderr(&recorded));
        let ledger = || {
            names(
                &p.db,
                "SELECT CAST(id AS TEXT) FROM __pbps_state ORDER BY id",
            )
        };
        let before = (schema_text(&p.db), ledger());
        let said = refused_plan(&p);
        assert!(
            said.contains("the trigger `main.u.g` would still name `b`") && said.contains(said_so),
            "{said}"
        );
        assert_eq!((schema_text(&p.db), ledger()), before);
        // Negative: written as a string, the same change is planned and applies.
        edit_schema(
            &p,
            "main.u%2Eg.trigger.yml",
            "SELECT \"b\" FROM t",
            "SELECT 'b' FROM t",
        );
        let (plan, _) = planned(&p, "string.plan.json", &[]);
        let allow = if command[0] == "drop" {
            "destructive"
        } else {
            "rename"
        };
        applies_and_settles(&p, &plan, allow);
    }
}

/// A rename the declaration did not follow, which the differ cannot judge: the
/// trigger is made again as declared, so the rehearsal refuses the plan and the
/// ledger takes no entry. Without the rehearsal the apply judges the end of the
/// plan itself (DEC-3587.1): it refuses the stale text before the commit, with
/// the schema as it was, and the failure is the ledger's one new entry.
#[test]
fn a_rename_a_kept_trigger_did_not_follow_is_refused_by_the_rehearsal() {
    let p = adopted_behind("trigger-left-rename");
    edit_schema(&p, "main.orders.yml", "kept:", "held:");
    let renamed = p.pbps(&["rename", "main.orders.kept", "held"]);
    assert_eq!(code(&renamed), 0, "{}", stderr(&renamed));
    let ledger = || {
        names(
            &p.db,
            "SELECT CAST(id AS TEXT) FROM __pbps_state ORDER BY id",
        )
    };
    let (before, entries) = (schema_text(&p.db), ledger());
    let plan = p.dir.join("rehearsed.plan.json");
    let out = p.pbps(&["plan", "--db", p.db_str(), "--out", plan.to_str().unwrap()]);
    let said = format!("{}{}", stdout(&out), stderr(&out));
    assert_eq!(code(&out), 2, "{said}");
    assert!(
        said.contains("the trigger `reads` on `audit` does not compile after the plan")
            && said.contains("no such column: orders.kept"),
        "{said}"
    );
    assert!(!plan.exists(), "{said}");
    assert_eq!(
        (schema_text(&p.db), ledger()),
        (before.clone(), entries.clone())
    );

    let (plan, said) = planned(&p, "unrehearsed.plan.json", &["--no-rehearse"]);
    assert!(
        said.contains("drop trigger") && said.contains("create trigger"),
        "{said}"
    );
    let applied = apply_saved(&p, &plan, "rename");
    let said = format!("{}{}", stdout(&applied), stderr(&applied));
    assert_ne!(code(&applied), 0, "{said}");
    assert!(
        said.contains(
            "an insert into `audit` does not compile after the plan, though it did not fail \
             before it: no such column: orders.kept"
        ) && said.contains(NOTHING_APPLIED),
        "{said}"
    );
    assert_eq!(schema_text(&p.db), before);
    assert_eq!(ledger().len(), entries.len() + 1, "the failure is recorded");
    // The write the stale trigger would have failed works.
    exec_sqlite(&p.db, "INSERT INTO audit VALUES (1, 1)");
}

/// A column drop rewrites a double-quoted string, so a trigger holding one is
/// made again though it also names the column that goes, and a scan cannot tell
/// it means another table's: left standing, the apply would refuse the text the
/// engine wrote. Without the string nothing rewrites it, and it stands.
#[test]
fn a_trigger_a_column_drop_rewrites_is_made_again_though_it_names_the_column() {
    for (tag, string, made_again) in [
        ("trigger-rewritten", "\"x\"", true),
        ("trigger-not-rewritten", "'x'", false),
    ] {
        // On `u`, which keeps a `b`, and naming `t`, which loses its own.
        let file = format!(
            "CREATE TABLE t (a integer, b integer); \
             CREATE TABLE u (a integer, b integer); \
             CREATE TABLE log (y integer); \
             CREATE TRIGGER g AFTER INSERT ON u BEGIN \
             INSERT INTO log SELECT u.b FROM u, t WHERE {string} = 'x'; END;"
        );
        let p = adopted(tag, &file);
        edit_schema(&p, "main.t.yml", "  b:\n    type: integer\n", "");
        let dropped = p.pbps(&["drop", "main.t.b", "--reason", "gone"]);
        assert_eq!(code(&dropped), 0, "{}", stderr(&dropped));
        let (plan, said) = planned(&p, "drop.plan.json", &[]);
        assert_eq!(
            (
                said.contains("drop trigger"),
                said.contains("create trigger")
            ),
            (made_again, made_again),
            "{said}"
        );
        applies_and_settles(&p, &plan, "destructive");
        exec_sqlite(
            &p.db,
            "INSERT INTO t VALUES (1); INSERT INTO u VALUES (1, 2)",
        );
        assert_eq!(names(&p.db, "SELECT CAST(y AS TEXT) FROM log"), ["2"]);
    }
}

/// Records the drop of `orders.updated_at` and declares the table without it.
fn drop_updated_at(p: &SqliteProject) {
    let path = p.root.join("schema/main.orders.yml");
    let text = std::fs::read_to_string(&path).unwrap();
    let at = text.find("  updated_at:").expect("the column is declared");
    // The column's own lines are the ones indented further than its name.
    let rest = &text[at..];
    let end = rest
        .match_indices('\n')
        .map(|(i, _)| i + 1)
        .find(|&i| !rest[i..].starts_with("    "))
        .unwrap_or(rest.len());
    std::fs::write(&path, [&text[..at], &rest[end..]].concat()).unwrap();
    let dropped = p.pbps(&[
        "drop",
        "main.orders.updated_at",
        "--reason",
        "no longer kept",
    ]);
    assert_eq!(code(&dropped), 0, "{}", stderr(&dropped));
}

/// A trigger the plan drops no longer stands in the way of the column it
/// reads; one it keeps does, and so does one nobody declares.
#[test]
fn a_column_drop_applies_beside_the_drop_of_the_trigger_that_reads_it() {
    let p = adopted_triggers("trigger-column-drop");
    drop_updated_at(&p);
    let said = refused_plan(&p);
    assert!(
        said.contains("main.orders.order_touch") && said.contains("updated_at"),
        "{said}"
    );
    p.remove_schema(ORDER_TOUCH);
    let (plan, _) = planned(&p, "drop.plan.json", &[]);
    applies_and_settles(&p, &plan, "destructive");

    // Negative: a trigger the project does not declare cannot be taken down.
    let p = adopted_triggers("trigger-undeclared-drop");
    exec_sqlite(
        &p.db,
        "CREATE TRIGGER extra AFTER INSERT ON audit BEGIN \
         SELECT updated_at FROM orders; END",
    );
    drop_updated_at(&p);
    p.remove_schema(ORDER_TOUCH);
    let said = refused_plan(&p);
    assert!(
        said.contains("trigger `main.extra`") && said.contains("may read"),
        "{said}"
    );
}

/// A trigger's name is the whole database's, so one nobody declares holds it
/// against a trigger on another table. The names check says so before a plan is
/// written, with the rehearsal off too (#3062). One made after the plan is the
/// apply's to refuse.
#[test]
fn a_trigger_name_nobody_declares_but_the_file_holds_is_refused_before_a_plan_is_written() {
    const HOLDER: &str = "CREATE TRIGGER extra AFTER DELETE ON audit BEGIN SELECT 1; END";
    let p = adopted_triggers("trigger-name-held");
    exec_sqlite(&p.db, HOLDER);
    p.write_schema(
        "extra.trigger.yml",
        "trigger: main.Extra\non: main.orders\ndefinition: |-\n  \
         AFTER DELETE ON orders BEGIN SELECT 2; END\n",
    );
    let before = schema_text(&p.db);
    let plan = p.dir.join("held.plan.json");
    for extra in [&[][..], &["--no-rehearse"][..]] {
        let mut args = vec!["plan", "--db", p.db_str(), "--out", plan.to_str().unwrap()];
        args.extend_from_slice(extra);
        let refused = p.pbps(&args);
        let said = format!("{}{}", stdout(&refused), stderr(&refused));
        assert_eq!(code(&refused), 1, "{extra:?}: {said}");
        assert!(
            said.contains("`Extra`: SQLite already has trigger `main.extra` on `main.audit`"),
            "{extra:?}: {said}"
        );
        assert!(!plan.exists(), "{extra:?}: {said}");
    }
    // Negative: with the name given up, the same declaration is planned.
    exec_sqlite(&p.db, "DROP TRIGGER extra");
    let (free, _) = planned(&p, "free.plan.json", &[]);
    exec_sqlite(&p.db, HOLDER);
    let applied = apply_saved(&p, &free, "");
    assert_ne!(code(&applied), 0);
    assert!(
        stderr(&applied).contains("already exists"),
        "{}",
        stderr(&applied)
    );
    assert_eq!(schema_text(&p.db), before);
}

/// A view that a table replaces takes its trigger with it, and the trigger's
/// name is made again on another table. SQLite accepts the order: the trigger
/// is dropped, then the view, then the table is made and the name is free. The
/// table history calls the name vacant at the trigger's drop, and the plan must
/// still release the trigger's name there (#3062).
#[test]
fn a_plan_that_swaps_a_view_for_a_table_releases_its_triggers_name() {
    let p = adopted_triggers("trigger-view-to-table");
    p.remove_schema("main.open_orders.view.yml");
    std::fs::remove_file(trigger_file(&p, TRIGGERS[2])).unwrap();
    p.write_schema(
        "main.open_orders.yml",
        "table: main.open_orders\ncolumns:\n  id:\n    type: integer\n    nullable: false\n  \
         status:\n    type: text\n    nullable: false\n",
    );
    p.write_schema(
        "open_add.trigger.yml",
        "trigger: main.open_add\non: main.orders\ndefinition: |-\n  \
         AFTER DELETE ON orders BEGIN SELECT 1; END\n",
    );
    // The new table's identity is recorded by a plan made without the file.
    let local = p.pbps(&["plan"]);
    assert_eq!(code(&local), 0, "{}", stderr(&local));
    let (plan, said) = planned(&p, "swap.plan.json", &[]);
    assert!(said.contains("drop view"), "{said}");
    applies_and_settles(&p, &plan, "destructive");
    assert_eq!(
        names(
            &p.db,
            "SELECT tbl_name FROM sqlite_schema WHERE type = 'trigger' AND name = 'open_add'"
        ),
        ["orders"]
    );
}

/// A view is edited by drop and create, which drops its triggers: the plan
/// makes them again, and refuses where it cannot.
#[test]
fn an_edited_view_restates_its_trigger_and_an_undeclared_one_refuses_the_plan() {
    let edit_view = |p: &SqliteProject| {
        edit_schema(
            p,
            "main.open_orders.view.yml",
            "SELECT id, status FROM",
            "SELECT id, status, updated_at FROM",
        );
    };
    let p = adopted_triggers("trigger-view-edit");
    edit_view(&p);
    let (plan, said) = planned(&p, "view.plan.json", &[]);
    assert!(said.contains("needs no --allow"), "{said}");
    applies_and_settles(&p, &plan, "");
    exec_sqlite(&p.db, "INSERT INTO open_orders (id) VALUES (9)");
    assert_eq!(names(&p.db, "SELECT status FROM orders"), ["open"]);

    // A view over the edited one is rebuilt around it, which drops its own
    // trigger too: the connected schedule makes that one again.
    let p = adopted_triggers("trigger-view-over");
    p.write_schema(
        "main.over.view.yml",
        "view: main.over\ndefinition: |-\n  SELECT id FROM open_orders\n",
    );
    p.write_schema(
        "over.trigger.yml",
        "trigger: main.over_add\non: main.over\ndefinition: |-\n  \
         INSTEAD OF INSERT ON over BEGIN INSERT INTO audit VALUES (new.id, 'over'); END\n",
    );
    let (plan, _) = planned(&p, "over.plan.json", &[]);
    applies_and_settles(&p, &plan, "");
    edit_view(&p);
    let (plan, said) = planned(&p, "view.plan.json", &[]);
    // The view woven over the edited one is gated, as any view's drop is; the
    // triggers made again around the two are not.
    assert!(
        said.contains("destructive    1 change(s)")
            && said.contains("- drop view  [destructive]")
            && said.contains(
                "added by weave: restoration for main.open_orders — trigger main.over_add"
            ),
        "{said}"
    );
    applies_and_settles(&p, &plan, "destructive");
    exec_sqlite(&p.db, "INSERT INTO over (id) VALUES (4)");
    assert_eq!(names(&p.db, "SELECT note FROM audit"), ["over"]);

    let p = adopted_triggers("trigger-view-undeclared");
    exec_sqlite(
        &p.db,
        "CREATE TRIGGER extra INSTEAD OF DELETE ON open_orders BEGIN SELECT 1; END",
    );
    edit_view(&p);
    let said = refused_plan(&p);
    assert!(
        said.contains("trigger main.extra on main.open_orders") && said.contains("not declared"),
        "{said}"
    );
}

#[test]
fn validate_refuses_a_trigger_declaration_that_is_not_the_statement_it_says() {
    let p = SqliteProject::new("trigger-validate");
    p.write_schema("main.items.yml", ITEMS_TABLE);
    p.write_schema(
        "main.other.yml",
        "table: main.other\ncolumns:\n  id:\n    type: integer\n",
    );
    let trigger = |name: &str, on: &str, definition: &str| {
        format!("trigger: main.{name}\non: main.{on}\ndefinition: |-\n  {definition}\n")
    };
    let good = "AFTER INSERT ON items BEGIN SELECT 1; END";
    p.write_schema("a.trigger.yml", &trigger("g", "items", good));
    let valid = p.pbps(&["validate"]);
    assert_eq!(code(&valid), 0, "{}{}", stdout(&valid), stderr(&valid));

    let refused = |file: &str, yaml: &str, said: &[&str]| {
        p.write_schema(file, yaml);
        let out = p.pbps(&["validate"]);
        let text = format!("{}{}", stdout(&out), stderr(&out));
        assert_ne!(code(&out), 0, "{yaml}");
        for phrase in said {
            assert!(text.contains(phrase), "missing {phrase:?} in {text}");
        }
        p.remove_schema(file);
    };
    // Text after the closing `END`.
    refused(
        "b.trigger.yml",
        &trigger(
            "after",
            "items",
            "AFTER INSERT ON items BEGIN SELECT 1; END; DROP TABLE items",
        ),
        &["main.items.after", "must end at the `END`"],
    );
    // `on:` and the text disagree.
    refused(
        "b.trigger.yml",
        &trigger("wrong", "other", good),
        &["main.other.wrong", "its definition puts it on `items`"],
    );
    // A table the declarations do not hold.
    refused(
        "b.trigger.yml",
        &trigger(
            "orphan",
            "missing",
            "AFTER INSERT ON missing BEGIN SELECT 1; END",
        ),
        &["main.missing.orphan", "not declared here"],
    );
    // A timing its target does not take, and a column its table does not have.
    refused(
        "b.trigger.yml",
        &trigger(
            "instead",
            "other",
            "INSTEAD OF INSERT ON other BEGIN SELECT 1; END",
        ),
        &["main.other.instead", "only on a view"],
    );
    refused(
        "b.trigger.yml",
        &trigger(
            "watches",
            "other",
            "AFTER UPDATE OF gone ON other BEGIN SELECT 1; END",
        ),
        &["main.other.watches", "`UPDATE OF gone`"],
    );
    // One name on two tables.
    refused(
        "b.trigger.yml",
        &trigger("G", "other", "AFTER INSERT ON other BEGIN SELECT 1; END"),
        &["main.items.g", "main.other.G", "one namespace"],
    );
    // Negative: another name on the other table is free.
    p.write_schema(
        "b.trigger.yml",
        &trigger("h", "other", "AFTER INSERT ON other BEGIN SELECT 1; END"),
    );
    let two = p.pbps(&["validate"]);
    assert_eq!(code(&two), 0, "{}{}", stdout(&two), stderr(&two));
}

/// Two tables that each have a column `b`.
const TWO_TABLES: &str = "CREATE TABLE t (a integer, b integer); CREATE TABLE u (b integer);";

/// `t` and `u` with the view `v` over them, adopted.
fn adopted_view(tag: &str, view: &str) -> SqliteProject {
    adopted(tag, &format!("{TWO_TABLES} CREATE VIEW v AS {view};"))
}

fn rename_b_to_c(p: &SqliteProject) {
    edit_schema(p, "main.t.yml", "  b:", "  c:");
    let renamed = p.pbps(&["rename", "main.t.b", "c"]);
    assert_eq!(code(&renamed), 0, "{}", stderr(&renamed));
}

fn rename_t_to_t2(p: &SqliteProject) {
    edit_schema(p, "main.t.yml", "table: main.t", "table: main.t2");
    let renamed = p.pbps(&["rename-table", "main.t", "main.t2"]);
    assert_eq!(code(&renamed), 0, "{}", stderr(&renamed));
}

/// `plan --db` is a finding that names the view and both texts, and leaves
/// neither a plan file nor a ledger entry.
fn refused_for_the_rewrite(p: &SqliteProject, was: &str, now: &str) {
    // Two failed or empty listings would compare equal and show nothing.
    let ledger = |p: &SqliteProject| {
        let out = p.pbps(&["state", "list", "--db", p.db_str()]);
        assert_eq!(code(&out), 0, "{}{}", stdout(&out), stderr(&out));
        let listed = stdout(&out);
        assert!(listed.contains("adopted"), "{listed}{}", stderr(&out));
        listed
    };
    let before = ledger(p);
    let plan = p.dir.join("rewritten.plan.json");
    let out = p.pbps(&["plan", "--db", p.db_str(), "--out", plan.to_str().unwrap()]);
    let said = format!("{}{}", stdout(&out), stderr(&out));
    assert_eq!(code(&out), 2, "{said}");
    assert!(
        said.contains(&format!(
            "view main.v: before the plan `{was}`, after it `{now}`"
        )),
        "{said}"
    );
    assert!(said.contains("so that the plan restates it"), "{said}");
    assert!(!plan.exists(), "{said}");
    assert_eq!(ledger(p), before);
    let json = p.pbps(&["plan", "--db", p.db_str(), "--format", "json"]);
    assert_eq!(code(&json), 2, "{}", stdout(&json));
    assert!(
        stdout(&json).contains("\"rehearsal.structural\""),
        "{}",
        stdout(&json)
    );
}

/// SQLite's renames rewrite the views that read the old name, and apply refuses
/// a plan that moved a view it does not write, so the rehearsal refuses it first
/// (DEC-3165.1).
#[test]
fn a_rename_a_declared_view_did_not_follow_is_refused_by_the_rehearsal() {
    type Rename = fn(&SqliteProject);
    let cases: [(&str, Rename, &str, &str); 2] = [
        (
            "column",
            rename_b_to_c,
            "SELECT b FROM t",
            "SELECT \"c\" FROM t",
        ),
        (
            "table",
            rename_t_to_t2,
            "SELECT a FROM t",
            "SELECT a FROM \"t2\"",
        ),
    ];
    for (case, rename, was, now) in cases {
        let p = adopted_view(&format!("unfollowed-{case}"), was);
        rename(&p);
        refused_for_the_rewrite(&p, was, now);
        // Without the rehearsal the apply still refuses, and changes nothing.
        let held = schema_text(&p.db);
        let (plan, _) = planned(&p, "unrehearsed.plan.json", &["--no-rehearse"]);
        let applied = apply_saved(&p, &plan, "rename");
        let said = format!("{}{}", stdout(&applied), stderr(&applied));
        assert_ne!(code(&applied), 0, "{said}");
        assert!(said.contains("main.v"), "{said}");
        assert_eq!(schema_text(&p.db), held, "{said}");
    }

    // Negative: another table's column of the same name is not rewritten.
    let p = adopted_view("unfollowed-other", "SELECT u.b FROM u, t");
    rename_b_to_c(&p);
    let (plan, _) = planned(&p, "other.plan.json", &[]);
    applies_and_settles(&p, &plan, "rename");

    // Negative: a declaration that follows the rename is written by the plan.
    let followed: [(&str, Rename, &str, &str, &str); 2] = [
        (
            "column",
            rename_b_to_c,
            "SELECT b FROM t",
            "SELECT b",
            "SELECT c",
        ),
        (
            "table",
            rename_t_to_t2,
            "SELECT a FROM t",
            "FROM t",
            "FROM t2",
        ),
    ];
    for (case, rename, view, from, to) in followed {
        let p = adopted_view(&format!("followed-{case}"), view);
        rename(&p);
        edit_schema(&p, "main.v.view.yml", from, to);
        let (plan, said) = planned(&p, "followed.plan.json", &[]);
        assert!(said.contains("restate view"), "{said}");
        applies_and_settles(&p, &plan, "rename");
    }

    // Negative: apply does not compare a view the project does not manage.
    let p = adopted("unfollowed-unmanaged", TWO_TABLES);
    exec_sqlite(&p.db, "CREATE VIEW w AS SELECT b FROM t");
    rename_b_to_c(&p);
    let (plan, _) = planned(&p, "unmanaged.plan.json", &[]);
    applies_and_settles(&p, &plan, "rename");
    assert!(
        schema_text(&p.db).contains(&"CREATE VIEW w AS SELECT \"c\" FROM t".to_owned()),
        "the engine did rewrite it"
    );
}

/// A column rename also requotes a double-quoted string in every view (#3160).
/// The declaration followed nothing there, and the same remedy holds.
#[test]
fn a_requoted_string_is_refused_until_the_view_declares_what_the_engine_stores() {
    let p = adopted_view("requoted", "SELECT \"hi\" AS k FROM u");
    rename_b_to_c(&p);
    refused_for_the_rewrite(&p, "SELECT \"hi\" AS k FROM u", "SELECT 'hi' AS k FROM u");
    // Negative: written as it will read, the plan restates the view and applies.
    edit_schema(&p, "main.v.view.yml", "\"hi\"", "'hi'");
    let (plan, _) = planned(&p, "requoted.plan.json", &[]);
    applies_and_settles(&p, &plan, "rename");
}

/// A plan that a rehearsal refuses, in the words it said.
fn refused_by_rehearsal(p: &SqliteProject) -> String {
    let plan = p.dir.join("rehearsed.plan.json");
    let out = p.pbps(&["plan", "--db", p.db_str(), "--out", plan.to_str().unwrap()]);
    let said = format!("{}{}", stdout(&out), stderr(&out));
    assert_eq!(code(&out), 2, "{said}");
    assert!(!plan.exists(), "a refused plan is not written:\n{said}");
    said
}

/// A view with a trigger `UPDATE OF` two of its columns and one `OF` the rowid,
/// which a view has for a write alone.
const WATCHED_VIEW: &str = "\
CREATE TABLE t (a integer, c integer);
CREATE VIEW v AS SELECT a, c AS x FROM t;
CREATE TRIGGER g INSTEAD OF UPDATE OF a, x ON v BEGIN SELECT 1; END;
CREATE TRIGGER r INSTEAD OF UPDATE OF rowid ON v BEGIN SELECT 1; END;
";

/// SQLite keeps a view's trigger `UPDATE OF` a column the view has lost, so the
/// plan applied and the trigger stopped firing. The rehearsal refuses it (#3017).
#[test]
fn a_view_edit_that_leaves_a_trigger_watching_a_lost_column_is_refused() {
    let p = adopted("view-watched", WATCHED_VIEW);
    // Negative: a trigger `OF rowid` on a view is a working one, in a plan that
    // restates it too.
    edit_schema(
        &p,
        "main.v.view.yml",
        "SELECT a, c AS x",
        "SELECT a, c + 0 AS x",
    );
    let (kept, _) = planned(&p, "kept.plan.json", &[]);
    applies_and_settles(&p, &kept, "");

    edit_schema(&p, "main.v.view.yml", "AS x", "AS y");
    let before = schema_text(&p.db);
    let said = refused_by_rehearsal(&p);
    assert!(
        said.contains("the trigger `g` does not fire for all it lists after the plan")
            && said.contains("it is `UPDATE OF x` and `v` has no such column"),
        "{said}"
    );
    assert!(!said.contains("the trigger `r`"), "{said}");
    assert_eq!(schema_text(&p.db), before);
}

/// The single identity file is no longer read (#3406). In a project whose
/// identities are only in a leftover `schema.ids.json`, `validate` reads a
/// fresh project, and `plan` against a database whose ledger records the
/// objects refuses: the identity it would mint is not the one the ledger
/// holds. Nothing is written in either case.
#[test]
fn a_leftover_single_identity_file_beside_a_ledger_is_refused_as_a_replaced_identity() {
    let p = SqliteProject::new("leftover-single-file");
    p.bootstrap_starter();
    let ids_dir = p.root.join(".pbps/ids");
    let ids = pbps_model::ids_tree::assemble(&pbps_load::read_ids_tree(&ids_dir).unwrap()).unwrap();
    let leftover = serde_json::to_string_pretty(&ids).unwrap();
    std::fs::write(p.root.join("schema.ids.json"), &leftover).unwrap();
    std::fs::remove_dir_all(&ids_dir).unwrap();

    let validate = p.pbps(&["validate"]);
    assert_eq!(code(&validate), 0, "{}", stderr(&validate));
    assert!(
        stdout(&validate).contains("No identity file yet"),
        "{}",
        stdout(&validate)
    );

    let plan = p.pbps(&["plan", "--db", p.db_str(), "--format", "json"]);
    assert_ne!(code(&plan), 0, "{}", stdout(&plan));
    let report: serde_json::Value = serde_json::from_str(&stdout(&plan)).unwrap();
    assert!(
        report["findings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["id"] == "identity.replaced"),
        "{report}"
    );
    assert!(pbps_load::read_ids_tree(&ids_dir).unwrap().is_empty());
    assert_eq!(
        std::fs::read_to_string(p.root.join("schema.ids.json")).unwrap(),
        leftover
    );

    // Negative: the same identities as a tree plan with nothing to do.
    std::fs::remove_file(p.root.join("schema.ids.json")).unwrap();
    let dirs = pbps_model::ids_tree::Placement {
        paths: ids
            .tables
            .keys()
            .map(|u| (u.clone(), format!("{u}.json")))
            .collect(),
        ..Default::default()
    };
    for (rel, text) in pbps_model::ids_tree::split(&ids, &dirs).unwrap() {
        let path = ids_dir.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    let plan = p.pbps(&["plan", "--db", p.db_str(), "--format", "json"]);
    let report: serde_json::Value = serde_json::from_str(&stdout(&plan)).unwrap();
    assert!(
        !report["findings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["id"] == "identity.replaced"),
        "{report}"
    );
}

/// A write-protected directory is named by the step that meets it first (SPEC
/// §7.5, DEC-3502.6): the lock, where the journal cannot be made, and the
/// connect, where a write-ahead database cannot make its shared memory. A
/// leftover journal makes the engine report an I/O error, which stays its own.
#[cfg(unix)]
#[test]
fn an_apply_in_a_write_protected_directory_is_named_by_the_step_that_meets_it() {
    use std::os::unix::fs::PermissionsExt;
    const NAMED: &str = "write-protected";
    for (tag, wal, journal, expected, at) in [
        ("protected", false, false, NAMED, "(code 1544)"),
        ("protected-wal", true, false, NAMED, "reading the schema"),
        (
            "protected-journal",
            false,
            true,
            "disk I/O error",
            "SQLite reported code 2570 on",
        ),
    ] {
        let mut p = SqliteProject::new(tag);
        let data = p.dir.join("data");
        std::fs::create_dir(&data).unwrap();
        p.db = data.join("app.db");
        p.bootstrap_starter();
        if wal {
            exec_sqlite(&p.db, "PRAGMA journal_mode = WAL");
        }
        p.write_schema(
            "main.items.yml",
            &ITEMS_TABLE.replace(
                "primary_key: [id]\n",
                "  note:\n    type: text\n    nullable: true\nprimary_key: [id]\n",
            ),
        );
        assert_eq!(code(&p.pbps(&["plan"])), 0);
        let plan = p.dir.join("note.plan.json");
        let made = p.pbps(&["plan", "--db", p.db_str(), "--out", plan.to_str().unwrap()]);
        assert_eq!(code(&made), 0, "{}", stderr(&made));
        let checksum = plan_checksum(&plan);
        let apply = || {
            p.pbps(&[
                "apply",
                "--db",
                p.db_str(),
                "--plan",
                plan.to_str().unwrap(),
                "--checksum",
                &checksum,
            ])
        };
        let left = data.join("app.db-journal");
        if journal {
            std::fs::write(&left, b"").unwrap();
        }
        let protect = |mode| {
            std::fs::set_permissions(&data, std::fs::Permissions::from_mode(mode)).unwrap();
        };
        protect(0o555);
        if std::fs::File::create(data.join("probe")).is_ok() {
            protect(0o755);
            eprintln!("skipped: this process ignores directory permissions");
            return;
        }
        let refused = apply();
        protect(0o755);
        assert_eq!(code(&refused), 1, "{tag}: {}", stderr(&refused));
        let text = stderr(&refused);
        assert!(text.contains(expected), "{tag}: {text}");
        assert!(text.contains(at), "{tag}: {text}");
        assert!(text.contains("app.db"), "{tag}: {text}");
        assert_eq!(text.contains(NAMED), !journal, "{tag}: {text}");
        let columns = "SELECT name FROM pragma_table_info('items') ORDER BY name";
        assert_eq!(names(&p.db, columns), ["id", "name"], "{tag}");
        // Negative: with the directory writable again the same plan applies.
        if journal {
            // The read above may already have cleared the empty journal.
            let _ = std::fs::remove_file(&left);
        }
        let applied = apply();
        assert_eq!(code(&applied), 0, "{tag}: {}", stderr(&applied));
        assert_eq!(names(&p.db, columns), ["id", "name", "note"], "{tag}");
    }
}

/// `edit` says how a module reaches the engine, so a plan changed there after
/// it was approved is not the approved plan, and `apply` refuses it by its
/// checksum before it runs anything.
#[test]
fn apply_refuses_a_plan_whose_module_edit_was_changed_after_approval() {
    let p = SqliteProject::new("module-edit");
    p.bootstrap_starter();
    let plan_and_apply = |file: &Path, checksum: &str| {
        p.pbps(&[
            "apply",
            "--db",
            p.db_str(),
            "--plan",
            file.to_str().unwrap(),
            "--checksum",
            checksum,
        ])
    };
    let plan_to = |file: &Path| {
        assert_eq!(code(&p.pbps(&["plan"])), 0);
        let planned = p.pbps(&["plan", "--db", p.db_str(), "--out", file.to_str().unwrap()]);
        assert_eq!(code(&planned), 0, "{}", stderr(&planned));
    };

    p.write_schema("main.v_items.yml", ITEMS_VIEW);
    let create = p.dir.join("create.plan.json");
    plan_to(&create);
    let created = plan_and_apply(&create, &plan_checksum(&create));
    assert_eq!(code(&created), 0, "{}", stderr(&created));

    p.write_schema(
        "main.v_items.yml",
        "view: main.v_items\ndefinition: |-\n  SELECT id FROM main.items\n",
    );
    let edit = p.dir.join("edit.plan.json");
    plan_to(&edit);
    let approved = plan_checksum(&edit);
    let written = std::fs::read_to_string(&edit).unwrap();
    let mut plan: serde_json::Value = serde_json::from_str(&written).unwrap();
    let change = &mut plan["changes"]["changes"][0];
    assert_eq!(change["op"], "alter_module", "{change}");
    assert_eq!(change["edit"], "replace", "{change}");
    change["edit"] = "rebuild".into();
    std::fs::write(&edit, serde_json::to_string_pretty(&plan).unwrap()).unwrap();

    let refused = plan_and_apply(&edit, &approved);
    assert_ne!(code(&refused), 0, "{}", stdout(&refused));
    assert!(
        stderr(&refused).contains("checksum"),
        "{}",
        stderr(&refused)
    );

    // Negative: the bytes that were approved still apply.
    std::fs::write(&edit, written).unwrap();
    let applied = plan_and_apply(&edit, &approved);
    assert_eq!(code(&applied), 0, "{}", stderr(&applied));
}

// ---------------------------------------------------------------------------
// A table rebuild across tables (#2950 slice 3b, DEC-2950.43). Each test runs
// on the bundled library; the same questions were first asked of a distribution
// SQLite in the planning notes of the slice.
// ---------------------------------------------------------------------------

const KEY_TO_P: &str = "foreign_keys:\n  to_p:\n    columns: [pid]\n    references: main.p(id)\n    \
     on_delete: cascade\n    on_update: cascade\n";

/// `main.p` and its child `main.c`, with two rows each, deployed.
fn parent_and_child(tag: &str, v: &str, pid: &str) -> SqliteProject {
    let p = built_from(
        tag,
        &[
            ("p", &format!("  v: {{type: {v}}}\n"), ""),
            ("c", &format!("  pid: {{type: {pid}}}\n"), KEY_TO_P),
        ],
    );
    exec_sqlite(
        &p.db,
        "INSERT INTO p VALUES (1, '10'), (2, '20'); INSERT INTO c VALUES (1, 1), (2, 2)",
    );
    committed(&p);
    p
}

fn stored_text(p: &SqliteProject, table: &str) -> Vec<String> {
    names(
        &p.db,
        &format!("SELECT sql FROM sqlite_schema WHERE name = '{table}'"),
    )
}

/// A rebuilt parent leaves its child's text alone, and what the child's key does
/// on a delete or an update of the parent is what it did. Negative: an orphan is
/// still refused by the key.
#[test]
fn a_rebuilt_parent_keeps_its_child_and_the_actions_of_its_key() {
    let p = parent_and_child("rebuilt-parent", "text", "integer");
    let child = stored_text(&p, "c");
    declare(&p, &[("p", "  v: {type: integer}\n", "")], &[]);
    let (plan, said) = {
        identities(&p);
        planned(&p, "parent.plan.json", &[])
    };
    assert!(said.contains("rebuild table main.p"), "{said}");
    applies_and_settles(&p, &plan, "narrowing,table-rebuild");
    assert_eq!(
        stored_text(&p, "c"),
        child,
        "the child's text is not rewritten"
    );
    assert_eq!(
        names(&p.db, "SELECT CAST(count(*) AS text) FROM c"),
        ["2"],
        "no row of the child was lost"
    );
    let (done, left) = outcome(
        &p.db,
        "DELETE FROM p WHERE id = 1",
        "SELECT CAST(count(*) AS text) FROM c",
    );
    assert!(done && left == ["1"], "the cascade acts: {left:?}");
    let (done, rows) = outcome(
        &p.db,
        "UPDATE p SET id = 7 WHERE id = 2",
        "SELECT CAST(pid AS text) FROM c WHERE id = 2",
    );
    assert!(done && rows == ["7"], "the update cascades: {rows:?}");
    let (done, _) = outcome(&p.db, "INSERT INTO c VALUES (3, 99)", "SELECT 'x'");
    assert!(!done, "an orphan is still refused");
}

/// A rebuilt child is written with its key as declared, keeps its rows, and the
/// key is enforced afterwards.
#[test]
fn a_rebuilt_child_keeps_its_rows_and_its_key() {
    let p = parent_and_child("rebuilt-child", "text", "integer");
    declare(&p, &[("c", "  pid: {type: text}\n", KEY_TO_P)], &[]);
    identities(&p);
    let (plan, said) = planned(&p, "child.plan.json", &[]);
    assert!(said.contains("rebuild table main.c"), "{said}");
    applies_and_settles(&p, &plan, "narrowing,table-rebuild");
    assert_eq!(names(&p.db, "SELECT CAST(count(*) AS text) FROM c"), ["2"]);
    let (done, _) = outcome(&p.db, "INSERT INTO c VALUES (3, 99)", "SELECT 'x'");
    assert!(!done, "an orphan is refused by the key the rebuild wrote");
    let (done, left) = outcome(
        &p.db,
        "DELETE FROM p WHERE id = 1",
        "SELECT CAST(count(*) AS text) FROM c",
    );
    assert!(done && left == ["1"], "{left:?}");
}

/// A table that references itself: its key names the final name, so the rebuilt
/// table's key reads as written and a delete cascades down the tree.
#[test]
fn a_table_with_a_key_to_itself_is_rebuilt_and_keeps_the_key() {
    let up = "foreign_keys:\n  up:\n    columns: [up]\n    references: main.tree(id)\n    \
              on_delete: cascade\n";
    let p = built_from(
        "self-key",
        &[("tree", "  up: {type: integer}\n  n: {type: text}\n", up)],
    );
    exec_sqlite(
        &p.db,
        "INSERT INTO tree VALUES (1, NULL, '1'), (2, 1, '2'), (3, 2, '3')",
    );
    committed(&p);
    declare(
        &p,
        &[("tree", "  up: {type: integer}\n  n: {type: integer}\n", up)],
        &[],
    );
    identities(&p);
    let (plan, said) = planned(&p, "tree.plan.json", &[]);
    assert!(said.contains("rebuild table main.tree"), "{said}");
    applies_and_settles(&p, &plan, "narrowing,table-rebuild");
    let (done, left) = outcome(
        &p.db,
        "DELETE FROM tree WHERE id = 1",
        "SELECT CAST(count(*) AS text) FROM tree",
    );
    assert!(
        done && left == ["0"],
        "the cascade runs down the tree: {left:?}"
    );
    assert!(
        stored_text(&p, "tree")[0].contains("REFERENCES \"tree\""),
        "the key names the table by its own name: {:?}",
        stored_text(&p, "tree")
    );
}

/// Two tables that reference each other, both rebuilt by one plan.
#[test]
fn two_tables_with_keys_to_each_other_are_rebuilt_by_one_plan() {
    let key = |on: &str, to: &str| {
        format!("foreign_keys:\n  k:\n    columns: [{on}]\n    references: main.{to}(id)\n")
    };
    let was = |ty: &str| {
        [
            (
                "a",
                format!("  b_id: {{type: integer}}\n  n: {{type: {ty}}}\n"),
                key("b_id", "b"),
            ),
            (
                "b",
                format!("  a_id: {{type: integer}}\n  n: {{type: {ty}}}\n"),
                key("a_id", "a"),
            ),
        ]
    };
    let declare_both = |p: &SqliteProject, ty: &str| {
        let tables = was(ty);
        let refs: Vec<(&str, &str, &str)> = tables
            .iter()
            .map(|(name, columns, rest)| (*name, columns.as_str(), rest.as_str()))
            .collect();
        declare(p, &refs, &[]);
    };
    let p = SqliteProject::new("cycle");
    declare_both(&p, "text");
    identities(&p);
    let boot = p.pbps(&["bootstrap", "--db", p.db_str(), "--create"]);
    assert_eq!(code(&boot), 0, "{}", stderr(&boot));
    exec_sqlite(
        &p.db,
        "INSERT INTO a VALUES (1, NULL, '1'); INSERT INTO b VALUES (1, 1, '1'); \
         UPDATE a SET b_id = 1",
    );
    committed(&p);
    declare_both(&p, "integer");
    identities(&p);
    let (plan, said) = planned(&p, "cycle.plan.json", &[]);
    assert!(
        said.contains("rebuild table main.a") && said.contains("rebuild table main.b"),
        "{said}"
    );
    applies_and_settles(&p, &plan, "narrowing,table-rebuild");
    let (done, _) = outcome(&p.db, "INSERT INTO a VALUES (2, 99, '2')", "SELECT 'x'");
    assert!(!done, "the key of a is enforced");
    let (done, _) = outcome(&p.db, "INSERT INTO b VALUES (2, 99, '2')", "SELECT 'x'");
    assert!(!done, "the key of b is enforced");
}

/// A rebuild makes a table the newest, and a plan that would change which of two
/// connected children of one parent is newer is refused when it is made, naming
/// both tables, and nothing is written. Negative: the newest one alone is not.
#[test]
fn a_plan_that_would_change_which_child_is_newer_is_refused_while_it_is_made() {
    let p = SqliteProject::new("newer-child");
    p.write_schema(
        "main.p.yml",
        "table: main.p\ncolumns:\n  id: {type: integer, nullable: false}\nprimary_key: [id]\n",
    );
    p.write_schema(
        "main.t.yml",
        "table: main.t\ncolumns:\n  a: {type: integer, nullable: false}\n  b: {type: text}\n\
         primary_key: [a]\nforeign_keys:\n  t_p:\n    columns: [a]\n    references: main.p(id)\n    \
         on_delete: cascade\n",
    );
    p.write_schema("main.y.yml", Y.1);
    identities(&p);
    let boot = p.pbps(&["bootstrap", "--db", p.db_str(), "--create"]);
    assert_eq!(code(&boot), 0, "{}", stderr(&boot));
    assert_eq!(
        names(
            &p.db,
            "SELECT name FROM sqlite_schema WHERE type = 'table' AND name IN ('t', 'y') \
             ORDER BY rowid"
        ),
        ["t", "y"]
    );
    committed(&p);
    p.write_schema(
        "main.t.yml",
        "table: main.t\ncolumns:\n  a: {type: integer, nullable: false}\n  b: {type: integer}\n\
         primary_key: [a]\nforeign_keys:\n  t_p:\n    columns: [a]\n    references: main.p(id)\n    \
         on_delete: cascade\n",
    );
    let (rc, said, wrote) = plan_db(&p, "newer.plan.json");
    assert_ne!(rc, 0, "{said}");
    for words in [
        "`main.t` and `main.y` both have foreign keys to `p`",
        "`y` was made after `t`",
        "nothing was planned",
    ] {
        assert!(said.contains(words), "{words}: {said}");
    }
    assert!(!wrote, "a refused plan is not written");
    // Negative: `y` is the newest, so rebuilding it moves nothing.
    p.write_schema(
        "main.t.yml",
        "table: main.t\ncolumns:\n  a: {type: integer, nullable: false}\n  b: {type: text}\n\
         primary_key: [a]\nforeign_keys:\n  t_p:\n    columns: [a]\n    references: main.p(id)\n    \
         on_delete: cascade\n",
    );
    p.write_schema(
        "main.y.yml",
        &Y.1.replace("p:\n    type: integer", "p:\n    type: text"),
    );
    let (rc, said, wrote) = plan_db(&p, "newest.plan.json");
    assert_eq!(rc, 0, "{said}");
    assert!(wrote, "{said}");
}

/// The order of the tables is the database's: a table renamed beside its rebuild
/// is read under the name the database holds, and the plan that would change
/// which child is newer is still refused, naming it as the database does
/// (DEC-3544.4). Negative: the same plan without the rename is refused alike.
#[test]
fn a_renamed_table_is_still_held_to_the_order_of_the_children_of_its_parent() {
    let child = |name: &str, b: &str| {
        format!(
            "table: main.{name}\ncolumns:\n  a: {{type: integer, nullable: false}}\n  b: {{type: {b}}}\n\
             primary_key: [a]\nforeign_keys:\n  t_p:\n    columns: [a]\n    references: main.p(id)\n    \
             on_delete: cascade\n"
        )
    };
    for rename in [false, true] {
        let p = SqliteProject::new(&format!("newer-child-rename-{rename}"));
        p.write_schema(
            "main.p.yml",
            "table: main.p\ncolumns:\n  id: {type: integer, nullable: false}\nprimary_key: [id]\n",
        );
        p.write_schema("main.t.yml", &child("t", "text"));
        p.write_schema("main.y.yml", Y.1);
        identities(&p);
        let boot = p.pbps(&["bootstrap", "--db", p.db_str(), "--create"]);
        assert_eq!(code(&boot), 0, "{}", stderr(&boot));
        committed(&p);
        if rename {
            p.remove_schema("main.t.yml");
            p.write_schema("main.s.yml", &child("s", "integer"));
            p.write_schema("main.y.yml", &Y.1.replace("main.t(a)", "main.s(a)"));
            let out = p.pbps(&["intent", "--rename-table", "main.t", "main.s"]);
            assert_eq!(code(&out), 0, "{}", stderr(&out));
        } else {
            p.write_schema("main.t.yml", &child("t", "integer"));
        }
        let (rc, said, wrote) = plan_db(&p, "newer.plan.json");
        assert_ne!(rc, 0, "{rename}: {said}");
        for words in [
            "`main.t` and `main.y` both have foreign keys to `p`",
            "`y` was made after `t`",
            "nothing was planned",
        ] {
            assert!(said.contains(words), "{rename}: {words}: {said}");
        }
        assert!(!wrote, "a refused plan is not written");
    }
}

/// A parent's primary key moves while its old key stays unique: the child's key
/// still finds its parent, so the child is not rebuilt (DEC-2950.43).
#[test]
fn a_parent_whose_key_moves_does_not_take_its_children_with_it() {
    let p = parent_and_child("key-moves", "text", "integer");
    let child = stored_text(&p, "c");
    p.write_schema(
        "main.p.yml",
        "table: main.p\ncolumns:\n  id: {type: integer, nullable: false}\n  \
         v: {type: text, nullable: false}\nprimary_key: [v]\nunique:\n  p_id: [id]\n",
    );
    identities(&p);
    let (plan, said) = planned(&p, "moved.plan.json", &[]);
    assert!(said.contains("rebuild table main.p"), "{said}");
    assert!(
        said.lines().all(|line| line.trim() != "main.c"),
        "no step of the child: {said}"
    );
    applies_and_settles(&p, &plan, "destructive,not-null,constraint,table-rebuild");
    assert_eq!(stored_text(&p, "c"), child);
    let (done, _) = outcome(&p.db, "INSERT INTO c VALUES (3, 99)", "SELECT 'x'");
    assert!(!done, "the child's key still finds its parent by `id`");
}

/// A plan that adds a key to an older table onto a new unique rule of a younger
/// one is planned with the younger table's block first, which makes the rule the
/// key needs, and applied in one go (DEC-2950.43). Negative: the younger table
/// gaining the key onto the older one's rule runs in the order it was made.
#[test]
fn a_key_added_ahead_of_the_rule_it_needs_in_a_younger_rebuild_is_planned_parent_first() {
    let k = "  k: {type: text}\n";
    let rule = "unique:\n  u_k: [k]\n";
    let key = |parent: &str| {
        format!("foreign_keys:\n  to_parent:\n    columns: [k]\n    references: main.{parent}(k)\n")
    };
    let p = SqliteProject::new("old-child-new-rule");
    declare(&p, &[("a_child", k, ""), ("b_parent", k, "")], &[]);
    identities(&p);
    let boot = p.pbps(&["bootstrap", "--db", p.db_str(), "--create"]);
    assert_eq!(code(&boot), 0, "{}", stderr(&boot));
    exec_sqlite(
        &p.db,
        "INSERT INTO b_parent VALUES (1, 'x'); INSERT INTO a_child VALUES (1, 'x')",
    );
    committed(&p);
    declare(
        &p,
        &[("a_child", k, &key("b_parent")), ("b_parent", k, rule)],
        &[],
    );
    let (rc, said, wrote) = plan_db(&p, "both.plan.json");
    assert_eq!(rc, 0, "{said}");
    assert!(wrote, "{said}");
    let (parent, child) = (
        said.find("rebuild table main.b_parent").expect(&said),
        said.find("rebuild table main.a_child").expect(&said),
    );
    assert!(parent < child, "the parent's block runs first: {said}");
    applies_and_settles(
        &p,
        &p.dir.join("both.plan.json"),
        "constraint,table-rebuild",
    );
    let (done, _) = outcome(
        &p.db,
        "INSERT INTO a_child VALUES (2, 'nobody')",
        "SELECT 'x'",
    );
    assert!(!done, "the key the older table gained is enforced");

    // Negative: the older table's rule, the younger table's key.
    let p = SqliteProject::new("young-child-old-rule");
    declare(&p, &[("a_parent", k, ""), ("b_child", k, "")], &[]);
    identities(&p);
    let boot = p.pbps(&["bootstrap", "--db", p.db_str(), "--create"]);
    assert_eq!(code(&boot), 0, "{}", stderr(&boot));
    exec_sqlite(
        &p.db,
        "INSERT INTO a_parent VALUES (1, 'x'); INSERT INTO b_child VALUES (1, 'x')",
    );
    committed(&p);
    declare(
        &p,
        &[("a_parent", k, rule), ("b_child", k, &key("a_parent"))],
        &[],
    );
    let (rc, said, wrote) = plan_db(&p, "ordered.plan.json");
    assert_eq!(rc, 0, "{said}");
    assert!(wrote, "{said}");
    applies_and_settles(
        &p,
        &p.dir.join("ordered.plan.json"),
        "constraint,table-rebuild",
    );
}

/// Moving a parent's block ahead of an older child's changes nothing a child can
/// see, but a block moved ahead of an older table that is a child of the same
/// parent would make it the newer: R5 judges the order the plan really leaves,
/// and refuses it by name when the plan is made (DEC-2950.43). Here the older
/// `c1` needs the key the newer `c2` makes, and both have keys to `p`.
#[test]
fn a_block_moved_ahead_of_an_older_sibling_is_judged_by_the_order_it_leaves() {
    let k = "  k: {type: text}\n  pid: {type: integer}\n";
    let to_p = "foreign_keys:\n  to_p:\n    columns: [pid]\n    references: main.p(id)\n    \
                on_delete: cascade\n";
    let p = SqliteProject::new("moved-sibling");
    declare(&p, &[("p", "", ""), ("c1", k, to_p), ("c2", k, to_p)], &[]);
    identities(&p);
    let boot = p.pbps(&["bootstrap", "--db", p.db_str(), "--create"]);
    assert_eq!(code(&boot), 0, "{}", stderr(&boot));
    committed(&p);
    let to_c2 = format!("{to_p}  to_c2:\n    columns: [k]\n    references: main.c2(k)\n");
    declare(
        &p,
        &[
            ("p", "", ""),
            ("c1", k, &to_c2),
            ("c2", k, &format!("{to_p}unique:\n  u_k: [k]\n")),
        ],
        &[],
    );
    let (rc, said, wrote) = plan_db(&p, "swap.plan.json");
    assert_ne!(rc, 0, "{said}");
    assert!(!wrote, "a refused plan is not written: {said}");
    for words in [
        "`main.c1` and `main.c2` both have foreign keys to `p`",
        "nothing was planned",
    ] {
        assert!(said.contains(words), "{words}: {said}");
    }
    // Negative: with no key from `c1` to `c2` the same rule is planned, `c2`
    // rebuilt alone, which moves nothing older.
    declare(
        &p,
        &[
            ("p", "", ""),
            ("c1", k, to_p),
            ("c2", k, &format!("{to_p}unique:\n  u_k: [k]\n")),
        ],
        &[],
    );
    let (rc, said, _) = plan_db(&p, "alone.plan.json");
    assert_eq!(rc, 0, "{said}");
}

/// Two tables that each gain a key onto a rule the other gains in the same plan
/// have no order: refused by name, and the plans the refusal asks for, the two
/// rules and then the two keys, apply (DEC-2950.43).
#[test]
fn two_tables_that_each_name_a_key_the_other_makes_are_refused_and_planned_in_two() {
    let k = "  k: {type: text}\n";
    let rule = "unique:\n  u_k: [k]\n";
    let key = |parent: &str| {
        format!("foreign_keys:\n  to_other:\n    columns: [k]\n    references: main.{parent}(k)\n")
    };
    let p = SqliteProject::new("key-circle");
    declare(&p, &[("a", k, ""), ("b", k, "")], &[]);
    identities(&p);
    let boot = p.pbps(&["bootstrap", "--db", p.db_str(), "--create"]);
    assert_eq!(code(&boot), 0, "{}", stderr(&boot));
    committed(&p);
    declare(
        &p,
        &[
            ("a", k, &format!("{rule}{}", key("b"))),
            ("b", k, &format!("{rule}{}", key("a"))),
        ],
        &[],
    );
    let (rc, said, wrote) = plan_db(&p, "circle.plan.json");
    assert_ne!(rc, 0, "{said}");
    assert!(!wrote, "{said}");
    assert!(said.contains("main.a") && said.contains("main.b"), "{said}");
    declare(&p, &[("a", k, rule), ("b", k, rule)], &[]);
    let (rc, said, _) = plan_db(&p, "rules.plan.json");
    assert_eq!(rc, 0, "{said}");
    applies_and_settles(
        &p,
        &p.dir.join("rules.plan.json"),
        "constraint,table-rebuild",
    );
    committed(&p);
    // Each key in a plan of its own: a key onto a table whose rows the plan
    // rebuilds too waits for that table's rows, so two of them wait on each other.
    for (name, a_key, b_key) in [("first", true, false), ("second", true, true)] {
        let on = |keyed: bool, parent: &str| {
            let held = if keyed { key(parent) } else { String::new() };
            format!("{rule}{held}")
        };
        declare(
            &p,
            &[("a", k, &on(a_key, "b")), ("b", k, &on(b_key, "a"))],
            &[],
        );
        let (rc, said, _) = plan_db(&p, &format!("{name}.plan.json"));
        assert_eq!(rc, 0, "{name}: {said}");
        applies_and_settles(
            &p,
            &p.dir.join(format!("{name}.plan.json")),
            "constraint,table-rebuild",
        );
        committed(&p);
    }
}

/// A key that names no column binds to the parent's primary key, so a plan that
/// moves that key is refused while it is made (it was refused at apply only).
/// Negative: the same plan with the key's column named is planned.
#[test]
fn a_primary_key_that_moves_under_a_key_naming_no_column_is_refused_while_the_plan_is_made() {
    let key_moves = "table: main.p\ncolumns:\n  id: {type: integer, nullable: false}\n  \
                     v: {type: text, nullable: false}\nprimary_key: [v]\nunique:\n  p_id: [id]\n";
    let p = built_from(
        "implicit-key",
        &[("p", "  v: {type: text, nullable: false}\n", "")],
    );
    // The reader leaves a key that names no column out of the model, so the
    // child's declarations need not say it.
    exec_sqlite(
        &p.db,
        "CREATE TABLE kid(p integer REFERENCES p); INSERT INTO p VALUES (1, 'a')",
    );
    committed(&p);
    p.write_schema("main.p.yml", key_moves);
    let (rc, said, wrote) = plan_db(&p, "implicit.plan.json");
    assert_ne!(rc, 0, "{said}");
    assert!(
        said.contains("a foreign key of `kid` references the table without naming a column")
            && said.contains("nothing was planned"),
        "{said}"
    );
    assert!(!wrote, "a refused plan is not written");
}

/// A key that names no column and names the new name of a table the plan renames
/// binds to that table's primary key once the rename has run, so a plan that
/// renames the table and moves the key is refused while it is made, as the two
/// plans are (#3536). With the rehearsal off too: it is no later check's to find.
/// Negative: the same plan without the child is planned and applied, and so is
/// one whose key names its column.
#[test]
fn a_key_naming_the_new_name_is_seen_when_a_plan_renames_the_table_and_moves_its_key() {
    let table = |key: &str| {
        format!(
            "table: main.dst\ncolumns:\n  id: {{type: integer, nullable: false}}\n  \
             v: {{type: text, nullable: false}}\n{key}"
        )
    };
    let (keeps, moves) = (
        table("primary_key: [id]\n"),
        table("primary_key: [v]\nunique:\n  p_id: [id]\n"),
    );
    let start = |tag: &str, child: Option<&str>| {
        let p = built_from(
            &format!("rn-key-{tag}"),
            &[("p", "  v: {type: text, nullable: false}\n", "")],
        );
        exec_sqlite(&p.db, "INSERT INTO p VALUES (1, 'a'), (2, 'b')");
        if let Some(child) = child {
            exec_sqlite(
                &p.db,
                &format!(
                    "PRAGMA foreign_keys = OFF; CREATE TABLE kid(p integer REFERENCES {child}); \
                     INSERT INTO kid VALUES (1)"
                ),
            );
        }
        committed(&p);
        p.remove_schema("main.p.yml");
        p.write_schema("main.dst.yml", &keeps);
        let out = p.pbps(&["intent", "--rename-table", "main.p", "main.dst"]);
        assert_eq!(code(&out), 0, "{}", stderr(&out));
        p
    };
    let refused = |said: &str, wrote: bool| {
        assert!(
            said.contains("a foreign key of `kid` references the table without naming a column")
                && said.contains("nothing was planned"),
            "{said}"
        );
        assert!(!wrote, "a refused plan is not written");
    };
    // One plan, with the rehearsal on and off: the plan's own check says it.
    for (tag, extra) in [("on", None), ("off", Some("--no-rehearse"))] {
        let p = start(tag, Some("dst"));
        p.write_schema("main.dst.yml", &moves);
        p.pbps(&["plan"]);
        let file = p.dir.join("one.plan.json");
        let mut plan = vec!["plan", "--db", p.db_str(), "--out", file.to_str().unwrap()];
        plan.extend(extra);
        let out = p.pbps(&plan);
        assert_ne!(code(&out), 0, "{tag}");
        refused(&format!("{}{}", stdout(&out), stderr(&out)), file.exists());
    }
    // Two plans: the rename, then the key. The second sees the key under the name.
    let p = start("two", Some("dst"));
    one_plan(&p, "first.plan.json", RENAME_ALLOW);
    p.write_schema("main.dst.yml", &moves);
    let (rc, said, wrote) = plan_db(&p, "second.plan.json");
    assert_ne!(rc, 0, "{said}");
    refused(&said, wrote);
    // A key to the old name: the rename rewrites it, and the plan sees it.
    let p = start("old", Some("p"));
    p.write_schema("main.dst.yml", &moves);
    let (rc, said, wrote) = plan_db(&p, "old.plan.json");
    assert_ne!(rc, 0, "{said}");
    refused(&said, wrote);
    // Negatives: no child, and a key that names its column.
    for (tag, child) in [("none", None), ("column", Some("dst(id)"))] {
        let p = start(tag, child);
        p.write_schema("main.dst.yml", &moves);
        let (rc, said, _) = plan_db(&p, "n.plan.json");
        assert_eq!(rc, 0, "{tag}: {said}");
        applies_and_settles(&p, &p.dir.join("n.plan.json"), RENAME_ALLOW);
        assert_eq!(
            names(&p.db, "SELECT id || v FROM dst ORDER BY id"),
            ["1a", "2b"],
            "{tag}"
        );
    }
}

/// A name the plan's rename takes from a table of the database is not one a key
/// can dangle to: the key to that table is rewritten with it, so a plan that then
/// gives the name to another table and moves its key is planned and applied, with
/// two renames or with a chain of three, and the key goes with the table it
/// named (#3536). Negative: a key to a name no table of the database holds is
/// still refused (the test above), and the key stays on the table it named.
#[test]
fn a_key_to_a_name_the_plan_takes_from_another_table_goes_with_that_table() {
    let yaml = |name: &str, moves: bool| {
        let key = if moves {
            "primary_key: [v]\nunique:\n  p_id: [id]\n"
        } else {
            "primary_key: [id]\n"
        };
        format!(
            "table: main.{name}\ncolumns:\n  id: {{type: integer, nullable: false}}\n  \
             v: {{type: text, nullable: false}}\n{key}"
        )
    };
    let v = "  v: {type: text, nullable: false}\n";
    // Each step is a rename in a revision of its own, recorded before the plan.
    for (tag, tables, steps) in [
        (
            "two",
            &["a", "b"][..],
            &[("b", "c", false), ("a", "b", true)][..],
        ),
        (
            "three",
            &["a", "b", "c"][..],
            &[("c", "d", false), ("b", "c", false), ("a", "b", true)][..],
        ),
    ] {
        let specs: Vec<(&str, &str, &str)> = tables.iter().map(|t| (*t, v, "")).collect();
        let p = built_from(&format!("rn-take-{tag}"), &specs);
        let rows: String = tables
            .iter()
            .map(|t| format!("INSERT INTO {t} VALUES (1, 'a'), (2, 'b'); "))
            .collect();
        exec_sqlite(
            &p.db,
            &format!(
                "PRAGMA foreign_keys = OFF; CREATE TABLE kid(p integer REFERENCES b); {rows} \
                 INSERT INTO kid VALUES (1)"
            ),
        );
        committed(&p);
        for (from, to, moves) in steps {
            p.remove_schema(&format!("main.{from}.yml"));
            p.write_schema(&format!("main.{to}.yml"), &yaml(to, *moves));
            let out = p.pbps(&[
                "intent",
                "--rename-table",
                &format!("main.{from}"),
                &format!("main.{to}"),
            ]);
            assert_eq!(code(&out), 0, "{tag}: {}", stderr(&out));
            p.pbps(&["plan"]);
        }
        let (rc, said, _) = plan_db(&p, "take.plan.json");
        assert_eq!(rc, 0, "{tag}: {said}");
        applies_and_settles(&p, &p.dir.join("take.plan.json"), RENAME_ALLOW);
        assert_eq!(
            names(&p.db, "SELECT sql FROM sqlite_schema WHERE name = 'kid'"),
            ["CREATE TABLE kid(p integer REFERENCES \"c\")"],
            "{tag}: the key goes with the table it named"
        );
        assert_eq!(
            names(&p.db, "SELECT \"table\" FROM pragma_foreign_key_check"),
            Vec::<String>::new(),
            "{tag}"
        );
    }
}

/// A column with a default `ADD COLUMN` refuses is written by the rebuild, in one
/// plan: a nullable one holds NULL in the rows that exist and a `NOT NULL` one
/// the default, and a row written later takes the default in both (the
/// maintainer's decision on #3544, DEC-3544.6). The line says so. Two plans (the
/// column nullable, then its default) leave the same rows where the column may
/// hold NULL; a `NOT NULL` one is what two plans cannot make over rows. Negative:
/// a constant default is added in place, with no rebuild planned.
#[test]
fn a_default_add_column_refuses_is_written_by_the_rebuild_and_the_rows_hold_what_is_decided() {
    let both = "  a: {type: integer}\n  b: {type: text}\n";
    let column = |default: &str, nullable: bool| {
        let null = if nullable { "" } else { ", nullable: false" };
        format!("{both}  c: {{type: text{null}, default: \"{default}\"}}\n")
    };
    for (tag, default, shape) in [
        ("now", "CURRENT_TIMESTAMP", "____-__-__ __:__:__"),
        ("date", "CURRENT_DATE", "____-__-__"),
        ("sum", "(1+1)", "2"),
        ("abs", "(abs(-1))", "1"),
        ("clock", "(datetime('now'))", "____-__-__ __:__:__"),
    ] {
        let shaped = |value: &str| {
            value.len() == shape.len()
                && value
                    .chars()
                    .zip(shape.chars())
                    .all(|(v, s)| if s == '_' { v.is_ascii_digit() } else { v == s })
        };
        for nullable in [true, false] {
            let tag = format!("dflt-{tag}-{}", if nullable { "null" } else { "nn" });
            let p = a_and_b(&tag, "");
            exec_sqlite(&p.db, "INSERT INTO t VALUES (2, 3, 'y')");
            committed(&p);
            declare(&p, &[("t", &column(default, nullable), "")], &[]);
            p.pbps(&["plan"]);
            let (plan, said) = planned(&p, "one.plan.json", &[]);
            assert!(said.contains("~ rebuild table main.t"), "{tag}: {said}");
            let note = if nullable {
                "the rows that exist hold NULL in it"
            } else {
                "the rows that exist take the default"
            };
            assert!(
                said.contains(&format!("(done by the rebuild above; {note})")),
                "{tag}: {said}"
            );
            applies_and_settles(&p, &plan, RENAME_ALLOW);
            let old = names(&p.db, "SELECT coalesce(c, 'NULL') FROM t ORDER BY id");
            if nullable {
                assert_eq!(old, ["NULL", "NULL"], "{tag}");
            } else {
                assert!(old.iter().all(|v| shaped(v)), "{tag}: {old:?}");
            }
            exec_sqlite(&p.db, "INSERT INTO t(id, a, b) VALUES (9, 9, 'new')");
            let later = names(&p.db, "SELECT c FROM t WHERE id = 9");
            assert!(
                shaped(&later[0]),
                "{tag}: a later row takes the default: {later:?}"
            );
            assert_eq!(
                names(&p.db, "SELECT integrity_check FROM pragma_integrity_check"),
                ["ok"],
                "{tag}"
            );
        }
        // Two plans: the column nullable, then its default. The rows hold NULL
        // as the one plan leaves them.
        let two = a_and_b(&format!("dflt-{tag}-two"), "");
        exec_sqlite(&two.db, "INSERT INTO t VALUES (2, 3, 'y')");
        committed(&two);
        declare(
            &two,
            &[("t", &format!("{both}  c: {{type: text}}\n"), "")],
            &[],
        );
        one_plan(&two, "first.plan.json", "");
        declare(&two, &[("t", &column(default, true), "")], &[]);
        one_plan(&two, "second.plan.json", "table-rebuild");
        assert_eq!(
            names(&two.db, "SELECT coalesce(c, 'NULL') FROM t ORDER BY id"),
            ["NULL", "NULL"],
            "{tag}"
        );
    }
    // An empty table: the same plan, nothing to give a row.
    let p = built_from("dflt-empty", &[("t", both, "")]);
    declare(&p, &[("t", &column("CURRENT_TIMESTAMP", false), "")], &[]);
    one_plan(&p, "empty.plan.json", RENAME_ALLOW);
    exec_sqlite(&p.db, "INSERT INTO t(id, a, b) VALUES (1, 1, 'x')");
    assert_eq!(
        names(&p.db, "SELECT CAST(length(c) AS text) FROM t"),
        ["19"]
    );
    // Negative: a constant default stays the engine's own, with no rebuild.
    let p = a_and_b("dflt-constant", "");
    declare(&p, &[("t", &column("'k'", false), "")], &[]);
    p.pbps(&["plan"]);
    let (plan, said) = planned(&p, "constant.plan.json", &[]);
    assert!(!said.contains("rebuild"), "{said}");
    applies_and_settles(&p, &plan, "not-null");
    assert_eq!(names(&p.db, "SELECT c FROM t"), ["k"]);
}

/// A default's text only approximates the engine's own test of a constant
/// (DEC-3544.7). A digit separator is a constant to both, so it goes in place
/// and the rows that exist hold it. A default the engine adds in place that the
/// text does not read as one (`(CAST(1 AS text))`) would be sent to the
/// rebuild and leave the rows NULL where the engine fills them: the rebuild is
/// refused by name, by the plan against the database, and nothing is written.
/// A `NOT NULL` column leaves the rows what the engine gives them either way.
#[test]
fn a_default_the_engine_adds_in_place_is_never_written_as_null_by_the_rebuild() {
    let both = "  a: {type: integer}\n  b: {type: text}\n";
    let column = |default: &str, nullable: bool| {
        let null = if nullable { "" } else { ", nullable: false" };
        format!("{both}  c: {{type: text{null}, default: \"{default}\"}}\n")
    };
    // A separator: in place, with the number.
    let p = a_and_b("sep-null", "");
    exec_sqlite(&p.db, "INSERT INTO t VALUES (2, 3, 'y')");
    committed(&p);
    declare(&p, &[("t", &column("1_000", true), "")], &[]);
    p.pbps(&["plan"]);
    let (plan, said) = planned(&p, "sep.plan.json", &[]);
    assert!(!said.contains("rebuild"), "{said}");
    applies_and_settles(&p, &plan, "");
    assert_eq!(names(&p.db, "SELECT quote(c) FROM t"), ["'1000'", "'1000'"]);
    // A gap of the text: refused by name, nullable or `NOT NULL`, nothing
    // written. A `NOT NULL` column left to its default is no safer: the engine's
    // own add stores a text column's default as written (`'1.00'`), the copy as
    // the engine evaluates it (`'1.0'`), measured (DEC-3544.7).
    for default in [
        "(CAST(1 AS text))",
        "(- -1)",
        "(1 IS NULL)",
        "(+ +1.00)",
        "(CAST(1.00 AS TEXT))",
    ] {
        let tag = format!(
            "gap-{}",
            default
                .chars()
                .filter(|c| c.is_ascii_alphanumeric())
                .collect::<String>()
        );
        for nullable in [true, false] {
            let p = a_and_b(&format!("{tag}-{nullable}"), "");
            exec_sqlite(&p.db, "INSERT INTO t VALUES (2, 3, 'y')");
            committed(&p);
            declare(&p, &[("t", &column(default, nullable), "")], &[]);
            p.pbps(&["plan"]);
            refused_against_the_database(
                &p,
                "the engine adds `main.t`.`c` in place with the default",
            );
            assert_eq!(
                names(&p.db, "SELECT CAST(count(*) AS text) FROM t"),
                ["2"],
                "{default}"
            );
            assert_eq!(
                names(
                    &p.db,
                    "SELECT CAST(count(*) AS text) FROM pragma_table_info('t')"
                ),
                ["3"],
                "{default}: nothing was written"
            );
        }
    }
    // Negative: a default the engine does not add is still the rebuild's, NULL
    // in the rows that exist.
    let p = a_and_b("gap-none", "");
    exec_sqlite(&p.db, "INSERT INTO t VALUES (2, 3, 'y')");
    committed(&p);
    declare(&p, &[("t", &column("CURRENT_TIMESTAMP", true), "")], &[]);
    p.pbps(&["plan"]);
    let (plan, _) = planned(&p, "none.plan.json", &[]);
    applies_and_settles(&p, &plan, RENAME_ALLOW);
    assert_eq!(
        names(&p.db, "SELECT coalesce(c, 'NULL') FROM t"),
        ["NULL", "NULL"]
    );
    // And `NOT NULL`: still the rebuild's, each row taking the default.
    let p = a_and_b("gap-none-nn", "");
    exec_sqlite(&p.db, "INSERT INTO t VALUES (2, 3, 'y')");
    committed(&p);
    declare(&p, &[("t", &column("CURRENT_TIMESTAMP", false), "")], &[]);
    p.pbps(&["plan"]);
    let (plan, _) = planned(&p, "nn.plan.json", &[]);
    applies_and_settles(&p, &plan, RENAME_ALLOW);
    let rows = names(&p.db, "SELECT c FROM t");
    assert!(rows.iter().all(|v| v.len() == 19), "{rows:?}");
}

/// The plan's line for an added column the rebuild writes says what the plan
/// does to the rows that exist, as the emitter decides it, and nothing of rows
/// written later (DEC-3544.8). Each shape through the tool: a nullable
/// non-constant default holds NULL; a `NOT NULL` one takes the default; `NOT
/// NULL` with the default `NULL` or none is filled by nothing, which the line
/// says (on an empty table, where the plan is made at all); the new rowid alias
/// takes no sentence about its default, whose value the engine never uses; the
/// offline plan prints no such line, as it plans no rebuild.
#[test]
fn the_line_of_a_column_the_rebuild_writes_says_what_the_copy_does_and_no_more() {
    let both = "  a: {type: integer}\n  b: {type: text}\n";
    let line = |said: &str| {
        said.lines()
            .filter(|l| l.contains("add column") && l.contains("done by the rebuild"))
            .collect::<Vec<_>>()
            .join("|")
    };
    for (tag, column, words) in [
        (
            "nullable",
            "  c: {type: text, default: CURRENT_TIMESTAMP}\n",
            "(done by the rebuild above; the rows that exist hold NULL in it)",
        ),
        (
            "required",
            "  c: {type: text, nullable: false, default: CURRENT_TIMESTAMP}\n",
            "(done by the rebuild above; the rows that exist take the default)",
        ),
        (
            "default-null",
            "  c: {type: text, nullable: false, default: \"NULL\"}\n",
            "nothing gives the rows that exist a value, and the copy fails on a table that has a row",
        ),
        (
            "none",
            "  c: {type: text, nullable: false}\n",
            "nothing gives the rows that exist a value, and the copy fails on a table that has a row",
        ),
    ] {
        // On an empty table, where the plan is made.
        let p = built_from(&format!("note-{tag}"), &[("t", both, "")]);
        committed(&p);
        declare(&p, &[("t", &format!("{both}{column}"), "")], &[]);
        let off = p.pbps(&["plan"]);
        let said = format!("{}{}", stdout(&off), stderr(&off));
        assert!(line(&said).is_empty(), "{tag}: {said}");
        let (_, said) = planned(&p, "note.plan.json", &[]);
        assert!(line(&said).contains(words), "{tag}: {said}");
        assert!(!said.contains("written later"), "{tag}: {said}");
    }
    // Rows: the two a copy cannot fill are refused by the plan against the
    // database and print no line; the others are planned with theirs.
    for tag in ["default-null", "none"] {
        let column = if tag == "none" {
            "  c: {type: text, nullable: false}\n"
        } else {
            "  c: {type: text, nullable: false, default: \"NULL\"}\n"
        };
        let p = a_and_b(&format!("note-rows-{tag}"), "");
        declare(&p, &[("t", &format!("{both}{column}"), "")], &[]);
        p.pbps(&["plan"]);
        refused_against_the_database(&p, "the rehearsal scratch rejected statement");
    }
    // The new rowid alias, `NOT NULL DEFAULT (40+2)`: the rebuild refuses a
    // table that has rows (the engine numbers them, never 42), and on an empty
    // one the line says nothing of the default.
    let key = |p: &SqliteProject| {
        p.write_schema(
            "main.t.yml",
            "table: main.t\ncolumns:\n  id: {type: integer, nullable: false}\n  a: {type: integer}\n  b: {type: text}\n  k: {type: integer, nullable: false, default: \"(40+2)\"}\nprimary_key: [k]\n",
        );
    };
    let p = a_and_b("note-key-rows", "");
    key(&p);
    p.pbps(&["plan"]);
    refused_against_the_database(&p, "the rows have no value for it");
    let p = built_from("note-key-empty", &[("t", both, "")]);
    committed(&p);
    key(&p);
    p.pbps(&["plan"]);
    let (_, said) = planned(&p, "key.plan.json", &[]);
    let added = said
        .lines()
        .find(|l| l.contains("+ add column k"))
        .expect("the line");
    assert!(
        !added.contains("take the default") && !added.contains("hold NULL"),
        "{said}"
    );
}

/// Records the identities of what was declared since. A plan that needs a
/// rebuild is refused offline after it has written them, so nothing is asked of
/// the answer.
fn identities(p: &SqliteProject) {
    p.pbps(&["plan"]);
}

/// The block check looks at a child that is itself rebuilt. A child that the plan
/// creates, or drops, beside the rebuild of its parent's key is no block of its
/// own: the create runs after the rebuild that makes the key, the drop before the
/// one that drops it, and the order check has nothing to find (DEC-2950.43).
#[test]
fn a_child_created_or_dropped_beside_its_parents_key_rebuild_is_planned_and_applied() {
    let k = "  k: {type: text}\n";
    let rule = "unique:\n  u_k: [k]\n";
    let key = "foreign_keys:\n  to_parent:\n    columns: [k]\n    references: main.p(k)\n";
    // (a) the parent gains its rule, and a new child holds a key onto it.
    let p = SqliteProject::new("created-child");
    declare(&p, &[("p", k, "")], &[]);
    identities(&p);
    let boot = p.pbps(&["bootstrap", "--db", p.db_str(), "--create"]);
    assert_eq!(code(&boot), 0, "{}", stderr(&boot));
    exec_sqlite(&p.db, "INSERT INTO p VALUES (1, 'x')");
    committed(&p);
    declare(&p, &[("p", k, rule), ("kid", k, key)], &[]);
    let (rc, said, wrote) = plan_db(&p, "created.plan.json");
    assert_eq!(rc, 0, "{said}");
    assert!(wrote && said.contains("rebuild table main.p"), "{said}");
    applies_and_settles(
        &p,
        &p.dir.join("created.plan.json"),
        "constraint,table-rebuild",
    );
    let (done, _) = outcome(&p.db, "INSERT INTO kid VALUES (1, 'nobody')", "SELECT 'x'");
    assert!(!done, "the key of the child that was created is enforced");
    let (done, _) = outcome(&p.db, "INSERT INTO kid VALUES (1, 'x')", "SELECT 'x'");
    assert!(done, "a row that names the parent is taken");

    // (b) the child goes, and the parent's rebuild drops the key it named.
    let p = SqliteProject::new("dropped-child");
    declare(&p, &[("p", k, rule), ("kid", k, key)], &[]);
    identities(&p);
    let boot = p.pbps(&["bootstrap", "--db", p.db_str(), "--create"]);
    assert_eq!(code(&boot), 0, "{}", stderr(&boot));
    exec_sqlite(
        &p.db,
        "INSERT INTO p VALUES (1, 'x'); INSERT INTO kid VALUES (1, 'x')",
    );
    committed(&p);
    p.remove_schema("main.kid.yml");
    let out = p.pbps(&["drop-table", "main.kid", "--reason", "gone"]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    declare(&p, &[("p", k, "")], &[]);
    let (rc, said, wrote) = plan_db(&p, "gone.plan.json");
    assert_eq!(rc, 0, "{said}");
    assert!(wrote && said.contains("rebuild table main.p"), "{said}");
    applies_and_settles(
        &p,
        &p.dir.join("gone.plan.json"),
        "destructive,constraint,table-rebuild",
    );
    assert_eq!(names(&p.db, "SELECT CAST(count(*) AS text) FROM p"), ["1"]);
    let (done, _) = outcome(&p.db, "INSERT INTO p VALUES (2, 'x')", "SELECT 'x'");
    assert!(done, "the rule is gone with the key that named it");
}

/// A foreign key whose parent holds another key over the same columns before and
/// after the parent's rebuild needs no block order: the key it names is there
/// whichever block runs first (DEC-2950.43). The parent's primary key is made
/// beside a unique rule over the column, and an older child gains the key.
#[test]
fn a_key_onto_columns_another_key_holds_on_both_sides_is_planned_and_applied() {
    let table = |name: &str, rest: &str| {
        format!(
            "table: main.{name}\ncolumns:\n  id: {{type: integer, nullable: false}}\n  \
             k: {{type: text, nullable: false}}\n{rest}"
        )
    };
    let p = SqliteProject::new("key-held-twice");
    p.write_schema("main.a_child.yml", &table("a_child", "primary_key: [id]\n"));
    p.write_schema(
        "main.b_parent.yml",
        &table("b_parent", "primary_key: [id]\nunique:\n  u_k: [k]\n"),
    );
    identities(&p);
    let boot = p.pbps(&["bootstrap", "--db", p.db_str(), "--create"]);
    assert_eq!(code(&boot), 0, "{}", stderr(&boot));
    exec_sqlite(
        &p.db,
        "INSERT INTO b_parent VALUES (1, 'x'); INSERT INTO a_child VALUES (1, 'x')",
    );
    committed(&p);
    p.write_schema(
        "main.a_child.yml",
        &table(
            "a_child",
            "primary_key: [id]\nforeign_keys:\n  to_parent:\n    columns: [k]\n    \
             references: main.b_parent(k)\n",
        ),
    );
    p.write_schema(
        "main.b_parent.yml",
        &table("b_parent", "primary_key: [k]\nunique:\n  u_k: [k]\n"),
    );
    let (rc, said, wrote) = plan_db(&p, "twice.plan.json");
    assert_eq!(rc, 0, "{said}");
    assert!(wrote, "{said}");
    applies_and_settles(
        &p,
        &p.dir.join("twice.plan.json"),
        "destructive,constraint,table-rebuild",
    );
    let (done, _) = outcome(
        &p.db,
        "INSERT INTO a_child VALUES (2, 'nobody')",
        "SELECT 'x'",
    );
    assert!(!done, "the key the older table gained is enforced");
    let (done, _) = outcome(&p.db, "INSERT INTO a_child VALUES (2, 'x')", "SELECT 'x'");
    assert!(done, "a row that names the parent is taken");
}

/// `main.t(a, b, c)` declared as text: `a` as `a`, `c` (or `name`) as the given
/// spec and `rest` after the columns. A `None` leaves the column out.
fn replaced_text(a: &str, c: Option<(&str, &str)>, rest: &str) -> String {
    let c = c.map_or(String::new(), |(name, spec)| format!("  {name}: {spec}\n"));
    format!("table: main.t\ncolumns:\n  a: {{type: {a}}}\n  b: {B_TEXT}\n{c}{rest}")
}

/// The one plan and the two plans for a column `c` replaced under its own name.
/// `without` is the declarations with `c` gone, `with` those with the new one
/// and whatever needs the rebuild. One plan makes `with` from `start`; the two
/// plans drop the column, and then make `with`, which adds it first and
/// rebuilds (DEC-3544.1), so the table's text is what the rebuild writes in
/// both. Returns what they leave, equal.
fn replaced_one_against_two(
    tag: &str,
    start: &str,
    without: &str,
    with: &str,
    others: &[(&str, &str)],
) -> Vec<Vec<String>> {
    let more = ["SELECT rowid || ':' || quote(c) FROM t ORDER BY rowid"];
    let p = SqliteProject::new(&format!("{tag}-one"));
    p.write_schema("main.t.yml", start);
    let one = deployed(p, ROWS, others);
    one.write_schema("main.t.yml", without);
    dropped(&one, "main.t.c");
    // Records that the column has left, so that the one declared next is new.
    one.pbps(&["plan"]);
    one.write_schema("main.t.yml", with);
    one_plan(&one, "one.plan.json", REBUILD);
    let p = SqliteProject::new(&format!("{tag}-two"));
    p.write_schema("main.t.yml", start);
    let two = deployed(p, ROWS, others);
    two.write_schema("main.t.yml", without);
    dropped(&two, "main.t.c");
    one_plan(&two, "first.plan.json", "destructive");
    two.write_schema("main.t.yml", with);
    one_plan(&two, "second.plan.json", REBUILD);
    let made = after_a_drop(&one, &more);
    assert_eq!(made, after_a_drop(&two, &more), "{tag}");
    assert_eq!(made[4], ["ok"], "{tag}");
    assert_eq!(made[3], ["0"], "{tag}");
    made
}

/// A column dropped and declared again under its name is the two plans' drop
/// and add in one: the engine's own statements ahead of the rebuild, which
/// copies the new column from the table that stands. The old values are gone,
/// as in two plans: the column holds NULL, or its default (DEC-3544.3).
#[test]
fn one_plan_replaces_a_column_beside_a_rebuild_as_the_two_plans_do() {
    let c = |name: &'static str, spec: &'static str| Some((name, spec));
    let start = replaced_text("integer", c("c", C_TEXT), "");
    let cases = [
        // (tag, new c, rest, expected c column)
        (
            "type",
            c("c", "{type: integer}"),
            "",
            vec!["7:NULL", "40:NULL"],
        ),
        (
            "default",
            c("c", "{type: text, default: \"'z'\"}"),
            "",
            vec!["7:'z'", "40:'z'"],
        ),
        (
            "other-unique",
            c("c", C_TEXT),
            UNIQUE_B,
            vec!["7:NULL", "40:NULL"],
        ),
        (
            "own-unique",
            c("c", C_TEXT),
            UNIQUE_C,
            vec!["7:NULL", "40:NULL"],
        ),
        ("case", c("C", C_TEXT), "", vec!["7:NULL", "40:NULL"]),
    ];
    for (tag, new, rest, values) in cases {
        let a = "text";
        let made = replaced_one_against_two(
            &format!("rp-{tag}"),
            &start,
            &replaced_text("integer", None, ""),
            &replaced_text(a, new, rest),
            &[],
        );
        assert_eq!(made[2][..2], ["a", "b"], "{tag}");
        assert_eq!(made[2].len(), 3, "{tag}");
        assert_eq!(made[6], values, "{tag}");
    }
}

/// What `plan --db` says of the declarations, whatever its exit.
fn plan_said(p: &SqliteProject) -> (i32, String) {
    p.pbps(&["plan"]);
    let out = p.pbps(&["plan", "--db", p.db_str()]);
    (code(&out), format!("{}{}", stdout(&out), stderr(&out)))
}

/// What no order of the engine's statements makes in one plan is refused by
/// name, and says the plans to make; each of those plans runs (DEC-3544.3).
#[test]
fn a_replaced_column_no_order_can_make_is_refused_by_name_and_two_plans_make_it() {
    let c = Some(("c", C_TEXT));
    // The rebuild takes away the unique constraint that holds the old column,
    // so the old column is dropped after it, and the new one cannot be added
    // before.
    let start = replaced_text("integer", c, UNIQUE_C);
    let p = SqliteProject::new("rp-late");
    p.write_schema("main.t.yml", &start);
    let p = deployed(p, ROWS, &[]);
    p.write_schema("main.t.yml", &replaced_text("integer", None, ""));
    dropped(&p, "main.t.c");
    p.pbps(&["plan"]);
    p.write_schema("main.t.yml", &replaced_text("integer", c, ""));
    p.pbps(&["plan"]);
    committed(&p);
    refused_against_the_database(&p, "the column `c` is dropped and added in one plan");
    refused_against_the_database(&p, "the drop waits for the rebuild");
    // The two plans: the column and its constraint go, then the column is added.
    p.write_schema("main.t.yml", &replaced_text("integer", None, ""));
    dropped(&p, "main.t.c");
    one_plan(&p, "first.plan.json", REBUILD);
    p.write_schema("main.t.yml", &replaced_text("integer", c, ""));
    one_plan(&p, "second.plan.json", "");
    assert_eq!(
        names(&p.db, "SELECT name FROM pragma_table_xinfo('t')"),
        ["a", "b", "c"]
    );

    // The rebuild itself would write a column only it could add: the emitter
    // says that fact, as for any such column (DEC-3544.3).
    let p = SqliteProject::new("rp-written");
    p.write_schema("main.t.yml", &replaced_text("integer", c, ""));
    let p = deployed(p, ROWS, &[]);
    p.write_schema("main.t.yml", &replaced_text("text", None, ""));
    dropped(&p, "main.t.c");
    p.pbps(&["plan"]);
    p.write_schema(
        "main.t.yml",
        &replaced_text(
            "text",
            Some(("c", "{type: text, default: CURRENT_TIMESTAMP}")),
            "",
        ),
    );
    p.pbps(&["plan"]);
    refused_against_the_database(&p, "the rebuild itself would write the new column");
}

/// A table's only column replaced under another name is two statements in one
/// plan, alone or beside a rebuild; under its own name the new one cannot be
/// added before the old one goes, nor the old one dropped while none other
/// stands, so the plan is refused by name (DEC-3544.3).
#[test]
fn a_tables_only_column_is_replaced_under_another_name_and_not_its_own() {
    let one = |name: &str, rest: &str| {
        format!("table: main.t\ncolumns:\n  {name}: {{type: text}}\n{rest}")
    };
    for (tag, rest, allow) in [
        ("alone", "", "destructive"),
        ("rebuilt", "unique:\n  uq: [x]\n", REBUILD),
    ] {
        let p = SqliteProject::new(&format!("rp-only-{tag}"));
        p.write_schema("main.t.yml", &one("a", ""));
        let p = deployed(p, "INSERT INTO t(rowid, a) VALUES (7, 'x'), (40, 'y')", &[]);
        p.write_schema("main.t.yml", &one("x", rest));
        dropped(&p, "main.t.a");
        p.pbps(&["plan"]);
        let (plan, said) = {
            p.write_schema("main.t.yml", &one("x", rest));
            planned(&p, "only.plan.json", &[])
        };
        applies_and_settles(&p, &plan, allow);
        assert_eq!(
            names(&p.db, "SELECT name FROM pragma_table_xinfo('t')"),
            ["x"],
            "{said}"
        );
        assert_eq!(
            names(
                &p.db,
                "SELECT rowid || ':' || quote(x) FROM t ORDER BY rowid"
            ),
            ["7:NULL", "40:NULL"],
            "{tag}"
        );
    }
    // The same name, beside a rebuild: both columns go and come back, the last
    // one waiting for the first's add (DEC-3544.3).
    let both = |a: &str, b: &str, rest: &str| format!("table: main.t\ncolumns:\n{a}{b}{rest}");
    let p = SqliteProject::new("rp-both-same");
    p.write_schema(
        "main.t.yml",
        &both("  a: {type: text}\n", "  b: {type: text}\n", ""),
    );
    let p = deployed(p, "INSERT INTO t(rowid, a, b) VALUES (7, 'x', 'y')", &[]);
    p.write_schema(
        "main.t.yml",
        &both("  b: {type: text}\n", "  z: {type: text}\n", ""),
    );
    dropped(&p, "main.t.a");
    p.pbps(&["plan"]);
    p.write_schema("main.t.yml", &both("  z: {type: text}\n", "", ""));
    dropped(&p, "main.t.b");
    p.pbps(&["plan"]);
    p.write_schema(
        "main.t.yml",
        &both("  a: {type: integer}\n", "  b: {type: text}\n", UNIQUE_B),
    );
    dropped(&p, "main.t.z");
    one_plan(&p, "both.plan.json", REBUILD);
    assert_eq!(
        names(&p.db, "SELECT rowid || ':' || quote(a) || quote(b) FROM t"),
        ["7:NULLNULL"]
    );
    // A table's only column, replaced beside a rebuild with no other column
    // added: nothing can stand while it goes.
    let p = SqliteProject::new("rp-sole-same");
    p.write_schema("main.t.yml", &both("  a: {type: text}\n", "", ""));
    let p = deployed(p, "INSERT INTO t(rowid, a) VALUES (7, 'x')", &[]);
    p.write_schema("main.t.yml", &both("  z: {type: text}\n", "", ""));
    dropped(&p, "main.t.a");
    p.pbps(&["plan"]);
    p.write_schema(
        "main.t.yml",
        &both("  a: {type: integer}\n", "", "unique:\n  uq: [a]\n"),
    );
    dropped(&p, "main.t.z");
    p.pbps(&["plan"]);
    committed(&p);
    refused_against_the_database(&p, "replaces every one of its columns");
}

/// Every column replaced under its own name, and one column added that is new:
/// `(a)` made `(a, d)` with a new `a`, which runs as `ADD d; DROP a; ADD a`.
/// Two plans make it too: the add, then the replacement. It leaves what they
/// leave (DEC-3544.3).
#[test]
fn a_sole_column_replaced_beside_a_new_one_is_made_as_two_plans_make_it() {
    let table = |a: &str, d: &str, rest: &str| format!("table: main.t\ncolumns:\n{a}{d}{rest}");
    let a_text = "  a: {type: text}\n";
    let a_int = "  a: {type: integer}\n";
    let d = "  d: {type: text}\n";
    let end = table(a_int, d, "unique:\n  uq: [d]\n");
    let read = |p: &SqliteProject| {
        [
            "SELECT sql FROM sqlite_schema WHERE name = 't'",
            "SELECT rowid || ':' || quote(a) || quote(d) FROM t ORDER BY rowid",
            "SELECT name FROM pragma_table_xinfo('t')",
            "SELECT count(*) || '' FROM pragma_foreign_key_check",
            "SELECT integrity_check FROM pragma_integrity_check",
        ]
        .map(|sql| names(&p.db, sql))
    };
    let rows = "INSERT INTO t(rowid, a) VALUES (7, 'x'), (40, 'y')";
    let make = |tag: &str| {
        let p = SqliteProject::new(tag);
        p.write_schema("main.t.yml", &table(a_text, "", ""));
        deployed(p, rows, &[])
    };
    let one = make("sole-one");
    one.write_schema("main.t.yml", &table("  z: {type: text}\n", "", ""));
    dropped(&one, "main.t.a");
    one.pbps(&["plan"]);
    one.write_schema("main.t.yml", &end);
    dropped(&one, "main.t.z");
    one_plan(&one, "one.plan.json", REBUILD);
    let two = make("sole-two");
    two.write_schema("main.t.yml", &table(a_text, d, ""));
    one_plan(&two, "add.plan.json", "");
    two.write_schema("main.t.yml", &table("  z: {type: text}\n", d, ""));
    dropped(&two, "main.t.a");
    two.pbps(&["plan"]);
    two.write_schema("main.t.yml", &end);
    dropped(&two, "main.t.z");
    one_plan(&two, "replace.plan.json", REBUILD);
    // The rebuild writes the declared order, `a` then `d`; the two plans leave
    // the column the second added after the one that stood, and the rebuild keeps
    // the database's order. Everything else is the same.
    let (made, other) = (read(&one), read(&two));
    assert_eq!(made[1..2], other[1..2]);
    assert_eq!(made[3..], other[3..]);
    assert_eq!(made[1], ["7:NULLNULL", "40:NULLNULL"]);
    assert_eq!(made[2], ["a", "d"]);
    assert_eq!(other[2], ["d", "a"]);
    assert_eq!(made[4], ["ok"]);
}

/// A view that reads a replaced column is declared before and after, so it is
/// taken down around the block and made again over the new column, as it is
/// where the column is replaced alone; the first of two plans, which leaves it
/// reading a column that is gone, is refused. A view that spells the column in
/// double quotes reads the same after one plan as after two (#3540; pinned as
/// equal, not as right) (DEC-3544.3).
#[test]
fn a_view_over_a_replaced_column_is_made_again_over_the_new_one() {
    for (tag, view) in [
        ("plain", "SELECT a, c FROM main.t"),
        ("quoted", "SELECT a, \"c\" AS x FROM main.t"),
    ] {
        let yaml = format!("view: main.vc\ndefinition: |-\n  {view}\n");
        let start = replaced_text("integer", Some(("c", C_TEXT)), "");
        let build = |route: &str| {
            let p = SqliteProject::new(&format!("rp-view-{tag}-{route}"));
            p.write_schema("main.t.yml", &start);
            let p = deployed(p, ROWS, &[("main.vc.yml", &yaml)]);
            p.write_schema("main.t.yml", &replaced_text("integer", None, ""));
            dropped(&p, "main.t.c");
            p
        };
        let (one, two) = (build("one"), build("two"));
        // The first of two plans, with the view still declared, is refused where
        // the view names the column, and spelled in double quotes as well: the
        // engine reads it as a string once the column is gone (DEC-3187.1).
        let (refusal, said) = plan_said(&one);
        assert_ne!(refusal, 0, "{tag}: {said}");
        assert!(
            said.contains("the view `vc` cannot be selected from"),
            "{tag}: {said}"
        );
        one.write_schema(
            "main.t.yml",
            &replaced_text("text", Some(("c", C_TEXT)), ""),
        );
        one_plan(&one, "one.plan.json", REBUILD);
        // Two plans, the view going first and coming back after the column.
        two.remove_schema("main.vc.yml");
        one_plan(&two, "first.plan.json", "destructive");
        two.write_schema("main.vc.yml", &yaml);
        two.write_schema(
            "main.t.yml",
            &replaced_text("text", Some(("c", C_TEXT)), ""),
        );
        one_plan(&two, "second.plan.json", REBUILD);
        let more = ["SELECT quote(a) || quote(c) FROM t ORDER BY rowid"];
        let views =
            |p: &SqliteProject| names(&p.db, "SELECT sql FROM sqlite_schema WHERE name = 'vc'");
        assert_eq!(views(&one), views(&two), "{tag}");
        assert_eq!(
            after_a_drop(&one, &more)[6],
            after_a_drop(&two, &more)[6],
            "{tag}"
        );
    }
}

/// Where the plan drops every column, the one that waits for the adds is a
/// column it does not add again: `(a, b)` made `(b, d)` with a new `b` and a
/// unique over it is `DROP b; ADD b; ADD d; DROP a`, and leaves what two plans
/// leave (DEC-3544.3).
#[test]
fn every_column_dropped_with_one_replaced_waits_on_a_column_that_is_not() {
    let both = |a: &str, b: &str, rest: &str| format!("table: main.t\ncolumns:\n{a}{b}{rest}");
    let rows = "INSERT INTO t(rowid, a, b) VALUES (7, 'x', 'p'), (40, 'y', 'q')";
    let end = both(
        "  b: {type: integer}\n",
        "  d: {type: text}\n",
        "unique:\n  uq: [b]\n",
    );
    let start = both("  a: {type: text}\n", "  b: {type: text}\n", "");
    let kept_a = both("  a: {type: text}\n", "", "");
    let build = |tag: &str| {
        let p = SqliteProject::new(tag);
        p.write_schema("main.t.yml", &start);
        let p = deployed(p, rows, &[]);
        p.write_schema("main.t.yml", &kept_a);
        dropped(&p, "main.t.b");
        p
    };
    let read = |p: &SqliteProject| {
        [
            "SELECT sql FROM sqlite_schema WHERE name = 't'",
            "SELECT rowid || ':' || quote(b) || quote(d) FROM t ORDER BY rowid",
            "SELECT name FROM pragma_table_xinfo('t')",
            "SELECT count(*) || '' FROM pragma_foreign_key_check",
            "SELECT integrity_check FROM pragma_integrity_check",
        ]
        .map(|sql| names(&p.db, sql))
    };
    let one = build("every-one");
    one.pbps(&["plan"]);
    one.write_schema("main.t.yml", &end);
    dropped(&one, "main.t.a");
    one_plan(&one, "one.plan.json", REBUILD);
    let two = build("every-two");
    one_plan(&two, "first.plan.json", "destructive");
    two.write_schema("main.t.yml", &end);
    dropped(&two, "main.t.a");
    one_plan(&two, "second.plan.json", REBUILD);
    let made = read(&one);
    assert_eq!(made, read(&two));
    assert_eq!(made[1], ["7:NULLNULL", "40:NULLNULL"]);
    assert_eq!(made[2], ["b", "d"]);
    assert_eq!(made[4], ["ok"]);
}

const CHECK_ON_C: &str = "checks:\n  ck: {expression: \"c > 0\"}\n";

/// A check that READS the replaced column is read by the plan's own check of
/// what a drop leaves standing (DEC-3272.1), before any emitter: it refuses the
/// one plan and the first of two plans alike, in the same words. The emitter's
/// route for a held column is therefore only reached where the plan drops the
/// check too (DEC-3544.3). One that only spells the name (a call, as in
/// `length(b)`) is no hold: the engine says which columns a text reads
/// (DEC-3536.2), and the plan goes through (`a_name_the_engine_does_not_read..`).
#[test]
fn a_check_that_reads_the_replaced_column_refuses_one_plan_and_two_alike() {
    let words = "is dropped while the check holds it";
    let (tag, name) = ("read", "c");
    let rows = "INSERT INTO t(rowid, a, b, c) VALUES (7, 1, 'x', 1), (40, 2, 'y', 2)";
    let col = Some((name, C_TEXT));
    let p = SqliteProject::new(&format!("rp-spell-{tag}"));
    p.write_schema("main.t.yml", &replaced_text("integer", col, CHECK_ON_C));
    let p = deployed(p, rows, &[]);
    // The first of two plans: the column goes, the check stays.
    p.write_schema("main.t.yml", &replaced_text("integer", None, CHECK_ON_C));
    dropped(&p, &format!("main.t.{name}"));
    p.pbps(&["plan"]);
    committed(&p);
    refused_against_the_database(&p, words);
    // One plan: the column is declared again. The plan of those declarations is
    // refused offline (the committed ones have the check over no column `c`,
    // DEC-3540.1) and a refused plan records no identity, so the new column is
    // recorded by a plan of the declarations without the check.
    p.write_schema("main.t.yml", &replaced_text("text", col, ""));
    p.pbps(&["plan"]);
    p.write_schema("main.t.yml", &replaced_text("text", col, CHECK_ON_C));
    committed(&p);
    refused_against_the_database(&p, words);
}

/// The declarations of `main.t(a, b, <dropped>)` with `rest` after the columns.
fn spelled(a: &str, dropped: Option<&str>, rest: &str) -> String {
    let dropped = dropped.map_or(String::new(), |name| format!("  {name}: {C_TEXT}\n"));
    format!("table: main.t\ncolumns:\n  a: {{type: {a}}}\n  b: {B_TEXT}\n{dropped}{rest}")
}

/// A column that a check, an index predicate or an index key only SPELLS (a call
/// named like it, a type, a collation) is not read by it: the engine says which
/// columns a text reads, so the drop is planned and applied, in place and beside
/// a rebuild, and offline for the in-place plan, and the object stands as
/// declared. Negative: where the text reads the column, the plan is refused by
/// name, offline and connected (DEC-3272.1, DEC-3536.2).
#[test]
fn a_column_a_text_only_spells_is_dropped_and_what_reads_the_other_columns_stands() {
    let cases = [
        (
            "fn",
            "length",
            "ck: {expression: \"length(b) <> ''\"}",
            "length(b) <> ''",
            true,
        ),
        (
            "type",
            "c",
            "ck: {expression: \"CAST(b AS c) <> ''\"}",
            "CAST(b AS c) <> ''",
            true,
        ),
        (
            "collation",
            "nocase",
            "ck: {expression: \"b COLLATE nocase <> ''\"}",
            "b COLLATE nocase <> ''",
            true,
        ),
        ("predicate", "c", "", "CAST(b AS c) <> ''", false),
    ];
    for (tag, name, check, text, in_table) in cases {
        let rest = if in_table {
            format!("checks:\n  {check}\n")
        } else {
            format!("indexes:\n  ip: {{columns: [b], where: \"{text}\"}}\n")
        };
        let rows = format!(
            "INSERT INTO t(rowid, a, b, \"{name}\") VALUES (7, 1, 'x', 'p'), (40, 2, 'y', 'q')"
        );
        for (variant, a, allow) in [
            ("place", "integer", "destructive"),
            ("rebuild", "text", REBUILD),
        ] {
            let p = SqliteProject::new(&format!("spells-{tag}-{variant}"));
            p.write_schema("main.t.yml", &spelled("integer", Some(name), &rest));
            let p = deployed(p, &rows, &[]);
            p.write_schema("main.t.yml", &spelled(a, None, &rest));
            dropped(&p, &format!("main.t.{name}"));
            if variant == "place" {
                // Offline the engine's answer is asked too: no database is read.
                let offline = p.pbps(&["plan"]);
                let said = format!("{}{}", stdout(&offline), stderr(&offline));
                assert_eq!(code(&offline), 0, "{tag}: {said}");
                assert!(!said.contains("is dropped while"), "{tag}: {said}");
            }
            one_plan(&p, "spells.plan.json", allow);
            let held = names(
                &p.db,
                "SELECT sql FROM sqlite_schema WHERE name IN ('t', 'ip') ORDER BY name",
            )
            .join("\n");
            assert!(held.contains(text), "{tag}/{variant}: {held}");
            assert_eq!(
                names(&p.db, "SELECT name FROM pragma_table_xinfo('t')"),
                ["a", "b"],
                "{tag}/{variant}"
            );
            assert_eq!(
                names(&p.db, "SELECT b FROM t ORDER BY rowid"),
                ["x", "y"],
                "{tag}/{variant}"
            );
        }
    }
    // Negative: the text reads the column, so it holds it, offline and connected.
    for (tag, rest, words) in [
        (
            "check",
            "checks:\n  ck: {expression: \"c <> b\"}\n",
            "column `c` is dropped while the check holds it",
        ),
        (
            "folded",
            "checks:\n  ck: {expression: \"b <> '' OR (0 AND c > 0)\"}\n",
            "column `c` is dropped while the check holds it",
        ),
        (
            "predicate",
            "indexes:\n  ip: {columns: [b], where: \"CAST(c AS text) > 'a'\"}\n",
            "column `c` is dropped while the index holds it",
        ),
    ] {
        let p = SqliteProject::new(&format!("spells-read-{tag}"));
        p.write_schema("main.t.yml", &spelled("integer", Some("c"), rest));
        let p = deployed(p, ROWS, &[]);
        p.write_schema("main.t.yml", &spelled("integer", None, rest));
        dropped(&p, "main.t.c");
        refused_beside(&p, words);
    }
}

/// A column named like the Boolean literal is bound by a check to the column
/// while it stands and to the literal once it is gone, so the engine accepts
/// the drop and the check means another thing. The engine's rewrite on a rename
/// says it holds the column: the plan is refused by name, offline and connected
/// (DEC-3536.2). Negative: a check that does not name it leaves the drop planned.
#[test]
fn a_column_named_like_a_literal_that_a_check_reads_is_refused_by_name() {
    let table = |extra: &str, rest: &str| {
        format!("table: main.t\ncolumns:\n  a: {{type: integer}}\n  b: {B_TEXT}\n{extra}{rest}")
    };
    let words = "column `true` is dropped while the check holds it";
    for (tag, check) in [("bare", "true > 0"), ("mixed", "True <> b")] {
        let rest = format!("checks:\n  ck: {{expression: \"{check}\"}}\n");
        let p = SqliteProject::new(&format!("literal-{tag}"));
        p.write_schema("main.t.yml", &table("  \"true\": {type: integer}\n", &rest));
        let p = deployed(p, "INSERT INTO t(a, b, \"true\") VALUES (1, 'x', 1)", &[]);
        p.write_schema("main.t.yml", &table("", &rest));
        dropped(&p, "main.t.true");
        refused_beside(&p, words);
    }
    let rest = "checks:\n  ck: {expression: \"a > 0\"}\n";
    let p = SqliteProject::new("literal-unread");
    p.write_schema("main.t.yml", &table("  \"true\": {type: integer}\n", rest));
    let p = deployed(p, "INSERT INTO t(a, b, \"true\") VALUES (1, 'x', 1)", &[]);
    p.write_schema("main.t.yml", &table("", rest));
    dropped(&p, "main.t.true");
    one_plan(&p, "literal.plan.json", "destructive");
}

/// A check the plan drops that reads the replaced column is made by two plans
/// and refused as one: the check goes with the rebuild, which comes after the
/// drop that the add waits for. The drop is written ahead of the add as the
/// first of two plans writes it, and the engine refuses it while the check
/// stands. The one place one plan is stricter than two (DEC-3544.3).
#[test]
fn a_check_the_plan_drops_that_reads_the_replaced_column_is_judged_by_the_engine() {
    let c = Some(("c", C_TEXT));
    let check = "checks:\n  ck: {expression: \"c <> ''\"}\n";
    let p = SqliteProject::new("rp-read-dropped");
    p.write_schema("main.t.yml", &replaced_text("integer", c, check));
    let p = deployed(p, ROWS, &[]);
    p.write_schema("main.t.yml", &replaced_text("integer", None, ""));
    dropped(&p, "main.t.c");
    p.pbps(&["plan"]);
    p.write_schema("main.t.yml", &replaced_text("text", c, ""));
    p.pbps(&["plan"]);
    committed(&p);
    refused_against_the_database(&p, "no such column: c");
    // The two plans: the column and the check go, then the column is added.
    p.write_schema("main.t.yml", &replaced_text("integer", None, ""));
    dropped(&p, "main.t.c");
    one_plan(&p, "first.plan.json", REBUILD);
    p.write_schema("main.t.yml", &replaced_text("text", c, ""));
    one_plan(&p, "second.plan.json", REBUILD);
    assert_eq!(
        names(&p.db, "SELECT name FROM pragma_table_xinfo('t')"),
        ["a", "b", "c"]
    );
}

const RENAME_ALLOW: &str = "rename,destructive,narrowing,constraint,not-null,table-rebuild";

/// The declarations of a table `name` of `id`, `a` (of type `a`) and `b`, an
/// index on `a`, a child table that references it, a view and a trigger of
/// another table that read it, as they read it under `name`.
fn renamed_files(p: &SqliteProject, name: &str, a: &str) {
    p.write_schema(
        &format!("main.{name}.yml"),
        &format!(
            "table: main.{name}\ncolumns:\n  id: {{type: integer, nullable: false}}\n  a: {{type: {a}}}\n  \
             b: {{type: text}}\nprimary_key: [id]\nindexes:\n  ix_a: {{columns: [a]}}\n"
        ),
    );
    p.write_schema(
        "main.k.yml",
        &format!(
            "table: main.k\ncolumns:\n  id: {{type: integer, nullable: false}}\n  r: {{type: integer}}\n\
             primary_key: [id]\nforeign_keys:\n  fk_r:\n    columns: [r]\n    references: main.{name}(id)\n"
        ),
    );
    p.write_schema(
        "main.log.yml",
        "table: main.log\ncolumns:\n  v: {type: text}\n",
    );
    p.write_schema(
        "main.v.yml",
        &format!("view: main.v\ndefinition: |-\n  SELECT a, b FROM main.{name}\n"),
    );
    p.write_schema(
        "main.k_log.yml",
        &format!(
            "trigger: main.k_log\non: main.k\ndefinition: AFTER INSERT ON k BEGIN INSERT INTO log \
             SELECT b FROM {name} WHERE id = NEW.r; END\n"
        ),
    );
}

/// What the database of [`renamed_files`] holds and answers under `name`, with
/// the trigger fired once.
fn renamed_readings(p: &SqliteProject, name: &str) -> Vec<Vec<String>> {
    exec_sqlite(&p.db, "INSERT INTO k VALUES (9, 1)");
    [
        "SELECT sql FROM sqlite_schema WHERE sql IS NOT NULL \
         AND substr(name, 1, 7) <> '__pbps_' ORDER BY name"
            .to_owned(),
        format!(
            "SELECT rowid || ':' || quote(id) || quote(a) || quote(b) FROM {name} ORDER BY rowid"
        ),
        "SELECT count(*) || '' FROM pragma_foreign_key_check".to_owned(),
        "SELECT integrity_check FROM pragma_integrity_check".to_owned(),
        "SELECT a || b FROM v ORDER BY a".to_owned(),
        "SELECT v FROM log".to_owned(),
        "SELECT name FROM sqlite_schema WHERE name IN ('t', 'w') ORDER BY name".to_owned(),
    ]
    .iter()
    .map(|sql| names(&p.db, sql))
    .collect()
}

fn renamed_start(tag: &str) -> SqliteProject {
    let p = SqliteProject::new(tag);
    renamed_files(&p, "t", "integer");
    assert_eq!(code(&p.pbps(&["plan"])), 0);
    let boot = p.pbps(&["bootstrap", "--db", p.db_str(), "--create"]);
    assert_eq!(code(&boot), 0, "{}", stderr(&boot));
    exec_sqlite(
        &p.db,
        "INSERT INTO t(rowid, id, a, b) VALUES (7, 1, 10, 'x'), (40, 2, 20, 'y'); \
         INSERT INTO log VALUES ('seed')",
    );
    committed(&p);
    p
}

/// Moves the table to its new name in the declarations and records the rename.
fn renamed_to_w(p: &SqliteProject, a: &str) {
    p.remove_schema("main.t.yml");
    renamed_files(p, "w", a);
    let out = p.pbps(&["intent", "--rename-table", "main.t", "main.w"]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
}

/// A table renamed beside a retype is made by one plan, and it leaves what the
/// two plans leave: the engine's own rename first, which rewrites the index, the
/// view, the child's key and the trigger, and then the rebuild under the new
/// name (DEC-3544.4).
#[test]
fn one_plan_renames_a_table_beside_a_rebuild_as_the_two_plans_do() {
    let one = renamed_start("rn-one");
    renamed_to_w(&one, "text");
    one_plan(&one, "one.plan.json", RENAME_ALLOW);
    // The rename is ahead of the rebuild: the table is never made under its new
    // name, which would leave the view, the key and the trigger on the old one.
    let text = std::fs::read_to_string(one.dir.join("one.plan.json")).unwrap();
    let (rename, rebuild) = (
        text.find("\"op\": \"rename_table\""),
        text.find("\"op\": \"rebuild_table\""),
    );
    assert!(rename.is_some() && rename < rebuild, "{text}");
    let two = renamed_start("rn-two");
    renamed_to_w(&two, "integer");
    one_plan(&two, "first.plan.json", RENAME_ALLOW);
    renamed_files(&two, "w", "text");
    one_plan(&two, "second.plan.json", RENAME_ALLOW);
    let made = renamed_readings(&one, "w");
    assert_eq!(made, renamed_readings(&two, "w"));
    assert_eq!(made[2], ["0"]);
    assert_eq!(made[3], ["ok"]);
    assert_eq!(made[1].len(), 2);
    assert_eq!(made[6], ["w"]);
}

fn renamed_table_file(p: &SqliteProject, name: &str, columns: &str) {
    p.write_schema(
        &format!("main.{name}.yml"),
        &format!(
            "table: main.{name}\ncolumns:\n  id: {{type: integer, nullable: false}}\n{columns}\
             primary_key: [id]\nindexes:\n  ix_a: {{columns: [a]}}\n"
        ),
    );
}

/// A table renamed beside every change a rebuild can stand beside: a retype, a
/// dropped column, a replaced one and an added one. One plan runs the engine's
/// statements under the name the table has when they run, and leaves what the
/// two plans leave (DEC-3544.4).
#[test]
fn a_renamed_table_takes_the_in_place_drop_add_and_replace_beside_its_rebuild() {
    let start = "  a: {type: integer}\n  b: {type: text}\n  c: {type: text}\n";
    let end = "  a: {type: text}\n  c: {type: integer}\n  e: {type: text}\n";
    let without_c = "  a: {type: integer}\n";
    let build = |tag: &str| {
        let p = SqliteProject::new(tag);
        renamed_table_file(&p, "t", start);
        assert_eq!(code(&p.pbps(&["plan"])), 0);
        let boot = p.pbps(&["bootstrap", "--db", p.db_str(), "--create"]);
        assert_eq!(code(&boot), 0, "{}", stderr(&boot));
        exec_sqlite(
            &p.db,
            "INSERT INTO t(rowid, id, a, b, c) VALUES (7, 1, 10, 'x', 'p'), (40, 2, 20, 'y', 'q')",
        );
        committed(&p);
        p
    };
    let rename = |p: &SqliteProject, columns: &str| {
        p.remove_schema("main.t.yml");
        renamed_table_file(p, "w", columns);
        let out = p.pbps(&["intent", "--rename-table", "main.t", "main.w"]);
        assert_eq!(code(&out), 0, "{}", stderr(&out));
    };
    let more = [
        "SELECT rowid || ':' || quote(id) || quote(a) || quote(c) FROM w ORDER BY rowid",
        "SELECT name FROM pragma_table_xinfo('w')",
        "SELECT sql FROM sqlite_schema WHERE sql IS NOT NULL AND substr(name, 1, 7) <> '__pbps_' \
         ORDER BY name",
        "SELECT integrity_check FROM pragma_integrity_check",
    ];
    let read = |p: &SqliteProject| -> Vec<Vec<String>> {
        more.iter().map(|sql| names(&p.db, sql)).collect()
    };
    // One plan: the rename is recorded, the column leaves, and is declared anew.
    let one = build("rn-all-one");
    one.remove_schema("main.t.yml");
    renamed_table_file(&one, "w", without_c);
    let out = one.pbps(&[
        "intent",
        "--rename-table",
        "main.t",
        "main.w",
        "--drop",
        "main.w.b",
        "gone",
        "--drop",
        "main.w.c",
        "gone",
    ]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    one.pbps(&["plan"]);
    renamed_table_file(&one, "w", end);
    one_plan(&one, "one.plan.json", RENAME_ALLOW);
    // Two plans: the rename, then the rest.
    let two = build("rn-all-two");
    rename(&two, start);
    one_plan(&two, "first.plan.json", RENAME_ALLOW);
    renamed_table_file(&two, "w", without_c);
    let out = two.pbps(&[
        "intent", "--drop", "main.w.b", "gone", "--drop", "main.w.c", "gone",
    ]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    two.pbps(&["plan"]);
    renamed_table_file(&two, "w", end);
    one_plan(&two, "second.plan.json", RENAME_ALLOW);
    let made = read(&one);
    assert_eq!(made, read(&two));
    assert_eq!(made[1], ["id", "a", "c", "e"]);
}

/// A table cannot take a name another table of the declarations holds, or one
/// it frees in the same revision, with or without a rebuild beside it: the
/// rename intent refuses it, as it does for the two plans (DEC-3544.4).
#[test]
fn a_table_renamed_onto_a_name_another_table_leaves_is_refused_beside_a_rebuild_too() {
    for (tag, retyped) in [("plain", "integer"), ("beside-a-retype", "text")] {
        let p = SqliteProject::new(&format!("rn-onto-{tag}"));
        renamed_table_file(&p, "t", "  a: {type: integer}\n  b: {type: text}\n");
        p.write_schema(
            "main.u.yml",
            "table: main.u\ncolumns:\n  id: {type: integer, nullable: false}\n  q: {type: text}\n\
             primary_key: [id]\n",
        );
        assert_eq!(code(&p.pbps(&["plan"])), 0);
        let boot = p.pbps(&["bootstrap", "--db", p.db_str(), "--create"]);
        assert_eq!(code(&boot), 0, "{}", stderr(&boot));
        committed(&p);
        // `t` takes the name `u`, which the old `u` is dropped from.
        p.remove_schema("main.t.yml");
        renamed_table_file(
            &p,
            "u",
            &format!("  a: {{type: {retyped}}}\n  b: {{type: text}}\n"),
        );
        let out = p.pbps(&[
            "intent",
            "--rename-table",
            "main.t",
            "main.u",
            "--drop-table",
            "main.u",
            "gone",
        ]);
        let said = format!("{}{}", stdout(&out), stderr(&out));
        assert_ne!(code(&out), 0, "{tag}: {said}");
        assert!(
            said.contains("rename target main.u already exists in the declarations"),
            "{tag}: {said}"
        );
    }
}

/// The files removed, the files the project starts from, those it holds after
/// the rename alone, and those it ends with.
type RenamedSteps<'a> = (
    &'a [&'a str],
    &'a [(&'a str, String)],
    &'a [(&'a str, String)],
    &'a [(&'a str, String)],
);

/// A project built from `start`, then taken to `end` by one plan and by two (the
/// rename first, `after_rename` being what that plan leaves declared), each on
/// a project of its own. Returns what the one plan leaves, equal to what the
/// two leave: the schema text of every object, the rows with their rowids, and
/// what the engine's own checks find.
fn renamed_one_against_two(
    tag: &str,
    (removed, start, after_rename, end): RenamedSteps,
    intent: &[&str],
    rows: &str,
    queries: &[&str],
) -> Vec<Vec<String>> {
    let build = |route: &str| {
        let p = SqliteProject::new(&format!("{tag}-{route}"));
        for (file, text) in start {
            p.write_schema(file, text);
        }
        assert_eq!(code(&p.pbps(&["plan"])), 0);
        let boot = p.pbps(&["bootstrap", "--db", p.db_str(), "--create"]);
        assert_eq!(code(&boot), 0, "{}", stderr(&boot));
        exec_sqlite(&p.db, rows);
        committed(&p);
        for file in removed {
            p.remove_schema(file);
        }
        p
    };
    let intend = |p: &SqliteProject| {
        // A route with no intent has nothing to record.
        if intent.is_empty() {
            return;
        }
        let mut args = vec!["intent"];
        args.extend_from_slice(intent);
        let out = p.pbps(&args);
        assert_eq!(code(&out), 0, "{}", stderr(&out));
    };
    let two = build("two");
    for (file, text) in after_rename {
        two.write_schema(file, text);
    }
    intend(&two);
    one_plan(&two, "first.plan.json", RENAME_ALLOW);
    for (file, text) in end {
        two.write_schema(file, text);
    }
    one_plan(&two, "second.plan.json", RENAME_ALLOW);
    let one = build("one");
    for (file, text) in end {
        one.write_schema(file, text);
    }
    intend(&one);
    one_plan(&one, "one.plan.json", RENAME_ALLOW);
    let read = |p: &SqliteProject| -> Vec<Vec<String>> {
        [
            "SELECT sql FROM sqlite_schema WHERE sql IS NOT NULL AND substr(name, 1, 7) <> '__pbps_' \
             ORDER BY name",
            "SELECT count(*) || '' FROM pragma_foreign_key_check",
            "SELECT integrity_check FROM pragma_integrity_check",
        ]
        .iter()
        .chain(queries)
        .map(|sql| names(&p.db, sql))
        .collect()
    };
    let made = read(&one);
    // Where a column is added as a nullable one in place and made required by
    // a rebuild, the stored text keeps the line the in-place add wrote; the
    // rebuild writes its own layout (DEC-3544.5). Only the layout differs, so
    // the `nn-` cases compare the text with its whitespace squeezed.
    let squeeze = |rows: Vec<Vec<String>>| -> Vec<Vec<String>> {
        if !tag.starts_with("nn-") {
            return rows;
        }
        rows.into_iter()
            .map(|row| {
                row.iter()
                    .map(|cell| cell.split_whitespace().collect::<Vec<_>>().join(" "))
                    .collect()
            })
            .collect()
    };
    assert_eq!(squeeze(made.clone()), squeeze(read(&two)), "{tag}");
    assert_eq!(made[1], ["0"], "{tag}");
    assert_eq!(made[2], ["ok"], "{tag}");
    made
}

fn yaml_table(name: &str, columns: &str, rest: &str) -> String {
    format!(
        "table: main.{name}\ncolumns:\n  id: {{type: integer, nullable: false}}\n{columns}\
         primary_key: [id]\n{rest}"
    )
}

fn fk_to(table: &str, column: &str, name: &str) -> String {
    format!("foreign_keys:\n  {name}:\n    columns: [{column}]\n    references: main.{table}(id)\n")
}

/// What a plan that renames tables beside a rebuild must leave as two plans do,
/// whatever the foreign keys of the tables say of the names they held: the key
/// of the rebuilt table to itself, the key of a rebuilt child to a renamed
/// parent, and a renamed child to a renamed parent (DEC-3544.4).
const INT_A: &str = "  a: {type: integer}\n";
const TEXT_A: &str = "  a: {type: text}\n";
const PAR: &str = "  par: {type: integer}\n";
const PID: &str = "  pid: {type: integer}\n";

fn own_key(name: &str, a: &str) -> String {
    yaml_table(name, &format!("{a}{PAR}"), &fk_to(name, "par", "fk_self"))
}

fn child_of(name: &str, a: &str, to: &str) -> String {
    yaml_table(name, &format!("{a}{PID}"), &fk_to(to, "pid", "fk_p"))
}

fn parent_x(name: &str, x: &str) -> String {
    yaml_table(name, &format!("  x: {{type: {x}}}\n"), "")
}

#[test]
fn a_renamed_table_that_references_itself_is_rebuilt_as_two_plans_do() {
    let made = renamed_one_against_two(
        "rn-self",
        (
            &["main.t.yml"],
            &[("main.t.yml", own_key("t", INT_A))],
            &[("main.w.yml", own_key("w", INT_A))],
            &[("main.w.yml", own_key("w", TEXT_A))],
        ),
        &["--rename-table", "main.t", "main.w"],
        "INSERT INTO t(rowid, id, a, par) VALUES (7, 1, 10, NULL), (40, 2, 20, 1)",
        &["SELECT rowid || ':' || quote(a) || quote(par) FROM w ORDER BY rowid"],
    );
    assert_eq!(made[3].len(), 2);
}

#[test]
fn a_rebuilt_child_of_a_renamed_parent_is_rebuilt_as_two_plans_do() {
    for (tag, x_end) in [
        ("rn-child-of-renamed", "integer"),
        ("rn-child-of-rebuilt", "text"),
    ] {
        let made = renamed_one_against_two(
            tag,
            (
                &["main.p.yml"],
                &[
                    ("main.p.yml", parent_x("p", "integer")),
                    ("main.c.yml", child_of("c", INT_A, "p")),
                ],
                &[
                    ("main.q.yml", parent_x("q", "integer")),
                    ("main.c.yml", child_of("c", INT_A, "q")),
                ],
                &[
                    ("main.q.yml", parent_x("q", x_end)),
                    ("main.c.yml", child_of("c", TEXT_A, "q")),
                ],
            ),
            &["--rename-table", "main.p", "main.q"],
            "INSERT INTO p(rowid, id, x) VALUES (3, 1, 5); \
             INSERT INTO c(rowid, id, a, pid) VALUES (7, 1, 10, 1)",
            &["SELECT rowid || ':' || quote(a) || quote(pid) FROM c ORDER BY rowid"],
        );
        assert_eq!(made[3].len(), 1, "{tag}");
    }
}

#[test]
fn a_renamed_rebuilt_child_of_a_renamed_parent_is_rebuilt_as_two_plans_do() {
    let made = renamed_one_against_two(
        "rn-child-renamed-too",
        (
            &["main.p.yml", "main.c.yml"],
            &[
                ("main.p.yml", parent_x("p", "integer")),
                ("main.c.yml", child_of("c", INT_A, "p")),
            ],
            &[
                ("main.q.yml", parent_x("q", "integer")),
                ("main.d.yml", child_of("d", INT_A, "q")),
            ],
            &[
                ("main.q.yml", parent_x("q", "integer")),
                ("main.d.yml", child_of("d", TEXT_A, "q")),
            ],
        ),
        &[
            "--rename-table",
            "main.p",
            "main.q",
            "--rename-table",
            "main.c",
            "main.d",
        ],
        "INSERT INTO p(rowid, id, x) VALUES (3, 1, 5); \
         INSERT INTO c(rowid, id, a, pid) VALUES (7, 1, 10, 1)",
        &["SELECT rowid || ':' || quote(a) || quote(pid) FROM d ORDER BY rowid"],
    );
    assert_eq!(made[3].len(), 1);
}

/// Text that spells the table's own old name is not read by the plan: an index
/// predicate that qualifies a column by the old name is carried by the engine's
/// rename and written back, as in two plans; a check that names its own table is
/// refused by the rebuild itself, in the plan that rebuilds it, in one plan and
/// in two alike (DEC-3544.4).
#[test]
fn text_that_spells_the_old_name_of_a_renamed_table_is_as_in_two_plans() {
    let make =
        |name: &str, a: &str, rest: &str| yaml_table(name, &format!("  a: {{type: {a}}}\n"), rest);
    let predicate = |on: &str| format!("indexes:\n  ix: {{columns: [a], where: \"{on}.a > 0\"}}\n");
    let made = renamed_one_against_two(
        "rn-text-index",
        (
            &["main.t.yml"],
            &[("main.t.yml", make("t", "integer", &predicate("t")))],
            &[("main.w.yml", make("w", "integer", &predicate("w")))],
            &[("main.w.yml", make("w", "text", &predicate("w")))],
        ),
        &["--rename-table", "main.t", "main.w"],
        "INSERT INTO t(rowid, id, a) VALUES (7, 1, 10)",
        &["SELECT rowid || ':' || quote(a) FROM w"],
    );
    assert_eq!(made[3], ["1:'10'"]);

    // Negative: the check that names its own table is refused where it is
    // rebuilt, with the words of the rebuild, and the two plans' second one is
    // refused the same.
    let check = |on: &str| format!("checks:\n  ck: {{expression: \"{on}.a > 0\"}}\n");
    let words = "a check that names its own table";
    let p = SqliteProject::new("rn-text-check");
    p.write_schema("main.t.yml", &make("t", "integer", &check("t")));
    assert_eq!(code(&p.pbps(&["plan"])), 0);
    let boot = p.pbps(&["bootstrap", "--db", p.db_str(), "--create"]);
    assert_eq!(code(&boot), 0, "{}", stderr(&boot));
    committed(&p);
    p.remove_schema("main.t.yml");
    p.write_schema("main.w.yml", &make("w", "text", &check("w")));
    let out = p.pbps(&["intent", "--rename-table", "main.t", "main.w"]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    p.pbps(&["plan"]);
    committed(&p);
    refused_against_the_database(&p, words);
    p.write_schema("main.w.yml", &make("w", "integer", &check("w")));
    one_plan(&p, "first.plan.json", RENAME_ALLOW);
    p.write_schema("main.w.yml", &make("w", "text", &check("w")));
    p.pbps(&["plan"]);
    committed(&p);
    refused_against_the_database(&p, words);
}

fn keyed_parent(pk: &str) -> String {
    format!(
        "table: main.p\ncolumns:\n  {pk}: {{type: integer, nullable: false}}\n  x: {{type: integer}}\n\
         primary_key: [{pk}]\n"
    )
}

/// A parent's referenced column renamed beside a rebuilt child is made as the
/// two plans make it: the engine's rename carries the child's key, and the
/// child's rebuild writes the key under the new name. Also where the parent is
/// renamed too (DEC-3544.4).
#[test]
fn a_renamed_parent_column_beside_a_rebuilt_child_is_made_as_two_plans_do() {
    let child = |a: &str, parent: &str, pk: &str| {
        format!(
            "table: main.c\ncolumns:\n  id: {{type: integer, nullable: false}}\n  a: {{type: {a}}}\n  \
             pid: {{type: integer}}\nprimary_key: [id]\nforeign_keys:\n  fk_p:\n    columns: [pid]\n    \
             references: main.{parent}({pk})\n"
        )
    };
    let parent = |name: &str, pk: &str| keyed_parent(pk).replace("main.p", &format!("main.{name}"));
    let rows = "INSERT INTO p(rowid, id, x) VALUES (3, 1, 5); \
                INSERT INTO c(rowid, id, a, pid) VALUES (7, 1, 10, 1)";
    let made = renamed_one_against_two(
        "rn-pcol",
        (
            &[],
            &[
                ("main.p.yml", parent("p", "id")),
                ("main.c.yml", child("integer", "p", "id")),
            ],
            &[
                ("main.p.yml", parent("p", "pk")),
                ("main.c.yml", child("integer", "p", "pk")),
            ],
            &[
                ("main.p.yml", parent("p", "pk")),
                ("main.c.yml", child("text", "p", "pk")),
            ],
        ),
        &["--rename", "main.p.id", "pk"],
        rows,
        &["SELECT rowid || ':' || quote(a) || quote(pid) FROM c"],
    );
    assert_eq!(made[3], ["1:'10'1"]);
    // The parent renamed too.
    let made = renamed_one_against_two(
        "rn-pcol-table",
        (
            &["main.p.yml"],
            &[
                ("main.p.yml", parent("p", "id")),
                ("main.c.yml", child("integer", "p", "id")),
            ],
            &[
                ("main.q.yml", parent("q", "pk")),
                ("main.c.yml", child("integer", "q", "pk")),
            ],
            &[
                ("main.q.yml", parent("q", "pk")),
                ("main.c.yml", child("text", "q", "pk")),
            ],
        ),
        &[
            "--rename-table",
            "main.p",
            "main.q",
            "--rename",
            "main.q.id",
            "pk",
        ],
        rows,
        &["SELECT rowid || ':' || quote(a) || quote(pid) FROM c"],
    );
    assert_eq!(made[3], ["1:'10'1"]);
}

/// The order of the children is read under the names the database holds, the
/// parent's column included: a plan that renames the parent's key column and
/// rebuilds its older child is refused while it is made, with or without the
/// rehearsal, and no plan file is saved for `apply` to refuse (DEC-3544.4).
#[test]
fn the_order_of_children_is_read_under_the_parent_columns_the_database_holds() {
    let t = |b: &str, pk: &str| {
        format!(
            "table: main.t\ncolumns:\n  a: {{type: integer, nullable: false}}\n  b: {{type: {b}}}\n\
             primary_key: [a]\nforeign_keys:\n  t_p:\n    columns: [a]\n    references: main.p({pk})\n    \
             on_delete: cascade\n"
        )
    };
    let y = |pk: &str| Y.1.replace("main.p(id)", &format!("main.p({pk})"));
    let p = SqliteProject::new("rn-order-col");
    p.write_schema("main.p.yml", &keyed_parent("id"));
    p.write_schema("main.t.yml", &t("text", "id"));
    p.write_schema("main.y.yml", &y("id"));
    identities(&p);
    let boot = p.pbps(&["bootstrap", "--db", p.db_str(), "--create"]);
    assert_eq!(code(&boot), 0, "{}", stderr(&boot));
    committed(&p);
    p.write_schema("main.p.yml", &keyed_parent("pk"));
    p.write_schema("main.t.yml", &t("integer", "pk"));
    p.write_schema("main.y.yml", &y("pk"));
    let out = p.pbps(&["intent", "--rename", "main.p.id", "pk"]);
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    p.pbps(&["plan"]);
    for (tag, extra) in [("rehearsed", None), ("no-rehearse", Some("--no-rehearse"))] {
        let file = p.dir.join(format!("{tag}.plan.json"));
        let mut args = vec!["plan", "--db", p.db_str(), "--out", file.to_str().unwrap()];
        args.extend(extra);
        let out = p.pbps(&args);
        let said = format!("{}{}", stdout(&out), stderr(&out));
        assert_ne!(code(&out), 0, "{tag}: {said}");
        for words in ["`y` was made after `t`", "nothing was planned"] {
            assert!(said.contains(words), "{tag}: {words}: {said}");
        }
        assert!(!file.exists(), "{tag}: a refused plan is not saved");
    }
}

const REQUIRED_C: &str = "  c: {type: text, nullable: false}\n";
const NULLABLE_C: &str = "  c: {type: text}\n";

/// A `NOT NULL` column with no default beside what needs the rebuild, on a
/// table with no row, is what the two plans (the column nullable, then
/// required) leave: the rebuild writes it and the copy has nothing to refuse
/// (DEC-3544.5).
#[test]
fn a_required_column_with_no_default_is_added_beside_a_rebuild_as_two_plans_do() {
    let table = |name: &str, a: &str, extra: &str| yaml_table(name, &format!("{a}{extra}"), "");
    let none: &[&str] = &[];
    // Beside a retype.
    renamed_one_against_two(
        "nn-retype",
        (
            none,
            &[("main.t.yml", table("t", INT_A, ""))],
            &[("main.t.yml", table("t", INT_A, NULLABLE_C))],
            &[("main.t.yml", table("t", TEXT_A, REQUIRED_C))],
        ),
        &[],
        "SELECT 1",
        &[],
    );
    // Alone: the added column is itself what asks the rebuild.
    renamed_one_against_two(
        "nn-alone",
        (
            none,
            &[("main.t.yml", table("t", INT_A, ""))],
            &[("main.t.yml", table("t", INT_A, NULLABLE_C))],
            &[("main.t.yml", table("t", INT_A, REQUIRED_C))],
        ),
        &[],
        "SELECT 1",
        &[],
    );
    // Beside an in-place add of another column, and a dropped one.
    renamed_one_against_two(
        "nn-add-drop",
        (
            none,
            &[("main.t.yml", table("t", INT_A, "  e: {type: text}\n"))],
            &[(
                "main.t.yml",
                table("t", INT_A, &format!("{NULLABLE_C}  d: {{type: text}}\n")),
            )],
            &[(
                "main.t.yml",
                table("t", TEXT_A, &format!("{REQUIRED_C}  d: {{type: text}}\n")),
            )],
        ),
        &["--drop", "main.t.e", "gone"],
        "SELECT 1",
        &[],
    );
    // Beside a rename of the table.
    renamed_one_against_two(
        "nn-rename",
        (
            &["main.t.yml"],
            &[("main.t.yml", table("t", INT_A, ""))],
            &[("main.w.yml", table("w", INT_A, NULLABLE_C))],
            &[("main.w.yml", table("w", TEXT_A, REQUIRED_C))],
        ),
        &["--rename-table", "main.t", "main.w"],
        "SELECT 1",
        &[],
    );
}

/// On a table that holds rows the copy refuses, in one plan and in two alike,
/// and nothing is left changed (M5 of #2950, DEC-3544.5).
#[test]
fn a_required_column_with_no_default_is_refused_by_the_copy_when_the_table_has_rows() {
    let table = |a: &str, extra: &str| yaml_table("t", &format!("{a}{extra}"), "");
    let build = |tag: &str| {
        let p = SqliteProject::new(tag);
        p.write_schema("main.t.yml", &table(INT_A, ""));
        assert_eq!(code(&p.pbps(&["plan"])), 0);
        let boot = p.pbps(&["bootstrap", "--db", p.db_str(), "--create"]);
        assert_eq!(code(&boot), 0, "{}", stderr(&boot));
        exec_sqlite(&p.db, "INSERT INTO t(id, a) VALUES (1, 5), (2, 6)");
        committed(&p);
        p
    };
    let held = |p: &SqliteProject| {
        [
            "SELECT group_concat(sql, ';') FROM sqlite_schema ORDER BY name",
            "SELECT id || ':' || a FROM t",
        ]
        .map(|sql| names(&p.db, sql))
    };
    let said_of = |out: &Output| format!("{}{}", stdout(out), stderr(out));

    // One plan, rehearsed: refused when the plan is made; no file.
    let one = build("nn-rows-one");
    one.write_schema("main.t.yml", &table(TEXT_A, REQUIRED_C));
    one.pbps(&["plan"]);
    let before = held(&one);
    let file = one.dir.join("rehearsed.plan.json");
    let out = one.pbps(&[
        "plan",
        "--db",
        one.db_str(),
        "--out",
        file.to_str().unwrap(),
    ]);
    eprintln!(
        "MEASURE one rehearsed: rc={} saved={} {}",
        code(&out),
        file.exists(),
        said_of(&out)
    );
    assert_ne!(code(&out), 0);
    assert!(
        said_of(&out).contains("NOT NULL constraint failed"),
        "{}",
        said_of(&out)
    );
    assert!(!file.exists());
    // Not rehearsed: the plan is written and `apply` refuses it, as it refuses
    // every copy the rows cannot take, and the file is as it was.
    let (plan, said) = planned(&one, "nr.plan.json", &["--no-rehearse"]);
    eprintln!("MEASURE one no-rehearse: {said}");
    let applied = apply_saved(&one, &plan, RENAME_ALLOW);
    eprintln!(
        "MEASURE one apply: rc={} {}",
        code(&applied),
        said_of(&applied)
    );
    assert_ne!(code(&applied), 0);
    assert!(
        said_of(&applied).contains("NOT NULL constraint failed"),
        "{}",
        said_of(&applied)
    );
    assert_eq!(held(&one), before);
    let integrity = names(
        &one.db,
        "SELECT integrity_check FROM pragma_integrity_check",
    );
    assert_eq!(integrity, ["ok"]);

    // Two plans: the first passes (nullable); the second is refused the same.
    let two = build("nn-rows-two");
    two.write_schema("main.t.yml", &table(INT_A, NULLABLE_C));
    one_plan(&two, "first.plan.json", RENAME_ALLOW);
    two.write_schema("main.t.yml", &table(TEXT_A, REQUIRED_C));
    two.pbps(&["plan"]);
    let file = two.dir.join("second.plan.json");
    let out = two.pbps(&[
        "plan",
        "--db",
        two.db_str(),
        "--out",
        file.to_str().unwrap(),
    ]);
    eprintln!(
        "MEASURE two second: rc={} saved={} {}",
        code(&out),
        file.exists(),
        said_of(&out)
    );
    assert_ne!(code(&out), 0);
    assert!(
        said_of(&out).contains("NOT NULL constraint failed"),
        "{}",
        said_of(&out)
    );
}

/// What `ADD COLUMN` cannot take for a reason other than the missing default
/// stays refused by name, with or without `NOT NULL` (DEC-3544.5).
#[test]
fn a_required_column_is_still_refused_where_something_else_asks_the_rebuild() {
    let both = "  a: {type: integer}\n  b: {type: text}\n";
    // A name of the rowid.
    let p = built_from("nn-rowid", &[("t", both, "")]);
    declare(
        &p,
        &[(
            "t",
            &format!("{both}  rowid: {{type: integer, nullable: false}}\n"),
            "",
        )],
        &[],
    );
    assert_eq!(code(&p.pbps(&["plan"])), 0);
    refused_against_the_database(&p, &no_rebuild_for("add", "rowid"));
    // A required column replacing a dropped one under its name: the rebuild
    // would write the name twice, which the emitter refuses by that fact
    // (DEC-3544.3), as for any column only a rebuild adds.
    let p = replaced_column(
        "nn-replaced",
        "columns:\n  k: {type: text}\n  y: {type: text}\n",
        "columns:\n  y: {type: text}\n  z: {type: text}\n",
        "columns:\n  y: {type: text}\n  k: {type: text, nullable: false}\n",
        "k",
    );
    refused_against_the_database(&p, "the rebuild itself would write the new column");
    // Negative: with a constant default the column is added in place, and no
    // rebuild is planned.
    let p = a_and_b("nn-constant", "");
    declare(
        &p,
        &[(
            "t",
            &format!("{both}  c: {{type: text, nullable: false, default: \"'k'\"}}\n"),
            "",
        )],
        &[],
    );
    p.pbps(&["plan"]);
    let (_, said) = planned(&p, "constant.plan.json", &[]);
    assert!(!said.contains("rebuild table"), "{said}");
}

const RESTATED_FILE: &str = "\
CREATE TABLE t (id integer NOT NULL PRIMARY KEY, c integer, d text);
CREATE TABLE o (id integer NOT NULL, x integer);
CREATE TRIGGER tt AFTER INSERT ON t FOR EACH ROW
BEGIN
  INSERT INTO o(id, x) VALUES (new.id, new.c);
END;
INSERT INTO t VALUES (1, 10, 'a'), (2, 20, 'b');
";

/// What `plan --db` says and whether it wrote a plan, for a project whose `t`
/// is retyped beside another change.
fn restated_plan(p: &SqliteProject, name: &str) -> (i32, String, PathBuf) {
    // Once: a second plan of the same project keeps the retype it has.
    let declared = std::fs::read_to_string(p.root.join("schema/main.t.yml")).unwrap();
    if declared.contains("    type: integer\n  d:") {
        edit_schema(
            p,
            "main.t.yml",
            "    type: integer\n  d:",
            "    type: text\n  d:",
        );
    }
    let file = p.dir.join(name);
    let out = p.pbps(&["plan", "--db", p.db_str(), "--out", file.to_str().unwrap()]);
    (
        code(&out),
        format!("{}\n{}", stdout(&out), stderr(&out)),
        file,
    )
}

const RESTATED_ALLOW: &str = "narrowing,table-rebuild,rename";

/// An engine's rename rewrites the stored text of a trigger that names the
/// renamed table or column, and a rename runs before a rebuild (class 1 and 3
/// against 5, docs/ORDERING.md). The plan never reaches the rebuild with a
/// stale text: a trigger that would still name the renamed object is refused by
/// name before any plan (DEC-3093.6), and one the declarations edit is dropped
/// and made again by the plan, so the rebuild does not write it from stored
/// text. Measured, through the tool (DEC-2950.44). Negatives: an added column
/// beside the rebuild leaves a trigger's text byte for byte, and the same
/// trigger is restated where nothing renames.
#[test]
fn a_rename_beside_a_rebuild_never_restates_a_trigger_from_a_stale_text() {
    let trigger = "main.t%2Ett.trigger.yml";
    let stored = |p: &SqliteProject| {
        names(
            &p.db,
            "SELECT sql FROM sqlite_schema WHERE type = 'trigger'",
        )
    };
    // A table the trigger names is renamed.
    let p = adopted("restated-rename-table", RESTATED_FILE);
    edit_schema(&p, "main.o.yml", "main.o", "main.o2");
    assert_eq!(code(&p.pbps(&["rename-table", "main.o", "main.o2"])), 0);
    let (rc, said, _) = restated_plan(&p, "a.plan.json");
    assert_eq!(rc, 1, "{said}");
    assert!(
        said.contains(
            "the trigger `main.t.tt` would still name `o`, and this plan renames the table `main.o`"
        ),
        "{said}"
    );
    edit_schema(&p, trigger, "INTO o(", "INTO o2(");
    let (rc, said, file) = restated_plan(&p, "b.plan.json");
    assert_eq!(rc, 0, "{said}");
    assert!(
        said.contains("rebuild table main.t") && !said.contains("written again"),
        "{said}"
    );
    let out = apply_saved(&p, &file, RESTATED_ALLOW);
    assert_eq!(code(&out), 0, "{}{}", stdout(&out), stderr(&out));
    assert!(stored(&p)[0].contains("INTO o2(id, x)"), "{:?}", stored(&p));

    // A column the trigger names is renamed.
    let p = adopted("restated-rename-column", RESTATED_FILE);
    edit_schema(&p, "main.o.yml", "  x:", "  xx:");
    assert_eq!(code(&p.pbps(&["rename", "main.o.x", "xx"])), 0);
    let (rc, said, _) = restated_plan(&p, "c.plan.json");
    assert_eq!(rc, 1, "{said}");
    assert!(
        said.contains("the trigger `main.t.tt` would still name `x`"),
        "{said}"
    );
    edit_schema(&p, trigger, "o(id, x)", "o(id, xx)");
    let (rc, said, file) = restated_plan(&p, "d.plan.json");
    assert_eq!(rc, 0, "{said}");
    let out = apply_saved(&p, &file, RESTATED_ALLOW);
    assert_eq!(code(&out), 0, "{}{}", stdout(&out), stderr(&out));
    assert!(stored(&p)[0].contains("o(id, xx)"), "{:?}", stored(&p));

    // Negative: a name only in a comment or a string is not rewritten by the
    // engine, so the trigger is restated from its stored text.
    let file = RESTATED_FILE.replace(
        "INSERT INTO o(id, x) VALUES (new.id, new.c);",
        "SELECT 1 /* x */, 'x';",
    );
    let p = adopted("restated-rename-comment", &file);
    edit_schema(&p, "main.o.yml", "  x:", "  xx:");
    assert_eq!(code(&p.pbps(&["rename", "main.o.x", "xx"])), 0);
    let before = stored(&p);
    let (rc, said, file) = restated_plan(&p, "e.plan.json");
    assert_eq!(rc, 0, "{said}");
    assert!(
        said.contains("written again from their stored text: trigger `tt`"),
        "{said}"
    );
    let out = apply_saved(&p, &file, RESTATED_ALLOW);
    assert_eq!(code(&out), 0, "{}{}", stdout(&out), stderr(&out));
    assert_eq!(stored(&p), before);

    // Negative: an added column beside the rebuild leaves the text as it was.
    let p = adopted("restated-add-column", RESTATED_FILE);
    let before = stored(&p);
    edit_schema(
        &p,
        "main.t.yml",
        "    type: text\n\nprimary_key",
        "    type: text\n  e: {type: integer}\n\nprimary_key",
    );
    p.pbps(&["plan"]);
    let (rc, said, file) = restated_plan(&p, "f.plan.json");
    assert_eq!(rc, 0, "{said}");
    assert!(said.contains("add column e"), "{said}");
    let out = apply_saved(&p, &file, RESTATED_ALLOW);
    assert_eq!(code(&out), 0, "{}{}", stdout(&out), stderr(&out));
    assert_eq!(stored(&p), before);
}

/// What a rebuild's restated triggers are judged by is the check every rebuild's
/// transaction already takes at the end of the plan: every insert, update and
/// delete of every table is compiled again, and a plan that leaves one failing
/// that compiled before is refused (DEC-2950.25, DEC-3347.1). A trigger that
/// writes a table by position, beside an added column, fails to compile.
/// Through the tool: the rehearsal refuses it with the engine's words; with the
/// rehearsal off the apply refuses at its end, rolls back, and the file is byte
/// for byte as it was and the trigger still works. Negative: the same trigger
/// that names its columns is planned and applied.
#[test]
fn a_restated_trigger_that_no_longer_compiles_is_refused_by_the_end_of_the_plan() {
    let add_c = |p: &SqliteProject| {
        edit_schema(
            p,
            "main.t.yml",
            "  b:\n    type: text",
            "  b:\n    type: integer\n  c:\n    type: integer",
        );
    };
    for (what, trigger, words) in [
        (
            "positional insert",
            "CREATE TRIGGER g AFTER UPDATE ON t BEGIN INSERT INTO t VALUES (new.a + 1, new.b); END;",
            "table t has 3 columns but 2 values were supplied",
        ),
        (
            "a star over the added column",
            "CREATE TRIGGER g AFTER UPDATE ON t BEGIN INSERT INTO u SELECT * FROM t; END;",
            "table u has 2 columns but 3 values were supplied",
        ),
    ] {
        let file = format!(
            "CREATE TABLE t (a integer, b text); CREATE TABLE u (x integer, y text); \
             INSERT INTO t VALUES (1, 'x'); {trigger}"
        );
        let p = adopted("restated-verdict", &file);
        add_c(&p);
        let (rc, said, wrote) = plan_db(&p, "default.plan.json");
        assert_ne!(rc, 0, "{what}: {said}");
        assert!(!wrote, "{what}: {said}");
        assert!(
            said.contains("does not compile after the plan, though it did not fail before it")
                && said.contains(words),
            "{what}: {said}"
        );

        let before = names(
            &p.db,
            "SELECT type || name || sql FROM sqlite_schema ORDER BY name",
        );
        let plan = p.dir.join("off.plan.json");
        let out = p.pbps(&[
            "plan",
            "--no-rehearse",
            "--db",
            p.db_str(),
            "--out",
            plan.to_str().unwrap(),
        ]);
        assert_eq!(code(&out), 0, "{what}: {}{}", stdout(&out), stderr(&out));
        let out = apply_saved(&p, &plan, "narrowing,table-rebuild");
        let said = format!("{}{}", stdout(&out), stderr(&out));
        assert_ne!(code(&out), 0, "{what}: {said}");
        assert!(
            said.contains("the plan leaves objects that no longer resolve")
                && said.contains("the transaction was rolled back")
                && said.contains(words),
            "{what}: {said}"
        );
        assert_eq!(
            names(
                &p.db,
                "SELECT type || name || sql FROM sqlite_schema ORDER BY name"
            ),
            before,
            "{what}: rolled back"
        );
        exec_sqlite(&p.db, "UPDATE t SET a = a");
    }

    // Negative: a trigger that names its columns is planned and applied.
    let file = "CREATE TABLE t (a integer, b text); INSERT INTO t VALUES (1, 'x'); \
                CREATE TRIGGER g AFTER UPDATE ON t BEGIN INSERT INTO t(a, b) VALUES (new.a + 1, new.b); END;";
    let p = adopted("restated-verdict-named", file);
    add_c(&p);
    let (rc, said, wrote) = plan_db(&p, "named.plan.json");
    assert_eq!(rc, 0, "{said}");
    assert!(wrote, "{said}");
    let out = apply_saved(
        &p,
        &p.dir.join("named.plan.json"),
        "narrowing,table-rebuild",
    );
    assert_eq!(code(&out), 0, "{}{}", stdout(&out), stderr(&out));
    exec_sqlite(&p.db, "UPDATE t SET a = a");
}

/// A column the rebuild drops that a restated trigger names, in a body's `UPDATE
/// .. SET` or in a `WHEN`, is refused when the plan is made by the name check
/// of DEC-3093.6, whatever the engine's own schema test would have seen. An
/// unknown function cannot be made by a plan, so it has no case. Negative: the
/// same table dropping a column no trigger names is planned.
#[test]
fn a_restated_trigger_that_names_a_dropped_column_is_refused_when_the_plan_is_made() {
    let drop_c = |p: &SqliteProject| {
        edit_schema(
            p,
            "main.t.yml",
            "  b:\n    type: text\n  c:\n    type: text",
            "  b:\n    type: integer",
        );
        p.pbps(&["plan"]);
        let out = p.pbps(&["drop", "main.t.c", "--reason", "probe"]);
        assert_eq!(code(&out), 0, "{}", stderr(&out));
    };
    for (what, trigger) in [
        (
            "UPDATE .. SET",
            "AFTER INSERT ON t BEGIN UPDATE t SET c = 'z'; END",
        ),
        (
            "WHEN",
            "AFTER INSERT ON t WHEN new.c IS NULL BEGIN SELECT 1; END",
        ),
    ] {
        let file = format!(
            "CREATE TABLE t (a integer, b text, c text); INSERT INTO t VALUES (1, 'x', 'y'); \
             CREATE TRIGGER g {trigger};"
        );
        let p = adopted("restated-names-c", &file);
        drop_c(&p);
        let (rc, said, wrote) = plan_db(&p, "dropped.plan.json");
        assert_ne!(rc, 0, "{what}: {said}");
        assert!(!wrote, "{what}: {said}");
        assert!(
            said.contains("the trigger `main.t.g` would still name `c`, and this plan drops the column `main.t.c`"),
            "{what}: {said}"
        );
    }
    let file = "CREATE TABLE t (a integer, b text, c text); INSERT INTO t VALUES (1, 'x', 'y'); \
                CREATE TRIGGER g AFTER INSERT ON t BEGIN SELECT new.a; END;";
    let p = adopted("restated-names-none", file);
    drop_c(&p);
    let (rc, said, wrote) = plan_db(&p, "dropped.plan.json");
    assert_eq!(rc, 0, "{said}");
    assert!(wrote, "{said}");
}

/// A plan that drops a view, edits a trigger to stop reading it and rebuilds the
/// table is judged where every edit, drop and rebuild of it has run: it is
/// planned and applied, and the trigger stands in its edited form. Negative: a
/// plan that drops the view and leaves the trigger reading it is refused when it
/// is made, by name (DEC-3093.6).
#[test]
fn a_plan_that_drops_a_view_edits_its_trigger_and_rebuilds_is_planned_and_applied() {
    let file = "CREATE TABLE t (a integer, b text); CREATE VIEW v AS SELECT a FROM t; \
                INSERT INTO t VALUES (1, 'x'); \
                CREATE TRIGGER g AFTER INSERT ON t BEGIN SELECT * FROM v; END;";
    let retype = |p: &SqliteProject| edit_schema(p, "main.t.yml", "type: text", "type: integer");
    let p = adopted("restated-view-gone", file);
    retype(&p);
    p.remove_schema("main.v.view.yml");
    edit_schema(
        &p,
        "main.t%2Eg.trigger.yml",
        "SELECT * FROM v;",
        "SELECT 1;",
    );
    let (rc, said, wrote) = plan_db(&p, "edited.plan.json");
    assert_eq!(rc, 0, "{said}");
    assert!(wrote, "{said}");
    let out = apply_saved(
        &p,
        &p.dir.join("edited.plan.json"),
        "destructive,narrowing,table-rebuild",
    );
    assert_eq!(code(&out), 0, "{}{}", stdout(&out), stderr(&out));
    let held = names(
        &p.db,
        "SELECT sql FROM sqlite_schema WHERE type = 'trigger'",
    );
    assert!(
        held.len() == 1 && held[0].contains("SELECT 1; END") && !held[0].contains("FROM v"),
        "{held:?}"
    );
    assert!(names(&p.db, "SELECT name FROM sqlite_schema WHERE name = 'v'").is_empty());

    // Negative: the view goes and the trigger still reads it.
    let q = adopted("restated-view-gone-still", file);
    retype(&q);
    q.remove_schema("main.v.view.yml");
    let (rc, said, wrote) = plan_db(&q, "still.plan.json");
    assert_ne!(rc, 0, "{said}");
    assert!(!wrote, "{said}");
    assert!(
        said.contains(
            "the trigger `main.t.g` would still name `v`, and this plan drops the view `main.v`"
        ),
        "{said}"
    );
}

/// What the plan did not break is not the plan's: a trigger broken on another
/// table before the plan, a restated trigger broken before it, and a trigger that
/// lists `UPDATE OF` a column the table has not. Each is planned and applied, and
/// each stands byte for byte as it did (what a plan breaks is refused by the
/// test above).
#[test]
fn what_was_broken_before_the_plan_is_neither_the_plans_nor_changed_by_it() {
    let retype = |p: &SqliteProject| edit_schema(p, "main.t.yml", "type: text", "type: integer");
    let triggers = |p: &SqliteProject| {
        names(
            &p.db,
            "SELECT name || sql FROM sqlite_schema WHERE type = 'trigger' ORDER BY name",
        )
    };
    for (what, extra) in [
        (
            "broken on another table",
            "CREATE TABLE u (x integer); \
             CREATE TRIGGER bad AFTER INSERT ON u BEGIN SELECT new.zz; END; \
             CREATE TRIGGER g AFTER INSERT ON t BEGIN SELECT 1; END;",
        ),
        (
            "restated and broken",
            "CREATE TRIGGER g AFTER INSERT ON t BEGIN SELECT new.zz; END;",
        ),
        (
            "restated and dormant",
            "CREATE TRIGGER g AFTER UPDATE OF zz ON t BEGIN SELECT new.zz; END;",
        ),
    ] {
        let file =
            format!("CREATE TABLE t (a integer, b text); INSERT INTO t VALUES (1, 'x'); {extra}");
        let p = adopted("restated-before", &file);
        let held = triggers(&p);
        retype(&p);
        let (rc, said, wrote) = plan_db(&p, "before.plan.json");
        assert_eq!(rc, 0, "{what}: {said}");
        assert!(wrote, "{what}: {said}");
        let out = apply_saved(
            &p,
            &p.dir.join("before.plan.json"),
            "narrowing,table-rebuild",
        );
        assert_eq!(code(&out), 0, "{what}: {}{}", stdout(&out), stderr(&out));
        assert_eq!(triggers(&p), held, "{what}");
    }
}

/// A table whose first column is named as the row's number, and a table beside
/// a restating one whose every column is, are rebuilt with no special case: no
/// statement renames a column to itself. Negative: the trigger is there after.
#[test]
fn a_table_of_row_number_names_is_rebuilt_beside_a_restating_one() {
    let file = "CREATE TABLE a (oid integer, b text); CREATE TABLE z (oid integer, rowid text); \
                INSERT INTO a VALUES (1, 'q'); INSERT INTO z VALUES (1, 'q'); \
                CREATE TRIGGER tg AFTER INSERT ON a BEGIN SELECT 1; END;";
    let p = adopted("restated-oid", file);
    let held = names(
        &p.db,
        "SELECT sql FROM sqlite_schema WHERE type = 'trigger'",
    );
    edit_schema(&p, "main.a.yml", "type: text", "type: integer");
    edit_schema(&p, "main.z.yml", "type: text", "type: integer");
    let (rc, said, wrote) = plan_db(&p, "oid.plan.json");
    assert_eq!(rc, 0, "{said}");
    assert!(wrote, "{said}");
    assert_eq!(
        said.matches("written again from their stored text").count(),
        1,
        "{said}"
    );
    let out = apply_saved(&p, &p.dir.join("oid.plan.json"), "narrowing,table-rebuild");
    assert_eq!(code(&out), 0, "{}{}", stdout(&out), stderr(&out));
    assert_eq!(
        names(
            &p.db,
            "SELECT sql FROM sqlite_schema WHERE type = 'trigger'"
        ),
        held
    );
    assert!(
        !names(&p.db, "SELECT sql FROM sqlite_schema WHERE name = 'z'")[0].contains("text"),
        "z was rebuilt"
    );
}

const KEPT_BLOCKED: &str = "checks:\n  ck: {expression: \"b <> \\\"blocked\\\"\"}\n";

/// Offline, then connected: a plan is refused in `words` by the declarations
/// alone, and by the database.
fn refused_kept(p: &SqliteProject, words: &str) {
    let out = p.pbps(&["plan"]);
    let said = format!("{}{}", stdout(&out), stderr(&out));
    assert_ne!(code(&out), 0, "{said}");
    assert!(said.contains(words), "{said}");
    refused_against_the_database(p, words);
}

/// A plan that adds `columns` beside the kept `rest` is refused in `words`
/// offline, and by the database once the identity of the new column is recorded
/// and committed with the declarations, which a refused plan does not record:
/// the same columns beside another check make a plan that is made.
fn refused_added(p: &SqliteProject, columns: &str, rest: &str, words: &str) {
    declare(p, &[("t", columns, rest)], &[]);
    let out = p.pbps(&["plan"]);
    let said = format!("{}{}", stdout(&out), stderr(&out));
    assert_ne!(code(&out), 0, "{said}");
    assert!(said.contains(words), "{said}");
    let other = "checks:\n  ck: {expression: \"b <> 'other'\"}\n";
    declare(p, &[("t", columns, other)], &[]);
    assert_eq!(code(&p.pbps(&["plan"])), 0);
    declare(p, &[("t", columns, rest)], &[]);
    committed(p);
    refused_against_the_database(p, words);
}

/// A check the plan keeps, which spells a word the plan makes a column's name
/// (an `ADD COLUMN`, or a rename), would mean another thing after it: SQLite
/// reads a double-quoted word as the column of that name where there is one and
/// as a string where there is not, and `verify` finds the text byte for byte
/// the same. The plan is refused by its text and its word, offline and
/// connected alike (DEC-3540.1).
/// Negatives: a string in single quotes, a word the plan does not move, and a
/// call the plan only spells are planned and applied.
#[test]
fn a_kept_check_that_a_column_the_plan_names_would_capture_is_refused() {
    let said = |word: &str| {
        format!(
            "check `ck` on `main.t` is kept by the plan, and its text `b <> \"blocked\"` spells \
             `{word}`, which the engine reads as not a column among the columns before the plan and as a \
             column among the columns after it (DEC-3540.1)"
        )
    };
    let columns = "  a: {type: integer}\n  b: {type: text}\n";
    // ADD COLUMN.
    let p = a_and_b("rebound-add", KEPT_BLOCKED);
    let added = format!("{columns}  blocked: {{type: text}}\n");
    refused_added(&p, &added, KEPT_BLOCKED, &said("blocked"));
    // A rename in place, to the word.
    let p = a_and_b("rebound-rename", KEPT_BLOCKED);
    declare(
        &p,
        &[(
            "t",
            "  blocked: {type: integer}\n  b: {type: text}\n",
            KEPT_BLOCKED,
        )],
        &[("main.t.a", "blocked")],
    );
    refused_kept(&p, &said("blocked"));
    // The Boolean literal, captured by a column of its name.
    let kept = "checks:\n  ck: {expression: \"b <> TRUE\"}\n";
    let p = a_and_b("rebound-true", kept);
    let added = format!("{columns}  \"true\": {{type: integer}}\n");
    refused_added(
        &p,
        &added,
        kept,
        "its text `b <> TRUE` spells `true`, which the engine reads as not a column among the columns before \
         the plan and as a column among the columns after it (DEC-3540.1)",
    );

    // Negative: single quotes are a string, never a column.
    let quoted = "checks:\n  ck: {expression: \"b <> 'blocked'\"}\n";
    let p = a_and_b("rebound-quoted", quoted);
    declare(
        &p,
        &[(
            "t",
            &format!("{columns}  blocked: {{type: text}}\n"),
            quoted,
        )],
        &[],
    );
    one_plan(&p, "quoted.plan.json", "");
    // Negative: a word the plan does not move.
    let p = a_and_b("rebound-other", KEPT_BLOCKED);
    declare(
        &p,
        &[(
            "t",
            &format!("{columns}  other: {{type: text}}\n"),
            KEPT_BLOCKED,
        )],
        &[],
    );
    one_plan(&p, "other.plan.json", "");
    // Negative: a rename to another name, beside a text in single quotes (a
    // double-quoted word the engine takes for a string is written back in single
    // quotes by any rename of the table, so the apply refuses it by itself).
    let p = a_and_b("rebound-away", quoted);
    declare(
        &p,
        &[("t", "  z: {type: integer}\n  b: {type: text}\n", quoted)],
        &[("main.t.a", "z")],
    );
    one_plan(&p, "away.plan.json", "rename");
    // Negative: a call is no column in either state (a rename of `length`).
    let call = "checks:\n  ck: {expression: \"length(b) > 0\"}\n";
    let p = built_from(
        "rebound-call",
        &[("t", "  length: {type: integer}\n  b: {type: text}\n", call)],
    );
    declare(
        &p,
        &[("t", "  len: {type: integer}\n  b: {type: text}\n", call)],
        &[("main.t.length", "len")],
    );
    one_plan(&p, "call.plan.json", "rename");
}

/// A name the plan drops is not asked by the rule of a kept text: a kept text
/// that reads the column is refused by the drop itself (DEC-3272.1, DEC-3536.2),
/// double-quoted or not, and one that spells another word is asked no more of
/// the drop: the engine writes its double-quoted word in single quotes on the
/// drop, which the rehearsal refuses (DEC-3323.1). Negative: the two plans are
/// told apart by the text alone.
#[test]
fn a_dropped_column_is_refused_by_the_drop_and_a_word_it_only_spells_by_the_rehearsal() {
    let columns = "  a: {type: integer}\n  b: {type: text}\n";
    let with_c = format!("{columns}  c: {{type: text}}\n");
    let reads = "checks:\n  ck: {expression: \"b <> \\\"c\\\"\"}\n";
    let p = a_and_b("rebound-drop-read", "");
    declare(&p, &[("t", &with_c, reads)], &[]);
    one_plan(&p, "with-c.plan.json", "constraint");
    declare(&p, &[("t", columns, reads)], &[]);
    dropped(&p, "main.t.c");
    refused_beside(&p, "is dropped while the check holds it");
    let spells = "checks:\n  ck: {expression: \"b <> \\\"zz\\\"\"}\n";
    let p = a_and_b("rebound-drop-other", "");
    declare(&p, &[("t", &with_c, spells)], &[]);
    one_plan(&p, "with-c.plan.json", "constraint");
    declare(&p, &[("t", columns, spells)], &[]);
    dropped(&p, "main.t.c");
    // The drop does not ask the word; the engine writes it in single quotes on
    // the drop, and the rehearsal refuses the plan for that (DEC-3323.1).
    let said = refused_by_the_rehearsal(&p);
    assert!(
        said.contains(
            "main.t check `ck`: before the plan's statements `b <> \"zz\"`, after them `b <> 'zz'`"
        ),
        "{said}"
    );
}

/// The unrelated rewrite of a rename is not a binding (DEC-3540.1): a plan that
/// adds a column named like a call a kept check only spells is planned and
/// applied even where the same check has a dangling double-quoted word that the
/// engine would write in single quotes on any rename. Negative: the same plan
/// beside a double-quoted word that IS the new column's name is refused. The drop
/// of `length` is not asked by the rule, and applying a drop beside a dangling
/// double-quoted word is rolled back by the engine's rewrite of that word on
/// every drop, and the rehearsal refuses that plan (DEC-3323.1).
#[test]
fn a_dangling_quoted_word_beside_a_call_is_no_reason_to_refuse_the_plan() {
    let columns = "  a: {type: integer}\n  b: {type: text}\n";
    let kept = "checks:\n  ck: {expression: \"length(b) > 0 AND b <> \\\"zz\\\"\"}\n";
    // Added `length`: planned and applied.
    let p = a_and_b("rebound-call-add", kept);
    declare(
        &p,
        &[(
            "t",
            &format!("{columns}  length: {{type: integer}}\n"),
            kept,
        )],
        &[],
    );
    one_plan(&p, "length.plan.json", "");
    // Dropped `length`: the rule does not ask it, the engine's rewrite is refused.
    let p = built_from(
        "rebound-call-drop",
        &[(
            "t",
            &format!("{columns}  length: {{type: integer}}\n"),
            kept,
        )],
    );
    committed(&p);
    declare(&p, &[("t", columns, kept)], &[]);
    dropped(&p, "main.t.length");
    let said = refused_by_the_rehearsal(&p);
    assert!(
        said.contains(
            "main.t check `ck`: before the plan's statements `length(b) > 0 AND b <> \"zz\"`"
        ),
        "{said}"
    );
    // Negative: the word is the column's own name.
    let named = "checks:\n  ck: {expression: \"\\\"length\\\" > 0 AND b <> \\\"zz\\\"\"}\n";
    let p = a_and_b("rebound-named-add", named);
    refused_added(
        &p,
        &format!("{columns}  length: {{type: integer}}\n"),
        named,
        "spells `length`, which the engine reads as not a column among the columns before the \
         plan and as a column among the columns after it (DEC-3540.1)",
    );
}

/// A rename that only changes the case of a column's name moves no name
/// (DEC-3540.1): the engine reads `a` and `A` as one, leaves the kept check as
/// written, and the plan is planned and applied (the differ's test pins the
/// case where a column is added under the old spelling too: the engine refuses
/// that declaration as a duplicate name).
#[test]
fn a_rename_to_another_case_of_the_name_moves_no_kept_text() {
    let kept = "checks:\n  ck: {expression: \"\\\"A\\\" > 0\"}\n";
    let p = built_from(
        "rebound-case",
        &[("t", "  a: {type: integer}\n  b: {type: text}\n", kept)],
    );
    exec_sqlite(&p.db, "INSERT INTO t VALUES (1, 2, 'x')");
    committed(&p);
    declare(
        &p,
        &[("t", "  A: {type: integer}\n  b: {type: text}\n", kept)],
        &[("main.t.a", "A")],
    );
    one_plan(&p, "case.plan.json", "rename");
}

/// A kept check is asked as a check (DEC-3540.1): a call an index would refuse
/// (`random()`) does not make the engine unable to say what the text binds, so
/// the plan that adds `length` beside it is planned and applied. Negative: the
/// same text with the double-quoted word that IS the new column's name is
/// refused.
#[test]
fn a_check_with_a_call_an_index_refuses_is_asked_as_a_check() {
    let columns = "  a: {type: integer}\n  b: {type: text}\n";
    let kept = "checks:\n  ck: {expression: \"length(b) > 0 AND random() IS NOT NULL\"}\n";
    let p = a_and_b("rebound-random-add", kept);
    declare(
        &p,
        &[(
            "t",
            &format!("{columns}  length: {{type: integer}}\n"),
            kept,
        )],
        &[],
    );
    one_plan(&p, "random.plan.json", "");
    let named = "checks:\n  ck: {expression: \"\\\"length\\\" > 0 AND random() IS NOT NULL\"}\n";
    let p = a_and_b("rebound-random-named", named);
    refused_added(
        &p,
        &format!("{columns}  length: {{type: integer}}\n"),
        named,
        "spells `length`, which the engine reads as not a column among the columns before the \
         plan and as a column among the columns after it (DEC-3540.1)",
    );
}

// ---- a column renamed beside a table rebuild (#3544, DEC-3544.9) ----

/// Where a declaration stands in the way to the end state: the database as
/// deployed, the rename alone, and the whole difference.
#[derive(Clone, Copy, PartialEq)]
enum Stage {
    Base,
    Renamed,
    Final,
}

/// The classes the plans of this family may need, all allowed: the order the
/// plan shows and the end state are what is compared, not the gate.
const ANY: &str = "rename,destructive,constraint,narrowing,table-rebuild";

/// `main.t` with `a` (a column the plan renames) and `c`, a check and a partial
/// index that read `a`, and the tables and view around it. `more` adds columns
/// and `rest` adds to the table's own file.
fn write_renamable(p: &SqliteProject, a: &str, a_type: &str, c_type: &str, more: &str, rest: &str) {
    let columns = format!(
        "  {a}: {{type: {a_type}}}\n  c: {{type: {c_type}}}\n  d: {{type: integer}}\n{more}"
    );
    let rest = format!(
        "checks:\n  ck: {{expression: \"{a} > 0\"}}\nindexes:\n  ixp: {{columns: [d], where: \"{a} > 0\"}}\n{rest}"
    );
    p.write_schema("main.t.yml", &renaming_table("t", &columns, &rest));
    p.write_schema(
        "main.u.yml",
        &renaming_table("u", "  x: {type: integer}\n", ""),
    );
    p.write_schema(
        "main.log.yml",
        &renaming_table("log", "  val: {type: text}\n", ""),
    );
    p.write_schema(
        "main.v.yml",
        &format!("view: main.v\ndefinition: |-\n  SELECT {a}, c FROM main.t\n"),
    );
}

/// Rows, and a trigger of ANOTHER table that reads `a` (undeclared: the plan
/// writes it again by neither way).
const RENAMABLE_ROWS: &str = "INSERT INTO t(rowid, id, a, c, d) VALUES (7, 1, 5, '7', 3), (40, 2, 6, '8', 4); \
     CREATE TRIGGER u_log AFTER INSERT ON u BEGIN INSERT INTO log(val) SELECT a FROM t; END";

/// Two copies of one deployed database: one reaches the declarations of
/// `Stage::Final` by the plan of the rename and then the plan of the rest, the
/// other by one plan. `declare` writes the declarations of a stage.
fn two_ways(
    tag: &str,
    sql: &str,
    renames: &[(&str, &str)],
    declare: &dyn Fn(&SqliteProject, Stage),
) -> (SqliteProject, SqliteProject) {
    two_ways_then(tag, sql, renames, declare, &|_| {})
}

/// [`two_ways`], and `then` of each project once the last declarations stand
/// (an intent that needs them: a column dropped).
fn two_ways_then(
    tag: &str,
    sql: &str,
    renames: &[(&str, &str)],
    declare: &dyn Fn(&SqliteProject, Stage),
    then: &dyn Fn(&SqliteProject),
) -> (SqliteProject, SqliteProject) {
    let build = |way: &str| {
        let p = deployed_in_stages(&format!("{tag}-{way}"), sql, declare);
        declare(&p, Stage::Renamed);
        for (from, to) in renames {
            let out = p.pbps(&["rename", from, to]);
            assert_eq!(code(&out), 0, "{}", stderr(&out));
        }
        p
    };
    let one = build("one");
    declare(&one, Stage::Final);
    then(&one);
    // Records the identities of what is declared anew; where the plan needs a
    // rebuild this preview is refused, after it has written them.
    one.pbps(&["plan"]);
    let (plan, said) = planned(&one, "one.plan.json", &[]);
    let steps = plan_steps(&plan);
    let at = |op: &str| steps.iter().position(|s| s.starts_with(op));
    assert!(
        at("rename_column") < at("rebuild_table") && at("rebuild_table").is_some(),
        "the rename runs ahead of the rebuild: {steps:?}\n{said}"
    );
    applies_and_settles(&one, &plan, ANY);
    let two = build("two");
    one_plan(&two, "rename.plan.json", ANY);
    declare(&two, Stage::Final);
    then(&two);
    one_plan(&two, "rebuild.plan.json", ANY);
    (one, two)
}

/// A deployed database of the declarations of `Stage::Base`, holding `sql`.
fn deployed_in_stages(
    tag: &str,
    sql: &str,
    declare: &dyn Fn(&SqliteProject, Stage),
) -> SqliteProject {
    let p = SqliteProject::new(tag);
    declare(&p, Stage::Base);
    assert_eq!(code(&p.pbps(&["plan"])), 0);
    let boot = p.pbps(&["bootstrap", "--db", p.db_str(), "--create"]);
    assert_eq!(code(&boot), 0, "{}", stderr(&boot));
    exec_sqlite(&p.db, sql);
    committed(&p);
    p
}

/// What a database holds and answers: every stored text, and each of `reads`.
fn held(p: &SqliteProject, reads: &[&str]) -> Vec<Vec<String>> {
    let mut all = vec![names(
        &p.db,
        "SELECT sql FROM sqlite_schema WHERE sql IS NOT NULL \
         AND substr(name, 1, 7) <> '__pbps_' ORDER BY type, name",
    )];
    all.extend(reads.iter().map(|sql| names(&p.db, sql)));
    all
}

/// The one plan and the two plans leave the same texts, rows and rowids, and
/// answer the same through the view and through the trigger of another table.
fn the_ways_agree(one: &SqliteProject, two: &SqliteProject, reads: &[&str]) -> Vec<Vec<String>> {
    for p in [one, two] {
        // Fires the trigger of the other table, where the fixture has one.
        if names(&p.db, "SELECT name FROM sqlite_schema WHERE name = 'u_log'").len() == 1 {
            exec_sqlite(&p.db, "INSERT INTO u(id, x) VALUES (9, 1)");
        }
    }
    let made = held(one, reads);
    assert_eq!(made, held(two, reads));
    made
}

/// A column renamed beside what needs the table rebuilt is made by one plan,
/// and it leaves what the two plans leave: the engine's rename first, then the
/// rebuild writes the table under the new name (DEC-3544.9). The reason is one
/// that does not involve the renamed column, and one that does.
#[test]
fn one_plan_renames_a_column_beside_a_rebuild_as_the_two_plans_do() {
    for (tag, a_type, c_type) in [("c", "integer", "integer"), ("a", "text", "text")] {
        let declare = |p: &SqliteProject, stage: Stage| match stage {
            Stage::Base => write_renamable(p, "a", "integer", "text", "", ""),
            Stage::Renamed => write_renamable(p, "z", "integer", "text", "", ""),
            Stage::Final => write_renamable(p, "z", a_type, c_type, "", ""),
        };
        let (one, two) = two_ways(
            &format!("rename-beside-{tag}"),
            RENAMABLE_ROWS,
            &[("main.t.a", "z")],
            &declare,
        );
        let reads = [
            "SELECT rowid || ':' || quote(z) || quote(c) || quote(d) FROM t ORDER BY rowid",
            "SELECT group_concat(val) FROM log",
            "SELECT z || c FROM v ORDER BY z",
            "SELECT name FROM pragma_table_xinfo('t')",
        ];
        let made = the_ways_agree(&one, &two, &reads);
        // The table is written under the new name, the check and the index
        // read it, the view and the other table's trigger follow it.
        assert_eq!(made[2], ["5,6"]);
        assert_eq!(made[4], ["id", "z", "c", "d"]);
        let texts = made[0].join("\n");
        for stored in ["CHECK (z > 0)", "WHERE z > 0"] {
            assert!(texts.contains(stored), "{stored}: {texts}");
        }
        // Negative: nothing reads the old name any more.
        assert!(!texts.contains("a > 0"), "{texts}");
    }
}

/// What the rename-beside-rebuild family reads of `t` once its `a` is `a`.
fn readings_of(a: &str) -> [String; 4] {
    [
        format!(
            "SELECT rowid || ':' || quote(\"{a}\") || quote(c) || quote(d) FROM t ORDER BY rowid"
        ),
        "SELECT group_concat(val) FROM log".to_owned(),
        format!("SELECT \"{a}\" || c FROM v ORDER BY 1"),
        "SELECT name FROM pragma_table_xinfo('t')".to_owned(),
    ]
}

fn borrowed(reads: &[String]) -> Vec<&str> {
    reads.iter().map(String::as_str).collect()
}

/// The shapes a rename can take beside a rebuild, each made by one plan as by
/// the two: a name that differs by case only, the old name declared again as a
/// new column, another column dropped, a unique key over the column kept and
/// one that changes (DEC-3544.9).
#[test]
fn one_plan_makes_the_shapes_of_a_rename_beside_a_rebuild_as_the_two_plans_do() {
    // case-only a -> A
    let case = |p: &SqliteProject, stage: Stage| {
        let a = if stage == Stage::Base { "a" } else { "A" };
        let c = if stage == Stage::Final {
            "integer"
        } else {
            "text"
        };
        write_renamable(p, a, "integer", c, "", "");
    };
    let (one, two) = two_ways("shape-case", RENAMABLE_ROWS, &[("main.t.a", "A")], &case);
    let made = the_ways_agree(&one, &two, &borrowed(&readings_of("A")));
    assert_eq!(made[4], ["id", "A", "c", "d"]);
    assert!(made[0].join("\n").contains("CHECK (A > 0)"), "{made:?}");

    // the old name declared again, as a new column
    let again = |p: &SqliteProject, stage: Stage| match stage {
        Stage::Base => write_renamable(p, "a", "integer", "text", "", ""),
        Stage::Renamed => write_renamable(p, "z", "integer", "text", "", ""),
        Stage::Final => write_renamable(p, "z", "integer", "integer", "  a: {type: text}\n", ""),
    };
    let (one, two) = two_ways("shape-again", RENAMABLE_ROWS, &[("main.t.a", "z")], &again);
    let made = the_ways_agree(&one, &two, &borrowed(&readings_of("z")));
    assert_eq!(made[4], ["id", "z", "c", "d", "a"]);

    // another column dropped
    let spare = |p: &SqliteProject, stage: Stage| {
        let a = if stage == Stage::Base { "a" } else { "z" };
        let c = if stage == Stage::Final {
            "integer"
        } else {
            "text"
        };
        let more = if stage == Stage::Final {
            ""
        } else {
            "  e: {type: integer}\n"
        };
        write_renamable(p, a, "integer", c, more, "");
    };
    let (one, two) = two_ways_then(
        "shape-drop",
        RENAMABLE_ROWS,
        &[("main.t.a", "z")],
        &spare,
        &|p| dropped(p, "main.t.e"),
    );
    let made = the_ways_agree(&one, &two, &borrowed(&readings_of("z")));
    assert_eq!(made[4], ["id", "z", "c", "d"]);

    // a unique key over the column: kept, and changed beside the rename
    for (tag, key) in [("kept", "z"), ("changed", "z, d")] {
        let keyed = |p: &SqliteProject, stage: Stage| {
            let a = if stage == Stage::Base { "a" } else { "z" };
            let c = if stage == Stage::Final {
                "integer"
            } else {
                "text"
            };
            let on = if stage == Stage::Base {
                "a"
            } else if stage == Stage::Renamed {
                "z"
            } else {
                key
            };
            write_renamable(
                p,
                a,
                "integer",
                c,
                "",
                &format!("unique:\n  uq: {{columns: [{on}]}}\n"),
            );
        };
        let (one, two) = two_ways(
            &format!("shape-key-{tag}"),
            RENAMABLE_ROWS,
            &[("main.t.a", "z")],
            &keyed,
        );
        let made = the_ways_agree(&one, &two, &borrowed(&readings_of("z")));
        let texts = made[0].join("\n");
        assert!(
            texts.contains(&format!("UNIQUE (\"{}\"", key.split(',').next().unwrap()))
                || texts.contains("UNIQUE (z"),
            "{texts}"
        );
    }
}

/// A parent's column that a child's foreign key names, and the child's own
/// column of that key: renamed beside the rebuild of the parent, of the child,
/// of both and of neither.
#[test]
fn one_plan_renames_a_column_a_foreign_key_names_beside_a_rebuild_as_the_two_plans_do() {
    let parent = |a: &str, c: &str| {
        renaming_table(
            "p",
            &format!("  {a}: {{type: integer, nullable: false}}\n  c: {{type: {c}}}\n"),
            &format!("unique:\n  ua: {{columns: [{a}]}}\n"),
        )
    };
    let child = |r: &str, parent_a: &str, z: &str| {
        renaming_table(
            "ch",
            &format!("  {r}: {{type: integer}}\n  z: {{type: {z}}}\n"),
            &format!(
                "foreign_keys:\n  fk_r:\n    columns: [{r}]\n    references: main.p({parent_a})\n"
            ),
        )
    };
    let rows = "INSERT INTO p(rowid, id, a, c) VALUES (1, 1, 5, '7'), (2, 2, 6, '8'); \
                INSERT INTO ch(rowid, id, r, z) VALUES (1, 1, 5, 'x'), (2, 2, 6, 'y')";
    // (tag, the column renamed, parent retyped, child retyped)
    for (tag, renamed, retype_parent, retype_child) in [
        ("parent-only", "p", true, false),
        ("both", "p", true, true),
        ("child-only", "p", false, true),
        ("own-column", "ch", false, true),
    ] {
        let declare = |p: &SqliteProject, stage: Stage| {
            let moved = stage != Stage::Base;
            let last = stage == Stage::Final;
            let (pa, r) = match (renamed, moved) {
                ("p", true) => ("pa", "r"),
                ("ch", true) => ("a", "s"),
                _ => ("a", "r"),
            };
            let c = if last && retype_parent {
                "integer"
            } else {
                "text"
            };
            let z = if last && retype_child {
                "integer"
            } else {
                "text"
            };
            p.write_schema("main.p.yml", &parent(pa, c));
            p.write_schema("main.ch.yml", &child(r, pa, z));
        };
        let rename = if renamed == "p" {
            ("main.p.a", "pa")
        } else {
            ("main.ch.r", "s")
        };
        let (one, two) = two_ways(&format!("fk-{tag}"), rows, &[rename], &declare);
        let reads = [
            "SELECT rowid || ':' || quote(id) || quote(c) FROM p ORDER BY rowid",
            "SELECT rowid || ':' || quote(z) FROM ch ORDER BY rowid",
        ];
        let made = the_ways_agree(&one, &two, &reads);
        let texts = made[0].join("\n");
        let key = if renamed == "p" {
            "REFERENCES \"p\" (\"pa\")"
        } else {
            "REFERENCES \"p\" (\"a\")"
        };
        assert!(texts.contains(key), "{tag}: {texts}");
    }
}

/// What `plan --db` says of the declarations as they stand, and whether it
/// wrote the file.
fn said_against_the_database(p: &SqliteProject, file: &str) -> (i32, String, bool) {
    let plan = p.dir.join(file);
    let out = p.pbps(&["plan", "--db", p.db_str(), "--out", plan.to_str().unwrap()]);
    let said = format!("{}{}", stdout(&out), stderr(&out));
    (code(&out), said, plan.exists())
}

/// A rebuild that writes a trigger of its own table again from the text the
/// database stores is refused where the plan renames a column of the table,
/// before any plan, by the facts: the table, the column's two names, the
/// trigger. It does not say which trigger reads the column (no scan of a text
/// decides that), and names no route. The trigger of ANOTHER table is the
/// engine's to rewrite and is planned (DEC-3544.9).
#[test]
fn a_rebuilt_table_holding_a_trigger_refuses_a_column_rename_by_the_facts() {
    let declare = |p: &SqliteProject, stage: Stage| match stage {
        Stage::Base => write_renamable(p, "a", "integer", "text", "", ""),
        Stage::Renamed => write_renamable(p, "z", "integer", "text", "", ""),
        Stage::Final => write_renamable(p, "z", "integer", "integer", "", ""),
    };
    for (tag, body) in [("reading", "SELECT new.a"), ("other", "SELECT new.d")] {
        let sql =
            format!("{RENAMABLE_ROWS}; CREATE TRIGGER t_own AFTER INSERT ON t BEGIN {body}; END");
        let p = deployed_in_stages(&format!("rename-trigger-{tag}"), &sql, &declare);
        declare(&p, Stage::Renamed);
        let out = p.pbps(&["rename", "main.t.a", "z"]);
        assert_eq!(code(&out), 0, "{}", stderr(&out));
        declare(&p, Stage::Final);
        let (rc, said, wrote) = said_against_the_database(&p, "refused.plan.json");
        assert_ne!(rc, 0, "{said}");
        assert!(!wrote, "no plan file: {said}");
        assert!(
            said.contains(
                "the rebuild of `main.t`: the plan renames the column `a` to `z` and the table \
                 holds trigger `t_own`, which the rebuild writes again from their stored text; \
                 nothing was planned"
            ),
            "{tag}: {said}"
        );
        // No route: the message of a renamed table says one, this one does not.
        assert!(!said.contains("rename it in one plan"), "{said}");
        // Negative: the trigger of another table (`u_log`) is not named.
        assert!(!said.contains("u_log"), "{said}");
    }
    // Negative: with the trigger of another table alone, it is planned.
    let p = deployed_in_stages("rename-trigger-none", RENAMABLE_ROWS, &declare);
    declare(&p, Stage::Renamed);
    assert_eq!(code(&p.pbps(&["rename", "main.t.a", "z"])), 0);
    declare(&p, Stage::Final);
    let (rc, said, wrote) = said_against_the_database(&p, "planned.plan.json");
    assert_eq!(rc, 0, "{said}");
    assert!(wrote, "{said}");
}

/// The table's rename keeps the sentence DEC-3544.4 merged, byte for byte.
/// (The test of that is `a_renamed_table_that_holds_a_restated_object_is_refused_and_one_without_is_not`.)
/// A rename of a column the engine refuses at the rehearsal, a view it makes
/// ambiguous, says the same of the rename alone and of the rename beside a
/// rebuild.
#[test]
fn a_view_the_rename_makes_ambiguous_is_refused_alike_beside_a_rebuild() {
    let declare = |retype: bool| {
        move |p: &SqliteProject, stage: Stage| {
            let a = if stage == Stage::Base { "a" } else { "z" };
            let c = if stage == Stage::Final && retype {
                "integer"
            } else {
                "text"
            };
            write_renamable(p, a, "integer", c, "", "");
            p.write_schema(
                "main.u.yml",
                &renaming_table("u", "  x: {type: integer}\n  z: {type: integer}\n", ""),
            );
            p.write_schema(
                "main.v.yml",
                "view: main.v\ndefinition: |-\n  SELECT z FROM main.t, main.u\n",
            );
        }
    };
    let said_of = |retype: bool| {
        let declare = declare(retype);
        let p = deployed_in_stages(&format!("rename-ambiguous-{retype}"), "", &declare);
        declare(&p, Stage::Renamed);
        assert_eq!(code(&p.pbps(&["rename", "main.t.a", "z"])), 0);
        declare(&p, Stage::Final);
        let (rc, said, wrote) = said_against_the_database(&p, "refused.plan.json");
        assert_ne!(rc, 0, "{said}");
        assert!(!wrote, "{said}");
        said
    };
    // The statement's number is the plan's own: the check and the index the
    // rename carries are dropped and made around it.
    let words = "ALTER TABLE main.\"t\" RENAME COLUMN \"a\" TO \"z\"; error in view v after \
                 rename: ambiguous column name: z This plan would fail at apply time";
    let flat = |said: String| said.split_whitespace().collect::<Vec<_>>().join(" ");
    for retype in [false, true] {
        let said = flat(said_of(retype));
        assert!(
            said.contains("the rehearsal scratch rejected statement"),
            "{said}"
        );
        assert!(said.contains(words), "{said}");
    }
}

/// A check the plan keeps whose text spells a word the rename gives the column,
/// or takes from it, is refused by the question asked of every rename
/// (DEC-3540.1), and the rebuild beside it changes neither the question nor the
/// words. Negative: a check that spells neither is planned.
#[test]
fn a_kept_check_is_asked_the_same_beside_a_rebuild_as_beside_the_rename_alone() {
    for (tag, check, words) in [
        (
            "capture",
            "d > 0 AND \\\"z\\\" IS NOT NULL",
            Some(
                "spells `z`, which the engine reads as not a column among the columns before the plan and as a column among the columns after it (DEC-3540.1)",
            ),
        ),
        (
            "release",
            "\\\"a\\\" IS NOT NULL",
            Some(
                "spells `a`, which the engine reads as a column among the columns before the plan and as not a column among the columns after it (DEC-3540.1)",
            ),
        ),
        ("unrelated", "d > 0", None),
    ] {
        for rebuild in [false, true] {
            let declare = |p: &SqliteProject, stage: Stage| {
                let a = if stage == Stage::Base { "a" } else { "z" };
                let c = if stage == Stage::Final && rebuild {
                    "integer"
                } else {
                    "text"
                };
                let columns = format!(
                    "  {a}: {{type: integer}}\n  c: {{type: {c}}}\n  d: {{type: integer}}\n"
                );
                let rest = format!("checks:\n  k: {{expression: \"{check}\"}}\n");
                p.write_schema("main.t.yml", &renaming_table("t", &columns, &rest));
            };
            let p = deployed_in_stages(
                &format!("rename-kept-{tag}-{rebuild}"),
                "INSERT INTO t(id, a, c, d) VALUES (1, 5, '7', 3)",
                &declare,
            );
            declare(&p, Stage::Renamed);
            assert_eq!(code(&p.pbps(&["rename", "main.t.a", "z"])), 0);
            declare(&p, Stage::Final);
            let (rc, said, wrote) = said_against_the_database(&p, "kept.plan.json");
            match words {
                Some(words) => {
                    assert_ne!(rc, 0, "{tag} {rebuild}: {said}");
                    assert!(said.contains(words), "{tag} {rebuild}: {said}");
                    assert!(!wrote, "{tag} {rebuild}");
                }
                None => {
                    assert_eq!(rc, 0, "{tag} {rebuild}: {said}");
                    assert!(wrote, "{tag} {rebuild}");
                }
            }
        }
    }
}

/// What a rename is still refused for, with or without a rebuild beside it:
/// a chain of renames (no input decides it: `a` disappeared, `e` is new), and a
/// table the model has no field for (generated, STRICT, WITHOUT ROWID).
#[test]
fn a_chain_of_renames_and_a_table_the_model_cannot_hold_stay_refused() {
    let stages = |p: &SqliteProject, stage: Stage| {
        let (a, c) = match stage {
            Stage::Base => ("a", "text"),
            Stage::Renamed => ("z", "text"),
            Stage::Final => ("z", "integer"),
        };
        write_renamable(p, a, "integer", c, "", "");
    };
    for (tag, made, field) in [
        (
            "generated",
            "CREATE TABLE t (id integer NOT NULL, a integer, c text, d integer, \
             g integer GENERATED ALWAYS AS (a * 2) VIRTUAL, PRIMARY KEY (id))",
            "column `g` is a generated column; the model has no field for it",
        ),
        (
            "strict",
            "CREATE TABLE t (id integer NOT NULL, a integer, c text, d integer, \
             PRIMARY KEY (id)) STRICT",
            "the table is STRICT; the model has no field for it",
        ),
        (
            "without-rowid",
            "CREATE TABLE t (id integer NOT NULL, a integer, c text, d integer, \
             PRIMARY KEY (id)) WITHOUT ROWID",
            "the table is WITHOUT ROWID; the model has no field for it",
        ),
    ] {
        let p = deployed_in_stages(&format!("rename-model-{tag}"), "", &|p, stage| {
            stages(p, stage)
        });
        exec_sqlite(&p.db, &format!("DROP TABLE t; {made}"));
        stages(&p, Stage::Renamed);
        assert_eq!(code(&p.pbps(&["rename", "main.t.a", "z"])), 0);
        let (rc, said, wrote) = said_against_the_database(&p, "refused.plan.json");
        assert_ne!(rc, 0, "{tag}: {said}");
        assert!(said.contains(field), "{tag}: {said}");
        assert!(!wrote, "{tag}");
    }
    // A chain: `b` becomes `e` and `a` becomes `b` in one plan.
    let p = built_from(
        "rename-chain",
        &[("t", "  a: {type: integer}\n  b: {type: text}\n", "")],
    );
    declare(
        &p,
        &[("t", "  b: {type: integer}\n  e: {type: text}\n", "")],
        &[],
    );
    let (rc, said, wrote) = said_against_the_database(&p, "chain.plan.json");
    assert_ne!(rc, 0, "{said}");
    assert!(said.contains("main.t: a disappeared, e is new"), "{said}");
    assert!(!wrote);
}

/// An offline plan writes no rebuild, whether or not a column of the table is
/// renamed beside it: it says a rebuild is planned only against a database,
/// and which change needs one.
#[test]
fn an_offline_plan_of_a_rename_beside_a_rebuild_says_it_needs_a_database() {
    let declare = |p: &SqliteProject, stage: Stage| {
        let (a, c) = match stage {
            Stage::Base => ("a", "text"),
            Stage::Renamed => ("z", "text"),
            Stage::Final => ("z", "integer"),
        };
        write_renamable(p, a, "integer", c, "", "");
    };
    let p = deployed_in_stages("rename-offline", "", &declare);
    declare(&p, Stage::Renamed);
    assert_eq!(code(&p.pbps(&["rename", "main.t.a", "z"])), 0);
    // Negative: the rename alone is planned offline.
    let alone = p.pbps(&["plan"]);
    assert_eq!(code(&alone), 0, "{}{}", stdout(&alone), stderr(&alone));
    declare(&p, Stage::Final);
    let preview = p.dir.join("preview.plan.json");
    let out = p.pbps(&["plan", "--out", preview.to_str().unwrap()]);
    let said = format!("{}\n{}", stdout(&out), stderr(&out));
    assert_ne!(code(&out), 0, "{said}");
    assert!(
        said.contains(
            "a table rebuild is planned only against a database, and this plan needs one of \
             `main.t` (alter column type): run `pbps plan --db` (or `--env`)"
        ),
        "{said}"
    );
    assert!(!said.contains("DEC-2950.42"), "{said}");
    assert!(!preview.exists());
}

/// A rename to or from a name SQLite uses for the rowid is refused by the
/// emitter before any statement, in the same words alone and beside a rebuild
/// (DEC-3544.9). Negative: a rename to an ordinary name beside the same retype
/// is planned.
#[test]
fn a_rename_to_or_from_a_rowid_name_is_refused_alike_beside_a_rebuild() {
    let words = "renaming a column to or from rowid, _rowid_ or oid: SQLite refuses to rename a column to or from such a name, and no rebuild is planned for it";
    for name in ["rowid", "oid"] {
        for retype in [false, true] {
            let declare = |p: &SqliteProject, stage: Stage| {
                let a = if stage == Stage::Base { "a" } else { name };
                let c = if stage == Stage::Final && retype {
                    "integer"
                } else {
                    "text"
                };
                write_renamable(p, a, "integer", c, "", "");
            };
            let p = deployed_in_stages(&format!("rename-rowid-{name}-{retype}"), "", &declare);
            declare(&p, Stage::Renamed);
            assert_eq!(code(&p.pbps(&["rename", "main.t.a", name])), 0);
            declare(&p, Stage::Final);
            let (rc, said, wrote) = said_against_the_database(&p, "rowid.plan.json");
            assert_ne!(rc, 0, "{name} {retype}: {said}");
            assert!(said.contains(words), "{name} {retype}: {said}");
            assert!(!wrote, "{name} {retype}");
        }
    }
}

// ---- the end-of-plan check at apply, for a plan with no rebuild (#3587, DEC-3587.1)

fn table_yaml(name: &str, columns: &[(&str, &str)]) -> String {
    let mut yaml = format!("table: main.{name}\ncolumns:\n");
    for (column, ty) in columns {
        yaml.push_str(&format!("  {column}: {{type: {ty}}}\n"));
    }
    yaml
}

fn trigger_yaml(name: &str, on: &str, definition: &str) -> String {
    format!("trigger: main.{name}\non: main.{on}\ndefinition: {definition}\n")
}

/// A database made from `base` (declaration files), then `sql` run on it, then
/// the declarations replaced by `declared`, planned offline and committed: ready
/// for `plan --db`.
fn verdict_project(
    tag: &str,
    base: &[(&str, String)],
    sql: &str,
    declared: &[(&str, String)],
) -> SqliteProject {
    let p = SqliteProject::new(tag);
    for (file, yaml) in base {
        p.write_schema(file, yaml);
    }
    assert_eq!(code(&p.pbps(&["plan"])), 0);
    let boot = p.pbps(&["bootstrap", "--db", p.db_str(), "--create"]);
    assert_eq!(code(&boot), 0, "{}", stderr(&boot));
    if !sql.is_empty() {
        exec_sqlite(&p.db, sql);
    }
    committed(&p);
    for (file, _) in base {
        p.remove_schema(file);
    }
    for (file, yaml) in declared {
        p.write_schema(file, yaml);
    }
    // Refreshes the identity file. An offline plan may say a change needs a
    // database (a stored-type edit does), which is not what is asked here.
    p.pbps(&["plan"]);
    committed(&p);
    p
}

/// What `apply` of a plan made with the rehearsal off said, whether it applied,
/// and the stored schema (type, name, text) before and after.
struct Applied {
    code: i32,
    said: String,
    before: Vec<String>,
    after: Vec<String>,
}

fn stored_schema(db: &Path) -> Vec<String> {
    names(
        db,
        "SELECT type || ' ' || name || ' ' || ifnull(sql, '') FROM sqlite_schema \
         WHERE name NOT LIKE '\\_\\_pbps%' ESCAPE '\\' ORDER BY type, name",
    )
}

fn applied_without_rehearsal(p: &SqliteProject, allow: &str) -> Applied {
    let (plan, _) = planned(p, "norehearse.plan.json", &["--no-rehearse"]);
    let before = stored_schema(&p.db);
    let out = apply_saved(p, &plan, allow);
    Applied {
        code: code(&out),
        said: format!("{}{}", stdout(&out), stderr(&out)),
        before,
        after: stored_schema(&p.db),
    }
}

/// A default that fails on every evaluation made after a row was written on the
/// connection and on none before: asked twice of an unchanged schema, it answers
/// differently, with no chance in it (#3598). The rehearsal's copy starts with
/// no row written, so it passes before the plan and fails after any plan that
/// copies a row.
const FAILS_AFTER_A_WRITE: &str =
    "(CASE WHEN total_changes() > 0 THEN abs(-9223372036854775808) ELSE 1 END)";

/// `main.d`, whose default of `a` is `default`, and a column `n` of type `n`.
fn d_yaml(default: &str, n: &str) -> String {
    format!(
        "table: main.d\ncolumns:\n  a: {{type: integer, default: \"{default}\"}}\n  n: {{type: {n}}}\n"
    )
}

/// `main.o`, a column `n` of type `n`, and `extra` column lines.
fn o_yaml(n: &str, extra: &str) -> String {
    format!("table: main.o\ncolumns:\n  n: {{type: {n}}}\n{extra}")
}

const ROWS_OF_O: &str = "INSERT INTO o VALUES ('7'); INSERT INTO d(a, n) VALUES (5, '7')";
const RETYPE_REBUILD: &str = "narrowing,table-rebuild";

/// A plan that does not write a column's default does not evaluate it, whatever it
/// does to the table: a rebuild of another table, a rebuild of its own table, an
/// in-place column beside it (#3598).
#[test]
fn a_default_the_plan_leaves_is_not_evaluated_by_the_rehearsal_or_at_apply() {
    let base = || {
        [
            ("main.d.yml", d_yaml(FAILS_AFTER_A_WRITE, "text")),
            ("main.o.yml", o_yaml("text", "")),
        ]
    };
    for (tag, changed) in [
        (
            "default-left-other-rebuilt",
            [
                ("main.d.yml", d_yaml(FAILS_AFTER_A_WRITE, "text")),
                ("main.o.yml", o_yaml("integer", "")),
            ],
        ),
        (
            "default-left-own-rebuilt",
            [
                ("main.d.yml", d_yaml(FAILS_AFTER_A_WRITE, "integer")),
                ("main.o.yml", o_yaml("text", "")),
            ],
        ),
        (
            "default-left-in-place",
            [
                ("main.d.yml", d_yaml(FAILS_AFTER_A_WRITE, "text")),
                ("main.o.yml", o_yaml("text", "  z: {type: integer}\n")),
            ],
        ),
    ] {
        let p = verdict_project(tag, &base(), ROWS_OF_O, &changed);
        let rehearsed = p.pbps(&["plan", "--db", p.db_str()]);
        assert_eq!(
            code(&rehearsed),
            0,
            "{tag}: {}{}",
            stdout(&rehearsed),
            stderr(&rehearsed)
        );
        let done = applied_without_rehearsal(&p, RETYPE_REBUILD);
        assert_eq!(done.code, 0, "{tag}: {}", done.said);
    }
}

/// Negative of the above: a default the plan writes is still asked, and still
/// refused where it fails, with the engine's own words, in the rehearsal and at
/// apply (#3598).
#[test]
fn a_default_the_plan_writes_is_evaluated_and_refused_where_it_fails() {
    let rows = "INSERT INTO o VALUES ('7')";
    let flat = [
        ("main.d.yml", d_yaml("1", "text")),
        ("main.o.yml", o_yaml("text", "")),
    ];
    // A column the plan adds with the default, by a rebuild (SQLite adds no such
    // column in place): the stated edge, a volatile default the plan writes can
    // still refuse.
    let p = verdict_project(
        "default-written-added",
        &flat,
        rows,
        &[
            ("main.d.yml", d_yaml("1", "text")),
            (
                "main.o.yml",
                o_yaml(
                    "integer",
                    &format!("  z: {{type: integer, default: \"{FAILS_AFTER_A_WRITE}\"}}\n"),
                ),
            ),
        ],
    );
    let refused = p.pbps(&["plan", "--db", p.db_str()]);
    assert_ne!(code(&refused), 0);
    let said = format!("{}{}", stdout(&refused), stderr(&refused));
    assert!(
        said.contains("the default of `o.z` cannot be evaluated after the plan: integer overflow"),
        "{said}"
    );
    for (tag, default, words) in [
        (
            "default-written-json",
            "(json('{'))",
            "the default of `d.a` cannot be evaluated after the plan: malformed JSON",
        ),
        (
            "default-written-missing-function",
            "(nosuchfunc(1))",
            "the default of `d.a` cannot be evaluated after the plan: no such function: nosuchfunc",
        ),
    ] {
        let p = verdict_project(
            tag,
            &flat,
            rows,
            &[
                ("main.d.yml", d_yaml(default, "text")),
                ("main.o.yml", o_yaml("text", "")),
            ],
        );
        let refused = p.pbps(&["plan", "--db", p.db_str()]);
        assert_ne!(code(&refused), 0, "{tag}");
        let said = format!("{}{}", stdout(&refused), stderr(&refused));
        assert!(said.contains(words), "{tag}: {said}");
        let done = applied_without_rehearsal(&p, RETYPE_REBUILD);
        refused_at_apply(&done, &[words]);
    }
}

/// `main.n`, a table the plan creates, whose column `a` has `default` (none when
/// empty).
fn n_yaml(default: &str) -> String {
    let default = if default.is_empty() {
        String::new()
    } else {
        format!(", default: \"{default}\"")
    };
    format!("table: main.n\ncolumns:\n  a: {{type: text{default}}}\n")
}

/// An in-place plan evaluates the defaults it writes, as a rebuild's does: a table
/// created with a default that compiles and fails when it runs is refused at
/// apply with the rehearsal's words, and nothing is applied (#3619). Negative: a
/// good expression, a constant and no default are applied.
#[test]
fn an_in_place_apply_refuses_a_created_tables_default_that_fails_when_run() {
    let base = [("main.o.yml", o_yaml("text", ""))];
    let with = |default: &str| {
        [
            ("main.o.yml", o_yaml("text", "")),
            ("main.n.yml", n_yaml(default)),
        ]
    };
    let table_n =
        |p: &SqliteProject| names(&p.db, "SELECT name FROM sqlite_schema WHERE name = 'n'");
    for (tag, default, words) in [
        (
            "created-json",
            "(json('{'))",
            "the default of `n.a` cannot be evaluated after the plan: malformed JSON",
        ),
        (
            "created-overflow",
            "(abs(-9223372036854775808))",
            "the default of `n.a` cannot be evaluated after the plan: integer overflow",
        ),
    ] {
        let p = verdict_project(tag, &base, "", &with(default));
        // The rehearsal says it at plan time, and with it off apply says it.
        let rehearsed = p.pbps(&["plan", "--db", p.db_str()]);
        assert_ne!(code(&rehearsed), 0, "{tag}");
        assert!(
            format!("{}{}", stdout(&rehearsed), stderr(&rehearsed)).contains(words),
            "{tag}"
        );
        let done = applied_without_rehearsal(&p, "");
        refused_at_apply(&done, &[words]);
        assert!(table_n(&p).is_empty(), "{tag}: the table exists");
    }
    // The same beside a stored-type edit, which has its own transaction: the
    // edit is not applied either.
    let edit = |ty: &str| {
        [
            ("main.o.yml", o_yaml(ty, "")),
            ("main.n.yml", n_yaml("(json('{'))")),
        ]
    };
    let p = verdict_project(
        "created-json-beside-edit",
        &[("main.o.yml", o_yaml("varchar(10)", ""))],
        "",
        &edit("varchar(20)"),
    );
    let done = applied_without_rehearsal(&p, "schema-text");
    refused_at_apply(
        &done,
        &["the default of `n.a` cannot be evaluated after the plan: malformed JSON"],
    );
    assert!(table_n(&p).is_empty());
    // Negatives: what evaluates, or has nothing to run, is applied.
    for (tag, default) in [
        ("created-good", "(lower('X'))"),
        ("created-constant", "'abc'"),
        ("created-none", ""),
    ] {
        let p = verdict_project(tag, &base, "", &with(default));
        let done = applied_without_rehearsal(&p, "");
        assert_eq!(done.code, 0, "{tag}: {}", done.said);
        assert_eq!(table_n(&p), ["n"], "{tag}");
    }
}

const NOTHING_APPLIED: &str = "Nothing has been applied — the transaction was rolled back.";

fn refused_at_apply(done: &Applied, words: &[&str]) {
    assert_ne!(done.code, 0, "{}", done.said);
    assert!(
        done.said
            .contains("the plan leaves objects that no longer resolve:"),
        "{}",
        done.said
    );
    for word in words {
        assert!(done.said.contains(word), "{word}: {}", done.said);
    }
    assert!(done.said.contains(NOTHING_APPLIED), "{}", done.said);
    // Facts only: no route is named.
    assert!(!done.said.contains("run `pbps"), "{}", done.said);
    assert_eq!(done.before, done.after, "the stored schema moved");
}

const WIDE_T: [(&str, &str); 3] = [("a", "integer"), ("b", "integer"), ("c", "integer")];
const NARROW_T: [(&str, &str); 2] = [("a", "integer"), ("b", "integer")];

/// The issue's reproduction: an in-place plan with the rehearsal off was applied
/// and left a trigger that failed on its next write.
#[test]
fn an_in_place_plan_with_the_rehearsal_off_that_breaks_a_trigger_is_refused_at_apply() {
    let p = verdict_project(
        "verdict-issue",
        &[("main.t.yml", table_yaml("t", &NARROW_T))],
        "CREATE TRIGGER g AFTER UPDATE ON t BEGIN INSERT INTO t VALUES (new.a + 1, new.b); END; \
         INSERT INTO t VALUES (1, 2)",
        &[("main.t.yml", table_yaml("t", &WIDE_T))],
    );
    // With the rehearsal on, the plan is refused as before, naming the trigger.
    let rehearsed = p.pbps(&["plan", "--db", p.db_str()]);
    assert_ne!(code(&rehearsed), 0);
    assert!(
        stderr(&rehearsed).contains(
            "the trigger `g` on `t` does not compile after the plan: table t has 3 columns but 2 \
             values were supplied"
        ),
        "{}",
        stderr(&rehearsed)
    );
    // The refusal states the facts and offers no way out through the rehearsal
    // switch, which only moves it to apply (DEC-3587.1).
    let said = format!("{}{}", stdout(&rehearsed), stderr(&rehearsed));
    assert!(
        said.contains("apply takes its own check of the end of the plan, whether or not the plan was rehearsed"),
        "{said}"
    );
    assert!(
        !said.contains("--no-rehearse") && !said.contains("rehearse: false"),
        "{said}"
    );
    let done = applied_without_rehearsal(&p, "");
    refused_at_apply(
        &done,
        &[
            "an update of `t` (setting `a`, `b`, `c`, `rowid`, `_rowid_`, `oid`) does not compile \
             after the plan, though it did not fail before it: table t has 3 columns but 2 values \
             were supplied",
        ],
    );
    // The database as it was: the trigger's next write works.
    exec_sqlite(&p.db, "UPDATE t SET a = a");
    assert_eq!(
        names(
            &p.db,
            "SELECT CAST(count(*) AS text) FROM pragma_table_info('t')"
        ),
        ["2"]
    );
}

/// `main.v`, whose definition is `select`.
fn v_yaml(select: &str) -> (&'static str, String) {
    (
        "main.v.yml",
        format!("view: main.v\ndefinition: |-\n  {select}\n"),
    )
}

const A_ONLY: [(&str, &str); 1] = [("a", "integer")];

/// A view that keeps a double-quoted name the plan drops is refused at plan and at
/// apply, as the same view with the name unquoted is (#3187, DEC-3187.1). The
/// engine keeps the view's text through the drop and reads the word as a string
/// from then on, so that the view selected the string `b` and every later check
/// of the database passed.
#[test]
fn a_view_that_keeps_a_quoted_name_the_plan_drops_is_refused_and_not_turned_into_a_string() {
    let t = |columns: &[(&str, &str)]| ("main.t.yml", table_yaml("t", columns));
    let rows = "INSERT INTO t VALUES (1, 2)";
    let quoted = "SELECT \"b\" FROM t";
    let finding = "the view `v` cannot be selected from after the plan: no such column";
    let p = verdict_project(
        "quoted-view-drop",
        &[t(&NARROW_T), v_yaml(quoted)],
        rows,
        &[t(&A_ONLY), v_yaml(quoted)],
    );
    dropped(&p, "main.t.b");
    // At plan: refused with the finding and no plan file.
    let plan = p.dir.join("quoted.plan.json");
    let out = p.pbps(&["plan", "--db", p.db_str(), "--out", plan.to_str().unwrap()]);
    let said = format!("{}{}", stdout(&out), stderr(&out));
    assert_eq!(code(&out), 2, "{said}");
    assert!(said.contains(finding), "{said}");
    assert!(!said.contains("run `pbps"), "facts only: {said}");
    assert!(!plan.exists(), "a refused plan is not written");
    // At apply, of a plan made with the rehearsal off: refused, rolled back, the
    // column still there and the view still returning the value.
    let done = applied_without_rehearsal(&p, "destructive");
    refused_at_apply(&done, &[finding]);
    assert_eq!(names(&p.db, "SELECT CAST(b AS text) FROM t"), ["2"]);
    assert_eq!(names(&p.db, "SELECT CAST(b AS text) FROM v"), ["2"]);

    // Negative: the unquoted spelling is refused in the engine's words, as before.
    let p = verdict_project(
        "unquoted-view-drop",
        &[t(&NARROW_T), v_yaml("SELECT b FROM t")],
        rows,
        &[t(&A_ONLY), v_yaml("SELECT b FROM t")],
    );
    dropped(&p, "main.t.b");
    let out = p.pbps(&["plan", "--db", p.db_str()]);
    let said = format!("{}{}", stdout(&out), stderr(&out));
    assert_eq!(code(&out), 2, "{said}");
    assert!(
        said.contains("cannot be selected from after the plan: no such column: b\n"),
        "{said}"
    );

    // Negative: a view the plan restates without the dropped name is planned and applied.
    let p = verdict_project(
        "quoted-view-restated",
        &[t(&NARROW_T), v_yaml(quoted)],
        rows,
        &[t(&A_ONLY), v_yaml("SELECT a FROM t")],
    );
    dropped(&p, "main.t.b");
    one_plan(&p, "restated.plan.json", "destructive");
    assert_eq!(names(&p.db, "SELECT CAST(a AS text) FROM v"), ["1"]);
}

/// A double-quoted word that was always a string is no finding and no note: the
/// plan beside it, which does not rewrite the text, is planned and applied.
#[test]
fn a_view_whose_quoted_word_was_always_a_string_is_planned_and_applied_without_a_note() {
    let t = |columns: &[(&str, &str)]| ("main.t.yml", table_yaml("t", columns));
    let string = "SELECT \"zz\" AS k FROM t";
    let p = verdict_project(
        "quoted-string-view",
        &[t(&NARROW_T), v_yaml(string)],
        "INSERT INTO t VALUES (1, 2)",
        &[t(&WIDE_T), v_yaml(string)],
    );
    let (plan, said) = planned(&p, "string.plan.json", &[]);
    assert!(!said.contains("does not resolve"), "{said}");
    let out = apply_saved(&p, &plan, "");
    assert_eq!(code(&out), 0, "{}{}", stdout(&out), stderr(&out));
    assert_eq!(names(&p.db, "SELECT k FROM v"), ["zz"]);
}

/// Negatives of the same plan: the trigger names its columns, the trigger was
/// broken before the plan, the plan mends it, the plan drops it.
#[test]
fn only_what_an_in_place_plan_breaks_is_refused_at_apply() {
    let u = || {
        (
            "main.u.yml",
            table_yaml("u", &[("x", "integer"), ("y", "integer")]),
        )
    };
    let t = |columns: &[(&str, &str)]| ("main.t.yml", table_yaml("t", columns));
    let names_columns = "CREATE TRIGGER g AFTER INSERT ON u BEGIN INSERT INTO t(a, b) VALUES \
                         (new.x, new.y); END";
    let positional = "CREATE TRIGGER g AFTER INSERT ON u BEGIN INSERT INTO t VALUES (new.x, new.y); \
                      END";
    let too_wide = "CREATE TRIGGER g AFTER INSERT ON u BEGIN INSERT INTO t VALUES (new.x, new.y, 0); \
                    END";

    // The trigger names its columns: applied.
    let p = verdict_project(
        "verdict-names",
        &[t(&NARROW_T), u()],
        names_columns,
        &[t(&WIDE_T), u()],
    );
    let done = applied_without_rehearsal(&p, "");
    assert_eq!(done.code, 0, "{}", done.said);
    assert_eq!(
        names(
            &p.db,
            "SELECT CAST(count(*) AS text) FROM pragma_table_info('t')"
        ),
        ["3"]
    );

    // Broken before the plan, and the plan changes something else: applied.
    let z = |columns: &[(&str, &str)]| ("main.z.yml", table_yaml("z", columns));
    let p = verdict_project(
        "verdict-old",
        &[t(&NARROW_T), u(), z(&[("k", "integer")])],
        too_wide,
        &[t(&NARROW_T), u(), z(&[("k", "integer"), ("m", "integer")])],
    );
    let done = applied_without_rehearsal(&p, "");
    assert_eq!(done.code, 0, "{}", done.said);

    // The plan mends it: applied.
    let p = verdict_project(
        "verdict-mends",
        &[t(&NARROW_T), u()],
        too_wide,
        &[t(&WIDE_T), u()],
    );
    let done = applied_without_rehearsal(&p, "");
    assert_eq!(done.code, 0, "{}", done.said);

    // The plan drops the declared trigger that would break: applied.
    let g = (
        "main.g.yml",
        trigger_yaml(
            "g",
            "u",
            "AFTER INSERT ON u BEGIN INSERT INTO t VALUES (new.x, new.y); END",
        ),
    );
    let p = verdict_project(
        "verdict-drops",
        &[t(&NARROW_T), u(), g],
        "",
        &[t(&WIDE_T), u()],
    );
    let done = applied_without_rehearsal(&p, "destructive");
    assert_eq!(done.code, 0, "{}", done.said);

    // An old break and a new one: refused, and only the new one is told.
    let p = verdict_project(
        "verdict-both",
        &[t(&NARROW_T), u(), z(&[("k", "integer")])],
        &format!(
            "CREATE TRIGGER g1 AFTER INSERT ON u BEGIN INSERT INTO z VALUES (1, 2); END; {}",
            positional.replace("TRIGGER g AFTER INSERT", "TRIGGER g2 AFTER UPDATE")
        ),
        &[t(&WIDE_T), u(), z(&[("k", "integer")])],
    );
    let done = applied_without_rehearsal(&p, "");
    refused_at_apply(
        &done,
        &["an update of `u` (setting `x`, `y`, `rowid`, `_rowid_`, `oid`) does not compile"],
    );
    assert!(!done.said.contains("an insert into `u`"), "{}", done.said);
}

/// The kinds of in-place change beyond a column that leave a write failing: each
/// is refused at apply with nothing changed (measured, DEC-3587.1).
#[test]
fn an_in_place_change_that_is_not_a_column_is_judged_at_apply_too() {
    let t =
        |columns: &[(&str, &str)], extra: &str| ("main.t.yml", table_yaml("t", columns) + extra);
    let u = || {
        (
            "main.u.yml",
            table_yaml("u", &[("x", "integer"), ("y", "integer")]),
        )
    };
    let one = [("a", "integer")];

    // A trigger made over a table that does not exist.
    let p = verdict_project(
        "verdict-new-trigger",
        &[t(&one, ""), u()],
        "",
        &[
            t(&one, ""),
            u(),
            (
                "main.g.yml",
                trigger_yaml(
                    "g",
                    "u",
                    "AFTER INSERT ON u BEGIN INSERT INTO nothere VALUES (1); END",
                ),
            ),
        ],
    );
    let done = applied_without_rehearsal(&p, "");
    refused_at_apply(
        &done,
        &[
            "an insert into `u` does not compile after the plan, though it did not fail before it: no such table: main.nothere",
        ],
    );

    // The trigger that served a write into a view is dropped.
    let view = (
        "main.v.yml",
        "view: main.v\ndefinition: |-\n  SELECT a FROM main.t\n".to_owned(),
    );
    let vi = (
        "main.vi.yml",
        trigger_yaml(
            "vi",
            "v",
            "INSTEAD OF INSERT ON v BEGIN INSERT INTO t(a) VALUES (new.a); END",
        ),
    );
    let writes_v = (
        "main.g.yml",
        trigger_yaml(
            "g",
            "u",
            "AFTER INSERT ON u BEGIN INSERT INTO v VALUES (1); END",
        ),
    );
    let p = verdict_project(
        "verdict-drop-trigger",
        &[t(&one, ""), u(), view.clone(), vi, writes_v.clone()],
        "",
        &[t(&one, ""), u(), view.clone(), writes_v],
    );
    let done = applied_without_rehearsal(&p, "destructive");
    refused_at_apply(
        &done,
        &[
            "an insert into `u` does not compile after the plan, though it did not fail before it: cannot modify v because it is a view",
        ],
    );

    // An index a view names is dropped.
    let p = verdict_project(
        "verdict-drop-index",
        &[t(&one, "indexes:\n  ix: {columns: [a]}\n"), u()],
        "CREATE VIEW v AS SELECT a FROM t INDEXED BY ix",
        &[t(&one, ""), u()],
    );
    let done = applied_without_rehearsal(&p, "destructive");
    assert_ne!(done.code, 0, "{}", done.said);
    assert!(done.said.contains("no such index: ix"), "{}", done.said);
    assert_eq!(done.before, done.after, "the stored schema moved");
}

/// An edit of a stored type takes the check too (`Editing`), and what it edits
/// cannot break a trigger that casts or compares the column, or a view that reads
/// it (measured on the bundled library, DEC-3587.1).
#[test]
fn a_stored_type_edit_is_judged_and_breaks_neither_a_trigger_nor_a_view() {
    let t = |ty: &str| ("main.t.yml", table_yaml("t", &[("a", ty)]));
    let u = || {
        (
            "main.u.yml",
            table_yaml("u", &[("x", "integer"), ("y", "integer")]),
        )
    };
    let p = verdict_project(
        "verdict-edit",
        &[t("varchar(10)"), u()],
        "INSERT INTO t VALUES ('hello'); CREATE VIEW v AS SELECT a, upper(a) AS ua FROM t; \
         CREATE TRIGGER g AFTER INSERT ON u WHEN (SELECT count(*) FROM t WHERE a = 'hello' AND \
         CAST(a AS text) = 'hello') > 0 BEGIN UPDATE t SET a = CAST(a AS varchar(5)) || '!'; END",
        &[t("varchar(20)"), u()],
    );
    let done = applied_without_rehearsal(&p, "schema-text");
    assert_eq!(done.code, 0, "{}", done.said);
    assert!(
        done.after.iter().any(|l| l.contains("\"a\" varchar(20)")),
        "{:?}",
        done.after
    );
    exec_sqlite(&p.db, "INSERT INTO u VALUES (1, 2)");
    assert_eq!(names(&p.db, "SELECT a FROM t"), ["hello!"]);
    assert_eq!(names(&p.db, "SELECT ua FROM v"), ["HELLO!"]);
}

/// A statement of the plan that the engine refuses on the data is refused on the
/// copy and again at apply, so the rehearsal's refusal offers no switch either;
/// the copy that cannot be made is the case that keeps one
/// (`pbps_sqlite::rehearsal`'s way out).
#[test]
fn a_statement_the_data_refuses_is_refused_on_the_copy_and_at_apply_without_a_switch() {
    let p = verdict_project(
        "verdict-statement",
        &[("main.t.yml", table_yaml("t", &NARROW_T))],
        "INSERT INTO t VALUES (1, 1), (1, 2)",
        &[(
            "main.t.yml",
            format!(
                "{}indexes:\n  by_a:\n    columns: [a]\n    unique: true\n",
                table_yaml("t", &NARROW_T)
            ),
        )],
    );
    let rehearsed = p.pbps(&["plan", "--db", p.db_str()]);
    let said = format!("{}{}", stdout(&rehearsed), stderr(&rehearsed));
    assert_ne!(code(&rehearsed), 0, "{said}");
    assert!(said.contains("UNIQUE constraint failed"), "{said}");
    assert!(said.contains("apply runs the plan's statements"), "{said}");
    assert!(
        !said.contains("--no-rehearse") && !said.contains("rehearse: false"),
        "{said}"
    );
    // What the data refuses on the copy it refuses at apply: nothing moves.
    let done = applied_without_rehearsal(&p, "constraint");
    assert_ne!(done.code, 0, "{}", done.said);
    assert!(
        done.said.contains("UNIQUE constraint failed"),
        "{}",
        done.said
    );
    assert_eq!(done.before, done.after, "the stored schema moved");
    // Negative: without the duplicate rows the same declaration is applied.
    exec_sqlite(&p.db, "DELETE FROM t WHERE b = 2");
    let ok = applied_without_rehearsal(&p, "constraint");
    assert_eq!(ok.code, 0, "{}", ok.said);
}

/// The stated limit of the apply-time check (DEC-3587.1, DEC-3347.1): it asks
/// with `query_only`, which sees a write and not each trigger of it. Where a
/// write already failed before the plan, a second broken trigger of the same
/// write is told by the rehearsal and not at apply. Pinned as it is, so that
/// a change that closes the limit is seen here and in the DEC.
#[test]
fn a_second_broken_trigger_of_a_write_that_already_failed_is_told_by_the_rehearsal_and_not_at_apply()
 {
    let t = || ("main.t.yml", table_yaml("t", &[("a", "integer")]));
    let p = verdict_project(
        "verdict-limit",
        &[t()],
        "CREATE TRIGGER old AFTER INSERT ON t BEGIN INSERT INTO gone VALUES (1); END",
        &[
            t(),
            (
                "main.fresh.yml",
                trigger_yaml(
                    "fresh",
                    "t",
                    "AFTER INSERT ON t BEGIN INSERT INTO missing VALUES (1); END",
                ),
            ),
        ],
    );
    let rehearsed = p.pbps(&["plan", "--db", p.db_str()]);
    let said = format!("{}{}", stdout(&rehearsed), stderr(&rehearsed));
    assert_ne!(code(&rehearsed), 0, "{said}");
    assert!(
        said.contains("the trigger `fresh` on `t` does not compile after the plan"),
        "{said}"
    );
    let done = applied_without_rehearsal(&p, "");
    assert_eq!(done.code, 0, "{}", done.said);
    assert!(done.after.iter().any(|line| line.contains("fresh")));
    // Negative: where the write did not fail before, apply refuses the same trigger.
    let q = verdict_project(
        "verdict-limit-negative",
        &[t()],
        "",
        &[
            t(),
            (
                "main.fresh.yml",
                trigger_yaml(
                    "fresh",
                    "t",
                    "AFTER INSERT ON t BEGIN INSERT INTO missing VALUES (1); END",
                ),
            ),
        ],
    );
    let refused = applied_without_rehearsal(&q, "");
    refused_at_apply(
        &refused,
        &["an insert into `t` does not compile after the plan, though it did not fail before it"],
    );
}

/// A default that fails on some evaluations and not on others must not make an
/// unrelated plan refused at random: the apply's check compiles and evaluates
/// nothing (DEC-3587.1, round 3 of #3597). Measured before the fix: 14 of 40
/// applies refused, `master` none.
#[test]
fn a_default_that_sometimes_fails_does_not_make_an_unrelated_in_place_plan_refused() {
    let d = (
        "main.d.yml",
        "table: main.d\ncolumns:\n  a: {type: integer, default: \"(abs(CASE WHEN random() > 0 \
         THEN -9223372036854775808 ELSE 1 END))\"}\n"
            .to_owned(),
    );
    let p = verdict_project(
        "verdict-volatile",
        &[("main.t.yml", table_yaml("t", &NARROW_T)), d.clone()],
        "",
        &[("main.t.yml", table_yaml("t", &WIDE_T)), d],
    );
    let (plan, _) = planned(&p, "volatile.plan.json", &["--no-rehearse"]);
    let kept = p.dir.join("volatile.db.keep");
    std::fs::copy(&p.db, &kept).expect("a copy of the file");
    for round in 0..20 {
        std::fs::copy(&kept, &p.db).expect("the file as it was");
        let out = apply_saved(&p, &plan, "");
        assert_eq!(
            code(&out),
            0,
            "round {round}: {}{}",
            stdout(&out),
            stderr(&out)
        );
    }
    // Negative: what does not compile is still refused at apply (a trigger
    // over a missing table: no in-place change can make a default not compile,
    // which names no object).
    let q = verdict_project(
        "verdict-volatile-negative",
        &[("main.t.yml", table_yaml("t", &NARROW_T))],
        "",
        &[
            ("main.t.yml", table_yaml("t", &NARROW_T)),
            (
                "main.g.yml",
                trigger_yaml(
                    "g",
                    "t",
                    "AFTER INSERT ON t BEGIN INSERT INTO nothere VALUES (1); END",
                ),
            ),
        ],
    );
    let done = applied_without_rehearsal(&q, "");
    assert_ne!(done.code, 0, "{}", done.said);
}

/// What the rehearsal said of a plan it refused: no plan file is written.
fn refused_by_the_rehearsal(p: &SqliteProject) -> String {
    let plan = p.dir.join("rehearsal-refused.plan.json");
    let out = p.pbps(&["plan", "--db", p.db_str(), "--out", plan.to_str().unwrap()]);
    let said = format!("{}{}", stdout(&out), stderr(&out));
    assert_ne!(code(&out), 0, "{said}");
    assert!(!plan.exists(), "a refused plan is not written:\n{said}");
    said
}

/// How many entries the ledger holds.
fn ledger_entries(p: &SqliteProject) -> usize {
    let list = p.pbps(&["state", "list", "--db", p.db_str(), "--format", "json"]);
    assert_eq!(code(&list), 0, "{}", stderr(&list));
    let value: serde_json::Value = serde_json::from_slice(&list.stdout).unwrap();
    value["data"]["entries"].as_array().unwrap().len()
}

const ZZ_CHECK: &str = "checks:\n  ck: {expression: \"b <> \\\"zz\\\"\"}\n";
const ZZ_INDEX: &str = "indexes:\n  i: {columns: [a], where: \"b <> \\\"zz\\\"\"}\n";

/// `main.t` with `a`, `b` and `z`, holding `rest`, deployed and committed.
fn with_z(tag: &str, rest: &str) -> SqliteProject {
    let p = built_from(
        tag,
        &[(
            "t",
            "  a: {type: integer}\n  b: {type: text}\n  z: {type: integer}\n",
            rest,
        )],
    );
    exec_sqlite(&p.db, "INSERT INTO t VALUES (1, 2, 'x', 3)");
    committed(&p);
    p
}

/// A plan refused by the rehearsal over a kept `part`: no plan file, no ledger
/// entry, and the words name the table, the part and both texts, as the
/// statements made them (DEC-3323.1). Then the same plan without the rehearsal
/// is written and the apply refuses it in the words it has always used.
fn refused_for_a_rewritten_part(
    p: &SqliteProject,
    allow: &str,
    part: &str,
    before: &str,
    after: &str,
) {
    let entries = ledger_entries(p);
    let file = p.dir.join("rewritten.plan.json");
    let out = p.pbps(&["plan", "--db", p.db_str(), "--out", file.to_str().unwrap()]);
    let said = format!("{}{}", stdout(&out), stderr(&out));
    assert_ne!(code(&out), 0, "{said}");
    assert!(!file.exists(), "{said}");
    assert!(
        said.contains(&format!(
            "after the plan's statements ran on a copy of the database, a part of a table that \
             the plan does not write was changed by them:\n  main.t {part}: before the plan's \
             statements `{before}`, after them `{after}`"
        )),
        "{said}"
    );
    assert!(!said.contains("another session"), "{said}");
    assert_eq!(ledger_entries(p), entries, "a refused plan writes no entry");
    // Without the rehearsal the plan is written, and apply refuses it.
    let done = applied_without_rehearsal(p, allow);
    assert_ne!(done.code, 0, "{}", done.said);
    assert!(
        done.said.contains(&format!(
            "moved while this plan was running, and not because of it:\n  main.t {part} is not \
             as the plan left it"
        )),
        "{}",
        done.said
    );
    assert_eq!(done.before, done.after, "the apply rolled back");
    assert_eq!(
        ledger_entries(p),
        entries + 1,
        "the failed apply is the one entry"
    );
}

/// SQLite writes a double-quoted word that no column binds in single quotes
/// again on every `RENAME COLUMN` and every `DROP COLUMN` of the table, a
/// column the text does not read included, and apply refuses the result as
/// another session's change. The rehearsal refuses the plan before it is
/// written, for a check and for a filtered index predicate, naming both texts
/// (DEC-3323.1). Negatives: a text that follows the rename, the word declared as
/// the engine stores it, and a rename beside no kept text are planned and
/// applied, and the next plan has nothing to say.
#[test]
fn a_plan_whose_statements_rewrite_a_kept_text_is_refused_at_plan() {
    let renamed = "  a: {type: integer}\n  b: {type: text}\n  y: {type: integer}\n";
    let dropped_z = "  a: {type: integer}\n  b: {type: text}\n";
    for (kind, rest, part, before, after) in [
        ("check", ZZ_CHECK, "check `ck`", "b <> \"zz\"", "b <> 'zz'"),
        ("index", ZZ_INDEX, "index `i`", "b <> \"zz\"", "b <> 'zz'"),
    ] {
        let p = with_z(&format!("rewrite-rename-{kind}"), rest);
        declare(&p, &[("t", renamed, rest)], &[("main.t.z", "y")]);
        refused_for_a_rewritten_part(&p, "rename", part, before, after);

        let p = with_z(&format!("rewrite-drop-{kind}"), rest);
        declare(&p, &[("t", dropped_z, rest)], &[]);
        dropped(&p, "main.t.z");
        refused_for_a_rewritten_part(&p, "destructive", part, before, after);
    }

    // Negative: the text follows the rename.
    let p = a_and_b(
        "rewrite-follows",
        "checks:\n  ck: {expression: \"b > 0\"}\n",
    );
    declare(
        &p,
        &[(
            "t",
            "  a: {type: integer}\n  c: {type: text}\n",
            "checks:\n  ck: {expression: \"c > 0\"}\n",
        )],
        &[("main.t.b", "c")],
    );
    one_plan(&p, "follows.plan.json", "rename,constraint");

    // Negative: the word is declared as the engine will store it.
    let p = with_z("rewrite-declared-as-stored", ZZ_CHECK);
    declare(
        &p,
        &[("t", renamed, "checks:\n  ck: {expression: \"b <> 'zz'\"}\n")],
        &[("main.t.z", "y")],
    );
    one_plan(&p, "stored.plan.json", "rename,constraint");

    // Negative: a rename beside no kept text.
    let p = with_z("rewrite-no-text", "");
    declare(&p, &[("t", renamed, "")], &[("main.t.z", "y")]);
    one_plan(&p, "none.plan.json", "rename");
}

/// A kept text spelt unlike its declaration is not a rewrite (DEC-3323.1). The
/// ledger holds the text a plan wrote as it was declared (` b>0 `) where the
/// engine stores it trimmed (`b>0`), so the declared and the stored text of a
/// kept check and a kept predicate differ in spelling alone. A plan that renames
/// another column of the table is planned and applied: the rehearsal compares the
/// stored text before the statements with the stored text after them, and its copy
/// of the database starts with the target's own.
#[test]
fn a_kept_text_spelt_unlike_its_declaration_is_not_a_rewrite() {
    let file = "CREATE TABLE k (b integer, z integer, CONSTRAINT ck CHECK(b>0)); \
                CREATE INDEX i ON k(z) WHERE b>0; INSERT INTO k VALUES (1, 2);";
    let p = adopted("spelt-unlike", file);
    edit_schema(&p, "main.k.yml", "ck: b>0", "ck: \" b>0 \"");
    edit_schema(&p, "main.k.yml", "where: b>0", "where: \" b>0 \"");
    // The spelling is a difference the differ plans a restate for, once.
    let (rc, said, wrote) = plan_db(&p, "restate.plan.json");
    assert_eq!(rc, 0, "{said}");
    assert!(wrote, "{said}");
    let out = apply_saved(
        &p,
        &p.dir.join("restate.plan.json"),
        "destructive,constraint",
    );
    assert_eq!(code(&out), 0, "{}{}", stdout(&out), stderr(&out));
    committed(&p);
    // Declared ` b>0 `, stored `b>0`, and nothing to plan.
    let stored = schema_text(&p.db);
    assert!(
        stored.iter().any(|s| s.contains("CHECK (b>0)"))
            && stored.iter().any(|s| s.contains("WHERE b>0")),
        "{stored:?}"
    );
    let (rc, said, wrote) = plan_db(&p, "empty.plan.json");
    assert_eq!(rc, 0, "{said}");
    assert!(said.contains("No changes."), "{said}");
    assert!(!wrote || !said.contains("changed by them"), "{said}");
    // Another column is renamed: planned and applied, texts untouched.
    let renamed = p.pbps(&["rename", "main.k.z", "y"]);
    assert_eq!(code(&renamed), 0, "{}", stderr(&renamed));
    // `rename` writes the new name into the declarations.
    let (rc, said, wrote) = plan_db(&p, "rename.plan.json");
    assert_eq!(rc, 0, "{said}");
    assert!(wrote, "{said}");
    assert!(!said.contains("was changed by them"), "{said}");
    let out = apply_saved(&p, &p.dir.join("rename.plan.json"), "rename");
    assert_eq!(code(&out), 0, "{}{}", stdout(&out), stderr(&out));
    let stored = schema_text(&p.db);
    assert!(
        stored.iter().any(|s| s.contains("CHECK (b>0)"))
            && stored.iter().any(|s| s.contains("WHERE b>0")),
        "{stored:?}"
    );
}

// A recording that leaves out what the database does not hold records only the
// `depends_on` edges its own objects bind (#3341). The table's annotation names
// a view, which SQLite admits as an owner and a target alike, so the refusal the
// next plan gave on PostgreSQL ("unknown dependency owner") reproduces on a file.
const ANNOTATED_VIEW: &str = "view: main.a\ndefinition: SELECT 1 AS n\n";
const ANNOTATED_TABLE: &str = "table: main.t\ndepends_on: [\"module::main.a\"]\n\
    columns:\n  id: {type: integer, nullable: false}\nprimary_key: [id]\n";

/// The project of the annotation, its identities recorded and committed, over
/// a database file that holds `held`.
fn annotated(tag: &str, held: &str) -> SqliteProject {
    let p = SqliteProject::new(tag);
    p.write_schema("main.a.yml", ANNOTATED_VIEW);
    p.write_schema("main.t.yml", ANNOTATED_TABLE);
    assert_eq!(code(&p.pbps(&["plan"])), 0);
    std::fs::File::create(&p.db).unwrap();
    if !held.is_empty() {
        exec_sqlite(&p.db, held);
    }
    p
}

/// How many edges ledger entry `id` records.
fn recorded_edges_of(p: &SqliteProject, id: &str) -> usize {
    let shown = p.pbps(&["state", "show", id, "--db", p.db_str()]);
    assert_eq!(code(&shown), 0, "{}", stderr(&shown));
    stdout(&shown).matches("        owner:").count()
}

/// How many edges the first entry, the one the recording wrote, records.
fn recorded_edges(p: &SqliteProject) -> usize {
    recorded_edges_of(p, "1")
}

const BOTH_HELD: &str = "CREATE TABLE t (id INTEGER NOT NULL, PRIMARY KEY (id)); \
                         CREATE VIEW a AS SELECT 1 AS n;";

#[test]
fn a_recording_of_a_database_without_the_objects_records_no_edge_to_them() {
    for (tag, args) in [
        (
            "edges-baseline",
            &["baseline", "--reason", "empty database"][..],
        ),
        ("edges-snapshot", &["snapshot", "--force"][..]),
    ] {
        let p = annotated(tag, "");
        let mut command = args.to_vec();
        command.extend_from_slice(&["--db", p.db_str()]);
        let recorded = p.pbps(&command);
        assert_eq!(code(&recorded), 0, "{tag}: {}", stderr(&recorded));
        assert_eq!(recorded_edges(&p), 0, "{tag}");
        // Said as the tables the recording leaves out are: what, and no advice.
        assert!(
            stderr(&recorded).contains(
                "warning: the declarations hold 1 dependency edge(s) this snapshot cannot bind, \
                 and it does not record them: \
                 table::main.t -> module::main.a"
            ),
            "{tag}: {}",
            stderr(&recorded)
        );
        committed(&p);
        // The files still say it: the plan reads them as declared, creates both,
        // and what it applies leaves nothing to plan.
        let (plan, said) = planned(&p, "create.plan.json", &[]);
        assert!(said.contains("main.a") && said.contains("main.t"), "{said}");
        applies_and_settles(&p, &plan, "");
        assert_eq!(
            recorded_edges_of(&p, "2"),
            1,
            "{tag}: the apply records the annotation once the objects exist"
        );
    }
}

#[test]
fn a_recording_of_a_database_holding_both_objects_still_records_the_edge() {
    for (tag, args) in [
        (
            "edges-held-baseline",
            &["baseline", "--reason", "as it stands"][..],
        ),
        ("edges-held-snapshot", &["snapshot", "--force"][..]),
    ] {
        let p = annotated(tag, BOTH_HELD);
        let mut command = args.to_vec();
        command.extend_from_slice(&["--db", p.db_str()]);
        let recorded = p.pbps(&command);
        assert_eq!(code(&recorded), 0, "{tag}: {}", stderr(&recorded));
        assert_eq!(recorded_edges(&p), 1, "{tag}");
        assert!(
            !stderr(&recorded).contains("dependency edge(s)"),
            "{tag}: {}",
            stderr(&recorded)
        );
        committed(&p);
        let (_, said) = planned(&p, "held.plan.json", &[]);
        assert!(said.contains("No changes"), "{tag}: {said}");
    }
}

/// An annotation with two targets of which the database holds one: the pair it
/// can bind is recorded and the other is not, as the binder judges each pair.
#[test]
fn a_recording_of_a_partly_held_annotation_keeps_the_pair_it_can_bind() {
    let p = SqliteProject::new("edges-partly");
    p.write_schema("main.a.yml", ANNOTATED_VIEW);
    p.write_schema("main.b.yml", "view: main.b\ndefinition: SELECT 2 AS n\n");
    p.write_schema(
        "main.t.yml",
        &ANNOTATED_TABLE.replace("module::main.a\"", "module::main.a\", \"module::main.b\""),
    );
    assert_eq!(code(&p.pbps(&["plan"])), 0);
    std::fs::File::create(&p.db).unwrap();
    exec_sqlite(
        &p.db,
        "CREATE TABLE t (id INTEGER NOT NULL, PRIMARY KEY (id)); \
         CREATE VIEW a AS SELECT 1 AS n;",
    );
    let recorded = p.pbps(&["baseline", "--db", p.db_str(), "--reason", "b is missing"]);
    assert_eq!(code(&recorded), 0, "{}", stderr(&recorded));
    assert_eq!(recorded_edges(&p), 1);
    committed(&p);
    let (plan, said) = planned(&p, "b.plan.json", &[]);
    assert!(said.contains("main.b"), "{said}");
    applies_and_settles(&p, &plan, "");
}

/// The table is held and a part an annotation names is not: the binder says
/// the part is not declared (`MissingPart`), which the next plan refuses as it
/// does an absent object. The part is the owner of the edge, or its target.
#[test]
fn a_recording_leaves_out_an_edge_to_a_part_the_database_lacks() {
    for (key, part, allow) in [
        (
            "check::main.t.ck",
            "checks:\n  ck: \"x > 0\"\n",
            "destructive,constraint,table-rebuild",
        ),
        (
            "index::main.t.ix",
            "indexes:\n  ix: {columns: [x]}\n",
            "destructive,table-rebuild",
        ),
    ] {
        for owner_side in [true, false] {
            for command in [
                &["baseline", "--reason", "part"][..],
                &["snapshot", "--force"][..],
            ] {
                let tag = format!("edges-part-{}-{owner_side}-{}", &key[..5], command[0]);
                let p = SqliteProject::new(&tag);
                p.write_schema("main.a.yml", ANNOTATED_VIEW);
                let columns =
                    "columns:\n  id: {type: integer, nullable: false}\n  x: {type: integer}\n";
                if owner_side {
                    p.write_schema(
                        "main.t.yml",
                        &format!(
                            "table: main.t\ndepends_on:\n  \"{key}\": [\"module::main.a\"]\n{columns}{part}"
                        ),
                    );
                } else {
                    p.write_schema("main.t.yml", &format!("table: main.t\n{columns}{part}"));
                    p.write_schema(
                        "main.v.yml",
                        &format!(
                            "view: main.v\ndepends_on: [\"{key}\"]\ndefinition: SELECT 2 AS n\n"
                        ),
                    );
                }
                assert_eq!(code(&p.pbps(&["plan"])), 0);
                std::fs::File::create(&p.db).unwrap();
                let mut held = String::from(
                    "CREATE TABLE t (id INTEGER NOT NULL, x INTEGER, PRIMARY KEY (id)); \
                     CREATE VIEW a AS SELECT 1 AS n;",
                );
                if !owner_side {
                    held.push_str(" CREATE VIEW v AS SELECT 2 AS n;");
                }
                // The table has its column `x`; what the database lacks is the part.
                exec_sqlite(&p.db, &held);
                let mut args = command.to_vec();
                args.extend_from_slice(&["--db", p.db_str()]);
                let recorded = p.pbps(&args);
                assert_eq!(code(&recorded), 0, "{tag}: {}", stderr(&recorded));
                assert_eq!(recorded_edges(&p), 0, "{tag}");
                assert!(
                    stderr(&recorded).contains(key),
                    "{tag}: {}",
                    stderr(&recorded)
                );
                committed(&p);
                // The next plan reads the declarations, which add the part.
                let (plan, said) = planned(&p, "part.plan.json", &[]);
                assert!(!said.contains("No changes"), "{tag}: {said}");
                applies_and_settles(&p, &plan, allow);
            }
        }
    }
}

/// An edge that is defective as declared is not recorded either: recorded, it
/// kept refusing `plan --db` after the declarations were fixed, until the next
/// baseline (measured). `plan --db` names the declarations' own defect without
/// the record, and once it is fixed nothing stale refuses it.
#[test]
fn a_recording_does_not_keep_an_edge_defective_as_declared() {
    let plain =
        "table: main.t\ncolumns:\n  id: {type: integer, nullable: false}\nprimary_key: [id]\n";
    let p = SqliteProject::new("edges-declared-defect");
    p.write_schema("main.t.yml", plain);
    assert_eq!(code(&p.pbps(&["plan"])), 0);
    p.write_schema(
        "main.t.yml",
        &plain.replace("columns:", "depends_on: [\"table::main.t\"]\ncolumns:"),
    );
    std::fs::File::create(&p.db).unwrap();
    exec_sqlite(
        &p.db,
        "CREATE TABLE t (id INTEGER NOT NULL, PRIMARY KEY (id));",
    );
    let recorded = p.pbps(&["baseline", "--db", p.db_str(), "--reason", "self"]);
    assert_eq!(code(&recorded), 0, "{}", stderr(&recorded));
    assert_eq!(recorded_edges(&p), 0);
    assert!(
        stderr(&recorded).contains(
            "warning: the declarations hold 1 dependency edge(s) this snapshot cannot bind, \
             and it does not record them: table::main.t -> table::main.t"
        ),
        "{}",
        stderr(&recorded)
    );
    committed(&p);
    let refused = p.pbps(&["plan", "--db", p.db_str()]);
    assert_eq!(code(&refused), 1);
    assert!(
        stderr(&refused).contains("the dependency owner lists itself: table::main.t"),
        "{}",
        stderr(&refused)
    );
    // The declarations are fixed: nothing recorded refuses the next plan.
    p.write_schema("main.t.yml", plain);
    p.pbps(&["plan"]);
    committed(&p);
    let (_, said) = planned(&p, "fixed.plan.json", &[]);
    assert!(said.contains("No changes"), "{said}");
}
