//! A command for an object the engine does not have is refused by name, before
//! identity resolution, and an engine that has the object still answers a
//! misspelling as one (#3465).
//!
//! Offline: every refusal here happens before a connection, so no live engine is
//! needed. Each case runs against a project whose identity file already exists, so
//! "records nothing" is a byte comparison of the whole project directory, not a
//! reading of the output.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const BIN: &str = env!("CARGO_BIN_EXE_pbps");

/// The sentence an unused intent gets (`pbps-diff`'s `UnusedIntent`), which is the
/// right one for a misspelling and the wrong one for an object the engine lacks.
const TYPO: &str = "this intent matches nothing in either the declarations or the identity file, \
                    likely a typo";

/// The status of a command refused for what it is. Not the typo's `2`: a usage
/// problem the user can fix by choosing another command, not by respelling.
const REFUSED: i32 = 1;
const TYPO_STATUS: i32 = 2;

struct Project {
    root: PathBuf,
}

impl Project {
    fn new(case: &str, dialect: &str, table_file: &str, table_yaml: &str) -> Project {
        let root = std::env::temp_dir().join(format!("pbps-absent-{case}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("schema")).unwrap();
        std::fs::write(root.join("pbps.yml"), format!("dialect: {dialect}\n")).unwrap();
        std::fs::write(root.join("schema").join(table_file), table_yaml).unwrap();
        let project = Project { root };
        // `plan` writes the identity file the commands then read.
        let planned = project.run(&["plan"]);
        assert!(planned.status.success(), "{}", said(&planned));
        project
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(BIN)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .args(["--no-input", "--project"])
            .arg(&self.root)
            .args(args)
            .output()
            .unwrap()
    }

    /// Every file of the project and its bytes, so a command that records
    /// anything anywhere (identity file, intent files, declarations) shows.
    fn bytes(&self) -> BTreeMap<PathBuf, Vec<u8>> {
        fn walk(dir: &Path, out: &mut BTreeMap<PathBuf, Vec<u8>>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    walk(&path, out);
                } else {
                    out.insert(path.clone(), std::fs::read(&path).unwrap());
                }
            }
        }
        let mut out = BTreeMap::new();
        walk(&self.root, &mut out);
        out
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn said(out: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

fn mssql(case: &str) -> Project {
    Project::new(
        case,
        "mssql",
        "dbo.accounts.yml",
        "table: dbo.accounts\ncolumns:\n  id: { type: int, nullable: false }\nprimary_key: [id]\n",
    )
}

fn postgres(case: &str) -> Project {
    Project::new(
        case,
        "postgres",
        "app.accounts.yml",
        "table: app.accounts\ncolumns:\n  id: { type: integer, nullable: false }\nprimary_key: [id]\n",
    )
}

fn sqlite(case: &str) -> Project {
    Project::new(
        case,
        "sqlite",
        "main.accounts.yml",
        "table: main.accounts\ncolumns:\n  id: { type: integer, nullable: false }\nprimary_key: [id]\n",
    )
}

/// The commands the issue names, for a project whose objects live in `schema`, and
/// every other command or flag that acts on an extension, a declared type or a text
/// search object (the `Command` variants and `intent` pair flags of `main.rs`;
/// `pull --extension` is the one flag that names an extension and is not an intent).
fn commands(schema: &str) -> Vec<(&'static str, Vec<String>)> {
    let v = |args: &[&str]| args.iter().map(|a| (*a).to_owned()).collect::<Vec<_>>();
    let ty = format!("{schema}.e");
    let ty2 = format!("{schema}.f");
    let search = format!("config {schema}.c");
    let search2 = format!("config {schema}.d");
    vec![
        (
            "drop-extension",
            v(&["drop-extension", "someext", "--reason", "r r"]),
        ),
        (
            "intent --rename-type",
            v(&["intent", "--rename-type", &ty, &ty2]),
        ),
        (
            "intent --drop-type",
            v(&["intent", "--drop-type", &ty, "why now"]),
        ),
        (
            "drop-search",
            v(&["drop-search", &search, "--reason", "r r"]),
        ),
        (
            "intent --drop-extension",
            v(&["intent", "--drop-extension", "someext", "why now"]),
        ),
        (
            "intent --rename-search",
            v(&["intent", "--rename-search", &search, &search2]),
        ),
        (
            "intent --drop-search",
            v(&["intent", "--drop-search", &search, "why now"]),
        ),
        (
            "pull --extension",
            v(&[
                "pull",
                "--db",
                "Server=127.0.0.1,1;Database=x",
                "--extension",
                "someext",
            ]),
        ),
        // A batch is refused whole: the drop of a column that exists is not
        // recorded beside the type it cannot drop.
        (
            "intent batch",
            v(&[
                "intent",
                "--drop",
                &format!("{schema}.accounts.id"),
                "why now",
                "--drop-type",
                &ty,
                "why now",
            ]),
        ),
    ]
}

fn run(project: &Project, args: &[String]) -> Output {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    project.run(&args)
}

#[test]
fn sql_server_says_it_has_no_such_object_and_records_nothing() {
    let p = mssql("mssql-refuses");
    let before = p.bytes();
    let sentences = [
        "SQL Server has no extensions, so extension commands and flags do not apply",
        "SQL Server has no declared enum or domain types, so type intents do not apply",
        "SQL Server has no text search configurations or dictionaries, so text search \
         commands do not apply",
    ];
    for (label, args) in commands("dbo") {
        let out = run(&p, &args);
        let text = said(&out);
        assert_eq!(out.status.code(), Some(REFUSED), "{label}: {text}");
        assert!(
            sentences.iter().any(|s| text.contains(s)),
            "{label} did not say SQL Server has no such object:\n{text}"
        );
        assert!(!text.contains(TYPO), "{label} is told as a typo:\n{text}");
        assert_eq!(p.bytes(), before, "{label} recorded something");
    }
}

#[test]
fn each_command_is_refused_in_the_sentence_of_its_own_kind_of_object() {
    let p = mssql("mssql-own-sentence");
    for (label, args) in commands("dbo") {
        let text = said(&run(&p, &args));
        let wanted = if label.contains("extension") {
            "SQL Server has no extensions"
        } else if label.contains("search") {
            "SQL Server has no text search configurations or dictionaries"
        } else {
            "SQL Server has no declared enum or domain types"
        };
        assert!(text.contains(wanted), "{label}: {text}");
    }
}

#[test]
fn a_misspelt_name_of_an_object_sql_server_has_is_still_told_as_a_typo() {
    let p = mssql("mssql-typo");
    let before = p.bytes();
    for args in [
        &["drop-role", "nosuchrole", "--reason", "r r"][..],
        &["intent", "--rename-role", "nosuchrole", "other"][..],
        &["drop-table", "dbo.nosuch", "--reason", "r r"][..],
        &["intent", "--drop", "dbo.accounts.nosuch", "why now"][..],
    ] {
        let out = p.run(args);
        let text = said(&out);
        assert_eq!(out.status.code(), Some(TYPO_STATUS), "{args:?}: {text}");
        assert!(text.contains(TYPO), "{args:?}: {text}");
        assert!(!text.contains("SQL Server has no"), "{args:?}: {text}");
        assert_eq!(p.bytes(), before, "{args:?} recorded something");
    }
}

#[test]
fn postgresql_answers_the_same_commands_as_before() {
    // PostgreSQL has all three objects: the profile lets them through, and a name
    // nothing declares is the typo it always was.
    let p = postgres("pg-unchanged");
    let before = p.bytes();
    for (label, args) in commands("app") {
        if label == "pull --extension" {
            // Needs a server to read; the profile's answer is the same `None`.
            continue;
        }
        let out = run(&p, &args);
        let text = said(&out);
        assert_eq!(out.status.code(), Some(TYPO_STATUS), "{label}: {text}");
        assert!(text.contains(TYPO), "{label}: {text}");
        assert!(!text.contains("has no"), "{label}: {text}");
        assert_eq!(p.bytes(), before, "{label} recorded something");
    }
}

#[test]
fn sqlite_keeps_its_own_sentences_for_the_same_commands() {
    let p = sqlite("sqlite-unchanged");
    let before = p.bytes();
    for (label, args) in commands("main") {
        let out = run(&p, &args);
        let text = said(&out);
        let wanted = if label.contains("extension") {
            "SQLite has no extensions, so extension commands and flags do not apply"
        } else if label.contains("search") {
            "SQLite has no text search configurations or dictionaries, so text search commands \
             do not apply"
        } else {
            "SQLite has no declared enum or domain types, so type intents do not apply"
        };
        assert_eq!(out.status.code(), Some(REFUSED), "{label}: {text}");
        assert!(text.contains(wanted), "{label}: {text}");
        assert_eq!(p.bytes(), before, "{label} recorded something");
    }
}
