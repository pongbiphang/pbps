//! The project itself: creating it, and what its history and snapshots are
//! read as.

use std::process::Command;

use crate::demo::{BIN, Demo, ONE_COLUMN, code, stderr, stdout};
use crate::git_baselines;

#[test]
fn historical_declaration_process_counts_do_not_grow_with_file_count() {
    git_baselines::process_count();
}

#[test]
fn batched_baselines_keep_special_paths_and_historical_config_moves() {
    git_baselines::paths();
}

#[test]
fn broken_historical_objects_never_become_empty_schemas() {
    git_baselines::broken();
}

#[test]
fn init_creates_a_complete_valid_project_without_an_existing_config() {
    let dir = std::env::temp_dir().join(format!("pbps-init-empty-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);

    let o = Command::new(BIN)
        .arg("--project")
        .arg(&dir)
        .args(["init", "--env", "qa-east"])
        .output()
        .unwrap();
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    assert!(dir.join("pbps.yml").is_file());
    assert!(dir.join("schema").is_dir());
    assert!(dir.join(".pbps/ids").is_dir());
    let config = std::fs::read_to_string(dir.join("pbps.yml")).unwrap();
    assert!(config.contains("QA_EAST_CONN"), "{config}");
    assert!(config.contains("config schema 1"), "{config}");

    let validate = Command::new(BIN)
        .arg("--project")
        .arg(&dir)
        .arg("validate")
        .output()
        .unwrap();
    assert_eq!(code(&validate), 0, "{}", stderr(&validate));
    assert!(stdout(&o).contains("Next: `pbps validate`"));
    assert!(
        std::fs::read_dir(&dir).unwrap().all(|entry| !entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".pbps-init-")),
        "the staging directory must not survive a successful init"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// git tracks files, not directories. A project initialized with no
/// declarations used to lose `schema/` on the first clone, and every command
/// then failed on a directory the user had never deleted.
#[test]
fn an_initialized_project_survives_a_clone() {
    let root = std::env::temp_dir().join(format!("pbps-init-clone-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let origin = root.join("origin");

    let o = Command::new(BIN)
        .arg("--project")
        .arg(&origin)
        .args(["init", "--env", "prod"])
        .output()
        .unwrap();
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    assert!(origin.join("schema/.gitkeep").is_file());
    // The listing must name every file init creates, or the preview is not one.
    assert!(stdout(&o).contains(".gitkeep"), "{}", stdout(&o));

    let git = |args: &[&str], cwd: &std::path::Path| {
        let out = Command::new("git")
            .args(args)
            .current_dir(cwd)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {}", stderr(&out));
    };
    git(&["init", "-q"], &origin);
    git(&["config", "user.email", "d@e.f"], &origin);
    git(&["config", "user.name", "demo"], &origin);
    git(&["add", "-A"], &origin);
    git(&["commit", "-qm", "init"], &origin);

    let clone = root.join("clone");
    git(
        &[
            "clone",
            "-q",
            origin.to_str().unwrap(),
            clone.to_str().unwrap(),
        ],
        &root,
    );
    assert!(
        clone.join("schema").is_dir(),
        "the declaration directory did not survive the clone"
    );

    for command in ["validate", "plan"] {
        let o = Command::new(BIN)
            .arg("--project")
            .arg(&clone)
            .arg(command)
            .output()
            .unwrap();
        assert_eq!(code(&o), 0, "{command}: {}", stderr(&o));
    }
    let _ = std::fs::remove_dir_all(&root);
}

/// The file init writes itself cannot be the thing that blocks init.
#[test]
fn init_accepts_a_declaration_directory_holding_only_an_empty_gitkeep() {
    let dir = std::env::temp_dir().join(format!("pbps-init-keep-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("schema")).unwrap();
    std::fs::write(dir.join("schema/.gitkeep"), "").unwrap();

    let o = Command::new(BIN)
        .arg("--project")
        .arg(&dir)
        .args(["init", "--env", "prod"])
        .output()
        .unwrap();
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    assert!(dir.join("pbps.yml").is_file());
    assert!(dir.join("schema/.gitkeep").is_file());
    assert!(
        std::fs::read_dir(&dir).unwrap().all(|entry| !entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".pbps-init-")),
        "the staging directory must not survive a successful init"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// `Project::discover` walks the target's ancestors, so a lexical `..` used to
/// put the project being escaped from on that walk and refuse a sibling.
#[test]
fn init_into_a_sibling_directory_is_not_refused_by_the_project_it_escapes() {
    let root = std::env::temp_dir().join(format!("pbps-init-sibling-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let inside = root.join("a/b");
    std::fs::create_dir_all(&inside).unwrap();

    let o = Command::new(BIN)
        .arg("--project")
        .arg(&inside)
        .args(["init", "--env", "prod"])
        .output()
        .unwrap();
    assert_eq!(code(&o), 0, "{}", stderr(&o));

    let o = Command::new(BIN)
        .args(["--project", "../newproj", "init", "--env", "dev"])
        .current_dir(&inside)
        .output()
        .unwrap();
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    assert!(root.join("a/newproj/pbps.yml").is_file());

    // The guard itself still holds: a directory genuinely under the project is
    // refused.
    let o = Command::new(BIN)
        .args(["--project", "nested", "init", "--env", "dev"])
        .current_dir(&inside)
        .output()
        .unwrap();
    assert_eq!(code(&o), 1, "{}", stdout(&o));
    assert!(stderr(&o).contains("already inside"), "{}", stderr(&o));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn init_refuses_existing_files_without_changing_them() {
    let dir = std::env::temp_dir().join(format!("pbps-init-existing-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("schema")).unwrap();
    // Non-YAML files matter too. A common `.gitkeep` used to pass the initial
    // check, then make the commit fail after staging and leave the staging tree
    // behind.
    let declaration = dir.join("schema/.gitkeep");
    std::fs::write(&declaration, "do not touch me\n").unwrap();

    let o = Command::new(BIN)
        .arg("--project")
        .arg(&dir)
        .arg("init")
        .output()
        .unwrap();
    assert_eq!(code(&o), 1);
    assert!(stderr(&o).contains("will not overwrite"), "{}", stderr(&o));
    assert_eq!(
        std::fs::read_to_string(&declaration).unwrap(),
        "do not touch me\n"
    );
    assert!(!dir.join("pbps.yml").exists());
    assert!(!dir.join(".pbps").exists());
    assert!(
        std::fs::read_dir(&dir).unwrap().all(|entry| !entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".pbps-init-")),
        "a refusal must not leave a staging directory"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn init_from_a_missing_connection_variable_leaves_no_project() {
    let dir = std::env::temp_dir().join(format!("pbps-init-no-conn-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let var = format!("PBPS_INIT_MISSING_{}", std::process::id());

    let o = Command::new(BIN)
        .arg("--project")
        .arg(&dir)
        .args(["init", "--from", "prod", "--url-env", &var])
        .output()
        .unwrap();
    assert_eq!(code(&o), 1);
    let err = stderr(&o);
    assert!(err.contains(&var), "{err}");
    assert!(err.contains("Export it"), "{err}");
    assert!(!dir.join("pbps.yml").exists());
    assert!(!dir.join(".pbps").exists());
    assert!(!dir.join("schema").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

/// The project does not have to be the repo root, and the baseline's git paths
/// have to be right when it is not.
///
/// The regression this pins is platform-shaped: computing the path by
/// canonicalizing and stripping the toplevel prefix works on Linux and fails on
/// Windows, where `canonicalize` returns a `\\?\` verbatim path and the temp
/// directory arrives in 8.3 short form. What reached `git show` was then an
/// absolute path, which resolves to the root tree — and a tree listing parsed
/// as JSON reports "the identity file is malformed", naming nothing that would
/// lead anyone to the path. A nested project exercises the same conversion on
/// every platform.
#[test]
fn a_project_below_the_repo_root_reads_its_own_baseline() {
    let d = Demo::nested("nested", "db/app");
    d.table(ONE_COLUMN);
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();

    // The second plan is the one that has to read the first one's ids file back
    // out of git: an empty baseline would report the table as newly created.
    d.table(
        "table: dbo.t\ncolumns:\n  id: {type: bigint, nullable: false}\n  extra: {type: int}\n",
    );
    let o = d.run(&["plan"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let s = stdout(&o);
    assert!(s.contains("extra"), "{s}");
    assert!(
        !s.to_lowercase().contains("create table"),
        "the baseline was not found; the plan re-creates the table:\n{s}"
    );
}

/// The `--base` snapshot is an artifact handed to the tool like the identity
/// file, and it decodes through the same entry: when it does not decode, serde
/// repeats the unknown field it stopped at, which is the file's own spelling. A
/// line break in it must not start a line of the refusal and an escape sequence
/// must not rewrite the ones before it, in the human refusal and in the finding
/// `--format json` carries (DEC-2032.1, #2070, #2084).
#[test]
fn a_base_snapshot_that_does_not_decode_is_refused_with_its_text_escaped() {
    let d = Demo::new("basescaped");
    d.table(ONE_COLUMN);
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();
    let path = d.dir.join("base.json");
    let base = path.to_str().unwrap();
    let refusal = |snapshot: &serde_json::Value, args: &[&str]| {
        std::fs::write(&path, snapshot.to_string()).unwrap();
        let mut argv = vec!["plan", "--check", "--base", base];
        argv.extend_from_slice(args);
        let o = d.run(&argv);
        assert_eq!(code(&o), 1, "{}", stderr(&o));
        o
    };

    // The field is control-laden: the refusal stays one line with the field shown.
    let field = "x\n\u{1b}[31mred\r\u{202e}";
    let shown = "x\\n\\u{1b}[31mred\\r\\u{202e}";
    let expected = format!(
        "baseline file `{}`: malformed: unknown field `{shown}`",
        path.display()
    );
    let o = refusal(
        &serde_json::json!({"version": pbps_model::state::CURRENT_VERSION, "format_fingerprint": pbps_model::format::STATE.identity(), field: 1}),
        &[],
    );
    let e = stderr(&o);
    let body = e.strip_suffix('\n').unwrap_or(&e);
    assert!(!body.chars().any(char::is_control), "{e:?}");
    assert!(body.starts_with("error: "), "{e:?}");
    assert!(body.contains(&expected), "{e:?}");

    // The JSON envelope escapes control characters itself, so the finding's text
    // decodes to the escaped sentence, with no control character left in it.
    let o = refusal(
        &serde_json::json!({"version": pbps_model::state::CURRENT_VERSION, "format_fingerprint": pbps_model::format::STATE.identity(), field: 1}),
        &["--format", "json"],
    );
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(v["findings"][0]["id"], "baseline.unreadable", "{v}");
    let message = v["findings"][0]["message"].as_str().unwrap();
    assert!(!message.chars().any(char::is_control), "{message:?}");
    assert!(message.contains(&expected), "{message:?}");

    // Negative: a field with nothing to escape is shown as the file spells it.
    let o = refusal(
        &serde_json::json!({"version": pbps_model::state::CURRENT_VERSION, "format_fingerprint": pbps_model::format::STATE.identity(), "extra": 1}),
        &[],
    );
    assert!(
        stderr(&o).contains(&format!(
            "baseline file `{}`: malformed: unknown field `extra`",
            path.display()
        )),
        "{}",
        stderr(&o)
    );

    // Negative: a snapshot that is only unknown to this version is refused by its
    // version and the remedy, as it was, and not as a malformed one.
    let o = refusal(&serde_json::json!({"version": 999}), &[]);
    let e = stderr(&o);
    assert!(
        e.contains(&format!(
            "baseline file `{}`: this is a version 999 state and this build of pbps reads version ",
            path.display()
        )) && e.contains(
            "It was recorded by a newer pbps; upgrade this one rather than reading it partially."
        ),
        "{e}"
    );
    assert!(!e.contains("malformed"), "{e}");
}
