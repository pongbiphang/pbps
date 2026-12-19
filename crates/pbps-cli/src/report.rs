//! Turning results into text a person can read and act on.
//!
//! The principle here is that **every blocked situation comes with a command you
//! can copy and paste**. Non-interactive environments are never prompted
//! (constraint 6 in CLAUDE.md), so the error message itself has to be the
//! instructions — otherwise a user reading a CI log sees "this is ambiguous" with
//! no idea what to type.

use std::borrow::Cow;

use pbps_dialect::AddedByRebuild;
use pbps_diff::{Blocker, RenameSide};
use pbps_model::ColumnChange;
use pbps_model::ConstraintChange;
use pbps_model::ExtensionChange;
use pbps_model::GrantChange;
use pbps_model::IndexChange;
use pbps_model::ModuleChange;
use pbps_model::PartitionChange;
use pbps_model::PolicyChange;
use pbps_model::RoleChange;
use pbps_model::RowChange;
use pbps_model::SearchChange;
use pbps_model::TableChange;
use pbps_model::TablePropertyChange;
use pbps_model::TypeChange;
use pbps_model::TypeValueChange;
use pbps_model::adoption::{AdditionRehearsal, Remark};
use pbps_model::change::DeleteCause;
use pbps_model::escape::Escaped;
use pbps_model::plan_names::{At, Holder, PlanNames};
use pbps_model::{Change, ChangeSet, DriftReport, Intent, RiskClass, TableName};

/// The command that records a package's drop, and its batch spelling: the one
/// place the name lives, so a rename is a one-line change (DEC-2447.9).
pub(crate) const DROP_EXTENSION: &str = "drop-extension";
pub(crate) const DROP_SEARCH: &str = "drop-search";
/// The batch spelling of a text search rename (DEC-2728.5).
pub(crate) const RENAME_SEARCH: &str = "rename-search";

/// The command that retires an exclusion constraint (DEC-2448.4). It has no
/// batch spelling: its target is a table and a name, which the batch's pairs
/// cannot carry.
pub(crate) const DROP_EXCLUSION: &str = "drop-exclusion";

/// One intent in the user's own vocabulary.
///
/// An intent retains its meaning, not where it was supplied (SPEC §6). Describe
/// the operation without inventing an annotation for a command or prompt answer.
pub fn intent(i: &Intent) -> String {
    match i {
        Intent::RenameType { from, to } => {
            format!("rename type {} -> {}", from.shown(), to.shown())
        }
        Intent::DropType { name, reason } => {
            format!("drop type {} (reason: {reason})", name.shown())
        }
        Intent::RenameTable { from, to } => format!(
            "rename table {from} -> {to}",
            from = from.shown(),
            to = to.shown()
        ),
        Intent::RenameColumn { table, from, to } => {
            format!(
                "rename column {table}.{from} -> {table}.{to}",
                table = table.shown(),
                from = from.shown(),
                to = to.shown(),
            )
        }
        Intent::DropTable { table, reason } => format!(
            "drop table {table} (reason: {reason})",
            table = table.shown()
        ),
        Intent::DropColumn { column, reason } => format!(
            "drop column {column} (reason: {reason})",
            column = column.shown()
        ),
        Intent::RenameRole { from, to } => format!(
            "rename role {from} -> {to}",
            from = from.shown(),
            to = to.shown(),
        ),
        Intent::DropRole { role, reason } => {
            format!("drop role {role} (reason: {reason})", role = role.shown(),)
        }
        Intent::DropExtension { name, reason } => {
            format!("drop extension {} (reason: {reason})", name.shown())
        }
        Intent::RenameSearch { from, to } => {
            format!("rename {} -> {}", from.shown(), to.shown())
        }
        Intent::DropSearch { name, reason } => {
            format!("drop {} (reason: {reason})", name.shown())
        }
        Intent::DropExclusion {
            table,
            name,
            reason,
        } => format!(
            "drop exclusion constraint {} on {} (reason: {reason})",
            name.shown(),
            table.shown()
        ),
        Intent::MoveRows {
            table,
            max_rows,
            reason,
        } => format!(
            "move at most {max_rows} DEFAULT-partition rows into {table} (reason: {reason})",
            table = table.shown()
        ),
    }
}

/// The remedy for `identity.replaced`, also appended to checkout ancestry
/// (DEC-1818.1). It prints only the step that is safe whatever the project
/// holds. Adopting the database's identities has no safe single step (#3261),
/// so no command that writes is offered for it. Every unknown argument is a
/// quoted placeholder: a command pasted unfinished is refused (SPEC §6.4).
pub(crate) fn identity_remedy() -> String {
    let (id, env) = (placeholder("id"), placeholder("name"));
    format!(
        "Restore the recorded identity files from git history or from the repository that holds \
         them, then plan again; `pbps state show {id} --env {env}` names the recorded identities \
         and commit. Adopting the database's identities instead is not a single safe step: read \
         SPEC 7.1 and DEC-1818.1 first."
    )
}

pub fn blockers(list: &[Blocker]) -> String {
    blockers_with_intents(list, &[])
}

pub fn blockers_with_intents(list: &[Blocker], supplied: &[Intent]) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "{} change(s) could not be decided automatically\n",
        list.len()
    ));
    for b in list {
        out.push('\n');
        out.push_str(&one_blocker(b));
    }
    if let Some(batch) = batch_remedy(list, supplied) {
        out.push('\n');
        out.push_str(&batch);
        out.push('\n');
    }
    out
}

/// Keep the complete remedy in one finding rather than copying a growing batch
/// into every blocker. The individual finding IDs retain their meaning.
pub fn blocker_findings(list: &[Blocker]) -> Vec<crate::output::Finding> {
    let mut findings: Vec<_> = list.iter().map(blocker_finding).collect();
    if let Some(batch) = batch_remedy(list, &[]) {
        findings.push(
            crate::output::Finding::note(
                "identity.batch-required",
                "Record all pending identity decisions together.",
            )
            .remedy(batch),
        );
    }
    findings
}

fn decision_count(blocker: &Blocker) -> Option<usize> {
    match blocker {
        Blocker::AmbiguousTypes { disappeared, .. } => Some(disappeared.len()),
        Blocker::DropTypeNeedsReason { .. } => Some(1),
        Blocker::AmbiguousColumns { disappeared, .. } => Some(disappeared.len()),
        Blocker::AmbiguousRoles { disappeared, .. } => Some(disappeared.len()),
        Blocker::AmbiguousTables { disappeared, .. } => Some(disappeared.len()),
        Blocker::DropColumnNeedsReason { .. }
        | Blocker::DropTableNeedsReason { .. }
        | Blocker::DropExtensionNeedsReason { .. }
        | Blocker::DropSearchNeedsReason { .. }
        | Blocker::DropRoleNeedsReason { .. } => Some(1),
        // Answered by its own command only, or by no intent at all: counted as
        // no decision, so it neither forms nor prevents a batch of the others.
        Blocker::DropExclusionNeedsReason { .. } | Blocker::IdentityReplaced { .. } => Some(0),
        Blocker::ProvisionalTableIdentity { blocker, .. } => decision_count(blocker),
        Blocker::UnusedIntent { .. }
        | Blocker::ConflictingRenameIntents { .. }
        | Blocker::RenameTargetExists { .. }
        | Blocker::UnrepresentableName { .. }
        | Blocker::MissingType { .. }
        | Blocker::MissingTable { .. }
        | Blocker::MoveNotBesideDefault { .. } => None,
    }
}

fn pair_flag(flag: &str, first: &str, second: &str, second_name: &str) -> String {
    format!(
        "{flag} {} {}",
        shell_arg(first).unwrap_or_else(|| placeholder("object name")),
        shell_arg(second).unwrap_or_else(|| {
            // Placeholder prose must never become a recorded audit reason.
            if second_name == "why" {
                "\"\"".into()
            } else {
                placeholder(second_name)
            }
        }),
    )
}

fn supplied_flag(intent: &Intent) -> Option<String> {
    Some(match intent {
        Intent::RenameType { from, to } => pair_flag(
            "--rename-type",
            &from.raw().to_string(),
            &to.raw().to_string(),
            "new",
        ),
        Intent::DropType { name, reason } => pair_flag(
            "--drop-type",
            &name.raw().to_string(),
            reason.as_ref(),
            "why",
        ),
        Intent::RenameColumn { table, from, to } => pair_flag(
            "--rename",
            &format!(
                "{table}.{from}",
                table = table.raw(),
                // Preserve raw command arguments for shell_arg.
                from = from.raw(),
            ),
            to.raw(),
            "new column",
        ),
        Intent::RenameTable { from, to } => pair_flag(
            "--rename-table",
            &from.raw().to_string(),
            &to.raw().to_string(),
            "new table",
        ),
        Intent::RenameRole { from, to } => {
            pair_flag("--rename-role", from.raw(), to.raw(), "new role")
        }
        Intent::DropColumn { column, reason } => {
            pair_flag("--drop", &column.raw().to_string(), reason.as_ref(), "why")
        }
        Intent::DropTable { table, reason } => pair_flag(
            "--drop-table",
            &table.raw().to_string(),
            reason.as_ref(),
            "why",
        ),
        Intent::DropRole { role, reason } => {
            pair_flag("--drop-role", role.raw(), reason.as_ref(), "why")
        }
        Intent::DropExtension { name, reason } => pair_flag(
            &format!("--{DROP_EXTENSION}"),
            name.raw(),
            reason.as_ref(),
            "why",
        ),
        Intent::RenameSearch { from, to } => pair_flag(
            &format!("--{RENAME_SEARCH}"),
            &from.raw().to_string(),
            &to.raw().to_string(),
            "new name",
        ),
        Intent::DropSearch { name, reason } => pair_flag(
            &format!("--{DROP_SEARCH}"),
            &name.raw().to_string(),
            reason.as_ref(),
            "why",
        ),
        // MoveRows and DropExclusion remain separate commands (SPEC §6.5); do
        // not advertise an option the identity batch does not accept.
        Intent::DropExclusion { .. } | Intent::MoveRows { .. } => return None,
    })
}

fn batch_remedy(list: &[Blocker], supplied: &[Intent]) -> Option<String> {
    // A conflict or unused intent must be corrected before it can be carried
    // forward as a valid answer. Resolution already classifies those cases.
    let pending: usize = list
        .iter()
        .map(decision_count)
        .collect::<Option<Vec<_>>>()?
        .iter()
        .sum();
    if pending + supplied.len() < 2 {
        return None;
    }
    let mut flags = supplied
        .iter()
        .map(supplied_flag)
        .collect::<Option<Vec<_>>>()?;
    let mut choices = Vec::new();
    for blocker in list {
        batch_flags(blocker, &mut flags, &mut choices);
    }
    let mut out = String::from(
        "Identity decisions are recorded together; separate single-intent commands cannot record a partial answer.\n",
    );
    if !supplied.is_empty() {
        out.push_str("The supplied intents were valid but not recorded. Include them again with the remaining decisions.\n");
    }
    out.push_str("Replace the quoted placeholders with your own values, quoted for your shell.\n");
    out.push_str(&format!("    pbps intent {}\n", flags.join(" ")));
    if !choices.is_empty() {
        out.push_str("Append one chosen disposition for each disappeared object to that same command; no rename is chosen for you:\n");
        out.push_str(&choices.join("\n"));
        out.push('\n');
    }
    Some(out)
}

fn batch_flags(blocker: &Blocker, fixed: &mut Vec<String>, choices: &mut Vec<String>) {
    let mut alternatives = |rename: &str, drop: &str, from: &str, targets: Vec<String>| {
        for to in targets {
            choices.push(format!(
                "    if renamed: {}",
                pair_flag(rename, from, &to, "new name")
            ));
        }
        choices.push(format!(
            "    if dropped: {}",
            pair_flag(drop, from, "", "why")
        ));
    };
    match blocker {
        Blocker::AmbiguousTypes {
            disappeared,
            appeared,
        } => {
            for from in disappeared {
                alternatives(
                    "--rename-type",
                    "--drop-type",
                    &from.raw().to_string(),
                    appeared.iter().map(|n| n.raw().to_string()).collect(),
                );
            }
        }
        Blocker::DropTypeNeedsReason { name } => {
            fixed.push(pair_flag("--drop-type", &name.raw().to_string(), "", "why"))
        }
        Blocker::AmbiguousColumns {
            table,
            disappeared,
            appeared,
        } => {
            for from in disappeared {
                alternatives(
                    "--rename",
                    "--drop",
                    &format!(
                        "{table}.{from}",
                        table = table.raw(),
                        // Preserve raw command arguments for shell_arg.
                        from = from.raw(),
                    ),
                    appeared.iter().map(|c| c.raw().to_owned()).collect(),
                );
            }
        }
        Blocker::AmbiguousTables {
            disappeared,
            appeared,
        } => {
            for from in disappeared {
                alternatives(
                    "--rename-table",
                    "--drop-table",
                    &from.raw().to_string(),
                    appeared.iter().map(|name| name.raw().to_string()).collect(),
                );
            }
        }
        Blocker::AmbiguousRoles {
            disappeared,
            appeared,
        } => {
            for from in disappeared {
                alternatives(
                    "--rename-role",
                    "--drop-role",
                    from.raw(),
                    appeared.iter().map(|name| name.raw().to_owned()).collect(),
                );
            }
        }
        Blocker::DropColumnNeedsReason { column } => {
            fixed.push(pair_flag("--drop", &column.raw().to_string(), "", "why"))
        }
        Blocker::DropTableNeedsReason { table } => fixed.push(pair_flag(
            "--drop-table",
            &table.raw().to_string(),
            "",
            "why",
        )),
        Blocker::DropRoleNeedsReason { role } => {
            fixed.push(pair_flag("--drop-role", role.raw(), "", "why"))
        }
        Blocker::DropExtensionNeedsReason { name } => fixed.push(pair_flag(
            &format!("--{DROP_EXTENSION}"),
            name.raw(),
            "",
            "why",
        )),
        Blocker::DropSearchNeedsReason { name } => fixed.push(pair_flag(
            &format!("--{DROP_SEARCH}"),
            &name.raw().to_string(),
            "",
            "why",
        )),
        Blocker::ProvisionalTableIdentity { from, to, blocker } => {
            // A derived column choice is conditional on its table identity.
            // Putting its flag on the fixed command would silently decide it.
            choices.push(format!(
                "    only if {from} -> {to} is the table rename you choose:",
                from = from.shown(),
                to = to.shown()
            ));
            let mut conditional = Vec::new();
            batch_flags(blocker, &mut conditional, choices);
            choices.extend(conditional.into_iter().map(|flag| format!("      {flag}")));
        }
        Blocker::DropExclusionNeedsReason { .. }
        | Blocker::IdentityReplaced { .. }
        | Blocker::UnusedIntent { .. }
        | Blocker::ConflictingRenameIntents { .. }
        | Blocker::RenameTargetExists { .. }
        | Blocker::UnrepresentableName { .. }
        | Blocker::MissingType { .. }
        | Blocker::MissingTable { .. }
        | Blocker::MoveNotBesideDefault { .. } => {}
    }
}

#[cfg(test)]
mod batch_tests {
    /// A comment's line says which kind of part it is on, and a primary key has no name to
    /// say (#2729). Negative: no two kinds under one name read alike.
    #[test]
    fn a_constraint_comment_is_named_by_its_kind() {
        use pbps_model::{CommentTarget, CommentedConstraint as Constraint};
        let said = |constraint| {
            super::comment_subject(&CommentTarget::Constraint {
                uid: "t_000000".parse().unwrap(),
                table: "app.t".parse().unwrap(),
                constraint,
            })
        };
        let n = || "n".into();
        assert_eq!(
            [
                said(Constraint::PrimaryKey { name: Some(n()) }),
                said(Constraint::Unique { name: n() }),
                said(Constraint::ForeignKey { name: n() }),
                said(Constraint::Check { name: n() }),
                said(Constraint::Exclusion { name: n() }),
            ],
            [
                "primary key comment",
                "unique constraint n comment",
                "foreign key n comment",
                "check n comment",
                "exclusion constraint n comment",
            ]
        );
    }

    use super::*;
    use pbps_model::ModuleChange;

    #[test]
    fn module_counts_distinguish_raw_names_from_their_display_spelling() {
        let id: pbps_model::ModuleId = "app.x\n\\\u{200b}(integer)".parse().unwrap();
        let escaped: pbps_model::ModuleId = id.shown().to_string().parse().unwrap();
        let changes: Vec<_> = [id.clone(), id, escaped]
            .into_iter()
            .map(|id| {
                pbps_model::PlannedChange::new(Change::Module(ModuleChange::DropModule {
                    id,
                    kind: pbps_model::ModuleKind::Function,
                }))
            })
            .collect();
        let ids = pbps_model::IdsFile::default();
        let names = PlanNames::of(&changes, &ids).unwrap();
        assert_eq!(touched(&names), (0, 2));
        // Neither rendering choice is allowed to collapse distinct identities.
        let changes = &changes[..2];
        assert_eq!(touched(&PlanNames::of(changes, &ids).unwrap()), (0, 1));
    }

    #[cfg(unix)]
    #[test]
    fn standalone_remedy_commands_round_trip_raw_table_and_column_names() {
        for part in [r"one\backslash", "名前_ünï"] {
            let table = TableName::new("app", part);
            for (blocker, expected) in [
                (
                    Blocker::DropTableNeedsReason {
                        table: table.clone(),
                    },
                    vec![
                        "drop-table".into(),
                        format!("app.{part}"),
                        "--reason".into(),
                        "".into(),
                    ],
                ),
                (
                    Blocker::DropColumnNeedsReason {
                        column: table.column(part),
                    },
                    vec![
                        "drop".into(),
                        format!("app.{part}.{part}"),
                        "--reason".into(),
                        "".into(),
                    ],
                ),
                (
                    Blocker::AmbiguousTables {
                        disappeared: vec![table.clone()],
                        appeared: vec![TableName::new("app", "new")],
                    },
                    vec![
                        "rename-table".into(),
                        format!("app.{part}"),
                        "app.new".into(),
                    ],
                ),
                (
                    Blocker::AmbiguousColumns {
                        table: table.clone(),
                        disappeared: vec!["old".into()],
                        appeared: vec![part.into()],
                    },
                    vec!["rename".into(), format!("app.{part}.old"), part.into()],
                ),
            ] {
                let text = one_blocker(&blocker);
                let command = text
                    .lines()
                    .find_map(|line| line.split_once("pbps ").map(|(_, command)| command))
                    .unwrap();
                let script = format!("set -- {command}; printf '%s\\0' \"$@\"");
                let output = std::process::Command::new("sh")
                    .args(["-c", &script])
                    .output()
                    .unwrap();
                assert!(output.status.success(), "{output:?}");
                let args: Vec<&[u8]> = output
                    .stdout
                    .strip_suffix(&[0])
                    .expect("printf terminates the final argument")
                    .split(|&b| b == 0)
                    .collect();
                assert_eq!(
                    args,
                    expected.iter().map(String::as_bytes).collect::<Vec<_>>(),
                    "{text:?}"
                );
            }
        }
        for part in ["a\u{1b}[31mb", "a\rb", "a\u{9b}b"] {
            let text = one_blocker(&Blocker::DropTableNeedsReason {
                table: TableName::new("app", part),
            });
            assert!(
                text.contains("pbps drop-table \"<table>\" --reason \"\""),
                "{text:?}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn pasteable_flags_round_trip_raw_names_and_refuse_terminal_controls() {
        // Parse the actual generated flags with a shell; comparing our own
        // quote spelling would miss an argument silently rewritten on paste.
        for part in [r"one\backslash", "名前_ünï"] {
            let table = TableName::new("app", part);
            let intent = Intent::RenameTable {
                from: table.clone(),
                to: TableName::new("app", "new"),
            };
            let flags = supplied_flag(&intent).unwrap();
            let script = format!("set -- {flags}; printf '%s\\0' \"$@\"");
            let output = std::process::Command::new("sh")
                .args(["-c", &script])
                .output()
                .unwrap();
            assert!(output.status.success(), "{output:?}");
            let args: Vec<&[u8]> = output
                .stdout
                .strip_suffix(&[0])
                .expect("printf terminates the final argument")
                .split(|&b| b == 0)
                .collect();
            assert_eq!(
                args,
                [
                    b"--rename-table".as_slice(),
                    format!("app.{part}").as_bytes(),
                    b"app.new".as_slice()
                ]
            );
            let column = Intent::RenameColumn {
                table,
                from: part.into(),
                to: "next".into(),
            };
            let flags = supplied_flag(&column).unwrap();
            let script = format!("set -- {flags}; printf '%s\\0' \"$@\"");
            let output = std::process::Command::new("sh")
                .args(["-c", &script])
                .output()
                .unwrap();
            let args: Vec<&[u8]> = output
                .stdout
                .strip_suffix(&[0])
                .expect("printf terminates the final argument")
                .split(|&b| b == 0)
                .collect();
            assert_eq!(args[1], format!("app.{part}.{part}").as_bytes());
        }
        for part in ["a\u{1b}[31mb", "a\rb", "a\u{9b}b", "a\u{200b}b"] {
            let table = TableName::new("app", part);
            let intent = Intent::DropTable {
                table,
                reason: "retired".parse().unwrap(),
            };
            assert_eq!(
                supplied_flag(&intent).unwrap(),
                "--drop-table \"<object name>\" retired"
            );
        }
        assert_eq!(shell_arg("名前_ünï"), Some("\"名前_ünï\"".into()));
        // The existing cross-shell refusals continue to apply.
        for part in ["-flag", "trailing\\", r"two\\slashes", "$expand", "a!b"] {
            assert_eq!(shell_arg(part), None, "{part:?}");
        }
    }

    #[test]
    fn human_and_json_share_one_complete_batch_without_changing_blocker_ids() {
        let blockers = vec![
            Blocker::DropColumnNeedsReason {
                column: "app.t.old".parse().unwrap(),
            },
            Blocker::DropRoleNeedsReason {
                role: "old reader".into(),
            },
        ];
        let human = super::blockers(&blockers);
        let findings = blocker_findings(&blockers);
        assert_eq!(findings.len(), 3);
        assert_eq!(findings[0].id, "identity.drop-column-needs-reason");
        assert_eq!(findings[1].id, "identity.drop-role-needs-reason");
        let remedy = findings[2].remedy.as_ref().unwrap();
        assert!(human.contains(remedy));
        assert!(
            remedy.contains("pbps intent --drop app.t.old \"\" --drop-role \"old reader\" \"\"")
        );
        assert_eq!(blocker_findings(&blockers[..1]).len(), 1);
    }

    /// A package drop is described, advertised and remedied in the same words
    /// as every other recorded drop: the batch carries it with a reason left to
    /// the person, a command a person can run, and the intent shows as written
    /// (DEC-2447.8).
    #[test]
    fn a_package_drop_reads_as_a_decision_in_every_report() {
        let missing = Blocker::DropExtensionNeedsReason {
            name: "citext".into(),
        };
        let human = super::blockers(std::slice::from_ref(&missing));
        assert!(
            human.contains("pbps drop-extension citext --reason \"\""),
            "{human}"
        );
        assert!(human.contains("a drop must record why"), "{human}");
        let finding = blocker_finding(&missing);
        assert_eq!(finding.id, "identity.drop-extension-needs-reason");
        let batch = blocker_findings(&[
            missing.clone(),
            Blocker::DropColumnNeedsReason {
                column: "app.t.old".parse().unwrap(),
            },
        ]);
        let remedy = batch.last().unwrap().remedy.as_ref().unwrap();
        assert!(remedy.contains("--drop-extension citext \"\""), "{remedy}");
        let supplied = Intent::DropExtension {
            name: "citext".into(),
            reason: "retired".parse().unwrap(),
        };
        assert_eq!(
            supplied_flag(&supplied).unwrap(),
            "--drop-extension citext retired"
        );
        assert_eq!(intent(&supplied), "drop extension citext (reason: retired)");
        // Negative: a name a shell cannot carry safely becomes a placeholder
        // and never a command that runs another one.
        let hostile = Intent::DropExtension {
            name: "a\u{1b}[31mb".into(),
            reason: "r".parse().unwrap(),
        };
        assert_eq!(
            supplied_flag(&hostile).unwrap(),
            "--drop-extension \"<object name>\" r"
        );
    }

    /// A retired exclusion constraint reads as a decision in the report, as a drop
    /// does, with a command a person can run; it cannot join a batch, so it neither
    /// forms one nor hides one (DEC-2448.4).
    #[test]
    fn an_exclusion_drop_reads_as_a_decision_with_its_own_command() {
        let missing = Blocker::DropExclusionNeedsReason {
            table: "app.booking".parse().unwrap(),
            name: "no_overlap".into(),
        };
        let human = super::blockers(std::slice::from_ref(&missing));
        assert!(
            human.contains("pbps drop-exclusion app.booking no_overlap --reason \"\""),
            "{human}"
        );
        assert!(human.contains("a drop must record why"), "{human}");
        assert!(human.contains("a rename is a drop and an add"), "{human}");
        assert_eq!(
            blocker_finding(&missing).id,
            "identity.drop-exclusion-needs-reason"
        );
        // Counted as no decision: alone it makes no batch, and beside a batch it
        // does not break it.
        assert!(batch_remedy(std::slice::from_ref(&missing), &[]).is_none());
        let mixed = batch_remedy(
            &[
                missing.clone(),
                Blocker::DropColumnNeedsReason {
                    column: "app.t.a".parse().unwrap(),
                },
                Blocker::DropColumnNeedsReason {
                    column: "app.t.b".parse().unwrap(),
                },
            ],
            &[],
        )
        .unwrap();
        assert!(!mixed.contains("no_overlap"), "{mixed}");
        let supplied = Intent::DropExclusion {
            table: "app.booking".parse().unwrap(),
            name: "no_overlap".into(),
            reason: "retired".parse().unwrap(),
        };
        assert_eq!(
            intent(&supplied),
            "drop exclusion constraint no_overlap on app.booking (reason: retired)"
        );
        // Negative: nothing advertises a batch option that does not exist.
        assert_eq!(supplied_flag(&supplied), None);
    }

    #[test]
    fn every_missing_identity_reason_is_an_empty_double_quoted_argument() {
        for blocker in [
            Blocker::DropColumnNeedsReason {
                column: "app.t.a".parse().unwrap(),
            },
            Blocker::DropTableNeedsReason {
                table: "app.t".parse().unwrap(),
            },
            Blocker::DropRoleNeedsReason {
                role: "reader".into(),
            },
            Blocker::DropTypeNeedsReason {
                name: r#"app."type space""#.parse().unwrap(),
            },
            Blocker::AmbiguousTypes {
                disappeared: vec!["app.old".parse().unwrap()],
                appeared: vec!["app.new".parse().unwrap()],
            },
        ] {
            let human = one_blocker(&blocker);
            assert!(human.contains("\"\""), "{human}");
            assert!(!human.contains("<why>") && !human.contains("<reason>"));
            if matches!(&blocker, Blocker::DropTypeNeedsReason { .. }) {
                assert!(!has_bare_placeholder(&human));
            }
            let json = blocker_finding(&blocker);
            assert!(
                json.remedy
                    .as_deref()
                    .unwrap_or(&json.message)
                    .contains("\"\"")
            );
        }
    }

    #[test]
    fn an_ambiguous_group_offers_flags_without_choosing_a_rename() {
        let blockers = [Blocker::AmbiguousColumns {
            table: "app.t".parse().unwrap(),
            disappeared: vec!["a".into(), "b".into()],
            appeared: vec!["x".into(), "y".into()],
        }];
        let remedy = batch_remedy(&blockers, &[]).unwrap();
        let command = remedy
            .lines()
            .find(|line| line.contains("pbps intent"))
            .unwrap();
        assert!(!command.contains("--rename"));
        for from in ["a", "b"] {
            for to in ["x", "y"] {
                assert!(remedy.contains(&format!("--rename app.t.{from} {to}")));
            }
            assert!(remedy.contains(&format!("--drop app.t.{from} \"\"")));
        }
    }

    #[test]
    fn incomplete_answers_are_retained_but_invalid_answers_are_not_endorsed() {
        let supplied = Intent::DropColumn {
            column: "app.t.a".parse().unwrap(),
            reason: "first reason".parse().unwrap(),
        };
        let pending = Blocker::DropColumnNeedsReason {
            column: "app.t.b".parse().unwrap(),
        };
        let remedy = batch_remedy(
            std::slice::from_ref(&pending),
            std::slice::from_ref(&supplied),
        )
        .unwrap();
        assert!(remedy.contains("valid but not recorded"));
        assert!(remedy.contains("pbps intent --drop app.t.a \"first reason\" --drop app.t.b \"\""));
        let invalid = Blocker::UnusedIntent {
            intent: supplied.clone(),
        };
        assert!(batch_remedy(&[pending, invalid], &[supplied]).is_none());
    }

    #[test]
    fn provisional_decisions_and_shell_sensitive_values_are_never_fixed_arguments() {
        let blocker = Blocker::ProvisionalTableIdentity {
            from: "app.old".parse().unwrap(),
            to: "app.new".parse().unwrap(),
            blocker: Box::new(Blocker::DropColumnNeedsReason {
                column: "app.new.old".parse().unwrap(),
            }),
        };
        let supplied = Intent::DropRole {
            role: "reader".into(),
            reason: "$REASON".parse().unwrap(),
        };
        let remedy = batch_remedy(&[blocker], &[supplied]).unwrap();
        let command = remedy
            .lines()
            .find(|line| line.contains("pbps intent"))
            .unwrap();
        assert_eq!(command.trim(), "pbps intent --drop-role reader \"\"");
        assert!(!remedy.contains("$REASON"));
        assert!(remedy.contains("only if app.old -> app.new"));
        assert!(remedy.contains("--drop app.new.old"));
    }
}

/// One blocker as a typed finding: a stable id, what happened, and the commands
/// that resolve it.
///
/// The remedy is the same text the human view prints — there is one description
/// of how to resolve an ambiguity, and a second one written for JSON would drift
/// from it the first time a command gained a flag.
pub fn blocker_finding(b: &Blocker) -> crate::output::Finding {
    fn id(b: &Blocker) -> &'static str {
        match b {
            Blocker::AmbiguousTypes { .. } => "identity.ambiguous-types",
            Blocker::IdentityReplaced { .. } => "identity.replaced",
            Blocker::DropTypeNeedsReason { .. } => "identity.drop-type-needs-reason",
            Blocker::ProvisionalTableIdentity { blocker, .. } => id(blocker),
            Blocker::AmbiguousColumns { .. } => "identity.ambiguous-columns",
            Blocker::AmbiguousTables { .. } => "identity.ambiguous-tables",
            Blocker::DropColumnNeedsReason { .. } => "identity.drop-column-needs-reason",
            Blocker::DropTableNeedsReason { .. } => "identity.drop-table-needs-reason",
            Blocker::AmbiguousRoles { .. } => "identity.ambiguous-roles",
            Blocker::DropRoleNeedsReason { .. } => "identity.drop-role-needs-reason",
            Blocker::DropExtensionNeedsReason { .. } => "identity.drop-extension-needs-reason",
            Blocker::DropSearchNeedsReason { .. } => "identity.drop-search-needs-reason",
            Blocker::DropExclusionNeedsReason { .. } => "identity.drop-exclusion-needs-reason",
            Blocker::UnusedIntent { .. } => "identity.unused-intent",
            Blocker::ConflictingRenameIntents { .. } => "identity.conflicting-rename-intents",
            Blocker::RenameTargetExists { .. } => "identity.rename-target-exists",
            Blocker::UnrepresentableName { .. } => "identity.unrepresentable-name",
            Blocker::MoveNotBesideDefault { .. } => "identity.move-not-beside-default",
            Blocker::MissingType { .. } => "identity.missing-type",
            Blocker::MissingTable { .. } => "identity.missing-table",
        }
    }
    let text = one_blocker(b);
    // The first line says what happened; the rest are the commands.
    let (message, remedy) = match text.split_once("\n\n") {
        Some((head, tail)) => (head.trim().to_owned(), tail.trim().to_owned()),
        None => (text.trim().to_owned(), String::new()),
    };
    let f = crate::output::Finding::error(id(b), message);
    if remedy.is_empty() {
        f
    } else {
        f.remedy(remedy)
    }
}

/// A table or type the database has and the pull left out: said as that, never as a drop,
/// with the reason the pass that left it out recorded (DEC-3498.2). How to retry is not said
/// here: it depends on the reason and on the command the user ran, and a sentence that is
/// wrong on one path is worse than none (#3522).
fn left_out_text(kind: &str, name: &str, why: &str) -> String {
    format!(
        "  {kind} `{name}` exists in the database and was left out of the pull: {why}. Its \
         identity remains recorded, so pull will not publish its absence.\n"
    )
}

fn one_blocker(b: &Blocker) -> String {
    let why = "\"\"";
    match b {
        Blocker::AmbiguousTypes {
            disappeared,
            appeared,
        } => format!(
            "  types {} disappeared; {} are new. Record a rename with renamed_from or pbps intent --rename-type, or supply pbps intent --drop-type {type_arg} {why}.\n",
            disappeared
                .iter()
                .map(|n| n.shown().to_string())
                .collect::<Vec<_>>()
                .join(", "),
            appeared
                .iter()
                .map(|n| n.shown().to_string())
                .collect::<Vec<_>>()
                .join(", "),
            type_arg = placeholder("type"),
        ),
        Blocker::IdentityReplaced { name, .. } => format!(
            "  {name}: the baseline records it under one identity, and identity resolution \
             gives this declared name another. Nothing was dropped, and no recorded drop \
             answers this.\n\n    {}\n",
            identity_remedy()
        ),
        Blocker::DropTypeNeedsReason { name } => {
            let argument =
                shell_arg(&name.raw().to_string()).unwrap_or_else(|| placeholder("type"));
            format!(
                "  type {} disappeared; record its reason with pbps intent --drop-type {argument} {why}\n",
                name.shown(),
            )
        }
        Blocker::MissingType {
            name,
            unrepresentable,
        } => match unrepresentable {
            Some(detail) => left_out_text("type", &name.shown().to_string(), detail),
            None => format!(
                "  type `{name}` is absent from the pulled schema; its identity remains \
                     recorded; pull cannot record a drop without explicit human intent\n",
                name = name.shown()
            ),
        },
        Blocker::MissingTable {
            name,
            unrepresentable,
        } => left_out_text("table", &name.shown().to_string(), unrepresentable),
        Blocker::ProvisionalTableIdentity { from, to, blocker } => format!(
            "  if {from} -> {to} is what you meant (provisional table identity):\n{}",
            one_blocker(blocker),
            from = from.shown(),
            to = to.shown()
        ),
        Blocker::AmbiguousColumns {
            table,
            disappeared,
            appeared,
        } => {
            let mut s = format!(
                "  {table}: {} disappeared, {} is new\n\n",
                disappeared
                    .iter()
                    .map(|c| c.shown().to_string())
                    .collect::<Vec<_>>()
                    .join(", "),
                appeared
                    .iter()
                    .map(|c| c.shown().to_string())
                    .collect::<Vec<_>>()
                    .join(", "),
                table = table.shown()
            );
            for from in disappeared {
                let source = format!(
                    "{table}.{from}",
                    table = table.raw(),
                    // Preserve raw command arguments for shell_arg.
                    from = from.raw(),
                );
                let source_arg = shell_arg(&source).unwrap_or_else(|| placeholder("object name"));
                for to in appeared {
                    let command = pair_flag("pbps rename", &source, to.raw(), "new column");
                    s.push_str(&format!(
                        "    if {from} was renamed to {to}:  {command}\n",
                        from = from.shown(),
                        to = to.shown(),
                    ));
                }
                s.push_str(&format!(
                    "    to drop {from}:                pbps drop {source_arg} --reason {why}\n",
                    from = from.shown(),
                ));
            }
            s
        }
        Blocker::AmbiguousTables {
            disappeared,
            appeared,
        } => {
            let mut s = format!(
                "  table {} disappeared, {} is new\n\n",
                join(disappeared.iter().map(TableName::shown)),
                join(appeared.iter().map(TableName::shown))
            );
            for from in disappeared {
                let source_arg =
                    shell_arg(&from.raw().to_string()).unwrap_or_else(|| placeholder("table"));
                for to in appeared {
                    let command = pair_flag(
                        "pbps rename-table",
                        &from.raw().to_string(),
                        &to.raw().to_string(),
                        "new table",
                    );
                    s.push_str(&format!(
                        "    if {from} was renamed to {to}:  {command}\n",
                        from = from.shown(),
                        to = to.shown()
                    ));
                }
                s.push_str(&format!(
                    "    to drop {from}:                pbps drop-table {source_arg} --reason {why}\n",
                    from = from.shown()
                ));
            }
            s
        }
        Blocker::DropColumnNeedsReason { column } => format!(
            "  {column} disappeared from the declarations, but a drop must record why (an audit asks for it)\n\n    pbps drop {argument} --reason {why}\n",
            column = column.shown(),
            argument =
                shell_arg(&column.raw().to_string()).unwrap_or_else(|| placeholder("column"))
        ),
        Blocker::DropTableNeedsReason { table } => format!(
            "  table {table} disappeared from the declarations, but a drop must record why\n\n    pbps drop-table {argument} --reason {why}\n",
            table = table.shown(),
            argument = shell_arg(&table.raw().to_string()).unwrap_or_else(|| placeholder("table"))
        ),
        Blocker::AmbiguousRoles {
            disappeared,
            appeared,
        } => {
            let mut s = format!(
                "  role {} disappeared, {} is new\n\n",
                join(disappeared.iter().map(pbps_model::RoleName::shown)),
                join(appeared.iter().map(pbps_model::RoleName::shown))
            );
            for from in disappeared {
                let source_arg = shell_arg(from.raw()).unwrap_or_else(|| placeholder("role"));
                for to in appeared {
                    let command = pair_flag("pbps rename-role", from.raw(), to.raw(), "new role");
                    s.push_str(&format!(
                        "    if {from} was renamed to {to}:  {command}\n",
                        from = from.shown(),
                        to = to.shown(),
                    ));
                }
                s.push_str(&format!(
                    "    to drop {from}:                pbps drop-role {source_arg} --reason {why}\n",
                    from = from.shown(),
                ));
            }
            s
        }
        Blocker::DropRoleNeedsReason { role } => format!(
            "  role {role} disappeared from the declarations, but a drop must record why — \
             its members lose whatever it granted\n\n    pbps drop-role {argument} --reason {why}\n",
            argument = shell_arg(role.raw()).unwrap_or_else(|| placeholder("role")),
            role = role.shown(),
        ),
        Blocker::DropExtensionNeedsReason { name } => format!(
            "  extension {name} disappeared from the declarations, but a drop must record why — \
             it deletes the package's members, including any table of theirs and its rows, and \
             what depends on it\n\n    pbps {DROP_EXTENSION} {argument} --reason {why}\n",
            argument = shell_arg(name.raw()).unwrap_or_else(|| placeholder("extension")),
            name = name.shown(),
        ),
        Blocker::DropSearchNeedsReason { name } => format!(
            "  {name} disappeared from the declarations, but a drop must record why — an \
             index or generated column that names it by a string literal must go first. If it \
             was renamed, say so with `renamed_from:` in the new declaration instead\n\n    \
             pbps {DROP_SEARCH} {argument} --reason {why}\n",
            argument = shell_arg(&name.raw().to_string()).unwrap_or_else(|| placeholder("object")),
            name = name.shown(),
        ),
        Blocker::DropExclusionNeedsReason { table, name } => format!(
            "  exclusion constraint {name} disappeared from {table}, but a drop must record why — \
             the guarantee it enforced is given up, and a rename is a drop and an add\n\n    \
             pbps {DROP_EXCLUSION} {table_arg} {name_arg} --reason {why}\n",
            table_arg = shell_arg(&table.raw().to_string()).unwrap_or_else(|| placeholder("table")),
            name_arg = shell_arg(name.raw()).unwrap_or_else(|| placeholder("constraint")),
            name = name.shown(),
            table = table.shown(),
        ),
        // A text search rename across kinds or schemas is well formed but no rename: the
        // engine's `RENAME TO` keeps both (DEC-2728.5), so say that rather than "a typo".
        Blocker::UnusedIntent {
            intent: Intent::RenameSearch { from, to },
        } if from.kind != to.kind || from.name.schema() != to.name.schema() => format!(
            "  a text search rename keeps its kind and its schema, so {from} cannot become {to}:\n    {}\n\n    declare the object under a new name in the same schema, or drop it and create the other one in two plans\n",
            intent(&Intent::RenameSearch {
                from: from.clone(),
                to: to.clone(),
            }),
            from = from.shown(),
            to = to.shown(),
        ),
        Blocker::UnusedIntent { intent: i } => {
            format!(
                "  this intent matches nothing in either the declarations or the identity file, likely a typo:\n    {}\n\n    correct the names where this intent was supplied: edit its declaration annotation, fix and rerun the command, or retry with a corrected prompt answer\n",
                intent(i)
            )
        }
        // The opposite complaint to the one above: these match too much. Every
        // one of them is well formed, and nothing says which the
        // author meant — so they are listed and none is performed.
        Blocker::ConflictingRenameIntents {
            side,
            name,
            intents,
        } => {
            let claim = match side {
                RenameSide::Source => format!("all rename {name}"),
                RenameSide::Target => format!("all rename something to {name}"),
            };
            let mut s = format!(
                "  {} intents {claim}, and nothing says which one you meant:\n",
                intents.len()
            );
            for i in intents {
                s.push_str(&format!("    {}\n", intent(i)));
            }
            // Where it was written, not where it was read. An intent reaches
            // `resolve` from a `renamed_from:` line, from the `pbps rename`
            // being run right now (`cmd_intent` appends it to the loaded ones)
            // or from an answer at the prompt, and a remedy naming only the
            // declarations sends the user to delete the annotation that is
            // right — after which the column it explained is an unexplained
            // addition and the old one an unexplained drop.
            // "the rest", not "the other": three columns can each carry
            // `renamed_from: old`, and an instruction to remove one of them
            // leaves two and the same blocker on the next run.
            s.push_str(
                "\n    keep one and drop the rest, each where it was written: a \
                 `renamed_from:` line in the declarations, or the `pbps rename` you \
                 have just run, or a prompt answer; correct the input and retry\n",
            );
            s
        }
        // Keeping the occupant can leave the source without a disposition, and
        // taking the annotation away cannot supply one: the disappearance
        // needs its own recorded intent (SPEC 7.1, #554). Conditional, since
        // another rename or a companion drop may already account for the
        // source, and then dropping the erroneous statement is all it takes. The drop command is named
        // by the source's own finding, which carries its kind.
        Blocker::RenameTargetExists { target } => format!(
            "  rename target {target} already exists in the declarations\n\n    \
             to keep the existing declaration, remove or correct the `renamed_from:` annotation or rename intent, \
             and unless another rename or a recorded drop already accounts for the source, decide what becomes of it: \
             declare it again, record its drop with a reason, or rename it to a name nothing holds; \
             to reuse that name for the source, first free the occupied target in an earlier revision\n"
        ),
        // No command fixes this one: unlike an ambiguous rename or a drop
        // missing a reason, the object itself has a name this tool's own
        // `.`-joined identity format cannot carry, so the remedy is renaming
        // the object, not resolving an ambiguity pbps can see both sides of.
        // `what` already carries the right noun for every case (`"schema"`,
        // `"table"`, `"column"`, `"view"`, `"routine"`, `"trigger"`), so one
        // message covers them all; `table` only adds a `"dbo.t: "` prefix
        // when there is a containing table worth naming (a column, or a
        // trigger's own table).
        Blocker::UnrepresentableName { what, part, table } => {
            let prefix = table
                .as_ref()
                .map(|t| format!("{t}: ", t = t.shown()))
                .unwrap_or_default();
            format!(
                "  {prefix}{what} `{part}` contains a `.`, which pbps uses to separate schema, \
                 table and column; it cannot mint an identity for this {what}.\n\n    rename \
                 the {what} so it no longer contains a `.`, then declare it (or pull) again\n"
            )
        }
        Blocker::MoveNotBesideDefault { table } => format!(
            "  {table} is not a range or list partition whose parent declares a DEFAULT \
             partition, so no rows can move into it\n\n    declare {table} as a range or list \
             partition beside the DEFAULT, or drop the `move-rows` request\n",
            table = table.shown()
        ),
    }
}

fn join(v: impl IntoIterator<Item = impl std::fmt::Display>) -> String {
    v.into_iter()
        .map(|value| value.to_string())
        .collect::<Vec<_>>()
        .join(", ")
}

/// The headline: how much, where, and how risky.
///
/// Printed above the change list so that the first thing a reader sees is the
/// shape of the plan rather than its first line. A plan touching sixty tables
/// scrolls past; a plan touching one and dropping a column does not, and the two
/// must not look the same for the first screenful (SPEC §14.1).
///
/// Stable by construction: the counts come from the typed ChangeSet and the risk
/// order is [`RiskClass::ALL`], so two runs over the same plan produce the same
/// text and a diff of two summaries means the plans really differ.
/// How many distinct tables and how many modules a change set touches.
///
/// `Change::table()` returns the *object* name, which for a view, procedure,
/// function or trigger is the module's own name — so counting its distinct
/// values called a one-view plan "1 table". `module_name()` is what separates
/// them, and it exists precisely because they are different kinds of object
/// (ADR-0002).
pub fn touched(names: &PlanNames<'_>) -> (usize, usize) {
    let mut tables = std::collections::BTreeSet::new();
    let mut modules = std::collections::BTreeSet::new();
    for (i, p) in names.changes().iter().enumerate() {
        match (p.change.module_id(), p.change.table()) {
            (Some(m), _) => {
                modules.insert(m.raw().to_string());
            }
            (None, Some(table)) => {
                let holder = match names.holder(table, At::Before(i)) {
                    Holder::Vacant => names.holder(table, At::After(i)),
                    other @ (Holder::Tracked(_) | Holder::Unmanaged) => other,
                };
                let named = match holder {
                    Holder::Tracked(uid) => names.table_at(uid, At::End).unwrap_or(table),
                    Holder::Unmanaged | Holder::Vacant => table,
                };
                tables.insert(named.clone());
            }
            // A role is neither; it is counted in its own summary line.
            (None, None) => {}
        }
    }
    (tables.len(), modules.len())
}

/// The role a change acts on, under the name the change itself carries — the
/// *old* name for a rename, resolved at its own position in the name index.
///
/// `Change::roles` answers with both ends of a rename, which is the right
/// answer for "did this plan touch that role" and the wrong one for counting:
/// collected as they come, one renamed role is two. The name the change
/// carries is the first it answers with, so only that one is taken.
fn role_of(change: &Change) -> Option<&pbps_model::RoleName> {
    change.roles().next()
}

/// "3 table(s)", "2 module(s)", or both — never a count of one naming the
/// other.
pub fn objects(tables: usize, modules: usize, roles: usize) -> String {
    let mut parts = Vec::new();
    if tables > 0 || (modules == 0 && roles == 0) {
        parts.push(format!("{tables} table(s)"));
    }
    if modules > 0 {
        parts.push(format!("{modules} module(s)"));
    }
    if roles > 0 {
        parts.push(format!("{roles} role(s)"));
    }
    parts.join(" and ")
}

/// How many distinct roles a change set touches (ADR-0005).
pub fn touched_roles(names: &PlanNames<'_>) -> usize {
    names
        .changes()
        .iter()
        .enumerate()
        .filter_map(|(i, p)| {
            let name = role_of(&p.change)?;
            let holder = match names.role_holder(name, At::Before(i)) {
                Holder::Vacant => names.role_holder(name, At::After(i)),
                other @ (Holder::Tracked(_) | Holder::Unmanaged) => other,
            };
            Some(match holder {
                Holder::Tracked(uid) => names.role_at(uid, At::End).unwrap_or(name),
                Holder::Unmanaged | Holder::Vacant => name,
            })
        })
        .collect::<std::collections::BTreeSet<_>>()
        .len()
}

pub fn summary(cs: &ChangeSet, names: &PlanNames<'_>) -> String {
    if cs.is_empty() {
        return String::new();
    }
    let (tables, modules) = touched(names);
    let mut out = format!(
        "\n  {} change(s) across {}.\n",
        cs.changes.len(),
        objects(tables, modules, touched_roles(names))
    );

    let risks = cs.risks();
    if risks.is_empty() {
        out.push_str("  No risk class applies; this plan needs no --allow.\n");
        return out;
    }
    for class in RiskClass::ALL {
        if !risks.contains(&class) {
            continue;
        }
        let n = cs
            .changes
            .iter()
            .filter(|p| p.risks.contains(&class))
            .count();
        out.push_str(&format!(
            "    {:<12} {n:>3} change(s) — {}\n",
            class.as_str(),
            class.why()
        ));
    }
    out
}

/// An empty offline comparison describes a revision, not a deployed target.
/// Keep the ordinary formatter shared with connected plans unchanged.
pub fn offline_plan(
    cs: &ChangeSet,
    names: &PlanNames<'_>,
    revision: Option<(&str, &str)>,
    description: &str,
) -> String {
    if !cs.is_empty() {
        return plan(cs, names);
    }
    let comparison = match revision {
        Some((name, sha)) => format!(
            "{} ({})",
            Escaped(name),
            Escaped(&sha.chars().take(7).collect::<String>())
        ),
        None => Escaped(description).to_string(),
    };
    format!(
        "No changes against {comparison}.\n\
         A deployed environment may be behind. Compare from its deployed commit with \
         `pbps plan --since <commit>`, or query it with `pbps plan --db <connection>` \
         / `pbps plan --env <name>`.\n"
    )
}

/// The connected-check rows as `plan --db` prints them (#3097).
///
/// A row whose status is `not_applicable` says the check does not apply to
/// this plan on this engine: most say the engine has no step for it at all, a
/// fact that is the same on every run. Those rows are counted on one line per
/// engine instead of one line each. Every other row keeps its own line,
/// whatever its status, so a check that could not run (`unavailable`,
/// `not_attempted`) is never folded with one that does not apply, and none
/// reads as passed. The rule is the status, not an engine's name.
///
/// The rows are a connected answer beside the saved plan, not part of it, so
/// `explain --plan` cannot list them; the JSON form of the same command keeps
/// every row, and the folded line says so.
pub fn connected_checks(rows: &[crate::engine::ConnectedCheck]) -> String {
    let folds = |row: &crate::engine::ConnectedCheck| row.status == "not_applicable";
    let mut out = String::new();
    // The rows arrive in contract order (`CONNECTED_CHECK_ORDER`), which is
    // also the order they are printed in: an engine's count stands where its
    // first folded row stood, so a row changing status moves no other line.
    let mut counted: Vec<&str> = Vec::new();
    for row in rows {
        if !folds(row) {
            out.push_str(&format!("{}: {}\n", row.name, row.message));
            continue;
        }
        if counted.contains(&row.engine) {
            continue;
        }
        counted.push(row.engine);
        let count = rows
            .iter()
            .filter(|other| folds(other) && other.engine == row.engine)
            .count();
        let checks = if count == 1 {
            "check does"
        } else {
            "checks do"
        };
        out.push_str(&format!(
            "{count} connected {checks} not apply to this plan on {} \
             (`--format json` lists each)\n",
            row.engine
        ));
    }
    out
}

pub fn plan(cs: &ChangeSet, names: &PlanNames<'_>) -> String {
    listed(cs, names, &|_| None)
}

/// [`plan`] for a plan made for `dialect`, which says which changes a table
/// rebuild performs.
pub fn plan_for(
    cs: &ChangeSet,
    names: &PlanNames<'_>,
    dialect: &(impl pbps_dialect::Dialect + ?Sized),
) -> String {
    listed(cs, names, &performed(cs, dialect))
}

/// What the line of a change a table rebuild performs says beside it, by its
/// position. Such a change writes nothing of its own, which a reader of the
/// list could not tell from a statement; and a retype's says what the copy does
/// to the stored values, which no statement of the plan converts.
fn performed<'a>(
    cs: &'a ChangeSet,
    dialect: &(impl pbps_dialect::Dialect + ?Sized),
) -> impl Fn(usize) -> Option<Cow<'static, str>> + 'a {
    // A plan with no rebuild has nothing to say beside a line, so none of the
    // two lists as long as the plan is built.
    let rebuilds = cs
        .changes
        .iter()
        .any(|p| matches!(p.change, Change::Table(TableChange::RebuildTable { .. })));
    let heads = if rebuilds {
        dialect.rebuild_heads(&cs.changes)
    } else {
        Vec::new()
    };
    let notes: Vec<Option<Cow<'static, str>>> = heads
        .into_iter()
        .zip(&cs.changes)
        .map(|(head, p)| {
            let head = &cs.changes.get(head?)?.change;
            // What the copy does with a column only the rebuild can add, as the
            // emitter decides it (DEC-3544.6, DEC-3544.8): what the plan does to
            // the rows that exist, and nothing of the rows written later, which
            // is the engine's ordinary behaviour. A new rowid has none to say:
            // the head's line says the rows have no value for it.
            if let Change::Table(TableChange::RebuildTable { after, .. }) = head
                && let Some(how) =
                    dialect.rebuild_writes_added_column(&p.change, Some(after.as_ref()))
            {
                match how {
                    AddedByRebuild::Null => {
                        return Some(
                            "  (done by the rebuild above; the rows that exist hold NULL in it)"
                                .into(),
                        );
                    }
                    AddedByRebuild::Default => {
                        return Some(
                            "  (done by the rebuild above; the rows that exist take the default)"
                                .into(),
                        );
                    }
                    AddedByRebuild::Nothing => {
                        return Some(
                            "  (done by the rebuild above; nothing gives the rows that exist a \
                             value, and the copy fails on a table that has a row)"
                                .into(),
                        );
                    }
                    AddedByRebuild::Key => {}
                }
            }
            let Change::Column(ColumnChange::AlterColumnType {
                column, from, to, ..
            }) = &p.change
            else {
                return Some("  (done by the rebuild above)".into());
            };
            // A column that becomes the rowid moves every row's, whatever its
            // own type does.
            let rowid = if let Change::Table(TableChange::RebuildTable { rowid, .. }) = head {
                rowid
            } else {
                return None;
            };
            let taken = rowid.taken.as_ref() == Some(&column.name);
            let converted = || {
                let conversion = rowid.conversion(&column.name);
                format!("  (done by the rebuild above; {conversion})").into()
            };
            Some(match dialect.type_change_risk(from, to) {
                pbps_dialect::TypeChangeRisk::Safe if taken => converted(),
                pbps_dialect::TypeChangeRisk::Safe if from.base == to.base => {
                    "  (done by the rebuild above; no stored value changes: SQLite enforces no \
                     length)"
                        .into()
                }
                pbps_dialect::TypeChangeRisk::Safe => "  (done by the rebuild above)".into(),
                pbps_dialect::TypeChangeRisk::Narrowing
                | pbps_dialect::TypeChangeRisk::Incompatible => converted(),
            })
        })
        .collect();
    move |at| notes.get(at).cloned().flatten()
}

fn listed(
    cs: &ChangeSet,
    names: &PlanNames<'_>,
    part: &dyn Fn(usize) -> Option<Cow<'static, str>>,
) -> String {
    if cs.is_empty() {
        return "No changes.\n".to_owned();
    }

    let mut out = summary(cs, names);
    out.push_str(&changes_with_remedy(cs, None, part));
    // The advice names the *gated* classes only. A labelled-but-ungated one
    // (`grant-widen`, ADR-0005) is on every line it applies to above, and in
    // the summary; putting it in the `--allow` would advise a flag the gate
    // never asks for.
    let risks = cs.gated_risks();
    if !risks.is_empty() {
        out.push_str(&format!(
            "\n  This plan contains risky changes and needs approval to apply: --allow {}\n",
            risks
                .iter()
                .map(|r| r.as_str())
                .collect::<Vec<_>>()
                .join(",")
        ));
        if risks.contains(&RiskClass::Destructive) {
            out.push_str(&format!(
                "  Some of them are destructive: {}.\n",
                RiskClass::Destructive.why()
            ));
        }
    }
    if cs.risks().contains(&RiskClass::GrantWiden) {
        out.push_str(
            "\n  This plan widens access (grant-widen). No flag gates it; the merge request is \
             where the grants are reviewed.\n",
        );
    }
    out
}

/// The change list alone, grouped by table.
///
/// Separate from [`plan`] because the `--allow` advice below it belongs to a
/// plan and to nothing else: a drift report describes what already happened, and
/// telling the reader which flag would approve it invites them to approve their
/// way past a schema someone changed by hand.
///
/// Every name, description and finding in it is text out of the plan, shown
/// escaped (DEC-2032.1, #2035): this is what a reviewer approves from, and a
/// hand-made plan could otherwise put a line of its own in it. The line breaks
/// here are the literals; none comes from a value.
pub fn changes(cs: &ChangeSet) -> String {
    changes_with_remedy(cs, None, &|_| None)
}

/// [`changes`] of a plan made for `dialect`, which says which changes a table
/// rebuild performs, as [`plan_for`] does.
pub fn changes_for(cs: &ChangeSet, dialect: &(impl pbps_dialect::Dialect + ?Sized)) -> String {
    changes_with_remedy(cs, None, &performed(cs, dialect))
}

pub fn required_rows(guard: &pbps_model::DropGuard) -> Vec<String> {
    guard.requirements.values().map(|r| format!(
        "{} requires `{}` immediately before removal; the scan holds an exclusive write lock through the drop, so writers wait",
        guard.table.shown(), Escaped(&r.predicate))).collect()
}

fn changes_with_remedy(
    cs: &ChangeSet,
    remedy: Option<&str>,
    part: &dyn Fn(usize) -> Option<Cow<'static, str>>,
) -> String {
    let mut out = String::new();
    let mut current = None;
    // Only a plan that rebuilds a table has parts to find.
    let rebuilds = cs
        .changes
        .iter()
        .any(|p| matches!(p.change, Change::Table(TableChange::RebuildTable { .. })));
    for (at, p) in cs.changes.iter().enumerate() {
        let table = p.change.subject();
        if current.as_deref() != Some(table.as_str()) {
            out.push_str(&format!("\n  {}\n", Escaped(&table)));
            if let Some(remedy) = remedy {
                out.push_str(&format!("    {remedy}\n"));
            }
            current = Some(table);
        }
        let risks = if p.risks.is_empty() {
            String::new()
        } else {
            format!(
                "  [{}]",
                p.risks
                    .iter()
                    .map(|r| r.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        };
        // Why the loose rule drops an own index, on its step's line
        // (DEC-1671.3).
        let loose: String = p.remarks.iter().filter_map(loose_clause).collect();
        let performed = part(at).filter(|_| rebuilds).unwrap_or_default();
        out.push_str(&format!(
            "    {}{performed}{loose}{}\n",
            describe_planned(p),
            risks
        ));
        for line in p
            .remarks
            .iter()
            .filter_map(unrehearsed_line)
            .chain(p.remarks.iter().filter_map(|r| put_back_line(r, p)))
        {
            out.push_str(&format!("      {line}\n"));
        }
        if let Some(guard) = &p.drop_guard {
            for line in required_rows(guard) {
                out.push_str(&format!("      {line}\n"));
            }
        }
        // A step a planning rule added says which, and for what (#1776,
        // DEC-1958.3). A plan read back from its file has none to say.
        if let Some(o) = &p.provenance {
            out.push_str(&format!(
                "      added by {}: {} for {} — {}\n",
                o.rule,
                o.role.as_str(),
                Escaped(&o.source),
                o.reason
            ));
        }
        // The analyzers' findings, under the change they are about, at the
        // severity the project chose (ADR-0008).
        for f in &p.findings {
            let finding = crate::policy_finding(f);
            out.push_str(&format!(
                "      {}: {} — {}\n",
                finding.severity_word(),
                Escaped(&finding.id),
                finding.message
            ));
        }
    }
    out
}

/// What the plan says after a step that drops, or adds again, an index one of a
/// parent's may take.
fn loose_clause(remark: &Remark) -> Option<String> {
    let Remark::Loose {
        by,
        exclusions,
        new,
        again,
        resolver_could_keep,
    } = remark
    else {
        return None;
    };
    Some(format!(
        ", {lead} the parent's {new}{kind} {by} may take it{hint}",
        lead = if *again { "built again:" } else { "since" },
        new = if *new { "new " } else { "" },
        kind = if *exclusions {
            "exclusion constraint"
        } else {
            "index"
        },
        by = by
            .iter()
            .map(|name| name.shown().to_string())
            .collect::<Vec<_>>()
            .join(" or "),
        hint = if *resolver_could_keep {
            " (a resolver can keep it)"
        } else {
            ""
        },
    ))
}

/// The line under a check put back around a routine the plan rebuilds
/// (#2563 slice 3). Validated in the plan's transaction, the check holds its
/// lock for the whole scan, and only the person who knows the table can say
/// whether that is acceptable, so the line names the one way to avoid it
/// (DEC-2563.11). Skipped, it shows the reason given (DEC-2563.13).
fn put_back_line(remark: &Remark, p: &pbps_model::PlannedChange) -> Option<String> {
    let Remark::PutBack { roots } = remark else {
        return None;
    };
    let change = &p.change;
    let named = |roots: &mut dyn Iterator<Item = &pbps_model::ModuleId>| {
        roots
            .map(|root| format!("`{}`", root.shown()))
            .collect::<Vec<_>>()
            .join(" and ")
    };
    let missing: Vec<_> = roots
        .iter()
        .filter(|(_, skip)| skip.is_none())
        .map(|(root, _)| root)
        .collect();
    // What the step does is its strategy's to say; the routines only explain
    // it. A check no rebuilt routine answers for (one over a rebuilt view) is
    // validated, with no routine to offer the skip on (#3383 review).
    if p.strategy.revalidate == pbps_model::Revalidate::Skip {
        let reasons = roots
            .iter()
            .filter_map(|(root, skip)| {
                skip.as_ref()
                    .map(|reason| format!("on `{}`: {}", root.shown(), Escaped(reason)))
            })
            .collect::<Vec<_>>()
            .join("; ");
        return Some(format!(
            "left NOT VALID, as `revalidate: skip` asks {reasons}. New rows are checked; the \
             rows already there are not"
        ));
    }
    // A domain's check is validated against every column of the domain, and
    // the cost estimate holds no row for that scan (#3383 review).
    let scan = if matches!(change, Change::TypeValue(_)) {
        "which scans every column of the domain and holds its locks until the commit; \
         that scan is not in the cost estimate"
    } else {
        "which holds its lock for the whole scan (see the cost estimate)"
    };
    if missing.is_empty() {
        return Some(format!(
            "put back and validated against the rows already there inside this transaction, \
             {scan}"
        ));
    }
    // Name only the routines still without the answer: the check is left
    // unvalidated when every one it calls has it (#3383 review).
    Some(format!(
        "put back around {} and validated against the rows already there inside this \
         transaction, {scan}. `revalidate: skip` on {} would add it NOT VALID instead and leave \
         `VALIDATE` to you",
        named(&mut roots.iter().map(|(root, _)| root)),
        named(&mut missing.into_iter())
    ))
}

/// The line under a step whose resolver rehearsal gave no answer.
fn unrehearsed_line(remark: &Remark) -> Option<String> {
    let Remark::NotRehearsed { partitions, why } = remark else {
        return None;
    };
    let names: Vec<_> = partitions.iter().map(|t| t.shown().to_string()).collect();
    let on = if names.is_empty() {
        String::new()
    } else {
        format!(" on {}", names.join(", "))
    };
    Some(format!("not rehearsed{on}: {}", why.why()))
}

/// What a parent's new index or exclusion keeps standing of its partitions' own
/// (DEC-1671.3).
fn kept_under(rehearsal: Option<&AdditionRehearsal>, kind: &str) -> String {
    let mut out = String::new();
    for of in rehearsal.iter().flat_map(|r| &r.partitions) {
        for (names, as_what) in [
            (&of.adopted, "as the copy"),
            (&of.beside, "beside the copy"),
        ] {
            for name in names {
                out.push_str(&format!(
                    ", {verb} {table}'s {kind} {name} {as_what}",
                    verb = if as_what == "as the copy" {
                        "keeping"
                    } else {
                        "leaving"
                    },
                    table = of.table.shown(),
                    name = name.shown(),
                ));
            }
        }
    }
    out
}

/// A step a planning rule added, for `plan --format json` (DEC-1958.3).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, schemars::JsonSchema)]
pub struct StepOrigin {
    /// The step's position in the plan, from 0.
    pub step: usize,
    /// The rule that added it.
    pub rule: String,
    /// `split part`, `teardown` or `restoration`.
    pub role: String,
    /// The subject of the logical change it serves.
    pub source: String,
    pub reason: String,
}

/// The origin of each step a planning rule added, in plan order.
pub fn origins(cs: &ChangeSet) -> Vec<StepOrigin> {
    cs.changes
        .iter()
        .enumerate()
        .filter_map(|(step, p)| {
            let o = p.provenance.as_ref()?;
            Some(StepOrigin {
                step,
                rule: o.rule.to_owned(),
                role: o.role.as_str().to_owned(),
                source: o.source.clone(),
                reason: o.reason.clone(),
            })
        })
        .collect()
}

/// Shared by human drift subjects and the existing JSON finding remedies.
pub const DRIFT_REMEDY: &str = "Three ways out (SPEC 8.3): accept the change with `pbps pull` \
    and merge by hand; restore the database to the declarations, then run a fresh \
    `pbps plan --db` and `pbps apply --plan`; or rebaseline with \
    `pbps baseline --reason …`.";

/// A drift report as prose.
///
/// The changes are phrased as "what the database has grown", because that is
/// what happened. Turning them round into "the plan would drop it" would smuggle
/// a remedy into a report whose job is to describe — and the remedy is a
/// judgement call with three legitimate answers (SPEC §8.3).
pub fn drift(r: &DriftReport) -> String {
    let mut out = format!(
        "Environment: {}\nBaseline:    entry #{} recorded {}\n",
        r.environment, r.baseline.entry_id, r.baseline.applied_at
    );

    if !r.unmanaged.is_empty() {
        out.push_str(&format!(
            "Unmanaged:   {} table(s) left alone: {}\n",
            r.unmanaged.len(),
            join(r.unmanaged.iter().map(TableName::shown))
        ));
    }

    if !r.has_drift() {
        out.push_str("\nNo drift: the database matches its recorded state.\n");
        return out;
    }

    out.push_str("\nDRIFT: the database no longer matches its recorded state.\n");
    if !r.unexpressible.is_empty() {
        // First, because these are the ones no workflow can resolve: `pull`
        // cannot express them either, so the reader has to act by hand.
        out.push_str(&format!(
            "\n  {} difference(s) that cannot even be expressed as changes:\n",
            r.unexpressible.len()
        ));
        for e in &r.unexpressible {
            out.push_str(&format!("    {e}\n"));
            out.push_str(&format!("      {DRIFT_REMEDY}\n"));
        }
    }
    if !r.changes.is_empty() {
        out.push_str("\n  Differences found (recorded state -> database as it is now):\n");
        // The plan's own vocabulary, indented, minus its `--allow` advice: a
        // reader who has read one plan can read this without learning a second
        // vocabulary, but nothing here is waiting to be approved.
        for line in changes_with_remedy(&r.changes, Some(DRIFT_REMEDY), &|_| None).lines() {
            if line.trim().is_empty() {
                out.push('\n');
            } else {
                out.push_str(&format!("  {line}\n"));
            }
        }
    } else {
        // The checksums differ but the differ produced nothing: something the
        // model does not carry has changed. Saying so is far better than an
        // empty list that reads like "nothing, really".
        out.push_str(
            "\n  The state fingerprints differ, but no difference could be expressed as a\n  \
             change. Something outside what pbps models has moved; compare the recorded\n  \
             state_json by hand.\n",
        );
    }
    if r.changes.is_empty() && r.unexpressible.is_empty() {
        out.push_str(&format!("\n  {DRIFT_REMEDY}\n"));
    }
    out
}

/// What a dev-database rehearsal found (SPEC §9.3).
pub fn rehearsal(r: &crate::rehearsal::Findings) -> String {
    let mut out = format!(
        "\nDev rehearsal: built the baseline in {} statement(s), applied {} more.\n",
        r.built, r.applied
    );
    out.push_str("  Separation from production is operator-vouched.\n");
    if r.externals_staged {
        out.push_str(
            "  Externals were staged before the baseline and not compared with any target.\n",
        );
    }
    if !r.structural.is_empty() {
        out.push_str(
            "\n  The plan does NOT converge: after applying it, the database still differs \
             from the declarations.\n",
        );
        for d in &r.structural {
            out.push_str(&format!("    {d}\n"));
        }
    }
    if !r.spelling.is_empty() {
        // The one thing no offline normalization can produce: what the engine
        // actually stored. Rewriting the declaration in that form is what makes
        // the difference stop being reported after every apply.
        out.push_str(
            "\n  These differ only in how the engine spells them. Each costs one rebuilt \
             constraint per apply until the declaration is written in the stored form:\n",
        );
        for d in &r.spelling {
            out.push_str(&format!("    {d}\n"));
        }
    }
    if r.structural.is_empty() && r.spelling.is_empty() {
        out.push_str("  The declarations compile and the plan converges on them.\n");
    }
    // A container runs Developer edition — the Enterprise feature set — while
    // production may be Standard. Saying so keeps a green rehearsal from
    // reading as a promise it cannot make (ADR-0003 decision 3).
    out.push_str(
        "  This is still a preview: it proves syntax and convergence, not edition \
         capabilities, and only `pbps plan --db` produces an applyable plan.\n",
    );
    out
}

/// A comment's text for a plan line: the first 60 characters, escaped, since a description
/// is free text of any length and may hold line breaks.
fn comment_preview(text: &pbps_model::Text) -> String {
    const SHOWN: usize = 60;
    let whole = text.raw();
    let head: String = whole.chars().take(SHOWN).collect();
    let cut = if whole.chars().nth(SHOWN).is_some() {
        "…"
    } else {
        ""
    };
    format!("\"{}{cut}\"", Escaped(&head))
}

/// The server files a dictionary reads, as a note for its plan line, or nothing.
fn server_files_note(definition: &pbps_model::SearchObject) -> String {
    let files = definition.server_files();
    if files.is_empty() {
        return String::new();
    }
    format!(
        " (reads server file {}, which pbps does not manage)",
        files
            .iter()
            .map(|(option, file)| format!("`{}` for {}", Escaped(file), Escaped(option)))
            .collect::<Vec<_>>()
            .join(", ")
    )
}

/// What a comment change is on, under the table or type the line is listed for.
fn comment_subject(target: &pbps_model::CommentTarget) -> String {
    use pbps_model::{CommentTarget, CommentedConstraint};
    let named =
        |kind: &str, name: &pbps_model::ObjectLocalName| format!("{kind} {} comment", name.shown());
    match target {
        CommentTarget::Table { .. } => "comment".to_owned(),
        CommentTarget::Column { column, .. } => format!("{} comment", column.name.shown()),
        CommentTarget::Index { name, .. } => named("index", name),
        CommentTarget::Constraint { constraint, .. } => match constraint {
            CommentedConstraint::PrimaryKey { .. } => "primary key comment".to_owned(),
            CommentedConstraint::Unique { name } => named("unique constraint", name),
            CommentedConstraint::ForeignKey { name } => named("foreign key", name),
            CommentedConstraint::Check { name } => named("check", name),
            CommentedConstraint::Exclusion { name } => named("exclusion constraint", name),
        },
        CommentTarget::Type { .. } => "comment".to_owned(),
        CommentTarget::DomainConstraint { name, .. } => named("check", name),
    }
}

/// What an in-place change of a text search object touches: the token types a configuration
/// adds, changes or gives up, or the options a dictionary writes or removes.
fn changed_parts(before: &pbps_model::SearchObject, after: &pbps_model::SearchObject) -> String {
    use pbps_model::SearchObject::{Config, Dictionary};
    fn differing<'a, V: PartialEq>(
        was: &'a std::collections::BTreeMap<String, V>,
        now: &'a std::collections::BTreeMap<String, V>,
    ) -> std::collections::BTreeSet<&'a String> {
        was.keys()
            .chain(now.keys())
            .filter(|key| was.get(*key) != now.get(*key))
            .collect()
    }
    let (word, parts) = match (before, after) {
        (Config { mappings: was, .. }, Config { mappings: now, .. }) => {
            ("mappings", differing(was, now))
        }
        (Dictionary { options: was, .. }, Dictionary { options: now, .. }) => {
            ("options", differing(was, now))
        }
        _ => ("object", Default::default()),
    };
    let parts: Vec<_> = parts
        .into_iter()
        .map(|part| Escaped(part).to_string())
        .collect();
    format!("{word}: {}", parts.join(", "))
}

/// A bare change as a validated step, for the tests of its wording. Outside
/// them every caller describes a planned step, whose strategy decides what a
/// put-back check reads (#3397), so this cannot be called by mistake there.
#[cfg(test)]
pub fn describe(c: &Change) -> String {
    describe_step(c, pbps_model::Revalidate::Rows)
}

/// A step as the plan lists it: a domain check put back under
/// `revalidate: skip` is added `NOT VALID` and validates no row (#3383
/// review), so its line must not say it does.
pub fn describe_planned(p: &pbps_model::PlannedChange) -> String {
    describe_step(&p.change, p.strategy.revalidate)
}

fn describe_step(c: &Change, revalidate: pbps_model::Revalidate) -> String {
    match c {
        Change::Partition(PartitionChange::RebuildPartitionedTable(_))
        | Change::Index(IndexChange::BuildPartitionedIndex(_))
        | Change::Partition(PartitionChange::CopyTableRows(_))
        | Change::Partition(PartitionChange::AnalyzeTableTree(_)) => {
            let (operation, _) = c.pending_rebuild().expect("rebuild variant");
            format!(
                "pending blocking rewrite: {operation} for {} (unavailable)",
                Escaped(&c.subject())
            )
        }
        Change::TypeValue(TypeValueChange::AddEnumValue {
            name,
            value,
            placement,
            ..
        }) => {
            let position = match placement {
                Some(pbps_model::EnumPlacement::Before(label)) => {
                    format!(" before {}", Escaped(label))
                }
                Some(pbps_model::EnumPlacement::After(label)) => {
                    format!(" after {}", Escaped(label))
                }
                None => String::new(),
            };
            format!(
                "+ add enum value {} to {}{position}",
                Escaped(value),
                name.shown()
            )
        }
        Change::TypeValue(TypeValueChange::AlterDomain {
            name,
            from,
            to,
            half,
            ..
        }) => {
            let mut parts = Vec::new();
            if let Some(delta) = pbps_model::DomainDelta::of(from, to) {
                match half {
                    pbps_model::DomainHalf::Loosen => {
                        parts.extend(
                            delta
                                .drop_checks
                                .iter()
                                .map(|check| format!("drop check {}", check.shown())),
                        );
                        if delta.drop_not_null {
                            parts.push("drop NOT NULL".to_owned());
                        }
                        match delta.default {
                            Some(Some(_)) => parts.push("set the default".to_owned()),
                            Some(None) => parts.push("drop the default".to_owned()),
                            None => {}
                        }
                    }
                    pbps_model::DomainHalf::Tighten => {
                        if delta.set_not_null {
                            parts.push("set NOT NULL".to_owned());
                        }
                        let validation = match revalidate {
                            pbps_model::Revalidate::Rows | pbps_model::Revalidate::Rebuilt => {
                                "validated over every existing row"
                            }
                            pbps_model::Revalidate::Skip => {
                                "NOT VALID: the existing rows are not checked"
                            }
                        };
                        parts.extend(delta.add_checks.iter().map(|(check, _)| {
                            format!("add check {}, {validation}", check.shown())
                        }));
                    }
                }
            }
            format!(
                "~ {} domain {}: {}",
                match half {
                    pbps_model::DomainHalf::Loosen => "loosen",
                    pbps_model::DomainHalf::Tighten => "tighten",
                },
                name.shown(),
                parts.join(", ")
            )
        }
        Change::TypeValue(TypeValueChange::RenameEnumValue { name, from, to, .. }) => format!(
            "~ rename enum value {} -> {} in {}",
            Escaped(from),
            Escaped(to),
            name.shown()
        ),
        Change::TypeValue(TypeValueChange::EnumRebuild {
            name, tmp, step, ..
        }) => match step {
            pbps_model::EnumRebuildStep::Create {
                definition,
                removed,
                why,
                ..
            } => {
                let labels = match definition.as_ref() {
                    pbps_model::ManagedType::Enum { values } => format!(
                        " with labels {}",
                        values
                            .iter()
                            .map(|v| Escaped(v).to_string())
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                    pbps_model::ManagedType::Domain { .. } => String::new(),
                };
                let why = why
                    .as_ref()
                    .map(|why| format!(" ({})", Escaped(why)))
                    .unwrap_or_default();
                let removed = if removed.is_empty() {
                    String::new()
                } else {
                    format!(
                        "; removes {}",
                        removed
                            .iter()
                            .map(|v| Escaped(v).to_string())
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                };
                format!(
                    "~ rebuild {} {} as {}{labels}{removed}{why}",
                    definition.kind(),
                    name.shown(),
                    tmp.shown()
                )
            }
            pbps_model::EnumRebuildStep::Retype { column, .. } => format!(
                "~ move {} to the rebuilt {} (rewrites {}: ACCESS EXCLUSIVE lock and a full table rewrite)",
                column.shown(),
                name.shown(),
                column.table.shown()
            ),
            pbps_model::EnumRebuildStep::Swap { comment, .. } => format!(
                "~ drop the old {0} and rename {1} to {0}{2}",
                name.shown(),
                tmp.shown(),
                if comment.is_some() {
                    ", keeping its comment"
                } else {
                    ""
                }
            ),
        },
        Change::Type(TypeChange::CreateType {
            name, definition, ..
        }) => format!("+ create {} {}", definition.kind(), name.shown()),
        Change::Type(TypeChange::DropType {
            name, definition, ..
        }) => format!("- drop {} {}", definition.kind(), name.shown()),
        Change::Type(TypeChange::RenameType { from, to, .. }) => {
            format!("~ rename type {} -> {}", from.shown(), to.shown())
        }
        // The files a dictionary reads are the server's, not the project's: the create is
        // what opens them, so the plan names each before it is applied (DEC-2728.2).
        Change::Search(SearchChange::CreateSearch {
            name,
            definition,
            unresolved,
            ..
        }) => {
            let mut note = server_files_note(definition);
            // An offline plan could not look for these; the plan against the database does.
            if !unresolved.is_empty() {
                note.push_str(&format!(
                    " (uses dictionary {}, which this plan could not check; it is resolved when \
                     planned against the database)",
                    unresolved
                        .iter()
                        .map(|used| used.name.shown().to_string())
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
            }
            format!("+ create {}{note}", name.shown())
        }
        Change::Search(SearchChange::AlterSearchMapping {
            name,
            before,
            after,
            opaque,
            ..
        })
        | Change::Search(SearchChange::AlterSearchDictionary {
            name,
            before,
            after,
            opaque,
            ..
        }) => {
            // What may be stale behind a node the catalog cannot see into (DEC-2728.4).
            let behind = match opaque.is_empty() {
                true => String::new(),
                false => format!(
                    " (stored results the catalog cannot vouch for, because it cannot see into \
                     what they call: {})",
                    Escaped(&opaque.join("; "))
                ),
            };
            format!(
                "~ alter {} ({}){}{behind}",
                name.shown(),
                changed_parts(before, after),
                server_files_note(after)
            )
        }
        // The engine keeps the object's oid, so every parsed dependent follows. What names it
        // by text does not, and the catalog cannot see that text, so the line says so
        // instead of guessing (DEC-2728.5).
        Change::Search(SearchChange::RenameSearch { from, to, .. }) => {
            let word = match from.kind {
                pbps_model::SearchKind::Config => "config",
                pbps_model::SearchKind::Dictionary => "dictionary",
            };
            format!(
                "~ rename {word} {} -> {} (text that names {} is not followed: a function \
                 body, a `default_text_search_config` setting, an application)",
                from.name.shown(),
                to.name.shown(),
                from.name.shown()
            )
        }
        Change::Search(SearchChange::DropSearch { name, .. }) => format!("- drop {}", name.shown()),
        // A partition has no columns of its own to count; what it is, is its
        // parent and the rows it takes (#1170).
        Change::Table(TableChange::CreateTable {
            name,
            table,
            beside_default,
            moves_at_most,
            ..
        }) => match &table.partition_of {
            Some(of) => match &of.bound {
                pbps_model::PartitionBound::Default => {
                    format!(
                        "+ create table {name}, the default partition of {}",
                        of.parent.shown(),
                        name = name.shown()
                    )
                }
                bound @ (pbps_model::PartitionBound::Range { .. }
                | pbps_model::PartitionBound::List { .. }
                | pbps_model::PartitionBound::Hash { .. }) => {
                    let list = |data: &[pbps_model::BoundDatum]| {
                        data.iter()
                            .map(|d| match d {
                                pbps_model::BoundDatum::Value(v) => format!("{v:?}"),
                                end @ (pbps_model::BoundDatum::MinValue
                                | pbps_model::BoundDatum::MaxValue) => end.to_string(),
                            })
                            .collect::<Vec<_>>()
                            .join(", ")
                    };
                    let rows = match bound {
                        pbps_model::PartitionBound::Range { from, to } => {
                            format!("from ({}) to ({})", list(from), list(to))
                        }
                        // LIST and HASH (#1632).
                        pbps_model::PartitionBound::List { values } => format!(
                            "in ({})",
                            values
                                .iter()
                                .map(|v| match v {
                                    pbps_model::ListDatum::Value(v) => format!("{v:?}"),
                                    pbps_model::ListDatum::Null => "NULL".to_owned(),
                                })
                                .collect::<Vec<_>>()
                                .join(", ")
                        ),
                        pbps_model::PartitionBound::Hash { modulus, remainder } => {
                            format!("with remainder {remainder} of modulus {modulus}")
                        }
                        pbps_model::PartitionBound::Default => String::new(),
                    };
                    let made = format!(
                        "+ create table {name}, a partition of {} for rows {rows}",
                        of.parent.shown(),
                        name = name.shown()
                    );
                    // The rows it takes from the DEFAULT are the change's to
                    // say, since they leave that partition (#1547), and so
                    // is how many a human allowed it to take (#1788).
                    match (beside_default, moves_at_most) {
                        (Some(default), Some(most)) => format!(
                            "{made}, moving those rows out of the default partition {default}, \
                             at most {most} as allowed",
                            default = default.shown()
                        ),
                        (Some(default), None) => format!(
                            "{made}, moving those rows out of the default partition {default}, \
                             none allowed: the apply refuses any it holds",
                            default = default.shown()
                        ),
                        (None, _) => made,
                    }
                }
            },
            None => format!(
                "+ create table {name} ({} columns)",
                table.columns.len(),
                name = name.shown()
            ),
        },
        Change::Table(TableChange::DropTable {
            name,
            detach_from: None,
            ..
        }) => format!("- drop table {name}", name = name.shown()),
        Change::Partition(PartitionChange::DetachPartition {
            table,
            parent,
            names,
            ..
        }) => format!(
            "~ detach table {table} from {parent}, keeping its rows, with {} name(s) of its own",
            names
                .iter()
                .filter(|n| n.name.as_ref() != Some(&n.parent))
                .count(),
            table = table.shown(),
            parent = parent.shown()
        ),
        Change::Partition(PartitionChange::AttachPartition {
            table,
            parent,
            bound,
            rehearsal,
            ..
        }) => {
            let partition = if *bound == pbps_model::PartitionBound::Default {
                "its default partition"
            } else {
                "a partition"
            };
            let mut line = format!(
                "~ attach table {table} to {parent} as {partition}, keeping its rows",
                table = table.shown(),
                parent = parent.shown()
            );
            // What stands that a plan without a resolver would drop and have
            // built again (DEC-1671.2).
            for (own, by) in rehearsal.iter().flat_map(|r| &r.kept) {
                line.push_str(&format!(
                    ", and its index {own} as the copy of {by}",
                    own = own.shown(),
                    by = by.shown()
                ));
            }
            line
        }
        // Said, because the detach is a statement of its own and locks the
        // parent (#1171).
        Change::Table(TableChange::DropTable {
            name,
            detach_from: Some(parent),
            ..
        }) => format!(
            "- drop table {name}, a partition of {parent}, detached from it first",
            name = name.shown(),
            parent = parent.shown()
        ),
        Change::Table(TableChange::RenameTable { from, to, .. }) => format!(
            "~ rename table {from} -> {to}",
            from = from.shown(),
            to = to.shown()
        ),
        Change::Table(TableChange::EditStoredTypes { name, columns, .. }) => {
            let retyped = columns
                .iter()
                .map(|c| {
                    format!(
                        "{} {} -> {}",
                        c.column.shown(),
                        c.from.shown(),
                        c.to.shown()
                    )
                })
                .collect::<Vec<_>>()
                .join(", ");
            format!(
                "~ edit the stored types of {name}: {retyped} (no row is rewritten)",
                name = name.shown()
            )
        }
        Change::Table(TableChange::RebuildTable {
            name,
            statistics,
            max_rows,
            rowid,
            restated,
            ..
        }) => {
            let mut line = format!(
                "~ rebuild table {name} (every row is copied, at most {max_rows} rows are \
                 allowed{again})",
                name = name.shown(),
                again = if *statistics {
                    ", and ANALYZE reads the table again for its statistics"
                } else {
                    ""
                }
            );
            if let Some(column) = &rowid.taken {
                line.push_str(&format!(
                    "; {} becomes the rowid, so each row's rowid is replaced by its value, and \
                     the rebuild {}",
                    column.shown(),
                    pbps_model::RowidColumns::REFUSED
                ));
            }
            if let Some(column) = &rowid.given_up {
                line.push_str(&format!(
                    "; {} stops being the rowid, so it no longer numbers a new row",
                    column.shown()
                ));
            }
            // Listed as it stands in the plan, and said once what the engine's
            // test of the schema does not see (DEC-2950.44).
            if !restated.is_empty() {
                let objects: Vec<String> = restated
                    .iter()
                    .map(|object| format!("trigger `{}`", Escaped(&object.name)))
                    .collect();
                line.push_str(&format!(
                    "; written again from their stored text: {}; SQLite checks every view and \
                     trigger of the schema before the commit, and does not see a column named \
                     only in an UPDATE's SET or in UPDATE OF, or an unknown function",
                    objects.join(", ")
                ));
            }
            line
        }
        Change::Column(ColumnChange::AddColumn { name, column, .. }) => {
            format!(
                "+ add column {name} {}",
                column.ty.shown(),
                name = name.shown(),
            )
        }
        Change::Column(ColumnChange::DropColumn { column, .. }) => {
            format!("- drop column {}", column.name.shown())
        }
        Change::Column(ColumnChange::RenameColumn { from, to, .. }) => format!(
            "~ rename column {from} -> {to}",
            from = from.shown(),
            to = to.shown(),
        ),
        // The whole expression, never elided: a reviewer approving a plan is
        // approving what the data becomes, and it is the one text in the
        // plan that nobody but its author has read (DEC-2331.1).
        Change::Column(ColumnChange::AlterColumnType {
            column,
            from,
            to,
            using,
            ..
        }) => {
            format!(
                "~ {} type {from} -> {to}{}",
                column.name.shown(),
                using
                    .as_ref()
                    .map(|expression| format!(" USING {}", Escaped(expression)))
                    .unwrap_or_default(),
                from = from.shown(),
                to = to.shown(),
            )
        }
        Change::Column(ColumnChange::AlterColumnNullability {
            column,
            to_nullable,
            ..
        }) => format!(
            "~ {} becomes {}",
            column.name.shown(),
            if *to_nullable { "nullable" } else { "NOT NULL" }
        ),
        Change::Column(ColumnChange::AlterColumnDefault { column, to, .. }) => match to {
            Some(v) => format!(
                "~ {} default -> {v}",
                column.name.shown(),
                v = pbps_model::escape::Escaped(v),
            ),
            None => format!("~ {} default removed", column.name.shown()),
        },
        Change::Column(ColumnChange::AlterColumnExpression { column, to, .. }) => {
            format!(
                "~ {} generated as {to}",
                column.name.shown(),
                to = pbps_model::escape::Escaped(&to.to_string()),
            )
        }
        Change::Column(ColumnChange::AlterColumnNumbering {
            column, from, to, ..
        }) => format!(
            "~ {} numbered by {} -> {}",
            column.name.shown(),
            numbering_source(from),
            numbering_source(to)
        ),
        Change::Column(ColumnChange::AddComputedColumn { name, computed, .. }) => format!(
            "+ add computed column {name} as ({}){}{}",
            Escaped(&computed.expression),
            if computed.persisted { " persisted" } else { "" },
            if computed.not_null { " not null" } else { "" },
            name = name.shown(),
        ),
        Change::Column(ColumnChange::DropComputedColumn { name, .. }) => {
            format!("- drop computed column {name}", name = name.shown(),)
        }
        Change::TableProperty(TablePropertyChange::SetComment { target, text }) => {
            let what = comment_subject(target);
            match text {
                Some(t) => format!("~ {what} -> {}", comment_preview(t)),
                None => format!("- {what} removed"),
            }
        }
        Change::Column(ColumnChange::SetColumnDeprecated { column, reason, .. }) => match reason {
            Some(r) => format!("~ {} marked deprecated: {}", column.name.shown(), r.shown()),
            None => format!("~ {} no longer deprecated", column.name.shown()),
        },
        Change::Constraint(ConstraintChange::SetPrimaryKey { to, .. }) => match to {
            Some(pk) => format!(
                "~ primary key -> ({})",
                pk.columns
                    .iter()
                    .map(|n| n.shown().to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            None => "- drop primary key".to_owned(),
        },
        Change::TableProperty(TablePropertyChange::SetTablePersistence { unlogged, .. }) => {
            if *unlogged { "~ unlogged" } else { "~ logged" }.to_owned()
        }
        // Named as a column's, under the partition it is listed under
        // (#1581). Without its own, the partition takes its parent's again.
        Change::Partition(PartitionChange::SetPartitionDefault {
            column,
            to,
            fallback,
            ..
        }) => match (to, fallback) {
            (Some(v), _) => format!(
                "~ {column} default -> {v}",
                column = column.shown(),
                v = pbps_model::escape::Escaped(v),
            ),
            (None, Some(_)) => format!(
                "~ {column} default -> its parent's",
                column = column.shown(),
            ),
            (None, None) => format!("~ {column} default removed", column = column.shown(),),
        },
        Change::Partition(PartitionChange::SetPartitionNotNull {
            column, not_null, ..
        }) => format!(
            "~ {column} becomes {}",
            if *not_null { "NOT NULL" } else { "nullable" },
            column = column.shown(),
        ),
        Change::Index(IndexChange::SetIndexStorageParameters {
            target, set, reset, ..
        }) => {
            let mut parts: Vec<String> = set
                .iter()
                .map(|(k, v)| {
                    format!(
                        "{k} = {v}",
                        k = Escaped(k),
                        v = pbps_model::escape::Escaped(v),
                    )
                })
                .collect();
            parts.extend(reset.iter().map(|k| format!("{} reset", Escaped(k))));
            let of = match target {
                pbps_model::IndexPart::PrimaryKey => "primary key".to_owned(),
                pbps_model::IndexPart::Unique(n) => {
                    format!("unique constraint {n}", n = n.shown(),)
                }
                pbps_model::IndexPart::Index(n) => format!("index {n}", n = n.shown(),),
                pbps_model::IndexPart::Exclusion(n) => {
                    format!("exclusion constraint {n}", n = n.shown())
                }
            };
            format!("~ storage parameters of {of}: {}", parts.join(", "))
        }
        Change::TableProperty(TablePropertyChange::SetStorageParameters { set, reset, .. }) => {
            let mut parts: Vec<String> = set
                .iter()
                .map(|(k, v)| {
                    format!(
                        "{k} = {v}",
                        k = Escaped(k),
                        v = pbps_model::escape::Escaped(v),
                    )
                })
                .collect();
            parts.extend(reset.iter().map(|k| format!("{} reset", Escaped(k))));
            format!("~ storage parameters: {}", parts.join(", "))
        }
        Change::Policy(PolicyChange::DropPolicy { name, .. }) => {
            format!("- drop row policy {}", Escaped(name))
        }
        Change::Policy(PolicyChange::CreatePolicy { name, policy, .. }) => format!(
            "+ create row policy {} FOR {} AS {}",
            Escaped(name),
            policy.command.as_str().to_ascii_uppercase(),
            if policy.restrictive {
                "RESTRICTIVE"
            } else {
                "PERMISSIVE"
            }
        ),
        Change::Policy(PolicyChange::SetRowSecurity { to, .. }) => format!(
            "~ row security: enabled={}, forced={}",
            to.enabled, to.forced
        ),
        Change::TableProperty(TablePropertyChange::SetReplicaIdentity { to, .. }) => match to {
            Some(identity) => format!(
                "~ replica identity -> {identity}",
                identity = identity.shown(),
            ),
            None => "~ replica identity -> default".to_owned(),
        },
        Change::Constraint(ConstraintChange::AddUnique { name, .. }) => {
            format!("+ unique constraint {name}", name = name.shown(),)
        }
        Change::Constraint(ConstraintChange::DropUnique { name, .. }) => {
            format!("- unique constraint {name}", name = name.shown(),)
        }
        Change::Constraint(ConstraintChange::AddForeignKey { name, .. }) => {
            format!("+ foreign key {name}", name = name.shown(),)
        }
        Change::Constraint(ConstraintChange::DropForeignKey { name, .. }) => {
            format!("- foreign key {name}", name = name.shown(),)
        }
        Change::Constraint(ConstraintChange::SetExclusion {
            name,
            to: Some(_),
            rehearsal,
            ..
        }) => format!(
            "+ exclusion constraint {name}{}",
            kept_under(rehearsal.as_deref(), "exclusion constraint"),
            name = name.shown()
        ),
        Change::Constraint(ConstraintChange::SetExclusion { name, to: None, .. }) => {
            format!("- exclusion constraint {name}", name = name.shown())
        }
        Change::Constraint(ConstraintChange::AddCheck { name, .. }) => {
            format!("+ check constraint {name}", name = name.shown(),)
        }
        Change::Constraint(ConstraintChange::DropCheck { name, .. }) => {
            format!("- check constraint {name}", name = name.shown(),)
        }
        Change::Index(IndexChange::AddIndex {
            name, rehearsal, ..
        }) => {
            format!(
                "+ index {name}{}",
                kept_under(rehearsal.as_deref(), "index"),
                name = name.shown(),
            )
        }
        Change::Index(IndexChange::DropIndex { name, .. }) => {
            format!("- index {name}", name = name.shown(),)
        }
        // A new trigger acts without being asked, on every engine, so its line
        // says so (#3093, design §7).
        Change::Module(ModuleChange::CreateModule { module, .. }) => {
            let runs = if module.kind == pbps_model::ModuleKind::Trigger {
                " (runs on writes to its table or view from now on)"
            } else {
                ""
            };
            format!("+ create {}{runs}", module.kind)
        }
        // "restate", not "alter": the whole definition is sent, which is what
        // `CREATE OR ALTER` does and what the reviewer is approving. Where the
        // object is taken down on the way, the reviewer is told that (#3438).
        Change::Module(ModuleChange::AlterModule { module, edit, .. }) => match edit {
            pbps_model::ModuleEdit::Replace => format!("~ restate {}", module.kind),
            pbps_model::ModuleEdit::Rebuild => format!("~ drop and create {}", module.kind),
        },
        Change::Module(ModuleChange::DropModule { kind, .. }) => format!("- drop {kind}"),
        // Reference data (ADR-0004). The key identifies the row to a reviewer
        // who has no connection, so it leads every line.
        Change::Row(RowChange::InsertRow { key, row, .. }) => {
            format!(
                "+ row {key} ({} values)",
                row.0.len() + 1,
                key = pbps_model::escape::Escaped(&key.to_string()),
            )
        }
        Change::Row(RowChange::UpdateRow { key, columns, .. }) => {
            // Both ends, because the reviewer at the gate cannot look the old
            // value up — and "sets label" is not something anyone can approve.
            let cells: Vec<String> = columns
                .iter()
                .map(|(c, (from, to))| {
                    format!(
                        "{c} {from} -> {to}",
                        c = c.shown(),
                        to = pbps_model::escape::Escaped(&to.to_string()),
                        from = pbps_model::escape::Escaped(&from.to_string()),
                    )
                })
                .collect();
            format!(
                "~ row {key}: {}",
                cells.join(", "),
                key = pbps_model::escape::Escaped(&key.to_string()),
            )
        }
        Change::Row(RowChange::DeleteRow { key, cause, .. }) => match cause {
            DeleteCause::Undeclared => format!(
                "- row {key} (not declared)",
                key = pbps_model::escape::Escaped(&key.to_string()),
            ),
            DeleteCause::KeyChanged => format!(
                "- row {key} (key changed)",
                key = pbps_model::escape::Escaped(&key.to_string()),
            ),
        },
        Change::Row(RowChange::SetDataMode { to, .. }) => match to {
            Some(m) => format!("~ reference data is now `{m}`"),
            None => "~ reference data is no longer declared".to_owned(),
        },
        Change::Row(RowChange::SetEnsureKeys { from, to, .. }) => format!(
            "~ ensure keys: manage [{}]; stop managing [{}]",
            to.difference(from)
                .map(|key| Escaped(&key.to_string()).to_string())
                .collect::<Vec<_>>()
                .join(", "),
            from.difference(to)
                .map(|key| Escaped(&key.to_string()).to_string())
                .collect::<Vec<_>>()
                .join(", "),
        ),
        // Roles (ADR-0005). The permissions are spelled out: "grant on
        // dbo.customer" tells a reviewer nothing about how much wider access
        // just got.
        Change::Role(RoleChange::CreateRole { name, .. }) => {
            format!("+ create role {name}", name = name.shown(),)
        }
        Change::Extension(ExtensionChange::DropExtension { name, .. }) => format!(
            "- drop extension {} (deletes its members and anything that depends on it)",
            name.shown()
        ),
        Change::Extension(ExtensionChange::UpdateExtension { name, from, to, .. }) => format!(
            "~ update extension {} from version {} to {} (runs the package's update scripts)",
            name.shown(),
            Escaped(&from.version),
            Escaped(&to.version)
        ),
        Change::Extension(ExtensionChange::SetExtensionSchema { name, from, to, .. }) => format!(
            "~ move extension {} from schema {} to {} (its members move with it; what spells one with the old schema stops finding it)",
            name.shown(),
            Escaped(&from.schema),
            Escaped(&to.schema)
        ),
        Change::Extension(ExtensionChange::CreateExtension {
            name, definition, ..
        }) => format!(
            "+ create extension {} version {} in schema {} (runs the package's install script)",
            name.shown(),
            Escaped(&definition.version),
            Escaped(&definition.schema)
        ),
        Change::Role(RoleChange::DropRole { name, members, .. }) if members.is_empty() => {
            format!("- drop role {name}", name = name.shown(),)
        }
        Change::Role(RoleChange::DropRole { name, members, .. }) => format!(
            "- drop role {name}, removing {} member(s) first: {}",
            members.len(),
            members
                .iter()
                .map(|n| n.shown().to_string())
                .collect::<Vec<_>>()
                .join(", "),
            name = name.shown(),
        ),
        Change::Role(RoleChange::RenameRole { from, to, .. }) => format!(
            "~ rename role {from} -> {to}",
            from = from.shown(),
            to = to.shown(),
        ),
        Change::Permission(GrantChange::Grant {
            target,
            permissions,
            ..
        }) => format!(
            "+ grant {} on {target}",
            permissions_list(permissions),
            target = target.shown(),
        ),
        Change::Permission(GrantChange::Revoke {
            target,
            permissions,
            ..
        }) => format!(
            "- revoke {} on {target}",
            permissions_list(permissions),
            target = target.shown(),
        ),
        Change::Permission(GrantChange::PublicExecution {
            routine,
            access: pbps_model::PublicAccess::Revoked,
            ..
        }) => format!(
            "- revoke execute on {routine} from PUBLIC",
            routine = routine.shown()
        ),
        // A statement of its own, because the engine's default is not
        // something to take on trust (DECISIONS 517) — and worth a reader's
        // eye either way: it says this routine stays runnable by every
        // principal in the cluster.
        Change::Permission(GrantChange::PublicExecution {
            routine,
            access: pbps_model::PublicAccess::Kept,
            ..
        }) => format!(
            "+ grant execute on {routine} to PUBLIC (declared)",
            routine = routine.shown()
        ),
    }
}

fn permissions_list(p: &std::collections::BTreeSet<pbps_model::Permission>) -> String {
    p.iter().map(|p| p.as_str()).collect::<Vec<_>>().join(", ")
}

/// One argument, quoted so that pasting it passes the value through unchanged —
/// or `None` when no spelling can promise that.
///
/// # Why there is a `None`
///
/// This line is read in POSIX shells, PowerShell and `cmd`, and their quoting
/// rules do not overlap enough to cover everything:
///
/// - POSIX single quotes are literal, but **`cmd` does not treat `'` as quoting
///   at all**, so `&`, `|`, `<` and `>` stay live inside them. An earlier
///   version of this function used single quotes for exactly those characters
///   and claimed it failed safe in `cmd`; it does not — `cmd` would split the
///   command at the `&` and run the remainder.
/// - Double quotes are understood by all three for *splitting*, but POSIX
///   shells and PowerShell still expand `$` and a backtick inside them, and a
///   POSIX shell still reads `\\` as an escape inside them.
///
/// So there is no single string that is safe everywhere for a value containing
/// both families. Rather than pick a form that is wrong on one platform, this
/// returns `None` and the caller prints the path on a line of its own, where
/// nothing can execute it. A command that cannot be pasted blindly is a much
/// smaller problem than one that redirects or runs something when it is.
pub fn shell_arg(value: &str) -> Option<String> {
    // Preserve a single backslash inside shell quotes, but refuse every other
    // character Escaped rewrites: an inert display spelling is a different
    // argument, and emitting the original control character is not safe.
    let without_backslashes = value.replace('\\', "");
    if Escaped(&without_backslashes).to_string() != without_backslashes {
        return None;
    }
    // `~` is safe away from the front: it means home-directory expansion as the
    // first character of a word and nothing at all elsewhere, and every Windows
    // short path is full of it (`C:\Users\RUNNER~1\...`).
    //
    // `\` is deliberately *not* in this set, even though the same Windows paths
    // are full of it too. Bare is the one form a POSIX shell reads the
    // backslashes in: `C:\Users\RUNNER~1\plan.json` pasted unquoted arrives as
    // `C:UsersRUNNER~1plan.json`. It was added here to stop Windows paths being
    // quoted, which had the direction backwards — those are exactly the values
    // that need the quotes.
    //
    // `@` is the same shape as `~`, one shell further out: in PowerShell a token
    // *beginning* `@` in argument position is splatting, so `@args` would be
    // replaced by the current argument array rather than passed as the string
    // it is. Away from the front it means nothing, and `deploy@prod` is a
    // perfectly ordinary environment name — so the front is where it is
    // refused, and quoting it below makes PowerShell read it literally.
    let bare = |c: char| c.is_ascii_alphanumeric() || "-_./:@+=~".contains(c);
    if !value.is_empty() && !value.starts_with(['~', '@', '-']) && value.chars().all(bare) {
        return Some(value.to_owned());
    }

    // A leading `-` is refused outright rather than quoted, because quoting
    // does not help: the shell strips the quotes and clap still receives an
    // argument beginning `-` and reads it as a flag — measured, not assumed
    // (`pbps explain --plan -plan.json` answers "unexpected argument '-p'").
    //
    // `--plan=-plan.json` *does* work, and emitting every option in that form
    // would carry these values. Not taken: it changes the shape of every
    // command this module advertises, and every test that reads one, to buy an
    // environment name or plan path beginning with a hyphen. The placeholder is
    // the established answer for a value that cannot be pasted, and this is one.
    if value.starts_with('-') {
        return None;
    }

    // Double quotes hold for a value a shell would only *split* — a space, most
    // often. They do not neutralize expansion (`$`, a backtick), a quote of the
    // same kind, a newline, or a trailing backslash, which would escape the
    // closing quote itself — and a Windows directory path ends with one more
    // often than not.
    //
    // A doubled backslash is refused for the same reason: inside POSIX double
    // quotes it collapses to a single one, which silently rewrites the leading
    // pair of a UNC path into a value that is still a valid path, just a
    // different one.
    let expands =
        value.contains(['$', '`', '"', '\n']) || value.ends_with('\\') || value.contains("\\\\");
    // Live in `cmd` whatever they are wrapped in, since `cmd` has no literal
    // quote character to wrap them in.
    //
    // `!` is in the list for a narrower reason: it is inert in a default `cmd`,
    // but under `setlocal enabledelayedexpansion` it expands *inside* double
    // quotes, so a path or environment name containing `!NAME!` would silently
    // become a different value on the one shell where this is hardest to
    // notice. Whether delayed expansion is on is not knowable from here, so the
    // safe reading is that it might be.
    let cmd_metacharacters = value.contains(['&', '|', '<', '>', '^', '%', '!']);
    if expands || cmd_metacharacters {
        return None;
    }
    Some(format!("\"{value}\""))
}

/// A placeholder the reader replaces before pasting: `"<plan path>"`.
///
/// Bare, `<plan path>` is a redirection in every shell this tool's remedies
/// are pasted into, and it lands: `pbps apply --plan <plan.json> --checksum
/// <approved-checksum>` creates a file called `--checksum` the moment a
/// `plan.json` exists beside it (measured with bash 5). Double quotes rather
/// than single: `cmd` has no literal-quote character, so `<` stays live
/// inside `'...'` there (PITFALLS, "`shell_arg` has been wrong about shells
/// five times", row 1), while `"..."` is one argument in POSIX shells,
/// PowerShell and `cmd` alike — and a placeholder carries none of the
/// characters double quotes fail on (`$`, a backtick, `\`, `%`, `!`).
/// One spelling, here, for every remedy: quoting each site by hand is how
/// the bare form spread.
pub fn placeholder(name: &str) -> String {
    format!("\"<{name}>\"")
}

/// `true` when `text` carries a placeholder a shell would read as a
/// redirection: a `<` that is not the first character inside double quotes.
/// A test helper, so every command's remedies can be checked the same way.
#[cfg(test)]
pub(crate) fn has_bare_placeholder(text: &str) -> bool {
    let mut previous = None;
    for c in text.chars() {
        if c == '<' && previous != Some('"') {
            return true;
        }
        previous = Some(c);
    }
    false
}

/// A `--env` argument for a copy-pastable remedy.
///
/// Environment names are YAML map keys, so `US West` is a perfectly valid one —
/// and interpolated verbatim it becomes two arguments. Where no cross-shell
/// spelling exists the caller gets `None` and should fall back to a placeholder;
/// a remedy that changes meaning when pasted is worse than one that has to be
/// completed by hand.
pub fn env_arg(name: &str) -> String {
    shell_arg(name).unwrap_or_else(|| placeholder("environment"))
}

/// A value source as a numbering change's line names it (#1889), with the
/// options it sets beside the engine's (#2015, DEC-1921.1): an options-only
/// retune, such as a maximum lowered, is what its `numbering` approval is
/// asked for, and both sides read alike without them.
fn numbering_source(source: &pbps_model::ValueSource) -> String {
    use pbps_model::ValueSource;
    match source {
        ValueSource::None => "nothing".to_owned(),
        ValueSource::Default(text) => format!(
            "the default {text}",
            text = pbps_model::escape::Escaped(text),
        ),
        ValueSource::Identity(id) => format!(
            "an identity (start {}, increment {}{})",
            id.seed,
            id.increment,
            sequence_options(&id.options)
        ),
        ValueSource::Sequence(sequence) => format!(
            "{} (start {}, increment {}{})",
            sequence.name.as_ref().map_or_else(
                || "its own sequence".to_owned(),
                |n| format!("its sequence {n}", n = pbps_model::escape::Escaped(n),)
            ),
            sequence.start,
            sequence.increment,
            sequence_options(&sequence.options)
        ),
        ValueSource::Generated(generated) => {
            format!("the expression {}", Escaped(&generated.expression))
        }
    }
}

/// The options a sequence sets beside the engine's, each after a comma;
/// nothing for the engine's own.
fn sequence_options(options: &pbps_model::SequenceOptions) -> String {
    let mut out = String::new();
    if let Some(min) = options.min {
        out.push_str(&format!(", min {min}"));
    }
    if let Some(max) = options.max {
        out.push_str(&format!(", max {max}"));
    }
    if options.cycle {
        out.push_str(", cycle");
    }
    if let Some(cache) = options.cache {
        out.push_str(&format!(", cache {cache}"));
    }
    out
}

#[cfg(test)]
mod tests {
    /// A table rebuild is listed with its cap, and what it performs is said to be
    /// its own, so that a reader does not take those lines for statements.
    /// Negative: a change of the same table that does not follow it, and the head
    /// itself, carry no such note.
    #[test]
    fn a_rebuild_says_its_cap_and_marks_the_parts_it_performs() {
        use pbps_model::{Change, ColumnChange, PlannedChange, StoredLayout, TableChange};
        let table = TableName::new("main", "t");
        let retype = |uid: &str| {
            PlannedChange::new(Change::Column(ColumnChange::AlterColumnType {
                uid: uid.parse().unwrap(),
                column: table.column("a"),
                from: "integer".parse().unwrap(),
                to: "text".parse().unwrap(),
                from_nullable: true,
                to_nullable: true,
                from_collation: None,
                to_collation: None,
                through_external_partitions: false,
                using: None,
            }))
        };
        let head = PlannedChange::new(Change::Table(TableChange::RebuildTable {
            restated: Vec::new(),
            rowid: Default::default(),
            uid: "t_aaaaaa".parse().unwrap(),
            name: table.clone(),
            before: Box::default(),
            after: Box::default(),
            layout: Box::new(StoredLayout::default()),
            statistics: false,
            max_rows: 250_000,
        }));
        let other = PlannedChange::new(Change::Column(ColumnChange::DropColumn {
            uid: "c_bbbbbb".parse().unwrap(),
            column: TableName::new("main", "u").column("z"),
        }));
        // The engine's answer is `Dialect::rebuild_heads`, tested where the
        // engine is; here the list says what it is told: a column change after
        // a table change is its part.
        let marked = |cs: &ChangeSet| {
            super::changes_with_remedy(cs, None, &|at| {
                (at > 0
                    && matches!(cs.changes[0].change, Change::Table(_))
                    && matches!(cs.changes[at].change, Change::Column(_))
                    && cs.changes[at].change.table() == cs.changes[0].change.table())
                .then_some("  (done by the rebuild above)".into())
            })
        };
        let text = marked(&ChangeSet {
            changes: vec![head.clone(), retype("c_cccccc"), other],
        });
        let lines: Vec<&str> = text.lines().filter(|l| l.contains("    ")).collect();
        assert!(
            lines[0].contains("at most 250000 rows are allowed"),
            "{text}"
        );
        assert!(!lines[0].contains("done by the rebuild"), "{text}");
        assert!(lines[1].contains("(done by the rebuild above)"), "{text}");
        assert!(
            lines[2].contains("drop column z") && !lines[2].contains("done by"),
            "{text}"
        );
        // Alone, the same change is an ordinary line.
        let alone = marked(&ChangeSet {
            changes: vec![retype("c_cccccc"), head.clone()],
        });
        assert!(!alone.contains("done by the rebuild"), "{alone}");
        // Asked of no engine, the same plan lists no part: which changes a
        // rebuild performs is the dialect's to say.
        let plan = ChangeSet {
            changes: vec![head, retype("c_cccccc")],
        };
        let unasked = super::changes(&plan);
        assert!(!unasked.contains("done by the rebuild"), "{unasked}");
        // Asked of the plan's dialect, the list `explain --plan` prints of a
        // saved plan marks the same lines as the one `plan --db` prints.
        let sqlite = crate::dialect_for(pbps_config::DialectName::Sqlite);
        let explained = super::changes_for(&plan, sqlite.as_ref());
        assert!(
            explained.contains(
                "(done by the rebuild above; the table rebuild converts each value by the \
                 column's new type affinity, and nothing checks the result)"
            ),
            "{explained}"
        );
        // What the rebuild writes again from stored text is listed on its line,
        // with what the engine's schema test does not see, as the emitter's
        // list has it (DEC-2950.44). Negative: an empty list says nothing.
        let mut restating = plan.clone();
        let Change::Table(TableChange::RebuildTable { restated, .. }) =
            &mut restating.changes[0].change
        else {
            panic!("a rebuild");
        };
        *restated = vec![
            pbps_model::Restated {
                name: "tr".into(),
                text: "CREATE TRIGGER tr AFTER INSERT ON t BEGIN SELECT 1; END".into(),
            },
            pbps_model::Restated {
                name: "tr2".into(),
                text: "CREATE TRIGGER tr2 AFTER INSERT ON t BEGIN SELECT 2; END".into(),
            },
        ];
        let said = super::changes_for(&restating, sqlite.as_ref());
        assert!(
            said.contains(
                "; written again from their stored text: trigger `tr`, trigger `tr2`; SQLite \
                 checks every view and trigger of the schema before the commit, and does not see \
                 a column named only in an UPDATE's SET or in UPDATE OF, or an unknown function"
            ),
            "{said}"
        );
        assert!(!explained.contains("written again"), "{explained}");
        // A column that becomes the rowid is converted to its integer, checked.
        let mut taking = plan.clone();
        let Change::Table(TableChange::RebuildTable { rowid, .. }) = &mut taking.changes[0].change
        else {
            panic!("a rebuild");
        };
        rowid.taken = Some("a".into());
        let text = super::changes_for(&taking, sqlite.as_ref());
        assert!(
            text.contains(
                "(done by the rebuild above; the table rebuild converts the column's value"
            ) && !text.contains("affinity"),
            "{text}"
        );
        // A change of length alone is said to move no value.
        let widened = PlannedChange::new(Change::Column(ColumnChange::AlterColumnType {
            uid: "c_cccccc".parse().unwrap(),
            column: table.column("a"),
            from: "varchar(10)".parse().unwrap(),
            to: "varchar(20)".parse().unwrap(),
            from_nullable: true,
            to_nullable: true,
            from_collation: None,
            to_collation: None,
            through_external_partitions: false,
            using: None,
        }));
        let text = super::changes_for(
            &ChangeSet {
                changes: vec![plan.changes[0].clone(), widened],
            },
            sqlite.as_ref(),
        );
        assert!(
            text.contains("no stored value changes: SQLite enforces no length"),
            "{text}"
        );
        let mut ids = pbps_model::IdsFile::default();
        ids.tables
            .insert("t_aaaaaa".parse().unwrap(), table.clone());
        ids.columns
            .insert("c_cccccc".parse().unwrap(), table.column("a"));
        let names = super::PlanNames::of(&plan.changes, &ids).unwrap();
        let connected = super::plan_for(&plan, &names, sqlite.as_ref());
        assert!(connected.contains(&explained), "{connected}");
    }

    /// A plan with no rebuild is listed without asking the dialect which changes
    /// a rebuild performs, which answers with a list as long as the plan.
    #[test]
    fn a_plan_with_no_rebuild_asks_for_no_rebuild_heads() {
        struct NotAsked;
        impl pbps_dialect::Dialect for NotAsked {
            fn rebuild_heads(&self, _: &[pbps_model::PlannedChange]) -> Vec<Option<usize>> {
                panic!("asked about a plan that rebuilds nothing")
            }

            pbps_dialect::answers_of!(
                pbps_dialect::MinimalDialect =>
                name, normalize_type, type_change_risk, fold_ident, quote_ident, lexicon,
                validate_table, intermediate_tables, transaction_framing, probe_framing,
                implied_grants, retype_dependents, enum_rebuild_dependents, recollate_dependents,
                nullability_dependents, foreign_key_types_compatible, holds_descriptions,
                records_conversions, type_change_needs_using, collation_change_risk,
                generated_table_parts, creation_inline, scratch_text_edges_are_guesses,
                generation_column_names, generation_table_name_only, validate_module,
                trigger_table_is_in_text, shares_namespace_with_tables,
                trigger_names_are_database_wide, overloads, relations_have_row_types,
                indexes_share_namespace_with_tables, constraints_share_namespace_with_tables,
                keys_claim_index_name, partition_copy_retry, partition_copy_names,
                generated_constraint_names, implicit_relation_names, unnamed_primary_key_name,
                unnamed_default_class, identity_sequence_name, companion_type_names,
                declares_a_constraint, clones_to_partitions, implicit_relation_fallbacks,
                bare_name_rank, rebound_modules, schema_bound_teardown, stale_names,
                ungates_a_restated_trigger, manages_roles, changes_numbering,
                refuses_dropping_last_column, module_edit, replaces_proven_modules,
                alters_modules_in_place, rebuilds_tables, needs_table_rebuild, retype_stored,
                rowid_column, rebuild_performs, binds_foreign_keys_to_an_index, has_extensions,
                manages_row_security, puts_checks_back_unvalidated, has_cross_database_dependencies,
                names_relations_in_literals, filter_binds_expression, resolved_by_name,
                compares_names_exactly, engine_effects, expression_reads, symbolic_effects,
                symbolic_facts, creates_public_executable_routines, validate_role,
                validate_partition, intermediate_types, preflight, partition_meetings,
                batch_separator, session_pins, reads_back_at_default, declaration_notes,
                deprecated_types
            );
        }
        let table: pbps_model::TableName = "app.t".parse().unwrap();
        let cs = ChangeSet {
            changes: vec![PlannedChange::new(Change::Column(
                pbps_model::ColumnChange::DropColumn {
                    uid: "c_aaaaaa".parse().unwrap(),
                    column: table.column("v"),
                },
            ))],
        };
        let listed = super::changes_for(&cs, &NotAsked);
        assert!(listed.contains("drop column v"), "{listed}");
    }

    /// The put-back line says what the step does, from its strategy, and
    /// offers the skip only on routines still without it (#3383 review).
    #[test]
    fn a_put_back_line_follows_the_steps_strategy() {
        use pbps_model::adoption::Remark;
        use pbps_model::{Change, ConstraintChange, PlannedChange, Revalidate};
        let f: pbps_model::ModuleId = "app.f(text)".parse().unwrap();
        let g: pbps_model::ModuleId = "app.g(text)".parse().unwrap();
        let line = |roots: Vec<(pbps_model::ModuleId, Option<String>)>, revalidate| {
            let mut p = PlannedChange::new(Change::Constraint(ConstraintChange::AddCheck {
                table: "app.t".parse().unwrap(),
                name: "ck".into(),
                constraint: pbps_model::CheckConstraint {
                    expression: "app.f(v)".into(),
                },
            }));
            p.strategy.revalidate = revalidate;
            super::put_back_line(&Remark::PutBack { roots }, &p).unwrap()
        };
        // No rebuilt routine answers for it (a check over a rebuilt view):
        // validated, and no skip offered.
        let none = line(Vec::new(), Revalidate::Rows);
        assert!(none.contains("validated"), "{none}");
        assert!(!none.contains("NOT VALID"), "{none}");
        // One routine skips, one does not: validated, the hint names `g`.
        let one = line(
            vec![(f.clone(), Some("why".into())), (g.clone(), None)],
            Revalidate::Rows,
        );
        let hint = one.split("`revalidate: skip` on ").nth(1).unwrap();
        assert!(hint.contains("app.g") && !hint.contains("app.f"), "{one}");
        // Both skip: left NOT VALID with both reasons.
        let both = line(
            vec![(f, Some("why".into())), (g, Some("because".into()))],
            Revalidate::Skip,
        );
        assert!(both.starts_with("left NOT VALID"), "{both}");
        assert!(both.contains("why") && both.contains("because"), "{both}");
    }

    #[test]
    fn each_drift_subject_has_the_same_three_ways_out_and_clean_reports_have_none() {
        let mut report = pbps_model::DriftReport {
            version: pbps_model::drift::CURRENT_VERSION,
            environment: "prod".into(),
            checked_at: "2026-10-24".into(),
            baseline: pbps_model::DriftBaseline {
                entry_id: 1,
                applied_at: "2026-10-24".into(),
                checksum: "before".into(),
            },
            live_checksum: "after".into(),
            changes: set(vec![
                Change::Table(TableChange::DropTable {
                    uid: uid(UidKind::Table, "a"),
                    name: "app.a".parse().unwrap(),
                    detach_from: None,
                }),
                Change::Table(TableChange::DropTable {
                    uid: uid(UidKind::Table, "b"),
                    name: "app.b".parse().unwrap(),
                    detach_from: None,
                }),
            ]),
            unmanaged: Vec::new(),
            unexpressible: vec!["app.c: unsupported difference".into()],
        };
        let text = drift(&report);
        assert!(report.has_drift());
        for command in [
            "`pbps pull`",
            "`pbps plan --db`",
            "`pbps apply --plan`",
            "`pbps baseline --reason …`",
        ] {
            assert!(text.contains(command), "{text}");
        }
        assert_eq!(text.matches(DRIFT_REMEDY).count(), 3, "{text}");
        for subject in ["app.a", "app.b", "app.c: unsupported difference"] {
            let after = text.split_once(subject).unwrap().1;
            assert!(
                after.lines().nth(1).unwrap().contains(DRIFT_REMEDY),
                "{text}"
            );
        }
        assert!(!changes(&report.changes).contains(DRIFT_REMEDY));
        report.changes = ChangeSet::default();
        report.unexpressible.clear();
        report.live_checksum = report.baseline.checksum.clone();
        assert!(!report.has_drift());
        let clean = drift(&report);
        assert!(clean.contains("No drift"));
        assert!(!clean.contains("Three ways out"));
    }

    #[test]
    fn a_created_triggers_line_says_it_runs_on_writes_and_no_other_line_does() {
        use pbps_model::{Change, Module, ModuleChange, ModuleId, ModuleKind};
        let id: ModuleId = ModuleId::Trigger {
            on: "app.t".parse().unwrap(),
            name: "g".into(),
        };
        let module = |kind| {
            Box::new(Module {
                kind,
                description: None,
                definition: "x".into(),
                options: Default::default(),
            })
        };
        let created = |kind| {
            super::describe(&Change::Module(ModuleChange::CreateModule {
                id: id.clone(),
                module: module(kind),
            }))
        };
        assert_eq!(
            created(ModuleKind::Trigger),
            "+ create trigger (runs on writes to its table or view from now on)"
        );
        // Negative: another kind's create, and a trigger restated or dropped.
        assert_eq!(created(ModuleKind::View), "+ create view");
        assert_eq!(
            super::describe(&Change::Module(ModuleChange::AlterModule {
                id: id.clone(),
                module: module(ModuleKind::Trigger),
                edit: pbps_model::ModuleEdit::Replace,
                restate: Default::default(),
            })),
            "~ restate trigger"
        );
        assert_eq!(
            super::describe(&Change::Module(ModuleChange::DropModule {
                id: id.clone(),
                kind: ModuleKind::Trigger,
            })),
            "- drop trigger"
        );
    }

    #[test]
    fn enum_label_lines_show_placement_and_escaped_rename_without_inventing_a_neighbour() {
        use pbps_model::TypeValueChange;
        use pbps_model::{Change, EnumPlacement, ManagedType};
        let name: pbps_model::TypeRef = "app.e".parse().unwrap();
        let uid: pbps_model::Uid = "y_000001".parse().unwrap();
        let definition = Box::new(ManagedType::Enum {
            values: vec!["new\nline".into()],
        });
        let add = |placement| {
            Change::TypeValue(TypeValueChange::AddEnumValue {
                uid: uid.clone(),
                name: name.clone(),
                value: "new\nline".into(),
                placement,
                ordinal: 0,
                definition: definition.clone(),
            })
        };
        assert_eq!(
            super::describe(&add(Some(EnumPlacement::Before("old".into())))),
            "+ add enum value new\\nline to app.e before old"
        );
        assert!(!super::describe(&add(None)).contains("before"));
        assert_eq!(
            super::describe(&Change::TypeValue(TypeValueChange::RenameEnumValue {
                uid,
                name,
                from: "old".into(),
                to: "new\nline".into(),
                ordinal: 0,
                retained: Vec::new(),
                definition
            })),
            "~ rename enum value old -> new\\nline in app.e"
        );
    }

    /// DEC-1635.8: each half of a domain alteration names what it does, and
    /// a check's name is escaped like any other name in the line.
    #[test]
    fn a_domain_alterations_halves_say_what_they_drop_add_and_set() {
        use pbps_model::DomainHalf::{Loosen, Tighten};
        let domain = |not_null: bool, default: Option<&str>, checks: &[(&str, &str)]| {
            pbps_model::ManagedType::Domain {
                base: "text".parse().unwrap(),
                not_null,
                default: default.map(str::to_owned),
                checks: checks
                    .iter()
                    .map(|(n, t)| ((*n).into(), (*t).to_owned()))
                    .collect(),
                collation: None,
            }
        };
        let alter = |from, to, half| {
            Change::TypeValue(TypeValueChange::AlterDomain {
                uid: "y_000001".parse().unwrap(),
                name: "app.code".parse().unwrap(),
                from: Box::new(from),
                to: Box::new(to),
                half,
            })
        };
        let from = domain(true, Some("'a'"), &[("old\nname", "1"), ("kept", "2")]);
        let to = domain(false, None, &[("kept", "2"), ("fresh", "3")]);
        assert_eq!(
            super::describe(&alter(from.clone(), to.clone(), Loosen)),
            "~ loosen domain app.code: drop check old\\nname, drop NOT NULL, drop the default"
        );
        assert_eq!(
            super::describe(&alter(to, from, Tighten)),
            "~ tighten domain app.code: set NOT NULL, add check old\\nname, validated over every existing row"
        );
    }

    /// A rebuild's lines name the replacement, the labels that go, and for
    /// each retype the table it rewrites and the lock it takes (DEC-1635.7).
    #[test]
    fn enum_rebuild_lines_name_the_rewritten_table_the_lock_and_the_removed_labels() {
        use pbps_model::TypeValueChange;
        use pbps_model::{Change, ColumnRef, EnumRebuildStep, ManagedType};
        let step = |step| {
            Change::TypeValue(TypeValueChange::EnumRebuild {
                uid: "y_000001".parse().unwrap(),
                name: "app.e".parse().unwrap(),
                tmp: "app.tmp".parse().unwrap(),
                step,
            })
        };
        let definition = Box::new(ManagedType::Enum {
            values: vec!["ok".into()],
        });
        let create = super::describe(&step(EnumRebuildStep::Create {
            definition: definition.clone(),
            removed: vec!["sad\nline".into()],
            ordinal: 0,
            over: None,
            why: None,
        }));
        assert!(
            create.contains("rebuild enum app.e as app.tmp")
                && create.contains("removes sad\\nline"),
            "{create}"
        );
        // A pure reorder removes nothing and says nothing about removal.
        assert!(
            !super::describe(&step(EnumRebuildStep::Create {
                definition: definition.clone(),
                removed: vec![],
                ordinal: 0,
                over: None,
                why: None,
            }))
            .contains("removes")
        );
        let retype = super::describe(&step(EnumRebuildStep::Retype {
            column_uid: pbps_model::Uid::derived(pbps_model::UidKind::Column, "m", 0),
            column: ColumnRef {
                table: "app.t".parse().unwrap(),
                name: "m".into(),
            },
            to: pbps_model::ColumnType::reference("app.e".parse().unwrap()),
            array: false,
            values: Box::new(pbps_model::ValueChange::Relabel { removed: vec![] }),
        }));
        assert!(
            retype.contains("app.t.m")
                && retype.contains("rewrites app.t")
                && retype.contains("ACCESS EXCLUSIVE")
                && retype.contains("full table rewrite"),
            "{retype}"
        );
        let swap = |comment: Option<&str>| {
            super::describe(&step(EnumRebuildStep::Swap {
                definition: definition.clone(),
                comment: comment.map(str::to_owned),
                depth: 0,
                over: None,
            }))
        };
        assert!(swap(Some("c")).contains("keeping its comment"));
        assert!(!swap(None).contains("comment"));
    }

    /// A domain's rebuild names the kind and the reason it is rebuilt; an
    /// enum's, which has none, reads as before (DEC-1635.9).
    #[test]
    fn domain_rebuild_lines_say_why_the_domain_is_rebuilt() {
        use pbps_model::TypeValueChange;
        use pbps_model::{Change, EnumRebuildStep, ManagedType};
        let create = |why: Option<&str>| {
            super::describe(&Change::TypeValue(TypeValueChange::EnumRebuild {
                uid: "y_000002".parse().unwrap(),
                name: "app.d".parse().unwrap(),
                tmp: "app.tmp".parse().unwrap(),
                step: EnumRebuildStep::Create {
                    definition: Box::new(ManagedType::Domain {
                        base: "text".parse().unwrap(),
                        not_null: false,
                        default: None,
                        checks: Default::default(),
                        collation: None,
                    }),
                    removed: vec![],
                    ordinal: 0,
                    over: None,
                    why: why.map(str::to_owned),
                },
            }))
        };
        let line = create(Some("its base type changed"));
        assert!(
            line.contains("rebuild domain app.d as app.tmp")
                && line.contains("its base type changed"),
            "{line}"
        );
        assert!(!create(None).contains("its base type"));
        assert!(!create(None).contains("enum"));
    }

    /// A numbering change's line shows the options each side sets, so an
    /// options-only retune reads as the change it is (#2015). The negative
    /// case: a retune of the start alone shows no options.
    #[test]
    fn a_numbering_line_shows_the_options_each_side_sets() {
        use pbps_model::ColumnChange;
        use pbps_model::{Change, ColumnRef, Identity, SequenceOptions, ValueSource};
        let identity = |seed, options| {
            ValueSource::Identity(Identity {
                seed,
                increment: 1,
                options,
            })
        };
        let line = |from, to| {
            super::describe(&Change::Column(ColumnChange::AlterColumnNumbering {
                uid: "c_aaaaaa".parse().unwrap(),
                column: ColumnRef {
                    table: "app.t".parse().unwrap(),
                    name: "id".into(),
                },
                ty: "integer".parse().unwrap(),
                from,
                to,
            }))
        };
        let bounded = |max| SequenceOptions {
            max: Some(max),
            ..Default::default()
        };
        assert_eq!(
            line(identity(1, bounded(1000)), identity(1, bounded(100))),
            "~ id numbered by an identity (start 1, increment 1, max 1000) -> an identity \
             (start 1, increment 1, max 100)"
        );
        let every = SequenceOptions {
            min: Some(-5),
            max: Some(9),
            cycle: true,
            cache: Some(20),
        };
        assert!(
            line(identity(1, Default::default()), identity(1, every))
                .ends_with("(start 1, increment 1, min -5, max 9, cycle, cache 20)")
        );
        assert_eq!(
            line(
                identity(1, Default::default()),
                identity(5, Default::default())
            ),
            "~ id numbered by an identity (start 1, increment 1) -> an identity (start 5, \
             increment 1)"
        );
    }

    /// A step a rule added names its origin under it, escaped like every
    /// other text out of the plan; a step without one, as every step of a
    /// plan read back from its file, shows none (DEC-1958.3).
    #[test]
    fn an_added_step_names_its_origin_and_a_plain_one_names_none() {
        use pbps_model::ConstraintChange;
        use pbps_model::{AddedRole, Change, ChangeSet, PlannedChange, Provenance};
        let drop = || {
            PlannedChange::new(Change::Constraint(ConstraintChange::DropCheck {
                table: "app.t".parse().unwrap(),
                name: "ck".into(),
            }))
        };
        let mut added = drop();
        added.provenance = Some(Provenance {
            rule: "weave",
            role: AddedRole::Teardown,
            source: "app.f(integer)".into(),
            reason: format!("ck depends on {}", Escaped("it\n    + forged line")),
        });
        let cs = ChangeSet {
            changes: vec![drop(), added],
        };
        let text = super::changes(&cs);
        assert_eq!(text.matches("added by").count(), 1, "{text}");
        assert!(
            text.contains("      added by weave: teardown for app.f(integer) — ck depends on it"),
            "{text}"
        );
        assert!(!text.contains("\n    + forged line"), "{text}");
        let origins = super::origins(&cs);
        assert_eq!(origins.len(), 1);
        assert_eq!(origins[0].step, 1);
        assert_eq!(origins[0].role, "teardown");
        // Not part of what the plan is: equal with or without it.
        assert_eq!(cs.changes[0], cs.changes[1]);
    }

    /// A partition is described by its parent and the rows it takes, not by
    /// the columns it has none of (#1170); an ordinary table by its columns.
    #[test]
    fn a_created_partition_is_described_by_its_parent_and_bound() {
        use pbps_model::PartitionChange;
        use pbps_model::TableChange;
        use pbps_model::{BoundDatum as D, Change, PartitionBound as B};
        let create = |bound: Option<B>| {
            Change::Table(TableChange::CreateTable {
                uid: "t_aaaaaa".parse().unwrap(),
                name: "app.p1".parse().unwrap(),
                table: Box::new(pbps_model::Table {
                    partition_of: bound.map(|bound| pbps_model::PartitionOf {
                        parent: "app.ev".parse().unwrap(),
                        bound,
                        columns: Default::default(),
                    }),
                    ..Default::default()
                }),
                beside_default: None,
                moves_at_most: None,
            })
        };
        assert_eq!(
            super::describe(&create(Some(B::Range {
                from: vec![D::MinValue, D::Value("2025-01-01".into())],
                to: vec![D::Value("it's".into()), D::MaxValue],
            }))),
            "+ create table app.p1, a partition of app.ev for rows from (MINVALUE, \"2025-01-01\") \
             to (\"it's\", MAXVALUE)"
        );
        assert_eq!(
            super::describe(&create(Some(B::Default))),
            "+ create table app.p1, the default partition of app.ev"
        );
        // Beside a standing DEFAULT, it says which rows it takes from where
        // (#1547).
        let Change::Table(TableChange::CreateTable {
            uid, name, table, ..
        }) = create(Some(B::Range {
            from: vec![D::Value("1".into())],
            to: vec![D::Value("2".into())],
        }))
        else {
            unreachable!("a create");
        };
        assert_eq!(
            super::describe(&Change::Table(TableChange::CreateTable {
                uid,
                name,
                table,
                beside_default: Some("app.ev_rest".parse().unwrap()),
                moves_at_most: None,
            })),
            "+ create table app.p1, a partition of app.ev for rows from (\"1\") to (\"2\"), \
             moving those rows out of the default partition app.ev_rest, none allowed: the \
             apply refuses any it holds"
        );
        // And how many a human allowed it to take (#1788).
        let Change::Table(TableChange::CreateTable {
            uid, name, table, ..
        }) = create(Some(B::Range {
            from: vec![D::Value("1".into())],
            to: vec![D::Value("2".into())],
        }))
        else {
            unreachable!("a create");
        };
        assert_eq!(
            super::describe(&Change::Table(TableChange::CreateTable {
                uid,
                name,
                table,
                beside_default: Some("app.ev_rest".parse().unwrap()),
                moves_at_most: Some(500),
            })),
            "+ create table app.p1, a partition of app.ev for rows from (\"1\") to (\"2\"), \
             moving those rows out of the default partition app.ev_rest, at most 500 as allowed"
        );
        assert_eq!(
            super::describe(&create(None)),
            "+ create table app.p1 (0 columns)"
        );
        let drop = |detach_from: Option<&str>| {
            Change::Table(TableChange::DropTable {
                uid: "t_aaaaaa".parse().unwrap(),
                name: "app.p1".parse().unwrap(),
                detach_from: detach_from.map(|p| p.parse().unwrap()),
            })
        };
        assert_eq!(
            super::describe(&drop(Some("app.ev"))),
            "- drop table app.p1, a partition of app.ev, detached from it first"
        );
        assert_eq!(super::describe(&drop(None)), "- drop table app.p1");
        let detach = Change::Partition(PartitionChange::DetachPartition {
            uid: "t_aaaaaa".parse().unwrap(),
            table: "app.p1".parse().unwrap(),
            parent: "app.ev".parse().unwrap(),
            names: vec![
                pbps_model::DetachedName {
                    kind: pbps_model::DetachedKind::Index,
                    parent: "ev_n".into(),
                    name: Some("arch_n".into()),
                },
                pbps_model::DetachedName {
                    kind: pbps_model::DetachedKind::Check,
                    parent: "ev_ck".into(),
                    name: Some("ev_ck".into()),
                },
            ],
            shape: Box::default(),
        });
        assert_eq!(
            super::describe(&detach),
            "~ detach table app.p1 from app.ev, keeping its rows, with 1 name(s) of its own"
        );
        let attach = Change::Partition(PartitionChange::AttachPartition {
            uid: "t_aaaaaa".parse().unwrap(),
            table: "app.t".parse().unwrap(),
            parent: "app.ev".parse().unwrap(),
            bound: pbps_model::PartitionBound::Default,
            key: Vec::new(),
            shape: Box::default(),
            rehearsal: None,
        });
        assert_eq!(
            super::describe(&attach),
            "~ attach table app.t to app.ev as its default partition, keeping its rows"
        );
        let ranged = Change::Partition(PartitionChange::AttachPartition {
            uid: "t_aaaaaa".parse().unwrap(),
            table: "app.t".parse().unwrap(),
            parent: "app.ev".parse().unwrap(),
            bound: pbps_model::PartitionBound::Range {
                from: vec![pbps_model::BoundDatum::Value("1".into())],
                to: vec![pbps_model::BoundDatum::Value("2".into())],
            },
            key: Vec::new(),
            shape: Box::default(),
            rehearsal: None,
        });
        assert_eq!(
            super::describe(&ranged),
            "~ attach table app.t to app.ev as a partition, keeping its rows"
        );
        // What a recorded rehearsal leaves standing is said, so the approver
        // sees it (#1671).
        let mut kept = ranged;
        if let Change::Partition(PartitionChange::AttachPartition { rehearsal, .. }) = &mut kept {
            *rehearsal = Some(Box::new(pbps_model::adoption::AttachRehearsal {
                parent: Vec::new(),
                table: Vec::new(),
                kept: [("t_m".into(), "ev_m".into()), ("t_n".into(), "ev_n".into())].into(),
            }));
        }
        assert_eq!(
            super::describe(&kept),
            "~ attach table app.t to app.ev as a partition, keeping its rows, and its index t_m \
             as the copy of ev_m, and its index t_n as the copy of ev_n"
        );
    }

    fn addition_of(record: Option<pbps_model::adoption::AdditionRehearsal>) -> pbps_model::Change {
        Change::Index(IndexChange::AddIndex {
            table: "app.p".parse().unwrap(),
            name: "p_idx".into(),
            index: Box::new(pbps_model::Index {
                columns: vec![pbps_model::IndexColumn::column("n")],
                include: Vec::new(),
                unique: false,
                filter: None,
                method: Default::default(),
                storage_parameters: Default::default(),
                filegroup: None,
            }),
            clustered: false,
            rehearsal: record.map(Box::new),
        })
    }

    /// The reason is the plan's, carried on the step: an ordinary drop has none
    /// to say (DEC-1671.3).
    #[test]
    fn a_loose_drop_says_why_on_its_line_and_an_ordinary_one_says_nothing() {
        use pbps_model::adoption::Remark;
        let drop = || {
            pbps_model::PlannedChange::new(Change::Index(IndexChange::DropIndex {
                table: "app.c".parse().unwrap(),
                name: "c_idx".into(),
            }))
        };
        let said = |remarks: Vec<Remark>| {
            let mut planned = drop();
            planned.remarks = remarks;
            super::changes(&ChangeSet {
                changes: vec![planned],
            })
        };
        let ordinary = said(Vec::new());
        assert!(
            ordinary.contains("- index c_idx  [destructive]\n"),
            "{ordinary}"
        );
        assert!(!ordinary.contains("may take"), "{ordinary}");
        assert!(!ordinary.contains("rehearsed"), "{ordinary}");
        let loose = |by: &[&str], exclusions, new, again, resolver_could_keep| Remark::Loose {
            by: by.iter().map(|n| (*n).into()).collect(),
            exclusions,
            new,
            again,
            resolver_could_keep,
        };
        for (remark, line) in [
            (
                loose(&["p_idx"], false, true, true, true),
                "- index c_idx, built again: the parent's new index p_idx may take it (a resolver \
                 can keep it)  [destructive]",
            ),
            (
                loose(&["p_idx"], false, false, true, false),
                "- index c_idx, built again: the parent's index p_idx may take it  [destructive]",
            ),
            (
                loose(&["p_a", "p_b"], false, false, false, true),
                "- index c_idx, since the parent's index p_a or p_b may take it (a resolver can \
                 keep it)  [destructive]",
            ),
            (
                loose(&["p_x"], true, true, true, false),
                "- index c_idx, built again: the parent's new exclusion constraint p_x may take \
                 it  [destructive]",
            ),
        ] {
            let text = said(vec![remark]);
            assert!(text.contains(&format!("{line}\n")), "{line}: {text}");
        }
    }

    #[test]
    fn a_skipped_rehearsal_is_said_in_one_line_under_the_step() {
        use pbps_model::adoption::{Remark, Skipped};
        let said = |remarks: Vec<Remark>| {
            let mut planned = pbps_model::PlannedChange::new(addition_of(None));
            planned.remarks = remarks;
            super::changes(&ChangeSet {
                changes: vec![planned],
            })
        };
        let skipped = |partitions: &[&str], why| Remark::NotRehearsed {
            partitions: partitions.iter().map(|t| t.parse().unwrap()).collect(),
            why,
        };
        let on = said(vec![skipped(&["app.c1", "app.c2"], Skipped::ParentColumns)]);
        assert!(
            on.contains(
                "\n      not rehearsed on app.c1, app.c2: this plan also changes the parent's \
                 columns\n"
            ),
            "{on}"
        );
        let attach = said(vec![skipped(&[], Skipped::Scratch)]);
        assert!(
            attach.contains("\n      not rehearsed: the resolver's scratch could not run it\n"),
            "{attach}"
        );
        // Each reason has its own words, on one line.
        let reasons = [
            Skipped::ParentColumns,
            Skipped::Unsettles,
            Skipped::InvalidIndex,
            Skipped::OwnParameters,
            Skipped::Scratch,
        ];
        let words: std::collections::BTreeSet<_> = reasons.iter().map(|why| why.why()).collect();
        assert_eq!(words.len(), reasons.len());
        for why in reasons {
            assert!(!why.why().contains('\n'), "{why:?}");
            let line = format!("not rehearsed on app.c1: {}\n", why.why());
            let one = said(vec![skipped(&["app.c1"], why)]);
            assert!(one.contains(&line), "{why:?}: {one}");
        }
        // With nothing skipped, nothing is said of a rehearsal.
        let none = said(Vec::new());
        assert!(!none.contains("rehearsed"), "{none}");
    }

    #[test]
    fn a_parents_addition_says_what_it_keeps_of_its_partitions() {
        use pbps_model::adoption::{AdditionRehearsal, PartitionOwns};
        assert_eq!(super::describe(&addition_of(None)), "+ index p_idx");
        let record = AdditionRehearsal {
            partitions: vec![PartitionOwns {
                table: "app.c".parse().unwrap(),
                own: Vec::new(),
                adopted: ["c_old".into()].into(),
                beside: ["c_a".into()].into(),
            }],
        };
        assert_eq!(
            super::describe(&addition_of(Some(record.clone()))),
            "+ index p_idx, keeping app.c's index c_old as the copy, leaving app.c's index c_a \
             beside the copy"
        );
        let exclusion = Change::Constraint(ConstraintChange::SetExclusion {
            table: "app.p".parse().unwrap(),
            name: "p_x".into(),
            from: None,
            to: Some(Box::new(pbps_model::ExclusionConstraint {
                method: Default::default(),
                keys: Vec::new(),
                include: Vec::new(),
                filter: None,
                storage_parameters: Default::default(),
                timing: pbps_model::ExclusionTiming::Immediate,
            })),
            rehearsal: Some(Box::new(record)),
        });
        assert_eq!(
            super::describe(&exclusion),
            "+ exclusion constraint p_x, keeping app.c's exclusion constraint c_old as the copy, \
             leaving app.c's exclusion constraint c_a beside the copy"
        );
    }

    #[test]
    fn intent_reports_describe_the_operation_without_inventing_its_source() {
        use pbps_model::Intent;
        let cases = [
            (
                Intent::RenameTable {
                    from: "dbo.old".parse().unwrap(),
                    to: "dbo.new".parse().unwrap(),
                },
                "rename table dbo.old -> dbo.new",
            ),
            (
                Intent::RenameColumn {
                    table: "dbo.t".parse().unwrap(),
                    from: "old".into(),
                    to: "new".into(),
                },
                "rename column dbo.t.old -> dbo.t.new",
            ),
            (
                Intent::RenameRole {
                    from: "old".into(),
                    to: "new".into(),
                },
                "rename role old -> new",
            ),
            (
                Intent::DropTable {
                    table: "dbo.t".parse().unwrap(),
                    reason: "retired".parse().unwrap(),
                },
                "drop table dbo.t (reason: retired)",
            ),
            (
                Intent::DropColumn {
                    column: "dbo.t.old".parse().unwrap(),
                    reason: "retired".parse().unwrap(),
                },
                "drop column dbo.t.old (reason: retired)",
            ),
            (
                Intent::DropRole {
                    role: "old".into(),
                    reason: "retired".parse().unwrap(),
                },
                "drop role old (reason: retired)",
            ),
        ];
        for (intent, expected) in cases {
            assert_eq!(super::intent(&intent), expected);
            let blocker = pbps_diff::Blocker::UnusedIntent { intent };
            let text = super::blockers(std::slice::from_ref(&blocker));
            assert!(text.contains(expected), "{text}");
            assert!(!text.contains("renamed_from"), "{text}");
            for source in ["annotation", "command", "prompt answer"] {
                assert!(text.contains(source), "{text}");
            }
            let finding = super::blocker_finding(&blocker);
            assert_eq!(finding.id, "identity.unused-intent");
            assert!(finding.remedy.unwrap().contains("retry"));
        }
    }

    #[test]
    fn a_prompt_answer_is_reported_as_an_operation_and_can_be_corrected() {
        let answers = crate::prompt::ask_from(
            &[pbps_diff::Blocker::AmbiguousColumns {
                table: "dbo.t".parse().unwrap(),
                disappeared: vec!["old".into()],
                appeared: vec!["new".into()],
            }],
            std::io::Cursor::new("1\n"),
        )
        .unwrap();
        assert_eq!(answers.len(), 1);
        let text = super::blockers(&[pbps_diff::Blocker::UnusedIntent {
            intent: answers[0].clone(),
        }]);
        assert!(
            text.contains("rename column dbo.t.old -> dbo.t.new"),
            "{text}"
        );
        assert!(!text.contains("renamed_from"), "{text}");
        assert!(text.contains("prompt answer"), "{text}");
    }
    use super::*;
    use pbps_model::ColumnChange;
    use pbps_model::GrantChange;
    use pbps_model::RoleChange;
    use pbps_model::TableChange;
    use pbps_model::TypeValueChange;
    use pbps_model::change::PlannedChange;
    use pbps_model::{GrantTarget, Permission, Uid, UidKind};

    fn uid(kind: UidKind, seed: &str) -> Uid {
        Uid::derived(kind, seed, 0)
    }

    fn set(changes: Vec<Change>) -> ChangeSet {
        ChangeSet {
            changes: changes.into_iter().map(PlannedChange::new).collect(),
        }
    }

    /// A `RenameRole` answers for its old name and the `Grant` that follows
    /// it in the same plan for the new one; counted as they come, one role
    /// read as two in the summary line and in the JSON count.
    #[test]
    fn a_renamed_role_whose_grants_also_change_is_one_role() {
        let cs = set(vec![
            Change::Role(RoleChange::RenameRole {
                uid: uid(UidKind::Role, "a"),
                from: "a".into(),
                to: "b".into(),
            }),
            Change::Permission(GrantChange::Grant {
                role: "b".into(),
                target: GrantTarget::Object("dbo.t".parse().unwrap()),
                permissions: [Permission::Select].into_iter().collect(),
            }),
        ]);
        let after = pbps_model::IdsFile {
            roles: [(uid(UidKind::Role, "a"), "b".into())].into(),
            ..Default::default()
        };
        let names = PlanNames::of(&cs.changes, &after).unwrap();
        assert_eq!(touched_roles(&names), 1);
        assert!(
            summary(&cs, &names).contains("1 role(s)"),
            "{}",
            summary(&cs, &names)
        );
    }

    /// The same shape one namespace over: `RenameTable` answers for the old
    /// name, `AddColumn` on the renamed table for the new one.
    #[test]
    fn a_renamed_table_that_also_changes_is_one_table() {
        let cs = set(vec![
            Change::Table(TableChange::RenameTable {
                uid: uid(UidKind::Table, "dbo.old"),
                from: "dbo.old".parse().unwrap(),
                to: "dbo.new".parse().unwrap(),
                defaults: Vec::new(),
            }),
            Change::Column(ColumnChange::AddColumn {
                uid: uid(UidKind::Column, "dbo.new.extra"),
                table: "dbo.new".parse().unwrap(),
                name: "extra".into(),
                column: Box::new(pbps_model::Column::new("int".parse().unwrap())),
            }),
        ]);
        let after = pbps_model::IdsFile {
            tables: [(uid(UidKind::Table, "dbo.old"), "dbo.new".parse().unwrap())].into(),
            columns: [(
                uid(UidKind::Column, "dbo.new.extra"),
                "dbo.new.extra".parse().unwrap(),
            )]
            .into(),
            ..Default::default()
        };
        let names = PlanNames::of(&cs.changes, &after).unwrap();
        assert_eq!(touched(&names), (1, 0));
        assert!(
            summary(&cs, &names).contains("1 table(s)"),
            "{}",
            summary(&cs, &names)
        );
    }

    /// Two roles that are not the two ends of one rename stay two: the
    /// collapse is by the rename's own pair, not by "a rename is present".
    #[test]
    fn a_renamed_role_and_an_unrelated_one_stay_two_roles() {
        let cs = set(vec![
            Change::Role(RoleChange::RenameRole {
                uid: uid(UidKind::Role, "a"),
                from: "a".into(),
                to: "b".into(),
            }),
            Change::Permission(GrantChange::Grant {
                role: "c".into(),
                target: GrantTarget::Schema("dbo".into()),
                permissions: [Permission::Select].into_iter().collect(),
            }),
        ]);
        let after = pbps_model::IdsFile {
            roles: [(uid(UidKind::Role, "a"), "b".into())].into(),
            ..Default::default()
        };
        let names = PlanNames::of(&cs.changes, &after).unwrap();
        assert_eq!(touched_roles(&names), 2);
        assert!(
            summary(&cs, &names).contains("2 role(s)"),
            "{}",
            summary(&cs, &names)
        );
    }

    /// A role and a table can render the same subject string: the role
    /// `app.reader` and the table `[role app].reader` both read
    /// `role app.reader`. Keyed by that string, a plan that renames the role
    /// rewrote the table's key to the rename's far end and counted the two
    /// tables as one.
    #[test]
    fn a_role_rename_does_not_merge_two_tables_that_render_like_it() {
        let cs = set(vec![
            Change::Role(RoleChange::RenameRole {
                uid: uid(UidKind::Role, "app.reader"),
                from: "app.reader".into(),
                to: "new.role".into(),
            }),
            Change::Column(ColumnChange::AddColumn {
                uid: uid(UidKind::Column, "role app.reader.extra"),
                table: "role app.reader".parse().unwrap(),
                name: "extra".into(),
                column: Box::new(pbps_model::Column::new("int".parse().unwrap())),
            }),
            Change::Column(ColumnChange::AddColumn {
                uid: uid(UidKind::Column, "role new.role.extra"),
                table: "role new.role".parse().unwrap(),
                name: "extra".into(),
                column: Box::new(pbps_model::Column::new("int".parse().unwrap())),
            }),
        ]);
        let after = pbps_model::IdsFile {
            roles: [(uid(UidKind::Role, "app.reader"), "new.role".into())].into(),
            tables: ["role app.reader", "role new.role"]
                .into_iter()
                .map(|name| (uid(UidKind::Table, name), name.parse().unwrap()))
                .collect(),
            columns: ["role app.reader.extra", "role new.role.extra"]
                .into_iter()
                .map(|name| (uid(UidKind::Column, name), name.parse().unwrap()))
                .collect(),
            ..Default::default()
        };
        let names = PlanNames::of(&cs.changes, &after).unwrap();
        assert_eq!(touched(&names), (2, 0));
        assert_eq!(touched_roles(&names), 1);
        let summary = summary(&cs, &names);
        assert!(summary.contains("2 table(s)"), "{summary}");
        assert!(summary.contains("1 role(s)"), "{summary}");
    }

    #[test]
    fn a_table_and_role_renamed_twice_are_each_counted_once() {
        let table = uid(UidKind::Table, "a");
        let role = uid(UidKind::Role, "a");
        let cs = set(vec![
            Change::Table(TableChange::RenameTable {
                uid: table.clone(),
                from: "app.a".parse().unwrap(),
                to: "app.tmp".parse().unwrap(),
                defaults: vec![],
            }),
            Change::Table(TableChange::RenameTable {
                uid: table.clone(),
                from: "app.tmp".parse().unwrap(),
                to: "app.b".parse().unwrap(),
                defaults: vec![],
            }),
            Change::Role(RoleChange::RenameRole {
                uid: role.clone(),
                from: "a".into(),
                to: "tmp".into(),
            }),
            Change::Role(RoleChange::RenameRole {
                uid: role.clone(),
                from: "tmp".into(),
                to: "b".into(),
            }),
        ]);
        let after = pbps_model::IdsFile {
            tables: [(table, "app.b".parse().unwrap())].into(),
            roles: [(role, "b".into())].into(),
            ..Default::default()
        };
        let names = PlanNames::of(&cs.changes, &after).unwrap();
        assert_eq!(touched(&names), (1, 0));
        assert_eq!(touched_roles(&names), 1);
        assert!(summary(&cs, &names).contains("1 table(s) and 1 role(s)"));
    }

    /// The placeholder is one literal argument in POSIX shells, PowerShell
    /// and `cmd`; bare, `<plan.json>` is a redirection that creates a file
    /// named after the next option the moment its input exists.
    #[test]
    fn a_placeholder_is_one_quoted_argument_and_never_a_redirection() {
        assert_eq!(placeholder("plan path"), "\"<plan path>\"");
        assert!(!has_bare_placeholder(&placeholder("approved-checksum")));
        assert!(has_bare_placeholder("--plan <plan.json>"));
        assert!(has_bare_placeholder("--checksum '<approved-checksum>'"));
        assert!(!has_bare_placeholder(
            "--plan \"<plan.json>\" --checksum \"<x>\""
        ));
        // `env_arg`'s fallback is the same spelling: a name no shell can
        // carry becomes a quoted placeholder, not a redirection.
        assert_eq!(env_arg("prod&rm"), "\"<environment>\"");
        // And every drop remedy a blocker prints carries its `--reason`
        // placeholder quoted.
        let text = one_blocker(&Blocker::DropTableNeedsReason {
            table: "dbo.t".parse().unwrap(),
        });
        assert!(text.contains("--reason \"\""), "{text}");
        assert!(!has_bare_placeholder(&text), "{text}");
    }

    /// A conflict names every intent that caused it, not just the count.
    ///
    /// The user's next act is to delete one of them from a file, and they can
    /// only do that if they are told which ones are contending. A message that
    /// said "two intents conflict" would send them to read the whole tree.
    #[test]
    fn a_rename_conflict_lists_the_intents_that_caused_it() {
        let claim = |to: &str| Intent::RenameColumn {
            table: "dbo.t".parse().unwrap(),
            from: "old".into(),
            to: to.into(),
        };
        let text = one_blocker(&Blocker::ConflictingRenameIntents {
            side: RenameSide::Source,
            name: "dbo.t.old".into(),
            intents: vec![claim("aaa"), claim("zzz")],
        });
        assert!(
            text.contains("rename column dbo.t.old -> dbo.t.aaa"),
            "{text}"
        );
        assert!(
            text.contains("rename column dbo.t.old -> dbo.t.zzz"),
            "{text}"
        );

        // And the finding splits into a message and a remedy, like every other
        // blocker: a caller reading JSON gets the same two halves the human
        // view prints.
        let f = blocker_finding(&Blocker::ConflictingRenameIntents {
            side: RenameSide::Target,
            name: "dbo.t.new".into(),
            intents: vec![claim("new"), claim("new")],
        });
        assert_eq!(f.id, "identity.conflicting-rename-intents");
        assert!(
            f.remedy.as_deref().is_some_and(|r| r.contains("keep one")),
            "{f:?}"
        );
    }

    #[test]
    fn provisional_blockers_keep_their_finding_id_and_render_the_assumption_in_human_and_json() {
        let conflict = Blocker::ConflictingRenameIntents {
            side: RenameSide::Source,
            name: "dbo.a.x".into(),
            intents: ["p", "q"]
                .map(|to| Intent::RenameColumn {
                    table: "dbo.a".parse().unwrap(),
                    from: "x".into(),
                    to: to.into(),
                })
                .to_vec(),
        };
        let ordinary = blocker_finding(&conflict);
        assert!(!ordinary.message.contains("provisional"));
        assert!(!one_blocker(&conflict).contains("if dbo.old"));
        let derived = Blocker::ProvisionalTableIdentity {
            from: "dbo.old".parse().unwrap(),
            to: "dbo.a".parse().unwrap(),
            blocker: Box::new(conflict),
        };
        let text = one_blocker(&derived);
        assert!(
            text.contains("if dbo.old -> dbo.a is what you meant"),
            "{text}"
        );
        assert!(
            text.contains("dbo.a.p") && text.contains("dbo.a.q"),
            "{text}"
        );
        let finding = blocker_finding(&derived);
        assert_eq!(finding.id, ordinary.id);
        assert_eq!(finding.remedy, ordinary.remedy);
        let json = serde_json::to_value(&finding).unwrap();
        assert_eq!(json["id"], "identity.conflicting-rename-intents");
        assert!(
            json["message"]
                .as_str()
                .unwrap()
                .contains("provisional table identity")
        );
    }

    /// Three claimants need two deletions, and the remedy has to say so.
    ///
    /// Nothing stops a third column carrying `renamed_from: old`. Told to drop
    /// "the other", a user removes one, runs again and meets the same blocker
    /// — a remedy that has to be applied twice without saying it is one that
    /// reads as not having worked.
    #[test]
    fn a_rename_conflict_asks_for_every_extra_claimant() {
        let claim = |to: &str| Intent::RenameColumn {
            table: "dbo.t".parse().unwrap(),
            from: "old".into(),
            to: to.into(),
        };
        let text = one_blocker(&Blocker::ConflictingRenameIntents {
            side: RenameSide::Source,
            name: "dbo.t.old".into(),
            intents: vec![claim("aaa"), claim("mmm"), claim("zzz")],
        });
        assert!(text.contains("3 intents"), "{text}");
        assert!(
            !text.contains("drop the other"),
            "with three claimants, dropping one leaves two: {text}"
        );
        assert!(text.contains("drop the rest"), "{text}");
    }

    /// The remedy does not say where the contradiction lives, because it does
    /// not know.
    ///
    /// One claimant can be a `renamed_from:` line and the other the
    /// `pbps rename` being run right now — `cmd_intent` appends the
    /// command-line intent to the loaded ones and resolves them together — so
    /// a remedy that says "edit the declarations" is advice to delete the
    /// annotation that is right, which turns the next plan into an ambiguity.
    #[test]
    fn a_rename_conflict_does_not_claim_both_claimants_are_in_the_files() {
        let claim = |to: &str| Intent::RenameColumn {
            table: "dbo.t".parse().unwrap(),
            from: "old".into(),
            to: to.into(),
        };
        let text = one_blocker(&Blocker::ConflictingRenameIntents {
            side: RenameSide::Source,
            name: "dbo.t.old".into(),
            intents: vec![claim("aaa"), claim("zzz")],
        });
        assert!(
            !text.contains("edit the declarations"),
            "the remedy must not assume both claimants are annotations: {text}"
        );
        assert!(text.contains("pbps rename"), "{text}");
        assert!(text.contains("renamed_from"), "{text}");
    }

    /// A text search rename across schemas or kinds says the engine keeps both rather than
    /// calling it a typo (DEC-2728.5). Negative: a search rename in one schema and kind that
    /// matches nothing keeps the generic wording.
    #[test]
    fn a_search_rename_across_schemas_or_kinds_says_why_it_is_no_rename() {
        let unused = |from: &str, to: &str| {
            one_blocker(&Blocker::UnusedIntent {
                intent: Intent::RenameSearch {
                    from: from.parse().unwrap(),
                    to: to.parse().unwrap(),
                },
            })
        };
        for (from, to) in [
            ("dictionary app.old", "dictionary other.new"),
            ("config app.old", "dictionary app.new"),
        ] {
            let text = unused(from, to);
            assert!(
                text.contains("a text search rename keeps its kind and its schema"),
                "{text}"
            );
            assert!(!text.contains("likely a typo"), "{text}");
        }
        let text = unused("dictionary app.old", "dictionary app.new");
        assert!(text.contains("likely a typo"), "{text}");
    }

    /// An occupied rename target gets a precise finding rather than the
    /// generic unused-intent wording, and the target is named for the user.
    #[test]
    fn a_rename_target_collision_names_the_declared_target() {
        let blocker = Blocker::RenameTargetExists {
            target: "dbo.customer.full_name".into(),
        };
        let text = one_blocker(&blocker);
        assert!(
            text.contains("rename target dbo.customer.full_name"),
            "{text}"
        );
        assert!(
            text.contains("already exists in the declarations"),
            "{text}"
        );
        assert!(text.contains("keep the existing declaration"), "{text}");
        assert!(
            text.contains("remove or correct the `renamed_from:` annotation or rename intent"),
            "{text}"
        );
        assert!(text.contains("reuse that name for the source"), "{text}");
        // And the source the keep branch may leave behind (#554), unless
        // another rename already accounts for it.
        assert!(
            text.contains(
                "unless another rename or a recorded drop already accounts for the source, decide what becomes of it"
            ),
            "{text}"
        );
        for choice in [
            "declare it again",
            "record its drop with a reason",
            "rename it to a name nothing holds",
        ] {
            assert!(text.contains(choice), "{choice}: {text}");
        }
        assert!(
            text.contains("free the occupied target in an earlier revision"),
            "{text}"
        );
        assert!(!text.contains("remove the existing declaration"), "{text}");

        let finding = blocker_finding(&blocker);
        assert_eq!(finding.id, "identity.rename-target-exists");
        assert!(
            finding.message.contains("dbo.customer.full_name"),
            "{finding:?}"
        );
        assert!(!finding.message.contains("likely a typo"), "{finding:?}");
    }

    #[test]
    fn a_rename_target_collision_keeps_guidance_in_the_remedy() {
        for target in ["dbo.customer", "dbo.customer.full_name", "reader"] {
            let finding = blocker_finding(&Blocker::RenameTargetExists {
                target: target.into(),
            });
            assert_eq!(finding.id, "identity.rename-target-exists");
            assert_eq!(
                finding.message,
                format!("rename target {target} already exists in the declarations")
            );
            let remedy = finding
                .remedy
                .as_deref()
                .expect("occupied-target guidance must have a dedicated remedy");
            assert!(!remedy.is_empty());
            assert!(!remedy.contains("already exists in the declarations"));
        }
    }

    /// Only the restore step is printed: adopting the database's identities
    /// instead is pointed at the documentation, with no command to run. The
    /// printed command is refused as it stands when pasted unfinished (SPEC
    /// §6.4).
    #[test]
    fn the_identity_remedy_prints_only_the_restore_step() {
        let remedy = identity_remedy();
        for part in [
            "Restore the recorded identity files from git history",
            "then plan again",
            "`pbps state show \"<id>\" --env \"<name>\"`",
            "Adopting the database's identities instead is not a single safe step",
            "SPEC 7.1 and DEC-1818.1",
        ] {
            assert_eq!(remedy.matches(part).count(), 1, "{part}: {remedy}");
        }
        // No command that writes, and no intent: none answers this refusal.
        for command in ["pbps pull", "pbps baseline", "pbps drop", "pbps rename"] {
            assert!(!remedy.contains(command), "{command}: {remedy}");
        }
        assert!(!has_bare_placeholder(&remedy), "{remedy}");
        assert!(!remedy.contains("..."), "{remedy}");
    }

    /// A replaced identity has its own finding and the identity remedy; it
    /// asks for no drop and no intent batch (DEC-1818.1).
    #[test]
    fn a_replaced_identity_offers_the_identity_remedy_and_no_intent() {
        let replaced = Blocker::IdentityReplaced {
            kind: pbps_model::UidKind::Table,
            name: "table app.t".into(),
        };
        let finding = blocker_finding(&replaced);
        assert_eq!(finding.id, "identity.replaced");
        assert!(
            finding
                .message
                .starts_with("table app.t: the baseline records it under one identity"),
            "{}",
            finding.message
        );
        assert_eq!(finding.remedy, Some(identity_remedy()));
        let json =
            serde_json::to_value(blocker_findings(&[replaced.clone(), replaced.clone()])).unwrap();
        let ids: Vec<_> = json
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, ["identity.replaced", "identity.replaced"]);
        let human = blockers(std::slice::from_ref(&replaced));
        assert!(
            !human.contains("pbps drop") && !human.contains("pbps intent"),
            "{human}"
        );

        // Beside other decisions it neither joins their batch nor prevents it.
        let drop = |role: &str| Blocker::DropRoleNeedsReason { role: role.into() };
        let batch = batch_remedy(&[replaced, drop("one"), drop("two")], &[]).unwrap();
        assert!(
            batch.contains("--drop-role one") && !batch.contains("app.t"),
            "{batch}"
        );
    }

    /// A column pbps cannot mint an identity for (issue #108) must name the
    /// column and the table, not just count as one more blocker — this is the
    /// one blocker `pull` can hit on an otherwise empty identity file, so its
    /// text is the only thing standing between the user and a bare "1
    /// blocker(s)".
    #[test]
    fn an_unrepresentable_column_names_the_table_and_the_part() {
        let blocker = Blocker::UnrepresentableName {
            what: "column",
            part: "a.b".into(),
            table: Some("dbo.customer".parse().unwrap()),
        };
        let text = one_blocker(&blocker);
        assert!(text.contains("dbo.customer"), "{text}");
        assert!(text.contains("`a.b`"), "{text}");

        let finding = blocker_finding(&blocker);
        assert_eq!(finding.id, "identity.unrepresentable-name");
        assert!(finding.message.contains("a.b"), "{finding:?}");
    }

    /// A recorded table the pull left out exists: its blocker says so with the reason, offers no
    /// drop, and says nothing of how to retry: that depends on the reason and on the command the
    /// user ran, and a sentence wrong on one path is worse than none (DEC-3498.2). **Negative**:
    /// no flag, command or instruction appears.
    #[test]
    fn a_left_out_table_is_said_to_exist_and_is_not_offered_a_drop() {
        let blocker = Blocker::MissingTable {
            name: "app.t".parse().unwrap(),
            unrepresentable: "column `b` is of the type `app.d_bit`, which was left out".into(),
        };
        let finding = blocker_finding(&blocker);
        assert_eq!(finding.id, "identity.missing-table");
        assert!(
            finding
                .message
                .contains("table `app.t` exists in the database")
        );
        assert!(finding.message.contains("app.d_bit"), "{finding:?}");
        assert!(!finding.message.contains("drop"), "{finding:?}");
        for recipe in [
            "--force",
            "--extension",
            "--partitions-external",
            "same pull",
            "pull again",
            "remove what",
            "Declare it",
        ] {
            assert!(!finding.message.contains(recipe), "{recipe}: {finding:?}");
        }
        assert!(finding.remedy.is_none());
    }

    #[test]
    fn missing_type_diagnostics_distinguish_absence_from_unrepresentability() {
        for detail in [None, Some("domain base app._mood is unsupported".into())] {
            let blocker = Blocker::MissingType {
                name: "app.mood".parse().unwrap(),
                unrepresentable: detail.clone(),
            };
            let finding = blocker_finding(&blocker);
            assert_eq!(finding.id, "identity.missing-type");
            assert!(finding.message.contains("app.mood"), "{finding:?}");
            // An absence still says pull cannot record a drop; an object that exists says
            // so and speaks of no drop (DEC-3498.2).
            assert_eq!(
                finding.message.contains("pull cannot record a drop"),
                detail.is_none()
            );
            assert_eq!(finding.message.contains("is absent"), detail.is_none());
            assert_eq!(
                finding.message.contains("exists in the database"),
                detail.is_some()
            );
            if let Some(detail) = detail {
                assert!(finding.message.contains(&detail));
            }
            assert!(finding.remedy.is_none());
            assert!(!blockers(&[blocker]).contains("pbps drop"));
        }
    }

    /// The table-level case must not claim to be about a column.
    #[test]
    fn an_unrepresentable_table_name_does_not_mention_a_column() {
        let blocker = Blocker::UnrepresentableName {
            what: "table",
            part: "a.b".into(),
            table: None,
        };
        let text = one_blocker(&blocker);
        assert!(text.contains("table `a.b`"), "{text}");
        // The general "schema, table and column" explanation of the
        // separator is fine here; claiming *this* name is a column is not.
        assert!(!text.contains("mint an identity for this column"), "{text}");
    }

    #[test]
    fn type_descriptions_show_each_type_once_in_every_format() {
        use pbps_model::{ColumnType, TypeRef};
        let raw = ColumnType::reference(TypeRef::new("app", "type\n\\\u{1b}\"名前").unwrap());
        let visible = ColumnType::reference(TypeRef::new("app", r#"type\n\\\u{1b}"名前"#).unwrap());
        let raw_text = "app.\"type\n\\\u{1b}\"\"名前\"";
        let visible_text = r#"app."type\n\\\u{1b}""名前""#;
        let change = Change::Column(ColumnChange::AlterColumnType {
            uid: "c_aaaaaa".parse().unwrap(),
            column: TableName::new("app", "t").column("v"),
            from: raw,
            to: visible,
            from_nullable: true,
            to_nullable: true,
            from_collation: None,
            to_collation: None,
            through_external_partitions: false,
            using: None,
        });
        assert_eq!(
            describe(&change),
            format!(
                "~ v type {} -> {}",
                Escaped(raw_text),
                Escaped(visible_text)
            )
        );
        assert_ne!(describe(&change), Escaped(&describe(&change)).to_string());
    }

    #[test]
    fn merged_type_lifecycle_descriptions_show_names_once_and_keep_raw_identities() {
        use pbps_model::TypeChange;
        use pbps_model::{Change, ManagedType, TypeRef};
        for (name, shown) in [
            (
                "type\n\u{1b}[31m\u{202e}",
                r#"app."type\n\u{1b}[31m\u{202e}""#,
            ),
            (
                r"type\n\u{1b}[31m\u{202e}",
                r#"app."type\\n\\u{1b}[31m\\u{202e}""#,
            ),
            ("名前_ünï", "app.\"名前_ünï\""),
            ("ordinary", "app.ordinary"),
        ] {
            let from = TypeRef::new("app", name).unwrap();
            for definition in [
                ManagedType::Enum {
                    values: vec!["ok".into()],
                },
                ManagedType::Domain {
                    base: "integer".parse().unwrap(),
                    not_null: false,
                    default: None,
                    checks: Default::default(),
                    collation: None,
                },
            ] {
                let uid: pbps_model::Uid = "y_aaaaaa".parse().unwrap();
                let to = TypeRef::new("other", name).unwrap();
                let target_shown = shown.replacen("app.", "other.", 1);
                for (change, expected, key) in [
                    (
                        Change::Type(TypeChange::CreateType {
                            uid: uid.clone(),
                            name: from.clone(),
                            definition: Box::new(definition.clone()),
                        }),
                        format!("+ create {} {shown}", definition.kind()),
                        "name",
                    ),
                    (
                        Change::Type(TypeChange::DropType {
                            uid: uid.clone(),
                            name: from.clone(),
                            definition: Box::new(definition.clone()),
                        }),
                        format!("- drop {} {shown}", definition.kind()),
                        "name",
                    ),
                    (
                        Change::Type(TypeChange::RenameType {
                            uid,
                            from: from.clone(),
                            to,
                            definition: Box::new(definition.clone()),
                        }),
                        format!("~ rename type {shown} -> {target_shown}"),
                        "from",
                    ),
                ] {
                    assert_eq!(super::describe(&change), expected);
                    assert_eq!(
                        serde_json::to_value(&change).unwrap()[key],
                        serde_json::to_value(&from).unwrap()
                    );
                    assert_eq!(from.name(), name);
                }
            }
        }
    }

    #[test]
    fn pending_rebuild_descriptions_show_subjects_once_and_keep_raw_identities() {
        use pbps_model::*;
        for (name, shown) in [
            ("table\n\u{1b}[31m\u{202e}", r"table\n\u{1b}[31m\u{202e}"),
            (
                r"table\n\u{1b}[31m\u{202e}",
                r"table\\n\\u{1b}[31m\\u{202e}",
            ),
            ("名前_ünï", "名前_ünï"),
            ("ordinary", "ordinary"),
        ] {
            let table = TableName::new("app", name);
            let relation = RebuildRelation {
                uid: "t_aaaaaa".parse().unwrap(),
                name: table.clone(),
            };
            let identities = RebuildIdentities {
                tables: Default::default(),
                columns: Default::default(),
            };
            for change in [
                Change::Partition(PartitionChange::RebuildPartitionedTable(Box::new(
                    RebuildPartitionedTable {
                        earlier: Vec::new(),
                        table: table.clone(),
                        before: Default::default(),
                        after: Default::default(),
                        intent: Rebuild {
                            source: identities.clone(),
                            replacement: identities,
                            replacement_root: "t_aaaaaa".parse().unwrap(),
                            continues: Default::default(),
                            target_checksum: "not an execution fixture".into(),
                            max_rows: 0,
                            allowed_at: "2026-10-24T00:00:00Z".into(),
                            reason: "planned rewrite".parse().unwrap(),
                            operator: "operator".into(),
                            types: Default::default(),
                            conversions: Default::default(),
                            exclusions: Default::default(),
                        },
                    },
                ))),
                Change::Partition(PartitionChange::CopyTableRows(Box::new(CopyTableRows {
                    source: relation.clone(),
                    target: relation.clone(),
                    columns: Vec::new(),
                    source_partitions: Vec::new(),
                    target_partitions: Vec::new(),
                    max_rows: 0,
                }))),
                Change::Partition(PartitionChange::AnalyzeTableTree(Box::new(
                    AnalyzeTableTree {
                        parent: relation,
                        partitions: Vec::new(),
                    },
                ))),
            ] {
                let (operation, _) = change.pending_rebuild().unwrap();
                assert_eq!(
                    super::describe(&change),
                    format!("pending blocking rewrite: {operation} for app.{shown} (unavailable)")
                );
                let unchecked = pbps_dialect::Unchecked::for_change(&change, r"tool text \x");
                assert_eq!(unchecked.description, format!("app.{shown}"));
                assert_eq!(unchecked.reason, r"tool text \x");
                assert_eq!(change.subject(), format!("app.{name}"));
                assert_eq!(change.table(), Some(&table));
            }
        }
    }
}

#[cfg(test)]
mod connected_check_tests {
    use super::connected_checks;
    use crate::engine::ConnectedCheck;

    fn row(name: &'static str, engine: &'static str, status: &'static str) -> ConnectedCheck {
        ConnectedCheck {
            name,
            engine,
            status,
            message: format!("{name} said {status}"),
        }
    }

    #[test]
    fn rows_that_do_not_apply_are_counted_on_one_line_and_the_rest_keep_theirs() {
        let rows = [
            row("permission_support", "SQLite", "not_applicable"),
            row("module_dependents", "SQLite", "passed"),
            row("generation_support", "SQLite", "not_applicable"),
            row("owned_targets", "SQLite", "not_applicable"),
        ];
        assert_eq!(
            connected_checks(&rows),
            "3 connected checks do not apply to this plan on SQLite \
             (`--format json` lists each)\n\
             module_dependents: module_dependents said passed\n"
        );
    }

    #[test]
    fn a_check_that_could_not_run_keeps_its_own_line() {
        let rows = [
            row("edition", "SQL Server", "unavailable"),
            row("operational_cost", "SQL Server", "not_attempted"),
        ];
        assert_eq!(
            connected_checks(&rows),
            "edition: edition said unavailable\n\
             operational_cost: operational_cost said not_attempted\n"
        );
    }

    #[test]
    fn a_row_that_turns_from_not_applying_to_unavailable_leaves_the_count_and_shows_its_line() {
        let mut rows = vec![
            row("permission_support", "SQLite", "not_applicable"),
            row("generation_support", "SQLite", "not_applicable"),
        ];
        let before = connected_checks(&rows);
        assert!(before.starts_with("2 connected checks"), "{before}");
        assert!(!before.contains("generation_support"), "{before}");
        rows[1] = row("generation_support", "SQLite", "unavailable");
        let after = connected_checks(&rows);
        assert_eq!(
            after,
            "1 connected check does not apply to this plan on SQLite \
             (`--format json` lists each)\n\
             generation_support: generation_support said unavailable\n"
        );
    }

    #[test]
    fn the_count_stands_where_the_first_folded_row_stood() {
        let rows = [
            row("permission_support", "SQLite", "passed"),
            row("drop_blockers", "SQLite", "not_applicable"),
            row("module_dependents", "SQLite", "passed"),
            row("logical_slots", "SQLite", "not_applicable"),
        ];
        let shown = connected_checks(&rows);
        let lines: Vec<&str> = shown.lines().collect();
        assert_eq!(lines.len(), 3, "{shown}");
        assert!(lines[0].starts_with("permission_support: "), "{shown}");
        assert!(
            lines[1].starts_with("2 connected checks do not apply"),
            "{shown}"
        );
        assert!(lines[2].starts_with("module_dependents: "), "{shown}");
    }

    #[test]
    fn each_engine_gets_its_own_count_and_no_rows_print_nothing() {
        assert_eq!(connected_checks(&[]), "");
        let rows = [
            row("logical_slots", "PostgreSQL", "not_applicable"),
            row("permission_support", "SQL Server", "not_applicable"),
            row("owned_targets", "SQL Server", "not_applicable"),
        ];
        let shown = connected_checks(&rows);
        assert_eq!(shown.lines().count(), 2, "{shown}");
        assert!(
            shown.starts_with("1 connected check does not apply to this plan on PostgreSQL"),
            "{shown}"
        );
        assert!(
            shown.contains("2 connected checks do not apply to this plan on SQL Server"),
            "{shown}"
        );
    }
}

#[cfg(test)]
mod offline_base_tests {
    use super::*;
    use pbps_model::RoleChange;

    #[test]
    fn offline_no_change_text_names_and_escapes_its_comparison() {
        let cs = ChangeSet::default();
        let ids = pbps_model::IdsFile::default();
        let names = PlanNames::of(&cs.changes, &ids).unwrap();
        for revision in ["HEAD", "release\nforged\u{1b}[31m"] {
            let text = offline_plan(&cs, &names, Some((revision, "1234567890abcdef")), "unused");
            assert!(
                text.starts_with(&format!(
                    "No changes against {} (1234567).",
                    Escaped(revision)
                )),
                "{text}"
            );
            assert_eq!(text.lines().count(), 2, "{text}");
            assert!(!text.contains('\u{1b}'));
            for needed in [
                "A deployed environment may be behind",
                "--since <commit>",
                "plan --db",
                "plan --env",
            ] {
                assert!(text.contains(needed), "{needed}: {text}");
            }
        }
        let snapshot = offline_plan(&cs, &names, None, "snapshot\nfile");
        assert!(
            snapshot.starts_with("No changes against snapshot\\nfile."),
            "{snapshot}"
        );
        assert!(!snapshot.contains("HEAD"), "{snapshot}");
    }

    #[test]
    fn connected_no_change_text_and_nonempty_offline_text_keep_the_existing_formatter() {
        let ids = pbps_model::IdsFile::default();
        let cs = ChangeSet::default();
        let names = PlanNames::of(&cs.changes, &ids).unwrap();
        assert_eq!(plan(&cs, &names), "No changes.\n");

        let cs = ChangeSet {
            changes: vec![pbps_model::PlannedChange::new(Change::Role(
                RoleChange::CreateRole {
                    uid: "r_aaaaaa".parse().unwrap(),
                    name: "reader".into(),
                },
            ))],
        };
        let mut role_ids = pbps_model::IdsFile::default();
        role_ids
            .roles
            .insert("r_aaaaaa".parse().unwrap(), "reader".into());
        let names = PlanNames::of(&cs.changes, &role_ids).unwrap();
        assert_eq!(
            offline_plan(&cs, &names, Some(("HEAD", "abcdef0123")), "unused"),
            plan(&cs, &names)
        );
    }
}

#[cfg(test)]
mod search_alteration_tests {
    use super::*;
    use pbps_model::{SearchObject, SearchRef};

    fn config(mapped: &[(&str, &str)]) -> SearchObject {
        SearchObject::Config {
            parser: "pg_catalog.\"default\"".parse().unwrap(),
            mappings: mapped
                .iter()
                .map(|(alias, d)| ((*alias).to_owned(), vec![d.parse().unwrap()]))
                .collect(),
        }
    }

    fn dictionary(options: &[(&str, &str)]) -> SearchObject {
        SearchObject::Dictionary {
            template: "pg_catalog.simple".parse().unwrap(),
            options: options
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect(),
        }
    }

    fn line(name: &str, before: SearchObject, after: SearchObject, opaque: Vec<String>) -> String {
        let name: SearchRef = name.parse().unwrap();
        let uid = "s_aaaaaa".parse().unwrap();
        let (before, after) = (Box::new(before), Box::new(after));
        describe(&Change::Search(
            if name.kind == pbps_model::SearchKind::Config {
                SearchChange::AlterSearchMapping {
                    uid,
                    name,
                    before,
                    after,
                    opaque,
                }
            } else {
                SearchChange::AlterSearchDictionary {
                    uid,
                    name,
                    before,
                    after,
                    opaque,
                }
            },
        ))
    }

    /// The plan line of an alteration names the token types or options it touches, each once
    /// and in order, and the server files the new options read. Negative: a token type or
    /// option that is the same on both sides is not named.
    #[test]
    fn an_alteration_names_what_it_touches_and_not_what_it_leaves() {
        let said = line(
            "config app.docs",
            config(&[
                ("word", "app.a"),
                ("email", "pg_catalog.simple"),
                ("url", "app.a"),
            ]),
            config(&[
                ("word", "app.b"),
                ("email", "pg_catalog.simple"),
                ("int", "app.a"),
            ]),
            Vec::new(),
        );
        assert_eq!(
            said,
            "~ alter text search configuration `app.docs` (mappings: int, url, word)"
        );
        let said = line(
            "dictionary app.solo",
            dictionary(&[("accept", "false"), ("same", "x")]),
            dictionary(&[("same", "x"), ("stopwords", "english")]),
            Vec::new(),
        );
        assert_eq!(
            said,
            "~ alter text search dictionary `app.solo` (options: accept, stopwords) \
             (reads server file `english` for stopwords, which pbps does not manage)"
        );
    }

    /// An alteration with a stored dependent behind a node the catalog cannot see into says so on
    /// its plan line, naming each one (DEC-2728.3). Negative: with none, the line says nothing of it.
    #[test]
    fn an_alteration_names_the_stored_results_the_catalog_cannot_vouch_for() {
        let (was, now) = (dictionary(&[("a", "1")]), dictionary(&[("a", "2")]));
        let said = line(
            "dictionary app.solo",
            was.clone(),
            now.clone(),
            vec![
                "index app.ix (behind function app.f(text), whose body the catalog cannot read)"
                    .to_owned(),
            ],
        );
        assert_eq!(
            said,
            "~ alter text search dictionary `app.solo` (options: a) (stored results the catalog \
             cannot vouch for, because it cannot see into what they call: index app.ix (behind \
             function app.f(text), whose body the catalog cannot read))"
        );
        assert!(!line("dictionary app.solo", was, now, Vec::new()).contains("vouch"));
    }

    /// A rename's plan line names both spellings and says what it does not follow: what names
    /// the object by text is invisible to the catalog, so the line states the limit instead of
    /// guessing (DEC-2728.5). The intent and the batch flag speak the same words. Negative: a
    /// drop's line is not a rename's, and a drop intent offers no rename flag.
    #[test]
    fn a_rename_says_what_it_does_not_follow_and_the_intent_has_its_flag() {
        let change = |from: &str, to: &str, definition| {
            Change::Search(SearchChange::RenameSearch {
                uid: "s_aaaaaa".parse().unwrap(),
                from: from.parse().unwrap(),
                to: to.parse().unwrap(),
                definition: Box::new(definition),
            })
        };
        let said = describe(&change(
            "config app.old",
            "config app.new",
            config(&[("word", "app.a")]),
        ));
        assert!(
            said.starts_with(
                "~ rename config app.old -> app.new (text that names app.old is not followed"
            ),
            "{said}"
        );
        assert!(said.contains("default_text_search_config"), "{said}");
        let said = describe(&change(
            "dictionary app.old",
            "dictionary app.new",
            dictionary(&[]),
        ));
        assert!(
            said.starts_with("~ rename dictionary app.old -> app.new"),
            "{said}"
        );
        let drop = Change::Search(SearchChange::DropSearch {
            uid: "s_aaaaaa".parse().unwrap(),
            name: "config app.old".parse().unwrap(),
            definition: Box::new(config(&[])),
        });
        assert_eq!(
            describe(&drop),
            "- drop text search configuration `app.old`"
        );

        let intent_of = Intent::RenameSearch {
            from: "config app.old".parse().unwrap(),
            to: "config app.new".parse().unwrap(),
        };
        assert_eq!(
            intent(&intent_of),
            "rename text search configuration `app.old` -> text search configuration `app.new`"
        );
        assert!(
            supplied_flag(&intent_of)
                .unwrap()
                .starts_with("--rename-search ")
        );
        let drop_intent = Intent::DropSearch {
            name: "config app.old".parse().unwrap(),
            reason: "gone".parse().unwrap(),
        };
        assert!(
            !supplied_flag(&drop_intent)
                .unwrap()
                .contains("--rename-search")
        );
        // A drop's remedy points at the rename that avoids it.
        let said = blockers(&[Blocker::DropSearchNeedsReason {
            name: "config app.old".parse().unwrap(),
        }]);
        assert!(said.contains("renamed_from:"), "{said}");
    }
}

// One change of every kind, the corpus `pbps-model` keeps complete
// (`the_equivalence_corpus_covers_every_change_kind`).
#[cfg(test)]
#[path = "../../pbps-model/tests/support/part_effect_cases.rs"]
mod change_kinds;

#[cfg(test)]
mod role_of_tests {
    use super::*;
    use pbps_model::{GrantTarget, Permission, Uid, UidKind};

    /// The kinds that carry a role's name, as the corpus names them.
    const NAMING_A_ROLE: [&str; 5] = ["CreateRole", "DropRole", "RenameRole", "Grant", "Revoke"];

    /// Negative for every other kind, `PublicExecution` among them: `PUBLIC`
    /// is not a role the summary counts (ADR-0010 §5).
    #[test]
    fn only_a_role_change_or_a_roles_grant_answers_with_a_role() {
        let cases = change_kinds::cases();
        assert!(cases.iter().any(|(name, _)| name == "PublicExecution"));
        for (name, change) in cases {
            let kind = name.split('/').next().unwrap();
            assert_eq!(
                role_of(&change).is_some(),
                NAMING_A_ROLE.contains(&kind),
                "{name}"
            );
        }
    }

    /// The corpus renames a role onto its own name, which cannot tell the two
    /// ends apart; this one can.
    #[test]
    fn a_rename_answers_with_the_old_name_and_never_the_new_one() {
        let rename = Change::Role(RoleChange::RenameRole {
            uid: Uid::derived(UidKind::Role, "a", 0),
            from: "a".into(),
            to: "b".into(),
        });
        assert_eq!(role_of(&rename), Some(&"a".into()));
        assert_eq!(rename.roles().count(), 2);
    }

    #[test]
    fn a_grant_or_a_revoke_answers_with_its_grantee_whatever_the_target() {
        for target in [
            GrantTarget::Schema("app".into()),
            GrantTarget::Object("app.t".parse().unwrap()),
        ] {
            let permissions: std::collections::BTreeSet<_> = [Permission::Usage].into();
            let grant = Change::Permission(GrantChange::Grant {
                role: "reader".into(),
                target: target.clone(),
                permissions: permissions.clone(),
            });
            let revoke = Change::Permission(GrantChange::Revoke {
                role: "writer".into(),
                target,
                permissions,
            });
            assert_eq!(role_of(&grant), Some(&"reader".into()));
            assert_eq!(role_of(&revoke), Some(&"writer".into()));
        }
    }

    #[test]
    fn required_rows_describes_an_exclusive_write_lock_without_claiming_table_granularity() {
        let table_uid = Uid::derived(UidKind::Table, "t", 0);
        let mut requirements = std::collections::BTreeMap::new();
        requirements.insert(
            Uid::derived(UidKind::Column, "c", 0),
            pbps_model::DropRequirement {
                table_uid: table_uid.clone(),
                predicate: "amount IS NULL".into(),
                required_at: "2026-11-26".into(),
                operator: "ci".into(),
            },
        );
        let guard = pbps_model::DropGuard {
            table_uid,
            table: "main.t".parse().unwrap(),
            detach_from: None,
            requirements,
        };
        let lines = required_rows(&guard);
        assert_eq!(lines.len(), 1);
        assert!(
            lines[0].contains("exclusive write lock through the drop, so writers wait")
                && !lines[0].contains("exclusive table lock"),
            "{}",
            lines[0]
        );
        // Negative: an empty guard produces no requirement lines.
        let empty = pbps_model::DropGuard {
            requirements: std::collections::BTreeMap::new(),
            ..guard
        };
        assert!(required_rows(&empty).is_empty());
    }
}
