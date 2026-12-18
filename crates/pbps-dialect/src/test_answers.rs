//! `answers_of!`: a test dialect borrows the answers it does not write itself
//! (#3444, DEC-3444.1).
//!
//! Test code only. The macro is exported because the crates that define test
//! dialects (`pbps-diff`) cannot see this crate's `cfg(test)`; defining it
//! emits no code until a fixture invokes it.
//!
//! It is **not** a generator of a trait or of features (DEC-2798.19 rejected
//! that). The trait stays the only definition of every question: each arm below
//! is one method with the trait's own signature whose body calls the base's
//! answer, so a signature the trait changes fails to compile here and in the
//! self-test, and no signature is hidden from the reader of the fixture.
//!
//! A name left out of the call is E0046, since every forwardable method is a
//! required one (DEC-3444.2); a name given twice is E0201.

/// The type names the arms spell out, in one place so an arm is one line of
/// path per type and the macro does not rely on the invoking crate's imports.
#[doc(hidden)]
pub mod t {
    pub use crate::{
        DialectError, ImplicitRelation, Lexicon, PartitionCopy, Preflight, RetypeDependents,
        StaleName, TransactionFraming, TypeChangeRisk, UnnamedDefaultClass,
    };
    pub use pbps_model as model;
    pub use pbps_model::{
        Change, ColumnType, Module, ModuleId, ModuleKind, RiskClass, Role, Schema, SessionZone,
        Strategy, Table, TableName,
    };
}

/// Forwards the named [`Dialect`](crate::Dialect) questions of a test dialect
/// to `base`, one method per name, each answered as `base` answers it.
///
/// ```text
/// impl Dialect for Fixture {
///     fn name(&self) -> &'static str { "fixture" }
///     pbps_dialect::answers_of!(MinimalDialect => lexicon, quote_ident, /* ... */);
/// }
/// ```
///
/// `base` is an expression that does not mention `self`: a unit struct, a
/// constant or a function call. A name that is not a forwardable question is
/// refused at compile time, even beside every one that is:
///
/// ```compile_fail
/// struct Fixture;
/// impl pbps_dialect::Dialect for Fixture {
///     pbps_dialect::answers_of!(
///         pbps_dialect::MinimalDialect =>
///         name, normalize_type, type_change_risk, fold_ident, quote_ident, lexicon,
///         validate_table, intermediate_tables, transaction_framing, probe_framing, implied_grants,
///         retype_dependents, enum_rebuild_dependents, recollate_dependents,
///         nullability_dependents, foreign_key_types_compatible, holds_descriptions,
///         records_conversions, type_change_needs_using, collation_change_risk,
///         generated_table_parts, creation_inline, scratch_text_edges_are_guesses,
///         generation_column_names, generation_table_name_only, validate_module,
///         trigger_table_is_in_text, shares_namespace_with_tables, trigger_names_are_database_wide,
///         overloads, relations_have_row_types, indexes_share_namespace_with_tables,
///         constraints_share_namespace_with_tables, keys_claim_index_name, partition_copy_retry,
///         partition_copy_names, generated_constraint_names, implicit_relation_names,
///         unnamed_primary_key_name, unnamed_default_class, identity_sequence_name,
///         companion_type_names, declares_a_constraint, clones_to_partitions,
///         implicit_relation_fallbacks, bare_name_rank, rebound_modules, schema_bound_teardown,
///         stale_names, ungates_a_restated_trigger, manages_roles, changes_numbering,
///         refuses_dropping_last_column, module_edit, replaces_proven_modules,
///         alters_modules_in_place, rebuilds_tables, needs_table_rebuild, retype_stored,
///         rowid_column, rebuild_performs, rebuild_heads, binds_foreign_keys_to_an_index,
///         has_extensions, manages_row_security, puts_checks_back_unvalidated,
///         has_cross_database_dependencies, names_relations_in_literals, filter_binds_expression,
///         resolved_by_name, compares_names_exactly, engine_effects, expression_reads,
///         symbolic_effects, symbolic_facts, creates_public_executable_routines, validate_role,
///         validate_partition, intermediate_types, preflight, partition_meetings, batch_separator,
///         session_pins, reads_back_at_default, declaration_notes, deprecated_types,
///         no_such_question
///     );
/// }
/// ```
#[doc(hidden)]
#[macro_export]
macro_rules! answers_of {
    (@one $b:expr, name) => {
        fn name(&self) -> &'static str {
            $crate::Dialect::name(&$b)
        }
    };
    (@one $b:expr, normalize_type) => {
        fn normalize_type(&self, ty: &$crate::__t::ColumnType) -> ::core::result::Result<$crate::__t::ColumnType, $crate::__t::DialectError> {
            $crate::Dialect::normalize_type(&$b, ty)
        }
    };
    (@one $b:expr, type_change_risk) => {
        fn type_change_risk(&self, from: &$crate::__t::ColumnType, to: &$crate::__t::ColumnType) -> $crate::__t::TypeChangeRisk {
            $crate::Dialect::type_change_risk(&$b, from, to)
        }
    };
    (@one $b:expr, fold_ident) => {
        fn fold_ident<'a>(&self, ident: &'a str) -> ::std::borrow::Cow<'a, str> {
            $crate::Dialect::fold_ident(&$b, ident)
        }
    };
    (@one $b:expr, quote_ident) => {
        fn quote_ident(&self, ident: &str) -> ::core::result::Result<::std::string::String, $crate::__t::DialectError> {
            $crate::Dialect::quote_ident(&$b, ident)
        }
    };
    (@one $b:expr, lexicon) => {
        fn lexicon(&self) -> $crate::__t::Lexicon {
            $crate::Dialect::lexicon(&$b)
        }
    };
    (@one $b:expr, validate_table) => {
        fn validate_table(&self, name: &$crate::__t::TableName, table: &$crate::__t::Table) -> ::std::vec::Vec<$crate::__t::DialectError> {
            $crate::Dialect::validate_table(&$b, name, table)
        }
    };
    (@one $b:expr, intermediate_tables) => {
        fn intermediate_tables(&self, change: &$crate::__t::Change, strategy: $crate::__t::Strategy) -> ::core::result::Result<::std::vec::Vec<$crate::__t::TableName>, $crate::__t::DialectError> {
            $crate::Dialect::intermediate_tables(&$b, change, strategy)
        }
    };
    (@one $b:expr, transaction_framing) => {
        fn transaction_framing(&self, zone: &$crate::__t::SessionZone) -> $crate::__t::TransactionFraming {
            $crate::Dialect::transaction_framing(&$b, zone)
        }
    };
    (@one $b:expr, probe_framing) => {
        fn probe_framing(&self) -> ::core::option::Option<$crate::__t::TransactionFraming> {
            $crate::Dialect::probe_framing(&$b)
        }
    };
    (@one $b:expr, implied_grants) => {
        fn implied_grants(&self, schema: &mut $crate::__t::Schema) {
            $crate::Dialect::implied_grants(&$b, schema)
        }
    };
    (@one $b:expr, retype_dependents) => {
        fn retype_dependents(&self, from: &$crate::__t::ColumnType, to: &$crate::__t::ColumnType) -> $crate::__t::RetypeDependents {
            $crate::Dialect::retype_dependents(&$b, from, to)
        }
    };
    (@one $b:expr, enum_rebuild_dependents) => {
        fn enum_rebuild_dependents(&self) -> $crate::__t::RetypeDependents {
            $crate::Dialect::enum_rebuild_dependents(&$b)
        }
    };
    (@one $b:expr, recollate_dependents) => {
        fn recollate_dependents(&self) -> $crate::__t::RetypeDependents {
            $crate::Dialect::recollate_dependents(&$b)
        }
    };
    (@one $b:expr, nullability_dependents) => {
        fn nullability_dependents(&self, to_nullable: bool) -> $crate::__t::RetypeDependents {
            $crate::Dialect::nullability_dependents(&$b, to_nullable)
        }
    };
    (@one $b:expr, foreign_key_types_compatible) => {
        fn foreign_key_types_compatible(&self, referencing: &$crate::__t::ColumnType, referenced: &$crate::__t::ColumnType) -> ::core::option::Option<bool> {
            $crate::Dialect::foreign_key_types_compatible(&$b, referencing, referenced)
        }
    };
    (@one $b:expr, holds_descriptions) => {
        fn holds_descriptions(&self) -> bool {
            $crate::Dialect::holds_descriptions(&$b)
        }
    };
    (@one $b:expr, records_conversions) => {
        fn records_conversions(&self) -> bool {
            $crate::Dialect::records_conversions(&$b)
        }
    };
    (@one $b:expr, type_change_needs_using) => {
        fn type_change_needs_using(&self, from: &$crate::__t::ColumnType, to: &$crate::__t::ColumnType) -> bool {
            $crate::Dialect::type_change_needs_using(&$b, from, to)
        }
    };
    (@one $b:expr, collation_change_risk) => {
        fn collation_change_risk(&self, to: &$crate::__t::ColumnType) -> ::core::option::Option<$crate::__t::RiskClass> {
            $crate::Dialect::collation_change_risk(&$b, to)
        }
    };
    (@one $b:expr, generated_table_parts) => {
        fn generated_table_parts(&self, change: &$crate::__t::Change, ids: &$crate::__t::model::IdsFile, functions: &[$crate::__t::model::ModuleId], needs_complete_shape: bool) -> ::core::result::Result<::core::option::Option<::std::vec::Vec<$crate::__t::Change>>, $crate::__t::DialectError> {
            $crate::Dialect::generated_table_parts(&$b, change, ids, functions, needs_complete_shape)
        }
    };
    (@one $b:expr, creation_inline) => {
        fn creation_inline(&self, name: &$crate::__t::model::TableName, table: &$crate::__t::model::Table) -> $crate::creation::Inline {
            $crate::Dialect::creation_inline(&$b, name, table)
        }
    };
    (@one $b:expr, scratch_text_edges_are_guesses) => {
        fn scratch_text_edges_are_guesses(&self) -> bool {
            $crate::Dialect::scratch_text_edges_are_guesses(&$b)
        }
    };
    (@one $b:expr, generation_column_names) => {
        fn generation_column_names(&self, text: &str, table: &$crate::__t::model::TableName) -> ::core::option::Option<::std::collections::BTreeSet<::std::string::String>> {
            $crate::Dialect::generation_column_names(&$b, text, table)
        }
    };
    (@one $b:expr, generation_table_name_only) => {
        fn generation_table_name_only(&self, text: &str, table: &$crate::__t::model::TableName) -> bool {
            $crate::Dialect::generation_table_name_only(&$b, text, table)
        }
    };
    (@one $b:expr, validate_module) => {
        fn validate_module(&self, id: &$crate::__t::ModuleId, module: &$crate::__t::Module) -> ::std::vec::Vec<$crate::__t::DialectError> {
            $crate::Dialect::validate_module(&$b, id, module)
        }
    };
    (@one $b:expr, trigger_table_is_in_text) => {
        fn trigger_table_is_in_text(&self) -> bool {
            $crate::Dialect::trigger_table_is_in_text(&$b)
        }
    };
    (@one $b:expr, shares_namespace_with_tables) => {
        fn shares_namespace_with_tables(&self, kind: $crate::__t::ModuleKind) -> bool {
            $crate::Dialect::shares_namespace_with_tables(&$b, kind)
        }
    };
    (@one $b:expr, trigger_names_are_database_wide) => {
        fn trigger_names_are_database_wide(&self) -> bool {
            $crate::Dialect::trigger_names_are_database_wide(&$b)
        }
    };
    (@one $b:expr, overloads) => {
        fn overloads(&self, kind: $crate::__t::ModuleKind) -> bool {
            $crate::Dialect::overloads(&$b, kind)
        }
    };
    (@one $b:expr, relations_have_row_types) => {
        fn relations_have_row_types(&self) -> bool {
            $crate::Dialect::relations_have_row_types(&$b)
        }
    };
    (@one $b:expr, indexes_share_namespace_with_tables) => {
        fn indexes_share_namespace_with_tables(&self) -> bool {
            $crate::Dialect::indexes_share_namespace_with_tables(&$b)
        }
    };
    (@one $b:expr, constraints_share_namespace_with_tables) => {
        fn constraints_share_namespace_with_tables(&self) -> bool {
            $crate::Dialect::constraints_share_namespace_with_tables(&$b)
        }
    };
    (@one $b:expr, keys_claim_index_name) => {
        fn keys_claim_index_name(&self) -> bool {
            $crate::Dialect::keys_claim_index_name(&$b)
        }
    };
    (@one $b:expr, generated_constraint_names) => {
        fn generated_constraint_names(&self, name: &$crate::__t::TableName, table: &$crate::__t::Table) -> ::std::vec::Vec<$crate::__t::model::ObjectLocalName> {
            $crate::Dialect::generated_constraint_names(&$b, name, table)
        }
    };
    (@one $b:expr, implicit_relation_names) => {
        fn implicit_relation_names(&self, name: &$crate::__t::TableName, table: &$crate::__t::Table) -> ::std::vec::Vec<$crate::__t::ImplicitRelation> {
            $crate::Dialect::implicit_relation_names(&$b, name, table)
        }
    };
    (@one $b:expr, unnamed_primary_key_name) => {
        fn unnamed_primary_key_name(&self, table: &$crate::__t::TableName) -> ::core::option::Option<::std::string::String> {
            $crate::Dialect::unnamed_primary_key_name(&$b, table)
        }
    };
    (@one $b:expr, identity_sequence_name) => {
        fn identity_sequence_name(&self, table: &$crate::__t::TableName, column: &str) -> ::core::option::Option<::std::string::String> {
            $crate::Dialect::identity_sequence_name(&$b, table, column)
        }
    };
    (@one $b:expr, companion_type_names) => {
        fn companion_type_names(&self, name: &$crate::__t::model::ObjectName) -> ::std::vec::Vec<$crate::__t::model::ObjectName> {
            $crate::Dialect::companion_type_names(&$b, name)
        }
    };
    (@one $b:expr, declares_a_constraint) => {
        fn declares_a_constraint(&self, module: &$crate::__t::Module) -> bool {
            $crate::Dialect::declares_a_constraint(&$b, module)
        }
    };
    (@one $b:expr, clones_to_partitions) => {
        fn clones_to_partitions(&self, trigger: &$crate::__t::Module) -> bool {
            $crate::Dialect::clones_to_partitions(&$b, trigger)
        }
    };
    (@one $b:expr, implicit_relation_fallbacks) => {
        fn implicit_relation_fallbacks(&self, name: &$crate::__t::TableName, table: &$crate::__t::Table, suffix: u32) -> ::std::vec::Vec<::std::string::String> {
            $crate::Dialect::implicit_relation_fallbacks(&$b, name, table, suffix)
        }
    };
    (@one $b:expr, bare_name_rank) => {
        fn bare_name_rank(&self, from: &str, to: &str) -> ::core::option::Option<usize> {
            $crate::Dialect::bare_name_rank(&$b, from, to)
        }
    };
    (@one $b:expr, rebound_modules) => {
        fn rebound_modules(&self, declared: &$crate::__t::Schema, arriving: &[$crate::__t::ModuleId], already_changed: &::std::collections::BTreeSet<$crate::__t::ModuleId>) -> ::std::collections::BTreeSet<$crate::__t::ModuleId> {
            $crate::Dialect::rebound_modules(&$b, declared, arriving, already_changed)
        }
    };
    (@one $b:expr, schema_bound_teardown) => {
        fn schema_bound_teardown(&self, base: &$crate::__t::Schema, declared: &$crate::__t::Schema, changes: &[$crate::__t::Change]) -> ::std::collections::BTreeSet<$crate::__t::ModuleId> {
            $crate::Dialect::schema_bound_teardown(&$b, base, declared, changes)
        }
    };
    (@one $b:expr, stale_names) => {
        fn stale_names(&self, base: &$crate::__t::Schema, declared: &$crate::__t::Schema, changes: &[$crate::__t::Change]) -> ::core::result::Result<::std::vec::Vec<$crate::__t::StaleName>, ::std::string::String> {
            $crate::Dialect::stale_names(&$b, base, declared, changes)
        }
    };
    (@one $b:expr, ungates_a_restated_trigger) => {
        fn ungates_a_restated_trigger(&self) -> bool {
            $crate::Dialect::ungates_a_restated_trigger(&$b)
        }
    };
    (@one $b:expr, manages_roles) => {
        fn manages_roles(&self) -> bool {
            $crate::Dialect::manages_roles(&$b)
        }
    };
    (@one $b:expr, changes_numbering) => {
        fn changes_numbering(&self) -> bool {
            $crate::Dialect::changes_numbering(&$b)
        }
    };
    (@one $b:expr, refuses_dropping_last_column) => {
        fn refuses_dropping_last_column(&self) -> bool {
            $crate::Dialect::refuses_dropping_last_column(&$b)
        }
    };
    (@one $b:expr, module_edit) => {
        fn module_edit(&self) -> pbps_model::ModuleEdit {
            $crate::Dialect::module_edit(&$b)
        }
    };
    (@one $b:expr, alters_modules_in_place) => {
        fn alters_modules_in_place(&self, kind: $crate::__t::model::ModuleKind) -> bool {
            $crate::Dialect::alters_modules_in_place(&$b, kind)
        }
    };
    (@one $b:expr, rebuilds_tables) => {
        fn rebuilds_tables(&self) -> bool {
            $crate::Dialect::rebuilds_tables(&$b)
        }
    };
    (@one $b:expr, needs_table_rebuild) => {
        fn needs_table_rebuild(&self, change: &$crate::__t::Change) -> bool {
            $crate::Dialect::needs_table_rebuild(&$b, change)
        }
    };
    (@one $b:expr, rowid_column) => {
        fn rowid_column<'t>(&self, table: &'t $crate::__t::Table) -> ::std::option::Option<&'t $crate::__t::model::ColumnName> {
            $crate::Dialect::rowid_column(&$b, table)
        }
    };
    (@one $b:expr, rebuild_performs) => {
        fn rebuild_performs(&self, change: &$crate::__t::Change) -> bool {
            $crate::Dialect::rebuild_performs(&$b, change)
        }
    };
    (@one $b:expr, rebuild_heads) => {
        fn rebuild_heads(&self, changes: &[$crate::__t::model::PlannedChange]) -> ::std::vec::Vec<::core::option::Option<usize>> {
            $crate::Dialect::rebuild_heads(&$b, changes)
        }
    };
    (@one $b:expr, binds_foreign_keys_to_an_index) => {
        fn binds_foreign_keys_to_an_index(&self) -> bool {
            $crate::Dialect::binds_foreign_keys_to_an_index(&$b)
        }
    };
    (@one $b:expr, has_extensions) => {
        fn has_extensions(&self) -> bool {
            $crate::Dialect::has_extensions(&$b)
        }
    };
    (@one $b:expr, manages_row_security) => {
        fn manages_row_security(&self) -> bool {
            $crate::Dialect::manages_row_security(&$b)
        }
    };
    (@one $b:expr, puts_checks_back_unvalidated) => {
        fn puts_checks_back_unvalidated(&self) -> bool {
            $crate::Dialect::puts_checks_back_unvalidated(&$b)
        }
    };
    (@one $b:expr, has_cross_database_dependencies) => {
        fn has_cross_database_dependencies(&self) -> bool {
            $crate::Dialect::has_cross_database_dependencies(&$b)
        }
    };
    (@one $b:expr, names_relations_in_literals) => {
        fn names_relations_in_literals(&self) -> bool {
            $crate::Dialect::names_relations_in_literals(&$b)
        }
    };
    (@one $b:expr, filter_binds_expression) => {
        fn filter_binds_expression(&self) -> bool {
            $crate::Dialect::filter_binds_expression(&$b)
        }
    };
    (@one $b:expr, compares_names_exactly) => {
        fn compares_names_exactly(&self) -> bool {
            $crate::Dialect::compares_names_exactly(&$b)
        }
    };
    (@one $b:expr, engine_effects) => {
        fn engine_effects(&self, op: &$crate::__t::model::operation::Operation, owners: &dyn $crate::__t::model::operation::Owners, before: $crate::__t::model::operation::Snapshot<'_>, after: $crate::__t::model::operation::Snapshot<'_>, catalog: ::core::option::Option<&$crate::slots::CatalogFacts>, captured: &$crate::__t::model::operation::Captured) -> ::core::result::Result<$crate::__t::model::operation::Effects, $crate::__t::model::operation::OwnerError> {
            $crate::Dialect::engine_effects(&$b, op, owners, before, after, catalog, captured)
        }
    };
    (@one $b:expr, expression_reads) => {
        fn expression_reads(&self, op: &$crate::__t::model::operation::Operation, owners: &dyn $crate::__t::model::operation::Owners) -> ::core::result::Result<::std::vec::Vec<$crate::__t::model::operation::Named>, $crate::__t::model::operation::OwnerError> {
            $crate::Dialect::expression_reads(&$b, op, owners)
        }
    };
    (@one $b:expr, symbolic_effects) => {
        fn symbolic_effects(&self, op: &$crate::__t::model::operation::Operation, owners: &dyn $crate::__t::model::operation::Owners, before: $crate::__t::model::operation::Snapshot<'_>, after: $crate::__t::model::operation::Snapshot<'_>, facts: &$crate::__t::model::operation::symbolic::Facts, lineage: &$crate::__t::model::operation::Lineage) -> ::core::result::Result<$crate::__t::model::operation::Effects, $crate::__t::model::operation::OwnerError> {
            $crate::Dialect::symbolic_effects(&$b, op, owners, before, after, facts, lineage)
        }
    };
    (@one $b:expr, symbolic_facts) => {
        fn symbolic_facts(&self, before: $crate::__t::model::operation::Snapshot<'_>, after: $crate::__t::model::operation::Snapshot<'_>, stored: &$crate::__t::model::operation::MembershipCatalog) -> $crate::__t::model::operation::symbolic::Facts {
            $crate::Dialect::symbolic_facts(&$b, before, after, stored)
        }
    };
    (@one $b:expr, creates_public_executable_routines) => {
        fn creates_public_executable_routines(&self) -> bool {
            $crate::Dialect::creates_public_executable_routines(&$b)
        }
    };
    (@one $b:expr, validate_role) => {
        fn validate_role(&self, name: &$crate::__t::model::RoleName, role: &$crate::__t::Role, schema: &$crate::__t::Schema) -> ::std::vec::Vec<$crate::__t::DialectError> {
            $crate::Dialect::validate_role(&$b, name, role, schema)
        }
    };
    (@one $b:expr, validate_partition) => {
        fn validate_partition(&self, name: &$crate::__t::TableName, partition: &$crate::__t::Table, parent: &$crate::__t::Table) -> ::std::vec::Vec<$crate::__t::DialectError> {
            $crate::Dialect::validate_partition(&$b, name, partition, parent)
        }
    };
    (@one $b:expr, intermediate_types) => {
        fn intermediate_types(&self, change: &$crate::__t::Change, strategy: $crate::__t::Strategy) -> ::core::result::Result<::std::vec::Vec<$crate::__t::model::TypeRef>, $crate::__t::DialectError> {
            $crate::Dialect::intermediate_types(&$b, change, strategy)
        }
    };
    (@one $b:expr, preflight) => {
        fn preflight(&self, names: &$crate::__t::model::plan_names::PlanNames<'_>) -> $crate::__t::Preflight {
            $crate::Dialect::preflight(&$b, names)
        }
    };
    (@one $b:expr, partition_meetings) => {
        fn partition_meetings(&self) -> bool {
            $crate::Dialect::partition_meetings(&$b)
        }
    };
    (@one $b:expr, batch_separator) => {
        fn batch_separator(&self) -> ::core::option::Option<&'static str> {
            $crate::Dialect::batch_separator(&$b)
        }
    };
    (@one $b:expr, session_pins) => {
        fn session_pins(&self, zone: &$crate::__t::SessionZone) -> ::core::option::Option<::std::string::String> {
            $crate::Dialect::session_pins(&$b, zone)
        }
    };
    (@one $b:expr, reads_back_at_default) => {
        fn reads_back_at_default(&self, column: &$crate::__t::model::Column) -> bool {
            $crate::Dialect::reads_back_at_default(&$b, column)
        }
    };
    (@one $b:expr, declaration_notes) => {
        fn declaration_notes(&self, schema: &$crate::__t::Schema) -> ::std::vec::Vec<::std::string::String> {
            $crate::Dialect::declaration_notes(&$b, schema)
        }
    };
    (@one $b:expr, deprecated_types) => {
        fn deprecated_types(&self) -> &'static [(&'static str, &'static str)] {
            $crate::Dialect::deprecated_types(&$b)
        }
    };
    (@one $b:expr, partition_copy_retry) => {
        fn partition_copy_retry<'n>(&self, name: &'n str) -> ::core::option::Option<(&'n str, usize)> {
            $crate::Dialect::partition_copy_retry(&$b, name)
        }
    };
    (@one $b:expr, partition_copy_names) => {
        fn partition_copy_names(&self, leaf: &$crate::__t::TableName, copy: &$crate::__t::PartitionCopy<'_>, asked: &::std::collections::BTreeMap<&str, ::std::collections::BTreeSet<usize>>) -> ::std::vec::Vec<::std::string::String> {
            $crate::Dialect::partition_copy_names(&$b, leaf, copy, asked)
        }
    };
    (@one $b:expr, unnamed_default_class) => {
        fn unnamed_default_class(&self, method: $crate::__t::model::IndexMethod, declared: &[&$crate::__t::model::IndexColumn], stored: &[&$crate::__t::model::IndexColumn]) -> ::std::vec::Vec<$crate::__t::UnnamedDefaultClass> {
            $crate::Dialect::unnamed_default_class(&$b, method, declared, stored)
        }
    };
    (@one $b:expr, replaces_proven_modules) => {
        fn replaces_proven_modules(&self, kind: $crate::__t::ModuleKind) -> bool {
            $crate::Dialect::replaces_proven_modules(&$b, kind)
        }
    };
    (@one $b:expr, retype_stored) => {
        fn retype_stored(&self, stored: &str, retypes: &[$crate::__t::model::StoredRetype]) -> ::core::option::Option<::std::string::String> {
            $crate::Dialect::retype_stored(&$b, stored, retypes)
        }
    };
    (@one $b:expr, resolved_by_name) => {
        fn resolved_by_name(&self, node: &str, path: &[::std::string::String]) -> bool {
            $crate::Dialect::resolved_by_name(&$b, node, path)
        }
    };
    ($base:expr => $($name:ident),+ $(,)?) => {
        $( $crate::answers_of!(@one $base, $name); )+
    };
}

#[cfg(test)]
mod tests {
    use crate::{DescribingDialect, Dialect, MinimalDialect};

    /// Borrows every forwardable answer from a base that differs from
    /// `MinimalDialect` in one answer, so a forward that fell back to the
    /// trait's default instead of the base shows.
    struct Borrower;

    impl Dialect for Borrower {
        // answers-of-list
        crate::answers_of!(
            DescribingDialect =>
        name,
        normalize_type,
        type_change_risk,
        fold_ident,
        quote_ident,
        lexicon,
        validate_table,
        intermediate_tables,
        transaction_framing,
        probe_framing,
        implied_grants,
        retype_dependents,
        enum_rebuild_dependents,
        recollate_dependents,
        nullability_dependents,
        foreign_key_types_compatible,
        holds_descriptions,
        records_conversions,
        type_change_needs_using,
        collation_change_risk,
        generated_table_parts,
        creation_inline,
        scratch_text_edges_are_guesses,
        generation_column_names,
        generation_table_name_only,
        validate_module,
        trigger_table_is_in_text,
        shares_namespace_with_tables,
        trigger_names_are_database_wide,
        overloads,
        relations_have_row_types,
        indexes_share_namespace_with_tables,
        constraints_share_namespace_with_tables,
        keys_claim_index_name,
        generated_constraint_names,
        implicit_relation_names,
        unnamed_primary_key_name,
        identity_sequence_name,
        companion_type_names,
        declares_a_constraint,
        clones_to_partitions,
        implicit_relation_fallbacks,
        bare_name_rank,
        rebound_modules,
        schema_bound_teardown,
        stale_names,
        ungates_a_restated_trigger,
        manages_roles,
        changes_numbering,
        refuses_dropping_last_column,
        module_edit,
        alters_modules_in_place,
        rebuilds_tables,
        needs_table_rebuild,
        rowid_column,
        rebuild_performs,
        rebuild_heads,
        binds_foreign_keys_to_an_index,
        has_extensions,
        manages_row_security,
        puts_checks_back_unvalidated,
        has_cross_database_dependencies,
        names_relations_in_literals,
        filter_binds_expression,
        compares_names_exactly,
        engine_effects,
        expression_reads,
        symbolic_effects,
        symbolic_facts,
        creates_public_executable_routines,
        validate_role,
        validate_partition,
        intermediate_types,
        preflight,
        partition_meetings,
        batch_separator,
        session_pins,
        reads_back_at_default,
        declaration_notes,
        deprecated_types,
        partition_copy_retry,
        partition_copy_names,
        unnamed_default_class,
        replaces_proven_modules,
        retype_stored,
        resolved_by_name
        );
        // end-answers-of-list
    }

    #[test]
    fn a_forward_answers_as_its_base_and_not_as_the_default() {
        assert!(Borrower.holds_descriptions());
        assert!(!MinimalDialect.holds_descriptions());
        assert_eq!(Borrower.name(), MinimalDialect.name());
        assert_eq!(
            Borrower.lexicon().whitespace_is_ascii,
            MinimalDialect.lexicon().whitespace_is_ascii
        );
    }

    #[test]
    fn the_self_test_forwards_every_arm_once() {
        let source = include_str!("test_answers.rs");
        let arms: Vec<&str> = source
            .lines()
            .filter_map(|line| line.trim().strip_prefix("(@one $b:expr, "))
            .filter_map(|rest| rest.strip_suffix(") => {"))
            .collect();
        let list = source
            .split("// answers-of-list")
            .nth(1)
            .and_then(|rest| rest.split("// end-answers-of-list").next())
            .unwrap();
        let used: Vec<&str> = list
            .lines()
            .map(|line| line.trim().trim_end_matches(','))
            .filter(|name| {
                !name.is_empty() && name.chars().all(|c| c == '_' || c.is_ascii_alphanumeric())
            })
            .collect();
        assert_eq!(
            arms, used,
            "an arm is missing from the self-test, or the reverse"
        );
        let unique: std::collections::BTreeSet<_> = arms.iter().collect();
        assert_eq!(unique.len(), arms.len(), "an arm is defined twice");
    }

    #[test]
    fn a_borrowed_constant_answer_is_the_base_answer_for_every_kind_of_argument() {
        use pbps_model::{ModuleKind, Schema, TableName};
        let table = TableName::new("app", "t");
        assert_eq!(
            Borrower.overloads(ModuleKind::Function),
            MinimalDialect.overloads(ModuleKind::Function)
        );
        assert_eq!(
            Borrower.unnamed_primary_key_name(&table),
            MinimalDialect.unnamed_primary_key_name(&table)
        );
        let mut schema = Schema::default();
        Borrower.implied_grants(&mut schema);
        assert_eq!(schema, Schema::default());
        assert_eq!(
            Borrower.deprecated_types(),
            MinimalDialect.deprecated_types()
        );
    }
}
