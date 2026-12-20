//! The replay as it was before #3557, kept to test the indexed one against.
//!
//! It holds its names in one list and asks every holder of every claim, as
//! the replay did when it was written. Nothing but tests reads it.

use super::*;

pub(in crate::order) fn verify_by_scan(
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
    let mut held: Vec<(SlotKey, Occupier)> = Vec::new();
    // First holders: a step that gives a name up before it takes it held the
    // name at the start.
    let mut seen: BTreeSet<(&SlotKey, &ObjectKey)> = BTreeSet::new();
    for fx in rows {
        for (s, h) in &fx.releases {
            if seen.insert((s, h))
                && !rows.iter().any(|fx| {
                    fx.reads
                        .iter()
                        .any(|(rs, rh)| rh == h && same(dialect, facts, rs, s) != Same::No)
                })
            {
                // Qualified inputs start from actual baseline holders, never
                // from a release encountered first in a misordered fragment.
                held.push((s.clone(), Occupier::Managed(h.clone())));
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
    for (s, h) in &baseline {
        let holder = Occupier::Managed(h.clone());
        if wanted
            .iter()
            .any(|w| same(dialect, facts, w, s) != Same::No)
            && !held.iter().any(|(hs, who)| hs == s && *who == holder)
        {
            held.push((s.clone(), holder));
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
            held.push((
                o.slot.clone(),
                Occupier::Catalog {
                    kind: o.kind.clone(),
                    owner: table.map(|t| t.table_key()),
                    column,
                },
            ));
        }
    }
    let actions = operations
        .iter()
        .map(|op| catalog_action(op, owners))
        .collect::<Result<Vec<_>, _>>()?;
    let claim = |held: &[(SlotKey, Occupier)],
                 operation: OperationId,
                 s: &SlotKey,
                 holder: Option<&ObjectKey>,
                 skipped: &mut Vec<Skipped>|
     -> Option<(String, bool)> {
        for (h, who) in held {
            if matches!(who, Occupier::Managed(k) if Some(k) == holder) {
                continue;
            }
            match same(dialect, facts, s, h) {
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
            if !held.iter().any(|(slot, who)| {
                same(dialect, facts, slot, s) == Same::Yes && who == &Occupier::Managed(h.clone())
            }) {
                violations.push(SlotViolation::MissingInput {
                    operation: op.id(),
                    slot: s.clone(),
                    holder: h.clone(),
                });
            }
        }
        for (s, h) in &fx.releases {
            held.retain(|(hs, who)| {
                !(same(dialect, facts, hs, s) == Same::Yes && *who == Occupier::Managed(h.clone()))
            });
        }
        // A catalog occupant goes with its table: out with a drop, and into
        // the new schema with a move, where it claims its name again.
        let mut landed = Vec::new();
        if let Some(action) = action {
            held.retain(|(slot, who)| !frees(action, slot, who, facts));
        }
        if let Some(action @ CatalogAction::RenameTable(_, Some(to_schema), _)) = action {
            let (moving, staying): (Vec<_>, Vec<_>) = std::mem::take(&mut held)
                .into_iter()
                .partition(|(_, who)| moves(action, who).is_some());
            held = staying;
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
            held.push((s, who));
        }
        for (s, h) in &fx.claims {
            if let Some(found) = claim(&held, op.id(), s, Some(h), &mut skipped) {
                violations.push(refused(op.id(), s, found));
            }
            held.push((s.clone(), Occupier::Managed(h.clone())));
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
