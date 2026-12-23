//! A new relation's name exists before its generated expressions bind
//! (DEC-1503.1). All callers lower these same typed parts.
//!
//! The resolver's scratch reconstruction splits every new table
//! (DEC-2389.1): the bare table, then each foreign key, default, check and
//! index that holds an expression, and a partition's own default, as a part
//! of its own, so that the constraints on the parts, and nothing else, decide
//! the order they compile in. What holds no expression stays with the table:
//! it names nothing a module could bind, and it is there when the table is.

use pbps_dialect::DialectError;
use pbps_model::ColumnChange;
use pbps_model::ConstraintChange;
use pbps_model::IndexChange;
use pbps_model::TableChange;
use pbps_model::TablePropertyChange;
use pbps_model::{Change, ColumnName, ColumnRef, IdsFile, ModuleId, ValueSource};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

/// Partition key columns belong to CREATE; their defaults/keys need not.
pub(crate) fn inline(
    name: &pbps_model::TableName,
    table: &pbps_model::Table,
) -> pbps_dialect::creation::Inline {
    let mut inline = pbps_dialect::creation::Inline::default();
    for (column, spec) in &table.columns {
        if matches!(spec.value_source, ValueSource::Identity(_)) {
            inline.column_not_null.insert(
                column.clone(),
                "PostgreSQL identity needs NOT NULL in its column installation",
            );
        }
    }
    // A sub-partition inherits these columns; only locally declared columns
    // can be extracted from this CREATE. The model's ancestry owns the rest.
    for column in table
        .partition_by
        .iter()
        .flat_map(|key| &key.columns)
        .filter(|c| table.columns.contains_key(*c))
    {
        inline.column(
            name,
            column,
            "PostgreSQL PARTITION BY needs its partition-key columns",
        );
    }
    inline
}

pub(crate) fn parts(
    change: &Change,
    ids: &IdsFile,
    functions: &[ModuleId],
    needs_complete_shape: bool,
    version: Option<i64>,
    scratch: bool,
) -> Result<Option<Vec<Change>>, DialectError> {
    parts_in(
        change,
        ids,
        functions,
        needs_complete_shape,
        version,
        scratch,
        &mut Default::default(),
    )
}

pub(crate) fn demanded(
    change: &Change,
    ids: &IdsFile,
    functions: &[ModuleId],
    needs_complete_shape: bool,
    version: Option<i64>,
    demand: &mut pbps_dialect::creation::Demand,
) -> Result<Option<Vec<Change>>, DialectError> {
    parts_in(
        change,
        ids,
        functions,
        needs_complete_shape,
        version,
        demand.scratch,
        demand,
    )
}
fn parts_in(
    change: &Change,
    ids: &IdsFile,
    functions: &[ModuleId],
    needs_complete_shape: bool,
    version: Option<i64>,
    scratch: bool,
    demand: &mut pbps_dialect::creation::Demand,
) -> Result<Option<Vec<Change>>, DialectError> {
    let Change::Table(TableChange::CreateTable {
        uid,
        name,
        table,
        beside_default,
        moves_at_most,
    }) = change
    else {
        return Ok(None);
    };
    // Clamp against the same required group before full-shape selection; a
    // held earlier demand must not absorb another demand's legal late suffix.
    demand.resolve_suffix(name, table);
    let ordinary_columns = demand.columns.clone();
    // The text is read once, not once for every function of the plan (#3623).
    let calls = |text: &str| {
        let names = super::Mentions::of(text);
        functions.iter().any(|id| {
            pbps_dialect::TextNames::may_call(&names, id.name()) && super::may_call(text, id.name())
        })
    };
    let calling = table.columns.iter().position(|(column, c)| {
        demand.columns.contains(column)
            || matches!(&c.value_source,
        ValueSource::Generated(g) if !demand.inline.keeps_generation(name,column) && (calls(&g.expression) || demand.generation.contains(column)))
    });
    // A table that generates nothing from a planned function is split only
    // on scratch, and then there is no suffix.
    let partition_default = table
        .partition_of
        .iter()
        .flat_map(|of| &of.columns)
        .any(|(column, own)| own.default.is_some() && demand.wants_default(column));
    let Some(cut) = calling.or((scratch || partition_default).then_some(table.columns.len()))
    else {
        return Ok(None);
    };
    let suffix: Vec<_> = table.columns.keys().skip(cut).cloned().collect();
    // The same input graph decides whether the suffix needs placeholders
    // and which prefix/suffix expressions lose an input when it is extracted.
    let positions: BTreeMap<_, _> = table
        .columns
        .keys()
        .enumerate()
        .map(|(at, c)| (c, at))
        .collect();
    let mut consumers: BTreeMap<_, BTreeSet<_>> = BTreeMap::new();
    let mut later_input = false;
    for (generated, spec) in &table.columns {
        if let ValueSource::Generated(g) = &spec.value_source {
            for input in table
                .columns
                .keys()
                .filter(|c| super::may_read(&g.expression, c.raw()))
            {
                later_input |= positions[input] >= cut.max(positions[generated] + 1);
                consumers.entry(input).or_default().insert(generated);
            }
        }
    }
    let required = inline(name, table);
    let partition_key = required.holds_columns(name, suffix.iter())
        || demand.inline.holds_columns(name, suffix.iter());
    let full_shape = partition_key
        || needs_complete_shape
        || suffix.iter().any(|c| demand.required_columns.contains(c));
    let placeholder = full_shape || later_input;
    let ordinary_demand = !demand.columns.is_empty();
    let held = placeholder && version.is_none_or(|v| v < super::SET_EXPRESSION_ARRIVED_IN);
    if held
        && ((ordinary_demand
            && table
                .columns
                .values()
                .any(|c| matches!(c.value_source, ValueSource::Generated(_))))
            || !demand.generation.is_empty()
            || (!demand.required_columns.is_empty()
                && table
                    .columns
                    .values()
                    .any(|c| matches!(c.value_source, ValueSource::Generated(_)))))
    {
        return Err(DialectError::Unsupported { dialect: "postgres", feature: "the demanded generation needs a complete-table placeholder and SET EXPRESSION, unavailable before PostgreSQL 17".into() });
    }
    if held && !scratch {
        return Ok(None);
    }
    // Scratch keeps such a table whole, as it always has, and only the
    // function its generation calls holds it back.
    let (cut, suffix, placeholder) = if held {
        (table.columns.len(), Vec::new(), false)
    } else {
        (cut, suffix, placeholder)
    };
    // Only this recipe chooses the columns that portable extraction may
    // move. Whole-row and partition requirements retain the physical group;
    // known column prerequisites can follow their actual AddColumn boundary.
    // Partition keys have already clamped the physical suffix; their placeholder
    // requirement does not pull an unrelated later ordinary demand into CREATE.
    demand.columns = if ordinary_demand && !needs_complete_shape && !held {
        ordinary_columns
    } else {
        BTreeSet::new()
    };
    let pending: BTreeSet<ColumnName> = if placeholder {
        let mut pending = demand.columns.clone();
        pending.extend(table.columns.iter().filter_map(|(column, spec)| {
            matches!(&spec.value_source, ValueSource::Generated(g)
                if !demand.inline.keeps_generation(name,column) && (calls(&g.expression) || demand.generation.contains(column)))
            .then_some(column.clone())
        }));
        let mut queue: VecDeque<_> = pending.iter().cloned().collect();
        while let Some(input) = queue.pop_front() {
            for generated in consumers.get(&input).into_iter().flatten() {
                if pending.insert((*generated).clone()) {
                    queue.push_back((*generated).clone());
                }
            }
        }
        pending
    } else {
        suffix.into_iter().collect()
    };
    let late_column = |column: &ColumnName| pending.contains(column);
    let late_text = |text: &str| {
        scratch
            || calls(text)
            || pending.iter().any(|c| super::may_read(text, c.raw()))
            || (super::names_table(text, name) && !super::table_name_only(text, name))
    };
    let column_uid = |column: &ColumnName| {
        ids.column_uid(&name.column(column))
            .cloned()
            .ok_or_else(|| DialectError::Invalid {
                dialect: "postgres",
                message: format!(
                    "{} has no recorded column identity for its creation parts",
                    name.column(column).shown()
                ),
            })
    };
    let mut bare = (**table).clone();
    let mut tail = Vec::new();
    if placeholder {
        for (column, spec) in &mut bare.columns {
            if let ValueSource::Generated(g) = &mut spec.value_source
                && late_column(column)
            {
                let from = crate::emit::generation_placeholder(&spec.ty)?;
                tail.push(Change::Column(ColumnChange::AlterColumnExpression {
                    uid: column_uid(column)?,
                    column: ColumnRef::new(name.clone(), column.clone()),
                    from: from.clone(),
                    to: std::mem::replace(&mut g.expression, from),
                }));
            }
        }
    } else {
        let columns = std::mem::take(&mut bare.columns);
        for (at, (column, spec)) in columns.into_iter().enumerate() {
            if at < cut {
                bare.columns.insert(column, spec);
            } else {
                tail.push(Change::Column(ColumnChange::AddColumn {
                    uid: column_uid(&column)?,
                    table: name.clone(),
                    name: column,
                    column: Box::new(spec),
                }));
            }
        }
    }
    // Prefix-only validators already have their inputs in CREATE. Splitting
    // them would add statements without exposing another needed name.
    if bare.primary_key.as_ref().is_some_and(|key| {
        !demand
            .inline
            .keeps_part(name, &pbps_model::operation::PartKey::PrimaryKey)
            && key.columns.iter().any(&late_column)
    }) {
        tail.push(Change::Constraint(ConstraintChange::SetPrimaryKey {
            table: name.clone(),
            from: None,
            to: bare.primary_key.take(),
            nonclustered: !table.primary_key_is_clustered(),
        }));
    }
    for (key, constraint) in std::mem::take(&mut bare.unique) {
        if !demand
            .inline
            .keeps_part(name, &pbps_model::operation::PartKey::Unique(key.clone()))
            && constraint.columns.iter().any(&late_column)
        {
            tail.push(Change::Constraint(ConstraintChange::AddUnique {
                table: name.clone(),
                clustered: table.unique_is_clustered(key.raw()),
                name: key,
                constraint,
            }));
        } else {
            bare.unique.insert(key, constraint);
        }
    }
    // The differ already separates foreign keys from every new table.
    for (key, constraint) in std::mem::take(&mut bare.foreign_keys) {
        if demand.inline.keeps_part(
            name,
            &pbps_model::operation::PartKey::ForeignKey(key.clone()),
        ) {
            bare.foreign_keys.insert(key, constraint);
        } else {
            tail.push(Change::Constraint(ConstraintChange::AddForeignKey {
                table: name.clone(),
                name: key,
                constraint: Box::new(constraint),
            }));
        }
    }
    for (key, constraint) in std::mem::take(&mut bare.checks) {
        if !demand
            .inline
            .keeps_part(name, &pbps_model::operation::PartKey::Check(key.clone()))
            && late_text(&constraint.expression)
        {
            tail.push(Change::Constraint(ConstraintChange::AddCheck {
                table: name.clone(),
                name: key,
                constraint,
            }));
        } else {
            bare.checks.insert(key, constraint);
        }
    }
    for (key, index) in std::mem::take(&mut bare.indexes) {
        let deferred = index.columns.iter().any(|c| {
            c.key.column().is_some_and(late_column) || c.key.expression().is_some_and(late_text)
        }) || index.include.iter().any(&late_column)
            || index.filter.as_deref().is_some_and(late_text);
        if deferred
            && !demand
                .inline
                .keeps_part(name, &pbps_model::operation::PartKey::Index(key.clone()))
        {
            tail.push(Change::Index(IndexChange::AddIndex {
                table: name.clone(),
                clustered: table.index_is_clustered(key.raw()),
                name: key,
                index: Box::new(index),
                rehearsal: None,
            }));
        } else {
            bare.indexes.insert(key, index);
        }
    }
    let identity_late = match &bare.replica_identity {
        Some(pbps_model::ReplicaIdentity::Index(target)) => !bare.indexes.contains_key(target),
        Some(pbps_model::ReplicaIdentity::Unique(target)) => !bare.unique.contains_key(target),
        Some(pbps_model::ReplicaIdentity::PrimaryKey) => bare.primary_key.is_none(),
        None | Some(pbps_model::ReplicaIdentity::Full | pbps_model::ReplicaIdentity::Nothing) => {
            false
        }
    };
    if identity_late {
        tail.push(Change::TableProperty(
            TablePropertyChange::SetReplicaIdentity {
                uid: uid.clone(),
                table: name.clone(),
                to: bare.replica_identity.take(),
            },
        ));
    }
    for (column, spec) in &mut bare.columns {
        if let ValueSource::Default(text) = &mut spec.value_source
            && (scratch || calls(text))
            && !demand.inline.keeps_default(name, column)
        {
            let to = std::mem::take(text);
            spec.value_source = ValueSource::None;
            tail.push(Change::Column(ColumnChange::AlterColumnDefault {
                // Scratch has no use for a recorded identity, and a table
                // given none is still reconstructed.
                uid: if scratch {
                    ids.column_uid(&name.column(column))
                        .cloned()
                        .unwrap_or_else(|| uid.clone())
                } else {
                    column_uid(column)?
                },
                column: name.column(column),
                from: None,
                to: Some(to),
            }));
        }
    }
    // A partition's own default is set after its parent's, which reaches
    // every partition (DEC-1578.1), so it is a part of its own too.
    for (column, own) in bare.partition_of.iter_mut().flat_map(|of| &mut of.columns) {
        if (scratch || demand.wants_default(column) || own.default.as_deref().is_some_and(calls))
            && !demand.inline.keeps_default(name, column)
            && let Some(default) = own.default.take()
        {
            tail.push(Change::Column(ColumnChange::AlterColumnDefault {
                uid: uid.clone(),
                column: name.column(column),
                from: None,
                to: Some(default),
            }));
        }
    }

    if scratch {
        // Peers keep the order the declarations give them (DEC-2389.1).
        let kinds = |part: &Change| {
            [
                matches!(
                    part,
                    Change::Column(ColumnChange::AddColumn { .. })
                        | Change::Column(ColumnChange::AlterColumnExpression { .. })
                ),
                matches!(
                    part,
                    Change::Constraint(ConstraintChange::SetPrimaryKey { .. })
                        | Change::Constraint(ConstraintChange::AddUnique { .. })
                ),
                matches!(
                    part,
                    Change::Constraint(ConstraintChange::AddForeignKey { .. })
                ),
                matches!(
                    part,
                    Change::Column(ColumnChange::AlterColumnDefault { .. })
                ),
                matches!(part, Change::Constraint(ConstraintChange::AddCheck { .. })),
                matches!(part, Change::Index(IndexChange::AddIndex { .. })),
            ]
            .iter()
            .position(|kind| *kind)
            .unwrap_or(6)
        };
        tail.sort_by_key(kinds);
    }
    let mut parts = vec![Change::Table(TableChange::CreateTable {
        uid: uid.clone(),
        name: name.clone(),
        table: Box::new(bare),
        beside_default: beside_default.clone(),
        moves_at_most: *moves_at_most,
    })];
    parts.extend(tail);
    demand.inline.check(&parts, "postgres")?;
    Ok(Some(parts))
}

#[cfg(test)]
mod lifetime_tests {
    use super::*;
    use pbps_dialect::Dialect;
    use pbps_model::operation::{
        Incarnation, Lifetime, Operations, PlanOwners, Snapshot, effects, expression_key,
    };
    use pbps_model::plan_names::PlanNames;
    use pbps_model::{Column, Generated, PlannedChange, Schema, Table, TableName, Uid};

    /// The facts of a complete-table creation whose generated `g` takes
    /// `text` through the placeholder recipe, and the order's violations.
    fn placeholder_facts(
        text: &str,
    ) -> (
        Vec<pbps_model::operation::Effects>,
        pbps_model::operation::ObjectKey,
        usize,
    ) {
        let name: TableName = "app.t".parse().unwrap();
        let uid: Uid = "t_aaaaaa".parse().unwrap();
        let generated: Uid = "c_aaaaab".parse().unwrap();
        let mut table = Table::default();
        let input = Column::new("integer".parse().unwrap());
        table.columns.insert("a".into(), input.clone());
        table.columns.insert(
            "g".into(),
            Column {
                value_source: ValueSource::Generated(Generated {
                    expression: text.into(),
                    stored: true,
                }),
                ..input
            },
        );
        let mut ids = IdsFile::default();
        ids.tables.insert(uid.clone(), name.clone());
        ids.columns
            .insert("c_aaaaaa".parse().unwrap(), name.column("a"));
        ids.columns.insert(generated.clone(), name.column("g"));
        let create = Change::Table(TableChange::CreateTable {
            uid,
            name: name.clone(),
            table: Box::new(table.clone()),
            beside_default: None,
            moves_at_most: None,
        });
        let mut demand = pbps_dialect::creation::Demand::default();
        demand.generation.insert("g".into());
        let parts = demanded(&create, &ids, &[], true, Some(180_000), &mut demand)
            .unwrap()
            .unwrap();
        assert!(
            matches!(parts.as_slice(), [Change::Table(TableChange::CreateTable { .. }), Change::Column(ColumnChange::AlterColumnExpression { from, to, .. })] if to == text)
        );
        let steps: Vec<_> = parts.into_iter().map(PlannedChange::new).collect();
        let ops = Operations::of_plan(&steps);
        let mut schema = Schema::default();
        schema.tables.insert(name, table);
        let before = Snapshot {
            schema: &Default::default(),
            ids: &Default::default(),
        };
        let after = Snapshot {
            schema: &schema,
            ids: &ids,
        };
        let owners = PlanOwners::new(PlanNames::of(&steps, &ids).unwrap(), before.ids, after.ids);
        let pg = crate::Postgres::new();
        let facts: Vec<_> = ops
            .iter()
            .map(|op| {
                let engine = pg
                    .engine_effects(op, &owners, before, after, None, &Default::default())
                    .unwrap();
                effects(op, &owners, before, after).unwrap().merged(engine)
            })
            .collect();
        let baseline = pbps_diff::order::Baseline::of(before, &owners).unwrap();
        let violations =
            pbps_diff::order::verify(ops.as_slice(), &facts, &baseline, &Default::default());
        (facts, expression_key(&generated), violations.len())
    }

    #[test]
    fn the_generated_placeholder_leaves_final_to_set_expression() {
        let (facts, expression, violations) = placeholder_facts("a + 1");
        assert_eq!(violations, 0);
        let starts_final = |fact: &Lifetime| matches!(fact, Lifetime::Starts(v) if v.object == expression && v.incarnation == Incarnation::Final);
        assert!(!facts[0].lifetimes.iter().any(starts_final));
        assert!(
            !facts[0]
                .lifetimes
                .iter()
                .any(|fact| matches!(fact, Lifetime::Binds(_)))
        );
        assert!(facts[1].lifetimes.iter().any(starts_final));
        assert!(
            !facts[1]
                .lifetimes
                .iter()
                .any(|fact| matches!(fact, Lifetime::Ends(_)))
        );
        assert!(
            facts[1]
                .lifetimes
                .iter()
                .any(|fact| matches!(fact, Lifetime::Binds(b) if b.consumer.object == expression))
        );
    }

    #[test]
    fn a_declared_text_equal_to_the_placeholder_starts_its_definition_at_most_once() {
        // The recipe restates the declared text at `SET EXPRESSION` even
        // when it equals the placeholder. Started at `CREATE TABLE` too, the
        // definition would start twice and the split plan be refused.
        let (facts, expression, violations) = placeholder_facts("NULL::integer");
        assert_eq!(violations, 0);
        let starts = facts
            .iter()
            .flat_map(|fx| &fx.lifetimes)
            .filter(|fact| matches!(fact, Lifetime::Starts(v) if v.object == expression))
            .count();
        assert!(starts <= 1, "{facts:?}");
    }

    /// The facts and the opening read for one step that changes `app.t.g`
    /// from `from` to `to`, where `a` is a plain column, retyped to `bigint`
    /// by the same plan when `retyped`.
    fn expression_change(
        from: &str,
        to: &str,
        retyped: bool,
    ) -> (
        Vec<Lifetime>,
        pbps_model::operation::OpeningBindings,
        pbps_model::operation::Version,
    ) {
        let name: TableName = "app.t".parse().unwrap();
        let input: Uid = "c_aaaaaa".parse().unwrap();
        let generated: Uid = "c_aaaaab".parse().unwrap();
        let table = |text: &str, a: &str| {
            let mut table = Table::default();
            let plain = Column::new("integer".parse().unwrap());
            table
                .columns
                .insert("a".into(), Column::new(a.parse().unwrap()));
            table.columns.insert(
                "g".into(),
                Column {
                    value_source: ValueSource::Generated(Generated {
                        expression: text.into(),
                        stored: true,
                    }),
                    ..plain
                },
            );
            table
        };
        let mut ids = IdsFile::default();
        ids.tables.insert("t_aaaaaa".parse().unwrap(), name.clone());
        ids.columns.insert(input.clone(), name.column("a"));
        ids.columns.insert(generated.clone(), name.column("g"));
        let (mut old, mut new) = (Schema::default(), Schema::default());
        old.tables.insert(name.clone(), table(from, "integer"));
        let a = if retyped { "bigint" } else { "integer" };
        new.tables.insert(name.clone(), table(to, a));
        let mut steps = vec![PlannedChange::new(Change::Column(
            ColumnChange::AlterColumnExpression {
                uid: generated.clone(),
                column: name.column("g"),
                from: from.into(),
                to: to.into(),
            },
        ))];
        if retyped {
            steps.push(PlannedChange::new(Change::Column(
                ColumnChange::AlterColumnType {
                    uid: input.clone(),
                    column: name.column("a"),
                    from: "integer".parse().unwrap(),
                    to: "bigint".parse().unwrap(),
                    from_nullable: true,
                    to_nullable: true,
                    from_collation: None,
                    to_collation: None,
                    through_external_partitions: false,
                    using: None,
                },
            )));
        }
        let ops = Operations::of_plan(&steps);
        let before = Snapshot {
            schema: &old,
            ids: &ids,
        };
        let after = Snapshot {
            schema: &new,
            ids: &ids,
        };
        let owners = PlanOwners::new(PlanNames::of(&steps, &ids).unwrap(), before.ids, after.ids);
        let pg = crate::Postgres::new();
        let op = &ops.as_slice()[0];
        let engine = pg
            .engine_effects(op, &owners, before, after, None, &Default::default())
            .unwrap();
        let opening = pg
            .opening_bindings(ops.as_slice(), before, after, &owners, None)
            .unwrap();
        let opening_definition = pbps_model::operation::Version {
            object: expression_key(&generated),
            facet: pbps_model::operation::Facet::Definition,
            incarnation: Incarnation::Base,
        };
        (engine.lifetimes, opening, opening_definition)
    }

    #[test]
    fn a_proved_expression_change_rebinds_its_input_and_the_opening_read_names_it() {
        let (facts, opening, definition) = expression_change("a + 1", "(a * 2)", false);
        assert!(
            facts.contains(&Lifetime::Ends(definition.clone())),
            "{facts:?}"
        );
        let binds: Vec<_> = facts
            .iter()
            .filter_map(|fact| match fact {
                Lifetime::Binds(binding) => Some(binding),
                Lifetime::Starts(_)
                | Lifetime::Ends(_)
                | Lifetime::Needs(_)
                | Lifetime::Unbinds(_) => None,
            })
            .collect();
        assert_eq!(binds.len(), 1, "{facts:?}");
        assert_eq!(binds[0].consumer.incarnation, Incarnation::Final);
        // The opening definition reads the same column, so it is observed
        // with one binding.
        let read = opening.get(&definition).cloned();
        assert!(
            matches!(&read, Some(Ok(pbps_model::operation::BindingRead::Observed(b))) if b.len() == 1),
            "{read:?}"
        );
    }

    #[test]
    fn an_expression_the_producer_cannot_prove_states_no_binding_and_is_not_read() {
        // A call, a cast or a qualified name keeps its inputs to the existing
        // reader: no binding is stated, and the opening read leaves the
        // consumer out rather than calling it unread, so nothing is refused
        // for it (#2993 PR 1b).
        for (from, to) in [("abs(a)", "abs(a) + 1"), ("a::bigint", "a + 1.5")] {
            let (facts, opening, definition) = expression_change(from, to, false);
            assert!(
                !facts.iter().any(|fact| matches!(fact, Lifetime::Binds(_))),
                "{from} -> {to}: {facts:?}"
            );
            assert!(!opening.contains_key(&definition), "{from}: {opening:?}");
        }
    }

    #[test]
    fn a_new_expression_reading_an_input_the_plan_retypes_states_nothing_about_it() {
        // PostgreSQL refuses to retype a column a generated expression reads,
        // so no order runs `a + 1` beside `a`'s retype; DEC-1391.1 refuses
        // the plan by name at `plan --db`. A binding to `a`'s new shape is an
        // unnamed cycle, and releasing only the opening binding asks for an
        // order the catalog passes forbid, so the producer states nothing
        // about `g`: no release, no binding, no opening read (DEC-2993.14).
        let (facts, opening, definition) = expression_change("a * 2", "a + 1", true);
        assert!(facts.is_empty(), "{facts:?}");
        assert!(!opening.contains_key(&definition), "{opening:?}");
        // Negative: a new expression that stops reading `a` still releases
        // the opening binding, which orders the retype after it.
        let (facts, opening, definition) = expression_change("a * 2", "1 + 2", true);
        assert!(
            facts.contains(&Lifetime::Ends(definition.clone())),
            "{facts:?}"
        );
        assert!(opening.contains_key(&definition), "{opening:?}");
        // Negative: the same change with `a` keeping its type binds it.
        let (facts, opening, definition) = expression_change("a * 2", "a + 1", false);
        assert!(
            facts.iter().any(|fact| matches!(fact, Lifetime::Binds(_))),
            "{facts:?}"
        );
        assert!(opening.contains_key(&definition), "{opening:?}");
    }

    /// The facts of each step and the opening read for a plan over `app.t`.
    /// Each side lists its columns as (uid, name, type, generated text).
    fn plan_facts(
        before: &[(&str, &str, &str, Option<&str>)],
        after: &[(&str, &str, &str, Option<&str>)],
        changes: Vec<Change>,
    ) -> (Vec<Vec<Lifetime>>, pbps_model::operation::OpeningBindings) {
        let name: TableName = "app.t".parse().unwrap();
        let side = |columns: &[(&str, &str, &str, Option<&str>)]| {
            let mut table = Table::default();
            let mut ids = IdsFile::default();
            ids.tables.insert("t_aaaaaa".parse().unwrap(), name.clone());
            for (uid, column, ty, text) in columns {
                let mut value = Column::new(ty.parse().unwrap());
                if let Some(text) = text {
                    value.value_source = ValueSource::Generated(Generated {
                        expression: (*text).into(),
                        stored: true,
                    });
                }
                table.columns.insert((*column).into(), value);
                ids.columns
                    .insert(uid.parse().unwrap(), name.column(*column));
            }
            let mut schema = Schema::default();
            schema.tables.insert(name.clone(), table);
            (schema, ids)
        };
        let (old, old_ids) = side(before);
        let (new, new_ids) = side(after);
        let steps: Vec<_> = changes.into_iter().map(PlannedChange::new).collect();
        let ops = Operations::of_plan(&steps);
        let before = Snapshot {
            schema: &old,
            ids: &old_ids,
        };
        let after = Snapshot {
            schema: &new,
            ids: &new_ids,
        };
        let owners = PlanOwners::new(
            PlanNames::of(&steps, &new_ids).unwrap(),
            before.ids,
            after.ids,
        );
        let pg = crate::Postgres::new();
        let facts = ops
            .iter()
            .map(|op| {
                pg.engine_effects(op, &owners, before, after, None, &Default::default())
                    .unwrap()
                    .lifetimes
            })
            .collect();
        let opening = pg
            .opening_bindings(ops.as_slice(), before, after, &owners, None)
            .unwrap();
        (facts, opening)
    }

    fn opening_definition(uid: &str) -> pbps_model::operation::Version {
        pbps_model::operation::Version {
            object: expression_key(&uid.parse().unwrap()),
            facet: pbps_model::operation::Facet::Definition,
            incarnation: Incarnation::Base,
        }
    }

    fn retype(uid: &str, column: &str, from: &str, to: &str) -> Change {
        Change::Column(ColumnChange::AlterColumnType {
            uid: uid.parse().unwrap(),
            column: "app.t".parse::<TableName>().unwrap().column(column),
            from: from.parse().unwrap(),
            to: to.parse().unwrap(),
            from_nullable: true,
            to_nullable: true,
            from_collation: None,
            to_collation: None,
            through_external_partitions: false,
            using: None,
        })
    }

    #[test]
    fn both_sides_read_a_renamed_input_of_a_new_expression_by_its_final_name() {
        // `g` moves from `a` to `x + 1`, where `x` is `b` renamed and
        // retyped, and `a` goes. The new expression reads a retyped column,
        // so the producer leaves `g` to the existing reader on both sides.
        // Read by its opening names, `x` resolves to nothing, and the opening
        // side would keep `g -> a` while the step stated no release, so the
        // drop of `a` would wait on a binding nothing ends.
        let t: TableName = "app.t".parse().unwrap();
        let (facts, opening) = plan_facts(
            &[
                ("c_aaaaaa", "a", "integer", None),
                ("c_aaaaac", "b", "integer", None),
                ("c_aaaaab", "g", "integer", Some("a")),
            ],
            &[
                ("c_aaaaac", "x", "bigint", None),
                ("c_aaaaab", "g", "integer", Some("x + 1")),
            ],
            vec![
                Change::Column(ColumnChange::RenameColumn {
                    uid: "c_aaaaac".parse().unwrap(),
                    table: t.clone(),
                    from: "b".into(),
                    to: "x".into(),
                    table_was: None,
                }),
                retype("c_aaaaac", "x", "integer", "bigint"),
                Change::Column(ColumnChange::AlterColumnExpression {
                    uid: "c_aaaaab".parse().unwrap(),
                    column: t.column("g"),
                    from: "a".into(),
                    to: "x + 1".into(),
                }),
                Change::Column(ColumnChange::DropColumn {
                    uid: "c_aaaaaa".parse().unwrap(),
                    column: t.column("a"),
                }),
            ],
        );
        assert!(
            !opening.contains_key(&opening_definition("c_aaaaab")),
            "{opening:?}"
        );
        assert!(facts[2].is_empty(), "{:?}", facts[2]);
    }

    #[test]
    fn a_kept_expression_whose_input_the_plan_retypes_is_left_to_the_existing_reader() {
        // `g` keeps `a + 1` while `a` is retyped. PostgreSQL refuses that
        // retype and DEC-1391.1 refuses the plan by name at `plan --db`; an
        // opening read of `g -> a` would refuse it offline as held instead.
        let (_, opening) = plan_facts(
            &[
                ("c_aaaaaa", "a", "integer", None),
                ("c_aaaaab", "g", "integer", Some("a + 1")),
            ],
            &[
                ("c_aaaaaa", "a", "bigint", None),
                ("c_aaaaab", "g", "integer", Some("a + 1")),
            ],
            vec![retype("c_aaaaaa", "a", "integer", "bigint")],
        );
        assert!(
            !opening.contains_key(&opening_definition("c_aaaaab")),
            "{opening:?}"
        );
        // The same for a dropped input: `a` has no final name to read by.
        let (_, opening) = plan_facts(
            &[
                ("c_aaaaaa", "a", "integer", None),
                ("c_aaaaab", "g", "integer", Some("a + 1")),
            ],
            &[("c_aaaaab", "g", "integer", Some("a + 1"))],
            vec![Change::Column(ColumnChange::DropColumn {
                uid: "c_aaaaaa".parse().unwrap(),
                column: "app.t".parse::<TableName>().unwrap().column("a"),
            })],
        );
        assert!(
            !opening.contains_key(&opening_definition("c_aaaaab")),
            "{opening:?}"
        );
        // And when another column takes the dropped input's name: the kept
        // expression still reads the dropped column, not its namesake.
        let (_, opening) = plan_facts(
            &[
                ("c_aaaaaa", "a", "integer", None),
                ("c_aaaaac", "b", "integer", None),
                ("c_aaaaab", "g", "integer", Some("a + 1")),
            ],
            &[
                ("c_aaaaac", "a", "integer", None),
                ("c_aaaaab", "g", "integer", Some("a + 1")),
            ],
            vec![
                Change::Column(ColumnChange::DropColumn {
                    uid: "c_aaaaaa".parse().unwrap(),
                    column: "app.t".parse::<TableName>().unwrap().column("a"),
                }),
                Change::Column(ColumnChange::RenameColumn {
                    uid: "c_aaaaac".parse().unwrap(),
                    table: "app.t".parse().unwrap(),
                    from: "b".into(),
                    to: "a".into(),
                    table_was: None,
                }),
            ],
        );
        assert!(
            !opening.contains_key(&opening_definition("c_aaaaab")),
            "{opening:?}"
        );
        // Negative: a retype of a column `g` does not read keeps its read.
        let (_, opening) = plan_facts(
            &[
                ("c_aaaaaa", "a", "integer", None),
                ("c_aaaaac", "b", "integer", None),
                ("c_aaaaab", "g", "integer", Some("a + 1")),
            ],
            &[
                ("c_aaaaaa", "a", "integer", None),
                ("c_aaaaac", "b", "bigint", None),
                ("c_aaaaab", "g", "integer", Some("a + 1")),
            ],
            vec![retype("c_aaaaac", "b", "integer", "bigint")],
        );
        assert!(
            opening.contains_key(&opening_definition("c_aaaaab")),
            "{opening:?}"
        );
    }

    /// The name violations slot replay finds in `changes`, in this order.
    fn name_violations(
        before: &[(&str, &str, &str, Option<&str>)],
        after: &[(&str, &str, &str, Option<&str>)],
        changes: Vec<Change>,
    ) -> usize {
        let name: TableName = "app.t".parse().unwrap();
        let side = |columns: &[(&str, &str, &str, Option<&str>)]| {
            let mut table = Table::default();
            let mut ids = IdsFile::default();
            ids.tables.insert("t_aaaaaa".parse().unwrap(), name.clone());
            for (uid, column, ty, text) in columns {
                let mut value = Column::new(ty.parse().unwrap());
                if let Some(text) = text {
                    value.value_source = ValueSource::Generated(Generated {
                        expression: (*text).into(),
                        stored: true,
                    });
                }
                table.columns.insert((*column).into(), value);
                ids.columns
                    .insert(uid.parse().unwrap(), name.column(*column));
            }
            let mut schema = Schema::default();
            schema.tables.insert(name.clone(), table);
            (schema, ids)
        };
        let (old, old_ids) = side(before);
        let (_, new_ids) = side(after);
        let steps: Vec<_> = changes.into_iter().map(PlannedChange::new).collect();
        let ops = Operations::of_plan(&steps);
        let before = Snapshot {
            schema: &old,
            ids: &old_ids,
        };
        let owners = PlanOwners::new(
            PlanNames::of(&steps, &new_ids).unwrap(),
            before.ids,
            &new_ids,
        );
        let pg = crate::Postgres::new();
        let slots = pbps_diff::order::slots::analyse(ops.as_slice(), &owners, before, &pg);
        let (names, skipped) = pbps_diff::order::slots::verify(
            ops.as_slice(),
            &slots,
            &pg,
            None,
            &owners,
            before,
            pbps_diff::order::slots::Unknowns::Listed,
        )
        .unwrap();
        assert!(skipped.is_empty(), "{skipped:?}");
        names.len()
    }

    #[test]
    fn an_expression_naming_a_renamed_column_waits_for_the_rename_in_replay() {
        // `g` moves to `x + 1` where `x` is `a` renamed. The shape of `a`
        // stands before and after the rename, so only the name tells the two
        // orders apart; replay reads the proved operand and refuses the
        // expression before the rename.
        let t: TableName = "app.t".parse().unwrap();
        let rename = || {
            Change::Column(ColumnChange::RenameColumn {
                uid: "c_aaaaaa".parse().unwrap(),
                table: t.clone(),
                from: "a".into(),
                to: "x".into(),
                table_was: None,
            })
        };
        let expression = || {
            Change::Column(ColumnChange::AlterColumnExpression {
                uid: "c_aaaaab".parse().unwrap(),
                column: t.column("g"),
                from: "a + 1".into(),
                to: "x + 1".into(),
            })
        };
        let before = [
            ("c_aaaaaa", "a", "integer", None),
            ("c_aaaaab", "g", "integer", Some("a + 1")),
        ];
        let after = [
            ("c_aaaaaa", "x", "integer", None),
            ("c_aaaaab", "g", "integer", Some("x + 1")),
        ];
        assert_ne!(
            name_violations(&before, &after, vec![expression(), rename()]),
            0
        );
        // Negative: the rename first is a valid order.
        assert_eq!(
            name_violations(&before, &after, vec![rename(), expression()]),
            0
        );
    }

    #[test]
    fn both_sides_agree_on_an_input_whose_declared_type_text_changes_without_a_retype() {
        // `b`'s domain is renamed, so its declared type text changes while
        // the differ emits no type change; `g` moves from `a + 1` to `b + 1`
        // and `a` goes. Both sides decide from the same two snapshots, so
        // they agree: either both keep `g` or both leave it. A side that
        // read the plan's steps instead kept `g -> a` while the step stated
        // no release, and the valid drop of `a` waited on a held binding.
        let t: TableName = "app.t".parse().unwrap();
        let (facts, opening) = plan_facts(
            &[
                ("c_aaaaaa", "a", "integer", None),
                ("c_aaaaac", "b", "app.d1", None),
                ("c_aaaaab", "g", "integer", Some("a + 1")),
            ],
            &[
                ("c_aaaaac", "b", "app.d2", None),
                ("c_aaaaab", "g", "integer", Some("b + 1")),
            ],
            vec![
                Change::Column(ColumnChange::AlterColumnExpression {
                    uid: "c_aaaaab".parse().unwrap(),
                    column: t.column("g"),
                    from: "a + 1".into(),
                    to: "b + 1".into(),
                }),
                Change::Column(ColumnChange::DropColumn {
                    uid: "c_aaaaaa".parse().unwrap(),
                    column: t.column("a"),
                }),
            ],
        );
        let released = facts[0].contains(&Lifetime::Ends(opening_definition("c_aaaaab")));
        let read = opening.contains_key(&opening_definition("c_aaaaab"));
        assert_eq!(released, read, "{facts:?} {opening:?}");
        // Negative: with the type text unchanged, both sides keep `g`.
        let (facts, opening) = plan_facts(
            &[
                ("c_aaaaaa", "a", "integer", None),
                ("c_aaaaac", "b", "app.d1", None),
                ("c_aaaaab", "g", "integer", Some("a + 1")),
            ],
            &[
                ("c_aaaaac", "b", "app.d1", None),
                ("c_aaaaab", "g", "integer", Some("b + 1")),
            ],
            vec![
                Change::Column(ColumnChange::AlterColumnExpression {
                    uid: "c_aaaaab".parse().unwrap(),
                    column: t.column("g"),
                    from: "a + 1".into(),
                    to: "b + 1".into(),
                }),
                Change::Column(ColumnChange::DropColumn {
                    uid: "c_aaaaaa".parse().unwrap(),
                    column: t.column("a"),
                }),
            ],
        );
        assert!(facts[0].contains(&Lifetime::Ends(opening_definition("c_aaaaab"))));
        assert!(
            opening.contains_key(&opening_definition("c_aaaaab")),
            "{opening:?}"
        );
    }
}
