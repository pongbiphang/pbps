//! Which declaration files `pbps fmt <path>...` writes (DEC-3342.1).
//!
//! Only the choice of files is made here. `fmt` still reads and parses the
//! whole project, because a file's canonical text depends on what other files
//! declare.

use std::collections::{BTreeMap, BTreeSet};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use crate::{output, paths};

/// The entries of `listed` that `given` names, or every refused path.
///
/// `listed` is the project's declaration files and `schema_dir` the directory
/// they were listed from. A path names a listed file when both are one file on
/// disk, so `./a.yml`, an absolute path and a link are the same selection.
/// Every refusal is returned, not the first, and a caller writes nothing then.
pub(crate) fn select(
    listed: &[PathBuf],
    schema_dir: &Path,
    given: &[PathBuf],
) -> Result<BTreeSet<usize>, Vec<output::Finding>> {
    let mut refused = Vec::new();
    // The first listing of a file wins, so a link beside its target inside the
    // declarations directory is written and reported once.
    let mut declarations = BTreeMap::new();
    for (index, path) in listed.iter().enumerate() {
        match paths::file_key(path) {
            Ok(key) => {
                declarations.entry(key).or_insert(index);
            }
            // Not skipped: a file left out here would be called "not a
            // declaration" when the user names it.
            Err(error) => refused.push(unreadable(path, &error)),
        }
    }
    if !refused.is_empty() {
        return Err(refused);
    }

    let mut selected = BTreeSet::new();
    for path in given {
        match paths::file_key(path) {
            Ok(key) => match declarations.get(&key) {
                Some(index) => {
                    selected.insert(*index);
                }
                None => refused.push(not_listed(path, schema_dir)),
            },
            Err(error)
                if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) =>
            {
                refused.push(refusal(
                    "fmt.path-missing",
                    path,
                    format!(
                        "`{}` does not exist; a relative path is read from the current directory",
                        shown(path)
                    ),
                ));
            }
            Err(error) => refused.push(unreadable(path, &error)),
        }
    }
    if refused.is_empty() {
        Ok(selected)
    } else {
        Err(refused)
    }
}

/// Why an existing path that is no listed declaration is refused.
fn not_listed(path: &Path, schema_dir: &Path) -> output::Finding {
    // Containment is judged on the real locations: a lexical test passes
    // `schema/../x`.
    let inside = match (
        std::fs::canonicalize(path),
        std::fs::canonicalize(schema_dir),
    ) {
        (Ok(path), Ok(dir)) => path.starts_with(dir),
        (Err(error), _) => return unreadable(path, &error),
        (_, Err(error)) => return unreadable(schema_dir, &error),
    };
    if !inside {
        return refusal(
            "fmt.path-outside",
            path,
            format!(
                "`{}` is not inside the declarations directory `{}`",
                shown(path),
                shown(schema_dir)
            ),
        );
    }
    match std::fs::metadata(path) {
        Ok(metadata) if metadata.is_dir() => refusal(
            "fmt.path-directory",
            path,
            format!(
                "`{}` is a directory; name declaration files, or give no path to take every one",
                shown(path)
            ),
        ),
        Ok(_) => refusal(
            "fmt.path-not-declaration",
            path,
            format!(
                "`{}` is not a declaration file; declarations are the `*.yml` and `*.yaml` files \
                 under `{}`",
                shown(path),
                shown(schema_dir)
            ),
        ),
        Err(error) => unreadable(path, &error),
    }
}

/// Unreadable is its own answer, never "missing" or "not a declaration".
fn unreadable(path: &Path, error: &std::io::Error) -> output::Finding {
    refusal(
        "fmt.path-unreadable",
        path,
        format!("cannot inspect `{}`: {error}", shown(path)),
    )
}

/// The message names the path as well as the location, because a path that is
/// not text has no location.
fn refusal(id: &str, path: &Path, message: String) -> output::Finding {
    output::Finding::error(id, message).at(path, None)
}

fn shown(path: &Path) -> String {
    pbps_model::Text::new(path.display().to_string())
        .shown()
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Tree(PathBuf);

    impl Tree {
        /// `schema/a.yml`, `schema/sub/b.yaml`, three files that are not
        /// declarations, and `outside.yml` beside `schema/`.
        fn new() -> Self {
            let root =
                std::env::temp_dir().join(format!("pbps-fmt-paths-{:016x}", rand::random::<u64>()));
            std::fs::create_dir_all(root.join("schema/sub")).unwrap();
            for file in [
                "schema/a.yml",
                "schema/sub/b.yaml",
                "schema/README.md",
                "schema/schema.ids.json",
                "schema/upper.YML",
                "outside.yml",
            ] {
                std::fs::write(root.join(file), "x").unwrap();
            }
            Self(root)
        }

        fn path(&self, relative: &str) -> PathBuf {
            self.0.join(relative)
        }

        fn listed(&self) -> Vec<PathBuf> {
            pbps_load::schema_files(&self.path("schema")).unwrap()
        }

        fn select(&self, given: &[PathBuf]) -> Result<BTreeSet<usize>, Vec<output::Finding>> {
            select(&self.listed(), &self.path("schema"), given)
        }

        fn names(&self, given: &[PathBuf]) -> Vec<PathBuf> {
            let listed = self.listed();
            self.select(given)
                .unwrap()
                .into_iter()
                .map(|index| listed[index].clone())
                .collect()
        }

        fn ids(&self, given: &[PathBuf]) -> Vec<String> {
            self.select(given)
                .unwrap_err()
                .into_iter()
                .map(|finding| finding.id)
                .collect()
        }
    }

    impl Drop for Tree {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn each_refusal_has_its_own_id() {
        let tree = Tree::new();
        for (given, id) in [
            ("schema/none.yml", "fmt.path-missing"),
            ("outside.yml", "fmt.path-outside"),
            ("schema/../outside.yml", "fmt.path-outside"),
            ("pbps-no-such-directory/a.yml", "fmt.path-missing"),
            ("schema", "fmt.path-directory"),
            ("schema/sub", "fmt.path-directory"),
            ("schema/README.md", "fmt.path-not-declaration"),
            ("schema/schema.ids.json", "fmt.path-not-declaration"),
            ("schema/upper.YML", "fmt.path-not-declaration"),
        ] {
            assert_eq!(tree.ids(&[tree.path(given)]), [id], "{given}");
        }
        // Every refusal at once, and a good path beside them selects nothing.
        assert_eq!(
            tree.ids(&[
                tree.path("schema/a.yml"),
                tree.path("outside.yml"),
                tree.path("schema/sub"),
            ]),
            ["fmt.path-outside", "fmt.path-directory"]
        );
    }

    #[test]
    fn two_spellings_and_either_order_select_the_same_files() {
        let tree = Tree::new();
        let a = tree.path("schema/a.yml");
        let b = tree.path("schema/sub/b.yaml");
        assert_eq!(
            tree.names(std::slice::from_ref(&a)),
            std::slice::from_ref(&a)
        );
        assert_eq!(
            tree.names(&[a.clone(), tree.path("schema/sub/../a.yml")]),
            std::slice::from_ref(&a)
        );
        assert_eq!(
            tree.names(&[b.clone(), a.clone()]),
            tree.names(&[a.clone(), b.clone()])
        );
        assert_eq!(tree.names(&[b.clone(), a.clone()]), [a, b]);
    }

    #[cfg(unix)]
    #[test]
    fn a_hard_link_and_a_symlink_name_one_declaration() {
        let tree = Tree::new();
        let a = tree.path("schema/a.yml");
        std::os::unix::fs::symlink(&a, tree.path("symbolic")).unwrap();
        std::fs::hard_link(&a, tree.path("hard")).unwrap();
        // A second listing of the same file, which sorts after it.
        std::os::unix::fs::symlink(&a, tree.path("schema/z.yml")).unwrap();
        for given in ["symbolic", "hard", "schema/z.yml"] {
            assert_eq!(
                tree.names(&[tree.path(given)]),
                std::slice::from_ref(&a),
                "{given}"
            );
        }
        // Negative: a link to a file that is no declaration is not one.
        std::os::unix::fs::symlink(tree.path("outside.yml"), tree.path("elsewhere")).unwrap();
        assert_eq!(tree.ids(&[tree.path("elsewhere")]), ["fmt.path-outside"]);
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_directory_inside_schema_dir_holds_declarations() {
        let tree = Tree::new();
        std::fs::create_dir(tree.path("shared")).unwrap();
        std::fs::write(tree.path("shared/c.yml"), "x").unwrap();
        std::os::unix::fs::symlink(tree.path("shared"), tree.path("schema/linked")).unwrap();
        // What the project lists is accepted, though its real place is outside.
        for given in ["schema/linked/c.yml", "shared/c.yml"] {
            assert_eq!(
                tree.names(&[tree.path(given)]),
                [tree.path("schema/linked/c.yml")],
                "{given}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn an_uninspectable_path_is_not_reported_as_missing() {
        let tree = Tree::new();
        std::os::unix::fs::symlink("loop", tree.path("loop")).unwrap();
        assert_eq!(tree.ids(&[tree.path("loop")]), ["fmt.path-unreadable"]);
        // A dangling link, a file used as a directory and no text at all are
        // paths that are not there.
        std::os::unix::fs::symlink("nowhere", tree.path("dangling")).unwrap();
        for given in [
            tree.path("dangling"),
            tree.path("schema/a.yml/"),
            PathBuf::new(),
        ] {
            assert_eq!(
                tree.ids(std::slice::from_ref(&given)),
                ["fmt.path-missing"],
                "{given:?}"
            );
        }
    }

    /// Judged on what a person sees: the location is printed before the
    /// message, so an escaped message alone does not keep the line whole.
    #[test]
    fn a_refusal_renders_as_one_inert_line() {
        let tree = Tree::new();
        let findings = tree
            .select(&[tree.path("schema/line\nbreak\u{1b}[2J.yml")])
            .unwrap_err();
        let text = output::human(&findings);
        let line = text.strip_suffix('\n').unwrap();
        assert!(!line.chars().any(char::is_control), "{text:?}");
        // The location a consumer opens stays the path as it was given.
        let location = &findings[0].location.as_ref().unwrap().file;
        assert!(location.contains("line\nbreak\u{1b}"), "{location:?}");
    }
}
