//! The shapes are the ones measured on 16.15 and 18.6 (DEC-3079.1).

use super::copies_of_additions;
use pbps_model::resolver::{ObjectIdentity, ObjectOwnership, Surface};
use pbps_model::{
    Change, ChangeSet, ConstraintChange, ExclusionConstraint, Index, IndexChange, PlannedChange,
    PrimaryKey, Schema, Table, TableName, UniqueConstraint,
};
use std::collections::BTreeSet;

type Record = (ObjectIdentity, ObjectOwnership);

fn id(class: &str, name: &[&str], signature: &[&ObjectIdentity]) -> ObjectIdentity {
    ObjectIdentity {
        class: class.into(),
        name: name.iter().map(|part| (*part).to_owned()).collect(),
        signature: signature.iter().map(|part| (*part).clone()).collect(),
    }
}

fn relation(name: &str) -> ObjectIdentity {
    id("pg_class", &["app", name], &[])
}

fn constraint(table: &str, name: &str) -> ObjectIdentity {
    let namespace = id("pg_namespace", &["app"], &[]);
    id("pg_constraint", &[name], &[&namespace, &relation(table)])
}

fn depends(kind: &str, made: &ObjectIdentity, maker: &ObjectIdentity) -> ObjectIdentity {
    id("pg_depend", &[kind], &[made, maker])
}

fn held(object: ObjectIdentity) -> Record {
    (object, ObjectOwnership::Unqualified)
}

/// A record the declarations give the parent's index or exclusion `name`.
fn declared(table: &str, name: &str, object: ObjectIdentity) -> Record {
    let owner = Surface::Index {
        table: TableName::new("app", table),
        name: name.into(),
    };
    (object, ObjectOwnership::Surface(owner))
}

/// A copy `index` on `partition` of the parent's index `of`: the relation and
/// every row that describes it.
fn copy(index: &str, partition: &str, of: &str) -> Vec<ObjectIdentity> {
    let made = relation(index);
    let table = relation(partition);
    let column = id("column", &["m"], &[&table]);
    vec![
        made.clone(),
        id("pg_index", &[], &[&made]),
        id("column", &["expr"], &[&made]),
        id("pg_inherits", &[], &[&made, &relation(of)]),
        depends("P", &made, &relation(of)),
        depends("S", &made, &table),
        depends("a", &made, &column),
    ]
}

/// `app.ev` as declared after the plan: its unique constraint is `ev_z`.
fn declarations() -> Schema {
    let mut parent = Table::default();
    parent.unique.insert("ev_z".into(), unique());
    Schema {
        tables: [(TableName::new("app", "ev"), parent)].into(),
        ..Default::default()
    }
}

fn read(records: &[Record], changes: Vec<Change>) -> BTreeSet<ObjectIdentity> {
    let changes = ChangeSet {
        changes: changes.into_iter().map(PlannedChange::new).collect(),
    };
    copies_of_additions(
        records.iter().map(|(o, w)| (o, w)),
        &changes,
        &declarations(),
    )
}

fn adds_index(table: &str, name: &str) -> Change {
    Change::Index(IndexChange::AddIndex {
        table: TableName::new("app", table),
        name: name.into(),
        index: Box::new(Index {
            columns: vec![pbps_model::IndexColumn::column("m")],
            include: Vec::new(),
            unique: false,
            filter: None,
            method: Default::default(),
            storage_parameters: Default::default(),
            filegroup: None,
        }),
        clustered: false,
        rehearsal: None,
    })
}

fn exclusion() -> Box<ExclusionConstraint> {
    // Its definition is not read here.
    Box::new(ExclusionConstraint {
        method: pbps_model::IndexMethod::Btree,
        keys: Vec::new(),
        include: Vec::new(),
        filter: None,
        storage_parameters: Default::default(),
        timing: pbps_model::ExclusionTiming::Immediate,
    })
}

fn sets_exclusion(from: bool, to: bool) -> Change {
    Change::Constraint(ConstraintChange::SetExclusion {
        table: TableName::new("app", "ev"),
        name: "ev_add".into(),
        from: from.then(exclusion),
        to: to.then(exclusion),
        rehearsal: None,
    })
}

/// The parent's new index and its standing one, with a copy of each on `p1`
/// and an index of the partition's own.
fn parent_add() -> Vec<Record> {
    let own = relation("stray");
    let column = id("column", &["id"], &[&relation("p1")]);
    let mut records = vec![
        declared("ev", "ev_add", relation("ev_add")),
        declared("ev", "ev_e", relation("ev_e")),
        held(own.clone()),
        held(depends("a", &own, &column)),
    ];
    records.extend(
        copy("p1_expr_idx1", "p1", "ev_add")
            .into_iter()
            .map(held)
            .chain(copy("p1_expr_idx", "p1", "ev_e").into_iter().map(held)),
    );
    records
}

#[test]
fn the_copy_of_an_added_index_is_read_with_every_row_describing_it() {
    let found = read(&parent_add(), vec![adds_index("ev", "ev_add")]);
    // Not the parent's own index, the standing one's copy or the index of the
    // partition's own, which has no `P`.
    assert_eq!(
        found,
        copy("p1_expr_idx1", "p1", "ev_add").into_iter().collect()
    );
}

#[test]
fn a_copy_of_nothing_the_plan_adds_is_not_read() {
    let records = parent_add();
    for changes in [
        Vec::new(),
        // Another index of this parent, and one of this name on another.
        vec![adds_index("ev", "ev_other")],
        vec![adds_index("log", "ev_add")],
        // A drop adds nothing.
        vec![Change::Index(IndexChange::DropIndex {
            table: TableName::new("app", "ev"),
            name: "ev_add".into(),
        })],
        vec![sets_exclusion(true, false)],
    ] {
        assert_eq!(
            read(&records, changes.clone()),
            BTreeSet::new(),
            "{changes:?}"
        );
    }
}

/// The copy on each partition, and of the parent's own object only: what
/// depends on a copy by `P` is not one, as no partitioned partition is held.
#[test]
fn each_partitions_copy_of_an_added_index_is_read() {
    let mut records = vec![declared("ev", "ev_add", relation("ev_add"))];
    let copies: Vec<_> = copy("p1_expr_idx1", "p1", "ev_add")
        .into_iter()
        .chain(copy("p2_m_idx", "p2", "ev_add"))
        .collect();
    records.extend(copies.iter().cloned().map(held));
    records.extend(
        copy("deeper_idx", "deeper", "p1_expr_idx1")
            .into_iter()
            .map(held),
    );
    assert_eq!(
        read(&records, vec![adds_index("ev", "ev_add")]),
        copies.into_iter().collect()
    );
}

/// An exclusion's copy is a constraint and its index, and a deferrable one's
/// trigger, which only an internal dependency ties to the copied constraint.
#[test]
fn an_added_exclusions_copy_is_read_with_its_constraint_and_trigger() {
    let (parent, parent_index) = (constraint("ev", "ev_add"), relation("ev_add"));
    let (made, index) = (constraint("p1", "p1_excl1"), relation("p1_excl1"));
    let function = id("pg_proc", &["pg_catalog", "unique_key_recheck"], &[]);
    let trigger = id("pg_trigger", &[], &[&relation("p1"), &made, &function]);
    let parents = id("pg_trigger", &[], &[&relation("ev"), &parent, &function]);
    let mut expected = copy("p1_excl1", "p1", "ev_add");
    expected.extend([
        made.clone(),
        trigger.clone(),
        depends("P", &made, &parent),
        depends("S", &made, &relation("p1")),
        depends("i", &index, &made),
        depends("i", &trigger, &made),
    ]);
    let mut records = vec![
        declared("ev", "ev_add", parent.clone()),
        declared("ev", "ev_add", parent_index.clone()),
        held(parents.clone()),
        held(depends("i", &parent_index, &parent)),
        held(depends("i", &parents, &parent)),
    ];
    records.extend(expected.iter().cloned().map(held));
    let expected: BTreeSet<_> = expected.into_iter().collect();
    // Added, or put in place of one.
    for changes in [sets_exclusion(false, true), sets_exclusion(true, true)] {
        assert_eq!(read(&records, vec![changes]), expected);
    }
    // The parent's own internal parts are its change's, not copies.
    assert!(!expected.contains(&parents));
}

fn unique() -> UniqueConstraint {
    UniqueConstraint {
        columns: vec!["m".into()],
        storage_parameters: Default::default(),
        filegroup: None,
    }
}

fn primary_key(name: Option<&str>) -> PrimaryKey {
    PrimaryKey {
        name: name.map(Into::into),
        columns: vec!["m".into()],
        storage_parameters: Default::default(),
        filegroup: None,
    }
}

fn adds_unique(table: &str, name: &str) -> Change {
    Change::Constraint(ConstraintChange::AddUnique {
        table: TableName::new("app", table),
        name: name.into(),
        constraint: unique(),
        clustered: false,
    })
}

fn sets_primary_key(from: Option<PrimaryKey>, to: Option<PrimaryKey>) -> Change {
    Change::Constraint(ConstraintChange::SetPrimaryKey {
        table: TableName::new("app", "ev"),
        from,
        to,
        nonclustered: false,
    })
}

/// A key `name` of `app.ev`: the constraint and its index, which are the
/// table's records.
fn parent_key(name: &str) -> Vec<Record> {
    let owner = ObjectOwnership::Surface(Surface::Table(TableName::new("app", "ev")));
    let (key, index) = (constraint("ev", name), relation(name));
    [key.clone(), index.clone(), depends("i", &index, &key)]
        .into_iter()
        .map(|object| (object, owner.clone()))
        .collect()
}

/// The copy `name` on `partition` of the parent's key `of`: the constraint, its
/// index and every row that describes them.
fn key_copy(name: &str, partition: &str, of: &str) -> Vec<ObjectIdentity> {
    let (made, index) = (constraint(partition, name), relation(name));
    let mut records = copy(name, partition, of);
    records.extend([
        made.clone(),
        depends("P", &made, &constraint("ev", of)),
        depends("S", &made, &relation(partition)),
        depends("i", &index, &made),
    ]);
    records
}

/// `app.ev` with the unique constraint `ev_z`, a foreign key, which has no
/// index of its own, and the key `added`, each with its copy on `p1`.
fn keyed(added: &str) -> Vec<Record> {
    let owner = ObjectOwnership::Surface(Surface::Table(TableName::new("app", "ev")));
    let (foreign, cloned) = (constraint("ev", "ev_fk"), constraint("p1", "p1_fk"));
    let mut records = parent_key("ev_z");
    records.extend(parent_key(added));
    records.push((foreign.clone(), owner));
    records.extend(
        key_copy("p1_z", "p1", "ev_z")
            .into_iter()
            .chain(key_copy("p1_added", "p1", added))
            .chain([cloned.clone(), depends("P", &cloned, &foreign)])
            .map(held),
    );
    records
}

#[test]
fn the_copy_of_an_added_key_is_read_whether_or_not_the_declarations_name_it() {
    for (added, change) in [
        ("ev_a", adds_unique("ev", "ev_a")),
        (
            "ev_pk",
            sets_primary_key(None, Some(primary_key(Some("ev_pk")))),
        ),
        // The engine names it, and the unique constraint and foreign key
        // standing beside it are not it.
        ("ev_pkey1", sets_primary_key(None, Some(primary_key(None)))),
        // Put in place of one.
        (
            "ev_pk",
            sets_primary_key(
                Some(primary_key(Some("ev_old"))),
                Some(primary_key(Some("ev_pk"))),
            ),
        ),
    ] {
        assert_eq!(
            read(&keyed(added), vec![change.clone()]),
            key_copy("p1_added", "p1", added).into_iter().collect(),
            "{change:?}"
        );
    }
}

#[test]
fn a_key_the_plan_does_not_add_to_the_table_has_no_copy_read() {
    for changes in [
        // Dropped, not added.
        vec![Change::Constraint(ConstraintChange::DropUnique {
            table: TableName::new("app", "ev"),
            name: "ev_z".into(),
        })],
        vec![sets_primary_key(Some(primary_key(Some("ev_pk"))), None)],
        vec![sets_primary_key(Some(primary_key(None)), None)],
        // Another name, and this name on another table.
        vec![adds_unique("ev", "ev_other")],
        vec![adds_unique("log", "ev_z")],
    ] {
        assert_eq!(
            read(&keyed("ev_pk"), changes.clone()),
            BTreeSet::new(),
            "{changes:?}"
        );
    }
    // A constraint no declaration gives the table is not the key the plan adds,
    // whatever it is named.
    let stray: Vec<_> = parent_key("ev_a")
        .into_iter()
        .map(|(object, _)| held(object))
        .chain(key_copy("p1_added", "p1", "ev_a").into_iter().map(held))
        .collect();
    for change in [
        adds_unique("ev", "ev_a"),
        sets_primary_key(None, Some(primary_key(None))),
    ] {
        assert_eq!(read(&stray, vec![change]), BTreeSet::new());
    }
}

#[test]
fn only_a_partition_or_internal_dependency_makes_a_copy() {
    let parent = relation("ev_add");
    for kind in ["a", "n", "S", "i", "x"] {
        let made = relation("made");
        let records = vec![
            declared("ev", "ev_add", parent.clone()),
            held(made.clone()),
            held(depends(kind, &made, &parent)),
        ];
        assert_eq!(
            read(&records, vec![adds_index("ev", "ev_add")]),
            BTreeSet::new(),
            "{kind}"
        );
    }
}
