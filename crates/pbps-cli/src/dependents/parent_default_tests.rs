#![cfg(test)]
//! A partition's own default is set again after its parent's (DEC-1959.4).
use super::*;
use pbps_model::ColumnChange;
use pbps_model::PartitionChange;
use pbps_model::RoleChange;
use pbps_model::TableChange;

use pbps_model::{Column, PartitionBound, PartitionColumn, PartitionOf, Table, Uid, UidKind};

fn partition(k: usize) -> TableName {
    match k {
        0 => TableName::new("app", "pa"),
        1 => TableName::new("arch", "pb"),
        2 => TableName::new("app", "inh"),
        3 => TableName::new("app", "other"),
        _ => unreachable!(),
    }
}

fn fixture(salt: u32) -> (Schema, IdsFile) {
    let parent = TableName::new("app", "ev");
    let mut table = Table::default();
    for name in ["k", "v", "other"] {
        let mut column = Column::new("integer".parse().unwrap());
        if name == "v" {
            column.value_source = ValueSource::Default("app.f(1)".into());
        }
        table.columns.insert(name.into(), column);
    }
    table.partition_by = Some(pbps_model::PartitionBy {
        external: false,
        columns: vec!["k".into()],
        strategy: Default::default(),
    });
    let mut schema = Schema {
        tables: [(parent.clone(), table)].into(),
        ..Default::default()
    };
    for k in 0..4 {
        let own = match k {
            0 => Some(("v", "app.f(2)")),
            1 => Some(("v", "f(3)")),
            2 => None,
            3 => Some(("other", "7")),
            _ => unreachable!(),
        };
        schema.tables.insert(
            partition(k),
            Table {
                partition_of: Some(PartitionOf {
                    parent: parent.clone(),
                    bound: PartitionBound::Range {
                        from: vec![pbps_model::BoundDatum::Value((k * 10).to_string())],
                        to: vec![pbps_model::BoundDatum::Value((k * 10 + 10).to_string())],
                    },
                    columns: own
                        .map(|(name, default)| {
                            (
                                name.into(),
                                PartitionColumn {
                                    default: Some(default.into()),
                                    not_null: false,
                                },
                            )
                        })
                        .into_iter()
                        .collect(),
                }),
                ..Default::default()
            },
        );
    }
    let mut ids = super::generated_tests::identities(&schema);
    ids.tables = ids
        .tables
        .into_values()
        .map(|name| {
            (
                Uid::derived(UidKind::Table, &name.raw().to_string(), salt),
                name,
            )
        })
        .collect();
    ids.columns = ids
        .columns
        .into_values()
        .map(|name| {
            (
                Uid::derived(UidKind::Column, &name.raw().to_string(), salt),
                name,
            )
        })
        .collect();
    (schema, ids)
}

fn parent(ids: &IdsFile, column: &str, to: Option<&str>) -> Change {
    let column = TableName::new("app", "ev").column(column);
    Change::Column(ColumnChange::AlterColumnDefault {
        uid: ids.column_uid(&column).unwrap().clone(),
        column,
        from: Some("app.f(1)".into()),
        to: to.map(str::to_owned),
    })
}

fn restore(ids: &IdsFile, k: usize) -> Change {
    Change::Partition(PartitionChange::SetPartitionDefault {
        uid: ids.table_uid(&partition(k)).unwrap().clone(),
        table: partition(k),
        parent: TableName::new("app", "ev"),
        column: "v".into(),
        from: Some("9".into()),
        to: Some(if k == 0 { "app.f(2)" } else { "f(3)" }.into()),
        fallback: Some("app.f(1)".into()),
    })
}

fn create(schema: &Schema, ids: &IdsFile, k: usize) -> Change {
    Change::Table(TableChange::CreateTable {
        uid: ids.table_uid(&partition(k)).unwrap().clone(),
        name: partition(k),
        table: Box::new(schema.tables[&partition(k)].clone()),
        beside_default: None,
        moves_at_most: None,
    })
}

fn free(name: &str, salt: u32) -> Change {
    Change::Role(RoleChange::CreateRole {
        uid: Uid::derived(UidKind::Role, name, salt),
        name: name.into(),
    })
}

fn plan(
    changes: Vec<Change>,
    dialect: &dyn crate::certified_fixture::FixtureEmission,
) -> ChangeSet {
    ChangeSet {
        changes: changes
            .into_iter()
            .map(|change| {
                let mut p = PlannedChange::new(change);
                p.risks = dialect.change_risks(&p.change);
                p
            })
            .collect(),
    }
}

#[test]
fn parent_default_restorations_are_added_once_for_32_uid_seeds() {
    for salt in 0..32 {
        let (schema, ids) = fixture(salt);
        for version in [None, Some(160_000), Some(170_000), Some(180_000)] {
            let pg = version.map_or_else(pbps_pg::Postgres::new, |version| {
                pbps_pg::Postgres::new().with_server_version(version)
            });
            for a in 0..5 {
                for b in 0..5 {
                    for repeated in [false, true] {
                        // Missing, earlier, later, later CREATE, or between
                        // two parent SETs. New and existing restores mix.
                        let placements = [a, b];
                        let mut changes = vec![free("prefix", salt)];
                        for k in if salt % 2 == 0 { [0, 1] } else { [1, 0] } {
                            if placements[k] == 1 {
                                if salt % 3 == 0 {
                                    changes.push(restore(&ids, k));
                                }
                                changes.push(restore(&ids, k));
                            }
                        }
                        changes.push(parent(&ids, "v", Some("app.f(1)")));
                        changes.push(free("between", salt));
                        for (k, placement) in placements.iter().enumerate() {
                            if *placement == 4 {
                                changes.push(restore(&ids, k));
                            }
                        }
                        if repeated {
                            changes.push(parent(&ids, "v", Some("app.f(1)")));
                            changes.push(free("after_parent", salt));
                        }
                        for (k, placement) in placements.iter().enumerate() {
                            if *placement == 2 {
                                changes.push(restore(&ids, k));
                            }
                            if *placement == 3 {
                                changes.push(create(&schema, &ids, k));
                            }
                        }
                        changes.push(free("suffix", salt));
                        let mut cs = plan(changes, &pg);
                        // Metadata on reused operations must survive too.
                        for p in &mut cs.changes {
                            if matches!(
                                p.change,
                                Change::Partition(PartitionChange::SetPartitionDefault { .. })
                            ) {
                                p.provenance = Some(pbps_model::Provenance {
                                    rule: if salt % 2 == 0 {
                                        "existing-restoration"
                                    } else {
                                        "partition-parent-defaults"
                                    },
                                    role: pbps_model::AddedRole::Restoration,
                                    source: "an earlier expansion".into(),
                                    reason: "retain the original payload".into(),
                                });
                            }
                        }
                        let expected_added =
                            placements.iter().filter(|&&position| position == 0).count();
                        assert_eq!(
                            super::test_adapters::after_their_parents_defaults(
                                &mut cs,
                                &schema,
                                &[&ids],
                                &pg
                            ),
                            Ok(expected_added),
                            "{salt}/{version:?}/{placements:?}/{repeated}"
                        );
                        let once = cs.clone();
                        assert_eq!(
                            super::test_adapters::after_their_parents_defaults(
                                &mut cs,
                                &schema,
                                &[&ids],
                                &pg
                            ),
                            Ok(0)
                        );
                        assert_eq!(cs, once);
                    }
                }
            }
        }
    }
}

/// Two partitions' own defaults the parent's SET overwrites both follow it,
/// in their base order: nothing orders two partitions' defaults against each
/// other, and the order keeps no compatibility chain to reverse them (#3406).
/// One restoration sinks from before the parent and one is added after it.
#[test]
// Every change but a restoration is shown by its subject.
#[allow(clippy::wildcard_enum_match_arm)]
fn sibling_restorations_follow_the_parent_in_their_base_order() {
    let (schema, ids) = fixture(0);
    let pg = pbps_pg::Postgres::new();
    let partitions = |cs: &ChangeSet| -> Vec<String> {
        cs.changes
            .iter()
            .map(|p| match &p.change {
                Change::Partition(PartitionChange::SetPartitionDefault { table, .. }) => {
                    table.raw().to_string()
                }
                other => other.subject(),
            })
            .collect()
    };
    for (given, added) in [
        (vec![restore(&ids, 0), restore(&ids, 1)], 0),
        (vec![restore(&ids, 0)], 1),
    ] {
        let mut changes = given;
        changes.push(parent(&ids, "v", Some("app.f(1)")));
        let mut cs = plan(changes, &pg);
        assert_eq!(
            super::test_adapters::after_their_parents_defaults(&mut cs, &schema, &[&ids], &pg),
            Ok(added)
        );
        let order = partitions(&cs);
        assert_eq!(order[1..], ["app.pa", "arch.pb"], "{order:?}");
        assert!(order[0] != "app.pa" && order[0] != "arch.pb", "{order:?}");
    }
}

#[test]
fn parent_default_negatives_add_nothing_and_missing_identity_is_refused_by_name() {
    let (schema, ids) = fixture(17);
    let pg = pbps_pg::Postgres::new();
    for changes in [
        vec![free("no_parent", 17)],
        vec![parent(&ids, "other", None)],
        vec![parent(&ids, "k", Some("1"))],
        vec![
            parent(&ids, "v", Some("app.f(1)")),
            create(&schema, &ids, 0),
            create(&schema, &ids, 1),
        ],
    ] {
        let mut cs = plan(changes, &pg);
        let original = cs.clone();
        assert_eq!(
            super::test_adapters::after_their_parents_defaults(&mut cs, &schema, &[&ids], &pg),
            Ok(0)
        );
        assert_eq!(cs, original);
    }
    for inherited in [false, true] {
        let mut declarations = schema.clone();
        for k in 0..2 {
            let own = &mut declarations
                .tables
                .get_mut(&partition(k))
                .unwrap()
                .partition_of
                .as_mut()
                .unwrap()
                .columns;
            let mut override_ = own.remove("v").unwrap();
            if inherited {
                override_.default = None;
                own.insert("v".into(), override_);
            } else {
                own.insert("other".into(), override_);
            }
        }
        let mut cs = plan(vec![parent(&ids, "v", Some("app.f(1)"))], &pg);
        let original = cs.clone();
        assert_eq!(
            super::test_adapters::after_their_parents_defaults(
                &mut cs,
                &declarations,
                &[&ids],
                &pg
            ),
            Ok(0)
        );
        assert_eq!(cs, original);
    }
    let mut no_identity = ids.clone();
    no_identity.tables.retain(|_, name| name != &partition(0));
    let mut cs = plan(vec![parent(&ids, "v", Some("app.f(1)"))], &pg);
    assert_eq!(
        super::test_adapters::after_their_parents_defaults(&mut cs, &schema, &[&no_identity], &pg),
        Err("no identity names the partition `app.pa`".into())
    );
}
