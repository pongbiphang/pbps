//! What the steps before a data question did to what it reads (ADR-0021).
//!
//! A `NOT NULL`, a conversion, a `CHECK` or a key asked after such a step reads what
//! that step will leave, not what the database holds now. Where only names or the set of
//! relations move, the stored values are read under the names the question
//! uses, and nothing is copied. Where values change, they are poured into a
//! copy and counted there, so no SQL here predicts what a conversion makes of
//! a value.
//!
//! Which columns a `CHECK` or a generated column reads is the engine's to say,
//! so apply asks it first ([`ask_reads`]).
//!
//! Rows written by `data:` before a question are run on its copy, and deleted
//! ones are left out of the stored read ([`writes`]).

use super::writes::{self, Written};
use super::*;
use crate::admission::Admission;
use crate::input_path::{Part, Use, is_builtin, judge_trees};
use pbps_db::{Conn, DbError, Param};
use pbps_dialect::{ApplyFacts, ReadSet};
use pbps_model::plan_names::At;
use pbps_model::{
    Column, ColumnType, ManagedType, PlannedChange, TypeChange, TypeRef, ValueChange,
};

/// How an earlier step changes the values of one column.
#[derive(Clone, Copy)]
enum Fate<'p> {
    /// `certain` is false for a recorded conversion that may give another
    /// value each time it is evaluated.
    Retyped {
        to: &'p ColumnType,
        using: Option<&'p str>,
        certain: bool,
    },
    /// `step` adds it, where what a generated column reads is asked.
    Added {
        step: usize,
        column: &'p Column,
    },
    Rebuilt {
        name: &'p TypeRef,
        definition: &'p ManagedType,
        array: bool,
        values: &'p ValueChange,
    },
    Unknown(&'static str),
}

/// What one earlier step does to what a later question reads. The match in
/// [`effect`] has no catch-all arm, so a new kind of change has to choose.
enum Effect<'p> {
    Nothing,
    Values(&'p TableName, &'p ColumnName, Fate<'p>),
    Renamed(&'p TableName, &'p ColumnName, &'p ColumnName),
    Dropped(&'p TableName, &'p ColumnName),
    /// Nothing of the table can be told afterwards.
    Table(&'p TableName, &'static str),
}

fn effect<'p>(
    step: usize,
    plan: &'p [PlannedChange],
    immutable: &BTreeSet<ColumnRef>,
) -> Effect<'p> {
    const REBUILT: &str = "an earlier step rebuilds the table";
    let change = &plan[step].change;
    match change {
        Change::Column(column) => match column {
            ColumnChange::AddColumn {
                table,
                name,
                column,
                ..
            } => Effect::Values(table, name, Fate::Added { step, column }),
            ColumnChange::AlterColumnType {
                column, to, using, ..
            } => Effect::Values(
                &column.table,
                &column.name,
                Fate::Retyped {
                    to,
                    using: using.as_deref(),
                    certain: using.is_none() || immutable.contains(column),
                },
            ),
            ColumnChange::DropColumn { column, .. } => Effect::Dropped(&column.table, &column.name),
            ColumnChange::RenameColumn {
                table, from, to, ..
            } => Effect::Renamed(table, from, to),
            ColumnChange::AlterColumnExpression { column, .. } => Effect::Values(
                &column.table,
                &column.name,
                Fate::Unknown("an earlier step recomputes its stored values"),
            ),
            ColumnChange::AddComputedColumn { table, name, .. } => Effect::Values(
                table,
                name,
                Fate::Unknown("an earlier step adds it as a computed column"),
            ),
            ColumnChange::DropComputedColumn { table, name, .. } => Effect::Dropped(table, name),
            // The rows are the same: a default, a number source or a
            // nullability changes no stored value.
            ColumnChange::AlterColumnNullability { .. }
            | ColumnChange::AlterColumnDefault { .. }
            | ColumnChange::AlterColumnNumbering { .. }
            | ColumnChange::SetColumnDeprecated { .. } => Effect::Nothing,
        },
        Change::TypeValue(value) => match value {
            TypeValueChange::EnumRebuild {
                uid,
                name,
                step:
                    pbps_model::EnumRebuildStep::Retype {
                        column,
                        array,
                        values,
                        ..
                    },
                ..
            } => {
                let definition = plan[..step].iter().find_map(|p| {
                    let Change::TypeValue(TypeValueChange::EnumRebuild {
                        uid: of,
                        step:
                            pbps_model::EnumRebuildStep::Create {
                                definition,
                                over: None,
                                ..
                            },
                        ..
                    }) = &p.change
                    else {
                        return None;
                    };
                    (of == uid).then_some(definition.as_ref())
                });
                let fate = match (definition, values.as_ref()) {
                    (None, _) => Fate::Unknown("its rebuilt type is built over another one"),
                    (_, ValueChange::Cast { using: Some(_), .. }) => {
                        Fate::Unknown("its rebuild converts it by a recorded expression")
                    }
                    (Some(definition), values) => Fate::Rebuilt {
                        name,
                        definition,
                        array: *array,
                        values,
                    },
                };
                Effect::Values(&column.table, &column.name, fate)
            }
            // The replacement is made where a column moves onto it, and a
            // domain altered in place keeps every stored value. A copy holds
            // an enum's old labels after a rename, which a check is told by
            // [`Replay::relabelled`].
            TypeValueChange::RenameEnumValue { .. }
            | TypeValueChange::EnumRebuild { .. }
            | TypeValueChange::AddEnumValue { .. }
            | TypeValueChange::AlterDomain { .. } => Effect::Nothing,
        },
        Change::Table(table) => match table {
            TableChange::RebuildTable { name, .. } | TableChange::EditStoredTypes { name, .. } => {
                Effect::Table(name, REBUILT)
            }
            // A rename is the name map's; a created table has no stored rows
            // to read; a partition dropped or detached changes which
            // relations are read, which `membership` answers.
            TableChange::CreateTable { .. }
            | TableChange::RenameTable { .. }
            | TableChange::DropTable { .. } => Effect::Nothing,
        },
        Change::Partition(partition) => match partition {
            PartitionChange::RebuildPartitionedTable(_) => change
                .table()
                .map_or(Effect::Nothing, |table| Effect::Table(table, REBUILT)),
            PartitionChange::CopyTableRows(copy) => Effect::Table(&copy.target.name, REBUILT),
            PartitionChange::AnalyzeTableTree(_)
            | PartitionChange::DetachPartition { .. }
            | PartitionChange::AttachPartition { .. }
            | PartitionChange::SetPartitionDefault { .. }
            | PartitionChange::SetPartitionNotNull { .. } => Effect::Nothing,
        },
        // None of these changes a column of the stored rows. `data:` writes
        // whole rows, which are not a column's fate ([`writes`]). A type
        // created or renamed is not there under that name for the copy, which
        // then fails and leaves the question unchecked.
        Change::Row(_)
        | Change::Constraint(_)
        | Change::Index(_)
        | Change::TableProperty(_)
        | Change::Policy(_)
        | Change::Module(_)
        | Change::Permission(_)
        | Change::Role(_)
        | Change::Type(_)
        | Change::Extension(_)
        | Change::Search(_) => Effect::Nothing,
    }
}

/// What the earlier steps did to one table, by the names at the question.
#[derive(Default)]
struct Touched<'p> {
    columns: BTreeMap<ColumnName, Fate<'p>>,
    unknown: Option<&'static str>,
}

/// Whether a change of `changed`'s columns reaches `table`: the engine takes
/// a partitioned parent's column changes down to every partition.
fn reaches(partitions: &pbps_model::Partitions, changed: &TableName, table: &TableName) -> bool {
    let mut at = Some(table);
    while let Some(name) = at {
        if name == changed {
            return true;
        }
        at = partitions.parent(name);
    }
    false
}

fn touched<'p>(
    plan: &'p [PlannedChange],
    partitions: &pbps_model::Partitions,
    table: &TableName,
    immutable: &BTreeSet<ColumnRef>,
) -> Touched<'p> {
    let mut out = Touched::default();
    for step in 0..plan.len() {
        match effect(step, plan, immutable) {
            Effect::Values(of, column, fate) if reaches(partitions, of, table) => {
                let fate = match (out.columns.get(column), fate) {
                    // A plan converts a column once; two are never composed.
                    (Some(_), _) => Fate::Unknown("two earlier steps change it"),
                    (None, fate) => fate,
                };
                out.columns.insert(column.clone(), fate);
            }
            Effect::Renamed(of, from, to) if reaches(partitions, of, table) => {
                if let Some(fate) = out.columns.remove(from) {
                    out.columns.insert(to.clone(), fate);
                }
            }
            Effect::Dropped(of, column) if reaches(partitions, of, table) => {
                out.columns.remove(column);
            }
            Effect::Table(of, why) if reaches(partitions, of, table) => out.unknown = Some(why),
            Effect::Values(..)
            | Effect::Renamed(..)
            | Effect::Dropped(..)
            | Effect::Table(..)
            | Effect::Nothing => {}
        }
    }
    out
}

/// How a question's rows are read.
pub(super) enum Asked {
    /// No earlier step reaches what it reads: the stored table, as written.
    Stored,
    /// The stored values, under other names or from other relations.
    Read(Relation),
    /// Values an earlier step changes, poured into a copy.
    Copy(Box<pour::Shape>),
    Unknown(String),
}

/// A `NOT NULL`, asked of the stored column or of a copy.
pub(super) enum NotNull {
    Stored,
    Copy(Probe),
    Unknown(String),
}

/// `count`, asked of a copy of `shape`. A state the pour stops on is an
/// earlier step's to refuse, by its own question, so none refuses here.
pub(super) fn copied(shape: pour::Shape, count: Probe) -> Result<Probe, DialectError> {
    Ok(Probe::poured(
        count.description.clone(),
        pour::pour(shape, vec![count], &[], None)?,
    ))
}

/// The types one copy or shape gives the columns earlier steps change, and
/// what makes the rebuilt ones first.
#[derive(Default)]
struct Types<'p> {
    made: Vec<(&'p TypeRef, String)>,
    setup: Vec<String>,
    tags: Vec<&'static str>,
}

impl<'p> Types<'p> {
    /// The type `fate` leaves `column` with, or `None` where the stored one
    /// stands. One replacement serves every column of its type, so that an
    /// expression comparing two of them still binds.
    fn of(&mut self, column: &ColumnName, fate: Fate<'p>) -> Result<Option<String>, DialectError> {
        Ok(Some(match fate {
            Fate::Retyped { to, .. } => crate::emit::sql_type(to)?,
            Fate::Added { column, .. } => crate::emit::sql_type(&column.ty)?,
            Fate::Rebuilt {
                name,
                definition,
                array,
                ..
            } => {
                let made = match self.made.iter().find(|(of, _)| *of == name) {
                    Some((_, made)) => made.clone(),
                    None => {
                        let replacement = pour::replacement(
                            definition,
                            name.schema(),
                            self.made.len(),
                        )
                        .ok_or_else(|| DialectError::Invalid {
                            dialect: "postgres",
                            message: format!(
                                "column `{}`: its rebuilt type cannot be made beside a copy",
                                column.shown()
                            ),
                        })?;
                        self.setup.extend(replacement.setup);
                        self.tags.push(replacement.tag);
                        self.made.push((name, replacement.name.clone()));
                        replacement.name
                    }
                };
                format!("{made}{}", if array { "[]" } else { "" })
            }
            Fate::Unknown(_) => return Ok(None),
        }))
    }
}

/// What reads the rows, which decides whether unchanged ones need a relation.
#[derive(Clone, Copy)]
enum Question {
    /// Unchanged values keep the count they had, so none is built for them.
    NotNull,
    /// A conversion's own stored values; `using` when it is a recorded
    /// expression.
    Conversion { using: bool },
    /// The stored values a check reads.
    Check,
    /// The stored values a key compares. Unchanged ones keep the count they
    /// had, which reads them through the same names, except where the tree
    /// moves: that count reads the parent as it is, detached rows included.
    Key,
}

/// Where the count of a new expression stands on what it reads.
pub(super) enum Reads<'a> {
    /// Apply asked the engine.
    Known(&'a ReadSet),
    /// No count: the engine did not admit the expression, or could not be
    /// asked where an earlier step can change the answer (DEC-3442.4).
    Unchecked(&'a str),
    /// Only apply can ask, and an earlier step can change the answer.
    AtApply,
    /// Nothing the plan does changes the count made without a read set.
    Unneeded,
}

/// The plan around one question.
#[derive(Clone, Copy)]
pub(super) struct Replay<'a, 'p> {
    pub(super) plan: &'a PlanNames<'p>,
    pub(super) step: usize,
    /// The pre-flight's one projection, where it was given a snapshot.
    pub(super) physical: Option<&'a membership::Physical<'a, 'p>>,
    /// What apply has read from the engine.
    pub(super) facts: &'a ApplyFacts,
}

impl<'a, 'p> Replay<'a, 'p> {
    fn earlier(&self) -> &'a [PlannedChange] {
        &self.plan.changes()[..self.step]
    }

    /// The relations `table`'s rows are in at this step, where the plan moves
    /// partitions of its tree before it.
    fn members(&self, table: &TableName) -> Option<Result<Vec<TableName>, DialectError>> {
        membership::members(self.physical?, self.step, table)
    }

    fn moves(&self, table: &TableName) -> bool {
        self.physical
            .is_some_and(|physical| physical.moves(self.step, table))
    }

    fn touched(&self, names: &AsStored<'_, '_>, table: &TableName) -> Touched<'a> {
        touched(
            self.earlier(),
            &names.partitions,
            table,
            &self.facts.immutable,
        )
    }

    /// The enums an earlier step renames labels of.
    fn relabelled(&self) -> BTreeSet<(&'a str, &'a str)> {
        self.known_as(self.earlier().iter().filter_map(|p| {
            if let Change::TypeValue(TypeValueChange::RenameEnumValue { name, .. }) = &p.change {
                Some(name)
            } else {
                None
            }
        }))
    }

    /// The types an earlier step rebuilds, which the stored catalog, and so a
    /// copy, still holds as they were.
    fn rebuilt(&self) -> BTreeSet<(&'a str, &'a str)> {
        self.known_as(self.earlier().iter().filter_map(|p| {
            if let Change::TypeValue(TypeValueChange::EnumRebuild { name, .. }) = &p.change {
                Some(name)
            } else {
                None
            }
        }))
    }

    /// `types` under the names the plan gives them and, where it renames one
    /// too, the name the catalog still holds.
    fn known_as(&self, types: impl Iterator<Item = &'a TypeRef>) -> BTreeSet<(&'a str, &'a str)> {
        let mut known: BTreeSet<&'a TypeRef> = types.collect();
        for p in self.plan.changes() {
            if let Change::Type(TypeChange::RenameType { from, to, .. }) = &p.change
                && known.contains(to)
            {
                known.insert(from);
            }
        }
        known
            .into_iter()
            .map(|name| (name.schema(), name.name()))
            .collect()
    }

    /// The rows of `table` the earlier steps write. A table the plan creates
    /// is not replayed: it has no stored rows to pour.
    fn written(&self, names: &AsStored<'_, '_>, table: &TableName) -> Written<'a> {
        match names.view().table(table) {
            Some(_) => Written::of(self.earlier(), table),
            None => Written::default(),
        }
    }

    /// Whether a referential action of the earlier row updates may change
    /// `table`'s rows. The pre-flight apply runs has the schema; without one
    /// nothing is counted over the database.
    fn cascaded(&self, names: &AsStored<'_, '_>, table: &TableName) -> bool {
        self.physical.is_some_and(|physical| {
            writes::cascaded(self.earlier(), physical.before().schema, names, table)
        })
    }

    /// Whether `table` is keyed by an enum whose labels an earlier step
    /// renames. A written or deleted row is found by its key's text, which
    /// then names another row, or none.
    fn keyed_by_relabelled(
        &self,
        names: &AsStored<'_, '_>,
        table: &TableName,
        key: &ColumnName,
    ) -> bool {
        let Some(physical) = self.physical else {
            return false;
        };
        let stored = names.view().table(table);
        let held = names.column(&table.column(key.clone()));
        stored
            .zip(held)
            .and_then(|(of, column)| {
                physical
                    .before()
                    .schema
                    .tables
                    .get(&of)?
                    .columns
                    .get(&column.name)
            })
            .and_then(|c| c.ty.type_ref())
            .is_some_and(|ty| self.relabelled().contains(&(ty.schema(), ty.name())))
    }

    /// The `WHERE` that leaves the deleted rows of one stored relation out,
    /// or `None` where none is deleted. `Err` where their key does not find
    /// them.
    fn excluded(
        &self,
        names: &AsStored<'_, '_>,
        table: &TableName,
        written: &Written<'_>,
    ) -> Result<Option<Result<String, String>>, DialectError> {
        let deleted = written.deleted();
        if deleted.is_empty() {
            return Ok(None);
        }
        if let Some(key) = written.key_column()
            && self.keyed_by_relabelled(names, table, key)
        {
            return Ok(Some(Err(RELABELLED_KEY.to_owned())));
        }
        let Some(stored) = written
            .key_column()
            .and_then(|key| names.column(&table.column(key)))
        else {
            return Ok(Some(Err(
                "the deleted row key does not exist before apply".to_owned()
            )));
        };
        let literals: Vec<&str> = deleted.iter().map(String::as_str).collect();
        Ok(Some(Ok(format!(
            "{} NOT IN ({})",
            quote(stored.name.raw())?,
            literals.join(", ")
        ))))
    }

    /// Why a copy, or the stored rows, cannot answer for an expression reading
    /// `reads` as the table will once the earlier steps have run.
    fn unanswerable(&self, reads: &ReadSet, touched: &Touched<'_>) -> Option<&'static str> {
        let among = |types: &BTreeSet<(&str, &str)>, (schema, name): &(String, String)| {
            types.contains(&(schema.as_str(), name.as_str()))
        };
        // A rebuilt type's replacement is another type: what names the type
        // itself would meet the old one.
        let rebuilt = self.rebuilt();
        if reads.named.iter().any(|of| among(&rebuilt, of)) {
            return Some("it names a type an earlier step rebuilds, which a copy cannot hold");
        }
        // A copy, like the stored table, holds the labels as they are today.
        let relabelled = self.relabelled();
        let old_labels = reads.enums.iter().any(|of| among(&relabelled, of))
            || reads.columns.iter().any(|c| {
                matches!(
                    touched.columns.get(c),
                    Some(Fate::Rebuilt { name, .. })
                        if relabelled.contains(&(name.schema(), name.name()))
                )
            });
        if old_labels {
            return Some("an earlier step renames labels of an enum it reads");
        }
        None
    }

    /// Whether any earlier step could change how a question about `table` is
    /// answered. Where none does, what it reads is not asked. A rebuilt type
    /// is one an expression can name on a table that holds no column of it.
    fn reached(&self, names: &AsStored<'_, '_>, table: &TableName) -> bool {
        self.touches(names, table)
            || self.written(names, table).has_writes()
            || !self.rebuilt().is_empty()
    }

    /// Whether an earlier step changes `table`, its columns or a label.
    fn touches(&self, names: &AsStored<'_, '_>, table: &TableName) -> bool {
        self.moves(table)
            || !self.relabelled().is_empty()
            || (0..self.step).any(|step| {
                match effect(step, self.earlier(), &self.facts.immutable) {
                    Effect::Values(of, ..)
                    | Effect::Renamed(of, ..)
                    | Effect::Dropped(of, _)
                    | Effect::Table(of, _) => reaches(&names.partitions, of, table),
                    Effect::Nothing => false,
                }
            })
    }

    /// Whether a count of `table`'s stored rows under the plan's own text could
    /// answer a check wrongly, so that without a read set it is not asked
    /// (DEC-3442.4).
    pub(super) fn stale(&self, names: &AsStored<'_, '_>, table: &TableName) -> bool {
        names.retypes_in(table)
            || names.passes_a_name(table)
            || self.moves(table)
            || !self.relabelled().is_empty()
            || !self.rebuilt().is_empty()
            || self.written(names, table).has_writes()
    }

    /// What the count of a new expression on `table` has to go by.
    pub(super) fn reads(&self, names: &AsStored<'_, '_>, table: &TableName) -> Reads<'a> {
        // Nothing the engine could say the expression reads would answer it.
        if self.cascaded(names, table) {
            return Reads::Unchecked(CASCADED);
        }
        match self.facts.reads.get(&self.step) {
            Some(Ok(reads)) => Reads::Known(reads),
            Some(Err(why))
                if why == NOT_ADMITTED || why == OTHER_BINDING || self.stale(names, table) =>
            {
                Reads::Unchecked(why)
            }
            None if self.stale(names, table) => Reads::AtApply,
            Some(Err(_)) | None => Reads::Unneeded,
        }
    }

    /// The most a copy poured whole may take, in MB.
    pub(super) fn copy_bound_mb(&self) -> u32 {
        self.facts.copy_bound_mb.unwrap_or(pour::COPY_BOUND_MB)
    }

    /// Each column `table` has at this step: the plan's name for it, and the
    /// stored one (`None` for a column the plan adds). A partition holds its
    /// root's columns.
    fn held(
        &self,
        names: &AsStored<'_, '_>,
        table: &TableName,
    ) -> Vec<(ColumnName, Option<ColumnName>)> {
        let at = At::Before(self.step);
        let of = |owner: &TableName| -> Vec<(ColumnName, Option<ColumnName>)> {
            self.plan
                .columns_at(at)
                .filter(|(_, c)| c.table == *owner)
                .map(|(_, c)| {
                    let stored = self
                        .plan
                        .stored_column(&c, at)
                        .and_then(|_| names.column(&table.column(&c.name)))
                        .map(|c| c.name);
                    (c.name, stored)
                })
                .collect()
        };
        let mut owner = table;
        loop {
            let held = of(owner);
            match names.partitions.parent(owner) {
                Some(parent) if held.is_empty() => owner = parent,
                _ => return held,
            }
        }
    }

    /// Whether `column` of `table` names the same stored column at `step` as
    /// at this one.
    fn same_column(&self, table: &TableName, column: &ColumnName, step: usize) -> bool {
        let address = table.column(column);
        let then = self.plan.stored_column(&address, At::Before(step));
        then.is_some() && then == self.plan.stored_column(&address, At::Before(self.step))
    }

    /// How the rows of `table` are read for a new check reading `reads`.
    pub(super) fn check(
        &self,
        names: &AsStored<'_, '_>,
        table: &TableName,
        reads: &ReadSet,
    ) -> Result<Asked, DialectError> {
        self.expression(names, table, reads, &reads.columns)
    }

    /// How the rows of `table` are read for a unique index over `keys` that
    /// keeps the rows its predicate, reading `reads`, selects. The predicate
    /// is held to a check's rules, and the copy holds the keys beside what it
    /// reads.
    pub(super) fn filtered(
        &self,
        names: &AsStored<'_, '_>,
        table: &TableName,
        reads: &ReadSet,
        keys: &[ColumnName],
    ) -> Result<Asked, DialectError> {
        let mut columns = reads.columns.clone();
        columns.extend(keys.iter().cloned());
        self.expression(names, table, reads, &columns)
    }

    /// How the rows of `table` are read for a unique key or index over `keys`.
    /// Nothing is bound, so only what the key's values are made of can leave
    /// it unchecked.
    pub(super) fn key(
        &self,
        names: &AsStored<'_, '_>,
        table: &TableName,
        keys: &[ColumnName],
    ) -> Result<Asked, DialectError> {
        // A table nothing holds yet has no rows to replay, and the count made
        // before there was a replay knows what a created one will hold.
        if names.view().table(table).is_none() {
            return Ok(Asked::Stored);
        }
        let reads = keys.iter().cloned().collect();
        self.asked(names, table, &reads, Question::Key)
    }

    /// An expression reading `reads`, and the `columns` its count reads.
    fn expression(
        &self,
        names: &AsStored<'_, '_>,
        table: &TableName,
        reads: &ReadSet,
        columns: &BTreeSet<ColumnName>,
    ) -> Result<Asked, DialectError> {
        let written = self.written(names, table);
        // Any insert or update, whatever it sets: an impure function may read
        // the table itself.
        let wrote = written.has_writes();
        if reads.beyond && (wrote || self.touches(names, table)) {
            return Ok(Asked::Unknown(
                "it reads the whole row or a system column, which no copy holds".to_owned(),
            ));
        }
        // The stored table as it is, whose count leaves the deleted keys out
        // itself: a subquery would hide the system column it reads.
        if reads.beyond && !written.deleted().is_empty() {
            return Ok(Asked::Stored);
        }
        if let Some(why) = self.unanswerable(reads, &self.touched(names, table)) {
            return Ok(Asked::Unknown(why.to_owned()));
        }
        // No replay answers an impure check. The stored rows still do, except
        // past a retype or a reused name (DEC-3442.10).
        if reads.impure {
            if names.retypes_in(table) || names.passes_a_name(table) {
                return Ok(Asked::Unknown(IMPURE.to_owned()));
            }
            if wrote {
                return Ok(Asked::Unknown(
                    "its answer may depend on more than the row, and the plan writes rows first"
                        .to_owned(),
                ));
            }
            let Some(excluded) = self.excluded(names, table, &written)? else {
                return Ok(Asked::Stored);
            };
            let excluded = match excluded {
                Ok(excluded) => excluded,
                Err(why) => return Ok(Asked::Unknown(why)),
            };
            let Some(stored) = names.view().table(table) else {
                return Ok(Asked::Stored);
            };
            return Ok(Asked::Read(Relation {
                tables: vec![stored],
                alias: quote(&table.name)?,
                only: false,
                selects: None,
                excluded: Some(excluded),
            }));
        }
        self.asked(names, table, columns, Question::Check)
    }

    /// A `NOT NULL` asked of `column` after the steps before it.
    pub(super) fn not_null(
        &self,
        names: &AsStored<'_, '_>,
        column: &ColumnRef,
    ) -> Result<NotNull, DialectError> {
        let reads = [column.name.clone()].into();
        Ok(
            match self.asked(names, &column.table, &reads, Question::NotNull)? {
                // Unchanged values keep the count they had, which reads them
                // through the same names.
                Asked::Stored | Asked::Read(_) => NotNull::Stored,
                Asked::Copy(shape) => {
                    let count = count_probes::nulls(
                        &COUNTS,
                        column,
                        pour::COPY,
                        &quote(column.name.raw())?,
                    );
                    NotNull::Copy(copied(*shape, count)?)
                }
                Asked::Unknown(why) => NotNull::Unknown(why),
            },
        )
    }

    /// Where a conversion's own stored values are read from to be poured, or
    /// `None` where no pour can ask it: rows of its table are written first,
    /// or an earlier step changes the column itself. `using` says the
    /// conversion is a recorded expression.
    pub(super) fn poured_from(
        &self,
        names: &AsStored<'_, '_>,
        column: &ColumnRef,
        using: bool,
    ) -> Result<Option<Relation>, DialectError> {
        if names.moved.contains_key(&column.table) || names.deleted_from.contains(&column.table) {
            return Ok(None);
        }
        let reads = [column.name.clone()].into();
        let question = Question::Conversion { using };
        Ok(match self.asked(names, &column.table, &reads, question)? {
            Asked::Stored => names
                .column(column)
                .map(|stored| Relation::table(stored.table)),
            Asked::Read(relation) => Some(relation),
            Asked::Copy(_) | Asked::Unknown(_) => None,
        })
    }

    /// How the rows of `table` are read for a `question` over `reads`.
    fn asked(
        &self,
        names: &AsStored<'_, '_>,
        table: &TableName,
        reads: &BTreeSet<ColumnName>,
        question: Question,
    ) -> Result<Asked, DialectError> {
        let touched = self.touched(names, table);
        if let Some(why) = touched.unknown {
            return Ok(Asked::Unknown(why.to_owned()));
        }
        if self.cascaded(names, table) {
            return Ok(Asked::Unknown(CASCADED.to_owned()));
        }
        let written = self.written(names, table);
        if let Some(key) = written.key_column()
            && self.keyed_by_relabelled(names, table, key)
        {
            return Ok(unknown(key, RELABELLED_KEY));
        }
        if written.has_writes()
            && let Some(physical) = self.physical
            && let Some(column) = writes::generated(physical.before().schema, names, table, reads)
        {
            return Ok(unknown(
                &column,
                "it is a generated column, which the planned rows do not compute again",
            ));
        }
        // The copy is converted as it is poured and written afterwards, so a
        // value changed after a write would be converted too early.
        if let Some(first) = written.first_write()
            && (first + 1..self.step).any(|step| {
                matches!(
                    effect(step, self.earlier(), &self.facts.immutable),
                    Effect::Values(of, column, _)
                        if reaches(&names.partitions, of, table) && reads.contains(column)
                )
            })
        {
            return Ok(Asked::Unknown(
                "an earlier step changes what it reads after the plan writes rows".to_owned(),
            ));
        }
        let writes_reach = written.reaches(reads);
        let deletes = !written.deleted().is_empty();
        // The copy's writes and the exclusion both find their rows by the key.
        let mut with_key = reads.clone();
        if writes_reach || deletes {
            with_key.extend(written.key_column().cloned());
        }
        let reads = &with_key;
        let changed = writes_reach || reads.iter().any(|c| touched.columns.contains_key(c));
        let members = match self.members(table) {
            Some(members) => Some(members?),
            None => None,
        };
        if let Some(members) = &members {
            let other = members.iter().any(|member| {
                let own = self.touched(names, member);
                own.unknown.is_some()
                    || reads.iter().any(|c| own.columns.contains_key(c))
                    || (member != table && names.moved.contains_key(member))
            });
            if changed || other {
                return Ok(Asked::Unknown(
                    "a partition moves and an earlier step changes what it reads".to_owned(),
                ));
            }
        }
        let renamed = reads.iter().any(|c| {
            names
                .column(&table.column(c))
                .is_some_and(|stored| stored.name != *c)
        });
        // An expression may name any column, not only the ones in `reads`.
        // Where the plan moves a name, the stored table would hand it another
        // column's values under that name.
        let expression = matches!(question, Question::Conversion { using: true })
            || reads.iter().any(|c| {
                matches!(
                    touched.columns.get(c),
                    Some(Fate::Retyped { using: Some(_), .. })
                )
            });
        let every = expression && (names.renames_in(table) || names.passes_a_name(table));
        let unchanged = match question {
            Question::NotNull => true,
            Question::Key => members.is_none(),
            Question::Conversion { .. } | Question::Check => {
                !renamed && !every && members.is_none()
            }
        };
        if !changed && unchanged && !deletes {
            return Ok(Asked::Stored);
        }

        // What the question and the copy read from the stored relations.
        let mut stored_columns: BTreeSet<ColumnName> = BTreeSet::new();
        let mut columns = Vec::new();
        let mut types = Types::default();
        // The columns whose stored values size the copy, and what the others
        // add to a row of it.
        let mut wide: BTreeSet<ColumnName> = BTreeSet::new();
        let mut extra = 0;
        for name in reads {
            let quoted = quote(name.raw())?;
            let copied = match touched.columns.get(name) {
                None => {
                    stored_columns.insert(name.clone());
                    wide.insert(name.clone());
                    pour::CopyColumn {
                        name: quoted.clone(),
                        shape: quoted.clone(),
                        value: Some(quoted),
                        default: None,
                    }
                }
                Some(Fate::Unknown(why)) => return Ok(unknown(name, why)),
                Some(Fate::Retyped { certain: false, .. }) => {
                    return Ok(unknown(
                        name,
                        "its recorded conversion may give another value when the plan runs",
                    ));
                }
                Some(fate @ Fate::Retyped { using, .. }) => {
                    stored_columns.insert(name.clone());
                    wide.insert(name.clone());
                    pour::CopyColumn {
                        name: quoted.clone(),
                        shape: shaped(&mut types, name, *fate, &quoted)?,
                        value: Some(using.map_or(quoted, |using| format!("({using}\n)"))),
                        default: None,
                    }
                }
                Some(fate @ Fate::Rebuilt { array, values, .. }) => {
                    stored_columns.insert(name.clone());
                    wide.insert(name.clone());
                    let shape = shaped(&mut types, name, *fate, &quoted)?;
                    // As the emitted retype converts it: a relabel goes
                    // through the label's text, a new base by assignment.
                    let value = match values {
                        ValueChange::Relabel { .. } => {
                            let levels = if *array { "[]" } else { "" };
                            // The type made for the shape above, levels and
                            // all.
                            let target = types.of(name, *fate)?.unwrap_or_default();
                            format!("{quoted}::pg_catalog.text{levels}::{target}")
                        }
                        ValueChange::Cast { .. } => quoted.clone(),
                    };
                    pour::CopyColumn {
                        name: quoted,
                        shape,
                        value: Some(value),
                        default: None,
                    }
                }
                Some(fate @ Fate::Added { step, column }) => {
                    let (value, default) = match &column.value_source {
                        ValueSource::Generated(_) if written.has_writes() => {
                            return Ok(unknown(name, "it is computed from values the plan writes"));
                        }
                        ValueSource::Identity(_) | ValueSource::Sequence(_) => {
                            return Ok(unknown(name, "the plan numbers it"));
                        }
                        // Only a literal is known to repeat (DEC-3442.5).
                        ValueSource::Default(default) => match constant_default(default) {
                            Some(literal) => {
                                extra += literal.len();
                                (None, Some(literal.to_owned()))
                            }
                            None => {
                                return Ok(unknown(
                                    name,
                                    "its default is not known to give the same value again",
                                ));
                            }
                        },
                        // The engine computes it in the pour, over the stored
                        // values where no step changes what it reads.
                        ValueSource::Generated(generated) => {
                            let inputs = match self.facts.reads.get(step) {
                                None => {
                                    return Ok(unknown(
                                        name,
                                        "what it is computed from can be asked only at apply",
                                    ));
                                }
                                Some(Err(why)) => return Ok(unknown(name, why)),
                                Some(Ok(inputs)) => inputs,
                            };
                            if let Some(why) = self
                                .unanswerable(inputs, &touched)
                                .or(inputs.impure.then_some(IMPURE))
                            {
                                return Ok(unknown(name, why));
                            }
                            if inputs.beyond
                                || inputs.columns.iter().any(|c| {
                                    touched.columns.contains_key(c)
                                        || !self.same_column(table, c, *step)
                                })
                            {
                                return Ok(unknown(
                                    name,
                                    "it is computed from values an earlier step changes",
                                ));
                            }
                            stored_columns.extend(inputs.columns.iter().cloned());
                            wide.extend(inputs.columns.iter().cloned());
                            (Some(format!("({}\n)", generated.expression)), None)
                        }
                        // A scalar domain's own default fills the rows, and
                        // nothing says it gives the same value again.
                        ValueSource::None
                            if column.ty.type_ref().is_some() && !column.ty.is_array() =>
                        {
                            return Ok(unknown(name, "its type may fill it"));
                        }
                        ValueSource::None => (None, None),
                    };
                    pour::CopyColumn {
                        shape: shaped(&mut types, name, *fate, &quoted)?,
                        name: quoted,
                        value,
                        default,
                    }
                }
            };
            columns.push(copied);
        }

        // So every stored column is listed, under the name the plan calls it
        // by. With a partition moving only `reads` are, and an expression
        // naming another column fails instead of reading it.
        if every && members.is_none() {
            stored_columns.extend(
                self.held(names, table)
                    .into_iter()
                    .filter_map(|(name, stored)| stored.map(|_| name)),
            );
        }

        let relations = members.clone().unwrap_or_else(|| vec![table.clone()]);
        let mut tables = Vec::new();
        let mut selects = Vec::new();
        let mut elsewhere = false;
        let mut measured = BTreeSet::new();
        for relation in &relations {
            let Some(stored) = names.view().table(relation) else {
                return Ok(Asked::Unknown(
                    "the table does not exist before apply".to_owned(),
                ));
            };
            let mut items = Vec::new();
            for name in &stored_columns {
                let column = relation.column(name);
                let at = match (self.physical, &members) {
                    (Some(physical), Some(_)) => membership::locate(physical, self.step, &column)?,
                    _ => names.column(&column).ok_or_else(|| DialectError::Invalid {
                        dialect: "postgres",
                        message: "a column it reads does not exist before apply".into(),
                    })?,
                };
                items.push(format!(
                    "{} AS {}",
                    quote(at.name.raw())?,
                    quote(name.raw())?
                ));
                if wide.contains(name) {
                    measured.insert(at.name.raw().to_owned());
                }
                elsewhere |= at.name != *name;
            }
            tables.push(stored);
            selects.push(items);
        }
        let mut source = Relation {
            tables,
            alias: quote(&table.name)?,
            only: members.is_some(),
            selects: (members.is_some() || elsewhere || every).then_some(selects),
            excluded: None,
        };
        if !changed {
            if let Some(excluded) = self.excluded(names, table, &written)? {
                match excluded {
                    Ok(excluded) => source.excluded = Some(excluded),
                    Err(why) => return Ok(Asked::Unknown(why)),
                }
            }
            return Ok(Asked::Read(source));
        }
        let held: Vec<ColumnName> = reads.iter().cloned().collect();
        let (then, keyed) = match written.statements(&held, &self.relabelled())? {
            Ok(rows) if rows.statements.is_empty() => (rows.statements, rows.keyed),
            // On the path the plan's own row statements run on, so the key's
            // `=` and a domain's check bind as there, and back to the empty
            // one before the counts (DEC-3442.9).
            Ok(writes::RowSql { statements, keyed }) => {
                let scoped = crate::emit::scoped(
                    &crate::Postgres::new(),
                    &table.schema,
                    &statements.join("\n"),
                )?;
                let then = match scoped.execution {
                    Some(run) => run.commands.into_iter().chain(run.cleanup).collect(),
                    None => vec![scoped.sql],
                };
                (then, keyed)
            }
            Err((column, why)) => return Ok(unknown(&column, why)),
        };
        let key = match written.key_column() {
            Some(key) if keyed => Some(quote(key.raw())?),
            Some(_) | None => None,
        };
        Ok(Asked::Copy(Box::new(pour::Shape {
            source,
            columns,
            setup: types.setup,
            tags: types.tags,
            width: pour::Width {
                columns: measured.into_iter().collect(),
                extra,
            },
            then,
            whole_mb: writes_reach.then(|| self.copy_bound_mb()),
            key,
        })))
    }
}

fn unknown(column: &ColumnName, why: &str) -> Asked {
    Asked::Unknown(format!("column `{}`: {why}", column.shown()))
}

/// A copy's column of the type `fate` leaves, or of the stored one.
fn shaped<'p>(
    types: &mut Types<'p>,
    column: &ColumnName,
    fate: Fate<'p>,
    stored: &str,
) -> Result<String, DialectError> {
    Ok(types
        .of(column, fate)?
        .map_or_else(|| stored.to_owned(), |ty| pour::empty(&ty)))
}

/// The stored relations a question or a copy reads.
pub(super) struct Relation {
    pub(super) tables: Vec<TableName>,
    /// The name the question's own text calls the table by.
    alias: String,
    /// Each relation alone, where the tree moves and they are listed.
    only: bool,
    /// Per relation, its stored columns under the question's names. `None`
    /// reads one table as it is.
    selects: Option<Vec<Vec<String>>>,
    /// The `WHERE` leaving out the rows the plan deletes first.
    excluded: Option<String>,
}

impl Relation {
    /// One stored table, as written.
    pub(super) fn table(table: TableName) -> Self {
        Self {
            alias: String::new(),
            tables: vec![table],
            only: false,
            selects: None,
            excluded: None,
        }
    }

    /// The `FROM` item, with each relation narrowed by `window`.
    pub(super) fn sql(&self, window: Option<&str>) -> Result<String, DialectError> {
        let kept: Vec<&str> = window.into_iter().chain(self.excluded.as_deref()).collect();
        let narrowed = if kept.is_empty() {
            String::new()
        } else {
            format!("\nWHERE {}", kept.join(" AND "))
        };
        let Some(selects) = &self.selects else {
            let table = qualified(&self.tables[0])?;
            // A count adds its own `WHERE`, so the exclusion closes first.
            return Ok(if self.excluded.is_some() {
                format!("(SELECT * FROM {table}{narrowed}) AS {}", self.alias)
            } else {
                format!("{table}{narrowed}")
            });
        };
        let branches = self
            .tables
            .iter()
            .zip(selects)
            .map(|(table, items)| {
                Ok(format!(
                    "SELECT {} FROM {}{}{narrowed}",
                    items.join(", "),
                    if self.only { "ONLY " } else { "" },
                    qualified(table)?
                ))
            })
            .collect::<Result<Vec<_>, DialectError>>()?;
        Ok(format!(
            "({}) AS {}",
            branches.join(" UNION ALL "),
            self.alias
        ))
    }
}

/// The constraint put on a shape to ask what an expression reads.
const READS: &str = "pbps_reads";
/// Its second binding, on the path its count runs on.
const AGAIN: &str = "pbps_again";
/// Why an expression is unchecked when the two bindings differ.
pub(super) const OTHER_BINDING: &str =
    "the copy would bind it to other routines than the plan's statement";

/// Why a question is unchecked whose expression, bound over the shape, is not
/// admitted or cannot be judged. Nothing evaluates it then, over a copy or
/// over the stored rows.
pub(super) const NOT_ADMITTED: &str =
    "its binding over what the earlier steps leave is not admitted";

/// Why a question is unchecked whose rows an `ON UPDATE` action of the plan's
/// writes may change, which neither the stored rows nor a copy holds.
const CASCADED: &str = "a referential action of the planned updates may change its rows";

const RELABELLED_KEY: &str = "an earlier step renames labels of the enum its rows are keyed by";

/// Why an impure question has no count: nothing but a replay could answer it.
const IMPURE: &str = "its answer may depend on more than the row, which a copy cannot reproduce";

/// Asks the engine what each expression a later question replays reads: every
/// check and filtered unique index the pre-flight counts after an earlier step
/// reaches its table, and every generated column such a question may read. Each is bound `NOT VALID`
/// on an empty shape of the table at that step, which evaluates nothing, and
/// `conkey` is read back; the transaction is rolled back (ADR-0021).
///
/// The shape is DDL, so only an approved plan asks, after its expressions were
/// judged (DEC-2563.2). `Err` is a transaction that would not open or close.
pub async fn ask_reads(
    conn: &mut Conn,
    admission: &Admission,
    plan: &PlanNames<'_>,
    partitions: &pbps_model::Partitions,
    before: Option<pbps_model::operation::Snapshot<'_>>,
) -> Result<BTreeMap<usize, Result<ReadSet, String>>, DbError> {
    let framing = pbps_dialect::TransactionFraming {
        begin: "BEGIN ISOLATION LEVEL REPEATABLE READ;".into(),
        commit: "COMMIT;".into(),
        rollback: "ROLLBACK;".into(),
    };
    let mut out = BTreeMap::new();
    for (step, ask) in asks(plan, partitions, before) {
        let answer = match ask {
            Ok(ask) => {
                conn.begin(&framing).await?;
                let answer = ask_one(conn, admission, &ask).await;
                conn.rollback(&framing).await?;
                answer
            }
            Err(why) => Err(why),
        };
        out.insert(step, answer);
    }
    Ok(out)
}

/// One expression to bind, over the shape of its table at its step.
pub(super) struct Ask {
    /// Makes the shape and binds the expression on it.
    statements: Vec<String>,
    /// The commands among them, as an event trigger sees them.
    tags: Vec<&'static str>,
    /// The shape.
    shape: String,
    /// The expression bound a second time, on the path its count runs on.
    again: String,
    /// For a check, what the engine refuses unless it is immutable.
    pure: Option<String>,
}

/// The steps whose expression has to be asked about. `Err` is why one's shape
/// cannot be made.
pub(super) fn asks(
    plan: &PlanNames<'_>,
    partitions: &pbps_model::Partitions,
    before: Option<pbps_model::operation::Snapshot<'_>>,
) -> Vec<(usize, Result<Ask, String>)> {
    // A shape takes a conversion's type and never its values, so which
    // conversions repeat does not matter here.
    let facts = ApplyFacts::default();
    let prefix = PlanFacts::of(plan);
    let physical = before.map(|before| membership::Physical::of(plan, before));
    let changes = plan.changes();
    let mut out = Vec::new();
    for (step, planned) in changes.iter().enumerate() {
        let added = matches!(
            planned.change,
            Change::Column(ColumnChange::AddColumn { .. })
        );
        let (table, check, checked) = if let Change::Constraint(ConstraintChange::AddCheck {
            table,
            constraint,
            ..
        }) = &planned.change
            && !adds_check_unvalidated(planned)
            && !planned.judged_by_rebuilt_routines()
        {
            (table, format!("{}\n", constraint.expression), true)
        } else if let Change::Index(IndexChange::AddIndex { table, index, .. }) = &planned.change
            && index.unique
            && index.column_keys().is_some()
            && let Some(predicate) = &index.filter
            && !planned.judged_by_rebuilt_routines()
        {
            (table, format!("{predicate}\n"), true)
        } else if let Change::Column(ColumnChange::AddColumn { table, column, .. }) =
            &planned.change
            && let ValueSource::Generated(generated) = &column.value_source
            && changes[step + 1..].iter().any(|later| {
                (matches!(
                    later.change,
                    Change::Constraint(
                        ConstraintChange::AddCheck { .. }
                            | ConstraintChange::AddUnique { .. }
                            | ConstraintChange::SetPrimaryKey { to: Some(_), .. }
                    ) | Change::Column(ColumnChange::AlterColumnNullability { .. })
                ) || matches!(&later.change,
                    Change::Index(IndexChange::AddIndex { index, .. }) if index.unique
                )) && later
                    .change
                    .table()
                    .is_some_and(|t| reaches(partitions, table, t))
            })
        {
            // Wrapped so that what it computes need not be a boolean.
            (
                table,
                format!("(({}\n) IS NULL) OR true", generated.expression),
                false,
            )
        } else {
            continue;
        };
        let mut names = AsStored::of(prefix.before(step), partitions, &facts.immutable);
        names.reach_partitions(partitions);
        let replay = Replay {
            plan,
            step,
            physical: physical.as_ref(),
            facts: &facts,
        };
        // A generated column is asked about at the step that adds it, which
        // nothing need have reached.
        if !(added || replay.reached(&names, table)) {
            continue;
        }
        if let Some(stored) = names.view().table(table) {
            out.push((step, replay.ask(&names, table, &stored, &check, checked)));
        }
    }
    out
}

impl Replay<'_, '_> {
    /// The shape of `table` at this step, every column under the plan's name
    /// for it, and `check` bound on it.
    fn ask(
        &self,
        names: &AsStored<'_, '_>,
        table: &TableName,
        stored: &TableName,
        check: &str,
        checked: bool,
    ) -> Result<Ask, String> {
        let failed = |e: DialectError| e.to_string();
        let touched = self.touched(names, table);
        let mut types = Types::default();
        let mut items = Vec::new();
        for (name, was) in self.held(names, table) {
            let quoted = quote(name.raw()).map_err(failed)?;
            let ty = match touched.columns.get(&name) {
                Some(fate) => types.of(&name, *fate).map_err(failed)?,
                None => None,
            };
            items.push(match (ty, was) {
                (Some(ty), _) => format!("{} AS {quoted}", pour::empty(&ty)),
                (None, Some(was)) => {
                    format!("{} AS {quoted}", quote(was.raw()).map_err(failed)?)
                }
                (None, None) => {
                    return Err(format!(
                        "column `{}` has no type before apply",
                        name.shown()
                    ));
                }
            });
        }
        // Named as the table is, which the expression may spell.
        let name = quote(&table.name).map_err(failed)?;
        let shape = format!("pg_temp.{name}");
        let path =
            crate::emit::write_path(&crate::Postgres::new(), &table.schema).map_err(failed)?;
        let mut statements = types.setup;
        statements.push(format!(
            "CREATE TEMP TABLE {name} AS SELECT {} FROM {} WITH NO DATA;",
            items.join(", "),
            qualified(stored).map_err(failed)?
        ));
        // Bound on the path the plan's own statement is bound on (DECISIONS
        // 259), and read back on the empty one (DEC-1564.1).
        let bind = |name: &str| {
            format!("ALTER TABLE {shape} ADD CONSTRAINT {name} CHECK ({check}) NOT VALID;")
        };
        statements.push(format!("SET LOCAL search_path = {path};"));
        statements.push(bind(READS));
        statements.push("SET LOCAL search_path = '';".to_owned());
        let again = bind(AGAIN);
        // The engine's own test: a stored generated column takes only what is
        // immutable, type input and output included. A generated expression is
        // held to that already.
        let pure = checked.then(|| {
            format!(
                "SET LOCAL search_path = {path}; ALTER TABLE {shape} ADD COLUMN pbps_pure \
                 pg_catalog.bool GENERATED ALWAYS AS ({check}) STORED;"
            )
        });
        Ok(Ask {
            statements,
            tags: ["CREATE TABLE AS", "ALTER TABLE"]
                .into_iter()
                .chain(types.tags)
                .collect(),
            shape,
            again,
            pure,
        })
    }
}

async fn ask_one(conn: &mut Conn, admission: &Admission, ask: &Ask) -> Result<ReadSet, String> {
    // The server's text may quote a value (DECISIONS 455).
    let failed = |e: DbError| match e.server_error_code() {
        Some(code) => format!("its read set could not be asked: SQLSTATE {code}"),
        None => format!("its read set could not be asked: {e}"),
    };
    // Adding the generated column rewrites the shape, which only a
    // `table_rewrite` trigger sees.
    let rewrite = ask.pure.as_ref().map_or("", |_| {
        " OR EXISTS (SELECT FROM pg_catalog.pg_event_trigger AS e \
         WHERE e.evtenabled <> 'D' AND e.evtevent = 'table_rewrite')"
    });
    let triggered = conn
        .query(&format!(
            "SELECT {}{rewrite} AS triggered;",
            pour::triggered(&ask.tags)
        ))
        .await
        .map_err(failed)?
        .first()
        .and_then(|r| r.try_get::<bool>("triggered").ok().flatten())
        .ok_or("its read set could not be asked: the event triggers are unreadable")?;
    if triggered {
        return Err("an event trigger would run as the shape is made".to_owned());
    }
    for statement in &ask.statements {
        conn.execute(statement).await.map_err(failed)?;
    }
    let binding = judge(conn, admission, &ask.shape)
        .await
        .ok_or(NOT_ADMITTED)?;
    // The catalog records no type for an array constructor, and the tree names
    // none for a `reg*` constant, so both are read.
    let in_tree: Vec<String> = binding.types.iter().map(u32::to_string).collect();
    // Each column of `conkey`, and each type named, followed through arrays,
    // domains, ranges and composite fields to what it holds.
    let rows = conn
        .query_with(
            &format!(
                "WITH RECURSIVE bound(oid, relation, keys) AS (\n\
                 \x20   SELECT c.oid, c.conrelid, c.conkey FROM pg_catalog.pg_constraint AS c\n\
                 \x20    WHERE c.conrelid = $1::pg_catalog.text::pg_catalog.regclass\n\
                 \x20      AND c.conname = '{READS}'\n\
                 ), held(attnum, name, type) AS (\n\
                 \x20   SELECT k.n, a.attname, a.atttypid FROM bound AS b\n\
                 \x20     CROSS JOIN LATERAL pg_catalog.unnest(b.keys) AS k(n)\n\
                 \x20     LEFT JOIN pg_catalog.pg_attribute AS a\n\
                 \x20       ON a.attrelid = b.relation AND a.attnum = k.n\n\
                 \x20   UNION ALL\n\
                 \x20   SELECT NULL::pg_catalog.int2, NULL::pg_catalog.name, named.type FROM (\n\
                 \x20       SELECT d.refobjid FROM pg_catalog.pg_depend AS d\n\
                 \x20         JOIN bound AS b ON d.objid = b.oid\n\
                 \x20        WHERE d.classid = 'pg_catalog.pg_constraint'::pg_catalog.regclass\n\
                 \x20          AND d.refclassid = 'pg_catalog.pg_type'::pg_catalog.regclass\n\
                 \x20       UNION SELECT pg_catalog.unnest($2::pg_catalog.text::pg_catalog.oid[])\n\
                 \x20     ) AS named(type)\n\
                 \x20   UNION ALL\n\
                 \x20   SELECT h.attnum, h.name, part.type\n\
                 \x20     FROM held AS h JOIN pg_catalog.pg_type AS t ON t.oid = h.type\n\
                 \x20     CROSS JOIN LATERAL (\n\
                 \x20       SELECT CASE WHEN t.typtype = 'd' THEN t.typbasetype ELSE t.typelem END\n\
                 \x20        WHERE t.typtype = 'd' OR t.typcategory = 'A'\n\
                 \x20       UNION ALL\n\
                 \x20       SELECT a.atttypid FROM pg_catalog.pg_attribute AS a\n\
                 \x20        WHERE t.typtype = 'c' AND a.attrelid = t.typrelid\n\
                 \x20          AND a.attnum > 0 AND NOT a.attisdropped\n\
                 \x20       UNION ALL\n\
                 \x20       SELECT r.rngsubtype FROM pg_catalog.pg_range AS r\n\
                 \x20        WHERE t.oid IN (r.rngtypid, r.rngmultitypid)\n\
                 \x20     ) AS part(type)\n\
                 )\n\
                 SELECT h.attnum::pg_catalog.int4 AS attnum, h.name::pg_catalog.text AS name,\n\
                 \x20      n.nspname::pg_catalog.text AS type_schema,\n\
                 \x20      t.typname::pg_catalog.text AS type_name,\n\
                 \x20      COALESCE(t.typtype = 'e', false) AS is_enum\n\
                 \x20 FROM held AS h\n\
                 \x20 LEFT JOIN pg_catalog.pg_type AS t ON t.oid = h.type\n\
                 \x20 LEFT JOIN pg_catalog.pg_namespace AS n ON n.oid = t.typnamespace;"
            ),
            &[
                Param::Str(&ask.shape),
                Param::Str(&format!("{{{}}}", in_tree.join(","))),
            ],
        )
        .await
        .map_err(failed)?;
    let unreadable = "its read set could not be asked: a column it reads is unreadable";
    let mut reads = ReadSet {
        impure: binding.impure,
        ..Default::default()
    };
    for row in &rows {
        // `None` for a type that is named rather than read from a column.
        let attnum: Option<i32> = row.try_get("attnum").map_err(|_| unreadable)?;
        // 0 is the whole row, and a negative number a system column.
        if attnum.is_some_and(|n| n <= 0) {
            reads.beyond = true;
            continue;
        }
        if attnum.is_some() {
            let name: &str = row.try_get("name").ok().flatten().ok_or(unreadable)?;
            reads.columns.insert(name.into());
        }
        let text = |column: &str| row.try_get::<&str>(column).map_err(|_| unreadable);
        if let (Some(schema), Some(of)) = (text("type_schema")?, text("type_name")?) {
            let of = (schema.to_owned(), of.to_owned());
            if row.try_get::<bool>("is_enum").ok().flatten() == Some(true) {
                reads.enums.insert(of.clone());
            }
            if attnum.is_none() {
                reads.named.insert(of);
            }
        }
    }
    // The count runs on the empty path, so it answers for the plan's statement
    // only where both bind alike (DEC-3442.9). The two names are of one length:
    // on 16 a stored tree holds positions in the statement's text.
    conn.execute(&ask.again).await.map_err(|_| OTHER_BINDING)?;
    let trees = conn
        .query_with(
            &format!(
                "SELECT DISTINCT c.conbin::pg_catalog.text FROM pg_catalog.pg_constraint AS c\n\
                 \x20WHERE c.conrelid = $1::pg_catalog.text::pg_catalog.regclass\n\
                 \x20  AND c.conname IN ('{READS}', '{AGAIN}');"
            ),
            &[Param::Str(&ask.shape)],
        )
        .await
        .map_err(failed)?;
    if trees.len() != 1 {
        return Err(OTHER_BINDING.to_owned());
    }
    // Last, since a refusal aborts the transaction, and only where the judge
    // found nothing: planning it runs an immutable function of constant
    // arguments, in a transaction that can write. Any failure leaves the check
    // impure.
    if let Some(pure) = &ask.pure
        && !reads.impure
    {
        reads.impure = conn.execute(pure).await.is_err();
    }
    Ok(reads)
}

/// What an admitted binding names and runs by itself.
struct Binding {
    /// Every type its tree names.
    types: BTreeSet<u32>,
    /// The judge found a user's routine, code that is not immutable, or a
    /// domain's checks.
    impure: bool,
}

/// Judges the routines the expression bound on `shape` calls, as apply's vet
/// judges a table expression (DEC-2563.2). Apply's vet binds it over the
/// stored types; a type an earlier step changes can give it another routine,
/// and this binding is the one a copy evaluates. `None` where it is not
/// admitted or cannot be judged.
async fn judge(conn: &mut Conn, admission: &Admission, shape: &str) -> Option<Binding> {
    let rows = conn
        .query_with(
            &format!(
                "SELECT c.conbin::pg_catalog.text AS tree\n\
                 \x20 FROM pg_catalog.pg_constraint AS c\n\
                 \x20WHERE c.conrelid = $1::pg_catalog.text::pg_catalog.regclass\n\
                 \x20  AND c.conname = '{READS}';"
            ),
            &[Param::Str(shape)],
        )
        .await
        .ok()?;
    let row = rows.first()?;
    let tree: &str = row.try_get("tree").ok().flatten()?;
    let used = Use {
        ty: shape.to_owned(),
        part: Part::TableExpression,
    };
    let judged = judge_trees(
        conn,
        admission,
        vec![(used, tree.to_owned())],
        false,
        &str::to_owned,
    )
    .await
    .ok()?;
    // A user's routine is not taken at its label: the engine's test would run
    // one that says `IMMUTABLE` and is not. Nor does that test look into a
    // domain's checks.
    // A row comparison runs its family's support function, which no node
    // names, so a user's operator or family there counts as well.
    let called = judged.functions.keys().any(|f| !is_builtin(*f))
        || judged.bounds.iter().any(|(_, b)| {
            b.row_compares.iter().any(|(operator, family)| {
                !is_builtin((*operator).into()) || !is_builtin((*family).into())
            })
        });
    let domains = judged
        .bounds
        .iter()
        .any(|(_, b)| !b.domain_coercions.is_empty());
    let impure = called || judged.non_immutable || domains;
    // The first tree is this expression's own; the judgement appends the
    // bodies it proved.
    let (_, bound) = judged.bounds.into_iter().next()?;
    Some(Binding {
        impure,
        types: bound.types,
    })
}

#[cfg(test)]
mod tests;
