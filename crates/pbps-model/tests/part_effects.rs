#[path = "support/change_kinds.rs"]
mod change_kinds_of_file;
#[path = "support/part_effect_cases.rs"]
mod corpus;

use pbps_model::part_effects::{DefaultChange, Effect, Origin, Part};
use std::collections::BTreeSet;

#[test]
fn the_equivalence_corpus_covers_every_change_kind() {
    let file = syn::parse_file(include_str!("../src/change.rs")).unwrap();
    let expected: BTreeSet<_> = change_kinds_of_file::change_kinds(&file)
        .into_iter()
        .collect();
    let cases = corpus::cases();
    let actual = cases
        .iter()
        .map(|(name, _)| name.split('/').next().unwrap().to_owned())
        .collect();
    assert_eq!(expected, actual);
    for (name, change) in cases {
        let kind = name.split('/').next().unwrap();
        let mut wire_name = String::new();
        for (at, ch) in kind.chars().enumerate() {
            if at > 0 && ch.is_ascii_uppercase() {
                wire_name.push('_');
            }
            wire_name.push(ch.to_ascii_lowercase());
        }
        assert_eq!(
            serde_json::to_value(&change).unwrap()["op"],
            wire_name,
            "{name}"
        );
        let _ = change.part_effects();
    }
}

#[test]
fn renaming_or_redefining_a_column_does_not_remove_a_part() {
    for (name, change) in corpus::cases().into_iter().filter(|(name, _)| {
        name.starts_with("Rename") || name.starts_with("AlterColumnNullability")
    }) {
        assert!(
            change
                .part_effects()
                .iter()
                .all(|e| e.effect != Effect::Removed),
            "{name}"
        );
    }
}

#[test]
fn inherited_presence_does_not_erase_the_own_default_transition() {
    let (_, change) = corpus::cases()
        .into_iter()
        .find(|(name, _)| name == "SetPartitionDefault/True-False-True")
        .unwrap();
    let effects = change.part_effects();
    assert_eq!(effects.len(), 1);
    assert_eq!(effects[0].effect, Effect::Rewritten);
    assert!(matches!(
        &effects[0].part,
        Part::Default {
            change: DefaultChange::Partition {
                from: Some(_),
                to: None,
                fallback: Some(_)
            },
            ..
        }
    ));
}

#[test]
fn contained_defaults_are_not_direct_restoration_steps() {
    let cases = corpus::cases();
    for name in ["CreateTable", "AddColumn/d", "CreateTable/partition"] {
        let change = &cases.iter().find(|(case, _)| case == name).unwrap().1;
        let effects = change.part_effects();
        let defaults: Vec<_> = effects
            .iter()
            .filter(|fact| matches!(fact.part, Part::Default { .. }))
            .collect();
        assert!(!defaults.is_empty(), "{name}");
        assert!(
            defaults
                .iter()
                .all(|fact| fact.origin == Origin::Contained && fact.effect == Effect::Created),
            "{name}"
        );
    }
    for name in ["AddColumn/i", "AddColumn/s", "AddColumn/n"] {
        let change = &cases.iter().find(|(case, _)| case == name).unwrap().1;
        assert!(
            change
                .part_effects()
                .iter()
                .all(|fact| !matches!(fact.part, Part::Default { .. } | Part::Generated(_))),
            "{name}"
        );
    }
}

#[test]
fn row_security_cases_classify_policy_parts_and_independent_flags() {
    let mut policies = 0;
    let mut flags = BTreeSet::new();
    for (name, change) in corpus::cases() {
        if let pbps_model::Change::Policy(pbps_model::PolicyChange::CreatePolicy {
            table,
            name: policy_name,
            policy,
            ..
        }) = &change
        {
            policies += 1;
            assert!(
                policy.using.is_some() || policy.with_check.is_some(),
                "{name}"
            );
            assert_eq!(
                change.part_effects(),
                vec![pbps_model::part_effects::PartEffect {
                    part: Part::Named {
                        table,
                        kind: pbps_model::Part::Policy,
                        name: policy_name,
                    },
                    effect: Effect::Created,
                    origin: Origin::Direct,
                }],
                "{name}"
            );
        } else if let pbps_model::Change::Policy(pbps_model::PolicyChange::SetRowSecurity {
            from,
            to,
            ..
        }) = &change
        {
            assert!(from.is_default(), "{name}");
            assert_ne!(from, to, "{name}");
            flags.insert((to.enabled, to.forced));
            // Flags rewrite state but introduce no predicate definition
            // for dependency consumers to bind or rebuild.
            assert!(change.part_effects().is_empty(), "{name}");
        }
    }
    assert_eq!(policies, 3);
    assert_eq!(flags, [(true, false), (false, true), (true, true)].into());
}

#[test]
fn dropped_policy_corpus_cases_remove_the_named_policy_and_its_declaration() {
    use pbps_model::PolicyChange;
    use pbps_model::{Change, Declared, PartAfter};
    let mut seen = 0;
    for (case, change) in corpus::cases() {
        if let Change::Policy(PolicyChange::DropPolicy {
            table,
            name,
            policy,
        }) = &change
        {
            seen += 1;
            assert!(policy.using.is_some() || policy.with_check.is_some());
            assert_eq!(
                change.part_effects(),
                vec![pbps_model::part_effects::PartEffect {
                    part: Part::Named {
                        table,
                        kind: pbps_model::Part::Policy,
                        name
                    },
                    effect: Effect::Removed,
                    origin: Origin::Direct
                }],
                "{case}"
            );
            assert!(matches!(
                change.constraints().unwrap().after,
                PartAfter::Gone(pbps_model::Part::Policy)
            ));
            let mut declared = Declared::default();
            let mut changes = pbps_model::ChangeSet::default();
            changes
                .changes
                .push(pbps_model::PlannedChange::new(Change::Policy(
                    PolicyChange::CreatePolicy {
                        table: table.clone(),
                        name: name.clone(),
                        policy: policy.clone(),
                        origin: pbps_model::RowSecurityOrigin::Standing,
                    },
                )));
            declared.advance(&changes);
            assert!(!declared.is_empty());
            changes.changes = vec![pbps_model::PlannedChange::new(change)];
            declared.advance(&changes);
            assert!(declared.is_empty(), "{case}");
        }
    }
    assert_eq!(seen, 3);
}

/// A SQL Server computed column is the column and its expression, as a
/// generated one is; it was in no inventory before (DEC-2143.2).
#[test]
fn a_computed_column_creates_and_removes_its_column_and_generated_parts() {
    use pbps_model::ColumnChange;
    use pbps_model::{Change, ComputedColumn, TableName};
    let table = TableName::new("app", "t");
    let computed = ComputedColumn {
        expression: "id * 2".into(),
        persisted: false,
        not_null: false,
    };
    let add = Change::Column(ColumnChange::AddComputedColumn {
        table: table.clone(),
        name: "c".into(),
        computed: computed.clone(),
    });
    let drop = Change::Column(ColumnChange::DropComputedColumn {
        table: table.clone(),
        name: "c".into(),
        computed,
    });
    let column = table.column("c");
    for (change, effect) in [(add, Effect::Created), (drop, Effect::Removed)] {
        let effects = change.part_effects();
        assert!(
            effects
                .iter()
                .any(|e| e.part == Part::Column(column.clone()) && e.effect == effect),
            "{effects:?}"
        );
        assert!(
            effects
                .iter()
                .any(|e| e.part == Part::Generated(column.clone()) && e.effect == effect),
            "{effects:?}"
        );
        // Another column of the table is not touched.
        assert!(
            !effects.iter().any(|e| matches!(&e.part,
                Part::Column(c) | Part::Generated(c) if c != &column)),
            "{effects:?}"
        );
    }
}

/// #2563 slice 3: a domain's halves, drop and create state the checks they
/// take off and put on, so the weave can tell a plan's own domain change from
/// one it must add around a rebuilt routine.
#[test]
fn domain_changes_state_the_checks_they_remove_and_create() {
    let domain = pbps_model::TypeRef::new("app", "label").unwrap();
    let definition = |checks: &[(&str, &str)]| pbps_model::ManagedType::Domain {
        base: "text".parse().unwrap(),
        not_null: false,
        default: None,
        checks: checks
            .iter()
            .map(|(n, t)| ((*n).into(), (*t).to_owned()))
            .collect(),
        collation: None,
    };
    let from = definition(&[
        ("kept", "VALUE <> ''"),
        ("changed", "f(VALUE)"),
        ("gone", "g(VALUE)"),
    ]);
    let to = definition(&[
        ("kept", "VALUE <> ''"),
        ("changed", "h(VALUE)"),
        ("new", "n(VALUE)"),
    ]);
    let half = |half| {
        pbps_model::Change::TypeValue(pbps_model::TypeValueChange::AlterDomain {
            uid: "y_aaaaaa".parse().unwrap(),
            name: domain.clone(),
            from: Box::new(from.clone()),
            to: Box::new(to.clone()),
            half,
        })
    };
    let named = |change: &pbps_model::Change, effect| -> BTreeSet<String> {
        change
            .part_effects()
            .into_iter()
            .filter(|e| e.effect == effect && e.origin == Origin::Direct)
            .map(|e| match e.part {
                Part::DomainCheck { domain: d, name } => {
                    assert_eq!(d, &domain);
                    name.to_owned()
                }
                other => panic!("{other:?}"),
            })
            .collect()
    };
    let set = |names: &[&str]| {
        names
            .iter()
            .map(|n| (*n).to_owned())
            .collect::<BTreeSet<_>>()
    };
    let loosen = half(pbps_model::DomainHalf::Loosen);
    let tighten = half(pbps_model::DomainHalf::Tighten);
    assert_eq!(named(&loosen, Effect::Removed), set(&["changed", "gone"]));
    assert_eq!(named(&tighten, Effect::Created), set(&["changed", "new"]));
    // Negative: an unchanged check is neither removed nor created, and each
    // half states only its own direction.
    assert!(named(&loosen, Effect::Created).is_empty());
    assert!(named(&tighten, Effect::Removed).is_empty());
    let drop = pbps_model::Change::Type(pbps_model::TypeChange::DropType {
        uid: "y_aaaaaa".parse().unwrap(),
        name: domain.clone(),
        definition: Box::new(from.clone()),
    });
    assert_eq!(
        named(&drop, Effect::Removed),
        set(&["kept", "changed", "gone"])
    );
    let create = pbps_model::Change::Type(pbps_model::TypeChange::CreateType {
        uid: "y_aaaaaa".parse().unwrap(),
        name: domain.clone(),
        definition: Box::new(to.clone()),
    });
    assert_eq!(
        named(&create, Effect::Created),
        set(&["kept", "changed", "new"])
    );
    // Negative: an enum holds no checks.
    let enum_drop = pbps_model::Change::Type(pbps_model::TypeChange::DropType {
        uid: "y_aaaaaa".parse().unwrap(),
        name: domain.clone(),
        definition: Box::new(pbps_model::ManagedType::Enum {
            values: vec!["a".into()],
        }),
    });
    assert!(enum_drop.part_effects().is_empty());
}
