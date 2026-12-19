use super::*;
use crate::{
    Change, ChangeSet, CheckConstraint, Column, ForeignKey, IdsFile, Index, IndexColumn,
    PlanBaseline, PlanOrigin, PlannedChange, PrimaryKey, ReferentialAction, SavedPlan, TableChange,
    TableName, UniqueConstraint,
};

fn local(name: &str) -> ObjectLocalName {
    ObjectLocalName::new(name)
}

/// One or two parts of every kind.
fn full() -> Table {
    let mut table = Table::default();
    for column in ["a", "b"] {
        let ty = "integer".parse().expect("a type");
        table.columns.insert(column.into(), Column::new(ty));
    }
    table.primary_key = Some(PrimaryKey {
        name: None,
        columns: vec!["a".into()],
        storage_parameters: Default::default(),
        filegroup: None,
    });
    for name in ["u1", "u2"] {
        let unique = UniqueConstraint {
            columns: vec!["b".into()],
            storage_parameters: Default::default(),
            filegroup: None,
        };
        table.unique.insert(local(name), unique);
    }
    let check = CheckConstraint {
        expression: "a > 0".into(),
    };
    table.checks.insert(local("c"), check);
    let key = ForeignKey {
        columns: vec!["b".into()],
        references_table: TableName::new("main", "p"),
        references_columns: vec!["id".into()],
        on_delete: ReferentialAction::NoAction,
        on_update: ReferentialAction::NoAction,
    };
    table.foreign_keys.insert(local("f"), key);
    for name in ["i", "j"] {
        let index = Index {
            columns: vec![IndexColumn::column("a")],
            include: Vec::new(),
            unique: false,
            filter: None,
            method: Default::default(),
            storage_parameters: Default::default(),
            filegroup: None,
        };
        table.indexes.insert(local(name), index);
    }
    table
}

#[test]
fn the_order_by_name_puts_the_primary_key_first_and_fits_its_table() {
    let table = full();
    let layout = StoredLayout::by_name(&table);
    assert_eq!(
        layout.keys,
        [
            StoredKey::Primary,
            StoredKey::Unique(local("u1")),
            StoredKey::Unique(local("u2")),
        ]
    );
    assert_eq!(layout.indexes, [local("i"), local("j")]);
    assert_eq!(layout.fits(&table), Ok(()));
    // Negative: a table with nothing has nothing to name.
    assert_eq!(
        StoredLayout::by_name(&Table::default()),
        StoredLayout::default()
    );
}

#[test]
fn any_order_of_exactly_the_tables_parts_fits() {
    let table = full();
    let mut layout = StoredLayout::by_name(&table);
    layout.keys.reverse();
    layout.indexes.reverse();
    assert_eq!(layout.fits(&table), Ok(()));
}

#[test]
fn a_layout_that_misses_adds_or_repeats_a_part_does_not_fit() {
    let table = full();
    let whole = StoredLayout::by_name(&table);
    let refused = |change: fn(&mut StoredLayout), what: &str| {
        let mut layout = whole.clone();
        change(&mut layout);
        let why = layout.fits(&table).expect_err(what);
        assert!(why.contains(what), "{what}: {why}");
    };
    // The primary key left out, given twice, and given where none is.
    refused(|l| drop(l.keys.remove(0)), "keys");
    refused(|l| l.keys.push(StoredKey::Primary), "keys");
    refused(|l| l.keys[1] = StoredKey::Unique("u2".into()), "keys");
    refused(|l| l.checks.clear(), "checks");
    refused(|l| l.checks.push("other".into()), "checks");
    refused(|l| l.foreign_keys.push("f".into()), "foreign keys");
    refused(|l| drop(l.indexes.pop()), "indexes");
    refused(|l| l.indexes[0] = "j".into(), "indexes");
    let mut keyless = table.clone();
    keyless.primary_key = None;
    assert!(whole.fits(&keyless).is_err());
}

fn plan(layout: StoredLayout, statistics: bool) -> SavedPlan {
    let rebuild = Change::Table(TableChange::RebuildTable {
        restated: Vec::new(),
        rowid: Default::default(),
        uid: "t_aaaaaa".parse().expect("a uid"),
        name: TableName::new("main", "t"),
        before: Box::new(full()),
        after: Box::new(full()),
        layout: Box::new(layout),
        statistics,
        max_rows: crate::DEFAULT_REBUILD_MAX_ROWS,
    });
    SavedPlan::new(
        PlanOrigin::Database,
        "sqlite",
        "2026-12-04T00:00:00Z",
        PlanBaseline {
            time_zone: None,
            description: "d".into(),
            checksum: "c".into(),
            database_collation: None,
        },
        ChangeSet {
            changes: vec![PlannedChange::new(rebuild)],
        },
        IdsFile::default(),
    )
}

#[test]
fn the_order_and_the_statistics_are_saved_and_move_the_plans_checksum() {
    let table = full();
    let by_name = StoredLayout::by_name(&table);
    let mut other = by_name.clone();
    other.keys.reverse();
    let saved = plan(other.clone(), true);
    let written = serde_json::to_string(&saved).expect("written");
    let read: SavedPlan = serde_json::from_str(&written).expect("read");
    assert_eq!(read.changes, saved.changes);

    let checksum = saved.wire_fingerprint();
    assert_ne!(plan(by_name, true).wire_fingerprint(), checksum);
    assert_ne!(plan(other.clone(), false).wire_fingerprint(), checksum);
    // Negative: the same content is the same plan.
    assert_eq!(plan(other, true).wire_fingerprint(), checksum);
}

/// An absent value must not read as "no order" or "no statistics".
#[test]
fn a_rebuild_with_no_order_or_no_word_on_statistics_is_not_read() {
    let change = plan(StoredLayout::by_name(&full()), false)
        .changes
        .changes
        .remove(0)
        .change;
    let whole = serde_json::to_value(&change).expect("written");
    assert_eq!(
        serde_json::from_value::<Change>(whole.clone()).expect("read"),
        change
    );
    for field in ["layout", "statistics"] {
        let mut lacking = whole.clone();
        assert!(
            lacking
                .as_object_mut()
                .expect("an object")
                .remove(field)
                .is_some()
        );
        let error = serde_json::from_value::<Change>(lacking).expect_err(field);
        assert!(error.to_string().contains(field), "{error}");
    }
    for list in ["keys", "checks", "foreign_keys", "indexes"] {
        let mut lacking = whole.clone();
        assert!(
            lacking["layout"]
                .as_object_mut()
                .expect("an object")
                .remove(list)
                .is_some()
        );
        assert!(serde_json::from_value::<Change>(lacking).is_err(), "{list}");
    }
}
