use pbps_model::TableChange;
use pbps_model::TypeChange;
use pbps_model::{Change, ChangeSet, IdsFile};
use pbps_model::{ManagedType, Uid};
use std::borrow::Cow;
use std::collections::BTreeMap;

use super::{super::Settled, super::StagedRead, Plan};

enum Mode {
    Transactional,
    StagedMid,
    StagedWhole,
    StagedClosing,
}

/// A read carries its admitted plan: an arbitrary ChangeSet cannot acquire
/// checkpoint exemptions just by being paired with `SoFar` (DEC-1950.1).
pub(in crate::deploy) struct Read<'a> {
    plan: Plan<'a>,
    mode: Mode,
    /// What the checkpoint's own statement did to the types.
    step: Option<&'a Step>,
    retained: Option<&'a dyn pbps_dialect::RetainedComparison>,
    defaults: Cow<'a, BTreeMap<Uid, ManagedType>>,
}

impl<'a> Read<'a> {
    pub(in crate::deploy) fn transactional(
        plan: Plan<'a>,
        defaults: &'a BTreeMap<Uid, ManagedType>,
    ) -> Self {
        Self::new(plan, Mode::Transactional, Cow::Borrowed(defaults))
    }

    fn new(plan: Plan<'a>, mode: Mode, defaults: Cow<'a, BTreeMap<Uid, ManagedType>>) -> Self {
        Self {
            plan,
            mode,
            step: None,
            retained: None,
            defaults,
        }
    }

    fn staged(
        (plan, step): (Plan<'a>, Option<&'a Step>),
        read: StagedRead,
        defaults: Cow<'a, BTreeMap<Uid, ManagedType>>,
    ) -> Self {
        let mode = match read {
            StagedRead::Checkpoint { completed, total } if completed < total => Mode::StagedMid,
            StagedRead::Checkpoint { .. } => Mode::StagedWhole,
            StagedRead::Closing { .. } => Mode::StagedClosing,
        };
        Self {
            step,
            ..Self::new(plan, mode, defaults)
        }
    }

    #[cfg(test)]
    pub(in crate::deploy) fn fixture_transactional(
        plan: Plan<'a>,
        before: &pbps_model::Schema,
    ) -> Self {
        Self::new(
            plan,
            Mode::Transactional,
            Cow::Owned(fixture_defaults(plan, before)),
        )
    }

    pub(in crate::deploy) fn with_retained(
        mut self,
        retained: Option<&'a dyn pbps_dialect::RetainedComparison>,
    ) -> Self {
        self.retained = retained;
        self
    }
    pub(in crate::deploy) fn retained(&self) -> Option<&'a dyn pbps_dialect::RetainedComparison> {
        self.retained
    }

    pub(in crate::deploy) fn domain_defaults(&self) -> &BTreeMap<Uid, ManagedType> {
        &self.defaults
    }

    /// Which statements of the plan lie between the two reads of this comparison.
    pub(in crate::deploy) fn between(&self) -> super::Between<'_> {
        match self.mode {
            Mode::Transactional => super::Between::Plan,
            Mode::StagedClosing => super::Between::Close,
            Mode::StagedMid | Mode::StagedWhole => super::Between::Statement {
                made: self.step.and_then(|s| s.made.as_ref()),
                whole: matches!(self.mode, Mode::StagedWhole),
            },
        }
    }

    /// The identities the earlier checkpoint and this one were read under (DEC-2729.4).
    pub(in crate::deploy) fn type_addresses(&self) -> Option<(&IdsFile, &IdsFile)> {
        self.step.map(|s| (&s.then, &s.now))
    }

    pub(in crate::deploy) fn parts(&self) -> (Plan<'a>, Settled) {
        // A transactional read, like the staged closing read, is scoped by
        // the plan alone. Its omitted default cells therefore mean something
        // a checkpoint's omissions cannot (DECISIONS 191).
        let settled = match self.mode {
            Mode::Transactional | Mode::StagedClosing => Settled::Closing,
            Mode::StagedMid => Settled::SoFar,
            Mode::StagedWhole => Settled::Whole,
        };
        (self.plan, settled)
    }
}

/// Validate once, before executing SQL; statement views preserve this proof
/// without discovering a new admission error after a statement has committed.
pub(in crate::deploy) struct Staged<'a>(Plan<'a>, Option<&'a Step>);

impl<'a> Staged<'a> {
    pub(in crate::deploy) fn new(plan: Plan<'a>) -> anyhow::Result<Self> {
        let logical = crate::logical_changes(plan.changes);
        anyhow::ensure!(
            logical == 1,
            "a staged guard requires exactly one logical change; this plan has {logical}"
        );
        Ok(Self(plan, None))
    }

    pub(in crate::deploy) fn read(
        &self,
        read: StagedRead,
        defaults: &'a BTreeMap<Uid, ManagedType>,
    ) -> Read<'a> {
        Read::staged((self.0, self.1), read, Cow::Borrowed(defaults))
    }

    #[cfg(test)]
    pub(in crate::deploy) fn fixture_read(
        &self,
        read: StagedRead,
        before: &pbps_model::Schema,
    ) -> Read<'a> {
        let defaults = Cow::Owned(fixture_defaults(self.0, before));
        Read::staged((self.0, self.1), read, defaults)
    }

    /// The view of the last of `done`, the statements run so far.
    pub(in crate::deploy) fn statement(&self, done: &[pbps_dialect::Statement]) -> StatementPlan {
        let (statement, before) = done.split_last().expect("a statement has run");
        let previous = before.last();
        let mut changes = self.0.changes.clone();
        let mut ids = self.0.ids.clone();
        // One logical rename can emit a schema transfer followed by a rename.
        // Its checkpoint must use the emitter's actual endpoints, including
        // the intermediate address absent from the plan (DECISIONS 436).
        // Move the pinned UID with the same adapter; observations never choose
        // either its identity or its spelling.
        if let [change] = changes.changes.as_mut_slice()
            && let Change::Table(TableChange::RenameTable { from, to, .. }) = &mut change.change
            && let [(statement_from, statement_to)] = statement.renames.as_slice()
        {
            ids.rename_table(to, statement_to);
            *from = statement_from.clone();
            *to = statement_to.clone();
        }
        if let [change] = changes.changes.as_mut_slice()
            && let Change::Type(TypeChange::RenameType { uid, from, to, .. }) = &mut change.change
            && let Some(emitted) = &statement.declared_type
        {
            if let Some(before) = previous.and_then(|s| s.declared_type.as_ref())
                && before.uid == *uid
            {
                *from = before.name.clone();
            }
            ids.types.insert(uid.clone(), emitted.name.clone());
            *to = emitted.name.clone();
        }
        let step = Step {
            made: statement.declared_type.as_ref().map(|t| t.uid.clone()),
            then: standing((&ids, &changes), before),
            now: standing((&ids, &changes), done),
        };
        StatementPlan { changes, ids, step }
    }
}

/// What a checkpoint's statement did to the types: the one it makes, and the identities
/// before it and after it.
pub(in crate::deploy) struct Step {
    made: Option<Uid>,
    then: IdsFile,
    now: IdsFile,
}

/// Where each type stands once `done` has run: the plan's base, moved by the statements. A
/// rebuilt domain stands at its temporary name until the swap renames it.
fn standing((ids, changes): (&IdsFile, &ChangeSet), done: &[pbps_dialect::Statement]) -> IdsFile {
    let types = pbps_diff::identity::type_refs::before_changes(ids, changes).types;
    let mut at = IdsFile {
        types,
        ..IdsFile::default()
    };
    for typed in done.iter().filter_map(|s| s.declared_type.as_ref()) {
        match typed.definition {
            Some(_) => at.types.insert(typed.uid.clone(), typed.name.clone()),
            None => at.types.remove(&typed.uid),
        };
    }
    at
}

pub(in crate::deploy) struct StatementPlan {
    changes: ChangeSet,
    ids: IdsFile,
    step: Step,
}

impl StatementPlan {
    pub(in crate::deploy) fn staged(&self) -> Staged<'_> {
        // Only `Staged::statement` constructs this owned view, and its sole
        // edit preserves the admitted logical change's kind and identity.
        Staged(
            Plan {
                changes: &self.changes,
                ids: &self.ids,
            },
            Some(&self.step),
        )
    }
}

#[cfg(test)]
fn fixture_defaults(plan: Plan<'_>, before: &pbps_model::Schema) -> BTreeMap<Uid, ManagedType> {
    // Fixtures have no apply session; preserve its baseline replay through the engine seam (#2798).
    let base = pbps_diff::identity::type_refs::before_changes(plan.ids, plan.changes);
    crate::engine::physical_domain_defaults(before, &base, plan.changes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::deploy::refuse_pinned_movement;
    use pbps_model::GrantChange;
    use pbps_model::IndexChange;
    use pbps_model::ModuleChange;
    use pbps_model::TableChange;
    use pbps_model::TypeChange;
    use pbps_model::{
        Column, Index, IndexColumn, IndexKey, IndexPart, PlannedChange, Schema, Table, TableName,
    };

    fn changes(changes: Vec<Change>) -> ChangeSet {
        ChangeSet {
            changes: changes.into_iter().map(PlannedChange::new).collect(),
        }
    }

    fn index() -> Index {
        Index {
            columns: vec![IndexColumn {
                key: IndexKey::Column("id".into()),
                descending: false,
                opclass: None,
                collation: None,
                opclass_parameters: Default::default(),
            }],
            include: Vec::new(),
            unique: false,
            filter: Some("id > 0".into()),
            method: Default::default(),
            storage_parameters: Default::default(),
            filegroup: None,
        }
    }

    fn table() -> Table {
        Table {
            columns: [("id".into(), Column::new("integer".parse().unwrap()))].into(),
            ..Default::default()
        }
    }

    fn create(name: &TableName, table: Table) -> Change {
        Change::Table(TableChange::CreateTable {
            uid: "t_000001".parse().unwrap(),
            name: name.clone(),
            table: Box::new(table),
            beside_default: None,
            moves_at_most: None,
        })
    }

    fn schema(name: &TableName, table: Table) -> Schema {
        Schema {
            tables: [(name.clone(), table)].into(),
            ..Default::default()
        }
    }

    #[test]
    fn created_parts_with_later_logical_changes_cannot_get_checkpoint_exemptions() {
        let name = TableName::new("app", "t");
        let ids = IdsFile::default();
        assert!(
            Staged::new(Plan {
                changes: &ChangeSet::default(),
                ids: &ids
            })
            .is_err()
        );
        for carried in [false, true] {
            let mut declared = table();
            if carried {
                declared.indexes.insert("ix".into(), index());
            }
            let mut steps = vec![create(&name, declared)];
            if carried {
                steps.push(Change::Index(IndexChange::DropIndex {
                    table: name.clone(),
                    name: "ix".into(),
                }));
            }
            steps.extend([
                Change::Index(IndexChange::AddIndex {
                    table: name.clone(),
                    name: "ix".into(),
                    index: Box::new(index()),
                    clustered: false,
                    rehearsal: None,
                }),
                Change::Index(IndexChange::SetIndexStorageParameters {
                    table: name.clone(),
                    target: IndexPart::Index("ix".into()),
                    method: Default::default(),
                    set: [("fillfactor".into(), "80".into())].into(),
                    reset: Default::default(),
                }),
            ]);
            let planned = changes(steps);
            let error = Staged::new(Plan {
                changes: &planned,
                ids: &ids,
            })
            .err()
            .expect("CREATE and later part changes cannot be staged together");
            assert!(
                error
                    .to_string()
                    .contains(if carried { "has 4" } else { "has 3" }),
                "{error:#}"
            );
        }
    }

    #[test]
    fn a_routines_own_public_execution_companion_is_one_staged_change() {
        let routine = || {
            Change::Module(ModuleChange::CreateModule {
                id: "app.f(integer)".parse().unwrap(),
                module: Box::new(pbps_model::Module {
                    kind: pbps_model::ModuleKind::Function,
                    description: None,
                    definition: "(integer) RETURNS integer LANGUAGE sql AS $$ SELECT $1 $$".into(),
                    options: Default::default(),
                }),
            })
        };
        let access = |name: &str| {
            Change::Permission(GrantChange::PublicExecution {
                routine: name.parse().unwrap(),
                access: pbps_model::PublicAccess::Revoked,
                origin: pbps_model::RoutineOrigin::Created,
            })
        };
        let ids = IdsFile::default();
        let own = changes(vec![routine(), access("app.f(integer)")]);
        Staged::new(Plan {
            changes: &own,
            ids: &ids,
        })
        .expect("a companion is not a second logical change");
        for other in ["app.f(text)", "app.g(integer)"] {
            let unrelated = changes(vec![routine(), access(other)]);
            assert!(
                Staged::new(Plan {
                    changes: &unrelated,
                    ids: &ids
                })
                .is_err(),
                "{other}"
            );
        }
    }

    #[test]
    fn one_create_accepts_pending_parts_but_holds_observed_definitions() {
        let name = TableName::new("app", "t");
        let mut declared = table();
        declared.indexes.insert("ix".into(), index());
        let planned = changes(vec![create(&name, declared.clone())]);
        let ids = super::super::fixture_ids(&planned, &Schema::default());
        let staged = Staged::new(Plan {
            changes: &planned,
            ids: &ids,
        })
        .unwrap();
        let checkpoint = StagedRead::Checkpoint {
            completed: 1,
            total: 2,
        };
        let empty = Schema::default();
        let bare = schema(&name, table());
        let complete = schema(&name, declared.clone());
        let dialect = pbps_pg::Postgres::new();
        refuse_pinned_movement(
            &dialect,
            staged.fixture_read(checkpoint, &empty),
            &empty,
            &bare,
            "test",
        )
        .expect("the index is emitted after CREATE in the same logical change");
        refuse_pinned_movement(
            &dialect,
            staged.fixture_read(checkpoint, &bare),
            &bare,
            &complete,
            "test",
        )
        .expect("the pending index can appear at a later checkpoint");
        refuse_pinned_movement(
            &dialect,
            staged.fixture_read(StagedRead::Closing { total: 2 }, &complete),
            &complete,
            &complete,
            "test",
        )
        .expect("the promised parts are present at the close");
        let error = refuse_pinned_movement(
            &dialect,
            staged.fixture_read(StagedRead::Closing { total: 2 }, &bare),
            &bare,
            &bare,
            "test",
        )
        .expect_err("missing parts are no longer pending at the close");
        assert!(format!("{error:#}").contains("index `ix`"), "{error:#}");
        for already_observed in [false, true] {
            let mut wrong = declared.clone();
            let part = wrong.indexes.get_mut("ix").unwrap();
            if already_observed {
                part.filter = Some("id > 1".into());
            } else {
                part.columns[0].descending = true;
            }
            let before = if already_observed { &complete } else { &bare };
            let error = refuse_pinned_movement(
                &dialect,
                staged.fixture_read(checkpoint, before),
                before,
                &schema(&name, wrong),
                "test",
            )
            .expect_err("declared structure and already-recorded expression text stay held");
            assert!(format!("{error:#}").contains("index `ix`"), "{error:#}");
        }
    }

    #[test]
    fn a_type_schema_move_uses_the_emitted_uid_address_for_its_checkpoint() {
        use crate::certified_fixture::FixtureEmission;
        let uid = pbps_model::Uid::derived(pbps_model::UidKind::Type, "old", 0);
        let definition = pbps_model::ManagedType::Enum {
            values: vec!["ok".into()],
        };
        let from: pbps_model::TypeRef = "app.old".parse().unwrap();
        let to: pbps_model::TypeRef = "archive.new".parse().unwrap();
        let planned = changes(vec![Change::Type(TypeChange::RenameType {
            uid: uid.clone(),
            from: from.clone(),
            to: to.clone(),
            definition: Box::new(definition.clone()),
        })]);
        let mut baseline = schema(
            &TableName::new("app", "t"),
            Table {
                columns: [("v".into(), Column::new("app.old[]".parse().unwrap()))].into(),
                ..Default::default()
            },
        );
        baseline.types.insert(from, definition.clone());
        let mut ids = super::super::fixture_ids(&planned, &baseline);
        ids.types.insert(uid.clone(), to);
        let staged = Staged::new(Plan {
            changes: &planned,
            ids: &ids,
        })
        .unwrap();
        let pg = pbps_pg::Postgres::new();
        let statements = pg
            .fixture_emit_staged(&planned.changes[0].change, planned.changes[0].strategy)
            .unwrap();
        assert_eq!(statements.len(), 2);
        let mut before = baseline;
        for (i, statement) in statements.iter().enumerate() {
            let emitted = statement.declared_type.as_ref().unwrap();
            let at_statement = staged.statement(&statements[..=i]);
            assert_eq!(at_statement.ids.types[&uid], emitted.name);
            let mut after = before.clone();
            after.types.clear();
            after.types.insert(emitted.name.clone(), definition.clone());
            after.tables.values_mut().next().unwrap().columns["v"].ty =
                pbps_model::ColumnType::reference(emitted.name.clone()).into_array();
            let read = StagedRead::Checkpoint {
                completed: i + 1,
                total: statements.len(),
            };
            refuse_pinned_movement(
                &pg,
                at_statement.staged().fixture_read(read, &before),
                &before,
                &after,
                "test",
            )
            .unwrap();
            let mut drift = after.clone();
            drift.tables.values_mut().next().unwrap().columns["v"].ty = "text".parse().unwrap();
            assert!(
                refuse_pinned_movement(
                    &pg,
                    at_statement.staged().fixture_read(read, &before),
                    &before,
                    &drift,
                    "test"
                )
                .is_err()
            );
            before = after;
        }
    }

    #[test]
    fn one_cross_schema_rename_keeps_its_uid_at_each_emitted_address() {
        let from = TableName::new("app", "old");
        let to = TableName::new("archive", "new");
        let planned = changes(vec![Change::Table(TableChange::RenameTable {
            uid: "t_000001".parse().unwrap(),
            from: from.clone(),
            to: to.clone(),
            defaults: Vec::new(),
        })]);
        let baseline = schema(&from, table());
        let ids = super::super::fixture_ids(&planned, &baseline);
        let staged = Staged::new(Plan {
            changes: &planned,
            ids: &ids,
        })
        .unwrap();
        // Multi-schema server engines only: SQLite has only `main` and no
        // two-statement cross-schema table transfer.
        for dialect in [
            &pbps_mssql::Mssql as &dyn crate::certified_fixture::FixtureEmission,
            &pbps_pg::Postgres::new(),
        ] {
            let statements = dialect
                .fixture_emit_staged(&planned.changes[0].change, planned.changes[0].strategy)
                .unwrap();
            assert_eq!(statements.len(), 2, "a transfer and a rename");
            let mut before = baseline.clone();
            for (i, statement) in statements.iter().enumerate() {
                let at_statement = staged.statement(&statements[..=i]);
                let [(.., address)] = statement.renames.as_slice() else {
                    panic!("emitted rename metadata")
                };
                let observed = schema(address, table());
                let read = StagedRead::Checkpoint {
                    completed: i + 1,
                    total: statements.len(),
                };
                refuse_pinned_movement(
                    dialect,
                    at_statement.staged().fixture_read(read, &before),
                    &before,
                    &observed,
                    "test",
                )
                .expect("both the planned name and pinned UID follow the emitted statement");
                let mut wrong = table();
                wrong.columns.get_mut("id").unwrap().nullable = false;
                let error = refuse_pinned_movement(
                    dialect,
                    at_statement.staged().fixture_read(read, &before),
                    &before,
                    &schema(address, wrong),
                    "test",
                )
                .expect_err("the intermediate address keeps every unchanged column field");
                assert!(format!("{error:#}").contains("nullability"), "{error:#}");
                before = observed;
            }
            refuse_pinned_movement(
                dialect,
                staged.fixture_read(StagedRead::Closing { total: 2 }, &before),
                &before,
                &schema(&to, table()),
                "test",
            )
            .expect("the closing read keeps the full logical plan");
        }
    }
}
