//! What each earlier step does to a later `NOT NULL` or conversion (ADR-0021),
//! asked through the public pre-flight as apply asks it.

#[expect(dead_code, reason = "only its identities are used here")]
mod plan_fixture {
    include!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../pbps-dialect/tests/support/preflight.rs"
    ));
}

use pbps_dialect::{Dialect, Preflight, Probe};
use pbps_model::plan_names::PlanNames;
use pbps_model::{
    Change, ChangeSet, Column, ColumnChange, ColumnRef, ColumnType, EnumRebuildStep, Generated,
    ManagedType, PlannedChange, RowChange, TableName, TypeValueChange, Uid, UidKind, ValueChange,
    ValueSource,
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

fn report_certified(changes: Vec<Change>, immutable: &BTreeSet<ColumnRef>) -> Preflight {
    let set = ChangeSet {
        changes: changes.into_iter().map(PlannedChange::new).collect(),
    };
    let ids = plan_fixture::ids(&set);
    let names = PlanNames::of(&set.changes, &ids).unwrap();
    crate::Postgres::new().preflight_with_conversions(&names, &Default::default(), None, immutable)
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
        (generated, "the plan computes it"),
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
