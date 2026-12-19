//! The ordering audit names every kind of change (#1351). A new `Change`
//! variant without a row there is a kind whose interactions nobody has
//! classified, which is how ordering corners were found one review round at a
//! time.

#[path = "support/change_kinds.rs"]
mod change_kinds_of_file;

use std::path::Path;

/// The variants of `pbps_model::Change`, read from its source rather than
/// listed here, so the list cannot fall behind the enum.
fn change_kinds() -> Vec<String> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/change.rs");
    let file = syn::parse_file(&std::fs::read_to_string(path).unwrap()).unwrap();
    change_kinds_of_file::change_kinds(&file)
}

/// The helper must give the same list for today's flat enum and for a nested one
/// (#2790), and must not take a boxed payload or an enum of another name for a family.
#[test]
fn the_kinds_of_change_are_the_same_flat_or_nested() {
    let flat: syn::File = syn::parse_str("pub enum Change { A { x: u8 }, B(Box<P>), C }").unwrap();
    let nested: syn::File = syn::parse_str(
        "pub enum Change { Fam(FamChange), B(Box<P>), C } pub enum FamChange { A { x: u8 } }",
    )
    .unwrap();
    let sorted = |file: &syn::File| {
        let mut kinds = change_kinds_of_file::change_kinds(file);
        kinds.sort();
        kinds
    };
    assert_eq!(sorted(&flat), ["A", "B", "C"]);
    assert_eq!(sorted(&nested), sorted(&flat));
    // Negative: a newtype over an enum that is not in the file, or a boxed
    // one, is a kind of its own and is not expanded.
    let opaque: syn::File = syn::parse_str(
        "pub enum Change { Fam(Elsewhere), B(Box<FamChange>) } pub enum FamChange { A }",
    )
    .unwrap();
    assert_eq!(sorted(&opaque), ["B", "Fam"]);
}

/// The requires table of `docs/ORDERING.md`: the lines between its heading
/// and the next one.
fn requires_table() -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/ORDERING.md");
    let text = std::fs::read_to_string(path).unwrap();
    let start = text
        .find("## What each change requires")
        .expect("the audit has its requires table");
    let rest = &text[start + 3..];
    rest[..rest.find("\n## ").unwrap_or(rest.len())].to_owned()
}

/// The kinds named in the first cell of each row, alone or with a field
/// pattern (`SetPrimaryKey { to: None }`). A kind mentioned only in another
/// cell, or in prose, has no row.
fn row_kinds(table: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in table.lines().filter(|l| l.starts_with("| `")) {
        let first = line.split('|').nth(1).unwrap_or("");
        for named in first.split('`').skip(1).step_by(2) {
            let kind = named.split([' ', '{']).next().unwrap_or("");
            out.push(kind.to_owned());
        }
    }
    out
}

#[test]
fn every_change_kind_has_a_row_in_the_ordering_audit() {
    let kinds = change_kinds();
    assert!(
        kinds.len() > 30,
        "the sweep must reach the whole enum: {kinds:?}"
    );
    let named = row_kinds(&requires_table());
    let missing: Vec<&String> = kinds.iter().filter(|k| !named.contains(*k)).collect();
    assert!(
        missing.is_empty(),
        "docs/ORDERING.md has no row for {missing:?}: classify the new kind's \
         interactions before it ships"
    );
}

/// Negative: a kind named only in another row's cells, or in prose, is not a
/// row of its own.
#[test]
fn a_kind_named_outside_the_first_cell_has_no_row() {
    let table = "| Change | Class | Requires |\n\
                 |---|---|---|\n\
                 | `AddColumn` | 8 | `CreateTable` first |\n\
                 Prose naming `DropTable`.\n";
    let named = row_kinds(table);
    assert_eq!(named, ["AddColumn"]);
    assert!(row_kinds(&requires_table()).contains(&"AlterColumnExpression".to_owned()));
}

// ---------------------------------------------------------------------------
// The effects, kind by kind (#1954).

mod effects_of_each_kind {
    use std::collections::{BTreeMap, BTreeSet};

    use indexmap::IndexMap;
    use pbps_model::operation::{
        Effects, ObjectKey, Operations, Origin, PlanOwners, Requirement, Snapshot, Source, effects,
    };
    use pbps_model::plan_names::PlanNames;
    use pbps_model::*;

    use super::requires_table;

    fn uid(kind: UidKind, name: &str) -> Uid {
        Uid::derived(kind, name, 0)
    }
    fn tn(name: &str) -> TableName {
        TableName::new("app", name)
    }
    fn int() -> ColumnType {
        "int".parse().unwrap()
    }
    fn table(columns: &[(&str, Column)]) -> Table {
        Table {
            columns: columns
                .iter()
                .map(|(n, c)| ((*n).into(), c.clone()))
                .collect::<IndexMap<_, _>>(),
            ..Table::default()
        }
    }
    fn index() -> Index {
        Index {
            columns: vec![IndexColumn {
                key: IndexKey::Column("x".into()),
                descending: false,
                opclass: None,
                collation: None,
                opclass_parameters: Default::default(),
            }],
            include: vec![],
            unique: false,
            filter: None,
            method: IndexMethod::Btree,
            storage_parameters: BTreeMap::new(),
            filegroup: None,
        }
    }
    fn pk() -> PrimaryKey {
        PrimaryKey {
            name: None,
            columns: vec!["id".into()],
            storage_parameters: BTreeMap::new(),
            filegroup: None,
        }
    }
    fn fk() -> ForeignKey {
        ForeignKey {
            columns: vec!["x".into()],
            references_table: tn("r"),
            references_columns: vec!["id".into()],
            on_delete: ReferentialAction::default(),
            on_update: ReferentialAction::default(),
        }
    }
    fn check() -> CheckConstraint {
        CheckConstraint {
            expression: "x > 0".into(),
        }
    }
    fn computed() -> ComputedColumn {
        ComputedColumn {
            expression: "x + 1".into(),
            persisted: false,
            not_null: false,
        }
    }
    fn bound() -> PartitionBound {
        PartitionBound::Range {
            from: vec![BoundDatum::Value("0".into())],
            to: vec![BoundDatum::Value("10".into())],
        }
    }

    /// The world every kind is asked about: a referenced table, a table that
    /// holds every kind of part, a partition of it, a routine and a view, and
    /// a role. The baseline and the desired state are the same, so what a
    /// kind reports is what its payload says plus what stands around it.
    struct World {
        schema: Schema,
        after: Schema,
        ids: IdsFile,
        t: Table,
        p: Table,
    }

    fn search_ref(text: &str) -> SearchRef {
        text.parse().unwrap()
    }

    fn words_object() -> SearchObject {
        SearchObject::Dictionary {
            template: "pg_catalog.simple".parse().unwrap(),
            options: BTreeMap::new(),
        }
    }

    fn docs_object() -> SearchObject {
        SearchObject::Config {
            parser: "pg_catalog.\"default\"".parse().unwrap(),
            mappings: [("asciiword".to_owned(), vec!["app.words".parse().unwrap()])].into(),
        }
    }

    fn world() -> World {
        let id = Column::new(int()).not_null();
        let mut x = Column::new(int());
        x.value_source = ValueSource::Default("1".into());
        let y = Column::new(int()).not_null();
        let r = {
            let mut r = table(&[("id", id.clone())]);
            r.primary_key = Some(pk());
            r
        };
        let mut t = table(&[("id", id.clone()), ("x", x), ("y", y)]);
        t.primary_key = Some(pk());
        t.unique.insert(
            "u".into(),
            UniqueConstraint {
                columns: vec!["x".into()],
                storage_parameters: BTreeMap::new(),
                filegroup: None,
            },
        );
        t.foreign_keys.insert("f".into(), fk());
        t.checks.insert("k".into(), check());
        t.indexes.insert("ix".into(), index());
        t.computed.insert("c".into(), computed());
        t.replica_identity = Some(ReplicaIdentity::Index("ix".into()));
        let p = Table {
            partition_of: Some(PartitionOf {
                parent: tn("t"),
                bound: bound(),
                columns: [(
                    "x".into(),
                    PartitionColumn {
                        default: Some("2".into()),
                        not_null: false,
                    },
                )]
                .into(),
            }),
            ..Table::default()
        };
        let mut schema = Schema::default();
        schema.tables.insert(tn("r"), r);
        schema.tables.insert(tn("t"), t.clone());
        schema.tables.insert(tn("p"), p.clone());
        schema
            .tables
            .insert(tn("n"), table(&[("id", Column::new(int()).not_null())]));
        let f: ModuleId = "app.f(integer)".parse().unwrap();
        let v = ModuleId::Named(tn("v"));
        for (m, kind) in [(f, ModuleKind::Function), (v, ModuleKind::View)] {
            schema.modules.insert(
                m,
                Module {
                    kind,
                    definition: "SELECT 1".into(),
                    description: None,
                    options: Default::default(),
                },
            );
        }
        let mut ids = IdsFile::default();
        for name in ["r", "t", "p", "n"] {
            ids.tables.insert(uid(UidKind::Table, name), tn(name));
        }
        for (table, column) in [("r", "id"), ("t", "id"), ("t", "x"), ("t", "y")] {
            ids.columns.insert(
                uid(UidKind::Column, &format!("{table}.{column}")),
                tn(table).column(column),
            );
        }
        ids.columns
            .insert(uid(UidKind::Column, "n.id"), tn("n").column("id"));
        ids.roles
            .insert(uid(UidKind::Role, "reader"), "reader".to_owned().into());
        // The desired state: `x` takes another default, `y` is relaxed and
        // the check is gone, so the kinds that read what the plan takes away
        // have something to read.
        schema.types.insert(
            "app.base".parse().unwrap(),
            ManagedType::Enum {
                values: vec!["ok".into()],
            },
        );
        schema.types.insert(
            "app.old".parse().unwrap(),
            ManagedType::Domain {
                base: "app.base".parse().unwrap(),
                not_null: false,
                default: None,
                checks: BTreeMap::new(),
                collation: None,
            },
        );
        ids.types
            .insert(uid(UidKind::Type, "base"), "app.base".parse().unwrap());
        ids.types
            .insert(uid(UidKind::Type, "old"), "app.old".parse().unwrap());
        // A dictionary and a configuration that maps it, both standing, for the kinds that
        // create or drop a text search object.
        let (words, docs) = (
            search_ref("dictionary app.words"),
            search_ref("config app.docs"),
        );
        schema.search.insert(words.clone(), words_object());
        schema.search.insert(docs.clone(), docs_object());
        ids.search.insert(uid(UidKind::Search, "words"), words);
        ids.search.insert(uid(UidKind::Search, "docs"), docs);
        let mut after = schema.clone();
        let at = after.tables.get_mut(&tn("t")).unwrap();
        at.columns.get_mut("x").unwrap().value_source = ValueSource::Default("9".into());
        at.columns.get_mut("y").unwrap().nullable = true;
        at.checks.clear();
        World {
            schema,
            after,
            ids,
            t,
            p,
        }
    }

    fn cols(t: &str, c: &str) -> (Uid, ColumnRef) {
        (uid(UidKind::Column, &format!("{t}.{c}")), tn(t).column(c))
    }

    /// One fixture or more for every kind of change.
    fn fixtures(w: &World) -> Vec<(&'static str, Change)> {
        let (x, xref) = cols("t", "x");
        let (y, yref) = cols("t", "y");
        let routine: ModuleId = "app.f(integer)".parse().unwrap();
        let ModuleId::Routine(routine_id) = routine.clone() else {
            unreachable!()
        };
        let module = Module {
            kind: ModuleKind::Function,
            definition: "SELECT 1".into(),
            description: None,
            options: Default::default(),
        };
        let t = uid(UidKind::Table, "t");
        let p = uid(UidKind::Table, "p");
        let key = RowKey::from("k");
        let cell = |v: i64| Cell::Value(Value::Int(v));
        let mut new_table = table(&[("id", Column::new(int()).not_null())]);
        new_table.foreign_keys.insert("f".into(), fk());
        let mut out = vec![
            (
                "AddEnumValue",
                Change::TypeValue(TypeValueChange::AddEnumValue {
                    uid: uid(UidKind::Type, "base"),
                    name: "app.base".parse().unwrap(),
                    value: "new".into(),
                    placement: Some(EnumPlacement::After("ok".into())),
                    ordinal: 0,
                    definition: Box::new(ManagedType::Enum {
                        values: vec!["ok".into(), "new".into()],
                    }),
                }),
            ),
            // Both halves state the same effects; the row says which class
            // each one takes.
            (
                "AlterDomain",
                Change::TypeValue(TypeValueChange::AlterDomain {
                    uid: uid(UidKind::Type, "base"),
                    name: "app.base".parse().unwrap(),
                    from: Box::new(ManagedType::Domain {
                        base: "text".parse().unwrap(),
                        not_null: false,
                        default: None,
                        checks: Default::default(),
                        collation: None,
                    }),
                    to: Box::new(ManagedType::Domain {
                        base: "text".parse().unwrap(),
                        not_null: true,
                        default: None,
                        checks: Default::default(),
                        collation: None,
                    }),
                    half: DomainHalf::Tighten,
                }),
            ),
            (
                "RenameEnumValue",
                Change::TypeValue(TypeValueChange::RenameEnumValue {
                    uid: uid(UidKind::Type, "base"),
                    name: "app.base".parse().unwrap(),
                    from: "ok".into(),
                    to: "fine".into(),
                    ordinal: 0,
                    retained: Vec::new(),
                    definition: Box::new(ManagedType::Enum {
                        values: vec!["fine".into()],
                    }),
                }),
            ),
            // The three steps of one rebuild share a row, as its kinds do.
            (
                "EnumRebuild",
                Change::TypeValue(TypeValueChange::EnumRebuild {
                    uid: uid(UidKind::Type, "base"),
                    name: "app.base".parse().unwrap(),
                    tmp: "app.pbps_rebuild_base".parse().unwrap(),
                    step: pbps_model::EnumRebuildStep::Create {
                        definition: Box::new(ManagedType::Enum {
                            values: vec!["ok".into()],
                        }),
                        removed: vec!["old".into()],
                        ordinal: 0,
                        over: None,
                        why: None,
                    },
                }),
            ),
            // A domain's replacement is created from its final declaration:
            // the type it is built on stands in its final incarnation first.
            (
                "EnumRebuild",
                Change::TypeValue(TypeValueChange::EnumRebuild {
                    uid: uid(UidKind::Type, "new_domain"),
                    name: "app.new_domain".parse().unwrap(),
                    tmp: "app.pbps_rebuild_new_domain".parse().unwrap(),
                    step: pbps_model::EnumRebuildStep::Create {
                        definition: Box::new(ManagedType::Domain {
                            base: "app.base".parse().unwrap(),
                            not_null: false,
                            default: None,
                            checks: BTreeMap::new(),
                            collation: None,
                        }),
                        removed: vec![],
                        ordinal: 0,
                        over: None,
                        why: None,
                    },
                }),
            ),
            (
                "EnumRebuild",
                Change::TypeValue(TypeValueChange::EnumRebuild {
                    uid: uid(UidKind::Type, "base"),
                    name: "app.base".parse().unwrap(),
                    tmp: "app.pbps_rebuild_base".parse().unwrap(),
                    step: pbps_model::EnumRebuildStep::Retype {
                        column_uid: x.clone(),
                        column: xref.clone(),
                        to: pbps_model::ColumnType::reference("app.e".parse().unwrap()),
                        array: false,
                        values: Box::new(pbps_model::ValueChange::Relabel { removed: vec![] }),
                    },
                }),
            ),
            (
                "EnumRebuild",
                Change::TypeValue(TypeValueChange::EnumRebuild {
                    uid: uid(UidKind::Type, "base"),
                    name: "app.base".parse().unwrap(),
                    tmp: "app.pbps_rebuild_base".parse().unwrap(),
                    step: pbps_model::EnumRebuildStep::Swap {
                        definition: Box::new(ManagedType::Enum {
                            values: vec!["ok".into()],
                        }),
                        comment: None,
                        depth: 0,
                        over: None,
                    },
                }),
            ),
            (
                "CreateType",
                Change::Type(TypeChange::CreateType {
                    uid: uid(UidKind::Type, "new_domain"),
                    name: "app.new_domain".parse().unwrap(),
                    definition: Box::new(ManagedType::Domain {
                        base: "app.base".parse().unwrap(),
                        not_null: false,
                        default: None,
                        checks: BTreeMap::new(),
                        collation: None,
                    }),
                }),
            ),
            (
                "DropType",
                Change::Type(TypeChange::DropType {
                    uid: uid(UidKind::Type, "base"),
                    name: "app.base".parse().unwrap(),
                    definition: Box::new(ManagedType::Enum { values: vec![] }),
                }),
            ),
            (
                "CreateType",
                Change::Type(TypeChange::CreateType {
                    uid: uid(UidKind::Type, "new"),
                    name: "app.new".parse().unwrap(),
                    definition: Box::new(ManagedType::Enum { values: vec![] }),
                }),
            ),
            (
                "DropType",
                Change::Type(TypeChange::DropType {
                    uid: uid(UidKind::Type, "old"),
                    name: "app.old".parse().unwrap(),
                    definition: Box::new(ManagedType::Enum { values: vec![] }),
                }),
            ),
            (
                "RenameType",
                Change::Type(TypeChange::RenameType {
                    uid: uid(UidKind::Type, "old"),
                    from: "app.old".parse().unwrap(),
                    to: "app.renamed".parse().unwrap(),
                    definition: Box::new(ManagedType::Enum { values: vec![] }),
                }),
            ),
            // A configuration waits for the dictionary it maps, which the plan holds; a
            // dictionary waits for nothing.
            (
                "CreateSearch",
                Change::Search(SearchChange::CreateSearch {
                    uid: uid(UidKind::Search, "docs"),
                    name: search_ref("config app.docs"),
                    definition: Box::new(docs_object()),
                    unresolved: Vec::new(),
                }),
            ),
            (
                "CreateSearch",
                Change::Search(SearchChange::CreateSearch {
                    uid: uid(UidKind::Search, "fresh"),
                    name: search_ref("dictionary app.fresh"),
                    definition: Box::new(words_object()),
                    unresolved: Vec::new(),
                }),
            ),
            // Altered in place, each stands before and after and waits for what it now maps.
            (
                "AlterSearchMapping",
                Change::Search(SearchChange::AlterSearchMapping {
                    uid: uid(UidKind::Search, "docs"),
                    name: search_ref("config app.docs"),
                    before: Box::new(docs_object()),
                    after: Box::new(SearchObject::Config {
                        parser: "pg_catalog.\"default\"".parse().unwrap(),
                        mappings: [(
                            "word".to_owned(),
                            vec![
                                "app.words".parse().unwrap(),
                                "pg_catalog.simple".parse().unwrap(),
                            ],
                        )]
                        .into(),
                    }),
                    opaque: Vec::new(),
                }),
            ),
            (
                "AlterSearchDictionary",
                Change::Search(SearchChange::AlterSearchDictionary {
                    uid: uid(UidKind::Search, "words"),
                    name: search_ref("dictionary app.words"),
                    before: Box::new(words_object()),
                    after: Box::new(SearchObject::Dictionary {
                        template: "pg_catalog.simple".parse().unwrap(),
                        options: [("stopwords".to_owned(), "english".to_owned())].into(),
                    }),
                    opaque: Vec::new(),
                }),
            ),
            // A rename rewrites the object at its final name (DEC-2728.5).
            (
                "RenameSearch",
                Change::Search(SearchChange::RenameSearch {
                    uid: uid(UidKind::Search, "words"),
                    from: search_ref("dictionary app.words"),
                    to: search_ref("dictionary app.terms"),
                    definition: Box::new(words_object()),
                }),
            ),
            // A dictionary leaves only after the configuration that maps it.
            (
                "DropSearch",
                Change::Search(SearchChange::DropSearch {
                    uid: uid(UidKind::Search, "words"),
                    name: search_ref("dictionary app.words"),
                    definition: Box::new(words_object()),
                }),
            ),
            (
                "DropSearch",
                Change::Search(SearchChange::DropSearch {
                    uid: uid(UidKind::Search, "docs"),
                    name: search_ref("config app.docs"),
                    definition: Box::new(docs_object()),
                }),
            ),
            (
                "CreateTable",
                Change::Table(TableChange::CreateTable {
                    uid: uid(UidKind::Table, "n"),
                    name: tn("n"),
                    table: Box::new(new_table),
                    beside_default: None,
                    moves_at_most: None,
                }),
            ),
            (
                "CreateTable",
                Change::Table(TableChange::CreateTable {
                    uid: p.clone(),
                    name: tn("p"),
                    table: Box::new(w.p.clone()),
                    beside_default: Some(tn("r")),
                    moves_at_most: None,
                }),
            ),
            (
                "DropTable",
                Change::Table(TableChange::DropTable {
                    uid: uid(UidKind::Table, "r"),
                    name: tn("r"),
                    detach_from: None,
                }),
            ),
            (
                "DropTable",
                Change::Table(TableChange::DropTable {
                    uid: p.clone(),
                    name: tn("p"),
                    detach_from: Some(tn("t")),
                }),
            ),
            (
                "DetachPartition",
                Change::Partition(PartitionChange::DetachPartition {
                    uid: p.clone(),
                    table: tn("p"),
                    parent: tn("t"),
                    names: vec![],
                    shape: Box::new(table(&[("id", Column::new(int()))])),
                }),
            ),
            (
                "AttachPartition",
                Change::Partition(PartitionChange::AttachPartition {
                    uid: p.clone(),
                    table: tn("p"),
                    parent: tn("t"),
                    bound: bound(),
                    key: Vec::new(),
                    shape: Box::new(w.p.clone()),
                    rehearsal: None,
                }),
            ),
            (
                "AttachPartition",
                Change::Partition(PartitionChange::AttachPartition {
                    uid: uid(UidKind::Table, "n"),
                    table: tn("n"),
                    parent: tn("t"),
                    bound: bound(),
                    key: Vec::new(),
                    shape: Box::new(w.p.clone()),
                    rehearsal: None,
                }),
            ),
            (
                "RenameTable",
                Change::Table(TableChange::RenameTable {
                    uid: t.clone(),
                    from: tn("t"),
                    to: tn("t2"),
                    defaults: vec![],
                }),
            ),
            (
                "RebuildTable",
                Change::Table(TableChange::RebuildTable {
                    restated: Vec::new(),
                    rowid: Default::default(),
                    uid: t.clone(),
                    name: tn("t"),
                    before: Box::new(w.schema.tables[&tn("t")].clone()),
                    after: Box::new(w.after.tables[&tn("t")].clone()),
                    layout: Box::default(),
                    statistics: false,
                    max_rows: pbps_model::DEFAULT_REBUILD_MAX_ROWS,
                }),
            ),
            (
                "EditStoredTypes",
                Change::Table(TableChange::EditStoredTypes {
                    uid: t.clone(),
                    name: tn("t"),
                    stored: "CREATE TABLE t (x int)".to_owned(),
                    columns: vec![pbps_model::StoredRetype {
                        uid: x.clone(),
                        column: "x".into(),
                        from: int(),
                        to: "bigint".parse().unwrap(),
                    }],
                }),
            ),
            (
                "AddColumn",
                Change::Column(ColumnChange::AddColumn {
                    uid: uid(UidKind::Column, "t.z"),
                    table: tn("t"),
                    name: "z".into(),
                    column: Box::new(Column::new(int())),
                }),
            ),
            (
                "DropColumn",
                Change::Column(ColumnChange::DropColumn {
                    uid: x.clone(),
                    column: xref.clone(),
                }),
            ),
            (
                "RenameColumn",
                Change::Column(ColumnChange::RenameColumn {
                    uid: x.clone(),
                    table: tn("t"),
                    from: "x".into(),
                    to: "x2".into(),
                    table_was: None,
                }),
            ),
            (
                "AlterColumnType",
                Change::Column(ColumnChange::AlterColumnType {
                    uid: x.clone(),
                    column: xref.clone(),
                    from: int(),
                    to: "bigint".parse().unwrap(),
                    from_nullable: true,
                    to_nullable: false,
                    from_collation: None,
                    to_collation: None,
                    through_external_partitions: false,
                    using: None,
                }),
            ),
            (
                "AlterColumnNullability",
                Change::Column(ColumnChange::AlterColumnNullability {
                    uid: y.clone(),
                    column: yref.clone(),
                    ty: int(),
                    to_nullable: false,
                    collation: None,
                    through_external_partitions: false,
                }),
            ),
            (
                "AlterColumnNullability",
                Change::Column(ColumnChange::AlterColumnNullability {
                    uid: uid(UidKind::Column, "t.id"),
                    column: tn("t").column("id"),
                    ty: int(),
                    to_nullable: true,
                    collation: None,
                    through_external_partitions: false,
                }),
            ),
            (
                "AlterColumnDefault",
                Change::Column(ColumnChange::AlterColumnDefault {
                    uid: x.clone(),
                    column: xref.clone(),
                    from: Some("1".into()),
                    to: Some("2".into()),
                }),
            ),
            (
                "AlterColumnDefault",
                Change::Column(ColumnChange::AlterColumnDefault {
                    uid: x.clone(),
                    column: xref.clone(),
                    from: Some("1".into()),
                    to: None,
                }),
            ),
            (
                "AlterColumnExpression",
                Change::Column(ColumnChange::AlterColumnExpression {
                    uid: y.clone(),
                    column: yref.clone(),
                    from: "1".into(),
                    to: "2".into(),
                }),
            ),
            (
                "AlterColumnNumbering",
                Change::Column(ColumnChange::AlterColumnNumbering {
                    uid: x.clone(),
                    column: xref.clone(),
                    ty: int(),
                    from: ValueSource::Default("1".into()),
                    to: ValueSource::Identity(Identity::new(1, 1)),
                }),
            ),
            (
                "AlterColumnNumbering",
                Change::Column(ColumnChange::AlterColumnNumbering {
                    uid: y.clone(),
                    column: yref.clone(),
                    ty: int(),
                    from: ValueSource::Identity(Identity::new(1, 1)),
                    to: ValueSource::None,
                }),
            ),
            (
                "AddComputedColumn",
                Change::Column(ColumnChange::AddComputedColumn {
                    table: tn("t"),
                    name: "c2".into(),
                    computed: computed(),
                }),
            ),
            (
                "DropComputedColumn",
                Change::Column(ColumnChange::DropComputedColumn {
                    table: tn("t"),
                    name: "c".into(),
                    computed: computed(),
                }),
            ),
            (
                "SetColumnDeprecated",
                Change::Column(ColumnChange::SetColumnDeprecated {
                    uid: y.clone(),
                    column: yref.clone(),
                    reason: None,
                }),
            ),
            (
                "DropPolicy",
                Change::Policy(PolicyChange::DropPolicy {
                    table: tn("t"),
                    name: "policy".into(),
                    policy: RowPolicy {
                        using: Some("x > 0".into()),
                        ..Default::default()
                    },
                }),
            ),
            (
                "CreatePolicy",
                Change::Policy(PolicyChange::CreatePolicy {
                    table: tn("t"),
                    name: "policy".into(),
                    policy: RowPolicy {
                        using: Some("x > 0".into()),
                        with_check: Some("x < 100".into()),
                        ..Default::default()
                    },
                    origin: RowSecurityOrigin::Created,
                }),
            ),
            (
                "SetRowSecurity",
                Change::Policy(PolicyChange::SetRowSecurity {
                    uid: t.clone(),
                    table: tn("t"),
                    from: RowSecurity::default(),
                    to: RowSecurity {
                        enabled: true,
                        forced: false,
                    },
                    origin: RowSecurityOrigin::Created,
                }),
            ),
            (
                "CreatePolicy",
                Change::Policy(PolicyChange::CreatePolicy {
                    table: tn("t"),
                    name: "standing_policy".into(),
                    policy: RowPolicy {
                        restrictive: true,
                        using: Some("x > 10".into()),
                        with_check: Some("x < 50".into()),
                        ..Default::default()
                    },
                    origin: RowSecurityOrigin::Standing,
                }),
            ),
            (
                "SetRowSecurity",
                Change::Policy(PolicyChange::SetRowSecurity {
                    uid: t.clone(),
                    table: tn("t"),
                    from: RowSecurity {
                        enabled: true,
                        forced: true,
                    },
                    to: RowSecurity {
                        enabled: false,
                        forced: true,
                    },
                    origin: RowSecurityOrigin::Standing,
                }),
            ),
            (
                "SetComment",
                Change::TableProperty(TablePropertyChange::SetComment {
                    target: pbps_model::CommentTarget::Table {
                        uid: t.clone(),
                        table: tn("t"),
                    },
                    text: Some("a table".into()),
                }),
            ),
            (
                "SetComment",
                Change::TableProperty(TablePropertyChange::SetComment {
                    target: pbps_model::CommentTarget::Column {
                        uid: y.clone(),
                        column: yref.clone(),
                    },
                    text: None,
                }),
            ),
            (
                "SetReplicaIdentity",
                Change::TableProperty(TablePropertyChange::SetReplicaIdentity {
                    uid: t.clone(),
                    table: tn("t"),
                    to: Some(ReplicaIdentity::Index("ix".into())),
                }),
            ),
            (
                "SetStorageParameters",
                Change::TableProperty(TablePropertyChange::SetStorageParameters {
                    uid: t.clone(),
                    table: tn("t"),
                    set: BTreeMap::new(),
                    reset: BTreeSet::new(),
                }),
            ),
            (
                "SetTablePersistence",
                Change::TableProperty(TablePropertyChange::SetTablePersistence {
                    uid: t.clone(),
                    table: tn("t"),
                    unlogged: true,
                }),
            ),
            (
                "SetPartitionDefault",
                Change::Partition(PartitionChange::SetPartitionDefault {
                    uid: p.clone(),
                    table: tn("p"),
                    parent: tn("t"),
                    column: "x".into(),
                    from: None,
                    to: Some("3".into()),
                    fallback: None,
                }),
            ),
            (
                "SetPartitionNotNull",
                Change::Partition(PartitionChange::SetPartitionNotNull {
                    uid: p.clone(),
                    table: tn("p"),
                    column: "x".into(),
                    not_null: true,
                }),
            ),
            (
                "SetIndexStorageParameters",
                Change::Index(IndexChange::SetIndexStorageParameters {
                    table: tn("t"),
                    target: IndexPart::Index("ix".into()),
                    method: IndexMethod::Btree,
                    set: BTreeMap::new(),
                    reset: BTreeSet::new(),
                }),
            ),
            (
                "SetPrimaryKey { to: Some }",
                Change::Constraint(ConstraintChange::SetPrimaryKey {
                    table: tn("t"),
                    from: Some(pk()),
                    to: Some(pk()),
                    nonclustered: false,
                }),
            ),
            (
                "SetPrimaryKey { to: None }",
                Change::Constraint(ConstraintChange::SetPrimaryKey {
                    table: tn("t"),
                    from: Some(pk()),
                    to: None,
                    nonclustered: false,
                }),
            ),
            (
                "AddUnique",
                Change::Constraint(ConstraintChange::AddUnique {
                    table: tn("t"),
                    name: "u2".into(),
                    constraint: UniqueConstraint {
                        columns: vec!["x".into()],
                        storage_parameters: BTreeMap::new(),
                        filegroup: None,
                    },
                    clustered: false,
                }),
            ),
            (
                "DropUnique",
                Change::Constraint(ConstraintChange::DropUnique {
                    table: tn("t"),
                    name: "u".into(),
                }),
            ),
            (
                "SetExclusion { to: Some }",
                Change::Constraint(ConstraintChange::SetExclusion {
                    table: tn("t"),
                    name: "x".into(),
                    from: None,
                    to: Some(Box::new(pbps_model::ExclusionConstraint {
                        method: pbps_model::IndexMethod::Gist,
                        keys: vec![pbps_model::ExclusionKey {
                            key: pbps_model::IndexColumn::column("x"),
                            operator: pbps_model::OperatorRef::symbol("&&").unwrap(),
                        }],
                        include: Vec::new(),
                        filter: None,
                        storage_parameters: BTreeMap::new(),
                        timing: pbps_model::ExclusionTiming::Immediate,
                    })),
                    rehearsal: None,
                }),
            ),
            (
                "SetExclusion { to: None }",
                Change::Constraint(ConstraintChange::SetExclusion {
                    table: tn("t"),
                    name: "x0".into(),
                    from: Some(Box::new(pbps_model::ExclusionConstraint {
                        method: pbps_model::IndexMethod::Gist,
                        keys: vec![pbps_model::ExclusionKey {
                            key: pbps_model::IndexColumn::column("x"),
                            operator: pbps_model::OperatorRef::symbol("&&").unwrap(),
                        }],
                        include: Vec::new(),
                        filter: None,
                        storage_parameters: BTreeMap::new(),
                        timing: pbps_model::ExclusionTiming::Immediate,
                    })),
                    to: None,
                    rehearsal: None,
                }),
            ),
            (
                "AddForeignKey",
                Change::Constraint(ConstraintChange::AddForeignKey {
                    table: tn("t"),
                    name: "f2".into(),
                    constraint: Box::new(fk()),
                }),
            ),
            (
                "DropForeignKey",
                Change::Constraint(ConstraintChange::DropForeignKey {
                    table: tn("t"),
                    name: "f".into(),
                }),
            ),
            (
                "AddCheck",
                Change::Constraint(ConstraintChange::AddCheck {
                    table: tn("t"),
                    name: "k2".into(),
                    constraint: check(),
                }),
            ),
            (
                "DropCheck",
                Change::Constraint(ConstraintChange::DropCheck {
                    table: tn("t"),
                    name: "k".into(),
                }),
            ),
            (
                "AddIndex",
                Change::Index(IndexChange::AddIndex {
                    table: tn("t"),
                    name: "ix2".into(),
                    index: Box::new(index()),
                    clustered: false,
                    rehearsal: None,
                }),
            ),
            (
                "DropIndex",
                Change::Index(IndexChange::DropIndex {
                    table: tn("t"),
                    name: "ix".into(),
                }),
            ),
            (
                "InsertRow",
                Change::Row(RowChange::InsertRow {
                    table: tn("t"),
                    key_column: "id".into(),
                    identity_key: false,
                    key: key.clone(),
                    row: [("id".into(), Value::Int(1)), ("x".into(), Value::Int(2))]
                        .into_iter()
                        .collect(),
                    defaults: [("y".into(), "1".to_owned())].into(),
                    types: BTreeMap::new(),
                }),
            ),
            (
                "UpdateRow",
                Change::Row(RowChange::UpdateRow {
                    table: tn("t"),
                    key_column: "id".into(),
                    key: key.clone(),
                    columns: [("x".into(), (cell(1), cell(2)))].into(),
                    unchanged: BTreeMap::new(),
                    types: BTreeMap::new(),
                    after_types: BTreeMap::new(),
                    key_type: None,
                }),
            ),
            (
                "DeleteRow",
                Change::Row(RowChange::DeleteRow {
                    table: tn("t"),
                    key_column: "id".into(),
                    key,
                    cause: pbps_model::change::DeleteCause::Undeclared,
                    row: [("x".into(), cell(1))].into(),
                    dropped: BTreeMap::new(),
                    types: BTreeMap::new(),
                    after_types: BTreeMap::new(),
                    key_type: None,
                }),
            ),
            (
                "SetDataMode",
                Change::Row(RowChange::SetDataMode {
                    table: tn("t"),
                    from: None,
                    to: Some(DataMode::Exact),
                }),
            ),
            (
                "SetEnsureKeys",
                Change::Row(RowChange::SetEnsureKeys {
                    table: tn("t"),
                    from: BTreeSet::new(),
                    to: BTreeSet::new(),
                }),
            ),
            (
                "CreateModule",
                Change::Module(ModuleChange::CreateModule {
                    id: routine.clone(),
                    module: Box::new(module.clone()),
                }),
            ),
            (
                "AlterModule",
                Change::Module(ModuleChange::AlterModule {
                    id: routine.clone(),
                    module: Box::new(module),
                    edit: pbps_model::ModuleEdit::Replace,
                    restate: Default::default(),
                }),
            ),
            (
                "DropModule",
                Change::Module(ModuleChange::DropModule {
                    id: routine,
                    kind: ModuleKind::Function,
                }),
            ),
            (
                "CreateExtension",
                Change::Extension(ExtensionChange::CreateExtension {
                    uid: uid(UidKind::Extension, "earthdistance"),
                    name: "earthdistance".into(),
                    definition: pbps_model::Extension {
                        schema: "ext".into(),
                        version: "1.1".into(),
                    },
                    requires: [uid(UidKind::Extension, "cube")].into(),
                }),
            ),
            (
                "DropExtension",
                Change::Extension(ExtensionChange::DropExtension {
                    uid: uid(UidKind::Extension, "earthdistance"),
                    name: "earthdistance".into(),
                    definition: pbps_model::Extension {
                        schema: "ext".into(),
                        version: "1.1".into(),
                    },
                    requirers: [uid(UidKind::Extension, "cube")].into(),
                    releases: Default::default(),
                    index_releases: Default::default(),
                    search_releases: Default::default(),
                }),
            ),
            (
                "UpdateExtension",
                Change::Extension(ExtensionChange::UpdateExtension {
                    uid: uid(UidKind::Extension, "earthdistance"),
                    name: "earthdistance".into(),
                    from: pbps_model::Extension {
                        schema: "ext".into(),
                        version: "1.1".into(),
                    },
                    to: pbps_model::Extension {
                        schema: "ext".into(),
                        version: "1.2".into(),
                    },
                    requires: [uid(UidKind::Extension, "cube")].into(),
                    releases: ["app.f(integer)".parse().unwrap()].into(),
                }),
            ),
            (
                "SetExtensionSchema",
                Change::Extension(ExtensionChange::SetExtensionSchema {
                    uid: uid(UidKind::Extension, "earthdistance"),
                    name: "earthdistance".into(),
                    from: pbps_model::Extension {
                        schema: "ext".into(),
                        version: "1.2".into(),
                    },
                    to: pbps_model::Extension {
                        schema: "app".into(),
                        version: "1.2".into(),
                    },
                    releases: ["app.f(integer)".parse().unwrap()].into(),
                }),
            ),
            (
                "CreateRole",
                Change::Role(RoleChange::CreateRole {
                    uid: uid(UidKind::Role, "new"),
                    name: "new".into(),
                }),
            ),
            (
                "DropRole",
                Change::Role(RoleChange::DropRole {
                    uid: uid(UidKind::Role, "reader"),
                    name: "reader".into(),
                    members: vec![],
                }),
            ),
            (
                "RenameRole",
                Change::Role(RoleChange::RenameRole {
                    uid: uid(UidKind::Role, "reader"),
                    from: "reader".into(),
                    to: "viewer".into(),
                }),
            ),
            (
                "Grant",
                Change::Permission(GrantChange::Grant {
                    role: "reader".into(),
                    target: GrantTarget::Object(tn("t")),
                    permissions: BTreeSet::from([Permission::Select]),
                }),
            ),
            (
                "Revoke",
                Change::Permission(GrantChange::Revoke {
                    role: "reader".into(),
                    target: GrantTarget::Object(tn("t")),
                    permissions: BTreeSet::from([Permission::Select]),
                }),
            ),
            (
                "PublicExecution",
                Change::Permission(GrantChange::PublicExecution {
                    routine: routine_id,
                    access: PublicAccess::Revoked,
                    origin: RoutineOrigin::Created,
                }),
            ),
        ];
        let mut rebuild: Vec<Change> =
            serde_json::from_str(include_str!("fixtures/rebuild_operations.json")).unwrap();
        if let Change::Partition(PartitionChange::CopyTableRows(c)) = &mut rebuild[1] {
            c.source = pbps_model::RebuildRelation {
                uid: uid(UidKind::Table, "r"),
                name: tn("r"),
            };
            c.target = pbps_model::RebuildRelation {
                uid: uid(UidKind::Table, "t"),
                name: tn("t"),
            };
            c.source_partitions.clear();
            c.target_partitions.clear();
            c.columns.clear();
        }
        if let Change::Partition(PartitionChange::AnalyzeTableTree(c)) = &mut rebuild[2] {
            c.parent = pbps_model::RebuildRelation {
                uid: uid(UidKind::Table, "t"),
                name: tn("t"),
            };
            c.partitions.clear();
        }
        out.push((
            "BuildPartitionedIndex",
            Change::Index(IndexChange::BuildPartitionedIndex(Box::new(
                pbps_model::BuildPartitionedIndex {
                    parent: pbps_model::RebuildRelation {
                        uid: uid(UidKind::Table, "t"),
                        name: tn("t"),
                    },
                    name: "recipe_index".into(),
                    definition: pbps_model::PartitionIndexDefinition::Index(
                        serde_json::from_str(r#"{"columns":[{"name":"k"}]}"#).unwrap(),
                    ),
                    clones: Vec::new(),
                },
            ))),
        ));
        out.extend(
            [
                "RebuildPartitionedTable",
                "CopyTableRows",
                "AnalyzeTableTree",
            ]
            .into_iter()
            .zip(rebuild),
        );
        out
    }

    /// What an `Effects` says, as the words its row in the table uses.
    fn words(fx: &Effects) -> BTreeSet<&'static str> {
        let mut out = BTreeSet::new();
        if !fx.creates.is_empty() {
            out.insert("creates");
        }
        if !fx.removes.is_empty() {
            out.insert("removes");
        }
        if !fx.rewrites.is_empty() {
            out.insert("rewrites");
        }
        for r in &fx.requires {
            out.insert(match r {
                Requirement::Holds(_) => "Holds",
                Requirement::Exists(_) => "Exists",
                Requirement::Is(..) => "Is",
                Requirement::Bound(..) => "Bound",
                Requirement::Absent(_) => "Absent",
                Requirement::ReleaseGap(_) => "ReleaseGap",
                Requirement::NotBoundTo { .. } => "NotBoundTo",
                Requirement::Reads(_) => "Reads",
                Requirement::BeforeRewrite(_) => "BeforeRewrite",
            });
        }
        out
    }

    /// The kinds named in the first cell of each row, as the row spells
    /// them (`SetPrimaryKey { to: None }` is not `SetPrimaryKey`), and the
    /// words of its last cell.
    fn documented(table: &str) -> Vec<(Vec<String>, BTreeSet<String>)> {
        table
            .lines()
            .filter(|l| l.starts_with("| `"))
            .map(|line| {
                let cells: Vec<&str> = line.split('|').collect();
                let kinds = cells[1]
                    .split('`')
                    .skip(1)
                    .step_by(2)
                    .map(str::to_owned)
                    .collect();
                let last = cells[cells.len() - 2];
                (
                    kinds,
                    last.split([',', ' ', '`'])
                        .filter(|w| !w.is_empty())
                        .map(str::to_owned)
                        .collect(),
                )
            })
            .collect()
    }

    /// A dictionary's drop waits (`Absent`) for the configurations of the baseline that map it
    /// and go away, or stay and still map it; one that stays and is altered to stop mapping it
    /// is ordered by class, before the drop (DEC-2728.3). Negative: the same configuration
    /// kept unaltered keeps the wait.
    #[test]
    fn a_dictionary_drop_waits_only_for_the_configurations_that_still_map_it() {
        let w = world();
        let names = PlanNames::of(&[], &w.ids).unwrap();
        let owners = PlanOwners::new(names, &w.ids, &w.ids);
        let words = search_ref("dictionary app.words");
        let docs = search_ref("config app.docs");
        let drop = Change::Search(SearchChange::DropSearch {
            uid: uid(UidKind::Search, "words"),
            name: words,
            definition: Box::new(words_object()),
        });
        let waits_for_docs = |after: &Schema| {
            let ops = Operations::expanded(
                1,
                [(
                    Origin::Restoration(Source::Change(0)),
                    PlannedChange::new(drop.clone()),
                )],
            );
            let fx = effects(
                &ops.as_slice()[0],
                &owners,
                Snapshot {
                    schema: &w.schema,
                    ids: &w.ids,
                },
                Snapshot {
                    schema: after,
                    ids: &w.ids,
                },
            )
            .unwrap();
            fx.requires.iter().any(|r| {
                matches!(r, Requirement::Absent(ObjectKey::Search(r)) if r.uid() == &uid(UidKind::Search, "docs"))
            })
        };
        assert!(waits_for_docs(&w.schema), "still mapping it");
        let mut stopped = w.schema.clone();
        stopped.search.insert(
            docs,
            SearchObject::Config {
                parser: "pg_catalog.\"default\"".parse().unwrap(),
                mappings: [(
                    "asciiword".to_owned(),
                    vec!["pg_catalog.simple".parse().unwrap()],
                )]
                .into(),
            },
        );
        assert!(!waits_for_docs(&stopped), "stopped mapping it");
    }

    /// An edit of stored types states of each column what that column's own
    /// retype would, so every edge drawn to a retype is drawn to the edit
    /// (#3485). Asked with a desired state that gives up the default and the
    /// foreign key on the column, which a retype waits for.
    #[test]
    fn an_edit_of_stored_types_states_what_the_retype_of_each_column_does() {
        let w = world();
        let mut after = w.schema.clone();
        let t = after.tables.get_mut(&tn("t")).unwrap();
        t.columns
            .get_mut(&ColumnName::from("x"))
            .unwrap()
            .value_source = ValueSource::None;
        t.foreign_keys.clear();
        let of = |change: Change| {
            let plan = [PlannedChange::new(change)];
            let names = PlanNames::of(&plan, &w.ids).unwrap();
            let owners = PlanOwners::new(names, &w.ids, &w.ids);
            let ops = Operations::expanded(1, [(Origin::Whole(0), plan[0].clone())]);
            effects(
                &ops.as_slice()[0],
                &owners,
                Snapshot {
                    schema: &w.schema,
                    ids: &w.ids,
                },
                Snapshot {
                    schema: &after,
                    ids: &w.ids,
                },
            )
            .unwrap()
        };
        let [x, y] = ["t.x", "t.y"].map(|name| uid(UidKind::Column, name));
        let wider: ColumnType = "bigint".parse().unwrap();
        let retype = |uid: &Uid, column: &str| {
            of(Change::Column(ColumnChange::AlterColumnType {
                uid: uid.clone(),
                column: tn("t").column(ColumnName::from(column)),
                from: int(),
                to: wider.clone(),
                from_nullable: true,
                to_nullable: true,
                from_collation: None,
                to_collation: None,
                through_external_partitions: false,
                using: None,
            }))
        };
        let stored = |uid: &Uid, column: &str| pbps_model::StoredRetype {
            uid: uid.clone(),
            column: column.into(),
            from: int(),
            to: wider.clone(),
        };
        let edit = of(Change::Table(TableChange::EditStoredTypes {
            uid: uid(UidKind::Table, "t"),
            name: tn("t"),
            stored: String::new(),
            columns: vec![stored(&x, "x"), stored(&y, "y")],
        }));
        let mut each = retype(&x, "x");
        let other = retype(&y, "y");
        for effect in other.rewrites {
            if !each.rewrites.contains(&effect) {
                each.rewrites.push(effect);
            }
        }
        for requirement in other.requires {
            if !each.requires.contains(&requirement) {
                each.requires.push(requirement);
            }
        }
        assert!(
            each.requires.len() > 3,
            "the default and the key are waited for: {each:?}"
        );
        for effect in &each.rewrites {
            assert!(edit.rewrites.contains(effect), "{effect:?}");
        }
        for requirement in &each.requires {
            assert!(edit.requires.contains(requirement), "{requirement:?}");
        }
        assert_eq!(edit.rewrites.len(), each.rewrites.len(), "{edit:?}");
    }

    #[test]
    fn the_requires_table_states_the_effects_of_each_kind_it_names() {
        let w = world();
        let names = PlanNames::of(&[], &w.ids).unwrap();
        let owners = PlanOwners::new(names, &w.ids, &w.ids);
        let snapshot = Snapshot {
            schema: &w.schema,
            ids: &w.ids,
        };
        let desired = Snapshot {
            schema: &w.after,
            ids: &w.ids,
        };
        let mut seen: BTreeMap<&str, BTreeSet<&'static str>> = BTreeMap::new();
        for (kind, change) in fixtures(&w) {
            let ops = Operations::expanded(
                1,
                [(
                    Origin::Restoration(Source::Change(0)),
                    PlannedChange::new(change),
                )],
            );
            let result = effects(&ops.as_slice()[0], &owners, snapshot, desired);
            if kind == "RebuildPartitionedTable" {
                assert!(result.unwrap_err().to_string().contains("must be expanded"));
                seen.insert(kind, BTreeSet::from(["refuses"]));
                continue;
            }
            let fx = result.unwrap_or_else(|e| panic!("{kind}: {e}"));
            if kind == "DropPolicy" {
                assert!(fx.creates.is_empty());
                assert_eq!(fx.removes.len(), 1);
                let names =
                    pbps_model::operation::names(&ops.as_slice()[0], &owners, snapshot).unwrap();
                assert!(names.claims.is_empty());
                assert_eq!(names.releases.len(), 1);
                assert_eq!(
                    names.releases[0].address.kind,
                    pbps_model::operation::NameKind::Policy
                );
                assert_eq!(names.releases[0].address.name, "policy");
            }
            if let Change::TypeValue(TypeValueChange::EnumRebuild { step, .. }) =
                ops.as_slice()[0].change()
            {
                let names =
                    pbps_model::operation::names(&ops.as_slice()[0], &owners, snapshot).unwrap();
                match step {
                    // The replacement's temporary name is held from its creation
                    // to the swap, and the retype of a defaulted column needs
                    // the default off first (DEC-1635.7).
                    pbps_model::EnumRebuildStep::Create { .. } => {
                        assert_eq!((names.claims.len(), names.releases.len()), (1, 0));
                    }
                    pbps_model::EnumRebuildStep::Swap { .. } => {
                        assert_eq!((names.claims.len(), names.releases.len()), (0, 1));
                    }
                    pbps_model::EnumRebuildStep::Retype { .. } => {
                        assert!(names.claims.is_empty() && names.releases.is_empty());
                        assert!(fx.requires.iter().any(|r| matches!(
                            r,
                            Requirement::Absent(pbps_model::operation::ObjectKey::Default(_))
                        )));
                    }
                }
            }
            seen.entry(kind).or_default().extend(words(&fx));
        }
        let table = requires_table();
        let mut problems = Vec::new();
        let mut print = String::new();
        for (kinds, doc) in documented(&table) {
            let mut union: BTreeSet<String> = BTreeSet::new();
            for kind in &kinds {
                // The plain name of a kind a row spells with a pattern
                // elsewhere is the one with `to: Some`.
                let label = if kind == "SetPrimaryKey" {
                    "SetPrimaryKey { to: Some }"
                } else {
                    kind.as_str()
                };
                let Some(words) = seen.get(label) else {
                    problems.push(format!("no fixture for {kind}"));
                    continue;
                };
                union.extend(words.iter().map(|w| (*w).to_owned()));
            }
            print.push_str(&format!(
                "{kinds:?}: {}\n",
                union.iter().cloned().collect::<Vec<_>>().join(", ")
            ));
            if union != doc {
                problems.push(format!(
                    "{kinds:?}: the table says {doc:?}, effects say {union:?}"
                ));
            }
        }
        if std::env::var_os("PBPS_AUDIT_PRINT").is_some() {
            eprintln!("{print}");
        }
        assert!(problems.is_empty(), "{problems:#?}");
        let named: BTreeSet<&str> = seen.keys().copied().collect();
        assert!(
            named.len() > 40,
            "the sweep must reach the whole enum: {named:?}"
        );
    }

    /// Reuse every fixture in the exhaustive operation oracle, with module
    /// replacement active. This pins the default lifetimes seen by rebuild
    /// scheduling without introducing a second Change classifier (DEC-2296.12).
    #[test]
    fn every_change_kind_has_its_rebuilt_default_interactions_pinned() {
        let w = world();
        let names = PlanNames::of(&[], &w.ids).unwrap();
        let owners = PlanOwners::new(names, &w.ids, &w.ids);
        let before = Snapshot {
            schema: &w.schema,
            ids: &w.ids,
        };
        let after = Snapshot {
            schema: &w.after,
            ids: &w.ids,
        };
        let mut actual: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
        for (kind, mut change) in fixtures(&w) {
            if let Change::Module(ModuleChange::AlterModule { edit, .. }) = &mut change {
                *edit = ModuleEdit::Rebuild;
            }
            let operations = Operations::expanded(
                1,
                [(
                    Origin::Restoration(Source::Change(0)),
                    PlannedChange::new(change),
                )],
            );
            let result = effects(&operations.as_slice()[0], &owners, before, after);
            let row = actual.entry(kind).or_default();
            if kind == "RebuildPartitionedTable" {
                assert!(result.unwrap_err().to_string().contains("must be expanded"));
                row.insert("endpoint limit: expand the approved rebuild recipe first".into());
                continue;
            }
            let fx = result.unwrap_or_else(|e| panic!("{kind}: {e}"));
            // Keep owner replacement, address and row requirements too: a
            // default's lifetime is not only its explicit DEFAULT events.
            row.insert(format!("finishes: {fx:?}"));
        }
        let actual: String = actual
            .iter()
            .map(|(kind, values)| {
                format!(
                    "{kind}\t{}\n",
                    values.iter().cloned().collect::<Vec<_>>().join(" | ")
                )
            })
            .collect();
        if std::env::var_os("PBPS_AUDIT_PRINT").is_some() {
            eprintln!("DEFAULT-ORACLE-BEGIN\n{actual}DEFAULT-ORACLE-END");
        }
        assert_eq!(actual, include_str!("fixtures/default-rebuild.golden"));
        let named: std::collections::BTreeSet<_> = super::row_kinds(
            &actual
                .lines()
                .map(|l| format!("| `{}` |\n", l.split_once('\t').unwrap().0))
                .collect::<String>(),
        )
        .into_iter()
        .collect();
        assert_eq!(named, super::change_kinds().into_iter().collect());
    }

    /// Negative: a table whose last cell disagrees with the effects is
    /// refused, so the check is not satisfied by an empty comparison.
    #[test]
    fn a_row_that_states_other_effects_than_the_code_makes_is_refused() {
        let doc = documented("| `AddColumn` | 8 | x | y | removes |\n");
        assert_eq!(doc[0].1, BTreeSet::from(["removes".to_owned()]));
        let w = world();
        let names = PlanNames::of(&[], &w.ids).unwrap();
        let owners = PlanOwners::new(names, &w.ids, &w.ids);
        let snapshot = Snapshot {
            schema: &w.schema,
            ids: &w.ids,
        };
        let (kind, change) = fixtures(&w)
            .into_iter()
            .find(|(k, _)| *k == "AddColumn")
            .unwrap();
        let ops = Operations::expanded(
            1,
            [(
                Origin::Restoration(Source::Change(0)),
                PlannedChange::new(change),
            )],
        );
        let fx = effects(&ops.as_slice()[0], &owners, snapshot, snapshot).unwrap();
        assert_eq!(kind, "AddColumn");
        assert_ne!(
            words(&fx)
                .iter()
                .map(|w| w.to_string())
                .collect::<BTreeSet<_>>(),
            doc[0].1
        );
        let _ = w.t.columns.len();
    }
}
