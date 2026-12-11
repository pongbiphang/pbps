//! Name allocation only; explicit rebuild recipes still refuse SQL lowering.
use pbps_diff::order::catalog::graph::Fact;
mod label;
mod naming;
pub use naming::{Allocation, collect_names};
use pbps_dialect::PartitionCopy;
use pbps_model::{ColumnName, IndexKey, IndexPart, ObjectLocalName, TableName};
use std::collections::{BTreeMap, BTreeSet};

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
        addition = joined(attributes);
    }
    // PostgreSQL ChooseRelationName/makeObjectName preserve the label (and
    // retry digits), sharing the remaining byte budget between the two names.
    for ordinal in 0..=unavailable.len() {
        let candidate = retry(leaf, &addition, label, ordinal);
        if !unavailable.contains(&candidate) {
            return Ok(candidate.into());
        }
    }
    unreachable!("one more distinct candidate than occupied names")
}

/// The name `ChooseRelationName` tries for the `ordinal`th time: the label
/// alone first, then numbered from 1, the leaf's and the columns' names cut
/// again to fit each (`makeObjectName`).
fn retry(leaf: &TableName, addition: &str, label: &str, ordinal: usize) -> String {
    let label = if ordinal == 0 {
        label.to_owned()
    } else {
        format!("{label}{ordinal}")
    };
    crate::generated_name(
        &leaf.name,
        (!addition.is_empty()).then_some(addition),
        &label,
    )
}

/// `ChooseIndexNameAddition`: the attribute names joined by `_`, stopping once
/// the name is past the 63 bytes the result is cut to anyway.
fn joined(attributes: &[ColumnName]) -> String {
    let mut addition = String::new();
    for name in attributes {
        if !addition.is_empty() {
            addition.push('_');
        }
        addition.push_str(name.raw());
        if addition.len() >= 64 {
            break;
        }
    }
    addition
}

/// `ChooseIndexColumnNames`: each key's name, a repeated one numbered from 1,
/// cut to leave room for the number.
pub(crate) fn distinct(keys: impl IntoIterator<Item = ColumnName>) -> Vec<ColumnName> {
    let mut names = Vec::<ColumnName>::new();
    for key in keys {
        let mut name = key.clone();
        let mut suffix = 0;
        while names.contains(&name) {
            suffix += 1;
            let digits = suffix.to_string();
            let stem = prefix(key.raw(), (63 - digits.len()).min(key.raw().len()));
            name = format!("{stem}{digits}").into();
        }
        names.push(name);
    }
    names
}

/// Of `asked`, retries by the stem [`copy_retry`] reads, the names PostgreSQL
/// gives its copy of `copy` on the partition `leaf` (DEC-3108.1):
/// `ChooseRelationName(leaf, column part, label)`, the column part the parent's
/// index attribute names, the label numbered for a retry. Measured on 16.15 and
/// 18.6: a copy takes the parent's attribute names, `INCLUDE` columns among
/// them, and an expression's as [`label::of`] reads it; `ev_2_v_idx`,
/// `ev_2_v_idx1`, `ev_2_lower_idx`, `ev_2_expr_w_idx`, `ev_2_k_w_note_key`,
/// `ev_2_pkey`.
pub fn copy_names(
    leaf: &TableName,
    copy: &PartitionCopy<'_>,
    asked: &BTreeMap<&str, BTreeSet<usize>>,
) -> Vec<String> {
    let key = |k: &IndexKey| match k {
        IndexKey::Column(column) => column.clone(),
        IndexKey::Expression(text) => label::of(text).into(),
    };
    let (label, keys): (_, Vec<ColumnName>) = match copy {
        PartitionCopy::PrimaryKey => ("pkey", Vec::new()),
        PartitionCopy::Unique(unique) => ("key", unique.columns.clone()),
        PartitionCopy::Index(index) => (
            "idx",
            index
                .columns
                .iter()
                .map(|c| key(&c.key))
                .chain(index.include.iter().cloned())
                .collect(),
        ),
        PartitionCopy::Exclusion(exclusion) => (
            "excl",
            exclusion
                .keys
                .iter()
                .map(|k| key(&k.key.key))
                .chain(exclusion.include.iter().cloned())
                .collect(),
        ),
    };
    let addition = joined(&distinct(keys));
    // A retry's number cuts the leaf's and the columns' names again only by its
    // width, so the retries spelled with as many digits share one stem: a name
    // is made for each width and for each retry asked, never for each retry of
    // the schema.
    let width = |r: usize| r.checked_ilog10().map_or(0, |w| w as usize + 1);
    (0..=width(usize::MAX))
        .flat_map(|w| {
            let first = w.checked_sub(1).map_or(0, |e| 10usize.pow(e as u32));
            let named = retry(leaf, &addition, label, first);
            let stem = named.trim_end_matches(|c: char| c.is_ascii_digit());
            let retries = asked.get(stem).into_iter().flatten();
            retries
                .filter(move |&&r| width(r) == w)
                .map(move |&r| match r {
                    0 => stem.to_owned(),
                    r => format!("{stem}{r}"),
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

/// The stem and retry of a copy's name `name` would be: its trailing number,
/// from 1 with no leading zero, or 0 for none, after a stem that ends in a
/// copy's label, which `makeObjectName` keeps whole; none for any other name.
pub fn copy_retry(name: &str) -> Option<(&str, usize)> {
    let stem = name.trim_end_matches(|c: char| c.is_ascii_digit());
    if !["_idx", "_key", "_pkey", "_excl"]
        .iter()
        .any(|label| stem.ends_with(label))
    {
        return None;
    }
    let retry = match &name[stem.len()..] {
        "" => 0,
        digits if digits.starts_with('0') => return None,
        digits => digits.parse().ok()?,
    };
    Some((stem, retry))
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

    /// Whether `name` is one of `copy`'s on `leaf`, asked as the differ asks.
    fn names_copy(leaf: &TableName, copy: &PartitionCopy<'_>, name: &str) -> bool {
        copy_retry(name).is_some_and(|(stem, r)| {
            copy_names(leaf, copy, &BTreeMap::from([(stem, BTreeSet::from([r]))])) == [name]
        })
    }

    /// A copy is named at the names asked of it alone, each once, whatever
    /// else its schema asks (round 7 of #3435): of `ev_2_v_idx`, `..1` and
    /// `..12` asked beside another column's and another leaf's, `ev_2`'s copy over
    /// `v` takes those three. Negatives: a name with no copy's label is read
    /// as none, and nothing asked names nothing.
    #[test]
    fn a_copy_is_named_at_the_names_asked_of_it_alone() {
        let v = index(&["v"], &[]);
        let ev_2 = TableName::new("app", "ev_2");
        let asked = [
            "ev_2_v_idx",
            "ev_2_v_idx1",
            "ev_2_v_idx12",
            "ev_2_w_idx3",
            "ev_3_v_idx7",
        ]
        .into_iter()
        .filter_map(copy_retry)
        .fold(BTreeMap::<_, BTreeSet<_>>::new(), |mut m, (stem, r)| {
            m.entry(stem).or_default().insert(r);
            m
        });
        assert_eq!(
            copy_names(&ev_2, &PartitionCopy::Index(&v), &asked),
            ["ev_2_v_idx", "ev_2_v_idx1", "ev_2_v_idx12"]
        );
        for name in ["own_1", "own_12", "ev_2_v_idx_own", "ev_2_v_index1"] {
            assert_eq!(copy_retry(name), None, "{name}");
        }
        assert!(copy_names(&ev_2, &PartitionCopy::Index(&v), &BTreeMap::new()).is_empty());
    }

    fn index(keys: &[&str], include: &[&str]) -> pbps_model::Index {
        pbps_model::Index {
            columns: keys
                .iter()
                .map(|k| match k.strip_prefix('=') {
                    Some(text) => pbps_model::IndexColumn {
                        key: IndexKey::Expression(text.into()),
                        ..pbps_model::IndexColumn::column("x")
                    },
                    None => pbps_model::IndexColumn::column(*k),
                })
                .collect(),
            include: include.iter().map(|&c| c.into()).collect(),
            unique: false,
            filter: None,
            method: Default::default(),
            storage_parameters: Default::default(),
            filegroup: None,
        }
    }

    /// The names of the copies measured on 16.15 and 18.6 (DEC-3108.1) are each
    /// their own copy's, first or retried, and no other copy's; and every name
    /// [`clone_name`] gives, short or cut to 63 bytes, is its copy's. Negatives:
    /// another leaf's, another label's, another column part's, a retry spelled
    /// `01`, no label.
    #[test]
    fn a_copys_name_is_its_own_copys_and_no_other_copys() {
        let ev_2 = TableName::new("app", "ev_2");
        let unique = pbps_model::UniqueConstraint {
            columns: vec!["k".into(), "w".into()],
            storage_parameters: Default::default(),
            filegroup: None,
        };
        let v = index(&["v"], &[]);
        let copies = [
            (PartitionCopy::Index(&v), "ev_2_v_idx"),
            (PartitionCopy::Index(&v), "ev_2_v_idx1"),
            (PartitionCopy::Index(&v), "ev_2_v_idx12"),
            (
                PartitionCopy::Index(&index(&["v", "v"], &[])),
                "ev_2_v_v1_idx",
            ),
            (
                PartitionCopy::Index(&index(&["w"], &["note"])),
                "ev_2_w_note_idx",
            ),
            (
                PartitionCopy::Index(&index(&["=lower(w)"], &[])),
                "ev_2_lower_idx",
            ),
            (
                PartitionCopy::Index(&index(&["=(v+1)", "w"], &[])),
                "ev_2_expr_w_idx",
            ),
            (
                PartitionCopy::Index(&index(&["=lower(w)", "=lower(note)"], &[])),
                "ev_2_lower_lower1_idx",
            ),
            (
                PartitionCopy::Index(&index(&["=(w || note)"], &[])),
                "ev_2_expr_idx",
            ),
            // A column named `at`, unquoted or quoted (round 6 of #3435).
            (
                PartitionCopy::Index(&index(&["=at::varchar"], &[])),
                "ev_2_at_idx",
            ),
            (
                PartitionCopy::Index(&index(&["=\"at\"::varchar"], &[])),
                "ev_2_at_idx",
            ),
            (PartitionCopy::Unique(&unique), "ev_2_k_w_key"),
            (PartitionCopy::PrimaryKey, "ev_2_pkey"),
            (PartitionCopy::PrimaryKey, "ev_2_pkey2"),
        ];
        for (copy, name) in &copies {
            assert!(names_copy(&ev_2, copy, name), "{name}");
            for (other, other_name) in &copies {
                if other_name.trim_end_matches(|c: char| c.is_ascii_digit())
                    != name.trim_end_matches(|c: char| c.is_ascii_digit())
                {
                    assert!(!names_copy(&ev_2, other, name), "{name} as {other_name}");
                }
            }
        }
        // Cut to 63 bytes, a leaf's name by half where the columns' is as long.
        let a55 = TableName::new("app", "a".repeat(55));
        let wide = TableName::new("app", "é".repeat(31));
        let c50 = "c".repeat(50);
        let long = index(&[&c50], &[]);
        for (leaf, name) in [
            (&a55, format!("{}_{}_idx", "a".repeat(29), "c".repeat(29))),
            (&a55, format!("{}_{}_idx1", "a".repeat(29), "c".repeat(28))),
            (&wide, format!("{}_{}_idx", "é".repeat(14), "c".repeat(29))),
        ] {
            assert!(
                names_copy(leaf, &PartitionCopy::Index(&long), &name),
                "{name}"
            );
        }
        assert!(names_copy(
            &a55,
            &PartitionCopy::PrimaryKey,
            &format!("{}_pkey", "a".repeat(55))
        ));
        for name in [
            "ev_3_v_idx",
            "ev_20_v_idx",
            "ev_2_v_index",
            "ev_2_v",
            "ev_2_v_idx01",
            "ev_2_w_idx",
            "ev_2_v_key",
            "ev_2_v_excl",
            "ev_2_note_idx",
            "own_ev_2_v_idx",
        ] {
            assert!(
                !names_copy(&ev_2, &PartitionCopy::Index(&v), name),
                "{name}"
            );
        }
        let parts = [
            (IndexPart::PrimaryKey, "pkey"),
            (IndexPart::Index("x".into()), "idx"),
        ];
        for leaf in [&ev_2, &a55, &wide, &TableName::new("app", "b".repeat(63))] {
            for (part, _) in &parts {
                for keys in [vec!["v"], vec![c50.as_str(), "k"]] {
                    let copy = index(&keys, &[]);
                    let copy = match part {
                        IndexPart::PrimaryKey => PartitionCopy::PrimaryKey,
                        IndexPart::Index(_) | IndexPart::Unique(_) | IndexPart::Exclusion(_) => {
                            PartitionCopy::Index(&copy)
                        }
                    };
                    let names: Vec<ColumnName> = keys.iter().map(|&k| k.into()).collect();
                    let mut occupied = BTreeSet::new();
                    for _ in 0..12 {
                        let name = clone_name(leaf, part, &Fact::Present(names.clone()), &occupied)
                            .unwrap()
                            .raw()
                            .to_owned();
                        assert!(names_copy(leaf, &copy, &name), "{leaf:?} {name}");
                        occupied.insert(name);
                    }
                }
            }
        }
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
