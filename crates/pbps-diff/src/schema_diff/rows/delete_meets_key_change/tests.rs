use super::*;
use crate::identity::Context;
use pbps_dialect::MinimalDialect;
use pbps_model::{
    Collation, Column, DataMode, ForeignKey, Intent, PartitionBound, PartitionBy, PartitionOf,
    PrimaryKey, Row, RowKey, Table, TableData,
};

fn table_name(name: &str) -> TableName {
    name.parse().unwrap()
}

fn column(ty: &str) -> Column {
    Column::new(ty.parse().unwrap())
}

fn table(columns: &[(&str, &str)]) -> Table {
    Table {
        columns: columns
            .iter()
            .map(|(name, ty)| (ColumnName::from(*name), column(ty)))
            .collect(),
        ..Default::default()
    }
}

/// A lookup table keyed by `code`, holding `rows`.
fn lookup(rows: &[&str]) -> Table {
    let mut t = table(&[("code", "varchar(20)")]);
    t.columns
        .get_mut(&ColumnName::from("code"))
        .unwrap()
        .nullable = false;
    t.primary_key = Some(PrimaryKey {
        name: None,
        columns: vec!["code".into()],
        storage_parameters: Default::default(),
        filegroup: None,
    });
    t.data = Some(TableData {
        mode: DataMode::Exact,
        rows: rows
            .iter()
            .map(|key| (RowKey::from(*key), Row::default()))
            .collect(),
    });
    t
}

fn key(column: &str, into: &str) -> ForeignKey {
    ForeignKey {
        columns: vec![column.into()],
        references_table: table_name(into),
        references_columns: vec!["code".into()],
        on_delete: Default::default(),
        on_update: Default::default(),
    }
}

/// `dbo.ticket` references `dbo.status`; `dbo.other` references `dbo.kind`, and
/// reaches nothing a delete from `dbo.status` meets.
fn world() -> Schema {
    let mut s = Schema::default();
    let mut ticket = table(&[("id", "int"), ("status", "varchar(20)"), ("note", "int")]);
    ticket
        .foreign_keys
        .insert("fk_status".into(), key("status", "dbo.status"));
    let mut other = table(&[("id", "int"), ("kind", "varchar(20)")]);
    other
        .foreign_keys
        .insert("fk_kind".into(), key("kind", "dbo.kind"));
    s.tables
        .insert(table_name("dbo.status"), lookup(&["closed", "open"]));
    s.tables.insert(table_name("dbo.kind"), lookup(&["a"]));
    s.tables.insert(table_name("dbo.ticket"), ticket);
    s.tables.insert(table_name("dbo.other"), other);
    s
}

fn without_closed(mut s: Schema) -> Schema {
    s.tables
        .get_mut(&table_name("dbo.status"))
        .unwrap()
        .data
        .as_mut()
        .unwrap()
        .rows
        .remove(&RowKey::from("closed"));
    s
}

fn at<'a>(s: &'a mut Schema, name: &str) -> &'a mut Table {
    s.tables.get_mut(&table_name(name)).unwrap()
}

fn col<'a>(s: &'a mut Schema, table: &str, column: &str) -> &'a mut Column {
    at(s, table)
        .columns
        .get_mut(&ColumnName::from(column))
        .unwrap()
}

fn planned(
    base: &Schema,
    declared: &Schema,
    intents: &[Intent],
) -> Result<crate::order::DiffPlan, Vec<DiffError>> {
    let ctx = Context {
        operator: "test".into(),
        today: "2026-12-13".into(),
    };
    let base_ids = crate::resolve(base, &Default::default(), &[], &ctx)
        .unwrap()
        .ids;
    let declared_ids = crate::resolve(declared, &base_ids, intents, &ctx)
        .unwrap()
        .ids;
    crate::diff(
        Side {
            schema: base,
            ids: &base_ids,
        },
        Side {
            schema: declared,
            ids: &declared_ids,
        },
        &MinimalDialect,
        &Default::default(),
    )
}

/// The one refusal's words, which name the deleted table and the remedy.
fn refused(base: &Schema, declared: &Schema, intents: &[Intent], deleted: &str) -> String {
    let errors = planned(base, declared, intents).expect_err("the plan must be refused");
    let [error @ DiffError::DeleteBesideReferenceChange { table, .. }] = errors.as_slice() else {
        panic!("{errors:?}");
    };
    assert_eq!(table, &table_name(deleted));
    let said = error.to_string();
    assert!(
        said.contains("in a plan of its own first") && said.contains("DEC-3439.1"),
        "{said}"
    );
    said
}

/// Both halves of each case: the change beside the delete is refused, and the
/// same change with no delete is planned.
fn refused_only_beside_the_delete(base: &Schema, changed: Schema, named: &str) {
    let said = refused(base, &without_closed(changed.clone()), &[], "dbo.status");
    assert!(said.contains(named), "{named}: {said}");
    planned(base, &changed, &[]).unwrap_or_else(|e| panic!("{named} alone: {e:?}"));
}

#[test]
fn a_delete_with_no_other_change_is_planned() {
    let plan = planned(&world(), &without_closed(world()), &[]).unwrap();
    assert!(
        plan.changes
            .iter()
            .any(|p| matches!(p.change, Change::Row(RowChange::DeleteRow { .. }))),
        "{:?}",
        plan.changes
    );
}

#[test]
fn a_key_added_dropped_or_restated_into_the_table_is_refused_beside_its_delete() {
    let mut without = world();
    at(&mut without, "dbo.ticket").foreign_keys.clear();
    // Added: the base holds no key into the table.
    refused_only_beside_the_delete(&without, world(), "adds foreign key fk_status");
    // Dropped.
    refused_only_beside_the_delete(&world(), without, "drops foreign key fk_status");
    // Restated, which is a drop and an add.
    let mut cascading = world();
    at(&mut cascading, "dbo.ticket")
        .foreign_keys
        .get_mut(&pbps_model::ObjectLocalName::from("fk_status"))
        .unwrap()
        .on_delete = pbps_model::ReferentialAction::Cascade;
    refused_only_beside_the_delete(&world(), cascading, "adds foreign key fk_status");
}

#[test]
fn a_change_to_a_referencing_column_is_refused_beside_the_delete() {
    let mut retyped = world();
    col(&mut retyped, "dbo.ticket", "status").ty = "varchar(40)".parse().unwrap();
    refused_only_beside_the_delete(&world(), retyped, "retypes column dbo.ticket.status");

    let mut recollated = world();
    col(&mut recollated, "dbo.ticket", "status").collation = Some(Collation::new("other"));
    refused_only_beside_the_delete(&world(), recollated, "retypes column dbo.ticket.status");

    let mut defaulted = world();
    col(&mut defaulted, "dbo.ticket", "status").value_source =
        ValueSource::Default("'open'".into());
    refused_only_beside_the_delete(
        &world(),
        defaulted,
        "gives column dbo.ticket.status a new default",
    );
}

/// A renamed column is the same column, followed by its identity.
#[test]
fn a_renamed_referencing_column_is_refused_beside_the_delete() {
    let mut renamed = world();
    let ticket = at(&mut renamed, "dbo.ticket");
    ticket.columns = ticket
        .columns
        .iter()
        .map(|(name, c)| {
            let name = if name.raw() == "status" {
                ColumnName::from("state")
            } else {
                name.clone()
            };
            (name, c.clone())
        })
        .collect();
    ticket
        .foreign_keys
        .insert("fk_status".into(), key("state", "dbo.status"));
    let intents = [Intent::RenameColumn {
        table: table_name("dbo.ticket"),
        from: "status".into(),
        to: "state".into(),
    }];
    let said = refused(
        &world(),
        &without_closed(renamed.clone()),
        &intents,
        "dbo.status",
    );
    assert!(
        said.contains("renames column dbo.ticket.status to state"),
        "{said}"
    );
    planned(&world(), &renamed, &intents).unwrap();
}

/// The deleted table and the referencing table under new names: the key is
/// still one into the table the rows leave.
#[test]
fn renamed_tables_are_followed_by_identity() {
    let mut renamed = world();
    let status = renamed.tables.remove(&table_name("dbo.status")).unwrap();
    renamed.tables.insert(table_name("dbo.state"), status);
    let mut ticket = renamed.tables.remove(&table_name("dbo.ticket")).unwrap();
    ticket.foreign_keys.clear();
    renamed.tables.insert(table_name("dbo.issue"), ticket);
    let mut deleted = renamed.clone();
    at(&mut deleted, "dbo.state")
        .data
        .as_mut()
        .unwrap()
        .rows
        .remove(&RowKey::from("closed"));
    let intents = [
        Intent::RenameTable {
            from: table_name("dbo.status"),
            to: table_name("dbo.state"),
        },
        Intent::RenameTable {
            from: table_name("dbo.ticket"),
            to: table_name("dbo.issue"),
        },
    ];
    let said = refused(&world(), &deleted, &intents, "dbo.state");
    assert!(
        said.contains("drops foreign key fk_status on dbo.issue"),
        "{said}"
    );
    // The renames alone leave the references as they were.
    let mut kept = deleted;
    at(&mut kept, "dbo.issue")
        .foreign_keys
        .insert("fk_status".into(), key("status", "dbo.state"));
    planned(&world(), &kept, &intents).unwrap();
}

#[test]
fn changes_that_reach_no_row_of_the_table_are_planned_beside_its_delete() {
    let mut unrelated = world();
    col(&mut unrelated, "dbo.ticket", "note").ty = "bigint".parse().unwrap();
    col(&mut unrelated, "dbo.other", "kind").ty = "varchar(40)".parse().unwrap();
    at(&mut unrelated, "dbo.other").foreign_keys.clear();
    planned(&world(), &without_closed(unrelated), &[]).unwrap();

    // A referencing column that only loses its default holds what it held.
    let mut defaulted = world();
    col(&mut defaulted, "dbo.ticket", "status").value_source =
        ValueSource::Default("'open'".into());
    planned(&defaulted, &without_closed(world()), &[]).unwrap();
}

/// `dbo.event`, partitioned by `ts`, holds a key into `into`; `dbo.event_1` is
/// its partition, or an ordinary table of the same shape when `apart`.
fn partitioned(into: &str, apart: bool) -> Schema {
    let mut s = world();
    let mut parent = table(&[("ts", "date"), ("status", "varchar(20)")]);
    parent
        .foreign_keys
        .insert("fk_event".into(), key("status", into));
    let child = if apart {
        parent.clone()
    } else {
        Table {
            partition_of: Some(PartitionOf {
                parent: table_name("dbo.event"),
                bound: PartitionBound::Default,
                columns: Default::default(),
            }),
            ..Default::default()
        }
    };
    parent.partition_by = Some(PartitionBy {
        external: false,
        columns: vec!["ts".into()],
        strategy: Default::default(),
    });
    s.tables.insert(table_name("dbo.event"), parent);
    s.tables.insert(table_name("dbo.event_1"), child);
    s
}

/// A partition moves with its parent's keys, so its own attach or detach is a
/// change to what references the rows.
#[test]
fn an_attach_or_detach_of_a_referencing_table_is_refused_beside_the_delete() {
    for (before, after, what) in [
        (false, true, "detaches partition dbo.event_1 from dbo.event"),
        (true, false, "attaches partition dbo.event_1 to dbo.event"),
    ] {
        let base = partitioned("dbo.status", before);
        let said = refused(
            &base,
            &without_closed(partitioned("dbo.status", after)),
            &[],
            "dbo.status",
        );
        assert!(said.contains(what), "{what}: {said}");
        planned(&base, &partitioned("dbo.status", after), &[])
            .unwrap_or_else(|e| panic!("{what} alone: {e:?}"));
        // The same move in a tree whose key reaches another table is planned
        // beside the delete.
        planned(
            &partitioned("dbo.kind", before),
            &without_closed(partitioned("dbo.kind", after)),
            &[],
        )
        .unwrap_or_else(|e| panic!("{what} elsewhere: {e:?}"));
    }
}

/// A resolver puts steps back on a plan the differ passed; a key it adds into
/// a table the plan deletes from is judged as the plan's own.
#[test]
fn a_key_a_resolver_puts_back_is_refused_beside_the_delete() {
    let base = world();
    let declared = without_closed(world());
    let plan = planned(&base, &declared, &[]).unwrap();
    let ctx = Context {
        operator: "test".into(),
        today: "2026-12-13".into(),
    };
    let ids = crate::resolve(&base, &Default::default(), &[], &ctx)
        .unwrap()
        .ids;
    let side = |schema| Side { schema, ids: &ids };
    let back = |table: &str, name: &str, into: &str, column: &str| {
        [PlannedChange::new(Change::Constraint(
            ConstraintChange::AddForeignKey {
                table: table_name(table),
                name: name.into(),
                constraint: Box::new(key(column, into)),
            },
        ))]
    };
    let ask = |rebound: &[PlannedChange]| {
        refuse_deletes_beside_reference_changes(
            side(&base),
            side(&declared),
            &plan.changes,
            rebound,
        )
    };
    let said = ask(&back("dbo.ticket", "fk_status", "dbo.status", "status"));
    assert!(
        matches!(
            said.as_slice(),
            [DiffError::DeleteBesideReferenceChange { what, .. }]
                if what == &["adds foreign key fk_status on dbo.ticket"]
        ),
        "{said:?}"
    );
    assert_eq!(ask(&back("dbo.other", "fk_kind", "dbo.kind", "kind")), []);
}
