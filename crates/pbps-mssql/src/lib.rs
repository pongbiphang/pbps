//! The Microsoft SQL Server dialect.
//!
//! Everything the rest of `pbps` must not know about T-SQL lives here: which
//! types exist and what they are really called, whether one type can become
//! another without losing anything, what SQL Server will refuse, and how a
//! [`Change`] is written as executable statements.
//!
//! The module split follows the three questions the [`Dialect`] trait asks:
//!
//! - [`types`] — what a type *is* ([`Dialect::normalize_type`]) and what changing
//!   one *costs* ([`Dialect::type_change_risk`]).
//! - [`validate`] — what the engine will refuse ([`Dialect::validate_table`]).
//! - [`emit`] — the SQL ([`Dialect::emit`]). The only place in the codebase that
//!   writes the SQL of a *change*.
//! - [`preflight`] — the questions a change implies about the data
//!   ([`Dialect::preflight`]), asked before the first statement runs.
//!
//! [`Dialect`] itself opens no connection; everything above is pure and
//! testable without a server. The two capabilities that genuinely need one —
//! [`catalog`] introspection and [`impact`] dependency analysis — are free
//! async functions taking a `pbps_db::Conn`, so the trait stays synchronous and
//! nothing that only compares schemas has to drag a runtime along.

#[cfg(test)]
use pbps_dialect::PlanDialect;
use std::borrow::Cow;

use pbps_dialect::{Dialect, DialectError, Lexicon, Statement, TransactionFraming, TypeChangeRisk};
use pbps_model::ModuleChange;
use pbps_model::TableChange;
use pbps_model::{
    Change, ColumnType, Module, ModuleId, RiskClass, Role, Schema, Strategy, Table, TableName,
};

mod binding;
pub mod catalog;
mod census;
pub mod dependencies;
pub mod doctor;
pub mod drop_requirements;
pub mod edition;
pub mod emit;
pub mod engine;
pub mod estimate;
mod generated;
pub mod ident;
pub mod impact;
pub mod introspect;
pub mod predicate;
pub mod preflight;
pub mod resolver;
pub mod rows;
pub mod state;
pub mod temporal;
pub mod test_scratch;
pub mod types;
pub mod validate;

/// The SQL Server dialect. Stateless: it holds knowledge, not a connection.
/// A raw change and the implementation emitter cannot bypass the real
/// SQL Server associated-input boundary.
///
/// ```compile_fail
/// fn raw_lower(op: &pbps_model::operation::Operation) {
///     pbps_dialect::lower::lower(op, 0, &pbps_mssql::Mssql);
/// }
/// ```
/// ```compile_fail
/// fn raw_render(sql: &[pbps_dialect::Statement]) {
///     pbps_dialect::render_script(sql, &pbps_mssql::Mssql, &pbps_model::SessionZone::utc());
/// }
/// ```
///
/// ```compile_fail
/// use pbps_dialect::PlanDialect;
/// fn raw(changes: &pbps_model::ChangeSet) { pbps_mssql::Mssql.emit(changes, 0).unwrap(); }
/// ```
/// ```compile_fail
/// fn private(change: &pbps_model::Change) {
///     pbps_mssql::emit::emit(change, pbps_model::Strategy::default()).unwrap();
/// }
/// ```
#[derive(Debug, Clone, Copy, Default)]
pub struct Mssql;

/// The managed modules a schema-bound caller binds. A caller the capture read
/// has exactly the callees it reported (DEC-2143.8): the engine bound them at
/// creation, so no name needs guessing. Any other caller keeps the lexical
/// match below.
///
/// Match managed names within one snapshot. Without a connected comparison,
/// case-only neighbours disable folding; calls never mean alias columns.
fn schema_bound_callees(
    dialect: &Mssql,
    caller: &ModuleId,
    module: &Module,
    schema: &Schema,
    catalog: Option<&pbps_dialect::slots::CatalogFacts>,
    captured: &std::collections::BTreeMap<ModuleId, std::collections::BTreeSet<ModuleId>>,
) -> std::collections::BTreeSet<ModuleId> {
    if let Some(callees) = captured.get(caller) {
        return callees.clone();
    }
    let calls = dialect.qualified_calls(&module.definition);
    let managed: Vec<_> = schema
        .modules
        .keys()
        .filter_map(ModuleId::referenced_name)
        .collect();
    schema
        .modules
        .iter()
        .filter_map(|(callee, definition)| {
            if callee == caller {
                return None;
            }
            let name = callee.referenced_name()?;
            let folded = |other: &TableName| {
                other.schema.to_lowercase() == name.schema.to_lowercase()
                    && other.name.to_lowercase() == name.name.to_lowercase()
            };
            let unambiguous = !managed.iter().any(|other| other != &name && folded(other));
            let bound = if definition.kind == pbps_model::ModuleKind::Function {
                calls.iter().any(|(schema, leaf)| {
                    use pbps_dialect::slots::{Namespace, Same, SlotKey, same};
                    let key = |schema: &str, leaf: &str| SlotKey {
                        namespace: Namespace::Relations(schema.into()),
                        name: leaf.into(),
                    };
                    match same(
                        dialect,
                        catalog,
                        &key(schema, leaf),
                        &key(&name.schema, &name.name),
                    ) {
                        Same::Yes => true,
                        Same::No => false,
                        // Only an unqueried pair (including offline analysis)
                        // falls back. A successful negative overrides folding.
                        Same::Unknown => {
                            (schema == &name.schema && leaf == &name.name)
                                || (unambiguous
                                    && schema.to_lowercase() == name.schema.to_lowercase()
                                    && leaf.to_lowercase() == name.name.to_lowercase())
                        }
                    }
                })
            } else {
                dialect.may_name_qualified_exact(&module.definition, &name.schema, &name.name)
                    || (unambiguous
                        && dialect.may_name_qualified(&module.definition, &name.schema, &name.name))
            };
            bound.then(|| callee.clone())
        })
        .collect()
}

/// Spellings the connected comparison must cover, even on module-only plans.
/// Only comparison candidates: authored calls must not become occupancy reads
/// or acquire metadata-visibility requirements (DEC-2221.1).
pub fn schema_bound_call_names(
    changes: &pbps_model::ChangeSet,
    before: &Schema,
    after: &Schema,
) -> std::collections::BTreeSet<TableName> {
    let mut names = std::collections::BTreeSet::new();
    let mut calls = |module: &Module| {
        if binding::is_schema_bound(module) {
            names.extend(
                Mssql
                    .qualified_calls(&module.definition)
                    .into_iter()
                    .map(|(schema, name)| TableName::new(schema, name)),
            );
        }
    };
    for planned in &changes.changes {
        if let Change::Module(ModuleChange::CreateModule { module, .. })
        | Change::Module(ModuleChange::AlterModule { module, .. }) = &planned.change
        {
            calls(module);
        }
        if let Change::Module(ModuleChange::AlterModule { id, .. })
        | Change::Module(ModuleChange::DropModule { id, .. }) = &planned.change
            && let Some(old) = before.modules.get(id)
        {
            calls(old);
        }
    }
    if !names.is_empty() {
        names.extend([before, after].into_iter().flat_map(|schema| {
            schema
                .modules
                .iter()
                .filter(|(_, module)| module.kind == pbps_model::ModuleKind::Function)
                .filter_map(|(id, _)| id.referenced_name())
        }));
    }
    names
}

impl pbps_dialect::PlanDialect for Mssql {
    type Plan = dyn pbps_diff::order::PlanView<Self>;

    fn emit(&self, plan: &Self::Plan, position: usize) -> Result<Vec<Statement>, DialectError> {
        let planned = &pbps_dialect::PlanPayload::changes(plan).changes[position];
        pbps_dialect::drop_requirements::emit(
            planned.drop_guard.as_ref(),
            pbps_model::PlanMode::Transactional,
            "mssql",
            || emit::emit(&planned.change, planned.strategy),
        )
    }

    fn emit_staged(
        &self,
        plan: &Self::Plan,
        position: usize,
    ) -> Result<Vec<Statement>, DialectError> {
        let planned = &pbps_dialect::PlanPayload::changes(plan).changes[position];
        pbps_dialect::drop_requirements::emit(
            planned.drop_guard.as_ref(),
            pbps_model::PlanMode::Staged,
            "mssql",
            || emit::emit(&planned.change, planned.strategy),
        )
    }
}

impl Dialect for Mssql {
    // The emitter writes `ON <table>` from the declaration's `on:`, between
    // the head and the body the user wrote.
    fn trigger_table_is_in_text(&self) -> bool {
        false
    }

    /// Every module change is `CREATE OR ALTER` (ADR-0002), so nothing is
    /// dropped to change one (DEC-2563.14).
    fn alters_modules_in_place(&self, _kind: pbps_model::ModuleKind) -> bool {
        true
    }

    /// A name a text spells is a guess at what it needs, so it gives way where
    /// it closes a cycle (DEC-2143.9): an alias column spelled like a view
    /// states no call of it, and a lexer cannot tell. The engine corrects a
    /// wrong guess by creation trials (DEC-2389.4 is the same rule for
    /// PostgreSQL).
    fn scratch_text_edges_are_guesses(&self) -> bool {
        true
    }

    fn filter_binds_expression(&self) -> bool {
        false
    }

    fn validate_plan_analysis(
        &self,
        plan: &pbps_model::SavedPlan,
    ) -> Result<(), pbps_dialect::PlanAnalysisError> {
        plan.validate_analysis()?;
        if let pbps_model::resolver::PlanAnalysis::Resolved(evidence) = &plan.analysis {
            evidence
                .qualification()
                .runtime
                .validate_dependencies("mssql", plan.dependencies.keys())?;
            resolver::validate_evidence(evidence)?;
        }
        Ok(())
    }

    fn statement_count(
        &self,
        change: &Change,
        strategy: Strategy,
        mode: pbps_model::PlanMode,
    ) -> Result<usize, DialectError> {
        let _ = mode;
        emit::emit(change, strategy).map(|statements| statements.len())
    }

    fn name(&self) -> &'static str {
        types::DIALECT
    }

    /// **Yes**, measured on 17.0.4075.5: Msg 4923, "the only data column in
    /// table". A computed column is not a data column (#2963, DEC-2963.1).
    fn refuses_dropping_last_column(&self) -> bool {
        true
    }

    /// **Yes.** A three-part name reaches a table, view or routine in another
    /// database on the same server, and the declared columns are checked
    /// against this engine's types.
    fn has_cross_database_dependencies(&self) -> bool {
        true
    }

    fn creation_inline(&self, name: &TableName, table: &Table) -> pbps_dialect::creation::Inline {
        generated::inline(name, table)
    }

    fn creation_parts(
        &self,
        change: &Change,
        ids: &pbps_model::IdsFile,
        functions: &[pbps_model::ModuleId],
        _needs_complete_shape: bool,
        request: pbps_dialect::creation::Request<'_>,
        _required_columns: &std::collections::BTreeSet<pbps_model::ColumnName>,
    ) -> Result<Option<Vec<Change>>, DialectError> {
        let mut demand = pbps_dialect::creation::Demand::for_request(change, request, self);
        if matches!(
            change,
            Change::Table(TableChange::CreateTable {
                beside_default: Some(_),
                ..
            })
        ) {
            return Ok(None);
        }
        let parts = generated::demanded(self, change, ids, functions, &mut demand)?
            .unwrap_or_else(|| vec![change.clone()]);
        Ok(Some(pbps_dialect::creation::expose(
            parts, ids, &demand, self,
        )?))
    }

    fn generated_table_parts(
        &self,
        change: &Change,
        ids: &pbps_model::IdsFile,
        functions: &[pbps_model::ModuleId],
        _needs_complete_shape: bool,
    ) -> Result<Option<Vec<Change>>, DialectError> {
        generated::parts(self, change, ids, functions)
    }

    fn generation_calls(&self, text: &str, function: &pbps_model::ModuleId) -> bool {
        generated::calls(self, text, function)
    }

    fn generation_column_names(
        &self,
        text: &str,
        _table: &pbps_model::TableName,
    ) -> Option<std::collections::BTreeSet<String>> {
        generated::column_names(self, text)
    }

    fn generation_column_key(&self, name: &str) -> String {
        generated::name_key(name)
    }

    /// What SQL Server's catalog refuses beyond the portable effects
    /// (DEC-1954.3):
    ///
    /// - a schema-bound caller needs each module it may reference as the
    ///   plan leaves it, before binding prevents the callee's edit (3729);
    /// - a computed column that may call a function stands in the way of
    ///   altering or dropping it (3729, measured on 17.0, even without
    ///   SCHEMABINDING);
    /// - a computed column that may read a column stands in the way of
    ///   dropping, renaming or retyping it, or tightening it (15336, 4922);
    /// - a check or filtered index that may name a column stands in the way
    ///   of dropping or renaming it (DECISIONS 474), and a check that may
    ///   name a computed column stands in the way of dropping that;
    /// - what a retype, a collation change or a nullability change has to
    ///   have out of its way, by the policy the differ rebuilds dependents by
    ///   (`retype_blockers`, #1998);
    /// - the last data column's drop waits for the add that replaces it
    ///   (`last_column`, #2963).
    ///
    /// "May" by the lexer, which over-approximates: a false yes costs an edge,
    /// a false no costs an apply the engine refuses (DEC-1174.1).
    fn engine_effects(
        &self,
        op: &pbps_model::operation::Operation,
        owners: &dyn pbps_model::operation::Owners,
        before: pbps_model::operation::Snapshot<'_>,
        after: pbps_model::operation::Snapshot<'_>,
        catalog: Option<&pbps_dialect::slots::CatalogFacts>,
        captured: &pbps_model::operation::Captured,
    ) -> Result<pbps_model::operation::Effects, pbps_model::operation::OwnerError> {
        use pbps_model::Change;
        use pbps_model::ColumnChange;
        use pbps_model::ModuleChange;
        use pbps_model::operation::{
            Incarnation, ObjectKey, PartKey, Requirement, base_table, base_table_named, final_table,
        };
        let mut fx =
            pbps_dialect::engine_effects::text_dependents(self, op, owners, before, after, true)?
                .merged(pbps_dialect::engine_effects::retype_blockers(
                    self, op, owners, before, after,
                )?)
                .merged(pbps_dialect::last_column::requirements(
                    self, op, owners, before, after,
                )?);
        // A module bound to what this step changes must be gone while it
        // runs: the plan drops it before and creates it again after
        // (DEC-2329.1). The differ asks the same question, so the order it
        // writes is the order checked here.
        for bound in binding::torn_down_by(self, before.schema, op.change()) {
            fx.requires
                .push(Requirement::Absent(ObjectKey::Module(bound)));
        }
        if let Change::Module(ModuleChange::CreateModule { id, module }) | Change::Module(ModuleChange::AlterModule { id, module, .. }) = op.change()
            // A function keeps its header options in its text and a view in
            // its flag (DEC-2329.1). Read this step's payload, not its
            // endpoint.
            && binding::is_schema_bound(module)
        {
            for callee in
                schema_bound_callees(self, id, module, after.schema, catalog, &captured.after)
            {
                fx.requires.push(Requirement::Is(
                    ObjectKey::Module(callee),
                    Incarnation::Final,
                ));
            }
        }
        // The old binding survives until this payload releases it. A split
        // caller releases at DROP, never at its later CREATE (DEC-2228.1).
        let releasing =
            if let Change::Module(ModuleChange::AlterModule { id, module, .. }) = op.change() {
                Some((id, Some(module.as_ref())))
            } else if let Change::Module(ModuleChange::DropModule { id, .. }) = op.change() {
                Some((id, None))
            } else {
                None
            };
        if let Some((id, replacement)) = releasing
            && let Some(old) = before.schema.modules.get(id)
            && binding::is_schema_bound(old)
        {
            let kept = replacement
                .filter(|module| binding::is_schema_bound(module))
                .map(|module| {
                    schema_bound_callees(self, id, module, after.schema, catalog, &captured.after)
                })
                .unwrap_or_default();
            for callee in
                schema_bound_callees(self, id, old, before.schema, catalog, &captured.before)
            {
                if !kept.contains(&callee) {
                    fx.requires
                        .push(Requirement::BeforeRewrite(ObjectKey::Module(callee)));
                }
            }
        }

        // A computed column the plan replaces under its own name with an
        // expression that no longer reads what the step changes does not
        // stand in its way: its baseline incarnation goes, and a requirement
        // cannot tell it from the new one. A replacement that still reads it
        // keeps the requirement, so the step runs between the two.
        let replaced_off = |base: &pbps_model::operation::BaseTable<'_>,
                            column: &str,
                            reads: &dyn Fn(&str) -> bool| {
            final_table(after, base)
                .and_then(|t| t.computed.get(column))
                .is_some_and(|c| !reads(&c.expression))
        };
        #[allow(clippy::wildcard_enum_match_arm)]
        match op.change() {
            Change::Module(ModuleChange::AlterModule { .. })
            | Change::Module(ModuleChange::DropModule { .. }) => {
                // A SQL Server function is addressed by its name
                // (`ModuleId::Named`); its kind is in the payload.
                let (id, kind) = match op.change() {
                    Change::Module(ModuleChange::AlterModule { id, module, .. }) => {
                        (id, module.kind)
                    }
                    Change::Module(ModuleChange::DropModule { id, kind }) => (id, *kind),
                    _ => unreachable!("matched above"),
                };
                let function = match id {
                    pbps_model::ModuleId::Named(name)
                        if kind == pbps_model::ModuleKind::Function =>
                    {
                        Some((name.schema.as_str(), name.name.as_str()))
                    }
                    pbps_model::ModuleId::Routine(routine) => {
                        Some((routine.name.schema.as_str(), routine.name.name.as_str()))
                    }
                    pbps_model::ModuleId::Named(_) | pbps_model::ModuleId::Trigger { .. } => None,
                };
                if let Some((schema, function)) = function {
                    for (name, table) in &before.schema.tables {
                        let Some(base) = base_table_named(owners, before, name)? else {
                            continue;
                        };
                        for (column, computed) in &table.computed {
                            let reads =
                                |text: &str| self.may_name_qualified(text, schema, function);
                            if reads(&computed.expression)
                                && !replaced_off(&base, column.raw(), &reads)
                            {
                                fx.requires.push(Requirement::Absent(
                                    base.part(PartKey::Computed(column.clone())),
                                ));
                            }
                        }
                    }
                }
            }
            Change::Column(ColumnChange::DropColumn { column, .. })
            | Change::Column(ColumnChange::AlterColumnType { column, .. })
            | Change::Column(ColumnChange::AlterColumnNullability { column, .. }) => {
                if let Some(table) = base_table(op, owners, before, &column.table)? {
                    for (name, computed) in &table.table.computed {
                        let reads = |text: &str| self.may_name(text, column.name.raw());
                        if reads(&computed.expression) && !replaced_off(&table, name.raw(), &reads)
                        {
                            fx.requires.push(Requirement::Absent(
                                table.part(PartKey::Computed(name.clone())),
                            ));
                        }
                    }
                }
            }
            // A check whose text may name a computed column stands in the
            // way of dropping it, as it does an ordinary column's drop
            // (ORDERING.md, #1998).
            Change::Column(ColumnChange::DropComputedColumn { table, name, .. }) => {
                if let Some(base) = base_table(op, owners, before, table)? {
                    let replaced = final_table(after, &base);
                    for (check_name, check) in &base.table.checks {
                        let off = replaced
                            .and_then(|t| t.checks.get(check_name))
                            .is_some_and(|c| !self.may_name(&c.expression, name.raw()));
                        if !off && self.may_name(&check.expression, name.raw()) {
                            fx.requires.push(Requirement::Absent(
                                base.part(PartKey::Check(check_name.clone())),
                            ));
                        }
                    }
                }
            }
            Change::Column(ColumnChange::RenameColumn { table, from, .. }) => {
                if let Some(base) = base_table(op, owners, before, table)? {
                    for (name, computed) in &base.table.computed {
                        let reads = |text: &str| self.may_name(text, from.raw());
                        if reads(&computed.expression) && !replaced_off(&base, name.raw(), &reads) {
                            fx.requires.push(Requirement::Absent(
                                base.part(PartKey::Computed(name.clone())),
                            ));
                        }
                    }
                }
            }
            _ => {}
        }
        Ok(fx)
    }

    /// Both spellings of each column default's generated name: which one a
    /// database holds is the catalog's to say, and the plan is ordered offline.
    fn generated_constraint_names(
        &self,
        name: &TableName,
        table: &Table,
    ) -> Vec<pbps_model::ObjectLocalName> {
        table
            .columns
            .iter()
            .filter(|(_, column)| match column.value_source {
                pbps_model::ValueSource::Default(_) => true,
                pbps_model::ValueSource::None
                | pbps_model::ValueSource::Identity(_)
                | pbps_model::ValueSource::Sequence(_)
                | pbps_model::ValueSource::Generated(_) => false,
            })
            .flat_map(|(column, _)| emit::generated_default_names(name, column.raw()))
            .collect()
    }

    /// `[…]` and `"…"` both quote an identifier here, and neither of
    /// PostgreSQL's two extensions to the string literal exists: there is no
    /// `E'…'`, and `$` is an ordinary identifier character (`total$`) and the
    /// opener of a money literal (`$1.00`), never a dollar-quote tag.
    fn lexicon(&self) -> Lexicon {
        Lexicon {
            whitespace_is_ascii: false,
            quoted_identifiers: &[('[', ']'), ('"', '"')],
            escape_strings: false,
            dollar_quoted_strings: false,
            string_prefixes: &["n"],
            identifier_continues: pbps_model::module::is_regular_identifier_continue,
            reserved: ident::is_reserved,
            unicode_identifiers: false,
        }
    }

    /// The module's own schema, then `dbo`. **Measured** on SQL Server 2022:
    /// with `b.z` and `dbo.z` both present, `CREATE VIEW a.x AS SELECT *
    /// FROM z` reads `dbo.z`; with `a.p` and `dbo.p` both present it reads
    /// `a.p`; with only `b.z` it is refused (`Invalid object name 'z'`). So
    /// the own schema outranks `dbo`, and nothing else is on the path. The
    /// second step is the caller's default schema, which is `dbo` for every
    /// login that has not been given another; a deployer with another default
    /// schema says the edge with `depends_on:` (DECISIONS 317).
    fn bare_name_rank(&self, from: &str, to: &str) -> Option<usize> {
        if from.eq_ignore_ascii_case(to) {
            Some(0)
        } else if to.eq_ignore_ascii_case("dbo") {
            Some(1)
        } else {
            None
        }
    }

    fn deprecated_types(&self) -> &'static [(&'static str, &'static str)] {
        const LOB: &str = "has been deprecated since SQL Server 2005; \
                           use varchar(max), nvarchar(max) or varbinary(max)";
        &[("text", LOB), ("ntext", LOB), ("image", LOB)]
    }

    fn normalize_type(&self, ty: &ColumnType) -> Result<ColumnType, DialectError> {
        types::normalize(ty)
    }

    /// SQL Server's `WITH SCHEMABINDING` (DEC-2329.1): see [`binding`].
    fn schema_bound_teardown(
        &self,
        base: &Schema,
        declared: &Schema,
        changes: &[Change],
    ) -> std::collections::BTreeSet<ModuleId> {
        let mut torn = binding::torn_down(self, base, changes);
        binding::with_attached_triggers(base, &mut torn);
        torn.into_iter()
            .filter(|id| base.modules.contains_key(id) && declared.modules.contains_key(id))
            .collect()
    }

    fn retype_dependents(
        &self,
        from: &ColumnType,
        to: &ColumnType,
    ) -> pbps_dialect::RetypeDependents {
        types::retype_dependents(from, to)
    }

    /// Every dependent a type change can have (#1175). Measured on 17.0, an
    /// `ALTER COLUMN ... COLLATE` is refused (5074 with 4922 behind it) by an
    /// index over the column, as a key or an INCLUDE column or in a filter's
    /// predicate, by a PRIMARY KEY or UNIQUE constraint on it, by a foreign
    /// key on either side, and by a CHECK naming it; a DEFAULT does not
    /// block it.
    fn recollate_dependents(&self) -> pbps_dialect::RetypeDependents {
        pbps_dialect::RetypeDependents {
            keys_and_indexes: true,
            checks: true,
            filtered_indexes: true,
            foreign_keys: true,
        }
    }

    /// Measured on 17.0 (#1363), tightening a column to NOT NULL is refused
    /// (5074 with 4922 behind it) by an index over it, as a key or an
    /// INCLUDE column or in a filter's predicate, and by a UNIQUE constraint
    /// on it. Relaxing it to NULL is refused by a filtered index whose
    /// predicate names it, and by nothing else. A CHECK naming it, either
    /// side of a foreign key and a DEFAULT block neither, and a primary key
    /// column is NOT NULL throughout. It holds inside a type change too: a
    /// `varchar` widening, which keeps its indexes alone, is refused once it
    /// also tightens.
    fn nullability_dependents(&self, to_nullable: bool) -> pbps_dialect::RetypeDependents {
        pbps_dialect::RetypeDependents {
            keys_and_indexes: !to_nullable,
            checks: false,
            filtered_indexes: true,
            foreign_keys: false,
        }
    }

    /// A non-Unicode column stores bytes in its collation's code page, so a
    /// collation change can change them without an error: measured on 17.0,
    /// `varchar(5)` holding `ééééé` kept `éé` under a UTF-8 collation, and
    /// `中文é` became `??é` going back to `Latin1_General_CI_AS`. Which code
    /// page a collation uses is not known offline, so every such change is
    /// `narrowing`. A Unicode column stores the same characters under any
    /// collation; what changes there is comparison, and the keys that depend
    /// on it are rebuilt as their own gated changes.
    fn collation_change_risk(&self, to: &ColumnType) -> Option<RiskClass> {
        let to = types::normalize(to).ok()?;
        matches!(to.base.as_str(), "char" | "varchar" | "text").then_some(RiskClass::Narrowing)
    }

    fn type_change_risk(&self, from: &ColumnType, to: &ColumnType) -> TypeChangeRisk {
        // Comparing unnormalized types would call `int` -> `integer` a change.
        // The trait says the caller normalizes first, but a dialect that only
        // works when it is called correctly is a trap, and normalizing twice is
        // free.
        //
        // The caller that cannot honour it is `validate_saved_plan`, which
        // re-derives a plan file's risks **because the file may have been
        // edited**, and an edited file spells its types however the editor
        // liked.
        //
        // A type that does not normalize ends the question here rather than
        // travelling on in its declared form. Falling back to the declared
        // value is the answer that looks conservative and is not: an unknown
        // *base* is claimed by no family and comes out `Incompatible` anyway,
        // but a rejected *modifier* keeps a base every family does claim, and
        // the family then reads the modifier as one this engine would accept —
        // `decimal(38,0) -> decimal(39,0)` comes out `Safe` past a maximum
        // precision of 38, and `varchar(8000) -> varchar(9000)` comes out
        // `Safe` past the 8000 a non-`max` string caps at. `Safe` contributes
        // no risk class, so an edited `risks: []` is accepted and the change
        // goes through the gate unreviewed.
        //
        // The same rule as `Postgres::type_change_risk`, which the trait states
        // for every implementation.
        let (Ok(from), Ok(to)) = (types::normalize(from), types::normalize(to)) else {
            return TypeChangeRisk::Incompatible;
        };
        types::change_risk(&from, &to)
    }

    /// SQL Server keeps identifiers exactly as written.
    ///
    /// It compares them under the database collation, which is usually
    /// case-insensitive — but that is a property of the server, not something
    /// that can be read off a YAML file. Folding case here would let two columns
    /// that a case-sensitive database keeps apart silently become one, so the
    /// identity is the only safe answer offline.
    fn fold_ident<'a>(&self, ident: &'a str) -> Cow<'a, str> {
        Cow::Borrowed(ident)
    }

    fn quote_ident(&self, ident: &str) -> Result<String, DialectError> {
        ident::quote(ident)
    }

    fn validate_table(&self, name: &TableName, table: &Table) -> Vec<DialectError> {
        self.validate_table_sources(name, table, Default::default())
    }

    /// With the schema at hand, a foreign key's referenced columns are also held to
    /// the declarations of the table it names (#3348).
    fn validate_table_in_schema(
        &self,
        name: &TableName,
        table: &Table,
        sources: pbps_model::diagnostic::ColumnSources<'_>,
        schema: &pbps_model::Schema,
    ) -> Vec<DialectError> {
        let mut found = self.validate_table_sources(name, table, sources);
        found.extend(validate::undeclared_references(table, schema));
        found
    }

    fn validate_table_sources(
        &self,
        name: &TableName,
        table: &Table,
        sources: pbps_model::diagnostic::ColumnSources<'_>,
    ) -> Vec<DialectError> {
        let mut found = validate::table_sources(name, table, sources);
        // The pull filters the ledger tables out by their qualified names, so a
        // declaration of one would read back as absent and be planned for
        // creation over the table that is there: refused here instead, as the
        // PostgreSQL dialect does. Same-named tables in another schema are the
        // project's.
        // A history takes a table's name in the database too (#1176).
        if let Some(history) = table
            .system_time
            .as_ref()
            .and_then(|st| st.versioning.as_ref())
            .map(|v| &v.history)
            .filter(|h| catalog::is_ours(h))
        {
            found.push(DialectError::Invalid {
                dialect: types::DIALECT,
                message: format!(
                    "table `{name}` names `{history}` as its history table, which is one of the \
                     ledger tables this tool owns (SPEC §8.1); name another table",
                    name = name.shown(),
                    history = history.shown()
                ),
            });
        }
        if catalog::is_ours(name) {
            found.push(DialectError::Invalid {
                dialect: types::DIALECT,
                message: format!(
                    "table `{name}` is one of the ledger tables this tool owns (SPEC §8.1). \
                     Only those names in schema `dbo` are reserved; the same table name in \
                     another schema is read back normally.",
                    name = name.shown()
                ),
            });
        }
        found
    }

    fn declaration_notes(&self, schema: &Schema) -> Vec<String> {
        let mut notes = rows::not_checked_offline(schema);
        notes.extend(validate::checks_over_computed_columns(schema));
        notes
    }

    fn validate_module(&self, id: &ModuleId, module: &Module) -> Vec<DialectError> {
        validate::module(id, module)
    }

    fn validate_role(
        &self,
        name: &pbps_model::RoleName,
        role: &Role,
        schema: &Schema,
    ) -> Vec<DialectError> {
        validate::role(name, role, schema)
    }

    /// There is no equivalent: SQL Server's full-text search is configured by
    /// catalogs and stoplists this tool does not hold (#2728).
    fn validate_search(
        &self,
        name: &pbps_model::SearchRef,
        _definition: &pbps_model::SearchObject,
        _schema: &Schema,
    ) -> Vec<DialectError> {
        validate::search(name)
    }

    /// SQL Server has sequences, and this tool does not manage them yet (#2721).
    fn validate_sequence(
        &self,
        name: &pbps_model::ObjectName,
        _definition: &pbps_model::Sequence,
        _schema: &Schema,
    ) -> Vec<DialectError> {
        validate::sequence(name)
    }

    /// A SQL Server database role is scoped to the database this connection
    /// names, so it is the tool's to create, rename and drop (ADR-0005) —
    /// today's answer, kept (ADR-0010 §3, DECISIONS 211).
    fn manages_roles(&self) -> bool {
        true
    }

    fn intermediate_tables(
        &self,
        change: &Change,
        strategy: Strategy,
    ) -> Result<Vec<TableName>, DialectError> {
        Ok(pbps_dialect::lower::intermediate_tables(&emit::emit(
            change, strategy,
        )?))
    }

    fn preflight(&self, names: &pbps_model::plan_names::PlanNames<'_>) -> pbps_dialect::Preflight {
        preflight::probes(names)
    }

    fn reads_back_at_default(&self, column: &pbps_model::Column) -> bool {
        rows::confirms_default(column)
    }

    fn batch_separator(&self) -> Option<&'static str> {
        Some("GO")
    }

    /// `XACT_ABORT ON` is what makes SPEC §7.5's "all or nothing" true rather
    /// than intended: without it SQL Server keeps the transaction alive past
    /// most statement-level errors, so a failed statement halfway through a
    /// plan would leave the earlier ones committable. Once it has doomed the
    /// transaction, `ROLLBACK` may find nothing to roll back and error with
    /// "no corresponding BEGIN TRANSACTION"; reporting that would replace the
    /// real failure — the statement that broke — with a confusing second one,
    /// so the rollback checks `@@TRANCOUNT` first.
    ///
    /// No zone: SQL Server has no session time zone, and a `datetimeoffset`
    /// without an offset is read as `+00:00` whatever the session.
    fn transaction_framing(&self, _zone: &pbps_model::SessionZone) -> TransactionFraming {
        TransactionFraming {
            begin: "SET XACT_ABORT ON; BEGIN TRANSACTION;".into(),
            commit: "COMMIT TRANSACTION;".into(),
            rollback: "IF @@TRANCOUNT > 0 ROLLBACK TRANSACTION;".into(),
        }
    }

    /// None: a T-SQL function cannot modify data, so a declared `CHECK` has no
    /// side effect for a probe to set off (DECISIONS 537).
    fn probe_framing(&self) -> Option<TransactionFraming> {
        None
    }

    // Answers that say "none" or give a constant, each written out so that it
    // is this dialect's own answer and not one it inherits (#3444, DEC-3444.2).
    fn implied_grants(&self, _schema: &mut Schema) {}
    fn enum_rebuild_dependents(&self) -> pbps_dialect::RetypeDependents {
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
    fn generation_table_name_only(&self, _text: &str, _table: &pbps_model::TableName) -> bool {
        false
    }
    fn shares_namespace_with_tables(&self, _kind: pbps_model::ModuleKind) -> bool {
        true
    }
    fn trigger_names_are_database_wide(&self) -> bool {
        false
    }
    fn overloads(&self, _kind: pbps_model::ModuleKind) -> bool {
        false
    }
    fn relations_have_row_types(&self) -> bool {
        false
    }
    fn indexes_share_namespace_with_tables(&self) -> bool {
        false
    }
    fn constraints_share_namespace_with_tables(&self) -> bool {
        true
    }
    fn keys_claim_index_name(&self) -> bool {
        true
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
    fn rebound_modules(
        &self,
        _declared: &Schema,
        _arriving: &[ModuleId],
        _already_changed: &std::collections::BTreeSet<ModuleId>,
    ) -> std::collections::BTreeSet<ModuleId> {
        std::collections::BTreeSet::new()
    }
    fn stale_names(
        &self,
        _base: &Schema,
        _declared: &Schema,
        _changes: &[Change],
    ) -> Result<Vec<pbps_dialect::StaleName>, String> {
        Ok(Vec::new())
    }
    fn ungates_a_restated_trigger(&self) -> bool {
        false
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
    fn rebuilds_tables(&self) -> bool {
        false
    }
    fn needs_table_rebuild(&self, _change: &Change) -> bool {
        false
    }
    fn retype_stored(
        &self,
        _stored: &str,
        _retypes: &[pbps_model::StoredRetype],
    ) -> Option<String> {
        None
    }
    fn rowid_column<'t>(&self, _table: &'t Table) -> Option<&'t pbps_model::ColumnName> {
        None
    }
    fn rebuild_performs(&self, _change: &Change) -> bool {
        false
    }
    fn rebuild_heads(&self, changes: &[pbps_model::PlannedChange]) -> Vec<Option<usize>> {
        vec![None; changes.len()]
    }
    fn binds_foreign_keys_to_an_index(&self) -> bool {
        true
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
    fn partition_meetings(&self) -> bool {
        false
    }
    fn session_pins(&self, _zone: &pbps_model::SessionZone) -> Option<String> {
        None
    }
}

#[cfg(test)]
mod order_observation_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use pbps_model::ColumnChange;

    /// A delimited name is one name (#2436): `[Order Details Extended]` is
    /// no reference to `Order Details`, whichever delimiter, qualified or not,
    /// and the escaped closer is one character of the name it is in.
    #[test]
    fn a_delimited_name_is_found_only_as_the_whole_identifier() {
        let d = Mssql;
        for text in [
            "[Order Details]",
            "\"Order Details\"",
            "SELECT * FROM [Order Details] AS o",
            "[ORDER details]",
        ] {
            assert!(d.may_name(text, "Order Details"), "{text}");
        }
        for text in [
            "[Order Details Extended]",
            "\"Order Details Extended\"",
            "[My Order Details]",
            "SELECT * FROM [Order Details Extended] AS o",
            "Order Details",
        ] {
            assert!(!d.may_name(text, "Order Details"), "{text}");
        }
        assert!(d.may_name("[a]]b]", "a]b") && d.may_name("\"a\"\"b\"", "a\"b"));
        assert!(!d.may_name("[a]]b]", "a") && !d.may_name("\"a\"\"b\"", "b"));
        for text in [
            "[dbo].[Order Details]",
            "dbo.[Order Details] o",
            "[DBO].[ORDER details]",
        ] {
            assert!(d.may_name_qualified(text, "dbo", "Order Details"), "{text}");
        }
        for text in [
            "[dbo].[Order Details Extended]",
            "dbo.[Order Details Extended]",
            "[dbo].[My Order Details]",
        ] {
            assert!(
                !d.may_name_qualified(text, "dbo", "Order Details"),
                "{text}"
            );
            assert!(
                !d.may_name_qualified_exact(text, "dbo", "Order Details"),
                "{text}"
            );
        }
        assert!(d.may_name_qualified_exact("[dbo].[Order Details]", "dbo", "Order Details"));
        assert!(!d.may_name_qualified_exact("[dbo].[order details]", "dbo", "Order Details"));
        assert!(d.may_name_qualified("[d]]o].[a]]b]", "d]o", "a]b"));
    }

    /// SQL Server has no RANGE partitions to extend (#1789): it refuses by
    /// name, rather than answering with an empty series that would read as
    /// "nothing to add".
    #[test]
    fn a_series_of_range_partitions_is_refused_by_name() {
        let schema = pbps_model::Schema::default();
        let parent: TableName = "dbo.ev".parse().unwrap();
        let said = Mssql
            .range_series(&pbps_dialect::RangeSeriesRequest {
                schema: &schema,
                parent: &parent,
                every: "1month",
                until: "2027-01-01",
                from: Some("2026-01-01"),
            })
            .unwrap_err();
        assert_eq!(
            said,
            DialectError::Unsupported {
                dialect: "mssql",
                feature: "generating a series of range partitions".to_owned()
            }
        );
    }

    /// A collation change on a non-Unicode column can change its bytes, so
    /// it is `narrowing`; on a Unicode column it changes comparison only, and
    /// takes no class of its own (#1175).
    #[test]
    fn only_a_non_unicode_collation_change_is_narrowing() {
        let change = |ty: &str| {
            Change::Column(ColumnChange::AlterColumnType {
                uid: "c_aaaaaa".parse().unwrap(),
                column: "dbo.t.c".parse().unwrap(),
                from: ty.parse().unwrap(),
                to: ty.parse().unwrap(),
                from_nullable: true,
                to_nullable: true,
                through_external_partitions: false,
                from_collation: None,
                to_collation: Some(pbps_model::Collation::new(
                    "Latin1_General_100_CI_AS_SC_UTF8",
                )),
                using: None,
            })
        };
        for ty in ["varchar(10)", "char(3)", "text"] {
            assert!(
                Mssql
                    .change_risks(&change(ty))
                    .contains(&RiskClass::Narrowing),
                "{ty}"
            );
        }
        for ty in ["nvarchar(10)", "nchar(3)", "ntext"] {
            assert!(Mssql.change_risks(&change(ty)).is_empty(), "{ty}");
        }
    }

    /// #878: the pull filters the two ledger tables out of `dbo`, so a
    /// declaration of one must be refused rather than read back as absent and
    /// planned for creation. Only the exact spelling pbps creates: another
    /// case is a different table on a case-sensitive database, and the same
    /// names in another schema stay the project's.
    #[test]
    fn validating_a_table_refuses_the_ledger_names_in_dbo_only() {
        let mut table = Table::default();
        table.columns.insert(
            "id".into(),
            pbps_model::Column::new("int".parse().expect("a type")),
        );
        let refused = |name: &str| {
            !Mssql
                .validate_table(&name.parse().unwrap(), &table)
                .is_empty()
        };
        for ours in ["dbo.__pbps_state", "dbo.__pbps_lock"] {
            assert!(refused(ours), "{ours}");
        }
        for theirs in [
            "dbo.__PBPS_State",
            "DBO.__PBPS_STATE",
            "app.__pbps_state",
            "dbo.__pbps_statements",
            "dbo.__pbps_customers",
        ] {
            assert!(!refused(theirs), "{theirs}");
        }
    }

    /// A history named after a generated default's fallback name is not
    /// refused offline (#1501 review): `CREATE TABLE` names the default by its
    /// first choice, and only a later rename uses the fallback. A default
    /// parked there, or one at the first choice, is the connected walk's,
    /// where the plan's own creation fails safely in its transaction.
    #[test]
    fn a_history_named_like_a_generated_default_is_not_refused_offline() {
        let name: pbps_model::TableName = "dbo.t".parse().unwrap();
        let mut t = Table::default();
        t.columns.insert(
            "c".into(),
            pbps_model::Column {
                value_source: pbps_model::ValueSource::Default("0".into()),
                ..pbps_model::Column::new("int".parse().unwrap())
            },
        );
        for history in [
            emit::fallback_default_constraint_name(&name, "c"),
            emit::default_constraint_name(&name, "c"),
        ] {
            let versioned = Table {
                system_time: Some(pbps_model::SystemTime {
                    start: "vf".into(),
                    end: "vt".into(),
                    hidden: false,
                    versioning: Some(pbps_model::SystemVersioning {
                        history: pbps_model::TableName::new("dbo", history.raw()),
                        retention: None,
                    }),
                }),
                ..Default::default()
            };
            let mut schema = pbps_model::Schema::default();
            schema.tables.insert(name.clone(), t.clone());
            schema.tables.insert("dbo.v".parse().unwrap(), versioned);
            let problems = pbps_dialect::check_history_names(&schema, &Mssql);
            assert!(
                problems.is_empty(),
                "{history}: {problems:?}",
                // Preserve raw comparison-label or fixture SQL bytes in test data.
                history = history.raw(),
            );
        }
    }

    /// A history named after one of the ledger's tables is refused like a
    /// table of that name, for the same reason; the same names elsewhere stay
    /// the project's (#1176).
    #[test]
    fn a_history_named_after_a_ledger_table_is_refused() {
        let with_history = |history: &str| {
            let mut table = Table::default();
            for c in ["id", "vf", "vt"] {
                let ty = if c == "id" { "int" } else { "datetime2" };
                table.columns.insert(
                    c.into(),
                    pbps_model::Column::new(ty.parse().unwrap()).not_null(),
                );
            }
            table.primary_key = Some(pbps_model::PrimaryKey {
                name: None,
                columns: vec!["id".into()],
                storage_parameters: Default::default(),
                filegroup: None,
            });
            table.system_time = Some(pbps_model::SystemTime {
                start: "vf".into(),
                end: "vt".into(),
                hidden: false,
                versioning: Some(pbps_model::SystemVersioning {
                    history: history.parse().unwrap(),
                    retention: None,
                }),
            });
            Mssql
                .validate_table(&"dbo.t".parse().unwrap(), &table)
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
        };
        for ours in ["dbo.__pbps_state", "dbo.__pbps_lock"] {
            let refused = with_history(ours);
            assert!(
                refused
                    .iter()
                    .any(|m| m.contains("as its history table, which is one of the ledger")),
                "{ours}: {refused:?}"
            );
        }
        for theirs in ["app.__pbps_state", "dbo.__pbps_statements", "dbo.t_history"] {
            assert!(
                with_history(theirs).is_empty(),
                "{theirs}: {:?}",
                with_history(theirs)
            );
        }
    }

    /// A bare name resolves in the module's own schema first and then in
    /// `dbo`, compared the way this engine compares names, and nowhere else.
    #[test]
    fn a_bare_name_ranks_the_own_schema_ahead_of_dbo() {
        assert_eq!(Dialect::bare_name_rank(&Mssql, "app", "app"), Some(0));
        assert_eq!(Dialect::bare_name_rank(&Mssql, "app", "APP"), Some(0));
        assert_eq!(Dialect::bare_name_rank(&Mssql, "app", "dbo"), Some(1));
        assert_eq!(Dialect::bare_name_rank(&Mssql, "dbo", "dbo"), Some(0));
        assert_eq!(Dialect::bare_name_rank(&Mssql, "app", "other"), None);
    }

    /// The framing moved here from `pbps-db` unchanged (ADR-0014 §2). The two
    /// properties the live rollback test depends on are pinned where the text
    /// now lives: a statement error dooms the transaction, and the rollback
    /// tolerates one already doomed.
    #[test]
    fn the_transaction_framing_dooms_on_error_and_tolerates_a_dead_transaction() {
        let tx = Mssql.transaction_framing(&pbps_model::SessionZone::utc());
        assert!(tx.begin.contains("SET XACT_ABORT ON"));
        assert!(tx.rollback.starts_with("IF @@TRANCOUNT > 0"));
    }

    /// Role existence is a dialect capability since ADR-0010 §3, and this
    /// engine's answer did not move: a database role is inside the database.
    #[test]
    fn sql_server_roles_are_the_tools_to_create_and_drop() {
        assert!(Mssql.manages_roles());
    }

    /// The scanner became a parameter in ADR-0011 Amendment 2, and the answers
    /// this engine gets must be the ones it got before. A bracket is a name
    /// here, and neither of PostgreSQL's two extensions to the string literal
    /// exists — an `E` before a quote is an alias, and a `$` is a character in
    /// a name or the front of a money literal.
    #[test]
    fn a_bracket_holds_a_name_and_the_postgres_string_syntaxes_are_ordinary_code() {
        // Measured on 17.0.4075.5: non-ASCII White_Space separates tokens,
        // unlike PostgreSQL's identifier-byte rule (DECISIONS 475).
        assert_eq!(
            Mssql.normalize_definition("\u{85}SELECT\u{a0}1 AS x\u{3000}"),
            "SELECT 1 AS x"
        );
        assert_ne!(
            Mssql.normalize_definition("SELECT [a  b] FROM t"),
            Mssql.normalize_definition("SELECT [a b] FROM t")
        );
        assert_eq!(
            Mssql.normalize_definition(r"SELECT E'it\'s  here'"),
            r"SELECT E'it\'s here'"
        );
        assert_eq!(
            Mssql.normalize_definition("SELECT $tag$a  b$tag$"),
            "SELECT $tag$a b$tag$"
        );
        assert_eq!(
            Mssql.normalize_definition("SELECT   $1.00  +  total$"),
            "SELECT $1.00 + total$"
        );
    }

    /// The classification is asked of the normalized types even when the
    /// caller forgot, because one caller cannot remember: `validate_saved_plan`
    /// re-derives a plan file's risks precisely because the file may have been
    /// edited, and an editor writes whatever spelling it likes.
    ///
    /// Both halves of that are here. The alias that reads as `Incompatible`
    /// blocks a plan that changes nothing; the rejected modifier that reads as
    /// `Safe` walks a change this engine will refuse past the gate.
    #[test]
    fn a_risk_is_judged_on_the_normalized_types_even_if_the_caller_forgot() {
        let mut wrong = Vec::new();
        for (from, to, expected) in [
            // Aliases, which name the same type and change nothing.
            ("integer", "int", TypeChangeRisk::Safe),
            ("numeric(10,2)", "decimal(10,2)", TypeChangeRisk::Safe),
            ("character varying(50)", "varchar(50)", TypeChangeRisk::Safe),
            // And a real narrowing, which the alias spelling must not hide.
            ("varchar(50)", "varchar(10)", TypeChangeRisk::Narrowing),
            // A type the catalogue will not spell stays refused rather than
            // falling through to a family. Both halves matter: an unknown base
            // that no family claims, and — the one that reads as safe when the
            // declared value travels on — a rejected modifier on a base that
            // every family does claim.
            ("nonesuch", "int", TypeChangeRisk::Incompatible),
            // Past this engine's maximum precision of 38, in the direction
            // that looks like widening.
            (
                "decimal(38,0)",
                "decimal(39,0)",
                TypeChangeRisk::Incompatible,
            ),
            (
                "decimal(39,0)",
                "decimal(38,0)",
                TypeChangeRisk::Incompatible,
            ),
            // Past the 8000 a non-`max` string caps at.
            (
                "varchar(8000)",
                "varchar(9000)",
                TypeChangeRisk::Incompatible,
            ),
            // A scale larger than its own precision, which the family reads as
            // an ordinary narrowing of a type that does not exist.
            (
                "decimal(10,2)",
                "decimal(10,99)",
                TypeChangeRisk::Incompatible,
            ),
        ] {
            let got = Mssql.type_change_risk(&ty(from), &ty(to));
            if got != expected {
                wrong.push(format!("`{from}` -> `{to}`: {got:?}, want {expected:?}"));
            }
        }
        // Collected rather than asserted one at a time: the first mismatch
        // would hide the rest, and the rejected-modifier cases are three
        // separate ways for a modifier to be refused.
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    /// A routine may take an alias type by its schema-qualified name, and its
    /// argument comes back as written. Since #1523 that name parses as a type
    /// reference, which the column normalizer refuses; the routine argument is
    /// not a column, so the default hook must not hand it to one.
    #[test]
    fn a_routine_argument_naming_an_alias_type_is_left_as_it_is() {
        for spelling in ["dbo.phone", "app.mood", "dbo.phone[]"] {
            let arg: pbps_model::RoutineArg = spelling.parse().unwrap();
            assert_eq!(
                Mssql.normalize_routine_arg(&arg).unwrap(),
                arg,
                "{spelling}"
            );
        }
        // Negative: a column type is still spelled the way the catalog does,
        // and one the catalogue lacks is still refused.
        let arg: pbps_model::RoutineArg = "INTEGER".parse().unwrap();
        assert_eq!(Mssql.normalize_routine_arg(&arg).unwrap().raw(), "int");
        assert!(
            Mssql
                .normalize_routine_arg(&"jsonb".parse().unwrap())
                .is_err()
        );
    }

    fn ty(s: &str) -> ColumnType {
        s.parse().unwrap()
    }
}

#[cfg(test)]
mod certified_emission_tests {
    use pbps_diff::order::ArtifactView;
    // Existing emitter fixtures compare their frozen raw result with the real
    // singleton route, including complete Statement metadata and wire bytes.
    pub(crate) fn compare_fixture(
        dialect: &Mssql,
        change: &Change,
        strategy: Strategy,
        expected: Result<Vec<Statement>, DialectError>,
    ) -> Result<Vec<Statement>, DialectError> {
        let mut planned = pbps_model::PlannedChange::new(change.clone());
        planned.strategy = strategy;
        let before = pbps_model::ChangeSet {
            changes: vec![planned.clone()],
        };
        let ordered = pbps_diff::order::singleton(
            planned.clone(),
            pbps_model::PlanMode::Transactional,
            dialect,
        );
        let actual = dialect.emit(&ordered, 0);
        for mode in [
            pbps_model::PlanMode::Transactional,
            pbps_model::PlanMode::Staged,
        ] {
            let ordered = pbps_diff::order::singleton(planned.clone(), mode, dialect);
            let lowered = pbps_dialect::lower::lower_all(
                &ordered as &dyn pbps_diff::order::PlanView<Mssql>,
                dialect,
            );
            let reference = match mode {
                pbps_model::PlanMode::Transactional => {
                    expected.as_ref().cloned().map_err(ToString::to_string)
                }
                pbps_model::PlanMode::Staged => {
                    expected.as_ref().cloned().map_err(ToString::to_string)
                }
            };
            assert_eq!(
                lowered
                    .as_ref()
                    .map(|p| p.statements())
                    .map_err(ToString::to_string),
                reference
                    .as_ref()
                    .map(Vec::as_slice)
                    .map_err(ToString::to_string)
            );
            if let Ok(lowered) = lowered {
                assert_eq!(lowered.groups().len(), 1);
                assert_eq!(
                    (
                        lowered.groups()[0].operation().source(),
                        lowered.groups()[0].operation().part()
                    ),
                    (0, 0)
                );
            }
        }
        assert_eq!(
            actual.as_ref().map_err(ToString::to_string),
            expected.as_ref().map_err(ToString::to_string)
        );
        let wire = |changes| {
            pbps_model::SavedPlan::new(
                pbps_model::PlanOrigin::Preview,
                dialect.name(),
                "2026-10-19T00:00:00Z",
                pbps_model::PlanBaseline {
                    description: "ordering byte oracle".into(),
                    checksum: "baseline".into(),
                    database_collation: None,
                    time_zone: None,
                },
                changes,
                pbps_model::IdsFile::default(),
            )
        };
        let before = wire(before);
        let after =
            pbps_diff::order::seal(ordered.clone(), wire(ordered.changes().clone())).unwrap();
        let bytes = |wire: &pbps_model::SavedPlan| {
            let mut bytes = serde_json::to_vec_pretty(wire).unwrap();
            bytes.push(b'\n');
            bytes
        };
        assert_eq!(bytes(&before), bytes(after.wire()));
        assert_eq!(
            before.wire_fingerprint(),
            pbps_diff::order::ArtifactView::checksum(&after)
        );
        actual
    }

    use super::*;
    use pbps_diff::order::{PlanView, admit, seal, singleton};
    use pbps_model::TableChange;
    use pbps_model::{
        Change, ChangeSet, IdsFile, PlanBaseline, PlanMode, PlanOrigin, PlannedChange, SavedPlan,
    };

    #[test]
    fn certified_lowering_preserves_statement_bytes_and_mode() {
        let dialect = Mssql;
        let changes = ChangeSet {
            changes: vec![PlannedChange::new(Change::Table(
                TableChange::RenameTable {
                    uid: "t_aaaaaa".parse().unwrap(),
                    from: "dbo.old_name".parse().unwrap(),
                    to: "dbo.new_name".parse().unwrap(),
                    defaults: Vec::new(),
                },
            ))],
        };
        let expected = dialect
            .fixture_emit(&changes.changes[0].change, changes.changes[0].strategy)
            .unwrap();
        for mode in [PlanMode::Transactional, PlanMode::Staged] {
            let ordered = singleton(changes.changes[0].clone(), mode, &dialect);
            let mut wire = SavedPlan::new(
                PlanOrigin::Database,
                dialect.name(),
                "2026-10-22T00:00:00Z",
                PlanBaseline {
                    description: "target".into(),
                    checksum: "baseline".into(),
                    database_collation: None,
                    time_zone: None,
                },
                ordered.changes().clone(),
                IdsFile::default(),
            );
            wire.mode = mode;
            let bytes = serde_json::to_string(&wire).unwrap();
            let checksum = wire.wire_fingerprint();
            let admitted = admit(
                serde_json::from_str(&bytes).unwrap(),
                &dialect,
                std::path::Path::new("plan.json"),
                &checksum,
            )
            .unwrap();
            let sealed = seal(ordered.clone(), wire).unwrap();
            assert_eq!(serde_json::to_string(admitted.wire()).unwrap(), bytes);
            assert_eq!(serde_json::to_string(sealed.wire()).unwrap(), bytes);
            assert_eq!(admitted.checksum(), checksum);
            assert_eq!(sealed.checksum(), checksum);
            for input in [&ordered as &dyn PlanView<Mssql>, &sealed, &admitted] {
                assert_eq!(input.mode(), mode);
                let emitted = pbps_dialect::lower::lower_all(input, &dialect).unwrap();
                assert_eq!(emitted.statements(), expected);
            }
        }
    }
}

// Frozen raw observations exist only in fixture builds; real emission uses
// the private emitter and the engine-associated certified input.
#[cfg(test)]
impl Mssql {
    pub(crate) fn fixture_emit(
        &self,
        change: &Change,
        strategy: Strategy,
    ) -> Result<Vec<Statement>, DialectError> {
        certified_emission_tests::compare_fixture(
            self,
            change,
            strategy,
            emit::emit(change, strategy),
        )
    }
}

/// Reviewed one-result-set observations at plan time (ADR-0019 §7).
pub mod assertions;
