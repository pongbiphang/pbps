use super::*;
use pbps_model::ConstraintChange;
use pbps_model::ModuleChange;
use pbps_model::TableChange;

#[test]
fn key_surfaces_keep_observed_teardown_declared_restoration_and_physical_names() {
    let table: pbps_model::Table = serde_json::from_value(serde_json::json!({
        "columns": {"id": {"type": "integer", "nullable": false}},
        "primary_key": {"name": "desired_pk", "columns": ["id"]},
        "unique": {"uq": {"columns": ["id"]}},
        "foreign_keys": {"fk": {"columns": ["id"], "references_table": "app.target", "references_columns": ["id"]}}
    })).unwrap();
    let mut before = Schema::default();
    let mut ids = IdsFile::default();
    let mut after = ids.clone();
    let mut renames = Vec::new();
    for (uid, old, new) in [
        ("t_aaaaaa", "app.source", "app.renamed"),
        ("t_bbbbbb", "app.old_target", "app.target"),
    ] {
        let uid: pbps_model::Uid = uid.parse().unwrap();
        let old: TableName = old.parse().unwrap();
        let new: TableName = new.parse().unwrap();
        let mut source = table.clone();
        source.foreign_keys.get_mut("fk").unwrap().references_table =
            "app.old_target".parse().unwrap();
        before.tables.insert(old.clone(), source);
        let column: pbps_model::Uid = uid.to_string().replace("t_", "c_").parse().unwrap();
        ids.columns.insert(column.clone(), old.column("id"));
        after.columns.insert(column, new.column("id"));
        ids.tables.insert(uid.clone(), old.clone());
        after.tables.insert(uid.clone(), new.clone());
        renames.push(PlannedChange::new(Change::Table(
            TableChange::RenameTable {
                uid,
                from: old,
                to: new,
                defaults: Vec::new(),
            },
        )));
    }
    let final_name: TableName = "app.renamed".parse().unwrap();
    let mut declared = Schema::default();
    declared.tables.insert(final_name.clone(), table.clone());
    let mut undeclared = declared.clone();
    undeclared
        .tables
        .insert(final_name.clone(), pbps_model::Table::default());
    let sources = Sources {
        before: crate::Side {
            schema: &before,
            ids: &ids,
        },
        after: &after,
    };
    let view = sources.project(&renames).unwrap();
    let mut observed = table.primary_key.clone().unwrap();
    observed.name = Some("observed_pk".into());
    for part in [
        Part::PrimaryKey(observed.clone()),
        Part::Unique("uq".into()),
        Part::ForeignKey("fk".into()),
    ] {
        let d = Dependent {
            described: format!("{part:?}"),
            holds: Holds::TablePart {
                table: "app.source".parse().unwrap(),
                part,
            },
        };
        let original = d;
        let d = as_declared(&view, &original).unwrap();
        assert!(d.managed(&declared));
        let removal = removal_of(&d, &declared, None).unwrap();
        if let Change::Constraint(ConstraintChange::SetPrimaryKey { from, .. }) = &removal {
            assert_eq!(from.as_ref(), Some(&observed));
        }
        assert!(removes(
            &removal.part_effects(),
            &d.holds,
            &Partitions::default()
        ));
        let restoration = restoration_of(&d, &declared, None).unwrap();
        if let Change::Constraint(ConstraintChange::SetPrimaryKey { to, .. }) = &restoration {
            assert_eq!(to.as_ref(), table.primary_key.as_ref());
        }
        assert!(restores(
            &restoration.part_effects(),
            &d.holds,
            &Partitions::default()
        ));
        let mut physical = planned(restoration, &pbps_dialect::MinimalDialect);
        respell_at(
            &mut physical,
            &original.holds,
            &view,
            At::Before(0),
            Intent::Restore,
            &pbps_dialect::MinimalDialect,
        )
        .unwrap();
        assert_eq!(
            physical.change.table(),
            Some(&"app.source".parse().unwrap())
        );
        if let Change::Constraint(ConstraintChange::AddForeignKey { constraint, .. }) =
            physical.change
        {
            assert_eq!(
                constraint.references_table,
                "app.old_target".parse().unwrap()
            );
        }
        assert!(!d.managed(&undeclared));
        assert!(restoration_of(&d, &undeclared, None).is_err());
    }
}

const RAW_DESCRIPTION: &str = "dependent\n\u{1b}[31m\u{202e}\\n名前_ünï";
const SHOWN_DESCRIPTION: &str = r"dependent\n\u{1b}[31m\u{202e}\\n名前_ünï";

#[test]
fn unsupported_descriptions_are_shown_once_and_reasons_stay_rendered() {
    let module = ModuleId::Named(pbps_model::ObjectName::new("app", RAW_DESCRIPTION));
    let mut declared = Schema::default();
    for (holds, suffix) in [
        (Holds::Module(module.clone()), ": its kind is not declared"),
        (
            Holds::TablePart {
                table: TableName::new("app", "t"),
                part: Part::Generated(RAW_DESCRIPTION.into()),
            },
            ": a generated column's expression cannot be taken off around the module",
        ),
        (
            Holds::Unrepresentable(r"already shown `name\n`".into()),
            r" — already shown `name\n`",
        ),
    ] {
        let d = Dependent {
            described: RAW_DESCRIPTION.into(),
            holds,
        };
        assert_eq!(
            removal_of(&d, &declared, None).unwrap_err(),
            format!("{SHOWN_DESCRIPTION}{suffix}")
        );
        assert_eq!(
            restoration_of(&d, &declared, None).unwrap_err(),
            format!(
                "{SHOWN_DESCRIPTION}: the declarations hold it, but not in a form pbps can restore"
            )
        );
        assert_eq!(d.described, RAW_DESCRIPTION);
    }
    // A raw hostile identity still selects its declared module for both operations.
    declared.modules.insert(
        module.clone(),
        pbps_model::Module {
            kind: ModuleKind::View,
            description: None,
            definition: "SELECT 1".into(),
            options: Default::default(),
        },
    );
    let d = Dependent {
        described: RAW_DESCRIPTION.into(),
        holds: Holds::Module(module.clone()),
    };
    assert!(
        matches!(removal_of(&d, &declared, None).unwrap(), Change::Module(ModuleChange::DropModule { id, .. }) if id == module)
    );
    assert!(
        matches!(restoration_of(&d, &declared, None).unwrap(), Change::Module(ModuleChange::CreateModule { id, .. }) if id == module)
    );
}

#[test]
fn named_descriptions_are_shown_once_without_changing_obligations() {
    let root: ModuleId = "app.root".parse().unwrap();
    for (need, suffix) in [
        (
            Need::Split {
                root: root.clone(),
                k: 0,
            },
            "is edited in one step and has to be split around `app.root`",
        ),
        (
            Need::Removed {
                root: root.clone(),
                k: 0,
            },
            "has to be gone before `app.root` is dropped",
        ),
        (
            Need::Restored { root, k: 0 },
            "has to come back after `app.root` is created",
        ),
    ] {
        let named = Named {
            need,
            described: RAW_DESCRIPTION.into(),
        };
        assert_eq!(named.to_string(), format!("{SHOWN_DESCRIPTION} {suffix}"));
        assert_eq!(named.described, RAW_DESCRIPTION);
        assert_ne!(
            named,
            Named {
                described: SHOWN_DESCRIPTION.into(),
                ..named.clone()
            }
        );
    }
}

#[test]
fn missing_source_and_unaccounted_descriptions_are_shown_once() {
    let root: ModuleId = "app.root".parse().unwrap();
    let declared = Schema::default();
    let ids = IdsFile::default();
    let sources = Sources {
        before: crate::Side {
            schema: &declared,
            ids: &ids,
        },
        after: &ids,
    };
    let found = BTreeMap::from([(
        root.clone(),
        vec![Dependent {
            described: RAW_DESCRIPTION.into(),
            holds: Holds::TablePart {
                table: TableName::new("app", "untracked"),
                part: Part::Check("ck".into()),
            },
        }],
    )]);
    let changes = ChangeSet {
        changes: vec![PlannedChange::new(Change::Module(
            ModuleChange::DropModule {
                id: root.clone(),
                kind: ModuleKind::View,
            },
        ))],
    };
    let weave = Weave {
        roots: vec![root.clone()],
        found: ModuleAdapter::new(&found),
        declared: &declared,
        sources,
        dialect: &pbps_dialect::MinimalDialect,
        partitions: Partitions::default(),
        parents: BTreeSet::new(),
    };
    let named = Named {
        need: Need::Removed {
            root: root.clone(),
            k: 0,
        },
        described: RAW_DESCRIPTION.into(),
    };
    assert_eq!(
        weave.expand(&changes.changes, &named).unwrap_err(),
        format!("{SHOWN_DESCRIPTION}: physical source is unavailable")
    );
    let view = sources.project(&changes.changes).unwrap();
    assert_eq!(
        unaccounted(&changes, &found, &Partitions::default(), &view),
        [format!("{SHOWN_DESCRIPTION} depends on `app.root`")]
    );
    let empty = ChangeSet::default();
    let empty_view = sources.project(&empty.changes).unwrap();
    assert!(unaccounted(&empty, &found, &Partitions::default(), &empty_view).is_empty());
    assert_eq!(
        weave.dependent(&root, 0).unwrap().described,
        RAW_DESCRIPTION
    );
    assert!(weave.dependent(&root, 1).is_err());
}

#[test]
fn stored_columns_are_carried_only_when_someone_read_them() {
    use pbps_model::operation::{MembershipCatalog, StoredColumn};
    let stored = MembershipCatalog {
        columns: [(
            "app.p.d".parse().unwrap(),
            StoredColumn {
                default: Some("1".into()),
                ..Default::default()
            },
        )]
        .into(),
    };
    // Nobody asked is not the same as asked and found nothing.
    assert!(schedule::Facts::default().membership_catalog().is_none());
    let empty = MembershipCatalog::default();
    let read = schedule::Facts::default().with_membership_catalog(&empty);
    assert_eq!(read.membership_catalog(), Some(&empty));
    let read = read.with_membership_catalog(&stored);
    assert_eq!(read.membership_catalog(), Some(&stored));
    // The facts the carrier already held stay put.
    let dependents = schedule::ModuleDependents::default();
    let both = read.with_module_dependents(&dependents);
    assert_eq!(both.membership_catalog(), Some(&stored));
}

#[test]
fn indexed_creation_names_keep_foreign_keys_parents_and_row_types_hard() {
    let mut shape: pbps_model::Table = serde_json::from_value(serde_json::json!({
        "columns": {"bare": {"type": "bare_type", "nullable": true}, "qualified": {"type": "app.qualified_type", "nullable": true}},
        "foreign_keys": {"fk": {"columns": ["bare"], "references_table": "app.target", "references_columns": ["id"]}}
    })).unwrap();
    shape.partition_of = Some(pbps_model::PartitionOf {
        parent: "app.parent".parse().unwrap(),
        bound: pbps_model::PartitionBound::Default,
        columns: Default::default(),
    });
    let create = |name: &str, table| {
        Change::Table(TableChange::CreateTable {
            uid: "t_aaaaaa".parse().unwrap(),
            name: name.parse().unwrap(),
            table: Box::new(table),
            beside_default: None,
            moves_at_most: None,
        })
    };
    let owner = create("app.owner", shape);
    let indexed = TypedCreation::of(&owner);
    for (provider, inferred) in [
        ("app.target", false),
        ("other.target", true),
        ("app.parent", false),
        ("other.parent", true),
        ("app.bare_type", false),
        ("other.bare_type", false),
        ("app.qualified_type", false),
        ("other.qualified_type", true),
        ("app.absent", true),
    ] {
        let provider = create(provider, Default::default());
        assert_eq!(inferred_need(&owner, &provider, &indexed), inferred);
        let empty = create("app.empty", Default::default());
        assert!(inferred_need(&empty, &provider, &TypedCreation::of(&empty)));
    }
}

/// An exclusion constraint added ahead of the function its key expression or
/// predicate calls is moved behind that function, as an expression index is.
/// Left in place, a valid plan would add the constraint before the routine
/// exists and fail at apply.
#[test]
fn a_new_exclusion_that_calls_a_created_function_is_moved_behind_it() {
    use pbps_model::{
        ExclusionConstraint, ExclusionKey, ExclusionTiming, IndexColumn, IndexKey, IndexMethod,
        Module, ModuleKind, OperatorRef,
    };
    let exclusion = |key: IndexColumn, filter: Option<&str>, to: bool| {
        PlannedChange::new(Change::Constraint(ConstraintChange::SetExclusion {
            table: TableName::new("app", "booking"),
            name: "xc".into(),
            from: None,
            to: to.then(|| {
                Box::new(ExclusionConstraint {
                    method: IndexMethod::Gist,
                    keys: vec![ExclusionKey {
                        key,
                        operator: OperatorRef::symbol("&&").unwrap(),
                    }],
                    include: Vec::new(),
                    filter: filter.map(str::to_owned),
                    storage_parameters: Default::default(),
                    timing: ExclusionTiming::Immediate,
                })
            }),
            rehearsal: None,
        }))
    };
    let function = || {
        PlannedChange::new(Change::Module(ModuleChange::CreateModule {
            id: "app.slot(integer)".parse().unwrap(),
            module: Box::new(Module {
                kind: ModuleKind::Function,
                definition: "(integer) RETURNS integer LANGUAGE sql IMMUTABLE RETURN $1".into(),
                description: None,
                options: Default::default(),
            }),
        }))
    };
    // How many steps the pass moves, and whether the function ends up first.
    let moved = |constraint: PlannedChange| {
        let mut plan = crate::order::propose(ChangeSet {
            changes: vec![constraint, function()],
        });
        let count = after_the_rebuilds(
            &mut plan,
            &BTreeSet::new(),
            &ModuleDeps::new(),
            &Schema::default(),
            Schedule::new(2),
            &pbps_dialect::MinimalDialect,
        )
        .unwrap();
        let first = matches!(
            plan.changes().changes[0].change,
            Change::Module(ModuleChange::CreateModule { .. })
        );
        (count, first)
    };
    let call = IndexColumn {
        key: IndexKey::Expression("app.slot(a)".into()),
        descending: false,
        opclass: None,
        collation: None,
        opclass_parameters: Default::default(),
    };
    assert_eq!(moved(exclusion(call.clone(), None, true)), (1, true));
    assert_eq!(
        moved(exclusion(
            IndexColumn::column("a"),
            Some("app.slot(a) > 0"),
            true
        )),
        (1, true)
    );
    // Negative: a constraint that calls no function the plan creates stays.
    assert_eq!(
        moved(exclusion(IndexColumn::column("a"), Some("a > 0"), true)),
        (0, false)
    );
    // Negative: a drop is not an addition and calls nothing.
    assert_eq!(moved(exclusion(call, None, false)), (0, false));
}

/// An exclusion constraint a rebuild finds standing is its own part: it is dropped as a
/// constraint (never as an index), put back from the declaration, and judged unmanaged
/// where the declarations hold no such constraint, whatever index they hold by that name
/// (DEC-2448.5).
#[test]
fn an_exclusion_dependent_is_dropped_as_a_constraint_and_put_back_from_the_declaration() {
    use pbps_model::{
        ExclusionConstraint, ExclusionKey, ExclusionTiming, IndexColumn, IndexMethod, Table,
    };
    let exclusion = ExclusionConstraint {
        method: IndexMethod::Gist,
        keys: vec![ExclusionKey {
            key: IndexColumn::column("a"),
            operator: pbps_model::OperatorRef::symbol("&&").unwrap(),
        }],
        include: Vec::new(),
        filter: Some("app.live(a)".into()),
        storage_parameters: Default::default(),
        timing: ExclusionTiming::Immediate,
    };
    let table: TableName = "app.t".parse().unwrap();
    let mut declared = Schema::default();
    let mut held = Table::default();
    held.exclude.insert("x".into(), exclusion.clone());
    declared.tables.insert(table.clone(), held);
    let dependent = |part: Part| Dependent {
        described: "constraint x on table app.t".into(),
        holds: Holds::TablePart {
            table: table.clone(),
            part,
        },
    };
    let d = dependent(Part::Exclusion("x".into()));
    assert!(d.managed(&declared));
    let removal = removal_of(&d, &declared, None).unwrap();
    assert!(
        matches!(&removal, Change::Constraint(ConstraintChange::SetExclusion {
            name, from: Some(from), to: None, ..
        }) if name.raw() == "x" && **from == exclusion),
        "{removal:?}"
    );
    assert!(removes(
        &removal.part_effects(),
        &d.holds,
        &Partitions::default()
    ));
    let restoration = restoration_of(&d, &declared, None).unwrap();
    assert!(
        matches!(&restoration, Change::Constraint(ConstraintChange::SetExclusion {
            from: None, to: Some(to), ..
        }) if **to == exclusion),
        "{restoration:?}"
    );
    assert!(restores(
        &restoration.part_effects(),
        &d.holds,
        &Partitions::default()
    ));
    // Negative: the drop of an index of that name is not the constraint's removal.
    let index_drop = Change::Index(IndexChange::DropIndex {
        table: table.clone(),
        name: "x".into(),
    });
    assert!(!removes(
        &index_drop.part_effects(),
        &d.holds,
        &Partitions::default()
    ));
    // Negative: where the declarations do not hold it, it is unmanaged and cannot be
    // taken down or put back, and an index of that name does not stand for it.
    let mut empty = declared.clone();
    empty.tables.get_mut(&table).unwrap().exclude.clear();
    assert!(!d.managed(&empty));
    assert!(removal_of(&d, &empty, None).is_err());
    assert!(restoration_of(&d, &empty, None).is_err());
    let mut indexed = empty.clone();
    indexed.tables.get_mut(&table).unwrap().indexes.insert(
        "x".into(),
        pbps_model::Index {
            columns: vec![IndexColumn::column("a")],
            include: Vec::new(),
            unique: false,
            filter: None,
            method: IndexMethod::Btree,
            storage_parameters: Default::default(),
            filegroup: None,
        },
    );
    assert!(!d.managed(&indexed));
    assert!(dependent(Part::Index("x".into())).managed(&indexed));
}

/// The weave and the type rebuild restore an exclusion through the same `SetExclusion` add
/// the differ states, so the one normalization drops an `ALTER INDEX` on its backing index
/// wherever the restoration stands, and only then: a drop half, or an add of another
/// exclusion, leaves the parameter edit alone (DEC-2448.5).
#[test]
fn a_restored_exclusion_subsumes_the_parameter_edit_of_its_backing_index() {
    use pbps_model::{
        ExclusionConstraint, ExclusionKey, ExclusionTiming, IndexColumn, IndexMethod, IndexPart,
    };
    let table: TableName = "app.t".parse().unwrap();
    let exclusion = Box::new(ExclusionConstraint {
        method: IndexMethod::Gist,
        keys: vec![ExclusionKey {
            key: IndexColumn::column("a"),
            operator: pbps_model::OperatorRef::symbol("&&").unwrap(),
        }],
        include: Vec::new(),
        filter: None,
        storage_parameters: Default::default(),
        timing: ExclusionTiming::Immediate,
    });
    let edit = |name: &str| {
        Change::Index(IndexChange::SetIndexStorageParameters {
            table: table.clone(),
            target: IndexPart::Exclusion(name.into()),
            method: IndexMethod::Gist,
            set: [("fillfactor".to_owned(), "70".to_owned())].into(),
            reset: Default::default(),
        })
    };
    let set = |name: &str, from: bool, to: bool| {
        Change::Constraint(ConstraintChange::SetExclusion {
            table: table.clone(),
            name: name.into(),
            from: from.then(|| exclusion.clone()),
            to: to.then(|| exclusion.clone()),
            rehearsal: None,
        })
    };
    let kept = |changes: Vec<Change>| {
        let mut changes = changes;
        crate::order::drop_parameter_changes_of_rebuilt_indexes(&mut changes, |c| c);
        changes.len()
    };
    assert_eq!(
        kept(vec![
            set("x", true, false),
            edit("x"),
            set("x", false, true)
        ]),
        2
    );
    // Negative: a drop half restores nothing.
    assert_eq!(kept(vec![set("x", true, false), edit("x")]), 2);
    // Negative: another exclusion's restoration is not this one's.
    assert_eq!(kept(vec![edit("x"), set("y", false, true)]), 2);
}

/// A schedule may follow a soft edge, so the partition it delays takes what
/// needs it along, as one delayed by a hard edge does.
#[test]
fn a_partition_a_soft_edge_delays_takes_its_dependents() {
    use crate::order::Source;
    use pbps_model::{ExtensionChange, PartitionBound, PartitionOf};
    let name = |n: &str| TableName::new("app", n);
    let partition = Change::Table(TableChange::CreateTable {
        uid: "t_aaaaaa".parse().unwrap(),
        name: name("p1"),
        table: Box::new(pbps_model::Table {
            partition_of: Some(PartitionOf {
                parent: name("p"),
                bound: PartitionBound::Default,
                columns: Default::default(),
            }),
            ..Default::default()
        }),
        beside_default: None,
        moves_at_most: None,
    });
    // What a constraint needs of its table is no edge of the handover schedule.
    let key = Change::Constraint(ConstraintChange::AddUnique {
        table: name("p1"),
        name: "uq".into(),
        constraint: serde_json::from_value(serde_json::json!({"columns": ["id"]})).unwrap(),
        clustered: false,
    });
    // A package touches no table, so nothing here needs the partition.
    let apart = Change::Extension(ExtensionChange::CreateExtension {
        uid: "e_aaaaaa".parse().unwrap(),
        name: "citext".into(),
        definition: pbps_model::Extension {
            schema: "ext".into(),
            version: "1.6".into(),
        },
        requires: Default::default(),
    });
    // Where the partition and its key stand once the package has to go first.
    let ordered = |source| {
        let changes = [partition.clone(), key.clone(), apart.clone()];
        let mut plan = crate::order::propose(ChangeSet {
            changes: changes.into_iter().map(PlannedChange::new).collect(),
        });
        let mut handovers = Schedule::new(3);
        handovers.edge(2, 0, source, pbps_model::resolver::OrderReason::Identity);
        after_the_rebuilds(
            &mut plan,
            &BTreeSet::new(),
            &ModuleDeps::new(),
            &Schema::default(),
            handovers,
            &pbps_dialect::MinimalDialect,
        )
        .unwrap();
        let at = |wanted: &Change| {
            let found = plan.changes().changes.iter();
            found.map(|p| &p.change).position(|c| c == wanted).unwrap()
        };
        (at(&partition), at(&key))
    };
    for source in [Source::Search, Source::AnyRemover(0)] {
        let (created, keyed) = ordered(source);
        assert!(created < keyed, "{source:?}: {created} {keyed}");
    }
}
