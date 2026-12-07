//! The comments of types and of domain checks across two reads (#2729, DEC-2729.4).
//!
//! Held as a table's are (DEC-2729.1): kept between the reads unless this plan sets one,
//! and where it sets one the close holds that text. A rebuild's swap writes a type's
//! comment back, so the close holds that text where the plan sets none.
//!
//! One rule says which reads an object is compared across: both must hold it. What a
//! statement makes anew (a created type, a rebuilt domain's checks, an added check) is no
//! object of a read before that statement, and is held to what the plan leaves.

use std::collections::{BTreeMap, BTreeSet};

use pbps_model::{
    Change, ChangeSet, CommentTarget, EnumRebuildStep, ManagedType, ObjectLocalName, Schema,
    TablePropertyChange, Text, TypeChange, TypeRef, TypeValueChange, Uid,
};

use super::read::Types;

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
    /// Domain checks a step makes anew, which only a transactional apply cannot tell apart.
    made: BTreeSet<(&'a Uid, &'a ObjectLocalName)>,
    /// Types the plan creates.
    created: BTreeSet<&'a Uid>,
    /// Every type the plan changes.
    touched: BTreeSet<&'a Uid>,
    /// The temporary name each rebuilt type's replacement stands at until the swap.
    tmp: BTreeMap<&'a Uid, &'a TypeRef>,
}

/// Which statements of the plan lie between the two reads.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Between {
    /// A transactional apply: all of them.
    Plan,
    /// A checkpoint: one. `whole` is whether it was the plan's last.
    Statement { whole: bool },
    /// The staged close: none, its earlier read is the last checkpoint.
    Close,
    /// A resume's fresh read against its checkpoint: none ran, so nothing is exempt and a
    /// comment is kept exactly, even one set to the text the plan still has to write.
    Resume,
}

impl Between {
    fn whole(self) -> bool {
        matches!(
            self,
            Self::Plan | Self::Close | Self::Statement { whole: true }
        )
    }
}

impl<'a> Planned<'a> {
    // The complement touches no type's comment.
    #[allow(clippy::wildcard_enum_match_arm)]
    fn of(changes: &'a ChangeSet) -> Self {
        let mut out = Self::default();
        for planned in &changes.changes {
            out.made.extend(pbps_diff::added_checks(&planned.change));
            if let Change::Type(
                TypeChange::CreateType { uid, .. }
                | TypeChange::DropType { uid, .. }
                | TypeChange::RenameType { uid, .. },
            )
            | Change::TypeValue(
                TypeValueChange::AddEnumValue { uid, .. }
                | TypeValueChange::RenameEnumValue { uid, .. }
                | TypeValueChange::AlterDomain { uid, .. }
                | TypeValueChange::EnumRebuild { uid, .. },
            ) = &planned.change
            {
                out.touched.insert(uid);
            }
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
                Change::TypeValue(TypeValueChange::EnumRebuild { uid, tmp, step, .. }) => {
                    out.tmp.insert(uid, tmp);
                    if let EnumRebuildStep::Swap { comment, .. } = step {
                        let text = comment.as_deref().filter(|t| !t.is_empty());
                        out.carried.insert(uid, text);
                    }
                }
                _ => {}
            }
        }
        out
    }
}

/// Refusals for the type comments that are neither as the earlier read had them nor as
/// this plan leaves them. `then` and `now` say where each type stood in the earlier and the
/// later read: a type is found by its uid's address there, never by looking for a name,
/// which in a rename chain is another type's in the other read. At a staged checkpoint a
/// statement the plan still has to run has not set its text.
pub(crate) fn type_comments(
    changes: &ChangeSet,
    (then, now): (&Types, &Types),
    (before, after): (&Schema, &Schema),
    between: Between,
    moved: &mut Vec<String>,
) {
    let whole = between.whole();
    let planned = Planned::of(changes);
    let said = |name: &TypeRef, check: Option<&ObjectLocalName>| {
        let check = check.map_or_else(String::new, |c| format!(" check `{}`", c.shown()));
        format!("type `{}`{check}", name.shown())
    };
    for (uid, now_at) in now {
        // A transactional apply's identities may place a type the plan creates under the
        // name it replaces. What the plan sets on it is held below.
        if between == Between::Plan && planned.created.contains(uid) {
            continue;
        }
        // A type that one of the reads does not hold has nothing to be compared.
        let Some(was_at) = then.get(uid) else {
            continue;
        };
        let Some(old) = before.types.get(was_at) else {
            // Where the map says a type the plan changes stands, and the read has none, it
            // was not read: not absent.
            if between != Between::Plan && planned.touched.contains(uid) {
                moved.push(format!(
                    "{} was not read at the checkpoint before",
                    said(was_at, None)
                ));
            }
            continue;
        };
        let Some(new) = after.types.get(now_at) else {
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
                && between != Between::Resume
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
            // A rebuilt domain's checks are made where the replacement is (its move onto
            // the temporary name); its rename makes none. Between checkpoints a check a
            // step adds is not in the earlier read, which skips it below.
            let anew = match between {
                Between::Plan => rebuilt || planned.made.contains(&(uid, check)),
                Between::Statement { .. } => {
                    rebuilt && was_at != now_at && planned.tmp.get(uid) == Some(&now_at)
                }
                Between::Close | Between::Resume => false,
            };
            if !old.contains_key(check) || anew {
                continue;
            }
            let had = held(was.and_then(|t| t.checks.get(check)));
            let has = held(is.and_then(|t| t.checks.get(check)));
            let planned_text = planned.set.get(&(uid, Some(check))) == Some(&has);
            if has != had && (between == Between::Resume || !planned_text) {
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
        let Some(name) = now.get(*uid) else {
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
    use pbps_model::{IdsFile, PlannedChange, TypeDescriptions};

    const UID: &str = "y_000001";

    fn uid() -> Uid {
        UID.parse().unwrap()
    }

    fn ids(name: &str) -> Types {
        [(uid(), name.parse().unwrap())].into()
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

    /// Which reads a test compares.
    #[derive(Clone, Copy)]
    enum Kind {
        Plan,
        Close,
        /// A resume's fresh read against its checkpoint.
        Resume,
        /// A checkpoint: where the type stood before its statement and where it stands
        /// after, and whether the statement was the last.
        At {
            from: &'static str,
            to: &'static str,
            whole: bool,
        },
    }

    fn checkpoint_at() -> Kind {
        checkpoint(false)
    }

    /// A checkpoint whose statement leaves the type where it was.
    fn checkpoint(whole: bool) -> Kind {
        Kind::At {
            from: "app.d",
            to: "app.d",
            whole,
        }
    }

    /// A checkpoint of a staged rebuild: the statement moves the type from one address to
    /// another, as the replacement's creation and its rename do.
    fn moving(from: &'static str, to: &'static str) -> Kind {
        Kind::At {
            from,
            to,
            whole: false,
        }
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
        let (between, then, now) = match kind {
            Kind::Plan => (Between::Plan, ids("app.d"), ids("app.d")),
            Kind::Close => (Between::Close, ids("app.d"), ids("app.d")),
            Kind::Resume => (Between::Resume, ids("app.d"), ids("app.d")),
            Kind::At { from, to, whole } => (Between::Statement { whole }, ids(from), ids(to)),
        };
        let mut moved = Vec::new();
        type_comments(
            &changes,
            (&then, &now),
            (before, after),
            between,
            &mut moved,
        );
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

    /// A resume holds the fresh read to the checkpoint exactly: a comment set by hand to the
    /// text the plan still has to write is a change, where a checkpoint after one of the
    /// plan's statements takes it. Negatives: the same reads at a checkpoint, and a resume
    /// that finds the checkpoint's own comments.
    #[test]
    fn a_resume_takes_no_comment_but_the_checkpoints() {
        let checkpoint = read("app.d", Some("own"), None);
        let by_hand = read("app.d", Some("planned"), Some("planned check"));
        let changes = vec![
            set(None, Some("planned")),
            set(Some("c"), Some("planned check")),
        ];
        assert!(judged_between(changes.clone(), &checkpoint, &by_hand, checkpoint_at()).is_empty());
        let moved = judged_between(changes.clone(), &checkpoint, &by_hand, Kind::Resume);
        assert_eq!(moved.len(), 2, "{moved:?}");
        assert!(moved.iter().any(|m| m.contains("check `c`")), "{moved:?}");
        assert!(judged_between(changes, &checkpoint, &checkpoint, Kind::Resume).is_empty());
        // The carried text of a swap is no exemption either.
        let bare = read("app.d", None, None);
        let carried = read("app.d", Some("own"), None);
        let swapped = vec![swap(Some("own"))];
        assert_eq!(
            judged_between(swapped, &bare, &carried, Kind::Resume).len(),
            1
        );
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
        // The replacement made under its temporary name, with no comment yet.
        let made = read("app.tmp", None, None);
        let create = moving("app.d", "app.tmp");
        assert!(judged_between(changes.clone(), &before, &made, create).is_empty());
        assert_eq!(judged(changes.clone(), &before, &bare, true).len(), 1);
        let other = read("app.tmp", Some("other"), None);
        assert_eq!(judged_between(changes, &before, &other, create).len(), 1);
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

    /// A staged domain rebuild is read at each statement under where the type stands
    /// then: the replacement is made under its temporary name, and the swap's rename moves
    /// it to the declared one, which makes none of its checks (#2729). Another session's
    /// edit of a check's comment on the replacement between those two checkpoints is
    /// refused at the rename. Negatives: the creation's own checkpoint takes the new
    /// checks, a transactional apply does, the checkpoints with no edit apply, and the
    /// rename's earlier read lacking the replacement is an error, not a skip.
    #[test]
    fn a_rebuilt_domains_check_is_compared_across_its_rename() {
        let changes = vec![swap(Some("own")), set(Some("c"), Some("declared"))];
        let old = read("app.d", Some("own"), Some("ops note"));
        let made = read("app.tmp", None, None);
        let renamed = read("app.d", None, None);
        let edited = read("app.d", None, Some("someone else"));
        let at = |kind, before: &Schema, after: &Schema| {
            judged_between(changes.clone(), before, after, kind)
        };
        let (create, rename) = (moving("app.d", "app.tmp"), moving("app.tmp", "app.d"));
        let held = moving("app.tmp", "app.tmp");
        // The creation: the check is new, and no comment of the old one is its.
        assert!(at(create, &old, &made).is_empty());
        // The statements between hold the same replacement.
        assert!(at(held, &made, &made).is_empty());
        let moved = at(held, &made, &read("app.tmp", None, Some("someone else")));
        assert_eq!(moved.len(), 1, "{moved:?}");
        // The rename moves it, and nobody made its checks.
        assert!(at(rename, &made, &renamed).is_empty());
        let moved = at(rename, &made, &edited);
        assert_eq!(moved.len(), 1, "{moved:?}");
        assert!(moved[0].contains("check `c`"), "{moved:?}");
        // A transactional apply compares the old type with the finished one.
        let written = read("app.d", Some("own"), Some("declared"));
        assert!(judged_between(changes.clone(), &old, &written, Kind::Plan).is_empty());
        // An earlier read without the replacement the creation left is not a read of it.
        let moved = at(rename, &old, &renamed);
        assert_eq!(moved.len(), 1, "{moved:?}");
        assert!(moved[0].contains("was not read"), "{moved:?}");
        // The map says where the replacement stands, whether or not the statement moved it.
        let moved = at(held, &old, &old);
        assert_eq!(moved.len(), 1, "{moved:?}");
        // A transactional apply's earlier read precedes the plan: it has no replacement to
        // read there, and the check is skipped as before.
        assert!(judged_between(vec![swap(None)], &made, &renamed, Kind::Plan).is_empty());
        // A type the plan does not change is not asked to be read.
        assert!(judged_between(vec![], &old, &old, held).is_empty());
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
        let check = |changes: &ChangeSet, after: &Schema| {
            let before = read("app.d", Some("old"), Some("ck"));
            let then = pbps_diff::identity::type_refs::before_changes(&desired, changes).types;
            // The step that adds the check certifies its holder: the premise.
            assert!(then.contains_key(&new_uid));
            let mut moved = Vec::new();
            let between = Between::Plan;
            type_comments(
                changes,
                (&then, &desired.types),
                (&before, after),
                between,
                &mut moved,
            );
            moved
        };
        let bare = read("app.d", None, None);
        assert!(check(&plan(None), &bare).is_empty());
        // A text set on the replacement is held at the close, and the close finds another.
        let set = plan(Some("new"));
        let moved = check(&set, &read("app.d", Some("other"), None));
        assert_eq!(moved.len(), 1, "{moved:?}");
        assert!(check(&set, &read("app.d", Some("new"), None)).is_empty());
    }
}
