//! What the steps before a data question did to what it reads (ADR-0021).
//!
//! A `NOT NULL` or a conversion asked after such a step reads what that step
//! will leave, not what the database holds now. Where only names or the set of
//! relations move, the stored values are read under the names the question
//! uses, and nothing is copied. Where values change, they are poured into a
//! copy and counted there, so no SQL here predicts what a conversion makes of
//! a value.
//!
//! Rows written by `data:` are not replayed yet: a question after them keeps
//! the answer it had, and nothing here is asked for it.

use super::*;
use pbps_model::plan_names::At;
use pbps_model::{Column, ColumnType, ManagedType, PlannedChange, ValueChange};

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
    Added {
        column: &'p Column,
    },
    Rebuilt {
        schema: &'p str,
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
            } => Effect::Values(table, name, Fate::Added { column }),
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
                        schema: name.schema(),
                        definition,
                        array: *array,
                        values,
                    },
                };
                Effect::Values(&column.table, &column.name, fate)
            }
            // The replacement is made where a column moves onto it, and a
            // domain altered in place keeps every stored value. A copy holds
            // an enum's old labels after a rename; one that fails on them is
            // unchecked, never a refusal.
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
        // None of these writes a row or changes what one holds. `data:` rows
        // do, and a question after them is not replayed (see above). A type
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
fn copied(shape: pour::Shape, count: Probe) -> Result<Probe, DialectError> {
    Ok(Probe::poured(
        count.description.clone(),
        pour::pour(shape, vec![count], &[])?,
    ))
}

/// What reads the rows, which decides whether unchanged ones need a relation.
#[derive(Clone, Copy)]
enum Question {
    /// Unchanged values keep the count they had, so none is built for them.
    NotNull,
    /// A conversion's own stored values; `using` when it is a recorded
    /// expression.
    Conversion { using: bool },
}

/// The plan around one question.
#[derive(Clone, Copy)]
pub(super) struct Replay<'a, 'p> {
    pub(super) plan: &'a PlanNames<'p>,
    pub(super) step: usize,
    /// The pre-flight's one projection, where it was given a snapshot.
    pub(super) physical: Option<&'a membership::Physical<'a, 'p>>,
    /// The columns whose recorded conversion was certified `IMMUTABLE`.
    pub(super) immutable: &'a BTreeSet<ColumnRef>,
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
        let touched = touched(self.earlier(), &names.partitions, table, self.immutable);
        if let Some(why) = touched.unknown {
            return Ok(Asked::Unknown(why.to_owned()));
        }
        let changed = reads.iter().any(|c| touched.columns.contains_key(c));
        let members = match self.members(table) {
            Some(members) => Some(members?),
            None => None,
        };
        if let Some(members) = &members {
            let other = members.iter().any(|member| {
                let own = self::touched(self.earlier(), &names.partitions, member, self.immutable);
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
        if !changed
            && (matches!(question, Question::NotNull) || (!renamed && !every && members.is_none()))
        {
            return Ok(Asked::Stored);
        }

        // What the question and the copy read from the stored relations.
        let mut stored_columns: BTreeSet<ColumnName> = BTreeSet::new();
        let mut columns = Vec::new();
        let mut setup = Vec::new();
        let mut tags = Vec::new();
        for name in reads {
            let quoted = quote(name.raw())?;
            let copied = match touched.columns.get(name) {
                None => {
                    stored_columns.insert(name.clone());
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
                Some(Fate::Retyped { to, using, .. }) => {
                    stored_columns.insert(name.clone());
                    pour::CopyColumn {
                        name: quoted.clone(),
                        shape: pour::empty(&crate::emit::sql_type(to)?),
                        value: Some(using.map_or(quoted, |using| format!("({using}\n)"))),
                        default: None,
                    }
                }
                Some(Fate::Rebuilt {
                    schema,
                    definition,
                    array,
                    values,
                }) => {
                    stored_columns.insert(name.clone());
                    let index = columns.len();
                    let Some(replacement) = pour::replacement(definition, schema, index) else {
                        return Ok(unknown(
                            name,
                            "its rebuilt type cannot be made beside a copy",
                        ));
                    };
                    setup.extend(replacement.setup);
                    tags.push(replacement.tag);
                    let levels = if *array { "[]" } else { "" };
                    let target = format!("{}{levels}", replacement.name);
                    // As the emitted retype converts it: a relabel goes
                    // through the label's text, a new base by assignment.
                    let value = match values {
                        ValueChange::Relabel { .. } => {
                            format!("{quoted}::pg_catalog.text{levels}::{target}")
                        }
                        ValueChange::Cast { .. } => quoted.clone(),
                    };
                    pour::CopyColumn {
                        name: quoted,
                        shape: pour::empty(&target),
                        value: Some(value),
                        default: None,
                    }
                }
                Some(Fate::Added { column }) => {
                    let (value, default) = match &column.value_source {
                        ValueSource::Identity(_) | ValueSource::Sequence(_) => {
                            return Ok(unknown(name, "the plan numbers it"));
                        }
                        // Only a literal is known to repeat (DEC-3442.5).
                        ValueSource::Default(default) => match constant_default(default) {
                            Some(literal) => (None, Some(literal.to_owned())),
                            None => {
                                return Ok(unknown(
                                    name,
                                    "its default is not known to give the same value again",
                                ));
                            }
                        },
                        // What it is computed from is not known here.
                        ValueSource::Generated(_) => {
                            return Ok(unknown(name, "the plan computes it"));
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
                        name: quoted,
                        shape: pour::empty(&crate::emit::sql_type(&column.ty)?),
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
            let at = At::Before(self.step);
            let owner = names.partitions.parent(table).unwrap_or(table);
            stored_columns.extend(
                self.plan
                    .columns_at(at)
                    .filter(|(_, c)| c.table == *owner && self.plan.stored_column(c, at).is_some())
                    .map(|(_, c)| c.name),
            );
        }

        let relations = members.clone().unwrap_or_else(|| vec![table.clone()]);
        let mut tables = Vec::new();
        let mut selects = Vec::new();
        let mut elsewhere = false;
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
                elsewhere |= at.name != *name;
            }
            tables.push(stored);
            selects.push(items);
        }
        let source = Relation {
            tables,
            alias: quote(&table.name)?,
            only: members.is_some(),
            selects: (members.is_some() || elsewhere || every).then_some(selects),
        };
        Ok(if changed {
            Asked::Copy(Box::new(pour::Shape {
                source,
                columns,
                setup,
                tags,
            }))
        } else {
            Asked::Read(source)
        })
    }
}

fn unknown(column: &ColumnName, why: &str) -> Asked {
    Asked::Unknown(format!("column `{}`: {why}", column.shown()))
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
}

impl Relation {
    /// One stored table, as written.
    pub(super) fn table(table: TableName) -> Self {
        Self {
            alias: String::new(),
            tables: vec![table],
            only: false,
            selects: None,
        }
    }

    /// The `FROM` item, with each relation narrowed by `window`.
    pub(super) fn sql(&self, window: Option<&str>) -> Result<String, DialectError> {
        let narrowed = window.map_or_else(String::new, |w| format!("\nWHERE {w}"));
        let Some(selects) = &self.selects else {
            return Ok(format!("{}{narrowed}", qualified(&self.tables[0])?));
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

#[cfg(test)]
mod tests;
