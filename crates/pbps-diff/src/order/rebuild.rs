//! Non-executable factory preparation (DEC-2298.8); Expansion owns execution.
use super::{
    catalog::{Dependent, Holds, Part, graph::*},
    slots,
};
use pbps_dialect::{
    Dialect,
    slots::{CatalogFacts, Namespace, Occupant, SlotKey},
};
use pbps_model::operation::Source as OriginSource;
use pbps_model::{operation::*, plan_names::PlanNames, *};
use std::collections::{BTreeMap, BTreeSet};
mod run;
pub use run::{Expanded, expand, verify_plan};

/// Engine naming receives shared release facts and the validated proposed ledger.
/// Its recipes are checked against every approved part and reserved member.
pub type Recipes<'a> = dyn FnMut(
        &slots::Slots,
        &IdsFile,
        &BTreeSet<ObjectKey>,
    ) -> Result<Vec<BuildPartitionedIndex>, String>
    + 'a;
pub struct Input<'a> {
    pub root: &'a RebuildPartitionedTable,
    pub before: crate::Side<'a>,
    pub desired: crate::Side<'a>,
    pub catalog: &'a Catalog,
    pub naming: &'a Naming,
    pub hints: &'a Hints,
    pub mode: PlanMode,
    /// Opening bindings the caller has already read, for the dialect's hook.
    pub opening: Option<&'a pbps_model::operation::OpeningBindings>,
}
/// Purposes name completion obligations, never scheduling ranks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    Tree,
    /// A declared comment of a replacement relation, written on it under its intermediate name
    /// before the swap: a comment follows the OID, so the final relation carries it (#2729).
    Describe,
    Copy,
    Own,
    Analyze,
    Swap,
    Retire,
    Teardown,
    Restoration,
}
#[derive(Debug, Clone)]
pub struct PartStep {
    pub change: PlannedChange,
    pub purpose: Purpose,
}
/// A read-only inventory, not a plan or permission to consume the recorded file.
/// ```compile_fail
/// fn upgrade(p: pbps_diff::order::rebuild::Prepared) -> pbps_diff::order::PlanningPlan { p }
/// ```
///
/// ```compile_fail
/// use pbps_diff::order::rebuild::Prepared;
/// fn replace_inventory(prepared: Prepared) -> Prepared {
///     Prepared { parts: Vec::new(), ..prepared }
/// }
/// ```
#[derive(Debug, Clone)]
pub struct Prepared {
    logical: Vec<PlannedChange>,
    target: ValidIds,
    addresses: Vec<IntermediateAddress>,
    parts: Vec<PartStep>,
    closure: Closure,
    slots: slots::Slots,
    names: CatalogFacts,
}
impl Prepared {
    pub fn target(&self) -> &ValidIds {
        &self.target
    }
    pub fn addresses(&self) -> &[IntermediateAddress] {
        &self.addresses
    }
    pub fn parts(&self) -> &[PartStep] {
        &self.parts
    }
    pub fn closure(&self) -> &Closure {
        &self.closure
    }
    pub fn slots(&self) -> &slots::Slots {
        &self.slots
    }
    pub fn names(&self) -> &CatalogFacts {
        &self.names
    }
    pub fn operations(&self) -> Operations {
        Operations::expanded(
            1,
            self.parts.iter().map(|p| {
                (
                    match p.purpose {
                        Purpose::Teardown => Origin::Teardown(OriginSource::Change(0)),
                        Purpose::Restoration => Origin::Restoration(OriginSource::Change(0)),
                        Purpose::Tree
                        | Purpose::Describe
                        | Purpose::Copy
                        | Purpose::Own
                        | Purpose::Analyze
                        | Purpose::Swap
                        | Purpose::Retire => Origin::SplitPart(0),
                    },
                    p.change.clone(),
                )
            }),
            ModuleEdits::Rebuilt,
        )
    }
    pub fn owners<'a>(&'a self, input: &'a Input<'a>) -> Result<PlanOwners<'a>, String> {
        PlanOwners::new(
            PlanNames::of(&self.logical, &self.target).map_err(|e| e.to_string())?,
            input.before.ids,
            &self.target,
        )
        .with_rebuild_addresses(input.root, input.desired.ids, &self.addresses)
        .map_err(|e| e.to_string())
    }
}
struct Factory<'a> {
    input: &'a Input<'a>,
    dialect: &'a dyn Dialect,
    out: Prepared,
    catalog_root: Root,
}
impl Factory<'_> {
    fn add(&mut self, change: Change, purpose: Purpose) {
        let risks = self.dialect.change_risks(&change);
        self.out.parts.push(PartStep {
            change: PlannedChange {
                risks,
                ..PlannedChange::new(change)
            },
            purpose,
        });
    }
    fn address(&self, uid: &Uid) -> RebuildRelation {
        RebuildRelation {
            uid: uid.clone(),
            name: self
                .out
                .addresses
                .iter()
                .find(|a| &a.uid == uid)
                .unwrap()
                .address
                .clone(),
        }
    }
    fn describe(&self) -> Result<slots::Slots, String> {
        let owners = self.out.owners(self.input)?;
        let before = Snapshot {
            schema: self.input.before.schema,
            ids: self.input.before.ids,
        };
        let result = slots::with_catalog_parts(
            slots::analyse(
                self.out.operations().as_slice(),
                &owners,
                before,
                self.dialect,
            ),
            self.input.catalog,
            &self.catalog_root,
            &owners,
            before,
            self.dialect,
        )?;
        if let Err(unread) = result.effects() {
            return Err(format!(
                "{}: rebuild slots are unavailable: {:?} {:?}",
                self.input.root.table.shown(),
                unread.unowned,
                unread.unlowered
            ));
        }
        Ok(result)
    }
}

/// Prepare only typed parts and facts. No settle, SQL, certification or persistence.
pub fn prepare(
    input: &Input<'_>,
    dialect: &dyn Dialect,
    recipes: &mut Recipes<'_>,
) -> Result<Prepared, String> {
    if !dialect.rebuilds_tables() || input.mode != PlanMode::Transactional {
        return Err(format!(
            "{}: rebuild requires PostgreSQL transactional mode",
            input.root.table.shown()
        ));
    }
    let target =
        crate::rebuild::target_identities(input.before, input.desired, input.root, dialect)
            .map_err(|e| e.to_string())?;
    let r = input.root;
    let catalog_root = Root::Table(input.before.ids.table_uid(&r.table).unwrap().clone());
    let closure = input
        .catalog
        .checked(&catalog_root, input.before.schema)
        .map_err(|why| format!("{}: {why}", r.table.shown()))?;
    let naming = input
        .naming
        .require(&format!("{}: namespace occupancy", r.table.shown()))?;
    for table in r.before.keys() {
        let found: Vec<_> = input
            .catalog
            .relations
            .iter()
            .filter(|(_, rel)| &rel.name == table)
            .collect();
        if found.len() != 1
            || !closure.nodes.contains_key(found[0].0)
            || naming
                .get(&table.schema)
                .and_then(|n| n.relations.get(table.name.as_str()))
                != Some(found[0].0)
        {
            return Err(format!(
                "{}: source relation identity is absent or ambiguous",
                table.shown()
            ));
        }
    }
    let mut addresses = Vec::new();
    let mut occupied: BTreeMap<String, BTreeSet<String>> = naming
        .iter()
        .map(|(schema, facts)| {
            (
                schema.clone(),
                facts
                    .relations
                    .keys()
                    .chain(facts.types.keys())
                    .map(|n| n.raw().to_owned())
                    .collect(),
            )
        })
        .collect();
    for table in r.before.keys().chain(r.after.keys()) {
        if !naming.get(&table.schema).is_some_and(|facts| facts.exists) {
            return Err(format!(
                "{}: namespace was not read or does not exist",
                table.shown()
            ));
        }
    }
    for (table, spec) in &input.desired.schema.tables {
        if let Some(used) = occupied.get_mut(&table.schema) {
            used.insert(table.name.clone());
            used.extend(
                spec.indexes
                    .keys()
                    .chain(spec.unique.keys())
                    .map(|n| n.raw().to_owned()),
            );
            used.extend(
                spec.primary_key
                    .iter()
                    .filter_map(|k| k.name.as_ref())
                    .map(|n| n.raw().to_owned()),
            );
        }
    }
    for (uid, table) in r.source().tables.iter().chain(&r.intent.replacement.tables) {
        let used = occupied.get_mut(&table.schema).unwrap();
        let base = format!("__pbps_rebuild_{uid}");
        let mut name = base.clone();
        let mut ordinal = 0;
        while used.contains(&name) {
            ordinal += 1;
            name = format!("{base}_{ordinal}");
        }
        used.insert(name.clone());
        addresses.push(IntermediateAddress {
            uid: uid.clone(),
            address: TableName::new(&table.schema, name),
        });
    }
    let names = CatalogFacts {
        occupants: naming
            .iter()
            .flat_map(|(schema, names)| {
                names.relations.iter().map(|(name, id)| Occupant {
                    slot: SlotKey {
                        namespace: Namespace::Relations(schema.clone()),
                        name: name.raw().into(),
                    },
                    kind: "relation".into(),
                    owner: input.catalog.relations.get(id).map(|r| r.name.clone()),
                    column: None,
                })
            })
            .collect(),
        ..CatalogFacts::default()
    };
    let mut rule = Factory {
        catalog_root,
        input,
        dialect,
        out: Prepared {
            logical: vec![PlannedChange::new(Change::Partition(
                PartitionChange::RebuildPartitionedTable(Box::new(r.clone())),
            ))],
            target,
            addresses,
            parts: vec![],
            closure,
            slots: slots::Slots::default(),
            names,
        },
    };
    let parent_uid = rule.out.target.table_uid(&r.table).unwrap().clone();
    let parent = rule.address(&parent_uid);
    for (table, spec) in &r.after {
        let relation = rule.address(rule.out.target.table_uid(table).unwrap());
        let mut bare = spec.clone();
        bare.primary_key = None;
        bare.unique.clear();
        bare.checks.clear();
        bare.indexes.clear();
        bare.foreign_keys.clear();
        if let Some(of) = &mut bare.partition_of {
            of.parent = parent.name.clone();
        }
        rule.add(
            Change::Table(TableChange::CreateTable {
                uid: relation.uid,
                name: relation.name,
                table: Box::new(bare),
                beside_default: None,
                moves_at_most: None,
            }),
            Purpose::Tree,
        );
    }
    // The declared comments of the replacement tree, which the create writes none of (#2729,
    // DEC-2729.1): the parent's, every partition's own and every column's. Only declared text is
    // written: absent is unmanaged and `""` is no comment on a fresh relation, so neither is a
    // statement.
    for (table, spec) in &r.after {
        let relation = rule.address(rule.out.target.table_uid(table).unwrap());
        for (target, text) in described(table, spec, &relation, input.desired.ids)? {
            rule.add(
                Change::TableProperty(TablePropertyChange::SetComment {
                    target,
                    text: Some(text),
                }),
                Purpose::Describe,
            );
        }
    }
    let leaves = |ids: &RebuildIdentities| {
        ids.tables
            .iter()
            .filter(|(_, n)| **n != r.table)
            .map(|(uid, _)| rule.address(uid))
            .collect::<Vec<_>>()
    };
    let source = RebuildRelation {
        uid: input.before.ids.table_uid(&r.table).unwrap().clone(),
        name: r.table.clone(),
    };
    let source_partitions = r
        .source()
        .tables
        .iter()
        .filter(|(_, n)| **n != r.table)
        .map(|(uid, n)| RebuildRelation {
            uid: uid.clone(),
            name: n.clone(),
        })
        .collect();
    let target_partitions = leaves(&r.intent.replacement);
    let mut columns = crate::rebuild::copy_columns(r, dialect).map_err(|e| e.to_string())?;
    for column in &mut columns {
        column.target.table = parent.name.clone();
    }
    rule.add(
        Change::Partition(PartitionChange::CopyTableRows(Box::new(CopyTableRows {
            source,
            target: parent.clone(),
            columns,
            source_partitions,
            target_partitions: target_partitions.clone(),
            max_rows: r.cap(),
        }))),
        Purpose::Copy,
    );
    rule.add(
        Change::Partition(PartitionChange::AnalyzeTableTree(Box::new(
            AnalyzeTableTree {
                parent: parent.clone(),
                partitions: target_partitions.clone(),
            },
        ))),
        Purpose::Analyze,
    );
    for identities in [r.source(), &r.intent.replacement] {
        for (uid, final_name) in &identities.tables {
            let address = rule.address(uid).name;
            let old = r.source().tables.contains_key(uid);
            let (from, to) = if old {
                (final_name.clone(), address)
            } else {
                (address, final_name.clone())
            };
            rule.add(
                Change::Table(TableChange::RenameTable {
                    uid: uid.clone(),
                    from,
                    to,
                    defaults: vec![],
                }),
                Purpose::Swap,
            );
        }
    }
    let view_ids = crate::rebuild::logical_view(input.desired.ids, r);
    let sources = super::deployment::Sources {
        before: input.before,
        after: &view_ids,
    };
    let logical = rule.out.logical.clone();
    let view = sources.project(&logical)?;
    let location = |d: &Dependent, at| super::deployment::default_location(&view, &d.holds, at);
    for dependent in rule.out.closure.surfaces.clone().into_values() {
        rule.add(
            super::deployment::removal_of(
                &dependent,
                input.before.schema,
                input.before.ids,
                location(&dependent, pbps_model::plan_names::At::Start),
            )?,
            Purpose::Teardown,
        );
        let own = matches!(&dependent.holds, Holds::TablePart { table, .. } if r.before.contains_key(table));
        if !own {
            rule.add(
                super::deployment::restoration_of(
                    &dependent,
                    input.desired.schema,
                    input.desired.ids,
                    location(&dependent, pbps_model::plan_names::At::End),
                )?,
                Purpose::Restoration,
            );
        }
    }
    for (table, spec) in &r.after {
        let relation = rule.address(rule.out.target.table_uid(table).unwrap());
        let mut own: Vec<_> = spec.checks.keys().cloned().map(Part::Check).collect();
        if spec.partition_of.is_some() {
            own.extend(spec.indexes.keys().cloned().map(Part::Index));
            own.extend(spec.unique.keys().cloned().map(Part::Unique));
            own.extend(spec.exclude.keys().cloned().map(Part::Exclusion));
            own.extend(spec.primary_key.iter().cloned().map(Part::PrimaryKey));
        }
        let at = Schema {
            tables: [(relation.name.clone(), spec.clone())].into(),
            ..Default::default()
        };
        for part in own {
            let dependent = Dependent {
                described: table.shown().to_string(),
                holds: Holds::TablePart {
                    table: relation.name.clone(),
                    part,
                },
            };
            rule.add(
                super::deployment::restoration_of(&dependent, &at, &IdsFile::default(), None)?,
                Purpose::Own,
            );
        }
        for (name, fk) in &spec.foreign_keys {
            rule.add(
                Change::Constraint(ConstraintChange::AddForeignKey {
                    table: table.clone(),
                    name: name.clone(),
                    constraint: Box::new(fk.clone()),
                }),
                Purpose::Restoration,
            );
        }
    }
    let ops = rule.out.operations();
    let slot_description = rule.describe()?;
    // The description has already refused unread steps.
    let (rows, _unread) = slot_description.effects_with_unread();
    let released = ops
        .iter()
        .zip(rows)
        .filter(|(o, _)| o.role() == pbps_model::operation::Role::Teardown)
        .flat_map(|(_, fx)| fx.releases.iter().map(|(_, h)| h.clone()))
        .collect();
    let expected = index_definitions(&r.after[&r.table]);
    let invalid_recipe = |why| format!("{}: {why}", r.table.shown());
    let mut seen = BTreeSet::new();
    for mut recipe in recipes(&slot_description, &rule.out.target, &released)? {
        recipe.validate().map_err(invalid_recipe)?;
        let part = recipe.part();
        let mut definition = recipe.definition.clone();
        if let PartitionIndexDefinition::PrimaryKey(key) = &mut definition
            && r.after[&r.table]
                .primary_key
                .as_ref()
                .is_some_and(|k| k.name.is_none())
        {
            key.name = None;
        }
        if !seen.insert(part.clone())
            || expected.get(&part) != Some(&definition)
            || recipe.parent.uid != parent_uid
            || recipe.parent.name != r.table
            || recipe.clones.len() + 1 != r.intent.replacement.tables.len()
            || recipe.clones.iter().any(|c| {
                c.leaf.name == r.table
                    || r.intent.replacement.tables.get(&c.leaf.uid) != Some(&c.leaf.name)
            })
        {
            return Err(format!(
                "{}: index recipe differs from the approved parts or reserved lineage",
                r.table.shown()
            ));
        }
        recipe.parent = parent.clone();
        for clone in &mut recipe.clones {
            clone.leaf = rule.address(&clone.leaf.uid);
        }
        recipe.validate().map_err(invalid_recipe)?;
        rule.add(
            Change::Index(IndexChange::BuildPartitionedIndex(Box::new(recipe))),
            Purpose::Own,
        );
    }
    if seen != expected.keys().cloned().collect() {
        return Err(format!(
            "{}: index recipe coverage is incomplete",
            r.table.shown()
        ));
    }
    let modules: BTreeSet<_> = rule
        .out
        .closure
        .surfaces
        .values()
        .filter_map(|d| {
            if let Holds::Module(m) = &d.holds {
                Some(m.clone())
            } else {
                None
            }
        })
        .collect();
    for (role, definition) in &input.desired.schema.roles {
        for (target, permissions) in definition.declarable_grants() {
            let affected = match target {
                GrantTarget::Object(n) => {
                    r.before.contains_key(n) || modules.contains(&ModuleId::Named(n.clone()))
                }
                GrantTarget::Routine(r) => modules.contains(&ModuleId::Routine(r.clone())),
                GrantTarget::Schema(_) | GrantTarget::Sequence(_) => false,
            };
            if affected {
                rule.add(
                    Change::Permission(GrantChange::Grant {
                        role: role.clone(),
                        target: target.clone(),
                        permissions: permissions.clone(),
                    }),
                    Purpose::Restoration,
                );
            }
        }
    }
    for module in modules {
        if let ModuleId::Routine(routine) = &module {
            rule.add(
                Change::Permission(GrantChange::PublicExecution {
                    routine: routine.clone(),
                    access: if input.hints.public_execute.contains(&module) {
                        PublicAccess::Kept
                    } else {
                        PublicAccess::Revoked
                    },
                    origin: RoutineOrigin::Rebuilt,
                }),
                Purpose::Restoration,
            );
        }
    }
    // The comments of the parts the expansion makes (#2729, DEC-2729.2): a new one takes
    // none.
    let remade: Vec<_> = rule
        .out
        .parts
        .iter()
        .filter_map(|p| part_comment(&rule.out, input, &p.change.change, p.purpose))
        .collect();
    for (change, purpose) in remade {
        rule.add(change, purpose);
    }
    // Declare implicit content removals last for the existing write-write contract.
    for uid in r.source().tables.keys() {
        let relation = rule.address(uid);
        let parent = (uid != input.before.ids.table_uid(&r.table).unwrap()).then(|| {
            rule.address(input.before.ids.table_uid(&r.table).unwrap())
                .name
        });
        rule.add(
            Change::Table(TableChange::DropTable {
                uid: uid.clone(),
                name: relation.name,
                detach_from: parent,
            }),
            Purpose::Retire,
        );
    }
    rule.out.slots = rule.describe()?;
    Ok(rule.out)
}

/// Parent-owned surfaces in declaration order. Engine naming adds no logical part.
pub fn index_definitions(table: &Table) -> BTreeMap<IndexPart, PartitionIndexDefinition> {
    table
        .primary_key
        .iter()
        .map(|k| {
            (
                IndexPart::PrimaryKey,
                PartitionIndexDefinition::PrimaryKey(k.clone()),
            )
        })
        .chain(table.unique.iter().map(|(n, k)| {
            (
                IndexPart::Unique(n.clone()),
                PartitionIndexDefinition::Unique(k.clone()),
            )
        }))
        .chain(table.indexes.iter().map(|(n, k)| {
            (
                IndexPart::Index(n.clone()),
                PartitionIndexDefinition::Index(k.clone()),
            )
        }))
        .chain(table.exclude.iter().map(|(n, k)| {
            (
                IndexPart::Exclusion(n.clone()),
                PartitionIndexDefinition::Exclusion(k.clone()),
            )
        }))
        .collect()
}

/// Complete the recorded expansion at the connected continuation boundary.
/// A raw draft retains its non-executable state; only a genuine route producer
/// can complete its own engine's route (DEC-1959.5, DEC-2298.13).
pub fn continue_plan<S: super::RouteState<D>, D: Dialect>(
    plan: super::PlanningPlan<S>,
    input: &Input<'_>,
    prepared: Prepared,
    dialect: &D,
) -> Result<super::PlanningPlan<S::Output>, String> {
    if plan.changes().changes != prepared.logical {
        return Err("rebuild continuation differs from its qualified logical input".into());
    }
    let mut expanded = expand(input, prepared, dialect)?;
    expanded.changes.boundaries.enable_rebuild();
    Ok(super::plan::state(expanded.changes))
}

/// Recertify inbound releases under the execution window using the same typed
/// catalog closure as preparation. Source-owned parts retire with their tree.
pub fn recertify(
    catalog: &Catalog,
    copy: &CopyTableRows,
    before: crate::Side<'_>,
    changes: &ChangeSet,
) -> Result<(), String> {
    let closure = catalog.checked(&Root::Table(copy.source.uid.clone()), before.schema)?;
    for d in closure.surfaces.values() {
        if matches!(&d.holds, Holds::TablePart { table, .. } if table == &copy.source.name || copy.source_partitions.iter().any(|p| &p.name == table))
        {
            continue;
        }
        let removal = super::deployment::removal_of(d, before.schema, before.ids, None)?;
        if !changes.changes.iter().any(|p| p.change == removal) {
            return Err(format!(
                "{}: the reviewed rebuild does not release {}",
                copy.source.name.shown(),
                d.described
            ));
        }
    }
    Ok(())
}

/// The comment of the part `made` creates, if its declaration has one: on a
/// replacement relation under its intermediate address, as that relation's other comments are,
/// and otherwise on a table that stands under its own name.
fn part_comment(
    out: &Prepared,
    input: &Input<'_>,
    made: &Change,
    purpose: Purpose,
) -> Option<(Change, Purpose)> {
    let (on, part, name) = crate::comments::added_part(made)?;
    let (uid, table) = match out.addresses.iter().find(|a| &a.address == on) {
        Some(a) => (&a.uid, out.target.tables.get(&a.uid)?),
        None => (out.target.table_uid(on)?, on),
    };
    let spec = input
        .root
        .after
        .get(table)
        .or_else(|| input.desired.schema.tables.get(table))?;
    let text = spec
        .part_descriptions
        .get(part, name)
        .filter(|t| !t.is_empty())?;
    let target = crate::comments::part_target(uid.clone(), on.clone(), spec, part, name)?;
    let change = Change::TableProperty(TablePropertyChange::SetComment {
        target,
        text: Some(text.clone()),
    });
    let purpose = if purpose == Purpose::Own {
        Purpose::Describe
    } else {
        Purpose::Restoration
    };
    Some((change, purpose))
}

/// The comments a replacement relation is declared with, as the changes that write them on it
/// under its intermediate address: its own, then each column's. A column without a recorded
/// identity cannot be named, and the rebuild is refused rather than made without its comment.
fn described(
    table: &TableName,
    spec: &Table,
    relation: &RebuildRelation,
    ids: &IdsFile,
) -> Result<Vec<(pbps_model::CommentTarget, pbps_model::Text)>, String> {
    let mut out = Vec::new();
    if let Some(text) = spec.description.as_ref().filter(|t| !t.is_empty()) {
        out.push((
            pbps_model::CommentTarget::Table {
                uid: relation.uid.clone(),
                table: relation.name.clone(),
            },
            text.clone(),
        ));
    }
    for (name, column) in &spec.columns {
        let Some(text) = column.description.as_ref().filter(|t| !t.is_empty()) else {
            continue;
        };
        let uid = ids.column_uid(&table.column(name)).ok_or_else(|| {
            format!(
                "{}: the replacement column `{}` has a comment and no recorded identity",
                table.shown(),
                name.shown()
            )
        })?;
        out.push((
            pbps_model::CommentTarget::Column {
                uid: uid.clone(),
                column: relation.name.column(name.clone()),
            },
            text.clone(),
        ));
    }
    Ok(out)
}

/// What a plan's comment steps leave, folded in execution order: a step replaces what an
/// earlier one left on the same object, a clear included. Read from the plan once, since
/// admission asks of every declared comment of every replacement.
#[derive(Default)]
pub(super) struct Written<'a> {
    /// The text the last step leaves on each object: `None` is no comment.
    left: BTreeMap<On<'a>, Option<&'a pbps_model::Text>>,
    /// Every target a step writes or clears, a superseded one too: each is a statement.
    targets: Vec<&'a pbps_model::CommentTarget>,
}

/// What a comment is on, by identity: the swap renames a table, and a later step reaches the
/// same object under the other name.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum On<'a> {
    Table(&'a Uid),
    Column(&'a Uid),
    /// As [`pbps_model::CommentTarget::table_part`] keys a table's parts.
    Part(&'a Uid, pbps_model::Part, Option<&'a ObjectLocalName>),
}

impl<'a> Written<'a> {
    pub(super) fn of(plan: &'a [PlannedChange]) -> Self {
        let mut written = Self::default();
        for p in plan {
            let Change::TableProperty(TablePropertyChange::SetComment { target, text }) = &p.change
            else {
                continue;
            };
            // A type's and a domain check's is nothing of a rebuilt table.
            if target.type_name().is_some() {
                continue;
            }
            let on = if target.column().is_some() {
                On::Column(target.uid())
            } else if let Some((part, name)) = target.table_part() {
                On::Part(target.uid(), part, name)
            } else {
                On::Table(target.uid())
            };
            written.left.insert(on, text.as_ref());
            written.targets.push(target);
        }
        written
    }

    /// The comment the plan leaves on `on`, where a step writes one there.
    fn left<'b>(&'b self, on: On<'b>) -> Option<&'b pbps_model::Text> {
        let left: &BTreeMap<On<'b>, Option<&'b pbps_model::Text>> = &self.left;
        left.get(&on).copied().flatten()
    }
}

/// Whether the plan `written` was read from does not leave a comment the replacement
/// `declared` carries, on `relation` under its intermediate name: its own, a part's or a
/// column's. `ids` are the identities the plan ends in, which name a column under the name
/// the swap gives its table: a step may reach it under that name alone.
pub(super) fn lost_comment<'a>(
    written: &'a Written<'a>,
    ids: &'a IdsFile,
    relation: &'a RebuildRelation,
    declared: &'a Table,
) -> Option<&'static str> {
    // A declared text must be what the plan leaves, and a declared `""` must leave nothing
    // (DEC-2729.1: empty is managed, only absent is not). The replacement is new, so no
    // comment is there unless a step writes one.
    let wanted = |text: &'a pbps_model::Text| (!text.is_empty()).then_some(text);
    if let Some(text) = declared.description.as_ref()
        && written.left(On::Table(&relation.uid)) != wanted(text)
    {
        return Some("a replacement table lost its declared comment");
    }
    // Its parts, which the create leaves out and later steps add.
    for (part, name, text) in declared.part_descriptions.iter() {
        if written.left(On::Part(&relation.uid, part, name)) != wanted(text) {
            return Some("a replacement table's part lost its declared comment");
        }
    }
    let columns = std::cell::LazyCell::new(|| {
        let table = ids.tables.get(&relation.uid);
        let own = ids.columns.iter().filter(|(_, c)| Some(&c.table) == table);
        own.map(|(uid, c)| (&c.name, uid))
            .collect::<BTreeMap<_, _>>()
    });
    for (name, column) in &declared.columns {
        let Some(text) = column.description.as_ref() else {
            continue;
        };
        let Some(uid) = columns.get(name) else {
            return Some("a replacement column has a comment and no recorded identity");
        };
        if written.left(On::Column(uid)) != wanted(text) {
            return Some("a replacement column lost its declared comment");
        }
    }
    None
}

/// Why a comment on a part of the replacement tree, the relations `tree` names, is written
/// on something no step of the plan makes there. A statement takes its target's names as they
/// are, and a part's slot holds no name for a primary key
/// ([`pbps_model::CommentTarget::table_part`]), so the name a key's target gives is held to the
/// one the step making that key gives it. Which table a target's uid stands at is the identity
/// check's.
pub(super) fn misaimed_comment(
    plan: &[PlannedChange],
    written: &Written<'_>,
    tree: &BTreeSet<&Uid>,
) -> Option<&'static str> {
    // What the steps make, keyed as a comment is, with the name each gives a primary key.
    let made: BTreeMap<_, _> = plan
        .iter()
        .filter_map(|p| {
            let part = crate::comments::added_part(&p.change)?;
            let key = if let Change::Constraint(ConstraintChange::SetPrimaryKey {
                to: Some(key),
                ..
            }) = &p.change
            {
                key.name.as_ref()
            } else if let Change::Index(IndexChange::BuildPartitionedIndex(build)) = &p.change
                && let PartitionIndexDefinition::PrimaryKey(key) = &build.definition
            {
                key.name.as_ref()
            } else {
                None
            };
            Some((part, key))
        })
        .collect();
    let aimed = |target: &pbps_model::CommentTarget| {
        // A table's and a column's comment are no part's.
        let Some((part, name)) = target.table_part() else {
            return true;
        };
        let Some(key) = target
            .table()
            .and_then(|table| made.get(&(table, part, name)))
        else {
            return false;
        };
        if let pbps_model::CommentTarget::Constraint {
            constraint: pbps_model::CommentedConstraint::PrimaryKey { name: Some(given) },
            ..
        } = target
        {
            key == &Some(given)
        } else {
            true
        }
    };
    written
        .targets
        .iter()
        .any(|target| tree.contains(target.uid()) && !aimed(target))
        .then_some("a replacement table's comment names a part the plan does not make")
}

/// Check the persisted copy against its lineage and the named endpoint parts.
/// Admission preserves reviewed order; it does not invent missing operations.
pub(super) fn validate_saved(
    plan: &SavedPlan,
    dialect: &(impl Dialect + ?Sized),
) -> Result<(), String> {
    let copies: Vec<_> = plan
        .changes
        .changes
        .iter()
        .filter_map(|p| {
            if let Change::Partition(PartitionChange::CopyTableRows(c)) = &p.change {
                Some(&**c)
            } else {
                None
            }
        })
        .collect();
    // Only a copy's replacement tree reads the plan's comments, and most saved
    // plans rebuild nothing. Built on the first copy, so an ordinary plan with
    // many comment steps pays nothing for an index it never reads.
    let written = std::cell::LazyCell::new(|| Written::of(&plan.changes.changes));
    for p in &plan.changes.changes {
        if matches!(
            p.change,
            Change::Partition(PartitionChange::RebuildPartitionedTable(_))
        ) {
            return Err("an unexpanded rebuild cannot be admitted".into());
        }
        let owner = if let Change::Index(IndexChange::BuildPartitionedIndex(i)) = &p.change {
            Some(&i.parent.uid)
        } else if let Change::Partition(PartitionChange::AnalyzeTableTree(t)) = &p.change {
            Some(&t.parent.uid)
        } else {
            None
        };
        if let Change::Table(TableChange::DropTable { uid, .. }) = &p.change
            && plan.ids.rebuilds.contains_key(uid)
            && !copies.iter().any(|c| &c.source.uid == uid)
        {
            return Err("source retirement has no approved copy".into());
        }
        if owner.is_some_and(|uid| !copies.iter().any(|c| &c.target.uid == uid)) {
            return Err("an incomplete rebuild part has no copy".into());
        }
    }
    for copy in copies {
        if !dialect.rebuilds_tables() || plan.mode != PlanMode::Transactional {
            return Err("rebuild requires PostgreSQL transactional mode".into());
        }
        let (mut key, intent) = plan
            .ids
            .rebuild_into(&copy.target.uid)
            .ok_or("copy has no recorded rebuild lineage")?;
        let mut links = vec![intent.clone()];
        while key != &copy.source.uid {
            let (previous, record) = plan
                .ids
                .rebuild_into(key)
                .ok_or("copy source is not a lineage link")?;
            links.insert(0, record.clone());
            key = previous;
        }
        let table = plan
            .ids
            .tables
            .get(&copy.target.uid)
            .ok_or("replacement parent is not live")?
            .clone();
        let create = |uid: &Uid| {
            plan.changes.changes.iter().find_map(|p| {
                if let Change::Table(TableChange::CreateTable {
                    uid: u,
                    name,
                    table,
                    ..
                }) = &p.change
                    && u == uid
                {
                    Some((name, &**table))
                } else {
                    None
                }
            })
        };
        let (temporary, declared) =
            create(&copy.target.uid).ok_or("copy has no replacement definition")?;
        if temporary != &copy.target.name || !plan.changes.changes.iter().any(|p| matches!(&p.change, Change::Table(TableChange::DropTable {uid,..}) if uid == &copy.source.uid)) || !plan.changes.changes.iter().any(|p| matches!(&p.change, Change::Partition(PartitionChange::AnalyzeTableTree(t)) if t.parent == copy.target && t.partitions == copy.target_partitions)) {
            return Err("copy has incomplete creation, analysis or retirement".into());
        }
        let mut source = Table::default();
        for column in &copy.columns {
            if let Some(s) = &column.source {
                source.columns.insert(
                    s.column.name.clone(),
                    Column {
                        collation: s.collation.clone(),
                        ..Column::new(s.ty.clone())
                    },
                );
            }
        }
        let root = RebuildPartitionedTable {
            table: table.clone(),
            intent: links.pop().unwrap(),
            earlier: links,
            before: [(table.clone(), source)].into(),
            after: [(table.clone(), declared.clone())].into(),
        };
        let mut expected =
            crate::rebuild::copy_columns(&root, dialect).map_err(|e| e.to_string())?;
        for column in &mut expected {
            column.target.table = copy.target.name.clone();
        }
        if copy.max_rows != root.cap()
            || copy.columns != expected
            || root.source().tables.get(&copy.source.uid) != Some(&copy.source.name)
        {
            return Err("copy projection or cap differs from its approved lineage".into());
        }
        let sources: BTreeMap<_, _> = std::iter::once(&copy.source)
            .chain(&copy.source_partitions)
            .map(|r| (r.uid.clone(), r.name.clone()))
            .collect();
        let targets: BTreeSet<_> = std::iter::once(&copy.target)
            .chain(&copy.target_partitions)
            .map(|r| r.uid.clone())
            .collect();
        if sources != root.source().tables
            || sources.len() != 1 + copy.source_partitions.len()
            || targets != root.intent.replacement.tables.keys().cloned().collect()
            || targets.len() != 1 + copy.target_partitions.len()
        {
            return Err("copy tree membership differs from its approved lineage".into());
        }
        // Every comment the replacement tree is declared with is in the plan, written on the
        // relation under its intermediate name (#2729). A saved plan made without them would
        // rebuild the tables and lose the comments the state records.
        for relation in std::iter::once(&copy.target).chain(&copy.target_partitions) {
            if let Some((_, declared)) = create(&relation.uid)
                && let Some(lost) = lost_comment(&written, &plan.ids, relation, declared)
            {
                return Err(lost.into());
            }
        }
        // And none of them names, on a replacement, what the plan does not make there.
        let tree = std::iter::once(&copy.target)
            .chain(&copy.target_partitions)
            .map(|relation| &relation.uid)
            .collect();
        if let Some(misaimed) = misaimed_comment(&plan.changes.changes, &written, &tree) {
            return Err(misaimed.into());
        }
        for relation in std::iter::once(&copy.target).chain(&copy.target_partitions) {
            let final_name = root
                .intent
                .replacement
                .tables
                .get(&relation.uid)
                .ok_or("foreign replacement member")?;
            if create(&relation.uid).map(|v| v.0) != Some(&relation.name) || !plan.changes.changes.iter().any(|p| matches!(&p.change, Change::Table(TableChange::RenameTable {uid,from,to,..}) if uid == &relation.uid && from == &relation.name && to == final_name)) { return Err("replacement member has no reviewed name swap".into()); }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A comment on a replacement's part names what a step of the plan makes there: a primary
    /// key's explicit name is the one its build gives it, whether the build is the key's own or
    /// a partitioned parent's. Negatives: a name the build does not give, a name no step makes
    /// of that kind, and a table no step makes the part on are refused; a table's and a
    /// column's comment, and one on a table outside the tree, are not this check's.
    #[test]
    fn a_rebuilds_part_comment_names_what_the_plan_makes_there() {
        use pbps_model::{CommentTarget, CommentedConstraint, PrimaryKey};
        let uid = |text: &str| text.parse::<Uid>().unwrap();
        let tree_uid = uid("t_aaaaaa");
        let tree = BTreeSet::from([&tree_uid]);
        let under = TableName::new("app", "t_new");
        let standing = TableName::new("app", "t");
        let key = |name: Option<&str>| PrimaryKey {
            name: name.map(Into::into),
            columns: vec!["a".into()],
            storage_parameters: Default::default(),
            filegroup: None,
        };
        let own_key = |name| {
            PlannedChange::new(Change::Constraint(ConstraintChange::SetPrimaryKey {
                table: under.clone(),
                from: None,
                to: Some(key(name)),
                nonclustered: false,
            }))
        };
        let parents_key = PlannedChange::new(Change::Index(IndexChange::BuildPartitionedIndex(
            Box::new(pbps_model::BuildPartitionedIndex {
                parent: RebuildRelation {
                    uid: tree_uid.clone(),
                    name: under.clone(),
                },
                name: "t_pk".into(),
                definition: PartitionIndexDefinition::PrimaryKey(key(Some("t_pk"))),
                clones: Vec::new(),
            }),
        )));
        let check = PlannedChange::new(Change::Constraint(ConstraintChange::AddCheck {
            table: under.clone(),
            name: "ck".into(),
            constraint: pbps_model::CheckConstraint {
                expression: "a > 0".into(),
            },
        }));
        // A rebuild adds a foreign key after the swap, under the table's own name.
        let reference = PlannedChange::new(Change::Constraint(ConstraintChange::AddForeignKey {
            table: standing.clone(),
            name: "fk".into(),
            constraint: Box::new(pbps_model::ForeignKey {
                columns: vec!["a".into()],
                references_table: TableName::new("app", "r"),
                references_columns: vec!["a".into()],
                on_delete: Default::default(),
                on_update: Default::default(),
            }),
        }));
        let comment = |target| {
            PlannedChange::new(Change::TableProperty(TablePropertyChange::SetComment {
                target,
                text: Some("said".into()),
            }))
        };
        let on = |relation: &Uid, table: &TableName, constraint| {
            comment(CommentTarget::Constraint {
                uid: relation.clone(),
                table: table.clone(),
                constraint,
            })
        };
        let keyed = |name: Option<&str>| CommentedConstraint::PrimaryKey {
            name: name.map(Into::into),
        };
        let checked = |name: &str| CommentedConstraint::Check { name: name.into() };
        let referring = || CommentedConstraint::ForeignKey { name: "fk".into() };
        let refused = |build: &PlannedChange, written: PlannedChange| {
            let plan = [build.clone(), check.clone(), reference.clone(), written];
            misaimed_comment(&plan, &Written::of(&plan), &tree).is_some()
        };

        let named = own_key(Some("t_pk"));
        let unnamed = own_key(None);
        for build in [&named, &parents_key] {
            for name in [None, Some("t_pk")] {
                assert!(
                    !refused(build, on(&tree_uid, &under, keyed(name))),
                    "{name:?}"
                );
            }
            for name in ["ck", "other"] {
                assert!(
                    refused(build, on(&tree_uid, &under, keyed(Some(name)))),
                    "{name}"
                );
            }
        }
        assert!(!refused(&unnamed, on(&tree_uid, &under, keyed(None))));
        assert!(refused(
            &unnamed,
            on(&tree_uid, &under, keyed(Some("t_pk")))
        ));
        assert!(!refused(&named, on(&tree_uid, &under, checked("ck"))));
        assert!(!refused(&named, on(&tree_uid, &standing, referring())));
        for written in [
            on(&tree_uid, &under, checked("t_pk")),
            on(
                &tree_uid,
                &under,
                CommentedConstraint::Unique { name: "ck".into() },
            ),
            on(&tree_uid, &standing, checked("ck")),
            on(&tree_uid, &under, referring()),
            comment(CommentTarget::Index {
                uid: tree_uid.clone(),
                table: under.clone(),
                name: "t_pk".into(),
            }),
        ] {
            assert!(refused(&named, written.clone()), "{written:?}");
        }
        // A statement a later one supersedes still runs: either order of a wrong and a right
        // name on the one key is refused.
        let right = on(&tree_uid, &under, keyed(Some("t_pk")));
        let wrong = on(&tree_uid, &under, keyed(Some("ck")));
        for [first, second] in [[&right, &wrong], [&wrong, &right]] {
            let plan = [named.clone(), first.clone(), second.clone()];
            assert!(misaimed_comment(&plan, &Written::of(&plan), &tree).is_some());
        }
        // No key is built at all.
        let alone = [on(&tree_uid, &under, keyed(None))];
        assert!(misaimed_comment(&alone, &Written::of(&alone), &tree).is_some());
        for written in [
            on(&uid("t_bbbbbb"), &standing, keyed(Some("ck"))),
            comment(CommentTarget::Table {
                uid: tree_uid.clone(),
                table: under.clone(),
            }),
            comment(CommentTarget::Column {
                uid: uid("c_aaaaaa"),
                column: under.column("a"),
            }),
        ] {
            assert!(!refused(&named, written.clone()), "{written:?}");
        }
    }

    /// A saved rebuild is admitted only with every part's declared comment written on the
    /// replacement: on this relation, on this part, with this text. Negatives: `""` and no
    /// declaration ask for nothing (#2729, DEC-2729.2).
    #[test]
    fn a_rebuild_without_a_parts_declared_comment_is_refused() {
        let relation = RebuildRelation {
            uid: "t_aaaaaa".parse().unwrap(),
            name: TableName::new("app", "t_new"),
        };
        let declared = |text: &str| {
            let mut table = Table::default();
            table
                .part_descriptions
                .indexes
                .insert("ix".into(), text.into());
            table
        };
        let written = |uid: &str, index: &str, text: &str| {
            vec![PlannedChange::new(Change::TableProperty(
                TablePropertyChange::SetComment {
                    target: CommentTarget::Index {
                        uid: uid.parse().unwrap(),
                        table: relation.name.clone(),
                        name: index.into(),
                    },
                    text: Some(text.into()),
                },
            ))]
        };
        let lost = |plan: &[PlannedChange], table: &Table| {
            lost_comment(&Written::of(plan), &IdsFile::default(), &relation, table).is_some()
        };
        let held = declared("held");
        assert!(!lost(&written("t_aaaaaa", "ix", "held"), &held));
        for plan in [
            Vec::new(),
            written("t_bbbbbb", "ix", "held"),
            written("t_aaaaaa", "other", "held"),
            written("t_aaaaaa", "ix", "someone else's"),
        ] {
            assert!(lost(&plan, &held), "{plan:?}");
        }
        assert!(!lost(&[], &declared("")));
        assert!(!lost(&[], &Table::default()));
        // A primary key's, whatever name the statement takes. Negative: a constraint of
        // another kind does not write it.
        let mut keyed = Table::default();
        keyed.part_descriptions.primary_key = Some("held".into());
        let on = |constraint| {
            vec![PlannedChange::new(Change::TableProperty(
                TablePropertyChange::SetComment {
                    target: CommentTarget::Constraint {
                        uid: relation.uid.clone(),
                        table: relation.name.clone(),
                        constraint,
                    },
                    text: Some("held".into()),
                },
            ))]
        };
        for name in [None, Some("t_key".into())] {
            assert!(!lost(
                &on(pbps_model::CommentedConstraint::PrimaryKey { name }),
                &keyed
            ));
        }
        let check = pbps_model::CommentedConstraint::Check { name: "ix".into() };
        assert!(lost(&on(check), &keyed));
    }
}
