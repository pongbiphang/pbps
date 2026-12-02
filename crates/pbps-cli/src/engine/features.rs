//! Per-engine feature declarations (DEC-2798.19).
//!
//! Each engine implements [`Features`] in full, naming either its real
//! implementation or a feature module's `Absent` marker. Associated types have
//! no defaults in stable Rust, so adding a feature stops compilation at every
//! engine until it answers.

pub(crate) mod cluster_roles;
pub(crate) mod column_collations;
pub(crate) mod computed_column_order;
pub(crate) mod conversions;
pub(crate) mod cross_database;
pub(crate) mod data_triggers;
pub(crate) mod database_principals;
pub(crate) mod declared_types;
pub(crate) mod definer_safety;
pub(crate) mod dependency_facts;
pub(crate) mod extensions;
pub(crate) mod filegroups;
pub(crate) mod generated_columns;
pub(crate) mod grant_safety;
pub(crate) mod handover_catalog;
pub(crate) mod logical_replication;
pub(crate) mod module_replacement;
pub(crate) mod operational_cost;
pub(crate) mod partition_maintenance;
pub(crate) mod permission_support;
pub(crate) mod recording_visibility;
pub(crate) mod rehearsal_replay;
pub(crate) mod retained_expressions;
pub(crate) mod routine_pins;
pub(crate) mod row_security;
pub(crate) mod server_verdict;
pub(crate) mod staged_attach;
pub(crate) mod system_versioning;
pub(crate) mod table_expressions;
pub(crate) mod table_rebuilds;
pub(crate) mod target_names;
pub(crate) mod text_search_hints;
pub(crate) mod type_pin_replay;
pub(crate) mod type_prerequisites;
pub(crate) mod type_rebuilds;
pub(crate) mod unlogged_relations;
pub(crate) mod value_spellings;

#[cfg(test)]
mod support_agreement_tests;

/// The optional features an engine implements or declares absent.
///
/// `PlanningDialect` supplies each engine's refusal display name (`E::NAME`,
/// pinned equal to `engine::of(E::DRIVER).name()`), so every feature's
/// `Absent` refusal names the engine as the rest of the CLI does without
/// duplicating a name table.
pub(crate) trait Features:
    crate::emission::Engine + pbps_cli::resolver::server::PlanningDialect
{
    type DataTriggers: data_triggers::Feature<Self>;
    type ColumnCollations: column_collations::Feature<Self>;
    type Filegroups: filegroups::Feature<Self>;
    type CrossDatabase: cross_database::Feature<Self>;
    type SystemVersioning: system_versioning::Feature<Self>;
    type GeneratedColumns: generated_columns::Feature<Self>;
    type RowSecurity: row_security::Feature<Self>;
    type ModuleReplacement: module_replacement::Feature<Self>;
    type DefinerSafety: definer_safety::Feature<Self>;
    type Conversions: conversions::Feature<Self>;
    type TableExpressions: table_expressions::Feature<Self>;
    type Extensions: extensions::Feature<Self>;
    type ClusterRoles: cluster_roles::Feature<Self>;
    type DatabasePrincipals: database_principals::Feature<Self>;
    type PermissionSupport: permission_support::Feature<Self>;
    type GrantSafety: grant_safety::Feature<Self>;
    type RetainedExpressions: retained_expressions::Feature<Self>;
    type StagedAttach: staged_attach::Feature<Self>;
    type RehearsalReplay: rehearsal_replay::Feature<Self>;
    type DeclaredTypes: declared_types::Feature<Self>;
    type TypeRebuilds: type_rebuilds::Feature<Self>;
    type TypePrerequisites: type_prerequisites::Feature<Self>;
    type TypePinReplay: type_pin_replay::Feature<Self>;
    type RoutinePins: routine_pins::Feature<Self>;
    type TableRebuilds: table_rebuilds::Feature<Self>;
    type ComputedColumnOrder: computed_column_order::Feature<Self>;
    type LogicalReplication: logical_replication::Feature<Self>;
    type PartitionMaintenance: partition_maintenance::Feature<Self>;
    type HandoverCatalog: handover_catalog::Feature<Self>;
    type ServerVerdict: server_verdict::Feature<Self>;
    type ValueSpellings: value_spellings::Feature<Self>;
    type OperationalCost: operational_cost::Feature<Self>;
    type TargetNames: target_names::Feature<Self>;
    type UnloggedRelations: unlogged_relations::Feature<Self>;
    type DependencyFacts: dependency_facts::Feature<Self>;
    type TextSearchHints: text_search_hints::Feature<Self>;
    type RecordingVisibility: recording_visibility::Feature<Self>;
}

impl Features for pbps_pg::Postgres {
    type DataTriggers = data_triggers::Postgres;
    type ColumnCollations = column_collations::Absent;
    type Filegroups = filegroups::Absent;
    type CrossDatabase = cross_database::Absent;
    type SystemVersioning = system_versioning::Absent;
    type GeneratedColumns = generated_columns::Postgres;
    type RowSecurity = row_security::Postgres;
    type ModuleReplacement = module_replacement::Postgres;
    type DefinerSafety = definer_safety::Postgres;
    type Conversions = conversions::Postgres;
    type TableExpressions = table_expressions::Postgres;
    type Extensions = extensions::Postgres;
    type ClusterRoles = cluster_roles::Postgres;
    type DatabasePrincipals = database_principals::Postgres;
    type PermissionSupport = permission_support::Postgres;
    type GrantSafety = grant_safety::Postgres;
    type RetainedExpressions = retained_expressions::Postgres;
    type StagedAttach = staged_attach::Postgres;
    type RehearsalReplay = rehearsal_replay::Postgres;
    type DeclaredTypes = declared_types::Postgres;
    type TypeRebuilds = type_rebuilds::Postgres;
    type TypePrerequisites = type_prerequisites::Postgres;
    type TypePinReplay = type_pin_replay::Postgres;
    type RoutinePins = routine_pins::Postgres;
    type TableRebuilds = table_rebuilds::Postgres;
    type ComputedColumnOrder = computed_column_order::Absent;
    type LogicalReplication = logical_replication::Postgres;
    type PartitionMaintenance = partition_maintenance::Postgres;
    type HandoverCatalog = handover_catalog::Postgres;
    type ServerVerdict = server_verdict::Postgres;
    type ValueSpellings = value_spellings::Postgres;
    type OperationalCost = operational_cost::Postgres;
    type TargetNames = target_names::Postgres;
    type UnloggedRelations = unlogged_relations::Postgres;
    type DependencyFacts = dependency_facts::Postgres;
    type TextSearchHints = text_search_hints::Postgres;
    type RecordingVisibility = recording_visibility::Postgres;
}

impl Features for pbps_mssql::Mssql {
    type DataTriggers = data_triggers::Absent;
    type ColumnCollations = column_collations::Mssql;
    type Filegroups = filegroups::Mssql;
    type CrossDatabase = cross_database::Mssql;
    type SystemVersioning = system_versioning::Mssql;
    type GeneratedColumns = generated_columns::Mssql;
    type RowSecurity = row_security::Absent;
    type ModuleReplacement = module_replacement::Mssql;
    type DefinerSafety = definer_safety::Absent;
    type Conversions = conversions::Absent;
    type TableExpressions = table_expressions::Absent;
    type Extensions = extensions::Absent;
    type ClusterRoles = cluster_roles::Mssql;
    type DatabasePrincipals = database_principals::Mssql;
    type PermissionSupport = permission_support::Mssql;
    type GrantSafety = grant_safety::Mssql;
    type RetainedExpressions = retained_expressions::Mssql;
    type StagedAttach = staged_attach::Mssql;
    type RehearsalReplay = rehearsal_replay::Absent;
    type DeclaredTypes = declared_types::Mssql;
    type TypeRebuilds = type_rebuilds::Mssql;
    type TypePrerequisites = type_prerequisites::Mssql;
    type TypePinReplay = type_pin_replay::Mssql;
    type RoutinePins = routine_pins::Mssql;
    type TableRebuilds = table_rebuilds::Mssql;
    type ComputedColumnOrder = computed_column_order::Mssql;
    type LogicalReplication = logical_replication::Mssql;
    type PartitionMaintenance = partition_maintenance::Mssql;
    type HandoverCatalog = handover_catalog::Mssql;
    type ServerVerdict = server_verdict::Mssql;
    type ValueSpellings = value_spellings::Mssql;
    type OperationalCost = operational_cost::Mssql;
    type TargetNames = target_names::Mssql;
    type UnloggedRelations = unlogged_relations::Absent;
    type DependencyFacts = dependency_facts::Absent;
    type TextSearchHints = text_search_hints::Absent;
    type RecordingVisibility = recording_visibility::Mssql;
}

impl Features for pbps_sqlite::dialect::Sqlite {
    type DataTriggers = data_triggers::Absent;
    type ColumnCollations = column_collations::Absent;
    type Filegroups = filegroups::Absent;
    type CrossDatabase = cross_database::Absent;
    type SystemVersioning = system_versioning::Absent;
    type GeneratedColumns = generated_columns::Sqlite;
    type RowSecurity = row_security::Absent;
    type ModuleReplacement = module_replacement::Sqlite;
    type DefinerSafety = definer_safety::Sqlite;
    type Conversions = conversions::Sqlite;
    type TableExpressions = table_expressions::Absent;
    type Extensions = extensions::Absent;
    type ClusterRoles = cluster_roles::Sqlite;
    type DatabasePrincipals = database_principals::Sqlite;
    type PermissionSupport = permission_support::Sqlite;
    type GrantSafety = grant_safety::Sqlite;
    type RetainedExpressions = retained_expressions::Sqlite;
    type StagedAttach = staged_attach::Sqlite;
    type RehearsalReplay = rehearsal_replay::Absent;
    type DeclaredTypes = declared_types::Sqlite;
    type TypeRebuilds = type_rebuilds::Sqlite;
    type TypePrerequisites = type_prerequisites::Sqlite;
    type TypePinReplay = type_pin_replay::Sqlite;
    type RoutinePins = routine_pins::Sqlite;
    type TableRebuilds = table_rebuilds::Sqlite;
    type ComputedColumnOrder = computed_column_order::Absent;
    type LogicalReplication = logical_replication::Sqlite;
    type PartitionMaintenance = partition_maintenance::Sqlite;
    type HandoverCatalog = handover_catalog::Sqlite;
    type ServerVerdict = server_verdict::Sqlite;
    type ValueSpellings = value_spellings::Sqlite;
    type OperationalCost = operational_cost::Absent;
    type TargetNames = target_names::Sqlite;
    type UnloggedRelations = unlogged_relations::Sqlite;
    type DependencyFacts = dependency_facts::Absent;
    type TextSearchHints = text_search_hints::Absent;
    type RecordingVisibility = recording_visibility::Sqlite;
}
