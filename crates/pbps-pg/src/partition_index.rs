//! Name allocation only; explicit rebuild recipes still refuse SQL lowering.
use pbps_diff::order::catalog::graph::Fact;
mod naming;
pub use naming::{Allocation, collect_names};
use pbps_dialect::PartitionCopy;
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
    let label = label(part);
    let mut names = Vec::new();
    if !matches!(part, IndexPart::PrimaryKey) {
        let attributes = attributes.require(&format!("{}: index attribute names", leaf.shown()))?;
        if attributes.is_empty()
            || attributes
                .iter()
                .any(|n| n.raw().is_empty() || n.raw().len() > 63)
        {
            return Err(format!("{}: invalid index attribute names", leaf.shown()));
        }
        names = attributes.iter().map(|n| n.raw()).collect();
    }
    let addition = addition(&names);
    for ordinal in 0..=unavailable.len() {
        let candidate = candidate(&leaf.name, &addition, label, ordinal);
        if !unavailable.contains(&candidate) {
            return Ok(candidate.into());
        }
    }
    unreachable!("one more distinct candidate than occupied names")
}

/// Whether the engine may name one of `copies` on `leaf` `name` (DEC-3108.1):
/// each copy's names in the order the engine tries them, as many as there are
/// copies that could want its first choice. A copy with an expression key is
/// taken to want any name of the leaf and its label, since the engine names
/// the key from the expression's text (`expr`, a function's name or a column's;
/// measured on 16.15 and 18.6).
pub fn copy_may_take(leaf: &TableName, copies: &[PartitionCopy<'_>], name: &str) -> bool {
    let named: Vec<(&str, Option<String>)> = copies
        .iter()
        .map(|copy| {
            let addition = if matches!(copy.part, IndexPart::PrimaryKey) {
                Some(String::new())
            } else {
                copy.attributes
                    .iter()
                    .map(|a| a.map(ColumnName::raw))
                    .collect::<Option<Vec<&str>>>()
                    .map(|names| {
                        let names = column_names(&names);
                        addition(&names.iter().map(String::as_str).collect::<Vec<_>>())
                    })
            };
            (label(&copy.part), addition)
        })
        .collect();
    named.iter().any(|(label, addition)| {
        let rivals = named
            .iter()
            .filter(|(l, a)| l == label && (a.is_none() || addition.is_none() || a == addition))
            .count();
        (0..rivals).any(|ordinal| match addition {
            Some(addition) => candidate(&leaf.name, addition, label, ordinal) == name,
            // The table's part is cut to no less than half the room the label leaves.
            None => {
                let label = numbered(label, ordinal);
                let keep = leaf.name.len().min((63 - label.len() - 2) / 2);
                name.starts_with(prefix(&leaf.name, keep)) && name.ends_with(&format!("_{label}"))
            }
        })
    })
}

/// `ChooseIndexName`'s label for what a copy copies.
fn label(part: &IndexPart) -> &'static str {
    match part {
        IndexPart::PrimaryKey => "pkey",
        IndexPart::Unique(_) => "key",
        IndexPart::Index(_) => "idx",
        IndexPart::Exclusion(_) => "excl",
    }
}

fn numbered(label: &str, ordinal: usize) -> String {
    if ordinal == 0 {
        label.to_owned()
    } else {
        format!("{label}{ordinal}")
    }
}

/// `ChooseRelationName`'s candidate: `makeObjectName` ([`crate::generated_name`])
/// with the retry's number on the label.
fn candidate(leaf: &str, addition: &str, label: &str, ordinal: usize) -> String {
    crate::generated_name(
        leaf,
        (!addition.is_empty()).then_some(addition),
        &numbered(label, ordinal),
    )
}

/// `ChooseIndexNameAddition`: the attribute names joined by `_`, stopping once
/// the text reaches 64 bytes.
fn addition(names: &[&str]) -> String {
    let mut addition = String::new();
    for name in names {
        if !addition.is_empty() {
            addition.push('_');
        }
        addition.push_str(name);
        if addition.len() >= 64 {
            break;
        }
    }
    addition
}

/// `ChooseIndexColumnNames`: a name met again takes the lowest number that
/// makes it new, its text cut to leave room for the number.
fn column_names(names: &[&str]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for name in names {
        let mut current = (*name).to_owned();
        let mut n = 1;
        while out.contains(&current) {
            let digits = n.to_string();
            current = format!(
                "{}{digits}",
                prefix(name, name.len().min(63 - digits.len()))
            );
            n += 1;
        }
        out.push(current);
    }
    out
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
    /// The names measured on 16.15 and 18.6 for the copies on `app.ev_2` of
    /// `app.ev`'s parts (DEC-3108.1).
    #[test]
    fn a_copys_name_is_the_one_the_engine_generates_and_no_other() {
        let leaf = TableName::new("app", "ev_2");
        let col = |n: &str| ColumnName::from(n);
        let (k, n, t, v) = (col("k"), col("n"), col("t"), col("v"));
        fn copy(part: IndexPart, attributes: Vec<Option<&ColumnName>>) -> PartitionCopy<'_> {
            PartitionCopy { part, attributes }
        }
        fn index(attributes: Vec<Option<&ColumnName>>) -> PartitionCopy<'_> {
            copy(IndexPart::Index("ix".into()), attributes)
        }
        let may = |copies: &[PartitionCopy<'_>], name| copy_may_take(&leaf, copies, name);
        assert!(may(&[index(vec![Some(&v)])], "ev_2_v_idx"));
        // Key columns, then INCLUDE columns.
        assert!(may(&[index(vec![Some(&n), Some(&t)])], "ev_2_n_t_idx"));
        // A column named again is numbered.
        assert!(may(&[index(vec![Some(&v), Some(&v)])], "ev_2_v_v1_idx"));
        // Two copies over one column: the second is numbered.
        let two = [index(vec![Some(&v)]), index(vec![Some(&v)])];
        assert!(may(&two, "ev_2_v_idx1"));
        assert!(may(
            &[copy(
                IndexPart::Exclusion("x".into()),
                vec![Some(&k), Some(&v)]
            )],
            "ev_2_k_v_excl"
        ));
        assert!(may(
            &[copy(
                IndexPart::Unique("u".into()),
                vec![Some(&k), Some(&t)]
            )],
            "ev_2_k_t_key"
        ));
        assert!(may(
            &[copy(IndexPart::PrimaryKey, vec![Some(&k)])],
            "ev_2_pkey"
        ));
        // An expression key is named from its text (`expr`, `lower`): any name of the
        // leaf and the label may be it.
        let expression = [index(vec![None])];
        assert!(may(&expression, "ev_2_lower_idx"));
        assert!(may(&expression, "ev_2_expr_idx"));
        // Negatives: a name the engine does not generate for these copies.
        assert!(!may(&[index(vec![Some(&v)])], "ev_2_v"));
        assert!(!may(&[index(vec![Some(&v)])], "ev_2_w_idx"));
        assert!(!may(&[index(vec![Some(&v)])], "ev_2_v_excl"));
        // One copy over `v` and one over `t`: nothing is numbered.
        assert!(!may(
            &[index(vec![Some(&v)]), index(vec![Some(&t)])],
            "ev_2_v_idx1"
        ));
        assert!(!may(&expression, "ev_3_lower_idx"));
        assert!(!may(&expression, "ev_2_lower_excl"));
        assert!(!may(&[], "ev_2_v_idx"));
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
