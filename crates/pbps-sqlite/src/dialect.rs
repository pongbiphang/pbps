//! The SQLite dialect (#2950, item 2): names, quoting, the type table and what
//! is refused, answered for the pure side of the engine.
//!
//! [`Sqlite`] implements [`Dialect`]. Everything a declaration, a differ or a
//! scan asks of the engine without a connection is answered here or in
//! `ident`, `types`, `validate`, `lexis` and `names`; the SQL a change becomes
//! is the emitter's (`emit`), reached through `PlanDialect`, whose plan type is
//! the differ's sealed one.

use std::borrow::Cow;

use pbps_dialect::{
    Dialect, DialectError, Lexicon, PlanDialect, Statement, TransactionFraming, TypeChangeRisk,
};
use pbps_model::{
    Change, ColumnType, Module, ModuleId, ModuleKind, Role, SessionZone, Strategy, Table, TableName,
};

use crate::catalog::text::{self, Strings};
use crate::{DEFAULT_VERSION_FLOOR, TRANSACTION, Version, ident, lexis, types, validate};
use crate::{emit, ordering, reads, stale};

/// The SQLite dialect. Holds the version floor as a value: the
/// oldest SQLite the project targets, which later items gate what they write
/// on. The project field that sets it belongs to the wiring.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sqlite {
    floor: Version,
}

impl Sqlite {
    /// A dialect for a project that targets `floor` and later.
    #[must_use]
    pub const fn with_floor(floor: Version) -> Self {
        Self { floor }
    }

    /// The oldest SQLite this dialect writes for.
    #[must_use]
    pub const fn floor(&self) -> Version {
        self.floor
    }

    /// Whether a feature that arrived in `version` may be written.
    #[must_use]
    pub fn at_least(&self, version: Version) -> bool {
        self.floor >= version
    }
}

impl Default for Sqlite {
    fn default() -> Self {
        Self::with_floor(DEFAULT_VERSION_FLOOR)
    }
}

impl Dialect for Sqlite {
    fn name(&self) -> &'static str {
        types::DIALECT
    }

    /// **Yes**, measured: `cannot drop column: no other columns exist`, and a
    /// generated column is not one that stays (#2963, DEC-2963.1).
    fn refuses_dropping_last_column(&self) -> bool {
        true
    }

    fn lexicon(&self) -> Lexicon {
        ident::LEXICON
    }

    /// A name in code, read with SQLite's own lexis: the shared scanner nests
    /// block comments, so it could miss a name SQLite reads as code. Where the
    /// engine will hold the text as a check, a predicate or a key, the name must
    /// also be one whose drop it refuses: the callers that ask about a column of
    /// one table (a check, a predicate, an index key, a generated column) get
    /// the engine's answer, and a text it will not hold (a view's or a
    /// trigger's) keeps the scan (DEC-3536.2). A call, a type or a collation is
    /// asked through [`Self::generation_may_call`], which stays the scan.
    fn may_name(&self, text: &str, name: &str) -> bool {
        ordering::may_name(text, name) && reads::holds_column(text, name).unwrap_or(true)
    }

    fn generation_may_call(&self, text: &str, name: &str) -> bool {
        ordering::may_name(text, name)
    }

    /// A column an expression, a predicate or a check reads: the name in code,
    /// and a single-quoted name after a qualifier's dot, which the engine reads
    /// as a column (`t.'v'`). A generated column cannot hold a qualifier (the
    /// engine refuses it), so its inputs are what [`Self::may_name`] says. A
    /// column the engine drops with the text standing is not held, whatever the
    /// scan thinks (`length(b)` over a column `length`); where it cannot say,
    /// the scan decides (DEC-3536.2).
    fn generation_may_read_column(&self, text: &str, column: &pbps_model::ColumnName) -> bool {
        ordering::may_read_column(text, column.raw())
            && reads::holds_column(text, column.raw()).unwrap_or(true)
    }

    fn rebound_by_moved_names(
        &self,
        kind: pbps_dialect::KeptText,
        text: &str,
        before: &[&str],
        after: &[&str],
        moved: &[&str],
    ) -> Option<pbps_dialect::Rebound> {
        reads::rebound(kind, text, before, after, moved)
    }

    /// SQLite has the one schema, `main`: a name qualified with it is the name.
    fn may_name_qualified(&self, text: &str, schema: &str, name: &str) -> bool {
        schema == validate::SCHEMA && ordering::may_name(text, name)
    }

    fn may_name_qualified_exact(&self, text: &str, schema: &str, name: &str) -> bool {
        schema == validate::SCHEMA && text::names(text, name, |a, b| a == b, Strings::Never)
    }

    /// SQLite has no module that is called by a two-part name (no functions or
    /// procedures), so nothing in a definition is one.
    /// The comparison form of a view's body or a trigger's definition, read
    /// with SQLite's own lexis: only layout may separate two that compare equal
    /// (the shared scanner nests block comments, so it would read some of the
    /// text as one).
    fn normalize_definition(&self, definition: &str) -> String {
        // Of what SQLite keeps (`lexis::kept`): a body declared with its `;`
        // is the body SQLite stores without it, for the differ as for the
        // read-back below.
        lexis::layout(lexis::kept(definition))
    }

    /// What the plan wrote against what is read back, in the comparison form
    /// and not byte for byte: SQLite keeps the statement's text, which ends
    /// where the statement does, so a body declared with a closing line
    /// ending (`definition: |`) or its `;` reads back without it. Exact
    /// equality refused every such view as changed by someone else.
    fn module_matches_declaration(
        &self,
        wrote: &pbps_model::Module,
        now: &pbps_model::Module,
    ) -> bool {
        wrote.kind == now.kind
            && wrote.options == now.options
            && self.normalize_definition(&wrote.definition)
                == self.normalize_definition(&now.definition)
    }

    fn qualified_calls(&self, _text: &str) -> Vec<(String, String)> {
        Vec::new()
    }

    /// The views a change leaves invalid, which SQLite then refuses to rename
    /// or drop a column beside, and the triggers that cannot stand beside the
    /// change (see `ordering`).
    fn schema_bound_teardown(
        &self,
        base: &pbps_model::Schema,
        declared: &pbps_model::Schema,
        changes: &[Change],
    ) -> std::collections::BTreeSet<ModuleId> {
        ordering::teardown(base, declared, changes)
    }

    fn stale_names(
        &self,
        base: &pbps_model::Schema,
        declared: &pbps_model::Schema,
        changes: &[Change],
    ) -> Result<Vec<pbps_dialect::StaleName>, String> {
        stale::stale_names(base, declared, changes).map_err(|error| stale::explained(&error))
    }

    /// A trigger made again around a change is not a drop anyone asked for
    /// (design §7 of #3093).
    fn ungates_a_restated_trigger(&self) -> bool {
        true
    }

    fn engine_effects(
        &self,
        op: &pbps_model::operation::Operation,
        owners: &dyn pbps_model::operation::Owners,
        before: pbps_model::operation::Snapshot<'_>,
        after: pbps_model::operation::Snapshot<'_>,
        _catalog: Option<&pbps_dialect::slots::CatalogFacts>,
        _captured: &pbps_model::operation::Captured,
    ) -> Result<pbps_model::operation::Effects, pbps_model::operation::OwnerError> {
        ordering::effects(self, op, owners, before, after)
    }

    /// The code of a definition, read with SQLite's own lexis: the shared
    /// scanner nests block comments, SQLite does not.
    fn code_only(&self, definition: &str) -> String {
        lexis::code_only(definition)
    }

    fn fold_ident<'a>(&self, ident: &'a str) -> Cow<'a, str> {
        ident::fold(ident)
    }

    fn quote_ident(&self, ident: &str) -> Result<String, DialectError> {
        ident::quote(ident)
    }

    fn normalize_type(&self, ty: &ColumnType) -> Result<ColumnType, DialectError> {
        types::normalize(ty)
    }

    fn type_change_risk(&self, from: &ColumnType, to: &ColumnType) -> TypeChangeRisk {
        types::change_risk(from, to)
    }

    fn retype_stored(&self, stored: &str, retypes: &[pbps_model::StoredRetype]) -> Option<String> {
        crate::retype::edited(stored, retypes)
    }

    fn rowid_column<'t>(&self, table: &'t Table) -> Option<&'t pbps_model::ColumnName> {
        crate::emit::table_rebuild::alias(table)
    }

    fn needs_table_rebuild(&self, change: &pbps_model::Change) -> bool {
        crate::emit::need::reason(change).is_some()
    }

    fn rebuild_writes_added_column(
        &self,
        change: &pbps_model::Change,
        after: Option<&pbps_model::Table>,
    ) -> Option<pbps_dialect::AddedByRebuild> {
        crate::emit::need::written_by_the_rebuild(change, after)
    }

    fn no_rebuild_reason(&self, change: &pbps_model::Change) -> Option<String> {
        crate::emit::need::no_rebuild_reason(change)
    }

    fn rebuild_performs(&self, change: &pbps_model::Change) -> bool {
        crate::emit::table_rebuild::performs(change)
    }

    fn rebuild_heads(&self, changes: &[pbps_model::PlannedChange]) -> Vec<Option<usize>> {
        crate::emit::table_rebuild::heads(changes)
    }

    /// A key is found by the parent's column names whenever it is used, and
    /// `foreign_key_check` says one that is not found (measured, DEC-2950.43).
    fn binds_foreign_keys_to_an_index(&self) -> bool {
        false
    }

    fn validate_table(&self, name: &TableName, table: &Table) -> Vec<DialectError> {
        validate::table(name, table)
    }

    /// With the schema at hand, a foreign key is also held to its parent's
    /// keys: SQLite would create the child and refuse every write to it.
    fn validate_table_in_schema(
        &self,
        name: &TableName,
        table: &Table,
        sources: pbps_model::diagnostic::ColumnSources<'_>,
        schema: &pbps_model::Schema,
    ) -> Vec<DialectError> {
        let mut found = self.validate_table_sources(name, table, sources);
        found.extend(validate::foreign_key_parents(name, table, schema));
        found
    }

    fn validate_module(&self, id: &ModuleId, module: &Module) -> Vec<DialectError> {
        validate::module(id, module)
    }

    /// A trigger is also held to what it is on: the timing and `UPDATE OF`.
    fn validate_module_in_schema(
        &self,
        id: &ModuleId,
        module: &Module,
        schema: &pbps_model::Schema,
    ) -> Vec<DialectError> {
        validate::module_in_schema(id, module, schema)
    }

    fn validate_role(
        &self,
        name: &pbps_model::RoleName,
        role: &Role,
        _schema: &pbps_model::Schema,
    ) -> Vec<DialectError> {
        validate::role(name, role)
    }

    /// Views are in the tables' namespace (measured: a view and a table of one
    /// name collide). A trigger has a namespace of its own, and a procedure or
    /// a function does not exist.
    fn shares_namespace_with_tables(&self, kind: ModuleKind) -> bool {
        match kind {
            ModuleKind::View => true,
            ModuleKind::Procedure | ModuleKind::Function | ModuleKind::Trigger => false,
        }
    }

    /// Measured: a second trigger of a name fails (`trigger g already
    /// exists`) on another table too, and in another ASCII case.
    fn trigger_names_are_database_wide(&self) -> bool {
        true
    }

    /// Measured: an index may not be named like a table, a view or any other
    /// index in the database, whichever table it is on.
    fn indexes_share_namespace_with_tables(&self) -> bool {
        true
    }

    /// Measured: constraint names are unique nowhere. Two checks, or a primary
    /// key and a unique constraint, may share one, even in another case.
    fn constraints_share_namespace_with_tables(&self) -> bool {
        false
    }

    /// Measured: `CONSTRAINT k PRIMARY KEY` and `CONSTRAINT k UNIQUE` create
    /// `sqlite_autoindex_<table>_N` rather than a `sqlite_schema` entry named
    /// `k`, so a key's name does not claim an index name.
    fn keys_claim_index_name(&self) -> bool {
        false
    }

    /// A partial index's `WHERE` takes the table's own columns and
    /// deterministic built-ins; it names no module.
    fn filter_binds_expression(&self) -> bool {
        false
    }

    /// SQLite has no roles at all, so none is the tool's to create, rename or
    /// drop. The trait's default says `true`, which would claim they are.
    fn manages_roles(&self) -> bool {
        false
    }

    /// `BEGIN IMMEDIATE`; SQLite has no session time zone.
    fn transaction_framing(&self, _zone: &SessionZone) -> TransactionFraming {
        TRANSACTION
    }

    /// `BEGIN`; holds a read snapshot without taking the write lock.
    fn read_transaction_framing(&self, _zone: &SessionZone) -> TransactionFraming {
        crate::READ
    }

    /// None: a built-in SQLite expression cannot write, so a probe needs no
    /// transaction of its own to undo one.
    fn probe_framing(&self) -> Option<TransactionFraming> {
        None
    }

    /// The tables a change's statements hold under a name neither the baseline
    /// nor the plan has, read from the statements the emitter writes.
    fn intermediate_tables(
        &self,
        change: &Change,
        _strategy: Strategy,
    ) -> Result<Vec<TableName>, DialectError> {
        // A rebuild is not emitted on its own, and the name it takes is its
        // table's identity's.
        if let Change::Table(pbps_model::TableChange::RebuildTable { uid, name, .. }) = change {
            return Ok(vec![emit::table::intermediate(uid, &name.schema)]);
        }
        Ok(pbps_dialect::lower::intermediate_tables(&emit::emit(
            self, change,
        )?))
    }

    fn statement_count(
        &self,
        change: &Change,
        _strategy: Strategy,
        _mode: pbps_model::PlanMode,
    ) -> Result<usize, DialectError> {
        // A foreign key is never a statement of its own here: in a plan it is
        // written inside its table's `CREATE`, or the plan is not emitted.
        if matches!(
            change,
            Change::Constraint(pbps_model::ConstraintChange::AddForeignKey { .. })
        ) {
            return Ok(0);
        }
        emit::emit(self, change).map(|statements| statements.len())
    }

    fn statement_count_in(
        &self,
        changes: &[pbps_model::PlannedChange],
        position: usize,
        mode: pbps_model::PlanMode,
    ) -> Result<usize, DialectError> {
        self.emitted_at(changes, position, mode)
            .map(|statements| statements.len())
    }

    fn prepare_statement_count<'a>(
        &'a self,
        changes: &'a [pbps_model::PlannedChange],
        mode: pbps_model::PlanMode,
    ) -> Box<dyn Fn(usize) -> Result<usize, DialectError> + 'a> {
        let emit = self.emissions(changes, mode);
        Box::new(move |position| emit(position).map(|statements| statements.len()))
    }

    // Answers that say "none" or give a constant, each written out so that it
    // is this dialect's own answer and not one it inherits (#3444, DEC-3444.2).
    fn implied_grants(&self, _schema: &mut pbps_model::Schema) {}
    fn retype_dependents(
        &self,
        _from: &ColumnType,
        _to: &ColumnType,
    ) -> pbps_dialect::RetypeDependents {
        pbps_dialect::RetypeDependents::default()
    }
    fn enum_rebuild_dependents(&self) -> pbps_dialect::RetypeDependents {
        pbps_dialect::RetypeDependents::default()
    }
    fn recollate_dependents(&self) -> pbps_dialect::RetypeDependents {
        pbps_dialect::RetypeDependents::default()
    }
    fn nullability_dependents(&self, _to_nullable: bool) -> pbps_dialect::RetypeDependents {
        pbps_dialect::RetypeDependents::default()
    }
    fn foreign_key_types_compatible(
        &self,
        _referencing: &ColumnType,
        _referenced: &ColumnType,
    ) -> Option<bool> {
        None
    }
    fn holds_descriptions(&self) -> bool {
        false
    }
    fn records_conversions(&self) -> bool {
        false
    }
    fn type_change_needs_using(&self, _from: &ColumnType, _to: &ColumnType) -> bool {
        false
    }
    fn collation_change_risk(&self, _to: &ColumnType) -> Option<pbps_model::RiskClass> {
        None
    }
    fn generated_table_parts(
        &self,
        _change: &Change,
        _ids: &pbps_model::IdsFile,
        _functions: &[pbps_model::ModuleId],
        _needs_complete_shape: bool,
    ) -> Result<Option<Vec<Change>>, DialectError> {
        Ok(None)
    }
    fn creation_inline(
        &self,
        _name: &pbps_model::TableName,
        _table: &pbps_model::Table,
    ) -> pbps_dialect::creation::Inline {
        pbps_dialect::creation::Inline::default()
    }
    fn scratch_text_edges_are_guesses(&self) -> bool {
        false
    }
    fn generation_column_names(
        &self,
        _text: &str,
        _table: &pbps_model::TableName,
    ) -> Option<std::collections::BTreeSet<String>> {
        None
    }
    fn generation_table_name_only(&self, _text: &str, _table: &pbps_model::TableName) -> bool {
        false
    }
    fn trigger_table_is_in_text(&self) -> bool {
        true
    }
    fn overloads(&self, _kind: ModuleKind) -> bool {
        false
    }
    fn relations_have_row_types(&self) -> bool {
        false
    }
    fn partition_copy_retry<'n>(&self, _name: &'n str) -> Option<(&'n str, usize)> {
        None
    }
    fn partition_copy_names(
        &self,
        _leaf: &TableName,
        _copy: &pbps_dialect::PartitionCopy<'_>,
        _asked: &std::collections::BTreeMap<&str, std::collections::BTreeSet<usize>>,
    ) -> Vec<String> {
        Vec::new()
    }
    fn generated_constraint_names(
        &self,
        _name: &TableName,
        _table: &Table,
    ) -> Vec<pbps_model::ObjectLocalName> {
        Vec::new()
    }
    fn implicit_relation_names(
        &self,
        _name: &TableName,
        _table: &Table,
    ) -> Vec<pbps_dialect::ImplicitRelation> {
        Vec::new()
    }
    fn unnamed_primary_key_name(&self, _table: &TableName) -> Option<String> {
        None
    }
    fn unnamed_default_class(
        &self,
        _method: pbps_model::IndexMethod,
        _declared: &[&pbps_model::IndexColumn],
        _stored: &[&pbps_model::IndexColumn],
    ) -> Vec<pbps_dialect::UnnamedDefaultClass> {
        Vec::new()
    }
    fn identity_sequence_name(&self, _table: &TableName, _column: &str) -> Option<String> {
        None
    }
    fn companion_type_names(&self, _name: &pbps_model::ObjectName) -> Vec<pbps_model::ObjectName> {
        Vec::new()
    }
    fn declares_a_constraint(&self, _module: &Module) -> bool {
        false
    }
    fn clones_to_partitions(&self, _trigger: &Module) -> bool {
        false
    }
    fn implicit_relation_fallbacks(
        &self,
        _name: &TableName,
        _table: &Table,
        _suffix: u32,
    ) -> Vec<String> {
        Vec::new()
    }
    fn bare_name_rank(&self, _from: &str, _to: &str) -> Option<usize> {
        Some(0)
    }
    fn rebound_modules(
        &self,
        _declared: &pbps_model::Schema,
        _arriving: &[ModuleId],
        _already_changed: &std::collections::BTreeSet<ModuleId>,
    ) -> std::collections::BTreeSet<ModuleId> {
        std::collections::BTreeSet::new()
    }
    fn changes_numbering(&self) -> bool {
        false
    }
    fn module_edit(&self) -> pbps_model::ModuleEdit {
        pbps_model::ModuleEdit::Replace
    }
    fn replaces_proven_modules(&self, _kind: pbps_model::ModuleKind) -> bool {
        false
    }
    fn alters_modules_in_place(&self, _kind: pbps_model::ModuleKind) -> bool {
        false
    }
    fn rebuilds_tables(&self) -> bool {
        false
    }
    fn has_extensions(&self) -> bool {
        false
    }
    fn manages_row_security(&self) -> bool {
        false
    }
    fn puts_checks_back_unvalidated(&self) -> bool {
        false
    }
    fn has_cross_database_dependencies(&self) -> bool {
        false
    }
    fn names_relations_in_literals(&self) -> bool {
        false
    }
    fn resolved_by_name(&self, _node: &str, _path: &[String]) -> bool {
        true
    }
    fn compares_names_exactly(&self) -> bool {
        false
    }
    fn expression_reads(
        &self,
        _op: &pbps_model::operation::Operation,
        _owners: &dyn pbps_model::operation::Owners,
    ) -> Result<Vec<pbps_model::operation::Named>, pbps_model::operation::OwnerError> {
        Ok(Vec::new())
    }
    fn symbolic_effects(
        &self,
        _op: &pbps_model::operation::Operation,
        _owners: &dyn pbps_model::operation::Owners,
        _before: pbps_model::operation::Snapshot<'_>,
        _after: pbps_model::operation::Snapshot<'_>,
        _facts: &pbps_model::operation::symbolic::Facts,
        _lineage: &pbps_model::operation::Lineage,
    ) -> Result<pbps_model::operation::Effects, pbps_model::operation::OwnerError> {
        Ok(Default::default())
    }
    fn symbolic_facts(
        &self,
        _before: pbps_model::operation::Snapshot<'_>,
        _after: pbps_model::operation::Snapshot<'_>,
        _stored: &pbps_model::operation::MembershipCatalog,
    ) -> pbps_model::operation::symbolic::Facts {
        Default::default()
    }
    fn creates_public_executable_routines(&self) -> bool {
        false
    }
    fn validate_partition(
        &self,
        _name: &TableName,
        _partition: &Table,
        _parent: &Table,
    ) -> Vec<DialectError> {
        Vec::new()
    }
    fn intermediate_types(
        &self,
        _change: &Change,
        _strategy: Strategy,
    ) -> Result<Vec<pbps_model::TypeRef>, DialectError> {
        Ok(Vec::new())
    }
    fn preflight(&self, _names: &pbps_model::plan_names::PlanNames<'_>) -> pbps_dialect::Preflight {
        pbps_dialect::Preflight::default()
    }
    fn partition_meetings(&self) -> bool {
        false
    }
    fn batch_separator(&self) -> Option<&'static str> {
        None
    }
    fn session_pins(&self, _zone: &SessionZone) -> Option<String> {
        None
    }
    fn reads_back_at_default(&self, _column: &pbps_model::Column) -> bool {
        false
    }
    fn declaration_notes(&self, _schema: &pbps_model::Schema) -> Vec<String> {
        Vec::new()
    }
    fn deprecated_types(&self) -> &'static [(&'static str, &'static str)] {
        &[]
    }
}

/// The emitter, behind the differ's sealed plan: a plan reaches `emit` only as a
/// `PlanView`, never as a draft or a view a caller made up. The `Strategy` of a
/// change (`ONLINE`, which is SQL Server's) means nothing here and is ignored.
impl PlanDialect for Sqlite {
    type Plan = dyn pbps_diff::order::PlanView<Self>;

    fn emit(&self, plan: &Self::Plan, position: usize) -> Result<Vec<Statement>, DialectError> {
        let changes = &pbps_dialect::PlanPayload::changes(plan).changes;
        self.emitted_at(changes, position, pbps_model::PlanMode::Transactional)
    }

    fn emit_staged(
        &self,
        plan: &Self::Plan,
        position: usize,
    ) -> Result<Vec<Statement>, DialectError> {
        let changes = &pbps_dialect::PlanPayload::changes(plan).changes;
        self.emitted_at(changes, position, pbps_model::PlanMode::Staged)
    }

    fn prepare_emission<'a>(
        &'a self,
        plan: &'a Self::Plan,
        mode: pbps_model::PlanMode,
    ) -> pbps_dialect::lower::Emission<'a> {
        let changes = &pbps_dialect::PlanPayload::changes(plan).changes;
        Box::new(self.emissions(changes, mode))
    }
}

impl Sqlite {
    /// What the change at `position` of a plan emits in `mode`, refusals
    /// included. The lowering and the count a review shows both come from here,
    /// so a count is given only for statements that could be emitted. For one
    /// position; a loop over a plan keeps [`Self::emissions`].
    pub(crate) fn emitted_at(
        &self,
        changes: &[pbps_model::PlannedChange],
        position: usize,
        mode: pbps_model::PlanMode,
    ) -> Result<Vec<Statement>, DialectError> {
        let part = emit::table_rebuild::head_of(changes, position).is_some();
        self.emitted(changes, position, part, mode)
    }

    /// [`Self::emitted_at`] for every position of a plan. Which changes a
    /// rebuild performs is read from one pass: walked back for at each, a table
    /// with many parts is read once per part.
    fn emissions<'a>(
        &'a self,
        changes: &'a [pbps_model::PlannedChange],
        mode: pbps_model::PlanMode,
    ) -> impl Fn(usize) -> Result<Vec<Statement>, DialectError> + 'a {
        let heads = emit::table_rebuild::part_heads(changes);
        move |position| {
            let part = heads.get(position).copied().flatten().is_some();
            self.emitted(changes, position, part, mode)
        }
    }

    /// [`Self::emitted_at`], told whether a rebuild performs the change.
    fn emitted(
        &self,
        changes: &[pbps_model::PlannedChange],
        position: usize,
        part: bool,
        mode: pbps_model::PlanMode,
    ) -> Result<Vec<Statement>, DialectError> {
        let planned = &changes[position];
        let rebuild = matches!(
            planned.change,
            Change::Table(pbps_model::TableChange::RebuildTable { .. })
        );
        if rebuild && mode == pbps_model::PlanMode::Staged {
            return Err(crate::validate::invalid(
                "a table rebuild requires a transactional plan; --staged is unsupported".to_owned(),
            ));
        }
        // Its statements leave a switch of the connection off only inside the
        // one transaction that turns it off again on every way out.
        if mode == pbps_model::PlanMode::Staged
            && matches!(
                planned.change,
                Change::Table(pbps_model::TableChange::EditStoredTypes { .. })
            )
        {
            return Err(crate::validate::invalid(
                crate::schema_edit::STAGED_REFUSED.to_owned(),
            ));
        }
        // A rebuild and its parts are one set of statements, which the rebuild
        // writes (DEC-2950.24). So a part writes none, and its row requirement
        // is checked before the rebuild's first.
        if part {
            return Ok(Vec::new());
        }
        let guard = if rebuild {
            emit::table_rebuild::guard(changes, position)?
        } else {
            planned.drop_guard.clone()
        };
        pbps_dialect::drop_requirements::emit(guard.as_ref(), mode, types::DIALECT, || {
            emit::emit_at(self, changes, position)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::accepts;
    use pbps_dialect::{check_constraint_names, check_index_names, check_module_names};
    use pbps_model::{Column, IndexColumn, IndexKey, ModuleOptions, ObjectName, RoleName, Schema};

    fn ty(text: &str) -> ColumnType {
        text.parse().expect("a type")
    }

    /// Every answer the plan gives for a method this implementation answers.
    #[test]
    fn each_answered_method_gives_the_answer_the_engine_supports() {
        let d = Sqlite::default();
        assert_eq!(d.name(), "sqlite");
        assert_eq!(d.fold_ident("Ab\u{c9}"), "ab\u{c9}");
        assert_eq!(d.quote_ident("a\"b").expect("quote"), "\"a\"\"b\"");
        assert!(matches!(
            d.quote_ident(""),
            Err(DialectError::UnquotableIdent(_))
        ));
        assert_eq!(
            d.normalize_type(&ty("character varying(10)"))
                .expect("normalize"),
            ty("varchar(10)")
        );
        assert!(d.normalize_type(&ty("serial")).is_err());
        assert_eq!(
            d.type_change_risk(&ty("int"), &ty("text")),
            TypeChangeRisk::Narrowing
        );
        assert_eq!(
            d.type_change_risk(&ty("int"), &ty("bigint")),
            TypeChangeRisk::Safe
        );
        assert_eq!(
            d.type_change_risk(&ty("serial"), &ty("int")),
            TypeChangeRisk::Incompatible
        );
        assert_eq!(d.transaction_framing(&SessionZone::utc()), TRANSACTION);
        assert_eq!(d.read_transaction_framing(&SessionZone::utc()), crate::READ);
        assert_ne!(
            d.read_transaction_framing(&SessionZone::utc()),
            d.transaction_framing(&SessionZone::utc())
        );
        assert_eq!(d.probe_framing(), None);
        assert_eq!(d.batch_separator(), None);
        assert!(
            d.lexicon().quoted_identifiers == ident::LEXICON.quoted_identifiers
                && !d.lexicon().escape_strings
        );
        // The namespaces, each measured: a view shares the tables', a trigger does not,
        // an index shares them across tables, constraint names are unique nowhere.
        assert!(d.shares_namespace_with_tables(ModuleKind::View));
        for kind in [
            ModuleKind::Trigger,
            ModuleKind::Procedure,
            ModuleKind::Function,
        ] {
            assert!(!d.shares_namespace_with_tables(kind), "{kind}");
        }
        assert!(
            d.indexes_share_namespace_with_tables()
                && !d.constraints_share_namespace_with_tables()
                && !d.keys_claim_index_name()
        );
        assert!(
            accepts("CREATE TABLE t(c); CREATE VIEW u AS SELECT 1; CREATE TABLE u2(c)")
                && !accepts("CREATE TABLE t(c); CREATE VIEW t AS SELECT 1")
        );
        assert!(!d.filter_binds_expression());
    }

    /// What the emitter does not build yet is said to be unbuilt, by name, and a
    /// change that is built reports its statements.
    #[test]
    fn a_change_the_emitter_builds_reports_its_statements_and_one_it_does_not_says_so() {
        let d = Sqlite::default();
        let drop = Change::Table(pbps_model::TableChange::DropTable {
            uid: "t_aaaaaa".parse().expect("uid"),
            name: TableName::new("main", "t"),
            detach_from: None,
        });
        assert_eq!(
            d.statement_count(
                &drop,
                Strategy::default(),
                pbps_model::PlanMode::Transactional
            ),
            Ok(1)
        );
        assert_eq!(
            d.intermediate_tables(&drop, Strategy::default()),
            Ok(Vec::new())
        );
        let unbuilt = Change::Constraint(pbps_model::ConstraintChange::DropUnique {
            table: TableName::new("main", "t"),
            name: "u".into(),
        });
        for result in [
            d.intermediate_tables(&unbuilt, Strategy::default())
                .map(|_| ()),
            d.statement_count(
                &unbuilt,
                Strategy::default(),
                pbps_model::PlanMode::Transactional,
            )
            .map(|_| ()),
        ] {
            match result {
                Err(DialectError::Invalid {
                    dialect: "sqlite",
                    message,
                }) => assert!(message.contains("table rebuild"), "{message}"),
                other => panic!("expected the rebuild's refusal, got {other:?}"),
            }
        }
    }

    /// The methods this implementation leaves at the trait's default, which is
    /// SQLite's answer for each (nothing here to override), pinned so a later
    /// edit that changes one has to say so.
    #[test]
    fn the_methods_left_at_their_defaults_are_sqlite_s_answers() {
        let d = Sqlite::default();
        assert!(
            !d.holds_descriptions()
                && !d.records_conversions()
                && !d.manages_roles()
                && !d.changes_numbering()
        );
        assert_eq!(
            d.module_edit(),
            pbps_model::ModuleEdit::Replace,
            "a view edit is a drop and a create in one operation, and nothing is bound to it"
        );
        assert!(
            !d.compares_names_exactly(),
            "default; SQLite folds ASCII case (see `names::check_collisions`)"
        );
        assert!(!d.creates_public_executable_routines() && !d.relations_have_row_types());
        for kind in [
            ModuleKind::View,
            ModuleKind::Trigger,
            ModuleKind::Procedure,
            ModuleKind::Function,
        ] {
            assert!(!d.overloads(kind), "{kind}");
        }
        assert!(
            d.deprecated_types().is_empty() && d.declaration_notes(&Schema::default()).is_empty()
        );
        assert!(!d.type_change_needs_using(&ty("int"), &ty("text")));
        // Types, search objects and sequences keep the trait's refusal by name.
        let sequence = pbps_model::Sequence {
            ty: ty("int"),
            start: 1,
            increment: 1,
            options: Default::default(),
        };
        let refused =
            d.validate_sequence(&ObjectName::new("main", "s"), &sequence, &Schema::default());
        assert!(matches!(
            refused[0],
            DialectError::Unsupported {
                dialect: "sqlite",
                ..
            }
        ));
        let enumeration = pbps_model::ManagedType::Enum {
            values: vec!["a".into()],
        };
        let refused = d.validate_type(&"main.e".parse().expect("type ref"), &enumeration);
        assert!(matches!(
            refused[0],
            DialectError::Unsupported {
                dialect: "sqlite",
                ..
            }
        ));
        assert!(!accepts("CREATE TYPE e AS ENUM ('a')") && !accepts("CREATE SEQUENCE s"));
    }

    #[test]
    fn the_floor_is_a_value_that_gates_what_may_be_written() {
        assert_eq!(Sqlite::default().floor(), DEFAULT_VERSION_FLOOR);
        assert_eq!(
            Sqlite::default(),
            Sqlite::with_floor(Version::new(3, 35, 0))
        );
        let old = Sqlite::with_floor(Version::new(3, 24, 0));
        assert!(old.at_least(Version::new(3, 8, 0)) && old.at_least(Version::new(3, 24, 0)));
        assert!(
            !old.at_least(Version::new(3, 35, 0)),
            "DROP COLUMN needs 3.35"
        );
        assert!(
            Sqlite::default().at_least(Version::new(3, 35, 0))
                && !Sqlite::default().at_least(Version::new(3, 37, 0))
        );
    }

    /// The overridden `code_only` is the one that reads SQLite's comments.
    #[test]
    fn code_only_reads_a_nested_comment_the_way_the_engine_does() {
        let text = "SELECT 1 /* /* */ ; DROP TABLE t /* */";
        assert!(Sqlite::default().code_only(text).contains("DROP TABLE t"));
        assert!(
            !ident::LEXICON.code_only(text).contains("DROP TABLE t"),
            "the shared scanner would not see it"
        );
    }

    fn table_with(columns: &[&str]) -> pbps_model::Table {
        let mut table = pbps_model::Table::default();
        for c in columns {
            table.columns.insert((*c).into(), Column::new(ty("int")));
        }
        table
    }

    fn key(name: &str) -> IndexColumn {
        IndexColumn {
            key: IndexKey::Column(name.into()),
            descending: false,
            opclass: None,
            collation: None,
            opclass_parameters: Default::default(),
        }
    }

    fn with_index(mut table: pbps_model::Table, name: &str) -> pbps_model::Table {
        table.indexes.insert(
            name.into(),
            pbps_model::Index {
                columns: vec![key("c")],
                include: Vec::new(),
                unique: false,
                filter: None,
                method: pbps_model::IndexMethod::Btree,
                storage_parameters: Default::default(),
                filegroup: None,
            },
        );
        table
    }

    fn a_view(schema: &mut Schema, name: &str) {
        schema.modules.insert(
            ModuleId::Named(ObjectName::new("main", name)),
            Module {
                kind: ModuleKind::View,
                description: None,
                options: ModuleOptions::default(),
                definition: "SELECT 1".into(),
            },
        );
    }

    /// The shared name checks run with this dialect: silent on a valid schema,
    /// and each reports what the engine refuses (a view named like a table, an
    /// index named like another table's index), as the namespace answers say.
    #[test]
    fn the_shared_name_checks_follow_the_namespace_answers() {
        let d = Sqlite::default();
        let mut valid = Schema::default();
        valid.tables.insert(
            TableName::new("main", "a"),
            with_index(table_with(&["c"]), "ia"),
        );
        valid.tables.insert(
            TableName::new("main", "b"),
            with_index(table_with(&["c"]), "ib"),
        );
        a_view(&mut valid, "v");
        for found in [
            check_module_names(&valid, &d),
            check_index_names(&valid, &d),
            check_constraint_names(&valid, &d),
        ] {
            assert!(found.is_empty(), "{found:?}");
        }
        assert!(accepts(
            "CREATE TABLE a(c); CREATE TABLE b(c); CREATE INDEX ia ON a(c); CREATE INDEX ib ON b(c); CREATE VIEW v AS SELECT 1"
        ));

        let mut clash = valid.clone();
        a_view(&mut clash, "a");
        assert!(!check_module_names(&clash, &d).is_empty());
        assert!(!accepts("CREATE TABLE a(c); CREATE VIEW a AS SELECT 1"));

        let mut shared = Schema::default();
        shared.tables.insert(
            TableName::new("main", "a"),
            with_index(table_with(&["c"]), "i"),
        );
        shared.tables.insert(
            TableName::new("main", "b"),
            with_index(table_with(&["c"]), "i"),
        );
        assert!(!check_index_names(&shared, &d).is_empty());
        assert!(!accepts(
            "CREATE TABLE a(c); CREATE TABLE b(c); CREATE INDEX i ON a(c); CREATE INDEX i ON b(c)"
        ));

        // Case-only differences are not these checks' (they compare exactly): the free function is.
        let mut cased = Schema::default();
        cased
            .tables
            .insert(TableName::new("main", "Parent"), table_with(&["c"]));
        cased
            .tables
            .insert(TableName::new("main", "parent"), table_with(&["c"]));
        assert!(
            check_module_names(&cased, &d).is_empty() && check_index_names(&cased, &d).is_empty()
        );
        assert_eq!(crate::names::check_collisions(&cased).len(), 1);
    }

    /// The trait's two refusals the dialect crate must answer for itself: a
    /// role (the default would accept it) and every module kind but a view.
    #[test]
    fn a_view_read_back_matches_what_was_written_up_to_layout_only() {
        let d = Sqlite::default();
        let view = |definition: &str| Module {
            kind: ModuleKind::View,
            description: None,
            options: ModuleOptions::default(),
            definition: definition.into(),
        };
        // A block scalar's closing line ending is not kept by SQLite.
        assert!(d.module_matches_declaration(
            &view("SELECT id\n  FROM app\n"),
            &view("SELECT id\n  FROM app")
        ));
        // Nor is the statement's terminator, or a comment after it.
        assert!(d.module_matches_declaration(
            &view("SELECT id FROM app;\n"),
            &view("SELECT id FROM app")
        ));
        assert!(d.module_matches_declaration(
            &view("SELECT id FROM app ; -- done\n"),
            &view("SELECT id FROM app")
        ));
        assert_eq!(
            d.normalize_definition("SELECT id FROM app;"),
            d.normalize_definition("SELECT id FROM app")
        );
        // Negative: another body, or text inside a string, is not layout.
        assert!(!d.module_matches_declaration(
            &view("SELECT id FROM app\n"),
            &view("SELECT name FROM app")
        ));
        assert!(!d.module_matches_declaration(
            &view("SELECT 'a  b' FROM app"),
            &view("SELECT 'a b' FROM app")
        ));
    }

    /// A trigger's body holds `;`, and every statement of it is part of the
    /// trigger: compared up to the first, two triggers that differ after it
    /// would compare equal, and an edit would go unnoticed.
    #[test]
    fn a_trigger_is_compared_through_every_statement_of_its_body() {
        let d = Sqlite::default();
        let trigger = |definition: &str| Module {
            kind: ModuleKind::Trigger,
            description: None,
            options: ModuleOptions::default(),
            definition: definition.into(),
        };
        let declared = "AFTER INSERT ON t\nBEGIN\n  UPDATE t SET a = 1;\n  SELECT 2;\nEND\n";
        let read = "AFTER INSERT ON t BEGIN UPDATE t SET a = 1; SELECT 2; END";
        assert!(d.module_matches_declaration(&trigger(declared), &trigger(read)));
        assert_eq!(
            d.normalize_definition(declared),
            d.normalize_definition(read)
        );
        for other in [
            "AFTER INSERT ON t BEGIN UPDATE t SET a = 1; SELECT 3; END",
            "AFTER INSERT ON t BEGIN UPDATE t SET a = 1; END",
            "AFTER INSERT ON t BEGIN UPDATE t SET a = 2; SELECT 2; END",
            "AFTER DELETE ON t BEGIN UPDATE t SET a = 1; SELECT 2; END",
        ] {
            assert!(
                !d.module_matches_declaration(&trigger(read), &trigger(other)),
                "{other}"
            );
            assert_ne!(
                d.normalize_definition(read),
                d.normalize_definition(other),
                "{other}"
            );
        }
    }

    /// Trigger names are one namespace for the whole database, in any ASCII
    /// case, and not the tables'.
    #[test]
    fn two_triggers_of_one_name_are_refused_even_on_two_tables() {
        let d = Sqlite::default();
        let declare = |triggers: &[(&str, &str)]| {
            let mut schema = Schema::default();
            for table in ["a", "b"] {
                schema
                    .tables
                    .insert(TableName::new("main", table), table_with(&["c"]));
            }
            for (on, name) in triggers {
                schema.modules.insert(
                    ModuleId::Trigger {
                        on: ObjectName::new("main", *on),
                        name: (*name).into(),
                    },
                    Module {
                        kind: ModuleKind::Trigger,
                        description: None,
                        options: ModuleOptions::default(),
                        definition: format!("AFTER INSERT ON {on} BEGIN SELECT 1; END"),
                    },
                );
            }
            schema
        };
        for clash in [[("a", "g"), ("b", "g")], [("a", "g"), ("b", "G")]] {
            let found = check_module_names(&declare(&clash), &d);
            assert_eq!(found.len(), 1, "{found:?}");
            assert!(
                found[0].contains("main.a.") && found[0].contains("main.b."),
                "{found:?}"
            );
            assert!(!accepts(&format!(
                "CREATE TABLE a(c); CREATE TABLE b(c); \
                 CREATE TRIGGER {} AFTER INSERT ON a BEGIN SELECT 1; END; \
                 CREATE TRIGGER {} AFTER INSERT ON b BEGIN SELECT 1; END",
                clash[0].1, clash[1].1
            )));
        }
        // Negative: other names, one named like a table, and two on one table
        // are free.
        let free = declare(&[("a", "g"), ("b", "h"), ("a", "b")]);
        assert!(check_module_names(&free, &d).is_empty());
        assert!(accepts(
            "CREATE TABLE a(c); CREATE TABLE b(c); \
             CREATE TRIGGER g AFTER INSERT ON a BEGIN SELECT 1; END; \
             CREATE TRIGGER h AFTER INSERT ON b BEGIN SELECT 1; END; \
             CREATE TRIGGER b AFTER INSERT ON a BEGIN SELECT 1; END"
        ));
    }

    #[test]
    fn the_defaults_that_would_accept_are_overridden() {
        let d = Sqlite::default();
        let refused = d.validate_role(
            &RoleName::new("r"),
            &pbps_model::Role::default(),
            &Schema::default(),
        );
        assert!(matches!(
            refused[0],
            DialectError::Unsupported {
                dialect: "sqlite",
                ..
            }
        ));
        let procedure = Module {
            kind: ModuleKind::Procedure,
            description: None,
            options: ModuleOptions::default(),
            definition: "x".into(),
        };
        let id = ModuleId::Named(ObjectName::new("main", "p"));
        assert!(!d.validate_module(&id, &procedure).is_empty());
        let table_errors = d.validate_table(&TableName::new("main", "t"), &table_with(&["c"]));
        assert!(table_errors.is_empty(), "{table_errors:?}");
        assert!(
            !d.validate_table(&TableName::new("s", "t"), &table_with(&["c"]))
                .is_empty()
        );
    }

    /// The schema-aware hook is the one the command line calls, so the parent
    /// key rule has to be reachable through it and not only as a function.
    #[test]
    fn the_schema_aware_validation_holds_a_foreign_key_to_its_parent_s_keys() {
        let column = || Column::new("int".parse().expect("type"));
        let mut parent = Table::default();
        parent.columns.insert("id".into(), column());
        parent.columns.insert("a".into(), column());
        parent.primary_key = Some(pbps_model::PrimaryKey {
            name: None,
            columns: vec!["id".into()],
            storage_parameters: Default::default(),
            filegroup: None,
        });
        let child = |references: &str| {
            let mut child = Table::default();
            child.columns.insert("x".into(), column());
            child.foreign_keys.insert(
                "f".into(),
                pbps_model::ForeignKey {
                    columns: vec!["x".into()],
                    references_table: TableName::new("main", "p"),
                    references_columns: vec![references.into()],
                    on_delete: pbps_model::ReferentialAction::NoAction,
                    on_update: pbps_model::ReferentialAction::NoAction,
                },
            );
            child
        };
        let mut schema = Schema::default();
        schema.tables.insert(TableName::new("main", "p"), parent);
        let name = TableName::new("main", "c");
        let d = Sqlite::default();
        let found = d.validate_table_in_schema(&name, &child("a"), Default::default(), &schema);
        assert_eq!(found.len(), 1, "{found:?}");
        // Negative: the key itself is taken, and the hook without a schema
        // cannot know either way.
        assert!(
            d.validate_table_in_schema(&name, &child("id"), Default::default(), &schema)
                .is_empty()
        );
        assert!(d.validate_table(&name, &child("a")).is_empty());
    }

    /// The name scans the shared checks use are read with SQLite's own lexis, so
    /// a name after a block comment the shared scanner would nest is still found.
    #[test]
    fn the_name_scans_follow_sqlite_s_lexis() {
        let d = Sqlite::default();
        assert!(d.may_name("a /* /* */ b", "b"));
        assert!(d.may_name("A", "a") && d.may_name("\"a\"", "a") && d.may_name("[a]", "a"));
        assert!(!d.may_name("a /* b */", "b") && !d.may_name("'b'", "b") && !d.may_name("bb", "b"));
        // The column scan also reads a single-quoted name after a qualifier's dot, as the
        // engine does, and a string stays a string (DEC-3272.1).
        let b = pbps_model::ColumnName::from("b");
        assert!(
            d.generation_may_read_column("t.'b' > 0", &b) && d.generation_may_read_column("b", &b)
        );
        assert!(!d.generation_may_read_column("a <> 'b'", &b));
        assert!(!d.generation_may_read_column("a <> 't.b'", &b));
        assert!(!d.may_name("t.'b' > 0", "b"));
        assert!(d.may_name_qualified("main.t", "main", "t"));
        assert!(d.may_name_qualified("T", "main", "t"));
        assert!(!d.may_name_qualified("T", "other", "t"));
        assert!(d.may_name_qualified_exact("t", "main", "t"));
        assert!(!d.may_name_qualified_exact("T", "main", "t"));
        assert!(d.qualified_calls("main.f(x)").is_empty());
    }

    /// A column a check, a predicate or a key spells but the engine does not
    /// read (a call, a type, a collation) is no hold of it, where the text
    /// prepares; where it will not, the scan decides as before (DEC-3536.2).
    /// Negative: the columns the text does read, a text the engine cannot
    /// answer that names the column, and a name asked as a call.
    #[test]
    fn a_name_the_engine_does_not_read_as_a_column_is_no_hold() {
        let d = Sqlite::default();
        let col = |n: &str| pbps_model::ColumnName::from(n);
        for (text, column) in [
            ("length(b) > 0", "length"),
            ("CAST(b AS c) > 0", "c"),
            ("(b COLLATE nocase) > 0", "nocase"),
            ("b <> 'c'", "c"),
        ] {
            assert!(!d.generation_may_read_column(text, &col(column)), "{text}");
            assert!(!d.may_name(text, column), "{text}");
        }
        for (text, column) in [
            ("length(b) > 0", "b"),
            ("length > 0", "length"),
            ("CAST(b AS c) > 0", "b"),
            ("\"c\" > 0", "c"),
            // What a compile folds away is still held: a drop does not fold.
            ("a > 0 OR (0 AND c > 0)", "c"),
            ("1 OR c", "c"),
            ("coalesce(1, c)", "c"),
            ("CASE WHEN 0 THEN c END", "c"),
            // A name that binds to the column while it stands and to the
            // literal once it is gone: held, though a drop is accepted.
            ("true > 0", "true"),
            ("False OR b", "false"),
            // A qualified name is no question of the engine's: the scan decides.
            ("probe.'oid' > 0", "oid"),
            ("p.b > 0", "b"),
            ("main.t.b > 0", "b"),
            // The engine will not prepare these, so the scan decides.
            ("nosuchfn(b) > 0", "b"),
            ("t.b > 0", "b"),
            ("t.'b' > 0", "b"),
            ("b > 'unclosed", "b"),
            ("b IN (SELECT a FROM t)", "a"),
        ] {
            assert!(d.generation_may_read_column(text, &col(column)), "{text}");
        }
        assert!(d.may_name("nosuchfn(b) > 0", "b") && d.may_name("length(b) > 0", "b"));
        // A call, a type and a collation are still names of the text.
        assert!(d.generation_may_call("length(b) > 0", "length"));
        assert!(d.generation_may_call("CAST(b AS c) > 0", "c"));
        assert!(!d.generation_may_call("b > 0", "length"));
    }

    /// The shared scanner ends a `--` comment at `\r` and nests block comments;
    /// SQLite does neither, so the dialect compares definitions with its own
    /// rules: two bodies the engine runs differently never compare equal.
    #[test]
    fn a_definition_is_compared_by_sqlites_rules_not_the_shared_ones() {
        let d = Sqlite::default();
        let (cr, lf) = ("SELECT 1 --c\r + 1", "SELECT 1 --c\n + 1");
        let rows = |sql: &str| {
            let mut fresh = crate::tests::Fresh::memory();
            format!("{:?}", fresh.connection().query(sql, &[]).expect("runs"))
        };
        assert_ne!(rows(cr), rows(lf));
        assert_ne!(d.normalize_definition(cr), d.normalize_definition(lf));
        let (nested, flat) = (
            "SELECT 1 /* a /* b */   +   '  x  '",
            "SELECT 1 /* a /* b */ + ' x '",
        );
        assert_ne!(d.normalize_definition(nested), d.normalize_definition(flat));
        // Negative: layout alone is still forgotten.
        assert_eq!(
            d.normalize_definition("  SELECT a,\r\n       b\n  FROM t\n"),
            d.normalize_definition("SELECT a, b FROM t")
        );
    }
}
