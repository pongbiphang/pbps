//! Lowering: an operation becomes its statements, with what the emitter
//! already knows about running them (#1776 slice S1a, DEC-1961.1).
//!
//! Certified input is grouped without changing the emitter's statements or
//! execution metadata. A second copy of the emitter's rules would drift from
//! the first, so private probes return observations and lowering retains the
//! real emitter's complete groups, original IDs and sources.

#[cfg(test)]
use pbps_model::Strategy;
use pbps_model::TableName;
use pbps_model::operation::OperationId;
#[cfg(test)]
use pbps_model::operation::{Operation, Operations};

#[cfg(test)]
use crate::Dialect;
use crate::{DialectError, PlanDialect, Released, Statement};

/// Whether a statement can run inside the plan's transaction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transaction {
    Inside,
    /// It cannot ([`Statement::transactional`]): an ordinary plan carrying
    /// one is refused before it runs (SPEC §7.5).
    Outside,
}

/// Whether a statement may share a batch with its neighbours.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Batch {
    Shared,
    /// Sent alone ([`Statement::own_batch`]).
    Own,
}

/// How a statement has to be run: two requirements, not one. A batch of its
/// own does not mean outside the transaction. PostgreSQL's concurrent index
/// build needs both, and several SQL Server statements need their own batch
/// inside the transaction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Execution {
    pub transaction: Transaction,
    pub batch: Batch,
}

impl Execution {
    /// What the emitter wrote on the statement.
    pub fn of(statement: &Statement) -> Self {
        Self {
            transaction: if statement.transactional {
                Transaction::Inside
            } else {
                Transaction::Outside
            },
            batch: if statement.own_batch {
                Batch::Own
            } else {
                Batch::Shared
            },
        }
    }
}

/// One statement of a lowered operation, with the operation it came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Step<'a> {
    pub operation: OperationId,
    pub statement: &'a Statement,
    pub execution: Execution,
}

/// An operation's statements, in the order the emitter wrote them.
///
/// One `Lowered` is one indivisible group: its statements run in this order
/// with no other operation's between them. A scheduler places operations,
/// never statements. Deployment preserves the certified sequence (#1776).
/// PG scratch alone may trial whole groups through order's branded program
/// (DEC-2465.1); the group is never a range a caller could split.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lowered {
    operation: OperationId,
    origin: pbps_model::operation::Origin,
    statements: Vec<Statement>,
}

impl Lowered {
    pub fn operation(&self) -> OperationId {
        self.operation
    }

    pub fn origin(&self) -> &pbps_model::operation::Origin {
        &self.origin
    }

    pub fn statements(&self) -> &[Statement] {
        &self.statements
    }

    pub fn into_statements(self) -> Vec<Statement> {
        self.statements
    }

    /// Each statement with its operation and its execution requirements.
    pub fn steps(&self) -> impl Iterator<Item = Step<'_>> {
        self.statements.iter().map(|statement| Step {
            operation: self.operation,
            statement,
            execution: Execution::of(statement),
        })
    }

    /// The names a table holds between two statements of this operation:
    /// one a statement renames it to and a later one renames it away from,
    /// which is in neither the baseline nor the plan ([`Statement::renames`]).
    pub fn intermediate_tables(&self) -> Vec<&TableName> {
        intermediate(self.statements.iter().map(|s| s.renames.as_slice()))
    }

    /// The same for a role ([`Statement::role_renames`]).
    pub fn intermediate_roles(&self) -> Vec<&pbps_model::RoleName> {
        intermediate(self.statements.iter().map(|s| s.role_renames.as_slice()))
    }

    /// What each statement drops, by its position in the operation
    /// ([`Statement::releases`]).
    pub fn releases(&self) -> impl Iterator<Item = (usize, &Released)> {
        self.statements
            .iter()
            .enumerate()
            .flat_map(|(i, s)| s.releases.iter().map(move |r| (i, r)))
    }
}

/// Every name a rename leads to that a later rename leads away from, in
/// order.
fn intermediate<'s, A: PartialEq + 's>(renames: impl Iterator<Item = &'s [(A, A)]>) -> Vec<&'s A> {
    let all: Vec<&(A, A)> = renames.flatten().collect();
    all.iter()
        .enumerate()
        .filter(|(i, (_, to))| all[i + 1..].iter().any(|(from, _)| from == to))
        .map(|(_, (_, to))| to)
        .collect()
}

/// An observation of private emitter output, without an execution authority.
pub fn intermediate_tables(statements: &[Statement]) -> Vec<TableName> {
    intermediate(statements.iter().map(|s| s.renames.as_slice()))
        .into_iter()
        .cloned()
        .collect()
}

/// The statements of one operation, as the dialect emits its change under
/// `strategy`.
#[cfg(test)]
fn frozen_lower(
    operation: &Operation,
    strategy: Strategy,
    dialect: &tests::Parking,
) -> Result<Lowered, DialectError> {
    Ok(Lowered {
        operation: operation.id(),
        origin: operation.origin().clone(),
        statements: dialect.frozen_emit(operation.change(), strategy)?,
    })
}

/// Every operation lowered in order, each under the strategy its own planned
/// change carries.
#[cfg(test)]
fn frozen_lower_all(
    operations: &Operations,
    dialect: &tests::Parking,
) -> Result<Vec<Lowered>, DialectError> {
    operations
        .iter()
        .map(|op| frozen_lower(op, op.planned().strategy, dialect))
        .collect()
}

/// A plan-local emission function. It returns SQL observations; only lowering
/// can retain the emitter brand and operation identities as execution authority.
pub type Emission<'a> = Box<dyn Fn(usize) -> Result<Vec<Statement>, DialectError> + 'a>;

/// A pure emitter whose associated input is selected by its implementation.
/// The resulting collection is branded by this emitter, so a caller-defined
/// emitter or scratch engine cannot manufacture a real engine's lowered plan.
pub trait Lowering: Sized {
    type Input: crate::PlanPayload + ?Sized;
    /// Prepare once for a whole lowering, including zero-statement groups.
    fn prepare_emission<'a>(&'a self, input: &'a Self::Input) -> Emission<'a> {
        Box::new(move |position| self.emit_position(input, position))
    }
    fn emit_position(
        &self,
        input: &Self::Input,
        position: usize,
    ) -> Result<Vec<Statement>, DialectError>;
}
impl<D: PlanDialect> Lowering for D
where
    D::Plan: crate::PlanPayload,
{
    type Input = D::Plan;
    fn prepare_emission<'a>(&'a self, input: &'a Self::Input) -> Emission<'a> {
        PlanDialect::prepare_emission(self, input, crate::PlanPayload::mode(input))
    }
    fn emit_position(
        &self,
        input: &Self::Input,
        position: usize,
    ) -> Result<Vec<Statement>, DialectError> {
        Lowering::prepare_emission(self, input)(position)
    }
}

/// Immutable operation groups and their statement sequence, branded by the
/// actual emitter. Construction requires a concrete emitter: a trait object
/// cannot erase the engine brand. There is no public constructor, raw conversion or mutable
/// view. Cloning a read-only observation cannot replace this authority.
///
/// ```compile_fail
/// fn edit<E: ?Sized>(plan: &mut pbps_dialect::lower::LoweredPlan<E>) {
///     plan.reverse();
/// }
/// ```
/// ```compile_fail
/// fn forge<E: ?Sized>() -> pbps_dialect::lower::LoweredPlan<E> {
///     pbps_dialect::lower::LoweredPlan::default()
/// }
/// ```
#[derive(Debug)]
pub struct LoweredPlan<E: ?Sized> {
    groups: Vec<Lowered>,
    statements: Vec<Statement>,
    emitter: std::marker::PhantomData<fn(&E) -> &E>,
}
impl<E: ?Sized> Clone for LoweredPlan<E> {
    fn clone(&self) -> Self {
        Self {
            groups: self.groups.clone(),
            statements: self.statements.clone(),
            emitter: std::marker::PhantomData,
        }
    }
}
impl<E: ?Sized> std::ops::Deref for LoweredPlan<E> {
    type Target = [Statement];
    fn deref(&self) -> &[Statement] {
        &self.statements
    }
}
impl<'a, E: ?Sized> IntoIterator for &'a LoweredPlan<E> {
    type Item = &'a Statement;
    type IntoIter = std::slice::Iter<'a, Statement>;
    fn into_iter(self) -> Self::IntoIter {
        self.statements.iter()
    }
}
impl<E: ?Sized> LoweredPlan<E> {
    pub fn statements(&self) -> &[Statement] {
        &self.statements
    }
    pub fn groups(&self) -> &[Lowered] {
        &self.groups
    }
}

/// One position of the associated certified input, preserving its original
/// operation ID, source and indivisible statement group.
pub fn lower<E: Lowering>(
    plan: &E::Input,
    position: usize,
    emitter: &E,
) -> Result<Lowered, DialectError> {
    let operations = crate::PlanPayload::operations(plan);
    let operation = &operations.as_slice()[position];
    Ok(Lowered {
        operation: operation.id(),
        origin: operation.origin().clone(),
        statements: emitter.prepare_emission(plan)(position)?,
    })
}

/// The whole associated input lowered in order. Every operation, including a
/// zero-statement operation, retains its group and original source mapping.
/// A caller cannot replace the mode bound to that input:
///
/// ```compile_fail
/// fn override_mode<E: pbps_dialect::lower::Lowering>(plan: &E::Input, emitter: &E) {
///     let _ = pbps_dialect::lower::lower_all(
///         plan, emitter, pbps_model::PlanMode::Staged,
///     );
/// }
/// ```
pub fn lower_all<E: Lowering>(
    plan: &E::Input,
    emitter: &E,
) -> Result<LoweredPlan<E>, DialectError> {
    let operations = crate::PlanPayload::operations(plan);
    let mut groups = Vec::with_capacity(operations.len());
    let mut statements = Vec::new();
    let emit = emitter.prepare_emission(plan);
    for (position, operation) in operations.iter().enumerate() {
        let group = Lowered {
            operation: operation.id(),
            origin: operation.origin().clone(),
            statements: emit(position)?,
        };
        statements.extend(group.statements.iter().cloned());
        groups.push(group);
    }
    Ok(LoweredPlan {
        groups,
        statements,
        emitter: std::marker::PhantomData,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MinimalDialect;
    use pbps_model::ModuleChange;
    use pbps_model::RoleChange;
    use pbps_model::TableChange;
    use pbps_model::operation::ModuleEdits;
    use pbps_model::{Change, PlannedChange};

    /// A dialect whose renames go through a parking name, as both engines'
    /// cross-schema moves do, and whose role rename does the same.
    pub(super) struct Parking;

    impl Dialect for Parking {
        fn name(&self) -> &'static str {
            "parking"
        }
        // A fixture: every change it has no shape for writes one plain
        // statement, which is all these tests read.
        #[allow(clippy::wildcard_enum_match_arm)]
        fn intermediate_tables(
            &self,
            change: &Change,
            strategy: Strategy,
        ) -> Result<Vec<TableName>, DialectError> {
            Ok(super::intermediate_tables(
                &self.frozen_emit(change, strategy)?,
            ))
        }

        fn probe_framing(&self) -> Option<crate::TransactionFraming> {
            None
        }

        crate::answers_of!(
            MinimalDialect =>
            normalize_type, type_change_risk, fold_ident, quote_ident, lexicon, validate_table,
            transaction_framing, implied_grants, retype_dependents, enum_rebuild_dependents,
            recollate_dependents, nullability_dependents, foreign_key_types_compatible,
            holds_descriptions, records_conversions, type_change_needs_using,
            collation_change_risk, generated_table_parts, creation_inline,
            scratch_text_edges_are_guesses, generation_column_names, generation_table_name_only,
            validate_module, trigger_table_is_in_text, shares_namespace_with_tables,
            trigger_names_are_database_wide, overloads, relations_have_row_types,
            indexes_share_namespace_with_tables, constraints_share_namespace_with_tables,
            keys_claim_index_name, generated_constraint_names, implicit_relation_names,
            unnamed_primary_key_name, identity_sequence_name, companion_type_names,
            declares_a_constraint, clones_to_partitions, implicit_relation_fallbacks,
            bare_name_rank, rebound_modules, schema_bound_teardown, stale_names,
            ungates_a_restated_trigger, manages_roles, changes_numbering,
            refuses_dropping_last_column, rebuilds_modules, alters_modules_in_place,
            rebuilds_tables, needs_table_rebuild, rebuild_performs, rebuild_heads, table_rebuild_refusals,
            has_extensions, manages_row_security, puts_checks_back_unvalidated,
            has_cross_database_dependencies, names_relations_in_literals, filter_binds_expression,
            compares_names_exactly, engine_effects, expression_reads, symbolic_effects,
            symbolic_facts, creates_public_executable_routines, validate_role, validate_partition,
            intermediate_types, preflight, partition_meetings, batch_separator, session_pins,
            reads_back_at_default, declaration_notes, deprecated_types,
        );
    }

    impl Parking {
        #[allow(clippy::wildcard_enum_match_arm)]
        pub(super) fn frozen_emit(
            &self,
            change: &Change,
            strategy: Strategy,
        ) -> Result<Vec<Statement>, DialectError> {
            Ok(match change {
                Change::Table(TableChange::RenameTable { from, to, .. }) => {
                    let parked = TableName::new(&to.schema, &from.name);
                    vec![
                        Statement::new("MOVE").renaming(from.clone(), parked.clone()),
                        Statement::new("RENAME")
                            .own_batch()
                            .renaming(parked, to.clone()),
                    ]
                }
                Change::Role(RoleChange::RenameRole { from, to, .. }) => vec![
                    Statement::new("PARK ROLE").renaming_role(from.clone(), "parked"),
                    Statement::new("NAME ROLE").renaming_role("parked", to.clone()),
                ],
                Change::Module(ModuleChange::DropModule { id, .. }) => vec![
                    Statement::new("DROP")
                        .non_transactional()
                        .releasing(Released::Module(id.clone())),
                ],
                // Whatever else: run outside the transaction only when told
                // to build online, which is the strategy's whole effect.
                _ if strategy.online => vec![Statement::new("ONLINE").non_transactional()],
                _ => vec![Statement::new("OTHER")],
            })
        }
    }

    fn t(s: &str) -> TableName {
        s.parse().unwrap()
    }

    #[test]
    fn a_two_step_rename_shows_the_name_it_parks_the_table_under() {
        let rename = |from: &str, to: &str| {
            PlannedChange::new(Change::Table(TableChange::RenameTable {
                uid: "t_aaaaaa".parse().unwrap(),
                from: t(from),
                to: t(to),
                defaults: vec![],
            }))
        };
        let ops = Operations::of_plan(
            &[rename("app.a", "dst.b"), rename("app.c", "app.d")],
            ModuleEdits::InPlace,
        );
        let lowered = frozen_lower_all(&ops, &Parking).unwrap();
        assert_eq!(lowered[0].intermediate_tables(), [&t("dst.a")]);
        // The renames' endpoints are not intermediate: the source and the
        // target are the baseline's and the plan's.
        assert!(!lowered[0].intermediate_tables().contains(&&t("dst.b")));
        // Within one operation only: the second rename's parking name is
        // its own, and its first name is nobody's intermediate.
        assert_eq!(lowered[1].intermediate_tables(), [&t("app.c")]);
        let role = Operations::of_plan(
            &[PlannedChange::new(Change::Role(RoleChange::RenameRole {
                uid: "r_aaaaaa".parse().unwrap(),
                from: "old".into(),
                to: "new".into(),
            }))],
            ModuleEdits::InPlace,
        );
        let role = frozen_lower_all(&role, &Parking).unwrap();
        assert_eq!(
            role[0].intermediate_roles(),
            [&pbps_model::RoleName::from("parked")]
        );
    }

    #[test]
    fn each_statement_carries_its_operation_and_the_emitters_two_requirements() {
        let id: pbps_model::ModuleId = "app.v".parse().unwrap();
        let mut online = PlannedChange::new(Change::Role(RoleChange::CreateRole {
            uid: "r_bbbbbb".parse().unwrap(),
            name: "x".into(),
        }));
        online.strategy = Strategy {
            online: true,
            ..Default::default()
        };
        let ops = Operations::of_plan(
            &[
                PlannedChange::new(Change::Table(TableChange::RenameTable {
                    uid: "t_aaaaaa".parse().unwrap(),
                    from: t("app.a"),
                    to: t("dst.b"),
                    defaults: vec![],
                })),
                PlannedChange::new(Change::Module(ModuleChange::DropModule {
                    id: id.clone(),
                    kind: pbps_model::ModuleKind::View,
                })),
                online,
            ],
            ModuleEdits::InPlace,
        );
        let lowered = frozen_lower_all(&ops, &Parking).unwrap();
        let steps: Vec<(String, Execution)> = lowered
            .iter()
            .flat_map(Lowered::steps)
            .map(|s| (s.operation.to_string(), s.execution))
            .collect();
        let inside = |batch| Execution {
            transaction: Transaction::Inside,
            batch,
        };
        let outside = |batch| Execution {
            transaction: Transaction::Outside,
            batch,
        };
        assert_eq!(
            steps,
            [
                ("0.0".to_owned(), inside(Batch::Shared)),
                ("0.0".to_owned(), inside(Batch::Own)),
                ("1.0".to_owned(), outside(Batch::Shared)),
                // The strategy the planned change carries reaches the
                // emitter: the same change without it is transactional.
                ("2.0".to_owned(), outside(Batch::Shared)),
            ]
        );
        assert_eq!(
            lowered[1].releases().collect::<Vec<_>>(),
            [(0, &Released::Module(id))]
        );
        assert_eq!(
            frozen_lower(&ops.as_slice()[2], Strategy::default(), &Parking)
                .unwrap()
                .steps()
                .map(|s| s.execution)
                .collect::<Vec<_>>(),
            [inside(Batch::Shared)]
        );
    }
}
