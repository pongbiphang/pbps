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
use pbps_model::resolver::{BoundSurface, ObjectIdentity, OrderReason, Surface, SurfaceResolution};
use pbps_model::{Change, ChangeSet, GrantTarget, ModuleId, RoutineId, Uid, ValueSource};
use std::collections::{BTreeMap, BTreeSet};

// Model facts classify every Change kind. This consumer selects the binding
// surfaces it provides; scheduling and containment remain graph policy.
fn provides(parts: &[PartEffect<'_>]) -> BTreeSet<Surface> {
    parts.iter().filter_map(provided).collect()
}

/// The binding surface one fact makes, if any.
#[allow(clippy::wildcard_enum_match_arm)]
fn provided(fact: &PartEffect<'_>) -> Option<Surface> {
    match (&fact.part, fact.effect) {
        (DependencyPart::Table(table), Effect::Created) => Some(Surface::Table((*table).clone())),
        (DependencyPart::Column(column), Effect::Created) => Some(Surface::Column(column.clone())),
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
    }
}

/// Whether a step rewrites `surface` in place: one statement lets the old
/// binding go and binds anew, with no teardown in between. That is the
/// model's `Rewritten`: a generated column's new expression, a partition's own
/// default from one expression to another, and a module edit that replaces
/// the module in place (DEC-3222.1, DEC-3438.1).
fn rewrites(parts: &[PartEffect<'_>], surface: &Surface) -> bool {
    parts
        .iter()
        .any(|fact| fact.effect == Effect::Rewritten && provided(fact).as_ref() == Some(surface))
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
    names: Names<'_>,
) -> BTreeSet<Constraint> {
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
    // Collected once for every observation, so the put-after-drop edges below
    // are bounded by the pairs that match (#3222 review).
    let departing = Departing::new(&parts, observations);
    // The opening binding of each surface the base holds, with its table and
    // the steps that release it, under the spelling the plan leaves it: the
    // closing binding there is paired with it below. Only an opening address
    // is carried forward. A surface the base does not hold is already named
    // by its final address, which a table name taken over by another table
    // would carry to the renamed table's (#3222 review).
    let mut opened: BTreeMap<Surface, Vec<Opened<'_>>> = BTreeMap::new();
    for observation in observations {
        let Some(current) = &observation.current else {
            continue;
        };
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
        for input in &current.managed_inputs {
            let later = super::prepare::forward(input, &base_names, desired.ids);
            let input_owner = table_of(input).and_then(|t| base_names.table_uid(t));
            let column = match input {
                Surface::Column(c) => base_names.column_uid(c),
                _ => None,
            };
            for (i, facts) in parts.iter().enumerate() {
                // A column is the one its recorded UID names where the step
                // records one too: another column renamed onto its name is
                // not it (#3222 review round 5).
                let invalidated = match (column, column_uid(steps[i])) {
                    (Some(column), Some(step)) => column == step && redefines_column(facts),
                    _ => names_object(owners[i].as_ref(), input_owner, input, &later, |s| {
                        super::prepare::invalidates(facts, s)
                    }),
                };
                if !invalidated {
                    continue;
                }
                // PostgreSQL keeps a generated column's dependency on a
                // column it reads across that column's rename (by attnum;
                // measured on 18.7), so its rewrite in place need not run
                // first: it binds the names in force when it runs, which
                // the closing binding's edges order (DEC-3222.1).
                let renamed = matches!(input, Surface::Column(_))
                    && matches!(steps[i], Change::Column(ColumnChange::RenameColumn { .. }));
                for &drop in &removes {
                    let rewrite = matches!(
                        steps[drop],
                        Change::Column(ColumnChange::AlterColumnExpression { .. })
                    );
                    if drop != i && !(renamed && rewrite) {
                        state(drop, i, Source::Binding, OrderReason::Binding);
                    }
                }
            }
        }
        opened.entry(final_spelling).or_default().push(Opened {
            owner: base_owner,
            current,
            removes,
        });
    }
    for observation in observations {
        let Some(wanted) = &observation.desired else {
            continue;
        };
        let surface = &observation.surface;
        let desired_owner = table_of(surface).and_then(|t| desired_names.table_uid(t));
        let creates: Vec<_> = made
            .iter()
            .enumerate()
            .filter(|&(i, s)| s.contains(surface) && owned(i, desired_owner))
            .map(|(i, _)| i)
            .collect();
        for input in &wanted.managed_inputs {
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
        // Where no step makes this surface, or the plan removes no module, no
        // edge can follow: the bindings are not scanned (#3222 review round 7).
        if creates.is_empty() || departing.is_empty() {
            continue;
        }
        // A routine the plan drops is there for an expression to bind until
        // it is gone, and then it cannot be dropped. So every step that
        // creates or rewrites a surface runs after the drop of a routine its
        // text could bind instead of the one its closing binding names: one
        // of the same name, in the same schema or, both on the surface's
        // write path, in another, which an unqualified call reaches. That
        // holds for a surface torn down off it and put back (DEC-3154.2), one
        // the plan creates for the first time, which has no opening binding
        // to tell, and one rewritten in place from text that never bound the
        // routine (DEC-3222.1). A surface torn down off a module the plan
        // drops, of any kind, which its opening binding names and its closing
        // one does not, is put back after that drop too: its text reached the
        // module (DEC-3154.2).
        // Not a step that lets go of the routine, being a rewrite whose
        // opening binding names it: the binding edges above put that step
        // before the drop, so a guess the other way would close a cycle. A
        // routine the plan makes again under its own signature is dropped too:
        // rebuilt, it may no longer take the calls it took, as when it loses a
        // default. Where unsure, the edge is drawn; it only orders, and the
        // rehearsal answers the rest (#3222 review round 7).
        //
        // Preferred, not required: a plan can state a surface twice, a
        // partition's own default after its parent's, and then the first
        // creation runs before a release that the drop waits for. Its text
        // bound elsewhere or the engine refuses the plan, as without this edge.
        //
        // The closing binding and the creations are the surface's under its
        // final address, on the table that holds it there. Its opening
        // binding is the one carried there from the same table: a new table
        // that takes a renamed one's name holds new surfaces.
        let openings: Vec<_> = opened
            .get(surface)
            .into_iter()
            .flatten()
            .filter(|o| same_table(o.owner, desired_owner))
            .collect();
        let reach = Reach {
            home: home(surface),
            names,
        };
        let torn_down = openings
            .iter()
            .filter(|o| !o.removes.is_empty())
            .flat_map(|o| departing.named_by(o.current))
            .filter(|&(_, id)| !names_module(wanted, id));
        let dropped: BTreeSet<_> = overloads_dropped(&departing, wanted, reach)
            .into_iter()
            .chain(torn_down)
            .collect();
        for (drop, id) in dropped {
            // A step that releases the surface, or rewrites it in place,
            // while its opening binding names this routine. Of these, the
            // ones that release it are exactly the steps the binding edges
            // put before this drop.
            let lets_go = |create: usize| {
                openings.iter().any(|o| {
                    names_module(o.current, id)
                        && (o.removes.contains(&create) || rewrites(&parts[create], surface))
                })
            };
            for &create in creates
                .iter()
                .filter(|&&create| create != drop && !lets_go(create))
            {
                state(drop, create, Source::Guess, OrderReason::Binding);
            }
        }
    }
    edges
}

/// A surface the base holds: its table, its opening binding, and the steps
/// that release it.
struct Opened<'a> {
    owner: Option<&'a Uid>,
    current: &'a BoundSurface,
    removes: Vec<usize>,
}

/// Every module a plan's steps touch with an effect `wanted` accepts, with
/// the step.
#[allow(clippy::wildcard_enum_match_arm)]
fn modules<'a>(
    parts: &'a [Vec<PartEffect<'_>>],
    wanted: fn(Effect) -> bool,
) -> impl Iterator<Item = (usize, &'a ModuleId)> {
    parts.iter().enumerate().flat_map(move |(step, facts)| {
        facts
            .iter()
            .filter_map(move |fact| match (&fact.part, fact.effect) {
                (DependencyPart::Module { id, .. }, effect) if wanted(effect) => Some((step, *id)),
                _ => None,
            })
            .collect::<Vec<_>>()
    })
}

/// A routine the plan removes, the step that drops it, and the identity the
/// resolver observed it under, where it did.
#[derive(Clone, Copy)]
struct Departure<'a> {
    drop: usize,
    id: &'a ModuleId,
    routine: &'a RoutineId,
    object: Option<&'a ObjectIdentity>,
}

/// The modules the plan removes, for the two questions asked of them. They
/// keep separate indexes: the first is exact and covers every kind of module,
/// the second is by name and covers routines only (DEC-3222.1).
struct Departing<'a> {
    /// Every module, by identity, with the steps that drop it: what an
    /// opening binding names (DEC-3154.2).
    modules: BTreeMap<&'a ModuleId, Vec<usize>>,
    /// The routines, by the name their overloads share, without its schema.
    by_name: BTreeMap<&'a str, Vec<Departure<'a>>>,
    /// By the last name part of their observed identity. An overload the
    /// plan does not manage is no managed input of a binding, only its
    /// target, which these share.
    by_target: BTreeMap<&'a str, Vec<Departure<'a>>>,
}

impl<'a> Departing<'a> {
    /// A routine the plan makes again under its own signature departs too:
    /// its definition is never parsed, so whether the rebuilt routine still
    /// takes the calls it took, such as through a default it loses, is not
    /// known, and an edge only orders (DEC-3222.1).
    #[allow(clippy::wildcard_enum_match_arm)]
    fn new(parts: &'a [Vec<PartEffect<'_>>], observations: &'a [SurfaceResolution]) -> Self {
        let observed: BTreeMap<_, _> = observations
            .iter()
            .filter_map(|o| Some((&o.surface, &o.current.as_ref()?.object)))
            .collect();
        let mut departing = Self {
            modules: BTreeMap::new(),
            by_name: BTreeMap::new(),
            by_target: BTreeMap::new(),
        };
        for (drop, id) in modules(parts, |e| e == Effect::Removed) {
            departing.modules.entry(id).or_default().push(drop);
            let ModuleId::Routine(routine) = id else {
                continue;
            };
            let object = observed.get(&Surface::Module(id.clone())).copied();
            let departure = Departure {
                drop,
                id,
                routine,
                object,
            };
            departing
                .by_name
                .entry(&routine.name.name)
                .or_default()
                .push(departure);
            if let Some(object) = object
                && let Some((name, _)) = object.name.split_last()
            {
                departing
                    .by_target
                    .entry(name.as_str())
                    .or_default()
                    .push(departure);
            }
        }
        departing
    }

    fn is_empty(&self) -> bool {
        self.modules.is_empty()
    }

    /// The drops of the departing modules `binding` names, of any kind.
    #[allow(clippy::wildcard_enum_match_arm)]
    fn named_by(&self, binding: &BoundSurface) -> Vec<(usize, &'a ModuleId)> {
        binding
            .managed_inputs
            .iter()
            .filter_map(|input| match input {
                Surface::Module(id) => self.modules.get_key_value(id),
                _ => None,
            })
            .flat_map(|(&id, drops)| drops.iter().map(move |&drop| (drop, id)))
            .collect()
    }
}

/// The engine's rules for what an unqualified name can bind instead of what
/// it bound (DEC-3222.1).
#[derive(Clone, Copy)]
pub(super) struct Names<'a> {
    /// Whether a name in an object of schema `from` reaches schema `to`
    /// (`Dialect::name_reaches`).
    pub reaches: &'a dyn Fn(&str, &str) -> bool,
    /// Whether a name bound to a target of catalog class `bound` could bind
    /// a same-named object of class `other` (`Dialect::may_bind_instead`).
    pub rivals: &'a dyn Fn(&str, &str) -> bool,
    /// Whether a binding, by its node and path, was chosen by looking a name
    /// up (`Dialect::resolved_by_name`); one the engine only recorded is no
    /// call.
    pub by_name: &'a dyn Fn(&str, &[String]) -> bool,
}

#[cfg(test)]
impl Names<'static> {
    /// A name reaches its own schema and binds its own class only.
    pub(super) const EXACT: Self = Self {
        reaches: &same,
        rivals: &same,
        by_name: &|_, _| true,
    };
}

#[cfg(test)]
fn same(a: &str, b: &str) -> bool {
    a == b
}

/// The schema a surface's unqualified names are looked up from, and the
/// engine's rules for what such a name binds.
#[derive(Clone, Copy)]
struct Reach<'a> {
    home: Option<&'a str>,
    names: Names<'a>,
}

impl Reach<'_> {
    /// Whether a call that bound a name in schema `bound` could bind a
    /// routine of that name in schema `other` instead: the same schema, or
    /// both on the surface's write path (DEC-3222.1).
    fn shares(&self, bound: &str, other: &str) -> bool {
        bound == other
            || self.home.is_some_and(|home| {
                (self.names.reaches)(home, bound) && (self.names.reaches)(home, other)
            })
    }
}

/// The schema of the object that holds a surface.
fn home(surface: &Surface) -> Option<&str> {
    match surface {
        Surface::Namespace(schema) => Some(schema),
        Surface::Module(id) => Some(id.schema()),
        Surface::Type(name) => Some(name.schema()),
        Surface::Table(_)
        | Surface::Column(_)
        | Surface::Default(_)
        | Surface::Check { .. }
        | Surface::Index { .. } => table_of(surface).map(|table| table.schema.as_str()),
    }
}

/// The exact targets of one group of calls, as many as tell "a target other
/// than this object" apart: two distinct ones are enough.
struct Targets<'a> {
    first: &'a ObjectIdentity,
    second: Option<&'a ObjectIdentity>,
}

impl<'a> Targets<'a> {
    fn add(&mut self, target: &'a ObjectIdentity) {
        if self.first != target && self.second.is_none() {
            self.second = Some(target);
        }
    }

    /// Whether some call of the group has a target other than `object`.
    fn other_than(&self, object: &ObjectIdentity) -> bool {
        self.first != object || self.second.is_some()
    }
}

/// The drops of routines `binding` could have bound instead of one it names:
/// routines of the same name, in the same schema or in another that a call
/// from the surface reaches as well, which the plan removes. A named routine
/// the plan manages is a managed input; one it does not is known by the
/// target alone, of the name the departing routine was observed under and of
/// a class whose name binds a routine instead, as a type's `t(x)` does
/// (#3222 review).
///
/// The answer depends on a call's name, its schema and, for a target, its
/// class, not on its signature. Calls are grouped by that key first and each
/// bucket of departures is scanned once per group, so the work follows the
/// groups and the departures, not the number of overloads called.
#[allow(clippy::wildcard_enum_match_arm)]
fn overloads_dropped<'a>(
    departing: &Departing<'a>,
    binding: &BoundSurface,
    reach: Reach<'_>,
) -> BTreeSet<(usize, &'a ModuleId)> {
    let mut found = BTreeSet::new();
    if departing.by_name.is_empty() && departing.by_target.is_empty() {
        return found;
    }
    let managed: BTreeSet<(&str, &str)> = binding
        .managed_inputs
        .iter()
        .filter_map(|input| match input {
            Surface::Module(ModuleId::Routine(routine)) => {
                Some((routine.name.name.as_str(), routine.name.schema.as_str()))
            }
            _ => None,
        })
        .collect();
    for (name, schema) in managed {
        let Some(departures) = departing.by_name.get(name) else {
            continue;
        };
        found.extend(
            departures
                .iter()
                .filter(|d| reach.shares(schema, &d.routine.name.schema))
                .map(|d| (d.drop, d.id)),
        );
    }
    let mut groups: BTreeMap<(&str, &str, &str), Targets<'_>> = BTreeMap::new();
    for call in &binding.bindings {
        if !(reach.names.by_name)(&call.node, &call.path) {
            continue;
        }
        let target = &call.target;
        let Some((name, qualifier)) = target.name.split_last() else {
            continue;
        };
        let Some(schema) = qualifier.last() else {
            continue;
        };
        let key = (name.as_str(), schema.as_str(), target.class.as_str());
        groups
            .entry(key)
            .and_modify(|group| group.add(target))
            .or_insert(Targets {
                first: target,
                second: None,
            });
    }
    for ((name, schema, class), targets) in groups {
        let Some(departures) = departing.by_target.get(name) else {
            continue;
        };
        found.extend(
            departures
                .iter()
                .filter(|d| {
                    d.object.is_some_and(|object| {
                        targets.other_than(object)
                            && (reach.names.rivals)(class, &object.class)
                            && reach.shares(schema, &d.routine.name.schema)
                    })
                })
                .map(|d| (d.drop, d.id)),
        );
    }
    found.retain(|&(_, id)| !names_module(binding, id));
    found
}

fn names_module(binding: &BoundSurface, id: &ModuleId) -> bool {
    binding
        .managed_inputs
        .contains(&Surface::Module(id.clone()))
}

/// The column a column step is about, by its recorded UID.
#[allow(clippy::wildcard_enum_match_arm)]
fn column_uid(c: &Change) -> Option<&Uid> {
    match c {
        Change::Column(
            ColumnChange::AddColumn { uid, .. }
            | ColumnChange::DropColumn { uid, .. }
            | ColumnChange::RenameColumn { uid, .. }
            | ColumnChange::AlterColumnType { uid, .. }
            | ColumnChange::AlterColumnNullability { uid, .. }
            | ColumnChange::AlterColumnDefault { uid, .. }
            | ColumnChange::AlterColumnExpression { uid, .. }
            | ColumnChange::AlterColumnNumbering { uid, .. }
            | ColumnChange::SetColumnDeprecated { uid, .. },
        ) => Some(uid),
        _ => None,
    }
}

/// Whether a step's facts redefine a column, as
/// [`super::prepare::invalidates`] asks of one named by its spelling.
fn redefines_column(facts: &[PartEffect<'_>]) -> bool {
    facts.iter().any(|fact| {
        matches!(
            (&fact.part, fact.effect),
            (DependencyPart::Column(_), Effect::Redefined(field))
                if field != pbps_model::ColumnField::Deprecated
        )
    })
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
            .into_iter()
            .map(|c| (c.before, c.after, c.source))
            .collect()
    }

    /// The constraints [`edges`] lists.
    fn constrained(steps: Vec<Change>, observations: &[SurfaceResolution]) -> BTreeSet<Constraint> {
        let schema = Schema {
            tables: [(TableName::new("app", "t"), Table::default())].into(),
            ..Default::default()
        };
        let origins: Vec<_> = (0..steps.len()).map(Origin::Whole).collect();
        constrained_in(&schema, steps, &origins, observations, Names::EXACT)
    }

    /// [`constrained`] over `schema`, on both sides, and `origins`, where a
    /// name binds as `names` says.
    fn constrained_in(
        schema: &Schema,
        steps: Vec<Change>,
        origins: &[Origin],
        observations: &[SurfaceResolution],
        names: Names<'_>,
    ) -> BTreeSet<Constraint> {
        let table = TableName::new("app", "t");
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
        let side = || crate::Side { schema, ids: &ids };
        constraints(
            &changes,
            origins,
            &owners,
            observations,
            side(),
            side(),
            true,
            names,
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
            Names::EXACT,
        )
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

    /// A generated column's rebinding that keeps its text, observed off
    /// `opening` and onto `closing`, and the drop of `opening` if `drops`.
    fn rebinding(opening: &str, closing: &str, drops: bool) -> Vec<(usize, usize, Source)> {
        let column = TableName::new("app", "t").column("g");
        let mut steps = vec![Change::Column(ColumnChange::AlterColumnExpression {
            uid: "c_aaaaaa".parse().unwrap(),
            column: column.clone(),
            from: "app.f(id)".into(),
            to: "app.f(id)".into(),
        })];
        if drops {
            steps.push(drop_module(opening, pbps_model::ModuleKind::Function));
        }
        edges(
            steps,
            &[SurfaceResolution {
                surface: Surface::Default(column),
                current: bound(opening),
                desired: bound(closing),
            }],
        )
    }

    /// A generated column rebound in place, keeping its text, across the drop
    /// of the routine its opening binding names is planned, not refused: that
    /// binding is the one captured when the column was written (DEC-612.2), so
    /// it cannot tell whether the unchanged text binds the routine again now.
    /// The rewrite runs before the drop, by the binding edge, nothing puts it
    /// after, and the rehearsal answers for an order that still fails
    /// (DEC-3222.1). The second pair is #3222 review round 6's case: the
    /// column records `app.f(numeric)`, `app.f(integer)` was added before this
    /// plan, and the unchanged text already binds it, so the rewrite and then
    /// the drop apply.
    #[test]
    fn a_generated_column_rebound_in_place_across_its_routines_drop_is_left_to_the_rehearsal() {
        for (opening, closing) in [
            ("app.f(integer)", "app.f(numeric)"),
            ("app.f(numeric)", "app.f(integer)"),
        ] {
            let found = rebinding(opening, closing, true);
            assert!(found.contains(&(0, 1, Source::Binding)), "{found:?}");
            assert_eq!(guesses(&found), [], "{found:?}");
        }
    }

    /// Negatives: beside no drop the rebinding takes no edge, and one whose
    /// closing binding still names the routine dropped takes only the binding
    /// edge.
    #[test]
    fn a_rebinding_in_place_beside_no_drop_or_still_bound_to_the_routine_takes_no_guess() {
        assert_eq!(rebinding("app.f(integer)", "app.f(numeric)", false), []);
        let found = rebinding("app.f(integer)", "app.f(integer)", true);
        assert!(found.contains(&(0, 1, Source::Binding)), "{found:?}");
        assert_eq!(guesses(&found), [], "{found:?}");
    }

    fn module(kind: pbps_model::ModuleKind) -> Box<pbps_model::Module> {
        Box::new(pbps_model::Module {
            kind,
            description: None,
            options: Default::default(),
            definition: String::new(),
        })
    }

    fn drop_module(id: &str, kind: pbps_model::ModuleKind) -> Change {
        Change::Module(ModuleChange::DropModule {
            id: id.parse().unwrap(),
            kind,
        })
    }

    fn create_module(id: &str, kind: pbps_model::ModuleKind) -> Change {
        Change::Module(ModuleChange::CreateModule {
            id: id.parse().unwrap(),
            module: module(kind),
        })
    }

    fn guesses(found: &[(usize, usize, Source)]) -> Vec<(usize, usize)> {
        found
            .iter()
            .filter(|&&(_, _, source)| source == Source::Guess)
            .map(|&(before, after, _)| (before, after))
            .collect()
    }

    /// A partition's own default rewritten from one expression to another, or
    /// a module edited in place (an `AlterModule` whose edit is `Replace`),
    /// lets its old binding go in its one step, so the drop of the routine it
    /// leaves follows it, and nothing puts it after that drop (#3222 review,
    /// finding 1). The same default set where the partition had none is a
    /// creation, and is put after the drop.
    #[test]
    fn a_surface_rewritten_in_place_by_any_step_is_not_put_after_the_drop() {
        let partition = TableName::new("app", "t");
        let default = |from: Option<&str>| {
            Change::Partition(PartitionChange::SetPartitionDefault {
                uid: "t_aaaaaa".parse().unwrap(),
                table: partition.clone(),
                parent: TableName::new("app", "p"),
                column: "g".into(),
                from: from.map(Into::into),
                to: Some("app.f(id)".into()),
                fallback: None,
            })
        };
        let observed = |surface: Surface| SurfaceResolution {
            surface,
            current: bound("app.f(integer)"),
            desired: bound("app.f(numeric)"),
        };
        let on_default = [observed(Surface::Default(partition.column("g")))];
        let found = edges(
            vec![default(Some("app.f(id)")), drop_routine()],
            &on_default,
        );
        assert_eq!(guesses(&found), [], "{found:?}");
        let found = edges(vec![default(None), drop_routine()], &on_default);
        assert_eq!(guesses(&found), [(1, 0)], "{found:?}");

        let view = pbps_model::ModuleKind::View;
        let edit = Change::Module(ModuleChange::AlterModule {
            id: "app.v".parse().unwrap(),
            module: module(view),
            edit: pbps_model::ModuleEdit::Replace,
            restate: Default::default(),
        });
        let on_view = [observed(routine("app.v"))];
        let found = edges(vec![edit, drop_routine()], &on_view);
        assert_eq!(guesses(&found), [], "{found:?}");
        let found = edges(
            vec![
                drop_module("app.v", view),
                drop_routine(),
                create_module("app.v", view),
            ],
            &on_view,
        );
        assert!(guesses(&found).contains(&(1, 2)), "{found:?}");
    }

    /// Only the drop of an overload of a routine the closing binding names is
    /// one the creation must follow. The drop half of a view's rebuild and the
    /// drop of an unrelated routine are not (#3222 review, finding 2). The drop
    /// half of an overload's rebuild under its own signature is: its
    /// definition is never parsed, so whether `app.f(text)` takes `f(id)`
    /// once rebuilt is not known, and the edge only orders (round 7).
    #[test]
    fn only_a_removed_overload_of_the_bound_routine_puts_a_creation_after_its_drop() {
        let (drop_e, add_e) = index_steps("e");
        let function = pbps_model::ModuleKind::Function;
        let view = pbps_model::ModuleKind::View;
        let found = edges(
            vec![
                drop_e,
                drop_module("app.v", view),
                drop_module("app.g(integer)", function),
                drop_module("app.f(text)", function),
                drop_routine(),
                create_module("app.v", view),
                create_module("app.f(text)", function),
                add_e,
            ],
            &[SurfaceResolution {
                surface: index_surface("e"),
                current: bound("app.f(integer)"),
                desired: bound("app.f(numeric)"),
            }],
        );
        assert_eq!(guesses(&found), [(3, 7), (4, 7)], "{found:?}");
    }

    /// Edges are drawn per matching pair: many routine drops beside many new
    /// surfaces, none bound to an overload of what is dropped, give none
    /// (#3222 review, finding 3); one overload's drop gives one per creation.
    #[test]
    fn routine_drops_beside_unrelated_creations_take_no_edges() {
        let function = pbps_model::ModuleKind::Function;
        let mut steps: Vec<_> = (0..40)
            .map(|i| drop_module(&format!("app.r{i}(integer)"), function))
            .collect();
        let mut observations = Vec::new();
        for i in 0..40 {
            let name = format!("n{i}");
            steps.push(index_steps(&name).1);
            observations.push(SurfaceResolution {
                surface: index_surface(&name),
                current: None,
                desired: bound("app.f(numeric)"),
            });
        }
        let found = edges(steps.clone(), &observations);
        assert_eq!(guesses(&found), [], "{found:?}");
        steps.push(drop_routine());
        let found = edges(steps, &observations);
        assert_eq!(
            guesses(&found),
            (40..80).map(|create| (80, create)).collect::<Vec<_>>(),
            "{found:?}"
        );
    }

    /// A column rebound in place beside the drop of an overload of a routine
    /// its closing binding names, of another routine its opening binding
    /// names, or beside a rebuild of its routine under its own signature, is
    /// planned with the rewrite before each drop of a routine its opening
    /// binding names, and no guess after any (DEC-3222.1).
    #[test]
    fn a_rebinding_in_place_runs_before_every_drop_its_opening_binding_names() {
        let column = TableName::new("app", "t").column("g");
        let function = pbps_model::ModuleKind::Function;
        let rewrite = Change::Column(ColumnChange::AlterColumnExpression {
            uid: "c_aaaaaa".parse().unwrap(),
            column: column.clone(),
            from: "app.f(id) + app.h(id)".into(),
            to: "app.f(id) + app.h(id)".into(),
        });
        let opening = Some(BoundSurface {
            managed_inputs: [
                routine("app.f(integer)"),
                routine("app.h(integer)"),
                routine("app.k(integer)"),
            ]
            .into(),
            ..bound("app.f(integer)").unwrap()
        });
        let observed = |closing: &str| {
            [SurfaceResolution {
                surface: Surface::Default(column.clone()),
                current: opening.clone(),
                desired: Some(BoundSurface {
                    managed_inputs: [routine(closing), routine("app.h(numeric)")].into(),
                    ..bound(closing).unwrap()
                }),
            }]
        };
        // The closing binding keeps `app.f(integer)` and moves to
        // `app.h(numeric)`, off the `app.h(integer)` the plan drops.
        let found = edges(
            vec![rewrite.clone(), drop_module("app.h(integer)", function)],
            &observed("app.f(integer)"),
        );
        assert!(found.contains(&(0, 1, Source::Binding)), "{found:?}");
        assert_eq!(guesses(&found), [], "{found:?}");
        // `app.g(integer)` is named by neither binding, `app.k(integer)` by the
        // opening one only, and `app.f(integer)` is rebuilt.
        let found = edges(
            vec![
                rewrite.clone(),
                drop_module("app.g(integer)", function),
                drop_module("app.k(integer)", function),
                drop_routine(),
                create_module("app.f(integer)", function),
            ],
            &observed("app.f(numeric)"),
        );
        assert!(found.contains(&(0, 2, Source::Binding)), "{found:?}");
        assert!(!found.contains(&(0, 1, Source::Binding)), "{found:?}");
        assert_eq!(guesses(&found), [], "{found:?}");
    }

    /// No routine: the binding of a surface whose text calls none.
    fn unbound() -> Option<BoundSurface> {
        Some(BoundSurface {
            managed_inputs: BTreeSet::new(),
            ..bound("app.f(integer)").unwrap()
        })
    }

    /// A step that rewrites a surface in place from text that never bound the
    /// dropped routine onto a call its overload answers is put after the
    /// drop, as a creation is: a partition's own default from `0` to
    /// `app.f(2)`, a generated column from `id + 1` to `app.f(id)`, and the
    /// installation of a new table's generated column over its placeholder
    /// (DEC-1503.5). Before the drop, its new text could bind the routine
    /// being dropped (#3222 review round 2, finding 1).
    #[test]
    fn a_rewrite_from_text_that_never_bound_the_routine_is_put_after_its_drop() {
        let column = TableName::new("app", "t").column("g");
        let onto_the_overload = |current| {
            [SurfaceResolution {
                surface: Surface::Default(column.clone()),
                current,
                desired: bound("app.f(numeric)"),
            }]
        };
        let default = Change::Partition(PartitionChange::SetPartitionDefault {
            uid: "t_aaaaaa".parse().unwrap(),
            table: TableName::new("app", "t"),
            parent: TableName::new("app", "p"),
            column: "g".into(),
            from: Some("0".into()),
            to: Some("app.f(2)".into()),
            fallback: None,
        });
        let found = edges(vec![default, drop_routine()], &onto_the_overload(unbound()));
        assert_eq!(guesses(&found), [(1, 0)], "{found:?}");

        let rewrite = |from: &str| {
            Change::Column(ColumnChange::AlterColumnExpression {
                uid: "c_aaaaaa".parse().unwrap(),
                column: column.clone(),
                from: from.into(),
                to: "app.f(id)".into(),
            })
        };
        let found = edges(
            vec![rewrite("id + 1"), drop_routine()],
            &onto_the_overload(unbound()),
        );
        assert_eq!(guesses(&found), [(1, 0)], "{found:?}");

        // The new table's CREATE carries the placeholder, and the installation
        // from the same logical change binds the declared text: only the
        // installation makes the closing binding, and only it is put after.
        let generated = |expression: &str| {
            let mut spec = pbps_model::Column::new("integer".parse().unwrap());
            spec.value_source = ValueSource::Generated(pbps_model::Generated {
                expression: expression.into(),
                stored: true,
            });
            Table {
                columns: [("g".into(), spec)].into(),
                ..Default::default()
            }
        };
        let schema = Schema {
            tables: [(TableName::new("app", "t"), generated("app.f(id)"))].into(),
            ..Default::default()
        };
        let create = Change::Table(TableChange::CreateTable {
            uid: "t_aaaaaa".parse().unwrap(),
            name: TableName::new("app", "t"),
            table: Box::new(generated("NULL::integer")),
            beside_default: None,
            moves_at_most: None,
        });
        let found: Vec<_> = constrained_in(
            &schema,
            vec![drop_routine(), create, rewrite("NULL::integer")],
            &[Origin::Whole(0), Origin::SplitPart(1), Origin::SplitPart(1)],
            &onto_the_overload(None),
            Names::EXACT,
        )
        .into_iter()
        .map(|c| (c.before, c.after, c.source))
        .collect();
        assert_eq!(guesses(&found), [(0, 2)], "{found:?}");
    }

    /// A rewrite whose opening binding names the dropped routine lets go of
    /// it: the binding edges put it before the drop, and no guess puts it
    /// after, so no pair of steps is ordered both ways. A creation beside it
    /// is still put after the drop (#3222 review round 2, finding 2).
    #[test]
    fn a_step_letting_go_of_the_routine_is_never_also_put_after_its_drop() {
        let table = TableName::new("app", "t");
        let (drop_e, add_e) = index_steps("e");
        let (_, add_n) = index_steps("n");
        let observed = |surface: Surface, current| SurfaceResolution {
            surface,
            current,
            desired: bound("app.f(numeric)"),
        };
        let steps = vec![
            // 0: a generated column rewritten off `app.f(integer)`.
            Change::Column(ColumnChange::AlterColumnExpression {
                uid: "c_aaaaaa".parse().unwrap(),
                column: table.column("g"),
                from: "app.f(id)".into(),
                to: "app.f((id)::numeric)".into(),
            }),
            // 1: a partition's own default released to the parent's,
            // which both lets go of the old binding and rewrites the surface.
            Change::Partition(PartitionChange::SetPartitionDefault {
                uid: "t_aaaaaa".parse().unwrap(),
                table: table.clone(),
                parent: TableName::new("app", "p"),
                column: "k".into(),
                from: Some("app.f(2)".into()),
                to: None,
                fallback: Some("app.f(2.0)".into()),
            }),
            // 2: a partition's own default rewritten off it.
            Change::Partition(PartitionChange::SetPartitionDefault {
                uid: "t_aaaaaa".parse().unwrap(),
                table: table.clone(),
                parent: TableName::new("app", "p"),
                column: "m".into(),
                from: Some("app.f(3)".into()),
                to: Some("app.f(3.0)".into()),
                fallback: None,
            }),
            drop_e,
            drop_routine(),
            add_e,
            add_n,
        ];
        let found = edges(
            steps,
            &[
                observed(Surface::Default(table.column("g")), bound("app.f(integer)")),
                observed(Surface::Default(table.column("k")), bound("app.f(integer)")),
                observed(Surface::Default(table.column("m")), bound("app.f(integer)")),
                observed(index_surface("e"), bound("app.f(integer)")),
                observed(index_surface("n"), None),
            ],
        );
        assert_eq!(guesses(&found), [(4, 5), (4, 6)], "{found:?}");
        for released in [0, 1, 3] {
            assert!(found.contains(&(released, 4, Source::Binding)), "{found:?}");
        }
        for &(before, after, source) in &found {
            assert!(
                source != Source::Binding || !found.contains(&(after, before, Source::Guess)),
                "{before} and {after} are ordered both ways: {found:?}"
            );
        }
    }

    /// A generated column rebound in place, keeping its text, beside an
    /// overload the plan adds and its closing binding names: the binding
    /// edges order the creation, the rewrite and the drop, as measured on
    /// 17.12 and 18.7, and no guess reverses them (#3222 review round 3,
    /// finding 1). An overload of the name rebuilt under its own signature is
    /// made before the rewrite too (round 5, finding 1).
    #[test]
    fn a_rebinding_in_place_beside_an_added_overload_is_planned_after_its_creation() {
        let function = pbps_model::ModuleKind::Function;
        let rewrite = Change::Column(ColumnChange::AlterColumnExpression {
            uid: "c_aaaaaa".parse().unwrap(),
            column: TableName::new("app", "t").column("g"),
            from: "app.f(id)".into(),
            to: "app.f(id)".into(),
        });
        let observed = [SurfaceResolution {
            surface: Surface::Default(TableName::new("app", "t").column("g")),
            current: bound("app.f(integer)"),
            desired: bound("app.f(numeric)"),
        }];
        let found = edges(
            vec![
                rewrite.clone(),
                drop_routine(),
                create_module("app.f(numeric)", function),
            ],
            &observed,
        );
        assert!(found.contains(&(2, 0, Source::Binding)), "{found:?}");
        assert!(found.contains(&(0, 1, Source::Binding)), "{found:?}");
        assert_eq!(guesses(&found), [], "{found:?}");
        let found = edges(
            vec![
                rewrite.clone(),
                drop_routine(),
                drop_module("app.f(numeric)", function),
                create_module("app.f(numeric)", function),
            ],
            &observed,
        );
        assert!(found.contains(&(3, 0, Source::Binding)), "{found:?}");
        assert!(found.contains(&(0, 1, Source::Binding)), "{found:?}");
        assert_eq!(guesses(&found), [], "{found:?}");
    }

    /// A new expression index on a table that takes the name of one the plan
    /// renames is named by its final address, `app.a.n`, and bound there. It
    /// is put after the drop of the overload of the routine it binds, as any
    /// new surface is; carrying its address forward would have named the
    /// renamed table's `app.b.n`, which has no binding (#3222 review round 3,
    /// finding 2).
    #[test]
    fn a_new_surface_on_a_table_name_taken_over_is_put_after_the_drop() {
        let name = |table: &str| TableName::new("app", table);
        let (mut before, mut after) = (IdsFile::default(), IdsFile::default());
        before.tables.insert("t_aaaaaa".parse().unwrap(), name("a"));
        after.tables.insert("t_aaaaaa".parse().unwrap(), name("b"));
        after.tables.insert("t_bbbbbb".parse().unwrap(), name("a"));
        let (_, mut add_n) = index_steps("n");
        if let Change::Index(IndexChange::AddIndex { table, .. }) = &mut add_n {
            *table = name("a");
        }
        let changes = ChangeSet {
            changes: [
                Change::Table(TableChange::RenameTable {
                    uid: "t_aaaaaa".parse().unwrap(),
                    from: name("a"),
                    to: name("b"),
                    defaults: Default::default(),
                }),
                Change::Table(TableChange::CreateTable {
                    uid: "t_bbbbbb".parse().unwrap(),
                    name: name("a"),
                    table: Box::default(),
                    beside_default: None,
                    moves_at_most: None,
                }),
                drop_routine(),
                add_n,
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
        let base = Schema {
            tables: [(name("a"), Table::default())].into(),
            ..Default::default()
        };
        let desired = Schema {
            tables: [(name("a"), Table::default()), (name("b"), Table::default())].into(),
            ..Default::default()
        };
        let found: Vec<_> = constraints(
            &changes,
            &origins,
            &owners,
            &[SurfaceResolution {
                surface: Surface::Index {
                    table: name("a"),
                    name: "n".into(),
                },
                current: None,
                desired: bound("app.f(numeric)"),
            }],
            crate::Side {
                schema: &base,
                ids: &before,
            },
            crate::Side {
                schema: &desired,
                ids: &after,
            },
            true,
            Names::EXACT,
        )
        .into_iter()
        .map(|c| (c.before, c.after, c.source))
        .collect();
        assert_eq!(guesses(&found), [(2, 3)], "{found:?}");
    }

    /// A binding target of `class`, named `name`, taking `arguments`.
    fn target(class: &str, name: &str, arguments: &[&str]) -> pbps_model::resolver::Binding {
        pbps_model::resolver::Binding {
            node: "FuncExpr".into(),
            path: vec!["expr".into()],
            target: ObjectIdentity {
                class: class.into(),
                name: name.split('.').map(str::to_owned).collect(),
                signature: arguments
                    .iter()
                    .map(|argument| ObjectIdentity {
                        class: "pg_type".into(),
                        name: vec!["pg_catalog".into(), (*argument).into()],
                        signature: Vec::new(),
                    })
                    .collect(),
            },
        }
    }

    /// Two expression indexes rebuilt off the managed `app.f(integer)` onto
    /// an overload the plan does not manage, `app.f(numeric)`, have no
    /// managed input to name it. Their closing targets share the class and
    /// name the departing routine was observed under, so both restorations
    /// still go after its drop (#3222 review round 3, finding 3), and so do
    /// two such indexes the plan creates for the first time. A target of
    /// another name, or of another class with that name, is no overload: the
    /// new indexes bound to it take no edge, while the rebuilt ones take it
    /// from their opening binding, which names the routine dropped (#3222
    /// review round 4, finding 1).
    #[test]
    fn a_rebuild_onto_an_unmanaged_overload_is_put_after_the_drop() {
        let (drop_e, add_e) = index_steps("e");
        let (drop_k, add_k) = index_steps("k");
        let steps = vec![drop_e, drop_k, drop_routine(), add_e, add_k];
        let onto = |closing: pbps_model::resolver::Binding, rebuilt: bool| {
            let mut observations: Vec<_> = ["e", "k"]
                .into_iter()
                .map(|name| SurfaceResolution {
                    surface: index_surface(name),
                    current: rebuilt.then(|| BoundSurface {
                        bindings: vec![target("pg_proc", "app.f", &["int4"])],
                        ..bound("app.f(integer)").unwrap()
                    }),
                    desired: Some(BoundSurface {
                        bindings: vec![closing.clone()],
                        managed_inputs: BTreeSet::new(),
                        ..bound("app.f(integer)").unwrap()
                    }),
                })
                .collect();
            observations.push(SurfaceResolution {
                surface: routine("app.f(integer)"),
                current: Some(BoundSurface {
                    object: target("pg_proc", "app.f", &["int4"]).target,
                    bindings: Vec::new(),
                    managed_inputs: BTreeSet::new(),
                }),
                desired: None,
            });
            observations
        };
        for rebuilt in [true, false] {
            let found = edges(
                steps.clone(),
                &onto(target("pg_proc", "app.f", &["numeric"]), rebuilt),
            );
            assert_eq!(guesses(&found), [(2, 3), (2, 4)], "{found:?}");
        }
        for elsewhere in [
            target("pg_proc", "app.g", &["numeric"]),
            target("pg_class", "app.f", &[]),
        ] {
            let found = edges(steps.clone(), &onto(elsewhere.clone(), false));
            assert_eq!(guesses(&found), [], "{found:?}");
            let found = edges(steps.clone(), &onto(elsewhere, true));
            assert_eq!(guesses(&found), [(2, 3), (2, 4)], "{found:?}");
        }
    }

    /// A name in `app` reaches `app` and `util`, the write path of #3222's
    /// round 4 measurement; `other` is off it.
    fn on_the_path(from: &str, to: &str) -> bool {
        from == to || (from == "app" && to == "util")
    }

    /// [`edges`] where a name in `app` reaches `util` too, if `path`.
    fn edges_on(
        steps: Vec<Change>,
        observations: &[SurfaceResolution],
        path: bool,
    ) -> Vec<(usize, usize, Source)> {
        constrained_along(steps, observations, path)
            .into_iter()
            .map(|c| (c.before, c.after, c.source))
            .collect()
    }

    /// [`constrained`] where a name in `app` reaches `util` too, if `path`.
    fn constrained_along(
        steps: Vec<Change>,
        observations: &[SurfaceResolution],
        path: bool,
    ) -> BTreeSet<Constraint> {
        let schema = Schema {
            tables: [(TableName::new("app", "t"), Table::default())].into(),
            ..Default::default()
        };
        let origins: Vec<_> = (0..steps.len()).map(Origin::Whole).collect();
        let names = Names {
            reaches: if path {
                &on_the_path
            } else {
                Names::EXACT.reaches
            },
            ..Names::EXACT
        };
        constrained_in(&schema, steps, &origins, observations, names)
    }

    /// Two expression indexes over an unqualified `f(id)` move from
    /// `app.f(integer)` to `util.f(integer)` once the former is dropped, with
    /// `app, util` on the write path: measured on 18.7, rebuilt before the
    /// drop they bind `app.f` again and the drop is refused; after it, they
    /// bind `util.f`. The closing binding names a routine in another schema,
    /// which a call reaches only on the path, so a new index is put after
    /// the drop only there, and one bound in a schema off the path is not.
    /// The rebuilt ones are put after it on any path: their opening binding
    /// names the routine dropped and their closing one does not (#3222
    /// review round 4, finding 1).
    #[test]
    fn creations_bound_across_write_path_schemas_are_put_after_the_drop() {
        let (drop_e, add_e) = index_steps("e");
        let (drop_k, add_k) = index_steps("k");
        let (_, add_n) = index_steps("n");
        let steps = vec![drop_e, drop_k, drop_routine(), add_e, add_k, add_n];
        let observed = |closing: &str| -> Vec<_> {
            ["e", "k", "n"]
                .into_iter()
                .map(|name| SurfaceResolution {
                    surface: index_surface(name),
                    current: (name != "n").then(|| bound("app.f(integer)")).flatten(),
                    desired: bound(closing),
                })
                .collect()
        };
        let onto_util = observed("util.f(integer)");
        let found = edges_on(steps.clone(), &onto_util, true);
        assert_eq!(guesses(&found), [(2, 3), (2, 4), (2, 5)], "{found:?}");
        let found = edges_on(steps.clone(), &onto_util, false);
        assert_eq!(guesses(&found), [(2, 3), (2, 4)], "{found:?}");
        let found = edges_on(steps, &observed("other.f(integer)"), true);
        assert_eq!(guesses(&found), [(2, 3), (2, 4)], "{found:?}");
    }

    /// The generated column's rebinding in place onto another schema on the
    /// write path, or off it, runs before the drop of the routine it moves
    /// off, and no guess puts it after: the rehearsal answers (DEC-3222.1).
    #[test]
    fn a_rebinding_in_place_across_write_path_schemas_runs_before_the_drop() {
        let column = TableName::new("app", "t").column("g");
        let steps = || {
            vec![
                Change::Column(ColumnChange::AlterColumnExpression {
                    uid: "c_aaaaaa".parse().unwrap(),
                    column: column.clone(),
                    from: "f(id)".into(),
                    to: "f(id)".into(),
                }),
                drop_routine(),
            ]
        };
        let observed = [SurfaceResolution {
            surface: Surface::Default(column.clone()),
            current: bound("app.f(integer)"),
            desired: bound("util.f(integer)"),
        }];
        for path in [true, false] {
            let found = edges_on(steps(), &observed, path);
            assert!(found.contains(&(0, 1, Source::Binding)), "{found:?}");
            assert_eq!(guesses(&found), [], "{found:?}");
        }
    }

    /// `f(g(id))` over `app.f(integer)` and `app.g(numeric)`, kept as text,
    /// while the plan adds `g(integer)` returning numeric and drops
    /// `app.f(integer)`: measured on 18.7, adding `app.g(integer)`, then the
    /// `SET EXPRESSION`, then the drop applies and binds `app.f(numeric)`.
    /// The edges order the creation, the rewrite and the drop (#3222 review
    /// round 4, finding 2), with the same `g` in a schema on the write path
    /// too. Beside a routine of a name the text does not call, or of one it
    /// calls in a schema off the write path, the plan is not refused either:
    /// measured, its drop is refused, and the rehearsal reports that.
    #[test]
    fn a_rebinding_in_place_beside_an_added_inner_call_is_left_to_the_edges() {
        let function = pbps_model::ModuleKind::Function;
        let column = TableName::new("app", "t").column("g");
        let rewrite = Change::Column(ColumnChange::AlterColumnExpression {
            uid: "c_aaaaaa".parse().unwrap(),
            column: column.clone(),
            from: "f(g(id))".into(),
            to: "f(g(id))".into(),
        });
        let binding = |routines: [&str; 2]| {
            Some(BoundSurface {
                managed_inputs: routines.into_iter().map(routine).collect(),
                ..bound(routines[0]).unwrap()
            })
        };
        let observed = |added: &str| {
            [SurfaceResolution {
                surface: Surface::Default(column.clone()),
                current: binding(["app.f(integer)", "app.g(numeric)"]),
                desired: binding(["app.f(numeric)", added]),
            }]
        };
        let beside = |added: &str| {
            vec![
                create_module(added, function),
                rewrite.clone(),
                drop_routine(),
            ]
        };
        for (added, path) in [("app.g(integer)", false), ("util.g(integer)", true)] {
            let found = edges_on(beside(added), &observed(added), path);
            assert!(found.contains(&(0, 1, Source::Binding)), "{found:?}");
            assert!(found.contains(&(1, 2, Source::Binding)), "{found:?}");
            assert_eq!(guesses(&found), [], "{found:?}");
        }
        for added in ["util.g(integer)", "app.h(integer)", "other.g(integer)"] {
            let found = edges_on(beside(added), &observed("app.g(numeric)"), true);
            assert!(
                found.contains(&(1, 2, Source::Binding)),
                "{added}: {found:?}"
            );
            assert_eq!(guesses(&found), [], "{added}: {found:?}");
        }
    }

    /// `f(id)` on an integer column bound `app.f(numeric)`, as
    /// `app.f(integer, integer)` needs two arguments; the plan gives that
    /// routine's second argument a default, a drop and create under its own
    /// signature, so the rebuilt routine is an exact match for the unchanged
    /// text. Measured on 18.7: the rebuild, then `SET EXPRESSION AS (f(id))`,
    /// then dropping `app.f(numeric)` applies and binds the rebuilt routine.
    /// The edges order the creation before the rewrite and the rewrite before
    /// the drop (#3222 review round 5, finding 1). Beside a rebuild of a
    /// routine of another name the rewrite still runs before the drop, and
    /// the rehearsal answers.
    #[test]
    fn a_rebinding_in_place_beside_a_rebuilt_overload_is_left_to_the_edges() {
        let function = pbps_model::ModuleKind::Function;
        let column = TableName::new("app", "t").column("g");
        let rewrite = Change::Column(ColumnChange::AlterColumnExpression {
            uid: "c_aaaaaa".parse().unwrap(),
            column: column.clone(),
            from: "f(id)".into(),
            to: "f(id)".into(),
        });
        let observed = [SurfaceResolution {
            surface: Surface::Default(column),
            current: bound("app.f(numeric)"),
            desired: bound("app.f(integer,integer)"),
        }];
        let rebuilt = |routine: &str| {
            vec![
                drop_module(routine, function),
                create_module(routine, function),
                rewrite.clone(),
                drop_module("app.f(numeric)", function),
            ]
        };
        let found = edges(rebuilt("app.f(integer,integer)"), &observed);
        assert!(found.contains(&(1, 2, Source::Binding)), "{found:?}");
        assert!(found.contains(&(2, 3, Source::Binding)), "{found:?}");
        assert_eq!(guesses(&found), [], "{found:?}");
        let found = edges(rebuilt("app.h(integer,integer)"), &observed);
        assert!(found.contains(&(2, 3, Source::Binding)), "{found:?}");
        assert_eq!(guesses(&found), [], "{found:?}");
    }

    /// The reverse of the case above: `app.f(integer, integer DEFAULT 0)` is
    /// rebuilt without its default, so `f(id)` no longer reaches it, and the
    /// two expression indexes over it, torn down around the rebuild, bind the
    /// declared `app.f(numeric)` once restored. Measured on 16.15 and 18.6:
    /// restored before the drop they bind the old routine again and the drop
    /// is refused; restored after it they bind `app.f(numeric)`. The rebuilt
    /// routine departs as a dropped one does, so each restoration is put after
    /// its drop, as DEC-3154.2 put it (#3222 review round 7, finding 1).
    /// Negative: an index whose closing binding still names the rebuilt
    /// routine, as a rebuild that keeps its arity and defaults leaves it,
    /// takes only the binding edge after its creation.
    #[test]
    fn a_surface_torn_down_around_a_rebuilt_routine_is_put_back_after_its_drop() {
        let function = pbps_model::ModuleKind::Function;
        let (drop_a, add_a) = index_steps("a");
        let (drop_b, add_b) = index_steps("b");
        let (drop_c, add_c) = index_steps("c");
        let observed = |name: &str, closing: &str| SurfaceResolution {
            surface: index_surface(name),
            current: bound("app.f(integer,integer)"),
            desired: bound(closing),
        };
        let found = edges(
            vec![
                drop_a,
                drop_b,
                drop_c,
                drop_module("app.f(integer,integer)", function),
                create_module("app.f(integer,integer)", function),
                add_a,
                add_b,
                add_c,
            ],
            &[
                observed("a", "app.f(numeric)"),
                observed("b", "app.f(numeric)"),
                observed("c", "app.f(integer,integer)"),
            ],
        );
        for teardown in [0, 1, 2] {
            assert!(found.contains(&(teardown, 3, Source::Binding)), "{found:?}");
        }
        assert!(found.contains(&(4, 7, Source::Binding)), "{found:?}");
        assert_eq!(guesses(&found), [(3, 5), (3, 6)], "{found:?}");
    }

    /// `f(id)` kept as text while the plan renames the integer `id` to
    /// `old_id` and the numeric `amount` to `id`: the existing column reads
    /// the old `id`, and the rewrite after the renames reads the numeric one
    /// and binds `app.f(numeric)`, letting go of `app.f(integer)` before its
    /// drop. Measured on 18.7, the renames, then the rewrite, then the drop
    /// apply; the rewrite first leaves the drop refused. The edges order the
    /// rename that makes the closing `id` before the rewrite, the rewrite
    /// before the drop. The rename of the column the
    /// opening binding reads takes no edge after the rewrite, as PostgreSQL
    /// keeps that dependency across a rename, and the column renamed onto
    /// its name is another column by UID (#3222 review round 5, finding 2).
    /// Beside a rename of a column the text does not read, the rewrite still
    /// runs before the drop, and the rehearsal answers.
    #[test]
    fn a_rebinding_in_place_beside_a_renamed_read_column_is_left_to_the_edges() {
        let table = TableName::new("app", "t");
        let column = table.column("g");
        let rename = |key: &str, from: &str, to: &str| {
            Change::Column(ColumnChange::RenameColumn {
                uid: format!("c_{key}").parse().unwrap(),
                table: table.clone(),
                from: from.into(),
                to: to.into(),
                table_was: None,
            })
        };
        let reading = |called: &str| {
            Some(BoundSurface {
                managed_inputs: [routine(called), Surface::Column(table.column("id"))].into(),
                ..bound(called).unwrap()
            })
        };
        let observed = [SurfaceResolution {
            surface: Surface::Default(column.clone()),
            current: reading("app.f(integer)"),
            desired: reading("app.f(numeric)"),
        }];
        // Each rename's column by UID, under its name before and after.
        let run = |renames: &[(&str, &str, &str)], retyped: Option<&str>| {
            let (mut before, mut after) = (IdsFile::default(), IdsFile::default());
            for ids in [&mut before, &mut after] {
                ids.tables
                    .insert("t_aaaaaa".parse().unwrap(), table.clone());
                ids.columns
                    .insert("c_aaaaaa".parse().unwrap(), column.clone());
            }
            let mut steps: Vec<_> = renames
                .iter()
                .map(|&(key, from, to)| {
                    let uid: Uid = format!("c_{key}").parse().unwrap();
                    before.columns.insert(uid.clone(), table.column(from));
                    after.columns.insert(uid, table.column(to));
                    rename(key, from, to)
                })
                .collect();
            // A retype of a column, by its final name, after the renames.
            steps.extend(retyped.map(|key| {
                Change::Column(ColumnChange::AlterColumnType {
                    uid: format!("c_{key}").parse().unwrap(),
                    column: table.column("id"),
                    from: "numeric".parse().unwrap(),
                    to: "bigint".parse().unwrap(),
                    from_nullable: true,
                    to_nullable: true,
                    from_collation: None,
                    to_collation: None,
                    through_external_partitions: false,
                    using: None,
                })
            }));
            steps.push(Change::Column(ColumnChange::AlterColumnExpression {
                uid: "c_aaaaaa".parse().unwrap(),
                column: column.clone(),
                from: "f(id)".into(),
                to: "f(id)".into(),
            }));
            steps.push(drop_routine());
            let changes = ChangeSet {
                changes: steps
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
            let schema = Schema {
                tables: [(table.clone(), Table::default())].into(),
                ..Default::default()
            };
            constraints(
                &changes,
                &origins,
                &owners,
                &observed,
                crate::Side {
                    schema: &schema,
                    ids: &before,
                },
                crate::Side {
                    schema: &schema,
                    ids: &after,
                },
                true,
                Names::EXACT,
            )
            .into_iter()
            .map(|c| (c.before, c.after, c.source))
            .collect::<Vec<_>>()
        };
        let renames = [("bbbbbb", "id", "old_id"), ("cccccc", "amount", "id")];
        let found = run(&renames, None);
        assert!(found.contains(&(1, 2, Source::Binding)), "{found:?}");
        assert!(found.contains(&(2, 3, Source::Binding)), "{found:?}");
        assert_eq!(guesses(&found), [], "{found:?}");
        // Renames, then the rewrite, then the drop: nothing puts the rewrite
        // before either rename, so no pair is ordered both ways.
        for rename in [0, 1] {
            assert!(
                !found.iter().any(|&(b, a, _)| (b, a) == (2, rename)),
                "{found:?}"
            );
        }
        // The column renamed onto `id` is retyped there too: that step is
        // another column's by UID, though spelled like the one the opening
        // binding reads, so it is ordered before the rewrite only, by the
        // closing binding.
        let found = run(&renames, Some("cccccc"));
        assert!(found.contains(&(2, 3, Source::Binding)), "{found:?}");
        assert!(found.contains(&(3, 4, Source::Binding)), "{found:?}");
        for before in [0, 1, 2] {
            assert!(
                !found.iter().any(|&(b, a, _)| (b, a) == (3, before)),
                "{found:?}"
            );
        }
        let found = run(&[("dddddd", "note", "remark")], None);
        assert!(found.contains(&(1, 2, Source::Binding)), "{found:?}");
        assert_eq!(guesses(&found), [], "{found:?}");
    }

    /// A new index over `t(x)` whose closing target is the type `app.t`: the
    /// exact match `app.t(integer)` takes the call while it exists, so the
    /// index goes after that routine's drop as if the target were a routine
    /// of its name (#3222 review round 5, finding 3). Measured on 16 and 18
    /// for capture's candidate sets (`foo('x')` calls foo(text) until a type
    /// `foo` exists). A type of another name, or a target of a class whose
    /// name binds no routine, takes no edge.
    #[test]
    fn a_new_cast_of_a_type_named_as_a_departing_routine_is_put_after_its_drop() {
        let (_, add_n) = index_steps("n");
        let drop = drop_module("app.t(integer)", pbps_model::ModuleKind::Function);
        let observed = |closing: pbps_model::resolver::Binding| {
            [
                SurfaceResolution {
                    surface: index_surface("n"),
                    current: None,
                    desired: Some(BoundSurface {
                        bindings: vec![closing],
                        managed_inputs: BTreeSet::new(),
                        ..bound("app.t(integer)").unwrap()
                    }),
                },
                SurfaceResolution {
                    surface: routine("app.t(integer)"),
                    current: Some(BoundSurface {
                        object: target("pg_proc", "app.t", &["int4"]).target,
                        bindings: Vec::new(),
                        managed_inputs: BTreeSet::new(),
                    }),
                    desired: None,
                },
            ]
        };
        let pg =
            |bound: &str, other: &str| bound == other || (bound == "pg_type" && other == "pg_proc");
        let found = |closing| -> Vec<_> {
            let schema = Schema {
                tables: [(TableName::new("app", "t"), Table::default())].into(),
                ..Default::default()
            };
            constrained_in(
                &schema,
                vec![drop.clone(), add_n.clone()],
                &[Origin::Whole(0), Origin::Whole(1)],
                &observed(closing),
                Names {
                    rivals: &pg,
                    ..Names::EXACT
                },
            )
            .into_iter()
            .map(|c| (c.before, c.after, c.source))
            .collect()
        };
        assert_eq!(guesses(&found(target("pg_type", "app.t", &[]))), [(0, 1)]);
        assert_eq!(guesses(&found(target("pg_type", "app.u", &[]))), []);
        assert_eq!(guesses(&found(target("pg_class", "app.t", &[]))), []);
    }

    /// A view torn down off a view the plan drops, and put back on another
    /// of the same name in a schema on the write path, is put back after the
    /// drop: DEC-3154.2 names every kind of module, not the routines alone
    /// (#3222 review round 10). A view whose opening binding names no
    /// departing module, or whose closing binding still names it, takes no
    /// edge.
    #[test]
    fn a_view_rebuilt_off_a_departing_view_is_put_back_after_its_drop() {
        let view = pbps_model::ModuleKind::View;
        let observed = |opening: &str, closing: &str| {
            [SurfaceResolution {
                surface: routine("app.w"),
                current: bound(opening),
                desired: bound(closing),
            }]
        };
        let steps = |drops_v: bool| {
            let mut steps = vec![drop_module("app.w", view)];
            steps.extend(drops_v.then(|| drop_module("app.v", view)));
            steps.push(create_module("app.w", view));
            steps
        };
        let found = edges_on(steps(true), &observed("app.v", "util.v"), true);
        assert_eq!(guesses(&found), [(1, 2)], "{found:?}");
        let found = edges_on(steps(false), &observed("app.v", "util.v"), true);
        assert_eq!(guesses(&found), [], "{found:?}");
        let found = edges_on(steps(true), &observed("app.v", "app.v"), true);
        assert_eq!(guesses(&found), [], "{found:?}");
        let found = edges_on(steps(true), &observed("app.x", "util.v"), true);
        assert_eq!(guesses(&found), [], "{found:?}");
    }

    /// How often the engine's rules are asked about a new index that calls
    /// `calls` overloads of `app.f`, none of them managed or dropped, while
    /// the plan drops `dropped` others, and the edges found.
    fn questions(calls: usize, dropped: usize) -> (usize, Vec<(usize, usize)>) {
        let asked = std::cell::Cell::new(0);
        let reaches = |from: &str, to: &str| {
            asked.set(asked.get() + 1);
            on_the_path(from, to)
        };
        let rivals = |bound: &str, other: &str| {
            asked.set(asked.get() + 1);
            bound == other
        };
        let (_, add) = index_steps("n");
        let mut steps: Vec<_> = (0..dropped)
            .map(|i| drop_module(&format!("app.f(d{i})"), pbps_model::ModuleKind::Function))
            .collect();
        steps.push(add);
        let mut observations: Vec<_> = (0..dropped)
            .map(|i| SurfaceResolution {
                surface: routine(&format!("app.f(d{i})")),
                current: Some(BoundSurface {
                    object: target("pg_proc", "app.f", &[&format!("d{i}")]).target,
                    bindings: Vec::new(),
                    managed_inputs: BTreeSet::new(),
                }),
                desired: None,
            })
            .collect();
        observations.push(SurfaceResolution {
            surface: index_surface("n"),
            current: None,
            desired: Some(BoundSurface {
                bindings: (0..calls)
                    .map(|i| target("pg_proc", "app.f", &[&format!("c{i}")]))
                    .collect(),
                managed_inputs: (0..calls)
                    .map(|i| routine(&format!("app.f(c{i})")))
                    .collect(),
                ..bound("app.f(integer)").unwrap()
            }),
        });
        let schema = Schema {
            tables: [(TableName::new("app", "t"), Table::default())].into(),
            ..Default::default()
        };
        let origins: Vec<_> = (0..steps.len()).map(Origin::Whole).collect();
        let found = constrained_in(
            &schema,
            steps,
            &origins,
            &observations,
            Names {
                reaches: &reaches,
                rivals: &rivals,
                by_name: &|_, _| true,
            },
        );
        let found: Vec<_> = found
            .into_iter()
            .map(|c| (c.before, c.after, c.source))
            .collect();
        (asked.get(), guesses(&found))
    }

    /// The questions put to the engine's rules follow the departures and the
    /// groups of calls, not the number of overloads a surface calls: a view
    /// calling 40 overloads of one name asks no more than one calling 2
    /// (#3222 review round 10).
    #[test]
    fn the_search_for_dropped_overloads_does_not_grow_with_the_overloads_called() {
        let dropped = 8;
        let (few, edges_few) = questions(2, dropped);
        let (many, edges_many) = questions(40, dropped);
        let expected: Vec<_> = (0..dropped).map(|i| (i, dropped)).collect();
        assert_eq!(edges_few, expected);
        assert_eq!(edges_many, expected);
        assert!(few >= dropped, "{few}");
        assert_eq!(few, many);
    }

    /// A target the engine recorded without looking its name up, as a call's
    /// result type, is no call of an overload: it takes no edge to the drop
    /// of a routine of its name, where the same target on a path a name
    /// lookup chose does (#3222 review round 11).
    #[test]
    fn a_target_no_name_lookup_chose_takes_no_overload_edge() {
        let (_, add_n) = index_steps("n");
        let drop = drop_module("app.t(integer)", pbps_model::ModuleKind::Function);
        let found = |path: &str| -> Vec<_> {
            let mut closing = target("pg_type", "app.t", &[]);
            closing.path = vec!["indexprs".into(), "0".into(), path.into()];
            let observed = [
                SurfaceResolution {
                    surface: index_surface("n"),
                    current: None,
                    desired: Some(BoundSurface {
                        bindings: vec![closing],
                        managed_inputs: BTreeSet::new(),
                        ..bound("app.t(integer)").unwrap()
                    }),
                },
                SurfaceResolution {
                    surface: routine("app.t(integer)"),
                    current: Some(BoundSurface {
                        object: target("pg_proc", "app.t", &["int4"]).target,
                        bindings: Vec::new(),
                        managed_inputs: BTreeSet::new(),
                    }),
                    desired: None,
                },
            ];
            let schema = Schema {
                tables: [(TableName::new("app", "t"), Table::default())].into(),
                ..Default::default()
            };
            let pg = |bound: &str, other: &str| {
                bound == other || (bound == "pg_type" && other == "pg_proc")
            };
            let by_name = |_: &str, path: &[String]| {
                path.last().map(String::as_str) != Some("funcresulttype")
            };
            let found = constrained_in(
                &schema,
                vec![drop.clone(), add_n.clone()],
                &[Origin::Whole(0), Origin::Whole(1)],
                &observed,
                Names {
                    rivals: &pg,
                    by_name: &by_name,
                    ..Names::EXACT
                },
            );
            found
                .into_iter()
                .map(|c| (c.before, c.after, c.source))
                .collect()
        };
        assert_eq!(guesses(&found("funcid")), [(0, 1)]);
        assert_eq!(guesses(&found("funcresulttype")), []);
    }

    /// A plan that drops a view and no routine asks the engine's rules
    /// nothing in the overload search, and still puts a view rebuilt off the
    /// dropped one back after its drop (#3222 review round 11).
    #[test]
    fn a_plan_that_drops_no_routine_skips_the_overload_search() {
        let view = pbps_model::ModuleKind::View;
        let asked = std::cell::Cell::new(0);
        let count = |_: &str, _: &str| {
            asked.set(asked.get() + 1);
            true
        };
        let by_name = |_: &str, _: &[String]| {
            asked.set(asked.get() + 1);
            true
        };
        let steps = vec![
            drop_module("app.w", view),
            drop_module("app.v", view),
            create_module("app.w", view),
        ];
        let observations = [SurfaceResolution {
            surface: routine("app.w"),
            current: bound("app.v"),
            desired: Some(BoundSurface {
                bindings: vec![target("pg_proc", "util.f", &["int4"])],
                managed_inputs: [routine("util.v")].into(),
                ..bound("util.v").unwrap()
            }),
        }];
        let schema = Schema {
            tables: [(TableName::new("app", "t"), Table::default())].into(),
            ..Default::default()
        };
        let origins: Vec<_> = (0..steps.len()).map(Origin::Whole).collect();
        let found: Vec<_> = constrained_in(
            &schema,
            steps,
            &origins,
            &observations,
            Names {
                reaches: &count,
                rivals: &count,
                by_name: &by_name,
            },
        )
        .into_iter()
        .map(|c| (c.before, c.after, c.source))
        .collect();
        assert_eq!(guesses(&found), [(1, 2)], "{found:?}");
        assert_eq!(asked.get(), 0);
    }
}
