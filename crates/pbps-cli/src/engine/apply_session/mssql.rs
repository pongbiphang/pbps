use super::*;

impl ApplySession for pbps_mssql::Mssql {
    type State = Transaction<Self>;
    fn state<'s>(&self, state: &'s mut Self::State) -> &'s mut Transaction<Self> {
        state
    }
    fn evidence<'s>(&self, state: &'s Self::State) -> &'s Transaction<Self> {
        state
    }
    /// Every rename in a plan, as the objects they are renamed *from* — the name
    /// the catalog still knows them by. A module rename is a drop plus a create,
    /// and SQL Server asks the drop side through the rename-impact query.
    fn rename_targets(&self, names: &pbps_model::plan_names::PlanNames<'_>) -> Vec<RenameTarget> {
        pbps_mssql::impact::rename_targets(names)
    }
    async fn drop_blockers(
        &self,
        conn: &mut Conn,
        plan: &pbps_model::SavedPlan,
        stored: &Schema,
        stored_ids: &IdsFile,
        _label: &str,
    ) -> anyhow::Result<()> {
        plan_session::mssql::check_drop_blockers(conn, &plan.changes, &plan.ids, stored, stored_ids)
            .await
            .map(|_| ())
    }
    async fn preflight_limits(
        &self,
        conn: &mut Conn,
        plan: &pbps_model::SavedPlan,
    ) -> Result<EditionVerdict, anyhow::Error> {
        // The edition, asked again. `plan --db` checked it, but nothing binds a
        // saved plan to an environment: the same file can be applied to a different
        // server, or to the same one after an edition change, and an `ONLINE = ON`
        // statement rejected halfway through an apply is precisely what the check
        // at plan time exists to prevent (ADR-0003).
        features::server_verdict::at_apply(self, conn, &plan.changes).await
    }
    async fn requirement(
        &self,
        conn: &mut Conn,
        _admission: &RoutineAdmission,
        table: &TableName,
        predicate: &str,
    ) -> anyhow::Result<BTreeSet<pbps_model::ColumnName>> {
        Box::pin(pbps_mssql::drop_requirements::vet(conn, table, predicate))
            .await
            .map_err(anyhow::Error::msg)
    }
    async fn check_drop_requirement(
        &self,
        conn: &mut Conn,
        _admission: &RoutineAdmission,
        statement: &pbps_dialect::Statement,
    ) -> Result<(), DbError> {
        let Some(guard) = &statement.drop_guard else {
            return Ok(());
        };
        Box::pin(pbps_mssql::drop_requirements::check(conn, guard))
            .await
            .map_err(DbError::Refused)
    }
    async fn rename_report(
        &self,
        conn: &mut Conn,
        target: &RenameTarget,
    ) -> Result<ImpactReport, ImpactError> {
        pbps_mssql::impact::rename_impact(conn, target).await
    }
    /// Not asked here: SQL Server stores module text and `sp_rename` does not touch it (`pbps_mssql::impact`), so no module is rewritten under the declarations.
    async fn refuse_unfollowed_renames(
        &self,
        _conn: &mut Conn,
        _plan: &pbps_model::SavedPlan,
        _stored: &Schema,
        _stored_ids: &IdsFile,
        _label: &str,
    ) -> anyhow::Result<()> {
        Ok(())
    }
    async fn removed_name_matches(
        &self,
        conn: &mut Conn,
        wanted: &[TableName],
        observed: &[TableName],
    ) -> anyhow::Result<Vec<TableName>> {
        Ok(pbps_mssql::catalog::matching_table_names(conn, wanted, observed).await?)
    }
    async fn check_module_dependency_facts(
        &self,
        conn: &mut Conn,
        changes: &ChangeSet,
        names: pbps_model::plan_names::PlanNames<'_>,
        stored: &Schema,
        stored_ids: &IdsFile,
    ) -> anyhow::Result<()> {
        let found = plan_session::mssql::module_dependents(conn, changes).await?;
        refuse_unaccounted_dependents(
            "SQL Server",
            true,
            changes,
            &found,
            names,
            stored,
            stored_ids,
        )
    }
}
