//! One machine-readable shape for reporting commands (SPEC §14.1).
//!
//! # Why one shape rather than one per command
//!
//! A frontend — a CI annotator, the optional UI of [ADR-0006], someone's own
//! dashboard — has to render what `validate`, `fmt --check`, `plan --check` and
//! `verify` each found. If every command invents its own JSON, each of those
//! consumers grows a parser per command, and the fifth command ships without one
//! because nobody noticed. So the *diagnostics* have one shape here, and a
//! command's own payload rides beside them in `data` rather than replacing them.
//!
//! # Why the vendor annotations are not produced here
//!
//! GitHub's `::error file=,line=::` and GitLab's code-quality JSON are formats
//! that change on someone else's schedule, and each one that enters the binary
//! has to be kept working by this project forever. A converter in `scripts/`
//! reading this envelope is the same feature with the maintenance in a place
//! where breaking it costs a script rather than a release (SPEC §14.1).
//!
//! [ADR-0006]: ../../../docs/ADR-0006-optional-ui.md

use std::path::Path;

use pbps_model::escape::Escaped;
use serde::Serialize;

/// The version of *this envelope*, bumped when a consumer would have to change.
///
/// Separate from the tool version, which moves for reasons a parser does not
/// care about (SPEC §14.2, acceptance criterion 6).
pub const SCHEMA_VERSION: u32 = 1;

/// How severely a finding should be taken.
///
/// `Error` is what decides the exit code; the other two are carried so a
/// consumer can show them without the command having to fail. Nothing here is
/// suppressed by severity — a warning that is never rendered is a warning that
/// does not exist.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Error,
    Warning,
    Note,
}

/// Where in the working tree a finding is.
///
/// The file is a `String`, not a `PathBuf`, and that is the whole point: serde's
/// `Path` impl **fails** on a path that is not UTF-8, and a `PathBuf` here made
/// that failure the whole envelope's. `explain --plan <non-UTF-8> --format json`
/// on an unreadable plan printed nothing at all and exited 1 with `error: path
/// contains invalid UTF-8 characters` — the one-envelope contract broken by the
/// envelope itself. Holding a `String` makes that unrepresentable.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct Location {
    pub file: String,
    /// 1-based, when the diagnostic knows one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<usize>,
}

/// One thing the user has to act on.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct Finding {
    /// A stable, dotted identifier: `load.semantic`, `identity.stale`,
    /// `fmt.not-canonical`.
    ///
    /// Stable is the operative word. It is what a `policies:` block will raise
    /// or lower the severity of (SPEC §14.1), and what a team suppresses by,
    /// so it must survive a reworded message.
    pub id: String,

    pub severity: Severity,

    /// What is wrong, in the user's vocabulary.
    pub message: String,

    #[serde(skip_serializing_if = "Option::is_none")]
    pub location: Option<Location>,

    /// A command to copy and paste.
    ///
    /// The same rule as [`crate::report`]: a non-interactive run is never
    /// prompted, so the finding itself has to be the instructions.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remedy: Option<String>,
}

impl Finding {
    pub fn error(id: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            severity: Severity::Error,
            message: message.into(),
            location: None,
            remedy: None,
        }
    }

    pub fn warning(id: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            severity: Severity::Warning,
            ..Self::error(id, message)
        }
    }

    pub fn note(id: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            severity: Severity::Note,
            ..Self::error(id, message)
        }
    }

    /// Attaches a location — unless the path cannot be spelled.
    ///
    /// `to_str`, not `display()`. A lossy rendering would put a name in
    /// `location.file` that points at a *different* file, and a consumer keying
    /// off that field would open the wrong one or none; the same reasoning that
    /// keeps a lossy path out of an advertised command. Dropping the location
    /// loses the pointer and keeps the finding, which is the smaller loss — the
    /// message still names what happened.
    pub fn at(mut self, file: impl AsRef<Path>, line: Option<usize>) -> Self {
        self.location = file.as_ref().to_str().map(|file| Location {
            file: file.to_owned(),
            line,
        });
        self
    }

    pub fn remedy(mut self, remedy: impl Into<String>) -> Self {
        self.remedy = Some(remedy.into());
        self
    }

    /// The severity as a word, for a line of prose.
    pub fn severity_word(&self) -> &'static str {
        match self.severity {
            Severity::Error => "error",
            Severity::Warning => "warning",
            Severity::Note => "note",
        }
    }
}

/// What a command ended on — the same three-way split as the exit codes.
///
/// Three values, not two, because a consumer that has to re-derive "could not
/// answer" from the findings has re-implemented the routing rule the exit codes
/// exist to carry. `scripts/findings-to-github.py` maps this straight to the
/// process's own exit code, and a two-valued `result` made it turn `doctor`'s
/// exit 1 into a 2 — routing an unreachable database to the author of the
/// schema change, which is exactly what §9.8 is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Outcome {
    /// Nothing to act on. Exit 0.
    Ok,
    /// The command answered and found something. Exit 2.
    Findings,
    /// The command could not answer. Exit 1.
    Unanswerable,
}

/// What a read-only command produced.
///
/// Generic over the payload so a command with one — `verify`'s drift report,
/// `status`'s environment rows — carries it without inventing a second
/// envelope. Commands with nothing but diagnostics use [`Report::plain`].
#[derive(Debug, Serialize, schemars::JsonSchema)]
#[schemars(bound = "T: schemars::JsonSchema")]
pub struct Report<T: Serialize> {
    pub schema_version: u32,
    pub tool_version: &'static str,
    pub command: &'static str,

    /// Derived from the findings rather than set by the caller, so it cannot
    /// come to disagree with them — except for [`Outcome::Unanswerable`], which
    /// no finding can imply and which the command marks explicitly with
    /// [`Report::unanswerable`].
    pub result: Outcome,

    pub findings: Vec<Finding>,

    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<T>,
}

impl Report<()> {
    /// A report that is nothing but its diagnostics.
    pub fn plain(command: &'static str, findings: Vec<Finding>) -> Self {
        Report::new(command, findings, None)
    }
}

/// What an answered prompt left to edit, for the plan that restarts after it: one
/// place every `plan` report is built from adds it, so a restart or an early exit (a
/// conversion asked, a blocker, a stale tree, a failed step) cannot forget it.
static CARRIED: std::sync::Mutex<Vec<Finding>> = std::sync::Mutex::new(Vec::new());

/// Adds to what every later `plan` report of this process starts with.
pub fn carry(findings: Vec<Finding>) {
    CARRIED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .extend(findings);
}

impl<T: Serialize> Report<T> {
    pub fn new(command: &'static str, findings: Vec<Finding>, data: Option<T>) -> Self {
        let findings = if command == "plan" {
            let carried = CARRIED
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            carried.iter().cloned().chain(findings).collect()
        } else {
            findings
        };
        let failed = findings.iter().any(|f| f.severity == Severity::Error);
        Self {
            schema_version: SCHEMA_VERSION,
            tool_version: env!("CARGO_PKG_VERSION"),
            command,
            result: if failed {
                Outcome::Findings
            } else {
                Outcome::Ok
            },
            findings,
            data,
        }
    }

    /// Marks this report as one the command could not answer (exit 1).
    ///
    /// Deliberately explicit. No pattern in the findings distinguishes "the
    /// database is unreachable" from "the declarations are invalid" — both are
    /// errors — so the command that knows which it was has to say so.
    pub fn unanswerable(mut self) -> Self {
        self.result = Outcome::Unanswerable;
        self
    }

    pub fn has_errors(&self) -> bool {
        self.findings.iter().any(|f| f.severity == Severity::Error)
    }

    /// Prints as JSON and returns the outcome the command should end on.
    ///
    /// Returning rather than exiting: a command may have cleanup — a lock to
    /// release — and a print that also exited would skip it.
    pub fn emit_json(&self) -> anyhow::Result<()> {
        println!("{}", serde_json::to_string_pretty(self)?);
        self.outcome()
    }

    /// `Ok` when nothing failed, [`crate::Found`] when something did.
    pub fn outcome(&self) -> anyhow::Result<()> {
        if self.has_errors() {
            // The findings have been printed in full; a summary line underneath
            // them would say less than they already do.
            Err(crate::Found::reported().into())
        } else {
            Ok(())
        }
    }
}

/// Runs a step that must not escape the one-envelope contract.
///
/// Every read-only command has setup that can fail before it has anything to
/// report — selecting the dialect, listing the declarations, opening a runtime.
/// A `?` on any of them leaves stdout empty in JSON mode, and a consumer then
/// gets the converter's generic "produced no output" instead of a typed finding
/// naming the problem.
///
/// This was found seven separate times on this branch, one command at a time,
/// which is what a per-site fix looks like from the outside. Routing every such
/// step through one function is the structural version: a new fallible step is
/// wrapped or it is not, and that is visible at the call site.
///
/// The result is always [`Outcome::Unanswerable`] — the command did not get far
/// enough to answer — and the error is returned unchanged, so the exit code and
/// the human path are exactly what they were.
pub fn or_unanswerable<T>(
    command: &'static str,
    json: bool,
    id: &'static str,
    step: anyhow::Result<T>,
) -> anyhow::Result<T> {
    or_unanswerable_with(command, json, step, |e| {
        vec![Finding::error(id, format!("{e:#}"))]
    })
}

/// [`or_unanswerable`] for a step whose failure belongs to a file.
///
/// The located form existed at four call sites before it existed here, written
/// out by hand each time because the helper above had nowhere to put the path.
/// A finding that names the unreadable plan or the malformed ids file is worth
/// a parameter: it is what tells a consumer which of several files to open.
pub fn or_unanswerable_at<T>(
    command: &'static str,
    json: bool,
    id: &'static str,
    file: impl AsRef<Path>,
    step: anyhow::Result<T>,
) -> anyhow::Result<T> {
    or_unanswerable_with(command, json, step, |e| {
        vec![Finding::error(id, format!("{e:#}")).at(&file, None)]
    })
}

/// [`or_unanswerable`] for a step that had gathered warnings before it failed,
/// which go in the envelope after the failure (#1702, #1703).
///
/// Beside the error, never on it. A wrapper error type hid the typed refusal
/// it wrapped from every `downcast` (#1726), and anyhow's own `context`, which
/// keeps the downcast, prints its top message twice under `{:#}` (measured on
/// anyhow 1.0.104) — so the step returns its error untouched and the caller
/// hands the warnings in here (DEC-1726.1). In human mode they are the
/// caller's to print, before the error, as they were gathered.
pub fn or_unanswerable_beside<T>(
    command: &'static str,
    json: bool,
    id: &'static str,
    step: anyhow::Result<T>,
    warnings: Vec<Finding>,
) -> anyhow::Result<T> {
    or_unanswerable_with(command, json, step, |e| failure_findings(e, id, warnings))
}

/// Declarations that failed to load, as the findings each would be.
#[derive(Debug)]
pub struct LoadProblems(pub Vec<Finding>);

impl std::fmt::Display for LoadProblems {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the declarations have {} problem(s)", self.0.len())
    }
}

impl std::error::Error for LoadProblems {}

pub(crate) fn failure_findings(
    error: &anyhow::Error,
    id: &str,
    warnings: Vec<Finding>,
) -> Vec<Finding> {
    // Anyhow context keeps the typed cause: classify that cause, never its
    // display text, and keep the warnings after every individual refusal.
    let mut findings = match error.downcast_ref::<crate::Unexpressible>() {
        Some(errors) => errors.findings(),
        None if error.is::<LoadProblems>() => error
            .downcast_ref::<LoadProblems>()
            .map_or_else(Vec::new, |problems| problems.0.clone()),
        // The assertion's own finding keeps its id and location (#2401).
        None => match error.downcast_ref::<crate::plan_assert::Unanswerable>() {
            Some(unanswerable) => vec![unanswerable.0.clone()],
            None => vec![Finding::error(id, format!("{error:#}"))],
        },
    };
    findings.extend(warnings);
    findings
}

/// [`or_unanswerable`] for a step that fails with many findings at once.
///
/// The loader and the differ hand back one error per problem, and collapsing
/// them into a single message throws away the column name that is the whole
/// remedy. These callers keep their own human branch — a parse error is
/// rendered by miette, not by [`human`] — so this prints and returns nothing,
/// and the caller ends on its own error.
///
/// No `json` parameter, unlike [`or_unanswerable`]: there the flag is
/// unavoidable, because that function is on the success path too and has to
/// return the value either way. Here it would buy nothing and cost the caller a
/// second `if` on the same condition — every one of these callers has a human
/// branch, so they would write `unanswerable(.., json, ..)` and then
/// `if !json { .. }` next to it. One `if json { .. } else { .. }` is the shape
/// that was already there before this helper existed, and it also stops the
/// findings being built on the path that discards them.
///
/// Never `?`, and never a panic: a serialization failure here would be a bug in
/// this crate's own types, and returning it would replace the error actually
/// being reported with a different one. Of the call sites this and
/// [`or_unanswerable_at`] replaced, four used `?` and would have done exactly
/// that; two used `if let Ok`, one used `let _ = emit_json()`. Three spellings
/// of one decision is how the decision gets made differently by accident.
pub fn unanswerable(command: &'static str, findings: Vec<Finding>) {
    let report = Report::plain(command, findings).unanswerable();
    if let Ok(text) = serde_json::to_string_pretty(&report) {
        println!("{text}");
    }
}

fn or_unanswerable_with<T>(
    command: &'static str,
    json: bool,
    step: anyhow::Result<T>,
    findings: impl FnOnce(&anyhow::Error) -> Vec<Finding>,
) -> anyhow::Result<T> {
    match step {
        Ok(v) => Ok(v),
        Err(e) => {
            if !json {
                return Err(e);
            }
            unanswerable(command, findings(&e));
            Err(e)
        }
    }
}

/// A location's path as a person reads it.
///
/// It is a file name or an argument, so it is shown as other text from outside
/// is (DEC-2032.1): a line break in it would start a line the tool never wrote.
/// Only here; the JSON envelope keeps the path itself, which a consumer opens.
///
/// Where `\` separates directories, a path with nothing else to escape stays as
/// it is, so that it can still be pasted and followed.
pub(crate) fn shown_path(file: &str, backslash_separates: bool) -> String {
    let mut judged = file.to_owned();
    if backslash_separates {
        judged.retain(|c| c != '\\');
    }
    if Escaped(&judged).to_string() == judged {
        file.to_owned()
    } else {
        Escaped(file).to_string()
    }
}

/// Renders the findings for a person.
///
/// Deliberately plain: the rich span-annotated form belongs to the loader's own
/// miette diagnostics, which quote the source. This is the fallback for findings
/// that have no source to quote, and the whole of the `--format human` output
/// for commands whose findings never do.
pub fn human(findings: &[Finding]) -> String {
    let mut out = String::new();
    for f in findings {
        let where_ = match &f.location {
            Some(l) => {
                let file = shown_path(&l.file, cfg!(windows));
                match l.line {
                    Some(line) => format!("{file}:{line}: "),
                    None => format!("{file}: "),
                }
            }
            None => String::new(),
        };
        let label = match f.severity {
            Severity::Error => "error",
            Severity::Warning => "warning",
            Severity::Note => "note",
        };
        out.push_str(&format!("  {where_}{label}: {}\n", f.message));
        if let Some(r) = &f.remedy {
            out.push_str(&format!("    {r}\n"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn prose_is_shown_once_beside_escaped_errors_while_data_stays_raw() {
        for (part, shown) in [
            (
                "a\nb\r\u{1b}[31m\u{9b}\\c\u{200b}",
                r"a\nb\r\u{1b}[31m\u{9b}\\c\u{200b}",
            ),
            ("名前_ünï", "名前_ünï"),
        ] {
            let table = pbps_model::TableName::new("app", part);
            let error = pbps_dialect::DialectError::Invalid {
                dialect: "test",
                message: format!(
                    "column `{}` is invalid",
                    pbps_model::ColumnName::from(part).shown()
                ),
            };
            let finding = super::Finding::error(
                "dialect.rejected",
                format!("{table}: {error}", table = table.shown()),
            )
            .remedy(format!(
                "Repair {table}.\nThen validate again.",
                table = table.shown()
            ));
            let message = format!("app.{shown}: test: column `{shown}` is invalid");
            let remedy = format!("Repair app.{shown}.\nThen validate again.");
            assert_eq!(finding.message, message);
            assert_eq!(finding.remedy.as_deref(), Some(remedy.as_str()));
            assert_eq!(
                super::human(std::slice::from_ref(&finding)),
                format!("  error: {message}\n    {remedy}\n")
            );
            let report = super::Report::new(
                "validate",
                vec![finding],
                Some(serde_json::json!({ "table": table })),
            );
            let json = serde_json::to_value(report).unwrap();
            assert_eq!(json["findings"][0]["message"], message);
            assert_eq!(json["findings"][0]["remedy"], remedy);
            assert_eq!(json["data"]["table"], format!("app.{part}"));
        }
    }

    #[test]
    fn a_location_is_shown_inert_to_a_person_and_kept_as_it_is_in_json() {
        for (file, shown) in [
            (
                "schema/a\nerror: forged\r\u{1b}[2J.yml",
                r"schema/a\nerror: forged\r\u{1b}[2J.yml",
            ),
            ("schema/\u{202e}x.yml", r"schema/\u{202e}x.yml"),
            // Negative: an ordinary path is not rewritten.
            ("schema/名前 `x`.yml", "schema/名前 `x`.yml"),
        ] {
            for (line, at) in [(None, ""), (Some(7), ":7")] {
                let finding = super::Finding::error("x.y", "m").at(file, line);
                assert_eq!(
                    super::human(std::slice::from_ref(&finding)),
                    format!("  {shown}{at}: error: m\n")
                );
                let json = serde_json::to_value(&finding).unwrap();
                assert_eq!(json["location"]["file"], file);
            }
        }
    }

    #[test]
    fn a_separator_is_not_escaped_where_it_separates() {
        let windows = r"C:\p\schema\a.yml";
        assert_eq!(super::shown_path(windows, true), windows);
        // Negative: elsewhere a backslash is a character of the name, and is
        // doubled so that it is not read as an escape.
        assert_eq!(
            super::shown_path(r"schema/a\nb.yml", false),
            r"schema/a\\nb.yml"
        );
        // Anything else to escape escapes the whole path, separators too.
        assert_eq!(
            super::shown_path("C:\\p\\a\u{202e}.yml", true),
            r"C:\\p\\a\u{202e}.yml"
        );
    }

    #[test]
    fn diff_refusals_keep_each_reason_before_warnings_through_context() {
        let reasons = vec![
            pbps_diff::DiffError::IdentityChangeUnsupported {
                column: pbps_model::ColumnRef::new(
                    pbps_model::TableName::new("app", "products"),
                    "code",
                ),
            },
            pbps_diff::DiffError::GenerationChangeUnsupported {
                column: pbps_model::ColumnRef::new(
                    pbps_model::TableName::new("app", "order_lines"),
                    "total",
                ),
            },
        ];
        for context in [false, true] {
            let mut error = anyhow::Error::new(crate::Unexpressible(reasons.clone()));
            assert_eq!(error.to_string(), "2 change(s) cannot be expressed");
            if context {
                error = error.context("the declarations' bootstrap cannot be formed");
            }
            let findings = super::failure_findings(
                &error,
                "plan.failed",
                vec![super::Finding::warning(
                    "catalog.partial",
                    "keep this warning",
                )],
            );
            assert_eq!(findings.len(), 3);
            for (finding, reason) in findings.iter().zip(&reasons) {
                assert_eq!(finding.id, "change.unexpressible");
                assert_eq!(finding.severity, super::Severity::Error);
                assert_eq!(finding.message, reason.to_string());
            }
            assert_eq!(findings[2].id, "catalog.partial");
            assert_eq!(findings[2].severity, super::Severity::Warning);
            assert_eq!(findings[2].message, "keep this warning");
        }
    }

    #[test]
    fn operational_errors_keep_their_id_and_context_before_warnings() {
        let error = anyhow::anyhow!("connection closed").context("catalog read failed");
        let findings = super::failure_findings(
            &error,
            "plan.failed",
            vec![super::Finding::warning(
                "catalog.partial",
                "keep this warning",
            )],
        );
        assert_eq!(findings.len(), 2);
        assert_eq!(findings[0].id, "plan.failed");
        assert_eq!(
            findings[0].message,
            "catalog read failed: connection closed"
        );
        assert_eq!(findings[1].id, "catalog.partial");
        assert!(error.downcast_ref::<crate::Unexpressible>().is_none());
    }

    use super::*;

    #[derive(Debug)]
    struct Typed;

    impl std::fmt::Display for Typed {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(f, "typed cause")
        }
    }

    impl std::error::Error for Typed {}

    #[test]
    fn a_failure_with_warnings_beside_it_comes_back_as_it_went_in() {
        for json in [false, true] {
            let step: anyhow::Result<()> = Err(anyhow::Error::new(Typed).context("refused"));
            let e = or_unanswerable_beside(
                "plan",
                json,
                "plan.failed",
                step,
                vec![Finding::warning("x.y", "not checked")],
            )
            .unwrap_err();
            // The typed cause is still there for `main` and every caller that
            // asks for it, and the text is not doubled (#1726).
            assert!(e.downcast_ref::<Typed>().is_some(), "json={json}");
            assert_eq!(format!("{e:#}"), "refused: typed cause", "json={json}");
        }
    }

    #[test]
    fn a_success_with_warnings_beside_it_is_still_a_success() {
        let ok = or_unanswerable_beside(
            "plan",
            true,
            "plan.failed",
            Ok(7),
            vec![Finding::warning("x.y", "not checked")],
        )
        .unwrap();
        assert_eq!(ok, 7);
    }

    #[test]
    fn a_report_with_only_warnings_is_still_ok() {
        let r = Report::plain("validate", vec![Finding::warning("x.y", "careful")]);
        assert_eq!(r.result, Outcome::Ok);
        assert!(!r.has_errors());
        assert!(r.outcome().is_ok());
    }

    /// The severity decides the exit code, so a command must not be able to
    /// report an error and still be counted a success by forgetting to say so.
    #[test]
    fn one_error_among_warnings_makes_the_report_fail() {
        let r = Report::plain(
            "validate",
            vec![
                Finding::note("a.b", "fyi"),
                Finding::error("c.d", "broken"),
                Finding::warning("e.f", "careful"),
            ],
        );
        assert_eq!(r.result, Outcome::Findings);
        assert!(r.outcome().is_err());
    }

    /// A consumer keys off `id`, so it has to survive into the JSON unchanged,
    /// and an absent location or remedy must be absent rather than null — a
    /// consumer that has to distinguish `null` from missing has two cases where
    /// there is one fact.
    #[test]
    fn the_json_omits_what_a_finding_does_not_have() {
        let r = Report::plain(
            "fmt",
            vec![Finding::error("fmt.not-canonical", "rewrite me")],
        );
        let v = serde_json::to_value(&r).unwrap();
        assert_eq!(v["schema_version"], SCHEMA_VERSION);
        assert_eq!(v["findings"][0]["id"], "fmt.not-canonical");
        assert_eq!(v["findings"][0]["severity"], "error");
        assert!(v["findings"][0].get("location").is_none());
        assert!(v["findings"][0].get("remedy").is_none());
        assert!(v.get("data").is_none());
    }

    /// The converter maps `result` straight to its own exit code, so the third
    /// value has to survive into the JSON under the name it is documented by.
    #[test]
    fn an_unanswerable_report_says_so_in_the_json() {
        let r = Report::plain(
            "doctor",
            vec![Finding::error("environment.unreachable", "no")],
        )
        .unanswerable();
        let v = serde_json::to_value(&r).unwrap();
        assert_eq!(v["result"], "unanswerable");
        // The findings are unchanged: only the routing differs.
        assert_eq!(v["findings"][0]["id"], "environment.unreachable");
    }

    /// The error is returned unchanged, so the exit code and the human path are
    /// exactly what they were before the envelope existed.
    #[test]
    fn a_wrapped_failure_is_still_the_same_failure() {
        let err = or_unanswerable::<()>(
            "doctor",
            false,
            "project.unsupported-dialect",
            Err(anyhow::anyhow!("no postgres yet")),
        )
        .unwrap_err();
        assert_eq!(err.to_string(), "no postgres yet");

        // And a step that succeeds passes straight through.
        let ok = or_unanswerable("doctor", true, "x.y", Ok(7)).unwrap();
        assert_eq!(ok, 7);
    }

    #[test]
    fn a_located_finding_carries_its_file_and_line() {
        let f = Finding::error("load.semantic", "bad type").at("schema/dbo.t.yml", Some(7));
        let v = serde_json::to_value(&f).unwrap();
        assert_eq!(v["location"]["file"], "schema/dbo.t.yml");
        assert_eq!(v["location"]["line"], 7);
        assert!(human(std::slice::from_ref(&f)).contains("schema/dbo.t.yml:7: error: bad type"));
    }
}
