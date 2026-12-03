//! The table rebuild's statements, on plans written by hand: nothing plans one
//! yet (item 8 of #2950).

use pbps_dialect::lower::lower_all;
use pbps_dialect::{Dialect as _, NewKey, PlanDialect as _};
use pbps_model::{
    ChangeSet, CheckConstraint, ColumnChange, ConstraintChange, DropGuard, DropRequirement,
    IdsFile, Index, IndexChange, IndexColumn, IndexKey, PlanBaseline, PlanOrigin, PrimaryKey,
    SavedPlan, Strategy, TableChange, Tombstone,
};

use super::golden::uid;
use super::*;
use crate::emit::{emit_at, table_rebuild};

fn index(column: &str) -> Index {
    Index {
        columns: vec![IndexColumn {
            key: IndexKey::Column(column.into()),
            descending: false,
            opclass: None,
            collation: None,
            opclass_parameters: Default::default(),
        }],
        include: Vec::new(),
        unique: false,
        filter: None,
        method: Default::default(),
        storage_parameters: Default::default(),
        filegroup: None,
    }
}

fn required(text: &str) -> Column {
    let mut column = col(text);
    column.nullable = false;
    column
}

fn key(column: &str) -> PrimaryKey {
    PrimaryKey {
        name: None,
        columns: vec![column.into()],
        filegroup: None,
        storage_parameters: Default::default(),
    }
}

fn rebuild(before: &Table, after: &Table) -> PlannedChange {
    PlannedChange::new(Change::Table(TableChange::RebuildTable {
        uid: uid(UidKind::Table, "t"),
        name: tn("t"),
        before: Box::new(before.clone()),
        after: Box::new(after.clone()),
    }))
}

fn retype(column: &str, from: &str, to: &str) -> PlannedChange {
    PlannedChange::new(Change::Column(ColumnChange::AlterColumnType {
        uid: uid(UidKind::Column, column),
        column: tn("t").column(column),
        from: ty(from),
        to: ty(to),
        from_nullable: true,
        to_nullable: true,
        from_collation: None,
        to_collation: None,
        through_external_partitions: false,
        using: None,
    }))
}

fn add_column(name: &str, column: Column) -> PlannedChange {
    PlannedChange::new(Change::Column(ColumnChange::AddColumn {
        uid: uid(UidKind::Column, name),
        table: tn("t"),
        name: name.into(),
        column: Box::new(column),
    }))
}

fn drop_column(name: &str) -> PlannedChange {
    PlannedChange::new(Change::Column(ColumnChange::DropColumn {
        uid: uid(UidKind::Column, name),
        column: tn("t").column(name),
    }))
}

fn add_check(table: &str, name: &str, expression: &str) -> PlannedChange {
    PlannedChange::new(Change::Constraint(ConstraintChange::AddCheck {
        table: tn(table),
        name: name.into(),
        constraint: CheckConstraint {
            expression: expression.into(),
        },
    }))
}

fn set_key(from: Option<PrimaryKey>, to: Option<PrimaryKey>) -> PlannedChange {
    PlannedChange::new(Change::Constraint(ConstraintChange::SetPrimaryKey {
        table: tn("t"),
        from,
        to,
        nonclustered: false,
    }))
}

fn emitted(changes: &[PlannedChange]) -> Result<Vec<Statement>, DialectError> {
    let d = Sqlite::default();
    let mut out = Vec::new();
    for position in 0..changes.len() {
        out.extend(emit_at(&d, changes, position)?);
    }
    Ok(out)
}

fn refused(changes: &[PlannedChange]) -> String {
    emitted(changes).expect_err("refused").to_string()
}

fn between() -> String {
    ["__pbps_rename_", uid(UidKind::Table, "t").as_str()].concat()
}

#[test]
fn a_rebuild_keeps_rows_rowids_and_indexes_and_orders_columns_as_the_database_does() {
    let mut before = table(&[("b", col("integer")), ("a", col("text"))]);
    before.indexes.insert("t_a".into(), index("a"));
    // Declared in another order, with the new column in the middle.
    let mut after = table(&[
        ("a", col("text")),
        ("n", col("integer")),
        ("b", col("text")),
    ]);
    after.indexes.insert("t_a".into(), index("a"));
    let changes = [
        rebuild(&before, &after),
        add_column("n", col("integer")),
        retype("b", "integer", "text"),
    ];
    let out = emitted(&changes).expect("emits");
    let between = between();
    assert_eq!(
        sql_text(&out),
        vec![
            [
                "CREATE TABLE main.\"",
                &between,
                "\" (\n    \"b\" text,\n    \"a\" text,\n    \"n\" integer\n);"
            ]
            .concat(),
            [
                "INSERT INTO main.\"",
                &between,
                "\" (rowid, \"b\", \"a\") SELECT rowid, \"b\", \"a\" FROM main.\"t\";"
            ]
            .concat(),
            "DROP TABLE main.\"t\";".to_owned(),
            "PRAGMA legacy_alter_table = ON;".to_owned(),
            ["ALTER TABLE main.\"", &between, "\" RENAME TO \"t\";"].concat(),
            "PRAGMA legacy_alter_table = OFF;".to_owned(),
            "CREATE INDEX main.\"t_a\" ON \"t\" (\"a\");".to_owned(),
        ]
    );
    assert_eq!(out[4].renames, vec![(tn(&between), tn("t"))]);

    let mut fresh = crate::tests::Fresh::memory();
    let c = fresh.connection();
    c.execute_batch(
        "CREATE TABLE t(b integer, a text);
         CREATE INDEX t_a ON t(a);
         CREATE VIEW v AS SELECT a FROM t;
         INSERT INTO t(rowid, b, a) VALUES (7, 1, 'x'), (40, 2, 'y');",
    )
    .unwrap();
    run(c, &out).expect("runs with a view over the table");
    assert_eq!(
        rows(c, "SELECT rowid, b, a, n FROM t ORDER BY rowid", &[]),
        vec![vec!["7", "1", "x", "NULL"], vec!["40", "2", "y", "NULL"]]
    );
    assert_eq!(
        rows(c, "SELECT name FROM pragma_table_xinfo('t')", &[]),
        vec![vec!["b"], vec!["a"], vec!["n"]]
    );
    assert_eq!(
        rows(c, "SELECT name FROM pragma_index_list('t')", &[]),
        vec![vec!["t_a"]]
    );
    assert_eq!(rows(c, "SELECT a FROM v ORDER BY a", &[]).len(), 2);
}

/// The columns the copy lists, and what the database is to be asked first.
fn copy(
    before: &Table,
    parts: Vec<PlannedChange>,
    after: &Table,
) -> (String, Option<NewKey>, bool) {
    let mut changes = vec![rebuild(before, after)];
    changes.extend(parts);
    let out = emitted(&changes).expect("emits");
    let check = out[0].rebuild.clone().expect("marked");
    assert!(
        out.iter()
            .skip(1)
            .all(|statement| statement.rebuild.is_none())
    );
    let listed = out[1]
        .sql
        .split_once('(')
        .and_then(|(_, rest)| rest.split_once(')'))
        .expect("a column list")
        .0
        .to_owned();
    (listed, check.new_key, check.key_changes)
}

#[test]
fn the_copy_list_names_the_alias_key_or_a_free_rowid_never_both() {
    // The key that is the rowid carries it.
    let mut keyed = table(&[("id", required("integer")), ("a", col("text"))]);
    keyed.primary_key = Some(key("id"));
    let mut retyped = keyed.clone();
    retyped.columns["a"] = col("integer");
    assert_eq!(
        copy(&keyed, vec![retype("a", "text", "integer")], &retyped),
        ("\"id\", \"a\"".to_owned(), None, false)
    );

    // The key goes: the rows keep the numbers it gave them.
    let mut keyless = keyed.clone();
    keyless.primary_key = None;
    assert_eq!(
        copy(&keyed, vec![set_key(Some(key("id")), None)], &keyless),
        ("rowid, \"id\", \"a\"".to_owned(), None, true)
    );

    // A key made of a column that stands: its values become the rowids.
    assert_eq!(
        copy(&keyless, vec![set_key(None, Some(key("id")))], &keyed),
        (
            "\"id\", \"a\"".to_owned(),
            Some(NewKey::From("id".into())),
            true
        )
    );

    // A key made of a column that is added: nothing fills it.
    let before = table(&[("a", col("text"))]);
    let mut numbered = table(&[("a", col("text")), ("id", required("integer"))]);
    numbered.primary_key = Some(key("id"));
    assert_eq!(
        copy(
            &before,
            vec![
                add_column("id", required("integer")),
                set_key(None, Some(key("id")))
            ],
            &numbered
        ),
        (
            "\"a\"".to_owned(),
            Some(NewKey::Unfilled("id".into())),
            true
        )
    );

    // Another type of key is not the rowid, so the rowid is listed.
    let mut text_key = table(&[("a", required("text"))]);
    text_key.primary_key = Some(key("a"));
    let mut plain = text_key.clone();
    plain.primary_key = None;
    assert_eq!(
        copy(&plain, vec![set_key(None, Some(key("a")))], &text_key),
        ("rowid, \"a\"".to_owned(), None, true)
    );
}

#[test]
fn a_column_that_takes_a_rowid_name_leaves_the_copy_another_or_none() {
    let before = table(&[("rowid", col("text")), ("a", col("text"))]);
    let mut after = before.clone();
    after.columns["a"] = col("integer");
    assert_eq!(
        copy(&before, vec![retype("a", "text", "integer")], &after).0,
        "_rowid_, \"rowid\", \"a\""
    );

    let before = table(&[
        ("ROWID", col("text")),
        ("_rowid_", col("text")),
        ("Oid", col("text")),
    ]);
    let mut after = before.clone();
    after.columns["Oid"] = col("integer");
    let words = refused(&[rebuild(&before, &after), retype("Oid", "text", "integer")]);
    assert!(words.contains("every name of the rowid"), "{words}");
}

#[test]
fn parts_that_do_not_make_the_whole_difference_are_refused() {
    let before = table(&[("a", col("text")), ("b", col("text"))]);
    let mut after = before.clone();
    after.columns["a"] = col("integer");
    let part = retype("a", "text", "integer");

    // The negative of what follows: the part alone accounts for it.
    emitted(&[rebuild(&before, &after), part.clone()]).expect("emits");
    // A description is nothing the statements write.
    let mut described = after.clone();
    described.description = Some("said".into());
    described.columns["b"].description = Some("said".into());
    emitted(&[rebuild(&before, &described), part.clone()]).expect("emits");

    // A difference no part names: the check would be written unreviewed.
    let mut more = after.clone();
    more.checks.insert(
        "k".into(),
        CheckConstraint {
            expression: "a > 0".into(),
        },
    );
    let words = refused(&[rebuild(&before, &more), part.clone()]);
    assert!(words.contains("whole difference"), "{words}");
    // A column the declaration no longer has, with no part to drop it.
    let mut fewer = after.clone();
    fewer.columns.shift_remove("b");
    let words = refused(&[rebuild(&before, &fewer), part.clone()]);
    assert!(words.contains("whole difference"), "{words}");
    // The copy takes each value as it stands, so a conversion cannot be a part.
    let mut converted = part.clone();
    let Change::Column(ColumnChange::AlterColumnType { using, .. }) = &mut converted.change else {
        panic!("a retype");
    };
    *using = Some("a::integer".into());
    let words = refused(&[rebuild(&before, &after), converted]);
    assert!(words.contains("does not fit"), "{words}");
    // A part that was not made from this table.
    for wrong in [
        retype("a", "blob", "text"),
        drop_column("missing"),
        add_column("b", col("text")),
    ] {
        let words = refused(&[rebuild(&before, &after), part.clone(), wrong]);
        assert!(words.contains("does not fit"), "{words}");
    }
}

#[test]
fn a_change_the_rebuild_performs_is_refused_anywhere_but_behind_it() {
    let before = table(&[("a", col("text"))]);
    let mut after = before.clone();
    after.columns["a"] = col("integer");
    let part = retype("a", "text", "integer");
    let head = rebuild(&before, &after);
    let elsewhere = add_check("u", "k", "x > 0");
    let apart = add_check("t", "k", "a > 0");

    for changes in [
        vec![apart.clone(), head.clone(), part.clone()],
        vec![head.clone(), part.clone(), rebuild_other(), apart.clone()],
    ] {
        let words = refused(&changes);
        assert!(words.contains("stands apart"), "{words}");
    }
    // The same change of a table the plan does not rebuild is its own, and
    // answers as it did before.
    emitted(&[elsewhere, head.clone(), part.clone()]).expect("emits");
    // A rename runs before the rebuild and is no part of it.
    let rename = PlannedChange::new(Change::Column(ColumnChange::RenameColumn {
        uid: uid(UidKind::Column, "a"),
        table: tn("t"),
        from: "was".into(),
        to: "a".into(),
        table_was: None,
    }));
    let out = emitted(&[rename, head.clone(), part.clone()]).expect("emits");
    assert!(out[0].sql.starts_with("ALTER TABLE"), "{}", out[0].sql);

    let words = refused(&[head.clone(), part, head]);
    assert!(words.contains("twice"), "{words}");
}

/// A change between two others of `t`, which ends a rebuild's block.
fn rebuild_other() -> PlannedChange {
    PlannedChange::new(Change::Table(TableChange::DropTable {
        uid: uid(UidKind::Table, "u"),
        name: tn("u"),
        detach_from: None,
    }))
}

#[test]
fn a_part_writes_and_counts_no_statement_and_the_rebuild_counts_them_all() {
    let before = table(&[("a", col("text"))]);
    let mut after = before.clone();
    after.columns["a"] = col("integer");
    after.indexes.insert("t_a".into(), index("a"));
    let add_index = PlannedChange::new(Change::Index(IndexChange::AddIndex {
        table: tn("t"),
        name: "t_a".into(),
        index: Box::new(index("a")),
        clustered: false,
        rehearsal: None,
    }));
    let changes = [
        rebuild(&before, &after),
        retype("a", "text", "integer"),
        add_index,
    ];
    let d = Sqlite::default();
    let count = |position| {
        d.statement_count_in(&changes, position, PlanMode::Transactional)
            .expect("counted")
    };
    assert_eq!((count(0), count(1), count(2)), (7, 0, 0));
    for position in [1, 2] {
        assert!(emit_at(&d, &changes, position).expect("emits").is_empty());
        assert_eq!(table_rebuild::head_of(&changes, position), Some(0));
    }
    // Without its plan neither is a statement: the retype is refused as in
    // place, and the rebuild has no part to make its difference.
    statements(&d, changes[1].change.clone()).expect_err("a retype in place");
    statements(&d, changes[0].change.clone()).expect_err("no part");
}

#[test]
fn a_rebuild_is_refused_on_a_staged_plan_and_names_its_intermediate_table() {
    let before = table(&[("a", col("text"))]);
    let d = Sqlite::default();
    let change = rebuild(&before, &before);
    assert_eq!(
        d.intermediate_tables(&change.change, Strategy::default()),
        Ok(vec![tn(&between())])
    );
    let ordered = pbps_diff::order::singleton(change, PlanMode::Staged, &d);
    let words = d.emit_staged(&ordered, 0).expect_err("refused").to_string();
    assert!(words.contains("transactional"), "{words}");
    // Run by hand with foreign keys on, the statements would delete rows.
    let ordered =
        pbps_diff::order::singleton(rebuild(&before, &before), PlanMode::Transactional, &d);
    let lowered = lower_all(&ordered as &dyn PlanView<Sqlite>, &d).expect("emits");
    let words = pbps_dialect::render_script(&lowered, &d, &pbps_model::SessionZone::utc())
        .expect_err("refused")
        .to_string();
    assert!(words.contains("table rebuild"), "{words}");
}

#[test]
fn the_row_requirements_of_the_parts_become_the_rebuilds() {
    let before = table(&[("a", col("text")), ("b", col("text")), ("c", col("text"))]);
    let after = table(&[("a", col("text"))]);
    let guard = |column: &str, table: &str| DropGuard {
        table_uid: uid(UidKind::Table, "t"),
        table: tn(table),
        detach_from: None,
        requirements: [(
            uid(UidKind::Column, column),
            DropRequirement {
                table_uid: uid(UidKind::Table, "t"),
                predicate: format!("{column} IS NULL"),
                required_at: "2026-12-04".into(),
                operator: "reviewer".into(),
            },
        )]
        .into(),
    };
    let guarded = |column: &str, table: &str| {
        let mut planned = drop_column(column);
        planned.drop_guard = Some(guard(column, table));
        planned
    };
    let changes = [
        rebuild(&before, &after),
        guarded("b", "t"),
        guarded("c", "t"),
    ];
    let merged = table_rebuild::guard(&changes, 0)
        .expect("merged")
        .expect("a guard");
    assert_eq!(merged.requirements.len(), 2);
    assert_eq!(merged.table, tn("t"));

    let plain = [rebuild(&before, &after), drop_column("b"), drop_column("c")];
    assert_eq!(table_rebuild::guard(&plain, 0), Ok(None));
    let wrong = [
        rebuild(&before, &after),
        guarded("b", "u"),
        drop_column("c"),
    ];
    table_rebuild::guard(&wrong, 0).expect_err("another table's");
}

#[test]
fn an_admitted_plan_checks_a_parts_requirement_before_the_rebuilds_first_statement() {
    let before = table(&[("a", col("text")), ("b", col("text"))]);
    let after = table(&[("a", col("text"))]);
    let requirement = DropRequirement {
        table_uid: uid(UidKind::Table, "t"),
        predicate: "b IS NULL".into(),
        required_at: "2026-12-04".into(),
        operator: "reviewer".into(),
    };
    let mut part = drop_column("b");
    part.drop_guard = Some(DropGuard {
        table_uid: uid(UidKind::Table, "t"),
        table: tn("t"),
        detach_from: None,
        requirements: [(uid(UidKind::Column, "b"), requirement.clone())].into(),
    });
    let mut ids = IdsFile::default();
    ids.tables.insert(uid(UidKind::Table, "t"), tn("t"));
    ids.tombstones.insert(
        uid(UidKind::Column, "b"),
        Tombstone {
            was: "main.t.b".into(),
            dropped_at: "2026-12-04".into(),
            reason: "gone".into(),
            operator: "reviewer".into(),
            require: Some(requirement),
        },
    );
    let wire = SavedPlan::new(
        PlanOrigin::Database,
        "sqlite",
        "2026-12-04T00:00:00Z",
        PlanBaseline {
            description: "fixture".into(),
            checksum: "baseline".into(),
            database_collation: None,
            time_zone: None,
        },
        ChangeSet {
            changes: vec![rebuild(&before, &after), part],
        },
        ids,
    );
    let d = Sqlite::default();
    let checksum = wire.wire_fingerprint();
    let plan = pbps_diff::order::admit(
        wire,
        &d,
        std::path::Path::new("rebuild.plan.json"),
        &checksum,
    )
    .expect("a hand-written rebuild plan is admitted");
    let lowered = lower_all(&plan as &dyn PlanView<Sqlite>, &d).expect("emits");
    let out = lowered.statements();
    assert_eq!(
        out[0].drop_guard.as_ref().map(|g| g.requirements.len()),
        Some(1)
    );
    assert!(out.iter().skip(1).all(|s| s.drop_guard.is_none()));
}
