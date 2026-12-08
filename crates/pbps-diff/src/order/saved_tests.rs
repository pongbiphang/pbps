use super::{ArtifactView, PlanView, admit, seal, singleton};
use pbps_dialect::MinimalDialect;
use pbps_model::ExtensionChange;
use pbps_model::IndexChange;
use pbps_model::RoleChange;
use pbps_model::SearchChange;
use pbps_model::TypeValueChange;
use pbps_model::{
    Change, ChangeSet, IdsFile, PlanBaseline, PlanMode, PlanOrigin, PlannedChange, SavedPlan,
};
use std::path::Path;

fn wire() -> SavedPlan {
    SavedPlan::new(
        PlanOrigin::Database,
        "minimal",
        "2026-10-22T00:00:00Z",
        PlanBaseline {
            description: "target".into(),
            checksum: "baseline".into(),
            database_collation: None,
            time_zone: None,
        },
        ChangeSet {
            changes: vec![PlannedChange::new(Change::Role(RoleChange::CreateRole {
                uid: "r_aaaaaa".parse().unwrap(),
                name: "reader".into(),
            }))],
        },
        IdsFile::default(),
    )
}

fn refusal(plan: SavedPlan, approved: &str) -> String {
    admit(plan, &MinimalDialect, Path::new("plan.json"), approved)
        .unwrap_err()
        .to_string()
}

#[test]
fn admission_accepts_a_matching_plan_without_changing_its_order_or_checksum() {
    for mode in [PlanMode::Transactional, PlanMode::Staged] {
        let mut plan = wire();
        plan.mode = mode;
        let checksum = plan.wire_fingerprint();
        let admitted = admit(
            plan.clone(),
            &MinimalDialect,
            Path::new("plan.json"),
            &checksum,
        )
        .unwrap();
        let executable: &dyn PlanView<MinimalDialect> = &admitted;
        assert_eq!(executable.mode(), mode);
        assert_eq!(admitted.wire(), &plan);
        assert_eq!(admitted.checksum(), checksum);
    }
}

#[test]
fn admission_refuses_an_unapproved_checksum_before_preview_or_dialect_checks() {
    let mut plan = wire();
    let checksum = plan.wire_fingerprint();
    let error = refusal(plan.clone(), "approved");
    assert!(error.contains("approved checksum: approved"));
    assert!(error.contains(&format!("plan checksum now: {checksum}")));
    plan.origin = PlanOrigin::Preview;
    plan.dialect = "another".into();
    let checksum = plan.wire_fingerprint();
    assert_eq!(
        refusal(plan, "approved"),
        format!(
            "`plan.json` no longer matches the artifact approved at the deployment gate.\n\
             approved checksum: approved\n\
             plan checksum now: {checksum}\n\
             Do not approve the new value implicitly: retrieve the reviewed artifact or run \
             `pbps explain --plan ...` and send it through approval again."
        )
    );
}

#[test]
fn admission_refuses_a_preview_before_dialect_or_payload_checks() {
    let mut plan = wire();
    plan.origin = PlanOrigin::Preview;
    let expected = "`plan.json` is an offline preview, not an applyable plan.\n\
                    Recompute it against the target with `pbps plan --db ... --out plan.json`.";
    assert_eq!(refusal(plan.clone(), &plan.wire_fingerprint()), expected);
    plan.dialect = "another".into();
    plan.mode = PlanMode::Staged;
    plan.changes.changes.clear();
    let checksum = plan.wire_fingerprint();
    assert_eq!(refusal(plan, &checksum), expected);
}

#[test]
fn admission_refuses_another_dialect_before_payload_checks_and_escapes_its_name() {
    let mut plan = wire();
    plan.dialect = "another\nengine".into();
    let expected = "`plan.json` was computed for another\\nengine and this project is minimal";
    assert_eq!(refusal(plan.clone(), &plan.wire_fingerprint()), expected);
    plan.mode = PlanMode::Staged;
    plan.changes.changes.clear();
    let checksum = plan.wire_fingerprint();
    assert_eq!(refusal(plan, &checksum), expected);
}

#[test]
fn admission_refuses_an_old_version_before_checksum_checks() {
    let mut plan = wire();
    plan.version = 0;
    assert_eq!(
        refusal(plan, "unapproved"),
        format!(
            "`plan.json` is a version 0 plan and this tool understands version {}.\n\
             Recompute it with `pbps plan --db ... --out ...` and review the new artifact for approval.",
            pbps_model::plan::CURRENT_VERSION
        )
    );
}

/// The same number is three results, and a different or an absent fingerprint
/// is refused before the checksum is looked at (DEC-2412.2).
#[test]
fn admission_refuses_a_plan_another_build_wrote_before_checksum_checks() {
    let current = pbps_model::format::PLAN.identity();
    let mut plan = wire();
    plan.format_fingerprint = Some("ab".repeat(32));
    assert_eq!(
        refusal(plan.clone(), "unapproved"),
        format!(
            "`plan.json` was written by a different development build of pbps (plan format {}, \
             fingerprint abababababab; this build's fingerprint is {}).\n\
             Recompute it with `pbps plan --db ... --out ...` on this build and review the new \
             artifact for approval.",
            pbps_model::plan::CURRENT_VERSION,
            &current[..12]
        )
    );
    plan.format_fingerprint = None;
    let error = refusal(plan, "unapproved");
    assert!(error.contains("no fingerprint recorded"), "{error}");
    // Negative: this build's own plan reaches the checksum check.
    let error = refusal(wire(), "unapproved");
    assert!(error.contains("approved checksum: unapproved"), "{error}");
}

#[test]
fn the_saved_plan_validation_refuses_a_plan_another_build_wrote() {
    let mut plan = wire();
    plan.format_fingerprint = Some("ab".repeat(32));
    let error = super::validate_saved_plan(&plan, &MinimalDialect)
        .unwrap_err()
        .to_string();
    assert!(
        error.starts_with("this saved plan was written by a different development build"),
        "{error}"
    );
    assert!(
        error.contains("Recompute it with `pbps plan --db ... --out ...` on this build"),
        "{error}"
    );
    plan.format_fingerprint = None;
    let error = super::validate_saved_plan(&plan, &MinimalDialect)
        .unwrap_err()
        .to_string();
    assert!(error.contains("no fingerprint recorded"), "{error}");
    assert!(super::validate_saved_plan(&wire(), &MinimalDialect).is_ok());
}

#[test]
fn admission_still_refuses_invalid_payloads_after_the_outer_checks_pass() {
    let mut plan = wire().staged();
    plan.changes.changes.clear();
    let checksum = plan.wire_fingerprint();
    assert!(
        refusal(plan, &checksum)
            .contains("a staged plan must contain exactly one logical change; this artifact has 0")
    );
}

#[test]
fn sealing_refuses_a_mode_mismatch_in_both_directions_by_name() {
    for mode in [PlanMode::Transactional, PlanMode::Staged] {
        let mut plan = wire();
        let ordered = singleton(plan.changes.changes[0].clone(), mode, &MinimalDialect);
        plan.mode = match mode {
            PlanMode::Transactional => PlanMode::Staged,
            PlanMode::Staged => PlanMode::Transactional,
        };
        let expected = format!(
            "the saved plan mode {} does not match the ordered plan mode {mode}",
            plan.mode,
        );
        assert_eq!(seal(ordered, plan).unwrap_err().to_string(), expected);
    }
}

#[test]
fn sealing_still_refuses_payload_edits_with_a_matching_mode() {
    let mut plan = wire();
    let ordered = singleton(plan.changes.changes[0].clone(), plan.mode, &MinimalDialect);
    plan.changes.changes.clear();
    assert_eq!(
        seal(ordered, plan).unwrap_err().to_string(),
        "the resolver ordering proof does not describe this change sequence"
    );
}

#[test]
fn sealing_refuses_relabeling_the_ordered_engine_and_escapes_the_wire_name() {
    let mut plan = wire();
    let ordered = singleton(plan.changes.changes[0].clone(), plan.mode, &MinimalDialect);
    plan.dialect = "another\nengine".into();
    assert_eq!(
        seal(ordered, plan).unwrap_err().to_string(),
        "the saved plan dialect another\\nengine does not match the ordered plan dialect minimal"
    );
}

#[test]
fn rebuild_parts_without_an_intent_record_are_still_refused_at_admission() {
    let changes: Vec<Change> = serde_json::from_str(include_str!(
        "../../../pbps-model/tests/fixtures/rebuild_operations.json"
    ))
    .unwrap();
    use super::rebuild_tests::fixture as recipe_fixture;
    for change in changes
        .into_iter()
        .chain([Change::Index(IndexChange::BuildPartitionedIndex(Box::new(
            recipe_fixture::index_recipe(),
        )))])
    {
        let name = change.table().unwrap().shown().to_string();
        let mut plan = wire();
        plan.changes = ChangeSet {
            changes: vec![PlannedChange::new(change)],
        };
        let error = refusal(plan.clone(), &plan.wire_fingerprint());
        assert!(
            error.contains("cannot be admitted") && error.contains(&name),
            "{error}"
        );
        assert!(refusal(plan, "wrong checksum").contains("approved checksum"));
    }
}

fn rebuild_step(uid: &str, tmp: &str, step: pbps_model::EnumRebuildStep) -> (IdsFile, Change) {
    let uid: pbps_model::Uid = uid.parse().unwrap();
    let name: pbps_model::TypeRef = "app.e".parse().unwrap();
    let ids = IdsFile {
        types: [("y_000001".parse().unwrap(), name.clone())].into(),
        ..Default::default()
    };
    let change = Change::TypeValue(TypeValueChange::EnumRebuild {
        uid,
        name,
        tmp: tmp.parse().unwrap(),
        step,
    });
    (ids, change)
}

/// Admission counts as the planner does (DEC-2729.4): the comments written on what a
/// rebuild made anew are part of that one change. Negative: a type this plan does not
/// rebuild keeps its comment as a change of its own.
#[test]
fn a_rebuilds_comments_are_part_of_its_one_logical_change() {
    use pbps_model::{ChangeSet, CommentTarget, PlannedChange, TablePropertyChange};
    let step = pbps_model::EnumRebuildStep::Create {
        definition: Box::new(pbps_model::ManagedType::Enum { values: vec![] }),
        removed: vec![],
        ordinal: 0,
        over: None,
        why: None,
    };
    let (_, rebuild) = rebuild_step("y_000001", "app.pbps_rebuild_y_000001", step);
    let comment = |uid: &str| {
        Change::TableProperty(TablePropertyChange::SetComment {
            target: CommentTarget::Type {
                uid: uid.parse().unwrap(),
                name: "app.e".parse().unwrap(),
            },
            text: None,
        })
    };
    let count = |changes: Vec<Change>| {
        super::saved::logical_changes(&ChangeSet {
            changes: changes.into_iter().map(PlannedChange::new).collect(),
        })
    };
    assert_eq!(count(vec![rebuild.clone(), comment("y_000001")]), 1);
    assert_eq!(count(vec![rebuild, comment("y_000002")]), 2);
    assert_eq!(count(vec![comment("y_000001")]), 1);
}

/// The swap drops one type and renames another to its name, so an edited plan
/// must not be able to aim it at a type that is not the replacement pbps made
/// (DEC-1635.7).
#[test]
fn an_edited_rebuild_cannot_point_its_swap_at_another_type() {
    use pbps_model::{EnumRebuildStep, ManagedType};
    let swap = || EnumRebuildStep::Swap {
        definition: Box::new(ManagedType::Enum { values: vec![] }),
        comment: None,
        depth: 0,
        over: None,
    };
    let (ids, change) = rebuild_step("y_000001", "app.pbps_rebuild_y_000001", swap());
    assert!(super::saved::rebuild_is_well_formed(&ids, &change));
    for (uid, tmp) in [
        ("y_000001", "app.users"),
        ("y_000001", "other.pbps_rebuild_y_000001"),
        ("y_000002", "app.pbps_rebuild_y_000001"),
    ] {
        let (ids, change) = rebuild_step(uid, tmp, swap());
        assert!(
            !super::saved::rebuild_is_well_formed(&ids, &change),
            "{uid} {tmp}"
        );
    }
    // A retype names a column, not another kind of object.
    let retype = |column: &str| EnumRebuildStep::Retype {
        column_uid: column.parse().unwrap(),
        column: "app.t.m".parse().unwrap(),
        to: pbps_model::ColumnType::reference("app.e".parse().unwrap()),
        array: false,
        values: Box::new(pbps_model::ValueChange::Relabel { removed: vec![] }),
    };
    let (ids, change) = rebuild_step("y_000001", "app.pbps_rebuild_y_000001", retype("c_aaaaaa"));
    assert!(super::saved::rebuild_is_well_formed(&ids, &change));
    let (ids, change) = rebuild_step("y_000001", "app.pbps_rebuild_y_000001", retype("t_aaaaaa"));
    assert!(!super::saved::rebuild_is_well_formed(&ids, &change));
}

fn package_plan() -> SavedPlan {
    use pbps_model::{Extension, ExtensionPin, ExtensionProvider};
    let definition = Extension {
        schema: "ext".into(),
        version: "1.5".into(),
    };
    let mut plan = wire();
    plan.changes.changes = vec![
        PlannedChange::new(Change::Extension(ExtensionChange::CreateExtension {
            uid: "e_000001".parse().unwrap(),
            name: "cube".into(),
            definition: definition.clone(),
            requires: Default::default(),
        })),
        PlannedChange::new(Change::Extension(ExtensionChange::CreateExtension {
            uid: "e_000002".parse().unwrap(),
            name: "earthdistance".into(),
            definition: definition.clone(),
            requires: ["e_000001".parse().unwrap()].into(),
        })),
    ];
    plan.ids.extensions = [
        ("e_000001".parse().unwrap(), "cube".into()),
        ("e_000002".parse().unwrap(), "earthdistance".into()),
    ]
    .into();
    plan.extension_pins = ["e_000001", "e_000002"]
        .iter()
        .zip(["cube", "earthdistance"])
        .map(|(uid, name)| ExtensionPin {
            uid: uid.parse().unwrap(),
            name: name.into(),
            definition: definition.clone(),
            manifest: ExtensionProvider {
                definition: definition.clone(),
                requires: Default::default(),
                members: Default::default(),
            },
        })
        .collect();
    plan
}

/// Each create is sealed with exactly one manifest that says the same thing
/// the change does, so no edited part of a plan can send a statement to the
/// vet with another package's evidence (DEC-2447.6).
#[test]
fn every_create_has_exactly_its_own_pin_and_every_pin_its_create() {
    let check = |plan: &SavedPlan| super::saved::package_pins_match_their_creates(plan);
    assert!(check(&package_plan()).is_ok());
    type Edit = (&'static str, fn(&mut SavedPlan));
    let edits: [Edit; 9] = [
        ("a create with no pin", |p| {
            p.extension_pins.pop();
        }),
        ("a pin with no create", |p| {
            p.changes.changes.pop();
        }),
        ("a pin twice", |p| {
            let again = p.extension_pins[0].clone();
            p.extension_pins.push(again);
        }),
        ("another version in the pin", |p| {
            p.extension_pins[0].definition.version = "1.6".into();
        }),
        ("another schema in the manifest", |p| {
            p.extension_pins[1].manifest.definition.schema = "other".into();
        }),
        ("another name in the pin", |p| {
            p.extension_pins[0].name = "hstore".into();
        }),
        ("a uid the ids do not hold", |p| {
            p.ids.extensions.remove(&"e_000001".parse().unwrap());
        }),
        ("an edge to a package the plan does not create", |p| {
            if let Change::Extension(ExtensionChange::CreateExtension { requires, .. }) =
                &mut p.changes.changes[1].change
            {
                requires.insert("e_000009".parse().unwrap());
            }
        }),
        ("an edge to itself", |p| {
            if let Change::Extension(ExtensionChange::CreateExtension { requires, .. }) =
                &mut p.changes.changes[0].change
            {
                requires.insert("e_000001".parse().unwrap());
            }
        }),
    ];
    for (what, edit) in edits {
        let mut plan = package_plan();
        edit(&mut plan);
        let error = check(&plan).expect_err(what).to_string();
        assert!(
            error.contains("extension evidence disagrees"),
            "{what}: {error}"
        );
    }
}

/// The check is part of admission, not only a function that exists: an edited
/// plan whose create lost its pin is refused by `admit`, before a statement,
/// and the plan as written gets past it.
#[test]
fn admission_refuses_a_create_whose_pin_was_removed() {
    let mut plan = package_plan();
    plan.extension_pins.pop();
    let checksum = plan.wire_fingerprint();
    let error = refusal(plan, &checksum);
    assert!(error.contains("extension evidence disagrees"), "{error}");
    let whole = package_plan();
    let checksum = whole.wire_fingerprint();
    assert!(admit(whole, &MinimalDialect, Path::new("plan.json"), &checksum).is_ok());
}

/// A plan that drops `cube` and `earthdistance` (which requires it): each drop
/// is sealed with one manifest, the plan's identities tombstone both with a
/// reason, and the requirer is dropped by the same plan.
fn drop_plan() -> SavedPlan {
    let definition = pbps_model::Extension {
        schema: "ext".into(),
        version: "1.0".into(),
    };
    let mut plan = wire();
    plan.changes.changes = vec![
        PlannedChange::new(Change::Extension(ExtensionChange::DropExtension {
            uid: "e_000002".parse().unwrap(),
            name: "earthdistance".into(),
            definition: definition.clone(),
            requirers: Default::default(),
            releases: Default::default(),
            index_releases: Default::default(),
            search_releases: Default::default(),
        })),
        PlannedChange::new(Change::Extension(ExtensionChange::DropExtension {
            uid: "e_000001".parse().unwrap(),
            name: "cube".into(),
            definition: definition.clone(),
            requirers: ["e_000002".parse().unwrap()].into(),
            releases: Default::default(),
            index_releases: Default::default(),
            search_releases: Default::default(),
        })),
    ];
    plan.ids.tombstones = [("e_000001", "cube"), ("e_000002", "earthdistance")]
        .into_iter()
        .map(|(uid, name)| {
            (
                uid.parse().unwrap(),
                pbps_model::Tombstone {
                    require: None,
                    was: name.into(),
                    dropped_at: "2026-11-02".into(),
                    reason: "retired".into(),
                    operator: "test".into(),
                },
            )
        })
        .collect();
    plan.extension_drops = ["e_000001", "e_000002"]
        .iter()
        .zip(["cube", "earthdistance"])
        .map(|(uid, name)| pbps_model::ExtensionDropPin {
            uid: uid.parse().unwrap(),
            name: name.into(),
            definition: definition.clone(),
            manifest: pbps_model::ExtensionProvider {
                definition: definition.clone(),
                requires: Default::default(),
                members: Default::default(),
            },
            outside: Default::default(),
            routines: Default::default(),
        })
        .collect();
    plan
}

/// Each drop is sealed with exactly one manifest that says the same thing the
/// change does, recorded by a tombstone with a reason and no live entry, and a
/// requirer it waits for is dropped by the plan too (DEC-2447.8).
#[test]
fn every_drop_has_exactly_its_own_pin_a_tombstone_and_the_requirers_it_waits_for() {
    let check = |plan: &SavedPlan| super::saved::package_pins_match_their_drops(plan);
    assert!(check(&drop_plan()).is_ok());
    type Edit = (&'static str, fn(&mut SavedPlan));
    let edits: [Edit; 9] = [
        ("a drop with no pin", |p| {
            p.extension_drops.pop();
        }),
        ("a pin with no drop", |p| {
            p.changes.changes.pop();
        }),
        ("a pin twice", |p| {
            let again = p.extension_drops[0].clone();
            p.extension_drops.push(again);
        }),
        ("another version in the pin", |p| {
            p.extension_drops[0].definition.version = "1.6".into();
        }),
        ("another schema in the manifest", |p| {
            p.extension_drops[1].manifest.definition.schema = "other".into();
        }),
        ("no tombstone", |p| {
            p.ids.tombstones.remove(&"e_000001".parse().unwrap());
        }),
        ("a tombstone with a blank reason", |p| {
            p.ids
                .tombstones
                .get_mut(&"e_000001".parse().unwrap())
                .unwrap()
                .reason = "  ".into();
        }),
        ("the package still live in the ids", |p| {
            p.ids
                .extensions
                .insert("e_000001".parse().unwrap(), "cube".into());
        }),
        ("a requirer the plan does not drop", |p| {
            if let Change::Extension(ExtensionChange::DropExtension { requirers, .. }) =
                &mut p.changes.changes[1].change
            {
                requirers.insert("e_000009".parse().unwrap());
            }
        }),
    ];
    for (what, edit) in edits {
        let mut plan = drop_plan();
        edit(&mut plan);
        let error = check(&plan).expect_err(what).to_string();
        assert!(
            error.contains("extension evidence disagrees"),
            "{what}: {error}"
        );
    }
}

/// The check is part of admission: an edited plan whose drop lost its pin is
/// refused by `admit`, and the plan as written gets past it.
#[test]
fn admission_refuses_a_drop_whose_pin_was_removed() {
    let mut plan = drop_plan();
    plan.extension_drops.pop();
    let checksum = plan.wire_fingerprint();
    let error = refusal(plan, &checksum);
    assert!(error.contains("extension evidence disagrees"), "{error}");
    let whole = drop_plan();
    let checksum = whole.wire_fingerprint();
    assert!(admit(whole, &MinimalDialect, Path::new("plan.json"), &checksum).is_ok());
}

/// A plan that creates `cube` and updates `earthdistance`, whose target version
/// requires it: the update is sealed with one pin whose versions, manifests and
/// path agree with the change, and the package it requires is created by the
/// same plan.
fn update_plan() -> SavedPlan {
    let at = |version: &str| pbps_model::Extension {
        schema: "ext".into(),
        version: version.into(),
    };
    let manifest = |version: &str| pbps_model::ExtensionProvider {
        definition: at(version),
        requires: ["cube".to_owned()].into(),
        members: Default::default(),
    };
    let mut plan = wire();
    plan.changes.changes = vec![
        PlannedChange::new(Change::Extension(ExtensionChange::CreateExtension {
            uid: "e_000001".parse().unwrap(),
            name: "cube".into(),
            definition: at("1.5"),
            requires: Default::default(),
        })),
        PlannedChange::new(Change::Extension(ExtensionChange::UpdateExtension {
            uid: "e_000002".parse().unwrap(),
            name: "earthdistance".into(),
            from: at("1.1"),
            to: at("1.3"),
            requires: ["e_000001".parse().unwrap()].into(),
            releases: Default::default(),
        })),
    ];
    plan.ids.extensions = [("e_000001", "cube"), ("e_000002", "earthdistance")]
        .into_iter()
        .map(|(uid, name)| (uid.parse().unwrap(), name.into()))
        .collect();
    plan.extension_pins = vec![pbps_model::ExtensionPin {
        uid: "e_000001".parse().unwrap(),
        name: "cube".into(),
        definition: at("1.5"),
        manifest: pbps_model::ExtensionProvider {
            definition: at("1.5"),
            requires: Default::default(),
            members: Default::default(),
        },
    }];
    plan.extension_changes = vec![pbps_model::ExtensionChangePin {
        uid: "e_000002".parse().unwrap(),
        name: "earthdistance".into(),
        from: at("1.1"),
        to: at("1.3"),
        path: ["1.1", "1.2", "1.3"].map(str::to_owned).to_vec(),
        before: manifest("1.1"),
        after: manifest("1.3"),
        routines: Default::default(),
    }];
    plan
}

/// Each update is sealed with exactly one pin that says the same thing the
/// change does, over the versions the engine walks, and a package it requires
/// is created by the plan (DEC-2447.10).
#[test]
fn every_update_has_exactly_its_own_pin_a_path_and_the_packages_it_requires() {
    let check = |plan: &SavedPlan| super::saved::package_pins_match_their_updates(plan);
    assert!(check(&update_plan()).is_ok());
    type Edit = (&'static str, fn(&mut SavedPlan));
    let edits: [Edit; 16] = [
        ("an update with no pin", |p| {
            p.extension_changes.pop();
        }),
        ("a pin with no update", |p| {
            p.changes.changes.pop();
        }),
        ("a pin twice", |p| {
            let again = p.extension_changes[0].clone();
            p.extension_changes.push(again);
        }),
        ("another version to go to", |p| {
            p.extension_changes[0].to.version = "1.2".into();
        }),
        ("another version to come from", |p| {
            p.extension_changes[0].from.version = "1.0".into();
        }),
        ("a manifest of another version before", |p| {
            p.extension_changes[0].before.definition.version = "1.0".into();
        }),
        ("a manifest of another version after", |p| {
            p.extension_changes[0].after.definition.schema = "other".into();
        }),
        ("a path that starts elsewhere", |p| {
            p.extension_changes[0].path[0] = "1.0".into();
        }),
        ("a path that ends elsewhere", |p| {
            p.extension_changes[0].path.pop();
        }),
        ("an empty path", |p| {
            p.extension_changes[0].path.clear();
        }),
        ("another identity for the package", |p| {
            p.ids
                .extensions
                .insert("e_000002".parse().unwrap(), "other".into());
        }),
        ("another schema for the whole update", |p| {
            if let Change::Extension(ExtensionChange::UpdateExtension { to, .. }) =
                &mut p.changes.changes[1].change
            {
                to.schema = "other".into();
            }
            p.extension_changes[0].to.schema = "other".into();
            p.extension_changes[0].after.definition.schema = "other".into();
        }),
        ("a pin that goes where the change does not", |p| {
            p.extension_changes[0].to.version = "1.2".into();
            p.extension_changes[0].after.definition.version = "1.2".into();
            p.extension_changes[0].path[2] = "1.2".into();
        }),
        ("a pin that comes from where the change does not", |p| {
            p.extension_changes[0].from.version = "1.0".into();
            p.extension_changes[0].before.definition.version = "1.0".into();
            p.extension_changes[0].path[0] = "1.0".into();
        }),
        ("a pin for another package", |p| {
            p.extension_changes[0].name = "other".into();
        }),
        ("a required package the plan does not create", |p| {
            p.changes.changes.remove(0);
            p.extension_pins.clear();
        }),
    ];
    for (what, edit) in edits {
        let mut plan = update_plan();
        edit(&mut plan);
        let error = check(&plan).expect_err(what).to_string();
        assert!(
            error.contains("extension evidence disagrees"),
            "{what}: {error}"
        );
    }
}

/// The check is part of admission: an edited plan whose update lost its pin is
/// refused by `admit`, and the plan as written gets past it.
#[test]
fn admission_refuses_an_update_whose_pin_was_removed() {
    let mut plan = update_plan();
    plan.extension_changes.pop();
    let checksum = plan.wire_fingerprint();
    let error = refusal(plan, &checksum);
    assert!(error.contains("extension evidence disagrees"), "{error}");
    let whole = update_plan();
    let checksum = whole.wire_fingerprint();
    assert!(admit(whole, &MinimalDialect, Path::new("plan.json"), &checksum).is_ok());
}

/// A plan that moves `earthdistance` from `ext` to `app` (and, when `with_update`
/// is set, updates it from 1.1 to 1.3 first): the one pin covers the whole chain
/// (DEC-2447.11).
fn move_plan(with_update: bool) -> SavedPlan {
    let at = |schema: &str, version: &str| pbps_model::Extension {
        schema: schema.into(),
        version: version.into(),
    };
    let manifest = |schema: &str, version: &str| pbps_model::ExtensionProvider {
        definition: at(schema, version),
        requires: Default::default(),
        members: Default::default(),
    };
    let uid: pbps_model::Uid = "e_000002".parse().unwrap();
    let (first, last) = if with_update {
        ("1.1", "1.3")
    } else {
        ("1.3", "1.3")
    };
    let mut plan = wire();
    plan.changes.changes = Vec::new();
    if with_update {
        plan.changes
            .changes
            .push(PlannedChange::new(Change::Extension(
                ExtensionChange::UpdateExtension {
                    uid: uid.clone(),
                    name: "earthdistance".into(),
                    from: at("ext", first),
                    to: at("ext", last),
                    requires: Default::default(),
                    releases: Default::default(),
                },
            )));
    }
    plan.changes
        .changes
        .push(PlannedChange::new(Change::Extension(
            ExtensionChange::SetExtensionSchema {
                uid: uid.clone(),
                name: "earthdistance".into(),
                from: at("ext", last),
                to: at("app", last),
                releases: Default::default(),
            },
        )));
    plan.ids.extensions = [(uid.clone(), "earthdistance".into())].into();
    plan.extension_changes = vec![pbps_model::ExtensionChangePin {
        uid,
        name: "earthdistance".into(),
        from: at("ext", first),
        to: at("app", last),
        path: if with_update {
            ["1.1", "1.2", "1.3"].map(str::to_owned).to_vec()
        } else {
            Vec::new()
        },
        before: manifest("ext", first),
        after: manifest("app", last),
        routines: Default::default(),
    }];
    plan
}

/// A move is sealed with one pin whose path is empty, and one that follows an
/// update is the same pin spanning both statements; every part that drifts from
/// the chain is refused (DEC-2447.11).
#[test]
fn every_move_has_one_pin_over_its_whole_chain_and_each_drift_is_refused() {
    let check = |plan: &SavedPlan| super::saved::package_pins_match_their_updates(plan);
    assert!(check(&move_plan(false)).is_ok());
    assert!(check(&move_plan(true)).is_ok());
    type Edit = (&'static str, bool, fn(&mut SavedPlan));
    let edits: [Edit; 11] = [
        ("a move with no pin", false, |p| {
            p.extension_changes.pop();
        }),
        ("a pin that goes to another schema", false, |p| {
            p.extension_changes[0].to.schema = "other".into();
            p.extension_changes[0].after.definition.schema = "other".into();
        }),
        ("a pin that starts in another schema", false, |p| {
            p.extension_changes[0].from.schema = "other".into();
            p.extension_changes[0].before.definition.schema = "other".into();
        }),
        ("a path on a move alone", false, |p| {
            p.extension_changes[0].path = vec!["1.3".into()];
        }),
        ("a move that changes the version", false, |p| {
            if let Change::Extension(ExtensionChange::SetExtensionSchema { to, .. }) =
                &mut p.changes.changes[0].change
            {
                to.version = "1.4".into();
            }
        }),
        ("a move that stays in its schema", false, |p| {
            if let Change::Extension(ExtensionChange::SetExtensionSchema { to, .. }) =
                &mut p.changes.changes[0].change
            {
                to.schema = "ext".into();
            }
        }),
        ("a move twice", false, |p| {
            let again = p.changes.changes[0].clone();
            p.changes.changes.push(again);
        }),
        ("an update the pin path does not follow", true, |p| {
            p.extension_changes[0].path.pop();
        }),
        (
            "a move that starts elsewhere than the update ends",
            true,
            |p| {
                if let Change::Extension(ExtensionChange::SetExtensionSchema { from, .. }) =
                    &mut p.changes.changes[1].change
                {
                    from.version = "1.2".into();
                }
            },
        ),
        ("a pin that ignores the move", true, |p| {
            p.extension_changes[0].to.schema = "ext".into();
            p.extension_changes[0].after.definition.schema = "ext".into();
        }),
        ("a pin that ignores the update", true, |p| {
            p.extension_changes[0].from.version = "1.3".into();
            p.extension_changes[0].before.definition.version = "1.3".into();
        }),
    ];
    for (what, with_update, edit) in edits {
        let mut plan = move_plan(with_update);
        edit(&mut plan);
        let error = check(&plan).expect_err(what).to_string();
        assert!(
            error.contains("extension evidence disagrees"),
            "{what}: {error}"
        );
    }
}

fn dictionary() -> pbps_model::SearchObject {
    pbps_model::SearchObject::Dictionary {
        template: "pg_catalog.simple".parse().unwrap(),
        options: Default::default(),
    }
}

fn with_search(change: Change, ids: IdsFile) -> SavedPlan {
    let mut plan = wire();
    plan.changes = ChangeSet {
        changes: vec![PlannedChange::new(change)],
    };
    plan.ids = ids;
    plan
}

fn create_search(uid: &str, name: &str) -> Change {
    Change::Search(SearchChange::CreateSearch {
        uid: uid.parse().unwrap(),
        name: name.parse().unwrap(),
        definition: Box::new(dictionary()),
        unresolved: Vec::new(),
    })
}

/// A saved plan's text search payload is held to the identity mapping it carries: a create
/// needs its uid recorded under that name, a drop needs the uid gone (DEC-2728.2). A plan
/// edited by hand to create what the declarations never held, or to drop what they still
/// hold, is refused at admission, whatever its checksum. Negative: the honest plan is admitted.
#[test]
fn admission_holds_text_search_payloads_to_the_identity_mapping() {
    let admit_text = |plan: SavedPlan| {
        let checksum = plan.wire_fingerprint();
        admit(plan, &MinimalDialect, Path::new("plan.json"), &checksum).map(|_| ())
    };
    let name: pbps_model::SearchRef = "dictionary app.words".parse().unwrap();
    let mut ids = IdsFile::default();
    ids.search.insert("s_aaaaaa".parse().unwrap(), name.clone());
    // The minimal dialect holds no text search objects, so a create the mapping records is
    // refused for that, after the identity check it passes, and not for the payload.
    let error = admit_text(with_search(
        create_search("s_aaaaaa", "dictionary app.words"),
        ids.clone(),
    ))
    .unwrap_err()
    .to_string();
    assert!(!error.contains("text search payload"), "{error}");
    // The uid is not recorded under that name, or is not a text search uid at all.
    for (uid, text) in [
        ("s_bbbbbb", "dictionary app.words"),
        ("s_aaaaaa", "dictionary app.other"),
        ("y_aaaaaa", "dictionary app.words"),
    ] {
        let error = admit_text(with_search(create_search(uid, text), ids.clone()))
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("text search payload"),
            "{uid} {text}: {error}"
        );
    }
    // A drop of an identity the plan still records is a lie about the declarations.
    let drop = Change::Search(SearchChange::DropSearch {
        uid: "s_aaaaaa".parse().unwrap(),
        name,
        definition: Box::new(dictionary()),
    });
    let error = admit_text(with_search(drop.clone(), ids))
        .unwrap_err()
        .to_string();
    assert!(error.contains("text search drop"), "{error}");
    admit_text(with_search(drop, IdsFile::default()))
        .expect("a drop of a released uid is admitted");
}

/// An in-place alteration keeps the object's kind, parser or template and recorded identity
/// (DEC-2728.3): no `ALTER` form changes the first two, so a payload that says it does, or
/// that names another kind than its variant, or an identity the plan does not record, is
/// refused at admission whatever its checksum. Negative: the honest alteration passes the
/// payload checks (the minimal dialect then refuses text search for its own reason).
#[test]
fn admission_holds_a_text_search_alteration_to_the_object_it_alters() {
    let admit_text = |plan: SavedPlan| {
        let checksum = plan.wire_fingerprint();
        admit(plan, &MinimalDialect, Path::new("plan.json"), &checksum).map(|_| ())
    };
    let words = |template: &str| pbps_model::SearchObject::Dictionary {
        template: template.parse().unwrap(),
        options: Default::default(),
    };
    let alter = |uid: &str, name: &str, after| {
        Change::Search(SearchChange::AlterSearchDictionary {
            uid: uid.parse().unwrap(),
            name: name.parse().unwrap(),
            before: Box::new(words("pg_catalog.simple")),
            after: Box::new(after),
            opaque: Vec::new(),
        })
    };
    let mut ids = IdsFile::default();
    ids.search.insert(
        "s_aaaaaa".parse().unwrap(),
        "dictionary app.words".parse().unwrap(),
    );
    let refused = |change| {
        admit_text(with_search(change, ids.clone()))
            .unwrap_err()
            .to_string()
    };
    let honest = refused(alter(
        "s_aaaaaa",
        "dictionary app.words",
        words("pg_catalog.simple"),
    ));
    assert!(!honest.contains("text search alteration"), "{honest}");
    for (what, change) in [
        (
            "another template",
            alter(
                "s_aaaaaa",
                "dictionary app.words",
                words("pg_catalog.synonym"),
            ),
        ),
        (
            "an identity the plan does not record",
            alter(
                "s_bbbbbb",
                "dictionary app.words",
                words("pg_catalog.simple"),
            ),
        ),
        (
            "a name the identity does not hold",
            alter(
                "s_aaaaaa",
                "dictionary app.other",
                words("pg_catalog.simple"),
            ),
        ),
        (
            "a configuration named by the dictionary variant",
            alter("s_aaaaaa", "config app.words", words("pg_catalog.simple")),
        ),
    ] {
        let error = refused(change);
        assert!(error.contains("text search alteration"), "{what}: {error}");
    }
}

/// A rename ends at the name the plan's identity mapping gives the object, keeps its kind and
/// its schema and is not a no-op (DEC-2728.5): a hand-edited plan that moves one object onto
/// another's name, out of its schema or into the other kind is refused at admission whatever its
/// checksum. Negative: the honest rename passes the payload checks (the minimal dialect then
/// refuses text search for its own reason).
#[test]
fn admission_holds_a_text_search_rename_to_the_identity_mapping() {
    let admit_text = |plan: SavedPlan| {
        let checksum = plan.wire_fingerprint();
        admit(plan, &MinimalDialect, Path::new("plan.json"), &checksum).map(|_| ())
    };
    let rename = |uid: &str, from: &str, to: &str, definition: pbps_model::SearchObject| {
        Change::Search(SearchChange::RenameSearch {
            uid: uid.parse().unwrap(),
            from: from.parse().unwrap(),
            to: to.parse().unwrap(),
            definition: Box::new(definition),
        })
    };
    let mut ids = IdsFile::default();
    ids.search.insert(
        "s_aaaaaa".parse().unwrap(),
        "dictionary app.terms".parse().unwrap(),
    );
    let refused = |change| {
        admit_text(with_search(change, ids.clone()))
            .unwrap_err()
            .to_string()
    };
    let honest = refused(rename(
        "s_aaaaaa",
        "dictionary app.words",
        "dictionary app.terms",
        dictionary(),
    ));
    assert!(!honest.contains("text search rename"), "{honest}");
    for (what, change) in [
        (
            "a target the identity does not hold",
            rename(
                "s_aaaaaa",
                "dictionary app.words",
                "dictionary app.other",
                dictionary(),
            ),
        ),
        (
            "an identity the plan does not record",
            rename(
                "s_bbbbbb",
                "dictionary app.words",
                "dictionary app.terms",
                dictionary(),
            ),
        ),
        (
            "a uid of another kind",
            rename(
                "y_aaaaaa",
                "dictionary app.words",
                "dictionary app.terms",
                dictionary(),
            ),
        ),
        (
            "no change of name",
            rename(
                "s_aaaaaa",
                "dictionary app.terms",
                "dictionary app.terms",
                dictionary(),
            ),
        ),
        (
            "another schema",
            rename(
                "s_aaaaaa",
                "dictionary other.words",
                "dictionary app.terms",
                dictionary(),
            ),
        ),
        (
            "the other kind",
            rename(
                "s_aaaaaa",
                "config app.words",
                "dictionary app.terms",
                dictionary(),
            ),
        ),
        (
            "a definition of the other kind",
            rename(
                "s_aaaaaa",
                "dictionary app.words",
                "dictionary app.terms",
                pbps_model::SearchObject::Config {
                    parser: "pg_catalog.default".parse().unwrap(),
                    mappings: Default::default(),
                },
            ),
        ),
    ] {
        let error = refused(change);
        assert!(error.contains("text search rename"), "{what}: {error}");
    }
}
