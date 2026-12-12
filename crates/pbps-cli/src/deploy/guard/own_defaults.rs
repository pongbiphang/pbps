//! A partition's own default that the engine stores as its parent's (DEC-3441.1).
//!
//! The engine keeps no default of its own for a partition whose declared one
//! it deparses to the text of the parent's: `(1)` beside `1` is stored as `1`
//! on both, and the read-back reports the partition as having none. Which
//! declared texts do that is the engine's to say, and only once the text is
//! stored, so the apply's closing read is where this is found. Asking before
//! it would mean storing DDL on the target during a read-only plan (#3441).

use std::collections::BTreeMap;

use pbps_model::escape::Escaped;
use pbps_model::plan_names::{At, PlanNames};
use pbps_model::{
    Change, ChangeSet, ColumnChange, ColumnName, PartitionChange, Schema, TableChange, TableName,
    ValueSource,
};

use super::{created::final_column, parts::final_table};

/// The refusal as a typed error, so the apply can tell it from a state that
/// moved: nothing moved, and applying again is refused the same way.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub(crate) struct StoredAsParent(String);

/// Which command is telling the user about the refusal, which decides what its
/// tail may truthfully say.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Caller {
    /// An apply in one transaction: rolled back whole.
    Transaction,
    /// A bootstrap's own transaction: rolled back, the build is not recorded.
    Build,
    /// A staged apply at a checkpoint or its closing read, with `completed` of
    /// `total` statements committed. The statements are in the database and the
    /// ledger, so nothing is rolled back and nothing a resume does changes the
    /// read that was refused.
    Staged { completed: usize, total: usize },
}

impl StoredAsParent {
    /// The one place the recovery text of this refusal is decided, for every
    /// caller (DEC-3441.1). Another error goes to `otherwise`, the caller's own
    /// tail for what it can mean, so no caller formats a tail for this one.
    ///
    /// Nothing moved, and the same plan is refused the same way again, so none
    /// of the tails says to apply or resume again, or that the database moved.
    pub(crate) fn told(
        e: anyhow::Error,
        caller: Caller,
        otherwise: impl FnOnce(anyhow::Error) -> anyhow::Error,
    ) -> anyhow::Error {
        if e.downcast_ref::<Self>().is_none() {
            return otherwise(e);
        }
        let tail = match caller {
            Caller::Transaction => {
                "Nothing has been applied — the transaction was rolled back.".to_owned()
            }
            Caller::Build => {
                "Nothing was built — the build's transaction was rolled back.".to_owned()
            }
            Caller::Staged { completed, total } => {
                let done = if completed == total {
                    format!("All {total} statement(s)")
                } else {
                    format!("{completed} of {total} statement(s)")
                };
                format!(
                    "{done} completed and the ledger records them; a staged apply runs outside a \
                     transaction, so nothing was rolled back. `--resume` reads the same database \
                     and is refused the same way, so it cannot finish this plan. Correct the \
                     declaration as above, then take the database as it stands with `pbps \
                     baseline --reason ...`; `pbps plan --db` then shows what is left."
                )
            }
        };
        anyhow::anyhow!("{e:#}\n\n{tail}")
    }
}

#[cfg(test)]
impl StoredAsParent {
    pub(crate) fn fixture(text: &str) -> Self {
        Self(text.to_owned())
    }
}

/// One partition's own default as the plan leaves it: the parent column it
/// belongs to, the declared text (`None` when the plan clears it), and the
/// index of the change that set it.
struct Declared<'a> {
    parent: TableName,
    text: Option<&'a str>,
    at: usize,
}

/// Refuses a partition own default this plan sets that the read-back holds as
/// none, where the parent's column holds a default: the engine stored the
/// declared text as the parent's.
///
/// The declared text is folded over the whole plan, so a default set and then
/// cleared, or replaced by a later change to the parent's default (which
/// replaces every partition's, #1610), is not asked about. The parent's last
/// change is kept by index and compared in the final pass, so the work is
/// linear in the plan however many partitions and parents it names. Only a finished
/// read can be asked: a checkpoint in the middle of a staged run has not run
/// the statements that set it.
// A change that sets or clears a partition's own default is one of the four
// below; every other kind leaves them as they are.
#[allow(clippy::wildcard_enum_match_arm)]
pub(crate) fn refuse_stored_as_parent(
    dialect: &dyn pbps_dialect::Dialect,
    changes: &ChangeSet,
    names: &PlanNames<'_>,
    after: &Schema,
) -> Result<(), StoredAsParent> {
    let mut held: BTreeMap<(TableName, ColumnName), Declared<'_>> = BTreeMap::new();
    // The last change of each parent's column default: it replaces every
    // partition's own default set before it (#1610).
    let mut parent_set: BTreeMap<(TableName, ColumnName), usize> = BTreeMap::new();
    for (i, planned) in changes.changes.iter().enumerate() {
        let before = At::Before(i);
        match &planned.change {
            Change::Table(TableChange::CreateTable { name, table, .. }) => {
                declare(
                    &mut held,
                    names,
                    (name, At::After(i)),
                    (before, i),
                    table.partition_of.as_ref(),
                );
            }
            Change::Partition(PartitionChange::AttachPartition { table, shape, .. }) => {
                declare(
                    &mut held,
                    names,
                    (table, before),
                    (before, i),
                    shape.partition_of.as_ref(),
                );
            }
            Change::Partition(PartitionChange::SetPartitionDefault {
                table,
                parent,
                column,
                to,
                ..
            }) => {
                if let (Some(table), Some(parent), Some(column)) = (
                    final_table(names, table, before),
                    final_table(names, parent, before),
                    final_column(names, parent, column, before),
                ) {
                    held.insert(
                        (table, column),
                        Declared {
                            parent,
                            text: to.as_deref(),
                            at: i,
                        },
                    );
                }
            }
            // A parent's new default replaces every partition's own (#1610).
            Change::Column(ColumnChange::AlterColumnDefault { column, .. }) => {
                if let (Some(parent), Some(name)) = (
                    final_table(names, &column.table, before),
                    final_column(names, &column.table, &column.name, before),
                ) {
                    parent_set.insert((parent, name), i);
                }
            }
            _ => {}
        }
    }
    let lines: Vec<String> = held
        .into_iter()
        .filter_map(|((partition, column), set)| {
            let declared = set.text?;
            if parent_set
                .get(&(set.parent.clone(), column.clone()))
                .is_some_and(|replaced| *replaced > set.at)
            {
                return None;
            }
            let of = after.tables.get(&partition)?.partition_of.as_ref()?;
            if of.columns.get(&column).is_some_and(|c| c.default.is_some()) {
                return None;
            }
            let parent = after.tables.get(&of.parent)?.columns.get(&column)?;
            // What the parent's column holds that the own text can be stored
            // as. A serial's default is its own source, not a plain default,
            // and a partition that declares the call of that sequence reads
            // back as having none too (DEC-2217.1). An identity or a generated
            // column has no default text for an own one to equal: the engine
            // keeps the partition's, or refuses it (measured on 16 and 18).
            let held = match &parent.value_source {
                ValueSource::Default(stored) => format!(
                    "is stored by the engine as \"{}\", which is its parent's",
                    Escaped(stored)
                ),
                // The call is executable SQL with the names quoted, which leaves
                // a control character in a name as it is: shown inert, like
                // every other text of the refusal that a declaration or the
                // catalog supplies.
                ValueSource::Sequence(sequence) => {
                    match dialect.owned_sequence_default(&of.parent, column.raw(), sequence) {
                        Ok(call) => format!(
                            "is the call `{}` of its parent's owned sequence",
                            Escaped(&call)
                        ),
                        Err(_) => "is the call of its parent's owned sequence".to_owned(),
                    }
                }
                ValueSource::None | ValueSource::Identity(_) | ValueSource::Generated(_) => {
                    return None;
                }
            };
            Some(format!(
                "partition {} column `{}`: its own default \"{}\" {held}, so it reads \
                 back as no default of its own",
                partition.shown(),
                column.shown(),
                Escaped(declared),
            ))
        })
        .collect();
    if lines.is_empty() {
        return Ok(());
    }
    Err(StoredAsParent(format!(
        "{} partition default(s) would not stay as declared:\n  {}\n\
         Declare the default on the parent only, or give the partition a value the engine \
         stores differently.",
        lines.len(),
        lines.join("\n  ")
    )))
}

/// The default texts a partition's shape declares of its own. A column it
/// declares no default on is kept out: it holds what the parent's gives it, and
/// nothing was set. The one reading both the fold and [`sets_a_partition_own_default`]
/// take, so the two cannot disagree on what a created or attached partition sets.
fn own_texts(of: &pbps_model::PartitionOf) -> impl Iterator<Item = (&ColumnName, &str)> {
    of.columns
        .iter()
        .filter_map(|(column, own)| Some((column, own.default.as_deref()?)))
}

/// Whether any change of the plan sets a partition's own default, which is the
/// only thing [`refuse_stored_as_parent`] can refuse. A caller that has no
/// plan names yet asks this first, so a schema with no partition default does
/// not pay for the index of every table, column, role and type that the check
/// needs: a created or attached partition with an own text, or a
/// `SetPartitionDefault` that sets one (a `None` clears, and declares nothing).
// The kinds are the three the fold declares from; every other leaves them be.
#[allow(clippy::wildcard_enum_match_arm)]
pub(crate) fn sets_a_partition_own_default(changes: &ChangeSet) -> bool {
    changes.changes.iter().any(|planned| match &planned.change {
        Change::Table(TableChange::CreateTable { table, .. }) => table
            .partition_of
            .as_ref()
            .is_some_and(|of| own_texts(of).next().is_some()),
        Change::Partition(PartitionChange::AttachPartition { shape, .. }) => shape
            .partition_of
            .as_ref()
            .is_some_and(|of| own_texts(of).next().is_some()),
        Change::Partition(PartitionChange::SetPartitionDefault { to, .. }) => to.is_some(),
        _ => false,
    })
}

fn declare<'a>(
    held: &mut BTreeMap<(TableName, ColumnName), Declared<'a>>,
    names: &PlanNames<'_>,
    (table, table_at): (&TableName, At),
    (at, index): (At, usize),
    of: Option<&'a pbps_model::PartitionOf>,
) {
    let (Some(of), Some(table)) = (of, final_table(names, table, table_at)) else {
        return;
    };
    let Some(parent) = final_table(names, &of.parent, at) else {
        return;
    };
    for (column, text) in own_texts(of) {
        if let Some(column) = final_column(names, &of.parent, column, at) {
            held.insert(
                (table.clone(), column),
                Declared {
                    parent: parent.clone(),
                    text: Some(text),
                    at: index,
                },
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pbps_model::{Column, PartitionColumn, PartitionOf, PlannedChange, Table};

    fn partition_name() -> TableName {
        TableName::new("app", "ev_a")
    }

    fn parent_name() -> TableName {
        TableName::new("app", "events")
    }

    /// The database as read back: the partition holding `own`, and its parent's
    /// `v` holding `parent`.
    fn read_back(parent: Option<&str>, own: Option<&str>) -> Schema {
        let mut column = Column::new("integer".parse().unwrap());
        if let Some(text) = parent {
            column.value_source = ValueSource::Default(text.to_owned());
        }
        let mut events = Table::default();
        events.columns.insert("v".into(), column);
        let ev_a = Table {
            partition_of: Some(PartitionOf {
                parent: parent_name(),
                bound: pbps_model::PartitionBound::Range {
                    from: vec![pbps_model::BoundDatum::MinValue],
                    to: vec![pbps_model::BoundDatum::MaxValue],
                },
                columns: own
                    .map(|text| {
                        (
                            "v".into(),
                            PartitionColumn {
                                default: Some(text.to_owned()),
                                not_null: false,
                            },
                        )
                    })
                    .into_iter()
                    .collect(),
            }),
            ..Table::default()
        };
        Schema {
            tables: [(parent_name(), events), (partition_name(), ev_a)].into(),
            ..Default::default()
        }
    }

    fn set(to: Option<&str>) -> Change {
        Change::Partition(PartitionChange::SetPartitionDefault {
            uid: "t_000001".parse().unwrap(),
            table: partition_name(),
            parent: parent_name(),
            column: "v".into(),
            from: None,
            to: to.map(str::to_owned),
            fallback: None,
        })
    }

    fn parent_default(to: &str) -> Change {
        Change::Column(ColumnChange::AlterColumnDefault {
            uid: "c_000001".parse().unwrap(),
            column: parent_name().column("v"),
            from: None,
            to: Some(to.to_owned()),
        })
    }

    fn refusal(changes: Vec<Change>, after: &Schema) -> Result<(), String> {
        let changes = ChangeSet {
            changes: changes.into_iter().map(PlannedChange::new).collect(),
        };
        let ids = super::super::fixture_ids(&changes, after);
        let names = PlanNames::of(&changes.changes, &ids).unwrap();
        refuse_stored_as_parent(&pbps_pg::Postgres::new(), &changes, &names, after)
            .map_err(|e| e.to_string())
    }

    #[test]
    fn an_own_default_read_back_as_none_beside_the_parents_is_refused_by_name() {
        let message = refusal(vec![set(Some("(1)"))], &read_back(Some("1"), None)).unwrap_err();
        for part in [
            "partition app.ev_a column `v`",
            "\"(1)\"",
            "\"1\"",
            "Declare the default on the parent only, or give the partition a value the engine \
             stores differently.",
        ] {
            assert!(message.contains(part), "{part}: {message}");
        }
    }

    #[test]
    fn a_created_or_attached_partitions_own_default_is_asked_the_same_way() {
        let declared = read_back(Some("1"), Some("(1)"));
        let shape = declared.tables[&partition_name()].clone();
        let created = Change::Table(TableChange::CreateTable {
            uid: "t_000002".parse().unwrap(),
            name: partition_name(),
            table: Box::new(shape.clone()),
            beside_default: None,
            moves_at_most: None,
        });
        let attached = Change::Partition(PartitionChange::AttachPartition {
            uid: "t_000002".parse().unwrap(),
            table: partition_name(),
            parent: parent_name(),
            bound: shape.partition_of.as_ref().unwrap().bound.clone(),
            key: Vec::new(),
            shape: Box::new(shape),
            rehearsal: None,
        });
        let stored = read_back(Some("1"), None);
        for change in [created, attached] {
            let message = refusal(vec![change.clone()], &stored).unwrap_err();
            assert!(message.contains("\"(1)\""), "{message}");
            // Negative: the engine kept it, as it keeps a text it stores differently.
            refusal(vec![change], &declared).expect("the read-back holds the own default");
        }
    }

    #[test]
    fn an_absent_own_default_is_refused_only_beside_a_parent_default() {
        refusal(vec![set(Some("2"))], &read_back(None, None))
            .expect("no parent default: nothing was stored as it");
        refusal(vec![set(Some("2"))], &read_back(Some("1"), Some("2")))
            .expect("a present own default is not stored as the parent's");
    }

    #[test]
    fn a_partition_the_plan_does_not_set_is_not_asked() {
        refusal(Vec::new(), &read_back(Some("1"), None)).expect("no change of the plan sets it");
        refusal(vec![set(None)], &read_back(Some("1"), None))
            .expect("a plan that clears the own default does not declare one");
    }

    #[test]
    fn a_later_parent_default_replaces_the_own_one_the_plan_set() {
        refusal(
            vec![set(Some("(1)")), parent_default("5")],
            &read_back(Some("5"), None),
        )
        .expect("a parent's SET DEFAULT replaces every partition's own default (#1610)");
        refusal(
            vec![parent_default("5"), set(Some("(5)"))],
            &read_back(Some("5"), None),
        )
        .expect_err("an own setting after the parent's is the one asked about");
    }

    /// The read-back with the parent's column a serial, as the catalog holds it.
    fn serial_parent(own: Option<&str>) -> Schema {
        let mut after = read_back(None, own);
        let parent = after.tables.get_mut(&parent_name()).unwrap();
        parent.columns.get_mut("v").unwrap().value_source =
            ValueSource::Sequence(pbps_model::OwnedSequence::serial());
        after
    }

    #[test]
    fn an_own_default_calling_the_parents_serial_is_refused_when_it_reads_back_as_none() {
        let message = refusal(
            vec![set(Some("nextval('app.events_v_seq'::regclass)"))],
            &serial_parent(None),
        )
        .unwrap_err();
        for part in [
            "partition app.ev_a column `v`",
            "\"nextval('app.events_v_seq'::regclass)\"",
            "of its parent's owned sequence",
            "`pg_catalog.nextval('\"app\".\"events_v_seq\"'::regclass)`",
        ] {
            assert!(message.contains(part), "{part}: {message}");
        }
        // Negative: an own default the engine kept, or none declared, is not asked.
        refusal(
            vec![set(Some("nextval('app.other'::regclass)"))],
            &serial_parent(Some("nextval('app.other'::regclass)")),
        )
        .expect("the read-back holds the own default");
        refusal(Vec::new(), &serial_parent(None)).expect("nothing of the plan sets it");
    }

    /// Each kind of change the fold declares an own default from, and a shape
    /// of it that declares none.
    fn the_changes_the_fold_declares_from() -> Vec<(&'static str, Change, Change)> {
        let shape = |own: Option<&str>| read_back(Some("1"), own).tables[&partition_name()].clone();
        let created = |own| {
            Change::Table(TableChange::CreateTable {
                uid: "t_000002".parse().unwrap(),
                name: partition_name(),
                table: Box::new(shape(own)),
                beside_default: None,
                moves_at_most: None,
            })
        };
        let attached = |own| {
            let shape = shape(own);
            Change::Partition(PartitionChange::AttachPartition {
                uid: "t_000002".parse().unwrap(),
                table: partition_name(),
                parent: parent_name(),
                bound: shape.partition_of.as_ref().unwrap().bound.clone(),
                key: Vec::new(),
                shape: Box::new(shape),
                rehearsal: None,
            })
        };
        vec![
            ("created", created(Some("(1)")), created(None)),
            ("attached", attached(Some("(1)")), attached(None)),
            ("set", set(Some("(1)")), set(None)),
        ]
    }

    #[test]
    fn the_predicate_holds_for_each_change_the_fold_declares_from_and_for_no_other() {
        let plan = |change: Change| ChangeSet {
            changes: vec![PlannedChange::new(change)],
        };
        let stored = read_back(Some("1"), None);
        for (kind, sets, sets_none) in the_changes_the_fold_declares_from() {
            // The fold refuses what the predicate lets through, ...
            assert!(sets_a_partition_own_default(&plan(sets.clone())), "{kind}");
            refusal(vec![sets], &stored).expect_err(&format!(
                "{kind}: the fold declares what the predicate admits"
            ));
            // ... and the predicate keeps out what the fold does not declare.
            assert!(
                !sets_a_partition_own_default(&plan(sets_none.clone())),
                "{kind}"
            );
            refusal(vec![sets_none], &stored)
                .unwrap_or_else(|e| panic!("{kind}: nothing declared, nothing refused: {e}"));
        }
        // Negatives: no change at all, and changes that set no partition default.
        assert!(!sets_a_partition_own_default(&ChangeSet::default()));
        assert!(!sets_a_partition_own_default(&plan(parent_default("5"))));
        let plain = Change::Table(TableChange::CreateTable {
            uid: "t_000003".parse().unwrap(),
            name: parent_name(),
            table: Box::new(Table::default()),
            beside_default: None,
            moves_at_most: None,
        });
        assert!(!sets_a_partition_own_default(&plan(plain)), "no partition");
    }

    #[test]
    fn the_tail_of_each_caller_is_true_and_none_says_to_try_again() {
        let told = |caller| {
            let e: anyhow::Error = StoredAsParent::fixture("refused").into();
            format!(
                "{:#}",
                StoredAsParent::told(e, caller, |_| unreachable!("this refusal is told here"))
            )
        };
        let transaction = told(Caller::Transaction);
        assert!(
            transaction.ends_with("Nothing has been applied — the transaction was rolled back."),
            "{transaction}"
        );
        let build = told(Caller::Build);
        assert!(
            build.ends_with("Nothing was built — the build's transaction was rolled back."),
            "{build}"
        );
        let at_checkpoint = told(Caller::Staged {
            completed: 1,
            total: 3,
        });
        let at_close = told(Caller::Staged {
            completed: 3,
            total: 3,
        });
        assert!(
            at_checkpoint.contains("1 of 3 statement(s) completed"),
            "{at_checkpoint}"
        );
        assert!(
            at_close.contains("All 3 statement(s) completed"),
            "{at_close}"
        );
        for staged in [&at_checkpoint, &at_close] {
            for part in [
                "nothing was rolled back",
                "`--resume` reads the same database and is refused the same way",
                "`pbps baseline --reason ...`",
            ] {
                assert!(staged.contains(part), "{part}: {staged}");
            }
        }
        for text in [&transaction, &build, &at_checkpoint, &at_close] {
            assert!(text.starts_with("refused\n\n"), "{text}");
            for wrong in ["apply again", "accepts", "moved after", "moved since"] {
                assert!(!text.contains(wrong), "{wrong}: {text}");
            }
        }
        // Negative: any other error is the caller's own.
        let other = StoredAsParent::told(anyhow::anyhow!("moved"), Caller::Transaction, |e| {
            anyhow::anyhow!("{e:#} (theirs)")
        });
        assert_eq!(format!("{other:#}"), "moved (theirs)");
    }

    #[test]
    fn a_name_with_a_line_break_cannot_split_the_refusal() {
        let table = TableName::new("app", "ev\nx");
        let mut after = serial_parent(None);
        let parent = after.tables.remove(&parent_name()).unwrap();
        let mut sequence = pbps_model::OwnedSequence::serial();
        sequence.name = Some("s\nplit".to_owned());
        let mut parent = parent;
        parent.columns.get_mut("v").unwrap().value_source = ValueSource::Sequence(sequence);
        after.tables.insert(table.clone(), parent);
        after
            .tables
            .get_mut(&partition_name())
            .unwrap()
            .partition_of
            .as_mut()
            .unwrap()
            .parent = table.clone();
        let declared = "nextval('s\nplit'::regclass)";
        let mut change = set(Some(declared));
        let Change::Partition(PartitionChange::SetPartitionDefault { parent, .. }) = &mut change
        else {
            unreachable!()
        };
        *parent = table;
        let message = refusal(vec![change], &after).unwrap_err();
        // The header line, one line per partition, and the remedy: no line a
        // name or a text started.
        assert_eq!(message.lines().count(), 3, "{message}");
        for part in [
            "\"app\".\"s\\nplit\"'::regclass)`",
            "\"nextval('s\\nplit'::regclass)\"",
        ] {
            assert!(message.contains(part), "{part}: {message}");
        }
    }

    #[test]
    fn an_identity_or_generated_parent_has_no_default_an_own_one_can_be_stored_as() {
        for source in [
            ValueSource::Identity(pbps_model::Identity::new(1, 1)),
            ValueSource::Generated(pbps_model::Generated {
                expression: "1".to_owned(),
                stored: true,
            }),
            ValueSource::None,
        ] {
            let mut after = read_back(None, None);
            after
                .tables
                .get_mut(&parent_name())
                .unwrap()
                .columns
                .get_mut("v")
                .unwrap()
                .value_source = source;
            refusal(vec![set(Some("5"))], &after)
                .expect("the engine keeps or refuses an own default here; it never reads it as the parent's");
        }
    }

    #[test]
    fn an_unrelated_parents_default_change_does_not_replace_an_own_one() {
        let other = TableName::new("app", "other");
        let mut after = read_back(Some("1"), None);
        let mut column = pbps_model::Column::new("integer".parse().unwrap());
        column.value_source = ValueSource::Default("5".to_owned());
        after
            .tables
            .entry(other.clone())
            .or_default()
            .columns
            .insert("v".into(), column);
        let elsewhere = Change::Column(ColumnChange::AlterColumnDefault {
            uid: "c_000002".parse().unwrap(),
            column: other.column("v"),
            from: None,
            to: Some("5".to_owned()),
        });
        refusal(vec![set(Some("(1)")), elsewhere.clone()], &after)
            .expect_err("another table's default does not take this partition's setting back");
        // Negative: the same change on the partition's own parent does.
        refusal(vec![set(Some("(1)")), parent_default("5")], &after)
            .expect("the partition's parent replaced it");
    }
}
