#[test]
fn a_failed_apply_clears_the_previous_data_work_payload() {
    let before = pbps_model::StateSnapshot::new(
        pbps_model::StateKind::Apply,
        "mssql",
        pbps_model::Schema::default(),
        pbps_model::IdsFile::default(),
        "deployer",
    );
    let work = pbps_model::DataWorkRecord {
        identity: pbps_model::DataWorkIdentity::ExternalVersion {
            version: "v7".into(),
        },
        expand_checksum: "a".repeat(64),
        outcome: pbps_model::DataWorkOutcome::Failed,
        notes: None,
    };
    let current = before
        .recording_data_work(
            "mssql",
            work,
            "reporter".into(),
            pbps_model::Reason::new("backfill").unwrap(),
            None,
        )
        .unwrap();
    let mut current = current;
    current.target_assertions = vec![pbps_model::TargetAssertion {
        path: "checks/a.sql".into(),
        sha256: "c".repeat(64),
        outcome: pbps_model::AssertionOutcome::Pass,
    }];
    let failed = super::failed_apply_snapshot(
        pbps_db::Driver::Mssql,
        current,
        "deployer",
        None,
        &"b".repeat(64),
        &anyhow::anyhow!("refused"),
    );
    assert_eq!(failed.kind, pbps_model::StateKind::Failed);
    assert_eq!(failed.dialect.as_deref(), Some("mssql"));
    assert!(failed.data_work.is_none());
    assert!(failed.target_assertions.is_empty());
    assert_eq!(failed.schema, before.schema);
    assert!(pbps_model::StateSnapshot::from_json(&serde_json::to_string(&failed).unwrap()).is_ok());
}

/// The newest state as this build reads a row whose `dialect` was absent: the
/// number and fingerprint are this build's, and edges are kept.
fn newest_state_without_a_dialect() -> pbps_model::StateSnapshot {
    let mut newest = pbps_model::StateSnapshot::new(
        pbps_model::StateKind::Apply,
        "postgres",
        pbps_model::Schema::default(),
        pbps_model::IdsFile::default(),
        "deployer",
    );
    newest.object_deps =
        pbps_model::object_ref::ObjectEdges::from_edges([pbps_model::object_ref::ObjectEdge {
            owner: "module::app.v".parse().unwrap(),
            target: "module::app.base".parse().unwrap(),
        }]);
    let mut row = serde_json::to_value(newest).unwrap();
    row.as_object_mut().unwrap().shift_remove("dialect");
    pbps_model::StateSnapshot::from_json(&row.to_string()).unwrap()
}

#[test]
fn a_failed_apply_stamps_the_row_it_writes_and_keeps_the_edges() {
    let current = newest_state_without_a_dialect();
    assert!(current.dialect.is_none());
    let edges = current.object_deps.clone();
    assert!(!edges.is_empty());

    let failed = super::failed_apply_snapshot(
        pbps_db::Driver::Postgres,
        current,
        "deployer",
        None,
        &"b".repeat(64),
        &anyhow::anyhow!("refused"),
    );
    assert_eq!(failed.version, pbps_model::state::CURRENT_VERSION);
    assert_eq!(failed.dialect.as_deref(), Some("postgres"));
    // The number and the build that wrote it are set together (DEC-2412.2).
    assert_eq!(
        failed.format_fingerprint.as_deref(),
        Some(pbps_model::format::STATE.identity())
    );
    // Both drivers write the row with `serde_json::to_string`.
    let read = pbps_model::StateSnapshot::from_json(&serde_json::to_string(&failed).unwrap())
        .expect("the failed row is the newest one, so every later command reads it");
    assert_eq!(read.object_deps, edges);

    // Negative: the same row under an older number is refused by that number
    // (DEC-3406.1), not read.
    let mut stale = failed;
    stale.version = pbps_model::state::CURRENT_VERSION - 1;
    let why = pbps_model::StateSnapshot::from_json(&serde_json::to_string(&stale).unwrap())
        .expect_err("an older number is refused");
    assert!(why.contains("older pbps"), "{why}");
}
