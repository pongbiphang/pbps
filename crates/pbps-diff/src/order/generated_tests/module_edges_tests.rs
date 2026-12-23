//! The edges between modules are one value of a pass, built at most once and
//! only when a change reads them (DEC-3557.5).
use super::super::*;
use pbps_model::object_ref::{ObjectRef, Root, Selector};
use pbps_model::{Column, Generated, Table};
use std::collections::BTreeSet;

/// The minimal dialect, except that a new table's split is made of one part per
/// function it was told of, and one more when the whole table must exist: what
/// the split reads of the pass is then visible in its answer.
struct Splits;
impl Dialect for Splits {
    fn name(&self) -> &'static str {
        "splits"
    }
    fn puts_checks_back_unvalidated(&self) -> bool {
        false
    }
    fn alters_modules_in_place(&self, _kind: ModuleKind) -> bool {
        false
    }
    fn probe_framing(&self) -> Option<pbps_dialect::TransactionFraming> {
        None
    }
    fn generated_table_parts(
        &self,
        change: &Change,
        _ids: &IdsFile,
        functions: &[ModuleId],
        needs_complete_shape: bool,
    ) -> Result<Option<Vec<Change>>, pbps_dialect::DialectError> {
        let mut parts: Vec<Change> = functions.iter().map(|_| change.clone()).collect();
        if needs_complete_shape {
            parts.push(change.clone());
        }
        Ok(Some(parts))
    }

    pbps_dialect::answers_of!(
        pbps_dialect::MinimalDialect =>
        normalize_type, type_change_risk, fold_ident, quote_ident, lexicon, validate_table,
        intermediate_tables, transaction_framing, implied_grants, retype_dependents,
        enum_rebuild_dependents, recollate_dependents, nullability_dependents,
        foreign_key_types_compatible, holds_descriptions, records_conversions,
        type_change_needs_using, collation_change_risk, creation_inline,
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

fn counters() -> (usize, usize) {
    (
        INFERENCES.with(std::cell::Cell::get),
        PAIR_QUESTIONS.with(std::cell::Cell::get),
    )
}

fn table(i: usize, generated: Option<&str>) -> PlannedChange {
    let mut table = Table::default();
    table.columns.insert(
        "id".into(),
        Column::new("integer".parse().unwrap()).not_null(),
    );
    if let Some(expression) = generated {
        let mut column = Column::new("integer".parse().unwrap());
        column.value_source = ValueSource::Generated(Generated {
            expression: expression.into(),
            stored: true,
        });
        table.columns.insert("g".into(), column);
    }
    PlannedChange::new(Change::Table(TableChange::CreateTable {
        uid: format!("t_{:06}", 900_000 + i).parse().unwrap(),
        name: TableName::new("app", format!("t{i}")),
        table: Box::new(table),
        beside_default: None,
        moves_at_most: None,
    }))
}

fn module(id: &str, kind: ModuleKind, definition: String) -> PlannedChange {
    PlannedChange::new(Change::Module(ModuleChange::CreateModule {
        id: id.parse().unwrap(),
        module: Box::new(Module {
            kind,
            definition,
            description: None,
            options: Default::default(),
        }),
    }))
}

/// A function that calls function `calls` when it is given one.
fn function(i: usize, calls: Option<usize>) -> PlannedChange {
    let body = calls.map_or("SELECT 1".to_owned(), |j| format!("SELECT app.f{j}() + 1"));
    module(
        &format!("app.f{i}()"),
        ModuleKind::Function,
        format!("() RETURNS integer LANGUAGE sql AS $$ {body} $$"),
    )
}

fn trigger(i: usize) -> PlannedChange {
    module(
        &format!("app.t{i}.tr{i}"),
        ModuleKind::Trigger,
        format!("BEFORE INSERT ON app.t{i} FOR EACH ROW EXECUTE FUNCTION app.f{i}()"),
    )
}

/// `n` new tables, each with a trigger and the function it calls. The first `k`
/// tables have a generated column that names their own function.
fn project(n: usize, k: usize) -> Vec<PlannedChange> {
    let mut changes = Vec::new();
    for i in 0..n {
        let generated = format!("app.f{i}()");
        changes.push(table(i, (i < k).then_some(generated.as_str())));
        changes.push(function(i, i.checked_sub(1)));
        changes.push(trigger(i));
    }
    changes
}

/// What `expand_in` does, over the changes of one pass: every change asks the
/// one pass for its parts.
fn expand(changes: &[PlannedChange], deps: &ModuleDeps) -> Vec<Option<Vec<PlannedChange>>> {
    let pass = ModulePass::new(changes, deps, &Splits, false);
    changes
        .iter()
        .map(|p| parts_of(p, &IdsFile::default(), &pass).unwrap())
        .collect()
}

#[test]
fn tables_with_no_generated_column_never_build_the_edges() {
    let changes = project(40, 0);
    let before = counters();
    expand(&changes, &ModuleDeps::default());
    assert_eq!(counters(), before, "no table reaches a module");
}

#[test]
fn the_edges_are_built_once_whether_one_table_reaches_a_module_or_all_of_them_do() {
    let mut seen = Vec::new();
    for k in [1, 5, 40] {
        let changes = project(40, k);
        let before = counters();
        expand(&changes, &ModuleDeps::default());
        let after = counters();
        assert_eq!(after.0 - before.0, 1, "k = {k}: one build for the pass");
        seen.push(after.1 - before.1);
    }
    // The pairs asked are the one build's, not k builds'.
    assert!(seen.windows(2).all(|w| w[0] == w[1]), "{seen:?}");
    assert!(seen[0] > 0 && seen[0] <= 120 * 120, "{seen:?}");
}

#[test]
fn a_prerequisite_that_reaches_a_module_builds_the_edges_and_a_plain_table_does_not() {
    let changes = project(10, 0);
    let deps = ModuleDeps::default();
    let reference = ObjectRef {
        root: Root::Module("app.f3()".parse().unwrap()),
        part: Selector::Whole,
    };
    let prerequisites = super::super::super::annotations::Creation {
        references: [reference.clone()].into(),
        ..Default::default()
    };
    let pass = ModulePass::new(&changes, &deps, &Splits, false);
    let before = counters();
    // Another table with no prerequisite asks nothing of the edges.
    parts_in(
        &changes[3],
        &IdsFile::default(),
        &pass,
        &BTreeSet::new(),
        &Default::default(),
    )
    .unwrap();
    assert_eq!(counters(), before);
    // The table whose prerequisite is the function reaches it, and so its callees.
    let parts = parts_in(
        &changes[0],
        &IdsFile::default(),
        &pass,
        &BTreeSet::new(),
        &prerequisites,
    )
    .unwrap()
    .unwrap();
    assert_eq!(counters().0 - before.0, 1);
    // Twice again: still one build.
    parts_in(
        &changes[0],
        &IdsFile::default(),
        &pass,
        &BTreeSet::new(),
        &prerequisites,
    )
    .unwrap();
    assert_eq!(counters().0 - before.0, 1);
    // The reader flag is what the walk found: the same parts as a pass of its own.
    let alone = ModulePass::new(&changes, &deps, &Splits, false);
    let again = parts_in(
        &changes[0],
        &IdsFile::default(),
        &alone,
        &BTreeSet::new(),
        &prerequisites,
    )
    .unwrap()
    .unwrap();
    assert_eq!(parts, again);
}

#[test]
fn the_shared_pass_gives_each_change_what_a_pass_of_its_own_gave() {
    // A generated column naming a function that calls another, a trigger, and a
    // declared `depends_on` that no text states.
    let changes = project(12, 4);
    let mut deps = ModuleDeps::default();
    deps.insert(
        "app.f7()".parse().unwrap(),
        ["app.f2()".parse().unwrap()].into(),
    );
    let shared = expand(&changes, &deps);
    for (at, p) in changes.iter().enumerate() {
        let alone = ModulePass::new(&changes, &deps, &Splits, false);
        assert_eq!(
            shared[at],
            parts_of(p, &IdsFile::default(), &alone).unwrap(),
            "change {at}"
        );
    }
    // The tables that name a function are split, the others are not read at all.
    assert!(shared[0].is_some());
}

#[test]
fn the_edges_of_the_pass_are_the_edges_of_the_eager_function_in_its_order() {
    let changes = project(12, 4);
    let mut deps = ModuleDeps::default();
    deps.insert(
        "app.f7()".parse().unwrap(),
        ["app.f2()".parse().unwrap()].into(),
    );
    let pass = ModulePass::new(&changes, &deps, &Splits, false);
    let eager = module_dependencies(pass.modules(), &deps, &Splits, false);
    assert!(
        eager.iter().any(|e| e.2),
        "a declared edge is in the fixture"
    );
    assert!(
        eager.iter().any(|e| !e.2),
        "a guessed edge is in the fixture"
    );
    let mut expected: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for (provider, consumer, _) in &eager {
        expected.entry(*consumer).or_default().push(*provider);
    }
    for (at, _, _) in pass.modules() {
        assert_eq!(
            pass.providers(*at),
            expected.get(at).map_or(&[][..], Vec::as_slice),
            "module at {at}"
        );
    }
    // Without the inference the edges are the declared ones, in the same order.
    let declared: Vec<_> = eager.iter().copied().filter(|e| e.2).collect();
    assert_eq!(
        module_edges(pass.modules(), &deps, &Splits, false, false),
        declared
    );
    assert_eq!(
        module_edges(pass.modules(), &deps, &Splits, false, true),
        eager
    );
}

#[test]
fn the_constraints_build_the_guessed_edges_only_when_a_constraint_wants_them() {
    let changes = project(30, 0);
    let cs = ChangeSet { changes };
    let before = counters();
    let none = BTreeSet::new();
    constraints_in(
        &cs,
        &Schema::default(),
        &ModuleDeps::default(),
        &Splits,
        false,
        false,
        &none,
    );
    assert_eq!(
        counters(),
        before,
        "no table constraint: no inference, no question"
    );
}

/// [`Splits`], but whose text rules are a word's presence, with a counter on each
/// exact question and on each text read, so what the sets of names skip is
/// visible. With `sieve` off it keeps the default "every name may be there".
struct Counted {
    sieve: bool,
    exact: std::cell::Cell<usize>,
    read: std::cell::Cell<usize>,
}

impl Counted {
    fn new(sieve: bool) -> Self {
        Self {
            sieve,
            exact: Default::default(),
            read: Default::default(),
        }
    }
}

fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !c.is_alphanumeric() && c != '_')
}

struct Words(BTreeSet<String>);
impl pbps_dialect::TextNames for Words {
    fn may_call(&self, name: &str) -> bool {
        self.0.contains(name)
    }
    fn may_name_table(&self, table: &TableName) -> bool {
        self.0.contains(&table.name)
    }
}

impl Dialect for Counted {
    fn name(&self) -> &'static str {
        "counted"
    }
    fn puts_checks_back_unvalidated(&self) -> bool {
        false
    }
    fn alters_modules_in_place(&self, _kind: ModuleKind) -> bool {
        false
    }
    fn probe_framing(&self) -> Option<pbps_dialect::TransactionFraming> {
        None
    }
    fn generated_table_parts(
        &self,
        change: &Change,
        ids: &IdsFile,
        functions: &[ModuleId],
        needs_complete_shape: bool,
    ) -> Result<Option<Vec<Change>>, pbps_dialect::DialectError> {
        Splits.generated_table_parts(change, ids, functions, needs_complete_shape)
    }
    fn generation_may_call(&self, text: &str, name: &str) -> bool {
        self.exact.set(self.exact.get() + 1);
        words(text).any(|w| w == name)
    }
    fn generation_names_of(&self, text: &str) -> Box<dyn pbps_dialect::TextNames> {
        self.read.set(self.read.get() + 1);
        if self.sieve {
            Box::new(Words(words(text).map(str::to_owned).collect()))
        } else {
            Box::new(pbps_dialect::AnyNames)
        }
    }

    pbps_dialect::answers_of!(
        pbps_dialect::MinimalDialect =>
        normalize_type, type_change_risk, fold_ident, quote_ident, lexicon, validate_table,
        intermediate_tables, transaction_framing, implied_grants, retype_dependents,
        enum_rebuild_dependents, recollate_dependents, nullability_dependents,
        foreign_key_types_compatible, holds_descriptions, records_conversions,
        type_change_needs_using, collation_change_risk, creation_inline,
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

#[test]
fn the_guessed_edges_read_each_text_once_and_ask_the_exact_question_of_the_names_it_holds() {
    let changes = project(40, 0);
    let modules = modules(&changes);
    let (open, sieved) = (Counted::new(false), Counted::new(true));
    let mut every = Vec::new();
    infer_module_dependencies(&modules, &open, false, &mut every);
    let mut some = Vec::new();
    infer_module_dependencies(&modules, &sieved, false, &mut some);
    let pairs = modules.len() * (modules.len() - 1);
    // The same edges, in the same order: the sets of names change no answer.
    assert_eq!(some, every);
    assert!(!some.is_empty());
    // Without the sets every pair is asked the exact question (the scan #3623
    // measured); with them only the pairs whose text holds the name are.
    assert!(open.exact.get() > pairs / 2, "{}", open.exact.get());
    assert_eq!(sieved.exact.get(), sieved_exact_expected(&modules));
    assert!(sieved.exact.get() * 10 < open.exact.get());
    // Each text is read once however many names it is asked about.
    assert_eq!(sieved.read.get(), modules.len());
}

/// The pairs whose text holds the other module's name as a word, counted by hand.
fn sieved_exact_expected(modules: &[ModuleStep<'_>]) -> usize {
    let mut asked = 0;
    for (i, _, module) in modules {
        for (j, provider, _) in modules {
            if i != j
                && provider.name() != modules.iter().find(|m| m.0 == *i).unwrap().1.name()
                && words(&module.definition).any(|w| w == provider.name())
            {
                asked += 1;
            }
        }
    }
    asked
}
