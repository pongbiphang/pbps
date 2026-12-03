//! Identity resolution: mapping the names in the declarations back to UIDs and
//! finding the changes a human has to adjudicate.
//!
//! # The core problem
//!
//! The identity file records the last known uid-to-name mapping. The declarations
//! record what is wanted now. Comparing the two produces three cases: a name is
//! on both sides (the same thing), only in the declarations (new), or only in the
//! identity file (it disappeared).
//!
//! The trouble is the last two happening **at the same time**: when one table
//! loses a column and gains another, there is no structural way to tell a rename
//! from a drop plus an add. That information exists only in the author's head, so
//! it has to be supplied ([`Intent`]) and the algorithm is not allowed to guess —
//! the price of guessing wrong is lost data.
//!
//! # Why a drop needs a reason too
//!
//! A pure deletion with no additions in the same table really is unambiguous as
//! an operation. But the tombstone has to answer an audit's "who dropped this,
//! when, and why", and no algorithm can produce the why. So a drop needs an
//! intent as well — the difference being that what it asks for is not "was this a
//! rename" but "why".
//!
//! # Why a move is recorded here too
//!
//! Whether a DEFAULT partition's rows may move into a new range partition, and
//! how many, is not about identity, but it is the same kind of fact: in no
//! file and no catalog, supplied once, kept in git. So `pbps move-rows` is an
//! intent, and resolution records it against the partition's uid (#1788,
//! DEC-1788.1).

use std::collections::{BTreeMap, BTreeSet};

use pbps_model::{
    Change, ChangeSet, ColumnName, ColumnRef, IdsFile, Intent, ModuleId, Schema, SearchChange,
    TableName, Tombstone, Uid, UidKind,
};

pub mod removals;
pub mod type_refs;

/// A situation that cannot be decided automatically and needs a human.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Blocker {
    AmbiguousTypes {
        disappeared: Vec<pbps_model::TypeRef>,
        appeared: Vec<pbps_model::TypeRef>,
    },
    DropTypeNeedsReason {
        name: pbps_model::TypeRef,
    },
    /// The baseline records a name under one identity and the identity files
    /// hold it under another (DEC-1818.1). Nothing was dropped and no intent
    /// answers it: only the recorded identities, or adopting these ones, do.
    IdentityReplaced {
        /// The kind of the recorded identity.
        kind: UidKind,
        /// The object as [`removals::Removal`] shows it: its kind and its
        /// qualified name, already escaped for a message.
        name: String,
        /// [`persisted`] for this resolution: when false, no remedy may offer
        /// `baseline` yet.
        persisted: bool,
    },
    /// A package vanished from the declarations with no reason for dropping it
    /// (DEC-2447.8).
    DropExtensionNeedsReason {
        name: pbps_model::ObjectLocalName,
    },
    /// A text search object vanished from the declarations with no reason for dropping
    /// it (DEC-2728.2).
    DropSearchNeedsReason {
        name: pbps_model::SearchRef,
    },
    /// An exclusion constraint vanished from a declared table with no recorded
    /// reason for giving its guarantee up (DEC-2448.4).
    DropExclusionNeedsReason {
        table: TableName,
        name: pbps_model::ObjectLocalName,
    },
    /// A later diagnosis depends on this contested table rename having won.
    /// Keep the diagnosis visible without presenting declaration order as intent.
    ProvisionalTableIdentity {
        from: TableName,
        to: TableName,
        blocker: Box<Blocker>,
    },
    /// One table both lost and gained columns.
    AmbiguousColumns {
        table: TableName,
        disappeared: Vec<ColumnName>,
        appeared: Vec<ColumnName>,
    },
    /// Tables both disappeared and appeared.
    AmbiguousTables {
        disappeared: Vec<TableName>,
        appeared: Vec<TableName>,
    },
    /// A column vanished from the declarations with no reason for dropping it.
    DropColumnNeedsReason {
        column: ColumnRef,
    },
    /// A table vanished from the declarations with no reason for dropping it.
    DropTableNeedsReason {
        table: TableName,
    },
    /// Roles both disappeared and appeared (ADR-0005).
    AmbiguousRoles {
        disappeared: Vec<pbps_model::RoleName>,
        appeared: Vec<pbps_model::RoleName>,
    },
    /// A role vanished from the declarations with no reason for dropping it.
    DropRoleNeedsReason {
        role: pbps_model::RoleName,
    },
    /// An intent was given that matches nothing in either the declarations or the
    /// identity file — almost always a typo.
    ///
    /// Ignoring it silently would leave the user facing an ambiguity error they
    /// cannot explain.
    UnusedIntent {
        intent: Intent,
    },
    /// Two or more rename intents claim one name: one source renamed to two
    /// targets, or two sources renamed onto one name.
    ///
    /// Not an ambiguity to be resolved by choosing, which is why this carries
    /// no candidates. The matching loops consume from `disappeared` and
    /// `appeared`, so the first intent to reach a contested name takes it and
    /// the rest fall through — the winner is declaration order, which is not a
    /// decision anyone made.
    ConflictingRenameIntents {
        side: RenameSide,
        /// The contested name, spelled as the user wrote it: `dbo.t.old` for a
        /// column, `dbo.t` for a table, the bare name for a role.
        name: String,
        /// Every intent claiming it, in declaration order. Always more than
        /// one, and always of one kind.
        intents: Vec<Intent>,
    },
    /// A rename's target is already occupied by a name that remains in the
    /// declarations. The source is left available so a companion drop intent
    /// can still account for it, instead of making the rename look absorbed.
    RenameTargetExists {
        target: String,
    },
    /// A schema, table, column, or module (view/routine/trigger) name pbps's
    /// own `.`-joined format cannot carry: it contains the separator that
    /// format reserves, and minting an identity for it — or, for a module,
    /// simply keeping it in the declarations, since a module's identity is
    /// its name — would write something the next load cannot read back
    /// (issue #108, DECISIONS 444, `pbps_model::check_segment`).
    ///
    /// Reached from both directions for a table or column: the loader
    /// already refuses this shape for a declared column at the point it is
    /// read (`pbps-load::convert`), but a *table* or *schema* part is never
    /// split apart from a single string there — `table:` is one YAML
    /// scalar, parsed whole — so it cannot carry an embedded `.` by
    /// construction. A live database has no such restriction: `[a.b]` is a
    /// legal bracket-quoted SQL Server identifier, and a dialect's
    /// introspection builds `TableName` from the catalog's separate schema
    /// and name columns directly, bypassing that parse. This is where every
    /// fresh identity — declared or pulled alike — is actually minted, so it
    /// is where an introspected name meets the same refusal a declared one
    /// already got earlier.
    ///
    /// A module carries no such loader-side defense at all — `resolve_modules`
    /// is the only check it gets, run every time rather than only on a fresh
    /// name, because a module has no persisted identity to compare against
    /// (see [`resolve_modules`]'s own doc comment).
    UnrepresentableName {
        /// `"schema"`, `"table"`, or `"column"` for the table/column case;
        /// `"view"`, `"routine"`, or `"trigger"` for the object's own name in
        /// the module case — which part, or which kind of module, contained
        /// the separator.
        what: &'static str,
        /// The offending part itself, not a joined name: joining it is
        /// exactly the operation that made it ambiguous in the first place.
        part: String,
        /// The table this part belongs to: the table a bad column is on, or
        /// the table a bad trigger is on. `None` for a table's own schema or
        /// name, a view's, or a routine's.
        table: Option<TableName>,
    },
    /// A move was allowed for a table that is not a range or list partition
    /// whose parent declares a DEFAULT partition, so no rows can ever move
    /// into it (#1788, #1632).
    MoveNotBesideDefault {
        table: TableName,
    },
    /// Pull cannot retire a recorded type until its drop lifecycle exists.
    MissingType {
        name: pbps_model::TypeRef,
        /// A catalog omission is not evidence that the type is gone.
        unrepresentable: Option<String>,
    },
}

/// The half of a rename that two intents fought over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenameSide {
    /// They all rename *from* the contested name. The object it names can only
    /// become one of the targets.
    Source,
    /// They all rename *to* it. Only one object can end up with the name.
    Target,
}

/// Information a tombstone needs that cannot be derived from the files.
#[derive(Debug, Clone)]
pub struct Context {
    pub operator: String,
    /// `YYYY-MM-DD`. Supplied by the caller so that this layer stays pure and
    /// testable.
    pub today: String,
}

/// The result of identity resolution: identity-level facts only, no attribute
/// changes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Resolution {
    /// The identity file with this round's changes applied.
    pub ids: IdsFile,
    pub created_tables: Vec<(Uid, TableName)>,
    pub dropped_tables: Vec<(Uid, TableName)>,
    /// `(uid, old name, new name)`
    pub renamed_tables: Vec<(Uid, TableName, TableName)>,
    pub added_columns: Vec<(Uid, ColumnRef)>,
    pub dropped_columns: Vec<(Uid, ColumnRef)>,
    pub renamed_columns: Vec<(Uid, ColumnRef, ColumnRef)>,
    pub created_types: Vec<(Uid, pbps_model::TypeRef)>,
    pub dropped_types: Vec<(Uid, pbps_model::TypeRef)>,
    pub renamed_types: Vec<(Uid, pbps_model::TypeRef, pbps_model::TypeRef)>,
    pub created_roles: Vec<(Uid, pbps_model::RoleName)>,
    pub dropped_roles: Vec<(Uid, pbps_model::RoleName)>,
    pub dropped_extensions: Vec<(Uid, pbps_model::ObjectLocalName)>,
    pub dropped_search: Vec<(Uid, pbps_model::SearchRef)>,
    /// `(uid, old name, new name)`
    pub renamed_search: Vec<(Uid, pbps_model::SearchRef, pbps_model::SearchRef)>,
    /// `(uid, old name, new name)`
    pub renamed_roles: Vec<(Uid, pbps_model::RoleName, pbps_model::RoleName)>,
}

/// Resolves identities with every intent read as a **current decision**: a
/// command or a prompt answer this run, not a declaration's `renamed_from:`
/// annotation. Such a decision that changed nothing is an `UnusedIntent`,
/// and one that names an occupied target is refused.
///
/// There is no third, unknown provenance any more (#403, DEC-403.1). The
/// `None` this passed used to read as "neither current nor an annotation",
/// so each gate in [`resolve_with_provenance`] took whichever answer was more
/// lenient for it, and a library caller got `Ok` for a rename that recorded
/// nothing. A caller whose intents came from annotations says how many with
/// [`resolve_with_annotations`].
pub fn resolve(
    declared: &Schema,
    ids: &IdsFile,
    intents: &[Intent],
    ctx: &Context,
) -> Result<Resolution, Vec<Blocker>> {
    resolve_with_provenance(declared, ids, intents, 0, None, ctx).map_err(|blocked| blocked.0)
}

/// Resolves a pulled schema without publishing an orphaned type identity.
/// File-based planning keeps its retained-identity lifecycle check in the
/// differ; pull must refuse before replacing any declarations (DEC-1635.2).
/// Catalog readers supply neutral omission facts, keeping this layer pure.
pub fn resolve_pulled(
    declared: &Schema,
    ids: &IdsFile,
    unrepresentable: &BTreeMap<pbps_model::TypeRef, String>,
    ctx: &Context,
) -> Result<Resolution, Vec<Blocker>> {
    let blockers: Vec<_> = ids
        .types
        .values()
        .filter(|name| !declared.types.contains_key(*name))
        .map(|name| Blocker::MissingType {
            name: name.clone(),
            unrepresentable: unrepresentable.get(name).cloned(),
        })
        .collect();
    if !blockers.is_empty() {
        return Err(blockers);
    }
    resolve(declared, ids, &[], ctx)
}

/// Resolve intents while preserving which leading entries came from declaration
/// annotations. `pbps` appends CLI and prompt decisions after the annotations;
/// only an annotation that is now absorbed by a matching drop may be ignored
/// when its reused source name is removed. Explicit decisions must still report
/// an occupied target. [`resolve`] is this with no annotations: every intent a
/// current decision (DEC-403.1).
pub fn resolve_with_annotations(
    declared: &Schema,
    ids: &IdsFile,
    intents: &[Intent],
    annotation_count: usize,
    ctx: &Context,
) -> Result<Resolution, Vec<Blocker>> {
    assert!(
        annotation_count <= intents.len(),
        "annotation count cannot exceed the intent count"
    );
    resolve_with_provenance(declared, ids, intents, annotation_count, None, ctx)
        .map_err(|blocked| blocked.0)
}

/// [`resolve_with_annotations`] that can read what the baseline holds: an
/// exclusion's retirement keeps the definition it retires (DEC-2448.4), and
/// only the baseline has it once the declarations no longer do.
pub fn resolve_with_annotations_against(
    declared: &Schema,
    ids: &IdsFile,
    intents: &[Intent],
    annotation_count: usize,
    baseline: crate::Side<'_>,
    ctx: &Context,
) -> Result<Resolution, Vec<Blocker>> {
    assert!(
        annotation_count <= intents.len(),
        "annotation count cannot exceed the intent count"
    );
    resolve_with_provenance(
        declared,
        ids,
        intents,
        annotation_count,
        Some(baseline),
        ctx,
    )
    .map_err(|blocked| blocked.0)
}

/// Whether `read`, the identity files as read from disk, already maps every
/// declared name to the uid `resolved` gives it: nothing was minted, and no
/// pending rename moved a uid to a name the files do not hold yet. `baseline`
/// rereads those files and scopes each object by its name there, so only then
/// may a remedy offer it (DEC-1818.1).
///
/// It asks about every declared object, never about a removal list: that one
/// reports a replaced table in place of its columns, and says nothing of an
/// object the target never recorded. Holding the uid under another name is not
/// enough: `baseline` would record the object under the files' name. A name
/// `resolved` gives no uid, as a blocked resolution may leave one, is not
/// persisted either.
pub fn persisted(read: &IdsFile, resolved: &IdsFile, declared: &Schema) -> bool {
    let (on_disk, now) = (read.index(), resolved.index());
    let same = |disk: Option<&Uid>, resolved: Option<&Uid>| resolved.is_some() && disk == resolved;
    declared.tables.iter().all(|(table, shape)| {
        same(on_disk.table_uid(table), now.table_uid(table))
            && shape.columns.keys().all(|column| {
                let column = table.column(column);
                same(on_disk.column_uid(&column), now.column_uid(&column))
            })
    }) && declared
        .roles
        .keys()
        .all(|n| same(on_disk.role_uid(n), now.role_uid(n)))
        && declared
            .types
            .keys()
            .all(|n| same(on_disk.type_uid(n), now.type_uid(n)))
        && declared
            .extensions
            .keys()
            .all(|n| same(on_disk.extension_uid(n), now.extension_uid(n)))
        && declared
            .search
            .keys()
            .all(|n| same(on_disk.search_uid(n), now.search_uid(n)))
}

/// Resolve against both the reviewed checkout and what the baseline holds.
/// A checkout may never have recorded a deployed UID; its absence is not a
/// drop decision. Keep that diagnosis in identity resolution (DEC-2414.1).
pub fn resolve_with_baseline(
    declared: &Schema,
    ids: &IdsFile,
    intents: &[Intent],
    annotation_count: usize,
    baseline: crate::Side<'_>,
    ctx: &Context,
) -> Result<Resolution, Vec<Blocker>> {
    // The resolver's own blockers and the baseline's are one answer: stopping at
    // the first set would name a table's remedy and leave the user to run the plan
    // again to learn the package's or the search object's. A blocked resolution
    // still says which packages and search objects it forgot (it forgets them
    // before it blocks), but its other identities are provisional, so only those
    // two kinds, which no resolver blocker covers, and the exclusion drops the
    // baseline holds (their retirements are recorded before it blocks), are read
    // from it.
    let (resolved, mut blockers, partial) = match resolve_with_provenance(
        declared,
        ids,
        intents,
        annotation_count,
        Some(baseline),
        ctx,
    ) {
        Ok(r) => (Some(r), Vec::new(), None),
        Err(blocked) => (None, blocked.0, Some(blocked.1)),
    };
    let local = resolved.as_ref().map(|r| &r.ids).or(partial.as_ref());
    let local = local.expect("a resolution or a blocked one");
    // Once for the whole resolution, not per blocker: one declared object the
    // files lack leaves management however the others stand.
    let persisted = persisted(ids, local, declared);
    let baseline_blockers = removals::inventory(baseline, local, declared, &[])
        .into_iter()
        .filter_map(|removal| {
            use removals::Removal;
            let replaced = removal
                .replaced(local, declared)
                .then(|| removal.to_string());
            let (uid, blocker) = match removal {
                // Retired by a record of its own, not a tombstone: a table's
                // uid with the name and the definition it had.
                Removal::Exclusion {
                    uid,
                    table,
                    name,
                    was,
                } => {
                    return (!local.exclusion_retired(&uid, &name, &was))
                        .then_some(Blocker::DropExclusionNeedsReason { table, name });
                }
                Removal::Table { uid, name } => {
                    (uid, Blocker::DropTableNeedsReason { table: name })
                }
                Removal::Column { uid, name } => {
                    (uid, Blocker::DropColumnNeedsReason { column: name })
                }
                Removal::Role { uid, name } => (uid, Blocker::DropRoleNeedsReason { role: name }),
                Removal::Type { uid, name } => (uid, Blocker::DropTypeNeedsReason { name }),
                Removal::Extension { uid, name } => {
                    (uid, Blocker::DropExtensionNeedsReason { name })
                }
                Removal::Search { uid, name } => (uid, Blocker::DropSearchNeedsReason { name }),
                // Computed columns keep their non-UID boundary (DEC-1174.1).
                Removal::ComputedColumn { .. } => return None,
            };
            let kept_by_resolver = resolved.is_none()
                && !matches!(
                    blocker,
                    Blocker::DropExtensionNeedsReason { .. }
                        | Blocker::DropSearchNeedsReason { .. }
                );
            // The same refusal under its own name: asking for a drop's reason
            // would name a command that cannot record one (DEC-1818.1).
            let blocker = match replaced {
                Some(name) => Blocker::IdentityReplaced {
                    kind: uid.kind(),
                    name,
                    persisted,
                },
                None => blocker,
            };
            (!kept_by_resolver && !local.tombstones.contains_key(&uid)).then_some(blocker)
        });
    blockers.extend(baseline_blockers);
    match resolved {
        Some(resolved) if blockers.is_empty() => Ok(resolved),
        _ => Err(blockers),
    }
}

/// `annotation_count` is how many leading `intents` came from declaration
/// annotations; every later one is a current decision. A plain count, not an
/// `Option`: an unknown provenance is the state #403 found each gate reading
/// its own way, so it is not one this function can be handed.
fn resolve_with_provenance(
    declared: &Schema,
    ids: &IdsFile,
    intents: &[Intent],
    annotation_count: usize,
    baseline: Option<crate::Side<'_>>,
    ctx: &Context,
) -> Result<Resolution, Box<(Vec<Blocker>, IdsFile)>> {
    let mut r = Resolution {
        ids: ids.clone(),
        ..Default::default()
    };
    let mut blockers = Vec::new();
    let mut used: BTreeSet<usize> = BTreeSet::new();
    // Immutable global names never enter rename inference (DEC-2447.1).
    // A package the declarations no longer hold is retired by a recorded
    // intent: its uid becomes a tombstone, which is what lets a plan drop it.
    // With no intent the uid is forgotten as it always was, and what a
    // baseline says was removed is the caller's blocker (`resolve_with_baseline`).
    let gone: Vec<(Uid, pbps_model::ObjectLocalName)> = r
        .ids
        .extensions
        .iter()
        .filter(|(_, name)| !declared.extensions.contains_key(*name))
        .map(|(uid, name)| (uid.clone(), name.clone()))
        .collect();
    for (uid, name) in gone {
        r.ids.extensions.remove(&uid);
        if let Some((i, reason)) = intents.iter().enumerate().find_map(|(i, intent)| {
            if let Intent::DropExtension {
                name: named,
                reason,
            } = intent
                && *named == name
            {
                Some((i, reason))
            } else {
                None
            }
        }) {
            r.ids.tombstones.insert(
                uid.clone(),
                Tombstone {
                    require: None,
                    was: name.raw().to_owned(),
                    dropped_at: ctx.today.clone(),
                    reason: reason.to_string(),
                    operator: ctx.operator.clone(),
                },
            );
            r.dropped_extensions.push((uid, name));
            used.insert(i);
        }
    }
    for name in declared.extensions.keys() {
        if r.ids.extension_uid(name).is_none() {
            let uid = fresh_uid(&r.ids, UidKind::Extension);
            r.ids.extensions.insert(uid, name.clone());
        }
    }

    // Text search objects follow the packages' rule: no rename inference, and a drop
    // needs a recorded intent (DEC-2728.2). A rename is decided first, by intent alone,
    // so a renamed object is no longer gone when the drops below look for what is.
    resolve_search_renames(
        declared,
        intents,
        annotation_count,
        &mut r,
        &mut blockers,
        &mut used,
    );
    let gone: Vec<(Uid, pbps_model::SearchRef)> = r
        .ids
        .search
        .iter()
        .filter(|(_, name)| !declared.search.contains_key(*name))
        .map(|(uid, name)| (uid.clone(), name.clone()))
        .collect();
    for (uid, name) in gone {
        r.ids.search.remove(&uid);
        if let Some((i, reason)) = intents.iter().enumerate().find_map(|(i, intent)| {
            if let Intent::DropSearch {
                name: named,
                reason,
            } = intent
                && *named == name
            {
                Some((i, reason))
            } else {
                None
            }
        }) {
            r.ids.tombstones.insert(
                uid.clone(),
                Tombstone {
                    require: None,
                    was: name.raw().to_string(),
                    dropped_at: ctx.today.clone(),
                    reason: reason.to_string(),
                    operator: ctx.operator.clone(),
                },
            );
            r.dropped_search.push((uid, name));
            used.insert(i);
        }
    }
    for name in declared.search.keys() {
        if r.ids.search_uid(name).is_none() {
            let uid = fresh_uid(&r.ids, UidKind::Search);
            r.ids.search.insert(uid, name.clone());
        }
    }

    resolve_types(
        declared,
        intents,
        annotation_count,
        ctx,
        &mut r,
        &mut blockers,
        &mut used,
    );

    resolve_tables(
        declared,
        intents,
        annotation_count,
        ctx,
        &mut r,
        &mut blockers,
        &mut used,
    );
    let mut provisional_tables: BTreeMap<TableName, BTreeSet<(TableName, TableName)>> =
        BTreeMap::new();
    for (_, from, to) in &r.renamed_tables {
        for b in &blockers {
            if let Blocker::ConflictingRenameIntents { intents, .. } = b
                && intents.contains(&Intent::RenameTable {
                    from: from.clone(),
                    to: to.clone(),
                })
            {
                // The losing destination being new is provisional too: its
                // column annotations could match if it received this identity.
                for intent in intents {
                    if let Intent::RenameTable { to: scope, .. } = intent {
                        provisional_tables
                            .entry(scope.clone())
                            .or_default()
                            .insert((from.clone(), to.clone()));
                    }
                }
            }
        }
    }
    let column_blockers_start = blockers.len();
    resolve_columns(
        declared,
        intents,
        annotation_count,
        ctx,
        &mut r,
        &mut blockers,
        &mut used,
    );
    let column_blockers = column_blockers_start..blockers.len();
    // Not "appeared" like tables and columns: a module carries no identity
    // to mint (ADR-0002, DECISIONS 200 — a view/routine/trigger is compared
    // by its own name every run, never assigned a `Uid`), so there is no
    // "already known" set to skip. Every declared module is checked every
    // time, which the sweep this round found the original fix had missed
    // (issue #108, DECISIONS 444): `ModuleId` has the identical `.`-joined
    // round-trip hazard `TableName`/`ColumnRef` do, and both `pull` and
    // `init --from` can hand it a module name a live database allows but
    // this format cannot carry.
    resolve_modules(declared, &mut blockers);

    resolve_roles(
        declared,
        intents,
        annotation_count,
        ctx,
        &mut r,
        &mut blockers,
        &mut used,
    );

    resolve_moves(declared, intents, ctx, &mut r, &mut blockers, &mut used);
    resolve_exclusion_drops(intents, baseline, ctx, &mut r, &mut used);

    // A column the identities no longer hold takes its recorded conversion
    // with it, as a dropped table takes its move (#2331): the record is
    // intent about a column that is gone, and an entry left without it would
    // fail the file's own validation.
    let columns = &r.ids.columns;
    r.ids.conversions.retain(|uid, _| columns.contains_key(uid));

    // An intent a conflict has already named is not unused, however many times
    // it was written and whatever the matching loop did with it. Asked by
    // equality rather than by index: the guard's own bookkeeping was the wrong
    // place for this, and three review rounds found three ways for an index to
    // go missing before the shape was moved here, where a contender cannot be
    // both reported as contested and reported as a likely typo (DECISIONS 246).
    let contested: BTreeSet<Intent> = blockers
        .iter()
        .filter_map(|b| {
            if let Blocker::ConflictingRenameIntents { intents, .. } = b {
                Some(intents.clone())
            } else {
                None
            }
        })
        .flatten()
        .collect();

    // Repeated statements share the matched statement's disposition. Absorption
    // itself must use the input: newly minted identities cannot validate a typo,
    // and reusing a retired name cannot invalidate an already applied annotation.
    let accounted: BTreeSet<&Intent> = used.iter().map(|&i| &intents[i]).collect();
    for (i, intent) in intents.iter().enumerate() {
        // A current command is a new identity decision, not a retained
        // annotation whose scope moved with its declaration -- and not one the
        // declarations may excuse either: its author has to hear that it
        // matched nothing.
        let current_decision = i >= annotation_count;
        // Column annotations use the declared table name. A table rename moves
        // their scope, but does not make newly added columns prior identities.
        let original_intent = match intent {
            _ if current_decision => None,
            Intent::RenameColumn { table, from, to } => {
                r.renamed_tables
                    .iter()
                    .find_map(|(_, old_table, new_table)| {
                        (table == new_table).then(|| Intent::RenameColumn {
                            table: old_table.clone(),
                            from: from.clone(),
                            to: to.clone(),
                        })
                    })
            }
            Intent::DropColumn { column, reason } => {
                r.renamed_tables
                    .iter()
                    .find_map(|(_, old_table, new_table)| {
                        (&column.table == new_table).then(|| Intent::DropColumn {
                            column: old_table.column(&column.name),
                            reason: reason.clone(),
                        })
                    })
            }
            Intent::RenameType { .. }
            | Intent::DropType { .. }
            | Intent::RenameTable { .. }
            | Intent::DropTable { .. }
            | Intent::RenameRole { .. }
            | Intent::DropRole { .. }
            | Intent::DropExtension { .. }
            | Intent::RenameSearch { .. }
            | Intent::DropSearch { .. }
            | Intent::DropExclusion { .. }
            | Intent::MoveRows { .. } => None,
        };
        // The identities are read in the namespace this annotation was written
        // against, the declarations in the namespace the user wrote: a table
        // rename moves the first and not the second, so the two halves of one
        // question take two spellings of one intent.
        let source = if current_decision
            && matches!(
                intent,
                Intent::RenameTable { .. }
                    | Intent::RenameColumn { .. }
                    | Intent::RenameType { .. }
                    | Intent::RenameRole { .. }
                    | Intent::RenameSearch { .. }
            ) {
            RenameSource::Vacated
        } else {
            RenameSource::of(intent, declared)
        };
        // A rename decided this run that this run did not perform changed
        // nothing, whatever the identity file already holds. Absorption is
        // an annotation's excuse, for a rename recorded on an earlier run;
        // reading a source absent from the ids file as "already vacated"
        // let a current `pbps rename` from a newly declared name onto an
        // identified one report success and record nothing (#973). A current
        // drop needs a recorded retirement, and a redeclared name prevents
        // that historical fact from excusing the current command.
        let absorbed = match intent {
            Intent::RenameTable { .. }
            | Intent::RenameColumn { .. }
            | Intent::RenameType { .. }
            | Intent::RenameRole { .. }
            | Intent::RenameSearch { .. }
                if current_decision =>
            {
                false
            }
            Intent::RenameTable { .. }
            | Intent::RenameColumn { .. }
            | Intent::RenameType { .. }
            | Intent::RenameRole { .. }
            | Intent::RenameSearch { .. }
            | Intent::DropTable { .. }
            | Intent::DropColumn { .. }
            | Intent::DropType { .. }
            | Intent::DropRole { .. }
            | Intent::DropExtension { .. }
            | Intent::DropSearch { .. }
            | Intent::DropExclusion { .. }
            | Intent::MoveRows { .. } => {
                intent_is_absorbed(original_intent.as_ref().unwrap_or(intent), ids, source)
            }
        };
        if !accounted.contains(intent) && !contested.contains(intent) && !absorbed {
            blockers.push(Blocker::UnusedIntent {
                intent: intent.clone(),
            });
        }
    }

    if blockers.is_empty() {
        sort_resolution(&mut r);
        Ok(r)
    } else {
        // Annotate only after bookkeeping has seen the original blockers:
        // contenders must still be excluded from the unused-intent sweep.
        // Roles and invalid names do not depend on a table identity.
        for (index, blocker) in blockers.iter_mut().enumerate() {
            let table = match blocker {
                Blocker::AmbiguousColumns { table, .. } => Some(table.clone()),
                Blocker::DropColumnNeedsReason { column } => Some(column.table.clone()),
                Blocker::ConflictingRenameIntents { intents, .. } => {
                    intents.first().and_then(|i| {
                        if let Intent::RenameColumn { table, .. } = i {
                            Some(table.clone())
                        } else {
                            None
                        }
                    })
                }
                Blocker::UnusedIntent { intent } => match intent {
                    Intent::RenameColumn { table, .. } => Some(table.clone()),
                    Intent::DropColumn { column, .. } => Some(column.table.clone()),
                    Intent::RenameTable { .. }
                    | Intent::DropTable { .. }
                    | Intent::RenameType { .. }
                    | Intent::RenameRole { .. }
                    | Intent::RenameSearch { .. }
                    | Intent::DropType { .. }
                    | Intent::DropRole { .. }
                    | Intent::DropExtension { .. }
                    | Intent::DropSearch { .. }
                    | Intent::DropExclusion { .. }
                    | Intent::MoveRows { .. } => None,
                },
                Blocker::RenameTargetExists { target } if column_blockers.contains(&index) => {
                    provisional_tables
                        .keys()
                        .find(|table| target.starts_with(&format!("{table}.", table = table.raw())))
                        .cloned()
                }
                Blocker::ProvisionalTableIdentity { .. }
                | Blocker::AmbiguousTables { .. }
                | Blocker::DropTableNeedsReason { .. }
                | Blocker::AmbiguousRoles { .. }
                | Blocker::AmbiguousTypes { .. }
                | Blocker::DropTypeNeedsReason { .. }
                | Blocker::DropRoleNeedsReason { .. }
                | Blocker::DropExtensionNeedsReason { .. }
                | Blocker::DropSearchNeedsReason { .. }
                | Blocker::DropExclusionNeedsReason { .. }
                // Appended by `resolve_with_baseline`, never by this resolver.
                | Blocker::IdentityReplaced { .. }
                | Blocker::RenameTargetExists { .. }
                | Blocker::UnrepresentableName { .. }
                | Blocker::MissingType { .. }
                | Blocker::MoveNotBesideDefault { .. } => None,
            };
            if let Some(table) = table
                && let Some(assumptions) = provisional_tables.get(&table)
            {
                for (from, to) in assumptions.iter().rev() {
                    *blocker = Blocker::ProvisionalTableIdentity {
                        from: from.clone(),
                        to: to.clone(),
                        blocker: Box::new(blocker.clone()),
                    };
                }
            }
        }
        Err(Box::new((blockers, r.ids)))
    }
}

/// One rename intent that could match in the scope being resolved: what it
/// says, and the two names it claims.
struct Claim<'a, T> {
    intent: &'a Intent,
    source: T,
    target: T,
}

/// The rename claims that contend for one name, on either side.
///
/// One implementation for tables, columns and roles. The three matching loops
/// are the same code over three types, and a rule with three homes is three
/// chances to be fixed once (`docs/PITFALLS.md`, "One rule, spelled in three
/// places"). DECISIONS 246.
///
/// **Only claims that could match here.** The caller passes intents whose
/// source is in `disappeared` and whose target is in `appeared`, and that
/// filter is the whole difference between a conflict and a leftover. A
/// `renamed_from` annotation lives on until `pbps fmt` strips it, so an
/// annotation recording a rename that already happened is *expected* to be
/// sitting in the file — and if its vacated source name has since been reused
/// by a new object that this revision renames, grouping the two by their
/// shared source would refuse a plan that is not ambiguous at all. The stale
/// one cannot match: its target is on both sides of the declarations, so it is
/// not in `appeared`.
///
/// **Identical claims are one claim.** The same rename reaches `resolve` twice
/// whenever an annotation is also answered at the interactive prompt, and
/// refusing that would refuse a valid plan for saying one true thing twice, so
/// the repeats are collapsed before the claimants are counted.
///
/// Nothing here marks an intent used. A contender does not need it: the sweep
/// at the end of [`resolve`] skips every intent a conflict names, by equality,
/// so being reported as contested and being reported as a likely typo are
/// mutually exclusive by construction rather than by bookkeeping.
///
/// The caller raises what this returns and then carries on. It must not skip
/// its matching loop over a conflict, though the loop can no longer produce a
/// correct answer: `resolve` discards its whole `Resolution` when it returns
/// `Err`, so the order-dependent decision goes nowhere — while skipping the
/// loop leaves every *other* intent of that kind unmatched, and the sweep then
/// reports each of those as a likely typo too.
fn contested_rename_claims<T: Ord + Clone>(
    claims: &[Claim<'_, T>],
    raw: impl Fn(&T) -> String,
) -> Contested {
    let mut out = Vec::new();
    let mut conflicting = Conflicting::default();
    let pass = |side: RenameSide,
                pick: for<'a> fn(&'a Claim<'_, T>) -> &'a T,
                out: &mut Vec<Blocker>,
                conflicting: &mut Conflicting| {
        let mut grouped: BTreeMap<&T, Vec<&Claim<'_, T>>> = BTreeMap::new();
        for c in claims {
            grouped.entry(pick(c)).or_default().push(c);
        }
        for (name, group) in grouped {
            // One statement written twice is still one statement, so the
            // repeats are collapsed before the claimants are counted.
            let mut distinct: Vec<&Intent> = Vec::new();
            for c in &group {
                if !distinct.contains(&c.intent) {
                    distinct.push(c.intent);
                }
            }
            if distinct.len() < 2 {
                continue;
            }
            conflicting
                .sources
                .extend(group.iter().map(|c| raw(&c.source)));
            conflicting
                .targets
                .extend(group.iter().map(|c| raw(&c.target)));
            out.push(Blocker::ConflictingRenameIntents {
                side,
                name: raw(name),
                intents: distinct.into_iter().cloned().collect(),
            });
        }
    };
    pass(
        RenameSide::Source,
        |c| &c.source,
        &mut out,
        &mut conflicting,
    );
    pass(
        RenameSide::Target,
        |c| &c.target,
        &mut out,
        &mut conflicting,
    );
    (out, conflicting)
}

type Contested = (Vec<Blocker>, Conflicting);

/// Both ends of every contested claim, by raw name text. The conflict blocker
/// already accounts for them, so neither may reappear as an ambiguity
/// candidate: whichever claim the matching loop happened to take, the other's
/// source or target would otherwise be offered to an unrelated object, and
/// the offer would change with the order the intents were written in (#247
/// for sources, #580 for targets).
#[derive(Default)]
struct Conflicting {
    sources: BTreeSet<String>,
    targets: BTreeSet<String>,
}

/// Whether this intent has already taken effect — its fact is in the ids file.
///
/// Intents have to be idempotent. A `renamed_from` annotation stays in the
/// declaration file after the identity file has been updated (only `pbps fmt`
/// clears it), and reporting it as an unmatched intent would hand the user a
/// baffling failure right after a successful rename.
///
/// The test is whether the world is already in the shape the intent asks for: for
/// a rename, the target name exists and the source name is no longer one this
/// rename has to vacate ([`RenameSource`]); for a drop, a tombstone records
/// its retirement and the name has not been redeclared (DEC-2414.1).
///
/// Public because `pbps fmt` shares this exact judgement: an annotation whose
/// intent is absorbed is redundant and gets stripped, while a pending one must
/// survive the rewrite (SPEC §6.2). Two definitions of "absorbed" would drift.
/// Each text search rename a plan carries moves the object its uid names in the recorded
/// identities: that uid stands at the rename's old name, or at its new one where a staged apply
/// resumes past the rename. A saved plan's admission sees only the mapping after the plan, so a
/// hand-edited `from` naming another object would pass it, and the apply would rename that one
/// and record the uid at the new name (DEC-2728.5). The recorded mapping is pinned by the
/// baseline's checksum, so it is the evidence to bind the source to.
pub fn search_renames_bound(changes: &ChangeSet, recorded: &IdsFile) -> Result<(), String> {
    for step in &changes.changes {
        if let Change::Search(SearchChange::RenameSearch { uid, from, to, .. }) = &step.change
            && !recorded
                .search
                .get(uid)
                .is_some_and(|held| held == from || held == to)
        {
            return Err(format!(
                "the rename of text search {} to {} names an object the recorded identities do \
                 not hold under its identity; recompute and review the plan",
                from.shown(),
                to.shown()
            ));
        }
    }
    Ok(())
}

pub fn intent_is_absorbed(intent: &Intent, ids: &IdsFile, source: RenameSource) -> bool {
    let has_column = |c: &ColumnRef| ids.column_uid(c).is_some();
    let has_table = |t: &TableName| ids.table_uid(t).is_some();
    let has_role = |r: &pbps_model::RoleName| ids.role_uid(r).is_some();
    // A live source name stops being evidence of a pending rename once the
    // declarations ask for that name again: what holds it then is the new
    // object, not the one this rename is still waiting to move.
    let vacated = |live: bool| !live || source == RenameSource::Redeclared;
    let retired = |kind: UidKind, name: &str| {
        source == RenameSource::Vacated
            && ids
                .tombstones
                .iter()
                .any(|(uid, tombstone)| uid.kind() == kind && tombstone.was == name)
    };

    match intent {
        Intent::RenameTable { from, to } => has_table(to) && vacated(has_table(from)),
        Intent::RenameColumn { table, from, to } => {
            has_column(&table.column(to)) && vacated(has_column(&table.column(from)))
        }
        // An absent mapping alone proves no prior drop. Historical retirement
        // also cannot excuse a command against a newly declared object.
        Intent::DropTable { table, .. } => {
            !has_table(table) && retired(UidKind::Table, &table.raw().to_string())
        }
        Intent::DropColumn { column, .. } => {
            !has_column(column) && retired(UidKind::Column, &column.raw().to_string())
        }
        Intent::RenameType { from, to } => {
            ids.type_uid(to).is_some() && vacated(ids.type_uid(from).is_some())
        }
        Intent::DropType { name, .. } => {
            ids.type_uid(name).is_none() && retired(UidKind::Type, &name.raw().to_string())
        }
        Intent::RenameRole { from, to } => has_role(to) && vacated(has_role(from)),
        Intent::DropRole { role, .. } => !has_role(role) && retired(UidKind::Role, role.raw()),
        Intent::DropExtension { name, .. } => {
            ids.extension_uid(name).is_none() && retired(UidKind::Extension, name.raw())
        }
        // A pair across kinds or schemas is no rename (DEC-2728.5), so it was never applied
        // and cannot be absorbed: it stays for the unused-intent sweep.
        Intent::RenameSearch { from, to } => {
            from.kind == to.kind
                && from.name.schema() == to.name.schema()
                && ids.search_uid(to).is_some()
                && vacated(ids.search_uid(from).is_some())
        }
        Intent::DropSearch { name, .. } => {
            ids.search_uid(name).is_none() && retired(UidKind::Search, &name.raw().to_string())
        }
        // Recorded already: the retirement stays after the constraint is gone,
        // so a command repeated once the drop has been applied converges.
        Intent::DropExclusion { table, name, .. } => ids
            .table_uid(table)
            .and_then(|uid| ids.exclusions.get(uid))
            .is_some_and(|named| named.contains_key(name)),
        // Recorded already, with this bound.
        Intent::MoveRows {
            table, max_rows, ..
        } => ids
            .table_uid(table)
            .and_then(|uid| ids.moves.get(uid))
            .is_some_and(|m| m.max_rows == *max_rows),
    }
}

/// What the declarations say about the name a rename intent claims to have left
/// behind.
///
/// The identity file records no history, so "the rename happened and a new
/// object has since taken the vacated name" and "this rename never happened"
/// reach [`intent_is_absorbed`] as the same two live names. The declarations
/// settle it: a pending rename is precisely a name the declarations have given
/// up, so a source name they ask for again cannot be one a rename is still
/// waiting to leave.
///
/// Without this, reusing a vacated name converged on nothing: the run that
/// reused it succeeded, and every run after it refused the unchanged
/// declarations as an unused intent while `fmt` kept the annotation that caused
/// it, leaving the user to delete the line by hand.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenameSource {
    /// The declarations do not ask for the source name -- or the caller cannot
    /// see the declarations, or is judging an explicit rename, which must be
    /// reported when it matched nothing whatever they say. The identity file
    /// answers alone, which keeps an annotation rather than stripping one that
    /// cannot be proved redundant.
    Vacated,
    /// The declarations ask for the source name again.
    Redeclared,
}

impl RenameSource {
    /// Reads the state of `intent`'s source name out of `declared`.
    ///
    /// `intent` must be spelled as the user wrote it, because `declared` is: a
    /// table rename moves a column annotation's scope in the identity file and
    /// not in the file that declares it, so the two halves of absorption are
    /// asked about two spellings of one intent.
    pub fn of(intent: &Intent, declared: &Schema) -> Self {
        let redeclared = match intent {
            Intent::RenameTable { from, .. } => declared.tables.contains_key(from),
            Intent::RenameColumn { table, from, .. } => declared
                .tables
                .get(table)
                .is_some_and(|t| t.columns.contains_key(from)),
            Intent::RenameType { from, .. } => declared.types.contains_key(from),
            Intent::RenameRole { from, .. } => declared.roles.contains_key(from),
            Intent::DropTable { table, .. } => declared.tables.contains_key(table),
            Intent::DropColumn { column, .. } => declared
                .tables
                .get(&column.table)
                .is_some_and(|table| table.columns.contains_key(&column.name)),
            Intent::DropType { name, .. } => declared.types.contains_key(name),
            Intent::DropRole { role, .. } => declared.roles.contains_key(role),
            Intent::DropExtension { name, .. } => declared.extensions.contains_key(name),
            Intent::RenameSearch { from, .. } => declared.search.contains_key(from),
            Intent::DropSearch { name, .. } => declared.search.contains_key(name),
            Intent::DropExclusion { table, name, .. } => declared
                .tables
                .get(table)
                .is_some_and(|t| t.exclude.contains_key(name)),
            Intent::MoveRows { .. } => false,
        };
        if redeclared {
            Self::Redeclared
        } else {
            Self::Vacated
        }
    }
}

/// Shared types follow table identity rules: only explicit intent preserves
/// identity across a name change, and removing one needs a recorded reason.
fn resolve_types(
    declared: &Schema,
    intents: &[Intent],
    annotation_count: usize,
    ctx: &Context,
    r: &mut Resolution,
    blockers: &mut Vec<Blocker>,
    used: &mut BTreeSet<usize>,
) {
    let declared_names: BTreeSet<&pbps_model::TypeRef> = declared.types.keys().collect();
    let known: BTreeMap<pbps_model::TypeRef, Uid> = r
        .ids
        .types
        .iter()
        .map(|(u, n)| (n.clone(), u.clone()))
        .collect();

    let mut appeared: BTreeSet<pbps_model::TypeRef> = declared_names
        .iter()
        .filter(|n| !known.contains_key(**n))
        .map(|n| (*n).clone())
        .collect();
    let mut disappeared: BTreeSet<pbps_model::TypeRef> = known
        .keys()
        .filter(|n| !declared_names.contains(n))
        .cloned()
        .collect();

    let claims: Vec<Claim<'_, &pbps_model::TypeRef>> = intents
        .iter()
        .filter_map(|intent| {
            let Intent::RenameType { from, to } = intent else {
                return None;
            };
            (disappeared.contains(from) && appeared.contains(to)).then_some(Claim {
                intent,
                source: from,
                target: to,
            })
        })
        .collect();
    let (rename_blockers, conflicting) = contested_rename_claims(&claims, |n| n.raw().to_string());
    blockers.extend(rename_blockers);

    // A target that is already known and still declared is not in `appeared`,
    // so this rename cannot match. Report that specific collision before the
    // matching loop and leave `from` in `disappeared`; a companion drop intent
    // must still be able to account for the source. Only a leading annotation
    // may defer to another matchable claim for that source; an appended current
    // decision must be judged on its own, or the annotation's match can make a
    // different command report success. A leading annotation paired with a
    // drop is stale provenance. Account for these recognized annotations here,
    // since the final absorption check describes the input identities. Deduplicate
    // by target so two statements against one occupied name describe one
    // collision rather than repeating the same diagnosis.
    let mut occupied_targets = BTreeSet::new();
    for (i, intent) in intents.iter().enumerate() {
        let Intent::RenameType { from, to } = intent else {
            continue;
        };
        let current_decision = i >= annotation_count;
        let stale_annotation = i < annotation_count
            && intents.iter().any(
                |candidate| matches!(candidate, Intent::DropType { name, .. } if name == from),
            );
        if disappeared.contains(from) && declared_names.contains(&to) && known.contains_key(to) {
            if (current_decision || !claims.iter().any(|claim| claim.source == from))
                && !stale_annotation
                && occupied_targets.insert(to.clone())
            {
                blockers.push(Blocker::RenameTargetExists {
                    target: to.raw().to_string(),
                });
            }
            used.insert(i);
        }
    }

    // Raised, and then everything below runs as it always did. Returning here
    // was the obvious move and the wrong one: the loop's decision is discarded
    // anyway — `resolve` throws `r` away when it returns `Err` — while
    // returning early strands every *other* intent of this kind unmatched, and
    // the sweep at the end then calls a perfectly good annotation a likely
    // typo. The contenders are already marked used, which is what the sweep
    // has to be told; the bystanders match their way to the same place.
    for (i, intent) in intents.iter().enumerate() {
        if let Intent::RenameType { from, to } = intent
            && disappeared.contains(from)
            && appeared.contains(to)
        {
            disappeared.remove(from);
            appeared.remove(to);
            let uid = known[from].clone();
            r.ids.types.insert(uid.clone(), to.clone());
            r.renamed_types.push((uid, from.clone(), to.clone()));
            used.insert(i);
        }
    }

    for (i, intent) in intents.iter().enumerate() {
        if let Intent::DropType { name, reason } = intent
            && disappeared.remove(name)
        {
            let uid = known[name].clone();
            r.ids.types.remove(&uid);
            r.ids.tombstones.insert(
                uid.clone(),
                Tombstone {
                    require: None,
                    was: name.raw().to_string(),
                    dropped_at: ctx.today.clone(),
                    reason: reason.to_string(),
                    operator: ctx.operator.clone(),
                },
            );
            r.dropped_types.push((uid, name.clone()));
            used.insert(i);
        }
    }

    // The conflict already accounts for these sources. Offering the losing
    // source again would make ambiguity candidates depend on intent order.
    disappeared.retain(|role| !conflicting.sources.contains(&role.raw().to_string()));
    let candidates: Vec<_> = appeared
        .iter()
        .filter(|role| !conflicting.targets.contains(&role.raw().to_string()))
        .cloned()
        .collect();
    if !candidates.is_empty() && !disappeared.is_empty() {
        blockers.push(Blocker::AmbiguousTypes {
            disappeared: disappeared.into_iter().collect(),
            appeared: candidates,
        });
        return;
    }

    for name in disappeared {
        blockers.push(Blocker::DropTypeNeedsReason { name });
    }

    for name in appeared {
        let uid = fresh_uid(&r.ids, UidKind::Type);
        r.ids.types.insert(uid.clone(), name.clone());
        r.created_types.push((uid, name));
    }
}

/// Text search objects follow the declared type's rule: only a recorded intent carries an
/// identity across a name change (DEC-2728.2, DEC-2728.5). Built from the same claim helpers
/// as [`resolve_types`] and [`resolve_roles`]; the generic form of the three is #3005, so this
/// stays its own function. It only renames. A vanished name with no rename is left for the
/// drop pass that follows, and a new name for its fresh uid.
///
/// A rename's two names are of one kind. The file that carries `renamed_from:` names its own
/// kind and `pbps intent --rename-search` refuses a mixed pair, but an intent that arrives
/// otherwise is no claim here, so it matches nothing and the sweep reports it by name.
fn resolve_search_renames(
    declared: &Schema,
    intents: &[Intent],
    annotation_count: usize,
    r: &mut Resolution,
    blockers: &mut Vec<Blocker>,
    used: &mut BTreeSet<usize>,
) {
    let known: BTreeMap<pbps_model::SearchRef, Uid> = r
        .ids
        .search
        .iter()
        .map(|(u, n)| (n.clone(), u.clone()))
        .collect();
    let mut disappeared: BTreeSet<&pbps_model::SearchRef> = known
        .keys()
        .filter(|name| !declared.search.contains_key(*name))
        .collect();
    let mut appeared: BTreeSet<&pbps_model::SearchRef> = declared
        .search
        .keys()
        .filter(|name| !known.contains_key(*name))
        .collect();

    // The engine's `RENAME TO` keeps the kind and the schema (DEC-2728.5), so a pair across
    // either is no rename: it claims nothing here and is left for the unused-intent sweep,
    // and no identity records a move that no plan can run.
    let in_place = |from: &pbps_model::SearchRef, to: &pbps_model::SearchRef| {
        from.kind == to.kind && from.name.schema() == to.name.schema()
    };
    let claims: Vec<Claim<'_, &pbps_model::SearchRef>> = intents
        .iter()
        .filter_map(|intent| {
            let Intent::RenameSearch { from, to } = intent else {
                return None;
            };
            (in_place(from, to) && disappeared.contains(from) && appeared.contains(to)).then_some(
                Claim {
                    intent,
                    source: from,
                    target: to,
                },
            )
        })
        .collect();
    let (rename_blockers, _) = contested_rename_claims(&claims, |n| n.raw().to_string());
    blockers.extend(rename_blockers);

    // A target that is known and still declared is not in `appeared`, so the rename cannot
    // match: that is a swap or a chain, or a name another object holds. Say so by name and
    // leave the source for the drop pass, as `resolve_types` does. A leading annotation
    // defers to another matchable claim for the source; a current decision does not.
    let mut occupied_targets = BTreeSet::new();
    for (i, intent) in intents.iter().enumerate() {
        let Intent::RenameSearch { from, to } = intent else {
            continue;
        };
        if !in_place(from, to) {
            continue;
        }
        let current_decision = i >= annotation_count;
        let stale_annotation = i < annotation_count
            && intents.iter().any(
                |candidate| matches!(candidate, Intent::DropSearch { name, .. } if name == from),
            );
        if disappeared.contains(from) && declared.search.contains_key(to) && known.contains_key(to)
        {
            if (current_decision || !claims.iter().any(|claim| claim.source == from))
                && !stale_annotation
                && occupied_targets.insert(to.clone())
            {
                blockers.push(Blocker::RenameTargetExists {
                    target: to.raw().to_string(),
                });
            }
            used.insert(i);
        }
    }

    for (i, intent) in intents.iter().enumerate() {
        if let Intent::RenameSearch { from, to } = intent
            && in_place(from, to)
            && disappeared.contains(from)
            && appeared.contains(to)
        {
            disappeared.remove(from);
            appeared.remove(to);
            let uid = known[from].clone();
            r.ids.search.insert(uid.clone(), to.clone());
            r.renamed_search.push((uid, from.clone(), to.clone()));
            used.insert(i);
        }
    }
}

fn resolve_roles(
    declared: &Schema,
    intents: &[Intent],
    annotation_count: usize,
    ctx: &Context,
    r: &mut Resolution,
    blockers: &mut Vec<Blocker>,
    used: &mut BTreeSet<usize>,
) {
    let declared_names: BTreeSet<&pbps_model::RoleName> = declared.roles.keys().collect();
    let known: BTreeMap<pbps_model::RoleName, Uid> = r
        .ids
        .roles
        .iter()
        .map(|(u, n)| (n.clone(), u.clone()))
        .collect();

    let mut appeared: BTreeSet<pbps_model::RoleName> = declared_names
        .iter()
        .filter(|n| !known.contains_key(**n))
        .map(|n| (*n).clone())
        .collect();
    let mut disappeared: BTreeSet<pbps_model::RoleName> = known
        .keys()
        .filter(|n| !declared_names.contains(n))
        .cloned()
        .collect();

    let claims: Vec<Claim<'_, &pbps_model::RoleName>> = intents
        .iter()
        .filter_map(|intent| {
            let Intent::RenameRole { from, to } = intent else {
                return None;
            };
            (disappeared.contains(from) && appeared.contains(to)).then_some(Claim {
                intent,
                source: from,
                target: to,
            })
        })
        .collect();
    let (rename_blockers, conflicting) = contested_rename_claims(&claims, |n| n.raw().to_owned());
    blockers.extend(rename_blockers);

    // A target that is already known and still declared is not in `appeared`,
    // so this rename cannot match. Report that specific collision before the
    // matching loop and leave `from` in `disappeared`; a companion drop intent
    // must still be able to account for the source. Only a leading annotation
    // may defer to another matchable claim for that source; an appended current
    // decision must be judged on its own, or the annotation's match can make a
    // different command report success. A leading annotation paired with a
    // drop is stale provenance. Account for these recognized annotations here,
    // since the final absorption check describes the input identities. Deduplicate
    // by target so two statements against one occupied name describe one
    // collision rather than repeating the same diagnosis.
    let mut occupied_targets = BTreeSet::new();
    for (i, intent) in intents.iter().enumerate() {
        let Intent::RenameRole { from, to } = intent else {
            continue;
        };
        let current_decision = i >= annotation_count;
        let stale_annotation = i < annotation_count
            && intents.iter().any(
                |candidate| matches!(candidate, Intent::DropRole { role, .. } if role == from),
            );
        if disappeared.contains(from) && declared_names.contains(&to) && known.contains_key(to) {
            if (current_decision || !claims.iter().any(|claim| claim.source == from))
                && !stale_annotation
                && occupied_targets.insert(to.clone())
            {
                blockers.push(Blocker::RenameTargetExists {
                    target: to.raw().to_owned(),
                });
            }
            used.insert(i);
        }
    }

    // Raised, and then everything below runs as it always did. Returning here
    // was the obvious move and the wrong one: the loop's decision is discarded
    // anyway — `resolve` throws `r` away when it returns `Err` — while
    // returning early strands every *other* intent of this kind unmatched, and
    // the sweep at the end then calls a perfectly good annotation a likely
    // typo. The contenders are already marked used, which is what the sweep
    // has to be told; the bystanders match their way to the same place.
    for (i, intent) in intents.iter().enumerate() {
        if let Intent::RenameRole { from, to } = intent
            && disappeared.contains(from)
            && appeared.contains(to)
        {
            disappeared.remove(from);
            appeared.remove(to);
            let uid = known[from].clone();
            r.ids.roles.insert(uid.clone(), to.clone());
            r.renamed_roles.push((uid, from.clone(), to.clone()));
            used.insert(i);
        }
    }

    for (i, intent) in intents.iter().enumerate() {
        if let Intent::DropRole { role, reason } = intent
            && disappeared.remove(role)
        {
            let uid = known[role].clone();
            r.ids.roles.remove(&uid);
            r.ids.tombstones.insert(
                uid.clone(),
                Tombstone {
                    require: None,
                    was: role.raw().to_owned(),
                    dropped_at: ctx.today.clone(),
                    reason: reason.to_string(),
                    operator: ctx.operator.clone(),
                },
            );
            r.dropped_roles.push((uid, role.clone()));
            used.insert(i);
        }
    }

    // The conflict already accounts for these sources. Offering the losing
    // source again would make ambiguity candidates depend on intent order.
    disappeared.retain(|role| !conflicting.sources.contains(role.raw()));
    let candidates: Vec<_> = appeared
        .iter()
        .filter(|role| !conflicting.targets.contains(role.raw()))
        .cloned()
        .collect();
    if !candidates.is_empty() && !disappeared.is_empty() {
        blockers.push(Blocker::AmbiguousRoles {
            disappeared: disappeared.into_iter().collect(),
            appeared: candidates,
        });
        return;
    }

    for role in disappeared {
        blockers.push(Blocker::DropRoleNeedsReason { role });
    }

    for name in appeared {
        let uid = fresh_uid(&r.ids, UidKind::Role);
        r.ids.roles.insert(uid.clone(), name.clone());
        r.created_roles.push((uid, name));
    }
}

fn resolve_tables(
    declared: &Schema,
    intents: &[Intent],
    annotation_count: usize,
    ctx: &Context,
    r: &mut Resolution,
    blockers: &mut Vec<Blocker>,
    used: &mut BTreeSet<usize>,
) {
    let declared_names: BTreeSet<&TableName> = declared.tables.keys().collect();
    // An owned copy: the loop below reads while mutating `r.ids`.
    let known: BTreeMap<TableName, Uid> = r
        .ids
        .tables
        .iter()
        .map(|(u, n)| (n.clone(), u.clone()))
        .collect();

    let mut appeared: BTreeSet<TableName> = declared_names
        .iter()
        .filter(|n| !known.contains_key(**n))
        .map(|n| (*n).clone())
        .collect();
    let mut disappeared: BTreeSet<TableName> = known
        .keys()
        .filter(|n| !declared_names.contains(n))
        .cloned()
        .collect();

    let claims: Vec<Claim<'_, &TableName>> = intents
        .iter()
        .filter_map(|intent| {
            let Intent::RenameTable { from, to } = intent else {
                return None;
            };
            (disappeared.contains(from) && appeared.contains(to)).then_some(Claim {
                intent,
                source: from,
                target: to,
            })
        })
        .collect();
    let (rename_blockers, conflicting) = contested_rename_claims(&claims, |n| n.raw().to_string());
    blockers.extend(rename_blockers);

    // Check both sets before the matching loop mutates either one. If the
    // target is a known name that remains declared, it is an occupied target,
    // not an unused rename; keep the source in `disappeared` for a companion
    // drop intent and account for the rename in the final sweep. Only a leading
    // annotation may defer to another matchable claim for that source; an
    // appended current decision must be judged on its own, or the annotation's
    // match can make a different command report success. A leading annotation
    // paired with a drop is stale provenance. Account for these recognized
    // annotations here, since the final absorption check describes the input
    // identities. Deduplicate by target so two statements against one occupied
    // name describe one collision rather than repeating the diagnosis.
    let mut occupied_targets = BTreeSet::new();
    for (i, intent) in intents.iter().enumerate() {
        let Intent::RenameTable { from, to } = intent else {
            continue;
        };
        let current_decision = i >= annotation_count;
        let stale_annotation = i < annotation_count
            && intents.iter().any(
                |candidate| matches!(candidate, Intent::DropTable { table, .. } if table == from),
            );
        if disappeared.contains(from) && declared_names.contains(&to) && known.contains_key(to) {
            if (current_decision || !claims.iter().any(|claim| claim.source == from))
                && !stale_annotation
                && occupied_targets.insert(to.clone())
            {
                blockers.push(Blocker::RenameTargetExists {
                    target: to.clone().raw().to_string(),
                });
            }
            used.insert(i);
        }
    }

    // Rename wins over drop: if both intents are given for one table, rename is
    // the more specific statement.
    for (i, intent) in intents.iter().enumerate() {
        if let Intent::RenameTable { from, to } = intent
            && disappeared.contains(from)
            && appeared.contains(to)
        {
            disappeared.remove(from);
            appeared.remove(to);
            let uid = known[from].clone();
            rename_table_in_ids(&mut r.ids, &uid, from, to);
            r.renamed_tables.push((uid, from.clone(), to.clone()));
            used.insert(i);
        }
    }

    for (i, intent) in intents.iter().enumerate() {
        if let Intent::DropTable { table, reason } = intent
            && disappeared.remove(table)
        {
            let uid = known[table].clone();
            drop_table_in_ids(&mut r.ids, &uid, table, reason, ctx);
            r.dropped_tables.push((uid, table.clone()));
            used.insert(i);
        }
    }

    // Keep conflicted sources out of both ambiguity and missing-drop reports;
    // matching one contender above does not make the other a new decision.
    disappeared.retain(|table| !conflicting.sources.contains(&table.raw().to_string()));
    let candidates: Vec<_> = appeared
        .iter()
        .filter(|table| !conflicting.targets.contains(&table.raw().to_string()))
        .cloned()
        .collect();
    if !candidates.is_empty() && !disappeared.is_empty() {
        blockers.push(Blocker::AmbiguousTables {
            disappeared: disappeared.into_iter().collect(),
            appeared: candidates,
        });
        return;
    }

    for table in disappeared {
        blockers.push(Blocker::DropTableNeedsReason { table });
    }

    for name in appeared {
        // The loader already refuses this shape for a table written as one
        // `schema.table` scalar (`pbps-load::convert`), so a declared table
        // never reaches here with an embedded `.`. A pulled one can: a
        // dialect's introspection builds `TableName` straight from the
        // catalog's separate schema and name columns, and `[a.b]` is a legal
        // bracket-quoted identifier on the live database this name came from
        // (issue #108). Caught here rather than minted: an identity for it
        // would write a name the next load could not read back.
        if pbps_model::check_segment(&name.schema).is_err() {
            blockers.push(Blocker::UnrepresentableName {
                what: "schema",
                part: name.schema.clone(),
                table: None,
            });
            continue;
        }
        if pbps_model::check_segment(&name.name).is_err() {
            blockers.push(Blocker::UnrepresentableName {
                what: "table",
                part: name.name.clone(),
                table: None,
            });
            continue;
        }
        let uid = fresh_uid(&r.ids, UidKind::Table);
        r.ids.tables.insert(uid.clone(), name.clone());
        r.created_tables.push((uid, name));
    }
}

fn resolve_columns(
    declared: &Schema,
    intents: &[Intent],
    annotation_count: usize,
    ctx: &Context,
    r: &mut Resolution,
    blockers: &mut Vec<Blocker>,
    used: &mut BTreeSet<usize>,
) {
    // Only tables still present in the declarations are handled here. Columns of
    // a newly created table are all additions, and for a dropped table the
    // tombstones for its columns are handled in drop_table_in_ids.
    //
    // Table resolution has already moved column owners to their new names;
    // this stage deliberately reads that output, before changing columns.
    // Grouped by table once, not scanned once per table (#1870): each pass
    // below changes only its own table's columns, so a table's group is what
    // a scan would read when its pass begins.
    let mut known_by_table: BTreeMap<TableName, BTreeMap<ColumnName, Uid>> = BTreeMap::new();
    for (u, c) in &r.ids.columns {
        known_by_table
            .entry(c.table.clone())
            .or_default()
            .insert(c.name.clone(), u.clone());
    }
    for (table_name, table) in &declared.tables {
        let declared_cols: BTreeSet<&ColumnName> = table.columns.keys().collect();
        let known = known_by_table.remove(table_name).unwrap_or_default();
        // A partition's columns are its parent's, and it declares none, so a
        // table that holds column uids and is declared as a partition is one
        // being attached (#1545, DEC-1545.1): its columns become the
        // parent's, and their uids leave with the attach, as the ids file's
        // diff records. Not a drop: no column and no row goes, and the
        // parent's own uids are untouched, so none is duplicated either.
        if table.partition_of.is_some() {
            for uid in known.values() {
                r.ids.columns.remove(uid);
            }
            continue;
        }

        let mut appeared: BTreeSet<ColumnName> = declared_cols
            .iter()
            .filter(|n| !known.contains_key(**n))
            .map(|n| (*n).clone())
            .collect();
        let mut disappeared: BTreeSet<ColumnName> = known
            .keys()
            .filter(|n| !declared_cols.contains(n))
            .cloned()
            .collect();

        let claims: Vec<Claim<'_, ColumnRef>> = intents
            .iter()
            .filter_map(|intent| {
                let Intent::RenameColumn { table, from, to } = intent else {
                    return None;
                };
                (table == table_name && disappeared.contains(from) && appeared.contains(to)).then(
                    || Claim {
                        intent,
                        // Qualified, so the blocker names the column the way the
                        // user would go looking for it.
                        source: table_name.column(from),
                        target: table_name.column(to),
                    },
                )
            })
            .collect();
        let (rename_blockers, conflicting) =
            contested_rename_claims(&claims, |n| n.raw().to_string());
        blockers.extend(rename_blockers);

        // The target must be checked while both sets still describe the
        // baseline. In particular, do not consume `from` when `to` is already
        // occupied by a declared column: a companion drop intent still needs
        // to see that source in `disappeared`. Only a leading annotation may
        // defer to another matchable claim for that source; an appended current
        // decision must be judged on its own, or the annotation's match can
        // make a different command report success. A leading annotation paired
        // with a drop is stale provenance. Account for these recognized
        // annotations here, since absorption describes the input identities.
        // Deduplicate by target to keep one diagnosis per name.
        let mut occupied_targets = BTreeSet::new();
        for (i, intent) in intents.iter().enumerate() {
            let Intent::RenameColumn { table, from, to } = intent else {
                continue;
            };
            let current_decision = i >= annotation_count;
            let stale_annotation = i < annotation_count
                && intents.iter().any(|candidate| {
                    matches!(candidate, Intent::DropColumn { column, .. }
                        if &column.table == table_name && column.name == *from)
                });
            if table == table_name
                && disappeared.contains(from)
                && declared_cols.contains(&to)
                && known.contains_key(to)
            {
                if (current_decision || !claims.iter().any(|claim| claim.source.name == *from))
                    && !stale_annotation
                    && occupied_targets.insert(to.clone())
                {
                    blockers.push(Blocker::RenameTargetExists {
                        target: table_name.column(to).raw().to_string(),
                    });
                }
                used.insert(i);
            }
        }

        for (i, intent) in intents.iter().enumerate() {
            if let Intent::RenameColumn { table, from, to } = intent
                && table == table_name
                && disappeared.contains(from)
                && appeared.contains(to)
            {
                disappeared.remove(from);
                appeared.remove(to);
                let uid = known[from].clone();
                let old = table_name.column(from);
                let new = table_name.column(to);
                r.ids.columns.insert(uid.clone(), new.clone());
                r.renamed_columns.push((uid, old, new));
                used.insert(i);
            }
        }

        for (i, intent) in intents.iter().enumerate() {
            if let Intent::DropColumn { column, reason } = intent
                && &column.table == table_name
                && disappeared.remove(&column.name)
            {
                let uid = known[&column.name].clone();
                r.ids.columns.remove(&uid);
                r.ids.tombstones.insert(
                    uid.clone(),
                    Tombstone {
                        require: None,
                        was: column.raw().to_string(),
                        dropped_at: ctx.today.clone(),
                        reason: reason.to_string(),
                        operator: ctx.operator.clone(),
                    },
                );
                r.dropped_columns.push((uid, column.clone()));
                used.insert(i);
            }
        }

        // Use the qualified identity recorded by the conflict, before either
        // remaining-source diagnostic can offer it to the operator again.
        disappeared.retain(|name| {
            !conflicting
                .sources
                .contains(&table_name.column(name).raw().to_string())
        });
        let candidates: Vec<_> = appeared
            .iter()
            .filter(|name| {
                !conflicting
                    .targets
                    .contains(&table_name.column(name.raw()).raw().to_string())
            })
            .cloned()
            .collect();
        if !candidates.is_empty() && !disappeared.is_empty() {
            blockers.push(Blocker::AmbiguousColumns {
                table: table_name.clone(),
                disappeared: disappeared.into_iter().collect(),
                appeared: candidates,
            });
            continue;
        }

        for name in disappeared {
            blockers.push(Blocker::DropColumnNeedsReason {
                column: table_name.column(name),
            });
        }

        for name in appeared {
            // Same refusal as the loader's, reached from the other
            // direction: a column pulled from a live database never went
            // through `pbps-load::convert`'s check on the way in — a
            // dialect's introspection reads the catalog's column name
            // straight into `Table::columns`, and a double-quoted or
            // bracket-quoted `a.b` is a legal identifier there too (issue
            // #108). This is the one place a fresh column identity is
            // minted, declared or pulled alike, so it is where that check
            // has to live for pull.
            if pbps_model::check_segment(name.raw()).is_err() {
                blockers.push(Blocker::UnrepresentableName {
                    what: "column",
                    part: name.into_raw(),
                    table: Some(table_name.clone()),
                });
                continue;
            }
            let uid = fresh_uid(&r.ids, UidKind::Column);
            let col = table_name.column(name);
            r.ids.columns.insert(uid.clone(), col.clone());
            r.added_columns.push((uid, col));
        }
    }
}

/// Every declared module's identity, checked for the same `.`-joined
/// round-trip hazard as a table or column name (issue #108, DECISIONS 444) —
/// but validated only, never minted. A module is deliberately not
/// identity-tracked (ADR-0002, DECISIONS 200): its key is recomputed from the
/// declarations on every run rather than assigned a `Uid`, so there is no
/// "already known" set the way `resolve_tables`/`resolve_columns` have, and
/// nothing to skip. Every call re-checks every declared module; that costs
/// nothing next to the `Vec<RoutineArg>` comparisons `Schema` equality
/// already does on the same map.
///
/// A routine's own argument **types** are deliberately left unchecked. A `.`
/// there is not this format's separator meeting itself — it is a legitimate
/// schema-qualified type name (`dl.money$type`), which `RoutineArg` stores as
/// opaque text and never splits apart on `.` to recover a schema and a type
/// separately (see its own doc comment in `pbps-model::module`); the
/// argument list is delimited by commas and balanced parentheses/brackets,
/// not by `.`, so a dot inside one argument's text cannot be confused with
/// the boundary between two arguments or between a schema and a name.
/// Checking it would refuse a routine that already round-trips correctly —
/// exactly the false-refusal direction issue #108 exists to avoid, not
/// produce.
fn resolve_modules(declared: &Schema, blockers: &mut Vec<Blocker>) {
    for id in declared.modules.keys() {
        match id {
            ModuleId::Named(n) => check_object_name(n, "view", None, blockers),
            ModuleId::Routine(r) => {
                check_object_name(&r.name, "routine", None, blockers);
                // `r.args` is not checked — see this function's doc comment.
            }
            ModuleId::Trigger { on, name } => {
                check_object_name(on, "table", None, blockers);
                if pbps_model::check_segment(name).is_err() {
                    blockers.push(Blocker::UnrepresentableName {
                        what: "trigger",
                        part: name.clone(),
                        table: Some(on.clone()),
                    });
                }
            }
        }
    }
}

/// Checks both parts of a `schema.name` identity — a table, a view, or a
/// routine's own name, before its argument list — against the separator this
/// format reserves, pushing one [`Blocker::UnrepresentableName`] per bad part.
///
/// `kind` names what a bad **name** part is (`"table"`, `"view"`,
/// `"routine"`); a bad schema part is always reported as `"schema"`,
/// regardless of `kind`, because the remedy is the same rename either way and
/// the report is about the securable a `GRANT`-shaped remedy would need to
/// name, not about which kind of object sits in it.
fn check_object_name(
    n: &TableName,
    kind: &'static str,
    table: Option<TableName>,
    blockers: &mut Vec<Blocker>,
) {
    if pbps_model::check_segment(&n.schema).is_err() {
        blockers.push(Blocker::UnrepresentableName {
            what: "schema",
            part: n.schema.clone(),
            table: table.clone(),
        });
    }
    if pbps_model::check_segment(&n.name).is_err() {
        blockers.push(Blocker::UnrepresentableName {
            what: kind,
            part: n.name.clone(),
            table,
        });
    }
}

/// When a table is renamed, every column reference beneath it has to move too:
/// the columns' identities have not changed, but their qualified names contain
/// the table name. Skip this and the next diff sees every column in the table as
/// brand new.
fn rename_table_in_ids(ids: &mut IdsFile, uid: &Uid, from: &TableName, to: &TableName) {
    ids.tables.insert(uid.clone(), to.clone());
    let moved: Vec<(Uid, ColumnRef)> = ids
        .columns
        .iter()
        .filter(|(_, c)| &c.table == from)
        .map(|(u, c)| (u.clone(), to.column(&c.name)))
        .collect();
    for (u, c) in moved {
        ids.columns.insert(u, c);
    }
}

/// Records each allowed move (#1788) against its partition's uid, which
/// [`resolve_tables`] has minted by now for a partition declared this run.
///
/// The table must be a range partition whose parent declares a DEFAULT
/// partition: only there can rows move. Whether it is new is the database's
/// to say, which this layer never reads; a move for a partition that already
/// exists is never consulted, since no plan creates it again (SPEC §6).
/// Allowing the same bound again keeps the recorded move, so the command
/// converges; another bound or reason replaces it.
fn resolve_moves(
    declared: &Schema,
    intents: &[Intent],
    ctx: &Context,
    r: &mut Resolution,
    blockers: &mut Vec<Blocker>,
    used: &mut BTreeSet<usize>,
) {
    for (i, intent) in intents.iter().enumerate() {
        let Intent::MoveRows {
            table,
            max_rows,
            reason,
        } = intent
        else {
            continue;
        };
        used.insert(i);
        let beside_default = declared
            .tables
            .get(table)
            .and_then(|t| t.partition_of.as_ref())
            .filter(|of| {
                matches!(
                    of.bound,
                    pbps_model::PartitionBound::Range { .. }
                        | pbps_model::PartitionBound::List { .. }
                )
            })
            .is_some_and(|of| {
                declared.tables.values().any(|other| {
                    other.partition_of.as_ref().is_some_and(|o| {
                        o.parent == of.parent
                            && matches!(o.bound, pbps_model::PartitionBound::Default)
                    })
                })
            });
        let Some(uid) = r.ids.table_uid(table).cloned().filter(|_| beside_default) else {
            blockers.push(Blocker::MoveNotBesideDefault {
                table: table.clone(),
            });
            continue;
        };
        let kept = r
            .ids
            .moves
            .get(&uid)
            .is_some_and(|m| m.max_rows == *max_rows && m.reason == reason.as_ref());
        if !kept {
            r.ids.moves.insert(
                uid,
                pbps_model::Move {
                    max_rows: *max_rows,
                    allowed_at: ctx.today.clone(),
                    reason: reason.to_string(),
                    operator: ctx.operator.clone(),
                },
            );
        }
    }
}

/// Records each retired exclusion constraint (DEC-2448.4) against its table's
/// uid, with the definition the baseline holds: that is the one the plan drops,
/// and the record authorises exactly it.
///
/// An exclusion has no identity of its own, so this reads the table's uid from
/// the identities (minted by now for a table declared this run) and the
/// definition from the baseline's table of the same uid, which a rename since
/// does not move. With no baseline, or a baseline that does not hold the
/// constraint, there is nothing to record and the intent stays unused, which
/// names it as the likely typo it is; one already recorded converges. The same
/// retirement again keeps the date it has.
fn resolve_exclusion_drops(
    intents: &[Intent],
    baseline: Option<crate::Side<'_>>,
    ctx: &Context,
    r: &mut Resolution,
    used: &mut BTreeSet<usize>,
) {
    for (i, intent) in intents.iter().enumerate() {
        let Intent::DropExclusion {
            table,
            name,
            reason,
        } = intent
        else {
            continue;
        };
        let Some(uid) = r.ids.table_uid(table).cloned() else {
            continue;
        };
        let held = baseline.and_then(|side| {
            let was = side.ids.tables.get(&uid)?;
            side.schema.tables.get(was)?.exclude.get(name)
        });
        let Some(held) = held else {
            continue;
        };
        used.insert(i);
        let was = held.canonical_text();
        let kept = r
            .ids
            .exclusions
            .get(&uid)
            .and_then(|named| named.get(name))
            .is_some_and(|rec| rec.was == was && rec.reason == reason.as_ref());
        if !kept {
            r.ids.exclusions.entry(uid).or_default().insert(
                name.clone(),
                pbps_model::ExclusionRetirement {
                    was,
                    reason: reason.to_string(),
                    operator: ctx.operator.clone(),
                    dropped_at: ctx.today.clone(),
                },
            );
        }
    }
}

fn drop_table_in_ids(
    ids: &mut IdsFile,
    uid: &Uid,
    table: &TableName,
    reason: &pbps_model::Reason,
    ctx: &Context,
) {
    let make = |was: String| Tombstone {
        require: None,
        was,
        dropped_at: ctx.today.clone(),
        reason: reason.to_string(),
        operator: ctx.operator.clone(),
    };

    ids.tables.remove(uid);
    ids.moves.remove(uid);
    ids.exclusions.remove(uid);
    ids.tombstones
        .insert(uid.clone(), make(table.raw().to_string()));

    let cols: Vec<(Uid, ColumnRef)> = ids
        .columns
        .iter()
        .filter(|(_, c)| &c.table == table)
        .map(|(u, c)| (u.clone(), c.clone()))
        .collect();
    for (u, c) in cols {
        ids.columns.remove(&u);
        ids.tombstones.insert(u, make(c.raw().to_string()));
    }
}

/// Allocates a UID that does not collide with an existing identity.
///
/// Collisions are very rare, but silently reusing an identity would directly
/// produce a wrong rename decision, so one extra check is worth it.
fn fresh_uid(ids: &IdsFile, kind: UidKind) -> Uid {
    loop {
        let u = Uid::generate(kind);
        if !ids.contains_uid(&u) {
            return u;
        }
    }
}

/// Output order must be stable, or identical input would produce plans and
/// diagnostics in differing orders.
fn sort_resolution(r: &mut Resolution) {
    r.created_tables.sort();
    r.dropped_tables.sort();
    r.renamed_tables.sort();
    r.added_columns.sort();
    r.dropped_columns.sort();
    r.renamed_columns.sort();
    r.created_roles.sort();
    r.dropped_roles.sort();
    r.dropped_extensions.sort();
    r.dropped_search.sort();
    r.renamed_search.sort();
    r.renamed_roles.sort();
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_provisional_tables_raw_prefix_finds_its_column_target_blocker() {
        let part = "a\nb\\c\u{200b}";
        let from = TableName::new("app", format!("{part}old"));
        let to = TableName::new("app", format!("{part}new"));
        let other = TableName::new("app", format!("{part}other"));
        let mut ids = IdsFile::default();
        ids.tables.insert("t_aaaaaa".parse().unwrap(), from.clone());
        for (uid, column) in [("c_aaaaaa", "source"), ("c_bbbbbb", part)] {
            ids.columns
                .insert(uid.parse().unwrap(), from.column(column));
        }
        let mut declared = Schema::default();
        let mut table = Table::default();
        table
            .columns
            .insert(part.into(), Column::new("int".parse().unwrap()));
        declared.tables.insert(to.clone(), table);
        declared.tables.insert(other.clone(), Default::default());
        let intents = [
            Intent::RenameTable {
                from: from.clone(),
                to: to.clone(),
            },
            Intent::RenameTable { from, to: other },
            Intent::RenameColumn {
                table: to.clone(),
                from: "source".into(),
                to: part.into(),
            },
        ];
        let errors = resolve(&declared, &ids, &intents, &ctx()).unwrap_err();
        assert!(
            errors.iter().any(|e| matches!(e,
                Blocker::ProvisionalTableIdentity { blocker, .. }
                    if matches!(blocker.as_ref(), Blocker::RenameTargetExists { target }
                        if target == &format!("app.{part}new.{part}"))
            )),
            "{errors:?}"
        );
        assert!(
            !errors
                .iter()
                .any(|e| matches!(e, Blocker::RenameTargetExists { .. })),
            "{errors:?}"
        );
    }

    #[test]
    fn contested_table_rename_keys_match_both_raw_lookup_sides() {
        use super::*;
        let part = "a\nb\\c\u{200b}";
        let from = TableName::new("app", part);
        let to = |suffix: &str| TableName::new("app", format!("{part}{suffix}"));
        let mut declared = Schema::default();
        declared.tables.insert(to("1"), Default::default());
        declared.tables.insert(to("2"), Default::default());
        let mut ids = IdsFile::default();
        ids.tables.insert("t_aaaaaa".parse().unwrap(), from.clone());
        let intents = [
            Intent::RenameTable {
                from: from.clone(),
                to: to("1"),
            },
            Intent::RenameTable {
                from: from.clone(),
                to: to("2"),
            },
        ];
        let errors = resolve(&declared, &ids, &intents, &ctx()).unwrap_err();
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(
            matches!(&errors[0], Blocker::ConflictingRenameIntents { name, .. } if name == &format!("app.{part}"))
        );
        // One explicit rename leaves an ordinary addition, without a contested key.
        assert!(resolve(&declared, &ids, &intents[..1], &ctx()).is_ok());
    }

    #[test]
    fn contested_column_rename_keys_match_both_qualified_raw_lookup_sides() {
        use super::*;
        let part = "a\nb\\c\u{200b}";
        let table_name = TableName::new("app", part);
        let mut table = Table::default();
        for suffix in ["1", "2"] {
            table.columns.insert(
                format!("{part}{suffix}").into(),
                Column::new("int".parse().unwrap()),
            );
        }
        let mut declared = Schema::default();
        declared.tables.insert(table_name.clone(), table);
        let mut ids = IdsFile::default();
        ids.tables
            .insert("t_aaaaaa".parse().unwrap(), table_name.clone());
        ids.columns
            .insert("c_aaaaaa".parse().unwrap(), table_name.column(part));
        let intents: Vec<_> = ["1", "2"]
            .map(|suffix| Intent::RenameColumn {
                table: table_name.clone(),
                from: part.into(),
                to: format!("{part}{suffix}").into(),
            })
            .into();
        let errors = resolve(&declared, &ids, &intents, &ctx()).unwrap_err();
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(
            matches!(&errors[0], Blocker::ConflictingRenameIntents { name, .. } if name == &format!("app.{part}.{part}"))
        );
        assert!(resolve(&declared, &ids, &intents[..1], &ctx()).is_ok());
    }

    #[test]
    fn table_and_column_tombstones_keep_raw_addresses() {
        use super::*;
        let part = "a\nb\\c\u{200b}";
        let name = TableName::new("app", part);
        let t: Uid = "t_aaaaaa".parse().unwrap();
        let c: Uid = "c_aaaaaa".parse().unwrap();
        let mut ids = IdsFile::default();
        ids.tables.insert(t.clone(), name.clone());
        ids.columns.insert(c.clone(), name.column(part));
        drop_table_in_ids(&mut ids, &t, &name, &"retired".parse().unwrap(), &ctx());
        assert_eq!(ids.tombstones[&t].was, format!("app.{part}"));
        assert_eq!(ids.tombstones[&c].was, format!("app.{part}.{part}"));
        assert!(ids.tables.is_empty() && ids.columns.is_empty());
    }

    #[test]
    fn a_column_drop_tombstone_keeps_its_raw_address() {
        let part = "a\nb\\c\u{200b}";
        let name = TableName::new("app", part);
        let t: Uid = "t_aaaaaa".parse().unwrap();
        let c: Uid = "c_aaaaaa".parse().unwrap();
        let mut ids = IdsFile::default();
        ids.tables.insert(t.clone(), name.clone());
        ids.columns.insert(c.clone(), name.column(part));
        let mut declared = Schema::default();
        declared.tables.insert(name.clone(), Table::default());
        let intent = Intent::DropColumn {
            column: name.column(part),
            reason: "retired".parse().unwrap(),
        };
        let resolved = resolve(&declared, &ids, &[intent], &ctx()).unwrap();
        assert_eq!(
            resolved.ids.tombstones[&c].was,
            format!("app.{part}.{part}")
        );
        assert_eq!(resolved.ids.tables[&t], name);
        assert!(!resolved.ids.tombstones.contains_key(&t));
    }

    #[test]
    fn an_occupied_table_rename_target_keeps_its_raw_key() {
        let part = "a\nb\\c\u{200b}";
        let from = TableName::new("app", "old");
        let to = TableName::new("app", part);
        let mut ids = IdsFile::default();
        ids.tables.insert("t_aaaaaa".parse().unwrap(), from.clone());
        ids.tables.insert("t_bbbbbb".parse().unwrap(), to.clone());
        let mut declared = Schema::default();
        declared.tables.insert(to.clone(), Table::default());
        let errors =
            resolve(&declared, &ids, &[Intent::RenameTable { from, to }], &ctx()).unwrap_err();
        assert!(
            errors.iter().any(|e| matches!(e,
                Blocker::RenameTargetExists { target } if target == &format!("app.{part}")
            )),
            "{errors:?}"
        );
        assert!(!errors.iter().any(|e| matches!(e,
            Blocker::RenameTargetExists { target } if target == r"app.a\nb\c\u{200b}"
        )));
    }

    use super::*;

    /// Resolves as `plan` does when every intent came from a declaration's
    /// `renamed_from:` annotation: the provenance these tests describe.
    /// `resolve` alone now reads every intent as a current decision (#403).
    fn annotated(
        declared: &Schema,
        ids: &IdsFile,
        intents: &[Intent],
        ctx: &Context,
    ) -> Result<Resolution, Vec<Blocker>> {
        resolve_with_annotations(declared, ids, intents, intents.len(), ctx)
    }
    use pbps_model::{Column, Table};

    fn schema(columns: &[&str]) -> Schema {
        let mut table = Table::default();
        for name in columns {
            table
                .columns
                .insert((*name).into(), Column::new("int".parse().unwrap()));
        }
        let mut schema = Schema::default();
        schema.tables.insert("dbo.customer".parse().unwrap(), table);
        schema
    }

    fn ctx() -> Context {
        Context {
            operator: "test".into(),
            today: "2026-09-11".into(),
        }
    }

    #[test]
    fn a_pulled_type_identity_requires_a_readable_definition() {
        use pbps_model::ManagedType;
        let name: pbps_model::TypeRef = "app.mood".parse().unwrap();
        let uid: Uid = "y_000001".parse().unwrap();
        let mut ids = IdsFile::default();
        ids.types.insert(uid.clone(), name.clone());
        let mut declared = Schema::default();
        assert_eq!(
            resolve_pulled(&declared, &ids, &BTreeMap::new(), &ctx()).unwrap_err(),
            vec![Blocker::MissingType {
                name: name.clone(),
                unrepresentable: None,
            }]
        );
        let why = "domain base app._mood cannot be represented";
        let limitations = [(name.clone(), why.to_owned())].into();
        assert!(resolve_pulled(&declared, &IdsFile::default(), &limitations, &ctx()).is_ok());
        assert_eq!(
            resolve_pulled(&declared, &ids, &limitations, &ctx()).unwrap_err(),
            vec![Blocker::MissingType {
                name: name.clone(),
                unrepresentable: Some(why.into()),
            }]
        );
        // A declaration removed from a file is now a gated lifecycle drop;
        // pull still refuses an absent catalog object without inventing intent.
        assert_eq!(
            resolve(&declared, &ids, &[], &ctx()).unwrap_err(),
            vec![Blocker::DropTypeNeedsReason { name: name.clone() }]
        );
        declared.types.insert(
            name.clone(),
            ManagedType::Enum {
                values: vec!["ok".into()],
            },
        );
        let resolved = resolve_pulled(&declared, &ids, &BTreeMap::new(), &ctx()).unwrap();
        assert_eq!(resolved.ids, ids);
        assert_eq!(resolved.ids.type_uid(&name), Some(&uid));
        let fresh =
            resolve_pulled(&declared, &IdsFile::default(), &BTreeMap::new(), &ctx()).unwrap();
        assert!(fresh.ids.type_uid(&name).is_some());
    }

    #[test]
    fn missing_pulled_tables_and_roles_still_require_drop_intent() {
        let table = "app.gone".parse().unwrap();
        let role = pbps_model::RoleName::new("reader");
        let mut ids = IdsFile::default();
        ids.tables.insert("t_000001".parse().unwrap(), table);
        ids.roles.insert("r_000001".parse().unwrap(), role);
        let schema = Schema::default();
        let blockers = resolve_pulled(&schema, &ids, &BTreeMap::new(), &ctx()).unwrap_err();
        assert_eq!(blockers, resolve(&schema, &ids, &[], &ctx()).unwrap_err());
        assert!(
            blockers
                .iter()
                .any(|b| matches!(b, Blocker::DropTableNeedsReason { .. }))
        );
        assert!(
            blockers
                .iter()
                .any(|b| matches!(b, Blocker::DropRoleNeedsReason { .. }))
        );
        assert!(
            !blockers
                .iter()
                .any(|b| matches!(b, Blocker::MissingType { .. }))
        );
    }

    /// Each table's columns are resolved against its own recorded columns,
    /// when column names repeat across tables and across schemas, and a table
    /// renamed in the same run carries its columns to the new name before
    /// their own renames are read (#1870, grouped once rather than scanned
    /// per table).
    #[test]
    fn column_identities_stay_per_table_when_names_repeat_across_tables() {
        let tables = |spec: &[(&str, &[&str])]| {
            let mut schema = Schema::default();
            for (name, columns) in spec {
                let mut table = Table::default();
                for c in *columns {
                    table
                        .columns
                        .insert((*c).into(), Column::new("int".parse().unwrap()));
                }
                schema.tables.insert(name.parse().unwrap(), table);
            }
            schema
        };
        let t = |s: &str| -> TableName { s.parse().unwrap() };
        let before = resolve(
            &tables(&[
                ("a.t", &["id", "code"]),
                ("b.t", &["id", "code"]),
                ("a.u", &["id", "code"]),
            ]),
            &IdsFile::default(),
            &[],
            &ctx(),
        )
        .unwrap()
        .ids;
        let intents = [
            Intent::RenameColumn {
                table: t("a.t"),
                from: "code".into(),
                to: "code_v2".into(),
            },
            Intent::RenameTable {
                from: t("b.t"),
                to: t("b.w"),
            },
            Intent::RenameColumn {
                table: t("b.w"),
                from: "code".into(),
                to: "code_w".into(),
            },
            Intent::DropColumn {
                column: t("a.u").column("code"),
                reason: "no longer in use".parse().unwrap(),
            },
        ];
        let r = resolve(
            &tables(&[
                ("a.t", &["id", "code_v2"]),
                ("b.w", &["id", "code_w"]),
                ("a.u", &["id", "note"]),
            ]),
            &before,
            &intents,
            &ctx(),
        )
        .unwrap();
        let was = |table: &str, column: &str| before.column_uid(&t(table).column(column)).unwrap();
        let now = |table: &str, column: &str| r.ids.column_uid(&t(table).column(column));
        assert_eq!(now("a.t", "code_v2"), Some(was("a.t", "code")));
        assert_eq!(now("b.w", "code_w"), Some(was("b.t", "code")));
        for (old, new) in [("a.t", "a.t"), ("b.t", "b.w"), ("a.u", "a.u")] {
            assert_eq!(now(new, "id"), Some(was(old, "id")), "{old}.id");
        }
        assert_eq!(r.renamed_columns.len(), 2, "{:?}", r.renamed_columns);
        assert_eq!(
            r.dropped_columns,
            [(was("a.u", "code").clone(), t("a.u").column("code"))]
        );
        assert!(r.ids.tombstones.contains_key(was("a.u", "code")));
        assert_eq!(r.added_columns.len(), 1);
        assert_eq!(r.added_columns[0].1, t("a.u").column("note"));
        // Negative: no column is left under a name the declarations dropped.
        for (table, column) in [
            ("a.t", "code"),
            ("b.t", "code"),
            ("b.w", "code"),
            ("a.u", "code"),
        ] {
            assert_eq!(now(table, column), None, "{table}.{column}");
        }
    }

    /// An annotation whose rename is recorded lets the declarations reuse its
    /// source name: the new `code` is an addition. The same rename decided
    /// this run as a command is not excused: `code` is not in the ids file
    /// because it is new, not because a rename vacated it, and the rename
    /// did nothing (#973).
    #[test]
    fn an_absorbed_column_rename_allows_reusing_its_source_name() {
        let before = resolve(&schema(&["code_v1"]), &IdsFile::default(), &[], &ctx())
            .unwrap()
            .ids;
        let table: TableName = "dbo.customer".parse().unwrap();
        let intent = Intent::RenameColumn {
            table: table.clone(),
            from: "code".into(),
            to: "code_v1".into(),
        };
        let decided = resolve(
            &schema(&["code_v1", "code"]),
            &before,
            std::slice::from_ref(&intent),
            &ctx(),
        )
        .unwrap_err();
        assert_eq!(
            decided,
            vec![Blocker::UnusedIntent {
                intent: intent.clone()
            }]
        );
        let result = annotated(&schema(&["code_v1", "code"]), &before, &[intent], &ctx()).unwrap();
        assert!(result.renamed_columns.is_empty());
        assert_eq!(result.added_columns.len(), 1);
        assert_eq!(result.added_columns[0].1, table.column("code"));
        assert_eq!(
            result.ids.column_uid(&table.column("code_v1")),
            before.column_uid(&table.column("code_v1"))
        );
    }

    #[test]
    fn a_typo_in_a_new_columns_rename_source_is_not_absorbed() {
        let before = resolve(&schema(&["id"]), &IdsFile::default(), &[], &ctx())
            .unwrap()
            .ids;
        let intent = Intent::RenameColumn {
            table: "dbo.customer".parse().unwrap(),
            from: "custmer_name".into(),
            to: "full_name".into(),
        };
        let errors = resolve(
            &schema(&["id", "full_name"]),
            &before,
            std::slice::from_ref(&intent),
            &ctx(),
        )
        .unwrap_err();
        assert_eq!(errors, vec![Blocker::UnusedIntent { intent }]);
    }

    /// #403: one provenance rule, in one place. A rename handed to `resolve`
    /// is a current decision, so a `RenameColumn { from: a, to: b }` whose
    /// source and target are both still declared and identified did nothing
    /// and says so. The same statement as a declaration's annotation is one
    /// a rename already absorbed, and stays quiet — two provenances, two
    /// answers, and no unknown one that reads as either.
    #[test]
    fn a_rename_handed_to_resolve_is_a_current_decision_and_an_annotation_is_not() {
        let declared = schema(&["id", "a", "b"]);
        let ids = resolve(&declared, &IdsFile::default(), &[], &ctx())
            .unwrap()
            .ids;
        let intent = Intent::RenameColumn {
            table: "dbo.customer".parse().unwrap(),
            from: "a".into(),
            to: "b".into(),
        };

        let errors = resolve(&declared, &ids, std::slice::from_ref(&intent), &ctx()).unwrap_err();
        assert_eq!(
            errors,
            vec![Blocker::UnusedIntent {
                intent: intent.clone()
            }]
        );

        let absorbed = annotated(&declared, &ids, std::slice::from_ref(&intent), &ctx())
            .expect("an annotation of a rename already absorbed is not an error");
        assert!(absorbed.renamed_columns.is_empty());
        assert_eq!(absorbed.ids, ids, "nothing is recorded for either");
    }

    #[test]
    fn a_table_rename_preserves_absorbed_column_intents_without_absorbing_typos() {
        let before = annotated(&schema(&["code_v1"]), &IdsFile::default(), &[], &ctx())
            .unwrap()
            .ids;
        let old_table: TableName = "dbo.customer".parse().unwrap();
        let new_table: TableName = "dbo.clients".parse().unwrap();
        let mut declared = schema(&["code_v1", "code"]);
        let table = declared.tables.remove(&old_table).unwrap();
        declared.tables.insert(new_table.clone(), table);
        let rename_table = Intent::RenameTable {
            from: old_table.clone(),
            to: new_table.clone(),
        };
        let annotation = Intent::RenameColumn {
            table: new_table.clone(),
            from: "code".into(),
            to: "code_v1".into(),
        };
        let result = annotated(
            &declared,
            &before,
            &[rename_table.clone(), annotation],
            &ctx(),
        )
        .unwrap();
        assert_eq!(result.renamed_tables.len(), 1);
        assert!(result.renamed_columns.is_empty());
        assert_eq!(result.added_columns.len(), 1);
        assert_eq!(
            result.ids.column_uid(&new_table.column("code_v1")),
            before.column_uid(&old_table.column("code_v1"))
        );

        let typo = Intent::RenameColumn {
            table: new_table,
            from: "custmer_code".into(),
            to: "code".into(),
        };
        let errors =
            annotated(&declared, &before, &[rename_table, typo.clone()], &ctx()).unwrap_err();
        assert_eq!(errors, vec![Blocker::UnusedIntent { intent: typo }]);
    }

    /// Reusing a vacated source name is only worth allowing if the revision
    /// that does it converges: the annotation is still in the file on the next
    /// run, and the run that recorded the new column must not be the reason the
    /// next one is refused.
    #[test]
    fn a_reused_source_name_stays_absorbed_on_the_following_run() {
        let before = annotated(&schema(&["code_v1"]), &IdsFile::default(), &[], &ctx())
            .unwrap()
            .ids;
        let table: TableName = "dbo.customer".parse().unwrap();
        let declared = schema(&["code_v1", "code"]);
        let annotation = Intent::RenameColumn {
            table,
            from: "code".into(),
            to: "code_v1".into(),
        };
        let after = annotated(
            &declared,
            &before,
            std::slice::from_ref(&annotation),
            &ctx(),
        )
        .unwrap()
        .ids;
        let again = annotated(&declared, &after, std::slice::from_ref(&annotation), &ctx())
            .expect("the annotation the first run absorbed cannot refuse the next plan");
        assert!(again.renamed_columns.is_empty());
        assert!(again.added_columns.is_empty());
        assert_eq!(
            again.ids, after,
            "an unchanged revision records nothing new"
        );
        // And `pbps fmt` can strip the line, or the file never converges either.
        assert!(intent_is_absorbed(
            &annotation,
            &after,
            RenameSource::of(&annotation, &declared)
        ));
    }

    /// A redeclared source name excuses a retained annotation, never a command
    /// the user just ran: `pbps rename` against a column the declarations still
    /// ask for matched nothing, and its author is the one person who has to hear
    /// that. The two provenances get different answers to one statement.
    #[test]
    fn a_current_rename_onto_a_taken_name_is_reported_where_the_annotation_is_not() {
        let declared = schema(&["code_v1", "code"]);
        let ids = resolve(&declared, &IdsFile::default(), &[], &ctx())
            .unwrap()
            .ids;
        let statement = Intent::RenameColumn {
            table: "dbo.customer".parse().unwrap(),
            from: "code".into(),
            to: "code_v1".into(),
        };
        let intents = std::slice::from_ref(&statement);
        let errors = resolve_with_annotations(&declared, &ids, intents, 0, &ctx()).unwrap_err();
        assert_eq!(
            errors,
            vec![Blocker::UnusedIntent {
                intent: statement.clone()
            }]
        );
        resolve_with_annotations(&declared, &ids, intents, 1, &ctx())
            .expect("the same statement as a retained annotation is redundant, not a typo");
    }

    /// The declarations are read where the user wrote them and the identities
    /// where the annotation was written, so a table rename in the same revision
    /// moves one and not the other.
    #[test]
    fn a_reused_source_name_stays_absorbed_while_its_table_is_renamed() {
        let old_table: TableName = "dbo.customer".parse().unwrap();
        let new_table: TableName = "dbo.clients".parse().unwrap();
        let before = annotated(&schema(&["code_v1"]), &IdsFile::default(), &[], &ctx())
            .unwrap()
            .ids;
        let annotation = Intent::RenameColumn {
            table: old_table.clone(),
            from: "code".into(),
            to: "code_v1".into(),
        };
        let after = annotated(
            &schema(&["code_v1", "code"]),
            &before,
            std::slice::from_ref(&annotation),
            &ctx(),
        )
        .unwrap()
        .ids;

        let mut declared = schema(&["code_v1", "code"]);
        let table = declared.tables.remove(&old_table).unwrap();
        declared.tables.insert(new_table.clone(), table);
        let intents = [
            Intent::RenameTable {
                from: old_table,
                to: new_table.clone(),
            },
            Intent::RenameColumn {
                table: new_table.clone(),
                from: "code".into(),
                to: "code_v1".into(),
            },
        ];
        let r = annotated(&declared, &after, &intents, &ctx())
            .expect("a retained annotation whose source was reused survives its table moving");
        assert_eq!(r.renamed_tables.len(), 1);
        assert!(r.renamed_columns.is_empty());
        assert!(r.added_columns.is_empty());
        assert_eq!(
            r.ids.column_uid(&new_table.column("code")),
            after.column_uid(&"dbo.customer.code".parse().unwrap())
        );
    }

    #[test]
    fn a_current_column_command_is_not_absorbed_through_a_table_rename() {
        let before = resolve(&schema(&["code_v1"]), &IdsFile::default(), &[], &ctx())
            .unwrap()
            .ids;
        let old_table: TableName = "dbo.customer".parse().unwrap();
        let new_table: TableName = "dbo.clients".parse().unwrap();
        let mut declared = schema(&["code_v1"]);
        let table = declared.tables.remove(&old_table).unwrap();
        declared.tables.insert(new_table.clone(), table);
        let intents = [
            Intent::RenameTable {
                from: old_table,
                to: new_table.clone(),
            },
            Intent::RenameColumn {
                table: new_table,
                from: "missing_code".into(),
                to: "code_v1".into(),
            },
        ];
        let errors = resolve_with_annotations(&declared, &before, &intents, 1, &ctx()).unwrap_err();
        assert_eq!(
            errors,
            vec![Blocker::UnusedIntent {
                intent: intents[1].clone()
            }]
        );
        resolve_with_annotations(&declared, &before, &intents, 2, &ctx())
            .expect("the same retained annotation remains harmless after its table moves");
    }
}

#[cfg(test)]
mod drop_intent2414_tests {
    use super::*;
    use pbps_model::{Column, ManagedType, Table};

    fn context() -> Context {
        Context {
            operator: "operator".into(),
            today: "2026-10-26".into(),
        }
    }

    fn fixture() -> (Schema, IdsFile, Vec<Intent>) {
        let mut schema = Schema::default();
        let mut table = Table::default();
        for name in ["id", "gone"] {
            table
                .columns
                .insert(name.into(), Column::new("bigint".parse().unwrap()));
        }
        schema
            .tables
            .insert("app.keep".parse().unwrap(), table.clone());
        schema.tables.insert("app.gone".parse().unwrap(), table);
        schema.roles.insert("reader".into(), Default::default());
        schema.types.insert(
            "app.mood".parse().unwrap(),
            ManagedType::Enum {
                values: vec!["one".into()],
            },
        );
        let ids = resolve(&schema, &IdsFile::default(), &[], &context())
            .unwrap()
            .ids;
        let reason: pbps_model::Reason = "retired".parse().unwrap();
        let intents = vec![
            Intent::DropColumn {
                column: "app.keep.gone".parse().unwrap(),
                reason: reason.clone(),
            },
            Intent::DropTable {
                table: "app.gone".parse().unwrap(),
                reason: reason.clone(),
            },
            Intent::DropRole {
                role: "reader".into(),
                reason: reason.clone(),
            },
            Intent::DropType {
                name: "app.mood".parse().unwrap(),
                reason,
            },
        ];
        (schema, ids, intents)
    }

    fn deleted(mut schema: Schema) -> Schema {
        schema
            .tables
            .get_mut(&"app.keep".parse().unwrap())
            .unwrap()
            .columns
            .shift_remove("gone");
        schema.tables.remove(&"app.gone".parse().unwrap());
        schema.roles.clear();
        schema.types.clear();
        schema
    }

    #[test]
    fn baseline_tracked_removals_need_reasons_even_when_local_uids_are_missing() {
        let (base, before, intents) = fixture();
        let desired = deleted(base.clone());
        let approved = resolve(&desired, &before, &intents, &context())
            .unwrap()
            .ids;
        let mut missing = approved.clone();
        missing.tombstones.clear();
        let errors = resolve_with_baseline(
            &desired,
            &missing,
            &[],
            0,
            crate::Side {
                schema: &base,
                ids: &before,
            },
            &context(),
        )
        .unwrap_err();
        assert_eq!(errors.len(), 4, "{errors:?}");
        for expected in resolve(&desired, &before, &[], &context()).unwrap_err() {
            assert!(errors.contains(&expected), "{expected:?}: {errors:?}");
        }
        let resolved = resolve_with_baseline(
            &desired,
            &approved,
            &[],
            0,
            crate::Side {
                schema: &base,
                ids: &before,
            },
            &context(),
        )
        .unwrap();
        assert_eq!(resolved.ids, approved);
        // An unrelated retirement cannot authorize this baseline UID's drop.
        let (uid, tombstone) = approved
            .tombstones
            .iter()
            .find(|(uid, _)| {
                uid.kind() == UidKind::Column
                    && before.columns[*uid].table.raw().to_string() == "app.keep"
            })
            .unwrap();
        let mut wrong = approved.clone();
        wrong.tombstones.remove(uid);
        wrong
            .tombstones
            .insert("c_zzzzzz".parse().unwrap(), tombstone.clone());
        assert_eq!(
            resolve_with_baseline(
                &desired,
                &wrong,
                &[],
                0,
                crate::Side {
                    schema: &base,
                    ids: &before
                },
                &context()
            )
            .unwrap_err(),
            vec![Blocker::DropColumnNeedsReason {
                column: "app.keep.gone".parse().unwrap()
            }]
        );
    }

    #[test]
    fn absent_drop_names_require_real_retirements_and_recorded_repeats_stay_noops() {
        let (base, before, intents) = fixture();
        let desired = deleted(base.clone());
        let approved = resolve(&desired, &before, &intents, &context())
            .unwrap()
            .ids;
        for intent in &intents {
            let mut missing = approved.clone();
            missing.tombstones.clear();
            assert_eq!(
                resolve(&desired, &missing, std::slice::from_ref(intent), &context()).unwrap_err(),
                vec![Blocker::UnusedIntent {
                    intent: intent.clone()
                }]
            );
            assert_eq!(
                resolve(
                    &desired,
                    &approved,
                    std::slice::from_ref(intent),
                    &context()
                )
                .unwrap()
                .ids,
                approved
            );
        }
        // A historical tombstone does not retire a new declaration reusing its name.
        let mut reused = desired.clone();
        reused
            .tables
            .get_mut(&"app.keep".parse().unwrap())
            .unwrap()
            .columns
            .insert("gone".into(), Column::new("bigint".parse().unwrap()));
        assert_eq!(
            resolve(&reused, &approved, &intents[..1], &context()).unwrap_err(),
            vec![Blocker::UnusedIntent {
                intent: intents[0].clone()
            }]
        );
        let mut wrong_kind = IdsFile::default();
        let tombstone = approved
            .tombstones
            .iter()
            .find(|(uid, _)| uid.kind() == UidKind::Type)
            .unwrap()
            .1;
        wrong_kind
            .tombstones
            .insert("t_zzzzzz".parse().unwrap(), tombstone.clone());
        assert!(!intent_is_absorbed(
            &intents[3],
            &wrong_kind,
            RenameSource::Vacated
        ));
    }

    #[test]
    fn baseline_identity_keeps_additions_attribute_edits_and_recorded_renames() {
        let (base, before, _) = fixture();
        let mut desired = base.clone();
        let table = desired
            .tables
            .get_mut(&"app.keep".parse().unwrap())
            .unwrap();
        table
            .columns
            .insert("added".into(), Column::new("int".parse().unwrap()));
        table.columns.get_mut("id").unwrap().nullable = false;
        let column = table.columns.shift_remove("gone").unwrap();
        table.columns.insert("renamed".into(), column);
        let intent = Intent::RenameColumn {
            table: "app.keep".parse().unwrap(),
            from: "gone".into(),
            to: "renamed".into(),
        };
        let result = resolve_with_baseline(
            &desired,
            &before,
            &[intent],
            0,
            crate::Side {
                schema: &base,
                ids: &before,
            },
            &context(),
        )
        .unwrap();
        assert_eq!(
            result.ids.column_uid(&"app.keep.renamed".parse().unwrap()),
            before.column_uid(&"app.keep.gone".parse().unwrap())
        );
        assert_eq!(result.added_columns.len(), 1);
        assert!(result.ids.tombstones.is_empty());
    }
}

/// A name the baseline records under one identity and the identity files hold
/// under another is its own refusal, never a drop to record (DEC-1818.1).
#[cfg(test)]
mod identity_replaced1818_tests {
    use super::*;
    use pbps_model::{Column, Extension, ManagedType, SearchObject, Table};

    fn context() -> Context {
        Context {
            operator: "operator".into(),
            today: "2026-12-03".into(),
        }
    }

    /// One object of every kind that has a uid of its own, and its identities.
    fn every_kind() -> (Schema, IdsFile) {
        let mut schema = Schema::default();
        let mut table = Table::default();
        table
            .columns
            .insert("c".into(), Column::new("bigint".parse().unwrap()));
        schema.tables.insert("app.t".parse().unwrap(), table);
        schema.roles.insert("reader".into(), Default::default());
        schema.types.insert(
            "app.mood".parse().unwrap(),
            ManagedType::Enum {
                values: vec!["one".into()],
            },
        );
        schema.extensions.insert(
            "citext".into(),
            Extension {
                schema: "app".into(),
                version: "1.0".into(),
            },
        );
        schema.search.insert(
            "dictionary app.words".parse().unwrap(),
            SearchObject::Dictionary {
                template: "pg_catalog.simple".parse().unwrap(),
                options: Default::default(),
            },
        );
        let ids = resolve(&schema, &IdsFile::default(), &[], &context())
            .unwrap()
            .ids;
        (schema, ids)
    }

    const KINDS: [(UidKind, &str); 6] = [
        (UidKind::Table, "table app.t"),
        (UidKind::Column, "column app.t.c"),
        (UidKind::Role, "role reader"),
        (UidKind::Type, "type app.mood"),
        (UidKind::Extension, "extension citext"),
        (UidKind::Search, "text search dictionary `app.words`"),
    ];

    /// Mints the one identity of `kind` again under the same name, as a project
    /// that never held the recorded one would, and returns the recorded uid.
    fn remint(ids: &mut IdsFile, kind: UidKind) -> Uid {
        fn swap<N>(map: &mut BTreeMap<Uid, N>, kind: UidKind) -> Uid {
            let (recorded, name) = map.pop_first().unwrap();
            map.insert(Uid::generate(kind), name);
            recorded
        }
        match kind {
            UidKind::Table => swap(&mut ids.tables, kind),
            UidKind::Column => swap(&mut ids.columns, kind),
            UidKind::Role => swap(&mut ids.roles, kind),
            UidKind::Type => swap(&mut ids.types, kind),
            UidKind::Extension => swap(&mut ids.extensions, kind),
            UidKind::Search => swap(&mut ids.search, kind),
            UidKind::Sequence => unreachable!("not in this fixture"),
        }
    }

    fn tombstone(was: &str) -> Tombstone {
        Tombstone {
            require: None,
            was: was.into(),
            dropped_at: "2026-12-03".into(),
            reason: "replaced on purpose".into(),
            operator: "operator".into(),
        }
    }

    fn judged(
        declared: &Schema,
        local: &IdsFile,
        base: &Schema,
        recorded: &IdsFile,
    ) -> Result<Resolution, Vec<Blocker>> {
        resolve_with_baseline(
            declared,
            local,
            &[],
            0,
            crate::Side {
                schema: base,
                ids: recorded,
            },
            &context(),
        )
    }

    #[test]
    fn every_kind_of_replaced_identity_is_named_as_a_replacement() {
        let (schema, recorded) = every_kind();
        for (kind, name) in KINDS {
            let mut local = recorded.clone();
            remint(&mut local, kind);
            assert_eq!(
                judged(&schema, &local, &schema, &recorded).unwrap_err(),
                vec![Blocker::IdentityReplaced {
                    kind,
                    name: name.into(),
                    persisted: true
                }],
                "{kind:?}"
            );
        }
        // A project that minted everything again: the table answers for its
        // columns, and every other object is named.
        let fresh = resolve(&schema, &IdsFile::default(), &[], &context())
            .unwrap()
            .ids;
        let blockers = judged(&schema, &fresh, &schema, &recorded).unwrap_err();
        assert_eq!(blockers.len(), 5, "{blockers:?}");
        for (kind, name) in KINDS.into_iter().filter(|(k, _)| *k != UidKind::Column) {
            assert!(
                blockers.contains(&Blocker::IdentityReplaced {
                    kind,
                    name: name.into(),
                    persisted: true
                }),
                "{blockers:?}"
            );
        }
        // Identity files that were never read are minted during resolution, so
        // the same names are refused without a `pbps plan` or `pull` before it.
        assert_eq!(
            judged(&schema, &IdsFile::default(), &schema, &recorded)
                .unwrap_err()
                .len(),
            5
        );
    }

    fn persistence(blockers: Vec<Blocker>) -> Vec<(String, bool)> {
        blockers
            .into_iter()
            .map(|blocker| {
                let Blocker::IdentityReplaced {
                    name, persisted, ..
                } = blocker
                else {
                    panic!("{blocker:?}")
                };
                (name, persisted)
            })
            .collect()
    }

    #[test]
    fn a_uid_minted_by_this_resolution_is_not_a_persisted_replacement() {
        let (schema, recorded) = every_kind();
        let minted =
            persistence(judged(&schema, &IdsFile::default(), &schema, &recorded).unwrap_err());
        assert_eq!(minted.len(), 5, "{minted:?}");
        assert!(minted.iter().all(|(_, persisted)| !persisted), "{minted:?}");
        // The same uids, once written and read back, are persisted.
        let written = resolve(&schema, &IdsFile::default(), &[], &context())
            .unwrap()
            .ids;
        let written = persistence(judged(&schema, &written, &schema, &recorded).unwrap_err());
        assert_eq!(written.len(), 5, "{written:?}");
        assert!(
            written.iter().all(|(_, persisted)| *persisted),
            "{written:?}"
        );
    }

    #[test]
    fn one_unwritten_name_keeps_every_replacement_from_being_adoptable() {
        let (schema, recorded) = every_kind();
        // The table's replacement is on disk; the role has no file at all, so a
        // baseline taken for the table's sake would leave the role out.
        let mut local = recorded.clone();
        remint(&mut local, UidKind::Table);
        local.roles.clear();
        let found = persistence(judged(&schema, &local, &schema, &recorded).unwrap_err());
        assert_eq!(
            found,
            [
                ("table app.t".to_owned(), false),
                ("role reader".to_owned(), false)
            ]
        );
        // A name no declaration holds is not missing from the files: it is no
        // name `baseline` should keep.
        let mut declared = schema.clone();
        declared.roles.clear();
        let mut retired = local.clone();
        let role = recorded.role_uid(&"reader".into()).unwrap().clone();
        retired.tombstones.insert(role, tombstone("reader"));
        let blockers = judged(&declared, &retired, &schema, &recorded).unwrap_err();
        assert_eq!(persistence(blockers), [("table app.t".to_owned(), true)]);
        // Declared again after its retirement, the role is minted a uid.
        let blockers = judged(&schema, &retired, &schema, &recorded).unwrap_err();
        assert_eq!(persistence(blockers), [("table app.t".to_owned(), false)]);
    }

    #[test]
    fn a_column_a_replaced_table_hides_still_withholds_adoption() {
        let (schema, recorded) = every_kind();
        // The removal list reports the table in place of its columns.
        let mut local = recorded.clone();
        remint(&mut local, UidKind::Table);
        local.columns.clear();
        let blockers = judged(&schema, &local, &schema, &recorded).unwrap_err();
        assert_eq!(persistence(blockers), [("table app.t".to_owned(), false)]);
        // So does a declared object the target never recorded.
        let mut local = recorded.clone();
        remint(&mut local, UidKind::Table);
        let mut grown = schema.clone();
        grown.roles.insert("writer".into(), Default::default());
        let blockers = judged(&grown, &local, &schema, &recorded).unwrap_err();
        assert_eq!(persistence(blockers), [("table app.t".to_owned(), false)]);
    }

    #[test]
    fn a_uid_the_files_hold_under_another_name_is_not_persisted() {
        let (schema, full) = every_kind();
        // A pending rename: resolution moves the role's uid to the declared
        // name, while the files on disk still hold it under the old one.
        let mut renamed = schema.clone();
        let role = renamed.roles.remove("reader").unwrap();
        renamed.roles.insert("reader2".into(), role);
        let mut resolved = full.clone();
        for name in resolved.roles.values_mut() {
            if *name == "reader".into() {
                *name = "reader2".into();
            }
        }
        assert_ne!(resolved, full, "the fixture holds the role");
        assert!(!persisted(&full, &resolved, &renamed));
        // Negative: once the files hold the new name, it is persisted.
        assert!(persisted(&resolved, &resolved, &renamed));
    }

    #[test]
    fn every_kind_the_identity_files_lack_is_minted_and_not_persisted() {
        let (schema, full) = every_kind();
        assert!(persisted(&full, &full, &schema));
        assert!(persisted(
            &IdsFile::default(),
            &IdsFile::default(),
            &Schema::default()
        ));
        for (kind, name) in KINDS {
            let mut reminted = full.clone();
            remint(&mut reminted, kind);
            // The resolved uid is not one the files hold: it was minted.
            assert!(!persisted(&reminted, &full, &schema), "{name}");
            // The resolution gave the name no uid at all.
            let mut lacking = full.clone();
            match kind {
                UidKind::Table => lacking.tables.clear(),
                UidKind::Column => lacking.columns.clear(),
                UidKind::Role => lacking.roles.clear(),
                UidKind::Type => lacking.types.clear(),
                UidKind::Extension => lacking.extensions.clear(),
                UidKind::Search => lacking.search.clear(),
                UidKind::Sequence => unreachable!("not in this fixture"),
            }
            assert!(!persisted(&lacking, &lacking, &schema), "{name}");
        }
    }

    #[test]
    fn correct_identities_and_a_recorded_retirement_are_not_replacements() {
        let (schema, recorded) = every_kind();
        assert_eq!(
            judged(&schema, &recorded, &schema, &recorded).unwrap().ids,
            recorded
        );
        for (kind, name) in KINDS {
            let mut local = recorded.clone();
            let uid = remint(&mut local, kind);
            local.tombstones.insert(uid, tombstone(name));
            judged(&schema, &local, &schema, &recorded)
                .unwrap_or_else(|b| panic!("{kind:?}: {b:?}"));
        }
    }

    #[test]
    fn an_identity_renamed_away_leaves_its_old_name_free_for_a_new_one() {
        let (base, recorded) = every_kind();
        // The recorded uid stays live under another name, and the old name is a
        // new object. An extension's name is immutable, so it has no such case.
        let mut declared = base.clone();
        let mut local = recorded.clone();

        let old: TableName = "app.t".parse().unwrap();
        let kept: TableName = "app.t_old".parse().unwrap();
        let table = base.tables[&old].clone();
        declared.tables.insert(kept.clone(), table);
        let uid = local.table_uid(&old).unwrap().clone();
        local.tables.insert(uid, kept.clone());
        local
            .tables
            .insert(Uid::generate(UidKind::Table), old.clone());
        for column in local.columns.values_mut() {
            column.table = kept.clone();
        }
        local
            .columns
            .insert(Uid::generate(UidKind::Column), old.column("c"));

        declared
            .roles
            .insert("reader_old".into(), Default::default());
        let uid = local.role_uid(&"reader".into()).unwrap().clone();
        local.roles.insert(uid, "reader_old".into());
        local
            .roles
            .insert(Uid::generate(UidKind::Role), "reader".into());

        let mood: pbps_model::TypeRef = "app.mood".parse().unwrap();
        let feeling: pbps_model::TypeRef = "app.feeling".parse().unwrap();
        declared
            .types
            .insert(feeling.clone(), base.types[&mood].clone());
        let uid = local.type_uid(&mood).unwrap().clone();
        local.types.insert(uid, feeling);
        local.types.insert(Uid::generate(UidKind::Type), mood);

        let words: pbps_model::SearchRef = "dictionary app.words".parse().unwrap();
        let terms: pbps_model::SearchRef = "dictionary app.terms".parse().unwrap();
        declared
            .search
            .insert(terms.clone(), base.search[&words].clone());
        let uid = local.search_uid(&words).unwrap().clone();
        local.search.insert(uid, terms);
        local.search.insert(Uid::generate(UidKind::Search), words);

        judged(&declared, &local, &base, &recorded).unwrap_or_else(|b| panic!("{b:?}"));
    }

    #[test]
    fn a_name_the_declarations_no_longer_hold_still_asks_why_it_was_dropped() {
        let (base, recorded) = every_kind();
        let table: TableName = "app.t".parse().unwrap();
        let mut declared = base.clone();
        declared.tables.get_mut(&table).unwrap().columns.clear();
        declared
            .tables
            .get_mut(&table)
            .unwrap()
            .columns
            .insert("d".into(), Column::new("bigint".parse().unwrap()));
        declared.roles.clear();
        declared.types.clear();
        // The identity files never held the recorded uids and the names are gone.
        let mut local = recorded.clone();
        local.columns.clear();
        local.roles.clear();
        local.types.clear();
        let blockers = judged(&declared, &local, &base, &recorded).unwrap_err();
        assert_eq!(
            blockers,
            vec![
                Blocker::DropColumnNeedsReason {
                    column: table.column("c")
                },
                Blocker::DropRoleNeedsReason {
                    role: "reader".into()
                },
                Blocker::DropTypeNeedsReason {
                    name: "app.mood".parse().unwrap()
                },
            ]
        );
        // The classification asks the declarations too: an identity file may
        // still list a name that was removed by hand, which replaces nothing.
        let mut stale = recorded.clone();
        for kind in [UidKind::Table, UidKind::Role] {
            remint(&mut stale, kind);
        }
        let removed = removals::inventory(
            crate::Side {
                schema: &base,
                ids: &recorded,
            },
            &stale,
            &Schema::default(),
            &[],
        );
        assert!(
            removed
                .iter()
                .all(|r| !r.replaced(&stale, &Schema::default())),
            "{removed:?}"
        );
    }

    #[test]
    fn a_replaced_column_is_named_where_its_table_was_renamed_to() {
        let (base, recorded) = every_kind();
        let old: TableName = "app.t".parse().unwrap();
        let new: TableName = "app.u".parse().unwrap();
        let mut declared = base.clone();
        let table = declared.tables.remove(&old).unwrap();
        declared.tables.insert(new.clone(), table);
        let mut local = recorded.clone();
        *local.tables.values_mut().next().unwrap() = new.clone();
        local.columns.clear();
        local
            .columns
            .insert(Uid::generate(UidKind::Column), new.column("c"));
        assert_eq!(
            judged(&declared, &local, &base, &recorded).unwrap_err(),
            vec![Blocker::IdentityReplaced {
                kind: UidKind::Column,
                name: "column app.u.c".into(),
                persisted: true
            }]
        );
    }
}

/// The retirement of an exclusion constraint (DEC-2448.4): a blocker where the
/// baseline holds one the declarations no longer do, and a record that keeps
/// the definition the baseline held.
#[cfg(test)]
mod drop_exclusion_tests {
    use super::*;
    use pbps_model::{Column, Table};

    fn context() -> Context {
        Context {
            operator: "operator".into(),
            today: "2026-11-15".into(),
        }
    }

    fn exclusion(operator: &str) -> pbps_model::ExclusionConstraint {
        pbps_model::ExclusionConstraint {
            method: pbps_model::IndexMethod::Gist,
            keys: vec![pbps_model::ExclusionKey {
                key: pbps_model::IndexColumn {
                    key: pbps_model::IndexKey::Expression("int4range(a, b)".into()),
                    descending: false,
                    opclass: None,
                    collation: None,
                    opclass_parameters: Default::default(),
                },
                operator: pbps_model::OperatorRef::symbol(operator).unwrap(),
            }],
            include: Vec::new(),
            filter: None,
            storage_parameters: Default::default(),
            timing: pbps_model::ExclusionTiming::Immediate,
        }
    }

    fn world(table: &str, constraints: &[(&str, &str)]) -> Schema {
        let mut t = Table::default();
        for column in ["a", "b"] {
            t.columns
                .insert(column.into(), Column::new("int".parse().unwrap()));
        }
        for (name, operator) in constraints {
            t.exclude.insert((*name).into(), exclusion(operator));
        }
        let mut schema = Schema::default();
        schema.tables.insert(table.parse().unwrap(), t);
        schema
    }

    fn drop_intent(table: &str, name: &str) -> Intent {
        Intent::DropExclusion {
            table: table.parse().unwrap(),
            name: name.into(),
            reason: "the service enforces it".parse().unwrap(),
        }
    }

    fn resolved(
        base: &Schema,
        base_ids: &IdsFile,
        declared: &Schema,
        ids: &IdsFile,
        intents: &[Intent],
    ) -> Result<Resolution, Vec<Blocker>> {
        resolve_with_baseline(
            declared,
            ids,
            intents,
            0,
            crate::Side {
                schema: base,
                ids: base_ids,
            },
            &context(),
        )
    }

    /// The record keeps the declaration's spelling, and the engine stores another
    /// (`'[)'` reads back as `'[)'::text`): judged against the read-back the
    /// right record is refused, judged against the baseline the differ compares
    /// (the declared text laid over the read-back) it is admitted, and another
    /// definition is refused either way.
    #[test]
    fn a_retirement_recorded_in_the_declared_spelling_is_judged_against_the_declared_baseline() {
        let table: TableName = "app.booking".parse().unwrap();
        let spelled = |key: &str, filter: &str| {
            let mut schema = world("app.booking", &[("no_overlap", "&&")]);
            let held = schema.tables.get_mut(&table).unwrap();
            let x = held.exclude.get_mut("no_overlap").unwrap();
            x.keys[0].key.key = pbps_model::IndexKey::Expression(key.into());
            x.filter = Some(filter.into());
            schema
        };
        let declared_base = spelled("int4range(a, b, '[)')", "a > 0 AND b = 'x'");
        let read_back = spelled(
            "int4range(a, b, '[)'::text)",
            "((a > 0) AND (b = 'x'::text))",
        );
        assert_ne!(declared_base, read_back);
        let overlaid = pbps_model::Declared::from_schema(&declared_base).overlay(&read_back);
        assert_eq!(overlaid, declared_base);
        let declared = world("app.booking", &[]);
        let ids = resolve(&read_back, &IdsFile::default(), &[], &context())
            .unwrap()
            .ids;
        // `drop-exclusion` reads the Git declarations, which are spelled as declared.
        let intent = [drop_intent("app.booking", "no_overlap")];
        let retired = resolved(&declared_base, &ids, &declared, &ids, &intent)
            .unwrap()
            .ids;
        let needs = vec![Blocker::DropExclusionNeedsReason {
            table: table.clone(),
            name: "no_overlap".into(),
        }];
        assert_eq!(
            resolved(&read_back, &ids, &declared, &retired, &[]).unwrap_err(),
            needs
        );
        assert!(resolved(&overlaid, &ids, &declared, &retired, &[]).is_ok());
        // Negative: a record of another definition is no authority under either.
        let other_text = spelled("int4range(a, b, '(]')", "a > 0 AND b = 'x'");
        let other = resolved(&other_text, &ids, &declared, &ids, &intent)
            .unwrap()
            .ids;
        assert_eq!(
            resolved(&overlaid, &ids, &declared, &other, &[]).unwrap_err(),
            needs
        );
        // Negative: no record.
        assert_eq!(
            resolved(&overlaid, &ids, &declared, &ids, &[]).unwrap_err(),
            needs
        );
    }

    #[test]
    fn a_dropped_exclusion_is_a_blocker_until_its_definition_is_retired_and_then_converges() {
        let base = world("app.booking", &[("no_overlap", "&&")]);
        let declared = world("app.booking", &[]);
        let ids = resolve(&base, &IdsFile::default(), &[], &context())
            .unwrap()
            .ids;
        let uid = ids
            .table_uid(&"app.booking".parse().unwrap())
            .unwrap()
            .clone();
        // No intent: a blocker naming the table and the constraint.
        assert_eq!(
            resolved(&base, &ids, &declared, &ids, &[]).unwrap_err(),
            vec![Blocker::DropExclusionNeedsReason {
                table: "app.booking".parse().unwrap(),
                name: "no_overlap".into(),
            }]
        );
        // The intent records the baseline's definition under the table's uid.
        let intent = [drop_intent("app.booking", "no_overlap")];
        let done = resolved(&base, &ids, &declared, &ids, &intent).unwrap();
        let record = &done.ids.exclusions[&uid]["no_overlap"];
        assert_eq!(
            record.was,
            base.tables[&"app.booking".parse::<TableName>().unwrap()].exclude["no_overlap"]
                .canonical_text()
        );
        assert_eq!(
            (
                record.reason.as_str(),
                record.operator.as_str(),
                record.dropped_at.as_str()
            ),
            ("the service enforces it", "operator", "2026-11-15")
        );
        // Run again over the file it wrote: the same ids, and no blocker.
        let again = resolved(&base, &ids, &declared, &done.ids, &intent).unwrap();
        assert_eq!(again.ids, done.ids);
        // Once the drop is applied the baseline lacks it, and the command repeated
        // is absorbed by the record that stays.
        let applied = resolved(&declared, &done.ids, &declared, &done.ids, &intent).unwrap();
        assert_eq!(applied.ids, done.ids);
        // Negative: with no record, an intent against a baseline that lacks the
        // constraint is a likely typo, not a silent success.
        let typo = resolved(&declared, &ids, &declared, &ids, &intent).unwrap_err();
        assert!(
            matches!(typo.as_slice(), [Blocker::UnusedIntent { .. }]),
            "{typo:?}"
        );
        // Negative: another constraint's name, and a table that is not declared.
        for wrong in [
            drop_intent("app.booking", "another"),
            drop_intent("app.elsewhere", "no_overlap"),
        ] {
            let said = resolved(&base, &ids, &declared, &ids, &[wrong]).unwrap_err();
            assert!(
                said.iter()
                    .any(|b| matches!(b, Blocker::UnusedIntent { .. })),
                "{said:?}"
            );
        }
    }

    #[test]
    fn a_retirement_follows_its_table_through_a_rename_and_goes_with_a_drop_of_it() {
        let base = world("app.booking", &[("no_overlap", "&&")]);
        let ids = resolve(&base, &IdsFile::default(), &[], &context())
            .unwrap()
            .ids;
        let uid = ids
            .table_uid(&"app.booking".parse().unwrap())
            .unwrap()
            .clone();
        // Renamed in the same revision: the baseline's definition is found by uid.
        let renamed = world("app.reservation", &[]);
        let intents = [
            Intent::RenameTable {
                from: "app.booking".parse().unwrap(),
                to: "app.reservation".parse().unwrap(),
            },
            drop_intent("app.reservation", "no_overlap"),
        ];
        let done = resolved(&base, &ids, &renamed, &ids, &intents).unwrap();
        assert!(done.ids.exclusions[&uid].contains_key("no_overlap"));
        assert_eq!(
            done.ids.table_uid(&"app.reservation".parse().unwrap()),
            Some(&uid)
        );
        // The table's own drop takes its retirements with it.
        let mut recorded = done.ids.clone();
        recorded.exclusions.entry(uid.clone()).or_default();
        let gone = Schema::default();
        let dropped = resolve(
            &gone,
            &recorded,
            &[Intent::DropTable {
                table: "app.reservation".parse().unwrap(),
                reason: "retired".parse().unwrap(),
            }],
            &context(),
        )
        .unwrap();
        assert!(dropped.ids.exclusions.is_empty());
        dropped.ids.validated().unwrap();
    }

    #[test]
    fn the_removal_inventory_names_a_constraint_only_on_a_table_that_stays() {
        use removals::{Removal, inventory};
        let base = world("app.booking", &[("kept", "&&"), ("dropped", "&&")]);
        let ids = resolve(&base, &IdsFile::default(), &[], &context())
            .unwrap()
            .ids;
        let side = crate::Side {
            schema: &base,
            ids: &ids,
        };
        let declared = world("app.booking", &[("kept", "&&")]);
        let found = inventory(side, &ids, &declared, &[]);
        assert!(
            matches!(found.as_slice(), [Removal::Exclusion { name, .. }] if name.raw() == "dropped"),
            "{found:?}"
        );
        assert_eq!(
            found[0].to_string(),
            "exclusion constraint dropped on app.booking"
        );
        // Negative: the same declaration is nothing, and a table that goes is the
        // table's own removal, not its constraints'.
        assert!(inventory(side, &ids, &base, &[]).is_empty());
        let gone = inventory(side, &IdsFile::default(), &Schema::default(), &[]);
        assert!(
            gone.iter().all(|r| !matches!(r, Removal::Exclusion { .. })),
            "{gone:?}"
        );
    }
}

/// A text search object keeps its uid across a rename only on a recorded intent, built from the
/// same claim helpers a type's rename uses (DEC-2728.5). Each property has its negative beside it.
#[cfg(test)]
mod search_rename_tests {
    use super::*;
    use pbps_model::{SearchKind, SearchObject, SearchRef};

    fn context() -> Context {
        Context {
            operator: "operator".into(),
            today: "2026-11-21".into(),
        }
    }

    fn name(text: &str) -> SearchRef {
        text.parse().unwrap()
    }

    fn object(reference: &SearchRef) -> SearchObject {
        match reference.kind {
            SearchKind::Dictionary => SearchObject::Dictionary {
                template: "pg_catalog.simple".parse().unwrap(),
                options: Default::default(),
            },
            SearchKind::Config => SearchObject::Config {
                parser: "pg_catalog.default".parse().unwrap(),
                mappings: Default::default(),
            },
        }
    }

    fn declared(names: &[&str]) -> Schema {
        let mut schema = Schema::default();
        for text in names {
            let reference = name(text);
            schema.search.insert(reference.clone(), object(&reference));
        }
        schema
    }

    /// The ids file after one resolution of `names`, so each holds a uid.
    fn recorded(names: &[&str]) -> IdsFile {
        resolve(&declared(names), &IdsFile::default(), &[], &context())
            .unwrap()
            .ids
    }

    fn rename(from: &str, to: &str) -> Intent {
        Intent::RenameSearch {
            from: name(from),
            to: name(to),
        }
    }

    fn uid_of(ids: &IdsFile, text: &str) -> Uid {
        ids.search_uid(&name(text)).unwrap().clone()
    }

    #[test]
    fn a_rename_intent_keeps_the_uid_under_the_new_name() {
        let ids = recorded(&["dictionary app.old"]);
        let uid = uid_of(&ids, "dictionary app.old");
        let resolution = resolve(
            &declared(&["dictionary app.new"]),
            &ids,
            &[rename("dictionary app.old", "dictionary app.new")],
            &context(),
        )
        .unwrap();
        assert_eq!(uid_of(&resolution.ids, "dictionary app.new"), uid);
        assert!(
            resolution
                .ids
                .search_uid(&name("dictionary app.old"))
                .is_none()
        );
        assert_eq!(
            resolution.renamed_search,
            [(uid, name("dictionary app.old"), name("dictionary app.new"))]
        );
        assert!(resolution.dropped_search.is_empty() && resolution.ids.tombstones.is_empty());

        // Negative: with no intent the new name is a new object under a fresh uid.
        let fresh = resolve(&declared(&["dictionary app.new"]), &ids, &[], &context()).unwrap();
        assert_ne!(
            uid_of(&fresh.ids, "dictionary app.new"),
            uid_of(&ids, "dictionary app.old")
        );
        assert!(fresh.renamed_search.is_empty());
    }

    #[test]
    fn a_rename_onto_an_occupied_name_is_refused_by_name_and_a_chain_is_the_same_refusal() {
        // `b` stands and is still declared, so `a -> b` cannot match: a chain `a -> b -> c`
        // in one plan reads exactly so.
        let ids = recorded(&["dictionary app.a", "dictionary app.b"]);
        let refused = resolve(
            &declared(&["dictionary app.b", "dictionary app.c"]),
            &ids,
            &[
                rename("dictionary app.a", "dictionary app.b"),
                rename("dictionary app.b", "dictionary app.c"),
            ],
            &context(),
        )
        .unwrap_err();
        assert!(
            refused.iter().any(|blocker| matches!(
                blocker,
                Blocker::RenameTargetExists { target } if target == "dictionary app.b"
            )),
            "{refused:?}"
        );
        // Negative: the same rename into a free name is no refusal.
        resolve(
            &declared(&["dictionary app.c", "dictionary app.b"]),
            &ids,
            &[rename("dictionary app.a", "dictionary app.c")],
            &context(),
        )
        .unwrap();
    }

    #[test]
    fn a_rename_across_kinds_is_no_rename_and_is_reported_as_an_unused_intent() {
        let ids = recorded(&["config app.old"]);
        let across = rename("config app.old", "dictionary app.new");
        let refused = resolve(
            &declared(&["dictionary app.new"]),
            &ids,
            std::slice::from_ref(&across),
            &context(),
        )
        .unwrap_err();
        assert!(
            refused.contains(&Blocker::UnusedIntent { intent: across }),
            "{refused:?}"
        );
        // Negative: the same pair of one kind resolves.
        resolve(
            &declared(&["config app.new"]),
            &ids,
            &[rename("config app.old", "config app.new")],
            &context(),
        )
        .unwrap();
    }

    /// A saved plan's search rename must move the object its uid names in the recorded
    /// identities (DEC-2728.5). Negatives: the uid at the old name binds, and so does the uid
    /// already at the new name, as a staged apply resumed past the rename has it.
    #[test]
    fn a_search_rename_whose_source_is_not_its_recorded_identity_is_refused() {
        let ids = recorded(&["dictionary app.old", "dictionary app.other"]);
        let uid = uid_of(&ids, "dictionary app.old");
        let plan = |from: &str| ChangeSet {
            changes: vec![pbps_model::PlannedChange::new(Change::Search(
                SearchChange::RenameSearch {
                    uid: uid.clone(),
                    from: name(from),
                    to: name("dictionary app.new"),
                    definition: Box::new(object(&name("dictionary app.new"))),
                },
            ))],
        };
        assert!(search_renames_bound(&plan("dictionary app.old"), &ids).is_ok());
        let error = search_renames_bound(&plan("dictionary app.other"), &ids).unwrap_err();
        assert!(error.contains("app.other"), "{error}");
        assert!(search_renames_bound(&plan("dictionary app.stranger"), &ids).is_err());
        assert!(search_renames_bound(&plan("dictionary app.old"), &IdsFile::default()).is_err());
        let mut resumed = ids.clone();
        resumed
            .search
            .insert(uid.clone(), name("dictionary app.new"));
        assert!(search_renames_bound(&plan("dictionary app.old"), &resumed).is_ok());
    }

    /// A rename across schemas is no rename either: `RENAME TO` keeps the schema (DEC-2728.5),
    /// so the identity must not record a move no plan can run. Negative: the same names in one
    /// schema resolve and move the identity.
    #[test]
    fn a_rename_across_schemas_records_no_identity_and_is_reported_as_an_unused_intent() {
        let ids = recorded(&["dictionary app.old"]);
        let across = rename("dictionary app.old", "dictionary other.new");
        let refused = resolve(
            &declared(&["dictionary other.new"]),
            &ids,
            std::slice::from_ref(&across),
            &context(),
        )
        .unwrap_err();
        assert!(
            refused.contains(&Blocker::UnusedIntent { intent: across }),
            "{refused:?}"
        );
        let resolved = resolve(
            &declared(&["dictionary app.new"]),
            &ids,
            &[rename("dictionary app.old", "dictionary app.new")],
            &context(),
        )
        .unwrap();
        assert_eq!(
            uid_of(&resolved.ids, "dictionary app.new"),
            uid_of(&ids, "dictionary app.old")
        );
    }

    #[test]
    fn a_rename_whose_source_is_still_declared_matches_nothing() {
        let ids = recorded(&["dictionary app.old"]);
        let stale = rename("dictionary app.old", "dictionary app.new");
        let refused = resolve(
            &declared(&["dictionary app.old", "dictionary app.new"]),
            &ids,
            std::slice::from_ref(&stale),
            &context(),
        )
        .unwrap_err();
        assert_eq!(refused, [Blocker::UnusedIntent { intent: stale }]);
    }

    #[test]
    fn two_renames_that_claim_one_name_are_a_conflict_not_a_choice() {
        let ids = recorded(&["dictionary app.a", "dictionary app.b"]);
        let refused = resolve(
            &declared(&["dictionary app.c"]),
            &ids,
            &[
                rename("dictionary app.a", "dictionary app.c"),
                rename("dictionary app.b", "dictionary app.c"),
            ],
            &context(),
        )
        .unwrap_err();
        assert!(
            refused.iter().any(|blocker| matches!(
                blocker,
                Blocker::ConflictingRenameIntents {
                    side: RenameSide::Target,
                    ..
                }
            )),
            "{refused:?}"
        );
    }

    /// An annotation of a rename already recorded is redundant and is not an unused intent (so
    /// `fmt` can strip it); one that has not happened is not absorbed. A source the declarations
    /// ask for again is not one a rename is waiting to leave (DEC-2728.5).
    #[test]
    fn a_recorded_rename_is_absorbed_and_a_pending_one_is_not() {
        let after = recorded(&["dictionary app.new"]);
        let intent = rename("dictionary app.old", "dictionary app.new");
        let redone = declared(&["dictionary app.new"]);
        assert!(intent_is_absorbed(
            &intent,
            &after,
            RenameSource::of(&intent, &redone)
        ));
        // Resolving the standing annotation again is no refusal.
        resolve_with_annotations(
            &redone,
            &after,
            std::slice::from_ref(&intent),
            1,
            &context(),
        )
        .unwrap();
        // Negative: before the rename ran, the target is unknown to the ids.
        let before = recorded(&["dictionary app.old"]);
        assert!(!intent_is_absorbed(
            &intent,
            &before,
            RenameSource::of(&intent, &redone)
        ));
        // The old name taken again by a new object is a redeclared source, not a pending rename.
        let reused = declared(&["dictionary app.old", "dictionary app.new"]);
        let both = recorded(&["dictionary app.old", "dictionary app.new"]);
        // Negative: both names recorded but only the new one declared is a rename still waiting
        // to vacate the old name.
        assert!(!intent_is_absorbed(
            &intent,
            &both,
            RenameSource::of(&intent, &redone)
        ));
        assert_eq!(RenameSource::of(&intent, &reused), RenameSource::Redeclared);
        assert!(intent_is_absorbed(
            &intent,
            &both,
            RenameSource::of(&intent, &reused)
        ));
        assert_eq!(RenameSource::of(&intent, &redone), RenameSource::Vacated);
    }

    /// A rename annotation across schemas or kinds is never absorbed, even when its target is
    /// already recorded: no such rename can have run (DEC-2728.5), so it reaches the
    /// unused-intent sweep rather than being stripped by `fmt`. Negative: the same recorded
    /// target with a source in its own schema and kind is absorbed.
    #[test]
    fn a_rename_across_schemas_or_kinds_is_never_absorbed() {
        let after = recorded(&["dictionary other.new", "config app.new"]);
        let redone = declared(&["dictionary other.new", "config app.new"]);
        for intent in [
            rename("dictionary app.old", "dictionary other.new"),
            rename("dictionary app.old", "config app.new"),
        ] {
            assert!(
                !intent_is_absorbed(&intent, &after, RenameSource::of(&intent, &redone)),
                "{intent:?}"
            );
            let refused = resolve_with_annotations(
                &redone,
                &after,
                std::slice::from_ref(&intent),
                1,
                &context(),
            )
            .unwrap_err();
            assert!(
                refused.contains(&Blocker::UnusedIntent { intent }),
                "{refused:?}"
            );
        }
        let within = rename("dictionary other.old", "dictionary other.new");
        assert!(intent_is_absorbed(
            &within,
            &after,
            RenameSource::of(&within, &redone)
        ));
    }

    /// A pending rename is not a removal, so it raises no `DropSearchNeedsReason`; the same
    /// object with no rename and no declaration is one (DEC-2728.5).
    #[test]
    fn a_pending_rename_is_not_a_removal_and_a_missing_object_is_one() {
        use removals::{Removal, inventory};
        let base = declared(&["dictionary app.old"]);
        let ids = recorded(&["dictionary app.old"]);
        let side = crate::Side {
            schema: &base,
            ids: &ids,
        };
        let desired = declared(&["dictionary app.new"]);
        let intent = rename("dictionary app.old", "dictionary app.new");
        assert!(inventory(side, &ids, &desired, std::slice::from_ref(&intent)).is_empty());
        let found = inventory(side, &ids, &desired, &[]);
        assert!(
            matches!(found.as_slice(), [Removal::Search { name, .. }] if *name == self::name("dictionary app.old")),
            "{found:?}"
        );
        // A source the declarations hold again is no pending rename: the new name does not take
        // the old object's place and the old name stays declared.
        assert!(inventory(side, &ids, &base, &[intent]).is_empty());
    }
}
