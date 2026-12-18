//! SQL Server's positions of a connected plan.
//!
//! The bodies are the `Driver::Mssql` arms of the functions of [`super::super`]
//! that the pipeline used to call one by one. Those functions keep their other
//! callers (bootstrap, apply, the pins) and reach these bodies through the free
//! functions here, so each body is written once.

use super::*;
use crate::engine::features::computed_column_order::ComputedEndpoint;

/// Every declared filegroup with where it is declared, and whether that
/// object sits where its table does when it names none (`follows`): an object
/// on the default filegroup reads back as none unless its table is elsewhere.
pub(in crate::engine) fn declared_filegroups(
    schema: &Schema,
) -> Vec<(String, &pbps_model::Filegroup, bool)> {
    let mut out = Vec::new();
    for (name, table) in &schema.tables {
        let table_name = name.shown();
        if let Some(fg) = &table.filegroup {
            out.push((format!("table `{table_name}`"), fg, false));
        }
        let beside = table.filegroup.is_some();
        if let Some(fg) = table
            .primary_key
            .as_ref()
            .and_then(|k| k.filegroup.as_ref())
        {
            out.push((format!("the primary key of `{table_name}`"), fg, beside));
        }
        for (n, u) in &table.unique {
            if let Some(fg) = &u.filegroup {
                out.push((
                    format!("unique constraint `{}` of `{table_name}`", n.shown()),
                    fg,
                    beside,
                ));
            }
        }
        for (n, ix) in &table.indexes {
            if let Some(fg) = &ix.filegroup {
                out.push((
                    format!("index `{}` of `{table_name}`", n.shown()),
                    fg,
                    beside,
                ));
            }
        }
    }
    out
}

pub(in crate::engine) fn filegroup_problems(
    declared: &[(String, &pbps_model::Filegroup, bool)],
    held: &std::collections::BTreeMap<&str, pbps_mssql::catalog::FilegroupRow>,
) -> Vec<String> {
    let mut problems = Vec::new();
    for (what, fg, beside) in declared {
        let name = pbps_model::escape::Escaped(fg.as_str());
        let Some(found) = held.get(fg.as_str()) else {
            problems.push(format!(
                "{what} names the filegroup `{name}`, which this database does not have; pbps \
                 never creates a filegroup, so add it (with its files) first"
            ));
            continue;
        };
        // The engine's lookup is by its collation, which may fold accents,
        // widths or kana the model does not: the model's equality decides, and
        // the lookup only confirms that the filegroup is there. A filegroup
        // found under another spelling would read back as a change forever.
        let stored = pbps_model::Filegroup::new(found.name.as_str());
        if stored != **fg {
            problems.push(format!(
                "{what} names the filegroup `{name}`, but the database's filegroup is `{}`; \
                 declare it as stored",
                pbps_model::escape::Escaped(stored.as_str())
            ));
        } else if found.alike > 1 {
            problems.push(format!(
                "{what} names the filegroup `{name}`, but this database holds several that differ \
                 only in case; pbps compares filegroup names without case and cannot tell them \
                 apart, so rename all but one"
            ));
        } else if found.is_read_only {
            problems.push(format!(
                "{what} names the filegroup `{name}`, which is read-only here, so nothing can \
                 be built on it"
            ));
        } else if found.is_default && !beside {
            problems.push(format!(
                "{what} names `{name}`, the database's default filegroup, which a pull writes \
                 as no `filegroup`: remove the line"
            ));
        }
    }
    problems
}

/// The planner's half of #314 on SQL Server, where a connected plan is
/// scheduled: the DEFAULT and CHECK holders of the functions the plan changes
/// or drops, which are all that SQL Server's `CREATE OR ALTER` leaves to
/// schedule, along with the members of the roles the plan drops. It never
/// plans again, so it has no use for `_rediff`.
#[allow(clippy::too_many_arguments)]
pub(in crate::engine) async fn account_for_module_dependents<
    S: pbps_diff::order::RouteState<D>,
    D: crate::emission::Engine,
>(
    conn: &mut Conn,
    changes: PlanningPlan<S>,
    declared: &pbps_model::Schema,
    sources: crate::dependents::Sources<'_>,
    deps: &pbps_model::object_ref::Annotations,
    role_members: Option<&crate::dependents::schedule::RoleMembers>,
    dialect: &D,
    _rediff: &dyn Fn(&BTreeSet<pbps_model::ModuleId>) -> anyhow::Result<PlanningPlan<S>>,
) -> anyhow::Result<(PlanningPlan<S::Output>, ConnectedCheck)> {
    let (declarations, read) = defaults::scheduled_inputs(declared, sources, deps, role_members);
    let found = module_dependents(conn, &changes).await?;
    let read = read.with_module_dependents(&found);
    let scheduled = crate::dependents::schedule::schedule(changes, &declarations, &read, dialect)?;
    Ok((
        scheduled.changes,
        ConnectedCheck {
            name: "module_dependents",
            engine: "SQL Server",
            status: if found.values().any(|v| !v.is_empty()) {
                "passed"
            } else {
                "not_applicable"
            },
            message: if found.is_empty() {
                "no DEFAULT or CHECK calls a function this plan changes or drops".into()
            } else {
                format!(
                    "{} DEFAULT or CHECK holder(s) of {} changed or dropped function(s) accounted for; {} change(s) added",
                    found.values().map(Vec::len).sum::<usize>(),
                    found.len(),
                    scheduled.added
                )
            },
        },
    ))
}

/// Every DEFAULT and CHECK holder of every function this plan changes or
/// drops, read inside the caller's transaction (DEC-2455.1, DEC-2563.14).
pub(in crate::engine) async fn module_dependents(
    conn: &mut Conn,
    changes: &ChangeSet,
) -> anyhow::Result<BTreeMap<pbps_model::ModuleId, Vec<pbps_pg::modules::Dependent>>> {
    // An in-place `CREATE OR ALTER` is blocked by a holder exactly as a drop
    // is (3729), so both are roots; the weave already takes an `AlterModule`
    // as a drop and a create in one step.
    let roots = pbps_diff::order::deployment::dropped_modules(changes)
        .into_iter()
        .filter(|(_, kind)| *kind == pbps_model::ModuleKind::Function)
        .map(|(id, _)| id)
        .collect::<Vec<_>>();
    Ok(pbps_mssql::catalog::module_table_dependents(conn, &roots).await?)
}

/// Predicts existing table, column and key `DROP` dependencies in the caller's
/// transaction (issue 254); apply asks it again (`ApplySession::drop_blockers`).
pub(in crate::engine) async fn check_drop_blockers(
    conn: &mut Conn,
    changes: &ChangeSet,
    ids: &pbps_model::IdsFile,
    _stored: &pbps_model::Schema,
    _stored_ids: &pbps_model::IdsFile,
) -> anyhow::Result<ConnectedCheck> {
    let names = pbps_model::plan_names::PlanNames::of(&changes.changes, ids)?;
    let reports = pbps_mssql::impact::key_drop_blockers(conn, &names).await?;
    refuse_drop_reports("SQL Server", &reports)?;
    // Two kinds of question now, and the count says which: a key this
    // plan drops, and a column it retypes while a key stands on it
    // (DECISIONS 515). Classified by the change each report points at
    // rather than by reading its target text, which belongs to the
    // engine that wrote it.
    let retypes = reports
        .iter()
        .filter(|r| {
            matches!(
                changes.changes.get(r.change_index).map(|p| &p.change),
                Some(pbps_model::Change::Column(
                    pbps_model::ColumnChange::AlterColumnType { .. }
                ))
            )
        })
        .count();
    Ok(ConnectedCheck {
        name: "drop_blockers",
        engine: "SQL Server",
        status: "unavailable",
        message: format!(
            "{} unique-key drop(s) and {retypes} column retype(s) checked; the table/column drop dependency reader is not implemented for SQL Server",
            reports.len() - retypes
        ),
    })
}

/// Orders this plan's column and table renames on SQL Server from what the
/// catalog holds and how its collation compares names, and refuses a name a
/// change claims that another `sys.objects` entry holds when it runs (#1077,
/// #1366): it reads the names the plan creates or moves things to, and the
/// children of the tables it changes, so the plan's own moves can be walked.
/// The last pass to reorder the plan: called after every other one, so what it
/// settles is what is saved.
pub(in crate::engine) async fn order_created_object_names<S: Clone>(
    conn: &mut Conn,
    cs: &mut PlanningPlan<S>,
    label: &str,
    precedence: &[(ComputedEndpoint, ComputedEndpoint)],
    declared: &crate::dependents::schedule::Declarations<'_>,
) -> anyhow::Result<(pbps_dialect::slots::CatalogFacts, Vec<super::Fence>)> {
    // Column renames first: each one may move a generated default, which the
    // `sys.objects` walk below follows in the order they run (DEC-1366.3).
    let columns = crate::object_order::renamed_column_names(cs);
    let mut columns_alike = Vec::new();
    if !columns.is_empty() {
        let tables: Vec<&TableName> = columns.iter().map(|(t, _)| t).collect();
        let grouped: Vec<(usize, String)> = columns
            .iter()
            .map(|(t, name)| {
                let group = tables.iter().position(|u| *u == t).unwrap_or_default();
                (group, name.raw().to_owned())
            })
            .collect();
        columns_alike = pbps_mssql::catalog::column_names_alike(conn, &grouped)
            .await?
            .into_iter()
            .map(|(a, b)| (columns[a].clone(), columns[b].clone()))
            .collect();
        crate::object_order::order_column_renames(cs, &columns_alike, label)?;
    }
    let index = pbps_model::plan_names::PlanNames::of(&cs.changes, declared.sources.after)?;
    let (mut names, parents) = crate::deploy::object_reads(cs, &index);
    let mut occupants = pbps_mssql::catalog::object_name_occupants(conn, &names, &parents).await?;
    // Where a transfer carries each child of a moved table: a name the
    // first read could not know to ask until it found the child (#1366).
    let carried: Vec<TableName> = crate::deploy::carried_destinations(cs, &occupants)
        .into_iter()
        .filter(|n| !names.contains(n))
        .collect();
    if !carried.is_empty() {
        occupants.extend(pbps_mssql::catalog::object_name_occupants(conn, &carried, &[]).await?);
        names.extend(carried);
    }
    // An absent row is a free name only where nothing can be hidden
    // from this login (#1192), so only the names the read found no
    // row at need the proof. A name holds one object per schema, so
    // one this login sees leaves no room for a hidden one: a table
    // dropped and recreated at its own name is not asked. Nor are
    // `parents`, read for what the walk moves or removes with a
    // table, so a drop-only plan claims nothing to prove (review of
    // #1360).
    let mut schemas: Vec<String> = names
        .iter()
        .filter(|n| !occupants.iter().any(|o| &o.wanted == *n))
        .map(|n| n.schema.clone())
        .collect();
    schemas.sort();
    schemas.dedup();
    pbps_mssql::catalog::prove_schemas_visible(conn, &schemas)
        .await
        // As context, never interpolated: a driver frame has to reach
        // `ledger_safe_reason` intact to be redacted (DECISIONS 455).
        .map_err(|e| {
            anyhow::Error::new(e).context("cannot prove the names this plan creates are free")
        })?;
    // Which of the plan's own names are one under the database's
    // collation (#1215).
    let mut candidates = crate::deploy::alike_candidates(cs, &names, &occupants);
    // Computed-column reads may be skipped on a module-only plan. Extend this
    // existing comparison, whose answers the final observer already carries.
    candidates.extend(pbps_mssql::schema_bound_call_names(
        cs,
        declared.sources.before.schema,
        declared.schema,
    ));
    candidates.sort();
    candidates.dedup();
    let alike = pbps_mssql::catalog::object_names_alike(conn, &candidates).await?;
    let facts = object_slots(&occupants, &candidates, &alike);
    // Name equality can reveal a dependency that the earlier lexical passes
    // could not schedule (#2221). Settle it before the final name walk and
    // observer, using the same comparison and existing release mechanism.
    let value_pairs: Vec<_> = precedence
        .iter()
        .map(|(before, after)| (before.1.clone(), after.1.clone()))
        .collect();
    *cs = pbps_diff::order::catalog_requirements(
        cs.clone(),
        declared.sources.before,
        pbps_diff::Side {
            schema: declared.schema,
            ids: declared.sources.after,
        },
        &pbps_mssql::Mssql,
        &declared.module_deps(),
        &facts,
        &value_pairs,
    )
    .map_err(anyhow::Error::msg)?;
    let at = |(origin, change): &ComputedEndpoint| {
        let mut positions = cs
            .origins()
            .iter()
            .zip(&cs.changes)
            .enumerate()
            .filter(|(_, (o, p))| *o == origin && &p.change == change)
            .map(|(at, _)| at);
        match (positions.next(), positions.next()) {
            (Some(at), None) => Ok(at),
            _ => Err(anyhow::anyhow!(
                "cannot locate the computed-column catalog step for {}",
                pbps_model::Text::from(change.subject()).shown()
            )),
        }
    };
    let legs = precedence
        .iter()
        .map(|(a, b)| Ok((at(a)?, at(b)?)))
        .collect::<anyhow::Result<Vec<_>>>()?;
    let (region, position) = crate::object_order::order_occupied_objects_under(
        cs,
        &occupants,
        &alike,
        label,
        &value_pairs,
    )?;
    let mut fences = vec![region];
    fences.extend(crate::object_order::column_fence(cs, &columns_alike));
    fences.extend(legs.into_iter().map(|(before, after)| super::Fence::Leg {
        name: "SQL Server computed-column catalog precedence",
        before: position[before],
        after: position[after],
        reason: pbps_model::resolver::OrderReason::Structural,
    }));
    Ok((facts, fences))
}

/// What SQL Server carries from one position of a plan to a later one: only the
/// site admission every engine's state holds, which its sites never admit
/// anything into. Its misspelling probe asks nothing of a type-routine review.
#[derive(Default)]
pub(crate) struct PlanState {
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

impl PlanSession for pbps_mssql::Mssql {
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
        .await?;
        Ok(())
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
        pbps_mssql::catalog::schema_spellings(conn, names).await
    }

    /// Under the catalog collation, which only the database can apply.
    async fn table_names_alike(
        &self,
        conn: &mut Conn,
        names: &[TableName],
    ) -> Result<Vec<(TableName, TableName)>, DbError> {
        pbps_mssql::catalog::object_names_alike(conn, names).await
    }

    /// Nothing in SQL Server's pure steps depends on what the server reports.
    async fn planning_dialect(&self, _conn: &mut Conn) -> anyhow::Result<Self> {
        Ok(*self)
    }

    /// Adds to `hints` the facts about the target that planning a type or an
    /// extension change needs and the differ cannot see.
    ///
    /// SQL Server has no such types or extensions, so it adds nothing.
    async fn type_rebuild_hints(
        &self,
        conn: &mut Conn,
        base: &Schema,
        _declared: &Schema,
        recorded_ids: &IdsFile,
        _resolved_ids: &IdsFile,
        hints: &mut pbps_model::Hints,
    ) -> anyhow::Result<()> {
        features::type_rebuilds::read_type_hints(self, conn, base, recorded_ids, hints).await
    }

    /// SQL Server has no `UNLOGGED` table and no relation namespace this
    /// position reads: its names are walked once the plan is ordered
    /// ([`Self::order_by_catalog`]).
    async fn check_names_against_catalog<S: Clone>(
        &self,
        _state: &mut PlanState,
        _conn: &mut Conn,
        _changes: &mut PlanningPlan<S>,
        _frame: Frame<'_>,
        _staged: bool,
    ) -> anyhow::Result<()> {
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
            return features::table_rebuilds::expand_table_rebuild(
                self,
                conn,
                state.as_ref(),
                changes,
                frame.base,
                frame.declared,
                frame.hints,
            )
            .await
            .map(|(changes, check, _)| (changes, check));
        }
        account_for_module_dependents(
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
        .await
    }

    async fn order_by_catalog<S: Clone>(
        &self,
        _state: &mut PlanState,
        conn: &mut Conn,
        changes: &mut PlanningPlan<S>,
        frame: Frame<'_>,
    ) -> anyhow::Result<Ordered> {
        // A computed column's function drops after it, by the catalog's
        // edges (DEC-1431.1): before the rename walk, which moves a module
        // drop only between the drops these edges order it among (#1680).
        let precedence = features::computed_column_order::order_computed_columns(
            self,
            conn,
            changes,
            frame.written.ids,
            frame.declared.schema,
        )
        .await?;
        // Last of the passes that order the plan, so the order it settles
        // from the catalog is the one checked below and saved (#1366).
        let (facts, fences) = order_created_object_names(
            conn,
            changes,
            frame.label,
            &precedence,
            &crate::dependents::schedule::Declarations {
                schema: frame.written.schema,
                sources: crate::dependents::Sources {
                    before: frame.recorded,
                    after: frame.written.ids,
                },
                annotations: &frame.hints.annotations,
            },
        )
        .await?;
        Ok(Ordered::ordinary(Some(facts), fences))
    }

    async fn check_final_order(
        &self,
        _state: &PlanState,
        conn: &mut Conn,
        changes: &ChangeSet,
        frame: Frame<'_>,
    ) -> anyhow::Result<FinalOrderChecks> {
        let rebuilds =
            features::module_replacement::check_module_rebuilds(self, conn, changes, false).await?;
        let drop_blockers = check_drop_blockers(
            conn,
            changes,
            frame.written.ids,
            frame.recorded.schema,
            frame.recorded.ids,
        )
        .await?;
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
        _on_note: &mut dyn FnMut(String),
    ) -> anyhow::Result<()> {
        // SQL Server vets the requirement a drop is guarded by. It records no
        // conversion's expression and binds no table expression this way.
        vet_drop_requirements(self, conn, &state.admission, names).await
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
        Ok(SupportRows {
            permission_support,
            generation_support: features::generated_columns::generation_support(
                self, conn, changes, ids,
            )
            .await?,
            owned_targets: features::grant_safety::owned_targets(
                self,
                changes,
                ids,
                reads.owners,
                reads.session_role,
            )?,
            unrevocable_grants: features::grant_safety::unrevocable_grants(
                self,
                changes,
                ids,
                reads.unrevocable,
            )?,
        })
    }

    async fn server_limits(
        &self,
        conn: &mut Conn,
        changes: &ChangeSet,
    ) -> anyhow::Result<ServerLimits> {
        // The edition is a connection-time fact, and it is the only place the
        // two edition-dependent questions of ADR-0003 can be answered
        // honestly: whether ONLINE will be accepted at all, and whether an
        // addition that is metadata-only on Enterprise rewrites every row
        // here. An offline plan has to assume the conservative answer.
        let edition = features::server_verdict::at_plan(self, conn, changes).await?;
        // A server fact like the edition: 2016 has no history retention and
        // no cascading key from a system-versioned table (#1502). Answered,
        // it is a finding, as the edition's is; a failure to ask stays an
        // error (#1630).
        let temporal =
            features::system_versioning::Mssql::unsupported_temporal(conn, changes).await?;
        Ok(ServerLimits { edition, temporal })
    }
}

#[cfg(test)]
mod filegroup_tests {
    use super::*;
    use pbps_mssql::catalog::FilegroupRow;
    use std::collections::BTreeMap;

    /// What the engine answers for a declared name, which it matches under
    /// the database's collation: a name it does not match is simply absent.
    fn held(answers: &[(&'static str, bool, bool, usize)]) -> BTreeMap<&'static str, FilegroupRow> {
        answers
            .iter()
            .map(|&(asked, is_default, is_read_only, alike)| {
                let name = if asked.eq_ignore_ascii_case("primary") {
                    "PRIMARY"
                } else {
                    asked
                };
                (
                    asked,
                    FilegroupRow {
                        name: name.to_owned(),
                        is_default,
                        is_read_only,
                        alike,
                    },
                )
            })
            .collect()
    }

    fn problems_with(schema: &Schema, answers: &[(&'static str, bool, bool, usize)]) -> String {
        filegroup_problems(&declared_filegroups(schema), &held(answers)).join("\n")
    }

    fn problems(schema: &Schema) -> String {
        problems_with(
            schema,
            &[
                ("PRIMARY", true, false, 1),
                ("primary", true, false, 1),
                ("fgx", false, false, 1),
                ("FGX", false, false, 1),
                ("frozen", false, true, 1),
            ],
        )
    }

    fn table_with(table: Option<&str>, index: Option<&str>) -> Schema {
        let mut t = pbps_model::Table {
            filegroup: table.map(pbps_model::Filegroup::new),
            ..Default::default()
        };
        t.indexes.insert(
            "ix".into(),
            pbps_model::Index {
                columns: Vec::new(),
                include: Vec::new(),
                unique: false,
                filter: None,
                method: Default::default(),
                storage_parameters: Default::default(),
                filegroup: index.map(pbps_model::Filegroup::new),
            },
        );
        let mut schema = Schema::default();
        schema.tables.insert("dbo.t".parse().unwrap(), t);
        schema
    }

    /// A declared filegroup must be one the database holds, writable, and not
    /// the default where it would read back as none (#2813, DEC-2813.1).
    #[test]
    fn a_filegroup_the_database_lacks_or_cannot_write_is_refused_by_name() {
        assert_eq!(problems(&table_with(Some("fgx"), Some("FGX"))), "");
        assert_eq!(problems(&table_with(None, None)), "");
        let said = problems(&table_with(Some("nope"), Some("frozen")));
        assert!(
            said.contains(
                "table `dbo.t` names the filegroup `nope`, which this database does not have"
            ),
            "{said}"
        );
        assert!(
            said.contains("index `ix` of `dbo.t` names the filegroup `frozen`, which is read-only"),
            "{said}"
        );
        // Negative: nothing is said of a filegroup that is fine.
        assert!(!problems(&table_with(Some("nope"), Some("fgx"))).contains("`fgx`"));
    }

    /// The default filegroup reads back as none, so naming it on the table, or
    /// on an object whose table is on the default too, never converges; under
    /// a table elsewhere it is the only way to say where the object is.
    #[test]
    fn the_default_filegroup_is_refused_unless_the_table_is_elsewhere() {
        let said = problems(&table_with(Some("PRIMARY"), None));
        assert!(said.contains("the database's default filegroup"), "{said}");
        let said = problems(&table_with(None, Some("primary")));
        assert!(
            said.contains("index `ix` of `dbo.t` names `primary`, the database's default"),
            "{said}"
        );
        assert_eq!(problems(&table_with(Some("fgx"), Some("PRIMARY"))), "");
    }

    /// The engine matches the name under the database's collation, so a name
    /// it does not return is missing here even when it differs from a held
    /// one only in case (a case-sensitive database refuses `ON [fgx]` for
    /// `FGX`, measured), and one it does return is accepted (a
    /// case-insensitive database accepts it). The live test pins the engine's
    /// side of this.
    #[test]
    fn a_name_the_engine_does_not_match_is_missing_whatever_its_case() {
        let case_sensitive = problems_with(
            &table_with(Some("fgx"), Some("FGX")),
            &[("FGX", false, false, 1)],
        );
        assert!(
            case_sensitive.contains(
                "table `dbo.t` names the filegroup `fgx`, which this database does not have"
            ),
            "{case_sensitive}"
        );
        assert!(!case_sensitive.contains("`FGX`"), "{case_sensitive}");
        // Negative: the same declaration, matched, is accepted.
        let case_insensitive = problems_with(
            &table_with(Some("fgx"), Some("FGX")),
            &[("fgx", false, false, 1), ("FGX", false, false, 1)],
        );
        assert_eq!(case_insensitive, "");
    }

    /// The engine's lookup follows the database's collation, which may fold
    /// accents or widths the model does not, so a filegroup it returns under
    /// another spelling is refused by both names; the model's equality (ASCII
    /// case only) decides, and the lookup only confirms.
    #[test]
    fn a_filegroup_the_engine_found_under_another_spelling_is_refused_as_stored() {
        let stored = |asked: &'static str, name: &str| {
            let mut held = BTreeMap::new();
            held.insert(
                asked,
                FilegroupRow {
                    name: name.to_owned(),
                    is_default: false,
                    is_read_only: false,
                    alike: 1,
                },
            );
            filegroup_problems(&declared_filegroups(&table_with(Some(asked), None)), &held)
                .join("\n")
        };
        let said = stored("cafe", "café");
        assert!(
            said.contains(
                "table `dbo.t` names the filegroup `cafe`, but the database's filegroup is `café`; declare it as stored"
            ),
            "{said}"
        );
        // Negative: the same spelling, or one that differs only in ASCII case,
        // is the model's own equality and passes.
        assert_eq!(stored("café", "café"), "");
        assert_eq!(stored("FGX", "fgx"), "");
        // Negative: a non-ASCII case difference is a different name to the model.
        assert!(stored("éast", "Éast").contains("declare it as stored"));
    }

    /// A case-sensitive database may hold `fgx` and `FGX`; the model, which
    /// compares names without case, cannot tell an object on one from an
    /// object on the other, so naming either is refused rather than left to
    /// go unseen at the next change.
    #[test]
    fn filegroups_differing_only_in_case_are_refused_by_name() {
        let said = problems_with(&table_with(Some("fgx"), None), &[("fgx", false, false, 2)]);
        assert!(
            said.contains("names the filegroup `fgx`, but this database holds several that differ only in case"),
            "{said}"
        );
        // Negative: a filegroup that is alone under its name is fine.
        assert_eq!(
            problems_with(&table_with(Some("fgx"), None), &[("fgx", false, false, 1)]),
            ""
        );
    }
}

#[cfg(test)]
mod module_edit_tests {
    use pbps_diff::order::catalog::ModuleEdit;
    use pbps_model::ModuleKind;

    /// The reason a refusal gives about a module's dependents follows what
    /// each engine does to the module (DEC-2563.14, #3410 review): SQL Server
    /// changes every kind in place with `CREATE OR ALTER`, and so drops one
    /// only when the plan drops it.
    #[test]
    fn each_engine_states_how_it_changes_a_module() {
        let mssql = crate::dialect_for(pbps_config::DialectName::Mssql);
        for kind in [
            ModuleKind::Function,
            ModuleKind::Procedure,
            ModuleKind::View,
            ModuleKind::Trigger,
        ] {
            assert_eq!(
                ModuleEdit::of(mssql.as_ref(), kind, false),
                ModuleEdit::InPlace
            );
            assert_eq!(
                ModuleEdit::of(mssql.as_ref(), kind, true),
                ModuleEdit::Dropped
            );
        }
        // Negative: PostgreSQL rebuilds every module, and SQLite has no
        // `ALTER VIEW`, so both keep the rebuild's reason, drops included.
        for dialect in [
            pbps_config::DialectName::Postgres,
            pbps_config::DialectName::Sqlite,
        ] {
            let dialect = crate::dialect_for(dialect);
            for dropped in [false, true] {
                assert_eq!(
                    ModuleEdit::of(dialect.as_ref(), ModuleKind::View, dropped),
                    ModuleEdit::Rebuilt
                );
            }
        }
    }

    /// The whole refusal the scheduler returns names the engine that refused
    /// it: a SQL Server plan is not labelled PostgreSQL (#3410 ready review).
    #[test]
    fn the_scheduler_names_sql_server_and_what_it_could_not_read() {
        use pbps_diff::order::catalog::{Dependent, Holds, Part};
        use pbps_diff::order::deployment::{Sources, schedule};
        use pbps_model::{Change, ChangeSet, IdsFile, Module, ModuleChange, ModuleId, Schema};
        let root: ModuleId = "app.f".parse().unwrap();
        let found: schedule::ModuleDependents = [(
            root.clone(),
            vec![Dependent {
                described: "constraint ck on table app.t".into(),
                holds: Holds::TablePart {
                    table: "app.t".parse().unwrap(),
                    part: Part::Check("ck".into()),
                },
            }],
        )]
        .into();
        let ids = IdsFile::default();
        let declared = Schema::default();
        let annotations = pbps_model::object_ref::Annotations::default();
        let declarations = schedule::Declarations {
            schema: &declared,
            sources: Sources {
                before: pbps_diff::Side {
                    schema: &declared,
                    ids: &ids,
                },
                after: &ids,
            },
            annotations: &annotations,
        };
        let plan = pbps_diff::order::propose(ChangeSet {
            changes: vec![pbps_model::PlannedChange::new(Change::Module(
                ModuleChange::AlterModule {
                    id: root,
                    module: Box::new(Module {
                        kind: ModuleKind::Function,
                        definition: "(@x int) RETURNS int AS BEGIN RETURN @x + 1 END".into(),
                        description: None,
                        options: Default::default(),
                    }),
                    edit: pbps_model::ModuleEdit::Replace,
                    restate: Default::default(),
                },
            ))],
        });
        let mssql = pbps_mssql::Mssql;
        let refused = schedule::schedule_semantic(
            plan,
            &declarations,
            &schedule::Facts::default().with_module_dependents(&found),
            &mssql,
        )
        .map(|_| ())
        .expect_err("an undeclared holder refuses the change")
        .to_string();
        assert!(
            refused.starts_with("module_dependents (SQL Server): `app.f` cannot be changed"),
            "{refused}"
        );
        assert!(!refused.contains("PostgreSQL"), "{refused}");
        // Offline the holders are unread, and the preview says so instead of
        // showing a plan the connected one may grow (#3410 ready review 8).
        let offline = |changes: Vec<pbps_model::PlannedChange>| {
            schedule::schedule_semantic(
                pbps_diff::order::propose(ChangeSet { changes }),
                &declarations,
                &schedule::Facts::default(),
                &mssql,
            )
            .expect("an offline plan is scheduled")
            .skipped
        };
        let edit = pbps_model::PlannedChange::new(Change::Module(ModuleChange::AlterModule {
            id: "app.f".parse().unwrap(),
            module: Box::new(Module {
                kind: ModuleKind::Function,
                definition: "(@x int) RETURNS int AS BEGIN RETURN @x + 2 END".into(),
                description: None,
                options: Default::default(),
            }),
            edit: pbps_model::ModuleEdit::Replace,
            restate: Default::default(),
        }));
        let skipped = offline(vec![edit]);
        assert_eq!(
            skipped.iter().map(|s| s.id()).collect::<Vec<_>>(),
            ["plan.module-dependents-unread"]
        );
        assert!(skipped[0].to_string().contains("changed in place"));
        // Negatives: a plan that changes no module, or only a procedure no
        // DEFAULT or CHECK can call, has nothing unread (ready review 9).
        assert!(offline(Vec::new()).is_empty());
        let procedure = pbps_model::PlannedChange::new(Change::Module(ModuleChange::AlterModule {
            id: "app.p".parse().unwrap(),
            module: Box::new(Module {
                kind: ModuleKind::Procedure,
                definition: "AS SELECT 1".into(),
                description: None,
                options: Default::default(),
            }),
            edit: pbps_model::ModuleEdit::Replace,
            restate: Default::default(),
        }));
        assert!(offline(vec![procedure]).is_empty());
    }
}
