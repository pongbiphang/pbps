//! A question asked after `data:` writes rows: the writes run on its copy, the
//! deleted keys leave its stored read, and what no copy can hold is unchecked
//! (DEC-3442.12, DEC-3442.13).

use super::*;
use pbps_model::operation::Snapshot;
use pbps_model::{Cell, ForeignKey, ReferentialAction, Row, Schema, Table, Value};
use pbps_model::{ModuleChange, PartitionChange, TableChange};

fn text(value: &str) -> Value {
    Value::Text(value.to_owned())
}

fn typed(types: &[(&str, &str)]) -> std::collections::BTreeMap<pbps_model::ColumnName, ColumnType> {
    types.iter().map(|(c, t)| ((*c).into(), ty(t))).collect()
}

fn insert_into(
    table: &TableName,
    key: &str,
    values: &[(&str, Value)],
    defaults: &[(&str, &str)],
    types: &[(&str, &str)],
) -> Change {
    Change::Row(RowChange::InsertRow {
        table: table.clone(),
        key_column: "id".into(),
        identity_key: false,
        key: key.into(),
        row: Row(values
            .iter()
            .map(|(c, v)| ((*c).into(), v.clone()))
            .collect()),
        defaults: defaults
            .iter()
            .map(|(c, d)| ((*c).into(), (*d).to_owned()))
            .collect(),
        types: typed(types),
    })
}

fn insert(values: &[(&str, Value)], types: &[(&str, &str)]) -> Change {
    insert_into(&t(), "7", values, &[], types)
}

/// One row whose `qty` is 3.
fn inserted() -> Change {
    insert(&[("qty", Value::Int(3))], &[("qty", "integer")])
}

fn update_of(table: &TableName, column: &str, after: Cell) -> Change {
    Change::Row(RowChange::UpdateRow {
        table: table.clone(),
        key_column: "id".into(),
        key: "2".into(),
        columns: [(column.into(), (Cell::Value(Value::Null), after))].into(),
        unchanged: Default::default(),
        types: Default::default(),
        after_types: typed(&[(column, "integer")]),
        key_type: Some(ty("integer")),
    })
}

fn update(column: &str) -> Change {
    update_of(&t(), column, Cell::Value(Value::Int(5)))
}

fn delete_of(table: &TableName, key: &str) -> Change {
    Change::Row(RowChange::DeleteRow {
        table: table.clone(),
        key_column: "id".into(),
        key: key.into(),
        row: Default::default(),
        key_type: Some(ty("integer")),
        cause: pbps_model::change::DeleteCause::Undeclared,
        dropped: Default::default(),
        types: Default::default(),
        after_types: Default::default(),
    })
}

/// A stored count's statement, out of the row-security guard that quotes it.
fn unwrapped(sql: &str) -> String {
    sql.replace("''", "'")
}

/// The pour of the new check.
fn copy(report: &Preflight) -> &pbps_dialect::Pour {
    checked(report)
        .pour
        .as_deref()
        .unwrap_or_else(|| panic!("{report:#?}"))
}

fn paged(pour: &pbps_dialect::Pour) -> bool {
    pour.batches.contains("cuts") && !pour.batches.contains("max_preflight_copy_mb")
}

fn whole_and_bounded(pour: &pbps_dialect::Pour) -> bool {
    !pour.batches.contains("cuts") && pour.batches.contains("max_preflight_copy_mb")
}

#[test]
fn a_written_table_is_asked_what_its_check_reads() {
    // Only apply can ask what the check reads, so nothing is counted over the
    // stored rows before it: not even for an update of another column.
    for written in [inserted(), update("qty"), update("note")] {
        let out = report(vec![written, check("qty > 0")]);
        assert_eq!(
            out.at_apply,
            ["rows that violate the new check items_check"],
            "{out:#?}"
        );
        assert!(
            !out.probes.iter().any(|p| p.description.contains(CHECK)),
            "{out:#?}"
        );
    }
    let asked_at = |changes: Vec<Change>| -> Vec<usize> {
        let set = planned(changes);
        let ids = plan_fixture::ids(&set);
        let names = PlanNames::of(&set.changes, &ids).unwrap();
        super::super::asks(&names, &Default::default(), None)
            .into_iter()
            .map(|(step, _)| step)
            .collect()
    };
    assert_eq!(asked_at(vec![inserted(), check("qty > 0")]), [1]);
    // Negative: with no write the stored rows answer and nothing is asked.
    assert!(asked_at(vec![check("qty > 0")]).is_empty());
    stored(&report(vec![check("qty > 0")]));
}

#[test]
fn an_update_of_an_unread_column_leaves_the_stored_rows_to_count() {
    stored(&asked(
        vec![update("note"), check("qty > 0")],
        reading(&["qty"]),
    ));
    // Negative: an update of the column it reads is run on a copy.
    let out = asked(vec![update("qty"), check("qty > 0")], reading(&["qty"]));
    assert_eq!(copy(&out).then.len(), 3, "{out:#?}");
}

#[test]
fn an_insert_or_a_read_update_pours_the_copy_whole() {
    // An insert run once a batch of pages would be counted once a batch.
    for written in [inserted(), update("qty")] {
        let out = asked(vec![written, check("qty > 0")], reading(&["qty"]));
        assert!(whole_and_bounded(copy(&out)), "{}", copy(&out).batches);
    }
    let out = report(vec![inserted(), tighten("qty")]);
    let not_null = counted(&out, "qty").pour.as_ref().expect("poured");
    assert!(whole_and_bounded(not_null), "{}", not_null.batches);
    // Negative: a delete by key matches in the one batch that holds the row.
    let out = asked(
        vec![
            retype("qty", "bigint", "integer", None),
            delete_of(&t(), "1"),
            check("qty > 0"),
        ],
        reading(&["qty"]),
    );
    assert!(paged(copy(&out)), "{}", copy(&out).batches);
    assert_eq!(
        copy(&out).then[1],
        "DELETE FROM pg_temp.pbps_pour WHERE \"id\" OPERATOR(pg_catalog.=) E'1';",
        "{out:#?}"
    );
    assert!(!copy(&out).rows.contains("NOT IN"), "{out:#?}");
}

#[test]
fn deletes_alone_are_excluded_from_the_stored_read() {
    let out = asked(
        vec![delete_of(&t(), "1"), delete_of(&t(), "4"), check("qty > 0")],
        reading(&["qty"]),
    );
    let probe = checked(&out);
    assert!(probe.pour.is_none(), "{out:#?}");
    assert!(
        unwrapped(&probe.sql).contains(
            "FROM (SELECT * FROM \"app\".\"items\"\nWHERE \"id\" NOT IN (E'1', E'4')) AS \"items\" WHERE NOT (qty > 0)"
        ),
        "{}",
        probe.sql
    );
    let out = report(vec![delete_of(&t(), "1"), unique(&["qty"])]);
    assert!(
        unwrapped(plain(&out, UNIQUE)).contains("WHERE \"id\" NOT IN (E'1')"),
        "{out:#?}"
    );
    // A check of a system column is counted on the table itself, which a
    // subquery would hide it behind.
    let beyond = ReadSet {
        beyond: true,
        ..reading(&["qty"])
    };
    let out = asked(vec![delete_of(&t(), "1"), check("qty > 0")], beyond);
    assert!(
        unwrapped(&checked(&out).sql)
            .contains("FROM \"app\".\"items\" WHERE NOT (qty > 0) AND \"id\" NOT IN (E'1')"),
        "{out:#?}"
    );
}

#[test]
fn an_impure_check_after_a_write_is_not_counted_over_stored_rows() {
    let impure = ReadSet {
        impure: true,
        ..reading(&["qty"])
    };
    // Any write: the routine may read the table itself.
    for written in [inserted(), update("note")] {
        let out = asked(vec![written, check("qty > 0")], impure.clone());
        assert!(
            left(&out).contains("the plan writes rows first"),
            "{out:#?}"
        );
    }
    // Negative: with deletes alone the rows that stay answer, as before.
    let out = asked(vec![delete_of(&t(), "1"), check("qty > 0")], impure);
    assert!(
        unwrapped(&checked(&out).sql).contains("\"id\" NOT IN (E'1')"),
        "{out:#?}"
    );
}

#[test]
fn a_written_cell_is_spelled_as_the_emitter_spells_it() {
    let columns = ["blob", "empty", "filled", "note", "qty"];
    let types = [
        ("blob", "bytea"),
        ("empty", "text"),
        ("filled", "text"),
        ("note", "text"),
        ("qty", "integer"),
    ];
    let row = insert_into(
        &t(),
        "7",
        &[
            ("blob", text("\\x0102")),
            ("note", Value::Null),
            ("qty", Value::Int(3)),
        ],
        &[("filled", "'new'::text")],
        &types,
    );
    let out = asked(vec![row, check("qty > 0")], reading(&columns));
    let written = &copy(&out).then[1];
    assert_eq!(
        written,
        "INSERT INTO pg_temp.pbps_pour (\"id\", \"blob\", \"empty\", \"filled\", \"note\", \
         \"qty\") VALUES (E'7', pg_catalog.decode(E'0102', 'hex'), NULL, ('new'::text\n), NULL, E'3');",
        "{written}"
    );
    let unknown = |defaults: &[(&str, &str)], types: &[(&str, &str)]| {
        let row = insert_into(&t(), "7", &[("qty", Value::Int(3))], defaults, types);
        asked(vec![row, check("qty > 0")], reading(&["qty", "seen"]))
    };
    let out = unknown(&[("seen", "now()")], &[("seen", "timestamptz")]);
    assert!(
        left(&out).contains("not known to give the same value again"),
        "{out:#?}"
    );
    let out = unknown(&[], &[]);
    assert!(left(&out).contains("the engine assigns it"), "{out:#?}");
    // Negative: a column the question does not read is not written on the
    // copy, so what fills it does not matter.
    let row = insert_into(
        &t(),
        "7",
        &[("qty", Value::Int(3))],
        &[("seen", "now()")],
        &[("seen", "timestamptz")],
    );
    let out = asked(vec![row, check("qty > 0")], reading(&["qty"]));
    assert!(!copy(&out).then[1].contains("seen"), "{out:#?}");
}

#[test]
fn copy_writes_run_on_the_row_path_and_leave_it_before_the_counts() {
    let out = asked(
        vec![
            inserted(),
            update_of(&t(), "qty", Cell::Default("5".into())),
            delete_of(&t(), "1"),
            delete_of(&t(), "4"),
            check("qty > 0"),
        ],
        reading(&["qty"]),
    );
    let pour = copy(&out);
    assert_eq!(
        pour.then,
        [
            "SET search_path = \"app\", \"pg_temp\";",
            "INSERT INTO pg_temp.pbps_pour (\"id\", \"qty\") VALUES (E'7', E'3');\n\
             UPDATE pg_temp.pbps_pour SET \"qty\" = (5\n) WHERE \"id\" \
             OPERATOR(pg_catalog.=) E'2';\n\
             DELETE FROM pg_temp.pbps_pour WHERE \"id\" OPERATOR(pg_catalog.=) E'1' OR \"id\" \
             OPERATOR(pg_catalog.=) E'4';",
            "SET search_path = '';",
        ],
        "{pour:#?}"
    );
    let shown = &checked(&out).sql;
    let at = |part: &str| {
        shown
            .find(part)
            .unwrap_or_else(|| panic!("{part}: {shown}"))
    };
    assert!(
        at("INSERT INTO pg_temp.pbps_pour (\"id\", \"qty\") SELECT")
            < at("SET search_path = \"app\"")
            && at("SET search_path = '';") < at("WHERE NOT (qty > 0)"),
        "{shown}"
    );
}

#[test]
fn a_value_changed_after_a_write_is_unchecked() {
    const AFTER: &str = "after the plan writes rows";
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
    // The order the differ gives a generated column whose routine the plan
    // makes: the row, then the column (pbps-diff states it).
    let out = report_holding(
        &["qty"],
        vec![inserted(), generated(), check("twice > 0")],
        &answers(vec![(2, reading(&["twice"]))]),
    );
    assert!(left(&out).contains(AFTER), "{out:#?}");
    let out = asked(
        vec![
            inserted(),
            retype("qty", "integer", "bigint", None),
            check("qty > 0"),
        ],
        reading(&["qty"]),
    );
    assert!(left(&out).contains(AFTER), "{out:#?}");
    // Before the write the copy would compute it over values not yet written.
    let out = report_holding(
        &["qty"],
        vec![generated(), inserted(), check("twice > 0")],
        &answers(vec![(2, reading(&["twice"]))]),
    );
    assert!(
        left(&out).contains("computed from values the plan writes"),
        "{out:#?}"
    );
    // Negative: converted first and written second, as the copy does it; and a
    // change after the write of a column the check does not read.
    for changes in [
        vec![
            retype("qty", "integer", "bigint", None),
            inserted(),
            check("qty > 0"),
        ],
        vec![
            inserted(),
            retype("price", "numeric(10,2)", "numeric(10,0)", None),
            check("qty > 0"),
        ],
    ] {
        let out = asked(changes, reading(&["qty"]));
        assert!(!copy(&out).then.is_empty(), "{out:#?}");
    }
}

/// A table of `columns`, each an integer, and its foreign keys as
/// `(name, column, parent, parent column, on delete, on update)`.
type Keys<'a> = &'a [(
    &'a str,
    &'a str,
    &'a str,
    &'a str,
    ReferentialAction,
    ReferentialAction,
)];

fn table(columns: &[&str], keys: Keys<'_>) -> Table {
    let mut table = Table::default();
    for column in columns {
        table
            .columns
            .insert((*column).into(), Column::new(ty("integer")));
    }
    for (name, column, parent, referenced, on_delete, on_update) in keys {
        table.foreign_keys.insert(
            (*name).into(),
            ForeignKey {
                columns: vec![(*column).into()],
                references_table: parent.parse().unwrap(),
                references_columns: vec![(*referenced).into()],
                on_delete: *on_delete,
                on_update: *on_update,
            },
        );
    }
    table
}

fn schema(tables: Vec<(&str, Table)>) -> Schema {
    let mut schema = Schema::default();
    for (name, table) in tables {
        schema.tables.insert(name.parse().unwrap(), table);
    }
    schema
}

/// The pre-flight over `stored`, as apply runs it, the last step's expression
/// reading `reads`.
fn over(stored: &Schema, changes: Vec<Change>, reads: &[&str]) -> Preflight {
    over_reading(stored, changes, reading(reads))
}

fn over_reading(stored: &Schema, changes: Vec<Change>, reads: ReadSet) -> Preflight {
    let step = changes.len() - 1;
    let set = planned(changes);
    let ids = plan_fixture::ids(&set);
    let names = PlanNames::of(&set.changes, &ids).unwrap();
    crate::Postgres::new().preflight_with_facts(
        &names,
        &Default::default(),
        Some(Snapshot {
            schema: stored,
            ids: &ids,
        }),
        &answers(vec![(step, reads)]),
    )
}

#[test]
fn a_generated_column_read_after_writes_is_unchecked() {
    let mut items = table(&["id", "n", "g"], &[]);
    items.columns.get_mut("g").unwrap().value_source = ValueSource::Generated(Generated {
        expression: "n * 10".into(),
        stored: true,
    });
    let stored = schema(vec![("app.items", items)]);
    const WHY: &str = "generated column";
    // An update of its input changes it, whether or not the check reads that.
    for written in [update("n"), inserted()] {
        let out = over(&stored, vec![written, check("g > 0")], &["g"]);
        assert!(left(&out).contains(WHY), "{out:#?}");
    }
    let out = over(&stored, vec![update("n"), unique(&["g"])], &[]);
    assert!(
        out.unchecked.iter().any(|u| u.reason.contains(WHY)),
        "{out:#?}"
    );
    // Negative: a delete computes nothing, and a check of other columns does
    // not meet it.
    for (changes, reads) in [
        (vec![delete_of(&t(), "1"), check("g > 0")], "g"),
        (vec![update("n"), check("n > 0")], "n"),
    ] {
        let out = over(&stored, changes, &[reads]);
        checked(&out);
    }
}

#[test]
fn a_referential_action_of_written_rows_leaves_the_question_unchecked() {
    use ReferentialAction::{Cascade, NoAction, Restrict, SetDefault, SetNull};
    const WHY: &str = "a referential action of the planned updates";
    let q: TableName = "app.q".parse().unwrap();
    let parent = || ("app.q", table(&["id", "code", "name"], &[]));
    let child = |on_delete, on_update| {
        (
            "app.items",
            table(
                &["id", "qty"],
                &[("fk", "qty", "app.q", "code", on_delete, on_update)],
            ),
        )
    };
    let code = || update_of(&q, "code", Cell::Value(Value::Int(9)));
    let left_alone = |stored: &Schema, changes: Vec<Change>| {
        for question in [check("qty > 0"), unique(&["qty"]), tighten("qty")] {
            let all = changes.iter().cloned().chain([question]).collect();
            let out = over(stored, all, &["qty"]);
            let asked = |description: &str| {
                description.contains(CHECK)
                    || description == UNIQUE
                    || description.starts_with("existing NULLs")
            };
            assert!(
                out.unchecked.iter().any(|u| u.reason.contains(WHY))
                    && !out.probes.iter().any(|p| asked(&p.description)),
                "{:?} {:#?}",
                out.probes
                    .iter()
                    .map(|p| &p.description)
                    .collect::<Vec<_>>(),
                out.unchecked
            );
        }
    };
    let counted_as_stored = |stored: &Schema, changes: Vec<Change>| {
        let all = changes.into_iter().chain([check("qty > 0")]).collect();
        let out = over(stored, all, &["qty"]);
        self::stored(&out);
    };

    // The plan writes no row of the child.
    for action in [Cascade, SetNull, SetDefault] {
        left_alone(
            &schema(vec![parent(), child(NoAction, action)]),
            vec![code()],
        );
    }
    for action in [NoAction, Restrict] {
        counted_as_stored(
            &schema(vec![parent(), child(NoAction, action)]),
            vec![code()],
        );
    }
    let cascading = schema(vec![parent(), child(Cascade, Cascade)]);
    // A column no key references, a row arriving, and a delete, which the
    // plan's own statement refuses while anything references the row.
    for changes in [
        vec![update_of(&q, "name", Cell::Value(Value::Int(9)))],
        vec![insert_into(&q, "9", &[], &[], &[])],
        vec![delete_of(&q, "1")],
    ] {
        counted_as_stored(&cascading, changes);
    }
    // The key is dropped before the rows are written, or added before.
    let dropped = Change::Constraint(ConstraintChange::DropForeignKey {
        table: t(),
        name: "fk".into(),
    });
    counted_as_stored(&cascading, vec![dropped, code()]);
    let added = Change::Constraint(ConstraintChange::AddForeignKey {
        table: t(),
        name: "fk".into(),
        constraint: Box::new(ForeignKey {
            columns: vec!["qty".into()],
            references_table: q.clone(),
            references_columns: vec!["code".into()],
            on_delete: NoAction,
            on_update: Cascade,
        }),
    });
    let unkeyed = schema(vec![parent(), ("app.items", table(&["id", "qty"], &[]))]);
    left_alone(&unkeyed, vec![added.clone(), code()]);
    // An update is followed once for each column it sets, and again once a key
    // is added that it was not followed through.
    left_alone(&unkeyed, vec![code(), added, code()]);
    let renamed = update_of(&q, "name", Cell::Value(Value::Int(9)));
    left_alone(&cascading, vec![renamed, code()]);

    // Through a second key, from a table the plan does not write.
    let through = |referenced| {
        schema(vec![
            parent(),
            (
                "app.r",
                table(
                    &["id", "qcode"],
                    &[("fk_r", "qcode", "app.q", "code", NoAction, Cascade)],
                ),
            ),
            (
                "app.items",
                table(
                    &["id", "qty"],
                    &[("fk", "qty", "app.r", referenced, NoAction, Cascade)],
                ),
            ),
        ])
    };
    left_alone(&through("qcode"), vec![code()]);
    // Negative: a key on a column the first action leaves alone.
    counted_as_stored(&through("id"), vec![code()]);

    // A table that references itself: its own update rewrites its other rows.
    let tree = schema(vec![(
        "app.items",
        table(
            &["id", "code", "qty"],
            &[("fk", "qty", "app.items", "code", NoAction, Cascade)],
        ),
    )]);
    let out = over(&tree, vec![update("code"), check("qty > 0")], &["qty"]);
    assert!(left(&out).contains(WHY), "{out:#?}");
}

#[test]
fn rows_keyed_by_a_relabelled_enum_are_not_found_by_their_key() {
    let keyed = |of: &str| {
        let mut items = table(&["id", "qty"], &[]);
        items.columns.get_mut("id").unwrap().ty = ty(of);
        schema(vec![("app.items", items)])
    };
    // The key's text names another row, or none, under the labels stored.
    for written in [inserted(), update("qty"), delete_of(&t(), "1")] {
        let changes = vec![relabelled(), written, check("qty > 0")];
        let out = over(&keyed("app.state"), changes, &["qty"]);
        assert!(left(&out).contains("keyed by"), "{out:#?}");
    }
    // An impure check leaves its deleted rows out of the stored read by key too.
    let impure = ReadSet {
        impure: true,
        ..reading(&["qty"])
    };
    let changes = vec![relabelled(), delete_of(&t(), "1"), check("qty > 0")];
    let out = over_reading(&keyed("app.state"), changes, impure);
    assert!(left(&out).contains("keyed by"), "{out:#?}");
    // Negative: the same rename leaves rows keyed by another type alone.
    let changes = vec![relabelled(), inserted(), check("qty > 0")];
    let out = over(&keyed("integer"), changes, &["qty"]);
    assert!(!copy(&out).then.is_empty(), "{out:#?}");
}

#[test]
fn a_whole_row_check_after_a_write_is_unchecked() {
    let beyond = ReadSet {
        beyond: true,
        ..reading(&["qty"])
    };
    // An update of a column the check does not name changes the row it reads.
    // Deletes alone leave the rest to count (`deletes_alone_are_excluded_...`).
    for written in [inserted(), update("note")] {
        let out = asked(vec![written, check("qty > 0")], beyond.clone());
        assert!(left(&out).contains("the whole row"), "{out:#?}");
    }
}

#[test]
fn a_unique_index_after_an_insert_is_counted_on_the_copy() {
    // The engine stores what is written, which the written text laid beside
    // the stored values does not say.
    for filter in [None, Some("qty > 0")] {
        let out = asked(
            vec![inserted(), index("qty", true, filter)],
            reading(&["qty"]),
        );
        let probe = out
            .probes
            .iter()
            .find(|p| p.description.contains("unique index"))
            .unwrap_or_else(|| panic!("{out:#?}"));
        let pour = probe.pour.as_ref().expect("poured");
        assert!(whole_and_bounded(pour), "{}", pour.batches);
    }
}

#[test]
fn a_referential_action_of_a_generated_column_leaves_the_question_unchecked() {
    use ReferentialAction::{Cascade, NoAction};
    const WHY: &str = "a referential action of the planned updates";
    let q: TableName = "app.q".parse().unwrap();
    let computed = |table: &mut Table, column: &str| {
        table.columns.get_mut(column).unwrap().value_source = ValueSource::Generated(Generated {
            expression: "qty * 10".into(),
            stored: true,
        });
    };
    // `app.items.qty` references `app.q.code`, which `app.q.qty` computes.
    let keyed = |parent: &str, referenced: &str| {
        (
            "app.items",
            table(
                &["id", "qty"],
                &[("fk", "qty", parent, referenced, NoAction, Cascade)],
            ),
        )
    };
    let arriving = || {
        let mut parent = table(&["id", "qty", "code"], &[]);
        computed(&mut parent, "code");
        ("app.q", parent)
    };
    let qty = || update_of(&q, "qty", Cell::Value(Value::Int(3)));
    let one_hop = schema(vec![arriving(), keyed("app.q", "code")]);
    // The second key references a column computed from the one the first sets.
    let mut mid = table(
        &["id", "qcode", "g"],
        &[("fk_r", "qcode", "app.q", "code", NoAction, Cascade)],
    );
    computed(&mut mid, "g");
    let two_hops = schema(vec![arriving(), ("app.r", mid), keyed("app.r", "g")]);
    for stored in [&one_hop, &two_hops] {
        let out = over(stored, vec![qty(), check("qty > 0")], &["qty"]);
        assert!(left(&out).contains(WHY), "{out:#?}");
    }
    // One the plan adds before the update counts too.
    let unadded = schema(vec![
        ("app.q", table(&["id", "qty"], &[])),
        keyed("app.q", "code"),
    ]);
    let added = Change::Column(ColumnChange::AddColumn {
        uid: Uid::derived(UidKind::Column, "app.q.code", 0),
        table: q.clone(),
        name: "code".into(),
        column: Box::new(valued(
            "integer",
            ValueSource::Generated(Generated {
                expression: "qty * 10".into(),
                stored: true,
            }),
        )),
    });
    let out = over(&unadded, vec![added, qty(), check("qty > 0")], &["qty"]);
    assert!(left(&out).contains(WHY), "{out:#?}");
    // A partition holds its parent's generated columns, and a key may name
    // one there.
    let mut tree = table(&["id", "qcode", "g"], &[]);
    computed(&mut tree, "g");
    let mut leaf = table(
        &[],
        &[("fk_leaf", "qcode", "app.q", "code", NoAction, Cascade)],
    );
    leaf.partition_of = Some(pbps_model::PartitionOf {
        parent: "app.tree".parse().unwrap(),
        bound: pbps_model::PartitionBound::Default,
        columns: Default::default(),
    });
    let partitioned = schema(vec![
        arriving(),
        ("app.tree", tree),
        ("app.leaf", leaf),
        keyed("app.leaf", "g"),
    ]);
    let out = over(&partitioned, vec![qty(), check("qty > 0")], &["qty"]);
    assert!(left(&out).contains(WHY), "{out:#?}");
    // Negative: a referenced column that is neither computed nor assigned.
    let plain = schema(vec![
        ("app.q", table(&["id", "qty", "code"], &[])),
        keyed("app.q", "code"),
    ]);
    stored(&over(&plain, vec![qty(), check("qty > 0")], &["qty"]));
}

/// Whether the copy is indexed on its key, and the guard told so. The two go
/// together, and the index is made before the batch turns read-only.
fn indexed(pour: &pbps_dialect::Pour) -> bool {
    let made = pour
        .before
        .iter()
        .position(|s| s == "CREATE INDEX ON pg_temp.pbps_pour (\"id\");");
    let guarded = pour.batches.contains("'CREATE INDEX'");
    assert_eq!(made.is_some(), guarded, "{pour:#?}");
    let read_only = pour
        .before
        .iter()
        .position(|s| s == "SET TRANSACTION READ ONLY;")
        .expect("a read-only batch");
    made.is_some_and(|at| {
        assert!(at < read_only, "{:#?}", pour.before);
        true
    })
}

#[test]
fn a_copy_whose_writes_find_rows_by_key_is_indexed_on_it() {
    let converted = || retype("qty", "bigint", "integer", None);
    for changes in [
        vec![update("qty"), check("qty > 0")],
        vec![inserted(), update("qty"), check("qty > 0")],
        // A delete from a copy a conversion makes, in batches of pages.
        vec![converted(), delete_of(&t(), "1"), check("qty > 0")],
    ] {
        let out = asked(changes, reading(&["qty"]));
        assert!(indexed(copy(&out)), "{out:#?}");
    }
    // Negative: nothing looks a row up. The update here sets no column the
    // copy holds, so only the insert is written.
    for changes in [
        vec![inserted(), check("qty > 0")],
        vec![inserted(), update("note"), check("qty > 0")],
        vec![converted(), check("qty > 0")],
    ] {
        let out = asked(changes, reading(&["qty"]));
        assert!(!indexed(copy(&out)), "{out:#?}");
    }
}

/// `table`, as a partition of `parent`.
fn under(mut table: Table, parent: &str) -> Table {
    table.partition_of = Some(pbps_model::PartitionOf {
        parent: parent.parse().unwrap(),
        bound: pbps_model::PartitionBound::Default,
        columns: Default::default(),
    });
    table
}

/// A key on `column` that cascades an update of `parent`'s `referenced`.
fn cascading(column: &str, parent: &str, referenced: &str) -> Table {
    use ReferentialAction::{Cascade, NoAction};
    table(
        &["id", "qty", "code"],
        &[("fk", column, parent, referenced, NoAction, Cascade)],
    )
}

fn bare() -> Table {
    table(&["id", "qty", "code"], &[])
}

fn named(table: &str) -> TableName {
    table.parse().unwrap()
}

/// The new check on `app.items` is counted, on the copy or the stored rows.
fn answered(report: &Preflight) {
    checked(report);
}

#[test]
fn a_referential_action_through_a_partition_tree_leaves_the_question_unchecked() {
    const WHY: &str = "a referential action of the planned updates";
    let code = |of: &str| update_of(&named(of), "code", Cell::Value(Value::Int(9)));
    let q = || ("app.q", bare());
    let unchecked = |tables: Vec<(&str, Table)>, written: Change| {
        let out = over(&schema(tables), vec![written, check("qty > 0")], &["qty"]);
        assert!(left(&out).contains(WHY), "{out:#?}");
    };
    // A partition's own key, asked of its parent.
    unchecked(
        vec![
            q(),
            ("app.items", bare()),
            (
                "app.leaf",
                under(cascading("qty", "app.q", "code"), "app.items"),
            ),
        ],
        code("app.q"),
    );
    // A key referencing the parent, moved by a partition's action.
    let downstream = |of: &str| {
        vec![
            q(),
            ("app.other", bare()),
            ("app.p", bare()),
            (
                "app.leaf",
                under(cascading("code", "app.q", "code"), "app.p"),
            ),
            ("app.items", cascading("qty", of, "code")),
        ]
    };
    unchecked(downstream("app.p"), code("app.q"));
    // A key referencing a partition of a reached table, and of a written one.
    let onto_leaf = |p: Table| {
        vec![
            q(),
            ("app.p", p),
            ("app.leaf", under(bare(), "app.p")),
            ("app.items", cascading("qty", "app.leaf", "code")),
        ]
    };
    unchecked(onto_leaf(cascading("code", "app.q", "code")), code("app.q"));
    unchecked(onto_leaf(bare()), code("app.p"));
    // A parent's key, asked of a partition.
    unchecked(
        vec![
            q(),
            ("app.p", cascading("qty", "app.q", "code")),
            ("app.items", under(bare(), "app.p")),
        ],
        code("app.q"),
    );
    // Negative: a key referencing a table outside the tree.
    let out = over(
        &schema(downstream("app.other")),
        vec![code("app.q"), check("qty > 0")],
        &["qty"],
    );
    answered(&out);
}

#[test]
fn a_row_of_another_relation_of_a_partition_tree_leaves_the_question_unchecked() {
    const WHY: &str = "another relation of its partition tree";
    let p = named("app.p");
    let tree = schema(vec![
        ("app.p", bare()),
        ("app.items", under(bare(), "app.p")),
        ("app.other", bare()),
    ]);
    // Inserted through the parent, or moved by an update of it, a row lands in
    // a partition; a delete leaves one.
    for written in [
        insert_into(&p, "9", &[], &[], &[]),
        update_of(&p, "code", Cell::Value(Value::Int(9))),
        delete_of(&p, "1"),
    ] {
        let out = over(&tree, vec![written, check("qty > 0")], &["qty"]);
        assert!(left(&out).contains(WHY), "{out:#?}");
    }
    // Negative: a table outside the tree takes none of them.
    let elsewhere = insert_into(&named("app.other"), "9", &[], &[], &[]);
    answered(&over(&tree, vec![elsewhere, check("qty > 0")], &["qty"]));
    // Negative: the written parent's own rows are on its copy.
    let parent = schema(vec![
        ("app.items", bare()),
        ("app.leaf", under(bare(), "app.items")),
    ]);
    let out = over(&parent, vec![inserted(), check("qty > 0")], &["qty"]);
    assert!(!copy(&out).then.is_empty(), "{out:#?}");
    // Its own write, made first, does not hide the one that follows.
    let leaf = || insert_into(&named("app.leaf"), "9", &[], &[], &[]);
    let out = over(
        &parent,
        vec![inserted(), leaf(), check("qty > 0")],
        &["qty"],
    );
    assert!(left(&out).contains(WHY), "{out:#?}");
    // The earliest write counts, whatever the relations are called.
    let two = schema(vec![
        ("app.items", bare()),
        ("app.a", under(bare(), "app.items")),
        ("app.z", under(bare(), "app.items")),
    ]);
    let into = |of: &str| insert_into(&named(of), "9", &[], &[], &[]);
    let out = over(
        &two,
        vec![into("app.z"), unique(&["qty"]), into("app.a")],
        &[],
    );
    assert!(
        out.unchecked.iter().any(|u| u.reason.contains(WHY)),
        "{out:#?}"
    );
    // Negative: a question asked before the other relation is written.
    let out = over(&two, vec![unique(&["qty"]), into("app.a")], &[]);
    assert!(
        out.unchecked.iter().all(|u| !u.reason.contains(WHY)),
        "{out:#?}"
    );
}

/// `stored`, with an enabled trigger on `on`, whatever it does.
fn triggered(mut stored: Schema, on: &str) -> Schema {
    stored.modules.insert(
        pbps_model::ModuleId::Trigger {
            on: named(on),
            name: "tg".into(),
        },
        pbps_model::Module {
            kind: pbps_model::ModuleKind::Trigger,
            description: None,
            options: Default::default(),
            definition: "AFTER DELETE ON it EXECUTE FUNCTION app.f()".into(),
        },
    );
    stored
}

#[test]
fn a_write_that_reaches_a_trigger_leaves_every_later_question_unchecked() {
    const WHY: &str = "a trigger of a table the plan writes";
    let q = named("app.q");
    let tables = || {
        schema(vec![
            ("app.items", bare()),
            ("app.q", bare()),
            ("app.child", cascading("qty", "app.q", "code")),
            ("app.p", bare()),
            ("app.leaf", under(bare(), "app.p")),
        ])
    };
    let into = |of: &str| insert_into(&named(of), "9", &[], &[], &[]);
    let code = || update_of(&q, "code", Cell::Value(Value::Int(9)));
    let asked_after =
        |stored: &Schema, written: Change| over(stored, vec![written, check("qty > 0")], &["qty"]);
    for (on, written) in [
        // The written table's own, which the check reads or does not.
        ("app.items", inserted()),
        ("app.items", update("qty")),
        ("app.items", delete_of(&t(), "1")),
        ("app.q", into("app.q")),
        // A table an action reaches.
        ("app.child", code()),
        // A partition's, for a row written to its parent, and the other way.
        ("app.leaf", into("app.p")),
        ("app.p", into("app.p")),
    ] {
        let out = asked_after(&triggered(tables(), on), written);
        assert!(left(&out).contains(WHY), "{on}: {out:#?}");
    }
    // Keys, `NOT NULL` and foreign keys are counted other ways, and are
    // questions all the same.
    let reference = Change::Constraint(ConstraintChange::AddForeignKey {
        table: t(),
        name: "fk".into(),
        constraint: Box::new(ForeignKey {
            columns: vec!["qty".into()],
            references_table: q.clone(),
            references_columns: vec!["id".into()],
            on_delete: ReferentialAction::NoAction,
            on_update: ReferentialAction::NoAction,
        }),
    });
    for question in [unique(&["qty"]), tighten("qty"), reference] {
        let changes = vec![into("app.q"), question];
        let out = over(&triggered(tables(), "app.q"), changes, &["qty"]);
        // What a foreign key asks of the catalog alone stays asked.
        let counted = |description: &str| {
            description == UNIQUE
                || description.starts_with("existing NULLs")
                || description.starts_with("rows with no matching parent")
        };
        assert!(
            !out.probes.iter().any(|p| counted(&p.description)) && out.at_apply.is_empty(),
            "{out:#?}"
        );
        assert!(
            out.unchecked.iter().any(|u| u.reason.contains(WHY)),
            "{out:#?}"
        );
    }
    // Negative: a question before the write is not reached by it.
    let changes = vec![unique(&["qty"]), into("app.q")];
    let out = over(&triggered(tables(), "app.q"), changes, &["qty"]);
    assert!(
        out.probes.iter().any(|p| p.description == UNIQUE),
        "{out:#?}"
    );
    // Negative: no trigger, as when the only one is disabled; one on a table
    // nothing writes or reaches; one the plan drops first; an action that does
    // not reach it.
    let dropped = Change::Module(ModuleChange::DropModule {
        id: pbps_model::ModuleId::Trigger {
            on: t(),
            name: "tg".into(),
        },
        kind: pbps_model::ModuleKind::Trigger,
    });
    let other = update_of(&q, "qty", Cell::Value(Value::Int(9)));
    for (stored, changes) in [
        (tables(), vec![inserted()]),
        (triggered(tables(), "app.q"), vec![inserted()]),
        (triggered(tables(), "app.items"), vec![dropped, inserted()]),
        (triggered(tables(), "app.child"), vec![other]),
    ] {
        let all = changes.into_iter().chain([check("qty > 0")]).collect();
        answered(&over(&stored, all, &["qty"]));
    }
}

#[test]
fn a_partition_the_plan_adds_is_part_of_its_tree() {
    let p = named("app.p");
    let into = || insert_into(&p, "9", &[], &[], &[]);
    // An attached table brings its trigger to the rows written to the parent.
    let attach = Change::Partition(PartitionChange::AttachPartition {
        uid: Uid::derived(UidKind::Table, "app.other", 0),
        table: named("app.other"),
        parent: p.clone(),
        bound: pbps_model::PartitionBound::Default,
        key: Vec::new(),
        shape: Box::new(bare()),
        rehearsal: None,
    });
    let stored = triggered(
        schema(vec![
            ("app.items", bare()),
            ("app.p", bare()),
            ("app.other", bare()),
        ]),
        "app.other",
    );
    let out = over(&stored, vec![attach, into(), check("qty > 0")], &["qty"]);
    assert!(left(&out).contains("a trigger of a table"), "{out:#?}");
    // Negative: without the attach, its trigger is another table's.
    answered(&over(&stored, vec![into(), check("qty > 0")], &["qty"]));

    // A partition the plan creates takes the rows written to its parent.
    let create = Change::Table(TableChange::CreateTable {
        uid: Uid::derived(UidKind::Table, "app.items", 0),
        name: t(),
        table: Box::new(under(bare(), "app.p")),
        beside_default: None,
        moves_at_most: None,
    });
    let parent = schema(vec![("app.p", bare())]);
    let routed = |out: Preflight| {
        out.unchecked
            .iter()
            .any(|u| u.reason.contains("another relation of its partition tree"))
    };
    let changes = vec![create.clone(), into(), unique(&["qty"])];
    assert!(routed(over(&parent, changes, &["qty"])));
    assert!(!routed(over(
        &parent,
        vec![create, unique(&["qty"])],
        &["qty"]
    )));
}

#[test]
fn a_foreign_key_is_unchecked_where_the_rows_it_references_are() {
    // The referencing table is written by nothing and holds what it held.
    let reference = Change::Constraint(ConstraintChange::AddForeignKey {
        table: named("app.other"),
        name: "fk".into(),
        constraint: Box::new(ForeignKey {
            columns: vec!["qty".into()],
            references_table: t(),
            references_columns: vec!["id".into()],
            on_delete: ReferentialAction::NoAction,
            on_update: ReferentialAction::NoAction,
        }),
    });
    let stored = schema(vec![
        ("app.p", bare()),
        ("app.items", under(bare(), "app.p")),
        ("app.other", bare()),
    ]);
    let asked_after = |written: &str| {
        let into = insert_into(&named(written), "9", &[], &[], &[]);
        over(&stored, vec![into, reference.clone()], &["qty"])
    };
    let out = asked_after("app.p");
    assert!(
        out.unchecked
            .iter()
            .any(|u| u.reason.contains("another relation of its partition tree")),
        "{out:#?}"
    );
    // Negative: the referenced table's own rows are projected, as before.
    let out = asked_after("app.items");
    assert!(
        out.probes
            .iter()
            .any(|p| p.description.starts_with("rows with no matching parent")),
        "{out:#?}"
    );
}

#[test]
fn a_delete_is_unchecked_where_an_earlier_write_may_move_its_references() {
    use ReferentialAction::{Cascade, NoAction};
    let q = named("app.q");
    // `app.child` references the deleted table by `qty` and follows `q.code`.
    let stored = || {
        schema(vec![
            ("app.items", bare()),
            ("app.q", bare()),
            (
                "app.child",
                table(
                    &["id", "qty", "code"],
                    &[
                        ("fk", "qty", "app.items", "id", NoAction, NoAction),
                        ("fk_q", "code", "app.q", "code", NoAction, Cascade),
                    ],
                ),
            ),
        ])
    };
    let deleted = || delete_of(&t(), "1");
    let into_q = || insert_into(&q, "9", &[], &[], &[]);
    let set = |column: &str| update_of(&q, column, Cell::Value(Value::Int(9)));
    let references = |report: &Preflight| {
        report
            .probes
            .iter()
            .any(|p| p.description.contains("still reference"))
    };
    for (stored, written, why) in [
        (
            triggered(stored(), "app.q"),
            into_q(),
            "a trigger of a table the plan writes",
        ),
        // The action moves rows of the referencing table, not of the deleted one.
        (
            stored(),
            set("code"),
            "a referential action of the planned updates",
        ),
    ] {
        let out = over(&stored, vec![written, deleted()], &[]);
        assert!(!references(&out), "{out:#?}");
        assert!(
            out.unchecked.iter().any(|u| u.reason.contains(why)),
            "{out:#?}"
        );
    }
    // Only the count is left. What the session cannot see, and a value the plan
    // writes that cannot be evaluated, are still refused.
    let child = named("app.child");
    let moved = update_of(&child, "qty", Cell::Default("app.pick()".into()));
    let out = over(
        &triggered(stored(), "app.q"),
        vec![into_q(), moved, deleted()],
        &[],
    );
    let asked = |about: &str| out.probes.iter().any(|p| p.description.contains(about));
    assert!(!references(&out), "{out:#?}");
    assert!(asked("this session cannot count"), "{out:#?}");
    assert!(asked("cannot evaluate"), "{out:#?}");
    // A row written on another relation of a referencing table's tree.
    let leaf = named("app.leaf");
    let split = || {
        schema(vec![
            ("app.items", bare()),
            ("app.parent", bare()),
            (
                "app.leaf",
                under(
                    table(
                        &["id", "qty", "code"],
                        &[("fk", "qty", "app.items", "id", NoAction, NoAction)],
                    ),
                    "app.parent",
                ),
            ),
        ])
    };
    let into_parent = || insert_into(&named("app.parent"), "9", &[], &[], &[]);
    let out = over(&split(), vec![into_parent(), deleted()], &[]);
    assert!(!references(&out), "{out:#?}");
    assert!(
        out.unchecked
            .iter()
            .any(|u| u.reason.contains("another relation of its partition tree")),
        "{out:#?}"
    );
    // Negative: no trigger, a column no key references, a write of the
    // referencing table itself, and a write that comes after the delete.
    let into_leaf = || insert_into(&leaf, "9", &[], &[], &[]);
    for (stored, changes) in [
        (stored(), vec![into_q(), deleted()]),
        (stored(), vec![set("qty"), deleted()]),
        (triggered(stored(), "app.q"), vec![deleted(), into_q()]),
        (stored(), vec![deleted(), set("code")]),
        (split(), vec![into_leaf(), deleted()]),
        (split(), vec![deleted(), into_parent()]),
    ] {
        let out = over(&stored, changes, &[]);
        assert!(references(&out), "{out:#?}");
    }
}
