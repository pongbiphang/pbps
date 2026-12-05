use super::*;
use pbps_dialect::MinimalDialect;
use pbps_model::IndexChange;
use pbps_model::PartitionChange;
use pbps_model::TableChange;
use pbps_model::TablePropertyChange;
use pbps_model::operation::{
    ModuleEdits, Operations, Origin, OwnerError, PlanOwners, Snapshot, Source as OriginSource,
    Spelling, effects,
};
use pbps_model::plan_names::PlanNames;
use pbps_model::{Change, ChangeSet, Column, ModuleDeps, PlannedChange, Schema, Table};
#[path = "../../../pbps-model/tests/support/rebuild.rs"]
pub(super) mod fixture;

pub(crate) fn with_vacant_baseline(check: impl FnOnce(Snapshot<'_>, &PlanOwners<'_>, OwnerError)) {
    let (root, base, desired, addresses) = fixture::approval();
    let owners = PlanOwners::new(PlanNames::of(&[], &base).unwrap(), &base, &desired)
        .with_rebuild_addresses(&root, &desired, &addresses)
        .unwrap();
    let name = &addresses[0].address;
    let mut schema = Schema::default();
    schema.tables.insert(name.clone(), Table::default());
    check(
        Snapshot {
            schema: &schema,
            ids: &base,
        },
        &owners,
        OwnerError::Vacant {
            name: name.shown().to_string(),
            spelling: Spelling::Base,
        },
    );
}

#[test]
fn baseline_construction_refuses_a_vacant_name() {
    with_vacant_baseline(|before, owners, why| {
        assert_eq!(Baseline::of(before, owners).err(), Some(why));
    });
}

#[test]
fn captured_observation_refuses_a_vacant_baseline_name() {
    with_vacant_baseline(|before, owners, why| {
        let refused = shadow::observe_with_owners(
            &Operations::of_plan(&[], ModuleEdits::InPlace),
            owners,
            before,
            before,
            &MinimalDialect,
            &ModuleDeps::new(),
            shadow::Stage::Differ,
            None,
            &Default::default(),
        );
        assert_eq!(refused, Err(why));
    });
}

#[test]
fn rebuild_copy_precedes_analyze_by_effects_in_adversarial_input_order() {
    let (root, base, desired, addresses) = fixture::approval();
    let owners = PlanOwners::new(PlanNames::of(&[], &base).unwrap(), &base, &desired)
        .with_rebuild_addresses(&root, &desired, &addresses)
        .unwrap();
    let schema = Schema::default();
    let before = Snapshot {
        schema: &schema,
        ids: &base,
    };
    let after = Snapshot {
        schema: &schema,
        ids: &desired,
    };
    let mut parts = fixture::changes();
    parts.remove(0);
    parts.reverse();
    let Change::Partition(PartitionChange::CopyTableRows(copy)) = &parts[1] else {
        panic!()
    };
    let target = copy.target.clone();
    let leaf = copy.target_partitions[0].clone();
    for relation in [target, leaf] {
        let mut table = Table::default();
        if relation.name.name == "tmp_p" {
            table
                .columns
                .insert("k".into(), Column::new("bigint".parse().unwrap()));
        }
        parts.push(Change::Table(TableChange::CreateTable {
            uid: relation.uid,
            name: relation.name,
            table: Box::new(table),
            beside_default: None,
            moves_at_most: None,
        }));
    }
    let changes = ChangeSet {
        changes: parts.into_iter().map(PlannedChange::new).collect(),
    };
    let ops = Operations::expanded(
        4,
        changes
            .changes
            .iter()
            .cloned()
            .enumerate()
            .map(|(i, p)| (Origin::Restoration(OriginSource::Change(i)), p)),
        ModuleEdits::InPlace,
    );
    let fx = ops
        .iter()
        .map(|op| effects(op, &owners, before, after).unwrap())
        .collect::<Vec<_>>();
    let baseline = Baseline::from_keys(fx[1].requires.iter().filter_map(|r| {
        if let pbps_model::operation::Requirement::Is(k, pbps_model::operation::Incarnation::Base) =
            r
        {
            Some(k.clone())
        } else {
            None
        }
    }));
    let graph = graph(
        ops.as_slice(),
        &fx,
        &baseline,
        &ModuleDeps::new(),
        Checks::ALL,
    );
    assert!(
        graph
            .edges
            .iter()
            .any(|e| e.before == 1 && e.after == 0 && matches!(e.because, Because::Writes(_)))
    );
    for creator in [2, 3] {
        assert!(graph.edges.iter().any(|e| e.before == creator
            && e.after == 1
            && matches!(e.because, Because::Creates(_))));
    }
    let settled = Schedule::of_graph(&graph, ops.as_slice())
        .settle(propose(changes))
        .unwrap();
    assert_eq!(settled.sequence, [2, 3, 1, 0]);
}

#[test]
fn rebuild_roots_and_partial_parts_cannot_gain_canonical_authority() {
    for change in fixture::changes()
        .into_iter()
        .chain(std::iter::once(Change::Index(
            IndexChange::BuildPartitionedIndex(Box::new(fixture::index_recipe())),
        )))
    {
        let name = change.table().unwrap().shown().to_string();
        let plan = propose(ChangeSet {
            changes: vec![PlannedChange::new(change)],
        });
        assert!(
            super::plan::canonical(plan, &MinimalDialect)
                .unwrap_err()
                .contains(&name)
        );
    }
}

#[test]
fn rebuild_swap_uses_shared_slots_with_distinct_reserved_holders() {
    let (root, base, desired, addresses) = fixture::approval();
    let owners = PlanOwners::new(PlanNames::of(&[], &base).unwrap(), &base, &desired)
        .with_rebuild_addresses(&root, &desired, &addresses)
        .unwrap();
    let old = base.index().table_uid(&root.table).unwrap().clone();
    let new = desired.index().table_uid(&root.table).unwrap().clone();
    let rename = |uid, from, to| {
        PlannedChange::new(Change::Table(TableChange::RenameTable {
            uid,
            from,
            to,
            defaults: vec![],
        }))
    };
    // The premature final claim must wait for the source's release, despite equal logical names.
    let parts = vec![
        rename(
            new,
            pbps_model::TableName::new("app", "tmp_p"),
            root.table.clone(),
        ),
        rename(old, root.table, pbps_model::TableName::new("app", "old_p")),
    ];
    let ops = Operations::of_plan(&parts, ModuleEdits::InPlace);
    let schema = Schema::default();
    let slots = super::slots::analyse(
        ops.as_slice(),
        &owners,
        Snapshot {
            schema: &schema,
            ids: &base,
        },
        &MinimalDialect,
    );
    let (rows, unread) = slots.effects_with_unread();
    assert!(unread.unowned.is_empty() && unread.unlowered.is_empty());
    let edges = super::slots::edges(&slots, None, &[]);
    assert!(edges.iter().any(|e| e.before == 1 && e.after == 0));
    assert_ne!(rows[0].claims[0].1, rows[1].releases[0].1);
}

#[test]
fn rebuild_roots_and_partial_parts_are_refused_by_the_shared_route() {
    let schema = Schema::default();
    let ids = pbps_model::IdsFile::default();
    let deps = pbps_model::object_ref::Annotations::default();
    let declared = deployment::schedule::Declarations {
        schema: &schema,
        sources: deployment::Sources {
            before: crate::Side {
                schema: &schema,
                ids: &ids,
            },
            after: &ids,
        },
        annotations: &deps,
    };
    for change in fixture::changes()
        .into_iter()
        .chain(std::iter::once(Change::Index(
            IndexChange::BuildPartitionedIndex(Box::new(fixture::index_recipe())),
        )))
    {
        let name = change.table().unwrap().shown().to_string();
        let draft = propose(ChangeSet {
            changes: vec![PlannedChange::new(change)],
        });
        let error = deployment::schedule::schedule(
            draft,
            &declared,
            &deployment::schedule::Facts::default(),
            &MinimalDialect,
        )
        .unwrap_err()
        .to_string();
        assert!(
            error.contains("requires") && error.contains(&name),
            "{error}"
        );
    }
}

/// The identities a rebuild plan ends in for `relation`: the swap names it `app.t`, and its
/// column `k` is `c_000001`.
fn final_ids(relation: &pbps_model::RebuildRelation) -> pbps_model::IdsFile {
    let mut ids = pbps_model::IdsFile::default();
    let table = pbps_model::TableName::new("app", "t");
    ids.columns
        .insert("c_000001".parse().unwrap(), table.column("k"));
    ids.tables.insert(relation.uid.clone(), table);
    ids
}

/// A saved rebuild must carry the comments its replacements are declared with (#2729): a plan
/// without one is named, for the table's own comment and for a column's. Negatives: the plan that
/// has them passes, and a replacement declaring none (or `""`) is owed none.
#[test]
fn a_saved_rebuild_that_lost_a_declared_comment_is_named() {
    use super::rebuild::{Written, lost_comment};
    use pbps_model::{CommentTarget, RebuildRelation};
    let relation = RebuildRelation {
        uid: "t_000001".parse().unwrap(),
        name: "app.__pbps_rebuild_t_000001".parse().unwrap(),
    };
    let mut declared = Table::default();
    declared
        .columns
        .insert("k".into(), Column::new("integer".parse().unwrap()));
    let none: Vec<PlannedChange> = Vec::new();
    assert_eq!(
        lost_comment(
            &Written::of(&none),
            &final_ids(&relation),
            &relation,
            &declared
        ),
        None,
        "nothing declared, nothing owed"
    );
    declared.description = Some(String::new().into());
    declared.columns["k"].description = Some(String::new().into());
    assert_eq!(
        lost_comment(
            &Written::of(&none),
            &final_ids(&relation),
            &relation,
            &declared
        ),
        None,
        "`\"\"` is no comment"
    );
    declared.description = Some("the table".into());
    declared.columns["k"].description = Some("the key".into());
    let write = |target, text: &str| {
        PlannedChange::new(Change::TableProperty(TablePropertyChange::SetComment {
            target,
            text: Some(text.into()),
        }))
    };
    let table = write(
        CommentTarget::Table {
            uid: relation.uid.clone(),
            table: relation.name.clone(),
        },
        "the table",
    );
    let key = write(
        CommentTarget::Column {
            uid: "c_000001".parse().unwrap(),
            column: relation.name.column("k"),
        },
        "the key",
    );
    assert_eq!(
        lost_comment(
            &Written::of(std::slice::from_ref(&key)),
            &final_ids(&relation),
            &relation,
            &declared
        ),
        Some("a replacement table lost its declared comment")
    );
    assert_eq!(
        lost_comment(
            &Written::of(std::slice::from_ref(&table)),
            &final_ids(&relation),
            &relation,
            &declared
        ),
        Some("a replacement column lost its declared comment")
    );
    let other_text = write(
        CommentTarget::Table {
            uid: relation.uid.clone(),
            table: relation.name.clone(),
        },
        "someone else's text",
    );
    assert!(
        lost_comment(
            &Written::of(&[other_text, key.clone()]),
            &final_ids(&relation),
            &relation,
            &declared
        )
        .is_some()
    );
    // Another relation's comment, the same text on another column and on another table's
    // column: none of them is what is owed.
    let elsewhere = write(
        CommentTarget::Table {
            uid: "t_000002".parse().unwrap(),
            table: relation.name.clone(),
        },
        "the table",
    );
    assert_eq!(
        lost_comment(
            &Written::of(&[elsewhere, key.clone()]),
            &final_ids(&relation),
            &relation,
            &declared
        ),
        Some("a replacement table lost its declared comment")
    );
    for column in [
        relation.name.column("other"),
        pbps_model::TableName::new("app", "other").column("k"),
    ] {
        let elsewhere = write(
            CommentTarget::Column {
                uid: "c_000002".parse().unwrap(),
                column,
            },
            "the key",
        );
        assert_eq!(
            lost_comment(
                &Written::of(&[table.clone(), elsewhere]),
                &final_ids(&relation),
                &relation,
                &declared
            ),
            Some("a replacement column lost its declared comment")
        );
    }
    assert_eq!(
        lost_comment(
            &Written::of(&[table.clone(), key.clone()]),
            &final_ids(&relation),
            &relation,
            &declared
        ),
        None
    );
}

/// The comment held is the one the last step leaves: a write followed by a clear, or by another
/// text, is refused, and so is a clear under the name the swap gives the table or column.
/// Negatives: a clear followed by the declared write is admitted, and a clear of another object
/// changes nothing.
#[test]
fn a_saved_rebuild_holds_the_comment_its_last_step_leaves() {
    use super::rebuild::{Written, lost_comment};
    use pbps_model::{CommentTarget, CommentedConstraint, RebuildRelation, TableName};
    let relation = RebuildRelation {
        uid: "t_000001".parse().unwrap(),
        name: "app.__pbps_rebuild_t_000001".parse().unwrap(),
    };
    let swapped: TableName = "app.t".parse().unwrap();
    let mut declared = Table::default();
    declared
        .columns
        .insert("k".into(), Column::new("integer".parse().unwrap()));
    declared.columns["k"].description = Some("said".into());
    declared.description = Some("said".into());
    declared
        .part_descriptions
        .checks
        .insert("ck".into(), "said".into());
    let on_table = |table: &TableName| CommentTarget::Table {
        uid: relation.uid.clone(),
        table: table.clone(),
    };
    let on_column = |table: &TableName| CommentTarget::Column {
        uid: "c_000001".parse().unwrap(),
        column: table.column("k"),
    };
    let on_check = |table: &TableName| CommentTarget::Constraint {
        uid: relation.uid.clone(),
        table: table.clone(),
        constraint: CommentedConstraint::Check { name: "ck".into() },
    };
    let step = |target, text: Option<&str>| {
        PlannedChange::new(Change::TableProperty(TablePropertyChange::SetComment {
            target,
            text: text.map(Into::into),
        }))
    };
    type On<'a> = &'a dyn Fn(&TableName) -> CommentTarget;
    let targets: [(On<'_>, &str); 3] = [
        (&on_table, "a replacement table lost its declared comment"),
        (
            &on_check,
            "a replacement table's part lost its declared comment",
        ),
        (&on_column, "a replacement column lost its declared comment"),
    ];
    let written: Vec<_> = targets
        .iter()
        .map(|(on, _)| step(on(&relation.name), Some("said")))
        .collect();
    let lost = |more: Vec<PlannedChange>| {
        let plan: Vec<_> = written.iter().cloned().chain(more).collect();
        lost_comment(
            &Written::of(&plan),
            &final_ids(&relation),
            &relation,
            &declared,
        )
    };
    assert_eq!(lost(Vec::new()), None);
    for (on, why) in &targets {
        for table in [&relation.name, &swapped] {
            for text in [None, Some(""), Some("other")] {
                assert_eq!(
                    lost(vec![step(on(table), text)]),
                    Some(*why),
                    "{table:?} {text:?}"
                );
            }
        }
        assert_eq!(
            lost(vec![
                step(on(&relation.name), None),
                step(on(&relation.name), Some("said"))
            ]),
            None
        );
    }
    let elsewhere = CommentTarget::Table {
        uid: "t_000002".parse().unwrap(),
        table: swapped.clone(),
    };
    assert_eq!(lost(vec![step(elsewhere, None)]), None);
}

/// A parent's parts the rebuild builds through a recipe are its primary key, unique constraints,
/// indexes and exclusions, each as a part of its own kind; a partition's own are restored as its
/// own parts instead and are no recipe (DEC-2448.7). Negatives: a table with none yields none,
/// and an exclusion is never taken for an index of the same name.
#[test]
fn a_parents_recipes_cover_its_exclusions_as_parts_of_their_own_kind() {
    use crate::order::rebuild::index_definitions;
    use pbps_model::{ExclusionConstraint, IndexPart, PartitionIndexDefinition};
    let exclusion: ExclusionConstraint =
        serde_json::from_str(r#"{"method":"btree","keys":[{"key":{"name":"k"},"operator":"="}]}"#)
            .unwrap();
    let mut parent = Table::default();
    assert!(index_definitions(&parent).is_empty());
    parent.exclude.insert("slot".into(), exclusion.clone());
    parent.indexes.insert(
        "slot".into(),
        serde_json::from_str(r#"{"columns":[{"name":"k"}]}"#).unwrap(),
    );
    let found = index_definitions(&parent);
    assert_eq!(found.len(), 2);
    assert_eq!(
        found[&IndexPart::Exclusion("slot".into())],
        PartitionIndexDefinition::Exclusion(exclusion)
    );
    assert!(matches!(
        found[&IndexPart::Index("slot".into())],
        PartitionIndexDefinition::Index(_)
    ));
}

/// A saved plan that rebuilds nothing is admitted with its comment steps, and a half-written
/// rebuild is refused although no copy step is there to check it against: the unexpanded
/// root, a part built for a rebuild, and the retirement of a recorded source. Negative: the
/// same drop of a table no lineage retires is admitted.
#[test]
fn a_plan_with_no_copy_is_admitted_and_still_refuses_half_a_rebuild() {
    use pbps_model::{
        CommentTarget, IdsFile, PlanBaseline, PlanMode, PlanOrigin, SavedPlan, TableName,
    };
    let (root, _, desired, _) = fixture::approval();
    let comment = Change::TableProperty(TablePropertyChange::SetComment {
        target: CommentTarget::Table {
            uid: "t_000001".parse().unwrap(),
            table: TableName::new("app", "t"),
        },
        text: Some("said".into()),
    });
    let admitted = |step: Option<Change>, ids: &IdsFile| {
        let mut plan = SavedPlan::new(
            PlanOrigin::Database,
            "minimal",
            "2026-12-05T00:00:00Z",
            PlanBaseline {
                description: "target".into(),
                checksum: "baseline".into(),
                database_collation: None,
                time_zone: None,
            },
            ChangeSet {
                changes: std::iter::once(comment.clone())
                    .chain(step)
                    .map(PlannedChange::new)
                    .collect(),
            },
            ids.clone(),
        );
        plan.mode = PlanMode::Transactional;
        super::rebuild::validate_saved(&plan, &MinimalDialect)
    };
    let retired = desired
        .rebuilds
        .keys()
        .next()
        .expect("a recorded lineage")
        .clone();
    let drop_source = Change::Table(TableChange::DropTable {
        uid: retired,
        name: root.table.clone(),
        detach_from: None,
    });
    assert_eq!(admitted(None, &IdsFile::default()), Ok(()));
    assert_eq!(admitted(None, &desired), Ok(()));
    assert_eq!(
        admitted(Some(drop_source.clone()), &IdsFile::default()),
        Ok(())
    );
    for (step, why) in [
        (
            fixture::changes().remove(0),
            "an unexpanded rebuild cannot be admitted",
        ),
        (
            Change::Index(IndexChange::BuildPartitionedIndex(Box::new(
                fixture::index_recipe(),
            ))),
            "an incomplete rebuild part has no copy",
        ),
        (drop_source, "source retirement has no approved copy"),
    ] {
        assert_eq!(admitted(Some(step), &desired), Err(why.to_owned()));
    }
}

/// A declared `""` is managed as no comment: a saved rebuild whose last step leaves text on
/// that table, part or column is refused. Negatives: with no step, or with a write that a
/// clear follows, it is admitted, and an absent description is left to whatever the plan
/// writes.
#[test]
fn a_saved_rebuild_that_writes_over_a_declared_empty_comment_is_refused() {
    use super::rebuild::{Written, lost_comment};
    use pbps_model::{CommentTarget, CommentedConstraint, RebuildRelation};
    let relation = RebuildRelation {
        uid: "t_000001".parse().unwrap(),
        name: "app.__pbps_rebuild_t_000001".parse().unwrap(),
    };
    let mut absent = Table::default();
    absent
        .columns
        .insert("k".into(), Column::new("integer".parse().unwrap()));
    let mut table = absent.clone();
    table.description = Some(String::new().into());
    let mut part = absent.clone();
    part.part_descriptions
        .checks
        .insert("ck".into(), String::new().into());
    let mut column = absent.clone();
    column.columns["k"].description = Some(String::new().into());
    let step = |target, text: Option<&str>| {
        PlannedChange::new(Change::TableProperty(TablePropertyChange::SetComment {
            target,
            text: text.map(Into::into),
        }))
    };
    let cases = [
        (
            table,
            CommentTarget::Table {
                uid: relation.uid.clone(),
                table: relation.name.clone(),
            },
            "a replacement table lost its declared comment",
        ),
        (
            part,
            CommentTarget::Constraint {
                uid: relation.uid.clone(),
                table: relation.name.clone(),
                constraint: CommentedConstraint::Check { name: "ck".into() },
            },
            "a replacement table's part lost its declared comment",
        ),
        (
            column,
            CommentTarget::Column {
                uid: "c_000001".parse().unwrap(),
                column: relation.name.column("k"),
            },
            "a replacement column lost its declared comment",
        ),
    ];
    for (declared, target, why) in cases {
        let lost = |declared: &Table, texts: &[Option<&str>]| {
            let plan: Vec<_> = texts
                .iter()
                .map(|text| step(target.clone(), *text))
                .collect();
            lost_comment(
                &Written::of(&plan),
                &final_ids(&relation),
                &relation,
                declared,
            )
        };
        assert_eq!(lost(&declared, &[Some("stray")]), Some(why));
        assert_eq!(lost(&declared, &[None, Some("stray")]), Some(why));
        assert_eq!(lost(&declared, &[]), None, "{why}");
        assert_eq!(lost(&declared, &[None]), None, "{why}");
        assert_eq!(lost(&declared, &[Some("stray"), None]), None, "{why}");
        assert_eq!(lost(&absent, &[Some("stray")]), None, "{why}");
    }
}

/// A column's comment is asked of its identity, so a step that reaches the column under the
/// name the swap gives the table, with no step before the swap, is held like any other: text
/// on a column declared `""` is refused, and the declared text is admitted. A described
/// column no identity names is refused, not read as one with no comment.
#[test]
fn a_saved_rebuild_holds_a_columns_comment_written_only_after_the_swap() {
    use super::rebuild::{Written, lost_comment};
    use pbps_model::{CommentTarget, IdsFile, RebuildRelation, TableName};
    let relation = RebuildRelation {
        uid: "t_000001".parse().unwrap(),
        name: "app.__pbps_rebuild_t_000001".parse().unwrap(),
    };
    let declaring = |text: &str| {
        let mut table = Table::default();
        table
            .columns
            .insert("k".into(), Column::new("integer".parse().unwrap()));
        table.columns["k"].description = Some(text.into());
        table
    };
    let after_the_swap = |text: &str| {
        [PlannedChange::new(Change::TableProperty(
            TablePropertyChange::SetComment {
                target: CommentTarget::Column {
                    uid: "c_000001".parse().unwrap(),
                    column: TableName::new("app", "t").column("k"),
                },
                text: Some(text.into()),
            },
        ))]
    };
    let lost = |declared: &str, written: &str, ids: &IdsFile| {
        let plan = after_the_swap(written);
        lost_comment(&Written::of(&plan), ids, &relation, &declaring(declared))
    };
    let ids = final_ids(&relation);
    let why = Some("a replacement column lost its declared comment");
    assert_eq!(lost("", "stray", &ids), why);
    assert_eq!(lost("said", "other", &ids), why);
    assert_eq!(lost("said", "said", &ids), None);
    for declared in ["", "said"] {
        assert_eq!(
            lost(declared, "said", &IdsFile::default()),
            Some("a replacement column has a comment and no recorded identity")
        );
    }
}
