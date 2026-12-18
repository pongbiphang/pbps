//! A required artifact contract; neither an optional metadata bag nor a
//! `verified` flag. Runtime qualification belongs to its connected producer.

use super::manifest::hex;
use super::{
    InputManifest, ManifestError, ObjectTransition, OrderError, OrderingProof, SurfaceResolution,
};
use crate::ColumnChange;
use crate::ConstraintChange;
use crate::IndexChange;
use crate::ModuleChange;
use crate::TableChange;
use crate::{Change, ChangeSet};
use schemars::JsonSchema;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    content = "evidence",
    rename_all = "kebab-case",
    deny_unknown_fields
)]
pub enum PlanAnalysis {
    Ordinary,
    Resolved(Box<ResolverEvidence>),
}

/// The keyed-fingerprint design declassifies fingerprints, not external
/// plaintext (DEC-952.1). There is no caller-selected public/private boolean.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum EvidenceHandling {
    KeyedFingerprints,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum ResolverRuntime {
    /// A scratch engine the operator vouches for: nothing about it was
    /// measured, and the evidence claims no image digest, containment or
    /// build (DEC-1528.1). The measured runtimes that once stood beside it
    /// are gone (#1636), so a plan naming one no longer reads.
    Scratch {
        /// The `pbps.yml` resolver entry that ran, so a reviewer of the plan
        /// alone can tell which configuration produced it (#1517).
        entry: crate::Text,
        scratch: ScratchSource,
        /// Whether the run made its scratch database or used one supplied.
        layout: ScratchLayout,
        /// Whether the baseline's writes outside the scratch database were
        /// refused or allowed (#1674).
        outside_writes: OutsideWrites,
        /// Omitted only for legacy PostgreSQL evidence. A SQL Server reader
        /// must require an applicable value; absence is never consent (#2270).
        #[serde(default, skip_serializing_if = "SameInstance::is_not_applicable")]
        same_instance: SameInstance,
        /// Observed rehearsal placement, distinct from file-admission policy.
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        dependencies: BTreeMap<crate::dependency::DependencyName, DependencyPlacement>,
    },
}

/// How this run supplied one declared cross-database dependency (DEC-2376.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum DependencyPlacement {
    Bound {},
    Companion { shape: DependencyShape },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum DependencyShape {
    Compared,
    Declared,
}

impl ResolverRuntime {
    /// Artifact admission compares exact key sets. Absence never means bound,
    /// and another engine cannot carry a SQL Server rehearsal record.
    pub fn validate_dependencies<'a>(
        &self,
        dialect: &str,
        declared: impl IntoIterator<Item = &'a crate::dependency::DependencyName>,
    ) -> Result<(), EvidenceError> {
        let Self::Scratch { dependencies, .. } = self;
        if dialect != "mssql" {
            if !dependencies.is_empty() {
                return Err(EvidenceError::Placement(
                    "dependency placement belongs to SQL Server".into(),
                ));
            }
            return Ok(());
        }
        let declared: BTreeSet<_> = declared.into_iter().collect();
        for name in &declared {
            if !dependencies.contains_key(*name) {
                return Err(EvidenceError::Placement(format!(
                    "dependency `{}` has no placement record",
                    name.shown()
                )));
            }
        }
        for name in dependencies.keys() {
            if !declared.contains(name) {
                return Err(EvidenceError::Placement(format!(
                    "dependency `{}` has an extra placement record",
                    name.shown()
                )));
            }
        }
        Ok(())
    }
}

/// How the run held its scratch database (#1517).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum ScratchLayout {
    /// A login and database the run created, and dropped after it.
    RunOwned,
    /// The database the entry's connection names, emptied after the run.
    Supplied,
}

/// Where the resolver's scratch came from.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum ScratchSource {
    /// A server the operator supplied. A struct variant, not a unit one:
    /// serde's internally tagged unit variant drops fields it does not
    /// know, where this one refuses them (#1843 review).
    Server {},
    /// A container pbps started for the run and removed after it, from this
    /// image reference as configured. Unverified: no digest is claimed, and
    /// the content behind a tag can change (#1674).
    Docker { image: crate::Text },
}

/// What a baseline was allowed to change outside the scratch database.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum OutsideWrites {
    Refused,
    Allowed,
}

/// Applicability is separate from consent, preserving legacy PostgreSQL bytes.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize, JsonSchema,
)]
#[serde(rename_all = "kebab-case")]
pub enum SameInstance {
    #[default]
    NotApplicable,
    Refused,
    Allowed,
}

impl SameInstance {
    pub fn is_not_applicable(&self) -> bool {
        *self == Self::NotApplicable
    }
}

/// The identity used to compile supported resolver evidence.
/// Target-side authorization fingerprints still describe their own checks;
/// they cannot prove that a supplied scratch login reproduced the deployer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AuthorizationReproduction {
    Reproduced,
    LoginStandin,
}

impl AuthorizationReproduction {
    pub fn for_postgres_layout(layout: ScratchLayout) -> Self {
        match layout {
            ScratchLayout::RunOwned => Self::Reproduced,
            ScratchLayout::Supplied => Self::LoginStandin,
        }
    }

    /// What a qualification under `rule` must claim for its layout. A supplied
    /// PostgreSQL database compiles as its own login; SQL Server enters a
    /// sandbox user that reproduces the deployer under either layout, so its
    /// evidence claims `Reproduced` or is not its evidence (DEC-2143.2).
    pub fn expected(rule: &str, layout: ScratchLayout) -> Self {
        if rule.starts_with("mssql-") {
            Self::Reproduced
        } else {
            Self::for_postgres_layout(layout)
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Reproduced => "reproduced",
            Self::LoginStandin => "login_standin",
        }
    }
}

/// Environment-keyed fingerprints of the complete qualified observations.
/// Paths, source-bearing settings and executable metadata are not exported.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Qualification {
    pub rule: String,
    /// Raw opening target catalog facts, before any approved grant projection.
    pub target_environment: String,
    /// The same observation after projecting exactly the ordered approved grants.
    pub target_environment_after: String,
    pub resolver_environment: String,
    pub target_build: String,
    pub resolver_build: String,
    pub channels: String,
    pub runtime: ResolverRuntime,
    /// Required even when authorization was reproduced: absence cannot hide
    /// the supplied-login limitation in a saved artifact (#2570).
    pub authorization: AuthorizationReproduction,
    /// The `system_identifier` the planning read recorded, keyed with the
    /// project key as the other fingerprints are, never in clear (#1516).
    /// The publication recheck holds its session to it, and apply holds
    /// its own (#616): one target name can reach another cluster
    /// (DEC-1685.1).
    pub target_cluster: String,
    /// The differences the rule accepted as named limitations rather than
    /// refusing them, such as a differing build string (DEC-1672.1): each
    /// name, with what it means (#1700).
    pub limitations: BTreeMap<crate::Text, crate::Text>,
    /// What the target facts above answer, for apply to ask again (#616).
    pub target_scope: TargetScope,
}

/// The read the target's facts were sealed from: the schemas the plan
/// reads and writes, and the extras its write path appends after each.
/// Apply asks the same question; another one would fingerprint other facts
/// and refuse an unchanged target (#616). Schema names only, which the
/// plan's changes name anyway.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TargetScope {
    pub schemas: Vec<String>,
    pub write_path_extras: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AuthorizationCondition {
    pub rule: String,
    pub before: String,
    pub after: String,
    /// Exactly the approved authorization-changing steps. The adapter derives
    /// `after` at planning time; apply checks it and never projects new grants.
    pub changes: BTreeSet<usize>,
    /// Typed, environment-keyed ACL postconditions, never binding inputs.
    /// Old evidence can deserialize so its version receives a named refusal;
    /// current evidence must cover every object grant in the approved plan.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub object_grants: Vec<super::AuthorizationGrant>,
}

/// This version covers creation-time bindings only; a runtime-bound body is
/// an explicit limitation, retained in each manifest, never a verified body.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum BindingCoverage {
    CreationTimeV1,
}

/// The evidence format this build writes and reads. 3 adds the target's
/// cluster identity and the accepted limitations to the qualification
/// (#1516, #1700); 4, the resolver entry and scratch layout to the runtime
/// (#1517); 6, the declared type as a surface of its own (#2407); 7,
/// independently keyed object-grant postconditions (#1454); 8, whether
/// PostgreSQL compiled as the deployer or a supplied login stand-in (#2570).
pub const EVIDENCE_VERSION: u32 = 8;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ResolverEvidence {
    version: u32,
    handling: EvidenceHandling,
    coverage: BindingCoverage,
    qualification: Qualification,
    authorization: AuthorizationCondition,
    before: InputManifest,
    after: InputManifest,
    surfaces: Vec<SurfaceResolution>,
    transitions: Vec<ObjectTransition>,
    ordering: OrderingProof,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum EvidenceError {
    #[error("invalid resolver dependency placement: {0}")]
    Placement(String),
    #[error("unsupported resolver evidence version or qualification")]
    Version,
    /// The compared set of facts moves with the rule's identifier, so evidence
    /// sealed under another one claims coverage this build does not give it
    /// (DEC-2012.1). The name is in the message because the remedy depends
    /// on it: a new plan, which seals the current identifier.
    ///
    /// The identifier is the file's own text, shown escaped: a hand-made plan
    /// can put a line break or a terminal sequence in it (DEC-2032.1).
    #[error(
        "resolver evidence was sealed under the qualification rule `{}`, which this build does not read; plan again with this build to seal it under the current rule",
        crate::escape::Escaped(.0)
    )]
    Rule(String),
    #[error("resolver evidence omits or contradicts a required binding or authorization condition")]
    Incomplete,
    /// Its checks run in the one transaction the evidence describes, which
    /// a staged plan does not have (#616).
    #[error(
        "resolver evidence describes one transaction, and this plan is staged; plan without --staged"
    )]
    Staged,
    #[error("resolver evidence does not derive its closing manifest from the approved changes")]
    Projection,
    #[error(transparent)]
    Manifest(#[from] ManifestError),
    #[error(transparent)]
    Ordering(#[from] OrderError),
}

impl ResolverEvidence {
    /// Sealing is a planning operation. The caller supplies engine-observed
    /// compiled facts; this constructor derives the closing manifest, rather
    /// than accepting a caller's replacement for untouched target inputs.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        changes: &ChangeSet,
        qualification: Qualification,
        authorization: AuthorizationCondition,
        before: InputManifest,
        compiled: &InputManifest,
        surfaces: Vec<SurfaceResolution>,
        transitions: Vec<ObjectTransition>,
        ordering: OrderingProof,
    ) -> Result<Self, EvidenceError> {
        let after = before.project(changes, compiled, &transitions)?;
        let evidence = Self {
            version: EVIDENCE_VERSION,
            handling: EvidenceHandling::KeyedFingerprints,
            coverage: BindingCoverage::CreationTimeV1,
            qualification,
            authorization,
            before,
            after,
            surfaces,
            transitions,
            ordering,
        };
        evidence.validate(changes)?;
        Ok(evidence)
    }

    pub fn before(&self) -> &InputManifest {
        &self.before
    }
    pub fn after(&self) -> &InputManifest {
        &self.after
    }
    pub fn surfaces(&self) -> &[SurfaceResolution] {
        &self.surfaces
    }
    pub fn qualification(&self) -> &Qualification {
        &self.qualification
    }
    pub fn authorization(&self) -> &AuthorizationCondition {
        &self.authorization
    }
    pub fn transitions(&self) -> &[ObjectTransition] {
        &self.transitions
    }
    pub fn ordering(&self) -> &OrderingProof {
        &self.ordering
    }

    #[allow(clippy::wildcard_enum_match_arm)]
    pub fn validate(&self, changes: &ChangeSet) -> Result<(), EvidenceError> {
        if self.version != EVIDENCE_VERSION
            || self.qualification.rule.is_empty()
            || self.authorization.rule.is_empty()
        {
            return Err(EvidenceError::Version);
        }
        let q = &self.qualification;
        if [
            &q.target_environment,
            &q.target_environment_after,
            &q.resolver_environment,
            &q.target_build,
            &q.resolver_build,
            &q.channels,
            &q.target_cluster,
            &self.authorization.before,
            &self.authorization.after,
        ]
        .iter()
        .any(|d| !hex(d, 64))
        {
            return Err(EvidenceError::Incomplete);
        }
        // A limitation is named and described; an empty one says nothing
        // about what was accepted.
        if q.limitations
            .iter()
            .any(|(name, description)| name.is_empty() || description.is_empty())
        {
            return Err(EvidenceError::Incomplete);
        }
        let ResolverRuntime::Scratch {
            entry,
            scratch,
            layout,
            ..
        } = &q.runtime;
        if q.authorization != AuthorizationReproduction::expected(&q.rule, *layout) {
            return Err(EvidenceError::Incomplete);
        }
        let qualified = !entry.is_empty()
            && match scratch {
                ScratchSource::Server {} => true,
                ScratchSource::Docker { image } => !image.is_empty(),
            };
        if !qualified {
            return Err(EvidenceError::Incomplete);
        }
        let authorization_changes = changes
            .changes
            .iter()
            .enumerate()
            .filter(|(_, p)| {
                matches!(
                    &p.change,
                    Change::Permission(_)
                        | Change::TypeValue(_)
                        | Change::Type(_)
                        | Change::Role(_)
                )
            })
            .map(|(i, _)| i)
            .collect::<BTreeSet<_>>();
        if !super::AuthorizationGrant::complete(changes, &self.authorization.object_grants)
            || authorization_changes != self.authorization.changes
            || (authorization_changes.is_empty()
                && self.authorization.before != self.authorization.after)
        {
            return Err(EvidenceError::Incomplete);
        }
        self.ordering.validate(changes)?;
        // A SQL Server filter binds nothing at creation (DEC-2143.2).
        let filter_binds = !self.qualification.rule.starts_with("mssql-");
        // The artifact must at least cover every explicitly changed binding
        // surface. Unchanged managed surfaces come from the producer's complete
        // schema inventory; their required membership is pinned by the seal.
        for step in &changes.changes {
            let required = match &step.change {
                Change::Table(TableChange::CreateTable { name, table, .. }) => {
                    // Owner transitions cover catalog records, not resolution
                    // membership: every inline binding needs its own observation.
                    let mut surfaces = Vec::new();
                    for column in table.binding_columns() {
                        surfaces.push(super::Surface::Default(name.column(column)));
                    }
                    for check in table.checks.keys() {
                        surfaces.push(super::Surface::Check {
                            table: name.clone(),
                            name: check.clone(),
                        });
                    }
                    for (index, _) in table.binding_indexes(filter_binds) {
                        surfaces.push(super::Surface::Index {
                            table: name.clone(),
                            name: index.clone(),
                        });
                    }
                    surfaces
                }
                Change::Module(ModuleChange::CreateModule { id, .. })
                | Change::Module(ModuleChange::AlterModule { id, .. })
                | Change::Module(ModuleChange::DropModule { id, .. }) => {
                    vec![super::Surface::Module(id.clone())]
                }
                // A generation expression is the column's `pg_attrdef` row,
                // as a default is (DEC-1168.1).
                Change::Column(ColumnChange::AlterColumnDefault { column, .. })
                | Change::Column(ColumnChange::AlterColumnExpression { column, .. }) => {
                    vec![super::Surface::Default(column.clone())]
                }
                Change::Column(ColumnChange::AddColumn {
                    table,
                    name,
                    column,
                    ..
                }) => match column.value_source {
                    crate::ValueSource::Default(_) | crate::ValueSource::Generated(_) => {
                        vec![super::Surface::Default(table.column(name))]
                    }
                    // A `serial`'s `nextval` binds nothing a declaration
                    // wrote (#1631).
                    crate::ValueSource::None
                    | crate::ValueSource::Identity(_)
                    | crate::ValueSource::Sequence(_) => Vec::new(),
                },
                Change::Constraint(ConstraintChange::AddCheck { table, name, .. })
                | Change::Constraint(ConstraintChange::DropCheck { table, name }) => {
                    vec![super::Surface::Check {
                        table: table.clone(),
                        name: name.clone(),
                    }]
                }
                Change::Index(IndexChange::AddIndex {
                    table, name, index, ..
                }) if index.holds_expression_when(filter_binds) => vec![super::Surface::Index {
                    table: table.clone(),
                    name: name.clone(),
                }],
                // An exclusion is added apart from its table's CREATE, and
                // its index is a surface as an index is (DEC-3154.1).
                Change::Constraint(ConstraintChange::SetExclusion {
                    table,
                    name,
                    to: Some(exclusion),
                    ..
                }) if exclusion.expression_texts().next().is_some() => {
                    vec![super::Surface::Index {
                        table: table.clone(),
                        name: name.clone(),
                    }]
                }
                _ => Vec::new(),
            };
            let adds = adds_surface(&step.change);
            for surface in required {
                // An earlier build can name a surface for what it removes
                // under it alone, such as an index an exclusion of the same
                // name replaces: no verdict for the addition (DEC-3154.1).
                if !self
                    .surfaces
                    .iter()
                    .any(|s| s.surface == surface && (!adds || s.desired.is_some()))
                {
                    return Err(EvidenceError::Incomplete);
                }
            }
        }

        // The opening manifest is a complete observation; only the closing
        // manifest may hold placeholders for the plan's own records.
        if self
            .before
            .prerequisites()
            .iter()
            .any(|p| p.is_managed_closing())
        {
            return Err(EvidenceError::Incomplete);
        }
        if !self
            .before
            .closing_matches(changes, &self.after, &self.transitions)?
        {
            return Err(EvidenceError::Projection);
        }
        if !self
            .transitions
            .windows(2)
            .all(|t| t[0].surface < t[1].surface)
        {
            return Err(EvidenceError::Incomplete);
        }
        if !self
            .surfaces
            .windows(2)
            .all(|s| s[0].surface < s[1].surface)
        {
            return Err(EvidenceError::Incomplete);
        }
        let removed: BTreeSet<_> = self.transitions.iter().flat_map(|t| &t.before).collect();
        let installed: BTreeSet<_> = self.transitions.iter().flat_map(|t| &t.after).collect();
        for surface in &self.surfaces {
            // Ownership may aggregate internal expression records under a
            // table transition. Require the actual observed records, not just
            // a transition carrying the right surface name.
            let changed = surface.current != surface.desired
                || changes
                    .changes
                    .iter()
                    .any(|p| super::projection::touches(&p.change, &surface.surface));
            let covered = surface
                .current
                .as_ref()
                .is_none_or(|o| removed.contains(&o.object))
                && surface
                    .desired
                    .as_ref()
                    .is_none_or(|o| installed.contains(&o.object));
            if changed && !covered {
                return Err(EvidenceError::Incomplete);
            }
            // Absence of a binding surface does not imply absence of its
            // catalog record: removing an index predicate leaves a plain
            // index. The qualified adapter supplies that inventory.
            if surface.current.is_none() && surface.desired.is_none() {
                return Err(EvidenceError::Incomplete);
            }
            // A record the plan installs is not in the closing manifest: its
            // sealed desired bindings are the expectation itself.
            let desired = surface
                .desired
                .as_ref()
                .filter(|observed| !installed.contains(&observed.object));
            for (observed, manifest) in [
                (surface.current.as_ref(), &self.before),
                (desired, &self.after),
            ] {
                if let Some(observed) = observed {
                    let Some(p) = manifest
                        .prerequisites()
                        .iter()
                        .find(|p| p.object == observed.object)
                    else {
                        return Err(EvidenceError::Incomplete);
                    };
                    if p.bindings != observed.bindings {
                        return Err(EvidenceError::Incomplete);
                    }
                }
            }
        }
        Ok(())
    }
}

/// Whether a step that requires a surface puts something under its name, and
/// so needs the surface's desired observation. A removal is not held to its
/// current one: the step can spell the final name while that observation is
/// recorded under the opening one, as when a renamed column's default changes
/// and binds what it did (DEC-3154.1).
#[allow(clippy::wildcard_enum_match_arm)]
fn adds_surface(change: &Change) -> bool {
    // Any other step with a required surface adds: a new one is held to the
    // stricter side until it says otherwise.
    !matches!(
        change,
        Change::Module(ModuleChange::DropModule { .. })
            | Change::Constraint(ConstraintChange::DropCheck { .. })
            | Change::Column(ColumnChange::AlterColumnDefault { to: None, .. })
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::GrantChange;
    use crate::ModuleChange;
    use crate::resolver::{
        BoundSurface, CandidateSet, Membership, ObjectIdentity, Prerequisite, ReadScope, Surface,
    };
    use crate::{IdsFile, Module, ModuleKind, PlanBaseline, PlanOrigin, PlannedChange, SavedPlan};
    use serde_json::json;

    fn object(schema: &str, name: &str) -> ObjectIdentity {
        ObjectIdentity {
            class: "relation".into(),
            name: vec![schema.into(), name.into()],
            signature: vec![],
        }
    }

    fn manifest(new: bool) -> InputManifest {
        let query = CandidateSet {
            class: "relation".into(),
            namespace: Some("app".into()),
            name: None,
        };
        let ext = object("ext", "input");
        let view = object("app", "v");
        let mut records = vec![Prerequisite {
            object: ext.clone(),
            ownership: crate::resolver::ObjectOwnership::Unqualified,
            canonicalization: "fixture-v1".into(),
            properties: if new { "aa" } else { "bb" }.repeat(32),
            bindings: vec![],
        }];
        if new {
            records.push(Prerequisite {
                object: view.clone(),
                ownership: crate::resolver::ObjectOwnership::Surface(Surface::Module(
                    "app.v".parse().unwrap(),
                )),
                canonicalization: "fixture-v1".into(),
                properties: "cc".repeat(32),
                bindings: vec![],
            });
        }
        records.sort_by(|a, b| a.object.cmp(&b.object));
        InputManifest::new(
            "fixture-v1".into(),
            18,
            "01".repeat(8),
            ReadScope {
                retained: BTreeSet::from([ext]),
                candidates: BTreeSet::from([query.clone()]),
            },
            "02".repeat(32),
            "03".repeat(32),
            records,
            vec![Membership {
                predicate: query,
                members: if new {
                    BTreeSet::from([view])
                } else {
                    BTreeSet::new()
                },
            }],
            BTreeSet::new(),
            vec![],
        )
        .unwrap()
    }

    /// The engine-compiled desired manifest behind [`plan`]: what scratch
    /// would capture for the created view, including its fingerprint.
    pub(super) fn compiled() -> InputManifest {
        manifest(true)
    }

    /// The catalog a target shows once the plan has applied: the closing
    /// manifest with every installed record observed from `compiled`, with
    /// its real fingerprint, whether or not the closing manifest kept a
    /// placeholder for it. Fixtures that start a later plan from this state
    /// need it, because an opening manifest is a complete observation and
    /// may hold no placeholder.
    pub(super) fn observed(evidence: &ResolverEvidence, compiled: &InputManifest) -> InputManifest {
        let installed: BTreeSet<_> = evidence.transitions.iter().flat_map(|t| &t.after).collect();
        let mut records: Vec<_> = evidence
            .after
            .prerequisites()
            .iter()
            .filter(|p| !installed.contains(&p.object))
            .cloned()
            .collect();
        records.extend(
            compiled
                .prerequisites()
                .iter()
                .filter(|p| installed.contains(&p.object))
                .cloned(),
        );
        records.sort_by(|a, b| a.object.cmp(&b.object));
        let mut json = serde_json::to_value(&evidence.after).unwrap();
        json["prerequisites"] = serde_json::to_value(records).unwrap();
        serde_json::from_value(json).unwrap()
    }

    /// A fresh read reused as a later plan's opening capture, read with an
    /// opening capture's scope. The closing read rereads every record it
    /// lists as a retained root; an opening capture keeps only its own.
    pub(super) fn as_opening(manifest: &InputManifest, opening: &InputManifest) -> InputManifest {
        let mut json = serde_json::to_value(manifest).unwrap();
        json["scope"] = serde_json::to_value(opening.scope()).unwrap();
        serde_json::from_value(json).unwrap()
    }

    /// The closing manifest's shape (DEC-1274.1): every opening record the
    /// plan does not remove is kept unchanged, and no installed record is
    /// predicted. One that is present at all is only the placeholder of its
    /// compiled record, carrying identity, ownership and bindings.
    pub(super) fn assert_closing(evidence: &ResolverEvidence, compiled: &InputManifest) {
        let removed: BTreeSet<_> = evidence
            .transitions
            .iter()
            .flat_map(|t| &t.before)
            .collect();
        let installed: BTreeSet<_> = evidence.transitions.iter().flat_map(|t| &t.after).collect();
        for record in evidence.after.prerequisites() {
            let expected = if installed.contains(&record.object) {
                compiled
                    .prerequisites()
                    .iter()
                    .find(|p| p.object == record.object)
                    .unwrap()
                    .managed_closing()
            } else {
                evidence
                    .before
                    .prerequisites()
                    .iter()
                    .find(|p| p.object == record.object)
                    .unwrap()
                    .clone()
            };
            assert_eq!(record, &expected);
        }
        for record in evidence.before.prerequisites() {
            if !removed.contains(&record.object) {
                assert!(evidence.after.prerequisites().contains(record));
            }
        }
        // The closing read rereads every record the closing manifest lists,
        // including one no remaining expression reaches.
        let listed: BTreeSet<_> = evidence
            .after
            .prerequisites()
            .iter()
            .map(|p| p.object.clone())
            .collect();
        assert!(listed.is_subset(&evidence.after.scope().retained));
    }

    pub(super) fn plan() -> SavedPlan {
        let changes = ChangeSet {
            changes: vec![PlannedChange::new(Change::Module(
                ModuleChange::CreateModule {
                    id: "app.v".parse().unwrap(),
                    module: Box::new(Module {
                        kind: ModuleKind::View,
                        description: None,
                        definition: "SELECT 1 AS n".into(),
                        options: Default::default(),
                    }),
                },
            ))],
        };
        let surface = Surface::Module("app.v".parse().unwrap());
        let evidence = ResolverEvidence::new(
            &changes,
            Qualification {
                rule: "fixture-environment-v1".into(),
                authorization: AuthorizationReproduction::LoginStandin,
                target_environment: "01".repeat(32),
                target_environment_after: "01".repeat(32),
                resolver_environment: "02".repeat(32),
                target_build: "03".repeat(32),
                resolver_build: "04".repeat(32),
                channels: "05".repeat(32),
                target_cluster: "06".repeat(32),
                limitations: Default::default(),
                target_scope: TargetScope {
                    schemas: vec!["app".into()],
                    write_path_extras: vec![],
                },
                runtime: ResolverRuntime::Scratch {
                    entry: "scratch".into(),
                    scratch: ScratchSource::Server {},
                    layout: ScratchLayout::Supplied,
                    outside_writes: OutsideWrites::Refused,
                    same_instance: SameInstance::NotApplicable,
                    dependencies: Default::default(),
                },
            },
            AuthorizationCondition {
                rule: "fixture-authorization-v1".into(),
                before: "07".repeat(32),
                after: "07".repeat(32),
                changes: BTreeSet::new(),
                object_grants: Vec::new(),
            },
            manifest(false),
            &manifest(true),
            vec![SurfaceResolution {
                surface: surface.clone(),
                current: None,
                desired: Some(BoundSurface {
                    object: object("app", "v"),
                    bindings: vec![],
                    managed_inputs: BTreeSet::new(),
                }),
            }],
            vec![ObjectTransition {
                references: BTreeSet::new(),
                surface,
                before: BTreeSet::new(),
                after: BTreeSet::from([object("app", "v")]),
            }],
            OrderingProof::new(&changes, BTreeSet::new()).unwrap(),
        )
        .unwrap();
        SavedPlan::new(
            PlanOrigin::Database,
            "postgres",
            "fixture",
            PlanBaseline {
                time_zone: None,
                description: "fixture".into(),
                checksum: "00".repeat(32),
                database_collation: None,
            },
            changes,
            IdsFile::default(),
        )
        .with_resolution(evidence)
        .unwrap()
    }

    #[test]
    fn planned_candidates_arrive_without_changing_untouched_external_properties() {
        let plan = plan();
        let PlanAnalysis::Resolved(evidence) = &plan.analysis else {
            panic!("resolved")
        };
        let after = evidence.after();
        assert_eq!(
            after.membership()[0].members,
            BTreeSet::from([object("app", "v")])
        );
        assert_eq!(
            after
                .prerequisites()
                .iter()
                .find(|p| p.object == object("ext", "input"))
                .unwrap()
                .properties,
            "bb".repeat(32)
        );
        plan.validate_analysis().unwrap();
        let restored: SavedPlan =
            serde_json::from_str(&serde_json::to_string(&plan).unwrap()).unwrap();
        restored.validate_analysis().unwrap();
        assert_eq!(restored.wire_fingerprint(), plan.wire_fingerprint());
    }

    #[test]
    fn missing_or_downgraded_analysis_never_becomes_an_ordinary_plan() {
        let plan = plan();
        let mut missing = serde_json::to_value(&plan).unwrap();
        missing.as_object_mut().unwrap().remove("analysis");
        assert!(serde_json::from_value::<SavedPlan>(missing).is_err());
        let mut downgraded = plan.clone();
        downgraded.analysis = PlanAnalysis::Ordinary;
        assert!(downgraded.validate_analysis().is_err());
        let mut origin = plan.clone();
        origin.origin = PlanOrigin::Database;
        assert!(origin.validate_analysis().is_err());
        let mut staged = plan.clone().staged();
        assert!(staged.validate_analysis().is_err());
        staged.analysis = PlanAnalysis::Ordinary;
        staged.origin = PlanOrigin::Database;
        staged.validate_analysis().unwrap();
    }

    #[test]
    fn every_required_evidence_component_and_its_version_is_enforced() {
        let plan = plan();
        let json = serde_json::to_value(&plan).unwrap();
        for key in json["analysis"]["evidence"].as_object().unwrap().keys() {
            let mut missing = json.clone();
            missing["analysis"]["evidence"]
                .as_object_mut()
                .unwrap()
                .remove(key);
            assert!(
                serde_json::from_value::<SavedPlan>(missing).is_err(),
                "{key}"
            );
        }
        for (pointer, value) in [
            // The version before the cluster identity and the limitations.
            ("/analysis/evidence/version", json!(2)),
            ("/analysis/evidence/coverage", json!("all-runtime-code")),
            ("/analysis/evidence/handling", json!("public")),
            ("/analysis/evidence/qualification/target_build", json!("")),
            ("/analysis/evidence/qualification/target_cluster", json!("")),
            (
                "/analysis/evidence/qualification/limitations",
                json!({ "build:server_version": "" }),
            ),
            ("/analysis/evidence/ordering/version", json!(9)),
            (
                "/analysis/evidence/authorization/after",
                json!("08".repeat(32)),
            ),
        ] {
            let mut edited = json.clone();
            *edited.pointer_mut(pointer).unwrap() = value;
            if let Ok(parsed) = serde_json::from_value::<SavedPlan>(edited) {
                assert!(parsed.validate_analysis().is_err(), "{pointer}");
                assert_ne!(
                    parsed.wire_fingerprint(),
                    plan.wire_fingerprint(),
                    "{pointer}"
                );
            }
        }
    }

    #[test]
    fn dependency_placements_round_trip_and_require_exact_declared_keys() {
        let plan = plan();
        let PlanAnalysis::Resolved(evidence) = &plan.analysis else {
            unreachable!()
        };
        let name: crate::dependency::DependencyName = "otherdb.dbo.t".parse().unwrap();
        for placement in [
            DependencyPlacement::Bound {},
            DependencyPlacement::Companion {
                shape: DependencyShape::Compared,
            },
            DependencyPlacement::Companion {
                shape: DependencyShape::Declared,
            },
        ] {
            let mut runtime = evidence.qualification.runtime.clone();
            let ResolverRuntime::Scratch { dependencies, .. } = &mut runtime;
            dependencies.insert(name.clone(), placement);
            runtime.validate_dependencies("mssql", [&name]).unwrap();
            assert!(
                runtime
                    .validate_dependencies("mssql", [])
                    .unwrap_err()
                    .to_string()
                    .contains("extra")
            );
            assert!(runtime.validate_dependencies("postgres", [&name]).is_err());
            let json = serde_json::to_value(&runtime).unwrap();
            assert_eq!(
                serde_json::from_value::<ResolverRuntime>(json).unwrap(),
                runtime
            );
        }
        let runtime = &evidence.qualification.runtime;
        assert!(
            runtime
                .validate_dependencies("mssql", [&name])
                .unwrap_err()
                .to_string()
                .contains("no placement")
        );
        runtime.validate_dependencies("mssql", []).unwrap();
        assert!(
            serde_json::to_value(runtime)
                .unwrap()
                .get("dependencies")
                .is_none()
        );
        for invalid in [
            json!({"kind":"bound", "shape":"declared"}),
            json!({"kind":"companion"}),
            json!({"kind":"companion", "shape":"unknown"}),
        ] {
            assert!(serde_json::from_value::<DependencyPlacement>(invalid).is_err());
        }
    }

    #[test]
    fn legacy_postgres_runtime_round_trips_without_same_instance() {
        let legacy = r#"{"kind":"scratch","entry":"scratch","scratch":{"kind":"server"},"layout":"supplied","outside_writes":"refused"}"#;
        let runtime: ResolverRuntime = serde_json::from_str(legacy).unwrap();
        let ResolverRuntime::Scratch { same_instance, .. } = &runtime;
        assert_eq!(*same_instance, SameInstance::NotApplicable);
        assert_ne!(*same_instance, SameInstance::Allowed);
        assert_eq!(serde_json::to_string(&runtime).unwrap(), legacy);
        let original = serde_json::to_string(&plan()).unwrap();
        let restored: SavedPlan = serde_json::from_str(&original).unwrap();
        assert_eq!(serde_json::to_string(&restored).unwrap(), original);
        for invalid in ["null", "true", "\"allow\"", "\"unknown\""] {
            let json = legacy.replacen("{", &format!("{{\"same_instance\":{invalid},"), 1);
            assert!(
                serde_json::from_str::<ResolverRuntime>(&json).is_err(),
                "{json}"
            );
        }
    }

    #[test]
    fn same_instance_choice_is_sealed_in_the_plan_identity() {
        let mut plan = plan();
        let PlanAnalysis::Resolved(evidence) = &mut plan.analysis else {
            panic!("resolved");
        };
        let ResolverRuntime::Scratch { same_instance, .. } = &mut evidence.qualification.runtime;
        *same_instance = SameInstance::Allowed;
        plan.validate_analysis().unwrap();
        let checksum = plan.wire_fingerprint();
        let mut tampered = serde_json::to_value(&plan).unwrap();
        assert_eq!(
            tampered["analysis"]["evidence"]["qualification"]["runtime"]["same_instance"],
            "allowed"
        );
        for policy in [Some("refused"), None] {
            let runtime = tampered["analysis"]["evidence"]["qualification"]["runtime"]
                .as_object_mut()
                .unwrap();
            match policy {
                Some(value) => {
                    runtime.insert("same_instance".into(), value.into());
                }
                None => {
                    runtime.remove("same_instance");
                }
            }
            let changed: SavedPlan = serde_json::from_value(tampered.clone()).unwrap();
            assert_ne!(changed.wire_fingerprint(), checksum);
        }
    }

    /// #1700: a limitation the rule accepted is sealed with the plan, read
    /// back from its file, and covered by its checksum, so one removed by
    /// hand is a different plan from the one approved. Negative: a plan
    /// accepting nothing seals no limitation.
    #[test]
    fn an_accepted_limitation_is_sealed_and_its_removal_changes_the_checksum() {
        let mut plan = plan();
        let PlanAnalysis::Resolved(evidence) = &mut plan.analysis else {
            panic!("resolved")
        };
        assert!(evidence.qualification.limitations.is_empty());
        evidence.qualification.limitations.insert(
            "build:server_version".into(),
            "the target and the scratch report different build strings".into(),
        );
        plan.validate_analysis().unwrap();
        let restored: SavedPlan =
            serde_json::from_str(&serde_json::to_string(&plan).unwrap()).unwrap();
        let PlanAnalysis::Resolved(read) = &restored.analysis else {
            panic!("resolved")
        };
        assert!(
            read.qualification()
                .limitations
                .contains_key("build:server_version")
        );
        assert_eq!(restored.wire_fingerprint(), plan.wire_fingerprint());

        let mut removed = serde_json::to_value(&plan).unwrap();
        removed["analysis"]["evidence"]["qualification"]["limitations"] = json!({});
        let removed: SavedPlan = serde_json::from_value(removed).unwrap();
        removed.validate_analysis().unwrap();
        assert_ne!(removed.wire_fingerprint(), plan.wire_fingerprint());
    }

    #[test]
    fn closing_external_drift_cannot_hide_behind_an_approved_managed_change() {
        let mut plan = plan();
        let PlanAnalysis::Resolved(evidence) = &mut plan.analysis else {
            panic!("resolved")
        };
        let mut json = serde_json::to_value(&evidence.after).unwrap();
        let row = json["prerequisites"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|p| p["object"]["name"] == json!(["ext", "input"]))
            .unwrap();
        row["properties"] = json!("dd".repeat(32));
        evidence.after = serde_json::from_value(json).unwrap();
        assert_eq!(plan.validate_analysis(), Err(EvidenceError::Projection));
    }
    #[test]
    fn an_approved_grant_keeps_its_target_as_an_untouched_input() {
        let template = plan();
        let PlanAnalysis::Resolved(template) = template.analysis else {
            panic!("resolved")
        };
        let changes = ChangeSet {
            changes: vec![PlannedChange::new(Change::Permission(GrantChange::Grant {
                role: "reader".into(),
                target: "app.v".parse().unwrap(),
                permissions: BTreeSet::from([crate::Permission::Select]),
            }))],
        };
        // The view exists now, observed with its real fingerprint.
        let before = observed(&template, &compiled());
        let mut authorization = template.authorization.clone();
        authorization.changes = BTreeSet::from([0]);
        authorization.object_grants = crate::resolver::AuthorizationGrant::fixtures(&changes);
        // ACLs are not fingerprinted (DEC-1274.1): the grant changes no
        // prerequisite, so it needs no transition and the granted view keeps
        // its full opening fingerprint for the closing recheck.
        let evidence = ResolverEvidence::new(
            &changes,
            template.qualification.clone(),
            authorization.clone(),
            before.clone(),
            &before,
            vec![],
            vec![],
            OrderingProof::new(&changes, BTreeSet::new()).unwrap(),
        )
        .unwrap();
        assert_eq!(evidence.after, before);
        // A transition cannot turn the grant into permission to replace the
        // view's fingerprint with a placeholder.
        let transition = ObjectTransition {
            references: BTreeSet::new(),
            surface: Surface::Module("app.v".parse().unwrap()),
            before: BTreeSet::from([object("app", "v")]),
            after: BTreeSet::from([object("app", "v")]),
        };
        assert!(
            before
                .project(&changes, &before, std::slice::from_ref(&transition))
                .is_err()
        );
        assert!(
            ResolverEvidence::new(
                &changes,
                template.qualification.clone(),
                authorization,
                before.clone(),
                &before,
                vec![],
                vec![transition],
                OrderingProof::new(&changes, BTreeSet::new()).unwrap(),
            )
            .is_err()
        );
    }

    #[test]
    fn removing_changed_surface_observations_is_not_an_empty_success() {
        let mut plan = plan();
        let PlanAnalysis::Resolved(evidence) = &mut plan.analysis else {
            panic!("resolved")
        };
        evidence.surfaces.clear();
        assert_eq!(plan.validate_analysis(), Err(EvidenceError::Incomplete));
    }

    fn with_records(manifest: &InputManifest, records: Vec<Prerequisite>) -> InputManifest {
        let mut records: Vec<_> = manifest
            .prerequisites()
            .iter()
            .filter(|p| !records.iter().any(|r| r.object == p.object))
            .cloned()
            .chain(records.iter().cloned())
            .collect();
        records.sort_by(|a, b| a.object.cmp(&b.object));
        let mut json = serde_json::to_value(manifest).unwrap();
        json["prerequisites"] = serde_json::to_value(records).unwrap();
        serde_json::from_value(json).unwrap()
    }

    fn resolved(plan: &SavedPlan) -> ResolverEvidence {
        let PlanAnalysis::Resolved(evidence) = &plan.analysis else {
            panic!("resolved")
        };
        (**evidence).clone()
    }

    #[test]
    fn an_installed_record_nothing_references_is_not_in_the_closing_manifest() {
        let plan = plan();
        let template = resolved(&plan);
        // An engine-named internal record of the view: no binding, member,
        // lookup or retained address names it, so only the managed
        // revalidation can check it.
        let internal = Prerequisite {
            object: ObjectIdentity {
                class: "adapter-internal-type".into(),
                name: vec!["v_rowtype".into()],
                signature: vec![],
            },
            ownership: crate::resolver::ObjectOwnership::Surface(Surface::Module(
                "app.v".parse().unwrap(),
            )),
            canonicalization: "fixture-v1".into(),
            properties: "dd".repeat(32),
            bindings: vec![],
        };
        let compiled = with_records(&compiled(), vec![internal.clone()]);
        let mut transitions = template.transitions.clone();
        transitions[0].after.insert(internal.object.clone());
        let evidence = ResolverEvidence::new(
            &plan.changes,
            template.qualification.clone(),
            template.authorization.clone(),
            template.before.clone(),
            &compiled,
            template.surfaces.clone(),
            transitions,
            template.ordering.clone(),
        )
        .unwrap();
        assert!(
            !evidence
                .after
                .prerequisites()
                .iter()
                .any(|p| p.object == internal.object)
        );
        assert_closing(&evidence, &compiled);
        // Its placeholder is not an expectation the plan derives either.
        let mut extra = evidence.clone();
        extra.after = with_records(&evidence.after, vec![internal.managed_closing()]);
        assert_eq!(
            extra.validate(&plan.changes),
            Err(EvidenceError::Projection)
        );
    }

    #[test]
    fn a_referenced_installed_record_is_only_a_placeholder() {
        let plan = plan();
        let evidence = resolved(&plan);
        let compiled = compiled();
        let view = compiled
            .prerequisites()
            .iter()
            .find(|p| p.object == object("app", "v"))
            .unwrap();
        // The candidate membership names the created view, so the closing
        // manifest keeps its identity, ownership and bindings, not its
        // compiled fingerprint.
        let closing = evidence
            .after
            .prerequisites()
            .iter()
            .find(|p| p.object == view.object)
            .unwrap();
        assert!(closing.is_managed_closing());
        assert_eq!(closing, &view.managed_closing());
        assert_ne!(closing.properties, view.properties);
        assert_closing(&evidence, &compiled);
        // A saved closing manifest that predicts the record is refused.
        let mut predicted = evidence.clone();
        predicted.after = with_records(&evidence.after, vec![view.clone()]);
        assert!(predicted.validate(&plan.changes).is_err());
    }

    /// The runtime records the entry that ran, its scratch by its
    /// configured image, and the layout the run used (#1674, #1517).
    #[test]
    fn a_docker_scratch_is_recorded_by_its_entry_image_and_layout() {
        let plan = plan();
        let mut evidence = resolved(&plan);
        evidence.qualification.authorization = AuthorizationReproduction::Reproduced;
        evidence.qualification.runtime = ResolverRuntime::Scratch {
            entry: "ci".into(),
            scratch: ScratchSource::Docker {
                image: "postgres:18".into(),
            },
            layout: ScratchLayout::RunOwned,
            outside_writes: OutsideWrites::Allowed,
            same_instance: SameInstance::NotApplicable,
            dependencies: Default::default(),
        };
        evidence.validate(&plan.changes).unwrap();
        assert_eq!(
            serde_json::to_value(&evidence.qualification.runtime).unwrap(),
            json!({
                "kind": "scratch",
                "entry": "ci",
                "scratch": {"kind": "docker", "image": "postgres:18"},
                "layout": "run-owned",
                "outside_writes": "allowed",
            })
        );
        // Negative: a Docker scratch with no image names nothing, and an
        // entry with no name says nothing of which configuration ran.
        for (entry, image) in [("ci", ""), ("", "postgres:18")] {
            evidence.qualification.runtime = ResolverRuntime::Scratch {
                entry: entry.into(),
                scratch: ScratchSource::Docker {
                    image: image.into(),
                },
                layout: ScratchLayout::RunOwned,
                outside_writes: OutsideWrites::Refused,
                same_instance: SameInstance::NotApplicable,
                dependencies: Default::default(),
            };
            assert_eq!(
                evidence.validate(&plan.changes),
                Err(EvidenceError::Incomplete),
                "{entry:?} {image:?}"
            );
        }
        // Negative: a form that names neither the scratch nor the
        // outside-write choice is not read as either, nor is a runtime that
        // no longer exists: the pre-#1636 operator-vouched tag, or a removed
        // measured one (#1636).
        for gone in [
            json!({"kind": "scratch"}),
            // The pre-#1517 form, without the entry and layout.
            json!({"kind": "scratch", "scratch": {"kind": "server"}, "outside_writes": "refused"}),
            json!({"kind": "vouched", "scratch": {"kind": "server"}, "outside_writes": "refused"}),
            json!({"kind": "container", "image_digest": format!("sha256:{}", "06".repeat(32)),
                   "platform": "linux/amd64", "profile": "linux-amd64-v1"}),
            json!({"kind": "supplied", "profile": "linux-dedicated-v1", "identity": "07".repeat(32)}),
        ] {
            assert!(
                serde_json::from_value::<ResolverRuntime>(gone.clone()).is_err(),
                "{gone}"
            );
        }
        // Negative: a server scratch carries nothing, and a field it does
        // not have is refused rather than dropped.
        assert!(
            serde_json::from_value::<ScratchSource>(
                json!({"kind": "server", "image": "postgres:18"})
            )
            .is_err()
        );
        assert_eq!(
            serde_json::from_value::<ScratchSource>(json!({"kind": "server"})).unwrap(),
            ScratchSource::Server {}
        );
    }

    #[test]
    fn the_opening_manifest_cannot_hold_a_placeholder() {
        let plan = plan();
        let template = resolved(&plan);
        let Change::Module(ModuleChange::CreateModule { id, module }) =
            plan.changes.changes[0].change.clone()
        else {
            panic!("create")
        };
        let changes = ChangeSet {
            changes: vec![PlannedChange::new(Change::Module(
                ModuleChange::AlterModule {
                    id,
                    module,
                    edit: crate::ModuleEdit::Replace,
                    restate: Default::default(),
                },
            ))],
        };
        let mut evidence = template.clone();
        evidence.surfaces[0].current = evidence.surfaces[0].desired.clone();
        evidence.transitions[0].before = evidence.transitions[0].after.clone();
        evidence.ordering = OrderingProof::new(&changes, BTreeSet::new()).unwrap();
        evidence.before = observed(&template, &compiled());
        evidence.validate(&changes).unwrap();
        // The previous plan's closing manifest is no observation of the view:
        // its placeholder would stand in for the record this plan replaces.
        evidence.before = template.after.clone();
        assert_eq!(evidence.validate(&changes), Err(EvidenceError::Incomplete));
    }

    #[test]
    fn the_closing_manifest_cannot_add_a_placeholder_the_plan_does_not_install() {
        let plan = plan();
        let evidence = resolved(&plan);
        let external = evidence
            .before
            .prerequisites()
            .iter()
            .find(|p| p.object == object("ext", "input"))
            .unwrap();
        let stray = Prerequisite {
            object: object("app", "stray"),
            ..external.clone()
        };
        // An untouched target record can neither be swapped for a
        // placeholder nor joined by one for an object no transition installs.
        for placeholder in [external.managed_closing(), stray.managed_closing()] {
            let mut wrong = evidence.clone();
            wrong.after = with_records(&evidence.after, vec![placeholder]);
            assert_eq!(
                wrong.validate(&plan.changes),
                Err(EvidenceError::Projection)
            );
        }
    }

    #[test]
    fn creating_an_object_the_target_already_holds_untouched_is_refused() {
        let plan = plan();
        let evidence = resolved(&plan);
        // The opening already holds app.v and no transition removes it, so
        // the plan's CREATE would install over a kept input.
        let opening = compiled();
        assert_eq!(
            opening.project(&plan.changes, &compiled(), &evidence.transitions),
            Err(ManifestError::Invalid)
        );
        let mut wrong = evidence.clone();
        wrong.before = opening;
        assert!(wrong.validate(&plan.changes).is_err());
    }

    #[test]
    fn a_placeholder_needs_ownership_its_installing_transition_authorizes() {
        let plan = plan();
        let evidence = resolved(&plan);
        let placeholder = evidence
            .after
            .prerequisites()
            .iter()
            .find(|p| p.is_managed_closing())
            .unwrap()
            .clone();
        evidence.validate(&plan.changes).unwrap();
        for ownership in [
            crate::resolver::ObjectOwnership::Unqualified,
            crate::resolver::ObjectOwnership::Surface(Surface::Module(
                "app.other".parse().unwrap(),
            )),
        ] {
            let mut wrong = evidence.clone();
            wrong.after = with_records(
                &evidence.after,
                vec![Prerequisite {
                    ownership,
                    ..placeholder.clone()
                }],
            );
            assert_eq!(
                wrong.validate(&plan.changes),
                Err(EvidenceError::Projection)
            );
        }
    }
}

#[cfg(test)]
mod transition_tests;

#[cfg(test)]
mod transition_scope_tests;

#[cfg(test)]
mod owner_mutation_scope_tests;

#[cfg(test)]
mod chained_rename_tests;

#[cfg(test)]
mod qualification_phase_tests;

#[cfg(test)]
mod authorization_status_tests;
