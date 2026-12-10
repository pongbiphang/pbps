use super::*;
use pbps_model::RoleChange;
use pbps_model::TableChange;
use pbps_model::{PlannedChange, TableName, Uid, UidKind};

fn drop(name: &str, members: &[&str], salt: u32) -> PlannedChange {
    PlannedChange::new(Change::Role(RoleChange::DropRole {
        uid: Uid::derived(UidKind::Role, name, salt),
        name: name.into(),
        members: members.iter().map(|m| (*m).into()).collect(),
    }))
}

// The mixed-slot fixture deliberately includes changes irrelevant to role names.
#[allow(clippy::wildcard_enum_match_arm)]
fn names(changes: &ChangeSet) -> Vec<&str> {
    changes
        .changes
        .iter()
        .filter_map(|p| match &p.change {
            Change::Role(RoleChange::DropRole { name, .. }) => Some(name.raw()),
            _ => None,
        })
        .collect()
}

fn settled(input: ChangeSet) -> ChangeSet {
    role_drops(crate::order::propose(input))
        .unwrap()
        .changes()
        .clone()
}

/// A holder is dropped before each member it holds, whatever the input
/// order; nothing else orders two drops, so a member follows its own holder
/// rather than every role of the layer above it (#3406).
#[test]
fn every_holder_is_dropped_before_its_members_across_multiple_branches() {
    let holds = [
        ("first_root", "leaf"),
        ("second_root", "branch"),
        ("second_root", "shared"),
        ("branch", "shared"),
    ];
    for salt in 0..32 {
        let roles = vec![
            drop("shared", &[], salt),
            drop("leaf", &["some_user"], salt),
            drop("branch", &["shared"], salt),
            drop("unrelated", &[], salt),
            drop("first_root", &["leaf"], salt),
            drop("second_root", &["branch", "shared"], salt),
        ];
        // Each starting position gets a turn at the front, in both
        // directions.
        for reverse in [false, true] {
            for offset in 0..roles.len() {
                let mut changes = roles.clone();
                if reverse {
                    changes.reverse();
                }
                changes.rotate_left(offset);
                let actual = settled(ChangeSet { changes });
                let order = names(&actual);
                let at = |name: &str| order.iter().position(|n| *n == name).unwrap();
                for (holder, member) in holds {
                    assert!(at(holder) < at(member), "{order:?}");
                }
            }
        }
        // In the differ's order, `leaf` follows its holder at once, ahead of
        // the unrelated `second_root`, which the layered order made it wait for.
        assert_eq!(
            names(&settled(ChangeSet {
                changes: roles.clone()
            })),
            [
                "unrelated",
                "first_root",
                "leaf",
                "second_root",
                "branch",
                "shared"
            ]
        );
    }
}

/// Negative: a member's drop can still not come before its holder's. An edge
/// asking for that closes a cycle with the holder edge.
#[test]
fn a_member_cannot_be_dropped_before_its_holder() {
    let drops = ChangeSet {
        changes: vec![drop("holder", &["member"], 0), drop("member", &[], 0)],
    };
    let mut schedule = constraints(&drops);
    schedule.edge(1, 0, Source::Catalog, OrderReason::Authorization);
    let why = schedule.settle_raw(drops).unwrap_err();
    assert!(matches!(why, super::super::Refusal::Cycle { .. }), "{why}");
}

#[test]
fn role_drops_leave_every_non_role_slot_and_payload_unchanged() {
    let other = |name: &str| {
        PlannedChange::new(Change::Table(TableChange::DropTable {
            uid: Uid::derived(UidKind::Table, name, 0),
            name: TableName::new("dbo", name),
            detach_from: None,
        }))
    };
    let plan = ChangeSet {
        changes: vec![
            other("before"),
            drop("member", &[], 0),
            other("between"),
            drop("holder", &["member"], 0),
            other("after"),
        ],
    };
    let actual = settled(plan.clone());
    assert_eq!(names(&actual), ["holder", "member"]);
    for i in [0, 2, 4] {
        assert_eq!(actual.changes[i], plan.changes[i]);
    }
}

#[test]
fn roles_with_no_dropped_members_keep_the_entire_plan_unchanged() {
    for changes in [
        vec![],
        vec![drop("only", &["some_user"], 0)],
        vec![drop("z", &["some_user"], 0), drop("a", &[], 0)],
    ] {
        let input = ChangeSet { changes };
        assert_eq!(settled(input.clone()), input);
    }
}

#[test]
fn a_role_membership_cycle_is_refused_by_name() {
    let input = ChangeSet {
        changes: vec![drop("a", &["b"], 0), drop("b", &["a"], 0)],
    };
    let why = role_drops(crate::order::propose(input)).unwrap_err();
    assert!(
        why.contains("`role a`") && why.contains("`role b`") && why.contains("authorization"),
        "{why}"
    );
}

#[test]
fn role_membership_order_uses_raw_names_instead_of_shown_lookalikes() {
    let raw = "role\nline\\\u{202e}名前";
    let lookalike = pbps_model::RoleName::from(raw).shown().to_string();
    let input = ChangeSet {
        changes: vec![drop(raw, &[], 0), drop(&lookalike, &[raw], 0)],
    };
    assert_eq!(names(&settled(input)), [lookalike.as_str(), raw]);
    let independent = ChangeSet {
        changes: vec![drop(raw, &[], 0), drop(&lookalike, &["absent"], 0)],
    };
    assert_eq!(settled(independent.clone()), independent);
}
