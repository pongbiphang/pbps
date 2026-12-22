//! Every Change kind has an independently stated structural-use pin (DEC-1503.6).
use super::{TableUse, table_use};
use pbps_model::change::DeleteCause;
use pbps_model::ids::IdsError;
use pbps_model::plan_names::{PlanNames, PlanNamesError};
use pbps_model::*;

#[test]
fn every_change_kind_has_its_complete_shape_and_row_write_classification_pinned() {
    let table = TableName::new("app", "a");
    let parent = TableName::new("app", "parent");
    let source = TableName::new("app", "source");
    let uid: Uid = "t_015030".parse().unwrap();
    let column_uid: Uid = "c_015031".parse().unwrap();
    let column = table.column("id");
    let ty: ColumnType = "integer".parse().unwrap();
    let shape = Box::new(Table::default());
    let mut seen = std::collections::HashSet::new();
    let mut pin = |change: Change, complete: Vec<&TableName>, writes: Vec<&TableName>, seed| {
        // The wire name is the kind whatever family it sits in (#2790).
        seen.insert(
            serde_json::to_value(&change).unwrap()["op"]
                .as_str()
                .unwrap()
                .to_owned(),
        );
        assert_eq!(
            table_use(&change),
            TableUse {
                complete,
                writes,
                seed
            },
            "{change:?}"
        );
    };
    let type_uid: Uid = "y_000001".parse().unwrap();
    let type_name: pbps_model::TypeRef = "app.mood".parse().unwrap();
    let definition = Box::new(pbps_model::ManagedType::Enum {
        values: vec!["ok".into()],
    });
    pin(
        Change::TypeValue(TypeValueChange::AddEnumValue {
            uid: type_uid.clone(),
            name: type_name.clone(),
            value: "new".into(),
            placement: None,
            ordinal: 0,
            definition: definition.clone(),
        }),
        vec![],
        vec![],
        None,
    );
    // A rebuild's retype is a table's alteration; its type-wide steps use no table.
    for (step, complete) in [
        (
            EnumRebuildStep::Retype {
                column_uid: column_uid.clone(),
                column: column.clone(),
                to: pbps_model::ColumnType::reference("app.e".parse().unwrap()),
                array: false,
                values: Box::new(pbps_model::ValueChange::Relabel { removed: vec![] }),
            },
            vec![&table],
        ),
        (
            EnumRebuildStep::Swap {
                definition: definition.clone(),
                comment: None,
                depth: 0,
                over: None,
            },
            vec![],
        ),
    ] {
        pin(
            Change::TypeValue(TypeValueChange::EnumRebuild {
                uid: type_uid.clone(),
                name: type_name.clone(),
                tmp: "app.pbps_rebuild_y_000001".parse().unwrap(),
                step,
            }),
            complete,
            vec![],
            None,
        );
    }
    // Both halves of a domain alteration name a type and no table.
    for half in [
        pbps_model::DomainHalf::Loosen,
        pbps_model::DomainHalf::Tighten,
    ] {
        pin(
            Change::TypeValue(TypeValueChange::AlterDomain {
                uid: type_uid.clone(),
                name: type_name.clone(),
                from: definition.clone(),
                to: definition.clone(),
                half,
            }),
            vec![],
            vec![],
            None,
        );
    }
    pin(
        Change::TypeValue(TypeValueChange::RenameEnumValue {
            uid: type_uid.clone(),
            name: type_name.clone(),
            from: "old".into(),
            to: "new".into(),
            ordinal: 0,
            retained: Vec::new(),
            definition: definition.clone(),
        }),
        vec![],
        vec![],
        None,
    );
    pin(
        Change::Type(TypeChange::CreateType {
            uid: type_uid.clone(),
            name: type_name.clone(),
            definition: definition.clone(),
        }),
        vec![],
        vec![],
        None,
    );
    pin(
        Change::Type(TypeChange::DropType {
            uid: type_uid.clone(),
            name: type_name.clone(),
            definition: definition.clone(),
        }),
        vec![],
        vec![],
        None,
    );
    // A text search object touches no table, and writes no row (DEC-2728.2).
    let search = pbps_model::SearchObject::Dictionary {
        template: "pg_catalog.simple".parse().unwrap(),
        options: Default::default(),
    };
    pin(
        Change::Search(SearchChange::CreateSearch {
            uid: "s_aaaaaa".parse().unwrap(),
            name: "dictionary app.words".parse().unwrap(),
            definition: Box::new(search.clone()),
            unresolved: Vec::new(),
        }),
        vec![],
        vec![],
        None,
    );
    pin(
        Change::Search(SearchChange::DropSearch {
            uid: "s_aaaaaa".parse().unwrap(),
            name: "dictionary app.words".parse().unwrap(),
            definition: Box::new(search.clone()),
        }),
        vec![],
        vec![],
        None,
    );
    for change in [
        Change::Search(SearchChange::AlterSearchDictionary {
            uid: "s_aaaaaa".parse().unwrap(),
            name: "dictionary app.words".parse().unwrap(),
            before: Box::new(search.clone()),
            after: Box::new(search.clone()),
            opaque: Vec::new(),
        }),
        Change::Search(SearchChange::AlterSearchMapping {
            uid: "s_bbbbbb".parse().unwrap(),
            name: "config app.docs".parse().unwrap(),
            before: Box::new(search.clone()),
            after: Box::new(search.clone()),
            opaque: Vec::new(),
        }),
        Change::Search(SearchChange::RenameSearch {
            uid: "s_aaaaaa".parse().unwrap(),
            from: "dictionary app.words".parse().unwrap(),
            to: "dictionary app.terms".parse().unwrap(),
            definition: Box::new(search),
        }),
    ] {
        pin(change, vec![], vec![], None);
    }
    pin(
        Change::Type(TypeChange::RenameType {
            uid: type_uid,
            from: type_name,
            to: "app.feeling".parse().unwrap(),
            definition,
        }),
        vec![],
        vec![],
        None,
    );
    pin(
        Change::Table(TableChange::CreateTable {
            uid: uid.clone(),
            name: table.clone(),
            table: shape.clone(),
            beside_default: None,
            moves_at_most: None,
        }),
        vec![],
        vec![],
        None,
    );
    let mut partition = shape.clone();
    partition.partition_of = Some(PartitionOf {
        parent: parent.clone(),
        bound: PartitionBound::Default,
        columns: Default::default(),
    });
    pin(
        Change::Table(TableChange::CreateTable {
            uid: uid.clone(),
            name: table.clone(),
            table: partition.clone(),
            beside_default: None,
            moves_at_most: None,
        }),
        vec![&parent],
        vec![],
        None,
    );
    pin(
        Change::Table(TableChange::CreateTable {
            uid: uid.clone(),
            name: table.clone(),
            table: partition,
            beside_default: Some(source.clone()),
            moves_at_most: Some(1),
        }),
        vec![&parent],
        vec![&table, &source, &parent],
        None,
    );
    pin(
        Change::Table(TableChange::DropTable {
            uid: uid.clone(),
            name: table.clone(),
            detach_from: None,
        }),
        vec![],
        vec![&table],
        None,
    );
    pin(
        Change::Table(TableChange::DropTable {
            uid: uid.clone(),
            name: table.clone(),
            detach_from: Some(parent.clone()),
        }),
        vec![],
        vec![&table, &parent],
        None,
    );
    pin(
        Change::Partition(PartitionChange::AttachPartition {
            uid: uid.clone(),
            table: table.clone(),
            parent: parent.clone(),
            bound: PartitionBound::Default,
            key: vec![],
            shape: shape.clone(),
            rehearsal: None,
        }),
        vec![&table, &parent],
        vec![&table, &parent],
        None,
    );
    pin(
        Change::Partition(PartitionChange::DetachPartition {
            uid: uid.clone(),
            table: table.clone(),
            parent: parent.clone(),
            names: vec![],
            shape,
        }),
        vec![&table, &parent],
        vec![&table, &parent],
        None,
    );
    pin(
        Change::Table(TableChange::RenameTable {
            uid: uid.clone(),
            from: table.clone(),
            to: source.clone(),
            defaults: vec![],
        }),
        vec![],
        vec![],
        None,
    );
    pin(
        Change::Table(TableChange::RebuildTable {
            restated: Vec::new(),
            rowid: Default::default(),
            uid: uid.clone(),
            name: table.clone(),
            before: Box::default(),
            after: Box::default(),
            layout: Box::default(),
            statistics: false,
            max_rows: pbps_model::DEFAULT_REBUILD_MAX_ROWS,
        }),
        vec![],
        vec![],
        None,
    );
    pin(
        Change::Table(TableChange::EditStoredTypes {
            uid: uid.clone(),
            name: table.clone(),
            stored: String::new(),
            columns: vec![],
        }),
        vec![&table],
        vec![],
        None,
    );
    pin(
        Change::Column(ColumnChange::AddColumn {
            uid: column_uid.clone(),
            table: table.clone(),
            name: "id".into(),
            column: Box::new(Column::new(ty.clone())),
        }),
        vec![&table],
        vec![],
        None,
    );
    pin(
        Change::Column(ColumnChange::DropColumn {
            uid: column_uid.clone(),
            column: column.clone(),
        }),
        vec![&table],
        vec![],
        None,
    );
    pin(
        Change::Column(ColumnChange::RenameColumn {
            uid: column_uid.clone(),
            table: table.clone(),
            from: "id".into(),
            to: "other".into(),
            table_was: None,
        }),
        vec![&table],
        vec![],
        None,
    );
    pin(
        Change::Column(ColumnChange::AlterColumnType {
            uid: column_uid.clone(),
            column: column.clone(),
            from: ty.clone(),
            to: ty.clone(),
            from_nullable: true,
            to_nullable: true,
            from_collation: None,
            to_collation: None,
            through_external_partitions: false,
            using: None,
        }),
        vec![&table],
        vec![],
        None,
    );
    pin(
        Change::Column(ColumnChange::AlterColumnNullability {
            uid: column_uid.clone(),
            column: column.clone(),
            ty: ty.clone(),
            to_nullable: false,
            collation: None,
            through_external_partitions: false,
        }),
        vec![&table],
        vec![],
        None,
    );
    pin(
        Change::Column(ColumnChange::AlterColumnDefault {
            uid: column_uid.clone(),
            column: column.clone(),
            from: None,
            to: Some("1".into()),
        }),
        vec![&table],
        vec![],
        None,
    );
    pin(
        Change::Column(ColumnChange::AlterColumnExpression {
            uid: column_uid.clone(),
            column: column.clone(),
            from: "NULL::integer".into(),
            to: "1".into(),
        }),
        vec![&table],
        vec![],
        None,
    );
    pin(
        Change::Column(ColumnChange::AlterColumnNumbering {
            uid: column_uid.clone(),
            column: column.clone(),
            ty,
            from: ValueSource::None,
            to: ValueSource::None,
        }),
        vec![&table],
        vec![],
        None,
    );
    let computed = ComputedColumn {
        expression: "1".into(),
        persisted: true,
        not_null: false,
    };
    pin(
        Change::Column(ColumnChange::AddComputedColumn {
            table: table.clone(),
            name: "c".into(),
            computed: computed.clone(),
        }),
        vec![&table],
        vec![],
        None,
    );
    pin(
        Change::Column(ColumnChange::DropComputedColumn {
            table: table.clone(),
            name: "c".into(),
            computed,
        }),
        vec![&table],
        vec![],
        None,
    );
    pin(
        Change::Column(ColumnChange::SetColumnDeprecated {
            uid: column_uid,
            column,
            reason: None,
        }),
        vec![&table],
        vec![],
        None,
    );
    pin(
        Change::TableProperty(TablePropertyChange::SetComment {
            target: pbps_model::CommentTarget::Table {
                uid: uid.clone(),
                table: table.clone(),
            },
            text: None,
        }),
        vec![],
        vec![],
        None,
    );
    pin(
        Change::TableProperty(TablePropertyChange::SetReplicaIdentity {
            uid: uid.clone(),
            table: table.clone(),
            to: None,
        }),
        vec![],
        vec![],
        None,
    );
    pin(
        Change::TableProperty(TablePropertyChange::SetStorageParameters {
            uid: uid.clone(),
            table: table.clone(),
            set: Default::default(),
            reset: Default::default(),
        }),
        vec![],
        vec![],
        None,
    );
    pin(
        Change::TableProperty(TablePropertyChange::SetTablePersistence {
            uid: uid.clone(),
            table: table.clone(),
            unlogged: true,
        }),
        vec![],
        vec![],
        None,
    );
    pin(
        Change::Partition(PartitionChange::SetPartitionDefault {
            uid: uid.clone(),
            table: table.clone(),
            parent: parent.clone(),
            column: "id".into(),
            from: None,
            to: None,
            fallback: None,
        }),
        vec![&table],
        vec![],
        None,
    );
    pin(
        Change::Partition(PartitionChange::SetPartitionNotNull {
            uid: uid.clone(),
            table: table.clone(),
            column: "id".into(),
            not_null: true,
        }),
        vec![&table],
        vec![],
        None,
    );
    pin(
        Change::Index(IndexChange::SetIndexStorageParameters {
            table: table.clone(),
            target: IndexPart::PrimaryKey,
            method: Default::default(),
            set: Default::default(),
            reset: Default::default(),
        }),
        vec![],
        vec![],
        None,
    );
    pin(
        Change::Constraint(ConstraintChange::SetPrimaryKey {
            table: table.clone(),
            from: None,
            to: None,
            nonclustered: false,
        }),
        vec![&table],
        vec![],
        None,
    );
    pin(
        Change::Constraint(ConstraintChange::AddUnique {
            table: table.clone(),
            name: "uq".into(),
            constraint: UniqueConstraint {
                columns: vec!["id".into()],
                storage_parameters: Default::default(),
                filegroup: None,
            },
            clustered: false,
        }),
        vec![&table],
        vec![],
        None,
    );
    pin(
        Change::Constraint(ConstraintChange::DropUnique {
            table: table.clone(),
            name: "uq".into(),
        }),
        vec![&table],
        vec![],
        None,
    );
    pin(
        Change::Constraint(ConstraintChange::SetExclusion {
            table: table.clone(),
            name: "xc".into(),
            from: None,
            to: Some(Box::new(pbps_model::ExclusionConstraint {
                method: pbps_model::IndexMethod::Gist,
                keys: vec![pbps_model::ExclusionKey {
                    key: pbps_model::IndexColumn::column("id"),
                    operator: pbps_model::OperatorRef::symbol("&&").unwrap(),
                }],
                include: Vec::new(),
                filter: None,
                storage_parameters: Default::default(),
                timing: pbps_model::ExclusionTiming::Immediate,
            })),
            rehearsal: None,
        }),
        vec![&table],
        vec![],
        None,
    );
    pin(
        Change::Constraint(ConstraintChange::AddForeignKey {
            table: table.clone(),
            name: "fk".into(),
            constraint: Box::new(ForeignKey {
                columns: vec!["id".into()],
                references_table: parent.clone(),
                references_columns: vec!["id".into()],
                on_delete: Default::default(),
                on_update: Default::default(),
            }),
        }),
        vec![&table, &parent],
        vec![],
        None,
    );
    pin(
        Change::Constraint(ConstraintChange::DropForeignKey {
            table: table.clone(),
            name: "fk".into(),
        }),
        vec![&table],
        vec![],
        None,
    );
    pin(
        Change::Constraint(ConstraintChange::AddCheck {
            table: table.clone(),
            name: "ck".into(),
            constraint: CheckConstraint {
                expression: "id > 0".into(),
            },
        }),
        vec![&table],
        vec![],
        None,
    );
    pin(
        Change::Constraint(ConstraintChange::DropCheck {
            table: table.clone(),
            name: "ck".into(),
        }),
        vec![&table],
        vec![],
        None,
    );
    pin(
        Change::Index(IndexChange::AddIndex {
            table: table.clone(),
            name: "ix".into(),
            index: Box::new(Index {
                columns: vec![],
                include: vec![],
                unique: false,
                filter: None,
                method: Default::default(),
                storage_parameters: Default::default(),
                filegroup: None,
            }),
            clustered: false,
            rehearsal: None,
        }),
        vec![&table],
        vec![],
        None,
    );
    pin(
        Change::Index(IndexChange::DropIndex {
            table: table.clone(),
            name: "ix".into(),
        }),
        vec![&table],
        vec![],
        None,
    );
    pin(
        Change::Row(RowChange::InsertRow {
            table: table.clone(),
            key_column: "id".into(),
            identity_key: false,
            key: "1".into(),
            row: Row::default(),
            defaults: Default::default(),
            types: Default::default(),
        }),
        vec![&table],
        vec![&table],
        Some(&table),
    );
    pin(
        Change::Row(RowChange::UpdateRow {
            table: table.clone(),
            key_column: "id".into(),
            key: "1".into(),
            columns: Default::default(),
            unchanged: Default::default(),
            types: Default::default(),
            after_types: Default::default(),
            key_type: None,
        }),
        vec![&table],
        vec![&table],
        Some(&table),
    );
    pin(
        Change::Row(RowChange::DeleteRow {
            table: table.clone(),
            key_column: "id".into(),
            key: "1".into(),
            cause: DeleteCause::Undeclared,
            row: Default::default(),
            dropped: Default::default(),
            types: Default::default(),
            after_types: Default::default(),
            key_type: None,
        }),
        vec![&table],
        vec![&table],
        Some(&table),
    );
    pin(
        Change::Row(RowChange::SetDataMode {
            table: table.clone(),
            from: None,
            to: None,
        }),
        vec![],
        vec![],
        None,
    );
    pin(
        Change::Row(RowChange::SetEnsureKeys {
            table: table.clone(),
            from: Default::default(),
            to: Default::default(),
        }),
        vec![],
        vec![],
        None,
    );
    let function: ModuleId = "app.f(integer)".parse().unwrap();
    let module = Box::new(Module {
        kind: ModuleKind::Function,
        description: None,
        definition: "(integer) RETURNS integer LANGUAGE sql IMMUTABLE RETURN $1".into(),
        options: Default::default(),
    });
    pin(
        Change::Module(ModuleChange::CreateModule {
            id: function.clone(),
            module: module.clone(),
        }),
        vec![],
        vec![],
        None,
    );
    pin(
        Change::Module(ModuleChange::AlterModule {
            id: function.clone(),
            module: module.clone(),
            edit: pbps_model::ModuleEdit::Replace,
            restate: Default::default(),
        }),
        vec![],
        vec![],
        None,
    );
    let trigger = ModuleId::Trigger {
        on: table.clone(),
        name: "writes_rows".into(),
    };
    let mut trigger_module = module.clone();
    trigger_module.kind = ModuleKind::Trigger;
    trigger_module.definition =
        "AFTER INSERT ON app.a FOR EACH ROW EXECUTE FUNCTION app.write_rows()".into();
    pin(
        Change::Module(ModuleChange::CreateModule {
            id: trigger.clone(),
            module: trigger_module.clone(),
        }),
        vec![&table],
        vec![],
        None,
    );
    pin(
        Change::Module(ModuleChange::AlterModule {
            id: trigger,
            module: trigger_module,
            edit: pbps_model::ModuleEdit::Replace,
            restate: Default::default(),
        }),
        vec![&table],
        vec![],
        None,
    );
    pin(
        Change::Module(ModuleChange::DropModule {
            id: function,
            kind: ModuleKind::Function,
        }),
        vec![],
        vec![],
        None,
    );
    let role_uid: Uid = "r_015032".parse().unwrap();
    pin(
        Change::Role(RoleChange::CreateRole {
            uid: role_uid.clone(),
            name: "reader".into(),
        }),
        vec![],
        vec![],
        None,
    );
    pin(
        Change::Role(RoleChange::DropRole {
            uid: role_uid.clone(),
            name: "reader".into(),
            members: vec![],
        }),
        vec![],
        vec![],
        None,
    );
    pin(
        Change::Role(RoleChange::RenameRole {
            uid: role_uid,
            from: "reader".into(),
            to: "writer".into(),
        }),
        vec![],
        vec![],
        None,
    );
    // A package names no table and no row: nothing here reads or writes either.
    pin(
        Change::Extension(ExtensionChange::CreateExtension {
            uid: "e_015032".parse().unwrap(),
            name: "citext".into(),
            definition: pbps_model::Extension {
                schema: "ext".into(),
                version: "1.6".into(),
            },
            requires: Default::default(),
        }),
        vec![],
        vec![],
        None,
    );
    pin(
        Change::Extension(ExtensionChange::DropExtension {
            uid: "e_015032".parse().unwrap(),
            name: "citext".into(),
            definition: pbps_model::Extension {
                schema: "ext".into(),
                version: "1.6".into(),
            },
            requirers: Default::default(),
            releases: Default::default(),
            index_releases: Default::default(),
            search_releases: Default::default(),
        }),
        vec![],
        vec![],
        None,
    );
    pin(
        Change::Extension(ExtensionChange::UpdateExtension {
            uid: "e_015033".parse().unwrap(),
            name: "citext".into(),
            from: pbps_model::Extension {
                schema: "ext".into(),
                version: "1.4".into(),
            },
            to: pbps_model::Extension {
                schema: "ext".into(),
                version: "1.6".into(),
            },
            requires: Default::default(),
            releases: Default::default(),
        }),
        vec![],
        vec![],
        None,
    );
    pin(
        Change::Extension(ExtensionChange::SetExtensionSchema {
            uid: "e_015033".parse().unwrap(),
            name: "citext".into(),
            from: pbps_model::Extension {
                schema: "ext".into(),
                version: "1.6".into(),
            },
            to: pbps_model::Extension {
                schema: "app".into(),
                version: "1.6".into(),
            },
            releases: Default::default(),
        }),
        vec![],
        vec![],
        None,
    );
    pin(
        Change::Permission(GrantChange::Grant {
            role: "reader".into(),
            target: GrantTarget::Schema("app".into()),
            permissions: Default::default(),
        }),
        vec![],
        vec![],
        None,
    );
    pin(
        Change::Permission(GrantChange::Revoke {
            role: "reader".into(),
            target: GrantTarget::Schema("app".into()),
            permissions: Default::default(),
        }),
        vec![],
        vec![],
        None,
    );
    pin(
        Change::Permission(GrantChange::PublicExecution {
            routine: "app.f(integer)".parse().unwrap(),
            access: PublicAccess::Kept,
            origin: RoutineOrigin::Created,
        }),
        vec![],
        vec![],
        None,
    );

    pin(
        Change::Policy(PolicyChange::DropPolicy {
            table: table.clone(),
            name: "visible".into(),
            policy: RowPolicy {
                using: Some("id > 0".into()),
                ..Default::default()
            },
        }),
        vec![],
        vec![],
        None,
    );
    pin(
        Change::Policy(PolicyChange::CreatePolicy {
            table: table.clone(),
            name: "visible".into(),
            policy: RowPolicy {
                using: Some("id > 0".into()),
                ..Default::default()
            },
            origin: RowSecurityOrigin::Created,
        }),
        vec![&table],
        vec![],
        None,
    );
    pin(
        Change::Policy(PolicyChange::SetRowSecurity {
            uid,
            table: table.clone(),
            from: RowSecurity::default(),
            to: RowSecurity {
                enabled: true,
                forced: true,
            },
            origin: RowSecurityOrigin::Created,
        }),
        vec![&table],
        vec![],
        None,
    );

    // A missing pin must fail even if a new variant was classified to compile.
    let source = include_str!("../../../pbps-model/src/change.rs");
    // The kinds are the variants of `Change` and, once it is an enum of
    // families, those of the enums its newtype variants hold (#2790).
    let body_of = |header: &str| {
        source
            .split(header)
            .nth(1)
            .unwrap()
            .split("\n}")
            .next()
            .unwrap()
    };
    let change_body = body_of("pub enum Change {");
    let mut bodies = vec![change_body];
    for line in change_body.lines().map(str::trim) {
        if let Some(inner) = line
            .split_once('(')
            .and_then(|(_, rest)| rest.strip_suffix("),"))
            .filter(|inner| inner.ends_with("Change") && inner.chars().all(char::is_alphanumeric))
        {
            bodies.push(body_of(&format!("pub enum {inner} {{")));
        }
    }
    let variants: usize = bodies
        .iter()
        .map(|body| {
            body.lines()
                .filter(|line| {
                    line.starts_with("    ")
                        && !line.starts_with("        ")
                        && line.trim_end().ends_with(" {")
                        && !line.trim_start().starts_with('/')
                })
                .count()
        })
        .sum();
    assert_eq!(
        seen.len(),
        variants,
        "each Change kind needs a classification pin"
    );
}

#[test]
fn policy_setup_waits_for_complete_generated_columns_without_invalidating_emptiness() {
    let table = TableName::new("app", "a");
    let uid: Uid = "t_011720".parse().unwrap();
    let column = Column::new("integer".parse().unwrap());
    let mut full = Table::default();
    full.columns.insert("id".into(), column.clone());
    let mut generated = column;
    generated.value_source = ValueSource::Generated(Generated {
        expression: "id * 2".into(),
        stored: true,
    });
    full.columns.insert("g".into(), generated.clone());
    let declared = Schema {
        tables: [(table.clone(), full.clone())].into(),
        ..Default::default()
    };
    full.columns.shift_remove(&ColumnName::from("g"));
    let part = |change| {
        let mut p = PlannedChange::new(change);
        p.provenance = Some(Provenance {
            rule: super::RULE,
            role: AddedRole::SplitPart,
            source: "app.a".into(),
            reason: "generated suffix".into(),
        });
        p
    };
    let policy = |owner| {
        PlannedChange::new(Change::Policy(PolicyChange::CreatePolicy {
            table: owner,
            name: "visible".into(),
            policy: RowPolicy {
                using: Some("g > 0".into()),
                with_check: Some("g < 10".into()),
                ..Default::default()
            },
            origin: RowSecurityOrigin::Created,
        }))
    };
    let cs = ChangeSet {
        changes: vec![
            part(Change::Table(TableChange::CreateTable {
                uid: uid.clone(),
                name: table.clone(),
                table: Box::new(full),
                beside_default: None,
                moves_at_most: None,
            })),
            policy(table.clone()),
            PlannedChange::new(Change::Policy(PolicyChange::SetRowSecurity {
                uid,
                table: table.clone(),
                from: RowSecurity::default(),
                to: RowSecurity {
                    enabled: true,
                    forced: true,
                },
                origin: RowSecurityOrigin::Created,
            })),
            policy(TableName::new("app", "other")),
            part(Change::Column(ColumnChange::AddColumn {
                uid: "c_011722".parse().unwrap(),
                table,
                name: "g".into(),
                column: Box::new(generated),
            })),
        ],
    };
    let pg = pbps_dialect::MinimalDialect;
    let constraints = super::constraints(&cs, &declared, &ModuleDeps::new(), &pg);
    assert!(constraints.iter().any(|e| e.before == 4 && e.after == 1));
    assert!(constraints.iter().any(|e| e.before == 4 && e.after == 2));
    assert!(!constraints.iter().any(|e| e.before == 4 && e.after == 3));
    assert_eq!(
        super::gather(&cs.changes[1].change, super::Types::All),
        vec!["g > 0", "g < 10"]
    );
    assert!(super::gather(&cs.changes[2].change, super::Types::All).is_empty());
}

#[test]
fn every_policy_replacement_carries_both_risks_including_mode_flips() {
    let table = TableName::new("app", "docs");
    let uid: Uid = "t_117300".parse().unwrap();
    let mut ids = IdsFile::default();
    ids.tables.insert(uid, table.clone());
    for restrictive in [false, true] {
        let old = RowPolicy {
            restrictive,
            using: Some("id > 0".into()),
            with_check: Some("id < 100".into()),
            ..Default::default()
        };
        for field in 0..6 {
            let mut new = old.clone();
            match field {
                0 => new.command = PolicyCommand::Update,
                1 => new.restrictive = !restrictive,
                2 => new.to = PolicyRoles::Roles(["app_user".into()].into()),
                3 => new.using = Some("id > 5".into()),
                4 => new.with_check = Some("id < 50".into()),
                _ => new.using = None,
            }
            let cs = ChangeSet {
                changes: vec![
                    PlannedChange::new(Change::Policy(PolicyChange::DropPolicy {
                        table: table.clone(),
                        name: "p".into(),
                        policy: old.clone(),
                    })),
                    PlannedChange::new(Change::Policy(PolicyChange::CreatePolicy {
                        table: table.clone(),
                        name: "p".into(),
                        policy: new,
                        origin: RowSecurityOrigin::Standing,
                    })),
                ],
            };
            let both = [RiskClass::Revoke, RiskClass::RowSecurity].into();
            assert_eq!(
                super::risks(&cs, &ids, &pbps_dialect::MinimalDialect),
                vec![both; 2],
                "{restrictive}, field {field}"
            );
        }
    }
}

#[test]
fn policy_replacement_follows_table_uid_across_rename_but_not_name_reuse() {
    let a = TableName::new("app", "a");
    let b = TableName::new("app", "b");
    let old_name = TableName::new("app", "old");
    let first: Uid = "t_117300".parse().unwrap();
    let second: Uid = "t_117301".parse().unwrap();
    let policy = RowPolicy {
        using: Some("id > 0".into()),
        ..Default::default()
    };
    let drop = Change::Policy(PolicyChange::DropPolicy {
        table: a.clone(),
        name: "p".into(),
        policy: policy.clone(),
    });
    let create = |table, name: &str| {
        Change::Policy(PolicyChange::CreatePolicy {
            table,
            name: name.into(),
            policy: RowPolicy {
                restrictive: true,
                ..policy.clone()
            },
            origin: RowSecurityOrigin::Standing,
        })
    };
    let pg = pbps_dialect::MinimalDialect;
    let cs = |changes: Vec<Change>| ChangeSet {
        changes: changes.into_iter().map(PlannedChange::new).collect(),
    };
    let mut ids = IdsFile::default();
    ids.tables.insert(first.clone(), b.clone());
    let renamed = cs(vec![
        drop.clone(),
        Change::Table(TableChange::RenameTable {
            uid: first.clone(),
            from: a.clone(),
            to: b.clone(),
            defaults: vec![],
        }),
        create(b.clone(), "p"),
    ]);
    let risks = super::risks(&renamed, &ids, &pg);
    let both = [RiskClass::Revoke, RiskClass::RowSecurity].into();
    assert_eq!(risks[0], both);
    assert_eq!(risks[2], both);
    ids.tables.insert(first.clone(), old_name.clone());
    ids.tables.insert(second.clone(), a.clone());
    let handed = cs(vec![
        drop.clone(),
        Change::Table(TableChange::RenameTable {
            uid: first.clone(),
            from: a.clone(),
            to: old_name,
            defaults: vec![],
        }),
        Change::Table(TableChange::RenameTable {
            uid: second.clone(),
            from: b.clone(),
            to: a.clone(),
            defaults: vec![],
        }),
        create(a.clone(), "p"),
    ]);
    let risks = super::risks(&handed, &ids, &pg);
    assert_eq!(risks[0], [RiskClass::Revoke].into());
    assert_eq!(risks[3], [RiskClass::Revoke].into());
    ids.tables.insert(first, a.clone());
    ids.tables.insert(second, b.clone());
    for other in [create(b, "p"), create(a, "other")] {
        let risks = super::risks(&cs(vec![drop.clone(), other]), &ids, &pg);
        assert_eq!(risks, vec![[RiskClass::Revoke].into(); 2]);
    }
}

/// Only a dialect that says so reads a trigger's drop and create as a
/// restatement; elsewhere every module drop stays destructive.
#[test]
fn a_dialect_that_does_not_restate_triggers_keeps_a_remade_triggers_drop_destructive() {
    let id = ModuleId::Trigger {
        on: "app.t".parse().unwrap(),
        name: "g".into(),
    };
    let mut ids = IdsFile::default();
    ids.tables
        .insert("t_aaaaaa".parse().unwrap(), "app.t".parse().unwrap());
    let remade = ChangeSet {
        changes: [
            Change::Module(ModuleChange::DropModule {
                id: id.clone(),
                kind: ModuleKind::Trigger,
            }),
            Change::Module(ModuleChange::CreateModule {
                id,
                module: Box::new(Module {
                    kind: ModuleKind::Trigger,
                    description: None,
                    definition: "AFTER INSERT ON app.t EXECUTE FUNCTION app.f()".into(),
                    options: Default::default(),
                }),
            }),
        ]
        .map(PlannedChange::new)
        .into(),
    };
    assert_eq!(
        super::risks(&remade, &ids, &pbps_dialect::MinimalDialect),
        vec![[RiskClass::Destructive].into(), Default::default()]
    );
}

fn with_retired_column_conversion(mut ids: IdsFile) -> IdsFile {
    let retired: Uid = "c_299301".parse().unwrap();
    ids.tombstones.insert(
        retired.clone(),
        Tombstone {
            was: "app.a.old".into(),
            dropped_at: "2026-10-25".into(),
            reason: "unused".into(),
            operator: "tester".into(),
            require: None,
        },
    );
    ids.conversions.insert(
        retired,
        Conversion {
            from: "text".into(),
            to: "integer".into(),
            using: "old::integer".into(),
            allowed_at: "2026-10-24".into(),
            operator: "tester".into(),
        },
    );
    ids
}

#[test]
fn unreadable_history_gives_paired_and_lone_standing_policies_both_risks() {
    let a = TableName::new("app", "a");
    let b = TableName::new("app", "b");
    let first: Uid = "t_299301".parse().unwrap();
    let second: Uid = "t_299302".parse().unwrap();
    let ids = IdsFile {
        tables: [(first.clone(), a.clone()), (second.clone(), b.clone())].into(),
        ..Default::default()
    };
    let swapped = IdsFile {
        tables: [(first.clone(), b.clone()), (second.clone(), a.clone())].into(),
        ..Default::default()
    };
    let retired = with_retired_column_conversion(ids.clone());
    let rename = |uid, from, to| {
        PlannedChange::new(Change::Table(TableChange::RenameTable {
            uid,
            from,
            to,
            defaults: vec![],
        }))
    };
    let cycle = [
        rename(first, a.clone(), b.clone()),
        rename(second, b, a.clone()),
    ];
    let drop = PlannedChange::new(Change::Policy(PolicyChange::DropPolicy {
        table: a.clone(),
        name: "p".into(),
        policy: RowPolicy::default(),
    }));
    let create = |name: &str, origin| {
        PlannedChange::new(Change::Policy(PolicyChange::CreatePolicy {
            table: a.clone(),
            name: name.into(),
            policy: RowPolicy {
                restrictive: true,
                ..Default::default()
            },
            origin,
        }))
    };
    let created = create("fresh", RowSecurityOrigin::Created);
    let standing = create("p", RowSecurityOrigin::Standing);
    let delete_row = PlannedChange::new(Change::Row(RowChange::DeleteRow {
        table: a.clone(),
        key_column: "id".into(),
        key: "1".into(),
        cause: DeleteCause::Undeclared,
        row: Default::default(),
        dropped: Default::default(),
        types: Default::default(),
        after_types: Default::default(),
        key_type: None,
    }));
    let dialect = pbps_dialect::MinimalDialect;
    for policy in [&drop, &standing] {
        let cs = ChangeSet {
            changes: vec![policy.clone()],
        };
        assert!(PlanNames::of(&cs.changes, &ids).is_ok());
        assert_eq!(
            super::risks(&cs, &ids, &dialect),
            vec![[RiskClass::Revoke].into()]
        );
    }
    let without_policy = ChangeSet {
        changes: vec![delete_row.clone()],
    };
    assert_eq!(
        super::risks(&without_policy, &retired, &dialect),
        vec![[RiskClass::DataDelete].into()]
    );

    for policies in [vec![&drop, &standing], vec![&drop], vec![&standing]] {
        let changes = |prefix: &[PlannedChange]| ChangeSet {
            changes: prefix
                .iter()
                .chain(policies.iter().copied())
                .chain([&created, &delete_row])
                .cloned()
                .collect(),
        };
        let collided = changes(&cycle);
        assert!(matches!(
            PlanNames::of(&collided.changes, &swapped),
            Err(PlanNamesError::Collision { .. })
        ));
        let invalid_ids = changes(&[]);
        assert!(matches!(
            PlanNames::of(&invalid_ids.changes, &retired),
            Err(PlanNamesError::Ids(IdsError::OrphanConversion { .. }))
        ));
        let both = [RiskClass::Revoke, RiskClass::RowSecurity].into();
        let mut expected = vec![both; policies.len()];
        expected.extend([Default::default(), [RiskClass::DataDelete].into()]);
        assert_eq!(
            super::risks(&collided, &swapped, &dialect)[cycle.len()..],
            expected
        );
        assert_eq!(super::risks(&invalid_ids, &retired, &dialect), expected);
    }
}

#[path = "generated_tests/dependency_index_tests.rs"]
mod dependency_index;

#[path = "generated_tests/module_edges_tests.rs"]
mod module_edges;

#[test]
fn unreadable_history_gives_no_empty_columns() {
    let table = TableName::new("app", "a");
    let table_uid: Uid = "t_299301".parse().unwrap();
    let column_uid: Uid = "c_299302".parse().unwrap();
    let ids = IdsFile {
        tables: [(table_uid.clone(), table.clone())].into(),
        columns: [(column_uid.clone(), table.column("id"))].into(),
        ..Default::default()
    };
    let cs = ChangeSet {
        changes: vec![
            PlannedChange::new(Change::Table(TableChange::CreateTable {
                uid: table_uid,
                name: table.clone(),
                table: Box::default(),
                beside_default: None,
                moves_at_most: None,
            })),
            PlannedChange::new(Change::Column(ColumnChange::AddColumn {
                uid: column_uid,
                table,
                name: "id".into(),
                column: Box::new(Column::new("integer".parse().unwrap())),
            })),
        ],
    };
    assert_eq!(super::empty_columns(&cs, &ids), [1].into());
    let retired = with_retired_column_conversion(ids);
    assert!(matches!(
        PlanNames::of(&cs.changes, &retired),
        Err(PlanNamesError::Ids(IdsError::OrphanConversion { .. }))
    ));
    assert!(super::empty_columns(&cs, &retired).is_empty());
}

#[test]
fn empty_column_effects_end_at_the_first_write_even_across_a_rename() {
    let uid: Uid = "t_aaaaaa".parse().unwrap();
    let old: TableName = "app.t".parse().unwrap();
    let new: TableName = "app.u".parse().unwrap();
    let ids = IdsFile {
        tables: [(uid.clone(), new.clone())].into(),
        columns: [
            ("c_aaaaaa".parse().unwrap(), new.column("x")),
            ("c_bbbbbb".parse().unwrap(), new.column("y")),
        ]
        .into(),
        ..Default::default()
    };
    let add = |name, uid: &str| {
        Change::Column(ColumnChange::AddColumn {
            uid: uid.parse().unwrap(),
            table: new.clone(),
            name,
            column: Box::new(Column::new("integer".parse().unwrap())),
        })
    };
    let create = Change::Table(TableChange::CreateTable {
        uid: uid.clone(),
        name: old.clone(),
        table: Box::default(),
        beside_default: None,
        moves_at_most: None,
    });
    let row = Change::Row(RowChange::InsertRow {
        table: new.clone(),
        key_column: "id".into(),
        identity_key: false,
        key: "1".into(),
        row: Row::default(),
        defaults: Default::default(),
        types: Default::default(),
    });
    let changes = |steps: Vec<Change>| ChangeSet {
        changes: steps.into_iter().map(PlannedChange::new).collect(),
    };
    let cs = changes(vec![
        create.clone(),
        Change::Table(TableChange::RenameTable {
            uid,
            from: old,
            to: new.clone(),
            defaults: Default::default(),
        }),
        add("x".into(), "c_aaaaaa"),
        row,
        add("y".into(), "c_bbbbbb"),
    ]);
    pbps_model::plan_names::PlanNames::of(&cs.changes, &ids)
        .expect("the fixture has complete name history");
    assert_eq!(super::empty_columns(&cs, &ids), [2].into());
    assert!(
        super::empty_columns(&changes(vec![add("x".into(), "c_aaaaaa")]), &ids).is_empty(),
        "standing ADD COLUMN can write existing rows"
    );
    let mut moving = create;
    if let Change::Table(TableChange::CreateTable {
        name,
        beside_default,
        ..
    }) = &mut moving
    {
        *name = new.clone();
        *beside_default = Some("app.default_rows".parse().unwrap());
    }
    assert!(
        super::empty_columns(&changes(vec![moving, add("x".into(), "c_aaaaaa")]), &ids).is_empty(),
        "moving creation supplies no empty-root evidence"
    );
}

/// A new exclusion constraint's key expression and predicate are expression
/// text, as an index's are: a creation part that calls a function the plan
/// creates must wait for it. A drop builds nothing, and a constraint over
/// plain columns calls nothing.
#[test]
fn a_new_exclusion_reads_its_key_expressions_and_predicate_and_a_drop_reads_none() {
    let exclusion = |key: IndexColumn, filter: Option<&str>| ExclusionConstraint {
        method: IndexMethod::Gist,
        keys: vec![ExclusionKey {
            key,
            operator: OperatorRef::symbol("&&").unwrap(),
        }],
        include: Vec::new(),
        filter: filter.map(str::to_owned),
        storage_parameters: Default::default(),
        timing: ExclusionTiming::Immediate,
    };
    let change = |from: Option<ExclusionConstraint>, to: Option<ExclusionConstraint>| {
        Change::Constraint(ConstraintChange::SetExclusion {
            table: TableName::new("app", "booking"),
            name: "xc".into(),
            from: from.map(Box::new),
            to: to.map(Box::new),
            rehearsal: None,
        })
    };
    let call = IndexColumn {
        key: IndexKey::Expression("app.slot(a)".into()),
        descending: false,
        opclass: None,
        collation: None,
        opclass_parameters: Default::default(),
    };
    assert_eq!(
        super::gather(
            &change(None, Some(exclusion(call.clone(), Some("app.live(b)")))),
            super::Types::All
        ),
        vec!["app.live(b)", "app.slot(a)"]
    );
    // Negative: plain columns and no predicate call nothing.
    assert!(
        super::gather(
            &change(None, Some(exclusion(IndexColumn::column("a"), None))),
            super::Types::All
        )
        .is_empty()
    );
    // Negative: a drop reads no text, whatever the dropped one held.
    assert!(
        super::gather(
            &change(Some(exclusion(call, Some("app.live(b)"))), None),
            super::Types::All
        )
        .is_empty()
    );
}
