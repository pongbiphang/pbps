//! The interactive prompt of SPEC §6.3 — the third channel for identity intent.
//!
//! # What it is, and what it deliberately is not
//!
//! It is a convenience wrapper: what it produces is exactly what
//! `pbps rename` / `pbps drop` produce — one entry in the identity file, in git,
//! reviewed in the merge request. That is what still exists when production
//! deploys the rename five versions later, and it is why this channel adds no
//! new artifact of its own.
//!
//! It is **not** a way to answer faster. Similarity orders the candidates, one
//! pair at a time, and nothing here decides. SPEC §14.3 refuses any
//! `--assume-renames`: a confirmation that can be written once into a CI file or
//! a shell alias has stopped being a confirmation, and this module is the reason
//! that refusal costs the user nothing — the interactive path is where the
//! convenience belongs.
//!
//! # Why it will not prompt in CI
//!
//! [`interactive`] requires both stdin and stderr to be terminals. A pipeline
//! with a captured stdin would otherwise hang forever on a question nobody can
//! see, and a run that prompted on one machine and failed on another would make
//! the ids file depend on where `plan` happened to run.

use std::io::{IsTerminal as _, Write as _};

use pbps_diff::Blocker;
use pbps_model::{ColumnRef, Intent, TableName};

/// Whether a person is there to answer.
///
/// Both streams, not just one. stdin alone is not enough — output redirected to
/// a file means nobody sees the question; stderr alone is not enough — a
/// captured stdin means nobody can answer it.
pub fn interactive() -> bool {
    std::io::stdin().is_terminal() && std::io::stderr().is_terminal()
}

/// What the prompt says before its first question when a choice can be a rename
/// that carries its names (SPEC 6.3). Said once, because the answer changes files
/// and a prompt that did that without saying so would be a surprise.
pub const CARRY_NOTICE: &str =
    "A rename answer also updates the other places in your declarations that use the old name.";

/// Whether any choice of these blockers is a rename of a column, table or role.
///
/// Answered from the blockers, not from [`choices`]: that builds, sorts and labels
/// every pair of a disappeared and an appeared name, which `ask` then does again to
/// show them, and neither the labels nor the order tell whether a rename is offered.
/// A rename is offered where a name disappeared and another appeared, of a kind
/// whose rename carries its names ([`crate::rename_files::carries`] says which;
/// `a_rename_is_offered_exactly_where_a_choice_is_one` holds the two together).
pub fn offers_carrying_rename(blockers: &[Blocker]) -> bool {
    blockers.iter().any(|blocker| match blocker {
        Blocker::AmbiguousColumns {
            disappeared,
            appeared,
            ..
        } => !disappeared.is_empty() && !appeared.is_empty(),
        Blocker::AmbiguousTables {
            disappeared,
            appeared,
        } => !disappeared.is_empty() && !appeared.is_empty(),
        Blocker::AmbiguousRoles {
            disappeared,
            appeared,
        } => !disappeared.is_empty() && !appeared.is_empty(),
        // A type is renamed without carrying; the rest offer a drop or nothing.
        Blocker::AmbiguousTypes { .. }
        | Blocker::DropTypeNeedsReason { .. }
        | Blocker::ProvisionalTableIdentity { .. }
        | Blocker::DropColumnNeedsReason { .. }
        | Blocker::DropTableNeedsReason { .. }
        | Blocker::DropRoleNeedsReason { .. }
        | Blocker::DropExtensionNeedsReason { .. }
        | Blocker::DropSearchNeedsReason { .. }
        | Blocker::DropExclusionNeedsReason { .. }
        | Blocker::UnusedIntent { .. }
        | Blocker::ConflictingRenameIntents { .. }
        | Blocker::RenameTargetExists { .. }
        | Blocker::IdentityReplaced { .. }
        | Blocker::UnrepresentableName { .. }
        | Blocker::MissingType { .. }
        | Blocker::MissingTable { .. }
        | Blocker::MoveNotBesideDefault { .. } => false,
    })
}

/// One answer the user can pick.
#[derive(Debug, Clone, PartialEq)]
pub struct Choice {
    /// What the user reads.
    pub label: String,
    pub kind: ChoiceKind,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ChoiceKind {
    /// Complete on its own.
    Rename(Intent),
    /// A drop, once a reason has been typed. The reason is never defaulted and
    /// never suggested: it is the field an audit reads, and a default would be
    /// the answer everybody accepts.
    DropColumn(ColumnRef),
    DropTable(TableName),
    DropRole(pbps_model::RoleName),
    DropExtension(pbps_model::ObjectLocalName),
    DropSearch(pbps_model::SearchRef),
    DropExclusion(TableName, pbps_model::ObjectLocalName),
    DropType(pbps_model::TypeRef),
}

#[cfg(test)]
thread_local! {
    /// How many times [`choices`] ran on this thread, so a test can say a question
    /// is answered without building them.
    static CHOICES_BUILT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The candidates for one blocker, best first.
///
/// Pure, so the ordering can be tested without a terminal — which is the half of
/// this module that can be got wrong quietly.
pub fn choices(b: &Blocker) -> Vec<Choice> {
    #[cfg(test)]
    CHOICES_BUILT.with(|n| n.set(n.get() + 1));
    let mut out = Vec::new();
    match b {
        Blocker::AmbiguousTypes {
            disappeared,
            appeared,
        } => {
            for from in disappeared {
                for to in appeared {
                    out.push(Choice {
                        label: format!("type {} was renamed to {}", from.shown(), to.shown()),
                        kind: ChoiceKind::Rename(Intent::RenameType {
                            from: from.clone(),
                            to: to.clone(),
                        }),
                    });
                }
                out.push(Choice {
                    label: format!("type {} was dropped (you will be asked why)", from.shown()),
                    kind: ChoiceKind::DropType(from.clone()),
                });
            }
        }
        Blocker::DropTypeNeedsReason { name } => out.push(Choice {
            label: format!("type {} was dropped (you will be asked why)", name.shown()),
            kind: ChoiceKind::DropType(name.clone()),
        }),
        // A choice under a contested identity could record a decision about
        // the wrong table. Re-resolution asks it once the identity is settled.
        Blocker::ProvisionalTableIdentity { .. } => {}
        Blocker::AmbiguousColumns {
            table,
            disappeared,
            appeared,
        } => {
            let mut pairs: Vec<(&pbps_model::ColumnName, &pbps_model::ColumnName)> = disappeared
                .iter()
                .flat_map(|from| appeared.iter().map(move |to| (from, to)))
                .collect();
            // Sorted by similarity, with the names themselves as the tiebreak so
            // two equally similar candidates come out in the same order every
            // run. An unstable order here would make the prompt's numbering
            // depend on hash iteration, and "press 1" would mean different
            // things on two machines.
            pairs.sort_by(|a, b| {
                similarity(b.0.raw(), b.1.raw())
                    .total_cmp(&similarity(a.0.raw(), a.1.raw()))
                    .then_with(|| (a.0, a.1).cmp(&(b.0, b.1)))
            });
            for (from, to) in pairs {
                out.push(Choice {
                    label: format!(
                        "{from} was renamed to {to}",
                        from = from.shown(),
                        to = to.shown()
                    ),
                    kind: ChoiceKind::Rename(Intent::RenameColumn {
                        table: table.clone(),
                        from: from.clone(),
                        to: to.clone(),
                    }),
                });
            }
            for from in disappeared {
                out.push(Choice {
                    label: format!(
                        "{from} was dropped (you will be asked why)",
                        from = from.shown(),
                    ),
                    kind: ChoiceKind::DropColumn(ColumnRef {
                        table: table.clone(),
                        name: from.clone(),
                    }),
                });
            }
        }
        Blocker::AmbiguousTables {
            disappeared,
            appeared,
        } => {
            let mut pairs: Vec<(&TableName, &TableName)> = disappeared
                .iter()
                .flat_map(|from| appeared.iter().map(move |to| (from, to)))
                .collect();
            pairs.sort_by(|a, b| {
                similarity(&a.0.raw().to_string(), &a.1.raw().to_string())
                    .total_cmp(&similarity(&b.0.raw().to_string(), &b.1.raw().to_string()))
                    .reverse()
                    .then_with(|| (a.0, a.1).cmp(&(b.0, b.1)))
            });
            for (from, to) in pairs {
                out.push(Choice {
                    label: format!(
                        "table {from} was renamed to {to}",
                        from = from.shown(),
                        to = to.shown()
                    ),
                    kind: ChoiceKind::Rename(Intent::RenameTable {
                        from: from.clone(),
                        to: to.clone(),
                    }),
                });
            }
            for from in disappeared {
                out.push(Choice {
                    label: format!(
                        "table {from} was dropped (you will be asked why)",
                        from = from.shown()
                    ),
                    kind: ChoiceKind::DropTable(from.clone()),
                });
            }
        }
        Blocker::DropColumnNeedsReason { column } => out.push(Choice {
            label: format!(
                "{column} was dropped (you will be asked why)",
                column = column.shown()
            ),
            kind: ChoiceKind::DropColumn(column.clone()),
        }),
        Blocker::DropTableNeedsReason { table } => out.push(Choice {
            label: format!(
                "table {table} was dropped (you will be asked why)",
                table = table.shown()
            ),
            kind: ChoiceKind::DropTable(table.clone()),
        }),
        Blocker::AmbiguousRoles {
            disappeared,
            appeared,
        } => {
            let mut pairs: Vec<(&pbps_model::RoleName, &pbps_model::RoleName)> = disappeared
                .iter()
                .flat_map(|from| appeared.iter().map(move |to| (from, to)))
                .collect();
            pairs.sort_by(|a, b| {
                similarity(b.0.raw(), b.1.raw())
                    .total_cmp(&similarity(a.0.raw(), a.1.raw()))
                    .then_with(|| (a.0, a.1).cmp(&(b.0, b.1)))
            });
            for (from, to) in pairs {
                out.push(Choice {
                    label: format!(
                        "role {from} was renamed to {to}",
                        from = from.shown(),
                        to = to.shown(),
                    ),
                    kind: ChoiceKind::Rename(Intent::RenameRole {
                        from: from.clone(),
                        to: to.clone(),
                    }),
                });
            }
            for from in disappeared {
                out.push(Choice {
                    label: format!(
                        "role {from} was dropped (you will be asked why)",
                        from = from.shown(),
                    ),
                    kind: ChoiceKind::DropRole(from.clone()),
                });
            }
        }
        Blocker::DropRoleNeedsReason { role } => out.push(Choice {
            label: format!(
                "role {role} was dropped (you will be asked why)",
                role = role.shown(),
            ),
            kind: ChoiceKind::DropRole(role.clone()),
        }),
        Blocker::DropExtensionNeedsReason { name } => out.push(Choice {
            label: format!(
                "extension {} was dropped (you will be asked why)",
                name.shown()
            ),
            kind: ChoiceKind::DropExtension(name.clone()),
        }),
        Blocker::DropSearchNeedsReason { name } => out.push(Choice {
            label: format!("{} was dropped (you will be asked why)", name.shown()),
            kind: ChoiceKind::DropSearch(name.clone()),
        }),
        Blocker::DropExclusionNeedsReason { table, name } => out.push(Choice {
            label: format!(
                "exclusion constraint {} on {} was dropped (you will be asked why)",
                name.shown(),
                table.shown()
            ),
            kind: ChoiceKind::DropExclusion(table.clone(), name.clone()),
        }),
        // A stale or misspelled annotation. There is nothing to choose: the
        // remedy is to edit the file, and offering an option here would invite
        // the user to confirm a typo into the identity file.
        Blocker::UnusedIntent { .. } => {}
        // Nothing to choose here either, and for a sharper reason: the
        // candidates are exactly the intents the user has already written down,
        // so a prompt would ask them to pick one of their own contradictory
        // statements and then record it — turning a caught mistake into a
        // committed one. The file is where the contradiction lives and where it
        // has to be resolved.
        Blocker::ConflictingRenameIntents { .. } => {}
        // There is no safe interactive answer: the declaration already owns
        // the target, so the user must edit the declaration or choose another
        // rename target before planning again.
        Blocker::RenameTargetExists { .. } => {}
        // Nothing to choose here either: the fix is renaming the object
        // itself, outside pbps entirely (in the database, or in the
        // declaration), and there is no intent this prompt could record that
        // would let resolution proceed with a name pbps's own identity format
        // cannot carry.
        // No intent records which identity is the right one (DEC-1818.1), so
        // offering "was dropped" would record a retirement of the wrong uid.
        Blocker::IdentityReplaced { .. }
        | Blocker::UnrepresentableName { .. }
        | Blocker::MissingType { .. }
        | Blocker::MissingTable { .. }
        | Blocker::MoveNotBesideDefault { .. } => {}
    }
    out
}

/// How alike two identifiers are, in `0.0..=1.0`.
///
/// Levenshtein, normalized by the longer string. Written out rather than pulled
/// in: it is the only thing this tool needs from a string-distance crate, and
/// the tool gets audited, where a shorter dependency tree is worth more than a
/// hundred lines saved (the same trade as `civil_from_days`).
///
/// Case-insensitive, because `customerName` → `customer_name` is a rename
/// somebody actually makes, and it would otherwise rank below a coincidence.
fn similarity(a: &str, b: &str) -> f64 {
    let a: Vec<char> = a.to_ascii_lowercase().chars().collect();
    let b: Vec<char> = b.to_ascii_lowercase().chars().collect();
    if a.is_empty() && b.is_empty() {
        return 1.0;
    }
    let longest = a.len().max(b.len());

    // One row at a time: the full matrix is never needed and a wide table would
    // allocate for nothing.
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut cur = vec![0usize; b.len() + 1];
    for (i, ca) in a.iter().enumerate() {
        cur[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let cost = usize::from(ca != cb);
            cur[j + 1] = (prev[j + 1] + 1).min(cur[j] + 1).min(prev[j] + cost);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    1.0 - (prev[b.len()] as f64 / longest as f64)
}

/// Asks about every blocker, one at a time, and returns the intents chosen.
///
/// Returns `None` the moment the user declines — by choosing nothing, by
/// answering something that is not an option, or by closing stdin. A partial
/// answer is not written: the caller falls back to printing the copy-pastable
/// commands of §6.4, which is the behaviour with no TTY at all, so a user who
/// changes their mind is never left with half an identity file.
pub fn ask(blockers: &[Blocker]) -> Option<Vec<Intent>> {
    let stdin = std::io::stdin();
    ask_from(blockers, stdin.lock())
}

/// [`ask`] with the answers coming from anywhere.
///
/// Split out so the conversation can be tested without a pseudo-terminal. The
/// alternative — driving the real binary under `script` — would test the same
/// logic through a tool that behaves differently on each platform CI runs, which
/// is a way of not testing it on the platform where it breaks.
pub fn ask_from<R: std::io::BufRead>(blockers: &[Blocker], reader: R) -> Option<Vec<Intent>> {
    let mut lines = reader.lines();
    let mut intents = Vec::new();

    for b in blockers {
        let choices = choices(b);
        if choices.is_empty() {
            continue;
        }
        // To stderr throughout: stdout may be a plan somebody is piping, and a
        // question in the middle of it would corrupt the file.
        eprintln!();
        eprintln!("  {}", question(b));
        for (i, c) in choices.iter().enumerate() {
            eprintln!("    {}) {}", i + 1, c.label);
        }
        eprint!("  Which is it? [1-{}, or blank to stop] ", choices.len());
        let _ = std::io::stderr().flush();

        let answer = lines.next()?.ok()?;
        let picked = answer.trim().parse::<usize>().ok()?;
        let choice = choices.get(picked.checked_sub(1)?)?;

        intents.push(match &choice.kind {
            ChoiceKind::Rename(i) => i.clone(),
            ChoiceKind::DropColumn(column) => Intent::DropColumn {
                column: column.clone(),
                reason: reason(&mut lines, &column.shown().to_string())?,
            },
            ChoiceKind::DropTable(table) => Intent::DropTable {
                table: table.clone(),
                reason: reason(&mut lines, &table.shown().to_string())?,
            },
            ChoiceKind::DropType(name) => Intent::DropType {
                name: name.clone(),
                reason: reason(&mut lines, &format!("type {}", name.shown()))?,
            },
            ChoiceKind::DropRole(role) => Intent::DropRole {
                role: role.clone(),
                reason: reason(&mut lines, &format!("role {role}", role = role.shown(),))?,
            },
            ChoiceKind::DropExtension(name) => Intent::DropExtension {
                name: name.clone(),
                reason: reason(&mut lines, &format!("extension {}", name.shown()))?,
            },
            ChoiceKind::DropSearch(name) => Intent::DropSearch {
                name: name.clone(),
                reason: reason(&mut lines, &name.shown().to_string())?,
            },
            ChoiceKind::DropExclusion(table, name) => Intent::DropExclusion {
                table: table.clone(),
                name: name.clone(),
                reason: reason(
                    &mut lines,
                    &format!("exclusion constraint {} on {}", name.shown(), table.shown()),
                )?,
            },
        });
    }
    (!intents.is_empty()).then_some(intents)
}

/// Asks, for each type change the engine cannot make by itself, what the new
/// value is made from the old one with (`pbps convert`, DEC-2331.1).
pub fn ask_conversions(
    needed: &[pbps_diff::conversion::Needed],
) -> Option<Vec<(pbps_diff::conversion::Needed, String)>> {
    let stdin = std::io::stdin();
    ask_conversions_from(needed, stdin.lock())
}

/// [`ask_conversions`] with the answers coming from anywhere.
///
/// The example is a hint on the prompt line and is never what a blank answer
/// means: the person types the expression, or stops, and a stopped prompt
/// records nothing. An expression that could be confirmed with a keystroke is
/// the one nobody read (SPEC section 6.3).
pub fn ask_conversions_from<R: std::io::BufRead>(
    needed: &[pbps_diff::conversion::Needed],
    reader: R,
) -> Option<Vec<(pbps_diff::conversion::Needed, String)>> {
    let mut lines = reader.lines();
    let mut answers = Vec::new();
    for need in needed {
        eprintln!();
        eprintln!(
            "  {} changes from {} to {}, and the engine cannot convert it by itself",
            need.column.shown(),
            pbps_model::escape::Escaped(&need.from),
            pbps_model::escape::Escaped(&need.to),
        );
        eprint!(
            "  Which expression makes the new value? (for example `{}::{}`; blank to stop) ",
            need.column.name.shown(),
            pbps_model::escape::Escaped(&need.to),
        );
        let _ = std::io::stderr().flush();
        let answer = lines.next()?.ok()?;
        if answer.trim().is_empty() {
            return None;
        }
        answers.push((need.clone(), answer.trim().to_owned()));
    }
    (!answers.is_empty()).then_some(answers)
}

/// Asks why something is being dropped, and refuses to accept nothing.
///
/// The reason is what the tombstone shows an audit (SPEC §6.1). An empty one
/// would be the answer everyone gives, so a blank line ends the prompt rather
/// than recording a drop nobody explained.
fn reason<R: std::io::BufRead>(
    lines: &mut std::io::Lines<R>,
    what: &str,
) -> Option<pbps_model::Reason> {
    eprint!("  Why is {what} being dropped? (an audit reads this) ");
    let _ = std::io::stderr().flush();
    let answer = lines.next()?.ok()?;
    let answer = answer.trim();
    pbps_model::Reason::new(answer).ok()
}

fn question(b: &Blocker) -> String {
    match b {
        Blocker::AmbiguousTypes { .. } => {
            "Types disappeared and appeared; record their identity decisions".to_owned()
        }
        Blocker::DropTypeNeedsReason { name } => format!("type {} disappeared", name.shown()),
        Blocker::IdentityReplaced { name, .. } => format!("{name} changed identity"),
        Blocker::ProvisionalTableIdentity { from, to, blocker } => format!(
            "if {from} -> {to} is what you meant (provisional table identity): {}",
            question(blocker),
            from = from.shown(),
            to = to.shown()
        ),
        Blocker::AmbiguousColumns {
            table,
            disappeared,
            appeared,
        } => format!(
            "{table}: {} disappeared, {} is new",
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
        ),
        Blocker::AmbiguousTables {
            disappeared,
            appeared,
        } => format!(
            "table {} disappeared, {} is new",
            list(disappeared.iter().map(TableName::shown)),
            list(appeared.iter().map(TableName::shown))
        ),
        Blocker::DropColumnNeedsReason { column } => {
            format!(
                "{column} disappeared from the declarations",
                column = column.shown()
            )
        }
        Blocker::DropTableNeedsReason { table } => {
            format!(
                "table {table} disappeared from the declarations",
                table = table.shown()
            )
        }
        Blocker::AmbiguousRoles {
            disappeared,
            appeared,
        } => format!(
            "role {} disappeared, {} is new",
            list(disappeared.iter().map(pbps_model::RoleName::shown)),
            list(appeared.iter().map(pbps_model::RoleName::shown))
        ),
        Blocker::DropRoleNeedsReason { role } => {
            format!(
                "role {role} disappeared from the declarations",
                role = role.shown(),
            )
        }
        Blocker::DropExtensionNeedsReason { name } => {
            format!(
                "extension {} disappeared from the declarations",
                name.shown()
            )
        }
        Blocker::DropSearchNeedsReason { name } => {
            format!("{} disappeared from the declarations", name.shown())
        }
        Blocker::UnusedIntent { intent } => format!("{intent:?}"),
        Blocker::ConflictingRenameIntents { name, intents, .. } => {
            format!("{} rename intents claim {name}", intents.len())
        }
        Blocker::RenameTargetExists { target } => {
            format!("rename target {target} already exists in the declarations")
        }
        // Unreachable in practice (`ask_from` skips a blocker with no
        // choices before ever calling this), but the match still has to
        // cover it.
        Blocker::UnrepresentableName { what, part, table } => {
            let prefix = table
                .as_ref()
                .map(|t| format!("{t}: ", t = t.shown()))
                .unwrap_or_default();
            format!("{prefix}{what} `{part}` contains a `.`")
        }
        Blocker::DropExclusionNeedsReason { table, name } => {
            format!(
                "exclusion constraint {} disappeared from {}",
                name.shown(),
                table.shown()
            )
        }
        Blocker::MoveNotBesideDefault { table } => {
            format!(
                "{table} is not a range or list partition beside a DEFAULT",
                table = table.shown()
            )
        }
        Blocker::MissingType { name, .. } => {
            format!("type {} cannot be retired by pull", name.shown())
        }
        Blocker::MissingTable { name, .. } => {
            format!(
                "table {} was left out of the pull, not dropped",
                name.shown()
            )
        }
    }
}

fn list(v: impl IntoIterator<Item = impl std::fmt::Display>) -> String {
    v.into_iter()
        .map(|value| value.to_string())
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests {
    #[test]
    fn column_choices_rank_raw_names_and_show_each_name_once() {
        let from = pbps_model::ColumnName::from("a\nb\\c\u{200b}");
        let closer = pbps_model::ColumnName::from("a\nb\\c");
        let farther = pbps_model::ColumnName::from("\n\\c\u{200b}");
        let blocker = Blocker::AmbiguousColumns {
            table: TableName::new("app", "t"),
            disappeared: vec![from.clone()],
            appeared: vec![farther, closer.clone()],
        };
        let offered = choices(&blocker);
        assert_eq!(
            offered[0].kind,
            ChoiceKind::Rename(Intent::RenameColumn {
                table: TableName::new("app", "t"),
                from,
                to: closer,
            })
        );
        assert_eq!(offered[0].label, r"a\nb\\c\u{200b} was renamed to a\nb\\c");
        assert_eq!(
            question(&blocker),
            r"app.t: a\nb\\c\u{200b} disappeared, \n\\c\u{200b}, a\nb\\c is new"
        );
        assert_eq!(offered.len(), 3);
    }

    #[test]
    fn table_rename_similarity_uses_raw_names_while_labels_are_shown() {
        let from = TableName::new("app", "a\nb\\c\u{200b}");
        let closer = TableName::new("app", "a\nb\\c");
        let farther = TableName::new("app", "\n\\c\u{200b}");
        let offered = choices(&Blocker::AmbiguousTables {
            disappeared: vec![from.clone()],
            appeared: vec![farther, closer.clone()],
        });
        // Removing one invisible character is closer than removing two letters;
        // ranking the escaped spelling would give the long escape extra weight.
        assert_eq!(
            offered[0].kind,
            ChoiceKind::Rename(Intent::RenameTable { from, to: closer })
        );
        assert_eq!(
            offered[0].label,
            r"table app.a\nb\\c\u{200b} was renamed to app.a\nb\\c"
        );
        assert_eq!(offered.len(), 3);
    }

    use super::*;

    fn answers(script: &str) -> std::io::Cursor<Vec<u8>> {
        std::io::Cursor::new(script.as_bytes().to_vec())
    }

    fn table() -> TableName {
        "dbo.customer".parse().unwrap()
    }

    #[test]
    fn conflicted_rename_sources_are_not_offered_beside_unrelated_names() {
        use std::collections::BTreeSet;

        use pbps_model::{Column, IdsFile, Role, Schema, Table};

        let schema = |names: &[&str]| {
            let mut schema = Schema::default();
            let mut columns = Table::default();
            for name in names {
                schema
                    .tables
                    .insert(TableName::new("dbo", *name), Table::default());
                columns
                    .columns
                    .insert((*name).into(), Column::new("int".parse().unwrap()));
                schema.roles.insert((*name).into(), Role::default());
            }
            schema.tables.insert(table(), columns);
            schema
        };
        let ctx = pbps_diff::Context {
            operator: "test".into(),
            today: "2026-09-15".into(),
        };
        let intents: Vec<Intent> = ["old1", "old2"]
            .into_iter()
            .flat_map(|from| {
                [
                    Intent::RenameTable {
                        from: TableName::new("dbo", from),
                        to: TableName::new("dbo", "new"),
                    },
                    Intent::RenameColumn {
                        table: table(),
                        from: from.into(),
                        to: "new".into(),
                    },
                    Intent::RenameRole {
                        from: from.into(),
                        to: "new".into(),
                    },
                ]
            })
            .collect();
        for unrelated_source in [false, true] {
            let mut before = vec!["old1", "old2"];
            if unrelated_source {
                before.push("other");
            }
            let ids = pbps_diff::resolve(&schema(&before), &IdsFile::default(), &[], &ctx)
                .unwrap()
                .ids;
            let expected = if unrelated_source {
                vec![
                    Blocker::AmbiguousTables {
                        disappeared: vec![TableName::new("dbo", "other")],
                        appeared: vec![TableName::new("dbo", "spare")],
                    },
                    Blocker::AmbiguousColumns {
                        table: table(),
                        disappeared: vec!["other".into()],
                        appeared: vec!["spare".into()],
                    },
                    Blocker::AmbiguousRoles {
                        disappeared: vec!["other".into()],
                        appeared: vec!["spare".into()],
                    },
                ]
            } else {
                Vec::new()
            };
            for reversed in [false, true] {
                let mut ordered = intents.clone();
                if reversed {
                    ordered.reverse();
                }
                let blockers = pbps_diff::resolve(&schema(&["new", "spare"]), &ids, &ordered, &ctx)
                    .unwrap_err();
                let mut conflicts = BTreeSet::new();
                let remaining: Vec<Blocker> = blockers
                    .iter()
                    .filter_map(|blocker| {
                        if let Blocker::ConflictingRenameIntents { side, intents, .. } = blocker {
                            assert_eq!(*side, pbps_diff::RenameSide::Target);
                            conflicts.extend(intents.iter().cloned());
                            None
                        } else {
                            Some(blocker.clone())
                        }
                    })
                    .collect();
                assert_eq!(blockers.len(), 3 + expected.len(), "{blockers:?}");
                assert_eq!(conflicts, intents.iter().cloned().collect());
                assert_eq!(remaining, expected, "reversed={reversed}");
                let offered: Vec<Choice> = blockers.iter().flat_map(choices).collect();
                let expected_choices: Vec<Choice> = expected.iter().flat_map(choices).collect();
                assert_eq!(offered, expected_choices, "reversed={reversed}");
                assert_eq!(offered.len(), if unrelated_source { 6 } else { 0 });
            }
        }
    }

    /// The counterpart with the targets contested (#580): one source renamed
    /// to two names. The matching loop takes one claim, and the other target
    /// used to be offered to an unrelated disappearing object — a different
    /// one depending on which intent was written first.
    #[test]
    fn conflicted_rename_targets_are_not_offered_beside_unrelated_names() {
        use std::collections::BTreeSet;

        use pbps_model::{Column, IdsFile, Role, Schema, Table};

        let schema = |names: &[&str]| {
            let mut schema = Schema::default();
            let mut columns = Table::default();
            for name in names {
                schema
                    .tables
                    .insert(TableName::new("dbo", *name), Table::default());
                columns
                    .columns
                    .insert((*name).into(), Column::new("int".parse().unwrap()));
                schema.roles.insert((*name).into(), Role::default());
            }
            schema.tables.insert(table(), columns);
            schema
        };
        let ctx = pbps_diff::Context {
            operator: "test".into(),
            today: "2026-09-15".into(),
        };
        let intents: Vec<Intent> = ["first", "second"]
            .into_iter()
            .flat_map(|to| {
                [
                    Intent::RenameTable {
                        from: TableName::new("dbo", "old"),
                        to: TableName::new("dbo", to),
                    },
                    Intent::RenameColumn {
                        table: table(),
                        from: "old".into(),
                        to: to.into(),
                    },
                    Intent::RenameRole {
                        from: "old".into(),
                        to: to.into(),
                    },
                ]
            })
            .collect();
        let ids = pbps_diff::resolve(&schema(&["old", "other"]), &IdsFile::default(), &[], &ctx)
            .unwrap()
            .ids;
        for spare in [true, false] {
            // With an unrelated new name, `other` is still asked about, paired
            // with that name alone. Without one, it has nothing to pair with
            // and is the ordinary drop that needs a reason.
            let (after, expected) = if spare {
                (
                    vec!["first", "second", "spare"],
                    vec![
                        Blocker::AmbiguousTables {
                            disappeared: vec![TableName::new("dbo", "other")],
                            appeared: vec![TableName::new("dbo", "spare")],
                        },
                        Blocker::AmbiguousColumns {
                            table: table(),
                            disappeared: vec!["other".into()],
                            appeared: vec!["spare".into()],
                        },
                        Blocker::AmbiguousRoles {
                            disappeared: vec!["other".into()],
                            appeared: vec!["spare".into()],
                        },
                    ],
                )
            } else {
                (
                    vec!["first", "second"],
                    vec![
                        Blocker::DropTableNeedsReason {
                            table: TableName::new("dbo", "other"),
                        },
                        Blocker::DropColumnNeedsReason {
                            column: table().column("other"),
                        },
                        Blocker::DropRoleNeedsReason {
                            role: "other".into(),
                        },
                    ],
                )
            };
            for reversed in [false, true] {
                let mut ordered = intents.clone();
                if reversed {
                    ordered.reverse();
                }
                let blockers =
                    pbps_diff::resolve(&schema(&after), &ids, &ordered, &ctx).unwrap_err();
                let mut conflicts = BTreeSet::new();
                let mut remaining: Vec<Blocker> = blockers
                    .iter()
                    .filter_map(|blocker| {
                        if let Blocker::ConflictingRenameIntents { side, intents, .. } = blocker {
                            assert_eq!(*side, pbps_diff::RenameSide::Source);
                            conflicts.extend(intents.iter().cloned());
                            None
                        } else {
                            Some(blocker.clone())
                        }
                    })
                    .collect();
                remaining.sort_by_key(|b| format!("{b:?}"));
                let mut wanted = expected.clone();
                wanted.sort_by_key(|b| format!("{b:?}"));
                assert_eq!(conflicts, intents.iter().cloned().collect());
                assert_eq!(remaining, wanted, "spare={spare} reversed={reversed}");
                let offered: Vec<Choice> = blockers.iter().flat_map(choices).collect();
                let wanted_choices: Vec<Choice> = expected.iter().flat_map(choices).collect();
                assert_eq!(offered.len(), wanted_choices.len(), "{offered:?}");
                for choice in &wanted_choices {
                    assert!(offered.contains(choice), "{choice:?} in {offered:?}");
                }
            }
        }
    }

    /// No answer the prompt could record settles which identity is the right
    /// one, so a replaced identity is never asked about (DEC-1818.1).
    #[test]
    fn a_replaced_identity_is_not_a_question() {
        let replaced = Blocker::IdentityReplaced {
            kind: pbps_model::UidKind::Table,
            name: "table dbo.customer".into(),
        };
        assert!(choices(&replaced).is_empty());
        assert_eq!(
            ask_from(std::slice::from_ref(&replaced), answers("1\nreason\n")),
            None
        );
        // A drop beside it is still asked, and only the drop is answered.
        let drop = Blocker::DropRoleNeedsReason {
            role: "reader".into(),
        };
        let got = ask_from(&[replaced, drop], answers("1\nretired\n")).unwrap();
        assert!(
            matches!(got.as_slice(), [Intent::DropRole { .. }]),
            "{got:?}"
        );
    }

    #[test]
    fn provisional_questions_wait_for_identity_to_be_resolved_again() {
        let ordinary = Blocker::AmbiguousColumns {
            table: table(),
            disappeared: vec!["old".into()],
            appeared: vec!["new".into()],
        };
        assert!(!choices(&ordinary).is_empty());
        let derived = Blocker::ProvisionalTableIdentity {
            from: "dbo.previous".parse().unwrap(),
            to: table(),
            blocker: Box::new(ordinary.clone()),
        };
        assert!(choices(&derived).is_empty());
        assert_eq!(ask_from(&[derived], answers("1\n")), None);
        assert!(ask_from(&[ordinary], answers("1\n")).is_some());
    }

    #[test]
    fn identical_strings_are_completely_similar() {
        assert_eq!(similarity("a", "a"), 1.0);
        assert!(similarity("customer_name", "customer_nam") > 0.9);
        assert!(similarity("abc", "xyz") < 0.1);
    }

    /// A rename that only changes the casing convention is one people actually
    /// make, and it must not rank below a coincidence.
    #[test]
    fn casing_is_not_treated_as_a_difference() {
        assert_eq!(similarity("FullName", "fullname"), 1.0);
        assert!(similarity("customerName", "customer_name") > similarity("customerName", "id"));
    }

    /// The whole permitted use of similarity: putting the likely pair first
    /// (SPEC §14.3). It orders; it never decides.
    #[test]
    fn the_likeliest_rename_is_offered_first() {
        let b = Blocker::AmbiguousColumns {
            table: table(),
            disappeared: vec!["customer_name".into(), "zip".into()],
            appeared: vec!["postcode".into(), "full_name".into()],
        };
        let c = choices(&b);
        assert!(
            c[0].label
                .starts_with("customer_name was renamed to full_name"),
            "{:?}",
            c[0].label
        );
        // Every pairing is still offered, and every drop after them: ordering is
        // not filtering, and a candidate that was hidden would be one the user
        // cannot choose.
        assert_eq!(c.len(), 4 + 2);
        assert!(c[4].label.contains("dropped"), "{:?}", c[4].label);
    }

    /// Two candidates the metric cannot separate must still come out in one
    /// order, or "press 2" means different things on two machines.
    #[test]
    fn equally_similar_candidates_are_ordered_deterministically() {
        let b = Blocker::AmbiguousColumns {
            table: table(),
            disappeared: vec!["aa".into()],
            appeared: vec!["bb".into(), "cc".into()],
        };
        let first = choices(&b);
        let second = choices(&b);
        assert_eq!(first, second);
        assert!(first[0].label.contains("bb"), "{:?}", first[0].label);
    }

    /// The negative case: a stale annotation has no answer a prompt can take.
    /// Offering one would invite the user to confirm their own typo into the
    /// identity file, where nothing would ever question it again.
    #[test]
    fn a_stale_intent_offers_nothing_to_choose() {
        let b = Blocker::UnusedIntent {
            intent: Intent::RenameTable {
                from: table(),
                to: "dbo.nope".parse().unwrap(),
            },
        };
        assert!(choices(&b).is_empty());
    }

    /// An occupied target cannot be resolved by choosing an inferred rename or
    /// drop: the declaration has to be edited before planning again.
    #[test]
    fn an_occupied_rename_target_offers_nothing_to_choose() {
        let b = Blocker::RenameTargetExists {
            target: "dbo.customer.full_name".into(),
        };
        assert!(choices(&b).is_empty());
    }

    /// A drop reached through the prompt still needs a reason, exactly as
    /// `pbps drop --reason` does: the channel changed, the artifact did not.
    #[test]
    fn a_drop_choice_is_not_complete_without_a_reason() {
        let b = Blocker::DropColumnNeedsReason {
            column: "dbo.customer.pii".parse().unwrap(),
        };
        let c = choices(&b);
        assert_eq!(c.len(), 1);
        assert!(matches!(c[0].kind, ChoiceKind::DropColumn(_)));
    }

    /// The happy path: the offered rename becomes exactly the intent
    /// `pbps rename` would have produced. The channel changed; the artifact did
    /// not (SPEC §6.3).
    #[test]
    fn choosing_a_rename_produces_the_same_intent_as_the_command() {
        let b = Blocker::AmbiguousColumns {
            table: table(),
            disappeared: vec!["customer_name".into()],
            appeared: vec!["full_name".into()],
        };
        let got = ask_from(std::slice::from_ref(&b), answers("1\n")).unwrap();
        assert_eq!(
            got,
            vec![Intent::RenameColumn {
                table: table(),
                from: "customer_name".into(),
                to: "full_name".into(),
            }]
        );
    }

    /// A drop asks a second question and keeps the trimmed answer. Nothing
    /// here may default it; CLI arguments keep their own verbatim contract.
    #[test]
    fn choosing_a_drop_asks_why_and_keeps_the_answer() {
        let b = Blocker::DropColumnNeedsReason {
            column: "dbo.customer.pii".parse().unwrap(),
        };
        for input in ["1\nREG-2026-042\n", "1\n \tREG-2026-042\u{3000}\n"] {
            let got = ask_from(std::slice::from_ref(&b), answers(input)).unwrap();
            assert_eq!(
                got,
                vec![Intent::DropColumn {
                    column: "dbo.customer.pii".parse().unwrap(),
                    reason: "REG-2026-042".parse().unwrap(),
                }]
            );
        }
    }

    /// A package that vanished from the declarations offers one choice, a drop,
    /// asks why, never defaults the answer, and records nothing on a blank one
    /// (DEC-2447.8).
    #[test]
    fn a_vanished_package_offers_a_drop_and_asks_why() {
        let b = Blocker::DropExtensionNeedsReason {
            name: "citext".into(),
        };
        let offered = choices(&b);
        assert_eq!(offered.len(), 1);
        assert!(matches!(&offered[0].kind, ChoiceKind::DropExtension(n) if n.raw() == "citext"));
        let got = ask_from(std::slice::from_ref(&b), answers("1\nretired for good\n")).unwrap();
        assert_eq!(
            got,
            vec![Intent::DropExtension {
                name: "citext".into(),
                reason: "retired for good".parse().unwrap(),
            }]
        );
        // Negative: a blank reason, or no answer, records nothing.
        assert_eq!(ask_from(std::slice::from_ref(&b), answers("1\n\n")), None);
        assert_eq!(ask_from(std::slice::from_ref(&b), answers("")), None);
    }

    /// An exclusion constraint that vanished from a declared table offers one
    /// choice, a drop, asks why, and records nothing on a blank answer
    /// (DEC-2448.4).
    #[test]
    fn a_vanished_exclusion_offers_a_drop_and_asks_why() {
        let b = Blocker::DropExclusionNeedsReason {
            table: "app.booking".parse().unwrap(),
            name: "no_overlap".into(),
        };
        let offered = choices(&b);
        assert_eq!(offered.len(), 1);
        assert!(matches!(
            &offered[0].kind,
            ChoiceKind::DropExclusion(t, n) if t.raw().to_string() == "app.booking" && n.raw() == "no_overlap"
        ));
        let got = ask_from(std::slice::from_ref(&b), answers("1\nretired for good\n")).unwrap();
        assert_eq!(
            got,
            vec![Intent::DropExclusion {
                table: "app.booking".parse().unwrap(),
                name: "no_overlap".into(),
                reason: "retired for good".parse().unwrap(),
            }]
        );
        // Negative: a blank reason, or no answer, records nothing.
        assert_eq!(ask_from(std::slice::from_ref(&b), answers("1\n\n")), None);
        assert_eq!(ask_from(std::slice::from_ref(&b), answers("")), None);
    }

    /// The negative cases, and the important ones: every way of not answering
    /// has to record nothing at all. A partial answer written to the identity
    /// file would be a decision the user never made.
    #[test]
    fn no_answer_of_any_kind_records_anything() {
        let ambiguous = Blocker::AmbiguousColumns {
            table: table(),
            disappeared: vec!["a".into()],
            appeared: vec!["b".into()],
        };
        let drop = Blocker::DropColumnNeedsReason {
            column: "dbo.customer.pii".parse().unwrap(),
        };

        // A blank line: "I would rather think about it".
        assert!(ask_from(std::slice::from_ref(&ambiguous), answers("\n")).is_none());
        // Closed stdin, with no newline at all.
        assert!(ask_from(std::slice::from_ref(&ambiguous), answers("")).is_none());
        // Something that is not an option. Never charitably interpreted: a
        // mistyped number that resolved to "the nearest choice" would record a
        // rename nobody chose.
        assert!(ask_from(std::slice::from_ref(&ambiguous), answers("yes\n")).is_none());
        assert!(ask_from(std::slice::from_ref(&ambiguous), answers("0\n")).is_none());
        assert!(ask_from(std::slice::from_ref(&ambiguous), answers("99\n")).is_none());
        // A drop with no reason. An empty reason is the answer everyone gives,
        // so it ends the prompt instead of writing a tombstone that explains
        // nothing.
        assert!(ask_from(std::slice::from_ref(&drop), answers("1\n\n")).is_none());
        assert!(ask_from(std::slice::from_ref(&drop), answers("1\n   \n")).is_none());
        assert!(ask_from(std::slice::from_ref(&drop), answers("1\n\t\n")).is_none());
        assert!(ask_from(std::slice::from_ref(&drop), answers("1\n\u{3000}\n")).is_none());
    }

    /// Stopping half way through several questions abandons the answers already
    /// given. Writing them would leave the user with an identity file that is
    /// neither what they had nor what they were deciding on.
    #[test]
    fn stopping_part_way_abandons_the_earlier_answers() {
        let blockers = vec![
            Blocker::AmbiguousColumns {
                table: table(),
                disappeared: vec!["a".into()],
                appeared: vec!["b".into()],
            },
            Blocker::DropColumnNeedsReason {
                column: "dbo.customer.pii".parse().unwrap(),
            },
        ];
        assert!(ask_from(&blockers, answers("1\n\n")).is_none());
    }

    /// The yes/no the notice is printed on agrees with the choices themselves, for
    /// every kind of blocker, and takes none of them to say it.
    #[test]
    fn a_rename_is_offered_exactly_where_a_choice_is_one() {
        let names = |n: usize| (0..n).map(|i| format!("c{i}")).collect::<Vec<String>>();
        let columns = |d: usize, a: usize| Blocker::AmbiguousColumns {
            table: table(),
            disappeared: names(d).into_iter().map(Into::into).collect(),
            appeared: names(a)
                .into_iter()
                .map(|n| format!("n{n}").into())
                .collect(),
        };
        let tables = |d: usize, a: usize| Blocker::AmbiguousTables {
            disappeared: (0..d)
                .map(|i| TableName::new("app", format!("a{i}")))
                .collect(),
            appeared: (0..a)
                .map(|i| TableName::new("app", format!("b{i}")))
                .collect(),
        };
        let roles = |d: usize, a: usize| Blocker::AmbiguousRoles {
            disappeared: (0..d)
                .map(|i| pbps_model::RoleName::new(format!("a{i}")))
                .collect(),
            appeared: (0..a)
                .map(|i| pbps_model::RoleName::new(format!("b{i}")))
                .collect(),
        };
        let cases = [
            (columns(2, 3), true),
            (tables(1, 1), true),
            (roles(2, 1), true),
            // Negative: a name vanished and none appeared, or the reverse.
            (columns(2, 0), false),
            (columns(0, 2), false),
            (tables(0, 1), false),
            (roles(1, 0), false),
            // A type is renamed without carrying; a drop is no rename.
            (
                Blocker::AmbiguousTypes {
                    disappeared: vec!["app.a".parse().unwrap()],
                    appeared: vec!["app.b".parse().unwrap()],
                },
                false,
            ),
            (
                Blocker::DropColumnNeedsReason {
                    column: "dbo.customer.pii".parse().unwrap(),
                },
                false,
            ),
        ];
        for (blocker, offered) in &cases {
            let by_choices = choices(blocker).iter().any(|choice| {
                matches!(&choice.kind, ChoiceKind::Rename(intent)
                    if crate::rename_files::carries(std::slice::from_ref(intent)))
            });
            assert_eq!(by_choices, *offered, "{blocker:?}");
            assert_eq!(
                offers_carrying_rename(std::slice::from_ref(blocker)),
                *offered,
                "{blocker:?}"
            );
        }
        // One offering blocker among others is enough; none of them, none.
        let all: Vec<Blocker> = cases.iter().map(|(b, _)| b.clone()).collect();
        assert!(offers_carrying_rename(&all));
        assert!(!offers_carrying_rename(&all[3..]));
        assert!(!offers_carrying_rename(&[]));
    }

    /// The pairs are built once, by the question, and not once more to ask whether
    /// to say what the answer does: 300 names that went and 300 that came are
    /// 90,000 pairs, each sorted by similarity and labelled.
    #[test]
    fn the_notice_is_decided_without_building_the_choices() {
        let blocker = Blocker::AmbiguousColumns {
            table: table(),
            disappeared: (0..300).map(|i| format!("old{i}").into()).collect(),
            appeared: (0..300).map(|i| format!("new{i}").into()).collect(),
        };
        let built = || CHOICES_BUILT.with(std::cell::Cell::get);
        let before = built();
        assert!(offers_carrying_rename(std::slice::from_ref(&blocker)));
        assert_eq!(built(), before, "the notice built the choices");
        // Positive: asking does build them, once.
        let _ = ask_from(std::slice::from_ref(&blocker), answers("\n"));
        assert_eq!(built(), before + 1);
    }
}
