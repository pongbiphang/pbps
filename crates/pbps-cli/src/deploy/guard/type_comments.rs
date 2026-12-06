//! The comments of types and of domain checks across two reads (#2729, DEC-2729.4).
//!
//! Held as a table's are (DEC-2729.1): kept between the reads unless this plan sets one,
//! and where it sets one the close holds that text. A rebuild's swap writes a type's
//! comment back, so the close holds that text where the plan sets none.
//!
//! One rule says which reads an object is compared across: an object is compared between
//! two reads when both hold the same object. What the plan makes anew (a created type, a
//! rebuilt domain's checks, a check a step adds) is no object of a read taken before it,
//! whatever that read finds under its name, and is held to what the plan leaves alone. A
//! read taken after the plan's last statement, the staged close's earlier one, holds all
//! of it, and compares all of it.

use std::collections::{BTreeMap, BTreeSet};

use pbps_model::{
    Change, ChangeSet, CommentTarget, EnumRebuildStep, IdsFile, ManagedType, ObjectLocalName,
    Schema, TablePropertyChange, Text, TypeChange, TypeRef, TypeValueChange, Uid,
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
    /// Types the plan creates.
    created: BTreeSet<&'a Uid>,
}

/// Which two reads are compared, and which of the plan's statements lie between them.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Between<'a> {
    /// A transactional apply: the earlier read precedes the plan, and every statement lies
    /// between them.
    Plan,
    /// A staged checkpoint: one statement lies between them. `made` is the type that
    /// statement creates, swaps in or alters, when it carries one; `whole` is whether it was
    /// the plan's last, so every text the plan sets has been written.
    Statement { made: Option<&'a Uid>, whole: bool },
    /// The staged close: the earlier read is the last checkpoint, and no statement lies
    /// between them.
    Close,
}

impl Between<'_> {
    fn whole(self) -> bool {
        match self {
            Self::Plan | Self::Close => true,
            Self::Statement { whole, .. } => whole,
        }
    }

    /// Whether a statement that makes `uid` anew lies between the reads.
    fn makes(self, uid: &Uid) -> bool {
        match self {
            Self::Plan => true,
            Self::Statement { made, .. } => made == Some(uid),
            Self::Close => false,
        }
    }
}

impl<'a> Planned<'a> {
    // The complement touches no type's comment.
    #[allow(clippy::wildcard_enum_match_arm)]
    fn of(changes: &'a ChangeSet) -> Self {
        let mut out = Self::default();
        for planned in &changes.changes {
            out.made.extend(pbps_diff::added_checks(&planned.change));
            match &planned.change {
                Change::Type(TypeChange::CreateType { uid, .. }) => {
                    out.created.insert(uid);
                }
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
/// this plan leaves them. `then` and `now` are the identities the earlier and the later read
/// were taken under: a type is found by its uid's address there, never by looking for a
/// name, which in a rename chain is another type's in the other read. At a staged
/// checkpoint a statement the plan still has to run has not set its text.
pub(crate) fn type_comments(
    changes: &ChangeSet,
    (then, now): (&IdsFile, &IdsFile),
    (before, after): (&Schema, &Schema),
    between: Between<'_>,
    moved: &mut Vec<String>,
) {
    let whole = between.whole();
    let planned = Planned::of(changes);
    let said = |name: &TypeRef, check: Option<&ObjectLocalName>| {
        let check = check.map_or_else(String::new, |c| format!(" check `{}`", c.shown()));
        format!("type `{}`{check}", name.shown())
    };
    for (uid, now_at) in &now.types {
        // A type the plan creates is none of the earlier read's, which the identities may
        // still place under the name of the type it replaces: a deferred check's step
        // certifies its holder. What the plan sets on it is held below.
        if between.makes(uid) && planned.created.contains(uid) {
            continue;
        }
        // A type that one of the reads does not hold has nothing to be compared.
        let Some(was_at) = then.types.get(uid) else {
            continue;
        };
        let (Some(old), Some(new)) = (before.types.get(was_at), after.types.get(now_at)) else {
            continue;
        };
        let was = before.type_descriptions.get(was_at);
        let is = after.type_descriptions.get(now_at);
        let (had, has) = (
            held(was.and_then(|t| t.description.as_ref())),
            held(is.and_then(|t| t.description.as_ref())),
        );
        let rebuilt = planned.carried.contains_key(uid);
        let set = planned.set.get(&(uid, None));
        // The close judges what the plan leaves by that text alone, below: the earlier
        // read may already lack a comment the swap was still to write back.
        let judged_at_the_close = whole && (set.is_some() || rebuilt);
        let kept = has == had
            || (!whole
                && (set == Some(&has)
                    || planned.carried.get(uid) == Some(&has)
                    // Between the swap's rename and its comment.
                    || (rebuilt && has.is_none())));
        if !judged_at_the_close && !kept {
            moved.push(format!(
                "{} has a comment other than the one this plan leaves",
                said(now_at, None)
            ));
        }
        let (ManagedType::Domain { checks: old, .. }, ManagedType::Domain { checks, .. }) =
            (old, new)
        else {
            continue;
        };
        for check in checks.keys() {
            // A rebuilt domain's checks and a check a step adds are new objects.
            let anew = between.makes(uid) && (rebuilt || planned.made.contains(&(uid, check)));
            if !old.contains_key(check) || anew {
                continue;
            }
            let had = held(was.and_then(|t| t.checks.get(check)));
            let has = held(is.and_then(|t| t.checks.get(check)));
            if has != had && planned.set.get(&(uid, Some(check))) != Some(&has) {
                moved.push(format!(
                    "{} has a comment other than the one this plan leaves",
                    said(now_at, Some(check))
                ));
            }
        }
    }
    if !whole {
        return;
    }
    // What the plan leaves, on a new type or check too: the last text it sets, and else
    // what a rebuild's swap carries back.
    let mut leaves: BTreeMap<_, _> = planned
        .carried
        .iter()
        .map(|(uid, text)| ((*uid, None), *text))
        .collect();
    leaves.extend(planned.set);
    for ((uid, check), text) in &leaves {
        let Some(name) = now.types.get(*uid) else {
            continue;
        };
        // A type that is not there is reported by what creates or keeps it.
        if !after.types.contains_key(name) {
            continue;
        }
        let is = after.type_descriptions.get(name);
        let has = held(is.and_then(|t| match check {
            None => t.description.as_ref(),
            Some(check) => t.checks.get(*check),
        }));
        if has != *text {
            moved.push(format!(
                "{} has a comment other than the one this plan leaves",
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

    /// Which reads a test compares, with the uid of this module's type as the one a
    /// statement makes where it makes one.
    #[derive(Clone, Copy)]
    enum Kind {
        Plan,
        Close,
        /// A checkpoint: whether its statement makes the type, and whether it was the last.
        At {
            makes: bool,
            whole: bool,
        },
    }

    /// A checkpoint whose statement makes the type, as a swap's does.
    fn checkpoint(whole: bool) -> Kind {
        Kind::At { makes: true, whole }
    }

    fn judged(changes: Vec<Change>, before: &Schema, after: &Schema, whole: bool) -> Vec<String> {
        let kind = if whole { Kind::Plan } else { checkpoint(false) };
        judged_between(changes, before, after, kind)
    }

    fn judged_between(
        changes: Vec<Change>,
        before: &Schema,
        after: &Schema,
        kind: Kind,
    ) -> Vec<String> {
        let changes = ChangeSet {
            changes: changes.into_iter().map(PlannedChange::new).collect(),
        };
        let ids = ids("app.d");
        let held = uid();
        let between = match kind {
            Kind::Plan => Between::Plan,
            Kind::Close => Between::Close,
            Kind::At { makes, whole } => Between::Statement {
                made: makes.then_some(&held),
                whole,
            },
        };
        let mut moved = Vec::new();
        type_comments(&changes, (&ids, &ids), (before, after), between, &mut moved);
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

    /// The close of a staged apply compares two reads that may both find no comment, the
    /// earlier one taken before the swap wrote it back: the carried text is still held.
    /// Negatives: a checkpoint there takes it, and so does a close with none to carry.
    #[test]
    fn a_close_holds_the_carried_comment_though_the_read_before_it_found_none() {
        let bare = read("app.d", None, None);
        let changes = vec![swap(Some("own"))];
        let moved = judged(changes.clone(), &bare, &bare, true);
        assert_eq!(moved.len(), 1, "{moved:?}");
        assert!(judged(changes, &bare, &bare, false).is_empty());
        assert!(judged(vec![swap(None)], &bare, &bare, true).is_empty());
    }

    /// A text the plan sets is what the close holds, over the one the swap carries.
    /// Negative: a checkpoint takes either.
    #[test]
    fn a_set_comment_is_held_over_the_one_the_swap_carries() {
        let before = read("app.d", Some("own"), None);
        let new = read("app.d", Some("new"), None);
        let changes = vec![swap(Some("own")), set(None, Some("new"))];
        assert!(judged(changes.clone(), &before, &new, true).is_empty());
        let moved = judged(changes.clone(), &before, &before, true);
        assert_eq!(moved.len(), 1, "{moved:?}");
        assert!(judged(changes.clone(), &before, &before, false).is_empty());
        assert!(judged(changes, &before, &new, false).is_empty());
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
                Between::Plan,
                &mut moved,
            );
            moved
        };
        assert!(run(&kept).is_empty());
        assert_eq!(run(&lost).len(), 1);
    }

    /// The staged close compares the last checkpoint, which already holds a rebuilt domain
    /// and its new checks, so a check comment another session changed since is refused
    /// there; a read before the swap holds none of them (#2729). Negatives: the same close
    /// with no edit, and a read before the swap.
    #[test]
    fn a_rebuilt_domains_checks_are_compared_at_the_staged_close() {
        let checkpoint = read("app.d", Some("own"), Some("ops note"));
        let edited = read("app.d", Some("own"), Some("someone else"));
        let changes = vec![swap(Some("own"))];
        let close =
            |after: &Schema| judged_between(changes.clone(), &checkpoint, after, Kind::Close);
        assert!(close(&checkpoint).is_empty());
        let moved = close(&edited);
        assert_eq!(moved.len(), 1, "{moved:?}");
        assert!(moved[0].contains("check `c`"), "{moved:?}");
        // Before the swap the check is the old type's, and the new one starts bare.
        let old = read("app.d", Some("own"), Some("ops note"));
        let new = read("app.d", Some("own"), None);
        assert!(judged_between(changes, &old, &new, Kind::Plan).is_empty());
    }

    /// A rebuilt domain's new check is exempt only at the checkpoint whose statement swaps
    /// it in. The checkpoints after it hold the same object, so an edit of its comment
    /// before the plan's own text is written is refused there (#2729). A staged sequence:
    /// the swap at step k, the edit after it, the declared text at step k+2. Negatives:
    /// the swap's own checkpoint takes the new check, a transactional apply does, and the
    /// sequence with no edit applies.
    #[test]
    fn a_rebuilt_domains_check_is_compared_at_the_checkpoints_after_its_swap() {
        let changes = vec![swap(Some("own")), set(Some("c"), Some("declared"))];
        let old = read("app.d", Some("own"), Some("ops note"));
        let swapped = read("app.d", Some("own"), None);
        let edited = read("app.d", Some("own"), Some("someone else"));
        let written = read("app.d", Some("own"), Some("declared"));
        let at = |makes, before: &Schema, after: &Schema| {
            judged_between(
                changes.clone(),
                before,
                after,
                Kind::At {
                    makes,
                    whole: false,
                },
            )
        };
        // The swap: the check is new, and no comment of the old one is its.
        assert!(at(true, &old, &swapped).is_empty());
        // The next statement edits nothing: applies. Then the declared text is written.
        assert!(at(false, &swapped, &swapped).is_empty());
        assert!(at(false, &swapped, &written).is_empty());
        // Another session edits between the swap and the plan's text.
        let moved = at(false, &swapped, &edited);
        assert_eq!(moved.len(), 1, "{moved:?}");
        assert!(moved[0].contains("check `c`"), "{moved:?}");
        // A checkpoint whose statement is the swap takes any new check, as a transactional
        // apply does.
        assert!(at(true, &old, &edited).is_empty());
        assert!(judged_between(changes.clone(), &old, &written, Kind::Plan).is_empty());
        // And the close still holds the plan's own text.
        let moved = judged_between(changes, &old, &edited, Kind::Plan);
        assert_eq!(moved.len(), 1, "{moved:?}");
    }

    /// A check a step adds is compared at the staged close as any other. Negative: a
    /// transactional apply's earlier read has no such check to be compared with.
    #[test]
    fn a_check_a_step_adds_is_compared_at_the_staged_close() {
        use pbps_model::{DomainHalf, TypeValueChange};
        let bare = ManagedType::Domain {
            base: "int".parse().unwrap(),
            not_null: false,
            default: None,
            checks: Default::default(),
            collation: None,
        };
        let full = ManagedType::Domain {
            base: "int".parse().unwrap(),
            not_null: false,
            default: None,
            checks: [("c".into(), "VALUE > 0".into())].into(),
            collation: None,
        };
        let add = vec![Change::TypeValue(TypeValueChange::AlterDomain {
            uid: uid(),
            name: "app.d".parse().unwrap(),
            from: Box::new(bare),
            to: Box::new(full),
            half: DomainHalf::Tighten,
        })];
        let (had, edited) = (
            read("app.d", None, Some("ops")),
            read("app.d", None, Some("other")),
        );
        let moved = judged_between(add.clone(), &had, &edited, Kind::Close);
        assert_eq!(moved.len(), 1, "{moved:?}");
        assert!(judged_between(add, &had, &edited, Kind::Plan).is_empty());
    }

    /// A same-name replacement whose domain has a deferred check: the identities place the
    /// new uid in the earlier read under the name the retired type held, and its comment is
    /// not the new type's predecessor (#2729). Negatives: a text the plan sets on the
    /// replacement is still held, and the close of a staged apply compares it.
    #[test]
    fn a_replacement_is_not_compared_with_the_type_it_retires() {
        use pbps_model::{DomainHalf, TypeChange, TypeValueChange};
        let (old_uid, new_uid) = (uid(), "y_000002".parse::<Uid>().unwrap());
        let name: TypeRef = "app.d".parse().unwrap();
        let domain = |checks: &[&str]| ManagedType::Domain {
            base: "int".parse().unwrap(),
            not_null: false,
            default: None,
            checks: checks
                .iter()
                .map(|c| ((*c).into(), "VALUE > 0".into()))
                .collect(),
            collation: None,
        };
        let plan = |set: Option<&str>| {
            let mut changes = vec![
                Change::Type(TypeChange::DropType {
                    uid: old_uid.clone(),
                    name: name.clone(),
                    definition: Box::new(domain(&["c"])),
                }),
                Change::Type(TypeChange::CreateType {
                    uid: new_uid.clone(),
                    name: name.clone(),
                    definition: Box::new(domain(&[])),
                }),
                Change::TypeValue(TypeValueChange::AlterDomain {
                    uid: new_uid.clone(),
                    name: name.clone(),
                    from: Box::new(domain(&[])),
                    to: Box::new(domain(&["c"])),
                    half: DomainHalf::Tighten,
                }),
            ];
            if let Some(text) = set {
                let target = CommentTarget::Type {
                    uid: new_uid.clone(),
                    name: name.clone(),
                };
                changes.push(Change::TableProperty(TablePropertyChange::SetComment {
                    target,
                    text: Some(text.into()),
                }));
            }
            ChangeSet {
                changes: changes.into_iter().map(PlannedChange::new).collect(),
            }
        };
        let desired = IdsFile {
            types: [(new_uid.clone(), name.clone())].into(),
            ..Default::default()
        };
        let check = |changes: &ChangeSet, after: &Schema, between: Between<'_>| {
            let then = pbps_diff::identity::type_refs::before_changes(&desired, changes);
            // The step that adds the check certifies its holder: the premise.
            assert!(then.types.contains_key(&new_uid));
            let mut moved = Vec::new();
            let before = read("app.d", Some("old"), Some("ck"));
            type_comments(
                changes,
                (&then, &desired),
                (&before, after),
                between,
                &mut moved,
            );
            moved
        };
        let bare = read("app.d", None, None);
        assert!(check(&plan(None), &bare, Between::Plan).is_empty());
        // At the checkpoint whose statement creates it, as for the plan as a whole.
        let creating = Between::Statement {
            made: Some(&new_uid),
            whole: true,
        };
        assert!(check(&plan(None), &bare, creating).is_empty());
        // A text set on the replacement is held at the close, and the close finds another.
        let set = plan(Some("new"));
        let wrong = read("app.d", Some("other"), None);
        let moved = check(&set, &wrong, Between::Plan);
        assert_eq!(moved.len(), 1, "{moved:?}");
        assert!(check(&set, &read("app.d", Some("new"), None), Between::Plan).is_empty());
    }
}
