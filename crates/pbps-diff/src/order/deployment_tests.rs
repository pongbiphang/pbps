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
        let removal = removal_of(&d, &declared, &IdsFile::default(), None).unwrap();
        if let Change::Constraint(ConstraintChange::SetPrimaryKey { from, .. }) = &removal {
            assert_eq!(from.as_ref(), Some(&observed));
        }
        assert!(removes(
            &removal.part_effects(),
            &d.holds,
            &Partitions::default()
        ));
        let restoration = restoration_of(&d, &declared, &IdsFile::default(), None).unwrap();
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
        assert!(restoration_of(&d, &undeclared, &IdsFile::default(), None).is_err());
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
            removal_of(&d, &declared, &IdsFile::default(), None).unwrap_err(),
            format!("{SHOWN_DESCRIPTION}{suffix}")
        );
        assert_eq!(
            restoration_of(&d, &declared, &IdsFile::default(), None).unwrap_err(),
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
        matches!(removal_of(&d, &declared, &IdsFile::default(), None).unwrap(), Change::Module(ModuleChange::DropModule { id, .. }) if id == module)
    );
    assert!(
        matches!(restoration_of(&d, &declared, &IdsFile::default(), None).unwrap(), Change::Module(ModuleChange::CreateModule { id, .. }) if id == module)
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
        skips: &BTreeMap::new(),
        rebuilt_routines: BTreeSet::new(),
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

/// DEC-1981.1: the dependents of a saved plan are checked against one
/// classification of its steps. The count is of the classifier's real calls,
/// so a lookup that classified inside the loop over dependents would be
/// counted once per dependent.
#[test]
fn checking_a_saved_plan_classifies_each_step_once_whatever_the_dependents() {
    let declared = Schema::default();
    let ids = IdsFile::default();
    let sources = Sources {
        before: crate::Side {
            schema: &declared,
            ids: &ids,
        },
        after: &ids,
    };
    let drop_view = |name: String| {
        PlannedChange::new(Change::Module(ModuleChange::DropModule {
            id: name.parse().unwrap(),
            kind: ModuleKind::View,
        }))
    };
    let mut changes = ChangeSet {
        changes: (0..32).map(|i| drop_view(format!("app.root{i}"))).collect(),
    };
    let found = BTreeMap::from([(
        "app.root0".parse::<ModuleId>().unwrap(),
        (0..32)
            .map(|i| Dependent {
                described: format!("view app.dependent{i}"),
                holds: Holds::Module(format!("app.dependent{i}").parse().unwrap()),
            })
            .collect(),
    )]);
    // Negative, second pass: a dependent the plan removes first is accounted
    // for, and the one more step is one more classification.
    for removed in [false, true] {
        if removed {
            changes
                .changes
                .insert(0, drop_view("app.dependent0".into()));
        }
        let view = sources.project(&changes.changes).unwrap();
        let (refused, classified) = crate::resolver::measured(|| {
            unaccounted(&changes, &found, &Partitions::default(), &view)
        });
        assert_eq!(refused.len(), if removed { 31 } else { 32 });
        assert_eq!(
            refused
                .iter()
                .any(|r| r.starts_with("view app.dependent0 ")),
            !removed
        );
        assert_eq!(classified, changes.changes.len(), "32 dependents");
    }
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
    let removal = removal_of(&d, &declared, &IdsFile::default(), None).unwrap();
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
    let restoration = restoration_of(&d, &declared, &IdsFile::default(), None).unwrap();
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
    assert!(removal_of(&d, &empty, &IdsFile::default(), None).is_err());
    assert!(restoration_of(&d, &empty, &IdsFile::default(), None).is_err());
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

/// #2563 slice 3: a declared domain's check is taken off by loosening the
/// domain to the definition without it and put back by tightening it again,
/// and the two halves state the part they remove and create, so the weave
/// moves a plan's own domain change instead of adding a second one.
#[test]
fn a_declared_domain_check_is_loosened_off_and_tightened_back() {
    let domain = pbps_model::TypeRef::new("app", "label").unwrap();
    let full = pbps_model::ManagedType::Domain {
        base: "text".parse().unwrap(),
        not_null: true,
        default: None,
        checks: [
            ("label_check".into(), "app.ok(VALUE)".to_string()),
            ("other".into(), "VALUE <> ''".to_string()),
        ]
        .into(),
        collation: None,
    };
    let mut declared = Schema::default();
    declared.types.insert(domain.clone(), full.clone());
    let uid: pbps_model::Uid = "y_aaaaaa".parse().unwrap();
    let mut ids = IdsFile::default();
    ids.types.insert(uid.clone(), domain.clone());
    let d = Dependent {
        described: "constraint label_check".into(),
        holds: Holds::DomainCheck {
            domain: domain.clone(),
            name: "label_check".into(),
        },
    };
    assert!(d.managed(&declared));
    let removal = removal_of(&d, &declared, &ids, None).unwrap();
    let restoration = restoration_of(&d, &declared, &ids, None).unwrap();
    let Change::TypeValue(pbps_model::TypeValueChange::AlterDomain {
        uid: off_uid,
        from,
        to,
        half: pbps_model::DomainHalf::Loosen,
        ..
    }) = &removal
    else {
        panic!("{removal:?}");
    };
    assert_eq!(off_uid, &uid);
    assert_eq!(from.as_ref(), &full);
    let pbps_model::ManagedType::Domain {
        checks, not_null, ..
    } = to.as_ref()
    else {
        panic!("{to:?}");
    };
    // Only that check comes off; the rest of the domain stays as declared.
    assert_eq!(
        checks.keys().map(|k| k.raw()).collect::<Vec<_>>(),
        ["other"]
    );
    assert!(*not_null);
    assert!(matches!(
        &restoration,
        Change::TypeValue(pbps_model::TypeValueChange::AlterDomain {
            from: back_from, to: back_to, half: pbps_model::DomainHalf::Tighten, ..
        }) if back_from == to && back_to.as_ref() == &full
    ));
    let none = Partitions::default();
    assert!(removes(&removal.part_effects(), &d.holds, &none));
    assert!(restores(&restoration.part_effects(), &d.holds, &none));
    // Negative: each half states only its own direction, and only that check.
    assert!(!restores(&removal.part_effects(), &d.holds, &none));
    assert!(!removes(&restoration.part_effects(), &d.holds, &none));
    let other = Holds::DomainCheck {
        domain: domain.clone(),
        name: "other".into(),
    };
    assert!(!removes(&removal.part_effects(), &other, &none));
    assert!(!restores(&restoration.part_effects(), &other, &none));
}

/// Negative cases: a check the project does not declare is not managed, and a
/// declared domain with no identity cannot be put back, so the weave refuses
/// rather than writing a change with no uid.
#[test]
fn an_undeclared_or_unidentified_domain_check_is_not_put_back() {
    let domain = pbps_model::TypeRef::new("app", "label").unwrap();
    let d = |name: &str| Dependent {
        described: format!("constraint {name}"),
        holds: Holds::DomainCheck {
            domain: domain.clone(),
            name: name.into(),
        },
    };
    let mut declared = Schema::default();
    assert!(!d("label_check").managed(&declared));
    declared.types.insert(
        domain.clone(),
        pbps_model::ManagedType::Domain {
            base: "text".parse().unwrap(),
            not_null: false,
            default: None,
            checks: [("label_check".into(), "app.ok(VALUE)".to_string())].into(),
            collation: None,
        },
    );
    assert!(d("label_check").managed(&declared));
    assert!(!d("renamed_check").managed(&declared));
    assert!(removal_of(&d("label_check"), &declared, &IdsFile::default(), None).is_err());
    assert!(restoration_of(&d("label_check"), &declared, &IdsFile::default(), None).is_err());
    // An enum of that name holds no checks.
    declared.types.insert(
        domain.clone(),
        pbps_model::ManagedType::Enum {
            values: vec!["a".into()],
        },
    );
    assert!(!d("label_check").managed(&declared));
}

/// A domain check is named through the type history at each step. When that
/// history cannot be read, the catalog's spelling proves nothing about which
/// domain holds the name there, so the check is not placed (#3383 review);
/// a domain the plan does not track keeps the catalog's name.
#[test]
fn a_domain_check_under_unreadable_type_history_is_not_named() {
    let uid: pbps_model::Uid = "y_aaaaaa".parse().unwrap();
    let domain = pbps_model::TypeRef::new("app", "d").unwrap();
    let changes = vec![PlannedChange::new(Change::Type(
        pbps_model::TypeChange::CreateType {
            uid,
            name: domain.clone(),
            definition: Box::new(pbps_model::ManagedType::Domain {
                base: "text".parse().unwrap(),
                not_null: false,
                default: None,
                checks: Default::default(),
                collation: None,
            }),
        },
    ))];
    let ids = IdsFile::default();
    let before = Schema::default();
    let sources = Sources {
        before: crate::Side {
            schema: &before,
            ids: &ids,
        },
        after: &ids,
    };
    let view = sources.project(&changes).unwrap();
    assert!(view.names().type_holder(&domain, At::Start).is_err());
    let check = |domain: &pbps_model::TypeRef| Holds::DomainCheck {
        domain: domain.clone(),
        name: "c".into(),
    };
    assert_eq!(
        named_at(&view, At::End, &check(&domain), Intent::Restore),
        None
    );
    // Negative: under a readable history, a domain the plan does not track
    // keeps its catalog name.
    let readable = sources.project(&[]).unwrap();
    assert_eq!(
        named_at(&readable, At::End, &check(&domain), Intent::Restore),
        Some(check(&domain))
    );
}

/// A plan the weave ordered is never refused because the seal could not
/// project it: without the projection every check added after the earliest
/// rebuild is sealed, a `skip` is kept, and a check before it is left to
/// its count (#3383 review).
#[test]
fn without_a_projection_the_seal_covers_every_later_check_and_keeps_a_skip() {
    use pbps_model::{CheckConstraint, Module, ModuleKind, Revalidate};
    let check = |name: &str| {
        PlannedChange::new(Change::Constraint(ConstraintChange::AddCheck {
            table: "app.t".parse().unwrap(),
            name: name.into(),
            constraint: CheckConstraint {
                expression: "app.ok(v)".into(),
            },
        }))
    };
    let rebuild = PlannedChange::new(Change::Module(ModuleChange::CreateModule {
        id: "app.ok(integer)".parse().unwrap(),
        module: Box::new(Module {
            kind: ModuleKind::Function,
            definition: "(integer) RETURNS boolean LANGUAGE sql IMMUTABLE RETURN $1 > 0".into(),
            description: None,
            options: Default::default(),
        }),
    }));
    let mut skipped = check("c_skip");
    skipped.strategy.revalidate = Revalidate::Skip;
    let mut changes = vec![check("c_before"), rebuild, check("c_after"), skipped];

    let steps = super::sealed_after(&changes, Some(1));
    assert_eq!(steps, [2, 3]);
    super::seal(&mut changes, steps);
    let marks: Vec<_> = changes.iter().map(|p| p.strategy.revalidate).collect();
    assert_eq!(
        marks[0],
        Revalidate::Rows,
        "a check before the rebuild keeps its count"
    );
    assert_eq!(marks[2], Revalidate::Rebuilt);
    assert_eq!(marks[3], Revalidate::Skip, "a skip is never widened");

    // Negative: no rebuild found, nothing is sealed.
    assert!(super::sealed_after(&changes, None).is_empty());
}

/// A stand-in engine that answers the two questions a put-back and its
/// refusal ask, and is the minimal dialect otherwise.
struct Engine {
    unvalidated: bool,
    in_place: bool,
}
impl Dialect for Engine {
    fn name(&self) -> &'static str {
        "engine"
    }
    fn puts_checks_back_unvalidated(&self) -> bool {
        self.unvalidated
    }
    fn alters_modules_in_place(&self, _kind: pbps_model::ModuleKind) -> bool {
        self.in_place
    }
    fn probe_framing(&self) -> Option<pbps_dialect::TransactionFraming> {
        None
    }

    pbps_dialect::answers_of!(
        pbps_dialect::MinimalDialect =>
        normalize_type, type_change_risk, fold_ident, quote_ident, lexicon, validate_table,
        intermediate_tables, transaction_framing, implied_grants, retype_dependents,
        enum_rebuild_dependents, recollate_dependents, nullability_dependents,
        foreign_key_types_compatible, holds_descriptions, records_conversions,
        type_change_needs_using, collation_change_risk, generated_table_parts, creation_inline,
        scratch_text_edges_are_guesses, generation_column_names, generation_table_name_only,
        validate_module, trigger_table_is_in_text, shares_namespace_with_tables,
        trigger_names_are_database_wide, overloads, relations_have_row_types,
        indexes_share_namespace_with_tables, constraints_share_namespace_with_tables,
        keys_claim_index_name, generated_constraint_names, implicit_relation_names,
        unnamed_primary_key_name, identity_sequence_name, companion_type_names,
        declares_a_constraint, clones_to_partitions, implicit_relation_fallbacks, bare_name_rank,
        rebound_modules, schema_bound_teardown, stale_names, ungates_a_restated_trigger,
        manages_roles, changes_numbering, refuses_dropping_last_column, module_edit,
        rebuilds_tables, needs_table_rebuild, rebuild_performs, rebuild_heads, binds_foreign_keys_to_an_index,
        has_extensions, manages_row_security, has_cross_database_dependencies,
        names_relations_in_literals, filter_binds_expression, compares_names_exactly,
        engine_effects, expression_reads, symbolic_effects, symbolic_facts,
        creates_public_executable_routines, validate_role, validate_partition, intermediate_types,
        preflight, partition_meetings, batch_separator, session_pins, reads_back_at_default,
        declaration_notes, deprecated_types,
        partition_copy_retry, partition_copy_names, unnamed_default_class, replaces_proven_modules,
        retype_stored, rowid_column, resolved_by_name,
    );
}

/// A routine's `revalidate: skip` decides how a check put back around it is
/// sealed only where the engine can add a check unvalidated. Elsewhere the
/// engine validates the `ADD` whatever the declaration says, so the step is
/// sealed as judged by the rebuilt routine and carries no remark that offers
/// the skip (DEC-2563.14, #3410 review).
#[test]
fn a_skip_seals_a_put_back_check_only_where_the_engine_adds_it_unvalidated() {
    use pbps_dialect::MinimalDialect;
    use pbps_model::{CheckConstraint, Revalidate};
    let unvalidated = Engine {
        unvalidated: true,
        in_place: false,
    };
    let root: ModuleId = "app.ok(integer)".parse().unwrap();
    let holds = Holds::TablePart {
        table: "app.t".parse().unwrap(),
        part: Part::Check("c".into()),
    };
    let found: BTreeMap<ModuleId, Vec<Dependent>> = [(
        root.clone(),
        vec![Dependent {
            described: "constraint c on table app.t".into(),
            holds: holds.clone(),
        }],
    )]
    .into();
    let ids = IdsFile::default();
    let declared = Schema::default();
    let put_back = |dialect: &dyn Dialect, skips: &BTreeMap<ModuleId, String>| {
        let weave = Weave {
            roots: vec![root.clone()],
            found: ModuleAdapter::new(&found),
            declared: &declared,
            sources: Sources {
                before: crate::Side {
                    schema: &declared,
                    ids: &ids,
                },
                after: &ids,
            },
            dialect,
            parents: BTreeSet::new(),
            partitions: Partitions::default(),
            skips,
            rebuilt_routines: [root.clone()].into(),
        };
        let mut added = PlannedChange::new(Change::Constraint(ConstraintChange::AddCheck {
            table: "app.t".parse().unwrap(),
            name: "c".into(),
            constraint: CheckConstraint {
                expression: "app.ok(v)".into(),
            },
        }));
        weave.put_back(&mut added, &holds, &holds);
        (added.strategy.revalidate, added.remarks.len())
    };
    let skipped: BTreeMap<ModuleId, String> = [(root.clone(), "a big table".into())].into();
    let none = BTreeMap::new();
    assert_eq!(put_back(&unvalidated, &skipped), (Revalidate::Skip, 1));
    assert_eq!(
        put_back(&MinimalDialect, &skipped),
        (Revalidate::Rebuilt, 0),
        "an engine that validates every ADD is not sealed as skipping it"
    );
    // Negative: without a skip both engines seal the check as judged by the
    // rebuilt routine.
    assert_eq!(put_back(&unvalidated, &none), (Revalidate::Rebuilt, 1));
    assert_eq!(put_back(&MinimalDialect, &none), (Revalidate::Rebuilt, 0));
}

/// The weave's refusal for a holder this project does not declare states how
/// the plan changes the module: changed in place or dropped on an engine with
/// `CREATE OR ALTER` (error 3729 on SQL Server), or dropped and created again
/// (#3410 review, rounds 5 to 7).
#[test]
fn an_unmanaged_holder_is_refused_for_how_the_plan_changes_its_module() {
    use pbps_model::{Module, ModuleKind};
    let root: ModuleId = "app.f".parse().unwrap();
    let found: BTreeMap<ModuleId, Vec<Dependent>> = [(
        root.clone(),
        vec![Dependent {
            described: "constraint ck on table app.t".into(),
            holds: Holds::TablePart {
                table: "app.t".parse().unwrap(),
                part: Part::Check("ck".into()),
            },
        }],
    )]
    .into();
    let ids = IdsFile::default();
    let declared = Schema::default();
    let refusal = |dialect: &dyn Dialect, kind: ModuleKind, dropped: bool| {
        let change = if dropped {
            ModuleChange::DropModule {
                id: root.clone(),
                kind,
            }
        } else {
            ModuleChange::AlterModule {
                id: root.clone(),
                module: Box::new(Module {
                    kind,
                    definition: "(@x int) RETURNS int AS BEGIN RETURN @x + 1 END".into(),
                    description: None,
                    options: Default::default(),
                }),
                edit: pbps_model::ModuleEdit::Replace,
                restate: Default::default(),
            }
        };
        let mut plan = crate::order::propose(ChangeSet {
            changes: vec![PlannedChange::new(Change::Module(change))],
        });
        weave(
            &mut plan,
            &found,
            &declared,
            Sources {
                before: crate::Side {
                    schema: &declared,
                    ids: &ids,
                },
                after: &ids,
            },
            dialect,
            &BTreeMap::new(),
        )
        .unwrap_err()
    };
    let in_place = Engine {
        unvalidated: false,
        in_place: true,
    };
    let changed = refusal(&in_place, ModuleKind::Function, false);
    assert!(
        changed.starts_with("`app.f` cannot be changed while these objects depend on it"),
        "{changed}"
    );
    assert!(
        changed.contains("constraint ck on table app.t"),
        "{changed}"
    );
    let dropped = refusal(&in_place, ModuleKind::Function, true);
    assert!(
        dropped.starts_with("`app.f` cannot be dropped while these objects depend on it"),
        "{dropped}"
    );
    assert!(!dropped.contains("put them back"), "{dropped}");
    for text in [&changed, &dropped] {
        assert!(!text.contains("CREATE OR ALTER"), "{text}");
        assert!(!text.contains("drop and a create"), "{text}");
    }
    // A view on the same engine is changed in place too: the engine is asked,
    // not the kind (round 6).
    let view = refusal(&in_place, ModuleKind::View, false);
    assert!(view.starts_with("`app.f` cannot be changed"), "{view}");
    // Negative: an engine that changes a module by a drop and a create (a
    // SQLite view) keeps the rebuild's reason.
    let rebuilt = refusal(&pbps_dialect::MinimalDialect, ModuleKind::View, false);
    assert!(rebuilt.contains("cannot be rebuilt"), "{rebuilt}");
}

/// The modules a plan drops or alters come back once each, in the plan's
/// order, whatever their number: membership is a set, not a scan of what was
/// collected (#3410 review).
#[test]
fn dropped_modules_keep_the_plan_order_and_name_each_module_once() {
    use pbps_model::{Module, ModuleKind};
    let alter = |name: &str| {
        PlannedChange::new(Change::Module(ModuleChange::AlterModule {
            id: name.parse().unwrap(),
            module: Box::new(Module {
                kind: ModuleKind::Function,
                definition: "x".into(),
                description: None,
                options: Default::default(),
            }),
            edit: pbps_model::ModuleEdit::Replace,
            restate: Default::default(),
        }))
    };
    let drop = |name: &str| {
        PlannedChange::new(Change::Module(ModuleChange::DropModule {
            id: name.parse().unwrap(),
            kind: ModuleKind::View,
        }))
    };
    let mut changes: Vec<PlannedChange> = (0..200)
        .rev()
        .map(|i| alter(&format!("app.f{i}")))
        .collect();
    changes.push(drop("app.f7"));
    changes.push(drop("app.v"));
    changes.push(alter("app.f199"));
    let found = dropped_modules(&ChangeSet { changes });
    assert_eq!(found.len(), 201);
    assert_eq!(found[0].0, "app.f199".parse::<ModuleId>().unwrap());
    assert_eq!(found[199].0, "app.f0".parse::<ModuleId>().unwrap());
    assert_eq!(
        found[200],
        ("app.v".parse().unwrap(), ModuleKind::View),
        "a later change of a module already named adds nothing"
    );
}

/// The reasons a woven holder step gives say what the SQL does: a function
/// SQL Server changes in place is not called dropped or rebuilt, and an
/// engine that rebuilds keeps the rebuild's words (#3410 ready review).
#[test]
fn a_woven_holder_step_states_how_the_plan_changes_its_module() {
    use pbps_dialect::MinimalDialect;
    use pbps_model::{CheckConstraint, Column, Module, ModuleKind, Table};
    let root: ModuleId = "app.f".parse().unwrap();
    let table: TableName = "app.t".parse().unwrap();
    let found: BTreeMap<ModuleId, Vec<Dependent>> = [(
        root.clone(),
        vec![Dependent {
            described: "constraint ck on table app.t".into(),
            holds: Holds::TablePart {
                table: table.clone(),
                part: Part::Check("ck".into()),
            },
        }],
    )]
    .into();
    let mut declared = Schema::default();
    declared.tables.insert(
        table.clone(),
        Table {
            columns: [("c".into(), Column::new("int".parse().unwrap()))].into(),
            checks: [(
                "ck".into(),
                CheckConstraint {
                    expression: "app.f(c) > 0".into(),
                },
            )]
            .into(),
            ..Default::default()
        },
    );
    let mut ids = IdsFile::default();
    ids.tables.insert(
        pbps_model::Uid::generate(pbps_model::UidKind::Table),
        table.clone(),
    );
    let column = table.column("c");
    ids.columns.insert(
        pbps_model::Uid::generate(pbps_model::UidKind::Column),
        column,
    );
    let reasons = |dialect: &dyn Dialect| {
        let mut plan = crate::order::propose(ChangeSet {
            changes: vec![PlannedChange::new(Change::Module(
                ModuleChange::AlterModule {
                    id: root.clone(),
                    module: Box::new(Module {
                        kind: ModuleKind::Function,
                        definition: "(@x int) RETURNS int AS BEGIN RETURN @x + 1 END".into(),
                        description: None,
                        options: Default::default(),
                    }),
                    edit: pbps_model::ModuleEdit::Replace,
                    restate: Default::default(),
                },
            ))],
        });
        weave(
            &mut plan,
            &found,
            &declared,
            Sources {
                before: crate::Side {
                    schema: &declared,
                    ids: &ids,
                },
                after: &ids,
            },
            dialect,
            &BTreeMap::new(),
        )
        .unwrap();
        plan.changes
            .iter()
            .filter_map(|p| p.provenance.as_ref().map(|v| v.reason.clone()))
            .collect::<Vec<_>>()
    };
    let in_place = reasons(&Engine {
        unvalidated: false,
        in_place: true,
    });
    assert_eq!(
        in_place,
        [
            "constraint ck on table app.t depends on `app.f`, which this plan changes in place",
            "constraint ck on table app.t depends on `app.f`, which this plan changes in place",
        ],
    );
    // Negative: an engine that rebuilds its modules keeps the rebuild's words.
    assert_eq!(
        reasons(&MinimalDialect),
        [
            "constraint ck on table app.t depends on `app.f`, which this plan drops",
            "constraint ck on table app.t depends on `app.f`, which this plan rebuilds",
        ],
    );
}

#[test]
fn a_raw_qualified_row_type_matches_its_new_table_name() {
    let part = "a\nb\\c\u{200b}";
    let name = pbps_model::TableName::new("app", part);
    let mut table = pbps_model::Table::default();
    table.columns.insert(
        "value".into(),
        pbps_model::Column::new(pbps_model::ColumnType::simple(format!("app.{part}"))),
    );
    let dialect = pbps_dialect::MinimalDialect;
    assert!(super::names_new_table(&table, &name, &dialect));
    // A literal escape is a different type name from the raw character.
    table.columns["value"].ty = pbps_model::ColumnType::simple(r"app.a\nb\c\u{200b}");
    assert!(!super::names_new_table(&table, &name, &dialect));
}

/// A row write keeps its place ahead of the functions, and a generated column
/// is never one a row names, so a column held for its function ends up behind
/// the write. A question about that column asked after it reads a value changed
/// after the plan's rows, which the PostgreSQL pre-flight leaves unchecked
/// (DEC-3442.12).
#[test]
fn a_generated_column_held_for_its_function_is_added_behind_a_row_write() {
    let table: TableName = "app.items".parse().unwrap();
    let add = |expression: &str| {
        PlannedChange::new(Change::Column(ColumnChange::AddColumn {
            uid: "c_aaaaaa".parse().unwrap(),
            table: table.clone(),
            name: "g".into(),
            column: Box::new(pbps_model::Column {
                value_source: ValueSource::Generated(pbps_model::Generated {
                    expression: expression.into(),
                    stored: true,
                }),
                ..pbps_model::Column::new("integer".parse().unwrap())
            }),
        }))
    };
    let row = || {
        PlannedChange::new(Change::Row(pbps_model::RowChange::InsertRow {
            table: table.clone(),
            key_column: "id".into(),
            identity_key: false,
            key: "1".into(),
            row: Default::default(),
            defaults: Default::default(),
            types: [("n".into(), "integer".parse().unwrap())].into(),
        }))
    };
    let function = || {
        PlannedChange::new(Change::Module(ModuleChange::CreateModule {
            id: "app.twice(integer)".parse().unwrap(),
            module: Box::new(pbps_model::Module {
                kind: pbps_model::ModuleKind::Function,
                definition: "(integer) RETURNS integer LANGUAGE sql IMMUTABLE RETURN $1 * 2".into(),
                description: None,
                options: Default::default(),
            }),
        }))
    };
    let order = |expression: &str| {
        let mut plan = crate::order::propose(ChangeSet {
            changes: vec![add(expression), row(), function()],
        });
        after_their_functions(
            &mut plan,
            &ModuleDeps::new(),
            &Partitions::of(&Schema::default()),
            &pbps_dialect::MinimalDialect,
        )
        .unwrap();
        plan.changes()
            .changes
            .iter()
            .map(|p| {
                if matches!(p.change, Change::Column(_)) {
                    "column"
                } else if matches!(p.change, Change::Row(_)) {
                    "row"
                } else {
                    assert!(matches!(p.change, Change::Module(_)), "{:?}", p.change);
                    "function"
                }
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(order("app.twice(n)"), ["row", "function", "column"]);
    // Negative: one that calls no function the plan creates stays first.
    assert_eq!(order("n * 2"), ["column", "row", "function"]);
}
