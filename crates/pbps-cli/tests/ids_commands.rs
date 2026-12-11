//! `pbps ids fmt | resolve` and the identity tree against real projects and
//! real git (#2600).

use pbps_model::ids_tree::{self, Placement};
use pbps_model::{IdsFile, Tombstone};
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

/// The project directory, and the root of the git repository around it (the
/// same directory unless the project lives in a subdirectory).
struct Project(PathBuf, PathBuf);

impl Project {
    fn new() -> Self {
        Self::in_subdirectory("")
    }
    fn in_subdirectory(sub: &str) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "pbps-ids-cmd-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let dir = root.join(sub);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir, root)
    }
    fn write(&self, rel: &str, text: &str) {
        let path = self.0.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    fn read(&self, rel: &str) -> String {
        std::fs::read_to_string(self.0.join(rel)).unwrap()
    }
    fn has(&self, rel: &str) -> bool {
        self.0.join(rel).exists()
    }
    fn pbps(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_pbps"))
            .args(args)
            .current_dir(&self.0)
            .output()
            .unwrap()
    }
    fn git(&self, args: &[&str]) -> Output {
        Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .current_dir(&self.1)
            .output()
            .unwrap()
    }
    fn git_ok(&self, args: &[&str]) {
        let out = self.git(args);
        assert!(out.status.success(), "git {args:?}: {}", text(&out));
    }
}
impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.1);
    }
}

fn text(out: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

const CUSTOMER: &str = "table: dbo.customer\ncolumns:\n  customer_id: {type: int}\n  email: {type: text}\n  full_name: {type: text}\n";

/// The identities of the project below: a table with a tombstoned column, a
/// dropped table, a role, a type and an extension.
fn identities() -> IdsFile {
    let uid = |s: &str| s.parse().unwrap();
    let tomb = |was: &str| Tombstone {
        was: was.into(),
        dropped_at: "2026-08-30".into(),
        reason: "REG-1".into(),
        operator: "leon".into(),
        require: None,
    };
    let mut ids = IdsFile::default();
    ids.tables
        .insert(uid("t_aaaaaa"), "dbo.customer".parse().unwrap());
    for (u, n) in [
        ("c_aaaaa1", "customer_id"),
        ("c_aaaaa2", "full_name"),
        ("c_aaaaa4", "email"),
    ] {
        ids.columns
            .insert(uid(u), format!("dbo.customer.{n}").parse().unwrap());
    }
    ids.tombstones
        .insert(uid("c_aaaaa3"), tomb("dbo.customer.national_id"));
    ids.tombstones.insert(uid("t_dddddd"), tomb("dbo.legacy"));
    ids.roles.insert(uid("r_aaaaaa"), "app_reader".into());
    ids.types
        .insert(uid("y_aaaaaa"), "dbo.status".parse().unwrap());
    ids.extensions.insert(uid("e_aaaaaa"), "pgcrypto".into());
    ids
}

/// The project's declarations, with no identity tree yet.
fn fresh_in(sub: &str) -> Project {
    let p = Project::in_subdirectory(sub);
    p.write("pbps.yml", "# the project\ndialect: postgres\n");
    p.write("schema/dbo/customer.yml", CUSTOMER);
    p.write("schema/roles/app_reader.yaml", "role: app_reader\n");
    p.write(
        "schema/types/status.yml",
        "enum: dbo.status\nvalues: [new, done]\n",
    );
    p.write(
        "schema/extensions/pgcrypto.yml",
        "extension: pgcrypto\nschema: public\nversion: \"1.3\"\n",
    );
    p
}

/// The tree `pbps` writes for [`identities`]: each object at the path its
/// declaration mirrors, the table's columns in YAML order, and the dropped
/// table aside under its last name and uid.
fn tree_files() -> std::collections::BTreeMap<String, String> {
    let uid = |s: &str| s.parse().unwrap();
    let placement = Placement {
        paths: [
            ("t_aaaaaa", "dbo/customer.json"),
            ("r_aaaaaa", "roles/app_reader.json"),
            ("y_aaaaaa", "types/status.json"),
            ("e_aaaaaa", "extensions/pgcrypto.json"),
            ("t_dddddd", "dbo.legacy.t_dddddd.json"),
        ]
        .into_iter()
        .map(|(u, rel)| (uid(u), rel.to_owned()))
        .collect(),
        order: [(
            uid("t_aaaaaa"),
            ["c_aaaaa1", "c_aaaaa4", "c_aaaaa2"].map(uid).to_vec(),
        )]
        .into(),
        ..Default::default()
    };
    ids_tree::split(&identities(), &placement).unwrap()
}

fn tree_of(p: &Project) -> std::collections::BTreeMap<String, String> {
    pbps_load::read_ids_tree(&p.0.join(".pbps/ids")).unwrap()
}

fn assert_ok(out: &Output) {
    assert!(out.status.success(), "{}", text(out));
}

fn assert_refused(out: &Output, needle: &str) {
    assert!(!out.status.success(), "unexpected success: {}", text(out));
    assert!(
        text(out).contains(needle),
        "{needle:?} not in: {}",
        text(out)
    );
}

// -------------------------------------------------------------------- fmt ---

fn with_tree() -> Project {
    with_tree_in("")
}

fn with_tree_in(sub: &str) -> Project {
    let p = fresh_in(sub);
    for (rel, text) in tree_files() {
        p.write(&format!(".pbps/ids/{rel}"), &text);
    }
    p
}

#[test]
fn fmt_check_lists_a_hand_edited_file_and_fmt_restores_the_canonical_bytes() {
    let p = with_tree();
    let canonical = p.read(".pbps/ids/dbo/customer.json");
    assert_ok(&p.pbps(&["ids", "fmt", "--check"]));
    let edited = canonical.replace("\n\n    \"c_aaaaa2\"", "\n    \"c_aaaaa2\"");
    assert_ne!(edited, canonical);
    p.write(".pbps/ids/dbo/customer.json", &edited);
    let check = p.pbps(&["ids", "fmt", "--check"]);
    assert_refused(&check, "customer.json");
    assert_eq!(
        p.read(".pbps/ids/dbo/customer.json"),
        edited,
        "--check must not write"
    );
    assert_ok(&p.pbps(&["ids", "fmt"]));
    assert_eq!(p.read(".pbps/ids/dbo/customer.json"), canonical);
    assert_ok(&p.pbps(&["ids", "fmt", "--check"]));
}

#[test]
fn fmt_refuses_a_malformed_file_and_rewrites_none() {
    let p = with_tree();
    let canonical = p.read(".pbps/ids/dbo/customer.json");
    let edited = canonical.replace("\n\n    \"c_aaaaa2\"", "\n    \"c_aaaaa2\"");
    p.write(".pbps/ids/dbo/customer.json", &edited);
    p.write(".pbps/ids/types/status.json", "{ not json");
    assert_refused(&p.pbps(&["ids", "fmt"]), "status.json");
    assert_eq!(p.read(".pbps/ids/dbo/customer.json"), edited);
    assert_refused(&p.pbps(&["ids", "fmt", "--check"]), "status.json");
}

// ---------------------------------------------------------------- resolve ---

/// A project in git where two branches renamed the same column differently.
/// The merge is left in progress: the YAML and the identity file both conflict.
fn conflicted() -> Project {
    conflicted_in("")
}

fn conflicted_in(sub: &str) -> Project {
    let p = with_tree_in(sub);
    if !sub.is_empty() {
        // Another project at the repository root keeps a file at the very same
        // relative path: a bare path in an index lookup would read it instead.
        let other = p
            .read(".pbps/ids/dbo/customer.json")
            .replace("t_aaaaaa", "t_bbbbbb");
        std::fs::create_dir_all(p.1.join(".pbps/ids/dbo")).unwrap();
        std::fs::write(p.1.join(".pbps/ids/dbo/customer.json"), other).unwrap();
    }
    p.git_ok(&["init", "-q", "-b", "main"]);
    p.git_ok(&["add", "-A"]);
    p.git_ok(&["commit", "-q", "-m", "base"]);
    let rename = |branch: &str, to: &str| {
        p.git_ok(&["checkout", "-q", "-b", branch, "main"]);
        p.write(
            "schema/dbo/customer.yml",
            &CUSTOMER.replace("full_name", to),
        );
        let ids = p
            .read(".pbps/ids/dbo/customer.json")
            .replace("\"full_name\"", &format!("\"{to}\""));
        p.write(".pbps/ids/dbo/customer.json", &ids);
        p.git_ok(&["commit", "-q", "-am", branch]);
    };
    rename("ours", "name");
    rename("theirs", "display_name");
    p.git_ok(&["checkout", "-q", "ours"]);
    let merge = p.git(&["merge", "theirs"]);
    assert!(!merge.status.success(), "{}", text(&merge));
    let unmerged = text(&p.git(&["ls-files", "-u"]));
    assert!(
        unmerged.contains(".pbps/ids/dbo/customer.json"),
        "{unmerged}"
    );
    p
}

#[test]
fn resolve_refuses_while_a_declaration_still_has_conflict_markers() {
    let p = conflicted();
    assert!(p.read("schema/dbo/customer.yml").contains("<<<<<<<"));
    let before = p.read(".pbps/ids/dbo/customer.json");
    assert_refused(&p.pbps(&["ids", "resolve"]), "conflict markers");
    assert_eq!(p.read(".pbps/ids/dbo/customer.json"), before);
}

#[test]
fn resolve_takes_the_name_the_resolved_yaml_declares_and_stages_nothing() {
    let p = conflicted();
    p.write(
        "schema/dbo/customer.yml",
        &CUSTOMER.replace("full_name", "display_name"),
    );
    let out = p.pbps(&["ids", "resolve"]);
    assert_ok(&out);
    let ids = p.read(".pbps/ids/dbo/customer.json");
    assert!(
        !ids.contains("<<<<<<<") && ids.contains("\"c_aaaaa2\": \"display_name\""),
        "{ids}"
    );
    // Canonical bytes, and the conflict is still the user's to stage.
    assert_ok(&p.pbps(&["ids", "fmt", "--check"]));
    let unmerged = text(&p.git(&["ls-files", "-u"]));
    assert!(
        unmerged.contains(".pbps/ids/dbo/customer.json"),
        "still unstaged: {unmerged}"
    );
    p.git_ok(&["add", "-A"]);
    assert_ok(&p.pbps(&["ids", "resolve"]));
}

#[test]
fn resolve_refuses_a_name_the_yaml_does_not_decide_and_writes_nothing() {
    let p = conflicted();
    p.write(
        "schema/dbo/customer.yml",
        &CUSTOMER.replace("full_name", "title"),
    );
    let before = p.read(".pbps/ids/dbo/customer.json");
    let out = p.pbps(&["ids", "resolve"]);
    assert_refused(&out, "c_aaaaa2");
    let said = text(&out);
    assert!(
        said.contains("\"name\"") && said.contains("\"display_name\""),
        "{said}"
    );
    assert!(said.contains("pbps rename"), "{said}");
    assert_eq!(p.read(".pbps/ids/dbo/customer.json"), before);
}

#[test]
fn resolve_reports_what_the_validator_still_finds_after_the_merge() {
    let p = conflicted();
    // A declaration no identity file covers is `plan`'s to mint; resolve still
    // merges what it can and says so, rather than staying silent.
    p.write(
        "schema/dbo/customer.yml",
        &CUSTOMER.replace("full_name", "display_name"),
    );
    p.write(
        "schema/dbo/extra.yml",
        "table: dbo.extra\ncolumns:\n  id: {type: int}\n",
    );
    let out = p.pbps(&["ids", "resolve"]);
    assert_refused(&out, "ids.yaml-without-ids");
    assert!(
        p.read(".pbps/ids/dbo/customer.json")
            .contains("\"display_name\"")
    );
}

#[test]
fn resolve_with_nothing_unmerged_checks_the_tree_and_succeeds() {
    let p = with_tree();
    p.git_ok(&["init", "-q", "-b", "main"]);
    let out = p.pbps(&["ids", "resolve"]);
    assert_ok(&out);
    assert!(text(&out).contains("no unmerged"), "{}", text(&out));
}

// ----------------------------------------------------- the tree is read ---

#[test]
fn plan_and_validate_read_the_tree_instead_of_reading_no_identities() {
    let p = with_tree();
    let out = p.pbps(&["validate"]);
    assert_ok(&out);
    // The uids the tree holds, not an empty mapping about to mint new ones.
    assert!(
        text(&out).contains("1 table uid(s), 3 column uid(s)"),
        "{}",
        text(&out)
    );
    assert_ok(&p.pbps(&["plan", "--check"]));
    // `doctor` must not call a project with a tree a fresh one.
    let doctor = text(&p.pbps(&["doctor"]));
    assert!(!doctor.contains("mints one"), "{doctor}");
}

#[test]
fn a_project_with_no_tree_validates_as_a_fresh_project() {
    let p = Project::new();
    p.write("pbps.yml", "dialect: postgres\n");
    p.write("schema/dbo/customer.yml", CUSTOMER);
    let out = p.pbps(&["validate"]);
    assert_ok(&out);
    assert!(
        text(&out).contains("No identity file yet"),
        "{}",
        text(&out)
    );
    // An empty identity directory is no tree either.
    std::fs::create_dir_all(p.0.join(".pbps/ids")).unwrap();
    let out = p.pbps(&["validate"]);
    assert_ok(&out);
    assert!(
        text(&out).contains("No identity file yet"),
        "{}",
        text(&out)
    );
}

/// The single identity file is no longer read (#3406). Left in a project with
/// no tree, it is an unrelated file: `validate` reads the project as a fresh
/// one, `plan` mints a tree of its own, and neither reads, refuses over or
/// changes the file.
#[test]
fn a_leftover_single_identity_file_is_neither_read_nor_refused() {
    let p = fresh_in("");
    let leftover = serde_json::to_string_pretty(&identities()).unwrap() + "\n";
    p.write("schema.ids.json", &leftover);
    let out = p.pbps(&["validate"]);
    assert_ok(&out);
    assert!(
        text(&out).contains("No identity file yet"),
        "{}",
        text(&out)
    );
    assert_ok(&p.pbps(&["plan", "--no-dev"]));
    let minted = ids_tree::assemble(&tree_of(&p)).unwrap();
    let customer = "dbo.customer".parse().unwrap();
    assert!(minted.table_uid(&customer).is_some());
    assert_ne!(
        minted.table_uid(&customer),
        identities().table_uid(&customer),
        "the file's uids were not read"
    );
    assert_eq!(p.read("schema.ids.json"), leftover);
}

/// `plan --no-dev --since <rev> --format json`: its exit code and the codes of
/// its findings.
fn plan_codes_since(p: &Project, rev: &str) -> (Option<i32>, Vec<String>) {
    let out = p.pbps(&["plan", "--no-dev", "--since", rev, "--format", "json"]);
    let v: serde_json::Value =
        serde_json::from_slice(&out.stdout).unwrap_or_else(|e| panic!("{e}: {}", text(&out)));
    let codes = v["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["id"].as_str().unwrap().to_owned())
        .collect();
    (out.status.code(), codes)
}

fn commit_all(p: &Project, message: &str) {
    p.git_ok(&["add", "-A"]);
    p.git_ok(&["commit", "-q", "-m", message]);
}

/// A revision that keeps its identities only in a `schema.ids.json` records
/// none, as far as pbps reads (#3406): the file is never read, and `plan` says
/// the baseline has no identities instead of planning as if it were real.
/// Without the warning the rename recorded since reads as a new table, exit 0.
#[test]
fn a_revision_with_identities_only_in_a_single_file_is_said_to_hold_none() {
    let p = Project::new();
    p.write("pbps.yml", "dialect: postgres\n");
    p.write("schema/dbo/customer.yml", CUSTOMER);
    assert_ok(&p.pbps(&["plan", "--no-dev"]));
    let tree = tree_of(&p);
    let ids = ids_tree::assemble(&tree).unwrap();
    std::fs::remove_dir_all(p.0.join(".pbps")).unwrap();
    let single = serde_json::to_string_pretty(&ids).unwrap() + "\n";
    p.write("schema.ids.json", &single);
    p.git_ok(&["init", "-q", "-b", "main"]);
    commit_all(&p, "single file");
    for (rel, text) in &tree {
        p.write(&format!(".pbps/ids/{rel}"), text);
    }
    p.write(
        "schema/dbo/customer.yml",
        &CUSTOMER.replace("full_name", "display_name"),
    );
    assert_ok(&p.pbps(&["rename", "dbo.customer.full_name", "display_name"]));
    let (code, codes) = plan_codes_since(&p, "HEAD");
    assert_eq!(code, Some(0), "{codes:?}");
    assert!(
        codes.iter().any(|c| c == "baseline.no-identities"),
        "{codes:?}"
    );
    assert!(!codes.iter().any(|c| c == "baseline.empty"), "{codes:?}");
    assert_eq!(p.read("schema.ids.json"), single);
    // The human form says it on stderr too.
    let human = p.pbps(&["plan", "--no-dev", "--since", "HEAD"]);
    assert_ok(&human);
    assert!(
        String::from_utf8_lossy(&human.stderr).contains("records no identity"),
        "{}",
        text(&human)
    );

    // Negative: the same history with the tree committed reads it, and the
    // rename is followed with no warning.
    commit_all(&p, "tree");
    p.write(
        "schema/dbo/customer.yml",
        &CUSTOMER.replace("full_name", "shown_name"),
    );
    assert_ok(&p.pbps(&["rename", "dbo.customer.display_name", "shown_name"]));
    let (code, codes) = plan_codes_since(&p, "HEAD");
    assert_eq!(code, Some(0), "{codes:?}");
    assert!(
        !codes.iter().any(|c| c.starts_with("baseline.")),
        "{codes:?}"
    );
}

/// YAML committed before the first `plan` is the same baseline, and the
/// ordinary first use: warned, not refused.
#[test]
fn a_revision_committed_before_its_first_plan_is_said_to_hold_no_identities() {
    let p = Project::new();
    p.write("pbps.yml", "dialect: postgres\n");
    p.write("schema/dbo/customer.yml", CUSTOMER);
    p.git_ok(&["init", "-q", "-b", "main"]);
    commit_all(&p, "yaml");
    let (code, codes) = plan_codes_since(&p, "HEAD");
    assert_eq!(code, Some(0), "{codes:?}");
    assert!(
        codes.iter().any(|c| c == "baseline.no-identities"),
        "{codes:?}"
    );
    assert!(p.has(".pbps/ids"), "the first plan still writes the tree");
}

/// Negatives: an unborn `HEAD` and a revision that declares nothing are the
/// empty baseline, and not this one: there are no identities to lose.
#[test]
fn an_unborn_head_or_a_revision_declaring_nothing_is_not_said_to_hold_no_identities() {
    let p = Project::new();
    p.write("pbps.yml", "dialect: postgres\n");
    p.write("schema/dbo/customer.yml", CUSTOMER);
    p.git_ok(&["init", "-q", "-b", "main"]);
    let (code, codes) = plan_codes_since(&p, "HEAD");
    assert_eq!(code, Some(0), "{codes:?}");
    assert!(codes.iter().any(|c| c == "baseline.empty"), "{codes:?}");
    assert!(
        !codes.iter().any(|c| c == "baseline.no-identities"),
        "{codes:?}"
    );

    let q = Project::new();
    q.write("pbps.yml", "dialect: postgres\n");
    q.git_ok(&["init", "-q", "-b", "main"]);
    commit_all(&q, "config only");
    q.write("schema/dbo/customer.yml", CUSTOMER);
    let (code, codes) = plan_codes_since(&q, "HEAD");
    assert_eq!(code, Some(0), "{codes:?}");
    // No object at all: the empty baseline already says everything is new.
    assert!(codes.iter().any(|c| c == "baseline.empty"), "{codes:?}");
    assert!(
        !codes.iter().any(|c| c == "baseline.no-identities"),
        "{codes:?}"
    );
}

/// `pbps ids migrate` is gone (#3406): it is an unknown subcommand, and
/// nothing is read or written.
#[test]
fn ids_migrate_is_an_unknown_subcommand() {
    let p = fresh_in("");
    p.write(
        "schema.ids.json",
        &(serde_json::to_string_pretty(&identities()).unwrap() + "\n"),
    );
    let out = p.pbps(&["ids", "migrate"]);
    assert_eq!(out.status.code(), Some(2), "{}", text(&out));
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("unrecognized subcommand 'migrate'"),
        "{}",
        text(&out)
    );
    assert!(!p.has(".pbps"));
    assert_eq!(p.read("pbps.yml"), "# the project\ndialect: postgres\n");
    // Negative: the subcommands that remain are recognised.
    assert!(
        !String::from_utf8_lossy(&p.pbps(&["ids", "fmt", "--check"]).stderr)
            .contains("unrecognized subcommand")
    );
}

#[test]
fn a_revision_is_read_from_its_tree() {
    let p = with_tree();
    p.git_ok(&["init", "-q", "-b", "main"]);
    p.git_ok(&["add", "-A"]);
    p.git_ok(&["commit", "-q", "-m", "with a tree"]);
    assert_ok(&p.pbps(&["validate", "--since", "HEAD"]));
    // The baseline's identities are the tree's, not none: against itself, a
    // plan changes nothing. Against an empty mapping every table would be new.
    let out = p.pbps(&[
        "plan", "--no-dev", "--since", "HEAD", "--check", "--format", "json",
    ]);
    assert_ok(&out);
    let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["data"]["changes"], 0, "{report}");
}

// ------------------------------------------------- the write side of plan ---

#[test]
fn a_first_plan_writes_the_tree_and_a_second_plan_leaves_it_alone() {
    let p = Project::new();
    p.write("pbps.yml", "dialect: postgres\n");
    p.write("schema/dbo/customer.yml", CUSTOMER);
    assert_ok(&p.pbps(&["plan", "--no-dev"]));
    let file = p.read(".pbps/ids/dbo/customer.json");
    assert!(file.contains("\"table\": \"dbo.customer\""), "{file}");
    // The tree is all it writes: `pbps.yml` is the user's.
    assert_eq!(p.read("pbps.yml"), "dialect: postgres\n");
    let before = tree_of(&p);
    assert_ok(&p.pbps(&["plan", "--no-dev"]));
    assert_eq!(tree_of(&p), before);
    assert_ok(&p.pbps(&["validate"]));
}

#[test]
fn a_new_column_in_the_middle_changes_only_its_own_file() {
    let p = with_tree();
    let before = tree_of(&p);
    p.write(
        "schema/dbo/customer.yml",
        &CUSTOMER.replace(
            "  email: {type: text}\n",
            "  email: {type: text}\n  phone: {type: text}\n",
        ),
    );
    assert_ok(&p.pbps(&["plan", "--no-dev"]));
    let after = tree_of(&p);
    for (rel, text) in &before {
        if rel != "dbo/customer.json" {
            assert_eq!(&after[rel], text, "{rel} must not change");
        }
    }
    let file = &after["dbo/customer.json"];
    let at = |name: &str| file.find(&format!("\": \"{name}\"")).unwrap();
    assert!(
        at("email") < at("phone") && at("phone") < at("full_name"),
        "{file}"
    );
}

#[test]
fn plan_check_names_an_identity_file_that_differs_from_its_declaration_only_in_case() {
    let p = with_tree();
    // What a checkout looks like after a case-only rename made on a filesystem
    // that ignores case, with only the declaration's rename recorded.
    std::fs::rename(
        p.0.join("schema/dbo/customer.yml"),
        p.0.join("schema/dbo/Customer.yml"),
    )
    .unwrap();
    if p.0.join("schema/dbo/customer.yml").exists() {
        // This directory ignores case: the two spellings are one file, and
        // `pbps plan` mends it here, so there is nothing more to say.
        return;
    }
    let check = p.pbps(&["plan", "--check"]);
    assert_refused(&check, "out of date");
    assert_refused(
        &check,
        "`dbo/customer.json` and `dbo/Customer.json` differ only in case",
    );
    assert_refused(&check, "git rm -r -q --cached");
    // Negative: any other move is told as before, with no word about case.
    std::fs::rename(
        p.0.join("schema/dbo/Customer.yml"),
        p.0.join("schema/dbo/client.yml"),
    )
    .unwrap();
    let check = p.pbps(&["plan", "--check"]);
    assert_refused(&check, "out of date");
    assert!(
        !text(&check).contains("differ only in case"),
        "{}",
        text(&check)
    );
}

#[test]
fn moving_a_declaration_file_moves_its_identity_file_and_plan_check_sees_it_first() {
    let p = with_tree();
    let before = tree_of(&p);
    std::fs::create_dir_all(p.0.join("schema/sales")).unwrap();
    std::fs::rename(
        p.0.join("schema/dbo/customer.yml"),
        p.0.join("schema/sales/client.yml"),
    )
    .unwrap();
    // The mapping is unchanged; only the declaration moved. The tree is stale
    // all the same, and `--check` writes nothing.
    let check = p.pbps(&["plan", "--check"]);
    assert_refused(&check, "out of date");
    assert_eq!(tree_of(&p), before);
    assert_ok(&p.pbps(&["plan", "--no-dev"]));
    let after = tree_of(&p);
    assert!(!after.contains_key("dbo/customer.json"), "{after:?}");
    assert_eq!(after["sales/client.json"], before["dbo/customer.json"]);
    for (rel, text) in &before {
        if rel != "dbo/customer.json" {
            assert_eq!(&after[rel], text, "{rel} must not change");
        }
    }
    // Settled: nothing is stale, and the project validates.
    assert_ok(&p.pbps(&["plan", "--check"]));
    assert_ok(&p.pbps(&["validate"]));
}

#[test]
fn a_dropped_table_sends_its_file_aside_when_a_new_table_takes_its_path() {
    let p = with_tree();
    // `dbo.customer` is dropped with its reason, and a new table is declared in
    // the very file the old one had.
    std::fs::remove_file(p.0.join("schema/dbo/customer.yml")).unwrap();
    assert_ok(&p.pbps(&["drop-table", "dbo.customer", "--reason", "retired"]));
    assert_ok(&p.pbps(&["plan", "--no-dev"]));
    assert!(tree_of(&p)["dbo/customer.json"].contains("\"dropped\""));
    p.write(
        "schema/dbo/customer.yml",
        "table: dbo.client\ncolumns:\n  id: {type: int}\n",
    );
    assert_ok(&p.pbps(&["plan", "--no-dev"]));
    let after = tree_of(&p);
    assert!(
        after["dbo/customer.json"].contains("\"dbo.client\""),
        "{after:?}"
    );
    let aside = after
        .iter()
        .find(|(rel, _)| rel.starts_with("dbo.customer.t_") && rel.ends_with(".json"))
        .unwrap_or_else(|| panic!("no file was sent aside: {:?}", after.keys()));
    assert!(aside.1.contains("\"dropped\""));
    assert_ok(&p.pbps(&["validate"]));
    assert_ok(&p.pbps(&["plan", "--check"]));
}

#[test]
fn validate_reports_an_identity_file_whose_declaration_is_gone_as_an_orphan() {
    let p = with_tree();
    std::fs::remove_file(p.0.join("schema/dbo/customer.yml")).unwrap();
    let out = p.pbps(&["validate", "--format", "json"]);
    assert!(!out.status.success(), "{}", text(&out));
    assert!(text(&out).contains("ids.orphan"), "{}", text(&out));
    // The same project, declaration restored, is clean.
    p.write("schema/dbo/customer.yml", CUSTOMER);
    assert_ok(&p.pbps(&["validate"]));
}

// ------------------------------------- history that is not a directory ---

/// A commit whose `.pbps/ids` is not a tree, made through git's index so the
/// working tree keeps its valid one.
fn revision_with_ids_object(kind: &str) -> Project {
    let p = with_tree();
    p.git_ok(&["init", "-q", "-b", "main"]);
    p.git_ok(&["add", "-A"]);
    p.git_ok(&["commit", "-q", "-m", "good"]);
    let sha = |out: Output| String::from_utf8(out.stdout).unwrap().trim().to_owned();
    let head = sha(p.git(&["rev-parse", "HEAD"]));
    p.write("blob.txt", "../elsewhere\n");
    let blob = sha(p.git(&["hash-object", "-w", "blob.txt"]));
    p.git_ok(&["rm", "-r", "-q", "--cached", ".pbps/ids"]);
    let (mode, oid) = match kind {
        "symlink" => ("120000", blob),
        "file" => ("100644", blob),
        "gitlink" => ("160000", head),
        other => panic!("{other}"),
    };
    p.git_ok(&[
        "update-index",
        "--add",
        "--cacheinfo",
        &format!("{mode},{oid},.pbps/ids"),
    ]);
    p.git_ok(&["commit", "-q", "-m", "bad"]);
    p
}

#[test]
fn a_revision_whose_ids_dir_is_a_symlink_a_file_or_a_submodule_is_refused_never_empty() {
    for kind in ["symlink", "file", "gitlink"] {
        let p = revision_with_ids_object(kind);
        let out = p.pbps(&["validate", "--since", "HEAD"]);
        assert_refused(&out, ".pbps/ids");
        // Refused, not read as a baseline with no identities.
        assert!(
            text(&out).contains("is not a directory of identity files"),
            "{kind}: {}",
            text(&out)
        );
        // The revision before it is the same project and reads.
        assert_ok(&p.pbps(&["validate", "--since", "HEAD~1"]));
    }
}

// ------------------------------------- outputs inside the identity tree ---

#[test]
fn no_output_may_be_written_inside_the_identity_tree_existing_or_not() {
    let p = with_tree();
    let before = tree_of(&p);
    #[cfg(unix)]
    std::os::unix::fs::symlink(".pbps/ids", p.0.join("alias")).unwrap();
    // The alias exists only where the symlink above could be made.
    let targets: Vec<&str> = [".pbps/ids/x.json", ".pbps/ids/sub/y.json"]
        .into_iter()
        .chain(cfg!(unix).then_some("alias/z.json"))
        .collect();
    for target in targets {
        for args in [
            vec!["plan", "--no-dev", "--out", target],
            vec!["plan", "--no-dev", "--sql", target],
            vec!["docs", "--out", target],
            vec!["bootstrap", "--sql", target],
        ] {
            let out = p.pbps(&args);
            assert_refused(&out, "inside the identity tree");
            assert_eq!(tree_of(&p), before, "{args:?} wrote into the tree");
        }
    }
    // Beside the tree is fine.
    assert_ok(&p.pbps(&["plan", "--no-dev", "--out", "plan.json"]));
}

// ------------------------------------------- a project below the repo root ---

#[test]
fn resolve_reads_its_own_projects_stages_when_the_project_is_in_a_subdirectory() {
    let p = conflicted_in("apps/db");
    let neighbour = std::fs::read_to_string(p.1.join(".pbps/ids/dbo/customer.json")).unwrap();
    p.write(
        "schema/dbo/customer.yml",
        &CUSTOMER.replace("full_name", "display_name"),
    );
    assert_ok(&p.pbps(&["ids", "resolve"]));
    let ids = p.read(".pbps/ids/dbo/customer.json");
    assert!(ids.contains("\"c_aaaaa2\": \"display_name\""), "{ids}");
    // The project at the repository root was neither read nor touched.
    let after = std::fs::read_to_string(p.1.join(".pbps/ids/dbo/customer.json")).unwrap();
    assert_eq!(after, neighbour);
}

#[test]
fn since_sees_the_tree_of_a_revision_when_the_project_is_in_a_subdirectory() {
    let p = with_tree_in("apps/db");
    p.git_ok(&["init", "-q", "-b", "main"]);
    p.git_ok(&["add", "-A"]);
    p.git_ok(&["commit", "-q", "-m", "with a tree"]);
    let out = p.pbps(&["validate", "--since", "HEAD"]);
    assert_ok(&out);
    // The tree it found is this project's own, with its uids: the revision's
    // mapping equals the working tree's, so nothing is reported as changed.
    assert!(!text(&out).contains("changed"), "{}", text(&out));
}

#[test]
fn plan_relocates_an_identity_file_into_a_directory_named_like_it() {
    // `dbo/customer.json` is a file; the declaration moves to
    // `dbo/customer.json/customer.yml`, whose identity file is
    // `dbo/customer.json/customer.json`: the old file must make room.
    let p = with_tree();
    p.git_ok(&["init", "-q", "-b", "main"]);
    p.git_ok(&["add", "-A"]);
    p.git_ok(&["commit", "-q", "-m", "with a tree"]);
    let before = p.read("schema/dbo/customer.yml");
    std::fs::create_dir_all(p.0.join("schema/dbo/customer.json")).unwrap();
    std::fs::rename(
        p.0.join("schema/dbo/customer.yml"),
        p.0.join("schema/dbo/customer.json/customer.yml"),
    )
    .unwrap();
    let uid_before = p.read(".pbps/ids/dbo/customer.json");
    assert_ok(&p.pbps(&["plan", "--no-dev", "--since", "HEAD"]));
    assert_eq!(
        p.read(".pbps/ids/dbo/customer.json/customer.json"),
        uid_before
    );
    assert!(p.0.join(".pbps/ids/dbo/customer.json").is_dir());
    assert_eq!(p.read("schema/dbo/customer.json/customer.yml"), before);
    // Nothing was left beside the tree, and the next plan has nothing to move.
    let leftovers: Vec<_> = std::fs::read_dir(p.0.join(".pbps/ids/dbo"))
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(leftovers, ["customer.json"]);
    assert_ok(&p.pbps(&["plan", "--no-dev", "--since", "HEAD", "--check"]));
    // And back again.
    std::fs::rename(
        p.0.join("schema/dbo/customer.json/customer.yml"),
        p.0.join("schema/dbo/customer.yml"),
    )
    .unwrap();
    std::fs::remove_dir(p.0.join("schema/dbo/customer.json")).unwrap();
    assert_ok(&p.pbps(&["plan", "--no-dev", "--since", "HEAD"]));
    assert_eq!(p.read(".pbps/ids/dbo/customer.json"), uid_before);
    assert!(p.0.join(".pbps/ids/dbo/customer.json").is_file());
}

#[test]
fn a_file_and_a_directory_at_one_identity_path_are_named_before_anything_is_written() {
    let p = with_tree();
    // `a.yml` mirrors to `a.json`; `a.json/b.yml` to `a.json/b.json`.
    std::fs::rename(
        p.0.join("schema/dbo/customer.yml"),
        p.0.join("schema/a.yml"),
    )
    .unwrap();
    p.write(
        "schema/a.json/b.yml",
        "table: dbo.extra\ncolumns:\n  id: {type: int}\n",
    );
    let before = tree_of(&p);
    for args in [&["plan"][..], &["plan", "--check"][..], &["validate"][..]] {
        let out = p.pbps(args);
        assert!(!out.status.success(), "{args:?}: {}", text(&out));
        let shown = text(&out);
        for needle in ["a.json", "a.json/b.json"] {
            assert!(shown.contains(needle), "{args:?} {needle}: {shown}");
        }
    }
    assert_eq!(tree_of(&p), before, "nothing was written");
    // No aside is left behind.
    // (Its name carries a digest, so look for any transient entry.)
    let transient: Vec<_> = std::fs::read_dir(p.0.join(".pbps/ids"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with(".pbps-"))
        .collect();
    assert!(transient.is_empty(), "{transient:?}");
}

#[test]
fn the_identity_layout_refusal_is_one_json_envelope_for_plan_and_plan_check() {
    let p = with_tree();
    // A clean tree still prints an ordinary report (negative case).
    let clean = p.pbps(&["plan", "--check", "--format", "json"]);
    assert_ok(&clean);
    let report: serde_json::Value = serde_json::from_slice(&clean.stdout).unwrap();
    assert!(
        !report.to_string().contains("identity.unwritable"),
        "{report}"
    );
    // `a.yml` mirrors to `a.json`; `a.json/b.yml` to `a.json/b.json`.
    std::fs::rename(
        p.0.join("schema/dbo/customer.yml"),
        p.0.join("schema/a.yml"),
    )
    .unwrap();
    p.write(
        "schema/a.json/b.yml",
        "table: dbo.extra\ncolumns:\n  id: {type: int}\n",
    );
    for args in [
        &["plan", "--format", "json"][..],
        &["plan", "--check", "--format", "json"][..],
    ] {
        let out = p.pbps(args);
        assert!(!out.status.success(), "{args:?}");
        let envelope: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
            panic!("{args:?}: stdout is not one envelope ({e}): {}", text(&out))
        });
        let shown = envelope.to_string();
        assert!(shown.contains("identity.unwritable"), "{args:?}: {shown}");
        assert!(shown.contains("a.json/b.json"), "{args:?}: {shown}");
    }
}

// Unix only: the read-only checkout is made with permission bits, which
// Windows directories do not have.
#[cfg(unix)]
#[test]
fn plan_check_succeeds_on_a_read_only_checkout_with_an_empty_identity_directory() {
    use std::os::unix::fs::PermissionsExt;
    let p = Project::new();
    p.write("pbps.yml", "dialect: postgres\nids_dir: .pbps/ids\n");
    std::fs::create_dir_all(p.0.join("schema")).unwrap();
    let ids = p.0.join(".pbps/ids");
    std::fs::create_dir_all(&ids).unwrap();
    std::fs::set_permissions(&ids, std::fs::Permissions::from_mode(0o555)).unwrap();
    if std::fs::write(ids.join(".probe"), "x").is_ok() {
        let _ = std::fs::remove_file(ids.join(".probe"));
        return; // an account that ignores permissions
    }
    let before = tree_of(&p);
    let out = p.pbps(&["plan", "--check"]);
    std::fs::set_permissions(&ids, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_ok(&out);
    assert_eq!(tree_of(&p), before);
    assert_eq!(
        std::fs::read_dir(&ids).unwrap().count(),
        0,
        "nothing written"
    );
}

#[test]
fn resolve_refuses_a_conflicted_entry_that_is_not_a_json_file() {
    use std::io::Write as _;
    let p = conflicted();
    p.write("schema/dbo/customer.yml", CUSTOMER);
    // Two stages of one blob under a name that is not an identity file's, valid
    // identity JSON though it is: the same refusal as every other reader.
    let blob = String::from_utf8(
        p.git(&["hash-object", "-w", ".pbps/ids/dbo/customer.json"])
            .stdout,
    )
    .unwrap()
    .trim()
    .to_owned();
    let mut index = Command::new("git")
        .args(["update-index", "--index-info"])
        .current_dir(&p.0)
        .stdin(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let path = ".pbps/ids/dbo/customer.json.aside";
    index
        .stdin
        .take()
        .unwrap()
        .write_all(format!("100644 {blob} 2\t{path}\n100644 {blob} 3\t{path}\n").as_bytes())
        .unwrap();
    assert!(index.wait().unwrap().success());
    let out = p.pbps(&["ids", "resolve"]);
    assert_refused(&out, "customer.json.aside");
    assert!(
        text(&out).contains("a regular .json file"),
        "{}",
        text(&out)
    );
}

#[test]
fn resolve_prunes_the_directories_a_removal_emptied() {
    use std::io::Write as _;
    let p = conflicted();
    p.write(
        "schema/dbo/customer.yml",
        &CUSTOMER.replace("full_name", "display_name"),
    );
    // A file one side deleted and the other left alone is deleted; its
    // directories go with it.
    let gone = ".pbps/ids/gone/deeper/status.json";
    p.write(gone, &p.read(".pbps/ids/types/status.json"));
    let blob = String::from_utf8(p.git(&["hash-object", "-w", gone]).stdout)
        .unwrap()
        .trim()
        .to_owned();
    let mut index = Command::new("git")
        .args(["update-index", "--index-info"])
        .current_dir(&p.0)
        .stdin(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    index
        .stdin
        .take()
        .unwrap()
        .write_all(format!("100644 {blob} 1\t{gone}\n100644 {blob} 3\t{gone}\n").as_bytes())
        .unwrap();
    assert!(index.wait().unwrap().success());
    let out = p.pbps(&["ids", "resolve"]);
    assert!(text(&out).contains("removed"), "{}", text(&out));
    assert!(!p.0.join(".pbps/ids/gone").exists(), "{}", text(&out));
    // Directories that still hold something stay.
    assert!(p.0.join(".pbps/ids/dbo").is_dir());
}

// ------------------------------------------------- the mirror at the limit ---

/// A declaration whose own name is `stem.len() + 4` bytes. Linux accepts a
/// 255-byte name, and `Project` lives in the temp directory, so no path limit
/// is in play. Windows is skipped (`MAX_PATH` passes in a 255-char name, and
/// the rule's unit there is UTF-16, pinned in the model).
#[cfg(unix)]
fn long_declaration_project(stem_len: usize) -> (Project, String) {
    let p = Project::new();
    p.write("pbps.yml", "dialect: postgres\n");
    let yaml = format!("schema/dbo/{}.yml", "x".repeat(stem_len));
    p.write(&yaml, CUSTOMER);
    (p, yaml)
}

#[cfg(unix)]
#[test]
fn a_declaration_whose_identity_file_name_would_pass_255_bytes_is_refused_before_anything_is_written()
 {
    // 251 + ".yml" = 255 bytes: a valid declaration; its mirror is 256.
    let (p, yaml) = long_declaration_project(251);
    // The code is what scripts match on; the human text carries the facts.
    assert_refused(
        &p.pbps(&["validate", "--format", "json"]),
        "ids.name-too-long",
    );
    let out = p.pbps(&["validate"]);
    assert_refused(&out, "256 bytes");
    let shown = text(&out);
    assert!(shown.contains(&yaml), "{shown}");
    assert!(shown.contains("256 bytes"), "{shown}");
    assert!(shown.contains("limit of 255"), "{shown}");
    assert!(
        shown.contains("shorten the declaration's file name by at least 1"),
        "{shown}"
    );
    // The writing commands stop with the same facts and leave the tree absent.
    for args in [&["plan", "--no-dev"][..], &["plan", "--check"][..]] {
        let out = p.pbps(args);
        assert_refused(&out, "256 bytes, over the limit of 255");
        assert!(
            text(&out).contains("shorten the declaration's file name by at least 1"),
            "{args:?}: {}",
            text(&out)
        );
        assert!(!p.has(".pbps"), "{args:?} wrote under .pbps");
    }
}

#[cfg(unix)]
#[test]
fn a_declaration_whose_identity_file_name_is_exactly_255_bytes_plans_writes_and_reads_back() {
    // 250 + ".yml" = 254-byte declaration, 255-byte identity file: the longest
    // name that fits.
    let (p, _) = long_declaration_project(250);
    assert_ok(&p.pbps(&["plan", "--no-dev"]));
    let name = format!("dbo/{}.json", "x".repeat(250));
    assert_eq!(name.rsplit('/').next().unwrap().len(), 255);
    let ids_file = p.read(&format!(".pbps/ids/{name}"));
    assert!(
        ids_file.contains("\"table\": \"dbo.customer\""),
        "{ids_file}"
    );
    assert_ok(&p.pbps(&["validate"]));
    // And it reads back: a second plan leaves the tree as it is.
    let before = tree_of(&p);
    assert_ok(&p.pbps(&["plan", "--no-dev"]));
    assert_eq!(tree_of(&p), before);
}

// ------------------------------------------------- a linked parent (#2804) ---

/// Makes `.pbps` a symbolic link to a directory outside the project (the
/// project is a subdirectory of the repository root, so `outside` is not in
/// it). A `.pbps` that exists is moved there with its files. Returns the
/// directory the link points at.
#[cfg(unix)]
fn link_ids_parent(p: &Project) -> PathBuf {
    let target = p.1.join("outside/pbps-dir");
    std::fs::create_dir_all(target.parent().unwrap()).unwrap();
    let here = p.0.join(".pbps");
    if here.exists() {
        std::fs::rename(&here, &target).unwrap();
    } else {
        std::fs::create_dir(&target).unwrap();
    }
    std::os::unix::fs::symlink(&target, &here).unwrap();
    target
}

#[cfg(unix)]
const LINK_REFUSAL: &str = "/proj/.pbps` is a symbolic link";

#[cfg(unix)]
#[test]
fn a_first_plan_refuses_a_linked_identity_parent_and_changes_nothing() {
    // The negative (an ordinary `.pbps`) is
    // `a_first_plan_writes_the_tree_and_a_second_plan_leaves_it_alone`.
    let p = fresh_in("proj");
    let outside = link_ids_parent(&p);
    let config = p.read("pbps.yml");
    assert_refused(&p.pbps(&["plan", "--no-dev"]), LINK_REFUSAL);
    assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0);
    assert_eq!(p.read("pbps.yml"), config);
}

#[cfg(unix)]
#[test]
fn a_first_plan_refuses_a_linked_parent_reached_after_a_missing_part_and_dot_dot() {
    // `create_dir_all` makes `a`, and `a/..` is then the project, where `.pbps`
    // is a link.
    let p = fresh_in("proj");
    p.write("pbps.yml", "dialect: postgres\nids_dir: a/../.pbps/ids\n");
    let outside = link_ids_parent(&p);
    let config = p.read("pbps.yml");
    assert_refused(
        &p.pbps(&["plan", "--no-dev"]),
        "/proj/a/../.pbps` is a symbolic link",
    );
    assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0);
    assert!(!p.has("a"), "the refusal creates no directory");
    assert_eq!(p.read("pbps.yml"), config);
    // Negative: with an ordinary `.pbps` the same `ids_dir` is written.
    let q = fresh_in("proj");
    q.write("pbps.yml", "dialect: postgres\nids_dir: a/../.pbps/ids\n");
    std::fs::create_dir(q.0.join(".pbps")).unwrap();
    assert_ok(&q.pbps(&["plan", "--no-dev"]));
    assert!(q.has(".pbps/ids/dbo/customer.json"));
}

#[cfg(unix)]
#[test]
fn fmt_refuses_a_linked_identity_parent_but_check_still_reads() {
    // The negative is `fmt_check_lists_a_hand_edited_file_and_fmt_restores_the_canonical_bytes`.
    let p = with_tree_in("proj");
    let canonical = p.read(".pbps/ids/dbo/customer.json");
    let edited = canonical.replace("\n\n    \"c_aaaaa2\"", "\n    \"c_aaaaa2\"");
    p.write(".pbps/ids/dbo/customer.json", &edited);
    let outside = link_ids_parent(&p);
    assert_refused(&p.pbps(&["ids", "fmt"]), LINK_REFUSAL);
    assert_eq!(
        std::fs::read_to_string(outside.join("ids/dbo/customer.json")).unwrap(),
        edited,
        "the file behind the link keeps its bytes"
    );
    // `--check` writes nothing and keeps reading as before: it lists the file.
    let check = p.pbps(&["ids", "fmt", "--check"]);
    assert_refused(&check, "customer.json");
    assert!(!text(&check).contains("symbolic link"), "{}", text(&check));
}

#[cfg(unix)]
#[test]
fn resolve_refuses_a_linked_identity_parent_and_changes_nothing() {
    // The negative is `resolve_takes_the_name_the_resolved_yaml_declares_and_stages_nothing`.
    let p = conflicted_in("proj");
    p.write(
        "schema/dbo/customer.yml",
        &CUSTOMER.replace("full_name", "display_name"),
    );
    let outside = link_ids_parent(&p);
    let before = std::fs::read_to_string(outside.join("ids/dbo/customer.json")).unwrap();
    assert_refused(&p.pbps(&["ids", "resolve"]), LINK_REFUSAL);
    assert_eq!(
        std::fs::read_to_string(outside.join("ids/dbo/customer.json")).unwrap(),
        before,
        "the file behind the link keeps its bytes"
    );
}

#[cfg(unix)]
#[test]
fn a_relative_project_path_with_an_absolute_ids_dir_inside_it_is_inspected_for_links() {
    // The root is the relative `proj`; `ids_dir` is the absolute path of the
    // tree inside it. Compared by spelling these are two unrelated paths.
    let p = fresh_in("proj");
    let absolute = p.0.join(".pbps/ids");
    p.write(
        "pbps.yml",
        &format!("dialect: postgres\nids_dir: '{}'\n", absolute.display()),
    );
    let outside = link_ids_parent(&p);
    let run = |dir: &PathBuf| {
        Command::new(env!("CARGO_BIN_EXE_pbps"))
            .args(["--project", "proj", "plan", "--no-dev"])
            .current_dir(dir)
            .output()
            .unwrap()
    };
    assert_refused(&run(&p.1), LINK_REFUSAL);
    assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0);
    assert!(!p.has(".pbps/ids"));
    // Negative: with a real `.pbps` the same invocation writes the tree.
    std::fs::remove_file(p.0.join(".pbps")).unwrap();
    std::fs::create_dir(p.0.join(".pbps")).unwrap();
    assert_ok(&run(&p.1));
    assert!(p.has(".pbps/ids/dbo/customer.json"));
    assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0);
}

#[cfg(unix)]
#[test]
fn a_link_outside_the_project_on_the_way_to_a_relative_ids_dir_is_followed() {
    // `ids_dir: ../shared/ids` leaves the project, and `shared` is a link. The
    // link is not below the project, so it is the user's own layout.
    let p = fresh_in("proj");
    p.write("pbps.yml", "dialect: postgres\nids_dir: ../shared/ids\n");
    let real = p.1.join("real-shared");
    std::fs::create_dir(&real).unwrap();
    std::os::unix::fs::symlink(&real, p.1.join("shared")).unwrap();
    assert_ok(&p.pbps(&["plan", "--no-dev"]));
    assert!(real.join("ids/dbo/customer.json").is_file());
    // Negative: a link inside the project on a `..` detour is still refused.
    let q = fresh_in("proj");
    q.write("pbps.yml", "dialect: postgres\nids_dir: a/../.pbps/ids\n");
    std::fs::create_dir(q.0.join("a")).unwrap();
    let outside = link_ids_parent(&q);
    assert_refused(
        &q.pbps(&["plan", "--no-dev"]),
        "/proj/a/../.pbps` is a symbolic link",
    );
    assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0);
}

// ------------------------------------------ spellings one file system joins ---

/// `dbo/é.yml` precomposed (NFC) beside `dbo/é.yaml` decomposed (NFD): two
/// declarations on every file system, since the extensions differ, whose
/// identity files `dbo/é.json` are one file where names are normalised.
/// `validate` reports the pair, and `plan` refuses it before writing anything,
/// on every disk: no probe answers normalisation (SPEC 5.6).
#[test]
fn two_declarations_that_differ_only_in_unicode_normalisation_are_refused_before_any_write() {
    let p = Project::new();
    p.write("pbps.yml", "dialect: postgres\n");
    let table = |name: &str| format!("table: dbo.{name}\ncolumns:\n  id: {{type: int}}\n");
    p.write("schema/dbo/\u{e9}.yml", &table("a"));
    p.write("schema/dbo/e\u{301}.yaml", &table("b"));
    // A disk that decomposes the names it stores (HFS+) reads both stems back
    // in one spelling: the two then mirror to one identity path exactly.
    let stems: std::collections::BTreeSet<String> = std::fs::read_dir(p.0.join("schema/dbo"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .map(|name| name.rsplit_once('.').unwrap().0.to_owned())
        .collect();
    let (code, refusal) = if stems.len() == 1 {
        ("ids.path-collision", "which are one file here")
    } else {
        (
            "ids.normalization-collision",
            "differ in Unicode normalisation",
        )
    };
    let json = p.pbps(&["validate", "--format", "json"]);
    assert_refused(&json, code);
    assert!(
        !text(&json).contains("ids.case-collision"),
        "{}",
        text(&json)
    );
    let out = p.pbps(&["plan", "--no-dev"]);
    assert_refused(&out, refusal);
    assert_refused(&out, "nothing was written");
    assert!(!p.has(".pbps"), "plan wrote under .pbps: {}", text(&out));

    // Negative: a different letter is a different file everywhere.
    let p = Project::new();
    p.write("pbps.yml", "dialect: postgres\n");
    p.write("schema/dbo/\u{e9}.yml", &table("a"));
    p.write("schema/dbo/e.yml", &table("b"));
    let out = p.pbps(&["validate", "--format", "json"]);
    assert!(!text(&out).contains("collision"), "{}", text(&out));
    assert_ok(&p.pbps(&["plan", "--no-dev"]));
    assert!(p.has(".pbps/ids/dbo/\u{e9}.json") && p.has(".pbps/ids/dbo/e.json"));
}
