//! Routine pins: what `plan` seals about the routines it does not manage, and
//! what `apply` checks against it (DEC-319.1).
//!
//! The drift check covers the managed set. A routine outside it can still run
//! inside an apply — a CHECK the plan adds calls it, a probe evaluates it, a
//! trigger fires it — and its owner can replace it after approval. Nothing can
//! lock `pg_proc` for an account short of a superuser, so this detects rather
//! than prevents: every routine a non-superuser could replace is pinned by its
//! catalog row, and `apply` recomputes the pins before its probes, before its
//! first statement and before it records.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, bail};
use pbps_db::Conn;
use pbps_db::fingerprint::FingerprintKey;
use pbps_dialect::routines::RoutineAdmission;
use pbps_model::escape::Escaped;
use pbps_model::{ModuleId, RoutineArg, RoutineId, RoutinePin, RoutinePins, TableName};

use crate::db::Target;
use crate::engine::features::{declared_types, routine_pins, type_pin_replay};
use pbps_config::Project;

/// The versioned rule every pin digest is made under. v2 is one digest per
/// routine (DEC-2333.1); a v1 digest covered a schema's routines together.
const RULE: &str = "pbps/external-routine-pin/v2";

/// Where a check runs, which decides how it reads and what its refusal says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Check<'a> {
    /// Under the lock, before the pre-flight probes, with no transaction open.
    BeforeProbes,
    /// Inside the apply transaction, before a statement.
    BeforeStatements {
        executed: &'a [pbps_dialect::Statement],
    },
    /// Inside the apply transaction, after the read-back and before `record`.
    BeforeRecording {
        executed: &'a [pbps_dialect::Statement],
    },
    /// After recording, still inside the transaction, before COMMIT.
    BeforeCommit {
        executed: &'a [pbps_dialect::Statement],
    },
    /// A staged step, before its statement runs. No transaction is open.
    BeforeStep {
        step: usize,
        total: usize,
        executed: &'a [pbps_dialect::Statement],
    },
    /// A staged step, after its statement committed and before its checkpoint.
    AfterStep {
        step: usize,
        total: usize,
        executed: &'a [pbps_dialect::Statement],
    },
    /// A staged row write, inside its own transaction, after the statement
    /// and before the commit (#428).
    BeforeStepCommits {
        step: usize,
        total: usize,
        executed: &'a [pbps_dialect::Statement],
    },
    /// A staged run's closing read, before the ordinary entry that says it
    /// finished. A `--resume` with no step left reaches only this one.
    BeforeClosing {
        executed: &'a [pbps_dialect::Statement],
    },
}

impl<'a> Check<'a> {
    pub(crate) fn within(self) -> pbps_db::TransactionOwner {
        match self {
            Check::BeforeStatements { .. }
            | Check::BeforeRecording { .. }
            | Check::BeforeCommit { .. }
            | Check::BeforeStepCommits { .. } => pbps_db::TransactionOwner::CallersTransaction,
            Check::BeforeProbes
            | Check::BeforeStep { .. }
            | Check::AfterStep { .. }
            | Check::BeforeClosing { .. } => pbps_db::TransactionOwner::OwnTransaction,
        }
    }

    pub(crate) fn executed(self) -> &'a [pbps_dialect::Statement] {
        match self {
            Check::BeforeProbes => &[],
            Check::BeforeStatements { executed }
            | Check::BeforeRecording { executed }
            | Check::BeforeCommit { executed }
            | Check::BeforeClosing { executed }
            | Check::BeforeStep { executed, .. }
            | Check::AfterStep { executed, .. }
            | Check::BeforeStepCommits { executed, .. } => executed,
        }
    }

    fn when(self) -> String {
        match self {
            Check::BeforeProbes => "before the pre-flight probes".to_owned(),
            Check::BeforeStatements { .. } => "before a statement".to_owned(),
            Check::BeforeRecording { .. } => "after the statements, before recording".to_owned(),
            Check::BeforeCommit { .. } => "before COMMIT".to_owned(),
            Check::BeforeStep { step, total, .. } => format!("before statement {step} of {total}"),
            Check::AfterStep { step, total, .. } => {
                format!("after statement {step} of {total} committed")
            }
            Check::BeforeClosing { .. } => "before the staged run's closing entry".to_owned(),
            Check::BeforeStepCommits { step, total, .. } => {
                format!("after statement {step} of {total} ran, before it committed")
            }
        }
    }
}

/// The recorded scope, independent of the saved plan's optional pin fields.
pub struct Managed {
    pub modules: BTreeSet<ModuleId>,
    pub references: BTreeSet<pbps_model::TypeRef>,
    pub declared_types: BTreeSet<pbps_model::Uid>,
}

/// Preserve external requirements independently of same-named lifecycle steps.
pub(crate) fn external_references(
    schema: &pbps_model::Schema,
    ids: &pbps_model::IdsFile,
) -> BTreeSet<pbps_model::TypeRef> {
    use pbps_diff::identity::type_refs::{TypeIdentity, TypeResolver, TypeSide};
    let resolver = TypeResolver::new(ids, ids);
    crate::engine::type_references(schema)
        .into_iter()
        .filter(|r| {
            matches!(
                resolver.resolve(TypeSide::Base, r),
                TypeIdentity::ExternalOrUnrecorded(_)
            )
        })
        .collect()
}

pub(crate) fn declared_requirements(
    schema: &pbps_model::Schema,
    ids: &pbps_model::IdsFile,
) -> BTreeSet<pbps_model::Uid> {
    use pbps_diff::identity::type_refs::{TypeIdentity, TypeResolver, TypeSide};
    let resolver = TypeResolver::new(ids, ids);
    crate::engine::type_references(schema)
        .iter()
        .chain(schema.types.keys())
        .filter_map(|r| match resolver.resolve(TypeSide::Base, r) {
            TypeIdentity::Declared(uid) => Some(uid.clone()),
            TypeIdentity::ExternalOrUnrecorded(_) => None,
        })
        .collect()
}

pub(crate) fn require_declared_types(
    required: &BTreeSet<pbps_model::Uid>,
    pins: &[pbps_model::DeclaredTypePin],
    changes: &pbps_model::ChangeSet,
) -> anyhow::Result<()> {
    for uid in required {
        if !pins.iter().any(|p| &p.uid == uid)
            && !changes.changes.iter().any(|s| matches!(&s.change, pbps_model::Change::Type(pbps_model::TypeChange::DropType { uid: dropped, .. }) if dropped == uid))
        {
            bail!("plan has no declared type pin for uid `{uid}`; plan again against the database");
        }
    }
    Ok(())
}

/// The approved artifact and its environment, borrowed at execution boundaries.
pub struct Approved<'a> {
    pub project: &'a Project,
    pub target: &'a Target,
    pub plan: &'a pbps_model::SavedPlan,
    pub managed: &'a Managed,
}

impl Approved<'_> {
    pub async fn check(&self, conn: &mut Conn, at: Check<'_>) -> anyhow::Result<()> {
        check(conn, self.project, self.target, self.plan, self.managed, at).await
    }

    /// The admission rule of the plan's own project and saved opt-in. Review
    /// admits only the routines the plan showed and pinned (DEC-2563.2), and
    /// each site refuses any other where it vets, before it evaluates.
    #[must_use]
    pub fn admission(&self) -> RoutineAdmission {
        applying(self.project, self.plan)
    }
}

/// Apply's admission for `plan`: the routines it showed and pinned, and no others.
#[must_use]
pub fn applying(project: &Project, plan: &pbps_model::SavedPlan) -> RoutineAdmission {
    RoutineAdmission::new(
        project.config.trusted_roles.iter().cloned(),
        plan.pin_type_routines,
    )
    .approving(plan.type_routines.iter().map(|r| r.oid))
}

/// The admission rule of a command that is about to plan.
#[must_use]
pub fn admission(project: &Project) -> RoutineAdmission {
    RoutineAdmission::new(
        project.config.trusted_roles.iter().cloned(),
        project.config.pin_type_routines,
    )
    .deferring()
}

/// The pins `plan` writes into a PostgreSQL plan, or `None` when nothing is
/// in the set.
///
/// A non-empty set needs the environment's key. Without one the plan is
/// refused rather than written unpinned, because an unpinned plan is the
/// window this exists to close.
pub(crate) async fn seal<S: crate::engine::PlanSession>(
    session: &S,
    conn: &mut Conn,
    project: &Project,
    target: &Target,
    managed: &BTreeSet<ModuleId>,
) -> anyhow::Result<Option<RoutinePins>> {
    let Some(read) = routine_pins::pinned_routines(session, conn)
        .await
        .context("could not read the routines this plan pins (DEC-319.1)")?
    else {
        return Ok(None);
    };
    let routines = unmanaged(read.routines, managed);
    if routines.is_empty() {
        return Ok(None);
    }
    let key = key(project, target).map_err(|why| {
        anyhow::anyhow!(
            "`{}` has routines outside the managed set that a role short of a superuser can \
             replace, in {}. A plan pins them against replacement until it has run \
             (DEC-319.1), under the environment's fingerprint key, and {why}.\nGenerate one \
             with `pbps key generate`, give it to this environment as `fingerprint_key_env` \
             or `fingerprint_key_file` in pbps.yml, and plan again.",
            target.label,
            schema_names(&routines)
        )
    })?;
    Ok(Some(RoutinePins {
        key_id: key.id().as_str().to_owned(),
        server_version: read.server_version,
        routines: digests(&key, &routines),
    }))
}

/// Recomputes the pins and refuses any difference from the plan's.
///
/// `managed` is the union of every module the plan could hold at any point of
/// its run, so that a routine it creates, rebuilds or drops never reads as an
/// unmanaged one arriving or leaving.
pub async fn check(
    conn: &mut Conn,
    project: &Project,
    target: &Target,
    plan: &pbps_model::SavedPlan,
    managed: &Managed,
    at: Check<'_>,
) -> anyhow::Result<()> {
    let selected = crate::engine::apply_session::selected(conn.driver());
    pbps_cli::with_plan_dialect!(&selected, |session| {
        check_with_session(
            session,
            conn,
            &Approved {
                project,
                target,
                plan,
                managed,
            },
            at,
        )
        .await
    })
}

pub(crate) async fn check_with_session<D: crate::engine::ApplySession>(
    session: &D,
    conn: &mut Conn,
    approved: &Approved<'_>,
    at: Check<'_>,
) -> anyhow::Result<()> {
    let Approved {
        project,
        target,
        plan,
        managed,
    } = *approved;
    declared_types::declared_type_replay(session, conn, approved, at).await?;
    type_pin_replay::external_catalog(session, conn, approved, at).await?;
    check_selected(session, conn, approved, at).await?;
    let pins = plan.routine_pins.as_ref();
    let Some(read) = routine_pins::replaceable_rows(session, conn, at)
        .await
        .with_context(|| {
            format!(
                "could not read the routines this plan pins, {} (DEC-319.1)",
                at.when()
            )
        })?
    else {
        return Ok(());
    };
    let mut now = unmanaged(read.routines, &managed.modules);
    let released = match releasing(&plan.extension_drops, &plan.extension_changes) {
        None => Released::default(),
        Some(releasing) => released(session, conn, plan, &releasing, pins, &now)
            .await
            .with_context(|| {
                format!(
                    "could not read which routines this plan's package changes replaced, {} \
                     (DEC-319.1)",
                    at.when()
                )
            })?,
    };
    now.retain(|oid, _| !released.replaced.contains(oid));
    let refuse = |what: String| -> anyhow::Error {
        anyhow::anyhow!(
            "{what}, found {} on `{}`.\nA routine this plan can run was changed after the plan \
             was approved (DEC-319.1). Look at what changed, then plan again with \
             `pbps plan --db`.",
            at.when(),
            target.label
        )
    };
    let Some(pins) = pins else {
        if now.is_empty() {
            return Ok(());
        }
        return Err(refuse(format!(
            "the plan pinned no routine, and {} now holds routines a role short of a \
             superuser can replace: {}",
            schema_names(&now),
            Differences {
                added: now.values().map(|r| r.signature.clone()).collect(),
                ..Differences::default()
            }
        )));
    };
    if read.server_version != pins.server_version {
        return Err(refuse(format!(
            "the plan was made against server version {}, and the server is now {}",
            pins.server_version, read.server_version
        )));
    }
    let key = key(project, target).map_err(|why| {
        anyhow::anyhow!(
            "this plan pins routines under fingerprint key {}, and {why}.\n\
             Give `{}` its key, or plan again under the key it has.",
            pins.key_id,
            target.label
        )
    })?;
    if key.id().as_str() != pins.key_id {
        bail!(
            "this plan pins routines under fingerprint key {}, and `{}` has key {}.\n\
             A pin made under one key is no evidence under another (DEC-952.1). Plan again \
             under this environment's key.",
            pins.key_id,
            target.label,
            key.id()
        );
    }
    let mut expected = pins.routines.clone();
    expected.retain(|oid, _| !released.gone.contains(oid) && !released.replaced.contains(oid));
    let changed = differing(&expected, &digests(&key, &now));
    if changed.is_empty() {
        return Ok(());
    }
    Err(refuse(format!("pinned routines changed: {changed}")))
}

/// Seal reviewed roots with the same canonical catalog rows and HMAC as
/// DEC-319.1, including roots excluded from that rule's broad replaceable set.
pub async fn seal_selected(
    conn: &mut Conn,
    project: &Project,
    target: &Target,
    mut roots: BTreeSet<i64>,
    sites: &RoutineAdmission,
) -> anyhow::Result<(Vec<pbps_model::TypeRoutine>, Option<RoutinePins>)> {
    // `roots` are the referenced types' routines, which the engine read; to
    // them are added those the plan's expressions reached (`sites`:
    // conversions, requirements and copy conversions, vetted by now).
    roots.extend(sites.reviewed());
    if roots.is_empty() {
        return Ok((Vec::new(), None));
    }
    let (read, sources) = pbps_pg::pins::selected(
        conn,
        pbps_db::TransactionOwner::OwnTransaction,
        &roots.into_iter().collect::<Vec<_>>(),
    )
    .await?;
    let key = key(project, target).map_err(anyhow::Error::msg)?;
    let pins = RoutinePins {
        key_id: key.id().as_str().to_owned(),
        server_version: read.server_version,
        routines: digests(&key, &unmanaged(read.routines, &BTreeSet::new())),
    };
    Ok((sources, Some(pins)))
}

async fn check_selected<D: crate::engine::ApplySession>(
    session: &D,
    conn: &mut Conn,
    approved: &Approved<'_>,
    at: Check<'_>,
) -> anyhow::Result<()> {
    let Approved {
        project,
        target,
        plan,
        ..
    } = *approved;
    if project.config.pin_type_routines != plan.pin_type_routines {
        bail!("pin_type_routines changed since planning; plan again against the database");
    }
    let roots = routine_pins::reviewed_input_roots(session, conn, approved, at).await?;
    // The plan also holds what its expressions reached; the sites that run them
    // check that set themselves (`Admission::approving`).
    let expected: BTreeSet<_> = plan.type_routines.iter().map(|r| r.oid).collect();
    if !roots.is_subset(&expected) || expected.len() != plan.type_routines.len() {
        bail!("the reviewed routine set changed; plan again (DEC-2181.2, DEC-2563.2)");
    }
    let Some(pins) = &plan.type_routine_pins else {
        if expected.is_empty() {
            return Ok(());
        }
        bail!("the plan has no reviewed type routine pins; plan again");
    };
    let (read, sources) =
        routine_pins::selected_rows(session, conn, at, &expected.into_iter().collect::<Vec<_>>())
            .await?;
    let key = key(project, target).map_err(anyhow::Error::msg)?;
    let now = digests(&key, &unmanaged(read.routines, &BTreeSet::new()));
    let standing = unretired(session, conn, plan, &pins.routines).await?;
    let changed = differing(&standing, &now);
    if pins.key_id != key.id().as_str()
        || pins.server_version != read.server_version
        || !changed.is_empty()
        || !sources.iter().eq(plan
            .type_routines
            .iter()
            .filter(|r| !pins.routines.contains_key(&r.oid) || standing.contains_key(&r.oid)))
    {
        let which = if changed.is_empty() {
            String::new()
        } else {
            format!(": {changed}")
        };
        bail!(
            "reviewed type routines changed{which}, found {} on `{}`; plan again (DEC-2181.2)",
            at.when(),
            target.label
        );
    }
    Ok(())
}

/// `pinned` without the routines this plan's package drops have removed. The
/// checks run after the statements as well as before, and a `DROP EXTENSION`
/// takes the package's routines with it (DEC-2448.11). While the package is
/// installed every pin is held.
async fn unretired<D: crate::engine::ApplySession>(
    session: &D,
    conn: &mut Conn,
    plan: &pbps_model::SavedPlan,
    pinned: &BTreeMap<i64, RoutinePin>,
) -> Result<BTreeMap<i64, RoutinePin>, pbps_db::DbError> {
    let mut left = pinned.clone();
    let members = dropped_members(&plan.extension_drops, pinned);
    if !members.is_empty() {
        let gone = routine_pins::retired_rows(session, conn, &members, &plan.changes).await?;
        left.retain(|oid, _| !gone.contains(oid));
    }
    Ok(left)
}

/// What this plan's own package statements have done to the routines it
/// pinned. The checks run after the statements as well as before, so a pin that
/// such a statement has made obsolete leaves the comparison, and only once the
/// database shows the statement ran.
#[derive(Debug, Default)]
struct Released {
    /// Pinned routines that need not exist: a drop took them with its package
    /// (DEC-2448.11), or an update removed them from it.
    gone: BTreeSet<i64>,
    /// Members an update leaves, whose pinned digest and presence in the pins
    /// are not compared: what they are is what the approved update made them,
    /// held to the manifest the rehearsal sealed (DEC-2447.15).
    replaced: BTreeSet<i64>,
}

/// The signature of each routine read now, by OID.
fn signatures(now: &BTreeMap<i64, Unmanaged>) -> BTreeMap<i64, String> {
    now.iter()
        .map(|(oid, r)| (*oid, r.signature.clone()))
        .collect()
}

/// The package statements of a plan that can make a pin obsolete.
struct Releasing<'a> {
    drops: bool,
    updates: Vec<&'a pbps_model::ExtensionChangePin>,
}

/// `None` for a plan with no drop and no update of a package, which is most
/// plans: the checks run at every statement, and such a plan has nothing to read
/// or copy for them. A move alone changes no version and releases nothing.
fn releasing<'a>(
    drops: &[pbps_model::ExtensionDropPin],
    changes: &'a [pbps_model::ExtensionChangePin],
) -> Option<Releasing<'a>> {
    let updates: Vec<_> = changes
        .iter()
        .filter(|c| c.from.version != c.to.version)
        .collect();
    (!drops.is_empty() || !updates.is_empty()).then_some(Releasing {
        drops: !drops.is_empty(),
        updates,
    })
}

/// [`Released`] for this plan, over the routines it pinned and the ones `now`
/// holds. A failed read is an error, never "nothing was released".
///
/// Only the routines pinned against replacement (DEC-319.1) are released by an
/// update. The reviewed ones (DEC-2181.2) stay held to what was reviewed: no
/// plan that updates a package was found to reach a review, since a conversion
/// beside an update is the resolver's refusal and a base type's input function
/// is not one a review admits.
async fn released<D: crate::engine::ApplySession>(
    session: &D,
    conn: &mut Conn,
    plan: &pbps_model::SavedPlan,
    releasing: &Releasing<'_>,
    pins: Option<&RoutinePins>,
    now: &BTreeMap<i64, Unmanaged>,
) -> Result<Released, pbps_db::DbError> {
    let none = BTreeMap::new();
    let pinned = pins.map_or(&none, |p| &p.routines);
    let mut released = Released::default();
    if releasing.drops {
        let installed = unretired(session, conn, plan, pinned).await?;
        released.gone = pinned
            .keys()
            .filter(|oid| !installed.contains_key(oid))
            .copied()
            .collect();
    }
    if releasing.updates.is_empty() {
        return Ok(released);
    }
    let asked: Vec<i64> = pinned.keys().copied().collect();
    let now = signatures(now);
    for change in &releasing.updates {
        let Some(rows) = routine_pins::updated_rows(
            session,
            conn,
            change.name.raw(),
            &change.to.version,
            &asked,
        )
        .await?
        else {
            continue;
        };
        released.update(change, &rows, pinned, &now);
    }
    Ok(released)
}

impl Released {
    /// What one update that has run releases. A routine is a replaced one only
    /// when it is a member of the package now **and** the sealed manifest the
    /// rehearsal read after the update lists it: a routine that merely has a
    /// member's signature does not stand in. The manifest's signatures are read
    /// as the schema the package stands in now spells them, which is not yet the
    /// one the manifest names while a move of the same plan is still to run. A
    /// pinned one is gone only when the package listed it before and no routine
    /// has its OID.
    fn update(
        &mut self,
        change: &pbps_model::ExtensionChangePin,
        rows: &pbps_dialect::routines::AfterUpdate,
        pinned: &BTreeMap<i64, RoutinePin>,
        now: &BTreeMap<i64, String>,
    ) {
        let before = member_signatures(&change.before);
        let after: BTreeSet<String> = change
            .after
            .members
            .iter()
            .map(|m| m.relocated_spelled(&change.to.schema, &rows.schema, &rows.spelled))
            .filter_map(|m| member_signature(&m))
            .collect();
        let seen = pinned
            .iter()
            .map(|(oid, pin)| (oid, &pin.signature))
            .chain(now.iter());
        for (oid, signature) in seen {
            if rows.members.contains(oid) && after.contains(signature) {
                self.replaced.insert(*oid);
            }
        }
        for (oid, pin) in pinned {
            if before.contains(&pin.signature) && !rows.existing.contains(oid) {
                self.gone.insert(*oid);
            }
        }
    }
}

/// The routines a sealed manifest lists, each as a pin spells it.
fn member_signatures(manifest: &pbps_model::ExtensionProvider) -> BTreeSet<String> {
    manifest
        .members
        .iter()
        .filter_map(member_signature)
        .collect()
}

/// The pinned routines the sealed manifest of a dropped package lists, each
/// with that package.
fn dropped_members<'a>(
    drops: &'a [pbps_model::ExtensionDropPin],
    pinned: &BTreeMap<i64, RoutinePin>,
) -> Vec<(i64, &'a str)> {
    let mut out = Vec::new();
    for dropped in drops {
        let held = member_signatures(&dropped.manifest);
        out.extend(
            pinned
                .iter()
                .filter(|(_, pin)| held.contains(&pin.signature))
                .map(|(oid, _)| (*oid, dropped.name.raw())),
        );
    }
    out
}

/// [`signature`] of a manifest's routine member. The manifest spells argument
/// types as `pg_identify_object_as_address` does, which qualifies `pg_catalog`
/// where a pin read, under the empty `search_path`, does not.
fn member_signature(member: &pbps_model::ProviderMember) -> Option<String> {
    if !matches!(
        member.class.as_str(),
        "function" | "procedure" | "aggregate"
    ) {
        return None;
    }
    let [schema, name] = member.names.as_slice() else {
        return None;
    };
    Some(signature(&pbps_dialect::routines::Routine {
        oid: 0,
        schema: schema.clone(),
        name: name.clone(),
        args: member
            .args
            .iter()
            .map(|a| a.strip_prefix("pg_catalog.").unwrap_or(a).to_owned())
            .collect(),
        input: String::new(),
    }))
}

/// Full sources are review data; terminal rendering escapes control characters.
pub const TYPE_ROUTINE_APPROVAL: &str = "Approving this plan approves the shown routines, whatever they call as those routines stand at plan time, and any SQL they build from data that pbps cannot show.";

pub fn reviewed_sources(routines: &[pbps_model::TypeRoutine]) -> String {
    if routines.is_empty() {
        return String::new();
    }
    let mut out = format!(
        "{TYPE_ROUTINE_APPROVAL}\nPlan-time probes requiring these routines are unchecked until source review; apply checks them.\n"
    );
    for routine in routines {
        out.push_str(&format!(
            "{}\n",
            pbps_model::escape::Escaped(&routine.definition)
        ));
    }
    out
}

/// One routine in the pin set, ready to be digested.
struct Unmanaged {
    schema: String,
    /// Schema-qualified name and argument types, for messages (see
    /// [`signature`]).
    signature: String,
    /// The canonical catalog row the digest is made over.
    input: String,
}

/// The routines that the plan does not manage, keyed by `pg_proc.oid`.
fn unmanaged(
    routines: Vec<pbps_dialect::routines::Routine>,
    managed: &BTreeSet<ModuleId>,
) -> BTreeMap<i64, Unmanaged> {
    routines
        .into_iter()
        .filter(|routine| !is_managed(routine, managed))
        .map(|routine| {
            (
                routine.oid,
                Unmanaged {
                    signature: signature(&routine),
                    schema: routine.schema,
                    input: routine.input,
                },
            )
        })
        .collect()
}

/// The routine's identity as the model spells it, so that overloads differ and
/// a name is escaped once, where it is shown. An argument list the model's
/// identity cannot hold still gets a signature, joined as the catalog gave it.
fn signature(routine: &pbps_dialect::routines::Routine) -> String {
    match routine_id(routine) {
        Some(id) => id.raw().to_string(),
        None => format!(
            "{}.{}({})",
            routine.schema,
            routine.name,
            routine.args.join(",")
        ),
    }
}

fn routine_id(routine: &pbps_dialect::routines::Routine) -> Option<RoutineId> {
    let args = routine
        .args
        .iter()
        .map(|a| a.parse::<RoutineArg>())
        .collect::<Result<Vec<_>, _>>()
        .ok()?;
    Some(RoutineId::new(
        TableName::new(&routine.schema, &routine.name),
        args,
    ))
}

/// Whether the plan manages this routine, by the identity the pull gives it.
///
/// An argument list that does not parse as the model's routine identity cannot
/// be a managed routine's, so it is pinned: a failure to match errs towards
/// pinning, never towards leaving out.
fn is_managed(routine: &pbps_dialect::routines::Routine, managed: &BTreeSet<ModuleId>) -> bool {
    routine_id(routine).is_some_and(|id| managed.contains(&ModuleId::Routine(id)))
}

/// One digest per routine. The OID is a component beside the input, which
/// carries it too, so a digest cannot be moved to another entry.
fn digests(key: &FingerprintKey, routines: &BTreeMap<i64, Unmanaged>) -> BTreeMap<i64, RoutinePin> {
    routines
        .iter()
        .map(|(oid, routine)| {
            let component = oid.to_string();
            let mac = key.mac(&[
                RULE.as_bytes(),
                component.as_bytes(),
                routine.input.as_bytes(),
            ]);
            (
                *oid,
                RoutinePin {
                    signature: routine.signature.clone(),
                    digest: mac.iter().map(|b| format!("{b:02x}")).collect(),
                },
            )
        })
        .collect()
}

/// What differs between the pinned routines and the ones found now.
#[derive(Debug, Default, PartialEq, Eq)]
struct Differences {
    /// Pinned, present, and digested differently.
    changed: Vec<String>,
    /// Present now and never pinned.
    added: Vec<String>,
    /// Pinned and gone from the set.
    removed: Vec<String>,
}

impl Differences {
    fn is_empty(&self) -> bool {
        self.changed.is_empty() && self.added.is_empty() && self.removed.is_empty()
    }
}

impl std::fmt::Display for Differences {
    /// Every routine, named as the plan recorded it or, for one the plan never
    /// saw, as the catalog has it now. A signature is shown escaped.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut parts = Vec::new();
        for (what, names) in [
            ("changed", &self.changed),
            ("added", &self.added),
            ("removed", &self.removed),
        ] {
            if !names.is_empty() {
                let names: Vec<_> = names.iter().map(|n| format!("`{}`", Escaped(n))).collect();
                parts.push(format!("{what} {}", names.join(", ")));
            }
        }
        f.write_str(&parts.join("; "))
    }
}

fn differing(planned: &BTreeMap<i64, RoutinePin>, now: &BTreeMap<i64, RoutinePin>) -> Differences {
    let mut found = Differences::default();
    for (oid, pin) in planned {
        match now.get(oid) {
            Some(current) if current.digest == pin.digest => {}
            Some(_) => found.changed.push(pin.signature.clone()),
            None => found.removed.push(pin.signature.clone()),
        }
    }
    for (oid, current) in now {
        if !planned.contains_key(oid) {
            found.added.push(current.signature.clone());
        }
    }
    found
}

/// The schemas holding pinned routines, with a count each.
fn schema_names(routines: &BTreeMap<i64, Unmanaged>) -> String {
    let mut schemas: BTreeMap<&str, usize> = BTreeMap::new();
    for routine in routines.values() {
        *schemas.entry(&routine.schema).or_default() += 1;
    }
    schemas
        .into_iter()
        .map(|(schema, n)| format!("`{}` ({n})", Escaped(schema)))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The environment's fingerprint key, or a sentence saying why there is none.
fn key(project: &Project, target: &Target) -> Result<FingerprintKey, String> {
    let Some(environment) = target.environment() else {
        return Err(
            "a bare `--db` target names no environment and so no fingerprint key; connect \
             with `--env`"
                .to_owned(),
        );
    };
    let source = project
        .fingerprint_key_source(environment)
        .map_err(|e| format!("environment `{environment}`'s fingerprint key: {e}"))?;
    let loaded = match source {
        None => {
            return Err(format!(
                "environment `{environment}` configures no fingerprint key"
            ));
        }
        Some(pbps_config::FingerprintKeySource::Env(var)) => FingerprintKey::from_env(&var),
        Some(pbps_config::FingerprintKeySource::File(path)) => FingerprintKey::from_file(&path),
    };
    loaded.map_err(|e| format!("environment `{environment}`'s fingerprint key: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn routine(
        oid: i64,
        schema: &str,
        name: &str,
        args: &[&str],
        input: &str,
    ) -> pbps_dialect::routines::Routine {
        pbps_dialect::routines::Routine {
            oid,
            schema: schema.to_owned(),
            name: name.to_owned(),
            args: args.iter().map(|a| (*a).to_owned()).collect(),
            input: input.to_owned(),
        }
    }

    fn key(byte: u8) -> FingerprintKey {
        FingerprintKey::parse(&base64_of(&[byte; 32]), "test").unwrap()
    }

    fn base64_of(bytes: &[u8]) -> String {
        use base64::Engine as _;
        base64::engine::general_purpose::STANDARD.encode(bytes)
    }

    fn pins(
        key: &FingerprintKey,
        routines: Vec<pbps_dialect::routines::Routine>,
    ) -> BTreeMap<i64, RoutinePin> {
        digests(key, &unmanaged(routines, &BTreeSet::new()))
    }

    fn named(planned: &BTreeMap<i64, RoutinePin>, now: &BTreeMap<i64, RoutinePin>) -> String {
        differing(planned, now).to_string()
    }

    #[test]
    fn only_a_dropped_packages_own_routines_may_leave_the_comparison() {
        let member = |class: &str, name: &str, args: &[&str]| pbps_model::ProviderMember {
            class: class.to_owned(),
            names: vec!["ext".to_owned(), name.to_owned()],
            args: args.iter().map(|a| (*a).to_owned()).collect(),
        };
        let definition = pbps_model::Extension {
            schema: "ext".into(),
            version: "1.0".into(),
        };
        let dropped = pbps_model::ExtensionDropPin {
            uid: "e_aaaaaa".parse().unwrap(),
            name: "pg_trgm".into(),
            definition: definition.clone(),
            manifest: pbps_model::ExtensionProvider {
                definition,
                requires: BTreeSet::new(),
                members: [
                    // As `pg_identify_object_as_address` spells the arguments.
                    member(
                        "function",
                        "similarity",
                        &["pg_catalog.text", "pg_catalog.text"],
                    ),
                    member(
                        "function",
                        "consistent",
                        &["pg_catalog.internal", "smallint", "pg_catalog.oid[]"],
                    ),
                    member("procedure", "refresh", &[]),
                    member("aggregate", "total", &["ext.vector"]),
                    // Not a routine, though a routine could be written like it.
                    member("type", "vector", &[]),
                ]
                .into(),
            },
            outside: BTreeSet::new(),
        };
        let sealed = pins(
            &key(1),
            vec![
                routine(1, "ext", "similarity", &["text", "text"], ""),
                routine(
                    2,
                    "ext",
                    "consistent",
                    &["internal", "smallint", "oid[]"],
                    "",
                ),
                routine(3, "ext", "refresh", &[], ""),
                routine(4, "ext", "total", &["ext.vector"], ""),
                // Another overload, another schema, a routine of no package and
                // one named like the member that is not a routine.
                routine(5, "ext", "similarity", &["text", "integer"], ""),
                routine(6, "app", "similarity", &["text", "text"], ""),
                routine(7, "ext", "mine", &[], ""),
                routine(8, "ext", "vector", &[], ""),
            ],
        );
        assert_eq!(
            dropped_members(std::slice::from_ref(&dropped), &sealed),
            [1, 2, 3, 4].map(|oid| (oid, "pg_trgm"))
        );
        // A plan that drops no package leaves every pin in the comparison.
        assert!(dropped_members(&[], &sealed).is_empty());
    }

    /// An update releases a member only while the database lists it as one and
    /// the rehearsal sealed it afterwards, and calls a pinned member gone only
    /// when the package listed it and its OID is nowhere (DEC-2447.15).
    #[test]
    fn an_update_releases_only_what_its_package_held_or_now_holds() {
        let manifest = |names: &[&str]| pbps_model::ExtensionProvider {
            definition: pbps_model::Extension {
                schema: "ext".into(),
                version: "1.0".into(),
            },
            requires: BTreeSet::new(),
            members: names
                .iter()
                .map(|name| pbps_model::ProviderMember {
                    class: "function".to_owned(),
                    names: vec!["ext".to_owned(), (*name).to_owned()],
                    args: Vec::new(),
                })
                .collect(),
        };
        let change = pbps_model::ExtensionChangePin {
            uid: "e_aaaaaa".parse().unwrap(),
            name: "alpha".into(),
            from: manifest(&[]).definition,
            to: manifest(&[]).definition,
            path: Vec::new(),
            before: manifest(&["kept", "removed", "recreated", "detached"]),
            after: manifest(&["kept", "recreated", "added"]),
        };
        let key = key(1);
        let sealed = pins(
            &key,
            vec![
                routine(1, "ext", "kept", &[], ""),
                routine(2, "ext", "removed", &[], ""),
                routine(3, "ext", "recreated", &[], ""),
                // Left the package and still exists.
                routine(4, "ext", "detached", &[], ""),
                // Gone, but never the package's.
                routine(5, "ext", "outside", &[], ""),
                // A member's signature on a routine that is no member.
                routine(6, "ext", "added", &[], ""),
            ],
        );
        let now: BTreeMap<i64, String> = [
            (1, "ext.kept()"),
            (4, "ext.detached()"),
            (6, "ext.added()"),
            (30, "ext.recreated()"),
            (70, "ext.added()"),
        ]
        .into_iter()
        .map(|(oid, name)| (oid, name.to_owned()))
        .collect();
        let mut released = Released::default();
        released.update(
            &change,
            &pbps_dialect::routines::AfterUpdate {
                schema: "ext".into(),
                spelled: "ext".into(),
                members: [1, 30, 70].into(),
                existing: [1, 4, 6].into(),
            },
            &sealed,
            &now,
        );
        assert_eq!(released.replaced, BTreeSet::from([1, 30, 70]));
        assert_eq!(released.gone, BTreeSet::from([2, 3]));
    }

    /// A plan that updates and moves a package seals the members as the
    /// destination spells them, and runs the update first: each member is known
    /// by the name it has at the step being checked, and by no other.
    #[test]
    fn a_member_is_released_under_the_name_it_has_before_and_after_the_move() {
        let at = |schema: &str| pbps_model::Extension {
            schema: schema.into(),
            version: "1.0".into(),
        };
        let member = |schema: &str| pbps_model::ProviderMember {
            class: "function".to_owned(),
            names: vec![schema.to_owned(), "f".to_owned()],
            args: vec![format!("{schema}.t")],
        };
        let manifest = |schema: &str| pbps_model::ExtensionProvider {
            definition: at(schema),
            requires: BTreeSet::new(),
            members: [member(schema)].into(),
        };
        let change = pbps_model::ExtensionChangePin {
            uid: "e_aaaaaa".parse().unwrap(),
            name: "alpha".into(),
            from: at("ext"),
            to: at("moved"),
            path: Vec::new(),
            before: manifest("ext"),
            after: manifest("moved"),
        };
        let sealed = pins(&key(1), vec![routine(1, "ext", "f", &["ext.t"], "")]);
        let released = |stands: &str, now: &str| {
            let mut released = Released::default();
            released.update(
                &change,
                &pbps_dialect::routines::AfterUpdate {
                    schema: stands.into(),
                    spelled: stands.into(),
                    members: [1, 2].into(),
                    existing: [1].into(),
                },
                &sealed,
                // A second member, as the update would add it.
                &[(2, format!("{now}.f({now}.t)"))].into(),
            );
            released.replaced
        };
        // Updated, not yet moved: the pin and the live name are the old one's.
        assert_eq!(released("ext", "ext"), BTreeSet::from([1, 2]));
        // Moved: the live name is the destination's, and releases the pin too.
        assert!(released("moved", "moved").contains(&2));
        // Negatives: the name of the step that is not the current one.
        assert!(!released("ext", "moved").contains(&2));
        assert!(!released("moved", "ext").contains(&2));
        assert!(!released("ext", "other").contains(&2));
    }

    /// The step in between spells the schema as the engine does, and only the
    /// schema: a routine named as the destination is keeps its own name, and a
    /// keyword schema is quoted in front of its types (DEC-2447.15).
    #[test]
    fn the_step_between_an_update_and_a_move_translates_the_schema_and_nothing_else() {
        let at = |schema: &str| pbps_model::Extension {
            schema: schema.into(),
            version: "1.0".into(),
        };
        for (from, from_spelled, to) in [("ext", "ext", "f"), ("order", "\"order\"", "moved")] {
            let member = pbps_model::ProviderMember {
                class: "function".to_owned(),
                names: vec![to.to_owned(), "f".to_owned()],
                args: vec![format!("{to}.t")],
            };
            let manifest = |schema: &str| pbps_model::ExtensionProvider {
                definition: at(schema),
                requires: BTreeSet::new(),
                members: [member.clone()].into(),
            };
            let change = pbps_model::ExtensionChangePin {
                uid: "e_aaaaaa".parse().unwrap(),
                name: "alpha".into(),
                from: at(from),
                to: at(to),
                path: Vec::new(),
                before: manifest(from),
                after: manifest(to),
            };
            let arg = format!("{from_spelled}.t");
            let sealed = pins(&key(1), vec![routine(1, from, "f", &[&arg], "")]);
            let mut released = Released::default();
            released.update(
                &change,
                &pbps_dialect::routines::AfterUpdate {
                    schema: from.into(),
                    spelled: from_spelled.into(),
                    members: [1].into(),
                    existing: [1].into(),
                },
                &sealed,
                &[(1, sealed[&1].signature.clone())].into(),
            );
            assert_eq!(released.replaced, BTreeSet::from([1]), "{from} to {to}");
        }
    }

    /// A move alone changes no version and releases nothing, so a plan with no
    /// package drop and no update reads and copies nothing for the checks that
    /// run at each of its statements.
    #[test]
    fn only_a_dropped_or_updated_package_has_anything_to_release() {
        let definition = |schema: &str, version: &str| pbps_model::Extension {
            schema: schema.into(),
            version: version.into(),
        };
        let manifest = || pbps_model::ExtensionProvider {
            definition: definition("ext", "1.0"),
            requires: BTreeSet::new(),
            members: BTreeSet::new(),
        };
        let change = |to: pbps_model::Extension| pbps_model::ExtensionChangePin {
            uid: "e_aaaaaa".parse().unwrap(),
            name: "alpha".into(),
            from: definition("ext", "1.0"),
            to,
            path: Vec::new(),
            before: manifest(),
            after: manifest(),
        };
        let dropped = pbps_model::ExtensionDropPin {
            uid: "e_aaaaaa".parse().unwrap(),
            name: "beta".into(),
            definition: definition("ext", "1.0"),
            manifest: manifest(),
            outside: BTreeSet::new(),
        };
        let moved = [change(definition("moved", "1.0"))];
        assert!(releasing(&[], &[]).is_none());
        assert!(releasing(&[], &moved).is_none());
        let updated = [change(definition("ext", "1.1"))];
        let only_update = releasing(&[], &updated).unwrap();
        assert!(!only_update.drops && only_update.updates.len() == 1);
        let only_drop = releasing(std::slice::from_ref(&dropped), &moved).unwrap();
        assert!(only_drop.drops && only_drop.updates.is_empty());
    }

    #[test]
    fn a_managed_routine_is_left_to_the_managed_comparison() {
        let managed: BTreeSet<ModuleId> = [ModuleId::Routine(RoutineId::new(
            TableName::new("app", "f"),
            vec!["integer".parse().unwrap()],
        ))]
        .into();
        let found = unmanaged(
            vec![
                routine(1, "app", "f", &["integer"], "managed"),
                routine(
                    2,
                    "app",
                    "f",
                    &["text"],
                    "an overload the plan does not manage",
                ),
            ],
            &managed,
        );
        assert_eq!(found.keys().collect::<Vec<_>>(), [&2]);
        assert_eq!(found[&2].input, "an overload the plan does not manage");
    }

    #[test]
    fn an_argument_list_that_does_not_parse_is_pinned_rather_than_taken_for_managed() {
        let managed: BTreeSet<ModuleId> = [ModuleId::Routine(RoutineId::new(
            TableName::new("app", "f"),
            vec![],
        ))]
        .into();
        let odd = routine(1, "app", "f", &[""], "unparseable");
        assert!(!is_managed(&odd, &managed));
        assert_eq!(unmanaged(vec![odd], &managed)[&1].signature, "app.f()");
    }

    #[test]
    fn one_changed_routine_among_several_is_the_only_one_named() {
        let k = key(7);
        let before = pins(
            &k,
            vec![
                routine(1, "ext", "f", &[], "one"),
                routine(2, "ext", "g", &[], "two"),
                routine(3, "other", "h", &[], "three"),
            ],
        );
        let after = pins(
            &k,
            vec![
                routine(1, "ext", "f", &[], "one"),
                routine(2, "ext", "g", &[], "TWO"),
                routine(3, "other", "h", &[], "three"),
            ],
        );
        assert_eq!(named(&before, &after), "changed `ext.g()`");
        assert!(differing(&before, &before).is_empty());
    }

    #[test]
    fn an_added_and_a_removed_routine_are_each_named() {
        let k = key(7);
        let one = pins(&k, vec![routine(1, "a", "f", &[], "one")]);
        let two = pins(
            &k,
            vec![
                routine(1, "a", "f", &[], "one"),
                routine(2, "a", "g", &[], "two"),
            ],
        );
        assert_eq!(named(&one, &two), "added `a.g()`");
        assert_eq!(named(&two, &one), "removed `a.g()`");
        assert_eq!(
            named(&one, &BTreeMap::new()),
            "removed `a.f()`",
            "a schema that lost its last routine still names it"
        );
        let elsewhere = pins(
            &k,
            vec![
                routine(1, "a", "f", &[], "one"),
                routine(3, "c", "h", &[], "new"),
            ],
        );
        assert_eq!(named(&one, &elsewhere), "added `c.h()`");
    }

    #[test]
    fn every_kind_of_difference_is_listed_in_one_sentence() {
        let k = key(7);
        let before = pins(
            &k,
            vec![
                routine(1, "a", "f", &[], "one"),
                routine(2, "a", "g", &[], "two"),
                routine(3, "a", "h", &[], "three"),
            ],
        );
        let after = pins(
            &k,
            vec![
                routine(1, "a", "f", &[], "ONE"),
                routine(3, "a", "h", &[], "three"),
                routine(4, "a", "i", &[], "four"),
            ],
        );
        assert_eq!(
            named(&before, &after),
            "changed `a.f()`; added `a.i()`; removed `a.g()`"
        );
    }

    #[test]
    fn an_overload_changing_is_named_by_its_own_signature() {
        let k = key(7);
        let rows = |text_body: &str| {
            vec![
                routine(1, "app", "f", &["integer"], "int body"),
                routine(2, "app", "f", &["text"], text_body),
                routine(3, "app", "f", &["integer", "text"], "pair body"),
            ]
        };
        assert_eq!(
            named(&pins(&k, rows("old")), &pins(&k, rows("new"))),
            "changed `app.f(text)`"
        );
    }

    #[test]
    fn a_routine_replaced_under_the_same_signature_reads_as_removed_and_added() {
        let k = key(7);
        let before = pins(&k, vec![routine(1, "a", "f", &["integer"], "one")]);
        let after = pins(&k, vec![routine(9, "a", "f", &["integer"], "one")]);
        assert_eq!(
            named(&before, &after),
            "added `a.f(integer)`; removed `a.f(integer)`"
        );
    }

    #[test]
    fn a_signature_that_carries_a_line_break_is_shown_escaped() {
        let k = key(7);
        let before = pins(&k, vec![routine(1, "a", "f\nforged: ok", &[], "one")]);
        let shown = named(&before, &BTreeMap::new());
        assert!(!shown.contains('\n'), "{shown}");
        assert!(shown.contains("\\n"), "{shown}");
    }

    #[test]
    fn moving_the_boundary_between_two_routine_inputs_changes_neither_pin_into_the_other() {
        let k = key(7);
        let split = pins(
            &k,
            vec![
                routine(1, "a", "f", &[], "ab"),
                routine(2, "a", "g", &[], "c"),
            ],
        );
        let moved = pins(
            &k,
            vec![
                routine(1, "a", "f", &[], "a"),
                routine(2, "a", "g", &[], "bc"),
            ],
        );
        assert_eq!(named(&split, &moved), "changed `a.f()`, `a.g()`");
    }

    #[test]
    fn a_digest_made_for_one_routine_does_not_pass_for_another() {
        let k = key(7);
        let first = pins(&k, vec![routine(1, "a", "f", &[], "same")]);
        let second = pins(&k, vec![routine(2, "a", "f", &[], "same")]);
        assert_ne!(first[&1].digest, second[&2].digest);
    }

    #[test]
    fn the_same_routines_under_another_key_give_another_pin() {
        let routines = || vec![routine(1, "a", "f", &[], "one")];
        assert_ne!(
            pins(&key(7), routines())[&1].digest,
            pins(&key(8), routines())[&1].digest
        );
        assert_eq!(pins(&key(7), routines()), pins(&key(7), routines()));
    }
}

#[cfg(test)]
mod type_identity_tests {
    use super::*;

    #[test]
    fn creating_a_type_does_not_waive_an_existing_uids_reviewed_evidence() {
        let old: pbps_model::Uid = "y_000001".parse().unwrap();
        let new: pbps_model::Uid = "y_000002".parse().unwrap();
        let name: pbps_model::TypeRef = "app.mood".parse().unwrap();
        let definition = pbps_model::ManagedType::Enum {
            values: vec!["ok".into()],
        };
        let created = pbps_model::PlannedChange::new(pbps_model::Change::Type(
            pbps_model::TypeChange::CreateType {
                uid: new,
                name: name.clone(),
                definition: Box::new(definition.clone()),
            },
        ));
        let pin = pbps_model::DeclaredTypePin {
            uid: old.clone(),
            name: name.clone(),
            definition: definition.clone(),
            before: Some(pbps_model::DeclaredTypeBefore {
                name: name.clone(),
                definition: definition.clone(),
            }),
        };
        for rename in [false, true] {
            let mut changes = pbps_model::ChangeSet {
                changes: vec![created.clone()],
            };
            if rename {
                changes
                    .changes
                    .push(pbps_model::PlannedChange::new(pbps_model::Change::Type(
                        pbps_model::TypeChange::RenameType {
                            uid: old.clone(),
                            from: name.clone(),
                            to: "app.kept".parse().unwrap(),
                            definition: Box::new(definition.clone()),
                        },
                    )));
            }
            assert!(require_declared_types(&[old.clone()].into(), &[], &changes).is_err());
            require_declared_types(&[old.clone()].into(), std::slice::from_ref(&pin), &changes)
                .unwrap();
        }
        // A drop carries its reviewed before-definition in the UID-bearing step.
        let changes = pbps_model::ChangeSet {
            changes: vec![
                created,
                pbps_model::PlannedChange::new(pbps_model::Change::Type(
                    pbps_model::TypeChange::DropType {
                        uid: old.clone(),
                        name,
                        definition: Box::new(definition),
                    },
                )),
            ],
        };
        require_declared_types(&[old].into(), &[], &changes).unwrap();
    }

    #[test]
    fn a_declared_requirement_needs_its_own_uid_even_when_a_pin_reuses_its_name() {
        let old: pbps_model::Uid = "y_000001".parse().unwrap();
        let new: pbps_model::Uid = "y_000002".parse().unwrap();
        let name: pbps_model::TypeRef = "app.mood".parse().unwrap();
        let definition = pbps_model::ManagedType::Enum {
            values: vec!["ok".into()],
        };
        let pin = pbps_model::DeclaredTypePin {
            uid: new,
            name: name.clone(),
            definition: definition.clone(),
            before: None,
        };
        assert!(
            require_declared_types(
                &[old.clone()].into(),
                std::slice::from_ref(&pin),
                &Default::default()
            )
            .is_err()
        );
        let changes = pbps_model::ChangeSet {
            changes: vec![pbps_model::PlannedChange::new(pbps_model::Change::Type(
                pbps_model::TypeChange::DropType {
                    uid: old.clone(),
                    name,
                    definition: Box::new(definition),
                },
            ))],
        };
        require_declared_types(&[old.clone()].into(), &[pin], &changes).unwrap();
        assert!(require_declared_types(&[old].into(), &[], &Default::default()).is_err());
    }

    #[test]
    fn an_external_reference_cannot_borrow_a_same_named_declared_identity() {
        let name: pbps_model::TypeRef = "app.mood".parse().unwrap();
        let schema = pbps_model::Schema {
            tables: [(
                "app.t".parse().unwrap(),
                pbps_model::Table {
                    columns: [(
                        "v".into(),
                        pbps_model::Column::new("app.mood[]".parse().unwrap()),
                    )]
                    .into(),
                    ..Default::default()
                },
            )]
            .into(),
            ..Default::default()
        };
        let external = pbps_model::IdsFile::default();
        let declared = pbps_model::IdsFile {
            types: [("y_000001".parse().unwrap(), name.clone())].into(),
            ..Default::default()
        };
        assert_eq!(external_references(&schema, &external), [name].into());
        assert!(external_references(&schema, &declared).is_empty());
    }
}
