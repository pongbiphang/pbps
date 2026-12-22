//! Declared consumers, bound before the plan rules run (DEC-2398.1).

mod binding;
mod changes;
mod effective;

use crate::{Context, Policies, evaluate::Live};
pub use binding::{Bindings, Entry as BoundContract};
use pbps_model::{ChangeSet, Finding, IdsFile, ModuleId, Schema, Uid};
use std::collections::{BTreeMap, BTreeSet};

pub type Consumers = BTreeMap<String, Consumer>;

#[derive(
    Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
#[serde(deny_unknown_fields)]
pub struct Consumer {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub uses: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub writes: Vec<String>,
}

/// Already-read planning inputs. No policy reads git, a file or a database.
#[derive(Clone, Copy)]
pub struct Side<'a> {
    pub schema: &'a Schema,
    pub ids: &'a IdsFile,
}

impl Side<'_> {
    // One effective definition for binding and the supplied-new-column rule.
    // Partition-local defaults and NOT NULL refine the parent's column.
    //
    // `partitions` is this side's, built once by the pass that asks (`Relations`):
    // rebuilding it per column made a plan of N tables build it 22 N times,
    // each build a walk of every table (#3557).
    pub(super) fn column(
        &self,
        partitions: &pbps_model::Partitions,
        at: &pbps_model::ColumnRef,
    ) -> Option<(pbps_model::ColumnRef, pbps_model::Column)> {
        let source = partitions.column(at);
        let mut column = self
            .schema
            .tables
            .get(&source.table)?
            .columns
            .get(&source.name)?
            .clone();
        if let Some(own) = self
            .schema
            .tables
            .get(&at.table)?
            .partition_of
            .as_ref()
            .and_then(|of| of.columns.get(&at.name))
        {
            if let Some(default) = &own.default {
                column.value_source = pbps_model::ValueSource::Default(default.clone());
            }
            column.nullable &= !own.not_null;
        }
        Some((source, column))
    }
    // Enumerate one table's effective columns in the same order for type and
    // domain checks; column() applies inherited and partition-local attributes.
    pub(super) fn columns<'a>(
        &'a self,
        partitions: &'a dyn Fn() -> &'a pbps_model::Partitions,
        owner: &'a pbps_model::TableName,
    ) -> impl Iterator<
        Item = (
            pbps_model::ColumnRef,
            pbps_model::ColumnRef,
            pbps_model::Column,
        ),
    > + 'a {
        self.schema
            .tables
            .get(owner)
            .into_iter()
            .flat_map(move |table| {
                table
                    .columns
                    .keys()
                    .chain(
                        table
                            .partition_of
                            .as_ref()
                            .and_then(|of| self.schema.tables.get(&of.parent))
                            .into_iter()
                            .flat_map(|parent| parent.columns.keys()),
                    )
                    .filter_map(move |name| {
                        let at = owner.column(name.clone());
                        self.column(partitions(), &at)
                            .map(|(source, column)| (at, source, column))
                    })
            })
    }
    pub(super) fn table(&self, uid: Option<&pbps_model::Uid>) -> Option<&pbps_model::Table> {
        self.schema.tables.get(self.ids.tables.get(uid?)?)
    }
}

/// The partition relation of each side, built the first time a column lookup
/// asks and at most once after that. Every pass holds one: a pass that never
/// looks a column up (no declaration, table-only declarations, a schema with no
/// table) builds nothing, and the lookups of a pass share one build (#3557).
/// This is the only place the relation is built. Pass-local: not kept in
/// `Side`, whose fields are public.
pub struct Relations<'a> {
    sides: Vec<Side<'a>>,
    built: Vec<std::cell::OnceCell<pbps_model::Partitions>>,
}

impl<'a> Relations<'a> {
    pub fn new(sides: &[Side<'a>]) -> Self {
        Self {
            sides: sides.to_vec(),
            built: sides.iter().map(|_| std::cell::OnceCell::new()).collect(),
        }
    }
    /// Every side, in order.
    pub(super) fn all(&self) -> Scope<'_, 'a> {
        Scope {
            relations: self,
            from: 0,
            to: self.sides.len(),
        }
    }
    /// Side `at` alone.
    pub(super) fn only(&self, at: usize) -> Scope<'_, 'a> {
        Scope {
            relations: self,
            from: at,
            to: at + 1,
        }
    }
}

/// A run of the sides of a `Relations`: the sides a lookup may read, and, at the
/// point of a column lookup, the relation of each.
#[derive(Clone, Copy)]
pub(super) struct Scope<'r, 'a> {
    relations: &'r Relations<'a>,
    from: usize,
    to: usize,
}

impl<'r, 'a> Scope<'r, 'a> {
    pub(super) fn sides(&self) -> &'r [Side<'a>] {
        &self.relations.sides[self.from..self.to]
    }
    /// The relation of `sides()[at]`. A side's relation is built if and only if
    /// a column lookup reads that side, and at most once: a side no lookup asks
    /// of is never walked, and a lookup that returns before it needs the
    /// relation (a missing table) must not call this.
    pub(super) fn partitions(&self, at: usize) -> &'r pbps_model::Partitions {
        let at = self.from + at;
        self.relations.built[at]
            .get_or_init(|| pbps_model::Partitions::of(self.relations.sides[at].schema))
    }
}

/// Structural checks are never narrowed by `validate --since` or suppressed.
pub fn validate(
    consumers: &Consumers,
    schema: &Schema,
    spell: &dyn Fn(&ModuleId) -> ModuleId,
) -> Vec<String> {
    binding::entries(
        consumers,
        &[Side {
            schema,
            ids: &IdsFile::default(),
        }],
        spell,
        false,
    )
    .1
}

impl Bindings {
    /// Both sides participate: a removed declaration still has a consumer.
    pub fn resolve(
        consumers: &Consumers,
        sides: &[Side<'_>; 2],
        spell: &dyn Fn(&ModuleId) -> ModuleId,
    ) -> Result<Self, Vec<String>> {
        let (entries, errors) = binding::entries(consumers, sides, spell, true);
        if errors.is_empty() {
            Ok(Self(entries))
        } else {
            Err(errors)
        }
    }
}

// Column writes are table writes. Cache each written UID's whole partition
// tree once, retaining its seed so unrelated entries do not share suppressions.
fn written_tables(bound: &Bindings, sides: &[Side<'_>]) -> BTreeMap<Uid, BTreeSet<Uid>> {
    let mut links: BTreeMap<Uid, BTreeSet<Uid>> = BTreeMap::new();
    for side in sides {
        for (name, table) in &side.schema.tables {
            if let Some(of) = &table.partition_of
                && let (Some(child), Some(parent)) =
                    (side.ids.table_uid(name), side.ids.table_uid(&of.parent))
            {
                links
                    .entry(child.clone())
                    .or_default()
                    .insert(parent.clone());
                links
                    .entry(parent.clone())
                    .or_default()
                    .insert(child.clone());
            }
        }
    }
    let mut written: BTreeMap<Uid, BTreeSet<Uid>> = BTreeMap::new();
    for entry in &bound.0 {
        if entry.writes
            && let Some(table) = entry.table()
        {
            written
                .entry(table.clone())
                .or_default()
                .insert(table.clone());
        }
    }
    for tables in written.values_mut() {
        let mut pending: Vec<_> = tables.iter().cloned().collect();
        while let Some(table) = pending.pop() {
            for neighbor in links.get(&table).into_iter().flatten() {
                if tables.insert(neighbor.clone()) {
                    pending.push(neighbor.clone());
                }
            }
        }
    }
    written
}

pub fn plan(
    cs: &ChangeSet,
    bound: &Bindings,
    sides: &[Side<'_>; 2],
    policies: &Policies,
    ctx: &Context,
    unchanged: &dyn Fn(&pbps_model::Change, Option<&Uid>) -> bool,
) -> Vec<(usize, Finding)> {
    plan_in(&Pass::new(sides, cs), bound, policies, ctx, unchanged)
}

/// What `plan` reads of the two sides and the change set, whatever the
/// contracts: the interfaces and the partition relations. A caller that plans
/// many contracts against one change set (the retirement pass) builds it once
/// and calls `plan_in` for each (#3557).
///
/// It holds the sides and the change set it was built from, and `plan_in` reads
/// them from it, so a pass cannot be asked about other ones.
pub struct Pass<'a> {
    relations: Relations<'a>,
    cs: &'a ChangeSet,
    interfaces: effective::Interfaces,
}

impl<'a> Pass<'a> {
    pub fn new(sides: &[Side<'a>; 2], cs: &'a ChangeSet) -> Self {
        let relations = Relations::new(sides);
        Self {
            interfaces: effective::Interfaces::of_with(relations.all(), cs),
            relations,
            cs,
        }
    }
}

/// `plan` with the pass's reads already made.
pub fn plan_in(
    pass: &Pass<'_>,
    bound: &Bindings,
    policies: &Policies,
    ctx: &Context,
    unchanged: &dyn Fn(&pbps_model::Change, Option<&Uid>) -> bool,
) -> Vec<(usize, Finding)> {
    let mut out = Vec::new();
    let cs = pass.cs;
    let scope = pass.relations.all();
    let sides = scope.sides();
    let written = written_tables(bound, sides);
    let interfaces = &pass.interfaces;
    let mut tables: BTreeMap<_, _> = sides
        .first()
        .into_iter()
        .flat_map(|s| s.ids.tables.iter())
        .map(|(uid, name)| (name.clone(), uid.clone()))
        .collect();
    for (at, p) in cs.changes.iter().enumerate() {
        // Follow execution addresses, so reuse of a vacated name is a new table.
        if let pbps_model::Change::Table(pbps_model::TableChange::CreateTable {
            uid, name, ..
        }) = &p.change
        {
            tables.insert(name.clone(), uid.clone());
        } else if let pbps_model::Change::Table(pbps_model::TableChange::RenameTable {
            uid,
            from,
            to,
            ..
        }) = &p.change
        {
            tables.remove(from);
            tables.insert(to.clone(), uid.clone());
        }
        let table =
            if let pbps_model::Change::Table(pbps_model::TableChange::RenameTable { uid, .. }) =
                &p.change
            {
                Some(uid)
            } else {
                p.change.table().and_then(|t| tables.get(t)).or_else(|| {
                    p.change
                        .table()
                        .and_then(|t| sides.last()?.ids.table_uid(t))
                })
            };
        for entry in &bound.0 {
            // A table created by this plan has no pre-existing writer contract.
            if entry.writes && entry.table().is_some_and(|uid| interfaces.created(uid)) {
                continue;
            }
            let Some(class) = changes::classify(
                p,
                entry,
                table,
                entry.table().and_then(|uid| written.get(uid)),
                interfaces,
                scope,
                unchanged,
            ) else {
                continue;
            };
            let Some(live) = Live::of(policies, class.id(), ctx) else {
                continue;
            };
            let conclusion = match class {
                changes::Class::Breaking => "breaks",
                changes::Class::Unproven => "cannot be proven compatible with",
            };
            let message = format!(
                "Consumer `{}`: {} {} its `{}` contract on `{}`. Keep the old interface alongside the new one, migrate the consumer, then contract in a later revision. Retire `consumers.{}.{}: {}` when the consumer no longer needs it.",
                pbps_model::escape::Escaped(&entry.consumer),
                entry.change_text(&p.change),
                conclusion,
                entry.access(),
                pbps_model::escape::Escaped(&entry.text),
                pbps_model::escape::Escaped(&entry.consumer),
                entry.access(),
                pbps_model::escape::Escaped(&entry.text),
            );
            out.extend(live.finding(Some(&entry.subject), message).map(|f| (at, f)));
        }
        if let pbps_model::Change::Table(pbps_model::TableChange::DropTable { name, .. }) =
            &p.change
        {
            tables.remove(name);
        }
    }
    out
}

#[cfg(test)]
mod tests;
