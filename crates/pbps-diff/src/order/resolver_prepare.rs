use crate::resolver::Error;
use pbps_dialect::Dialect;
use pbps_model::ColumnChange;
use pbps_model::ConstraintChange;
use pbps_model::IndexChange;
use pbps_model::ModuleChange;
use pbps_model::PartitionChange;
use pbps_model::TableChange;
use pbps_model::TablePropertyChange;
use pbps_model::operation::{Origin, OwnerError, Owners, PlanOwners, Source, Spelling};
use pbps_model::part_effects::{DefaultChange, Effect, Part as DependencyPart, PartEffect};
use pbps_model::plan_names::PlanNames;
use pbps_model::resolver::{Surface, SurfaceResolution};
use pbps_model::{
    Change, ChangeSet, ColumnRef, IdsFile, IdsIndex, PlannedChange, Schema, TableName, Uid,
    ValueSource,
};
use std::collections::BTreeSet;

pub(crate) fn surfaces(schema: &Schema, filter_binds: bool) -> BTreeSet<Surface> {
    let mut result = BTreeSet::new();
    for (table, definition) in &schema.tables {
        // Generated expressions use the same binding surface as defaults;
        // omitting them rejects qualified evidence (DEC-1168.1). A
        // partition's own default is one too (DEC-1578.1).
        for column in definition.binding_columns() {
            result.insert(Surface::Default(table.column(column)));
        }
        for name in definition.checks.keys() {
            result.insert(Surface::Check {
                table: table.clone(),
                name: name.clone(),
            });
        }
        for (name, _) in definition.binding_indexes(filter_binds) {
            result.insert(Surface::Index {
                table: table.clone(),
                name: name.clone(),
            });
        }
    }
    result.extend(schema.modules.keys().cloned().map(Surface::Module));
    result
}

pub(crate) fn coverage(
    base: crate::Side<'_>,
    desired: crate::Side<'_>,
    observations: &[SurfaceResolution],
    filter_binds: bool,
) -> Result<(), Error> {
    let after = surfaces(desired.schema, filter_binds);
    let opening = surfaces(base.schema, filter_binds);
    let base_names = base.ids.index();
    let before: BTreeSet<_> = opening
        .iter()
        .map(|surface| {
            removal_spelling(
                surface,
                base.schema,
                &base_names,
                desired.ids,
                &opening,
                &after,
            )
        })
        .collect();
    let expected: BTreeSet<_> = before.union(&after).cloned().collect();
    let actual: BTreeSet<_> = observations.iter().map(|o| o.surface.clone()).collect();
    if let Some(surface) = expected.symmetric_difference(&actual).next() {
        return Err(Error::Coverage(surface.clone()));
    }
    if actual.len() != observations.len() {
        return Err(Error::Coverage(observations[0].surface.clone()));
    }
    for o in observations {
        if o.current.is_some() != before.contains(&o.surface)
            || o.desired.is_some() != after.contains(&o.surface)
        {
            return Err(Error::Coverage(o.surface.clone()));
        }
    }
    Ok(())
}

/// The spelling under which a base surface is covered. One the plan keeps is
/// its own; one the plan removes is named as its removal names it once the
/// plan's renames have run, through the recorded identities, unless another
/// surface already holds that spelling: one the plan keeps (a rename that
/// keeps it), or another base surface, such as a dropped table's whose name
/// the renamed table takes. A removal named there is covered by that surface,
/// and two removals are never collapsed onto one spelling.
pub(crate) fn removal_spelling(
    surface: &Surface,
    base: &Schema,
    base_names: &IdsIndex<'_>,
    desired_ids: &IdsFile,
    before: &BTreeSet<Surface>,
    after: &BTreeSet<Surface>,
) -> Surface {
    if after.contains(surface) {
        return surface.clone();
    }
    let named = forward(surface, base, base_names, desired_ids);
    if after.contains(&named) || (&named != surface && before.contains(&named)) {
        surface.clone()
    } else {
        named
    }
}

/// The table a step changes, by recorded UID, read through the plan's names
/// where the step came from: the logical plan's at its position, a teardown's
/// base names, a restoration's final ones (DEC-1498.1). `None` where no
/// managed table holds the name there.
#[allow(clippy::wildcard_enum_match_arm)]
pub(crate) fn step_owner(change: &Change, spelling: Spelling, owners: &dyn Owners) -> Option<Uid> {
    match change {
        Change::Table(TableChange::CreateTable { uid, .. })
        | Change::Table(TableChange::DropTable { uid, .. })
        | Change::Table(TableChange::RenameTable { uid, .. }) => Some(uid.clone()),
        other => other.table().and_then(|t| match owners.table(t, spelling) {
            Ok(uid) => Some(uid),
            Err(
                OwnerError::Unmanaged { .. }
                | OwnerError::Vacant { .. }
                | OwnerError::Rebuild { .. },
            ) => None,
            Err(e @ OwnerError::Outside { .. }) => {
                unreachable!("a prepared step outside its logical plan: {e}")
            }
            Err(e @ OwnerError::Names { .. }) => {
                unreachable!("a prepared step has invalid name history: {e}")
            }
        }),
    }
}

/// [`step_owner`] of every change of an ordinary plan, each whole.
pub(crate) fn step_owners(
    ordinary: &ChangeSet,
    base: &IdsFile,
    desired: &IdsFile,
) -> Result<Vec<Option<Uid>>, Error> {
    let names =
        PlanNames::of(&ordinary.changes, desired).map_err(|e| Error::Names(e.to_string()))?;
    let owners = PlanOwners::new(names, base, desired);
    Ok(ordinary
        .changes
        .iter()
        .enumerate()
        .map(|(i, p)| step_owner(&p.change, Origin::Whole(i).spelling(), &owners))
        .collect())
}

/// Whether two names are one table's: `false` only where both UIDs are
/// recorded and differ. A name alone is not: it can be another table's by the
/// time a step uses it (DEC-3154.1).
pub(crate) fn same_table(a: Option<&Uid>, b: Option<&Uid>) -> bool {
    !matches!((a, b), (Some(a), Some(b)) if a != b)
}

/// Whether a step on the table `step` is about the object of `surface`, on the
/// table `table`: what `says` finds under `surface`, its name before the plan,
/// or `closing`, its name after the plan's renames, on that same table. With
/// either owner unknown, only the name before the plan counts.
pub(crate) fn names_object(
    step: Option<&Uid>,
    table: Option<&Uid>,
    surface: &Surface,
    closing: &Surface,
    says: impl Fn(&Surface) -> bool,
) -> bool {
    match (step, table) {
        (Some(step), Some(table)) => step == table && (says(surface) || says(closing)),
        _ => says(surface),
    }
}

/// Replacing an input requires tearing down existing dependents even when
/// recreating them will bind the same logical name. Propagate that requirement
/// through managed surfaces before invoking the ordinary module restore pass.
pub(crate) fn rebuilds(
    ordinary: &ChangeSet,
    observations: &[SurfaceResolution],
    rebuilds_modules: bool,
    base: crate::Side<'_>,
    after_ids: &IdsFile,
) -> Result<BTreeSet<Surface>, Error> {
    // The ordinary slice does not change during fixed-point propagation.
    // Reclassifying it for each input repeats the same owned-address work
    // (DEC-1981.1).
    let parts: Vec<_> = ordinary
        .changes
        .iter()
        .map(|p| crate::resolver::part_effects(&p.change))
        .collect();
    let steps = step_owners(ordinary, base.ids, after_ids)?;
    let before_names = base.ids.index();
    let closing_name = |surface: &Surface| forward(surface, base.schema, &before_names, after_ids);
    let desired_for = |o: &SurfaceResolution| {
        // A dropped table has no closing name, so `forward` leaves its
        // surface a spelling another table can take. That table's object is
        // another one: this one goes with its table (DEC-3154.1).
        if table_of(&o.surface)
            .and_then(|table| before_names.table_uid(table))
            .is_some_and(|uid| !after_ids.tables.contains_key(uid))
        {
            return None;
        }
        let surface = closing_name(&o.surface);
        observations
            .iter()
            .find(|d| d.surface == surface)
            .and_then(|d| d.desired.as_ref())
    };
    // A binding spells the table of the column it reads, so across a table
    // rename a computed column's two sides differ by the name alone, while the
    // engine holds it bound by object. It has no in-place form to rebuild
    // through either (DEC-3206.5).
    let renamed_computed = |surface: &Surface| {
        matches!(surface, Surface::Default(c) if base.schema.tables.get(&c.table).is_some_and(|t| t.computed.contains_key(&c.name)))
            && closing_name(surface) != *surface
    };
    let mut result: BTreeSet<_> = observations.iter().filter(|o| {
        !renamed_computed(&o.surface)
            && matches!((&o.current, desired_for(o)), (Some(a), Some(b)) if a.bindings != b.bindings)
    }).map(|o| closing_name(&o.surface)).collect();
    loop {
        let before = result.len();
        for o in observations {
            if let (Some(current), Some(_)) = (&o.current, desired_for(o))
                && current.managed_inputs.iter().any(|input| {
                    let closing = closing_name(input);
                    let table = table_of(input).and_then(|t| before_names.table_uid(t));
                    result.contains(&closing)
                        || ordinary.changes.iter().zip(&parts).zip(&steps).any(|((p, facts), step)| {
                            names_object(step.as_ref(), table, input, &closing, |s| invalidates(facts, s))
                                || (rebuilds_modules && matches!((&p.change, input),
                                    (Change::Module(ModuleChange::AlterModule { id, .. }), Surface::Module(m)) if id == m))
                        })
                }) {
                result.insert(closing_name(&o.surface));
            }
        }
        if result.len() == before {
            return Ok(result);
        }
    }
}

/// The identity of the parent column that a partition's own default
/// overrides. A partition declares no column, so no identity is recorded
/// under its name: the differ follows the parent's, and so does everything
/// that matches the override across a rename (DEC-3206.4).
pub(crate) fn parent_column_uid<'a>(
    column: &ColumnRef,
    schema: &Schema,
    names: &IdsIndex<'a>,
) -> Option<&'a Uid> {
    let of = schema.tables.get(&column.table)?.partition_of.as_ref()?;
    names.column_uid(&of.parent.column(column.name.clone()))
}

/// Only recorded identities move a surface between names. A namespace/name
/// resemblance is never a rename decision. Reversing the maps gives teardown
/// its pre-rename address while creation retains the approved final address.
///
/// `from` is indexed by the caller, once for all the surfaces it asks about
/// (#1870), and `from_schema` is the schema those identities name.
pub(crate) fn forward(
    surface: &Surface,
    from_schema: &Schema,
    from: &IdsIndex<'_>,
    to: &IdsFile,
) -> Surface {
    let column = |c: &ColumnRef| {
        match from.column_uid(c) {
            Some(uid) => to.columns.get(uid).cloned(),
            // No identity of its own: it follows its table's, under the name
            // it has there. A partition's own default takes the name its
            // parent's column has afterwards (DEC-3206.4); a computed column
            // keeps its own, which nothing renames (DEC-3206.5).
            None => match parent_column_uid(c, from_schema, from) {
                Some(uid) => to.columns.get(uid).map(|parent| parent.name.clone()),
                None => Some(c.name.clone()),
            }
            .map(|name| from.resolved_in(&c.table, to).column(name)),
        }
        .unwrap_or_else(|| c.clone())
    };
    match surface {
        Surface::Table(t) => Surface::Table(from.resolved_in(t, to)),
        Surface::Column(c) => Surface::Column(column(c)),
        Surface::Default(c) => Surface::Default(column(c)),
        Surface::Check { table, name } => Surface::Check {
            table: from.resolved_in(table, to),
            name: name.clone(),
        },
        Surface::Index { table, name } => Surface::Index {
            table: from.resolved_in(table, to),
            name: name.clone(),
        },
        // Neither is renamed by a binding rebuild, and a type owns catalog
        // records but resolves no binding of its own (#2407).
        Surface::Namespace(_) | Surface::Module(_) | Surface::Type(_) => surface.clone(),
    }
}

/// The table a surface belongs to, where it belongs to one.
pub(crate) fn table_of(surface: &Surface) -> Option<&TableName> {
    match surface {
        Surface::Table(t) | Surface::Check { table: t, .. } | Surface::Index { table: t, .. } => {
            Some(t)
        }
        Surface::Column(c) | Surface::Default(c) => Some(&c.table),
        Surface::Namespace(_) | Surface::Module(_) | Surface::Type(_) => None,
    }
}

#[allow(clippy::wildcard_enum_match_arm)]
pub(crate) fn invalidates(parts: &[PartEffect<'_>], surface: &Surface) -> bool {
    parts.iter().any(|fact| match (&fact.part, fact.effect, surface) {
        (DependencyPart::Module { id, .. }, Effect::Removed, Surface::Module(module)) => *id == module,
        (DependencyPart::Table(table), Effect::Removed | Effect::Renamed, Surface::Table(target)) => *table == target,
        (DependencyPart::Column(column), Effect::Redefined(field), Surface::Column(target)) => column == target && field != pbps_model::ColumnField::Deprecated,
        (DependencyPart::Default { column, change: DefaultChange::Column { from: Some(_), .. } | DefaultChange::Partition { .. } }, _, Surface::Default(target))
        | (DependencyPart::Generated(column), Effect::Rewritten, Surface::Default(target)) => column == target,
        (DependencyPart::Named { table, kind: pbps_model::Part::Check, name }, Effect::Removed, Surface::Check { table: target, name: target_name })
        | (DependencyPart::Named { table, kind: pbps_model::Part::Index | pbps_model::Part::Exclusion, name }, Effect::Removed, Surface::Index { table: target, name: target_name }) => *table == target && *name == target_name.raw(),
        _ => false,
    })
}

/// The resolver's input before it is ordered: the ordinary plan with its
/// splits, then the rebuilds its evidence appends.
pub(crate) struct Prepared {
    pub changes: ChangeSet,
    /// Where each of `changes` came from, by position: which change of the
    /// ordinary plan, or which rebinding, and its role in it (#1961). Never
    /// part of the plan: the operations are built from it and dropped.
    pub origins: Vec<Origin>,
}

#[allow(clippy::wildcard_enum_match_arm, clippy::too_many_arguments)]
pub(crate) fn changes(
    ordinary: &ChangeSet,
    base: &Schema,
    desired: &Schema,
    ids: &IdsFile,
    before_ids: &IdsFile,
    rebuilds: &BTreeSet<Surface>,
    hints: &pbps_model::Hints,
    dialect: &(impl Dialect + ?Sized),
) -> Result<Prepared, Error> {
    let names = ids.index();
    let mut changes: Vec<(Origin, PlannedChange)> = Vec::new();
    for (position, planned) in ordinary.changes.iter().enumerate() {
        if let Some(parts) = crate::order::generated::parts(
            planned,
            ids,
            &ordinary.changes,
            &hints.annotations.modules(desired),
            dialect,
        )
        .map_err(Error::Names)?
        {
            // Lower the same typed parts before the resolver's ordinary
            // expression splits, retaining their one logical source.
            let split = self::changes(
                &ChangeSet { changes: parts },
                base,
                desired,
                ids,
                before_ids,
                &BTreeSet::new(),
                hints,
                dialect,
            )?;
            changes.extend(
                split
                    .changes
                    .changes
                    .into_iter()
                    .map(|part| (Origin::SplitPart(position), part)),
            );
            continue;
        }
        let expanded = match &planned.change {
            Change::Table(TableChange::CreateTable {
                uid,
                name,
                table,
                beside_default,
                moves_at_most,
            }) => {
                let mut bare = (**table).clone();
                let checks = std::mem::take(&mut bare.checks);
                let indexes = std::mem::take(&mut bare.indexes);
                // An identity on one of those indexes waits for it: the
                // `CREATE` would set it before the index exists (#1444).
                let identity = matches!(
                    bare.replica_identity,
                    Some(pbps_model::ReplicaIdentity::Index(_))
                )
                .then(|| bare.replica_identity.take())
                .flatten();
                let mut defaults = Vec::new();
                for (column, spec) in &mut bare.columns {
                    let default = match &mut spec.value_source {
                        ValueSource::Default(default) => std::mem::take(default),
                        ValueSource::None
                        | ValueSource::Identity(_)
                        | ValueSource::Sequence(_)
                        | ValueSource::Generated(_) => continue,
                    };
                    spec.value_source = ValueSource::None;
                    let reference = name.column(column);
                    defaults.push(Change::Column(ColumnChange::AlterColumnDefault {
                        uid: names
                            .column_uid(&reference)
                            .ok_or_else(|| Error::Definition(Surface::Default(reference.clone())))?
                            .clone(),
                        column: reference,
                        from: None,
                        to: Some(default),
                    }));
                }
                let mut parts = vec![Change::Table(TableChange::CreateTable {
                    uid: uid.clone(),
                    name: name.clone(),
                    table: Box::new(bare),
                    beside_default: beside_default.clone(),
                    moves_at_most: *moves_at_most,
                })];
                parts.extend(defaults);
                parts.extend(checks.into_iter().map(|(check, constraint)| {
                    Change::Constraint(ConstraintChange::AddCheck {
                        table: name.clone(),
                        name: check,
                        constraint,
                    })
                }));
                parts.extend(indexes.into_iter().map(|(index, spec)| {
                    Change::Index(IndexChange::AddIndex {
                        table: name.clone(),
                        clustered: table.index_is_clustered(index.raw()),
                        name: index,
                        index: Box::new(spec),
                        rehearsal: None,
                    })
                }));
                if identity.is_some() {
                    parts.push(Change::TableProperty(
                        TablePropertyChange::SetReplicaIdentity {
                            uid: uid.clone(),
                            table: name.clone(),
                            to: identity,
                        },
                    ));
                }
                parts
            }
            Change::Module(ModuleChange::AlterModule { id, module })
                if dialect.rebuilds_modules() =>
            {
                vec![
                    Change::Module(ModuleChange::DropModule {
                        id: id.clone(),
                        kind: base
                            .modules
                            .get(id)
                            .ok_or_else(|| Error::Definition(Surface::Module(id.clone())))?
                            .kind,
                    }),
                    Change::Module(ModuleChange::CreateModule {
                        id: id.clone(),
                        module: module.clone(),
                    }),
                ]
            }
            // ADD COLUMN DEFAULT fills existing rows. Splitting it would
            // change data, so its default must instead wait for its inputs.
            Change::Column(ColumnChange::AlterColumnDefault {
                uid,
                column,
                from: Some(from),
                to: Some(to),
            }) => vec![
                Change::Column(ColumnChange::AlterColumnDefault {
                    uid: uid.clone(),
                    column: column.clone(),
                    from: Some(from.clone()),
                    to: None,
                }),
                Change::Column(ColumnChange::AlterColumnDefault {
                    uid: uid.clone(),
                    column: column.clone(),
                    from: None,
                    to: Some(to.clone()),
                }),
            ],
            _ => vec![planned.change.clone()],
        };
        // A create with nothing to split off comes back as it was: whole.
        let origin = if expanded.len() == 1 && expanded[0] == planned.change {
            Origin::Whole(position)
        } else {
            Origin::SplitPart(position)
        };
        for change in expanded {
            let mut p = planned.clone();
            if matches!(
                planned.change,
                Change::Table(TableChange::CreateTable { .. })
            ) && matches!(change, Change::Index(IndexChange::AddIndex { .. }))
            {
                // Ordinary CREATE TABLE builds indexes on its new empty table
                // without online/concurrent DDL. Splitting must keep that
                // transactional behavior (SPEC 9.3.2).
                p.strategy = Default::default();
            }
            p.risks = dialect.change_risks(&change);
            p.change = change;
            changes.push((origin.clone(), p));
        }
    }
    // The rebuilds follow the ordinary plan. They spell a teardown by its
    // base name and a restoration by its final one, wherever they sit, so
    // the graph reads their tables by kind, not by position (DEC-1498.1).
    let mut added: Vec<(Origin, PlannedChange)> = Vec::new();
    // What the table now under a name was before the plan, by recorded UID: a
    // dropped table's name can be another table's by now.
    let before_plan = |table: &TableName| {
        let was = before_ids.tables.get(names.table_uid(table)?)?;
        base.tables.get(was)
    };
    let history = PlanNames::of(&ordinary.changes, ids).map_err(|e| Error::Names(e.to_string()))?;
    let owners = PlanOwners::new(history, before_ids, ids);
    let owner = |origin: &Origin, c: &Change| step_owner(c, origin.spelling(), &owners);
    // A step is already stated only by one on the same table: two tables can
    // each spell a step the same way, one before the renames and one after.
    let present = |all: &[(Origin, PlannedChange)],
                   more: &[(Origin, PlannedChange)],
                   origin: &Origin,
                   c: &Change| {
        all.iter().chain(more).any(|(o, p)| {
            states(&p.change, c)
                && same_table(owner(o, &p.change).as_ref(), owner(origin, c).as_ref())
        })
    };
    for surface in rebuilds {
        // A rebinding is a logical change of its own: no change of the
        // ordinary plan asks for it, the evidence does (DEC-1498.1).
        let rebinding = || Source::Rebinding(surface.clone());
        let previous = forward(surface, desired, &names, before_ids);
        let pair = match surface {
            Surface::Default(column)
                if desired
                    .tables
                    .get(&column.table)
                    .is_some_and(|t| t.partition_of.is_some())
                    || base
                        .tables
                        .get(&names.resolved_in(&column.table, before_ids))
                        .is_some_and(|t| t.partition_of.is_some()) =>
            {
                match partition_default(surface, column, base, desired, &names, before_ids)? {
                    Some(pair) => pair,
                    None => continue,
                }
            }
            Surface::Default(column) => {
                // A computed column has no UID and no in-place form: one the
                // ordinary plan restates is dropped and added there, which
                // binds it anew (DEC-3206.5).
                if changes.iter().any(|(_, p)| {
                    matches!(&p.change, Change::Column(ColumnChange::AddComputedColumn { table, name, .. }) if table.column(name) == *column)
                }) {
                    continue;
                }
                let Surface::Default(before_column) = &previous else {
                    unreachable!("surface kind is preserved")
                };
                let generated = |schema: &Schema, at: &pbps_model::ColumnRef| {
                    schema
                        .tables
                        .get(&at.table)
                        .and_then(|t| t.columns.get(&at.name))
                        .and_then(|c| match &c.value_source {
                            ValueSource::Generated(value) => Some(value.clone()),
                            ValueSource::None
                            | ValueSource::Identity(_)
                            | ValueSource::Sequence(_)
                            | ValueSource::Default(_) => None,
                        })
                };
                // A generation expression is rewritten in place with its own
                // text, keeping the column and its place in the column order,
                // so the engine binds it anew (DEC-1168.1). A server with no
                // in-place form refuses that change by name.
                if let (Some(old), Some(new)) =
                    (generated(base, before_column), generated(desired, column))
                {
                    let uid = names
                        .column_uid(column)
                        .ok_or_else(|| Error::Definition(surface.clone()))?
                        .clone();
                    let rewrite = Change::Column(ColumnChange::AlterColumnExpression {
                        uid,
                        column: column.clone(),
                        from: old.expression,
                        to: new.expression,
                    });
                    let origin = Origin::Restoration(rebinding());
                    if !present(&changes, &added, &origin, &rewrite) {
                        let mut planned = PlannedChange::new(rewrite);
                        planned.risks = dialect.change_risks(&planned.change);
                        planned.strategy = hints
                            .strategies
                            .get(&column.table)
                            .copied()
                            .unwrap_or_default();
                        // One step that ends the old expression and produces
                        // the new one, spelled at its final column, as a
                        // restoration is.
                        added.push((origin, planned));
                    }
                    continue;
                }
                let uid = names
                    .column_uid(column)
                    .ok_or_else(|| Error::Definition(surface.clone()))?
                    .clone();
                // A column the plan replaces is created with its default by
                // the ordinary plan, which binds it anew: there is no default
                // that stands through the plan to rebuild (#1610 review).
                if !before_ids.columns.contains_key(&uid) {
                    continue;
                }
                let old = base
                    .tables
                    .get(&before_column.table)
                    .and_then(|t| t.columns.get(&before_column.name))
                    .and_then(default_of);
                let new = desired
                    .tables
                    .get(&column.table)
                    .and_then(|t| t.columns.get(&column.name))
                    .and_then(default_of);
                let Some((old, new)) = both_defaults(surface, old, new)? else {
                    continue;
                };
                vec![
                    Change::Column(ColumnChange::AlterColumnDefault {
                        uid: uid.clone(),
                        column: before_column.clone(),
                        from: Some(old),
                        to: None,
                    }),
                    Change::Column(ColumnChange::AlterColumnDefault {
                        uid,
                        column: column.clone(),
                        from: None,
                        to: Some(new),
                    }),
                ]
            }
            Surface::Check { table, name } => {
                let Surface::Check {
                    table: before_table,
                    ..
                } = &previous
                else {
                    unreachable!("surface kind is preserved")
                };
                let constraint = desired
                    .tables
                    .get(table)
                    .and_then(|t| t.checks.get(name))
                    .ok_or_else(|| Error::Definition(surface.clone()))?
                    .clone();
                // A teardown ends what this table held. Where it held no such
                // object, one of the name on another table goes by that
                // table's own drop, and the ordinary plan's addition is the
                // whole change here (DEC-3154.1).
                if !before_plan(table).is_some_and(|t| t.checks.contains_key(name)) {
                    continue;
                }
                vec![
                    Change::Constraint(ConstraintChange::DropCheck {
                        table: before_table.clone(),
                        name: name.clone(),
                    }),
                    Change::Constraint(ConstraintChange::AddCheck {
                        table: table.clone(),
                        name: name.clone(),
                        constraint,
                    }),
                ]
            }
            Surface::Index { table, name } => {
                let Surface::Index {
                    table: before_table,
                    ..
                } = &previous
                else {
                    unreachable!("surface kind is preserved")
                };
                let definition = desired
                    .tables
                    .get(table)
                    .ok_or_else(|| Error::Definition(surface.clone()))?;
                // As for a check: nothing to tear down on a table that held
                // no index or exclusion of the name (DEC-3154.1).
                if !before_plan(table)
                    .is_some_and(|t| t.indexes.contains_key(name) || t.exclude.contains_key(name))
                {
                    continue;
                }
                // An exclusion's index goes and comes with its constraint, so
                // each half is the change of whichever its side declares under
                // the name: an exclusion's two are the replacement the differ
                // states (DEC-3154.1).
                let teardown = match base
                    .tables
                    .get(before_table)
                    .and_then(|t| t.exclude.get(name))
                {
                    Some(was) => Change::Constraint(ConstraintChange::SetExclusion {
                        table: before_table.clone(),
                        name: name.clone(),
                        from: Some(Box::new(was.clone())),
                        to: None,
                        rehearsal: None,
                    }),
                    None => Change::Index(IndexChange::DropIndex {
                        table: before_table.clone(),
                        name: name.clone(),
                    }),
                };
                let restore = match definition.exclude.get(name) {
                    Some(now) => Change::Constraint(ConstraintChange::SetExclusion {
                        table: table.clone(),
                        name: name.clone(),
                        from: None,
                        to: Some(Box::new(now.clone())),
                        rehearsal: None,
                    }),
                    None => Change::Index(IndexChange::AddIndex {
                        table: table.clone(),
                        name: name.clone(),
                        index: Box::new(
                            definition
                                .indexes
                                .get(name)
                                .ok_or_else(|| Error::Definition(surface.clone()))?
                                .clone(),
                        ),
                        clustered: definition.index_is_clustered(name.raw()),
                        rehearsal: None,
                    }),
                };
                vec![teardown, restore]
            }
            Surface::Module(_) => continue, // Already handled with all restore obligations by diff_rebuilding.
            Surface::Namespace(_) | Surface::Table(_) | Surface::Column(_) | Surface::Type(_) => {
                return Err(Error::Unsupported(surface.clone()));
            }
        };
        if previous != *surface {
            // The ordinary differ names a changed expression after the rename.
            // A binding rebuild needs its old input gone before that rename;
            // replace that teardown instead of retaining both spellings.
            let table = table_of(surface).and_then(|t| names.table_uid(t));
            changes.retain(|(o, p)| {
                !(tears_down(&p.change, surface) && same_table(owner(o, &p.change).as_ref(), table))
            });
        }
        // The pair is the whole of a rebuilt default's edit. A step the
        // ordinary plan holds for that default which neither half states,
        // a partition's in-place edit above all, would set the new value a
        // second time, from a value the first had replaced (DEC-3206.2).
        changes.retain(|(_, p)| {
            !edits_default(&p.change, surface, &names)
                || pair.iter().any(|half| states(half, &p.change))
        });
        // Every pair is the removal, then the putting back.
        for (half, change) in pair.into_iter().enumerate() {
            let origin = if half == 0 {
                Origin::Teardown(rebinding())
            } else {
                Origin::Restoration(rebinding())
            };
            if !present(&changes, &added, &origin, &change) {
                let mut planned = PlannedChange::new(change);
                planned.risks = dialect.change_risks(&planned.change);
                if let Some(table) = planned.change.table() {
                    // Strategy is declared at the final owner name, including
                    // a teardown that must execute before its owner's rename.
                    let owner = match surface {
                        Surface::Default(c) => &c.table,
                        Surface::Check { table, .. } | Surface::Index { table, .. } => table,
                        _ => table,
                    };
                    planned.strategy = hints.strategies.get(owner).copied().unwrap_or_default();
                }
                added.push((origin, planned));
            }
        }
    }
    // A parent's default the rebuild sets again is recursed by the engine
    // into every partition, over a partition's own default (DEC-1687.1). The
    // differ sets a partition's own again after a parent's default it
    // changes; a rebuild changes no text, so a partition's own that nothing
    // else in the plan sets is set again here, after the parent's (#1610
    // review).
    let mut again = Vec::new();
    for (origin, planned) in &added {
        let Change::Column(ColumnChange::AlterColumnDefault {
            column,
            to: Some(fallback),
            ..
        }) = &planned.change
        else {
            continue;
        };
        for (partition, table) in &desired.tables {
            let Some(own) = table
                .partition_of
                .as_ref()
                .filter(|of| of.parent == column.table)
                .and_then(|of| of.columns.get(&column.name))
                .and_then(|own| own.default.clone())
            else {
                continue;
            };
            let set = |c: &Change| {
                matches!(c, Change::Partition(PartitionChange::SetPartitionDefault { table, column: name, to: Some(_), .. })
                    if table == partition && *name == column.name)
            };
            if changes.iter().chain(&added).any(|(_, p)| set(&p.change)) {
                continue;
            }
            let uid = ids
                .table_uid(partition)
                .ok_or_else(|| Error::Definition(Surface::Default(partition.column(&column.name))))?
                .clone();
            let mut planned =
                PlannedChange::new(Change::Partition(PartitionChange::SetPartitionDefault {
                    uid,
                    table: partition.clone(),
                    parent: column.table.clone(),
                    column: column.name.clone(),
                    from: Some(own.clone()),
                    to: Some(own),
                    fallback: Some(fallback.clone()),
                }));
            planned.risks = dialect.change_risks(&planned.change);
            planned.strategy = hints.strategies.get(partition).copied().unwrap_or_default();
            // Part of the parent's restoration, after it.
            again.push((Origin::Restoration(origin.source()), planned));
        }
    }
    added.extend(again);
    // An index the evidence rebuilds is created with its declared storage
    // parameters, so a change to them would `ALTER` an index this plan has
    // dropped: the same normalization the differ's and the dependents
    // pass's rebuilds get (#1516 review). Only ordinary changes go, so the
    // ordinary ones still come first.
    let mut all: Vec<(Origin, PlannedChange)> = changes.into_iter().chain(added).collect();
    crate::order::drop_parameter_changes_of_rebuilt_indexes(&mut all, |(_, p)| &p.change);
    let (origins, changes) = all.into_iter().unzip();
    let mut changes = ChangeSet { changes };
    // Preparation may split a creation part again. Derive its risks from
    // the complete typed context, as saved-plan validation does.
    let risks = crate::order::generated::risks(&changes, ids, dialect);
    for (part, risks) in changes.changes.iter_mut().zip(risks) {
        part.risks = risks;
    }
    Ok(Prepared { changes, origins })
}

/// A column's default, where its value comes from one: not an identity's,
/// a `serial`'s `nextval` (#1631) or a generation expression's, which are not
/// defaults to rebuild.
fn default_of(column: &pbps_model::Column) -> Option<String> {
    match &column.value_source {
        ValueSource::Default(value) => Some(value.clone()),
        ValueSource::None
        | ValueSource::Identity(_)
        | ValueSource::Sequence(_)
        | ValueSource::Generated(_) => None,
    }
}

/// Both sides' defaults of a rebuilt surface, or `None` when only one side
/// has one: the ordinary plan adds or removes that default itself, through
/// the change, or a column, table or partition it replaces, attaches or
/// detaches, so there is no default bound on both sides to rebuild. A
/// surface with no default on either side is a definition the rebuild cannot
/// spell, and is refused by name rather than skipped (#1610).
fn both_defaults(
    surface: &Surface,
    old: Option<String>,
    new: Option<String>,
) -> Result<Option<(String, String)>, Error> {
    match (old, new) {
        (Some(old), Some(new)) => Ok(Some((old, new))),
        (Some(_), None) | (None, Some(_)) => Ok(None),
        (None, None) => Err(Error::Definition(surface.clone())),
    }
}

/// The release and restoration of a partition's own default, the pair the
/// ordinary path builds for a module rebuild (DEC-1581.1). A partition
/// declares no column, so its default lives in `partition_of.columns`
/// (#1578) and the column is keyed by the partition's table UID; the name it
/// had before the plan is its parent column's, found by that column's UID
/// (#1610). A table the plan attaches or detaches keeps its default across
/// the change (#1578), as a column's default on one side and the
/// partition's own on the other: each half of the pair is spelled in the
/// form its side holds. `None` when only one side has a default, as
/// [`both_defaults`] says, or when the plan replaces the partition.
fn partition_default(
    surface: &Surface,
    column: &pbps_model::ColumnRef,
    base: &Schema,
    desired: &Schema,
    ids: &IdsIndex<'_>,
    before_ids: &IdsFile,
) -> Result<Option<Vec<Change>>, Error> {
    let definition = || Error::Definition(surface.clone());
    let uid = ids.table_uid(&column.table).ok_or_else(definition)?.clone();
    // A partition the plan replaces is created with its own default by the
    // ordinary plan, which binds it anew: there is no default that stands
    // through the plan to rebuild (#1610 review).
    let Some(before_table) = before_ids.tables.get(&uid).cloned() else {
        return Ok(None);
    };
    let of = desired
        .tables
        .get(&column.table)
        .and_then(|t| t.partition_of.as_ref());
    let before_of = base
        .tables
        .get(&before_table)
        .and_then(|t| t.partition_of.as_ref());
    // A partition declares no column: its column's name before the plan is
    // its parent column's. A table the plan attaches or detaches has the
    // column as its own, under the name it keeps.
    let before_name = of
        .filter(|_| before_of.is_some())
        .and_then(|of| ids.column_uid(&of.parent.column(&column.name)))
        .and_then(|parent| before_ids.columns.get(parent))
        .map_or_else(|| column.name.clone(), |c| c.name.clone());
    // An attach keeps the table's column default as the partition's own
    // (#1578), as a detach keeps the override as the column's: each side's
    // default is read in the form that side holds it.
    let old = match before_of {
        Some(of) => of
            .columns
            .get(&before_name)
            .and_then(|own| own.default.clone()),
        None => base
            .tables
            .get(&before_table)
            .and_then(|t| t.columns.get(&before_name))
            .and_then(default_of),
    };
    // A detach keeps the override as the table's column default (#1578).
    let new = match of {
        Some(of) => of
            .columns
            .get(&column.name)
            .and_then(|own| own.default.clone()),
        None => desired
            .tables
            .get(&column.table)
            .and_then(|t| t.columns.get(&column.name))
            .and_then(default_of),
    };
    let Some((old, new)) = both_defaults(surface, old, new)? else {
        return Ok(None);
    };
    let release = match before_of {
        Some(before_of) => Change::Partition(PartitionChange::SetPartitionDefault {
            uid: uid.clone(),
            table: before_table,
            parent: before_of.parent.clone(),
            column: before_name,
            from: Some(old),
            to: None,
            fallback: None,
        }),
        None => {
            let before_column = before_table.column(&before_name);
            Change::Column(ColumnChange::AlterColumnDefault {
                uid: before_ids
                    .column_uid(&before_column)
                    .ok_or_else(definition)?
                    .clone(),
                column: before_column,
                from: Some(old),
                to: None,
            })
        }
    };
    let restore = match of {
        Some(of) => Change::Partition(PartitionChange::SetPartitionDefault {
            uid,
            table: column.table.clone(),
            parent: of.parent.clone(),
            column: column.name.clone(),
            from: None,
            to: Some(new),
            fallback: desired
                .tables
                .get(&of.parent)
                .and_then(|parent| parent.columns.get(&column.name))
                .and_then(default_of),
        }),
        None => Change::Column(ColumnChange::AlterColumnDefault {
            uid: ids.column_uid(column).ok_or_else(definition)?.clone(),
            column: column.clone(),
            from: None,
            to: Some(new),
        }),
    };
    Ok(Some(vec![release, restore]))
}

/// Whether `stated` spells this step of a rebuild; the caller asks whose table
/// each is on. An index or an
/// exclusion is dropped once and added once under its table and name, whatever
/// else the change holds: the differ spells a dropped exclusion after the plan's
/// column renames, and an added index or exclusion may carry a rehearsal's
/// record, so comparing the whole change states that step twice (DEC-3154.1).
#[allow(clippy::wildcard_enum_match_arm)]
fn states(stated: &Change, step: &Change) -> bool {
    match (stated, step) {
        (
            Change::Constraint(ConstraintChange::SetExclusion {
                table: a,
                name: n,
                to: x,
                ..
            }),
            Change::Constraint(ConstraintChange::SetExclusion {
                table: b,
                name: m,
                to: y,
                ..
            }),
        ) => a == b && n == m && x.is_some() == y.is_some(),
        (
            Change::Index(IndexChange::AddIndex {
                table: a, name: n, ..
            }),
            Change::Index(IndexChange::AddIndex {
                table: b, name: m, ..
            }),
        ) => a == b && n == m,
        _ => stated == step,
    }
}

/// Whether `change` sets the value of the default `surface` names, however it
/// is spelled: a column's by the column's recorded UID, a partition's own by
/// its table's, as each change carries it.
#[allow(clippy::wildcard_enum_match_arm)]
fn edits_default(change: &Change, surface: &Surface, ids: &IdsIndex<'_>) -> bool {
    let Surface::Default(at) = surface else {
        return false;
    };
    match change {
        Change::Column(ColumnChange::AlterColumnDefault { uid, .. }) => {
            ids.column_uid(at) == Some(uid)
        }
        Change::Partition(PartitionChange::SetPartitionDefault { uid, column, .. }) => {
            ids.table_uid(&at.table) == Some(uid) && *column == at.name
        }
        _ => false,
    }
}

fn tears_down(change: &Change, surface: &Surface) -> bool {
    matches!((change, surface),
        (Change::Column(ColumnChange::AlterColumnDefault { column: a, to: None, .. }), Surface::Default(b)) if a == b)
        || matches!((change, surface),
        (Change::Partition(PartitionChange::SetPartitionDefault { table, column, to: None, fallback: None, .. }), Surface::Default(b))
            if *table == b.table && *column == b.name)
        || matches!((change, surface),
        (Change::Constraint(ConstraintChange::DropCheck { table: a, name: n }), Surface::Check { table: b, name: m })
        | (Change::Index(IndexChange::DropIndex { table: a, name: n }), Surface::Index { table: b, name: m })
        | (Change::Constraint(ConstraintChange::SetExclusion { table: a, name: n, to: None, .. }), Surface::Index { table: b, name: m }) if a == b && n == m)
}
