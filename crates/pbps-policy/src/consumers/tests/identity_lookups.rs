//! The interfaces of a plan ask the identities of every column once, and must
//! not scan the identity file for each (#3557).
use super::*;

/// `tables` tables of two columns, on both sides of a plan that changes nothing.
fn asked(tables: usize) -> (usize, usize, usize) {
    let mut schema = Schema::default();
    let mut ids = IdsFile::default();
    for n in 0..tables {
        let name: TableName = format!("app.t{n}").parse().unwrap();
        let mut table = Table::default();
        for column in ["aa", "bb"] {
            table
                .columns
                .insert(column.into(), Column::new(ColumnType::simple("integer")));
            ids.columns.insert(
                format!("c_{n:04}{column}").parse().unwrap(),
                name.column(column),
            );
        }
        ids.tables
            .insert(format!("t_{n:06}").parse().unwrap(), name.clone());
        schema.tables.insert(name, table);
    }
    let sides = [
        Side {
            schema: &schema,
            ids: &ids,
        },
        Side {
            schema: &schema,
            ids: &ids,
        },
    ];
    let (builds, scans) = (
        pbps_model::ids::index_builds(),
        pbps_model::ids::linear_lookups(),
    );
    let interfaces = effective::Interfaces::of(&sides, &ChangeSet::default());
    let (builds, scans) = (
        pbps_model::ids::index_builds() - builds,
        pbps_model::ids::linear_lookups() - scans,
    );
    (builds, scans, interfaces.columns().count())
}

/// Two builds (one for each side) and no scan, however many tables there are:
/// the lookups per column are by index. A count of builds alone cannot see a
/// scan, so both are held, for 4 tables and for 40.
#[test]
fn the_interfaces_of_a_plan_build_two_indexes_and_scan_for_no_column() {
    for tables in [4, 40] {
        let (builds, scans, columns) = asked(tables);
        // Not a vacuous pass: every column is an interface.
        assert_eq!(columns, tables * 2, "{tables} tables");
        assert_eq!((builds, scans), (2, 0), "{tables} tables");
    }
}

/// The cold path keeps its scan, which is what it is for: one declared
/// reference asks one question of a side (DEC-3557.1).
#[test]
fn one_declared_column_is_asked_by_a_scan_and_a_pass_by_an_index() {
    let mut schema = Schema::default();
    let mut ids = IdsFile::default();
    let name: TableName = "app.t".parse().unwrap();
    let mut table = Table::default();
    table
        .columns
        .insert("a".into(), Column::new(ColumnType::simple("integer")));
    ids.columns
        .insert("c_000001".parse().unwrap(), name.column("a"));
    ids.tables.insert("t_000001".parse().unwrap(), name.clone());
    schema.tables.insert(name.clone(), table);
    let sides = [Side {
        schema: &schema,
        ids: &ids,
    }];
    let partitions = crate::consumers::partitions_of(&sides);
    let before = pbps_model::ids::linear_lookups();
    let target = binding::column_target(&name.column("a"), 0, &sides, &partitions, None);
    assert!(matches!(target, Some(binding::Target::Column { .. })));
    assert_eq!(pbps_model::ids::linear_lookups() - before, 2);
    let indexes = [ids.index()];
    let before = pbps_model::ids::linear_lookups();
    let by_index =
        binding::column_target(&name.column("a"), 0, &sides, &partitions, Some(&indexes));
    assert_eq!(by_index, target);
    assert_eq!(pbps_model::ids::linear_lookups() - before, 0);
    // A column the file does not hold has no uid either way.
    assert_eq!(
        binding::column_target(&name.column("zz"), 0, &sides, &partitions, Some(&indexes)),
        binding::column_target(&name.column("zz"), 0, &sides, &partitions, None),
    );
}
