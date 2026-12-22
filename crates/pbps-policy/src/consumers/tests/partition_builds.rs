//! A pass over a plan builds the partition relation of each side once, and its
//! answers are those of building it per column (#3557).
use super::*;
use pbps_model::{PartitionBound, PartitionBy, PartitionColumn, PartitionOf};

/// `parents` partitioned tables of two columns, each with `leaves` partitions,
/// one of which has a default and a NOT NULL of its own; one table is the
/// partition of a parent the schema does not hold.
fn schema_of(parents: usize, leaves: usize) -> (Schema, IdsFile) {
    let mut schema = Schema::default();
    let mut ids = IdsFile::default();
    let mut number = 0;
    let mut add = |schema: &mut Schema, ids: &mut IdsFile, name: &TableName, table: Table| {
        number += 1;
        ids.tables
            .insert(format!("t_{number:06}").parse().unwrap(), name.clone());
        for (k, column) in table.columns.keys().enumerate() {
            ids.columns.insert(
                format!("c_{number:05}{k}").parse().unwrap(),
                name.column(column.clone()),
            );
        }
        schema.tables.insert(name.clone(), table);
    };
    for p in 0..parents {
        let parent: TableName = format!("app.p{p}").parse().unwrap();
        let mut table = Table::default();
        for column in ["aa", "bb"] {
            table
                .columns
                .insert(column.into(), Column::new(ColumnType::simple("integer")));
        }
        table.partition_by = Some(PartitionBy {
            strategy: Default::default(),
            columns: vec!["aa".into()],
            external: false,
        });
        add(&mut schema, &mut ids, &parent, table);
        for l in 0..leaves {
            let leaf: TableName = format!("app.p{p}_l{l}").parse().unwrap();
            let mut own = std::collections::BTreeMap::new();
            if l == 0 {
                own.insert(
                    "bb".into(),
                    PartitionColumn {
                        default: Some("7".into()),
                        not_null: true,
                    },
                );
            }
            let table = Table {
                partition_of: Some(PartitionOf {
                    parent: parent.clone(),
                    bound: PartitionBound::Default,
                    columns: own,
                }),
                ..Default::default()
            };
            add(&mut schema, &mut ids, &leaf, table);
        }
    }
    let orphan: TableName = "app.orphan".parse().unwrap();
    let table = Table {
        partition_of: Some(PartitionOf {
            parent: "app.gone".parse().unwrap(),
            bound: PartitionBound::Default,
            columns: Default::default(),
        }),
        ..Default::default()
    };
    add(&mut schema, &mut ids, &orphan, table);
    (schema, ids)
}

/// The rule as it was: the relation rebuilt for every column asked.
fn column_by_a_build_each(
    side: &Side<'_>,
    at: &pbps_model::ColumnRef,
) -> Option<(pbps_model::ColumnRef, pbps_model::Column)> {
    side.column(&pbps_model::Partitions::of(side.schema), at)
}

#[test]
fn the_effective_columns_of_a_side_are_those_of_a_build_per_column() {
    for (parents, leaves) in [(1, 1), (2, 3), (3, 0)] {
        let (schema, ids) = schema_of(parents, leaves);
        let side = Side {
            schema: &schema,
            ids: &ids,
        };
        let partitions = pbps_model::Partitions::of(&schema);
        let mut seen = 0;
        for owner in schema.tables.keys() {
            let shared: Vec<_> = side.columns(&|| &partitions, owner).collect();
            let each: Vec<_> = side
                .columns(&|| &partitions, owner)
                .map(|(at, _, _)| {
                    let (source, column) = column_by_a_build_each(&side, &at).unwrap();
                    (at, source, column)
                })
                .collect();
            assert_eq!(shared, each, "{owner:?}");
            seen += shared.len();
        }
        // Not vacuous: leaves inherit their parent's two columns, and the
        // partition-local default reaches `bb` of the first leaf only.
        assert_eq!(
            seen,
            parents * 2 + parents * leaves * 2,
            "{parents}x{leaves}"
        );
        if leaves > 0 {
            let first: TableName = "app.p0_l0".parse().unwrap();
            let (source, column) = side.column(&partitions, &first.column("bb")).unwrap();
            assert_eq!(source, "app.p0".parse::<TableName>().unwrap().column("bb"));
            assert!(!column.nullable);
        }
    }
}

#[test]
fn a_column_of_an_orphan_or_of_nothing_is_its_own_or_absent_as_before() {
    let (schema, ids) = schema_of(1, 1);
    let side = Side {
        schema: &schema,
        ids: &ids,
    };
    let partitions = pbps_model::Partitions::of(&schema);
    let orphan: TableName = "app.orphan".parse().unwrap();
    for at in [
        orphan.column("aa"),
        "app.none".parse::<TableName>().unwrap().column("aa"),
    ] {
        assert_eq!(
            side.column(&partitions, &at),
            column_by_a_build_each(&side, &at)
        );
        assert!(side.column(&partitions, &at).is_none());
    }
}

/// Two builds (one for each side) however many tables and partitions there
/// are; the count is of the relation itself, not of what reads it.
#[test]
fn the_interfaces_of_a_plan_build_the_partition_relation_once_for_each_side() {
    for (parents, leaves) in [(1, 1), (4, 5), (12, 8)] {
        let (schema, ids) = schema_of(parents, leaves);
        let side = Side {
            schema: &schema,
            ids: &ids,
        };
        let before = pbps_model::partitions::builds();
        let interfaces = effective::Interfaces::of(&[side, side], &ChangeSet::default());
        let built = pbps_model::partitions::builds() - before;
        assert!(interfaces.columns().count() > parents, "{parents}x{leaves}");
        assert_eq!(built, 2, "{parents}x{leaves}");
    }
}

/// Binding asks once per declared reference and builds once for the call, not
/// once per reference; so does re-reading the contracts on the two sides.
#[test]
fn binding_builds_the_relation_once_for_all_its_references() {
    let (schema, ids) = schema_of(6, 6);
    let side = Side {
        schema: &schema,
        ids: &ids,
    };
    let mut consumers = Consumers::new();
    consumers.insert(
        "reports".into(),
        Consumer {
            uses: (0..6).map(|p| format!("app.p{p}_l0.bb")).collect(),
            writes: (0..6).map(|p| format!("app.p{p}.aa")).collect(),
            ..Default::default()
        },
    );
    let before = pbps_model::partitions::builds();
    let bound = Bindings::resolve(&consumers, &[side, side], &Clone::clone).unwrap();
    assert_eq!(pbps_model::partitions::builds() - before, 2);
    assert_eq!(bound.contracts().count(), 12);
    let before = pbps_model::partitions::builds();
    let again = bound.on_sides(&Relations::new(&[side, side]));
    // Each contract is found on the first side that holds it: that side's
    // relation is the only one read.
    assert_eq!(pbps_model::partitions::builds() - before, 1);
    assert_eq!(again.contracts().count(), 12);
}

/// A reference that names nothing is refused, whatever the relation says.
#[test]
fn a_reference_to_a_column_no_side_holds_is_still_refused() {
    let (schema, ids) = schema_of(2, 2);
    let side = Side {
        schema: &schema,
        ids: &ids,
    };
    let mut consumers = Consumers::new();
    consumers.insert(
        "reports".into(),
        Consumer {
            uses: vec!["app.p0_l0.nope".into()],
            ..Default::default()
        },
    );
    let errors = Bindings::resolve(&consumers, &[side, side], &Clone::clone).unwrap_err();
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].contains("names no declared object"), "{errors:?}");
}

/// K historical contracts re-read on the sides of a plan, by `kinds`: the
/// builds of the partition relation, and how many contracts there were.
fn reread(kinds: &[&str], k: usize) -> (usize, usize) {
    let (schema, ids) = schema_of(12, 9);
    let side = Side {
        schema: &schema,
        ids: &ids,
    };
    let uses = (0..k).map(|i| {
        let (p, l) = (i % 12, i / 12);
        match kinds[i % kinds.len()] {
            "table" => format!("app.p{p}_l{l}"),
            "uid" => format!("app.p{p}.aa"),
            _ => format!("app.p{p}_l{l}.bb"),
        }
    });
    let mut consumers = Consumers::new();
    consumers.insert(
        "reports".into(),
        Consumer {
            uses: uses
                .collect::<std::collections::BTreeSet<_>>()
                .into_iter()
                .collect(),
            ..Default::default()
        },
    );
    let bound = Bindings::resolve(&consumers, &[side, side], &Clone::clone).unwrap();
    let relations = Relations::new(&[side, side]);
    let before = pbps_model::partitions::builds();
    for entry in bound.contracts() {
        let _ = entry.on_sides(&relations);
    }
    let _ = bound.on_sides(&relations);
    (
        bound.contracts().count(),
        pbps_model::partitions::builds() - before,
    )
}

/// The retirement pass re-reads every historical contract on the plan's sides:
/// the relations are built once for all of them, and not at all when none names
/// a partition column by its name.
#[test]
fn rereading_k_contracts_builds_the_relations_at_most_once_whatever_k() {
    for k in [1, 10, 100] {
        let (contracts, builds) = reread(&["table", "uid"], k);
        assert!(contracts >= k.min(12), "{k}");
        assert_eq!(
            builds, 0,
            "{contracts} contracts that name no partition column"
        );
        let (contracts, builds) = reread(&["named"], k);
        assert_eq!(contracts, k, "not vacuous");
        assert_eq!(builds, 1, "{contracts} contracts naming a partition column");
    }
}

/// The retirement pass plans each historical contract against the same change
/// set: the interfaces and relations are read once for all of them.
#[test]
fn planning_k_contracts_through_one_pass_builds_the_relations_once() {
    let (schema, ids) = schema_of(12, 9);
    let side = Side {
        schema: &schema,
        ids: &ids,
    };
    let sides = [side, side];
    let mut consumers = Consumers::new();
    consumers.insert(
        "reports".into(),
        Consumer {
            uses: (0..100)
                .map(|i| format!("app.p{}_l{}.bb", i % 12, i / 12))
                .collect(),
            ..Default::default()
        },
    );
    let bound = Bindings::resolve(&consumers, &sides, &Clone::clone).unwrap();
    let policies = Policies::default();
    let ctx = context();
    let cs = ChangeSet::default();
    let before = pbps_model::partitions::builds();
    let pass = Pass::new(&sides, &cs);
    for entry in bound.contracts() {
        let one = entry.bindings();
        assert!(plan_in(&pass, &one, &policies, &ctx, &|_, _| false).is_empty());
    }
    assert_eq!(bound.contracts().count(), 100, "not vacuous");
    assert_eq!(pbps_model::partitions::builds() - before, 2);
}

/// The builds of the relations by `resolve` (two sides) and `validate` (one)
/// for `uses` declared by one consumer.
fn declared(uses: Vec<String>) -> (usize, usize) {
    let (schema, ids) = schema_of(12, 9);
    let side = Side {
        schema: &schema,
        ids: &ids,
    };
    let mut consumers = Consumers::new();
    consumers.insert(
        "reports".into(),
        Consumer {
            uses,
            ..Default::default()
        },
    );
    let before = pbps_model::partitions::builds();
    let _ = Bindings::resolve(&consumers, &[side, side], &Clone::clone);
    let resolved = pbps_model::partitions::builds() - before;
    let before = pbps_model::partitions::builds();
    let _ = validate(&consumers, &schema, &Clone::clone);
    (resolved, pbps_model::partitions::builds() - before)
}

/// Declaring consumers costs a build of the relations only where a column is
/// looked up: none for no declaration or for tables, one build for each side
/// that a named column asks of, whatever the number of declarations.
#[test]
fn declarations_build_the_relations_only_for_a_column_lookup() {
    assert_eq!(declared(Vec::new()), (0, 0), "no declaration");
    let tables: Vec<_> = (0..10).map(|p| format!("app.p{}", p)).collect();
    assert_eq!(declared(tables), (0, 0), "table references");
    for k in [1, 10, 100] {
        let named: Vec<_> = (0..k)
            .map(|i| format!("app.p{}_l{}.bb", i % 12, i / 12))
            .collect();
        assert_eq!(declared(named), (2, 1), "{k} named columns");
    }
}

/// A schema with no table has no column to look up: nothing is built, whatever
/// the pass.
#[test]
fn a_pass_over_a_schema_without_tables_builds_nothing() {
    let (schema, ids) = (Schema::default(), IdsFile::default());
    let side = Side {
        schema: &schema,
        ids: &ids,
    };
    let before = pbps_model::partitions::builds();
    let cs = ChangeSet::default();
    let pass = Pass::new(&[side, side], &cs);
    let bound = Bindings::default();
    let _ = plan_in(&pass, &bound, &Policies::default(), &context(), &|_, _| {
        false
    });
    assert_eq!(pbps_model::partitions::builds() - before, 0);
}

/// A side whose schema no lookup reads is not walked: a column of a table that
/// exists on one side only (dropped, or added) is looked up on that side alone.
#[test]
fn a_side_no_column_lookup_reads_is_not_walked() {
    let (full, ids) = schema_of(2, 2);
    let mut without = full.clone();
    without
        .tables
        .remove(&"app.p0_l0".parse::<TableName>().unwrap());
    let (kept, gone) = (
        Side {
            schema: &full,
            ids: &ids,
        },
        Side {
            schema: &without,
            ids: &ids,
        },
    );
    let mut consumers = Consumers::new();
    consumers.insert(
        "reports".into(),
        Consumer {
            uses: vec!["app.p0_l0.bb".into()],
            ..Default::default()
        },
    );
    for (name, sides, built) in [
        ("dropped", [kept, gone], 1),
        ("added", [gone, kept], 1),
        ("on both", [kept, kept], 2),
        ("on neither", [gone, gone], 0),
    ] {
        let before = pbps_model::partitions::builds();
        let _ = Bindings::resolve(&consumers, &sides, &Clone::clone);
        assert_eq!(pbps_model::partitions::builds() - before, built, "{name}");
    }
}
