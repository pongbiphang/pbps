use super::*;
use crate::identity::Context;
use pbps_dialect::MinimalDialect;
use pbps_model::{
    Collation, Column, CommentTarget, DataMode, ForeignKey, Index, Intent, PartitionBound,
    PartitionBy, PartitionOf, PrimaryKey, Row, RowKey, Table, TableData, TypeRef, UidKind, Value,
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

/// A step by its operation and object, as the plan JSON names them. The CLI
/// passes the line its plan lists.
fn listed(p: &PlannedChange) -> String {
    let change = serde_json::to_value(&p.change).unwrap();
    ["op", "name", "column"]
        .iter()
        .filter_map(|key| change[key].as_str())
        .collect::<Vec<_>>()
        .join(" ")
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
    let before = Side {
        schema: base,
        ids: &base_ids,
    };
    let after = Side {
        schema: declared,
        ids: &declared_ids,
    };
    let plan = crate::diff(before, after, &MinimalDialect, &Default::default())?;
    // As both `plan` paths ask it, of the list they ended with.
    let refused =
        super::refuse_deletes_beside_reference_changes(before, after, &plan.changes, &[], &listed);
    if refused.is_empty() {
        Ok(plan)
    } else {
        Err(refused)
    }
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
        said.contains("in two plans, in whichever order both apply") && said.contains("DEC-3439.1"),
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

fn ids_of(schema: &Schema) -> pbps_model::IdsFile {
    let ctx = Context {
        operator: "test".into(),
        today: "2026-12-13".into(),
    };
    crate::resolve(schema, &Default::default(), &[], &ctx)
        .unwrap()
        .ids
}

/// What the refusal says of `change`, put after the steps of the delete's own
/// plan.
fn added(base: &Schema, declared: &Schema, change: Change) -> Vec<String> {
    let ids = ids_of(base);
    let side = |schema| Side { schema, ids: &ids };
    let mut plan = planned(base, declared, &[]).unwrap().changes.clone();
    plan.push(PlannedChange::new(change));
    refuse_deletes_beside_reference_changes(side(base), side(declared), &plan, &[], &listed)
        .into_iter()
        .flat_map(|error| {
            let DiffError::DeleteBesideReferenceChange { what, .. } = error else {
                panic!("{error:?}");
            };
            what
        })
        .collect()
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

/// Row changes are not the schema's: inserting and updating in the referencing
/// table is what moves its rows off the deleted one.
#[test]
fn rows_of_a_referencing_table_change_beside_the_delete() {
    let child = |rows: &[(&str, &str)]| {
        let mut s = world();
        let ticket = at(&mut s, "dbo.ticket");
        ticket.primary_key = lookup(&[]).primary_key;
        ticket.primary_key.as_mut().unwrap().columns = vec!["id".into()];
        ticket.data = Some(TableData {
            mode: DataMode::Exact,
            rows: rows
                .iter()
                .map(|(id, status)| {
                    let row =
                        Row([(ColumnName::from("status"), Value::Text((*status).into()))].into());
                    (RowKey::from(*id), row)
                })
                .collect(),
        });
        s
    };
    let plan = planned(
        &child(&[("1", "closed")]),
        &without_closed(child(&[("1", "open"), ("2", "open")])),
        &[],
    )
    .unwrap();
    let rows = plan
        .changes
        .iter()
        .filter(|p| matches!(p.change, Change::Row(_)))
        .count();
    assert_eq!(rows, 3, "{:?}", plan.changes);
}

#[test]
fn a_key_added_dropped_or_restated_into_the_table_is_refused_beside_its_delete() {
    let mut without = world();
    at(&mut without, "dbo.ticket").foreign_keys.clear();
    // Added: the base holds no key into the table.
    refused_only_beside_the_delete(
        &without,
        world(),
        "dbo.ticket: add_foreign_key fk_status (it is foreign key fk_status into dbo.status)",
    );
    // Dropped.
    refused_only_beside_the_delete(
        &world(),
        without,
        "dbo.ticket: drop_foreign_key fk_status (dbo.ticket holds foreign key fk_status into \
         dbo.status)",
    );
    // Restated, which is a drop and an add.
    let mut cascading = world();
    at(&mut cascading, "dbo.ticket")
        .foreign_keys
        .get_mut(&pbps_model::ObjectLocalName::from("fk_status"))
        .unwrap()
        .on_delete = pbps_model::ReferentialAction::Cascade;
    refused_only_beside_the_delete(&world(), cascading, "add_foreign_key fk_status");
}

#[test]
fn a_change_to_a_referencing_column_is_refused_beside_the_delete() {
    let what = "alter_column_type dbo.ticket.status";
    let mut retyped = world();
    col(&mut retyped, "dbo.ticket", "status").ty = "varchar(40)".parse().unwrap();
    refused_only_beside_the_delete(&world(), retyped, what);

    let mut recollated = world();
    col(&mut recollated, "dbo.ticket", "status").collation = Some(Collation::new("other"));
    refused_only_beside_the_delete(&world(), recollated, what);

    // A default set, changed or removed.
    let what = "alter_column_default dbo.ticket.status";
    let defaulted = |value: &str| {
        let mut s = world();
        col(&mut s, "dbo.ticket", "status").value_source = ValueSource::Default(value.into());
        s
    };
    refused_only_beside_the_delete(&world(), defaulted("'open'"), what);
    refused_only_beside_the_delete(&defaulted("'closed'"), defaulted("'open'"), what);
    refused_only_beside_the_delete(&defaulted("'open'"), world(), what);
}

/// The rule asks what a step acts on, not what it does, so it refuses steps that
/// move no reference.
#[test]
fn a_change_that_moves_no_reference_is_refused_beside_the_delete_too() {
    let mut indexed = world();
    at(&mut indexed, "dbo.ticket").indexes.insert(
        "ix_note".into(),
        Index {
            columns: vec![pbps_model::IndexColumn::column("note")],
            unique: false,
            include: Vec::new(),
            filter: None,
            method: Default::default(),
            storage_parameters: Default::default(),
            filegroup: None,
        },
    );
    refused_only_beside_the_delete(&world(), indexed, "dbo.ticket: add_index ix_note");

    // A column no key holds.
    let mut noted = world();
    col(&mut noted, "dbo.ticket", "note").ty = "bigint".parse().unwrap();
    refused_only_beside_the_delete(&world(), noted, "alter_column_type dbo.ticket.note");

    let mut grown = world();
    at(&mut grown, "dbo.ticket")
        .columns
        .insert("more".into(), column("int"));
    refused_only_beside_the_delete(&world(), grown, "dbo.ticket: add_column more");
}

fn indexed(mut s: Schema, count: usize) -> Schema {
    for n in 0..count {
        at(&mut s, "dbo.ticket").indexes.insert(
            format!("ix_{n}").as_str().into(),
            Index {
                columns: vec![pbps_model::IndexColumn::column("note")],
                unique: false,
                include: Vec::new(),
                filter: None,
                method: Default::default(),
                storage_parameters: Default::default(),
                filegroup: None,
            },
        );
    }
    s
}

/// The steps the one refusal of a delete beside `declared` names.
fn steps(declared: Schema, listed: &dyn Fn(&PlannedChange) -> String) -> Vec<String> {
    let base = world();
    let ids = ids_of(&base);
    let side = |schema| Side { schema, ids: &ids };
    let declared = without_closed(declared);
    let plan = crate::diff(
        side(&base),
        side(&declared),
        &MinimalDialect,
        &Default::default(),
    )
    .unwrap();
    let errors = refuse_deletes_beside_reference_changes(
        side(&base),
        side(&declared),
        &plan.changes,
        &[],
        listed,
    );
    let [DiffError::DeleteBesideReferenceChange { what, .. }] = errors.as_slice() else {
        panic!("{errors:?}");
    };
    what.clone()
}

/// A step is counted by being a step, not by how it reads.
#[test]
fn each_refused_step_is_named_once() {
    let why = "(dbo.ticket holds foreign key fk_status into dbo.status)";
    assert_eq!(
        steps(indexed(world(), 2), &listed),
        [
            format!("dbo.ticket: add_index ix_0 {why}"),
            format!("dbo.ticket: add_index ix_1 {why}"),
        ]
    );
    assert_eq!(steps(indexed(world(), 2), &|_| "same".into()).len(), 2);
}

#[test]
fn a_refusal_of_many_steps_counts_the_rest() {
    let all = steps(indexed(world(), 5), &listed);
    assert_eq!(all.len(), 5, "{all:?}");
    assert!(!all.iter().any(|step| step.contains("more")), "{all:?}");
    // Only what is shown is rendered.
    let rendered = std::cell::Cell::new(0);
    let capped = steps(indexed(world(), 7), &|p| {
        rendered.set(rendered.get() + 1);
        listed(p)
    });
    assert_eq!(capped.len(), 6, "{capped:?}");
    assert_eq!(capped[5], "and 2 more");
    assert_eq!(rendered.get(), 5);
}

/// The pairs a target that folds case gives for `names`.
fn folded(names: &[TableName]) -> Vec<(TableName, TableName)> {
    let fold = |n: &TableName| (n.schema.to_lowercase(), n.name.to_lowercase());
    let mut pairs = Vec::new();
    for (at, a) in names.iter().enumerate() {
        for b in &names[at + 1..] {
            if fold(a) == fold(b) {
                pairs.push((a.clone(), b.clone()));
            }
        }
    }
    pairs
}

/// The names asked about and, with what the target answers, the refused steps
/// of a delete beside `declared`.
fn asked_and_refused(
    base: &Schema,
    declared: Schema,
    answer: fn(&[TableName]) -> Vec<(TableName, TableName)>,
) -> (Vec<TableName>, Vec<String>) {
    let ids = ids_of(base);
    let side = |schema| Side { schema, ids: &ids };
    let declared = without_closed(declared);
    let plan = crate::diff(
        side(base),
        side(&declared),
        &MinimalDialect,
        &Default::default(),
    )
    .unwrap();
    let names = super::delete_refusal_names(side(base), side(&declared), &plan.changes);
    let what = refuse_deletes_beside_reference_changes(
        side(base),
        side(&declared),
        &plan.changes,
        &answer(&names),
        &listed,
    )
    .into_iter()
    .flat_map(|e| {
        let DiffError::DeleteBesideReferenceChange { what, .. } = e else {
            panic!("{e:?}");
        };
        what
    })
    .collect();
    (names, what)
}

/// `world` with `dbo.other` holding a second key that writes its parent as
/// `parent`, and an index on its column.
fn keyed_to(parent: TableName) -> Schema {
    let mut s = world();
    let other = at(&mut s, "dbo.other");
    let mut key = other.foreign_keys["fk_kind"].clone();
    key.references_table = parent;
    other.foreign_keys.insert("fk_late".into(), key);
    other.indexes.insert(
        "ix_kind".into(),
        Index {
            columns: vec![pbps_model::IndexColumn::column("kind")],
            unique: false,
            include: Vec::new(),
            filter: None,
            method: Default::default(),
            storage_parameters: Default::default(),
            filegroup: None,
        },
    );
    s
}

#[test]
fn a_key_that_spells_the_deleted_table_another_way_is_followed_where_the_target_folds_it() {
    let variant = TableName::new("dbo", "Status");
    // The key is added, so its table is in the family too.
    let (names, what) = asked_and_refused(&world(), keyed_to(variant.clone()), folded);
    assert!(names.contains(&variant), "{names:?}");
    assert!(
        names.contains(&TableName::new("dbo", "status")),
        "{names:?}"
    );
    assert!(
        what.iter().any(|step| step
            == "dbo.other: add_foreign_key fk_late (it is foreign key fk_late into dbo.status)"),
        "{what:?}"
    );
    assert!(
        what.iter()
            .any(|step| step.starts_with("dbo.other: add_index ix_kind (")),
        "{what:?}"
    );
    // The base schema's key is followed too: only it says the table held one.
    let (_, dropped) = asked_and_refused(&keyed_to(variant.clone()), world(), folded);
    assert!(
        dropped
            .iter()
            .any(|step| step.starts_with("dbo.other: drop_index ix_kind (")),
        "{dropped:?}"
    );
    // Told of no pair, the two spellings are two tables.
    let (_, apart) = asked_and_refused(&world(), keyed_to(variant), |_| Vec::new());
    assert!(apart.is_empty(), "{apart:?}");
}

#[test]
fn a_target_is_asked_only_when_a_key_writes_a_name_no_declared_table_has() {
    let (names, _) = asked_and_refused(&world(), world(), folded);
    assert!(names.is_empty(), "{names:?}");
    // No delete, nothing to ask, whatever the keys write.
    let base = world();
    let declared = keyed_to(TableName::new("dbo", "Status"));
    let ids = ids_of(&base);
    let side = |schema| Side { schema, ids: &ids };
    let names = super::delete_refusal_names(side(&base), side(&declared), &[]);
    assert!(names.is_empty(), "{names:?}");
}

/// A delete with no schema step beside it is none of the rule's business, so a
/// key to a table outside the project, which would otherwise be asked about, is
/// not.
#[test]
fn a_delete_with_no_schema_step_asks_the_target_nothing() {
    let mut base = world();
    let mut outside = base.tables[&table_name("dbo.other")].foreign_keys["fk_kind"].clone();
    outside.references_table = table_name("ext.parent");
    at(&mut base, "dbo.other")
        .foreign_keys
        .insert("fk_outside".into(), outside);

    let (names, what) = asked_and_refused(&base, base.clone(), folded);
    assert!(names.is_empty(), "{names:?}");
    assert!(what.is_empty(), "{what:?}");

    // A step on no table or type is no schema step here.
    let ids = ids_of(&base);
    let side = |schema| Side { schema, ids: &ids };
    let declared = without_closed(base.clone());
    let mut plan = crate::diff(
        side(&base),
        side(&declared),
        &MinimalDialect,
        &Default::default(),
    )
    .unwrap()
    .changes
    .clone();
    plan.push(PlannedChange::new(Change::Role(RoleChange::CreateRole {
        uid: Uid::derived(UidKind::Role, "reader", 0),
        name: "reader".into(),
    })));
    let names = super::delete_refusal_names(side(&base), side(&declared), &plan);
    assert!(names.is_empty(), "{names:?}");

    // Negative: one step on a family table, and the rule asks and refuses.
    let (names, what) = asked_and_refused(&base, indexed(base.clone(), 1), folded);
    assert!(names.contains(&table_name("ext.parent")), "{names:?}");
    assert!(
        what.iter()
            .any(|step| step.starts_with("dbo.ticket: add_index ix_0 (")),
        "{what:?}"
    );
}

#[test]
fn a_change_outside_every_family_is_planned_beside_the_delete() {
    let mut unrelated = world();
    col(&mut unrelated, "dbo.other", "kind").ty = "varchar(40)".parse().unwrap();
    at(&mut unrelated, "dbo.other").foreign_keys.clear();
    planned(&world(), &without_closed(unrelated), &[]).unwrap();

    // The deleted table itself references no deleted table.
    let mut grown = world();
    at(&mut grown, "dbo.status")
        .columns
        .insert("label".into(), column("int"));
    planned(&world(), &without_closed(grown), &[]).unwrap();
}

/// A table that references itself holds a key into a deleted table: its own.
#[test]
fn a_self_referencing_table_is_of_its_own_family() {
    let mut base = world();
    let status = at(&mut base, "dbo.status");
    status
        .columns
        .insert("parent".into(), column("varchar(20)"));
    status
        .foreign_keys
        .insert("fk_parent".into(), key("parent", "dbo.status"));
    let mut grown = base.clone();
    at(&mut grown, "dbo.status")
        .columns
        .insert("label".into(), column("int"));
    refused_only_beside_the_delete(&base, grown, "dbo.status: add_column label");
}

/// The stand-in dialect plans no numbering change, so the step is put on a
/// plan it did produce.
#[test]
fn a_numbering_source_taken_from_a_referencing_column_is_refused_beside_the_delete() {
    let base = world();
    let declared = without_closed(world());
    let ids = ids_of(&base);
    let ask = |table: &str, column: &str| {
        let column = table_name(table).column(ColumnName::from(column));
        added(
            &base,
            &declared,
            Change::Column(ColumnChange::AlterColumnNumbering {
                uid: ids.index().column_uid(&column).unwrap().clone(),
                column,
                ty: "varchar(20)".parse().unwrap(),
                from: ValueSource::Sequence(pbps_model::OwnedSequence::serial()),
                to: ValueSource::None,
            }),
        )
    };
    assert_eq!(
        ask("dbo.ticket", "status"),
        [
            "dbo.ticket: alter_column_numbering dbo.ticket.status (dbo.ticket holds foreign key \
          fk_status into dbo.status)"
        ]
    );
    assert!(ask("dbo.other", "kind").is_empty());
}

/// A later pass puts steps on a plan the differ passed; a key it adds into a
/// table the plan deletes from is judged by the table it names, whoever takes it.
#[test]
fn a_key_a_later_pass_adds_is_refused_beside_the_delete() {
    let base = world();
    let declared = without_closed(world());
    let ask = |table: &str, name: &str, into: &str, column: &str| {
        added(
            &base,
            &declared,
            Change::Constraint(ConstraintChange::AddForeignKey {
                table: table_name(table),
                name: name.into(),
                constraint: Box::new(key(column, into)),
            }),
        )
    };
    assert_eq!(
        ask("dbo.other", "fk_late", "dbo.status", "kind"),
        ["dbo.other: add_foreign_key fk_late (it is foreign key fk_late into dbo.status)"]
    );
    assert!(ask("dbo.other", "fk_kind", "dbo.kind", "kind").is_empty());
}

/// A renamed column or table is the same one, followed by its identity.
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
    assert!(said.contains("rename_column"), "{said}");
    planned(&world(), &renamed, &intents).unwrap();
}

/// The referencing table under a new name is still the one holding the key,
/// and the deleted table under a new name is still the one it points into.
#[test]
fn renamed_tables_are_followed_by_identity() {
    let renamed = |from: &str, to: &str, mut s: Schema| {
        let table = s.tables.remove(&table_name(from)).unwrap();
        s.tables.insert(table_name(to), table);
        let intent = Intent::RenameTable {
            from: table_name(from),
            to: table_name(to),
        };
        (s, intent)
    };
    let (child, intent) = renamed("dbo.ticket", "dbo.issue", world());
    let said = refused(
        &world(),
        &without_closed(child.clone()),
        std::slice::from_ref(&intent),
        "dbo.status",
    );
    assert!(
        said.contains(
            "dbo.ticket: rename_table (dbo.ticket holds foreign key fk_status into dbo.status)"
        ),
        "{said}"
    );
    planned(&world(), &child, std::slice::from_ref(&intent)).unwrap();

    // The deleted table renamed: its holder's key names the new name, and the
    // key the plan drops named the old one.
    let (mut parent, intent) = renamed("dbo.status", "dbo.state", world());
    at(&mut parent, "dbo.ticket").foreign_keys.clear();
    let mut deleted = parent.clone();
    at(&mut deleted, "dbo.state")
        .data
        .as_mut()
        .unwrap()
        .rows
        .remove(&RowKey::from("closed"));
    let said = refused(&world(), &deleted, &[intent], "dbo.state");
    assert!(
        said.contains("dbo.ticket: drop_foreign_key fk_status"),
        "{said}"
    );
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
        (false, true, "dbo.event_1: detach_partition"),
        (true, false, "dbo.event_1: attach_partition"),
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

fn range(from: &str, to: &str) -> PartitionBound {
    PartitionBound::Range {
        from: vec![pbps_model::BoundDatum::Value(from.into())],
        to: vec![pbps_model::BoundDatum::Value(to.into())],
    }
}

fn partition_under(parent: &str, bound: PartitionBound) -> Table {
    Table {
        partition_of: Some(PartitionOf {
            parent: table_name(parent),
            bound,
            columns: Default::default(),
        }),
        ..Default::default()
    }
}

fn by_ts() -> Option<PartitionBy> {
    Some(PartitionBy {
        external: false,
        columns: vec!["ts".into()],
        strategy: Default::default(),
    })
}

/// `dbo.event`, partitioned by `ts`, with two range partitions and no key of
/// its own.
fn tree() -> Schema {
    let mut s = world();
    let mut parent = table(&[("ts", "int"), ("status", "varchar(20)")]);
    parent.partition_by = by_ts();
    s.tables.insert(table_name("dbo.event"), parent);
    s.tables.insert(
        table_name("dbo.event_1"),
        partition_under("dbo.event", range("0", "10")),
    );
    s.tables.insert(
        table_name("dbo.event_2"),
        partition_under("dbo.event", range("10", "20")),
    );
    s
}

fn with_key(mut s: Schema, holder: &str, into: &str) -> Schema {
    at(&mut s, holder)
        .foreign_keys
        .insert(format!("fk_{holder}").as_str().into(), key("status", into));
    s
}

fn own_default(mut s: Schema, partition: &str, default: &str) -> Schema {
    at(&mut s, partition)
        .partition_of
        .as_mut()
        .unwrap()
        .columns
        .entry("status".into())
        .or_default()
        .default = Some(default.into());
    s
}

fn without(mut s: Schema, name: &str) -> Schema {
    s.tables.remove(&table_name(name));
    s
}

fn dropping(name: &str) -> [Intent; 1] {
    [Intent::DropTable {
        table: table_name(name),
        reason: "retired".parse().unwrap(),
    }]
}

/// The inherited key leaves with the partition, and no step names it.
#[test]
fn a_dropped_partition_of_a_referencing_table_is_refused_beside_the_delete() {
    let intents = dropping("dbo.event_2");
    // The parent's key, and a sibling's own: one tree either way.
    for holder in ["dbo.event", "dbo.event_1"] {
        let base = with_key(tree(), holder, "dbo.status");
        let dropped = without(base.clone(), "dbo.event_2");
        let said = refused(
            &base,
            &without_closed(dropped.clone()),
            &intents,
            "dbo.status",
        );
        assert!(
            said.contains(&format!(
                "dbo.event_2: drop_table dbo.event_2 (dbo.event_2 is in the partition tree of \
                 {holder}, which holds foreign key fk_{holder} into dbo.status)"
            )),
            "{said}"
        );
        planned(&base, &dropped, &intents).unwrap();
    }

    let elsewhere = with_key(tree(), "dbo.event", "dbo.kind");
    let dropped = without(elsewhere.clone(), "dbo.event_2");
    planned(&elsewhere, &without_closed(dropped), &intents).unwrap();
}

/// A new partition of a tree holding a key, wherever in it the key is: under
/// the parent it takes a copy, and beside a DEFAULT it takes rows from it.
#[test]
fn a_created_partition_of_a_referencing_tree_is_refused_beside_the_delete() {
    let rest = || {
        let mut s = tree();
        s.tables.insert(
            table_name("dbo.event_rest"),
            partition_under("dbo.event", PartitionBound::Default),
        );
        s
    };
    for (base, holder, bound) in [
        (tree(), "dbo.event", range("20", "30")),
        (tree(), "dbo.event", PartitionBound::Default),
        (rest(), "dbo.event", range("20", "30")),
        // The DEFAULT partition alone holds the key.
        (rest(), "dbo.event_rest", range("20", "30")),
    ] {
        let mut created = base.clone();
        created.tables.insert(
            table_name("dbo.event_3"),
            partition_under("dbo.event", bound),
        );
        let keyed = |s: &Schema, into| with_key(s.clone(), holder, into);
        let said = refused(
            &keyed(&base, "dbo.status"),
            &without_closed(keyed(&created, "dbo.status")),
            &[],
            "dbo.status",
        );
        assert!(said.contains("create_table dbo.event_3 ("), "{said}");
        planned(
            &keyed(&base, "dbo.status"),
            &keyed(&created, "dbo.status"),
            &[],
        )
        .unwrap();
        planned(
            &keyed(&base, "dbo.kind"),
            &without_closed(keyed(&created, "dbo.kind")),
            &[],
        )
        .unwrap();
    }
}

/// One partition's override of a default, in a tree holding a key.
#[test]
fn a_partitions_default_in_a_referencing_tree_is_refused_beside_the_delete() {
    let what = "dbo.event_1: set_partition_default status";
    for holder in ["dbo.event_1", "dbo.event", "dbo.event_2"] {
        let base = with_key(tree(), holder, "dbo.status");
        let defaulted = own_default(base.clone(), "dbo.event_1", "'open'");
        let said = refused(&base, &without_closed(defaulted.clone()), &[], "dbo.status");
        assert!(said.contains(what), "{holder}: {said}");
        planned(&base, &defaulted, &[]).unwrap();
        let said = refused(&defaulted, &without_closed(base.clone()), &[], "dbo.status");
        assert!(said.contains(what), "{holder}: {said}");
        planned(&defaulted, &base, &[]).unwrap();
    }
    let base = with_key(tree(), "dbo.event_1", "dbo.kind");
    let defaulted = own_default(base.clone(), "dbo.event_1", "'open'");
    planned(&base, &without_closed(defaulted), &[]).unwrap();
}

/// A partition under a partition: the tree is the whole one, from its root.
#[test]
fn a_tree_of_more_than_two_levels_is_followed_to_its_top() {
    let mut deep = tree();
    at(&mut deep, "dbo.event_1").partition_by = by_ts();
    deep.tables.insert(
        table_name("dbo.event_1a"),
        partition_under("dbo.event_1", range("0", "5")),
    );

    // A key on the lowest table names a column only the top one owns.
    let base = with_key(deep.clone(), "dbo.event_1a", "dbo.status");
    let mut retyped = base.clone();
    col(&mut retyped, "dbo.event", "status").ty = "varchar(40)".parse().unwrap();
    refused_only_beside_the_delete(&base, retyped, "alter_column_type dbo.event.status");

    // A key on the top table is copied to a partition two levels down.
    let base = with_key(deep, "dbo.event", "dbo.status");
    let mut grown = base.clone();
    grown.tables.insert(
        table_name("dbo.event_1b"),
        partition_under("dbo.event_1", range("5", "10")),
    );
    refused_only_beside_the_delete(&base, grown, "create_table dbo.event_1b (");
}

fn domain(base: &str, default: Option<&str>) -> pbps_model::ManagedType {
    pbps_model::ManagedType::Domain {
        base: base.parse().unwrap(),
        not_null: false,
        default: default.map(str::to_owned),
        checks: Default::default(),
        collation: None,
    }
}

/// `schema` with the domain `dbo.code` as the type of one column.
fn of_code(mut schema: Schema, default: Option<&str>, table: &str, column: &str) -> Schema {
    schema
        .types
        .insert("dbo.code".parse().unwrap(), domain("varchar(20)", default));
    col(&mut schema, table, column).ty = "dbo.code".parse().unwrap();
    schema
}

const DEFAULTS: [(Option<&str>, Option<&str>); 3] = [
    (None, Some("'open'")),
    (Some("'closed'"), Some("'open'")),
    (Some("'open'"), None),
];

#[test]
fn a_domains_default_on_a_referencing_column_is_refused_beside_the_delete() {
    let what = "alter_domain dbo.code (dbo.code is a type used by column dbo.ticket.status)";
    for (from, to) in DEFAULTS {
        refused_only_beside_the_delete(
            &of_code(world(), from, "dbo.ticket", "status"),
            of_code(world(), to, "dbo.ticket", "status"),
            what,
        );
    }
}

#[test]
fn a_domains_default_in_a_referencing_tree_is_refused_beside_the_delete() {
    for holder in ["dbo.event_1", "dbo.event"] {
        let typed = |default| {
            let keyed = with_key(tree(), holder, "dbo.status");
            of_code(keyed, default, "dbo.event", "status")
        };
        refused_only_beside_the_delete(
            &typed(None),
            typed(Some("'open'")),
            "alter_domain dbo.code (dbo.code is a type used by column dbo.event.status)",
        );
    }
}

/// The domain that a column's domain is built on is a type the column uses, and
/// so is the element of an array column.
#[test]
fn a_type_under_a_referencing_tables_column_is_refused_beside_the_delete() {
    let built = |default| {
        let mut s = world();
        s.types
            .insert("dbo.code".parse().unwrap(), domain("varchar(20)", default));
        s.types
            .insert("dbo.narrow".parse().unwrap(), domain("dbo.code", None));
        col(&mut s, "dbo.ticket", "status").ty = "dbo.narrow".parse().unwrap();
        s
    };
    refused_only_beside_the_delete(
        &built(None),
        built(Some("'open'")),
        "alter_domain dbo.code (",
    );

    // A column no key holds, and an array.
    for ty in ["dbo.code", "dbo.code[]"] {
        let noted = |default| {
            let mut s = of_code(world(), default, "dbo.other", "kind");
            col(&mut s, "dbo.ticket", "note").ty = ty.parse().unwrap();
            s
        };
        refused_only_beside_the_delete(
            &noted(None),
            noted(Some("'open'")),
            "alter_domain dbo.code (dbo.code is a type used by column dbo.ticket.note)",
        );
    }
}

#[test]
fn a_type_that_no_referencing_table_uses_is_planned_beside_the_delete() {
    for (from, to) in DEFAULTS {
        planned(
            &of_code(world(), from, "dbo.other", "kind"),
            &without_closed(of_code(world(), to, "dbo.other", "kind")),
            &[],
        )
        .unwrap_or_else(|e| panic!("{from:?} to {to:?}: {e:?}"));
    }
}

/// Every step on a type acts on it, whatever it does: put on a plan the differ
/// produced, since the stand-in dialect plans few of them.
#[test]
fn every_kind_of_step_on_a_referencing_tables_type_is_refused() {
    let schema = of_code(world(), None, "dbo.ticket", "status");
    let declared = without_closed(schema.clone());
    let definition = || Box::new(domain("varchar(20)", None));
    let ask = |name: &str| {
        let name: TypeRef = name.parse().unwrap();
        let uid = Uid::generate(UidKind::Type);
        [
            Change::Type(TypeChange::DropType {
                uid: uid.clone(),
                name: name.clone(),
                definition: definition(),
            }),
            Change::TypeValue(TypeValueChange::AddEnumValue {
                uid: uid.clone(),
                name: name.clone(),
                value: "late".into(),
                placement: None,
                ordinal: 0,
                definition: definition(),
            }),
            Change::TableProperty(TablePropertyChange::SetComment {
                target: CommentTarget::Type { uid, name },
                text: None,
            }),
        ]
        .map(|change| added(&schema, &declared, change))
    };
    for said in ask("dbo.code") {
        assert_eq!(said.len(), 1, "{said:?}");
    }
    for said in ask("dbo.unused") {
        assert!(said.is_empty(), "{said:?}");
    }
}

#[test]
fn a_redefined_computed_column_of_a_referencing_table_is_refused_beside_the_delete() {
    let computed = |expression: &str, table: &str| {
        let mut s = world();
        at(&mut s, table).computed.insert(
            "state".into(),
            pbps_model::ComputedColumn {
                expression: expression.into(),
                persisted: true,
                not_null: false,
            },
        );
        s
    };
    refused_only_beside_the_delete(
        &computed("lower([status])", "dbo.ticket"),
        computed("upper([status])", "dbo.ticket"),
        "dbo.ticket: add_computed_column state",
    );
    // The same redefinition on a table referencing another one.
    planned(
        &computed("lower([kind])", "dbo.other"),
        &without_closed(computed("upper([kind])", "dbo.other")),
        &[],
    )
    .unwrap();
}
