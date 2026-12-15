//! PostgreSQL's positions of a connected plan.
//!
//! The bodies are the `Driver::Postgres` arms of the functions of
//! [`super::super`] that the pipeline used to call one by one. Those functions
//! keep their other callers (bootstrap, apply, the pins) and reach these bodies
//! through the free functions here, so each body is written once.

use super::*;

/// What PostgreSQL carries from one position of a plan to a later one.
#[derive(Default)]
pub(crate) struct PlanState {
    /// What the name read of the planning transaction found (#951), which the
    /// schedule may undo by planning the revision afresh: ordered and checked
    /// again over the same reads once it has run (#1767).
    name_facts: Option<NameFacts>,
    membership: Option<MembershipRead>,
    /// The verifier of a table rebuild the schedule expanded, run once every
    /// pass that orders the plan has (#1954).
    rebuild_verification: Option<RebuildVerification>,
    /// The one admission rule of every site that runs code the plan holds
    /// (DEC-2563.2): the routines the sites vet are admitted into it, and the
    /// plan shows and pins them when it seals.
    admission: RoutineAdmission,
}

impl AsRef<RoutineAdmission> for PlanState {
    fn as_ref(&self) -> &RoutineAdmission {
        &self.admission
    }
}

impl AsMut<RoutineAdmission> for PlanState {
    fn as_mut(&mut self) -> &mut RoutineAdmission {
        &mut self.admission
    }
}

/// The planner's half of #314: reads what depends on every module this plan
/// drops and puts each dependent on the right side of that drop, in the plan
/// the approver sees (`dependents::weave`, which the schedule runs over the
/// dependents just read, ahead of the passes that read no catalog,
/// DEC-1955.1). Called inside the planning transaction, before
/// the module replacement check, so that a view the plan now drops and
/// recreates is held to the same bar as one the declarations edit.
///
/// It is where a connected plan is scheduled, on either engine: SQL Server
/// supplies the DEFAULT and CHECK holders of a function the plan changes or
/// drops (DEC-2563.14), along with the members
/// of the roles it drops, `role_members`, which the caller read when needed.
///
/// `rediff` plans the same revision again with the given unchanged modules
/// rebuilt (`pbps_diff::diff_rebuilding`): a module dependent the plan does
/// not touch has to be rebuilt around the module under it, and a rebuild is
/// its grants and its `PUBLIC` execute as well as its two statements, which
/// only the differ's own passes write.
// The eighth argument is the role members the caller read: the schedule
// takes every fact in one call (#1955).
#[allow(clippy::too_many_arguments)]
pub(crate) async fn account_for_module_dependents<
    S: pbps_diff::order::RouteState<D>,
    D: crate::emission::Engine,
>(
    conn: &mut Conn,
    mut changes: PlanningPlan<S>,
    declared: &pbps_model::Schema,
    sources: crate::dependents::Sources<'_>,
    deps: &pbps_model::object_ref::Annotations,
    role_members: Option<&crate::dependents::schedule::RoleMembers>,
    dialect: &D,
    rediff: &dyn Fn(&BTreeSet<pbps_model::ModuleId>) -> anyhow::Result<PlanningPlan<S>>,
) -> anyhow::Result<(PlanningPlan<S::Output>, ConnectedCheck, MembershipRead)> {
    let (declarations, read) = defaults::scheduled_inputs(declared, sources, deps, role_members);
    // Version is observed once, before the pure expansion. Ordinary CLI
    // planning has no extra write-path schemas (DEC-1503.1).
    let version = pbps_pg::roles::server_version_num(conn).await?;
    let pg = dialect.with_planning_version(version);
    let dialect = &pg;
    let mut found = module_dependents(conn, &changes).await?;
    // Planned again until nothing more has to come down: a module replaced in
    // place that turns out to stand on a module the plan drops is rebuilt
    // with it (#3438), and what stands on that one in turn is then read.
    let mut also = BTreeSet::new();
    loop {
        let mut more = crate::dependents::untouched_module_dependents(&changes, &found, declared);
        more.extend(replaced_holders(&changes, &found));
        if more.is_subset(&also) {
            break;
        }
        also.extend(more);
        changes = rediff(&also)?;
        found = module_dependents(conn, &changes).await?;
    }
    // Every reordering pass, in one place (#1955): `weave` over what the
    // catalog just said depends on the modules this plan drops, then the
    // passes that read nothing.
    let policies = policy_dependents(conn, &changes, sources.after, sources.before.schema).await?;
    // Only a plan that moves a partition while changing its parent's columns
    // reads stored column facts. The final stage needs the same read
    // while the planning transaction is still open (DEC-2296.2).
    let tables = pbps_diff::order::boundary_catalog_tables(
        &changes,
        sources.before,
        pbps_diff::Side {
            schema: declared,
            ids: sources.after,
        },
    );
    let stored = if tables.is_empty() {
        None
    } else {
        Some(
            pbps_pg::modules::dependencies::references(
                conn,
                pbps_model::operation::Snapshot {
                    schema: sources.before.schema,
                    ids: sources.before.ids,
                },
                &tables,
            )
            .await?,
        )
    };
    let facts = read
        .with_module_dependents(&found)
        .with_policy_dependents(&policies);
    let facts = match &stored {
        Some(stored) => facts.with_membership_catalog(stored),
        None => facts,
    };
    let scheduled = crate::dependents::schedule::schedule(changes, &declarations, &facts, dialect)?;
    let changes = scheduled.changes;
    pbps_diff::order::row_security::check_releases(&changes, sources.after, &policies)?;
    let (added, split, moved) = (scheduled.added, scheduled.split, scheduled.moved);
    let partitions = crate::dependents::standing_partitions(declared, &changes);
    // On the final order: every pass above may move what an expression
    // names, or the expression (#1576).
    // Which name each unnamed key's index takes depends on what holds its
    // candidates now (#1645).
    let holders: Vec<crate::dependents::KeyNameHolder> =
        pbps_pg::catalog::key_name_holders(conn, &crate::dependents::key_name_prefixes(&changes))
            .await
            .map_err(|e| {
                anyhow::anyhow!("module_dependents (PostgreSQL): reading what holds key names: {e}")
            })?
            .into_iter()
            .map(Into::into)
            .collect();
    let mut later = Vec::new();
    for name in crate::dependents::names_a_later_relation(
        &changes,
        dialect,
        Some(&holders),
        sources.before.schema,
    ) {
        if !features::target_names::Postgres::resolves_now(conn, &name).await? {
            later.push(name);
        }
    }
    crate::dependents::later_relation_refusal(&later)
        .map_err(|why| anyhow::anyhow!("module_dependents (PostgreSQL): {why}"))?;
    let left = crate::dependents::unaccounted(
        &changes,
        &found,
        &partitions,
        &sources
            .project(&changes.changes)
            .map_err(anyhow::Error::msg)?,
    );
    if !left.is_empty() {
        anyhow::bail!(
            "module_dependents (PostgreSQL): the plan still drops a module before what depends \
             on it; this is a bug in pbps, please report it:\n  {}",
            left.join("\n  ")
        );
    }
    let dependents: usize = found.values().map(Vec::len).sum();
    let check = ConnectedCheck {
        name: "module_dependents",
        engine: "PostgreSQL",
        status: "passed",
        message: format!(
            "{dependents} dependent(s) of {} dropped or rebuilt module(s) removed before the drop; {added} change(s) added to the plan for them; {split} part(s) split out of new tables; {moved} addition(s) moved after the function(s) they call",
            found.len()
        ),
    };
    Ok((
        changes,
        check,
        MembershipRead {
            version,
            catalog: stored,
        },
    ))
}

/// The modules this engine replaces where they stand (#3438). Nothing that
/// holds one is taken down for it.
#[allow(clippy::wildcard_enum_match_arm)]
fn replaced_in_place(changes: &ChangeSet) -> BTreeSet<&pbps_model::ModuleId> {
    changes
        .changes
        .iter()
        .filter_map(|p| match &p.change {
            pbps_model::Change::Module(pbps_model::ModuleChange::AlterModule {
                id,
                edit: pbps_model::ModuleEdit::Replace,
                ..
            }) => Some(id),
            _ => None,
        })
        .collect()
}

/// The modules replaced in place that stand on a module the plan drops: that
/// drop is refused while they do, so each comes down with it and is planned as
/// a rebuild.
fn replaced_holders(
    changes: &ChangeSet,
    found: &BTreeMap<pbps_model::ModuleId, Vec<pbps_pg::modules::Dependent>>,
) -> BTreeSet<pbps_model::ModuleId> {
    let replaced = replaced_in_place(changes);
    found
        .values()
        .flatten()
        .filter_map(|dependent| match &dependent.holds {
            pbps_pg::modules::Holds::Module(holder) => {
                replaced.contains(holder).then(|| holder.clone())
            }
            pbps_pg::modules::Holds::TablePart { .. }
            | pbps_pg::modules::Holds::DomainCheck { .. }
            | pbps_pg::modules::Holds::Unrepresentable(_) => None,
        })
        .collect()
}

/// Every dependent of every module this plan drops, read inside the caller's
/// transaction (`modules::dependents` refuses outside one). A module replaced
/// in place is not dropped.
pub(in crate::engine) async fn module_dependents(
    conn: &mut Conn,
    changes: &ChangeSet,
) -> anyhow::Result<BTreeMap<pbps_model::ModuleId, Vec<pbps_pg::modules::Dependent>>> {
    let mut found = BTreeMap::new();
    let replaced = replaced_in_place(changes);
    for (id, kind) in crate::dependents::dropped_modules(changes) {
        if replaced.contains(&id) {
            continue;
        }
        let deps = pbps_pg::modules::dependents(conn, &id, kind).await?;
        found.insert(id, deps);
    }
    Ok(found)
}

/// Predicts existing table, column and key `DROP` dependencies in the caller's
/// transaction (issue 254); apply asks it again (`ApplySession::drop_blockers`).
///
/// Over the plan's name history, which the caller built and which this takes: a
/// caller that also asks [`check_renamed_modules`] asks it first, with a borrow,
/// and builds the index once.
pub(crate) async fn check_drop_blockers(
    conn: &mut Conn,
    names: pbps_model::plan_names::PlanNames<'_>,
    stored: &pbps_model::Schema,
    stored_ids: &pbps_model::IdsFile,
) -> anyhow::Result<ConnectedCheck> {
    let sources = pbps_model::physical_sources::PhysicalSources::of(names, stored, stored_ids)?;
    let reports = pbps_pg::impact::drop_blockers(conn, &sources).await?;
    refuse_drop_reports("PostgreSQL", &reports)?;
    Ok(ConnectedCheck {
        name: "drop_blockers",
        engine: "PostgreSQL",
        status: "passed",
        message: format!(
            "{} table/column/key/index drop(s) checked against current catalog dependencies",
            reports.len()
        ),
    })
}

/// Refuses a plan that drops, or retypes, a column an index or an exclusion
/// constraint holds that the managed read left out (DEC-3286.1), read in the
/// caller's transaction. `plan --db` asks it of the plan it makes and `apply`
/// of the plan it runs, through this one function, so a part that appeared
/// between the two is refused by name before any statement runs.
pub(crate) async fn check_left_out_parts(
    conn: &mut Conn,
    changes: &ChangeSet,
    written_ids: &pbps_model::IdsFile,
    recorded: pbps_diff::Side<'_>,
    label: &str,
) -> anyhow::Result<()> {
    let changed = crate::deploy::changed_columns(changes, written_ids)?;
    let asked: Vec<_> = changed
        .iter()
        .map(|c| (c.table.clone(), c.column.clone()))
        .collect();
    let found = pbps_pg::catalog::parts_over_columns(conn, &asked).await?;
    let managed: std::collections::BTreeSet<_> =
        recorded.ids.extensions.values().cloned().collect();
    crate::deploy::refuse_left_out_parts(&found, &changed, recorded.schema, &managed, label)
}

/// Refuses a plan whose renames rewrite a module the plan leaves as it was
/// (#3325), read in the caller's transaction. `plan --db` asks it of the plan
/// it makes and `apply`'s preflight of the plan it runs, through this one
/// function: the catalog edges of every rename in one statement, then the
/// excuse `apply`'s own comparison makes (a module the plan changes or drops).
///
/// Nothing is asked when the plan renames nothing, or when every recorded module
/// is one the plan itself changes or drops: the refusal keeps no other, and a
/// target absent from the catalog is refused earlier by the drift check (plan)
/// and the baseline check (apply), which run before this one.
///
/// `names` is the plan's name history, built once by the caller for this check
/// and the drop-blocker check beside it; this one only borrows it, and returns
/// before it reads it when it has nothing to ask.
pub(crate) async fn check_renamed_modules(
    conn: &mut Conn,
    names: &pbps_model::plan_names::PlanNames<'_>,
    changes: &ChangeSet,
    recorded: pbps_diff::Side<'_>,
    label: &str,
) -> anyhow::Result<()> {
    // Before anything is built: most plans rename nothing, and with no recorded
    // module the plan does not itself change or drop there is nothing the
    // refusal could keep, so the catalog is not asked. The one place for both
    // callers: `plan --db` and `apply`'s preflight.
    if !crate::deploy::renames_anything(changes) {
        return Ok(());
    }
    let touched = changes.touched_modules();
    if !crate::deploy::a_module_could_be_left_behind(&touched, recorded.schema) {
        return Ok(());
    }
    let targets = pbps_pg::impact::rename_targets(names);
    let moved = pbps_pg::rename_followers::moved_tables(names);
    let gone =
        pbps_pg::rename_followers::tables_gone_by_the_rename(names, &targets, recorded.schema);
    let edges = pbps_pg::rename_followers::edges(conn, &targets, &moved, &gone).await?;
    crate::deploy::refuse_unfollowed_modules(&targets, &edges, &touched, recorded.schema, label)
}

/// The checks of apply's module-dependent refusal over a bare change set:
/// the policy releases and the dependents the plan does not remove.
///
/// Adverse logical snapshots omit execution decisions deliberately, so this
/// observes the same catalog checks without certifying or repairing the plan's
/// payload.
#[cfg(test)]
pub(crate) async fn check_module_dependents_fixture(
    conn: &mut Conn,
    input: &PlanningPlan,
    stored: &pbps_model::Schema,
    ids: &pbps_model::IdsFile,
    stored_ids: &pbps_model::IdsFile,
) -> anyhow::Result<()> {
    let changes = input.changes();
    let names = pbps_model::plan_names::PlanNames::of(&changes.changes, ids)?;
    let found = policy_dependents(conn, changes, ids, stored).await?;
    pbps_diff::order::row_security::check_releases(changes, ids, &found)?;
    pbps_pg::Postgres::new()
        .check_module_dependency_facts(conn, changes, names, stored, stored_ids)
        .await
}

impl PlanSession for pbps_pg::Postgres {
    type State = PlanState;

    async fn seal_declared_type_pins(
        &self,
        _state: &mut PlanState,
        conn: &mut Conn,
        declared: &Schema,
        trusted: &BTreeSet<pbps_model::RoleName>,
        pin_routines: bool,
    ) -> anyhow::Result<()> {
        features::type_prerequisites::seal_declared_type_pins(
            self,
            conn,
            declared,
            trusted,
            pin_routines,
        )
        .await
    }

    async fn misspelt(
        &self,
        conn: &mut Conn,
        schema: &Schema,
        at: &CatalogNames,
    ) -> Result<Spellings, RowsError> {
        features::value_spellings::misspelt(self, conn, schema, at).await
    }

    async fn schema_spellings(
        &self,
        conn: &mut Conn,
        names: &BTreeSet<String>,
    ) -> Result<BTreeMap<String, Option<String>>, DbError> {
        pbps_pg::catalog::schema_spellings(conn, names).await
    }

    /// None: every identifier is quoted, so two spellings are two tables.
    async fn table_names_alike(
        &self,
        _conn: &mut Conn,
        _names: &[TableName],
    ) -> Result<Vec<(TableName, TableName)>, DbError> {
        Ok(Vec::new())
    }

    /// Preserve the concrete selected engine while observing the same capability.
    async fn planning_dialect(&self, conn: &mut Conn) -> anyhow::Result<Self> {
        Ok(crate::emission::Engine::with_planning_version(
            self,
            pbps_pg::roles::server_version_num(conn).await?,
        ))
    }

    /// Adds to `hints` the facts about the target that planning a type or an
    /// extension change needs and the differ cannot see: a rebuilt enum or
    /// domain keeps its comment, which `CREATE TYPE` does not copy, and which
    /// domains an array holds, which PostgreSQL refuses a new check on in place
    /// and a rebuild takes instead (DEC-1635.7, DEC-1635.9), and the extension
    /// facts (#2447). All are facts about the target, read before the differ
    /// writes the swap that carries them.
    async fn type_rebuild_hints(
        &self,
        conn: &mut Conn,
        base: &Schema,
        declared: &Schema,
        recorded_ids: &IdsFile,
        resolved_ids: &IdsFile,
        hints: &mut pbps_model::Hints,
    ) -> anyhow::Result<()> {
        hints.target_read = true;
        features::type_rebuilds::read_type_hints(self, conn, base, recorded_ids, hints).await?;
        features::extensions::read_create_update_move_hints(
            self,
            conn,
            base,
            declared,
            recorded_ids,
            resolved_ids,
            hints,
        )
        .await?;
        features::text_search_hints::read_search_hints(self, conn, base, declared, hints).await?;
        features::extensions::read_drop_hints(
            self,
            conn,
            base,
            declared,
            recorded_ids,
            resolved_ids,
            hints,
        )
        .await?;
        Ok(())
    }

    async fn check_names_against_catalog<S: Clone>(
        &self,
        state: &mut PlanState,
        conn: &mut Conn,
        changes: &mut PlanningPlan<S>,
        frame: Frame<'_>,
        staged: bool,
    ) -> anyhow::Result<()> {
        // In the read-only planning transaction: the names this plan creates,
        // asked of PostgreSQL's whole relation namespace, not only of what
        // the inventory reports (#951).
        let planned = Planned {
            base: frame.recorded,
            desired: frame.written,
            dialect: self,
        };
        state.name_facts = Some(
            features::target_names::Postgres::refuse_created_name_occupants(
                conn,
                changes,
                frame.label,
                planned,
            )
            .await?,
        );
        // What the managed read left out cannot be restated when a column it
        // holds is retyped, and a drop takes it unseen, so the plan is refused
        // (DEC-3286.1). Apply asks the same question again.
        check_left_out_parts(
            conn,
            changes,
            frame.written.ids,
            frame.recorded,
            frame.label,
        )
        .await?;
        features::unlogged_relations::refuse(self, conn, changes, frame.written.ids, staged)
            .await?;
        Ok(())
    }

    async fn read_before_schedule(
        &self,
        conn: &mut Conn,
        changes: &ChangeSet,
        declared: &Schema,
        recorded_ids: &IdsFile,
    ) -> anyhow::Result<ScheduleReads> {
        let role_members =
            features::database_principals::role_members_before_schedule(self, conn, changes)
                .await?;
        let enum_rebuild = features::type_rebuilds::enum_dependents_before_schedule(
            self,
            conn,
            changes,
            Some(declared),
            recorded_ids,
        )
        .await?;
        Ok(ScheduleReads {
            role_members,
            enum_rebuild,
        })
    }

    async fn schedule<S: pbps_diff::order::RouteState<Self>>(
        &self,
        state: &mut PlanState,
        conn: &mut Conn,
        changes: PlanningPlan<S>,
        frame: Frame<'_>,
        role_members: Option<&RoleMembers>,
        again: &dyn Fn(&BTreeSet<pbps_model::ModuleId>) -> anyhow::Result<PlanningPlan<S>>,
    ) -> anyhow::Result<(PlanningPlan<S::Output>, ConnectedCheck)> {
        if features::table_rebuilds::has_partition_rebuild(&changes) {
            let (changes, check, verification) = features::table_rebuilds::expand_table_rebuild(
                self,
                conn,
                &state.admission,
                changes,
                frame.base,
                frame.declared,
                frame.hints,
            )
            .await?;
            state.rebuild_verification = Some(verification);
            Ok((changes, check))
        } else {
            let (changes, check, membership) = account_for_module_dependents(
                conn,
                changes,
                frame.written.schema,
                crate::dependents::Sources {
                    before: frame.recorded,
                    after: frame.written.ids,
                },
                &frame.hints.annotations,
                role_members,
                self,
                again,
            )
            .await?;
            state.membership = Some(membership);
            Ok((changes, check))
        }
    }

    async fn order_by_catalog<S: Clone>(
        &self,
        state: &mut PlanState,
        conn: &mut Conn,
        changes: &mut PlanningPlan<S>,
        frame: Frame<'_>,
    ) -> anyhow::Result<Ordered> {
        // A retype or drop of a column a generated column reads goes after
        // the plan's change to that expression which stops reading it
        // (DEC-1316.1): after the module passes, which may move that change,
        // and before the checks that read the order. PostgreSQL has no
        // computed columns and no `sys.objects` walk, so nothing else orders
        // the plan here.
        features::generated_columns::release_generated_inputs(
            self,
            conn,
            changes,
            frame.recorded,
            frame.written,
            &frame.hints.annotations.modules(frame.written.schema),
        )
        .await?;
        // The module passes may plan the revision again in the differ's
        // order (`rediff`), undoing what was ordered: the carried moves are
        // ordered and checked again, over the same reads, as the plan now
        // stands (#1767 review).
        if let Some(facts) = &state.name_facts {
            let planned = Planned {
                base: frame.recorded,
                desired: frame.written,
                dialect: self,
            };
            facts.order_and_refuse(changes, frame.label, planned)?;
        }
        Ok(Ordered {
            facts: state.name_facts.as_ref().map(NameFacts::slots),
            membership: state.membership.take(),
            rebuild: state.rebuild_verification.take(),
            fences: vec![super::Fence::Region {
                name: "the PostgreSQL catalog passes",
                positions: (0..changes.changes.len()).collect(),
            }],
        })
    }

    async fn check_final_order(
        &self,
        _state: &PlanState,
        conn: &mut Conn,
        changes: &ChangeSet,
        frame: Frame<'_>,
    ) -> anyhow::Result<FinalOrderChecks> {
        // A module a rename of this plan rewrites, which the plan does not
        // restate, is what `apply` would otherwise refuse after the
        // statements ran (#3325). Asked here and not with the names, because
        // which tables a rename reaches depends on what the plan did to them
        // before the rename: the order the plan runs in, which `apply` asks
        // the same question of.
        let names = pbps_model::plan_names::PlanNames::of(&changes.changes, frame.written.ids)?;
        check_renamed_modules(conn, &names, changes, frame.recorded, frame.label).await?;
        let rebuilds =
            features::module_replacement::check_module_rebuilds(self, conn, changes, false).await?;
        let drop_blockers =
            check_drop_blockers(conn, names, frame.recorded.schema, frame.recorded.ids).await?;
        let logical_slots =
            features::logical_replication::logical_slots(self, conn, changes).await?;
        let numbered_column_fills = features::logical_replication::numbered_column_fills(
            self,
            conn,
            changes,
            frame.written.ids,
        )
        .await?;
        Ok(FinalOrderChecks {
            rebuilds,
            drop_blockers,
            logical_slots,
            numbered_column_fills,
        })
    }

    async fn vet_plan_sites(
        &self,
        state: &PlanState,
        conn: &mut Conn,
        names: &pbps_model::plan_names::PlanNames<'_>,
        on_note: &mut dyn FnMut(String),
    ) -> anyhow::Result<()> {
        vet_drop_requirements(self, conn, &state.admission, names).await?;
        features::conversions::review_plan_sites(self, conn, &state.admission, names.changes())
            .await?;
        // The expressions a table gains are bound the same way, to learn which
        // routines the review admits; one that uses an object this plan creates
        // cannot be bound yet and is said so, then judged at apply (DEC-2563.4).
        features::table_expressions::review_plan_sites(
            self,
            conn,
            &state.admission,
            names.changes(),
            on_note,
        )
        .await
    }

    async fn support_rows(
        &self,
        conn: &mut Conn,
        changes: &ChangeSet,
        ids: &IdsFile,
        reads: SupportReads<'_>,
    ) -> anyhow::Result<SupportRows> {
        let permission_support =
            features::permission_support::check(self, conn, changes, ids).await?;
        let generation_support =
            features::generated_columns::generation_support(self, conn, changes, ids).await?;
        // Asked of the read this plan was built from, not of the connection
        // again: the owners came out of the same statement snapshot as the
        // schema, so the two cannot disagree (DECISIONS 174).
        let owned_targets = features::grant_safety::owned_targets(
            self,
            changes,
            ids,
            reads.owners,
            reads.session_role,
        )?;
        // The other half of the same read, and the other direction: a grant
        // this connection could see and could not take away is refused only
        // when the plan actually revokes it (#251).
        let unrevocable_grants =
            features::grant_safety::unrevocable_grants(self, changes, ids, reads.unrevocable)?;
        Ok(SupportRows {
            permission_support,
            generation_support,
            owned_targets,
            unrevocable_grants,
        })
    }

    async fn server_limits(
        &self,
        conn: &mut Conn,
        changes: &ChangeSet,
    ) -> anyhow::Result<ServerLimits> {
        Ok(ServerLimits {
            edition: features::server_verdict::at_plan(self, conn, changes).await?,
            temporal: Vec::new(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::plan_session::sqlite::test_support::{TempDb, locked_file, now};
    use pbps_model::{
        Change, ColumnChange, PlannedChange, StateKind, StateSnapshot, Table, TableChange, Uid,
        UidKind,
    };

    /// What a connection that is not PostgreSQL's says to the live-edge read.
    const FOREIGN_QUERY: &str = "returning rows is not available on a SQLite connection";

    /// The position's answer for `changes`, over a name read that found a
    /// sequence already holding the name `app.u`.
    fn order(changes: Vec<Change>) -> anyhow::Result<Ordered> {
        let (_tmp, mut conn) = TempDb::create();
        let dialect = pbps_pg::Postgres::new();
        let changes = ChangeSet {
            changes: changes.into_iter().map(PlannedChange::new).collect(),
        };
        let ids = crate::plan_fixture::ids(&changes);
        let schema = Schema::default();
        let side = pbps_diff::Side {
            schema: &schema,
            ids: &ids,
        };
        let hints = pbps_model::Hints::default();
        let baseline = StateSnapshot::new(
            StateKind::Baseline,
            pbps_dialect::Dialect::name(&dialect),
            schema.clone(),
            ids.clone(),
            "test",
        );
        let frame = Frame {
            label: "test.db",
            recorded: side,
            written: side,
            base: side,
            declared: side,
            hints: &hints,
            baseline: &baseline,
        };
        let mut state = PlanState {
            name_facts: Some(NameFacts {
                type_occupants: Vec::new(),
                occupants: vec![pbps_pg::catalog::NameOccupant {
                    name: TableName::new("app", "u"),
                    kind: "sequence",
                    owner: None,
                    owner_column: None,
                    constraint_above: None,
                    constraint_parent: None,
                }],
                relations: Vec::new(),
                detach_releases: Default::default(),
                detach_retained: Default::default(),
            }),
            ..PlanState::default()
        };
        let mut plan = pbps_diff::order::propose(changes);
        now(dialect.order_by_catalog(&mut state, &mut conn, &mut plan, frame))
    }

    fn create_occupied_table() -> Change {
        Change::Table(TableChange::CreateTable {
            uid: Uid::derived(UidKind::Table, "app.u", 0),
            name: TableName::new("app", "u"),
            table: Box::new(Table::default()),
            beside_default: None,
            moves_at_most: None,
        })
    }

    /// The catalog-name position's answer for `changes` on a connection that
    /// is not PostgreSQL's and that no read can use, with whether it kept what
    /// a name read found.
    fn catalog_names(changes: Vec<Change>) -> (anyhow::Result<()>, bool) {
        let (_tmp, _locker, mut conn) = locked_file();
        let dialect = pbps_pg::Postgres::new();
        let changes = ChangeSet {
            changes: changes.into_iter().map(PlannedChange::new).collect(),
        };
        let ids = crate::plan_fixture::ids(&changes);
        let schema = Schema::default();
        let side = pbps_diff::Side {
            schema: &schema,
            ids: &ids,
        };
        let hints = pbps_model::Hints::default();
        let baseline = StateSnapshot::new(
            StateKind::Baseline,
            pbps_dialect::Dialect::name(&dialect),
            schema.clone(),
            ids.clone(),
            "test",
        );
        let frame = Frame {
            label: "test.db",
            recorded: side,
            written: side,
            base: side,
            declared: side,
            hints: &hints,
            baseline: &baseline,
        };
        let mut state = PlanState::default();
        let mut plan = pbps_diff::order::propose(changes);
        let answer = now(
            dialect.check_names_against_catalog(&mut state, &mut conn, &mut plan, frame, false)
        );
        (answer, state.name_facts.is_some())
    }

    #[test]
    fn postgres_reads_the_created_names_first_and_keeps_what_it_found() {
        let unlogged_partition = Change::Table(TableChange::CreateTable {
            uid: Uid::derived(UidKind::Table, "app.p", 0),
            name: TableName::new("app", "p"),
            table: Box::new(Table {
                unlogged: true,
                partition_of: Some(pbps_model::PartitionOf {
                    parent: TableName::new("app", "ev"),
                    bound: pbps_model::PartitionBound::Default,
                    columns: Default::default(),
                }),
                ..Default::default()
            }),
            beside_default: None,
            moves_at_most: None,
        });
        // The created name and the unlogged parent both need a read: the name
        // read comes first, so its failure carries no unlogged context, and
        // nothing is kept.
        let (answer, kept) = catalog_names(vec![unlogged_partition]);
        let error = format!("{:#}", answer.expect_err("the names are read"));
        assert!(error.contains(FOREIGN_QUERY), "{error}");
        assert!(!error.contains("foreign keys"), "{error}");
        assert!(!kept);
        // Negative: a plan that creates no name reads nothing, and keeps the
        // empty answer for the later position to replay.
        let (answer, kept) = catalog_names(Vec::new());
        answer.expect("nothing is read");
        assert!(kept);
    }

    #[test]
    fn postgres_releases_generated_inputs_before_it_rechecks_the_carried_names() {
        let drop = Change::Column(ColumnChange::DropColumn {
            uid: Uid::derived(UidKind::Column, "app.t.a", 0),
            column: TableName::new("app", "t").column("a"),
        });
        // The plan drops a column and takes a held name: the live-edge read
        // fails before the carried name read refuses.
        let error = order(vec![create_occupied_table(), drop]).expect_err("the edges are read");
        assert!(error.to_string().contains(FOREIGN_QUERY), "{error}");
        // Negative: with no column to release nothing is read, and the carried
        // names refuse; a plan that touches neither passes both.
        let error = order(vec![create_occupied_table()]).expect_err("the name is held");
        assert!(
            error.to_string().contains("name(s) this plan would create"),
            "{error}"
        );
        order(Vec::new()).expect("nothing to release or to name");
    }

    /// `check_renamed_modules` over a connection that is not PostgreSQL's: the
    /// edge read is refused with [`FOREIGN_QUERY`], so an `Ok` proves the
    /// catalog was not asked and the error proves it was.
    fn rename_check(
        recorded: &Schema,
        plan: Option<(ChangeSet, pbps_model::IdsFile)>,
    ) -> anyhow::Result<()> {
        let (_tmp, mut conn) = TempDb::create();
        let (changes, ids) = plan.unwrap_or_else(crate::plan_fixture::chain);
        let side = pbps_diff::Side {
            schema: recorded,
            ids: &ids,
        };
        let names = pbps_model::plan_names::PlanNames::of(&changes.changes, &ids)?;
        now(check_renamed_modules(
            &mut conn, &names, &changes, side, "db",
        ))
    }

    fn recorded_view(name: &str) -> Schema {
        let mut schema = Schema::default();
        schema.modules.insert(
            pbps_model::ModuleId::Named(name.parse().unwrap()),
            pbps_model::Module {
                kind: pbps_model::ModuleKind::View,
                description: None,
                options: Default::default(),
                definition: "SELECT 1".to_owned(),
            },
        );
        schema
    }

    #[test]
    fn renames_over_a_project_with_no_module_ask_the_catalog_nothing() {
        // The plan renames a table and a column; no view, routine or trigger is
        // recorded, so nothing could be refused and nothing is read.
        rename_check(&Schema::default(), None).expect("nothing is asked");
        // Negative: with one view recorded the edges are read, once.
        let error = rename_check(&recorded_view("app.v"), None).expect_err("the edges are read");
        assert!(format!("{error:#}").contains(FOREIGN_QUERY), "{error:#}");
    }

    #[test]
    fn a_recorded_module_the_plan_drops_leaves_nothing_to_ask() {
        let (mut changes, ids) = crate::plan_fixture::chain();
        changes.changes.push(PlannedChange::new(Change::Module(
            pbps_model::ModuleChange::DropModule {
                id: pbps_model::ModuleId::Named("app.v".parse().unwrap()),
                kind: pbps_model::ModuleKind::View,
            },
        )));
        rename_check(
            &recorded_view("app.v"),
            Some((changes.clone(), ids.clone())),
        )
        .expect("the plan answers for the only module");
        // Negative: a second module it does not touch is asked about.
        let mut two = recorded_view("app.v");
        two.modules.extend(recorded_view("app.w").modules);
        assert!(rename_check(&two, Some((changes, ids))).is_err());
    }

    #[test]
    fn a_plan_with_no_rename_asks_nothing_whatever_is_recorded() {
        let (_changes, ids) = crate::plan_fixture::chain();
        rename_check(&recorded_view("app.v"), Some((ChangeSet::default(), ids)))
            .expect("nothing is renamed");
    }
}
