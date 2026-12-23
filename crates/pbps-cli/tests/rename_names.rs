//! `pbps rename`, `rename-table` and `rename-role` carry the declared names,
//! without a database (#3325, #3354, DEC-3325.1 to DEC-3325.5).
//!
//! Every case starts from the form a user has today: the declaration's own key
//! was edited, and the command is run. What it must do then is the same on
//! every engine, except for a trigger, whose text some engines hold the table
//! name in.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

const BIN: &str = env!("CARGO_BIN_EXE_pbps");

#[derive(Clone, Copy)]
struct Engine {
    dialect: &'static str,
    schema: &'static str,
    int: &'static str,
    text: &'static str,
    roles: bool,
    rows: bool,
}

const POSTGRES: Engine = Engine {
    dialect: "postgres",
    schema: "app",
    int: "integer",
    text: "text",
    roles: true,
    rows: true,
};
const MSSQL: Engine = Engine {
    dialect: "mssql",
    schema: "dbo",
    int: "int",
    text: "nvarchar(50)",
    roles: true,
    rows: true,
};
const SQLITE: Engine = Engine {
    dialect: "sqlite",
    schema: "main",
    int: "integer",
    text: "text",
    roles: false,
    rows: false,
};
const ENGINES: [Engine; 3] = [POSTGRES, MSSQL, SQLITE];

struct Project {
    dir: PathBuf,
}

impl Project {
    fn new(engine: Engine) -> Self {
        Self::named(engine, "")
    }

    /// `label` is part of the directory's name: a space in it is a project path
    /// the printed command has to quote.
    fn named(engine: Engine, label: &str) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "pbps-rename-names{label}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("schema")).unwrap();
        std::fs::write(
            dir.join("pbps.yml"),
            format!("dialect: {}\n", engine.dialect),
        )
        .unwrap();
        let p = Self { dir };
        p.git(&["init", "-q"]);
        p.git(&["config", "user.email", "d@e.f"]);
        p.git(&["config", "user.name", "demo"]);
        // The declarations are LF (SPEC 4.3) and a test restores them with git: a
        // checkout must hand back the bytes that were committed, on Windows too.
        p.git(&["config", "core.autocrlf", "false"]);
        p
    }

    /// Two tables joined on a unique column, with reference rows, a view that
    /// names the table in `depends_on:`, and where the engine has roles, one
    /// that holds a grant on it.
    fn standard(engine: Engine) -> Self {
        Self::standard_named(engine, "")
    }

    fn standard_named(engine: Engine, label: &str) -> Self {
        let p = Self::named(engine, label);
        let Engine {
            schema: s,
            int,
            text,
            ..
        } = engine;
        // SQLite declares no reference rows yet.
        let rows = if engine.rows {
            "data:\n  mode: ensure\n  rows:\n    '1': {code: a}\n"
        } else {
            ""
        };
        p.write(
            "parent.yml",
            &format!(
                "table: {s}.parent\ncolumns:\n  id: {{type: {int}, nullable: false}}\n  \
                 code: {{type: {text}, nullable: false}}\nprimary_key: [id]\nunique:\n  \
                 uq_parent: [code]\nindexes:\n  ix_parent:\n    columns: [code, id]\n{rows}"
            ),
        );
        p.write(
            "child.yml",
            &format!(
                "table: {s}.child\ncolumns:\n  id: {{type: {int}, nullable: false}}\n  \
                 parent_code: {{type: {text}}}\nprimary_key: [id]\nforeign_keys:\n  fk_child:\n    \
                 columns: [parent_code]\n    references: {s}.parent(code)\n"
            ),
        );
        p.write(
            "v.yml",
            &format!(
                "view: {s}.v\ndepends_on: ['table::{s}.parent']\ndefinition: |-\n  \
                 SELECT 1 AS one\n"
            ),
        );
        if engine.roles {
            // PostgreSQL refuses a grant on an object of a schema the role
            // cannot use.
            let usage = if engine.dialect == "postgres" {
                format!("  schema::{s}: [usage]\n")
            } else {
                String::new()
            };
            p.write(
                "reader.yml",
                &format!("role: reader\ngrants:\n  {s}.parent: [select]\n{usage}"),
            );
        }
        p.record();
        p
    }

    fn git(&self, args: &[&str]) {
        let out = Command::new("git")
            .arg("-C")
            .arg(&self.dir)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {}", text(&out));
    }

    /// Writes the canonical form, records identities and commits: the state a
    /// user renames from.
    fn record(&self) {
        let o = self.run(&["fmt"]);
        assert_eq!(code(&o), 0, "{}", text(&o));
        let o = self.run(&["plan", "--no-input"]);
        assert_eq!(code(&o), 0, "{}", text(&o));
        self.git(&["add", "-A"]);
        self.git(&["commit", "-qm", "record"]);
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.join("schema").join(name)
    }

    fn write(&self, name: &str, text: &str) {
        std::fs::write(self.path(name), text).unwrap();
    }

    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.path(name)).unwrap()
    }

    /// The user's own edit: one line of one file.
    fn edit(&self, name: &str, from: &str, to: &str) {
        let old = self.read(name);
        assert_eq!(old.matches(from).count(), 1, "{from:?} in {old}");
        self.write(name, &old.replace(from, to));
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(BIN)
            .arg("--project")
            .arg(&self.dir)
            .arg("--no-input")
            .args(args)
            .output()
            .unwrap()
    }

    fn ok(&self, args: &[&str]) -> String {
        let o = self.run(args);
        assert_eq!(code(&o), 0, "{args:?}: {}", text(&o));
        text(&o)
    }

    /// Every file under the project but git's own, byte for byte.
    fn snapshot(&self) -> Vec<(PathBuf, Vec<u8>)> {
        fn collect(dir: &Path, out: &mut Vec<(PathBuf, Vec<u8>)>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.file_name().is_some_and(|n| n == ".git") {
                    continue;
                }
                if path.is_dir() {
                    collect(&path, out);
                } else {
                    out.push((path.clone(), std::fs::read(path).unwrap()));
                }
            }
        }
        let mut out = Vec::new();
        collect(&self.dir, &mut out);
        out.sort();
        out
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// A project-relative path as the command prints it: with the separator of the
/// platform it runs on, which `Path::join` also gives (`schema\parent.yml` on
/// Windows).
fn native(relative: &str) -> String {
    relative
        .split('/')
        .collect::<PathBuf>()
        .display()
        .to_string()
}

fn code(o: &Output) -> i32 {
    o.status.code().unwrap_or(-1)
}

fn text(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

#[test]
fn a_rename_carries_the_names_and_the_project_validates() {
    for engine in ENGINES {
        let p = Project::standard(engine);
        let s = engine.schema;
        p.edit("parent.yml", "\n  code:\n", "\n  label:\n");
        let said = p.ok(&["rename", &format!("{s}.parent.code"), "label"]);
        assert!(
            said.contains(&format!(
                "{s}.parent.code -> label (already in {})\n",
                native("schema/parent.yml")
            )),
            "{said}"
        );
        let rows = if engine.rows { "data.rows, " } else { "" };
        assert!(
            said.contains(&format!(
                "  {}: foreign_keys.fk_child.references\n  {}: {rows}indexes.ix_parent, \
                 unique.uq_parent\n",
                native("schema/child.yml"),
                native("schema/parent.yml")
            )),
            "{said}"
        );
        assert!(
            said.contains("pbps does not rewrite SQL text. Look for `code`"),
            "{said}"
        );
        // Nothing is left and `validate` is content, so neither is mentioned.
        assert!(!said.contains("`validate` still reports"), "{said}");
        assert!(!said.contains("left as written"), "{said}");
        let parent = p.read("parent.yml");
        assert!(!parent.contains("code"), "{parent}");
        p.ok(&["validate"]);
        // What was written is canonical.
        p.ok(&["fmt", "--check"]);
    }
}

/// What the identity tree cannot take is refused before the first declaration is
/// written: `child.yml` and `child.yaml` map to one identity file, which `plan`
/// and `validate` refuse as well, and the rename would otherwise have rewritten
/// `child.yml` first and then failed.
#[test]
fn an_identity_refusal_writes_no_declaration_and_the_rename_finishes_once_it_is_fixed() {
    for engine in ENGINES {
        let p = Project::standard(engine);
        let s = engine.schema;
        p.write(
            "child.yaml",
            &format!(
                "table: {s}.other\ncolumns:\n  id: {{type: {}, nullable: false}}\nprimary_key: [id]\n",
                engine.int
            ),
        );
        p.ok(&["fmt"]);
        p.edit("parent.yml", "\n  code:\n", "\n  label:\n");
        let before = p.snapshot();
        let o = p.run(&["rename", &format!("{s}.parent.code"), "label"]);
        let said = text(&o);
        assert_eq!(code(&o), 1, "{said}");
        assert!(said.contains("are both declared at"), "{said}");
        assert!(said.contains("nothing was written"), "{said}");
        // No declaration and no identity file changed: `child.yml` still names
        // the old column.
        assert_eq!(p.snapshot(), before, "{said}");
        assert!(p.read("child.yml").contains("parent(code)"));
        // Negative: with the file renamed, the same command finishes.
        std::fs::rename(p.path("child.yaml"), p.path("other.yaml")).unwrap();
        let said = p.ok(&["rename", &format!("{s}.parent.code"), "label"]);
        assert!(said.contains("-> label"), "{said}");
        assert!(p.read("child.yml").contains("parent(label)"));
        p.ok(&["validate"]);
    }
}

#[test]
fn a_foreign_key_follows_the_rename() {
    for engine in ENGINES {
        let p = Project::standard(engine);
        let s = engine.schema;
        p.edit("parent.yml", "\n  code:\n", "\n  label:\n");
        p.ok(&["rename", &format!("{s}.parent.code"), "label"]);
        let child = p.read("child.yml");
        assert!(
            child.contains(&format!("references: {s}.parent(label)")),
            "{child}"
        );
        // `validate` accepts a `references:` that dangles, so the plan is what
        // shows the key was carried: nothing but the rename.
        let planned = p.ok(&["plan"]);
        assert!(planned.contains("1 change(s)"), "{planned}");
        assert!(planned.contains("rename column code -> label"), "{planned}");
    }
}

#[test]
fn a_table_rename_carries_foreign_keys_grants_and_depends_on() {
    for engine in ENGINES {
        let p = Project::standard(engine);
        let s = engine.schema;
        p.edit(
            "parent.yml",
            &format!("table: {s}.parent\n"),
            &format!("table: {s}.master\n"),
        );
        p.ok(&[
            "rename-table",
            &format!("{s}.parent"),
            &format!("{s}.master"),
        ]);
        assert!(
            p.read("child.yml")
                .contains(&format!("references: {s}.master(code)"))
        );
        assert!(p.read("v.yml").contains(&format!("table::{s}.master")));
        if engine.roles {
            let role = p.read("reader.yml");
            assert!(role.contains(&format!("{s}.master")), "{role}");
            assert!(!role.contains("parent"), "{role}");
        }
        p.ok(&["validate"]);
        p.ok(&["fmt", "--check"]);
        let planned = p.ok(&["plan"]);
        assert!(
            planned.contains(&format!("rename table {s}.parent -> {s}.master")),
            "{planned}"
        );
        assert!(planned.contains("1 change(s)"), "{planned}");
    }
}

/// The command does the whole rename (#3325 a1b): the declaration is untouched, and
/// the old name was recorded. It reverts to "matches nothing" without the key step.
#[test]
fn an_untouched_declaration_is_renamed_by_the_command() {
    for engine in ENGINES {
        let s = engine.schema;
        let p = Project::standard(engine);
        let said = p.ok(&["rename", &format!("{s}.parent.code"), "label"]);
        // Nothing says the name was already in its file: the command put it there.
        assert!(
            said.contains(&format!("{s}.parent.code -> label\n")),
            "{said}"
        );
        let parent = p.read("parent.yml");
        assert!(
            parent.contains("label") && !parent.contains("code"),
            "{parent}"
        );
        assert!(p.read("child.yml").contains("parent(label)"));
        p.ok(&["validate"]);
        p.ok(&["fmt", "--check"]);
        // Recorded as a rename: the plan has nothing left to say.
        let planned = p.ok(&["plan", "--check"]);
        assert!(planned.contains("rename column code -> label"), "{planned}");

        let p = Project::standard(engine);
        let said = p.ok(&[
            "rename-table",
            &format!("{s}.parent"),
            &format!("{s}.master"),
        ]);
        assert!(
            said.contains(&format!("{s}.parent -> {s}.master\n")),
            "{said}"
        );
        assert!(p.read("parent.yml").contains(&format!("table: {s}.master")));
        assert!(p.read("child.yml").contains(&format!("{s}.master(code)")));
        p.ok(&["validate"]);
        p.ok(&["fmt", "--check"]);

        if engine.roles {
            let p = Project::standard(engine);
            p.ok(&["rename-role", "reader", "auditor"]);
            assert!(p.read("reader.yml").contains("role: auditor"));
            p.ok(&["validate"]);
        }
    }
}

#[test]
fn the_renamed_column_keeps_its_position() {
    for engine in ENGINES {
        let p = Project::standard(engine);
        p.ok(&["rename", &format!("{}.parent.id", engine.schema), "ident"]);
        let parent = p.read("parent.yml");
        let (ident, code) = (
            parent.find("  ident:").unwrap(),
            parent.find("  code:").unwrap(),
        );
        assert!(ident < code, "{parent}");
        // Negative: the other column stayed where it was too.
        assert!(parent.find("columns:").unwrap() < ident, "{parent}");
    }
}

/// The two forms differ in who changed the key, and in nothing the files say.
#[test]
fn the_command_and_the_edited_first_form_write_the_same_bytes() {
    let declarations = |p: &Project| -> Vec<String> {
        ["parent.yml", "child.yml", "v.yml", "reader.yml"]
            .iter()
            .filter(|name| p.path(name).exists())
            .map(|name| p.read(name))
            .collect()
    };
    for engine in ENGINES {
        let s = engine.schema;
        let by_command = Project::standard(engine);
        by_command.ok(&["rename", &format!("{s}.parent.code"), "label"]);
        let edited = Project::standard(engine);
        edited.edit("parent.yml", "\n  code:\n", "\n  label:\n");
        edited.ok(&["rename", &format!("{s}.parent.code"), "label"]);
        assert_eq!(declarations(&by_command), declarations(&edited));

        let by_command = Project::standard(engine);
        by_command.ok(&[
            "rename-table",
            &format!("{s}.parent"),
            &format!("{s}.master"),
        ]);
        let edited = Project::standard(engine);
        edited.edit(
            "parent.yml",
            &format!("table: {s}.parent"),
            &format!("table: {s}.master"),
        );
        edited.ok(&[
            "rename-table",
            &format!("{s}.parent"),
            &format!("{s}.master"),
        ]);
        assert_eq!(declarations(&by_command), declarations(&edited));
    }
}

/// Every refusal of a rename is made before anything is changed: declarations,
/// identity files and intent files are as they were, byte for byte.
fn refused(p: &Project, args: &[&str], says: &str) {
    let before = p.snapshot();
    let o = p.run(args);
    assert_eq!(code(&o), 2, "{args:?}: {}", text(&o));
    assert!(text(&o).contains(says), "{args:?}: {}", text(&o));
    assert!(!text(&o).contains("updated "), "{}", text(&o));
    assert_eq!(p.snapshot(), before, "{args:?}");
}

#[test]
fn a_new_name_that_is_already_a_recorded_column_is_refused_as_existing() {
    for engine in ENGINES {
        let p = Project::standard(engine);
        let s = engine.schema;
        refused(
            &p,
            &["rename", &format!("{s}.parent.code"), "id"],
            &format!("`{s}.parent` already has a column `id`."),
        );
        refused(
            &p,
            &[
                "rename-table",
                &format!("{s}.parent"),
                &format!("{s}.child"),
            ],
            &format!("a table `{s}.child` already exists."),
        );
        if engine.roles {
            let p = Project::standard(engine);
            p.write("other.yml", "role: other\n");
            p.record();
            refused(
                &p,
                &["rename-role", "reader", "other"],
                "a role `other` already exists.",
            );
        }
        // Negative: a free name is renamed.
        p.ok(&["rename", &format!("{s}.parent.code"), "free"]);
    }
}

#[test]
fn a_name_taken_by_a_view_is_refused_as_existing() {
    for engine in ENGINES {
        let p = Project::standard(engine);
        let s = engine.schema;
        refused(
            &p,
            &["rename-table", &format!("{s}.parent"), &format!("{s}.v")],
            &format!("`{s}.v` is declared both as a table and as a view"),
        );
    }
}

#[test]
fn a_column_declared_beside_its_old_name_is_refused_as_both_declared() {
    for engine in ENGINES {
        let p = Project::standard(engine);
        let s = engine.schema;
        p.edit(
            "parent.yml",
            "\n  code:\n",
            &format!("\n  label:\n    type: {}\n  code:\n", engine.text),
        );
        let said = format!(
            "{} declares both `code` and `label`.",
            native("schema/parent.yml")
        );
        refused(&p, &["rename", &format!("{s}.parent.code"), "label"], &said);
    }
}

#[test]
fn a_key_edited_to_a_third_name_is_refused_as_neither_declared() {
    for engine in ENGINES {
        let p = Project::standard(engine);
        let s = engine.schema;
        p.edit("parent.yml", "\n  code:\n", "\n  other:\n");
        refused(
            &p,
            &["rename", &format!("{s}.parent.code"), "label"],
            &format!("`{s}.parent` declares neither `code` nor `label`."),
        );
    }
}

#[test]
fn a_declared_name_that_was_never_recorded_is_refused_as_not_recorded() {
    for engine in ENGINES {
        let p = Project::standard(engine);
        let s = engine.schema;
        p.edit(
            "parent.yml",
            "\n  code:\n",
            &format!("\n  extra:\n    type: {}\n  code:\n", engine.text),
        );
        refused(
            &p,
            &["rename", &format!("{s}.parent.extra"), "x"],
            &format!("`{s}.parent.extra` is not recorded yet, so there is nothing to rename."),
        );
    }
}

#[test]
fn a_recorded_rename_run_again_says_so_and_writes_nothing() {
    for engine in ENGINES {
        let p = Project::standard(engine);
        let s = engine.schema;
        p.ok(&["rename", &format!("{s}.parent.code"), "label"]);
        let after = p.snapshot();
        let o = p.run(&["rename", &format!("{s}.parent.code"), "label"]);
        let said = text(&o);
        assert_eq!(code(&o), 2, "{said}");
        assert!(
            said.contains("`label` is already recorded and nothing is called `code`"),
            "{said}"
        );
        assert!(!said.contains("typo"), "{said}");
        assert_eq!(p.snapshot(), after);
    }
}

/// Only the state that is a mistyped name says so.
#[test]
fn only_an_unknown_name_is_called_a_typo() {
    for engine in ENGINES {
        let p = Project::standard(engine);
        let s = engine.schema;
        refused(
            &p,
            &["rename", &format!("{s}.parent.nothing"), "x"],
            &format!("there is no column `{s}.parent.nothing`: this intent matches nothing"),
        );
        refused(
            &p,
            &["rename-table", &format!("{s}.nothing"), &format!("{s}.x")],
            "there is no table",
        );
        // Negative: a state with a wording of its own does not call itself a typo.
        let o = p.run(&["rename", &format!("{s}.parent.code"), "id"]);
        assert!(!text(&o).contains("likely a typo"), "{}", text(&o));
    }
}

#[test]
fn the_same_name_is_refused_for_every_kind() {
    for engine in ENGINES {
        let p = Project::standard(engine);
        let s = engine.schema;
        let same = "the old and new names are the same.";
        refused(&p, &["rename", &format!("{s}.parent.code"), "code"], same);
        refused(
            &p,
            &[
                "rename-table",
                &format!("{s}.parent"),
                &format!("{s}.parent"),
            ],
            same,
        );
        if engine.roles {
            refused(&p, &["rename-role", "reader", "reader"], same);
        }
    }
}

#[test]
fn a_qualified_or_blank_new_name_is_refused() {
    for engine in ENGINES {
        let p = Project::standard(engine);
        let s = engine.schema;
        let says = "give the new column name alone";
        refused(
            &p,
            &[
                "rename",
                &format!("{s}.parent.code"),
                &format!("{s}.parent.label"),
            ],
            says,
        );
        refused(&p, &["rename", &format!("{s}.parent.code"), ""], says);
        if engine.roles {
            refused(
                &p,
                &["rename-role", "reader", ""],
                "give a role name that is not blank",
            );
        }
        // Negative: a plain name is taken.
        p.ok(&["rename", &format!("{s}.parent.code"), "label"]);
    }
}

#[test]
fn a_partition_rename_is_refused_before_any_file_changes() {
    let p = Project::new(POSTGRES);
    p.write(
        "app.ev.yml",
        "table: app.ev\ncolumns:\n  id: {type: integer, nullable: false}\n  ts: {type: date, \
         nullable: false}\nprimary_key: [id, ts]\npartition_by: [ts]\npartitions:\n  \
         ev_2026_11: {from: ['2026-11-01'], to: ['2026-12-01']}\n  ev_rest: default\n",
    );
    p.record();
    refused(
        &p,
        &["rename-table", "app.ev_2026_11", "app.ev_2026_p"],
        "`app.ev_2026_11` is a partition. pbps can create one but not change it yet",
    );
    // Negative: the partitioned parent is renamed, and its partitions stay in their schema
    // while the parent moves to another.
    p.ok(&["rename-table", "app.ev", "other.ev"]);
    let ev = p.read("app.ev.yml");
    assert!(
        ev.contains("table: other.ev") && ev.contains("app.ev_2026_11:"),
        "{ev}"
    );
    p.ok(&["validate"]);
}

/// A partition whose key the user changed first is recorded, not refused: the command
/// writes no key there, and recording the rename is what follows a partition renamed in
/// the database until a baseline adopts it (#1852). **Negative**: the same rename with the
/// declaration untouched is refused above, where the command would have to write the key.
#[test]
fn a_partition_whose_key_was_edited_first_is_recorded() {
    let p = Project::new(POSTGRES);
    p.write(
        "app.ev.yml",
        "table: app.ev\ncolumns:\n  id: {type: integer, nullable: false}\n  ts: {type: date, \
         nullable: false}\nprimary_key: [id, ts]\npartition_by: [ts]\npartitions:\n  \
         ev_2026_11: {from: ['2026-11-01'], to: ['2026-12-01']}\n  ev_rest: default\n",
    );
    p.record();
    p.edit("app.ev.yml", "  ev_2026_11:", "  ev_2026_p:");
    let declared = p.read("app.ev.yml");
    p.ok(&["rename-table", "app.ev_2026_11", "app.ev_2026_p"]);
    assert_eq!(p.read("app.ev.yml"), declared, "the command wrote the file");
    p.ok(&["validate"]);
}

/// The other shape fact of a rename, a computed column (which has no identity), is asked in
/// both forms: refused by the command, and refused when the key was edited first.
#[test]
fn a_computed_column_is_refused_whether_or_not_its_key_was_edited_first() {
    let p = Project::new(MSSQL);
    p.write(
        "t.yml",
        "table: dbo.t\ncolumns:\n  id: {type: int, nullable: false}\ncomputed:\n  c: {expression: 'id + 1'}\n\nprimary_key: [id]\n",
    );
    p.record();
    let args = ["rename", "dbo.t.c", "d"];
    let before = p.snapshot();
    let o = p.run(&args);
    assert_eq!(code(&o), 2, "{}", text(&o));
    assert_eq!(p.snapshot(), before);
    p.edit("t.yml", "  c: {expression", "  d: {expression");
    let before = p.snapshot();
    let o = p.run(&args);
    assert_eq!(code(&o), 2, "{}", text(&o));
    assert!(!text(&o).contains("updated "), "{}", text(&o));
    assert_eq!(p.snapshot(), before);
}

#[test]
fn a_table_rename_keeps_the_file_and_its_identity_path_and_says_so() {
    for engine in ENGINES {
        let s = engine.schema;
        let p = Project::standard(engine);
        std::fs::rename(p.path("parent.yml"), p.path(&format!("{s}.parent.yml"))).unwrap();
        p.record();
        let files = || -> Vec<String> {
            let mut names: Vec<String> = std::fs::read_dir(p.dir.join("schema"))
                .unwrap()
                .chain(std::fs::read_dir(p.dir.join(".pbps/ids")).unwrap())
                .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
            names.sort();
            names
        };
        let before = files();
        let said = p.ok(&[
            "rename-table",
            &format!("{s}.parent"),
            &format!("{s}.master"),
        ]);
        assert!(
            said.contains(&format!(
                "the file is still `{s}.parent.yml`; rename it if you like, then run `pbps plan`"
            )),
            "{said}"
        );
        assert_eq!(files(), before);
        p.ok(&["plan", "--check"]);
        // Negative: a file whose name never held the table says nothing.
        let q = Project::standard(engine);
        let said = q.ok(&["rename-table", &format!("{s}.child"), &format!("{s}.kid")]);
        assert!(said.contains("the file is still `child.yml`"), "{said}");
        let q = Project::standard(engine);
        q.write("t.yml", &format!("table: {s}.zzz\ncolumns:\n  id: {{type: {}, nullable: false}}\nprimary_key: [id]\n", engine.int));
        q.record();
        let said = q.ok(&["rename-table", &format!("{s}.zzz"), &format!("{s}.yyy")]);
        assert!(!said.contains("the file is still"), "{said}");
    }
}

#[test]
fn a_pending_renamed_from_survives_a_table_rename() {
    for engine in ENGINES {
        let s = engine.schema;
        let p = Project::standard(engine);
        p.edit("parent.yml", "  id:\n", "  idx:\n");
        p.edit("parent.yml", "primary_key: [id]", "primary_key: [idx]");
        p.edit("parent.yml", "columns: [code, id]", "columns: [code, idx]");
        p.edit(
            "parent.yml",
            "    nullable: false\n  code:",
            "    nullable: false\n    renamed_from: id\n  code:",
        );
        p.ok(&[
            "rename-table",
            &format!("{s}.parent"),
            &format!("{s}.master"),
        ]);
        // The pending rename is still pending, and the plan records it with the table's.
        assert!(p.read("parent.yml").contains("renamed_from: id"));
        let planned = p.ok(&["plan", "--no-input"]);
        assert!(planned.contains("rename column id -> idx"), "{planned}");
    }
}

#[test]
fn a_batch_with_a_table_and_a_column_composes_and_one_refused_intent_writes_nothing() {
    for engine in ENGINES {
        let s = engine.schema;
        let p = Project::standard(engine);
        let said = p.ok(&[
            "intent",
            "--rename-table",
            &format!("{s}.parent"),
            &format!("{s}.master"),
            "--rename",
            &format!("{s}.master.code"),
            "label",
        ]);
        assert!(
            said.contains(&format!("{s}.master.code -> label")),
            "{said}"
        );
        let child = p.read("child.yml");
        assert!(child.contains(&format!("{s}.master(label)")), "{child}");
        p.ok(&["validate"]);

        let p = Project::standard(engine);
        refused(
            &p,
            &[
                "intent",
                "--rename",
                &format!("{s}.parent.code"),
                "label",
                "--rename",
                &format!("{s}.parent.nothing"),
                "x",
            ],
            "there is no column",
        );
    }
}

/// A run that stopped after some of its files is finished by the same command,
/// from each state the stop can leave: the key's file written first, or last.
#[test]
fn a_run_that_stopped_halfway_is_finished_by_the_same_command() {
    for engine in ENGINES {
        let s = engine.schema;
        let args = ["rename", &format!("{s}.parent.code"), "label"];
        let p = Project::standard(engine);
        p.ok(&args);
        let whole = p.snapshot();
        // The key's file is written and nothing else: identity not recorded.
        p.git(&["checkout", "-q", "--", ".pbps", "schema/child.yml"]);
        p.ok(&args);
        assert_eq!(p.snapshot(), whole);
        // Everything but the key's file: it still holds the old name.
        p.git(&["checkout", "-q", "--", ".pbps", "schema/parent.yml"]);
        p.ok(&args);
        assert_eq!(p.snapshot(), whole);
    }
}

#[test]
fn a_non_canonical_file_refuses_and_nothing_is_written_ids_included() {
    for engine in ENGINES {
        let p = Project::standard(engine);
        let s = engine.schema;
        p.edit("parent.yml", "\n  code:\n", "\n  label:\n");
        let child = p.read("child.yml");
        p.write("child.yml", &format!("# kept by hand\n{child}"));
        let before = p.snapshot();
        let o = p.run(&["rename", &format!("{s}.parent.code"), "label"]);
        assert_eq!(code(&o), 2, "{}", text(&o));
        let said = text(&o);
        assert!(said.contains(&native("schema/child.yml")), "{said}");
        assert!(said.contains("not in canonical form"), "{said}");
        assert!(said.contains("nothing was written"), "{said}");
        assert!(!said.contains("updated "), "{said}");
        assert_eq!(p.snapshot(), before);
    }
}

#[test]
fn a_comment_in_a_file_the_rename_does_not_change_is_no_obstacle() {
    let p = Project::standard(POSTGRES);
    p.edit("parent.yml", "\n  code:\n", "\n  label:\n");
    let view = format!("# kept by hand\n{}", p.read("v.yml"));
    p.write("v.yml", &view);
    p.ok(&["rename", "app.parent.code", "label"]);
    assert_eq!(p.read("v.yml"), view);
}

/// The command the refusal prints, as arguments after `pbps`.
fn printed_command(said: &str) -> Vec<String> {
    let line = said
        .lines()
        .map(str::trim)
        .find(|line| line.starts_with("pbps ") && line.contains("fmt"))
        .unwrap_or_else(|| panic!("no command in: {said}"));
    words(line).into_iter().skip(1).collect()
}

/// The words of a printed command. The command quotes an argument one way: bare
/// when it has nothing a shell would split, otherwise in double quotes with no
/// quote or escape inside (`report::shell_arg`), so a space inside quotes stays
/// in the word and the quotes are not part of it.
fn words(line: &str) -> Vec<String> {
    let (mut words, mut word, mut quoted, mut started) = (Vec::new(), String::new(), false, false);
    for c in line.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                started = true;
            }
            c if c.is_whitespace() && !quoted => {
                if started {
                    words.push(std::mem::take(&mut word));
                }
                started = false;
            }
            c => {
                word.push(c);
                started = true;
            }
        }
    }
    if started {
        words.push(word);
    }
    words
}

#[test]
fn the_printed_fmt_line_run_as_given_makes_the_rename_succeed() {
    // Outside the project the line carries `--project <path>`, which is quoted
    // when the path has a space.
    for (outside, label) in [(false, ""), (true, ""), (true, " with space")] {
        let p = Project::standard_named(POSTGRES, label);
        p.edit("parent.yml", "\n  code:\n", "\n  label:\n");
        let child = p.read("child.yml");
        p.write("child.yml", &format!("# kept by hand\n{child}"));
        let cwd = if outside {
            std::env::temp_dir()
        } else {
            p.dir.clone()
        };
        let in_cwd = |args: &[String]| {
            Command::new(BIN)
                .current_dir(&cwd)
                .args(args)
                .output()
                .unwrap()
        };
        let mut rename: Vec<String> = Vec::new();
        if outside {
            rename.extend(["--project".into(), p.dir.display().to_string()]);
        }
        rename.extend(["rename", "app.parent.code", "label"].map(str::to_owned));
        let o = in_cwd(&rename);
        assert_eq!(code(&o), 2, "{}", text(&o));
        let command = printed_command(&text(&o));
        assert_eq!(
            command.contains(&"--project".to_owned()),
            outside,
            "{command:?}"
        );
        if !outside {
            assert_eq!(command, ["fmt".to_owned(), native("schema/child.yml")]);
        } else {
            // One word, the quotes not part of it, a space or not.
            assert!(
                command.contains(&p.dir.display().to_string()),
                "{command:?}"
            );
        }
        let o = in_cwd(&command);
        assert_eq!(code(&o), 0, "{command:?}: {}", text(&o));
        let o = in_cwd(&rename);
        assert_eq!(code(&o), 0, "{}", text(&o));
    }
}

#[test]
fn above_twenty_files_the_line_is_plain_fmt() {
    for (files, plain) in [(20, false), (21, true)] {
        let p = Project::new(POSTGRES);
        p.write(
            "parent.yml",
            "table: app.parent\ncolumns:\n  code: {type: integer, nullable: false}\n\
             primary_key: [code]\n",
        );
        for n in 0..files {
            p.write(
                &format!("c{n:02}.yml"),
                &format!(
                    "table: app.c{n:02}\ncolumns:\n  p: {{type: integer}}\nforeign_keys:\n  \
                     fk{n:02}:\n    columns: [p]\n    references: app.parent(code)\n"
                ),
            );
        }
        p.record();
        p.edit("parent.yml", "\n  code:\n", "\n  label:\n");
        p.edit("parent.yml", "primary_key: [code]", "primary_key: [label]");
        for n in 0..files {
            let name = format!("c{n:02}.yml");
            let file = p.read(&name);
            p.write(&name, &format!("# kept by hand\n{file}"));
        }
        let o = p.run(&["rename", "app.parent.code", "label"]);
        assert_eq!(code(&o), 2, "{}", text(&o));
        let command = printed_command(&text(&o));
        let after_fmt = command.iter().skip_while(|a| *a != "fmt").skip(1).count();
        assert_eq!(after_fmt, if plain { 0 } else { files }, "{command:?}");
    }
}

#[cfg(unix)]
#[test]
fn a_failed_write_leaves_the_intent_pending_and_a_rerun_finishes() {
    use std::os::unix::fs::PermissionsExt as _;
    let p = Project::standard(POSTGRES);
    std::fs::create_dir(p.path("sub")).unwrap();
    std::fs::rename(p.path("child.yml"), p.path("sub/child.yml")).unwrap();
    p.edit("parent.yml", "\n  code:\n", "\n  label:\n");
    let mode = |bits| {
        std::fs::set_permissions(
            p.path("sub/child.yml"),
            std::fs::Permissions::from_mode(bits),
        )
        .unwrap();
    };
    mode(0o444);
    // A superuser writes there anyway, and then there is no failure to test.
    if std::fs::OpenOptions::new()
        .write(true)
        .open(p.path("sub/child.yml"))
        .is_ok()
    {
        mode(0o644);
        return;
    }
    let child = p.read("sub/child.yml");
    let o = p.run(&["rename", "app.parent.code", "label"]);
    mode(0o644);
    assert_eq!(code(&o), 1, "{}", text(&o));
    let said = text(&o);
    assert!(said.contains(&native("schema/sub/child.yml")), "{said}");
    assert!(
        said.contains("already written: ")
            && said.contains(&format!("{}; the rename", native("schema/parent.yml"))),
        "{said}"
    );
    assert!(said.contains("the rename is not recorded"), "{said}");
    // The file that refused is as it was, and no temporary file exists: the
    // declarations are written in place.
    assert_eq!(p.read("sub/child.yml"), child);
    assert!(!p.read("parent.yml").contains("code"));
    p.ok(&["rename", "app.parent.code", "label"]);
    assert!(
        p.read("sub/child.yml")
            .contains("references: app.parent(label)")
    );
    p.ok(&["validate"]);
}

#[test]
fn a_run_that_stopped_between_two_files_is_finished_by_the_same_command() {
    let p = Project::standard(POSTGRES);
    p.edit("parent.yml", "\n  code:\n", "\n  label:\n");
    // As a stop after the first rename leaves it: one file carried, the other
    // and the identity files not.
    p.edit("child.yml", "app.parent(code)", "app.parent(label)");
    p.ok(&["rename", "app.parent.code", "label"]);
    assert!(!p.read("parent.yml").contains("code"));
    p.ok(&["validate"]);
}

/// `trg.yml`, a trigger `trg` on `on`, in the form the engine reads it (on
/// PostgreSQL with the function it runs). Gives its text.
fn write_trigger(p: &Project, engine: Engine, on: &str) -> String {
    let s = engine.schema;
    let trigger = match engine.dialect {
        "mssql" => {
            format!("trigger: {s}.trg\non: {s}.{on}\ndefinition: |-\n  AFTER INSERT AS SELECT 1\n")
        }
        "postgres" => format!(
            "trigger: {s}.trg\non: {s}.{on}\ndefinition: |-\n  AFTER INSERT ON {s}.{on} \
             FOR EACH ROW EXECUTE FUNCTION {s}.f()\n"
        ),
        _ => format!(
            "trigger: {s}.trg\non: {s}.{on}\ndefinition: |-\n  AFTER INSERT ON {on} BEGIN \
             SELECT 1; END\n"
        ),
    };
    if engine.dialect == "postgres" {
        p.write(
            "f.yml",
            "function: app.f()\ndefinition: |-\n  RETURNS trigger LANGUAGE plpgsql AS \
             $$ BEGIN RETURN NEW; END $$\n",
        );
    }
    p.write("trg.yml", &trigger);
    trigger
}

/// A view whose `depends_on:` names the trigger `trg` on `on`.
fn view_on_trigger(engine: Engine, on: &str) -> String {
    let s = engine.schema;
    format!(
        "view: {s}.w\ndepends_on: ['module::{s}.{on}.trg']\ndefinition: |-\n  SELECT 1 AS one\n"
    )
}

#[test]
fn a_trigger_file_is_listed_on_pg_and_sqlite_and_rewritten_on_sql_server() {
    for engine in ENGINES {
        let p = Project::standard(engine);
        let s = engine.schema;
        write_trigger(&p, engine, "parent");
        p.write("w.yml", &view_on_trigger(engine, "parent"));
        p.record();
        let trigger = p.read("trg.yml");
        let view = p.read("w.yml");
        p.edit(
            "parent.yml",
            &format!("table: {s}.parent\n"),
            &format!("table: {s}.master\n"),
        );
        let said = p.ok(&[
            "rename-table",
            &format!("{s}.parent"),
            &format!("{s}.master"),
        ]);
        if engine.dialect == "mssql" {
            assert!(
                p.read("trg.yml").contains(&format!("on: {s}.master")),
                "{said}"
            );
            assert!(!said.contains("`ON` clause"), "{said}");
            // The trigger moved, and what names it moved with it.
            let view = p.read("w.yml");
            assert!(view.contains(&format!("{s}.master.trg")), "{view}");
            assert!(!view.contains("parent"), "{view}");
            assert!(!said.contains("`depends_on` names trigger"), "{said}");
            p.ok(&["validate"]);
        } else {
            assert_eq!(p.read("trg.yml"), trigger);
            // Negative: the old name is not declared again, so the trigger
            // is not said to be held.
            assert!(!said.contains("the declarations have it again"), "{said}");
            assert!(said.contains(&native("schema/trg.yml")), "{said}");
            assert!(said.contains("`ON` clause together"), "{said}");
            // The line reads correctly until the user changes the trigger, so
            // only this says it will have to change.
            assert_eq!(p.read("w.yml"), view);
            assert!(
                said.contains(&format!(
                    "`depends_on` names trigger `{s}.parent.trg`, which is left as written"
                )),
                "{said}"
            );
            assert!(said.contains(&native("schema/w.yml")), "{said}");
        }
    }
}

/// What `rename-table` prints for a trigger the rename leaves (PostgreSQL and
/// SQLite always leave it; SQL Server only where its old table name is declared
/// again), whose file begins with `depends_on` (YAML text, or nothing) when it is
/// recorded and with `written_by_hand` when that is not empty by the time of the
/// rename, and for a view `w` that lists the trigger.
fn rename_leaving_a_trigger(engine: Engine, depends_on: &str, written_by_hand: &str) -> String {
    let p = Project::standard(engine);
    let s = engine.schema;
    let trigger = write_trigger(&p, engine, "parent");
    p.write("trg.yml", &format!("{depends_on}{trigger}"));
    p.write("w.yml", &view_on_trigger(engine, "parent"));
    p.record();
    p.edit(
        "parent.yml",
        &format!("table: {s}.parent\n"),
        &format!("table: {s}.master\n"),
    );
    if engine.dialect == "mssql" {
        // A view keeps the old name, so the trigger may mean that one.
        p.write(
            "again.yml",
            &format!("view: {s}.parent\ndefinition: |-\n  SELECT 1 AS one\n"),
        );
        p.ok(&["fmt"]);
    }
    // After every run of the formatter, which writes an owner that is the file's own
    // declaration as the list form, so this spelling is only ever the user's.
    if !written_by_hand.is_empty() {
        p.write("trg.yml", &format!("{written_by_hand}{trigger}"));
    }
    p.ok(&[
        "rename-table",
        &format!("{s}.parent"),
        &format!("{s}.master"),
    ])
}

/// The lines of `said` that tell a `depends_on` of the file `path` names a trigger.
fn names_a_trigger<'a>(said: &'a str, path: &str) -> Vec<&'a str> {
    let path = native(path);
    said.lines()
        .filter(|line| line.contains(&path) && line.contains("`depends_on` names trigger"))
        .collect()
}

/// A trigger's own `depends_on:` list is owned by the trigger, which the file
/// declares and does not spell: no line of it names the trigger, so a line that
/// tells the user to change it points at nothing (round 17 of #3360). A line is
/// told only where a file spells the left trigger: a target, or an owner key.
#[test]
fn a_left_triggers_own_depends_on_list_is_not_a_line_that_names_it() {
    let mut wrong = Vec::new();
    for engine in ENGINES {
        let s = engine.schema;
        let list = format!("depends_on: ['table::{s}.child']\n");
        let said = rename_leaving_a_trigger(engine, &list, "");
        // The trigger is left, and said to be.
        let left = if engine.dialect == "mssql" {
            "in `on` is left as written"
        } else {
            "`ON` clause together"
        };
        assert!(said.contains(left), "{} {said}", engine.dialect);
        assert!(said.contains(&native("schema/trg.yml")), "{said}");
        // The own file has the list and does not spell the trigger.
        if !names_a_trigger(&said, "schema/trg.yml").is_empty() {
            wrong.push(engine.dialect);
        }
        // Negative: a second file whose target names the left trigger has its line.
        assert_eq!(names_a_trigger(&said, "schema/w.yml").len(), 1, "{said}");
        // Negative: an owner key of the trigger's own file that names the trigger
        // spells it, and has its line.
        let keyed = format!("depends_on:\n  'module::{s}.parent.trg': ['table::{s}.child']\n");
        let said = rename_leaving_a_trigger(engine, &list, &keyed);
        assert_eq!(names_a_trigger(&said, "schema/trg.yml").len(), 1, "{said}");
        assert_eq!(names_a_trigger(&said, "schema/w.yml").len(), 1, "{said}");
    }
    assert_eq!(
        wrong,
        Vec::<&str>::new(),
        "the own file is told to change a line it does not hold"
    );
}

/// The project the written files make is the one the renderer's spelling is
/// judged in: a trigger moved onto `column::app.new` has the legacy name
/// `column::app.new.c`, which is also how `column::app.new.c` (a column of
/// another table) would be typed, so the renderer writes `object::` for it
/// (DEC-2469.8) and the cross-file check must read that spelling, not the old one.
#[test]
fn the_renderers_spelling_is_what_the_cross_file_check_reads() {
    let p = Project::new(MSSQL);
    p.write(
        "n.yml",
        "table: app.new\ncolumns:\n  c: {type: int, nullable: false}\n",
    );
    p.write(
        "old.yml",
        "table: dbo.old\ncolumns:\n  id: {type: int, nullable: false}\n",
    );
    p.write(
        "trg.yml",
        "trigger: dbo.c\non: dbo.old\ndepends_on: ['column::app.new.c']\n\
         definition: |-\n  AFTER INSERT AS SELECT 1\n",
    );
    p.record();
    p.edit("old.yml", "table: dbo.old\n", "table: column::app.new\n");
    let said = p.ok(&["rename-table", "dbo.old", "column::app.new"]);
    let trigger = p.read("trg.yml");
    assert!(
        trigger.contains("on: \"column::app.new\""),
        "{trigger}\n{said}"
    );
    assert!(trigger.contains("object::"), "{trigger}\n{said}");
    // The written text reads back as what was meant: nothing is ambiguous.
    p.ok(&["validate"]);
}

/// A moved name can change how an entry of a file the walk leaves alone must be
/// spelled: the trigger moved onto the table `column::app.new` is also called
/// `column::app.new.c`, the typed spelling a view holds for the column. That is
/// a shape almost nobody has, and nothing writes the view for the user, so the
/// rename stops at the load error of the project it would leave, before any
/// file is written, and the message says what to write (DEC-3325.3).
fn moved_trigger_project(view: &str) -> Project {
    let p = Project::new(MSSQL);
    p.write(
        "n.yml",
        "table: app.new\ncolumns:\n  c: {type: int, nullable: false}\n",
    );
    p.write(
        "old.yml",
        "table: dbo.old\ncolumns:\n  id: {type: int, nullable: false}\n",
    );
    p.write(
        "trg.yml",
        "trigger: dbo.c\non: dbo.old\ndefinition: |-\n  AFTER INSERT AS SELECT 1\n",
    );
    p.write("w.yml", &format!("view: dbo.w\n{view}"));
    p.record();
    p.edit("old.yml", "table: dbo.old\n", "table: column::app.new\n");
    p
}

const AMBIGUOUS_VIEW: &str =
    "depends_on: ['column::app.new.c']\ndefinition: |-\n  SELECT 1 AS one\n";
const REMEDY: &str = r#"object::{"root":{"column":"app.new.c"},"part":"whole"}"#;

/// A message as one line: the report breaks lines and draws a margin.
fn flat(o: &Output) -> String {
    text(o)
        .replace('│', " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// The load error, naming the file and the entry, with every file's bytes (declarations and identity files) as they were.
fn assert_the_load_error(p: &Project) {
    let before = p.snapshot();
    let o = p.run(&["rename-table", "dbo.old", "column::app.new"]);
    let said = flat(&o);
    assert_eq!(code(&o), 1, "{said}");
    assert!(
        said.contains("schema/w.yml") || said.contains("schema\\w.yml"),
        "{said}"
    );
    assert!(
        said.contains("`depends_on` item `column::app.new.c`"),
        "{said}"
    );
    assert!(said.contains("ambiguous"), "{said}");
    assert_eq!(p.snapshot(), before, "nothing is written");
}

#[test]
fn a_spelling_a_moved_name_makes_ambiguous_is_a_load_error_before_any_write() {
    assert_the_load_error(&moved_trigger_project(AMBIGUOUS_VIEW));
}

/// A comment in the view changes nothing: the view is not a file the rename has
/// to change, so no hint about canonical form can stand in for the message.
#[test]
fn a_comment_in_the_view_changes_neither_the_error_nor_the_files() {
    let p = moved_trigger_project(AMBIGUOUS_VIEW);
    // After `record`, which formats: the comment is there at the rename.
    let canonical = p.read("w.yml");
    p.write("w.yml", &format!("# kept\n{canonical}"));
    assert!(p.read("w.yml").starts_with("# kept\n"));
    assert_the_load_error(&p);
}

/// A view the walk DOES change (it holds `table::dbo.old`, which follows the
/// rename) and that also holds the entry the move makes ambiguous, with a comment
/// in it, so it is not canonical. Two things are wrong with it and the one the
/// user can act on first is the `fmt` line: formatting it is enough, the renderer
/// then spells both entries for the names after. The load error of the half-written
/// project must not be what is read (DEC-3325.3).
#[test]
fn a_changed_view_that_is_not_canonical_gets_the_fmt_line_not_the_ambiguity() {
    let view =
        "depends_on: ['table::dbo.old', 'column::app.new.c']\ndefinition: |-\n  SELECT 1 AS one\n";
    let p = moved_trigger_project(view);
    let canonical = p.read("w.yml");
    p.write("w.yml", &format!("# kept\n{canonical}"));
    let before = p.snapshot();
    let o = p.run(&["rename-table", "dbo.old", "column::app.new"]);
    let said = flat(&o);
    assert_eq!(code(&o), 2, "{said}");
    assert!(said.contains("not in canonical form"), "{said}");
    assert!(said.contains("fmt"), "{said}");
    assert!(said.contains("nothing was written"), "{said}");
    assert!(!said.contains("ambiguous"), "{said}");
    assert_eq!(p.snapshot(), before, "nothing is written");
    // The line it prints, run, lets the retry succeed: both entries are spelled
    // for the names after, and the project validates.
    p.ok(&["fmt", &p.dir.join("schema/w.yml").display().to_string()]);
    p.ok(&["rename-table", "dbo.old", "column::app.new"]);
    assert!(p.read("w.yml").contains("table::column::app.new"));
    p.ok(&["validate"]);
}

/// The entry written as `object::` by hand is enough: the rename then succeeds,
/// leaves the view as the user wrote it, and the project validates. `fmt` before
/// the rename would write the short spelling back, so none runs here.
#[test]
fn an_entry_written_as_object_by_hand_lets_the_rename_succeed() {
    for comment in ["", "# kept\n"] {
        let p = moved_trigger_project(AMBIGUOUS_VIEW);
        p.write(
            "w.yml",
            &format!("{comment}view: dbo.w\ndepends_on: ['{REMEDY}']\ndefinition: |-\n  SELECT 1 AS one\n"),
        );
        let view = p.read("w.yml");
        p.ok(&["rename-table", "dbo.old", "column::app.new"]);
        assert_eq!(p.read("w.yml"), view);
        p.ok(&["validate"]);
    }
}

/// The shape already on disk (the trigger on the table `column::app.new`), for
/// `validate` outside any rename.
fn the_shape_on_disk(entry: &str) -> Project {
    let p = Project::new(MSSQL);
    p.write(
        "n.yml",
        "table: app.new\ncolumns:\n  c: {type: int, nullable: false}\n",
    );
    p.write(
        "old.yml",
        "table: column::app.new\ncolumns:\n  id: {type: int, nullable: false}\n",
    );
    p.write(
        "trg.yml",
        "trigger: column::app.c\non: \"column::app.new\"\ndefinition: |-\n  AFTER INSERT AS SELECT 1\n",
    );
    p.write(
        "w.yml",
        &format!("view: dbo.w\ndepends_on: ['{entry}']\ndefinition: |-\n  SELECT 1 AS one\n"),
    );
    p
}

/// `validate` refuses the typed spelling of the shape and accepts the `object::`
/// one, which is what the docs tell the user to write.
#[test]
fn validate_refuses_the_ambiguous_entry_and_accepts_the_object_form() {
    let o = the_shape_on_disk("column::app.new.c").run(&["validate"]);
    let said = flat(&o);
    assert!(
        said.contains("`depends_on` item `column::app.new.c`"),
        "{said}"
    );
    assert!(said.contains("ambiguous"), "{said}");
    the_shape_on_disk(REMEDY).ok(&["validate"]);
}

/// The natural shape of the same file: no name holds `::`, so no entry changes
/// meaning and the view is neither refused nor rewritten.
#[test]
fn a_file_whose_spelling_does_not_change_is_not_rewritten_or_listed() {
    let p = Project::new(MSSQL);
    p.write(
        "t.yml",
        "table: dbo.cust\ncolumns:\n  c: {type: int, nullable: false}\n",
    );
    p.write(
        "old.yml",
        "table: dbo.old\ncolumns:\n  id: {type: int, nullable: false}\n",
    );
    p.write(
        "trg.yml",
        "trigger: dbo.c\non: dbo.old\ndefinition: |-\n  AFTER INSERT AS SELECT 1\n",
    );
    p.record();
    // After `record`, which formats: the view stays as the user wrote it.
    p.write(
        "w.yml",
        "view: dbo.w\ndepends_on: ['column::dbo.cust.c']\ndefinition: |-\n  SELECT 1 AS one\n",
    );
    let before = p.read("w.yml");
    p.edit("old.yml", "table: dbo.old\n", "table: dbo.cust2\n");
    let said = p.ok(&["rename-table", "dbo.old", "dbo.cust2"]);
    assert_eq!(p.read("w.yml"), before);
    assert!(!said.contains("w.yml"), "{said}");
    p.ok(&["validate"]);
}

/// A file outside the rename that holds a `depends_on` and is not canonical
/// (a comment `fmt` would drop) is no obstacle while its text would not change:
/// it is neither rewritten nor a reason to refuse.
#[test]
fn an_unrelated_uncanonical_file_with_a_depends_on_is_neither_rewritten_nor_a_refusal() {
    let p = Project::standard(POSTGRES);
    p.write(
        "other.yml",
        "table: app.other\ncolumns:\n  id: {type: integer, nullable: false}\n",
    );
    p.record();
    let view = "# kept by hand\nview: app.u\ndepends_on: ['table::app.other']\n\
                definition: |-\n  SELECT 1 AS one\n";
    p.write("u.yml", view);
    p.edit("parent.yml", "\n  code:\n", "\n  label:\n");
    let said = p.ok(&["rename", "app.parent.code", "label"]);
    assert_eq!(p.read("u.yml"), view);
    assert!(!said.contains("u.yml"), "{said}");
    assert!(!said.contains("not canonical"), "{said}");
}

/// Nothing the walk changed means no name moved: the same file is left alone
/// and the rename is recorded.
#[test]
fn a_rename_the_walk_changes_nothing_for_leaves_an_uncanonical_depends_on_file_alone() {
    let p = Project::standard(POSTGRES);
    p.write(
        "other.yml",
        "table: app.other\ncolumns:\n  id: {type: integer, nullable: false}\n  \
         extra: {type: integer}\n",
    );
    p.record();
    let view = "# kept by hand\nview: app.u\ndepends_on: ['table::app.other']\n\
                definition: |-\n  SELECT 1 AS one\n";
    p.write("u.yml", view);
    p.edit("other.yml", "\n  extra:", "\n  more:");
    let said = p.ok(&["rename", "app.other.extra", "more"]);
    assert_eq!(p.read("u.yml"), view);
    assert!(!said.contains("not canonical"), "{said}");
}

#[test]
fn a_policy_role_list_follows_a_role_rename() {
    let p = Project::new(POSTGRES);
    p.write(
        "guarded.yml",
        "table: app.guarded\ncolumns:\n  id: {type: integer, nullable: false}\n\
         row_security:\n  enabled: true\nrow_policies:\n  p:\n    command: all\n    \
         to: [reader]\n    using: id > 0\n",
    );
    p.write(
        "reader.yml",
        "role: reader\ngrants:\n  app.guarded: [select]\n  schema::app: [usage]\n",
    );
    p.record();
    p.edit("reader.yml", "role: reader\n", "role: auditor\n");
    let said = p.ok(&["rename-role", "reader", "auditor"]);
    assert!(
        said.contains(&format!(
            "  {}: row_policies.p.to\n",
            native("schema/guarded.yml")
        )),
        "{said}"
    );
    let table = p.read("guarded.yml");
    assert!(table.contains("auditor"), "{table}");
    assert!(!table.contains("reader"), "{table}");
}

#[test]
fn a_name_declared_again_is_left_and_said() {
    let p = Project::standard(MSSQL);
    p.edit("parent.yml", "\n  code:\n", "\n  label:\n");
    // A computed column takes the old name, so a use of it may mean that one.
    p.edit(
        "parent.yml",
        "\nprimary_key:",
        "\ncomputed:\n  code: {expression: 'id + 1'}\n\nprimary_key:",
    );
    let (parent, child) = (p.read("parent.yml"), p.read("child.yml"));
    let said = p.ok(&["rename", "dbo.parent.code", "label"]);
    assert!(
        said.contains("`code` in `foreign_keys.fk_child.references` is left as written"),
        "{said}"
    );
    assert_eq!(p.read("child.yml"), child);
    // The reference rows are keyed by the same name, and stay too.
    assert_eq!(p.read("parent.yml"), parent);
}

#[test]
fn pbps_yml_is_listed_and_unchanged() {
    let p = Project::standard(POSTGRES);
    let config = "dialect: postgres\nconsumers:\n  report:\n    uses: [app.parent.code]\n    \
                  writes: [app.child.id]\n";
    std::fs::write(p.dir.join("pbps.yml"), config).unwrap();
    p.edit("parent.yml", "\n  code:\n", "\n  label:\n");
    let said = p.ok(&["rename", "app.parent.code", "label"]);
    assert!(
        said.contains("`consumers.report.uses` still names `app.parent.code`"),
        "{said}"
    );
    assert!(!said.contains("consumers.report.writes"), "{said}");
    assert_eq!(
        std::fs::read_to_string(p.dir.join("pbps.yml")).unwrap(),
        config
    );
}

#[test]
fn a_role_granted_on_both_table_names_keeps_both_and_the_rest_is_carried() {
    let p = Project::standard(MSSQL);
    p.edit("parent.yml", "table: dbo.parent\n", "table: dbo.master\n");
    p.edit(
        "reader.yml",
        "  dbo.parent: [select]\n",
        "  dbo.master: [update]\n  dbo.parent: [select]\n",
    );
    let role = p.read("reader.yml");
    let said = p.ok(&["rename-table", "dbo.parent", "dbo.master"]);
    assert_eq!(p.read("reader.yml"), role);
    assert!(p.read("child.yml").contains("references: dbo.master(code)"));
    assert!(
        said.contains(
            "`dbo.parent` in `grants` is left as written: another entry there has, or would \
             get, the same name"
        ),
        "{said}"
    );
    assert!(said.contains("`validate` still reports:"), "{said}");
    assert!(said.contains("grants on `dbo.parent`"), "{said}");
    // The rename is recorded: only the entry is left to the user.
    p.edit(
        "reader.yml",
        "  dbo.master: [update]\n  dbo.parent: [select]\n",
        "  dbo.master: [select, update]\n",
    );
    p.ok(&["validate"]);
}

#[test]
fn a_row_holding_both_cells_keeps_both_and_the_rest_is_carried() {
    let p = Project::standard(MSSQL);
    p.edit("parent.yml", "\n  code:\n", "\n  label:\n");
    p.edit("parent.yml", "{code: a}", "{code: a, label: b}");
    p.ok(&["fmt"]);
    let said = p.ok(&["rename", "dbo.parent.code", "label"]);
    let parent = p.read("parent.yml");
    assert!(
        parent.contains("code: a") && parent.contains("label: b"),
        "{parent}"
    );
    assert!(parent.contains("[label]"), "{parent}");
    assert!(
        said.contains("`code` in `data.rows` is left as written: another entry there"),
        "{said}"
    );
    assert!(said.contains("`validate` still reports:"), "{said}");
    assert!(said.contains("row `1` sets `code`"), "{said}");
    // Warnings and notes stay with `pbps validate`.
    assert!(!said.contains("did not check"), "{said}");
}

/// #3354: whether the result is valid is `validate`'s, not the writer's.
#[test]
fn a_result_validate_refuses_is_written_and_its_finding_is_printed() {
    let p = Project::new(MSSQL);
    let plain =
        |name: &str| format!("table: {name}\ncolumns:\n  id: {{type: int, nullable: false}}\n");
    let old = format!(
        "{}computed:\n  c: {{expression: 'id + 1'}}\n",
        plain("dbo.old")
    );
    p.write("old.yml", &old);
    p.write("u.yml", &plain("dbo.u"));
    p.write("w.yml", &plain("dbo.w"));
    p.record();
    p.edit("old.yml", "table: dbo.old\n", "table: dbo.new\n");
    let with_owners = format!(
        "{}depends_on:\n  generation::dbo.old.c: [table::dbo.u]\n  \
         'object::{{\"root\":{{\"table\":\"dbo.old\"}},\"part\":{{\"computed\":\"c\"}}}}': \
         [table::dbo.w]\n",
        p.read("old.yml")
    );
    p.write("old.yml", &with_owners);
    p.ok(&["fmt"]);
    let said = p.ok(&["rename-table", "dbo.old", "dbo.new"]);
    let new = p.read("old.yml");
    assert!(!new.contains("dbo.old"), "{new}");
    assert!(said.contains("updated "), "{said}");
    assert!(said.contains("`validate` still reports:"), "{said}");
    assert!(
        said.contains("duplicate dependency owner after normalization"),
        "{said}"
    );
    // Nothing of the walk's was left: these two are not the same entry to it.
    assert!(!said.contains("left as written"), "{said}");
}

/// #3354's negative: two renames the identity cannot read write nothing.
#[test]
fn renames_identity_cannot_read_write_nothing() {
    for (from, to, declared) in [
        (["code", "id"], ["x", "x"], "x"),
        (["code", "code"], ["x", "y"], "x"),
    ] {
        let p = Project::standard(POSTGRES);
        p.edit("parent.yml", "\n  code:\n", &format!("\n  {declared}:\n"));
        if to[1] == "y" {
            p.edit(
                "parent.yml",
                "\nprimary_key:",
                "\n  y: {type: text}\n\nprimary_key:",
            );
        } else {
            p.edit(
                "parent.yml",
                "\n  id:\n    type: integer\n    nullable: false\n",
                "\n",
            );
        }
        p.ok(&["fmt"]);
        let before = p.snapshot();
        let o = p.run(&[
            "intent",
            "--rename",
            &format!("app.parent.{}", from[0]),
            to[0],
            "--rename",
            &format!("app.parent.{}", from[1]),
            to[1],
        ]);
        assert_eq!(code(&o), 2, "{}", text(&o));
        assert!(
            text(&o).contains("nothing says which one you meant"),
            "{}",
            text(&o)
        );
        assert_eq!(p.snapshot(), before);
    }
}

/// Two triggers of one name on two tables meet once the rename is done: SQL Server keeps
/// them in one namespace, so `validate` refuses the result and the rename is refused
/// whole, with every file and identity as it was. (They used to be left as written and
/// listed; a name collision is no longer written, DEC-3325.7.)
#[test]
fn two_triggers_of_one_name_that_would_meet_refuse_the_rename_whole() {
    let p = Project::new(MSSQL);
    let trigger = |on: &str, n: u8| {
        format!("trigger: dbo.audit\non: dbo.{on}\ndefinition: |-\n  AFTER INSERT AS SELECT {n}\n")
    };
    p.write(
        "p.yml",
        "table: dbo.old\ncolumns:\n  id: {type: int, nullable: false}\n",
    );
    p.write("a.yml", &trigger("old", 1));
    p.write(
        "v.yml",
        "view: dbo.v\ndepends_on: ['module::dbo.old.audit']\ndefinition: |-\n  SELECT 1 AS one\n",
    );
    p.record();
    p.edit("p.yml", "table: dbo.old\n", "table: dbo.new\n");
    p.write("b.yml", &trigger("new", 2));
    p.ok(&["fmt"]);
    refused(
        &p,
        &["rename-table", "dbo.old", "dbo.new"],
        "`dbo.new.audit` and `dbo.old.audit` are both declared as `dbo.audit`",
    );
}

/// What the walk carries is what is checked: a table's key the user edited first to
/// `dbo.new`, and another table's `history:` still naming `dbo.old`. The rename carries
/// the history slot to `dbo.new`, which a declared table holds; asked of the keys alone
/// the project looked clean (round 5). Refused before anything is written.
#[test]
fn a_reference_the_rename_carries_into_a_taken_name_is_refused() {
    let p = Project::new(MSSQL);
    let versioned = |history: &str| {
        format!(
            "table: dbo.t\ncolumns:\n  id: {{type: int, nullable: false}}\n  vf: {{type: datetime2(7), nullable: false}}\n  vt: {{type: datetime2(7), nullable: false}}\n\nprimary_key: [id]\n\nsystem_time:\n  period: [vf, vt]\n  versioning:\n    history: {history}\n"
        )
    };
    p.write(
        "p.yml",
        "table: dbo.old\ncolumns:\n  id: {type: int, nullable: false}\n",
    );
    p.write("t.yml", &versioned("dbo.t_history"));
    p.record();
    p.edit("p.yml", "table: dbo.old\n", "table: dbo.new\n");
    p.write("t.yml", &versioned("dbo.old"));
    p.ok(&["fmt"]);
    refused(
        &p,
        &["rename-table", "dbo.old", "dbo.new"],
        "as its history table",
    );
    // Positive: with the history on a name nothing holds, the same rename goes through.
    p.write("t.yml", &versioned("dbo.t_history"));
    p.ok(&["fmt"]);
    p.ok(&["rename-table", "dbo.old", "dbo.new"]);
}

/// A routine declared without the argument list PostgreSQL needs is a problem of its
/// own, not a name two things hold: an unrelated rename carries and lists it
/// (DEC-3325.4) instead of refusing as `rename.new-exists`.
#[test]
fn a_routine_shape_problem_does_not_refuse_an_unrelated_rename() {
    let p = Project::standard(POSTGRES);
    p.write(
        "g.yml",
        "function: app.g\ndefinition: |-\n  RETURNS int LANGUAGE sql AS $$ SELECT 1 $$\n",
    );
    let said = p.ok(&["rename", "app.parent.code", "label"]);
    assert!(said.contains("updated "), "{said}");
    assert!(!said.contains("rename.new-exists"), "{said}");
    assert!(said.contains("without an argument list"), "{said}");
}

/// A type rename carries nothing, so it neither walks nor asks `validate`.
#[test]
fn a_type_rename_walks_nothing_and_lists_nothing() {
    let p = Project::standard(POSTGRES);
    p.write("mood.yml", "enum: app.mood\nvalues: [happy, sad]\n");
    p.record();
    p.edit("mood.yml", "enum: app.mood\n", "enum: app.feeling\n");
    // A problem `validate` would report, which this command does not.
    p.edit("reader.yml", "app.parent:", "app.gone:");
    let (reader, child) = (p.read("reader.yml"), p.read("child.yml"));
    let said = p.ok(&["intent", "--rename-type", "app.mood", "app.feeling"]);
    assert!(said.contains("updated "), "{said}");
    assert!(!said.contains("`validate` still reports"), "{said}");
    assert!(!said.contains("SQL text"), "{said}");
    assert_eq!(p.read("reader.yml"), reader);
    assert_eq!(p.read("child.yml"), child);
}

/// Both readings of a name that a computed column took validate, so the line
/// the walk prints is the only signal there is.
#[test]
fn a_name_held_again_is_listed_though_validate_has_nothing_to_say() {
    let p = Project::new(MSSQL);
    p.write(
        "parent.yml",
        "table: dbo.parent\ncolumns:\n  id: {type: int, nullable: false}\n  \
         code: {type: int, nullable: false}\nunique:\n  uq: [code]\n",
    );
    p.write(
        "child.yml",
        "table: dbo.child\ncolumns:\n  id: {type: int, nullable: false}\nforeign_keys:\n  \
         fk:\n    columns: [id]\n    references: dbo.parent(code)\n",
    );
    p.record();
    p.edit("parent.yml", "\n  code:", "\n  label:");
    p.edit(
        "parent.yml",
        "\nunique:",
        "\ncomputed:\n  code: {expression: 'id + 1'}\n\nunique:",
    );
    let said = p.ok(&["rename", "dbo.parent.code", "label"]);
    assert!(
        said.contains("`code` in `unique.uq` is left as written: the declarations have it again"),
        "{said}"
    );
    assert!(
        said.contains("`code` in `foreign_keys.fk.references` is left as written"),
        "{said}"
    );
    assert!(!said.contains("`validate` still reports"), "{said}");
    p.ok(&["validate"]);
}

#[test]
fn a_trigger_on_a_table_name_declared_again_is_listed_on_every_engine() {
    for engine in ENGINES {
        let p = Project::new(engine);
        let s = engine.schema;
        let table = format!(
            "table: {s}.old\ncolumns:\n  id: {{type: {}, nullable: false}}\n",
            engine.int
        );
        p.write("old.yml", &table);
        write_trigger(&p, engine, "old");
        p.write("w.yml", &view_on_trigger(engine, "old"));
        p.record();
        let (trigger, view) = (p.read("trg.yml"), p.read("w.yml"));
        p.edit(
            "old.yml",
            &format!("table: {s}.old\n"),
            &format!("table: {s}.new\n"),
        );
        // A view keeps the old name, so the trigger may mean that one. (A second
        // table cannot: identity would then not read this as a rename.)
        p.write(
            "again.yml",
            &format!("view: {s}.old\ndefinition: |-\n  SELECT 1 AS one\n"),
        );
        p.ok(&["fmt"]);
        let said = p.ok(&["rename-table", &format!("{s}.old"), &format!("{s}.new")]);
        assert_eq!(p.read("trg.yml"), trigger);
        assert_eq!(p.read("w.yml"), view);
        assert!(
            said.contains(&format!(
                "`{s}.old` in `on` is left as written: the declarations have it again"
            )),
            "{said}"
        );
        assert!(said.contains(&native("schema/trg.yml")), "{said}");
        assert!(
            said.contains(&format!(
                "`depends_on` names trigger `{s}.old.trg`, which is left as written"
            )),
            "{said}"
        );
        assert!(said.contains(&native("schema/w.yml")), "{said}");
    }
}

#[test]
fn a_trusted_role_that_names_the_old_role_is_listed_and_not_rewritten() {
    let config = |roles: &str| format!("dialect: postgres\ntrusted_roles: [{roles}]\n");
    let rename_role = |roles: &str| {
        let p = Project::standard(POSTGRES);
        std::fs::write(p.dir.join("pbps.yml"), config(roles)).unwrap();
        p.edit("reader.yml", "role: reader\n", "role: auditor\n");
        let said = p.ok(&["rename-role", "reader", "auditor"]);
        let after = std::fs::read_to_string(p.dir.join("pbps.yml")).unwrap();
        assert_eq!(after, config(roles), "the entry is listed, not rewritten");
        said
    };
    let said = rename_role("reader, other");
    assert!(
        said.contains(
            "`trusted_roles` still names `reader` (role `reader` is now `auditor`); edit it by hand"
        ),
        "{said}"
    );
    // Negative: another role in the set is none of this rename's business.
    let said = rename_role("other");
    assert!(!said.contains("trusted_roles"), "{said}");
    // Negative: so is a rename of a column, whatever the set holds.
    let p = Project::standard(POSTGRES);
    std::fs::write(p.dir.join("pbps.yml"), config("reader")).unwrap();
    p.edit("parent.yml", "\n  code:\n", "\n  label:\n");
    let said = p.ok(&["rename", "app.parent.code", "label"]);
    assert!(!said.contains("trusted_roles"), "{said}");
}

/// A partition has no column of its own: `app.ev_rest.ts` is `app.ev.ts`, and the
/// consumer binding reads it so, so the contract is listed whichever it spells.
#[test]
fn a_contract_naming_a_partition_root_column_through_a_leaf_is_listed() {
    let config = "dialect: postgres\nconsumers:\n  report:\n    uses: [app.ev_rest.ts]\n  \
                  other:\n    uses: [app.ev_rest.id]\npolicies:\n  suppress:\n    - rule: \
                  naming.table\n      on: app.ev_rest.ts\n      reason: kept\n";
    let p = Project::new(POSTGRES);
    std::fs::write(p.dir.join("pbps.yml"), config).unwrap();
    p.write(
        "ev.yml",
        "table: app.ev\ncolumns:\n  id: {type: integer, nullable: false}\n  \
         ts: {type: date, nullable: false}\nprimary_key: [id, ts]\npartition_by: [ts]\n\
         partitions:\n  ev_rest: default\n",
    );
    p.record();
    let recorded = std::fs::read_to_string(p.dir.join("pbps.yml")).unwrap();
    p.edit("ev.yml", "\n  ts:\n", "\n  at:\n");
    let said = p.ok(&["rename", "app.ev.ts", "at"]);
    for at in ["consumers.report.uses", "policies.suppress `naming.table`"] {
        // The entry as it is written, the leaf, not the root's name.
        let line = format!(
            "`{at}` still names `app.ev_rest.ts` (column `app.ev.ts` is now `at`); edit it by hand"
        );
        assert!(said.contains(&line), "{said}");
    }
    // Negative: another column of the same leaf is none of this rename's business.
    assert!(!said.contains("consumers.other"), "{said}");
    assert_eq!(
        std::fs::read_to_string(p.dir.join("pbps.yml")).unwrap(),
        recorded
    );
}

/// DEC-3325.3 keeps the mode, and nothing pinned it.
#[cfg(unix)]
#[test]
fn a_rename_keeps_the_mode_of_every_file_it_rewrites_and_leaves_no_temp() {
    use std::os::unix::fs::PermissionsExt as _;
    let p = Project::standard(POSTGRES);
    p.edit("parent.yml", "\n  code:\n", "\n  label:\n");
    let modes = [("parent.yml", 0o600), ("child.yml", 0o640)];
    for (name, bits) in modes {
        std::fs::set_permissions(p.path(name), std::fs::Permissions::from_mode(bits)).unwrap();
    }
    p.ok(&["rename", "app.parent.code", "label"]);
    for (name, bits) in modes {
        let mode = std::fs::metadata(p.path(name))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, bits, "{name}");
    }
    let left: Vec<String> = std::fs::read_dir(p.path(""))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with(".pbps"))
        .collect();
    assert!(left.is_empty(), "{left:?}");
}

/// Files that change are told apart from files that do not by their place, so
/// what is written to one must not depend on which of its neighbours changed.
#[test]
fn a_rewrite_is_the_same_whatever_files_it_changes() {
    let p = Project::new(POSTGRES);
    p.write(
        "parent.yml",
        "table: app.parent\ncolumns:\n  code: {type: integer, nullable: false}\n\
         primary_key: [code]\n",
    );
    let files = 30;
    let refers = |n: usize| n.is_multiple_of(3);
    for n in 0..files {
        let fk = if refers(n) {
            format!(
                "foreign_keys:\n  fk{n:02}:\n    columns: [p]\n    references: app.parent(code)\n"
            )
        } else {
            String::new()
        };
        p.write(
            &format!("c{n:02}.yml"),
            &format!("table: app.c{n:02}\ncolumns:\n  p: {{type: integer}}\n{fk}"),
        );
    }
    p.record();
    p.edit("parent.yml", "\n  code:\n", "\n  label:\n");
    p.edit("parent.yml", "primary_key: [code]", "primary_key: [label]");
    let before: Vec<String> = (0..files)
        .map(|n| p.read(&format!("c{n:02}.yml")))
        .collect();
    p.ok(&["rename", "app.parent.code", "label"]);
    for (n, before) in before.iter().enumerate() {
        let after = p.read(&format!("c{n:02}.yml"));
        if refers(n) {
            assert_eq!(
                *after,
                before.replace("parent(code)", "parent(label)"),
                "c{n:02}"
            );
        } else {
            // Negative: a file the rename does not touch is not rewritten.
            assert_eq!(after, *before, "c{n:02}");
        }
    }
    p.ok(&["validate"]);
}

/// `chmod` on the identity directory and what is under it, so that no file can
/// be created or replaced there. Gives false where the user can write anyway
/// (a superuser), and then there is no failure to test.
#[cfg(unix)]
fn close_ids(p: &Project, closed: bool) -> bool {
    use std::os::unix::fs::PermissionsExt as _;
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        out.push(dir.to_path_buf());
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(&path, out);
            }
        }
    }
    let mut dirs = Vec::new();
    walk(&p.dir.join(".pbps/ids"), &mut dirs);
    // Children before parents, so a closed parent never hides a child.
    for dir in dirs.iter().rev() {
        let bits = if closed { 0o555 } else { 0o755 };
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(bits)).unwrap();
    }
    let probe = p.dir.join(".pbps/ids/.probe");
    let writable = std::fs::write(&probe, "").is_ok();
    let _ = std::fs::remove_file(&probe);
    !(closed && writable)
}

/// #3398 item 4: the declarations are written before the identity files, so an
/// identity write that fails leaves the rename half done. The output says which
/// files were written and that the same command finishes it, as a failure inside
/// the declarations does.
#[cfg(unix)]
#[test]
fn a_failed_identity_write_lists_the_declarations_already_written() {
    for engine in ENGINES {
        let p = Project::standard(engine);
        let s = engine.schema;
        p.edit("parent.yml", "\n  code:\n", "\n  label:\n");
        if !close_ids(&p, true) {
            close_ids(&p, false);
            return;
        }
        let o = p.run(&["rename", &format!("{s}.parent.code"), "label"]);
        let said = text(&o);
        close_ids(&p, false);
        assert_eq!(code(&o), 1, "{said}");
        assert!(
            said.contains("already written: ")
                && said.contains(&native("schema/child.yml"))
                && said.contains("the rename is not recorded, so run the same command again"),
            "{said}"
        );
        // The declarations are carried; the rerun records the rename.
        assert!(p.read("child.yml").contains("parent(label)"));
        p.ok(&["rename", &format!("{s}.parent.code"), "label"]);
        p.ok(&["validate"]);
        p.ok(&["plan", "--check"]);
    }
}

/// Item 4's negative: where no declaration was rewritten, the error is the bare
/// one it always was.
#[cfg(unix)]
#[test]
fn a_failed_identity_write_with_nothing_rewritten_prints_the_bare_error() {
    let p = Project::standard(POSTGRES);
    // The column is renamed in its own table only: nothing else names it.
    p.edit("child.yml", "\n  parent_code:", "\n  owner_code:");
    p.edit(
        "child.yml",
        "columns: [parent_code]",
        "columns: [owner_code]",
    );
    if !close_ids(&p, true) {
        close_ids(&p, false);
        return;
    }
    let o = p.run(&["rename", "app.child.parent_code", "owner_code"]);
    let said = text(&o);
    close_ids(&p, false);
    assert_eq!(code(&o), 1, "{said}");
    assert!(!said.contains("already written"), "{said}");
    assert!(!said.contains("the rename is not recorded"), "{said}");
    assert!(!said.contains("no declaration was written"), "{said}");
}

/// A project whose one declaration the rename must change is not canonical, and
/// whose batch (`code` and `id` both renamed to `x`) has an identity blocker.
fn blocked_batch_beside_a_file_to_change() -> Project {
    let p = Project::standard(POSTGRES);
    p.edit("parent.yml", "\n  code:\n", "\n  x:\n");
    p.edit(
        "parent.yml",
        "\n  id:\n    type: integer\n    nullable: false\n",
        "\n",
    );
    p.ok(&["fmt"]);
    let child = p.read("child.yml");
    p.write("child.yml", &format!("# kept by hand\n{child}"));
    p
}

const BLOCKED: [&str; 7] = [
    "intent",
    "--rename",
    "app.parent.code",
    "x",
    "--rename",
    "app.parent.id",
    "x",
];

/// #3398 item 6: the refusal of the rewrite is shown beside the identity blocker,
/// so the `fmt` step is not learned of a run later.
#[test]
fn a_pending_rewrite_refusal_is_shown_beside_an_identity_blocker() {
    let p = blocked_batch_beside_a_file_to_change();
    let before = p.snapshot();
    let o = p.run(&BLOCKED);
    let said = text(&o);
    assert_eq!(code(&o), 2, "{said}");
    assert!(said.contains("nothing says which one you meant"), "{said}");
    assert!(said.contains("not in canonical form"), "{said}");
    assert!(said.contains(&native("schema/child.yml")), "{said}");
    assert_eq!(p.snapshot(), before);
}

/// The same beside an identity-tree refusal (`child.yml` and `child.yaml` map to
/// one identity file).
#[test]
fn a_pending_rewrite_refusal_is_shown_beside_an_identity_tree_refusal() {
    let p = Project::standard(POSTGRES);
    p.write(
        "child.yaml",
        "table: app.other\ncolumns:\n  id: {type: integer, nullable: false}\nprimary_key: [id]\n",
    );
    p.ok(&["fmt"]);
    p.edit("parent.yml", "\n  code:\n", "\n  label:\n");
    let child = p.read("child.yml");
    p.write("child.yml", &format!("# kept by hand\n{child}"));
    let before = p.snapshot();
    let o = p.run(&["rename", "app.parent.code", "label"]);
    let said = text(&o);
    assert_eq!(code(&o), 1, "{said}");
    assert!(said.contains("are both declared at"), "{said}");
    assert!(said.contains("not in canonical form"), "{said}");
    assert_eq!(p.snapshot(), before);
}

/// Item 6's negatives: a rewrite with nothing pending beside a blocker or an
/// identity-tree refusal prints that alone.
#[test]
fn a_clean_rewrite_beside_a_refusal_prints_the_refusal_alone() {
    let p = blocked_batch_beside_a_file_to_change();
    p.write(
        "child.yml",
        &p.read("child.yml").replacen("# kept by hand\n", "", 1),
    );
    let o = p.run(&BLOCKED);
    let said = text(&o);
    assert_eq!(code(&o), 2, "{said}");
    assert!(said.contains("nothing says which one you meant"), "{said}");
    assert!(!said.contains("canonical"), "{said}");

    let p = Project::standard(POSTGRES);
    p.write(
        "child.yaml",
        "table: app.other\ncolumns:\n  id: {type: integer, nullable: false}\nprimary_key: [id]\n",
    );
    p.ok(&["fmt"]);
    p.edit("parent.yml", "\n  code:\n", "\n  label:\n");
    let o = p.run(&["rename", "app.parent.code", "label"]);
    let said = text(&o);
    assert_eq!(code(&o), 1, "{said}");
    assert!(said.contains("are both declared at"), "{said}");
    assert!(!said.contains("canonical"), "{said}");
}

/// #3398 item 2: a project with no declarations directory gets the problem
/// report `validate` and `plan` print, not a bare listing error.
#[test]
fn a_missing_declarations_directory_is_the_load_error_validate_prints() {
    for engine in ENGINES {
        let p = Project::new(engine);
        std::fs::remove_dir_all(p.dir.join("schema")).unwrap();
        let validate = p.run(&["validate"]);
        let said = String::from_utf8_lossy(&validate.stderr).into_owned();
        // The load error itself: what `validate` adds after it is its own.
        let end = said.find("no declarations directory").expect(&said) + 25;
        let report = said[..end].to_owned();
        assert!(report.contains("pbps::load::io"), "{report}");
        for args in [
            &["rename", "a.b.c", "d"][..],
            &["rename-table", "a.b", "a.c"],
        ] {
            let o = p.run(args);
            let said = text(&o);
            assert_eq!(code(&o), 1, "{said}");
            assert!(said.contains(&report), "{said}");
            assert!(!said.contains("cannot list"), "{said}");
        }
    }
}

/// Item 2's negative: an empty directory is a project with nothing declared, not
/// a missing one.
#[test]
fn an_empty_declarations_directory_is_not_a_missing_one() {
    let p = Project::new(POSTGRES);
    let o = p.run(&["rename-table", "app.a", "app.b"]);
    let said = text(&o);
    assert!(!said.contains("no declarations directory"), "{said}");
    assert!(!said.contains("cannot list"), "{said}");
}

/// #3398 item 5: in a batch that renames a column and its table, the column's
/// rename names the table as it is now, and a contract still spells the old one.
/// The entry is for the column as much as for the table, and the user who edits
/// only what the table's line says would write a column that no longer exists.
#[test]
fn a_contract_on_a_column_is_listed_for_the_table_and_for_the_column_when_the_same_batch_renames_both()
 {
    let config = "dialect: postgres\nconsumers:\n  report:\n    uses: [app.parent.code]\n  \
                  other:\n    uses: [app.parent.id]\n";
    let p = Project::standard(POSTGRES);
    std::fs::write(p.dir.join("pbps.yml"), config).unwrap();
    p.edit("parent.yml", "table: app.parent\n", "table: app.master\n");
    p.edit("parent.yml", "\n  code:\n", "\n  label:\n");
    let said = p.ok(&[
        "intent",
        "--rename-table",
        "app.parent",
        "app.master",
        "--rename",
        "app.master.code",
        "label",
    ]);
    // The entry as the file has it, listed for each rename it is an entry of, so
    // that the user is told the column is `label` now as well as the table
    // `app.master`: following the table's line alone writes a column that is gone.
    let line = |who: &str, entry: &str, what: &str| {
        format!("`consumers.{who}.uses` still names `{entry}` ({what}); edit it by hand")
    };
    let table = "table `app.parent` is now `app.master`";
    let column = "column `app.master.code` is now `label`";
    for what in [table, column] {
        assert_eq!(
            said.matches(&line("report", "app.parent.code", what))
                .count(),
            1,
            "{said}"
        );
    }
    assert!(!said.contains("`app.master.code`; edit"), "{said}");
    // Another column of the renamed table is an entry of the table alone.
    assert_eq!(
        said.matches(&line("other", "app.parent.id", table)).count(),
        1,
        "{said}"
    );
    assert!(!said.contains("`app.parent.id` (column"), "{said}");
}

/// Item 5's negative: a column rename with no table rename prints one line for
/// the entry, as it always did.
#[test]
fn a_contract_on_a_column_gets_one_line_when_its_table_is_not_renamed() {
    let config = "dialect: postgres\nconsumers:\n  report:\n    uses: [app.parent.code]\n";
    let p = Project::standard(POSTGRES);
    std::fs::write(p.dir.join("pbps.yml"), config).unwrap();
    p.edit("parent.yml", "\n  code:\n", "\n  label:\n");
    let said = p.ok(&["rename", "app.parent.code", "label"]);
    assert_eq!(said.matches("edit it by hand").count(), 1, "{said}");
    assert!(
        said.contains("still names `app.parent.code` (column `app.parent.code` is now `label`)"),
        "{said}"
    );
}

/// A list that holds several entries of the renamed name has every one listed, each
/// by its own text and in the list's order, so no place to edit is hidden behind
/// the first; the same text twice is one place, and an entry that is not the
/// renamed column's is none.
#[test]
fn every_matching_entry_of_a_list_is_listed_by_its_own_text() {
    let config = "dialect: postgres\nconsumers:\n  report:\n    uses: [app.ev.ts, app.ev.id, \
                  app.ev_rest.ts]\npolicies:\n  suppress:\n    - rule: naming.table\n      on: \
                  app.ev_rest.ts\n      reason: kept\n";
    let p = Project::new(POSTGRES);
    std::fs::write(p.dir.join("pbps.yml"), config).unwrap();
    p.write(
        "ev.yml",
        "table: app.ev\ncolumns:\n  id: {type: integer, nullable: false}\n  \
         ts: {type: date, nullable: false}\nprimary_key: [id, ts]\npartition_by: [ts]\n\
         partitions:\n  ev_rest: default\n",
    );
    p.record();
    // Written twice after the plan: `plan` itself flags a list with a repeated entry.
    let config = config.replace("app.ev_rest.ts]", "app.ev_rest.ts, app.ev.ts]");
    std::fs::write(p.dir.join("pbps.yml"), config).unwrap();
    p.edit("ev.yml", "\n  ts:\n", "\n  at:\n");
    let said = p.ok(&["rename", "app.ev.ts", "at"]);
    let line = |entry: &str| {
        format!(
            "`consumers.report.uses` still names `{entry}` (column `app.ev.ts` is now `at`); \
             edit it by hand"
        )
    };
    let first = said.find(&line("app.ev.ts")).expect(&said);
    let second = said.find(&line("app.ev_rest.ts")).expect(&said);
    assert!(first < second, "{said}");
    // Once for the text written twice, and none for another column.
    assert_eq!(said.matches(&line("app.ev.ts")).count(), 1, "{said}");
    assert!(!said.contains(&line("app.ev.id")), "{said}");
    assert_eq!(
        said.matches("`consumers.report.uses` still names").count(),
        2,
        "{said}"
    );
}

/// A table rename lists a consumer's column entry of that table by its own text,
/// beside the entry for the table.
#[test]
fn a_table_rename_lists_a_column_entry_of_the_table_by_its_own_text() {
    let config = "dialect: postgres\nconsumers:\n  report:\n    uses: [app.parent, \
                  app.parent.code, app.child]\n";
    let p = Project::standard(POSTGRES);
    std::fs::write(p.dir.join("pbps.yml"), config).unwrap();
    p.edit("parent.yml", "table: app.parent\n", "table: app.master\n");
    let said = p.ok(&["rename-table", "app.parent", "app.master"]);
    for entry in ["app.parent", "app.parent.code"] {
        let line = format!(
            "`consumers.report.uses` still names `{entry}` (table `app.parent` is now \
             `app.master`); edit it by hand"
        );
        assert!(said.contains(&line), "{said}");
    }
    assert!(!said.contains("still names `app.child`"), "{said}");
}

/// #3497: a declarations directory that cannot be looked at is not a missing one.
/// `Path::is_dir()` said so for any metadata error; the real error (here a
/// symlink loop, the same kind of thing as a parent the user cannot traverse) is
/// what the user has to fix, and `validate`, `plan` and `rename` all give it.
#[cfg(unix)]
#[test]
fn an_unreadable_declarations_directory_reports_its_error_not_a_missing_directory() {
    let p = Project::new(POSTGRES);
    let schema = p.dir.join("schema");
    std::fs::remove_dir_all(&schema).unwrap();
    std::os::unix::fs::symlink("schema", &schema).unwrap();
    for args in [
        &["validate"][..],
        &["plan"],
        &["rename", "a.b.c", "d"],
        &["rename-table", "a.b", "a.c"],
    ] {
        let said = text(&p.run(args));
        assert!(said.contains("pbps::load::io"), "{args:?}: {said}");
        assert!(said.contains("symbolic links"), "{args:?}: {said}");
        assert!(
            !said.contains("no declarations directory"),
            "{args:?}: {said}"
        );
    }
}

/// #3497's negatives: a missing `schema` and a `schema` that is a regular file are
/// both a project with no declarations directory, as they always were.
#[test]
fn a_missing_or_regular_file_declarations_directory_is_still_no_declarations_directory() {
    for regular in [false, true] {
        let p = Project::new(POSTGRES);
        let schema = p.dir.join("schema");
        std::fs::remove_dir_all(&schema).unwrap();
        if regular {
            std::fs::write(&schema, "not a directory").unwrap();
        }
        for args in [&["validate"][..], &["plan"], &["rename", "a.b.c", "d"]] {
            let said = text(&p.run(args));
            assert!(
                said.contains("no declarations directory"),
                "regular={regular} {args:?}: {said}"
            );
        }
    }
}

#[test]
fn a_table_whose_name_is_part_of_a_file_name_gets_no_note_and_a_file_named_for_it_does() {
    for engine in ENGINES {
        let s = engine.schema;
        let table = |name: &str| {
            format!(
                "table: {s}.{name}\ncolumns:\n  id: {{type: {}, nullable: false}}\nprimary_key: \
                 [id]\n",
                engine.int
            )
        };
        // `par` is part of `partner.yml` and of the standard `parent.yml`, and is neither.
        let p = Project::standard(engine);
        p.write("partner.yml", &table("par"));
        p.record();
        let said = p.ok(&["rename-table", &format!("{s}.par"), &format!("{s}.pax")]);
        assert!(!said.contains("the file is still"), "{said}");
        // Positive: the file named for the table part, and for the whole name.
        for file in ["par.yml".to_owned(), format!("{s}.par.yml")] {
            let p = Project::standard(engine);
            p.write(&file, &table("par"));
            p.record();
            let said = p.ok(&["rename-table", &format!("{s}.par"), &format!("{s}.pax")]);
            assert!(
                said.contains(&format!("the file is still `{file}`")),
                "{said}"
            );
        }
    }
}

/// The new name is recorded and its declaration was deleted by hand, with no
/// `drop`. The key step would make the rename look possible; the resolver
/// refuses, and it does so before any byte is written.
#[test]
fn a_new_name_recorded_for_a_deleted_declaration_is_refused_before_any_write() {
    for engine in ENGINES {
        let s = engine.schema;
        let p = Project::new(engine);
        let (int, txt) = (engine.int, engine.text);
        p.write(
            "parent.yml",
            &format!(
                "table: {s}.parent\ncolumns:\n  id: {{type: {int}, nullable: false}}\n  \
                 code: {{type: {txt}}}\n  label: {{type: {txt}}}\nprimary_key: [id]\n"
            ),
        );
        p.record();
        p.write(
            "parent.yml",
            &format!(
                "table: {s}.parent\ncolumns:\n  id: {{type: {int}, nullable: false}}\n  \
                 code: {{type: {txt}}}\nprimary_key: [id]\n"
            ),
        );
        p.ok(&["fmt"]);
        p.git(&["add", "-A"]);
        p.git(&["commit", "-qm", "label deleted by hand"]);
        let before = p.snapshot();
        let o = p.run(&["rename", &format!("{s}.parent.code"), "label"]);
        let said = text(&o);
        assert_eq!(code(&o), 2, "{said}");
        assert!(
            said.contains("already exists in the declarations"),
            "{said}"
        );
        assert!(!said.contains("updated "), "{said}");
        assert_eq!(p.snapshot(), before, "{said}");
    }
}

impl Project {
    /// `pbps` as a person types it: no `--no-input`, and a standard input that is
    /// not a terminal, so what keeps it from asking is that nobody is there.
    fn run_plain(&self, args: &[&str], input: &str) -> Output {
        use std::io::Write as _;
        let mut child = Command::new(BIN)
            .arg("--project")
            .arg(&self.dir)
            .args(args)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    }
}

/// `plan` never rewrites the user's YAML except after an explicit answer at the
/// prompt (SPEC 6.2), so a plan that cannot ask asks nothing and writes nothing.
fn pending_rename(engine: Engine) -> Project {
    let p = Project::standard(engine);
    p.edit("parent.yml", "\n  code:\n", "\n  label:\n");
    p
}

fn assert_asks_nothing_and_writes_nothing(p: &Project, o: &Output, engine: Engine) {
    let said = text(o);
    assert_eq!(code(o), 2, "{said}");
    assert!(
        said.contains("could not be decided automatically"),
        "{said}"
    );
    assert!(
        said.contains(&format!("pbps rename {}.parent.code label", engine.schema)),
        "{said}"
    );
    assert!(!said.contains("Which is it?"), "{said}");
    assert!(!said.contains("A rename answer also updates"), "{said}");
    let _ = p;
}

#[test]
fn plan_check_writes_no_declaration() {
    for engine in ENGINES {
        let p = pending_rename(engine);
        let before = p.snapshot();
        // An answer waiting on standard input is not read either.
        let o = p.run_plain(&["plan", "--check"], "1\n");
        assert_asks_nothing_and_writes_nothing(&p, &o, engine);
        assert_eq!(p.snapshot(), before);
        // Positive: the command the output names does carry the names.
        p.ok(&["rename", &format!("{}.parent.code", engine.schema), "label"]);
        assert!(p.read("child.yml").contains("parent(label)"));
    }
}

#[test]
fn no_input_writes_no_declaration() {
    for engine in ENGINES {
        let p = pending_rename(engine);
        let before = p.snapshot();
        let o = p.run(&["plan"]);
        assert_asks_nothing_and_writes_nothing(&p, &o, engine);
        assert_eq!(p.snapshot(), before);
        // Without `--no-input` and with no terminal it is the same.
        let o = p.run_plain(&["plan"], "1\n");
        assert_asks_nothing_and_writes_nothing(&p, &o, engine);
        assert_eq!(p.snapshot(), before);
    }
}

/// A table whose declaration says `renamed_from:` is still recorded under the old
/// name, and so are its columns: the recorded owner of a column is found through the
/// declarations' pending table renames as through the batch's.
#[test]
fn a_column_under_a_table_with_a_pending_rename_is_found_where_it_is_recorded() {
    for engine in ENGINES {
        let s = engine.schema;
        let annotated = || {
            let p = Project::new(engine);
            p.write(
                "parent.yml",
                &format!(
                    "table: {s}.parent\ncolumns:\n  id: {{type: {}, nullable: false}}\n  code: \
                     {{type: {}}}\nprimary_key: [id]\n",
                    engine.int, engine.text
                ),
            );
            p.record();
            p.edit(
                "parent.yml",
                &format!("table: {s}.parent"),
                &format!("table: {s}.master\nrenamed_from: {s}.parent"),
            );
            p
        };
        let p = annotated();
        let said = p.ok(&["rename", &format!("{s}.master.code"), "label"]);
        assert!(
            said.contains(&format!("{s}.master.code -> label")),
            "{said}"
        );
        let file = p.read("parent.yml");
        // The column's key changed, and the table's own annotation is still pending.
        assert!(file.contains("label:") && !file.contains("code:"), "{file}");
        assert!(
            file.contains(&format!("renamed_from: {s}.parent")),
            "{file}"
        );
        let planned = p.ok(&["plan", "--no-input"]);
        assert!(planned.contains("rename column code -> label"), "{planned}");
        // Negative: a column held under neither name is still a typo, and nothing is written.
        let p = annotated();
        refused(
            &p,
            &["rename", &format!("{s}.master.nope"), "label"],
            "likely a typo",
        );
    }
}

#[test]
fn a_blank_new_name_is_refused_as_blank_for_every_kind() {
    for engine in ENGINES {
        let p = Project::standard(engine);
        let s = engine.schema;
        for blank in ["   ", "\t"] {
            refused(
                &p,
                &["rename", &format!("{s}.parent.code"), blank],
                "give the new column name alone",
            );
            refused(
                &p,
                &[
                    "rename-table",
                    &format!("{s}.parent"),
                    &format!("{s}.{blank}"),
                ],
                "give a table name that is not blank",
            );
            if engine.roles {
                refused(
                    &p,
                    &["rename-role", "reader", blank],
                    "give a role name that is not blank",
                );
            }
        }
        // Negative: a role name with padding is not blank and keeps its bytes.
        if engine.roles {
            p.ok(&["rename-role", "reader", " rd "]);
            assert!(
                p.read("reader.yml").contains(" rd "),
                "{}",
                p.read("reader.yml")
            );
        }
    }
}

/// A partitioned parent and a column of it are renamed together; a consumer that
/// names the column through a partition is told, as one naming it through the parent.
#[test]
fn a_consumer_naming_a_partitions_column_is_listed_when_the_parent_is_renamed_too() {
    let p = Project::new(POSTGRES);
    p.write(
        "app.ev.yml",
        "table: app.ev\ncolumns:\n  id: {type: integer, nullable: false}\n  ts: {type: date, \
         nullable: false}\nprimary_key: [id, ts]\npartition_by: [ts]\npartitions:\n  \
         ev_2026_11: {from: ['2026-11-01'], to: ['2026-12-01']}\n  ev_rest: default\n",
    );
    p.record();
    std::fs::write(
        p.dir.join("pbps.yml"),
        "dialect: postgres\nconsumers:\n  c:\n    uses: [app.ev_rest.ts, app.ev.ts, other.t.ts]\n",
    )
    .unwrap();
    let said = p.ok(&[
        "intent",
        "--rename-table",
        "app.ev",
        "app.events",
        "--rename",
        "app.events.ts",
        "at",
    ]);
    // One line per entry per rename, each as written in `pbps.yml` and naming its rename.
    for line in [
        "`consumers.c.uses` still names `app.ev_rest.ts` (column `app.events.ts` is now `at`)",
        "`consumers.c.uses` still names `app.ev.ts` (column `app.events.ts` is now `at`)",
        "`consumers.c.uses` still names `app.ev.ts` (table `app.ev` is now `app.events`)",
    ] {
        assert!(said.contains(line), "{line}\n{said}");
    }
    // Negative: an entry of an unrelated table is not listed, for either rename.
    assert!(!said.contains("still names `other.t.ts`"), "{said}");
}

/// A trigger's name is a table's name where the engine keeps them in one namespace
/// per schema (SQL Server): the rename is refused before anything is written, as it is
/// for a view. Where the trigger's name is its own (PostgreSQL, SQLite) it is allowed.
#[test]
fn a_name_a_trigger_holds_is_refused_only_where_the_engine_keeps_it_beside_tables() {
    for engine in ENGINES {
        let s = engine.schema;
        let definition = match engine.dialect {
            "mssql" => "AFTER INSERT AS SELECT 1".to_owned(),
            "postgres" => {
                format!("BEFORE INSERT ON {s}.child FOR EACH ROW EXECUTE FUNCTION {s}.noop()")
            }
            _ => format!("AFTER INSERT ON {s}.child BEGIN SELECT 1; END"),
        };
        let with_trigger = || {
            let p = Project::standard(engine);
            p.write(
                "trg.yml",
                &format!("trigger: {s}.audit\non: {s}.child\ndefinition: {definition}\n"),
            );
            p
        };
        let args = [
            "rename-table",
            &format!("{s}.parent"),
            &format!("{s}.audit"),
        ];
        if engine.dialect == "mssql" {
            refused(
                &with_trigger(),
                &args,
                &format!("`{s}.audit` is declared both as a table and as a trigger"),
            );
        } else {
            let said = with_trigger().ok(&args);
            assert!(!said.contains("declared both as a table"), "{said}");
        }
    }
}

/// A table or a role can be declared under both names in two files: the refusal names
/// both files, each with what it declares. A column's two names are in one file, and the
/// wording for one file stays for it.
#[test]
fn both_declared_names_both_files_when_they_are_two() {
    for engine in ENGINES {
        let s = engine.schema;
        let p = Project::standard(engine);
        p.write(
            "other.yml",
            &format!(
                "table: {s}.master\ncolumns:\n  id: {{type: {}, nullable: false}}\nprimary_key: [id]\n",
                engine.int
            ),
        );
        let said = format!(
            "{} declares `{s}.parent` and {} declares `{s}.master`.",
            native("schema/parent.yml"),
            native("schema/other.yml")
        );
        refused(
            &p,
            &[
                "rename-table",
                &format!("{s}.parent"),
                &format!("{s}.master"),
            ],
            &said,
        );
        if engine.roles {
            let p = Project::standard(engine);
            p.write(
                "other_role.yml",
                &format!("role: reader2\ngrants:\n  {s}.parent: [select]\n"),
            );
            let said = format!(
                "{} declares `reader` and {} declares `reader2`.",
                native("schema/reader.yml"),
                native("schema/other_role.yml")
            );
            refused(&p, &["rename-role", "reader", "reader2"], &said);
        }
    }
}

/// An index's name is a table's name where the engine keeps them in one namespace per
/// schema (PostgreSQL, SQLite); SQL Server gives an index its table's namespace, so the
/// same name there is allowed. The refusal names the index and its table.
#[test]
fn a_name_an_index_holds_is_refused_only_where_the_engine_keeps_it_beside_tables() {
    for engine in ENGINES {
        let s = engine.schema;
        let p = Project::standard(engine);
        p.edit(
            "child.yml",
            "primary_key: [id]",
            "primary_key: [id]\nindexes:\n  x:\n    columns: [parent_code]",
        );
        p.ok(&["fmt"]);
        let args = ["rename-table", &format!("{s}.parent"), &format!("{s}.x")];
        if engine.dialect == "mssql" {
            p.ok(&args);
        } else {
            refused(
                &p,
                &args,
                &format!("index `{s}.child.x` are both named `{s}.x`"),
            );
        }
    }
}

/// A standalone sequence is a relation of its schema on PostgreSQL, so its name is a
/// table's name there. The other engines declare none (SQLite has no sequences; SQL
/// Server's are refused altogether), so there is nothing to ask of them.
#[test]
fn a_name_a_sequence_holds_is_refused_on_postgresql() {
    for engine in ENGINES.into_iter().filter(|e| e.dialect == "postgres") {
        let s = engine.schema;
        let p = Project::standard(engine);
        p.write("q.sequence.yml", &format!("sequence: {s}.x\n"));
        refused(
            &p,
            &["rename-table", &format!("{s}.parent"), &format!("{s}.x")],
            &format!("sequence `{s}.x` are both named `{s}.x`"),
        );
        // Negative: a name nothing holds is renamed.
        p.ok(&["rename-table", &format!("{s}.parent"), &format!("{s}.free")]);
    }
}

/// A serial column's named sequence is a relation of its schema (PostgreSQL), checked by
/// `validate` in a pass of its own; the rename asks every pass `validate` runs, so a table
/// cannot be renamed onto it.
#[test]
fn a_name_a_serial_columns_named_sequence_holds_is_refused() {
    let engine = POSTGRES;
    let s = engine.schema;
    let p = Project::standard(engine);
    p.write(
        "t.yml",
        &format!(
            "table: {s}.t\ncolumns:\n  id: {{type: serial, nullable: false, sequence: \
             {{name: reserved_seq}}}}\nprimary_key: [id]\n"
        ),
    );
    p.ok(&["fmt"]);
    refused(
        &p,
        &[
            "rename-table",
            &format!("{s}.parent"),
            &format!("{s}.reserved_seq"),
        ],
        "the sequence of `serial` column `app.t.id` are both named `app.reserved_seq`",
    );
    // Negative: an unnamed serial's default sequence name is not a claim `validate` makes.
    p.ok(&[
        "rename-table",
        &format!("{s}.parent"),
        &format!("{s}.t_id_seq"),
    ]);
}

/// A name `validate` refuses because of what the engine itself makes for a table: the
/// index behind an unnamed key. Asked of the table renamed (its new derived names meet
/// a table that exists) and of the name it takes (it meets another table's).
#[test]
fn a_rename_onto_or_into_a_name_an_unnamed_keys_index_makes_is_refused() {
    let engine = POSTGRES;
    let s = engine.schema;
    let p = Project::standard(engine);
    refused(
        &p,
        &[
            "rename-table",
            &format!("{s}.parent"),
            &format!("{s}.child_pkey"),
        ],
        "are both named `app.child_pkey`",
    );
    // The reverse: `u`'s own unnamed key would make `u_pkey`, which a table holds.
    p.write(
        "w.yml",
        &format!("table: {s}.u_pkey\ncolumns:\n  id: {{type: integer, nullable: false}}\nprimary_key: [id]\n"),
    );
    p.ok(&["fmt"]);
    refused(
        &p,
        &["rename-table", &format!("{s}.parent"), &format!("{s}.u")],
        "are both named `app.u_pkey`",
    );
    // Negative: a name nothing derived holds is renamed.
    p.ok(&["rename-table", &format!("{s}.parent"), &format!("{s}.free")]);
}

/// SQL Server keeps every constraint in the namespace tables are in; PostgreSQL and SQLite
/// keep a foreign key's name to its table, so the same name is allowed there.
#[test]
fn a_name_a_constraint_holds_is_refused_only_where_constraints_share_the_tables_namespace() {
    for engine in ENGINES {
        let s = engine.schema;
        for name in ["fk_child", "uq_parent"] {
            let p = Project::standard(engine);
            let args = [
                "rename-table",
                &format!("{s}.parent"),
                &format!("{s}.{name}"),
            ];
            // A unique constraint's index is a relation on PostgreSQL too.
            let refuses =
                engine.dialect == "mssql" || (engine.dialect == "postgres" && name == "uq_parent");
            if refuses {
                refused(&p, &args, &format!("are both named `{s}.{name}`"));
            } else {
                p.ok(&args);
            }
        }
    }
}

/// The rename is judged by the declarations as the whole batch leaves them: any name
/// `validate` refuses there refuses the rename, with nothing written. A project that
/// already holds such a collision is refused too (no plan can be made of it), and the
/// same rename goes through once the collision is removed.
#[test]
fn a_project_that_already_holds_a_collision_is_refused_and_the_rename_goes_through_once_it_is_gone()
{
    let engine = POSTGRES;
    let s = engine.schema;
    let p = Project::standard(engine);
    let with = "indexes:\n  v:\n    columns: [code]\n  ix_parent:";
    p.edit("parent.yml", "indexes:\n  ix_parent:", with);
    p.ok(&["fmt"]);
    let args = ["rename-table", &format!("{s}.parent"), &format!("{s}.free")];
    refused(
        &p,
        &args,
        "With this rename the declarations hold a name `validate` refuses:",
    );
    // Removed, the same rename goes through.
    p.edit("parent.yml", "  v:\n    columns: [code]\n", "");
    p.ok(&args);
}

/// A table and a view of one name, and another view: renaming the table onto the other
/// view is refused, though the project's old diagnostic and the new one read alike.
#[test]
fn a_table_beside_a_view_of_its_name_cannot_be_renamed_onto_another_view() {
    let engine = POSTGRES;
    let s = engine.schema;
    let p = Project::standard(engine);
    p.write(
        "va.yml",
        &format!("view: {s}.parent\ndefinition: |-\n  SELECT 1 AS one\n"),
    );
    p.ok(&["fmt"]);
    refused(
        &p,
        &["rename-table", &format!("{s}.parent"), &format!("{s}.v")],
        &format!("`{s}.v` is declared both as a table and as a view"),
    );
}

/// Each rename of a batch is judged against the batch's result, not one by one: `a` onto
/// `orders` and `b` onto the name `orders`' own unnamed key would make are each fine
/// alone and collide together. Nothing is written; a clean batch of two renames goes
/// through.
#[test]
fn a_batch_whose_renames_meet_each_other_is_refused_whole_and_a_clean_one_goes_through() {
    let engine = POSTGRES;
    let s = engine.schema;
    let batch = |first: &str, second: &str| {
        let (first, second) = (format!("{s}.{first}"), format!("{s}.{second}"));
        vec![
            "intent".to_owned(),
            "--rename-table".to_owned(),
            format!("{s}.parent"),
            first,
            "--rename-table".to_owned(),
            format!("{s}.child"),
            second,
        ]
    };
    let (first, second) = ("orders", "orders_pkey");
    // Each alone is allowed.
    Project::standard(engine).ok(&[
        "rename-table",
        &format!("{s}.parent"),
        &format!("{s}.{first}"),
    ]);
    Project::standard(engine).ok(&[
        "rename-table",
        &format!("{s}.child"),
        &format!("{s}.{second}"),
    ]);
    let p = Project::standard(engine);
    let args = batch(first, second);
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    refused(&p, &args, "are both named `app.orders_pkey`");
    let p = Project::standard(engine);
    let args = batch("orders", "line_items");
    p.ok(&args.iter().map(String::as_str).collect::<Vec<_>>());
}

/// The batch is decided as a whole (DEC-3325.9). Two renames to one new name each find it
/// unused in the files, so only the batch can see them meet: refused as an intent (exit 2,
/// every file byte-equal), naming both, for each kind of name. Before, two tables or two roles
/// were rekeyed to one key and the loader reported a duplicate declaration (exit 1), though
/// the files on disk were valid.
#[test]
fn two_renames_to_one_new_name_are_refused_by_name_before_any_file_changes() {
    for engine in ENGINES {
        let s = engine.schema;
        let p = Project::standard(engine);
        refused(
            &p,
            &[
                "intent",
                "--rename-table",
                &format!("{s}.parent"),
                &format!("{s}.n"),
                "--rename-table",
                &format!("{s}.child"),
                &format!("{s}.n"),
            ],
            &format!(
                "this batch renames both `{s}.parent` and `{s}.child` to `{s}.n`, and one name \
                 holds one table"
            ),
        );
        refused(
            &p,
            &[
                "intent",
                "--rename",
                &format!("{s}.parent.code"),
                "label",
                "--rename",
                &format!("{s}.parent.id"),
                "label",
            ],
            &format!(
                "this batch renames both `{s}.parent.code` and `{s}.parent.id` to \
                 `{s}.parent.label`, and one name holds one column"
            ),
        );
        // One table under two spellings: the batch renames the table, names one of its
        // columns under the old name and another under the new one. Both are columns of one
        // file, so they meet, and the batch says so before a file is rekeyed.
        refused(
            &p,
            &[
                "intent",
                "--rename-table",
                &format!("{s}.parent"),
                &format!("{s}.u"),
                "--rename",
                &format!("{s}.parent.code"),
                "label",
                "--rename",
                &format!("{s}.u.id"),
                "label",
            ],
            "and one name holds one column",
        );
        // The same new name in two tables is two columns, not one: nothing meets.
        p.ok(&[
            "intent",
            "--rename",
            &format!("{s}.parent.code"),
            "label",
            "--rename",
            &format!("{s}.child.parent_code"),
            "label",
        ]);
        if engine.roles {
            let p = Project::standard(engine);
            p.write("other.yml", "role: other\n");
            p.record();
            refused(
                &p,
                &[
                    "intent",
                    "--rename-role",
                    "reader",
                    "q",
                    "--rename-role",
                    "other",
                    "q",
                ],
                "this batch renames both `reader` and `other` to `q`, and one name holds one role",
            );
        }
    }
}

/// What the files already say decides a chain, a swap and a rename onto a name another
/// rename of the batch vacates: the new name is declared now, so each is refused as existing,
/// which is true. They are pinned, not widened: a batch is not allowed to rely on the order
/// of its own renames.
#[test]
fn a_chain_a_swap_and_a_rename_onto_a_vacated_name_stay_refused_as_existing() {
    for engine in ENGINES {
        let s = engine.schema;
        let p = Project::standard(engine);
        let table = |from: &str, to: &str| {
            vec![
                "--rename-table".to_owned(),
                format!("{s}.{from}"),
                format!("{s}.{to}"),
            ]
        };
        let batch = |parts: Vec<Vec<String>>| {
            let mut args = vec!["intent".to_owned()];
            args.extend(parts.into_iter().flatten());
            args
        };
        for (args, says) in [
            // A chain, in either order, and a rename onto a name another vacates.
            (
                batch(vec![table("parent", "child"), table("child", "n")]),
                format!("a table `{s}.child` already exists."),
            ),
            (
                batch(vec![table("child", "n"), table("parent", "child")]),
                format!("a table `{s}.child` already exists."),
            ),
            // A swap.
            (
                batch(vec![table("parent", "child"), table("child", "parent")]),
                format!("a table `{s}.child` already exists."),
            ),
            // Columns of one table: a swap.
            (
                batch(vec![])
                    .into_iter()
                    .chain([
                        "--rename".to_owned(),
                        format!("{s}.parent.id"),
                        "code".to_owned(),
                        "--rename".to_owned(),
                        format!("{s}.parent.code"),
                        "id".to_owned(),
                    ])
                    .collect(),
                format!("`{s}.parent` already has a column `code`."),
            ),
        ] {
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            refused(&p, &args, &says);
        }
        if engine.roles {
            let p = Project::standard(engine);
            p.write("other.yml", "role: other\n");
            p.record();
            refused(
                &p,
                &[
                    "intent",
                    "--rename-role",
                    "reader",
                    "other",
                    "--rename-role",
                    "other",
                    "reader",
                ],
                "a role `other` already exists.",
            );
        }
    }
}

/// A rename given twice is one rename: the declarations are the ones the single rename
/// gives. One key to two new names is not a rename of the batch's own: nothing is written
/// (the identity resolver, as before).
#[test]
fn the_same_rename_given_twice_is_one_rename_and_one_key_to_two_names_is_refused() {
    for engine in ENGINES {
        let s = engine.schema;
        let declarations = |p: &Project| -> Vec<String> {
            ["parent.yml", "child.yml", "v.yml"]
                .iter()
                .map(|name| p.read(name))
                .collect()
        };
        let once = Project::standard(engine);
        once.ok(&[
            "intent",
            "--rename-table",
            &format!("{s}.parent"),
            &format!("{s}.master"),
            "--rename",
            &format!("{s}.master.code"),
            "label",
        ]);
        let twice = Project::standard(engine);
        twice.ok(&[
            "intent",
            "--rename-table",
            &format!("{s}.parent"),
            &format!("{s}.master"),
            "--rename-table",
            &format!("{s}.parent"),
            &format!("{s}.master"),
            "--rename",
            &format!("{s}.master.code"),
            "label",
            "--rename",
            &format!("{s}.master.code"),
            "label",
        ]);
        assert_eq!(declarations(&once), declarations(&twice));
        twice.ok(&["validate"]);

        let p = Project::standard(engine);
        refused(
            &p,
            &[
                "intent",
                "--rename",
                &format!("{s}.parent.code"),
                "a",
                "--rename",
                &format!("{s}.parent.code"),
                "b",
            ],
            "matches nothing",
        );
    }
}

/// Many columns of one table, and a column in each of many tables, in one batch: each key
/// goes to its own place, the columns of a table are rekeyed in one pass and keep their
/// positions, and the project validates. (The cost is pinned by the structure: a change
/// carries its file, so applying searches no file; this pins that the grouping is right.)
#[test]
fn a_wide_batch_renames_each_key_in_its_own_file_and_keeps_the_columns_in_place() {
    let engine = POSTGRES;
    let s = engine.schema;
    let p = Project::named(engine, "-wide");
    for n in 0..12 {
        p.write(
            &format!("t{n}.yml"),
            &format!(
                "table: {s}.t{n}\ncolumns:\n  id: {{type: integer, nullable: false}}\n  \
                 a: {{type: text}}\n  b: {{type: text}}\n  c: {{type: text}}\nprimary_key: [id]\n"
            ),
        );
    }
    p.record();
    let mut args = vec!["intent".to_owned()];
    for n in 0..12 {
        for (from, to) in [("a", "pa"), ("c", "pc"), ("b", "pb")] {
            args.extend([
                "--rename".to_owned(),
                format!("{s}.t{n}.{from}"),
                to.to_owned(),
            ]);
        }
    }
    p.ok(&args.iter().map(String::as_str).collect::<Vec<_>>());
    for n in 0..12 {
        let file = p.read(&format!("t{n}.yml"));
        let at = |name: &str| file.find(&format!("\n  {name}:")).unwrap_or(usize::MAX);
        assert!(
            at("id") < at("pa") && at("pa") < at("pb") && at("pb") < at("pc"),
            "{file}"
        );
        assert!(at("a") == usize::MAX && at("b") == usize::MAX && at("c") == usize::MAX);
    }
    p.ok(&["validate"]);
}

/// The command `rename.new-name` suggests is one to paste: a name with a space is one
/// quoted argument, not the display spelling a shell would split in two.
#[test]
fn the_command_a_refused_new_name_suggests_quotes_the_old_name() {
    for engine in ENGINES {
        let s = engine.schema;
        let p = Project::standard(engine);
        p.write(
            "spaced.yml",
            &format!(
                "table: {s}.spaced\ncolumns:\n  id: {{type: {}}}\n  \"full name\": {{type: {}}}\n",
                engine.int, engine.text
            ),
        );
        p.record();
        let o = p.run(&["rename", &format!("{s}.spaced.full name"), "a.b"]);
        assert_eq!(code(&o), 2, "{}", text(&o));
        assert!(
            text(&o).contains(&format!("`pbps rename \"{s}.spaced.full name\" label`")),
            "{}",
            text(&o)
        );
        // Negative: a name with nothing to quote is given bare.
        let o = p.run(&["rename", &format!("{s}.parent.code"), "a.b"]);
        assert!(
            text(&o).contains(&format!("`pbps rename {s}.parent.code label`")),
            "{}",
            text(&o)
        );
    }
}

fn ids_of(p: &Project) -> std::collections::BTreeMap<String, Vec<u8>> {
    let mut out = std::collections::BTreeMap::new();
    for e in std::fs::read_dir(p.dir.join(".pbps/ids")).unwrap() {
        let e = e.unwrap().path();
        out.insert(
            e.file_name().unwrap().to_string_lossy().into_owned(),
            std::fs::read(&e).unwrap(),
        );
    }
    out
}

const TWO_TABLES: [&str; 7] = [
    "intent",
    "--rename-table",
    "app.parent",
    "app.mother",
    "--rename-table",
    "app.child",
    "app.kid",
];

/// #3497: what the identity write's failure message tells a person to do is what the
/// next command does. The states are written by hand where a failure cannot be made to
/// stop between two files from outside: one file in place, the other as it was.
#[test]
fn a_batch_recorded_in_part_is_refused_whole_and_finished_by_its_outstanding_renames() {
    let p = Project::standard(POSTGRES);
    let before = ids_of(&p);
    p.ok(&TWO_TABLES);
    // `parent.json` as it was: `child`'s rename is recorded, `parent`'s is not.
    std::fs::write(p.dir.join(".pbps/ids/parent.json"), &before["parent.json"]).unwrap();
    let again = p.run(&TWO_TABLES);
    assert_eq!(code(&again), 2, "{}", text(&again));
    assert!(
        text(&again).contains("`app.kid` is already recorded and nothing is called `app.child`"),
        "{}",
        text(&again)
    );
    // Nothing was written by the refusal: the one outstanding rename still finishes it.
    p.ok(&["intent", "--rename-table", "app.parent", "app.mother"]);
    p.ok(&["validate"]);
}

/// The other end: every identity file placed, so the same command is refused as already
/// recorded and there is nothing to repeat.
#[test]
fn a_batch_recorded_whole_is_refused_when_run_again() {
    let p = Project::standard(POSTGRES);
    p.ok(&TWO_TABLES);
    let again = p.run(&TWO_TABLES);
    assert_eq!(code(&again), 2, "{}", text(&again));
    assert!(
        text(&again).contains("`app.mother` is already recorded"),
        "{}",
        text(&again)
    );
    assert!(
        text(&again).contains("`app.kid` is already recorded"),
        "{}",
        text(&again)
    );
}

/// The old copy of a moved identity file that stood beside the new one makes every
/// command refuse the tree, naming the two files.
#[test]
fn an_old_copy_beside_its_new_identity_file_is_refused_by_the_next_command() {
    let p = Project::standard(POSTGRES);
    let before = ids_of(&p);
    p.ok(&["rename-table", "app.parent", "app.mother"]);
    std::fs::write(
        p.dir.join(".pbps/ids/parent_old.json"),
        &before["parent.json"],
    )
    .unwrap();
    for args in [
        &["rename-table", "app.parent", "app.mother"][..],
        &["rename-table", "app.child", "app.kid"][..],
        &["plan", "--check"][..],
    ] {
        let o = p.run(args);
        assert_eq!(code(&o), 1, "{args:?}: {}", text(&o));
        assert!(
            text(&o).contains("appears in parent.json and parent_old.json"),
            "{args:?}: {}",
            text(&o)
        );
    }
    // The message names no remedy: this is what the refusal it states leads to.
    // With the old copy deleted the tree reads as the rename left it, and the next
    // rename is recorded.
    std::fs::remove_file(p.dir.join(".pbps/ids/parent_old.json")).unwrap();
    let checked = p.run(&["plan", "--check"]);
    assert!(
        !text(&checked).contains("inconsistent"),
        "{}",
        text(&checked)
    );
    p.ok(&["rename-table", "app.child", "app.kid"]);
}
