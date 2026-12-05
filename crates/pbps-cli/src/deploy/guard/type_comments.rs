//! The comments of types and of domain checks across two reads (#2729, DEC-2729.4).
//!
//! Held as a table's are (DEC-2729.1): kept between the reads unless this plan sets one,
//! and where it sets one the close holds that text. A new object has no predecessor to
//! be compared with: a rebuilt domain's checks, and a check a step adds again.

use std::collections::{BTreeMap, BTreeSet};

use pbps_model::{
    Change, ChangeSet, CommentTarget, EnumRebuildStep, IdsFile, ManagedType, ObjectLocalName,
    Schema, TablePropertyChange, Text, TypeRef, TypeValueChange, Uid,
};

/// A comment as the engine holds it: an empty text is none.
fn held(text: Option<&Text>) -> Option<&str> {
    text.filter(|t| !t.is_empty()).map(Text::raw)
}

/// What the plan itself does to type comments, read once.
#[derive(Default)]
struct Planned<'a> {
    /// The text each `SetComment` leaves, by type uid and, for a check, its name.
    set: BTreeMap<(&'a Uid, Option<&'a ObjectLocalName>), Option<&'a str>>,
    /// What a rebuild's swap writes back over the replacement, by the uids it rebuilds.
    carried: BTreeMap<&'a Uid, Option<&'a str>>,
    /// Domain checks a step makes anew.
    made: BTreeSet<(&'a Uid, &'a ObjectLocalName)>,
}

impl<'a> Planned<'a> {
    // The complement touches no type's comment.
    #[allow(clippy::wildcard_enum_match_arm)]
    fn of(changes: &'a ChangeSet) -> Self {
        let mut out = Self::default();
        for planned in &changes.changes {
            out.made.extend(pbps_diff::added_checks(&planned.change));
            match &planned.change {
                Change::TableProperty(TablePropertyChange::SetComment { target, text }) => {
                    let check = match target {
                        CommentTarget::Type { .. } => None,
                        CommentTarget::DomainConstraint { name, .. } => Some(name),
                        CommentTarget::Table { .. }
                        | CommentTarget::Column { .. }
                        | CommentTarget::Index { .. }
                        | CommentTarget::Constraint { .. } => continue,
                    };
                    out.set.insert((target.uid(), check), held(text.as_ref()));
                }
                Change::TypeValue(TypeValueChange::EnumRebuild {
                    uid,
                    step: EnumRebuildStep::Swap { comment, .. },
                    ..
                }) => {
                    let text = comment.as_deref().filter(|t| !t.is_empty());
                    out.carried.insert(uid, text);
                }
                _ => {}
            }
        }
        out
    }
}

/// Refusals for the type comments that are neither as the earlier read had them nor as
/// this plan leaves them. `whole` is false at a staged checkpoint, where a statement the
/// plan still has to run has not set its text.
pub(crate) fn type_comments(
    changes: &ChangeSet,
    (base, desired): (&IdsFile, &IdsFile),
    (before, after): (&Schema, &Schema),
    whole: bool,
    moved: &mut Vec<String>,
) {
    let planned = Planned::of(changes);
    let said = |name: &TypeRef, check: Option<&ObjectLocalName>| {
        let check = check.map_or_else(String::new, |c| format!(" check `{}`", c.shown()));
        format!("type `{}`{check}", name.shown())
    };
    for (uid, name) in &desired.types {
        // Under the name it has in a read: the old one until its rename has run.
        let under = |read: &Schema| {
            let old = base.types.get(uid);
            [Some(name), old]
                .into_iter()
                .flatten()
                .find(|n| read.types.contains_key(*n))
                .cloned()
        };
        let (Some(_), Some(was_at), Some(now_at)) =
            (base.types.get(uid), under(before), under(after))
        else {
            continue;
        };
        let was = before.type_descriptions.get(&was_at);
        let now = after.type_descriptions.get(&now_at);
        let (had, has) = (
            held(was.and_then(|t| t.description.as_ref())),
            held(now.and_then(|t| t.description.as_ref())),
        );
        let rebuilt = planned.carried.contains_key(uid);
        let kept = has == had
            || planned.set.get(&(uid, None)) == Some(&has)
            || planned.carried.get(uid) == Some(&has)
            // Between the swap's rename and its comment.
            || (!whole && rebuilt && has.is_none());
        if !kept {
            moved.push(format!(
                "{} has a comment other than the one this plan leaves",
                said(&now_at, None)
            ));
        }
        let (
            Some(ManagedType::Domain { checks: old, .. }),
            Some(ManagedType::Domain { checks, .. }),
        ) = (before.types.get(&was_at), after.types.get(&now_at))
        else {
            continue;
        };
        for check in checks.keys() {
            if !old.contains_key(check) || rebuilt || planned.made.contains(&(uid, check)) {
                continue;
            }
            let had = held(was.and_then(|t| t.checks.get(check)));
            let has = held(now.and_then(|t| t.checks.get(check)));
            if has != had && planned.set.get(&(uid, Some(check))) != Some(&has) {
                moved.push(format!(
                    "{} has a comment other than the one this plan leaves",
                    said(&now_at, Some(check))
                ));
            }
        }
    }
    if !whole {
        return;
    }
    // What the plan sets, on a new type or check too.
    for ((uid, check), text) in &planned.set {
        let Some(name) = desired.types.get(*uid) else {
            continue;
        };
        // A type that is not there is reported by what creates or keeps it.
        if !after.types.contains_key(name) {
            continue;
        }
        let now = after.type_descriptions.get(name);
        let has = held(now.and_then(|t| match check {
            None => t.description.as_ref(),
            Some(check) => t.checks.get(*check),
        }));
        if has != *text {
            moved.push(format!(
                "{} has a comment other than the one this plan sets",
                said(name, *check)
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pbps_model::{PlannedChange, TypeDescriptions};

    const UID: &str = "y_000001";

    fn uid() -> Uid {
        UID.parse().unwrap()
    }

    fn ids(name: &str) -> IdsFile {
        IdsFile {
            types: [(uid(), name.parse().unwrap())].into(),
            ..Default::default()
        }
    }

    /// A domain with checks `c`, under `name`, holding these comments.
    fn read(name: &str, own: Option<&str>, check: Option<&str>) -> Schema {
        let mut descriptions = TypeDescriptions {
            description: own.map(Into::into),
            ..Default::default()
        };
        if let Some(text) = check {
            descriptions.checks.insert("c".into(), text.into());
        }
        let mut schema = Schema::default();
        schema.insert_type(
            name.parse().unwrap(),
            ManagedType::Domain {
                base: "int".parse().unwrap(),
                not_null: false,
                default: None,
                checks: [("c".into(), "VALUE > 0".into())].into(),
                collation: None,
            },
            descriptions,
        );
        schema
    }

    fn set(check: Option<&str>, text: Option<&str>) -> Change {
        let name = "app.d".parse().unwrap();
        let target = match check {
            None => CommentTarget::Type { uid: uid(), name },
            Some(check) => CommentTarget::DomainConstraint {
                uid: uid(),
                domain: name,
                name: check.into(),
            },
        };
        Change::TableProperty(TablePropertyChange::SetComment {
            target,
            text: text.map(Into::into),
        })
    }

    fn swap(carried: Option<&str>) -> Change {
        Change::TypeValue(TypeValueChange::EnumRebuild {
            uid: uid(),
            name: "app.d".parse().unwrap(),
            tmp: "app.tmp".parse().unwrap(),
            step: EnumRebuildStep::Swap {
                definition: Box::new(ManagedType::Enum { values: vec![] }),
                comment: carried.map(str::to_owned),
                depth: 0,
                over: None,
            },
        })
    }

    fn judged(changes: Vec<Change>, before: &Schema, after: &Schema, whole: bool) -> Vec<String> {
        let changes = ChangeSet {
            changes: changes.into_iter().map(PlannedChange::new).collect(),
        };
        let ids = ids("app.d");
        let mut moved = Vec::new();
        type_comments(&changes, (&ids, &ids), (before, after), whole, &mut moved);
        moved
    }

    /// A comment the plan does not set is held as the earlier read had it, at a checkpoint
    /// as at the close. Negative: an empty text and none are the same comment.
    #[test]
    fn a_comment_the_plan_does_not_set_is_kept_between_reads() {
        let before = read("app.d", Some("own"), Some("ck"));
        for whole in [true, false] {
            assert!(judged(vec![], &before, &before, whole).is_empty());
            let moved = judged(vec![], &before, &read("app.d", Some("other"), None), whole);
            assert_eq!(moved.len(), 2, "{moved:?}");
        }
        let empty = read("app.d", Some(""), None);
        assert!(judged(vec![], &empty, &read("app.d", None, Some("")), true).is_empty());
    }

    /// Where the plan sets one, the close holds that text, and a checkpoint takes either.
    #[test]
    fn a_set_comment_is_held_to_the_plans_text_at_the_close() {
        let before = read("app.d", Some("old"), None);
        let after = read("app.d", Some("new"), Some("ck"));
        let changes = vec![set(None, Some("new")), set(Some("c"), Some("ck"))];
        assert!(judged(changes.clone(), &before, &after, true).is_empty());
        assert!(judged(changes.clone(), &before, &before, false).is_empty());
        let moved = judged(changes.clone(), &before, &before, true);
        assert_eq!(moved.len(), 2, "{moved:?}");
        let moved = judged(changes, &before, &read("app.d", Some("third"), None), false);
        assert_eq!(moved.len(), 1, "{moved:?}");
        let cleared = read("app.d", None, None);
        assert!(judged(vec![set(None, None)], &before, &cleared, true).is_empty());
    }

    /// A rebuild keeps what its swap carries, and its checks are new objects. Negatives:
    /// another text than the carried one, and the bare type at the close.
    #[test]
    fn a_rebuilt_type_is_held_to_the_comment_its_swap_carries() {
        let before = read("app.d", Some("own"), Some("ck"));
        let carried = read("app.d", Some("own"), None);
        let bare = read("app.d", None, None);
        let changes = vec![swap(Some("own"))];
        assert!(judged(changes.clone(), &before, &carried, true).is_empty());
        // Between the swap's rename and its comment.
        assert!(judged(changes.clone(), &before, &bare, false).is_empty());
        assert_eq!(judged(changes.clone(), &before, &bare, true).len(), 1);
        let other = read("app.d", Some("other"), None);
        assert_eq!(judged(changes, &before, &other, false).len(), 1);
        // A script planned with no database carries none: the comment is gone, as planned.
        assert!(judged(vec![swap(None)], &before, &bare, true).is_empty());
    }

    /// A renamed type is compared with the one under its old name.
    #[test]
    fn a_renamed_types_comment_is_compared_across_the_rename() {
        let (before, kept) = (
            read("app.d", Some("own"), None),
            read("app.e", Some("own"), None),
        );
        let lost = read("app.e", None, None);
        let run = |after: &Schema| {
            let mut moved = Vec::new();
            let (base, desired) = (ids("app.d"), ids("app.e"));
            type_comments(
                &ChangeSet::default(),
                (&base, &desired),
                (&before, after),
                true,
                &mut moved,
            );
            moved
        };
        assert!(run(&kept).is_empty());
        assert_eq!(run(&lost).len(), 1);
    }
}
