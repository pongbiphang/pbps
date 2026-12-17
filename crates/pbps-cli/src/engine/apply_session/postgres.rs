use super::*;

impl ApplySession for pbps_pg::Postgres {
    type State = Transaction<Self>;
    fn state<'s>(&self, state: &'s mut Self::State) -> &'s mut Transaction<Self> {
        state
    }
    fn evidence<'s>(&self, state: &'s Self::State) -> &'s Transaction<Self> {
        state
    }
    /// Every rename in a plan, as the objects they are renamed *from* — the name
    /// the catalog still knows them by. A module rename is a drop plus a create,
    /// and only SQL Server asks the drop side through the rename-impact query.
    fn rename_targets(&self, names: &pbps_model::plan_names::PlanNames<'_>) -> Vec<RenameTarget> {
        pbps_pg::impact::rename_targets(names)
    }
    async fn drop_blockers(
        &self,
        conn: &mut Conn,
        plan: &pbps_model::SavedPlan,
        stored: &Schema,
        stored_ids: &IdsFile,
        label: &str,
    ) -> anyhow::Result<()> {
        let names = pbps_model::plan_names::PlanNames::of(&plan.changes.changes, &plan.ids)?;
        drop_checks(conn, names, plan, stored, stored_ids, label).await
    }
    /// The two questions of a fresh run over one name history: the rename check
    /// borrows it, then the drop check takes it, so the index of every table and
    /// column of the plan is built once and not once for each. The rename check
    /// comes first, as at plan time. A module a rename rewrites and the plan does
    /// not restate would only be found by the comparison after the statements ran
    /// (#3325).
    async fn fresh_run_questions(
        &self,
        conn: &mut Conn,
        plan: &pbps_model::SavedPlan,
        stored: &Schema,
        stored_ids: &IdsFile,
        label: &str,
    ) -> anyhow::Result<()> {
        let names = pbps_model::plan_names::PlanNames::of(&plan.changes.changes, &plan.ids)?;
        plan_session::postgres::check_renamed_modules(
            conn,
            &names,
            &plan.changes,
            pbps_diff::Side {
                schema: stored,
                ids: stored_ids,
            },
            label,
        )
        .await?;
        drop_checks(conn, names, plan, stored, stored_ids, label).await
    }
    /// Fresh runs ask it through [`Self::fresh_run_questions`], which shares the
    /// name history with the drop check; asked alone it builds its own.
    async fn refuse_unfollowed_renames(
        &self,
        conn: &mut Conn,
        plan: &pbps_model::SavedPlan,
        stored: &Schema,
        stored_ids: &IdsFile,
        label: &str,
    ) -> anyhow::Result<()> {
        let names = pbps_model::plan_names::PlanNames::of(&plan.changes.changes, &plan.ids)?;
        plan_session::postgres::check_renamed_modules(
            conn,
            &names,
            &plan.changes,
            pbps_diff::Side {
                schema: stored,
                ids: stored_ids,
            },
            label,
        )
        .await
    }
    async fn preflight_limits(
        &self,
        conn: &mut Conn,
        plan: &pbps_model::SavedPlan,
    ) -> Result<EditionVerdict, anyhow::Error> {
        // A publication can list the table between the plan and this apply (#1489).
        features::unlogged_relations::refuse(
            self,
            conn,
            &plan.changes,
            &plan.ids,
            plan.mode.is_staged(),
        )
        .await?;
        features::server_verdict::at_apply(self, conn, &plan.changes).await
    }
    async fn requirement(
        &self,
        conn: &mut Conn,
        admission: &RoutineAdmission,
        table: &TableName,
        predicate: &str,
    ) -> anyhow::Result<BTreeSet<pbps_model::ColumnName>> {
        pbps_pg::input_path::vet_requirement(
            conn,
            admission,
            pbps_db::TransactionOwner::OwnTransaction,
            table,
            predicate,
        )
        .await
        .map_err(anyhow::Error::msg)
    }
    async fn check_drop_requirement(
        &self,
        conn: &mut Conn,
        admission: &RoutineAdmission,
        statement: &pbps_dialect::Statement,
    ) -> Result<(), DbError> {
        let Some(guard) = &statement.drop_guard else {
            return Ok(());
        };
        pbps_pg::drop_requirements::check(conn, admission, guard)
            .await
            .map_err(DbError::Refused)
    }
    async fn rename_report(
        &self,
        conn: &mut Conn,
        target: &RenameTarget,
    ) -> Result<ImpactReport, ImpactError> {
        pbps_pg::impact::rename_impact(conn, target).await
    }
    async fn removed_name_matches(
        &self,
        _conn: &mut Conn,
        wanted: &[TableName],
        observed: &[TableName],
    ) -> anyhow::Result<Vec<TableName>> {
        Ok(pbps_pg::catalog::matching_table_names(wanted, observed))
    }
    async fn check_module_dependency_facts(
        &self,
        conn: &mut Conn,
        changes: &ChangeSet,
        names: pbps_model::plan_names::PlanNames<'_>,
        stored: &Schema,
        stored_ids: &IdsFile,
    ) -> anyhow::Result<()> {
        let found = plan_session::postgres::module_dependents(conn, changes).await?;
        refuse_unaccounted_dependents(
            "PostgreSQL",
            false,
            changes,
            &found,
            names,
            stored,
            stored_ids,
        )
    }
}

/// What `drop_blockers` asks, over a name history the caller built.
async fn drop_checks(
    conn: &mut Conn,
    names: pbps_model::plan_names::PlanNames<'_>,
    plan: &pbps_model::SavedPlan,
    stored: &Schema,
    stored_ids: &IdsFile,
    label: &str,
) -> anyhow::Result<()> {
    plan_session::postgres::check_drop_blockers(conn, names, stored, stored_ids).await?;
    // A part the managed read leaves out can appear after the plan was
    // made, and nothing above sees it (DEC-3286.1).
    plan_session::postgres::check_left_out_parts(
        conn,
        &plan.changes,
        &plan.ids,
        pbps_diff::Side {
            schema: stored,
            ids: stored_ids,
        },
        label,
    )
    .await
}
