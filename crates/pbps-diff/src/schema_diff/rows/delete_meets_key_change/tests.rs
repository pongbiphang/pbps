use super::*;
use crate::identity::Context;
use pbps_dialect::MinimalDialect;
use pbps_model::{
    Collation, Column, DataMode, ForeignKey, Intent, PartitionBound, PartitionBy, PartitionOf,
    PrimaryKey, Row, RowKey, Table, TableData, UidKind,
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
    let refused = super::refuse_deletes_beside_reference_changes(before, after, &plan.changes);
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

    // A default set, changed or removed.
    let what = "changes the default of column dbo.ticket.status";
    let defaulted = |value: &str| {
        let mut s = world();
        col(&mut s, "dbo.ticket", "status").value_source = ValueSource::Default(value.into());
        s
    };
    refused_only_beside_the_delete(&world(), defaulted("'open'"), what);
    refused_only_beside_the_delete(&defaulted("'closed'"), defaulted("'open'"), what);
    refused_only_beside_the_delete(&defaulted("'open'"), world(), what);
}

/// The stand-in dialect plans no numbering change, so the step is put on a
/// plan it did produce.
#[test]
fn a_numbering_source_taken_from_a_referencing_column_is_refused_beside_the_delete() {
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
    let ask = |table: &str, column: &str| {
        let column = table_name(table).column(ColumnName::from(column));
        let mut changed = plan.changes.clone();
        changed.push(PlannedChange::new(Change::Column(
            ColumnChange::AlterColumnNumbering {
                uid: ids.index().column_uid(&column).unwrap().clone(),
                column,
                ty: "varchar(20)".parse().unwrap(),
                from: ValueSource::Sequence(pbps_model::OwnedSequence::serial()),
                to: ValueSource::None,
            },
        )));
        refuse_deletes_beside_reference_changes(side(&base), side(&declared), &changed)
    };
    let said = ask("dbo.ticket", "status");
    assert!(
        matches!(
            said.as_slice(),
            [DiffError::DeleteBesideReferenceChange { what, .. }]
                if what == &["changes the default of column dbo.ticket.status"]
        ),
        "{said:?}"
    );
    assert_eq!(ask("dbo.ticket", "note"), []);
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

    // A default of a column no key into the table holds, set or removed.
    let mut noted = world();
    col(&mut noted, "dbo.ticket", "note").value_source = ValueSource::Default("1".into());
    planned(&world(), &without_closed(noted.clone()), &[]).unwrap();
    planned(&noted, &without_closed(world()), &[]).unwrap();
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

/// A later pass puts steps on a plan the differ passed; a key it adds into a
/// table the plan deletes from is judged as the differ's own.
#[test]
fn a_key_a_later_pass_adds_is_refused_beside_the_delete() {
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
    let ask = |added: &[PlannedChange]| {
        let mut finished = plan.changes.clone();
        finished.extend_from_slice(added);
        refuse_deletes_beside_reference_changes(side(&base), side(&declared), &finished)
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
    let base = with_key(tree(), "dbo.event", "dbo.status");
    let dropped = without(base.clone(), "dbo.event_2");
    let intents = dropping("dbo.event_2");
    let said = refused(
        &base,
        &without_closed(dropped.clone()),
        &intents,
        "dbo.status",
    );
    assert!(
        said.contains("drops partition dbo.event_2 of dbo.event"),
        "{said}"
    );
    planned(&base, &dropped, &intents).unwrap();

    let elsewhere = with_key(tree(), "dbo.event", "dbo.kind");
    let dropped = without(elsewhere.clone(), "dbo.event_2");
    planned(&elsewhere, &without_closed(dropped), &intents).unwrap();

    // A sibling's own key is not this partition's.
    let sibling = with_key(tree(), "dbo.event_1", "dbo.status");
    let dropped = without(sibling.clone(), "dbo.event_2");
    planned(&sibling, &without_closed(dropped), &intents).unwrap();
}

/// A partition created under a parent holding a key takes a copy of it, and a
/// range made beside a standing DEFAULT is attached to take one.
#[test]
fn a_created_partition_of_a_referencing_table_is_refused_beside_the_delete() {
    for bound in [range("20", "30"), PartitionBound::Default] {
        for beside_default in [false, true] {
            if beside_default && bound == PartitionBound::Default {
                continue;
            }
            let mut base = tree();
            if beside_default {
                base.tables.insert(
                    table_name("dbo.event_rest"),
                    partition_under("dbo.event", PartitionBound::Default),
                );
            }
            let mut created = base.clone();
            created.tables.insert(
                table_name("dbo.event_3"),
                partition_under("dbo.event", bound.clone()),
            );
            let keyed = |s: &Schema, into| with_key(s.clone(), "dbo.event", into);
            let said = refused(
                &keyed(&base, "dbo.status"),
                &without_closed(keyed(&created, "dbo.status")),
                &[],
                "dbo.status",
            );
            assert!(
                said.contains("creates partition dbo.event_3 of dbo.event"),
                "{said}"
            );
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
}

/// A partition's override is a source of its column's default.
#[test]
fn a_partitions_default_on_a_referencing_column_is_refused_beside_the_delete() {
    let what = "changes the default of column dbo.event_1.status";
    for holder in ["dbo.event_1", "dbo.event"] {
        let base = with_key(tree(), holder, "dbo.status");
        let defaulted = own_default(base.clone(), "dbo.event_1", "'open'");
        let said = refused(&base, &without_closed(defaulted.clone()), &[], "dbo.status");
        assert!(said.contains(what), "{holder}: {said}");
        planned(&base, &defaulted, &[]).unwrap();
        // Taken away, with no default above it either.
        let said = refused(&defaulted, &without_closed(base.clone()), &[], "dbo.status");
        assert!(said.contains(what), "{holder}: {said}");
        planned(&defaulted, &base, &[]).unwrap();
    }
    // The override removed puts the parent's default back.
    let mut inheriting = with_key(tree(), "dbo.event_1", "dbo.status");
    col(&mut inheriting, "dbo.event", "status").value_source =
        ValueSource::Default("'open'".into());
    let overriding = own_default(inheriting.clone(), "dbo.event_1", "'closed'");
    let said = refused(
        &overriding,
        &without_closed(inheriting.clone()),
        &[],
        "dbo.status",
    );
    assert!(said.contains(what), "{said}");

    // A sibling's key, or a key elsewhere, is not reached.
    for base in [
        with_key(tree(), "dbo.event_2", "dbo.status"),
        with_key(tree(), "dbo.event_1", "dbo.kind"),
    ] {
        let defaulted = own_default(base.clone(), "dbo.event_1", "'open'");
        planned(&base, &without_closed(defaulted), &[]).unwrap();
    }
}

/// A partition under a partition: its keys, columns and moves are those of
/// every table above it.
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
    refused_only_beside_the_delete(&base, retyped, "retypes column dbo.event.status");

    // A key on the top table is copied to a partition two levels down.
    let base = with_key(deep, "dbo.event", "dbo.status");
    let mut grown = base.clone();
    grown.tables.insert(
        table_name("dbo.event_1b"),
        partition_under("dbo.event_1", range("5", "10")),
    );
    refused_only_beside_the_delete(
        &base,
        grown,
        "creates partition dbo.event_1b of dbo.event_1",
    );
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
    let what = "changes the default of column dbo.ticket.status";
    for (from, to) in DEFAULTS {
        refused_only_beside_the_delete(
            &of_code(world(), from, "dbo.ticket", "status"),
            of_code(world(), to, "dbo.ticket", "status"),
            what,
        );
        // Refused too where the column's own default is the one that applies.
        let overridden = |default| {
            let mut s = of_code(world(), default, "dbo.ticket", "status");
            col(&mut s, "dbo.ticket", "status").value_source =
                ValueSource::Default("'closed'".into());
            s
        };
        refused_only_beside_the_delete(&overridden(from), overridden(to), what);
    }
}

#[test]
fn a_domains_default_under_a_partitions_override_is_refused_beside_the_delete() {
    for holder in ["dbo.event_1", "dbo.event"] {
        let overridden = |default| {
            let keyed = with_key(tree(), holder, "dbo.status");
            let typed = of_code(keyed, default, "dbo.event", "status");
            own_default(typed, "dbo.event_1", "'closed'")
        };
        refused_only_beside_the_delete(
            &overridden(None),
            overridden(Some("'open'")),
            "changes the default of column dbo.event.status",
        );
    }
}

/// The default of a domain that the column's domain is built on is a source
/// too, whichever of the two an engine reads.
#[test]
fn a_default_under_a_domain_of_a_domain_is_refused_beside_the_delete() {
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
        "changes the default of column dbo.ticket.status",
    );
}

#[test]
fn a_domains_default_that_no_referencing_column_uses_is_planned_beside_the_delete() {
    // A column no key holds, and a column of a key into another table.
    for (table, column) in [("dbo.ticket", "note"), ("dbo.other", "kind")] {
        for (from, to) in DEFAULTS {
            planned(
                &of_code(world(), from, table, column),
                &without_closed(of_code(world(), to, table, column)),
                &[],
            )
            .unwrap_or_else(|e| panic!("{table}.{column} {from:?} to {to:?}: {e:?}"));
        }
    }
    // An array takes no default from its element's domain.
    let listed = |default| {
        let mut s = of_code(world(), default, "dbo.ticket", "note");
        col(&mut s, "dbo.ticket", "status").ty = "dbo.code[]".parse().unwrap();
        s
    };
    planned(&listed(None), &without_closed(listed(Some("'open'"))), &[]).unwrap();
}

/// Several domains change at once: each referencing column is named once,
/// by the domains on its own type's chain.
#[test]
fn only_the_referencing_columns_of_the_changed_domains_are_named() {
    let typed = |code, other| {
        let mut s = of_code(world(), code, "dbo.ticket", "status");
        s.types
            .insert("dbo.note".parse().unwrap(), domain("int", other));
        col(&mut s, "dbo.ticket", "note").ty = "dbo.note".parse().unwrap();
        s
    };
    let changed = typed(Some("'open'"), Some("1"));
    let errors = planned(&typed(None, None), &without_closed(changed), &[]).unwrap_err();
    assert!(
        matches!(
            errors.as_slice(),
            [DiffError::DeleteBesideReferenceChange { what, .. }]
                if what == &["changes the default of column dbo.ticket.status"]
        ),
        "{errors:?}"
    );
    // Negative: only the domain no key column has changes.
    planned(
        &typed(None, None),
        &without_closed(typed(None, Some("1"))),
        &[],
    )
    .unwrap();
}

/// The plan's names are read for a dropped key and nothing else: with an
/// identity file they refuse, the other steps are still judged, and only a drop
/// is left unanswered.
#[test]
fn the_plans_names_are_read_only_for_a_dropped_key() {
    let base = world();
    let ctx = Context {
        operator: "test".into(),
        today: "2026-12-13".into(),
    };
    let ids = crate::resolve(&base, &Default::default(), &[], &ctx)
        .unwrap()
        .ids;
    let mut clashing = ids.clone();
    for _ in 0..2 {
        clashing
            .tables
            .insert(Uid::generate(UidKind::Table), "dbo.ghost".parse().unwrap());
    }
    assert!(clashing.validate().is_err());
    let ask = |declared: Schema| {
        let side = |schema, ids| Side { schema, ids };
        let plan = crate::diff(
            side(&base, &ids),
            side(&declared, &ids),
            &MinimalDialect,
            &Default::default(),
        )
        .unwrap();
        refuse_deletes_beside_reference_changes(
            side(&base, &ids),
            side(&declared, &clashing),
            &plan.changes,
        )
    };
    assert_eq!(ask(without_closed(world())), []);
    let mut retyped = world();
    col(&mut retyped, "dbo.ticket", "status").ty = "varchar(40)".parse().unwrap();
    let said = ask(without_closed(retyped));
    assert!(
        matches!(
            said.as_slice(),
            [DiffError::DeleteBesideReferenceChange { what, .. }]
                if what == &["retypes column dbo.ticket.status"]
        ),
        "{said:?}"
    );
    // The negative: a dropped key needs the names, so it is refused unanswered.
    let mut dropped = world();
    at(&mut dropped, "dbo.ticket").foreign_keys.clear();
    let said = ask(without_closed(dropped));
    assert!(
        matches!(said.as_slice(), [DiffError::DeleteReachUnanswered { .. }]),
        "{said:?}"
    );
}

#[test]
fn a_redefined_computed_referencing_column_is_refused_beside_the_delete() {
    let computed = |expression: &str, keyed: &str| {
        let mut s = world();
        let ticket = at(&mut s, "dbo.ticket");
        ticket.computed.insert(
            "state".into(),
            pbps_model::ComputedColumn {
                expression: expression.into(),
                persisted: true,
                not_null: false,
            },
        );
        ticket
            .foreign_keys
            .insert("fk_state".into(), key("state", keyed));
        s
    };
    refused_only_beside_the_delete(
        &computed("lower([status])", "dbo.status"),
        computed("upper([status])", "dbo.status"),
        "recomputes column dbo.ticket.state",
    );
    // The same redefinition under a key into another table.
    planned(
        &computed("lower([status])", "dbo.kind"),
        &without_closed(computed("upper([status])", "dbo.kind")),
        &[],
    )
    .unwrap();
}
