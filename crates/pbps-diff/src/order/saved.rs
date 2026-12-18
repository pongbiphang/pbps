//! Checked saved artifacts keep their reviewed order; admission does not sort
//! and never pretends to have produced an ordering proof (DEC-1959.5).

use super::{OrderedPlan, PlanView};
use pbps_dialect::{Dialect, PlanPayload};
use pbps_model::{ChangeSet, SavedPlan};
use std::path::Path;

#[derive(Debug, thiserror::Error)]
#[error(transparent)]
pub struct AdmissionError(Box<dyn std::error::Error + Send + Sync>);

impl AdmissionError {
    pub(super) fn from_error(error: impl std::error::Error + Send + Sync + 'static) -> Self {
        Self(Box::new(error))
    }
    pub(super) fn message(message: String) -> Self {
        #[derive(Debug, thiserror::Error)]
        #[error("{0}")]
        struct Message(String);
        Self::from_error(Message(message))
    }
}

macro_rules! refuse {
    ($($arg:tt)*) => { return Err(AdmissionError::message(format!($($arg)*))) };
}

/// Only a newly sealed or checked artifact may be written or used for an
/// executable checksum. The model DTO remains readable untrusted wire data.
/// ```compile_fail
/// fn raw(plan: &pbps_model::SavedPlan) {
///     let _: &dyn pbps_diff::order::ArtifactView = plan;
/// }
/// ```
pub trait ArtifactView: super::plan::sealed::Sealed {
    fn wire(&self) -> &SavedPlan;
    fn checksum(&self) -> String {
        self.wire().wire_fingerprint()
    }
}

/// A reviewed wire artifact accepted by the existing artifact checks. Its
/// checksum-pinned sequence is trusted under SPEC's saved-plan contract;
/// admission neither reorders it nor enables the deferred release verifier.
///
/// ```compile_fail
/// fn unchecked(wire: pbps_model::SavedPlan)
///     -> pbps_diff::order::AdmittedPlan<pbps_dialect::MinimalDialect> {
///     pbps_diff::order::AdmittedPlan { wire }
/// }
/// ```
#[derive(Debug)]
pub struct AdmittedPlan<D: ?Sized> {
    wire: SavedPlan,
    brand: std::marker::PhantomData<fn(&D) -> &D>,
}

impl<D: ?Sized> Clone for AdmittedPlan<D> {
    fn clone(&self) -> Self {
        Self {
            wire: self.wire.clone(),
            brand: std::marker::PhantomData,
        }
    }
}

impl<D: ?Sized> AdmittedPlan<D> {
    pub fn wire(&self) -> &SavedPlan {
        &self.wire
    }
}
impl<D: ?Sized> std::ops::Deref for AdmittedPlan<D> {
    type Target = SavedPlan;
    fn deref(&self) -> &SavedPlan {
        &self.wire
    }
}
impl<D: ?Sized> ArtifactView for AdmittedPlan<D> {
    fn wire(&self) -> &SavedPlan {
        &self.wire
    }
}
impl<D: ?Sized> PlanPayload for AdmittedPlan<D> {
    fn operations(&self) -> pbps_model::operation::Operations {
        // Saved bytes omit planning origins (DEC-1958.3). Each reviewed wire
        // step is its own logical input here; never guess a lost source from
        // the optional, unsealed in-memory provenance (DEC-1959.5).
        pbps_model::operation::Operations::of_plan(&self.wire.changes.changes)
    }
    fn changes(&self) -> &ChangeSet {
        &self.wire.changes
    }
    fn mode(&self) -> pbps_model::PlanMode {
        self.wire.mode
    }
}
impl<D: ?Sized> super::plan::sealed::Sealed for AdmittedPlan<D> {}
impl<D: ?Sized> PlanView<D> for AdmittedPlan<D> {}

/// Accepts only checked wire bytes, never granting `OrderedPlan` authority.
/// The checksum is computed here so the caller cannot substitute an unchecked
/// fingerprint. Refusals retain apply's version/checksum/origin/dialect order.
pub fn admit<D: Dialect + ?Sized>(
    plan: SavedPlan,
    dialect: &D,
    plan_path: &Path,
    approved_checksum: &str,
) -> Result<AdmittedPlan<D>, AdmissionError> {
    if plan.version != pbps_model::plan::CURRENT_VERSION {
        refuse!(
            "`{}` is a version {} plan and this tool understands version {}.\n\
             Recompute it with `pbps plan --db ... --out ...` and review the new artifact for approval.",
            plan_path.display(),
            plan.version,
            pbps_model::plan::CURRENT_VERSION
        );
    }
    if let Err(foreign) = plan.check_build() {
        refuse!("`{}` {foreign}.\n{}", plan_path.display(), foreign.remedy());
    }
    let plan_checksum = plan.wire_fingerprint();
    if plan_checksum != approved_checksum {
        refuse!(
            "`{}` no longer matches the artifact approved at the deployment gate.\n\
             approved checksum: {approved_checksum}\n\
             plan checksum now: {plan_checksum}\n\
             Do not approve the new value implicitly: retrieve the reviewed artifact or run \
             `pbps explain --plan ...` and send it through approval again.",
            plan_path.display()
        );
    }
    if !plan.origin.is_applyable() {
        refuse!(
            "`{}` is an offline preview, not an applyable plan.\n\
             Recompute it against the target with `pbps plan --db ... --out {}`.",
            plan_path.display(),
            plan_path.display()
        );
    }
    if plan.dialect != dialect.name() {
        refuse!(
            "`{}` was computed for {} and this project is {}",
            plan_path.display(),
            pbps_model::escape::Escaped(&plan.dialect),
            dialect.name()
        );
    }
    validate_saved_plan(&plan, dialect)?;
    Ok(AdmittedPlan {
        wire: plan,
        brand: std::marker::PhantomData,
    })
}

/// A newly produced artifact, bound to the exact plan that ordering produced.
/// Metadata remains the existing wire DTO, with no capability/proof fields.
#[derive(Debug)]
pub struct SealedPlan<D: ?Sized> {
    wire: SavedPlan,
    ordered: OrderedPlan<D>,
}
impl<D: ?Sized> Clone for SealedPlan<D> {
    fn clone(&self) -> Self {
        Self {
            wire: self.wire.clone(),
            ordered: self.ordered.clone(),
        }
    }
}
impl<D: ?Sized> ArtifactView for SealedPlan<D> {
    fn wire(&self) -> &SavedPlan {
        &self.wire
    }
}
impl<D: ?Sized> SealedPlan<D> {
    pub fn wire(&self) -> &SavedPlan {
        &self.wire
    }
    pub fn ordered(&self) -> &OrderedPlan<D> {
        &self.ordered
    }
}
impl<D: ?Sized> std::ops::Deref for SealedPlan<D> {
    type Target = SavedPlan;
    fn deref(&self) -> &SavedPlan {
        &self.wire
    }
}
impl<D: ?Sized> PlanPayload for SealedPlan<D> {
    fn operations(&self) -> pbps_model::operation::Operations {
        self.ordered.operations()
    }
    fn changes(&self) -> &ChangeSet {
        self.ordered.changes()
    }
    fn mode(&self) -> pbps_model::PlanMode {
        self.ordered.mode()
    }
}
impl<D: ?Sized> super::plan::sealed::Sealed for SealedPlan<D> {}
impl<D: ?Sized> PlanView<D> for SealedPlan<D> {}

/// Metadata cannot replace a single operation, strategy or finding after
/// ordering: the original proof must still describe the wire payload exactly.
/// ```compile_fail
/// fn raw(changes: pbps_model::ChangeSet, wire: pbps_model::SavedPlan) {
///     let _ = pbps_diff::order::seal(changes, wire);
/// }
/// ```
pub fn seal<D: ?Sized>(
    ordered: OrderedPlan<D>,
    wire: SavedPlan,
) -> Result<SealedPlan<D>, AdmissionError> {
    ordered
        .proof()
        .validate(&wire.changes)
        .map_err(AdmissionError::from_error)?;
    if ordered.mode() != wire.mode {
        refuse!(
            "the saved plan mode {} does not match the ordered plan mode {}",
            wire.mode,
            ordered.mode()
        );
    }
    if ordered.dialect() != wire.dialect {
        refuse!(
            "the saved plan dialect {} does not match the ordered plan dialect {}",
            pbps_model::escape::Escaped(&wire.dialect),
            ordered.dialect()
        );
    }
    Ok(SealedPlan { wire, ordered })
}

/// The replacement is a name of pbps's own in the type's schema, so an edited
/// plan cannot point the swap at another type (DEC-1635.7).
pub(super) fn rebuild_is_well_formed(
    ids: &pbps_model::IdsFile,
    change: &pbps_model::Change,
) -> bool {
    let pbps_model::Change::TypeValue(pbps_model::TypeValueChange::EnumRebuild {
        uid,
        name,
        tmp,
        step,
    }) = change
    else {
        return true;
    };
    uid.kind() == pbps_model::UidKind::Type
        && ids.types.get(uid) == Some(name)
        && tmp.schema() == name.schema()
        && tmp.name().starts_with("pbps_rebuild_")
        && match step {
            pbps_model::EnumRebuildStep::Retype { column_uid, .. } => {
                column_uid.kind() == pbps_model::UidKind::Column
            }
            pbps_model::EnumRebuildStep::Create { .. }
            | pbps_model::EnumRebuildStep::Swap { .. } => true,
        }
}

/// How many changes `--staged` sees, which is not how many entries the plan
/// holds.
///
/// A `PublicExecution` is not a change anybody chose: the differ appends one
/// to every routine the plan creates or rebuilds (DECISIONS 517), so counting
/// it separately would make a single routine two changes and refuse a staged
/// creation that was legal before the decision existed. It belongs to that
/// create the way the statement it renders belongs to the `CREATE`, so it is
/// counted with it.
///
/// Only where the plan really does carry that create. A decision naming a
/// routine no change in this plan builds has nothing to be a companion of,
/// and counting it on its own is then the honest answer.
pub fn logical_changes(cs: &pbps_model::ChangeSet) -> usize {
    let mut built = std::collections::BTreeSet::new();
    for planned in &cs.changes {
        // `if let` rather than a match with a wildcard: no other change
        // brings a routine into being, so there is no list to enumerate and
        // none to keep up to date.
        let id = if let pbps_model::Change::Module(pbps_model::ModuleChange::CreateModule {
            id,
            ..
        }) = &planned.change
        {
            id
        } else if let pbps_model::Change::Module(pbps_model::ModuleChange::AlterModule {
            id, ..
        }) = &planned.change
        {
            id
        } else {
            continue;
        };
        if let pbps_model::ModuleId::Routine(routine) = id {
            built.insert(routine);
        }
    }
    // The steps of one enum's rebuild are one change: a staged plan runs them
    // statement by statement and resumes among them (DEC-1635.7). The
    // defaults, checks, keys and modules it drops and restores are counted as
    // the changes they are, so a rebuild with any is a transactional apply.
    // The comments a rebuild writes on what it made anew are part of it
    // (DEC-2729.4).
    let remade: std::collections::BTreeSet<_> = cs
        .changes
        .iter()
        .filter_map(|planned| {
            if let pbps_model::Change::TypeValue(pbps_model::TypeValueChange::EnumRebuild {
                uid,
                ..
            }) = &planned.change
            {
                Some(uid)
            } else {
                None
            }
        })
        .collect();
    let mut rebuilt = std::collections::BTreeSet::new();
    cs.changes
        .iter()
        .filter(|planned| {
            if let pbps_model::Change::Permission(pbps_model::GrantChange::PublicExecution {
                routine,
                ..
            }) = &planned.change
            {
                !built.contains(routine)
            } else if let pbps_model::Change::TypeValue(
                pbps_model::TypeValueChange::EnumRebuild { uid, .. },
            ) = &planned.change
            {
                rebuilt.insert(uid)
            } else if let pbps_model::Change::TableProperty(
                pbps_model::TablePropertyChange::SetComment { target, .. },
            ) = &planned.change
                && target.type_name().is_some()
            {
                !remade.contains(target.uid())
            } else {
                true
            }
        })
        .count()
}

/// Refuses a module edit the engine would not perform.
///
/// `edit` is an input to the plan's order and to its `PUBLIC` decisions that
/// the file itself supplies, so it is checked and never believed: under a label
/// the emitter does not perform, ordering and the `PUBLIC` decision would
/// describe statements that never run. An engine performs its own edit, and
/// PostgreSQL also a `replace` of a kind a scratch can prove (#3438). Whether
/// this one was safe is not in the file, so apply asks the target again.
/// Only such a replace restates anything.
///
/// Such a replace is also the only change of its module. The checks that keep a
/// rebuild from losing catalog state leave out what is replaced, and they know a
/// module by its identity, so a drop or a rebuild beside the replace would run
/// unchecked. No differ writes the pair.
fn module_edits_are_what_the_engine_performs(
    cs: &pbps_model::ChangeSet,
    dialect: &(impl Dialect + ?Sized),
) -> Result<(), AdmissionError> {
    use pbps_model::{Change, ModuleChange, ModuleEdit};

    let written = |edit| match edit {
        ModuleEdit::Replace => "replace",
        ModuleEdit::Rebuild => "rebuild",
    };
    let performed = dialect.module_edit();
    let mut changes_of: std::collections::BTreeMap<_, usize> = Default::default();
    for planned in &cs.changes {
        if let Change::Module(
            ModuleChange::CreateModule { id, .. }
            | ModuleChange::AlterModule { id, .. }
            | ModuleChange::DropModule { id, .. },
        ) = &planned.change
        {
            *changes_of.entry(id).or_default() += 1;
        }
    }
    for planned in &cs.changes {
        let Change::Module(ModuleChange::AlterModule {
            id,
            module,
            edit,
            restate,
        }) = &planned.change
        else {
            continue;
        };
        let proven = *edit == ModuleEdit::Replace
            && performed == ModuleEdit::Rebuild
            && dialect.replaces_proven_modules(module.kind);
        if proven && changes_of.get(id).is_some_and(|changes| *changes > 1) {
            refuse!(
                "`alter_module` on `{}` replaces it in place, and another change of this plan \
                 drops, creates or alters the same module.\n\
                 Recompute the plan with `pbps plan --db ... --out ...` on this build and review \
                 the new artifact for approval.",
                id.shown()
            );
        }
        if !proven && !restate.is_empty() {
            refuse!(
                "`alter_module` on `{}` records something to restate, and only a replace that \
                 {} has to prove writes one.\n\
                 Recompute the plan with `pbps plan --db ... --out ...` on this build and review \
                 the new artifact for approval.",
                id.shown(),
                dialect.name()
            );
        }
        if !proven && *edit != performed {
            refuse!(
                "`alter_module` on `{}` records the edit `{}`, and {} performs `{}`.\n\
                 Recompute the plan with `pbps plan --db ... --out ...` on this build and review \
                 the new artifact for approval.",
                id.shown(),
                written(*edit),
                dialect.name(),
                written(performed)
            );
        }
    }
    Ok(())
}

/// Every `PublicExecution` matched to the module change it belongs to, and
/// every routine this plan brings into being matched to a decision.
///
/// # Why the origin is checked rather than believed
///
/// `RoutineOrigin` decides whether closing a routine to `PUBLIC` is gated:
/// nobody held `EXECUTE` on an object that did not exist a statement earlier,
/// so a fresh create carries no risk, while a rebuild carries `revoke`
/// (DECISIONS 517). Re-deriving the risks in [`validate_saved_plan`] cannot
/// catch an edit to it — the derivation reads the very field that was edited,
/// agrees with itself, and an artifact saying `created` over a rebuild
/// performs an ungated revocation on a routine somebody was using. This is
/// the one input to a risk that the file itself supplies.
///
/// The plan already says which it is: a routine whose module change is an
/// `AlterModule`, or whose `CreateModule` is accompanied by a `DropModule` of
/// the same identity — the shape a changed kind takes (ADR-0009 §1) — existed
/// before this plan. One that no change in the plan brings into being has no
/// companion at all, and is refused rather than guessed at.
///
/// # Why the other direction is checked too
///
/// Deleting the decision is the cheaper attack, and it leaves nothing
/// inconsistent behind: the `CreateModule` still derives the risks it always
/// did, so every other check here passes and the routine is created holding
/// the engine's default — which `verify` cannot report, because what `PUBLIC`
/// holds is never compared (DECISIONS 371). An absence is not evidence of a
/// decision, and on this engine there is no such thing as a routine the plan
/// has no opinion about, so the absence is the finding.
///
/// Asked of the dialect rather than assumed, twice over: only an engine whose
/// `CREATE` hands a routine to `PUBLIC` has a decision to make, and only an
/// `AlterModule` whose `edit` rebuilds the routine is another `CREATE`.
pub fn public_execution_decisions_match_their_modules(
    cs: &pbps_model::ChangeSet,
    dialect: &(impl Dialect + ?Sized),
) -> Result<(), AdmissionError> {
    use pbps_model::GrantChange;
    use pbps_model::{Change, ModuleChange, ModuleEdit, ModuleId, RoutineOrigin};

    let routine_of = |change: &Change| -> Option<(u8, pbps_model::RoutineId)> {
        // `if let` rather than a match with a wildcard: these are the three
        // changes that decide whether an object is there afterwards, and a
        // list of all the rest would need maintaining for nothing.
        let (rank, id) = if let Change::Module(ModuleChange::CreateModule { id, .. }) = change {
            (0u8, id)
        } else if let Change::Module(ModuleChange::AlterModule {
            id,
            edit: ModuleEdit::Rebuild,
            ..
        }) = change
        {
            // A replaced routine neither arrives nor goes, so only a
            // rebuilding edit is here.
            (1, id)
        } else if let Change::Module(ModuleChange::DropModule { id, .. }) = change {
            (2, id)
        } else {
            return None;
        };
        match id {
            ModuleId::Routine(routine) => Some((rank, routine.clone())),
            ModuleId::Named(_) | ModuleId::Trigger { .. } => None,
        }
    };

    let mut created = std::collections::BTreeSet::new();
    let mut altered = std::collections::BTreeSet::new();
    let mut dropped = std::collections::BTreeSet::new();
    for planned in &cs.changes {
        match routine_of(&planned.change) {
            Some((0, routine)) => created.insert(routine),
            Some((1, routine)) => altered.insert(routine),
            Some((_, routine)) => dropped.insert(routine),
            None => continue,
        };
    }
    // A create whose identity this plan also drops is a changed kind, which
    // is a rebuild however the two statements are spelled.
    let origin_of = |routine: &pbps_model::RoutineId| -> Option<RoutineOrigin> {
        if altered.contains(routine) || (created.contains(routine) && dropped.contains(routine)) {
            Some(RoutineOrigin::Rebuilt)
        } else if created.contains(routine) {
            Some(RoutineOrigin::Created)
        } else {
            None
        }
    };

    let mut decided: std::collections::BTreeMap<&pbps_model::RoutineId, usize> =
        std::collections::BTreeMap::new();
    for (index, planned) in cs.changes.iter().enumerate() {
        let Change::Permission(GrantChange::PublicExecution {
            routine, origin, ..
        }) = &planned.change
        else {
            continue;
        };
        if let Some(first) = decided.insert(routine, index) {
            refuse!(
                "changes {} and {} both decide `PUBLIC` execution on `{}`; a plan settles \
                 that once.\n\
                 The artifact was edited or produced by a broken planner; regenerate it with \
                 `pbps plan --db`.",
                first + 1,
                index + 1,
                routine.shown()
            );
        }
        let derived = origin_of(routine);
        if derived != Some(*origin) {
            refuse!(
                "change {} decides `PUBLIC` execution on `{}` as `{}`, which the rest of \
                 the plan does not bear out ({}).\n\
                 The artifact was edited or produced by a broken planner; regenerate it with \
                 `pbps plan --db`.",
                index + 1,
                routine.shown(),
                match origin {
                    RoutineOrigin::Created => "created",
                    RoutineOrigin::Rebuilt => "rebuilt",
                },
                match derived {
                    Some(RoutineOrigin::Rebuilt) => "this plan rebuilds that routine",
                    Some(RoutineOrigin::Created) => "this plan creates that routine",
                    None => "no change in this plan creates or rebuilds it",
                }
            );
        }
    }

    if !dialect.creates_public_executable_routines() {
        return Ok(());
    }
    let silent: Vec<String> = created
        .iter()
        .chain(altered.iter())
        .filter(|routine| !decided.contains_key(routine))
        .map(|routine| routine.shown().to_string())
        .collect();
    if !silent.is_empty() {
        refuse!(
            "this plan brings {} into being on an engine whose `CREATE` hands a routine to \
             `PUBLIC`, and settles nothing about that: {}.\n\
             The artifact was edited or produced by a broken planner; regenerate it with \
             `pbps plan --db`.",
            if silent.len() == 1 {
                "1 routine".to_owned()
            } else {
                format!("{} routines", silent.len())
            },
            silent.join(", ")
        );
    }
    Ok(())
}

pub fn validate_saved_plan(
    plan: &pbps_model::SavedPlan,
    dialect: &(impl Dialect + ?Sized),
) -> Result<(), AdmissionError> {
    if plan.version != pbps_model::plan::CURRENT_VERSION {
        refuse!("unsupported saved-plan version {}", plan.version);
    }
    if let Err(foreign) = plan.check_build() {
        refuse!("this saved plan {foreign}. {}", foreign.remedy());
    }
    pbps_model::retained::validate(plan).map_err(AdmissionError::message)?;
    pbps_model::adoption::validate(plan).map_err(AdmissionError::message)?;
    // Before anything below reasons from a change's `edit`.
    module_edits_are_what_the_engine_performs(&plan.changes, dialect)?;
    // A lineage record stays in the identity file after its rewrite, so one is
    // not a reason to refuse. A broken one fails the identity validation below
    // (DEC-2298.12); a rewrite still to run is refused change by change.
    dialect
        .validate_plan_analysis(plan)
        .map_err(AdmissionError::from_error)?;
    for step in &plan.changes.changes {
        if let Some(guard) = &step.drop_guard {
            if plan.mode.is_staged() {
                refuse!("guarded drops require a transactional plan");
            }
            if guard.requirements.is_empty()
                || guard.requirements.iter().any(|(uid, r)| {
                    plan.ids
                        .tombstones
                        .get(uid)
                        .and_then(|t| t.require.as_ref())
                        != Some(r)
                })
            {
                refuse!("the drop guard disagrees with its recorded requirements");
            }
        }
    }
    // A matching checksum approves these bytes, not a broader execution mode
    // than the planner accepts. Count logical changes, since one rename may
    // emit a schema transfer and a rename (ADR-0003, decision 2) — and the
    // same count as the planner used, or an artifact the planner wrote would
    // be refused by the command that reads it back.
    let logical = logical_changes(&plan.changes);
    if plan.mode.is_staged() && logical != 1 {
        refuse!(
            "a staged plan must contain exactly one logical change; this artifact has {logical}.\n\
             Regenerate it with `pbps plan --db --staged`, isolating the change in its own \
             revision; use a transactional plan for multiple changes."
        );
    }
    if plan.mode.is_staged() && super::row_security::requires_transaction(&plan.changes) {
        refuse!(
            "row-security changes require a transactional plan; --staged is unsupported (DEC-1173.3)"
        );
    }
    plan.ids.validate().map_err(|source| {
        #[derive(Debug, thiserror::Error)]
        #[error("the plan's post-apply identity mapping is inconsistent")]
        struct Identity(#[source] Box<dyn std::error::Error + Send + Sync>);
        AdmissionError::from_error(Identity(Box::new(source)))
    })?;
    super::rebuild::validate_saved(plan, dialect).map_err(|why| {
        let table = plan
            .changes
            .changes
            .iter()
            .find_map(|p| {
                p.change
                    .pending_rebuild()
                    .map(|(_, t)| t.shown().to_string())
            })
            .unwrap_or_default();
        AdmissionError::message(format!(
            "blocking rewrite for `{table}` cannot be admitted: {why}"
        ))
    })?;
    let mut pinned_types = std::collections::BTreeSet::new();
    for pin in &plan.declared_type_pins {
        if pin.uid.kind() != pbps_model::UidKind::Type
            || plan.ids.types.get(&pin.uid) != Some(&pin.name)
            || !pinned_types.insert(pin.uid.clone())
        {
            refuse!(
                "declared type evidence disagrees with the identity mapping for `{}`",
                pin.name.shown()
            );
        }
        if let Some(error) = dialect
            .validate_type(&pin.name, &pin.definition)
            .into_iter()
            .next()
        {
            return Err(AdmissionError::from_error(error));
        }
    }
    if pinned_types.len() != plan.ids.types.len() {
        refuse!("the plan does not pin every declared type identity");
    }
    for step in &plan.changes.changes {
        // These checks supplement the existing admission for type lifecycle payloads.
        #[allow(clippy::wildcard_enum_match_arm)]
        let valid = match &step.change {
            pbps_model::Change::Type(pbps_model::TypeChange::CreateType {
                uid,
                name,
                definition,
            }) => {
                uid.kind() == pbps_model::UidKind::Type
                    && plan.ids.types.get(uid) == Some(name)
                    && plan.declared_type_pins.iter().any(|p| {
                        p.uid == *uid
                            && p.before.is_none()
                            && match (definition.as_ref(), &p.definition) {
                                // Intermediate domain creation is replayed against
                                // its final pin by valid_steps below.
                                (
                                    pbps_model::ManagedType::Domain { .. },
                                    pbps_model::ManagedType::Domain { .. },
                                ) => true,
                                _ => p.definition == **definition,
                            }
                    })
            }
            pbps_model::Change::Type(pbps_model::TypeChange::RenameType {
                uid, from, to, ..
            }) => {
                uid.kind() == pbps_model::UidKind::Type
                    && plan.ids.types.get(uid) == Some(to)
                    && plan.declared_type_pins.iter().any(|p| {
                        p.uid == *uid && p.before.as_ref().is_some_and(|b| b.name == *from)
                    })
            }
            pbps_model::Change::Type(pbps_model::TypeChange::DropType { uid, .. }) => {
                uid.kind() == pbps_model::UidKind::Type && !plan.ids.types.contains_key(uid)
            }
            pbps_model::Change::TypeValue(pbps_model::TypeValueChange::EnumRebuild { .. }) => {
                rebuild_is_well_formed(&plan.ids, &step.change)
            }
            _ => true,
        };
        if !valid {
            refuse!("type lifecycle payload disagrees with its declared evidence");
        }
    }
    // A text search payload is held to the identity mapping the plan carries and to the
    // dialect's own checks, so a hand-edited saved plan cannot create what the
    // declarations never held or drop what they still do (DEC-2728.2).
    for step in &plan.changes.changes {
        if let pbps_model::Change::Search(pbps_model::SearchChange::CreateSearch {
            uid,
            name,
            definition,
            ..
        }) = &step.change
        {
            if uid.kind() != pbps_model::UidKind::Search
                || plan.ids.search.get(uid) != Some(name)
                || name.kind != definition.kind()
            {
                refuse!(
                    "text search payload disagrees with the identity mapping for {}",
                    name.shown()
                );
            }
            if let Some(error) = dialect
                .validate_search(name, definition, &pbps_model::Schema::default())
                .into_iter()
                .next()
            {
                return Err(AdmissionError::from_error(error));
            }
        } else if let pbps_model::Change::Search(
            alteration @ (pbps_model::SearchChange::AlterSearchMapping {
                uid,
                name,
                before,
                after,
                ..
            }
            | pbps_model::SearchChange::AlterSearchDictionary {
                uid,
                name,
                before,
                after,
                ..
            }),
        ) = &step.change
        {
            use pbps_model::{SearchChange as Alter, SearchKind as Kind, SearchObject as Object};
            // An alteration keeps the object's kind, parser or template and identity, and its
            // variant names its kind: no `ALTER` form changes the first two, so a payload that
            // says it does is not one this tool made.
            let (kind, same_base) = match (alteration, &**before, &**after) {
                (
                    Alter::AlterSearchMapping { .. },
                    Object::Config { parser: a, .. },
                    Object::Config { parser: b, .. },
                ) => (Kind::Config, a == b),
                (
                    Alter::AlterSearchDictionary { .. },
                    Object::Dictionary { template: a, .. },
                    Object::Dictionary { template: b, .. },
                ) => (Kind::Dictionary, a == b),
                _ => (name.kind, false),
            };
            if uid.kind() != pbps_model::UidKind::Search
                || plan.ids.search.get(uid) != Some(name)
                || name.kind != kind
                || !same_base
            {
                refuse!(
                    "text search alteration of {} disagrees with the identity mapping",
                    name.shown()
                );
            }
            if let Some(error) = dialect
                .validate_search(name, after, &pbps_model::Schema::default())
                .into_iter()
                .next()
            {
                return Err(AdmissionError::from_error(error));
            }
        } else if let pbps_model::Change::Search(pbps_model::SearchChange::RenameSearch {
            uid,
            from,
            to,
            definition,
        }) = &step.change
        {
            // A rename keeps the kind and the schema and ends at the name the plan's identity
            // mapping gives the object, so a hand-edited plan cannot move one object onto
            // another's name or out of its schema (DEC-2728.5).
            if uid.kind() != pbps_model::UidKind::Search
                || plan.ids.search.get(uid) != Some(to)
                || from == to
                || from.kind != to.kind
                || to.kind != definition.kind()
                || from.name.schema() != to.name.schema()
            {
                refuse!(
                    "text search rename of {} to {} disagrees with the identity mapping",
                    from.shown(),
                    to.shown()
                );
            }
            if let Some(error) = dialect
                .validate_search(to, definition, &pbps_model::Schema::default())
                .into_iter()
                .next()
            {
                return Err(AdmissionError::from_error(error));
            }
        } else if let pbps_model::Change::Search(pbps_model::SearchChange::DropSearch {
            uid,
            name,
            ..
        }) = &step.change
            && (uid.kind() != pbps_model::UidKind::Search || plan.ids.search.contains_key(uid))
        {
            refuse!(
                "text search drop of {} disagrees with the identity mapping",
                name.shown()
            );
        }
    }
    if !crate::enum_labels::valid_steps(&plan.changes, &plan.declared_type_pins) {
        refuse!("enum label steps disagree with their pinned intermediate definitions");
    }
    package_pins_match_their_creates(plan)?;
    package_pins_match_their_drops(plan)?;
    package_pins_match_their_updates(plan)?;
    public_execution_decisions_match_their_modules(&plan.changes, dialect)?;
    super::row_security::validate(&plan.changes, &plan.ids, dialect)?;

    let risks = super::generated::risks(&plan.changes, &plan.ids, dialect);
    for (index, planned) in plan.changes.changes.iter().enumerate() {
        let expected = &risks[index];
        if &planned.risks != expected {
            let names = |risks: &std::collections::BTreeSet<pbps_model::RiskClass>| {
                risks
                    .iter()
                    .map(|risk| risk.as_str())
                    .collect::<Vec<_>>()
                    .join(",")
            };
            refuse!(
                "change {} in the plan carries inconsistent risks (file: [{}], derived: [{}]).\n\
                 The artifact was edited or produced by a broken planner; regenerate it with \
                 `pbps plan --db`.",
                index + 1,
                names(&planned.risks),
                names(expected)
            );
        }
    }
    Ok(())
}

/// Every `CREATE EXTENSION` of a plan is sealed with exactly one manifest, and
/// every manifest belongs to one create (DEC-2447.6). The plan checksum covers
/// the pins, so a swapped manifest is a different plan; this refuses a plan
/// whose own parts disagree before it can reach a statement.
pub(super) fn package_pins_match_their_creates(plan: &SavedPlan) -> Result<(), AdmissionError> {
    use pbps_model::ExtensionChange;
    use pbps_model::{Change, UidKind};
    let creates: std::collections::BTreeMap<_, _> = plan
        .changes
        .changes
        .iter()
        .filter_map(|p| {
            if let Change::Extension(ExtensionChange::CreateExtension {
                uid,
                name,
                definition,
                requires,
            }) = &p.change
            {
                Some((uid, (name, definition, requires)))
            } else {
                None
            }
        })
        .collect();
    let disagree = |name: &pbps_model::ObjectLocalName| {
        AdmissionError::message(format!(
            "extension evidence disagrees with the plan's create of `{}`",
            name.shown()
        ))
    };
    let mut pinned = std::collections::BTreeSet::new();
    for pin in &plan.extension_pins {
        let Some((name, definition, _)) = creates.get(&pin.uid) else {
            return Err(disagree(&pin.name));
        };
        if pin.uid.kind() != UidKind::Extension
            || plan.ids.extensions.get(&pin.uid) != Some(&pin.name)
            || **name != pin.name
            || **definition != pin.definition
            || pin.manifest.definition != pin.definition
            || !pinned.insert(&pin.uid)
        {
            return Err(disagree(&pin.name));
        }
    }
    for (uid, (name, _, requires)) in &creates {
        if !pinned.contains(uid)
            || uid.kind() != UidKind::Extension
            || plan.ids.extensions.get(*uid) != Some(*name)
            || requires
                .iter()
                .any(|r| r == *uid || !creates.contains_key(r))
        {
            return Err(disagree(name));
        }
    }
    Ok(())
}

/// The same for `DROP EXTENSION` (DEC-2447.8): every drop is sealed with
/// exactly one manifest and every manifest belongs to one drop; the plan's
/// identities hold a tombstone with a reason for the package and no live entry;
/// and a package that requires another is dropped by the same plan, never one
/// the plan does not drop. A drop whose own parts disagree never reaches a
/// statement.
pub(super) fn package_pins_match_their_drops(plan: &SavedPlan) -> Result<(), AdmissionError> {
    use pbps_model::ExtensionChange;
    use pbps_model::{Change, UidKind};
    let drops: std::collections::BTreeMap<_, _> = plan
        .changes
        .changes
        .iter()
        .filter_map(|p| {
            if let Change::Extension(ExtensionChange::DropExtension {
                uid,
                name,
                definition,
                requirers,
                ..
            }) = &p.change
            {
                Some((uid, (name, definition, requirers)))
            } else {
                None
            }
        })
        .collect();
    let disagree = |name: &pbps_model::ObjectLocalName| {
        AdmissionError::message(format!(
            "extension evidence disagrees with the plan's drop of `{}`",
            name.shown()
        ))
    };
    let mut pinned = std::collections::BTreeSet::new();
    for pin in &plan.extension_drops {
        let Some((name, definition, _)) = drops.get(&pin.uid) else {
            return Err(disagree(&pin.name));
        };
        if **name != pin.name
            || **definition != pin.definition
            || pin.manifest.definition != pin.definition
            || !pinned.insert(&pin.uid)
        {
            return Err(disagree(&pin.name));
        }
    }
    for (uid, (name, _, requirers)) in &drops {
        let recorded = plan
            .ids
            .tombstones
            .get(*uid)
            .is_some_and(|t| t.was == name.raw() && !t.reason.trim().is_empty());
        if !pinned.contains(uid)
            || uid.kind() != UidKind::Extension
            || !recorded
            || plan.ids.extensions.contains_key(*uid)
            || requirers
                .iter()
                .any(|r| r == *uid || !drops.contains_key(r))
        {
            return Err(disagree(name));
        }
    }
    Ok(())
}

/// The same for `ALTER EXTENSION ... UPDATE TO` and `... SET SCHEMA`
/// (DEC-2447.10, DEC-2447.11): every package change is sealed with exactly one
/// pin per package and every pin belongs to one. The package's changes are a
/// chain, an update and then a move, each starting where the one before ends;
/// the pin repeats where the chain starts and ends and the plan's identities, its
/// manifests agree with them, the path starts at the installed version and ends at
/// the target (and is empty for a move alone), and a required package is created
/// by the same plan. A change whose own parts disagree never reaches a statement.
pub(super) fn package_pins_match_their_updates(plan: &SavedPlan) -> Result<(), AdmissionError> {
    use pbps_model::ExtensionChange;
    use pbps_model::{Change, Extension, UidKind};
    let creates: std::collections::BTreeSet<_> = plan
        .changes
        .changes
        .iter()
        .filter_map(|p| {
            if let Change::Extension(ExtensionChange::CreateExtension { uid, .. }) = &p.change {
                Some(uid)
            } else {
                None
            }
        })
        .collect();
    #[derive(Default)]
    struct Chain<'a> {
        name: Option<&'a pbps_model::ObjectLocalName>,
        update: Option<(&'a Extension, &'a Extension)>,
        movement: Option<(&'a Extension, &'a Extension)>,
        requires: Option<&'a std::collections::BTreeSet<pbps_model::Uid>>,
        twice: bool,
    }
    let mut chains: std::collections::BTreeMap<&pbps_model::Uid, Chain<'_>> = Default::default();
    for p in &plan.changes.changes {
        let (uid, name, step, requires) =
            if let Change::Extension(ExtensionChange::UpdateExtension {
                uid,
                name,
                from,
                to,
                requires,
                ..
            }) = &p.change
            {
                (uid, name, (from, to), Some(requires))
            } else if let Change::Extension(ExtensionChange::SetExtensionSchema {
                uid,
                name,
                from,
                to,
                ..
            }) = &p.change
            {
                (uid, name, (from, to), None)
            } else {
                continue;
            };
        let chain = chains.entry(uid).or_default();
        let slot = if requires.is_some() {
            &mut chain.update
        } else {
            &mut chain.movement
        };
        chain.twice |= slot.replace(step).is_some() || chain.name.is_some_and(|n| n != name);
        chain.name = Some(name);
        chain.requires = chain.requires.or(requires);
    }
    let disagree = |name: &pbps_model::ObjectLocalName| {
        AdmissionError::message(format!(
            "extension evidence disagrees with the plan's change of `{}`",
            name.shown()
        ))
    };
    let mut pinned = std::collections::BTreeSet::new();
    for pin in &plan.extension_changes {
        let Some(chain) = chains.get(&pin.uid) else {
            return Err(disagree(&pin.name));
        };
        // Where the chain starts and ends: the update's `from` and the move's
        // `to`, or whichever is there.
        let (start, end) = (
            chain.update.or(chain.movement).map(|(from, _)| from),
            chain.movement.or(chain.update).map(|(_, to)| to),
        );
        let path_fits = match chain.update {
            Some((from, to)) => {
                pin.path.first() == Some(&from.version) && pin.path.last() == Some(&to.version)
            }
            None => pin.path.is_empty(),
        };
        if chain.name != Some(&pin.name)
            || chain.twice
            || start != Some(&pin.from)
            || end != Some(&pin.to)
            || pin.before.definition != pin.from
            || pin.after.definition != pin.to
            || !path_fits
            || !pinned.insert(&pin.uid)
        {
            return Err(disagree(&pin.name));
        }
    }
    for (uid, chain) in &chains {
        let name = chain.name.expect("a chain has a change");
        // An update keeps the schema it starts in, a move keeps the version, and
        // the move starts where the update ends.
        let steps_fit = chain
            .update
            .is_none_or(|(from, to)| from.schema == to.schema && from.version != to.version)
            && chain
                .movement
                .is_none_or(|(from, to)| from.version == to.version && from.schema != to.schema)
            && match (chain.update, chain.movement) {
                (Some((_, left)), Some((entry, _))) => left == entry,
                _ => true,
            };
        if !pinned.contains(uid)
            || !steps_fit
            || uid.kind() != UidKind::Extension
            || plan.ids.extensions.get(*uid) != Some(name)
            || chain
                .requires
                .is_some_and(|r| r.iter().any(|r| r == *uid || !creates.contains(r)))
        {
            return Err(disagree(name));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use pbps_model::RoleChange;
    use pbps_model::{Change, PlannedChange};
    fn role(name: &str) -> PlannedChange {
        PlannedChange::new(Change::Role(RoleChange::CreateRole {
            uid: pbps_model::Uid::derived(pbps_model::UidKind::Role, name, 0),
            name: name.into(),
        }))
    }
    fn wire(changes: ChangeSet) -> SavedPlan {
        SavedPlan::new(
            pbps_model::PlanOrigin::Database,
            "minimal",
            "2026-10-22T00:00:00Z",
            pbps_model::PlanBaseline {
                description: "fixed artifact oracle".into(),
                checksum: "baseline".into(),
                database_collation: None,
                time_zone: None,
            },
            changes,
            Default::default(),
        )
    }
    #[test]
    fn admission_keeps_the_reviewed_wire_order_and_fingerprint() {
        let wire = wire(ChangeSet {
            changes: vec![role("z"), role("a")],
        });
        let before = wire.wire_fingerprint();
        let admitted = admit(
            wire.clone(),
            &pbps_dialect::MinimalDialect,
            Path::new("plan.json"),
            &before,
        )
        .unwrap();
        assert_eq!(admitted.wire(), &wire);
        assert_eq!(admitted.checksum(), before);
        let again = admit(
            admitted.wire().clone(),
            &pbps_dialect::MinimalDialect,
            Path::new("plan.json"),
            &before,
        )
        .unwrap();
        assert_eq!(again.wire(), admitted.wire());
        let mut wrong = wire;
        wrong.version += 1;
        assert!(
            admit(
                wrong,
                &pbps_dialect::MinimalDialect,
                Path::new("plan.json"),
                &before
            )
            .is_err()
        );
    }
    #[test]
    fn sealing_rejects_replaced_operations_and_post_order_payload_edits() {
        let ordered = crate::order::singleton(
            role("a"),
            pbps_model::PlanMode::Transactional,
            &pbps_dialect::MinimalDialect,
        );
        let exact = wire(ordered.changes().clone());
        assert!(seal(ordered.clone(), exact.clone()).is_ok());
        let mut replaced = exact.clone();
        replaced.changes.changes[0] = role("b");
        assert!(seal(ordered.clone(), replaced).is_err());
        let mut strategy = exact;
        strategy.changes.changes[0].strategy.online = true;
        assert!(seal(ordered, strategy).is_err());
    }
}
