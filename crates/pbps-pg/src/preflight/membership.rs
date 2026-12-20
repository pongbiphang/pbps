//! Scalar validation reads the rows at the certified operation boundary,
//! using stored physical sources (DEC-2296.10). No SQL or ordering lives here.
use super::*;
use pbps_model::ColumnChange;
use pbps_model::PartitionChange;
use pbps_model::TableChange;
use pbps_model::{
    Uid,
    operation::Snapshot,
    physical_sources::{PhysicalSources, Source},
    plan_names::{At, Holder},
};
use std::cell::OnceCell;

fn unavailable(why: &str) -> DialectError {
    DialectError::Invalid {
        dialect: "postgres",
        message: why.into(),
    }
}
/// The physical projection of one pre-flight, built when first asked and
/// shared by every question. Building it walks the baseline and replays the
/// plan, so one per relation made a partition tree's cost quadratic.
pub(super) struct Physical<'a, 'p> {
    names: &'a PlanNames<'p>,
    before: Snapshot<'a>,
    built: OnceCell<Result<PhysicalSources<'p>, String>>,
    reach: OnceCell<writes::Reach>,
}

#[cfg(test)]
thread_local! {
    static BUILDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl<'a, 'p> Physical<'a, 'p> {
    pub(super) fn of(names: &'a PlanNames<'p>, before: Snapshot<'a>) -> Self {
        Self {
            names,
            before,
            built: OnceCell::new(),
            reach: OnceCell::new(),
        }
    }

    /// Why the rows the plan writes before `step` leave `change`'s question
    /// there uncounted, whichever way it would be counted (DEC-3442.13).
    pub(super) fn beyond(&self, step: usize, change: &Change) -> Option<&'static str> {
        let reach = self
            .reach
            .get_or_init(|| writes::Reach::of(self.names, self.before.schema));
        let referenced = if let Change::Constraint(ConstraintChange::AddForeignKey {
            constraint,
            ..
        }) = change
        {
            Some(&constraint.references_table)
        } else {
            None
        };
        let tables: Vec<TableName> = change
            .table()
            .into_iter()
            .chain(referenced)
            .map(|name| {
                self.names
                    .stored(name, At::Before(step))
                    .unwrap_or_else(|| name.clone())
            })
            .collect();
        let why = reach.beyond(step, &tables);
        // A delete also asks the rows that reference the one it removes.
        if matches!(change, Change::Row(RowChange::DeleteRow { .. })) {
            return why.or_else(|| reach.released(step, tables.first()?));
        }
        why
    }

    /// The schema and identities the plan was made against.
    pub(super) fn before(&self) -> Snapshot<'a> {
        self.before
    }

    /// Whether the plan attaches, detaches or drops a partition of `table`,
    /// as `step` names it. It reads the plan and the snapshot alone, so
    /// asking builds no projection.
    #[allow(clippy::wildcard_enum_match_arm)]
    pub(super) fn moves(&self, step: usize, table: &TableName) -> bool {
        let (names, before) = (self.names, self.before);
        let Some(parent) = owner(names, table, At::Before(step)) else {
            return false;
        };
        names.changes().iter().enumerate().any(|(at, p)| {
            let found = match &p.change {
                Change::Partition(PartitionChange::AttachPartition { parent, .. }) => {
                    owner(names, parent, At::Before(at))
                }
                Change::Partition(PartitionChange::DetachPartition { uid, .. })
                | Change::Table(TableChange::DropTable {
                    uid,
                    detach_from: Some(_),
                    ..
                }) => before
                    .ids
                    .tables
                    .get(uid)
                    .and_then(|n| before.schema.tables.get(n))
                    .and_then(|t| t.partition_of.as_ref())
                    .and_then(|p| before.ids.table_uid(&p.parent))
                    .cloned(),
                _ => None,
            };
            found.as_ref() == Some(&parent)
        })
    }

    fn projection(&self) -> Result<&PhysicalSources<'p>, DialectError> {
        self.built
            .get_or_init(|| {
                #[cfg(test)]
                BUILDS.with(|builds| builds.set(builds.get() + 1));
                PhysicalSources::of(self.names.clone(), self.before.schema, self.before.ids)
                    .map_err(|e| e.to_string())
            })
            .as_ref()
            .map_err(|e| unavailable(e))
    }
}

fn owner(names: &PlanNames<'_>, name: &TableName, at: At) -> Option<Uid> {
    match names.holder(name, at) {
        Holder::Tracked(u) => Some(u.clone()),
        Holder::Unmanaged | Holder::Vacant => None,
    }
}
/// None keeps the old probe byte-for-byte for a plan without this meeting.
#[allow(clippy::wildcard_enum_match_arm)]
pub(super) fn sources(
    physical: &Physical<'_, '_>,
    step: usize,
) -> Option<Result<Vec<ColumnRef>, DialectError>> {
    let names = physical.names;
    let change = &names.changes()[step].change;
    let column = match change {
        Change::Column(ColumnChange::AlterColumnType { column, .. })
        | Change::Column(ColumnChange::AlterColumnNullability {
            column,
            to_nullable: false,
            ..
        }) => column,
        _ => return None,
    };
    let tables = members(physical, step, &column.table)?;
    Some((|| {
        let tables = tables?;
        unchanged(physical, step, &tables.iter().collect::<Vec<_>>())?;
        tables
            .iter()
            .map(|table| {
                owner(names, table, At::Before(step)).ok_or_else(|| {
                    unavailable("a selected row contribution has no current table identity")
                })?;
                locate(physical, step, &table.column(&column.name))
            })
            .collect()
    })())
}

/// The relations `table`'s rows are in at `step`, `table` first, where the plan
/// attaches, detaches or drops a partition of it. `None` where none moves.
#[allow(clippy::wildcard_enum_match_arm)]
pub(super) fn members(
    physical: &Physical<'_, '_>,
    step: usize,
    table: &TableName,
) -> Option<Result<Vec<TableName>, DialectError>> {
    if !physical.moves(step, table) {
        return None;
    }
    Some((|| {
        let pbps_model::physical_sources::Located::Present(members) =
            physical.projection()?.members_at(table, At::Before(step))
        else {
            return Err(unavailable("the selected membership set is unavailable"));
        };
        let mut tables = vec![table.clone()];
        tables.extend(members);
        Ok(tables)
    })())
}

/// Where a column a member holds at `step` is stored now.
pub(super) fn locate(
    physical: &Physical<'_, '_>,
    step: usize,
    column: &ColumnRef,
) -> Result<ColumnRef, DialectError> {
    match physical.projection()?.source(column, At::Before(step)) {
        Source::Stored(source) => Ok(source),
        Source::Created { .. } => Err(unavailable(
            "the selected membership input is created by this plan and cannot be read before apply",
        )),
        Source::Retired | Source::Unavailable => Err(unavailable(
            "the selected membership input has no stored physical source",
        )),
    }
}
/// Physical continuity proves addresses, not the values after a rewrite.
/// Share this conservative rule with range scans; metadata probes stay separate.
/// The ordinary rows_after projection cannot respell recorded USING expressions
/// either (DEC-2296.11), so no second conversion projection is introduced here.
#[allow(clippy::wildcard_enum_match_arm)]
pub(super) fn unchanged(
    physical: &Physical<'_, '_>,
    step: usize,
    tables: &[&TableName],
) -> Result<(), DialectError> {
    let names = physical.names;
    // Rebuild phases deliberately have no ordinary PlanFacts row events.
    // Their later recertification cannot supply evidence to an earlier probe.
    if names.changes()[..step]
        .iter()
        .any(|p| p.change.pending_rebuild().is_some())
    {
        return Err(unavailable(
            "a preceding rebuild phase has values which cannot be evaluated before apply",
        ));
    }
    let facts = PlanFacts::of(names);
    let writers = facts
        .before(step)
        .events()
        .filter_map(|(at, event)| {
            let table = match event {
                Event::AlterColumnType { column, .. }
                | Event::AlterColumnExpression { column }
                | Event::RebuildEnumColumn { column }
                | Event::DropColumn { column, .. } => &column.table,
                Event::AddColumn { table, .. }
                | Event::AddComputedColumn { table, .. }
                | Event::DropComputedColumn { table, .. }
                | Event::InsertRow { table, .. }
                | Event::UpdateRow { table, .. }
                | Event::DeleteRow { table, .. } => table,
                Event::CreateTable { .. } => match &names.changes()[at].change {
                    Change::Table(TableChange::CreateTable {
                        beside_default: Some(default),
                        ..
                    }) => default,
                    _ => return None,
                },
                Event::DropTable { .. }
                | Event::RenameColumn { .. }
                | Event::AddForeignKey { .. }
                | Event::DropForeignKey { .. }
                | Event::AttachPartition { .. } => return None,
            };
            Some((at, table))
        })
        .collect::<Vec<_>>();
    if writers.is_empty() {
        return Ok(());
    }
    let reason = || {
        unavailable(
            "the selected contribution has preceding row writes or value changes which cannot be evaluated before apply",
        )
    };
    let physical = physical.projection()?;
    let mut reads = BTreeSet::new();
    for table in tables {
        reads.insert(owner(names, table, At::Before(step)).ok_or_else(reason)?);
        let pbps_model::physical_sources::Located::Present(members) =
            physical.members_at(table, At::Before(step))
        else {
            return Err(reason());
        };
        for member in members {
            reads.insert(owner(names, &member, At::Before(step)).ok_or_else(reason)?);
        }
    }
    for (at, table) in writers {
        let uid = owner(names, table, At::Before(at)).ok_or_else(reason)?;
        if reads.contains(&uid) {
            return Err(reason());
        }
        let pbps_model::physical_sources::Located::Present(members) =
            physical.members_at(table, At::Before(at))
        else {
            return Err(reason());
        };
        for member in members {
            if reads.contains(&owner(names, &member, At::Before(at)).ok_or_else(reason)?) {
                return Err(reason());
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use pbps_model::ColumnChange;
    use pbps_model::ConstraintChange;
    use pbps_model::PartitionChange;
    use pbps_model::PlannedChange;
    use pbps_model::RowChange;
    fn fixture(
        attaching: bool,
        move_first: bool,
    ) -> (
        pbps_model::Schema,
        pbps_model::IdsFile,
        pbps_model::IdsFile,
        Vec<pbps_model::PlannedChange>,
    ) {
        use pbps_model::{
            BoundDatum, Column, PartitionBound, PartitionBy, PartitionOf, PlannedChange, Table,
        };
        let p: TableName = "app.p".parse().unwrap();
        let a: TableName = "app.a".parse().unwrap();
        let b: TableName = "app.b".parse().unwrap();
        let mut parent = Table {
            partition_by: Some(PartitionBy {
                strategy: Default::default(),
                columns: vec!["k".into()],
                external: false,
            }),
            ..Default::default()
        };
        for c in ["k", "d"] {
            parent
                .columns
                .insert(c.into(), Column::new("bigint".parse().unwrap()));
        }
        let member = || Table {
            partition_of: Some(PartitionOf {
                parent: p.clone(),
                bound: PartitionBound::Range {
                    from: vec![BoundDatum::MinValue],
                    to: vec![BoundDatum::MaxValue],
                },
                columns: Default::default(),
            }),
            ..Default::default()
        };
        let mut schema = pbps_model::Schema::default();
        schema.tables.insert(p.clone(), parent.clone());
        schema.tables.insert(b.clone(), member());
        let mut ordinary = parent;
        ordinary.partition_by = None;
        schema
            .tables
            .insert(a.clone(), if attaching { ordinary } else { member() });
        let mut ids = pbps_model::IdsFile::default();
        for (id, n) in [
            ("t_aaaaaa", p.clone()),
            ("t_bbbbbb", a.clone()),
            ("t_cccccc", b),
        ] {
            ids.tables.insert(id.parse().unwrap(), n);
        }
        for (id, n) in [("c_aaaaaa", p.column("k")), ("c_bbbbbb", p.column("d"))] {
            ids.columns.insert(id.parse().unwrap(), n);
        }
        let mut after = ids.clone();
        let ordinary_ids = [("c_cccccc", a.column("k")), ("c_dddddd", a.column("d"))];
        for (id, n) in ordinary_ids {
            if attaching {
                ids.columns.insert(id.parse().unwrap(), n);
            } else {
                after.columns.insert(id.parse().unwrap(), n);
            }
        }
        let c = Change::Column(ColumnChange::AlterColumnType {
            uid: "c_bbbbbb".parse().unwrap(),
            column: p.column("d"),
            from: "bigint".parse().unwrap(),
            to: "smallint".parse().unwrap(),
            from_nullable: true,
            to_nullable: true,
            from_collation: None,
            to_collation: None,
            through_external_partitions: false,
            using: None,
        });
        let m = if attaching {
            Change::Partition(PartitionChange::AttachPartition {
                uid: "t_bbbbbb".parse().unwrap(),
                table: a,
                parent: p.clone(),
                bound: PartitionBound::Default,
                key: vec![],
                shape: Box::new(member()),
                rehearsal: None,
            })
        } else {
            Change::Partition(PartitionChange::DetachPartition {
                uid: "t_bbbbbb".parse().unwrap(),
                table: a,
                parent: p.clone(),
                names: vec![],
                shape: Box::new({
                    let mut t = schema.tables[&p].clone();
                    t.partition_by = None;
                    t
                }),
            })
        };
        let steps = if move_first { vec![m, c] } else { vec![c, m] }
            .into_iter()
            .map(PlannedChange::new)
            .collect();
        (schema, ids, after, steps)
    }
    // Exercise the public preflight entry, including its single RLS wrapper.
    fn scalar(
        names: &PlanNames<'_>,
        step: usize,
        before: Snapshot<'_>,
    ) -> Option<Result<Vec<Probe>, DialectError>> {
        let _selected = sources(&Physical::of(names, before), step)?;
        let report = crate::Postgres::new().preflight_with_sources(
            names,
            &pbps_model::Partitions::of(before.schema).renamed(names),
            before,
        );
        Some(if report.unchecked.is_empty() {
            Ok(report
                .probes
                .into_iter()
                .filter(|p| {
                    p.description.contains("the conversion")
                        || p.description.contains("existing NULLs")
                })
                .collect())
        } else {
            Err(unavailable(&report.unchecked[0].reason))
        })
    }
    #[test]
    fn scalar_probes_select_only_the_members_present_at_their_operation() {
        for attaching in [false, true] {
            for move_first in [false, true] {
                let (schema, ids, after, steps) = fixture(attaching, move_first);
                let names = PlanNames::of(&steps, &after).unwrap();
                let probes = scalar(
                    &names,
                    usize::from(move_first),
                    Snapshot {
                        schema: &schema,
                        ids: &ids,
                    },
                )
                .unwrap()
                .unwrap();
                assert_eq!(probes.len(), 1);
                // The pour reads each selected relation, and asks row security
                // of each.
                let pour = probes[0].pour.as_ref().expect("poured");
                let sql = &pour.rows;
                assert!(
                    sql.contains("ONLY \"app\".\"p\"") && sql.contains("ONLY \"app\".\"b\""),
                    "{sql}"
                );
                assert_eq!(
                    sql.contains("ONLY \"app\".\"a\""),
                    attaching == move_first,
                    "{attaching}/{move_first}: {sql}"
                );
                if attaching == move_first {
                    assert!(
                        pour.batches
                            .contains("row_security_active(E'\"app\".\"a\"'::pg_catalog.regclass)"),
                        "{}",
                        pour.batches
                    );
                }
            }
        }
    }
    #[test]
    fn an_unavailable_physical_contribution_does_not_become_an_empty_probe() {
        let (schema, mut ids, after, steps) = fixture(true, true);
        ids.tables.remove(&"t_bbbbbb".parse().unwrap());
        let names = PlanNames::of(&steps, &after).unwrap();
        assert!(
            scalar(
                &names,
                1,
                Snapshot {
                    schema: &schema,
                    ids: &ids
                }
            )
            .unwrap()
            .is_err()
        );
    }
    #[test]
    fn empty_membership_is_known_and_ordinary_probe_bytes_are_preserved() {
        let (mut schema, mut ids, after, steps) = fixture(true, false);
        schema.tables.remove(&"app.b".parse().unwrap());
        ids.tables.remove(&"t_cccccc".parse().unwrap());
        let names = PlanNames::of(&steps, &after).unwrap();
        let before = Snapshot {
            schema: &schema,
            ids: &ids,
        };
        let selected = sources(&Physical::of(&names, before), 0).unwrap().unwrap();
        assert_eq!(selected.len(), 1);
        assert_eq!(selected[0].table, "app.p".parse().unwrap());
        let ordinary = &steps[..1];
        let names = PlanNames::of(ordinary, &after).unwrap();
        let pg = crate::Postgres::new();
        let partitions = pbps_model::Partitions::of(&schema).renamed(&names);
        assert!(sources(&Physical::of(&names, before), 0).is_none());
        let old = pg.preflight_with(&names, &partitions);
        let new = pg.preflight_with_sources(&names, &partitions, before);
        assert_eq!(format!("{old:?}"), format!("{new:?}"));
    }
    #[test]
    fn selected_inputs_with_row_writes_are_unchecked_and_a_using_reads_each_of_them() {
        for using in [false, true] {
            let (schema, ids, after, mut steps) = fixture(true, true);
            if using {
                let Change::Column(ColumnChange::AlterColumnType { using, .. }) =
                    &mut steps[1].change
                else {
                    panic!()
                };
                *using = Some("d::smallint".into());
            } else {
                steps.insert(
                    1,
                    pbps_model::PlannedChange::new(Change::Row(RowChange::DeleteRow {
                        table: "app.p".parse().unwrap(),
                        key_column: "k".into(),
                        key: "1".into(),
                        row: Default::default(),
                        key_type: None,
                        cause: pbps_model::change::DeleteCause::Undeclared,
                        dropped: Default::default(),
                        types: Default::default(),
                        after_types: Default::default(),
                    })),
                );
            }
            let names = PlanNames::of(&steps, &after).unwrap();
            let report = crate::Postgres::new().preflight_with_sources(
                &names,
                &pbps_model::Partitions::of(&schema).renamed(&names),
                Snapshot {
                    schema: &schema,
                    ids: &ids,
                },
            );
            if using {
                assert!(
                    report
                        .probes
                        .iter()
                        .any(|p| p.pour.as_ref().is_some_and(|pour| {
                            pour.rows.contains("SELECT (d::smallint) FROM (SELECT ")
                                && pour.rows.contains(") AS \"p\"")
                        })),
                    "{report:#?}"
                );
                continue;
            }
            assert!(
                report
                    .unchecked
                    .iter()
                    .any(|u| u.reason.contains("preceding row writes")),
                "{report:?}"
            );
            assert!(
                !report
                    .probes
                    .iter()
                    .any(|p| p.description.contains("cannot become"))
            );
        }
    }
    /// `steps` with a check on the parent reading `k`, which no step changes.
    fn checking(
        mut steps: Vec<pbps_model::PlannedChange>,
    ) -> (Vec<pbps_model::PlannedChange>, pbps_dialect::ApplyFacts) {
        let at = steps.len();
        steps.push(pbps_model::PlannedChange::new(Change::Constraint(
            ConstraintChange::AddCheck {
                table: "app.p".parse().unwrap(),
                name: "p_check".into(),
                constraint: pbps_model::CheckConstraint {
                    expression: "k > 0".into(),
                },
            },
        )));
        let reads = pbps_dialect::ReadSet {
            columns: ["k".into()].into(),
            ..Default::default()
        };
        let facts = pbps_dialect::ApplyFacts {
            reads: [(at, Ok(reads))].into(),
            ..Default::default()
        };
        (steps, facts)
    }

    #[test]
    fn a_key_over_a_moving_tree_reads_the_tables_the_tree_holds_at_its_step() {
        let parent: pbps_model::TableName = "app.p".parse().unwrap();
        let unique = |column: &str| {
            PlannedChange::new(Change::Constraint(ConstraintChange::AddUnique {
                table: parent.clone(),
                name: "uq".into(),
                constraint: pbps_model::UniqueConstraint {
                    columns: vec![column.into()],
                    storage_parameters: Default::default(),
                    filegroup: None,
                },
                clustered: false,
            }))
        };
        let asked = |steps: &[PlannedChange], after: &pbps_model::IdsFile, before: Snapshot<'_>| {
            let names = PlanNames::of(steps, after).unwrap();
            crate::Postgres::new().preflight_with_sources(
                &names,
                &pbps_model::Partitions::of(before.schema).renamed(&names),
                before,
            )
        };
        for attaching in [false, true] {
            let (schema, ids, after, mut steps) = fixture(attaching, true);
            let before = Snapshot {
                schema: &schema,
                ids: &ids,
            };
            // The move, then a key over a column no step changes.
            steps.truncate(1);
            steps.push(unique("k"));
            let report = asked(&steps, &after, before);
            let probe = report
                .probes
                .iter()
                .find(|p| p.description.contains("uq"))
                .unwrap_or_else(|| panic!("{report:#?}"));
            let sql = &probe.sql;
            assert!(probe.pour.is_none(), "{report:#?}");
            assert!(sql.contains("ONLY \"app\".\"b\""), "{attaching}: {sql}");
            assert_eq!(
                sql.contains("ONLY \"app\".\"a\""),
                attaching,
                "{attaching}: {sql}"
            );
            // Negative: with no move the stored table is counted as before.
            steps.remove(0);
            let report = asked(&steps, &after, before);
            assert!(
                report
                    .probes
                    .iter()
                    .any(|p| p.sql.contains("AS c)") || p.sql.contains("\"app\".\"p\" AS c")),
                "{report:#?}"
            );
        }
        // Negative: where a step also changes what the key reads, no count.
        let (schema, ids, after, mut steps) = fixture(false, false);
        steps.push(unique("d"));
        let report = asked(
            &steps,
            &after,
            Snapshot {
                schema: &schema,
                ids: &ids,
            },
        );
        assert!(
            report.unchecked.iter().any(|u| u
                .reason
                .contains("a partition moves and an earlier step changes what it reads")),
            "{report:#?}"
        );
    }
    #[test]
    fn a_replayed_check_asks_row_security_of_the_relations_it_reads() {
        for moving in [true, false] {
            let (schema, ids, after, mut steps) = fixture(true, true);
            // The attach alone, or nothing at all, before the check.
            steps.truncate(usize::from(moving));
            let (steps, facts) = checking(steps);
            let names = PlanNames::of(&steps, &after).unwrap();
            let report = crate::Postgres::new().preflight_with_facts(
                &names,
                &pbps_model::Partitions::of(&schema).renamed(&names),
                Some(Snapshot {
                    schema: &schema,
                    ids: &ids,
                }),
                &facts,
            );
            let sql = &report
                .probes
                .iter()
                .find(|p| p.description.contains("p_check"))
                .unwrap_or_else(|| panic!("{report:#?}"))
                .sql;
            // The parent, its partition and the table the plan attaches.
            let relations = if moving { 3 } else { 1 };
            assert_eq!(
                sql.matches("row_security_active(").count(),
                relations,
                "{sql}"
            );
        }
    }

    #[test]
    fn a_preflight_builds_the_physical_projection_once() {
        let (mut schema, mut ids, mut after, mut steps) = fixture(true, true);
        // An earlier value change elsewhere, so that `unchanged` projects too.
        let u: TableName = "app.unrelated".parse().unwrap();
        schema
            .tables
            .insert(u.clone(), pbps_model::Table::default());
        for held in [&mut ids, &mut after] {
            held.tables.insert("t_dddddd".parse().unwrap(), u.clone());
            held.columns
                .insert("c_ffffff".parse().unwrap(), u.column("d"));
        }
        steps.insert(
            0,
            pbps_model::PlannedChange::new(Change::Column(ColumnChange::AlterColumnExpression {
                uid: "c_ffffff".parse().unwrap(),
                column: u.column("d"),
                from: "1".into(),
                to: "2".into(),
            })),
        );
        let (steps, facts) = checking(steps);
        let names = PlanNames::of(&steps, &after).unwrap();
        let partitions = pbps_model::Partitions::of(&schema).renamed(&names);
        let before = Snapshot {
            schema: &schema,
            ids: &ids,
        };
        // Choosing what to ask the engine about reads the plan alone.
        BUILDS.with(|builds| builds.set(0));
        assert_eq!(
            super::super::replay::asks(&names, &partitions, Some(before)).len(),
            1
        );
        assert_eq!(BUILDS.with(std::cell::Cell::get), 0);
        let report =
            crate::Postgres::new().preflight_with_facts(&names, &partitions, Some(before), &facts);
        // The pour over several relations: the members, their stored columns,
        // the earlier change and the copy's own read all asked.
        assert!(
            report.probes.iter().any(|p| p
                .pour
                .as_ref()
                .is_some_and(|pour| pour.rows.contains("UNION ALL"))),
            "{report:#?}"
        );
        assert_eq!(BUILDS.with(std::cell::Cell::get), 1);
    }
    #[test]
    fn prior_source_value_rewrites_are_unchecked_and_later_ones_are_not_borrowed() {
        let (schema, ids, after, steps) = fixture(true, true);
        let a: TableName = "app.a".parse().unwrap();
        let rewrites = [
            Change::Column(ColumnChange::AlterColumnType {
                uid: "c_dddddd".parse().unwrap(),
                column: a.column("d"),
                from: "integer".parse().unwrap(),
                to: "bigint".parse().unwrap(),
                from_nullable: true,
                to_nullable: true,
                from_collation: None,
                to_collation: None,
                through_external_partitions: false,
                using: Some("coalesce(d,0)".into()),
            }),
            Change::Column(ColumnChange::AlterColumnExpression {
                uid: "c_dddddd".parse().unwrap(),
                column: a.column("d"),
                from: "k".into(),
                to: "k+1".into(),
            }),
            Change::Column(ColumnChange::AddColumn {
                uid: "c_eeeeee".parse().unwrap(),
                table: a.clone(),
                name: "x".into(),
                column: Box::new(pbps_model::Column {
                    value_source: ValueSource::Default("1".into()),
                    ..pbps_model::Column::new("integer".parse().unwrap())
                }),
            }),
        ];
        for change in rewrites {
            for earlier in [false, true] {
                let rewrite = pbps_model::PlannedChange::new(change.clone());
                let input = if earlier {
                    vec![rewrite, steps[0].clone(), steps[1].clone()]
                } else {
                    vec![steps[1].clone(), rewrite, steps[0].clone()]
                };
                let names = PlanNames::of(&input, &after).unwrap();
                let before = Snapshot {
                    schema: &schema,
                    ids: &ids,
                };
                let result =
                    sources(&Physical::of(&names, before), if earlier { 2 } else { 0 }).unwrap();
                assert_eq!(result.is_err(), earlier, "{change:?}: {result:?}");
            }
        }
    }
    #[test]
    fn unrelated_rewrites_and_default_metadata_do_not_hide_known_sources() {
        let (mut schema, mut ids, mut after, mut steps) = fixture(true, true);
        let u: TableName = "app.unrelated".parse().unwrap();
        schema
            .tables
            .insert(u.clone(), pbps_model::Table::default());
        ids.tables.insert("t_dddddd".parse().unwrap(), u.clone());
        after.tables.insert("t_dddddd".parse().unwrap(), u.clone());
        ids.columns
            .insert("c_ffffff".parse().unwrap(), u.column("d"));
        after
            .columns
            .insert("c_ffffff".parse().unwrap(), u.column("d"));
        for table in [u, "app.a".parse().unwrap()] {
            let change = if table.name == "unrelated" {
                Change::Column(ColumnChange::AlterColumnExpression {
                    uid: "c_ffffff".parse().unwrap(),
                    column: table.column("d"),
                    from: "1".into(),
                    to: "2".into(),
                })
            } else {
                Change::Column(ColumnChange::AlterColumnDefault {
                    uid: "c_dddddd".parse().unwrap(),
                    column: table.column("d"),
                    from: None,
                    to: Some("1".into()),
                })
            };
            steps.insert(0, pbps_model::PlannedChange::new(change));
        }
        let names = PlanNames::of(&steps, &after).unwrap();
        assert!(
            sources(
                &Physical::of(
                    &names,
                    Snapshot {
                        schema: &schema,
                        ids: &ids
                    }
                ),
                3
            )
            .unwrap()
            .is_ok()
        );
    }
    #[test]
    fn rebuild_copy_prefixes_never_supply_stored_value_evidence() {
        let (schema, ids, _, _) = fixture(true, true);
        let p: TableName = "app.p".parse().unwrap();
        let a: TableName = "app.a".parse().unwrap();
        let copy = Change::Partition(PartitionChange::CopyTableRows(Box::new(
            pbps_model::CopyTableRows {
                source: pbps_model::RebuildRelation {
                    uid: "t_aaaaaa".parse().unwrap(),
                    name: p.clone(),
                },
                target: pbps_model::RebuildRelation {
                    uid: "t_bbbbbb".parse().unwrap(),
                    name: a.clone(),
                },
                columns: ["k", "d"]
                    .into_iter()
                    .map(|c| pbps_model::CopyColumn {
                        source: Some(pbps_model::CopySource {
                            column: p.column(c),
                            ty: "bigint".parse().unwrap(),
                            collation: None,
                        }),
                        target: a.column(c),
                        cast: "bigint".parse().unwrap(),
                        collation: None,
                        stages: vec![],
                    })
                    .collect(),
                source_partitions: vec![pbps_model::RebuildRelation {
                    uid: "t_cccccc".parse().unwrap(),
                    name: "app.b".parse().unwrap(),
                }],
                target_partitions: vec![],
                max_rows: 32,
            },
        )));
        let input = [pbps_model::PlannedChange::new(copy)];
        let names = PlanNames::of(&input, &ids).unwrap();
        let before = Snapshot {
            schema: &schema,
            ids: &ids,
        };
        assert!(unchanged(&Physical::of(&names, before), 0, &[&a]).is_ok());
        assert!(
            unchanged(&Physical::of(&names, before), 1, &[&a])
                .unwrap_err()
                .to_string()
                .contains("preceding rebuild phase")
        );
    }
}
