#[cfg(test)]
mod default_rebuild_matrix {
    use super::*;
    use pbps_model::ModuleChange;
    use pbps_model::ColumnChange;
    use pbps_model::PartitionChange;
    use pbps_model::TableChange;
    use crate::order::{Constraint, Schedule};
    use std::collections::BTreeMap;
    use pbps_model::operation::{ModuleEdits, Operations, PlanOwners, Snapshot};

    #[derive(Clone, Copy, Debug)]
    enum Step {
        Release(&'static str, &'static str),
        Restore(&'static str, &'static str),
        DropColumn(&'static str),
        AddColumn(&'static str),
        Rename(&'static str),
        DropTable(&'static str),
        CreateTable(&'static str),
        Retype,
        DropRoutine,
        CreateRoutine,
        Attach,
        Detach,
    }

    impl Step {
        fn matches(self, c: &Change) -> bool {
            match (self, c) {
                (
                    Self::Release(t, n),
                    Change::Column(ColumnChange::AlterColumnDefault {
                        column,
                        from: Some(_),
                        to: None,
                        ..
                    }),
                ) => {
                    column.table == t.parse::<pbps_model::TableName>().unwrap()
                        && column.name.raw() == n
                }
                (
                    Self::Release(t, n),
                    Change::Partition(PartitionChange::SetPartitionDefault {
                        table,
                        column,
                        from: Some(_),
                        to: None,
                        ..
                    }),
                ) => *table == t.parse::<pbps_model::TableName>().unwrap() && column.raw() == n,
                (
                    Self::Restore(t, n),
                    Change::Column(ColumnChange::AlterColumnDefault {
                        column,
                        to: Some(_),
                        ..
                    }),
                ) => {
                    column.table == t.parse::<pbps_model::TableName>().unwrap()
                        && column.name.raw() == n
                }
                (
                    Self::Restore(t, n),
                    Change::Partition(PartitionChange::SetPartitionDefault {
                        table,
                        column,
                        to: Some(_),
                        ..
                    }),
                ) => *table == t.parse::<pbps_model::TableName>().unwrap() && column.raw() == n,
                (Self::DropColumn(n), Change::Column(ColumnChange::DropColumn { column, .. })) => column.name.raw() == n,
                (Self::AddColumn(n), Change::Column(ColumnChange::AddColumn { name, .. })) => name.raw() == n,
                (Self::Rename(n), Change::Column(ColumnChange::RenameColumn { from, .. })) => from.raw() == n,
                (Self::DropTable(t), Change::Table(TableChange::DropTable { name, .. })) => {
                    *name == t.parse::<pbps_model::TableName>().unwrap()
                }
                (Self::CreateTable(t), Change::Table(TableChange::CreateTable { name, .. })) => {
                    *name == t.parse::<pbps_model::TableName>().unwrap()
                }
                (Self::Retype, Change::Column(ColumnChange::AlterColumnType { .. }))
                | (Self::DropRoutine, Change::Module(ModuleChange::DropModule { .. }))
                | (Self::CreateRoutine, Change::Module(ModuleChange::CreateModule { .. }))
                | (Self::Attach, Change::Partition(PartitionChange::AttachPartition { .. }))
                | (Self::Detach, Change::Partition(PartitionChange::DetachPartition { .. })) => true,
                _ => false,
            }
        }
    }

    struct Case {
        name: &'static str,
        fixture: fn() -> Fixture,
        edges: Vec<(Step, Step)>,
        absent: Vec<Step>,
    }

    fn fixture(base: Schema, desired: Schema, observations: Vec<SurfaceResolution>) -> Fixture {
        let before_ids = ids(&base, &IdsFile::default());
        // Rename fixtures supply identity intent explicitly below.
        let after_ids = before_ids.clone();
        Fixture {
            base,
            desired,
            before_ids,
            after_ids,
            resolution: observations,
        }
    }

    fn module(body: &str) -> pbps_model::Module {
        pbps_model::Module {
            kind: pbps_model::ModuleKind::Function,
            description: None,
            options: Default::default(),
            definition: format!("(integer) RETURNS integer LANGUAGE sql IMMUTABLE RETURN {body}"),
        }
    }

    fn routine() -> SurfaceResolution {
        let object = Some(BoundSurface {
            object: ObjectIdentity {
                class: "pg_proc".into(),
                name: vec!["app".into(), "f".into()],
                signature: vec![],
            },
            bindings: vec![],
            managed_inputs: BTreeSet::new(),
        });
        SurfaceResolution {
            surface: Surface::Module("app.f(integer)".parse().unwrap()),
            current: object.clone(),
            desired: object,
        }
    }

    fn shared_routine() -> Fixture {
        let mut base = partitioned(Some("app.f(0)"), Some("app.f(1)"));
        let f = "app.f(integer)".parse().unwrap();
        base.modules.insert(f, module("$1"));
        let mut desired = base.clone();
        desired
            .modules
            .insert("app.f(integer)".parse().unwrap(), module("$1+1"));
        let mut observations = vec![routine()];
        for t in ["app.t", "app.p"] {
            let table: pbps_model::TableName = t.parse().unwrap();
            observations.push(SurfaceResolution {
                surface: Surface::Default(table.column("d")),
                current: Some(bound(
                    "pg_attrdef",
                    &format!("{t}.d"),
                    &[Surface::Module("app.f(integer)".parse().unwrap())],
                    "f",
                )),
                desired: Some(bound(
                    "pg_attrdef",
                    &format!("{t}.d"),
                    &[Surface::Module("app.f(integer)".parse().unwrap())],
                    "f_v2",
                )),
            });
        }
        fixture(base, desired, observations)
    }

    fn retyped_default() -> Fixture {
        let mut f = shared_routine();
        f.base.tables.remove(&"app.p".parse().unwrap());
        f.desired.tables.remove(&"app.p".parse().unwrap());
        for schema in [&mut f.base, &mut f.desired] {
            schema
                .tables
                .get_mut(&"app.t".parse().unwrap())
                .unwrap()
                .partition_by = None;
        }
        f.desired
            .tables
            .get_mut(&"app.t".parse().unwrap())
            .unwrap()
            .columns
            .get_mut("d")
            .unwrap()
            .ty = "bigint".parse().unwrap();
        f.resolution
            .retain(|r| r.surface != Surface::Default("app.p.d".parse().unwrap()));
        f.before_ids = ids(&f.base, &IdsFile::default());
        f.after_ids = f.before_ids.clone();
        f
    }

    fn retyped_tree() -> Fixture {
        let mut f = shared_routine();
        for schema in [&mut f.base, &mut f.desired] {
            let parent = schema.tables.get_mut(&"app.t".parse().unwrap()).unwrap();
            parent
                .columns
                .insert("k".into(), Column::new("int".parse().unwrap()));
            parent.partition_by.as_mut().unwrap().columns = vec!["k".into()];
        }
        f.desired
            .tables
            .get_mut(&"app.t".parse().unwrap())
            .unwrap()
            .columns
            .get_mut("d")
            .unwrap()
            .ty = "bigint".parse().unwrap();
        f.before_ids = ids(&f.base, &IdsFile::default());
        f.after_ids = f.before_ids.clone();
        f
    }

    fn retyped_own_default() -> Fixture {
        let mut f = retyped_tree();
        for schema in [&mut f.base, &mut f.desired] {
            schema
                .tables
                .get_mut(&"app.t".parse().unwrap())
                .unwrap()
                .columns
                .get_mut("d")
                .unwrap()
                .value_source = pbps_model::ValueSource::None;
        }
        f.resolution
            .retain(|r| r.surface != Surface::Default("app.t.d".parse().unwrap()));
        f
    }

    #[test]
    fn a_parent_retype_runs_in_each_rebuilt_partitions_default_gap() {
        use Step::*;
        for (name, fixture, parent) in [
            ("retype/tree", retyped_tree as fn() -> Fixture, true),
            (
                "retype/own-default-only",
                retyped_own_default as fn() -> Fixture,
                false,
            ),
        ] {
            let mut edges = vec![
                (Release("app.p", "d"), Retype),
                (Retype, Restore("app.p", "d")),
            ];
            if parent {
                edges.extend([
                    (Release("app.t", "d"), Retype),
                    (Retype, Restore("app.t", "d")),
                ]);
            }
            check(&Case {
                name,
                fixture,
                edges,
                absent: if parent {
                    vec![]
                } else {
                    vec![Release("app.t", "d"), Restore("app.t", "d")]
                },
            });
        }
    }

    #[test]
    fn a_rebuilt_held_default_is_released_before_its_column_is_retyped() {
        check(&Case {
            name: "retype/held-default",
            fixture: retyped_default,
            edges: vec![
                (Step::Release("app.t", "d"), Step::Retype),
                (Step::Retype, Step::Restore("app.t", "d")),
            ],
            absent: vec![],
        });
    }

    #[test]
    fn a_retype_without_a_default_rebuild_keeps_the_ordinary_plan() {
        let mut f = retyped_default();
        f.base.modules.clear();
        f.desired.modules.clear();
        for schema in [&mut f.base, &mut f.desired] {
            schema
                .tables
                .get_mut(&"app.t".parse().unwrap())
                .unwrap()
                .columns
                .get_mut("d")
                .unwrap()
                .value_source = pbps_model::ValueSource::Default("7".into());
        }
        let before = crate::Side {
            schema: &f.base,
            ids: &f.before_ids,
        };
        let after = crate::Side {
            schema: &f.desired,
            ids: &f.after_ids,
        };
        let ordinary = crate::diff(before, after, &Candidates, &Hints::default()).unwrap();
        let held = Some(bound("pg_attrdef", "app.t.d", &[], "constant"));
        let planned = crate::resolver::plan_operations(
            before,
            after,
            &Hints::default(),
            &[SurfaceResolution {
                surface: Surface::Default("app.t.d".parse().unwrap()),
                current: held.clone(),
                desired: held,
            }],
            &Candidates,
        )
        .unwrap();
        assert_eq!(ordinary.changes.len(), 1, "{:?}", ordinary.changes);
        assert!(matches!(
            ordinary.changes[0].change,
            Change::Column(ColumnChange::AlterColumnType { .. })
        ));
        assert_eq!(
            serde_json::to_value(&planned.ordered.changes.changes).unwrap(),
            serde_json::to_value(&ordinary.changes).unwrap(),
        );
        planned
            .ordered
            .proof
            .validate(&planned.ordered.changes)
            .unwrap();
        let names = pbps_model::plan_names::PlanNames::of(&ordinary.changes, &f.after_ids).unwrap();
        let owners = PlanOwners::new(names, &f.before_ids, &f.after_ids);
        let before = Snapshot {
            schema: &f.base,
            ids: &f.before_ids,
        };
        let after = Snapshot {
            schema: &f.desired,
            ids: &f.after_ids,
        };
        let shadow =
            crate::order::shadow::analyse(&planned.operations, &owners, before, after, &Candidates).expect("read the analysis baseline");
        let step_effects = shadow.effects().expect("read every step");
        let baseline = crate::order::edges::Baseline::of(before, &owners).expect("read the test baseline");
        let violations = crate::order::verify::verify(
            planned.operations.as_slice(),
            step_effects,
            &baseline,
            &Default::default(),
        );
        assert!(
            violations.is_empty(),
            "retained-default replay: {violations:?}"
        );
    }

    fn replaced_column() -> Fixture {
        let t: pbps_model::TableName = "app.t".parse().unwrap();
        let mut base = Schema::default();
        base.tables.insert(
            t.clone(),
            Table {
                columns: [
                    ("a".into(), Column::new("int".parse().unwrap())),
                    ("c".into(), generated("a+1")),
                ]
                .into(),
                ..Default::default()
            },
        );
        let mut desired = base.clone();
        desired
            .tables
            .get_mut(&t)
            .unwrap()
            .columns
            .get_mut("c")
            .unwrap()
            .value_source = pbps_model::ValueSource::Default("1".into());
        let mut f = fixture(
            base,
            desired,
            vec![SurfaceResolution {
                surface: Surface::Default(t.column("c")),
                ..rebinds("app.t")
            }],
        );
        let uid = f.before_ids.column_uid(&t.column("c")).unwrap().clone();
        f.after_ids.columns.remove(&uid);
        f.after_ids
            .columns
            .insert("c_zzzzzz".parse().unwrap(), t.column("c"));
        f
    }

    fn parent_replaced_by_rename() -> Fixture {
        let mut f = fixture(
            tree("app.t", &["k", "d", "e"], "app.p", &[("d", "app.f(1)")]),
            tree("app.t", &["k", "d"], "app.p", &[("d", "app.f(1)")]),
            vec![rebinds("app.p")],
        );
        rename_parent(&mut f, false);
        f
    }

    fn rename_parent(f: &mut Fixture, table: bool) {
        let t: pbps_model::TableName = "app.t".parse().unwrap();
        let d = f.before_ids.column_uid(&t.column("d")).unwrap().clone();
        let e = f.before_ids.column_uid(&t.column("e")).unwrap().clone();
        f.after_ids = f.before_ids.clone();
        f.after_ids.columns.remove(&d);
        f.after_ids.columns.get_mut(&e).unwrap().name = "d".into();
        if table {
            let uid = f.before_ids.table_uid(&t).unwrap();
            *f.after_ids.tables.get_mut(uid).unwrap() = "app.u".parse().unwrap();
            for c in f.after_ids.columns.values_mut().filter(|c| c.table == t) {
                c.table = "app.u".parse().unwrap();
            }
        }
    }

    fn renamed_override(table: bool) -> Fixture {
        let parent = if table { "app.u" } else { "app.t" };
        let p: pbps_model::TableName = "app.p".parse().unwrap();
        let mut f = fixture(
            tree(
                "app.t",
                &["k", "d", "e"],
                "app.p",
                &[("d", "app.f(1)"), ("e", "app.f(2)")],
            ),
            tree(parent, &["k", "d"], "app.p", &[("d", "app.f(2)")]),
            vec![
                rebinds("app.p"),
                SurfaceResolution {
                    surface: Surface::Default(p.column("e")),
                    current: Some(bound("pg_attrdef", "app.p.e", &[], "f")),
                    desired: None,
                },
            ],
        );
        rename_parent(&mut f, table);
        f
    }

    fn parent_drop_add() -> Fixture {
        let mut f = shared_routine();
        // d is not the partition key: replacing it is an executable shape.
        f.base
            .tables
            .get_mut(&"app.t".parse().unwrap())
            .unwrap()
            .columns
            .insert("k".into(), Column::new("int".parse().unwrap()));
        f.base
            .tables
            .get_mut(&"app.t".parse().unwrap())
            .unwrap()
            .partition_by
            .as_mut()
            .unwrap()
            .columns = vec!["k".into()];
        f.desired
            .tables
            .get_mut(&"app.t".parse().unwrap())
            .unwrap()
            .columns
            .insert("k".into(), Column::new("int".parse().unwrap()));
        f.desired
            .tables
            .get_mut(&"app.t".parse().unwrap())
            .unwrap()
            .partition_by
            .as_mut()
            .unwrap()
            .columns = vec!["k".into()];
        f.before_ids = ids(&f.base, &IdsFile::default());
        f.after_ids = ids(&f.desired, &f.before_ids);
        let col = "app.t"
            .parse::<pbps_model::TableName>()
            .unwrap()
            .column("d");
        let uid = f.before_ids.column_uid(&col).unwrap().clone();
        f.after_ids.columns.remove(&uid);
        f.after_ids.columns.insert("c_zzzzzz".parse().unwrap(), col);
        f
    }

    fn replaced_owner(partition: bool) -> Fixture {
        let t: pbps_model::TableName = if partition { "app.p" } else { "app.t" }.parse().unwrap();
        let base = if partition {
            partitioned(None, Some("app.f(1)"))
        } else {
            let mut b = Schema::default();
            let mut c = Column::new("int".parse().unwrap());
            c.value_source = pbps_model::ValueSource::Default("app.f(1)".into());
            b.tables.insert(
                t.clone(),
                Table {
                    columns: [("d".into(), c)].into(),
                    ..Default::default()
                },
            );
            b
        };
        let mut f = fixture(
            base.clone(),
            base,
            vec![rebinds(if partition { "app.p" } else { "app.t" })],
        );
        let uid = f.before_ids.table_uid(&t).unwrap().clone();
        f.after_ids.tables.remove(&uid);
        f.after_ids
            .tables
            .insert("t_zzzzzz".parse().unwrap(), t.clone());
        let columns: Vec<_> = f
            .after_ids
            .columns
            .iter()
            .filter(|(_, c)| c.table == t)
            .map(|(u, c)| (u.clone(), c.clone()))
            .collect();
        for (u, c) in columns {
            f.after_ids.columns.remove(&u);
            f.after_ids.columns.insert("c_zzzzzz".parse().unwrap(), c);
        }
        f
    }

    fn transition(attach: bool) -> Fixture {
        let p: pbps_model::TableName = "app.p".parse().unwrap();
        let mut ordinary = partitioned(None, None);
        let mut c = Column::new("int".parse().unwrap());
        c.value_source = pbps_model::ValueSource::Default("app.f(1)".into());
        ordinary.tables.insert(
            p.clone(),
            Table {
                columns: [("d".into(), c)].into(),
                ..Default::default()
            },
        );
        let mut partition = partitioned(None, Some("app.f(1)"));
        partition
            .tables
            .get_mut(&p)
            .unwrap()
            .partition_of
            .as_mut()
            .unwrap()
            .bound = pbps_model::PartitionBound::Range {
            from: vec![pbps_model::BoundDatum::Value("0".into())],
            to: vec![pbps_model::BoundDatum::Value("10".into())],
        };
        let mut f = if attach {
            fixture(ordinary, partition, vec![rebinds("app.p")])
        } else {
            fixture(partition, ordinary, vec![rebinds("app.p")])
        };
        f.after_ids = ids(&f.desired, &f.before_ids);
        f
    }

    fn chain() -> Fixture {
        let t: pbps_model::TableName = "app.t".parse().unwrap();
        let p: pbps_model::TableName = "app.p".parse().unwrap();
        let mut f = fixture(
            tree("app.t", &["k", "d", "e"], "app.p", &[("d", "app.f(1)")]),
            tree("app.t", &["k", "e", "f"], "app.p", &[]),
            // A removed override is spelled as its removal is, through the
            // parent column's renames, as a column's own default is.
            vec![SurfaceResolution {
                surface: Surface::Default(p.column("e")),
                current: Some(bound("pg_attrdef", "app.p.d", &[], "f")),
                desired: None,
            }],
        );
        f.after_ids = f.before_ids.clone();
        for c in f.after_ids.columns.values_mut().filter(|c| c.table == t) {
            c.name = match c.name.raw() {
                "d" => "e",
                "e" => "f",
                _ => continue,
            }
            .into();
        }
        f
    }

    fn fallback() -> Fixture {
        let (f, dropped) = function("f", true);
        let mut base = partitioned(Some("0"), Some("app.f(1)"));
        base.modules.insert(f, module("$1"));
        let desired = partitioned(Some("0"), None);
        let p: pbps_model::TableName = "app.p".parse().unwrap();
        let observation = SurfaceResolution {
            surface: Surface::Default(p.column("d")),
            current: Some(bound(
                "pg_attrdef",
                "app.p.d",
                std::slice::from_ref(&dropped.surface),
                "f",
            )),
            desired: None,
        };
        fixture(base, desired, vec![keeps("app.t"), observation, dropped])
    }

    fn standing(inherited: bool) -> Fixture {
        let b = partitioned(Some("app.f(0)"), if inherited { None } else { Some("7") });
        fixture(
            b.clone(),
            b,
            vec![rebinds("app.t"), keeps("app.p")]
                .into_iter()
                .filter(|r| {
                    !inherited
                        || r.surface
                            != Surface::Default(
                                "app.p"
                                    .parse::<pbps_model::TableName>()
                                    .unwrap()
                                    .column("d"),
                            )
                })
                .collect(),
        )
    }

    /// The declared own default of `app.p.d` changes to one that binds
    /// something else, under each shape the plan can give its table.
    fn changed_own(parent: &str, to: &str) -> Fixture {
        let mut base = partitioned(Some("0"), Some("app.f(1)"));
        base.modules
            .insert("app.f(integer)".parse().unwrap(), module("$1"));
        let mut desired = partitioned(Some(parent), Some(to));
        desired.modules = base.modules.clone();
        let parent_default = if parent == "0" {
            keeps("app.t")
        } else {
            rebinds("app.t")
        };
        fixture(base, desired, vec![routine(), parent_default, rebinds("app.p")])
    }

    /// An ordinary column, renamed by the plan that changes its default: the
    /// declared edit is spelled at the new name, the release at the old one.
    fn renamed_column_changed_default() -> Fixture {
        let at: pbps_model::TableName = "app.t".parse().unwrap();
        let schema = |column: &str, default: &str| {
            let mut c = Column::new("int".parse().unwrap());
            c.value_source = pbps_model::ValueSource::Default(default.into());
            let mut schema = Schema::default();
            schema.tables.insert(
                at.clone(),
                Table {
                    columns: [(column.into(), c)].into(),
                    ..Default::default()
                },
            );
            schema
                .modules
                .insert("app.f(integer)".parse().unwrap(), module("$1"));
            schema
        };
        let mut f = fixture(
            schema("d", "app.f(1)"),
            schema("e", "3"),
            vec![
                routine(),
                // A renamed default is covered at both of its names.
                SurfaceResolution {
                    desired: None,
                    ..rebinds("app.t")
                },
                SurfaceResolution {
                    surface: Surface::Default(at.column("e")),
                    current: None,
                    ..rebinds("app.t")
                },
            ],
        );
        f.after_ids = f.before_ids.clone();
        let uid = f.before_ids.column_uid(&at.column("d")).unwrap().clone();
        f.after_ids.columns.get_mut(&uid).unwrap().name = "e".into();
        f
    }

    /// The parent's default changes its value and keeps its bindings, so only
    /// the partition's own is rebuilt, around the parent's ordinary edit.
    fn parent_value_changed() -> Fixture {
        let mut f = changed_own("2", "app.f(1)");
        for r in &mut f.resolution {
            if r.surface == Surface::Default("app.t.d".parse().unwrap()) {
                *r = keeps("app.t");
            }
        }
        f
    }

    /// A table attached with a default other than the one it declares as the
    /// partition's own. A detach cannot change it: the differ refuses one.
    fn attach_changed_own() -> Fixture {
        let mut f = transition(true);
        let p: pbps_model::TableName = "app.p".parse().unwrap();
        let table = f.desired.tables.get_mut(&p).unwrap();
        let of = table.partition_of.as_mut().unwrap();
        of.columns.get_mut("d").unwrap().default = Some("3".into());
        f
    }

    /// The old and new values of the steps on a default of `table`, in the
    /// order the plan runs them.
    #[allow(clippy::wildcard_enum_match_arm)]
    fn default_steps(
        changes: &[PlannedChange],
        of: &str,
    ) -> Vec<(Option<String>, Option<String>)> {
        let of: pbps_model::TableName = of.parse().unwrap();
        changes
            .iter()
            .filter_map(|planned| match &planned.change {
                Change::Column(ColumnChange::AlterColumnDefault {
                    column, from, to, ..
                }) if column.table == of => Some((from.clone(), to.clone())),
                Change::Partition(PartitionChange::SetPartitionDefault {
                    table, from, to, ..
                }) if *table == of => Some((from.clone(), to.clone())),
                _ => None,
            })
            .collect()
    }

    /// A release/restore pair replaces the declared edit it splits: keeping
    /// both sets the new value twice, the second time from a value the first
    /// already replaced.
    #[test]
    fn an_edit_split_into_release_and_restore_leaves_the_plan() {
        let cases: [(&str, Fixture, &str); 6] = [
            ("own", changed_own("0", "3"), "app.p"),
            ("column/renamed", renamed_column_changed_default(), "app.t"),
            ("own/attach", attach_changed_own(), "app.p"),
            ("own/parent-changed", changed_own("2", "app.f(1)"), "app.p"),
            ("own/both-changed", changed_own("2", "3"), "app.p"),
            ("own/parent-value-changed", parent_value_changed(), "app.p"),
        ];
        for (name, f, table) in cases {
            let before = crate::Side {
                schema: &f.base,
                ids: &f.before_ids,
            };
            let after = crate::Side {
                schema: &f.desired,
                ids: &f.after_ids,
            };
            let planned = crate::resolver::plan_operations(
                before,
                after,
                &Hints::default(),
                &f.resolution,
                &Candidates,
            )
            .unwrap_or_else(|e| panic!("{name}: {e:?}"));
            let changes = &planned.ordered.changes.changes;
            assert_default_edits_chain(name, changes, &f.before_ids, &f.after_ids);
            let new = if name.starts_with("own/parent") {
                "app.f(1)"
            } else {
                "3"
            };
            assert_eq!(
                default_steps(changes, table),
                [
                    (Some("app.f(1)".into()), None),
                    (None, Some(new.into())),
                ],
                "{name}: {changes:#?}"
            );
            // A parent's `SET DEFAULT` recurses into every partition, so the
            // partition's own is put back after it (DEC-1687.1).
            if name.starts_with("own/parent") || name == "own/both-changed" {
                let restored = |of: &str| {
                    let of: pbps_model::TableName = of.parse().unwrap();
                    changes.iter().rposition(|p| {
                        matches!(&p.change,
                            Change::Column(ColumnChange::AlterColumnDefault { column, to: Some(_), .. })
                                if column.table == of)
                            || matches!(&p.change,
                                Change::Partition(PartitionChange::SetPartitionDefault { table, to: Some(_), .. })
                                    if *table == of)
                    })
                };
                assert!(
                    restored("app.t") < restored("app.p"),
                    "{name}: {changes:#?}"
                );
            }
        }
    }

    /// An edit whose bindings stand is not split, so it stays one step.
    #[test]
    fn an_edit_the_resolved_order_does_not_split_stays_a_single_step() {
        let mut f = changed_own("0", "app.f(2)");
        for r in &mut f.resolution {
            if r.surface == Surface::Default("app.p.d".parse().unwrap()) {
                *r = keeps("app.p");
            }
        }
        let planned = crate::resolver::plan_operations(
            crate::Side {
                schema: &f.base,
                ids: &f.before_ids,
            },
            crate::Side {
                schema: &f.desired,
                ids: &f.after_ids,
            },
            &Hints::default(),
            &f.resolution,
            &Candidates,
        )
        .unwrap();
        assert_eq!(
            default_steps(&planned.ordered.changes.changes, "app.p"),
            [(Some("app.f(1)".into()), Some("app.f(2)".into()))]
        );
    }

    fn path(edges: impl IntoIterator<Item = (usize, usize)>, from: usize, to: usize) -> bool {
        let edges: Vec<_> = edges.into_iter().collect();
        let mut reached = BTreeSet::from([from]);
        let mut stack = vec![from];
        while let Some(a) = stack.pop() {
            for &(_, b) in edges.iter().filter(|(p, _)| *p == a) {
                if b == to {
                    return true;
                }
                if reached.insert(b) {
                    stack.push(b);
                }
            }
        }
        false
    }

    /// Every step on one default starts from the value the step before it
    /// left. A table's name is keyed by its recorded UID, and a column by the
    /// name it has after the plan's renames.
    #[allow(clippy::wildcard_enum_match_arm)]
    fn assert_default_edits_chain(
        case: &str,
        changes: &[PlannedChange],
        before_ids: &IdsFile,
        after_ids: &IdsFile,
    ) {
        let table = |name: &pbps_model::TableName| {
            before_ids
                .table_uid(name)
                .or_else(|| after_ids.table_uid(name))
                .unwrap()
                .clone()
        };
        let column = |t: &pbps_model::TableName, n: &pbps_model::ColumnName| {
            let at = t.column(n);
            before_ids
                .column_uid(&at)
                .and_then(|uid| after_ids.columns.get(uid))
                .map_or_else(|| n.clone(), |now| now.name.clone())
        };
        let mut left = BTreeMap::new();
        for planned in changes {
            let (key, from, to) = match &planned.change {
                Change::Column(ColumnChange::AlterColumnDefault {
                    column: at, from, to, ..
                }) => ((table(&at.table), column(&at.table, &at.name)), from, to),
                Change::Partition(PartitionChange::SetPartitionDefault {
                    table: at,
                    column: name,
                    from,
                    to,
                    ..
                }) => ((table(at), column(at, name)), from, to),
                _ => continue,
            };
            if let Some(previous) = left.insert(key.clone(), to.clone()) {
                assert_eq!(
                    *from, previous,
                    "{case} {key:?} starts from a value no step left: {changes:#?}"
                );
            }
        }
    }

    fn check(case: &Case) {
        let Fixture {
            base,
            desired,
            before_ids,
            after_ids,
            resolution,
        } = (case.fixture)();
        let before = crate::Side {
            schema: &base,
            ids: &before_ids,
        };
        let after = crate::Side {
            schema: &desired,
            ids: &after_ids,
        };
        let hints = Hints::default();
        let dialect = Candidates;
        println!("matrix case: {}", case.name);
        let (logical, prepared) =
            crate::resolver::prepare(before, after, &hints, &resolution, &dialect)
                .unwrap_or_else(|e| panic!("{} prepare: {e:?}", case.name));
        let ops = Operations::expanded(
            logical.changes.len(),
            prepared
                .origins
                .iter()
                .cloned()
                .zip(prepared.changes.changes.iter().cloned()),
            ModuleEdits::Rebuilt,
        );
        let names = pbps_model::plan_names::PlanNames::of(&logical.changes, &after_ids).unwrap();
        let owners = PlanOwners::new(names, &before_ids, &after_ids);
        let schedule: Schedule = crate::resolver::scheduled(
            &prepared.changes,
            &prepared.origins,
            &ops,
            &owners,
            &resolution,
            &hints.annotations.modules(after.schema),
            before,
            after,
            &dialect,
            &Default::default(),
        ).expect("read the schedule baseline");
        let planned =
            crate::resolver::plan_operations(before, after, &hints, &resolution, &dialect)
                .unwrap_or_else(|e| {
                    panic!(
                        "{} refused: {e:?}; prepared={:#?}",
                        case.name, prepared.changes
                    )
                });
        pbps_model::plan_names::PlanNames::of(&planned.ordered.changes.changes, &after_ids)
            .unwrap();
        planned
            .ordered
            .proof
            .validate(&planned.ordered.changes)
            .unwrap();
        assert_default_edits_chain(
            case.name,
            &planned.ordered.changes.changes,
            &before_ids,
            &after_ids,
        );
        for step in &case.absent {
            assert!(
                !planned
                    .operations
                    .iter()
                    .any(|op| step.matches(op.change())),
                "{} unexpected {step:?}",
                case.name
            );
        }
        for &(a, b) in &case.edges {
            let find = |operations: &Operations, s: Step| {
                let found: Vec<_> = operations
                    .iter()
                    .enumerate()
                    .filter(|(_, op)| s.matches(op.change()))
                    .map(|(i, _)| i)
                    .collect();
                assert_eq!(
                    found.len(),
                    1,
                    "{} {s:?}: {found:?}; {operations:#?}",
                    case.name
                );
                found[0]
            };
            let (a0, b0) = (find(&ops, a), find(&ops, b));
            assert!(
                path(
                    schedule.constraints().iter().map(|e| (e.before, e.after)),
                    a0,
                    b0
                ),
                "{} missing schedule edge/path {a:?} -> {b:?}; {:#?}",
                case.name,
                schedule.constraints()
            );
            let (a1, b1) = (find(&planned.operations, a), find(&planned.operations, b));
            assert!(
                path(
                    planned
                        .ordered
                        .proof
                        .edges()
                        .iter()
                        .map(|e| (e.before, e.after)),
                    a1,
                    b1
                ),
                "{} missing proof edge/path {a:?} -> {b:?}; {:#?}",
                case.name,
                planned.ordered.proof.edges()
            );
        }
        // Seal the exact settle edges/reasons, remapped by stable operation IDs.
        for Constraint {
            before: a,
            after: b,
            reason,
            ..
        } in schedule.constraints()
        {
            let pos = |i: usize| {
                planned
                    .operations
                    .iter()
                    .position(|op| op.id() == ops.as_slice()[i].id())
                    .unwrap()
            };
            assert!(
                planned.ordered.proof.edges().contains(&OrderEdge {
                    before: pos(*a),
                    after: pos(*b),
                    reason: *reason
                }),
                "{} lost constraint {a}->{b}: {reason:?}",
                case.name
            );
        }
        let shadow = crate::order::shadow::analyse(
            &planned.operations,
            &owners,
            Snapshot {
                schema: &base,
                ids: &before_ids,
            },
            Snapshot {
                schema: &desired,
                ids: &after_ids,
            },
            &dialect,
        ).expect("read the analysis baseline");
        let step_effects = shadow.effects().expect("read every step");
        let baseline = crate::order::edges::Baseline::of(
            Snapshot {
                schema: &base,
                ids: &before_ids,
            },
            &owners,
        ).expect("read the test baseline");
        let violations = crate::order::verify::verify(
            planned.operations.as_slice(),
            step_effects,
            &baseline,
            &hints.annotations.modules(after.schema),
        );
        assert!(
            violations.is_empty(),
            "{} replay: {violations:?}",
            case.name
        );
    }

    #[test]
    fn seven_default_rebuild_interactions_have_settle_edges_and_valid_proofs() {
        use Step::*;
        let cases = [
            Case {
                name: "draft1/replaced-column",
                fixture: replaced_column,
                edges: vec![(DropColumn("c"), AddColumn("c"))],
                absent: vec![Release("app.t", "c")],
            },
            Case {
                name: "draft1/shared-parent-partition-routine",
                fixture: shared_routine,
                edges: vec![
                    (Release("app.t", "d"), DropRoutine),
                    (Release("app.p", "d"), DropRoutine),
                    (DropRoutine, CreateRoutine),
                    (CreateRoutine, Restore("app.t", "d")),
                    (Restore("app.t", "d"), Restore("app.p", "d")),
                ],
                absent: vec![],
            },
            Case {
                name: "draft2/parent-replaced-by-rename",
                fixture: parent_replaced_by_rename,
                edges: vec![
                    (DropColumn("d"), Rename("e")),
                    (Rename("e"), Restore("app.p", "d")),
                ],
                absent: vec![Release("app.p", "d")],
            },
            Case {
                name: "draft2/parent-drop-add",
                fixture: parent_drop_add,
                edges: vec![
                    (Release("app.p", "d"), DropColumn("d")),
                    (DropColumn("d"), AddColumn("d")),
                    (AddColumn("d"), Restore("app.p", "d")),
                ],
                absent: vec![],
            },
            Case {
                name: "draft2/replaced-table",
                fixture: || replaced_owner(false),
                edges: vec![(DropTable("app.t"), CreateTable("app.t"))],
                absent: vec![Release("app.t", "d")],
            },
            Case {
                name: "draft2/detach",
                fixture: || transition(false),
                edges: vec![
                    (Release("app.p", "d"), Detach),
                    (Detach, Restore("app.p", "d")),
                ],
                absent: vec![],
            },
            Case {
                name: "draft3/parent-column-rename",
                fixture: || renamed_override(false),
                edges: vec![
                    (Release("app.p", "e"), Rename("e")),
                    (Rename("e"), Restore("app.p", "d")),
                ],
                absent: vec![],
            },
            Case {
                name: "draft4/parent-rename-chain",
                fixture: chain,
                edges: vec![
                    (Rename("e"), Release("app.p", "e")),
                    (Rename("d"), Release("app.p", "e")),
                ],
                absent: vec![],
            },
            Case {
                name: "draft4/parent-table-and-column-rename",
                fixture: || renamed_override(true),
                edges: vec![
                    (Release("app.p", "e"), Rename("e")),
                    (Rename("e"), Restore("app.p", "d")),
                ],
                absent: vec![],
            },
            Case {
                name: "ready1/replaced-partition",
                fixture: || replaced_owner(true),
                edges: vec![(DropTable("app.p"), CreateTable("app.p"))],
                absent: vec![Release("app.p", "d")],
            },
            Case {
                name: "ready2/attach",
                fixture: || transition(true),
                edges: vec![
                    (Release("app.p", "d"), Attach),
                    (Attach, Restore("app.p", "d")),
                ],
                absent: vec![],
            },
            Case {
                name: "ready2/fallback-releases-routine",
                fixture: fallback,
                edges: vec![(Release("app.p", "d"), DropRoutine)],
                absent: vec![],
            },
            Case {
                name: "ready3/standing-override",
                fixture: || standing(false),
                edges: vec![(Restore("app.t", "d"), Restore("app.p", "d"))],
                absent: vec![],
            },
            Case {
                name: "negative/inherited-default",
                fixture: || standing(true),
                edges: vec![(Release("app.t", "d"), Restore("app.t", "d"))],
                absent: vec![Release("app.p", "d"), Restore("app.p", "d")],
            },
        ];
        for case in &cases {
            check(case);
        }
    }
}
