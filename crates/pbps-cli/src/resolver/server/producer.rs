//! Sealing a run's answer into the plan's evidence, and the run's errors.

use super::{Error, ResolvedPlan, ScopeRequest, engine, transitions};
use crate::resolver::contract::{ResolverEngine, Sealable};
use crate::resolver::scope;
use pbps_db::fingerprint::EnvironmentFingerprintKey;
use pbps_model::Hints;
use pbps_model::resolver::{Qualification, ResolverEvidence, ResolverRuntime};
use std::collections::BTreeSet;

pub(super) fn request<D: super::PlanningDialect>(
    base: pbps_diff::Side<'_>,
    desired: pbps_diff::Side<'_>,
    hints: &Hints,
    extras: &[String],
) -> Result<ScopeRequest, Error> {
    // The same plan `pbps_diff::resolver::plan` starts from: without
    // ADR-0013's candidate rebuilds, or the scope qualified here and the
    // grants sealed at the end could describe two different plans.
    let ordinary = engine::ordinary::<D>(base, desired, hints, extras)?;
    let planned = scope::planned_schema_grants(&ordinary).map_err(Error::Scope)?;
    Ok(scope_of(base, desired, planned, extras))
}

/// The scope of a rehearsal on SQL Server: the schemas the base and the
/// declarations name, and no planned grant. The scratch stands for the target
/// as it is now and the plan's own statements make every change to it,
/// grants included, so nothing is replayed into it beforehand (and a plan that
/// changes a role's identity, which the resolver's authorization cannot
/// project, is still one the rehearsal can run). DEC-2379.3.
pub(super) fn request_as_it_stands(
    base: pbps_diff::Side<'_>,
    desired: pbps_diff::Side<'_>,
    extras: &[String],
) -> ScopeRequest {
    scope_of(base, desired, Vec::new(), extras)
}

fn scope_of(
    base: pbps_diff::Side<'_>,
    desired: pbps_diff::Side<'_>,
    planned: Vec<super::PlannedGrant>,
    extras: &[String],
) -> ScopeRequest {
    let mut schemas = BTreeSet::new();
    for schema in [base.schema, desired.schema] {
        // No `..`: a new kind must say here whether its schema enters the scope (#2878).
        let pbps_model::Schema {
            tables,
            modules,
            types,
            // A text search object is created in a schema the scratch must hold, and nothing
            // else of the plan may name that schema: left out, a plan whose only object in
            // a schema was one refused its rehearsal with `schema "app" does not exist`
            // (#3498).
            search,
            // No plan creates, alters or drops a standalone sequence (DEC-2721.1), and the
            // scratch is built without the ones the target holds (DEC-2855.1), so no schema
            // is needed for one. A plan that can create one must name its schema here.
            sequences: _,
            // A package and a role live in no schema.
            extensions: _,
            roles: _,
            // A type's comment is no object of its own.
            type_descriptions: _,
        } = schema;
        schemas.extend(tables.keys().map(|name| name.schema.clone()));
        schemas.extend(modules.keys().map(|id| id.schema().to_owned()));
        schemas.extend(types.keys().map(|name| name.schema().to_owned()));
        schemas.extend(search.keys().map(|name| name.name.schema().to_owned()));
    }
    schemas.extend(planned.iter().map(|grant| grant.schema.clone()));
    ScopeRequest {
        schemas: schemas.into_iter().collect(),
        write_path_extras: extras.to_vec(),
        planned,
    }
}

pub(super) fn fingerprint(
    key: &EnvironmentFingerprintKey,
    rule: &str,
    component: &str,
    bytes: &[u8],
) -> String {
    crate::resolver::sealing::hex(key.fingerprint(rule, component, bytes))
}

/// The qualified scope a resolved plan is sealed against, whichever run
/// qualified it, and what the run observed. Held by value: the seal waits
/// until the caller's ordinary passes have run on the plan, after the
/// scratch is released (#1516).
pub(super) struct Sealing<D: super::PlanningDialect> {
    pub planned: Vec<super::PlannedGrant>,
    /// Unprojected opening target facts.
    pub opening_catalog: pbps_db::resolver::environment::CatalogFacts,
    /// The same read, visibility expected after the plan's grants.
    pub target_catalog: pbps_db::resolver::environment::CatalogFacts,
    pub scratch_catalog: pbps_db::resolver::environment::CatalogFacts,
    pub authorization: <D::Resolver as ResolverEngine>::Authorization,
    pub authorization_condition: Option<<D::Resolver as ResolverEngine>::Condition>,
    pub schemas: Vec<String>,
    pub write_path_extras: Vec<String>,
    pub identity: Identity,
    pub producer: super::ProducerOutcome<D>,
    pub opening: pbps_model::resolver::InputManifest,
}

/// What the evidence says about the run that produced it: the rule that
/// qualified the scope, the scratch build, the channels and the runtime.
pub(super) struct Identity {
    pub rule: &'static str,
    pub resolver_build: String,
    /// Unkeyed; fingerprinted under the environment key here.
    pub channels: String,
    pub runtime: ResolverRuntime,
    /// The planning read's `system_identifier`, unkeyed; fingerprinted
    /// under the environment key here (#1516).
    pub target_cluster: String,
    /// The differences the rule accepted, by name (#1700).
    pub limitations: std::collections::BTreeMap<String, String>,
}

/// Seals `changes`, the plan in its final order, with `proof` over that
/// order.
fn seal_evidence<D: super::PlanningDialect>(
    key: &EnvironmentFingerprintKey,
    sealed: Sealing<D>,
    changes: &pbps_model::ChangeSet,
    proof: pbps_model::resolver::OrderingProof,
    base: pbps_diff::Side<'_>,
    desired: pbps_diff::Side<'_>,
    catalog: Option<&pbps_db::catalog::Pulled>,
) -> Result<ResolverEvidence, Error> {
    let object_grants =
        <D::Resolver as ResolverEngine>::seal_grants(key, changes, desired.ids, catalog)
            .map_err(Error::Scope)?;
    let Sealing {
        planned,
        opening_catalog,
        target_catalog,
        scratch_catalog,
        authorization,
        authorization_condition,
        schemas,
        write_path_extras,
        identity,
        producer,
        opening,
    } = sealed;
    let grants = scope::planned_schema_grants(changes).map_err(Error::Scope)?;
    if grants != planned {
        return Err(Error::Scope(
            "the final ordered grants disagree with the qualified scope".into(),
        ));
    }
    let mut projected = opening_catalog.clone();
    <D::Resolver as ResolverEngine>::project_visibility(
        &authorization,
        &grants,
        &schemas,
        &write_path_extras,
        &mut projected,
    );
    if projected != target_catalog {
        return Err(Error::Scope(
            "the final grant projection disagrees with the qualified target facts".into(),
        ));
    }
    let persisted = scope::persisted_after::<D::Resolver>(
        &authorization,
        key,
        changes,
        object_grants,
        authorization_condition.as_ref(),
    )
    .map_err(Error::Scope)?;
    let compiled_records = producer
        .compiled
        .planning_records()
        .map_err(|error| Error::Binding(error.to_string()))?;
    // Logical ownership records are safe to use before the private raw
    // scratch capture is sealed exactly once under the selected key.
    let opening_records = super::resolution::records(&opening);
    let transitions =
        transitions::derive_for::<D>(changes, base, desired, &opening_records, &compiled_records)?;
    let compiled = producer
        .compiled
        .seal_for_plan()
        .map_err(|error| Error::Binding(format!("final compiled catalog manifest: {error}")))?;
    let catalog = |facts| {
        crate::resolver::sealing::target_catalog_fingerprint(key, facts)
            .map_err(|reason| Error::Scope(reason.into()))
    };
    let planning = crate::resolver::contract::planning_of::<D>()
        .map_err(|unsupported| Error::Binding(unsupported.to_string()))?;
    let qualification = Qualification {
        rule: identity.rule.into(),
        target_environment: catalog(&opening_catalog)?,
        target_environment_after: catalog(&projected)?,
        resolver_environment: catalog(&scratch_catalog)?,
        target_build: producer.opening_build,
        resolver_build: identity.resolver_build,
        channels: fingerprint(
            key,
            planning.channels_rule,
            "qualified-connections",
            identity.channels.as_bytes(),
        ),
        authorization: {
            let ResolverRuntime::Scratch { layout, .. } = &identity.runtime;
            (planning.reproduction)(*layout)
        },
        runtime: identity.runtime,
        target_cluster: fingerprint(
            key,
            planning.cluster.rule,
            planning.cluster.component,
            identity.target_cluster.as_bytes(),
        ),
        limitations: identity
            .limitations
            .into_iter()
            .map(|(name, description)| (name.into(), description.into()))
            .collect(),
        target_scope: pbps_model::resolver::TargetScope {
            schemas: schemas.clone(),
            write_path_extras: write_path_extras.clone(),
        },
    };
    ResolverEvidence::new(
        changes,
        qualification,
        persisted,
        opening,
        &compiled,
        producer.surfaces,
        transitions,
        proof,
    )
    .map_err(|error| Error::Binding(format!("closing evidence projection: {error}")))
}

/// A run's answer before its evidence is sealed (#1516). The run is over and
/// its scratch released. The caller runs its ordinary passes on
/// [`Unsealed::changes`], [rechecks](Unsealed::recheck) the target, then
/// [seals](Rechecked::seal) the plan in its final order, so the sealed order
/// already holds whatever those passes added or moved (DEC-1516.1).
pub struct Unsealed<D: super::PlanningDialect = pbps_pg::Postgres> {
    pub(super) key: EnvironmentFingerprintKey,
    pub(super) ordered: pbps_diff::resolver::Ordered<pbps_diff::order::Canonical<D>>,
    pub(super) sealing: Sealing<D>,
    pub(super) opening: Opening<D>,
}

/// What the run read on the target, for the publication recheck.
pub(super) struct Opening<D: super::PlanningDialect> {
    pub history: <D::Resolver as ResolverEngine>::History,
    pub request: ScopeRequest,
    pub scope_schemas: Vec<String>,
    /// The opening capture: its scope, which holds the externals file's staged
    /// objects, and its dropped signatures are captured again.
    pub current: <D::Resolver as ResolverEngine>::CapturedInputs,
    /// The `system_identifier` the planning read recorded (DEC-1685.1).
    pub planned_identity: String,
}

impl<D: super::PlanningDialect> Unsealed<D> {
    /// The plan in the resolver's own order.
    pub fn changes(&self) -> &pbps_diff::order::CanonicalPlan<D> {
        &self.ordered.changes
    }

    /// The bindings the run captured, which ordered [`Self::changes`]. Later
    /// passes that order the plan again take them too (DEC-2143.8).
    pub fn captured(&self) -> &pbps_model::operation::Captured {
        &self.sealing.producer.captured
    }

    /// The fresh pre-publication recheck (#1516). The session must reach
    /// the cluster the planning read recorded (DEC-1685.1). The target's
    /// reported facts and its deployer's authorization are read again and
    /// must equal the run's opening read. The opening capture's scope,
    /// which holds the objects the externals file staged, is captured afresh and
    /// must equal it. Any difference refuses: the evidence would describe
    /// a target that is no longer there.
    ///
    /// The run moves into the [`Rechecked`] it returns, the one value that
    /// can seal it: a recheck of one run cannot seal another (#1516
    /// review). A refusal hands the run back with its reason.
    pub async fn recheck(
        self,
        target: &mut pbps_db::Conn,
    ) -> Result<Rechecked<D>, Box<Refused<D>>> {
        match self.differences(target).await {
            Ok(changed) if changed.is_empty() => {
                // The caller can still add grant steps in its final passes.
                // Retain one private canonical snapshot, then seal only the
                // final plan's selected questions; none enters binding inputs.
                let grants = match <D::Resolver as ResolverEngine>::retain_grants(target).await {
                    Ok(grants) => grants,
                    Err(error) => {
                        return Err(Box::new(Refused {
                            error,
                            unsealed: self,
                        }));
                    }
                };
                Ok(Rechecked(self, grants))
            }
            Ok(changed) => Err(Box::new(Refused {
                error: Error::Changed(changed),
                unsealed: self,
            })),
            Err(error) => Err(Box::new(Refused {
                error,
                unsealed: self,
            })),
        }
    }

    /// What the recheck finds changed since the run's opening read.
    async fn differences(&self, target: &mut pbps_db::Conn) -> Result<Vec<String>, Error> {
        let read = |what: &'static str| {
            move |error: pbps_db::DbError| Error::Read(format!("the recheck's {what}: {error}"))
        };
        let identity = <D::Resolver as ResolverEngine>::target_identity(target)
            .await
            .map_err(read("cluster identity"))?;
        if identity != self.opening.planned_identity {
            return Ok(vec![
                "the recheck reached another cluster than the planning read".into(),
            ]);
        }
        let request = &self.opening.request;
        let (catalog, authorization, history) =
            <D::Resolver as ResolverEngine>::read_target_with_history(
                target,
                &request.schemas,
                &request.write_path_extras,
                &self.opening.scope_schemas,
                &request.planned,
            )
            .await
            .map_err(read("analysis scope"))?;
        #[cfg(test)]
        let catalog = {
            let mut catalog = catalog;
            if let Ok(Some(build)) = RECHECK_BUILD.try_with(Clone::clone) {
                catalog.observations.insert(
                    "server_version".into(),
                    pbps_db::resolver::Observation::Observed { value: build },
                );
            }
            catalog
        };
        let mut changed = Vec::new();
        if catalog != self.sealing.opening_catalog {
            changed.push("the target's reported facts".to_owned());
        }
        if !<D::Resolver as ResolverEngine>::same_context(
            &authorization,
            &self.sealing.authorization,
        ) {
            changed.push("the target deployer's authorization".to_owned());
        }
        if let Some(condition) = &self.sealing.authorization_condition
            && !<D::Resolver as ResolverEngine>::recheck_condition(condition, target)
                .await
                .map_err(read("authorization condition"))?
        {
            changed.push("the target's staged authorization condition".into());
        }
        changed.extend(
            <D::Resolver as ResolverEngine>::history_differences(&self.opening.history, &history)
                .map_err(read("catalog history"))?,
        );
        let differences = <D::Resolver as ResolverEngine>::recapture(target, &self.opening.current)
            .await
            .map_err(|error| Error::Read(format!("the recheck's capture: {error}")))?;
        changed.extend(differences.iter().map(|difference| {
            let change = serde_json::to_value(difference.change)
                .ok()
                .and_then(|v| v.as_str().map(str::to_owned))
                .unwrap_or_default();
            match &difference.object {
                Some(object) => format!(
                    "{} ({change})",
                    object.unnamed_diagnostic().unwrap_or_else(|| format!(
                        "{} {}",
                        object.class,
                        object.name.join(".")
                    ))
                ),
                None => format!("the capture's {change}"),
            }
        }));
        Ok(changed)
    }
}

/// A run whose target passed the publication recheck. Made only by
/// [`Unsealed::recheck`], and the only way to seal: a plan cannot be
/// sealed, and so cannot be published, past a recheck it skipped (#1516).
///
/// It holds the run it rechecked, so one run's recheck cannot seal another
/// (#1516 review). A run has no seal of its own to hand a proof to:
/// ```compile_fail,E0599
/// use pbps_cli::resolver::server::{Rechecked, Unsealed};
/// fn reuse(proof: Rechecked, other: Unsealed) {
///     let _ = other.seal(proof, todo!(), todo!(), todo!());
/// }
/// ```
/// and no proof is made around a run outside the recheck:
/// ```compile_fail,E0423
/// use pbps_cli::resolver::server::{Rechecked, Unsealed};
/// fn forge(other: Unsealed) -> Rechecked {
///     Rechecked(other)
/// }
/// ```
pub struct Rechecked<D: super::PlanningDialect = pbps_pg::Postgres>(
    Unsealed<D>,
    Option<Box<pbps_db::catalog::Pulled>>,
);

impl<D: super::PlanningDialect> Rechecked<D> {
    /// Seals `changes`, the resolver's plan after the caller's passes. Every
    /// edge the resolver ordered must still hold in the final order, and no
    /// change it ordered may be gone: a pass that undoes the resolver's
    /// order is a defect, refused here rather than sealed (#1516).
    pub fn seal(
        self,
        changes: pbps_diff::order::CanonicalPlan<D>,
        base: pbps_diff::Side<'_>,
        desired: pbps_diff::Side<'_>,
    ) -> Result<ResolvedPlan<pbps_diff::order::Canonical<D>>, Error> {
        let Rechecked(run, grants) = self;
        let changes =
            pbps_diff::order::resolver_remap::finish(&run.ordered.changes, changes, describe)
                .map_err(Error::Binding)?;
        let evidence = seal_evidence::<D>(
            &run.key,
            run.sealing,
            changes.changes(),
            changes.proof().clone(),
            base,
            desired,
            grants.as_deref(),
        )?;
        Ok(ResolvedPlan { changes, evidence })
    }

    /// Remap the resolver's evidence over the finished connected sequence.
    pub fn seal_finished(
        self,
        changes: pbps_diff::order::finish::FinishedPlan<D>,
        base: pbps_diff::Side<'_>,
        desired: pbps_diff::Side<'_>,
    ) -> Result<(pbps_diff::order::finish::FinishedPlan<D>, ResolverEvidence), Error> {
        let Rechecked(run, grants) = self;
        let changes =
            pbps_diff::order::finish::remap_resolver(&run.ordered.changes, changes, describe)
                .map_err(Error::Binding)?;
        let evidence = seal_evidence::<D>(
            &run.key,
            run.sealing,
            changes.changes(),
            changes.proof().clone(),
            base,
            desired,
            grants.as_deref(),
        )?;
        Ok((changes, evidence))
    }

    /// The plan in the resolver's own order.
    pub fn changes(&self) -> &pbps_diff::order::CanonicalPlan<D> {
        self.0.changes()
    }
}

/// A recheck that did not pass: why, and the run it leaves unsealed.
pub struct Refused<D: super::PlanningDialect = pbps_pg::Postgres> {
    pub error: Error,
    pub unsealed: Unsealed<D>,
}

#[cfg(test)]
tokio::task_local! {
    /// The build string the target reports to a test's recheck: a minor
    /// upgrade between the run and the recheck, which the pinned servers
    /// cannot perform (#1700).
    pub(super) static RECHECK_BUILD: Option<String>;
}

/// The test seam over the one remap, which lives in the ordering owner
/// (`pbps_diff::order::resolver_remap`); there is no second copy to keep in
/// step with it.
#[cfg(test)]
fn remap(
    before: &pbps_model::ChangeSet,
    after: &pbps_model::ChangeSet,
    edges: &BTreeSet<pbps_model::resolver::OrderEdge>,
) -> Result<BTreeSet<pbps_model::resolver::OrderEdge>, Error> {
    pbps_diff::order::resolver_remap::remap(before, after, edges, describe).map_err(Error::Binding)
}

/// A change as a refusal names it: its kind and what it acts on.
fn describe(change: &pbps_model::Change) -> String {
    let op = serde_json::to_value(change)
        .ok()
        .and_then(|v| v.get("op").and_then(|op| op.as_str()).map(str::to_owned))
        .unwrap_or_default();
    format!("{op} {}", pbps_model::escape::Escaped(&change.subject()))
}

/// What stopped a production run before it returned evidence (#1514).
#[derive(Debug, thiserror::Error)]
pub enum ProduceError {
    #[error("the resolver profile could not be acquired: {0}")]
    Acquire(String),
    /// The run refused; nothing it owned is left behind.
    #[error("{0}")]
    Run(#[source] Error),
    /// Cleanup was not confirmed: these exact names may remain.
    #[error("the resolver run's cleanup was not confirmed; remove exactly: {}", .0.join(", "))]
    Cleanup(Vec<String>),
}

#[cfg(test)]
mod remap_tests {
    use super::{Error, remap};
    use pbps_model::RoleChange;
    use pbps_model::resolver::{OrderEdge, OrderReason};
    use pbps_model::{Change, ChangeSet, PlannedChange, Uid, UidKind};
    use std::collections::BTreeSet;

    fn role(name: &str) -> PlannedChange {
        PlannedChange::new(Change::Role(RoleChange::CreateRole {
            uid: Uid::generate(UidKind::Role),
            name: name.into(),
        }))
    }

    fn set(changes: &[&PlannedChange]) -> ChangeSet {
        ChangeSet {
            changes: changes.iter().map(|&c| c.clone()).collect(),
        }
    }

    fn edge(before: usize, after: usize) -> OrderEdge {
        OrderEdge {
            before,
            after,
            reason: OrderReason::Binding,
        }
    }

    #[test]
    fn a_pass_that_adds_and_moves_changes_keeps_each_edge_at_its_new_places() {
        let (a, b, added) = (role("a"), role("b"), role("added"));
        let edges = remap(
            &set(&[&a, &b]),
            &set(&[&added, &a, &b]),
            &BTreeSet::from([edge(0, 1)]),
        )
        .unwrap();
        assert_eq!(edges, BTreeSet::from([edge(1, 2)]));
    }

    /// #1516 review: the connected plan fills a dropped role's members
    /// from the target; the drop is still the one the resolver ordered.
    /// Negative: another role's drop is not it.
    #[test]
    fn a_dropped_roles_members_filled_in_keep_its_edges() {
        let uid = Uid::generate(UidKind::Role);
        let drop = |name: &str, members: &[&str]| {
            PlannedChange::new(Change::Role(RoleChange::DropRole {
                uid: uid.clone(),
                name: name.into(),
                members: members.iter().map(|&m| m.into()).collect(),
            }))
        };
        let a = role("a");
        let (resolved, filled) = (drop("old", &[]), drop("old", &["alice"]));
        let edges = remap(
            &set(&[&resolved, &a]),
            &set(&[&filled, &a]),
            &BTreeSet::from([edge(0, 1)]),
        )
        .unwrap();
        assert_eq!(edges, BTreeSet::from([edge(0, 1)]));
        let other = drop("other", &["alice"]);
        assert!(
            remap(
                &set(&[&resolved, &a]),
                &set(&[&other, &a]),
                &BTreeSet::new()
            )
            .is_err()
        );
    }

    #[test]
    fn a_pass_that_removes_a_change_the_resolver_ordered_is_refused() {
        let (a, b) = (role("a"), role("b"));
        let refused = remap(&set(&[&a, &b]), &set(&[&b]), &BTreeSet::from([edge(0, 1)]));
        assert!(
            matches!(&refused, Err(Error::Binding(why)) if why.contains("removed") && why.contains("role a")),
            "{refused:?}"
        );
    }

    #[test]
    fn a_pass_that_reverses_a_resolver_edge_is_refused() {
        let (a, b) = (role("a"), role("b"));
        let refused = remap(
            &set(&[&a, &b]),
            &set(&[&b, &a]),
            &BTreeSet::from([edge(0, 1)]),
        );
        assert!(
            matches!(&refused, Err(Error::Binding(why)) if why.contains("role b") && why.contains("role a")),
            "{refused:?}"
        );
        // Negative: the same swap with no edge between them is a free move.
        assert!(
            remap(&set(&[&a, &b]), &set(&[&b, &a]), &BTreeSet::new())
                .unwrap()
                .is_empty()
        );
    }
}

#[cfg(test)]
mod scope_tests {
    use super::{request_as_it_stands, scope_of};
    use pbps_model::{IdsFile, Schema, SearchKind, SearchObject, SearchRef, TableName};

    fn dictionary(name: &str) -> (SearchRef, SearchObject) {
        (
            SearchRef::new(SearchKind::Dictionary, name.parse().unwrap()),
            SearchObject::Dictionary {
                template: "pg_catalog.simple".parse().unwrap(),
                options: Default::default(),
            },
        )
    }

    fn schemas_of(base: &Schema, desired: &Schema) -> Vec<String> {
        let ids = IdsFile::default();
        let side = |schema| pbps_diff::Side { schema, ids: &ids };
        scope_of(side(base), side(desired), Vec::new(), &[]).schemas
    }

    /// The scratch holds the schemas of the scope, so a text search object must put its schema
    /// there, on the target's side and the declared one alike (#3498).
    #[test]
    fn the_scope_names_the_schema_of_a_text_search_object_on_either_side() {
        let mut desired = Schema::default();
        let (name, object) = dictionary("srch.d");
        desired.search.insert(name, object);
        let mut base = Schema::default();
        let (name, object) = dictionary("held.d");
        base.search.insert(name, object);
        assert_eq!(schemas_of(&base, &desired), ["held", "srch"]);
    }

    /// Negative: a schema nothing declared, a sequence's schema (no plan creates one) and a
    /// schema named once however many objects it holds, are not added to the scope.
    #[test]
    fn the_scope_names_no_schema_nothing_in_the_plan_lives_in() {
        let mut desired = Schema::default();
        desired
            .tables
            .insert(TableName::new("app", "t"), Default::default());
        for name in ["app.a", "app.b"] {
            let (name, object) = dictionary(name);
            desired.search.insert(name, object);
        }
        desired.sequences.insert(
            "seq.s".parse().unwrap(),
            pbps_model::Sequence {
                ty: pbps_model::ColumnType::simple("bigint"),
                start: 1,
                increment: 1,
                options: Default::default(),
            },
        );
        let named = schemas_of(&Schema::default(), &desired);
        assert_eq!(named, ["app"]);
        assert!(schemas_of(&Schema::default(), &Schema::default()).is_empty());
        assert_eq!(
            request_as_it_stands(
                pbps_diff::Side {
                    schema: &Schema::default(),
                    ids: &IdsFile::default()
                },
                pbps_diff::Side {
                    schema: &desired,
                    ids: &IdsFile::default()
                },
                &[]
            )
            .schemas,
            ["app"]
        );
    }
}
