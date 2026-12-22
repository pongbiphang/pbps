//! The table rebuild's statements, on plans written by hand, which reach forms
//! the differ does not plan yet (item 8 of #2950). `rebuild_plan` covers the
//! planned ones.

use pbps_dialect::lower::lower_all;
use pbps_dialect::{AddedByRebuild, Dialect as _, NewKey, PlanDialect as _, RebuildSequence};
use pbps_model::{
    ChangeSet, CheckConstraint, ColumnChange, ColumnName, ConstraintChange, DropGuard,
    DropRequirement, ForeignKey, IdsFile, Index, IndexChange, IndexColumn, IndexKey,
    ObjectLocalName, PlanBaseline, PlanMode, PlanOrigin, PrimaryKey, ReferentialAction, SavedPlan,
    StoredKey, StoredLayout, Strategy, TableChange, Tombstone, UniqueConstraint, ValueSource,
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

/// The rebuild of a table the database holds in the order of the names, with
/// no statistics.
fn rebuild(before: &Table, after: &Table) -> PlannedChange {
    rebuild_of("t", before, after, StoredLayout::by_name(before), false)
}

fn rebuild_of(
    table: &str,
    before: &Table,
    after: &Table,
    layout: StoredLayout,
    statistics: bool,
) -> PlannedChange {
    PlannedChange::new(Change::Table(TableChange::RebuildTable {
        restated: Vec::new(),
        rowid: pbps_model::RowidColumns::between(
            table_rebuild::alias(before),
            table_rebuild::alias(after),
        ),
        uid: uid(UidKind::Table, table),
        name: tn(table),
        before: Box::new(before.clone()),
        after: Box::new(after.clone()),
        layout: Box::new(layout),
        statistics,
        max_rows: pbps_model::DEFAULT_REBUILD_MAX_ROWS,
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
            "ALTER TABLE main.\"t\" ADD COLUMN \"n\" integer;".to_owned(),
            [
                "CREATE TABLE main.\"",
                &between,
                "\" (\n    \"b\" text,\n    \"a\" text,\n    \"n\" integer\n);"
            ]
            .concat(),
            [
                "INSERT INTO main.\"",
                &between,
                "\" (rowid, \"b\", \"a\", \"n\") SELECT rowid, \"b\", \"a\", \"n\" FROM main.\"t\";"
            ]
            .concat(),
            "DROP TABLE main.\"t\";".to_owned(),
            "PRAGMA legacy_alter_table = ON;".to_owned(),
            ["ALTER TABLE main.\"", &between, "\" RENAME TO \"t\";"].concat(),
            "PRAGMA legacy_alter_table = OFF;".to_owned(),
            "CREATE INDEX main.\"t_a\" ON \"t\" (\"a\");".to_owned(),
        ]
    );
    assert_eq!(out[5].renames, vec![(tn(&between), tn("t"))]);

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

/// An added column's part carries the type as declared and the head's tables
/// carry this engine's spelling of it: the replay compares the two as one type.
/// A part of another type still makes another table.
#[test]
fn an_added_column_under_another_spelling_of_its_type_is_the_same_column() {
    let before = table(&[("a", col("integer"))]);
    let after = table(&[("a", col("text")), ("n", col("varchar(10)"))]);
    let added = |ty: &str| {
        [
            rebuild(&before, &after),
            add_column("n", col(ty)),
            retype("a", "integer", "text"),
        ]
    };
    let out = emitted(&added("character varying(10)")).expect("emits");
    assert!(sql_text(&out)[0].contains("\"n\" varchar(10)"), "{out:?}");
    let other = refused(&added("integer"));
    assert!(
        other.contains("do not make the whole difference"),
        "{other}"
    );
}

/// A column `ADD COLUMN` takes is added by it and then copied, so the rows hold
/// what two plans would leave them. An insert that leaves the column out reads
/// some defaults otherwise, and gives a key no value at all (DEC-3544.1).
#[test]
fn the_rows_hold_what_add_column_gives_an_added_column() {
    let with = |ty: &str, default: &str| {
        let mut added = col(ty);
        added.value_source = ValueSource::Default(default.into());
        added
    };
    let held = |statements: &[pbps_dialect::Statement], rows_held: &str| {
        let mut fresh = crate::tests::Fresh::memory();
        let c = fresh.connection();
        c.execute_batch(&["CREATE TABLE t(a integer);", rows_held].concat())
            .unwrap();
        let ran = run(c, statements);
        (
            ran,
            rows(c, "SELECT rowid, quote(a), quote(n) FROM t ORDER BY 2", &[]),
        )
    };
    const TWO: &str = "INSERT INTO t(rowid, a) VALUES (7, 1), (40, 2)";
    let before = table(&[("a", col("integer"))]);
    for (ty, default, value) in [
        ("text", "1.00", "'1.00'"),
        ("text", "1e3", "'1e3'"),
        ("text", "-1.50", "'-1.50'"),
        ("text", "9223372036854775808", "'9223372036854775808'"),
        ("integer", "'1.0'", "1"),
        ("text", "'k'", "'k'"),
    ] {
        let widened = table(&[("a", col("integer")), ("n", with(ty, default))]);
        let mut after = widened.clone();
        after.columns["a"] = col("text");
        let add = || add_column("n", with(ty, default));
        let retyped = || retype("a", "integer", "text");
        let one = emitted(&[rebuild(&before, &after), add(), retyped()]).expect("emits");
        let mut two = emitted(&[add()]).expect("emits");
        two.extend(emitted(&[rebuild(&widened, &after), retyped()]).expect("emits"));
        // The marks are asked before the first statement, whichever it is.
        assert!(one[0].rebuild.is_some() && one[0].sql.contains(" ADD COLUMN "));
        let (ran, left) = held(&one, TWO);
        ran.expect("runs");
        assert_eq!(
            left,
            vec![vec!["7", "'1'", value], vec!["40", "'2'", value]],
            "{default}"
        );
        assert_eq!(left, held(&two, TWO).1, "{default}");
    }

    // The key the default fills is the one row's rowid; two rows cannot share
    // it, and the plan is refused with the table as it stood.
    let keyed = |default: &str| {
        let mut added = with("integer", default);
        added.nullable = default == "NULL";
        let mut after = table(&[("a", col("integer")), ("n", added.clone())]);
        after.primary_key = Some(key("n"));
        emitted(&[
            rebuild(&before, &after),
            add_column("n", added),
            set_key(None, Some(key("n"))),
        ])
        .expect("emits")
    };
    let out = keyed("42");
    assert_eq!(out[0].rebuild.as_ref().expect("marked").new_key, None);
    let (ran, left) = held(&out, "INSERT INTO t(rowid, a) VALUES (7, 1)");
    ran.expect("runs");
    assert_eq!(left, vec![vec!["42", "1", "42"]]);
    let why = held(&out, TWO).0.expect_err("a duplicate");
    assert!(why.contains("UNIQUE constraint failed"), "{why}");
    let why = held(&keyed("'x'"), TWO).0.expect_err("no integer");
    assert!(why.contains("datatype mismatch"), "{why}");
    // NULL fills nothing: the mark asks for a table with no row.
    assert_eq!(
        keyed("NULL")[0].rebuild.as_ref().expect("marked").new_key,
        Some(NewKey::Unfilled("n".into()))
    );
}

/// A column with a default `ADD COLUMN` refuses is the rebuild's to write
/// (DEC-3544.6): a nullable one keeps NULL in the rows that exist, a `NOT NULL`
/// one takes the default in them, and a row written later takes it in both.
/// Negative: a constant default is added in place and the copy carries it.
#[test]
fn a_default_add_column_refuses_is_null_in_old_rows_when_nullable_and_the_default_when_not() {
    let with = |default: &str, nullable: bool| {
        let mut added = col("text");
        added.value_source = ValueSource::Default(default.into());
        added.nullable = nullable;
        added
    };
    let held = |statements: &[pbps_dialect::Statement], more: &str| {
        let mut fresh = crate::tests::Fresh::memory();
        let c = fresh.connection();
        c.execute_batch("CREATE TABLE t(a integer); INSERT INTO t(a) VALUES (1), (2), (3)")
            .unwrap();
        run(c, statements).expect("runs");
        c.execute_batch(more).unwrap();
        rows(c, "SELECT a, quote(n) FROM t ORDER BY a", &[])
    };
    let before = table(&[("a", col("integer"))]);
    let made = |default: &str, nullable: bool| {
        let added = with(default, nullable);
        let after = table(&[("a", col("integer")), ("n", added.clone())]);
        emitted(&[rebuild(&before, &after), add_column("n", added)]).expect("emits")
    };
    let copy = |statements: &[pbps_dialect::Statement]| {
        statements
            .iter()
            .find(|s| s.sql.starts_with("INSERT INTO"))
            .expect("a copy")
            .sql
            .clone()
    };
    for default in [
        "CURRENT_TIMESTAMP",
        "CURRENT_DATE",
        "CURRENT_TIME",
        "(1+1)",
        "(random())",
        "(datetime('now'))",
        "(abs(-1))",
    ] {
        // Nullable: the copy names the column and gives NULL; no `ADD COLUMN`.
        let nullable = made(default, true);
        assert!(
            nullable.iter().all(|s| !s.sql.contains(" ADD COLUMN ")),
            "{default}"
        );
        assert!(
            copy(&nullable).contains("\"n\") SELECT") && copy(&nullable).contains(", NULL FROM"),
            "{default}: {}",
            copy(&nullable)
        );
        let left = held(&nullable, "INSERT INTO t(a) VALUES (9)");
        assert_eq!(
            left[..3],
            [vec!["1", "NULL"], vec!["2", "NULL"], vec!["3", "NULL"]],
            "{default}"
        );
        assert_ne!(
            left[3][1], "NULL",
            "a later row takes the default: {default}"
        );
        // `NOT NULL`: the copy leaves it out and the default fills each row.
        let required = made(default, false);
        assert!(
            !copy(&required).contains("\"n\""),
            "{default}: {}",
            copy(&required)
        );
        let left = held(&required, "INSERT INTO t(a) VALUES (9)");
        assert!(
            left.iter().all(|row| row[1] != "NULL"),
            "{default}: {left:?}"
        );
    }
    // The mark asks the engine about every column written for its default,
    // nullable or not: one list from the one answer (DEC-3544.7). Nothing is
    // asked of a column nothing fills, nor of one in place.
    for nullable in [true, false] {
        let out = made("(1+1)", nullable);
        let asked = &out[0].rebuild.as_ref().expect("marked").written_for_default;
        assert_eq!(asked.len(), 1, "{nullable}");
        assert_eq!(asked[0].0.raw(), "n");
        assert_eq!(asked[0].1, "(1+1)");
    }
    let mut none = col("text");
    none.nullable = false;
    let after = table(&[("a", col("integer")), ("n", none.clone())]);
    let out = emitted(&[rebuild(&before, &after), add_column("n", none)]).expect("emits");
    assert!(
        out[0]
            .rebuild
            .as_ref()
            .expect("marked")
            .written_for_default
            .is_empty()
    );
    assert!(
        made("'k'", true)[0]
            .rebuild
            .as_ref()
            .expect("marked")
            .written_for_default
            .is_empty()
    );
    // The value is the default itself, row by row.
    let left = held(&made("(1+1)", false), "");
    assert!(left.iter().all(|row| row[1] == "'2'"), "{left:?}");
    let left = held(&made("(random())", false), "");
    let distinct: std::collections::BTreeSet<&String> = left.iter().map(|row| &row[1]).collect();
    assert_eq!(
        distinct.len(),
        3,
        "random() is asked for each row: {left:?}"
    );
    // Negative: a constant default is the engine's own `ADD COLUMN`, and the
    // rows that exist hold it, nullable or not.
    for nullable in [true, false] {
        let constant = made("'k'", nullable);
        assert!(constant.iter().any(|s| s.sql.contains(" ADD COLUMN ")));
        assert!(!copy(&constant).contains("NULL"), "{}", copy(&constant));
        let left = held(&constant, "");
        assert!(left.iter().all(|row| row[1] == "'k'"), "{left:?}");
    }
}

/// The rebuild writes an added column for its default only where the default
/// is what needs it. A constant default, in any spelling the engine takes in
/// place, is never the rebuild's (it would hold NULL in the rows that exist
/// where `ADD COLUMN` gives the constant); nor is a name of the rowid with one.
#[test]
fn only_a_default_add_column_refuses_makes_the_rebuild_write_the_column() {
    let d = Sqlite::default();
    let with = |default: &str, nullable: bool| {
        let mut added = col("text");
        added.value_source = ValueSource::Default(default.into());
        added.nullable = nullable;
        added
    };
    for default in [
        "'k'", "1", "(1)", "(-1)", "('x')", "(NULL)", "(+1)", "+1", "TRUE", "((1))",
    ] {
        for nullable in [true, false] {
            let change = add_column("n", with(default, nullable));
            assert!(
                d.rebuild_writes_added_column(&change.change, None)
                    .is_none()
                    || (!nullable && default.contains("NULL")),
                "{default} {nullable}"
            );
        }
        assert!(
            !d.needs_table_rebuild(&add_column("n", with(default, true)).change)
                || default.contains("NULL"),
            "{default}"
        );
    }
    for default in ["CURRENT_TIMESTAMP", "(1+1)", "(random())"] {
        for nullable in [true, false] {
            let change = add_column("n", with(default, nullable));
            let how = d.rebuild_writes_added_column(&change.change, None);
            assert_eq!(
                how,
                Some(if nullable {
                    AddedByRebuild::Null
                } else {
                    AddedByRebuild::Default
                }),
                "{default} {nullable}"
            );
        }
    }
    // `NOT NULL` that nothing fills: no default, or the default NULL.
    let mut none = col("text");
    none.nullable = false;
    assert_eq!(
        d.rebuild_writes_added_column(&add_column("n", none).change, None),
        Some(AddedByRebuild::Nothing)
    );
    assert_eq!(
        d.rebuild_writes_added_column(&add_column("n", with("NULL", false)).change, None),
        Some(AddedByRebuild::Nothing)
    );
    // The column that is the table's rowid alias has no value for the rows,
    // whatever its default says.
    let mut keyed = table(&[("a", col("integer")), ("n", with("(40+2)", false))]);
    keyed.columns["n"].ty = "integer".parse().unwrap();
    keyed.primary_key = Some(key("n"));
    let mut serial = with("(40+2)", false);
    serial.ty = "integer".parse().unwrap();
    assert_eq!(
        d.rebuild_writes_added_column(&add_column("n", serial).change, Some(&keyed)),
        Some(AddedByRebuild::Key)
    );
    // A name of the rowid is refused by the engine whatever it holds: the
    // rebuild does not write it, and a constant default is never turned to NULL.
    let rowid = add_column("rowid", with("'k'", true));
    assert!(d.needs_table_rebuild(&rowid.change));
    assert_eq!(d.rebuild_writes_added_column(&rowid.change, None), None);
    let before = table(&[("a", col("integer"))]);
    let after = table(&[("a", col("integer")), ("rowid", with("'k'", true))]);
    if let Ok(out) = emitted(&[rebuild(&before, &after), rowid]) {
        assert!(
            out.iter().all(|s| !s.sql.contains(", NULL FROM")),
            "{out:?}"
        );
    }
    // Not an added column at all.
    assert_eq!(
        d.rebuild_writes_added_column(&retype("a", "integer", "text").change, None),
        None
    );
}

fn drop_unique(name: &str) -> PlannedChange {
    PlannedChange::new(Change::Constraint(ConstraintChange::DropUnique {
        table: tn("t"),
        name: name.into(),
    }))
}

/// A column `DROP COLUMN` takes is dropped by the engine on the table that
/// stands, ahead of the rebuild, which does not copy it; and the mark is asked
/// before that first statement, of the table as it stands (DEC-3544.2).
#[test]
fn a_column_dropped_in_place_begins_the_rebuild_and_is_not_copied() {
    let before = table(&[("a", col("text")), ("b", col("text")), ("c", col("text"))]);
    let mut after = table(&[("a", col("integer")), ("b", col("text"))]);
    after.indexes.insert("t_b".into(), index("b"));
    let mut before = before;
    before.indexes.insert("t_b".into(), index("b"));
    let changes = [
        rebuild(&before, &after),
        retype("a", "text", "integer"),
        drop_column("c"),
    ];
    let out = emitted(&changes).expect("emits");
    assert_eq!(out[0].sql, "ALTER TABLE main.\"t\" DROP COLUMN \"c\";");
    let check = out[0].rebuild.as_ref().expect("marked");
    let planned: Vec<&str> = check.columns.iter().map(ColumnName::raw).collect();
    assert_eq!(planned, ["a", "b", "c"]);
    let copy = out
        .iter()
        .find(|s| s.sql.starts_with("INSERT"))
        .expect("copies");
    assert!(!copy.sql.contains("\"c\""), "{}", copy.sql);
    assert_eq!(
        out.iter().filter(|s| s.sql.contains("DROP COLUMN")).count(),
        1,
        "{:?}",
        sql_text(&out)
    );
    assert_eq!(counted(&changes, PlanMode::Transactional), Ok(out.len()));

    let mut fresh = crate::tests::Fresh::memory();
    let c = fresh.connection();
    c.execute_batch(
        "CREATE TABLE t(a text, b text, c text); CREATE INDEX t_b ON t(b); \
         INSERT INTO t(rowid, a, b, c) VALUES (7, '1', 'x', 'p'), (40, '2', 'y', 'q');",
    )
    .unwrap();
    run(c, &out).expect("runs");
    assert_eq!(
        rows(c, "SELECT name FROM pragma_table_xinfo('t')", &[]),
        vec![vec!["a"], vec!["b"]]
    );
    assert_eq!(
        rows(c, "SELECT rowid, quote(a) FROM t ORDER BY 1", &[]),
        vec![vec!["7", "1"], vec!["40", "2"]]
    );
}

/// Where a unique constraint or a key holds the column, the rebuild writes the
/// table without it and with the column still there, and the engine drops the
/// column from the rebuilt table, after its indexes are made; the rows keep
/// their rowids (DEC-3544.2).
#[test]
fn a_column_a_key_holds_is_copied_by_the_rebuild_and_dropped_behind_it() {
    let mut before = table(&[("a", col("text")), ("c", col("text")), ("b", col("text"))]);
    before.unique.insert(
        "uq".into(),
        UniqueConstraint {
            columns: vec!["c".into()],
            storage_parameters: Default::default(),
            filegroup: None,
        },
    );
    before.indexes.insert("t_b".into(), index("b"));
    let mut after = table(&[("a", col("text")), ("b", col("text"))]);
    after.indexes.insert("t_b".into(), index("b"));
    let changes = [
        rebuild(&before, &after),
        drop_unique("uq"),
        drop_column("c"),
    ];
    let out = emitted(&changes).expect("emits");
    let text = sql_text(&out);
    let at = |needle: &str| {
        out.iter()
            .position(|s| s.sql.contains(needle))
            .unwrap_or_else(|| panic!("{needle}: {text:?}"))
    };
    assert!(out[0].sql.starts_with("CREATE TABLE"), "{text:?}");
    // Each name once, in the order of the written table.
    assert!(
        out[at("INSERT")]
            .sql
            .contains("(rowid, \"a\", \"c\", \"b\") SELECT rowid, \"a\", \"c\", \"b\" FROM"),
        "{text:?}"
    );
    assert!(at("RENAME TO") < at("CREATE INDEX"), "{text:?}");
    assert!(at("CREATE INDEX") < at("DROP COLUMN"), "{text:?}");
    assert_eq!(out.len() - 1, at("DROP COLUMN"), "{text:?}");
    assert_eq!(counted(&changes, PlanMode::Transactional), Ok(out.len()));

    let mut fresh = crate::tests::Fresh::memory();
    let c = fresh.connection();
    c.execute_batch(
        "CREATE TABLE t(a text, c text, b text, CONSTRAINT uq UNIQUE (c)); \
         CREATE INDEX t_b ON t(b); \
         INSERT INTO t(rowid, a, c, b) VALUES (7, '1', 'p', 'x'), (40, '2', 'q', 'y');",
    )
    .unwrap();
    run(c, &out).expect("runs");
    assert_eq!(
        rows(c, "SELECT name FROM pragma_table_xinfo('t')", &[]),
        vec![vec!["a"], vec!["b"]]
    );
    assert_eq!(
        rows(c, "SELECT rowid, quote(a), quote(b) FROM t ORDER BY 1", &[]),
        vec![vec!["7", "'1'", "'x'"], vec!["40", "'2'", "'y'"]]
    );

    // Two such columns, each listed once.
    let mut two = table(&[
        ("a", col("text")),
        ("c", col("text")),
        ("d", col("text")),
        ("b", col("text")),
    ]);
    for (name, column) in [("uq_c", "c"), ("uq_d", "d")] {
        two.unique.insert(
            name.into(),
            UniqueConstraint {
                columns: vec![column.into()],
                storage_parameters: Default::default(),
                filegroup: None,
            },
        );
    }
    let out = emitted(&[
        rebuild(&two, &table(&[("a", col("text")), ("b", col("text"))])),
        drop_unique("uq_c"),
        drop_unique("uq_d"),
        drop_column("c"),
        drop_column("d"),
    ])
    .expect("emits");
    let copy = out
        .iter()
        .find(|s| s.sql.starts_with("INSERT"))
        .expect("copies");
    assert!(
        copy.sql.contains(
            "(rowid, \"a\", \"c\", \"d\", \"b\") SELECT rowid, \"a\", \"c\", \"d\", \"b\" FROM"
        ),
        "{}",
        copy.sql
    );

    // A check that spells the column holds it too: the drop waits behind the
    // rebuild, where the engine refuses it as it would any time.
    let mut checked = table(&[("a", col("text")), ("c", col("text"))]);
    checked.checks.insert(
        "ck".into(),
        CheckConstraint {
            expression: "c <> ''".into(),
        },
    );
    let after = table(&[("a", col("text"))]);
    let out = emitted(&[
        rebuild(&checked, &after),
        PlannedChange::new(Change::Constraint(ConstraintChange::DropCheck {
            table: tn("t"),
            name: "ck".into(),
        })),
        drop_column("c"),
    ])
    .expect("emits");
    assert!(
        out[0].sql.starts_with("CREATE TABLE"),
        "{:?}",
        sql_text(&out)
    );
    assert!(out.last().expect("last").sql.contains("DROP COLUMN"));

    // A replaced column that a check spells is no refusal of ours: a check is
    // text, so the drop is written ahead of the add and the engine judges it at
    // the rehearsal (DEC-3544.3). A key, a unique constraint or an index holds
    // it as a fact, and that is refused by name (the test of its own).
    let replaced = emitted(&[
        rebuild(&checked, &checked),
        drop_column("c"),
        add_column("c", col("text")),
    ])
    .expect("emits");
    let engine = sql_text(&replaced);
    assert!(
        engine[0].contains("DROP COLUMN") && engine[1].contains("ADD COLUMN"),
        "{engine:?}"
    );

    // The same name in another case is one name, and a check that reads a column
    // by a quoted name holding a double quote holds it as the bare spelling does.
    let unique = |column: &str| UniqueConstraint {
        columns: vec![column.into()],
        storage_parameters: Default::default(),
        filegroup: None,
    };
    let mut keyed = checked.clone();
    keyed.unique.insert("uq".into(), unique("c"));
    let mut recased = checked.clone();
    recased.columns.shift_remove("c");
    recased.columns.insert("C".into(), col("text"));
    let upper = emitted(&[
        rebuild(&keyed, &recased),
        drop_unique("uq"),
        drop_column("c"),
        add_column("C", col("text")),
    ])
    .expect_err("replaced")
    .to_string();
    assert!(upper.contains("dropped and added in one plan"), "{upper}");
    let mut quoted = table(&[("a", col("text")), ("b\"c", col("text"))]);
    quoted.checks.insert(
        "ck".into(),
        CheckConstraint {
            expression: "\"b\"\"c\" <> ''".into(),
        },
    );
    let out = emitted(&[
        rebuild(&quoted, &table(&[("a", col("text"))])),
        PlannedChange::new(Change::Constraint(ConstraintChange::DropCheck {
            table: tn("t"),
            name: "ck".into(),
        })),
        drop_column("b\"c"),
    ])
    .expect("emits");
    assert!(
        out[0].sql.starts_with("CREATE TABLE"),
        "{:?}",
        sql_text(&out)
    );
    assert!(out.last().expect("last").sql.contains("DROP COLUMN"));

    // Negative: a column nothing holds is not left for later.
    let plain = table(&[("a", col("text")), ("c", col("text"))]);
    let out = emitted(&[
        rebuild(&plain, &table(&[("a", col("text"))])),
        drop_column("c"),
    ])
    .expect("emits");
    assert!(out[0].sql.contains("DROP COLUMN"), "{:?}", sql_text(&out));
}

/// The one place where the one plan is stricter than the two: what the rebuild
/// could not write back is read from the table as it stands, the dropped
/// column's own text included. The one plan is refused before its first
/// statement, where the engine's drop first and the rebuild after pass
/// (DEC-3544.2).
#[test]
fn a_dropped_column_the_rebuild_could_not_write_back_refuses_the_one_plan_and_not_the_two() {
    let before = table(&[("a", col("text")), ("b", col("text")), ("c", col("text"))]);
    let after = table(&[("a", col("integer")), ("b", col("text"))]);
    let one = emitted(&[
        rebuild(&before, &after),
        retype("a", "text", "integer"),
        drop_column("c"),
    ])
    .expect("emits");
    let asked = |text: &str, check: &pbps_dialect::RebuildCheck| {
        let mut fresh = crate::tests::Fresh::memory();
        let c = fresh.connection();
        c.execute_batch(&[text, ";PRAGMA foreign_keys = OFF;"].concat())
            .unwrap();
        crate::rebuild::precheck(c, check)
    };
    let check = one[0].rebuild.as_ref().expect("marked");
    // Negative: a column with nothing to lose is no refusal.
    asked("CREATE TABLE t(a text, b text, c text)", check).expect("passes");
    // The column's own text holds a collation a rebuild would lose.
    let held = "CREATE TABLE t(a text, b text, c text COLLATE NOCASE)";
    let why = asked(held, check).expect_err("refused").to_string();
    assert!(
        why.contains("cannot write back what the table's own text holds"),
        "{why}"
    );

    // The two plans: the drop, and then the rebuild of the table without it.
    let left = table(&[("a", col("text")), ("b", col("text"))]);
    let two = emitted(&[rebuild(&left, &after), retype("a", "text", "integer")]).expect("emits");
    let mut fresh = crate::tests::Fresh::memory();
    let c = fresh.connection();
    c.execute_batch(&[held, ";PRAGMA foreign_keys = OFF;"].concat())
        .unwrap();
    c.execute_batch("ALTER TABLE t DROP COLUMN c").unwrap();
    crate::rebuild::precheck(c, two[0].rebuild.as_ref().expect("marked")).expect("passes");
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

/// An edit of a stored text beside a rebuild, or on a staged plan, is not one
/// the differ plans, and neither is written.
#[test]
fn an_edit_of_stored_types_is_refused_beside_a_rebuild_and_on_a_staged_plan() {
    let edit = PlannedChange::new(Change::Table(TableChange::EditStoredTypes {
        uid: uid(UidKind::Table, "u"),
        name: tn("u"),
        stored: "CREATE TABLE u (a varchar(10))".to_owned(),
        columns: vec![pbps_model::StoredRetype {
            uid: uid(UidKind::Column, "u.a"),
            column: ColumnName::from("a".to_owned()),
            from: "varchar(10)".parse().expect("a type"),
            to: "text".parse().expect("a type"),
        }],
    }));
    let alone = std::slice::from_ref(&edit);
    assert_eq!(emitted(alone).expect("alone").len(), 5);
    let before = table(&[("a", col("text"))]);
    for changes in [
        [rebuild(&before, &before), edit.clone()],
        [edit.clone(), rebuild(&before, &before)],
    ] {
        let words = refused(&changes);
        assert!(words.contains("holds no edit"), "{words}");
    }
    let d = Sqlite::default();
    // Edits that stand together are written by the first of them.
    let other = {
        let mut other = edit.clone();
        if let Change::Table(TableChange::EditStoredTypes { name, .. }) = &mut other.change {
            *name = tn("v");
        }
        other
    };
    let between = PlannedChange::new(Change::Table(TableChange::DropTable {
        uid: uid(UidKind::Table, "w"),
        name: tn("w"),
        detach_from: None,
    }));
    let counts = |changes: &[PlannedChange]| -> Vec<usize> {
        (0..changes.len())
            .map(|at| {
                d.emitted_at(changes, at, PlanMode::Transactional)
                    .expect("emits")
                    .len()
            })
            .collect()
    };
    assert_eq!(counts(&[edit.clone(), other.clone()]), [5, 0]);
    let both = emitted(&[edit.clone(), other.clone()]).expect("emits");
    let Some(pbps_dialect::SchemaEditCheck::Write(tables)) = both[1].schema_edit.as_deref() else {
        panic!("the second statement writes the texts");
    };
    let named: Vec<_> = tables.iter().map(|(name, _)| name.clone()).collect();
    assert_eq!(named, [tn("u"), tn("v")]);
    assert_eq!(
        counts(&[
            between.clone(),
            edit.clone(),
            other.clone(),
            between.clone()
        ]),
        [1, 5, 0, 1]
    );
    // A change between two edits splits them: nothing is moved across it, and
    // each edit writes its own tables where the plan has it.
    let apart = [edit.clone(), between.clone(), other.clone()];
    assert_eq!(counts(&apart), [5, 1, 5]);
    let statements = emitted(&apart).expect("emits");
    let written: Vec<Vec<TableName>> = statements
        .iter()
        .filter_map(|s| match s.schema_edit.as_deref() {
            Some(pbps_dialect::SchemaEditCheck::Write(tables)) => {
                Some(tables.iter().map(|(name, _)| name.clone()).collect())
            }
            Some(_) | None => None,
        })
        .collect();
    assert_eq!(written, [vec![tn("u")], vec![tn("v")]]);
    assert!(
        statements[5].sql.contains("DROP TABLE"),
        "{}",
        statements[5].sql
    );
    // A run is read forward only to the next other change.
    let third = {
        let mut third = edit.clone();
        if let Change::Table(TableChange::EditStoredTypes { name, .. }) = &mut third.change {
            *name = tn("w2");
        }
        third
    };
    assert_eq!(counts(&[edit.clone(), other, between, third]), [5, 0, 1, 5]);
    let many: Vec<PlannedChange> = (0..600)
        .map(|at| {
            let mut one = edit.clone();
            if let Change::Table(TableChange::EditStoredTypes { name, .. }) = &mut one.change {
                *name = tn(&format!("t{at}"));
            }
            one
        })
        .collect();
    let counted = counts(&many);
    assert_eq!(counted[0], 5);
    assert!(counted[1..].iter().all(|n| *n == 0), "{counted:?}");
    let words = d
        .emitted_at(alone, 0, PlanMode::Staged)
        .expect_err("refused")
        .to_string();
    assert!(words.contains("transactional"), "{words}");
    let ordered = pbps_diff::order::singleton(edit, PlanMode::Transactional, &d);
    let lowered = lower_all(&ordered as &dyn PlanView<Sqlite>, &d).expect("emits");
    let words = pbps_dialect::render_script(&lowered, &d, &pbps_model::SessionZone::utc())
        .expect_err("refused")
        .to_string();
    assert!(words.contains("stored types"), "{words}");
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

/// A plan of many parts and several rebuilds is read a fixed number of times:
/// the refusal asked before any catalog read walks back for no part, and an
/// emission checks the rebuilds whole once. Negative: the parts without their
/// rebuild are still refused.
#[test]
fn a_plan_of_rebuilds_is_not_read_again_for_each_part_or_table() {
    use table_rebuild::{HEAD_WALKS, WHOLE_PLAN_CHECKS};
    let changes = [block("t"), block("u")].concat();
    let set = pbps_model::ChangeSet {
        changes: changes.clone(),
    };

    let walks = HEAD_WALKS.with(std::cell::Cell::get);
    crate::catalog::inventory::refusals_from_the_plan(&set).expect("the rebuild writes each");
    assert_eq!(HEAD_WALKS.with(std::cell::Cell::get), walks);

    let checks = WHOLE_PLAN_CHECKS.with(std::cell::Cell::get);
    counted(&changes, PlanMode::Transactional).expect("counted");
    assert_eq!(WHOLE_PLAN_CHECKS.with(std::cell::Cell::get), checks + 1);

    let headless = pbps_model::ChangeSet {
        changes: changes[1..4].to_vec(),
    };
    crate::catalog::inventory::refusals_from_the_plan(&headless).expect_err("no rebuild");
}

/// A plan's own lowering and its count take which changes a rebuild performs
/// from one pass: neither walks back for any, and both give what asking one
/// position at a time does. Negative: a plan with no rebuild builds no list of
/// parts, and counts the same.
#[test]
fn a_plan_of_rebuilds_is_lowered_and_counted_without_walking_back_for_a_part() {
    use table_rebuild::HEAD_WALKS;
    let mut changes = [block("t"), block("u")].concat();
    // Admission holds each retype to the risk its two types make.
    for part in &mut changes {
        if matches!(part.change, Change::Column(_)) {
            part.risks.insert(pbps_model::RiskClass::Narrowing);
        }
    }
    let one_by_one = emitted(&changes).expect("emits");
    let mut ids = IdsFile::default();
    ids.tables.insert(uid(UidKind::Table, "t"), tn("t"));
    ids.tables.insert(uid(UidKind::Table, "u"), tn("u"));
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
            changes: changes.clone(),
        },
        ids,
    );
    let d = Sqlite::default();
    let checksum = wire.wire_fingerprint();
    let plan = pbps_diff::order::admit(
        wire,
        &d,
        std::path::Path::new("rebuilds.plan.json"),
        &checksum,
    )
    .expect("a hand-written plan of rebuilds is admitted");

    let walks = HEAD_WALKS.with(std::cell::Cell::get);
    let lowered = lower_all(&plan as &dyn PlanView<Sqlite>, &d).expect("emits");
    let count = d.prepare_statement_count(&changes, PlanMode::Transactional);
    let counted: usize = (0..changes.len())
        .map(|at| count(at).expect("counted"))
        .sum();
    assert_eq!(HEAD_WALKS.with(std::cell::Cell::get), walks);
    assert_eq!(lowered.statements(), one_by_one);
    assert_eq!(counted, one_by_one.len());

    assert_eq!(table_rebuild::part_heads(&changes).len(), changes.len());
    let plain = [drop_column("b"), drop_column("c")];
    assert_eq!(table_rebuild::part_heads(&plain).capacity(), 0);
    let count = d.prepare_statement_count(&plain, PlanMode::Transactional);
    let counted: usize = (0..plain.len()).map(|at| count(at).expect("counted")).sum();
    assert_eq!(counted, emitted(&plain).expect("emits").len());
    assert_eq!(counted, 2);
}

/// A rebuild of `table` that retypes each of its three columns.
fn block(table: &str) -> Vec<PlannedChange> {
    let mut before = table_of_three();
    let after = before.clone();
    before.columns.values_mut().for_each(|c| c.ty = ty("text"));
    let layout = StoredLayout::by_name(&before);
    let mut parts = vec![rebuild_of(table, &before, &after, layout, false)];
    for column in ["a", "b", "c"] {
        let mut part = retype(column, "text", "integer");
        if let Change::Column(ColumnChange::AlterColumnType { column, .. }) = &mut part.change {
            column.table = tn(table);
        }
        parts.push(part);
    }
    parts
}

fn table_of_three() -> Table {
    table(&[
        ("a", col("integer")),
        ("b", col("integer")),
        ("c", col("integer")),
    ])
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

/// A drop goes ahead of an add wherever a column stays after it: a table at
/// SQLite's column limit then has room for the added one, as two plans (the drop
/// first) have. Only where the drops would take every column the add goes first,
/// since the engine refuses to drop the last one (#3544).
#[test]
fn a_drop_goes_ahead_of_an_add_unless_it_would_take_the_last_column() {
    let order = |out: &[Statement]| -> Vec<String> {
        out.iter()
            .filter(|s| s.sql.contains("ADD COLUMN") || s.sql.contains("DROP COLUMN"))
            .map(|s| s.sql.clone())
            .collect()
    };
    let before = table(&[("a", col("text")), ("b", col("text")), ("c", col("text"))]);
    let after = table(&[
        ("a", col("integer")),
        ("b", col("text")),
        ("d", col("text")),
    ]);
    let out = emitted(&[
        rebuild(&before, &after),
        retype("a", "text", "integer"),
        add_column("d", col("text")),
        drop_column("c"),
    ])
    .expect("emits");
    assert_eq!(
        order(&out),
        [
            "ALTER TABLE main.\"t\" DROP COLUMN \"c\";",
            "ALTER TABLE main.\"t\" ADD COLUMN \"d\" text;"
        ]
    );
    // Every column goes: all the drops but the last, then the add, then the last,
    // which the engine refuses while no column stands.
    let before = table(&[("a", col("text")), ("b", col("text"))]);
    let after = table(&[("d", col("text"))]);
    let out = emitted(&[
        rebuild(&before, &after),
        add_column("d", col("text")),
        drop_column("a"),
        drop_column("b"),
    ])
    .expect("emits");
    assert_eq!(
        order(&out),
        [
            "ALTER TABLE main.\"t\" DROP COLUMN \"a\";",
            "ALTER TABLE main.\"t\" ADD COLUMN \"d\" text;",
            "ALTER TABLE main.\"t\" DROP COLUMN \"b\";"
        ]
    );
    // A column the rebuild drops late still stands while the early ones go.
    let mut held = table(&[("a", col("text")), ("c", col("text"))]);
    held.unique.insert("uq".into(), unique("c"));
    let after = table(&[("d", col("text"))]);
    let out = emitted(&[
        rebuild(&held, &after),
        add_column("d", col("text")),
        drop_unique("uq"),
        drop_column("a"),
        drop_column("c"),
    ])
    .expect("emits");
    assert!(
        order(&out)[0].contains("DROP COLUMN \"a\""),
        "{:?}",
        order(&out)
    );

    // At the column limit: 2000 columns, two dropped and one added, which the
    // engine takes only with the drops first (the copy lists the rowid too).
    let names: Vec<String> = (0..2000).map(|i| format!("c{i}")).collect();
    let wide = |names: &[String]| {
        table(
            &names
                .iter()
                .map(|n| (n.as_str(), col("text")))
                .collect::<Vec<_>>(),
        )
    };
    let before = wide(&names);
    let mut kept = names[..1998].to_vec();
    kept.push("z".into());
    let after = wide(&kept);
    let out = emitted(&[
        rebuild(&before, &after),
        add_column("z", col("text")),
        drop_column("c1998"),
        drop_column("c1999"),
    ])
    .expect("emits");
    let mut fresh = crate::tests::Fresh::memory();
    let c = fresh.connection();
    let ddl: Vec<String> = names.iter().map(|n| format!("{n} text")).collect();
    c.execute_batch(&format!("CREATE TABLE t({});", ddl.join(", ")))
        .unwrap();
    run(c, &out).expect("runs at the column limit");
    assert_eq!(
        rows(c, "SELECT count(*) FROM pragma_table_xinfo('t')", &[]),
        vec![vec!["1999"]]
    );
}

/// A table at SQLite's column limit: what holds the dropped column decides how
/// much room the one plan needs. Each holder, at a width the plan fits and at
/// the two it does not: the one plan runs or is refused by name with the count,
/// before any statement, where the engine's own words would come at the
/// rehearsal. At 1,999 columns two plans pass where the one is refused (a
/// column the rebuild still writes counts), at 2,000 neither passes (#3544).
#[test]
fn a_rebuild_that_needs_more_columns_than_sqlite_allows_is_refused_by_name_for_each_holder() {
    let names = |width: usize| -> Vec<String> {
        let mut v: Vec<String> = (0..width - 1).map(|i| format!("c{i}")).collect();
        v.push("h".into());
        v
    };
    let build = |cols: &[String], c0: &str| {
        table(
            &cols
                .iter()
                .map(|n| (n.as_str(), col(if n == "c0" { c0 } else { "text" })))
                .collect::<Vec<_>>(),
        )
    };
    let named = |change: Change| PlannedChange::new(change);
    for kind in ["index", "partial", "unique", "pk", "fk", "check"] {
        for width in [1998usize, 1999, 2000] {
            let cols = names(width);
            let mut before = build(&cols, "text");
            let mut mid_cols = cols.clone();
            mid_cols.pop();
            let mid = build(&mid_cols, "text");
            mid_cols.push("z".into());
            let after = build(&mid_cols, "integer");
            let (holder_ddl, drop) = match kind {
                "index" | "partial" => {
                    let mut ix = index(if kind == "index" { "h" } else { "c0" });
                    if kind == "partial" {
                        ix.filter = Some("h > ''".into());
                    }
                    before.indexes.insert("ix".into(), ix);
                    let on = if kind == "index" {
                        "t(h)"
                    } else {
                        "t(c0) WHERE h > ''"
                    };
                    (
                        format!("; CREATE INDEX ix ON {on}"),
                        named(Change::Index(IndexChange::DropIndex {
                            table: tn("t"),
                            name: "ix".into(),
                        })),
                    )
                }
                "unique" => {
                    before.unique.insert("uq".into(), unique("h"));
                    (String::new(), drop_unique("uq"))
                }
                "pk" => {
                    before.primary_key = Some(key("h"));
                    (String::new(), set_key(Some(key("h")), None))
                }
                "fk" => {
                    before.foreign_keys.insert("fk".into(), reference("h"));
                    (
                        String::new(),
                        named(Change::Constraint(ConstraintChange::DropForeignKey {
                            table: tn("t"),
                            name: "fk".into(),
                        })),
                    )
                }
                _ => {
                    before.checks.insert("ck".into(), check("h <> ''"));
                    (
                        String::new(),
                        named(Change::Constraint(ConstraintChange::DropCheck {
                            table: tn("t"),
                            name: "ck".into(),
                        })),
                    )
                }
            };
            let inline = match kind {
                "unique" => ", CONSTRAINT uq UNIQUE (h)",
                "pk" => ", PRIMARY KEY (h)",
                "fk" => ", CONSTRAINT fk FOREIGN KEY (h) REFERENCES p(id)",
                "check" => ", CONSTRAINT ck CHECK (h <> '')",
                _ => "",
            };
            let make = || {
                let mut fresh = crate::tests::Fresh::memory();
                let ddl: Vec<String> = cols.iter().map(|n| format!("{n} text")).collect();
                fresh
                    .connection()
                    .execute_batch(&format!(
                        "CREATE TABLE p(id integer primary key); CREATE TABLE t({}{inline}){holder_ddl}; \
                         INSERT INTO t(c0) VALUES ('1');",
                        ddl.join(", ")
                    ))
                    .unwrap();
                fresh
            };
            let one = [
                rebuild(&before, &after),
                retype("c0", "text", "integer"),
                add_column("z", col("text")),
                drop.clone(),
                drop_column("h"),
            ];
            let mut one_db = make();
            let said = format!("{kind} at {width}");
            if width == 1998 {
                let out = emitted(&one).expect(&said);
                run(one_db.connection(), &out).unwrap_or_else(|e| panic!("{said}: {e}"));
                assert_eq!(
                    rows(
                        one_db.connection(),
                        "SELECT count(*) FROM pragma_table_xinfo('t')",
                        &[]
                    ),
                    vec![vec!["1998"]],
                    "{said}"
                );
                continue;
            }
            let why = emitted(&one).expect_err(&said).to_string();
            assert!(why.contains("SQLite allows 2000"), "{said}: {why}");
            // Which of the three is over, with its count and the limit, and no
            // advice: whether another sequence fits depends on keys and rowids.
            let named = if width == 1999 {
                "its copy would list 2001 columns, the rowid included"
            } else {
                "the table would hold 2001 columns while the adds run"
            };
            assert!(why.contains(named), "{said}: {why}");
            assert!(
                why.contains("and SQLite allows 2000 (#3544)"),
                "{said}: {why}"
            );
            assert!(
                !why.contains("plan of their own") && !why.contains("first"),
                "{said}: {why}"
            );
            // The two plans: the holder and the column, then the add and retype.
            let mut two_db = make();
            let first = if matches!(kind, "index" | "partial") {
                two_db
                    .connection()
                    .execute_batch("DROP INDEX ix; ALTER TABLE t DROP COLUMN h")
                    .map_err(|e| format!("{e:?}"))
            } else {
                emitted(&[rebuild(&before, &mid), drop.clone(), drop_column("h")])
                    .map_err(|e| e.to_string())
                    .and_then(|out| run(two_db.connection(), &out))
            };
            let second = first.and_then(|()| {
                emitted(&[
                    rebuild(&mid, &after),
                    retype("c0", "text", "integer"),
                    add_column("z", col("text")),
                ])
                .map_err(|e| e.to_string())
                .and_then(|out| run(two_db.connection(), &out))
            });
            assert_eq!(second.is_ok(), width == 1999, "{said}: {second:?}");
        }
    }
}

/// A plan that drops nothing and only retypes a column of a 2,000-column table
/// is over the limit by the copy alone: the refusal names the copy and its
/// count, and does not advise a split, which cannot help it (#3544).
#[test]
fn a_rebuild_that_drops_and_adds_nothing_at_the_limit_names_the_copy_and_no_split() {
    let width = |n: usize, c0: &str| {
        table(
            &(0..n)
                .map(|i| format!("c{i}"))
                .map(|name| (name.clone(), col(if name == "c0" { c0 } else { "text" })))
                .collect::<Vec<_>>()
                .iter()
                .map(|(name, column)| (name.as_str(), column.clone()))
                .collect::<Vec<_>>(),
        )
    };
    let why = emitted(&[
        rebuild(&width(2000, "text"), &width(2000, "integer")),
        retype("c0", "text", "integer"),
    ])
    .expect_err("over the limit")
    .to_string();
    assert!(
        why.contains("its copy would list 2001 columns, the rowid included"),
        "{why}"
    );
    assert!(why.contains("and SQLite allows 2000 (#3544)"), "{why}");
    assert!(
        !why.contains("plan of their own") && !why.contains("first"),
        "{why}"
    );
    // Negative: one column fewer is rebuilt.
    emitted(&[
        rebuild(&width(1999, "text"), &width(1999, "integer")),
        retype("c0", "text", "integer"),
    ])
    .expect("1,999 columns and the rowid fit");
}

/// The `NULL`s the copy gives a nullable column with a default `ADD COLUMN`
/// refuses are listed in its select list and its insert list, so they count in
/// its width (measured: 2,000 expressions pass and 2,001 are refused, with and
/// without a rowid alias). One column over the limit is refused by name, and
/// the width before it is rebuilt.
#[test]
fn the_nulls_the_copy_gives_count_in_its_width() {
    let now = || {
        let mut added = col("text");
        added.value_source = ValueSource::Default("CURRENT_TIMESTAMP".into());
        added
    };
    let standing = |n: usize| {
        let names: Vec<String> = (0..n).map(|i| format!("c{i}")).collect();
        let columns: Vec<(&str, Column)> = names
            .iter()
            .map(|name| (name.as_str(), col("text")))
            .collect();
        (table(&columns), names)
    };
    let over = |n: usize| {
        let (before, _) = standing(n);
        let mut after = before.clone();
        after.columns.insert("n".into(), now());
        emitted(&[rebuild(&before, &after), add_column("n", now())])
    };
    let why = over(1999).expect_err("2,001 expressions").to_string();
    assert!(
        why.contains("its copy would list 2001 columns, the rowid included")
            && why.contains("and SQLite allows 2000 (#3544)"),
        "{why}"
    );
    // Negative: one column fewer is rebuilt, with 2,000 expressions.
    let out = over(1998).expect("2,000 fit");
    assert!(out.iter().any(|s| s.sql.contains(", NULL FROM")));
    // Negative: a `NOT NULL` column is left out of the copy and counts nothing.
    let (before, _) = standing(1999);
    let mut required = now();
    required.nullable = false;
    let mut after = before.clone();
    after.columns.insert("n".into(), required.clone());
    emitted(&[rebuild(&before, &after), add_column("n", required)]).expect("2,000 fit");
}

/// Every column replaced by new ones that `ADD COLUMN` takes, beside a rebuild
/// that a unique constraint asks for: the drops go ahead of the adds but the
/// last of them, which the engine would refuse while no column stands, and that
/// one goes right after the adds. So the table holds at most one old column
/// beside the new ones, and the result is what the declaration asks (#3544).
#[test]
fn a_table_whose_every_column_is_replaced_never_holds_all_of_both_at_once() {
    let new_columns: Vec<String> = (0..1999).map(|i| format!("n{i}")).collect();
    let before = table(&[("a", col("text")), ("b", col("text"))]);
    let mut after = table(
        &new_columns
            .iter()
            .map(|n| (n.as_str(), col("text")))
            .collect::<Vec<_>>(),
    );
    after.unique.insert(
        "uq".into(),
        UniqueConstraint {
            columns: vec!["n0".into()],
            filegroup: None,
            storage_parameters: Default::default(),
        },
    );
    let mut changes = vec![rebuild(&before, &after)];
    changes.extend(new_columns.iter().map(|n| add_column(n, col("text"))));
    changes.push(PlannedChange::new(Change::Constraint(
        ConstraintChange::AddUnique {
            table: tn("t"),
            name: "uq".into(),
            constraint: unique("n0"),
            clustered: false,
        },
    )));
    changes.extend([drop_column("a"), drop_column("b")]);
    let out = emitted(&changes).expect("a table of 1,999 columns and a rowid fits");
    let order: Vec<&str> = out
        .iter()
        .filter(|s| s.sql.contains("ADD COLUMN") || s.sql.contains("DROP COLUMN"))
        .map(|s| {
            if s.sql.contains("DROP COLUMN \"a\"") {
                "drop a"
            } else if s.sql.contains("DROP COLUMN \"b\"") {
                "drop b"
            } else {
                "add"
            }
        })
        .collect();
    assert_eq!(
        order.first(),
        Some(&"drop a"),
        "the drops but the last come first"
    );
    assert_eq!(
        order[..3],
        ["drop a", "add", "drop b"],
        "the last leaves after the first add"
    );
    assert_eq!(order.iter().filter(|o| **o == "add").count(), 1999);
    let mut fresh = crate::tests::Fresh::memory();
    let c = fresh.connection();
    c.execute_batch("CREATE TABLE t(a text, b text); INSERT INTO t VALUES ('x', 'y');")
        .unwrap();
    run(c, &out).expect("runs");
    assert_eq!(
        rows(c, "SELECT count(*) FROM pragma_table_xinfo('t')", &[]),
        vec![vec!["1999"]]
    );
    assert_eq!(
        rows(c, "SELECT name FROM pragma_table_xinfo('t') LIMIT 2", &[]),
        vec![vec!["n0"], vec!["n1"]]
    );
    assert_eq!(rows(c, "SELECT count(*) FROM t", &[]), vec![vec!["1"]]);
}

#[test]
fn a_table_that_drops_every_column_for_a_rebuilt_key_is_refused_while_an_added_one_may_stay() {
    let before = table(&[("a", col("text"))]);
    let mut after = table(&[("id", required("integer"))]);
    after.primary_key = Some(key("id"));
    let changes = [
        rebuild(&before, &after),
        add_column("id", required("integer")),
        set_key(None, Some(key("id"))),
        drop_column("a"),
    ];
    let why = emitted(&changes).expect_err("no column stays").to_string();
    assert!(why.contains("drops every column the table has"), "{why}");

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
    // The add and the drop of the engine come first, then the copy.
    let copy = out
        .iter()
        .find(|s| s.sql.starts_with("INSERT"))
        .expect("copies");
    assert!(
        copy.sql
            .contains("(rowid, \"id\") SELECT rowid, \"id\" FROM"),
        "{}",
        copy.sql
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
    assert_eq!(counts, [7, 0, 0]);
    let out = emitted(&changes).expect("emits");
    assert_eq!(
        out[0].drop_guard.as_ref().map(|g| g.requirements.len()),
        Some(1)
    );
}

fn unique(column: &str) -> UniqueConstraint {
    UniqueConstraint {
        columns: vec![column.into()],
        filegroup: None,
        storage_parameters: Default::default(),
    }
}

fn check(expression: &str) -> CheckConstraint {
    CheckConstraint {
        expression: expression.into(),
    }
}

fn reference(column: &str) -> ForeignKey {
    ForeignKey {
        columns: vec![column.into()],
        references_table: tn("p"),
        references_columns: vec!["id".into()],
        on_delete: ReferentialAction::NoAction,
        on_update: ReferentialAction::NoAction,
    }
}

/// Two of each kind of part, and the order a database could hold them in: each
/// against the names.
fn ordered() -> (Table, StoredLayout) {
    let mut before = table(&[
        ("a", col("integer")),
        ("b", col("text")),
        ("c", col("text")),
    ]);
    before.primary_key = Some(key("b"));
    before.unique.insert("uq_z".into(), unique("a"));
    before.unique.insert("uq_a".into(), unique("c"));
    before.checks.insert("ck_a".into(), check("a > 0"));
    before.checks.insert("ck_z".into(), check("abs(a) > 0"));
    before.foreign_keys.insert("fk_a".into(), reference("a"));
    before.foreign_keys.insert("fk_z".into(), reference("a"));
    for (name, column) in [("ix_a", "a"), ("ix_z", "c")] {
        before.indexes.insert(name.into(), index(column));
    }
    let named = |names: [&str; 2]| names.iter().map(|n| ObjectLocalName::new(*n)).collect();
    let layout = StoredLayout {
        keys: vec![
            StoredKey::Unique("uq_z".into()),
            StoredKey::Primary,
            StoredKey::Unique("uq_a".into()),
        ],
        checks: named(["ck_z", "ck_a"]),
        foreign_keys: named(["fk_z", "fk_a"]),
        indexes: named(["ix_z", "ix_a"]),
    };
    (before, layout)
}

/// A database holding `table` as `t` in the order of `layout`.
fn holding(table: &Table, layout: &StoredLayout) -> crate::tests::Fresh {
    let mut db = crate::tests::Fresh::memory();
    let c = db.connection();
    c.execute_batch("PRAGMA foreign_keys = OFF; CREATE TABLE p(id INTEGER PRIMARY KEY)")
        .expect("sets");
    let create = crate::emit::table::body(&tn("t"), table, layout).expect("written");
    c.execute_batch(&create.sql).expect("creates");
    for name in &layout.indexes {
        let index =
            crate::emit::index::create(&tn("t"), name, &table.indexes[name]).expect("written");
        c.execute_batch(&index.sql).expect("indexes");
    }
    db
}

fn read(c: &Connection) -> crate::rebuild::RebuildBaseline {
    crate::rebuild::baseline(c, "t", "t")
        .expect("reads")
        .expect("there")
}

/// What the plan carries, the precheck finds in the database, and the
/// statements leave there again.
#[test]
fn the_statements_write_the_stored_order_back_with_what_is_added_last() {
    let (before, layout) = ordered();
    let mut after = before.clone();
    after.columns[&ColumnName::from("c")] = col("integer");
    after.checks.insert("ck_0".into(), check("a < 100"));
    let changes = [
        rebuild_of("t", &before, &after, layout.clone(), false),
        retype("c", "text", "integer"),
        add_check("t", "ck_0", "a < 100"),
    ];
    let out = emitted(&changes).expect("emits");
    let mark = out[0].rebuild.clone().expect("marked");
    assert_eq!(mark.layout, layout);

    let mut db = holding(&before, &layout);
    let c = db.connection();
    assert_eq!(read(c).layout, layout);
    crate::rebuild::precheck(c, &mark).expect("as planned");
    run(c, &out).expect("runs");
    let mut expected = layout.clone();
    expected.checks.push("ck_0".into());
    assert_eq!(read(c).layout, expected);
    // And it does look: an older index made again is the newer one.
    let mut db = holding(&before, &layout);
    let c = db.connection();
    c.execute_batch("DROP INDEX ix_z; CREATE INDEX ix_z ON t (c)")
        .expect("remade");
    let said = crate::rebuild::precheck(c, &mark)
        .expect_err("moved")
        .to_string();
    assert!(said.contains("its indexes"), "{said}");
}

#[test]
fn a_layout_that_does_not_name_the_tables_parts_is_not_written() {
    let (before, layout) = ordered();
    emitted(&[rebuild_of("t", &before, &before, layout.clone(), false)]).expect("emits");
    let mut short = layout.clone();
    short.checks.pop();
    let mut extra = layout.clone();
    extra.indexes.push("ix_n".into());
    let mut keyless = layout.clone();
    keyless.keys.remove(1);
    for (layout, what) in [(short, "checks"), (extra, "indexes"), (keyless, "keys")] {
        let words = refused(&[rebuild_of("t", &before, &before, layout, false)]);
        assert!(
            words.contains("the rebuild of `main.t`") && words.contains(what),
            "{words}"
        );
    }
}

/// `ANALYZE` is the last statement, names its table by schema, and brings back
/// what `DROP TABLE` took.
#[test]
fn a_table_that_had_statistics_is_analyzed_last_and_one_that_had_none_is_not() {
    let mut before = table(&[("a", col("integer"))]);
    before.indexes.insert("t_a".into(), index("a"));
    let with = [rebuild_of(
        "t",
        &before,
        &before,
        StoredLayout::by_name(&before),
        true,
    )];
    let without = [rebuild(&before, &before)];
    let out = emitted(&with).expect("emits");
    assert_eq!(out.last().expect("some").sql, "ANALYZE main.\"t\";");
    assert!(out[0].rebuild.as_ref().expect("marked").statistics);
    let plain = emitted(&without).expect("emits");
    assert!(plain.iter().all(|s| !s.sql.contains("ANALYZE")));
    assert_eq!(
        counted(&with, PlanMode::Transactional).expect("counted"),
        counted(&without, PlanMode::Transactional).expect("counted") + 1
    );

    for (statements, rows_after) in [(&out, 1), (&plain, 0)] {
        let mut db = holding(&before, &StoredLayout::by_name(&before));
        let c = db.connection();
        c.execute_batch("INSERT INTO t VALUES (1), (2); ANALYZE")
            .expect("analyzed");
        run(c, statements).expect("runs");
        let found = rows(c, "SELECT stat FROM sqlite_stat1 WHERE tbl = 't'", &[]);
        assert_eq!(found.len(), rows_after);
    }
}

/// The question about the order between tables is the first rebuild's, with
/// what all of them, the drops and the creations do.
#[test]
fn the_first_rebuild_of_a_plan_carries_the_sequence_and_a_later_one_none() {
    let mut before = table(&[("a", col("integer"))]);
    before.foreign_keys.insert("fk".into(), reference("a"));
    let mut after = before.clone();
    after.foreign_keys.clear();
    let drop_key = PlannedChange::new(Change::Constraint(ConstraintChange::DropForeignKey {
        table: tn("t"),
        name: "fk".into(),
    }));
    let layout = StoredLayout::by_name(&before);
    let gone = PlannedChange::new(Change::Table(TableChange::DropTable {
        uid: uid(UidKind::Table, "d"),
        name: tn("d"),
        detach_from: None,
    }));
    // A new table as the differ plans one: its keys apart from it.
    let made = PlannedChange::new(Change::Table(TableChange::CreateTable {
        uid: uid(UidKind::Table, "n"),
        name: tn("n"),
        table: Box::new(table(&[("a", col("integer"))])),
        beside_default: None,
        moves_at_most: None,
    }));
    let added = |to: &str| {
        PlannedChange::new(Change::Constraint(ConstraintChange::AddForeignKey {
            table: tn(to),
            name: "later".into(),
            constraint: Box::new(reference("a")),
        }))
    };
    let changes = [
        rebuild_of("t", &before, &after, layout.clone(), false),
        drop_key,
        rebuild_of("u", &before, &before, layout, false),
        gone,
        made,
        added("n"),
    ];
    let d = Sqlite::default();
    let mark = |position: usize| {
        let out = d
            .emitted_at(&changes, position, PlanMode::Transactional)
            .expect("emits");
        out[0].rebuild.clone().expect("marked").sequence
    };
    let RebuildSequence {
        rebuilds,
        creates,
        drops,
        trigger_drops,
        trigger_tables,
    } = mark(0).expect("the first");
    assert_eq!(drops, [tn("d")]);
    assert!(trigger_drops.is_empty() && trigger_tables.is_empty());
    let [new] = &creates[..] else {
        panic!("one created table: {creates:?}");
    };
    assert_eq!(new.table, tn("n"));
    assert_eq!(new.foreign_keys, [("later".into(), reference("a"))]);
    let tables: Vec<_> = rebuilds.iter().map(|r| r.table.clone()).collect();
    assert_eq!(tables, [tn("t"), tn("u")]);
    // The keys each declares: `t` gives its key up, `u` keeps it.
    assert!(rebuilds[0].foreign_keys.is_empty());
    assert_eq!(rebuilds[1].foreign_keys.len(), 1);
    assert_eq!(mark(2), None);
}

/// What the order question needs to know of triggers, and of a table dropped
/// for another to take its name (#3312, DEC-536.1).
#[test]
fn the_sequence_names_the_triggers_a_plan_drops_and_the_tables_of_those_it_makes() {
    let trigger = |on: &str, name: &str| pbps_model::ModuleId::Trigger {
        on: pbps_model::ObjectName::new("main", on),
        name: name.into(),
    };
    let view = || pbps_model::ModuleId::Named(pbps_model::ObjectName::new("main", "v"));
    let module = |kind, definition: &str| {
        Box::new(pbps_model::Module {
            kind,
            description: None,
            options: Default::default(),
            definition: definition.into(),
        })
    };
    let body = |on: &str| {
        let sql = format!("AFTER DELETE ON {on} BEGIN SELECT 1; END");
        module(pbps_model::ModuleKind::Trigger, &sql)
    };
    let planned = |change| PlannedChange::new(Change::Module(change));
    let before = table(&[("a", col("integer"))]);
    let drop = |name: &str| {
        PlannedChange::new(Change::Table(TableChange::DropTable {
            uid: uid(UidKind::Table, name),
            name: tn(name),
            detach_from: None,
        }))
    };
    let changes = [
        planned(pbps_model::ModuleChange::DropModule {
            id: trigger("t", "gone"),
            kind: pbps_model::ModuleKind::Trigger,
        }),
        planned(pbps_model::ModuleChange::DropModule {
            id: view(),
            kind: pbps_model::ModuleKind::View,
        }),
        drop("Taken"),
        drop("d"),
        PlannedChange::new(Change::Table(TableChange::RenameTable {
            uid: uid(UidKind::Table, "old"),
            from: tn("old"),
            to: tn("taken"),
            defaults: Default::default(),
        })),
        rebuild(&before, &before),
        planned(pbps_model::ModuleChange::CreateModule {
            id: trigger("made", "m"),
            module: body("made"),
        }),
        planned(pbps_model::ModuleChange::AlterModule {
            id: trigger("altered", "a"),
            module: body("altered"),
            edit: pbps_model::ModuleEdit::Replace,
            restate: Default::default(),
        }),
        planned(pbps_model::ModuleChange::CreateModule {
            id: view(),
            module: module(pbps_model::ModuleKind::View, "SELECT 1"),
        }),
    ];
    let out = Sqlite::default()
        .emitted_at(&changes, 5, PlanMode::Transactional)
        .expect("emits");
    let sequence = out[0].rebuild.clone().expect("marked").sequence;
    let sequence = sequence.expect("the first");
    assert_eq!(sequence.trigger_drops, ["gone"]);
    assert_eq!(sequence.trigger_tables, [tn("made"), tn("altered")]);
    // `taken` names the renamed table when the first rebuild runs.
    assert_eq!(sequence.drops, [tn("d")]);
}

/// What a retype on SQLite is told it costs. The class comes from the shared
/// `change_risks`, so this pins that SQLite's own `type_change_risk` reaches
/// it, and that the rebuild head carries the rewrite risk the retype does
/// not (the retype is a part, which writes nothing of its own).
#[test]
fn a_retype_is_classed_by_what_the_affinity_does_to_stored_values() {
    use pbps_model::RiskClass;
    let d = Sqlite::default();
    let risks = |from: &str, to: &str| d.change_risks(&retype("c", from, to).change);
    // A number becomes text, `'007'` becomes 7: values change in silence.
    assert!(risks("text", "integer").contains(&RiskClass::Narrowing));
    assert!(risks("integer", "text").contains(&RiskClass::Narrowing));
    // Where the affinity stores alike nothing is converted, and the length is
    // not enforced: the retype is a rebuild and no narrowing.
    for (from, to) in [
        ("varchar(10)", "varchar(20)"),
        ("varchar(20)", "varchar(10)"),
        ("int", "bigint"),
        ("varchar(10)", "text"),
    ] {
        assert!(
            !risks(from, to).contains(&RiskClass::Narrowing),
            "{from} to {to}"
        );
    }
    let table = table(&[("c", col("text"))]);
    let head = rebuild(&table, &table);
    assert_eq!(
        d.change_risks(&head.change),
        [RiskClass::TableRebuild].into()
    );
}

/// The differ compares types after the dialect's normal form, so a retype
/// between two spellings of one type is no difference and no rebuild, and a
/// retype between two lengths of one affinity is a difference (no in-place
/// form) that costs no narrowing.
#[test]
fn spellings_of_one_type_are_no_retype_and_lengths_are_one() {
    let d = Sqlite::default();
    let n = |text: &str| d.normalize_type(&ty(text)).expect("normalizes");
    assert_eq!(n("character varying(10)"), n("varchar(10)"));
    assert_eq!(n("double precision"), n("double"));
    assert_eq!(n("INT"), n("int"));
    assert_ne!(n("int"), n("integer"), "two names, one affinity");
    assert_ne!(n("varchar(10)"), n("varchar(20)"));
    assert!(d.normalize_type(&ty("serial")).is_err());
}

fn named(change: Change) -> PlannedChange {
    PlannedChange::new(change)
}

fn constraint_change(change: ConstraintChange) -> PlannedChange {
    named(Change::Constraint(change))
}

fn default_of(text: &str) -> Column {
    let mut column = col("integer");
    column.value_source = ValueSource::Default(text.into());
    column
}

/// The changes SQLite has no statement for, each with the fact that makes it
/// so (the probes of the third rebuild pull request).
fn needing() -> Vec<(&'static str, PlannedChange)> {
    let synthetic: ObjectLocalName = "__pbps_unnamed_check_0123456789abcdef".into();
    vec![
        ("a retype", retype("a", "integer", "text")),
        (
            "a default set",
            named(Change::Column(ColumnChange::AlterColumnDefault {
                uid: uid(UidKind::Column, "a"),
                column: tn("t").column("a"),
                from: None,
                to: Some("1".into()),
            })),
        ),
        ("a column named rowid", add_column("rowid", col("text"))),
        ("a column named OID", add_column("OID", col("text"))),
        (
            "a default that is an expression",
            add_column("n", default_of("(1 + 1)")),
        ),
        (
            "CURRENT_TIMESTAMP as the default",
            add_column("n", default_of("CURRENT_TIMESTAMP")),
        ),
        (
            "a NOT NULL column with no default",
            add_column("n", required("integer")),
        ),
        (
            "a NOT NULL column whose default is NULL",
            add_column("n", {
                let mut column = required("integer");
                column.value_source = ValueSource::Default("NULL".into());
                column
            }),
        ),
        ("a column dropped that is named rowid", drop_column("rowid")),
        ("a column dropped that is named OID", drop_column("OID")),
        ("a key set", set_key(None, Some(key("a")))),
        ("a key dropped", set_key(Some(key("a")), None)),
        (
            "a unique added",
            constraint_change(ConstraintChange::AddUnique {
                table: tn("t"),
                name: "u".into(),
                constraint: unique("a"),
                clustered: false,
            }),
        ),
        (
            "a unique dropped",
            constraint_change(ConstraintChange::DropUnique {
                table: tn("t"),
                name: "u".into(),
            }),
        ),
        (
            "a foreign key added",
            constraint_change(ConstraintChange::AddForeignKey {
                table: tn("t"),
                name: "f".into(),
                constraint: Box::new(reference("a")),
            }),
        ),
        (
            "a check the reader named",
            constraint_change(ConstraintChange::DropCheck {
                table: tn("t"),
                name: synthetic.clone(),
            }),
        ),
        (
            "a foreign key the reader named",
            constraint_change(ConstraintChange::DropForeignKey {
                table: tn("t"),
                name: synthetic,
            }),
        ),
    ]
}

/// What SQLite does in place: no rebuild is asked for any of it, and each
/// is written as the statement it has.
fn in_place() -> Vec<(&'static str, PlannedChange)> {
    vec![
        ("a column added", add_column("n", col("integer"))),
        (
            "a NOT NULL column with a constant default",
            add_column("n", {
                let mut column = required("integer");
                column.value_source = ValueSource::Default("5".into());
                column
            }),
        ),
        (
            "a column added with a text default",
            add_column("n", default_of("'x'")),
        ),
        ("a column dropped", drop_column("a")),
        (
            "a nullability change",
            named(super::constraints::nullability(false)),
        ),
        ("a check added", add_check("t", "k", "a > 0")),
        (
            "a named check dropped",
            named(super::constraints::drop_check("t", "k")),
        ),
        (
            "a named foreign key dropped",
            named(super::constraints::drop_fk("t", "f")),
        ),
        (
            "a name that only looks like the reader's",
            named(super::constraints::drop_check("t", "_pbps_unnamed_x")),
        ),
        (
            "an index added",
            named(Change::Index(IndexChange::AddIndex {
                table: tn("t"),
                name: "i".into(),
                index: Box::new(index("a")),
                clustered: false,
                rehearsal: None,
            })),
        ),
        (
            "an index dropped",
            named(Change::Index(IndexChange::DropIndex {
                table: tn("t"),
                name: "i".into(),
            })),
        ),
    ]
}

/// One predicate: the dialect's answer, the emitter's refusal and the part of
/// a rebuild agree on every change, so that a change the differ would fold
/// into a rebuild is exactly one the emitter refuses to write alone.
#[test]
fn a_change_needs_a_rebuild_when_no_statement_does_it_and_a_rebuild_performs_it() {
    let d = Sqlite::default();
    let before = table(&[("a", col("integer"))]);
    for (what, change) in needing() {
        assert!(d.needs_table_rebuild(&change.change), "{what}");
        // A rebuild performs it: it is a part of the rebuild before it.
        let plan = [rebuild(&before, &before), change.clone()];
        assert_eq!(
            table_rebuild::head_of(&plan, 1),
            Some(0),
            "{what} is not one a rebuild performs"
        );
        // Alone, the emitter refuses it by name, and says what it asks of the rebuild.
        let said = refused(&[change]);
        // A name of the rowid is refused by the engine and by no rebuild
        // (DEC-3544.10), and says so.
        assert!(
            said.contains("the table rebuild") || said.contains("no rebuild is planned for it"),
            "{what}: {said}"
        );
        assert!(!said.contains("not built yet"), "{what}: {said}");
    }
}

/// The refusal prints the declared default escaped, so that a line break or a
/// control character of a declaration cannot shape the message.
#[test]
fn the_default_of_a_refused_added_column_is_printed_on_one_line() {
    let column = Column {
        value_source: ValueSource::Default("(1 +\n\u{1b}[2J 2)".into()),
        ..col("integer")
    };
    let why = crate::emit::need::reason(&add_column("b", column).change).expect("named");
    assert!(why.contains(r"(1 +\n\u{1b}[2J 2)"), "{why}");
    assert!(!why.contains(['\n', '\u{1b}']), "{why:?}");
}

#[test]
fn a_change_with_a_statement_of_its_own_needs_no_rebuild() {
    let d = Sqlite::default();
    for (what, change) in in_place() {
        assert!(!d.needs_table_rebuild(&change.change), "{what}");
        // Written as its own statement, not refused for a rebuild.
        if let Err(error) = emitted(&[change]) {
            assert!(
                !error.to_string().contains("the table rebuild"),
                "{what}: {error}"
            );
        }
    }
    // Nor does a change of any other family, or the rebuild itself.
    let before = table(&[("a", col("integer"))]);
    assert!(!d.needs_table_rebuild(&rebuild(&before, &before).change));
}

/// The plan's cap is what the run is asked to hold the table to, not a number
/// of the emitter's.
#[test]
fn the_cap_of_the_plan_is_the_cap_the_statement_asks() {
    let before = table(&[("a", col("integer"))]);
    let mut head = rebuild(&before, &before);
    let Change::Table(TableChange::RebuildTable { max_rows, .. }) = &mut head.change else {
        panic!("a rebuild");
    };
    assert_eq!(*max_rows, pbps_model::DEFAULT_REBUILD_MAX_ROWS);
    *max_rows = 7;
    let out = emitted(&[head]).expect("emits");
    assert_eq!(out[0].rebuild.as_ref().map(|check| check.max_rows), Some(7));
}

/// The listing of a plan asks the dialect which changes a rebuild performs: a
/// part answers with its head, and nothing else answers, the head included.
#[test]
fn the_dialect_names_the_head_of_each_part_and_of_nothing_else() {
    use pbps_dialect::Dialect as _;
    let d = Sqlite::default();
    let before = table(&[("a", col("integer"))]);
    let plan = [
        rebuild(&before, &before),
        retype("a", "integer", "text"),
        add_check("t", "k", "a > 0"),
        add_check("u", "k", "a > 0"),
    ];
    assert_eq!(
        d.rebuild_heads(&plan),
        [None, Some(0), Some(0), None],
        "a head is no part, and another table's change none"
    );
    assert_eq!(
        d.rebuild_heads(&plan[1..]),
        [None; 3],
        "no head before them"
    );
}

/// The bundled library refuses to drop a column that holds a rowid's name
/// (`CREATE` takes it, so the file can declare one), and takes the drop of any
/// other: the measurement the predicate's rule stands on.
#[test]
fn the_library_refuses_to_drop_a_column_named_like_the_rowid_and_takes_another() {
    for name in ["rowid", "_rowid_", "oid", "ROWID"] {
        let mut db = crate::tests::Fresh::memory();
        let c = db.connection();
        c.execute_batch(&format!("CREATE TABLE t({name} TEXT, a INTEGER)"))
            .expect("the file may declare the column");
        let error = c
            .execute_batch(&format!("ALTER TABLE t DROP COLUMN {name}"))
            .expect_err("refused")
            .to_string();
        assert!(error.contains("cannot drop rowid alias"), "{name}: {error}");
        // The same drop of an ordinary column is taken.
        c.execute_batch("ALTER TABLE t DROP COLUMN a")
            .expect("taken");
    }
}

/// The emitter alone refuses the drop of a rowid-named column, naming it; the
/// drop-blocker check does not (it asks its dependency questions about the
/// column first, see `inventory::tests`), so the plan is told by the emitter
/// when its statements are written. An ordinary drop is written.
#[test]
fn a_drop_of_a_rowid_named_column_is_refused_by_the_emitter_naming_it() {
    let said = refused(&[drop_column("rowid")]);
    assert!(
        said.contains("SQLite refuses to drop a column named rowid"),
        "{said}"
    );
    assert!(said.contains("no rebuild is planned for it"), "{said}");
    assert!(!said.contains("not built yet"), "{said}");
    assert!(said.contains("main.t.rowid"), "{said}");
    assert!(emitted(&[drop_column("a")]).is_ok());
}

/// Every refusal says which change it is about, so that a plan of many tables
/// tells the person which one to address: the column, the table or the
/// constraint, and never another table's.
#[test]
fn a_refusal_names_the_object_it_is_about_and_no_other_tables() {
    let on = |table: &str| -> Vec<(Change, Vec<String>)> {
        let t = tn(table);
        let synthetic: ObjectLocalName = "__pbps_unnamed_check_0123456789abcdef".into();
        let shown = |c: &str| vec![format!("main.{table}.{c}")];
        vec![
            (
                Change::Column(ColumnChange::AlterColumnType {
                    uid: uid(UidKind::Column, "c"),
                    column: t.column("c"),
                    from: ty("integer"),
                    to: ty("text"),
                    from_nullable: true,
                    to_nullable: true,
                    from_collation: None,
                    to_collation: None,
                    through_external_partitions: false,
                    using: None,
                }),
                shown("c"),
            ),
            (
                Change::Column(ColumnChange::AlterColumnDefault {
                    uid: uid(UidKind::Column, "c"),
                    column: t.column("c"),
                    from: None,
                    to: Some("1".into()),
                }),
                shown("c"),
            ),
            (
                Change::Column(ColumnChange::AddColumn {
                    uid: uid(UidKind::Column, "n"),
                    table: t.clone(),
                    name: "n".into(),
                    column: Box::new(required("integer")),
                }),
                shown("n"),
            ),
            (
                Change::Column(ColumnChange::DropColumn {
                    uid: uid(UidKind::Column, "rowid"),
                    column: t.column("rowid"),
                }),
                shown("rowid"),
            ),
            (
                Change::Constraint(ConstraintChange::SetPrimaryKey {
                    table: t.clone(),
                    from: None,
                    to: Some(key("a")),
                    nonclustered: false,
                }),
                vec![format!("main.{table}")],
            ),
            (
                Change::Constraint(ConstraintChange::AddUnique {
                    table: t.clone(),
                    name: "uq".into(),
                    constraint: unique("a"),
                    clustered: false,
                }),
                vec![format!("main.{table}"), "`uq`".into()],
            ),
            (
                Change::Constraint(ConstraintChange::DropUnique {
                    table: t.clone(),
                    name: "uq".into(),
                }),
                vec![format!("main.{table}"), "`uq`".into()],
            ),
            (
                Change::Constraint(ConstraintChange::AddForeignKey {
                    table: t.clone(),
                    name: "fk".into(),
                    constraint: Box::new(reference("a")),
                }),
                vec![format!("main.{table}"), "`fk`".into()],
            ),
            (
                Change::Constraint(ConstraintChange::DropCheck {
                    table: t.clone(),
                    name: synthetic.clone(),
                }),
                vec![format!("main.{table}"), synthetic.raw().to_string()],
            ),
            (
                Change::Constraint(ConstraintChange::DropForeignKey {
                    table: t,
                    name: synthetic.clone(),
                }),
                vec![format!("main.{table}"), synthetic.raw().to_string()],
            ),
        ]
    };
    for ((first, names), (second, _)) in on("t").into_iter().zip(on("u")) {
        let (said, other) = (
            crate::emit::need::reason(&first).expect("named"),
            crate::emit::need::reason(&second).expect("named"),
        );
        for name in &names {
            assert!(said.contains(name.as_str()), "`{name}` not in: {said}");
        }
        // A refusal for `main.t` never says `main.u`, and the other way round.
        assert!(!said.contains("main.u"), "{said}");
        assert!(
            other.contains("main.u") && !other.contains("main.t"),
            "{other}"
        );
        // The emitter alone says the same about it, so a refusal read from
        // either caller names the change.
        let planned = [PlannedChange::new(first)];
        assert!(refused(&planned).contains(&said), "{said}");
    }
}

/// The drop check asks the set of created tables once, the emitter scans the
/// plan for one key: both are one rule, a foreign key of a table the plan
/// creates, and never another change or another table's key.
#[test]
fn the_tables_created_are_collected_once_and_answer_as_the_scan_does() {
    let added = |table: &str| {
        constraint_change(ConstraintChange::AddForeignKey {
            table: tn(table),
            name: "f".into(),
            constraint: Box::new(reference("a")),
        })
    };
    let create = |table: &str| {
        named(Change::Table(TableChange::CreateTable {
            uid: uid(UidKind::Table, table),
            name: tn(table),
            table: Box::default(),
            beside_default: None,
            moves_at_most: None,
        }))
    };
    let plan = [
        create("new"),
        added("new"),
        added("old"),
        retype("a", "integer", "text"),
        set_key(None, Some(key("a"))),
    ];
    let created = crate::emit::need::Created::of(&plan);
    let answers: Vec<_> = plan
        .iter()
        .map(|planned| created.hold_the_key(&planned.change))
        .collect();
    assert_eq!(answers, [false, true, false, false, false]);
    for planned in &plan {
        assert_eq!(
            created.hold_the_key(&planned.change),
            crate::emit::need::written_inside_create(&plan, &planned.change)
        );
    }
}

/// The plan's statement of which column is the rowid is what gates the risk of
/// moving it, so a head whose statement its two tables do not make is refused.
#[test]
fn a_rebuild_that_misstates_the_rowid_is_not_written() {
    let before = table(&[("a", col("integer"))]);
    let mut after = before.clone();
    after.primary_key = Some(PrimaryKey {
        name: None,
        columns: vec!["a".into()],
        storage_parameters: Default::default(),
        filegroup: None,
    });
    let set = PlannedChange::new(Change::Constraint(ConstraintChange::SetPrimaryKey {
        table: tn("t"),
        from: None,
        to: after.primary_key.clone(),
        nonclustered: false,
    }));
    let mut plan = vec![rebuild(&before, &after), set];
    emitted(&plan).expect("as the tables make it");
    let Change::Table(TableChange::RebuildTable { rowid, .. }) = &mut plan[0].change else {
        panic!("a rebuild");
    };
    *rowid = Default::default();
    let said = refused(&plan);
    assert!(
        said.contains("does not say which column is the rowid"),
        "{said}"
    );
}

/// A column dropped and added under one name is the two plans' statements in
/// one: the drop, the add, then the rebuild, which copies the new column once,
/// from the table that stands. Three shapes have no such order and are refused
/// by name (DEC-3544.3).
#[test]
fn a_replaced_column_is_dropped_then_added_ahead_of_the_rebuild_and_copied_once() {
    let before = table(&[("a", col("text")), ("b", col("text")), ("c", col("text"))]);
    for (old, new) in [("c", "c"), ("c", "C")] {
        let after = table(&[
            ("a", col("integer")),
            ("b", col("text")),
            (new, col("integer")),
        ]);
        let out = emitted(&[
            rebuild(&before, &after),
            retype("a", "text", "integer"),
            drop_column(old),
            add_column(new, col("integer")),
        ])
        .expect("emits");
        let sql = sql_text(&out);
        assert!(sql[0].contains("DROP COLUMN \"c\""), "{sql:?}");
        assert!(sql[1].contains("ADD COLUMN"), "{sql:?}");
        let copy = out
            .iter()
            .find(|s| s.sql.starts_with("INSERT"))
            .expect("copies");
        let list =
            format!("(rowid, \"a\", \"b\", \"{new}\") SELECT rowid, \"a\", \"b\", \"{new}\" FROM");
        assert!(copy.sql.contains(&list), "{}", copy.sql);
        let create = out
            .iter()
            .find(|s| s.sql.starts_with("CREATE TABLE"))
            .expect("creates");
        assert_eq!(
            create.sql.matches(&format!("\"{new}\" integer")).count(),
            1,
            "{}",
            create.sql
        );
    }
    // Negative: every column replaced under its own name has no column to wait
    // for the adds.
    let only = table(&[("a", col("text"))]);
    let after = table(&[("a", col("integer"))]);
    let said = emitted(&[
        rebuild(&only, &after),
        drop_column("a"),
        add_column("a", col("integer")),
    ])
    .expect_err("last")
    .to_string();
    assert!(
        said.contains("drops every column the table has")
            && said.contains("under the name of the one dropped last"),
        "{said}"
    );
    // Negative: an add only the rebuild could write would leave the name twice.
    let stamped = default_of("CURRENT_TIMESTAMP");
    let after = table(&[
        ("a", col("integer")),
        ("b", col("text")),
        ("c", stamped.clone()),
    ]);
    let said = emitted(&[
        rebuild(&before, &after),
        retype("a", "text", "integer"),
        drop_column("c"),
        add_column("c", stamped),
    ])
    .expect_err("not in place")
    .to_string();
    assert!(
        said.contains("dropped and added in one plan") && said.contains("name twice"),
        "{said}"
    );
}

/// A plan edited by hand can hold one column dropped and added several times
/// (the replay fits, since each drop follows an add), or a column added and
/// dropped that the table never held. The differ plans neither; written, the
/// first would drop the name three times and the second would count more drops
/// than the table has columns. Refused by name before anything is written
/// (DEC-3544.3). Negatives: a column replaced once, and two columns each
/// replaced once, are written.
#[test]
fn a_name_dropped_or_added_twice_among_the_parts_is_refused_by_name() {
    for width in [2usize, 3, 4] {
        let names = ["a", "b", "c", "d"];
        let cols = |ty: &str| {
            table(
                &names[..width]
                    .iter()
                    .map(|n| (*n, col(ty)))
                    .collect::<Vec<_>>(),
            )
        };
        let before = cols("text");
        let mut kept: Vec<(&str, Column)> =
            names[..width].iter().map(|n| (*n, col("text"))).collect();
        kept[0].1 = col("integer");
        let after = table(&kept);
        let mut list = vec![rebuild(&before, &after), retype("a", "text", "integer")];
        for _ in 0..3 {
            list.push(drop_column("b"));
            list.push(add_column("b", col("text")));
        }
        let said = emitted(&list).expect_err("three pairs").to_string();
        assert!(
            said.contains("the column `b` is dropped more than once")
                && said.contains("(DEC-3544.3)"),
            "{said}"
        );
    }
    // A column the table does not hold, added and dropped again.
    let before = table(&[("a", col("text"))]);
    let after = table(&[("a", col("integer"))]);
    let said = emitted(&[
        rebuild(&before, &after),
        retype("a", "text", "integer"),
        add_column("x", col("text")),
        add_column("y", col("text")),
        drop_column("x"),
        drop_column("y"),
    ])
    .expect_err("added then dropped")
    .to_string();
    assert!(
        said.contains("the column `x` is dropped, and the table does not hold it"),
        "{said}"
    );
    // Negative: one column replaced once, and two columns each replaced once.
    let before = table(&[("a", col("text")), ("b", col("text")), ("c", col("text"))]);
    let after = table(&[
        ("a", col("integer")),
        ("b", col("text")),
        ("c", col("text")),
    ]);
    for replaced in [&["b"][..], &["b", "c"][..]] {
        let mut list = vec![rebuild(&before, &after), retype("a", "text", "integer")];
        for name in replaced {
            list.push(drop_column(name));
            list.push(add_column(name, col("text")));
        }
        let out = emitted(&list).expect("emits");
        assert_eq!(
            sql_text(&out)
                .iter()
                .filter(|s| s.contains("DROP COLUMN"))
                .count(),
            replaced.len()
        );
    }
}

/// Where every column goes, the one that stays until another stands is the last that the
/// plan does not add again under its name; the replaced ones go first and are
/// added at once (DEC-3544.3).
#[test]
fn the_column_that_waits_for_the_adds_is_one_that_is_not_replaced() {
    let before = table(&[("a", col("text")), ("b", col("text"))]);
    let after = table(&[("b", col("integer")), ("d", col("text"))]);
    let out = emitted(&[
        rebuild(&before, &after),
        drop_column("a"),
        drop_column("b"),
        add_column("b", col("integer")),
        add_column("d", col("text")),
    ])
    .expect("emits");
    let order: Vec<&str> = out
        .iter()
        .map(|s| s.sql.as_str())
        .filter(|sql| sql.contains("ADD COLUMN") || sql.contains("DROP COLUMN"))
        .collect();
    assert_eq!(
        order,
        [
            "ALTER TABLE main.\"t\" DROP COLUMN \"b\";",
            "ALTER TABLE main.\"t\" ADD COLUMN \"b\" integer;",
            "ALTER TABLE main.\"t\" DROP COLUMN \"a\";",
            "ALTER TABLE main.\"t\" ADD COLUMN \"d\" text;"
        ]
    );
    // The same name in another case is the same column.
    let after = table(&[("B", col("integer")), ("d", col("text"))]);
    let out = emitted(&[
        rebuild(&before, &after),
        drop_column("a"),
        drop_column("b"),
        add_column("B", col("integer")),
        add_column("d", col("text")),
    ])
    .expect("emits");
    let engine: Vec<&str> = out
        .iter()
        .map(|s| s.sql.as_str())
        .filter(|sql| sql.contains("ADD COLUMN") || sql.contains("DROP COLUMN"))
        .collect();
    assert!(engine[0].contains("DROP COLUMN \"b\""), "{engine:?}");
    assert!(engine[2].contains("DROP COLUMN \"a\""), "{engine:?}");
}

/// What SQLite lets an order of drops and adds do, in three rules: it will not
/// drop a table's last column, will not add a name that stands, and the table
/// is as wide as the order makes it. Returns the widest the table gets, or none
/// where the order breaks a rule. The test checks it against the engine.
fn simulated_peak(standing: &[&ColumnName], order: &[table_rebuild::Step]) -> Option<usize> {
    let mut names: Vec<String> = standing
        .iter()
        .map(|c| c.raw().to_ascii_lowercase())
        .collect();
    let mut most = names.len();
    for step in order {
        match step {
            table_rebuild::Step::Drop(c) => {
                let at = names
                    .iter()
                    .position(|n| *n == c.raw().to_ascii_lowercase())?;
                if names.len() == 1 {
                    return None;
                }
                names.remove(at);
            }
            table_rebuild::Step::Add(c) => {
                if names.contains(&c.raw().to_ascii_lowercase()) {
                    return None;
                }
                names.push(c.raw().to_ascii_lowercase());
            }
        }
        most = most.max(names.len());
    }
    Some(most)
}

/// Every permutation of `items`.
fn permutations<T: Clone>(items: &[T]) -> Vec<Vec<T>> {
    if items.len() <= 1 {
        return vec![items.to_vec()];
    }
    let mut all = Vec::new();
    for at in 0..items.len() {
        let mut rest = items.to_vec();
        let first = rest.remove(at);
        for mut tail in permutations(&rest) {
            tail.insert(0, first.clone());
            all.push(tail);
        }
    }
    all
}

/// The order of the drops and adds ahead of a rebuild is right for every plan of
/// a table of one to three columns, on the engine: where the function gives an
/// order it runs on a table with rows and leaves the declared columns; where it
/// gives none, no permutation of the same statements runs at all. A refusal is
/// then a proof that no order exists, and an order a proof that it runs, whatever
/// shape of plan comes next (DEC-3544.3). The sequence is what runs ahead of the
/// rebuild, so the rebuild's own trigger (a retype of a column that stays, or a
/// unique over an added one) does not change it and is not part of this test.
#[test]
fn the_order_of_drops_and_adds_runs_where_it_is_given_and_no_order_runs_where_it_is_not() {
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Old {
        Kept,
        Dropped,
        Replaced,
        // Held by a unique the rebuild takes away: stands while the adds run.
        Late,
    }
    let (mut ran, mut refused, mut permutations_tried, mut checked) = (0, 0, 0, 0);
    for width in 1..=3usize {
        let mut states = vec![Vec::new()];
        for _ in 0..width {
            states = states
                .into_iter()
                .flat_map(|so_far: Vec<Old>| {
                    [Old::Kept, Old::Dropped, Old::Replaced, Old::Late].map(|state| {
                        let mut more = so_far.clone();
                        more.push(state);
                        more
                    })
                })
                .collect();
        }
        for state in states {
            for fresh_adds in 0..=2usize {
                let old: Vec<ColumnName> = (0..width).map(|i| format!("c{i}").into()).collect();
                let fresh: Vec<ColumnName> =
                    (0..fresh_adds).map(|i| format!("f{i}").into()).collect();
                let pick = |wanted: &[Old]| -> Vec<&ColumnName> {
                    old.iter()
                        .zip(&state)
                        .filter(|(_, s)| wanted.contains(s))
                        .map(|(c, _)| c)
                        .collect()
                };
                let early = pick(&[Old::Dropped, Old::Replaced]);
                let adds: Vec<&ColumnName> = old
                    .iter()
                    .zip(&state)
                    .filter(|(_, s)| **s == Old::Replaced)
                    .map(|(c, _)| c)
                    .chain(fresh.iter())
                    .collect();
                let standing: Vec<&ColumnName> = old.iter().collect();
                let table = |c: &Connection| {
                    let columns: Vec<String> = old
                        .iter()
                        .zip(&state)
                        .map(|(c, s)| {
                            let held = if *s == Old::Late { " UNIQUE" } else { "" };
                            ["\"", c.raw(), "\" text", held].concat()
                        })
                        .collect();
                    c.execute_batch(&format!(
                        "CREATE TABLE t({}); INSERT INTO t VALUES ({})",
                        columns.join(", "),
                        vec!["'x'"; width].join(", ")
                    ))
                    .unwrap();
                };
                let sql = |step: &table_rebuild::Step| match step {
                    table_rebuild::Step::Drop(c) => {
                        ["ALTER TABLE t DROP COLUMN \"", c.raw(), "\""].concat()
                    }
                    table_rebuild::Step::Add(c) => {
                        ["ALTER TABLE t ADD COLUMN \"", c.raw(), "\" text"].concat()
                    }
                };
                let tag = format!("{state:?} + {fresh_adds} fresh");
                let statements: Vec<table_rebuild::Step> = early
                    .iter()
                    .copied()
                    .map(table_rebuild::Step::Drop)
                    .chain(adds.iter().copied().map(table_rebuild::Step::Add))
                    .collect();
                let orders = permutations(&statements);
                // The simulator is the engine's rules for the one and two column
                // tables: what it calls valid runs, and what it does not fails.
                if width <= 2 {
                    for order in &orders {
                        let mut fresh_db = crate::tests::Fresh::memory();
                        let c = fresh_db.connection();
                        table(c);
                        let runs = order.iter().all(|step| c.execute_batch(&sql(step)).is_ok());
                        assert_eq!(
                            runs,
                            simulated_peak(&standing, order).is_some(),
                            "{tag}: {order:?}"
                        );
                        checked += 1;
                    }
                }
                // The least width any valid order reaches.
                let narrowest = orders
                    .iter()
                    .filter_map(|order| simulated_peak(&standing, order))
                    .min();
                match table_rebuild::order_of_drops_and_adds(&standing, &early, &adds) {
                    Some((steps, most)) => {
                        assert_eq!(Some(most), narrowest, "{tag}: not the narrowest peak");
                        assert_eq!(simulated_peak(&standing, &steps), Some(most), "{tag}");
                        let mut fresh_db = crate::tests::Fresh::memory();
                        let c = fresh_db.connection();
                        table(c);
                        for step in &steps {
                            c.execute_batch(&sql(step))
                                .unwrap_or_else(|e| panic!("{tag}: {} fails: {e:?}", sql(step)));
                        }
                        let mut found: Vec<String> = rows(
                            c,
                            "SELECT name FROM pragma_table_info('t') ORDER BY name",
                            &[],
                        )
                        .into_iter()
                        .map(|r| r[0].clone())
                        .collect();
                        let mut want: Vec<String> = old
                            .iter()
                            .zip(&state)
                            .filter(|(_, s)| **s != Old::Dropped)
                            .map(|(c, _)| c.raw().to_owned())
                            .chain(fresh.iter().map(|c| c.raw().to_owned()))
                            .collect();
                        found.sort();
                        want.sort();
                        assert_eq!(found, want, "{tag}");
                        assert!(most >= width.min(found.len()), "{tag}");
                        ran += 1;
                    }
                    None => {
                        assert_eq!(narrowest, None, "{tag}: an order exists");
                        for order in orders {
                            let mut fresh_db = crate::tests::Fresh::memory();
                            let c = fresh_db.connection();
                            table(c);
                            let all = order.iter().all(|step| c.execute_batch(&sql(step)).is_ok());
                            assert!(!all, "{tag}: refused, but {order:?} runs");
                            permutations_tried += 1;
                        }
                        refused += 1;
                    }
                }
            }
        }
    }
    eprintln!(
        "cases: {ran} ran, {refused} refused, {permutations_tried} permutations tried, {checked} checked against the simulator"
    );
    assert!(ran > 0 && refused > 0);
}

/// A replaced column waits for the rebuild only where a fact holds it: a name a
/// key, a unique constraint or an index lists. What a check or a predicate says
/// is text, read by a scanner that holds more than the engine reads (a function,
/// a type, a collation, a qualifier, a comment that spells the name), so it only
/// chooses the route: the drop is written ahead of the add, and the engine
/// judges it at the rehearsal, as it judges the first of two plans (DEC-3544.3).
/// Each case below is one the engine runs as DROP then ADD (measured).
#[test]
fn a_replaced_column_waits_for_the_rebuild_where_a_fact_holds_it_and_not_where_a_text_may() {
    let predicate = |text: &str| {
        let mut i = index("b");
        i.filter = Some(text.into());
        i
    };
    let on = |t: &mut Table, text: &str| {
        t.checks.insert(
            "ck".into(),
            CheckConstraint {
                expression: text.into(),
            },
        );
    };
    let replaced = |name: &str, setup: &dyn Fn(&mut Table)| {
        let mut before = table(&[("a", col("text")), ("b", col("text")), (name, col("text"))]);
        setup(&mut before);
        let mut after = table(&[
            ("a", col("integer")),
            ("b", col("text")),
            (name, col("integer")),
        ]);
        setup(&mut after);
        emitted(&[
            rebuild(&before, &after),
            retype("a", "text", "integer"),
            drop_column(name),
            add_column(name, col("integer")),
        ])
    };
    // Text that the scanner holds and the engine does not read as the column,
    // and text that truly reads it: both are written drop, add, then the rebuild.
    let texts: [(&str, &str, &str); 8] = [
        ("function name", "length", "length(b) > 0"),
        ("string literal", "c", "b <> 'c'"),
        ("type name", "c", "CAST(b AS c) IS NOT NULL"),
        ("collation name", "c", "b = 'x' COLLATE c"),
        ("json path string", "c", "b->'c' IS NOT NULL"),
        ("comment", "c", "b > 0 /* c */"),
        ("a check that reads it", "c", "c > 0"),
        ("column of that name beside a call", "length", "length > 0"),
    ];
    for (label, name, text) in texts {
        let out = replaced(name, &|t| on(t, text)).unwrap_or_else(|e| panic!("{label}: {e}"));
        let sql = sql_text(&out);
        let at = |what: &str| {
            sql.iter()
                .position(|s| s.contains(what))
                .unwrap_or_else(|| panic!("{label}: no {what} in {sql:?}"))
        };
        assert!(
            at("DROP COLUMN") < at("ADD COLUMN") && at("ADD COLUMN") < at("CREATE TABLE"),
            "{label}: {sql:?}"
        );
    }
    for (label, name, text) in [
        ("an index predicate", "length", predicate("length(b) > 0")),
        ("an index predicate that reads it", "c", predicate("c > 0")),
    ] {
        let out = replaced(name, &|t| {
            t.indexes.insert("i".into(), text.clone());
        })
        .unwrap_or_else(|e| panic!("{label}: {e}"));
        let sql = sql_text(&out);
        assert!(
            sql[0].contains("DROP COLUMN") && sql[1].contains("ADD COLUMN"),
            "{label}: {sql:?}"
        );
    }
    // Negative: a fact that holds the old column has no order (the rebuild takes
    // it away, and the new column cannot be added while the old one stands).
    type Setup<'a> = &'a dyn Fn(&mut Table);
    let facts: [(&str, Setup); 3] = [
        ("a unique constraint", &|t: &mut Table| {
            t.unique.insert(
                "uq".into(),
                UniqueConstraint {
                    columns: vec!["c".into()],
                    storage_parameters: Default::default(),
                    filegroup: None,
                },
            );
        }),
        ("an index column", &|t: &mut Table| {
            t.indexes.insert("i".into(), index("c"));
        }),
        ("an index include", &|t: &mut Table| {
            let mut i = index("b");
            i.include = vec!["c".into()];
            t.indexes.insert("i".into(), i);
        }),
    ];
    for (label, setup) in facts {
        let said = replaced("c", setup).expect_err(label).to_string();
        assert!(
            said.contains("the drop waits for the rebuild"),
            "{label}: {said}"
        );
    }
}

/// The keeper leaves after the first add, so the table is never wider than the
/// plan makes it: `t(a, b)` with `a` replaced, `b` dropped and fresh columns
/// added peaks at the width it ends with, and not one column more (DEC-3544.3).
/// The function's peak is the limit's to judge, and the emitter's own counts
/// refuse the copy (which lists the rowid too) one column sooner.
#[test]
fn the_keeper_leaves_after_the_first_add_so_the_peak_is_the_width_the_plan_ends_with() {
    let (a, b): (ColumnName, ColumnName) = ("a".into(), "b".into());
    let fresh = |n: usize| -> Vec<ColumnName> { (0..n).map(|i| format!("f{i}").into()).collect() };
    let peak = |n: usize| {
        let fresh = fresh(n);
        let standing = [&a, &b];
        let adds: Vec<&ColumnName> = std::iter::once(&a).chain(fresh.iter()).collect();
        table_rebuild::order_of_drops_and_adds(&standing, &[&a, &b], &adds).map(|(_, most)| most)
    };
    // 1,999 fresh columns and `a` end at 2,000; 2,000 end at 2,001.
    assert_eq!(peak(1999), Some(2000));
    assert_eq!(peak(2000), Some(2001));
    assert_eq!(peak(1), Some(2));

    // The emitter, at the copy's limit (the rowid is listed too): 1,998 fresh
    // columns and `a` are 1,999 columns, and the plan is emitted; one more is
    // refused by name with the count.
    let before = table(&[("a", col("text")), ("b", col("text"))]);
    let plan = |n: usize| {
        let mut columns = vec![("a".to_owned(), col("integer"))];
        columns.extend((0..n).map(|i| (format!("f{i}"), col("text"))));
        let after = table(
            &columns
                .iter()
                .map(|(name, c)| (name.as_str(), c.clone()))
                .collect::<Vec<_>>(),
        );
        let mut changes = vec![
            rebuild(&before, &after),
            drop_column("a"),
            drop_column("b"),
            add_column("a", col("integer")),
        ];
        changes.extend((0..n).map(|i| add_column(&format!("f{i}"), col("text"))));
        emitted(&changes)
    };
    plan(1998).expect("emits at the limit");
    let said = plan(1999).expect_err("one more").to_string();
    assert!(said.contains("SQLite allows 2000"), "{said}");
}
