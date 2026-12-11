//! The writes of `pbps fmt`, and what happens to a file edited after it was read
//! (#3362).
//!
//! `fmt` reads every declaration, renders the canonical text, and only then
//! writes. A save made in between, by an editor or another command, would be
//! overwritten with text rendered from the older content. Each file is therefore
//! read again right before its own write, by the function `rename` uses
//! ([`crate::still_holds`]), and a file that no longer holds what was read is
//! skipped and listed.
//!
//! One file is skipped, not the run refused, because `fmt`'s files do not depend
//! on each other once rendered: a save in one is no reason to leave the rest
//! unformatted (`rename`, whose files do, refuses as a whole). The check is
//! per file and right before the write, which is narrower than one pass over
//! all of them first; it narrows the window and cannot close it, as DEC-3325.3
//! says of `rename`'s.

use std::path::{Path, PathBuf};

use pbps_model::Intent;

use crate::output;

/// A file `fmt` will write: what it read, and what it rendered from that.
pub(crate) struct Rewrite {
    pub path: PathBuf,
    pub original: String,
    pub text: String,
    /// The annotations the rewrite drops because the ids file holds them.
    pub absorbed: Vec<Intent>,
}

/// What a run of writes did, in the order of the files.
pub(crate) struct Written {
    /// Files now holding the rendered text (under `--check`, the files that would),
    /// whether this run wrote it or the file held it already.
    pub changed: Vec<(PathBuf, Vec<Intent>)>,
    /// Files left as they were, and why: edited since they were read.
    pub skipped: Vec<(PathBuf, anyhow::Error)>,
    /// The write that failed. The run stops there, as it always did, so the
    /// files after it were not tried.
    pub failed: Option<(PathBuf, anyhow::Error)>,
}

/// What `--check` reports: every file that differs, and nothing read or written.
pub(crate) fn would_change(files: Vec<Rewrite>) -> Written {
    Written {
        changed: files.into_iter().map(|f| (f.path, f.absorbed)).collect(),
        skipped: Vec::new(),
        failed: None,
    }
}

/// Writes each file whose bytes are still the ones its text was rendered from.
///
/// A file that holds neither those bytes nor the rendered text is skipped, and so
/// is one that cannot be read again: what it holds now is not known, so it is not
/// overwritten. One that already holds the rendered text counts as written.
pub(crate) fn write(files: Vec<Rewrite>) -> Written {
    let mut done = Written {
        changed: Vec::new(),
        skipped: Vec::new(),
        failed: None,
    };
    for file in files {
        match crate::reread(&file.path, &file.original) {
            Err(error) => {
                done.skipped.push((file.path, error));
                continue;
            }
            // Holds the rendered text already: another path to the same file
            // that this run wrote (a link; `schema_files` lists each), an editor
            // or another `fmt` that formatted it meanwhile. There is nothing
            // left to write and nothing lost, so it is not an edit to report.
            Ok(Some(now)) if now == file.text => {}
            Ok(Some(_)) => {
                done.skipped
                    .push((file.path, anyhow::anyhow!(crate::CHANGED_AFTER_READ)));
                continue;
            }
            Ok(None) => {
                if let Err(error) = crate::write_declaration(&file.path, &file.text) {
                    done.failed = Some((file.path, error));
                    break;
                }
            }
        }
        done.changed.push((file.path, file.absorbed));
    }
    done
}

/// What to run to format `path` again: the whole project, unless the user named
/// files, who must not be told to rewrite the project. A path no shell can carry
/// leaves a placeholder, which is refused if pasted, never the wider command.
pub(crate) fn remedy(path: &Path, named: bool) -> String {
    if named {
        let arg = path.to_str().and_then(crate::report::shell_arg);
        format!(
            "pbps fmt {}",
            arg.unwrap_or_else(|| crate::report::placeholder("file"))
        )
    } else {
        "pbps fmt".to_owned()
    }
}

/// One error for each skipped file. An error, because the file is still not in
/// canonical form and `fmt` did not do what it was asked: the exit status is the
/// one `fmt --check` gives for the same file. The wording says what happened and
/// what to do, and does not say the file is malformed: its new content was not
/// judged.
pub(crate) fn skipped_findings(
    skipped: &[(PathBuf, anyhow::Error)],
    named: bool,
) -> Vec<output::Finding> {
    skipped
        .iter()
        .map(|(path, error)| {
            output::Finding::error(
                "fmt.changed-after-read",
                format!("{error:#}, so `pbps fmt` left it as it is"),
            )
            .at(path, None)
            .remedy(remedy(path, named))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(case: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("pbps-fmt-write-{case}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Files as `fmt` leaves them after the read and the render: each holds
    /// `<name> as read`, and would be written as `<name> rewritten`.
    fn rewrites(dir: &Path, names: &[&str]) -> Vec<Rewrite> {
        names
            .iter()
            .map(|name| {
                let path = dir.join(name);
                std::fs::write(&path, format!("{name} as read")).unwrap();
                Rewrite {
                    path,
                    original: format!("{name} as read"),
                    text: format!("{name} rewritten"),
                    absorbed: Vec::new(),
                }
            })
            .collect()
    }

    fn read(dir: &Path, name: &str) -> String {
        std::fs::read_to_string(dir.join(name)).unwrap()
    }

    #[test]
    fn a_file_edited_after_it_was_read_is_skipped_and_the_others_are_written() {
        let dir = dir("edited");
        let files = rewrites(&dir, &["a.yml", "b.yml", "c.yml"]);
        std::fs::write(dir.join("b.yml"), "b edited by hand").unwrap();
        let done = write(files);
        // The edit is not overwritten, and the files around it are.
        assert_eq!(read(&dir, "b.yml"), "b edited by hand");
        assert_eq!(read(&dir, "a.yml"), "a.yml rewritten");
        assert_eq!(read(&dir, "c.yml"), "c.yml rewritten");
        assert_eq!(done.changed.len(), 2);
        assert_eq!(done.skipped.len(), 1);
        assert_eq!(done.skipped[0].0, dir.join("b.yml"));
        assert!(done.failed.is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Formatted by someone else (an editor, another `fmt`) after the read: it
    /// holds the rendered text, so there is nothing to write and nothing lost.
    #[test]
    fn a_file_that_already_holds_the_rendered_text_is_counted_and_not_written_again() {
        let dir = dir("formatted");
        let files = rewrites(&dir, &["a.yml", "b.yml"]);
        std::fs::write(dir.join("a.yml"), "a.yml rewritten").unwrap();
        // Closed to writing: a second write would fail, and so would the run.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(dir.join("a.yml"), std::fs::Permissions::from_mode(0o444))
                .unwrap();
        }
        let done = write(files);
        assert!(done.skipped.is_empty() && done.failed.is_none());
        assert_eq!(done.changed.len(), 2);
        assert_eq!(read(&dir, "a.yml"), "a.yml rewritten");
        assert_eq!(read(&dir, "b.yml"), "b.yml rewritten");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The same file listed under two paths, as `schema_files` lists a link: the
    /// first write is the second path's rendered text, which is no edit.
    #[cfg(unix)]
    #[test]
    fn a_link_listed_beside_its_target_is_not_an_edit_made_during_the_run() {
        let dir = dir("link");
        let mut files = rewrites(&dir, &["a.yml"]);
        std::os::unix::fs::symlink(dir.join("a.yml"), dir.join("link.yml")).unwrap();
        files.push(Rewrite {
            path: dir.join("link.yml"),
            original: "a.yml as read".to_owned(),
            text: "a.yml rewritten".to_owned(),
            absorbed: Vec::new(),
        });
        let done = write(files);
        assert!(done.skipped.is_empty() && done.failed.is_none());
        assert_eq!(done.changed.len(), 2);
        assert!(
            std::fs::symlink_metadata(dir.join("link.yml"))
                .unwrap()
                .is_symlink()
        );
        assert_eq!(read(&dir, "link.yml"), "a.yml rewritten");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Negative: holding neither the bytes read nor the rendered text is still an
    /// edit made meanwhile, whatever else is true of the file.
    #[test]
    fn a_file_that_holds_neither_the_bytes_read_nor_the_rendered_text_is_skipped() {
        let dir = dir("neither");
        let files = rewrites(&dir, &["a.yml"]);
        std::fs::write(dir.join("a.yml"), "a.yml rewritten, then edited").unwrap();
        let done = write(files);
        assert!(done.changed.is_empty() && done.failed.is_none());
        assert_eq!(done.skipped.len(), 1);
        assert_eq!(read(&dir, "a.yml"), "a.yml rewritten, then edited");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A file saved again with the bytes it had is not a change.
    #[test]
    fn a_file_that_still_holds_what_was_read_is_written() {
        let dir = dir("same");
        let files = rewrites(&dir, &["a.yml"]);
        std::fs::write(dir.join("a.yml"), "a.yml as read").unwrap();
        let done = write(files);
        assert_eq!(read(&dir, "a.yml"), "a.yml rewritten");
        assert!(done.skipped.is_empty() && done.failed.is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A file `fmt` had nothing to write for is not in the list (`cmd_fmt` leaves
    /// out what is already canonical), so a change under it is neither checked
    /// nor skipped nor written over.
    #[test]
    fn a_file_that_is_not_to_be_written_is_neither_checked_nor_touched() {
        let dir = dir("canonical");
        let files = rewrites(&dir, &["a.yml"]);
        std::fs::write(dir.join("canonical.yml"), "already canonical").unwrap();
        std::fs::write(dir.join("canonical.yml"), "edited by hand").unwrap();
        let done = write(files);
        assert_eq!(read(&dir, "canonical.yml"), "edited by hand");
        assert_eq!(done.changed.len(), 1);
        assert!(done.skipped.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_that_cannot_be_read_again_is_skipped_not_written() {
        let dir = dir("gone");
        let files = rewrites(&dir, &["a.yml", "b.yml"]);
        std::fs::remove_file(dir.join("a.yml")).unwrap();
        let done = write(files);
        assert!(
            !dir.join("a.yml").exists(),
            "a deleted file is not recreated"
        );
        assert_eq!(read(&dir, "b.yml"), "b.yml rewritten");
        assert_eq!(done.skipped.len(), 1);
        assert!(
            format!("{:#}", done.skipped[0].1).contains("cannot read it again"),
            "{:#}",
            done.skipped[0].1
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_skipped_file_is_an_error_that_says_what_to_run_and_is_not_malformed() {
        let dir = dir("finding");
        let files = rewrites(&dir, &["a.yml"]);
        std::fs::write(dir.join("a.yml"), "edited").unwrap();
        let done = write(files);
        for named in [false, true] {
            let findings = skipped_findings(&done.skipped, named);
            assert_eq!(findings.len(), 1);
            let finding = &findings[0];
            assert_eq!(finding.id, "fmt.changed-after-read");
            assert_eq!(finding.severity, output::Severity::Error);
            assert!(finding.message.contains("changed after it was read"));
            assert!(finding.message.contains("left it as it is"));
            for word in ["invalid", "malformed", "canonical"] {
                assert!(!finding.message.contains(word), "{}", finding.message);
            }
            let remedy = finding.remedy.as_deref().unwrap();
            assert_eq!(remedy.starts_with("pbps fmt "), named, "{remedy}");
            assert!(remedy.starts_with("pbps fmt"), "{remedy}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The text and the JSON of a skipped file, and the status the run ends on:
    /// the one a finding gives every other command, `fmt --check` included.
    #[test]
    fn a_skipped_file_reads_and_serializes_as_pinned_and_ends_the_run_on_a_finding() {
        let skipped = vec![(
            PathBuf::from("schema/a.yml"),
            anyhow::anyhow!("it changed after it was read"),
        )];
        let findings = skipped_findings(&skipped, false);
        assert_eq!(
            serde_json::to_value(&findings).unwrap(),
            serde_json::json!([{
                "id": "fmt.changed-after-read",
                "severity": "error",
                "message": "it changed after it was read, so `pbps fmt` left it as it is",
                "location": { "file": "schema/a.yml" },
                "remedy": "pbps fmt",
            }])
        );
        let text = output::human(&findings);
        assert!(text.contains("schema/a.yml"), "{text}");
        assert!(text.contains("left it as it is"), "{text}");
        assert!(text.contains("pbps fmt"), "{text}");
        let report = output::Report::new("fmt", findings, None::<crate::FmtData>);
        let status = report.outcome().unwrap_err();
        assert!(
            status.downcast_ref::<crate::Found>().is_some(),
            "{status:#}"
        );
        // Negative: with nothing skipped there is no finding and the run succeeds.
        let none = output::Report::new("fmt", skipped_findings(&[], false), None::<crate::FmtData>);
        assert!(none.outcome().is_ok());
    }

    #[test]
    fn under_check_every_file_that_differs_is_listed_and_nothing_is_read() {
        let dir = dir("check");
        let files = rewrites(&dir, &["a.yml", "b.yml"]);
        // Gone from disk: `--check` does not look.
        std::fs::remove_file(dir.join("a.yml")).unwrap();
        let done = would_change(files);
        assert_eq!(done.changed.len(), 2);
        assert!(done.skipped.is_empty() && done.failed.is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
