use super::*;
use pbps_diff::order::deployment::{
    Sources,
    schedule::{Declarations, Facts, schedule},
};
use pbps_model::ColumnChange;
use pbps_model::ModuleChange;
use pbps_model::{Schema, ValueSource};

fn compile<E: Dialect>(
    engine: &E,
    f: &Fixture,
    base: &Schema,
    desired: &Schema,
    before: &ObjectDeps,
    goal: &ObjectDeps,
) -> pbps_diff::order::CanonicalPlan<E> {
    let before_side = pbps_diff::Side {
        schema: base,
        ids: &f.ids,
    };
    let mut hints = pbps_model::Hints::default();
    hints.annotations.recorded = before.clone();
    hints.annotations.declared = goal.clone();
    let planned = pbps_diff::diff(
        before_side,
        pbps_diff::Side {
            schema: desired,
            ids: &f.ids,
        },
        engine,
        &hints,
    )
    .unwrap();
    schedule(
        planned,
        &Declarations {
            schema: desired,
            sources: Sources {
                before: before_side,
                after: &f.ids,
            },
            annotations: &hints.annotations,
        },
        &Facts::default(),
        engine,
    )
    .unwrap()
    .changes
}

fn check<E: Dialect>(engine: E) {
    let f = Fixture::new("default", engine.name());
    let base = f.schema.clone();
    let mut desired = base.clone();
    let table = "app.t".parse().unwrap();
    desired.tables.get_mut(&table).unwrap().columns["x"].value_source = ValueSource::None;
    desired
        .modules
        .get_mut(&"app.f".parse().unwrap())
        .unwrap()
        .definition = if engine.name() == "postgres" {
        "() RETURNS integer LANGUAGE sql IMMUTABLE RETURN 8"
    } else {
        "() RETURNS integer AS BEGIN RETURN 8; END"
    }
    .into();
    let deps = ObjectDeps(vec![(
        f.owner.parse().unwrap(),
        ["app.f".parse().unwrap()].into(),
    )]);
    let removed = compile(&engine, &f, &base, &desired, &deps, &ObjectDeps::default());
    let edges = removed.annotation_edges().unwrap();
    if engine.module_edit() == pbps_model::ModuleEdit::Rebuild {
        let removal = removed
            .changes()
            .changes
            .iter()
            .position(|p| {
                matches!(
                    &p.change,
                    Change::Column(ColumnChange::AlterColumnDefault { to: None, .. })
                )
            })
            .unwrap();
        let provider = removed
            .changes()
            .changes
            .iter()
            .position(|p| {
                matches!(
                    &p.change,
                    Change::Module(ModuleChange::AlterModule { .. })
                        | Change::Module(ModuleChange::DropModule { .. })
                )
            })
            .unwrap();
        assert!(
            edges
                .iter()
                .any(|e| e.before == removal && e.after == provider)
        );
        assert!(removal < provider);
    } else {
        // A CREATE OR ALTER provider stays available, even though its
        // declaration has both an installation and a removal boundary.
        assert!(edges.is_empty());
    }
    // New facet installation still waits for the provider's new definition,
    // including on the engine that keeps the provider's object alive.
    let mut before_install = base.clone();
    before_install.tables.get_mut(&table).unwrap().columns["x"].value_source = ValueSource::None;
    let mut after_install = desired.clone();
    after_install.tables.get_mut(&table).unwrap().columns["x"].value_source =
        ValueSource::Default("7".into());
    let installed = compile(
        &engine,
        &f,
        &before_install,
        &after_install,
        &ObjectDeps::default(),
        &deps,
    );
    let provider = installed
        .changes()
        .changes
        .iter()
        .position(|p| {
            matches!(
                &p.change,
                Change::Module(ModuleChange::AlterModule { .. })
                    | Change::Module(ModuleChange::CreateModule { .. })
            )
        })
        .unwrap();
    let facet = installed
        .changes()
        .changes
        .iter()
        .position(|p| {
            matches!(
                &p.change,
                Change::Column(ColumnChange::AlterColumnDefault { to: Some(_), .. })
            )
        })
        .unwrap();
    assert!(
        installed
            .annotation_edges()
            .unwrap()
            .iter()
            .any(|e| e.before == provider && e.after == facet)
    );
    assert!(provider < facet);
}

#[test]
fn facet_installation_and_removal_use_the_same_engine_continuity_evidence() {
    check(pbps_pg::Postgres::new());
    check(pbps_mssql::Mssql);
}

#[test]
fn mssql_scratch_accepts_each_portable_facet_with_auxiliary_boundaries() {
    let engine = pbps_mssql::Mssql;
    for facet in FACETS {
        let f = Fixture::new(facet, "mssql");
        let input = f.bootstrap(&engine).unwrap();
        // The deferred external boundary exercises master's interleaved
        // auxiliary route even when no external declaration is supplied.
        let result = pbps_mssql::resolver::reconstruct::Reconstruction::with_chained(
            &engine,
            &input,
            &f.ids,
            &Default::default(),
            None,
            true,
        );
        assert!(result.is_ok(), "{facet}: {result:?}");
    }
}
