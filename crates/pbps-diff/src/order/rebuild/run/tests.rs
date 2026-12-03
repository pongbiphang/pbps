use super::*;
use crate::order::rebuild_tests::fixture;
use pbps_dialect::MinimalDialect;
use pbps_model::PartitionChange;
use pbps_model::operation::{
    Binding, BindingRead, BindingReadError, Captured, Facet, Incarnation, Lifetime,
    OpeningBindings, Version, column_key,
};
use std::sync::atomic::{AtomicUsize, Ordering};

#[test]
fn inventory_checks_risk_strategy_scope_progress_and_budget() {
    let (root, base, target, addresses) = fixture::approval();
    let schema = Schema::default();
    let input = Input {
        root: &root,
        before: crate::Side {
            schema: &schema,
            ids: &base,
        },
        desired: crate::Side {
            schema: &schema,
            ids: &base,
        },
        catalog: &Catalog::default(),
        naming: &Fact::Absent,
        hints: &Hints::default(),
        mode: PlanMode::Transactional,
        opening: None,
    };
    let planned = |change| PlannedChange {
        risks: MinimalDialect.change_risks(&change),
        ..PlannedChange::new(change)
    };
    let prepared = Prepared {
        logical: vec![planned(Change::Partition(
            PartitionChange::RebuildPartitionedTable(Box::new(root.clone())),
        ))],
        target: target.validated().unwrap(),
        addresses,
        parts: fixture::changes()
            .into_iter()
            .skip(1)
            .zip([Purpose::Copy, Purpose::Analyze])
            .map(|(c, purpose)| PartStep {
                change: planned(c),
                purpose,
            })
            .collect(),
        closure: Closure::default(),
        slots: slots::Slots::default(),
        names: CatalogFacts::default(),
    };
    let rule = Rule {
        canonical: prepared.operations(),
        prepared,
        input: &input,
        dialect: &MinimalDialect,
    };
    let plan = || {
        order::propose(ChangeSet {
            changes: rule.prepared.logical.clone(),
        })
    };
    assert!(
        expand::expand(plan(), &rule, 0)
            .unwrap_err()
            .contains("rewrite budget of 0")
    );
    let all: Vec<_> = rule
        .prepared
        .parts
        .iter()
        .map(|p| p.change.clone())
        .collect();
    assert!(rule.select(&all).is_ok());
    let mut bad = all.clone();
    assert!(!bad[0].risks.is_empty());
    bad[0].risks.clear();
    assert!(rule.select(&bad).unwrap_err().contains("risk/mode"));
    bad = all.clone();
    bad[0].strategy.online = true;
    assert!(rule.select(&bad).unwrap_err().contains("risk/mode"));
    bad = all.clone();
    bad.push(all[0].clone());
    assert!(rule.select(&bad).unwrap_err().contains("duplicate"));
    assert!(
        rule.select(&rule.prepared.logical)
            .unwrap_err()
            .contains("unrelated")
    );
    assert!(
        rule.unmet(&all[1..])
            .unwrap_err()
            .contains("lost a logical split part")
    );
    bad = rule.prepared.logical.clone();
    bad[0].risks.clear();
    assert!(rule.unmet(&bad).unwrap_err().contains("root risk/mode"));
    struct Stuck<'a>(&'a Rule<'a>);
    impl Expansion for Stuck<'_> {
        type Obligation = Need;
        fn rule(&self) -> &'static str {
            "stuck-rebuild"
        }
        fn unmet(&self, _: &[PlannedChange]) -> Result<Vec<Need>, String> {
            Ok(vec![Need::Split])
        }
        fn expand(&self, plan: &[PlannedChange], need: &Need) -> Result<Rewrite, String> {
            self.0.expand(plan, need)
        }
        fn order(&self, plan: &[PlannedChange]) -> Result<Vec<Order>, String> {
            self.0.order(plan)
        }
    }
    assert!(
        expand::expand(plan(), &Stuck(&rule), expand::FACTOR)
            .unwrap_err()
            .contains("left it unmet")
    );
}

#[test]
fn a_composed_rebuild_obeys_the_same_engine_and_mode_gate() {
    let (mut root, base, desired, _) = fixture::approval();
    let schema = Schema::default();
    let input = |root: &RebuildPartitionedTable| -> Result<(), String> {
        let side = |ids| crate::Side {
            schema: &schema,
            ids,
        };
        crate::order::rebuild::prepare(
            &Input {
                root,
                before: side(&base),
                desired: side(&desired),
                catalog: &Catalog::default(),
                naming: &Fact::Absent,
                hints: &Hints::default(),
                mode: PlanMode::Transactional,
                opening: None,
            },
            &MinimalDialect,
            &mut |_, _, _| Ok(vec![]),
        )
        .map(|_| ())
    };
    // One link reaches the ordinary checks, which this dialect fails first.
    assert!(
        input(&root)
            .unwrap_err()
            .contains("rebuild requires PostgreSQL transactional mode")
    );
    root.earlier.push(root.intent.clone());
    let why = input(&root).unwrap_err();
    assert!(
        why.contains("rebuild requires PostgreSQL transactional mode"),
        "{why}"
    );
}

#[test]
fn a_surface_without_an_expected_key_does_not_consider_steps() {
    use pbps_model::operation::module_key;

    let key = module_key(&"app.v".parse().unwrap());
    let other = module_key(&"app.other".parse().unwrap());
    let candidates = [(2, &other), (3, &key)];
    assert_eq!(locate_surface(Some(&key), candidates.into_iter()), Some(3));
    assert_eq!(locate_surface(Some(&key), [(2, &other)].into_iter()), None);
    assert_eq!(
        locate_surface(
            None,
            candidates
                .into_iter()
                .inspect(|_| panic!("looked for a missing endpoint"))
        ),
        None
    );
}

/// `MinimalDialect`, with the parent's drop retiring an opening column and an
/// opening read that may find a standing view still bound to it.
struct Retirement {
    stated: bool,
    bound: bool,
    fails: bool,
    reads: AtomicUsize,
    /// The module creates both write `app.shared`; whether `app.a` also
    /// states a lifetime fact of it.
    writes: Option<bool>,
}

fn opening_column() -> Version {
    Version {
        object: column_key(&"c_aaaaaa".parse().unwrap()),
        facet: Facet::Shape,
        incarnation: Incarnation::Base,
    }
}

impl Dialect for Retirement {
    fn name(&self) -> &'static str {
        "rebuild retirement fixture"
    }
    fn lexicon(&self) -> pbps_dialect::Lexicon {
        MinimalDialect.lexicon()
    }
    fn quote_ident(&self, ident: &str) -> Result<String, pbps_dialect::DialectError> {
        MinimalDialect.quote_ident(ident)
    }
    fn normalize_type(
        &self,
        ty: &pbps_model::ColumnType,
    ) -> Result<pbps_model::ColumnType, pbps_dialect::DialectError> {
        MinimalDialect.normalize_type(ty)
    }
    fn type_change_risk(
        &self,
        from: &pbps_model::ColumnType,
        to: &pbps_model::ColumnType,
    ) -> pbps_dialect::TypeChangeRisk {
        MinimalDialect.type_change_risk(from, to)
    }
    fn validate_table(
        &self,
        name: &pbps_model::TableName,
        table: &pbps_model::Table,
    ) -> Vec<pbps_dialect::DialectError> {
        MinimalDialect.validate_table(name, table)
    }
    fn transaction_framing(
        &self,
        zone: &pbps_model::SessionZone,
    ) -> pbps_dialect::TransactionFraming {
        MinimalDialect.transaction_framing(zone)
    }
    fn probe_framing(&self) -> Option<pbps_dialect::TransactionFraming> {
        MinimalDialect.probe_framing()
    }
    fn fold_ident<'a>(&self, ident: &'a str) -> std::borrow::Cow<'a, str> {
        MinimalDialect.fold_ident(ident)
    }
    fn intermediate_tables(
        &self,
        change: &Change,
        strategy: Strategy,
    ) -> Result<Vec<pbps_model::TableName>, pbps_dialect::DialectError> {
        MinimalDialect.intermediate_tables(change, strategy)
    }
    fn engine_effects(
        &self,
        op: &Operation,
        _owners: &dyn Owners,
        _before: Snapshot<'_>,
        _after: Snapshot<'_>,
        _catalog: Option<&CatalogFacts>,
        _captured: &Captured,
    ) -> Result<Effects, OwnerError> {
        if let (Some(stated), Change::Module(pbps_model::ModuleChange::CreateModule { id, .. })) =
            (self.writes, op.change())
        {
            let object = ObjectKey::Module("app.shared".parse().unwrap());
            let started = (stated && *id == "app.a".parse().unwrap()).then(|| {
                Lifetime::Starts(Version {
                    object: object.clone(),
                    facet: Facet::Shape,
                    incarnation: Incarnation::Final,
                })
            });
            return Ok(Effects {
                rewrites: vec![Resource::Object(object, Incarnation::Final)],
                lifetimes: started.into_iter().collect(),
                ..Default::default()
            });
        }
        let parent = matches!(
            op.change(),
            Change::Table(TableChange::DropTable { uid, .. })
                if *uid == "t_aaaaaa".parse::<Uid>().unwrap()
        );
        Ok(Effects {
            lifetimes: (self.stated && parent)
                .then(|| Lifetime::Ends(opening_column()))
                .into_iter()
                .collect(),
            ..Default::default()
        })
    }
    fn opening_bindings(
        &self,
        operations: &[Operation],
        before: Snapshot<'_>,
        owners: &dyn Owners,
        evidence: Option<&OpeningBindings>,
    ) -> Result<OpeningBindings, BindingReadError> {
        self.reads.fetch_add(1, Ordering::Relaxed);
        if self.fails {
            return Err(BindingReadError::NotRead);
        }
        if evidence.is_some() {
            return MinimalDialect.opening_bindings(operations, before, owners, evidence);
        }
        let view = Version {
            object: ObjectKey::Module("app.reader".parse().unwrap()),
            facet: Facet::Definition,
            incarnation: Incarnation::Base,
        };
        let bound = self.bound.then(|| Binding {
            consumer: view.clone(),
            input: opening_column(),
        });
        let read = BindingRead::Observed(bound.into_iter().collect());
        Ok([(view, Ok(read))].into())
    }
}

/// Certifies the smallest rebuild the final verification accepts. `described`
/// names the views it also creates, in the order the sequence runs them; the
/// ids they carry are those of `app.a` then `app.b`.
fn certify_retirement(
    described: &[&str],
    dialect: &Retirement,
    opening: Option<&OpeningBindings>,
) -> Result<(), String> {
    let (root, base, desired, addresses) = fixture::approval();
    let column = |ty: &str| {
        let mut table = Table::default();
        table
            .columns
            .insert("k".into(), pbps_model::Column::new(ty.parse().unwrap()));
        table
    };
    let mut schema = Schema::default();
    schema
        .tables
        .insert("app.p".parse().unwrap(), column("integer"));
    schema
        .tables
        .insert("app.p1".parse().unwrap(), Table::default());
    let empty = Schema::default();
    let (catalog, hints) = (Catalog::default(), Hints::default());
    let input = Input {
        root: &root,
        before: crate::Side {
            schema: &schema,
            ids: &base,
        },
        desired: crate::Side {
            schema: &empty,
            ids: &desired,
        },
        catalog: &catalog,
        naming: &Fact::Absent,
        hints: &hints,
        mode: PlanMode::Transactional,
        opening,
    };
    // The smallest inventory the final verification accepts: the new tree,
    // its copy and analysis, then the old tree's retirement.
    let fixtures = fixture::changes();
    let Change::Partition(PartitionChange::CopyTableRows(copy)) = &fixtures[1] else {
        panic!("copy fixture")
    };
    let create = |relation: &RebuildRelation, table: Table| {
        Change::Table(TableChange::CreateTable {
            uid: relation.uid.clone(),
            name: relation.name.clone(),
            table: Box::new(table),
            beside_default: None,
            moves_at_most: None,
        })
    };
    let retire = |uid: &str, name: &str| {
        Change::Table(TableChange::DropTable {
            uid: uid.parse().unwrap(),
            name: name.parse().unwrap(),
            detach_from: None,
        })
    };
    let view = |name: &str| {
        Change::Module(pbps_model::ModuleChange::CreateModule {
            id: format!("app.{name}").parse().unwrap(),
            module: Box::new(pbps_model::Module {
                kind: pbps_model::ModuleKind::View,
                description: None,
                definition: "SELECT 1".into(),
                options: Default::default(),
            }),
        })
    };
    let mut parts = vec![
        (create(&copy.target, column("bigint")), Purpose::Tree),
        (
            create(&copy.target_partitions[0], Table::default()),
            Purpose::Tree,
        ),
        (fixtures[1].clone(), Purpose::Copy),
        (fixtures[2].clone(), Purpose::Analyze),
        (retire("t_aaaaba", "app.p1"), Purpose::Retire),
        (retire("t_aaaaaa", "app.p"), Purpose::Retire),
    ];
    let mut names = described.to_vec();
    names.sort_unstable();
    let views = names.iter().map(|name| (view(name), Purpose::Describe));
    parts.splice(4..4, views);
    let prepared = Prepared {
        logical: vec![PlannedChange::new(Change::Partition(
            PartitionChange::RebuildPartitionedTable(Box::new(root.clone())),
        ))],
        target: desired.clone().validated().unwrap(),
        addresses: addresses.clone(),
        parts: parts
            .iter()
            .map(|(change, purpose)| PartStep {
                change: PlannedChange {
                    risks: dialect.change_risks(change),
                    ..PlannedChange::new(change.clone())
                },
                purpose: *purpose,
            })
            .collect(),
        closure: Closure::default(),
        slots: slots::Slots::default().with_effects(vec![Default::default(); parts.len()]),
        names: CatalogFacts::default(),
    };
    let mut changes: Vec<PlannedChange> = prepared.parts.iter().map(|p| p.change.clone()).collect();
    for (at, name) in described.iter().enumerate() {
        changes[4 + at] = prepared.parts[4 + names.binary_search(name).unwrap()]
            .change
            .clone();
    }
    // What `finish::rebuild` runs before it certifies the sequence.
    verify_plan(&input, &prepared, &ChangeSet { changes }, dialect)
}

fn retirement(stated: bool, bound: bool) -> Retirement {
    Retirement {
        stated,
        bound,
        fails: false,
        reads: AtomicUsize::new(0),
        writes: None,
    }
}

#[test]
fn a_rebuild_accepts_a_dropped_writer_fallback() {
    let certify = |described: &[&str], stated| {
        let dialect = Retirement {
            writes: Some(stated),
            ..retirement(false, false)
        };
        certify_retirement(described, &dialect, None)
    };
    assert_eq!(certify(&["a", "b"], true), Ok(()));
    // Against the ids, which a lifetime fact of the object lets give way.
    assert_eq!(certify(&["b", "a"], true), Ok(()));
    // With no lifetime fact the ids are the order of the two writes.
    assert_eq!(certify(&["a", "b"], false), Ok(()));
    let why = certify(&["b", "a"], false).unwrap_err();
    assert!(why.contains("rebuild replay refused"), "{why}");
}

#[test]
fn a_rebuild_reads_opening_bindings_before_certifying_a_retirement() {
    let certify = |dialect: &Retirement, opening: Option<&OpeningBindings>| {
        certify_retirement(&[], dialect, opening)
    };
    let dialect = retirement;
    // A plan without lifetime facts never asks for opening bindings.
    let silent = dialect(false, true);
    assert_eq!(certify(&silent, None), Ok(()));
    assert_eq!(silent.reads.load(Ordering::Relaxed), 0);
    // With them it asks once, and an input nothing holds may be retired.
    let free = dialect(true, false);
    assert_eq!(certify(&free, None), Ok(()));
    assert_eq!(free.reads.load(Ordering::Relaxed), 1);
    // A view still bound to the retired column refuses the rebuild.
    let why = certify(&dialect(true, true), None).unwrap_err();
    assert!(why.contains("cannot retire"), "{why}");
    // So does that binding when the caller supplies the evidence.
    let view = Version {
        object: ObjectKey::Module("app.reader".parse().unwrap()),
        facet: Facet::Definition,
        incarnation: Incarnation::Base,
    };
    let bound = Binding {
        consumer: view.clone(),
        input: opening_column(),
    };
    let supplied: OpeningBindings = [(view, Ok(BindingRead::Observed([bound].into())))].into();
    let why = certify(&free, Some(&supplied)).unwrap_err();
    assert!(why.contains("cannot retire"), "{why}");
    // A failed read refuses the rebuild with that failure.
    let denied = Retirement {
        fails: true,
        ..dialect(true, false)
    };
    let why = certify(&denied, None).unwrap_err();
    assert!(why.contains("cannot read the opening bindings"), "{why}");
    assert_eq!(denied.reads.load(Ordering::Relaxed), 1);
}
