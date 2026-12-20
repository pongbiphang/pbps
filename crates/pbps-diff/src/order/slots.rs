//! Name slots beside the effects (#1776 slices S1b-ii and S4, DEC-1964.2,
//! DEC-1957.1).
//!
//! `pbps_model::operation::names` says which names each step claims and
//! releases; `pbps_dialect::slots` says which namespace holds each and whether
//! two spellings are one name. This module reads the two three ways:
//!
//! - [`edges`]: release before claim, where the evidence names the holder a
//!   claim replaces. A name's first holder is one that only gives it up; its
//!   last is one that only takes it. Between them, an object that takes the
//!   name and gives it up again has no place the evidence fixes, and no edge:
//!   proposing one is a search's, never position's. A catalog occupant the
//!   plan takes away at one step is a first holder too ([`carried`]), and a
//!   move passing through a name holds it between its statements. The edges
//!   are `Identity` edges a schedule settles ([`schedule`], [`handovers`]);
//!   a connected PostgreSQL plan orders its carried moves by them.
//! - [`verify`]: a replay of the order given, refusing a claim on a name
//!   another object still holds.
//! - the statement-level check inside it: a rename that passes through an
//!   intermediate name (PostgreSQL's `SET SCHEMA` before its `RENAME`, SQL
//!   Server's `TRANSFER` before its `sp_rename`) claims that name at that
//!   statement, from the operation's lowering.
//!
//! A cycle of handovers, a swap, never reaches here as an order: the differ
//! refuses it (`ColumnRenameCycle`, DEC-541.1; `TableRenameCycle`, #1966).

use std::collections::{BTreeMap, BTreeSet};

use pbps_dialect::Dialect;
use pbps_dialect::slots::{
    CatalogFacts, NamespaceClass, Same, SlotKey, baseline_names, names, same, slots as slots_of,
};
use pbps_model::ColumnChange;
use pbps_model::PartitionChange;
use pbps_model::TableChange;
use pbps_model::TypeChange;
use pbps_model::operation::{
    ObjectKey, Operation, OperationId, OwnerError, Owners, Snapshot, base_table_named,
};
use pbps_model::{Change, ColumnName, TableName};

/// One step's slots: what it claims and releases, each with its holder.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SlotEffects {
    /// Holder-qualified input requirements, interpreted by edges AND replay.
    pub reads: Vec<(SlotKey, ObjectKey)>,
    pub claims: Vec<(SlotKey, ObjectKey)>,
    pub releases: Vec<(SlotKey, ObjectKey)>,
    /// A partition's arrival inherits these names from a standing module.
    /// Its arrival does not make that module an independent new holder.
    pub inherited: Vec<(SlotKey, ObjectKey)>,
    /// The names its statements pass through, which no other operation sees.
    pub intermediate: Vec<SlotKey>,
}

/// The steps whose names or intermediate names could not be read.
#[derive(Debug)]
pub struct SlotUnread<'a> {
    /// Name lookups that failed, paired with their operation IDs.
    pub unowned: &'a [(OperationId, OwnerError)],
    /// Steps whose lowering could not supply intermediate names.
    pub unlowered: &'a [OperationId],
}

pub use analysis::{Slots, with_catalog_parts};

mod analysis {
    use super::{
        BTreeMap, Dialect, ObjectKey, OperationId, OwnerError, Owners, SlotEffects, SlotKey,
        SlotUnread, Snapshot, add_catalog_parts,
    };
    use crate::order::catalog::graph::{Catalog, Root};

    /// Every step's slots and the unread steps (DEC-2993.8).
    ///
    /// A reader must account for unread steps before using the rows.
    ///
    /// ```compile_fail
    /// fn read_steps(analysis: pbps_diff::order::slots::Slots) {
    ///     let _ = analysis.effects;
    /// }
    /// ```
    #[derive(Debug, Clone, Default)]
    pub struct Slots {
        /// Actual catalog names promoted to their typed action owner for graph AND replay.
        pub catalog_owned: BTreeMap<SlotKey, ObjectKey>,
        effects: Vec<SlotEffects>,
        unowned: Vec<(OperationId, OwnerError)>,
        unlowered: Vec<OperationId>,
    }

    impl Slots {
        pub(super) fn new(
            effects: Vec<SlotEffects>,
            unowned: Vec<(OperationId, OwnerError)>,
            unlowered: Vec<OperationId>,
        ) -> Self {
            Self {
                catalog_owned: BTreeMap::new(),
                effects,
                unowned,
                unlowered,
            }
        }

        /// Every step's slots, or both lists of unread steps.
        pub fn effects(&self) -> Result<&[SlotEffects], SlotUnread<'_>> {
            let (rows, unread) = self.effects_with_unread();
            if unread.unowned.is_empty() && unread.unlowered.is_empty() {
                Ok(rows)
            } else {
                Err(unread)
            }
        }

        /// Position-aligned slots together with both lists of unread steps.
        /// Each row contains the names the analysis could read for that step.
        pub fn effects_with_unread(&self) -> (&[SlotEffects], SlotUnread<'_>) {
            (
                &self.effects,
                SlotUnread {
                    unowned: &self.unowned,
                    unlowered: &self.unlowered,
                },
            )
        }

        /// Replace the rows while keeping the catalog evidence and unread steps.
        pub fn with_effects(mut self, effects: Vec<SlotEffects>) -> Self {
            self.effects = effects;
            self
        }
    }

    /// Describe exact owned names for the shared edge builder and replay.
    pub fn with_catalog_parts(
        mut slots: Slots,
        catalog: &Catalog,
        root: &Root,
        owners: &dyn Owners,
        before: Snapshot<'_>,
        dialect: &(impl Dialect + ?Sized),
    ) -> Result<Slots, String> {
        add_catalog_parts(
            &mut slots.catalog_owned,
            &mut slots.effects,
            catalog,
            root,
            owners,
            before,
            dialect,
        )?;
        Ok(slots)
    }
}

/// Reads every step's names through the dialect's namespaces.
pub fn analyse(
    operations: &[Operation],
    owners: &dyn Owners,
    before: Snapshot<'_>,
    dialect: &(impl Dialect + ?Sized),
) -> Slots {
    let mut rows = Vec::new();
    let mut unowned = Vec::new();
    let mut unlowered = Vec::new();
    for op in operations {
        let mut fx = SlotEffects::default();
        match names(dialect, op, owners, before, operations) {
            Ok(n) => {
                fx.reads = n
                    .reads
                    .iter()
                    .flat_map(|r| {
                        slots_of(dialect, &r.address)
                            .into_iter()
                            .map(|s| (s, r.holder.clone()))
                    })
                    .collect();
                fx.claims = n
                    .claims
                    .iter()
                    .flat_map(|c| {
                        slots_of(dialect, &c.address)
                            .into_iter()
                            .map(|s| (s, c.holder.clone()))
                    })
                    .collect();
                fx.releases = n
                    .releases
                    .iter()
                    .flat_map(|r| {
                        slots_of(dialect, &r.address)
                            .into_iter()
                            .map(|s| (s, r.holder.clone()))
                    })
                    .collect();
                // A part that stays in its table's own namespace through a
                // move is released and claimed in one slot by one holder:
                // nothing changes hands.
                let kept: Vec<(SlotKey, ObjectKey)> = fx
                    .claims
                    .iter()
                    .filter(|c| fx.releases.contains(c))
                    .cloned()
                    .collect();
                fx.claims.retain(|c| !kept.contains(c));
                fx.releases.retain(|r| !kept.contains(r));
                if matches!(
                    op.change(),
                    Change::Table(TableChange::CreateTable { .. })
                        | Change::Partition(PartitionChange::AttachPartition { .. })
                ) {
                    fx.inherited = fx
                        .claims
                        .iter()
                        .filter(|(_, h)| matches!(h, ObjectKey::Module(_)))
                        .cloned()
                        .collect();
                }
            }
            Err(error) => unowned.push((op.id(), error)),
        }
        // A rename passes through another name in two cases: a move between
        // schemas, and a rename to a name that differs only in ASCII case,
        // which an engine that folds case cannot do in one statement (SQLite).
        // Not asked of every rename: a dialect that cannot lower a plain
        // rename would report it unlowered, though it passes through nothing.
        if let Change::Table(TableChange::RenameTable { from, to, .. }) = op.change()
            && (from.schema != to.schema || from.name.eq_ignore_ascii_case(&to.name))
        {
            match dialect.intermediate_tables(op.change(), op.planned().strategy) {
                Ok(lowered) => {
                    fx.intermediate = lowered
                        .into_iter()
                        .flat_map(|t| table_slots(dialect, &t))
                        .collect();
                }
                Err(_) => unlowered.push(op.id()),
            }
        }
        if let Change::Type(TypeChange::RenameType { from, to, .. }) = op.change()
            && from.schema() != to.schema()
        {
            match dialect.intermediate_types(op.change(), op.planned().strategy) {
                Ok(names) => fx
                    .intermediate
                    .extend(names.into_iter().map(|name| SlotKey {
                        namespace: pbps_dialect::slots::Namespace::Types(name.schema().to_owned()),
                        name: name.name().to_owned(),
                    })),
                Err(_) => unlowered.push(op.id()),
            }
        }
        rows.push(fx);
    }
    // A part the plan drops is gone before its table moves: the move neither
    // carries it out of its schema nor into the new one, its drop releases it
    // (review of #1346, as `rename_order` reads it).
    let dropped: BTreeSet<ObjectKey> = operations
        .iter()
        .zip(&rows)
        .filter(|(op, _)| !matches!(op.change(), Change::Table(TableChange::RenameTable { .. })))
        .flat_map(|(_, fx)| fx.releases.iter().map(|(_, h)| h.clone()))
        .filter(|h| matches!(h, ObjectKey::Part { .. }))
        .collect();
    for (op, fx) in operations.iter().zip(&mut rows) {
        if matches!(op.change(), Change::Table(TableChange::RenameTable { .. })) {
            fx.claims.retain(|(_, h)| !dropped.contains(h));
            fx.releases.retain(|(_, h)| !dropped.contains(h));
        }
    }
    Slots::new(rows, unowned, unlowered)
}

fn add_catalog_parts(
    catalog_owned: &mut BTreeMap<SlotKey, ObjectKey>,
    rows: &mut [SlotEffects],
    catalog: &super::catalog::graph::Catalog,
    root: &super::catalog::graph::Root,
    owners: &dyn Owners,
    before: Snapshot<'_>,
    dialect: &(impl Dialect + ?Sized),
) -> Result<(), String> {
    use super::catalog::{
        Holds, Part,
        graph::{Held, Ownership, Root},
    };
    use pbps_model::operation::{Address, Named, PartKey};
    let closure = catalog.graph.closure(root)?;
    for (id, spelling) in catalog
        .spellings
        .require("index and constraint spellings")?
    {
        if !closure.nodes.contains_key(id) {
            continue;
        }
        // DEC-2298.10: closure has already validated every node/read and owner.
        // OID-allocated engine storage is not an independently reusable part.
        let mut owner = id;
        let mut storage = false;
        while let Held::Owned { by, kind } = &closure.nodes[owner].held {
            storage |= *kind == Ownership::Storage;
            owner = by;
        }
        if storage
            && let Held::Root(Root::Table(uid)) = &closure.nodes[owner].held
            && before
                .ids
                .tables
                .get(uid)
                .is_some_and(|name| before.schema.tables.contains_key(name))
        {
            continue;
        }
        let bad = || format!("{}: unsupported part ownership", spelling.table.shown());
        let Held::Dependent(Holds::TablePart { table, part }) =
            &closure.nodes[&closure.owners[id]].held
        else {
            return Err(bad());
        };
        let part = match part {
            Part::PrimaryKey(_) => PartKey::PrimaryKey,
            Part::Unique(n) => PartKey::Unique(n.clone()),
            Part::ForeignKey(n) => PartKey::ForeignKey(n.clone()),
            Part::Check(n) => PartKey::Check(n.clone()),
            Part::Index(n) => PartKey::Index(n.clone()),
            Part::Exclusion(n) => PartKey::Exclusion(n.clone()),
            Part::Default(_) | Part::Generated(_) | Part::Policy(_) => return Err(bad()),
        };
        // An unreadable name is the models' refusal, with the name in it; a
        // table the baseline does not hold is this function's.
        let holder = base_table_named(owners, before, table)
            .map_err(|e| e.to_string())?
            .ok_or_else(bad)?
            .part(part);
        let scope = base_table_named(owners, before, &spelling.table)
            .map_err(|e| e.to_string())?
            .ok_or_else(bad)?
            .table_key();
        let named = Named {
            holder: holder.clone(),
            address: Address {
                kind: spelling.kind,
                schema: spelling.table.schema.clone(),
                table: Some(scope),
                name: spelling.name.raw().to_owned(),
                signature: None,
            },
        };
        for slot in slots_of(dialect, &named.address) {
            if catalog_owned.get(&slot).is_some_and(|h| h != &holder) {
                return Err(bad());
            }
            catalog_owned.insert(slot.clone(), holder.clone());
            for fx in rows.iter_mut() {
                if fx.releases.iter().any(|(_, h)| h == &holder)
                    && !fx.releases.contains(&(slot.clone(), holder.clone()))
                {
                    fx.releases.push((slot.clone(), holder.clone()));
                }
            }
        }
    }
    // An explicit part retirement leaves no such part for a later container
    // drop to release. Keep graph and replay on this same truthful description.
    let owned: BTreeSet<_> = catalog_owned.values().cloned().collect();
    let claimed: BTreeSet<_> = rows
        .iter()
        .flat_map(|fx| fx.claims.iter().map(|(_, h)| h.clone()))
        .collect();
    let mut separate = BTreeSet::new();
    for fx in rows.iter() {
        let containers: BTreeSet<_> = fx
            .releases
            .iter()
            .filter_map(|(_, h)| {
                if let ObjectKey::Table(t) = h {
                    Some(t)
                } else {
                    None
                }
            })
            .collect();
        separate.extend(fx.releases.iter().filter_map(|(_, h)| {
            if let ObjectKey::Part { table, .. } = h {
                (owned.contains(h) && !claimed.contains(h) && !containers.contains(table))
                    .then_some(h.clone())
            } else {
                None
            }
        }));
    }
    for fx in rows {
        let containers: BTreeSet<_> = fx
            .releases
            .iter()
            .filter_map(|(_, h)| {
                if let ObjectKey::Table(t) = h {
                    Some(t.clone())
                } else {
                    None
                }
            })
            .collect();
        fx.releases.retain(|(_, h)| {
            !matches!(h, ObjectKey::Part { table, .. }
            if separate.contains(h) && containers.contains(table))
        });
    }
    Ok(())
}

/// Names unavailable at a construction boundary. Unknown reads cannot mean vacant.
pub fn unavailable_names(
    slots: &Slots,
    facts: &super::catalog::graph::Fact<CatalogFacts>,
    namespaces: &[pbps_dialect::slots::Namespace],
    released: &BTreeSet<ObjectKey>,
) -> Result<BTreeSet<String>, String> {
    let facts = facts.require("name-slot occupancy")?;
    // An unread owner supplies no claim and proves no release for this check.
    let (rows, _unread) = slots.effects_with_unread();
    let mut out = BTreeSet::new();
    for occupant in &facts.occupants {
        let freed = slots.catalog_owned.get(&occupant.slot).is_some_and(|h| {
            released.contains(h)
                && rows
                    .iter()
                    .any(|fx| fx.releases.contains(&(occupant.slot.clone(), h.clone())))
        });
        if namespaces.contains(&occupant.slot.namespace) && !freed {
            out.insert(occupant.slot.name.clone());
        }
    }
    out.extend(
        rows.iter()
            .flat_map(|fx| &fx.claims)
            .filter(|(s, _)| namespaces.contains(&s.namespace))
            .map(|(s, _)| s.name.clone()),
    );
    Ok(out)
}

fn table_slots(dialect: &(impl Dialect + ?Sized), table: &TableName) -> Vec<SlotKey> {
    // PostgreSQL tables also hold their row-type name during a schema move.
    slots_of(
        dialect,
        &pbps_model::operation::Address {
            kind: pbps_model::operation::NameKind::Table,
            schema: table.schema.clone(),
            table: None,
            name: table.name.clone(),
            signature: None,
        },
    )
}

/// An edge a name's handover implies: `before` gives the name up, `after`
/// takes it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct SlotEdge {
    pub before: usize,
    pub after: usize,
    pub slot: SlotKey,
    /// Whether a catalog occupant is the holder that gives the name up or
    /// takes it, so the edge is the catalog's evidence, not the plan's.
    pub catalog: bool,
}

/// What one catalog occupant does in the plan: the one step that takes it
/// away from its name, and the name it lands on where that step moves its
/// table to another schema (#1957, DEC-1957.1).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Carried {
    /// Its position in the facts' occupants.
    pub occupant: usize,
    pub slot: SlotKey,
    pub step: usize,
    pub lands: Option<SlotKey>,
}

/// The catalog's occupants as holders, for [`edges`]: each one the plan
/// takes away at exactly one step. An occupant no step takes away holds its
/// name whatever the order, which the replay reports. A step that drops or
/// moves its table, or drops its column, takes it away for certain; one
/// that only changes its column may (`leaves`). With no certain step, one
/// that several steps may take away, a column's default given another
/// default and then renamed, has no step the evidence fixes, and no edge:
/// which one really frees it is the engine's walk to say. Occupants at a name a
/// baseline object holds are that object, tracked by its own claims and
/// releases, as in [`verify`].
pub fn carried(
    operations: &[Operation],
    facts: &CatalogFacts,
    owners: &dyn Owners,
    before: Snapshot<'_>,
    dialect: &(impl Dialect + ?Sized),
) -> Result<Vec<Carried>, OwnerError> {
    let declared: BTreeSet<SlotKey> = baseline_names(dialect, owners, before)?
        .into_iter()
        .flat_map(|named| slots_of(dialect, &named.address))
        .collect();
    let actions = operations
        .iter()
        .map(|op| catalog_action(op, owners))
        .collect::<Result<Vec<_>, _>>()?;
    let mut out = Vec::new();
    for (k, o) in facts.occupants.iter().enumerate() {
        if declared.contains(&o.slot) {
            continue;
        }
        let table = match &o.owner {
            Some(t) => base_table_named(owners, before, t)?,
            None => None,
        };
        let column = match (&table, &o.column) {
            (Some(t), Some(c)) => t.column(owners, c.raw())?.map(|key| (key, c.clone())),
            _ => None,
        };
        let who = Occupier::Catalog {
            kind: o.kind.clone(),
            owner: table.map(|t| t.table_key()),
            column,
        };
        // A step that moves or drops the occupant's table, or drops its
        // column, takes it away on every engine. The other column changes
        // `leaves` reads as freeing it may not: a column rename keeps a
        // PostgreSQL sequence's name (review of #2119). A table has at most
        // one move or drop, and a column one drop, so the step that frees
        // the occupant's own name is decided by kind, not by position: its
        // table's move, which carries it out of the schema whatever its
        // column does after; else its table's drop; else its column's drop;
        // else the one step that may. A column dropped before the move frees
        // the name earlier still, so the edge holds the claim longer than it
        // must, and never too short.
        let possible: Vec<usize> = actions
            .iter()
            .enumerate()
            .filter(|(_, action)| {
                action.as_ref().is_some_and(|action| {
                    frees(action, &o.slot, &who, Some(facts)) || moves(action, &who).is_some()
                })
            })
            .map(|(i, _)| i)
            .collect();
        let ranked: [&dyn Fn(usize) -> bool; 3] = [
            &|i| {
                actions[i]
                    .as_ref()
                    .is_some_and(|action| moves(action, &who).is_some())
            },
            &|i| {
                matches!(
                    operations[i].change(),
                    Change::Table(TableChange::DropTable { .. })
                )
            },
            &|i| {
                matches!(
                    operations[i].change(),
                    Change::Column(ColumnChange::DropColumn { .. })
                )
            },
        ];
        let steps: Vec<usize> = ranked
            .iter()
            .map(|kind| possible.iter().copied().filter(|&i| kind(i)).collect())
            .find(|steps: &Vec<usize>| !steps.is_empty())
            .unwrap_or_else(|| possible.clone());
        let [step] = steps[..] else { continue };
        // As in the replay, an occupant the step takes out of its schema
        // does not land anywhere: a default renamed with its table's move.
        let lands = if let Some(action) = &actions[step]
            && let Some(to_schema) = moves(action, &who)
            && !frees(action, &o.slot, &who, Some(facts))
        {
            let mut landed = o.slot.clone();
            if let pbps_dialect::slots::Namespace::Relations(schema) = &mut landed.namespace {
                to_schema.clone_into(schema);
            }
            Some(landed)
        } else {
            None
        };
        out.push(Carried {
            occupant: k,
            slot: o.slot.clone(),
            step,
            lands,
        });
    }
    Ok(out)
}

/// The slots `a` and `b` are one name in, by the facts at hand: equal slots
/// always, and alike spellings where the catalog says so.
fn groups(
    rows: &[SlotEffects],
    facts: Option<&CatalogFacts>,
    carried: &[Carried],
) -> BTreeMap<SlotKey, SlotKey> {
    // Each slot's representative: itself, or the least slot the catalog
    // reports alike with it.
    // Unread names add no spellings to the groups. Carried names still enter separately.
    let mut all: BTreeSet<&SlotKey> = BTreeSet::new();
    for fx in rows {
        all.extend(fx.reads.iter().map(|(s, _)| s));
        all.extend(fx.claims.iter().map(|(s, _)| s));
        all.extend(fx.releases.iter().map(|(s, _)| s));
    }
    for c in carried {
        all.insert(&c.slot);
        all.extend(&c.lands);
    }
    for fx in rows {
        all.extend(&fx.intermediate);
    }
    let mut rep: BTreeMap<SlotKey, SlotKey> =
        all.iter().map(|s| ((*s).clone(), (*s).clone())).collect();
    if let Some(facts) = facts {
        // Union by the least key, to a fixed point: the alike pairs are few.
        let mut changed = true;
        while changed {
            changed = false;
            for (a, b) in &facts.alike {
                let (Some(ra), Some(rb)) = (rep.get(a).cloned(), rep.get(b).cloned()) else {
                    continue;
                };
                if ra != rb {
                    let least = ra.clone().min(rb.clone());
                    for r in rep.values_mut() {
                        if *r == ra || *r == rb {
                            r.clone_from(&least);
                        }
                    }
                    changed = true;
                }
            }
        }
    }
    rep
}

/// Who holds a name, for the edges: an object of the plan, a catalog
/// occupant by its position in the facts, or a step passing through a name
/// between two of its statements.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Holder<'a> {
    Managed(&'a ObjectKey),
    Catalog(usize),
    Passing(usize),
}

/// Release before claim, where the evidence names whom a claim replaces:
/// the plan's own names, the names a step passes through between its
/// statements, and the catalog's occupants as the first holders of theirs
/// (`carried`, DEC-1957.1).
pub fn edges(slots: &Slots, facts: Option<&CatalogFacts>, carried: &[Carried]) -> Vec<SlotEdge> {
    // An unread name supplies no edge from its row.
    let (rows, _unread) = slots.effects_with_unread();
    handovers_of(rows, &slots.catalog_owned, facts, carried, true)
}

pub(super) fn stated_handovers(slots: &Slots, facts: Option<&CatalogFacts>) -> Vec<SlotEdge> {
    handovers_of(
        slots.effects_with_unread().0,
        &slots.catalog_owned,
        facts,
        &[],
        false,
    )
}

/// [`edges`], with the names steps pass through as holders where `passing`.
fn handovers_of(
    rows: &[SlotEffects],
    catalog_owned: &BTreeMap<SlotKey, ObjectKey>,
    facts: Option<&CatalogFacts>,
    carried: &[Carried],
    passing: bool,
) -> Vec<SlotEdge> {
    // Missing reads, claims and releases supply no handover. Missing intermediate
    // names supply no passing holder.
    let rep = groups(rows, facts, carried);
    // Per name: each holder's claims and releases, by step.
    type Steps = (Vec<usize>, Vec<usize>);
    let mut by_slot: BTreeMap<&SlotKey, BTreeMap<Holder<'_>, Steps>> = BTreeMap::new();
    let released: BTreeSet<_> = rows.iter().flat_map(|fx| &fx.releases).collect();
    for (i, fx) in rows.iter().enumerate() {
        for claimed in &fx.claims {
            let (s, h) = claimed;
            // An inherited clone belongs to its standing parent trigger.
            // Releasing that trigger must precede a competing claim even
            // when the partition would otherwise create the clone first.
            // Replay still sees the actual, operation-local claim below.
            if fx.inherited.contains(claimed) && released.contains(claimed) {
                continue;
            }
            by_slot
                .entry(&rep[s])
                .or_default()
                .entry(Holder::Managed(h))
                .or_default()
                .0
                .push(i);
        }
        for (s, h) in &fx.releases {
            by_slot
                .entry(&rep[s])
                .or_default()
                .entry(Holder::Managed(h))
                .or_default()
                .1
                .push(i);
        }
    }
    // A step that passes through a name takes it and gives it up again: a
    // holder between the name's first and last, which waits for the first
    // and which the last waits for, as a borrower does.
    for (i, fx) in rows.iter().enumerate().filter(|_| passing) {
        for s in &fx.intermediate {
            let steps = by_slot
                .entry(&rep[s])
                .or_default()
                .entry(Holder::Passing(i))
                .or_default();
            steps.0.push(i);
            steps.1.push(i);
        }
    }
    // An occupant holds its name from the start and gives it up at its
    // step; carried to another schema, it takes the name it lands on there.
    for c in carried {
        if catalog_owned.contains_key(&c.slot) {
            continue;
        }
        by_slot
            .entry(&rep[&c.slot])
            .or_default()
            .entry(Holder::Catalog(c.occupant))
            .or_default()
            .1
            .push(c.step);
        if let Some(lands) = &c.lands {
            by_slot
                .entry(&rep[lands])
                .or_default()
                .entry(Holder::Catalog(c.occupant))
                .or_default()
                .0
                .push(c.step);
        }
    }
    let mut out = BTreeSet::new();
    for (reader, fx) in rows.iter().enumerate() {
        for (s, holder) in &fx.reads {
            if let Some(holders) = by_slot.get(&rep[s])
                && let Some((claims, releases)) = holders.get(&Holder::Managed(holder))
            {
                for (before, after) in claims
                    .iter()
                    .map(|&c| (c, reader))
                    .chain(releases.iter().map(|&r| (reader, r)))
                {
                    if before != after {
                        out.insert(SlotEdge {
                            before,
                            after,
                            slot: rep[s].clone(),
                            catalog: false,
                        });
                    }
                }
            }
        }
    }
    for (s, holders) in &by_slot {
        for (holder, (claims, releases)) in holders {
            let others = holders.iter().filter(|(h, _)| *h != holder);
            let catalog = |other: &Holder<'_>| {
                matches!(holder, Holder::Catalog(_)) || matches!(other, Holder::Catalog(_))
            };
            if claims.is_empty() {
                // The name's first holder: every other claim waits for it to
                // give the name up.
                for (other, (their_claims, _)) in others {
                    for &r in releases {
                        for &c in their_claims {
                            if r != c {
                                out.insert(SlotEdge {
                                    before: r,
                                    after: c,
                                    slot: (*s).clone(),
                                    catalog: catalog(other),
                                });
                            }
                        }
                    }
                }
            } else if releases.is_empty() {
                // The name's last holder: it takes the name once every other
                // holder has given it up.
                for (other, (_, their_releases)) in others {
                    for &r in their_releases {
                        for &c in claims {
                            if r != c {
                                out.insert(SlotEdge {
                                    before: r,
                                    after: c,
                                    slot: (*s).clone(),
                                    catalog: catalog(other),
                                });
                            }
                        }
                    }
                }
            }
        }
    }
    out.into_iter().collect()
}

/// The handover edges as a schedule's: a name changing hands is `Identity`
/// (DEC-1956.1), from the plan's names (`Effect`) or a catalog occupant's
/// (`Catalog`).
pub fn schedule(schedule: &mut super::Schedule, edges: &[SlotEdge]) {
    for e in edges {
        let source = if e.catalog {
            super::Source::Catalog
        } else {
            super::Source::Effect
        };
        schedule.edge(
            e.before,
            e.after,
            source,
            pbps_model::resolver::OrderReason::Identity,
        );
    }
}

/// A plan's name handovers as a schedule over its changes, from the plan's
/// names and the catalog's occupants (#1957, DEC-1957.1), for a pass that
/// orders by them. Every other edge of the plan is the caller's to keep: a
/// release build computes no effects, so what the schedule may move is the
/// caller's rule (DEC-1957.2). `Err` where the plan's names cannot be read.
pub fn handovers(
    changes: &[pbps_model::PlannedChange],
    base: crate::Side<'_>,
    desired: crate::Side<'_>,
    dialect: &(impl Dialect + ?Sized),
    facts: &CatalogFacts,
) -> Result<super::Schedule, String> {
    use pbps_model::operation::{Operations, PlanOwners};
    let operations = Operations::of_plan(changes);
    let names =
        pbps_model::plan_names::PlanNames::of(changes, desired.ids).map_err(|e| e.to_string())?;
    let owners = PlanOwners::new(names, base.ids, desired.ids);
    let before = Snapshot {
        schema: base.schema,
        ids: base.ids,
    };
    let ops = operations.as_slice();
    let slots = analyse(ops, &owners, before, dialect);
    let held = carried(ops, facts, &owners, before, dialect).map_err(|e| e.to_string())?;
    let mut out = super::Schedule::new(changes.len());
    schedule(&mut out, &edges(&slots, Some(facts), &held));
    Ok(out)
}

/// A plan's dependencies between its changes, as a schedule: the edges of the
/// effect graph the order check judges the final order by. For a pass that
/// orders by them whole blocks of one table's rebuild (DEC-2950.43). The edges
/// are the order engine's own, so that no pass matches "who needs whose key"
/// again by hand. `Err` where the plan's effects cannot be read, which the final
/// check refuses as well.
pub fn dependencies(
    changes: &[pbps_model::PlannedChange],
    base: crate::Side<'_>,
    desired: crate::Side<'_>,
    dialect: &(impl Dialect + ?Sized),
) -> Result<super::Schedule, String> {
    use pbps_model::operation::{Operations, PlanOwners, Snapshot};
    let operations = Operations::of_plan(changes);
    let names =
        pbps_model::plan_names::PlanNames::of(changes, desired.ids).map_err(|e| e.to_string())?;
    let owners = PlanOwners::new(names, base.ids, desired.ids);
    let (before, after) = (
        Snapshot {
            schema: base.schema,
            ids: base.ids,
        },
        Snapshot {
            schema: desired.schema,
            ids: desired.ids,
        },
    );
    let analysis = super::shadow::analyse(&operations, &owners, before, after, dialect)
        .map_err(|e| e.to_string())?;
    let effects = analysis.effects().map_err(|e| e.error.to_string())?;
    let baseline = super::Baseline::of(before, &owners)
        .map_err(|e| e.to_string())?
        .with_symbolic(analysis.symbolic.clone());
    let graph = super::graph(
        operations.as_slice(),
        effects,
        &baseline,
        &Default::default(),
        super::Checks::ALL,
    );
    Ok(super::Schedule::of_graph(&graph, operations.as_slice()))
}

/// Why the replay refused a claim.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SlotViolation {
    /// An input address does not hold its required identity at this position.
    MissingInput {
        operation: OperationId,
        slot: SlotKey,
        holder: ObjectKey,
    },
    /// A step claims a name another object still holds, and that object
    /// gives it up later in the plan: another order would have it free.
    Held {
        operation: OperationId,
        slot: SlotKey,
        holder: String,
    },
    /// A step claims a name another object holds and the plan never gives
    /// up: no order makes it free. The declarations collide, which is the
    /// loader's to refuse (`check_constraint_names`), not an order's.
    Contested {
        operation: OperationId,
        slot: SlotKey,
        holder: String,
    },
    /// A statement of a step passes through a name another object holds.
    IntermediateHeld {
        operation: OperationId,
        slot: SlotKey,
        holder: String,
    },
    /// An edge the handovers imply runs the other way.
    Edge {
        before: OperationId,
        after: OperationId,
        slot: SlotKey,
    },
}

/// A comparison the replay could not make: the two spellings may be one name
/// under the engine's rule, and no fact says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skipped {
    pub operation: OperationId,
    pub claimed: SlotKey,
    pub held: SlotKey,
}

/// Whether the replay lists the comparisons it could not make.
///
/// Only the debug observer prints them and the rebuild verifier refuses on
/// them. A caller that reads the verdict alone drops them: with no catalog
/// facts and an engine that compares names by a collation, every two names in
/// one namespace are such a comparison, and the list grows with the square of
/// the plan (#3122).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unknowns {
    Listed,
    Dropped,
}

/// Who holds a slot during the replay.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Occupier {
    Managed(ObjectKey),
    /// A catalog occupant, by its kind and the table it belongs to.
    Catalog {
        kind: String,
        owner: Option<ObjectKey>,
        /// The owner's column it belongs to, by the column's key and the
        /// baseline's name.
        column: Option<(ObjectKey, pbps_model::ColumnName)>,
    },
}

impl Occupier {
    fn describe(&self) -> String {
        match self {
            Occupier::Managed(key) => format!("{key:?}"),
            Occupier::Catalog { kind, .. } => format!("an unmanaged {kind}"),
        }
    }
}

/// The names held during the replay, in the order they were taken.
///
/// A claim asks which holders are the name it takes. Where the only way two
/// slots are one name is that they are equal (no catalog facts, and a verdict
/// that drops the comparisons it cannot make), `by_slot` finds them by slot
/// and in the same order a scan of `items` would meet them. Otherwise it is
/// `None` and every question scans, as before: the facts' `alike` pairs are
/// not an equivalence a key could carry (#3557).
struct Held {
    /// A removed holder leaves `None`, so that positions stay valid.
    items: Vec<Option<(SlotKey, Occupier)>>,
    by_slot: Option<BTreeMap<SlotKey, Vec<usize>>>,
}

/// The holders a claim on one slot has to compare with, in the order taken.
enum Candidates<'a> {
    All(std::iter::Flatten<std::slice::Iter<'a, Option<(SlotKey, Occupier)>>>),
    At(
        &'a [Option<(SlotKey, Occupier)>],
        std::slice::Iter<'a, usize>,
    ),
}

impl<'a> Iterator for Candidates<'a> {
    type Item = &'a (SlotKey, Occupier);

    fn next(&mut self) -> Option<Self::Item> {
        match self {
            Candidates::All(all) => all.next(),
            Candidates::At(items, positions) => positions
                .by_ref()
                .find_map(|position| items[*position].as_ref()),
        }
    }
}

impl Held {
    fn new(indexed: bool) -> Self {
        Held {
            items: Vec::new(),
            by_slot: indexed.then(BTreeMap::new),
        }
    }

    fn push(&mut self, slot: SlotKey, who: Occupier) {
        if let Some(by_slot) = &mut self.by_slot {
            #[cfg(test)]
            comparisons::wrote();
            by_slot
                .entry(slot.clone())
                .or_default()
                .push(self.items.len());
        }
        self.items.push(Some((slot, who)));
    }

    /// The holders to compare with `slot`: all of them, or where equality is
    /// the only way to be one name, those at that slot.
    fn candidates(&self, slot: &SlotKey) -> Candidates<'_> {
        match &self.by_slot {
            None => Candidates::All(self.items.iter().flatten()),
            Some(by_slot) => Candidates::At(
                &self.items,
                by_slot.get(slot).map_or([].iter(), |at| at.iter()),
            ),
        }
    }

    /// Remove `who` where it holds a name that is `slot`.
    fn release(&mut self, slot: &SlotKey, who: &Occupier, is_slot: impl Fn(&SlotKey) -> bool) {
        let Some(by_slot) = &mut self.by_slot else {
            for item in &mut self.items {
                if item
                    .as_ref()
                    .is_some_and(|(held, holder)| is_slot(held) && holder == who)
                {
                    *item = None;
                }
            }
            return;
        };
        if let Some(at) = by_slot.get_mut(slot) {
            at.retain(|position| {
                let gone = self.items[*position]
                    .as_ref()
                    .is_some_and(|(_, holder)| holder == who);
                if gone {
                    #[cfg(test)]
                    comparisons::wrote();
                    self.items[*position] = None;
                }
                !gone
            });
        }
    }

    /// Take the holder at `position` out, and its position from its slot's
    /// list: one lookup, and nothing else is touched.
    fn remove(&mut self, position: usize) -> Option<(SlotKey, Occupier)> {
        let taken = self.items[position].take()?;
        if let Some(by_slot) = &mut self.by_slot
            && let Some(at) = by_slot.get_mut(&taken.0)
            && let Ok(found) = at.binary_search(&position)
        {
            #[cfg(test)]
            comparisons::wrote();
            at.remove(found);
        }
        Some(taken)
    }

    /// Keep the holders `keep` answers for, in their order.
    fn retain(&mut self, mut keep: impl FnMut(&SlotKey, &Occupier) -> bool) {
        for position in 0..self.items.len() {
            if self.items[position]
                .as_ref()
                .is_some_and(|(slot, who)| !keep(slot, who))
            {
                self.remove(position);
            }
        }
    }

    /// Take out the holders `pick` answers for, in the order they were taken.
    /// The others keep their places, which is the order a claim names them in.
    fn take_where(&mut self, mut pick: impl FnMut(&Occupier) -> bool) -> Vec<(SlotKey, Occupier)> {
        let mut taken = Vec::new();
        for position in 0..self.items.len() {
            if self.items[position]
                .as_ref()
                .is_some_and(|(_, who)| pick(who))
            {
                taken.extend(self.remove(position));
            }
        }
        taken
    }
}

/// [`same`], counted in tests: the replay's cost is the comparisons it makes.
fn compare(
    dialect: &(impl Dialect + ?Sized),
    facts: Option<&CatalogFacts>,
    a: &SlotKey,
    b: &SlotKey,
) -> Same {
    #[cfg(test)]
    comparisons::count();
    same(dialect, facts, a, b)
}

#[cfg(test)]
pub(super) mod comparisons {
    use std::cell::Cell;

    thread_local! {
        static COUNT: Cell<usize> = const { Cell::new(0) };
    }

    thread_local! {
        static WRITES: Cell<usize> = const { Cell::new(0) };
    }

    thread_local! {
        static MOVES: Cell<usize> = const { Cell::new(0) };
    }

    pub(super) fn moved() {
        MOVES.with(|moves| moves.set(moves.get() + 1));
    }

    /// The steps that moved a table to another schema, on this thread.
    pub(crate) fn moves() -> usize {
        MOVES.with(Cell::get)
    }

    pub(super) fn wrote() {
        WRITES.with(|writes| writes.set(writes.get() + 1));
    }

    /// The positions written into, or taken out of, the slot index on this thread.
    pub(crate) fn writes() -> usize {
        WRITES.with(Cell::get)
    }

    pub(super) fn count() {
        COUNT.with(|count| count.set(count.get() + 1));
    }

    /// The comparisons `verify` has made on this thread.
    pub(crate) fn made() -> usize {
        COUNT.with(Cell::get)
    }
}

/// Replays the order given and refuses a claim on a name still held.
///
/// The names held at the start are those a step gives up before taking them,
/// and the catalog's occupants. A name no step gives up and no fact reports
/// is not tracked: the desired state, which the loader checks, holds it once.
pub fn verify(
    operations: &[Operation],
    slots: &Slots,
    dialect: &(impl Dialect + ?Sized),
    facts: Option<&CatalogFacts>,
    owners: &dyn Owners,
    before: Snapshot<'_>,
    unknowns: Unknowns,
) -> Result<(Vec<SlotViolation>, Vec<Skipped>), OwnerError> {
    // Replay checks the names present in each row. Separate catalog actions
    // still apply to steps with unread names.
    let (rows, _unread) = slots.effects_with_unread();
    let mut violations = Vec::new();
    let mut skipped = Vec::new();
    // Equality is the only way two slots are one name when no fact says
    // otherwise, and an `Unknown` answer is dropped.
    let indexed = facts.is_none() && unknowns == Unknowns::Dropped;
    let mut held = Held::new(indexed);
    // The slots each holder reads, to ask a release only of its own holder's.
    let mut readers: BTreeMap<&ObjectKey, Vec<&SlotKey>> = BTreeMap::new();
    for fx in rows {
        for (rs, rh) in &fx.reads {
            readers.entry(rh).or_default().push(rs);
        }
    }
    // The managed holders already held, to seed a name once.
    let mut managed: BTreeSet<(&SlotKey, &ObjectKey)> = BTreeSet::new();
    // First holders: a step that gives a name up before it takes it held the
    // name at the start.
    let mut seen: BTreeSet<(&SlotKey, &ObjectKey)> = BTreeSet::new();
    for fx in rows {
        for (s, h) in &fx.releases {
            if seen.insert((s, h))
                && !readers.get(h).is_some_and(|read| {
                    read.iter()
                        .any(|rs| compare(dialect, facts, rs, s) != Same::No)
                })
            {
                // Qualified inputs start from actual baseline holders, never
                // from a release encountered first in a misordered fragment.
                managed.insert((s, h));
                held.push(s.clone(), Occupier::Managed(h.clone()));
            }
        }
        for (s, h) in &fx.claims {
            seen.insert((s, h));
        }
    }
    // And what the baseline holds unchanged at a name a step claims, or
    // passes through: a table that stays where a move stops on its way
    // (review of #2052). Only those names are asked: a name nothing claims
    // cannot be refused.
    let wanted: BTreeSet<&SlotKey> = rows
        .iter()
        .flat_map(|fx| {
            fx.claims
                .iter()
                .chain(&fx.reads)
                .map(|(s, _)| s)
                .chain(&fx.intermediate)
        })
        .collect();
    let baseline: Vec<(SlotKey, ObjectKey)> = baseline_names(dialect, owners, before)?
        .into_iter()
        .flat_map(|named| {
            slots_of(dialect, &named.address)
                .into_iter()
                .map(move |s| (s, named.holder.clone()))
        })
        .chain(
            slots
                .catalog_owned
                .iter()
                .map(|(s, h)| (s.clone(), h.clone())),
        )
        .collect();
    // A baseline name may be the claimed one under the engine's comparison
    // and not by its spelling, so the comparison selects it: a name it may
    // be is seeded too, and the claim then records what it cannot tell
    // (review of #2052).
    //
    // Without facts the answer for two different slots depends only on their
    // namespace classes and the engine's rule (`same` is written in terms of
    // the class), so a baseline slot no step names is asked of one wanted slot
    // of its class, through the same comparison.
    let mut wanted_in: BTreeMap<NamespaceClass<'_>, &SlotKey> = BTreeMap::new();
    for w in &wanted {
        wanted_in
            .entry(NamespaceClass::of(&w.namespace))
            .or_insert(w);
    }
    for (s, h) in &baseline {
        let maybe_wanted = if facts.is_none() {
            wanted.contains(s)
                || wanted_in
                    .get(&NamespaceClass::of(&s.namespace))
                    .is_some_and(|w| compare(dialect, facts, w, s) != Same::No)
        } else {
            wanted
                .iter()
                .any(|w| compare(dialect, facts, w, s) != Same::No)
        };
        if maybe_wanted && managed.insert((s, h)) {
            held.push(s.clone(), Occupier::Managed(h.clone()));
        }
    }
    // The catalog's rows for names the baseline's own objects hold are those
    // objects, tracked by their own claims and releases: a trigger, a view,
    // a routine, a table or a part (review of #2052).
    let declared: BTreeSet<&SlotKey> = baseline.iter().map(|(s, _)| s).collect();
    if let Some(facts) = facts {
        for o in facts
            .occupants
            .iter()
            .filter(|o| !declared.contains(&o.slot))
        {
            let table = match &o.owner {
                Some(t) => base_table_named(owners, before, t)?,
                None => None,
            };
            let column = match (&table, &o.column) {
                (Some(t), Some(c)) => t.column(owners, c.raw())?.map(|k| (k, c.clone())),
                _ => None,
            };
            held.push(
                o.slot.clone(),
                Occupier::Catalog {
                    kind: o.kind.clone(),
                    owner: table.map(|t| t.table_key()),
                    column,
                },
            );
        }
    }
    let actions = operations
        .iter()
        .map(|op| catalog_action(op, owners))
        .collect::<Result<Vec<_>, _>>()?;
    let claim = |held: &Held,
                 operation: OperationId,
                 s: &SlotKey,
                 holder: Option<&ObjectKey>,
                 skipped: &mut Vec<Skipped>|
     -> Option<(String, bool)> {
        for (h, who) in held.candidates(s) {
            if matches!(who, Occupier::Managed(k) if Some(k) == holder) {
                continue;
            }
            match compare(dialect, facts, s, h) {
                Same::Yes => {
                    let gives_up = match who {
                        Occupier::Managed(k) => rows
                            .iter()
                            .any(|fx| fx.releases.iter().any(|(rs, rh)| rs == h && rh == k)),
                        // An occupant leaves with its table or its column;
                        // one no step takes away holds the name whatever the
                        // order.
                        Occupier::Catalog { .. } => actions.iter().flatten().any(|action| {
                            frees(action, h, who, facts) || moves(action, who).is_some()
                        }),
                    };
                    return Some((who.describe(), gives_up));
                }
                Same::Unknown if unknowns == Unknowns::Listed => skipped.push(Skipped {
                    operation,
                    claimed: s.clone(),
                    held: h.clone(),
                }),
                Same::Unknown => {}
                Same::No => {}
            }
        }
        None
    };
    for ((op, fx), action) in operations.iter().zip(rows).zip(&actions) {
        for (s, h) in &fx.reads {
            if !held.candidates(s).any(|(slot, who)| {
                compare(dialect, facts, slot, s) == Same::Yes
                    && who == &Occupier::Managed(h.clone())
            }) {
                violations.push(SlotViolation::MissingInput {
                    operation: op.id(),
                    slot: s.clone(),
                    holder: h.clone(),
                });
            }
        }
        for (s, h) in &fx.releases {
            held.release(s, &Occupier::Managed(h.clone()), |hs| {
                compare(dialect, facts, hs, s) == Same::Yes
            });
        }
        // A catalog occupant goes with its table: out with a drop, and into
        // the new schema with a move, where it claims its name again.
        let mut landed = Vec::new();
        if let Some(action) = action {
            held.retain(|slot, who| !frees(action, slot, who, facts));
        }
        if let Some(action @ CatalogAction::RenameTable(_, Some(to_schema), _)) = action {
            #[cfg(test)]
            comparisons::moved();
            let moving = held.take_where(|who| moves(action, who).is_some());
            for (mut s, who) in moving {
                if let pbps_dialect::slots::Namespace::Relations(schema) = &mut s.namespace {
                    str::clone_into(to_schema, schema);
                }
                landed.push((s, who));
            }
        }
        for s in &fx.intermediate {
            if let Some((holder, _)) = claim(&held, op.id(), s, None, &mut skipped) {
                violations.push(SlotViolation::IntermediateHeld {
                    operation: op.id(),
                    slot: s.clone(),
                    holder,
                });
            }
        }
        let refused =
            |operation: OperationId, slot: &SlotKey, (holder, gives_up): (String, bool)| {
                if gives_up {
                    SlotViolation::Held {
                        operation,
                        slot: slot.clone(),
                        holder,
                    }
                } else {
                    SlotViolation::Contested {
                        operation,
                        slot: slot.clone(),
                        holder,
                    }
                }
            };
        for (s, who) in landed {
            if let Some(found) = claim(&held, op.id(), &s, None, &mut skipped) {
                violations.push(refused(op.id(), &s, found));
            }
            held.push(s, who);
        }
        for (s, h) in &fx.claims {
            if let Some(found) = claim(&held, op.id(), s, Some(h), &mut skipped) {
                violations.push(refused(op.id(), s, found));
            }
            held.push(s.clone(), Occupier::Managed(h.clone()));
        }
    }
    // The occupants and the names steps pass through are the replay's above,
    // not edges here: it refuses a claim on one still held, and an edge would
    // name the same fault twice.
    for e in stated_handovers(slots, facts) {
        if e.before >= e.after {
            violations.push(SlotViolation::Edge {
                before: operations[e.before].id(),
                after: operations[e.after].id(),
                slot: e.slot,
            });
        }
    }
    Ok((violations, skipped))
}

#[cfg(test)]
pub(super) mod scan_oracle;

/// A step that can take a catalog occupant away, with the key it acts on.
/// [`catalog_action`] is the only place that says which kinds these are, so
/// the release, move and detach readings below cannot drift from it.
enum CatalogAction<'a> {
    DropTable(ObjectKey),
    /// The schema the table moves to, if it changes schema, and the columns
    /// whose defaults the rename carries.
    RenameTable(ObjectKey, Option<&'a str>, &'a [ColumnName]),
    /// A column drop, rename, retype, or change of default or numbering.
    Column(ObjectKey),
    Detach(ObjectKey),
}

/// Whether the action releases the occupant's slot: the occupant leaves, or
/// a detach renames the clone that holds it.
fn frees(
    action: &CatalogAction<'_>,
    slot: &SlotKey,
    who: &Occupier,
    facts: Option<&CatalogFacts>,
) -> bool {
    leaves(action, who)
        || matches!(who, Occupier::Catalog { .. }) && detached_release(action, slot, facts)
}

/// A detach only releases the clone names the catalog proved it renames.
/// Its other indexes, and an unnamed key, keep their names (DEC-1558.1).
fn detached_release(
    action: &CatalogAction<'_>,
    slot: &SlotKey,
    facts: Option<&CatalogFacts>,
) -> bool {
    matches!(action, CatalogAction::Detach(ObjectKey::Table(owner))
        if facts.and_then(|f| f.detach_releases.get(slot)) == Some(owner.uid()))
}

/// Whether the action takes a catalog occupant out of its
/// schema: its table dropped, or a column's own occupant (an owned sequence, a
/// default constraint) at the first step that may drop or rename it, which is
/// its column dropped, renamed, retyped or given another default or
/// numbering, or its table renamed with that default (`defaults`). Whether
/// that step really gives the name up is the engine's walk (`object_order`,
/// `order_carried_moves`); reading it as given up can let a misorder pass,
/// never refuse a valid plan (DEC-1964.2).
fn leaves(action: &CatalogAction<'_>, who: &Occupier) -> bool {
    let Occupier::Catalog { owner, column, .. } = who else {
        return false;
    };
    if let CatalogAction::DropTable(key) = action {
        return owner.as_ref() == Some(key);
    }
    let Some((column, column_name)) = column else {
        return false;
    };
    if let CatalogAction::RenameTable(key, _, defaults) = action {
        return owner.as_ref() == Some(key) && defaults.contains(column_name);
    }
    matches!(action, CatalogAction::Column(key)
        if column_of(key).is_some_and(|key| Some(key) == column_of(column)))
}

/// The catalog action a step is, if it is one. Only such a step is asked for
/// its key, and a key it cannot give is the caller's error. Every other step
/// answers `None` unasked: a rebuild's copy or analyze step names an
/// intermediate table no project declares, and its lookup error used to read
/// as "no key" by accident (DEC-2993.4).
fn catalog_action<'a>(
    op: &'a Operation,
    owners: &dyn Owners,
) -> Result<Option<CatalogAction<'a>>, OwnerError> {
    if matches!(
        op.change(),
        Change::Column(ColumnChange::DropColumn { .. })
            | Change::Column(ColumnChange::RenameColumn { .. })
            | Change::Column(ColumnChange::AlterColumnType { .. })
            | Change::Column(ColumnChange::AlterColumnDefault { .. })
            | Change::Column(ColumnChange::AlterColumnNumbering { .. })
    ) {
        return Ok(Some(CatalogAction::Column(op.key(owners)?)));
    }
    let action = if matches!(op.change(), Change::Table(TableChange::DropTable { .. })) {
        CatalogAction::DropTable(op.key(owners)?)
    } else if let Change::Table(TableChange::RenameTable {
        from, to, defaults, ..
    }) = op.change()
    {
        CatalogAction::RenameTable(
            op.key(owners)?,
            (from.schema != to.schema).then_some(to.schema.as_str()),
            defaults,
        )
    } else if matches!(
        op.change(),
        Change::Partition(PartitionChange::DetachPartition { .. })
    ) {
        CatalogAction::Detach(op.key(owners)?)
    } else {
        return Ok(None);
    };
    Ok(Some(action))
}

/// The column a key is about: a column's own key, or its default's, which is
/// what a default change acts on.
fn column_of(key: &ObjectKey) -> Option<&pbps_model::operation::ColumnKey> {
    match key {
        ObjectKey::Column(c) | ObjectKey::Default(c) => Some(c),
        ObjectKey::Type(_)
        | ObjectKey::Search(_)
        | ObjectKey::Table(_)
        | ObjectKey::Role(_)
        | ObjectKey::Extension(_)
        | ObjectKey::Module(_)
        | ObjectKey::NotNull(_)
        | ObjectKey::Part { .. }
        | ObjectKey::Row { .. }
        | ObjectKey::Rows { .. }
        | ObjectKey::ColumnOrder(_)
        | ObjectKey::Grant { .. } => None,
    }
}

/// Whether the action moves the occupant's table to another schema.
fn moves<'a>(action: &CatalogAction<'a>, who: &Occupier) -> Option<&'a str> {
    let Occupier::Catalog { owner, .. } = who else {
        return None;
    };
    if let CatalogAction::RenameTable(key, to_schema, _) = action
        && owner.as_ref() == Some(key)
    {
        return *to_schema;
    }
    None
}
