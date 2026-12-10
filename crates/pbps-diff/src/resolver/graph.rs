use crate::order::resolver_prepare::{names_object, same_table, step_owner, table_of};
use crate::order::{Constraint, Source};
use pbps_model::ColumnChange;
use pbps_model::ConstraintChange;
use pbps_model::GrantChange;
use pbps_model::IndexChange;
use pbps_model::ModuleChange;
use pbps_model::PartitionChange;
use pbps_model::RowChange;
use pbps_model::TableChange;
#[cfg(test)]
use pbps_model::TableName;
use pbps_model::operation::{Origin, Owners};
use pbps_model::part_effects::{DefaultChange, Effect, Part as DependencyPart, PartEffect};
use pbps_model::resolver::{BoundSurface, OrderReason, Surface, SurfaceResolution};
use pbps_model::{Change, ChangeSet, GrantTarget, ModuleId, Uid, ValueSource};
use std::collections::{BTreeMap, BTreeSet};

// Model facts classify every Change kind. This consumer selects the binding
// surfaces it provides; scheduling and containment remain graph policy.
#[allow(clippy::wildcard_enum_match_arm)]
fn provides(parts: &[PartEffect<'_>]) -> BTreeSet<Surface> {
    parts
        .iter()
        .filter_map(|fact| match (&fact.part, fact.effect) {
            (DependencyPart::Table(table), Effect::Created) => {
                Some(Surface::Table((*table).clone()))
            }
            (DependencyPart::Column(column), Effect::Created) => {
                Some(Surface::Column(column.clone()))
            }
            (
                DependencyPart::Default { column, .. } | DependencyPart::Generated(column),
                Effect::Created | Effect::Rewritten,
            ) => Some(Surface::Default(column.clone())),
            (DependencyPart::Module { id, .. }, Effect::Created | Effect::Rewritten) => {
                Some(Surface::Module((*id).clone()))
            }
            (
                DependencyPart::Named {
                    table,
                    kind: pbps_model::Part::Check,
                    name,
                },
                Effect::Created,
            ) => Some(Surface::Check {
                table: (*table).clone(),
                name: (*name).into(),
            }),
            (
                DependencyPart::Named {
                    table,
                    kind: pbps_model::Part::Index | pbps_model::Part::Exclusion,
                    name,
                },
                Effect::Created,
            ) => Some(Surface::Index {
                table: (*table).clone(),
                name: (*name).into(),
            }),
            _ => None,
        })
        .collect()
}

// Ordinary default rewrites have already been split by prepare. A partition
// can release its own binding while retaining an inherited default; neither
// question is simply whether the effective expression disappears (DEC-1773.1).
#[allow(clippy::wildcard_enum_match_arm)]
fn release(parts: &[PartEffect<'_>], surface: &Surface) -> bool {
    parts
        .iter()
        .any(|fact| match (&fact.part, fact.effect, surface) {
            (DependencyPart::Module { id, .. }, Effect::Removed, Surface::Module(module)) => {
                *id == module
            }
            (
                DependencyPart::Default {
                    column,
                    change: DefaultChange::Column { to: None, .. },
                },
                _,
                Surface::Default(target),
            )
            | (
                DependencyPart::Default {
                    column,
                    change:
                        DefaultChange::Partition {
                            from: Some(_),
                            to: None,
                            ..
                        },
                },
                _,
                Surface::Default(target),
            )
            | (DependencyPart::Column(column), Effect::Removed, Surface::Default(target))
            | (DependencyPart::Generated(column), Effect::Rewritten, Surface::Default(target)) => {
                column == target
            }
            (
                DependencyPart::Named {
                    table,
                    kind: pbps_model::Part::Check,
                    name,
                },
                Effect::Removed,
                Surface::Check {
                    table: target,
                    name: target_name,
                },
            )
            | (
                DependencyPart::Named {
                    table,
                    kind: pbps_model::Part::Index | pbps_model::Part::Exclusion,
                    name,
                },
                Effect::Removed,
                Surface::Index {
                    table: target,
                    name: target_name,
                },
            ) => *table == target && *name == target_name.raw(),
            (DependencyPart::Table(table), Effect::Removed, surface) => {
                table_of(surface).is_some_and(|target| *table == target)
            }
            _ => false,
        })
}

/// Whether a step writes a column's `pg_attrdef` expression in its own DDL:
/// an added column's default or generation expression, a new table's
/// generation expression, or a rewritten one. A generated column computes
/// its rows as the step runs, so a routine it calls must be executable then.
#[allow(clippy::wildcard_enum_match_arm)]
fn writes_attrdef(c: &Change) -> bool {
    match c {
        Change::Column(ColumnChange::AddColumn { column, .. }) => match column.value_source {
            ValueSource::Default(_) | ValueSource::Generated(_) => true,
            ValueSource::None | ValueSource::Identity(_) | ValueSource::Sequence(_) => false,
        },
        Change::Table(TableChange::CreateTable { table, .. }) => {
            table.columns.values().any(|c| match c.value_source {
                ValueSource::Generated(_) => true,
                ValueSource::None
                | ValueSource::Default(_)
                | ValueSource::Identity(_)
                | ValueSource::Sequence(_) => false,
            })
        }
        Change::Column(ColumnChange::AlterColumnExpression { .. }) => true,
        _ => false,
    }
}

/// Whether a step installs an expression a routine may be called from.
#[allow(clippy::wildcard_enum_match_arm)]
fn installs_expression(c: &Change) -> bool {
    match c {
        Change::Column(ColumnChange::AlterColumnDefault { to, .. }) => to.is_some(),
        Change::Partition(PartitionChange::SetPartitionDefault { to, fallback, .. }) => {
            to.is_some() || fallback.is_some()
        }
        Change::Constraint(ConstraintChange::AddCheck { .. })
        | Change::Index(IndexChange::AddIndex { .. }) => true,
        // A new exclusion's filter and key expressions are installed with it, as an
        // index's are (#2448 C1b).
        Change::Constraint(ConstraintChange::SetExclusion { to: Some(_), .. }) => true,
        _ => false,
    }
}

/// The constraints only the resolver's evidence states, over the prepared
/// steps: a surface's bindings, and what the principal must hold when the
/// steps that make them run. Everything else the effects and the name slots
/// order (DEC-1968.2).
#[allow(clippy::wildcard_enum_match_arm, clippy::too_many_arguments)]
pub(super) fn constraints(
    changes: &ChangeSet,
    origins: &[Origin],
    table_owners: &dyn Owners,
    observations: &[SurfaceResolution],
    base: crate::Side<'_>,
    desired: crate::Side<'_>,
    filter_binds: bool,
    rewrites_generation: bool,
) -> Result<BTreeSet<Constraint>, super::Error> {
    // Asked once per step and observation: indexed once (#1870).
    let base_names = base.ids.index();
    let desired_names = desired.ids.index();
    let steps: Vec<_> = changes.changes.iter().map(|p| &p.change).collect();
    // These are the prepared steps, after splitting and expansion. Borrow
    // this slice locally so facts cannot outlive a change of its order.
    let parts: Vec<_> = steps.iter().map(|c| super::part_effects(c)).collect();
    let made: Vec<_> = steps
        .iter()
        .zip(&parts)
        .enumerate()
        .map(|(at, (c, facts))| {
            let mut surfaces = provides(facts);
            match c {
                Change::Table(TableChange::CreateTable {
                    uid, name, table, ..
                }) if desired_names.table_uid(name) == Some(uid) => {
                    // A placeholder creates an attrdef, but not its desired
                    // binding. That observation belongs to the installation
                    // from the same logical CREATE (DEC-1503.5).
                    for (column, spec) in &table.columns {
                        let ValueSource::Generated(current) = &spec.value_source else {
                            continue;
                        };
                        let reference = name.column(column);
                        let Some(ValueSource::Generated(wanted)) = desired
                            .schema
                            .tables
                            .get(name)
                            .and_then(|t| t.columns.get(column))
                            .map(|c| &c.value_source)
                        else {
                            continue;
                        };
                        if current != wanted && steps.iter().zip(origins).any(|(step, origin)| {
                            matches!(step, Change::Column(ColumnChange::AlterColumnExpression { uid, column, from, to })
                                if column == &reference
                                    && desired_names.column_uid(column) == Some(uid)
                                    && from == &current.expression && to == &wanted.expression
                                    && origin.source() == origins[at].source())
                        }) {
                            surfaces.remove(&Surface::Default(reference));
                        }
                    }
                }
                Change::Table(TableChange::RenameTable { to, .. }) => {
                    surfaces.insert(Surface::Table(to.clone()));
                    if let Some(table) = desired.schema.tables.get(to) {
                        surfaces
                            .extend(table.columns.keys().map(|n| Surface::Column(to.column(n))));
                    }
                }
                Change::Column(ColumnChange::RenameColumn { table, to, .. }) => {
                    surfaces.insert(Surface::Column(table.column(to)));
                }
                Change::Column(ColumnChange::AlterColumnType { column, .. }) => {
                    surfaces.insert(Surface::Column(column.clone()));
                }
                _ => {}
            }
            surfaces
        })
        .collect();
    // The table each step changes, by recorded UID, read from where the step
    // came from: the ordinary plan's names in force at its position, a
    // teardown's base names, a restoration's final ones (DEC-1498.1). The
    // graph keeps no history of its own: the logical plan is ordered and
    // indexed once, and these steps may be split, appended or reordered
    // (#1871). A dropped table's name taken by a renamed one is two tables.
    // A name no managed table holds there leaves the owner unknown, which
    // keeps every edge a shared name would draw.
    debug_assert_eq!(origins.len(), steps.len());
    let owners: Vec<Option<Uid>> = steps
        .iter()
        .zip(origins)
        .map(|(c, origin)| step_owner(c, origin.spelling(), table_owners))
        .collect();
    let mut edges = BTreeSet::new();
    let mut state = |before, after, source, reason| {
        edges.insert(Constraint {
            before,
            after,
            source,
            reason,
        });
    };

    // What the executing principal must hold when a step runs is not an
    // effect: a grant restored before the binding DDL and the rows that call
    // what it grants (`Execution` in DEC-1954.7). The evidence names the
    // surfaces those steps make, so it is stated here with the bindings.
    for (i, change) in steps.iter().enumerate() {
        let schema_grant = matches!(
            change,
            Change::Permission(GrantChange::Grant {
                target: GrantTarget::Schema(_),
                ..
            }) | Change::Permission(GrantChange::Revoke {
                target: GrantTarget::Schema(_),
                ..
            })
        );
        let target = match change {
            Change::Permission(GrantChange::Grant { target, .. }) => Some(target.clone()),
            Change::Permission(GrantChange::PublicExecution { routine, .. }) => {
                Some(GrantTarget::Routine(routine.clone()))
            }
            _ => None,
        };
        if !schema_grant && target.is_none() {
            continue;
        }
        for (j, other) in steps.iter().enumerate() {
            if i == j {
                continue;
            }
            if schema_grant && (!made[j].is_empty() || row(other)) {
                state(i, j, Source::Execution, OrderReason::Authorization);
            }
            if target.is_some() && row(other) {
                state(i, j, Source::Execution, OrderReason::Authorization);
            }
            if let Some(target) = &target
                && (installs_expression(other) || writes_attrdef(other))
                && (observations.iter().any(|o| {
                    made[j].contains(&o.surface)
                        && o.desired.as_ref().is_some_and(|d| {
                            d.managed_inputs
                                .iter()
                                .any(|input| grant_matches(target, input))
                        })
                }) || (matches!(change, Change::Permission(GrantChange::Grant { .. }))
                    && !steps.iter().any(|c| creates_target(c, target))))
            {
                state(i, j, Source::Execution, OrderReason::Authorization);
            }
        }
    }
    // An observation names its opening record by the base spelling when the
    // base holds the surface, and otherwise by the final one, as coverage
    // does. A step releases or makes it only if it changes that table, by
    // UID: a dropped table and the one that takes its name are two owners,
    // and the renamed table's removal is spelled by its final name
    // (DEC-1498.1).
    let opening = super::prepare::surfaces(base.schema, filter_binds);
    let owned = |i: usize, owner: Option<&Uid>| same_table(owners[i].as_ref(), owner);
    let bound_after: BTreeMap<_, _> = observations
        .iter()
        .filter_map(|o| Some((&o.surface, o.desired.as_ref()?)))
        .collect();
    for observation in observations {
        let surface = &observation.surface;
        let table = table_of(surface);
        let base_owner = table.and_then(|t| {
            if opening.contains(surface) {
                base_names.table_uid(t)
            } else {
                desired_names.table_uid(t)
            }
        });
        let final_spelling = super::prepare::forward(surface, &base_names, desired.ids);
        let removes: Vec<_> = steps
            .iter()
            .enumerate()
            .filter(|&(i, _)| {
                names_object(
                    owners[i].as_ref(),
                    base_owner,
                    surface,
                    &final_spelling,
                    |s| release(&parts[i], s),
                )
            })
            .map(|(i, _)| i)
            .collect();
        let desired_owner = table.and_then(|t| desired_names.table_uid(t));
        let creates: Vec<_> = made
            .iter()
            .enumerate()
            .filter(|&(i, s)| s.contains(surface) && owned(i, desired_owner))
            .map(|(i, _)| i)
            .collect();
        if let Some(current) = &observation.current {
            for input in &current.managed_inputs {
                let later = super::prepare::forward(input, &base_names, desired.ids);
                let input_owner = table_of(input).and_then(|t| base_names.table_uid(t));
                for (i, facts) in parts.iter().enumerate() {
                    if names_object(owners[i].as_ref(), input_owner, input, &later, |s| {
                        super::prepare::invalidates(facts, s)
                    }) {
                        for &drop in &removes {
                            if drop != i {
                                state(drop, i, Source::Binding, OrderReason::Binding);
                            }
                        }
                    }
                }
            }
        }
        // A module the plan drops is there for an expression to bind until it
        // is gone, and then it cannot be dropped. So every step that creates a
        // surface whose closing binding does not name it runs after the drop:
        // a surface torn down off it and put back (DEC-3154.2), and one the
        // plan creates for the first time, which has no opening binding to
        // tell (DEC-3222.1). Not a surface rewritten in place, whose one step
        // lets the old binding go and binds anew: the drop must follow it.
        //
        // Preferred, not required: a plan can state a surface twice, a
        // partition's own default after its parent's, and then the first
        // creation runs before a release that the drop waits for. Its text
        // bound elsewhere or the engine refuses the plan, as without this edge.
        // The binding is the one of the same surface under the name the plan
        // leaves it, which a rename spells as an observation of its own.
        if let Some(wanted) = bound_after.get(&final_spelling) {
            if let Some(current) = &observation.current
                && rewrites_generation
            {
                rebound_across_drop(&steps, &parts, &removes, current, wanted)?;
            }
            let puts: Vec<_> = made
                .iter()
                .enumerate()
                .filter(|&(i, s)| {
                    s.contains(&final_spelling) && owned(i, base_owner) && !removes.contains(&i)
                })
                .map(|(i, _)| i)
                .collect();
            for (drop, facts) in parts.iter().enumerate() {
                if !drops_other_than(facts, wanted) {
                    continue;
                }
                for &create in puts.iter().filter(|&&create| create != drop) {
                    state(drop, create, Source::Guess, OrderReason::Binding);
                }
            }
        }
        if let Some(desired) = &observation.desired {
            for input in &desired.managed_inputs {
                for (i, surfaces) in made.iter().enumerate() {
                    if surfaces.contains(input) {
                        // A table's generation expression reads columns the
                        // same CREATE TABLE makes: no step precedes itself.
                        for &create in creates.iter().filter(|&&create| create != i) {
                            state(i, create, Source::Binding, OrderReason::Binding);
                        }
                    }
                }
            }
        }
    }
    Ok(edges)
}

/// The modules a step removes.
#[allow(clippy::wildcard_enum_match_arm)]
fn removed_modules<'a>(parts: &'a [PartEffect<'_>]) -> impl Iterator<Item = &'a ModuleId> {
    parts
        .iter()
        .filter_map(|fact| match (&fact.part, fact.effect) {
            (DependencyPart::Module { id, .. }, Effect::Removed) => Some(*id),
            _ => None,
        })
}

fn names(binding: &BoundSurface, module: &ModuleId) -> bool {
    binding
        .managed_inputs
        .iter()
        .any(|input| matches!(input, Surface::Module(named) if named == module))
}

/// Whether a step removes a module that `binding` does not name.
fn drops_other_than(parts: &[PartEffect<'_>], binding: &BoundSurface) -> bool {
    removed_modules(parts).any(|module| !names(binding, module))
}

/// A generated column rebound in place by a step that keeps its text, while
/// the plan drops a module its opening binding names and its closing binding
/// does not, is refused (DEC-3222.1). That one statement cannot run on either
/// side of the drop: before it, the unchanged text binds the module again;
/// after it, the drop is refused while the column depends on the module. A
/// rewrite that changes its text is not refused: its new text may bind
/// elsewhere before the drop, as a call spelled with a cast does.
fn rebound_across_drop(
    steps: &[&Change],
    parts: &[Vec<PartEffect<'_>>],
    removes: &[usize],
    current: &BoundSurface,
    wanted: &BoundSurface,
) -> Result<(), super::Error> {
    for &rewrite in removes {
        let Change::Column(ColumnChange::AlterColumnExpression {
            column, from, to, ..
        }) = steps[rewrite]
        else {
            continue;
        };
        if from != to {
            continue;
        }
        for (drop, facts) in parts.iter().enumerate() {
            if drop == rewrite {
                continue;
            }
            if let Some(module) = removed_modules(facts)
                .find(|module| names(current, module) && !names(wanted, module))
            {
                return Err(super::Error::RebindAcrossDrop {
                    column: Box::new(column.clone()),
                    module: Box::new(module.clone()),
                });
            }
        }
    }
    Ok(())
}

fn row(c: &Change) -> bool {
    matches!(
        c,
        Change::Row(RowChange::InsertRow { .. })
            | Change::Row(RowChange::UpdateRow { .. })
            | Change::Row(RowChange::DeleteRow { .. })
    )
}
#[allow(clippy::wildcard_enum_match_arm)]
fn creates_target(c: &Change, target: &GrantTarget) -> bool {
    match target {
        GrantTarget::Object(object) => match c {
            Change::Table(TableChange::CreateTable { name, .. }) => object == name,
            Change::Table(TableChange::RenameTable { to, .. }) => object == to,
            Change::Module(ModuleChange::CreateModule { id, .. }) => {
                id.schema() == object.schema && id.name() == object.name
            }
            _ => false,
        },
        GrantTarget::Routine(routine) => {
            matches!(c, Change::Module(ModuleChange::CreateModule { id, .. }) if id == &pbps_model::ModuleId::Routine(routine.clone()))
        }
        GrantTarget::Sequence(column) => {
            matches!(c, Change::Table(TableChange::CreateTable { name, .. }) | Change::Table(TableChange::RenameTable { to: name, .. }) if name == &column.table)
                || matches!(c, Change::Column(ColumnChange::RenameColumn { table, to, .. }) if table == &column.table && to == &column.name)
                || matches!(c, Change::Column(ColumnChange::AddColumn { table, name, .. }) if table == &column.table && name == &column.name)
                || matches!(c, Change::Column(ColumnChange::AlterColumnNumbering { column: changed, .. }) if changed == column)
        }
        GrantTarget::Schema(_) => false,
    }
}

#[allow(clippy::wildcard_enum_match_arm)]
fn grant_matches(target: &GrantTarget, surface: &Surface) -> bool {
    match (target, surface) {
        (GrantTarget::Object(a), Surface::Table(b)) => a == b,
        (GrantTarget::Sequence(c), Surface::Table(b)) => &c.table == b,
        (GrantTarget::Object(a), Surface::Module(pbps_model::ModuleId::Named(b))) => a == b,
        (GrantTarget::Routine(a), Surface::Module(pbps_model::ModuleId::Routine(b))) => a == b,
        _ => false,
    }
}

#[test]
fn a_prepared_default_rewrite_releases_then_provides_its_binding() {
    let column = "app.t.n".parse::<pbps_model::ColumnRef>().unwrap();
    let change = |from: Option<&str>, to: Option<&str>| {
        Change::Column(ColumnChange::AlterColumnDefault {
            uid: "c_aaaaaa".parse().unwrap(),
            column: column.clone(),
            from: from.map(str::to_owned),
            to: to.map(str::to_owned),
        })
    };
    let target = Surface::Default(column.clone());
    let rewrite = change(Some("app.old()"), Some("app.new()"));
    assert!(
        !release(&rewrite.part_effects(), &target),
        "release consumes the prepared split, not the unsplit edit"
    );
    assert!(provides(&rewrite.part_effects()).contains(&target));
    let drop = change(Some("app.old()"), None);
    let create = change(None, Some("app.new()"));
    assert!(release(&drop.part_effects(), &target));
    assert!(!provides(&drop.part_effects()).contains(&target));
    assert!(provides(&create.part_effects()).contains(&target));
    assert!(!release(&create.part_effects(), &target));
}

#[test]
fn sequence_grants_follow_the_existing_table_and_column_rename_dependencies() {
    let target = "sequence::app.new.new_id".parse().unwrap();
    let table_rename = Change::Table(TableChange::RenameTable {
        uid: "t_aaaaaa".parse().unwrap(),
        from: "app.old".parse().unwrap(),
        to: "app.new".parse().unwrap(),
        defaults: Vec::new(),
    });
    let column_rename = Change::Column(ColumnChange::RenameColumn {
        uid: "c_aaaaaa".parse().unwrap(),
        table: "app.new".parse().unwrap(),
        from: "old_id".into(),
        to: "new_id".into(),
        table_was: None,
    });
    assert!(creates_target(&table_rename, &target));
    assert!(creates_target(&column_rename, &target));
    assert!(!creates_target(
        &column_rename,
        &"sequence::app.new.other".parse().unwrap()
    ));
    assert!(!creates_target(
        &table_rename,
        &"sequence::app.unrelated.new_id".parse().unwrap()
    ));
    assert!(grant_matches(
        &target,
        &Surface::Table("app.new".parse().unwrap())
    ));
    assert!(!grant_matches(
        &target,
        &Surface::Table("app.other".parse().unwrap())
    ));
}

#[test]
fn named_dependency_effects_keep_raw_check_and_index_surfaces_distinct_from_shown_names() {
    const RAW: &str = "part\nline\\slash\u{200b}";
    const SHOWN: &str = r"part\nline\\slash\u{200b}";
    let table = pbps_model::TableName::new("app", "t");
    for (create, remove, surface, lookalike) in [
        (
            Change::Constraint(ConstraintChange::AddCheck {
                table: table.clone(),
                name: RAW.into(),
                constraint: pbps_model::CheckConstraint {
                    expression: "id > 0".into(),
                },
            }),
            Change::Constraint(ConstraintChange::DropCheck {
                table: table.clone(),
                name: RAW.into(),
            }),
            Surface::Check {
                table: table.clone(),
                name: RAW.into(),
            },
            Surface::Check {
                table: table.clone(),
                name: SHOWN.into(),
            },
        ),
        (
            Change::Index(IndexChange::AddIndex {
                table: table.clone(),
                name: RAW.into(),
                clustered: false,
                index: Box::new(pbps_model::Index {
                    columns: vec![pbps_model::IndexColumn::column("id")],
                    include: vec![],
                    unique: false,
                    filter: None,
                    method: Default::default(),
                    storage_parameters: Default::default(),
                    filegroup: None,
                }),
                rehearsal: None,
            }),
            Change::Index(IndexChange::DropIndex {
                table: table.clone(),
                name: RAW.into(),
            }),
            Surface::Index {
                table: table.clone(),
                name: RAW.into(),
            },
            Surface::Index {
                table: table.clone(),
                name: SHOWN.into(),
            },
        ),
    ] {
        let created = provides(&create.part_effects());
        assert!(created.contains(&surface));
        assert!(!created.contains(&lookalike));
        assert!(release(&remove.part_effects(), &surface));
        assert!(!release(&remove.part_effects(), &lookalike));
    }
}

#[test]
fn a_new_exclusion_installs_an_expression_and_a_drop_does_not() {
    let exclusion = pbps_model::ExclusionConstraint {
        method: pbps_model::IndexMethod::Btree,
        keys: vec![],
        include: vec![],
        filter: Some("room > 0".into()),
        storage_parameters: Default::default(),
        timing: pbps_model::ExclusionTiming::Immediate,
    };
    let set = |from, to| {
        Change::Constraint(ConstraintChange::SetExclusion {
            table: TableName::new("app", "t"),
            name: "no_overlap".into(),
            from,
            to,
            rehearsal: None,
        })
    };
    assert!(installs_expression(&set(
        None,
        Some(Box::new(exclusion.clone()))
    )));
    assert!(!installs_expression(&set(Some(Box::new(exclusion)), None)));
}

/// An exclusion's two halves release and make its index surface, as an index's
/// drop and add do, so the evidence's ordering reaches them (DEC-3154.1).
#[test]
fn an_exclusions_halves_release_and_provide_its_index_surface() {
    let exclusion = pbps_model::ExclusionConstraint {
        method: pbps_model::IndexMethod::Btree,
        keys: vec![],
        include: vec![],
        filter: Some("app.f(room) > 0".into()),
        storage_parameters: Default::default(),
        timing: pbps_model::ExclusionTiming::Immediate,
    };
    let half = |drop: bool| {
        Change::Constraint(ConstraintChange::SetExclusion {
            table: TableName::new("app", "t"),
            name: "no_overlap".into(),
            from: drop.then(|| Box::new(exclusion.clone())),
            to: (!drop).then(|| Box::new(exclusion.clone())),
            rehearsal: None,
        })
    };
    let surface = |name: &str| Surface::Index {
        table: TableName::new("app", "t"),
        name: name.into(),
    };
    let (dropped, added) = (half(true), half(false));
    assert!(release(&dropped.part_effects(), &surface("no_overlap")));
    assert!(!provides(&dropped.part_effects()).contains(&surface("no_overlap")));
    assert!(provides(&added.part_effects()).contains(&surface("no_overlap")));
    assert!(!release(&added.part_effects(), &surface("no_overlap")));
    assert!(!release(&dropped.part_effects(), &surface("other")));
}

/// A surface a plan tears down off a module its new binding no longer names is
/// put back after that module is gone, whichever of the surfaces it is
/// (DEC-3154.2).
#[cfg(test)]
mod departure {
    use super::*;
    use pbps_model::operation::PlanOwners;
    use pbps_model::resolver::ObjectIdentity;
    use pbps_model::{IdsFile, Index, IndexColumn, IndexKey, Schema, Table};

    fn routine(signature: &str) -> Surface {
        Surface::Module(signature.parse().unwrap())
    }

    fn bound(input: &str) -> Option<BoundSurface> {
        Some(BoundSurface {
            object: ObjectIdentity {
                class: "pg_index".into(),
                name: vec!["app".into(), "x".into()],
                signature: Vec::new(),
            },
            bindings: Vec::new(),
            managed_inputs: [routine(input)].into(),
        })
    }

    /// The edges over `steps`, as (before, after, source), for one table
    /// `app.t` the plan keeps.
    fn edges(
        steps: Vec<Change>,
        observations: &[SurfaceResolution],
    ) -> Vec<(usize, usize, Source)> {
        constrained(steps, observations)
            .unwrap()
            .into_iter()
            .map(|c| (c.before, c.after, c.source))
            .collect()
    }

    /// [`edges`], or the refusal.
    fn constrained(
        steps: Vec<Change>,
        observations: &[SurfaceResolution],
    ) -> Result<BTreeSet<Constraint>, crate::resolver::Error> {
        constrained_on(steps, observations, true)
    }

    /// [`constrained`] for an engine that can, or cannot, rewrite a generated
    /// column in place.
    fn constrained_on(
        steps: Vec<Change>,
        observations: &[SurfaceResolution],
        rewrites_generation: bool,
    ) -> Result<BTreeSet<Constraint>, crate::resolver::Error> {
        let table = TableName::new("app", "t");
        let schema = Schema {
            tables: [(table.clone(), Table::default())].into(),
            ..Default::default()
        };
        let mut ids = IdsFile::default();
        ids.columns
            .insert("c_aaaaaa".parse().unwrap(), table.column("g"));
        ids.tables.insert("t_aaaaaa".parse().unwrap(), table);
        let changes = ChangeSet {
            changes: steps
                .into_iter()
                .map(pbps_model::PlannedChange::new)
                .collect(),
        };
        let owners = PlanOwners::new(
            pbps_model::plan_names::PlanNames::of(&changes.changes, &ids).unwrap(),
            &ids,
            &ids,
        );
        let origins: Vec<_> = (0..changes.changes.len()).map(Origin::Whole).collect();
        let side = || crate::Side {
            schema: &schema,
            ids: &ids,
        };
        constraints(
            &changes,
            &origins,
            &owners,
            observations,
            side(),
            side(),
            true,
            rewrites_generation,
        )
    }

    fn drop_routine() -> Change {
        let id: ModuleId = "app.f(integer)".parse().unwrap();
        Change::Module(ModuleChange::DropModule {
            id,
            kind: pbps_model::ModuleKind::Function,
        })
    }

    /// A view's teardown precedes a retype of the column it read, on that
    /// column's own table whatever name it has by then. A retype spelled by
    /// the column's old name, on the table that took the name, is another
    /// column's (DEC-3154.1).
    #[test]
    fn a_retype_is_ordered_after_a_teardown_only_on_the_inputs_own_table() {
        let name = |table: &str| TableName::new("app", table);
        let table = |ids: &mut IdsFile, at: &str, key: &str| {
            ids.tables
                .insert(format!("t_{key}").parse().unwrap(), name(at));
            ids.columns
                .insert(format!("c_{key}").parse().unwrap(), name(at).column("g"));
        };
        let (mut before, mut after) = (IdsFile::default(), IdsFile::default());
        table(&mut before, "a", "aaaaaa");
        table(&mut before, "b", "bbbbbb");
        table(&mut after, "c", "aaaaaa");
        table(&mut after, "a", "bbbbbb");
        let view: ModuleId = "app.v".parse().unwrap();
        let seen = Some(BoundSurface {
            managed_inputs: [Surface::Column(name("a").column("g"))].into(),
            ..bound("app.f(integer)").unwrap()
        });
        let observations = [SurfaceResolution {
            surface: Surface::Module(view.clone()),
            current: seen,
            desired: None,
        }];
        let rename = |from: &str, to: &str, key: &str| {
            Change::Table(TableChange::RenameTable {
                uid: format!("t_{key}").parse().unwrap(),
                from: name(from),
                to: name(to),
                defaults: Default::default(),
            })
        };
        let retype = |at: &str, key: &str| {
            Change::Column(ColumnChange::AlterColumnType {
                uid: format!("c_{key}").parse().unwrap(),
                column: name(at).column("g"),
                from: "int".parse().unwrap(),
                to: "bigint".parse().unwrap(),
                from_nullable: true,
                to_nullable: true,
                from_collation: None,
                to_collation: None,
                through_external_partitions: false,
                using: None,
            })
        };
        let changes = ChangeSet {
            changes: [
                Change::Module(ModuleChange::DropModule {
                    id: view,
                    kind: pbps_model::ModuleKind::View,
                }),
                rename("a", "c", "aaaaaa"),
                rename("b", "a", "bbbbbb"),
                retype("c", "aaaaaa"),
                retype("a", "bbbbbb"),
            ]
            .into_iter()
            .map(pbps_model::PlannedChange::new)
            .collect(),
        };
        let owners = PlanOwners::new(
            pbps_model::plan_names::PlanNames::of(&changes.changes, &after).unwrap(),
            &before,
            &after,
        );
        let origins: Vec<_> = (0..changes.changes.len()).map(Origin::Whole).collect();
        let schema = Schema::default();
        let after_the_drop: Vec<_> = constraints(
            &changes,
            &origins,
            &owners,
            &observations,
            crate::Side {
                schema: &schema,
                ids: &before,
            },
            crate::Side {
                schema: &schema,
                ids: &after,
            },
            true,
            true,
        )
        .unwrap()
        .into_iter()
        .filter(|c| c.before == 0 && c.source == Source::Binding)
        .map(|c| c.after)
        .collect();
        // Step 3 retypes the column the view read; step 4 another table's.
        assert_eq!(after_the_drop, [3]);
    }

    #[test]
    fn every_surface_off_a_departing_routine_is_put_back_after_it_is_dropped() {
        let table = TableName::new("app", "t");
        let drop = |name: &str| {
            Change::Index(IndexChange::DropIndex {
                table: table.clone(),
                name: name.into(),
            })
        };
        let add = |name: &str| {
            Change::Index(IndexChange::AddIndex {
                table: table.clone(),
                name: name.into(),
                clustered: false,
                index: Box::new(Index {
                    columns: vec![IndexColumn {
                        key: IndexKey::Expression("app.f(id)".into()),
                        descending: false,
                        opclass: None,
                        collation: None,
                        opclass_parameters: Default::default(),
                    }],
                    include: vec![],
                    unique: false,
                    filter: None,
                    method: Default::default(),
                    storage_parameters: Default::default(),
                    filegroup: None,
                }),
                rehearsal: None,
            })
        };
        let observed = |name: &str, desired: &str| SurfaceResolution {
            surface: Surface::Index {
                table: table.clone(),
                name: name.into(),
            },
            current: bound("app.f(integer)"),
            desired: bound(desired),
        };
        // `b` and `a` move to the other overload; `c` still names the one
        // dropped, as a routine rebuilt under its own signature is named.
        let found = edges(
            vec![
                drop("a"),
                drop("b"),
                drop("c"),
                drop_routine(),
                add("a"),
                add("b"),
                add("c"),
            ],
            &[
                observed("a", "app.f(numeric)"),
                observed("b", "app.f(numeric)"),
                observed("c", "app.f(integer)"),
            ],
        );
        for create in [4, 5] {
            assert!(found.contains(&(3, create, Source::Guess)), "{found:?}");
        }
        assert!(
            !found
                .iter()
                .any(|&(before, after, _)| (before, after) == (3, 6)),
            "{found:?}"
        );
        for teardown in [0, 1, 2] {
            assert!(found.contains(&(teardown, 3, Source::Binding)), "{found:?}");
        }
    }

    /// One step lets the old routine go and binds anew, so the drop follows it
    /// and nothing puts it after the drop.
    #[test]
    fn a_surface_rewritten_in_place_is_not_put_after_the_drop() {
        let column = TableName::new("app", "t").column("g");
        let rewrite = Change::Column(ColumnChange::AlterColumnExpression {
            uid: "c_aaaaaa".parse().unwrap(),
            column: column.clone(),
            from: "app.f(1)".into(),
            to: "app.f(1.0)".into(),
        });
        let found = edges(
            vec![rewrite, drop_routine()],
            &[SurfaceResolution {
                surface: Surface::Default(column),
                current: bound("app.f(integer)"),
                desired: bound("app.f(numeric)"),
            }],
        );
        assert!(found.contains(&(0, 1, Source::Binding)), "{found:?}");
        assert!(
            !found
                .iter()
                .any(|&(before, after, _)| (before, after) == (1, 0)),
            "{found:?}"
        );
    }

    /// An expression index over `app.f(id)`, its drop and its addition.
    fn index_steps(name: &str) -> (Change, Change) {
        let table = TableName::new("app", "t");
        let drop = Change::Index(IndexChange::DropIndex {
            table: table.clone(),
            name: name.into(),
        });
        let add = Change::Index(IndexChange::AddIndex {
            table,
            name: name.into(),
            clustered: false,
            index: Box::new(Index {
                columns: vec![IndexColumn {
                    key: IndexKey::Expression("app.f(id)".into()),
                    descending: false,
                    opclass: None,
                    collation: None,
                    opclass_parameters: Default::default(),
                }],
                include: vec![],
                unique: false,
                filter: None,
                method: Default::default(),
                storage_parameters: Default::default(),
                filegroup: None,
            }),
            rehearsal: None,
        });
        (drop, add)
    }

    fn index_surface(name: &str) -> Surface {
        Surface::Index {
            table: TableName::new("app", "t"),
            name: name.into(),
        }
    }

    /// A surface the plan creates for the first time has no opening binding,
    /// and is still put after the drop of a routine its closing binding does
    /// not name, as a rebuilt one is (DEC-3222.1).
    #[test]
    fn a_new_surface_is_put_after_the_drop_of_a_routine_its_binding_does_not_name() {
        let (drop_e, add_e) = index_steps("e");
        let (_, add_n) = index_steps("n");
        let found = edges(
            vec![drop_e, drop_routine(), add_e, add_n],
            &[
                SurfaceResolution {
                    surface: index_surface("e"),
                    current: bound("app.f(integer)"),
                    desired: bound("app.f(numeric)"),
                },
                SurfaceResolution {
                    surface: index_surface("n"),
                    current: None,
                    desired: bound("app.f(numeric)"),
                },
            ],
        );
        for create in [2, 3] {
            assert!(found.contains(&(1, create, Source::Guess)), "{found:?}");
        }
    }

    /// A new surface whose closing binding names the routine the plan drops,
    /// as one rebuilt under its own signature is named, is not put after the
    /// drop; nor is one when the plan drops no routine.
    #[test]
    fn a_new_surface_bound_to_the_dropped_routine_or_beside_no_drop_takes_no_edge() {
        let (_, add_n) = index_steps("n");
        let new = |desired: &str| SurfaceResolution {
            surface: index_surface("n"),
            current: None,
            desired: bound(desired),
        };
        let found = edges(
            vec![drop_routine(), add_n.clone()],
            &[new("app.f(integer)")],
        );
        assert!(
            !found
                .iter()
                .any(|&(before, after, _)| (before, after) == (0, 1)),
            "{found:?}"
        );
        let (drop_u, _) = index_steps("u");
        let found = edges(vec![drop_u, add_n], &[new("app.f(numeric)")]);
        assert!(
            !found.iter().any(|&(_, _, source)| source == Source::Guess),
            "{found:?}"
        );
    }

    /// A generated column's rebinding that keeps its text, and the drop of
    /// `app.f(integer)` if `drops`, observed off `app.f(integer)` and onto
    /// `closing`.
    fn rebinding(
        drops: bool,
        closing: &str,
        rewrites: bool,
    ) -> Result<BTreeSet<Constraint>, crate::resolver::Error> {
        let column = TableName::new("app", "t").column("g");
        let mut steps = vec![Change::Column(ColumnChange::AlterColumnExpression {
            uid: "c_aaaaaa".parse().unwrap(),
            column: column.clone(),
            from: "app.f(id)".into(),
            to: "app.f(id)".into(),
        })];
        if drops {
            steps.push(drop_routine());
        }
        constrained_on(
            steps,
            &[SurfaceResolution {
                surface: Surface::Default(column),
                current: bound("app.f(integer)"),
                desired: bound(closing),
            }],
            rewrites,
        )
    }

    /// The one statement that rebinds a generated column in place cannot run
    /// on either side of the drop of the routine it lets go of, so the plan is
    /// refused by name before any rehearsal (DEC-3222.1).
    #[test]
    fn a_generated_column_rebound_in_place_across_its_routines_drop_is_refused() {
        let refused = rebinding(true, "app.f(numeric)", true).unwrap_err();
        assert_eq!(
            refused,
            crate::resolver::Error::RebindAcrossDrop {
                column: Box::new(TableName::new("app", "t").column("g")),
                module: Box::new("app.f(integer)".parse().unwrap()),
            }
        );
        let said = refused.to_string();
        assert!(
            said.starts_with(
                "generated column app.t.g is rebound in place while this plan drops app.f(integer)"
            ),
            "{said}"
        );
    }

    /// Negatives: a rebinding in place beside no drop, and one whose closing
    /// binding still names the routine the plan drops, are planned. So is one
    /// that changes its text (`a_surface_rewritten_in_place_is_not_put_after_the_drop`).
    /// On an engine with no in-place rewrite the step is refused by the
    /// connected run's own check, which names the missing statement, so the
    /// resolver does not answer for it.
    #[test]
    fn a_rebinding_in_place_beside_no_drop_or_still_bound_to_the_routine_is_planned() {
        rebinding(false, "app.f(numeric)", true).unwrap();
        rebinding(true, "app.f(integer)", true).unwrap();
        rebinding(true, "app.f(numeric)", false).unwrap();
    }
}
