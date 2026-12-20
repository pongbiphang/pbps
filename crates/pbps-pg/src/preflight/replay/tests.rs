//! What each earlier step does to a later `NOT NULL`, conversion, `CHECK` or key
//! (ADR-0021), asked through the public pre-flight as apply asks it, with the
//! read sets the engine would answer written out.

#[expect(dead_code, reason = "only its identities are used here")]
mod plan_fixture {
    include!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../pbps-dialect/tests/support/preflight.rs"
    ));
}

use pbps_dialect::{ApplyFacts, Dialect, Preflight, Probe, ReadSet};
use pbps_model::plan_names::PlanNames;
use pbps_model::{
    Change, ChangeSet, CheckConstraint, Column, ColumnChange, ColumnRef, ColumnType,
    ConstraintChange, EnumRebuildStep, Generated, IndexChange, ManagedType, PlannedChange,
    RowChange, TableName, TypeChange, TypeValueChange, Uid, UidKind, ValueChange, ValueSource,
};
use std::collections::BTreeSet;

fn t() -> TableName {
    "app.items".parse().unwrap()
}

fn ty(name: &str) -> ColumnType {
    name.parse().unwrap()
}

/// One identity per spelling, so that two steps naming a column mean one.
fn uid(column: &str) -> Uid {
    Uid::derived(UidKind::Column, column, 0)
}

fn retype(column: &str, from: &str, to: &str, using: Option<&str>) -> Change {
    Change::Column(ColumnChange::AlterColumnType {
        uid: uid(column),
        column: t().column(column),
        from: ty(from),
        to: ty(to),
        from_nullable: true,
        to_nullable: true,
        from_collation: None,
        to_collation: None,
        through_external_partitions: false,
        using: using.map(str::to_owned),
    })
}

fn add(name: &str, column: Column) -> Change {
    Change::Column(ColumnChange::AddColumn {
        uid: uid(name),
        table: t(),
        name: name.into(),
        column: Box::new(column),
    })
}

fn valued(of: &str, source: ValueSource) -> Column {
    Column {
        value_source: source,
        ..Column::new(ty(of))
    }
}

fn rename(from: &str, to: &str) -> Change {
    Change::Column(ColumnChange::RenameColumn {
        uid: uid(to),
        table: t(),
        table_was: None,
        from: from.into(),
        to: to.into(),
    })
}

/// One rename of the column `uid(of)`, which `of` spells by its last name.
fn renamed(of: &str, from: &str, to: &str) -> Change {
    Change::Column(ColumnChange::RenameColumn {
        uid: uid(of),
        table: t(),
        table_was: None,
        from: from.into(),
        to: to.into(),
    })
}

/// `a` and `b` exchange their names.
fn swapped() -> [Change; 3] {
    [
        renamed("b", "a", "tmp"),
        renamed("a", "b", "a"),
        renamed("b", "tmp", "b"),
    ]
}

/// The `INSERT` of each pour whose probe is about `column`.
fn poured<'a>(report: &'a Preflight, column: &str) -> Vec<&'a str> {
    let about = format!("app.items.{column}");
    let rows: Vec<&str> = report
        .probes
        .iter()
        .filter(|p| p.description.contains(&about))
        .filter_map(|p| p.pour.as_deref())
        .map(|pour| pour.rows.as_str())
        .collect();
    assert!(!rows.is_empty(), "{report:#?}");
    rows
}

fn tighten(column: &str) -> Change {
    Change::Column(ColumnChange::AlterColumnNullability {
        uid: uid(column),
        column: t().column(column),
        ty: ty("integer"),
        to_nullable: false,
        collation: None,
        through_external_partitions: false,
    })
}

fn delete() -> Change {
    Change::Row(RowChange::DeleteRow {
        table: t(),
        key_column: "id".into(),
        key: "1".into(),
        row: Default::default(),
        key_type: None,
        cause: pbps_model::change::DeleteCause::Undeclared,
        dropped: Default::default(),
        types: Default::default(),
        after_types: Default::default(),
    })
}

fn planned(changes: Vec<Change>) -> ChangeSet {
    ChangeSet {
        changes: changes.into_iter().map(PlannedChange::new).collect(),
    }
}

fn report_with(changes: Vec<Change>, facts: &ApplyFacts) -> Preflight {
    report_holding(&[], changes, facts)
}

/// The same, the table also holding the columns `held`, which no step names.
fn report_holding(held: &[&str], changes: Vec<Change>, facts: &ApplyFacts) -> Preflight {
    let set = planned(changes);
    let mut ids = plan_fixture::ids(&set);
    for name in held {
        // A step that renames it has already given its final name.
        ids.columns
            .entry(uid(name))
            .or_insert_with(|| t().column(*name));
    }
    let names = PlanNames::of(&set.changes, &ids).unwrap();
    crate::Postgres::new().preflight_with_facts(&names, &Default::default(), None, facts)
}

fn report_certified(changes: Vec<Change>, immutable: &BTreeSet<ColumnRef>) -> Preflight {
    report_with(
        changes,
        &ApplyFacts {
            immutable: immutable.clone(),
            ..Default::default()
        },
    )
}

fn report(changes: Vec<Change>) -> Preflight {
    report_certified(changes, &Default::default())
}

/// The probe of the new `NOT NULL` on `column`, poured or not.
fn counted<'a>(report: &'a Preflight, column: &str) -> &'a Probe {
    report
        .probes
        .iter()
        .find(|p| {
            p.description
                .starts_with(&format!("existing NULLs in app.items.{column},"))
        })
        .unwrap_or_else(|| panic!("{report:#?}"))
}

fn why<'a>(report: &'a Preflight, column: &str) -> &'a str {
    let about = format!("app.items.{column}");
    assert!(
        !report
            .probes
            .iter()
            .any(|p| p.description.starts_with("existing NULLs")),
        "{report:#?}"
    );
    &report
        .unchecked
        .iter()
        .find(|u| u.description.contains(&about))
        .unwrap_or_else(|| panic!("{report:#?}"))
        .reason
}

#[test]
fn a_not_null_after_a_conversion_is_counted_over_the_copy() {
    let out = report(vec![
        retype("qty", "bigint", "integer", None),
        tighten("qty"),
    ]);
    let pour = counted(&out, "qty").pour.as_ref().expect("poured");
    assert!(
        pour.before.contains(
            &"CREATE TEMP TABLE pbps_pour AS SELECT CAST(NULL AS integer) AS \"qty\" \
              WITH NO DATA;"
                .to_owned()
        ),
        "{pour:#?}"
    );
    assert_eq!(pour.before.last().unwrap(), "SET TRANSACTION READ ONLY;");
    assert!(
        pour.rows.starts_with(
            "INSERT INTO pg_temp.pbps_pour (\"qty\") SELECT \"qty\" FROM \"app\".\"items\""
        ),
        "{}",
        pour.rows
    );
    assert!(
        pour.counts[0]
            .sql
            .contains("FROM pg_temp.pbps_pour WHERE \"qty\" IS NOT DISTINCT FROM NULL"),
        "{}",
        pour.counts[0].sql
    );
    // A state the pour stops on is the conversion's to refuse, not this one's.
    assert!(!pour.refuses("22003"), "{pour:#?}");
}

#[test]
fn a_step_that_changes_no_read_column_leaves_the_stored_table_asked() {
    for earlier in [
        None,
        Some(retype("price", "numeric(10,2)", "numeric(10,0)", None)),
        Some(add("note", Column::new(ty("text")))),
        Some(rename("cost", "price")),
    ] {
        let changes = earlier.into_iter().chain([tighten("qty")]).collect();
        let out = report(changes);
        let probe = counted(&out, "qty");
        assert!(
            probe.pour.is_none() && probe.sql.contains("\"app\".\"items\""),
            "{out:#?}"
        );
    }
}

#[test]
fn an_added_column_is_copied_with_the_value_its_default_gives() {
    let out = report(vec![
        add(
            "state",
            valued("text", ValueSource::Default("'new'::text".into())),
        ),
        tighten("state"),
    ]);
    let pour = counted(&out, "state").pour.as_ref().expect("poured");
    assert!(
        pour.before.contains(
            &"ALTER TABLE pg_temp.pbps_pour ALTER COLUMN \"state\" SET DEFAULT ('new'::text\n);"
                .to_owned()
        ),
        "{pour:#?}"
    );
    // The column is not stored, so the pour selects nothing and the default
    // fills it; a trigger on `ALTER TABLE` would run as the copy is made.
    assert!(
        pour.rows
            .starts_with("INSERT INTO pg_temp.pbps_pour SELECT FROM \"app\".\"items\""),
        "{}",
        pour.rows
    );
    assert!(pour.batches.contains("'ALTER TABLE'"), "{}", pour.batches);
}

#[test]
fn a_column_the_plan_numbers_is_unknown_to_the_copy() {
    let identity = ValueSource::Identity(pbps_model::Identity {
        seed: 1,
        increment: 1,
        options: Default::default(),
    });
    let generated = ValueSource::Generated(Generated {
        expression: "1".into(),
        stored: true,
    });
    for (source, reason) in [
        (identity, "the plan numbers it"),
        (
            ValueSource::Default("now()".into()),
            "not known to give the same value again",
        ),
        (generated, "can be asked only at apply"),
    ] {
        let out = report(vec![add("seq", valued("bigint", source)), tighten("seq")]);
        assert!(why(&out, "seq").contains(reason), "{out:#?}");
    }
    // A domain's own default is in no plan.
    let out = report(vec![
        add("mood", Column::new(ty("app.positive"))),
        tighten("mood"),
    ]);
    assert!(why(&out, "mood").contains("its type may fill it"));
}

#[test]
fn a_volatile_recorded_value_leaves_its_readers_unchecked() {
    let changes = || {
        vec![
            retype("price", "bigint", "smallint", Some("price::smallint")),
            tighten("price"),
        ]
    };
    let out = report(changes());
    assert!(
        why(&out, "price").contains("may give another value"),
        "{out:#?}"
    );
    // The conversion itself is still asked of the engine.
    assert!(
        out.probes
            .iter()
            .any(|p| p.description.starts_with("the conversion")),
        "{out:#?}"
    );
    let certified = report_certified(changes(), &[t().column("price")].into());
    let pour = counted(&certified, "price").pour.as_ref().expect("poured");
    assert!(
        pour.rows.contains("SELECT (price::smallint\n) FROM"),
        "{}",
        pour.rows
    );
}

#[test]
fn a_rename_reads_the_stored_values_under_the_new_name_without_a_copy() {
    // A recorded conversion of a renamed column reads it by its new name.
    let out = report(vec![
        rename("cost", "price"),
        retype("price", "bigint", "smallint", Some("price::smallint")),
    ]);
    let [probe] = out.probes.as_slice() else {
        panic!("{out:#?}");
    };
    assert!(
        probe
            .pour
            .as_ref()
            .is_some_and(|pour| pour.rows.contains(
                "SELECT (price::smallint) FROM (SELECT \"cost\" AS \"price\" FROM \"app\".\"items\"\nWHERE"
            )),
        "{out:#?}"
    );
    // Its nulls are the stored ones, counted where they are.
    let out = report(vec![rename("cost", "price"), tighten("price")]);
    let probe = counted(&out, "price");
    assert!(
        probe.pour.is_none() && probe.sql.contains("\"cost\""),
        "{out:#?}"
    );
}

#[test]
fn a_not_null_after_an_enum_rebuild_is_counted_over_a_copy_of_the_replacement() {
    let of = Uid::generate(UidKind::Type);
    let step = |step| {
        Change::TypeValue(TypeValueChange::EnumRebuild {
            uid: of.clone(),
            name: "app.state".parse().unwrap(),
            tmp: "app.pbps_rebuild_y".parse().unwrap(),
            step,
        })
    };
    let create = step(EnumRebuildStep::Create {
        definition: Box::new(ManagedType::Enum {
            values: vec!["b".into(), "a".into()],
        }),
        removed: Vec::new(),
        ordinal: 0,
        over: None,
        why: None,
    });
    let retyped = step(EnumRebuildStep::Retype {
        column_uid: uid("state"),
        column: t().column("state"),
        to: ty("app.state"),
        array: false,
        values: Box::new(ValueChange::Relabel {
            removed: Vec::new(),
        }),
    });
    let out = report(vec![create, retyped, tighten("state")]);
    let pour = counted(&out, "state").pour.as_ref().expect("poured");
    assert!(
        pour.before
            .contains(&"CREATE TYPE pg_temp.pbps_pour_type_0 AS ENUM (E'b', E'a');".to_owned()),
        "{pour:#?}"
    );
    assert!(
        pour.rows.contains(
            "SELECT \"state\"::pg_catalog.text::pg_temp.pbps_pour_type_0 FROM \"app\".\"items\""
        ),
        "{}",
        pour.rows
    );
    assert!(pour.batches.contains("'CREATE TYPE'"), "{}", pour.batches);
}

#[test]
fn a_question_after_written_rows_keeps_the_answer_it_had() {
    let out = report(vec![delete(), tighten("qty")]);
    let probe = counted(&out, "qty");
    assert!(
        probe.pour.is_none() && probe.sql.contains("\"id\" NOT IN ("),
        "{out:#?}"
    );
}

#[test]
fn a_retype_after_a_rename_is_copied_from_the_old_name() {
    let out = report(vec![
        rename("cost", "price"),
        retype("price", "bigint", "integer", None),
        tighten("price"),
    ]);
    let rows = poured(&out, "price");
    assert_eq!(rows.len(), 2, "{out:#?}");
    for rows in rows {
        assert!(
            rows.contains(
                "SELECT \"price\" FROM (SELECT \"cost\" AS \"price\" FROM \"app\".\"items\""
            ),
            "{rows}"
        );
    }
}

#[test]
fn a_retype_after_a_swap_reads_the_column_the_swap_left_there() {
    let changes = swapped()
        .into_iter()
        .chain([retype("a", "numeric", "integer", None), tighten("a")])
        .collect();
    let out = report(changes);
    for rows in poured(&out, "a") {
        assert!(rows.contains("(SELECT \"b\" AS \"a\" FROM"), "{rows}");
    }
}

#[test]
fn a_using_reads_every_column_under_the_name_the_plan_moved_to() {
    let using = || retype("c", "integer", "bigint", Some("a + c"));
    let certified = [t().column("c")].into();
    let changes = swapped()
        .into_iter()
        .chain([using(), tighten("c"), tighten("b")])
        .collect();
    let out = report_certified(changes, &certified);
    let rows = poured(&out, "c");
    assert_eq!(rows.len(), 2, "{out:#?}");
    for rows in rows {
        for item in ["\"a\" AS \"b\"", "\"b\" AS \"a\"", "\"c\" AS \"c\""] {
            assert!(rows.contains(item), "{item}: {rows}");
        }
    }
    // With no name moved the expression reads the table as it is.
    let out = report_certified(vec![using(), tighten("c")], &certified);
    for rows in poured(&out, "c") {
        assert!(rows.contains("FROM \"app\".\"items\""), "{rows}");
        assert!(!rows.contains("FROM (SELECT"), "{rows}");
    }
}

#[test]
fn a_using_is_not_shown_a_column_the_plan_drops_under_a_name_it_reuses() {
    let out = report(vec![
        Change::Column(ColumnChange::DropColumn {
            uid: uid("old"),
            column: t().column("a"),
        }),
        add("a", Column::new(ty("integer"))),
        retype("c", "integer", "bigint", Some("a")),
    ]);
    // The new `a` is not stored, so the expression finds no `a` and the
    // engine says so, rather than reading the column that is going.
    for rows in poured(&out, "c") {
        assert!(rows.contains("(SELECT \"c\" AS \"c\" FROM"), "{rows}");
    }
}

#[test]
fn a_domain_rebuild_of_a_renamed_column_pours_it_under_its_new_name() {
    let of = Uid::generate(UidKind::Type);
    let step = |step| {
        Change::TypeValue(TypeValueChange::EnumRebuild {
            uid: of.clone(),
            name: "app.amount".parse().unwrap(),
            tmp: "app.pbps_rebuild_y".parse().unwrap(),
            step,
        })
    };
    let out = report(vec![
        rename("cost", "price"),
        step(EnumRebuildStep::Create {
            definition: Box::new(ManagedType::Domain {
                base: ty("integer"),
                not_null: false,
                default: None,
                checks: [("positive".into(), "VALUE > 0".to_owned())].into(),
                collation: None,
            }),
            removed: Vec::new(),
            ordinal: 0,
            over: None,
            why: None,
        }),
        step(EnumRebuildStep::Retype {
            column_uid: uid("price"),
            column: t().column("price"),
            to: ty("app.amount"),
            array: false,
            values: Box::new(ValueChange::Cast {
                from: ty("integer"),
                to: ty("integer"),
                arrays: 0,
                using: None,
            }),
        }),
    ]);
    for rows in poured(&out, "price") {
        assert!(
            rows.contains(
                "SELECT \"price\" FROM (SELECT \"cost\" AS \"price\" FROM \"app\".\"items\""
            ),
            "{rows}"
        );
    }
}

#[test]
fn a_using_asked_of_the_stored_rows_reads_them_under_the_plans_names() {
    // `inet` to `cidr` changes values without an error, so it is not poured.
    let silent = || retype("c", "inet", "cidr", Some("set_masklen(c, m)"));
    let asked = |changes| {
        let out = report(changes);
        let probes: Vec<String> = out
            .probes
            .iter()
            .filter(|p| p.description.contains("USING"))
            .map(|p| {
                assert!(p.pour.is_none(), "{p:#?}");
                p.sql.clone()
            })
            .collect();
        (probes, out.unchecked)
    };
    let (probes, _) = asked(vec![rename("n", "m"), silent()]);
    assert!(
        matches!(probes.as_slice(), [sql] if sql.contains("\"n\" AS \"m\"")),
        "{probes:#?}"
    );
    // Rows written first leave no such reading, and a stored one would refuse.
    let (probes, unchecked) = asked(vec![delete(), rename("n", "m"), silent()]);
    assert!(probes.is_empty(), "{probes:#?}");
    assert!(
        unchecked
            .iter()
            .any(|u| u.reason.contains("may read a column this plan renames")),
        "{unchecked:#?}"
    );
}

const CHECK: &str = "new check items_check";

fn check(expression: &str) -> Change {
    Change::Constraint(ConstraintChange::AddCheck {
        table: t(),
        name: "items_check".into(),
        constraint: CheckConstraint {
            expression: expression.to_owned(),
        },
    })
}

fn reading(columns: &[&str]) -> ReadSet {
    ReadSet {
        columns: columns.iter().map(|c| (*c).into()).collect(),
        ..Default::default()
    }
}

fn answers(answered: Vec<(usize, ReadSet)>) -> ApplyFacts {
    ApplyFacts {
        reads: answered
            .into_iter()
            .map(|(step, reads)| (step, Ok(reads)))
            .collect(),
        ..Default::default()
    }
}

/// The report where the last step's expression reads `reads`.
fn asked(changes: Vec<Change>, reads: ReadSet) -> Preflight {
    let step = changes.len() - 1;
    report_with(changes, &answers(vec![(step, reads)]))
}

/// The probe of the new check, poured or not.
fn checked(report: &Preflight) -> &Probe {
    report
        .probes
        .iter()
        .find(|p| p.description.contains(CHECK))
        .unwrap_or_else(|| panic!("{report:#?}"))
}

/// Why the new check is not counted.
fn left(report: &Preflight) -> &str {
    assert!(
        !report.probes.iter().any(|p| p.description.contains(CHECK)),
        "{report:#?}"
    );
    &report
        .unchecked
        .iter()
        .find(|u| u.description.contains("items_check"))
        .unwrap_or_else(|| panic!("{report:#?}"))
        .reason
}

/// The check is counted on the stored table, as written.
fn stored(report: &Preflight) {
    let probe = checked(report);
    assert!(
        probe.pour.is_none() && probe.sql.contains("FROM \"app\".\"items\" WHERE NOT ("),
        "{report:#?}"
    );
}

/// A step of one rebuild of `app.state`, replaced by `labels`.
fn rebuild(step: EnumRebuildStep) -> Change {
    Change::TypeValue(TypeValueChange::EnumRebuild {
        uid: Uid::derived(UidKind::Type, "app.state", 0),
        name: "app.state".parse().unwrap(),
        tmp: "app.pbps_rebuild_y".parse().unwrap(),
        step,
    })
}

fn replaced(labels: &[&str]) -> Change {
    rebuild(EnumRebuildStep::Create {
        definition: Box::new(ManagedType::Enum {
            values: labels.iter().map(|l| (*l).to_owned()).collect(),
        }),
        removed: Vec::new(),
        ordinal: 0,
        over: None,
        why: None,
    })
}

fn onto_replacement(column: &str, array: bool) -> Change {
    rebuild(EnumRebuildStep::Retype {
        column_uid: uid(column),
        column: t().column(column),
        to: ty(if array { "app.state[]" } else { "app.state" }),
        array,
        values: Box::new(ValueChange::Relabel {
            removed: Vec::new(),
        }),
    })
}

fn relabelled() -> Change {
    Change::TypeValue(TypeValueChange::RenameEnumValue {
        uid: Uid::derived(UidKind::Type, "app.state", 0),
        name: "app.state".parse().unwrap(),
        from: "old".into(),
        to: "new".into(),
        ordinal: 0,
        retained: Vec::new(),
        definition: Box::new(ManagedType::Enum {
            values: vec!["new".into()],
        }),
    })
}

#[test]
fn a_check_after_a_conversion_is_counted_over_a_copy_of_the_converted_values() {
    let out = asked(
        vec![
            retype("price", "numeric(10,2)", "numeric(10,0)", None),
            check("price = round(price) AND qty > 0"),
        ],
        reading(&["price", "qty"]),
    );
    let pour = checked(&out).pour.as_ref().expect("poured");
    assert!(
        pour.before.iter().any(|sql| sql.starts_with(
            "CREATE TEMP TABLE pbps_pour AS SELECT CAST(NULL AS numeric(10, 0)) AS \"price\", \
             \"qty\" AS \"qty\" FROM \"app\".\"items\""
        )),
        "{pour:#?}"
    );
    assert!(
        pour.rows.starts_with(
            "INSERT INTO pg_temp.pbps_pour (\"price\", \"qty\") SELECT \"price\", \"qty\" \
             FROM \"app\".\"items\""
        ),
        "{}",
        pour.rows
    );
    assert!(
        pour.counts[0]
            .sql
            .contains("FROM pg_temp.pbps_pour AS \"items\" WHERE NOT (price = round(price)"),
        "{}",
        pour.counts[0].sql
    );
    // A state the pour stops on is the conversion's to refuse, not the check's.
    assert!(!pour.refuses("22003"), "{pour:#?}");

    // Another column changes, which the check does not read.
    for earlier in [
        retype("qty", "bigint", "integer", None),
        add("note", Column::new(ty("text"))),
        rename("qty", "count"),
    ] {
        let out = asked(vec![earlier, check("price > 0")], reading(&["price"]));
        stored(&out);
    }

    // A recorded conversion is replayed only where it repeats.
    let changes = || {
        vec![
            retype("price", "bigint", "smallint", Some("price::smallint")),
            check("price > 0"),
        ]
    };
    let out = asked(changes(), reading(&["price"]));
    assert!(left(&out).contains("may give another value"), "{out:#?}");
    let certified = report_with(
        changes(),
        &ApplyFacts {
            immutable: [t().column("price")].into(),
            ..answers(vec![(1, reading(&["price"]))])
        },
    );
    let pour = checked(&certified).pour.as_ref().expect("poured");
    assert!(
        pour.rows.contains("SELECT (price::smallint\n) FROM"),
        "{}",
        pour.rows
    );
}

#[test]
fn a_check_after_an_enum_rebuild_is_counted_over_a_copy_of_the_replacement() {
    let out = asked(
        vec![
            replaced(&["b", "a"]),
            onto_replacement("state", false),
            onto_replacement("was", false),
            onto_replacement("tags", true),
            check("state >= was AND state = ANY (tags)"),
        ],
        reading(&["state", "was", "tags"]),
    );
    let pour = checked(&out).pour.as_ref().expect("poured");
    // One replacement for the type: two would not compare with each other.
    let made: Vec<_> = pour
        .before
        .iter()
        .filter(|sql| sql.starts_with("CREATE TYPE"))
        .collect();
    assert_eq!(
        made,
        ["CREATE TYPE pg_temp.pbps_pour_type_0 AS ENUM (E'b', E'a');"],
        "{pour:#?}"
    );
    for value in [
        "\"state\"::pg_catalog.text::pg_temp.pbps_pour_type_0",
        "\"was\"::pg_catalog.text::pg_temp.pbps_pour_type_0",
        "\"tags\"::pg_catalog.text[]::pg_temp.pbps_pour_type_0[]",
    ] {
        assert!(pour.rows.contains(value), "{value}: {}", pour.rows);
    }
    assert!(!pour.rows.contains("[][]"), "{}", pour.rows);
    assert!(pour.batches.contains("'CREATE TYPE'"), "{}", pour.batches);
}

#[test]
fn a_check_reads_a_renamed_or_swapped_column_under_its_stored_name() {
    let out = asked(
        vec![rename("cost", "price"), check("price > 0")],
        reading(&["price"]),
    );
    let probe = checked(&out);
    assert!(
        probe.pour.is_none()
            && probe.sql.contains(
                "FROM (SELECT \"cost\" AS \"price\" FROM \"app\".\"items\") AS \"items\" \
                 WHERE NOT (price > 0)"
            ),
        "{out:#?}"
    );

    let changes = swapped().into_iter().chain([check("a > b")]).collect();
    let out = asked(changes, reading(&["a", "b"]));
    let probe = checked(&out);
    assert!(
        probe.pour.is_none()
            && probe.sql.contains("\"b\" AS \"a\"")
            && probe.sql.contains("\"a\" AS \"b\""),
        "{out:#?}"
    );

    // The name's stored values belong to the column that left it.
    let out = asked(
        vec![
            renamed("old", "cost", "old"),
            add(
                "cost",
                valued("text", ValueSource::Default("'new'::text".into())),
            ),
            check("cost = 'new'"),
        ],
        reading(&["cost"]),
    );
    let pour = checked(&out).pour.as_ref().expect("poured");
    assert!(
        pour.rows
            .starts_with("INSERT INTO pg_temp.pbps_pour SELECT FROM \"app\".\"items\""),
        "{}",
        pour.rows
    );
}

#[test]
fn the_shape_holds_every_column_under_the_name_the_plan_has_at_the_step() {
    let set = planned(vec![
        Change::Column(ColumnChange::DropColumn {
            uid: uid("gone"),
            column: t().column("gone"),
        }),
        rename("cost", "price"),
        retype("qty", "bigint", "integer", None),
        add("note", Column::new(ty("text"))),
        check("price > 0"),
    ]);
    let mut ids = plan_fixture::ids(&set);
    // A column no step names, which the check may read all the same.
    ids.columns.insert(uid("kept"), t().column("kept"));
    let names = PlanNames::of(&set.changes, &ids).unwrap();
    let asks = super::asks(&names, &Default::default(), None);
    let [(4, Ok(ask))] = asks.as_slice() else {
        panic!("{} asks", asks.len());
    };
    let made = ask
        .statements
        .iter()
        .find(|sql| sql.starts_with("CREATE TEMP TABLE \"items\" AS SELECT "))
        .unwrap_or_else(|| panic!("{:#?}", ask.statements));
    assert!(
        made.ends_with(" FROM \"app\".\"items\" WITH NO DATA;"),
        "{made}"
    );
    for item in [
        "\"kept\" AS \"kept\"",
        "\"cost\" AS \"price\"",
        "CAST(NULL AS integer) AS \"qty\"",
        "CAST(NULL AS text) AS \"note\"",
    ] {
        assert!(made.contains(item), "{item}: {made}");
    }
    assert!(!made.contains("gone"), "{made}");
    // Bound on a schema path, read back on the empty one (DEC-1564.1).
    let [.., path, bound, empty] = ask.statements.as_slice() else {
        panic!("{:#?}", ask.statements);
    };
    assert!(path.starts_with("SET LOCAL search_path = ") && path.contains("app"));
    assert_eq!(
        bound,
        "ALTER TABLE pg_temp.\"items\" ADD CONSTRAINT pbps_reads CHECK (price > 0\n) NOT VALID;"
    );
    assert_eq!(empty, "SET LOCAL search_path = '';");
    // Run on that empty path, and spelled as long as the first.
    assert_eq!(ask.again, bound.replace("pbps_reads", "pbps_again"));

    // Nothing to replay, nothing to ask.
    for quiet in [vec![check("price > 0")], vec![delete(), check("price > 0")]] {
        let set = planned(quiet);
        let ids = plan_fixture::ids(&set);
        let names = PlanNames::of(&set.changes, &ids).unwrap();
        assert!(super::asks(&names, &Default::default(), None).is_empty());
    }
}

#[test]
fn a_check_reading_a_generated_column_computes_it_in_the_pour() {
    let generated = || {
        add(
            "twice",
            valued(
                "integer",
                ValueSource::Generated(Generated {
                    expression: "qty * 2".into(),
                    stored: true,
                }),
            ),
        )
    };
    let facts = |add: usize| {
        answers(vec![
            (add, reading(&["qty"])),
            (add + 1, reading(&["twice"])),
        ])
    };
    let computed = "INSERT INTO pg_temp.pbps_pour (\"twice\") SELECT (qty * 2\n) FROM";
    let report = |changes, facts: &ApplyFacts| report_holding(&["qty"], changes, facts);
    let out = report(vec![generated(), check("twice > 0")], &facts(0));
    let pour = checked(&out).pour.as_ref().expect("poured");
    assert!(pour.rows.starts_with(computed), "{}", pour.rows);

    // The same over a `NOT NULL` of it.
    let out = report(vec![generated(), tighten("twice")], &facts(0));
    let pour = counted(&out, "twice").pour.as_ref().expect("poured");
    assert!(pour.rows.starts_with(computed), "{}", pour.rows);

    // An input converted first would need two pours.
    let out = report(
        vec![
            retype("qty", "bigint", "integer", None),
            generated(),
            check("twice > 0"),
        ],
        &facts(1),
    );
    assert!(left(&out).contains("an earlier step changes"), "{out:#?}");

    // So would an input renamed since the column was added: the expression
    // spells the old name.
    let out = report(
        vec![
            generated(),
            renamed("qty", "qty", "count"),
            check("twice > 0"),
        ],
        &answers(vec![(0, reading(&["qty"])), (2, reading(&["twice"]))]),
    );
    assert!(left(&out).contains("an earlier step changes"), "{out:#?}");

    // Both are asked of the engine, the generated one first.
    let set = planned(vec![generated(), check("twice > 0")]);
    let ids = plan_fixture::ids(&set);
    let names = PlanNames::of(&set.changes, &ids).unwrap();
    let steps: Vec<usize> = super::asks(&names, &Default::default(), None)
        .into_iter()
        .map(|(step, _)| step)
        .collect();
    assert_eq!(steps, [0, 1]);
}

#[test]
fn a_check_reading_relabelled_values_is_unchecked() {
    let of = |name: &str| ReadSet {
        enums: [("app".to_owned(), name.to_owned())].into(),
        ..reading(&["state"])
    };
    let out = asked(
        vec![relabelled(), check("state::text <> 'old'")],
        of("state"),
    );
    assert!(left(&out).contains("renames labels"), "{out:#?}");

    // The catalog still has the type's old name when the check is asked about.
    let renamed_type = Change::Type(TypeChange::RenameType {
        uid: Uid::derived(UidKind::Type, "app.state", 0),
        from: "app.was".parse().unwrap(),
        to: "app.state".parse().unwrap(),
        definition: Box::new(ManagedType::Enum {
            values: vec!["new".into()],
        }),
    });
    let out = asked(
        vec![renamed_type, relabelled(), check("state IS NOT NULL")],
        of("was"),
    );
    assert!(left(&out).contains("renames labels"), "{out:#?}");

    // Another enum's labels say nothing about this one, and a `NOT NULL` does
    // not read labels at all.
    let out = asked(vec![relabelled(), check("state IS NOT NULL")], of("other"));
    stored(&out);
    let out = report(vec![relabelled(), tighten("state")]);
    assert!(counted(&out, "state").pour.is_none(), "{out:#?}");
}

#[test]
fn a_check_reading_the_whole_row_after_a_step_is_unchecked() {
    let whole = || ReadSet {
        beyond: true,
        ..Default::default()
    };
    let out = asked(
        vec![
            retype("qty", "bigint", "integer", None),
            check("items IS NOT NULL"),
        ],
        whole(),
    );
    assert!(left(&out).contains("the whole row"), "{out:#?}");
    // With no earlier step the stored table answers that.
    stored(&asked(vec![check("items IS NOT NULL")], whole()));
}

#[test]
fn an_added_column_a_check_cannot_be_given_is_named() {
    for (source, reason) in [
        (
            ValueSource::Default("now()".into()),
            "not known to give the same value again",
        ),
        (
            ValueSource::Identity(pbps_model::Identity {
                seed: 1,
                increment: 1,
                options: Default::default(),
            }),
            "the plan numbers it",
        ),
    ] {
        let out = asked(
            vec![add("seq", valued("bigint", source)), check("seq > 0")],
            reading(&["seq"]),
        );
        let why = left(&out);
        assert!(
            why.contains("column `seq`") && why.contains(reason),
            "{why}"
        );
    }
}

#[test]
fn without_a_read_set_only_a_count_the_plan_cannot_change_is_kept() {
    let waits = ["rows that violate the new check items_check"];
    let converted = || retype("qty", "bigint", "integer", None);
    let passed_name = || {
        [
            renamed("old", "qty", "old"),
            add("qty", Column::new(ty("integer"))),
        ]
    };
    for earlier in [vec![converted()], passed_name().into(), vec![relabelled()]] {
        let changes = earlier.into_iter().chain([check("qty > 0")]).collect();
        let out = report(changes);
        assert_eq!(out.at_apply, waits, "{out:#?}");
        assert!(
            !out.probes.iter().any(|p| p.description.contains(CHECK)),
            "{out:#?}"
        );
    }

    // An ask that failed leaves it unchecked by the engine's reason.
    let failed = |earlier: Change| {
        report_with(
            vec![earlier, check("qty > 0")],
            &ApplyFacts {
                reads: [(1, Err("SQLSTATE 42501".to_owned()))].into(),
                ..Default::default()
            },
        )
    };
    let out = failed(converted());
    assert_eq!(left(&out), "SQLSTATE 42501");
    assert!(out.at_apply.is_empty(), "{out:#?}");

    // No value or name the count reads can change here.
    let kept = || add("note", Column::new(ty("text")));
    for out in [
        failed(kept()),
        report(vec![kept(), check("qty > 0")]),
        report(vec![check("qty > 0")]),
    ] {
        stored(&out);
        assert!(out.at_apply.is_empty(), "{out:#?}");
    }
}

#[test]
fn a_check_whose_binding_no_count_can_stand_for_is_counted_nowhere() {
    for why in [super::NOT_ADMITTED, super::OTHER_BINDING] {
        // With and without a step the stored count could not stand beside.
        for earlier in [
            retype("qty", "bigint", "integer", None),
            add("note", Column::new(ty("text"))),
        ] {
            let out = report_with(
                vec![earlier, check("qty > 0")],
                &ApplyFacts {
                    reads: [(1, Err(why.to_owned()))].into(),
                    ..Default::default()
                },
            );
            assert_eq!(left(&out), why);
            assert!(out.at_apply.is_empty(), "{out:#?}");
        }
    }
}

#[test]
fn what_a_check_reaches_without_a_column_is_left_where_a_copy_holds_the_old_one() {
    let naming = |name: &str| ReadSet {
        named: [("app".to_owned(), name.to_owned())].into(),
        ..reading(&["qty"])
    };
    let enumerating = |name: &str| ReadSet {
        enums: [("app".to_owned(), name.to_owned())].into(),
        ..naming(name)
    };
    let after = |earlier: Vec<Change>, reads: ReadSet| {
        asked(
            earlier.into_iter().chain([check("qty > 0")]).collect(),
            reads,
        )
    };
    let rebuild = || vec![replaced(&["b", "a"]), onto_replacement("state", false)];

    assert_eq!(
        left(&after(rebuild(), naming("state"))),
        "it names a type an earlier step rebuilds, which a copy cannot hold"
    );
    stored(&after(rebuild(), naming("other")));

    assert_eq!(
        left(&after(vec![relabelled()], enumerating("state"))),
        "an earlier step renames labels of an enum it reads"
    );
    stored(&after(vec![relabelled()], enumerating("other")));
}

#[test]
fn an_impure_check_is_answered_as_without_a_replay() {
    let impure = |columns: &[&str]| ReadSet {
        impure: true,
        ..reading(columns)
    };
    let after = |earlier: Vec<Change>, reads: ReadSet| {
        asked(
            earlier.into_iter().chain([check("qty > 0")]).collect(),
            reads,
        )
    };
    let note = || add("note", Column::new(ty("text")));
    let converted = || retype("qty", "integer", "bigint", None);

    // Nothing retypes the table or reuses a name: the stored rows, as written,
    // whatever a replay would have read.
    for (earlier, column) in [
        (vec![note()], "qty"),
        (vec![note()], "note"),
        (vec![relabelled()], "qty"),
        (vec![rename("cost", "price")], "price"),
    ] {
        stored(&after(earlier, impure(&[column])));
    }
    let renamed = after(vec![rename("cost", "price")], reading(&["price"]));
    assert!(checked(&renamed).sql.contains("\"cost\" AS \"price\""));

    // Past either, only a replay could answer, and it is not asked.
    let swap = || swapped().to_vec();
    let elsewhere = || vec![retype("price", "numeric(10,2)", "numeric(10,0)", None)];
    for (earlier, column) in [
        (vec![converted()], "qty"),
        (elsewhere(), "qty"),
        (swap(), "a"),
    ] {
        let out = after(earlier.clone(), impure(&[column]));
        assert_eq!(left(&out), super::IMPURE, "{earlier:?}");
        assert!(out.at_apply.is_empty(), "{out:#?}");
        checked(&after(earlier, reading(&[column])));
    }

    // A more particular reason is kept.
    let whole = ReadSet {
        beyond: true,
        ..impure(&["qty"])
    };
    assert!(left(&after(vec![converted()], whole)).contains("the whole row"));

    // A generated column the pour would compute is held to the same.
    let generated = || {
        add(
            "twice",
            valued(
                "integer",
                ValueSource::Generated(Generated {
                    expression: "app.twice(qty)".into(),
                    stored: true,
                }),
            ),
        )
    };
    let computed = |inputs: ReadSet| {
        report_holding(
            &["qty"],
            vec![generated(), check("twice > 0")],
            &answers(vec![(0, inputs), (1, reading(&["twice"]))]),
        )
    };
    let out = computed(impure(&["qty"]));
    assert!(left(&out).ends_with(super::IMPURE), "{out:#?}");
    assert!(checked(&computed(reading(&["qty"]))).pour.is_some());
}

#[test]
fn a_check_after_written_rows_keeps_the_answer_it_had() {
    let out = asked(vec![delete(), check("qty > 0")], reading(&["qty"]));
    let probe = checked(&out);
    assert!(
        probe.pour.is_none() && probe.sql.contains("\"id\" NOT IN ("),
        "{out:#?}"
    );
    let out = asked(
        vec![
            retype("qty", "bigint", "integer", None),
            delete(),
            check("qty > 0"),
        ],
        reading(&["qty"]),
    );
    assert!(left(&out).contains("retyped columns"), "{out:#?}");
}

const UNIQUE: &str = "rows that would collide under the new unique constraint uq";
const INDEX: &str = "rows that would collide under the new unique index ix";

fn unique(columns: &[&str]) -> Change {
    Change::Constraint(ConstraintChange::AddUnique {
        table: t(),
        name: "uq".into(),
        constraint: pbps_model::UniqueConstraint {
            columns: columns.iter().map(|c| (*c).into()).collect(),
            storage_parameters: Default::default(),
            filegroup: None,
        },
        clustered: false,
    })
}

fn index(column: &str, unique: bool, filter: Option<&str>) -> Change {
    Change::Index(IndexChange::AddIndex {
        table: t(),
        name: "ix".into(),
        index: Box::new(pbps_model::Index {
            columns: vec![pbps_model::IndexColumn {
                key: pbps_model::IndexKey::Column(column.into()),
                descending: false,
                opclass: None,
                collation: None,
                opclass_parameters: Default::default(),
            }],
            include: vec![],
            unique,
            filter: filter.map(str::to_owned),
            method: Default::default(),
            storage_parameters: Default::default(),
            filegroup: None,
        }),
        clustered: false,
        rehearsal: None,
    })
}

/// The pour a key's counts hang on.
fn whole<'a>(report: &'a Preflight, count: &str) -> &'a pbps_dialect::Pour {
    report
        .probes
        .iter()
        .filter_map(|p| p.pour.as_deref())
        .find(|pour| pour.counts.iter().any(|c| c.description == count))
        .unwrap_or_else(|| panic!("{report:#?}"))
}

/// The statement of the one probe described `count`, not poured.
fn plain<'a>(report: &'a Preflight, count: &str) -> &'a str {
    let probe = report
        .probes
        .iter()
        .find(|p| p.description == count)
        .unwrap_or_else(|| panic!("{report:#?}"));
    assert!(probe.pour.is_none(), "{report:#?}");
    &probe.sql
}

fn unasked<'a>(report: &'a Preflight, about: &str) -> &'a str {
    &report
        .unchecked
        .iter()
        .find(|u| u.description.contains(about))
        .unwrap_or_else(|| panic!("{report:#?}"))
        .reason
}

#[test]
fn a_key_no_earlier_step_changes_is_counted_as_before() {
    let alone = report(vec![unique(&["qty"])]);
    let before = plain(&alone, UNIQUE);
    for earlier in [
        retype("price", "numeric(10,2)", "numeric(10,0)", None),
        add("note", Column::new(ty("text"))),
        delete(),
    ] {
        let out = report(vec![earlier.clone(), unique(&["qty"])]);
        let probe = out
            .probes
            .iter()
            .find(|p| p.description == UNIQUE)
            .unwrap_or_else(|| panic!("{out:#?}"));
        assert!(probe.pour.is_none(), "{out:#?}");
        // Written rows keep their own projection of the same key.
        if !matches!(earlier, Change::Row(_)) {
            assert_eq!(probe.sql, before);
        }
    }

    // The same key after its column is converted is counted on the converted
    // values, poured whole.
    let out = report(vec![
        retype("qty", "bigint", "integer", None),
        unique(&["qty"]),
    ]);
    let pour = whole(&out, UNIQUE);
    assert!(
        pour.counts[0]
            .sql
            .contains("FROM pg_temp.pbps_pour AS \"items\""),
        "{}",
        pour.counts[0].sql
    );
    // A state the pour stops on is the conversion's to refuse.
    assert!(pour.refusing.is_empty(), "{pour:#?}");
    assert!(
        out.probes
            .iter()
            .any(|p| p.description == "the rows the new unique constraint uq compares"),
        "{out:#?}"
    );
}

#[test]
fn only_a_whole_copy_is_bounded() {
    let bound = "WHEN h.bytes <= 1073741824 THEN NULL";
    let converted = || retype("qty", "bigint", "integer", None);
    for key in [unique(&["qty"]), index("qty", true, None)] {
        let count = if matches!(key, Change::Index(_)) {
            INDEX
        } else {
            UNIQUE
        };
        let out = report(vec![converted(), key]);
        let pour = whole(&out, count);
        assert!(pour.batches.contains(bound), "{}", pour.batches);
        // One batch with every page in it.
        assert!(!pour.batches.contains("cuts"), "{}", pour.batches);
        assert!(
            pour.batches.contains("max_preflight_copy_mb (1024 MB)")
                && pour
                    .batches
                    .contains("s.attname = ANY(ARRAY[E'qty']::pg_catalog.name[])"),
            "{}",
            pour.batches
        );
    }
    // The project's bound replaces the default.
    let out = report_with(
        vec![converted(), unique(&["qty"])],
        &ApplyFacts {
            copy_bound_mb: Some(3),
            ..Default::default()
        },
    );
    let batches = &whole(&out, UNIQUE).batches;
    assert!(
        batches.contains("WHEN h.bytes <= 3145728 THEN NULL")
            && batches.contains("max_preflight_copy_mb (3 MB)"),
        "{batches}"
    );
    // A literal default has no statistics, so its length stands for it.
    let out = report(vec![
        add(
            "state",
            valued("text", ValueSource::Default("'new'::text".into())),
        ),
        unique(&["state"]),
    ]);
    let batches = &whole(&out, UNIQUE).batches;
    assert!(
        batches.contains("SELECT 28 + 11 +") && batches.contains("w.found < 0"),
        "{batches}"
    );
    // Negative: a question each row answers for itself goes in batches, and
    // no size stops it.
    let out = report(vec![converted(), tighten("qty"), check("qty > 0")]);
    for pour in out.probes.iter().filter_map(|p| p.pour.as_deref()) {
        assert!(
            pour.batches.contains("cuts") && !pour.batches.contains("max_preflight_copy_mb"),
            "{}",
            pour.batches
        );
    }
}

#[test]
fn a_primary_key_over_a_copy_counts_its_nulls_beside_its_duplicates() {
    let key = Change::Constraint(ConstraintChange::SetPrimaryKey {
        table: t(),
        from: None,
        to: Some(pbps_model::PrimaryKey {
            name: None,
            columns: vec!["qty".into(), "price".into()],
            storage_parameters: Default::default(),
            filegroup: None,
        }),
        nonclustered: false,
    });
    let out = report(vec![retype("qty", "bigint", "integer", None), key]);
    let pour = whole(&out, "rows that would collide under the new primary key");
    let counted: Vec<&str> = pour.counts.iter().map(|c| c.description.as_str()).collect();
    assert_eq!(counted.len(), 3, "{counted:?}");
    assert!(
        counted[0].starts_with("existing NULLs in app.items.qty,")
            && counted[1].starts_with("existing NULLs in app.items.price,"),
        "{counted:?}"
    );
}

#[test]
fn a_key_after_a_recorded_conversion_is_poured_only_when_certified() {
    let changes = || {
        vec![
            retype("price", "bigint", "smallint", Some("price::smallint")),
            unique(&["price"]),
        ]
    };
    let out = report(changes());
    assert!(
        unasked(&out, "uq").contains("may give another value"),
        "{out:#?}"
    );
    let certified = report_certified(changes(), &[t().column("price")].into());
    let pour = whole(&certified, UNIQUE);
    assert!(
        pour.rows.contains("SELECT (price::smallint\n) FROM"),
        "{}",
        pour.rows
    );
}

#[test]
fn a_generated_column_a_key_reads_is_asked() {
    let generated = || {
        add(
            "twice",
            valued(
                "integer",
                ValueSource::Generated(Generated {
                    expression: "qty * 2".into(),
                    stored: true,
                }),
            ),
        )
    };
    let asked_at = |changes: Vec<Change>| -> Vec<usize> {
        let set = planned(changes);
        let ids = plan_fixture::ids(&set);
        let names = PlanNames::of(&set.changes, &ids).unwrap();
        super::asks(&names, &Default::default(), None)
            .into_iter()
            .map(|(step, _)| step)
            .collect()
    };
    assert_eq!(asked_at(vec![generated(), unique(&["twice"])]), [0]);
    assert_eq!(asked_at(vec![generated(), index("twice", true, None)]), [0]);
    // Negative: a plain index compares nothing.
    assert_eq!(
        asked_at(vec![generated(), index("twice", false, None)]),
        [0usize; 0]
    );
    // With the answer, the key is counted over what the engine computes.
    let out = report_holding(
        &["qty"],
        vec![generated(), unique(&["twice"])],
        &answers(vec![(0, reading(&["qty"]))]),
    );
    let pour = whole(&out, UNIQUE);
    assert!(
        pour.rows.contains("SELECT (qty * 2\n) FROM"),
        "{}",
        pour.rows
    );
}

#[test]
fn a_filtered_unique_index_is_asked_and_held_to_the_check_rules() {
    let filtered = |predicate: &str| index("qty", true, Some(predicate));
    let converted = || retype("price", "bigint", "integer", None);

    // Asked like a check, purity test included.
    let set = planned(vec![converted(), filtered("price > 0")]);
    let ids = plan_fixture::ids(&set);
    let names = PlanNames::of(&set.changes, &ids).unwrap();
    let asks = super::asks(&names, &Default::default(), None);
    let [(1, Ok(ask))] = asks.as_slice() else {
        panic!("{} asks", asks.len());
    };
    assert!(
        ask.statements
            .iter()
            .any(|sql| sql.contains("CHECK (price > 0\n) NOT VALID")),
        "{:#?}",
        ask.statements
    );
    assert!(ask.pure.is_some());

    // The predicate's column and the key are copied, and the predicate narrows
    // the copy.
    let out = asked(
        vec![converted(), filtered("price > 0")],
        reading(&["price"]),
    );
    let pour = whole(&out, INDEX);
    assert!(pour.rows.contains("(\"price\", \"qty\")"), "{}", pour.rows);
    assert!(
        pour.counts[0].sql.contains(
            "FROM (SELECT * FROM pg_temp.pbps_pour AS \"items\" WHERE (price > 0\n)) AS pbps_kept"
        ),
        "{}",
        pour.counts[0].sql
    );

    // Each of the check's refusals.
    let whole_row = ReadSet {
        beyond: true,
        ..Default::default()
    };
    let out = asked(vec![converted(), filtered("items IS NOT NULL")], whole_row);
    assert!(unasked(&out, "ix").contains("whole row"), "{out:#?}");
    let relabelled_read = ReadSet {
        enums: [("app".to_owned(), "state".to_owned())].into(),
        ..reading(&["price"])
    };
    let out = asked(vec![relabelled(), filtered("price > 0")], relabelled_read);
    assert!(unasked(&out, "ix").contains("renames labels"), "{out:#?}");
    let impure = || ReadSet {
        impure: true,
        ..reading(&["price"])
    };
    let out = asked(vec![converted(), filtered("price > 0")], impure());
    assert!(
        unasked(&out, "ix").contains("more than the row"),
        "{out:#?}"
    );
    // An impure predicate nothing changes keeps the count it had.
    let alone = report(vec![filtered("price > 0")]);
    let before = plain(&alone, INDEX);
    let out = asked(vec![filtered("price > 0")], impure());
    assert_eq!(plain(&out, INDEX), before);

    // A rename reads the stored values under the names the plan uses.
    let out = asked(
        vec![rename("cost", "price"), filtered("price > 0")],
        reading(&["price"]),
    );
    let sql = plain(&out, INDEX);
    assert!(
        sql.contains("SELECT \"cost\" AS \"price\"") && sql.contains("WHERE (price > 0\n)"),
        "{sql}"
    );

    // A column no one reads is added: the stored rows still answer.
    let note = || add("note", Column::new(ty("text")));
    let out = asked(vec![note(), filtered("price > 0")], reading(&["price"]));
    let sql = plain(&out, INDEX);
    assert!(
        sql.contains("FROM (SELECT * FROM \"app\".\"items\" WHERE (price > 0\n)) AS pbps_kept"),
        "{sql}"
    );
    // Negative: without the answer nothing says so.
    let out = report(vec![note(), filtered("price > 0")]);
    assert!(
        unasked(&out, "ix").contains("cannot be evaluated"),
        "{out:#?}"
    );
    // Negative: past a conversion it waits for the answer.
    let out = report(vec![converted(), filtered("price > 0")]);
    assert_eq!(out.at_apply, [INDEX], "{out:#?}");
}

#[test]
fn a_check_naming_a_rebuilt_type_on_an_untouched_table_waits_for_its_read_set() {
    let elsewhere: TableName = "app.other".parse().unwrap();
    let moved = || {
        rebuild(EnumRebuildStep::Retype {
            column_uid: uid("kind"),
            column: elsewhere.column("kind"),
            to: ty("app.state"),
            array: false,
            values: Box::new(ValueChange::Relabel {
                removed: Vec::new(),
            }),
        })
    };
    let naming = || check("enum_first(NULL::app.state)::text = 'b'");
    let steps = |last: Change| vec![replaced(&["b", "a"]), moved(), last];

    let out = report(steps(naming()));
    assert_eq!(
        out.at_apply,
        ["rows that violate the new check items_check"],
        "{out:#?}"
    );
    let named = ReadSet {
        named: [("app".to_owned(), "state".to_owned())].into(),
        ..Default::default()
    };
    let out = asked(steps(naming()), named);
    assert!(left(&out).contains("names a type"), "{out:#?}");

    // Negative: without the rebuild the same check is counted.
    stored(&report(vec![naming()]));
    // Negative: a whole row of a table the rebuild does not touch is the
    // stored one.
    let whole_row = ReadSet {
        beyond: true,
        ..Default::default()
    };
    stored(&asked(steps(check("items IS NOT NULL")), whole_row));
    // The read set is asked for, though no step touches the check's table.
    let asked_at = |changes: Vec<Change>| -> Vec<usize> {
        let set = planned(changes);
        let ids = plan_fixture::ids(&set);
        let names = PlanNames::of(&set.changes, &ids).unwrap();
        super::asks(&names, &Default::default(), None)
            .into_iter()
            .map(|(step, _)| step)
            .collect()
    };
    assert_eq!(asked_at(steps(naming())), [2]);
    assert!(asked_at(vec![naming()]).is_empty());
}
