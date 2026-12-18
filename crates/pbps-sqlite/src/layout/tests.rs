use pbps_model::{
    CheckConstraint, Column, ForeignKey, Index, IndexColumn, ObjectLocalName, PrimaryKey,
    ReferentialAction, StoredKey, StoredLayout, Table, TableName, UniqueConstraint,
};

use super::{arranged, matched};

fn local(name: &str) -> ObjectLocalName {
    ObjectLocalName::new(name)
}

fn locals(names: &[&str]) -> Vec<ObjectLocalName> {
    names.iter().map(|name| local(name)).collect()
}

fn unique(name: &str) -> StoredKey {
    StoredKey::Unique(local(name))
}

const PK: StoredKey = StoredKey::Primary;

/// A table of integer columns `a`, `b` and `c`.
fn table() -> Table {
    let mut table = Table::default();
    for column in ["a", "b", "c"] {
        let ty = "integer".parse().expect("a type");
        table.columns.insert(column.into(), Column::new(ty));
    }
    table
}

fn keyed(primary: Option<&[&str]>, uniques: &[(&str, &[&str])]) -> Table {
    let columns = |names: &[&str]| names.iter().map(|name| (*name).into()).collect();
    let mut table = table();
    table.primary_key = primary.map(|names| PrimaryKey {
        name: None,
        columns: columns(names),
        storage_parameters: Default::default(),
        filegroup: None,
    });
    for (name, over) in uniques {
        let constraint = UniqueConstraint {
            columns: columns(over),
            storage_parameters: Default::default(),
            filegroup: None,
        };
        table.unique.insert(local(name), constraint);
    }
    table
}

fn checks(named: &[(&str, &str)]) -> Table {
    let mut table = table();
    for (name, expression) in named {
        let check = CheckConstraint {
            expression: (*expression).to_owned(),
        };
        table.checks.insert(local(name), check);
    }
    table
}

fn indexed(named: &[(&str, &str)]) -> Table {
    let mut table = table();
    for (name, column) in named {
        let index = Index {
            columns: vec![IndexColumn::column(*column)],
            include: Vec::new(),
            unique: true,
            filter: None,
            method: Default::default(),
            storage_parameters: Default::default(),
            filegroup: None,
        };
        table.indexes.insert(local(name), index);
    }
    table
}

/// Where `written` is arranged, the database holding `before` as `layout`
/// says.
fn written_as(layout: StoredLayout, before: &Table, written: &Table) -> StoredLayout {
    assert_eq!(layout.fits(before), Ok(()));
    let order = arranged(&layout, before, written);
    assert_eq!(order.fits(written), Ok(()));
    order
}

fn checks_after(stored: &[&str], before: &Table, written: &Table) -> Vec<ObjectLocalName> {
    let layout = StoredLayout {
        checks: locals(stored),
        ..Default::default()
    };
    written_as(layout, before, written).checks
}

fn keys_after(stored: &[StoredKey], before: &Table, written: &Table) -> Vec<StoredKey> {
    let layout = StoredLayout {
        keys: stored.to_vec(),
        ..Default::default()
    };
    written_as(layout, before, written).keys
}

#[test]
fn what_stays_keeps_the_stored_order_and_what_is_added_follows_in_name_order() {
    let before = checks(&[("a", "a > 0"), ("b", "b > 0"), ("c", "c > 0")]);
    let stored = ["c", "a", "b"];
    assert_eq!(checks_after(&stored, &before, &before), locals(&stored));
    let written = checks(&[
        ("a", "a > 0"),
        ("c", "c > 0"),
        ("d", "a > 4"),
        ("0", "a > 5"),
    ]);
    assert_eq!(
        checks_after(&stored, &before, &written),
        locals(&["c", "a", "0", "d"])
    );
}

#[test]
fn a_rename_and_a_change_under_one_name_take_the_place_of_what_stood() {
    let before = checks(&[("a", "a > 0"), ("b", "b > 0"), ("c", "c > 0")]);
    let stored = ["c", "b", "a"];
    // `b` is renamed, and `c` is changed.
    let written = checks(&[("a", "a > 0"), ("c", "c > 1"), ("z", "b > 0")]);
    assert_eq!(
        checks_after(&stored, &before, &written),
        locals(&["c", "z", "a"])
    );
    // Negative: another name over another definition is neither.
    let written = checks(&[("a", "a > 0"), ("0", "a > 7")]);
    assert_eq!(
        checks_after(&stored, &before, &written),
        locals(&["a", "0"])
    );
}

#[test]
fn indexes_keep_the_order_they_were_made_in() {
    let before = indexed(&[("a", "a"), ("b", "b"), ("c", "c")]);
    let layout = StoredLayout {
        indexes: locals(&["b", "c", "a"]),
        ..Default::default()
    };
    let written = indexed(&[("a", "a"), ("b", "b"), ("c", "c"), ("0", "a")]);
    assert_eq!(
        written_as(layout, &before, &written).indexes,
        locals(&["b", "c", "a", "0"])
    );
}

/// Keys over one list of columns share the index of the first of them.
#[test]
fn dropping_the_first_of_two_equal_keys_keeps_the_rule_where_it_stood() {
    let before = keyed(None, &[("u1", &["a"]), ("u2", &["b"]), ("u3", &["A"])]);
    let stored = [unique("u1"), unique("u2"), unique("u3")];
    assert_eq!(keys_after(&stored, &before, &before), stored);
    let without_first = keyed(None, &[("u2", &["b"]), ("u3", &["A"])]);
    assert_eq!(
        keys_after(&stored, &before, &without_first),
        [unique("u3"), unique("u2")]
    );
    // Negative: dropping the second moves nothing.
    let without_second = keyed(None, &[("u1", &["a"]), ("u2", &["b"])]);
    assert_eq!(
        keys_after(&stored, &before, &without_second),
        [unique("u1"), unique("u2")]
    );
}

#[test]
fn a_key_added_over_columns_that_had_a_rule_takes_that_rules_place() {
    // The primary key goes and a unique constraint over its column comes.
    let before = keyed(Some(&["b", "a"]), &[("u", &["c"])]);
    let written = keyed(None, &[("n", &["b", "a"]), ("u", &["c"])]);
    assert_eq!(
        keys_after(&[PK, unique("u")], &before, &written),
        [unique("n"), unique("u")]
    );
    // Another order of the columns is another index, so it is added.
    let written = keyed(None, &[("n", &["a", "b"]), ("u", &["c"])]);
    assert_eq!(
        keys_after(&[PK, unique("u")], &before, &written),
        [unique("u"), unique("n")]
    );
    // One changed under its name to columns nothing stood over takes its
    // place; the rule that stood on keeps its own.
    let before = keyed(None, &[("u1", &["a"]), ("u3", &["a"])]);
    let written = keyed(None, &[("u1", &["c"]), ("u3", &["a"])]);
    assert_eq!(
        keys_after(&[unique("u1"), unique("u3")], &before, &written),
        [unique("u3"), unique("u1")]
    );
}

/// The rowid takes no index, so it is no part of the keys that share one.
#[test]
fn the_rowid_key_takes_no_part_in_the_keys_over_one_list_of_columns() {
    // `a` is the integer primary key, so it is the rowid.
    let rowid = keyed(Some(&["a"]), &[("ua", &["a"]), ("ub", &["b"])]);
    let stored = [PK, unique("ub"), unique("ua")];
    // Grouped with the rowid, `ua` would move ahead of `ub`.
    assert_eq!(keys_after(&stored, &rowid, &rowid), stored);
    // Nor does a rowid that goes give its place to an index that comes.
    let before = keyed(Some(&["a"]), &[("ub", &["b"])]);
    let written = keyed(None, &[("ua", &["a"]), ("ub", &["b"])]);
    assert_eq!(
        keys_after(&[PK, unique("ub")], &before, &written),
        [unique("ub"), unique("ua")]
    );
    // Negative: where the key is not the rowid, its columns are a rule like
    // any other.
    let composite = keyed(Some(&["a", "b"]), &[("u", &["c"]), ("v", &["a", "b"])]);
    let without = keyed(None, &[("u", &["c"]), ("v", &["a", "b"])]);
    assert_eq!(
        keys_after(&[PK, unique("u"), unique("v")], &composite, &without),
        [unique("v"), unique("u")]
    );
}

#[test]
fn a_standing_item_goes_by_name_and_definition_then_by_definition_from_the_last_made() {
    let at = |stored: &[(Option<&str>, char)], written: &[(&str, char)]| {
        matched(stored, written, |s, w| s.0 == Some(w.0), |s, w| s.1 == w.1)
    };
    let (z, a, b) = ((Some("z"), 'x'), (Some("a"), 'y'), (Some("b"), 'x'));
    let written = [("a", 'y'), ("b", 'x')];
    // A survivor keeps its own, whether the dropped twin is older or newer.
    assert_eq!(at(&[z, a, b], &written), [None, Some(0), Some(1)]);
    assert_eq!(at(&[b, a, z], &written), [Some(1), Some(0), None]);
    // Of twins both renamed, the one made last keeps the place.
    assert_eq!(at(&[z, b], &[("w", 'x')]), [None, Some(0)]);
    let unnamed = (None, 'x');
    assert_eq!(
        at(&[unnamed, unnamed], &[("u", 'x'), ("v", 'x')]),
        [Some(0), Some(1)]
    );
    // A survivor is taken before a rename of its definition.
    assert_eq!(at(&[b, z], &[("b", 'x'), ("n", 'x')]), [Some(0), Some(1)]);
    // The same name over another definition is another thing.
    assert_eq!(at(&[a], &[("a", 'x')]), [None]);
    assert_eq!(at(&[b, a], &[("b", 'y'), ("a", 'x')]), [Some(1), Some(0)]);
    assert_eq!(at(&[a], &[]), [None]);
}

/// A table whose foreign keys are over `a` and `b` to `parent`, each as
/// `(name, from, to, on_delete)`.
fn keys_to(parent: &str, keys: &[(&str, [&str; 2], [&str; 2], ReferentialAction)]) -> Table {
    let mut table = table();
    for (name, from, to, on_delete) in keys {
        let columns = |names: &[&str; 2]| names.iter().map(|name| (*name).into()).collect();
        let key = ForeignKey {
            columns: columns(from),
            references_table: TableName::new("main", parent),
            references_columns: columns(to),
            on_delete: *on_delete,
            on_update: ReferentialAction::NoAction,
        };
        table.foreign_keys.insert(local(name), key);
    }
    table
}

/// SQLite acts on the keys in the order of their clauses, and holds the pairs
/// of a composite key, not the order they are listed in.
#[test]
fn a_renamed_foreign_key_written_with_its_pairs_in_another_order_keeps_its_place() {
    use ReferentialAction::{Cascade, Restrict};
    let ab = ["a", "b"];
    let xy = ["x", "y"];
    let before = keys_to("p", &[("c", ab, xy, Cascade), ("r", ab, xy, Restrict)]);
    let layout = StoredLayout {
        foreign_keys: locals(&["c", "r"]),
        ..Default::default()
    };
    let after = |parent, from, to, on_delete| {
        let written = keys_to(
            parent,
            &[("r", ab, xy, Restrict), ("z", from, to, on_delete)],
        );
        written_as(layout.clone(), &before, &written).foreign_keys
    };
    let kept = locals(&["z", "r"]);
    let last = locals(&["r", "z"]);
    assert_eq!(after("p", ["b", "a"], ["y", "x"], Cascade), kept);
    assert_eq!(after("P", ["B", "a"], ["y", "X"], Cascade), kept);
    // The same columns paired differently are a new key, and so is another
    // parent.
    assert_eq!(after("p", ab, ["y", "x"], Cascade), last);
    assert_eq!(after("q", ["b", "a"], ["y", "x"], Cascade), last);
    // Renamed and its action edited in one plan (#3314): the model holds no
    // identity for a key, so this is a drop and an add, and it keeps the place
    // the key it stands for had, which decides what a delete on the parent does.
    assert_eq!(after("p", ["b", "a"], ["y", "x"], Restrict), kept);
}

/// Of two identical checks the first declared is evaluated first.
#[test]
fn identical_checks_collapsed_into_one_take_the_earliest_place() {
    let before = checks(&[("c", "a <> 0"), ("b", "abs(b) > 0"), ("a", "a <> 0")]);
    let stored = ["c", "b", "a"];
    let written = checks(&[("n", "a <> 0"), ("b", "abs(b) > 0")]);
    assert_eq!(
        checks_after(&stored, &before, &written),
        locals(&["n", "b"])
    );
    // A copy that keeps its name keeps its own place, at either end.
    assert_eq!(checks_after(&stored, &before, &before), locals(&stored));
    let later = checks(&[("a", "a <> 0"), ("b", "abs(b) > 0")]);
    assert_eq!(checks_after(&stored, &before, &later), locals(&["b", "a"]));
}

/// Of two identical indexes or foreign keys the last acts first, and keys over
/// one list of columns share the index of the first of them.
#[test]
fn identical_parts_of_the_other_kinds_collapsed_into_one_take_the_place_that_acts() {
    let before = indexed(&[("c", "a"), ("b", "b"), ("a", "a")]);
    let layout = StoredLayout {
        indexes: locals(&["c", "b", "a"]),
        ..Default::default()
    };
    let written = indexed(&[("n", "a"), ("b", "b")]);
    let order = written_as(layout, &before, &written);
    assert_eq!(order.indexes, locals(&["b", "n"]));

    use ReferentialAction::{Cascade, Restrict};
    let (ab, xy) = (["a", "b"], ["x", "y"]);
    let twice = [
        ("c", ab, xy, Cascade),
        ("r", ab, xy, Restrict),
        ("d", ab, xy, Cascade),
    ];
    let once = [("n", ab, xy, Cascade), ("r", ab, xy, Restrict)];
    let layout = StoredLayout {
        foreign_keys: locals(&["c", "r", "d"]),
        ..Default::default()
    };
    let order = written_as(layout, &keys_to("p", &twice), &keys_to("p", &once));
    assert_eq!(order.foreign_keys, locals(&["r", "n"]));

    let before = keyed(None, &[("u1", &["a"]), ("u2", &["b"]), ("u3", &["a"])]);
    let written = keyed(None, &[("n", &["a"]), ("u2", &["b"])]);
    let stored = [unique("u1"), unique("u2"), unique("u3")];
    assert_eq!(
        keys_after(&stored, &before, &written),
        [unique("n"), unique("u2")]
    );
}

/// The pairing of an edited key takes only what no definition or name matched:
/// keys that restate stored ones need no kin, and a check, which has none, goes
/// last when it is renamed and edited.
#[test]
fn only_what_no_definition_matched_is_paired_by_kin() {
    use ReferentialAction::{Cascade, Restrict};
    let (ab, xy) = (["a", "b"], ["x", "y"]);
    let before = keys_to("p", &[("c", ab, xy, Cascade), ("r", ab, xy, Restrict)]);
    let layout = StoredLayout {
        foreign_keys: locals(&["c", "r"]),
        ..Default::default()
    };
    let written = keys_to("p", &[("n", ab, xy, Restrict), ("m", ab, xy, Cascade)]);
    let order = written_as(layout.clone(), &before, &written).foreign_keys;
    // Each takes the place of the stored key it restates, which needs no kin.
    assert_eq!(order, locals(&["m", "n"]));
    // A key renamed and edited, when it is the only one of its pairs, keeps its
    // place ahead of a key that stands; without the pairing it would go last.
    let xz = ["x", "z"];
    let before = keys_to("p", &[("c", ab, xy, Cascade), ("d", ab, xz, Cascade)]);
    let layout = StoredLayout {
        foreign_keys: locals(&["c", "d"]),
        ..Default::default()
    };
    let written = keys_to("p", &[("d", ab, xz, Cascade), ("n", ab, xy, Restrict)]);
    assert_eq!(
        written_as(layout, &before, &written).foreign_keys,
        locals(&["n", "d"])
    );
    // A check renamed and edited has no kin: it goes last.
    let before = checks(&[("a", "a > 0"), ("b", "b > 0")]);
    let written = checks(&[("a", "a > 0"), ("z", "b > 1")]);
    assert_eq!(
        checks_after(&["b", "a"], &before, &written),
        locals(&["a", "z"])
    );
}
