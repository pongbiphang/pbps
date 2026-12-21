//! Effects are exhaustive over Change, independent of spelling and emitted SQL.
use super::{
    Side,
    binding::{Entry, Target},
    effective::{ColumnPair, Interfaces},
};
use pbps_model::ColumnChange;
use pbps_model::ConstraintChange;
use pbps_model::IndexChange;
use pbps_model::ModuleChange;
use pbps_model::PartitionChange;
use pbps_model::TableChange;
use pbps_model::TypeChange;
use pbps_model::TypeValueChange;
use pbps_model::{
    Change, ColumnName, DomainDelta, DomainHalf, ManagedType, PlannedChange, RiskClass, TypeRef,
    Uid, ValueSource,
};
use std::collections::BTreeSet;

#[derive(Clone, Copy)]
pub(super) enum Class {
    Breaking,
    Unproven,
}
impl Class {
    pub fn id(self) -> &'static str {
        match self {
            Self::Breaking => crate::rules::CONSUMER_BREAKING,
            Self::Unproven => crate::rules::CONSUMER_UNPROVEN,
        }
    }
}

pub(super) fn classify(
    p: &PlannedChange,
    entry: &Entry,
    table: Option<&Uid>,
    written: Option<&BTreeSet<Uid>>,
    interfaces: &Interfaces,
    (sides, partitions): (&[Side<'_>], &[pbps_model::Partitions]),
    unchanged: &dyn Fn(&Change, Option<&Uid>) -> bool,
) -> Option<Class> {
    use Class::{Breaking as B, Unproven as U};
    let hit = table.is_some() && table == entry.table();
    let write_hit = table.is_some_and(|uid| written.is_some_and(|set| set.contains(uid)));
    let column = |uid: &Uid| {
        (hit && entry.column(uid))
            || sides.iter().zip(partitions).any(|(side, partitions)| {
                let Some(c) = side.ids.columns.get(uid) else {
                    return false;
                };
                if side.ids.table_uid(&c.table) == entry.table() {
                    return entry.column(uid);
                }
                entry
                    .table()
                    .and_then(|t| side.ids.tables.get(t))
                    .and_then(|t| side.column(partitions, &t.column(c.name.clone())))
                    .is_some_and(|(source, _)| {
                        side.ids.column_uid(&source) == Some(uid)
                            && entry.named_column(&c.name, sides)
                    })
            })
    };
    let pair_hit = |pair: ColumnPair<'_>| {
        Some(pair.table) == entry.table()
            && (pair.uids().any(|uid| entry.column(uid))
                // Names bridge inherited targets, never a different ordinary UID.
                || (matches!(&entry.target, Target::NamedColumn { .. })
                    && pair
                        .addresses()
                        .any(|at| entry.named_column(&at.name, sides))))
    };
    let written_pair = |pair: ColumnPair<'_>| written.is_some_and(|set| set.contains(pair.table));
    let supplied = |uid: &Uid| {
        interfaces
            .columns()
            .any(|pair| pair.has_uid(uid) && pair_hit(pair) && pair.supplied())
    };
    let named = |name: &ColumnName| hit && entry.named_column(name, sides);
    let nullability = |pair: ColumnPair<'_>| {
        (if entry.writes {
            written_pair(pair)
        } else {
            pair_hit(pair)
        }) && pair.nullability(entry.writes)
            && !pair.supplied()
    };
    let default = |pair: ColumnPair<'_>| {
        entry.writes
            // Direct contracts cover the pair; sibling writers only need its
            // last required value source (DEC-2536.1).
            && (pair_hit(pair)
                || (written_pair(pair)
                    && pair.after.is_some_and(|after| {
                        !after.column.nullable
                            && matches!(after.column.value_source, ValueSource::None)
                    })))
            && pair.default_changed()
            && !pair.supplied()
            && !unchanged(&p.change, Some(pair.table))
    };
    let collation =
        |pair: ColumnPair<'_>| pair_hit(pair) && pair.collation_changed() && !pair.supplied();
    let retype = |uid: &Uid, nullable: bool, collation: bool| {
        ((((p.risks.contains(&RiskClass::Narrowing) || collation) && column(uid)) || nullable)
            && !supplied(uid))
        .then_some(U)
    };
    let write = |yes| (entry.writes && yes).then_some(U);
    let uses_type = |ty: &TypeRef| {
        interfaces
            .columns()
            .any(|pair| pair_hit(pair) && pair.uses(ty))
    };
    let domain =
        |name: &TypeRef, from: &ManagedType, to: &ManagedType, half: Option<DomainHalf>| {
            let delta = DomainDelta::of(from, to)?;
            interfaces
                .columns()
                .any(|pair| {
                    pair.uses(name)
                        && ((half.is_none_or(|h| {
                            h == if entry.writes {
                                DomainHalf::Tighten
                            } else {
                                DomainHalf::Loosen
                            }
                        }) && nullability(pair))
                            || (half != Some(DomainHalf::Tighten) && default(pair))
                            || (half != Some(DomainHalf::Loosen)
                                && (collation(pair)
                                    || (entry.writes
                                        && written_pair(pair)
                                        && pair.adds_checks(name, &delta)
                                        && !unchanged(&p.change, Some(pair.table))))))
                })
                .then_some(U)
        };
    match &p.change {
        Change::Partition(PartitionChange::RebuildPartitionedTable(_)) => hit.then_some(U),
        Change::Index(IndexChange::BuildPartitionedIndex(index)) => {
            let unique = match &index.definition {
                pbps_model::PartitionIndexDefinition::Index(i) => i.unique,
                // An exclusion checks the rows the tree holds, as a unique key does.
                pbps_model::PartitionIndexDefinition::PrimaryKey(_)
                | pbps_model::PartitionIndexDefinition::Unique(_)
                | pbps_model::PartitionIndexDefinition::Exclusion(_) => true,
            };
            write(write_hit && unique && !unchanged(&p.change, table))
        }
        Change::TypeValue(TypeValueChange::RenameEnumValue { name, .. })
        | Change::Type(TypeChange::DropType { name, .. }) => uses_type(name).then_some(U),
        Change::Type(TypeChange::RenameType { from, to, .. }) => {
            (uses_type(from) || uses_type(to)).then_some(U)
        }
        Change::TypeValue(TypeValueChange::AlterDomain {
            name,
            from,
            to,
            half,
            ..
        }) => domain(name, from, to, Some(*half)),
        Change::TypeValue(TypeValueChange::EnumRebuild {
            uid, name, step, ..
        }) => match step {
            pbps_model::EnumRebuildStep::Retype {
                column_uid, values, ..
            } => match values.as_ref() {
                pbps_model::ValueChange::Relabel { removed } => {
                    (column(column_uid) && !removed.is_empty()).then_some(U)
                }
                pbps_model::ValueChange::Cast { .. } => retype(column_uid, false, false),
            },
            pbps_model::EnumRebuildStep::Create { definition, .. } => {
                let before = sides.first()?;
                let from = before.schema.types.get(before.ids.types.get(uid)?)?;
                domain(name, from, definition, None)
            }
            pbps_model::EnumRebuildStep::Swap { .. } => None,
        },
        Change::Table(TableChange::CreateTable { table: shape, .. }) => {
            write(shape.partition_of.as_ref().is_some_and(|of| {
                sides
                    .iter()
                    .any(|s| s.ids.table_uid(&of.parent) == entry.table())
            }))
        }
        Change::Table(TableChange::DropTable { .. })
        | Change::Table(TableChange::RenameTable { .. }) => hit.then_some(B),
        // The table keeps its name and its parts answer for its shape.
        Change::Table(TableChange::RebuildTable { .. }) => None,
        Change::Partition(PartitionChange::DetachPartition { parent, .. })
        | Change::Partition(PartitionChange::AttachPartition { parent, .. }) => write(
            hit || sides
                .iter()
                .any(|s| s.ids.table_uid(parent) == entry.table()),
        ),
        Change::Column(ColumnChange::DropColumn { uid, .. })
        | Change::Column(ColumnChange::RenameColumn { uid, .. }) => column(uid).then_some(B),
        Change::Column(ColumnChange::AddColumn { uid, .. }) => {
            write(interfaces.columns().any(|pair| {
                pair.has_uid(uid)
                    && written_pair(pair)
                    && pair.after.is_some_and(|c| !c.column.nullable)
                    && !pair.supplied()
            }))
        }
        // Judged as the retypes it replaces, each of which keeps its column's
        // nullability and collation (#3485).
        Change::Table(TableChange::EditStoredTypes { columns, .. }) => columns
            .iter()
            .find_map(|retyped| retype(&retyped.uid, false, false)),
        Change::Column(ColumnChange::AlterColumnType { uid, .. }) => retype(
            uid,
            interfaces
                .columns()
                .filter(|pair| pair.has_uid(uid))
                .any(nullability),
            interfaces
                .columns()
                .filter(|pair| pair.has_uid(uid))
                .any(collation),
        ),
        Change::Column(ColumnChange::AlterColumnNullability { uid, .. }) => interfaces
            .columns()
            .filter(|pair| pair.has_uid(uid))
            .any(nullability)
            .then_some(U),
        Change::Column(ColumnChange::AlterColumnDefault { uid, .. }) => interfaces
            .columns()
            .filter(|pair| pair.has_uid(uid))
            .any(default)
            .then_some(U),
        Change::Column(ColumnChange::AlterColumnExpression { uid, .. }) => {
            (column(uid) || (entry.writes && hit)).then_some(U)
        }
        Change::Column(ColumnChange::AlterColumnNumbering { uid, .. }) => write(
            column(uid)
                && (p.risks.contains(&RiskClass::Numbering)
                    || p.risks.contains(&RiskClass::Rename)),
        ),
        Change::Column(ColumnChange::DropComputedColumn {
            table: owner, name, ..
        }) => {
            if !named(name) || entry.writes {
                return None;
            }
            if unchanged(&p.change, table) {
                None
            } else {
                let restored = sides
                    .last()
                    .and_then(|s| s.table(table))
                    .is_some_and(|t| t.computed.contains_key(name))
                    || interfaces.adds_column(&owner.column(name.clone()));
                Some(if restored { U } else { B })
            }
        }
        Change::Partition(PartitionChange::SetPartitionDefault { column, .. }) => interfaces
            .columns()
            .filter(|pair| {
                table == Some(pair.table) && pair.addresses().any(|at| &at.name == column)
            })
            .any(default)
            .then_some(U),
        Change::Partition(PartitionChange::SetPartitionNotNull { column, .. }) => interfaces
            .columns()
            .filter(|pair| {
                table == Some(pair.table) && pair.addresses().any(|at| &at.name == column)
            })
            .any(nullability)
            .then_some(U),
        // Restoration equivalence belongs to the differ, including generated
        // names, inferred attributes, rename remapping and parameter-only edits.
        Change::Constraint(ConstraintChange::SetPrimaryKey { to, .. }) => {
            write(write_hit && to.is_some() && !unchanged(&p.change, table))
        }
        // An exclusion is added as a unique constraint is: it checks the rows
        // the table holds; dropping one asks nothing of a consumer.
        Change::Constraint(ConstraintChange::AddUnique { .. })
        | Change::Constraint(ConstraintChange::AddCheck { .. })
        | Change::Constraint(ConstraintChange::SetExclusion { to: Some(_), .. }) => {
            write(write_hit && !unchanged(&p.change, table))
        }
        Change::Constraint(ConstraintChange::AddForeignKey { constraint, .. }) => write(
            !unchanged(&p.change, table)
                && (write_hit
                    || sides.iter().any(|s| {
                        s.ids
                            .table_uid(&constraint.references_table)
                            .is_some_and(|uid| written.is_some_and(|set| set.contains(uid)))
                    })),
        ),
        Change::Index(IndexChange::AddIndex { index, .. }) => {
            write(write_hit && index.unique && !unchanged(&p.change, table))
        }
        Change::Module(ModuleChange::CreateModule { id, .. })
        | Change::Module(ModuleChange::AlterModule { id, .. }) => (entry.target
            == Target::Module(id.clone())
            && !unchanged(&p.change, table)
            && sides
                .first()
                .is_some_and(|s| s.schema.modules.contains_key(id)))
        .then_some(U),
        Change::Module(ModuleChange::DropModule { id, .. }) => {
            if entry.target != Target::Module(id.clone()) || unchanged(&p.change, table) {
                None
            } else {
                Some(
                    if sides
                        .last()
                        .is_some_and(|s| s.schema.modules.contains_key(id))
                    {
                        U
                    } else {
                        B
                    },
                )
            }
        }
        Change::Partition(PartitionChange::CopyTableRows(_))
        | Change::Partition(PartitionChange::AnalyzeTableTree(_))
        | Change::TypeValue(TypeValueChange::AddEnumValue { .. })
        | Change::Type(TypeChange::CreateType { .. })
        | Change::Extension(_)
        | Change::Search(_)
        | Change::Column(ColumnChange::AddComputedColumn { .. })
        | Change::Column(ColumnChange::SetColumnDeprecated { .. })
        | Change::TableProperty(_)
        | Change::Index(IndexChange::SetIndexStorageParameters { .. })
        | Change::Policy(_)
        | Change::Constraint(ConstraintChange::DropUnique { .. })
        | Change::Constraint(ConstraintChange::SetExclusion { to: None, .. })
        | Change::Constraint(ConstraintChange::DropForeignKey { .. })
        | Change::Constraint(ConstraintChange::DropCheck { .. })
        | Change::Index(IndexChange::DropIndex { .. })
        | Change::Row(_)
        | Change::Role(_)
        | Change::Permission(_) => None,
    }
}
