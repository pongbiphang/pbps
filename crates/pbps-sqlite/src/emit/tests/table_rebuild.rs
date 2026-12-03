//! The table rebuild's statements, on plans written by hand: nothing plans one
//! yet (item 8 of #2950).

use pbps_dialect::lower::lower_all;
use pbps_dialect::{Dialect as _, NewKey, PlanDialect as _, UniqueRule};
use pbps_model::{
    ChangeSet, CheckConstraint, ColumnChange, ColumnName, ConstraintChange, DropGuard,
    DropRequirement, IdsFile, Index, IndexChange, IndexColumn, IndexKey, ObjectLocalName,
    PlanBaseline, PlanMode, PlanOrigin, PrimaryKey, SavedPlan, Strategy, TableChange, Tombstone,
    UniqueConstraint,
};

use super::golden::uid;
use super::*;
use crate::emit::table_rebuild;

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
        out.extend(d.emitted_at(changes, position, PlanMode::Transactional)?);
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

/// The declaration says the column is the rowid from now on. Without such a key
/// each row keeps its own, which
/// `a_rebuild_keeps_rows_rowids_and_indexes_and_orders_columns_as_the_database_does`
/// holds.
#[test]
fn a_column_that_becomes_the_key_gives_each_row_its_rowid() {
    let before = table(&[("id", required("integer")), ("a", col("text"))]);
    let mut after = before.clone();
    after.primary_key = Some(key("id"));
    let out = emitted(&[rebuild(&before, &after), set_key(None, Some(key("id")))]).expect("emits");
    let check = out[0].rebuild.as_ref().expect("marked");
    assert_eq!(check.new_key, Some(NewKey::From("id".into())));

    let copied = |held: &str| {
        let mut fresh = crate::tests::Fresh::memory();
        let c = fresh.connection();
        c.execute_batch(
            &[
                "CREATE TABLE t(id integer, a text); INSERT INTO t(rowid, id, a) VALUES ",
                held,
            ]
            .concat(),
        )
        .unwrap();
        let ran = run(c, &out);
        (
            ran,
            rows(c, "SELECT rowid, id, a FROM main.t ORDER BY a", &[]),
        )
    };
    let (ran, held) = copied("(17, 42, 'x'), (3, 7, 'y')");
    ran.expect("runs");
    assert_eq!(held, vec![vec!["42", "42", "x"], vec!["7", "7", "y"]]);

    // Two rows cannot share a rowid: the copy fails and the table stands.
    let (ran, held) = copied("(1, 5, 'x'), (2, 5, 'y')");
    let why = ran.expect_err("a duplicate");
    assert!(why.contains("UNIQUE constraint failed"), "{why}");
    assert_eq!(held, vec![vec!["1", "5", "x"], vec!["2", "5", "y"]]);

    // A NULL is numbered without a word, even in a column declared NOT NULL:
    // that is what the mark requires the column to hold none of.
    let (ran, held) = copied("(17, NULL, 'x')");
    ran.expect("runs");
    assert_eq!(held, vec![vec!["1", "1", "x"]]);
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
        let emitted = d.emitted_at(&changes, position, PlanMode::Transactional);
        assert!(emitted.expect("emits").is_empty());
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

/// The count a review shows, over the whole plan.
fn counted(changes: &[PlannedChange], mode: PlanMode) -> Result<usize, DialectError> {
    let d = Sqlite::default();
    (0..changes.len()).try_fold(0, |count, position| {
        d.statement_count_in(changes, position, mode)
            .map(|next| count + next)
    })
}

#[test]
fn a_check_that_qualifies_its_own_table_is_refused_and_an_index_filter_runs() {
    let before = table(&[("a", col("text"))]);
    for check in ["t.a > 0", "main.t.a > 0", "\"T\".a > 0"] {
        let mut after = before.clone();
        after.checks.insert(
            "k".into(),
            CheckConstraint {
                expression: check.into(),
            },
        );
        let words = refused(&[rebuild(&before, &after), add_check("t", "k", check)]);
        assert!(words.contains("check `k` names its table"), "{words}");
    }
    // An index is created once the table has its name again, so its filter
    // may qualify.
    let mut filtered = index("a");
    filtered.filter = Some("t.a > '0'".into());
    let mut before = table(&[("a", col("text"))]);
    before.indexes.insert("t_a".into(), filtered.clone());
    let mut after = before.clone();
    after.columns["a"] = col("integer");
    let out = emitted(&[rebuild(&before, &after), retype("a", "text", "integer")]).expect("emits");
    let mut fresh = crate::tests::Fresh::memory();
    let c = fresh.connection();
    c.execute_batch("CREATE TABLE t(a text); CREATE INDEX t_a ON t(a) WHERE t.a > '0';")
        .unwrap();
    run(c, &out).expect("runs");
}

#[test]
fn an_empty_table_whose_every_column_gives_way_to_a_new_rowid_key_has_no_copy() {
    let before = table(&[("a", col("text"))]);
    let mut after = table(&[("id", required("integer"))]);
    after.primary_key = Some(key("id"));
    let changes = [
        rebuild(&before, &after),
        add_column("id", required("integer")),
        set_key(None, Some(key("id"))),
        drop_column("a"),
    ];
    let out = emitted(&changes).expect("emits");
    assert!(
        out.iter().all(|s| !s.sql.starts_with("INSERT")),
        "{:?}",
        sql_text(&out)
    );
    let check = out[0].rebuild.as_ref().expect("marked");
    assert_eq!(check.new_key, Some(NewKey::Unfilled("id".into())));
    assert_eq!(counted(&changes, PlanMode::Transactional), Ok(out.len()));
    let mut fresh = crate::tests::Fresh::memory();
    let c = fresh.connection();
    c.execute_batch("CREATE TABLE t(a text);").unwrap();
    run(c, &out).expect("runs");
    assert_eq!(
        rows(c, "SELECT name FROM pragma_table_xinfo('t')", &[]),
        vec![vec!["id"]]
    );

    // Without a key the rows could not be told from none, so nothing asks the
    // table to be empty and the rows are copied by their rowids.
    let plain = table(&[("id", col("integer"))]);
    let out = emitted(&[
        rebuild(&before, &plain),
        add_column("id", col("integer")),
        drop_column("a"),
    ])
    .expect("emits");
    assert!(out[0].rebuild.as_ref().expect("marked").new_key.is_none());
    assert!(
        out[1].sql.contains("(rowid) SELECT rowid FROM"),
        "{}",
        out[1].sql
    );
}

#[test]
fn the_count_refuses_what_the_lowering_refuses() {
    let before = table(&[("a", col("text"))]);
    let mut after = before.clone();
    after.columns["a"] = col("integer");
    let part = retype("a", "text", "integer");
    let head = rebuild(&before, &after);
    let sound = [head.clone(), part.clone()];
    counted(&sound, PlanMode::Transactional).expect("counted");
    counted(&sound, PlanMode::Staged).expect_err("a staged rebuild");
    let apart = add_check("t", "k", "a > 0");
    for changes in [
        vec![apart.clone(), head.clone(), part.clone()],
        vec![head, part, rebuild_other(), apart],
    ] {
        counted(&changes, PlanMode::Transactional).expect_err("apart from its rebuild");
    }
}

/// Each flag a change a rebuild performs can carry: a rebuild writes none of
/// what it asks for.
#[test]
fn a_part_that_asks_for_what_a_rebuild_does_not_write_is_refused() {
    let before = table(&[("a", required("text"))]);

    let mut after = before.clone();
    after.columns["a"] = required("integer");
    let mut plain = retype("a", "text", "integer");
    let Change::Column(ColumnChange::AlterColumnType {
        from_nullable,
        to_nullable,
        ..
    }) = &mut plain.change
    else {
        panic!("a retype");
    };
    (*from_nullable, *to_nullable) = (false, false);
    let mut external = plain.clone();
    let Change::Column(ColumnChange::AlterColumnType {
        through_external_partitions,
        ..
    }) = &mut external.change
    else {
        panic!("a retype");
    };
    *through_external_partitions = true;
    only_unflagged(&before, &after, plain, external);

    let mut after = before.clone();
    after.columns["a"] = col("text");
    let nullability = |through_external_partitions| {
        PlannedChange::new(Change::Column(ColumnChange::AlterColumnNullability {
            uid: uid(UidKind::Column, "a"),
            column: tn("t").column("a"),
            ty: ty("text"),
            to_nullable: true,
            collation: None,
            through_external_partitions,
        }))
    };
    only_unflagged(&before, &after, nullability(false), nullability(true));

    let mut after = before.clone();
    after.primary_key = Some(key("a"));
    let primary = |nonclustered| {
        let mut planned = set_key(None, Some(key("a")));
        let Change::Constraint(ConstraintChange::SetPrimaryKey {
            nonclustered: flag, ..
        }) = &mut planned.change
        else {
            panic!("a key");
        };
        *flag = nonclustered;
        planned
    };
    only_unflagged(&before, &after, primary(false), primary(true));

    let unique = UniqueConstraint {
        columns: vec!["a".into()],
        filegroup: None,
        storage_parameters: Default::default(),
    };
    let mut after = before.clone();
    after.unique.insert("u".into(), unique.clone());
    let add_unique = |clustered| {
        PlannedChange::new(Change::Constraint(ConstraintChange::AddUnique {
            table: tn("t"),
            name: "u".into(),
            constraint: unique.clone(),
            clustered,
        }))
    };
    only_unflagged(&before, &after, add_unique(false), add_unique(true));

    let mut after = before.clone();
    after.indexes.insert("t_a".into(), index("a"));
    let add_index = |clustered, rehearsal| {
        PlannedChange::new(Change::Index(IndexChange::AddIndex {
            table: tn("t"),
            name: "t_a".into(),
            index: Box::new(index("a")),
            clustered,
            rehearsal,
        }))
    };
    only_unflagged(
        &before,
        &after,
        add_index(false, None),
        add_index(true, None),
    );
    let rehearsed = Some(Box::new(pbps_model::adoption::AdditionRehearsal {
        partitions: Vec::new(),
    }));
    only_unflagged(
        &before,
        &after,
        add_index(false, None),
        add_index(false, rehearsed),
    );
}

fn only_unflagged(before: &Table, after: &Table, plain: PlannedChange, flagged: PlannedChange) {
    emitted(&[rebuild(before, after), plain]).expect("emits without the flag");
    let words = refused(&[rebuild(before, after), flagged.clone()]);
    assert!(words.contains("does not fit"), "{words}: {flagged:?}");
}

/// SQLite compares table names with ASCII case ignored, so a change under
/// another spelling is a change of the same table.
#[test]
fn a_table_under_another_spelling_is_the_same_table() {
    let before = table(&[("a", col("text")), ("b", col("text"))]);
    let mut after = before.clone();
    after.columns["a"] = col("integer");
    after.columns.shift_remove("b");
    let head = rebuild(&before, &after);
    let part = retype("a", "text", "integer");

    let mut again = head.clone();
    if let Change::Table(TableChange::RebuildTable { name, .. }) = &mut again.change {
        *name = tn("T");
    }
    let sound = [head.clone(), part.clone(), drop_column("b")];
    let why = counted(
        &[&sound[..], &[rebuild_other(), again]].concat(),
        PlanMode::Transactional,
    )
    .expect_err("twice");
    assert!(why.to_string().contains("twice"), "{why}");

    let apart = add_check("T", "k", "a > 0");
    for changes in [
        [&[apart.clone()][..], &sound].concat(),
        [&sound[..], &[rebuild_other(), apart]].concat(),
    ] {
        let why = counted(&changes, PlanMode::Transactional).expect_err("apart");
        assert!(why.to_string().contains("stands apart"), "{why}");
    }

    // Directly behind its rebuild it is a part, and its row requirement is the
    // rebuild's.
    let requirement = DropRequirement {
        table_uid: uid(UidKind::Table, "t"),
        predicate: "b IS NULL".into(),
        required_at: "2026-12-04".into(),
        operator: "reviewer".into(),
    };
    let mut spelled = drop_column("b");
    if let Change::Column(ColumnChange::DropColumn { column, .. }) = &mut spelled.change {
        column.table = tn("T");
    }
    spelled.drop_guard = Some(DropGuard {
        table_uid: uid(UidKind::Table, "t"),
        table: tn("T"),
        detach_from: None,
        requirements: [(uid(UidKind::Column, "b"), requirement)].into(),
    });
    let changes = [head, part, spelled];
    let d = Sqlite::default();
    let counts: Vec<usize> = (0..changes.len())
        .map(|position| {
            d.statement_count_in(&changes, position, PlanMode::Transactional)
                .expect("counted")
        })
        .collect();
    assert_eq!(counts, [6, 0, 0]);
    let out = emitted(&changes).expect("emits");
    assert_eq!(
        out[0].drop_guard.as_ref().map(|g| g.requirements.len()),
        Some(1)
    );
}

/// What the mark says the statements make is what SQLite then holds: the
/// precheck, asked again of the rebuilt table, finds the same order.
#[test]
fn the_mark_lists_the_uniqueness_rules_in_the_order_the_statements_make_them() {
    let unique = |column: &str| UniqueConstraint {
        columns: vec![column.into()],
        filegroup: None,
        storage_parameters: Default::default(),
    };
    let mut before = table(&[
        ("a", col("integer")),
        ("b", col("text")),
        ("c", col("text")),
    ]);
    before.primary_key = Some(key("b"));
    before.unique.insert("uq_z".into(), unique("a"));
    before.unique.insert("uq_a".into(), unique("c"));
    for (name, column) in [("ix_z", "a"), ("ix_a", "c")] {
        let mut on = index(column);
        on.unique = true;
        before.indexes.insert(name.into(), on);
    }
    before.indexes.insert("plain".into(), index("b"));
    let mut after = before.clone();
    after.columns[&ColumnName::from("a")] = col("text");
    let out = emitted(&[rebuild(&before, &after), retype("a", "integer", "text")]).expect("emits");
    let check = out[0].rebuild.clone().expect("marked");

    let over = |name: Option<&str>, column: &str| UniqueRule::Constraint {
        name: name.map(Into::into),
        columns: vec![column.into()],
    };
    let on = |name: &str| UniqueRule::Index {
        name: name.into(),
        stands_as: vec![name.into()],
    };
    assert_eq!(
        check.unique_rules,
        vec![
            over(None, "b"),
            over(Some("uq_a"), "c"),
            over(Some("uq_z"), "a"),
            on("ix_a"),
            on("ix_z"),
        ]
    );

    let c = Connection::open_in_memory().expect("opens");
    let run = |statements: &[Statement]| {
        for statement in statements {
            c.execute_batch(&statement.sql)
                .unwrap_or_else(|e| panic!("{}: {e}", statement.sql));
        }
    };
    c.execute_batch("PRAGMA foreign_keys = OFF").expect("sets");
    run(&crate::emit::table::create(&tn("t"), &before).expect("creates"));
    crate::rebuild::precheck(&c, &check).expect("as the dialect made it");
    run(&out);
    crate::rebuild::precheck(&c, &check).expect("as the rebuild made it");
    // And it does look: the older index made again is the newer one.
    c.execute_batch("DROP INDEX ix_a; CREATE UNIQUE INDEX ix_a ON t (c)")
        .expect("remade");
    let said = crate::rebuild::precheck(&c, &check)
        .expect_err("reordered")
        .to_string();
    assert!(said.contains("`ix_z` was made before"), "{said}");

    // An index stands by its definition: a renamed one under its old name, a
    // changed one under none.
    let renamed = PlannedChange::new(Change::Index(IndexChange::DropIndex {
        table: tn("t"),
        name: "ix_a".into(),
    }));
    let added = |name: &str, index: &Index| {
        PlannedChange::new(Change::Index(IndexChange::AddIndex {
            table: tn("t"),
            name: name.into(),
            index: Box::new(index.clone()),
            clustered: false,
            rehearsal: None,
        }))
    };
    let mut after = before.clone();
    let kept = after
        .indexes
        .remove(&ObjectLocalName::new("ix_a"))
        .expect("there");
    after.indexes.insert("ix_m".into(), kept.clone());
    let mut changed = after
        .indexes
        .remove(&ObjectLocalName::new("ix_z"))
        .expect("there");
    changed.columns[0].descending = true;
    after.indexes.insert("ix_z".into(), changed.clone());
    let gone = PlannedChange::new(Change::Index(IndexChange::DropIndex {
        table: tn("t"),
        name: "ix_z".into(),
    }));
    let out = emitted(&[
        rebuild(&before, &after),
        renamed,
        gone,
        added("ix_m", &kept),
        added("ix_z", &changed),
    ])
    .expect("emits");
    let rules = &out[0].rebuild.as_ref().expect("marked").unique_rules;
    let index_rule = |name: &str, stands_as: &[&str]| UniqueRule::Index {
        name: name.into(),
        stands_as: stands_as.iter().map(|n| (*n).into()).collect(),
    };
    assert_eq!(
        rules[3..],
        [index_rule("ix_m", &["ix_a"]), index_rule("ix_z", &[])],
        "{rules:?}"
    );

    // The rowid takes no index.
    before.primary_key = Some(key("a"));
    let mut after = before.clone();
    after.columns[&ColumnName::from("c")] = col("integer");
    let out = emitted(&[rebuild(&before, &after), retype("c", "text", "integer")]).expect("emits");
    let rules = &out[0].rebuild.as_ref().expect("marked").unique_rules;
    assert_eq!(rules[0], over(Some("uq_a"), "c"), "{rules:?}");
}
