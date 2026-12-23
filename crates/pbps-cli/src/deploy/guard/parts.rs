use std::collections::{BTreeMap, BTreeSet};

use pbps_model::IndexChange;
use pbps_model::TablePropertyChange;
use pbps_model::{
    Change, ChangeSet, IndexPart, Part, PartAfter, PartDefinition, Schema, Table, TableName,
    plan_names::{At, Holder, PlanNames},
};

use super::super::{exclusion_as_declared, index_as_declared, primary_key_as_declared};
use super::Fields;

/// The primary key has no map name; names in different part namespaces never
/// exempt one another (DECISIONS 168).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Slot<'a> {
    PrimaryKey,
    Unique(&'a str),
    ForeignKey(&'a str),
    Check(&'a str),
    Exclusion(&'a str),
    Policy(&'a str),
    Index(&'a str),
    Computed(&'a str),
}

impl<'a> Slot<'a> {
    /// The slot a comment is on; none for a kind that holds no comment.
    fn commented(part: Part, name: Option<&'a pbps_model::ObjectLocalName>) -> Option<Self> {
        let named = || name.map(pbps_model::ObjectLocalName::raw);
        Some(match part {
            Part::PrimaryKey => Self::PrimaryKey,
            Part::Unique => Self::Unique(named()?),
            Part::ForeignKey => Self::ForeignKey(named()?),
            Part::Check => Self::Check(named()?),
            Part::Exclusion => Self::Exclusion(named()?),
            Part::Index => Self::Index(named()?),
            Part::Computed | Part::Policy => return None,
        })
    }

    /// The comment a read holds for the part, an empty one being none.
    fn comment<'t>(&self, table: &Fields<'t>) -> Option<&'t str> {
        let held = table.part_descriptions;
        match self {
            Self::PrimaryKey => held.primary_key.as_ref(),
            Self::Unique(n) => held.unique.get(*n),
            Self::ForeignKey(n) => held.foreign_keys.get(*n),
            Self::Check(n) => held.checks.get(*n),
            Self::Exclusion(n) => held.exclude.get(*n),
            Self::Index(n) => held.indexes.get(*n),
            // No comment is held on these.
            Self::Policy(_) | Self::Computed(_) => None,
        }
        .filter(|text| !text.is_empty())
        .map(pbps_model::Text::raw)
    }

    /// The part as a message names it.
    fn said(&self) -> String {
        match self {
            Self::PrimaryKey => self.kind().to_owned(),
            Self::Unique(_)
            | Self::ForeignKey(_)
            | Self::Check(_)
            | Self::Exclusion(_)
            | Self::Policy(_)
            | Self::Index(_)
            | Self::Computed(_) => format!(
                "{} `{}`",
                self.kind(),
                pbps_model::escape::Escaped(self.name())
            ),
        }
    }

    fn of(part: pbps_model::PartChange<'a>) -> Self {
        match part.part() {
            Part::PrimaryKey => Self::PrimaryKey,
            Part::Unique => Self::Unique(part.name.expect("named unique")),
            Part::ForeignKey => Self::ForeignKey(part.name.expect("named foreign key")),
            Part::Check => Self::Check(part.name.expect("named check")),
            Part::Exclusion => Self::Exclusion(part.name.expect("named exclusion")),
            Part::Policy => Self::Policy(part.name.expect("named policy")),
            Part::Index => Self::Index(part.name.expect("named index")),
            Part::Computed => Self::Computed(part.name.expect("named computed column")),
        }
    }

    fn index(part: &'a IndexPart) -> Self {
        match part {
            IndexPart::PrimaryKey => Self::PrimaryKey,
            IndexPart::Unique(name) => Self::Unique(name.raw()),
            IndexPart::Index(name) => Self::Index(name.raw()),
            IndexPart::Exclusion(name) => Self::Exclusion(name.raw()),
        }
    }

    fn name(self) -> &'a str {
        match self {
            Self::PrimaryKey => "",
            Self::Unique(n)
            | Self::ForeignKey(n)
            | Self::Policy(n)
            | Self::Check(n)
            | Self::Exclusion(n)
            | Self::Index(n)
            | Self::Computed(n) => n,
        }
    }

    fn kind(self) -> &'static str {
        match self {
            Self::PrimaryKey => "primary key",
            Self::Unique(_) => "unique",
            Self::ForeignKey(_) => "foreign key",
            Self::Check(_) => "check",
            Self::Exclusion(_) => "exclusion constraint",
            Self::Policy(_) => "row policy",
            Self::Index(_) => "index",
            Self::Computed(_) => "computed column",
        }
    }

    /// Layout is compared separately; equality here holds the complete catalog
    /// definition, including stored check/filter text (SPEC 7.6).
    fn read<'t>(self, table: &Fields<'t>) -> Option<PartDefinition<'t>> {
        Some(match self {
            Self::PrimaryKey => PartDefinition::PrimaryKey(table.primary_key.as_ref()?, false),
            Self::Unique(n) => PartDefinition::Unique(table.unique.get(n)?, false),
            Self::ForeignKey(n) => PartDefinition::ForeignKey(table.foreign_keys.get(n)?),
            Self::Check(n) => PartDefinition::Check(table.checks.get(n)?),
            Self::Exclusion(n) => PartDefinition::Exclusion(table.exclude.get(n)?),
            Self::Policy(n) => PartDefinition::Policy(table.row_policies.get(n)?),
            Self::Index(n) => PartDefinition::Index(table.indexes.get(n)?, false),
            Self::Computed(n) => PartDefinition::Computed(table.computed.get(n)?),
        })
    }

    fn all(table: &Fields<'a>) -> BTreeSet<Self> {
        std::iter::once(Self::PrimaryKey)
            .chain(table.unique.keys().map(|n| Self::Unique(n.raw())))
            .chain(table.foreign_keys.keys().map(|n| Self::ForeignKey(n.raw())))
            .chain(table.row_policies.keys().map(|n| Self::Policy(n)))
            .chain(table.checks.keys().map(|n| Self::Check(n.raw())))
            .chain(table.exclude.keys().map(|n| Self::Exclusion(n.raw())))
            .chain(table.indexes.keys().map(|n| Self::Index(n.raw())))
            .chain(table.computed.keys().map(|n| Self::Computed(n.raw())))
            .collect()
    }
}

/// A kept part that reads differently across two reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PartMoved {
    table: TableName,
    primary_key: bool,
    /// The part as a message names it (`check `ck``).
    part: String,
    /// The text of the part on each side where it has one: a check's
    /// expression, a filtered index's predicate.
    before: Option<String>,
    after: Option<String>,
}

impl PartMoved {
    fn text(definition: &PartDefinition<'_>) -> Option<String> {
        match definition {
            PartDefinition::Check(check) => Some(check.expression.clone()),
            PartDefinition::Index(index, _) => index.filter.clone(),
            PartDefinition::PrimaryKey(..)
            | PartDefinition::Unique(..)
            | PartDefinition::ForeignKey(_)
            | PartDefinition::Exclusion(_)
            | PartDefinition::Computed(_)
            | PartDefinition::Policy(_) => None,
        }
    }

    /// What `apply` says of it: the moved part is another session's change.
    pub(crate) fn as_apply_says(&self) -> String {
        if self.primary_key {
            format!("{} has a different primary key", self.table.shown())
        } else {
            format!(
                "{} {} is not as the plan left it",
                self.table.shown(),
                self.part
            )
        }
    }

    /// What the rehearsal says of it: the plan's own statements made the
    /// change, and both texts are shown where the part has one.
    pub(crate) fn as_the_plan_made_it(&self) -> String {
        let text = |side: &Option<String>| match side {
            Some(text) => format!("`{}`", pbps_model::escape::Escaped(text)),
            None => "no text".to_owned(),
        };
        format!(
            "{} {}: before the plan's statements {}, after them {}",
            self.table.shown(),
            self.part,
            text(&self.before),
            text(&self.after)
        )
    }
}

/// Last setting wins for each parameter, whether it sets or resets it. This
/// folds multiple statements without replaying each against the same baseline.
#[derive(Default)]
struct Parameters<'a>(BTreeMap<&'a str, Option<&'a str>>);

impl<'a> Parameters<'a> {
    fn extend(&mut self, set: &'a BTreeMap<String, String>, reset: &'a BTreeSet<String>) {
        self.0.extend(reset.iter().map(|k| (k.as_str(), None)));
        self.0
            .extend(set.iter().map(|(k, v)| (k.as_str(), Some(v.as_str()))));
    }

    fn apply(&self, parameters: &mut BTreeMap<String, String>) {
        for (key, value) in &self.0 {
            match value {
                Some(value) => {
                    parameters.insert((*key).to_owned(), (*value).to_owned());
                }
                None => {
                    parameters.remove(*key);
                }
            }
        }
    }

    fn with<R>(
        &self,
        definition: PartDefinition<'_>,
        check: impl FnOnce(PartDefinition<'_>) -> R,
    ) -> R {
        if self.0.is_empty() {
            return check(definition);
        }
        match definition {
            PartDefinition::PrimaryKey(value, clustered) => {
                let mut value = value.clone();
                self.apply(&mut value.storage_parameters);
                check(PartDefinition::PrimaryKey(&value, clustered))
            }
            PartDefinition::Unique(value, clustered) => {
                let mut value = value.clone();
                self.apply(&mut value.storage_parameters);
                check(PartDefinition::Unique(&value, clustered))
            }
            PartDefinition::Index(value, clustered) => {
                let mut value = value.clone();
                self.apply(&mut value.storage_parameters);
                check(PartDefinition::Index(&value, clustered))
            }
            PartDefinition::Exclusion(value) => {
                let mut value = value.clone();
                self.apply(&mut value.storage_parameters);
                check(PartDefinition::Exclusion(&value))
            }
            PartDefinition::ForeignKey(_)
            | PartDefinition::Policy(_)
            | PartDefinition::Check(_)
            | PartDefinition::Computed(_) => check(definition),
        }
    }
}

#[derive(Default)]
struct Effect<'a> {
    after: Option<PartAfter<'a>>,
    parameters: Parameters<'a>,
    storage_order: Option<usize>,
}

#[derive(Default)]
struct Parts<'a> {
    effects: BTreeMap<Slot<'a>, Effect<'a>>,
    /// The comment this plan sets on a part, `None` for none (#2729).
    comments: BTreeMap<Slot<'a>, Option<&'a str>>,
    layout: Vec<(Slot<'a>, PartAfter<'a>)>,
}

pub(crate) struct PartChanges<'a>(BTreeMap<TableName, Parts<'a>>);

/// Resolve at the statement boundary before asking for the surviving endpoint.
/// A retired UID must not lend its effects to the next occupant of its name.
pub(super) fn final_table(names: &PlanNames<'_>, table: &TableName, at: At) -> Option<TableName> {
    match names.holder(table, at) {
        Holder::Tracked(uid) => names.table_at(uid, At::End).cloned(),
        Holder::Unmanaged => Some(table.clone()),
        Holder::Vacant => None,
    }
}

impl<'a> PartChanges<'a> {
    /// CREATE's payload and separately emitted parts describe one final shape.
    /// Replacements supersede the payload; settings apply to that surviving
    /// definition, in the same fold used for existing tables.
    pub(super) fn created(&self, name: &TableName, table: &mut Table) {
        let Some(parts) = self.0.get(name) else {
            return;
        };
        let fields = Fields::of(table);
        let expected_holder = parts.holder(holder(&fields));
        // Own the selector before mutating the table it may borrow from.
        let selector = match expected_holder {
            Some(Slot::PrimaryKey) => None,
            Some(Slot::Unique(n)) => Some(pbps_model::Clustered::Unique(n.to_owned().into())),
            Some(Slot::Index(n)) => Some(pbps_model::Clustered::Index(n.to_owned().into())),
            None => Some(pbps_model::Clustered::Heap),
            Some(
                Slot::ForeignKey(_)
                | Slot::Check(_)
                | Slot::Exclusion(_)
                | Slot::Computed(_)
                | Slot::Policy(_),
            ) => {
                unreachable!("only index-backed parts hold rows")
            }
        };
        for (slot, effect) in &parts.effects {
            if let Some(after) = effect.after {
                match after {
                    PartAfter::Standing(definition) => {
                        let name = slot.name().to_owned();
                        match definition {
                            PartDefinition::PrimaryKey(value, _) => {
                                table.primary_key = Some(value.clone())
                            }
                            PartDefinition::Unique(value, _) => {
                                table.unique.insert(name.into(), value.clone());
                            }
                            PartDefinition::ForeignKey(value) => {
                                table.foreign_keys.insert(name.into(), value.clone());
                            }
                            PartDefinition::Policy(value) => {
                                table.row_policies.insert(name, value.clone());
                            }
                            PartDefinition::Check(value) => {
                                table.checks.insert(name.into(), value.clone());
                            }
                            PartDefinition::Index(value, _) => {
                                table.indexes.insert(name.into(), value.clone());
                            }
                            PartDefinition::Exclusion(value) => {
                                table.exclude.insert(name.into(), value.clone());
                            }
                            PartDefinition::Computed(value) => {
                                table.computed.insert(name.into(), value.clone());
                            }
                        }
                    }
                    PartAfter::Gone(_) => match slot {
                        Slot::PrimaryKey => table.primary_key = None,
                        Slot::Unique(n) => {
                            table.unique.remove(*n);
                        }
                        Slot::ForeignKey(n) => {
                            table.foreign_keys.remove(*n);
                        }
                        Slot::Policy(n) => {
                            table.row_policies.remove(*n);
                        }
                        Slot::Check(n) => {
                            table.checks.remove(*n);
                        }
                        Slot::Index(n) => {
                            table.indexes.remove(*n);
                        }
                        Slot::Exclusion(n) => {
                            table.exclude.remove(*n);
                        }
                        Slot::Computed(n) => {
                            table.computed.remove(*n);
                        }
                    },
                }
            }
            let parameters = match slot {
                Slot::PrimaryKey => table
                    .primary_key
                    .as_mut()
                    .map(|p| &mut p.storage_parameters),
                Slot::Unique(n) => table.unique.get_mut(*n).map(|p| &mut p.storage_parameters),
                Slot::Index(n) => table.indexes.get_mut(*n).map(|p| &mut p.storage_parameters),
                Slot::Exclusion(n) => table.exclude.get_mut(*n).map(|p| &mut p.storage_parameters),
                Slot::ForeignKey(_) | Slot::Check(_) | Slot::Computed(_) | Slot::Policy(_) => None,
            };
            if let Some(parameters) = parameters {
                effect.parameters.apply(parameters);
            }
        }
        table.clustered = selector;
    }

    pub(crate) fn of(changes: &'a ChangeSet, names: &PlanNames<'_>) -> Self {
        let mut tables: BTreeMap<TableName, Parts<'a>> = BTreeMap::new();
        for (i, change) in changes.changes.iter().enumerate() {
            if let Change::TableProperty(TablePropertyChange::SetComment { target, text }) =
                &change.change
                && let Some((part, name)) = target.table_part()
                && let Some(slot) = Slot::commented(part, name)
                && let Some(on) = target.table()
                && let Some(table) = final_table(names, on, At::Before(i))
            {
                let text = text.as_ref().filter(|t| !t.is_empty());
                tables
                    .entry(table)
                    .or_default()
                    .comments
                    .insert(slot, text.map(pbps_model::Text::raw));
            }
            if let Some(part) = change.change.constraints()
                && let Some(table) = final_table(names, part.table, At::Before(i))
            {
                let parts = tables.entry(table).or_default();
                let slot = Slot::of(part);
                // A replacement installs its own parameters, discarding any
                // setting made on the previous definition (DECISIONS 169).
                parts.effects.insert(
                    slot,
                    Effect {
                        after: Some(part.after),
                        ..Default::default()
                    },
                );
                parts.layout.push((slot, part.after));
            }
            // What a parent's addition takes of its partitions' own is theirs no
            // longer from its statement on (DEC-1671.3).
            let exclusion = matches!(change.change, Change::Constraint(_));
            for of in pbps_model::adoption::adopts(&change.change) {
                let Some(table) = final_table(names, &of.table, At::Before(i)) else {
                    continue;
                };
                let effects = &mut tables.entry(table).or_default().effects;
                for name in &of.adopted {
                    let (slot, part) = if exclusion {
                        (Slot::Exclusion(name.raw()), Part::Exclusion)
                    } else {
                        (Slot::Index(name.raw()), Part::Index)
                    };
                    let after = Some(PartAfter::Gone(part));
                    effects.insert(
                        slot,
                        Effect {
                            after,
                            ..Default::default()
                        },
                    );
                }
            }
            if let Change::Index(IndexChange::SetIndexStorageParameters {
                table,
                target,
                set,
                reset,
                ..
            }) = &change.change
                && let Some(table) = final_table(names, table, At::Before(i))
            {
                let effect = tables
                    .entry(table)
                    .or_default()
                    .effects
                    .entry(Slot::index(target))
                    .or_default();
                effect.parameters.extend(set, reset);
                effect.storage_order.get_or_insert(i);
            }
        }
        Self(tables)
    }

    /// The parts that stand across two reads and read differently, none of
    /// them one this plan writes. Returned and not worded, so that `apply` and
    /// the rehearsal each say it in their own sentence (#3323).
    pub(crate) fn kept(
        &self,
        name: &TableName,
        was: &Fields<'_>,
        now: &Fields<'_>,
        pending: Option<&Table>,
    ) -> Vec<PartMoved> {
        let mut moved = Vec::new();
        let parts = self.0.get(name);
        for slot in Slot::all(was).union(&Slot::all(now)) {
            if parts.is_some_and(|parts| parts.effects.contains_key(slot)) {
                continue;
            }
            let (before, after) = (slot.read(was), slot.read(now));
            // Later CREATE statements may add a part; once checkpointed its
            // definition is kept exactly, even if its declaration is opaque.
            if *slot != Slot::PrimaryKey
                && before.is_none()
                && after.is_some()
                && pending.is_some_and(|declared| slot.read(&Fields::of(declared)).is_some())
            {
                continue;
            }
            if before != after {
                moved.push(PartMoved {
                    table: name.clone(),
                    primary_key: *slot == Slot::PrimaryKey,
                    part: slot.said(),
                    before: before.as_ref().and_then(PartMoved::text),
                    after: after.as_ref().and_then(PartMoved::text),
                });
            }
        }
        moved
    }

    /// The comments of the parts that stand across two reads (#2729): kept,
    /// or, where this plan sets one, not yet or already set. One the plan drops or makes again
    /// is not compared here; what it sets on a new one is [`Self::after`]'s.
    pub(crate) fn comments(
        &self,
        name: &TableName,
        was: &Fields<'_>,
        now: &Fields<'_>,
        moved: &mut Vec<String>,
    ) {
        let parts = self.0.get(name);
        for slot in Slot::all(was).intersection(&Slot::all(now)) {
            // Every table has a primary-key slot, with or without a key, and a read
            // holds no partition's clone: a key an attach takes as one, or a detach
            // returns, is on one side only. Its comment was not read on the other,
            // which is not a comment that is gone or new.
            if slot.read(was).is_none() || slot.read(now).is_none() {
                continue;
            }
            let made_again = parts
                .and_then(|parts| parts.effects.get(slot))
                .is_some_and(|effect| effect.after.is_some());
            if made_again {
                continue;
            }
            let (before, after) = (slot.comment(was), slot.comment(now));
            let planned = parts.and_then(|parts| parts.comments.get(slot));
            if after != before && planned != Some(&after) {
                moved.push(format!(
                    "{name} {} has a comment other than the one this plan leaves",
                    slot.said(),
                    name = name.shown()
                ));
            }
        }
    }

    pub(crate) fn storage(
        &self,
        name: &TableName,
        was: &Fields<'_>,
        now: &Fields<'_>,
        whole: bool,
        moved: &mut Vec<String>,
    ) {
        let Some(parts) = self.0.get(name) else {
            return;
        };
        let mut settings: Vec<_> = parts
            .effects
            .iter()
            .filter_map(|(slot, effect)| {
                // A replacement's complete declared definition is checked by
                // `after`; only a setting on a kept part derives from the read.
                (effect.after.is_none())
                    .then_some(effect.storage_order)
                    .flatten()
                    .map(|order| (order, slot, effect))
            })
            .collect();
        settings.sort_by_key(|(order, _, _)| *order);
        for (_, slot, effect) in settings {
            let Some(before) = slot.read(was) else {
                continue;
            };
            let after = slot.read(now);
            let held = effect
                .parameters
                .with(before, |expected| after == Some(expected))
                || (!whole && after == Some(before));
            if !held {
                let what = if *slot == Slot::PrimaryKey {
                    slot.kind().to_owned()
                } else {
                    format!(
                        "{} `{}`",
                        slot.kind(),
                        pbps_model::escape::Escaped(slot.name())
                    )
                };
                moved.push(format!("{name} {what} is not the one this plan leaves: its index storage parameters set, and nothing else changed", name = name.shown()));
            }
        }
    }

    pub(crate) fn layout(
        &self,
        name: &TableName,
        was: &Fields<'_>,
        now: &Fields<'_>,
        moved: &mut Vec<String>,
    ) {
        let (before, after) = (holder(was), holder(now));
        if before == after {
            return;
        }
        let parts = self.0.get(name);
        let expected = parts.map_or(before, |parts| parts.holder(before));
        let touched = parts.is_some_and(|parts| {
            parts
                .layout
                .iter()
                .any(|(slot, _)| before == Some(*slot) || after == Some(*slot))
        });
        if !touched || !(after.is_none() || after == expected) {
            moved.push(format!("{name} is clustered differently from the table the plan was approved over, and no change of this plan moves its clustered index there", name = name.shown()));
        }
    }

    pub(crate) fn after(&self, schema: &Schema, moved: &mut Vec<String>) {
        for (name, parts) in &self.0 {
            let Some(table) = schema.tables.get(name) else {
                continue;
            };
            let table = &Fields::of(table);
            for (slot, text) in &parts.comments {
                if slot.read(table).is_some() && slot.comment(table) != *text {
                    moved.push(format!(
                        "{name} {} has a comment other than the one this plan sets",
                        slot.said(),
                        name = name.shown()
                    ));
                }
            }
            for (slot, effect) in &parts.effects {
                let Some(after) = effect.after else {
                    continue;
                };
                let (kind, part_name) = (slot.kind(), slot.name());
                match after {
                    PartAfter::Standing(definition) => {
                        if effect.parameters.with(definition, |definition| {
                            part_as_planned(definition, table, part_name)
                        }) == Some(false)
                        {
                            moved.push(format!("{name} {kind} `{part_name}` is there, and is not the one this plan adds", name = name.shown(), part_name = pbps_model::escape::Escaped(part_name)));
                        } else if slot.read(table).is_none() {
                            moved.push(format!(
                                "{name} {kind} `{part_name}` is not there, and this plan writes it",
                                name = name.shown(),
                                part_name = pbps_model::escape::Escaped(part_name),
                            ));
                        }
                    }
                    PartAfter::Gone(_) => {
                        if slot.read(table).is_some() {
                            moved.push(format!("{name} {kind} `{part_name}` is still there, and this plan removes it", name = name.shown(), part_name = pbps_model::escape::Escaped(part_name)));
                        }
                    }
                }
            }
        }
    }
}

impl Parts<'_> {
    fn holder<'a>(&'a self, mut holder: Option<Slot<'a>>) -> Option<Slot<'a>> {
        for (slot, effect) in &self.layout {
            if holder == Some(*slot) {
                holder = None;
            }
            if clustered(*effect) {
                holder = Some(*slot);
            }
        }
        holder
    }
}

pub(super) fn created_layout(expected: &Table, now: &Fields<'_>, whole: bool) -> bool {
    let expected = Fields::of(expected);
    let target = holder(&expected);
    let built = target.is_none_or(|slot| slot.read(now).is_some());
    !(built || whole) || target == holder(now)
}

fn holder<'a>(table: &Fields<'a>) -> Option<Slot<'a>> {
    match table.clustered {
        None if table.primary_key.is_some() => Some(Slot::PrimaryKey),
        Some(pbps_model::Clustered::Unique(n)) => Some(Slot::Unique(n.raw())),
        Some(pbps_model::Clustered::Index(n)) => Some(Slot::Index(n.raw())),
        None | Some(pbps_model::Clustered::Heap) => None,
    }
}

fn clustered(after: PartAfter<'_>) -> bool {
    match after {
        PartAfter::Standing(
            PartDefinition::PrimaryKey(_, clustered)
            | PartDefinition::Unique(_, clustered)
            | PartDefinition::Index(_, clustered),
        ) => clustered,
        PartAfter::Standing(
            PartDefinition::ForeignKey(_)
            | PartDefinition::Policy(_)
            | PartDefinition::Check(_)
            | PartDefinition::Exclusion(_)
            | PartDefinition::Computed(_),
        )
        | PartAfter::Gone(_) => false,
    }
}

/// Whether a part read back is the one the plan adds it as, or `None` where
/// the definition has nothing a read-back can be held to: a check is nothing
/// but an expression and SQL Server rewrites it (167), so its name is all
/// that is comparable (DECISIONS 183).
///
/// `None` as well where the part is not there at all: absent and wrong are
/// two different findings, and the presence check answers for the first.
fn part_as_planned(
    planned: pbps_model::PartDefinition<'_>,
    table: &Fields<'_>,
    name: &str,
) -> Option<bool> {
    use pbps_model::PartDefinition;
    // The layout is held with the rest: which index is clustered is read
    // back as the table's selector, so a key the engine built nonclustered
    // where the plan built it clustered is movement, not the plan's result
    // (#1178).
    Some(match planned {
        PartDefinition::PrimaryKey(was, clustered) => {
            primary_key_as_declared(was, table.primary_key.as_ref()?)
                && (holder(table) == Some(Slot::PrimaryKey)) == clustered
        }
        // A unique constraint is nothing but its columns, its index's
        // storage parameters (#1442) and its layout.
        PartDefinition::Unique(was, clustered) => {
            table.unique.get(name)? == was
                && (holder(table) == Some(Slot::Unique(name))) == clustered
        }
        // And a foreign key nothing but structure — the columns, the parent
        // and the two referential actions — so all of it is comparable (182).
        PartDefinition::ForeignKey(was) => table.foreign_keys.get(name)? == was,
        PartDefinition::Check(_) => return None,
        // Structure, as an index's: the text of its expressions and predicate is
        // the engine's to respell, its operators, method and timing are not.
        PartDefinition::Exclusion(was) => exclusion_as_declared(was, table.exclude.get(name)?),
        PartDefinition::Policy(was) => was.agrees_when_written(table.row_policies.get(name)?),
        PartDefinition::Index(was, clustered) => {
            index_as_declared(was, table.indexes.get(name)?)
                && (holder(table) == Some(Slot::Index(name))) == clustered
        }
        // Held to its persistence, which the catalog reads back as given.
        // The expression is respelled (`([a]*(2))`), as a check's is, so it
        // is not compared here (#1174).
        PartDefinition::Computed(was) => {
            let now = table.computed.get(name)?;
            now.persisted == was.persisted && (!was.not_null || now.not_null)
        }
    })
}

#[cfg(test)]
mod local_name_key_tests {
    use super::*;
    use pbps_model::ConstraintChange;
    use pbps_model::IndexChange;
    use pbps_model::{CheckConstraint, Index, IndexColumn, PlannedChange};

    #[test]
    fn created_parts_and_selector_reads_keep_raw_names_through_the_borrowed_slots() {
        const RAW: &str = "part\nline\\slash\u{200b}";
        const SHOWN: &str = r"part\nline\\slash\u{200b}";
        let name = TableName::new("app", "t");
        let index = Index {
            columns: vec![IndexColumn::column("id")],
            include: vec![],
            unique: false,
            filter: None,
            method: Default::default(),
            storage_parameters: Default::default(),
            filegroup: None,
        };
        let changes = ChangeSet {
            changes: vec![
                PlannedChange::new(Change::Constraint(ConstraintChange::AddUnique {
                    table: name.clone(),
                    name: format!("uq{RAW}").into(),
                    constraint: pbps_model::UniqueConstraint {
                        columns: vec!["id".into()],
                        storage_parameters: Default::default(),
                        filegroup: None,
                    },
                    clustered: false,
                })),
                PlannedChange::new(Change::Constraint(ConstraintChange::AddForeignKey {
                    table: name.clone(),
                    name: format!("fk{RAW}").into(),
                    constraint: Box::new(pbps_model::ForeignKey {
                        columns: vec!["id".into()],
                        references_table: TableName::new("app", "parent"),
                        references_columns: vec!["id".into()],
                        on_delete: Default::default(),
                        on_update: Default::default(),
                    }),
                })),
                PlannedChange::new(Change::Constraint(ConstraintChange::AddCheck {
                    table: name.clone(),
                    name: format!("ck{RAW}").into(),
                    constraint: CheckConstraint {
                        expression: "id > 0".into(),
                    },
                })),
                PlannedChange::new(Change::Index(IndexChange::AddIndex {
                    table: name.clone(),
                    name: format!("ix{RAW}").into(),
                    index: Box::new(index.clone()),
                    clustered: false,
                    rehearsal: None,
                })),
            ],
        };
        let ids = pbps_model::IdsFile {
            tables: [("t_aaaaaa".parse().unwrap(), name.clone())].into(),
            ..Default::default()
        };
        let names = PlanNames::of(&changes.changes, &ids).unwrap();
        let parts = PartChanges::of(&changes, &names);
        let mut table = Table::default();
        parts.created(&name, &mut table);
        assert!(table.unique.contains_key(format!("uq{RAW}").as_str()));
        assert!(table.foreign_keys.contains_key(format!("fk{RAW}").as_str()));
        assert!(table.checks.contains_key(format!("ck{RAW}").as_str()));
        assert!(table.indexes.contains_key(format!("ix{RAW}").as_str()));
        assert!(!table.indexes.contains_key(format!("ix{SHOWN}").as_str()));
        let mut other = index.clone();
        other.unique = true;
        table.indexes.insert(format!("ix{SHOWN}").into(), other);
        let selector = IndexPart::Index(format!("ix{RAW}").into());
        assert_eq!(
            Slot::index(&selector).read(&Fields::of(&table)),
            Some(PartDefinition::Index(&index, false))
        );
        let other_selector = IndexPart::Index(format!("ix{SHOWN}").into());
        assert_ne!(
            Slot::index(&other_selector).read(&Fields::of(&table)),
            Some(PartDefinition::Index(&index, false))
        );
    }
}
