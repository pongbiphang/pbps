//! `pbps fmt <path>...` without a database (#3342, DEC-3342.1).
//!
//! The command reads and writes declaration and identity files and nothing
//! else. The one property every case turns on: a path selects what is
//! written, never what is read.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

const BIN: &str = env!("CARGO_BIN_EXE_pbps");

/// Valid, and not in canonical form: `fmt` rewrites the flow mapping.
fn loose(table: &str) -> String {
    format!("table: dbo.{table}\ncolumns:   {{id: {{type: int, nullable: false}}}}\n")
}

struct Project {
    dir: PathBuf,
}

impl Project {
    fn new() -> Self {
        // One directory per project: the tests run in parallel.
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "pbps-fmt-paths-cli-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("schema")).unwrap();
        std::fs::write(dir.join("pbps.yml"), "dialect: mssql\n").unwrap();
        Self { dir }
    }

    /// A project with a git history, which `plan` needs to record identities.
    fn versioned() -> Self {
        let p = Self::new();
        p.git(&["init", "-q"]);
        p.git(&["config", "user.email", "d@e.f"]);
        p.git(&["config", "user.name", "demo"]);
        p
    }

    fn git(&self, args: &[&str]) {
        let out = Command::new("git")
            .arg("-C")
            .arg(&self.dir)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {}", stderr(&out));
    }

    /// Records the declarations as they are in the identity files, and commits.
    fn record(&self) {
        let o = self.run(&["plan", "--no-input"]);
        assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
        self.git(&["add", "-A"]);
        self.git(&["commit", "-qm", "record"]);
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.join("schema").join(name)
    }

    /// The path as an argument.
    fn arg(&self, name: &str) -> String {
        self.path(name).to_str().unwrap().to_owned()
    }

    fn write(&self, name: &str, text: &str) {
        std::fs::write(self.path(name), text).unwrap();
    }

    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.path(name)).unwrap()
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(BIN)
            .arg("--project")
            .arg(&self.dir)
            .args(args)
            .output()
            .unwrap()
    }

    /// As a user types it in `directory`, with no `--project`.
    fn run_in(&self, directory: &Path, args: &[&str]) -> Output {
        Command::new(BIN)
            .current_dir(directory)
            .args(args)
            .output()
            .unwrap()
    }

    fn json(&self, args: &[&str], exit: i32) -> serde_json::Value {
        let mut args = args.to_vec();
        args.extend(["--format", "json"]);
        report(&self.run(&args), exit)
    }

    /// What a full `fmt` writes for `name`, and what `fmt <name>` writes for it
    /// from the same starting files. Every file is put back between the runs.
    fn full_and_alone(&self, name: &str, files: &[&str]) -> (String, String) {
        let before: Vec<_> = files.iter().map(|f| self.read(f)).collect();
        let o = self.run(&["fmt"]);
        assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
        let full = self.read(name);
        for (file, text) in files.iter().zip(&before) {
            self.write(file, text);
        }
        let o = self.run(&["fmt", &self.arg(name)]);
        assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
        for (file, text) in files.iter().zip(&before) {
            if *file != name {
                assert_eq!(&self.read(file), text, "{file} was not named");
            }
        }
        (full, self.read(name))
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn code(o: &Output) -> i32 {
    o.status.code().unwrap()
}

fn stdout(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

fn report(o: &Output, exit: i32) -> serde_json::Value {
    assert_eq!(code(o), exit, "{}{}", stdout(o), stderr(o));
    serde_json::from_slice(&o.stdout).unwrap_or_else(|e| panic!("{e}: {}", stdout(o)))
}

fn findings(report: &serde_json::Value) -> &[serde_json::Value] {
    report["findings"].as_array().unwrap()
}

fn file_of(finding: &serde_json::Value) -> &Path {
    Path::new(finding["location"]["file"].as_str().unwrap())
}

#[test]
fn fmt_with_a_path_rewrites_only_that_file() {
    let p = Project::new();
    p.write("a.yml", &loose("a"));
    p.write("b.yml", &loose("b"));

    let o = p.run(&["fmt", &p.arg("a.yml")]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    assert_ne!(p.read("a.yml"), loose("a"));
    assert_eq!(p.read("b.yml"), loose("b"));
    assert_eq!(stdout(&o).matches("rewrote").count(), 1, "{}", stdout(&o));

    let o = p.run(&["fmt", "--check", &p.arg("a.yml")]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    // Negative: with no path the whole project is still judged.
    let all = p.json(&["fmt", "--check"], 2);
    assert_eq!(all["data"]["checked"], 2);
    assert_eq!(findings(&all).len(), 1, "{all}");
    assert_eq!(file_of(&findings(&all)[0]), p.path("b.yml"));
}

#[test]
fn a_file_formatted_alone_matches_the_full_run_when_identity_absorbed_its_rename() {
    let p = Project::versioned();
    p.write("t.yml", "table: dbo.t\ncolumns:\n  a: {type: int}\n");
    p.write("u.yml", "table: dbo.u\ncolumns:\n  c: {type: int}\n");
    p.record();
    p.write(
        "t.yml",
        "table: dbo.t\ncolumns:\n  b: {type: int, renamed_from: a}\n",
    );
    p.record();
    // Pending: the identity files do not hold this one yet.
    p.write(
        "u.yml",
        "table: dbo.u\ncolumns:\n  d: {type: int, renamed_from: c}\n",
    );

    let (full, alone) = p.full_and_alone("t.yml", &["t.yml", "u.yml"]);
    assert_eq!(alone, full);
    assert!(!alone.contains("renamed_from"), "{alone}");

    p.write(
        "u.yml",
        "table: dbo.u\ncolumns:\n  d: {type: int, renamed_from: c}\n",
    );
    let (full, alone) = p.full_and_alone("u.yml", &["t.yml", "u.yml"]);
    assert_eq!(alone, full);
    assert!(alone.contains("renamed_from: c"), "{alone}");
}

#[test]
fn a_file_formatted_alone_matches_the_full_run_when_its_rename_source_is_in_another_file() {
    let p = Project::versioned();
    p.write("old.yml", "table: dbo.old\ncolumns:\n  id: {type: int}\n");
    p.record();
    let renamed = "table: dbo.new\nrenamed_from: dbo.old\ncolumns:\n  id: {type: int}\n";
    p.write("old.yml", renamed);
    p.record();
    // The vacated name is declared again, in another file: only that says the
    // annotation is spent (#404).
    p.write(
        "fresh.yml",
        "table: dbo.old\ncolumns:\n  code: {type: int}\n",
    );
    p.record();

    let (full, alone) = p.full_and_alone("old.yml", &["old.yml", "fresh.yml"]);
    assert_eq!(alone, full);
    assert!(!alone.contains("renamed_from"), "{alone}");
}

#[test]
fn a_file_formatted_alone_spells_depends_on_as_the_full_run_does() {
    let escape = r#"object::{"root":{"table":"app.t"},"part":"whole"}"#;
    let view = format!("view: app.v\ndepends_on:   ['{escape}']\ndefinition: SELECT 1\n");
    // With a module `table::app.t` declared elsewhere, the shorthand would read
    // as that module, so the escape has to stay.
    for shadowed in [true, false] {
        let p = Project::new();
        p.write("t.yml", "table: app.t\ncolumns:\n  x: {type: int}\n");
        p.write("v.yml", &view);
        let mut files = vec!["t.yml", "v.yml"];
        if shadowed {
            p.write("m.yml", "view: table::app.t\ndefinition: SELECT 1\n");
            files.push("m.yml");
        }
        let (full, alone) = p.full_and_alone("v.yml", &files);
        assert_eq!(alone, full, "shadowed: {shadowed}");
        assert_eq!(alone.contains("object::"), shadowed, "{alone}");
        assert_eq!(alone.contains("table::app.t"), !shadowed, "{alone}");
    }
}

#[test]
fn a_refused_path_is_named_and_no_named_file_is_rewritten() {
    let p = Project::new();
    p.write("a.yml", &loose("a"));
    std::fs::create_dir(p.path("sub")).unwrap();
    for name in ["README.md", "schema.ids.json", "upper.YML"] {
        p.write(name, &loose("other"));
    }
    std::fs::write(p.dir.join("outside.yml"), loose("outside")).unwrap();
    let at = |relative: &str| p.dir.join(relative).to_str().unwrap().to_owned();

    for (bad, id) in [
        (at("schema/none.yml"), "fmt.path-missing"),
        (at("outside.yml"), "fmt.path-outside"),
        (at("pbps.yml"), "fmt.path-outside"),
        (at("schema/README.md"), "fmt.path-not-declaration"),
        (at("schema/schema.ids.json"), "fmt.path-not-declaration"),
        (at("schema/upper.YML"), "fmt.path-not-declaration"),
        (at("schema/sub"), "fmt.path-directory"),
        (at("schema"), "fmt.path-directory"),
    ] {
        for check in [false, true] {
            let mut args = vec!["fmt", &*bad];
            let good = p.arg("a.yml");
            args.insert(1, &good);
            if check {
                args.push("--check");
            }
            let json = p.json(&args, 1);
            assert_eq!(json["result"], "unanswerable", "{json}");
            assert_eq!(findings(&json).len(), 1, "{json}");
            assert_eq!(findings(&json)[0]["id"], id, "{json}");
            assert_eq!(file_of(&findings(&json)[0]), Path::new(&bad));

            let human = p.run(&args);
            assert_eq!(code(&human), 1, "{}", stderr(&human));
            let message = findings(&json)[0]["message"].as_str().unwrap();
            assert!(stderr(&human).contains(message), "{}", stderr(&human));
            let summary = if check {
                "refused 1 path(s); nothing was checked"
            } else {
                "refused 1 path(s); nothing was written"
            };
            assert!(stderr(&human).contains(summary), "{}", stderr(&human));
            assert!(stdout(&human).is_empty(), "{}", stdout(&human));
            assert_eq!(p.read("a.yml"), loose("a"), "{bad}");
        }
    }

    // What was already gathered travels with a refusal.
    let ids = p.dir.join(".pbps").join("ids");
    std::fs::create_dir_all(&ids).unwrap();
    std::fs::write(ids.join("broken.json"), "broken").unwrap();
    let json = p.json(&["fmt", &at("outside.yml")], 1);
    let found: Vec<_> = findings(&json)
        .iter()
        .map(|f| f["id"].as_str().unwrap())
        .collect();
    assert_eq!(found, ["fmt.path-outside", "identity.unreadable"], "{json}");
    let human = p.run(&["fmt", &at("outside.yml")]);
    assert!(stderr(&human).contains("warning:"), "{}", stderr(&human));
    std::fs::remove_dir_all(&ids).unwrap();

    let two = p.json(&["fmt", &at("outside.yml"), &at("schema/sub")], 1);
    assert_eq!(findings(&two).len(), 2, "{two}");
    assert_eq!(
        std::fs::read_to_string(p.dir.join("outside.yml")).unwrap(),
        loose("outside")
    );
}

#[test]
fn a_refused_path_cannot_forge_a_diagnostic_line() {
    let p = Project::new();
    p.write("a.yml", &loose("a"));
    let forged = "x\nerror: forged\u{1b}[2J.yml";

    let o = p.run_in(&p.dir, &["fmt", forged]);
    assert_eq!(code(&o), 1, "{}", stderr(&o));
    let text = stderr(&o);
    assert!(!text.contains('\u{1b}'), "{text:?}");
    // The refusal and the summary, and nothing the argument wrote.
    assert_eq!(text.lines().count(), 2, "{text:?}");

    let args = ["fmt", forged, "--format", "json"];
    let json = report(&p.run_in(&p.dir, &args), 1);
    assert_eq!(findings(&json)[0]["location"]["file"], forged, "{json}");
    assert_eq!(p.read("a.yml"), loose("a"));
}

#[test]
fn a_load_error_in_an_unnamed_file_fails_and_names_it() {
    let p = Project::new();
    p.write("a.yml", &loose("a"));
    p.write("z.yml", "columns: [\n");
    for check in [false, true] {
        let named = p.arg("a.yml");
        let mut args = vec!["fmt", &named];
        if check {
            args.push("--check");
        }
        let json = p.json(&args, 1);
        assert_eq!(json["result"], "unanswerable", "{json}");
        assert_eq!(findings(&json).len(), 1, "{json}");
        assert_eq!(findings(&json)[0]["id"], "load.yaml");
        assert_eq!(file_of(&findings(&json)[0]), p.path("z.yml"));
        assert_eq!(p.read("a.yml"), loose("a"));
    }
}

#[test]
fn one_file_under_two_spellings_is_rewritten_and_reported_once() {
    let p = Project::new();
    p.write("a.yml", &loose("a"));
    std::fs::create_dir(p.path("sub")).unwrap();
    let absolute = p.arg("a.yml");
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut spellings = vec![
        "schema/a.yml",
        "./schema/./a.yml",
        "schema/sub/../a.yml",
        &absolute,
    ];
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(p.path("a.yml"), p.dir.join("link.yml")).unwrap();
        spellings.push("link.yml");
    }
    for spelling in &spellings {
        let args = ["fmt", "--check", spelling, "--format", "json"];
        let json = report(&p.run_in(&p.dir, &args), 2);
        assert_eq!(findings(&json).len(), 1, "{spelling}: {json}");
        // Reported by the project's own listing, as a full run reports it.
        assert_eq!(
            file_of(&findings(&json)[0]).file_name().unwrap(),
            "a.yml",
            "{json}"
        );
    }

    let mut args = vec!["fmt", "--format", "json"];
    args.extend(&spellings);
    let json = report(&p.run_in(&p.dir, &args), 0);
    assert_eq!(findings(&json).len(), 1, "{json}");
    assert_eq!(findings(&json)[0]["id"], "fmt.rewritten");
    assert_eq!(json["data"]["checked"], 1);
    assert_eq!(json["data"]["changed"], 1);
}

#[test]
fn a_relative_path_is_read_from_the_current_directory() {
    let p = Project::new();
    p.write("a.yml", &loose("a"));

    // Negative first: from another directory, a name relative to the project is
    // not there, `--project` or not.
    let elsewhere = Project::new();
    let project = p.dir.to_str().unwrap();
    let args = [
        "--project",
        project,
        "fmt",
        "schema/a.yml",
        "--format",
        "json",
    ];
    let json = report(&p.run_in(&elsewhere.dir, &args), 1);
    assert_eq!(findings(&json)[0]["id"], "fmt.path-missing", "{json}");
    assert_eq!(p.read("a.yml"), loose("a"));

    let o = p.run_in(&p.dir.join("schema"), &["fmt", "a.yml"]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    assert_ne!(p.read("a.yml"), loose("a"));
}

#[test]
fn check_with_paths_says_nothing_about_other_files() {
    let p = Project::new();
    p.write("a.yml", &loose("a"));
    let o = p.run(&["fmt"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    p.write("b.yml", &loose("b"));
    p.write("c.yml", &loose("c"));

    let json = p.json(&["fmt", "--check", &p.arg("a.yml")], 0);
    assert_eq!(json["result"], "ok");
    assert!(findings(&json).is_empty(), "{json}");
    assert_eq!(json["data"]["checked"], 1);
    assert_eq!(json["data"]["changed"], 0);
    let o = p.run(&["fmt", "--check", &p.arg("a.yml")]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    assert!(stdout(&o).contains("All 1 file(s)"), "{}", stdout(&o));
    assert!(stderr(&o).is_empty(), "{}", stderr(&o));

    let json = p.json(&["fmt", "--check", &p.arg("a.yml"), &p.arg("c.yml")], 2);
    assert_eq!(json["data"]["checked"], 2);
    assert_eq!(findings(&json).len(), 1, "{json}");
    assert_eq!(file_of(&findings(&json)[0]), p.path("c.yml"));
}

#[test]
fn json_and_human_report_the_same_findings_for_named_files() {
    let p = Project::versioned();
    p.write("t.yml", "table: dbo.t\ncolumns:\n  a: {type: int}\n");
    p.write("u.yml", &loose("u"));
    p.write("v.yml", &loose("v"));
    p.record();
    let spent = "table: dbo.t\ncolumns:\n  b: {type: int, renamed_from: a}\n";
    p.write("t.yml", spent);
    p.record();
    // Against listing order: findings keep the order a full run gives them.
    let (u, t) = (p.arg("u.yml"), p.arg("t.yml"));
    let json = p.json(&["fmt", &u, &t], 0);
    assert_eq!(json["data"]["checked"], 2);
    assert_eq!(json["data"]["changed"], 2);
    assert_eq!(json["data"]["mode"], "write");
    let ids: Vec<_> = findings(&json)
        .iter()
        .map(|f| f["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        ids,
        ["fmt.rewritten", "fmt.rewritten", "fmt.annotation-dropped"]
    );
    assert_eq!(file_of(&findings(&json)[0]), p.path("t.yml"));
    assert_eq!(file_of(&findings(&json)[1]), p.path("u.yml"));

    p.write("t.yml", spent);
    p.write("u.yml", &loose("u"));
    let human = p.run(&["fmt", &u, &t]);
    assert_eq!(code(&human), 0, "{}", stderr(&human));
    for finding in findings(&json) {
        let line = format!(
            "{}: note: {}",
            finding["location"]["file"].as_str().unwrap(),
            finding["message"].as_str().unwrap()
        );
        assert!(stderr(&human).contains(&line), "{}", stderr(&human));
    }
    assert_eq!(stderr(&human).matches(": note: ").count(), 3);
    assert_eq!(stdout(&human).matches("rewrote ").count(), 2);
    assert_eq!(p.read("v.yml"), loose("v"));
}

#[test]
fn the_remedy_of_a_named_check_rewrites_only_that_file() {
    let p = Project::new();
    p.write("a b.yml", &loose("a"));
    p.write("other.yml", &loose("other"));
    let named = p.arg("a b.yml");

    let human = p.run(&["fmt", "--check", &named]);
    assert_eq!(code(&human), 2, "{}", stderr(&human));
    assert!(
        stderr(&human).contains("run `pbps fmt` with the same paths"),
        "{}",
        stderr(&human)
    );
    let json = p.json(&["fmt", "--check", &named], 2);
    let remedy = findings(&json)[0]["remedy"].as_str().unwrap();
    let argument = remedy
        .strip_prefix("pbps fmt \"")
        .and_then(|rest| rest.strip_suffix('"'))
        .unwrap_or_else(|| panic!("not a quoted path: {remedy}"));
    let o = p.run(&["fmt", argument]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    assert_ne!(p.read("a b.yml"), loose("a"));
    assert_eq!(p.read("other.yml"), loose("other"));

    // A name no shell carries safely leaves a placeholder, which is refused if
    // pasted. It never falls back to the command that rewrites everything.
    p.write("c$.yml", &loose("c"));
    let json = p.json(&["fmt", "--check", &p.arg("c$.yml")], 2);
    assert_eq!(findings(&json)[0]["remedy"], "pbps fmt \"<file>\"");
    let o = p.run(&["fmt", "<file>"]);
    assert_eq!(code(&o), 1, "{}", stderr(&o));
    assert_eq!(p.read("c$.yml"), loose("c"));
    assert_eq!(p.read("other.yml"), loose("other"));

    // Negative: with no path the remedy and the summary are what they were.
    let json = p.json(&["fmt", "--check"], 2);
    assert_eq!(findings(&json)[0]["remedy"], "pbps fmt");
    let human = p.run(&["fmt", "--check"]);
    assert!(!stderr(&human).contains("same paths"), "{}", stderr(&human));
}

/// An unrestricted run lists a declaration and every `.yml` link to it, as it
/// always did, and writes in place, so writing one path changes the bytes seen
/// through the other. Its own write is no concurrent edit (#3362): the run
/// writes, exits 0, and reports each path as `origin/master` did.
#[cfg(unix)]
#[test]
fn a_link_to_a_declaration_is_not_reported_as_an_edit_made_during_the_run() {
    let p = Project::new();
    p.write("a.yml", &loose("a"));
    p.write("b.yml", &loose("b"));
    std::os::unix::fs::symlink(p.path("a.yml"), p.path("soft.yml")).unwrap();
    std::fs::hard_link(p.path("b.yml"), p.path("hard.yml")).unwrap();

    let json = report(&p.run(&["fmt", "--format", "json"]), 0);
    assert!(
        findings(&json).iter().all(|f| f["id"] == "fmt.rewritten"),
        "{json}"
    );
    // Each listed path is reported, as before; the link is still a link.
    assert_eq!(json["data"]["changed"], 4, "{json}");
    assert!(
        std::fs::symlink_metadata(p.path("soft.yml"))
            .unwrap()
            .is_symlink()
    );
    assert_eq!(p.read("soft.yml"), p.read("a.yml"));
    assert_eq!(p.read("hard.yml"), p.read("b.yml"));
    assert!(!p.read("a.yml").contains("{id:"), "{}", p.read("a.yml"));

    // Negative: now canonical, a second run has nothing to say.
    let json = report(&p.run(&["fmt", "--format", "json"]), 0);
    assert_eq!(json["data"]["changed"], 0, "{json}");
}
