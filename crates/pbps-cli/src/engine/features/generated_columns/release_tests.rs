//! The release order of generated inputs, over the live edges a catalog would
//! give (DEC-1316.1, DEC-1391.1).

fn order_after_releases(
    changes: &mut ChangeSet,
    dependences: &BTreeMap<TableName, Vec<pbps_pg::generated::Dependence>>,
) -> Result<usize, String> {
    let mut ids = crate::plan_fixture::ids(changes);
    if !changes.changes.iter().any(|p| {
        matches!(
            p.change,
            pbps_model::Change::Row(pbps_model::RowChange::InsertRow { .. })
        )
    }) {
        // Older name-only fixtures do not enter the carried-row graph.
        let schema = pbps_model::Schema::default();
        return crate::test_planning(changes, |plan| {
            super::order_after_releases(
                plan,
                pbps_diff::Side {
                    schema: &schema,
                    ids: &ids,
                },
                pbps_diff::Side {
                    schema: &schema,
                    ids: &ids,
                },
                dependences,
                &pbps_pg::Postgres::new(),
                &pbps_model::ModuleDeps::new(),
            )
        });
    }
    let mut base_ids = ids.clone();
    let mut before = pbps_model::Schema::default();
    for (table, dependences) in dependences {
        let shape = before.tables.entry(table.clone()).or_default();
        for name in ["id", "b"]
            .into_iter()
            .map(pbps_model::ColumnName::from)
            .chain(
                dependences
                    .iter()
                    .flat_map(|d| [d.base.clone(), d.generated.clone()]),
            )
        {
            shape
                .columns
                .entry(name.clone())
                .or_insert_with(|| pbps_model::Column::new("integer".parse().unwrap()));
            if !ids
                .columns
                .values()
                .any(|c| c.table == *table && c.name == name)
            {
                let address = table.column(&name).raw().to_string();
                let uid = pbps_model::Uid::derived(pbps_model::UidKind::Column, &address, 0);
                ids.columns.insert(uid.clone(), table.column(&name));
                base_ids.columns.insert(uid, table.column(&name));
            }
        }
        for d in dependences {
            shape.columns.get_mut(&d.base).unwrap().nullable =
                !d.base_required && !d.filled_by_trigger;
            let base = d.base.raw();
            shape.columns.get_mut(&d.generated).unwrap().value_source =
                pbps_model::ValueSource::Generated(pbps_model::Generated {
                    expression: format!("{base} * 2"),
                    stored: true,
                });
        }
    }
    let mut after = before.clone();
    for p in &changes.changes {
        if let pbps_model::Change::Module(pbps_model::ModuleChange::AlterModule {
            id, module, ..
        }) = &p.change
            && module.kind == pbps_model::ModuleKind::Trigger
        {
            // A declared trigger stands at both ends even when the catalog
            // says an earlier rebuild stops filling the omitted input.
            before.modules.insert(id.clone(), (**module).clone());
            after.modules.insert(id.clone(), (**module).clone());
        }
        if let pbps_model::Change::Column(pbps_model::ColumnChange::DropColumn { uid, column }) =
            &p.change
        {
            base_ids.columns.retain(|_, c| c != column);
            base_ids.columns.insert(uid.clone(), column.clone());
            ids.columns.retain(|_, c| c != column);
            if let Some(table) = after.tables.get_mut(&column.table) {
                table.columns.shift_remove(&column.name);
            }
        }
    }
    crate::test_planning(changes, |plan| {
        super::order_after_releases(
            plan,
            pbps_diff::Side {
                schema: &before,
                ids: &base_ids,
            },
            pbps_diff::Side {
                schema: &after,
                ids: &ids,
            },
            dependences,
            &pbps_pg::Postgres::new(),
            &pbps_model::ModuleDeps::new(),
        )
    })
}
fn unreleased(
    changes: &ChangeSet,
    dependences: &BTreeMap<TableName, Vec<pbps_pg::generated::Dependence>>,
) -> Vec<String> {
    let ids = crate::plan_fixture::ids(changes);
    let names = pbps_model::plan_names::PlanNames::of(&changes.changes, &ids).unwrap();
    super::unreleased(changes, &names, dependences)
}

use super::*;

/// A retype or drop of a column a live generated column reads goes after
/// the plan's change to that expression which stops reading it, and only
/// then (DEC-1316.1). An omitted disappearing default is required absent,
/// even when the engine could fill it before the drop. A nullable input
/// without a default has no such requirement and keeps its original order.
#[test]
fn crossed_inserts_follow_their_actual_default_requirements() {
    use pbps_model::ColumnChange;
    use pbps_model::RowChange;
    use pbps_model::{
        Change, Column, Generated, IdsFile, PlannedChange, Schema, Table, UidKind, ValueSource,
    };
    let table: TableName = "app.t".parse().unwrap();
    for (nullable, defaulted) in [(true, false), (false, true), (true, true)] {
        let mut shape = Table::default();
        for name in ["id", "a", "b", "g"] {
            shape
                .columns
                .insert(name.into(), Column::new("integer".parse().unwrap()));
        }
        let input = shape.columns.get_mut("a").unwrap();
        input.nullable = nullable;
        if defaulted {
            input.value_source = ValueSource::Default("7".into());
        }
        shape.columns.get_mut("g").unwrap().value_source = ValueSource::Generated(Generated {
            expression: "a * 2".into(),
            stored: true,
        });
        let mut before = Schema::default();
        before.tables.insert(table.clone(), shape);
        let mut base_ids = IdsFile::default();
        base_ids
            .tables
            .insert("t_aaaaaa".parse().unwrap(), table.clone());
        for name in ["id", "a", "b", "g"] {
            base_ids.columns.insert(
                pbps_model::Uid::derived(UidKind::Column, name, 0),
                table.column(name),
            );
        }
        let a = pbps_model::Uid::derived(UidKind::Column, "a", 0);
        let g = pbps_model::Uid::derived(UidKind::Column, "g", 0);
        let mut ids = base_ids.clone();
        ids.columns.remove(&a);
        let mut after = before.clone();
        let shape = after.tables.get_mut(&table).unwrap();
        shape.columns.shift_remove("a");
        shape.columns.get_mut("g").unwrap().value_source = ValueSource::Generated(Generated {
            expression: "b * 2".into(),
            stored: true,
        });
        let changes = vec![
            Change::Column(ColumnChange::DropColumn {
                uid: a,
                column: table.column("a"),
            }),
            Change::Row(RowChange::InsertRow {
                table: table.clone(),
                key_column: "id".into(),
                identity_key: false,
                key: pbps_model::RowKey::from("1"),
                row: pbps_model::Row::default(),
                defaults: Default::default(),
                types: Default::default(),
            }),
            Change::Column(ColumnChange::AlterColumnExpression {
                uid: g,
                column: table.column("g"),
                from: "a * 2".into(),
                to: "b * 2".into(),
            }),
        ];
        let needs_default_gone = defaulted;
        let expected = if needs_default_gone {
            vec![changes[2].clone(), changes[0].clone(), changes[1].clone()]
        } else {
            vec![changes[1].clone(), changes[2].clone(), changes[0].clone()]
        };
        let mut cs = ChangeSet {
            changes: changes.into_iter().map(PlannedChange::new).collect(),
        };
        let found = BTreeMap::from([(
            table.clone(),
            vec![pbps_pg::generated::Dependence {
                base: "a".into(),
                generated: "g".into(),
                base_required: false,
                filled_by_trigger: false,
            }],
        )]);
        let moved = crate::test_planning(&mut cs, |plan| {
            super::order_after_releases(
                plan,
                pbps_diff::Side {
                    schema: &before,
                    ids: &base_ids,
                },
                pbps_diff::Side {
                    schema: &after,
                    ids: &ids,
                },
                &found,
                &pbps_pg::Postgres::new(),
                &pbps_model::ModuleDeps::new(),
            )
        })
        .unwrap();
        assert_eq!(moved, if needs_default_gone { 2 } else { 1 });
        assert_eq!(
            cs.changes
                .iter()
                .map(|p| p.change.clone())
                .collect::<Vec<_>>(),
            expected
        );
        use pbps_model::operation::{Operations, PlanOwners, Snapshot};
        let violations = |changes: &ChangeSet| {
            let names = pbps_model::plan_names::PlanNames::of(&changes.changes, &ids).unwrap();
            let owners = PlanOwners::new(names, &base_ids, &ids);
            let operations = Operations::of_plan(&changes.changes);
            let base = Snapshot {
                schema: &before,
                ids: &base_ids,
            };
            let end = Snapshot {
                schema: &after,
                ids: &ids,
            };
            let effects = pbps_diff::order::analyse(
                &operations,
                &owners,
                base,
                end,
                &pbps_pg::Postgres::new(),
            )
            .expect("read the analysis baseline");
            pbps_diff::order::verify(
                operations.as_slice(),
                effects.effects().expect("read every step"),
                &pbps_diff::order::Baseline::of(base, &owners).expect("read the test baseline"),
                &pbps_model::ModuleDeps::new(),
            )
        };
        assert!(violations(&cs).is_empty(), "{:?}", violations(&cs));
    }
}

// A test rendering: any other kind of change is a failure.
#[allow(clippy::wildcard_enum_match_arm)]
#[test]
fn a_released_input_is_retyped_or_dropped_after_its_release() {
    use pbps_model::ColumnChange;
    use pbps_model::ModuleChange;
    use pbps_model::RowChange;
    use pbps_model::{Change, ColumnRef, PlannedChange};
    let t: TableName = "app.t".parse().unwrap();
    let col = |name: &str| ColumnRef::new(t.clone(), name);
    let uid = |u: &str| -> pbps_model::Uid { u.parse().unwrap() };
    let drop = |name: &str| {
        Change::Column(ColumnChange::DropColumn {
            uid: uid("c_aaaaaa"),
            column: col(name),
        })
    };
    let retype = |name: &str| {
        Change::Column(ColumnChange::AlterColumnType {
            uid: uid(if matches!(name, "a" | "x") {
                "c_bbbbbb"
            } else {
                "c_ffffff"
            }),
            column: col(name),
            from: "integer".parse().unwrap(),
            to: "bigint".parse().unwrap(),
            from_nullable: true,
            to_nullable: true,
            through_external_partitions: false,
            from_collation: None,
            to_collation: None,
            using: None,
        })
    };
    let recompute = |to: &str| {
        Change::Column(ColumnChange::AlterColumnExpression {
            uid: uid("c_dddddd"),
            column: col("g"),
            from: "(a * 2)".into(),
            to: to.into(),
        })
    };
    let plan = |c: Vec<Change>| ChangeSet {
        changes: c.into_iter().map(PlannedChange::new).collect(),
    };
    let reads_a = BTreeMap::from([(
        t.clone(),
        vec![pbps_pg::generated::Dependence {
            base: "a".into(),
            generated: "g".into(),
            base_required: false,
            filled_by_trigger: false,
        }],
    )]);
    let kinds = |cs: &ChangeSet| -> Vec<&'static str> {
        cs.changes
            .iter()
            .map(|p| match &p.change {
                Change::Column(ColumnChange::DropColumn { .. }) => "drop",
                Change::Column(ColumnChange::AlterColumnType { .. }) => "retype",
                Change::Column(ColumnChange::AlterColumnExpression { .. }) => "expression",
                Change::Column(ColumnChange::AddColumn { .. }) => "add",
                Change::Column(ColumnChange::AlterColumnDefault { .. }) => "default",
                Change::Column(ColumnChange::RenameColumn { .. }) => "rename",
                Change::Row(RowChange::UpdateRow { .. }) => "update",
                other => panic!("unexpected {other:?}"),
            })
            .collect()
    };

    for first in [drop("a"), retype("a")] {
        let mut cs = plan(vec![first, recompute("b * 2")]);
        assert_eq!(order_after_releases(&mut cs, &reads_a), Ok(1));
        assert_eq!(kinds(&cs)[0], "expression", "{:?}", kinds(&cs));
    }
    // A retype takes the default written for its new type along, in
    // order; a default of another column stays.
    let set_default = |u: &str, name: &str| {
        Change::Column(ColumnChange::AlterColumnDefault {
            uid: uid(u),
            column: col(name),
            from: None,
            to: Some("5000000000".into()),
        })
    };
    let mut cs = plan(vec![
        retype("a"),
        set_default("c_bbbbbb", "a"),
        set_default("c_ffffff", "b"),
        recompute("b * 2"),
    ]);
    assert_eq!(order_after_releases(&mut cs, &reads_a), Ok(2));
    assert_eq!(
        kinds(&cs),
        ["default", "expression", "retype", "default"],
        "{:?}",
        cs.changes
    );
    // Settled again under the same facts, the plan does not change
    // (#1956).
    let settled = cs.clone();
    assert_eq!(order_after_releases(&mut cs, &reads_a), Ok(0));
    assert_eq!(cs, settled);
    assert!(matches!(&cs.changes[3].change,
        Change::Column(ColumnChange::AlterColumnDefault { column, .. }) if column.name == "a".into()));
    // Released, the check has nothing left to refuse; unreleased, it
    // does.
    let mut cs = plan(vec![retype("a"), recompute("b * 2")]);
    assert_eq!(unreleased(&cs, &reads_a).len(), 1);
    order_after_releases(&mut cs, &reads_a).unwrap();
    assert!(unreleased(&cs, &reads_a).is_empty());
    // The input renamed to `x` in the same plan, and the new text naming
    // `x`: it still reads the column, whatever the catalog calls it.
    let rename = |from: &str, to: &str| {
        Change::Column(ColumnChange::RenameColumn {
            uid: uid(if from == "a" { "c_bbbbbb" } else { "c_cccccc" }),
            table: t.clone(),
            from: from.into(),
            to: to.into(),
            table_was: None,
        })
    };
    let mut cs = plan(vec![rename("a", "x"), retype("x"), recompute("x * 2")]);
    assert_eq!(order_after_releases(&mut cs, &reads_a), Ok(0));
    assert_eq!(unreleased(&cs, &reads_a).len(), 1);
    // The generated column dropped while another column is renamed into
    // its name: the drop still names the catalog's `g`, which releases
    // its input.
    let cs = plan(vec![drop("g"), rename("c", "g"), retype("a")]);
    assert!(
        unreleased(&cs, &reads_a).is_empty(),
        "{:?}",
        unreleased(&cs, &reads_a)
    );
    // Another generated column starting to read `a`, sorted ahead of the
    // release: it follows the retype, or the retype is refused once it
    // reads `a`.
    let start_reading = Change::Column(ColumnChange::AlterColumnExpression {
        uid: uid("c_gggggg"),
        column: col("h"),
        from: "b".into(),
        to: "a + 1".into(),
    });
    let mut cs = plan(vec![retype("a"), start_reading, recompute("b * 2")]);
    assert_eq!(order_after_releases(&mut cs, &reads_a), Ok(2));
    assert!(
        matches!(&cs.changes[0].change, Change::Column(ColumnChange::AlterColumnExpression { column, .. }) if column.name == "g".into())
            && matches!(
                cs.changes[1].change,
                Change::Column(ColumnChange::AlterColumnType { .. })
            )
            && matches!(&cs.changes[2].change, Change::Column(ColumnChange::AlterColumnExpression { column, .. }) if column.name == "h".into()),
        "{:?}",
        cs.changes
    );
    // Two generated columns swapping retyped inputs: `g` releases `a` and
    // starts reading `b`, `h` releases `b` and starts reading `a`. Each
    // must follow one retype and precede the other; no order exists, and
    // the pass refuses rather than loop.
    let reads_both = BTreeMap::from([(
        t.clone(),
        vec![
            pbps_pg::generated::Dependence {
                generated: "g".into(),
                base: "a".into(),
                base_required: false,
                filled_by_trigger: false,
            },
            pbps_pg::generated::Dependence {
                generated: "h".into(),
                base: "b".into(),
                base_required: false,
                filled_by_trigger: false,
            },
        ],
    )]);
    let swap = |g: &str, to: &str| {
        Change::Column(ColumnChange::AlterColumnExpression {
            uid: uid(if g == "g" { "c_gggggg" } else { "c_hhhhhh" }),
            column: col(g),
            from: String::new(),
            to: to.into(),
        })
    };
    let mut cs = plan(vec![
        retype("a"),
        retype("b"),
        swap("g", "b * 2"),
        swap("h", "a * 2"),
    ]);
    let refusal = order_after_releases(&mut cs, &reads_both).unwrap_err();
    assert!(
        refusal.contains("cannot be retyped in this plan"),
        "{refusal}"
    );
    // A chain is no cycle: `g` releases `a` and starts reading `b`, which
    // nothing generated reads. `a`'s retype follows `g`, `b`'s precedes it.
    let mut cs = plan(vec![retype("a"), retype("b"), swap("g", "b * 2")]);
    assert_eq!(order_after_releases(&mut cs, &reads_a), Ok(1));
    // A row writing `a` that runs before the release, as it does when the
    // release follows a function create: the retype cannot both follow the
    // release and precede the row, so the plan is refused by name.
    let update = |column: &str| {
        Change::Row(RowChange::UpdateRow {
            table: t.clone(),
            key_column: "id".into(),
            key: pbps_model::RowKey::from("1"),
            columns: BTreeMap::from([(
                column.into(),
                (
                    pbps_model::Cell::Value(pbps_model::Value::Int(1)),
                    pbps_model::Cell::Value(pbps_model::Value::Int(2)),
                ),
            )]),
            unchanged: BTreeMap::new(),
            types: BTreeMap::new(),
            after_types: BTreeMap::new(),
            key_type: None,
        })
    };
    let mut cs = plan(vec![retype("a"), update("a"), recompute("b * 2")]);
    let refusal = order_after_releases(&mut cs, &reads_a).unwrap_err();
    assert!(refusal.contains("may need the new type"), "{refusal}");
    // A drop moved past a row inserted into its table, as it is when the
    // release follows a function create: a `NOT NULL` input with no
    // default refuses the row while it stands. The row follows the
    // release and drop through an edge now (#2174).
    let insert = |table: &TableName| {
        Change::Row(RowChange::InsertRow {
            table: table.clone(),
            key_column: "id".into(),
            identity_key: false,
            key: pbps_model::RowKey::from("1"),
            row: pbps_model::Row::default(),
            defaults: BTreeMap::new(),
            types: BTreeMap::new(),
        })
    };
    let requires_a = BTreeMap::from([(
        t.clone(),
        vec![pbps_pg::generated::Dependence {
            base: "a".into(),
            generated: "g".into(),
            base_required: true,
            filled_by_trigger: false,
        }],
    )]);
    let mut cs = plan(vec![drop("a"), insert(&t), recompute("b * 2")]);
    assert_eq!(order_after_releases(&mut cs, &requires_a), Ok(2));
    assert!(matches!(
        cs.changes[0].change,
        Change::Column(ColumnChange::AlterColumnExpression { .. })
    ));
    assert!(matches!(
        cs.changes[1].change,
        Change::Column(ColumnChange::DropColumn { .. })
    ));
    assert!(matches!(
        cs.changes[2].change,
        Change::Row(RowChange::InsertRow { .. })
    ));
    // Negatives: a nullable input without a default lets the row in,
    // another table is no concern of the column, and an insert after the
    // release is never passed.
    let mut cs = plan(vec![drop("a"), insert(&t), recompute("b * 2")]);
    assert_eq!(order_after_releases(&mut cs, &reads_a), Ok(1));
    let other: TableName = "app.other".parse().unwrap();
    let mut cs = plan(vec![drop("a"), insert(&other), recompute("b * 2")]);
    assert_eq!(order_after_releases(&mut cs, &requires_a), Ok(1));
    let mut cs = plan(vec![drop("a"), recompute("b * 2"), insert(&t)]);
    assert_eq!(order_after_releases(&mut cs, &requires_a), Ok(1));
    // An input a trigger on the table may fill passes the row, unless
    // the plan drops or rewrites a trigger there: the one that would
    // fill it may be gone when the row is written, so it counts as
    // required (#2178). A trigger on another table changes nothing.
    let filled_a = BTreeMap::from([(
        t.clone(),
        vec![pbps_pg::generated::Dependence {
            base: "a".into(),
            generated: "g".into(),
            base_required: false,
            filled_by_trigger: true,
        }],
    )]);
    let trigger_on = |table: &str| pbps_model::ModuleId::Trigger {
        on: table.parse().unwrap(),
        name: "fill".into(),
    };
    let drop_trigger = |table: &str| {
        Change::Module(ModuleChange::DropModule {
            id: trigger_on(table),
            kind: pbps_model::ModuleKind::Trigger,
        })
    };
    let mut cs = plan(vec![drop("a"), insert(&t), recompute("b * 2")]);
    assert_eq!(order_after_releases(&mut cs, &filled_a), Ok(1));
    let alter_trigger = || {
        Change::Module(ModuleChange::AlterModule {
            id: trigger_on("app.t"),
            module: Box::new(pbps_model::Module {
                kind: pbps_model::ModuleKind::Trigger,
                description: None,
                definition: "BEFORE INSERT ON app.t FOR EACH ROW EXECUTE FUNCTION app.f()".into(),
                options: Default::default(),
            }),
            edit: pbps_model::ModuleEdit::Rebuild,
            restate: Default::default(),
        })
    };
    for change in [drop_trigger("app.t"), alter_trigger()] {
        let mut cs = plan(vec![change, drop("a"), insert(&t), recompute("b * 2")]);
        assert_eq!(order_after_releases(&mut cs, &filled_a), Ok(2));
        assert!(matches!(
            cs.changes[2].change,
            Change::Column(ColumnChange::DropColumn { .. })
        ));
        assert!(matches!(
            cs.changes[3].change,
            Change::Row(RowChange::InsertRow { .. })
        ));
    }
    // A trigger rewritten after the row still stands when the row is
    // written, as the differ puts a module change after the rows.
    let mut cs = plan(vec![
        drop("a"),
        insert(&t),
        alter_trigger(),
        recompute("b * 2"),
    ]);
    assert_eq!(order_after_releases(&mut cs, &filled_a), Ok(1));
    let mut cs = plan(vec![
        drop_trigger("app.other"),
        drop("a"),
        insert(&t),
        recompute("b * 2"),
    ]);
    assert_eq!(order_after_releases(&mut cs, &filled_a), Ok(1));
    // So does any row in between, of another column as much, and a
    // module; a moved drop of another input does not hold it back.
    let mut cs = plan(vec![retype("a"), update("b"), recompute("b * 2")]);
    assert!(order_after_releases(&mut cs, &reads_a).is_err());
    let mut cs = plan(vec![
        retype("a"),
        set_default("c_ffffff", "b"),
        drop("c"),
        recompute("b * 2"),
    ]);
    assert_eq!(order_after_releases(&mut cs, &reads_a), Ok(1));
    // The new text may still read `a`: nothing moves, and the check
    // refuses it.
    let mut cs = plan(vec![drop("a"), recompute("a + b")]);
    assert_eq!(order_after_releases(&mut cs, &reads_a), Ok(0));
    assert_eq!(kinds(&cs), ["drop", "expression"]);
    // A column no generated column reads stays where it was.
    let mut cs = plan(vec![drop("c"), recompute("b * 2")]);
    assert_eq!(order_after_releases(&mut cs, &reads_a), Ok(0));
    // A new column taking the name between the drop and the release.
    let mut cs = plan(vec![
        drop("a"),
        Change::Column(ColumnChange::AddColumn {
            uid: uid("c_eeeeee"),
            table: t.clone(),
            name: "a".into(),
            column: Box::new(pbps_model::Column::new("text".parse().unwrap())),
        }),
        recompute("b * 2"),
    ]);
    let refusal = order_after_releases(&mut cs, &reads_a).unwrap_err();
    assert!(refusal.contains("in a plan of its own first"), "{refusal}");
    // A new reader sorted ahead of the retype it has to follow: held
    // back until the retype has run, which itself waits for its release
    // (DEC-1391.1).
    let reader = || {
        Change::Column(ColumnChange::AlterColumnExpression {
            uid: uid("c_gggggg"),
            column: col("h"),
            from: "b".into(),
            to: "a + 1".into(),
        })
    };
    let mut cs = plan(vec![reader(), retype("a"), recompute("b * 2")]);
    assert_eq!(order_after_releases(&mut cs, &reads_a), Ok(2));
    assert!(
        matches!(&cs.changes[0].change, Change::Column(ColumnChange::AlterColumnExpression { column, .. }) if column.name == "g".into())
            && matches!(
                cs.changes[1].change,
                Change::Column(ColumnChange::AlterColumnType { .. })
            )
            && matches!(&cs.changes[2].change, Change::Column(ColumnChange::AlterColumnExpression { column, .. }) if column.name == "h".into()),
        "{:?}",
        cs.changes
    );
    // #1391: a new reader of a dropped input has no order: once it reads
    // the column the drop is refused, and before that its text names a
    // column that is gone. Refused by name, whatever the order.
    for changes in [
        vec![drop("a"), reader(), recompute("b * 2")],
        vec![reader(), drop("a"), recompute("b * 2")],
    ] {
        let mut cs = plan(changes);
        let refusal = order_after_releases(&mut cs, &reads_a).unwrap_err();
        assert!(refusal.contains("new expression of app.t.h"), "{refusal}");
    }
    // Unless the plan gives the name to a new column, which is what the
    // new text then reads.
    let mut cs = plan(vec![
        drop("a"),
        Change::Column(ColumnChange::AddColumn {
            uid: uid("c_eeeeee"),
            table: t.clone(),
            name: "a".into(),
            column: Box::new(pbps_model::Column::new("text".parse().unwrap())),
        }),
        reader(),
    ]);
    assert_eq!(order_after_releases(&mut cs, &BTreeMap::new()), Ok(0));
    // #1425: a generated column the plan adds reads its input from the
    // moment it exists, so one reading a dropped column has no order
    // either; the differ would run the drop first and the `ADD COLUMN`
    // would fail. Unless the name goes to a new column it reads instead.
    let generated_h = |expression: &str| {
        Change::Column(ColumnChange::AddColumn {
            uid: uid("c_hhhhhh"),
            table: t.clone(),
            name: "h".into(),
            column: Box::new(pbps_model::Column {
                value_source: pbps_model::ValueSource::Generated(pbps_model::Generated {
                    expression: expression.into(),
                    stored: true,
                }),
                ..pbps_model::Column::new("integer".parse().unwrap())
            }),
        })
    };
    let mut cs = plan(vec![drop("a"), generated_h("a + 1")]);
    let refusal = order_after_releases(&mut cs, &BTreeMap::new()).unwrap_err();
    assert!(
        refusal.contains("the expression of the new app.t.h"),
        "{refusal}"
    );
    let mut cs = plan(vec![drop("a"), generated_h("b + 1")]);
    assert_eq!(order_after_releases(&mut cs, &BTreeMap::new()), Ok(0));
    let mut cs = plan(vec![
        drop("a"),
        Change::Column(ColumnChange::AddColumn {
            uid: uid("c_eeeeee"),
            table: t.clone(),
            name: "a".into(),
            column: Box::new(pbps_model::Column::new("integer".parse().unwrap())),
        }),
        generated_h("a + 1"),
    ]);
    assert_eq!(order_after_releases(&mut cs, &BTreeMap::new()), Ok(0));
    // `a` renamed to `x` and retyped, and a new column taking the name
    // `a`: `h`'s new text naming `a` reads the new column, not `x`, so it
    // need not follow `x`'s retype. `g` moves from `a` to `b` and `h` from
    // `b` to the new `a`, with `b` retyped too: `h`, `b`'s retype, `g`,
    // then `x`'s retype (review of #1424).
    let reads_a_and_b = BTreeMap::from([(
        t.clone(),
        vec![
            pbps_pg::generated::Dependence {
                generated: "g".into(),
                base: "a".into(),
                base_required: false,
                filled_by_trigger: false,
            },
            pbps_pg::generated::Dependence {
                generated: "h".into(),
                base: "b".into(),
                base_required: false,
                filled_by_trigger: false,
            },
        ],
    )]);
    let mut cs = plan(vec![
        rename("a", "x"),
        Change::Column(ColumnChange::AddColumn {
            uid: uid("c_eeeeee"),
            table: t.clone(),
            name: "a".into(),
            column: Box::new(pbps_model::Column::new("integer".parse().unwrap())),
        }),
        retype("x"),
        retype("b"),
        swap("g", "b * 2"),
        swap("h", "a + 1"),
    ]);
    order_after_releases(&mut cs, &reads_a_and_b).unwrap();
    let at =
        |what: &dyn Fn(&Change) -> bool| cs.changes.iter().position(|p| what(&p.change)).unwrap();
    let retyped = |name: &'static str| move |c: &Change| matches!(c, Change::Column(ColumnChange::AlterColumnType { column, .. }) if column.name == name.into());
    let expression = |name: &'static str| move |c: &Change| matches!(c, Change::Column(ColumnChange::AlterColumnExpression { column, .. }) if column.name == name.into());
    assert!(
        at(&expression("h")) < at(&retyped("b"))
            && at(&retyped("b")) < at(&expression("g"))
            && at(&expression("g")) < at(&retyped("x")),
        "{:?}",
        cs.changes
    );
    // The same reuse when the released reader is the one moving to the
    // new column's name: `g` moves from the renamed `x` to the new `a`,
    // which releases `x`.
    let mut cs = plan(vec![
        rename("a", "x"),
        Change::Column(ColumnChange::AddColumn {
            uid: uid("c_eeeeee"),
            table: t.clone(),
            name: "a".into(),
            column: Box::new(pbps_model::Column::new("integer".parse().unwrap())),
        }),
        retype("x"),
        recompute("a * 2"),
    ]);
    assert_eq!(unreleased(&cs, &reads_a).len(), 1);
    assert_eq!(order_after_releases(&mut cs, &reads_a), Ok(1));
    assert!(unreleased(&cs, &reads_a).is_empty(), "{:?}", cs.changes);
}

/// #1956 review: the kept orders a released retype states are the
/// crossings that happen, not one per later change. Released before the
/// rows, it passes none and keeps none; released after them, it keeps
/// only the first, the one its refusal names.
#[test]
fn a_released_retype_keeps_only_the_changes_it_would_pass() {
    use pbps_model::ColumnChange;
    use pbps_model::RowChange;
    use pbps_model::{Change, ColumnRef, PlannedChange};
    let t: TableName = "app.t".parse().unwrap();
    let uid = |u: &str| -> pbps_model::Uid { u.parse().unwrap() };
    let retype = PlannedChange::new(Change::Column(ColumnChange::AlterColumnType {
        uid: uid("c_bbbbbb"),
        column: ColumnRef::new(t.clone(), "a"),
        from: "integer".parse().unwrap(),
        to: "bigint".parse().unwrap(),
        from_nullable: true,
        to_nullable: true,
        through_external_partitions: false,
        from_collation: None,
        to_collation: None,
        using: None,
    }));
    let release = PlannedChange::new(Change::Column(ColumnChange::AlterColumnExpression {
        uid: uid("c_dddddd"),
        column: ColumnRef::new(t.clone(), "g"),
        from: "(a * 2)".into(),
        to: "b * 2".into(),
    }));
    let update = |key: usize| {
        PlannedChange::new(Change::Row(RowChange::UpdateRow {
            table: t.clone(),
            key_column: "id".into(),
            key: pbps_model::RowKey::from(key.to_string().as_str()),
            columns: BTreeMap::from([(
                "b".into(),
                (
                    pbps_model::Cell::Value(pbps_model::Value::Int(1)),
                    pbps_model::Cell::Value(pbps_model::Value::Int(2)),
                ),
            )]),
            unchanged: BTreeMap::new(),
            types: BTreeMap::new(),
            after_types: BTreeMap::new(),
            key_type: None,
        }))
    };
    let rows = 200;
    let kept = |changes: Vec<PlannedChange>, held: usize, reach: usize| {
        let cs = ChangeSet { changes };
        let ids = crate::plan_fixture::ids(&cs);
        let names = pbps_model::plan_names::PlanNames::of(&cs.changes, &ids).unwrap();
        let mut schedule = pbps_diff::order::Schedule::new(cs.changes.len());
        keep_ahead(
            &mut schedule,
            &cs,
            &names,
            &BTreeMap::new(),
            &mut std::collections::BTreeSet::new(),
            held,
            reach,
        );
        schedule.kept_orders().to_vec()
    };
    // Released first: the retype waits for nothing after it.
    let mut early = vec![release.clone(), retype.clone()];
    early.extend((0..rows).map(update));
    assert_eq!(kept(early, 1, 1), []);
    // Released after every row: one kept order, the first row's.
    let mut late = vec![retype];
    late.extend((0..rows).map(update));
    late.push(release);
    let late = kept(late, 0, rows + 1);
    assert_eq!(late.len(), 1, "{late:?}");
    assert_eq!((late[0].before, late[0].after), (0, 1));
    assert!(
        late[0].refusal.contains("may need the new type"),
        "{late:?}"
    );
}

/// The same pass over a plan whose names move: the edges speak the catalog's.
mod plan_name_tests {
    use super::super::*;
    fn order_after_releases(
        changes: &mut ChangeSet,
        ids: &pbps_model::IdsFile,
        dependences: &BTreeMap<TableName, Vec<pbps_pg::generated::Dependence>>,
    ) -> Result<usize, String> {
        crate::test_planning(changes, |plan| {
            // These name-only fixtures never enter the carried-row graph.
            let schema = pbps_model::Schema::default();
            super::super::order_after_releases(
                plan,
                pbps_diff::Side {
                    schema: &schema,
                    ids,
                },
                pbps_diff::Side {
                    schema: &schema,
                    ids,
                },
                dependences,
                &pbps_pg::Postgres::new(),
                &pbps_model::ModuleDeps::new(),
            )
        })
    }

    use pbps_model::{Change, ColumnChange, PlannedChange};

    #[test]
    fn a_generated_readers_release_survives_table_and_column_rename_chains() {
        let (mut changes, mut ids) = crate::plan_fixture::chain();
        let table = TableName::new("app", "final_table");
        let generated: pbps_model::Uid = "c_bbbbbb".parse().unwrap();
        ids.columns.insert(generated.clone(), table.column("g"));
        changes.changes.extend([
            PlannedChange::new(Change::Column(ColumnChange::AlterColumnType {
                uid: "c_aaaaaa".parse().unwrap(),
                column: table.column("final_column"),
                from: "integer".parse().unwrap(),
                to: "bigint".parse().unwrap(),
                from_nullable: true,
                to_nullable: true,
                through_external_partitions: false,
                from_collation: None,
                to_collation: None,
                using: None,
            })),
            PlannedChange::new(Change::Column(ColumnChange::AlterColumnExpression {
                uid: generated,
                column: table.column("g"),
                from: "final_column * 2".into(),
                to: "0".into(),
            })),
        ]);
        let reads = BTreeMap::from([(
            TableName::new("app", "original_table"),
            vec![pbps_pg::generated::Dependence {
                base: "original_column".into(),
                generated: "g".into(),
                base_required: false,
                filled_by_trigger: false,
            }],
        )]);
        assert_eq!(
            order_after_releases(&mut changes.clone(), &ids, &BTreeMap::new()),
            Ok(0)
        );
        assert_eq!(order_after_releases(&mut changes, &ids, &reads), Ok(1));
        assert!(matches!(
            changes.changes[4].change,
            Change::Column(ColumnChange::AlterColumnExpression { .. })
        ));
    }
}
