//! Name allocation only; explicit rebuild recipes still refuse SQL lowering.
use pbps_diff::order::catalog::graph::Fact;
mod naming;
pub use naming::{Allocation, collect_names};
use pbps_model::{ColumnName, IndexPart, ObjectLocalName, TableName};
use std::collections::BTreeSet;

/// `attributes` are PostgreSQL's index attribute names, including expression
/// labels and INCLUDE columns, bound to the index definition by the caller.
/// `unavailable` comes from the shared slot description at the build boundary.
pub fn clone_name(
    leaf: &TableName,
    part: &IndexPart,
    attributes: &Fact<Vec<ColumnName>>,
    unavailable: &BTreeSet<String>,
) -> Result<ObjectLocalName, String> {
    let label = match part {
        IndexPart::PrimaryKey => "pkey",
        IndexPart::Unique(_) => "key",
        IndexPart::Index(_) => "idx",
        IndexPart::Exclusion(_) => "excl",
    };
    let mut addition = String::new();
    if !matches!(part, IndexPart::PrimaryKey) {
        let attributes = attributes.require(&format!("{}: index attribute names", leaf.shown()))?;
        if attributes.is_empty()
            || attributes
                .iter()
                .any(|n| n.raw().is_empty() || n.raw().len() > 63)
        {
            return Err(format!("{}: invalid index attribute names", leaf.shown()));
        }
        for name in attributes {
            if !addition.is_empty() {
                addition.push('_');
            }
            addition.push_str(name.raw());
            if addition.len() >= 64 {
                break;
            }
        }
    }
    // PostgreSQL ChooseRelationName/makeObjectName preserve the label (and
    // retry digits), sharing the remaining byte budget between the two names.
    for ordinal in 0..=unavailable.len() {
        let label = if ordinal == 0 {
            label.to_owned()
        } else {
            format!("{label}{ordinal}")
        };
        let mut a = leaf.name.len();
        let mut b = addition.len();
        let budget = 63 - label.len() - 1 - usize::from(!addition.is_empty());
        while a + b > budget {
            if a > b {
                a -= 1;
            } else {
                b -= 1;
            }
        }
        let second = if addition.is_empty() {
            String::new()
        } else {
            format!("_{}", prefix(&addition, b))
        };
        let candidate = format!("{}{second}_{label}", prefix(&leaf.name, a));
        if !unavailable.contains(&candidate) {
            return Ok(candidate.into());
        }
    }
    unreachable!("one more distinct candidate than occupied names")
}

/// Whether `name` has the form [`clone_name`] gives the engine's own copy on
/// `leaf` (DEC-3108.1): the leaf's name, `_`, anything, and the label with the
/// number of a retry, if any. Which name a copy takes depends on the names
/// taken when it is built, so the form is asked, never one name. The leaf's
/// name is cut to share the room the label leaves with the columns' names, and
/// keeps no less than half of it, at a character boundary (measured on 16.15
/// and 18.6: a 55-byte leaf keeps 29 bytes before `_idx`, two-byte characters
/// 28).
pub fn copy_name_form(leaf: &TableName, name: &str) -> bool {
    let stem = name.trim_end_matches(|c: char| c.is_ascii_digit());
    let retry = name.len() - stem.len();
    ["idx", "key", "pkey", "excl"].iter().any(|label| {
        stem.strip_suffix(label)
            .and_then(|head| head.strip_suffix('_'))
            .is_some_and(|head| {
                let room = 63usize.saturating_sub(label.len() + retry + 2);
                let least = prefix(&leaf.name, leaf.name.len().min(room / 2)).len();
                (least..=leaf.name.len())
                    .filter(|&kept| leaf.name.is_char_boundary(kept))
                    .any(|kept| {
                        head.strip_prefix(&leaf.name[..kept])
                            .is_some_and(|rest| rest.is_empty() || rest.starts_with('_'))
                    })
            })
    })
}

fn prefix(s: &str, mut bytes: usize) -> &str {
    while !s.is_char_boundary(bytes) {
        bytes -= 1;
    }
    &s[..bytes]
}

#[cfg(test)]
mod tests {
    use super::*;
    /// The copy names measured on 16.15 and 18.6 (DEC-3108.1), and every name
    /// [`clone_name`] gives, short or cut to 63 bytes, numbered or not, have the
    /// form. Negatives: another leaf's, a leaf that only begins with this one's,
    /// another label, no label, no `_` before it.
    #[test]
    fn a_copys_name_has_the_form_and_no_other_name_has() {
        let ev_2 = TableName::new("app", "ev_2");
        for name in [
            "ev_2_v_idx",
            "ev_2_v_idx1",
            "ev_2_n_t_idx",
            "ev_2_v_v1_idx",
            "ev_2_expr_idx",
            "ev_2_k_v_excl",
            "ev_2_k_t_key",
            "ev_2_pkey",
            "ev_2_pkey2",
        ] {
            assert!(copy_name_form(&ev_2, name), "{name}");
        }
        let a55 = TableName::new("app", "a".repeat(55));
        let wide = TableName::new("app", "é".repeat(31));
        let c50 = "c".repeat(50);
        for (leaf, name) in [
            (&a55, format!("{}_{}_idx", "a".repeat(29), "c".repeat(29))),
            (&a55, format!("{}_{}_idx1", "a".repeat(29), "c".repeat(28))),
            (&a55, format!("{}_pkey", "a".repeat(55))),
            (&a55, format!("{}_k_{}_key", "a".repeat(29), "c".repeat(27))),
            (&wide, format!("{}_{}_idx", "é".repeat(14), "c".repeat(29))),
            (&wide, format!("{}_pkey", "é".repeat(29))),
        ] {
            assert!(copy_name_form(leaf, &name), "{name}");
        }
        let parts = [
            IndexPart::PrimaryKey,
            IndexPart::Unique("u".into()),
            IndexPart::Index("x".into()),
            IndexPart::Exclusion("x".into()),
        ];
        for leaf in [&ev_2, &a55, &wide, &TableName::new("app", "b".repeat(63))] {
            for part in &parts {
                for names in [vec!["v".into()], vec![c50.clone().into(), "k".into()]] {
                    let mut occupied = BTreeSet::new();
                    for _ in 0..12 {
                        let name = clone_name(leaf, part, &Fact::Present(names.clone()), &occupied)
                            .unwrap()
                            .raw()
                            .to_owned();
                        assert!(copy_name_form(leaf, &name), "{leaf:?} {name}");
                        occupied.insert(name);
                    }
                }
            }
        }
        for name in [
            "ev_3_v_idx",
            "ev_20_v_idx",
            "ev_2_v_index",
            "ev_2_v",
            "ev_2_vidx",
            "ev_2_v_excl_own",
            "own_ev_2_v_idx",
        ] {
            assert!(!copy_name_form(&ev_2, name), "{name}");
        }
        assert!(!copy_name_form(&a55, &format!("{}_c_idx", "a".repeat(28))));
    }

    #[test]
    fn final_leaf_names_keep_expression_labels_suffixes_and_utf8_boundaries() {
        let leaf = TableName::new("app", "p1");
        let names = Fact::Present(vec!["expr".into(), "lower".into(), "coalesce".into()]);
        let part = IndexPart::Index("parent_idx".into());
        let occupied = [
            "p1_expr_lower_coalesce_idx".into(),
            "p1_expr_lower_coalesce_idx1".into(),
        ]
        .into();
        assert_eq!(
            clone_name(&leaf, &part, &names, &occupied).unwrap().raw(),
            "p1_expr_lower_coalesce_idx2"
        );
        let long = TableName::new("app", "ä".repeat(31));
        let n = clone_name(
            &long,
            &part,
            &Fact::Present(vec!["ä".repeat(31).into()]),
            &BTreeSet::new(),
        )
        .unwrap();
        assert!(n.raw().len() <= 63 && n.raw().ends_with("_idx"));
        for facts in [
            Fact::Absent,
            Fact::Unreadable("42501".into()),
            Fact::Present(vec![]),
        ] {
            assert!(
                clone_name(&leaf, &part, &facts, &BTreeSet::new())
                    .unwrap_err()
                    .contains("app.p1")
            );
        }
    }
}
