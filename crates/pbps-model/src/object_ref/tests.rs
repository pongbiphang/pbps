use super::*;
use crate::ColumnChange;
use crate::RoleChange;
use crate::TableChange;
use crate::diagnostic::Declaration;
use crate::operation::{Origin, Owners, PlanOwners, Spelling};
use crate::{
    Change, Column, IdsFile, Module, ModuleDeps, ModuleKind, PlannedChange, Schema, Table, Uid,
};
use std::collections::{BTreeMap, BTreeSet};

fn reference(s: &str) -> ObjectRef {
    s.parse().unwrap()
}
fn dependencies(rows: &[(&str, &[&str])]) -> ObjectDeps {
    ObjectDeps(
        rows.iter()
            .map(|(owner, targets)| {
                (
                    reference(owner),
                    targets.iter().map(|s| reference(s)).collect(),
                )
            })
            .collect(),
    )
}
fn module(kind: ModuleKind) -> Module {
    Module {
        kind,
        definition: "SELECT 1".into(),
        description: None,
        options: Default::default(),
    }
}
fn table() -> Table {
    let mut column = Column::new("integer".parse().unwrap()).not_null();
    column.value_source = crate::ValueSource::Default("1".into());
    Table {
        columns: [("x".into(), column)].into(),
        ..Table::default()
    }
}
fn fixture() -> Schema {
    let mut t = table();
    t.primary_key = Some(serde_json::from_str(r#"{"columns":["x"]}"#).unwrap());
    t.unique.insert(
        "u".into(),
        serde_json::from_str(r#"{"columns":["x"]}"#).unwrap(),
    );
    t.foreign_keys.insert(
        "fk".into(),
        serde_json::from_str(
            r#"{"columns":["x"],"references_table":"app.t","references_columns":["x"]}"#,
        )
        .unwrap(),
    );
    t.checks.insert(
        "same".into(),
        crate::CheckConstraint {
            expression: "x > 0".into(),
        },
    );
    t.indexes.insert(
        "same".into(),
        serde_json::from_str(r#"{"columns":[{"name":"x"}]}"#).unwrap(),
    );
    t.row_policies
        .insert("p".into(), serde_json::from_str("{}").unwrap());
    t.computed.insert(
        "c".into(),
        serde_json::from_str(r#"{"expression":"x+1"}"#).unwrap(),
    );
    let mut serial = Column::new("integer".parse().unwrap());
    serial.value_source = crate::ValueSource::Sequence(crate::OwnedSequence::serial());
    t.columns.insert("id".into(), serial);
    let mut generation = Column::new("integer".parse().unwrap());
    generation.value_source = crate::ValueSource::Generated(crate::Generated {
        expression: "x+1".into(),
        stored: true,
    });
    t.columns.insert("g".into(), generation);
    let mut view = module(ModuleKind::View);
    view.options.indexes = t.indexes.clone();
    Schema {
        type_descriptions: Default::default(),
        extensions: Default::default(),
        search: Default::default(),
        sequences: Default::default(),
        tables: [("app.t".parse().unwrap(), t)].into(),
        types: [(
            "app.d".parse().unwrap(),
            crate::ManagedType::Domain {
                base: "integer".parse().unwrap(),
                not_null: true,
                default: Some("1".into()),
                checks: [("ck".into(), "VALUE > 0".into())].into(),
                collation: None,
            },
        )]
        .into(),
        modules: [
            ("app.v".parse().unwrap(), view),
            (
                "app.f(integer)".parse().unwrap(),
                module(ModuleKind::Function),
            ),
        ]
        .into(),
        roles: [("reader".into(), Default::default())].into(),
    }
}

#[test]
fn every_prefix_has_one_typed_identity_and_round_trips() {
    for s in [
        "app.v",
        "app.f(integer)",
        "app.t.tr",
        "table::app.t",
        "column::app.t.x",
        "module::app.v",
        "module::app.f(integer)",
        "module::table::app.v",
        "type::app.d",
        "role::reader",
        "default::app.t.x",
        "generation::app.t.g",
        "sequence::app.t.id",
        "not_null::app.t.x",
        "default::type::app.d",
        "not_null::type::app.d",
        "check::type::app.d.ck",
        "index::app.t.same",
        "index::module::app.v.same",
        "check::app.t.same",
        "unique::app.t.u",
        "foreign_key::app.t.fk",
        "primary_key::app.t",
        "policy::app.t.p",
        "row_security::app.t",
    ] {
        let r = reference(s);
        assert_eq!(reference(&r.raw()), r, "{s}");
    }
    assert_ne!(
        reference("index::app.t.same"),
        reference("check::app.t.same")
    );
    assert_eq!(reference("app.t.tr"), reference("module::app.t.tr"));
    for bad in [
        "table::",
        "column::app.t",
        "type::",
        "unknown::app.v",
        "index::app.t.",
        "index::app.t",
        "role::",
        "::app.t",
        "a..b",
        "module::app",
        "generation::app.t.",
    ] {
        assert!(bad.parse::<ObjectRef>().is_err(), "{bad}");
    }
    assert!(
        "unknown::app.v"
            .parse::<ObjectRef>()
            .unwrap_err()
            .to_string()
            .contains("unknown reference prefix")
    );
    assert!(
        "index::app.t."
            .parse::<ObjectRef>()
            .unwrap_err()
            .to_string()
            .contains("empty member")
    );
}

#[test]
fn structured_escape_preserves_every_local_name_without_a_second_grammar() {
    let atoms = [
        "a", ".", "::", "\"", "'", "\n", "\r", "\u{1b}", "\\", "é", "表", "null", "[a,b]",
    ];
    for a in atoms {
        for b in atoms {
            let name = format!("{a}{b}");
            for part in [
                PartKey::Index(name.clone().into()),
                PartKey::Check(name.clone().into()),
                PartKey::Unique(name.clone().into()),
                PartKey::ForeignKey(name.clone().into()),
                PartKey::Policy(name.clone()),
                PartKey::Computed(name.clone().into()),
            ] {
                let r = ObjectRef {
                    root: Root::Table("app.t".parse().unwrap()),
                    part: Selector::Part(part),
                };
                assert_eq!(reference(&r.raw()), r, "{r:?}");
            }
        }
    }
    let r = ObjectRef {
        root: Root::Table("app.t".parse().unwrap()),
        part: Selector::Part(PartKey::Index("a.b".into())),
    };
    assert!(r.raw().starts_with("object::"));
    for bad in [
        r#"object::{"root":{"table":"app.t"},"part":{"index":""}}"#,
        r#"object::{"root":{"table":"app.t"},"part":{"index":"x","check":"y"}}"#,
        r#"object::{"root":{"role":""},"part":"whole"}"#,
        r#"object::{"root":{"table":"app.t"},"part":{"index":"x","index":"y"}}"#,
        r#"object::{"root":{"table":"app.t"},"part":"imaginary"}"#,
        r#"object::{"root":{"table":"app.t"},"part":"whole","other":1}"#,
    ] {
        assert!(bad.parse::<ObjectRef>().is_err(), "{bad}");
    }
}

#[test]
fn the_registry_enumerates_every_declared_surface_in_one_index() {
    let schema = fixture();
    let registry = Registry::new(&schema);
    for s in [
        "table::app.t",
        "column::app.t.x",
        "column::app.t.c",
        "default::app.t.x",
        "generation::app.t.g",
        "generation::app.t.c",
        "sequence::app.t.id",
        "not_null::app.t.x",
        "primary_key::app.t",
        "unique::app.t.u",
        "foreign_key::app.t.fk",
        "check::app.t.same",
        "index::app.t.same",
        "policy::app.t.p",
        "row_security::app.t",
        "type::app.d",
        "default::type::app.d",
        "not_null::type::app.d",
        "check::type::app.d.ck",
        "module::app.v",
        "module::app.f(integer)",
        "index::module::app.v.same",
        "role::reader",
    ] {
        assert!(registry.declaration(&reference(s)).is_ok(), "{s}");
    }
    assert_eq!(
        registry
            .declaration(&reference("default::app.t.x"))
            .unwrap(),
        &Declaration::Table("app.t".parse().unwrap())
    );
    assert!(matches!(
        registry.declaration(&reference("default::app.t.id")),
        Err(Problem::MissingPart(_))
    ));
    assert!(matches!(
        registry.declaration(&reference("sequence::app.t.x")),
        Err(Problem::MissingPart(_))
    ));
    assert!(matches!(
        registry.declaration(&reference("check::app.missing.ck")),
        Err(Problem::UnknownTarget(_))
    ));
    let wrong = ObjectRef {
        root: Root::Table("app.t".parse().unwrap()),
        part: Selector::Default,
    };
    assert!(matches!(
        registry.declaration(&wrong),
        Err(Problem::WrongSelector(_))
    ));
}

#[test]
fn owner_target_duplicate_self_and_cycle_failures_are_distinct() {
    let schema = fixture();
    let registry = Registry::new(&schema);
    for (deps, check) in [
        (dependencies(&[("app.absent", &["app.v"])]), "owner"),
        (dependencies(&[("app.v", &["app.absent"])]), "target"),
        (dependencies(&[("app.v", &["default::app.t.id"])]), "part"),
        (dependencies(&[("app.v", &["app.v"])]), "itself"),
        (
            dependencies(&[("app.v", &[]), ("module::app.v", &[])]),
            "duplicate",
        ),
    ] {
        let problems = registry.validate(&deps, None);
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].to_string().contains(check), "{problems:?}");
    }
    let deps = dependencies(&[
        ("app.v", &["table::app.t"]),
        ("table::app.t", &["type::app.d"]),
        ("type::app.d", &["app.v"]),
        ("role::reader", &["app.v"]),
    ]);
    let problems = registry.validate(&deps, None);
    let [Problem::Cycle(legs)] = problems.as_slice() else {
        panic!("{problems:?}")
    };
    assert_eq!(legs.len(), 3);
    let text = problems[0].to_string();
    for name in ["module::app.v", "table::app.t", "type::app.d"] {
        assert!(text.contains(name), "{text}");
    }
    assert!(!text.contains("reader"));
    assert!(
        registry
            .validate(
                &dependencies(&[
                    ("app.v", &["table::app.t"]),
                    ("table::app.t", &["type::app.d"])
                ]),
                None
            )
            .is_empty()
    );
    let computed_alias = ObjectRef {
        root: Root::Table("app.t".parse().unwrap()),
        part: Selector::Part(PartKey::Computed("c".into())),
    };
    let same_generation = ObjectDeps(vec![(
        computed_alias,
        [reference("generation::app.t.c")].into(),
    )]);
    assert!(matches!(
        registry.validate(&same_generation, None).as_slice(),
        [Problem::SelfDependency(_)]
    ));
    // Different facets of the same root are legal; no whole-table self shortcut.
    assert!(
        registry
            .validate(
                &dependencies(&[("default::app.t.x", &["column::app.t.x"])]),
                None
            )
            .is_empty()
    );
}

fn normalize(r: &ObjectRef) -> ObjectRef {
    let mut r = r.clone();
    if let Root::Module(id) = &r.root {
        let spelling = id.raw().to_string().replace("(int)", "(integer)");
        r.root = Root::Module(spelling.parse().unwrap());
    }
    r
}

#[test]
fn declaration_ambiguity_and_duplicate_owners_are_checked_after_normalization() {
    let mut schema = fixture();
    let deps = dependencies(&[
        ("app.f(int)", &["app.v"]),
        ("app.f(integer)", &["table::app.t"]),
    ]);
    assert!(
        Registry::new(&schema)
            .declaration(&reference("app.f(int)"))
            .is_err()
    );
    let registry = Registry::normalized(&schema, normalize);
    assert!(matches!(
        registry.validate(&deps, None).as_slice(),
        [Problem::DuplicateOwner(_)]
    ));
    schema
        .modules
        .insert("app.f(int)".parse().unwrap(), module(ModuleKind::Function));
    assert!(
        Registry::new(&schema)
            .validate(&dependencies(&[("app.v", &["app.f(int)"])]), None)
            .is_empty()
    );
    let registry = Registry::normalized(&schema, normalize);
    assert!(matches!(
        registry
            .validate(&dependencies(&[("app.v", &["app.f(int)"])]), None)
            .as_slice(),
        [Problem::Ambiguous(_)]
    ));
}

#[test]
fn typed_collisions_and_external_assumptions_never_become_guessed_local_targets() {
    let mut schema = fixture();
    schema
        .modules
        .insert("table::app.t".parse().unwrap(), module(ModuleKind::View));
    let registry = Registry::new(&schema);
    let external = [(
        "otherdb.dbo.t".parse().unwrap(),
        crate::dependency::Dependency {
            kind: crate::dependency::DependencyKind::Table,
            columns: BTreeMap::new(),
        },
    )]
    .into();
    assert!(
        registry
            .parse("table::app.t", &external)
            .unwrap_err()
            .contains("ambiguous")
    );
    assert_eq!(
        registry.parse("module::table::app.t", &external).unwrap(),
        reference("module::table::app.t")
    );
    let object = r#"object::{"root":{"table":"app.t"},"part":"whole"}"#;
    assert_eq!(
        registry.parse(object, &external).unwrap(),
        reference("table::app.t")
    );
    let rendered = registry.render(&reference("table::app.t")).unwrap();
    assert!(rendered.starts_with("object::"));
    assert_eq!(
        registry.parse(&rendered, &external).unwrap(),
        reference("table::app.t")
    );
    let error = registry
        .parse("table::otherdb.dbo.t", &external)
        .unwrap_err();
    assert!(error.contains("in another database"), "{error}");
    assert!(
        error.contains("deploy its prerequisite there first"),
        "{error}"
    );
    assert!(
        registry
            .parse("module::otherdb.dbo.t", &external)
            .unwrap_err()
            .contains("in another database")
    );
    // The three components of a local column or trigger are not database qualification.
    assert_eq!(
        registry.parse("column::app.t.x", &external).unwrap(),
        reference("column::app.t.x")
    );
    assert_eq!(
        registry.parse("module::app.t.tr", &external).unwrap(),
        reference("app.t.tr")
    );
    assert!(
        registry
            .parse("unknown::app.v", &external)
            .unwrap_err()
            .contains("unknown reference prefix")
    );
}

/// One rule writes a reference, and `render` only adds the declaration check:
/// a writer must still be able to write a target the schema does not declare,
/// which validation names.
#[test]
fn spell_is_what_parse_reads_back_and_render_adds_only_the_declaration_check() {
    let mut schema = fixture();
    let ambiguous = reference("table::app.t");
    let plain = reference("app.v");
    let registry = Registry::new(&schema);
    // No view named `t` in the schema `table::app`: the shorthand reads back.
    assert_eq!(registry.spell(&ambiguous), "table::app.t");
    // A whole module keeps its bare spelling, so an older list keeps its bytes.
    assert_eq!(registry.spell(&plain), "app.v");
    schema
        .modules
        .insert("table::app.t".parse().unwrap(), module(ModuleKind::View));
    let registry = Registry::new(&schema);
    let spelled = registry.spell(&ambiguous);
    assert!(spelled.starts_with("object::"), "{spelled}");
    assert_eq!(registry.parse(&spelled, &Default::default()), Ok(ambiguous));
    // The view itself is not spelled bare: the bare name is the table's spelling.
    assert_eq!(
        registry.spell(&reference("module::table::app.t")),
        "module::table::app.t"
    );
    // Negative: `render` refuses what the schema does not declare, `spell` does not.
    let gone = reference("table::app.gone");
    assert!(registry.render(&gone).is_err());
    assert_eq!(registry.spell(&gone), "table::app.gone");
}

#[test]
fn every_legacy_module_identity_family_round_trips_without_wire_changes() {
    let mut names = vec![
        "app.v".to_owned(),
        "app.t.tr".into(),
        "table::app.v".into(),
        "unknown::app.v".into(),
        "app.f()".into(),
        "app.f( INTEGER )".into(),
        "app.f(numeric(12, 2),app.mood[],\"App\".\"a,b\")".into(),
        "app.f(timestamp with time zone, double precision)".into(),
    ];
    for schema in ["app", "quoted schema", "表", "a\nb", "x::y"] {
        for local in ["v", "a b", "é", "null", "a\r\u{1b}"] {
            names.push(format!("{schema}.{local}"));
            names.push(format!("{schema}.{local}.tr"));
        }
    }
    let ids: BTreeSet<ModuleId> = names.iter().map(|s| s.parse().unwrap()).collect();
    let deps: ModuleDeps = ids.iter().map(|id| (id.clone(), ids.clone())).collect();
    let before = serde_json::to_vec(&deps).unwrap();
    let refs = ObjectDeps::from_legacy(&deps);
    assert_eq!(serde_json::to_vec(&refs.modules()).unwrap(), before);
    for id in &ids {
        let r = ObjectRef::legacy(&id.raw().to_string()).unwrap();
        assert_eq!(r.legacy_spelling().unwrap(), id.raw().to_string());
        assert_eq!(reference(&r.raw()), r);
    }
    let empty: ModuleDeps = [("app.empty".parse().unwrap(), BTreeSet::new())].into();
    assert_eq!(ObjectDeps::from_legacy(&empty).modules(), empty);
    // A non-module reference is not in the module view, and a duplicate owner
    // has no wire form.
    assert!(
        dependencies(&[("app.v", &["table::app.t"])]).modules()[&"app.v".parse().unwrap()]
            .is_empty()
    );
    assert!(ObjectEdges::from_deps(&dependencies(&[("app.v", &[]), ("app.v", &[])])).is_err());
}

#[test]
fn renames_keep_recorded_edges_and_reused_addresses_have_new_anchors() {
    let old: TableName = "app.old".parse().unwrap();
    let new: TableName = "app.new".parse().unwrap();
    let tu: Uid = "t_aaaaaa".parse().unwrap();
    let cu: Uid = "c_aaaaaa".parse().unwrap();
    let replacement: Uid = "t_bbbbbb".parse().unwrap();
    let replacement_column: Uid = "c_bbbbbb".parse().unwrap();
    let base_ids = IdsFile {
        tables: [(tu.clone(), old.clone())].into(),
        columns: [(cu.clone(), old.column("x"))].into(),
        ..Default::default()
    };
    let goal_ids = IdsFile {
        tables: [
            (tu.clone(), new.clone()),
            (replacement.clone(), old.clone()),
        ]
        .into(),
        columns: [
            (cu.clone(), new.column("y")),
            (replacement_column, old.column("x")),
        ]
        .into(),
        ..Default::default()
    };
    let changes = vec![
        PlannedChange::new(Change::Table(TableChange::RenameTable {
            uid: tu,
            from: old.clone(),
            to: new.clone(),
            defaults: vec![],
        })),
        PlannedChange::new(Change::Column(ColumnChange::RenameColumn {
            uid: cu,
            table: new.clone(),
            from: "x".into(),
            to: "y".into(),
            table_was: Some(old.clone()),
        })),
        PlannedChange::new(Change::Table(TableChange::CreateTable {
            uid: replacement,
            name: old.clone(),
            table: Box::new(table()),
            beside_default: None,
            moves_at_most: None,
        })),
    ];
    let names = crate::plan_names::PlanNames::of(&changes, &goal_ids).unwrap();
    let owners = PlanOwners::new(names, &base_ids, &goal_ids);
    let base = Schema {
        tables: [(old.clone(), table())].into(),
        ..Default::default()
    };
    let mut renamed = table();
    let column = renamed.columns.shift_remove("x").unwrap();
    renamed.columns.insert("y".into(), column);
    let goal = Schema {
        tables: [(new.clone(), renamed), (old.clone(), table())].into(),
        ..Default::default()
    };
    let before = Registry::new(&base)
        .bind(&reference("default::app.old.x"), &owners, Spelling::Base)
        .unwrap();
    let after = Registry::new(&goal)
        .bind(&reference("default::app.new.y"), &owners, Spelling::Final)
        .unwrap();
    assert_eq!(before, after);
    assert_eq!(
        before.root,
        BoundRoot::Recorded(base_ids.columns.keys().next().unwrap().clone())
    );
    assert_ne!(
        before,
        Registry::new(&goal)
            .bind(&reference("default::app.old.x"), &owners, Spelling::Final)
            .unwrap()
    );
    let intermediate = Schema {
        tables: [(new, table())].into(),
        ..Default::default()
    };
    let at = Origin::Whole(1).spelling();
    assert_eq!(
        before,
        Registry::new(&intermediate)
            .bind(&reference("default::app.new.x"), &owners, at)
            .unwrap()
    );
    assert!(
        Registry::new(&goal)
            .bind(&reference("default::app.new.y"), &owners, at)
            .is_err()
    );
}

#[test]
fn missing_recorded_identity_is_an_error_even_for_a_declared_surface() {
    let schema = fixture();
    let ids = IdsFile::default();
    let names = crate::plan_names::PlanNames::of(&[], &ids).unwrap();
    let owners = PlanOwners::new(names, &ids, &ids);
    for s in [
        "table::app.t",
        "column::app.t.x",
        "type::app.d",
        "role::reader",
    ] {
        assert!(
            matches!(
                Registry::new(&schema).bind(&reference(s), &owners, Spelling::Final),
                Err(Problem::Unrecorded { .. })
            ),
            "{s}"
        );
    }
    assert!(
        Registry::new(&schema)
            .bind(&reference("app.v"), &owners, Spelling::Final)
            .is_ok()
    );
}

#[test]
fn self_dependency_compares_bound_identity_rather_than_spelled_names() {
    struct Alias(Uid);
    impl Owners for Alias {
        fn table(&self, _: &TableName, _: Spelling) -> Result<Uid, crate::operation::OwnerError> {
            Ok(self.0.clone())
        }
        fn column(&self, _: &ColumnRef, _: Spelling) -> Result<Uid, crate::operation::OwnerError> {
            unreachable!()
        }
        fn role(&self, _: &RoleName, _: Spelling) -> Result<Uid, crate::operation::OwnerError> {
            unreachable!()
        }
    }
    let schema = Schema {
        tables: [
            ("app.a".parse().unwrap(), table()),
            ("app.b".parse().unwrap(), table()),
        ]
        .into(),
        ..Default::default()
    };
    let registry = Registry::new(&schema);
    let deps = dependencies(&[("table::app.a", &["table::app.b"])]);
    assert!(registry.validate(&deps, None).is_empty());
    let aliases = Alias("t_aaaaaa".parse().unwrap());
    assert!(matches!(
        registry
            .validate(&deps, Some((&aliases, Spelling::Final)))
            .as_slice(),
        [Problem::SelfDependency(_)]
    ));
}

#[test]
fn inherited_columns_follow_the_parent_column_uid_through_renames() {
    let parent: TableName = "app.parent".parse().unwrap();
    let renamed: TableName = "app.renamed".parse().unwrap();
    let child: TableName = "app.child".parse().unwrap();
    let parent_uid: Uid = "t_aaaaaa".parse().unwrap();
    let child_uid: Uid = "t_bbbbbb".parse().unwrap();
    let column_uid: Uid = "c_aaaaaa".parse().unwrap();
    let base_ids = IdsFile {
        tables: [
            (parent_uid.clone(), parent.clone()),
            (child_uid.clone(), child.clone()),
        ]
        .into(),
        columns: [(column_uid.clone(), parent.column("x"))].into(),
        ..Default::default()
    };
    let goal_ids = IdsFile {
        tables: [
            (parent_uid.clone(), renamed.clone()),
            (child_uid, child.clone()),
        ]
        .into(),
        columns: [(column_uid.clone(), renamed.column("y"))].into(),
        ..Default::default()
    };
    let changes = [
        PlannedChange::new(Change::Table(TableChange::RenameTable {
            uid: parent_uid,
            from: parent.clone(),
            to: renamed.clone(),
            defaults: vec![],
        })),
        PlannedChange::new(Change::Column(ColumnChange::RenameColumn {
            uid: column_uid,
            table: renamed.clone(),
            from: "x".into(),
            to: "y".into(),
            table_was: Some(parent.clone()),
        })),
    ];
    let owners = PlanOwners::new(
        crate::plan_names::PlanNames::of(&changes, &goal_ids).unwrap(),
        &base_ids,
        &goal_ids,
    );
    let partition = |parent| Table {
        partition_of: Some(crate::PartitionOf {
            parent,
            bound: crate::PartitionBound::Default,
            columns: Default::default(),
        }),
        ..Default::default()
    };
    let base = Schema {
        tables: [
            (parent.clone(), table()),
            (child.clone(), partition(parent)),
        ]
        .into(),
        ..Default::default()
    };
    let mut goal_parent = table();
    let c = goal_parent.columns.shift_remove("x").unwrap();
    goal_parent.columns.insert("y".into(), c);
    let goal = Schema {
        tables: [(renamed.clone(), goal_parent), (child, partition(renamed))].into(),
        ..Default::default()
    };
    let before = Registry::new(&base)
        .bind(&reference("default::app.child.x"), &owners, Spelling::Base)
        .unwrap();
    let after = Registry::new(&goal)
        .bind(&reference("default::app.child.y"), &owners, Spelling::Final)
        .unwrap();
    assert_eq!(before, after);
    assert!(
        matches!(&after.root, BoundRoot::InheritedColumn { table, column }
        if table == base_ids.table_uid(&"app.child".parse().unwrap()).unwrap()
        && column == base_ids.columns.keys().next().unwrap())
    );
    assert!(
        Registry::new(&goal)
            .declaration(&reference("column::app.child.x"))
            .is_err()
    );
}

#[test]
fn type_role_and_table_scoped_module_anchors_keep_their_recorded_identity() {
    let mut base = fixture();
    base.modules
        .insert("app.t.tr".parse().unwrap(), module(ModuleKind::Trigger));
    let mut goal = base.clone();
    let ty = goal.types.remove(&"app.d".parse().unwrap()).unwrap();
    goal.types.insert("app.renamed_d".parse().unwrap(), ty);
    let role = goal.roles.remove("reader").unwrap();
    goal.roles.insert("renamed_reader".into(), role);
    let table = goal.tables.remove(&"app.t".parse().unwrap()).unwrap();
    goal.tables.insert("app.renamed_t".parse().unwrap(), table);
    let trigger = goal.modules.remove(&"app.t.tr".parse().unwrap()).unwrap();
    goal.modules
        .insert("app.renamed_t.tr".parse().unwrap(), trigger);
    let base_ids = IdsFile {
        tables: [("t_aaaaaa".parse().unwrap(), "app.t".parse().unwrap())].into(),
        types: [("y_aaaaaa".parse().unwrap(), "app.d".parse().unwrap())].into(),
        roles: [("r_aaaaaa".parse().unwrap(), "reader".into())].into(),
        ..Default::default()
    };
    let goal_ids = IdsFile {
        tables: [(
            "t_aaaaaa".parse().unwrap(),
            "app.renamed_t".parse().unwrap(),
        )]
        .into(),
        types: [(
            "y_aaaaaa".parse().unwrap(),
            "app.renamed_d".parse().unwrap(),
        )]
        .into(),
        roles: [("r_aaaaaa".parse().unwrap(), "renamed_reader".into())].into(),
        ..Default::default()
    };
    let changes = [
        PlannedChange::new(Change::Table(TableChange::RenameTable {
            uid: "t_aaaaaa".parse().unwrap(),
            from: "app.t".parse().unwrap(),
            to: "app.renamed_t".parse().unwrap(),
            defaults: vec![],
        })),
        PlannedChange::new(Change::Role(RoleChange::RenameRole {
            uid: "r_aaaaaa".parse().unwrap(),
            from: "reader".into(),
            to: "renamed_reader".into(),
        })),
    ];
    let owners = PlanOwners::new(
        crate::plan_names::PlanNames::of(&changes, &goal_ids).unwrap(),
        &base_ids,
        &goal_ids,
    );
    for (before, after) in [
        ("type::app.d", "type::app.renamed_d"),
        ("role::reader", "role::renamed_reader"),
        ("app.t.tr", "app.renamed_t.tr"),
        ("index::app.t.same", "index::app.renamed_t.same"),
    ] {
        assert_eq!(
            Registry::new(&base)
                .bind(&reference(before), &owners, Spelling::Base)
                .unwrap(),
            Registry::new(&goal)
                .bind(&reference(after), &owners, Spelling::Final)
                .unwrap()
        );
    }
    assert!(
        Registry::new(&goal)
            .bind(&reference("type::app.d"), &owners, Spelling::Final)
            .is_err()
    );
}

#[test]
fn diagnostic_references_escape_controls_once_without_changing_identity() {
    let r = ObjectRef::legacy("a\nb.v").unwrap();
    assert_eq!(r.shown().to_string(), "module::a\\nb.v");
    assert_eq!(r.legacy_spelling().unwrap(), "a\nb.v");
    for problem in [
        Problem::UnknownOwner(r.clone()),
        Problem::MissingPart(r.clone()),
        Problem::Cycle(vec![(r.clone(), reference("app.v"))]),
    ] {
        let text = problem.to_string();
        assert!(text.contains("module::a\\nb.v"), "{text}");
        assert!(!text.contains('\n'));
    }
}

mod partitions;

/// The wire form a selector has, written as the type the schema is derived
/// from. The match is exhaustive on purpose: a new selector or part key does
/// not compile here until the schema mirror has an arm for it (#2412).
fn mirror(selector: &Selector) -> SelectorWire {
    let named = |n: &str| n.to_owned();
    match selector {
        Selector::Whole => SelectorWire::Whole,
        Selector::Default => SelectorWire::Default,
        Selector::Generation => SelectorWire::Generation,
        Selector::Sequence => SelectorWire::Sequence,
        Selector::NotNull => SelectorWire::NotNull,
        Selector::Part(part) => match part {
            PartKey::PrimaryKey => SelectorWire::PrimaryKey,
            PartKey::RowSecurity => SelectorWire::RowSecurity,
            PartKey::Unique(n) => SelectorWire::Unique(named(n.raw())),
            PartKey::ForeignKey(n) => SelectorWire::ForeignKey(named(n.raw())),
            PartKey::Check(n) => SelectorWire::Check(named(n.raw())),
            PartKey::Exclusion(n) => SelectorWire::Exclusion(named(n.raw())),
            PartKey::Index(n) => SelectorWire::Index(named(n.raw())),
            PartKey::Computed(n) => SelectorWire::Computed(named(n.raw())),
            PartKey::Policy(n) => SelectorWire::Policy(n.clone()),
        },
    }
}

fn every_selector() -> Vec<Selector> {
    let n = |s: &str| s.into();
    vec![
        Selector::Whole,
        Selector::Default,
        Selector::Generation,
        Selector::Sequence,
        Selector::NotNull,
        Selector::Part(PartKey::PrimaryKey),
        Selector::Part(PartKey::RowSecurity),
        Selector::Part(PartKey::Unique(n("u"))),
        Selector::Part(PartKey::ForeignKey(n("f"))),
        Selector::Part(PartKey::Check(n("c"))),
        Selector::Part(PartKey::Exclusion(n("x"))),
        Selector::Part(PartKey::Index(n("i"))),
        Selector::Part(PartKey::Computed("k".into())),
        Selector::Part(PartKey::Policy("p".into())),
    ]
}

/// The mirror is what the published schema of a selector is derived from, so
/// it has to be the codec's own output. A kind named in the codec and not in
/// the mirror would be a selector the fingerprint cannot see.
#[test]
fn a_selectors_schema_describes_what_its_codec_writes() {
    for selector in every_selector() {
        let wire = serde_json::to_value(&selector).unwrap();
        assert_eq!(wire, serde_json::to_value(mirror(&selector)).unwrap());
        assert_eq!(serde_json::from_value::<Selector>(wire).unwrap(), selector);
    }
}

#[test]
fn a_selectors_schema_has_one_branch_per_wire_form() {
    let schema = schemars::schema_for!(Selector).to_value();
    let branches = schema["oneOf"].as_array().expect("an enum schema");
    // Seven kinds with no name share one `enum` branch; seven carry a name.
    assert_eq!(branches.len(), 1 + 7, "{schema}");
    let unit = branches
        .iter()
        .find_map(|b| b["enum"].as_array())
        .expect("the nameless kinds are one enum");
    assert_eq!(unit.len(), 7, "{schema}");
}

fn legacy(rows: &[(&str, &[&str])]) -> ModuleDeps {
    ObjectDeps(
        rows.iter()
            .map(|(o, t)| (reference(o), t.iter().map(|s| reference(s)).collect()))
            .collect(),
    )
    .modules()
}

#[test]
fn the_module_view_keeps_module_edges_and_leaves_the_rest_to_the_contract() {
    let deps = dependencies(&[
        ("module::app.v", &["module::app.f(integer)", "table::app.t"]),
        ("table::app.t", &["module::app.v"]),
    ]);
    assert!(!deps.is_legacy());
    assert_eq!(
        deps.modules(),
        legacy(&[("module::app.v", &["module::app.f(integer)"])])
    );
    // Negative: a module-only set is its own view and is legacy.
    let only = dependencies(&[("module::app.v", &["module::app.f(integer)"])]);
    assert!(only.is_legacy());
    assert_eq!(ObjectEdges::from_deps(&only).unwrap().to_deps(), only);
}

#[test]
fn the_merged_view_is_derived_once_from_declared_and_recorded_apart() {
    let schema = fixture();
    let mut annotations = Annotations::default();
    annotations.declare_module(
        "app.v".parse().unwrap(),
        ["app.f(integer)".parse().unwrap()].into(),
    );
    annotations.record(dependencies(&[
        // A module no longer declared keeps its recorded edge for its drop...
        ("module::app.gone", &["module::app.f(integer)"]),
        // ...but a declared one owns its current list: the old edge is gone.
        ("module::app.v", &["module::app.gone"]),
    ]));
    let merged = annotations.modules(&schema);
    assert_eq!(
        merged,
        legacy(&[
            ("module::app.v", &["module::app.f(integer)"]),
            ("module::app.gone", &["module::app.f(integer)"]),
        ])
    );
    // The baseline view is the opposite: what was recorded wins.
    assert_eq!(
        annotations
            .baseline()
            .declared
            .modules()
            .get(&"app.v".parse().unwrap()),
        Some(&["app.gone".parse().unwrap()].into())
    );
    // Negative: the sets stay apart; the merge is not stored in either.
    assert_eq!(annotations.declared.0.len(), 1);
    assert_eq!(annotations.recorded.0.len(), 2);
}

#[test]
fn only_a_non_module_reference_makes_the_input_extended() {
    let mut annotations = Annotations::default();
    assert!(!annotations.is_extended());
    annotations.declare_module("app.v".parse().unwrap(), BTreeSet::new());
    assert!(!annotations.is_extended());
    annotations.recorded = dependencies(&[("module::app.v", &["table::app.t"])]);
    assert!(annotations.is_extended(), "a recorded reference counts too");
}

#[test]
fn the_wire_carries_a_non_module_edge_and_reads_it_back_equal() {
    let annotations = Annotations {
        // Listed against the sorted order, so the wire sorts them.
        declared: dependencies(&[
            ("module::app.v", &["table::app.t", "module::app.f(integer)"]),
            ("table::app.t", &["module::app.v"]),
        ]),
        ..Default::default()
    };
    let wire = annotations.wire().unwrap();
    assert_eq!(wire.len(), 3);
    assert_eq!(wire.iter().next().unwrap().owner, reference("table::app.t"));
    let json = serde_json::to_string(&wire).unwrap();
    let back: ObjectEdges = serde_json::from_str(&json).unwrap();
    assert_eq!(back, wire);
    // The in-memory form comes back grouped by owner in the saved order.
    assert_eq!(
        back.to_deps(),
        dependencies(&[
            ("table::app.t", &["module::app.v"]),
            ("module::app.v", &["table::app.t", "module::app.f(integer)"]),
        ])
    );
    // Negative: the owner of a mixed edge is not lost to the module view.
    assert!(!annotations.declared.is_legacy());
}

/// The saved order is the derived order of a reference, which follows the
/// variant order of `Root`. Reordering the variants would reorder every saved
/// list and make old rows unreadable as non-canonical, so it is pinned here.
#[test]
fn the_wire_order_follows_the_root_variants() {
    let by_kind = [
        "role::reader",
        "module::app.v",
        "type::app.d",
        "column::app.t.x",
        "table::app.t",
    ];
    let wire = ObjectEdges::from_deps(&dependencies(
        &by_kind.map(|owner| (owner, &["table::app.z"][..])),
    ))
    .unwrap();
    let owners: Vec<_> = wire.iter().map(|e| e.owner.raw()).collect();
    assert_eq!(
        owners,
        [
            "table::app.t",
            "column::app.t.x",
            "type::app.d",
            "module::app.v",
            "role::reader"
        ]
    );
    // Negative: the same edges listed in the saved order are the same list.
    let again = ObjectEdges::from_deps(&dependencies(
        &owners
            .iter()
            .map(|o| (o.as_str(), &["table::app.z"][..]))
            .collect::<Vec<_>>(),
    ))
    .unwrap();
    assert_eq!(again, wire);
}

#[test]
fn a_duplicate_owner_is_refused_by_name_at_the_wire() {
    let annotations = Annotations {
        declared: dependencies(&[("module::app.v", &[]), ("module::app.v", &["table::app.t"])]),
        ..Default::default()
    };
    let why = annotations.wire().unwrap_err();
    assert!(why.contains("module::app.v"), "{why}");
    // Negative: two different owners are fine.
    let two = Annotations {
        declared: dependencies(&[("module::app.v", &[]), ("module::app.w", &["table::app.t"])]),
        ..Default::default()
    };
    assert!(two.wire().is_ok());
}

/// A generic JSON value keeps the last of two members with one name. The list
/// is read straight from the input, so the typed readers still see the repeat.
#[test]
fn a_repeated_member_in_a_saved_edge_is_refused_by_position() {
    let spelled = |r: &str| serde_json::to_string(&reference(r)).unwrap();
    let (t, v, base) = (
        spelled("table::app.t"),
        spelled("module::app.v"),
        spelled("module::app.base"),
    );
    let refused = |text: String| {
        serde_json::from_str::<ObjectEdges>(&text)
            .unwrap_err()
            .to_string()
    };
    // A member of the pair twice, in the second edge.
    let why = refused(format!(
        r#"[{{"owner":{t},"target":{v}}},{{"owner":{v},"owner":{v},"target":{base}}}]"#
    ));
    assert!(
        why.contains("`object_deps` edge 1") && why.contains("duplicate field `owner`"),
        "{why}"
    );
    // A member of a reference twice, in the first edge.
    let twice = t.replacen(r#""part":"#, r#""part":"whole","part":"#, 1);
    assert_ne!(twice, t, "the reference has a `part` member to repeat");
    let why = refused(format!(r#"[{{"owner":{twice},"target":{v}}}]"#));
    assert!(
        why.contains("`object_deps` edge 0") && why.contains("duplicate field `part`"),
        "{why}"
    );
    // Negative: the same two edges with every member once are read.
    let once = format!(r#"[{{"owner":{t},"target":{v}}},{{"owner":{v},"target":{base}}}]"#);
    assert_eq!(serde_json::from_str::<ObjectEdges>(&once).unwrap().len(), 2);
}

#[test]
fn only_findings_about_non_module_references_are_extended_problems() {
    let schema = fixture();
    let annotations = Annotations {
        declared: dependencies(&[
            // Module to module: left to the module checks that pin its text.
            ("module::app.v", &["module::app.ghost"]),
            // Not a module: the registry's finding.
            ("module::app.f(integer)", &["table::app.nope"]),
        ]),
        ..Default::default()
    };
    let problems = annotations.extended_problems(&schema);
    assert!(
        problems.iter().any(
            |p| matches!(p, Problem::UnknownTarget(r) if r.shown().to_string() == "table::app.nope")
        ),
        "{problems:?}"
    );
    assert!(
        problems
            .iter()
            .all(|p| !matches!(p, Problem::UnknownTarget(r) if r.module_id().is_some())),
        "{problems:?}"
    );
    // A cycle through a table is the registry's; one only of modules is not.
    let through_table = Annotations {
        declared: dependencies(&[
            ("module::app.v", &["table::app.t"]),
            ("table::app.t", &["module::app.v"]),
        ]),
        ..Default::default()
    };
    assert!(
        through_table
            .extended_problems(&schema)
            .iter()
            .any(|p| matches!(p, Problem::Cycle(_)))
    );
    let modules_only = Annotations {
        declared: dependencies(&[
            ("module::app.v", &["module::app.f(integer)"]),
            ("module::app.f(integer)", &["module::app.v"]),
        ]),
        ..Default::default()
    };
    assert!(modules_only.extended_problems(&schema).is_empty());
}

#[test]
fn an_edge_is_extended_by_its_endpoints_not_by_which_reference_failed() {
    let schema = fixture();
    let unknown = |problems: &[Problem], name: &str| {
        problems
            .iter()
            .filter(|p| matches!(p, Problem::UnknownTarget(r) if r.shown().to_string() == name))
            .count()
    };
    // A table owner and a missing module: no module check sees the edge.
    let mixed = Annotations {
        declared: dependencies(&[("table::app.t", &["module::app.ghost"])]),
        ..Default::default()
    };
    let problems = mixed.extended_problems(&schema);
    assert_eq!(unknown(&problems, "module::app.ghost"), 1, "{problems:?}");
    // The module edge to the same target is the module checks' report; the
    // mixed edge keeps its own, so exactly one finding is extended.
    let both = Annotations {
        declared: dependencies(&[
            ("module::app.v", &["module::app.ghost"]),
            ("table::app.t", &["module::app.ghost"]),
        ]),
        ..Default::default()
    };
    let problems = both.extended_problems(&schema);
    assert_eq!(unknown(&problems, "module::app.ghost"), 1, "{problems:?}");
    // Negative: module-only input gives none, a module-only cycle included.
    let modules_only = Annotations {
        declared: dependencies(&[
            (
                "module::app.v",
                &["module::app.ghost", "module::app.f(integer)"],
            ),
            ("module::app.f(integer)", &["module::app.v"]),
        ]),
        ..Default::default()
    };
    assert!(modules_only.extended_problems(&schema).is_empty());
}

#[test]
fn exclusion_shorthand_round_trips_and_the_registry_declares_it() {
    let mut schema = fixture();
    schema
        .tables
        .get_mut(&"app.t".parse().unwrap())
        .unwrap()
        .exclude
        .insert(
            "e".into(),
            serde_json::from_str(
                r#"{"method":"btree","keys":[{"key":{"name":"x"},"operator":"="}]}"#,
            )
            .unwrap(),
        );
    let registry = Registry::new(&schema);
    let exclusion = reference("exclusion::app.t.e");
    // The shorthand is the spelling now, not the structured fallback.
    assert_eq!(exclusion.raw(), "exclusion::app.t.e");
    assert_eq!(reference(&exclusion.raw()), exclusion);
    assert_eq!(
        registry.declaration(&exclusion).unwrap(),
        &Declaration::Table("app.t".parse().unwrap())
    );
    assert_eq!(registry.render(&exclusion).unwrap(), "exclusion::app.t.e");
    // Negative: a member is required, an undeclared one is a missing part, and
    // a root that has no exclusions takes the selector as the wrong one.
    assert!("exclusion::app.t".parse::<ObjectRef>().is_err());
    assert!(matches!(
        registry.declaration(&reference("exclusion::app.t.nope")),
        Err(Problem::MissingPart(_))
    ));
    assert!(matches!(
        registry.declaration(&reference("exclusion::module::app.v.e")),
        Err(Problem::WrongSelector(_))
    ));
}

/// What the declarations hold and what a snapshot of the database holds of it:
/// the snapshot lacks the table `app.gone`, the domain `app.late`, the module
/// `app.nope` and the check `later` of `app.t`.
fn declared_world() -> (Schema, IdsFile) {
    let mut schema = fixture();
    schema.tables.insert("app.gone".parse().unwrap(), table());
    schema
        .tables
        .get_mut(&"app.t".parse().unwrap())
        .unwrap()
        .checks
        .insert(
            "later".into(),
            crate::CheckConstraint {
                expression: "x > 1".into(),
            },
        );
    schema.types.insert(
        "app.late".parse().unwrap(),
        crate::ManagedType::Domain {
            base: "integer".parse().unwrap(),
            not_null: false,
            default: None,
            checks: [("ck".into(), "VALUE > 0".into())].into(),
            collation: None,
        },
    );
    schema
        .modules
        .insert("app.nope".parse().unwrap(), module(ModuleKind::View));
    let ids = IdsFile {
        tables: [
            ("t_aaaaaa".parse().unwrap(), "app.t".parse().unwrap()),
            ("t_bbbbbb".parse().unwrap(), "app.gone".parse().unwrap()),
        ]
        .into(),
        types: [
            ("y_aaaaaa".parse().unwrap(), "app.d".parse().unwrap()),
            ("y_bbbbbb".parse().unwrap(), "app.late".parse().unwrap()),
        ]
        .into(),
        ..Default::default()
    };
    (schema, ids)
}

fn snapshot_world() -> (Schema, IdsFile) {
    let (mut schema, mut ids) = declared_world();
    schema.tables.remove(&"app.gone".parse().unwrap());
    schema.types.remove(&"app.late".parse().unwrap());
    schema.modules.remove(&"app.nope".parse().unwrap());
    schema
        .tables
        .get_mut(&"app.t".parse().unwrap())
        .unwrap()
        .checks
        .remove("later");
    let gone: crate::TableName = "app.gone".parse().unwrap();
    let late: crate::TypeRef = "app.late".parse().unwrap();
    ids.tables.retain(|_, name| *name != gone);
    ids.types.retain(|_, name| *name != late);
    (schema, ids)
}

/// Edges as `(owner, target)` spellings.
type Pairs = Vec<(String, String)>;

/// The edges a recording of `snapshot` keeps of `rows`, and those it leaves out.
fn held_against(rows: &[(&str, &[&str])], snapshot: &(Schema, IdsFile)) -> (Pairs, Pairs) {
    let (kept, left) = Annotations {
        declared: dependencies(rows),
        ..Default::default()
    }
    .wire_held(&snapshot.0, &snapshot.1)
    .unwrap();
    let pairs = |edges: ObjectEdges| {
        edges
            .iter()
            .map(|e| (e.owner.raw().to_string(), e.target.raw().to_string()))
            .collect::<Vec<_>>()
    };
    (pairs(kept), pairs(left))
}

fn pair(owner: &str, target: &str) -> (String, String) {
    (
        reference(owner).raw().to_string(),
        reference(target).raw().to_string(),
    )
}

/// What is declared, and the edges a snapshot of the database keeps of it.
type Case<'a> = (
    &'a str,
    &'a [(&'a str, &'a [&'a str])],
    &'a [(&'a str, &'a str)],
);

/// A snapshot that left out what the database lacks records no edge the next
/// plan cannot bind (#3341): an object, or a part of one that is held.
#[test]
fn a_recording_keeps_the_edges_its_own_objects_bind_and_no_others() {
    let snapshot = snapshot_world();
    let cases: [Case; 8] = [
        (
            "owner and target held",
            &[("table::app.t", &["module::app.v"])],
            &[("table::app.t", "module::app.v")],
        ),
        (
            "owner not held",
            &[("table::app.gone", &["module::app.v"])],
            &[],
        ),
        (
            "target not held",
            &[("table::app.t", &["module::app.nope"])],
            &[],
        ),
        (
            "one of two targets held",
            &[("table::app.t", &["module::app.v", "module::app.nope"])],
            &[("table::app.t", "module::app.v")],
        ),
        (
            "a type check whose type is not held",
            &[("check::type::app.late.ck", &["module::app.f(integer)"])],
            &[],
        ),
        (
            "owner is a part of a held table that the snapshot lacks",
            &[("check::app.t.later", &["module::app.v"])],
            &[],
        ),
        (
            "target is a part of a held table that the snapshot lacks",
            &[("module::app.v", &["check::app.t.later"])],
            &[],
        ),
        (
            "module to module, the legacy shape",
            &[("module::app.v", &["module::app.f(integer)"])],
            &[("module::app.v", "module::app.f(integer)")],
        ),
    ];
    for (what, rows, kept) in cases {
        let (got, left) = held_against(rows, &snapshot);
        let want: Vec<_> = kept.iter().map(|(o, t)| pair(o, t)).collect();
        assert_eq!(got, want, "{what}");
        let edges: usize = rows.iter().map(|(_, targets)| targets.len()).sum();
        assert_eq!(
            got.len() + left.len(),
            edges,
            "{what}: every edge is placed"
        );
    }
}

/// The binder refuses exactly the pair it cannot bind and binds the rest, so
/// a partly held annotation keeps its held pairs.
#[test]
fn the_binder_names_only_the_unbound_target_of_a_partly_held_annotation() {
    let (schema, ids) = snapshot_world();
    let names = crate::plan_names::PlanNames::of(&[], &ids).unwrap();
    let owners = PlanOwners::new(names, &ids, &ids);
    let registry = Registry::new(&schema);
    let problems = registry.validate(
        &dependencies(&[("table::app.t", &["module::app.v", "module::app.nope"])]),
        Some((&owners, Spelling::Base)),
    );
    assert_eq!(
        problems,
        [Problem::UnknownTarget(reference("module::app.nope"))]
    );
    assert!(
        registry
            .validate(
                &dependencies(&[("table::app.t", &["module::app.v"])]),
                Some((&owners, Spelling::Base)),
            )
            .is_empty()
    );
    // A part the snapshot lacks is `MissingPart`, not an unknown owner.
    assert_eq!(
        registry.validate(
            &dependencies(&[("check::app.t.later", &["module::app.v"])]),
            Some((&owners, Spelling::Base)),
        ),
        [Problem::MissingPart(reference("check::app.t.later"))]
    );
}

/// An object the snapshot's schema holds but its identities do not is one the
/// binder cannot bind either (`Problem::Unrecorded`), so its edge is left out.
#[test]
fn an_edge_of_a_table_with_no_recorded_identity_is_left_out() {
    let rows: &[(&str, &[&str])] = &[("table::app.t", &["module::app.v"])];
    let mut snapshot = snapshot_world();
    snapshot.1.tables.clear();
    let (kept, left) = held_against(rows, &snapshot);
    assert_eq!((kept.len(), left.len()), (0, 1));
}

/// An edge that is defective as declared is left out as well: recorded, it
/// would keep refusing `plan --db` after the declarations are fixed, until the
/// next baseline (measured on SQLite, #3341). A duplicate owner has no wire
/// form and is still refused, and an edge the snapshot binds is recorded as
/// `wire()` writes it.
#[test]
fn an_edge_defective_as_declared_is_not_recorded() {
    let snapshot = snapshot_world();
    for (what, rows) in [
        (
            "a self dependency",
            vec![("table::app.t", vec!["table::app.t"])],
        ),
        (
            "an owner no declaration holds",
            vec![("table::app.ghost", vec!["module::app.v"])],
        ),
        (
            "a target no declaration holds",
            vec![("table::app.t", vec!["module::app.ghost"])],
        ),
        (
            "a part no declaration holds",
            vec![("check::app.t.ghost", vec!["module::app.v"])],
        ),
    ] {
        let rows: Vec<(&str, Vec<&str>)> = rows;
        let rows: Vec<(&str, &[&str])> = rows.iter().map(|(o, t)| (*o, t.as_slice())).collect();
        let (kept, left) = held_against(&rows, &snapshot);
        assert_eq!((kept.len(), left.len()), (0, 1), "{what}");
    }
    let all = [("table::app.t", &["module::app.v"][..])];
    let annotations = Annotations {
        declared: dependencies(&all),
        ..Default::default()
    };
    let (kept, left) = annotations.wire_held(&snapshot.0, &snapshot.1).unwrap();
    assert_eq!(kept, annotations.wire().unwrap());
    assert!(left.is_empty());
    let twice = Annotations {
        declared: dependencies(&[
            ("table::app.t", &["module::app.v"]),
            ("table::app.t", &["module::app.f(integer)"]),
        ]),
        ..Default::default()
    };
    assert!(twice.wire_held(&snapshot.0, &snapshot.1).is_err());
}

/// With no annotation there is nothing to judge, so no identity is read and no
/// registry built: an identity file `validate` refuses (a column's uid under
/// the tables) is no error, while the same file with one annotation is.
#[test]
fn a_recording_with_no_annotation_builds_nothing() {
    let (schema, _) = snapshot_world();
    let refused = IdsFile {
        tables: [("c_aaaaaa".parse().unwrap(), "app.t".parse().unwrap())].into(),
        ..Default::default()
    };
    assert!(matches!(
        refused.validate(),
        Err(crate::ids::IdsError::KindMismatch { .. })
    ));
    let none = Annotations::default();
    let (kept, left) = none.wire_held(&schema, &refused).unwrap();
    assert!(kept.is_empty() && left.is_empty());
    let one = Annotations {
        declared: dependencies(&[("table::app.t", &["module::app.v"])]),
        ..Default::default()
    };
    assert!(one.wire_held(&schema, &refused).is_err());
    // A duplicate owner is still refused with none to judge after it.
    let twice = Annotations {
        declared: dependencies(&[("table::app.t", &[][..]), ("table::app.t", &[][..])]),
        ..Default::default()
    };
    assert!(twice.wire_held(&schema, &refused).is_err());
}
