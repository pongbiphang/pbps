//! Typed creation parts, shared by ordinary planning,
//! resolver planning and scratch (DEC-1503.1). This module emits no SQL.

use std::collections::{BTreeMap, BTreeSet};

use super::{Constraint, Schedule, Source};
use pbps_dialect::Dialect;
use pbps_model::ColumnChange;
use pbps_model::ConstraintChange;
use pbps_model::GrantChange;
use pbps_model::IndexChange;
use pbps_model::ModuleChange;
use pbps_model::PartitionChange;
use pbps_model::PolicyChange;
use pbps_model::RowChange;
use pbps_model::SearchChange;
use pbps_model::TableChange;
use pbps_model::TableName;
use pbps_model::TablePropertyChange;
use pbps_model::TypeChange;
use pbps_model::TypeValueChange;
use pbps_model::operation::PartKey;
use pbps_model::resolver::OrderReason;
use pbps_model::{
    AddedRole, Change, ChangeSet, IdsFile, Module, ModuleDeps, ModuleId, ModuleKind, PlannedChange,
    Provenance, RiskClass, Schema, ValueSource,
};

mod calls;
mod domains;
mod inputs;

pub const RULE: &str = "generated-new-table";

/// Structural uses, separate from the lexical references in `texts`.
/// Empty-table context is lost by row operations and membership changes,
/// not by column DDL that can only rewrite rows already present (DEC-1503.6).
#[derive(Debug, Default, PartialEq, Eq)]
struct TableUse<'a> {
    complete: Vec<&'a TableName>,
    writes: Vec<&'a TableName>,
    seed: Option<&'a TableName>,
}

fn table_use(change: &Change) -> TableUse<'_> {
    let complete = |table| TableUse {
        complete: vec![table],
        ..Default::default()
    };
    match change {
        Change::Index(IndexChange::BuildPartitionedIndex(r)) => TableUse {
            complete: std::iter::once(&r.parent.name)
                .chain(r.clones.iter().map(|c| &c.leaf.name))
                .collect(),
            ..Default::default()
        },
Change::Partition(PartitionChange::RebuildPartitionedTable(_)) => TableUse::default(),
Change::Partition(PartitionChange::CopyTableRows(c)) => TableUse { complete: std::iter::once(&c.target.name).chain(c.target_partitions.iter().map(|p| &p.name)).collect(), writes: std::iter::once(&c.target.name).chain(c.target_partitions.iter().map(|p| &p.name)).collect(), seed: None },
Change::Partition(PartitionChange::AnalyzeTableTree(a)) => TableUse { complete: std::iter::once(&a.parent.name).chain(a.partitions.iter().map(|p| &p.name)).collect(), ..Default::default() },

        Change::Table(TableChange::CreateTable {
            name,
            table,
            beside_default,
            ..
        }) => TableUse {
            complete: table.partition_of.iter().map(|of| &of.parent).collect(),
            writes: beside_default
                .iter()
                .flat_map(|source| {
                    std::iter::once(name)
                        .chain(std::iter::once(source))
                        .chain(table.partition_of.iter().map(|of| &of.parent))
                })
                .collect(),
            seed: None,
        },
        Change::Partition(PartitionChange::AttachPartition { table, parent, .. })
        | Change::Partition(PartitionChange::DetachPartition { table, parent, .. }) => TableUse {
            complete: vec![table, parent],
            writes: vec![table, parent],
            seed: None,
        },
        Change::Table(TableChange::DropTable {
            name, detach_from, ..
        }) => TableUse {
            writes: std::iter::once(name).chain(detach_from).collect(),
            ..Default::default()
        },
        Change::Row(RowChange::InsertRow { table, .. })
        | Change::Row(RowChange::UpdateRow { table, .. })
        | Change::Row(RowChange::DeleteRow { table, .. }) => TableUse {
            complete: vec![table],
            writes: vec![table],
            seed: Some(table),
        },
        Change::Constraint(ConstraintChange::AddForeignKey {
            table, constraint, ..
        }) => TableUse {
            complete: vec![table, &constraint.references_table],
            ..Default::default()
        },
        Change::Column(ColumnChange::AddColumn { table, .. })
        | Change::Column(ColumnChange::RenameColumn { table, .. })
        | Change::Column(ColumnChange::AddComputedColumn { table, .. })
        | Change::Column(ColumnChange::DropComputedColumn { table, .. })
        | Change::Partition(PartitionChange::SetPartitionDefault { table, .. })
        | Change::Partition(PartitionChange::SetPartitionNotNull { table, .. })
        | Change::Constraint(ConstraintChange::SetPrimaryKey { table, .. })
        | Change::Constraint(ConstraintChange::AddUnique { table, .. })
        | Change::Constraint(ConstraintChange::DropUnique { table, .. })
        | Change::Constraint(ConstraintChange::SetExclusion { table, .. })
        | Change::Constraint(ConstraintChange::DropForeignKey { table, .. })
        | Change::Constraint(ConstraintChange::AddCheck { table, .. })
        | Change::Constraint(ConstraintChange::DropCheck { table, .. })
        | Change::Index(IndexChange::AddIndex { table, .. })
        | Change::Index(IndexChange::DropIndex { table, .. })
        | Change::Policy(PolicyChange::CreatePolicy { table, .. })
        | Change::Policy(PolicyChange::SetRowSecurity { table, .. }) => complete(table),
        Change::TypeValue(TypeValueChange::EnumRebuild {
            step: pbps_model::EnumRebuildStep::Retype { column, .. },
            ..
        })
        | Change::Column(ColumnChange::DropColumn { column, .. })
        | Change::Column(ColumnChange::AlterColumnType { column, .. })
        | Change::Column(ColumnChange::AlterColumnNullability { column, .. })
        | Change::Column(ColumnChange::AlterColumnDefault { column, .. })
        | Change::Column(ColumnChange::AlterColumnExpression { column, .. })
        | Change::Column(ColumnChange::AlterColumnNumbering { column, .. })
        | Change::Column(ColumnChange::SetColumnDeprecated { column, .. }) => complete(&column.table),
        Change::Table(TableChange::EditStoredTypes { name, .. }) => complete(name),
        Change::Module(ModuleChange::CreateModule { id, .. }) | Change::Module(ModuleChange::AlterModule { id, .. }) => TableUse {
            // Installing a trigger binds its table but does not run its body.
            // Invoking it is row work, ordered through the DML arm above.
            complete: match id {
                ModuleId::Trigger { on, .. } => vec![on],
                ModuleId::Named(_) | ModuleId::Routine(_) => Vec::new(),
            },
            ..Default::default()
        },
        // These need only an existing name or change recorded metadata.
        Change::Table(TableChange::RenameTable { .. })
        // SQLite's alone, which has no function of a project's own to wait
        // for; the parts state what the new shape brings.
        | Change::Table(TableChange::RebuildTable { .. })
        | Change::TableProperty(TablePropertyChange::SetComment { .. })
        | Change::TableProperty(TablePropertyChange::SetReplicaIdentity { .. })
        | Change::TableProperty(TablePropertyChange::SetStorageParameters { .. })
        | Change::TableProperty(TablePropertyChange::SetTablePersistence { .. })
        | Change::Index(IndexChange::SetIndexStorageParameters { .. })
        | Change::Row(RowChange::SetDataMode { .. })
        | Change::Row(RowChange::SetEnsureKeys { .. })
        // Removing a policy binds no new expression or column: only its
        // existing owner/name is needed, not a generated installation's prefix.
        | Change::Policy(PolicyChange::DropPolicy { .. })
        | Change::Module(ModuleChange::DropModule { .. })
        | Change::TypeValue(TypeValueChange::AddEnumValue { .. })
        | Change::TypeValue(TypeValueChange::AlterDomain { .. })
        | Change::TypeValue(TypeValueChange::RenameEnumValue { .. })
        | Change::TypeValue(TypeValueChange::EnumRebuild { .. })
        | Change::Role(_) | Change::Type(_) | Change::Search(_) | Change::Extension(_)
        | Change::Permission(GrantChange::Grant { .. })
        | Change::Permission(GrantChange::Revoke { .. })
        | Change::Permission(GrantChange::PublicExecution { .. }) => TableUse::default(),
    }
}

/// Structural consumers use the same rule for a split or a retained CREATE.
/// Lexical expression and module references are handled by their callers.
pub fn needs_complete(change: &Change, table: &TableName) -> bool {
    table_use(change).complete.contains(&table)
}

#[allow(clippy::wildcard_enum_match_arm)]
pub fn functions(changes: &[PlannedChange]) -> Vec<ModuleId> {
    changes
        .iter()
        .filter_map(|p| match &p.change {
            Change::Module(ModuleChange::CreateModule { id, module })
            | Change::Module(ModuleChange::AlterModule { id, module, .. })
                if module.kind == ModuleKind::Function =>
            {
                Some(id.clone())
            }
            _ => None,
        })
        .collect()
}

type ModuleStep<'a, P = usize> = (P, &'a ModuleId, &'a Module);

#[allow(clippy::wildcard_enum_match_arm)]
fn modules(changes: &[PlannedChange]) -> Vec<ModuleStep<'_>> {
    changes
        .iter()
        .enumerate()
        .filter_map(|(i, p)| match &p.change {
            Change::Module(ModuleChange::CreateModule { id, module })
            | Change::Module(ModuleChange::AlterModule { id, module, .. }) => {
                Some((i, id, module.as_ref()))
            }
            _ => None,
        })
        .collect()
}

/// What a module's text names for the order. In `scratch` that is the text the
/// engine resolves when it creates the module (DEC-2389.2): two routines whose
/// bodies call each other are created in either order, and an edge for a call
/// the engine makes later would close a cycle between them that is no order's
/// fault. Otherwise the whole definition, as the ordinary route has it.
fn named_text<'a>(
    module: &'a Module,
    dialect: &(impl Dialect + ?Sized),
    scratch: bool,
) -> std::borrow::Cow<'a, str> {
    if scratch {
        dialect.module_creation_text(module)
    } else {
        std::borrow::Cow::Borrowed(module.definition.as_str())
    }
}

/// A text and what the dialect says it can name, read once (#3623). The exact
/// questions lex the text each time they are asked; asked of every table, every
/// module or every function of a plan, that is the text's length times the
/// pairs. The set of names answers a certain "no" at the cost of a lookup, and
/// only a name it holds is sent on to the exact question, so no answer differs
/// (the contract of [`Dialect::generation_names_of`]).
pub(super) struct Lexed<'a> {
    text: std::borrow::Cow<'a, str>,
    names: Box<dyn pbps_dialect::TextNames>,
}

impl<'a> Lexed<'a> {
    pub(super) fn new(
        dialect: &(impl Dialect + ?Sized),
        text: impl Into<std::borrow::Cow<'a, str>>,
    ) -> Self {
        let text = text.into();
        let names = dialect.generation_names_of(&text);
        Self { text, names }
    }

    pub(super) fn text(&self) -> &str {
        &self.text
    }

    /// [`Dialect::generation_may_call`] of the text.
    fn may_call(&self, dialect: &(impl Dialect + ?Sized), name: &str) -> bool {
        self.names.may_call(name) && dialect.generation_may_call(&self.text, name)
    }

    /// [`Dialect::generation_calls`] of the text.
    pub(super) fn calls(&self, dialect: &(impl Dialect + ?Sized), function: &ModuleId) -> bool {
        self.names.may_call(function.name()) && dialect.generation_calls(&self.text, function)
    }

    /// [`Dialect::generation_names_table`] of the text.
    fn names_table(&self, dialect: &(impl Dialect + ?Sized), table: &TableName) -> bool {
        self.names.may_name_table(table) && dialect.generation_names_table(&self.text, table)
    }
}

/// The texts of one change, with scratch's typed-position policy.
fn change_texts<'a>(
    change: &'a Change,
    dialect: &(impl Dialect + ?Sized),
    scratch: bool,
) -> Vec<&'a str> {
    gather(change, reading_types(dialect, scratch))
}

fn part_texts<'a>(
    planned: &'a PlannedChange,
    dialect: &(impl Dialect + ?Sized),
    scratch: bool,
) -> Vec<&'a str> {
    if is_part(planned)
        && matches!(
            planned.change,
            Change::TypeValue(TypeValueChange::AlterDomain { .. })
        )
    {
        domains::texts(&planned.change)
    } else {
        change_texts(&planned.change, dialect, scratch)
    }
}

/// The type spellings scratch's guesses read: only those that name a
/// user-defined type, since a built-in spelling such as `text` binds the
/// engine's own type whatever a view or routine of that name is (DEC-2389.4).
/// Every spelling where the edges are stated, as the ordinary route reads them.
fn reading_types(dialect: &(impl Dialect + ?Sized), scratch: bool) -> Types {
    if scratch && dialect.scratch_text_edges_are_guesses() {
        Types::Named
    } else {
        Types::All
    }
}

/// The edges the user declared between modules: the cheap part of the relation
/// (DEC-1503.5). Each edge is `(provider, consumer, declared)`; these are all
/// `declared`.
fn declared_module_edges(
    modules: &[ModuleStep<'_>],
    deps: &ModuleDeps,
) -> Vec<(usize, usize, bool)> {
    super::annotations::modules(modules.iter().map(|(at, id, _)| (*at, *id)), deps)
        .into_iter()
        .map(|edge| (edge.before, edge.after, true))
        .collect()
}

/// Keep selection and settlement on exactly the same relation, including
/// declared dependencies and the existing same-name exclusions (DEC-1503.5).
/// Each edge is `(provider, consumer, declared)`: a declared one is stated by
/// the user, and one that is only a name matched in the consumer's text is a
/// guess (DEC-2389.4).
///
/// The guesses are the costly part: a question for each pair of modules, each
/// reading a whole definition. `infer` is false for a caller that would drop
/// them, which then never asks (DEC-3557.5).
fn module_edges(
    modules: &[ModuleStep<'_>],
    deps: &ModuleDeps,
    dialect: &(impl Dialect + ?Sized),
    scratch: bool,
    infer: bool,
) -> Vec<(usize, usize, bool)> {
    let mut edges = declared_module_edges(modules, deps);
    if infer {
        #[cfg(test)]
        INFERENCES.with(|count| count.set(count.get() + 1));
        infer_module_dependencies(modules, dialect, scratch, &mut edges);
    }
    edges
}

/// The whole relation, declared and guessed, built eagerly: what every caller
/// ran before DEC-3557.5, kept as the oracle the lazy pass is held to.
#[cfg(test)]
fn module_dependencies(
    modules: &[ModuleStep<'_>],
    deps: &ModuleDeps,
    dialect: &(impl Dialect + ?Sized),
    scratch: bool,
) -> Vec<(usize, usize, bool)> {
    module_edges(modules, deps, dialect, scratch, true)
}

#[cfg(test)]
thread_local! {
    /// How many times the guessed edges were built, and how many pairs of modules
    /// the building asked the dialect about (#3557).
    static INFERENCES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static PAIR_QUESTIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// What one pass over a plan's changes reads from the whole of them, built once
/// and only when a change asks (DEC-3557.5): the modules, the functions, the
/// edges between modules (declared and guessed) and the lookups over them.
/// `parts_in` used to rebuild each of them for every change of the pass, and
/// the edges (a question for each pair of modules) for every new table.
/// The changes are the pass's own and cannot differ between the changes it
/// reads, which is what lets one build answer them all.
pub(super) struct ModulePass<'a, D: Dialect + ?Sized> {
    changes: &'a [PlannedChange],
    deps: &'a ModuleDeps,
    dialect: &'a D,
    scratch: bool,
    modules: std::cell::OnceCell<Vec<ModuleStep<'a>>>,
    functions: std::cell::OnceCell<Vec<ModuleId>>,
    providers: std::cell::OnceCell<BTreeMap<usize, Vec<usize>>>,
    by_at: std::cell::OnceCell<BTreeMap<usize, (&'a ModuleId, &'a Module)>>,
    by_id: std::cell::OnceCell<BTreeMap<ModuleId, Vec<usize>>>,
}

impl<'a, D: Dialect + ?Sized> ModulePass<'a, D> {
    pub(super) fn new(
        changes: &'a [PlannedChange],
        deps: &'a ModuleDeps,
        dialect: &'a D,
        scratch: bool,
    ) -> Self {
        Self {
            changes,
            deps,
            dialect,
            scratch,
            modules: Default::default(),
            functions: Default::default(),
            providers: Default::default(),
            by_at: Default::default(),
            by_id: Default::default(),
        }
    }

    fn modules(&self) -> &[ModuleStep<'a>] {
        self.modules.get_or_init(|| modules(self.changes))
    }

    fn functions(&self) -> &[ModuleId] {
        self.functions.get_or_init(|| functions(self.changes))
    }

    /// The modules each module waits for, in the order of the edges: walking
    /// the very edges settlement uses rather than predicting a different call
    /// graph. Built at most once for the pass, and not at all when no table
    /// reaches a module.
    fn providers(&self, consumer: usize) -> &[usize] {
        self.providers
            .get_or_init(|| {
                let mut providers: BTreeMap<_, Vec<_>> = BTreeMap::new();
                for (provider, consumer, _) in
                    module_edges(self.modules(), self.deps, self.dialect, self.scratch, true)
                {
                    providers.entry(consumer).or_default().push(provider);
                }
                providers
            })
            .get(&consumer)
            .map_or(&[], Vec::as_slice)
    }

    fn module_at(&self, at: usize) -> (&'a ModuleId, &'a Module) {
        self.by_at.get_or_init(|| {
            self.modules()
                .iter()
                .map(|(at, id, module)| (*at, (*id, *module)))
                .collect()
        })[&at]
    }

    fn modules_named(&self, id: &ModuleId) -> &[usize] {
        self.by_id
            .get_or_init(|| {
                let mut by_id: BTreeMap<_, Vec<_>> = BTreeMap::new();
                for (at, id, _) in self.modules() {
                    by_id.entry((*id).clone()).or_default().push(*at);
                }
                by_id
            })
            .get(id)
            .map_or(&[], Vec::as_slice)
    }
}

fn infer_module_dependencies<P: Copy + Ord>(
    modules: &[ModuleStep<'_, P>],
    dialect: &(impl Dialect + ?Sized),
    scratch: bool,
    edges: &mut Vec<(P, P, bool)>,
) {
    // Keep vector insertion order; membership must not rescan all emitted edges
    // for each module pair. P also permits counted comparisons in regression tests.
    let mut seen: BTreeSet<_> = edges.iter().map(|&(a, b, _)| (a, b)).collect();
    for (i, id, module) in modules {
        let text = Lexed::new(dialect, named_text(module, dialect, scratch));
        for (j, provider, _) in modules {
            if i == j || id.name() == provider.name() {
                continue;
            }
            if seen.contains(&(*j, *i)) {
                continue;
            }
            #[cfg(test)]
            PAIR_QUESTIONS.with(|count| count.set(count.get() + 1));
            if text.may_call(dialect, provider.name()) {
                seen.insert((*j, *i));
                edges.push((*j, *i, false));
            }
        }
    }
}

pub fn is_part(p: &PlannedChange) -> bool {
    p.provenance
        .as_ref()
        .is_some_and(|origin| origin.rule == RULE)
}

pub fn parts(
    planned: &PlannedChange,
    ids: &IdsFile,
    changes: &[PlannedChange],
    deps: &ModuleDeps,
    dialect: &(impl Dialect + ?Sized),
) -> Result<Option<Vec<PlannedChange>>, String> {
    parts_of(
        planned,
        ids,
        &ModulePass::new(changes, deps, dialect, false),
    )
}

/// [`parts`] of one change of a pass that makes it for many: the pass reads
/// what it needs from all the changes once (DEC-3557.5).
pub(super) fn parts_of<D: Dialect + ?Sized>(
    planned: &PlannedChange,
    ids: &IdsFile,
    pass: &ModulePass<'_, D>,
) -> Result<Option<Vec<PlannedChange>>, String> {
    parts_in(planned, ids, pass, &BTreeSet::new(), &Default::default())
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
enum CreationNeed {
    Module(usize),
    Reference(pbps_model::object_ref::ObjectRef),
}

/// [`parts`], for the resolver's scratch reconstruction when `scratch`: the
/// engine splits every new table, not only one whose generation needs a
/// planned function (DEC-2389.1).
#[allow(clippy::wildcard_enum_match_arm)]
fn parts_in<D: Dialect + ?Sized>(
    planned: &PlannedChange,
    ids: &IdsFile,
    pass: &ModulePass<'_, D>,
    demanded: &BTreeSet<pbps_model::object_ref::ObjectRef>,
    prerequisites: &super::annotations::Creation,
) -> Result<Option<Vec<PlannedChange>>, String> {
    let (dialect, scratch) = (pass.dialect, pass.scratch);
    // A reader can be behind any number of callees. Walk the very edges
    // settlement uses rather than predicting a different call graph here.
    let (table_reader, required_columns) =
        if let Change::Table(TableChange::CreateTable { name, table, .. }) = &planned.change {
            // Each expression is read once, not once for every function of the plan.
            let expressions: Vec<_> = table
                .columns
                .values()
                .filter_map(|c| match &c.value_source {
                    ValueSource::Generated(g) => Some(Lexed::new(dialect, g.expression.as_str())),
                    _ => None,
                })
                .collect();
            let mut pending: Vec<_> = pass
                .modules()
                .iter()
                .filter(|(_, id, module)| {
                    module.kind == ModuleKind::Function
                        && expressions.iter().any(|e| e.may_call(dialect, id.name()))
                })
                .map(|(at, _, _)| CreationNeed::Module(*at))
                .collect();
            pending.extend(
                prerequisites
                    .references
                    .iter()
                    .cloned()
                    .map(CreationNeed::Reference),
            );
            let mut reached = BTreeSet::new();
            let mut required = BTreeSet::new();
            let mut reader = false;
            while let Some(need) = pending.pop() {
                if !reached.insert(need.clone()) {
                    continue;
                }
                match need {
                    CreationNeed::Module(at) => {
                        let (id, module) = pass.module_at(at);
                        pending
                            .extend(pass.providers(at).iter().copied().map(CreationNeed::Module));
                        let reference = pbps_model::object_ref::ObjectRef {
                            root: pbps_model::object_ref::Root::Module(id.clone()),
                            part: pbps_model::object_ref::Selector::Whole,
                        };
                        // Without typed edges, retain each legacy transition's body.
                        if prerequisites
                            .dependencies
                            .get(&reference)
                            .is_some_and(|p| !p.is_empty())
                        {
                            pending.push(CreationNeed::Reference(reference));
                        }
                        let text = Lexed::new(dialect, named_text(module, dialect, scratch));
                        reader |= text.names_table(dialect, name)
                            && !dialect.generation_table_name_only(text.text(), name);
                    }
                    CreationNeed::Reference(reference) => {
                        if let Some(column) = prerequisites.columns.get(&reference) {
                            required.insert(column.clone());
                        }
                        if let pbps_model::object_ref::Root::Module(id) = &reference.root {
                            pending.extend(
                                pass.modules_named(id)
                                    .iter()
                                    .copied()
                                    .map(CreationNeed::Module),
                            );
                        }
                        pending.extend(
                            prerequisites
                                .dependencies
                                .get(&reference)
                                .into_iter()
                                .flatten()
                                .cloned()
                                .map(CreationNeed::Reference),
                        );
                    }
                }
            }
            (reader, required)
        } else {
            (false, BTreeSet::new())
        };
    let split = if !demanded.is_empty() || !required_columns.is_empty() {
        dialect.annotation_parts(
            &planned.change,
            ids,
            pass.functions(),
            table_reader,
            pbps_dialect::creation::Request {
                scratch,
                references: demanded,
                dependencies: Some(&prerequisites.local_dependencies),
            },
            &required_columns,
        )
    } else if scratch {
        dialect.scratch_table_parts(&planned.change, ids, pass.functions(), table_reader)
    } else {
        dialect.generated_table_parts(&planned.change, ids, pass.functions(), table_reader)
    };
    let Some(parts) = split.map_err(|e| e.to_string())? else {
        return Ok(None);
    };
    // Scratch can carry a partition default with a placeholder column UID.
    // Annotation endpoints need its real child-table/root-column identity;
    // the existing partition operation resolves that through the shared chain.
    // Scratch consumers keep their existing carrier; Contract resolves its
    // identity when reading annotations (DEC-2469.3).
    let parts = if !scratch
        && !demanded.is_empty()
        && let Change::Table(TableChange::CreateTable {
            uid, name, table, ..
        }) = &planned.change
        && let Some(of) = &table.partition_of
    {
        parts
            .into_iter()
            .map(|part| match part {
                Change::Column(ColumnChange::AlterColumnDefault {
                    column,
                    from: None,
                    to: Some(to),
                    ..
                }) if column.table == *name => {
                    Change::Partition(PartitionChange::SetPartitionDefault {
                        uid: uid.clone(),
                        table: name.clone(),
                        parent: of.parent.clone(),
                        column: column.name,
                        from: None,
                        to: Some(to),
                        fallback: None,
                    })
                }
                part => part,
            })
            .collect()
    } else {
        parts
    };
    if !scratch && !demanded.is_empty() && parts.len() == 1 && parts[0] == planned.change {
        return Ok(None);
    }
    Ok(Some(
        parts
            .into_iter()
            .map(|change| {
                let mut part = planned.clone();
                // The final typed order re-derives these provisional risks:
                // only parts before the owner's first write finish an empty
                // CREATE (DEC-1503.4). Lowering cannot certify a later position.
                // CREATE builds its indexes transactionally on an empty
                // relation. Splitting must not turn an inherited hint into
                // concurrent DDL (SPEC 9.3.2).
                if matches!(change, Change::Index(IndexChange::AddIndex { .. })) {
                    part.strategy = Default::default();
                }
                part.change = change;
                part.provenance = Some(Provenance {
                    rule: RULE,
                    role: AddedRole::SplitPart,
                    source: planned.change.subject(),
                    reason:
                        if matches!(planned.change, Change::Type(TypeChange::CreateType { .. })) {
                            "the type exists before its selected creation facets bind"
                        } else {
                            "the relation exists before its generated expression binds"
                        }
                        .into(),
                });
                part
            })
            .collect(),
    ))
}

/// The same UID/membership write boundary governs empty creation effects and
/// their contextual risks. A rename or a partition write cannot restore emptiness.
fn first_writes(
    cs: &ChangeSet,
    names: Option<&pbps_model::plan_names::PlanNames>,
) -> BTreeMap<pbps_model::Uid, usize> {
    use pbps_model::plan_names::{At, Holder};
    let mut first_write = BTreeMap::new();
    let mut parents = BTreeMap::new();
    for (at, p) in cs.changes.iter().enumerate() {
        let Some(names) = names else { continue };
        // A row written through a partition is also a row of every ancestor.
        // Resolve membership by UID so a rename cannot restore emptiness.
        let membership = if let Change::Table(TableChange::CreateTable { uid, table, .. }) =
            &p.change
        {
            table.partition_of.as_ref().map(|of| (uid, &of.parent))
        } else if let Change::Partition(PartitionChange::AttachPartition { uid, parent, .. }) =
            &p.change
        {
            Some((uid, parent))
        } else {
            None
        };
        if let Some((child, parent)) = membership
            && let Holder::Tracked(parent) = names.holder(parent, At::Before(at))
        {
            parents.insert(child.clone(), parent.clone());
        }
        for table in table_use(&p.change).writes {
            // A move from DEFAULT writes the newly created child too.
            let boundary = if matches!(&p.change, Change::Table(TableChange::CreateTable { name, .. }) if name == table)
            {
                At::After(at)
            } else {
                At::Before(at)
            };
            if let Holder::Tracked(owner) = names.holder(table, boundary) {
                let mut owner = owner;
                let mut visited = BTreeSet::new();
                while visited.insert(owner.clone()) {
                    first_write.entry(owner.clone()).or_insert(at);
                    let Some(parent) = parents.get(owner) else {
                        break;
                    };
                    owner = parent;
                }
            }
        }
        if let Change::Partition(PartitionChange::DetachPartition { uid, .. })
        | Change::Table(TableChange::DropTable { uid, .. }) = &p.change
        {
            parents.remove(uid);
        }
    }
    first_write
}

fn creation_sources<'a>(
    cs: &'a ChangeSet,
    names: Option<&pbps_model::plan_names::PlanNames>,
    first_write: &BTreeMap<pbps_model::Uid, usize>,
) -> Vec<Option<&'a Change>> {
    use pbps_model::plan_names::{At, Holder};
    let mut created = BTreeMap::new();
    cs.changes
        .iter()
        .enumerate()
        .map(|(at, planned)| {
            if let Change::Table(TableChange::CreateTable {
                uid,
                table,
                beside_default: None,
                ..
            }) = &planned.change
                && table.partition_of.is_none()
            {
                created.insert(uid, &planned.change);
            }
            let Holder::Tracked(owner) = names?.holder(planned.change.table()?, At::Before(at))
            else {
                return None;
            };
            if first_write.get(owner).is_some_and(|write| *write < at) {
                return None;
            }
            created.get(owner).copied()
        })
        .collect()
}

/// Column DDL before an empty root's first write has no values to rewrite.
/// Object existence and generation input boundaries remain independently required.
pub(super) fn empty_columns(cs: &ChangeSet, ids: &IdsFile) -> BTreeSet<usize> {
    let Ok(names) = pbps_model::plan_names::PlanNames::of(&cs.changes, ids) else {
        // An unreadable history gives no proof of emptiness (DEC-2993.5).
        return BTreeSet::new();
    };
    let writes = first_writes(cs, Some(&names));
    creation_sources(cs, Some(&names), &writes)
        .into_iter()
        .enumerate()
        .filter_map(|(at, source)| {
            (source.is_some()
                && matches!(
                    cs.changes[at].change,
                    Change::Column(ColumnChange::AddColumn { .. })
                        | Change::Column(ColumnChange::AlterColumnExpression { .. })
                ))
            .then_some(at)
        })
        .collect()
}

/// Derive contextual risks from typed ownership, never diagnostic provenance.
/// An earlier CREATE proves generated-part context (DEC-1503.3); policy
/// replacements pair by table identity and policy name (DEC-1173.1).
pub fn risks(
    cs: &ChangeSet,
    ids: &IdsFile,
    dialect: &(impl Dialect + ?Sized),
) -> Vec<BTreeSet<RiskClass>> {
    use pbps_model::plan_names::{At, Holder, PlanNames};

    let restating = dialect.ungates_a_restated_trigger();
    let history = cs
        .changes
        .iter()
        .any(|p| {
            matches!(
                p.change,
                Change::Table(TableChange::CreateTable { .. })
                    | Change::Policy(PolicyChange::DropPolicy { .. })
                    | Change::Policy(PolicyChange::CreatePolicy { .. })
            ) || restating
                && matches!(
                    p.change,
                    Change::Module(ModuleChange::DropModule {
                        id: ModuleId::Trigger { .. },
                        ..
                    })
                )
        })
        .then(|| PlanNames::of(&cs.changes, ids));
    let (names, unreadable_history) = match history {
        Some(Ok(names)) => (Some(names), false),
        Some(Err(_)) => (None, true),
        None => (None, false),
    };
    // Every replacement is unknown in both directions, even a mode flip
    // whose two intrinsic risks happen to agree. Table identity, not spelling,
    // keeps this pairing correct across renames and reused names (DEC-1173.1).
    let mut dropped = BTreeSet::new();
    let mut installed = BTreeSet::new();
    let mut policy_keys = BTreeMap::new();
    let mut possible_replacements = BTreeSet::new();
    for (at, p) in cs.changes.iter().enumerate() {
        let (Change::Policy(PolicyChange::DropPolicy { table, name, .. })
        | Change::Policy(PolicyChange::CreatePolicy {
            table,
            name,
            origin: pbps_model::RowSecurityOrigin::Standing,
            ..
        })) = &p.change
        else {
            continue;
        };
        let is_drop = matches!(&p.change, Change::Policy(PolicyChange::DropPolicy { .. }));
        if unreadable_history {
            // The history cannot rule out a replacement (DEC-2993.5).
            possible_replacements.insert(at);
        } else if let Some(names) = &names
            && let Holder::Tracked(uid) = names.holder(table, At::Before(at))
        {
            let key = (uid.clone(), name.clone());
            policy_keys.insert(at, key.clone());
            if is_drop {
                dropped.insert(key);
            } else {
                installed.insert(key);
            }
        }
    }
    let replacements: BTreeSet<_> = dropped.intersection(&installed).cloned().collect();
    // Unreadable history cannot prove a restatement, so the drop keeps its
    // gate.
    let restated = match &names {
        Some(names) if restating => restated_triggers(cs, names, dialect),
        Some(_) | None => BTreeSet::new(),
    };
    let first_write = first_writes(cs, names.as_ref());
    let sources = creation_sources(cs, names.as_ref(), &first_write);
    let installations: BTreeSet<_> = cs
        .changes
        .iter()
        .enumerate()
        .filter_map(|(at, p)| {
            let installation = matches!(
                p.change,
                Change::Column(ColumnChange::AlterColumnExpression { .. })
            ) || matches!(&p.change, Change::Column(ColumnChange::AddColumn { column, .. })
                if matches!(column.value_source, ValueSource::Generated(_)));
            if !installation {
                return None;
            }
            match names.as_ref()?.holder(p.change.table()?, At::Before(at)) {
                Holder::Tracked(owner) => Some((owner.clone(), at)),
                Holder::Unmanaged | Holder::Vacant => None,
            }
        })
        .collect();
    // Every installation must precede every write. One safe installation
    // cannot certify a later recomputation on the same table (DEC-1503.4).
    let unsafe_owners: BTreeSet<_> = installations
        .iter()
        .filter(|(owner, at)| first_write.get(owner).is_some_and(|write| write < at))
        .map(|(owner, _)| owner.clone())
        .collect();
    let installations: BTreeSet<_> = installations
        .into_iter()
        .map(|(owner, _)| owner)
        .filter(|owner| !unsafe_owners.contains(owner))
        .collect();
    // A table this plan creates and writes no row to has nothing for a new
    // exclusion constraint to check, so adding one carries no `constraint` risk
    // (DEC-2448.3); the constraint is its own change after the create and not
    // inline in it, so the creation's own exemption cannot reach it.
    let created: BTreeSet<&TableName> = cs
        .changes
        .iter()
        .filter_map(|p| {
            let Change::Table(TableChange::CreateTable { name, .. }) = &p.change else {
                return None;
            };
            Some(name)
        })
        .collect();
    // A table a rebuild copies rows into is seeded as one the plan inserts into is: its
    // own exclusion, restored after the copy, has rows to check (DEC-2448.7).
    let seeded: BTreeSet<&TableName> = cs
        .changes
        .iter()
        .flat_map(|p| -> Vec<&TableName> {
            if let Change::Row(RowChange::InsertRow { table, .. })
            | Change::Row(RowChange::UpdateRow { table, .. }) = &p.change
            {
                vec![table]
            } else if let Change::Partition(PartitionChange::CopyTableRows(c)) = &p.change {
                std::iter::once(&c.target)
                    .chain(&c.target_partitions)
                    .map(|r| &r.name)
                    .collect()
            } else {
                Vec::new()
            }
        })
        .collect();
    cs.changes
        .iter()
        .enumerate()
        .map(|(at, part)| {
            // NOT NULL finishes a column of this empty table without granting
            // an exemption to any other generation installation.
            let completes_nullability = matches!(
                part.change,
                Change::Column(ColumnChange::AlterColumnNullability {
                    to_nullable: false,
                    ..
                })
            );
            let source = || {
                if !matches!(
                    &part.change,
                    Change::Column(ColumnChange::AddColumn { .. })
                        | Change::Column(ColumnChange::AlterColumnNullability {
                            to_nullable: false,
                            ..
                        })
                        | Change::Column(ColumnChange::AlterColumnExpression { .. })
                        | Change::Column(ColumnChange::AlterColumnDefault { from: None, .. })
                        | Change::Constraint(ConstraintChange::SetPrimaryKey {
                            from: None,
                            to: Some(_),
                            ..
                        })
                        | Change::Constraint(ConstraintChange::AddUnique { .. })
                        | Change::Constraint(ConstraintChange::SetExclusion {
                            from: None,
                            to: Some(_),
                            ..
                        })
                        | Change::Constraint(ConstraintChange::AddForeignKey { .. })
                        | Change::Constraint(ConstraintChange::AddCheck { .. })
                        | Change::Index(IndexChange::AddIndex { .. })
                        | Change::TableProperty(TablePropertyChange::SetReplicaIdentity { .. })
                ) {
                    return None;
                }
                let Holder::Tracked(owner) =
                    names.as_ref()?.holder(part.change.table()?, At::Before(at))
                else {
                    return None;
                };
                if !installations.contains(owner) && !completes_nullability {
                    return None;
                }
                sources[at]
            };
            let mut risks = dialect.change_risks(source().unwrap_or(&part.change));
            if let Change::Constraint(ConstraintChange::SetExclusion {
                table,
                from: None,
                to: Some(_),
                ..
            }) = &part.change
                && created.contains(table)
                && !seeded.contains(table)
            {
                risks.remove(&RiskClass::Constraint);
            }
            if possible_replacements.contains(&at)
                || policy_keys
                    .get(&at)
                    .is_some_and(|key| replacements.contains(key))
            {
                risks.extend([RiskClass::Revoke, RiskClass::RowSecurity]);
            }
            if restated.contains(&at) {
                risks.remove(&RiskClass::Destructive);
            }
            risks
        })
        .collect()
}

/// The positions of the trigger drops that a later create restates (#3093,
/// design §7): the same name, as the engine folds it, on the same table. The
/// table is held by identity, so a rename between the two does not part them,
/// while a trigger moved to another table, or a table's name passing to
/// another table (DEC-1118.1), is a drop. A view has no identity; its name is
/// what it is.
fn restated_triggers(
    cs: &ChangeSet,
    names: &pbps_model::plan_names::PlanNames<'_>,
    dialect: &(impl Dialect + ?Sized),
) -> BTreeSet<usize> {
    use pbps_model::plan_names::{At, Holder};

    let holder = |on: &pbps_model::ObjectName, at| {
        let table = TableName::new(on.schema.clone(), on.name.clone());
        names.holder(&table, At::Before(at))
    };
    let same = |a: &str, b: &str| dialect.fold_ident(a) == dialect.fold_ident(b);
    cs.changes
        .iter()
        .enumerate()
        .filter_map(|(at, dropped)| {
            let Change::Module(ModuleChange::DropModule {
                id: ModuleId::Trigger { on, name },
                ..
            }) = &dropped.change
            else {
                return None;
            };
            cs.changes
                .iter()
                .enumerate()
                .skip(at + 1)
                .any(|(later, created)| {
                    let Change::Module(ModuleChange::CreateModule {
                        id:
                            ModuleId::Trigger {
                                on: new_on,
                                name: new_name,
                            },
                        ..
                    }) = &created.change
                    else {
                        return false;
                    };
                    same(name, new_name)
                        && match (holder(on, at), holder(new_on, later)) {
                            (Holder::Tracked(was), Holder::Tracked(is)) => was == is,
                            (
                                Holder::Unmanaged | Holder::Vacant,
                                Holder::Unmanaged | Holder::Vacant,
                            ) => same(&on.name, &new_on.name),
                            (Holder::Tracked(_), Holder::Unmanaged | Holder::Vacant)
                            | (Holder::Unmanaged | Holder::Vacant, Holder::Tracked(_)) => false,
                        }
                })
                .then_some(at)
        })
        .collect()
}

/// The same generated-part expansion, retaining each part's logical source.
pub fn expand(
    plan: &mut super::PlanningPlan,
    ids: &IdsFile,
    deps: &ModuleDeps,
    dialect: &(impl Dialect + ?Sized),
) -> Result<usize, String> {
    expand_in(plan, ids, deps, dialect, false)
}

/// Prepare descriptive engine facts before any existing settlement can refuse.
pub(super) fn inline_contexts(plan: &mut super::PlanningPlan, dialect: &(impl Dialect + ?Sized)) {
    if !plan.annotations.as_ref().is_some_and(|a| a.extended) {
        return;
    }
    let inline: BTreeMap<_, _> = plan
        .changes
        .iter()
        .filter_map(|p| {
            if let Change::Table(TableChange::CreateTable {
                uid, name, table, ..
            }) = &p.change
            {
                dialect
                    .creation_inline(name, table)
                    .explanation()
                    .map(|reason| (uid.clone(), reason))
            } else {
                None
            }
        })
        .collect();
    if let Some(contract) = &mut plan.annotations {
        std::sync::Arc::make_mut(contract).inline.extend(inline);
    }
}

/// [`expand`], splitting as the scratch reconstruction does when `scratch`.
pub(super) fn expand_in(
    plan: &mut super::PlanningPlan,
    ids: &IdsFile,
    deps: &ModuleDeps,
    dialect: &(impl Dialect + ?Sized),
    scratch: bool,
) -> Result<usize, String> {
    let mut expanded = Vec::new();
    let mut inline = BTreeMap::new();
    let mut origins = Vec::new();
    let mut added = 0;
    // `plan.changes` is not touched until the loop is done, so what the pass
    // reads from all of them is read once (DEC-3557.5).
    let pass = ModulePass::new(&plan.changes, deps, dialect, scratch);
    for (p, origin) in plan.changes.iter().zip(&plan.origins) {
        let demanded = plan
            .annotations
            .as_ref()
            .map_or_else(BTreeSet::new, |a| a.demands(&p.change, origin));
        let prerequisites = plan
            .annotations
            .as_ref()
            .map_or_else(Default::default, |a| a.prerequisites(origin));
        match parts_in(p, ids, &pass, &demanded, &prerequisites)? {
            Some(parts) => {
                if plan.annotations.as_ref().is_some_and(|a| a.extended)
                    && let Change::Table(TableChange::CreateTable {
                        uid, name, table, ..
                    }) = &p.change
                    && let Some(reason) = dialect.creation_inline(name, table).explanation()
                {
                    inline.insert(uid.clone(), reason);
                }
                added += parts.len() - 1;
                let part_origin = match origin.source() {
                    // A table that scratch leaves whole is still one part.
                    pbps_model::operation::Source::Change(_) if parts.len() == 1 => origin.clone(),
                    pbps_model::operation::Source::Change(at) => {
                        pbps_model::operation::Origin::SplitPart(at)
                    }
                    pbps_model::operation::Source::Rebinding(_) => origin.clone(),
                };
                origins.extend(std::iter::repeat_n(part_origin, parts.len()));
                expanded.extend(parts);
            }
            None => {
                expanded.push(p.clone());
                origins.push(origin.clone());
            }
        }
    }
    if let Some(contract) = &mut plan.annotations {
        std::sync::Arc::make_mut(contract).inline.extend(inline);
    }
    plan.payload.changes = expanded;
    plan.origins = origins;
    plan.invalidate();
    Ok(added)
}

/// The texts of `change` that are expressions: a default, a generated or
/// computed expression, a check, an index expression or predicate, a policy.
/// What names an index or a routine is read here and nowhere else a type
/// spelling is (DEC-2389.4).
fn expressions(change: &Change) -> Vec<&str> {
    gather(change, Types::Omit)
}

/// Which type spellings a read of the texts of a change includes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Types {
    /// None: only the expressions.
    Omit,
    /// Those that name a user-defined type ([`named`]).
    Named,
    /// Every one, as the ordinary route reads them.
    All,
}

fn spelling(ty: &pbps_model::ColumnType, types: Types) -> Option<&str> {
    match types {
        Types::Omit => None,
        Types::Named => named(ty),
        Types::All => Some(ty.base.as_str()),
    }
}

/// The spelling of `ty` where it names something a declaration made: a type
/// qualified by its schema, which is an enum, a domain or the row type of a
/// table or view (measured on 16 and 18: absent, `42704`). A built-in spelling
/// such as `text` binds the engine's own type whatever a view or table of that
/// name is, so it names nothing here.
fn named(ty: &pbps_model::ColumnType) -> Option<&str> {
    ty.type_ref()
        .filter(|r| r.schema() != "pg_catalog")
        .map(|_| ty.base.as_str())
}

/// The texts of `change`: its expressions and the type spellings `types` says.
fn gather(change: &Change, types: Types) -> Vec<&str> {
    fn column(c: &pbps_model::Column, types: Types) -> Vec<&str> {
        let expression = match &c.value_source {
            ValueSource::Default(t) => Some(t.as_str()),
            ValueSource::Generated(g) => Some(g.expression.as_str()),
            ValueSource::None | ValueSource::Identity(_) | ValueSource::Sequence(_) => None,
        };
        spelling(&c.ty, types)
            .into_iter()
            .chain(expression)
            .collect()
    }
    match change {
        Change::Index(IndexChange::BuildPartitionedIndex(r)) => match &r.definition {
            pbps_model::PartitionIndexDefinition::Index(i) => i
                .filter
                .as_deref()
                .into_iter()
                .chain(i.columns.iter().filter_map(|c| c.key.expression()))
                .collect(),
            pbps_model::PartitionIndexDefinition::Exclusion(x) => x.expression_texts().collect(),
            pbps_model::PartitionIndexDefinition::PrimaryKey(_)
            | pbps_model::PartitionIndexDefinition::Unique(_) => Vec::new(),
        },
        Change::Partition(PartitionChange::RebuildPartitionedTable(_))
        | Change::Partition(PartitionChange::AnalyzeTableTree(_)) => Vec::new(),
        Change::Partition(PartitionChange::CopyTableRows(c)) => c
            .columns
            .iter()
            .filter_map(|p| spelling(&p.cast, types))
            .collect(),

        Change::Table(TableChange::CreateTable { table, .. }) => table
            .columns
            .values()
            .flat_map(|c| column(c, types))
            .chain(table.computed.values().map(|c| c.expression.as_str()))
            .chain(table.checks.values().map(|c| c.expression.as_str()))
            .chain(
                table
                    .partition_of
                    .iter()
                    .flat_map(|of| of.columns.values())
                    .filter_map(|c| c.default.as_deref()),
            )
            .chain(table.indexes.values().flat_map(|ix| {
                ix.filter
                    .as_deref()
                    .into_iter()
                    .chain(ix.columns.iter().filter_map(|c| c.key.expression()))
            }))
            .collect(),
        Change::Column(ColumnChange::AddColumn { column: c, .. }) => column(c, types),
        Change::Column(ColumnChange::AddComputedColumn { computed, .. }) => {
            vec![&computed.expression]
        }
        Change::Column(ColumnChange::AlterColumnExpression { to, .. }) => vec![to],
        Change::Column(ColumnChange::AlterColumnDefault { to, .. }) => {
            to.as_deref().into_iter().collect()
        }
        Change::Partition(PartitionChange::SetPartitionDefault { to, fallback, .. }) => {
            to.as_deref().or(fallback.as_deref()).into_iter().collect()
        }
        Change::Column(ColumnChange::AlterColumnType { from, to, .. }) => [from, to]
            .into_iter()
            .filter_map(|t| spelling(t, types))
            .collect(),
        Change::Table(TableChange::EditStoredTypes { columns, .. }) => columns
            .iter()
            .flat_map(|c| [&c.from, &c.to])
            .filter_map(|t| spelling(t, types))
            .collect(),
        Change::Constraint(ConstraintChange::AddCheck { constraint, .. }) => {
            vec![&constraint.expression]
        }
        Change::Policy(PolicyChange::CreatePolicy { policy, .. }) => policy
            .using
            .iter()
            .chain(&policy.with_check)
            .map(pbps_model::Text::raw)
            .collect(),
        Change::Index(IndexChange::AddIndex { index, .. }) => index
            .filter
            .as_deref()
            .into_iter()
            .chain(index.columns.iter().filter_map(|c| c.key.expression()))
            .collect(),
        // A drop (`to: None`) reads no text: nothing it names is built.
        Change::Constraint(ConstraintChange::SetExclusion { to, .. }) => to
            .iter()
            .flat_map(|constraint| constraint.expression_texts())
            .collect(),
        Change::Row(RowChange::InsertRow {
            defaults,
            types: row,
            ..
        }) => defaults
            .values()
            .map(String::as_str)
            .chain(row.values().filter_map(|t| spelling(t, types)))
            .collect(),
        Change::Row(RowChange::UpdateRow {
            types: row,
            after_types,
            key_type,
            ..
        })
        | Change::Row(RowChange::DeleteRow {
            types: row,
            after_types,
            key_type,
            ..
        }) => row
            .values()
            .chain(after_types.values())
            .chain(key_type.iter())
            .filter_map(|t| spelling(t, types))
            .collect(),
        Change::Table(TableChange::DropTable { .. })
        | Change::Partition(PartitionChange::DetachPartition { .. })
        | Change::Partition(PartitionChange::AttachPartition { .. })
        | Change::Table(TableChange::RenameTable { .. })
        // The texts of its new shape are those of its parts.
        | Change::Table(TableChange::RebuildTable { .. })
        | Change::Column(ColumnChange::DropColumn { .. })
        | Change::Column(ColumnChange::RenameColumn { .. })
        | Change::Column(ColumnChange::AlterColumnNullability { .. })
        | Change::Column(ColumnChange::AlterColumnNumbering { .. })
        | Change::Column(ColumnChange::DropComputedColumn { .. })
        | Change::Column(ColumnChange::SetColumnDeprecated { .. })
        | Change::TableProperty(_)
        | Change::Partition(PartitionChange::SetPartitionNotNull { .. })
        | Change::Index(IndexChange::SetIndexStorageParameters { .. })
        | Change::Constraint(ConstraintChange::SetPrimaryKey { .. })
        | Change::Constraint(ConstraintChange::AddUnique { .. })
        | Change::Constraint(ConstraintChange::DropUnique { .. })
        | Change::Constraint(ConstraintChange::AddForeignKey { .. })
        | Change::Constraint(ConstraintChange::DropForeignKey { .. })
        | Change::Constraint(ConstraintChange::DropCheck { .. })
        | Change::Index(IndexChange::DropIndex { .. })
        | Change::Row(RowChange::SetDataMode { .. })
        | Change::Row(RowChange::SetEnsureKeys { .. })
        | Change::Policy(PolicyChange::DropPolicy { .. })
        | Change::Policy(PolicyChange::SetRowSecurity { .. })
        | Change::Module(_)
        | Change::TypeValue(_)
        | Change::Role(_)
        | Change::Type(_)
        | Change::Search(_)
        | Change::Extension(_)
        | Change::Permission(_) => Vec::new(),
    }
}

/// Constraints on the parts, not a second ordering algorithm. The caller
/// includes these in the schedule it already settles.
/// The columns of `table` that every one of `texts` may read, for an engine
/// that can say, and `None` where any text cannot be read that way (unknown,
/// or a projection of every column), which keeps the whole-shape rule.
fn reads(
    dialect: &(impl Dialect + ?Sized),
    texts: &[&str],
    table: &TableName,
) -> Option<BTreeSet<String>> {
    let mut named = BTreeSet::new();
    for text in texts {
        named.extend(dialect.generation_column_names(text, table)?);
    }
    Some(named)
}

/// A reader of only some columns waits for the first part and for the part
/// of each late column it names, not for the columns it does not.
fn wait_for(
    dialect: &(impl Dialect + ?Sized),
    out: &mut Schedule,
    first: usize,
    own: &[(usize, &PlannedChange)],
    columns: &BTreeSet<String>,
    reader: usize,
    guessed: bool,
) {
    let mut wait = |before: usize| {
        if before != reader {
            if guessed {
                out.prefer(before, reader, OrderReason::Structural);
            } else {
                out.edge(before, reader, Source::Lexical, OrderReason::Structural);
            }
        }
    };
    wait(first);
    for (part, p) in own {
        if let Change::Column(ColumnChange::AddColumn { name, .. })
        | Change::Column(ColumnChange::AddComputedColumn { name, .. }) = &p.change
            && columns.contains(&dialect.generation_column_key(name.raw()))
        {
            wait(*part);
        }
    }
}

pub fn constraints(
    cs: &ChangeSet,
    declared: &Schema,
    deps: &ModuleDeps,
    dialect: &(impl Dialect + ?Sized),
) -> Vec<Constraint> {
    constraints_in(cs, declared, deps, dialect, false, false, &BTreeSet::new())
}

/// The transient annotation contract opts into exact facet prerequisites;
/// unannotated recipes retain their existing constraints and proof bytes.
pub(super) fn plan_constraints<S>(
    plan: &super::PlanningPlan<S>,
    declared: &Schema,
    deps: &ModuleDeps,
    dialect: &(impl Dialect + ?Sized),
    scratch: bool,
) -> Vec<Constraint> {
    let empty = plan
        .annotations
        .as_ref()
        .filter(|a| a.extended)
        .map(|a| empty_columns(plan, a.goal_ids()))
        .unwrap_or_default();
    constraints_in(
        plan,
        declared,
        deps,
        dialect,
        scratch,
        plan.annotations.as_ref().is_some_and(|a| a.extended),
        &empty,
    )
}

/// An edit of stored type words is made against the whole stored text the plan
/// read, which a column added to the table changes: what holds the edit back
/// holds those columns back with it (DEC-3544.1).
#[allow(clippy::wildcard_enum_match_arm)]
fn stored_edits_first(cs: &ChangeSet, out: &mut Schedule) {
    let edits: BTreeMap<&TableName, usize> = cs
        .changes
        .iter()
        .enumerate()
        .filter_map(|(at, p)| match &p.change {
            Change::Table(TableChange::EditStoredTypes { name, .. }) => Some((name, at)),
            _ => None,
        })
        .collect();
    if edits.is_empty() {
        return;
    }
    for (at, p) in cs.changes.iter().enumerate() {
        if let Change::Column(ColumnChange::AddColumn { table, .. }) = &p.change
            && let Some(&edit) = edits.get(table)
        {
            out.edge(edit, at, Source::Effect, OrderReason::Structural);
        }
    }
}

/// [`constraints`], and when `scratch` the rules only the resolver's scratch
/// reconstruction has (DEC-2389.1), over parts that every new table was split
/// into.
#[allow(clippy::wildcard_enum_match_arm)]
pub(super) fn constraints_in(
    cs: &ChangeSet,
    declared: &Schema,
    deps: &ModuleDeps,
    dialect: &(impl Dialect + ?Sized),
    scratch: bool,
    demanded: bool,
    empty: &BTreeSet<usize>,
) -> Vec<Constraint> {
    let mut out = Schedule::new(cs.changes.len());
    let edge = |out: &mut Schedule, a, b| {
        if a != b {
            out.edge(a, b, Source::Lexical, OrderReason::Structural);
        }
    };
    // An edge that rests only on a name matched in a text (DEC-2389.4).
    let guessed = scratch && dialect.scratch_text_edges_are_guesses();
    let guess = |out: &mut Schedule, a, b| {
        if guessed {
            if a != b {
                out.prefer(a, b, OrderReason::Structural);
            }
        } else if a != b {
            out.edge(a, b, Source::Inferred, OrderReason::Structural);
        }
    };
    let modules = modules(&cs.changes);
    // Every table is asked of every module's text and of every change's: each
    // text is read once (#3623), when the first table asks.
    let module_texts = std::cell::OnceCell::new();
    let change_uses: Vec<std::cell::OnceCell<TableUse<'_>>> =
        (0..cs.changes.len()).map(|_| Default::default()).collect();
    let part_lexed: Vec<std::cell::OnceCell<Vec<Lexed<'_>>>> =
        (0..cs.changes.len()).map(|_| Default::default()).collect();
    domains::constraints(cs, declared, empty, &mut out);
    stored_edits_first(cs, &mut out);
    for (part, planned) in cs.changes.iter().enumerate().filter(|(_, p)| is_part(p)) {
        if matches!(
            planned.change,
            Change::TypeValue(TypeValueChange::AlterDomain { .. })
        ) {
            calls::add(&mut out, part, planned, &modules, dialect, scratch, guessed);
        }
    }
    for (first, p) in cs.changes.iter().enumerate().filter(|(_, p)| is_part(p)) {
        let Change::Table(TableChange::CreateTable {
            name,
            table: prefix,
            ..
        }) = &p.change
        else {
            continue;
        };
        let Some(full) = declared.tables.get(name) else {
            continue;
        };
        let own: Vec<_> = cs
            .changes
            .iter()
            .enumerate()
            .filter(|(_, p)| is_part(p) && p.change.table() == Some(name))
            .collect();
        let replacements: Vec<_> = own
            .iter()
            .filter_map(|(at, p)| {
                if let Change::Column(ColumnChange::AlterColumnExpression { column, to, .. }) =
                    &p.change
                {
                    Some((*at, column, to))
                } else {
                    None
                }
            })
            .collect();
        let mixed = !replacements.is_empty()
            && own
                .iter()
                .any(|(_, p)| matches!(p.change, Change::Column(ColumnChange::AddColumn { .. })));
        let independent = mixed || (demanded && !replacements.is_empty());
        let mut previous = first;
        for column in full.columns.keys() {
            for (i, p) in &own {
                if matches!(&p.change, Change::Column(ColumnChange::AddColumn { name, .. }) if name == column)
                    || (!independent
                        && matches!(&p.change, Change::Column(ColumnChange::AlterColumnExpression { column: c, .. }) if &c.name == column))
                {
                    edge(&mut out, previous, *i);
                    previous = *i;
                }
            }
        }
        // A computed column is added after every column before it, and in
        // declared order: the engine appends it, and its position is compared
        // as reported, so adding `d` before `c` would reproduce the target's
        // columns in another order.
        for column in full.computed.keys() {
            for (i, p) in &own {
                if matches!(&p.change, Change::Column(ColumnChange::AddComputedColumn { name, .. }) if name == column)
                {
                    edge(&mut out, previous, *i);
                    previous = *i;
                }
            }
        }
        let tightening = pbps_dialect::creation::not_null_prerequisites(full, dialect);
        for (key_at, key) in &own {
            let part = match &key.change {
                Change::Constraint(ConstraintChange::SetPrimaryKey { to: Some(_), .. }) => {
                    Some(PartKey::PrimaryKey)
                }
                Change::Constraint(ConstraintChange::AddUnique { name, .. }) => {
                    Some(PartKey::Unique(name.clone()))
                }
                Change::Index(IndexChange::AddIndex { name, .. }) => {
                    Some(PartKey::Index(name.clone()))
                }
                Change::Constraint(ConstraintChange::AddCheck { name, .. }) => {
                    Some(PartKey::Check(name.clone()))
                }
                _ => None,
            };
            if let Some(columns) = part.as_ref().and_then(|part| tightening.get(part)) {
                for (at, part) in &own {
                    if matches!(&part.change, Change::Column(ColumnChange::AlterColumnNullability { column, to_nullable: false, .. }) if columns.contains(&column.name))
                    {
                        edge(&mut out, *at, *key_at);
                    }
                }
            }
        }
        // A placeholder's final definition is not a physical append. Keep
        // legacy unmixed chains byte-identical, but let a demanded recipe install
        // each expression after its actual inputs, not its declaration slot.
        let mut complete = vec![previous];
        if independent {
            for (at, column, text) in &replacements {
                for (input, p) in &own {
                    if let Change::Column(ColumnChange::AddColumn { name, .. }) = &p.change
                        && (name == &column.name || dialect.generation_may_read_column(text, name))
                    {
                        edge(&mut out, *input, *at);
                    }
                }
                complete.push(*at);
            }
        }
        let mut providers: BTreeMap<_, BTreeSet<_>> = BTreeMap::new();
        for (at, part) in &own {
            let column = match &part.change {
                Change::Column(ColumnChange::AddColumn { name, .. })
                | Change::Column(ColumnChange::AddComputedColumn { name, .. }) => Some(name),
                _ => None,
            };
            if let Some(column) = column {
                providers.entry(column).or_default().insert(*at);
            }
        }
        let finish = |out: &mut Schedule, after| {
            for &before in &complete {
                edge(out, before, after);
            }
        };
        let inputs = |out: &mut Schedule, after, change: &Change| {
            if demanded && let Some(columns) = inputs::columns(change, name, full, dialect) {
                for column in &columns {
                    for &before in providers.get(column).into_iter().flatten() {
                        edge(out, before, after);
                    }
                }
            } else {
                finish(out, after);
            }
        };
        // The prefix holds every column the table declares, computed ones
        // included, so the first part is already the complete shape.
        let whole = prefix.columns.len() == full.columns.len()
            && prefix.computed.len() == full.computed.len();
        for (i, p) in &own {
            edge(&mut out, first, *i);
            if !matches!(
                &p.change,
                Change::Table(TableChange::CreateTable { .. })
                    | Change::Column(ColumnChange::AddColumn { .. })
                    | Change::Column(ColumnChange::AddComputedColumn { .. })
                    | Change::Column(ColumnChange::AlterColumnExpression { .. })
            ) {
                inputs(&mut out, *i, &p.change);
            }
            if let Change::TableProperty(TablePropertyChange::SetReplicaIdentity {
                to: Some(target),
                ..
            }) = &p.change
            {
                for (index, part) in &own {
                    let provides = match (target, &part.change) {
                        (
                            pbps_model::ReplicaIdentity::Index(target),
                            Change::Index(IndexChange::AddIndex { name, .. }),
                        )
                        | (
                            pbps_model::ReplicaIdentity::Unique(target),
                            Change::Constraint(ConstraintChange::AddUnique { name, .. }),
                        ) => name == target,
                        (
                            pbps_model::ReplicaIdentity::PrimaryKey,
                            Change::Constraint(ConstraintChange::SetPrimaryKey {
                                to: Some(_), ..
                            }),
                        ) => true,
                        _ => false,
                    };
                    if provides {
                        edge(&mut out, *index, *i);
                    }
                }
            }
            calls::add(&mut out, *i, p, &modules, dialect, scratch, guessed);
        }
        for (i, p) in cs.changes.iter().enumerate() {
            let uses = change_uses[i].get_or_init(|| table_use(&p.change));
            // Creation parts have their own column/validator chain above.
            // Every other structural consumer must wait for that chain.
            if uses.complete.contains(&name)
                && !own.iter().any(|(part, _)| *part == i)
                && !(demanded
                    && matches!(
                        p.change,
                        Change::Constraint(ConstraintChange::AddForeignKey { .. })
                    ))
            {
                finish(&mut out, i);
            }
            if uses.seed == Some(name) {
                finish(&mut out, i);
                for (part, p) in &own {
                    match &p.change {
                        Change::Column(ColumnChange::AddColumn { .. })
                        | Change::Column(ColumnChange::AddComputedColumn { .. })
                        | Change::Column(ColumnChange::AlterColumnExpression { .. })
                        | Change::Column(ColumnChange::AlterColumnDefault { .. }) => {
                            edge(&mut out, *part, i)
                        }
                        Change::Table(TableChange::CreateTable { .. }) => {}
                        // Newly installed validators judge the final seed values,
                        // as they do in the ordinary plan's data-before-key order.
                        _ => edge(&mut out, i, *part),
                    }
                }
                // Stored functions may precede the seed rows. Newly created
                // triggers must keep the existing rows-before-trigger rule.
                for (j, _, module) in &modules {
                    if module.kind == ModuleKind::Trigger {
                        edge(&mut out, i, *j);
                    }
                }
            }
            let references: Vec<_> = part_lexed[i]
                .get_or_init(|| {
                    part_texts(p, dialect, scratch)
                        .into_iter()
                        .map(|text| Lexed::new(dialect, text))
                        .collect()
                })
                .iter()
                .filter(|text| text.names_table(dialect, name))
                .collect();
            if !references.is_empty() {
                let name_only = references
                    .iter()
                    .all(|text| dialect.generation_table_name_only(text.text(), name));
                if name_only || whole {
                    guess(&mut out, first, i);
                } else {
                    for &shape in &complete {
                        guess(&mut out, shape, i);
                    }
                }
            }
        }
        for (i, p) in cs.changes.iter().enumerate() {
            if let Change::Constraint(ConstraintChange::AddForeignKey {
                table, constraint, ..
            }) = &p.change
            {
                if table == name || &constraint.references_table == name {
                    edge(&mut out, first, i);
                    inputs(&mut out, i, &p.change);
                }
                if &constraint.references_table == name {
                    for (key, part) in &own {
                        let columns = match &part.change {
                            Change::Constraint(ConstraintChange::SetPrimaryKey {
                                to: Some(key),
                                ..
                            }) => Some(&key.columns),
                            Change::Constraint(ConstraintChange::AddUnique {
                                constraint, ..
                            }) => Some(&constraint.columns),
                            _ => None,
                        };
                        if columns == Some(&constraint.references_columns) {
                            edge(&mut out, *key, i);
                        }
                    }
                }
            }
        }
        let texts = module_texts.get_or_init(|| {
            modules
                .iter()
                .map(|(_, _, module)| Lexed::new(dialect, named_text(module, dialect, scratch)))
                .collect::<Vec<_>>()
        });
        for ((i, _, _), text) in modules.iter().zip(texts) {
            let text_of = text.text();
            if text.names_table(dialect, name) {
                // Called readers already chose a full-shape placeholder or
                // the whole-table hold; every consumer sees that full shape.
                if let Some(columns) = reads(dialect, &[text_of], name) {
                    wait_for(dialect, &mut out, first, &own, &columns, *i, guessed);
                } else {
                    if whole {
                        guess(&mut out, first, *i);
                    } else {
                        for &shape in &complete {
                            guess(&mut out, shape, *i);
                        }
                    }
                }
            }
        }
    }
    if scratch {
        scratch_rules(cs, declared, dialect, guessed, &mut out);
    }
    let infer_modules = !out.constraints().is_empty();
    // A function moved past a held table reader must not pass a module it
    // calls. Keep the same lexical and declared prerequisites as the differ.
    // The guessed edges are read only under `infer_modules`: they are not built
    // otherwise (DEC-3557.5).
    for (provider, consumer, declared) in
        module_edges(&modules, deps, dialect, scratch, infer_modules)
    {
        if declared {
            out.edge(
                provider,
                consumer,
                Source::Annotation,
                OrderReason::Structural,
            );
        } else if infer_modules {
            guess(&mut out, provider, consumer);
        }
    }
    out.constraints().iter().cloned().collect()
}

/// The indexes a change creates and keeps nameable before any module, by
/// name: an index that holds no expression, a unique constraint and a primary
/// key are each a relation of that name where indexes share the namespace of
/// tables, and a new table brings the ones it keeps inline.
#[allow(clippy::wildcard_enum_match_arm)]
fn early_index_names(change: &Change, keys_claim_index: bool) -> Vec<&str> {
    match change {
        Change::Index(IndexChange::AddIndex { name, index, .. }) if !index.holds_expression() => {
            vec![name.raw()]
        }
        Change::Constraint(ConstraintChange::AddUnique { name, .. }) if keys_claim_index => {
            vec![name.raw()]
        }
        Change::Constraint(ConstraintChange::SetExclusion {
            name, to: Some(_), ..
        }) if keys_claim_index => vec![name.raw()],
        Change::Constraint(ConstraintChange::SetPrimaryKey { to: Some(key), .. })
            if keys_claim_index =>
        {
            key.name.iter().map(|n| n.raw()).collect()
        }
        Change::Table(TableChange::CreateTable { table, .. }) => table
            .primary_key
            .iter()
            .filter(|_| keys_claim_index)
            .flat_map(|key| key.name.iter())
            .map(|n| n.raw())
            .chain(
                table
                    .unique
                    .keys()
                    .filter(|_| keys_claim_index)
                    .map(|n| n.raw()),
            )
            .chain(
                table
                    .indexes
                    .iter()
                    .filter(|(_, index)| !index.holds_expression())
                    .map(|(name, _)| name.raw()),
            )
            .collect(),
        _ => Vec::new(),
    }
}

/// Whether the resolver judges what this change binds against the names made
/// resolvable after it: a module, and a generated expression, wherever the
/// engine installs it.
#[allow(clippy::wildcard_enum_match_arm)]
fn is_judged(change: &Change) -> bool {
    match change {
        Change::Module(ModuleChange::CreateModule { .. })
        | Change::Module(ModuleChange::AlterModule { .. })
        | Change::Column(ColumnChange::AlterColumnExpression { .. }) => true,
        Change::Column(ColumnChange::AddColumn { column, .. }) => {
            matches!(column.value_source, ValueSource::Generated(_))
        }
        Change::Table(TableChange::CreateTable { table, .. }) => table
            .columns
            .values()
            .any(|c| matches!(c.value_source, ValueSource::Generated(_))),
        _ => false,
    }
}

/// What a domain's definition names: its default and checks, and the base type
/// as `types` says.
fn domain_texts(definition: &pbps_model::ManagedType, types: Types) -> Vec<&str> {
    match definition {
        pbps_model::ManagedType::Domain {
            base,
            default,
            checks,
            ..
        } => spelling(base, types)
            .into_iter()
            .chain(default.as_deref())
            .chain(checks.values().map(String::as_str))
            .collect(),
        pbps_model::ManagedType::Enum { .. } => Vec::new(),
    }
}

/// What the resolver's scratch reconstruction orders beyond the lexical and
/// structural constraints above, each measured on PostgreSQL 16 and 18
/// (DEC-2389.1), in an engine whose indexes share the namespace of tables:
///
/// - an index is a relation that a reader may name by an OID-alias literal
///   (`'app.ix'::regclass`), and the engine refuses the reader while the
///   index does not exist (SQLSTATE 42P01): an index that holds no
///   expression precedes every change whose text names it;
/// - an index that holds an expression or a predicate follows every module
///   and generated expression, and the modules it may call are what the
///   engine needs before it (SQLSTATE 42883 without them): what is judged
///   then counts the index among the names made resolvable after it;
/// - a partition's own default follows the default its parent sets on the
///   same column, because the parent's `SET DEFAULT` reaches every partition
///   and replaces the partition's own;
/// - a declared enum or domain precedes every change whose text names it,
///   a domain over it included (DEC-2407.1): the engine refuses a column,
///   routine or domain over a type that does not exist, and a type is
///   needed by nothing a bootstrap makes.
#[allow(clippy::wildcard_enum_match_arm)]
fn scratch_rules(
    cs: &ChangeSet,
    declared: &Schema,
    dialect: &(impl Dialect + ?Sized),
    guessed: bool,
    out: &mut Schedule,
) {
    let edge = |out: &mut Schedule, a, b| {
        if a != b {
            out.edge(a, b, Source::Lexical, OrderReason::Structural);
        }
    };
    // The edges of the rules that match a name in a text (DEC-2389.4).
    let guess = |out: &mut Schedule, a, b| {
        if guessed {
            if a != b {
                out.prefer(a, b, OrderReason::Structural);
            }
        } else {
            edge(out, a, b);
        }
    };
    // What each change reads, with the type spellings `types` says: a name in
    // a type position names a type, so the type rule reads them and the rule
    // for indexes, which are no type, does not (DEC-2389.4).
    let readers = |types: Types| -> Vec<(usize, Vec<std::borrow::Cow<'_, str>>)> {
        cs.changes
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let module = match &p.change {
                    Change::Module(ModuleChange::CreateModule { module, .. })
                    | Change::Module(ModuleChange::AlterModule { module, .. }) => {
                        Some(dialect.module_creation_text(module))
                    }
                    _ => None,
                };
                let domain = match &p.change {
                    Change::Type(TypeChange::CreateType { definition, .. }) => {
                        domain_texts(definition, types)
                    }
                    Change::TypeValue(TypeValueChange::AlterDomain { .. }) if is_part(p) => {
                        domains::texts(&p.change)
                    }
                    _ => Vec::new(),
                };
                // A configuration reads the dictionaries it maps, a thesaurus the one it names:
                // each is spelled as a name in its text (DEC-2728.2).
                let search = match &p.change {
                    Change::Search(SearchChange::CreateSearch { definition, .. }) => definition
                        .dictionaries()
                        .iter()
                        .map(|used| std::borrow::Cow::Owned(used.name.raw().to_string()))
                        .collect(),
                    _ => Vec::new(),
                };
                let all = gather(&p.change, types)
                    .into_iter()
                    .chain(domain)
                    .map(std::borrow::Cow::Borrowed)
                    .chain(module)
                    .chain(search)
                    .collect();
                (i, all)
            })
            .collect()
    };
    let type_readers = readers(reading_types(dialect, true));
    for (at, p) in cs.changes.iter().enumerate() {
        let Change::Type(TypeChange::CreateType { name, .. }) = &p.change else {
            continue;
        };
        for (reader, texts) in &type_readers {
            if texts
                .iter()
                .any(|t| dialect.generation_may_call(t, name.name()))
            {
                guess(out, at, *reader);
            }
        }
    }
    // A text search object precedes every change whose text names it. An expression names a
    // configuration or a dictionary by a string literal the engine resolves when the index,
    // generated column or routine is created (`'app.docs'::regconfig`), so the literal scan
    // that finds a function by `may_call` finds it too (DEC-2728.2, DEC-1364.1).
    for (at, p) in cs.changes.iter().enumerate() {
        let Change::Search(SearchChange::CreateSearch { name, .. }) = &p.change else {
            continue;
        };
        for (reader, texts) in &type_readers {
            if texts
                .iter()
                .any(|t| dialect.generation_may_call(t, name.name.name()))
            {
                guess(out, at, *reader);
            }
        }
    }
    if dialect.indexes_share_namespace_with_tables() {
        let keys_claim_index = dialect.keys_claim_index_name();
        let name_readers = readers(if guessed { Types::Omit } else { Types::All });
        for (at, p) in cs.changes.iter().enumerate() {
            for name in early_index_names(&p.change, keys_claim_index) {
                for (reader, texts) in &name_readers {
                    if texts.iter().any(|t| dialect.generation_may_call(t, name)) {
                        guess(out, at, *reader);
                    }
                }
            }
            if matches!(&p.change, Change::Index(IndexChange::AddIndex { index, .. }) if index.holds_expression())
            {
                for (judged, q) in cs.changes.iter().enumerate() {
                    if is_judged(&q.change) {
                        guess(out, judged, at);
                    }
                }
            }
        }
    }
    for (at, p) in cs.changes.iter().enumerate() {
        let Change::Column(ColumnChange::AlterColumnDefault { column, .. }) = &p.change else {
            continue;
        };
        let mut table = &column.table;
        let mut seen = BTreeSet::new();
        while let Some(of) = declared
            .tables
            .get(table)
            .and_then(|t| t.partition_of.as_ref())
            && seen.insert(table)
        {
            for (parent, q) in cs.changes.iter().enumerate() {
                if matches!(&q.change, Change::Column(ColumnChange::AlterColumnDefault { column: c, .. })
                    if c.table == of.parent && c.name == column.name)
                {
                    edge(out, parent, at);
                }
            }
            table = &of.parent;
        }
    }
}

/// The generated schedule consumes and returns only an owned intermediate.
pub fn settle(
    plan: &mut super::PlanningPlan,
    declared: &Schema,
    deps: &ModuleDeps,
    dialect: &(impl Dialect + ?Sized),
) -> Result<(), String> {
    let mut edges = plan_constraints(plan, declared, deps, dialect, false);
    edges.extend(plan.annotation_edges()?);
    if edges.is_empty() {
        return Ok(());
    }
    let mut schedule = Schedule::new(plan.changes.len());
    for c in edges {
        schedule.edge(c.before, c.after, c.source, c.reason);
    }
    let settled = schedule
        .settle(plan.clone())
        .map_err(|r| r.describe(plan))?;
    *plan = settled.changes;
    Ok(())
}

#[cfg(test)]
#[path = "generated_tests.rs"]
mod tests;
