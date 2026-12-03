//! End-to-end flow tests.
//!
//! Unit tests cover the logic of each layer, but what a user actually meets is
//! what happens when a command runs: the exit code, the message, and whether a
//! file was written. CI depends entirely on exit codes, so they are pinned here.

#[cfg(test)]
use crate::certified_fixture::FixtureEmission as _;

use std::path::PathBuf;
use std::process::{Command, Output};

#[path = "support/idtree.rs"]
mod idtree;

#[path = "support/stand_in.rs"]
mod stand_in;

#[path = "support/trace_mssql.rs"]
mod trace2488;

#[cfg(test)]
#[path = "../../pbps-diff/tests/support/role_order.rs"]
mod role_order_oracle;

/// Opens a connection to the live SQL Server this suite runs against.
///
/// The driver is named here, once, rather than at each call site below: every
/// test in this file speaks to the container `scripts/live-tests.sh` starts,
/// and repeating that fact at each of them would say nothing the file header
/// does not already say. The PostgreSQL live suite is `pbps-pg`'s own, started
/// by `scripts/live-tests-pg.sh`.
async fn connect_live(connection: &str) -> Result<pbps_db::Conn, pbps_db::DbError> {
    pbps_db::Conn::connect(pbps_db::Driver::Mssql, connection).await
}

const BIN: &str = env!("CARGO_BIN_EXE_pbps");

#[path = "support/object_refs2469.rs"]
mod object_refs2469;

#[path = "support/default_holders2455.rs"]
mod default_holders2455;

#[path = "support/drop_requirements2400_mssql.rs"]
mod drop_requirements2400_mssql;

#[path = "support/drop_intent2414.rs"]
mod drop_intent2414;

#[test]
#[ignore = "needs live mssql"]
fn drop_intent2414_removals_require_recorded_reasons_on_mssql() {
    drop_intent2414::check(&std::env::var("PBPS_TEST_DB").unwrap(), false);
}

#[path = "support/plan_assertions2401.rs"]
mod plan_assertions2401;

#[test]
#[ignore = "needs live mssql"]
fn plan_assertions_pass_are_recorded_and_kept_in_the_ledger_on_mssql() {
    plan_assertions2401::passing_assertions_are_recorded_explained_and_kept_in_the_ledger(
        &std::env::var("PBPS_TEST_DB").unwrap(),
        false,
    );
}

#[test]
#[ignore = "needs live mssql"]
fn plan_assertion_violations_write_no_plan_on_mssql() {
    plan_assertions2401::a_violation_writes_no_plan_and_names_the_rows(
        &std::env::var("PBPS_TEST_DB").unwrap(),
        false,
    );
}

#[test]
#[ignore = "needs live mssql"]
fn plan_assertion_errors_and_write_attempts_are_not_passes_on_mssql() {
    plan_assertions2401::errors_and_write_attempts_are_errors_not_passes(
        &std::env::var("PBPS_TEST_DB").unwrap(),
        false,
    );
}

#[test]
#[ignore = "needs live mssql"]
fn plan_assertions_need_their_own_connection_on_mssql() {
    plan_assertions2401::the_assertion_connection_is_required_and_never_the_planning_login(
        &std::env::var("PBPS_TEST_DB").unwrap(),
        false,
    );
}

#[test]
#[ignore = "needs live mssql"]
fn plan_assertion_logins_that_can_write_are_refused_on_mssql() {
    plan_assertions2401::a_login_that_can_write_is_refused_and_a_read_only_login_runs(
        &std::env::var("PBPS_TEST_DB").unwrap(),
        false,
    );
}

#[path = "support/dependencies2322.rs"]
mod dependencies2322;
#[path = "support/dev587.rs"]
mod dev587;
#[path = "support/plan_test1165_mssql.rs"]
mod plan_test1165_mssql;
#[path = "support/recovery2410_mssql.rs"]
mod recovery2410_mssql;
#[path = "support/rehearsal_refusals1920.rs"]
mod rehearsal_refusals1920;

/// These kill a real `pbps plan` against the resolver's second SQL Server
/// (`PBPS_TEST_MSSQL_SCRATCH_DB`), which only the `resolver-mssql` job
/// starts. The module path is how that job selects them and how the `live`
/// job, which has no second instance, skips them.
mod recovery2410 {
    use super::recovery2410_mssql;

    #[test]
    #[ignore = "needs live mssql"]
    fn a_run_owned_sql_server_run_killed_after_creating_its_database_is_recovered_by_the_next_run()
    {
        recovery2410_mssql::run_owned_after_creation();
    }

    #[test]
    #[ignore = "needs live mssql"]
    fn a_run_owned_sql_server_run_killed_in_the_reference_window_is_recovered_by_the_next_run() {
        recovery2410_mssql::run_owned_in_the_reference_window();
    }

    #[test]
    #[ignore = "needs live mssql"]
    fn a_run_owned_sql_server_run_killed_inside_its_externals_file_is_recovered_by_the_next_run() {
        recovery2410_mssql::run_owned_during_use();
    }

    #[test]
    #[ignore = "needs live mssql"]
    fn a_supplied_sql_server_run_killed_after_its_sandbox_is_recovered_by_the_next_run() {
        recovery2410_mssql::supplied_after_the_sandbox();
    }

    #[test]
    #[ignore = "needs live mssql"]
    fn a_supplied_sql_server_run_killed_inside_its_externals_file_is_recovered_by_the_next_run() {
        recovery2410_mssql::supplied_during_use();
    }

    #[test]
    #[ignore = "needs live mssql"]
    fn a_supplied_sql_server_database_a_live_run_holds_is_refused_and_left_alone() {
        recovery2410_mssql::supplied_held_by_a_live_run();
    }
}

#[path = "support/recovery2410_docker_mssql.rs"]
mod recovery2410_docker_mssql;

/// This kills a real `pbps plan` whose scratch is a Docker SQL Server, which
/// needs `PBPS_TEST_DEV_IMAGE`. Only the `dev-rehearsal` job sets it, so that
/// job selects the module by its path and the `live` job skips it.
mod recovery2410_docker {
    use super::recovery2410_docker_mssql;

    #[test]
    #[ignore = "needs docker and PBPS_TEST_DEV_IMAGE"]
    fn a_docker_sql_server_run_killed_inside_its_externals_file_is_removed_by_the_next_run() {
        recovery2410_docker_mssql::killed_inside_the_externals_file();
    }
}
#[path = "support/refusal_next_steps.rs"]
mod refusal_next_steps;

#[path = "support/raised_messages.rs"]
mod raised_messages;

#[path = "support/row_security_risks.rs"]
mod row_security_risks;

#[test]
#[ignore = "needs live mssql"]
fn raised_guard_messages_are_shown_once_on_every_apply_path() {
    raised_messages::check(&std::env::var("PBPS_TEST_DB").unwrap(), false);
}

#[path = "support/verify_failures.rs"]
mod verify_failures;

#[path = "support/ledger_read_states.rs"]
mod ledger_read_states;

#[test]
#[ignore = "needs live mssql"]
fn doctor_accepts_future_table_and_view_grants_before_a_db_owner_bootstrap() {
    let server = std::env::var("PBPS_TEST_DB").unwrap();
    let name = format!("pbps_future_cli_{}", std::process::id());
    let password = "pbpsFutureCli!1806";
    on_server(
        &server,
        &format!("CREATE LOGIN [{name}] WITH PASSWORD = '{password}', CHECK_POLICY = OFF;"),
    );
    struct Login(String, String);
    impl Drop for Login {
        fn drop(&mut self) {
            drop_test_login(&self.0, &self.1);
        }
    }
    let _login = Login(server.clone(), name.clone());
    let own = OwnDatabase::new(&server, "future_grants1806");
    on_server(
        own.connection(),
        &format!(
            "CREATE USER [{name}] FOR LOGIN [{name}]; ALTER ROLE db_owner ADD MEMBER [{name}];"
        ),
    );
    let base = server
        .split(';')
        .filter(|part| {
            !matches!(
                part.split('=')
                    .next()
                    .unwrap_or("")
                    .trim()
                    .to_ascii_lowercase()
                    .as_str(),
                "user id" | "uid" | "password" | "pwd" | "database"
            )
        })
        .collect::<Vec<_>>()
        .join(";");
    let deployer = format!(
        "{};User Id={name};Password={password};Database={}",
        base.trim_end_matches(';'),
        own.name()
    );
    on_server(
        &deployer,
        "IF IS_SRVROLEMEMBER('sysadmin') <> 0 THROW 51000, 'fixture must not be sysadmin', 1;",
    );
    let d = Demo::new("future-grants1806");
    std::fs::write(
        d.dir.join("pbps.yml"),
        "dialect: mssql\nenvironments:\n  local:\n    url_env: PBPS_FUTURE_GRANT_TARGET\n",
    )
    .unwrap();
    d.table(ONE_COLUMN);
    d.module("v.yml", A_VIEW);
    std::fs::write(
        d.dir.join("schema/reader.yml"),
        "role: reader\ngrants:\n  dbo.t: [select]\n  dbo.active_t: [select]\n",
    )
    .unwrap();
    let planned = d.run(&["plan", "--no-dev"]);
    assert_eq!(code(&planned), 0, "{}", stderr(&planned));
    d.commit();
    for connection in [own.connection(), deployer.as_str()] {
        let before = d.run_with_env(
            &["doctor", "--env", "local", "--format", "json"],
            &[("PBPS_FUTURE_GRANT_TARGET", connection)],
        );
        assert_eq!(code(&before), 0, "{} {}", stdout(&before), stderr(&before));
    }
    let bootstrap = d.run_with_env(
        &["bootstrap", "--env", "local"],
        &[("PBPS_FUTURE_GRANT_TARGET", &deployer)],
    );
    assert_eq!(code(&bootstrap), 0, "{}", stderr(&bootstrap));
    for command in ["doctor", "verify"] {
        let after = d.run_with_env(
            &[command, "--env", "local", "--format", "json"],
            &[("PBPS_FUTURE_GRANT_TARGET", &deployer)],
        );
        assert_eq!(code(&after), 0, "{} {}", stdout(&after), stderr(&after));
    }
}

#[test]
#[ignore = "needs live mssql"]
fn verify_distinguishes_missing_empty_and_unreadable_recorded_state() {
    verify_failures::state_failures(&std::env::var("PBPS_TEST_DB").unwrap(), false);
}

#[test]
#[ignore = "needs live mssql"]
fn verify_distinguishes_permission_denials_from_failed_connections() {
    verify_failures::permission_and_connection_failures(
        &std::env::var("PBPS_TEST_DB").unwrap(),
        false,
    );
}

#[test]
#[ignore = "needs live mssql"]
fn ledger_read_failures_are_not_unreachable_environments() {
    ledger_read_states::ledger_states(&std::env::var("PBPS_TEST_DB").unwrap(), false);
}

#[test]
#[ignore = "needs live mssql"]
fn connection_failures_stay_unreachable_environments() {
    ledger_read_states::connection_failures(&std::env::var("PBPS_TEST_DB").unwrap(), false);
}

#[path = "support/plan_outputs.rs"]
mod plan_outputs;

#[path = "support/unexpressible.rs"]
mod unexpressible;

#[path = "support/rename_cycles.rs"]
mod rename_cycles;

#[test]
#[ignore = "needs live mssql"]
fn a_table_swap_is_refused_at_diff_time_on_every_path() {
    let server = std::env::var("PBPS_TEST_DB").unwrap();
    let own = OwnDatabase::new(&server, "swap_1966");
    on_server(
        own.connection(),
        "CREATE TABLE dbo.a (ay int NOT NULL); CREATE TABLE dbo.b (bee int NOT NULL);",
    );
    let d = Demo::new("swap-1966");
    let ok =
        |output: Output| assert_eq!(code(&output), 0, "{}{}", stdout(&output), stderr(&output));
    ok(d.run(&["pull", "--db", own.connection()]));
    d.commit();
    ok(d.run(&["baseline", "--db", own.connection(), "--reason", "adopt"]));
    rename_cycles::swap(&d, own.connection(), "dbo");
}

#[test]
#[ignore = "needs live mssql"]
fn connected_diff_refusals_keep_temporal_reasons_and_existing_artifacts() {
    let server = std::env::var("PBPS_TEST_DB").unwrap();
    let own = OwnDatabase::new(&server, "diff_findings_1794");
    for name in ["product_price", "supplier_price"] {
        on_server(
            own.connection(),
            &format!(
                "CREATE TABLE dbo.{name} (
                stock_code nvarchar(32) NOT NULL PRIMARY KEY,
                max_unit_price decimal(19,5) NOT NULL,
                valid_from datetime2 GENERATED ALWAYS AS ROW START NOT NULL,
                valid_to datetime2 GENERATED ALWAYS AS ROW END NOT NULL,
                PERIOD FOR SYSTEM_TIME (valid_from, valid_to)
             ) WITH (SYSTEM_VERSIONING = ON (HISTORY_TABLE = dbo.{name}_history));
             INSERT dbo.{name} (stock_code, max_unit_price) VALUES (N'SKU-TEA-001', 129.50);
             UPDATE dbo.{name} SET max_unit_price = 135.75;"
            ),
        );
    }
    let d = Demo::new("diff-findings-1794");
    let ok =
        |output: Output| assert_eq!(code(&output), 0, "{}{}", stdout(&output), stderr(&output));
    ok(d.run(&["pull", "--db", own.connection()]));
    d.commit();
    ok(d.run(&[
        "baseline",
        "--db",
        own.connection(),
        "--reason",
        "adopt price history",
    ]));
    let mut changed = Vec::new();
    for name in ["product_price", "supplier_price"] {
        let path = d.dir.join(format!("schema/dbo.{name}.yml"));
        let original = std::fs::read_to_string(&path).unwrap();
        let edited = original.replace("nvarchar(32)", "nvarchar(64)");
        assert_ne!(edited, original, "{original}");
        std::fs::write(path, edited).unwrap();
        changed.push(format!("dbo.{name}"));
        let objects: Vec<_> = changed.iter().map(String::as_str).collect();
        unexpressible::check(&d, own.connection(), &objects);
    }
    for name in ["product_price", "supplier_price"] {
        on_server(
            own.connection(),
            &format!(
                "IF (SELECT max_length FROM sys.columns WHERE object_id = OBJECT_ID('dbo.{name}')
                 AND name = 'stock_code') <> 64 THROW 50000, 'refusal changed column', 1;
             IF (SELECT COUNT(*) FROM dbo.{name}_history) <> 1
                 THROW 50000, 'refusal changed history', 1;"
            ),
        );
    }
}

#[cfg(target_os = "linux")]
#[path = "support/pty.rs"]
mod pty;

#[path = "support/envelope_archives.rs"]
mod envelope_archives;

#[path = "support/git_baselines.rs"]
mod git_baselines;

#[test]
fn historical_declaration_process_counts_do_not_grow_with_file_count() {
    git_baselines::process_count();
}

#[test]
fn batched_baselines_keep_special_paths_and_historical_config_moves() {
    git_baselines::paths();
}

#[test]
fn broken_historical_objects_never_become_empty_schemas() {
    git_baselines::broken();
}

#[path = "support/data_takeovers.rs"]
mod data_takeovers;

#[test]
#[ignore = "needs live mssql"]
fn ensure_scope_changes_record_matching_additions_and_removals() {
    data_takeovers::ensure_scope(&std::env::var("PBPS_TEST_DB").unwrap(), false);
}

#[test]
#[ignore = "needs live mssql"]
fn ensure_scope_changes_refuse_edited_plans_and_changed_union_rows() {
    data_takeovers::ensure_refusals(&std::env::var("PBPS_TEST_DB").unwrap(), false);
}

#[test]
#[ignore = "needs live mssql"]
fn ensure_scope_changes_compose_with_row_writes_and_table_renames() {
    data_takeovers::ensure_writes_and_rename(&std::env::var("PBPS_TEST_DB").unwrap(), false);
}

#[test]
#[ignore = "needs live mssql"]
fn matching_rows_still_record_the_first_data_takeover() {
    data_takeovers::matching(&std::env::var("PBPS_TEST_DB").unwrap(), false);
}

#[test]
#[ignore = "needs live mssql"]
fn first_data_takeovers_refuse_changed_rows_and_wrong_checksums() {
    data_takeovers::refusals(&std::env::var("PBPS_TEST_DB").unwrap(), false);
}

#[test]
#[ignore = "needs live mssql"]
fn renamed_data_takeovers_use_final_names_and_require_approval() {
    data_takeovers::renamed(&std::env::var("PBPS_TEST_DB").unwrap(), false);
}

#[path = "support/baseline_ids.rs"]
mod baseline_ids;

#[test]
fn supported_file_baselines_keep_noops_additions_and_renames_without_git() {
    baseline_ids::supported_files("mssql");
}

#[test]
fn corrupt_file_baselines_refuse_before_any_identity_or_output_write() {
    baseline_ids::corrupt_files("mssql");
}

#[test]
fn git_baselines_require_committing_repairs_to_corrupt_identity_mappings() {
    baseline_ids::corrupt_git("mssql");
}

#[path = "support/batch_intent.rs"]
mod batch_intent;

#[test]
#[ignore = "needs live mssql"]
fn forced_pull_with_multiple_decisions_provides_a_complete_batch_remedy() {
    pull_identity::batch_after_forced_pull(&std::env::var("PBPS_TEST_DB").unwrap(), false);
}

#[test]
fn identity_batches_record_complete_decisions_and_retain_unrecorded_remedies() {
    batch_intent::complete("mssql");
}

#[test]
fn identity_batches_refuse_partial_conflicting_or_malformed_answers_without_writes() {
    batch_intent::atomic_refusals("mssql");
}

#[test]
fn identity_batches_rename_and_drop_tables_and_roles_together() {
    batch_intent::tables_and_roles("mssql");
}

#[test]
fn identity_batches_keep_annotation_provenance_and_single_edit_workflows() {
    batch_intent::annotations_and_single_edits("mssql");
}

#[path = "support/audit_operators.rs"]
mod audit_operators;

#[test]
fn explicit_operators_are_recorded_verbatim_in_new_audit_intent() {
    audit_operators::explicit("mssql");
}

#[test]
fn unset_operators_keep_git_then_user_attribution() {
    audit_operators::unset("mssql");
}

#[test]
fn blank_operators_refuse_before_project_or_connection_io() {
    audit_operators::before_io("mssql");
}

#[test]
#[ignore = "needs live mssql"]
fn ci_operators_are_recorded_and_blank_overrides_leave_the_ledger_unchanged() {
    let own = OwnDatabase::new(&std::env::var("PBPS_TEST_DB").unwrap(), "operator2330");
    audit_operators::connected("mssql", own.connection());
}

#[path = "support/intent_reason_ux.rs"]
mod intent_reason_ux;

#[test]
fn stdin_reasons_and_unedited_remedies_preserve_human_intent() {
    intent_reason_ux::stdin_reasons("mssql");
}

#[test]
fn stdin_refusal_precedes_discovery_and_plan_apply_cannot_record_intent() {
    intent_reason_ux::refusal_before_io("mssql");
}

#[path = "support/audit_reasons.rs"]
mod audit_reasons;

#[test]
fn blank_drop_reasons_preserve_identities_and_meaningful_reasons_remain_verbatim() {
    audit_reasons::offline("mssql");
}

#[test]
fn blank_audit_reasons_refuse_before_project_or_connection_io() {
    audit_reasons::before_io("mssql");
}

#[test]
#[ignore = "needs live mssql"]
fn blank_baseline_reasons_leave_the_live_ledger_unchanged() {
    let own = OwnDatabase::new(&std::env::var("PBPS_TEST_DB").unwrap(), "reasons1796");
    audit_reasons::connected("mssql", own.connection());
}

#[path = "support/fmt_scalars.rs"]
mod fmt_scalars;

#[path = "support/fmt_failures.rs"]
mod fmt_failures;

#[test]
fn formatting_validates_every_input_before_rewriting_any() {
    fmt_failures::before_writes("mssql");
}

#[test]
fn formatting_reports_all_bad_inputs_beside_identity_warnings() {
    fmt_failures::all_errors_and_warnings("mssql");
}

#[test]
fn formatting_preserves_multiline_data_and_refuses_malformed_yaml() {
    fmt_scalars::check("mssql");
}

#[test]
fn formatting_preserves_numeric_looking_text_and_non_text_data() {
    fmt_scalars::check_numeric("mssql");
}

#[path = "support/role_identity_mssql1527.rs"]
mod role_identity_mssql1527;

#[test]
#[ignore = "needs live SQL Server"]
fn role_identity_changes_need_no_sql_server_resolver() {
    role_identity_mssql1527::check(&std::env::var("PBPS_TEST_DB").unwrap());
}

#[path = "support/rehearsal2379_mssql.rs"]
mod rehearsal2379_mssql;

mod rehearsal2379_mssql_cases {
    use super::rehearsal2379_mssql::{self as cases, Kind};

    fn server() -> String {
        std::env::var("PBPS_TEST_DB").unwrap()
    }

    #[test]
    #[ignore = "needs live SQL Server on two instances"]
    fn rehearsal_mssql_converges_on_a_server_scratch() {
        cases::converges(&server(), Kind::Server);
    }

    #[test]
    #[ignore = "needs live SQL Server and docker"]
    fn rehearsal_mssql_converges_on_a_docker_scratch() {
        cases::converges(&server(), Kind::Docker);
    }

    #[test]
    #[ignore = "needs live SQL Server on two instances"]
    fn rehearsal_mssql_refuses_a_rejected_statement_on_a_server_scratch() {
        cases::refuses_a_statement_the_engine_rejects(&server(), Kind::Server);
    }

    #[test]
    #[ignore = "needs live SQL Server and docker"]
    fn rehearsal_mssql_refuses_a_rejected_statement_on_a_docker_scratch() {
        cases::refuses_a_statement_the_engine_rejects(&server(), Kind::Docker);
    }

    #[test]
    #[ignore = "needs live SQL Server on two instances"]
    fn rehearsal_mssql_off_switches_seal_off_on_a_server_scratch() {
        cases::off_switches_seal_off(&server(), Kind::Server);
    }

    #[test]
    #[ignore = "needs live SQL Server and docker"]
    fn rehearsal_mssql_off_switches_seal_off_on_a_docker_scratch() {
        cases::off_switches_seal_off(&server(), Kind::Docker);
    }

    #[test]
    #[ignore = "needs live SQL Server on two instances"]
    fn rehearsal_mssql_killed_on_a_server_scratch_is_cleaned_up_by_the_next_run() {
        cases::a_killed_rehearsal_is_cleaned_up_by_the_next_run(&server());
    }

    #[test]
    #[ignore = "needs live SQL Server on two instances"]
    fn rehearsal_mssql_without_an_entry_leaves_no_record() {
        cases::no_entry_no_record(&server());
    }

    #[test]
    #[ignore = "needs live SQL Server on two instances"]
    fn rehearsal_mssql_builds_a_base_that_calls_its_own_function_on_a_server_scratch() {
        cases::a_base_that_calls_its_own_function_rehearses(&server(), Kind::Server);
    }

    #[test]
    #[ignore = "needs live SQL Server and docker"]
    fn rehearsal_mssql_builds_a_base_that_calls_its_own_function_on_a_docker_scratch() {
        cases::a_base_that_calls_its_own_function_rehearses(&server(), Kind::Docker);
    }

    #[test]
    #[ignore = "needs live SQL Server on two instances"]
    fn rehearsal_mssql_runs_roles_and_grants_without_a_server_principal_on_a_server_scratch() {
        cases::authorization_is_rehearsed_and_makes_no_server_principal(&server(), Kind::Server);
    }

    #[test]
    #[ignore = "needs live SQL Server and docker"]
    fn rehearsal_mssql_runs_roles_and_grants_without_a_server_principal_on_a_docker_scratch() {
        cases::authorization_is_rehearsed_and_makes_no_server_principal(&server(), Kind::Docker);
    }
}

// The same cases on Windows LocalDB, run by the `resolver-localdb` job (#2491).
#[cfg(windows)]
#[path = "support/localdb2491.rs"]
mod localdb2491;

#[path = "support/resolver_selection.rs"]
mod resolver_selection;

#[test]
fn resolver_configuration_keeps_offline_commands_offline() {
    resolver_selection::offline("mssql");
}

#[test]
#[ignore = "needs live mssql"]
fn resolver_selection_is_lazy_and_obeys_cli_environment_project_precedence() {
    resolver_selection::connected(&std::env::var("PBPS_TEST_DB").unwrap(), "mssql");
}

#[test]
#[ignore = "needs live mssql"]
fn a_required_resolver_refuses_by_class_and_keeps_existing_files() {
    resolver_selection::required(&std::env::var("PBPS_TEST_DB").unwrap(), "mssql");
}

#[path = "support/resolver_discovery.rs"]
mod resolver_discovery;

#[test]
#[ignore = "needs live SQL Server; set PBPS_TEST_DB"]
fn doctor_resolver_discovery_is_advisory_and_never_acquires_an_engine() {
    resolver_discovery::check(&std::env::var("PBPS_TEST_DB").unwrap(), "mssql");
}

struct Demo {
    /// The project directory: where `pbps.yml` is.
    dir: PathBuf,
    /// The git working tree, which is the project directory unless the demo was
    /// built nested. Removed on drop, so it has to be tracked separately.
    root: PathBuf,
}

impl Demo {
    fn new(name: &str) -> Self {
        Self::nested(name, "")
    }

    /// A project `sub` levels below the repo root. `sub` empty puts them at the
    /// same place, which is the ordinary case.
    fn nested(name: &str, sub: &str) -> Self {
        let root = std::env::temp_dir().join(format!("pbps-flow-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dir = if sub.is_empty() {
            root.clone()
        } else {
            root.join(sub)
        };
        std::fs::create_dir_all(dir.join("schema")).unwrap();
        std::fs::write(dir.join("pbps.yml"), "dialect: mssql\n").unwrap();

        let d = Self { dir, root };
        d.git(&["init", "-q"]);
        d.git(&["config", "user.email", "d@e.f"]);
        d.git(&["config", "user.name", "demo"]);
        d
    }

    fn git(&self, args: &[&str]) {
        let out = Command::new("git")
            .arg("-C")
            .arg(&self.root)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?} failed");
    }

    fn commit(&self) {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-qm", "wip"]);
    }

    fn table(&self, body: &str) {
        std::fs::write(self.dir.join("schema/dbo.t.yml"), body).unwrap();
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(BIN)
            .arg("--project")
            .arg(&self.dir)
            .args(args)
            .output()
            .unwrap()
    }

    fn run_with_env(&self, args: &[&str], env: &[(&str, &str)]) -> Output {
        Command::new(BIN)
            .arg("--project")
            .arg(&self.dir)
            .args(args)
            .envs(env.iter().copied())
            .output()
            .unwrap()
    }

    /// The identity tree's directory.
    fn ids_dir(&self) -> PathBuf {
        self.dir.join(".pbps/ids")
    }
}

impl Drop for Demo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn stdout(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}
fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}
fn code(o: &Output) -> i32 {
    o.status.code().unwrap_or(-1)
}

fn plan_checksum(path: &std::path::Path) -> String {
    let raw = std::fs::read_to_string(path).unwrap();
    serde_json::from_str::<pbps_model::SavedPlan>(&raw)
        .unwrap()
        .wire_fingerprint()
}

/// The command ran correctly and found something the user must act on.
///
/// Distinct from 1, which means the tool could not answer at all (SPEC §14.1).
/// Asserting the exact code rather than "non-zero" is the point: a pipeline
/// that treats an unreachable database the same as an invalid declaration wakes
/// the wrong person, and only a test can hold the two apart.
const FINDING: i32 = 2;

/// Runs one statement against the server under test, for the state a test needs
/// that the tool itself will not produce: a lock taken by somebody else, a table
/// with an `IDENTITY` no `ALTER` can add.
///
/// Through the connection the test already has, and **not** through
/// `docker exec … sqlcmd`. Four tests reached for the container CLI, and each
/// treated failing to reach it as a reason to `return` — so on a host where
/// `docker` names something that cannot see the container (this suite runs
/// under podman too) they reported a pass without executing a line of their
/// bodies. An unreachable container is not an empty one (DECISIONS 198).
///
/// Panics on failure, because every caller's setup is a precondition: a test
/// that cannot arrange its state has not passed.
fn on_server(connection: &str, sql: &str) {
    if let Err(e) = try_on_server(connection, sql) {
        panic!("{e}");
    }
}

/// The same, for tidying up *after* the assertions.
///
/// Tolerant on purpose, and only here: a failed `DROP TABLE` at the end of a
/// test leaves nothing another test cannot recreate (each setup drops what it
/// finds first), while a panic here would replace whatever the test actually
/// found with an error about the clean-up.
fn after_test_on_server(connection: &str, sql: &str) {
    let _ = try_on_server(connection, sql);
}

use data_work::drop_test_login;

/// A database of this test's own, dropped when the guard goes out of scope.
///
/// A test that writes state takes a database of its own, or the ledger entries
/// and tables it leaves behind make *other* tests fail — which ones depending
/// on the order they ran in (DECISIONS 198). Eleven tests were doing that by
/// hand, and each hand-rolled copy carried the same two defects (199): the
/// connection string was built by appending to `PBPS_TEST_DB` verbatim, so a
/// trailing separator made `;;`, which the driver rejects as an empty key; and
/// the drop was the test's last statement, so an assertion that panicked
/// leaked the database. 58 of them had accumulated on the shared container.
struct OwnDatabase {
    server: String,
    name: String,
    connection: String,
}

impl OwnDatabase {
    /// Creates it. Panics if it cannot: a test that cannot arrange its state
    /// has not passed.
    fn new(server: &str, slug: &str) -> Self {
        let name = format!("pbps_cli_{slug}_{}", std::process::id());
        on_server(server, &format!("CREATE DATABASE [{name}];"));
        Self {
            server: server.to_owned(),
            connection: with_key(server, "Database", &name),
            name,
        }
    }

    /// The same, with a default collation of the test's choosing (#1175).
    fn collated(server: &str, slug: &str, collation: &str) -> Self {
        let name = format!("pbps_cli_{slug}_{}", std::process::id());
        on_server(
            server,
            &format!("CREATE DATABASE [{name}] COLLATE {collation};"),
        );
        Self {
            server: server.to_owned(),
            connection: with_key(server, "Database", &name),
            name,
        }
    }

    /// What to pass to `--db`.
    fn connection(&self) -> &str {
        &self.connection
    }

    /// For the tests that still spell `USE [{name}]` in their own statements.
    fn name(&self) -> &str {
        &self.name
    }
}

impl Drop for OwnDatabase {
    /// Runs on the unwinding path too, which is the point: the drop used to be
    /// the test's last statement and was skipped by every failure.
    ///
    /// Tolerant, and it has to stay that way twice over: a panic here would
    /// replace whatever the test found, and a panic *while* unwinding aborts
    /// the process, taking the rest of the suite with it.
    fn drop(&mut self) {
        after_test_on_server(
            &self.server,
            &format!(
                "ALTER DATABASE [{}] SET SINGLE_USER WITH ROLLBACK IMMEDIATE; \
                 DROP DATABASE [{}];",
                self.name, self.name
            ),
        );
    }
}

/// Appends one key to a connection string, with exactly one separator.
///
/// `format!("{server};Database={name}")` was written out eleven times, and
/// `PBPS_TEST_DB` may legitimately end in `;` — an ADO.NET string is a list of
/// `key=value;` — which made `;;Database=`. The driver reads that as a key with
/// no name and refuses the whole string, so every one of those tests created
/// its database and then failed to connect to it (DECISIONS 199).
fn with_key(connection: &str, key: &str, value: &str) -> String {
    format!("{};{key}={value}", connection.trim().trim_end_matches(';'))
}

fn try_on_server(connection: &str, sql: &str) -> Result<(), String> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("no runtime: {e}"))?;
    rt.block_on(async {
        let mut conn = connect_live(connection)
            .await
            .map_err(|e| format!("cannot reach the server under test: {e}"))?;
        conn.execute(sql)
            .await
            .map_err(|e| format!("`{sql}` failed: {e}"))?;
        Ok(())
    })
}

const ONE_COLUMN: &str = "table: dbo.t\ncolumns:\n  id: {type: bigint, nullable: false}\n";

/// A reference-data table with a correctable column, for the readiness tests:
/// one `exact` row, and a `label` an `UPDATE` could differ in.
const SEEDED: &str = "table: app.t\ncolumns:\n  code: {type: varchar(20), nullable: false}\n  \
                      label: {type: nvarchar(50), nullable: false}\n\
                      primary_key: {name: pk_t, columns: [code]}\n\
                      data:\n  mode: exact\n  rows:\n    new: {label: New}\n";

#[test]
fn first_run_creates_the_ids_file_and_warns_about_the_empty_baseline() {
    let d = Demo::new("first");
    d.table(ONE_COLUMN);

    let o = d.run(&["plan"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    assert!(
        crate::idtree::exists(&d.dir),
        "the identity tree should be created"
    );
    assert!(
        stderr(&o).contains("the baseline is empty"),
        "an empty baseline must warn loudly, or it reads as a real plan: {}",
        stderr(&o)
    );
    assert!(stdout(&o).contains("create table dbo.t"), "{}", stdout(&o));
}

#[test]
fn an_ambiguous_rename_is_blocked_and_the_exact_command_is_printed() {
    let d = Demo::new("ambig");
    d.table(ONE_COLUMN);
    d.run(&["plan"]);
    d.commit();

    d.table("table: dbo.t\ncolumns:\n  ident: {type: bigint, nullable: false}\n");
    let o = d.run(&["plan"]);

    assert_eq!(
        code(&o),
        FINDING,
        "an ambiguity must exit as a finding, or CI cannot block on it"
    );
    let msg = stderr(&o);
    assert!(
        msg.contains("pbps rename dbo.t.id ident"),
        "the message must contain a copy-pastable command: {msg}"
    );
    assert!(
        msg.contains("pbps drop dbo.t.id"),
        "the drop option must be offered too: {msg}"
    );
}

#[test]
fn recording_the_intent_resolves_the_rename() {
    let d = Demo::new("rename");
    d.table(ONE_COLUMN);
    d.run(&["plan"]);
    d.commit();
    let before = crate::idtree::text(&d.dir);

    d.table("table: dbo.t\ncolumns:\n  ident: {type: bigint, nullable: false}\n");
    assert_eq!(code(&d.run(&["rename", "dbo.t.id", "ident"])), 0);

    let o = d.run(&["plan"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    assert!(
        stdout(&o).contains("rename column id -> ident"),
        "{}",
        stdout(&o)
    );

    // A rename should touch exactly one line of the identity file; that is what
    // makes it reviewable.
    let after = crate::idtree::text(&d.dir);
    let changed = before
        .lines()
        .zip(after.lines())
        .filter(|(a, b)| a != b)
        .count();
    assert_eq!(
        changed, 1,
        "a rename should change exactly one line of the identity file\nbefore:\n{before}\nafter:\n{after}"
    );
}

/// A declaration annotation is loaded before a current CLI decision. When the
/// identity file already contains distinct `old` and `new` identities, the
/// current drop of `old` must not make the retained annotation look like a
/// fresh rename command and block the write.
#[test]
fn dropping_a_reused_source_absorbs_its_stale_annotation_through_the_cli() {
    let d = Demo::new("stale-annotation-drop");
    d.table(
        "table: dbo.t\ncolumns:\n  id: {type: bigint, nullable: false}\n  old: {type: int}\n  new: {type: int}\n",
    );
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();

    d.table(
        "table: dbo.t\ncolumns:\n  id: {type: bigint, nullable: false}\n  new: {type: int, renamed_from: old}\n",
    );
    let o = d.run(&["drop", "dbo.t.old", "--reason", "retired"]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));

    // The annotation remains in YAML until fmt, but the identity write already
    // consumed the reused source. A second plan therefore has no blocker.
    let o = d.run(&["plan"]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
}

/// A current command is a new human decision, not retained provenance. Even
/// when a loaded annotation can rename the same source elsewhere, an occupied
/// command target must be refused without writing that other identity result.
#[test]
fn an_occupied_rename_command_cannot_borrow_a_loaded_annotations_match() {
    let d = Demo::new("occupied-command-beside-annotation");
    d.table(
        "table: dbo.t\ncolumns:\n  id: {type: bigint, nullable: false}\n  old: {type: int}\n  occupied: {type: int}\n",
    );
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();
    let before = crate::idtree::text(&d.dir);

    d.table(
        "table: dbo.t\ncolumns:\n  id: {type: bigint, nullable: false}\n  fresh: {type: int, renamed_from: old}\n  occupied: {type: int}\n",
    );
    let o = d.run(&["rename", "dbo.t.old", "occupied"]);
    assert_eq!(code(&o), FINDING, "{}{}", stdout(&o), stderr(&o));
    assert!(stderr(&o).contains("dbo.t.occupied"), "{}", stderr(&o));
    // The annotation already accounts for the source, so the guidance about
    // it is conditional rather than a second decision to make (#554).
    assert!(
        stderr(&o)
            .contains("unless another rename or a recorded drop already accounts for the source"),
        "{}",
        stderr(&o)
    );
    assert_eq!(
        crate::idtree::text(&d.dir),
        before,
        "a refused command must not record the annotation's different rename"
    );
}

/// #554: an occupied rename target, kept. The source still disappears, and
/// its disposition is a decision of its own: the plan names both decisions,
/// in text and in JSON, and each complete answer converges. Removing the
/// annotation alone still leaves the disappearance unexplained, and nothing a
/// refused attempt does changes the identities.
#[test]
fn keeping_an_occupied_rename_target_still_asks_what_becomes_of_the_source() {
    let columns = |body: &str| {
        format!("table: dbo.t\ncolumns:\n  id: {{type: bigint, nullable: false}}\n{body}")
    };
    let start = |slug: &str| {
        let d = Demo::new(slug);
        d.table(&columns("  old: {type: int}\n  occupied: {type: int}\n"));
        assert_eq!(code(&d.run(&["plan"])), 0);
        d.commit();
        let ids = crate::idtree::text(&d.dir);
        (d, ids)
    };

    // The occupied annotation: both decisions are asked for, in both forms.
    let (d, ids) = start("occupied-keep-source");
    d.table(&columns("  occupied: {type: int, renamed_from: old}\n"));
    let o = d.run(&["plan"]);
    assert_eq!(code(&o), FINDING, "{}{}", stdout(&o), stderr(&o));
    let text = stderr(&o);
    assert!(text.contains("decide what becomes of it"), "{text}");
    assert!(text.contains("--reason"), "{text}");
    let o = d.run(&["plan", "--format", "json"]);
    assert_eq!(code(&o), FINDING);
    let json: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    let ids_of: Vec<&str> = json["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["id"].as_str().unwrap())
        .collect();
    assert!(ids_of.contains(&"identity.rename-target-exists"), "{json}");
    assert!(
        ids_of.contains(&"identity.drop-column-needs-reason"),
        "{json}"
    );
    let occupied = json["findings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["id"] == "identity.rename-target-exists")
        .unwrap();
    assert!(
        occupied["remedy"]
            .as_str()
            .unwrap()
            .contains("decide what becomes of it"),
        "{occupied}"
    );
    assert_eq!(crate::idtree::text(&d.dir), ids);

    // Removing the annotation alone keeps the occupant and answers nothing
    // about the source.
    d.table(&columns("  occupied: {type: int}\n"));
    let o = d.run(&["plan"]);
    assert_eq!(code(&o), FINDING, "{}{}", stdout(&o), stderr(&o));
    assert!(stderr(&o).contains("--reason"), "{}", stderr(&o));
    assert_eq!(crate::idtree::text(&d.dir), ids);

    // Each complete answer converges.
    // 1. Declare the source again.
    d.table(&columns("  old: {type: int}\n  occupied: {type: int}\n"));
    let o = d.run(&["plan"]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    assert_eq!(crate::idtree::text(&d.dir), ids);

    // 2. Record its drop with a reason.
    let (d, _) = start("occupied-keep-drop");
    d.table(&columns("  occupied: {type: int}\n"));
    let o = d.run(&["drop", "dbo.t.old", "--reason", "no longer used"]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    let o = d.run(&["plan"]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));

    // 3. Rename it to a name nothing holds.
    let (d, _) = start("occupied-keep-redirect");
    d.table(&columns(
        "  fresh: {type: int, renamed_from: old}\n  occupied: {type: int}\n",
    ));
    let o = d.run(&["plan"]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
}

/// #1205: the ledger's `operator` is cut to its column, but a tombstone goes
/// into the identity file, which has no column to fit, and is the git audit
/// record of who dropped what. It keeps the whole name.
#[test]
fn a_tombstone_keeps_the_operators_whole_name() {
    let d = Demo::new("drop-wide-operator");
    d.table("table: dbo.t\ncolumns:\n  id: {type: bigint, nullable: false}\n  pii: {type: nvarchar(20)}\n");
    d.run(&["plan"]);
    d.commit();
    let name = format!("{}{}", "a".repeat(200), "\u{1F600}".repeat(10));
    d.git(&["config", "user.name", &name]);
    d.table(ONE_COLUMN);
    let o = d.run(&["drop", "dbo.t.pii", "--reason", "REG-2026-042"]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    let ids: pbps_model::IdsFile = crate::idtree::model(&d.dir);
    let operators: Vec<&str> = ids
        .tombstones
        .values()
        .map(|t| t.operator.as_str())
        .collect();
    assert_eq!(operators, [name.as_str()], "{ids:?}");
}

#[test]
fn deleting_a_column_requires_a_reason_and_leaves_a_tombstone() {
    let d = Demo::new("drop");
    d.table("table: dbo.t\ncolumns:\n  id: {type: bigint, nullable: false}\n  pii: {type: nvarchar(20)}\n");
    d.run(&["plan"]);
    d.commit();

    d.table(ONE_COLUMN);
    let o = d.run(&["plan"]);
    assert_eq!(code(&o), FINDING, "a drop without a reason must be blocked");
    assert!(stderr(&o).contains("--reason"), "{}", stderr(&o));

    assert_eq!(
        code(&d.run(&["drop", "dbo.t.pii", "--reason", "REG-2026-042"])),
        0
    );
    let ids = crate::idtree::text(&d.dir);
    assert!(ids.contains("\"was\""), "a tombstone should be left: {ids}");
    assert!(
        ids.contains("REG-2026-042"),
        "the tombstone must record the reason: {ids}"
    );
    assert!(
        ids.contains(r#""operator": "demo""#),
        "audit identity must come from the project repository, not the caller's cwd: {ids}"
    );
    assert!(
        !std::fs::read_to_string(d.dir.join("schema/dbo.t.yml"))
            .unwrap()
            .contains("pii"),
        "the declarations must not keep a zombie column"
    );

    let o = d.run(&["plan"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    assert!(stdout(&o).contains("destructive"), "{}", stdout(&o));
}

#[test]
fn check_mode_fails_when_the_ids_file_is_stale_and_never_writes() {
    let d = Demo::new("check");
    d.table(ONE_COLUMN);
    d.run(&["plan"]);
    d.commit();

    // A developer added a column without running plan locally.
    d.table(
        "table: dbo.t\ncolumns:\n  id: {type: bigint, nullable: false}\n  extra: {type: int}\n",
    );
    let before = crate::idtree::text(&d.dir);

    let o = d.run(&["plan", "--check"]);
    assert_eq!(code(&o), FINDING);
    assert!(
        stderr(&o).contains("the identity file is out of date"),
        "{}",
        stderr(&o)
    );
    assert_eq!(
        crate::idtree::text(&d.dir),
        before,
        "--check must never write a file"
    );

    // It passes once plan has been run locally.
    assert_eq!(code(&d.run(&["plan"])), 0);
    assert_eq!(code(&d.run(&["plan", "--check"])), 0);
}

#[test]
fn narrowing_a_type_is_reported_as_a_risk() {
    let d = Demo::new("narrow");
    d.table("table: dbo.t\ncolumns:\n  a: {type: nvarchar(200)}\n");
    d.run(&["plan"]);
    d.commit();

    d.table("table: dbo.t\ncolumns:\n  a: {type: nvarchar(50)}\n");
    let o = d.run(&["plan"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let s = stdout(&o);
    assert!(s.contains("narrowing"), "{s}");
    assert!(
        s.contains("--allow narrowing"),
        "the user must be told how to approve it: {s}"
    );
}

#[test]
fn adding_a_required_column_to_an_existing_table_is_gated() {
    let d = Demo::new("add-required");
    d.table(ONE_COLUMN);
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();

    d.table(
        "table: dbo.t\ncolumns:\n  id: {type: bigint, nullable: false}\n  required: {type: int, nullable: false}\n",
    );
    let o = d.run(&["plan"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let text = stdout(&o);
    assert!(text.contains("not-null"), "{text}");
    assert!(text.contains("--allow not-null"), "{text}");
}

#[test]
fn a_null_default_does_not_bypass_the_required_column_gate() {
    let d = Demo::new("add-required-null-default");
    d.table(ONE_COLUMN);
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();

    d.table(
        "table: dbo.t\ncolumns:\n  id: {type: bigint, nullable: false}\n  required: {type: int, nullable: false, default: \"CAST(NULL AS int)\"}\n",
    );
    let o = d.run(&["plan"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let text = stdout(&o);
    assert!(text.contains("not-null"), "{text}");
    assert!(text.contains("--allow not-null"), "{text}");
}

/// A YAML double-quoted scalar can carry a bare `\r`, and the engine ends a
/// `--` comment there. Read as one long comment, the `NULL` after it vanished
/// from the value-source scan, the gate was skipped, and the apply failed on
/// the first existing row.
#[test]
fn a_null_default_behind_a_carriage_return_does_not_bypass_the_required_column_gate() {
    let d = Demo::new("add-required-cr-null-default");
    d.table(ONE_COLUMN);
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();

    d.table(
        "table: dbo.t\ncolumns:\n  id: {type: bigint, nullable: false}\n  required: {type: int, nullable: false, default: \"-- carried over\\rNULL\"}\n",
    );
    let o = d.run(&["plan"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let text = stdout(&o);
    assert!(text.contains("not-null"), "{text}");
    assert!(text.contains("--allow not-null"), "{text}");
}

#[test]
fn an_invalid_declaration_is_rejected() {
    let d = Demo::new("invalid");
    d.table("table: no_schema_prefix\ncolumns:\n  a: {type: int}\n");
    let o = d.run(&["validate"]);
    assert_eq!(code(&o), FINDING);
}

/// An offline plan is a preview and the file has to say so in its own terms
/// (SPEC §7.3): `apply` decides by reading `origin`, not by noticing that
/// something is missing.
#[test]
fn plan_writes_a_preview_plan_as_json() {
    let d = Demo::new("out");
    d.table(ONE_COLUMN);
    d.run(&["plan"]);
    d.commit();

    d.table("table: dbo.t\ncolumns:\n  id: {type: bigint, nullable: false}\n  b: {type: int}\n");
    let out = d.dir.join("plan.json");
    let o = d.run(&["plan", "--out", out.to_str().unwrap()]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));

    let json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&out).unwrap()).unwrap();
    assert_eq!(json["changes"]["changes"][0]["op"], "add_column");
    assert_eq!(json["origin"], "preview");
    assert_eq!(json["dialect"], "mssql");
    // The identity mapping travels with the plan, so an apply needs nothing
    // else; and the baseline carries the fingerprint apply compares against.
    assert!(json["ids"]["tables"].is_object(), "{json}");
    assert_eq!(
        json["baseline"]["checksum"].as_str().unwrap().len(),
        64,
        "{json}"
    );
}

#[test]
fn a_directory_without_a_project_file_is_reported_clearly() {
    let dir = std::env::temp_dir().join(format!("pbps-noproj-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let o = Command::new(BIN)
        .arg("--project")
        .arg(&dir)
        .arg("validate")
        .output()
        .unwrap();
    assert_eq!(code(&o), 1);
    assert!(stderr(&o).contains("pbps.yml"), "{}", stderr(&o));
    let _ = std::fs::remove_dir_all(&dir);
}

// ---- init (SPEC 14.2) ----

#[test]
fn init_creates_a_complete_valid_project_without_an_existing_config() {
    let dir = std::env::temp_dir().join(format!("pbps-init-empty-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);

    let o = Command::new(BIN)
        .arg("--project")
        .arg(&dir)
        .args(["init", "--env", "qa-east"])
        .output()
        .unwrap();
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    assert!(dir.join("pbps.yml").is_file());
    assert!(dir.join("schema").is_dir());
    assert!(dir.join(".pbps/ids").is_dir());
    let config = std::fs::read_to_string(dir.join("pbps.yml")).unwrap();
    assert!(config.contains("QA_EAST_CONN"), "{config}");
    assert!(config.contains("config schema 1"), "{config}");

    let validate = Command::new(BIN)
        .arg("--project")
        .arg(&dir)
        .arg("validate")
        .output()
        .unwrap();
    assert_eq!(code(&validate), 0, "{}", stderr(&validate));
    assert!(stdout(&o).contains("Next: `pbps validate`"));
    assert!(
        std::fs::read_dir(&dir).unwrap().all(|entry| !entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".pbps-init-")),
        "the staging directory must not survive a successful init"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// git tracks files, not directories. A project initialized with no
/// declarations used to lose `schema/` on the first clone, and every command
/// then failed on a directory the user had never deleted.
#[test]
fn an_initialized_project_survives_a_clone() {
    let root = std::env::temp_dir().join(format!("pbps-init-clone-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let origin = root.join("origin");

    let o = Command::new(BIN)
        .arg("--project")
        .arg(&origin)
        .args(["init", "--env", "prod"])
        .output()
        .unwrap();
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    assert!(origin.join("schema/.gitkeep").is_file());
    // The listing must name every file init creates, or the preview is not one.
    assert!(stdout(&o).contains(".gitkeep"), "{}", stdout(&o));

    let git = |args: &[&str], cwd: &std::path::Path| {
        let out = Command::new("git")
            .args(args)
            .current_dir(cwd)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {}", stderr(&out));
    };
    git(&["init", "-q"], &origin);
    git(&["config", "user.email", "d@e.f"], &origin);
    git(&["config", "user.name", "demo"], &origin);
    git(&["add", "-A"], &origin);
    git(&["commit", "-qm", "init"], &origin);

    let clone = root.join("clone");
    git(
        &[
            "clone",
            "-q",
            origin.to_str().unwrap(),
            clone.to_str().unwrap(),
        ],
        &root,
    );
    assert!(
        clone.join("schema").is_dir(),
        "the declaration directory did not survive the clone"
    );

    for command in ["validate", "plan"] {
        let o = Command::new(BIN)
            .arg("--project")
            .arg(&clone)
            .arg(command)
            .output()
            .unwrap();
        assert_eq!(code(&o), 0, "{command}: {}", stderr(&o));
    }
    let _ = std::fs::remove_dir_all(&root);
}

/// The file init writes itself cannot be the thing that blocks init.
#[test]
fn init_accepts_a_declaration_directory_holding_only_an_empty_gitkeep() {
    let dir = std::env::temp_dir().join(format!("pbps-init-keep-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("schema")).unwrap();
    std::fs::write(dir.join("schema/.gitkeep"), "").unwrap();

    let o = Command::new(BIN)
        .arg("--project")
        .arg(&dir)
        .args(["init", "--env", "prod"])
        .output()
        .unwrap();
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    assert!(dir.join("pbps.yml").is_file());
    assert!(dir.join("schema/.gitkeep").is_file());
    assert!(
        std::fs::read_dir(&dir).unwrap().all(|entry| !entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".pbps-init-")),
        "the staging directory must not survive a successful init"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// `Project::discover` walks the target's ancestors, so a lexical `..` used to
/// put the project being escaped from on that walk and refuse a sibling.
#[test]
fn init_into_a_sibling_directory_is_not_refused_by_the_project_it_escapes() {
    let root = std::env::temp_dir().join(format!("pbps-init-sibling-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let inside = root.join("a/b");
    std::fs::create_dir_all(&inside).unwrap();

    let o = Command::new(BIN)
        .arg("--project")
        .arg(&inside)
        .args(["init", "--env", "prod"])
        .output()
        .unwrap();
    assert_eq!(code(&o), 0, "{}", stderr(&o));

    let o = Command::new(BIN)
        .args(["--project", "../newproj", "init", "--env", "dev"])
        .current_dir(&inside)
        .output()
        .unwrap();
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    assert!(root.join("a/newproj/pbps.yml").is_file());

    // The guard itself still holds: a directory genuinely under the project is
    // refused.
    let o = Command::new(BIN)
        .args(["--project", "nested", "init", "--env", "dev"])
        .current_dir(&inside)
        .output()
        .unwrap();
    assert_eq!(code(&o), 1, "{}", stdout(&o));
    assert!(stderr(&o).contains("already inside"), "{}", stderr(&o));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn init_refuses_existing_files_without_changing_them() {
    let dir = std::env::temp_dir().join(format!("pbps-init-existing-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("schema")).unwrap();
    // Non-YAML files matter too. A common `.gitkeep` used to pass the initial
    // check, then make the commit fail after staging and leave the staging tree
    // behind.
    let declaration = dir.join("schema/.gitkeep");
    std::fs::write(&declaration, "do not touch me\n").unwrap();

    let o = Command::new(BIN)
        .arg("--project")
        .arg(&dir)
        .arg("init")
        .output()
        .unwrap();
    assert_eq!(code(&o), 1);
    assert!(stderr(&o).contains("will not overwrite"), "{}", stderr(&o));
    assert_eq!(
        std::fs::read_to_string(&declaration).unwrap(),
        "do not touch me\n"
    );
    assert!(!dir.join("pbps.yml").exists());
    assert!(!dir.join(".pbps").exists());
    assert!(
        std::fs::read_dir(&dir).unwrap().all(|entry| !entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".pbps-init-")),
        "a refusal must not leave a staging directory"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn init_from_a_missing_connection_variable_leaves_no_project() {
    let dir = std::env::temp_dir().join(format!("pbps-init-no-conn-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let var = format!("PBPS_INIT_MISSING_{}", std::process::id());

    let o = Command::new(BIN)
        .arg("--project")
        .arg(&dir)
        .args(["init", "--from", "prod", "--url-env", &var])
        .output()
        .unwrap();
    assert_eq!(code(&o), 1);
    let err = stderr(&o);
    assert!(err.contains(&var), "{err}");
    assert!(err.contains("Export it"), "{err}");
    assert!(!dir.join("pbps.yml").exists());
    assert!(!dir.join(".pbps").exists());
    assert!(!dir.join("schema").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn pull_accepts_the_pristine_identity_file_created_by_init() {
    let dir = std::env::temp_dir().join(format!("pbps-init-pull-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let init = Command::new(BIN)
        .arg("--project")
        .arg(&dir)
        .args(["init", "--env", "source"])
        .output()
        .unwrap();
    assert_eq!(code(&init), 0, "{}", stderr(&init));

    let pull = Command::new(BIN)
        .arg("--project")
        .arg(&dir)
        .args([
            "pull",
            "--db",
            "Server=127.0.0.1,1;Database=nowhere;User Id=u;Password=p",
        ])
        .output()
        .unwrap();
    assert_eq!(code(&pull), 1);
    let err = stderr(&pull);
    assert!(!err.contains("already has declarations"), "{err}");
    assert!(err.contains("cannot reach"), "pull should connect: {err}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A jump-version deploy: with an environment several versions behind, a rename
/// must still read as a rename. This is the property the uid matching design
/// exists to protect, checked once more against real files.
#[test]
fn a_rename_survives_across_versions() {
    let d = Demo::new("jump");
    d.table("table: dbo.t\ncolumns:\n  old_name: {type: nvarchar(50)}\n");
    d.run(&["plan"]);
    d.commit();
    let v1 = String::from_utf8(
        Command::new("git")
            .arg("-C")
            .arg(&d.dir)
            .args(["rev-parse", "HEAD"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap()
    .trim()
    .to_owned();

    // v2: the rename.
    d.table("table: dbo.t\ncolumns:\n  new_name: {type: nvarchar(50)}\n");
    d.run(&["rename", "dbo.t.old_name", "new_name"]);
    d.run(&["plan"]);
    d.commit();

    // v3: just a longer column, with no intent at all.
    d.table("table: dbo.t\ncolumns:\n  new_name: {type: nvarchar(200)}\n");
    d.run(&["plan"]);
    d.commit();

    // Compute a plan for an environment stuck at v1.
    let o = d.run(&["plan", "--since", &v1]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let s = stdout(&o);
    assert!(
        s.contains("rename column old_name -> new_name"),
        "across versions a rename must still read as a rename: {s}"
    );
    assert!(
        !s.contains("drop column"),
        "it must never degrade into a data-losing plan: {s}"
    );
}

#[test]
fn baseline_can_come_from_a_snapshot_file_without_git() {
    let d = Demo::new("snapshot");
    d.table(ONE_COLUMN);
    d.run(&["plan"]);

    // Assemble a state snapshot by hand; Phase 3's pbps snapshot will produce it.
    let ids: serde_json::Value = serde_json::to_value(crate::idtree::model(&d.dir)).unwrap();
    let snap = serde_json::json!({
        "version": 6,
        "kind": "baseline",
        "schema": { "tables": { "dbo.t": { "columns": {
            "id": { "type": "bigint", "nullable": false }
        }}}},
        "ids": ids,
        "operator": "demo"
    });
    let path = d.dir.join("base.json");
    std::fs::write(&path, snap.to_string()).unwrap();

    d.table(
        "table: dbo.t\ncolumns:\n  id: {type: bigint, nullable: false}\n  extra: {type: int}\n",
    );
    let o = d.run(&["plan", "--base", path.to_str().unwrap()]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    assert!(stdout(&o).contains("add column extra"), "{}", stdout(&o));
}

#[test]
fn fmt_normalises_and_check_mode_never_writes() {
    let d = Demo::new("fmt");
    let messy = "table:    dbo.t\ncolumns:\n  id: {type: BIGINT, nullable: false}\n";
    d.table(messy);

    let o = d.run(&["fmt", "--check"]);
    assert_eq!(
        code(&o),
        FINDING,
        "a file that is not canonical should exit as a finding"
    );
    assert_eq!(
        std::fs::read_to_string(d.dir.join("schema/dbo.t.yml")).unwrap(),
        messy,
        "--check must never write a file"
    );

    assert_eq!(code(&d.run(&["fmt"])), 0);
    let after = std::fs::read_to_string(d.dir.join("schema/dbo.t.yml")).unwrap();
    assert!(
        after.contains("type: bigint"),
        "the type should be normalized: {after}"
    );
    assert_eq!(
        code(&d.run(&["fmt", "--check"])),
        0,
        "it should pass once rewritten"
    );
}

/// A project whose declarations directory is its own root, or a directory
/// above it, is refused by name (#739). That layout read `pbps.yml` itself as
/// a declaration and failed on its first key, a message that pointed nowhere
/// near the cause. Every command that loads the project refuses it the same
/// way, and moving the declarations into a subdirectory is the whole remedy.
#[test]
fn a_project_whose_schema_dir_holds_it_is_refused_by_name() {
    let d = Demo::new("rootschema739");
    d.table("table: dbo.t\ncolumns:\n  id: {type: int, nullable: false}\n");
    std::fs::write(d.dir.join("pbps.yml"), "dialect: mssql\nschema_dir: .\n").unwrap();
    for args in [&["validate"][..], &["plan"][..]] {
        let o = d.run(args);
        assert_ne!(code(&o), 0, "{args:?}: {}", stdout(&o));
        let err = stderr(&o);
        assert!(
            err.contains("`schema_dir`")
                && err.contains("the project root or a directory above it"),
            "{args:?}: {err}"
        );
        assert!(!err.contains("a declaration file starts with"), "{err}");
    }
    std::fs::write(d.dir.join("pbps.yml"), "dialect: mssql\n").unwrap();
    let o = d.run(&["validate"]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));

    // A committed revision is read from git's tree, where `a/..` can only be
    // the project root: the baseline refuses it by the same rule, rather than
    // listing the whole tree as declarations (review on #1548).
    std::fs::write(
        d.dir.join("pbps.yml"),
        "dialect: mssql\nschema_dir: \"a/..\"\n",
    )
    .unwrap();
    d.commit();
    std::fs::write(d.dir.join("pbps.yml"), "dialect: mssql\n").unwrap();
    let o = d.run(&["plan"]);
    assert_ne!(code(&o), 0, "{}", stdout(&o));
    let err = stderr(&o);
    assert!(
        err.contains("`schema_dir`") && err.contains("the project root or a directory above it"),
        "{err}"
    );
}

/// The historical half of the rule above, for a project below the repository
/// root. A committed `schema_dir: schema/../..` there composes to the
/// repository root, which is not the project root but holds it, so it is
/// refused by name too rather than reaching `git ls-tree` as an empty
/// pathspec, which git rejects (review on #1548). The spelling has a name in
/// it on purpose: `Config::parse` refuses a bare `..` itself, and would answer
/// before the baseline's own check is reached.
#[test]
fn a_historical_schema_dir_above_a_nested_project_is_refused_by_name() {
    let d = Demo::new("aboveschema739");
    let nested = d.dir.join("db");
    std::fs::create_dir_all(nested.join("schema")).unwrap();
    std::fs::write(
        nested.join("schema/dbo.t.yml"),
        "table: dbo.t\ncolumns:\n  id: {type: int, nullable: false}\n",
    )
    .unwrap();
    std::fs::write(
        nested.join("pbps.yml"),
        "dialect: mssql\nschema_dir: \"schema/../..\"\n",
    )
    .unwrap();
    d.commit();
    std::fs::write(nested.join("pbps.yml"), "dialect: mssql\n").unwrap();
    let o = Command::new(BIN)
        .arg("--project")
        .arg(&nested)
        .arg("plan")
        .output()
        .unwrap();
    assert_ne!(code(&o), 0, "{}", stdout(&o));
    let err = stderr(&o);
    assert!(
        err.contains("`schema_dir`") && err.contains("the project root or a directory above it"),
        "{err}"
    );
    assert!(!err.contains("pathspec"), "{err}");
}

/// The way a user actually reaches this: two `renamed_from:` annotations name
/// one column. A copy-paste, a bad merge, a half-finished edit.
///
/// `plan` used to succeed. It renamed the real column to whichever annotation
/// the loader reached first and created the other name as a new empty column —
/// so the data answered to a name the author did not choose, and the name they
/// expected held nothing. Nothing said so, at plan or at apply.
///
/// End to end rather than at `resolve` alone, because the failure was one a
/// user meets by editing YAML, and because the message has to name both
/// annotations for them to know which to delete.
#[test]
fn two_renamed_from_annotations_on_one_column_are_refused_by_name() {
    let d = Demo::new("twoclaims");
    d.table("table: dbo.t\ncolumns:\n  id: {type: int, nullable: false}\n  old: {type: int}\n");
    assert_eq!(code(&d.run(&["plan"])), 0);
    let original_ids = crate::idtree::text(&d.dir);
    d.commit();

    d.table(
        "table: dbo.t\ncolumns:\n  id: {type: int, nullable: false}\n  \
         aaa: {type: int, renamed_from: old}\n  zzz: {type: int, renamed_from: old}\n",
    );

    let o = d.run(&["plan"]);
    assert_ne!(
        code(&o),
        0,
        "a contested rename must not plan: {}",
        stdout(&o)
    );
    let text = format!("{}{}", stdout(&o), stderr(&o));
    assert!(
        text.contains("rename column dbo.t.old -> dbo.t.aaa")
            && text.contains("rename column dbo.t.old -> dbo.t.zzz"),
        "the message must name both annotations, or there is nothing to go and \
         delete: {text}"
    );

    // And the plan really is refused, not merely reported: the ids file must
    // not have taken a side.
    let ids = crate::idtree::text(&d.dir);
    // Opaque random IDs can contain the annotation names as substrings.
    // Equality checks that no identity or name was changed by the refusal.
    assert_eq!(
        ids, original_ids,
        "a refused plan must not rewrite identities"
    );

    let json = d.run(&["plan", "--format", "json"]);
    assert_eq!(code(&json), FINDING, "{}", stderr(&json));
    let value: serde_json::Value = serde_json::from_str(&stdout(&json)).unwrap();
    assert_eq!(value["command"], "plan");
    let finding = value["findings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["id"] == "identity.conflicting-rename-intents")
        .unwrap();
    assert_eq!(finding["severity"], "error");
    assert!(
        finding["message"]
            .as_str()
            .unwrap()
            .contains("rename column dbo.t.old -> dbo.t.aaa")
    );
    assert!(finding["remedy"].as_str().unwrap().contains("renamed_from"));

    // Deleting one of them is the whole remedy.
    d.table(
        "table: dbo.t\ncolumns:\n  id: {type: int, nullable: false}\n  \
         aaa: {type: int, renamed_from: old}\n  zzz: {type: int}\n",
    );
    let o = d.run(&["plan"]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
}

#[test]
fn a_command_typo_reports_the_rename_without_inventing_an_annotation() {
    let d = Demo::new("intent-source-command");
    d.table("table: dbo.t\ncolumns:\n  id: {type: int}\n  old: {type: int}\n");
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();
    let before = crate::idtree::snapshot(&d.dir);
    for (args, expected) in [
        (
            vec!["rename", "dbo.t.nosuch", "zzz"],
            "rename column dbo.t.nosuch -> dbo.t.zzz",
        ),
        (
            vec!["rename-table", "dbo.nosuch", "dbo.zzz"],
            "rename table dbo.nosuch -> dbo.zzz",
        ),
        (
            vec!["rename-role", "nosuch", "zzz"],
            "rename role nosuch -> zzz",
        ),
    ] {
        let o = d.run(&args);
        assert_eq!(code(&o), FINDING, "{}", stderr(&o));
        let text = stderr(&o);
        assert!(text.contains(expected), "{text}");
        assert!(!text.contains("renamed_from"), "{text}");
        assert!(text.contains("command") && text.contains("retry"), "{text}");
        assert_eq!(crate::idtree::snapshot(&d.dir), before);
    }
}

/// `pbps rename` from a name the declarations have only just added onto one
/// already identified renames nothing: the source is new, not vacated. It
/// used to report success, write the ids for the addition, and leave the
/// rename undone (#973). Now it is reported, and nothing is written.
#[test]
fn a_rename_from_a_newly_declared_name_onto_an_identified_one_writes_nothing() {
    let d = Demo::new("rename-from-new-name");
    d.table("table: dbo.b\ncolumns:\n  id: {type: int}\n  kept: {type: int}\n");
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();
    let before = crate::idtree::snapshot(&d.dir);
    d.table(
        "table: dbo.b\ncolumns:\n  id: {type: int}\n  kept: {type: int}\n  fresh: {type: int}\n",
    );
    d.table("table: dbo.a\ncolumns:\n  id: {type: int}\n");
    for (args, expected) in [
        (
            vec!["rename", "dbo.b.fresh", "kept"],
            "rename column dbo.b.fresh -> dbo.b.kept",
        ),
        (
            vec!["rename-table", "dbo.a", "dbo.b"],
            "rename table dbo.a -> dbo.b",
        ),
    ] {
        let o = d.run(&args);
        assert_eq!(code(&o), FINDING, "{args:?}: {}", stderr(&o));
        assert!(stderr(&o).contains(expected), "{}", stderr(&o));
        assert_eq!(crate::idtree::snapshot(&d.dir), before, "{args:?}");
    }
}

#[test]
fn annotation_and_command_conflicts_name_operations_without_claiming_two_annotations() {
    let d = Demo::new("intent-source-conflict");
    d.table("table: dbo.t\ncolumns:\n  old: {type: int}\n");
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();
    let before = crate::idtree::snapshot(&d.dir);
    d.table("table: dbo.t\ncolumns:\n  aaa: {type: int, renamed_from: old}\n  zzz: {type: int}\n");
    let o = d.run(&["rename", "dbo.t.old", "zzz"]);
    assert_eq!(code(&o), FINDING, "{}", stderr(&o));
    let text = stderr(&o);
    assert!(
        text.contains("rename column dbo.t.old -> dbo.t.aaa"),
        "{text}"
    );
    assert!(
        text.contains("rename column dbo.t.old -> dbo.t.zzz"),
        "{text}"
    );
    assert!(!text.contains("zzz renamed_from"), "{text}");
    assert_eq!(crate::idtree::snapshot(&d.dir), before);
    // Correcting the command to agree with the annotation is a valid intent.
    let o = d.run(&["rename", "dbo.t.old", "aaa"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
}

#[test]
fn derived_column_conflicts_are_conditional_in_plan_text_and_json_without_recording_a_winner() {
    let d = Demo::new("provisional-blockers");
    d.table("table: dbo.old\ncolumns:\n  x: {type: int}\n");
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();
    let ids = crate::idtree::snapshot(&d.dir);
    d.table("table: dbo.a\nrenamed_from: dbo.old\ncolumns:\n  p: {type: int, renamed_from: x}\n  q: {type: int, renamed_from: x}\n");
    let b = d.dir.join("schema/dbo.z.yml");
    std::fs::write(
        &b,
        "table: dbo.b\nrenamed_from: dbo.old\ncolumns:\n  y: {type: int}\n",
    )
    .unwrap();
    let out = d.run(&["plan", "--no-input"]);
    assert_eq!(code(&out), FINDING, "{}{}", stdout(&out), stderr(&out));
    let text = stderr(&out);
    assert!(text.contains("2 change(s)"), "{text}");
    assert!(
        text.contains("if dbo.old -> dbo.a is what you meant"),
        "{text}"
    );
    assert!(
        text.contains("dbo.a.p") && text.contains("dbo.a.q"),
        "{text}"
    );
    let out = d.run(&["plan", "--format", "json"]);
    assert_eq!(code(&out), FINDING);
    let json: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
    let findings = json["findings"].as_array().unwrap();
    assert_eq!(findings.len(), 2, "{json}");
    assert!(
        findings
            .iter()
            .all(|f| f["id"] == "identity.conflicting-rename-intents")
    );
    assert!(
        !findings[0]["message"]
            .as_str()
            .unwrap()
            .contains("provisional")
    );
    assert!(
        findings[1]["message"]
            .as_str()
            .unwrap()
            .contains("provisional table identity")
    );
    assert_eq!(crate::idtree::snapshot(&d.dir), ids);

    // The same column contradiction is unconditional once the table identity
    // is no longer contested. Fixing both contradictions finally records it.
    std::fs::write(&b, "table: dbo.b\ncolumns:\n  y: {type: int}\n").unwrap();
    let out = d.run(&["plan", "--format", "json"]);
    assert_eq!(code(&out), FINDING);
    let json: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
    assert_eq!(json["findings"].as_array().unwrap().len(), 1);
    assert!(
        !json["findings"][0]["message"]
            .as_str()
            .unwrap()
            .contains("provisional")
    );
    assert_eq!(crate::idtree::snapshot(&d.dir), ids);
    d.table("table: dbo.a\nrenamed_from: dbo.old\ncolumns:\n  p: {type: int, renamed_from: x}\n  q: {type: int}\n");
    let out = d.run(&["plan", "--no-input"]);
    assert_eq!(code(&out), 0, "{}{}", stdout(&out), stderr(&out));
}

/// The split of side effects in SPEC §6.2: plan absorbs the annotation into the
/// ids file but never touches the YAML; stripping the now-redundant line is
/// fmt's job, and fmt must not strip one whose fact is not absorbed yet.
#[test]
fn fmt_strips_a_renamed_from_only_after_plan_absorbs_it() {
    let d = Demo::new("strip");
    d.table("table: dbo.t\ncolumns:\n  old_name: {type: nvarchar(50)}\n");
    d.run(&["plan"]);
    d.commit();

    let annotated = "table: dbo.t\n\ncolumns:\n  new_name:\n    type: nvarchar(50)\n    renamed_from: old_name\n";
    d.table(annotated);

    // The intent is still pending: fmt must keep the annotation, or the rename
    // would silently degrade into an ambiguity at the next plan.
    assert_eq!(code(&d.run(&["fmt"])), 0);
    let kept = std::fs::read_to_string(d.dir.join("schema/dbo.t.yml")).unwrap();
    assert!(
        kept.contains("renamed_from: old_name"),
        "a pending annotation must survive fmt: {kept}"
    );

    let o = d.run(&["plan"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    assert!(
        std::fs::read_to_string(d.dir.join("schema/dbo.t.yml"))
            .unwrap()
            .contains("renamed_from"),
        "plan must never rewrite the user's YAML"
    );

    // Absorbed now: fmt reports the file as non-canonical, then strips it.
    assert_eq!(code(&d.run(&["fmt", "--check"])), FINDING);
    assert_eq!(code(&d.run(&["fmt"])), 0);
    let stripped = std::fs::read_to_string(d.dir.join("schema/dbo.t.yml")).unwrap();
    assert!(
        !stripped.contains("renamed_from"),
        "an absorbed annotation is redundant and must be stripped: {stripped}"
    );
    assert!(stripped.contains("new_name"), "{stripped}");

    // The stripped file still plans cleanly — the fact lives in the ids file.
    assert_eq!(code(&d.run(&["plan", "--check"])), 0);
}

/// #404: a table's `renamed_from` names another file's table, so `fmt` has to
/// judge it against every file. After an applied `dbo.old -> dbo.new`, a new
/// `dbo.old` declared in another file makes the annotation redundant. `plan`
/// said so and asked for `fmt`, and a per-file `fmt` then kept the line for
/// ever.
#[test]
fn fmt_strips_a_table_rename_whose_source_name_another_file_reuses() {
    let d = Demo::new("reused_source");
    let old = |cols: &str| format!("table: dbo.old\ncolumns:\n{cols}");
    std::fs::write(d.dir.join("schema/dbo.old.yml"), old("  id: {type: int}\n")).unwrap();
    d.run(&["plan"]);
    d.commit();

    // The rename, absorbed into the ids file by plan.
    let renamed = d.dir.join("schema/dbo.old.yml");
    std::fs::write(
        &renamed,
        "table: dbo.new\nrenamed_from: dbo.old\ncolumns:\n  id: {type: int}\n",
    )
    .unwrap();
    let o = d.run(&["plan"]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    d.commit();

    // A fresh table under the vacated name, in a file of its own.
    std::fs::write(
        d.dir.join("schema/dbo.fresh.yml"),
        old("  code: {type: int}\n"),
    )
    .unwrap();
    let o = d.run(&["plan", "--format", "json"]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    assert!(
        stdout(&o).contains("fmt.redundant-annotation"),
        "the premise: plan calls the annotation redundant: {}",
        stdout(&o)
    );

    let o = d.run(&["fmt", "--format", "json"]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    assert!(
        stdout(&o).contains("fmt.annotation-dropped") && stdout(&o).contains("dbo.old"),
        "{}",
        stdout(&o)
    );
    let after = std::fs::read_to_string(&renamed).unwrap();
    assert!(!after.contains("renamed_from"), "{after}");

    // And the loop closes: plan no longer asks for fmt.
    let o = d.run(&["plan", "--format", "json"]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    assert!(
        !stdout(&o).contains("fmt.redundant-annotation"),
        "{}",
        stdout(&o)
    );
}

/// The negative: with the project-wide view, a table rename that `plan` has
/// not absorbed yet is still pending, and `fmt` keeps its annotation.
#[test]
fn fmt_keeps_a_table_rename_plan_has_not_absorbed_yet() {
    let d = Demo::new("pending_table_rename");
    std::fs::write(
        d.dir.join("schema/dbo.old.yml"),
        "table: dbo.old\ncolumns:\n  id: {type: int}\n",
    )
    .unwrap();
    d.run(&["plan"]);
    d.commit();
    std::fs::remove_file(d.dir.join("schema/dbo.old.yml")).unwrap();
    let renamed = d.dir.join("schema/dbo.new.yml");
    std::fs::write(
        &renamed,
        "table: dbo.new\nrenamed_from: dbo.old\ncolumns:\n  id: {type: int}\n",
    )
    .unwrap();
    assert_eq!(code(&d.run(&["fmt"])), 0);
    assert!(
        std::fs::read_to_string(&renamed)
            .unwrap()
            .contains("renamed_from: dbo.old")
    );
}

/// SPEC §5.3: two branches each add a same-named column, each hands out its own
/// uid, and git auto-merges the two lines cleanly. validate is the only thing
/// that can catch the result.
#[test]
fn validate_rejects_one_name_mapped_to_two_uids() {
    let d = Demo::new("dupuid");
    d.table(ONE_COLUMN);
    d.run(&["plan"]);
    assert_eq!(code(&d.run(&["validate"])), 0);

    // Simulate the auto-merge: a second uid pointing at the same column name.
    let file = d.ids_dir().join("dbo.t.json");
    let text = std::fs::read_to_string(&file).unwrap();
    let text = text.replacen(
        "    \"_end\": true",
        "    \"c_zzzzzz\": \"id\",\n\n    \"_end\": true",
        1,
    );
    std::fs::write(&file, text).unwrap();

    let o = d.run(&["validate"]);
    assert_eq!(
        code(&o),
        FINDING,
        "a scrambled identity file must fail validate"
    );
    let msg = stderr(&o);
    assert!(
        msg.contains("both point at"),
        "the duplicate must be named: {msg}"
    );
    assert!(
        msg.contains("decide which uid survives"),
        "the user must be told the remedy, since no algorithm can pick: {msg}"
    );
}

/// A file the tool writes must read back: a bare `no` is a boolean to YAML.
#[test]
fn fmt_quotes_scalars_that_yaml_would_misread() {
    let d = Demo::new("quote");
    d.table("table: dbo.t\ncolumns:\n  id: {type: int, default: no, description: 0123}\n");
    assert_eq!(code(&d.run(&["fmt"])), 0);

    let after = std::fs::read_to_string(d.dir.join("schema/dbo.t.yml")).unwrap();
    assert!(after.contains(r#"default: "no""#), "{after}");
    assert!(after.contains(r#"description: "0123""#), "{after}");

    // It reads back, and the values are unchanged.
    let o = d.run(&["validate"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
}

// ---- Phase 2: the mssql dialect wired into plan and validate ----

/// `plan --sql` writes a runnable T-SQL preview, with the warning header.
#[test]
fn plan_sql_writes_a_tsql_preview() {
    let d = Demo::new("plan-sql");
    d.table(ONE_COLUMN);
    let sql_path = d.dir.join("preview.sql");
    let o = d.run(&["plan", "--sql", sql_path.to_str().unwrap()]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));

    let script = std::fs::read_to_string(&sql_path).unwrap();
    assert!(
        script.contains("-- A preview, not an applyable plan"),
        "{script}"
    );
    assert!(
        script.contains("CREATE TABLE [dbo].[t] (\n    [id] bigint NOT NULL\n);"),
        "{script}"
    );
}

/// `strategy: online` has to survive the whole path — load, ids, diff, plan
/// file, emitter — or a user who declared it would get an exclusive-lock
/// rebuild on the large table they annotated to avoid exactly that (ADR-0003).
#[test]
fn an_online_strategy_reaches_the_emitted_sql_and_says_it_is_unverified() {
    let d = Demo::new("plan-sql-online");
    d.table(ONE_COLUMN);
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();

    d.table(
        "table: dbo.t\nstrategy:\n  online: true\ncolumns:\n  id: {type: bigint, nullable: false}\nindexes:\n  ix_t_id:\n    columns: [id]\n",
    );
    let sql_path = d.dir.join("preview.sql");
    let o = d.run(&["plan", "--sql", sql_path.to_str().unwrap()]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));

    let script = std::fs::read_to_string(&sql_path).unwrap();
    assert!(script.contains("WITH (ONLINE = ON);"), "{script}");
    // An offline plan cannot read the target's edition, and a preview that
    // reads as verified is the one thing worse than no preview.
    assert!(stdout(&o).contains("unverified"), "{}", stdout(&o));
    let o = d.run(&["plan", "--format", "json"]);
    let json: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert!(
        json["findings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["id"] == "strategy.online-unverified"),
        "{json}"
    );
}

/// A rename plans as sp_rename — proof the dialect, not a drop+add, is in charge.
#[test]
fn a_planned_rename_emits_sp_rename() {
    let d = Demo::new("plan-sql-rename");
    d.table(ONE_COLUMN);
    let o = d.run(&["plan"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    d.commit();

    d.table("table: dbo.t\ncolumns:\n  ident: {type: bigint, nullable: false, renamed_from: id}\n");
    let sql_path = d.dir.join("preview.sql");
    let o = d.run(&["plan", "--sql", sql_path.to_str().unwrap()]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));

    let script = std::fs::read_to_string(&sql_path).unwrap();
    assert!(
        script.contains("EXEC sp_rename N'[dbo].[t].[id]', N'ident', 'COLUMN';"),
        "{script}"
    );
    assert!(
        !script.contains("DROP"),
        "a rename must not plan as drop+add: {script}"
    );
}

/// The dialect's type knowledge reaches diff: two spellings of one type are not
/// a change, and validate rejects a type the engine does not have.
#[test]
fn respelling_a_type_produces_no_plan() {
    let d = Demo::new("plan-respell");
    d.table(ONE_COLUMN);
    let o = d.run(&["plan"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    d.commit();

    d.table("table: dbo.t\ncolumns:\n  id: {type: BIGINT, nullable: false}\n");
    let o = d.run(&["plan"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    assert!(
        stdout(&o).contains("No changes against HEAD ("),
        "{}",
        stdout(&o)
    );
}

/// The offline plan loads its declarations before it knows the dialect, and
/// the git baseline is assembled from `git show` and never sees `load`. Both
/// still get the routine-identity pass: `dbo.f(integer)` at the baseline and
/// `dbo.f(int)` now are one routine to the engine, and a plan that dropped and
/// recreated it would be a destructive plan for an object nobody changed
/// (ADR-0009 §1).
#[test]
fn an_offline_plan_spells_a_routine_the_same_way_on_both_sides() {
    let d = Demo::new("plan-routine-spelling");
    let f = |args: &str| {
        std::fs::write(
            d.dir.join("schema/dbo.f.function.yml"),
            format!(
                "function: dbo.f({args})\ndefinition: |-\n  (@a int) RETURNS int AS BEGIN RETURN @a END\n"
            ),
        )
        .unwrap();
    };
    f("integer");
    let o = d.run(&["plan"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    d.commit();

    f("int");
    let o = d.run(&["plan"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    assert!(
        stdout(&o).contains("No changes against HEAD ("),
        "{}",
        stdout(&o)
    );

    // And a signature that only differs in spelling from another's is a
    // collision the offline plan reports, not a second module it plans for.
    std::fs::write(
        d.dir.join("schema/dbo.f-2.function.yml"),
        "function: dbo.f(INTEGER)\ndefinition: |-\n  (@a int) RETURNS int AS BEGIN RETURN 2 END\n",
    )
    .unwrap();
    let o = d.run(&["plan"]);
    assert_ne!(code(&o), 0, "{}", stdout(&o));
    assert!(stderr(&o).contains("one object"), "{}", stderr(&o));
    let o = d.run(&["plan", "--format", "json"]);
    assert!(
        stdout(&o).contains("schema.name-collision"),
        "{}\n{}",
        stdout(&o),
        stderr(&o)
    );
}

/// The routine-identity pass re-keys a role's grants too, and two targets
/// that spell one routine are a collision to report, not a map entry to
/// overwrite: kept silently, the later permission set would replace the
/// earlier one, and the next plan would revoke what the declaration grants.
#[test]
fn two_grant_targets_that_spell_one_routine_are_a_collision() {
    let d = Demo::new("validate-grant-spelling");
    std::fs::write(
        d.dir.join("schema/app.role.yml"),
        "role: app\ngrants:\n  dbo.f(int): [execute]\n  dbo.f(integer): [execute]\n",
    )
    .unwrap();
    let o = d.run(&["validate"]);
    assert_eq!(code(&o), FINDING, "{}", stderr(&o));
    let err = stderr(&o);
    assert!(err.contains("role app"), "{err}");
    assert!(
        err.contains("`dbo.f(int)`") && err.contains("`dbo.f(integer)`"),
        "{err}"
    );
    let o = d.run(&["validate", "--format", "json"]);
    assert!(
        stdout(&o).contains("schema.name-collision"),
        "{}",
        stdout(&o)
    );

    // One spelling is one grant, whatever it is spelled as.
    std::fs::write(
        d.dir.join("schema/app.role.yml"),
        "role: app\ngrants:\n  dbo.f(int): [execute]\n",
    )
    .unwrap();
    let o = d.run(&["validate", "--format", "json"]);
    assert!(
        !stdout(&o).contains("schema.name-collision"),
        "{}",
        stdout(&o)
    );
}

#[test]
fn validate_rejects_what_the_engine_would_refuse() {
    let d = Demo::new("validate-dialect");
    // A postgres type, and a primary key over a nullable column.
    d.table(
        "table: dbo.t\ncolumns:\n  id: {type: jsonb}\n  code: {type: int}\nprimary_key: [code]\n",
    );
    let o = d.run(&["validate"]);
    assert_eq!(code(&o), FINDING);
    let err = stderr(&o);
    assert!(err.contains("has no type `jsonb`"), "{err}");
    assert!(err.contains("must be NOT NULL"), "{err}");
}

/// A narrowing type change carries the narrowing risk into the printed plan.
#[test]
fn a_narrowing_change_is_flagged_in_the_plan() {
    let d = Demo::new("plan-narrowing");
    d.table("table: dbo.t\ncolumns:\n  name: {type: 'nvarchar(100)'}\n");
    let o = d.run(&["plan"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    d.commit();

    d.table("table: dbo.t\ncolumns:\n  name: {type: 'nvarchar(50)'}\n");
    let o = d.run(&["plan"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let out = stdout(&o);
    assert!(out.contains("[narrowing]"), "{out}");
    assert!(out.contains("--allow narrowing"), "{out}");
}

#[test]
fn value_changing_conversions_explain_narrowing_in_every_review_format() {
    for (from, to, gated) in [
        ("binary(8)", "binary(16)", true),
        ("varbinary(8)", "binary(16)", true),
        ("nvarchar(100)", "nvarchar(50)", true),
        ("nvarchar(100)", "int", true),
        ("varbinary(8)", "varbinary(16)", false),
        ("binary(8)", "varbinary(16)", false),
    ] {
        let d = Demo::new("conversion-rationale");
        d.table(&format!(
            "table: dbo.t\ncolumns:\n  payload: {{type: '{from}'}}\n"
        ));
        assert_eq!(code(&d.run(&["plan"])), 0);
        d.commit();
        d.table(&format!(
            "table: dbo.t\ncolumns:\n  payload: {{type: '{to}'}}\n"
        ));
        let path = d.dir.join("plan.json");
        let plan = d.run(&["plan", "--out", path.to_str().unwrap()]);
        assert_eq!(code(&plan), 0, "{}", stderr(&plan));
        let mut outputs = vec![stdout(&plan)];
        for format in ["text", "json"] {
            let explained = d.run(&[
                "explain",
                "--plan",
                path.to_str().unwrap(),
                "--format",
                format,
            ]);
            assert_eq!(code(&explained), 0, "{}", stderr(&explained));
            outputs.push(stdout(&explained));
        }
        for output in outputs {
            if gated {
                for detail in [
                    "narrowing",
                    "values",
                    "changed",
                    "padding",
                    "truncated",
                    "rejected",
                ] {
                    assert!(
                        output.contains(detail),
                        "{from} -> {to} missing {detail}: {output}"
                    );
                }
            } else {
                assert!(!output.contains("padding"), "{from} -> {to}: {output}");
                assert!(!output.contains("narrowing"), "{from} -> {to}: {output}");
            }
        }
    }
}

#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn source_default_collation_notice_is_only_printed_once_during_onboarding() {
    let server = std::env::var("PBPS_TEST_DB").expect("PBPS_TEST_DB is not set");
    let own = OwnDatabase::new(&server, "collation_notice");
    on_server(
        own.connection(),
        "CREATE TABLE dbo.characters (code varchar(20) NULL, label nvarchar(20) NULL);",
    );
    let d = Demo::new("collation-notice");
    let notice = "source database default collation `";
    let pull = d.run(&["pull", "--db", own.connection()]);
    assert_eq!(code(&pull), 0, "{}", stderr(&pull));
    assert_eq!(
        stderr(&pull).matches(notice).count(),
        1,
        "{}",
        stderr(&pull)
    );
    d.commit();

    for args in [
        vec!["snapshot", "--db", own.connection(), "--force"],
        vec!["verify", "--db", own.connection()],
        vec!["plan", "--db", own.connection()],
    ] {
        let output = d.run(&args);
        assert_eq!(code(&output), 0, "{args:?}: {}", stderr(&output));
        assert!(
            !stderr(&output).contains(notice),
            "{args:?}: {}",
            stderr(&output)
        );
    }

    let init_project = Demo::new("collation-notice-init");
    std::fs::remove_file(init_project.dir.join("pbps.yml")).unwrap();
    let init_dir = &init_project.dir;
    let init = Command::new(BIN)
        .env("PBPS_COLLATION_NOTICE_SOURCE", own.connection())
        .arg("--project")
        .arg(init_dir)
        .args([
            "init",
            "--from",
            "source",
            "--url-env",
            "PBPS_COLLATION_NOTICE_SOURCE",
        ])
        .output()
        .unwrap();
    assert_eq!(code(&init), 0, "{}", stderr(&init));
    assert_eq!(
        stderr(&init).matches(notice).count(),
        1,
        "{}",
        stderr(&init)
    );

    // An unrelated catalog warning must still survive the shared connected
    // read: a column of an alias type, which is left out (a computed column
    // was this warning until #1174 made it expressible).
    on_server(own.connection(), "CREATE TYPE dbo.notice_type FROM int;");
    on_server(
        own.connection(),
        "ALTER TABLE dbo.characters ADD derived dbo.notice_type NULL;",
    );
    let verify = d.run(&["verify", "--db", own.connection()]);
    assert_eq!(code(&verify), 2, "{}", stderr(&verify));
    assert!(
        stderr(&verify).contains("user-defined type"),
        "{}",
        stderr(&verify)
    );
    assert!(!stderr(&verify).contains(notice), "{}", stderr(&verify));
}

#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn pull_reports_system_versioning_without_declaring_either_temporal_table() {
    let server = std::env::var("PBPS_TEST_DB").expect("PBPS_TEST_DB is not set");
    let own = OwnDatabase::new(&server, "temporal_pull");
    on_server(
        own.connection(),
        "CREATE TABLE dbo.plain (id int NOT NULL);
         CREATE TABLE dbo.versioned (
             id int NOT NULL PRIMARY KEY,
             valid_from datetime2 GENERATED ALWAYS AS ROW START NOT NULL,
             valid_to datetime2 GENERATED ALWAYS AS ROW END NOT NULL,
             PERIOD FOR SYSTEM_TIME (valid_from, valid_to)
         ) WITH (SYSTEM_VERSIONING = ON (HISTORY_TABLE = dbo.versioned_history));
         -- A history layout of its own leaves the pair out (#1176).
         CREATE INDEX ix_extra ON dbo.versioned_history (id);",
    );
    let d = Demo::new("temporal-pull");
    for table in ["versioned", "plain"] {
        on_server(
            own.connection(),
            &format!("CREATE TRIGGER dbo.tr_{table} ON dbo.{table} AFTER INSERT AS SELECT 1;"),
        );
    }
    let output = d.run(&["pull", "--db", own.connection()]);
    assert_eq!(code(&output), 0, "{}", stderr(&output));
    let warnings = stderr(&output);
    for name in ["dbo.versioned", "dbo.versioned_history"] {
        assert!(
            warnings
                .lines()
                .any(|line| line.contains(name) && line.contains("history table")),
            "{warnings}"
        );
        assert!(!d.dir.join("schema").join(format!("{name}.yml")).exists());
    }
    assert!(d.dir.join("schema/dbo.plain.yml").is_file());
    let validate = d.run(&["validate"]);
    assert_eq!(code(&validate), 0, "{}", stderr(&validate));
}

/// #1227 (DEC-1227.1): a table whose rows sit on a partition scheme is not
/// written, and the pull names the object holding them; a key or index on a
/// scheme of its own over ordinary rows is left out alone and its table
/// written. Declared as plain, bootstrap would have built them unpartitioned
/// and nothing would have compared unequal afterwards. What is written
/// validates, and no declaration is left naming what was left out.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn pull_names_partition_scheme_placement_and_omits_unrepresentable_objects() {
    let server = std::env::var("PBPS_TEST_DB").expect("PBPS_TEST_DB is not set");
    let own = OwnDatabase::new(&server, "partition_pull");
    on_server(
        own.connection(),
        "CREATE PARTITION FUNCTION pf (int) AS RANGE RIGHT FOR VALUES (10, 20);
         CREATE PARTITION SCHEME ps AS PARTITION pf ALL TO ([PRIMARY]);
         CREATE TABLE dbo.on_scheme (id int NOT NULL,
             CONSTRAINT pk_on_scheme PRIMARY KEY CLUSTERED (id)) ON ps (id);
         CREATE TABLE dbo.child (id int NOT NULL, parent_id int NULL,
             CONSTRAINT pk_child PRIMARY KEY (id),
             CONSTRAINT fk_child_on_scheme FOREIGN KEY (parent_id) REFERENCES dbo.on_scheme (id));
         CREATE TABLE dbo.ordinary (id int NOT NULL, v int NOT NULL, w int NOT NULL,
             CONSTRAINT pk_ordinary PRIMARY KEY CLUSTERED (id));
         CREATE INDEX ix_scheme ON dbo.ordinary (v) ON ps (v);
         CREATE INDEX ix_plain ON dbo.ordinary (w);
         CREATE TABLE dbo.control (id int NOT NULL, CONSTRAINT pk_control PRIMARY KEY (id));",
    );
    let d = Demo::new("partition-pull");
    let o = d.run(&["pull", "--db", own.connection()]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let warnings = stderr(&o);
    for named in [
        "dbo.on_scheme: its rows are on a partition scheme (clustered primary key `pk_on_scheme`)",
        "dbo.ordinary: index `ix_scheme` is on a partition scheme",
        "foreign key `fk_child_on_scheme` references partitioned table dbo.on_scheme",
    ] {
        assert!(warnings.contains(named), "{named}: {warnings}");
    }
    let schema = d.dir.join("schema");
    assert!(!schema.join("dbo.on_scheme.yml").exists());
    for kept in ["dbo.ordinary.yml", "dbo.child.yml", "dbo.control.yml"] {
        assert!(schema.join(kept).is_file(), "{kept}: {warnings}");
    }
    let ordinary = std::fs::read_to_string(schema.join("dbo.ordinary.yml")).unwrap();
    assert!(ordinary.contains("ix_plain"), "{ordinary}");
    assert!(!ordinary.contains("ix_scheme"), "{ordinary}");
    let child = std::fs::read_to_string(schema.join("dbo.child.yml")).unwrap();
    assert!(!child.contains("fk_child_on_scheme"), "{child}");
    let validate = d.run(&["validate"]);
    assert_eq!(code(&validate), 0, "{}", stderr(&validate));
}

/// Issue #2813, DEC-2813.1 (which replaces #1227's notice for these objects):
/// a table, a key or an index on a filegroup other than the database's default
/// is written as a `filegroup:`, and draws no notice. A nonclustered object
/// writes its own only where it is not beside its table's rows, and the
/// clustered one never does: its rows are the table's. A table, key and index
/// on the default filegroup are the control and write nothing. A connected
/// plan is empty and carries no `plan.unheld-object`.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn pull_and_plan_declare_an_off_default_filegroup_without_a_notice() {
    let server = std::env::var("PBPS_TEST_DB").expect("PBPS_TEST_DB is not set");
    let own = OwnDatabase::new(&server, "filegroup_pull");
    add_filegroups(own.connection(), &own.name, &["fgx"]);
    on_server(
        own.connection(),
        "CREATE TABLE dbo.off_default (id int NOT NULL, v int NOT NULL,
             CONSTRAINT pk_off_default PRIMARY KEY CLUSTERED (id)) ON fgx;
         CREATE INDEX ix_off_default ON dbo.off_default (v) ON fgx;
         CREATE INDEX ix_back_home ON dbo.off_default (id, v) ON [PRIMARY];
         CREATE TABLE dbo.mixed (id int NOT NULL, u int NOT NULL, w int NOT NULL,
             CONSTRAINT pk_mixed PRIMARY KEY CLUSTERED (id),
             CONSTRAINT uq_mixed UNIQUE NONCLUSTERED (u) ON fgx);
         CREATE INDEX ix_mixed ON dbo.mixed (w) ON fgx;
         CREATE TABLE dbo.control (id int NOT NULL, CONSTRAINT pk_control PRIMARY KEY (id));
         CREATE INDEX ix_control ON dbo.control (id);",
    );
    let d = Demo::new("filegroup-pull");
    let o = d.run(&["pull", "--db", own.connection()]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let warnings = stderr(&o);
    assert!(!warnings.contains("filegroup other than"), "{warnings}");
    let schema = d.dir.join("schema");
    let read = |name: &str| std::fs::read_to_string(schema.join(name)).unwrap();
    // Rows on fgx: the table says so once. Its index beside them says nothing,
    // and the one back on PRIMARY has to say where it is.
    let off = read("dbo.off_default.yml");
    assert!(off.contains("\nfilegroup: fgx\n"), "{off}");
    assert_eq!(off.matches("filegroup:").count(), 2, "{off}");
    assert!(off.contains("filegroup: PRIMARY"), "{off}");
    // Rows on the default: only what is elsewhere says so.
    let mixed = read("dbo.mixed.yml");
    assert!(!mixed.contains("\nfilegroup:"), "{mixed}");
    assert_eq!(mixed.matches("filegroup: fgx").count(), 2, "{mixed}");
    let control = read("dbo.control.yml");
    assert!(!control.contains("filegroup"), "{control}");
    let validate = d.run(&["validate"]);
    assert_eq!(code(&validate), 0, "{}", stderr(&validate));

    // A connected plan has nothing to say and nothing to change.
    d.commit();
    let o = d.run(&["baseline", "--db", own.connection(), "--reason", "adopt"]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    let o = d.run(&["plan", "--db", own.connection()]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    assert!(
        !stderr(&o).contains("filegroup other than"),
        "{}",
        stderr(&o)
    );
    assert!(stdout(&o).contains("No changes"), "{}", stdout(&o));
    let o = d.run(&["plan", "--db", own.connection(), "--format", "json"]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    let json = format!("{}{}", stdout(&o), stderr(&o));
    assert!(!json.contains("plan.unheld-object"), "{json}");
}

/// Issue #2813, offline: a declared filegroup is accepted as a name, and the
/// plan says once, per filegroup, that it is checked only against a database.
/// A table that declares none draws nothing, and the machine report carries
/// the same advisory under its own id.
#[test]
fn an_offline_plan_accepts_a_filegroup_by_name_and_says_it_is_not_checked() {
    let d = Demo::new("filegroup-offline");
    d.table(
        "table: dbo.t\ncolumns:\n  id: {type: int, nullable: false}\n  v: {type: int}\n\
         primary_key: [id]\nindexes:\n  ix_v:\n    columns: [v]\n    filegroup: fgx\n\
         filegroup: fgx\n",
    );
    let o = d.run(&["plan"]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    let said = stderr(&o);
    assert_eq!(said.matches("is not checked offline").count(), 1, "{said}");
    assert!(
        said.contains("table `dbo.t` (`fgx`), index `ix_v` of `dbo.t` (`fgx`)"),
        "{said}"
    );
    let o = d.run(&["plan", "--format", "json"]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    let json = format!("{}{}", stdout(&o), stderr(&o));
    assert!(json.contains("plan.filegroup-unchecked"), "{json}");
    // Negative: no filegroup, no advisory.
    let plain = Demo::new("filegroup-offline-plain");
    plain.table(ONE_COLUMN);
    let o = plain.run(&["plan"]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    assert!(
        !stderr(&o).contains("not checked offline"),
        "{}",
        stderr(&o)
    );
}

/// Adds user filegroups, each with one file, to a database a test owns.
fn add_filegroups(connection: &str, database: &str, names: &[&str]) {
    for name in names {
        on_server(
            connection,
            &format!(
                "ALTER DATABASE [{database}] ADD FILEGROUP {name};
                 ALTER DATABASE [{database}] ADD FILE (NAME='{database}_{name}',
                     FILENAME='/var/opt/mssql/data/{database}_{name}.ndf') TO FILEGROUP {name};"
            ),
        );
    }
}

/// Where each named object sits, as `object=filegroup` lines in one string.
fn placements(connection: &str) -> String {
    text_on_server(
        connection,
        "SELECT COALESCE(STRING_AGG(o.name + COALESCE('.' + i.name, '') + '=' + ds.name, ';')
                WITHIN GROUP (ORDER BY o.name, i.name), '')
           FROM sys.indexes i
           JOIN sys.objects o ON o.object_id = i.object_id AND o.type = 'U'
           JOIN sys.data_spaces ds ON ds.data_space_id = i.data_space_id;",
    )
}

/// Issue #2813: a table, a key and an index on a user filegroup are pulled,
/// bootstrapped onto an empty database that holds the filegroup, land on it,
/// and a re-plan is empty. A pulled file that names no filegroup the target
/// has is refused at plan by name, and so is a changed one.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn a_filegroup_round_trips_through_pull_and_bootstrap_and_a_missing_or_changed_one_is_refused() {
    let server = std::env::var("PBPS_TEST_DB").expect("PBPS_TEST_DB is not set");
    let source = OwnDatabase::new(&server, "filegroup2813_src");
    let target = OwnDatabase::new(&server, "filegroup2813_dst");
    let bare = OwnDatabase::new(&server, "filegroup2813_bare");
    add_filegroups(source.connection(), &source.name, &["fgx", "fgy"]);
    add_filegroups(target.connection(), &target.name, &["fgx", "fgy"]);
    on_server(
        source.connection(),
        "CREATE TABLE dbo.heap_t (id int NOT NULL, v int NOT NULL) ON fgx;
         CREATE TABLE dbo.keyed (id int NOT NULL, u int NOT NULL, w int NOT NULL,
             CONSTRAINT pk_keyed PRIMARY KEY NONCLUSTERED (id) ON fgx,
             CONSTRAINT uq_keyed UNIQUE NONCLUSTERED (u) ON fgy);
         CREATE INDEX ix_keyed ON dbo.keyed (w) ON fgx;
         CREATE TABLE dbo.clustered_t (id int NOT NULL, v int NOT NULL,
             CONSTRAINT pk_clustered_t PRIMARY KEY CLUSTERED (id)) ON fgy;
         CREATE INDEX ix_clustered_t ON dbo.clustered_t (v) ON fgy;
         CREATE TABLE dbo.plain (id int NOT NULL, CONSTRAINT pk_plain PRIMARY KEY (id));",
    );
    let ok = |o: &Output| assert_eq!(code(o), 0, "{}{}", stdout(o), stderr(o));
    let d = Demo::new("filegroup2813");
    ok(&d.run(&["pull", "--db", source.connection()]));
    d.commit();
    ok(&d.run(&["baseline", "--db", source.connection(), "--reason", "adopt"]));
    let before = placements(source.connection());
    ok(&d.run(&["bootstrap", "--db", target.connection()]));
    assert_eq!(placements(target.connection()), before);
    assert!(before.contains("keyed.pk_keyed=fgx"), "{before}");
    assert!(before.contains("keyed.uq_keyed=fgy"), "{before}");
    assert!(before.contains("plain.pk_plain=PRIMARY"), "{before}");
    let o = d.run(&["plan", "--db", target.connection()]);
    ok(&o);
    assert!(stdout(&o).contains("No changes"), "{}", stdout(&o));

    // A filegroup the database lacks is refused by name before bootstrap
    // builds anything, and at a connected plan.
    let o = d.run(&["bootstrap", "--db", bare.connection()]);
    assert_ne!(code(&o), 0, "{}", stdout(&o));
    assert!(stderr(&o).contains("`fgx`"), "{}", stderr(&o));
    assert!(stderr(&o).contains("does not have"), "{}", stderr(&o));
    // An existing table is edited rather than a new one added: a new table
    // would first meet the stale identity file, which is a different refusal.
    let plain = d.dir.join("schema/dbo.plain.yml");
    let undeclared = std::fs::read_to_string(&plain).unwrap();
    std::fs::write(&plain, format!("{undeclared}filegroup: fgz\n")).unwrap();
    let o = d.run(&["plan", "--db", target.connection()]);
    assert_ne!(code(&o), 0, "{}", stdout(&o));
    assert!(stderr(&o).contains("`fgz`"), "{}", stderr(&o));
    assert!(stderr(&o).contains("does not have"), "{}", stderr(&o));
    std::fs::write(&plain, undeclared).unwrap();

    // A changed one is refused by name, and nothing is planned for it.
    let path = d.dir.join("schema/dbo.heap_t.yml");
    let declared = std::fs::read_to_string(&path).unwrap();
    assert!(declared.contains("filegroup: fgx"), "{declared}");
    std::fs::write(&path, declared.replace("filegroup: fgx", "filegroup: fgy")).unwrap();
    let o = d.run(&["plan", "--db", target.connection()]);
    assert_ne!(code(&o), 0, "{}", stdout(&o));
    let said = stderr(&o);
    assert!(said.contains("dbo.heap_t"), "{said}");
    assert!(said.contains("`fgx`") && said.contains("`fgy`"), "{said}");
}

/// Issue #2813 (review round 1): a declared filegroup is resolved by the
/// engine under the target database's collation, which is how `ON [fg]` will
/// resolve it. On a case-sensitive database a declaration naming `fgx` does not
/// find the filegroup `FGX` and is refused by name (the engine itself answers
/// `Invalid filegroup 'fgx'`, Msg 1921), while `FGX` is found; on a
/// case-insensitive one `fgx` finds `FGX`. A case-sensitive database holding
/// both `fgx` and `FGX` is refused, since the model cannot tell them apart.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn a_filegroup_is_resolved_under_the_target_databases_collation() {
    let server = std::env::var("PBPS_TEST_DB").expect("PBPS_TEST_DB is not set");
    let sensitive = OwnDatabase::collated(&server, "fg2813_cs", "SQL_Latin1_General_CP1_CS_AS");
    let insensitive = OwnDatabase::collated(&server, "fg2813_ci", "SQL_Latin1_General_CP1_CI_AS");
    let twins = OwnDatabase::collated(&server, "fg2813_tw", "SQL_Latin1_General_CP1_CS_AS");
    add_filegroups(sensitive.connection(), &sensitive.name, &["FGX"]);
    add_filegroups(insensitive.connection(), &insensitive.name, &["FGX"]);
    // The logical file names are compared without case whatever the database's
    // collation, so the second filegroup's file is named apart by hand.
    add_filegroups(twins.connection(), &twins.name, &["FGX"]);
    on_server(
        twins.connection(),
        &format!(
            "ALTER DATABASE [{db}] ADD FILEGROUP fgx;
             ALTER DATABASE [{db}] ADD FILE (NAME='{db}_second',
                 FILENAME='/var/opt/mssql/data/{db}_second.ndf') TO FILEGROUP fgx;",
            db = twins.name
        ),
    );
    // Whether a placement starting with `prefix` is there, as one whole entry
    // of the `;`-separated list (the ledger's own tables are in it too).
    let has = |prefix: &str, connection: &str| {
        placements(connection)
            .split(';')
            .any(|entry| entry.starts_with(prefix))
    };
    let declare = |name: &str, filegroup: &str| {
        let d = Demo::new(name);
        std::fs::write(
            d.dir.join("schema/dbo.t.yml"),
            format!("table: dbo.t\ncolumns:\n  id: {{type: int, nullable: false}}\nfilegroup: {filegroup}\n"),
        )
        .unwrap();
        // Identities are minted and committed before a database is touched.
        let o = d.run(&["plan"]);
        assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
        d.commit();
        d
    };

    let lower = declare("filegroup2813-cs-lower", "fgx");
    let o = lower.run(&["bootstrap", "--db", sensitive.connection()]);
    assert_ne!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    assert!(stderr(&o).contains("`fgx`"), "{}", stderr(&o));
    assert!(stderr(&o).contains("does not have"), "{}", stderr(&o));
    assert!(!has("t=", sensitive.connection()), "nothing was built");

    let exact = declare("filegroup2813-cs-exact", "FGX");
    let o = exact.run(&["bootstrap", "--db", sensitive.connection()]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    assert!(has("t=FGX", sensitive.connection()));

    let folded = declare("filegroup2813-ci", "fgx");
    let o = folded.run(&["bootstrap", "--db", insensitive.connection()]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    assert!(has("t=FGX", insensitive.connection()));

    let both = declare("filegroup2813-twins", "fgx");
    let o = both.run(&["bootstrap", "--db", twins.connection()]);
    assert_ne!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    assert!(
        stderr(&o).contains("several that differ only in case"),
        "{}",
        stderr(&o)
    );
    assert!(!has("t=", twins.connection()), "nothing was built");
}

/// Issue #2813 (review round 2): the engine finds a filegroup by its
/// collation's equality, which folds more than the model's (ASCII case only),
/// so the model decides and the engine only confirms. Under an accent-
/// insensitive collation a declared `cafe` finds the filegroup `café` (and
/// `ON [cafe]` would place the table there), but reads back as `café`, a name
/// the model holds to be another; it is refused naming the stored one. Under a
/// case-sensitive collation `Éast` and `éast` are two filegroups, and the model
/// tells them apart as well, so neither is taken for the other's twin.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn the_model_and_not_the_collation_decides_which_filegroup_a_name_is() {
    let server = std::env::var("PBPS_TEST_DB").expect("PBPS_TEST_DB is not set");
    let accents = OwnDatabase::collated(&server, "fg2813_ai", "Latin1_General_100_CI_AI");
    let first = OwnDatabase::collated(&server, "fg2813_e1", "Latin1_General_100_CS_AS");
    let second = OwnDatabase::collated(&server, "fg2813_e2", "Latin1_General_100_CS_AS");
    let add = |own: &OwnDatabase, names: &[&str]| {
        for (n, name) in names.iter().enumerate() {
            on_server(
                own.connection(),
                &format!(
                    "ALTER DATABASE [{db}] ADD FILEGROUP [{name}];
                     ALTER DATABASE [{db}] ADD FILE (NAME='{db}_f{n}',
                         FILENAME='/var/opt/mssql/data/{db}_f{n}.ndf') TO FILEGROUP [{name}];",
                    db = own.name
                ),
            );
        }
    };
    add(&accents, &["café"]);
    // Both spellings sit in each database, so that a lookup that folded them
    // would find two where the model finds one.
    add(&first, &["Éast", "éast"]);
    add(&second, &["Éast", "éast"]);
    let has = |prefix: &str, connection: &str| {
        placements(connection)
            .split(';')
            .any(|entry| entry.starts_with(prefix))
    };
    let declare = |name: &str, filegroup: &str| {
        let d = Demo::new(name);
        std::fs::write(
            d.dir.join("schema/dbo.t.yml"),
            format!("table: dbo.t\ncolumns:\n  id: {{type: int, nullable: false}}\nfilegroup: {filegroup}\n"),
        )
        .unwrap();
        let o = d.run(&["plan"]);
        assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
        d.commit();
        d
    };

    let o = declare("filegroup2813-ai-folded", "cafe").run(&[
        "bootstrap",
        "--db",
        accents.connection(),
    ]);
    assert_ne!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    assert!(
        stderr(&o).contains("names the filegroup `cafe`, but the database's filegroup is `café`; declare it as stored"),
        "{}",
        stderr(&o)
    );
    assert!(!has("t=", accents.connection()), "nothing was built");
    let o = declare("filegroup2813-ai-stored", "café").run(&[
        "bootstrap",
        "--db",
        accents.connection(),
    ]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    assert!(has("t=café", accents.connection()));

    for (own, spelling) in [(&first, "Éast"), (&second, "éast")] {
        let o = declare(&format!("filegroup2813-cs-{spelling}"), spelling).run(&[
            "bootstrap",
            "--db",
            own.connection(),
        ]);
        assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
        assert!(has(&format!("t={spelling}"), own.connection()));
    }
}

/// Issue #2813 (review of the rebased head): whether an index sits where its
/// table's rows do is a question of which filegroup, not of a spelling folded
/// to one case. On a case-sensitive database `fgx` and `FGX` are two
/// filegroups, so an index on the other one than its table's is not beside the
/// rows, and a pull must not read it as if it were: it used to write no
/// placement for it, and a later rebuild moved the index onto the table's
/// filegroup. The model holds the two names equal (DEC-2813.1), so the
/// declaration that carries the placement is one `validate` refuses as
/// redundant; the pull leaves that table out and says why, rather than write
/// one that loses the placement, and says the same on a second pull. An index
/// on the very same filegroup, and a table whose objects sit apart under
/// names the model tells apart, are the controls: they are pulled.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn a_case_distinct_filegroup_is_not_pulled_as_beside_its_table() {
    let server = std::env::var("PBPS_TEST_DB").expect("PBPS_TEST_DB is not set");
    let source = OwnDatabase::collated(&server, "fg2813_t1", "Latin1_General_100_CS_AS");
    for (n, name) in ["fgx", "FGX", "other"].iter().enumerate() {
        on_server(
            source.connection(),
            &format!(
                "ALTER DATABASE [{db}] ADD FILEGROUP [{name}];
                 ALTER DATABASE [{db}] ADD FILE (NAME='{db}_f{n}',
                     FILENAME='/var/opt/mssql/data/{db}_f{n}.ndf') TO FILEGROUP [{name}];",
                db = source.name
            ),
        );
    }
    on_server(
        source.connection(),
        "CREATE TABLE dbo.twin_t (id int NOT NULL, a int NOT NULL) ON [fgx];
         CREATE INDEX ix_twin ON dbo.twin_t (a) ON [FGX];
         CREATE TABLE dbo.same_t (id int NOT NULL, a int NOT NULL) ON [fgx];
         CREATE INDEX ix_same ON dbo.same_t (a) ON [fgx];
         CREATE TABLE dbo.apart_t (id int NOT NULL, a int NOT NULL) ON [fgx];
         CREATE INDEX ix_apart ON dbo.apart_t (a) ON [other];",
    );
    let d = Demo::new("filegroup2813-case-pair");
    let files = || {
        let mut held: Vec<String> = std::fs::read_dir(d.dir.join("schema"))
            .unwrap()
            .map(|f| f.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        held.sort();
        held
    };
    let read = |file: &str| std::fs::read_to_string(d.dir.join("schema").join(file)).unwrap();
    let mut first = None;
    for round in ["first", "second"] {
        let mut args = vec!["pull", "--db", source.connection()];
        if round == "second" {
            args.push("--force");
        }
        let o = d.run(&args);
        assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
        assert_eq!(
            files(),
            ["dbo.apart_t.yml", "dbo.same_t.yml"],
            "{round} pull: the twin table is left out, not written without its index's placement"
        );
        assert!(
            stderr(&o).contains("table `dbo.twin_t` was left out")
                && stderr(&o).contains("index `ix_twin` names the filegroup `FGX`"),
            "{round} pull: {}",
            stderr(&o)
        );
        let now = (read("dbo.same_t.yml"), read("dbo.apart_t.yml"));
        match &first {
            None => first = Some(now),
            Some(before) => assert_eq!(before, &now, "the second pull changed what it wrote"),
        }
    }
    let (same, apart) = first.unwrap();
    assert!(same.contains("filegroup: fgx"), "{same}");
    assert_eq!(same.matches("filegroup:").count(), 1, "{same}");
    assert!(apart.contains("filegroup: other"), "{apart}");
    assert_eq!(apart.matches("filegroup:").count(), 2, "{apart}");

    // Control, on a case-insensitive database: `ON [FGX]` finds the one
    // filegroup, the catalog reads it back as stored, and the index is beside
    // its table's rows, so nothing is written for it.
    let folded = OwnDatabase::collated(&server, "fg2813_t2", "Latin1_General_100_CI_AS");
    on_server(
        folded.connection(),
        &format!(
            "ALTER DATABASE [{db}] ADD FILEGROUP [fgx];
             ALTER DATABASE [{db}] ADD FILE (NAME='{db}_f0',
                 FILENAME='/var/opt/mssql/data/{db}_f0.ndf') TO FILEGROUP [fgx];
             CREATE TABLE dbo.t (id int NOT NULL, a int NOT NULL) ON [fgx];
             CREATE INDEX ix_a ON dbo.t (a) ON [FGX];",
            db = folded.name
        ),
    );
    let d = Demo::new("filegroup2813-case-folded");
    let o = d.run(&["pull", "--db", folded.connection()]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    let written = std::fs::read_to_string(d.dir.join("schema/dbo.t.yml")).unwrap();
    assert!(written.contains("filegroup: fgx"), "{written}");
    assert_eq!(written.matches("filegroup:").count(), 1, "{written}");
}

/// Issue #902, on this engine: the reader leaves the ledger's tables out of
/// the pull but read a trigger on one of them (#891), and the pull wrote that
/// trigger's declaration — which `validate` refuses, because its table is
/// declared nowhere. The trigger is now left out and named, and what is
/// written validates. A trigger on an ordinary table is the control.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn pull_leaves_out_a_trigger_whose_table_it_does_not_write() {
    let server = std::env::var("PBPS_TEST_DB").expect("PBPS_TEST_DB is not set");
    let own = OwnDatabase::new(&server, "pull_ledger_trigger");
    on_server(
        own.connection(),
        "CREATE TABLE dbo.t (id int NOT NULL PRIMARY KEY);",
    );
    let d = Demo::new("pull-ledger-trigger");
    let o = d.run(&["pull", "--db", own.connection()]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    // The ledger's tables exist from here on.
    let o = d.run(&["baseline", "--db", own.connection(), "--reason", "adopt"]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    on_server(
        own.connection(),
        "CREATE TRIGGER dbo.tr_lock ON dbo.__pbps_lock AFTER UPDATE AS SET NOCOUNT ON;",
    );
    on_server(
        own.connection(),
        "CREATE TRIGGER dbo.tr_t ON dbo.t AFTER INSERT AS SET NOCOUNT ON;",
    );

    let o = d.run(&["pull", "--db", own.connection(), "--force"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    assert!(
        stderr(&o).contains("trigger dbo.__pbps_lock.tr_lock")
            && stderr(&o).contains("is not among the declarations"),
        "{}",
        stderr(&o)
    );
    let mut written: Vec<String> = std::fs::read_dir(d.dir.join("schema"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    written.sort();
    assert_eq!(written, ["dbo.t%2Etr_t.trigger.yml", "dbo.t.yml"]);
    let o = d.run(&["validate"]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
}

/// DECISIONS 444 moved the refusal to shared identity adoption. The catalog
/// must preserve the engine's separate parts until that boundary; splitting
/// them early would make a different, apparently representable name.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn pull_refuses_dotted_engine_names_before_writing_declarations_or_ids() {
    let server = std::env::var("PBPS_TEST_DB").expect("PBPS_TEST_DB is not set");
    for (kind, schema, table, column) in [
        ("schema", "schema.dot", "parent", "id"),
        ("table", "dbo", "table.dot", "id"),
        ("column", "dbo", "parent", "column.dot"),
    ] {
        let own = OwnDatabase::new(&server, &format!("dotted_{kind}"));
        if schema != "dbo" {
            on_server(own.connection(), &format!("CREATE SCHEMA [{schema}];"));
        }
        // Exercise the same names as key/index members and as the referenced
        // end of a foreign key, not only as a standalone catalog table.
        on_server(
            own.connection(),
            &format!(
                "CREATE TABLE [{schema}].[{table}] ([{column}] int NOT NULL PRIMARY KEY);
                 CREATE INDEX ix_parent ON [{schema}].[{table}] ([{column}]);
                 CREATE TABLE dbo.child (id int REFERENCES [{schema}].[{table}] ([{column}]));"
            ),
        );
        let d = Demo::new(&format!("dotted-pull-{kind}"));
        let config_before = std::fs::read(d.dir.join("pbps.yml")).unwrap();
        let output = d.run(&["pull", "--db", own.connection()]);
        assert_eq!(code(&output), 1, "{}", stderr(&output));
        let error = stderr(&output);
        assert!(error.contains(&format!("{kind} `{kind}.dot`")), "{error}");
        assert!(error.contains("cannot mint an identity"), "{error}");
        assert!(error.contains(&format!("rename the {kind}")), "{error}");
        assert!(error.contains("pull could not mint identities"), "{error}");
        assert_eq!(std::fs::read_dir(d.dir.join("schema")).unwrap().count(), 0);
        assert!(!d.ids_dir().exists());
        assert_eq!(
            std::fs::read(d.dir.join("pbps.yml")).unwrap(),
            config_before
        );
    }
}

#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn pull_round_trips_ordinary_engine_names_without_a_name_warning() {
    let server = std::env::var("PBPS_TEST_DB").expect("PBPS_TEST_DB is not set");
    let own = OwnDatabase::new(&server, "ordinary_names");
    on_server(
        own.connection(),
        "CREATE TABLE dbo.parent (id int NOT NULL PRIMARY KEY);
         CREATE INDEX [ix.parent] ON dbo.parent (id);
         CREATE TABLE dbo.child (id int, CONSTRAINT [fk.parent] FOREIGN KEY (id) REFERENCES dbo.parent (id));",
    );
    let d = Demo::new("ordinary-names-pull");
    let output = d.run(&["pull", "--db", own.connection()]);
    assert_eq!(code(&output), 0, "{}", stderr(&output));
    assert!(stderr(&output).is_empty(), "{}", stderr(&output));
    // Constraint/index names are plain mapping keys, not dot-joined identity
    // segments; refusing their dots would reject a format that already works.
    let parent = std::fs::read_to_string(d.dir.join("schema/dbo.parent.yml")).unwrap();
    let child = std::fs::read_to_string(d.dir.join("schema/dbo.child.yml")).unwrap();
    assert!(parent.contains("ix.parent"), "{parent}");
    assert!(child.contains("fk.parent"), "{child}");
    let ids: pbps_model::IdsFile = crate::idtree::model(&d.dir);
    assert_eq!(ids.tables.len(), 2);
    assert_eq!(ids.columns.len(), 2);
    let validate = d.run(&["validate"]);
    assert_eq!(code(&validate), 0, "{}", stderr(&validate));
}

#[test]
#[ignore = "needs live mssql"]
fn pull_preserves_trigger_definitions_with_yaml_controls() {
    let server = std::env::var("PBPS_TEST_DB").unwrap();
    let own = OwnDatabase::new(&server, "pull_controls2186");
    let connection = own.connection();
    for (i, name) in ["ordinary", "multi\nline", "guard\n\x1b[31m"]
        .iter()
        .enumerate()
    {
        on_server(
            connection,
            &format!("CREATE TABLE dbo.[{name}] (code int NOT NULL PRIMARY KEY);"),
        );
        // The header's ON table is split out of SQL Server's definition, so
        // the body must also name it to exercise scalar escaping.
        on_server(
            connection,
            &format!(
                "SET QUOTED_IDENTIFIER ON; SET ANSI_NULLS ON;
                 EXEC(N'CREATE TRIGGER dbo.skip_{i} ON dbo.[{name}] AFTER INSERT
                     AS DELETE FROM dbo.[{name}] WHERE code IS NULL;');"
            ),
        );
    }
    let expected = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let mut conn = connect_live(connection).await.unwrap();
            pbps_mssql::catalog::introspect(&mut conn)
                .await
                .unwrap()
                .schema
                .modules
        });
    assert_eq!(expected.len(), 3);
    assert!(expected.values().any(|m| m.definition.contains('\x1b')));

    let d = Demo::new("pull-controls2186");
    let pulled = d.run(&["pull", "--db", connection]);
    assert_eq!(code(&pulled), 0, "{}{}", stdout(&pulled), stderr(&pulled));
    let schema = d.dir.join("schema");
    assert_eq!(
        pbps_load::load_schema_dir(&schema).unwrap().schema.modules,
        expected
    );
    let files: Vec<_> = pbps_load::schema_files(&schema)
        .unwrap()
        .into_iter()
        .map(|p| {
            let bytes = std::fs::read(&p).unwrap();
            if p.to_string_lossy().ends_with(".trigger.yml") {
                let yaml = std::str::from_utf8(&bytes).unwrap();
                let module = pbps_load::load_module_str(&p, yaml).unwrap().module;
                assert_eq!(
                    yaml.contains("\ndefinition: \""),
                    module.definition.contains('\x1b'),
                    "{yaml:?}"
                );
            }
            (p, bytes)
        })
        .collect();
    for args in [&["validate"][..], &["fmt"], &["fmt", "--check"]] {
        let output = d.run(args);
        assert_eq!(code(&output), 0, "{}{}", stdout(&output), stderr(&output));
    }
    assert_eq!(
        pbps_load::load_schema_dir(&schema).unwrap().schema.modules,
        expected
    );
    for (path, bytes) in files {
        assert_eq!(std::fs::read(path).unwrap(), bytes);
    }
}

/// #1214: a constraint the plan adds is checked against the database too,
/// not only against what the plan itself puts there. A synonym already at
/// the name of a check the plan adds refuses the plan by name, where the
/// `ADD CONSTRAINT` used to reach apply and fail with Msg 2714. Control: the
/// same check under a free name plans and applies.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn a_synonym_at_an_added_checks_name_refuses_the_plan() {
    let server = std::env::var("PBPS_TEST_DB").expect("PBPS_TEST_DB is not set");
    let own = OwnDatabase::new(&server, "added_constraint_occupant");
    let connection = own.connection();
    on_server(
        connection,
        "CREATE TABLE dbo.t (id int NOT NULL); CREATE SYNONYM dbo.ck_taken FOR dbo.t;",
    );
    let with_check = |case: &str, check: &str| {
        let d = Demo::new(&format!("added-constraint-occupant-{case}"));
        let o = d.run(&["pull", "--db", connection]);
        assert_eq!(code(&o), 0, "{}", stderr(&o));
        d.commit();
        let o = d.run(&["baseline", "--db", connection, "--reason", "adopt"]);
        assert_eq!(code(&o), 0, "{}", stderr(&o));
        std::fs::write(
            d.dir.join("schema/dbo.t.yml"),
            format!(
                "table: dbo.t\ncolumns:\n  id: {{type: int, nullable: false}}\n\
                 checks:\n  {check}: id > 0\n"
            ),
        )
        .unwrap();
        let o = d.run(&["plan"]);
        assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
        d.commit();
        let plan = d.dir.join("plan.json");
        let o = d.run(&["plan", "--db", connection, "--out", plan.to_str().unwrap()]);
        (d, plan, o)
    };
    let (_d, plan, o) = with_check("taken", "ck_taken");
    assert_eq!(code(&o), 1, "{}{}", stdout(&o), stderr(&o));
    let err = stderr(&o);
    assert!(err.contains("already has synonym `dbo.ck_taken`"), "{err}");
    assert!(!plan.exists(), "a refused plan wrote {}", plan.display());

    let (d, plan, o) = with_check("free", "ck_free");
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let checksum = plan_checksum(&plan);
    let o = d.run(&[
        "apply",
        "--db",
        connection,
        "--plan",
        plan.to_str().unwrap(),
        "--checksum",
        &checksum,
        "--allow",
        "constraint",
    ]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
}

/// Tightening a column to NOT NULL on SQL Server takes down and puts back
/// the indexes and unique constraints over it, in the saved plan (#1363):
/// a key, an `INCLUDE` column, a filtered index and a UNIQUE constraint each
/// refuse the bare `ALTER COLUMN` (5074), and so does an index over a
/// `varchar` that widens as it tightens. A CHECK does not refuse it and is
/// left standing, and a foreign key referencing the UNIQUE constraint comes
/// down and goes back with it. Relaxing the same columns takes down the
/// filtered index alone, the one thing that refuses a relaxation.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn tightening_a_column_rebuilds_what_indexes_it_through_the_cli() {
    let server = std::env::var("PBPS_TEST_DB").expect("PBPS_TEST_DB is not set");
    let own = OwnDatabase::new(&server, "tighten1363");
    on_server(
        own.connection(),
        "CREATE TABLE dbo.t (id int NOT NULL CONSTRAINT pk_t PRIMARY KEY,
             k_ix int NULL, k_inc int NULL, k_filt int NULL,
             k_uq int NULL CONSTRAINT uq_t UNIQUE,
             k_ck int NULL CONSTRAINT ck_t CHECK (k_ck > 0),
             v varchar(10) NULL);
         CREATE INDEX ix_k ON dbo.t (k_ix);
         CREATE INDEX ix_inc ON dbo.t (id) INCLUDE (k_inc);
         CREATE INDEX ix_filt ON dbo.t (id) WHERE k_filt > 0;
         CREATE INDEX ix_v ON dbo.t (v);
         INSERT dbo.t VALUES (1, 5, 5, 5, 5, 5, 'abc');
         CREATE TABLE dbo.c (id int NOT NULL CONSTRAINT pk_c PRIMARY KEY,
             r int NULL CONSTRAINT fk_c REFERENCES dbo.t (k_uq));
         INSERT dbo.c VALUES (1, 5);",
    );
    let ok = |o: &Output| assert_eq!(code(o), 0, "{}{}", stdout(o), stderr(o));
    let d = Demo::new("tighten1363");
    ok(&d.run(&["pull", "--db", own.connection()]));
    d.commit();
    ok(&d.run(&["baseline", "--db", own.connection(), "--reason", "adopt"]));
    let path = d.dir.join("schema/dbo.t.yml");
    let pulled = std::fs::read_to_string(&path).unwrap();
    // Every column but `id` becomes NOT NULL (`relax` false) or back.
    let declare = |relax: bool| {
        let mut text = pulled.clone();
        for column in ["k_ix", "k_inc", "k_filt", "k_uq", "k_ck"] {
            let from = format!("  {column}:\n    type: int\n");
            assert!(text.contains(&from), "{column}: {text}");
            if !relax {
                text = text.replacen(&from, &format!("{from}    nullable: false\n"), 1);
            }
        }
        let from = "  v:\n    type: varchar(10)\n";
        assert!(text.contains(from), "{text}");
        // Relaxed, `v` keeps its new length: a type change rebuilds every
        // filtered index of its table (DEC-1169.2), which is not this.
        let to = if relax {
            "  v:\n    type: varchar(20)\n"
        } else {
            "  v:\n    type: varchar(20)\n    nullable: false\n"
        };
        std::fs::write(&path, text.replacen(from, to, 1)).unwrap();
    };
    let plan = d.dir.join("plan.json");
    let apply = |allow: &[&str]| {
        ok(&d.run(&["plan"]));
        d.commit();
        ok(&d.run(&[
            "plan",
            "--db",
            own.connection(),
            "--out",
            plan.to_str().unwrap(),
        ]));
        let saved = std::fs::read_to_string(&plan).unwrap();
        let checksum = plan_checksum(&plan);
        let mut args = vec![
            "apply",
            "--db",
            own.connection(),
            "--plan",
            plan.to_str().unwrap(),
            "--checksum",
            &checksum,
        ];
        for a in allow {
            args.extend_from_slice(&["--allow", a]);
        }
        ok(&d.run(&args));
        let o = d.run(&["plan", "--db", own.connection()]);
        ok(&o);
        assert!(stdout(&o).contains("No changes"), "{}", stdout(&o));
        saved
    };

    declare(false);
    let saved = apply(&["not-null", "constraint", "destructive"]);
    // `fk_c` references `uq_t`, so it comes down and goes back with it.
    for name in ["ix_k", "ix_inc", "ix_filt", "uq_t", "ix_v", "fk_c"] {
        assert!(
            saved.contains(&format!("\"name\": \"{name}\"")),
            "{name} is not rebuilt in the saved plan: {saved}"
        );
    }
    assert!(!saved.contains("\"ck_t\""), "the check is rebuilt: {saved}");
    on_server(
        own.connection(),
        "IF (SELECT COUNT(*) FROM sys.columns WHERE object_id = OBJECT_ID('dbo.t')
              AND name <> 'id' AND is_nullable = 1) <> 0 THROW 50000, 'still nullable', 1;
         IF (SELECT COUNT(*) FROM sys.indexes WHERE object_id = OBJECT_ID('dbo.t')
              AND name IN ('ix_k', 'ix_inc', 'ix_filt', 'uq_t', 'ix_v')) <> 5
             THROW 50000, 'a dependent was not put back', 1;
         IF OBJECT_ID('dbo.fk_c', 'F') IS NULL THROW 50000, 'fk_c was not put back', 1;",
    );

    // Relaxing takes down the filtered index, and nothing else.
    declare(true);
    let saved = apply(&["destructive"]);
    assert!(saved.contains("\"name\": \"ix_filt\""), "{saved}");
    for name in ["ix_k", "ix_inc", "uq_t", "ix_v", "fk_c"] {
        assert!(
            !saved.contains(&format!("\"name\": \"{name}\"")),
            "{name} is rebuilt by a relaxation: {saved}"
        );
    }
}

/// A NOT NULL tightening runs after the plan's rows on its table, which may
/// be what fills or removes its NULLs: an `ensure` update that gives the NULL
/// a value, and an `exact` table that deletes the row holding it. Both apply,
/// and the next plan is empty. A NULL row the plan leaves alone is still
/// counted, and the plan is refused before anything runs (#1367).
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn a_tightening_follows_the_rows_that_fill_or_remove_its_nulls_through_the_cli() {
    let server = std::env::var("PBPS_TEST_DB").expect("PBPS_TEST_DB is not set");
    let own = OwnDatabase::new(&server, "after_rows1367");
    let ok = |o: &Output| assert_eq!(code(o), 0, "{}{}", stdout(o), stderr(o));
    let d = Demo::new("after_rows1367");
    let table = |name: &str, nullable: bool, data: &str| {
        let c = if nullable {
            "{type: int}"
        } else {
            "{type: int, nullable: false}"
        };
        std::fs::write(
            d.dir.join(format!("schema/dbo.{name}.yml")),
            format!(
                "table: dbo.{name}\ncolumns:\n  id: {{type: int, nullable: false}}\n  \
                 c: {c}\nprimary_key: {{name: pk_{name}, columns: [id]}}\n{data}"
            ),
        )
        .unwrap();
    };
    // `filled` holds a NULL an update fills, `removed` one an exact delete
    // takes away, and `kept` one nothing touches.
    table(
        "filled",
        true,
        "data:\n  mode: ensure\n  rows:\n    1: {}\n",
    );
    table(
        "removed",
        true,
        "data:\n  mode: exact\n  rows:\n    1: {c: 5}\n    2: {}\n",
    );
    table(
        "kept",
        true,
        "data:\n  mode: ensure\n  rows:\n    1: {}\n    2: {}\n",
    );
    ok(&d.run(&["plan"]));
    d.commit();
    ok(&d.run(&["bootstrap", "--db", own.connection()]));

    let plan = d.dir.join("plan.json");
    let sql = d.dir.join("plan.sql");
    let planned = |d: &Demo| {
        ok(&d.run(&["plan"]));
        d.commit();
        ok(&d.run(&[
            "plan",
            "--db",
            own.connection(),
            "--out",
            plan.to_str().unwrap(),
            "--sql",
            sql.to_str().unwrap(),
        ]));
    };
    let apply = |allow: &[&str]| {
        let checksum = plan_checksum(&plan);
        let mut args = vec![
            "apply",
            "--db",
            own.connection(),
            "--plan",
            plan.to_str().unwrap(),
            "--checksum",
            &checksum,
        ];
        for a in allow {
            args.extend_from_slice(&["--allow", a]);
        }
        d.run(&args)
    };

    table(
        "filled",
        false,
        "data:\n  mode: ensure\n  rows:\n    1: {c: 5}\n",
    );
    table(
        "removed",
        false,
        "data:\n  mode: exact\n  rows:\n    1: {c: 5}\n",
    );
    planned(&d);
    let script = std::fs::read_to_string(&sql).unwrap();
    let at = |needle: &str| {
        script
            .find(needle)
            .unwrap_or_else(|| panic!("`{needle}` missing from:\n{script}"))
    };
    assert!(
        at("UPDATE [dbo].[filled]")
            < at("ALTER TABLE [dbo].[filled] ALTER COLUMN [c] int NOT NULL"),
        "{script}"
    );
    assert!(
        at("DELETE FROM [dbo].[removed]")
            < at("ALTER TABLE [dbo].[removed] ALTER COLUMN [c] int NOT NULL"),
        "{script}"
    );
    ok(&apply(&["not-null", "data-update", "data-delete"]));
    let o = d.run(&["plan", "--db", own.connection()]);
    ok(&o);
    assert!(stdout(&o).contains("No changes"), "{}", stdout(&o));
    on_server(
        own.connection(),
        "IF EXISTS (SELECT 1 FROM sys.columns WHERE object_id IN (OBJECT_ID('dbo.filled'),
              OBJECT_ID('dbo.removed')) AND name = 'c' AND is_nullable = 1)
             THROW 50000, 'still nullable', 1;",
    );

    // Negative: row 1 is filled, and row 2, which an `ensure` table no longer
    // declaring it leaves alone, still holds its NULL. Counted over the rows
    // the plan leaves, and refused before anything runs.
    table(
        "kept",
        false,
        "data:\n  mode: ensure\n  rows:\n    1: {c: 5}\n",
    );
    planned(&d);
    let refused = apply(&["not-null", "data-update"]);
    assert_ne!(code(&refused), 0, "{}", stdout(&refused));
    assert!(
        stderr(&refused).contains("1 existing NULLs in dbo.kept.c"),
        "{}",
        stderr(&refused)
    );
    on_server(
        own.connection(),
        "IF (SELECT COUNT(*) FROM dbo.kept WHERE c IS NULL) <> 2 THROW 50000, 'something ran', 1;",
    );
}

/// SQL Server computed columns go the whole way through the CLI (#1174).
/// `pull` declares a persisted and a non-persisted one, with the index and
/// check over them, in their own section; the next connected plan is empty;
/// `bootstrap` rebuilds them on an empty database and a second `pull` writes
/// the same files. An expression change on populated rows drops and re-adds
/// the column around its index and check, applies, recomputes the values and
/// leaves nothing to plan. A retype of a column a standing computed column
/// reads is refused by name before anything runs.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn computed_columns_round_trip_and_change_through_the_cli() {
    let server = std::env::var("PBPS_TEST_DB").expect("PBPS_TEST_DB is not set");
    let source = OwnDatabase::new(&server, "computed1174_src");
    let target = OwnDatabase::new(&server, "computed1174_dst");
    on_server(
        source.connection(),
        "CREATE TABLE dbo.t (id int NOT NULL CONSTRAINT pk_t PRIMARY KEY, a int NULL, b varchar(10) NULL,
             doubled AS (a * 2),
             label AS (CONCAT(b, '-', a)) PERSISTED,
             base AS (ISNULL(a, 0) + 1) PERSISTED NOT NULL);
         CREATE INDEX ix_label ON dbo.t (label);
         ALTER TABLE dbo.t ADD CONSTRAINT ck_label CHECK (label <> '');
         INSERT dbo.t (id, a, b) VALUES (1, 5, 'x'), (2, NULL, 'y');",
    );
    let ok = |o: &Output| assert_eq!(code(o), 0, "{}{}", stdout(o), stderr(o));
    let file = |d: &Demo| std::fs::read_to_string(d.dir.join("schema/dbo.t.yml")).unwrap();

    let d = Demo::new("computed1174");
    ok(&d.run(&["pull", "--db", source.connection()]));
    let pulled = file(&d);
    assert!(pulled.contains("\ncomputed:\n"), "{pulled}");
    assert!(pulled.contains("  label: {expression:"), "{pulled}");
    assert!(
        pulled.contains("persisted: true, not_null: true"),
        "{pulled}"
    );
    assert!(!pulled.contains("  doubled:\n    type"), "{pulled}");
    assert!(
        !pulled.contains("computed columns are not supported"),
        "{pulled}"
    );
    d.commit();
    ok(&d.run(&["baseline", "--db", source.connection(), "--reason", "adopt"]));
    let o = d.run(&["plan", "--db", source.connection()]);
    ok(&o);
    assert!(stdout(&o).contains("No changes"), "{}", stdout(&o));
    ok(&d.run(&["bootstrap", "--db", target.connection()]));
    let again = Demo::new("computed1174-again");
    ok(&again.run(&["pull", "--db", target.connection()]));
    assert_eq!(file(&again), file(&d));

    // An expression change on populated rows, through the gate.
    let path = d.dir.join("schema/dbo.t.yml");
    let changed = pulled.replacen("'-'", "'+'", 1);
    assert_ne!(changed, pulled, "{pulled}");
    std::fs::write(&path, &changed).unwrap();
    ok(&d.run(&["plan"]));
    d.commit();
    let plan = d.dir.join("plan.json");
    ok(&d.run(&[
        "plan",
        "--db",
        source.connection(),
        "--out",
        plan.to_str().unwrap(),
    ]));
    let checksum = plan_checksum(&plan);
    let apply = |allow: &[&str]| {
        let mut args = vec![
            "apply",
            "--db",
            source.connection(),
            "--plan",
            plan.to_str().unwrap(),
            "--checksum",
            &checksum,
        ];
        for a in allow {
            args.extend_from_slice(&["--allow", a]);
        }
        d.run(&args)
    };
    let refused = apply(&[]);
    assert_ne!(code(&refused), 0, "{}", stdout(&refused));
    assert!(
        stderr(&refused).contains("destructive"),
        "{}",
        stderr(&refused)
    );
    // The check over it is re-added, which is a constraint to approve too.
    ok(&apply(&["destructive", "constraint"]));
    let o = d.run(&["plan", "--db", source.connection()]);
    ok(&o);
    assert!(stdout(&o).contains("No changes"), "{}", stdout(&o));
    on_server(
        source.connection(),
        "IF (SELECT label FROM dbo.t WHERE id = 1) <> 'x+5' THROW 50000, 'not recomputed', 1;
         IF OBJECT_ID('dbo.ck_label', 'C') IS NULL THROW 50000, 'check not put back', 1;
         IF INDEXPROPERTY(OBJECT_ID('dbo.t'), 'ix_label', 'IndexID') IS NULL
             THROW 50000, 'index not put back', 1;",
    );

    // Negative: `a` is read by every computed column, which all stand; its
    // retype is refused by name, offline, before anything connects.
    let retyped = changed.replacen("  a:\n    type: int\n", "  a:\n    type: bigint\n", 1);
    assert_ne!(retyped, changed, "{changed}");
    std::fs::write(&path, retyped).unwrap();
    let o = d.run(&["plan"]);
    assert_ne!(code(&o), 0, "{}", stdout(&o));
    assert!(
        stderr(&o).contains("computed column dbo.t.doubled may read `a`"),
        "{}",
        stderr(&o)
    );
}

/// A system-versioned table goes the whole way through the CLI (#1176).
/// `pull` declares its period and its history, with no file for the history;
/// the next connected plan is empty; a bootstrap onto a database where the
/// history's name is taken is refused by name; `bootstrap` onto an empty one
/// rebuilds the pair, whose history then keeps a replaced row, and a second
/// `pull` writes the same file. A change to the table is refused by name,
/// offline, before anything runs.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn a_system_versioned_table_round_trips_through_the_cli() {
    let server = std::env::var("PBPS_TEST_DB").expect("PBPS_TEST_DB is not set");
    let source = OwnDatabase::new(&server, "temporal1176_src");
    let target = OwnDatabase::new(&server, "temporal1176_dst");
    let taken = OwnDatabase::new(&server, "temporal1176_taken");
    on_server(
        source.connection(),
        "CREATE TABLE dbo.t (id int NOT NULL CONSTRAINT pk_t PRIMARY KEY, v int NULL,
             vf datetime2 GENERATED ALWAYS AS ROW START NOT NULL,
             vt datetime2 GENERATED ALWAYS AS ROW END NOT NULL,
             PERIOD FOR SYSTEM_TIME (vf, vt))
         WITH (SYSTEM_VERSIONING = ON (HISTORY_TABLE = dbo.t_history,
                                       HISTORY_RETENTION_PERIOD = 3 DAYS));
         INSERT dbo.t (id, v) VALUES (1, 5);
         UPDATE dbo.t SET v = 6 WHERE id = 1;",
    );
    // Columns the history's would match, and the clustered index a finite
    // retention needs: the engine would adopt it, rows and all.
    on_server(
        taken.connection(),
        "CREATE TABLE dbo.t_history (id int NOT NULL, v int NULL,
             vf datetime2 NOT NULL, vt datetime2 NOT NULL);
         CREATE CLUSTERED INDEX ix_t_history ON dbo.t_history (vt, vf);",
    );
    let ok = |o: &Output| assert_eq!(code(o), 0, "{}{}", stdout(o), stderr(o));
    let file = |d: &Demo| std::fs::read_to_string(d.dir.join("schema/dbo.t.yml")).unwrap();

    let d = Demo::new("temporal1176");
    ok(&d.run(&["pull", "--db", source.connection()]));
    let pulled = file(&d);
    assert!(
        pulled.contains(
            "\nsystem_time:\n  period: [vf, vt]\n  versioning:\n    history: dbo.t_history\n    retention: 3 days\n"
        ),
        "{pulled}"
    );
    assert!(!d.dir.join("schema/dbo.t_history.yml").exists());
    d.commit();
    ok(&d.run(&["baseline", "--db", source.connection(), "--reason", "adopt"]));
    let o = d.run(&["plan", "--db", source.connection()]);
    ok(&o);
    assert!(stdout(&o).contains("No changes"), "{}", stdout(&o));

    let refused = d.run(&["bootstrap", "--db", taken.connection()]);
    assert_ne!(code(&refused), 0, "{}", stdout(&refused));
    assert!(
        stderr(&refused).contains("dbo.t names dbo.t_history as its history table"),
        "{}",
        stderr(&refused)
    );
    on_server(
        taken.connection(),
        "IF OBJECT_ID('dbo.t') IS NOT NULL THROW 50000, 'bootstrap ran', 1;",
    );

    ok(&d.run(&["bootstrap", "--db", target.connection()]));
    on_server(
        target.connection(),
        "INSERT dbo.t (id, v) VALUES (1, 5);
         UPDATE dbo.t SET v = 6 WHERE id = 1;
         IF (SELECT COUNT(*) FROM dbo.t_history WHERE v = 5) <> 1
             THROW 50000, 'no history kept', 1;
         IF (SELECT history_retention_period FROM sys.tables WHERE name = 't') <> 3
             THROW 50000, 'retention not kept', 1;",
    );
    let again = Demo::new("temporal1176-again");
    ok(&again.run(&["pull", "--db", target.connection()]));
    assert_eq!(file(&again), file(&d));

    // Negative: a NOT NULL column added to it is refused by name before
    // anything connects, rather than planned with history side effects; a
    // nullable one is the change it takes (#1177).
    let path = d.dir.join("schema/dbo.t.yml");
    let added = pulled.replacen(
        "  vf:\n",
        "  note:\n    type: int\n    nullable: false\n  vf:\n",
        1,
    );
    assert_ne!(added, pulled, "{pulled}");
    std::fs::write(&path, added).unwrap();
    let o = d.run(&["plan"]);
    assert_ne!(code(&o), 0, "{}", stdout(&o));
    assert!(
        stderr(&o).contains("dbo.t has `system_time`")
            && stderr(&o).contains("add a NOT NULL column"),
        "{}",
        stderr(&o)
    );
}

/// A table made at a history's name after `plan --db` and before `apply` is
/// refused under the lock, before anything runs, by a transactional apply and
/// a staged one alike: SQL Server would take it as the history, rows and all,
/// and the closing read would fold it into the pair (#1501 review).
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn a_history_name_taken_after_the_plan_is_refused_at_apply() {
    late_history_name("t_history");
}

#[test]
#[ignore = "needs a live SQL Server; run through the lane wrapper"]
fn step5_connected_history_refusals_show_each_name_once() {
    for name in message_boundaries::CASES {
        late_history_name(name);
    }
}

fn late_history_name(name: &str) {
    let quoted = message_boundaries::quote(name, false);
    let shown = pbps_model::escape::Escaped(name).to_string();
    let server = std::env::var("PBPS_TEST_DB").expect("PBPS_TEST_DB is not set");
    let own = OwnDatabase::new(&server, "temporal1176_late");
    on_server(
        own.connection(),
        "CREATE TABLE dbo.base (id int NOT NULL CONSTRAINT pk_base PRIMARY KEY);",
    );
    let ok = |o: &Output| assert_eq!(code(o), 0, "{}{}", stdout(o), stderr(o));
    let d = Demo::new("temporal1176-late");
    ok(&d.run(&["pull", "--db", own.connection()]));
    d.commit();
    ok(&d.run(&["baseline", "--db", own.connection(), "--reason", "adopt"]));
    std::fs::write(
        d.dir.join("schema/dbo.t.yml"),
        format!("table: dbo.t\ncolumns:\n  id: {{type: int, nullable: false}}\n  vf: {{type: datetime2(7), nullable: false}}\n  vt: {{type: datetime2(7), nullable: false}}\n\nprimary_key: [id]\n\nsystem_time:\n  period: [vf, vt]\n  versioning:\n    history: {}\n", message_boundaries::yaml_scalar(&format!("dbo.{name}"))),
    )
    .unwrap();
    ok(&d.run(&["plan"]));
    d.commit();
    let plan = |name: &str, staged: bool| {
        let path = d.dir.join(name);
        let mut args = vec![
            "plan",
            "--db",
            own.connection(),
            "--out",
            path.to_str().unwrap(),
        ];
        if staged {
            args.push("--staged");
        }
        ok(&d.run(&args));
        path
    };
    let transactional = plan("plan.json", false);
    let staged = plan("staged.json", true);
    // Now, and adoptable: matching columns, and a clustered index.
    on_server(
        own.connection(),
        &format!("CREATE TABLE dbo.{quoted} (id int NOT NULL, vf datetime2 NOT NULL, vt datetime2 NOT NULL);
         CREATE CLUSTERED INDEX ix_t_history ON dbo.{quoted} (vt, vf);
         INSERT dbo.{quoted} VALUES (7, '2000-01-01', '2001-01-01');"),
    );
    for (path, extra) in [(&transactional, None), (&staged, Some("--staged"))] {
        let checksum = plan_checksum(path);
        let mut args = vec![
            "apply",
            "--db",
            own.connection(),
            "--plan",
            path.to_str().unwrap(),
            "--checksum",
            &checksum,
        ];
        args.extend(extra);
        let refused = d.run(&args);
        assert_ne!(code(&refused), 0, "{extra:?}: {}", stdout(&refused));
        assert!(
            stderr(&refused).contains(&format!("dbo.t names dbo.{shown} as its history table")),
            "{extra:?}: {}",
            stderr(&refused)
        );
        message_boundaries::refused(refused, name, "as its history table");
        on_server(
            own.connection(),
            &format!(
                "IF OBJECT_ID('dbo.t') IS NOT NULL THROW 50000, 'the table was created', 1;
             IF (SELECT temporal_type FROM sys.tables WHERE name = N'{}') <> 0
                 THROW 50000, 'the table was adopted', 1;",
                name.replace('\'', "''")
            ),
        );
    }
}

/// A table that appears at a history's name after every check before the
/// statements, and before the history is renamed to it, is never taken as
/// the history: the history is created under the engine's own name and
/// renamed, and the rename onto a taken name fails, taking the `CREATE` back
/// with it, in a transactional apply and in a staged one, whose statements
/// commit one by one (#1501 review). A database DDL trigger stands in for the
/// other session: it fires inside the statement's own transaction when the
/// engine creates `dbo.t`, ahead of the renames.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn a_history_taken_over_mid_apply_rolls_the_plan_back() {
    let server = std::env::var("PBPS_TEST_DB").expect("PBPS_TEST_DB is not set");
    let own = OwnDatabase::new(&server, "temporal1176_race");
    on_server(
        own.connection(),
        "CREATE TABLE dbo.base (id int NOT NULL CONSTRAINT pk_base PRIMARY KEY);",
    );
    let ok = |o: &Output| assert_eq!(code(o), 0, "{}{}", stdout(o), stderr(o));
    let d = Demo::new("temporal1176-race");
    ok(&d.run(&["pull", "--db", own.connection()]));
    d.commit();
    ok(&d.run(&["baseline", "--db", own.connection(), "--reason", "adopt"]));
    std::fs::write(
        d.dir.join("schema/dbo.t.yml"),
        "table: dbo.t\ncolumns:\n  id: {type: int, nullable: false}\n  vf: {type: datetime2(7), nullable: false}\n  vt: {type: datetime2(7), nullable: false}\n\nprimary_key: [id]\n\nsystem_time:\n  period: [vf, vt]\n  versioning:\n    history: dbo.t_history\n",
    )
    .unwrap();
    ok(&d.run(&["plan"]));
    d.commit();
    // A transactional apply, and a staged one, whose statements commit one
    // by one: the history's renames must not leave the `CREATE` behind.
    for staged in [false, true] {
        let path = d.dir.join(if staged { "staged.json" } else { "plan.json" });
        let mut args = vec![
            "plan",
            "--db",
            own.connection(),
            "--out",
            path.to_str().unwrap(),
        ];
        if staged {
            args.push("--staged");
        }
        ok(&d.run(&args));
        on_server(
            own.connection(),
            "CREATE TRIGGER tr_sneak ON DATABASE FOR CREATE_TABLE AS
             IF EVENTDATA().value('(/EVENT_INSTANCE/ObjectName)[1]', 'sysname') = N't'
             BEGIN
                 CREATE TABLE dbo.t_history (id int NOT NULL, vf datetime2 NOT NULL,
                                             vt datetime2 NOT NULL);
                 -- The layout the engine would build, so the read-back alone
                 -- cannot tell it from the statement's own.
                 CREATE CLUSTERED INDEX ix_t_history ON dbo.t_history (vt, vf)
                     WITH (DATA_COMPRESSION = PAGE);
                 INSERT dbo.t_history VALUES (7, '2000-01-01', '2001-01-01');
             END;",
        );
        let checksum = plan_checksum(&path);
        let mut args = vec![
            "apply",
            "--db",
            own.connection(),
            "--plan",
            path.to_str().unwrap(),
            "--checksum",
            &checksum,
        ];
        if staged {
            args.push("--staged");
        }
        let refused = d.run(&args);
        on_server(own.connection(), "DROP TRIGGER tr_sneak ON DATABASE;");
        assert_ne!(code(&refused), 0, "staged {staged}: {}", stdout(&refused));
        assert!(
            stderr(&refused).contains("'t_history' is already in use"),
            "staged {staged}: {}",
            stderr(&refused)
        );
        // Nothing is left: not the table, not an engine-named history, and
        // not the trigger's table, which ran in the statement's transaction.
        on_server(
            own.connection(),
            "IF OBJECT_ID('dbo.t') IS NOT NULL OR OBJECT_ID('dbo.t_history') IS NOT NULL
                 OR EXISTS (SELECT 1 FROM sys.tables WHERE name LIKE 'MSSQL_TemporalHistoryFor%')
                 THROW 50000, 'the CREATE was left behind', 1;",
        );
    }
}

/// A history declared in another schema is renamed off the engine's name
/// before it is moved there (#1512): that schema may hold an object of exactly
/// the engine's name, which the move would meet although the declared name is
/// free. A database DDL trigger stands in for the object, made inside the
/// `CREATE`'s own transaction once the engine has named the history. A
/// declared name that is taken still fails the plan and leaves nothing.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn a_history_moved_to_its_schema_does_not_pass_through_the_engines_name() {
    let server = std::env::var("PBPS_TEST_DB").expect("PBPS_TEST_DB is not set");
    let own = OwnDatabase::new(&server, "temporal1512_move");
    on_server(
        own.connection(),
        "CREATE TABLE dbo.base (id int NOT NULL CONSTRAINT pk_base PRIMARY KEY);",
    );
    on_server(own.connection(), "CREATE SCHEMA hist;");
    let ok = |o: &Output| assert_eq!(code(o), 0, "{}{}", stdout(o), stderr(o));
    let d = Demo::new("temporal1512-move");
    ok(&d.run(&["pull", "--db", own.connection()]));
    d.commit();
    ok(&d.run(&["baseline", "--db", own.connection(), "--reason", "adopt"]));
    std::fs::write(
        d.dir.join("schema/dbo.t.yml"),
        "table: dbo.t\ncolumns:\n  id: {type: int, nullable: false}\n  vf: {type: datetime2(7), nullable: false}\n  vt: {type: datetime2(7), nullable: false}\n\nprimary_key: [id]\n\nsystem_time:\n  period: [vf, vt]\n  versioning:\n    history: hist.t_history\n",
    )
    .unwrap();
    ok(&d.run(&["plan"]));
    d.commit();
    let path = d.dir.join("plan.json");
    ok(&d.run(&[
        "plan",
        "--db",
        own.connection(),
        "--out",
        path.to_str().unwrap(),
    ]));
    let checksum = plan_checksum(&path);
    let apply = || {
        d.run(&[
            "apply",
            "--db",
            own.connection(),
            "--plan",
            path.to_str().unwrap(),
            "--checksum",
            &checksum,
        ])
    };
    // Fires once the engine has created `dbo.t` and named its history, and
    // makes `hist.<name>` before the plan's own statements move it.
    let sneak = |name: &str| {
        format!(
            "CREATE TRIGGER tr_sneak ON DATABASE FOR CREATE_TABLE AS
             IF EVENTDATA().value('(/EVENT_INSTANCE/ObjectName)[1]', 'sysname') = N't'
             BEGIN
                 DECLARE @name sysname = {name};
                 DECLARE @sql nvarchar(max) =
                     N'CREATE TABLE hist.' + QUOTENAME(@name) + N' (x int NOT NULL);';
                 EXEC sys.sp_executesql @sql;
             END;"
        )
    };

    // The declared name taken: refused, and nothing is left behind.
    on_server(own.connection(), &sneak("N't_history'"));
    let refused = apply();
    on_server(own.connection(), "DROP TRIGGER tr_sneak ON DATABASE;");
    assert_ne!(code(&refused), 0, "{}", stdout(&refused));
    assert!(
        stderr(&refused).contains("'t_history' is already in use"),
        "{}",
        stderr(&refused)
    );
    on_server(
        own.connection(),
        "IF OBJECT_ID('dbo.t') IS NOT NULL OR OBJECT_ID('hist.t_history') IS NOT NULL
             OR EXISTS (SELECT 1 FROM sys.tables WHERE name LIKE 'MSSQL_TemporalHistoryFor%'
                                                    OR name LIKE 'pbps_history_%')
             THROW 50000, 'the CREATE was left behind', 1;",
    );

    // The engine's name taken in the declared schema: the plan applies.
    on_server(
        own.connection(),
        &sneak(
            "(SELECT OBJECT_NAME(history_table_id) FROM sys.tables
               WHERE object_id = OBJECT_ID(N'dbo.t'))",
        ),
    );
    let applied = apply();
    on_server(own.connection(), "DROP TRIGGER tr_sneak ON DATABASE;");
    ok(&applied);
    on_server(
        own.connection(),
        "IF NOT EXISTS (SELECT 1 FROM sys.tables WHERE object_id = OBJECT_ID('dbo.t')
                          AND history_table_id = OBJECT_ID('hist.t_history'))
             THROW 50000, 'hist.t_history is not the history of dbo.t', 1;
         IF INDEXPROPERTY(OBJECT_ID('hist.t_history'), 'ix_t_history', 'IndexID') IS NULL
             THROW 50000, 'the history index was not renamed', 1;
         IF NOT EXISTS (SELECT 1 FROM sys.tables t
                         WHERE t.schema_id = SCHEMA_ID('hist')
                           AND t.name LIKE 'MSSQL_TemporalHistoryFor%')
             THROW 50000, 'the trigger did not take the engine''s name', 1;
         IF EXISTS (SELECT 1 FROM sys.tables WHERE name LIKE 'pbps_history_%')
             THROW 50000, 'the staged name was left behind', 1;",
    );
    ok(&d.run(&["verify", "--db", own.connection()]));
}

/// A history's schema is held to the database's spelling before bootstrap
/// runs, like a table's (#1501 review). Without that, the history was created
/// in `Hist`, read back so, and the recorded state already differed from the
/// declaration.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn a_history_schema_the_database_spells_otherwise_is_refused() {
    let server = std::env::var("PBPS_TEST_DB").expect("PBPS_TEST_DB is not set");
    let own = OwnDatabase::new(&server, "temporal1176_spelt");
    on_server(own.connection(), "CREATE SCHEMA Hist;");
    let d = Demo::new("temporal1176-spelt");
    std::fs::write(
        d.dir.join("schema/dbo.t.yml"),
        "table: dbo.t\ncolumns:\n  id: {type: int, nullable: false}\n  vf: {type: datetime2(7), nullable: false}\n  vt: {type: datetime2(7), nullable: false}\n\nprimary_key: [id]\n\nsystem_time:\n  period: [vf, vt]\n  versioning:\n    history: hist.t_history\n",
    )
    .unwrap();
    let o = d.run(&["plan"]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    d.commit();
    let refused = d.run(&["bootstrap", "--db", own.connection()]);
    assert_ne!(code(&refused), 0, "{}", stdout(&refused));
    assert!(
        stderr(&refused)
            .contains("`hist` (the schema of `dbo.t`'s history table) is written `Hist`"),
        "{}",
        stderr(&refused)
    );
    on_server(
        own.connection(),
        "IF OBJECT_ID('dbo.t') IS NOT NULL THROW 50000, 'bootstrap ran', 1;",
    );
}

/// A nullable column added to a populated system-versioned table, with a
/// schema-bound view over it, goes the whole way through the CLI (#1177):
/// a saved plan applies, the engine adds the column to the history beside
/// the table with versioning left on, every history row keeps its values and
/// its period, `verify` is clean and the next plan is empty. A saved plan that
/// meets the pair changed since it was planned (its retention, out of band)
/// is refused before any DDL.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn a_nullable_column_is_added_to_a_populated_temporal_table() {
    let server = std::env::var("PBPS_TEST_DB").expect("PBPS_TEST_DB is not set");
    let own = OwnDatabase::new(&server, "temporal1177_add");
    on_server(
        own.connection(),
        "CREATE TABLE dbo.t (id int NOT NULL CONSTRAINT pk_t PRIMARY KEY, v int NULL,
             vf datetime2 GENERATED ALWAYS AS ROW START NOT NULL,
             vt datetime2 GENERATED ALWAYS AS ROW END NOT NULL,
             PERIOD FOR SYSTEM_TIME (vf, vt))
         WITH (SYSTEM_VERSIONING = ON (HISTORY_TABLE = dbo.t_history,
                                       HISTORY_RETENTION_PERIOD = 6 MONTHS));
         INSERT dbo.t (id, v) VALUES (1, 1), (2, 2);
         UPDATE dbo.t SET v = v + 10;
         DELETE dbo.t WHERE id = 2;",
    );
    on_server(
        own.connection(),
        "CREATE VIEW dbo.v_t WITH SCHEMABINDING AS SELECT id, v FROM dbo.t;",
    );
    // The history as it stands, every row with its period, kept beside the
    // database in a property no declaration reads, to compare after.
    on_server(
        own.connection(),
        "IF (SELECT COUNT(*) FROM dbo.t_history) <> 3 THROW 50000, 'not three versions', 1;
         DECLARE @sum int = (SELECT CHECKSUM_AGG(CHECKSUM(id, v, vf, vt)) FROM dbo.t_history);
         EXEC sp_addextendedproperty N'history1177', @sum;",
    );
    let ok = |o: &Output| assert_eq!(code(o), 0, "{}{}", stdout(o), stderr(o));
    let d = Demo::new("temporal1177-add");
    ok(&d.run(&["pull", "--db", own.connection()]));
    d.commit();
    ok(&d.run(&["baseline", "--db", own.connection(), "--reason", "adopt"]));
    let path = d.dir.join("schema/dbo.t.yml");
    let pulled = std::fs::read_to_string(&path).unwrap();
    let added = pulled.replacen(
        "  vf:\n",
        "  note:\n    type: int\n    default: \"5\"\n  vf:\n",
        1,
    );
    assert_ne!(added, pulled, "{pulled}");
    std::fs::write(&path, added).unwrap();
    ok(&d.run(&["plan"]));
    d.commit();
    let plan = |name: &str| {
        let path = d.dir.join(name);
        ok(&d.run(&[
            "plan",
            "--db",
            own.connection(),
            "--out",
            path.to_str().unwrap(),
        ]));
        path
    };
    let apply = |path: &std::path::Path| {
        let checksum = plan_checksum(path);
        d.run(&[
            "apply",
            "--db",
            own.connection(),
            "--plan",
            path.to_str().unwrap(),
            "--checksum",
            &checksum,
        ])
    };

    let fresh = plan("plan.json");
    let applied = apply(&fresh);
    ok(&applied);
    assert!(
        stdout(&applied).contains("Applied 1 change"),
        "{}",
        stdout(&applied)
    );
    on_server(
        own.connection(),
        "IF (SELECT temporal_type FROM sys.tables WHERE name = 't') <> 2
             OR (SELECT history_retention_period FROM sys.tables WHERE name = 't') <> 6
             THROW 50000, 'versioning or retention moved', 1;
         IF COL_LENGTH('dbo.t', 'note') IS NULL THROW 50000, 'the table has no note', 1;
         IF COL_LENGTH('dbo.t_history', 'note') IS NULL
             THROW 50000, 'the history has no note', 1;
         IF OBJECT_ID('dbo.v_t') IS NULL THROW 50000, 'the view is gone', 1;",
    );
    // In a batch of its own: it names the new column, which a batch compiled
    // before the column existed could not.
    on_server(
        own.connection(),
        "IF EXISTS (SELECT 1 FROM dbo.t_history WHERE note IS NOT NULL)
             OR EXISTS (SELECT 1 FROM dbo.t WHERE note IS NOT NULL)
             THROW 50000, 'an existing row has a note', 1;",
    );
    on_server(
        own.connection(),
        "IF (SELECT COUNT(*) FROM dbo.t_history) <> 3
             OR (SELECT CHECKSUM_AGG(CHECKSUM(id, v, vf, vt)) FROM dbo.t_history)
                <> CONVERT(int, (SELECT value FROM sys.extended_properties
                                  WHERE class = 0 AND name = N'history1177'))
             THROW 50000, 'a history row moved', 1;",
    );
    ok(&d.run(&["verify", "--db", own.connection()]));
    let o = d.run(&["plan", "--db", own.connection()]);
    ok(&o);
    assert!(stdout(&o).contains("No changes"), "{}", stdout(&o));
    // A row written now gets the default, and its old version the history.
    on_server(
        own.connection(),
        "INSERT dbo.t (id, v) VALUES (3, 3);
         UPDATE dbo.t SET v = 4 WHERE id = 3;
         IF (SELECT note FROM dbo.t WHERE id = 3) <> 5
             OR (SELECT note FROM dbo.t_history WHERE id = 3) <> 5
             THROW 50000, 'the default did not apply', 1;",
    );
    // Stale: a second nullable column, planned, and then the pair changed
    // out of band before the saved plan is applied. Refused before any DDL.
    let path = d.dir.join("schema/dbo.t.yml");
    let now = std::fs::read_to_string(&path).unwrap();
    let again = now.replacen("  vf:\n", "  later:\n    type: int\n  vf:\n", 1);
    assert_ne!(again, now, "{now}");
    std::fs::write(&path, again).unwrap();
    ok(&d.run(&["plan"]));
    d.commit();
    let stale = plan("stale.json");
    on_server(
        own.connection(),
        "ALTER TABLE dbo.t SET (SYSTEM_VERSIONING = ON (HISTORY_RETENTION_PERIOD = 1 YEAR));",
    );
    let refused = apply(&stale);
    assert_ne!(code(&refused), 0, "{}", stdout(&refused));
    assert!(
        stderr(&refused).contains("no longer the database this plan was computed against"),
        "{}",
        stderr(&refused)
    );
    on_server(
        own.connection(),
        "IF COL_LENGTH('dbo.t', 'later') IS NOT NULL THROW 50000, 'DDL ran', 1;",
    );
}

/// Every file under `dir`, at any depth.
fn walk(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            out.extend(walk(&path));
        } else {
            out.push(path);
        }
    }
    out
}

/// A computed column dropped together with the function it calls, alone or
/// with its table: the function's drop runs after the column's or the
/// table's, which the engine requires (3729 while the column stands), and the
/// plan applies (#1174 review).
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn a_computed_column_and_the_function_it_calls_drop_together() {
    let server = std::env::var("PBPS_TEST_DB").expect("PBPS_TEST_DB is not set");
    let own = OwnDatabase::new(&server, "computed1174_fn");
    // `plus_one` is schema-bound to `base_one`, which therefore cannot be
    // dropped while it stands: the two leave in that order, after the
    // computed columns.
    on_server(
        own.connection(),
        "CREATE FUNCTION dbo.base_one (@x int) RETURNS int WITH SCHEMABINDING AS BEGIN RETURN @x END;",
    );
    on_server(
        own.connection(),
        "CREATE FUNCTION dbo.plus_one (@x int) RETURNS int WITH SCHEMABINDING AS BEGIN RETURN dbo.base_one(@x) + 1 END;",
    );
    on_server(
        own.connection(),
        "CREATE TABLE dbo.t (id int NOT NULL CONSTRAINT pk_t PRIMARY KEY, a int NULL,
             called AS (dbo.plus_one(a)));
         CREATE TABLE dbo.u (id int NOT NULL CONSTRAINT pk_u PRIMARY KEY, a int NULL,
             called AS (dbo.plus_one(a)));",
    );
    let ok = |o: &Output| assert_eq!(code(o), 0, "{}{}", stdout(o), stderr(o));
    let d = Demo::new("computed1174-fn");
    ok(&d.run(&["pull", "--db", own.connection()]));
    d.commit();
    ok(&d.run(&["baseline", "--db", own.connection(), "--reason", "adopt"]));
    let path = d.dir.join("schema/dbo.t.yml");
    let pulled = std::fs::read_to_string(&path).unwrap();
    let start = pulled.find("\ncomputed:\n").expect(&pulled);
    let end = pulled[start + 1..]
        .find("\n\n")
        .map_or(pulled.len(), |e| start + 1 + e);
    std::fs::write(&path, format!("{}{}", &pulled[..start], &pulled[end..])).unwrap();
    let mut removed = Vec::new();
    let mut seen = Vec::new();
    for entry in walk(&d.dir.join("schema")) {
        let text = std::fs::read_to_string(&entry).unwrap();
        seen.push(entry.display().to_string());
        if (text.contains("plus_one") || text.contains("base_one")) && !text.contains("table: ") {
            std::fs::remove_file(&entry).unwrap();
            removed.push(entry);
        }
    }
    assert_eq!(
        removed.len(),
        2,
        "the functions' declarations among {seen:?}"
    );
    std::fs::remove_file(d.dir.join("schema/dbo.u.yml")).unwrap();
    ok(&d.run(&["drop-table", "dbo.u", "--reason", "goes with its function"]));
    // The standalone plan has no catalog edge for this pair and keeps the
    // differ's order; the connected plan below moves the function after the
    // column (DEC-1431.1). The final check leaves that release out on a
    // standalone route, so it must not refuse this plan.
    let offline = d.dir.join("offline.sql");
    ok(&d.run(&["plan", "--sql", offline.to_str().unwrap()]));
    let offline = std::fs::read_to_string(offline).unwrap();
    let function = offline
        .find("DROP FUNCTION")
        .expect("offline function drop");
    let column = offline
        .find("DROP COLUMN [called]")
        .expect("offline column drop");
    assert!(function < column, "{offline}");
    d.commit();
    let plan = d.dir.join("plan.json");
    let sql = d.dir.join("plan.sql");
    ok(&d.run(&[
        "plan",
        "--db",
        own.connection(),
        "--out",
        plan.to_str().unwrap(),
        "--sql",
        sql.to_str().unwrap(),
    ]));
    let script = std::fs::read_to_string(&sql).unwrap();
    let at = |needle: &str| {
        script
            .find(needle)
            .unwrap_or_else(|| panic!("`{needle}` missing from:\n{script}"))
    };
    assert!(at("DROP COLUMN [called]") < at("DROP FUNCTION"), "{script}");
    assert!(at("DROP TABLE [dbo].[u]") < at("DROP FUNCTION"), "{script}");
    assert!(
        at("DROP FUNCTION [dbo].[plus_one]") < at("DROP FUNCTION [dbo].[base_one]"),
        "{script}"
    );
    ok(&d.run(&[
        "apply",
        "--db",
        own.connection(),
        "--plan",
        plan.to_str().unwrap(),
        "--checksum",
        &plan_checksum(&plan),
        "--allow",
        "destructive",
    ]));
    let o = d.run(&["plan", "--db", own.connection()]);
    ok(&o);
    assert!(stdout(&o).contains("No changes"), "{}", stdout(&o));
}

/// #1625: a foreign key to a declared history under a case variant of its
/// name passes the offline check, which compares names as written, and is
/// refused at `plan --db` on a case-insensitive database, naming both
/// spellings: there the engine refuses its `ADD FOREIGN KEY` (13565) after
/// the statements before it. On a case-sensitive database the variant is
/// another table, which a key may reference, and the plan is not refused.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn a_key_to_a_case_variant_of_a_history_is_refused_under_the_collation() {
    let server = std::env::var("PBPS_TEST_DB").expect("PBPS_TEST_DB is not set");
    let declare = |slug: &str| {
        let d = Demo::new(slug);
        std::fs::write(
            d.dir.join("schema/dbo.t.yml"),
            "table: dbo.t\ncolumns:\n  id: {type: int, nullable: false}\n  \
             vf: {type: datetime2(7), nullable: false}\n  \
             vt: {type: datetime2(7), nullable: false}\n\nprimary_key: [id]\n\n\
             system_time:\n  period: [vf, vt]\n  versioning:\n    history: dbo.T_History\n",
        )
        .unwrap();
        std::fs::write(
            d.dir.join("schema/dbo.child.yml"),
            "table: dbo.child\ncolumns:\n  id: {type: int, nullable: false}\n  t_id: {type: int}\n\
             primary_key: [id]\nforeign_keys:\n  fk_child_history:\n    columns: [t_id]\n    \
             references: dbo.t_history(id)\n",
        )
        .unwrap();
        let o = d.run(&["plan"]);
        assert_eq!(code(&o), 0, "offline: {}{}", stdout(&o), stderr(&o));
        d.commit();
        d
    };

    let insensitive = OwnDatabase::collated(&server, "history1625_ci", "Latin1_General_100_CI_AS");
    let d = declare("history1625-ci");
    let refused = |args: &[&str]| {
        let o = d.run(args);
        assert_ne!(code(&o), 0, "{args:?}: {}", stdout(&o));
        let e = stderr(&o);
        for said in [
            "foreign key the engine refuses (13565)",
            "`fk_child_history` on `dbo.child` references `dbo.t_history`",
            "the history table of `dbo.t`",
            "(declared as `dbo.T_History`",
        ] {
            assert!(e.contains(said), "{args:?}: {said}: {e}");
        }
    };
    // Into the empty database, and then into it adopted as it stands.
    refused(&["bootstrap", "--db", insensitive.connection()]);
    let o = d.run(&[
        "baseline",
        "--db",
        insensitive.connection(),
        "--reason",
        "adopt",
    ]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    refused(&["plan", "--db", insensitive.connection()]);

    // Negative: under a case-sensitive collation `dbo.t_history` is a table
    // of its own, here one the key can reference.
    let sensitive = OwnDatabase::collated(&server, "history1625_cs", "Latin1_General_100_CS_AS");
    on_server(
        sensitive.connection(),
        "CREATE TABLE dbo.t_history (id int NOT NULL CONSTRAINT pk_th PRIMARY KEY);",
    );
    let d = declare("history1625-cs");
    let o = d.run(&[
        "baseline",
        "--db",
        sensitive.connection(),
        "--reason",
        "adopt",
    ]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    let o = d.run(&["plan", "--db", sensitive.connection()]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    assert!(!stderr(&o).contains("13565"), "{}", stderr(&o));
}

/// #1684: `bootstrap --sql --db` writes its script only as the build's last
/// step, once every refusal has passed (one after the build is pinned in
/// `flow_pg`'s definer test). Written first, it replaced the file with a script the same
/// command then refused. #1625's refusal before the lock, and two roles the
/// collation reads as one name under it (DECISIONS 123), each stop the
/// command, and an existing file keeps what it held; the same command over a
/// valid declaration writes it.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn a_refused_bootstrap_leaves_its_sql_file_as_it_was() {
    let server = std::env::var("PBPS_TEST_DB").expect("PBPS_TEST_DB is not set");
    let own = OwnDatabase::collated(&server, "bootstrap1684_ci", "Latin1_General_100_CI_AS");
    let d = Demo::new("bootstrap1684");
    std::fs::write(
        d.dir.join("schema/dbo.t.yml"),
        "table: dbo.t\ncolumns:\n  id: {type: int, nullable: false}\n  \
         vf: {type: datetime2(7), nullable: false}\n  \
         vt: {type: datetime2(7), nullable: false}\n\nprimary_key: [id]\n\n\
         system_time:\n  period: [vf, vt]\n  versioning:\n    history: dbo.T_History\n",
    )
    .unwrap();
    let child = d.dir.join("schema/dbo.child.yml");
    std::fs::write(
        &child,
        "table: dbo.child\ncolumns:\n  id: {type: int, nullable: false}\n  t_id: {type: int}\n\
         primary_key: [id]\nforeign_keys:\n  fk_child_history:\n    columns: [t_id]\n    \
         references: dbo.t_history(id)\n",
    )
    .unwrap();
    // Two roles the collation reads as one name, refused under the lock, after
    // the key's refusal before it.
    let roles = d.dir.join("schema").join("roles");
    std::fs::create_dir_all(&roles).unwrap();
    // Distinct filenames keep both on a case-insensitive filesystem.
    let pair = [("first.yml", "Reader"), ("second.yml", "reader")];
    for (file, role) in pair {
        std::fs::write(
            roles.join(file),
            format!("role: {role}\ngrants:\n  dbo.t: [select]\n"),
        )
        .unwrap();
    }
    let o = d.run(&["plan"]);
    assert_eq!(code(&o), 0, "offline: {}{}", stdout(&o), stderr(&o));
    d.commit();

    let sql = d.dir.join("bootstrap.sql");
    let before = "-- the script from an earlier run\n";
    std::fs::write(&sql, before).unwrap();
    let bootstrap = || {
        d.run(&[
            "bootstrap",
            "--sql",
            sql.to_str().unwrap(),
            "--db",
            own.connection(),
        ])
    };
    let o = bootstrap();
    assert_ne!(code(&o), 0, "{}", stdout(&o));
    assert!(
        stderr(&o).contains("foreign key the engine refuses (13565)"),
        "{}",
        stderr(&o)
    );
    assert!(!stdout(&o).contains("wrote"), "{}", stdout(&o));
    assert_eq!(std::fs::read_to_string(&sql).unwrap(), before);

    // Without the key, the roles' refusal under the lock: one name to this
    // database.
    std::fs::remove_file(&child).unwrap();
    d.commit();
    let o = bootstrap();
    assert_ne!(code(&o), 0, "{}", stdout(&o));
    assert!(
        stderr(&o)
            .contains("two declared roles are one name to this database: `Reader` and `reader`"),
        "{}",
        stderr(&o)
    );
    assert!(!stdout(&o).contains("wrote"), "{}", stdout(&o));
    assert_eq!(std::fs::read_to_string(&sql).unwrap(), before);

    // Negative: without either, nothing refuses, and the script is written;
    // the database was left empty by the refused runs.
    // Bootstrap reads the declarations as they stand, so neither the key's
    // table nor the roles need a recorded drop.
    for (file, _) in pair {
        std::fs::remove_file(roles.join(file)).unwrap();
    }
    d.commit();
    let o = bootstrap();
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    let script = std::fs::read_to_string(&sql).unwrap();
    assert!(script.contains("CREATE TABLE"), "{script}");
    assert!(!script.contains("dbo.child"), "{script}");
}

/// A connected plan orders a SQL Server computed column's function drops by
/// the catalog's own edges (#1431, DEC-1431.1). A dropped table's computed
/// columns call the schema-bound `dbo.g` over `dbo.lookup`, and `x.f`; a
/// schema-bound `dbo.f`, of `x.f`'s leaf name, reads the table. Dropping all
/// five runs `dbo.f`, the table, the two functions it released, then the
/// table `dbo.g` is bound to: the order only the edges know (#1423 round 8,
/// #1432).
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn computed_function_drops_follow_the_catalogs_edges() {
    let server = std::env::var("PBPS_TEST_DB").expect("PBPS_TEST_DB is not set");
    let own = OwnDatabase::new(&server, "edges1431");
    for sql in [
        "CREATE SCHEMA x;",
        "CREATE TABLE dbo.lookup (id int NOT NULL CONSTRAINT pk_lookup PRIMARY KEY);",
        "CREATE FUNCTION dbo.g (@x int) RETURNS int WITH SCHEMABINDING AS \
         BEGIN RETURN @x + (SELECT COUNT(*) FROM dbo.lookup) END;",
        "CREATE FUNCTION x.f (@x int) RETURNS int AS BEGIN RETURN @x * 3 END;",
        "CREATE TABLE dbo.u (id int NOT NULL CONSTRAINT pk_u PRIMARY KEY, a int NULL,
             c1 AS (dbo.g(a)), c2 AS (x.f(a)));",
        "CREATE FUNCTION dbo.f (@x int) RETURNS int WITH SCHEMABINDING AS \
         BEGIN RETURN @x + (SELECT COUNT(*) FROM dbo.u) END;",
    ] {
        on_server(own.connection(), sql);
    }
    let ok = |o: &Output| assert_eq!(code(o), 0, "{}{}", stdout(o), stderr(o));
    let d = Demo::new("edges1431");
    ok(&d.run(&["pull", "--db", own.connection()]));
    d.commit();
    ok(&d.run(&["baseline", "--db", own.connection(), "--reason", "adopt"]));
    // One table per revision, as a drop's intent names a table already gone
    // from the declarations; the connected plan spans both.
    for table in ["dbo.u", "dbo.lookup"] {
        if table == "dbo.lookup" {
            for entry in walk(&d.dir.join("schema")) {
                std::fs::remove_file(entry).unwrap();
            }
        } else {
            std::fs::remove_file(d.dir.join(format!("schema/{table}.yml"))).unwrap();
        }
        ok(&d.run(&["drop-table", table, "--reason", "gone"]));
        ok(&d.run(&["plan"]));
        d.commit();
    }
    let plan = d.dir.join("plan.json");
    let sql = d.dir.join("plan.sql");
    ok(&d.run(&[
        "plan",
        "--db",
        own.connection(),
        "--out",
        plan.to_str().unwrap(),
        "--sql",
        sql.to_str().unwrap(),
    ]));
    let script = std::fs::read_to_string(&sql).unwrap();
    let at = |needle: &str| {
        script
            .find(needle)
            .unwrap_or_else(|| panic!("`{needle}` missing from:\n{script}"))
    };
    assert!(
        at("DROP FUNCTION [dbo].[f]") < at("DROP TABLE [dbo].[u]"),
        "{script}"
    );
    assert!(
        at("DROP TABLE [dbo].[u]") < at("DROP FUNCTION [x].[f]"),
        "{script}"
    );
    assert!(
        at("DROP TABLE [dbo].[u]") < at("DROP FUNCTION [dbo].[g]"),
        "{script}"
    );
    assert!(
        at("DROP FUNCTION [dbo].[g]") < at("DROP TABLE [dbo].[lookup]"),
        "{script}"
    );
    ok(&d.run(&[
        "apply",
        "--db",
        own.connection(),
        "--plan",
        plan.to_str().unwrap(),
        "--checksum",
        &plan_checksum(&plan),
        "--allow",
        "destructive",
    ]));
}

/// #2329: a `WITH SCHEMABINDING` view is managed. `pull` writes `schemabinding:
/// true` and keeps the query apart from the header, `plan` is empty against
/// the database it came from, and turning the option off is an in-place
/// alter that leaves the view's grant standing. A view with an option the
/// model cannot hold (`VIEW_METADATA`) and an encrypted one stay unmanaged and
/// are named.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn a_schema_bound_view_round_trips_through_pull_plan_and_apply() {
    let server = std::env::var("PBPS_TEST_DB").expect("PBPS_TEST_DB is not set");
    let own = OwnDatabase::new(&server, "bound2329");
    for sql in [
        "CREATE TABLE dbo.t (id int NOT NULL CONSTRAINT pk_t PRIMARY KEY, a varchar(10) NOT NULL, b int NULL);",
        "CREATE VIEW dbo.v WITH SCHEMABINDING AS SELECT id, a FROM dbo.t;",
        "CREATE VIEW dbo.v_plain AS SELECT id FROM dbo.t;",
        "CREATE VIEW dbo.v_meta WITH SCHEMABINDING, VIEW_METADATA AS SELECT id FROM dbo.t;",
        "CREATE VIEW dbo.v_enc WITH ENCRYPTION AS SELECT id FROM dbo.t;",
        "CREATE ROLE r_reader;",
        "GRANT SELECT ON dbo.v TO r_reader;",
    ] {
        on_server(own.connection(), sql);
    }
    let ok = |o: &Output| assert_eq!(code(o), 0, "{}{}", stdout(o), stderr(o));
    let d = Demo::new("bound2329");
    let pulled = d.run(&["pull", "--db", own.connection()]);
    ok(&pulled);
    d.commit();
    let view_file = walk(&d.dir.join("schema"))
        .into_iter()
        .find(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("dbo.v.") && !n.starts_with("dbo.v_"))
        })
        .expect("the bound view's declaration");
    let declared = std::fs::read_to_string(&view_file).unwrap();
    assert!(declared.contains("schemabinding: true"), "{declared}");
    assert!(!declared.contains("WITH SCHEMABINDING"), "{declared}");
    // What stays unmanaged is named, with the reason that is its own.
    let note = stderr(&pulled);
    assert!(
        note.contains("v_meta") && note.contains("VIEW_METADATA"),
        "{note}"
    );
    assert!(
        note.contains("v_enc") && note.contains("ENCRYPTION"),
        "{note}"
    );
    assert!(
        !note.contains("dbo.v —"),
        "the bound view is managed: {note}"
    );
    ok(&d.run(&["baseline", "--db", own.connection(), "--reason", "adopt"]));

    // Against the database it came from the plan has nothing to say.
    let empty = d.dir.join("empty.json");
    ok(&d.run(&[
        "plan",
        "--db",
        own.connection(),
        "--out",
        empty.to_str().unwrap(),
    ]));
    assert_eq!(changes_in(&empty), 0);

    // Turning the option off restates the view in place, with its grant.
    std::fs::write(&view_file, declared.replace("schemabinding: true\n", "")).unwrap();
    ok(&d.run(&["plan"]));
    d.commit();
    let plan = d.dir.join("plan.json");
    let sql = d.dir.join("plan.sql");
    ok(&d.run(&[
        "plan",
        "--db",
        own.connection(),
        "--out",
        plan.to_str().unwrap(),
        "--sql",
        sql.to_str().unwrap(),
    ]));
    let script = std::fs::read_to_string(&sql).unwrap();
    assert!(
        script.contains("CREATE OR ALTER VIEW [dbo].[v]\nAS"),
        "{script}"
    );
    assert!(!script.contains("DROP VIEW"), "{script}");
    ok(&d.run(&[
        "apply",
        "--db",
        own.connection(),
        "--plan",
        plan.to_str().unwrap(),
        "--checksum",
        &plan_checksum(&plan),
    ]));
    assert_eq!(
        text_on_server(
            own.connection(),
            "SELECT CONVERT(varchar(1), is_schema_bound) FROM sys.sql_modules \
             WHERE object_id = OBJECT_ID(N'dbo.v')"
        ),
        "0"
    );
    assert_eq!(
        text_on_server(
            own.connection(),
            "SELECT permission_name FROM sys.database_permissions \
             WHERE major_id = OBJECT_ID(N'dbo.v') AND state = 'G'"
        ),
        "SELECT"
    );
    let again = d.dir.join("again.json");
    ok(&d.run(&[
        "plan",
        "--db",
        own.connection(),
        "--out",
        again.to_str().unwrap(),
    ]));
    assert_eq!(changes_in(&again), 0);
}

/// #2329: a retype of a column a schema-bound view reads brackets the view's
/// drop and recreate around the change, which the engine would otherwise
/// refuse (5074 behind 4922). The option and the view's grant survive the
/// rebuild, and the next plan is empty. A view over a column the change does
/// not touch, and one that is not bound, are left standing.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn a_schema_bound_view_is_rebuilt_around_a_column_change() {
    let server = std::env::var("PBPS_TEST_DB").expect("PBPS_TEST_DB is not set");
    let own = OwnDatabase::new(&server, "rebuilt2329");
    for sql in [
        "CREATE TABLE dbo.t (id int NOT NULL CONSTRAINT pk_t PRIMARY KEY, a varchar(10) NOT NULL, b int NULL);",
        "CREATE VIEW dbo.v WITH SCHEMABINDING AS SELECT id, a FROM dbo.t;",
        "CREATE VIEW dbo.v_b WITH SCHEMABINDING AS SELECT id, b FROM dbo.t;",
        "CREATE VIEW dbo.v_plain AS SELECT id, a FROM dbo.t;",
        "CREATE ROLE r_reader;",
        "GRANT SELECT ON dbo.v TO r_reader;",
    ] {
        on_server(own.connection(), sql);
    }
    let ok = |o: &Output| assert_eq!(code(o), 0, "{}{}", stdout(o), stderr(o));
    let d = Demo::new("rebuilt2329");
    ok(&d.run(&["pull", "--db", own.connection()]));
    d.commit();
    ok(&d.run(&["baseline", "--db", own.connection(), "--reason", "adopt"]));
    let table = d.dir.join("schema/dbo.t.yml");
    let text = std::fs::read_to_string(&table).unwrap();
    let wider = text.replacen("varchar(10)", "varchar(20)", 1);
    assert_ne!(wider, text, "{text}");
    std::fs::write(&table, wider).unwrap();
    ok(&d.run(&["plan"]));
    d.commit();
    let plan = d.dir.join("plan.json");
    let sql = d.dir.join("plan.sql");
    ok(&d.run(&[
        "plan",
        "--db",
        own.connection(),
        "--out",
        plan.to_str().unwrap(),
        "--sql",
        sql.to_str().unwrap(),
    ]));
    let script = std::fs::read_to_string(&sql).unwrap();
    let at = |needle: &str| {
        script
            .find(needle)
            .unwrap_or_else(|| panic!("`{needle}` missing from:\n{script}"))
    };
    assert!(
        at("DROP VIEW [dbo].[v];") < at("ALTER COLUMN [a]"),
        "{script}"
    );
    assert!(
        at("ALTER COLUMN [a]") < at("CREATE OR ALTER VIEW [dbo].[v]\nWITH SCHEMABINDING"),
        "{script}"
    );
    // `v_b` reads a column the change leaves alone, and `v_plain` is not
    // bound: the engine allows the change beside either.
    assert!(
        !script.contains("[v_b]") && !script.contains("[v_plain]"),
        "{script}"
    );
    ok(&d.run(&[
        "apply",
        "--db",
        own.connection(),
        "--plan",
        plan.to_str().unwrap(),
        "--checksum",
        &plan_checksum(&plan),
        "--allow",
        "destructive",
    ]));
    assert_eq!(
        text_on_server(
            own.connection(),
            "SELECT CONVERT(varchar(1), is_schema_bound) FROM sys.sql_modules \
             WHERE object_id = OBJECT_ID(N'dbo.v')"
        ),
        "1"
    );
    assert_eq!(
        text_on_server(
            own.connection(),
            "SELECT permission_name FROM sys.database_permissions \
             WHERE major_id = OBJECT_ID(N'dbo.v') AND state = 'G'"
        ),
        "SELECT"
    );
    let again = d.dir.join("again.json");
    ok(&d.run(&[
        "plan",
        "--db",
        own.connection(),
        "--out",
        again.to_str().unwrap(),
    ]));
    assert_eq!(changes_in(&again), 0);
}

/// #2329: `DROP VIEW` takes the view's `INSTEAD OF` triggers with it, so the
/// rebuild around a column change puts the declared trigger back: it stands
/// after the apply, fires, and the view's grant survives. A trigger on a view
/// the change leaves standing is not in the script.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn a_trigger_on_a_rebuilt_schema_bound_view_comes_back() {
    let server = std::env::var("PBPS_TEST_DB").expect("PBPS_TEST_DB is not set");
    let own = OwnDatabase::new(&server, "trigger2329");
    for sql in [
        "CREATE TABLE dbo.t (id int NOT NULL CONSTRAINT pk_t PRIMARY KEY, a varchar(10) NOT NULL, b int NULL);",
        "CREATE VIEW dbo.v WITH SCHEMABINDING AS SELECT id, a FROM dbo.t;",
        "CREATE VIEW dbo.v_b WITH SCHEMABINDING AS SELECT id, b FROM dbo.t;",
        "CREATE TRIGGER dbo.trg_v ON dbo.v INSTEAD OF INSERT AS INSERT INTO dbo.t (id, a) SELECT id, a FROM inserted;",
        "CREATE TRIGGER dbo.trg_v_b ON dbo.v_b INSTEAD OF INSERT AS INSERT INTO dbo.t (id, a, b) SELECT id, 'b', b FROM inserted;",
        "CREATE ROLE r_reader;",
        "GRANT SELECT ON dbo.v TO r_reader;",
    ] {
        on_server(own.connection(), sql);
    }
    let ok = |o: &Output| assert_eq!(code(o), 0, "{}{}", stdout(o), stderr(o));
    let d = Demo::new("trigger2329");
    ok(&d.run(&["pull", "--db", own.connection()]));
    d.commit();
    ok(&d.run(&["baseline", "--db", own.connection(), "--reason", "adopt"]));
    let table = d.dir.join("schema/dbo.t.yml");
    let text = std::fs::read_to_string(&table).unwrap();
    let wider = text.replacen("varchar(10)", "varchar(20)", 1);
    assert_ne!(wider, text, "{text}");
    std::fs::write(&table, wider).unwrap();
    ok(&d.run(&["plan"]));
    d.commit();
    let plan = d.dir.join("plan.json");
    let sql = d.dir.join("plan.sql");
    ok(&d.run(&[
        "plan",
        "--db",
        own.connection(),
        "--out",
        plan.to_str().unwrap(),
        "--sql",
        sql.to_str().unwrap(),
    ]));
    let script = std::fs::read_to_string(&sql).unwrap();
    let at = |needle: &str| {
        script
            .find(needle)
            .unwrap_or_else(|| panic!("`{needle}` missing from:\n{script}"))
    };
    assert!(
        at("DROP TRIGGER [dbo].[trg_v];") < at("DROP VIEW [dbo].[v];"),
        "{script}"
    );
    assert!(
        at("CREATE OR ALTER VIEW [dbo].[v]") < at("CREATE OR ALTER TRIGGER [dbo].[trg_v]"),
        "{script}"
    );
    assert!(
        !script.contains("trg_v_b") && !script.contains("[v_b]"),
        "{script}"
    );
    ok(&d.run(&[
        "apply",
        "--db",
        own.connection(),
        "--plan",
        plan.to_str().unwrap(),
        "--checksum",
        &plan_checksum(&plan),
        "--allow",
        "destructive",
    ]));
    assert_eq!(
        text_on_server(
            own.connection(),
            "SELECT name FROM sys.triggers WHERE parent_id = OBJECT_ID(N'dbo.v')"
        ),
        "trg_v"
    );
    on_server(
        own.connection(),
        "INSERT INTO dbo.v (id, a) VALUES (1, 'fires');",
    );
    assert_eq!(
        text_on_server(own.connection(), "SELECT a FROM dbo.t WHERE id = 1"),
        "fires"
    );
    assert_eq!(
        text_on_server(
            own.connection(),
            "SELECT permission_name FROM sys.database_permissions \
             WHERE major_id = OBJECT_ID(N'dbo.v') AND state = 'G'"
        ),
        "SELECT"
    );
    let again = d.dir.join("again.json");
    ok(&d.run(&[
        "plan",
        "--db",
        own.connection(),
        "--out",
        again.to_str().unwrap(),
    ]));
    assert_eq!(changes_in(&again), 0);
}

/// #2329: an indexed view round trips with its indexes. `pull` writes them and
/// the clustered one, `plan` is empty, an edit to one index restates the view
/// and every index (`CREATE OR ALTER VIEW` drops them all), and a retype of a
/// column the view reads brackets the whole view, indexes included. A view with
/// an index the model cannot hold stays unmanaged and is named. The
/// connection's own session options are enough to write to a table under an
/// indexed view.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn an_indexed_view_round_trips_and_is_restated_with_its_indexes() {
    let server = std::env::var("PBPS_TEST_DB").expect("PBPS_TEST_DB is not set");
    let own = OwnDatabase::new(&server, "indexed2329");
    for sql in [
        "CREATE TABLE dbo.t (id int NOT NULL CONSTRAINT pk_t PRIMARY KEY, a varchar(10) NOT NULL, b int NULL);",
        "CREATE VIEW dbo.v WITH SCHEMABINDING AS SELECT id, a, b FROM dbo.t;",
        "CREATE UNIQUE CLUSTERED INDEX ux_v ON dbo.v (id);",
        "CREATE INDEX ix_v_a ON dbo.v (a DESC) INCLUDE (b);",
        "CREATE VIEW dbo.v_off WITH SCHEMABINDING AS SELECT id FROM dbo.t;",
        "CREATE UNIQUE CLUSTERED INDEX ux_off ON dbo.v_off (id);",
        "CREATE INDEX ix_off ON dbo.v_off (id DESC);",
        "ALTER INDEX ix_off ON dbo.v_off DISABLE;",
        // A write under an indexed view needs the session's SET options right
        // (1934): the connection pbps writes rows through is this one.
        "INSERT INTO dbo.t (id, a, b) VALUES (1, 'x', 2);",
    ] {
        on_server(own.connection(), sql);
    }
    let ok = |o: &Output| assert_eq!(code(o), 0, "{}{}", stdout(o), stderr(o));
    let d = Demo::new("indexed2329");
    let pulled = d.run(&["pull", "--db", own.connection()]);
    ok(&pulled);
    d.commit();
    let view_file = walk(&d.dir.join("schema"))
        .into_iter()
        .find(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("dbo.v.") && !n.starts_with("dbo.v_"))
        })
        .expect("the indexed view's declaration");
    let declared = std::fs::read_to_string(&view_file).unwrap();
    assert!(declared.contains("clustered: ux_v"), "{declared}");
    assert!(
        declared.contains("ix_v_a") && declared.contains("a desc"),
        "{declared}"
    );
    let note = stderr(&pulled);
    assert!(
        note.contains("v_off") && note.contains("`ix_off`") && note.contains("disabled"),
        "{note}"
    );
    ok(&d.run(&["baseline", "--db", own.connection(), "--reason", "adopt"]));
    let empty = d.dir.join("empty.json");
    ok(&d.run(&[
        "plan",
        "--db",
        own.connection(),
        "--out",
        empty.to_str().unwrap(),
    ]));
    assert_eq!(changes_in(&empty), 0);

    // One index edited: the view is restated, and so is every index on it.
    std::fs::write(&view_file, declared.replace("    include: [b]\n", "")).unwrap();
    ok(&d.run(&["plan"]));
    d.commit();
    let plan = d.dir.join("plan.json");
    let sql = d.dir.join("plan.sql");
    let plan_to = |out: &std::path::Path| {
        ok(&d.run(&[
            "plan",
            "--db",
            own.connection(),
            "--out",
            plan.to_str().unwrap(),
            "--sql",
            out.to_str().unwrap(),
        ]))
    };
    plan_to(&sql);
    let script = std::fs::read_to_string(&sql).unwrap();
    let at = |needle: &str| {
        script
            .find(needle)
            .unwrap_or_else(|| panic!("`{needle}` missing from:\n{script}"))
    };
    assert!(!script.contains("DROP VIEW"), "{script}");
    assert!(
        at("CREATE OR ALTER VIEW [dbo].[v]") < at("CREATE UNIQUE CLUSTERED INDEX [ux_v]")
            && at("CREATE UNIQUE CLUSTERED INDEX [ux_v]") < at("CREATE INDEX [ix_v_a]"),
        "{script}"
    );
    let apply = |plan: &std::path::Path| {
        ok(&d.run(&[
            "apply",
            "--db",
            own.connection(),
            "--plan",
            plan.to_str().unwrap(),
            "--checksum",
            &plan_checksum(plan),
            "--allow",
            "destructive",
        ]))
    };
    apply(&plan);
    let indexes = |view: &str| {
        text_on_server(
            own.connection(),
            &format!(
                "SELECT STRING_AGG(name + ':' + CONVERT(varchar(2), type), ',') \
                 WITHIN GROUP (ORDER BY name) FROM sys.indexes \
                 WHERE object_id = OBJECT_ID(N'dbo.{view}')"
            ),
        )
    };
    let included = |view: &str| {
        text_on_server(
            own.connection(),
            &format!(
                "SELECT CONVERT(varchar(3), COUNT(*)) FROM sys.index_columns \
                 WHERE object_id = OBJECT_ID(N'dbo.{view}') AND is_included_column = 1"
            ),
        )
    };
    // The edit took the INCLUDE column off the nonclustered index.
    assert_eq!(included("v"), "0");
    assert_eq!(indexes("v"), "ix_v_a:2,ux_v:1");

    // A column the view reads grows: the view goes, indexes with it, and comes
    // back with all of them.
    let table = d.dir.join("schema/dbo.t.yml");
    let text = std::fs::read_to_string(&table).unwrap();
    let wider = text.replacen("varchar(10)", "varchar(20)", 1);
    assert_ne!(wider, text, "{text}");
    std::fs::write(&table, wider).unwrap();
    ok(&d.run(&["plan"]));
    d.commit();
    plan_to(&sql);
    let script = std::fs::read_to_string(&sql).unwrap();
    assert!(
        script.find("DROP VIEW [dbo].[v];").unwrap() < script.find("ALTER COLUMN [a]").unwrap(),
        "{script}"
    );
    assert!(
        script.find("ALTER COLUMN [a]").unwrap()
            < script.find("CREATE UNIQUE CLUSTERED INDEX [ux_v]").unwrap(),
        "{script}"
    );
    apply(&plan);
    assert_eq!(indexes("v"), "ix_v_a:2,ux_v:1");
    let again = d.dir.join("again.json");
    ok(&d.run(&[
        "plan",
        "--db",
        own.connection(),
        "--out",
        again.to_str().unwrap(),
    ]));
    assert_eq!(changes_in(&again), 0);
}

/// How many steps the saved plan at `path` holds; none when the command wrote
/// no file because there was nothing to do.
fn changes_in(path: &std::path::Path) -> usize {
    std::fs::read_to_string(path).map_or(0, |raw| {
        serde_json::from_str::<pbps_model::SavedPlan>(&raw)
            .unwrap()
            .changes
            .changes
            .len()
    })
}

/// #1461: the drops the computed edges order keep that order when a name only
/// the catalog holds makes the search reorder the renames (DEC-1366.1). A
/// default adopted as `s1.c` on `s1.old` holds the name `s1.a` is renamed to,
/// until `s1.old` moves to `s2`; in the same plan `dbo.u`, whose computed
/// column calls the schema-bound `dbo.g` over `dbo.lookup`, is dropped with
/// both. `dbo.g` still drops between the two tables, and the plan applies.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn computed_function_drops_keep_their_place_when_the_renames_are_searched() {
    let server = std::env::var("PBPS_TEST_DB").expect("PBPS_TEST_DB is not set");
    let own = OwnDatabase::new(&server, "edges1461");
    for sql in [
        "CREATE SCHEMA s1;",
        "CREATE SCHEMA s2;",
        "CREATE TABLE s1.old (id int NOT NULL CONSTRAINT pk_old PRIMARY KEY,
             x int NULL CONSTRAINT DF_pbps_old_x DEFAULT 0);",
        "CREATE TABLE s1.a (id int NOT NULL CONSTRAINT pk_a PRIMARY KEY);",
        "CREATE TABLE dbo.lookup (id int NOT NULL CONSTRAINT pk_lookup PRIMARY KEY);",
        "CREATE FUNCTION dbo.g (@x int) RETURNS int WITH SCHEMABINDING AS \
         BEGIN RETURN @x + (SELECT COUNT(*) FROM dbo.lookup) END;",
        "CREATE TABLE dbo.u (id int NOT NULL CONSTRAINT pk_u PRIMARY KEY, a int NULL,
             c1 AS (dbo.g(a)));",
    ] {
        on_server(
            own.connection(),
            &format!("EXEC(N'{}');", sql.replace('\'', "''")),
        );
    }
    let ok = |o: &Output| assert_eq!(code(o), 0, "{}{}", stdout(o), stderr(o));
    let d = Demo::new("edges1461");
    ok(&d.run(&["pull", "--db", own.connection()]));
    d.commit();
    ok(&d.run(&["baseline", "--db", own.connection(), "--reason", "adopt"]));
    // In the catalog only: the default adopted under a hand-chosen name.
    on_server(
        own.connection(),
        "EXEC sp_rename N's1.DF_pbps_old_x', N'c', N'OBJECT';",
    );
    let schema = d.dir.join("schema");
    // One table per revision, as a drop's intent names a table already gone
    // from the declarations; the connected plan spans them all.
    std::fs::remove_file(schema.join("dbo.u.yml")).unwrap();
    ok(&d.run(&["drop-table", "dbo.u", "--reason", "gone"]));
    ok(&d.run(&["plan"]));
    d.commit();
    std::fs::remove_file(schema.join("dbo.lookup.yml")).unwrap();
    let g = walk(&schema)
        .into_iter()
        .find(|p| std::fs::read_to_string(p).is_ok_and(|t| t.contains("SCHEMABINDING")))
        .expect("dbo.g's declaration");
    std::fs::remove_file(g).unwrap();
    ok(&d.run(&["drop-table", "dbo.lookup", "--reason", "gone"]));
    ok(&d.run(&["plan"]));
    d.commit();
    for (from, to) in [("s1.old", "s2.new"), ("s1.a", "s1.c")] {
        let path = schema.join(format!("{from}.yml"));
        let text = std::fs::read_to_string(&path).unwrap();
        let header = format!("table: {from}\n");
        assert!(text.starts_with(&header), "{text}");
        std::fs::write(
            schema.join(format!("{to}.yml")),
            text.replacen(&header, &format!("table: {to}\nrenamed_from: {from}\n"), 1),
        )
        .unwrap();
        std::fs::remove_file(path).unwrap();
    }
    ok(&d.run(&["plan"]));
    d.commit();

    let plan = d.dir.join("plan.json");
    let sql = d.dir.join("plan.sql");
    ok(&d.run(&[
        "plan",
        "--db",
        own.connection(),
        "--out",
        plan.to_str().unwrap(),
        "--sql",
        sql.to_str().unwrap(),
    ]));
    let script = std::fs::read_to_string(&sql).unwrap();
    let at = |needle: &str| {
        script
            .find(needle)
            .unwrap_or_else(|| panic!("`{needle}` missing from:\n{script}"))
    };
    // The search ran: the move that carries the default away goes first.
    assert!(at("[s1].[old]") < at("N'c'"), "{script}");
    assert!(
        at("DROP TABLE [dbo].[u]") < at("DROP FUNCTION [dbo].[g]"),
        "{script}"
    );
    assert!(
        at("DROP FUNCTION [dbo].[g]") < at("DROP TABLE [dbo].[lookup]"),
        "{script}"
    );
    ok(&d.run(&[
        "apply",
        "--db",
        own.connection(),
        "--plan",
        plan.to_str().unwrap(),
        "--checksum",
        &plan_checksum(&plan),
        "--allow",
        "rename,destructive",
    ]));
    ok(&d.run(&["verify", "--db", own.connection()]));
}

/// #1717: `SELECT` on `sys.dm_sql_referencing_entities` is advice in
/// `doctor`, because only an apply that renames reads it. Under a `DENY` on it
/// in `master`, that apply refuses before its first statement, naming the
/// function and where the deny lives, instead of the engine's re-raised
/// Msg 229 (DEC-1717.1). The connected plan reads only the other function, so
/// it plans; with the deny revoked, the same plan applies.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn a_rename_under_a_denied_referrer_function_is_refused_by_name() {
    let server = std::env::var("PBPS_TEST_DB").expect("PBPS_TEST_DB is not set");
    let own = OwnDatabase::new(&server, "referrers1717");
    let login = format!("pbps_flow_referrers_{}", std::process::id());
    // Not a secret: this login exists for one test inside a throwaway container.
    let password = "pbpsLeastPrivilege!1";
    on_server(
        &server,
        &format!(
            "USE master; \
             IF USER_ID('{login}') IS NOT NULL DROP USER [{login}]; \
             IF SUSER_ID('{login}') IS NOT NULL DROP LOGIN [{login}]; \
             CREATE LOGIN [{login}] WITH PASSWORD = '{password}', CHECK_POLICY = OFF; \
             CREATE USER [{login}] FOR LOGIN [{login}];"
        ),
    );
    let ok = |o: &Output| assert_eq!(code(o), 0, "{}{}", stdout(o), stderr(o));
    let d = Demo::new("referrers1717");
    d.table(
        "table: dbo.t\ncolumns:\n  id: {type: int, nullable: false}\n  a: {type: int}\n\
         primary_key: [id]\n",
    );
    ok(&d.run(&["plan"]));
    d.commit();
    ok(&d.run(&["bootstrap", "--db", own.connection()]));
    on_server(
        own.connection(),
        &format!(
            "CREATE USER [{login}] FOR LOGIN [{login}]; \
             GRANT VIEW DEFINITION, SELECT, INSERT, UPDATE, DELETE, ALTER, REFERENCES \
                 ON SCHEMA::dbo TO [{login}];"
        ),
    );
    on_server(
        &server,
        &format!("USE master; DENY SELECT ON sys.dm_sql_referencing_entities TO [{login}];"),
    );
    let as_login = with_key(
        &with_key(own.connection(), "User Id", &login),
        "Password",
        password,
    );

    d.table(
        "table: dbo.t\ncolumns:\n  id: {type: int, nullable: false}\n  b: {type: int}\n\
         primary_key: [id]\n",
    );
    ok(&d.run(&["rename", "dbo.t.a", "b"]));
    ok(&d.run(&["plan"]));
    d.commit();
    let plan = d.dir.join("plan.json");
    ok(&d.run(&["plan", "--db", &as_login, "--out", plan.to_str().unwrap()]));
    let checksum = plan_checksum(&plan);
    let apply = || {
        d.run(&[
            "apply",
            "--db",
            &as_login,
            "--plan",
            plan.to_str().unwrap(),
            "--checksum",
            &checksum,
            "--allow",
            "rename",
        ])
    };
    let o = apply();
    assert_ne!(code(&o), 0, "{}", stdout(&o));
    for said in ["sys.dm_sql_referencing_entities", "a DENY there", "master"] {
        assert!(stderr(&o).contains(said), "{said}: {}", stderr(&o));
    }
    assert_eq!(
        text_on_server(own.connection(), "SELECT COL_NAME(OBJECT_ID('dbo.t'), 2);"),
        "a",
        "nothing ran"
    );

    // Negative: without the deny the same plan applies.
    on_server(
        &server,
        &format!("USE master; REVOKE SELECT ON sys.dm_sql_referencing_entities FROM [{login}];"),
    );
    ok(&apply());
    on_server(
        &server,
        &format!("USE master; IF USER_ID('{login}') IS NOT NULL DROP USER [{login}];"),
    );
    drop(own);
    drop_test_login(&server, &login);
}

/// The connected pass reads "no edge" as none only where no referrer can be
/// hidden (#1462). A login denied `VIEW DEFINITION` on schema `hidden` does
/// not see `hidden.t`, whose computed column calls `dbo.f`, so its plan to
/// alter `dbo.f` is refused by name rather than read as free to run. The same
/// plan as `sa`, and as the login once the `DENY` is gone, is refused by the
/// edge itself, as the engine would refuse the alter (3729). A hidden
/// schema-bound view reading `dbo.k.c` refuses that column's drop, by name,
/// and not a computed column added beside it, which it cannot block (#1643
/// review). A hidden plain view over `dbo.k.c`, or a hidden procedure calling
/// `dbo.h`, blocks neither the drop nor the function's alter, and refuses
/// nothing (#1643 ready review). Without database `VIEW DEFINITION` the
/// function's alter is refused for the grant, and so is a nullability change
/// on a table with a computed column; adding a computed column, the same
/// change on a table with none, or dropping one view, which no edge decides,
/// plans.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn a_hidden_referrer_refuses_the_plan_rather_than_reading_as_no_edge() {
    let server = std::env::var("PBPS_TEST_DB").expect("PBPS_TEST_DB is not set");
    let own = OwnDatabase::new(&server, "edges1462_hidden");
    let login = format!("pbps_flow_referrer_{}", std::process::id());
    // Not a secret: this login exists for one test inside a throwaway container.
    let password = "pbpsLeastPrivilege!1";
    on_server(
        &server,
        &format!(
            "IF SUSER_ID('{login}') IS NOT NULL DROP LOGIN [{login}]; \
             CREATE LOGIN [{login}] WITH PASSWORD = '{password}', CHECK_POLICY = OFF;"
        ),
    );
    on_server(own.connection(), "EXEC(N'CREATE SCHEMA hidden;');");
    on_server(
        own.connection(),
        "CREATE FUNCTION dbo.f (@x int) RETURNS int AS BEGIN RETURN @x * 3 END;",
    );
    on_server(
        own.connection(),
        "CREATE FUNCTION dbo.h (@x int) RETURNS int AS BEGIN RETURN @x * 5 END;",
    );
    on_server(
        own.connection(),
        "CREATE TABLE dbo.k (id int NOT NULL CONSTRAINT pk_k PRIMARY KEY, c AS (id * 2), \
             b int NULL); \
         CREATE TABLE dbo.p (id int NOT NULL CONSTRAINT pk_p PRIMARY KEY, a int NULL);",
    );
    on_server(
        own.connection(),
        "CREATE VIEW dbo.vw AS SELECT id, a FROM dbo.p;",
    );
    let ok = |o: &Output| assert_eq!(code(o), 0, "{}{}", stdout(o), stderr(o));
    let d = Demo::new("edges1462-hidden");
    ok(&d.run(&["pull", "--db", own.connection()]));
    d.commit();
    ok(&d.run(&["baseline", "--db", own.connection(), "--reason", "adopt"]));
    // Made after the baseline: somebody else's table, which the project
    // does not manage and this login cannot see.
    on_server(
        own.connection(),
        &format!(
            "CREATE TABLE hidden.t (id int NOT NULL, c AS (dbo.f(id))); \
             CREATE USER [{login}] FOR LOGIN [{login}]; \
             GRANT VIEW DEFINITION, SELECT, INSERT, UPDATE, DELETE, ALTER, REFERENCES \
                 ON SCHEMA::dbo TO [{login}]; \
             GRANT VIEW DEFINITION TO [{login}]; \
             GRANT SELECT ON sys.sql_expression_dependencies TO [{login}]; \
             DENY VIEW DEFINITION ON SCHEMA::hidden TO [{login}];"
        ),
    );
    let module = walk(&d.dir.join("schema"))
        .into_iter()
        .find(|p| std::fs::read_to_string(p).is_ok_and(|t| t.contains("@x * 3")))
        .expect("the function's declaration");
    let text = std::fs::read_to_string(&module).unwrap();
    std::fs::write(&module, text.replacen("@x * 3", "@x * 4", 1)).unwrap();
    ok(&d.run(&["plan"]));
    d.commit();
    let as_login = with_key(
        &with_key(own.connection(), "User Id", &login),
        "Password",
        password,
    );

    let o = d.run(&["plan", "--db", &as_login]);
    assert_ne!(code(&o), 0, "{}", stdout(&o));
    assert!(
        stderr(&o).contains("a referrer of `dbo.f` is hidden from this login"),
        "{}",
        stderr(&o)
    );

    // Everything visible: the edge refuses the alter, by the column.
    let refused_by_edge = |o: &Output| {
        assert_ne!(code(o), 0, "{}", stdout(o));
        assert!(
            stderr(o).contains("computed column hidden.t.c calls"),
            "{}",
            stderr(o)
        );
    };
    refused_by_edge(&d.run(&["plan", "--db", own.connection()]));
    on_server(
        own.connection(),
        &format!("REVOKE VIEW DEFINITION ON SCHEMA::hidden TO [{login}];"),
    );
    refused_by_edge(&d.run(&["plan", "--db", &as_login]));

    // Hidden plain referrers, with `dbo.f` declared as it stands again: a
    // procedure calling `dbo.h` and a view reading `dbo.k.c` block neither
    // the function's alter nor the column's drop, so they refuse nothing.
    std::fs::write(&module, &text).unwrap();
    on_server(
        own.connection(),
        &format!(
            "EXEC(N'CREATE PROCEDURE hidden.p AS SELECT dbo.h(1) AS h;'); \
             EXEC(N'CREATE VIEW hidden.plain AS SELECT c FROM dbo.k;'); \
             DENY VIEW DEFINITION ON SCHEMA::hidden TO [{login}];"
        ),
    );
    let callee = walk(&d.dir.join("schema"))
        .into_iter()
        .find(|p| std::fs::read_to_string(p).is_ok_and(|t| t.contains("@x * 5")))
        .expect("dbo.h's declaration");
    let callee_text = std::fs::read_to_string(&callee).unwrap();
    std::fs::write(&callee, callee_text.replacen("@x * 5", "@x * 6", 1)).unwrap();
    ok(&d.run(&["plan"]));
    d.commit();
    ok(&d.run(&["plan", "--db", &as_login]));
    std::fs::write(&callee, &callee_text).unwrap();
    let table = d.dir.join("schema/dbo.k.yml");
    let pulled = std::fs::read_to_string(&table).unwrap();
    let line = pulled
        .lines()
        .find(|l| l.starts_with("  c: {expression:"))
        .unwrap_or_else(|| panic!("the computed column's entry: {pulled}"))
        .to_owned();
    std::fs::write(&table, pulled.replacen(&format!("{line}\n"), "", 1)).unwrap();
    ok(&d.run(&["plan"]));
    d.commit();
    ok(&d.run(&["plan", "--db", &as_login]));

    // A hidden schema-bound view over `dbo.k.c`.
    on_server(
        own.connection(),
        "EXEC(N'CREATE VIEW hidden.v WITH SCHEMABINDING AS SELECT c FROM dbo.k;');",
    );
    // A column added beside it: the view cannot block that, and the login
    // plans it.
    let added = line.replacen("  c: ", "  d: ", 1).replacen('2', "3", 1);
    std::fs::write(
        &table,
        pulled.replacen(&line, &format!("{line}\n{added}"), 1),
    )
    .unwrap();
    ok(&d.run(&["plan"]));
    d.commit();
    ok(&d.run(&["plan", "--db", &as_login]));
    // The column itself dropped: the view could block it, unseen.
    std::fs::write(&table, pulled.replacen(&format!("{line}\n"), "", 1)).unwrap();
    ok(&d.run(&["plan"]));
    d.commit();
    let o = d.run(&["plan", "--db", &as_login]);
    assert_ne!(code(&o), 0, "{}", stdout(&o));
    assert!(
        stderr(&o).contains("a referrer of `dbo.k.c` is hidden from this login"),
        "{}",
        stderr(&o)
    );

    // Managed-schema VIEW DEFINITION only.
    on_server(
        own.connection(),
        &format!("REVOKE VIEW DEFINITION TO [{login}];"),
    );
    std::fs::write(
        &table,
        pulled.replacen(&line, &format!("{line}\n{added}"), 1),
    )
    .unwrap();
    ok(&d.run(&["plan"]));
    d.commit();
    ok(&d.run(&["plan", "--db", &as_login]));
    std::fs::write(&table, &pulled).unwrap();
    std::fs::write(&callee, callee_text.replacen("@x * 5", "@x * 6", 1)).unwrap();
    ok(&d.run(&["plan"]));
    d.commit();
    let o = d.run(&["plan", "--db", &as_login]);
    assert_ne!(code(&o), 0, "{}", stdout(&o));
    assert!(
        stderr(&o).contains("this login does not hold database VIEW DEFINITION"),
        "{}",
        stderr(&o)
    );
    std::fs::write(&callee, &callee_text).unwrap();
    // A nullability change: a retype also asks for the database grant, for
    // the keys outside the managed tables (DECISIONS 460).
    let not_null = |file: &std::path::Path, column: &str| {
        let text = std::fs::read_to_string(file).unwrap();
        let from = format!("  {column}:\n    type: int\n");
        assert!(text.contains(&from), "{text}");
        std::fs::write(
            file,
            text.replacen(
                &from,
                &format!("  {column}:\n    type: int\n    nullable: false\n"),
                1,
            ),
        )
        .unwrap();
        text
    };
    let plain = d.dir.join("schema/dbo.p.yml");
    let plain_text = not_null(&plain, "a");
    ok(&d.run(&["plan"]));
    d.commit();
    ok(&d.run(&["plan", "--db", &as_login]));
    std::fs::write(&plain, &plain_text).unwrap();
    not_null(&table, "b");
    ok(&d.run(&["plan"]));
    d.commit();
    let o = d.run(&["plan", "--db", &as_login]);
    assert_ne!(code(&o), 0, "{}", stdout(&o));
    assert!(
        stderr(&o).contains("this login does not hold database VIEW DEFINITION"),
        "{}",
        stderr(&o)
    );
    std::fs::write(&table, &pulled).unwrap();
    // A column rename `dbo.vw` reads, applied as this login: the report names
    // the view, read through the per-object functions, where the catalog view
    // returns this login no row at all (#1644). The view no longer binds
    // after it, and neither the read that closes the apply nor `verify` stops
    // there.
    let from = "\n  a:\n    type: int\n";
    assert!(plain_text.contains(from), "{plain_text}");
    std::fs::write(
        &plain,
        plain_text.replacen(from, "\n  a2:\n    type: int\n    renamed_from: a\n", 1),
    )
    .unwrap();
    ok(&d.run(&["plan"]));
    d.commit();
    let saved = d.dir.join("rename-1644.json");
    ok(&d.run(&["plan", "--db", &as_login, "--out", saved.to_str().unwrap()]));
    let o = d.run(&[
        "apply",
        "--db",
        &as_login,
        "--plan",
        saved.to_str().unwrap(),
        "--checksum",
        &plan_checksum(&saved),
        "--allow",
        "rename",
    ]);
    ok(&o);
    assert!(
        stdout(&o).contains("Renaming column dbo.p.a affects:")
            && stdout(&o).contains("view dbo.vw"),
        "{}",
        stdout(&o)
    );
    ok(&d.run(&["verify", "--db", &as_login]));
    let view = walk(&d.dir.join("schema"))
        .into_iter()
        .find(|p| std::fs::read_to_string(p).is_ok_and(|t| t.contains("view: dbo.vw")))
        .expect("dbo.vw's declaration");
    std::fs::remove_file(&view).unwrap();
    ok(&d.run(&["plan"]));
    d.commit();
    ok(&d.run(&["plan", "--db", &as_login]));
    drop_test_login(&server, &login);
}

/// A connected plan judges a standing computed column by the catalog's
/// edges, under the database's collation, not by the text screen, which
/// folds case (#1460). In a case-sensitive database `A` is not the `a` that
/// `c` reads: retyping it plans and applies connected, while an offline plan
/// still refuses it. Retyping `a` itself is refused by the edge.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn a_connected_plan_does_not_fold_case_for_a_standing_computed_column() {
    let server = std::env::var("PBPS_TEST_DB").expect("PBPS_TEST_DB is not set");
    let ok = |o: &Output| assert_eq!(code(o), 0, "{}{}", stdout(o), stderr(o));
    let cs = OwnDatabase::collated(&server, "computed1460_cs", "Latin1_General_100_CS_AS");
    on_server(
        cs.connection(),
        "CREATE TABLE dbo.t (id int NOT NULL CONSTRAINT pk_t PRIMARY KEY, a int NULL,
             A int NULL, c AS (a * 2));",
    );
    let d = Demo::new("computed1460-cs");
    ok(&d.run(&["pull", "--db", cs.connection()]));
    d.commit();
    ok(&d.run(&["baseline", "--db", cs.connection(), "--reason", "adopt"]));
    let path = d.dir.join("schema/dbo.t.yml");
    let pulled = std::fs::read_to_string(&path).unwrap();
    let retype = |column: &str| {
        let from = format!("  {column}:\n    type: int\n");
        assert!(pulled.contains(&from), "{pulled}");
        pulled.replacen(&from, &format!("  {column}:\n    type: bigint\n"), 1)
    };

    std::fs::write(&path, retype("A")).unwrap();
    // Offline, the text screen still folds case and refuses it.
    let o = d.run(&["plan"]);
    assert_ne!(code(&o), 0, "{}", stdout(&o));
    assert!(
        stderr(&o).contains("computed column dbo.t.c may read `A`"),
        "{}",
        stderr(&o)
    );
    d.commit();
    let plan = d.dir.join("plan-1460.json");
    ok(&d.run(&[
        "plan",
        "--db",
        cs.connection(),
        "--out",
        plan.to_str().unwrap(),
    ]));
    ok(&d.run(&[
        "apply",
        "--db",
        cs.connection(),
        "--plan",
        plan.to_str().unwrap(),
        "--checksum",
        &plan_checksum(&plan),
    ]));
    std::fs::remove_file(&plan).unwrap();
    ok(&d.run(&["verify", "--db", cs.connection()]));

    // `a` itself: the edge refuses it.
    let applied = std::fs::read_to_string(&path).unwrap();
    std::fs::write(
        &path,
        applied.replacen("  a:\n    type: int\n", "  a:\n    type: bigint\n", 1),
    )
    .unwrap();
    d.commit();
    let o = d.run(&["plan", "--db", cs.connection()]);
    assert_ne!(code(&o), 0, "{}", stdout(&o));
    assert!(
        stderr(&o).contains("computed column dbo.t.c reads `a`"),
        "{}",
        stderr(&o)
    );
}

/// A computed column the plan re-adds has no edge for its new text, so its
/// calls are compared with the functions the plan changes under the
/// database's collation (#1459). Under `CI_AI` the new `[dbo].[cafe]` calls
/// `dbo.café`, which the plan alters: refused by name at `plan --db`, where
/// the text screen let it through and SQL Server refused it inside the apply.
/// Re-declared to call `dbo.g` instead, the same alter plans. A computed
/// column added as `[geo].[STAsText]()` over a geography column, while the
/// plan drops a function `[géo].[STAsText]`, calls the column's method once
/// the function is gone: it plans, applies and verifies (#1668 review).
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn a_readded_computed_columns_calls_are_compared_under_the_collation() {
    let server = std::env::var("PBPS_TEST_DB").expect("PBPS_TEST_DB is not set");
    let ok = |o: &Output| assert_eq!(code(o), 0, "{}{}", stdout(o), stderr(o));
    let ai = OwnDatabase::collated(&server, "computed1459_ai", "SQL_Latin1_General_CP1_CI_AI");
    for sql in [
        "CREATE FUNCTION dbo.[café] (@x int) RETURNS int AS BEGIN RETURN @x * 3 END;",
        "CREATE FUNCTION dbo.g (@x int) RETURNS int AS BEGIN RETURN @x * 5 END;",
        "CREATE TABLE dbo.t (id int NOT NULL CONSTRAINT pk_t PRIMARY KEY, a int NULL,
             c AS ([dbo].[café]([a])));",
        "CREATE SCHEMA [géo];",
        "CREATE FUNCTION [géo].[STAsText] () RETURNS nvarchar(10) AS BEGIN RETURN N'udf' END;",
        "CREATE TABLE dbo.s (id int NOT NULL CONSTRAINT pk_s PRIMARY KEY, geo geography NULL);",
    ] {
        on_server(ai.connection(), sql);
    }
    let d = Demo::new("computed1459-ai");
    ok(&d.run(&["pull", "--db", ai.connection()]));
    d.commit();
    ok(&d.run(&["baseline", "--db", ai.connection(), "--reason", "adopt"]));
    // First, a geography column's method beside a function of its name the
    // plan drops: applied.
    let udf = walk(&d.dir.join("schema"))
        .into_iter()
        .find(|p| std::fs::read_to_string(p).is_ok_and(|t| t.contains("N'udf'")))
        .expect("[géo].[STAsText]'s declaration");
    std::fs::remove_file(&udf).unwrap();
    let spatial = d.dir.join("schema/dbo.s.yml");
    let declared = std::fs::read_to_string(&spatial).unwrap();
    assert!(!declared.contains("computed:"), "{declared}");
    std::fs::write(
        &spatial,
        format!("{declared}computed:\n  c: {{expression: \"([geo].[STAsText]())\"}}\n"),
    )
    .unwrap();
    ok(&d.run(&["plan"]));
    d.commit();
    let plan = d.dir.join("plan-1459.json");
    ok(&d.run(&[
        "plan",
        "--db",
        ai.connection(),
        "--out",
        plan.to_str().unwrap(),
    ]));
    ok(&d.run(&[
        "apply",
        "--db",
        ai.connection(),
        "--plan",
        plan.to_str().unwrap(),
        "--checksum",
        &plan_checksum(&plan),
        "--allow",
        "destructive",
    ]));
    std::fs::remove_file(&plan).unwrap();
    ok(&d.run(&["verify", "--db", ai.connection()]));

    let table = d.dir.join("schema/dbo.t.yml");
    let pulled = std::fs::read_to_string(&table).unwrap();
    assert!(pulled.contains("[café]([a])"), "{pulled}");
    let function = walk(&d.dir.join("schema"))
        .into_iter()
        .find(|p| std::fs::read_to_string(p).is_ok_and(|t| t.contains("@x * 3")))
        .expect("dbo.café's declaration");
    let body = std::fs::read_to_string(&function).unwrap();
    std::fs::write(&function, body.replacen("@x * 3", "@x * 4", 1)).unwrap();

    std::fs::write(&table, pulled.replacen("[café]([a])", "[cafe]([a])", 1)).unwrap();
    ok(&d.run(&["plan"]));
    d.commit();
    let o = d.run(&["plan", "--db", ai.connection()]);
    assert_ne!(code(&o), 0, "{}", stdout(&o));
    assert!(
        stderr(&o).contains("computed column dbo.t.c calls `dbo.café` as `dbo.cafe`"),
        "{}",
        stderr(&o)
    );

    // Calling another function: nothing the plan changes.
    std::fs::write(&table, pulled.replacen("[café]([a])", "[g]([a])", 1)).unwrap();
    ok(&d.run(&["plan"]));
    d.commit();
    ok(&d.run(&["plan", "--db", ai.connection()]));
}

/// #1677: only a column of a type with methods can be a call's receiver. On
/// an accent-insensitive database a computed column added as
/// `[xe].[f]([a])`, over an `int` column `xe`, while the plan drops the
/// function `[xé].[f]`, calls that function: `int` has no method `f`. It is
/// refused at `plan --db` by name, where the text screen, which keeps
/// accents apart, let it through and the add failed inside the apply.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn a_call_on_a_column_without_methods_is_a_call_to_the_function() {
    let server = std::env::var("PBPS_TEST_DB").expect("PBPS_TEST_DB is not set");
    let ok = |o: &Output| assert_eq!(code(o), 0, "{}{}", stdout(o), stderr(o));
    let ai = OwnDatabase::collated(&server, "computed1677_ai", "SQL_Latin1_General_CP1_CI_AI");
    for sql in [
        "CREATE SCHEMA [xé];",
        "CREATE FUNCTION [xé].[f] (@x int) RETURNS int AS BEGIN RETURN @x * 7 END;",
        "CREATE TABLE dbo.n (id int NOT NULL CONSTRAINT pk_n PRIMARY KEY, a int NULL, xe int NULL);",
    ] {
        on_server(ai.connection(), sql);
    }
    let d = Demo::new("computed1677-ai");
    ok(&d.run(&["pull", "--db", ai.connection()]));
    d.commit();
    ok(&d.run(&["baseline", "--db", ai.connection(), "--reason", "adopt"]));
    let function = walk(&d.dir.join("schema"))
        .into_iter()
        .find(|p| std::fs::read_to_string(p).is_ok_and(|t| t.contains("@x * 7")))
        .expect("[xé].[f]'s declaration");
    std::fs::remove_file(&function).unwrap();
    let table = d.dir.join("schema/dbo.n.yml");
    let declared = std::fs::read_to_string(&table).unwrap();
    assert!(!declared.contains("computed:"), "{declared}");
    std::fs::write(
        &table,
        format!("{declared}computed:\n  c: {{expression: \"([xe].[f]([a]))\"}}\n"),
    )
    .unwrap();
    ok(&d.run(&["plan"]));
    d.commit();
    let o = d.run(&["plan", "--db", ai.connection()]);
    assert_ne!(code(&o), 0, "{}", stdout(&o));
    assert!(
        stderr(&o).contains("computed column dbo.n.c calls `xé.f` as `xe.f`"),
        "{}",
        stderr(&o)
    );
    assert!(stderr(&o).contains("this plan drops it"), "{}", stderr(&o));
}

/// A connected plan refuses what the catalog's edges say SQL Server would,
/// where a text scan could not tell (#1431, DEC-1431.1): a retype of `café`,
/// which `[cafe]` binds under an accent-insensitive collation (#1426); and a
/// function's alter whose name holds `]` (#1437), which the offline text scan
/// now reads too (#2436) while the connected plan still says it by edge; and a
/// computed column's
/// change under a `WITH SCHEMABINDING` view, while a view merely selecting a
/// column named `schemabinding` blocks nothing (#1439).
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn the_catalogs_edges_refuse_what_the_engine_would() {
    let server = std::env::var("PBPS_TEST_DB").expect("PBPS_TEST_DB is not set");
    let ok = |o: &Output| assert_eq!(code(o), 0, "{}{}", stdout(o), stderr(o));
    let plan_against = |d: &Demo, connection: &str| {
        ok(&d.run(&["plan"]));
        d.commit();
        d.run(&["plan", "--db", connection])
    };

    // Accent-insensitive: `[cafe]` reads `café`, which no text scan sees.
    let ai = OwnDatabase::collated(&server, "edges1431_ai", "SQL_Latin1_General_CP1_CI_AI");
    on_server(
        ai.connection(),
        "CREATE TABLE dbo.t (id int NOT NULL CONSTRAINT pk_t PRIMARY KEY, [café] int NULL,
             doubled AS ([cafe] * 2));",
    );
    let d = Demo::new("edges1431-ai");
    ok(&d.run(&["pull", "--db", ai.connection()]));
    d.commit();
    ok(&d.run(&["baseline", "--db", ai.connection(), "--reason", "adopt"]));
    let path = d.dir.join("schema/dbo.t.yml");
    let pulled = std::fs::read_to_string(&path).unwrap();
    let retyped = pulled.replacen("    type: int\n", "    type: bigint\n", 2);
    assert!(retyped.contains("café"), "{pulled}");
    std::fs::write(&path, &retyped).unwrap();
    let o = plan_against(&d, ai.connection());
    assert_ne!(code(&o), 0, "{}", stdout(&o));
    assert!(
        stderr(&o).contains("computed column dbo.t.doubled reads `café`"),
        "{}",
        stderr(&o)
    );

    // A function whose name holds the closing delimiter, which a text match
    // once read as another name (#1437): its alter is refused while a computed
    // column calls it. The text scan now reads `dbo.[f]]x]` as `f]x` (#2436,
    // DEC-2436.1), so the offline plan refuses it too; the connected plan
    // still refuses by the catalog's edge, in its own words.
    let esc = OwnDatabase::new(&server, "edges1431_esc");
    for sql in [
        "CREATE FUNCTION dbo.[f]]x] (@x int) RETURNS int AS BEGIN RETURN @x * 3 END;",
        "CREATE TABLE dbo.e (id int NOT NULL CONSTRAINT pk_e PRIMARY KEY, a int NULL,
             tripled AS (dbo.[f]]x](a)));",
    ] {
        on_server(esc.connection(), sql);
    }
    let d = Demo::new("edges1431-esc");
    ok(&d.run(&["pull", "--db", esc.connection()]));
    d.commit();
    ok(&d.run(&["baseline", "--db", esc.connection(), "--reason", "adopt"]));
    let module = walk(&d.dir.join("schema"))
        .into_iter()
        .find(|p| std::fs::read_to_string(p).is_ok_and(|t| t.contains("@x * 3")))
        .expect("the function's declaration");
    let text = std::fs::read_to_string(&module).unwrap();
    let altered = text.replacen("@x * 3", "@x * 4", 1);
    assert_ne!(altered, text, "{text}");
    std::fs::write(&module, altered).unwrap();
    let offline = d.run(&["plan"]);
    assert_ne!(code(&offline), 0, "{}", stdout(&offline));
    assert!(
        stderr(&offline).contains("computed column dbo.e.tripled may call `f]x`"),
        "{}",
        stderr(&offline)
    );
    d.commit();
    let o = d.run(&["plan", "--db", esc.connection()]);
    assert_ne!(code(&o), 0, "{}", stdout(&o));
    assert!(
        stderr(&o).contains("computed column dbo.e.tripled calls"),
        "{}",
        stderr(&o)
    );

    // `schemabinding` as a column alias is not the clause; the real clause
    // is the catalog's to say.
    let own = OwnDatabase::new(&server, "edges1431_sb");
    for sql in [
        "CREATE TABLE dbo.plain (id int NOT NULL CONSTRAINT pk_plain PRIMARY KEY, a int NULL,
             c AS (a * 2));",
        "CREATE VIEW dbo.v_plain AS SELECT 1 AS schemabinding, c FROM dbo.plain;",
        "CREATE TABLE dbo.bound (id int NOT NULL CONSTRAINT pk_bound PRIMARY KEY, a int NULL,
             c AS (a * 2));",
        "CREATE VIEW dbo.v_bound WITH SCHEMABINDING AS SELECT id, c FROM dbo.bound;",
    ] {
        on_server(own.connection(), sql);
    }
    let d = Demo::new("edges1431-sb");
    ok(&d.run(&["pull", "--db", own.connection()]));
    d.commit();
    ok(&d.run(&["baseline", "--db", own.connection(), "--reason", "adopt"]));
    let change = |table: &str| {
        let path = d.dir.join(format!("schema/dbo.{table}.yml"));
        let text = std::fs::read_to_string(&path).unwrap();
        let changed = text.replacen("*(2)", "*(3)", 1);
        assert_ne!(changed, text, "{text}");
        std::fs::write(&path, changed).unwrap();
    };
    change("plain");
    let plan = d.dir.join("plan.json");
    ok(&d.run(&["plan"]));
    d.commit();
    ok(&d.run(&[
        "plan",
        "--db",
        own.connection(),
        "--out",
        plan.to_str().unwrap(),
    ]));
    ok(&d.run(&[
        "apply",
        "--db",
        own.connection(),
        "--plan",
        plan.to_str().unwrap(),
        "--checksum",
        &plan_checksum(&plan),
        "--allow",
        "destructive",
    ]));
    // The schema-bound view reads the computed column. It is a managed module
    // now (DEC-2329.1), so the plan that drops the column drops the view
    // before and creates it after (DEC-2329.2) instead of leaving it standing
    // for the engine to refuse (4922).
    change("bound");
    let sql = d.dir.join("bound.sql");
    ok(&plan_against_with(&d, own.connection(), &sql));
    let script = std::fs::read_to_string(&sql).unwrap();
    let at = |needle: &str| {
        script
            .find(needle)
            .unwrap_or_else(|| panic!("`{needle}` missing from:\n{script}"))
    };
    assert!(
        at("DROP VIEW [dbo].[v_bound];") < at("DROP COLUMN [c]"),
        "{script}"
    );
    assert!(
        at("DROP COLUMN [c]") < at("CREATE OR ALTER VIEW [dbo].[v_bound]"),
        "{script}"
    );
    assert!(!script.contains("[v_plain]"), "{script}");
}

/// `plan --db`, with the statements written to `sql`.
fn plan_against_with(d: &Demo, connection: &str, sql: &std::path::Path) -> Output {
    let _ = d.run(&["plan"]);
    d.commit();
    d.run(&["plan", "--db", connection, "--sql", sql.to_str().unwrap()])
}

/// A computed column rewritten off the function it called lets the same plan
/// alter that function (#1455 review): the catalog's edge is the old
/// expression's, which is dropped in class 2, before the alter of class 14,
/// and the new one is added without it.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn a_computed_column_rewritten_off_a_function_lets_it_change() {
    let server = std::env::var("PBPS_TEST_DB").expect("PBPS_TEST_DB is not set");
    let own = OwnDatabase::new(&server, "edges1455");
    for sql in [
        "CREATE FUNCTION dbo.f (@x int) RETURNS int AS BEGIN RETURN @x * 3 END;",
        "CREATE TABLE dbo.t (id int NOT NULL CONSTRAINT pk_t PRIMARY KEY, a int NULL,
             c AS (dbo.f(a)));",
    ] {
        on_server(own.connection(), sql);
    }
    let ok = |o: &Output| assert_eq!(code(o), 0, "{}{}", stdout(o), stderr(o));
    let d = Demo::new("edges1455");
    ok(&d.run(&["pull", "--db", own.connection()]));
    d.commit();
    ok(&d.run(&["baseline", "--db", own.connection(), "--reason", "adopt"]));
    let mut rewrote = 0;
    for path in walk(&d.dir.join("schema")) {
        let text = std::fs::read_to_string(&path).unwrap();
        let changed = text
            .replacen("[dbo].[f]([a])", "[a]*(2)", 1)
            .replacen("@x * 3", "@x * 4", 1);
        if changed != text {
            rewrote += 1;
            std::fs::write(&path, changed).unwrap();
        }
    }
    assert_eq!(rewrote, 2, "the table and the function");
    ok(&d.run(&["plan"]));
    d.commit();
    let plan = d.dir.join("plan.json");
    ok(&d.run(&[
        "plan",
        "--db",
        own.connection(),
        "--out",
        plan.to_str().unwrap(),
    ]));
    ok(&d.run(&[
        "apply",
        "--db",
        own.connection(),
        "--plan",
        plan.to_str().unwrap(),
        "--checksum",
        &plan_checksum(&plan),
        "--allow",
        "destructive",
    ]));
}

/// A column collation goes the whole way through the CLI (#1175). `pull`
/// declares a column collated away from its database's default, `bootstrap`
/// rebuilds it onto a database with another default, and a second `pull`
/// writes the same files. A declaration naming the target's own default
/// plans nothing; a collation change is a gated plan that applies and
/// leaves nothing to plan; and a collation the server lacks is refused by
/// name before any statement runs.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn a_column_collation_round_trips_and_changes_through_the_cli() {
    let server = std::env::var("PBPS_TEST_DB").expect("PBPS_TEST_DB is not set");
    let source = OwnDatabase::collated(&server, "coll1175_src", "Latin1_General_CI_AS");
    let target = OwnDatabase::collated(&server, "coll1175_dst", "Latin1_General_100_CS_AS_SC_UTF8");
    on_server(
        source.connection(),
        "CREATE TABLE dbo.t (
             code varchar(10) COLLATE Latin1_General_CS_AS NOT NULL CONSTRAINT pk_t PRIMARY KEY,
             note varchar(20) NULL
         );
         INSERT dbo.t VALUES ('abc', 'x'), ('ABC', 'y');",
    );
    let ok = |o: &Output| assert_eq!(code(o), 0, "{}{}", stdout(o), stderr(o));
    let file = |d: &Demo| std::fs::read_to_string(d.dir.join("schema/dbo.t.yml")).unwrap();

    let d = Demo::new("coll1175");
    ok(&d.run(&["pull", "--db", source.connection()]));
    assert!(
        file(&d).contains("    collation: Latin1_General_CS_AS\n"),
        "{}",
        file(&d)
    );
    assert_eq!(file(&d).matches("collation").count(), 1, "{}", file(&d));
    d.commit();
    ok(&d.run(&["bootstrap", "--db", target.connection()]));
    let again = Demo::new("coll1175-again");
    ok(&again.run(&["pull", "--db", target.connection()]));
    assert_eq!(file(&again), file(&d));

    // Adopt the source. Naming its default on `note` changes nothing there.
    ok(&d.run(&["baseline", "--db", source.connection(), "--reason", "adopt"]));
    let path = d.dir.join("schema/dbo.t.yml");
    let pulled = file(&d);
    let set_note = |collation: &str| {
        let text = pulled.replacen(
            "  note:\n    type: varchar(20)\n",
            &format!("  note:\n    type: varchar(20)\n    collation: {collation}\n"),
            1,
        );
        assert_ne!(text, pulled, "{pulled}");
        std::fs::write(&path, text).unwrap();
    };
    set_note("latin1_general_ci_as");
    ok(&d.run(&["plan"]));
    d.commit();
    let o = d.run(&["plan", "--db", source.connection()]);
    ok(&o);
    assert!(stdout(&o).contains("No changes"), "{}", stdout(&o));

    // A name the server does not have is refused before anything runs.
    set_note("No_Such_Collation");
    ok(&d.run(&["plan"]));
    d.commit();
    let o = d.run(&["plan", "--db", source.connection()]);
    assert_ne!(code(&o), 0, "{}", stdout(&o));
    assert!(stderr(&o).contains("`No_Such_Collation`"), "{}", stderr(&o));

    // A real change: `note` becomes case-sensitive. Gated as the narrowing a
    // non-Unicode column's collation change is, applied, and done.
    set_note("Latin1_General_CS_AS");
    ok(&d.run(&["plan"]));
    d.commit();
    let plan = d.dir.join("plan.json");
    ok(&d.run(&[
        "plan",
        "--db",
        source.connection(),
        "--out",
        plan.to_str().unwrap(),
    ]));
    let checksum = plan_checksum(&plan);
    let apply = |allow: &[&str]| {
        let mut args = vec![
            "apply",
            "--db",
            source.connection(),
            "--plan",
            plan.to_str().unwrap(),
            "--checksum",
            &checksum,
        ];
        args.extend_from_slice(allow);
        d.run(&args)
    };
    let refused = apply(&[]);
    assert_ne!(code(&refused), 0, "{}", stdout(&refused));
    assert!(
        stderr(&refused).contains("narrowing"),
        "{}",
        stderr(&refused)
    );
    ok(&apply(&["--allow", "narrowing"]));
    let o = d.run(&["plan", "--db", source.connection()]);
    ok(&o);
    assert!(stdout(&o).contains("No changes"), "{}", stdout(&o));
    on_server(
        source.connection(),
        "IF (SELECT collation_name FROM sys.columns
              WHERE object_id = OBJECT_ID('dbo.t') AND name = 'note') <> 'Latin1_General_CS_AS'
             THROW 50000, 'note was not moved', 1;
         IF (SELECT COUNT(*) FROM dbo.t) <> 2 THROW 50000, 'rows lost', 1;",
    );

    // A foreign key from a column with no collation into the case-sensitive
    // `code`: valid offline, since only the target knows its default, and
    // refused by the connected plan once it does (1757), before anything
    // runs. Declared under the same collation, it plans (#1247 review).
    let child = |collation: &str| {
        std::fs::write(
            d.dir.join("schema/dbo.c.yml"),
            format!(
                "table: dbo.c\ncolumns:\n  code:\n    type: varchar(10)\n{collation}\
                 foreign_keys:\n  fk_c_t:\n    columns: [code]\n    references: dbo.t(code)\n"
            ),
        )
        .unwrap();
    };
    child("");
    ok(&d.run(&["plan"]));
    d.commit();
    let o = d.run(&["plan", "--db", source.connection()]);
    assert_ne!(code(&o), 0, "{}", stdout(&o));
    assert!(stderr(&o).contains("fk_c_t"), "{}", stderr(&o));
    child("    collation: Latin1_General_CS_AS\n");
    ok(&d.run(&["plan"]));
    d.commit();
    ok(&d.run(&["plan", "--db", source.connection()]));

    // A column added with no collation takes the default in force when it
    // runs, and no managed column sits under the default here to move the
    // checksum. So the plan pins the default, and an apply after it changed
    // is refused before the first statement (#1247 review); put back, the
    // same plan applies.
    let with_extra = file(&d).replacen(
        "\nprimary_key:",
        "\n  extra:\n    type: varchar(5)\n\nprimary_key:",
        1,
    );
    assert_ne!(with_extra, file(&d));
    std::fs::write(&path, with_extra).unwrap();
    ok(&d.run(&["plan"]));
    d.commit();
    let plan = d.dir.join("plan-extra.json");
    ok(&d.run(&[
        "plan",
        "--db",
        source.connection(),
        "--out",
        plan.to_str().unwrap(),
    ]));
    let saved: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&plan).unwrap()).unwrap();
    assert_eq!(
        saved["baseline"]["database_collation"], "Latin1_General_CI_AS",
        "{saved}"
    );
    let checksum = plan_checksum(&plan);
    // Measured: the ledger's own CHECK on `__pbps_lock` depends on the
    // database collation, so the engine refuses to change it (5075) until
    // that check is gone — which is what someone changing it has to do.
    let recollate_database = |collation: &str| {
        on_server(
            &server,
            &format!(
                "USE [{0}]; ALTER TABLE dbo.__pbps_lock DROP CONSTRAINT ck___pbps_lock_single;
                 USE master;
                 ALTER DATABASE [{0}] SET SINGLE_USER WITH ROLLBACK IMMEDIATE;
                 ALTER DATABASE [{0}] COLLATE {collation};
                 ALTER DATABASE [{0}] SET MULTI_USER;
                 USE [{0}];
                 ALTER TABLE dbo.__pbps_lock ADD CONSTRAINT ck___pbps_lock_single CHECK (id = 1);",
                source.name()
            ),
        );
    };
    let apply_extra = || {
        d.run(&[
            "apply",
            "--db",
            source.connection(),
            "--plan",
            plan.to_str().unwrap(),
            "--checksum",
            &checksum,
            "--allow",
            "constraint",
        ])
    };
    recollate_database("Latin1_General_BIN2");
    let refused = apply_extra();
    assert_ne!(code(&refused), 0, "{}", stdout(&refused));
    assert!(
        stderr(&refused).contains("default collation `Latin1_General_BIN2` now"),
        "{}",
        stderr(&refused)
    );
    recollate_database("Latin1_General_CI_AS");
    ok(&apply_extra());
}

/// A staged run resumed after the database's default collation changed is
/// refused before its remaining statements, as a fresh apply is: the plan
/// pinned the default, and a statement still to run that leaves a column with
/// no collation would take the new one (#1247 review). Pinned to the default
/// the database has, the same resume runs.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn a_staged_resume_rechecks_the_pinned_default_collation() {
    let server = std::env::var("PBPS_TEST_DB").expect("PBPS_TEST_DB is not set");
    let own = OwnDatabase::collated(&server, "coll1175_resume", "Latin1_General_CI_AS");
    let connection = own.connection().to_owned();
    let d = Demo::new("coll1175-resume");
    d.table("table: dbo.t\ncolumns:\n  id: {type: int, nullable: false}\nprimary_key: [id]\n");
    let ok = |o: &Output| assert_eq!(code(o), 0, "{}{}", stdout(o), stderr(o));
    ok(&d.run(&["plan"]));
    d.commit();
    ok(&d.run(&["bootstrap", "--db", &connection]));
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let resume = |pinned: &str, view: &str| {
        let latest = rt.block_on(async {
            let mut conn = connect_live(&connection).await.unwrap();
            pbps_mssql::state::latest(&mut conn).await.unwrap().unwrap()
        });
        let plan = pbps_model::SavedPlan::new(
            pbps_model::PlanOrigin::Database,
            "mssql",
            "2026-09-28T00:00:00Z",
            pbps_model::PlanBaseline {
                time_zone: None,
                description: "paused".into(),
                checksum: pbps_model::state_checksum(&latest.snapshot.schema, &latest.snapshot.ids),
                database_collation: Some(pinned.to_owned()),
            },
            pbps_model::ChangeSet {
                changes: vec![pbps_model::PlannedChange::new(pbps_model::Change::Module(
                    pbps_model::ModuleChange::CreateModule {
                        id: format!("dbo.{view}").parse().unwrap(),
                        module: Box::new(pbps_model::Module {
                            kind: pbps_model::ModuleKind::View,
                            description: None,
                            definition: "SELECT 1 AS id".into(),
                            options: Default::default(),
                        }),
                    },
                ))],
            },
            latest.snapshot.ids.clone(),
        )
        .staged();
        let path = d.dir.join(format!("{view}.json"));
        std::fs::write(&path, serde_json::to_string_pretty(&plan).unwrap()).unwrap();
        let checksum = plan.wire_fingerprint();
        rt.block_on(async {
            let mut conn = connect_live(&connection).await.unwrap();
            let mut checkpoint = latest.snapshot.clone();
            checkpoint.kind = pbps_model::StateKind::Staged;
            checkpoint.plan_checksum = Some(checksum.clone());
            checkpoint.staged = Some(pbps_model::StagedProgress {
                completed: 0,
                total: 1,
                last_statement: String::new(),
            });
            pbps_mssql::state::record(&mut conn, &checkpoint)
                .await
                .unwrap();
        });
        d.run(&[
            "apply",
            "--db",
            &connection,
            "--plan",
            path.to_str().unwrap(),
            "--checksum",
            &checksum,
            "--staged",
            "--resume",
        ])
    };
    let refused = resume("Latin1_General_BIN2", "v_refused");
    assert_ne!(code(&refused), 0, "{}", stdout(&refused));
    assert!(
        stderr(&refused).contains("computed against `Latin1_General_BIN2`"),
        "{}",
        stderr(&refused)
    );
    ok(&resume("Latin1_General_CI_AS", "v_resumed"));
}

/// A table's clustered layout goes the whole way through the CLI (#1178):
/// `pull` declares it, `bootstrap` rebuilds it in an empty database, and a
/// second `pull` from there writes the same files. Moving it on an adopted,
/// populated table is a reviewed plan: gated as the key rebuild it is,
/// estimated as a rewrite, applied, and followed by an empty plan. A state
/// recorded without the layout — what a pre-#1178 reader wrote for a table
/// whose key it misread — is drift, not a plan against the wrong layout.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn a_clustered_layout_round_trips_and_moves_through_the_cli() {
    let server = std::env::var("PBPS_TEST_DB").expect("PBPS_TEST_DB is not set");
    let source = OwnDatabase::new(&server, "layout1178_src");
    let target = OwnDatabase::new(&server, "layout1178_dst");
    on_server(
        source.connection(),
        "CREATE TABLE dbo.h (id int NOT NULL CONSTRAINT pk_h PRIMARY KEY NONCLUSTERED, v int NULL);
         CREATE TABLE dbo.x (id int NOT NULL CONSTRAINT pk_x PRIMARY KEY NONCLUSTERED,
                             at datetime2 NOT NULL);
         CREATE CLUSTERED INDEX cx_x ON dbo.x (at);
         CREATE TABLE dbo.p (id int NOT NULL CONSTRAINT pk_p PRIMARY KEY, v int NULL);
         CREATE INDEX ix_p_v ON dbo.p (v);
         CREATE TABLE dbo.q (id int NOT NULL CONSTRAINT pk_q PRIMARY KEY,
                             p_id int NOT NULL CONSTRAINT fk_q_p REFERENCES dbo.p (id));
         INSERT dbo.p VALUES (1, 10), (2, 20), (3, 30);
         INSERT dbo.q VALUES (1, 1), (2, 3);",
    );
    let ok = |o: &Output| assert_eq!(code(o), 0, "{}{}", stdout(o), stderr(o));

    let d = Demo::new("layout1178");
    let o = d.run(&["pull", "--db", source.connection()]);
    ok(&o);
    assert!(!stderr(&o).contains("layout"), "{}", stderr(&o));
    let file = |d: &Demo, t: &str| {
        std::fs::read_to_string(d.dir.join(format!("schema/dbo.{t}.yml"))).unwrap()
    };
    assert!(
        file(&d, "h").contains("\nclustered: heap\n"),
        "{}",
        file(&d, "h")
    );
    assert!(
        file(&d, "x").contains("\nclustered: {index: cx_x}\n"),
        "{}",
        file(&d, "x")
    );
    assert!(!file(&d, "p").contains("clustered"), "{}", file(&d, "p"));
    d.commit();

    // Rebuilt from the files alone, and read back as the same files.
    ok(&d.run(&["bootstrap", "--db", target.connection()]));
    let again = Demo::new("layout1178-again");
    ok(&again.run(&["pull", "--db", target.connection()]));
    for t in ["h", "x", "p", "q"] {
        assert_eq!(file(&again, t), file(&d, t), "dbo.{t}");
    }

    // Adopt the source, then move p's clustered index from its key to ix_p_v.
    ok(&d.run(&["baseline", "--db", source.connection(), "--reason", "adopt"]));
    let path = d.dir.join("schema/dbo.p.yml");
    std::fs::write(
        &path,
        format!("{}\nclustered: {{index: ix_p_v}}\n", file(&d, "p")),
    )
    .unwrap();
    ok(&d.run(&["plan"]));
    d.commit();
    let plan = d.dir.join("plan.json");
    let o = d.run(&[
        "plan",
        "--db",
        source.connection(),
        "--out",
        plan.to_str().unwrap(),
    ]);
    ok(&o);
    let shown = stdout(&o);
    assert!(
        shown.contains("building `ix_p_v` as the clustered index"),
        "{shown}"
    );
    assert!(
        shown.contains("dropping the primary key (the clustered index"),
        "{shown}"
    );
    assert!(
        shown.contains("Lock: Sch-M; blocks reads and writes"),
        "{shown}"
    );
    let checksum = plan_checksum(&plan);
    let apply = |allow: &[&str]| {
        let mut args = vec![
            "apply",
            "--db",
            source.connection(),
            "--plan",
            plan.to_str().unwrap(),
            "--checksum",
            &checksum,
        ];
        args.extend_from_slice(allow);
        d.run(&args)
    };
    // The key is dropped and re-added, so the gate asks, and nothing ran.
    let refused = apply(&[]);
    assert_ne!(code(&refused), 0, "{}", stdout(&refused));
    assert!(
        stderr(&refused).contains("destructive"),
        "{}",
        stderr(&refused)
    );
    ok(&apply(&["--allow", "destructive", "--allow", "constraint"]));
    let o = d.run(&["plan", "--db", source.connection()]);
    ok(&o);
    assert!(stdout(&o).contains("No changes"), "{}", stdout(&o));

    // Every row, and the foreign key into the rebuilt key, survived.
    on_server(
        source.connection(),
        "IF (SELECT COUNT(*) FROM dbo.p) <> 3 OR (SELECT COUNT(*) FROM dbo.q) <> 2
             THROW 50000, 'rows lost', 1;
         IF (SELECT type FROM sys.indexes WHERE object_id = OBJECT_ID('dbo.p') AND name = 'ix_p_v') <> 1
             THROW 50000, 'ix_p_v is not clustered', 1;
         IF OBJECT_ID('dbo.fk_q_p', 'F') IS NULL THROW 50000, 'fk_q_p is gone', 1;",
    );

    // A recording without the layout, as a reader from before #1178 wrote
    // it for dbo.h, stops the next plan as drift, and `verify` names it.
    on_server(
        source.connection(),
        "UPDATE dbo.__pbps_state
            SET state_json = REPLACE(state_json, N',\"clustered\":\"heap\"', N'')
          WHERE id = (SELECT MAX(id) FROM dbo.__pbps_state);",
    );
    let o = d.run(&["plan", "--db", source.connection()]);
    assert_ne!(code(&o), 0, "{}", stdout(&o));
    assert!(
        stderr(&o).contains("has drifted"),
        "{}{}",
        stdout(&o),
        stderr(&o)
    );
    let o = d.run(&["verify", "--db", source.connection()]);
    let said = format!("{}{}", stdout(&o), stderr(&o));
    assert!(said.contains("dbo.h"), "{said}");
    assert!(!said.contains("dbo.p"), "{said}");
}

/// #1215: two names the plan adds are compared the way the database compares
/// them. `Ck_Name` on one table and `ck_name` on another are two names to
/// `validate`, which compares exactly, and one `sys.objects` name under a
/// case-insensitive collation, where the second `ADD CONSTRAINT` used to fail
/// at apply with Msg 2714. `plan --db` refuses that pair on such a database.
/// On a case-sensitive database they are two names, and the same plan plans
/// and applies.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn two_added_checks_one_name_under_the_collation_refuse_the_plan() {
    let server = std::env::var("PBPS_TEST_DB").expect("PBPS_TEST_DB is not set");
    let run = |case: &str, collation: Option<&str>| {
        let own = OwnDatabase::new(&server, &format!("planned_alike_{case}"));
        let connection = own.connection().to_owned();
        if let Some(collation) = collation {
            on_server(
                &connection,
                &format!("ALTER DATABASE CURRENT COLLATE {collation};"),
            );
        }
        on_server(
            &connection,
            "CREATE TABLE dbo.t (id int NOT NULL); CREATE TABLE dbo.u (id int NOT NULL);",
        );
        let d = Demo::new(&format!("planned-alike-{case}"));
        let o = d.run(&["pull", "--db", &connection]);
        assert_eq!(code(&o), 0, "{}", stderr(&o));
        d.commit();
        let o = d.run(&["baseline", "--db", &connection, "--reason", "adopt"]);
        assert_eq!(code(&o), 0, "{}", stderr(&o));
        for (table, check) in [("t", "Ck_Name"), ("u", "ck_name")] {
            std::fs::write(
                d.dir.join(format!("schema/dbo.{table}.yml")),
                format!(
                    "table: dbo.{table}\ncolumns:\n  id: {{type: int, nullable: false}}\n\
                     checks:\n  {check}: id > 0\n"
                ),
            )
            .unwrap();
        }
        let o = d.run(&["plan"]);
        assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
        d.commit();
        let plan = d.dir.join("plan.json");
        let o = d.run(&["plan", "--db", &connection, "--out", plan.to_str().unwrap()]);
        (own, d, plan, o)
    };

    let (_own, _d, plan, o) = run("ci", None);
    assert_eq!(code(&o), 1, "{}{}", stdout(&o), stderr(&o));
    let err = stderr(&o);
    assert!(err.contains("this plan puts check constraint"), "{err}");
    assert!(!plan.exists(), "a refused plan wrote {}", plan.display());

    let (own, d, plan, o) = run("cs", Some("Latin1_General_100_CS_AS"));
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let checksum = plan_checksum(&plan);
    let o = d.run(&[
        "apply",
        "--db",
        own.connection(),
        "--plan",
        plan.to_str().unwrap(),
        "--checksum",
        &checksum,
        "--allow",
        "constraint",
    ]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
}

/// #1600 review: a table hidden from this login is not recorded as missing.
/// `sys.tables` is filtered by metadata visibility, so under a `DENY VIEW
/// DEFINITION` on schema `other`, `other.t` reads as missing. A `baseline`
/// or a forced `snapshot` by that login is refused by name rather than
/// dropping the table's uid from the state, and the state keeps it.
/// Negative: a table really dropped from a schema the login can see is
/// recorded as missing, and the next plan creates it.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn a_hidden_table_is_not_recorded_as_missing() {
    let server = std::env::var("PBPS_TEST_DB").expect("PBPS_TEST_DB is not set");
    let own = OwnDatabase::new(&server, "hidden_missing");
    let login = format!("pbps_flow_hidden_missing_{}", std::process::id());
    // Not a secret: this login exists for one test inside a throwaway container.
    let password = "pbpsLeastPrivilege!1";
    on_server(
        &server,
        &format!(
            "IF SUSER_ID('{login}') IS NOT NULL DROP LOGIN [{login}]; \
             CREATE LOGIN [{login}] WITH PASSWORD = '{password}', CHECK_POLICY = OFF;"
        ),
    );
    on_server(
        own.connection(),
        &format!(
            "EXEC(N'CREATE SCHEMA other;'); CREATE TABLE other.t (id int); \
             CREATE TABLE dbo.keep (id int); \
             CREATE USER [{login}] FOR LOGIN [{login}]; \
             GRANT VIEW DEFINITION, SELECT, INSERT, UPDATE, DELETE, ALTER, REFERENCES \
                 ON SCHEMA::dbo TO [{login}]; \
             GRANT CREATE TABLE, VIEW DEFINITION TO [{login}]; \
             GRANT SELECT ON sys.sql_expression_dependencies TO [{login}]; \
             DENY VIEW DEFINITION ON SCHEMA::other TO [{login}];"
        ),
    );
    let d = Demo::new("hidden-missing");
    let o = d.run(&["pull", "--db", own.connection()]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    d.commit();
    let o = d.run(&["baseline", "--db", own.connection(), "--reason", "adopt"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let as_login = with_key(
        &with_key(own.connection(), "User Id", &login),
        "Password",
        password,
    );

    for args in [
        vec!["baseline", "--db", &as_login, "--reason", "as the login"],
        vec!["snapshot", "--db", &as_login, "--force"],
    ] {
        let o = d.run(&args);
        assert_ne!(code(&o), 0, "{args:?}: {}", stdout(&o));
        assert!(
            stderr(&o).contains("cannot record other.t as missing")
                && stderr(&o).contains("VIEW DEFINITION on schema other"),
            "{args:?}: {}",
            stderr(&o)
        );
    }
    // The state still holds `other.t`: nothing to create, nothing to drop.
    let o = d.run(&["plan", "--db", own.connection()]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    assert!(stdout(&o).contains("No changes"), "{}", stdout(&o));

    // Negative: dropped from a schema the login sees, `dbo.keep` is missing,
    // and the next plan creates it.
    on_server(own.connection(), "DROP TABLE dbo.keep;");
    on_server(
        own.connection(),
        &format!("REVOKE VIEW DEFINITION ON SCHEMA::other FROM [{login}];"),
    );
    let o = d.run(&["baseline", "--db", &as_login, "--reason", "keep dropped"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let o = d.run(&["plan", "--db", own.connection()]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    assert!(stdout(&o).contains("dbo.keep"), "{}", stdout(&o));
    drop_test_login(&server, &login);
}

/// #1606: a role hidden from this login is not recorded as missing.
/// `sys.database_principals` is filtered by metadata visibility, so under a
/// `DENY VIEW DEFINITION` on role `hidden_r`, the role reads as missing. A
/// `baseline` or a forced `snapshot` by that login is refused by name rather
/// than dropping the role's uid from the state, and the state keeps it.
/// Negative: a managed role really dropped by hand is recorded as missing,
/// the next plan creates it, and verify is clean after its apply.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn a_hidden_role_is_not_recorded_as_missing() {
    let server = std::env::var("PBPS_TEST_DB").expect("PBPS_TEST_DB is not set");
    let own = OwnDatabase::new(&server, "hidden_role");
    let login = format!("pbps_flow_hidden_role_{}", std::process::id());
    // Not a secret: this login exists for one test inside a throwaway container.
    let password = "pbpsLeastPrivilege!1";
    on_server(
        &server,
        &format!(
            "IF SUSER_ID('{login}') IS NOT NULL DROP LOGIN [{login}]; \
             CREATE LOGIN [{login}] WITH PASSWORD = '{password}', CHECK_POLICY = OFF;"
        ),
    );
    on_server(
        own.connection(),
        &format!(
            "CREATE TABLE dbo.keep (id int); CREATE ROLE hidden_r; CREATE ROLE dropped_r; \
             CREATE USER [{login}] FOR LOGIN [{login}]; \
             GRANT VIEW DEFINITION, SELECT, INSERT, UPDATE, DELETE, ALTER, REFERENCES \
                 ON SCHEMA::dbo TO [{login}]; \
             GRANT CREATE TABLE, VIEW DEFINITION TO [{login}]; \
             GRANT SELECT ON sys.sql_expression_dependencies TO [{login}]; \
             DENY VIEW DEFINITION ON ROLE::hidden_r TO [{login}];"
        ),
    );
    let d = Demo::new("hidden-role");
    let o = d.run(&["pull", "--db", own.connection()]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    d.commit();
    let o = d.run(&["baseline", "--db", own.connection(), "--reason", "adopt"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let as_login = with_key(
        &with_key(own.connection(), "User Id", &login),
        "Password",
        password,
    );

    for args in [
        vec!["baseline", "--db", &as_login, "--reason", "as the login"],
        vec!["snapshot", "--db", &as_login, "--force"],
    ] {
        let o = d.run(&args);
        assert_ne!(code(&o), 0, "{args:?}: {}", stdout(&o));
        assert!(
            stderr(&o).contains("cannot record role(s) hidden_r as missing"),
            "{args:?}: {}",
            stderr(&o)
        );
    }
    // The state still holds `hidden_r`: nothing to create, nothing to drop.
    let o = d.run(&["plan", "--db", own.connection()]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    assert!(stdout(&o).contains("No changes"), "{}", stdout(&o));

    // Negative: dropped by hand, `dropped_r` is missing, the next plan
    // creates it, and the database then verifies clean.
    on_server(
        own.connection(),
        &format!("DROP ROLE dropped_r; REVOKE VIEW DEFINITION ON ROLE::hidden_r FROM [{login}];"),
    );
    let o = d.run(&["baseline", "--db", &as_login, "--reason", "dropped by hand"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let plan = d.dir.join("plan.json");
    let o = d.run(&[
        "plan",
        "--db",
        own.connection(),
        "--out",
        plan.to_str().unwrap(),
    ]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    assert!(stdout(&o).contains("dropped_r"), "{}", stdout(&o));
    let checksum = plan_checksum(&plan);
    let o = d.run(&[
        "apply",
        "--db",
        own.connection(),
        "--plan",
        plan.to_str().unwrap(),
        "--checksum",
        &checksum,
    ]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    let o = d.run(&["verify", "--db", own.connection()]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    drop_test_login(&server, &login);
}

/// A recording asks about the missing tables before the missing roles. With a
/// table and a role both hidden from the login, the refusal an operator reads
/// names the table, and the role is not reached: one grant at a time, in the
/// order the remedy has always been given.
/// Negative: with the table visible again, the same commands refuse for the
/// role, so the role's question is still asked.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn a_hidden_table_is_refused_before_a_hidden_role() {
    let server = std::env::var("PBPS_TEST_DB").expect("PBPS_TEST_DB is not set");
    let own = OwnDatabase::new(&server, "hidden_both");
    let login = format!("pbps_flow_hidden_both_{}", std::process::id());
    // Not a secret: this login exists for one test inside a throwaway container.
    let password = "pbpsLeastPrivilege!1";
    on_server(
        &server,
        &format!(
            "IF SUSER_ID('{login}') IS NOT NULL DROP LOGIN [{login}]; \
             CREATE LOGIN [{login}] WITH PASSWORD = '{password}', CHECK_POLICY = OFF;"
        ),
    );
    on_server(
        own.connection(),
        &format!(
            "EXEC(N'CREATE SCHEMA other;'); CREATE TABLE other.t (id int); \
             CREATE TABLE dbo.keep (id int); CREATE ROLE hidden_r; \
             CREATE USER [{login}] FOR LOGIN [{login}]; \
             GRANT VIEW DEFINITION, SELECT, INSERT, UPDATE, DELETE, ALTER, REFERENCES \
                 ON SCHEMA::dbo TO [{login}]; \
             GRANT CREATE TABLE, VIEW DEFINITION TO [{login}]; \
             GRANT SELECT ON sys.sql_expression_dependencies TO [{login}]; \
             DENY VIEW DEFINITION ON SCHEMA::other TO [{login}]; \
             DENY VIEW DEFINITION ON ROLE::hidden_r TO [{login}];"
        ),
    );
    let d = Demo::new("hidden-both");
    let o = d.run(&["pull", "--db", own.connection()]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    d.commit();
    let o = d.run(&["baseline", "--db", own.connection(), "--reason", "adopt"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let as_login = with_key(
        &with_key(own.connection(), "User Id", &login),
        "Password",
        password,
    );
    let commands = || {
        [
            vec!["baseline", "--db", &as_login, "--reason", "as the login"],
            vec!["snapshot", "--db", &as_login, "--force"],
        ]
    };

    for args in commands() {
        let o = d.run(&args);
        assert_ne!(code(&o), 0, "{args:?}: {}", stdout(&o));
        assert!(
            stderr(&o).contains("cannot record other.t as missing")
                && !stderr(&o).contains("cannot record role(s)"),
            "{args:?}: {}",
            stderr(&o)
        );
    }

    // Negative: the table is visible again, and the role's question is asked.
    on_server(
        own.connection(),
        &format!("REVOKE VIEW DEFINITION ON SCHEMA::other FROM [{login}];"),
    );
    for args in commands() {
        let o = d.run(&args);
        assert_ne!(code(&o), 0, "{args:?}: {}", stdout(&o));
        assert!(
            stderr(&o).contains("cannot record role(s) hidden_r as missing"),
            "{args:?}: {}",
            stderr(&o)
        );
    }
    on_server(&server, &format!("DROP LOGIN [{login}];"));
}

/// #1192: metadata visibility filters `sys.objects`, so a sequence this login
/// is denied `VIEW DEFINITION` on returns no row and used to read as a free
/// name. A connected plan that cannot prove the schema it creates into fully
/// visible is refused by name, and no plan is written. Control: with the
/// `DENY` lifted, the same login sees the sequence and gets the ordinary
/// occupied-name refusal, so the read itself was never what failed; and a
/// schema `DENY` on `other`, which the plan creates nothing in, refuses
/// nothing. Under the `DENY`, a plan that drops a column and replaces a
/// check under the name this login sees it at plans: neither needs the read
/// to have missed nothing. A table in a schema whose name needs quoting,
/// `x]y`, plans.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn a_name_metadata_visibility_hides_is_not_read_as_free() {
    let server = std::env::var("PBPS_TEST_DB").expect("PBPS_TEST_DB is not set");
    let own = OwnDatabase::new(&server, "hidden_occupant");
    let login = format!("pbps_flow_hidden_{}", std::process::id());
    // Not a secret: this login exists for one test inside a throwaway container.
    let password = "pbpsLeastPrivilege!1";
    on_server(
        &server,
        &format!(
            "IF SUSER_ID('{login}') IS NOT NULL DROP LOGIN [{login}]; \
             CREATE LOGIN [{login}] WITH PASSWORD = '{password}', CHECK_POLICY = OFF;"
        ),
    );
    on_server(
        own.connection(),
        &format!(
            "EXEC(N'CREATE SCHEMA other;'); EXEC(N'CREATE SCHEMA [x]]y];'); CREATE TABLE dbo.keep (id int, old int, CONSTRAINT ck_keep CHECK (id > 0)); \
             CREATE SEQUENCE dbo.s; \
             CREATE USER [{login}] FOR LOGIN [{login}]; \
             GRANT VIEW DEFINITION, SELECT, INSERT, UPDATE, DELETE, ALTER, REFERENCES \
                 ON SCHEMA::dbo TO [{login}]; \
             GRANT CREATE TABLE, VIEW DEFINITION TO [{login}]; \
             GRANT SELECT ON sys.sql_expression_dependencies TO [{login}]; \
             DENY VIEW DEFINITION ON SCHEMA::other TO [{login}];"
        ),
    );
    let d = Demo::new("hidden-occupant");
    let o = d.run(&["pull", "--db", own.connection()]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    d.commit();
    let o = d.run(&["baseline", "--db", own.connection(), "--reason", "adopt"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let as_login = with_key(
        &with_key(own.connection(), "User Id", &login),
        "Password",
        password,
    );
    let plan = d.dir.join("plan.json");

    // `HAS_PERMS_BY_NAME` parses the schema it is given, so `x]y` has to be
    // asked for quoted (review of #1360). Applied, so the plans below do not
    // carry it.
    std::fs::write(
        d.dir.join("schema/x_y.yml"),
        "table: \"x]y.t\"\ncolumns:\n  id: {type: int}\n",
    )
    .unwrap();
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();
    let o = d.run(&["plan", "--db", &as_login, "--out", plan.to_str().unwrap()]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    let checksum = plan_checksum(&plan);
    let o = d.run(&[
        "apply",
        "--db",
        own.connection(),
        "--plan",
        plan.to_str().unwrap(),
        "--checksum",
        &checksum,
    ]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    std::fs::remove_file(&plan).unwrap();

    on_server(
        own.connection(),
        &format!("DENY VIEW DEFINITION ON OBJECT::dbo.s TO [{login}];"),
    );

    // Neither dropping `dbo.keep.old`, which claims no name, nor replacing
    // `ck_keep` under its own name, which this login sees there, needs the
    // read to have missed nothing, so the DENY on `dbo.s` refuses neither
    // (review of #1360).
    std::fs::write(
        d.dir.join("schema/dbo.keep.yml"),
        "table: dbo.keep\ncolumns:\n  id:\n    type: int\nchecks:\n  ck_keep: id > 1\n",
    )
    .unwrap();
    let o = d.run(&["drop", "dbo.keep.old", "--reason", "retired"]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    d.commit();
    let o = d.run(&["plan", "--db", &as_login, "--out", plan.to_str().unwrap()]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    assert!(stdout(&o).contains("ck_keep"), "{}", stdout(&o));
    assert!(plan.exists(), "{}", stderr(&o));
    std::fs::remove_file(&plan).unwrap();

    std::fs::write(
        d.dir.join("schema/dbo.s.yml"),
        "table: dbo.s\ncolumns:\n  id: {type: int}\n",
    )
    .unwrap();
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();

    let o = d.run(&["plan", "--db", &as_login, "--out", plan.to_str().unwrap()]);
    assert_eq!(code(&o), 1, "{}{}", stdout(&o), stderr(&o));
    let err = stderr(&o);
    assert!(
        err.contains("cannot prove the names this plan creates are free"),
        "{err}"
    );
    assert!(!plan.exists(), "a refused plan wrote {}", plan.display());

    on_server(
        own.connection(),
        &format!("REVOKE VIEW DEFINITION ON OBJECT::dbo.s FROM [{login}];"),
    );
    let o = d.run(&["plan", "--db", &as_login, "--out", plan.to_str().unwrap()]);
    assert_eq!(code(&o), 1, "{}{}", stdout(&o), stderr(&o));
    let err = stderr(&o);
    assert!(err.contains("already has sequence object `dbo.s`"), "{err}");
    assert!(!plan.exists(), "a refused plan wrote {}", plan.display());

    on_server(own.connection(), &format!("DROP USER [{login}];"));
    drop_test_login(&server, &login);
}

/// A sequence or a synonym already at the name of a table this plan creates
/// refuses the plan by name, and no plan is written (#1077). SQL Server keeps
/// tables, views, routines, sequences, synonyms and constraints in one
/// `sys.objects` namespace per schema, so the `CREATE TABLE` used to reach
/// apply and fail there with Msg 2714. Control: the same table at a free
/// name plans and applies.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn a_sequence_or_synonym_at_a_new_tables_name_refuses_the_plan() {
    let server = std::env::var("PBPS_TEST_DB").expect("PBPS_TEST_DB is not set");
    let own = OwnDatabase::new(&server, "object_namespace_occupant");
    let connection = own.connection();
    on_server(
        connection,
        "CREATE TABLE dbo.keep (id int, c int CONSTRAINT x DEFAULT 0); \
         CREATE TABLE dbo.keeptwo (id int, c int CONSTRAINT DF_pbps_keeptwo_c DEFAULT 0); \
         CREATE TABLE dbo.chain (id int, a int CONSTRAINT DF_pbps_chain_a DEFAULT 0, \
             b int CONSTRAINT DF_pbps_chain_b DEFAULT 1); \
         CREATE TABLE dbo.mv (id int, c int CONSTRAINT DF_pbps_mv_c DEFAULT 0); \
         CREATE SEQUENCE dbo.s; \
         CREATE SYNONYM dbo.y FOR dbo.keep;",
    );
    // Each case from a fresh project, so one case's ids file names nothing
    // the next one has to decide about.
    let adopted = |case: &str| {
        let d = Demo::new(&format!("object-namespace-occupant-{case}"));
        let o = d.run(&["pull", "--db", connection]);
        assert_eq!(code(&o), 0, "{}", stderr(&o));
        d.commit();
        let o = d.run(&["baseline", "--db", connection, "--reason", "adopt"]);
        assert_eq!(code(&o), 0, "{}", stderr(&o));
        d
    };
    let declare = |d: &Demo, name: &str| {
        std::fs::write(
            d.dir.join(format!("schema/dbo.{name}.yml")),
            format!("table: dbo.{name}\ncolumns:\n  id: {{type: int}}\n"),
        )
        .unwrap();
        let o = d.run(&["plan"]);
        assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
        d.commit();
        d.dir.join("plan.json")
    };
    for (name, kind) in [("s", "sequence object `dbo.s`"), ("y", "synonym `dbo.y`")] {
        let d = adopted(name);
        let plan = declare(&d, name);
        let o = d.run(&["plan", "--db", connection, "--out", plan.to_str().unwrap()]);
        assert_eq!(code(&o), 1, "{}{}", stdout(&o), stderr(&o));
        let err = stderr(&o);
        assert!(err.contains(&format!("already has {kind}")), "{err}");
        assert!(!plan.exists(), "a refused plan wrote {}", plan.display());
    }

    let apply = |d: &Demo, plan: &std::path::Path, allow: &[&str]| {
        let checksum = plan_checksum(plan);
        let mut args = vec![
            "apply",
            "--db",
            connection,
            "--plan",
            plan.to_str().unwrap(),
            "--checksum",
            &checksum,
        ];
        args.extend_from_slice(allow);
        let o = d.run(&args);
        assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    };
    let d = adopted("free");
    let plan = declare(&d, "free");
    let o = d.run(&["plan", "--db", connection, "--out", plan.to_str().unwrap()]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    apply(&d, &plan, &[]);

    // A default goes with the column the same revision drops, which runs
    // before the table is created: its name is free for the table, a valid
    // plan, and applied (#1147 review).
    let d = adopted("dropped-default");
    std::fs::write(
        d.dir.join("schema/dbo.keep.yml"),
        "table: dbo.keep\ncolumns:\n  id: {type: int}\n",
    )
    .unwrap();
    let o = d.run(&["drop", "dbo.keep.c", "--reason", "free the default's name"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let plan = declare(&d, "x");
    let o = d.run(&["plan", "--db", connection, "--out", plan.to_str().unwrap()]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    apply(&d, &plan, &["--allow", "destructive"]);

    // A generated default the same revision's column rename moves to the new
    // column's name, which runs before the table is created: its old name is
    // free for the table (#1147 review).
    let d = adopted("moved-default");
    let path = d.dir.join("schema/dbo.keeptwo.yml");
    let pulled = std::fs::read_to_string(&path).unwrap();
    let renamed = pulled.replacen("\n  c:\n", "\n  d:\n    renamed_from: c\n", 1);
    assert_ne!(renamed, pulled, "{pulled}");
    std::fs::write(&path, renamed).unwrap();
    let plan = declare(&d, "DF_pbps_keeptwo_c");
    let o = d.run(&["plan", "--db", connection, "--out", plan.to_str().unwrap()]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    apply(&d, &plan, &["--allow", "rename"]);

    // A rename chain across two revisions the environment skipped, `b -> c`
    // then `a -> b`: the plan moves `b`'s default to `c` before `a`'s
    // arrives at `b`, so `a`'s old default name is free for the table too
    // (#1147 review).
    // Names the plan moves into are taken too (#1153): a generated default a
    // column rename moves onto a declared table's name is refused by name,
    // and no plan is written. (A declared check a transfer carries into a
    // declared table's schema never gets here: validation refuses the two
    // names offline.)
    let refused_with = |d: &Demo, name: &str, expected: &str| {
        let plan = declare(d, name);
        let o = d.run(&["plan", "--db", connection, "--out", plan.to_str().unwrap()]);
        assert_eq!(code(&o), 1, "{}{}", stdout(&o), stderr(&o));
        assert!(stderr(&o).contains(expected), "{}", stderr(&o));
        assert!(!plan.exists(), "a refused plan wrote {}", plan.display());
    };
    let d = adopted("moved-into");
    let path = d.dir.join("schema/dbo.mv.yml");
    let pulled = std::fs::read_to_string(&path).unwrap();
    std::fs::write(
        &path,
        pulled.replacen("\n  c:\n", "\n  d:\n    renamed_from: c\n", 1),
    )
    .unwrap();
    refused_with(
        &d,
        "DF_pbps_mv_d",
        "this plan puts default constraint `dbo.DF_pbps_mv_d` on `dbo.mv` there first",
    );
    let d = adopted("default-chain");
    let path = d.dir.join("schema/dbo.chain.yml");
    let pulled = std::fs::read_to_string(&path).unwrap();
    let first = pulled.replacen("\n  b:\n", "\n  c:\n    renamed_from: b\n", 1);
    assert_ne!(first, pulled, "{pulled}");
    std::fs::write(&path, &first).unwrap();
    let o = d.run(&["plan"]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    d.commit();
    let second = first.replace("    renamed_from: b\n", "").replacen(
        "\n  a:\n",
        "\n  b:\n    renamed_from: a\n",
        1,
    );
    std::fs::write(&path, second).unwrap();
    let plan = declare(&d, "DF_pbps_chain_a");
    let o = d.run(&["plan", "--db", connection, "--out", plan.to_str().unwrap()]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    apply(&d, &plan, &["--allow", "rename"]);
}

// ---- pull (the paths that need no database) ----

/// pull must never clobber an existing project by accident: the connection is
/// not even attempted when declarations are already there.
#[test]
fn pull_refuses_to_overwrite_existing_declarations() {
    let d = Demo::new("pull-refuse");
    d.table(ONE_COLUMN);
    let o = d.run(&[
        "pull",
        "--db",
        "Server=nowhere.invalid,1433;Database=x;User Id=u;Password=p",
    ]);
    assert_eq!(code(&o), 1);
    let err = stderr(&o);
    assert!(err.contains("already has declarations"), "{err}");
    assert!(err.contains("--force"), "{err}");
    // Refusal happened before any connection attempt.
    assert!(!err.contains("nowhere.invalid"), "{err}");
}

/// An ids file that names only roles is identity state too: a role-only
/// project whose declaration directory is empty (a role file deleted by
/// mistake, say) must not have its `r_` mapping replaced by an unforced pull.
#[test]
fn pull_refuses_to_overwrite_role_identities() {
    let d = Demo::new("pull-refuse-roles");
    let mut ids = pbps_model::IdsFile::default();
    ids.roles
        .insert("r_aaaaaa".parse().unwrap(), "app_reader".into());
    crate::idtree::write(&d.dir, &ids);
    let o = d.run(&[
        "pull",
        "--db",
        "Server=nowhere.invalid,1433;Database=x;User Id=u;Password=p",
    ]);
    assert_eq!(code(&o), 1, "{}{}", stdout(&o), stderr(&o));
    let err = stderr(&o);
    assert!(err.contains("already has declarations"), "{err}");
    assert!(!err.contains("nowhere.invalid"), "{err}");
}

/// A `postgres` project is served by the binary: `validate` checks the
/// declarations against that dialect's own type catalogue, so a SQL Server
/// spelling is refused by name and a PostgreSQL one passes. Until Phase 5
/// step 10 wired the seam, the same project was refused outright as "not
/// implemented yet" (DECISIONS 417).
#[test]
fn a_postgres_project_is_validated_against_the_postgres_catalogue() {
    let d = Demo::new("pg-validate");
    std::fs::write(d.dir.join("pbps.yml"), "dialect: postgres\n").unwrap();
    std::fs::write(
        d.dir.join("schema/app.t.yml"),
        "table: app.t\ncolumns:\n  id: {type: bigint, nullable: false}\n  n: {type: nvarchar(50)}\n",
    )
    .unwrap();
    let o = d.run(&["validate"]);
    assert_eq!(code(&o), FINDING, "{}{}", stdout(&o), stderr(&o));
    let err = stderr(&o);
    assert!(err.contains("postgres has no type `nvarchar(50)`"), "{err}");
    assert!(!err.contains("not implemented"), "{err}");

    std::fs::write(
        d.dir.join("schema/app.t.yml"),
        "table: app.t\ncolumns:\n  id: {type: bigint, nullable: false}\n  n: {type: varchar(50)}\n",
    )
    .unwrap();
    let o = d.run(&["validate", "--format", "json"]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    let v: serde_json::Value = serde_json::from_str(&stdout(&o))
        .unwrap_or_else(|e| panic!("stdout was not JSON ({e}): {}", stdout(&o)));
    assert_eq!(v["result"], "ok", "{v}");
    assert_eq!(v["data"]["dialect"], "postgres", "{v}");
}

/// The loader holds a qualified reference; its dialect decides whether that
/// capability exists. SQL Server's refusal names the type (#1523).
#[test]
fn references_are_admitted_on_postgres_and_refused_by_name_on_sql_server() {
    let d = Demo::new("user-type-reference");
    std::fs::write(d.dir.join("pbps.yml"), "dialect: postgres\n").unwrap();
    std::fs::write(
        d.dir.join("schema/app.t.yml"),
        "table: app.t\ncolumns:\n  id: {type: bigint, nullable: false}\n  mood: {type: APP.Mood}\n  moods: {type: '\"App\".\"Mood\"[]'}\n",
    )
    .unwrap();
    let o = d.run(&["validate"]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));

    // SQL Server refuses the same declaration with its own wording.
    std::fs::write(d.dir.join("pbps.yml"), "dialect: mssql\n").unwrap();
    std::fs::write(
        d.dir.join("schema/app.t.yml"),
        "table: app.t\ncolumns:\n  id: {type: bigint, nullable: false}\n  phone: {type: dbo.Phone}\n",
    )
    .unwrap();
    let o = d.run(&["validate"]);
    assert_eq!(code(&o), FINDING, "{}{}", stdout(&o), stderr(&o));
    let err = stderr(&o);
    assert!(
        err.contains("mssql: `dbo.phone` names a user-defined type")
            && err.contains("references to user-defined types are not supported;"),
        "{err}"
    );

    // A shape no dialect could read is the loader's, and says why.
    std::fs::write(
        d.dir.join("schema/app.t.yml"),
        "table: app.t\ncolumns:\n  id: {type: bigint, nullable: false}\n  phone: {type: a.b.c}\n",
    )
    .unwrap();
    let o = d.run(&["validate"]);
    assert_ne!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    let err = stderr(&o);
    assert!(err.contains("a name of three parts"), "{err}");
}

/// The identifier limit is an engine's, not the loader's (#2021): a type
/// reference whose part is 64 to 128 units loads in either project, and each
/// dialect refuses it in its own words. PostgreSQL names the length, which the
/// server would truncate without an error; SQL Server names the reference,
/// which it does not take, and says nothing of PostgreSQL.
#[test]
fn a_long_type_reference_is_refused_by_the_dialect_in_its_own_words() {
    let d = Demo::new("user-type-reference-length");
    let long = "p".repeat(100);
    let table = |ty: &str| {
        format!(
            "table: app.t\ncolumns:\n  id: {{type: bigint, nullable: false}}\n  c: {{type: {ty}}}\n"
        )
    };
    std::fs::write(d.dir.join("pbps.yml"), "dialect: postgres\n").unwrap();
    std::fs::write(
        d.dir.join("schema/app.t.yml"),
        table(&format!("dbo.{long}")),
    )
    .unwrap();
    let o = d.run(&["validate"]);
    assert_eq!(code(&o), FINDING, "{}{}", stdout(&o), stderr(&o));
    let err = stderr(&o);
    assert!(
        err.contains("whose name is 100 bytes")
            && err.contains("PostgreSQL keeps 63 bytes of an identifier"),
        "{err}"
    );
    assert!(!err.contains("not supported yet"), "{err}");
    assert!(!err.contains("not a user-defined type reference"), "{err}");

    std::fs::write(d.dir.join("pbps.yml"), "dialect: mssql\n").unwrap();
    let o = d.run(&["validate"]);
    assert_eq!(code(&o), FINDING, "{}{}", stdout(&o), stderr(&o));
    let err = stderr(&o);
    assert!(
        err.contains("references to user-defined types are not supported;"),
        "{err}"
    );
    assert!(
        !err.contains("PostgreSQL") && !err.contains("truncat"),
        "{err}"
    );
    assert!(!err.contains("not a user-defined type reference"), "{err}");

    // Negative: a shape no dialect could read is still the loader's refusal,
    // however long its parts are.
    std::fs::write(
        d.dir.join("schema/app.t.yml"),
        table(&format!("{long}.{long}.{long}")),
    )
    .unwrap();
    let o = d.run(&["validate"]);
    assert_ne!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    assert!(
        stderr(&o).contains("a name of three parts"),
        "{}",
        stderr(&o)
    );
}

/// A connected command on a `postgres` project reaches the connection: what
/// stops it is the target, reported in the envelope as an unreachable
/// environment, and never the dialect.
#[test]
fn a_connected_command_on_a_postgres_project_reaches_the_connection() {
    let d = Demo::new("pg-connect");
    std::fs::write(d.dir.join("pbps.yml"), "dialect: postgres\n").unwrap();
    let o = d.run(&["pull", "--db", "Server=x;Database=y"]);
    assert_eq!(code(&o), 1, "{}{}", stdout(&o), stderr(&o));
    let err = stderr(&o);
    assert!(err.contains("cannot connect"), "{err}");
    assert!(!err.contains("only implemented for"), "{err}");

    d.table("table: app.t\ncolumns:\n  id: {type: bigint, nullable: false}\n");
    let o = d.run(&["verify", "--db", "Server=x;Database=y", "--format", "json"]);
    assert_eq!(code(&o), 1, "{}", stderr(&o));
    let v: serde_json::Value = serde_json::from_str(&stdout(&o))
        .unwrap_or_else(|e| panic!("stdout was not JSON ({e}): {}", stdout(&o)));
    assert_eq!(v["command"], "verify");
    assert_eq!(v["result"], "unanswerable");
    assert_eq!(v["findings"][0]["id"], "environment.unreachable", "{v}");
}

/// A plan computed for `postgres` is explained like any other: the file half
/// of `explain` needs the dialect only to name it, and a plan for the second
/// engine used to be refused as one this build cannot explain.
#[test]
fn explain_reads_a_plan_computed_for_postgres() {
    let d = Demo::new("pg-explain");
    std::fs::write(d.dir.join("pbps.yml"), "dialect: postgres\n").unwrap();
    std::fs::write(
        d.dir.join("schema/app.t.yml"),
        "table: app.t\ncolumns:\n  id: {type: bigint, nullable: false}\n",
    )
    .unwrap();
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();
    std::fs::write(
        d.dir.join("schema/app.t.yml"),
        "table: app.t\ncolumns:\n  id: {type: bigint, nullable: false}\n  n: {type: varchar(50)}\n",
    )
    .unwrap();
    let plan = d.dir.join("pg.json");
    let o = d.run(&["plan", "--out", plan.to_str().unwrap()]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));

    let o = d.run(&[
        "explain",
        "--plan",
        plan.to_str().unwrap(),
        "--format",
        "json",
    ]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    let v: serde_json::Value = serde_json::from_str(&stdout(&o))
        .unwrap_or_else(|e| panic!("stdout was not JSON ({e}): {}", stdout(&o)));
    assert_eq!(v["result"], "ok", "{v}");
    assert_eq!(v["data"]["dialect"], "postgres", "{v}");
    assert_eq!(v["data"]["change_count"], 1, "{v}");
}

// ---- Saved-plan dialect and optional environment agreement ----

fn explain_dialect_plan(d: &Demo, dialect: &str) -> PathBuf {
    let path = write_plan(d, "dialect.json", "transactional");
    let mut plan: pbps_model::SavedPlan =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    plan.dialect = dialect.to_owned();
    std::fs::write(&path, serde_json::to_vec_pretty(&plan).unwrap()).unwrap();
    path
}

/// Count real TCP arrivals, then close each socket so a wrong connection does
/// not hang waiting for a database handshake. Matching targets below prove the
/// listener can observe both drivers; a diagnostic string alone cannot do so.
fn explain_connection_attempts(run: impl FnOnce(u16) -> Output) -> (Output, usize) {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    listener.set_nonblocking(true).unwrap();
    let (stop, stopped) = std::sync::mpsc::channel::<()>();
    let server = std::thread::spawn(move || {
        let mut attempts = 0;
        loop {
            match listener.accept() {
                Ok((socket, _)) => {
                    attempts += 1;
                    drop(socket);
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    // Drain arrivals before checking stop: a client can close
                    // quickly enough to finish before this thread is scheduled.
                    if !matches!(
                        stopped.try_recv(),
                        Err(std::sync::mpsc::TryRecvError::Empty)
                    ) {
                        return attempts;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
                Err(e) => panic!("connection witness failed: {e}"),
            }
        }
    });
    let output = run(port);
    drop(stop);
    (output, server.join().unwrap())
}

fn explain_dialect_connection(dialect: &str, port: u16) -> String {
    match dialect {
        "mssql" => format!(
            "Server=127.0.0.1,{port};Database=explain;User Id=u;Password=explain-secret;TrustServerCertificate=true"
        ),
        "postgres" => format!(
            "host=127.0.0.1 port={port} dbname=explain user=u password=explain-secret sslmode=disable connect_timeout=2"
        ),
        _ => panic!("the network controls exercise the two supported drivers"),
    }
}

#[test]
fn explain_dialects_refuse_mismatched_environments_without_connecting() {
    // Network-server dialect pairs (`explain_dialect_connection` opens a TCP listener;
    // SQLite cross-engine refusals are covered in `tests/flow_sqlite.rs`).
    for (plan_dialect, environment_dialect) in [("mssql", "postgres"), ("postgres", "mssql")] {
        let d = Demo::new(&format!("explain-dialects-mismatch-{plan_dialect}"));
        let plan = explain_dialect_plan(&d, plan_dialect);
        for format in ["text", "json"] {
            let (out, attempts) = explain_connection_attempts(|port| {
                let connection = explain_dialect_connection(environment_dialect, port);
                std::fs::write(
                    d.dir.join("pbps.yml"),
                    format!("dialect: {environment_dialect}\nenvironments:\n  wrong_engine:\n    url_env: PBPS_EXPLAIN_DIALECT_TARGET\n"),
                )
                .unwrap();
                Command::new(BIN)
                    .arg("--project")
                    .arg(&d.dir)
                    .env("PBPS_EXPLAIN_DIALECT_TARGET", &connection)
                    .args([
                        "explain",
                        "--plan",
                        plan.to_str().unwrap(),
                        "--env",
                        "wrong_engine",
                        "--format",
                        format,
                    ])
                    .output()
                    .unwrap()
            });
            let text = stdout(&out);
            assert_eq!(code(&out), 0, "{text}{}", stderr(&out));
            assert_eq!(
                attempts, 0,
                "a mismatched environment was contacted: {text}"
            );
            assert!(text.contains("dialect mismatch"), "{text}");
            assert!(text.contains("was not queried"), "{text}");
            assert!(
                text.contains("Mssql") && text.contains("Postgres"),
                "{text}"
            );
            assert!(!text.contains("explain-secret"), "{text}");
            assert!(stderr(&out).is_empty(), "{}", stderr(&out));
            let approval = if format == "json" {
                let report: serde_json::Value = serde_json::from_str(&text).unwrap();
                assert_eq!(report["command"], "explain", "{report}");
                assert_eq!(report["data"]["dialect"], plan_dialect, "{report}");
                assert_eq!(report["data"]["applyable"], true, "{report}");
                assert_eq!(report["data"]["checksum"], plan_checksum(&plan), "{report}");
                assert_eq!(
                    report["data"]["target"]["environment"], "wrong_engine",
                    "{report}"
                );
                assert_eq!(
                    report["data"]["target"]["state"], "unconfigured",
                    "{report}"
                );
                assert!(
                    report["findings"].as_array().unwrap().iter().any(|f| {
                        f["id"] == "target.not-ready"
                            && f["message"].as_str().unwrap().contains("dialect mismatch")
                    }),
                    "{report}"
                );
                report["data"]["approve_with"].as_str().unwrap().to_owned()
            } else {
                assert!(
                    text.contains(&format!("dialect     {plan_dialect}")),
                    "{text}"
                );
                assert!(
                    text.contains("What it changes") && text.contains(&plan_checksum(&plan)),
                    "{text}"
                );
                text.lines()
                    .find(|l| l.trim_start().starts_with("pbps apply"))
                    .unwrap()
                    .to_owned()
            };
            assert!(approval.contains("--env \"<environment>\""), "{approval}");
            assert!(!approval.contains("wrong_engine"), "{approval}");
        }
    }
}

/// #562: the same mismatch with the environment's secret unset. The project
/// still names the environment's engine, so the explanation reports the
/// mismatch and keeps the environment out of the approval command, rather
/// than calling it merely unconfigured and offering `--env wrong_engine`.
/// Controls: a matching engine with the secret unset, an unknown environment
/// and no project at all keep their file-only behavior.
#[test]
fn explain_dialects_refuse_a_mismatched_environment_whose_secret_is_unset() {
    let explain = |d: &Demo, plan: &std::path::Path, env: &str, format: &str| {
        Command::new(BIN)
            .arg("--project")
            .arg(&d.dir)
            .env_remove("PBPS_EXPLAIN_UNSET_TARGET")
            .args([
                "explain",
                "--plan",
                plan.to_str().unwrap(),
                "--env",
                env,
                "--format",
                format,
            ])
            .output()
            .unwrap()
    };
    let approval = |out: &Output, format: &str| -> String {
        let text = stdout(out);
        if format == "json" {
            let report: serde_json::Value = serde_json::from_str(&text).unwrap();
            report["data"]["approve_with"].as_str().unwrap().to_owned()
        } else {
            text.lines()
                .find(|l| l.trim_start().starts_with("pbps apply"))
                .unwrap()
                .to_owned()
        }
    };
    // Network-server dialect pairs; SQLite cross-engine cases are in `tests/flow_sqlite.rs`.
    for (plan_dialect, other) in [("mssql", "postgres"), ("postgres", "mssql")] {
        let d = Demo::new(&format!("explain-unset-{plan_dialect}"));
        let plan = explain_dialect_plan(&d, plan_dialect);
        for (project_dialect, mismatched) in [(other, true), (plan_dialect, false)] {
            std::fs::write(
                d.dir.join("pbps.yml"),
                format!(
                    "dialect: {project_dialect}\nenvironments:\n  target:\n    url_env: PBPS_EXPLAIN_UNSET_TARGET\n"
                ),
            )
            .unwrap();
            for format in ["text", "json"] {
                let out = explain(&d, &plan, "target", format);
                let text = stdout(&out);
                assert_eq!(code(&out), 0, "{text}{}", stderr(&out));
                let approve = approval(&out, format);
                if mismatched {
                    assert!(text.contains("dialect mismatch"), "{text}");
                    assert!(text.contains("was not queried"), "{text}");
                    assert!(approve.contains("--env \"<environment>\""), "{approve}");
                    assert!(!approve.contains("--env target "), "{approve}");
                } else {
                    // The matching engine keeps its current shape: unconfigured,
                    // and still the environment to approve against.
                    assert!(!text.contains("dialect mismatch"), "{text}");
                    assert!(text.contains("PBPS_EXPLAIN_UNSET_TARGET"), "{text}");
                    assert!(approve.contains("--env target "), "{approve}");
                }
            }
        }
        // An environment the project does not configure knows no engine.
        for format in ["text", "json"] {
            let out = explain(&d, &plan, "nosuch", format);
            assert!(
                !stdout(&out).contains("dialect mismatch"),
                "{}",
                stdout(&out)
            );
        }
        // And neither does a directory with no project.
        std::fs::remove_file(d.dir.join("pbps.yml")).unwrap();
        for format in ["text", "json"] {
            let out = explain(&d, &plan, "target", format);
            assert!(
                !stdout(&out).contains("dialect mismatch"),
                "{}",
                stdout(&out)
            );
        }
    }
}

#[test]
fn explain_dialects_keep_matching_and_bare_targets_connectable() {
    // Network-server dialects only (`explain_dialect_connection` speaks TCP).
    for dialect in ["mssql", "postgres"] {
        let d = Demo::new(&format!("explain-dialects-connect-{dialect}"));
        let plan = explain_dialect_plan(&d, dialect);
        for bare in [false, true] {
            for format in ["text", "json"] {
                let (out, attempts) = explain_connection_attempts(|port| {
                    let connection = explain_dialect_connection(dialect, port);
                    // A bare --db must use the plan even beside a project that
                    // names the other engine. --env must use a matching one.
                    let project_dialect = if bare {
                        if dialect == "mssql" {
                            "postgres"
                        } else {
                            "mssql"
                        }
                    } else {
                        dialect
                    };
                    std::fs::write(
                        d.dir.join("pbps.yml"),
                        format!("dialect: {project_dialect}\nenvironments:\n  matching_engine:\n    url_env: PBPS_EXPLAIN_DIALECT_TARGET\n"),
                    ).unwrap();
                    let (flag, target) = if bare {
                        ("--db", connection.as_str())
                    } else {
                        ("--env", "matching_engine")
                    };
                    Command::new(BIN)
                        .arg("--project")
                        .arg(&d.dir)
                        .env("PBPS_EXPLAIN_DIALECT_TARGET", &connection)
                        .args([
                            "explain",
                            "--plan",
                            plan.to_str().unwrap(),
                            flag,
                            target,
                            "--format",
                            format,
                        ])
                        .output()
                        .unwrap()
                });
                let text = stdout(&out);
                assert_eq!(code(&out), 0, "{text}{}", stderr(&out));
                assert!(
                    attempts > 0,
                    "the matching driver never reached the witness: {text}"
                );
                assert!(text.contains("unreachable"), "{text}");
                assert!(!text.contains("dialect mismatch"), "{text}");
                assert!(!text.contains("explain-secret"), "{text}");
                let approval = if format == "json" {
                    let report: serde_json::Value = serde_json::from_str(&text).unwrap();
                    assert_eq!(report["data"]["dialect"], dialect, "{report}");
                    assert_eq!(report["data"]["target"]["state"], "unreachable", "{report}");
                    report["data"]["approve_with"].as_str().unwrap().to_owned()
                } else {
                    text.lines()
                        .find(|l| l.trim_start().starts_with("pbps apply"))
                        .unwrap()
                        .to_owned()
                };
                let expected = if bare {
                    "--env \"<environment>\""
                } else {
                    "--env matching_engine"
                };
                assert!(approval.contains(expected), "{approval}");
            }
        }
    }
}

#[test]
fn explain_dialects_accept_every_configured_name_and_reject_unknown_plans() {
    let d = Demo::new("explain-dialects-names");
    std::fs::remove_file(d.dir.join("pbps.yml")).unwrap();
    // Enumerate the configuration's actual names instead of maintaining a
    // second support list that could miss a future configured dialect (#310).
    let schema = serde_json::to_value(schemars::schema_for!(pbps_config::DialectName)).unwrap();
    let names = schema["enum"].as_array().unwrap();
    assert!(!names.is_empty());
    for name in names {
        let dialect = name.as_str().unwrap();
        let plan = explain_dialect_plan(&d, dialect);
        for format in ["text", "json"] {
            let out = d.run(&[
                "explain",
                "--plan",
                plan.to_str().unwrap(),
                "--format",
                format,
            ]);
            let text = stdout(&out);
            assert_eq!(code(&out), 0, "{dialect}: {text}{}", stderr(&out));
            assert!(stderr(&out).is_empty());
            if format == "json" {
                let report: serde_json::Value = serde_json::from_str(&text).unwrap();
                assert_eq!(report["data"]["dialect"], dialect, "{report}");
                assert_eq!(report["data"]["checksum"], plan_checksum(&plan), "{report}");
                assert!(report["data"].get("target").is_none(), "{report}");
            } else {
                assert!(text.contains(&format!("dialect     {dialect}")), "{text}");
                assert!(text.contains("Not checked"), "{text}");
            }
        }
    }
    for dialect in ["unknown-engine", "MSSQL", "postgres ", ""] {
        let plan = explain_dialect_plan(&d, dialect);
        for format in ["text", "json"] {
            let out = d.run(&[
                "explain",
                "--plan",
                plan.to_str().unwrap(),
                "--format",
                format,
            ]);
            assert_eq!(code(&out), 1, "{}{}", stdout(&out), stderr(&out));
            let expected =
                format!("this plan was computed for `{dialect}`, which this build cannot explain");
            if format == "json" {
                let report: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
                assert_eq!(report["result"], "unanswerable", "{report}");
                assert_eq!(
                    report["findings"][0]["id"], "plan.unsupported-dialect",
                    "{report}"
                );
                assert_eq!(report["findings"][0]["message"], expected, "{report}");
                assert!(report["data"].is_null(), "{report}");
            } else {
                assert!(stderr(&out).contains(&expected), "{}", stderr(&out));
                assert!(stdout(&out).is_empty(), "{}", stdout(&out));
            }
        }
    }
}

// ---- docs (SPEC 9.4) and the strategy block (ADR-0003) ----

/// Written with explicit `\n` rather than a `\`-continued literal: Rust strips
/// the leading whitespace of a continued line, which silently unindents YAML.
const DOCUMENTED: &str = concat!(
    "table: dbo.t\n",
    "description: A documented table.\n",
    "strategy:\n",
    "  online: true\n",
    "columns:\n",
    "  id: {type: bigint, nullable: false, description: Surrogate key.}\n",
    "  old: {type: int, deprecated: use id instead}\n",
    "primary_key: [id]\n",
);

#[test]
fn docs_renders_markdown_to_stdout_by_default() {
    let d = Demo::new("docs-md");
    d.table(DOCUMENTED);
    let o = d.run(&["docs"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let out = stdout(&o);
    assert!(out.contains("A documented table."), "{out}");
    assert!(out.contains("Surrogate key."), "{out}");
    assert!(out.contains("## Do not use"), "{out}");
    assert!(out.contains("use id instead"), "{out}");
    assert!(out.contains("```mermaid"), "{out}");
}

/// The air-gap rule applies to artifacts too: a page that needs the network to
/// look right is not self-contained.
#[test]
fn docs_html_is_one_self_contained_file() {
    let d = Demo::new("docs-html");
    d.table(DOCUMENTED);
    let path = d.dir.join("schema.html");
    let o = d.run(&["docs", "--format", "html", "--out", path.to_str().unwrap()]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));

    let html = std::fs::read_to_string(&path).unwrap();
    assert!(html.starts_with("<!doctype html>"), "{html}");
    for forbidden in ["http://", "https://", "<script", "<link", "src="] {
        assert!(!html.contains(forbidden), "found `{forbidden}` in the page");
    }
    // Progress goes to stderr so a piped document is never corrupted.
    assert!(stdout(&o).is_empty(), "stdout: {}", stdout(&o));
}

#[test]
fn docs_html_keeps_roles_and_grants_for_both_dialects() {
    // Only dialects with `role:` declarations and schema grants (SQLite has neither).
    for (dialect, schema, schema_permission) in
        [("mssql", "dbo", "select"), ("postgres", "public", "usage")]
    {
        let d = Demo::new(&format!("docs-roles-{dialect}"));
        std::fs::write(d.dir.join("pbps.yml"), format!("dialect: {dialect}\n")).unwrap();
        d.table(&format!(
            "table: {schema}.customer\ncolumns:\n  id: {{type: bigint, nullable: false}}\n"
        ));
        let role = d.dir.join("schema/reporter.yml");
        std::fs::write(&role, format!(
            "role: 報表_reader\ndescription: 'Read-only <retail> & reporting'\ngrants:\n  {schema}.customer: [select]\n  schema::{schema}: [{schema_permission}]\n"
        )).unwrap();
        let empty_role = d.dir.join("schema/pending.yml");
        std::fs::write(&empty_role, "role: pending_access\ngrants: {}\n").unwrap();
        let valid = d.run(&["validate"]);
        assert_eq!(code(&valid), 0, "{}", stderr(&valid));
        let output = d.run(&["docs", "--format", "html"]);
        assert_eq!(code(&output), 0, "{}", stderr(&output));
        let html = stdout(&output);
        for expected in [
            "<h2>Roles</h2>",
            "報表_reader",
            "Read-only &lt;retail&gt; &amp; reporting",
            "pending_access",
            "No grants.",
        ] {
            assert!(
                html.contains(expected),
                "{dialect} missing {expected}: {html}"
            );
        }
        assert!(
            html.contains(&format!("<code>{schema}.customer</code></td><td>select")),
            "{html}"
        );
        assert!(
            html.contains(&format!(
                "<code>schema::{schema}</code></td><td>{schema_permission}"
            )),
            "{html}"
        );
        let path = d.dir.join("schema.html");
        let saved = d.run(&["docs", "--format", "html", "--out", path.to_str().unwrap()]);
        assert_eq!(code(&saved), 0, "{}", stderr(&saved));
        assert_eq!(std::fs::read_to_string(path).unwrap(), html);
        assert!(stdout(&saved).is_empty());
        assert!(!d.ids_dir().exists());
        std::fs::remove_file(role).unwrap();
        std::fs::remove_file(empty_role).unwrap();
        let without_roles = d.run(&["docs", "--format", "html"]);
        assert_eq!(code(&without_roles), 0, "{}", stderr(&without_roles));
        assert!(!stdout(&without_roles).contains("<h2>Roles</h2>"));
    }
}

/// Identical declarations must produce byte-identical files, or every docs run
/// would show up as a diff.
#[test]
fn docs_output_is_deterministic() {
    let d = Demo::new("docs-determinism");
    d.table(DOCUMENTED);
    let first = stdout(&d.run(&["docs"]));
    for _ in 0..3 {
        assert_eq!(stdout(&d.run(&["docs"])), first);
    }
    assert!(!first.is_empty());
}

#[test]
fn docs_names_the_formats_it_has() {
    let d = Demo::new("docs-bad-format");
    d.table(ONE_COLUMN);
    let o = d.run(&["docs", "--format", "pdf"]);
    assert_ne!(code(&o), 0);
    assert!(stderr(&o).contains("markdown"), "{}", stderr(&o));
}

/// A project that has never run `plan` has no ids file; documentation must not
/// be the one command that fails on it.
#[test]
fn docs_works_before_the_ids_file_exists() {
    let d = Demo::new("docs-no-ids");
    d.table(ONE_COLUMN);
    assert!(!d.ids_dir().exists());
    let o = d.run(&["docs", "--format", "erd"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    assert!(stdout(&o).starts_with("erDiagram"), "{}", stdout(&o));
}

/// Unlike `renamed_from`, a strategy is persistent: fmt must not quietly turn an
/// online alter into a blocking one.
#[test]
fn fmt_preserves_the_strategy_block() {
    let d = Demo::new("fmt-strategy");
    d.table(DOCUMENTED);
    let o = d.run(&["fmt"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let text = std::fs::read_to_string(d.dir.join("schema/dbo.t.yml")).unwrap();
    assert!(text.contains("strategy:\n  online: true"), "{text}");

    // And it is a fixpoint: a second fmt changes nothing.
    let o = d.run(&["fmt", "--check"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
}

/// ADR-0003: a typo must not silently become a no-op.
#[test]
fn an_unknown_strategy_key_is_rejected() {
    let d = Demo::new("strategy-typo");
    d.table("table: dbo.t\nstrategy:\n  onlnie: true\ncolumns:\n  id: {type: int}\n");
    let o = d.run(&["validate"]);
    assert_ne!(code(&o), 0);
    assert!(stderr(&o).contains("onlnie"), "{}", stderr(&o));
}

/// SPEC §7.3: "a plan computed offline is always a preview and is never
/// accepted by `apply`". The refusal happens before anything connects, which is
/// what makes it testable here — and what makes it a property of the artifact
/// rather than of the deployment.
#[test]
fn apply_refuses_an_offline_preview_without_ever_connecting() {
    let d = Demo::new("preview");
    d.table(ONE_COLUMN);
    d.run(&["plan"]);
    d.commit();

    d.table("table: dbo.t\ncolumns:\n  id: {type: bigint, nullable: false}\n  b: {type: int}\n");
    let plan = d.dir.join("preview.json");
    d.run(&["plan", "--out", plan.to_str().unwrap()]);
    let checksum = plan_checksum(&plan);

    let o = d.run(&[
        "apply",
        // A port nothing listens on, so a connection that should never be
        // attempted is refused instantly rather than waiting out a timeout.
        "--db",
        "Server=127.0.0.1,1;Database=nowhere;User Id=u;Password=p",
        "--plan",
        plan.to_str().unwrap(),
        "--checksum",
        &checksum,
        "--allow",
        "destructive",
    ]);
    assert_eq!(code(&o), 1);
    let err = stderr(&o);
    assert!(err.contains("preview"), "{err}");
    assert!(err.contains("plan --db"), "the remedy must be named: {err}");
    assert!(!err.contains("connect"), "it must not have tried: {err}");
}

/// The checksum shown to the reviewer is an input to apply, not merely an
/// audit value written afterwards. A different artifact must be rejected
/// before the target is contacted even when both files deserialize cleanly.
#[test]
fn apply_refuses_an_artifact_that_does_not_match_the_approved_checksum() {
    let d = Demo::new("apply-pin");
    d.table(ONE_COLUMN);
    let plan = write_plan(&d, "plan.json", "transactional");
    let actual = plan_checksum(&plan);
    let approved = if actual.starts_with('0') {
        "1".repeat(64)
    } else {
        "0".repeat(64)
    };

    let o = d.run(&[
        "apply",
        "--db",
        "Server=127.0.0.1,1;Database=nowhere;User Id=u;Password=p",
        "--plan",
        plan.to_str().unwrap(),
        "--checksum",
        &approved,
    ]);
    assert_eq!(code(&o), 1, "{}", stderr(&o));
    let err = stderr(&o);
    assert!(err.contains("approved checksum"), "{err}");
    assert!(err.contains("plan checksum now"), "{err}");
    assert!(
        !err.contains("connect"),
        "the target must not be contacted: {err}"
    );
}

/// The same rule where the risk is derived from a field the file supplies.
///
/// Closing a routine to `PUBLIC` is gated on a rebuild and not on a fresh
/// create, because nobody held `EXECUTE` on an object that did not exist a
/// statement earlier (DECISIONS 517). Recomputing the risks cannot catch an
/// edit to `origin`: the derivation reads that field, agrees with itself, and
/// the emitted `REVOKE` still runs against a routine somebody was using. So
/// the plan is asked to bear its own claim out, and here it does not — the
/// module change beside the decision is a rebuild.
#[test]
fn apply_refuses_a_plan_that_relabels_a_rebuilt_routine_as_a_fresh_one() {
    let d = Demo::new("apply-origin");
    d.table(ONE_COLUMN);
    // The decision exists only on the engine whose `CREATE` hands a routine
    // to `PUBLIC`, so the project has to be that one.
    std::fs::write(d.dir.join("pbps.yml"), "dialect: postgres\n").unwrap();
    let plan_path = d.dir.join("relabelled.json");
    let id: pbps_model::ModuleId = "app.f(integer)".parse().unwrap();
    let planned = |change| pbps_model::PlannedChange {
        drop_guard: None,
        change,
        risks: Default::default(),
        strategy: Default::default(),
        findings: Default::default(),
        provenance: None,
        remarks: Vec::new(),
    };
    let plan = pbps_model::SavedPlan::new(
        pbps_model::PlanOrigin::Database,
        "postgres",
        "2026-09-18T00:00:00Z",
        pbps_model::PlanBaseline {
            time_zone: None,
            description: "test as queried".into(),
            checksum: "0".repeat(64),
            database_collation: None,
        },
        pbps_model::ChangeSet {
            changes: vec![
                planned(pbps_model::Change::Module(
                    pbps_model::ModuleChange::AlterModule {
                        id: id.clone(),
                        module: Box::new(pbps_model::Module {
                            kind: pbps_model::ModuleKind::Function,
                            description: None,
                            definition: "(integer) RETURNS integer LANGUAGE sql AS $$ SELECT $1 $$"
                                .into(),
                            options: Default::default(),
                        }),
                    },
                )),
                // `risks: []` is consistent with what this says, which is the
                // whole trouble: the lie is in the origin, not the risks.
                planned(pbps_model::Change::Permission(
                    pbps_model::GrantChange::PublicExecution {
                        routine: "app.f(integer)".parse().unwrap(),
                        access: pbps_model::PublicAccess::Revoked,
                        origin: pbps_model::RoutineOrigin::Created,
                    },
                )),
            ],
        },
        pbps_model::IdsFile::default(),
    );
    std::fs::write(&plan_path, serde_json::to_string_pretty(&plan).unwrap()).unwrap();
    let checksum = plan.wire_fingerprint();

    let o = d.run(&[
        "apply",
        "--db",
        "host=127.0.0.1 port=1 user=u password=p dbname=nowhere",
        "--plan",
        plan_path.to_str().unwrap(),
        "--checksum",
        &checksum,
    ]);
    assert_eq!(code(&o), 1, "{}", stderr(&o));
    let err = stderr(&o);
    assert!(err.contains("app.f(integer)"), "{err}");
    assert!(err.contains("this plan rebuilds that routine"), "{err}");
    assert!(
        !err.contains("connect"),
        "the target must not be contacted: {err}"
    );
}

/// The cheaper edit on the same artifact: delete the decision rather than
/// relabel it.
///
/// Nothing is left inconsistent — the `CreateModule` derives the risks it
/// always did — and the routine would be created holding this engine'"'"'s
/// default `EXECUTE` to `PUBLIC`, which `verify` cannot report because what
/// `PUBLIC` holds is never compared (DECISIONS 371). An absence is not
/// evidence of a decision.
#[test]
fn apply_refuses_a_plan_that_builds_a_routine_and_settles_nothing_about_public() {
    let d = Demo::new("apply-silent");
    d.table(ONE_COLUMN);
    std::fs::write(d.dir.join("pbps.yml"), "dialect: postgres\n").unwrap();
    let plan_path = d.dir.join("silent.json");
    let plan = pbps_model::SavedPlan::new(
        pbps_model::PlanOrigin::Database,
        "postgres",
        "2026-09-18T00:00:00Z",
        pbps_model::PlanBaseline {
            time_zone: None,
            description: "test as queried".into(),
            checksum: "0".repeat(64),
            database_collation: None,
        },
        pbps_model::ChangeSet {
            changes: vec![pbps_model::PlannedChange {
                drop_guard: None,
                change: pbps_model::Change::Module(pbps_model::ModuleChange::CreateModule {
                    id: "app.f(integer)".parse().unwrap(),
                    module: Box::new(pbps_model::Module {
                        kind: pbps_model::ModuleKind::Function,
                        description: None,
                        definition: "(integer) RETURNS integer LANGUAGE sql AS $$ SELECT $1 $$"
                            .into(),
                        options: Default::default(),
                    }),
                }),
                risks: Default::default(),
                strategy: Default::default(),
                findings: Default::default(),
                provenance: None,
                remarks: Vec::new(),
            }],
        },
        pbps_model::IdsFile::default(),
    );
    std::fs::write(&plan_path, serde_json::to_string_pretty(&plan).unwrap()).unwrap();
    let checksum = plan.wire_fingerprint();

    let o = d.run(&[
        "apply",
        "--db",
        "host=127.0.0.1 port=1 user=u password=p dbname=nowhere",
        "--plan",
        plan_path.to_str().unwrap(),
        "--checksum",
        &checksum,
    ]);
    assert_eq!(code(&o), 1, "{}", stderr(&o));
    let err = stderr(&o);
    assert!(err.contains("app.f(integer)"), "{err}");
    assert!(err.contains("settles nothing about that"), "{err}");
    assert!(
        !err.contains("connect"),
        "the target must not be contacted: {err}"
    );
}

/// `risks` is reviewer-facing redundant data. Recompute it from the typed
/// change so changing both the artifact and the command-line checksum cannot
/// turn a DROP into an ungated operation.
#[test]
fn apply_refuses_a_plan_whose_risks_were_removed() {
    let d = Demo::new("apply-risks");
    d.table(ONE_COLUMN);
    let plan_path = d.dir.join("riskless-drop.json");
    let plan = pbps_model::SavedPlan::new(
        pbps_model::PlanOrigin::Database,
        "mssql",
        "2026-09-04T00:00:00Z",
        pbps_model::PlanBaseline {
            time_zone: None,
            description: "test as queried".into(),
            checksum: "0".repeat(64),
            database_collation: None,
        },
        pbps_model::ChangeSet {
            changes: vec![pbps_model::PlannedChange {
                drop_guard: None,
                change: pbps_model::Change::Table(pbps_model::TableChange::DropTable {
                    uid: "t_aaaaaa".parse().unwrap(),
                    name: "dbo.t".parse().unwrap(),
                    detach_from: None,
                }),
                risks: Default::default(),
                strategy: Default::default(),
                findings: Default::default(),
                provenance: None,
                remarks: Vec::new(),
            }],
        },
        pbps_model::IdsFile::default(),
    );
    std::fs::write(&plan_path, serde_json::to_string_pretty(&plan).unwrap()).unwrap();
    let checksum = plan.wire_fingerprint();

    let o = d.run(&[
        "apply",
        "--db",
        "Server=127.0.0.1,1;Database=nowhere;User Id=u;Password=p",
        "--plan",
        plan_path.to_str().unwrap(),
        "--checksum",
        &checksum,
    ]);
    assert_eq!(code(&o), 1, "{}", stderr(&o));
    let err = stderr(&o);
    assert!(err.contains("inconsistent risks"), "{err}");
    assert!(err.contains("destructive"), "{err}");
    assert!(
        !err.contains("connect"),
        "the target must not be contacted: {err}"
    );
}

/// `on_apply_attempt` is the append-only audit fan-out of SPEC 8.1, so it has
/// to see the attempts that were *refused* as well as the ones that ran: a
/// stale `--checksum` is exactly the event an audit sink exists to record.
/// Once the file has been read as a plan there is an artifact to report on,
/// and every refusal after that point is an attempt against it; before that
/// point there is no checksum, so nothing is reported.
#[test]
fn a_refused_artifact_is_still_an_attempt_for_the_hook() {
    let d = Demo::new("refused-attempt-hook");
    // Keep a space in the path: removing the quotes would otherwise make this
    // test pass while restoring the `cmd.exe /C` bug it exists to catch.
    let hook_out = d.dir.join("apply hook.json");
    // This is the one hook test that reaches the Windows CI runner (the
    // others need a live server), and it has been wrong about that runner
    // twice: a double-quoted YAML scalar read the `C:\Users\...` backslashes
    // as escapes and refused the whole config, and `cat` is not on `cmd`'s
    // PATH there. So: a single-quoted scalar, and `more`, which is built in
    // and copies stdin to stdout when neither is a console.
    let capture = if cfg!(windows) {
        format!("more > \"{}\"", hook_out.display())
    } else {
        format!("cat > \"{}\"", hook_out.display())
    };
    std::fs::write(
        d.dir.join("pbps.yml"),
        format!("dialect: mssql\nhooks:\n  on_apply_attempt: '{capture}'\n"),
    )
    .unwrap();
    d.table(ONE_COLUMN);
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();
    d.table("table: dbo.t\ncolumns:\n  id: {type: bigint, nullable: false}\n  b: {type: int}\n");
    let plan = d.dir.join("preview.json");
    let previewed = d.run(&["plan", "--out", plan.to_str().unwrap()]);
    assert_eq!(code(&previewed), 0, "{}", stderr(&previewed));
    let checksum = plan_checksum(&plan);
    // A port nothing listens on: none of these may reach a connection, and one
    // that tried would fail instantly rather than waiting out a timeout.
    const NOWHERE: &str = "Server=127.0.0.1,1;Database=nowhere;User Id=u;Password=p";

    let hook = |what: &str, out: &Output| -> serde_json::Value {
        let raw = std::fs::read_to_string(&hook_out).unwrap_or_else(|e| {
            panic!(
                "{what}: the attempt hook did not run: {e}\nstderr was:\n{}",
                stderr(out)
            )
        });
        std::fs::remove_file(&hook_out).unwrap();
        serde_json::from_str(&raw).unwrap_or_else(|e| panic!("{what}: not JSON ({e}): {raw:?}"))
    };

    // The finding's case: the artifact is fine, the approval is not.
    let stale = d.run(&[
        "apply",
        "--db",
        NOWHERE,
        "--plan",
        plan.to_str().unwrap(),
        "--checksum",
        "0000000000000000000000000000000000000000000000000000000000000000",
    ]);
    assert_eq!(code(&stale), 1);
    assert!(
        stderr(&stale).contains("no longer matches the artifact approved"),
        "{}",
        stderr(&stale)
    );
    let event = hook("stale checksum", &stale);
    assert_eq!(event["outcome"], "failure", "{event}");
    assert_eq!(event["event"], "apply", "{event}");
    assert_eq!(
        event["checksum"], checksum,
        "the event carries the artifact's checksum, not the one typed: {event}"
    );
    assert_eq!(event["plan_path"], plan.to_str().unwrap(), "{event}");
    assert!(
        event["error"]
            .as_str()
            .is_some_and(|e| e.contains("no longer matches the artifact approved")),
        "{event}"
    );
    assert!(event.get("ledger_entry").is_none(), "{event}");

    // A refusal further down the same path — the preview check — reports too,
    // which is what makes this a property of the path and not of one check.
    let preview = d.run(&[
        "apply",
        "--db",
        NOWHERE,
        "--plan",
        plan.to_str().unwrap(),
        "--checksum",
        &checksum,
    ]);
    assert_eq!(code(&preview), 1);
    assert!(stderr(&preview).contains("preview"), "{}", stderr(&preview));
    let event = hook("preview refusal", &preview);
    assert_eq!(event["outcome"], "failure", "{event}");
    assert!(
        event["error"]
            .as_str()
            .is_some_and(|e| e.contains("preview")),
        "{event}"
    );

    // Before the file is a plan there is no artifact and no checksum, so there
    // is nothing for the event to be about.
    let not_a_plan = d.dir.join("not-a-plan.json");
    std::fs::write(&not_a_plan, "{\"version\": \"a string\"}\n").unwrap();
    let unreadable = d.run(&[
        "apply",
        "--db",
        NOWHERE,
        "--plan",
        not_a_plan.to_str().unwrap(),
        "--checksum",
        &checksum,
    ]);
    assert_eq!(code(&unreadable), 1);
    assert!(
        stderr(&unreadable).contains("is not a pbps plan"),
        "{}",
        stderr(&unreadable)
    );
    assert!(
        !hook_out.exists(),
        "a file that is not a plan has no checksum to report an attempt on"
    );
}

// ---- Phase 3.5: the module model (ADR-0002) ----

impl Demo {
    fn module(&self, file: &str, body: &str) {
        std::fs::write(self.dir.join("schema").join(file), body).unwrap();
    }
}

const A_VIEW: &str = "view: dbo.active_t\ndefinition: |-\n  SELECT id FROM dbo.t WHERE id > 0\n";

/// A module is part of the desired state, so it must reach the plan and the
/// SQL — and it must do so as `CREATE OR ALTER`, which preserves the
/// permissions granted on the object (ADR-0002).
#[test]
fn a_view_plans_as_create_or_alter() {
    let d = Demo::new("module-plan");
    d.table(ONE_COLUMN);
    d.module("v.yml", A_VIEW);

    let sql_path = d.dir.join("preview.sql");
    let o = d.run(&["plan", "--sql", sql_path.to_str().unwrap()]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    assert!(stdout(&o).contains("+ create view"), "{}", stdout(&o));

    let script = std::fs::read_to_string(&sql_path).unwrap();
    assert!(
        // No terminator is added: the stored text is what pbps sent, and a
        // semicolon the declaration did not have would come back as part of the
        // body and read as a change on every plan thereafter.
        script.contains(
            "CREATE OR ALTER VIEW [dbo].[active_t]\nAS\nSELECT id FROM dbo.t WHERE id > 0"
        ),
        "{script}"
    );
    // The view selects a column, so the table has to exist first.
    assert!(
        script.find("CREATE TABLE").unwrap() < script.find("CREATE OR ALTER").unwrap(),
        "{script}"
    );
}

/// Modules carry no data, so they carry no identity: a removed one is a drop
/// that needs no tombstone and no reason — but it still faces the gate, because
/// what it destroys is the validity of whatever depends on it.
#[test]
fn a_removed_module_drops_without_intent_but_needs_approval() {
    let d = Demo::new("module-drop");
    d.table(ONE_COLUMN);
    d.module("v.yml", A_VIEW);
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();

    std::fs::remove_file(d.dir.join("schema/v.yml")).unwrap();
    let o = d.run(&["plan"]);
    assert_eq!(
        code(&o),
        0,
        "a module drop must not need intent recorded first: {}",
        stderr(&o)
    );
    assert!(stdout(&o).contains("- drop view"), "{}", stdout(&o));
    assert!(stdout(&o).contains("--allow destructive"), "{}", stdout(&o));
    assert!(
        !crate::idtree::text(&d.dir).contains("active_t"),
        "a module must never enter the identity file"
    );
}

/// Reindenting a definition is not a change. A tool that re-stated every view
/// on every deploy would teach reviewers to skim the plan.
#[test]
fn reformatting_a_definition_is_not_a_change() {
    let d = Demo::new("module-noop");
    d.table(ONE_COLUMN);
    d.module("v.yml", A_VIEW);
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();

    d.module(
        "v.yml",
        "view: dbo.active_t\ndefinition: |-\n  SELECT id\n  FROM dbo.t\n  WHERE id > 0\n",
    );
    let o = d.run(&["plan"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    assert!(
        stdout(&o).contains("No changes against HEAD ("),
        "{}",
        stdout(&o)
    );
}

/// SQL Server keeps tables and modules in one namespace per schema, so a view
/// named after a table is a collision the engine would only report at apply
/// time — on a database that is already half-changed.
#[test]
fn a_module_named_after_a_table_is_refused() {
    let d = Demo::new("module-clash");
    d.table(ONE_COLUMN);
    d.module("v.yml", "view: dbo.t\ndefinition: SELECT 1\n");
    let o = d.run(&["validate"]);
    assert_ne!(code(&o), 0);
    // The dialect's refusal, not the loader's: whether a module competes with
    // a table for its name is the engine's answer (ADR-0009 §1) — on
    // PostgreSQL a table `dbo.t` and a function `dbo.t(int)` coexist.
    assert!(
        stderr(&o).contains("declared both as a table and as a view"),
        "{}",
        stderr(&o)
    );
    assert!(
        stderr(&o).contains("one namespace per schema"),
        "{}",
        stderr(&o)
    );
}

/// SQL Server keeps constraints in the same per-schema namespace as tables and
/// modules, so two tables declaring a check of one name, or a foreign key named
/// like another table's check, cannot both be created (issue #496, Msg 2714 then
/// 1750 on the pinned server). `validate` refuses the pair before any
/// connection, and a check of the same name in another schema is not one.
#[test]
fn two_tables_with_one_constraint_name_are_refused() {
    let d = Demo::new("constraint-namespace");
    d.table(
        "table: dbo.t\ncolumns:\n  id: {type: int, nullable: false}\n\
         primary_key: [id]\nchecks:\n  c: id > 0\n",
    );
    std::fs::write(
        d.dir.join("schema/dbo.u.yml"),
        "table: dbo.u\ncolumns:\n  id: {type: int, nullable: false}\n\
         primary_key: [id]\nchecks:\n  c: id > 0\n",
    )
    .unwrap();
    let o = d.run(&["validate"]);
    assert_ne!(code(&o), 0, "{}", stdout(&o));
    assert!(
        stderr(&o).contains("check constraint `dbo.t.c`")
            && stderr(&o).contains("check constraint `dbo.u.c`"),
        "{}",
        stderr(&o)
    );
    assert!(
        stderr(&o).contains("one namespace per schema"),
        "{}",
        stderr(&o)
    );

    // The negative case: the same check name in another schema.
    std::fs::remove_file(d.dir.join("schema/dbo.u.yml")).unwrap();
    std::fs::write(
        d.dir.join("schema/app.u.yml"),
        "table: app.u\ncolumns:\n  id: {type: int, nullable: false}\n\
         primary_key: [id]\nchecks:\n  c: id > 0\n",
    )
    .unwrap();
    let o = d.run(&["validate"]);
    assert!(
        !stderr(&o).contains("one namespace per schema"),
        "{}",
        stderr(&o)
    );
}

/// A trigger has to name a table that is actually managed here, or pbps would
/// be maintaining a trigger on an object it knows nothing about.
#[test]
fn a_trigger_on_an_undeclared_table_is_refused() {
    let d = Demo::new("module-trigger");
    d.table(ONE_COLUMN);
    d.module(
        "trg.yml",
        "trigger: dbo.trg_audit\non: dbo.absent\ndefinition: |-\n  AFTER INSERT AS SELECT 1;\n",
    );
    let o = d.run(&["validate"]);
    assert_ne!(code(&o), 0);
    assert!(stderr(&o).contains("not declared here"), "{}", stderr(&o));
}

/// `fmt` owns the file format for modules too, and a definition is exactly the
/// kind of text YAML quoting mangles.
#[test]
fn fmt_canonicalises_a_module_file() {
    let d = Demo::new("module-fmt");
    d.table(ONE_COLUMN);
    d.module(
        "v.yml",
        "view: dbo.active_t\ndefinition: \"SELECT id FROM dbo.t\"\n",
    );
    let o = d.run(&["fmt"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let written = std::fs::read_to_string(d.dir.join("schema/v.yml")).unwrap();
    assert!(written.contains("definition: |-"), "{written}");
    assert_eq!(
        code(&d.run(&["fmt", "--check"])),
        0,
        "fmt is not idempotent"
    );
}

// ---- Phase 3.5: staged apply (ADR-0003 decision 2) ----

/// Staged execution is a property of a plan that is going to be applied, and an
/// offline plan never is. Accepting the flag there would write "staged" into a
/// preview nobody can apply.
#[test]
fn staged_needs_a_target() {
    let d = Demo::new("staged-offline");
    d.table(ONE_COLUMN);
    let o = d.run(&["plan", "--staged"]);
    assert_eq!(code(&o), 1);
    assert!(stderr(&o).contains("--db or --env"), "{}", stderr(&o));
}

/// Writes a minimal artifact for checks that do not require a logical change.
/// A staged fixture reaching content validation must supply one separately.
fn write_plan(d: &Demo, name: &str, mode: &str) -> PathBuf {
    let path = d.dir.join(name);
    // The number alone would be another development build's plan.
    let stamp = pbps_model::format::PLAN.stamp_members();
    let plan = format!(
        r#"{{
  {stamp},
  "origin": "database",
  "analysis": {{ "kind": "ordinary" }},
  "mode": "{mode}",
  "dialect": "mssql",
  "created_at": "2026-08-31T09:00:00Z",
  "baseline": {{ "description": "prod as queried (entry #1)", "checksum": "deadbeef" }},
  "changes": {{ "changes": [] }},
  "ids": {{ "version": 1, "tables": {{}}, "columns": {{}} }}
}}
"#
    );
    std::fs::write(&path, plan).unwrap();
    path
}

fn staged_cardinality_plan(dialect: &str, count: usize, staged: bool) -> pbps_model::SavedPlan {
    use pbps_model::TableChange;
    use pbps_model::{
        Change, ChangeSet, IdsFile, PlanBaseline, PlanOrigin, PlannedChange, SavedPlan,
    };

    let mut ids = IdsFile::default();
    let changes = [
        ("t_aaaaaa", "app.t", "archive.renamed"),
        ("t_bbbbbb", "app.u", "app.v"),
    ]
    .into_iter()
    .take(count)
    .map(|(uid, from, to)| {
        let uid: pbps_model::Uid = uid.parse().unwrap();
        let to: pbps_model::TableName = to.parse().unwrap();
        ids.tables.insert(uid.clone(), to.clone());
        PlannedChange::new(Change::Table(TableChange::RenameTable {
            uid,
            from: from.parse().unwrap(),
            to,
            defaults: Vec::new(),
        }))
    })
    .collect();
    let plan = SavedPlan::new(
        PlanOrigin::Database,
        dialect,
        "2026-09-15T00:00:00Z",
        PlanBaseline {
            time_zone: None,
            description: "cardinality fixture".into(),
            checksum: "0".repeat(64),
            database_collation: None,
        },
        ChangeSet { changes },
        ids,
    );
    if staged { plan.staged() } else { plan }
}

#[test]
fn saved_staged_cardinality_is_refused_before_connection() {
    // Network-server connection strings only; SQLite staged plans are in `tests/flow_sqlite.rs`.
    for (dialect, unreachable) in [
        (
            "mssql",
            "Server=127.0.0.1,1;Database=nowhere;User Id=u;Password=p",
        ),
        (
            "postgres",
            "host=127.0.0.1 port=1 user=postgres dbname=nowhere connect_timeout=1",
        ),
    ] {
        let d = Demo::new(&format!("staged-cardinality-{dialect}"));
        std::fs::write(d.dir.join("pbps.yml"), format!("dialect: {dialect}\n")).unwrap();
        let path = d.dir.join("plan.json");
        for count in [0, 2] {
            let plan = staged_cardinality_plan(dialect, count, true);
            std::fs::write(&path, serde_json::to_string_pretty(&plan).unwrap()).unwrap();
            let checksum = plan.wire_fingerprint();
            for resume in [false, true] {
                let mut args = vec![
                    "apply",
                    "--db",
                    unreachable,
                    "--plan",
                    path.to_str().unwrap(),
                    "--checksum",
                    &checksum,
                    "--staged",
                    "--allow",
                    "rename",
                ];
                if resume {
                    args.push("--resume");
                }
                let out = d.run(&args);
                let err = stderr(&out);
                assert_eq!(code(&out), 1, "{dialect}/{count}/{resume}: {err}");
                assert!(
                    err.contains("staged plan must contain exactly one logical change"),
                    "{err}"
                );
                assert!(err.contains(&format!("artifact has {count}")), "{err}");
                assert!(
                    !err.contains("connect"),
                    "refuse before contacting the target: {err}"
                );
            }
            let out = d.run(&[
                "explain",
                "--plan",
                path.to_str().unwrap(),
                "--format",
                "json",
            ]);
            assert_eq!(code(&out), 1, "{}", stderr(&out));
            let report: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
            assert_eq!(report["findings"][0]["id"], "plan.inconsistent");
            assert!(
                report["findings"][0]["message"]
                    .as_str()
                    .unwrap()
                    .contains("exactly one logical change")
            );
        }

        // One logical rename may emit two statements; transactional artifacts
        // retain both their empty and multiple-change forms.
        for (staged, count, statements) in [(true, 1, 2), (false, 0, 0), (false, 2, 3)] {
            let plan = staged_cardinality_plan(dialect, count, staged);
            std::fs::write(&path, serde_json::to_string_pretty(&plan).unwrap()).unwrap();
            let out = d.run(&[
                "explain",
                "--plan",
                path.to_str().unwrap(),
                "--format",
                "json",
            ]);
            assert_eq!(code(&out), 0, "{}{}", stdout(&out), stderr(&out));
            let report: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
            assert_eq!(report["data"]["statement_count"], statements, "{report}");
            if count > 0 {
                let checksum = plan.wire_fingerprint();
                let mut args = vec![
                    "apply",
                    "--db",
                    unreachable,
                    "--plan",
                    path.to_str().unwrap(),
                    "--checksum",
                    &checksum,
                    "--allow",
                    "rename",
                ];
                if staged {
                    args.push("--staged");
                }
                let out = d.run(&args);
                assert_eq!(code(&out), 1, "{}", stderr(&out));
                assert!(
                    stderr(&out).contains("connect"),
                    "valid cardinality must reach the target: {}",
                    stderr(&out)
                );
                assert!(
                    !stderr(&out).contains("exactly one logical change"),
                    "{}",
                    stderr(&out)
                );
            }
        }
    }
}

/// The mode lives in the file because that is what the deployment gate
/// approved; running whichever the operator typed would be the tool choosing
/// the loser of a disagreement.
#[test]
fn apply_refuses_a_mode_the_plan_does_not_declare() {
    let d = Demo::new("staged-mode");
    d.table(ONE_COLUMN);
    d.run(&["plan"]);

    let unreachable = "Server=127.0.0.1,1;Database=nowhere;User Id=u;Password=p";

    // A transactional plan applied with --staged.
    let plain = write_plan(&d, "plain.json", "transactional");
    let plain_checksum = plan_checksum(&plain);
    let o = d.run(&[
        "apply",
        "--db",
        unreachable,
        "--plan",
        plain.to_str().unwrap(),
        "--checksum",
        &plain_checksum,
        "--staged",
    ]);
    assert_eq!(code(&o), 1);
    assert!(stderr(&o).contains("transactional plan"), "{}", stderr(&o));

    // ...and a staged plan applied without it.
    let staged = d.dir.join("staged.json");
    std::fs::write(
        &staged,
        serde_json::to_string_pretty(&staged_cardinality_plan("mssql", 1, true)).unwrap(),
    )
    .unwrap();
    let staged_checksum = plan_checksum(&staged);
    let o = d.run(&[
        "apply",
        "--db",
        unreachable,
        "--plan",
        staged.to_str().unwrap(),
        "--checksum",
        &staged_checksum,
    ]);
    assert_eq!(code(&o), 1);
    assert!(stderr(&o).contains("staged plan"), "{}", stderr(&o));
    assert!(
        !stderr(&o).contains("connect"),
        "the refusal must happen before connecting: {}",
        stderr(&o)
    );
}

/// `--resume` continues a staged apply, so asking for it on a transactional one
/// is a mistake worth naming rather than quietly ignoring.
#[test]
fn resume_without_staged_is_refused() {
    let d = Demo::new("staged-resume");
    d.table(ONE_COLUMN);
    d.run(&["plan"]);
    let plain = write_plan(&d, "plain.json", "transactional");
    let o = d.run(&[
        "apply",
        "--db",
        "Server=127.0.0.1,1;Database=nowhere;User Id=u;Password=p",
        "--plan",
        plain.to_str().unwrap(),
        "--checksum",
        &plan_checksum(&plain),
        "--resume",
    ]);
    assert_ne!(code(&o), 0);
}

// ---- the optional dev database (SPEC §9.3) ----

/// A rehearsal answers a preview's question; `plan --db` produces the artifact
/// the deployment gate approves. Combining them would invite a dev-verified
/// plan to be read as a target-verified one.
#[test]
fn dev_and_db_are_refused_together() {
    let d = Demo::new("dev-and-db");
    d.table(ONE_COLUMN);
    let o = d.run(&[
        "plan",
        "--db",
        "Server=127.0.0.1,1;Database=nowhere;User Id=u;Password=p",
        "--dev",
        "docker://mcr.microsoft.com/mssql/server:2022-latest",
    ]);
    assert_eq!(code(&o), 1);
    assert!(stderr(&o).contains("separately"), "{}", stderr(&o));
}

/// The air-gap promise of §9.1: with no dev database configured, `plan` does
/// exactly what it always did and says nothing about one.
#[test]
fn a_plan_without_a_dev_database_never_mentions_one() {
    let d = Demo::new("dev-absent");
    d.table(ONE_COLUMN);
    let o = d.run(&["plan"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    assert!(!stdout(&o).contains("rehearsal"), "{}", stdout(&o));
}

/// `dev.url_env` names the variable, never the string. An unset one has to say
/// which variable and offer the flag, or a developer is left guessing.
#[test]
fn an_unset_dev_variable_names_itself() {
    let d = Demo::new("dev-env");
    std::fs::write(
        d.dir.join("pbps.yml"),
        "dialect: mssql\ndev:\n  url_env: PBPS_DEV_CONN_ABSENT\n",
    )
    .unwrap();
    d.table(ONE_COLUMN);
    let o = d.run(&["plan"]);
    assert_eq!(code(&o), 1);
    assert!(
        stderr(&o).contains("PBPS_DEV_CONN_ABSENT"),
        "{}",
        stderr(&o)
    );
}

/// The rehearsal itself, against a real engine: the declarations have to
/// compile and the plan has to converge on them (SPEC §9.3, §11.5 invariant 3).
///
/// `#[ignore]`d like the other live tests — run it with
/// `PBPS_TEST_DB=... cargo test -p pbps-cli --test flow -- --ignored`, or
/// through `scripts/live-tests.sh`, which sets the variable.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn a_rehearsal_against_a_real_engine_reports_convergence() {
    let Ok(connection) = std::env::var("PBPS_TEST_DB") else {
        panic!("PBPS_TEST_DB is not set");
    };
    let d = Demo::new("dev-live");
    d.table(ONE_COLUMN);
    d.module("v.yml", A_VIEW);

    let o = d.run(&["plan", "--dev", &connection]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let out = stdout(&o);
    assert!(out.contains("Dev rehearsal:"), "{out}");
    assert!(out.contains("converges"), "{out}");
    // Edition honesty: a green rehearsal must not read as a promise about the
    // target, and the scratch database must be gone either way.
    assert!(out.contains("still a preview"), "{out}");
}

/// The first command in the Phase 3.1 journey has to work against a real
/// catalog, not merely construct an empty project offline. The configured test
/// database may contain any supported objects; init must render all of them and
/// leave a project that the ordinary loader accepts.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn init_from_a_real_database_produces_a_valid_project() {
    let Ok(connection) = std::env::var("PBPS_TEST_DB") else {
        panic!("PBPS_TEST_DB is not set");
    };
    let dir = std::env::temp_dir().join(format!("pbps-init-live-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let var = format!("PBPS_INIT_LIVE_{}", std::process::id());

    let o = Command::new(BIN)
        .env(&var, &connection)
        .arg("--project")
        .arg(&dir)
        .args(["init", "--from", "source", "--url-env", &var])
        .output()
        .unwrap();
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    assert!(
        stdout(&o).contains("pbps baseline --env source --reason initial-adoption"),
        "{}",
        stdout(&o)
    );
    let all = format!("{}{}", stdout(&o), stderr(&o));
    assert!(
        !all.contains(&connection),
        "connection string leaked: {all}"
    );

    let validate = Command::new(BIN)
        .arg("--project")
        .arg(&dir)
        .arg("validate")
        .output()
        .unwrap();
    assert_eq!(code(&validate), 0, "{}", stderr(&validate));
    assert!(dir.join(".pbps/ids").is_dir());
    let _ = std::fs::remove_dir_all(&dir);
}

/// A password must not reach a log even when the command fails, and the failure
/// message is the easiest place to leak one.
#[test]
fn a_connection_string_never_appears_in_output() {
    let d = Demo::new("secret");
    d.table(ONE_COLUMN);
    d.run(&["plan"]);

    let o = d.run(&[
        "verify",
        "--db",
        "Server=127.0.0.1,1;Database=nowhere;User Id=u;Password=hunter2",
    ]);
    assert_eq!(code(&o), 1);
    let all = format!("{}{}", stderr(&o), String::from_utf8_lossy(&o.stdout));
    assert!(!all.contains("hunter2"), "{all}");
}

/// A project with no environments must explain how to add one rather than
/// print an empty table.
#[test]
fn status_without_environments_says_how_to_configure_them() {
    let d = Demo::new("noenv");
    d.table(ONE_COLUMN);
    let o = d.run(&["status"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let out = String::from_utf8_lossy(&o.stdout);
    assert!(out.contains("url_env"), "{out}");
}

/// `--check` never connects, so pairing it with a target is a mistake worth
/// naming rather than quietly resolving one way or the other.
#[test]
fn plan_check_and_db_are_refused_together() {
    let d = Demo::new("checkdb");
    d.table(ONE_COLUMN);
    let o = d.run(&["plan", "--check", "--db", "Server=x;Database=y"]);
    assert_eq!(code(&o), 1);
    assert!(stderr(&o).contains("--check"), "{}", stderr(&o));
}

/// The project does not have to be the repo root, and the baseline's git paths
/// have to be right when it is not.
///
/// The regression this pins is platform-shaped: computing the path by
/// canonicalizing and stripping the toplevel prefix works on Linux and fails on
/// Windows, where `canonicalize` returns a `\\?\` verbatim path and the temp
/// directory arrives in 8.3 short form. What reached `git show` was then an
/// absolute path, which resolves to the root tree — and a tree listing parsed
/// as JSON reports "the identity file is malformed", naming nothing that would
/// lead anyone to the path. A nested project exercises the same conversion on
/// every platform.
#[test]
fn a_project_below_the_repo_root_reads_its_own_baseline() {
    let d = Demo::nested("nested", "db/app");
    d.table(ONE_COLUMN);
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();

    // The second plan is the one that has to read the first one's ids file back
    // out of git: an empty baseline would report the table as newly created.
    d.table(
        "table: dbo.t\ncolumns:\n  id: {type: bigint, nullable: false}\n  extra: {type: int}\n",
    );
    let o = d.run(&["plan"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let s = stdout(&o);
    assert!(s.contains("extra"), "{s}");
    assert!(
        !s.to_lowercase().contains("create table"),
        "the baseline was not found; the plan re-creates the table:\n{s}"
    );
}

/// The identity file is committed text, and when it does not decode serde
/// repeats what it stopped at: here an unknown field, which is the file's own
/// spelling. A line break in it must not start a line of the refusal, and an
/// escape sequence must not rewrite the ones before it, in the working tree
/// and in the revision the baseline is read from (DEC-2032.1, #2035).
#[test]
fn an_identity_file_that_does_not_decode_is_refused_with_its_text_escaped() {
    let d = Demo::new("idsescaped");
    d.table(ONE_COLUMN);
    assert_eq!(code(&d.run(&["plan"])), 0);
    let good = crate::idtree::text(&d.dir);
    let field = "x\n\u{1b}[31mred\r\u{202e}";
    let shown = "x\\n\\u{1b}[31mred\\r\\u{202e}";
    let hostile = serde_json::to_string(&serde_json::json!({"format": 1, field: 1})).unwrap();
    let assert_one_line = |o: &Output, what: &str, expected: &str| {
        assert_eq!(code(o), 1, "{what}: {}", stderr(o));
        let e = stderr(o);
        let body = e.strip_suffix('\n').unwrap_or(&e);
        assert!(!body.chars().any(char::is_control), "{what}: {e:?}");
        assert!(body.starts_with("error: "), "{what}: {e:?}");
        assert!(body.contains(expected), "{what}: {e:?}");
        assert!(
            body.contains(&format!("unknown field `{shown}`")),
            "{what}: {e:?}"
        );
    };

    // The working tree's file.
    crate::idtree::write_raw(&d.dir, "dbo.t.json", &hostile);
    assert_one_line(
        &d.run(&["plan"]),
        "working tree",
        "is not a valid identity file: ",
    );

    // The revision the baseline reads.
    d.commit();
    crate::idtree::restore(&d.dir, good.as_bytes());
    assert_one_line(
        &d.run(&["plan"]),
        "baseline revision",
        "the identity tree at `HEAD` is inconsistent: ",
    );

    // Negative: the same project plans once the file decodes in both places.
    d.commit();
    assert_eq!(code(&d.run(&["plan"])), 0);
}

/// The `--base` snapshot is an artifact handed to the tool like the identity
/// file, and it decodes through the same entry: when it does not decode, serde
/// repeats the unknown field it stopped at, which is the file's own spelling. A
/// line break in it must not start a line of the refusal and an escape sequence
/// must not rewrite the ones before it, in the human refusal and in the finding
/// `--format json` carries (DEC-2032.1, #2070, #2084).
#[test]
fn a_base_snapshot_that_does_not_decode_is_refused_with_its_text_escaped() {
    let d = Demo::new("basescaped");
    d.table(ONE_COLUMN);
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();
    let path = d.dir.join("base.json");
    let base = path.to_str().unwrap();
    let refusal = |snapshot: &serde_json::Value, args: &[&str]| {
        std::fs::write(&path, snapshot.to_string()).unwrap();
        let mut argv = vec!["plan", "--check", "--base", base];
        argv.extend_from_slice(args);
        let o = d.run(&argv);
        assert_eq!(code(&o), 1, "{}", stderr(&o));
        o
    };

    // The field is control-laden: the refusal stays one line with the field shown.
    let field = "x\n\u{1b}[31mred\r\u{202e}";
    let shown = "x\\n\\u{1b}[31mred\\r\\u{202e}";
    let expected = format!(
        "baseline file `{}`: malformed: unknown field `{shown}`",
        path.display()
    );
    let o = refusal(&serde_json::json!({"version": 6, field: 1}), &[]);
    let e = stderr(&o);
    let body = e.strip_suffix('\n').unwrap_or(&e);
    assert!(!body.chars().any(char::is_control), "{e:?}");
    assert!(body.starts_with("error: "), "{e:?}");
    assert!(body.contains(&expected), "{e:?}");

    // The JSON envelope escapes control characters itself, so the finding's text
    // decodes to the escaped sentence, with no control character left in it.
    let o = refusal(
        &serde_json::json!({"version": 6, field: 1}),
        &["--format", "json"],
    );
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(v["findings"][0]["id"], "baseline.unreadable", "{v}");
    let message = v["findings"][0]["message"].as_str().unwrap();
    assert!(!message.chars().any(char::is_control), "{message:?}");
    assert!(message.contains(&expected), "{message:?}");

    // Negative: a field with nothing to escape is shown as the file spells it.
    let o = refusal(&serde_json::json!({"version": 6, "extra": 1}), &[]);
    assert!(
        stderr(&o).contains(&format!(
            "baseline file `{}`: malformed: unknown field `extra`",
            path.display()
        )),
        "{}",
        stderr(&o)
    );

    // Negative: a snapshot that is only unknown to this version is refused by its
    // version and the remedy, as it was, and not as a malformed one.
    let o = refusal(&serde_json::json!({"version": 999}), &[]);
    let e = stderr(&o);
    assert!(
        e.contains(&format!(
            "baseline file `{}`: this is a version 999 state and this build of pbps reads version ",
            path.display()
        )) && e.contains(
            "It was recorded by a newer pbps; upgrade this one rather than reading it partially."
        ),
        "{e}"
    );
    assert!(!e.contains("malformed"), "{e}");
}

/// `--check` is the file check CI runs: it changes nothing and connects to
/// nothing. Refusing an explicit `--dev` is not enough — a `dev:` block in
/// pbps.yml would otherwise start a container behind the same command.
#[test]
fn check_mode_ignores_a_configured_dev_database() {
    let d = Demo::new("checkdev");
    std::fs::write(
        d.dir.join("pbps.yml"),
        "dialect: mssql\ndev:\n  url_env: PBPS_NO_SUCH_VARIABLE\n",
    )
    .unwrap();
    d.table(ONE_COLUMN);
    d.run(&["plan"]);
    d.commit();

    // The variable is deliberately unset: reaching `dev::spec` at all fails on
    // it, so a pass proves the dev database was never resolved.
    let o = d.run(&["plan", "--check"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    assert!(
        !stderr(&o).contains("PBPS_NO_SUCH_VARIABLE"),
        "{}",
        stderr(&o)
    );

    // The flag is still refused outright, because asking for one explicitly and
    // being silently ignored is worse than being told.
    let o = d.run(&["plan", "--check", "--dev", "docker://mssql"]);
    assert_eq!(code(&o), 1);
    assert!(stderr(&o).contains("--check"), "{}", stderr(&o));
}

/// `depends_on:` exists for the edges the identifier scan cannot see. Bootstrap
/// builds from nothing and so drops the online strategies, but dropping the
/// dependencies with them would make it emit a dependent module first and fail
/// on declarations that plan perfectly well.
#[test]
fn bootstrap_honours_declared_module_dependencies() {
    let d = Demo::new("bootdeps");
    d.table(ONE_COLUMN);
    // Neither definition names the other, so only `depends_on:` can order them.
    d.module(
        "dbo.first.yml",
        "view: dbo.first\ndefinition: |-\n  SELECT id FROM dbo.t\n",
    );
    d.module(
        "dbo.second.yml",
        "view: dbo.second\ndepends_on: [dbo.first]\ndefinition: |-\n  SELECT id FROM dbo.t\n",
    );
    d.run(&["plan"]);

    let sql_path = d.dir.join("boot.sql");
    let o = d.run(&["bootstrap", "--sql", sql_path.to_str().unwrap()]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let sql = std::fs::read_to_string(&sql_path).unwrap();
    let first = sql.find("[dbo].[first]").expect(&sql);
    let second = sql.find("[dbo].[second]").expect(&sql);
    assert!(first < second, "dependency order was discarded:\n{sql}");
}

/// `depends_on:` lists that close a cycle ask for two orders at once, and a
/// plan in name order would break one without saying which: refused by name
/// before anything is planned (#2083, DEC-2083.1). The same views with the
/// cycle opened plan.
#[test]
fn a_depends_on_cycle_is_refused_before_planning() {
    let d = Demo::new("depcycle");
    d.table(ONE_COLUMN);
    for (name, on) in [("a", "c"), ("b", "a"), ("c", "b")] {
        d.module(
            &format!("dbo.{name}.yml"),
            &format!(
                "view: dbo.{name}\ndepends_on: [dbo.{on}]\ndefinition: |-\n  SELECT id FROM dbo.t\n"
            ),
        );
    }
    let o = d.run(&["plan"]);
    assert_ne!(code(&o), 0, "{}", stdout(&o));
    assert!(
        stderr(&o).contains("`dbo.a`, `dbo.b`, `dbo.c` close a cycle"),
        "{}",
        stderr(&o)
    );
    assert!(
        !d.dir.join("plans").exists()
            || std::fs::read_dir(d.dir.join("plans"))
                .unwrap()
                .next()
                .is_none()
    );

    d.module(
        "dbo.a.yml",
        "view: dbo.a\ndefinition: |-\n  SELECT id FROM dbo.t\n",
    );
    let o = d.run(&["plan"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));

    // A view listing itself is a cycle of one, refused the same way by an
    // offline plan (#2189 review).
    d.module(
        "dbo.a.yml",
        "view: dbo.a\ndepends_on: [dbo.a]\ndefinition: |-\n  SELECT id FROM dbo.t\n",
    );
    let o = d.run(&["plan"]);
    assert_ne!(code(&o), 0, "{}", stdout(&o));
    assert!(
        stderr(&o).contains("`dbo.a` lists itself"),
        "{}",
        stderr(&o)
    );
    d.module(
        "dbo.a.yml",
        "view: dbo.a\ndefinition: |-\n  SELECT id FROM dbo.t\n",
    );

    // Negative: a revision that reverses a committed edge. The baseline's
    // `b -> a` is not carried beside the declared `a -> b` while `b` is
    // still declared, so nothing closes (#2083 review).
    d.commit();
    d.module(
        "dbo.a.yml",
        "view: dbo.a\ndepends_on: [dbo.b]\ndefinition: |-\n  SELECT id FROM dbo.t\n",
    );
    d.module(
        "dbo.b.yml",
        "view: dbo.b\ndefinition: |-\n  SELECT id FROM dbo.t\n",
    );
    let o = d.run(&["plan"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
}

/// Bootstrap builds what the identity file knows; a declared role (or
/// table) it does not know would be skipped silently, and the empty state
/// recorded as the whole one. Refused by name, with `pbps plan` as the
/// remedy (DECISIONS 109).
#[test]
fn bootstrap_refuses_a_declared_object_the_identity_file_does_not_know() {
    let d = Demo::new("bootids");
    std::fs::create_dir_all(d.dir.join("schema").join("roles")).unwrap();
    std::fs::write(
        d.dir.join("schema").join("roles").join("reporting.yml"),
        "role: reporting\ngrants:\n  schema::dbo: [select]\n",
    )
    .unwrap();
    // A role-only project, never planned: the identity file is empty.
    let sql_path = d.dir.join("boot.sql");
    let o = d.run(&["bootstrap", "--sql", sql_path.to_str().unwrap()]);
    assert_ne!(code(&o), 0, "{}", stdout(&o));
    assert!(
        stderr(&o).contains("role reporting") && stderr(&o).contains("pbps plan"),
        "{}",
        stderr(&o)
    );
    assert!(!sql_path.exists(), "nothing was written");

    // Planned, it builds; a table added after that plan is refused the same
    // way, by name.
    assert_eq!(code(&d.run(&["plan"])), 0);
    let o = d.run(&["bootstrap", "--sql", sql_path.to_str().unwrap()]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    assert!(
        std::fs::read_to_string(&sql_path)
            .unwrap()
            .contains("CREATE ROLE [reporting]")
    );
    d.table(ONE_COLUMN);
    let o = d.run(&["bootstrap", "--sql", sql_path.to_str().unwrap()]);
    assert_ne!(code(&o), 0, "{}", stdout(&o));
    assert!(stderr(&o).contains("dbo.t"), "{}", stderr(&o));
}

// ---- Phase 3.1: one machine-readable shape, and three exit codes ----

/// The whole point of the JSON view is that a frontend can point at the line
/// without re-parsing a rendered diagnostic.
#[test]
fn validate_json_carries_the_id_the_file_and_the_line() {
    let d = Demo::new("vjson");
    // A semantic error rather than a dialect one: only the loader has a span,
    // because the dialect is span-free by design (constraint 1 in CLAUDE.md).
    // A second word alone now loads as an operator class (DEC-1169.1), so the
    // malformed key needs a third word that is not a direction.
    d.table("table: dbo.t\ncolumns:\n  id: {type: bigint}\nindexes:\n  ix:\n    columns: [id some_class sideways]\n");

    let o = d.run(&["validate", "--format", "json"]);
    assert_eq!(code(&o), FINDING, "{}", stderr(&o));
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();

    assert_eq!(v["schema_version"], 1);
    assert_eq!(v["command"], "validate");
    assert_eq!(v["result"], "findings");
    let f = &v["findings"][0];
    assert_eq!(f["id"], "load.semantic", "{v}");
    assert_eq!(f["severity"], "error");
    assert!(
        f["location"]["file"]
            .as_str()
            .unwrap()
            .ends_with("dbo.t.yml"),
        "{v}"
    );
    assert_eq!(f["location"]["line"], 6, "{v}");
}

/// A successful run must still produce the envelope: a consumer that only ever
/// sees JSON when something is wrong cannot tell "clean" from "did not run".
#[test]
fn validate_json_of_a_clean_project_is_ok_with_no_findings() {
    let d = Demo::new("vjsonok");
    d.table(ONE_COLUMN);

    let o = d.run(&["validate", "--format", "json"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(v["result"], "ok");
    assert_eq!(v["findings"].as_array().unwrap().len(), 0);
    assert_eq!(v["data"]["tables"], 1);
    assert_eq!(v["data"]["dialect"], "mssql");
}

/// `fmt --check` and `fmt` answer the same question and must not need two
/// parsers; `mode` is what separates "must be fixed" from "was fixed".
#[test]
fn fmt_json_names_each_file_and_which_mode_ran() {
    let d = Demo::new("fjson");
    d.table("table:  dbo.t\ncolumns:\n  id:  {type: BIGINT}\n");
    let other = d.dir.join("schema").join("other.yml");
    std::fs::write(&other, "table: dbo.other\ncolumns: {id: {type: BIGINT}}\n").unwrap();
    let paths = [d.dir.join("schema").join("dbo.t.yml"), other];
    let original: Vec<_> = paths.iter().map(|p| std::fs::read(p).unwrap()).collect();

    let o = d.run(&["fmt", "--check", "--format", "json"]);
    assert_eq!(code(&o), FINDING, "{}", stderr(&o));
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(v["data"]["mode"], "check");
    assert_eq!(v["findings"][0]["id"], "fmt.not-canonical");
    assert_eq!(v["findings"][0]["remedy"], "pbps fmt");
    assert_eq!(v["data"]["checked"], 2);
    assert_eq!(v["data"]["changed"], 2);
    for (path, original) in paths.iter().zip(original) {
        assert_eq!(std::fs::read(path).unwrap(), original);
    }

    let o = d.run(&["fmt", "--format", "json"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(v["data"]["mode"], "write");
    assert_eq!(v["result"], "ok", "a file that was fixed is not a finding");
    assert_eq!(v["findings"][0]["id"], "fmt.rewritten");
    assert_eq!(v["findings"][0]["severity"], "note");
    assert_eq!(v["data"]["checked"], 2);
    assert_eq!(v["data"]["changed"], 2);
    assert_eq!(v["findings"].as_array().unwrap().len(), paths.len());
    for path in paths {
        assert!(
            v["findings"]
                .as_array()
                .unwrap()
                .iter()
                .any(|f| { std::path::Path::new(f["location"]["file"].as_str().unwrap()) == path })
        );
    }
}

/// The negative case the split exists for: a project that cannot be found is a
/// tool failure, not a finding, and the two must not share an exit code — a
/// drift-watch pipeline routes them to different people (SPEC §14.1).
#[test]
fn a_broken_declaration_and_a_missing_project_have_different_exit_codes() {
    let d = Demo::new("codes");
    d.table("table: no_schema_prefix\ncolumns:\n  a: {type: int}\n");
    assert_eq!(code(&d.run(&["validate"])), FINDING);

    let nowhere = std::env::temp_dir().join(format!("pbps-none-{}", std::process::id()));
    std::fs::create_dir_all(&nowhere).unwrap();
    let o = Command::new(BIN)
        .arg("--project")
        .arg(&nowhere)
        .arg("validate")
        .output()
        .unwrap();
    assert_eq!(code(&o), 1, "{}", stderr(&o));
    let _ = std::fs::remove_dir_all(&nowhere);
}

/// `--format text` was the spelling the connected commands took before `human`
/// became the one word across all of them; a pipeline already passing it must
/// not break to gain a synonym.
#[test]
fn text_is_still_accepted_as_a_name_for_human() {
    let d = Demo::new("alias");
    d.table(ONE_COLUMN);
    assert_eq!(code(&d.run(&["validate", "--format", "text"])), 0);
    assert_eq!(code(&d.run(&["validate", "--format", "human"])), 0);
}

// ---- Phase 3.1: the plan summary and `explain` ----

/// A plan builder for the explain tests: two changes, three risk classes, one
/// table — enough that a summary and a grouped risk list have something to say.
fn risky_plan(d: &Demo) -> PathBuf {
    d.table(concat!(
        "table: dbo.customer\n",
        "columns:\n",
        "  id: {type: bigint, nullable: false}\n",
        "  pii: {type: nvarchar(50)}\n",
        "  code: {type: nvarchar(20)}\n",
        "primary_key: [id]\n"
    ));
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();
    d.table(concat!(
        "table: dbo.customer\n",
        "columns:\n",
        "  id: {type: bigint, nullable: false}\n",
        "  code: {type: nvarchar(10), nullable: false}\n",
        "primary_key: [id]\n"
    ));
    assert_eq!(
        code(&d.run(&["drop", "dbo.customer.pii", "--reason", "REG-1"])),
        0
    );
    let path = d.dir.join("plan.json");
    let o = d.run(&["plan", "--out", path.to_str().unwrap()]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    path
}

/// The first screenful has to say how big the plan is and what kind of trouble
/// it carries; a sixty-table plan and a one-table drop must not open the same
/// way.
#[test]
fn every_plan_opens_with_a_summary_of_its_size_and_risks() {
    let d = Demo::new("summary");
    risky_plan(&d);
    let out = stdout(&d.run(&["plan"]));

    assert!(out.contains("2 change(s) across 1 table(s)"), "{out}");
    assert!(out.contains("destructive"), "{out}");
    assert!(
        out.contains("data can be lost"),
        "the class must be explained, not just named: {out}"
    );
    // The summary comes before the change list, or it is not a summary.
    let summary_at = out.find("2 change(s) across").unwrap();
    let list_at = out.find("drop column pii").unwrap();
    assert!(summary_at < list_at, "{out}");
}

#[test]
fn dropping_a_unique_constraint_explains_data_and_uniqueness_risks() {
    let d = Demo::new("unique-risk-explanation");
    d.table(&format!("{ONE_COLUMN}unique:\n  uq_id: [id]\n"));
    let first = d.run(&["plan"]);
    assert_eq!(code(&first), 0, "{}", stderr(&first));
    d.commit();
    d.table(ONE_COLUMN);
    let path = d.dir.join("unique-drop.json");
    let plan = d.run(&["plan", "--out", path.to_str().unwrap()]);
    assert_eq!(code(&plan), 0, "{}", stderr(&plan));
    let out = stdout(&plan);
    assert!(out.contains("1 change(s)"), "{out}");
    assert!(out.contains("- unique constraint uq_id"), "{out}");
    assert!(out.contains("--allow destructive"), "{out}");
    let summary = out
        .lines()
        .find(|line| line.trim_start().starts_with("destructive"))
        .expect("the destructive class is explained in the summary");
    let advice = out
        .lines()
        .find(|line| line.contains("Some of them are destructive"))
        .expect("the approval advice explains the destructive risk");
    for explanation in [summary, advice] {
        assert!(explanation.contains("data"), "{explanation}");
        assert!(
            explanation.contains("uniqueness guarantee"),
            "{explanation}"
        );
        assert!(!explanation.contains("will lose data"), "{explanation}");
        assert!(!explanation.contains("data is lost"), "{explanation}");
    }
    let explained = d.run(&["explain", "--plan", path.to_str().unwrap()]);
    assert_eq!(code(&explained), 0, "{}", stderr(&explained));
    assert!(
        stdout(&explained).contains("uniqueness guarantee"),
        "{}",
        stdout(&explained)
    );
    let json = d.run(&[
        "explain",
        "--plan",
        path.to_str().unwrap(),
        "--format",
        "json",
    ]);
    assert_eq!(code(&json), 0, "{}", stderr(&json));
    let v: serde_json::Value = serde_json::from_str(&stdout(&json)).unwrap();
    let risks = v["data"]["risks"].as_array().unwrap();
    assert_eq!(risks.len(), 1, "{v}");
    assert_eq!(risks[0]["class"], "destructive");
    let why = risks[0]["why"].as_str().unwrap();
    assert!(
        why.contains("data can be lost") && why.contains("uniqueness guarantee"),
        "{why}"
    );
}

/// A plan with nothing risky in it must say so, rather than leaving the reader
/// to notice an absence.
#[test]
fn a_plan_with_no_risk_says_it_needs_no_allow() {
    let d = Demo::new("norisk");
    d.table(ONE_COLUMN);
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();
    d.table(
        "table: dbo.t\ncolumns:\n  id: {type: bigint, nullable: false}\n  extra: {type: int}\n",
    );

    let out = stdout(&d.run(&["plan"]));
    assert!(out.contains("needs no --allow"), "{out}");
    assert!(!out.contains("needs approval to apply"), "{out}");
    assert!(!out.contains("uniqueness guarantee"), "{out}");
}

/// `explain` is for the reviewer at the deployment gate: no checkout, no
/// credentials, and every question they have to answer in one place.
#[test]
fn explain_answers_the_reviewers_questions_without_a_connection() {
    let d = Demo::new("explain");
    let plan = risky_plan(&d);

    let o = d.run(&["explain", "--plan", plan.to_str().unwrap()]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let out = stdout(&o);

    // What, why, how, and the exact command that approves it.
    assert!(out.contains("drop column pii"), "{out}");
    assert!(out.contains("data can be lost"), "{out}");
    assert!(
        out.contains("one transaction, all or nothing"),
        "the execution mode must be stated: {out}"
    );
    // The risks are named with what each one means; the *approval command* is
    // asserted separately, on an applyable plan — this fixture is a preview,
    // which has nothing to approve.
    assert!(out.contains("destructive"), "{out}");
    assert!(out.contains("narrowing"), "{out}");
    assert!(out.contains("not-null"), "{out}");
    // The probes are what a reviewer most wants and cannot get from plan.sql.
    assert!(
        out.contains("Checks that run before the first statement"),
        "{out}"
    );
    assert!(out.contains("NOT NULL would reject"), "{out}");
    // And the one thing the file cannot answer must be named as unanswered
    // rather than quietly omitted.
    assert!(out.contains("Not checked: no --db or --env"), "{out}");
}

/// An offline plan is a preview, and a reviewer must not be able to read this
/// output and believe they are approving something applyable (SPEC §7.3).
#[test]
fn explain_says_a_preview_is_a_preview() {
    let d = Demo::new("explainprev");
    let plan = risky_plan(&d);
    let out = stdout(&d.run(&["explain", "--plan", plan.to_str().unwrap()]));
    assert!(out.contains("`apply` will refuse it"), "{out}");

    let v: serde_json::Value = serde_json::from_str(&stdout(&d.run(&[
        "explain",
        "--plan",
        plan.to_str().unwrap(),
        "--format",
        "json",
    ])))
    .unwrap();
    assert_eq!(v["data"]["applyable"], false);
    assert_eq!(v["findings"][0]["id"], "plan.preview");
}

/// The checksum is what makes the approval mean something: it is what `apply`
/// recomputes, so the reviewer has to be shown the one they are approving.
#[test]
fn explain_json_carries_the_checksum_and_the_risk_detail() {
    let d = Demo::new("explainjson");
    let plan = risky_plan(&d);
    let o = d.run(&[
        "explain",
        "--plan",
        plan.to_str().unwrap(),
        "--format",
        "json",
    ]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();

    assert_eq!(v["command"], "explain");
    assert_eq!(v["data"]["mode"], "transactional");
    assert_eq!(v["data"]["change_count"], 2);
    assert_eq!(v["data"]["table_count"], 1);
    assert_eq!(v["data"]["checksum"].as_str().unwrap().len(), 64);
    assert_eq!(v["data"]["risks"][0]["class"], "destructive");
    assert!(!v["data"]["risks"][0]["why"].as_str().unwrap().is_empty());
    assert_eq!(v["data"]["probes"].as_array().unwrap().len(), 2);
    // Both of this plan's checks can be asked, so nothing is left unchecked;
    // the list is present and empty rather than missing (#478).
    assert_eq!(v["data"]["unchecked"], serde_json::json!([]));
    // No target was given, so the field must be absent rather than a guess.
    assert!(v["data"].get("target").is_none(), "{v}");
}

/// A check the plan implies but cannot ask beforehand — here a filtered unique
/// index over a row the same plan writes — is named in both review formats
/// with its reason, apart from the probes that do run. `apply` already said
/// so as it ran; the reviewer approving the plan must see it first (#478).
#[test]
fn explain_names_a_check_that_cannot_run_before_the_plan() {
    let declaration = concat!(
        "table: dbo.unbuilt\n",
        "columns:\n",
        "  code: {type: varchar(20), nullable: false}\n",
        "primary_key: {name: pk_unbuilt, columns: [code]}\n",
    );
    for skipped in [true, false] {
        let d = Demo::new(if skipped {
            "explainskip"
        } else {
            "explainnoskip"
        });
        d.table(&format!(
            "{declaration}data:\n  mode: ensure\n  rows: {{}}\n"
        ));
        assert_eq!(code(&d.run(&["plan"])), 0);
        d.commit();
        // The negative keeps the ordinary unique index, which is probed, and
        // drops only what makes the filtered one unanswerable.
        let (indexes, rows) = if skipped {
            (
                "indexes:\n  ix_ordinary: {columns: [code], unique: true}\n  \
                 ix_unchecked: {columns: [code], unique: true, where: 'code IS NOT NULL'}\n",
                "    next: {}\n",
            )
        } else {
            (
                "indexes:\n  ix_ordinary: {columns: [code], unique: true}\n",
                "    {}\n",
            )
        };
        d.table(&format!(
            "{declaration}{indexes}data:\n  mode: ensure\n  rows:\n{rows}"
        ));
        let path = d.dir.join("plan.json");
        let made = d.run(&["plan", "--out", path.to_str().unwrap()]);
        assert_eq!(code(&made), 0, "{}", stderr(&made));

        let human = d.run(&["explain", "--plan", path.to_str().unwrap()]);
        assert_eq!(code(&human), 0, "{}", stderr(&human));
        let out = stdout(&human);
        assert!(out.contains("ix_ordinary"), "the probe still runs: {out}");
        assert_eq!(
            out.contains("Checks that cannot run before the plan"),
            skipped,
            "{out}"
        );
        assert_eq!(
            out.contains(
                "new unique index ix_unchecked on dbo.unbuilt: the planned index values or \
                 predicate cannot be evaluated before apply"
            ),
            skipped,
            "{out}"
        );

        let json = d.run(&[
            "explain",
            "--plan",
            path.to_str().unwrap(),
            "--format",
            "json",
        ]);
        assert_eq!(code(&json), 0, "{}", stderr(&json));
        let v: serde_json::Value = serde_json::from_str(&stdout(&json)).unwrap();
        let unchecked = v["data"]["unchecked"].as_array().expect("always present");
        let probes = v["data"]["probes"].as_array().unwrap();
        assert!(
            probes
                .iter()
                .any(|p| p.as_str().unwrap().contains("ix_ordinary")),
            "{v}"
        );
        // Never in both lists: an unasked check is not a probe that runs.
        assert!(
            !probes
                .iter()
                .any(|p| p.as_str().unwrap().contains("ix_unchecked")),
            "{v}"
        );
        if skipped {
            assert_eq!(unchecked.len(), 1, "{v}");
            assert_eq!(
                unchecked[0]["check"],
                "new unique index ix_unchecked on dbo.unbuilt"
            );
            assert_eq!(
                unchecked[0]["reason"],
                "the planned index values or predicate cannot be evaluated before apply"
            );
        } else {
            assert!(unchecked.is_empty(), "{v}");
        }
    }
}

/// Explaining is not gating. A plan full of destructive changes is exactly what
/// this command exists to describe, and failing on one would make the
/// reviewer's own tool look broken in their terminal.
#[test]
fn explain_never_fails_on_a_risky_plan() {
    let d = Demo::new("explainexit");
    let plan = risky_plan(&d);
    assert_eq!(
        code(&d.run(&["explain", "--plan", plan.to_str().unwrap()])),
        0
    );

    // But a plan that is not there, or not a plan, is a tool failure.
    let o = d.run(&["explain", "--plan", "nowhere.json"]);
    assert_eq!(code(&o), 1, "{}", stderr(&o));
    std::fs::write(d.dir.join("junk.json"), "{\"nope\": 1}").unwrap();
    let o = d.run(&[
        "explain",
        "--plan",
        d.dir.join("junk.json").to_str().unwrap(),
    ]);
    assert_eq!(code(&o), 1, "{}", stderr(&o));
}

// ---- Phase 3.1: `doctor` ----

/// The point of the command: everything wrong with the project in one run,
/// rather than one thing per command over two days.
#[test]
fn doctor_reports_the_project_and_never_writes() {
    let d = Demo::new("doctor");
    d.table(ONE_COLUMN);
    d.commit();

    let o = d.run(&["doctor"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let out = stdout(&o);
    assert!(out.contains("pbps.yml"), "{out}");
    assert!(out.contains("1 table(s)"), "{out}");
    assert!(
        out.contains("no environments are configured"),
        "an unconfigured estate must be said out loud: {out}"
    );
    // Nothing this command does may create the identity file: it is the command
    // someone runs when they are not yet sure what they are pointed at.
    assert!(!d.ids_dir().exists(), "doctor must not write");
}

/// `doctor` runs `validate` rather than a second copy of it, so a broken
/// declaration has to reach the report with the same id `validate` gives it.
#[test]
fn doctor_reports_the_same_finding_validate_would() {
    let d = Demo::new("doctorvalidate");
    d.table("table: dbo.t\ncolumns:\n  id: {type: jsonb}\n");

    let doctored: serde_json::Value =
        serde_json::from_str(&stdout(&d.run(&["doctor", "--format", "json"]))).unwrap();
    let validated: serde_json::Value =
        serde_json::from_str(&stdout(&d.run(&["validate", "--format", "json"]))).unwrap();

    assert_eq!(doctored["findings"][0]["id"], "dialect.rejected");
    assert_eq!(
        doctored["findings"][0]["message"], validated["findings"][0]["message"],
        "the two must not be able to disagree"
    );
    assert_eq!(code(&d.run(&["doctor"])), FINDING);
}

/// An environment naming a variable nobody exported is the single most common
/// first-run failure, and it must not take the rest of the report down with it.
#[test]
fn doctor_names_an_unset_connection_variable_without_echoing_anything() {
    let d = Demo::new("doctorenv");
    d.table(ONE_COLUMN);
    std::fs::write(
        d.dir.join("pbps.yml"),
        "dialect: mssql\nenvironments:\n  prod:\n    url_env: PBPS_DOCTOR_UNSET\n",
    )
    .unwrap();

    let o = d.run(&["doctor"]);
    // Exit 1, not 2: `doctor` could not look at this environment, so it did not
    // answer its own question about it (SPEC 9.8, and see `doctor::outcome`).
    assert_eq!(code(&o), 1, "{}", stderr(&o));
    let out = stdout(&o);
    assert!(out.contains("PBPS_DOCTOR_UNSET"), "{out}");
    assert!(out.contains("unconfigured"), "{out}");
    // The project half of the report still ran.
    assert!(out.contains("1 table(s)"), "{out}");
}

/// The negative case for the split: a checkout with no commits and no checkout
/// at all have different remedies, and one message for both sends the user to
/// the wrong one.
#[test]
fn doctor_tells_an_empty_checkout_from_no_checkout() {
    let d = Demo::new("doctorgit");
    d.table(ONE_COLUMN);

    let out = stdout(&d.run(&["doctor"]));
    assert!(out.contains("no commits yet"), "{out}");
    assert!(out.contains("git add -A && git commit"), "{out}");
    assert!(!out.contains("not inside a git checkout"), "{out}");

    d.commit();
    let out = stdout(&d.run(&["doctor"]));
    assert!(!out.contains("no commits yet"), "{out}");
}

/// `doctor`'s permissions query has never met a real `sys.fn_my_permissions`
/// until this runs, and a catalog query that is wrong offline is wrong
/// silently: it returns an empty set, which `missing` reads as "this account
/// holds nothing" and reports as one error per required permission. Only a live
/// server can tell the two apart.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn doctor_against_a_real_server_reads_its_edition_and_permissions() {
    let Ok(connection) = std::env::var("PBPS_TEST_DB") else {
        panic!("PBPS_TEST_DB is not set");
    };
    let d = Demo::new("doctor-live");
    d.table(ONE_COLUMN);
    d.commit();
    let var = format!("PBPS_DOCTOR_LIVE_{}", std::process::id());
    std::fs::write(
        d.dir.join("pbps.yml"),
        format!("dialect: mssql\nenvironments:\n  test:\n    url_env: {var}\n"),
    )
    .unwrap();

    let o = Command::new(BIN)
        .arg("--project")
        .arg(&d.dir)
        .args(["doctor", "--format", "json"])
        .env(&var, &connection)
        .output()
        .unwrap();
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    let env = &v["data"]["environments"][0];

    assert_eq!(env["environment"], "test", "{v}");
    assert!(
        env["server_version"]
            .as_str()
            .is_some_and(|s| !s.is_empty()),
        "{v}"
    );
    assert!(
        env["edition"].as_str().is_some_and(|s| !s.is_empty()),
        "{v}"
    );
    // The container runs Developer edition, which does support ONLINE. The
    // assertion is on the field being answered at all: `None` would mean the
    // SERVERPROPERTY read failed and the report silently said nothing.
    assert!(env["supports_online"].is_boolean(), "{v}");
    // The account the test container gives us is `sa`, which holds CONTROL.
    // Anything in this list means the permissions query came back empty or the
    // names it returns are not the ones `REQUIRED` spells.
    assert_eq!(
        env["missing_permissions"].as_array().unwrap().len(),
        0,
        "the deployment account should hold everything: {v}"
    );
    // A database with a ledger is ready; one without has never been touched.
    // Both are legitimate here, and neither is unreachable.
    assert!(
        matches!(env["state"].as_str(), Some("ready" | "uninitialized")),
        "{v}"
    );
    assert!(
        !stdout(&o).contains("Password"),
        "no part of a connection string may reach the report"
    );
}

/// #676: doctor asks about a declared column under the name its environment
/// has for it. A plan about to rename `label` to `caption` has not reached the
/// database yet, and `sp_rename` keeps a column's grants with it, so the
/// account holding `SELECT` and `UPDATE` on `label` is ready. Asked about
/// `caption`, which the catalog does not hold yet, doctor reported a gap the
/// account does not have and named a column that does not exist.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB"]
fn doctor_asks_about_a_column_under_the_name_a_pending_rename_has_not_changed_yet() {
    let server = std::env::var("PBPS_TEST_DB").expect("PBPS_TEST_DB");
    let db = OwnDatabase::new(&server, "doctorcol676");
    let login = format!("pbps_flow_col676_{}", std::process::id());
    let password = "pbpsLeastPrivilege!1";
    on_server(
        &server,
        &format!("CREATE LOGIN [{login}] WITH PASSWORD = '{password}', CHECK_POLICY = OFF;"),
    );
    let ok = |o: std::process::Output| {
        assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    };
    let project = Demo::new("doctorcol676");
    let var = format!("PBPS_DOCTOR_COL676_{}", std::process::id());
    std::fs::write(
        project.dir.join("pbps.yml"),
        format!("dialect: mssql\nenvironments:\n  test:\n    url_env: {var}\n"),
    )
    .unwrap();
    let declared = |label: &str, extra: &str| {
        format!(
            "table: app.t\ncolumns:\n  code: {{type: int, nullable: false}}\n  \
             {label}: {{type: int}}\n{extra}primary_key: [code]\n\
             data:\n  mode: ensure\n  rows:\n    1: {{{label}: 1}}\n"
        )
    };
    on_server(db.connection(), "EXEC(N'CREATE SCHEMA app;');");
    project.table(&declared("label", ""));
    ok(project.run(&["plan"]));
    project.commit();
    ok(project.run(&["bootstrap", "--db", db.connection()]));
    on_server(
        db.connection(),
        &format!(
            "CREATE USER [{login}] FOR LOGIN [{login}];
             GRANT VIEW DEFINITION, ALTER, REFERENCES ON SCHEMA::app TO [{login}];
             GRANT SELECT, INSERT, UPDATE, DELETE, ALTER ON SCHEMA::dbo TO [{login}];
             GRANT CREATE TABLE, CREATE VIEW, CREATE PROCEDURE, CREATE FUNCTION TO [{login}];
             GRANT INSERT, DELETE ON OBJECT::app.t TO [{login}];
             GRANT SELECT ON app.t(code, label) TO [{login}];
             GRANT UPDATE ON app.t(label) TO [{login}];"
        ),
    );
    let base = db
        .connection()
        .split(';')
        .filter(|part| {
            let key = part.split('=').next().unwrap_or("").trim();
            !["user id", "uid", "password", "pwd"]
                .iter()
                .any(|credential| key.eq_ignore_ascii_case(credential))
        })
        .collect::<Vec<_>>()
        .join(";");
    let as_login = with_key(&with_key(&base, "User Id", &login), "Password", password);
    let diagnose = || {
        let output = Command::new(BIN)
            .arg("--project")
            .arg(&project.dir)
            .args(["doctor", "--format", "json"])
            .env(&var, &as_login)
            .output()
            .unwrap();
        let value: serde_json::Value = serde_json::from_str(&stdout(&output)).unwrap();
        value["data"]["environments"][0]["missing_permissions"]
            .as_array()
            .unwrap_or_else(|| panic!("no permission list: {value}"))
            .iter()
            .map(|gap| gap.as_str().unwrap().to_owned())
            .collect::<Vec<String>>()
    };
    let on_the_table = |gaps: &[String]| -> Vec<String> {
        gaps.iter()
            .filter(|g| g.contains("[app].[t]") || g.contains("app.t"))
            .filter(|g| g.starts_with("SELECT") || g.starts_with("UPDATE"))
            .cloned()
            .collect()
    };

    // The declaration renames `label`; the environment has not been changed.
    project.table(&declared("caption", ""));
    ok(project.run(&["rename", "app.t.label", "caption"]));
    ok(project.run(&["plan"]));
    project.commit();
    let pending = diagnose();
    assert!(on_the_table(&pending).is_empty(), "{pending:?}");
    assert!(
        !pending.iter().any(|g| g.contains("caption")),
        "{pending:?}"
    );

    // The grants follow the column through `sp_rename`, so the account really
    // was ready: the read-back and the `UPDATE` run under the new name.
    on_server(
        db.connection(),
        "EXEC sp_rename 'app.t.label', 'caption', 'COLUMN';",
    );
    on_server(
        &as_login,
        "SELECT code, caption FROM app.t; UPDATE app.t SET caption = caption WHERE code = 1;",
    );
    on_server(
        db.connection(),
        "EXEC sp_rename 'app.t.caption', 'label', 'COLUMN';",
    );

    // A column the environment still records but the declaration no longer
    // projects keeps its name, and its grants, until the plan runs. Here the
    // renamed column is dropped and a new `label` declared: it must not be
    // credited with the recorded `label`'s column grants.
    project.table(
        "table: app.t\ncolumns:\n  code: {type: int, nullable: false}\n\
         primary_key: [code]\ndata:\n  mode: ensure\n  rows:\n    1: {}\n",
    );
    ok(project.run(&[
        "drop",
        "app.t.caption",
        "--reason",
        "replaced by a new label",
    ]));
    ok(project.run(&["plan"]));
    project.commit();
    project.table(&declared("label", ""));
    ok(project.run(&["plan"]));
    project.commit();
    let reused = diagnose();
    assert!(!on_the_table(&reused).is_empty(), "{reused:?}");

    // A column this plan adds has no grant yet, and still needs one.
    project.table(&declared("label", "  note: {type: int}\n"));
    ok(project.run(&["plan"]));
    project.commit();
    let added = diagnose();
    assert!(!on_the_table(&added).is_empty(), "{added:?}");

    drop_test_login(&server, &login);
    drop(db);
}

/// #822: a user that cannot read the deployment lock is told, in SQL Server's
/// words, the one statement that repairs what its own catalog shows, and
/// running exactly that statement repairs it. With no permission at all the
/// table is invisible to the user (measured on 2025 RTM: `OBJECT_ID` is NULL,
/// as for a table that is not there), so the first statement is the table's
/// own `VIEW DEFINITION`, which shows no other schema's modules; once the
/// table is visible, a fresh `doctor` names its `SELECT`. The user's name holds a `]`, so each statement is run with its
/// placeholder replaced by the bracket-quoted name and nothing else changed.
/// Then the negative: a `DENY` through a role overrides the grant the remedy
/// names, the message says so, and running it leaves the finding in place.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB"]
fn doctor_mssql_lock_recovery_executes_the_emitted_statement() {
    let server = std::env::var("PBPS_TEST_DB").expect("PBPS_TEST_DB");
    let db = OwnDatabase::new(&server, "doctorlock822");
    let login = format!("pbps]lock822_{}", std::process::id());
    let quoted = format!("[{}]", login.replace(']', "]]"));
    let password = "pbpsLeastPrivilege!1";
    on_server(
        &server,
        &format!("CREATE LOGIN {quoted} WITH PASSWORD = '{password}', CHECK_POLICY = OFF;"),
    );
    let project = Demo::new("doctorlock822");
    let var = format!("PBPS_DOCTOR_LOCK822_{}", std::process::id());
    std::fs::write(
        project.dir.join("pbps.yml"),
        format!("dialect: mssql\nenvironments:\n  test:\n    url_env: {var}\n"),
    )
    .unwrap();
    on_server(db.connection(), "EXEC(N'CREATE SCHEMA app;');");
    project.table(
        "table: app.t\ncolumns:\n  code: {type: int, nullable: false}\nprimary_key: [code]\n",
    );
    let ok = |o: std::process::Output| {
        assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    };
    ok(project.run(&["plan"]));
    project.commit();
    ok(project.run(&["bootstrap", "--db", db.connection()]));
    on_server(
        db.connection(),
        &format!(
            "CREATE USER {quoted} FOR LOGIN {quoted};
             EXEC(N'CREATE SCHEMA other;');
             EXEC(N'CREATE PROCEDURE other.secret AS SELECT 42;');"
        ),
    );
    let base = db
        .connection()
        .split(';')
        .filter(|part| {
            let key = part.split('=').next().unwrap_or("").trim();
            !["user id", "uid", "password", "pwd"]
                .iter()
                .any(|credential| key.eq_ignore_ascii_case(credential))
        })
        .collect::<Vec<_>>()
        .join(";");
    let as_login = with_key(&with_key(&base, "User Id", &login), "Password", password);
    let reads_lock = || try_on_server(&as_login, "SELECT COUNT(*) FROM dbo.__pbps_lock;");
    // What the remedy must not open up: another schema's module definition.
    let sees_other_modules = || {
        try_on_server(
            &as_login,
            "IF OBJECT_DEFINITION(OBJECT_ID(N'other.secret')) IS NOT NULL \
             THROW 50000, 'visible', 1;",
        )
        .is_err()
    };
    let diagnose = || {
        let output = Command::new(BIN)
            .arg("--project")
            .arg(&project.dir)
            .args(["doctor", "--format", "json"])
            .env(&var, &as_login)
            .output()
            .unwrap();
        assert!(
            !stdout(&output).contains(password) && !stderr(&output).contains(password),
            "the password leaked"
        );
        let value: serde_json::Value = serde_json::from_str(&stdout(&output))
            .unwrap_or_else(|e| panic!("{e}: {}", stdout(&output)));
        let found: Vec<serde_json::Value> = value["findings"]
            .as_array()
            .unwrap_or_else(|| panic!("{value}"))
            .iter()
            .filter(|f| f["id"] == "state.lock-unknown")
            .cloned()
            .collect();
        assert!(found.len() <= 1, "{value}");
        (value.clone(), found.into_iter().next())
    };
    // The placeholder, quotes included, replaced by the name quoted as an
    // identifier, as the message says; every other byte as emitted.
    let run_remedy = |finding: &serde_json::Value| {
        let message = finding["message"].as_str().unwrap();
        assert!(message.contains("quotes included"), "{message}");
        let remedy = finding["remedy"].as_str().unwrap();
        assert_eq!(remedy.matches("\"<database user>\"").count(), 1, "{remedy}");
        on_server(
            db.connection(),
            &remedy.replace("\"<database user>\"", &quoted),
        );
    };

    let denied = reads_lock().expect_err("the user cannot read the lock");
    assert!(denied.contains("SELECT permission was denied"), "{denied}");
    let (report, first) = diagnose();
    let first = first.unwrap_or_else(|| panic!("no lock finding: {report}"));
    assert_eq!(first["severity"], "error", "{report}");
    assert_eq!(
        first["remedy"], "GRANT VIEW DEFINITION ON OBJECT::dbo.__pbps_lock TO \"<database user>\";",
        "an invisible table first, and only that table: {report}"
    );
    for foreign in ["public.", "USAGE", "pg_catalog"] {
        assert!(
            !first.to_string().contains(foreign),
            "{foreign:?} in {first}"
        );
    }
    assert!(!sees_other_modules());
    run_remedy(&first);
    reads_lock().expect_err("visibility is not SELECT");
    assert!(
        !sees_other_modules(),
        "the object's grant shows that object and nothing else"
    );

    let (report, second) = diagnose();
    let second = second.unwrap_or_else(|| panic!("the table gap remains: {report}"));
    assert_eq!(
        second["remedy"], "GRANT SELECT ON OBJECT::dbo.__pbps_lock TO \"<database user>\";",
        "then the table: {report}"
    );
    run_remedy(&second);
    reads_lock().expect("the user reads the lock itself");
    assert!(!sees_other_modules());
    let (report, cleared) = diagnose();
    assert!(cleared.is_none(), "{report}");

    // The negative: a DENY through a role beats the grant. The remedy still
    // names the table's SELECT, the message says a role's DENY overrides it,
    // and running it changes nothing.
    on_server(
        db.connection(),
        &format!(
            "CREATE ROLE pbps_lock822_deny; ALTER ROLE pbps_lock822_deny ADD MEMBER {quoted};
             DENY SELECT ON OBJECT::dbo.__pbps_lock TO pbps_lock822_deny;"
        ),
    );
    reads_lock().expect_err("the role's DENY wins");
    let (report, denied) = diagnose();
    let denied = denied.unwrap_or_else(|| panic!("no lock finding: {report}"));
    assert_eq!(denied["remedy"], second["remedy"], "{report}");
    assert!(
        denied["message"].as_str().unwrap().contains("DENY"),
        "{report}"
    );
    run_remedy(&denied);
    reads_lock().expect_err("a grant does not override a role's DENY");
    assert!(
        diagnose().1.is_some(),
        "the finding stays while the DENY does"
    );

    drop_test_login(&server, &login);
    drop(db);
}

/// Review of #1641: a visible object under the lock table's name that is not
/// a table — a view here — fails the lock read on its columns, and reads
/// `NULL` from the table-typed `OBJECT_ID` even to its owner. That is not an
/// invisible table, and no grant turns it into the lock, so `doctor` names no
/// statement: its remedy is to check again, after looking at what is there.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB"]
fn doctor_mssql_names_no_grant_for_a_lock_name_that_is_not_a_table() {
    let server = std::env::var("PBPS_TEST_DB").expect("PBPS_TEST_DB");
    let db = OwnDatabase::new(&server, "doctorlockview822");
    let login = format!("pbps_lockview822_{}", std::process::id());
    let password = "pbpsLeastPrivilege!1";
    on_server(
        &server,
        &format!("CREATE LOGIN [{login}] WITH PASSWORD = '{password}', CHECK_POLICY = OFF;"),
    );
    on_server(
        db.connection(),
        &format!(
            "EXEC(N'CREATE VIEW dbo.__pbps_lock AS SELECT 1 AS id;');
             CREATE USER [{login}] FOR LOGIN [{login}];
             GRANT VIEW DEFINITION, SELECT ON OBJECT::dbo.__pbps_lock TO [{login}];"
        ),
    );
    let project = Demo::new("doctorlockview822");
    let var = format!("PBPS_DOCTOR_LOCKVIEW822_{}", std::process::id());
    std::fs::write(
        project.dir.join("pbps.yml"),
        format!("dialect: mssql\nenvironments:\n  test:\n    url_env: {var}\n"),
    )
    .unwrap();
    project.table(
        "table: app.t\ncolumns:\n  code: {type: int, nullable: false}\nprimary_key: [code]\n",
    );
    assert_eq!(code(&project.run(&["plan"])), 0);
    project.commit();
    let base = db
        .connection()
        .split(';')
        .filter(|part| {
            let key = part.split('=').next().unwrap_or("").trim();
            !["user id", "uid", "password", "pwd"]
                .iter()
                .any(|credential| key.eq_ignore_ascii_case(credential))
        })
        .collect::<Vec<_>>()
        .join(";");
    let as_login = with_key(&with_key(&base, "User Id", &login), "Password", password);
    // The premise: the user sees the view, may select from it, and the lock
    // read still fails, on a column the view does not have.
    let refused = try_on_server(
        &as_login,
        "SELECT locked_by FROM dbo.__pbps_lock WHERE id = 1;",
    )
    .expect_err("the view is not the lock");
    assert!(refused.contains("Invalid column name"), "{refused}");

    let output = Command::new(BIN)
        .arg("--project")
        .arg(&project.dir)
        .args(["doctor", "--format", "json"])
        .env(&var, &as_login)
        .output()
        .unwrap();
    let report: serde_json::Value = serde_json::from_str(&stdout(&output))
        .unwrap_or_else(|e| panic!("{e}: {}", stdout(&output)));
    let lock: Vec<&serde_json::Value> = report["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["id"] == "state.lock-unknown")
        .collect();
    assert_eq!(lock.len(), 1, "{report}");
    assert_eq!(lock[0]["remedy"], "pbps doctor --env test", "{report}");
    assert!(
        lock[0]["message"]
            .as_str()
            .unwrap()
            .contains("nothing this user can see explains it"),
        "{report}"
    );
    assert!(!report.to_string().contains("GRANT"), "{report}");

    drop_test_login(&server, &login);
    drop(db);
}

/// The managed-table list must reach the SQL Server readiness query, including
/// for a declaration with no data block. Schema grants cannot answer whether
/// a narrower object/column grant or denial authorizes the actual probe.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB"]
fn doctor_accepts_complete_managed_column_select_and_names_the_missing_scope() {
    let server = std::env::var("PBPS_TEST_DB").expect("PBPS_TEST_DB");
    let db = OwnDatabase::new(&server, "doctorcol194");
    let login = format!("pbps_flow_col194_{}", std::process::id());
    let password = "pbpsLeastPrivilege!1";
    on_server(
        &server,
        &format!("CREATE LOGIN [{login}] WITH PASSWORD = '{password}', CHECK_POLICY = OFF;"),
    );
    on_server(
        db.connection(),
        &format!(
            "EXEC(N'CREATE SCHEMA app;');
             CREATE USER [{login}] FOR LOGIN [{login}];
             GRANT VIEW DEFINITION, ALTER, REFERENCES ON SCHEMA::app TO [{login}];
             GRANT SELECT, INSERT, DELETE, ALTER ON SCHEMA::dbo TO [{login}];
             GRANT CREATE TABLE, CREATE VIEW, CREATE PROCEDURE, CREATE FUNCTION TO [{login}]; \
             GRANT SELECT ON sys.sql_expression_dependencies TO [{login}];"
        ),
    );
    let base = db
        .connection()
        .split(';')
        .filter(|part| {
            let key = part.split('=').next().unwrap_or("").trim();
            !["user id", "uid", "password", "pwd"]
                .iter()
                .any(|credential| key.eq_ignore_ascii_case(credential))
        })
        .collect::<Vec<_>>()
        .join(";");
    let as_login = with_key(&base, "User Id", &login);
    let as_login = with_key(&as_login, "Password", password);
    let project = Demo::new("doctorcol194");
    project.table(
        "table: app.t\ncolumns:\n  code: {type: int, nullable: false}\n  label: {type: int}\n",
    );
    let var = format!("PBPS_DOCTOR_COL194_{}", std::process::id());
    std::fs::write(
        project.dir.join("pbps.yml"),
        format!("dialect: mssql\nenvironments:\n  test:\n    url_env: {var}\n"),
    )
    .unwrap();
    project.commit();
    let diagnose = || {
        let output = Command::new(BIN)
            .arg("--project")
            .arg(&project.dir)
            .args(["doctor", "--format", "json"])
            .env(&var, &as_login)
            .output()
            .unwrap();
        let value: serde_json::Value = serde_json::from_str(&stdout(&output)).unwrap();
        let gaps: Vec<String> = value["data"]["environments"][0]["missing_permissions"]
            .as_array()
            .unwrap_or_else(|| panic!("no permission list: {value}"))
            .iter()
            .map(|gap| {
                gap.as_str()
                    .unwrap()
                    .split(" — ")
                    .next()
                    .unwrap()
                    .to_owned()
            })
            .collect();
        (gaps, code(&output), value)
    };
    let absent = diagnose();
    on_server(
        db.connection(),
        &format!("GRANT SELECT ON SCHEMA::app TO [{login}];"),
    );
    let future_grant = diagnose();
    on_server(
        db.connection(),
        &format!(
            "REVOKE SELECT ON SCHEMA::app FROM [{login}];
             CREATE TABLE app.t (code int NOT NULL, label int NULL);
             CREATE TABLE app.unmanaged (id int);
             GRANT SELECT ON app.t(code) TO [{login}];
             GRANT SELECT ON app.t(label) TO [{login}];"
        ),
    );
    // Measure both premises under the actual deployment login. The unmanaged
    // table shares the schema but must not become an extra SELECT demand.
    on_server(
        &as_login,
        "IF HAS_PERMS_BY_NAME('[app]', 'SCHEMA', 'SELECT') <> 0
             THROW 51940, 'the fixture unexpectedly grants schema SELECT', 1;
         IF HAS_PERMS_BY_NAME('[app].[t]', 'OBJECT', 'SELECT') <> 0
             THROW 51941, 'the fixture unexpectedly grants object SELECT', 1;
         SELECT code, label FROM app.t;",
    );
    let complete_columns = diagnose();
    on_server(
        db.connection(),
        &format!("REVOKE SELECT ON app.t(label) FROM [{login}];"),
    );
    let one_short = diagnose();
    let missing_column_probe = try_on_server(&as_login, "SELECT code, label FROM app.t;");
    on_server(
        db.connection(),
        &format!("GRANT SELECT ON OBJECT::app.t TO [{login}];"),
    );
    let object_grant = diagnose();
    on_server(
        db.connection(),
        &format!(
            "REVOKE SELECT ON app.t(code) FROM [{login}];
             GRANT SELECT ON SCHEMA::app TO [{login}];
             DENY SELECT ON OBJECT::app.t TO [{login}];"
        ),
    );
    let object_deny = diagnose();
    let denied_probe = try_on_server(&as_login, "SELECT code, label FROM app.t;");
    drop_test_login(&server, &login);
    drop(db);

    assert!(
        missing_column_probe.is_err(),
        "an ungranted column cannot be read"
    );
    assert!(
        denied_probe.is_err(),
        "an object DENY defeats the schema grant"
    );
    for result in [&future_grant, &complete_columns, &object_grant] {
        assert!(result.0.is_empty(), "{}", result.2);
        assert_eq!(result.1, 0, "{}", result.2);
    }
    for (result, scope) in [
        (&absent, "SCHEMA::[app]"),
        (&one_short, "OBJECT::[app].[t]"),
        (&object_deny, "OBJECT::[app].[t]"),
    ] {
        assert_eq!(result.0, [format!("SELECT on {scope}")], "{}", result.2);
        assert_eq!(result.1, FINDING, "{}", result.2);
    }
}

/// The wiring, end to end: `doctor` reads each table's `data:` block out of
/// the declarations and asks for the DML that block can actually emit, at the
/// securable the engine authorizes it on.
///
/// The dialect's unit tests pin what `missing` does once it is told which
/// tables carry rows, and its live suite pins what a real server says about
/// object and schema scope. Neither can tell whether the CLI ever *looks* at
/// `data:` — an argument left at its default here would keep every one of them
/// green while `doctor` went on printing "ready" for an account that cannot
/// write a single declared row.
///
/// Five declarations against one login, because what is demanded is read off
/// the declaration alone: a table absent from the database falls back to its
/// schema, the same table present is asked on the object, a key-only table is
/// never asked for `UPDATE`, an `ensure` block with no row is asked for
/// nothing, and no block at all likewise.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn doctor_asks_for_the_dml_a_declared_data_block_needs() {
    let Ok(server) = std::env::var("PBPS_TEST_DB") else {
        panic!("PBPS_TEST_DB is not set");
    };
    let db = OwnDatabase::new(&server, "doctordml");
    let login = format!("pbps_flow_dml_{}", std::process::id());
    // Not a secret: this login exists for the length of one test inside a
    // throwaway container, and it is dropped below.
    let password = "pbpsLeastPrivilege!1";
    on_server(
        &server,
        &format!(
            "IF SUSER_ID('{login}') IS NOT NULL DROP LOGIN [{login}]; \
             CREATE LOGIN [{login}] WITH PASSWORD = '{password}', CHECK_POLICY = OFF;"
        ),
    );
    // Exactly the list `doctor` printed before reference data was on it: the
    // managed permissions on `app`, the ledger's own on `dbo` (its tables do
    // not exist yet, so those fall back to the schema), the four database
    // `CREATE`s, and the database-wide `VIEW DEFINITION` the count before a
    // reference-data `DELETE` asks for (DECISIONS 505). No DML anywhere near
    // `app`. `CREATE SCHEMA` has to be first in its batch, so it travels
    // inside an `EXEC`.
    on_server(
        db.connection(),
        &format!(
            "EXEC(N'CREATE SCHEMA app;'); \
             CREATE USER [{login}] FOR LOGIN [{login}]; \
             GRANT VIEW DEFINITION, SELECT, ALTER, REFERENCES ON SCHEMA::app TO [{login}]; \
             GRANT SELECT, INSERT, DELETE, ALTER ON SCHEMA::dbo TO [{login}]; \
             GRANT CREATE TABLE, CREATE VIEW, CREATE PROCEDURE, CREATE FUNCTION TO [{login}]; \
             GRANT SELECT ON sys.sql_expression_dependencies TO [{login}]; \
             GRANT VIEW DEFINITION TO [{login}];"
        ),
    );

    let base = server
        .split(';')
        .filter(|p| {
            let k = p
                .split('=')
                .next()
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase();
            !matches!(
                k.as_str(),
                "user id" | "uid" | "password" | "pwd" | "database"
            )
        })
        .collect::<Vec<_>>()
        .join(";");
    let as_login = with_key(&base, "User Id", &login);
    let as_login = with_key(&as_login, "Password", password);
    let as_login = with_key(&as_login, "Database", db.name());

    let d = Demo::new("doctordml");
    d.table(SEEDED);
    let var = format!("PBPS_DOCTOR_DML_{}", std::process::id());
    std::fs::write(
        d.dir.join("pbps.yml"),
        format!("dialect: mssql\nenvironments:\n  test:\n    url_env: {var}\n"),
    )
    .unwrap();
    d.commit();

    // The declarations, and `doctor`'s answer for whatever they currently say.
    let gaps = || {
        let o = Command::new(BIN)
            .arg("--project")
            .arg(&d.dir)
            .args(["doctor", "--format", "json"])
            .env(&var, &as_login)
            .output()
            .unwrap();
        let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
        let mut named: Vec<String> = v["data"]["environments"][0]["missing_permissions"]
            .as_array()
            .unwrap_or_else(|| panic!("no permission list: {v}"))
            .iter()
            .map(|g| g.as_str().unwrap_or_default().to_owned())
            .collect();
        named.sort();
        (named, code(&o), v)
    };

    // The table is not in the database yet — every first deployment of a
    // project that seeds rows — so the question falls back to its schema, the
    // only place a grant can sit that early. Exactly three, because the
    // account holds everything else.
    let (named, exit, v) = gaps();
    assert_eq!(named.len(), 3, "{v}");
    for (gap, permission) in named.iter().zip(["DELETE", "INSERT", "UPDATE"]) {
        assert!(
            gap.starts_with(&format!("{permission} on SCHEMA::[app] — ")),
            "{v}"
        );
    }
    // And it is a finding the pipeline can block on, not a note.
    assert_eq!(exit, FINDING, "{v}");

    // With the table there, the same three move to the object — where SQL
    // Server authorizes the statement, and where a careful DBA's grant sits.
    on_server(
        db.connection(),
        "CREATE TABLE app.t (code varchar(20) NOT NULL CONSTRAINT pk_t PRIMARY KEY, \
         label nvarchar(50) NOT NULL);",
    );
    let (named, exit, v) = gaps();
    assert_eq!(named.len(), 3, "{v}");
    for (gap, permission) in named.iter().zip(["DELETE", "INSERT", "UPDATE"]) {
        assert!(
            gap.starts_with(&format!("{permission} on OBJECT::[app].[t] — ")),
            "{v}"
        );
    }
    assert_eq!(exit, FINDING, "{v}");

    // An enumeration table whose only column is its code can insert and
    // delete and can never update: the differ builds an `UPDATE` only from the
    // columns a row can hold a value in, and there are none. Demanding it
    // would report a gap against an account that can run every statement this
    // declaration can produce — and this is the commonest reference-data shape
    // there is.
    d.table(
        "table: app.t\ncolumns:\n  code: {type: varchar(20), nullable: false}\n\
         primary_key: {name: pk_t, columns: [code]}\ndata:\n  mode: exact\n  rows:\n    new: {}\n",
    );
    let (named, _, v) = gaps();
    assert_eq!(named.len(), 2, "{v}");
    for (gap, permission) in named.iter().zip(["DELETE", "INSERT"]) {
        assert!(
            gap.starts_with(&format!("{permission} on OBJECT::[app].[t] — ")),
            "{v}"
        );
    }

    // `mode: ensure` with no declared row manages no row at all: nothing is
    // ever inserted, corrected or removed, so nothing is asked for. The
    // demand follows what the declaration can actually emit, not the mere
    // presence of a `data:` block.
    d.table(
        "table: app.t\ncolumns:\n  code: {type: varchar(20), nullable: false}\n\
         primary_key: {name: pk_t, columns: [code]}\ndata:\n  mode: ensure\n  rows: {}\n",
    );
    let (named, _, v) = gaps();
    assert!(
        named.is_empty(),
        "an `ensure` block with no row must not be asked for DML: {v}"
    );

    // And no `data:` block at all, the overwhelmingly common case.
    d.table(
        "table: app.t\ncolumns:\n  code: {type: varchar(20), nullable: false}\n\
         primary_key: {name: pk_t, columns: [code]}\n",
    );
    let (named, _, v) = gaps();
    assert!(
        named.is_empty(),
        "a project declaring no row must not be asked for DML: {v}"
    );

    // `sys.sql_expression_dependencies`, which the engine gives only to
    // `db_owner` (#1359), is read only by the hidden-referrer proof since
    // #1644: `pull`, `plan --db` and `verify` read dependencies through
    // `sys.dm_sql_referenc*_entities`. Without it the account is ready, and
    // `doctor` advises it, on that object, as a warning.
    on_server(
        db.connection(),
        &format!("REVOKE SELECT ON sys.sql_expression_dependencies FROM [{login}];"),
    );
    let (named, exit, v) = gaps();
    assert!(named.is_empty(), "{v}");
    let advised: Vec<&serde_json::Value> = v["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["id"] == "permission.advised")
        .collect();
    assert_eq!(advised.len(), 1, "{v}");
    assert_eq!(advised[0]["severity"], "warning", "{v}");
    assert!(
        advised[0]["message"]
            .as_str()
            .unwrap()
            .contains("SELECT on OBJECT::[sys].[sql_expression_dependencies] — "),
        "{v}"
    );
    assert_eq!(exit, 0, "{v}");

    drop_test_login(&server, &login);
}

/// The CLI must union every foreign key's target columns and pass the result
/// to SQL Server. A correct engine check alone cannot catch a dropped demand.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn doctor_unions_only_the_columns_external_foreign_keys_reference() {
    struct Login(String, String);
    impl Drop for Login {
        fn drop(&mut self) {
            drop_test_login(&self.0, &self.1);
        }
    }
    let server = std::env::var("PBPS_TEST_DB").expect("PBPS_TEST_DB is not set");
    let login = Login(
        server.clone(),
        format!("pbps_refcols195_{}", std::process::id()),
    );
    let password = "pbpsReferenced195!1";
    let db = OwnDatabase::new(&server, "doctorrefcols195");
    on_server(
        &server,
        &format!(
            "CREATE LOGIN [{}] WITH PASSWORD = '{password}', CHECK_POLICY = OFF;",
            login.1
        ),
    );
    on_server(
        db.connection(),
        &format!(
            "EXEC(N'CREATE SCHEMA app;'); EXEC(N'CREATE SCHEMA shared;'); \
         CREATE TABLE shared.parent (code int PRIMARY KEY, alt int UNIQUE, label nvarchar(50)); \
         CREATE USER [{0}] FOR LOGIN [{0}]; \
         GRANT VIEW DEFINITION, SELECT, ALTER, REFERENCES ON SCHEMA::app TO [{0}]; \
         GRANT SELECT, INSERT, DELETE, ALTER ON SCHEMA::dbo TO [{0}]; \
         GRANT CREATE TABLE, CREATE VIEW, CREATE PROCEDURE, CREATE FUNCTION TO [{0}]; \
         GRANT SELECT ON sys.sql_expression_dependencies TO [{0}]; \
         GRANT SELECT, REFERENCES ON OBJECT::shared.parent(code) TO [{0}];",
            login.1
        ),
    );
    let connection = with_key(
        &with_key(db.connection(), "User Id", &login.1),
        "Password",
        password,
    );
    let d = Demo::new("doctor-refcols195");
    let declaration = "table: app.child\ncolumns:\n  code: {type: int}\n  alt: {type: int}\nforeign_keys:\n  fk_code:\n    columns: [code]\n    references: shared.parent(code)\n  fk_alt:\n    columns: [alt]\n    references: shared.parent(alt)\n";
    d.table(declaration);
    d.commit();
    let gaps = || {
        let o = d.run(&["doctor", "--db", &connection, "--format", "json"]);
        let v: serde_json::Value = serde_json::from_str(&stdout(&o))
            .unwrap_or_else(|e| panic!("invalid doctor JSON: {e}: {} {}", stdout(&o), stderr(&o)));
        let mut named: Vec<String> = v["data"]["environments"][0]["missing_permissions"]
            .as_array()
            .unwrap_or_else(|| panic!("no permission list: {v}"))
            .iter()
            .map(|g| g.as_str().unwrap().split(" — ").next().unwrap().to_owned())
            .collect();
        named.sort();
        named
    };
    let both = [
        "REFERENCES on OBJECT::[shared].[parent]",
        "SELECT on OBJECT::[shared].[parent]",
    ];
    assert_eq!(
        gaps(),
        both,
        "the second foreign key's ungranted column must remain in the union"
    );
    on_server(
        db.connection(),
        &format!(
            "GRANT SELECT, REFERENCES ON OBJECT::shared.parent(alt) TO [{}];",
            login.1
        ),
    );
    assert!(
        gaps().is_empty(),
        "the unrelated label column needs no grant"
    );
    on_server(
        db.connection(),
        &format!(
            "REVOKE SELECT ON OBJECT::shared.parent(code) FROM [{}];",
            login.1
        ),
    );
    assert_eq!(
        gaps(),
        [both[1]],
        "the first foreign key's column must remain in the union too"
    );
    on_server(
        db.connection(),
        &format!(
            "GRANT SELECT ON OBJECT::shared.parent(code) TO [{0}]; \
         REVOKE SELECT, REFERENCES ON OBJECT::shared.parent(alt) FROM [{0}];",
            login.1
        ),
    );
    d.table(&declaration.replace(
        "references: shared.parent(alt)",
        "references: shared.parent(code)",
    ));
    assert!(
        gaps().is_empty(),
        "repeated references to code do not demand alt"
    );
    d.table(&declaration.replace(
        "references: shared.parent(alt)",
        "references: shared.parent(missing)",
    ));
    assert_eq!(
        gaps(),
        both,
        "an unknown target column cannot read as ready"
    );
}

/// #1511, DEC-1511.1. A moved delete-count child costs `SELECT` on its
/// destination schema only while its key into the parent survives the plan.
/// `doctor` asks the differ which keys do, with the declarations normalized
/// against the database's default collation as `plan --db` normalizes them.
/// On a database whose default is not the server's, a column declaring that
/// default rebuilds nothing, so its key stays and the demand stays; a column
/// the declarations genuinely retype rebuilds the key around the deletes, and
/// the demand goes.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn doctor_demands_a_moved_childs_destination_only_while_its_key_survives() {
    struct Login(String, String);
    impl Drop for Login {
        fn drop(&mut self) {
            drop_test_login(&self.0, &self.1);
        }
    }
    let server = std::env::var("PBPS_TEST_DB").expect("PBPS_TEST_DB is not set");
    let ok = |o: &Output| assert_eq!(code(o), 0, "{}{}", stdout(o), stderr(o));
    let collation = "Latin1_General_CS_AS";
    let login = Login(
        server.clone(),
        format!("pbps_keys1511_{}", std::process::id()),
    );
    let password = "pbpsSurviving1511!1";
    let db = OwnDatabase::collated(&server, "doctorkeys1511", collation);
    let d = Demo::new("doctor-keys1511");
    let write = |file: &str, body: String| {
        std::fs::write(d.dir.join("schema").join(file), body).unwrap();
    };
    let declare = |parent_type: &str, rows: &str, child_schema: &str, child_column: &str| {
        write(
            "app.p.yml",
            format!(
                "table: app.p\ncolumns:\n  id: {{type: {parent_type}, nullable: false}}\n\
                 primary_key: {{name: pk_p, columns: [id]}}\n\
                 data:\n  mode: exact\n  rows:\n{rows}"
            ),
        );
        let moved = if child_schema == "src" {
            String::new()
        } else {
            "renamed_from: src.c\n".to_owned()
        };
        write(
            "c.yml",
            format!(
                "table: {child_schema}.c\n{moved}columns:\n  id: {{type: int, nullable: false}}\n  \
                 p: {child_column}\nprimary_key: {{name: pk_c, columns: [id]}}\n\
                 foreign_keys:\n  fk_c_p:\n    columns: [p]\n    references: app.p(id)\n"
            ),
        );
    };
    std::fs::remove_file(d.dir.join("schema/dbo.t.yml")).ok();
    declare(
        "varchar(10)",
        "    a: {}\n    b: {}\n",
        "src",
        "{type: varchar(10)}",
    );
    on_server(
        db.connection(),
        "EXEC(N'CREATE SCHEMA app;'); EXEC(N'CREATE SCHEMA src;'); EXEC(N'CREATE SCHEMA dst;');",
    );
    ok(&d.run(&["plan"]));
    d.commit();
    ok(&d.run(&["bootstrap", "--db", db.connection()]));

    // Everything the account could need here is granted except reading the
    // destination, so that demand is the only gap that can come and go.
    on_server(
        &server,
        &format!(
            "CREATE LOGIN [{}] WITH PASSWORD = '{password}', CHECK_POLICY = OFF;",
            login.1
        ),
    );
    on_server(
        db.connection(),
        &format!(
            "CREATE USER [{0}] FOR LOGIN [{0}]; \
             GRANT VIEW DEFINITION TO [{0}]; \
             GRANT SELECT ON sys.sql_expression_dependencies TO [{0}]; \
             GRANT CONTROL ON SCHEMA::app TO [{0}]; \
             GRANT CONTROL ON SCHEMA::src TO [{0}]; \
             GRANT CONTROL ON SCHEMA::dbo TO [{0}]; \
             GRANT ALTER, REFERENCES ON SCHEMA::dst TO [{0}]; \
             GRANT CREATE TABLE, CREATE SCHEMA TO [{0}];",
            login.1
        ),
    );
    let connection = with_key(
        &with_key(db.connection(), "User Id", &login.1),
        "Password",
        password,
    );
    let destination_gap = || {
        ok(&d.run(&["plan"]));
        let o = d.run(&["doctor", "--db", &connection, "--format", "json"]);
        let v: serde_json::Value = serde_json::from_str(&stdout(&o))
            .unwrap_or_else(|e| panic!("invalid doctor JSON: {e}: {} {}", stdout(&o), stderr(&o)));
        let gaps = v["data"]["environments"][0]["missing_permissions"]
            .as_array()
            .unwrap_or_else(|| panic!("no permission list: {v}"))
            .clone();
        let demanded = gaps
            .iter()
            .any(|g| g.as_str().unwrap().starts_with("SELECT on SCHEMA::[dst]"));
        (demanded, v)
    };
    // What the real plan does with the key, read from its script: whether the
    // key is dropped before the delete of `b`. `doctor` must agree with it.
    let sql = d.dir.join("plan1511.sql");
    let key_dropped_before_delete = || {
        ok(&d.run(&["plan"]));
        d.commit();
        ok(&d.run(&[
            "plan",
            "--db",
            db.connection(),
            "--sql",
            sql.to_str().unwrap(),
        ]));
        let script = std::fs::read_to_string(&sql).unwrap();
        let delete = script
            .find("DELETE")
            .unwrap_or_else(|| panic!("no delete in:\n{script}"));
        script
            .find("DROP CONSTRAINT [fk_c_p]")
            .is_some_and(|drop| drop < delete)
    };

    // The child moves to `dst` while row `b` is deleted, its column declaring
    // the database's own default collation. `plan --db` takes that collation
    // out and rebuilds nothing, so the key is there when the delete counts
    // `dst.c`, and so is the demand.
    declare(
        "varchar(10)",
        "    a: {}\n",
        "dst",
        &format!("{{type: varchar(10), collation: {collation}}}"),
    );
    assert!(!key_dropped_before_delete());
    let (demanded, v) = destination_gap();
    assert!(
        demanded,
        "a surviving key keeps the destination demand: {v}"
    );

    // The same move with both key columns genuinely widened: the key is
    // dropped before the delete and added after it, nothing counts `dst.c`
    // through it, and nothing is demanded on `dst`.
    declare("varchar(20)", "    a: {}\n", "dst", "{type: varchar(20)}");
    assert!(key_dropped_before_delete());
    let (demanded, v) = destination_gap();
    assert!(
        !demanded,
        "a rebuilt key carries no destination demand: {v}"
    );
}

// ---- Phase 3.1: the interactive prompt (SPEC 6.3) ----

/// The conversation itself is unit-tested in `prompt`; what only the real binary
/// can show is the wiring — that a terminal is what turns the prompt on, and
/// that the answer reaches the identity file through the ordinary resolve.
///
/// Linux only: this drives a pseudo-terminal through util-linux `script`, whose
/// flags differ on BSD and which does not exist on Windows. Asserting it on the
/// one platform where the harness is stable beats asserting it nowhere.
#[cfg(target_os = "linux")]
#[test]
fn a_terminal_turns_the_prompt_on_and_the_answer_is_recorded() {
    let d = Demo::new("prompt");
    d.table("table: dbo.t\ncolumns:\n  customer_name: {type: nvarchar(50)}\n");
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();
    d.table("table: dbo.t\ncolumns:\n  full_name: {type: nvarchar(50)}\n");

    let out = pty::run(&format!("{BIN} --project {} plan", d.dir.display()), b"1\n");
    let text = stdout(&out);
    assert!(
        text.contains("customer_name was renamed to full_name"),
        "the likely rename must be offered first: {text}"
    );
    assert_eq!(code(&out), 0, "{text}");

    let ids = crate::idtree::text(&d.dir);
    assert!(ids.contains("full_name"), "{ids}");
    // And the recorded answer must be a rename, not a drop-and-add: a tombstone
    // here would mean the prompt wrote something other than what was chosen.
    assert!(!ids.contains("tombstones"), "{ids}");
}

/// With no terminal — every CI run — the behaviour of SPEC 6.4 is unchanged, and
/// `--no-input` must not change it either. The flag declines a prompt; it can
/// never answer one (SPEC 14.3).
#[test]
fn without_a_terminal_nothing_is_asked_and_no_input_changes_nothing() {
    let d = Demo::new("noinput");
    d.table("table: dbo.t\ncolumns:\n  customer_name: {type: nvarchar(50)}\n");
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();
    let before = crate::idtree::text(&d.dir);
    d.table("table: dbo.t\ncolumns:\n  full_name: {type: nvarchar(50)}\n");

    for args in [&["plan"][..], &["--no-input", "plan"][..]] {
        let o = d.run(args);
        assert_eq!(code(&o), FINDING, "{args:?}: {}", stderr(&o));
        assert!(
            stderr(&o).contains("pbps rename dbo.t.customer_name full_name"),
            "{args:?}: {}",
            stderr(&o)
        );
        assert_eq!(
            crate::idtree::text(&d.dir),
            before,
            "{args:?}: an unanswered question must record nothing"
        );
    }
}

// ---- Phase 3.1: editor schemas, completions, man pages ----

/// All three answer without a project. Requiring one would mean a user could
/// not install completions until after they had succeeded at the thing
/// completions are meant to help them do.
#[test]
fn the_integration_commands_need_no_project() {
    let nowhere = std::env::temp_dir().join(format!("pbps-noproj-{}", std::process::id()));
    std::fs::create_dir_all(&nowhere).unwrap();
    let run = |args: &[&str]| {
        Command::new(BIN)
            .arg("--project")
            .arg(&nowhere)
            .args(args)
            .output()
            .unwrap()
    };

    let o = run(&["schema"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(v["title"], "pbps declaration");

    let o = run(&["schema", "--kind", "config"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    assert!(stdout(&o).contains("dialect"), "{}", stdout(&o));

    for shell in ["bash", "zsh", "fish", "powershell"] {
        let o = run(&["completions", shell]);
        assert_eq!(code(&o), 0, "{shell}: {}", stderr(&o));
        assert!(stdout(&o).contains("pbps"), "{shell}");
    }

    let man = nowhere.join("man");
    let o = run(&["man", "--out", man.to_str().unwrap()]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    // One page per command: a single page documenting all of them is the page
    // nobody reads, and `man pbps-apply` is what an operator types.
    assert!(man.join("pbps.1").exists());
    assert!(man.join("pbps-apply.1").exists());
    assert!(man.join("pbps-doctor.1").exists());

    let _ = std::fs::remove_dir_all(&nowhere);
}

/// The schema exists to catch a typo before `validate` does, and that only
/// works if it refuses what the loader refuses.
#[test]
fn the_declaration_schema_describes_what_the_loader_accepts() {
    let d = Demo::new("schema");
    let o = d.run(&["schema"]);
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();

    let table = &v["$defs"]["TableDto"];
    assert_eq!(table["additionalProperties"], serde_json::json!(false));
    // `columns` has no default in the loader, so the schema must require it —
    // an editor that accepted a table with no columns would bless a file every
    // later command fails on.
    let required: Vec<&str> = table["required"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_str().unwrap())
        .collect();
    assert!(required.contains(&"table"), "{table}");
    assert!(required.contains(&"columns"), "{table}");
    // And the one-shot annotation must be describable, or an editor flags what
    // the format documents.
    assert!(table["properties"].get("renamed_from").is_some(), "{table}");
    assert!(table["properties"].get("strategy").is_some(), "{table}");
}

// ---- Review follow-ups on the Phase 3.1 PR ----

/// The command's one promise: a reviewer holding nothing but plan.json, in a
/// directory with no project, still gets the whole of the file's answer. The
/// plan names its own dialect, so there is nothing left to discover.
/// A command that cannot connect names the socket's reason once (#1018).
/// `DbError::Connect` spelled the I/O error into its own text *and* exposed it
/// as its source, so `main.rs`'s `{e:#}` printed it twice. Asserted as "no
/// frame repeats the one before it", which holds whatever words the platform
/// uses for a refused connection.
#[test]
fn a_refused_connection_is_named_once() {
    let d = Demo::new("refused-once");
    std::fs::write(d.dir.join("pbps.yml"), "dialect: postgres\n").unwrap();
    let o = d.run(&[
        "verify",
        "--db",
        "host=127.0.0.1 port=1 user=x dbname=x sslmode=disable connect_timeout=5",
    ]);
    assert_eq!(code(&o), 1, "{}", stderr(&o));
    let err = stderr(&o);
    let line = err
        .lines()
        .find(|l| l.contains("cannot reach `127.0.0.1:1`"))
        .unwrap_or_else(|| panic!("{err}"));
    let frames: Vec<&str> = line.split(": ").collect();
    for pair in frames.windows(2) {
        assert_ne!(pair[0], pair[1], "a frame repeats: {line}");
    }
}

#[test]
fn explain_works_in_a_directory_with_no_project() {
    let d = Demo::new("explainbare");
    let plan = risky_plan(&d);

    let elsewhere = std::env::temp_dir().join(format!("pbps-reviewer-{}", std::process::id()));
    std::fs::create_dir_all(&elsewhere).unwrap();
    let o = Command::new(BIN)
        .arg("--project")
        .arg(&elsewhere)
        .args(["explain", "--plan", plan.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    assert!(stdout(&o).contains("drop column pii"), "{}", stdout(&o));
    let _ = std::fs::remove_dir_all(&elsewhere);
}

/// The approval command has to survive being pasted. `apply` requires exactly
/// one of --db / --env, so one printed without a target fails immediately —
/// which would make the single most important line of the report the one that
/// does not work.
#[test]
fn the_approval_command_explain_prints_carries_a_target() {
    let d = Demo::new("approvecmd");
    d.table(ONE_COLUMN);
    // An applyable plan, since a preview has no approval command at all.
    let plan = write_plan(&d, "target.json", "transactional");

    let out = stdout(&d.run(&["explain", "--plan", plan.to_str().unwrap()]));
    let line = out
        .lines()
        .find(|l| l.trim_start().starts_with("pbps apply"))
        .unwrap_or_else(|| panic!("no approval command in:\n{out}"));
    assert!(line.contains("--plan"), "{line}");
    // A redacted --db label is not a connection string and must never be
    // printed as though it were; the placeholder is the honest form.
    assert!(line.contains("--env \"<environment>\""), "{line}");
}

/// A project with no environments is the shape a consumer meets first, and it
/// must not be the one that arrives as a parse error (SPEC 9.8).
#[test]
fn status_json_stays_json_when_there_are_no_environments() {
    let d = Demo::new("statusempty");
    d.table(ONE_COLUMN);

    let o = d.run(&["status", "--format", "json"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(v["command"], "status");
    assert_eq!(v["data"].as_array().unwrap().len(), 0);
    assert_eq!(v["findings"][0]["id"], "project.no-environments");
    // Still `ok`: status is a report, not a gate, and it always exits 0.
    assert_eq!(v["result"], "ok");
}

/// The schema's whole justification is that it accepts exactly what the loader
/// accepts. A module file names one kind; a file with none, or with two, is
/// refused by `convert_module`, so the schema has to refuse it too or an editor
/// blesses a declaration `validate` cannot load.
#[test]
fn the_module_schema_demands_exactly_one_kind() {
    let d = Demo::new("moduleschema");
    let v: serde_json::Value = serde_json::from_str(&stdout(&d.run(&["schema"]))).unwrap();
    let branches = v["$defs"]["ModuleDto"]["oneOf"].as_array().unwrap();

    assert_eq!(branches.len(), 4, "{v}");
    for kind in ["view", "procedure", "function"] {
        let branch = branches
            .iter()
            .find(|b| b["required"] == serde_json::json!([kind]))
            .unwrap_or_else(|| panic!("no branch for {kind}: {v}"));
        // The type is pinned as well as the presence: `required` is satisfied
        // by an explicit null, which YAML writes as often as not (`view:` with
        // nothing after it), and the loader reads that as absent.
        assert_eq!(branch["properties"][kind]["type"], "string", "{branch}");
        // `on:` names the table a trigger fires on, and the loader rejects it
        // on everything else. Left optional here, the published schema blessed
        // a view with one — a document `pbps validate` refuses.
        assert_eq!(branch["properties"]["on"]["type"], "null", "{branch}");
        // And the other three kind keys, or `oneOf` stops doing the work it was
        // chosen for: with only `on:` constrained, `trigger` + `on` + `view`
        // was disqualified from this branch and unconstrained in the trigger
        // one, so it matched exactly one branch and was blessed.
        for other in ["view", "procedure", "function", "trigger"] {
            if other == kind {
                continue;
            }
            assert_eq!(branch["properties"][other]["type"], "null", "{branch}");
        }
    }
    // And the trigger branch requires it, which the loader also does: a trigger
    // that does not say which table it is on is refused.
    let trigger = branches
        .iter()
        .find(|b| b["required"] == serde_json::json!(["trigger", "on"]))
        .unwrap_or_else(|| panic!("no trigger branch requiring `on`: {v}"));
    assert_eq!(
        trigger["properties"]["trigger"]["type"], "string",
        "{trigger}"
    );
    assert_eq!(trigger["properties"]["on"]["type"], "string", "{trigger}");
    for other in ["view", "procedure", "function"] {
        assert_eq!(trigger["properties"][other]["type"], "null", "{trigger}");
    }
}

/// The hole the `on:` constraint opened, and the reason every branch has to
/// name the other kinds: `trigger` + `on` + `view` is disqualified from the
/// view branch by `on`, so with the trigger branch saying nothing about `view`
/// it matched exactly one branch — which is what `oneOf` calls valid.
/// `convert_module` refuses it, so an editor was blessing a file `pbps
/// validate` rejects.
#[test]
fn the_module_schema_refuses_a_second_kind_beside_a_trigger() {
    let d = Demo::new("modulekinds");
    d.table(ONE_COLUMN);

    for body in [
        "trigger: dbo.tr\non: dbo.t\nview: dbo.v\ndefinition: |-\n  AFTER INSERT AS SELECT 1\n",
        "view: dbo.v\ntrigger: dbo.tr\ndefinition: |-\n  SELECT id FROM dbo.t\n",
    ] {
        d.module("dbo.two.yml", body);
        let o = d.run(&["validate"]);
        assert_eq!(code(&o), 2, "{body}: {}", stderr(&o));
        assert!(
            stderr(&o).contains("2 objects at once"),
            "{body}: {}",
            stderr(&o)
        );
    }
}

/// The other direction, and why the exclusions are `{"type": "null"}` rather
/// than `false`: YAML writes `procedure:` with nothing after it, serde reads
/// that as absent, and the loader accepts the file. `false` would have made the
/// schema stricter than the tool — a smaller failure than blessing what the
/// tool refuses, but the same disagreement.
#[test]
fn an_empty_kind_key_is_absent_to_both_the_loader_and_the_schema() {
    let d = Demo::new("modulenullkey");
    d.table(ONE_COLUMN);

    for body in [
        "view: dbo.v\nprocedure:\ndefinition: |-\n  SELECT id FROM dbo.t\n",
        "view: dbo.v\non:\ndefinition: |-\n  SELECT id FROM dbo.t\n",
        "trigger: dbo.tr\non: dbo.t\nview:\ndefinition: |-\n  AFTER INSERT AS SELECT 1\n",
    ] {
        d.module("dbo.one.yml", body);
        let o = d.run(&["validate"]);
        assert_eq!(code(&o), 0, "{body}: {}", stderr(&o));
    }
}

// ---- Second review round ----

/// One blocker is not one question. A table that lost two columns and gained
/// two arrives as a single `AmbiguousColumns` holding all four names, so
/// answering it once leaves the other pair ambiguous — and before the prompt
/// looped, the answer already given was discarded as well, which made a
/// two-column rename impossible to complete interactively.
#[cfg(target_os = "linux")]
#[test]
fn the_prompt_keeps_asking_until_every_ambiguity_is_answered() {
    let d = Demo::new("multiprompt");
    d.table(concat!(
        "table: dbo.t\n",
        "columns:\n",
        "  customer_name: {type: nvarchar(50)}\n",
        "  customer_zip: {type: nvarchar(10)}\n"
    ));
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();
    d.table(concat!(
        "table: dbo.t\n",
        "columns:\n",
        "  full_name: {type: nvarchar(50)}\n",
        "  postcode: {type: nvarchar(10)}\n"
    ));

    // The likeliest pairing is first each round: accept both renames.
    let out = pty::run(
        &format!("{BIN} --project {} plan", d.dir.display()),
        b"1\n1\n",
    );
    let text = stdout(&out);
    assert_eq!(code(&out), 0, "{text}");
    assert!(
        text.contains("rename column customer_name -> full_name"),
        "{text}"
    );
    assert!(
        text.contains("rename column customer_zip -> postcode"),
        "{text}"
    );

    let ids = crate::idtree::text(&d.dir);
    assert!(
        ids.contains("full_name") && ids.contains("postcode"),
        "{ids}"
    );
    assert!(!ids.contains("tombstones"), "neither was a drop: {ids}");
}

/// Stopping part-way through must still record nothing, now that the loop
/// carries answers between rounds. A half-answered ambiguity written to the ids
/// file would be a decision the user never finished making.
#[cfg(target_os = "linux")]
#[test]
fn stopping_part_way_through_the_loop_still_records_nothing() {
    let d = Demo::new("multistop");
    d.table(concat!(
        "table: dbo.t\n",
        "columns:\n",
        "  customer_name: {type: nvarchar(50)}\n",
        "  customer_zip: {type: nvarchar(10)}\n"
    ));
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();
    let before = crate::idtree::text(&d.dir);
    d.table(concat!(
        "table: dbo.t\n",
        "columns:\n",
        "  full_name: {type: nvarchar(50)}\n",
        "  postcode: {type: nvarchar(10)}\n"
    ));

    // Answer the first, then decline the second.
    let out = pty::run(
        &format!("{BIN} --project {} plan", d.dir.display()),
        b"1\n\n",
    );
    assert_eq!(code(&out), FINDING, "{}", stdout(&out));
    assert_eq!(
        crate::idtree::text(&d.dir),
        before,
        "an unfinished answer must record nothing"
    );
    // And the commands cover the *whole* original problem, not just the part
    // the user had not reached. Nothing was recorded, so they are back where
    // they started; a list omitting the question they did answer would send
    // them to fix half of it.
    let text = stdout(&out);
    assert!(text.contains("pbps rename dbo.t.customer_name"), "{text}");
    assert!(text.contains("pbps rename dbo.t.customer_zip"), "{text}");
}

/// #2331: the prompt for a conversion, through a real terminal. The example is
/// a hint on the prompt line; the person types the expression, and it reaches
/// the identity file as `pbps convert` would have put it, then the plan is made
/// from it.
#[cfg(target_os = "linux")]
#[test]
fn a_terminal_asks_for_the_conversion_and_the_typed_expression_is_recorded() {
    let d = Demo::new("convert-prompt");
    std::fs::write(d.dir.join("pbps.yml"), "dialect: postgres\n").unwrap();
    d.table("table: dbo.t\ncolumns:\n  amount: {type: text}\n");
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();
    d.table("table: dbo.t\ncolumns:\n  amount: {type: integer}\n");

    let out = pty::run(
        &format!("{BIN} --project {} plan", d.dir.display()),
        b"nullif(amount, '')::integer\n",
    );
    let text = stdout(&out);
    assert_eq!(code(&out), 0, "{text}");
    assert!(
        text.contains("Which expression makes the new value?"),
        "{text}"
    );
    assert!(text.contains("for example `amount::integer`"), "{text}");
    assert!(
        text.contains("type text -> integer USING nullif(amount, '')::integer"),
        "the plan is made from the answer: {text}"
    );
    let ids = crate::idtree::text(&d.dir);
    assert!(
        ids.contains(r#""using": "nullif(amount, '')::integer""#),
        "{ids}"
    );
}

/// The example is never what a blank answer means: stopping records nothing,
/// and the person is given the command for the same question without a terminal.
#[cfg(target_os = "linux")]
#[test]
fn a_blank_answer_records_nothing_and_the_example_is_not_a_default() {
    let d = Demo::new("convert-prompt-blank");
    std::fs::write(d.dir.join("pbps.yml"), "dialect: postgres\n").unwrap();
    d.table("table: dbo.t\ncolumns:\n  amount: {type: text}\n");
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();
    let before = crate::idtree::text(&d.dir);
    d.table("table: dbo.t\ncolumns:\n  amount: {type: integer}\n");

    let out = pty::run(&format!("{BIN} --project {} plan", d.dir.display()), b"\n");
    let text = stdout(&out);
    assert_eq!(code(&out), FINDING, "{text}");
    assert!(text.contains("Nothing was recorded."), "{text}");
    assert!(
        text.contains("pbps convert dbo.t.amount --using -"),
        "{text}"
    );
    assert_eq!(crate::idtree::text(&d.dir), before);
}

// ---- Third review round ----

/// An offline plan cannot be applied at all — `apply` refuses a `Preview`
/// structurally, whatever target and whatever `--allow` (SPEC 7.3). Printing an
/// apply command anyway had the report contradict its own first line and hand
/// the reviewer something that cannot work.
#[test]
fn explain_offers_no_apply_command_for_a_preview() {
    let d = Demo::new("previewcmd");
    let plan = risky_plan(&d);
    let out = stdout(&d.run(&["explain", "--plan", plan.to_str().unwrap()]));

    assert!(!out.contains("pbps apply"), "{out}");
    assert!(out.contains("This plan cannot be applied"), "{out}");
    // And it says what to do instead, or the reviewer is left with a refusal
    // and no next step.
    assert!(out.contains("pbps plan --env"), "{out}");

    let v: serde_json::Value = serde_json::from_str(&stdout(&d.run(&[
        "explain",
        "--plan",
        plan.to_str().unwrap(),
        "--format",
        "json",
    ])))
    .unwrap();
    assert_eq!(v["data"]["applyable"], false);
    assert!(
        !v["data"]["approve_with"]
            .as_str()
            .unwrap()
            .contains("apply"),
        "{v}"
    );
}

/// The command is advertised as copy-pastable, so a plan under a path with a
/// space in it has to survive the paste rather than arrive at `apply` as two
/// arguments.
///
/// Only the space case is asserted end to end. Which *other* characters are
/// quoted is pinned by `explain`'s own unit tests, on values chosen rather than
/// inherited: an assertion that a plain path stays unquoted would depend on the
/// shape of the ambient temp directory, and on Windows that is
/// `C:\Users\RUNNER~1\...` — which is how the tilde rule was found in the first
/// place, one CI cycle too late.
#[test]
fn the_approval_command_quotes_a_path_a_shell_would_split() {
    let d = Demo::new("quotedpath");
    risky_plan(&d);
    let dir = d.dir.join("release plans");
    std::fs::create_dir_all(&dir).unwrap();
    let plan = dir.join("plan.json");
    std::fs::copy(d.dir.join("plan.json"), &plan).unwrap();

    let out = stdout(&d.run(&["explain", "--plan", plan.to_str().unwrap()]));
    let line = out
        .lines()
        .find(|l| l.trim_start().starts_with("pbps "))
        .unwrap_or_else(|| panic!("no command in:\n{out}"));
    assert!(line.contains('"'), "the path must be quoted: {line}");
    assert!(line.contains("release plans"), "{line}");
}

/// `doctor` asks "is this environment ready", and for an unreachable target it
/// did not answer that question — it could not look. That is exit 1, not 2, or
/// a pipeline routes a firewall to the author of the schema change (SPEC 9.8).
#[test]
fn doctor_exits_one_when_it_could_not_look_and_two_when_it_looked() {
    let d = Demo::new("doctorexit");
    // Could not look: the variable naming the connection string is not set.
    d.table(ONE_COLUMN);
    std::fs::write(
        d.dir.join("pbps.yml"),
        "dialect: mssql\nenvironments:\n  prod:\n    url_env: PBPS_DOCTOR_EXIT_UNSET\n",
    )
    .unwrap();
    let o = d.run(&["doctor"]);
    assert_eq!(code(&o), 1, "{}", stderr(&o));
    // The finding is still in the report; only the exit code differs.
    assert!(stdout(&o).contains("unconfigured"), "{}", stdout(&o));

    // Looked, and found something: a declaration the dialect rejects, with no
    // environments to be unreachable.
    std::fs::write(d.dir.join("pbps.yml"), "dialect: mssql\n").unwrap();
    d.table("table: dbo.t\ncolumns:\n  id: {type: jsonb}\n");
    assert_eq!(code(&d.run(&["doctor"])), FINDING);
}

// ---- Fourth review round ----

/// `plan --check` is the command CI runs, so its findings have to reach the
/// annotator like every other read-only command's (SPEC 9.8). Without
/// `--format json` here, missing intent and a stale identity file were the two
/// findings a pipeline could not consume.
#[test]
fn plan_check_speaks_json_like_every_other_read_only_command() {
    let d = Demo::new("planjson");
    d.table(ONE_COLUMN);
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();

    // A stale identity file.
    d.table(
        "table: dbo.t\ncolumns:\n  id: {type: bigint, nullable: false}\n  extra: {type: int}\n",
    );
    let o = d.run(&["plan", "--check", "--format", "json"]);
    assert_eq!(code(&o), FINDING, "{}", stderr(&o));
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(v["command"], "plan");
    assert_eq!(v["findings"][0]["id"], "identity.stale");
    assert_eq!(v["findings"][0]["remedy"], "pbps plan");

    // And missing intent, which is the other thing --check exists to catch.
    d.table("table: dbo.t\ncolumns:\n  ident: {type: bigint, nullable: false}\n");
    let o = d.run(&["plan", "--check", "--format", "json"]);
    assert_eq!(code(&o), FINDING, "{}", stderr(&o));
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(v["findings"][0]["id"], "identity.ambiguous-columns");
    assert!(
        v["findings"][0]["remedy"]
            .as_str()
            .unwrap()
            .contains("pbps rename dbo.t.id ident"),
        "the copy-pastable command must survive into JSON: {v}"
    );
}

/// A clean plan still produces the envelope, with the shape of the change set
/// as data — a consumer that only ever sees JSON when something is wrong cannot
/// tell "clean" from "did not run".
#[test]
fn plan_json_of_a_clean_run_carries_the_change_summary() {
    let d = Demo::new("planjsonok");
    d.table(ONE_COLUMN);
    let o = d.run(&["plan", "--format", "json"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(v["result"], "ok");
    assert_eq!(v["data"]["changes"], 1);
    assert_eq!(v["data"]["tables"], 1);
    // The empty baseline is a warning, not silence: everything reading as newly
    // created is the one thing most easily mistaken for a real plan.
    assert_eq!(v["findings"][0]["id"], "baseline.empty");
}

/// `baseline`, `apply` and `unlock` each require exactly one of --db / --env, so
/// a per-environment remedy without one is a command that fails when pasted —
/// and these are aimed at whoever is meeting the environment for the first time.
#[test]
fn every_per_environment_remedy_names_its_environment() {
    let d = Demo::new("remedyenv");
    d.table(ONE_COLUMN);
    std::fs::write(
        d.dir.join("pbps.yml"),
        "dialect: mssql\nenvironments:\n  prod:\n    url_env: PBPS_REMEDY_UNSET\n",
    )
    .unwrap();

    let v: serde_json::Value =
        serde_json::from_str(&stdout(&d.run(&["doctor", "--format", "json"]))).unwrap();
    for f in v["findings"].as_array().unwrap() {
        let Some(remedy) = f["remedy"].as_str() else {
            continue;
        };
        if !remedy.starts_with("pbps ") && !remedy.contains(": pbps ") {
            continue;
        }
        // Every pbps command named in a per-environment remedy needs a target.
        if ["baseline", "apply", "unlock"]
            .iter()
            .any(|c| remedy.contains(&format!("pbps {c}")))
        {
            assert!(remedy.contains("--env "), "{remedy}");
        }
    }
}

// ---- Fifth review round ----

/// The envelope's `result` is what `scripts/findings-to-github.py` maps to its
/// own exit code — a pipe loses the producer's status. Two values could not
/// express "could not answer", so the converter turned `doctor`'s exit 1 into a
/// 2 and routed an unreachable database to the author of the schema change.
#[test]
fn the_envelope_result_matches_the_exit_code_the_command_used() {
    let d = Demo::new("resultcode");
    d.table(ONE_COLUMN);

    // Could not answer.
    std::fs::write(
        d.dir.join("pbps.yml"),
        "dialect: mssql\nenvironments:\n  prod:\n    url_env: PBPS_RESULT_UNSET\n",
    )
    .unwrap();
    let o = d.run(&["doctor", "--format", "json"]);
    assert_eq!(code(&o), 1, "{}", stderr(&o));
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(v["result"], "unanswerable");

    // Answered, and found something.
    std::fs::write(d.dir.join("pbps.yml"), "dialect: mssql\n").unwrap();
    d.table("table: dbo.t\ncolumns:\n  id: {type: jsonb}\n");
    let o = d.run(&["doctor", "--format", "json"]);
    assert_eq!(code(&o), FINDING, "{}", stderr(&o));
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(v["result"], "findings");

    // Answered, nothing to act on.
    d.table(ONE_COLUMN);
    let o = d.run(&["validate", "--format", "json"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(v["result"], "ok");
}

/// `fmt` on a file it cannot parse has not decided whether that file is
/// canonical — it never got to look. The findings are the parse errors; the
/// routing is "the tool could not run".
#[test]
fn fmt_on_an_unparseable_file_is_unanswerable_not_a_finding() {
    let d = Demo::new("fmtunparseable");
    d.table("table: dbo.t\ncolumns: [this is not a mapping\n");

    let o = d.run(&["fmt", "--check", "--format", "json"]);
    assert_eq!(code(&o), 1, "{}", stderr(&o));
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(v["result"], "unanswerable");
    assert!(
        v["findings"][0]["id"]
            .as_str()
            .unwrap()
            .starts_with("load."),
        "{v}"
    );
}

// ---- Sixth review round ----

/// Everything in `plan` can fail before it reaches the point of serializing,
/// and a failure that escaped early printed prose to stderr and nothing to
/// stdout — so a consumer asking for JSON got "pbps produced no output" instead
/// of the typed findings it was owed.
#[test]
fn plan_json_emits_an_envelope_even_when_the_declarations_do_not_load() {
    let d = Demo::new("planearly");
    d.table("table: dbo.t\ncolumns: [unclosed\n");

    let o = d.run(&["plan", "--check", "--format", "json"]);
    // Exit 1 in both formats: `plan`'s question is "what changes", and with
    // declarations it cannot read it did not answer that. `validate` is the
    // command whose question *is* validity, and there the same errors are a
    // finding.
    assert_eq!(code(&o), 1, "{}", stderr(&o));
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(v["command"], "plan");
    assert_eq!(v["result"], "unanswerable");
    assert_eq!(v["findings"][0]["id"], "load.yaml");
    assert!(
        v["findings"][0]["location"]["file"]
            .as_str()
            .unwrap()
            .ends_with("dbo.t.yml"),
        "{v}"
    );
    // The human format still says the same thing, the same way it always did.
    assert_eq!(code(&d.run(&["plan", "--check"])), 1);
}

/// Choosing an output format must not disable a check the project asked for.
/// With `dev:` configured, JSON mode skipped `dev::rehearse` entirely, so a
/// plan that does not converge came back `result: "ok"`.
///
/// Live, because a rehearsal without an engine is not a rehearsal.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn the_rehearsal_still_runs_when_the_output_is_json() {
    let Ok(connection) = std::env::var("PBPS_TEST_DB") else {
        panic!("PBPS_TEST_DB is not set");
    };
    let d = Demo::new("rehearsejson");
    // A check constraint the engine stores in its own spelling: the difference
    // only exists once a real engine has written it back.
    d.table(concat!(
        "table: dbo.t\n",
        "columns:\n",
        "  id: {type: bigint, nullable: false}\n",
        "checks:\n",
        "  ck_pos: \"id > 0\"\n"
    ));

    let o = d.run(&["plan", "--dev", &connection, "--format", "json"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();

    let ids: Vec<&str> = v["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["id"].as_str().unwrap())
        .collect();
    assert!(
        ids.contains(&"rehearsal.spelling"),
        "the rehearsal must reach the envelope, not be skipped: {v}"
    );
    // stdout stays one JSON document: the rehearsal's own multi-line report
    // would corrupt it.
    assert!(!stdout(&o).contains("Dev rehearsal:"), "{}", stdout(&o));
}

// ---- Seventh review round ----

/// `apply` refuses a plan whose version this build does not understand, and
/// `explain` must refuse it too. A newer plan may carry semantics this binary
/// has no idea about — explaining it would show a reviewer an incomplete
/// account of what they are approving, and an approval command for an artifact
/// `apply` will reject anyway.
#[test]
fn explain_refuses_a_plan_version_it_does_not_understand() {
    let d = Demo::new("planversion");
    d.table(ONE_COLUMN);
    let plan = write_plan(&d, "future.json", "transactional");

    // The same plan, one version ahead.
    let raw = std::fs::read_to_string(&plan).unwrap();
    let current = pbps_model::plan::CURRENT_VERSION;
    let bumped = raw.replace(
        &format!("\"version\": {current}"),
        &format!("\"version\": {}", current + 1),
    );
    assert_ne!(raw, bumped, "the fixture must carry a version to bump");
    std::fs::write(&plan, bumped).unwrap();

    let o = d.run(&["explain", "--plan", plan.to_str().unwrap()]);
    assert_eq!(code(&o), 1, "{}", stderr(&o));
    assert!(
        stderr(&o).contains(&format!("version {}", current + 1)),
        "{}",
        stderr(&o)
    );
    assert!(
        !stdout(&o).contains("pbps apply"),
        "a plan this build cannot read must not come with an approval command: {}",
        stdout(&o)
    );
}

/// The other direction, and the one that has a wrong answer waiting for it: a
/// plan written *before* this build. Its `baseline.checksum` came from the
/// fingerprint as it was, and `apply` recomputes that string from the live
/// database — so an artifact one version old would be reported as drift
/// against a database nobody had touched (DECISIONS 238), sending an operator
/// to reconcile a difference that does not exist. It is refused as a format
/// instead, before anything is connected to.
#[test]
fn apply_refuses_a_plan_written_before_this_format() {
    let d = Demo::new("planversionold");
    d.table(ONE_COLUMN);
    let plan = write_plan(&d, "stale.json", "transactional");

    let raw = std::fs::read_to_string(&plan).unwrap();
    let current = pbps_model::plan::CURRENT_VERSION;
    let older = raw.replace(
        &format!("\"version\": {current}"),
        &format!("\"version\": {}", current - 1),
    );
    assert_ne!(raw, older, "the fixture must carry a version to lower");
    std::fs::write(&plan, older).unwrap();

    let o = d.run(&[
        "apply",
        "--db",
        "Server=127.0.0.1,1;Database=nowhere;User Id=u;Password=p",
        "--plan",
        plan.to_str().unwrap(),
        "--checksum",
        &plan_checksum(&plan),
    ]);
    assert_eq!(code(&o), 1, "{}", stderr(&o));
    assert!(
        stderr(&o).contains(&format!("version {}", current - 1)),
        "{}",
        stderr(&o)
    );
    assert!(
        !stderr(&o).to_lowercase().contains("drift"),
        "a stale artifact must not be reported as a changed database: {}",
        stderr(&o)
    );
}

/// The one-envelope contract holds for the failures too. A missing or malformed
/// plan left stdout empty, so the converter reported its own generic "produced
/// no output" instead of a report naming the bad file.
#[test]
fn explain_json_emits_an_envelope_when_the_plan_cannot_be_read() {
    let d = Demo::new("explainbadplan");
    d.table(ONE_COLUMN);

    for plan in ["nowhere.json", "junk.json"] {
        if plan == "junk.json" {
            std::fs::write(d.dir.join(plan), "{\"nope\": 1}").unwrap();
        }
        let path = d.dir.join(plan);
        let o = d.run(&[
            "explain",
            "--plan",
            path.to_str().unwrap(),
            "--format",
            "json",
        ]);
        assert_eq!(code(&o), 1, "{plan}: {}", stderr(&o));
        let v: serde_json::Value = serde_json::from_str(&stdout(&o))
            .unwrap_or_else(|e| panic!("{plan}: stdout was not JSON ({e}): {}", stdout(&o)));
        assert_eq!(v["command"], "explain");
        assert_eq!(v["result"], "unanswerable", "{v}");
        assert_eq!(v["findings"][0]["id"], "plan.unreadable");
    }
}

// ---- Eighth review round ----

/// `Change::table()` returns a module's own name for a module change, so
/// counting its distinct values called a one-view plan "1 table". Modules are a
/// different kind of object (ADR-0002) and are counted apart.
#[test]
fn a_plan_of_modules_is_not_reported_as_a_plan_of_tables() {
    let d = Demo::new("modulecount");
    d.table(ONE_COLUMN);
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();
    d.module("v.yml", A_VIEW);

    let out = stdout(&d.run(&["plan"]));
    assert!(out.contains("1 module(s)"), "{out}");
    assert!(!out.contains("1 table(s)"), "a view is not a table: {out}");

    let v: serde_json::Value =
        serde_json::from_str(&stdout(&d.run(&["plan", "--format", "json"]))).unwrap();
    assert_eq!(v["data"]["modules"], 1, "{v}");
    assert_eq!(v["data"]["tables"], 0, "{v}");
}

/// And a plan touching both says both, rather than folding one into the other's
/// count.
#[test]
fn a_plan_touching_tables_and_modules_counts_them_separately() {
    let d = Demo::new("bothcount");
    d.table(ONE_COLUMN);
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();
    d.table(
        "table: dbo.t\ncolumns:\n  id: {type: bigint, nullable: false}\n  extra: {type: int}\n",
    );
    d.module("v.yml", A_VIEW);

    let out = stdout(&d.run(&["plan"]));
    assert!(out.contains("1 table(s) and 1 module(s)"), "{out}");
}

/// A rename answers for the old name and the changes that follow it in the
/// same plan for the new one; counted as they come, one table read as two
/// in the summary line and in the JSON count. Here the renamed table also
/// gains a column.
#[test]
fn a_renamed_table_that_also_changes_counts_once() {
    let d = Demo::new("renamecount");
    d.table(ONE_COLUMN);
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();
    d.table(
        "table: dbo.u\nrenamed_from: dbo.t\ncolumns:\n  id: {type: bigint, nullable: false}\n  extra: {type: int}\n",
    );

    let o = d.run(&["plan"]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    assert!(
        stdout(&o).contains("rename table dbo.t -> dbo.u"),
        "{}",
        stdout(&o)
    );
    assert!(
        stdout(&o).contains("2 change(s) across 1 table(s)"),
        "{}",
        stdout(&o)
    );
    let o = d.run(&["plan", "--format", "json"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(v["data"]["changes"], 2, "{v}");
    assert_eq!(v["data"]["tables"], 1, "{v}");
}

/// The same shape for a role: `RenameRole` answers for the old name, the
/// `Grant` that widens it in the same plan for the new one.
#[test]
fn a_renamed_role_whose_grants_also_change_counts_once() {
    let d = Demo::new("rolerenamecount");
    d.files(&A_TABLE_AND_A_ROLE);
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();

    d.files(&[(
        "app_reader.role.yml",
        "role: reader\ngrants:\n  dbo.customer: [select, insert]\n",
    )]);
    assert_eq!(code(&d.run(&["rename-role", "app_reader", "reader"])), 0);

    let o = d.run(&["plan"]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    assert!(
        stdout(&o).contains("rename role app_reader -> reader"),
        "{}",
        stdout(&o)
    );
    assert!(
        stdout(&o).contains("2 change(s) across 1 role(s)"),
        "{}",
        stdout(&o)
    );
    let o = d.run(&["plan", "--format", "json"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(v["data"]["changes"], 2, "{v}");
    assert_eq!(v["data"]["roles"], 1, "{v}");
}

/// `verify` could not answer, so it must say so through the envelope like every
/// other read-only command — not leave stdout empty for the converter to
/// report as its own generic failure.
#[test]
fn verify_json_emits_an_envelope_when_it_cannot_connect() {
    let d = Demo::new("verifyjson");
    d.table(ONE_COLUMN);

    let o = d.run(&[
        "verify",
        "--db",
        "Server=127.0.0.1,1;Database=nope;User Id=u;Password=p;TrustServerCertificate=true",
        "--format",
        "json",
    ]);
    assert_eq!(code(&o), 1, "{}", stderr(&o));
    let v: serde_json::Value = serde_json::from_str(&stdout(&o))
        .unwrap_or_else(|e| panic!("stdout was not JSON ({e}): {}", stdout(&o)));
    assert_eq!(v["command"], "verify");
    assert_eq!(v["result"], "unanswerable");
    assert_eq!(v["findings"][0]["id"], "environment.unreachable");
    // And still no connection string anywhere in it.
    assert!(!stdout(&o).contains("Password"), "{}", stdout(&o));
}

/// `explain --db` must not call a target ready while an apply holds the lock.
/// During an ordinary transactional apply the newest ledger entry is a
/// completed snapshot, so reading `latest` alone reports `ready` — and hands
/// the reviewer an approval command for an environment that is changing
/// underneath them.
///
/// Live, because only a real ledger can hold a real lock.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn explain_reports_a_locked_target_rather_than_a_ready_one() {
    let Ok(server) = std::env::var("PBPS_TEST_DB") else {
        panic!("PBPS_TEST_DB is not set");
    };
    let own = OwnDatabase::new(&server, "explainlock");
    let connection = own.connection().to_owned();
    let d = Demo::new("explainlock");
    d.table(ONE_COLUMN);
    d.commit();
    let plan = write_plan(&d, "target.json", "transactional");

    // A ledger with an ordinary completed entry, and a lock held on top of it.
    assert_eq!(
        code(&d.run(&["baseline", "--db", &connection, "--reason", "test"])),
        0
    );
    let held = d.run(&[
        "explain",
        "--plan",
        plan.to_str().unwrap(),
        "--db",
        &connection,
        "--format",
        "json",
    ]);
    assert_eq!(code(&held), 0, "{}", stderr(&held));
    let v: serde_json::Value = serde_json::from_str(&stdout(&held)).unwrap();
    // With no apply running the target is ready; that is the control.
    assert_eq!(v["data"]["target"]["state"], "ready", "{v}");

    // Now take the lock the way an apply does, and ask again.
    d.git(&["init", "-q"]);
    on_server(
        &connection,
        "INSERT INTO dbo.__pbps_lock (id, locked_by) VALUES (1, 'someone-else');",
    );

    let o = d.run(&[
        "explain",
        "--plan",
        plan.to_str().unwrap(),
        "--db",
        &connection,
        "--format",
        "json",
    ]);
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    let _ = d.run(&["unlock", "--db", &connection]);

    assert_eq!(v["data"]["target"]["state"], "locked", "{v}");
    assert!(
        v["findings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["id"] == "target.not-ready"),
        "{v}"
    );
}

// ---- Ninth review round ----

/// The identity file escaped serialization the same way the declarations did,
/// one line below the fix for them.
#[test]
fn plan_json_emits_an_envelope_when_the_identity_file_is_unreadable() {
    let d = Demo::new("planids");
    d.table(ONE_COLUMN);
    crate::idtree::write_raw(&d.dir, "dbo.t.json", "{ this is not json");

    let o = d.run(&["plan", "--check", "--format", "json"]);
    assert_eq!(code(&o), 1, "{}", stderr(&o));
    let v: serde_json::Value = serde_json::from_str(&stdout(&o))
        .unwrap_or_else(|e| panic!("stdout was not JSON ({e}): {}", stdout(&o)));
    assert_eq!(v["command"], "plan");
    assert_eq!(v["result"], "unanswerable");
    assert_eq!(v["findings"][0]["id"], "identity.unreadable");
    assert!(
        v["findings"][0]["location"]["file"]
            .as_str()
            .unwrap()
            .ends_with(".pbps/ids"),
        "{v}"
    );
}

/// `doctor` answers "can I deploy from here", and while the lock is held an
/// apply is refused — so a readiness check that passed would be answering a
/// different question than the one it was asked.
///
/// Live, because only a real ledger can hold a real lock.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn doctor_does_not_report_ready_while_the_lock_is_held() {
    let Ok(server) = std::env::var("PBPS_TEST_DB") else {
        panic!("PBPS_TEST_DB is not set");
    };
    let own = OwnDatabase::new(&server, "doctorlock");
    let connection = own.connection().to_owned();
    let d = Demo::new("doctorlock");
    d.table(ONE_COLUMN);
    d.commit();
    assert_eq!(
        code(&d.run(&["baseline", "--db", &connection, "--reason", "test"])),
        0
    );

    on_server(
        &connection,
        "INSERT INTO dbo.__pbps_lock (id, locked_by) VALUES (1, 'someone-else');",
    );

    let o = d.run(&["doctor", "--db", &connection, "--format", "json"]);
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    let _ = d.run(&["unlock", "--db", &connection]);
    assert_eq!(
        v["result"], "findings",
        "a held lock is not a clean report: {v}"
    );
    assert_eq!(code(&o), FINDING, "{}", stderr(&o));
    let locked = v["findings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["id"] == "state.locked")
        .unwrap_or_else(|| panic!("no state.locked finding: {v}"));
    assert_eq!(locked["severity"], "error", "{v}");
    // It found this by looking, so it is a finding (exit 2), not unanswerable.
    let remedy = locked["remedy"].as_str().unwrap();
    assert!(remedy.contains("pbps unlock"), "{v}");
    // And the remedy is runnable by the caller who got it. This target was
    // named with `--db`, and this project configures no environment at all, so
    // the `--env <redacted label>` this used to offer named nothing
    // (DECISIONS 197). The connection string stays out: it carries the
    // password, and a remedy is printed.
    assert!(!remedy.contains("--env"), "{v}");
    // Quoted: "runnable" includes "pasteable", and a bare `<connection string>`
    // is a redirection in every shell a remedy is pasted into. This assertion
    // read the unquoted spelling until `placeholder` started quoting them all,
    // and no PR could see it fail — the live job runs only after a merge.
    assert!(remedy.contains(r#"--db "<connection string>""#), "{v}");
    assert!(!remedy.contains(&connection), "{v}");
}

// ---- Tenth review round ----

/// A path no shell-quoting can carry across POSIX shells, PowerShell and `cmd`
/// alike is printed on a line of its own instead of being guessed at. `cmd`
/// does not treat `'` as quoting, so `&` in a single-quoted path splits the
/// command there — the opposite of the "fails safe" it was claimed to be.
#[test]
fn an_unquotable_plan_path_is_shown_rather_than_inlined() {
    let d = Demo::new("unquotable");
    risky_plan(&d);
    let dir = d.dir.join("a&b");
    std::fs::create_dir_all(&dir).unwrap();
    let plan = dir.join("plan.json");
    std::fs::copy(d.dir.join("plan.json"), &plan).unwrap();

    let out = stdout(&d.run(&["explain", "--plan", plan.to_str().unwrap()]));
    let command = out
        .lines()
        .find(|l| l.trim_start().starts_with("pbps "))
        .unwrap_or_else(|| panic!("no command in:\n{out}"));
    assert!(command.contains("\"<plan path>\""), "{command}");
    assert!(
        !command.contains("a&b"),
        "the path must not be inlined at all: {command}"
    );
    // And it is shown, so the reviewer can still act on it.
    assert!(out.contains("\"<plan path>\" is:"), "{out}");
    assert!(out.contains("a&b"), "{out}");

    let v: serde_json::Value = serde_json::from_str(&stdout(&d.run(&[
        "explain",
        "--plan",
        plan.to_str().unwrap(),
        "--format",
        "json",
    ])))
    .unwrap();
    assert!(
        v["data"]["plan_path"].as_str().unwrap().contains("a&b"),
        "{v}"
    );
}

/// An unset `url_env` variable is the commonest first-run problem, and `doctor`
/// has a diagnosis for it. Failing at `target.resolve` instead made the
/// single-environment path — the one a person onboarding actually types — the
/// one that answered worst.
#[test]
fn doctor_env_diagnoses_an_unset_variable_rather_than_failing_at_resolution() {
    let d = Demo::new("doctorenvunset");
    d.table(ONE_COLUMN);
    std::fs::write(
        d.dir.join("pbps.yml"),
        "dialect: mssql\nenvironments:\n  prod:\n    url_env: PBPS_DOCTOR_ENV_UNSET\n",
    )
    .unwrap();

    let o = d.run(&["doctor", "--env", "prod", "--format", "json"]);
    assert_eq!(code(&o), 1, "{}", stderr(&o));
    let v: serde_json::Value = serde_json::from_str(&stdout(&o))
        .unwrap_or_else(|e| panic!("stdout was not JSON ({e}): {}", stdout(&o)));
    assert_eq!(v["result"], "unanswerable");
    assert_eq!(v["data"]["environments"][0]["environment"], "prod");
    assert_eq!(v["data"]["environments"][0]["state"], "unconfigured");
    assert!(
        v["findings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["id"] == "environment.unconfigured"
                && f["message"]
                    .as_str()
                    .unwrap()
                    .contains("PBPS_DOCTOR_ENV_UNSET")),
        "{v}"
    );
    // The project half of the report still ran.
    assert_eq!(v["data"]["tables"], 1, "{v}");
}

/// A database pbps has never touched must come back `uninitialized`, not
/// `unreachable`. This regressed once — the lock check was added ahead of the
/// initialization check, and `lock_holder` selects from a `__pbps_lock` that a
/// virgin database does not have — so it is pinned against a real server.
///
/// `tempdb` is the target: it always exists, holds none of pbps's tables, and
/// nothing here writes to it.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn explain_calls_a_never_initialized_database_uninitialized() {
    let Ok(connection) = std::env::var("PBPS_TEST_DB") else {
        panic!("PBPS_TEST_DB is not set");
    };
    // Point the same server at a database pbps has never initialized.
    let virgin = if connection.to_lowercase().contains("database=") {
        connection
            .split(';')
            .map(|p| {
                if p.to_lowercase().starts_with("database=") {
                    "Database=tempdb".to_owned()
                } else {
                    p.to_owned()
                }
            })
            .collect::<Vec<_>>()
            .join(";")
    } else {
        format!("{connection};Database=tempdb")
    };

    let d = Demo::new("explainvirgin");
    d.table(ONE_COLUMN);
    let plan = write_plan(&d, "target.json", "transactional");

    let o = d.run(&[
        "explain",
        "--plan",
        plan.to_str().unwrap(),
        "--db",
        &virgin,
        "--format",
        "json",
    ]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(
        v["data"]["target"]["state"], "uninitialized",
        "a reachable database pbps has never touched is not unreachable: {v}"
    );
}

// ---- Self-review: the same pattern, a third time ----

/// Found by sweeping this branch for the shape the review kept catching — an
/// error read as good news. `server_version` and `edition` were `.ok()` and
/// `if let Ok`, so a server whose version could not be read never had the
/// 2016-SP1 `CREATE OR ALTER` gate applied, and `doctor` could still say
/// `ready` for a server that would reject every module statement in the plan.
///
/// The live counterpart is the control: against a real server the capabilities
/// *are* read, so no such finding appears and the fields are populated.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn doctor_reports_server_capabilities_or_says_it_could_not_read_them() {
    let Ok(connection) = std::env::var("PBPS_TEST_DB") else {
        panic!("PBPS_TEST_DB is not set");
    };
    let d = Demo::new("doctorcaps");
    d.table(ONE_COLUMN);
    d.commit();

    let o = d.run(&["doctor", "--db", &connection, "--format", "json"]);
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    let env = &v["data"]["environments"][0];

    // Read successfully, so both capability answers are present and the
    // "undetermined" finding is absent. An empty `supports_create_or_alter`
    // must never be able to pass for "fine".
    assert!(env["supports_create_or_alter"].is_boolean(), "{v}");
    assert!(env["supports_online"].is_boolean(), "{v}");
    assert!(env.get("server_capabilities_unknown").is_none(), "{v}");
    assert!(
        !v["findings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["id"] == "server.capabilities-unknown"),
        "{v}"
    );
}

// ---- Eleventh review round ----

/// The file half of an explanation is the whole point of the command, and
/// `target_state` already degrades an unreachable database to one line in the
/// report. An unset `url_env` variable must not do worse than an unplugged
/// network cable — it did, suppressing the entire explanation.
#[test]
fn explain_still_explains_when_the_environment_variable_is_unset() {
    let d = Demo::new("explainunset");
    let plan = risky_plan(&d);
    std::fs::write(
        d.dir.join("pbps.yml"),
        "dialect: mssql\nenvironments:\n  prod:\n    url_env: PBPS_EXPLAIN_UNSET\n",
    )
    .unwrap();

    let o = d.run(&["explain", "--plan", plan.to_str().unwrap(), "--env", "prod"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let out = stdout(&o);
    // The explanation is all there.
    assert!(out.contains("drop column pii"), "{out}");
    assert!(out.contains("data can be lost"), "{out}");
    // And the target is reported as what it is, not silently omitted.
    assert!(out.contains("unconfigured"), "{out}");
    assert!(out.contains("PBPS_EXPLAIN_UNSET"), "{out}");

    let v: serde_json::Value = serde_json::from_str(&stdout(&d.run(&[
        "explain",
        "--plan",
        plan.to_str().unwrap(),
        "--env",
        "prod",
        "--format",
        "json",
    ])))
    .unwrap();
    assert_eq!(v["data"]["target"]["state"], "unconfigured", "{v}");
    assert_eq!(v["data"]["change_count"], 2, "{v}");
}

/// Environment names are YAML map keys, so `US West` is a valid one — and
/// interpolated verbatim into a copy-pastable remedy it becomes two arguments.
#[test]
fn a_remedy_quotes_an_environment_name_a_shell_would_split() {
    let d = Demo::new("remedyquote");
    d.table(ONE_COLUMN);
    std::fs::write(
        d.dir.join("pbps.yml"),
        "dialect: mssql\nenvironments:\n  \"US West\":\n    url_env: PBPS_REMEDY_QUOTE_UNSET\n",
    )
    .unwrap();

    let v: serde_json::Value =
        serde_json::from_str(&stdout(&d.run(&["doctor", "--format", "json"]))).unwrap();
    for f in v["findings"].as_array().unwrap() {
        let Some(remedy) = f["remedy"].as_str() else {
            continue;
        };
        if !remedy.contains("--env ") {
            continue;
        }
        assert!(
            remedy.contains("--env \"US West\""),
            "an environment name a shell would split must be quoted: {remedy}"
        );
    }
}

// ---- The sweep: every fallible step before a JSON branch ----
//
// The findings above arrived one command at a time, each one an error escaping
// through `?` before its command reached the envelope. Rather than wait for the
// rest to be reported, `output::or_unanswerable` was introduced and every such
// step in every read-only command routed through it. These are the sites that
// sweep found; they are grouped because they are one bug, not four.

/// Resolving the target happens in the dispatcher, before the command body, so
/// an unset `url_env` — the commonest first-run failure — escaped even though
/// the body itself was careful.
#[test]
fn verify_json_emits_an_envelope_when_the_environment_variable_is_unset() {
    let d = Demo::new("verifyunset");
    d.table(ONE_COLUMN);
    std::fs::write(
        d.dir.join("pbps.yml"),
        "dialect: mssql\nenvironments:\n  prod:\n    url_env: PBPS_VERIFY_UNSET\n",
    )
    .unwrap();

    let o = d.run(&["verify", "--env", "prod", "--format", "json"]);
    assert_eq!(code(&o), 1, "{}", stderr(&o));
    let v: serde_json::Value = serde_json::from_str(&stdout(&o))
        .unwrap_or_else(|e| panic!("stdout was not JSON ({e}): {}", stdout(&o)));
    assert_eq!(v["command"], "verify");
    assert_eq!(v["result"], "unanswerable");
    assert_eq!(v["findings"][0]["id"], "environment.unconfigured");
}

/// Listing the declarations is the step before `fmt` has anything at all to
/// say. A declarations path that is not a directory is a misconfigured
/// `pbps.yml`, not a formatting finding — but it still has to arrive as one.
#[test]
fn fmt_json_emits_an_envelope_when_the_declarations_cannot_be_listed() {
    let d = Demo::new("fmtunlistable");
    // A file where the schema directory should be: the listing fails for a
    // reason the user can act on, which is the case worth reporting. Permission
    // bits would not do — the test suite may run as root.
    std::fs::remove_dir_all(d.dir.join("schema")).unwrap();
    std::fs::write(d.dir.join("schema"), "not a directory\n").unwrap();

    let o = d.run(&["fmt", "--format", "json"]);
    assert_eq!(code(&o), 1, "{}", stderr(&o));
    let v: serde_json::Value = serde_json::from_str(&stdout(&o))
        .unwrap_or_else(|e| panic!("stdout was not JSON ({e}): {}", stdout(&o)));
    assert_eq!(v["command"], "fmt");
    assert_eq!(v["result"], "unanswerable");
    assert_eq!(v["findings"][0]["id"], "load.io");
}

// ---- Twelfth review round ----

// ---- Fourteenth review round ----

/// The last upstream site in the escaping-`?` pattern, and the only one no
/// command body could have caught: project discovery runs before dispatch. Its
/// failure is also the very first one a new user meets.
#[test]
fn every_json_command_emits_an_envelope_when_the_project_cannot_be_discovered() {
    let d = Demo::new("nodiscovery");
    // A directory that is not a project and has no project above it: `pbps.yml`
    // is removed and the search must not escape into the repository this test
    // suite itself lives in.
    std::fs::remove_file(d.dir.join("pbps.yml")).unwrap();

    for command in [
        vec!["validate"],
        vec!["plan", "--check"],
        vec!["fmt", "--check"],
        vec!["doctor"],
        vec!["status"],
    ] {
        let mut args = command.clone();
        args.extend(["--format", "json"]);
        let o = d.run(&args);
        assert_eq!(code(&o), 1, "{command:?}: {}", stderr(&o));
        let v: serde_json::Value = serde_json::from_str(&stdout(&o))
            .unwrap_or_else(|e| panic!("{command:?}: stdout was not JSON ({e}): {}", stdout(&o)));
        assert_eq!(v["command"], command[0], "{v}");
        assert_eq!(v["result"], "unanswerable", "{v}");
        assert_eq!(v["findings"][0]["id"], "project.undiscoverable", "{v}");
    }
}

/// The negative half: a command that speaks no envelope must not grow one, and
/// the human format must stay human. A JSON envelope on stdout where a script
/// expects a rendered document would be a new bug, not a fix.
#[test]
fn a_command_without_an_envelope_does_not_gain_one_from_the_discovery_wrapper() {
    let d = Demo::new("nodiscoveryhuman");
    std::fs::remove_file(d.dir.join("pbps.yml")).unwrap();

    for args in [vec!["validate"], vec!["docs"], vec!["unlock", "--env", "x"]] {
        let o = d.run(&args);
        assert_ne!(code(&o), 0, "{args:?}");
        assert!(
            !stdout(&o).trim_start().starts_with('{'),
            "{args:?} printed an envelope on stdout: {}",
            stdout(&o)
        );
    }
}

/// A change the differ cannot express is a *reachable* planning failure — it
/// needs only a declaration that adds IDENTITY to an existing column (decision
/// 5: it cannot be done with ALTER) — and it left `plan --format json` printing
/// prose on stderr and nothing on stdout.
///
/// Each unexpressible change becomes its own finding rather than one collapsed
/// message: the differ hands back one error per change, and the column name in
/// it is the entire remedy.
#[test]
fn plan_json_emits_an_envelope_when_a_change_cannot_be_expressed() {
    let d = Demo::new("unexpressible");
    d.table(ONE_COLUMN);
    d.commit();
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();

    // The same column, now IDENTITY: a change ALTER cannot make.
    d.table("table: dbo.t\ncolumns:\n  id: {type: bigint, nullable: false, identity: [1, 1]}\n");

    let o = d.run(&["plan", "--check", "--format", "json"]);
    assert_eq!(code(&o), 1, "{}", stderr(&o));
    let v: serde_json::Value = serde_json::from_str(&stdout(&o))
        .unwrap_or_else(|e| panic!("stdout was not JSON ({e}): {}", stdout(&o)));
    assert_eq!(v["command"], "plan");
    assert_eq!(v["result"], "unanswerable", "{v}");
    assert_eq!(v["findings"][0]["id"], "change.unexpressible", "{v}");
    assert!(
        v["findings"][0]["message"]
            .as_str()
            .is_some_and(|m| m.contains("IDENTITY")),
        "the message must name what cannot be done: {v}"
    );
}

// ---- Sixteenth review round ----

/// A plan that reads and deserializes perfectly can still carry a typed change
/// the emitter refuses — a `create_table` whose table has no columns. That is a
/// third, later failure than the two `cmd_explain` already handled, and it left
/// the reviewer's own command printing nothing at all.
#[test]
fn explain_json_emits_an_envelope_when_a_plan_cannot_be_rendered() {
    let d = Demo::new("explainunrenderable");
    d.table(ONE_COLUMN);
    d.commit();
    let plan = d.dir.join("plan.json");
    assert_eq!(code(&d.run(&["plan", "--out", plan.to_str().unwrap()])), 0);
    let raw = std::fs::read_to_string(&plan).unwrap();
    let mut v: serde_json::Value = serde_json::from_str(&raw).unwrap();

    // Empty the created table's columns. The plan stays a structurally valid,
    // current-version plan that deserializes cleanly — which is the point: the
    // two earlier guards both pass, and only the emitter can refuse it.
    let changes = v["changes"]["changes"].as_array_mut().unwrap();
    let target = changes
        .iter_mut()
        .find(|c| c["op"] == "create_table")
        .expect("the plan should create a table");
    target["table"]["columns"] = serde_json::json!({});
    let broken = d.dir.join("broken.json");
    std::fs::write(&broken, serde_json::to_string_pretty(&v).unwrap()).unwrap();

    let o = d.run(&[
        "explain",
        "--plan",
        broken.to_str().unwrap(),
        "--format",
        "json",
    ]);
    assert_ne!(code(&o), 0, "{}", stderr(&o));
    let v: serde_json::Value = serde_json::from_str(&stdout(&o))
        .unwrap_or_else(|e| panic!("stdout was not JSON ({e}): {}", stdout(&o)));
    assert_eq!(v["command"], "explain");
    assert_eq!(v["result"], "unanswerable", "{v}");
    // Specifically the *third* guard, not one of the two that already existed:
    // a plan.unreadable here would mean the fixture is broken in a way that
    // never reaches the emitter, and the test would pass without testing this.
    assert_eq!(v["findings"][0]["id"], "plan.unexplainable", "{v}");
}

// ---- Seventeenth review round ----

/// A `--base` that is missing, malformed or of an unsupported version is a
/// failure of the *input*: the command never got as far as comparing anything.
/// It escaped before the JSON branch, so an offline `plan` in CI printed
/// nothing at all for the commonest way of pointing it at the wrong file.
#[test]
fn plan_json_emits_an_envelope_when_the_baseline_cannot_be_read() {
    let d = Demo::new("planbadbase");
    d.table(ONE_COLUMN);
    // The identity check runs first, so the project has to be settled or the
    // test would pass on a `identity.stale` finding instead — a different
    // envelope, from a different guard.
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();

    for base in ["nowhere.json", "junk.json"] {
        if base == "junk.json" {
            std::fs::write(d.dir.join(base), "not a state snapshot").unwrap();
        }
        let path = d.dir.join(base);
        let o = d.run(&[
            "plan",
            "--check",
            "--base",
            path.to_str().unwrap(),
            "--format",
            "json",
        ]);
        assert_eq!(code(&o), 1, "{base}: {}", stderr(&o));
        let v: serde_json::Value = serde_json::from_str(&stdout(&o))
            .unwrap_or_else(|e| panic!("{base}: stdout was not JSON ({e}): {}", stdout(&o)));
        assert_eq!(v["command"], "plan");
        assert_eq!(v["result"], "unanswerable", "{v}");
        assert_eq!(v["findings"][0]["id"], "baseline.unreadable", "{v}");
    }
}

// ---- Eighteenth review round ----

/// `explain`'s file half is the whole point of the command: the reviewer may
/// have been handed nothing but the plan. `--env` needs a project to resolve
/// the *name*, but that is a fact about the environment, not about the
/// explanation — and discovery failing suppressed the entire report.
#[test]
fn explain_still_explains_with_an_env_outside_a_project() {
    let d = Demo::new("explainnoproject");
    let plan = risky_plan(&d);
    let elsewhere = d.root.join("no-project");
    std::fs::create_dir_all(&elsewhere).unwrap();

    let o = Command::new(BIN)
        .arg("--project")
        .arg(&elsewhere)
        .args(["explain", "--plan", plan.to_str().unwrap(), "--env", "prod"])
        .output()
        .unwrap();
    // Still exit 0: explaining a plan is not a gate, whatever the target did.
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let out = stdout(&o);
    assert!(
        out.contains("dbo.customer"),
        "the plan must still be explained: {out}"
    );
    assert!(
        out.contains("prod"),
        "the environment must still be named, as unresolved: {out}"
    );
}

/// The artifact is the deliverable, so a `--out` that cannot be written is a
/// failure of the whole command — and it escaped before the JSON branch. A
/// missing parent directory is the ordinary way this happens in CI.
#[test]
fn plan_json_emits_an_envelope_when_the_artifact_cannot_be_written() {
    let d = Demo::new("planunwritable");
    d.table(ONE_COLUMN);
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();

    let nowhere = d.dir.join("no/such/dir/plan.json");
    for flag in ["--out", "--sql"] {
        let o = d.run(&["plan", flag, nowhere.to_str().unwrap(), "--format", "json"]);
        assert_eq!(code(&o), 1, "{flag}: {}", stderr(&o));
        let v: serde_json::Value = serde_json::from_str(&stdout(&o))
            .unwrap_or_else(|e| panic!("{flag}: stdout was not JSON ({e}): {}", stdout(&o)));
        assert_eq!(v["command"], "plan");
        assert_eq!(v["result"], "unanswerable", "{v}");
        assert_eq!(v["findings"][0]["id"], "plan.unwritable", "{v}");
    }
}

/// The three-way exit-code split is the feature (SPEC §9.8), and this is the
/// case that most needs it to be right: the database *was* reached and a
/// difference *was* established — the differ simply has no `Change` for it —
/// so it is drift, not "could not look". Folding it into the connection
/// catch-all reported `environment.unreachable` and exited 1, waking whoever
/// owns CI instead of whoever owns the schema.
///
/// Only a real engine can produce this: `IDENTITY` is a property no `ALTER`
/// can change, so it needs a table that really has one and really loses it.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn verify_calls_an_unexpressible_live_difference_drift_not_unreachable() {
    let Ok(server) = std::env::var("PBPS_TEST_DB") else {
        panic!("PBPS_TEST_DB is not set");
    };
    let own = OwnDatabase::new(&server, "verifyidentity");
    let connection = own.connection().to_owned();

    let d = Demo::new("verifyidentity");
    d.table("table: dbo.ident_drift\ncolumns:\n  id: {type: bigint, nullable: false, identity: [1, 1]}\n");
    d.commit();
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();

    on_server(
        &connection,
        "IF OBJECT_ID(N'dbo.ident_drift', N'U') IS NOT NULL DROP TABLE dbo.ident_drift; \
         CREATE TABLE dbo.ident_drift (id bigint IDENTITY(1,1) NOT NULL);",
    );
    // Records the live state, which has the IDENTITY, as the baseline.
    assert_eq!(
        code(&d.run(&["snapshot", "--db", &connection, "--force"])),
        0
    );
    // The same table without it. No ALTER can do this, which is the point.
    on_server(
        &connection,
        "DROP TABLE dbo.ident_drift; CREATE TABLE dbo.ident_drift (id bigint NOT NULL);",
    );

    let o = d.run(&["verify", "--db", &connection, "--format", "json"]);
    let v: serde_json::Value = serde_json::from_str(&stdout(&o))
        .unwrap_or_else(|e| panic!("stdout was not JSON ({e}): {}", stdout(&o)));
    assert_eq!(
        code(&o),
        FINDING,
        "reached and differing is exit 2, not 1: {v}"
    );
    assert_eq!(v["result"], "findings", "{v}");
    // By id, not by position: the report now also carries the ordinary drift
    // summary, and asserting `findings[0]` would break on an unrelated change
    // to their order.
    let unexpressible = v["findings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["id"] == "state.drift-unexpressible")
        .unwrap_or_else(|| panic!("no unexpressible finding: {v}"));
    assert!(
        unexpressible["message"]
            .as_str()
            .is_some_and(|m| m.contains("IDENTITY")),
        "the message must name what differs: {v}"
    );
    // It reaches the *report*, which is what the `on_drift` hook receives —
    // the whole point of carrying it there rather than on a parallel path.
    assert_eq!(
        v["data"]["unexpressible"].as_array().map(Vec::len),
        Some(1),
        "{v}"
    );
    // And the summary counts it. "0 difference(s)" beside a drift verdict
    // reads as a bug in the tool rather than a fact about the database.
    let summary = v["findings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["id"] == "state.drift")
        .unwrap_or_else(|| panic!("no drift summary: {v}"));
    assert!(
        summary["message"]
            .as_str()
            .is_some_and(|m| m.contains("1 difference")),
        "{summary}"
    );
}

/// The last two pre-existing instances of "an absence read as good news",
/// closed after the review stopped rather than left as a follow-up.
///
/// `pull`'s guard is the only thing between an unforced pull and the user's
/// declarations, and it read three different "I do not know" answers as
/// "there is nothing here": a failed listing, and a declarations path that
/// exists but is not a directory.
///
/// Only the second is reachable from a test — a listing that fails on a real
/// directory needs permissions this suite cannot rely on, since it may run as
/// root. That one is fixed by inspection and carries no test; saying so is
/// better than a test that passes down the path that already worked.
#[test]
fn pull_refuses_when_it_cannot_tell_whether_declarations_exist() {
    let d = Demo::new("pullunlistable");
    // A file where the declarations directory should be.
    std::fs::remove_dir_all(d.dir.join("schema")).unwrap();
    std::fs::write(d.dir.join("schema"), "not a directory\n").unwrap();

    // The guard runs before anything connects, so the unreachable server in the
    // connection string is never contacted — and must not be what fails.
    let o = d.run(&["pull", "--db", "Server=x;Database=y"]);
    assert_ne!(code(&o), 0, "{}", stdout(&o));
    assert!(
        stderr(&o).contains("is not a directory"),
        "the refusal must name the real problem, not a connection failure: {}",
        stderr(&o)
    );
    // And it must not have begun overwriting anything.
    assert!(
        d.dir.join("schema").is_file(),
        "pull must not have touched the declarations path"
    );
}

// ---- Nineteenth review round ----
//
// Two writes escaped the envelope: `fmt` rewriting a declaration, and `plan`
// writing the identity file. Both are fixed in `crates/pbps-cli/src/main.rs`
// and **neither carries a test**, which is worth stating rather than papering
// over with one that passes elsewhere.
//
// Making a write fail while the matching read succeeds needs either permission
// bits or an immutable flag. This suite may run as root, which defeats the
// first, and it runs on Windows too, which defeats the second. Every cheaper
// fixture — a directory where the file goes, a file where the directory goes —
// trips the *read* guard one line earlier and produces that guard's envelope,
// so a test built on one would assert a passing behaviour that already worked.
// That mistake has been made three times on this branch already.

// ---- Twenty-first review round ----

/// `db::target` refuses both flags for every other command; `explain`'s
/// project-free path bypassed that resolver and silently preferred `--db`
/// while still printing `--env` in the approval command. The reviewer would
/// validate one database and paste a command that applies to another.
#[test]
fn explain_refuses_a_db_and_an_env_together() {
    let d = Demo::new("explainbothtargets");
    let plan = risky_plan(&d);

    let o = d.run(&[
        "explain",
        "--plan",
        plan.to_str().unwrap(),
        "--db",
        "Server=x;Database=y",
        "--env",
        "prod",
    ]);
    assert_ne!(code(&o), 0, "{}", stdout(&o));
    assert!(
        stderr(&o).contains("pass one of them"),
        "the refusal must be the shared one, not a connection failure: {}",
        stderr(&o)
    );
    // And nothing was explained: an approval command naming the wrong target
    // is the specific harm here.
    assert!(
        !stdout(&o).contains("pbps apply"),
        "no approval command may be printed: {}",
        stdout(&o)
    );
}

// ---- Twenty-second review round ----

/// The refusal added one round earlier was a bare `return`, which put back the
/// escape the rest of `explain` had just been cured of. A new refusal is still
/// an answer, and a consumer has to be able to read it.
#[test]
fn explain_json_emits_an_envelope_when_the_target_flags_conflict() {
    let d = Demo::new("explainbothjson");
    let plan = risky_plan(&d);

    let o = d.run(&[
        "explain",
        "--plan",
        plan.to_str().unwrap(),
        "--db",
        "Server=x;Database=y",
        "--env",
        "prod",
        "--format",
        "json",
    ]);
    assert_ne!(code(&o), 0, "{}", stdout(&o));
    let v: serde_json::Value = serde_json::from_str(&stdout(&o))
        .unwrap_or_else(|e| panic!("stdout was not JSON ({e}): {}", stdout(&o)));
    assert_eq!(v["command"], "explain");
    assert_eq!(v["result"], "unanswerable", "{v}");
    assert_eq!(v["findings"][0]["id"], "target.conflicting", "{v}");
}

/// Flag validations run before `cmd_plan` and its JSON handling, which is
/// exactly why they escaped the envelope. A consumer told "produced no output"
/// cannot say which flags contradicted each other.
#[test]
fn plan_json_emits_an_envelope_when_the_flags_contradict() {
    let d = Demo::new("planflags");
    d.table(ONE_COLUMN);
    d.commit();

    for args in [
        vec!["plan", "--check", "--db", "Server=x;Database=y"],
        vec!["plan", "--staged"],
    ] {
        let mut argv = args.clone();
        argv.extend(["--format", "json"]);
        let o = d.run(&argv);
        assert_eq!(code(&o), 1, "{args:?}: {}", stderr(&o));
        let v: serde_json::Value = serde_json::from_str(&stdout(&o))
            .unwrap_or_else(|e| panic!("{args:?}: stdout was not JSON ({e}): {}", stdout(&o)));
        assert_eq!(v["command"], "plan");
        assert_eq!(v["result"], "unanswerable", "{v}");
        assert_eq!(v["findings"][0]["id"], "flags.conflicting", "{v}");
    }
}

// ---- Twenty-sixth review round ----

/// `--check` is the read-only file check CI runs, and "read-only" has to hold
/// for the artifact flags too. With a current identity file the command fell
/// through to the unconditional `--out` / `--sql` writes, so a job that meant
/// to check wrote a plan and a script — and a later reviewer had an artifact no
/// deployment ever produced.
///
/// Refused rather than skipped: silently not writing leaves the previous run's
/// file on disk, and the job then reviews a stale one instead of none.
#[test]
fn check_mode_refuses_the_flags_that_would_write_a_file() {
    let d = Demo::new("checkwrites");
    d.table(ONE_COLUMN);
    // Planned and committed first, so the identity file is current: that is the
    // state in which the writes used to be reached.
    d.run(&["plan"]);
    d.commit();

    for flag in ["--out", "--sql"] {
        let path = d
            .dir
            .join(format!("artifact{}", flag.trim_start_matches('-')));
        let o = d.run(&["plan", "--check", flag, path.to_str().unwrap()]);
        assert_eq!(code(&o), 1, "{flag}: {}", stderr(&o));
        assert!(stderr(&o).contains("--check"), "{flag}: {}", stderr(&o));
        assert!(!path.exists(), "{flag} wrote {} anyway", path.display());
    }
}

/// The same three refusals through `--format json`. The `--dev` half used to be
/// a `bail!` deep inside the command, after the artifact writes, so a consumer
/// asking for JSON got an empty stdout and the converter's generic "no output"
/// — which names no flag and so cannot be acted on.
#[test]
fn check_mode_refusals_reach_the_json_envelope() {
    let d = Demo::new("checkwritesjson");
    d.table(ONE_COLUMN);
    d.run(&["plan"]);
    d.commit();

    let artifact = d.dir.join("artifact.json");
    for args in [
        vec!["plan", "--check", "--dev", "docker://mssql"],
        vec!["plan", "--check", "--out", artifact.to_str().unwrap()],
        vec!["plan", "--check", "--sql", artifact.to_str().unwrap()],
    ] {
        let mut argv = args.clone();
        argv.extend(["--format", "json"]);
        let o = d.run(&argv);
        assert_eq!(code(&o), 1, "{args:?}: {}", stderr(&o));
        let v: serde_json::Value = serde_json::from_str(&stdout(&o))
            .unwrap_or_else(|e| panic!("{args:?}: stdout was not JSON ({e}): {}", stdout(&o)));
        assert_eq!(v["command"], "plan");
        assert_eq!(v["result"], "unanswerable", "{v}");
        assert_eq!(v["findings"][0]["id"], "flags.conflicting", "{v}");
        assert!(!artifact.exists(), "{args:?} wrote the artifact anyway");
    }
}

/// The negative case the refusals must not have swallowed: without `--check`,
/// both artifact flags still produce their files.
#[test]
fn the_artifact_flags_still_write_without_check() {
    let d = Demo::new("artifactswrite");
    d.table(ONE_COLUMN);

    let plan = d.dir.join("plan.json");
    let sql = d.dir.join("plan.sql");
    let o = d.run(&[
        "plan",
        "--out",
        plan.to_str().unwrap(),
        "--sql",
        sql.to_str().unwrap(),
    ]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    assert!(plan.is_file(), "no {}", plan.display());
    assert!(sql.is_file(), "no {}", sql.display());
}

/// The config schema's justification is the declaration schema's: it accepts
/// exactly what the tool accepts. `dev::spec` requires exactly one backend and
/// refuses both `dev: {}` and a block naming two, so a schema that left the
/// derive's shape alone blessed a pbps.yml no `plan` can run.
#[test]
fn the_config_schema_demands_exactly_one_dev_backend() {
    let d = Demo::new("devschema");
    let v: serde_json::Value =
        serde_json::from_str(&stdout(&d.run(&["schema", "--kind", "config"]))).unwrap();
    let branches = v["$defs"]["Dev"]["oneOf"].as_array().unwrap();

    assert_eq!(branches.len(), 3, "{v}");
    let sources = ["docker", "url_env", "resolver"];
    for key in sources {
        let branch = branches
            .iter()
            .find(|b| b["required"] == serde_json::json!([key]))
            .unwrap_or_else(|| panic!("no branch for {key}: {v}"));
        // The type is pinned as well as the presence: `required` is satisfied
        // by an explicit null, which YAML writes as `docker:` with nothing
        // after it, and serde reads that as absent.
        assert_eq!(branch["properties"][key]["type"], "string", "{branch}");
        // And the other key is constrained, not merely unrequired: `required`
        // alone accepts a block naming both, which `dev::spec` refuses. Pinned
        // to null rather than `false` for the reason the module branches are:
        // `url_env:` written empty is absent to serde, so the block resolves.
        for other in sources.into_iter().filter(|other| *other != key) {
            assert_eq!(branch["properties"][other]["type"], "null", "{branch}");
        }
    }
}

/// The other half of that property, from the tool's side: the two shapes the
/// schema now refuses are the two the CLI refuses. Asserted against a real
/// `plan`, because a schema pinned only to itself would keep agreeing with a
/// loader that had changed underneath it.
#[test]
fn a_dev_block_naming_neither_or_both_backends_is_refused() {
    for (name, block) in [
        ("devneither", "dev: {}\n"),
        ("devboth", "dev:\n  docker: img\n  url_env: PBPS_DEV_URL\n"),
    ] {
        let d = Demo::new(name);
        std::fs::write(d.dir.join("pbps.yml"), format!("dialect: mssql\n{block}")).unwrap();
        d.table(ONE_COLUMN);

        let o = d.run(&["plan", "--format", "json"]);
        assert_eq!(code(&o), 1, "{name}: {}", stderr(&o));
        let v: serde_json::Value = serde_json::from_str(&stdout(&o))
            .unwrap_or_else(|e| panic!("{name}: stdout was not JSON ({e}): {}", stdout(&o)));
        assert_eq!(v["findings"][0]["id"], "rehearsal.unavailable", "{v}");
    }
}

// ---- Twenty-seventh review round ----

/// A lock held over an empty ledger is exactly what a *first* `bootstrap` looks
/// like while it runs: `state::lock` calls `ensure_tables`, so both tables
/// exist before anything records a snapshot. `status` returned at
/// "uninitialized" without reading the lock, so an apply in flight — and the
/// stale lock an interrupted first bootstrap leaves behind — were invisible in
/// the human view and the JSON alike.
///
/// Set up with the tool's own functions rather than a copy of the DDL: no flag
/// produces this state, and a hand-written `INSERT` would pin the test to a
/// ledger shape the tool is free to change.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn status_reports_a_lock_held_over_an_empty_ledger() {
    let Ok(connection) = std::env::var("PBPS_TEST_DB") else {
        panic!("PBPS_TEST_DB is not set");
    };
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();

    let d = Demo::new("statuslock");
    d.table(ONE_COLUMN);
    d.commit();
    let var = format!("PBPS_STATUS_LOCK_{}", std::process::id());
    std::fs::write(
        d.dir.join("pbps.yml"),
        format!("dialect: mssql\nenvironments:\n  test:\n    url_env: {var}\n"),
    )
    .unwrap();

    rt.block_on(async {
        let mut conn = connect_live(&connection).await.unwrap();
        // Whatever an earlier test left: this asserts about an *empty* ledger.
        let _ = conn
            .execute(
                "IF OBJECT_ID(N'dbo.__pbps_state', N'U') IS NOT NULL DROP TABLE dbo.__pbps_state;",
            )
            .await;
        let _ = conn
            .execute(
                "IF OBJECT_ID(N'dbo.__pbps_lock', N'U') IS NOT NULL DROP TABLE dbo.__pbps_lock;",
            )
            .await;
        pbps_mssql::state::lock(&mut conn, "the-interrupted-bootstrap")
            .await
            .expect("take the lock");
        // The premise, stated rather than assumed: the ledger really is empty
        // while the lock is really held. If `lock` ever stopped creating the
        // tables this test would be exercising nothing.
        assert!(
            matches!(pbps_mssql::state::latest(&mut conn).await, Ok(None)),
            "the ledger should exist and be empty"
        );
        assert!(
            pbps_mssql::state::lock_holder(&mut conn)
                .await
                .unwrap()
                .is_some()
        );
    });

    let o = Command::new(BIN)
        .arg("--project")
        .arg(&d.dir)
        .args(["status", "--format", "json"])
        .env(&var, &connection)
        .output()
        .unwrap();

    let human = Command::new(BIN)
        .arg("--project")
        .arg(&d.dir)
        .args(["status"])
        .env(&var, &connection)
        .output()
        .unwrap();

    rt.block_on(async {
        let mut conn = connect_live(&connection).await.unwrap();
        let _ = pbps_mssql::state::unlock(&mut conn).await;
        let _ = conn
            .execute("DROP TABLE dbo.__pbps_state; DROP TABLE dbo.__pbps_lock;")
            .await;
    });

    let v: serde_json::Value = serde_json::from_str(&stdout(&o))
        .unwrap_or_else(|e| panic!("stdout was not JSON ({e}): {}", stdout(&o)));
    // Still uninitialized — that half was never wrong.
    assert_eq!(v["data"][0]["state"], "uninitialized", "{v}");
    assert!(
        v["data"][0]["locked_by"]
            .as_str()
            .is_some_and(|s| s.contains("the-interrupted-bootstrap")),
        "the lock is missing from the row: {v}"
    );
    assert!(
        v["findings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["id"] == "state.locked"),
        "a consumer keying off findings alone is told nothing: {v}"
    );
    // And the human view, which is where an operator actually reads it.
    assert!(
        stdout(&human).contains("locked by the-interrupted-bootstrap"),
        "{}",
        stdout(&human)
    );
}

/// The other half-present ledger: `dbo.__pbps_state` dropped by hand while
/// `dbo.__pbps_lock` survives with a live row.
///
/// The round-27 fix read the lock only when the ledger was *empty*, on the
/// reasoning that nothing can take a lock without `ensure_tables` creating the
/// state table first. True of every path the tool controls, and beside the
/// point: a hand-dropped state table leaves the lock behind, the next apply
/// recreates the table and then fails to take that lock, and `status` was
/// hiding the one line that explains the failure.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn status_reports_a_lock_that_outlived_its_state_table() {
    let Ok(connection) = std::env::var("PBPS_TEST_DB") else {
        panic!("PBPS_TEST_DB is not set");
    };
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();

    let d = Demo::new("statuslockorphan");
    d.table(ONE_COLUMN);
    d.commit();
    let var = format!("PBPS_STATUS_ORPHAN_{}", std::process::id());
    std::fs::write(
        d.dir.join("pbps.yml"),
        format!("dialect: mssql\nenvironments:\n  test:\n    url_env: {var}\n"),
    )
    .unwrap();

    rt.block_on(async {
        let mut conn = connect_live(&connection).await.unwrap();
        let _ = conn
            .execute(
                "IF OBJECT_ID(N'dbo.__pbps_state', N'U') IS NOT NULL DROP TABLE dbo.__pbps_state;",
            )
            .await;
        let _ = conn
            .execute(
                "IF OBJECT_ID(N'dbo.__pbps_lock', N'U') IS NOT NULL DROP TABLE dbo.__pbps_lock;",
            )
            .await;
        pbps_mssql::state::lock(&mut conn, "the-orphaned-apply")
            .await
            .expect("take the lock");
        // The state table goes, the lock stays. Stated rather than assumed:
        // `latest` must now answer `NotInitialized`, which is the branch that
        // used to return without looking.
        conn.execute("DROP TABLE dbo.__pbps_state;")
            .await
            .expect("drop the state table");
        assert!(
            matches!(
                pbps_mssql::state::latest(&mut conn).await,
                Err(pbps_db::LedgerError::NotInitialized)
            ),
            "the premise: the state table is gone"
        );
        assert!(
            pbps_mssql::state::lock_holder(&mut conn)
                .await
                .unwrap()
                .is_some(),
            "the premise: the lock survived"
        );
    });

    let o = Command::new(BIN)
        .arg("--project")
        .arg(&d.dir)
        .args(["status", "--format", "json"])
        .env(&var, &connection)
        .output()
        .unwrap();

    rt.block_on(async {
        let mut conn = connect_live(&connection).await.unwrap();
        // Also the negative case for `unlock`, which guarded on the *state*
        // table and so could not release a lock that outlived it.
        assert!(
            pbps_mssql::state::unlock(&mut conn).await.unwrap(),
            "unlock must release a lock whose state table is gone"
        );
        let _ = conn.execute("DROP TABLE dbo.__pbps_lock;").await;
    });

    let v: serde_json::Value = serde_json::from_str(&stdout(&o))
        .unwrap_or_else(|e| panic!("stdout was not JSON ({e}): {}", stdout(&o)));
    assert_eq!(v["data"][0]["state"], "uninitialized", "{v}");
    assert!(
        v["data"][0]["locked_by"]
            .as_str()
            .is_some_and(|s| s.contains("the-orphaned-apply")),
        "the surviving lock is missing from the row: {v}"
    );
    assert!(
        v["findings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["id"] == "state.locked"),
        "{v}"
    );
}

/// And the ordinary first run, which must stay quiet: a database pbps has
/// never touched has no lock table, and reading it has to answer "no lock"
/// rather than "I could not look". `lock_unknown` on every fresh environment
/// would be a warning about the commonest case there is.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn status_says_nothing_about_a_lock_on_a_database_with_no_ledger() {
    let Ok(connection) = std::env::var("PBPS_TEST_DB") else {
        panic!("PBPS_TEST_DB is not set");
    };
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();

    let d = Demo::new("statusnoledger");
    d.table(ONE_COLUMN);
    d.commit();
    let var = format!("PBPS_STATUS_FRESH_{}", std::process::id());
    std::fs::write(
        d.dir.join("pbps.yml"),
        format!("dialect: mssql\nenvironments:\n  test:\n    url_env: {var}\n"),
    )
    .unwrap();

    rt.block_on(async {
        let mut conn = connect_live(&connection).await.unwrap();
        let _ = conn
            .execute(
                "IF OBJECT_ID(N'dbo.__pbps_state', N'U') IS NOT NULL DROP TABLE dbo.__pbps_state;",
            )
            .await;
        let _ = conn
            .execute(
                "IF OBJECT_ID(N'dbo.__pbps_lock', N'U') IS NOT NULL DROP TABLE dbo.__pbps_lock;",
            )
            .await;
    });

    let o = Command::new(BIN)
        .arg("--project")
        .arg(&d.dir)
        .args(["status", "--format", "json"])
        .env(&var, &connection)
        .output()
        .unwrap();

    let v: serde_json::Value = serde_json::from_str(&stdout(&o))
        .unwrap_or_else(|e| panic!("stdout was not JSON ({e}): {}", stdout(&o)));
    assert_eq!(v["data"][0]["state"], "uninitialized", "{v}");
    assert!(v["data"][0]["locked_by"].is_null(), "{v}");
    assert!(
        v["data"][0]["lock_unknown"].is_null(),
        "a missing lock table is not an unreadable one: {v}"
    );
}

/// One difference the differ cannot phrase must not delete the ones it can.
/// `pbps_diff::diff` accumulates every change it can express and only then
/// returns `Err(errs)`, so `verify` — which reports rather than approves — was
/// throwing that work away: the count, the human report and the `on_drift`
/// hook's payload all lost the expressible drift beside an altered `IDENTITY`.
///
/// Live, because only a real engine produces an `IDENTITY` no `ALTER` can
/// change.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn verify_keeps_the_expressible_drift_beside_an_unexpressible_one() {
    let Ok(server) = std::env::var("PBPS_TEST_DB") else {
        panic!("PBPS_TEST_DB is not set");
    };
    let own = OwnDatabase::new(&server, "verifyboth");
    let connection = own.connection().to_owned();

    let d = Demo::new("verifyboth");
    d.table("table: dbo.both_drift\ncolumns:\n  id: {type: bigint, nullable: false, identity: [1, 1]}\n");
    d.commit();
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();

    on_server(
        &connection,
        "IF OBJECT_ID(N'dbo.both_drift', N'U') IS NOT NULL DROP TABLE dbo.both_drift; \
         CREATE TABLE dbo.both_drift (id bigint IDENTITY(1,1) NOT NULL);",
    );
    assert_eq!(
        code(&d.run(&["snapshot", "--db", &connection, "--force"])),
        0
    );
    // Two differences at once: the IDENTITY is gone (no `Change` exists for
    // that) and a column has been added by hand (one does).
    on_server(
        &connection,
        "DROP TABLE dbo.both_drift; \
         CREATE TABLE dbo.both_drift (id bigint NOT NULL, note nvarchar(50) NULL);",
    );

    let o = d.run(&["verify", "--db", &connection, "--format", "json"]);
    let v: serde_json::Value = serde_json::from_str(&stdout(&o))
        .unwrap_or_else(|e| panic!("stdout was not JSON ({e}): {}", stdout(&o)));
    assert_eq!(code(&o), FINDING, "{v}");
    assert_eq!(
        v["data"]["unexpressible"].as_array().map(Vec::len),
        Some(1),
        "{v}"
    );
    // The half that used to vanish. It is what the `on_drift` hook receives,
    // so a missing entry here is an alert that understates the damage.
    assert_eq!(
        v["data"]["changes"]["changes"].as_array().map(Vec::len),
        Some(1),
        "the expressible drift was dropped: {v}"
    );
    let summary = v["findings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["id"] == "state.drift")
        .unwrap_or_else(|| panic!("no drift summary: {v}"));
    assert!(
        summary["message"]
            .as_str()
            .is_some_and(|m| m.contains("2 difference")),
        "both halves have to be counted: {summary}"
    );
}

// ---- Twenty-ninth review round ----

/// The same half-present ledger, at the two commands the round-28 fix did not
/// sweep. `dbo.__pbps_state` dropped by hand while `dbo.__pbps_lock` and its row
/// survive: `doctor` reported only "uninitialized" and could exit 0, and
/// `explain` labelled the target uninitialized and went on printing the
/// approval command — with an apply in fact running.
///
/// Both used to ask about initialization before the lock, deliberately, because
/// `lock_holder` selected from a table a never-initialized database does not
/// have. Round 28 removed that reason and updated only `status`.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn doctor_and_explain_see_a_lock_that_outlived_its_state_table() {
    let Ok(connection) = std::env::var("PBPS_TEST_DB") else {
        panic!("PBPS_TEST_DB is not set");
    };
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();

    let d = Demo::new("orphanlock");
    d.table(ONE_COLUMN);
    d.commit();
    let var = format!("PBPS_ORPHAN_LOCK_{}", std::process::id());
    std::fs::write(
        d.dir.join("pbps.yml"),
        format!("dialect: mssql\nenvironments:\n  test:\n    url_env: {var}\n"),
    )
    .unwrap();

    rt.block_on(async {
        let mut conn = connect_live(&connection).await.unwrap();
        let _ = conn
            .execute(
                "IF OBJECT_ID(N'dbo.__pbps_state', N'U') IS NOT NULL DROP TABLE dbo.__pbps_state;",
            )
            .await;
        let _ = conn
            .execute(
                "IF OBJECT_ID(N'dbo.__pbps_lock', N'U') IS NOT NULL DROP TABLE dbo.__pbps_lock;",
            )
            .await;
        pbps_mssql::state::lock(&mut conn, "the-orphaned-apply")
            .await
            .expect("take the lock");
        conn.execute("DROP TABLE dbo.__pbps_state;")
            .await
            .expect("drop the state table");
    });

    let run = |args: &[&str]| {
        Command::new(BIN)
            .arg("--project")
            .arg(&d.dir)
            .args(args)
            .env(&var, &connection)
            .output()
            .unwrap()
    };
    let doctor = run(&["doctor", "--format", "json"]);
    let plan = write_plan(&d, "orphan.json", "transactional");
    let explain_human = run(&["explain", "--plan", plan.to_str().unwrap(), "--env", "test"]);

    rt.block_on(async {
        let mut conn = connect_live(&connection).await.unwrap();
        let _ = pbps_mssql::state::unlock(&mut conn).await;
        let _ = conn.execute("DROP TABLE dbo.__pbps_lock;").await;
    });

    let v: serde_json::Value = serde_json::from_str(&stdout(&doctor))
        .unwrap_or_else(|e| panic!("stdout was not JSON ({e}): {}", stdout(&doctor)));
    assert_eq!(v["data"]["environments"][0]["state"], "locked", "{v}");
    assert!(
        v["findings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["id"] == "state.locked"),
        "{v}"
    );
    // An error, not a warning: while the lock is held an apply is refused, so a
    // readiness check that passed would answer a different question.
    assert_eq!(code(&doctor), FINDING, "{v}");

    // `explain` always exits 0 — it is the reviewer's report, not a gate — but
    // it must say the environment is changing rather than print an approval
    // command as though it were idle.
    assert_eq!(code(&explain_human), 0, "{}", stderr(&explain_human));
    let out = stdout(&explain_human);
    assert!(
        out.contains("the-orphaned-apply"),
        "the surviving lock is missing from the report:\n{out}"
    );
}

// ---- Thirtieth review round ----

/// A connection failure is still one JSON envelope, before any artifact exists.
#[test]
fn a_connected_plan_reports_connection_failure_as_json() {
    let d = Demo::new("plandbjson");
    d.table(ONE_COLUMN);
    d.run(&["plan"]);
    d.commit();
    let o = d.run(&[
        "plan",
        "--db",
        "Server=127.0.0.1,1;Database=nowhere;User Id=u;Password=p",
        "--format",
        "json",
    ]);
    assert_eq!(code(&o), 1, "{}", stderr(&o));
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(v["command"], "plan");
    assert_eq!(v["result"], "unanswerable", "{v}");
    assert_eq!(v["findings"][0]["id"], "plan.failed", "{v}");
}

#[test]
fn an_offline_plan_still_speaks_json() {
    let d = Demo::new("planofflinejson");
    d.table(ONE_COLUMN);
    let o = d.run(&["plan", "--format", "json"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(v["command"], "plan");
    assert_eq!(v["result"], "ok", "{v}");
    assert!(v["data"].get("connected_checks").is_none(), "{v}");
}

/// A file whose name holds a byte that is not valid UTF-8.
///
/// `#[cfg(unix)]` says the *API* can spell the name; it does not say the
/// filesystem will store one. Linux passes the bytes through, so the two tests
/// below are real coverage there and in CI; macOS's APFS validates them and
/// fails the create with `EILSEQ`. Those tests are therefore **`ignore`d on
/// macOS**, where the harness counts and prints them as such, rather than
/// skipped at runtime: a runtime skip that returns `Ok` is a test the harness
/// reports as passing with its assertions never run, and an `eprintln!` from
/// a passing test is captured, so nobody would ever see it.
///
/// Everywhere else the create must succeed. Any error — `ENOSPC`, `EMFILE`, a
/// filesystem nobody expected — fails the test, because a filesystem that
/// cannot produce the input is exactly the thing the `ignore` above is for,
/// and anything else is a broken test environment that must not read as
/// coverage.
#[cfg(unix)]
fn non_utf8_path(dir: &std::path::Path, bytes: &[u8]) -> std::path::PathBuf {
    use std::os::unix::ffi::OsStrExt as _;

    let path = dir.join(std::ffi::OsStr::from_bytes(bytes));
    std::fs::write(&path, b"").unwrap_or_else(|e| {
        panic!(
            "cannot create a non-UTF-8 filename at {} ({e}); if this filesystem cannot hold \
             one, the test belongs behind a cfg `ignore`, not a runtime skip",
            dir.display()
        )
    });
    path
}

/// On Unix a filename is bytes, and `Path::display()` substitutes U+FFFD for
/// the ones that are not UTF-8. That character is not in `shell_arg`'s bare set
/// and is not one of its refusals either, so a lossy path came back neatly
/// double-quoted — naming a *different* file, usually one that does not exist.
/// `explain` had read the real plan and would then advertise a command that
/// cannot open it.
///
/// Unix-only because no other platform can produce the input.
#[cfg(unix)]
#[cfg_attr(
    target_os = "macos",
    ignore = "APFS refuses a filename that is not valid UTF-8 (EILSEQ); the input cannot exist here"
)]
#[test]
fn a_plan_path_that_is_not_utf8_becomes_the_placeholder() {
    let d = Demo::new("lossypath");
    d.table(ONE_COLUMN);
    // An *applyable* plan: `explain` prints no approval command for a preview,
    // by design, so a preview would pass this test without exercising anything.
    let src = write_plan(&d, "src.json", "transactional");
    // 0xFF is not valid UTF-8 in any position.
    let lossy = non_utf8_path(&d.dir, b"plan-\xff-.json");
    std::fs::copy(&src, &lossy).unwrap();

    let o = Command::new(BIN)
        .arg("--project")
        .arg(&d.dir)
        .arg("explain")
        .arg("--plan")
        .arg(&lossy)
        .output()
        .unwrap();
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let out = stdout(&o);

    // It read the real file, which is the premise: the report is about this
    // plan, and only the *command* it advertises was wrong.
    assert!(
        out.contains("prod as queried (entry #1)"),
        "the plan itself was not read:\n{out}"
    );
    let line = out
        .lines()
        .find(|l| l.trim_start().starts_with("pbps apply"))
        .unwrap_or_else(|| panic!("no approval command in:\n{out}"));
    assert!(
        line.contains("\"<plan path>\""),
        "a path that cannot be spelled must not be advertised: {line}"
    );
    // And the literal is still shown, on a line of its own, so the reader can
    // see what was read even though it cannot be pasted.
    assert!(out.contains("\"<plan path>\" is:"), "{out}");
}

// ---- Thirty-first review round ----

/// The other place round 30's lossy path went, and the worse one: serde's
/// `Path` impl **fails** on a path that is not UTF-8, so a `PathBuf` in
/// `Location.file` made that failure the whole envelope's. `explain --plan
/// <non-UTF-8> --format json` on an unreadable plan printed nothing at all and
/// exited 1 with `error: path contains invalid UTF-8 characters` — the
/// one-envelope contract broken by the envelope itself.
///
/// `Location.file` is a `String` now, built with `to_str`, and the location is
/// dropped when the path cannot be spelled. Dropping the pointer keeps the
/// finding; a lossy pointer would name a different file.
#[cfg(unix)]
#[cfg_attr(
    target_os = "macos",
    ignore = "APFS refuses a filename that is not valid UTF-8 (EILSEQ); the input cannot exist here"
)]
#[test]
fn an_unreadable_plan_at_a_non_utf8_path_still_produces_an_envelope() {
    let d = Demo::new("lossyenvelope");
    d.table(ONE_COLUMN);
    let bad = non_utf8_path(&d.dir, b"bad-\xff-.json");
    std::fs::write(&bad, "{ not json").unwrap();

    let o = Command::new(BIN)
        .arg("--project")
        .arg(&d.dir)
        .arg("explain")
        .arg("--plan")
        .arg(&bad)
        .args(["--format", "json"])
        .output()
        .unwrap();

    assert_eq!(code(&o), 1, "{}", stderr(&o));
    let v: serde_json::Value = serde_json::from_str(&stdout(&o))
        .unwrap_or_else(|e| panic!("stdout was not JSON ({e}): {:?}", stdout(&o)));
    assert_eq!(v["command"], "explain");
    assert_eq!(v["result"], "unanswerable", "{v}");
    assert_eq!(v["findings"][0]["id"], "plan.unreadable", "{v}");
    // No location rather than a lossy one: a consumer keying off
    // `location.file` would open the wrong file, or none.
    assert!(v["findings"][0]["location"].is_null(), "{v}");

    // The negative case in the same shape: an ordinary path still carries its
    // location, so the fix did not simply stop reporting them.
    let ok = d.dir.join("also-bad.json");
    std::fs::write(&ok, "{ not json").unwrap();
    let o = d.run(&[
        "explain",
        "--plan",
        ok.to_str().unwrap(),
        "--format",
        "json",
    ]);
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(v["findings"][0]["id"], "plan.unreadable", "{v}");
    assert!(
        v["findings"][0]["location"]["file"]
            .as_str()
            .is_some_and(|f| f.ends_with("also-bad.json")),
        "{v}"
    );
}

// ---- Thirty-third review round ----

#[cfg(unix)]
#[test]
fn an_unusable_dev_mapping_refuses_rehearsal_and_removes_only_its_container() {
    dev587::runtime_refusals(true);
}

#[cfg(unix)]
#[test]
fn a_dead_dev_engine_reports_its_cause_without_secrets_and_removes_only_its_container() {
    dev587::runtime_refusals(false);
}

/// `plan --dev docker://<image>` end to end, which is the one path through
/// `dev.rs` that had **no automated coverage at all** — every other `--dev`
/// test passes a connection string, so `Container::start` was never run.
///
/// That is how it shipped removing the container it had just returned. It built
/// the cleanup guard twice, the second binding shadowing the first, and a
/// shadowed binding is not dropped early: it lives to the end of the function,
/// so the first guard's `Drop` ran `docker rm -f` on the container handed to the
/// caller. Every `plan --dev docker://...` run then failed with "cannot reach
/// the dev database: connection refused", from the day the feature was written.
///
/// Opt-in through `PBPS_TEST_DEV_IMAGE` because it starts a second SQL Server:
/// `scripts/live-tests.sh` sets it, CI's live job deliberately does not.
#[test]
#[ignore = "needs docker and a SQL Server image; set PBPS_TEST_DEV_IMAGE (see scripts/live-tests.sh)"]
fn a_dev_container_outlives_the_call_that_started_it() {
    // Skipped, not panicked, when the variable is absent — unlike every other
    // test in this file, which panics on a missing `PBPS_TEST_DB`. The
    // difference is that CI sets `PBPS_TEST_DB` always, so its absence is a
    // broken setup worth shouting about, while `PBPS_TEST_DEV_IMAGE` is opt-in
    // and CI deliberately leaves it unset. Copying the panic here turned "this
    // test is not enabled" into a red `live` job.
    let Ok(image) = std::env::var("PBPS_TEST_DEV_IMAGE") else {
        eprintln!("skipped: PBPS_TEST_DEV_IMAGE is not set (see scripts/live-tests.sh)");
        return;
    };

    let d = Demo::new("devdocker");
    // A check constraint the engine stores in its own spelling, so a rehearsal
    // that really talked to a server has something to report. Reaching that
    // finding at all proves the container was still there to be talked to.
    d.table(concat!(
        "table: dbo.t\n",
        "columns:\n",
        "  id: {type: bigint, nullable: false}\n",
        "checks:\n",
        "  ck_pos: \"id > 0\"\n"
    ));

    let o = d.run(&[
        "plan",
        "--dev",
        &format!("docker://{image}"),
        "--format",
        "json",
    ]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let v: serde_json::Value = serde_json::from_str(&stdout(&o))
        .unwrap_or_else(|e| panic!("stdout was not JSON ({e}): {}", stdout(&o)));
    let ids: Vec<&str> = v["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|f| f["id"].as_str())
        .collect();
    // Not `rehearsal.unavailable`, which is what a removed container produces.
    assert!(
        ids.contains(&"rehearsal.spelling"),
        "the rehearsal did not reach a live engine: {v}"
    );
}

// ---- Reference data, ADR-0004 ----

const LOOKUP: &str = "table: dbo.t
columns:
  code: {type: varchar(20), nullable: false}
  label: {type: nvarchar(50), nullable: false}
primary_key: [code]
data:
  mode: exact
  rows:
    new: {label: New}
";

/// The whole offline half in one run: a declaration with a `data:` block
/// reaches plan.sql as DML, in the right place relative to the CREATE.
#[test]
fn declared_rows_reach_the_plan_as_dml() {
    let d = Demo::new("dataplan");
    d.table(LOOKUP);

    let sql_path = d.dir.join("plan.sql");
    let o = d.run(&["plan", "--sql", sql_path.to_str().unwrap()]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));

    let sql = std::fs::read_to_string(&sql_path).unwrap();
    let create = sql.find("CREATE TABLE").expect(&sql);
    let insert = sql.find("INSERT INTO").expect(&sql);
    assert!(
        create < insert,
        "rows must go in after the table exists:\n{sql}"
    );
    assert!(
        sql.contains("([code], [label]) VALUES (N'new', N'New')"),
        "{sql}"
    );

    // And the summary names the row, so a reviewer with no connection can see
    // what is being written.
    let out = stdout(&o);
    assert!(out.contains("row new"), "{out}");
}

/// Removing a row from an `exact` declaration deletes it — and the plan says
/// so behind the `data-delete` gate rather than in the SQL alone.
#[test]
fn removing_a_row_from_an_exact_table_is_gated() {
    let d = Demo::new("datadelete");
    d.table(LOOKUP);
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();

    d.table(&LOOKUP.replace("    new: {label: New}\n", ""));
    let o = d.run(&["plan"]);
    let out = stdout(&o);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    assert!(out.contains("row new"), "{out}");
    assert!(out.contains("data-delete"), "the gate must be named: {out}");
}

/// The negative case, and the promise `ensure` makes: pbps never removes what
/// it did not declare in a table the application also writes to.
#[test]
fn removing_a_row_from_an_ensure_table_deletes_nothing() {
    let d = Demo::new("dataensure");
    let ensure = LOOKUP.replace("mode: exact", "mode: ensure");
    d.table(&ensure);
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();

    d.table(&ensure.replace("    new: {label: New}\n", ""));
    let o = d.run(&["plan"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    assert!(!stdout(&o).contains("row new"), "{}", stdout(&o));

    // The positive control, without which this test would also pass if
    // `ensure` mode planned nothing at all: adding a row still works.
    d.table(&ensure.replace(
        "    new: {label: New}\n",
        "    new: {label: New}\n    later: {label: Later}\n",
    ));
    let o = d.run(&["plan"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    assert!(stdout(&o).contains("row later"), "{}", stdout(&o));
}

/// `validate` reports the model's own rules against the file, so the user sees
/// the declaration rather than a constraint violation halfway through an apply.
#[test]
fn a_data_block_without_a_primary_key_fails_validate() {
    let d = Demo::new("datanokey");
    d.table(&LOOKUP.replace("primary_key: [code]\n", ""));
    let o = d.run(&["validate"]);
    assert_eq!(code(&o), FINDING, "{}", stdout(&o));
    let text = format!("{}{}", stdout(&o), stderr(&o));
    assert!(text.contains("primary key"), "{text}");
}

/// A warning, never a refusal: the tool says a thousand rows does not look like
/// reference data, and leaves the judgement with the project.
#[test]
fn an_oversized_data_block_warns_but_still_plans() {
    let d = Demo::new("datalarge");
    std::fs::write(d.dir.join("pbps.yml"), "dialect: mssql\nmax_data_rows: 2\n").unwrap();
    let rows: String = (0..3)
        .map(|i| format!("    r{i}: {{label: R{i}}}\n"))
        .collect();
    d.table(&format!(
        "table: dbo.t\ncolumns:\n  code: {{type: varchar(20), nullable: false}}\n  label: {{type: nvarchar(50), nullable: false}}\nprimary_key: [code]\ndata:\n  mode: exact\n  rows:\n{rows}"
    ));

    let o = d.run(&["validate", "--format", "json"]);
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    // The `data.max-rows` policy rule, with `max_data_rows` as its default
    // parameter (ADR-0008).
    let warning = v["findings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["id"] == "data.max-rows")
        .expect("the row-count warning remains alongside dialect notes");
    assert_eq!(warning["severity"], "warning", "{v}");
    // A warning is not a finding the pipeline must act on.
    assert_eq!(code(&o), 0, "{}", stdout(&o));
    assert_eq!(code(&d.run(&["plan"])), 0);
}

/// A table this revision renames is read, scoped and measured under the name
/// the database still has. With the declared scope keyed by the new name the
/// read found no table, and an `ensure` -> `exact` switch in the same
/// revision planned none of its deletes: the rogue row survived an apply
/// that reported success.
#[test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
fn a_renamed_data_table_is_planned_against_the_rows_it_still_holds() {
    let Ok(server) = std::env::var("PBPS_TEST_DB") else {
        panic!("PBPS_TEST_DB is not set");
    };
    let own = OwnDatabase::new(&server, "renamedata");
    let name = own.name().to_owned();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let sql = |sql: &str| {
        rt.block_on(async {
            let mut c = connect_live(&server).await.expect("connect");
            c.execute(&format!("USE [{name}]; {sql}")).await.expect(sql);
        })
    };
    let connection = own.connection().to_owned();

    let d = Demo::new("renamedata-live");
    d.table(
        "table: dbo.t\ncolumns:\n  code: {type: varchar(20), nullable: false}\nprimary_key: {name: pk_t, columns: [code]}\ndata:\n  mode: ensure\n  rows:\n    new: {}\n",
    );
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();
    let o = d.run(&["bootstrap", "--db", &connection]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    // Under `ensure` the application's own row is invisible, by design.
    sql("INSERT INTO dbo.t (code) VALUES ('rogue');");
    let o = d.run(&["verify", "--db", &connection]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));

    // One revision: the table is renamed and its block becomes `exact`.
    std::fs::remove_file(d.dir.join("schema/dbo.t.yml")).unwrap();
    std::fs::write(
        d.dir.join("schema/dbo.t2.yml"),
        "table: dbo.t2\ncolumns:\n  code: {type: varchar(20), nullable: false}\nprimary_key: {name: pk_t, columns: [code]}\ndata:\n  mode: exact\n  rows:\n    new: {}\n",
    )
    .unwrap();
    let o = d.run(&["rename-table", "dbo.t", "dbo.t2"]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();
    let plan = d.dir.join("plan.json");
    let o = d.run(&["plan", "--db", &connection, "--out", plan.to_str().unwrap()]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let out = stdout(&o);
    assert!(
        out.contains("row rogue"),
        "the rogue row is read under the old name: {out}"
    );
    assert!(out.contains("data-delete"), "{out}");
    let o = d.run(&[
        "apply",
        "--db",
        &connection,
        "--plan",
        plan.to_str().unwrap(),
        "--checksum",
        &plan_checksum(&plan),
        "--allow",
        "rename,data-delete",
    ]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let o = d.run(&["verify", "--db", &connection]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    let o = d.run(&["plan", "--db", &connection]);
    assert!(stdout(&o).contains("No changes"), "{}", stdout(&o));
}

/// One revision that renames a table **and** drops a column of it, applied.
///
/// The engine is the honest witness here, because the bug produced a statement
/// it rejects rather than a wrong result: `order_key` runs the `sp_rename`
/// first, so a `DropColumn` carrying the pre-rename table emitted
/// `ALTER TABLE [dbo].[customers] DROP COLUMN [doomed]` against a table that
/// was already `dbo.clients`, and `apply` died on `Invalid object name`. The
/// whole transaction rolled back — loud, not silent — but a valid, reviewed
/// plan was refused, and nothing in `plan.sql` looked wrong to a reviewer
/// reading it before the rename registered.
///
/// A unit test pins the name the change carries; only this pins that the
/// statements it produces run in the order the plan puts them in.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn a_rename_and_a_column_drop_in_one_revision_apply_together() {
    let Ok(server) = std::env::var("PBPS_TEST_DB") else {
        panic!("PBPS_TEST_DB is not set");
    };
    let own = OwnDatabase::new(&server, "renamedrop");
    let connection = own.connection().to_owned();

    let d = Demo::new("renamedrop-live");
    std::fs::write(
        d.dir.join("schema/dbo.customers.yml"),
        "table: dbo.customers\ncolumns:\n  id: {type: int, nullable: false}\n  \
         doomed: {type: int}\nprimary_key: {name: pk_customers, columns: [id]}\n",
    )
    .unwrap();
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();
    let o = d.run(&["bootstrap", "--db", &connection]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));

    // The revision: the table gains a new name and loses a column, in one plan.
    //
    // The rename rides on the declaration's `renamed_from` rather than on
    // `pbps rename-table`, because every intent command resolves identity in
    // full before it writes: `rename-table` on its own is refused for the
    // column that has just disappeared, and `drop` on its own for the table.
    // The annotation reaches the same resolve as the drop intent, which is the
    // only way to get both changes into one plan — the shape this bug lived in.
    std::fs::remove_file(d.dir.join("schema/dbo.customers.yml")).unwrap();
    std::fs::write(
        d.dir.join("schema/dbo.clients.yml"),
        "table: dbo.clients\nrenamed_from: dbo.customers\ncolumns:\n  \
         id: {type: int, nullable: false}\nprimary_key: {name: pk_customers, \
         columns: [id]}\n",
    )
    .unwrap();
    // Spelled with the table's *new* name: identity resolution runs the table
    // rename first, so by the time the column is looked for the ids already
    // carry `dbo.clients` — which is the same reason the emitted drop has to
    // name it that way.
    let o = d.run(&["drop", "dbo.clients.doomed", "--reason", "no longer used"]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    // The ids file now carries the rename, so the annotation has done its work
    // and `fmt` strips it. Left in place it is only a warning, but the
    // declarations a reviewer reads should be the canonical ones.
    let o = d.run(&["fmt"]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();

    let plan = d.dir.join("plan.json");
    let o = d.run(&["plan", "--db", &connection, "--out", plan.to_str().unwrap()]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));

    let o = d.run(&[
        "apply",
        "--db",
        &connection,
        "--plan",
        plan.to_str().unwrap(),
        "--checksum",
        &plan_checksum(&plan),
        "--allow",
        "rename,destructive",
    ]);
    assert_eq!(
        code(&o),
        0,
        "the rename and the drop must apply together: {}{}",
        stdout(&o),
        stderr(&o)
    );

    // The database really is in the declared shape, not merely un-errored.
    let o = d.run(&["verify", "--db", &connection]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    let o = d.run(&["plan", "--db", &connection]);
    assert!(stdout(&o).contains("No changes"), "{}", stdout(&o));
}

/// Two revisions deployed at once, where the second reuses the name the first
/// gave up: `note` dropped, then `label` renamed into `note` (issue #398).
///
/// Two things only this can witness, and both of them broke. The engine
/// refused `sp_rename` while the doomed column still held the name
/// (`Msg 15335`), because `order_key` ran the rename first; and once the
/// ordering was fixed, the closing `refuse_unplanned_movement` compared the
/// dropped `note` with the renamed one and reported a type it could not
/// excuse — a valid plan refused at its own checkpoint, after the engine had
/// already performed it.
///
/// The two columns are given **different types** on purpose. Identical ones
/// make the second half pass for the wrong reason: there is nothing for the
/// comparison to disagree about.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn a_drop_and_a_later_rename_that_reuses_its_name_apply_together() {
    let Ok(server) = std::env::var("PBPS_TEST_DB") else {
        panic!("PBPS_TEST_DB is not set");
    };
    let own = OwnDatabase::new(&server, "reusedname398");
    let connection = own.connection().to_owned();

    let d = Demo::new("reusedname398-live");
    let declare = |columns: &str| {
        std::fs::write(
            d.dir.join("schema/dbo.s.yml"),
            format!(
                "table: dbo.s\ncolumns:\n  code: {{type: varchar(20), nullable: false}}\n{columns}\
                 primary_key: {{name: pk_s, columns: [code]}}\n"
            ),
        )
        .unwrap();
    };

    // v1, and the only revision this database ever gets deployed.
    declare("  label: {type: nvarchar(50)}\n  note: {type: int}\n");
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();
    let o = d.run(&["bootstrap", "--db", &connection]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));

    // v2: `note` goes. Committed, never deployed.
    declare("  label: {type: nvarchar(50)}\n");
    let o = d.run(&["drop", "dbo.s.note", "--reason", "no longer used"]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();

    // v3: `label` takes the name `note` just vacated.
    declare("  note: {type: nvarchar(50)}\n");
    let o = d.run(&["rename", "dbo.s.label", "note"]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();

    // The database is still at v1, so this one plan carries both revisions.
    let plan = d.dir.join("plan.json");
    let o = d.run(&["plan", "--db", &connection, "--out", plan.to_str().unwrap()]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let out = stdout(&o);
    let drop_at = out
        .find("drop column note")
        .unwrap_or_else(|| panic!("{out}"));
    let rename_at = out
        .find("rename column label -> note")
        .unwrap_or_else(|| panic!("{out}"));
    assert!(drop_at < rename_at, "the drop frees the name first: {out}");

    let o = d.run(&[
        "apply",
        "--db",
        &connection,
        "--plan",
        plan.to_str().unwrap(),
        "--checksum",
        &plan_checksum(&plan),
        "--allow",
        "rename,destructive",
    ]);
    assert_eq!(
        code(&o),
        0,
        "the drop and the rename must apply together: {}{}",
        stdout(&o),
        stderr(&o)
    );

    // The database really is in the declared shape, not merely un-errored.
    let o = d.run(&["verify", "--db", &connection]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    let o = d.run(&["plan", "--db", &connection]);
    assert!(stdout(&o).contains("No changes"), "{}", stdout(&o));
}

/// One revision that renames a table **and** one of its columns, applied.
///
/// The engine is the honest witness for the same reason as the case above:
/// the bug produced a statement it rejects, not a wrong result. `sp_rename`
/// on a column names the table, and a `RenameColumn` always carries the
/// post-rename table because `resolve_columns` iterates the declared schema.
/// Sharing an ordering class with `RenameTable` — whose `subject()` is the
/// **old** name — left the alphabet to separate them, and
/// `"dbo.clients" < "dbo.customers"` put the column first:
/// `sp_rename 'dbo.clients.old', 'new', 'COLUMN'` against a table still
/// called `dbo.customers`.
///
/// Measured with the fix reverted, the engine answers `Either the parameter
/// @objname is ambiguous or the claimed @objtype (COLUMN) is wrong` (15248) —
/// not an `Invalid object name`, because `sp_rename` resolves the whole
/// three-part name itself. Worth writing down: the message names the
/// *objtype* and reads like a bad call, so nothing in it points at ordering.
///
/// The names here are chosen for that: the table's new name sorts before its
/// old one, which is the direction no existing test covered.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn a_table_and_one_of_its_columns_renamed_in_one_revision_apply_together() {
    let Ok(server) = std::env::var("PBPS_TEST_DB") else {
        panic!("PBPS_TEST_DB is not set");
    };
    let own = OwnDatabase::new(&server, "renamepair");
    let connection = own.connection().to_owned();

    let d = Demo::new("renamepair-live");
    std::fs::write(
        d.dir.join("schema/dbo.customers.yml"),
        "table: dbo.customers\ncolumns:\n  id: {type: int, nullable: false}\n  \
         old: {type: int}\nprimary_key: {name: pk_customers, columns: [id]}\n",
    )
    .unwrap();
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();
    let o = d.run(&["bootstrap", "--db", &connection]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));

    // Both renames are declaration annotations, so one resolve sees both and
    // the plan carries them together.
    std::fs::remove_file(d.dir.join("schema/dbo.customers.yml")).unwrap();
    std::fs::write(
        d.dir.join("schema/dbo.clients.yml"),
        "table: dbo.clients\nrenamed_from: dbo.customers\ncolumns:\n  \
         id: {type: int, nullable: false}\n  new: {type: int, renamed_from: old}\n\
         primary_key: {name: pk_customers, columns: [id]}\n",
    )
    .unwrap();
    assert_eq!(code(&d.run(&["plan"])), 0);
    // The ids file carries both renames now, so the annotations are spent.
    let o = d.run(&["fmt"]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    d.commit();

    let plan = d.dir.join("plan.json");
    let o = d.run(&["plan", "--db", &connection, "--out", plan.to_str().unwrap()]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));

    let o = d.run(&[
        "apply",
        "--db",
        &connection,
        "--plan",
        plan.to_str().unwrap(),
        "--checksum",
        &plan_checksum(&plan),
        "--allow",
        "rename",
    ]);
    assert_eq!(
        code(&o),
        0,
        "the column rename must name a table that already exists: {}{}",
        stdout(&o),
        stderr(&o)
    );

    // The database really is in the declared shape, not merely un-errored.
    let o = d.run(&["verify", "--db", &connection]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    let o = d.run(&["plan", "--db", &connection]);
    assert!(stdout(&o).contains("No changes"), "{}", stdout(&o));
}

/// A foreign key and the key it references, added in one revision.
///
/// The engine is the honest witness: the bug produced a statement it refuses,
/// not a wrong result. Both changes are in the addition class and both took
/// `dependency_rank` 0, so `subject()` — the table name — decided, and
/// `"dbo.order_line" < "dbo.product"` put the foreign key first:
/// `ALTER TABLE [dbo].[order_line] ADD CONSTRAINT ... FOREIGN KEY` against a
/// `dbo.product` with no candidate key on `sku` yet.
///
/// Measured with the fix reverted, the engine answers 1776: `There are no
/// primary or candidate keys in the referenced table 'dbo.product' that match
/// the referencing column list in the foreign key 'fk_ol_product'`.
///
/// The names are chosen for that — the *referencing* table sorts first, which
/// is the direction no existing test covered. The drop direction needs the
/// opposite pair and has a test of its own; these names make it safe by
/// accident, which is precisely what a reverted run showed.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn a_foreign_key_is_added_after_the_key_it_references_live() {
    let Ok(server) = std::env::var("PBPS_TEST_DB") else {
        panic!("PBPS_TEST_DB is not set");
    };
    let own = OwnDatabase::new(&server, "fkadd");
    let connection = own.connection().to_owned();

    let d = Demo::new("fkadd-live");
    std::fs::write(d.dir.join("schema/dbo.product.yml"), PRODUCT).unwrap();
    std::fs::write(d.dir.join("schema/dbo.order_line.yml"), ORDER_LINE).unwrap();
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();
    let o = d.run(&["bootstrap", "--db", &connection]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));

    // The revision: the referenced key and the foreign key, together.
    std::fs::write(
        d.dir.join("schema/dbo.product.yml"),
        format!("{PRODUCT}unique:\n  uq_product_sku: [sku]\n"),
    )
    .unwrap();
    std::fs::write(
        d.dir.join("schema/dbo.order_line.yml"),
        format!(
            "{ORDER_LINE}foreign_keys:\n  fk_ol_product:\n    columns: [sku]\n    \
             references: dbo.product(sku)\n"
        ),
    )
    .unwrap();
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();

    let plan = d.dir.join("plan.json");
    let o = d.run(&["plan", "--db", &connection, "--out", plan.to_str().unwrap()]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let o = d.run(&[
        "apply",
        "--db",
        &connection,
        "--plan",
        plan.to_str().unwrap(),
        "--checksum",
        &plan_checksum(&plan),
        "--allow",
        "constraint",
    ]);
    assert_eq!(
        code(&o),
        0,
        "the key must exist before the foreign key names it: {}{}",
        stdout(&o),
        stderr(&o)
    );

    let o = d.run(&["verify", "--db", &connection]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    let o = d.run(&["plan", "--db", &connection]);
    assert!(stdout(&o).contains("No changes"), "{}", stdout(&o));
}

/// The mirror, with the pair the other way round: a foreign key and the key it
/// references, dropped in one revision.
///
/// Here the table holding the *key* sorts first — `"dbo.customer" <
/// "dbo.order_x"` — so the old tiebreaker emitted the `DROP CONSTRAINT` of the
/// unique before the foreign key that pins it. Measured with the fix reverted,
/// the engine answers 3727, `Could not drop constraint`, over 3725: the
/// constraint is being referenced by a foreign key.
///
/// A separate test rather than a second revision of the one above, because the
/// two directions need opposite name orders: with `dbo.order_line` and
/// `dbo.product` the drop happens to come out right, and a reverted run of the
/// combined test passed while the bug was still there.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn a_foreign_key_is_dropped_before_the_key_it_references_live() {
    let Ok(server) = std::env::var("PBPS_TEST_DB") else {
        panic!("PBPS_TEST_DB is not set");
    };
    let own = OwnDatabase::new(&server, "fkdrop");
    let connection = own.connection().to_owned();

    let d = Demo::new("fkdrop-live");
    std::fs::write(
        d.dir.join("schema/dbo.customer.yml"),
        format!("{CUSTOMER}unique:\n  uq_customer_sku: [sku]\n"),
    )
    .unwrap();
    std::fs::write(
        d.dir.join("schema/dbo.order_x.yml"),
        format!(
            "{ORDER_X}foreign_keys:\n  fk_ox_customer:\n    columns: [sku]\n    \
             references: dbo.customer(sku)\n"
        ),
    )
    .unwrap();
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();
    let o = d.run(&["bootstrap", "--db", &connection]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));

    // The revision: both go away together.
    std::fs::write(d.dir.join("schema/dbo.customer.yml"), CUSTOMER).unwrap();
    std::fs::write(d.dir.join("schema/dbo.order_x.yml"), ORDER_X).unwrap();
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();

    let plan = d.dir.join("plan.json");
    let o = d.run(&["plan", "--db", &connection, "--out", plan.to_str().unwrap()]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let o = d.run(&[
        "apply",
        "--db",
        &connection,
        "--plan",
        plan.to_str().unwrap(),
        "--checksum",
        &plan_checksum(&plan),
        "--allow",
        "destructive,constraint",
    ]);
    assert_eq!(
        code(&o),
        0,
        "the foreign key must go before the key it holds down: {}{}",
        stdout(&o),
        stderr(&o)
    );

    let o = d.run(&["verify", "--db", &connection]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    let o = d.run(&["plan", "--db", &connection]);
    assert!(stdout(&o).contains("No changes"), "{}", stdout(&o));
}

/// The referenced table of the add case, without the key the revision adds.
const PRODUCT: &str = "table: dbo.product\ncolumns:\n  id: {type: int, nullable: false}\n  \
                       sku: {type: varchar(20), nullable: false}\nprimary_key: \
                       {name: pk_product, columns: [id]}\n";

/// Its referencing table. The name sorts *before* `dbo.product`, which is what
/// made the old tiebreaker wrong on the add side.
const ORDER_LINE: &str = "table: dbo.order_line\ncolumns:\n  id: {type: int, nullable: false}\n  \
                          sku: {type: varchar(20), nullable: false}\nprimary_key: \
                          {name: pk_order_line, columns: [id]}\n";

/// The referenced table of the drop case. This name sorts *before* its
/// referencing table, which is what makes the drop side come out wrong.
const CUSTOMER: &str = "table: dbo.customer\ncolumns:\n  id: {type: int, nullable: false}\n  \
                        sku: {type: varchar(20), nullable: false}\nprimary_key: \
                        {name: pk_customer, columns: [id]}\n";

/// Its referencing table.
const ORDER_X: &str = "table: dbo.order_x\ncolumns:\n  id: {type: int, nullable: false}\n  \
                       sku: {type: varchar(20), nullable: false}\nprimary_key: \
                       {name: pk_order_x, columns: [id]}\n";

/// A column rename beside the constraints that name it: one statement, and
/// the constraints come out of it intact.
///
/// The engine is the honest witness twice over. The plan used to carry a
/// `SetPrimaryKey` and an index drop-and-add beside the rename, which the
/// engine refuses outright once a foreign key references the key (3727,
/// measured) — and short of that, asks the reviewer for `--allow destructive`
/// on a revision that renames one column. And the reason the restatement is
/// unnecessary is itself an engine fact: `sp_rename` carries the primary key,
/// the unique constraint, the index's key and `INCLUDE` columns and the
/// child's `references_table` for free. Only a live server can say that.
///
/// `verify` after the apply is the assertion that matters: the constraints are
/// there, spelled the new way, without the plan having said a word about them.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn a_rename_leaves_the_constraints_that_name_the_column_alone() {
    let Ok(server) = std::env::var("PBPS_TEST_DB") else {
        panic!("PBPS_TEST_DB is not set");
    };
    let own = OwnDatabase::new(&server, "renamekeep");
    let connection = own.connection().to_owned();

    let d = Demo::new("renamekeep-live");
    std::fs::write(
        d.dir.join("schema/dbo.parent.yml"),
        "table: dbo.parent\ncolumns:\n  id: {type: int, nullable: false}\n  \
         tag: {type: varchar(20), nullable: false}\n  note: {type: varchar(20)}\n\
         primary_key: {name: pk_parent, columns: [id]}\nunique:\n  \
         uq_parent_tag: [tag]\nindexes:\n  ix_parent_tag:\n    columns: [tag]\n    \
         include: [note]\n",
    )
    .unwrap();
    std::fs::write(
        d.dir.join("schema/dbo.child.yml"),
        "table: dbo.child\ncolumns:\n  id: {type: int, nullable: false}\n  \
         pid: {type: int, nullable: false}\nprimary_key: {name: pk_child, columns: [id]}\n\
         foreign_keys:\n  fk_child_parent:\n    columns: [pid]\n    \
         references: dbo.parent(id)\n",
    )
    .unwrap();
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();
    let o = d.run(&["bootstrap", "--db", &connection]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));

    // One revision, two renames: the primary key's column, which a foreign key
    // references, and the column the unique constraint and the index cover.
    std::fs::write(
        d.dir.join("schema/dbo.parent.yml"),
        "table: dbo.parent\ncolumns:\n  parent_id: {type: int, nullable: false, \
         renamed_from: id}\n  label: {type: varchar(20), nullable: false, \
         renamed_from: tag}\n  note: {type: varchar(20)}\n\
         primary_key: {name: pk_parent, columns: [parent_id]}\nunique:\n  \
         uq_parent_tag: [label]\nindexes:\n  ix_parent_tag:\n    columns: [label]\n    \
         include: [note]\n",
    )
    .unwrap();
    std::fs::write(
        d.dir.join("schema/dbo.child.yml"),
        "table: dbo.child\ncolumns:\n  id: {type: int, nullable: false}\n  \
         pid: {type: int, nullable: false}\nprimary_key: {name: pk_child, columns: [id]}\n\
         foreign_keys:\n  fk_child_parent:\n    columns: [pid]\n    \
         references: dbo.parent(parent_id)\n",
    )
    .unwrap();
    // Both renames ride on the declarations rather than on `pbps rename`,
    // because every intent command resolves identity in full before it writes:
    // either rename on its own is refused for the other column that has just
    // disappeared. The annotations reach one resolve together.
    assert_eq!(code(&d.run(&["plan"])), 0);
    // The ids file carries both renames now, so `fmt` strips the spent
    // annotations.
    let o = d.run(&["fmt"]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();

    let plan = d.dir.join("plan.json");
    let o = d.run(&["plan", "--db", &connection, "--out", plan.to_str().unwrap()]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));

    // `--allow rename` alone: a revision that renames two columns must not ask
    // the reviewer to approve anything else. Before the fix this needed
    // `constraint` and `destructive` too.
    let o = d.run(&[
        "apply",
        "--db",
        &connection,
        "--plan",
        plan.to_str().unwrap(),
        "--checksum",
        &plan_checksum(&plan),
        "--allow",
        "rename",
    ]);
    assert_eq!(
        code(&o),
        0,
        "a rename-only revision must need nothing but --allow rename: {}{}",
        stdout(&o),
        stderr(&o)
    );

    // The constraints really did follow the rename: `verify` compares the
    // declarations against what the engine holds.
    let o = d.run(&["verify", "--db", &connection]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    let o = d.run(&["plan", "--db", &connection]);
    assert!(stdout(&o).contains("No changes"), "{}", stdout(&o));
}

/// A column a check constraint names is renamed, and the engine is the witness:
/// with the drop after the rename it answers 15336 and the apply fails.
///
/// The plan is right in every other way — the check is dropped and re-added
/// with the new spelling, because the expression is opaque text this tool
/// never rewrites — and only the order was wrong. Nothing the user could write
/// in the declarations fixed it; the escape was two revisions.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn a_column_a_check_names_is_renamed_after_the_check_is_dropped() {
    let Ok(server) = std::env::var("PBPS_TEST_DB") else {
        panic!("PBPS_TEST_DB is not set");
    };
    let own = OwnDatabase::new(&server, "ckrename");
    let connection = own.connection().to_owned();

    let d = Demo::new("ckrename-live");
    std::fs::write(
        d.dir.join("schema/dbo.t.yml"),
        "table: dbo.t\ncolumns:\n  id: {type: int, nullable: false}\n  \
         old: {type: varchar(20), nullable: false}\nprimary_key: {name: pk_t, columns: [id]}\n\
         checks:\n  ck_t: \"old <> ''\"\n",
    )
    .unwrap();
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();
    let o = d.run(&["bootstrap", "--db", &connection]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));

    std::fs::write(
        d.dir.join("schema/dbo.t.yml"),
        "table: dbo.t\ncolumns:\n  id: {type: int, nullable: false}\n  \
         new: {type: varchar(20), nullable: false, renamed_from: old}\n\
         primary_key: {name: pk_t, columns: [id]}\nchecks:\n  ck_t: \"new <> ''\"\n",
    )
    .unwrap();
    assert_eq!(code(&d.run(&["plan"])), 0);
    let o = d.run(&["fmt"]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();

    let plan = d.dir.join("plan.json");
    let o = d.run(&["plan", "--db", &connection, "--out", plan.to_str().unwrap()]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));

    let o = d.run(&[
        "apply",
        "--db",
        &connection,
        "--plan",
        plan.to_str().unwrap(),
        "--checksum",
        &plan_checksum(&plan),
        "--allow",
        "rename,constraint,destructive",
    ]);
    assert_eq!(
        code(&o),
        0,
        "the check must be dropped before the engine will rename the column: {}{}",
        stdout(&o),
        stderr(&o)
    );

    let o = d.run(&["verify", "--db", &connection]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    let o = d.run(&["plan", "--db", &connection]);
    assert!(stdout(&o).contains("No changes"), "{}", stdout(&o));
}

/// The same for a filtered index, whose predicate names the renamed column.
/// The engine's answer there is 5074, `the index is dependent on column`,
/// with 4922 behind it — a different refusal from a different subsystem, which
/// is why it is worth its own live case rather than a second assertion above.
/// Which of the two a caller sees depends on the caller: the driver reports
/// the first token, `TRY`/`CATCH` the last.
///
/// The index's *key* column is not the problem: measured, that one renames and
/// the index follows. Only the predicate blocks, and the predicate is text
/// this tool never rewrites, so the drop-and-add is real.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn a_column_a_filtered_index_names_is_renamed_after_the_index_is_dropped() {
    let Ok(server) = std::env::var("PBPS_TEST_DB") else {
        panic!("PBPS_TEST_DB is not set");
    };
    let own = OwnDatabase::new(&server, "ixrename");
    let connection = own.connection().to_owned();

    let d = Demo::new("ixrename-live");
    std::fs::write(
        d.dir.join("schema/dbo.t.yml"),
        "table: dbo.t\ncolumns:\n  id: {type: int, nullable: false}\n  \
         key_col: {type: int, nullable: false}\n  old: {type: int}\n\
         primary_key: {name: pk_t, columns: [id]}\nindexes:\n  ix_t:\n    \
         columns: [key_col]\n    where: \"old IS NOT NULL\"\n",
    )
    .unwrap();
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();
    let o = d.run(&["bootstrap", "--db", &connection]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));

    std::fs::write(
        d.dir.join("schema/dbo.t.yml"),
        "table: dbo.t\ncolumns:\n  id: {type: int, nullable: false}\n  \
         key_col: {type: int, nullable: false}\n  new: {type: int, renamed_from: old}\n\
         primary_key: {name: pk_t, columns: [id]}\nindexes:\n  ix_t:\n    \
         columns: [key_col]\n    where: \"new IS NOT NULL\"\n",
    )
    .unwrap();
    assert_eq!(code(&d.run(&["plan"])), 0);
    let o = d.run(&["fmt"]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();

    let plan = d.dir.join("plan.json");
    let o = d.run(&["plan", "--db", &connection, "--out", plan.to_str().unwrap()]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));

    let o = d.run(&[
        "apply",
        "--db",
        &connection,
        "--plan",
        plan.to_str().unwrap(),
        "--checksum",
        &plan_checksum(&plan),
        "--allow",
        "rename,constraint,destructive",
    ]);
    assert_eq!(
        code(&o),
        0,
        "the filtered index must be dropped before the engine will rename the \
         column its predicate names: {}{}",
        stdout(&o),
        stderr(&o)
    );

    let o = d.run(&["verify", "--db", &connection]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    let o = d.run(&["plan", "--db", &connection]);
    assert!(stdout(&o).contains("No changes"), "{}", stdout(&o));
}

/// A declared text the engine reads back differently — `"1.5"` in a
/// `decimal(5,2)` comes back `1.50` — would be recorded as the engine spells
/// it and drift from the declaration on every later plan. Every connected
/// command asks the engine first and refuses with the spelling to write
/// (DECISIONS 101); only a real engine can say what that spelling is. A date
/// is the exception: `2026-9-3` is the value the engine reads, and is taken
/// as that (DEC-1883.1).
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn a_declared_spelling_the_engine_reads_back_differently_is_refused_before_it_is_written() {
    let Ok(server) = std::env::var("PBPS_TEST_DB") else {
        panic!("PBPS_TEST_DB is not set");
    };
    let own = OwnDatabase::new(&server, "spelling");
    let connection = own.connection().to_owned();

    let d = Demo::new("spelling-live");
    let declared = |pct: &str, since: &str, extra_rows: &str| {
        format!(
            "table: dbo.rate\ncolumns:\n  code: {{type: varchar(10), nullable: false}}\n  \
             pct: {{type: \"decimal(5,2)\"}}\n  since: {{type: date}}\n\
             primary_key: [code]\ndata:\n  mode: exact\n  rows:\n    std: {{pct: \"{pct}\", \
             since: \"{since}\"}}\n{extra_rows}"
        )
    };
    // `STD` beside `std`: one row to the engine under its case-insensitive
    // collation, and no row to alias against on a table that does not exist
    // yet (DECISIONS 106).
    d.table(&declared("1.5", "2026-9-3", "    STD: {}\n"));
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();

    // Refused before the table exists, naming both spellings and the two
    // keys that are one, and nothing was built.
    let o = d.run(&["bootstrap", "--db", &connection]);
    assert_ne!(code(&o), 0, "{}", stdout(&o));
    let err = stderr(&o);
    assert!(
        err.contains("rows `STD` and `std` are the same row to the database"),
        "{err}"
    );
    assert!(
        err.contains("`pct` is written \"1.5\"") && err.contains("\"1.50\""),
        "{err}"
    );
    // The date is not among them: it is taken as the value it reads.
    assert!(!err.contains("`since`"), "{err}");

    // Written the engine's way, it goes in and comes back as declared: the
    // next connected plan has nothing to say. The date is still written its
    // own way, and is stored as the date it reads (DEC-1883.1).
    d.table(&declared("1.50", "2026-9-3", ""));
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();
    let o = d.run(&["bootstrap", "--db", &connection]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    let o = d.run(&["plan", "--db", &connection]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    assert!(stdout(&o).contains("No changes"), "{}", stdout(&o));
    on_server(
        &connection,
        "IF (SELECT since FROM dbo.rate WHERE code = 'std') <> '20260903' \
           THROW 50000, 'not the date it reads', 1;",
    );
    // And so is the engine's own spelling of the same date.
    d.table(&declared("1.50", "2026-09-03", ""));
    let o = d.run(&["plan", "--db", &connection]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    assert!(stdout(&o).contains("No changes"), "{}", stdout(&o));

    // And a connected plan against a database that has the row is refused
    // the same way, before a plan that could never converge is written.
    d.table(&declared("1.5", "2026-09-03", ""));
    let o = d.run(&["plan", "--db", &connection]);
    assert_ne!(code(&o), 0, "{}", stdout(&o));
    assert!(
        stderr(&o).contains("`pct` is written \"1.5\"") && stderr(&o).contains("\"1.50\""),
        "{}",
        stderr(&o)
    );
}

/// A date or time written otherwise than the engine spells it is the value
/// the engine reads (DEC-1883.1), on SQL Server as on PostgreSQL: a key and
/// cells of five date and time types, written `2026-02-01` or `20260201`,
/// bootstrap, verify and plan clean, are stored as that value, and plan clean
/// again written the engine's way; `pull --data` writes the engine's spelling.
/// Two keys that read as one stay refused (DECISIONS 106), as do a `decimal`
/// spelling (DECISIONS 101 outside the date and time types), a text that
/// reads differently under another `DATEFORMAT`, and one the engine cannot
/// read at all.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn a_date_or_time_is_taken_as_the_value_the_engine_reads() {
    let Ok(server) = std::env::var("PBPS_TEST_DB") else {
        panic!("PBPS_TEST_DB is not set");
    };
    let own = OwnDatabase::new(&server, "temporal-1883");
    let connection = own.connection().to_owned();
    let d = Demo::new("temporal-1883-live");
    let declare = |key: &str, at: &str, old: &str, amount: &str, extra: &str| {
        d.table(&format!(
            "table: dbo.ev\ncolumns:\n  k: {{type: datetime2, nullable: false}}\n  \
             at: {{type: datetime2}}\n  d: {{type: date}}\n  zoned: {{type: datetimeoffset}}\n  \
             old: {{type: datetime}}\n  amount: {{type: \"decimal(5,2)\"}}\n\
             primary_key: [k]\ndata:\n  mode: exact\n  rows:\n    \
             \"{key}\": {{at: \"{at}\", d: \"20260201\", zoned: \"2026-02-01 00:00:00Z\", \
             old: \"{old}\", amount: \"{amount}\"}}\n{extra}"
        ));
        d.commit();
    };
    declare("2026-02-01", "2026-02-01", "20260201", "1.50", "");
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();

    let o = d.run(&["bootstrap", "--db", &connection]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    let o = d.run(&["verify", "--db", &connection]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    let o = d.run(&["plan", "--db", &connection]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    assert!(stdout(&o).contains("No changes"), "{}", stdout(&o));
    let stored = "IF (SELECT COUNT(*) FROM dbo.ev WHERE k = '2026-02-01T00:00:00' \
                    AND at = '2026-02-01T00:00:00' AND d = '20260201' \
                    AND zoned = '2026-02-01T00:00:00+00:00' AND old = '20260201') <> 1 \
                  THROW 50000, 'not the values they read', 1;";
    on_server(&connection, stored);

    // Written the engine's way, the same values: nothing to change.
    declare(
        "2026-02-01T00:00:00",
        "2026-02-01T00:00:00",
        "2026-02-01T00:00:00",
        "1.50",
        "",
    );
    let o = d.run(&["plan", "--db", &connection]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    assert!(stdout(&o).contains("No changes"), "{}", stdout(&o));

    // `pull --data` writes what the engine reads, in its spelling.
    let pulled = Demo::new("temporal-1883-pull");
    let o = pulled.run(&["pull", "--db", &connection, "--data", "dbo.ev"]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    let text = std::fs::read_to_string(pulled.dir.join("schema/dbo.ev.yml")).unwrap();
    for needle in [
        "\"2026-02-01T00:00:00\": {",
        "at: \"2026-02-01T00:00:00\"",
        "d: 2026-02-01,",
        "old: \"2026-02-01T00:00:00\"",
        "zoned: \"2026-02-01T00:00:00+00:00\"",
    ] {
        assert!(text.contains(needle), "missing {needle:?} in:\n{text}");
    }

    // Still refused, each by name, and nothing changes.
    for (extra, at, old, amount, needle) in [
        (
            "    \"2026-02-01T00:00:00\": {}\n",
            "2026-02-01",
            "20260201",
            "1.50",
            "are the same row to the database",
        ),
        (
            "",
            "2026-02-01",
            "20260201",
            "1.5",
            "`amount` is written \"1.5\"",
        ),
        (
            "",
            "2026-02-01",
            "2026-02-01",
            "1.50",
            "but as 2026-01-02T00:00:00 under DATEFORMAT dmy",
        ),
        (
            "",
            "2026-02-30",
            "20260201",
            "1.50",
            "`at` = \"2026-02-30\" cannot be read as datetime2",
        ),
    ] {
        declare("2026-02-01", at, old, amount, extra);
        let o = d.run(&["plan", "--db", &connection]);
        assert_ne!(code(&o), 0, "{needle}: {}", stdout(&o));
        assert!(stderr(&o).contains(needle), "{needle}: {}", stderr(&o));
    }
    on_server(&connection, stored);
}

/// `plan --db` and `bootstrap` hand statements to a database that is not a
/// rehearsal, and used to ask none of the questions `validate` asks: a role
/// granting `execute` on a table reached an applyable plan, and its `GRANT` —
/// ordered after every table, row and module statement — would fail on a
/// database those statements had already changed (DECISIONS 141).
///
/// Offline on purpose: the refusal happens before the connection is opened,
/// so the unreachable address in the environment is the assertion. Without
/// the check the command gets as far as failing to connect.
#[test]
fn a_connected_plan_refuses_a_declaration_validate_would_reject() {
    let d = Demo::new("plan-db-validates");
    d.table(
        "table: dbo.customer\ncolumns:\n  id: {type: int, nullable: false}\nprimary_key: [id]\n",
    );
    std::fs::create_dir_all(d.dir.join("schema").join("roles")).unwrap();
    std::fs::write(
        d.dir.join("schema").join("roles").join("app_reader.yml"),
        "role: app_reader\ngrants:\n  dbo.customer: [execute]\n",
    )
    .unwrap();
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();

    // 127.0.0.1:1 answers nothing; reaching it at all is the failure.
    let unreachable = "Server=127.0.0.1,1;User Id=sa;Password=no;TrustServerCertificate=true";
    for command in [
        vec!["plan", "--db", unreachable],
        vec!["bootstrap", "--db", unreachable],
    ] {
        let o = d.run(&command);
        assert_ne!(code(&o), 0, "{}", stdout(&o));
        assert!(
            stderr(&o).contains("`execute` does not apply to `dbo.customer`"),
            "{command:?}: {}",
            stderr(&o)
        );
        assert!(
            !stderr(&o).contains("127.0.0.1"),
            "the declarations are refused before anything is connected to: {}",
            stderr(&o)
        );
    }
}

/// One revision that retypes a column and deletes an undeclared row from the
/// same `exact` table. `AlterColumnType` sorts before the row changes, so by
/// the time the `DELETE` runs the engine has converted the recorded value out
/// of the spelling the plan wrote down: `decimal(5,2)` `2.50` reads back as
/// `2` under `int`, the predicate matched nothing, and the apply aborted —
/// in staged mode after the conversion had committed (DECISIONS 146).
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn a_delete_beside_a_type_change_in_the_same_revision_applies() {
    let Ok(server) = std::env::var("PBPS_TEST_DB") else {
        panic!("PBPS_TEST_DB is not set");
    };
    let own = OwnDatabase::new(&server, "retype_delete");
    let name = own.name().to_owned();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let sql = |sql: &str| {
        rt.block_on(async {
            let mut c = connect_live(&server).await.expect("connect");
            c.execute(&format!("USE [{name}]; {sql}")).await.expect(sql);
        })
    };
    let connection = own.connection().to_owned();

    let declared = |ty: &str| {
        format!(
            "table: dbo.t
columns:
  code: {{type: varchar(20), nullable: false}}
  pct: {{type: '{ty}'}}
primary_key: {{name: pk_t, columns: [code]}}
data:
  mode: exact
  rows:
    keep: {{}}
"
        )
    };
    let d = Demo::new("retype-delete-live");
    d.table(&declared("decimal(5,2)"));
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();
    let o = d.run(&["bootstrap", "--db", &connection]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));

    // A row the declaration does not have, adopted into the baseline so the
    // next plan is the one that removes it.
    sql("INSERT INTO dbo.t (code, pct) VALUES ('rogue', 2.50);");
    assert_eq!(
        code(&d.run(&[
            "baseline",
            "--db",
            &connection,
            "--reason",
            "adopt the rogue row"
        ])),
        0
    );

    // The same revision retypes the column and deletes that row.
    d.table(&declared("int"));
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();
    let plan = d.dir.join("plan.json");
    let o = d.run(&["plan", "--db", &connection, "--out", plan.to_str().unwrap()]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let out = stdout(&o);
    assert!(out.contains("row rogue"), "{out}");

    let o = d.run(&[
        "apply",
        "--db",
        &connection,
        "--plan",
        plan.to_str().unwrap(),
        "--checksum",
        &plan_checksum(&plan),
        "--allow",
        "data-delete,narrowing,destructive,not-null",
    ]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    let o = d.run(&["verify", "--db", &connection]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
}

/// A schema name is the one name in a declaration with no identity behind
/// it: text on both sides, whether it is a `schema::` grant target or the
/// schema half of a qualified table name. Declared `schema::DBO` on a
/// case-insensitive database grants successfully, reads back as `dbo`, and is
/// revoked and granted again by every plan after — so it is refused before a
/// plan is written (DECISIONS 142). Only the engine knows how it spells a
/// schema, and whether it considers the two one name at all.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn a_schema_name_the_database_spells_differently_is_refused() {
    let Ok(server) = std::env::var("PBPS_TEST_DB") else {
        panic!("PBPS_TEST_DB is not set");
    };
    let own = OwnDatabase::new(&server, "schemacase");
    let connection = own.connection().to_owned();

    let d = Demo::new("schemacase-live");
    d.table(
        "table: dbo.customer\ncolumns:\n  id: {type: int, nullable: false}\nprimary_key: [id]\n",
    );
    std::fs::create_dir_all(d.dir.join("schema").join("roles")).unwrap();
    let role_file = d.dir.join("schema").join("roles").join("reporting.yml");
    let role = |target: &str| format!("role: reporting\ngrants:\n  schema::{target}: [select]\n");
    std::fs::write(&role_file, role("DBO")).unwrap();
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();

    let o = d.run(&["bootstrap", "--db", &connection]);
    assert_ne!(code(&o), 0, "{}", stdout(&o));
    assert!(
        stderr(&o).contains("`DBO` (granted to role `reporting`) is written `dbo` by the database"),
        "{}",
        stderr(&o)
    );

    // The schema half of a qualified table name is the same text on both
    // sides, and worse when it disagrees: `DBO.customer` was created as
    // `dbo.customer`, recorded as a state with no tables in it at all, and
    // reported as drift by the `verify` that followed the successful
    // bootstrap. A project of its own, because swapping one declared table
    // for another inside one is a rename nobody expressed.
    {
        let d = Demo::new("schemacase-table-live");
        d.table(
            "table: DBO.customer\ncolumns:\n  id: {type: int, nullable: false}\nprimary_key: [id]\n",
        );
        assert_eq!(code(&d.run(&["plan"])), 0);
        d.commit();
        let o = d.run(&["bootstrap", "--db", &connection]);
        assert_ne!(code(&o), 0, "{}", stdout(&o));
        assert!(
            stderr(&o).contains("`DBO` (the schema of `DBO.customer`) is written `dbo`"),
            "{}",
            stderr(&o)
        );
    }

    // The database's own spelling is accepted, and — the point of the
    // refusal — plans again as no change at all.
    std::fs::write(&role_file, role("dbo")).unwrap();
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();
    let o = d.run(&["bootstrap", "--db", &connection]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    let o = d.run(&["plan", "--db", &connection]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    assert!(
        stdout(&o).contains("No changes."),
        "the accepted spelling has to converge: {}",
        stdout(&o)
    );
}

/// `plan --db` asks the engine how it spells a declared schema before it
/// plans (DECISIONS 142), not only `bootstrap`: a schema the declarations
/// write as `DBO`, which the database holds as `dbo`, is refused by name
/// instead of being granted and revoked again by every plan after. The
/// database's own spelling plans as no change.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn a_connected_plan_refuses_a_schema_name_the_database_spells_differently() {
    let Ok(server) = std::env::var("PBPS_TEST_DB") else {
        panic!("PBPS_TEST_DB is not set");
    };
    let own = OwnDatabase::new(&server, "schemacase-plan");
    let connection = own.connection().to_owned();

    let d = Demo::new("schemacase-plan-live");
    d.table(
        "table: dbo.customer\ncolumns:\n  id: {type: int, nullable: false}\nprimary_key: [id]\n",
    );
    std::fs::create_dir_all(d.dir.join("schema").join("roles")).unwrap();
    let role_file = d.dir.join("schema").join("roles").join("reporting.yml");
    let role = |target: &str| format!("role: reporting\ngrants:\n  schema::{target}: [select]\n");
    std::fs::write(&role_file, role("dbo")).unwrap();
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();
    let o = d.run(&["bootstrap", "--db", &connection]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));

    // Negative: the database's own spelling plans as no change.
    let o = d.run(&["plan", "--db", &connection]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));

    std::fs::write(&role_file, role("DBO")).unwrap();
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();
    let o = d.run(&["plan", "--db", &connection]);
    assert_ne!(code(&o), 0, "{}", stdout(&o));
    assert!(
        stderr(&o).contains("`DBO` (granted to role `reporting`) is written `dbo` by the database"),
        "{}",
        stderr(&o)
    );
}

/// `trusted_roles` and `pin_type_routines` belong to PostgreSQL's type input
/// routines, which SQL Server has none of. A connected plan that sets either
/// is refused by name, before it reads the database further, rather than
/// planned as if the setting were honoured.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn a_connected_sql_server_plan_refuses_the_postgresql_only_type_settings_by_name() {
    let Ok(server) = std::env::var("PBPS_TEST_DB") else {
        panic!("PBPS_TEST_DB is not set");
    };
    let own = OwnDatabase::new(&server, "typesettings");
    let connection = own.connection().to_owned();

    let d = Demo::new("typesettings-live");
    d.table(
        "table: dbo.customer\ncolumns:\n  id: {type: int, nullable: false}\nprimary_key: [id]\n",
    );
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();
    let o = d.run(&["bootstrap", "--db", &connection]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    // Negative: neither setting, and the plan is the empty one.
    let o = d.run(&["plan", "--db", &connection]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));

    let config = d.dir.join("pbps.yml");
    let original = std::fs::read_to_string(&config).unwrap();
    for (setting, message) in [
        (
            "trusted_roles: [reporting]\n",
            "trusted_roles is supported only on PostgreSQL",
        ),
        (
            "pin_type_routines: true\n",
            "pin_type_routines is supported only on PostgreSQL",
        ),
    ] {
        std::fs::write(&config, format!("{original}{setting}")).unwrap();
        d.commit();
        let o = d.run(&["plan", "--db", &connection]);
        assert_ne!(code(&o), 0, "{setting}: {}", stdout(&o));
        assert!(stderr(&o).contains(message), "{setting}: {}", stderr(&o));
    }
}

/// Users, roles and application roles share one namespace in SQL Server; a
/// role declared under a user's name looked free to the managed set and
/// `CREATE ROLE` failed after everything ordered before it had run. Refused
/// before anything runs, by `bootstrap` and by `plan --db`, with the
/// principal's kind (DECISIONS 118). Only the engine knows who holds a name.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn a_role_named_like_a_user_is_refused_before_anything_runs() {
    let Ok(server) = std::env::var("PBPS_TEST_DB") else {
        panic!("PBPS_TEST_DB is not set");
    };
    let own = OwnDatabase::new(&server, "rolename");
    let name = own.name().to_owned();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let sql = |sql: &str| {
        rt.block_on(async {
            let mut c = connect_live(&server).await.expect("connect");
            c.execute(&format!("USE [{name}]; {sql}")).await.expect(sql);
        })
    };
    let connection = own.connection().to_owned();

    let d = Demo::new("rolename-live");
    d.table(
        "table: dbo.customer\ncolumns:\n  id: {type: int, nullable: false}\nprimary_key: [id]\n",
    );
    std::fs::create_dir_all(d.dir.join("schema").join("roles")).unwrap();
    let role_file = d.dir.join("schema").join("roles").join("shadow.yml");
    std::fs::write(
        &role_file,
        "role: shadow\ngrants:\n  dbo.customer: [select]\n",
    )
    .unwrap();
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();

    // Two declared roles the database reads as one name pass every check
    // against the catalog — nothing holds either yet — and the second
    // `CREATE ROLE` would fail after the tables went in. The engine says
    // which names are one (DECISIONS 123).
    let pair = |d: &Demo| {
        // Distinct filenames keep both declarations present on a
        // case-insensitive filesystem too; the role names, not their paths,
        // are the values this assertion asks the database to compare.
        for (file, role) in [("first.yml", "Reader"), ("second.yml", "reader")] {
            std::fs::write(
                d.dir.join("schema").join("roles").join(file),
                format!("role: {role}\ngrants:\n  dbo.customer: [select]\n"),
            )
            .unwrap();
        }
        assert_eq!(code(&d.run(&["plan"])), 0);
    };
    let unpair = |d: &Demo| {
        for (file, role) in [("first.yml", "Reader"), ("second.yml", "reader")] {
            std::fs::remove_file(d.dir.join("schema").join("roles").join(file)).unwrap();
            let o = d.run(&["drop-role", role, "--reason", "never created"]);
            assert_eq!(code(&o), 0, "{}", stderr(&o));
        }
    };
    pair(&d);
    let o = d.run(&["bootstrap", "--db", &connection]);
    assert_ne!(code(&o), 0, "{}", stdout(&o));
    assert!(
        stderr(&o)
            .contains("two declared roles are one name to this database: `Reader` and `reader`"),
        "{}",
        stderr(&o)
    );
    unpair(&d);

    // Bootstrap: refused before the table goes in, naming the user.
    sql("CREATE USER shadow WITHOUT LOGIN;");
    let o = d.run(&["bootstrap", "--db", &connection]);
    assert_ne!(code(&o), 0, "{}", stdout(&o));
    assert!(
        stderr(&o).contains("`shadow` is a sql user"),
        "{}",
        stderr(&o)
    );

    // Without the role the project bootstraps, with another role to rename
    // later on.
    std::fs::remove_file(&role_file).unwrap();
    let o = d.run(&["drop-role", "shadow", "--reason", "never created"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let reporter_file = d.dir.join("schema").join("roles").join("reporter.yml");
    std::fs::write(
        &reporter_file,
        "role: reporter\ngrants:\n  dbo.customer: [select]\n",
    )
    .unwrap();
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();
    let o = d.run(&["bootstrap", "--db", &connection]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));

    // Declared afterwards, the role is refused by the connected plan the
    // same way.
    std::fs::write(
        &role_file,
        "role: shadow\ngrants:\n  dbo.customer: [select]\n",
    )
    .unwrap();
    assert_eq!(code(&d.run(&["plan"])), 0);
    let o = d.run(&["plan", "--db", &connection]);
    assert_ne!(code(&o), 0, "{}", stdout(&o));
    assert!(
        stderr(&o).contains("`shadow` is a sql user"),
        "{}",
        stderr(&o)
    );
    std::fs::remove_file(&role_file).unwrap();
    let o = d.run(&["drop-role", "shadow", "--reason", "never created"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));

    // The pair, by the connected plan: the same refusal, before any plan is
    // written.
    pair(&d);
    let o = d.run(&["plan", "--db", &connection]);
    assert_ne!(code(&o), 0, "{}", stdout(&o));
    assert!(
        stderr(&o)
            .contains("two declared roles are one name to this database: `Reader` and `reader`"),
        "{}",
        stderr(&o)
    );
    unpair(&d);

    // And in another case: `Shadow` is `shadow` to this database, which is
    // the engine's call under its collation, not a string comparison's
    // (DECISIONS 119).
    let shadow_file = d.dir.join("schema").join("roles").join("Shadow.yml");
    std::fs::write(
        &shadow_file,
        "role: Shadow\ngrants:\n  dbo.customer: [select]\n",
    )
    .unwrap();
    assert_eq!(code(&d.run(&["plan"])), 0);
    let o = d.run(&["plan", "--db", &connection]);
    assert_ne!(code(&o), 0, "{}", stdout(&o));
    assert!(
        stderr(&o).contains("`Shadow` is `shadow` to this database, a sql user"),
        "{}",
        stderr(&o)
    );
    std::fs::remove_file(&shadow_file).unwrap();
    let o = d.run(&["drop-role", "Shadow", "--reason", "never created"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));

    // A rename onto the name is checked like a creation: the target has to
    // be free, or `ALTER ROLE ... WITH NAME` fails after everything before it.
    std::fs::remove_file(&reporter_file).unwrap();
    std::fs::write(
        &role_file,
        "role: shadow\ngrants:\n  dbo.customer: [select]\n",
    )
    .unwrap();
    let o = d.run(&["rename-role", "reporter", "shadow"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    assert_eq!(code(&d.run(&["plan"])), 0);
    let o = d.run(&["plan", "--db", &connection]);
    assert_ne!(code(&o), 0, "{}", stdout(&o));
    assert!(
        stderr(&o).contains("`shadow` is a sql user"),
        "{}",
        stderr(&o)
    );

    // Renamed to a free name instead, the plan is made — and a user created
    // under that name before the apply is met before statement one: a
    // principal is outside the managed state, so the checksum cannot see it.
    std::fs::remove_file(&role_file).unwrap();
    std::fs::write(
        d.dir.join("schema").join("roles").join("auditor.yml"),
        "role: auditor\ngrants:\n  dbo.customer: [select]\n",
    )
    .unwrap();
    let o = d.run(&["rename-role", "shadow", "auditor"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    assert_eq!(code(&d.run(&["plan"])), 0);
    let plan = d.dir.join("rename.plan.json");
    let o = d.run(&["plan", "--db", &connection, "--out", plan.to_str().unwrap()]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    sql("CREATE USER auditor WITHOUT LOGIN;");
    let apply = || {
        d.run(&[
            "apply",
            "--db",
            &connection,
            "--plan",
            plan.to_str().unwrap(),
            "--checksum",
            &plan_checksum(&plan),
            "--allow",
            "rename",
        ])
    };
    let o = apply();
    assert_ne!(code(&o), 0, "{}", stdout(&o));
    assert!(
        stderr(&o).contains("`auditor` is a sql user"),
        "{}",
        stderr(&o)
    );
    sql("DROP USER auditor;");
    let o = apply();
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    let o = d.run(&["verify", "--db", &connection]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));

    // A permission the declarations cannot hold is drift to `verify`, and
    // was "ok" to `status`, whose checksum is computed from the schema the
    // permission is carried beside, not in (DECISIONS 125). Both commands
    // now say drift, with the permission named.
    let var = format!("PBPS_STATUS_ROLE_{}", std::process::id());
    std::fs::write(
        d.dir.join("pbps.yml"),
        format!("dialect: mssql\nenvironments:\n  test:\n    url_env: {var}\n"),
    )
    .unwrap();
    let status = || {
        Command::new(BIN)
            .arg("--project")
            .arg(&d.dir)
            .args(["status", "--format", "json"])
            .env(&var, &connection)
            .output()
            .unwrap()
    };
    let v: serde_json::Value = serde_json::from_str(&stdout(&status())).unwrap();
    assert_eq!(v["data"][0]["state"], "ok", "{v}");
    sql("GRANT SELECT ON dbo.customer TO auditor WITH GRANT OPTION;");
    let o = d.run(&["verify", "--db", &connection]);
    assert_eq!(code(&o), 2, "{}{}", stdout(&o), stderr(&o));
    let v: serde_json::Value = serde_json::from_str(&stdout(&status())).unwrap();
    assert_eq!(v["data"][0]["state"], "drift", "{v}");
    assert!(
        v["data"][0]["detail"]
            .as_str()
            .is_some_and(|d| d.contains("auditor") && d.contains("GRANT OPTION")),
        "{v}"
    );
}

/// A dropped role's members are listed at plan time so a reviewer sees who
/// loses the role, and membership is each environment's own — so a member
/// Two roles dropped together, one a member of the other: the differ ranks
/// the drops parent-first (DECISIONS 127), but it never sees the members —
/// `plan --db` writes them in afterwards — so the order has to be applied
/// again once they are known (139). The names are chosen so that the name
/// tiebreaker alone would drop the member first, after which the holder's
/// `DROP MEMBER` names a principal already gone and the whole apply rolls
/// back. Only a real engine refuses that by name.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn roles_holding_each_other_are_dropped_parent_first_through_a_connected_plan() {
    let Ok(server) = std::env::var("PBPS_TEST_DB") else {
        panic!("PBPS_TEST_DB is not set");
    };
    let own = OwnDatabase::new(&server, "nestedroles");
    let name = own.name().to_owned();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let sql = |sql: &str| {
        rt.block_on(async {
            let mut c = connect_live(&server).await.expect("connect");
            c.execute(&format!("USE [{name}]; {sql}")).await.expect(sql);
        })
    };
    let roles = || -> i32 {
        rt.block_on(async {
            let mut c = connect_live(&server).await.expect("connect");
            let rows = c
                .query(&format!(
                    "USE [{name}]; SELECT COUNT(*) FROM sys.database_principals \
                     WHERE type = 'R' AND name IN ('a_analysts', 'z_reporting');"
                ))
                .await
                .expect("count roles");
            rows[0].try_get_at::<i32>(0).unwrap().unwrap()
        })
    };
    let connection = own.connection().to_owned();

    let d = Demo::new("nestedroles-live");
    d.table(
        "table: dbo.customer\ncolumns:\n  id: {type: int, nullable: false}\nprimary_key: [id]\n",
    );
    let roles_dir = d.dir.join("schema").join("roles");
    std::fs::create_dir_all(&roles_dir).unwrap();
    for role in ["a_analysts", "z_reporting"] {
        std::fs::write(
            roles_dir.join(format!("{role}.yml")),
            format!("role: {role}\ngrants:\n  dbo.customer: [select]\n"),
        )
        .unwrap();
    }
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();
    let o = d.run(&["bootstrap", "--db", &connection]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));

    // The environment makes one role a member of the other — the member
    // sorts first by name, which is the wrong order to drop them in.
    sql("ALTER ROLE z_reporting ADD MEMBER a_analysts;");
    for role in ["a_analysts", "z_reporting"] {
        std::fs::remove_file(roles_dir.join(format!("{role}.yml"))).unwrap();
        let o = d.run(&["drop-role", role, "--reason", "SEC-9 retired"]);
        assert_eq!(code(&o), 0, "{}", stderr(&o));
    }
    let plan = d.dir.join("plan.json");
    let o = d.run(&["plan", "--db", &connection, "--out", plan.to_str().unwrap()]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    let listing = stdout(&o);
    let holder = listing
        .find("drop role z_reporting, removing 1 member(s) first: a_analysts")
        .unwrap_or_else(|| panic!("the holder's drop lists its member:\n{listing}"));
    let member = listing
        .find("drop role a_analysts")
        .unwrap_or_else(|| panic!("the member's drop:\n{listing}"));
    assert!(holder < member, "the holder is dropped first:\n{listing}");

    let actual: pbps_model::SavedPlan =
        serde_json::from_str(&std::fs::read_to_string(&plan).unwrap()).unwrap();
    let mut expected = actual.clone();
    let slots: Vec<_> = expected
        .changes
        .changes
        .iter()
        .enumerate()
        .filter_map(|(i, p)| {
            matches!(
                p.change,
                pbps_model::Change::Role(pbps_model::RoleChange::DropRole { .. })
            )
            .then_some(i)
        })
        .collect();
    assert_eq!(slots.len(), 2);
    // Reconstruct this fixture's pre-membership name order, then run the
    // frozen sort: the connected path must keep its plan, SQL and checksum.
    let member_step = actual.changes.changes[slots[1]].clone();
    let holder_step = actual.changes.changes[slots[0]].clone();
    expected.changes.changes[slots[0]] = member_step;
    expected.changes.changes[slots[1]] = holder_step;
    role_order_oracle::legacy_order(&mut expected.changes);
    assert_eq!(
        serde_json::to_vec(&actual).unwrap(),
        serde_json::to_vec(&expected).unwrap()
    );
    assert_eq!(actual.wire_fingerprint(), expected.wire_fingerprint());
    assert_eq!(
        role_order_oracle::checksum(&actual.changes),
        role_order_oracle::checksum(&expected.changes)
    );
    let sql = |changes: &pbps_model::ChangeSet| {
        changes
            .changes
            .iter()
            .flat_map(|p| {
                pbps_mssql::Mssql
                    .fixture_emit(&p.change, p.strategy)
                    .unwrap()
            })
            .map(|statement| statement.sql)
            .collect::<Vec<_>>()
    };
    assert_eq!(sql(&actual.changes), sql(&expected.changes));

    let o = d.run(&[
        "apply",
        "--db",
        &connection,
        "--plan",
        plan.to_str().unwrap(),
        "--checksum",
        &plan_checksum(&plan),
        "--allow",
        "revoke",
    ]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    assert_eq!(roles(), 0, "both roles are gone");
}

/// added between `plan --db` and `apply` is invisible to the checksum. The
/// apply has to ask again before statement one (DECISIONS 92): a staged apply
/// that found out at `DROP ROLE` would have committed every `DROP MEMBER` the
/// reviewer saw. Only a real engine holds a membership to change under the
/// plan.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn a_member_added_after_planning_refuses_the_role_drop_before_anything_runs() {
    let Ok(server) = std::env::var("PBPS_TEST_DB") else {
        panic!("PBPS_TEST_DB is not set");
    };
    let own = OwnDatabase::new(&server, "roledrop");
    let name = own.name().to_owned();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let sql = |sql: &str| {
        rt.block_on(async {
            let mut c = connect_live(&server).await.expect("connect");
            c.execute(&format!("USE [{name}]; {sql}")).await.expect(sql);
        })
    };
    let members = || -> i32 {
        rt.block_on(async {
            let mut c = connect_live(&server).await.expect("connect");
            let rows = c
                .query(&format!(
                    "USE [{name}]; SELECT COUNT(*) FROM sys.database_role_members rm \
                     JOIN sys.database_principals r ON r.principal_id = rm.role_principal_id \
                     WHERE r.name = 'reporting';"
                ))
                .await
                .expect("count members");
            rows[0].try_get_at::<i32>(0).unwrap().unwrap()
        })
    };
    let connection = own.connection().to_owned();

    let d = Demo::new("roledrop-live");
    d.table(
        "table: dbo.customer\ncolumns:\n  id: {type: int, nullable: false}\nprimary_key: [id]\n",
    );
    std::fs::create_dir_all(d.dir.join("schema").join("roles")).unwrap();
    std::fs::write(
        d.dir.join("schema").join("roles").join("reporting.yml"),
        "role: reporting\ngrants:\n  dbo.customer: [select]\n",
    )
    .unwrap();
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();
    let o = d.run(&["bootstrap", "--db", &connection]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));

    // The environment gives the role a member; the plan lists it.
    sql("CREATE USER analyst_a WITHOUT LOGIN; ALTER ROLE reporting ADD MEMBER analyst_a;");
    std::fs::remove_file(d.dir.join("schema").join("roles").join("reporting.yml")).unwrap();
    let o = d.run(&["drop-role", "reporting", "--reason", "SEC-9 retired"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let plan = d.dir.join("plan.json");
    let o = d.run(&["plan", "--db", &connection, "--out", plan.to_str().unwrap()]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    assert!(stdout(&o).contains("analyst_a"), "{}", stdout(&o));

    // Another member after the plan was made. The apply is refused before
    // anything runs, naming the member nobody reviewed, and the first member
    // still holds the role.
    sql("CREATE USER analyst_b WITHOUT LOGIN; ALTER ROLE reporting ADD MEMBER analyst_b;");
    let o = d.run(&[
        "apply",
        "--db",
        &connection,
        "--plan",
        plan.to_str().unwrap(),
        "--checksum",
        &plan_checksum(&plan),
        "--allow",
        "revoke",
    ]);
    assert_ne!(code(&o), 0, "{}", stdout(&o));
    assert!(stderr(&o).contains("analyst_b"), "{}", stderr(&o));
    assert!(stderr(&o).contains("plan --db"), "{}", stderr(&o));
    assert_eq!(members(), 2, "nothing ran");

    // A plan made against the role as it is now lists both, and applies.
    let o = d.run(&["plan", "--db", &connection, "--out", plan.to_str().unwrap()]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    assert!(stdout(&o).contains("analyst_b"), "{}", stdout(&o));
    let o = d.run(&[
        "apply",
        "--db",
        &connection,
        "--plan",
        plan.to_str().unwrap(),
        "--checksum",
        &plan_checksum(&plan),
        "--allow",
        "revoke",
    ]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    assert_eq!(members(), 0, "the role is gone");
}

/// The connected half of ADR-0004, end to end through the real binary: the
/// rows go in with `bootstrap`, come back into the recorded state in the
/// engine's spelling, a hand-edited row is drift, a re-declared table plans
/// against what the target holds, and `pull --data` writes the block back.
/// The engine respells every expression it stores — measured, a default
/// `GETDATE()` reads back `(getdate())`, a check `n > 0 AND label <> 'none'`
/// as `([n]>(0) AND [label]<>'none')`, and a filtered index's predicate the
/// same — so before the state recorded what was declared, every connected
/// plan after a bootstrap restated the default, dropped and re-added the
/// check and dropped and rebuilt the index, for ever (ADR-0013 §4, its Limits
/// said this was unmeasured on SQL Server; it was real). Now: an unchanged
/// declaration plans nothing, a changed one plans that change, and the apply
/// that writes it records the new text so the next plan is quiet again.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn a_declared_expression_the_engine_respells_is_not_restated() {
    let Ok(server) = std::env::var("PBPS_TEST_DB") else {
        panic!("PBPS_TEST_DB is not set");
    };
    let own = OwnDatabase::new(&server, "respell");
    let connection = own.connection().to_owned();
    let declared = |check: &str| {
        format!(
            "table: dbo.t\ncolumns:\n  id: {{type: int, nullable: false}}\n  label: {{type: nvarchar(50), nullable: false, default: \"'unnamed'\"}}\n  n: {{type: int, nullable: false, default: \"0\"}}\n  d: {{type: date, default: \"GETDATE()\"}}\nprimary_key: [id]\nchecks:\n  ck_n: \"{check}\"\nindexes:\n  ix_n: {{columns: [n], where: \"n > 0 AND label <> 'none'\"}}\n"
        )
    };
    let d = Demo::new("respell");
    d.table(&declared("n > 0 AND label <> 'none'"));
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();
    let o = d.run(&["bootstrap", "--db", &connection]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));

    // Unchanged declarations, straight after the bootstrap that wrote them.
    let o = d.run(&["plan", "--db", &connection]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    assert!(
        stdout(&o).contains("No changes."),
        "an unchanged check, filter and default were restated: {}",
        stdout(&o)
    );

    // A real change to the check is planned, and only it.
    d.table(&declared("n > 1 AND label <> 'none'"));
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();
    let plan = d.dir.join("plan.json");
    let o = d.run(&["plan", "--db", &connection, "--out", plan.to_str().unwrap()]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let s = stdout(&o);
    assert!(s.contains("check constraint ck_n"), "{s}");
    assert!(!s.contains("index ix_n") && !s.contains("default"), "{s}");
    let o = d.run(&[
        "apply",
        "--db",
        &connection,
        "--plan",
        plan.to_str().unwrap(),
        "--checksum",
        &plan_checksum(&plan),
        "--allow",
        "constraint",
    ]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));

    // The apply recorded the text it wrote, so the next plan is quiet again,
    // and the environment matches its recorded state.
    let o = d.run(&["plan", "--db", &connection]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    assert!(stdout(&o).contains("No changes."), "{}", stdout(&o));
    let o = d.run(&["verify", "--db", &connection]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    assert!(stdout(&o).contains("No drift"), "{}", stdout(&o));
}

#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn reference_data_round_trips_through_a_real_target() {
    let Ok(server) = std::env::var("PBPS_TEST_DB") else {
        panic!("PBPS_TEST_DB is not set");
    };
    // A database of its own, so the shared server's `master` never holds the
    // lookup table, and two runs cannot meet in it.
    let own = OwnDatabase::new(&server, "refdata");
    let name = own.name().to_owned();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let sql = |sql: &str| {
        rt.block_on(async {
            let mut c = connect_live(&server).await.expect("connect");
            c.execute(&format!("USE [{name}]; {sql}")).await.expect(sql);
        })
    };
    let connection = own.connection().to_owned();

    // `seq` is the engine's column: a declaration cannot set it and an UPDATE
    // cannot change it, so it is never read back and never compared — read
    // back, its value met the omission every row has to make and the second
    // plan restated an UPDATE the engine refuses (DECISIONS 94).
    let declared = "table: dbo.t
columns:
  code: {type: varchar(20), nullable: false}
  label: {type: nvarchar(50), nullable: false, default: \"'Unlabelled'\"}
  rank: {type: int}
  seq: {type: int, nullable: false, identity: [1, 1]}
primary_key: {name: pk_t, columns: [code]}
data:
  mode: exact
  rows:
    new: {label: New, rank: 1}
    old: {}
";
    let d = Demo::new("refdata-live");
    d.table(declared);
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();

    // Bootstrap builds the table and inserts the rows; the state it records
    // has to hold them, read back.
    let o = d.run(&["bootstrap", "--db", &connection]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let o = d.run(&["verify", "--db", &connection]);
    assert_eq!(
        code(&o),
        0,
        "no drift right after bootstrap: {}{}",
        stdout(&o),
        stderr(&o)
    );

    // A hand edit to a declared row is drift, named by its key.
    sql("UPDATE dbo.t SET label = N'Ancient' WHERE code = 'old';");
    let o = d.run(&["verify", "--db", &connection]);
    assert_eq!(code(&o), FINDING, "{}{}", stdout(&o), stderr(&o));
    assert!(stdout(&o).contains("row old"), "{}", stdout(&o));
    // ...and a rogue row in an `exact` table is drift too.
    sql("INSERT INTO dbo.t (code, label) VALUES ('rogue', N'Rogue');");
    let o = d.run(&["verify", "--db", &connection]);
    assert!(stdout(&o).contains("row rogue"), "{}", stdout(&o));

    // A connected plan is computed against what the target holds: the edit is
    // put back, the rogue row goes behind the gate, and the second apply of
    // the same declaration is empty rather than a primary-key violation.
    assert_eq!(
        code(&d.run(&[
            "baseline",
            "--db",
            &connection,
            "--reason",
            "adopt the hand edits"
        ])),
        0
    );
    let plan = d.dir.join("plan.json");
    let o = d.run(&["plan", "--db", &connection, "--out", plan.to_str().unwrap()]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let out = stdout(&o);
    assert!(
        out.contains("row old"),
        "the edited label is restated: {out}"
    );
    assert!(out.contains("row rogue"), "{out}");
    assert!(out.contains("data-delete"), "{out}");
    let o = d.run(&[
        "apply",
        "--db",
        &connection,
        "--plan",
        plan.to_str().unwrap(),
        "--checksum",
        &plan_checksum(&plan),
        "--allow",
        "data-update,data-delete",
    ]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let o = d.run(&["verify", "--db", &connection]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    let o = d.run(&["plan", "--db", &connection]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    assert!(
        stdout(&o).contains("No changes"),
        "the same declaration must plan nothing the second time: {}",
        stdout(&o)
    );

    // A table gaining its first `data:` block: its rows are pinned by the
    // plan too, so a row that appears between plan and apply is refused —
    // under `exact`, that row would otherwise outlive the approved deletes.
    let u_path = d.dir.join("schema/dbo.u.yml");
    std::fs::write(
        &u_path,
        "table: dbo.u\ncolumns:\n  code: {type: varchar(20), nullable: false}\nprimary_key: {name: pk_u, columns: [code]}\n",
    )
    .unwrap();
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();
    let plan2 = d.dir.join("plan2.json");
    let o = d.run(&[
        "plan",
        "--db",
        &connection,
        "--out",
        plan2.to_str().unwrap(),
    ]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let o = d.run(&[
        "apply",
        "--db",
        &connection,
        "--plan",
        plan2.to_str().unwrap(),
        "--checksum",
        &plan_checksum(&plan2),
    ]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    std::fs::write(
        &u_path,
        "table: dbo.u\ncolumns:\n  code: {type: varchar(20), nullable: false}\nprimary_key: {name: pk_u, columns: [code]}\ndata:\n  mode: exact\n  rows:\n    a: {}\n",
    )
    .unwrap();
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();
    let plan3 = d.dir.join("plan3.json");
    let o = d.run(&[
        "plan",
        "--db",
        &connection,
        "--out",
        plan3.to_str().unwrap(),
    ]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    sql("INSERT INTO dbo.u (code) VALUES ('rogue');");
    let o = d.run(&[
        "apply",
        "--db",
        &connection,
        "--plan",
        plan3.to_str().unwrap(),
        "--checksum",
        &plan_checksum(&plan3),
    ]);
    assert_ne!(
        code(&o),
        0,
        "a row that appeared after the plan: {}",
        stdout(&o)
    );
    assert!(
        stderr(&o).contains("no longer the database this plan was computed against"),
        "{}",
        stderr(&o)
    );
    // Put back the way the plan saw it, the same plan applies.
    sql("DELETE FROM dbo.u WHERE code = 'rogue';");
    let o = d.run(&[
        "apply",
        "--db",
        &connection,
        "--plan",
        plan3.to_str().unwrap(),
        "--checksum",
        &plan_checksum(&plan3),
    ]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let o = d.run(&["verify", "--db", &connection]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));

    // The block comes back out in the engine's spelling: the default-valued
    // label is omitted, the explicit one is kept.
    let fresh = Demo::new("refdata-pull");
    let o = fresh.run(&["pull", "--db", &connection, "--data", "dbo.t"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let file = std::fs::read_to_string(fresh.dir.join("schema").join("dbo.t.yml")).unwrap();
    assert!(file.contains("mode: exact"), "{file}");
    assert!(file.contains("new: {label: New, rank: 1}"), "{file}");
    assert!(file.contains("old: {}"), "{file}");
    assert!(!file.contains("rogue"), "{file}");
    // And a table this database does not have is refused by name.
    let o = fresh.run(&["pull", "--db", &connection, "--data", "dbo.nope", "--force"]);
    assert_eq!(code(&o), 1);
    assert!(stderr(&o).contains("dbo.nope"), "{}", stderr(&o));
    // The row line is `validate`'s rule, suppressions included: at `error`
    // over the count nothing is written, and the same table excused by name
    // is pulled without a word (DECISIONS 114, 120).
    let strict = Demo::new("refdata-pull-strict");
    let rule =
        "dialect: mssql\npolicies:\n  rules:\n    data.max-rows: {severity: error, rows: 1}\n";
    std::fs::write(strict.dir.join("pbps.yml"), rule).unwrap();
    let o = strict.run(&["pull", "--db", &connection, "--data", "dbo.t"]);
    assert_eq!(code(&o), 1, "{}{}", stdout(&o), stderr(&o));
    assert!(stderr(&o).contains("Nothing was written"), "{}", stderr(&o));
    assert!(!strict.dir.join("schema").join("dbo.t.yml").exists());
    std::fs::write(
        strict.dir.join("pbps.yml"),
        format!(
            "{rule}  suppress:\n    - rule: data.max-rows\n      on: dbo.t\n      reason: known small\n"
        ),
    )
    .unwrap();
    let o = strict.run(&["pull", "--db", &connection, "--data", "dbo.t"]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    assert!(!stderr(&o).contains("rows"), "{}", stderr(&o));
    assert!(strict.dir.join("schema").join("dbo.t.yml").is_file());
}

#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn a_row_the_declarations_spell_differently_from_the_recorded_ledger_still_plans() {
    let Ok(server) = std::env::var("PBPS_TEST_DB") else {
        panic!("PBPS_TEST_DB is not set");
    };
    // A database of its own: the aliasing this test measures is a property of
    // the server's default collation, and another test's rows in a shared
    // database could make that ambiguous.
    let own = OwnDatabase::new(&server, "rowspell");
    let connection = own.connection().to_owned();

    // SQL Server's default collation is case-insensitive, so `new` and `NEW`
    // name one row to the engine (verified here rather than assumed —
    // DECISIONS: "measure against a real engine before believing yourself").
    let declared = "table: dbo.t
columns:
  code: {type: varchar(20), nullable: false}
  label: {type: nvarchar(50), nullable: false}
primary_key: {name: pk_t, columns: [code]}
data:
  mode: exact
  rows:
    new: {label: New}
";
    let d = Demo::new("rowspell-live");
    d.table(declared);
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();

    let o = d.run(&["bootstrap", "--db", &connection]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let o = d.run(&["verify", "--db", &connection]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));

    // Re-spell the same row's key, upper case, in the declarations only — the
    // recorded ledger still holds `new`. This is exactly issue #106: a plan
    // that declares the row once, spelled the way this side spells it, must
    // not be refused because the *other* side (the ledger) spells the same
    // engine row differently. `plan --db` pins its baseline to the union of
    // the recorded and declared scopes (DECISIONS 98), and testing that union
    // for a conflict instead of each side's own is exactly the bug: `new` and
    // `NEW` appear on different sides of the union, not declared twice by one
    // side.
    d.table(
        "table: dbo.t
columns:
  code: {type: varchar(20), nullable: false}
  label: {type: nvarchar(50), nullable: false}
primary_key: {name: pk_t, columns: [code]}
data:
  mode: exact
  rows:
    NEW: {label: New}
",
    );
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();

    let o = d.run(&["plan", "--db", &connection]);
    assert_eq!(
        code(&o),
        0,
        "a row spelled once on each side must plan, not refuse: {}{}",
        stdout(&o),
        stderr(&o)
    );
    assert!(
        !stderr(&o).contains("declare it once"),
        "the false RowConflict issue #106 reports: {}",
        stderr(&o)
    );

    // The guard itself must still catch a *real* conflict: one side spelling
    // the same row two ways. Declaring `new` and `NEW` side by side is the
    // case `two_spellings_of_one_row_are_refused_not_reconciled` pins at the
    // unit level; checked again here against the real engine's collation,
    // since that is what decides the two are one row at all.
    d.table(
        "table: dbo.t
columns:
  code: {type: varchar(20), nullable: false}
  label: {type: nvarchar(50), nullable: false}
primary_key: {name: pk_t, columns: [code]}
data:
  mode: exact
  rows:
    new: {label: New}
    NEW: {label: New}
",
    );
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();
    let o = d.run(&["plan", "--db", &connection]);
    assert_ne!(
        code(&o),
        0,
        "one side spelling the same row twice is still a conflict: {}",
        stdout(&o)
    );
    assert!(stderr(&o).contains("declare it once"), "{}", stderr(&o));
}

// ---- Roles and grants, ADR-0005 ----

const A_TABLE_AND_A_ROLE: [(&str, &str); 2] = [
    (
        "dbo.customer.yml",
        "table: dbo.customer\ncolumns:\n  id: {type: int, nullable: false}\nprimary_key: {name: pk_customer, columns: [id]}\n",
    ),
    (
        "app_reader.role.yml",
        "role: app_reader\ngrants:\n  dbo.customer: [select]\n",
    ),
];

impl Demo {
    fn files(&self, files: &[(&str, &str)]) {
        for (name, body) in files {
            std::fs::write(self.dir.join("schema").join(name), body).unwrap();
        }
    }
}

/// A declared role reaches the plan as `CREATE ROLE` then `GRANT`, after the
/// object it grants on; the widening is labelled and nothing is gated.
#[test]
fn a_declared_role_is_created_then_granted_and_the_widening_is_not_gated() {
    let d = Demo::new("rolecreate");
    d.files(&A_TABLE_AND_A_ROLE);

    let sql_path = d.dir.join("plan.sql");
    let o = d.run(&["plan", "--sql", sql_path.to_str().unwrap()]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let sql = std::fs::read_to_string(&sql_path).unwrap();
    let create_table = sql.find("CREATE TABLE").expect(&sql);
    let create_role = sql.find("CREATE ROLE [app_reader];").expect(&sql);
    let grant = sql
        .find("GRANT SELECT ON OBJECT::[dbo].[customer] TO [app_reader];")
        .expect(&sql);
    assert!(create_table < grant && create_role < grant, "{sql}");

    let out = stdout(&o);
    assert!(out.contains("grant-widen"), "labelled: {out}");
    assert!(!out.contains("--allow"), "but not gated: {out}");
    // And the role has identity: an `r_` uid in the file.
    let ids = crate::idtree::text(&d.dir);
    assert!(ids.contains("\"r_"), "{ids}");
    assert!(ids.contains("app_reader"), "{ids}");
}

/// Taking a permission away is the availability risk ADR-0005 gates.
#[test]
fn removing_a_permission_is_a_revoke_behind_the_gate() {
    let d = Demo::new("rolerevoke");
    d.files(&A_TABLE_AND_A_ROLE);
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();

    d.files(&[(
        "app_reader.role.yml",
        "role: app_reader\ngrants:\n  dbo.customer: [view-definition]\n",
    )]);
    let o = d.run(&["plan"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let out = stdout(&o);
    assert!(out.contains("revoke select"), "{out}");
    assert!(out.contains("grant view-definition"), "{out}");
    assert!(out.contains("--allow revoke"), "{out}");
    assert!(!out.contains("--allow revoke,grant-widen"), "{out}");
}

/// A role rename is a question only its author can answer, and the answer is
/// recorded the way a table rename is — never as drop + add, which would lose
/// the role's members.
#[test]
fn renaming_a_role_needs_intent_and_rename_role_records_it() {
    let d = Demo::new("rolerename");
    d.files(&A_TABLE_AND_A_ROLE);
    assert_eq!(code(&d.run(&["plan"])), 0);
    let uid_before = {
        let ids: serde_json::Value = serde_json::to_value(crate::idtree::model(&d.dir)).unwrap();
        ids["roles"]
            .as_object()
            .unwrap()
            .iter()
            .find(|(_, v)| *v == "app_reader")
            .map(|(k, _)| k.clone())
            .unwrap()
    };
    d.commit();

    d.files(&[(
        "app_reader.role.yml",
        "role: reader\ngrants:\n  dbo.customer: [select]\n",
    )]);
    let o = d.run(&["plan", "--check"]);
    assert_eq!(code(&o), FINDING, "{}{}", stdout(&o), stderr(&o));
    assert!(
        stderr(&o).contains("pbps rename-role app_reader reader"),
        "{}",
        stderr(&o)
    );

    let o = d.run(&["rename-role", "app_reader", "reader"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let o = d.run(&["plan"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    assert!(
        stdout(&o).contains("rename role app_reader -> reader"),
        "{}",
        stdout(&o)
    );
    // Gated like any rename: the old name is gone, and a module or an
    // application asking `IS_ROLEMEMBER('app_reader')` breaks on the spot.
    assert!(stdout(&o).contains("--allow rename"), "{}", stdout(&o));
    let ids: serde_json::Value = serde_json::to_value(crate::idtree::model(&d.dir)).unwrap();
    assert_eq!(
        ids["roles"][&uid_before], "reader",
        "the uid survives: {ids}"
    );

    // The other answer: a drop, which needs a reason and leaves a tombstone.
    // Committed first, so the baseline knows the role by its new name.
    d.commit();
    std::fs::remove_file(d.dir.join("schema").join("app_reader.role.yml")).unwrap();
    let o = d.run(&["plan", "--check"]);
    assert_eq!(code(&o), FINDING);
    assert!(stderr(&o).contains("drop-role reader"), "{}", stderr(&o));
    let o = d.run(&["drop-role", "reader", "--reason", "SEC-9 retired"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let o = d.run(&["plan"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    assert!(stdout(&o).contains("drop role reader"), "{}", stdout(&o));
    assert!(stdout(&o).contains("--allow revoke"), "{}", stdout(&o));
    let ids = crate::idtree::text(&d.dir);
    assert!(ids.contains("SEC-9 retired"), "{ids}");
}

/// Two committed intent revisions can retire a role's name and reuse it before
/// either revision is deployed. Grants belong to the surviving/new principal.
#[test]
#[ignore = "needs live mssql"]
fn role_name_reuse_compares_the_grants_of_the_final_principal() {
    let server = std::env::var("PBPS_TEST_DB").unwrap();
    for replacement in [false, true] {
        let own = OwnDatabase::new(
            &server,
            if replacement {
                "role1988new"
            } else {
                "role1988rename"
            },
        );
        let connection = own.connection();
        let d = Demo::new(if replacement {
            "role1988-new"
        } else {
            "role1988-rename"
        });
        d.table("table: dbo.t\ncolumns:\n  id: {type: int, nullable: false}\nprimary_key: [id]\n");
        let role = |name: &str, grant: &str| format!("role: {name}\ngrants:\n  dbo.t: [{grant}]\n");
        d.files(&[("a.role.yml", &role("a", "insert"))]);
        if !replacement {
            d.files(&[("b.role.yml", &role("b", "select"))]);
        }
        let success = |args: &[&str]| {
            let out = d.run(args);
            assert_eq!(code(&out), 0, "{args:?}: {}{}", stdout(&out), stderr(&out));
        };
        success(&["plan", "--no-dev"]);
        d.commit();
        success(&["bootstrap", "--db", connection]);

        // Commit the explicit drop before reusing the spelling. A rename onto
        // a still-declared identity is intentionally refused by intent.
        std::fs::remove_file(d.dir.join("schema/a.role.yml")).unwrap();
        success(&["drop-role", "a", "--reason", "old access retired"]);
        d.commit();
        if !replacement {
            std::fs::remove_file(d.dir.join("schema/b.role.yml")).unwrap();
        }
        d.files(&[("a.role.yml", &role("a", "select"))]);
        if replacement {
            success(&["plan", "--no-dev"]);
        } else {
            success(&["rename-role", "b", "a"]);
        }
        d.commit();
        let plan = d.dir.join("role.plan.json");
        success(&["plan", "--db", connection, "--out", plan.to_str().unwrap()]);
        let saved: pbps_model::SavedPlan =
            serde_json::from_slice(&std::fs::read(&plan).unwrap()).unwrap();
        let steps: Vec<_> = saved.changes.changes.iter().map(|p| &p.change).collect();
        assert!(
            matches!(steps[0], pbps_model::Change::Role(pbps_model::RoleChange::DropRole { name, .. }) if name.raw() == "a")
        );
        assert!(steps.iter().any(|step| if replacement {
            matches!(step, pbps_model::Change::Role(pbps_model::RoleChange::CreateRole { name, .. }) if name.raw() == "a")
        } else {
            matches!(step, pbps_model::Change::Role(pbps_model::RoleChange::RenameRole { from, to, .. }) if from.raw() == "b" && to.raw() == "a")
        }));
        success(&[
            "apply",
            "--db",
            connection,
            "--plan",
            plan.to_str().unwrap(),
            "--checksum",
            &plan_checksum(&plan),
            "--allow",
            "rename,revoke",
        ]);
        success(&["verify", "--db", connection]);
        // The next plan also agrees with the declarations, rather than merely
        // agreeing with a mistaken snapshot recorded by the previous apply.
        let out = d.run(&["plan", "--db", connection]);
        assert_eq!(code(&out), 0, "{}{}", stdout(&out), stderr(&out));
        assert!(stdout(&out).contains("No changes"), "{}", stdout(&out));
    }
}

/// The permission set is the union of the engines' (ADR-0010 §6): `usage` is a
/// word the loader accepts, and on SQL Server it is the dialect's finding —
/// named, with the words this engine takes — so a PostgreSQL role file fails
/// `validate` here rather than a `GRANT` the engine cannot parse failing
/// halfway through an apply.
#[test]
fn a_permission_the_engine_lacks_is_a_dialect_finding_not_a_parse_error() {
    let d = Demo::new("rolepgword");
    d.files(&A_TABLE_AND_A_ROLE);
    d.files(&[(
        "app_reader.role.yml",
        "role: app_reader\ngrants:\n  dbo.customer: [select, usage]\n  schema::app: [create]\n",
    )]);
    let o = d.run(&["validate", "--format", "json"]);
    assert_eq!(code(&o), FINDING, "{}{}", stdout(&o), stderr(&o));
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    let findings: Vec<(&str, &str)> = v["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| (f["id"].as_str().unwrap(), f["message"].as_str().unwrap()))
        .collect();
    assert_eq!(findings.len(), 2, "{v}");
    for (id, message) in &findings {
        assert_eq!(*id, "dialect.rejected", "{v}");
        assert!(message.contains("PostgreSQL's"), "{message}");
        assert!(message.contains("view-definition"), "{message}");
    }
    assert!(findings[0].1.contains("`usage` on `dbo.customer`"), "{v}");
    assert!(findings[1].1.contains("`create` on `schema::app`"), "{v}");
    // A word outside both engines is still the loader's error, before any
    // dialect is asked.
    d.files(&[(
        "app_reader.role.yml",
        "role: app_reader\ngrants:\n  dbo.customer: [control]\n",
    )]);
    let o = d.run(&["validate"]);
    assert_ne!(code(&o), 0);
    let all = format!("{}{}", stdout(&o), stderr(&o));
    assert!(all.contains("control") && all.contains("usage"), "{all}");
}

/// The foreign-key-target rule applied to permissions: a grant on an object
/// nobody declares is refused by `validate`, and a schema-level grant is not.
#[test]
fn a_grant_on_an_undeclared_object_fails_validate() {
    let d = Demo::new("rolevalidate");
    d.files(&A_TABLE_AND_A_ROLE);
    d.files(&[(
        "app_reader.role.yml",
        "role: app_reader\ngrants:\n  dbo.ghost: [select]\n  schema::app: [execute]\n",
    )]);
    let o = d.run(&["validate", "--format", "json"]);
    assert_eq!(code(&o), FINDING, "{}", stdout(&o));
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    let ids: Vec<&str> = v["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["schema.grant-target"], "{v}");
    assert!(
        v["findings"][0]["message"]
            .as_str()
            .unwrap()
            .contains("dbo.ghost"),
        "{v}"
    );

    // And a built-in role is the engine's, not the project's.
    d.files(&[(
        "app_reader.role.yml",
        "role: db_datareader\ngrants:\n  dbo.customer: [select]\n",
    )]);
    let o = d.run(&["validate"]);
    assert_eq!(code(&o), FINDING);
    assert!(
        format!("{}{}", stdout(&o), stderr(&o)).contains("built-in"),
        "{}{}",
        stdout(&o),
        stderr(&o)
    );
}

/// `fmt` canonicalizes a role file, keeps a pending rename, and drops it once
/// the identity file has absorbed it — the same life cycle a table's has.
#[test]
fn fmt_keeps_a_pending_role_rename_and_strips_an_absorbed_one() {
    let d = Demo::new("rolefmt");
    d.files(&A_TABLE_AND_A_ROLE);
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.files(&[(
        "app_reader.role.yml",
        "role: reader\nrenamed_from: app_reader\ngrants:\n  dbo.customer: [view-definition, select]\n",
    )]);
    assert_eq!(code(&d.run(&["fmt"])), 0);
    let text = std::fs::read_to_string(d.dir.join("schema").join("app_reader.role.yml")).unwrap();
    assert!(text.contains("renamed_from: app_reader"), "pending: {text}");
    assert!(text.contains("[select, view-definition]"), "sorted: {text}");

    assert_eq!(code(&d.run(&["plan"])), 0, "the annotation is the intent");
    assert_eq!(code(&d.run(&["fmt"])), 0);
    let text = std::fs::read_to_string(d.dir.join("schema").join("app_reader.role.yml")).unwrap();
    assert!(!text.contains("renamed_from"), "absorbed: {text}");
}

// ---- The policies block, ADR-0008 ----

/// A naming rule set to `error` fails `validate` with the rule's own id, and
/// a suppression with a reason takes it back out — until its expiry.
#[test]
fn a_naming_policy_fails_validate_and_a_suppression_lifts_it_until_it_expires() {
    let d = Demo::new("policynaming");
    d.table("table: dbo.t\ncolumns:\n  CustomerId: {type: int}\n");
    std::fs::write(
        d.dir.join("pbps.yml"),
        "dialect: mssql\npolicies:\n  rules:\n    naming.column: {severity: error, pattern: \"[a-z_]+\"}\n",
    )
    .unwrap();
    let o = d.run(&["validate", "--format", "json"]);
    assert_eq!(code(&o), FINDING, "{}", stdout(&o));
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(v["findings"][0]["id"], "naming.column", "{v}");
    assert_eq!(v["findings"][0]["severity"], "error", "{v}");
    assert!(
        v["findings"][0]["message"]
            .as_str()
            .unwrap()
            .contains("`CustomerId`"),
        "{v}"
    );

    std::fs::write(
        d.dir.join("pbps.yml"),
        "dialect: mssql\npolicies:\n  rules:\n    naming.column: {severity: error, pattern: \"[a-z_]+\"}\n  suppress:\n    - rule: naming.column\n      on: dbo.t\n      reason: inherited\n      until: 2999-01-01\n",
    )
    .unwrap();
    let o = d.run(&["validate"]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));

    // Expired: the finding is back at its configured severity.
    std::fs::write(
        d.dir.join("pbps.yml"),
        "dialect: mssql\npolicies:\n  rules:\n    naming.column: {severity: error, pattern: \"[a-z_]+\"}\n  suppress:\n    - rule: naming.column\n      on: dbo.t\n      reason: inherited\n      until: 2000-01-01\n",
    )
    .unwrap();
    assert_eq!(code(&d.run(&["validate"])), FINDING);

    // And a block with a typo is refused by name rather than configuring
    // nothing: `naming.colum` silently doing nothing would be worse than the
    // rule having never been written.
    std::fs::write(
        d.dir.join("pbps.yml"),
        "dialect: mssql\npolicies:\n  rules:\n    naming.colum: error\n",
    )
    .unwrap();
    let o = d.run(&["validate", "--format", "json"]);
    assert_eq!(code(&o), FINDING);
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(v["findings"][0]["id"], "policy.invalid", "{v}");
    assert!(
        v["findings"][0]["message"]
            .as_str()
            .unwrap()
            .contains("naming.colum"),
        "{v}"
    );
}

/// The plan point: adding and dropping in one table is the expand/contract
/// lint, shown under the change at the project's severity — and at `error`
/// the plan is refused before any file is written.
#[test]
fn the_expand_contract_lint_is_shown_in_the_plan_and_at_error_refuses_it() {
    let d = Demo::new("policyplan");
    d.table("table: dbo.t\ncolumns:\n  id: {type: int}\n  old: {type: int}\n");
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();
    // Not a rename: an add plus a drop, recorded as such.
    d.table("table: dbo.t\ncolumns:\n  id: {type: int}\n  added: {type: int}\n");
    let o = d.run(&["drop", "dbo.t.old", "--reason", "gone"]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));

    let o = d.run(&["plan"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let out = stdout(&o);
    assert!(out.contains("warning: change.expand-contract"), "{out}");
    assert!(out.contains("- drop column old"), "{out}");

    // The same plan carries the finding into the saved artifact.
    let plan = d.dir.join("plan.json");
    assert_eq!(code(&d.run(&["plan", "--out", plan.to_str().unwrap()])), 0);
    let saved = std::fs::read_to_string(&plan).unwrap();
    assert!(saved.contains("change.expand-contract"), "{saved}");
    let o = d.run(&[
        "explain",
        "--plan",
        plan.to_str().unwrap(),
        "--format",
        "json",
    ]);
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert!(
        v["findings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["id"] == "change.expand-contract"),
        "{v}"
    );

    // Raised to error: refused, with nothing written.
    std::fs::write(
        d.dir.join("pbps.yml"),
        "dialect: mssql\npolicies:\n  rules:\n    change.expand-contract: error\n",
    )
    .unwrap();
    let refused = d.dir.join("refused.json");
    let o = d.run(&["plan", "--out", refused.to_str().unwrap()]);
    assert_eq!(code(&o), FINDING, "{}{}", stdout(&o), stderr(&o));
    assert!(stderr(&o).contains("policy"), "{}", stderr(&o));
    assert!(!refused.exists(), "a refused plan must not be written");
    let o = d.run(&["plan", "--format", "json"]);
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(v["result"], "findings", "{v}");
    assert!(
        v["findings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["id"] == "change.expand-contract" && f["severity"] == "error"),
        "{v}"
    );

    // Off: gone, and the plan is produced.
    std::fs::write(
        d.dir.join("pbps.yml"),
        "dialect: mssql\npolicies:\n  rules:\n    change.expand-contract: off\n",
    )
    .unwrap();
    let o = d.run(&["plan"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    assert!(!stdout(&o).contains("expand-contract"), "{}", stdout(&o));
}

/// `--since` evaluates the declaration rules for the objects whose identity
/// changed since the revision, so an estate can adopt a rule one table at a
/// time — and a rename counts as changed under both names.
/// `--since` reads the declarations at a revision through git, whose pathspec
/// resolves against the current directory while `<rev>:<path>` resolves
/// against the repository root. A project in a subdirectory listed nothing,
/// so every table read as changed and an error-level rule failed on the
/// legacy names `--since` exists to leave alone. Its sibling `load_from_git`
/// already carried the `--full-tree` for this; the second instance is the
/// shape.
#[test]
fn validate_since_reads_the_revision_from_the_repository_root() {
    let d = Demo::nested("policysince-nested", "db/app");
    std::fs::write(
        d.dir.join("pbps.yml"),
        "dialect: mssql\npolicies:\n  rules:\n    naming.table: {severity: error, pattern: \"[a-z_]+\"}\n",
    )
    .unwrap();
    d.table("table: dbo.OldTable\ncolumns:\n  id: {type: int}\n");
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();

    // Nothing changed since HEAD, so nothing is evaluated — though the name
    // fails the rule, which the plain `validate` confirms.
    assert_eq!(code(&d.run(&["validate"])), FINDING, "the rule does fail");
    let o = d.run(&["validate", "--since", "HEAD"]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));

    // And a table that did change is still seen, from the same subdirectory.
    std::fs::write(
        d.dir.join("schema").join("dbo.NewTable.yml"),
        "table: dbo.NewTable\ncolumns:\n  id: {type: int}\n",
    )
    .unwrap();
    assert_eq!(code(&d.run(&["plan"])), 0);
    let o = d.run(&["validate", "--since", "HEAD", "--format", "json"]);
    assert_eq!(code(&o), FINDING);
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    let messages: Vec<&str> = v["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["message"].as_str().unwrap())
        .collect();
    assert_eq!(messages.len(), 1, "{v}");
    assert!(messages[0].contains("NewTable"), "{v}");
}

/// A revision `--since` cannot resolve is a mistake, not an empty history.
///
/// Read as empty it is the loudest possible wrong answer: `changed_subjects`
/// marks every object changed, so a gradual-adoption rule fails declarations
/// nobody touched, and `plan` proposes creating the entire schema. The one
/// unresolvable revision that *is* the empty baseline is `HEAD` in a
/// repository with no commits.
#[test]
fn an_unknown_revision_is_refused_rather_than_read_as_empty() {
    let d = Demo::new("since-unknown");
    d.table("table: dbo.OldTable\ncolumns:\n  id: {type: int}\n");
    // Before the first commit HEAD does not resolve either, and that one is
    // the empty baseline: a repository with no previous version.
    assert_eq!(
        code(&d.run(&["plan"])),
        0,
        "an unborn HEAD is still the empty baseline"
    );
    d.commit();

    for args in [
        vec!["validate", "--since", "no-such-rev"],
        vec!["plan", "--since", "no-such-rev"],
    ] {
        let o = d.run(&args);
        let msg = format!("{}{}", stdout(&o), stderr(&o));
        assert_ne!(code(&o), 0, "{args:?} must not succeed: {msg}");
        assert!(msg.contains("no-such-rev"), "{args:?}: {msg}");
        assert!(msg.contains("not a revision"), "{args:?}: {msg}");
    }

    // The revision that does exist still works, and says nothing changed.
    let o = d.run(&["validate", "--since", "HEAD"]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
}

/// `national text` *is* `ntext` to SQL Server — `types.rs` lists the alias —
/// so a default-on rule that matched the raw base name was bypassed by an
/// equivalent engine spelling (DECISIONS 187).
#[test]
fn a_deprecated_type_is_reported_under_its_alias() {
    let d = Demo::new("aliastype");
    // The dialect's whole list, not only the alias: moving the list from the
    // policy crate to the dialect (DEC-1869.1) must leave SQL Server's
    // findings as they were.
    for ty in ["text", "ntext", "national text", "image"] {
        d.table(&format!(
            "table: dbo.t\ncolumns:\n  id: {{type: int}}\n  body: {{type: \"{ty}\"}}\n"
        ));
        // A warning, so `validate` still succeeds: what matters is that the
        // finding is there.
        let o = d.run(&["validate", "--format", "json"]);
        assert_eq!(code(&o), 0, "{ty}: {}{}", stdout(&o), stderr(&o));
        let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
        let ids: Vec<&str> = v["findings"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|f| f["id"].as_str())
            .collect();
        assert!(
            ids.contains(&"column.no-deprecated-type"),
            "{ty} is deprecated whichever way it is spelled: {v}"
        );
    }
    // At `error` the same finding fails `validate`: exit 2, something to act
    // on (SPEC's exit-code table).
    std::fs::write(
        d.dir.join("pbps.yml"),
        "dialect: mssql\npolicies:\n  rules:\n    column.no-deprecated-type: error\n",
    )
    .unwrap();
    let o = d.run(&["validate"]);
    assert_eq!(code(&o), 2, "{}{}", stdout(&o), stderr(&o));
    assert!(
        stdout(&o).contains("has been deprecated since SQL Server 2005")
            || stderr(&o).contains("has been deprecated since SQL Server 2005"),
        "{}{}",
        stdout(&o),
        stderr(&o)
    );
}

/// `git ls-tree --name-only` C-quotes any path outside ASCII with
/// `core.quotePath` at its default — measured: `schéma/dbo.t.yml` comes back
/// as `"sch\303\251ma/dbo.t.yml"`, and `git show <rev>:<that>` answers
/// `fatal: path ... does not exist`. So every historical read of a
/// declaration under such a path failed, on a repository that is perfectly
/// well formed (DECISIONS 180).
#[test]
fn a_declaration_under_a_non_ascii_path_is_readable_at_a_revision() {
    let d = Demo::new("unicodepath");
    std::fs::remove_file(d.dir.join("schema/dbo.t.yml")).ok();
    let file = d.dir.join("schema").join("dbo.té.yml");
    std::fs::write(&file, "table: dbo.te\ncolumns:\n  id: {type: int}\n").unwrap();
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();

    // Something has to have changed, or neither command reads the old tree
    // at all and the bug hides behind the short circuit.
    std::fs::write(
        &file,
        "table: dbo.te\ncolumns:\n  id: {type: int}\n  note: {type: nvarchar(50)}\n",
    )
    .unwrap();
    assert_eq!(code(&d.run(&["plan"])), 0);

    // The baseline is that revision's declarations. Skipped, it is *empty* —
    // and an empty baseline is not an error: the plan reports every table as
    // newly created and exits 0, which is the silence this codebase exists to
    // refuse (absent, empty and unreadable are three different things).
    let o = d.run(&["plan"]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    let out = format!("{}{}", stdout(&o), stderr(&o));
    assert!(!out.contains("baseline is empty"), "{out}");
    assert!(!out.contains("0 objects"), "{out}");
    // The revision holds the table, so the plan against it is the one column
    // that was added — not a `CREATE TABLE`.
    assert!(out.contains("note"), "{out}");
    assert!(!out.contains("create table"), "{out}");

    // And `validate --since` copies the same listing out to a scratch
    // directory: the second reader, and it had the same bug. Skipped there,
    // the revision looks empty and every object reads as changed.
    let o = d.run(&["validate", "--since", "HEAD"]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
}

#[test]
fn validate_since_evaluates_only_what_changed() {
    let d = Demo::new("policysince");
    std::fs::write(
        d.dir.join("pbps.yml"),
        "dialect: mssql\npolicies:\n  rules:\n    naming.table: {severity: error, pattern: \"[a-z_]+\"}\n",
    )
    .unwrap();
    d.table("table: dbo.OldTable\ncolumns:\n  id: {type: int}\n");
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();

    // Untouched since HEAD: nothing is evaluated, though the name fails the rule.
    assert_eq!(code(&d.run(&["validate"])), FINDING, "the rule does fail");
    let o = d.run(&["validate", "--since", "HEAD"]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));

    // A new table is changed.
    std::fs::write(
        d.dir.join("schema").join("dbo.NewTable.yml"),
        "table: dbo.NewTable\ncolumns:\n  id: {type: int}\n",
    )
    .unwrap();
    assert_eq!(code(&d.run(&["plan"])), 0);
    let o = d.run(&["validate", "--since", "HEAD", "--format", "json"]);
    assert_eq!(code(&o), FINDING);
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    let messages: Vec<&str> = v["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["message"].as_str().unwrap())
        .collect();
    assert_eq!(messages.len(), 1, "{v}");
    assert!(messages[0].contains("NewTable"), "{v}");

    // A table changed in content only — same uid, same name, same columns,
    // one type widened — is the object the revision touched, and identity
    // alone never saw it: `--since` accepted an error-level rule on it. (A
    // new column would mint a uid and count as identity; a type does not.)
    d.commit();
    let o = d.run(&["validate", "--since", "HEAD"]);
    assert_eq!(
        code(&o),
        0,
        "committed: nothing changed since HEAD {}",
        stderr(&o)
    );
    d.table("table: dbo.OldTable\ncolumns:\n  id: {type: bigint}\n");
    assert_eq!(code(&d.run(&["plan"])), 0);
    let o = d.run(&["validate", "--since", "HEAD", "--format", "json"]);
    assert_eq!(code(&o), FINDING, "{}{}", stdout(&o), stderr(&o));
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    let messages: Vec<&str> = v["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["message"].as_str().unwrap())
        .collect();
    assert_eq!(messages.len(), 1, "{v}");
    assert!(messages[0].contains("OldTable"), "{v}");
}

/// A plan that **creates** a table with a foreign key, applied for real.
///
/// The gap this fills: no test here ever applied one, and the apply guard got
/// a created table's shape wrong twice in two commits because of it. The
/// differ takes the foreign keys out of the `CREATE` payload and emits them
/// as changes of their own, so the payload alone is not what the table will
/// hold — and a guard that compares against the payload refuses the plan's
/// own key (DECISIONS 181, 182).
#[test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
fn a_created_table_with_a_foreign_key_applies() {
    let Ok(server) = std::env::var("PBPS_TEST_DB") else {
        panic!("PBPS_TEST_DB is not set");
    };
    let own = OwnDatabase::new(&server, "newfk");
    let connection = own.connection().to_owned();

    let d = Demo::new("newfk");
    d.table("table: dbo.t\ncolumns:\n  id: {type: int, nullable: false}\nprimary_key: {name: pk_t, columns: [id]}\n");
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();
    let o = d.run(&["bootstrap", "--db", &connection]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));

    // A new table that references the one already there, and a second one
    // that references *it* — a foreign key between two tables this same plan
    // creates, which is why the differ splits them out at all.
    std::fs::write(
        d.dir.join("schema/dbo.child.yml"),
        "table: dbo.child\ncolumns:\n  id: {type: int, nullable: false}\n  t_id: {type: int}\n  code: {type: varchar(20)}\n  note: {type: nvarchar(50)}\nprimary_key: {name: pk_child, columns: [id]}\nunique:\n  uq_child_code: [code]\nindexes:\n  ix_child_t:\n    columns: [t_id]\n    include: [note]\nforeign_keys:\n  fk_child_t:\n    columns: [t_id]\n    references: dbo.t(id)\n",
    )
    .unwrap();
    std::fs::write(
        d.dir.join("schema/dbo.grand.yml"),
        "table: dbo.grand\ncolumns:\n  id:\n    type: int\n    nullable: false\n    identity: [1, 1]\n  child_id: {type: int}\n  amount: {type: \"decimal(18,2)\"}\n  code: {type: char(3)}\n  stamp: {type: datetime2(3)}\n  body: {type: nvarchar(max)}\n  blob: {type: varbinary(16)}\n  bare_dec: {type: decimal}\n  bare_char: {type: char}\n  bare_float: {type: float}\n  bare_nv: {type: nvarchar}\n  flag: {type: bit, nullable: false, default: \"0\"}\nprimary_key: {name: pk_grand, columns: [id]}\nforeign_keys:\n  fk_grand_child:\n    columns: [child_id]\n    references: dbo.child(id)\n    on_delete: cascade\n",
    )
    .unwrap();
    // Offline first, to mint the identities a deployment plan is pinned to.
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();

    let plan = d.dir.join("plan.json");
    let o = d.run(&["plan", "--db", &connection, "--out", plan.to_str().unwrap()]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    let o = d.run(&[
        "apply",
        "--db",
        &connection,
        "--plan",
        plan.to_str().unwrap(),
        "--checksum",
        &plan_checksum(&plan),
        // A new foreign key is `constraint` risk: it can refuse rows.
        "--allow",
        "constraint",
    ]);
    assert_eq!(
        code(&o),
        0,
        "the plan's own foreign key must not read as movement: {}{}",
        stdout(&o),
        stderr(&o)
    );

    // And the environment it recorded is the one it left: no drift.
    let o = d.run(&["verify", "--db", &connection]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
}

/// A plan that **reshapes a table already there**, applied for real: a column
/// added with a bare type and a default, one retyped, one loosened, one given
/// a default, the primary key replaced by an unnamed one, and a unique, an
/// index and a foreign key added.
///
/// The gap this fills is the mirror of the created-table test above. Every one
/// of these is a change the apply guard holds to the plan's own definition
/// once the plan has run (DECISIONS 189), and the comparison is against the
/// engine's read-back — `decimal` stored as `decimal(18,0)`, a default `0` as
/// `((0))`, an unnamed key as `PK__t__…`. Only the engine can say the guard
/// is not refusing its own plan, and before this no live plan added a column,
/// a key, a unique, an index or a foreign key to an existing table at all.
#[test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
fn a_plan_that_reshapes_an_existing_table_applies() {
    let Ok(server) = std::env::var("PBPS_TEST_DB") else {
        panic!("PBPS_TEST_DB is not set");
    };
    let own = OwnDatabase::new(&server, "reshape");
    let connection = own.connection().to_owned();

    let d = Demo::new("reshape");
    std::fs::write(
        d.dir.join("schema/dbo.p.yml"),
        "table: dbo.p\ncolumns:\n  id: {type: int, nullable: false}\nprimary_key: {name: pk_p, columns: [id]}\n",
    )
    .unwrap();
    d.table(
        "table: dbo.t\ncolumns:\n  code: {type: varchar(20), nullable: false}\n  region: {type: varchar(10), nullable: false}\n  flag: {type: bit, nullable: false}\n  note: {type: nvarchar(50)}\nprimary_key: {name: pk_t, columns: [code]}\n",
    );
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();
    let o = d.run(&["bootstrap", "--db", &connection]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));

    // The same table, reshaped in every way a plan can reshape one without
    // dropping a column or a table. `code` keeps its type: it carries the old
    // key, and the engine refuses to retype a key column under its constraint.
    //
    // The key is *replaced*, which is two changes and not one (DECISIONS 270):
    // `pk_t` is dropped and the new key added, at opposite ends of the plan.
    // So this plan is `destructive` as well as `constraint`, and the `--allow`
    // below says both — the old key really does go, and a gate told only about
    // the addition was told half of it.
    d.table(
        "table: dbo.t\ncolumns:\n  code: {type: varchar(20), nullable: false}\n  region: {type: varchar(10), nullable: false}\n  flag: {type: bit}\n  note: {type: nvarchar(100), default: \"N''\"}\n  amount: {type: decimal, nullable: false, default: \"0\"}\n  p_id: {type: int}\nprimary_key: [code, region]\nunique:\n  uq_t_note: [note]\nindexes:\n  ix_t_p:\n    columns: [p_id, region desc]\n    include: [note]\nforeign_keys:\n  fk_t_p:\n    columns: [p_id]\n    references: dbo.p(id)\n    on_delete: cascade\n",
    );
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();

    let plan = d.dir.join("plan.json");
    let o = d.run(&["plan", "--db", &connection, "--out", plan.to_str().unwrap()]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    // The plan holds every shape this test is about, or it proves nothing.
    let planned = std::fs::read_to_string(&plan).unwrap();
    for op in [
        "add_column",
        "alter_column_type",
        "alter_column_nullability",
        "alter_column_default",
        "set_primary_key",
        "add_unique",
        "add_index",
        "add_foreign_key",
    ] {
        assert!(
            planned.contains(&format!("\"op\":\"{op}\""))
                || planned.contains(&format!("\"op\": \"{op}\"")),
            "the plan must carry `{op}`: {planned}"
        );
    }
    let o = d.run(&[
        "apply",
        "--db",
        &connection,
        "--plan",
        plan.to_str().unwrap(),
        "--checksum",
        &plan_checksum(&plan),
        // The new key, the unique and the foreign key are `constraint` risk;
        // the old key's drop is `destructive`.
        "--allow",
        "constraint,destructive",
    ]);
    assert_eq!(
        code(&o),
        0,
        "the plan's own definitions must not read as movement: {}{}",
        stdout(&o),
        stderr(&o)
    );

    // And the environment it recorded is the one it left: no drift.
    let o = d.run(&["verify", "--db", &connection]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
}

/// A column that **changes type and replaces its default** in one plan,
/// applied for real.
///
/// The ordering that makes this work is three phases — the old default out,
/// the type changed, the new default in (DECISIONS 271) — and it is the first
/// plan in which one column carries *two* promises about one field: `to: None`
/// from the drop and `to: Some(_)` from the set. A guard that collected both
/// and held the closing read to each would refuse every such plan after
/// applying it, which is DECISIONS 169's shape one field along.
///
/// Only the engine can say the guard is not refusing its own plan.
#[test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
fn a_retyped_column_that_also_replaces_its_default_applies() {
    let Ok(server) = std::env::var("PBPS_TEST_DB") else {
        panic!("PBPS_TEST_DB is not set");
    };
    let own = OwnDatabase::new(&server, "retypedefault");
    let connection = own.connection().to_owned();

    let d = Demo::new("retypedefault");
    d.table(
        "table: dbo.t\ncolumns:\n  id: {type: int, nullable: false}\n  n: {type: int, nullable: false, default: \"0\"}\nprimary_key: {name: pk_t, columns: [id]}\n",
    );
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();
    let o = d.run(&["bootstrap", "--db", &connection]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));

    // The same column, a wider type and a different default.
    d.table(
        "table: dbo.t\ncolumns:\n  id: {type: int, nullable: false}\n  n: {type: bigint, nullable: false, default: \"1\"}\nprimary_key: {name: pk_t, columns: [id]}\n",
    );
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();

    let plan = d.dir.join("plan.json");
    let o = d.run(&["plan", "--db", &connection, "--out", plan.to_str().unwrap()]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    // Two default changes and a type change, or the test proves nothing: the
    // split is what puts two promises on one field.
    let planned = std::fs::read_to_string(&plan).unwrap();
    assert_eq!(
        planned.matches("alter_column_default").count(),
        2,
        "the retype has to split the default in two: {planned}"
    );
    assert!(
        planned.contains("alter_column_type"),
        "and the type change stands between them: {planned}"
    );

    let o = d.run(&[
        "apply",
        "--db",
        &connection,
        "--plan",
        plan.to_str().unwrap(),
        "--checksum",
        &plan_checksum(&plan),
        // Dropping the old default is `destructive`.
        "--allow",
        "constraint,destructive",
    ]);
    assert_eq!(
        code(&o),
        0,
        "the plan's own default must not read as movement: {}{}",
        stdout(&o),
        stderr(&o)
    );

    // And the environment it recorded is the one it left: no drift.
    let o = d.run(&["verify", "--db", &connection]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
}

/// A plan that returns a declared cell to its column's default, applied for
/// real. The guard holds such a cell to *being* at its default at the closing
/// read, which is a claim about how the engine reads it back: the row reader
/// asks the engine to confirm a literal default and omits the cell where it
/// does (DECISIONS 191). Only the engine can say the guard is not refusing its
/// own plan, and before this no live plan set a cell to `DEFAULT` at all.
#[test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
fn a_cell_returned_to_its_default_applies() {
    let Ok(server) = std::env::var("PBPS_TEST_DB") else {
        panic!("PBPS_TEST_DB is not set");
    };
    let own = OwnDatabase::new(&server, "todefault");
    let connection = own.connection().to_owned();

    let d = Demo::new("todefault");
    let declared = |label: &str| {
        format!(
            "table: dbo.t\ncolumns:\n  code: {{type: varchar(20), nullable: false}}\n  \
             label: {{type: nvarchar(50), nullable: false, default: \"'Unlabelled'\"}}\n  \
             tag: {{type: uniqueidentifier, nullable: false, default: \"NEWID()\"}}\n\
             primary_key: {{name: pk_t, columns: [code]}}\ndata:\n  mode: exact\n  rows:\n    \
             a: {label}\n    b: {{}}\n"
        )
    };
    d.table(&declared("{label: Custom}"));
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();
    let o = d.run(&["bootstrap", "--db", &connection]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));

    // The declaration stops spelling `label`: the plan sets it to DEFAULT.
    // `tag` was left to `NEWID()` throughout, which the engine cannot confirm
    // and reads back as a value on every read.
    d.table(&declared("{}"));
    d.commit();
    let plan = d.dir.join("plan.json");
    let o = d.run(&["plan", "--db", &connection, "--out", plan.to_str().unwrap()]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    let planned = std::fs::read_to_string(&plan).unwrap();
    assert!(
        planned.contains("\"op\":\"update_row\"") || planned.contains("\"op\": \"update_row\""),
        "the plan must carry the update: {planned}"
    );
    let o = d.run(&[
        "apply",
        "--db",
        &connection,
        "--plan",
        plan.to_str().unwrap(),
        "--checksum",
        &plan_checksum(&plan),
        "--allow",
        "data-update",
    ]);
    assert_eq!(
        code(&o),
        0,
        "a cell at its default must not read as a value: {}{}",
        stdout(&o),
        stderr(&o)
    );
    let o = d.run(&["verify", "--db", &connection]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
}

/// `apply` records the database read back, not the plan applied to the old
/// state — so a change another session makes while the plan is running would
/// be written down as this plan's own result, and every later `verify` would
/// call it clean (DECISIONS 150).
///
/// Staged with an `AFTER INSERT` trigger, because that is the one shape a test
/// can time exactly: it fires inside the apply's own transaction, between the
/// baseline read and the read-back, which is precisely the window. What it
/// does — putting a row into a *different* declared table — is something no
/// statement of the plan asks for, and nothing else in the run would notice:
/// the pinned checksum was answered before the statements, and the per-row
/// postconditions only speak for the rows the plan itself writes.
#[test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
fn a_change_that_lands_during_an_apply_is_not_recorded_as_the_plan_s_own() {
    let Ok(server) = std::env::var("PBPS_TEST_DB") else {
        panic!("PBPS_TEST_DB is not set");
    };
    let own = OwnDatabase::new(&server, "during");
    let name = own.name().to_owned();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let sql = |sql: &str| {
        rt.block_on(async {
            let mut c = connect_live(&server).await.expect("connect");
            c.execute(&format!("USE [{name}]; {sql}")).await.expect(sql);
        })
    };
    let connection = own.connection().to_owned();

    let d = Demo::new("apply-during");
    d.table(
        "table: dbo.t
columns:
  code: {type: varchar(20), nullable: false}
  note: {type: nvarchar(50)}
primary_key: {name: pk_t, columns: [code]}
data:
  mode: exact
  rows:
    first: {note: kept}
",
    );
    std::fs::write(
        d.dir.join("schema/dbo.other.yml"),
        "table: dbo.other
columns:
  code: {type: varchar(20), nullable: false}
primary_key: {name: pk_other, columns: [code]}
data:
  mode: exact
  rows:
    kept: {}
",
    )
    .unwrap();
    let role = |grants: &str| format!("role: app\ngrants:\n  schema::dbo: [{grants}]\n");
    std::fs::write(d.dir.join("schema/app.yml"), role("select")).unwrap();
    // Offline first, to mint the identities `bootstrap` insists on.
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();
    let o = d.run(&["bootstrap", "--db", &connection]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    assert_eq!(code(&d.run(&["verify", "--db", &connection])), 0);

    // The other session, wound up to go off in the middle of the apply.
    // Through `EXEC`, because `CREATE TRIGGER` has to be first in its batch
    // and this connection has just said `USE`.
    //
    // It writes into a *different* declared table, and below the same test
    // runs again with a trigger that writes another row of the *same* table —
    // the shape a whole-table exemption would let through, since the
    // statement's own postcondition speaks only for the row the plan named
    // (DECISIONS 153).
    sql("EXEC(N'CREATE TRIGGER dbo.trg_t ON dbo.t AFTER INSERT AS \
         SET NOCOUNT ON; INSERT INTO dbo.other (code) VALUES (''rogue'');');");

    // A revision that touches `dbo.t` and says nothing at all about
    // `dbo.other`.
    d.table(
        "table: dbo.t
columns:
  code: {type: varchar(20), nullable: false}
  note: {type: nvarchar(50)}
primary_key: {name: pk_t, columns: [code]}
data:
  mode: exact
  rows:
    first: {note: kept}
    second: {note: new}
",
    );
    d.commit();
    let plan = d.dir.join("plan.json");
    let o = d.run(&["plan", "--db", &connection, "--out", plan.to_str().unwrap()]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));

    let o = d.run(&[
        "apply",
        "--db",
        &connection,
        "--plan",
        plan.to_str().unwrap(),
        "--checksum",
        &plan_checksum(&plan),
        "--allow",
        "data-update,data-delete",
    ]);
    let err = format!("{}{}", stdout(&o), stderr(&o));
    assert_ne!(code(&o), 0, "the apply must not record it: {err}");
    assert!(
        err.contains("dbo.other"),
        "the refusal must name what moved: {err}"
    );
    // And the remedy it names is the transactional one, and only that: a
    // staged refusal used to carry this sentence too, one line above
    // "nothing was rolled back" (DECISIONS 190).
    assert!(err.contains("the transaction was rolled back"), "{err}");
    assert!(!err.contains("nothing was rolled back"), "{err}");
    assert!(err.contains("rolled back"), "{err}");

    // And nothing of the plan stayed: not its own row, and not the trigger's.
    let rows = |table: &str| {
        rt.block_on(async {
            let mut c = connect_live(&connection).await.expect("connect");
            let r = c
                .query(&format!("SELECT COUNT(*) FROM {table};"))
                .await
                .expect("count");
            r[0].try_get_at::<i32>(0).unwrap().unwrap()
        })
    };
    assert_eq!(rows("dbo.t"), 1, "the plan's insert must have rolled back");
    assert_eq!(rows("dbo.other"), 1, "the trigger's row must have gone too");
    // The ledger says what it said before — the apply recorded nothing, so
    // the environment still matches the state bootstrap wrote — and the
    // declarations still ask for the row a plan would put there. Both halves
    // matter: a recorded state is what `verify` measures against, and had the
    // read-back been written down, this environment would have been declared
    // clean against a table holding a row nobody declared.
    let o = d.run(&["verify", "--db", &connection]);
    assert_eq!(
        code(&o),
        0,
        "the recorded state must be untouched: {}{}",
        stdout(&o),
        stderr(&o)
    );
    let o = d.run(&["plan", "--db", &connection]);
    assert!(
        stdout(&o).contains("row second"),
        "the plan is still to be applied: {}{}",
        stdout(&o),
        stderr(&o)
    );

    // The same again, with the trigger reaching a different row of the table
    // the plan *is* writing to. The plan names `dbo.t`, so exempting the
    // table would exempt this; the row it corrupts is one no statement of the
    // plan speaks for.
    sql("DROP TRIGGER dbo.trg_t;");
    sql("EXEC(N'CREATE TRIGGER dbo.trg_t ON dbo.t AFTER INSERT AS \
         SET NOCOUNT ON; UPDATE dbo.t SET note = N''corrupted'' WHERE code = ''first'';');");
    let o = d.run(&[
        "apply",
        "--db",
        &connection,
        "--plan",
        plan.to_str().unwrap(),
        "--checksum",
        &plan_checksum(&plan),
        "--allow",
        "data-update,data-delete",
    ]);
    let err = format!("{}{}", stdout(&o), stderr(&o));
    assert_ne!(code(&o), 0, "the apply must not record it: {err}");
    assert!(
        err.contains("row `first`"),
        "the refusal must name the row the trigger reached: {err}"
    );
    assert_eq!(rows("dbo.t"), 1, "the plan's insert must have rolled back");
    let untouched: i32 = rt.block_on(async {
        let mut c = connect_live(&connection).await.expect("connect");
        let r = c
            .query("SELECT COUNT(*) FROM dbo.t WHERE code = 'first' AND note = N'kept';")
            .await
            .expect("count");
        r[0].try_get_at(0).unwrap().unwrap()
    });
    assert_eq!(
        untouched, 1,
        "the trigger's write must have rolled back too"
    );

    // And once more on the other half of the model: a trigger that revokes a
    // grant the plan leaves alone, on a role the plan *does* touch. Exempting
    // the whole role saw nothing, exactly as exempting the whole table did
    // (DECISIONS 156). `REVOKE` inside an `AFTER INSERT` trigger was measured
    // to work, which is what makes this stageable at all.
    sql("DROP TRIGGER dbo.trg_t;");
    sql("EXEC(N'CREATE TRIGGER dbo.trg_t ON dbo.t AFTER INSERT AS \
         SET NOCOUNT ON; REVOKE SELECT ON SCHEMA::dbo TO app;');");
    // The revision now also widens the role, so the plan names it.
    std::fs::write(d.dir.join("schema/app.yml"), role("select, insert")).unwrap();
    d.commit();
    let plan = d.dir.join("plan2.json");
    let o = d.run(&["plan", "--db", &connection, "--out", plan.to_str().unwrap()]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    let o = d.run(&[
        "apply",
        "--db",
        &connection,
        "--plan",
        plan.to_str().unwrap(),
        "--checksum",
        &plan_checksum(&plan),
        "--allow",
        "data-update,data-delete",
    ]);
    let err = format!("{}{}", stdout(&o), stderr(&o));
    assert_ne!(code(&o), 0, "the apply must not record it: {err}");
    assert!(
        err.contains("role app"),
        "the refusal must name the role whose grant moved: {err}"
    );
    // Rolled back whole: the grant the trigger took is back, and the grant the
    // plan wanted to add never landed.
    let permissions: i32 = rt.block_on(async {
        let mut c = connect_live(&connection).await.expect("connect");
        let r = c
            .query(
                "SELECT COUNT(*) FROM sys.database_permissions p \
                 JOIN sys.database_principals r ON r.principal_id = p.grantee_principal_id \
                 WHERE r.name = 'app' AND p.permission_name = 'SELECT';",
            )
            .await
            .expect("count");
        r[0].try_get_at::<i32>(0).unwrap().unwrap()
    });
    assert_eq!(permissions, 1, "the trigger's revoke must have rolled back");
}

/// A plan a policy refuses writes nothing at all — the identity file included.
///
/// ADR-0008 says an `error` refuses to produce the plan before any file is
/// written, and the identity file is a file. Minting a uid and then refusing
/// left the identity file changed for a plan that does not exist, so the next
/// run compared against identities no reviewed plan ever used (DECISIONS 154).
#[test]
fn a_policy_refusal_leaves_the_identity_file_alone() {
    let d = Demo::new("policyids");
    d.table("table: dbo.t\ncolumns:\n  note: {type: nvarchar(100)}\n");
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();
    let before = crate::idtree::text(&d.dir);

    // One revision that both narrows a column — which the rule below refuses —
    // and adds a table, which is what mints a new uid.
    d.table("table: dbo.t\ncolumns:\n  note: {type: nvarchar(50)}\n");
    std::fs::write(
        d.dir.join("schema/dbo.u.yml"),
        "table: dbo.u\ncolumns:\n  id: {type: int}\n",
    )
    .unwrap();
    std::fs::write(
        d.dir.join("pbps.yml"),
        "dialect: mssql\npolicies:\n  rules:\n    change.narrowing-on-data: error\n",
    )
    .unwrap();

    let o = d.run(&["plan", "--format", "json"]);
    assert_eq!(code(&o), FINDING, "{}{}", stdout(&o), stderr(&o));
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert!(
        v["findings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["id"] == "change.narrowing-on-data" && f["severity"] == "error"),
        "{v}"
    );

    let after = crate::idtree::text(&d.dir);
    assert_eq!(
        before, after,
        "a refused plan must leave the identity file as it found it"
    );
    assert!(!after.contains("dbo.u"), "{after}");

    // And with the rule at its default the same revision goes through, so the
    // guard above is about the refusal and not about the write being broken.
    std::fs::write(d.dir.join("pbps.yml"), "dialect: mssql\n").unwrap();
    assert_eq!(code(&d.run(&["plan"])), 0);
    let after = crate::idtree::text(&d.dir);
    assert!(after.contains("dbo.u"), "{after}");
}

/// A revision that moved `schema_dir` is read at the paths *it* used.
///
/// The historical tree is listed at today's `schema_dir` and the identity file
/// read from today's `ids_file`, so a revision that kept them elsewhere read
/// as an empty baseline: `plan` proposes creating the whole schema, and
/// `validate --since` marks every object changed — failing a gradual-adoption
/// policy on declarations nobody touched (DECISIONS 155).
#[test]
fn a_baseline_is_read_at_the_paths_its_own_revision_used() {
    let d = Demo::new("movedpaths");
    // The first revision keeps its declarations *nested*, which is the shape
    // that matters below: when the whole `legacy/` tree is gone, a path
    // conversion that asks git about the historical directory has to run it
    // inside a parent that does not exist either (DECISIONS 166).
    std::fs::create_dir_all(d.dir.join("legacy/schema")).unwrap();
    std::fs::write(
        d.dir.join("legacy/schema/dbo.t.yml"),
        "table: dbo.t\ncolumns:\n  note: {type: nvarchar(100)}\n",
    )
    .unwrap();
    std::fs::write(
        d.dir.join("pbps.yml"),
        "dialect: mssql\nschema_dir: legacy/schema\nids_dir: legacy/ids\n",
    )
    .unwrap();
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();

    // The second moves them, and says so in its own `pbps.yml`.
    std::fs::create_dir_all(d.dir.join("db/tables")).unwrap();
    std::fs::rename(
        d.dir.join("legacy/schema/dbo.t.yml"),
        d.dir.join("db/tables/dbo.t.yml"),
    )
    .unwrap();
    std::fs::rename(d.dir.join("legacy/ids"), d.dir.join("db/ids")).unwrap();
    std::fs::write(
        d.dir.join("pbps.yml"),
        "dialect: mssql\nschema_dir: db/tables\nids_dir: db/ids\n",
    )
    .unwrap();

    // Against the previous revision, the only change is where the files live —
    // which is not a schema change at all.
    let o = d.run(&["plan"]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    assert!(
        !stdout(&o).contains("create table"),
        "moving the files is not creating the schema: {}",
        stdout(&o)
    );
    assert!(
        !stderr(&o).contains("the baseline is empty"),
        "the previous revision has declarations, at its own path: {}",
        stderr(&o)
    );

    // Even when the old tree is gone from the working copy entirely — parent
    // directory and all, which is what makes the git question unanswerable.
    std::fs::remove_dir_all(d.dir.join("legacy")).unwrap();
    let o = d.run(&["plan"]);
    assert_eq!(
        code(&o),
        0,
        "the old declarations directory is gone from the working tree: {}{}",
        stdout(&o),
        stderr(&o)
    );
    assert!(!stdout(&o).contains("create table"), "{}", stdout(&o));

    // And `--since` agrees: nothing about `dbo.t` changed, so a rule that
    // would fail it is not evaluated against it.
    d.commit();
    std::fs::write(
        d.dir.join("pbps.yml"),
        "dialect: mssql\nschema_dir: db/tables\nids_dir: db/ids\n\
         policies:\n  rules:\n    naming.table: {severity: error, pattern: \"^x_\"}\n",
    )
    .unwrap();
    let o = d.run(&["validate", "--since", "HEAD~1"]);
    assert_eq!(
        code(&o),
        0,
        "a table the revision did not touch must not be judged: {}{}",
        stdout(&o),
        stderr(&o)
    );
}

/// CHECK and filtered-index probes must actually count through the CLI apply
/// path. An emitter-only test never reaches the unchecked-probe fallback.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn commented_constraint_probes_count_violations_and_accept_nonviolating_rows() {
    let server = std::env::var("PBPS_TEST_DB").expect("PBPS_TEST_DB is not set");
    for (slug, constraint, failure, repair) in [
        (
            "check203",
            "checks:\n  ck_amount: 'amount >= 0 -- reason'\n",
            "2 rows that violate the new check ck_amount",
            "UPDATE dbo.t SET amount = ABS(amount);",
        ),
        (
            "filter203",
            "indexes:\n  ix_email: {columns: [email], unique: true, where: 'amount < 0 -- reason'}\n",
            "2 rows that would collide under the new unique index ix_email",
            "UPDATE dbo.t SET email = 'b' WHERE id = 2;",
        ),
    ] {
        let db = OwnDatabase::new(&server, slug);
        let connection = db.connection();
        let d = Demo::new(slug);
        let declaration = "table: dbo.t\ncolumns:\n  id: {type: int, nullable: false}\n  amount: {type: int}\n  email: {type: varchar(20)}\nprimary_key: {name: pk_t, columns: [id]}\n";
        d.table(declaration);
        assert_eq!(code(&d.run(&["plan"])), 0);
        d.commit();
        on_server(
            connection,
            "CREATE TABLE dbo.t (id int NOT NULL CONSTRAINT pk_t PRIMARY KEY, amount int, email varchar(20)); \
             INSERT dbo.t VALUES (1, -1, 'a'), (2, -2, 'a'), (3, NULL, 'a'), (4, 5, 'b');",
        );
        let baseline = d.run(&["baseline", "--db", connection, "--reason", "test"]);
        assert_eq!(code(&baseline), 0, "{}", stderr(&baseline));
        d.table(&format!("{declaration}{constraint}"));
        let preview = d.run(&["plan"]);
        assert_eq!(code(&preview), 0, "{}", stderr(&preview));
        let path = d.dir.join("apply.json");
        let apply = || {
            let made = d.run(&["plan", "--db", connection, "--out", path.to_str().unwrap()]);
            assert_eq!(code(&made), 0, "{}", stderr(&made));
            d.run(&[
                "apply",
                "--db",
                connection,
                "--plan",
                path.to_str().unwrap(),
                "--checksum",
                &plan_checksum(&path),
                "--allow",
                "constraint",
            ])
        };
        let refused = apply();
        assert_eq!(
            code(&refused),
            1,
            "{}{}",
            stdout(&refused),
            stderr(&refused)
        );
        assert!(
            stderr(&refused).contains(failure),
            "{}{}",
            stdout(&refused),
            stderr(&refused)
        );
        assert!(
            stderr(&refused).contains("nothing has been changed"),
            "{}",
            stderr(&refused)
        );
        assert!(
            !stderr(&refused).contains("could not check"),
            "{}",
            stderr(&refused)
        );
        on_server(connection, repair);
        let accepted = apply();
        assert_eq!(
            code(&accepted),
            0,
            "{}{}",
            stdout(&accepted),
            stderr(&accepted)
        );
        assert!(
            stdout(&accepted).contains("1 probe(s) passed"),
            "{}",
            stdout(&accepted)
        );
        assert!(
            !stderr(&accepted).contains("could not check"),
            "{}",
            stderr(&accepted)
        );
        // NULL passes a CHECK; duplicates outside the index's filter remain
        // legal. Both survive the successful apply, rather than widening it.
        let verified = d.run(&["verify", "--db", connection]);
        assert_eq!(
            code(&verified),
            0,
            "{}{}",
            stdout(&verified),
            stderr(&verified)
        );
    }
}

#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn commented_default_arrivals_are_counted_before_constraints_are_applied() {
    let server = std::env::var("PBPS_TEST_DB").expect("PBPS_TEST_DB is not set");
    let db = OwnDatabase::new(&server, "defaultprobe203");
    let connection = db.connection();
    let d = Demo::new("default-probe203");
    let declaration = "table: dbo.t\ncolumns:\n  id: {type: int, nullable: false}\n";
    let key = "primary_key: {name: pk_t, columns: [id]}\n";
    d.table(&format!("{declaration}{key}"));
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();
    on_server(
        connection,
        "CREATE TABLE dbo.t (id int NOT NULL CONSTRAINT pk_t PRIMARY KEY); INSERT dbo.t VALUES (1), (2);",
    );
    let baseline = d.run(&["baseline", "--db", connection, "--reason", "test"]);
    assert_eq!(code(&baseline), 0, "{}", stderr(&baseline));
    d.table(&format!("{declaration}  value: {{type: int, nullable: false, default: '7 -- reason'}}\n{key}unique:\n  uq_value: [value]\n"));
    let preview = d.run(&["plan"]);
    assert_eq!(code(&preview), 0, "{}", stderr(&preview));
    let path = d.dir.join("apply.json");
    let apply = || {
        let made = d.run(&["plan", "--db", connection, "--out", path.to_str().unwrap()]);
        assert_eq!(code(&made), 0, "{}", stderr(&made));
        d.run(&[
            "apply",
            "--db",
            connection,
            "--plan",
            path.to_str().unwrap(),
            "--checksum",
            &plan_checksum(&path),
            "--allow",
            "constraint",
        ])
    };
    let refused = apply();
    assert_eq!(
        code(&refused),
        1,
        "{}{}",
        stdout(&refused),
        stderr(&refused)
    );
    assert!(
        stderr(&refused)
            .contains("2 rows that would collide under the new unique constraint uq_value"),
        "{}{}",
        stdout(&refused),
        stderr(&refused)
    );
    assert!(
        !stderr(&refused).contains("could not check"),
        "{}",
        stderr(&refused)
    );
    // One backfilled value is legal: the same commented default must not make
    // a successful query invent a duplicate or disable the probe.
    on_server(connection, "DELETE dbo.t WHERE id = 2;");
    let accepted = apply();
    assert_eq!(
        code(&accepted),
        0,
        "{}{}",
        stdout(&accepted),
        stderr(&accepted)
    );
    assert!(
        stdout(&accepted).contains("1 probe(s) passed"),
        "{}",
        stdout(&accepted)
    );
    assert!(
        !stderr(&accepted).contains("could not check"),
        "{}",
        stderr(&accepted)
    );
    let verified = d.run(&["verify", "--db", connection]);
    assert_eq!(
        code(&verified),
        0,
        "{}{}",
        stdout(&verified),
        stderr(&verified)
    );
}

// ---- SPEC safety invariant repairs ----

#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn deliberately_unbuilt_constraint_is_reported_as_unchecked() {
    let connection = std::env::var("PBPS_TEST_DB").expect("PBPS_TEST_DB is not set");
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let d = Demo::new("unbuilt-probe");
    let declaration = "table: dbo.pbps_unbuilt_probe\ncolumns:\n  code: {type: varchar(20), nullable: false}\nprimary_key: {name: pk_unbuilt_probe, columns: [code]}\n";
    d.table(&format!(
        "{declaration}data:\n  mode: ensure\n  rows: {{}}\n"
    ));
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();
    rt.block_on(async {
        let mut conn = connect_live(&connection).await.unwrap();
        conn.execute(
            "DROP TABLE IF EXISTS dbo.__pbps_lock; DROP TABLE IF EXISTS dbo.__pbps_state; \
             DROP TABLE IF EXISTS dbo.pbps_unbuilt_probe; \
             CREATE TABLE dbo.pbps_unbuilt_probe (code varchar(20) NOT NULL CONSTRAINT pk_unbuilt_probe PRIMARY KEY);"
        ).await.unwrap();
    });
    let baseline = d.run(&["baseline", "--db", &connection, "--reason", "test"]);
    assert_eq!(code(&baseline), 0, "{}", stderr(&baseline));

    for skipped in [false, true] {
        let indexes = if skipped {
            "indexes:\n  ix_ordinary: {columns: [code], unique: true}\n  ix_unchecked: {columns: [code], unique: true, where: 'code IS NOT NULL'}\n"
        } else {
            "indexes:\n  ix_ordinary: {columns: [code], unique: true}\n"
        };
        let rows = if skipped {
            "    next: {}\n"
        } else {
            "    {}\n"
        };
        d.table(&format!(
            "{declaration}{indexes}data:\n  mode: ensure\n  rows:\n{rows}"
        ));
        let preview = d.run(&["plan"]);
        assert_eq!(
            code(&preview),
            0,
            "{}{}",
            stdout(&preview),
            stderr(&preview)
        );
        let path = d.dir.join("apply.json");
        let made = d.run(&["plan", "--db", &connection, "--out", path.to_str().unwrap()]);
        assert_eq!(code(&made), 0, "{}", stderr(&made));
        let applied = d.run(&[
            "apply",
            "--db",
            &connection,
            "--plan",
            path.to_str().unwrap(),
            "--checksum",
            &plan_checksum(&path),
            "--allow",
            "constraint",
        ]);
        assert_eq!(
            code(&applied),
            0,
            "{}{}",
            stdout(&applied),
            stderr(&applied)
        );
        if skipped {
            assert!(
                stderr(&applied).contains("could not check new unique index ix_unchecked"),
                "{}",
                stderr(&applied)
            );
            assert!(
                stdout(&applied).contains("1 probe(s) could not be checked here"),
                "{}",
                stdout(&applied)
            );
            assert!(
                !stdout(&applied).contains("probe(s) passed"),
                "{}",
                stdout(&applied)
            );
        } else {
            assert!(
                stdout(&applied).contains("1 probe(s) passed"),
                "{}",
                stdout(&applied)
            );
            assert!(
                !stdout(&applied).contains("could not be checked"),
                "{}",
                stdout(&applied)
            );
            assert!(
                !stderr(&applied).contains("could not check"),
                "{}",
                stderr(&applied)
            );
        }
    }
    rt.block_on(async {
        let mut conn = connect_live(&connection).await.unwrap();
        conn.execute("DROP TABLE dbo.pbps_unbuilt_probe; DROP TABLE dbo.__pbps_state; DROP TABLE dbo.__pbps_lock;").await.unwrap();
    });
}

/// Recording a baseline or snapshot changes the authoritative state every
/// later plan compares against, so it must respect the deployment lock just as
/// apply does. Otherwise a snapshot can bless the half-built schema between two
/// staged statements.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn snapshot_and_baseline_refuse_a_held_deployment_lock() {
    let connection = std::env::var("PBPS_TEST_DB").expect("PBPS_TEST_DB is not set");
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let d = Demo::new("record-lock");
    d.table("table: dbo.pbps_record_lock\ncolumns:\n  id: {type: int, nullable: false}\n");
    assert_eq!(code(&d.run(&["plan"])), 0);

    rt.block_on(async {
        let mut conn = connect_live(&connection).await.unwrap();
        let _ = conn
            .execute(
                "IF OBJECT_ID(N'dbo.__pbps_lock', N'U') IS NOT NULL DROP TABLE dbo.__pbps_lock;",
            )
            .await;
        let _ = conn
            .execute(
                "IF OBJECT_ID(N'dbo.__pbps_state', N'U') IS NOT NULL DROP TABLE dbo.__pbps_state;",
            )
            .await;
        pbps_mssql::state::lock(&mut conn, "another-deployment")
            .await
            .unwrap();
    });

    for args in [
        vec!["snapshot", "--db", &connection, "--force"],
        vec!["baseline", "--db", &connection, "--reason", "test"],
    ] {
        let o = d.run(&args);
        assert_eq!(code(&o), 1, "{}", stderr(&o));
        assert!(stderr(&o).contains("another-deployment"), "{}", stderr(&o));
    }

    rt.block_on(async {
        let mut conn = connect_live(&connection).await.unwrap();
        pbps_mssql::state::unlock(&mut conn).await.unwrap();
        conn.execute("DROP TABLE dbo.__pbps_lock; DROP TABLE dbo.__pbps_state;")
            .await
            .unwrap();
    });
}

/// A failed preflight is still a deployment attempt: it leaves the schema
/// unchanged, appends a failed ledger row, and sends the same typed attempt-hook
/// shape as success with `outcome: failure`. The legacy success hook must not
/// run for this outcome.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn a_failed_apply_is_audited_and_emitted_to_the_hook() {
    let connection = std::env::var("PBPS_TEST_DB").expect("PBPS_TEST_DB is not set");
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let d = Demo::new("failed-audit");
    let hook_out = d.dir.join("apply-hook.json");
    let legacy_hook_out = d.dir.join("legacy-apply-hook.json");
    std::fs::write(
        d.dir.join("pbps.yml"),
        format!(
            "dialect: mssql\nhooks:\n  on_apply: \"cat > {}\"\n  on_apply_attempt: \"cat > {}\"\n",
            legacy_hook_out.display(),
            hook_out.display(),
        ),
    )
    .unwrap();
    d.table("table: dbo.pbps_failed_audit\ncolumns:\n  id: {type: bigint, nullable: false}\n");
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();

    rt.block_on(async {
        let mut conn = connect_live(&connection).await.unwrap();
        let _ = conn
            .execute("IF OBJECT_ID(N'dbo.__pbps_lock', N'U') IS NOT NULL DROP TABLE dbo.__pbps_lock;")
            .await;
        let _ = conn
            .execute("IF OBJECT_ID(N'dbo.__pbps_state', N'U') IS NOT NULL DROP TABLE dbo.__pbps_state;")
            .await;
        conn.execute(
            "IF OBJECT_ID(N'dbo.pbps_failed_audit', N'U') IS NOT NULL DROP TABLE dbo.pbps_failed_audit; \
             CREATE TABLE dbo.pbps_failed_audit (id bigint NOT NULL); \
             INSERT INTO dbo.pbps_failed_audit (id) VALUES (1);",
        )
        .await
        .unwrap();
    });
    assert_eq!(
        code(&d.run(&["baseline", "--db", &connection, "--reason", "test"])),
        0
    );

    d.table(
        "table: dbo.pbps_failed_audit\ncolumns:\n  id: {type: bigint, nullable: false}\n  required: {type: int, nullable: false}\n",
    );
    assert_eq!(code(&d.run(&["plan"])), 0);
    let plan = d.dir.join("failed.json");
    let made = d.run(&["plan", "--db", &connection, "--out", plan.to_str().unwrap()]);
    assert_eq!(code(&made), 0, "{}", stderr(&made));
    let checksum = plan_checksum(&plan);
    let applied = d.run(&[
        "apply",
        "--db",
        &connection,
        "--plan",
        plan.to_str().unwrap(),
        "--checksum",
        &checksum,
        "--allow",
        "not-null",
    ]);
    assert_eq!(code(&applied), 1, "{}", stdout(&applied));

    rt.block_on(async {
        let mut conn = connect_live(&connection).await.unwrap();
        let latest = pbps_mssql::state::latest(&mut conn)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(latest.snapshot.kind, pbps_model::StateKind::Failed);
        assert_eq!(latest.snapshot.plan_checksum.as_deref(), Some(checksum.as_str()));
        assert!(latest
            .snapshot
            .reason
            .as_ref().map(pbps_model::Text::raw)
            .is_some_and(|r| r.contains("data will not accept")));
        let pulled = pbps_mssql::catalog::introspect(&mut conn).await.unwrap();
        assert!(!pulled.schema.tables[&"dbo.pbps_failed_audit".parse().unwrap()]
            .columns
            .contains_key("required"));
        conn.execute(
            "DROP TABLE dbo.pbps_failed_audit; DROP TABLE dbo.__pbps_lock; DROP TABLE dbo.__pbps_state;",
        )
        .await
        .unwrap();
    });

    let hook: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&hook_out).unwrap()).unwrap();
    assert_eq!(hook["version"], 1, "{hook}");
    assert_eq!(hook["outcome"], "failure", "{hook}");
    assert_eq!(hook["checksum"], checksum, "{hook}");
    assert_eq!(hook["plan_path"], plan.display().to_string(), "{hook}");
    assert!(hook.get("ledger_entry").is_none(), "{hook}");
    assert!(
        !legacy_hook_out.exists(),
        "the success-only on_apply hook ran after a failed apply"
    );
}

/// SQL Server's own driver frame, on the ledger: `tiberius::Error::code()` is
/// a numeric message number (`50000` for an ad hoc `THROW`, `2627` for a
/// constraint, …), never a SQLSTATE — that word belongs to the other engine.
///
/// A second ready-phase round on PR #464 found `crate::engine::ledger_safe_reason`
/// calling every engine's code a SQLSTATE regardless of which one produced it.
/// Measured here on the real driver: a trigger's own `THROW` names a value
/// nobody declared to this tool, the operator's stderr still gets the whole
/// sentence, and the durable ledger keeps the code without calling it
/// something SQL Server never sent (DECISIONS 455).
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn a_triggers_own_throw_is_redacted_without_being_called_a_sqlstate() {
    let connection = std::env::var("PBPS_TEST_DB").expect("PBPS_TEST_DB is not set");
    let own = OwnDatabase::new(&connection, "invariant_mssql_code");
    let db = own.connection().to_owned();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let d = Demo::new("invariant-mssql-code");
    d.table(
        "table: dbo.t\ncolumns:\n  code: {type: varchar(20), nullable: false}\n  \
         label: {type: nvarchar(50), nullable: false}\nprimary_key: {name: pk_t, columns: [code]}\n",
    );
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();
    assert_eq!(code(&d.run(&["bootstrap", "--db", &db])), 0);

    rt.block_on(async {
        let mut conn = connect_live(&db).await.unwrap();
        conn.execute(
            "CREATE TRIGGER reject ON dbo.t AFTER INSERT AS BEGIN \
             THROW 50000, 'rejected: super-secret-mssql-value-167', 1; END",
        )
        .await
        .unwrap();
    });

    d.table(
        "table: dbo.t\ncolumns:\n  code: {type: varchar(20), nullable: false}\n  \
         label: {type: nvarchar(50), nullable: false}\nprimary_key: {name: pk_t, columns: [code]}\n\
         data:\n  mode: exact\n  rows:\n    x: {label: New}\n",
    );
    assert_eq!(code(&d.run(&["plan"])), 0);
    let plan = d.dir.join("invariant-code.json");
    let made = d.run(&["plan", "--db", &db, "--out", plan.to_str().unwrap()]);
    assert_eq!(code(&made), 0, "{}", stderr(&made));
    let checksum = plan_checksum(&plan);
    let applied = d.run(&[
        "apply",
        "--db",
        &db,
        "--plan",
        plan.to_str().unwrap(),
        "--checksum",
        &checksum,
    ]);
    assert_eq!(
        code(&applied),
        1,
        "{}{}",
        stdout(&applied),
        stderr(&applied)
    );
    assert!(
        stderr(&applied).contains("super-secret-mssql-value-167"),
        "the operator, who already holds credentials to this database, still \
         gets the server's own sentence: {}",
        stderr(&applied)
    );

    rt.block_on(async {
        let mut conn = connect_live(&db).await.unwrap();
        let latest = pbps_mssql::state::latest(&mut conn).await.unwrap().unwrap();
        assert_eq!(latest.snapshot.kind, pbps_model::StateKind::Failed);
        let reason = latest
            .snapshot
            .reason
            .as_ref()
            .map(|r| r.raw().to_owned())
            .unwrap_or_default();
        assert!(
            !reason.contains("super-secret-mssql-value-167"),
            "a value nobody declared to this tool must never reach the durable \
             ledger: {reason}"
        );
        assert!(
            reason.contains("50000"),
            "an ad hoc THROW's own message number is not data and should still \
             help an operator reading the ledger later: {reason}"
        );
        assert!(
            !reason.contains("SQLSTATE"),
            "50000 is a SQL Server message number, not a SQLSTATE — that word \
             belongs to the other engine: {reason}"
        );
    });
}

/// SQL Server DDL is transactional, but that guarantee is lost if COMMIT comes
/// before read-back or the success-ledger insert. Force the latter to fail and
/// prove the column addition is rolled back with it.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn a_ledger_failure_rolls_back_the_ddl_it_would_have_recorded() {
    let connection = std::env::var("PBPS_TEST_DB").expect("PBPS_TEST_DB is not set");
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let d = Demo::new("atomic-ledger");
    d.table("table: dbo.pbps_atomic_ledger\ncolumns:\n  id: {type: bigint, nullable: false}\n");
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();

    rt.block_on(async {
        let mut conn = connect_live(&connection).await.unwrap();
        let _ = conn
            .execute("IF OBJECT_ID(N'dbo.pbps_deny_state', N'TR') IS NOT NULL DROP TRIGGER dbo.pbps_deny_state;")
            .await;
        let _ = conn
            .execute("IF OBJECT_ID(N'dbo.__pbps_lock', N'U') IS NOT NULL DROP TABLE dbo.__pbps_lock;")
            .await;
        let _ = conn
            .execute("IF OBJECT_ID(N'dbo.__pbps_state', N'U') IS NOT NULL DROP TABLE dbo.__pbps_state;")
            .await;
        conn.execute(
            "IF OBJECT_ID(N'dbo.pbps_atomic_ledger', N'U') IS NOT NULL DROP TABLE dbo.pbps_atomic_ledger; \
             CREATE TABLE dbo.pbps_atomic_ledger (id bigint NOT NULL);",
        )
        .await
        .unwrap();
    });
    assert_eq!(
        code(&d.run(&["baseline", "--db", &connection, "--reason", "test"])),
        0
    );
    d.table(
        "table: dbo.pbps_atomic_ledger\ncolumns:\n  id: {type: bigint, nullable: false}\n  note: {type: nvarchar(50)}\n",
    );
    assert_eq!(code(&d.run(&["plan"])), 0);
    let plan = d.dir.join("atomic.json");
    assert_eq!(
        code(&d.run(&["plan", "--db", &connection, "--out", plan.to_str().unwrap()])),
        0
    );
    let checksum = plan_checksum(&plan);

    rt.block_on(async {
        let mut conn = connect_live(&connection).await.unwrap();
        conn.execute(
            "CREATE TRIGGER dbo.pbps_deny_state ON dbo.__pbps_state INSTEAD OF INSERT AS \
             BEGIN THROW 51000, 'ledger insert denied by test', 1; END;",
        )
        .await
        .unwrap();
    });
    let applied = d.run(&[
        "apply",
        "--db",
        &connection,
        "--plan",
        plan.to_str().unwrap(),
        "--checksum",
        &checksum,
    ]);
    assert_eq!(code(&applied), 1, "{}", stdout(&applied));

    rt.block_on(async {
        let mut conn = connect_live(&connection).await.unwrap();
        conn.execute("DROP TRIGGER dbo.pbps_deny_state;").await.unwrap();
        let pulled = pbps_mssql::catalog::introspect(&mut conn).await.unwrap();
        assert!(!pulled.schema.tables[&"dbo.pbps_atomic_ledger".parse().unwrap()]
            .columns
            .contains_key("note"));
        let latest = pbps_mssql::state::latest(&mut conn)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(latest.snapshot.kind, pbps_model::StateKind::Baseline);
        conn.execute(
            "DROP TABLE dbo.pbps_atomic_ledger; DROP TABLE dbo.__pbps_lock; DROP TABLE dbo.__pbps_state;",
        )
        .await
        .unwrap();
    });
}

/// Unsupported catalog facts inside a managed table are drift, even when the
/// expressible subset still has the same checksum. A column of an alias type
/// is one; a computed column was one until #1174, and is now ordinary drift
/// in the expressible subset.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn an_unexpressible_column_inside_the_managed_set_is_reported_as_drift() {
    let connection = std::env::var("PBPS_TEST_DB").expect("PBPS_TEST_DB is not set");
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let d = Demo::new("computed-drift");
    let env = format!("PBPS_COMPUTED_{}", std::process::id());
    std::fs::write(
        d.dir.join("pbps.yml"),
        format!("dialect: mssql\nunmanaged: ignore\nenvironments:\n  test:\n    url_env: {env}\n"),
    )
    .unwrap();
    d.table("table: dbo.pbps_computed_drift\ncolumns:\n  id: {type: int, nullable: false}\n");
    assert_eq!(code(&d.run(&["plan"])), 0);

    rt.block_on(async {
        let mut conn = connect_live(&connection).await.unwrap();
        let _ = conn
            .execute("IF OBJECT_ID(N'dbo.__pbps_lock', N'U') IS NOT NULL DROP TABLE dbo.__pbps_lock;")
            .await;
        let _ = conn
            .execute("IF OBJECT_ID(N'dbo.__pbps_state', N'U') IS NOT NULL DROP TABLE dbo.__pbps_state;")
            .await;
        conn.execute(
            "IF OBJECT_ID(N'dbo.pbps_computed_drift', N'U') IS NOT NULL DROP TABLE dbo.pbps_computed_drift; \
             CREATE TABLE dbo.pbps_computed_drift (id int NOT NULL);",
        )
        .await
        .unwrap();
    });
    assert_eq!(
        code(&d.run(&["baseline", "--db", &connection, "--reason", "test"])),
        0
    );
    rt.block_on(async {
        let mut conn = connect_live(&connection).await.unwrap();
        conn.execute(
            "IF TYPE_ID(N'dbo.pbps_drift_type') IS NULL CREATE TYPE dbo.pbps_drift_type FROM int;",
        )
        .await
        .unwrap();
        conn.execute("ALTER TABLE dbo.pbps_computed_drift ADD aliased dbo.pbps_drift_type NULL;")
            .await
            .unwrap();
    });

    let plan = d.dir.join("partial-plan.json");
    let planned = d.run(&["plan", "--db", &connection, "--out", plan.to_str().unwrap()]);
    assert_eq!(code(&planned), 1, "{}", stdout(&planned));
    assert!(
        stderr(&planned).contains("user-defined type"),
        "{}",
        stderr(&planned)
    );
    assert!(!plan.exists(), "a partial connected plan was written");

    let verify = d.run(&["verify", "--db", &connection, "--format", "json"]);
    let report: serde_json::Value = serde_json::from_str(&stdout(&verify)).unwrap();
    assert_eq!(code(&verify), FINDING, "{report}");
    assert!(
        report["data"]["unexpressible"]
            .as_array()
            .is_some_and(|items| items.iter().any(|item| item
                .as_str()
                .is_some_and(|s| s.contains("user-defined type"))))
    );

    let status = Command::new(BIN)
        .arg("--project")
        .arg(&d.dir)
        .args(["status", "--format", "json"])
        .env(&env, &connection)
        .output()
        .unwrap();
    let report: serde_json::Value = serde_json::from_str(&stdout(&status)).unwrap();
    assert_eq!(report["data"][0]["state"], "drift", "{report}");

    // A computed column added by hand is expressible since #1174, and is
    // drift in the subset the state records: still refused.
    rt.block_on(async {
        let mut conn = connect_live(&connection).await.unwrap();
        conn.execute(
            "ALTER TABLE dbo.pbps_computed_drift DROP COLUMN aliased; \
             ALTER TABLE dbo.pbps_computed_drift ADD twice AS (id * 2);",
        )
        .await
        .unwrap();
    });
    let planned = d.run(&["plan", "--db", &connection]);
    assert_eq!(code(&planned), 1, "{}", stdout(&planned));
    assert!(stderr(&planned).contains("drifted"), "{}", stderr(&planned));

    rt.block_on(async {
        let mut conn = connect_live(&connection).await.unwrap();
        conn.execute(
            "DROP TABLE dbo.pbps_computed_drift; DROP TABLE dbo.__pbps_lock; DROP TABLE dbo.__pbps_state; \
             DROP TYPE dbo.pbps_drift_type;",
        )
        .await
        .unwrap();
    });
}

/// A module's `depends_on` annotation disappears with its declaration. Carrying
/// it in the snapshot is what lets a later connected plan still drop the
/// dependent before the dependency.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn connected_planning_keeps_dependencies_for_deleted_modules() {
    let connection = std::env::var("PBPS_TEST_DB").expect("PBPS_TEST_DB is not set");
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let d = Demo::new("deleted-module-deps");
    d.module(
        "dbo.pbps_dep_base.yml",
        "view: dbo.pbps_dep_base\ndefinition: |-\n  SELECT 1 AS id\n",
    );
    d.module(
        "dbo.pbps_dep_leaf.yml",
        "view: dbo.pbps_dep_leaf\ndepends_on: [dbo.pbps_dep_base]\ndefinition: |-\n  SELECT 1 AS id\n",
    );
    assert_eq!(code(&d.run(&["plan"])), 0);

    rt.block_on(async {
        let mut conn = connect_live(&connection).await.unwrap();
        let _ = conn
            .execute(
                "IF OBJECT_ID(N'dbo.pbps_dep_leaf', N'V') IS NOT NULL DROP VIEW dbo.pbps_dep_leaf;",
            )
            .await;
        let _ = conn
            .execute(
                "IF OBJECT_ID(N'dbo.pbps_dep_base', N'V') IS NOT NULL DROP VIEW dbo.pbps_dep_base;",
            )
            .await;
        let _ = conn
            .execute(
                "IF OBJECT_ID(N'dbo.__pbps_lock', N'U') IS NOT NULL DROP TABLE dbo.__pbps_lock;",
            )
            .await;
        let _ = conn
            .execute(
                "IF OBJECT_ID(N'dbo.__pbps_state', N'U') IS NOT NULL DROP TABLE dbo.__pbps_state;",
            )
            .await;
    });
    let boot = d.run(&["bootstrap", "--db", &connection]);
    assert_eq!(code(&boot), 0, "{}", stderr(&boot));
    rt.block_on(async {
        let mut conn = connect_live(&connection).await.unwrap();
        let state = pbps_mssql::state::latest(&mut conn).await.unwrap().unwrap();
        assert_eq!(state.snapshot.object_deps.len(), 1);
    });

    // A surviving module owns its current declaration hints. Reversing the old
    // edge must replace it rather than adding both directions and manufacturing
    // a cycle that falls back to name order.
    d.module(
        "dbo.pbps_dep_base.yml",
        "view: dbo.pbps_dep_base\ndepends_on: [dbo.pbps_dep_leaf]\ndefinition: |-\n  SELECT 2 AS id\n",
    );
    d.module(
        "dbo.pbps_dep_leaf.yml",
        "view: dbo.pbps_dep_leaf\ndefinition: |-\n  SELECT 2 AS id\n",
    );
    let reordered_path = d.dir.join("reordered-modules.json");
    let reordered = d.run(&[
        "plan",
        "--db",
        &connection,
        "--out",
        reordered_path.to_str().unwrap(),
    ]);
    assert_eq!(code(&reordered), 0, "{}", stderr(&reordered));
    let reordered: pbps_model::SavedPlan =
        serde_json::from_str(&std::fs::read_to_string(&reordered_path).unwrap()).unwrap();
    let altered: Vec<String> = reordered
        .changes
        .changes
        .iter()
        .filter(|planned| {
            matches!(
                planned.change,
                pbps_model::Change::Module(pbps_model::ModuleChange::AlterModule { .. })
            )
        })
        .filter_map(|planned| planned.change.module_id().map(|id| id.raw().to_string()))
        .collect();
    assert_eq!(altered, ["dbo.pbps_dep_leaf", "dbo.pbps_dep_base"]);

    std::fs::remove_file(d.dir.join("schema/dbo.pbps_dep_leaf.yml")).unwrap();
    std::fs::remove_file(d.dir.join("schema/dbo.pbps_dep_base.yml")).unwrap();
    let plan_path = d.dir.join("drop-modules.json");
    let planned = d.run(&[
        "plan",
        "--db",
        &connection,
        "--out",
        plan_path.to_str().unwrap(),
    ]);
    assert_eq!(code(&planned), 0, "{}", stderr(&planned));
    let plan: pbps_model::SavedPlan =
        serde_json::from_str(&std::fs::read_to_string(&plan_path).unwrap()).unwrap();
    let dropped: Vec<String> = plan
        .changes
        .changes
        .iter()
        .filter(|planned| {
            matches!(
                planned.change,
                pbps_model::Change::Module(pbps_model::ModuleChange::DropModule { .. })
            )
        })
        .filter_map(|planned| planned.change.module_id().map(|id| id.raw().to_string()))
        .collect();
    assert_eq!(dropped, ["dbo.pbps_dep_leaf", "dbo.pbps_dep_base"]);

    rt.block_on(async {
        let mut conn = connect_live(&connection).await.unwrap();
        conn.execute(
            "DROP VIEW dbo.pbps_dep_leaf; DROP VIEW dbo.pbps_dep_base; \
             DROP TABLE dbo.__pbps_lock; DROP TABLE dbo.__pbps_state;",
        )
        .await
        .unwrap();
    });
}

/// `status` is a report rather than a gate, but it must still reflect the
/// configured unmanaged-object policy instead of silently acting as `ignore`.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn status_reports_the_unmanaged_error_policy() {
    let connection = std::env::var("PBPS_TEST_DB").expect("PBPS_TEST_DB is not set");
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let d = Demo::new("status-unmanaged");
    let env = format!("PBPS_UNMANAGED_{}", std::process::id());
    std::fs::write(
        d.dir.join("pbps.yml"),
        format!("dialect: mssql\nunmanaged: error\nenvironments:\n  test:\n    url_env: {env}\n"),
    )
    .unwrap();
    d.table("table: dbo.pbps_status_managed\ncolumns:\n  id: {type: int, nullable: false}\n");
    assert_eq!(code(&d.run(&["plan"])), 0);

    rt.block_on(async {
        let mut conn = connect_live(&connection).await.unwrap();
        let _ = conn.execute("IF OBJECT_ID(N'dbo.__pbps_lock', N'U') IS NOT NULL DROP TABLE dbo.__pbps_lock;").await;
        let _ = conn.execute("IF OBJECT_ID(N'dbo.__pbps_state', N'U') IS NOT NULL DROP TABLE dbo.__pbps_state;").await;
        conn.execute(
            "IF OBJECT_ID(N'dbo.pbps_status_managed', N'U') IS NOT NULL DROP TABLE dbo.pbps_status_managed; \
             IF OBJECT_ID(N'dbo.pbps_status_unmanaged', N'U') IS NOT NULL DROP TABLE dbo.pbps_status_unmanaged; \
             CREATE TABLE dbo.pbps_status_managed (id int NOT NULL);",
        )
        .await
        .unwrap();
    });
    // Adopt before introducing the object that violates the policy.
    std::fs::write(
        d.dir.join("pbps.yml"),
        format!("dialect: mssql\nunmanaged: ignore\nenvironments:\n  test:\n    url_env: {env}\n"),
    )
    .unwrap();
    assert_eq!(
        code(&d.run(&["baseline", "--db", &connection, "--reason", "test"])),
        0
    );
    std::fs::write(
        d.dir.join("pbps.yml"),
        format!("dialect: mssql\nunmanaged: error\nenvironments:\n  test:\n    url_env: {env}\n"),
    )
    .unwrap();
    rt.block_on(async {
        let mut conn = connect_live(&connection).await.unwrap();
        conn.execute("CREATE TABLE dbo.pbps_status_unmanaged (id int NOT NULL);")
            .await
            .unwrap();
    });

    let status = Command::new(BIN)
        .arg("--project")
        .arg(&d.dir)
        .args(["status", "--format", "json"])
        .env(&env, &connection)
        .output()
        .unwrap();
    assert_eq!(code(&status), 0, "{}", stderr(&status));
    let report: serde_json::Value = serde_json::from_str(&stdout(&status)).unwrap();
    assert_eq!(report["data"][0]["state"], "policy", "{report}");
    assert!(report["findings"].as_array().is_some_and(|findings| {
        findings
            .iter()
            .any(|f| f["id"] == "state.unmanaged-refused")
    }));

    rt.block_on(async {
        let mut conn = connect_live(&connection).await.unwrap();
        conn.execute(
            "DROP TABLE dbo.pbps_status_unmanaged; DROP TABLE dbo.pbps_status_managed; \
             DROP TABLE dbo.__pbps_lock; DROP TABLE dbo.__pbps_state;",
        )
        .await
        .unwrap();
    });
}

/// `verify --format json` prints one envelope and nothing after it, even when
/// `on_drift` prints (#493). The hook still runs, still gets its payload, and a
/// failing one still leaves the drift verdict; its stdout goes to stderr under
/// JSON and stays on stdout for the human report. The strict read the local
/// viewer makes of this stream is `pbps_ui::contract::parse`, asserted here on
/// the exact bytes.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn a_printing_drift_hook_leaves_the_json_envelope_whole() {
    const MARKER: &str = "PBPS-493-HOOK-SAID-THIS";
    let connection = std::env::var("PBPS_TEST_DB").expect("PBPS_TEST_DB is not set");
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let d = Demo::new("drift-hook-stdout");
    let payload = d.dir.join("drift-hook.json");
    let hook = |script: &str| {
        let config = std::fs::read_to_string(d.dir.join("pbps.yml")).unwrap();
        let config = config.split("hooks:").next().unwrap().to_owned();
        std::fs::write(
            d.dir.join("pbps.yml"),
            format!("{config}hooks:\n  on_drift: \"{script}\"\n"),
        )
        .unwrap();
        let _ = std::fs::remove_file(&payload);
    };
    d.table("table: dbo.pbps_hook_stdout\ncolumns:\n  id: {type: int, nullable: false}\n");
    assert_eq!(code(&d.run(&["plan"])), 0);
    rt.block_on(async {
        let mut conn = connect_live(&connection).await.unwrap();
        conn.execute(
            "DROP TABLE IF EXISTS dbo.pbps_hook_stdout; DROP TABLE IF EXISTS dbo.__pbps_lock; \
             DROP TABLE IF EXISTS dbo.__pbps_state; \
             CREATE TABLE dbo.pbps_hook_stdout (id int NOT NULL);",
        )
        .await
        .unwrap();
    });
    assert_eq!(
        code(&d.run(&["baseline", "--db", &connection, "--reason", "test"])),
        0
    );
    let printing = format!("cat > {}; echo {MARKER}", payload.display());

    // No drift: the hook does not run at all.
    hook(&printing);
    let clean = d.run(&["verify", "--db", &connection, "--format", "json"]);
    assert_eq!(code(&clean), 0, "{}", stderr(&clean));
    assert!(!payload.exists(), "on_drift ran without drift");
    assert!(!stdout(&clean).contains(MARKER));

    rt.block_on(async {
        let mut conn = connect_live(&connection).await.unwrap();
        conn.execute("ALTER TABLE dbo.pbps_hook_stdout ADD drifted int NULL;")
            .await
            .unwrap();
    });

    // A printing hook, a quiet one, and one that prints and then fails.
    for (script, fails) in [
        (printing.clone(), false),
        (format!("cat > {}", payload.display()), false),
        (
            format!("cat > {}; echo {MARKER}; exit 3", payload.display()),
            true,
        ),
    ] {
        hook(&script);
        let verify = d.run(&["verify", "--db", &connection, "--format", "json"]);
        assert_eq!(code(&verify), FINDING, "{script}: {}", stderr(&verify));
        let out = stdout(&verify);
        // One document: `from_str` refuses trailing characters.
        let report: serde_json::Value = serde_json::from_str(&out)
            .unwrap_or_else(|e| panic!("{script}: stdout is not one envelope ({e}): {out}"));
        assert_eq!(report["command"], "verify");
        assert!(!out.contains(MARKER), "{script}: {out}");
        pbps_ui::contract::parse("verify", out.as_bytes(), FINDING)
            .unwrap_or_else(|e| panic!("{script}: the viewer refuses this stream: {e}"));
        // The hook still ran with the drift report, and its words were kept.
        let sent: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&payload).unwrap()).unwrap();
        assert!(sent.to_string().contains("drifted"), "{script}: {sent}");
        assert_eq!(
            stderr(&verify).contains(MARKER),
            script.contains(MARKER),
            "{script}: {}",
            stderr(&verify)
        );
        assert_eq!(
            stderr(&verify).contains("the on_drift hook exited with"),
            fails,
            "{script}: {}",
            stderr(&verify)
        );
    }

    // The human report keeps the hook beside it on stdout, as before.
    hook(&printing);
    let human = d.run(&["verify", "--db", &connection]);
    assert_eq!(code(&human), FINDING, "{}", stderr(&human));
    assert!(stdout(&human).contains(MARKER), "{}", stdout(&human));
    assert!(payload.exists());

    rt.block_on(async {
        let mut conn = connect_live(&connection).await.unwrap();
        conn.execute(
            "DROP TABLE dbo.pbps_hook_stdout; DROP TABLE dbo.__pbps_lock; \
             DROP TABLE dbo.__pbps_state;",
        )
        .await
        .unwrap();
    });
}

/// A module can be present in `sys.objects` while SQL Server withholds its
/// definition. It is still an unmanaged object, so encryption must not turn
/// `unmanaged: error` into an accidental allow-list escape in either estate
/// report. The policy is not drift and therefore must not fire `on_drift`.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn verify_and_status_reject_an_unreadable_unmanaged_module() {
    let connection = std::env::var("PBPS_TEST_DB").expect("PBPS_TEST_DB is not set");
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let d = Demo::new("verify-unreadable-unmanaged");
    let env = format!("PBPS_UNREADABLE_POLICY_{}", std::process::id());
    let drift_hook = d.dir.join("drift-hook.json");
    d.table("table: dbo.pbps_unreadable_policy\ncolumns:\n  id: {type: int, nullable: false}\n");
    assert_eq!(code(&d.run(&["plan"])), 0);

    rt.block_on(async {
        let mut conn = connect_live(&connection).await.unwrap();
        let _ = conn
            .execute(
                "IF OBJECT_ID(N'dbo.[pbps_unreadable.policy_secret]', N'P') IS NOT NULL \
                 DROP PROCEDURE dbo.[pbps_unreadable.policy_secret];",
            )
            .await;
        let _ = conn
            .execute(
                "IF OBJECT_ID(N'dbo.pbps_unreadable_policy', N'U') IS NOT NULL \
                 DROP TABLE dbo.pbps_unreadable_policy;",
            )
            .await;
        let _ = conn
            .execute(
                "IF OBJECT_ID(N'dbo.__pbps_lock', N'U') IS NOT NULL DROP TABLE dbo.__pbps_lock;",
            )
            .await;
        let _ = conn
            .execute(
                "IF OBJECT_ID(N'dbo.__pbps_state', N'U') IS NOT NULL DROP TABLE dbo.__pbps_state;",
            )
            .await;
        conn.execute("CREATE TABLE dbo.pbps_unreadable_policy (id int NOT NULL);")
            .await
            .unwrap();
    });
    // Adopt the managed table before introducing the policy violation.
    assert_eq!(
        code(&d.run(&["baseline", "--db", &connection, "--reason", "test"])),
        0
    );
    std::fs::write(
        d.dir.join("pbps.yml"),
        format!(
            "dialect: mssql\nunmanaged: error\nenvironments:\n  test:\n    url_env: {env}\n\
             hooks:\n  on_drift: \"cat > {}\"\n",
            drift_hook.display()
        ),
    )
    .unwrap();
    rt.block_on(async {
        let mut conn = connect_live(&connection).await.unwrap();
        conn.execute(
            "CREATE PROCEDURE dbo.[pbps_unreadable.policy_secret] WITH ENCRYPTION AS SELECT 1;",
        )
        .await
        .unwrap();
    });

    // Warning policy still has to reach the JSON findings. The catalog cannot
    // put this encrypted procedure in `scoped.unmanaged_modules`, so this pins
    // the separate unreadable inventory all the way through verify's envelope.
    std::fs::write(
        d.dir.join("pbps.yml"),
        format!(
            "dialect: mssql\nunmanaged: warn\nenvironments:\n  test:\n    url_env: {env}\n\
             hooks:\n  on_drift: \"cat > {}\"\n",
            drift_hook.display()
        ),
    )
    .unwrap();
    let warned = d.run(&["verify", "--db", &connection, "--format", "json"]);
    let warned_report: serde_json::Value = serde_json::from_str(&stdout(&warned)).unwrap();
    assert_eq!(code(&warned), 0, "{warned_report}");
    assert!(warned_report["findings"].as_array().is_some_and(|items| {
        items.iter().any(|item| {
            item["id"] == "state.unmanaged"
                && item["message"]
                    .as_str()
                    .is_some_and(|s| s.contains("pbps_unreadable.policy_secret"))
        })
    }));

    std::fs::write(
        d.dir.join("pbps.yml"),
        format!(
            "dialect: mssql\nunmanaged: error\nenvironments:\n  test:\n    url_env: {env}\n\
             hooks:\n  on_drift: \"cat > {}\"\n",
            drift_hook.display()
        ),
    )
    .unwrap();

    let verify = d.run(&["verify", "--db", &connection, "--format", "json"]);
    let report: serde_json::Value = serde_json::from_str(&stdout(&verify)).unwrap();
    assert_eq!(code(&verify), FINDING, "{report}");
    assert!(
        report["findings"]
            .as_array()
            .is_some_and(|items| items.iter().any(|item| {
                item["id"] == "state.unmanaged-refused"
                    && item["message"]
                        .as_str()
                        .is_some_and(|s| s.contains("pbps_unreadable.policy_secret"))
            })),
        "{report}"
    );
    assert!(
        report.get("data").is_none(),
        "policy is not drift: {report}"
    );
    assert!(!drift_hook.exists(), "a policy refusal fired on_drift");

    let status = Command::new(BIN)
        .arg("--project")
        .arg(&d.dir)
        .args(["status", "--format", "json"])
        .env(&env, &connection)
        .output()
        .unwrap();
    assert_eq!(code(&status), 0, "{}", stderr(&status));
    let report: serde_json::Value = serde_json::from_str(&stdout(&status)).unwrap();
    assert_eq!(report["data"][0]["state"], "policy", "{report}");
    assert!(report["findings"].as_array().is_some_and(|findings| {
        findings.iter().any(|finding| {
            finding["id"] == "state.unmanaged-refused"
                && finding["message"]
                    .as_str()
                    .is_some_and(|s| s.contains("pbps_unreadable.policy_secret"))
        })
    }));

    // A separate managed drift must survive beside the policy verdict. The
    // policy-only runs above intentionally have no drift data and no hook;
    // after this catalog change both the completed report and its alert are
    // required.
    rt.block_on(async {
        let mut conn = connect_live(&connection).await.unwrap();
        conn.execute("ALTER TABLE dbo.pbps_unreadable_policy ADD drifted int NULL;")
            .await
            .unwrap();
    });
    let verify = d.run(&["verify", "--db", &connection, "--format", "json"]);
    let report: serde_json::Value = serde_json::from_str(&stdout(&verify)).unwrap();
    assert_eq!(code(&verify), FINDING, "{report}");
    let finding_ids: Vec<&str> = report["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|finding| finding["id"].as_str())
        .collect();
    assert!(finding_ids.contains(&"state.drift"), "{report}");
    assert!(finding_ids.contains(&"state.unmanaged-refused"), "{report}");
    assert!(
        report.get("data").is_some(),
        "drift report was discarded: {report}"
    );
    assert!(drift_hook.exists(), "managed drift did not fire on_drift");

    rt.block_on(async {
        let mut conn = connect_live(&connection).await.unwrap();
        conn.execute(
            "DROP PROCEDURE dbo.[pbps_unreadable.policy_secret]; \
             DROP TABLE dbo.pbps_unreadable_policy; \
             DROP TABLE dbo.__pbps_lock; DROP TABLE dbo.__pbps_state;",
        )
        .await
        .unwrap();
    });
}

/// Rejecting plan B while plan A is interrupted must leave A's checkpoint
/// identity intact. Otherwise a second B attempt can pass the checksum check
/// and use A's progress as its own resume offset.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn a_failed_resume_does_not_relabel_the_interrupted_plan() {
    let connection = std::env::var("PBPS_TEST_DB").expect("PBPS_TEST_DB is not set");
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let d = Demo::new("resume-checksum-audit");
    d.table("table: dbo.pbps_resume_checksum\ncolumns:\n  id: {type: int, nullable: false}\n");
    assert_eq!(code(&d.run(&["plan"])), 0);

    rt.block_on(async {
        let mut conn = connect_live(&connection).await.unwrap();
        let _ = conn
            .execute(
                "IF OBJECT_ID(N'dbo.pbps_plan_b', N'V') IS NOT NULL DROP VIEW dbo.pbps_plan_b;",
            )
            .await;
        let _ = conn
            .execute(
                "IF OBJECT_ID(N'dbo.pbps_resume_checksum', N'U') IS NOT NULL \
                 DROP TABLE dbo.pbps_resume_checksum;",
            )
            .await;
        let _ = conn
            .execute(
                "IF OBJECT_ID(N'dbo.__pbps_lock', N'U') IS NOT NULL DROP TABLE dbo.__pbps_lock;",
            )
            .await;
        let _ = conn
            .execute(
                "IF OBJECT_ID(N'dbo.__pbps_state', N'U') IS NOT NULL DROP TABLE dbo.__pbps_state;",
            )
            .await;
        conn.execute("CREATE TABLE dbo.pbps_resume_checksum (id int NOT NULL);")
            .await
            .unwrap();
    });
    assert_eq!(
        code(&d.run(&["baseline", "--db", &connection, "--reason", "test"])),
        0
    );

    let interrupted_checksum = "a".repeat(64);
    let checkpoint = rt.block_on(async {
        let mut conn = connect_live(&connection).await.unwrap();
        let latest = pbps_mssql::state::latest(&mut conn).await.unwrap().unwrap();
        let mut checkpoint = latest.snapshot;
        checkpoint.kind = pbps_model::StateKind::Staged;
        checkpoint.git_sha = Some("plan-a-revision".into());
        checkpoint.plan_checksum = Some(interrupted_checksum.clone());
        checkpoint.staged = Some(pbps_model::StagedProgress {
            completed: 1,
            total: 2,
            last_statement: "plan A statement 1".into(),
        });
        pbps_mssql::state::record(&mut conn, &checkpoint)
            .await
            .unwrap();
        checkpoint
    });

    let plan_path = d.dir.join("plan-b.json");
    let plan_b = pbps_model::SavedPlan::new(
        pbps_model::PlanOrigin::Database,
        "mssql",
        "2026-09-04T00:00:00Z",
        pbps_model::PlanBaseline {
            time_zone: None,
            description: "interrupted checkpoint".into(),
            checksum: pbps_model::state_checksum(&checkpoint.schema, &checkpoint.ids),
            database_collation: None,
        },
        pbps_model::ChangeSet {
            changes: vec![pbps_model::PlannedChange::new(pbps_model::Change::Module(
                pbps_model::ModuleChange::CreateModule {
                    id: "dbo.pbps_plan_b".parse().unwrap(),
                    module: Box::new(pbps_model::Module {
                        kind: pbps_model::ModuleKind::View,
                        description: None,
                        definition: "SELECT 1 AS id".into(),
                        options: Default::default(),
                    }),
                },
            ))],
        },
        checkpoint.ids.clone(),
    )
    .staged();
    std::fs::write(&plan_path, serde_json::to_string_pretty(&plan_b).unwrap()).unwrap();
    let attempted_checksum = plan_b.wire_fingerprint();
    assert_ne!(attempted_checksum, interrupted_checksum);

    for _ in 0..2 {
        let applied = d.run(&[
            "apply",
            "--db",
            &connection,
            "--plan",
            plan_path.to_str().unwrap(),
            "--checksum",
            &attempted_checksum,
            "--staged",
            "--resume",
        ]);
        assert_eq!(code(&applied), 1, "{}", stdout(&applied));
        assert!(
            stderr(&applied).contains("different plan"),
            "{}",
            stderr(&applied)
        );

        rt.block_on(async {
            let mut conn = connect_live(&connection).await.unwrap();
            let latest = pbps_mssql::state::latest(&mut conn).await.unwrap().unwrap();
            assert_eq!(latest.snapshot.kind, pbps_model::StateKind::Failed);
            assert_eq!(
                latest.snapshot.plan_checksum.as_deref(),
                Some(interrupted_checksum.as_str())
            );
            assert_eq!(
                latest.snapshot.git_sha.as_ref().map(pbps_model::Text::raw),
                Some("plan-a-revision")
            );
            let progress = latest.snapshot.staged.as_ref().unwrap();
            assert_eq!((progress.completed, progress.total), (1, 2));
        });
    }

    rt.block_on(async {
        let mut conn = connect_live(&connection).await.unwrap();
        let pulled = pbps_mssql::catalog::introspect(&mut conn).await.unwrap();
        assert!(
            !pulled
                .schema
                .modules
                .contains_key(&"dbo.pbps_plan_b".parse().unwrap())
        );
        conn.execute(
            "DROP TABLE dbo.pbps_resume_checksum; \
             DROP TABLE dbo.__pbps_lock; DROP TABLE dbo.__pbps_state;",
        )
        .await
        .unwrap();
    });
}

/// DDL and the success row commit before lock cleanup. If DELETE on the lock
/// table fails, the command must surface that cleanup problem while still
/// emitting the successful apply event with its ledger id.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn an_unlock_failure_does_not_relabel_a_successful_apply() {
    let connection = std::env::var("PBPS_TEST_DB").expect("PBPS_TEST_DB is not set");
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let d = Demo::new("unlock-after-success");
    let hook_out = d.dir.join("apply-hook.json");
    let legacy_hook_out = d.dir.join("legacy-apply-hook.json");
    std::fs::write(
        d.dir.join("pbps.yml"),
        format!(
            "dialect: mssql\nunmanaged: ignore\nhooks:\n  on_apply: \"cat > {}\"\n  on_apply_attempt: \"cat > {}\"\n",
            legacy_hook_out.display(),
            hook_out.display(),
        ),
    )
    .unwrap();
    d.table("table: dbo.pbps_unlock_success\ncolumns:\n  id: {type: int, nullable: false}\n");
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();

    rt.block_on(async {
        let mut conn = connect_live(&connection).await.unwrap();
        let _ = conn
            .execute(
                "IF OBJECT_ID(N'dbo.pbps_block_unlock', N'TR') IS NOT NULL \
                 DROP TRIGGER dbo.pbps_block_unlock;",
            )
            .await;
        let _ = pbps_mssql::state::unlock(&mut conn).await;
        let _ = conn
            .execute(
                "IF OBJECT_ID(N'dbo.pbps_unlock_success', N'U') IS NOT NULL \
                 DROP TABLE dbo.pbps_unlock_success;",
            )
            .await;
        let _ = conn
            .execute(
                "IF OBJECT_ID(N'dbo.__pbps_lock', N'U') IS NOT NULL DROP TABLE dbo.__pbps_lock;",
            )
            .await;
        let _ = conn
            .execute(
                "IF OBJECT_ID(N'dbo.__pbps_state', N'U') IS NOT NULL DROP TABLE dbo.__pbps_state;",
            )
            .await;
        conn.execute("CREATE TABLE dbo.pbps_unlock_success (id int NOT NULL);")
            .await
            .unwrap();
    });
    assert_eq!(
        code(&d.run(&["baseline", "--db", &connection, "--reason", "test"])),
        0
    );

    d.table(
        "table: dbo.pbps_unlock_success\ncolumns:\n  id: {type: int, nullable: false}\n  note: {type: nvarchar(20)}\n",
    );
    assert_eq!(code(&d.run(&["plan"])), 0);
    let plan = d.dir.join("unlock-success.json");
    let planned = d.run(&["plan", "--db", &connection, "--out", plan.to_str().unwrap()]);
    assert_eq!(code(&planned), 0, "{}", stderr(&planned));
    let checksum = plan_checksum(&plan);

    rt.block_on(async {
        let mut conn = connect_live(&connection).await.unwrap();
        conn.execute(
            "CREATE TRIGGER dbo.pbps_block_unlock ON dbo.__pbps_lock INSTEAD OF DELETE AS \
             BEGIN THROW 51000, 'unlock denied by test', 1; END;",
        )
        .await
        .unwrap();
    });

    let applied = d.run(&[
        "apply",
        "--db",
        &connection,
        "--plan",
        plan.to_str().unwrap(),
        "--checksum",
        &checksum,
    ]);
    assert_eq!(code(&applied), 1, "cleanup should still fail");
    assert!(stdout(&applied).contains("Applied 1 change(s)"));
    assert!(stderr(&applied).contains("unlock denied by test"));

    let hook: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&hook_out).unwrap()).unwrap();
    assert_eq!(hook["version"], 1, "{hook}");
    assert_eq!(hook["outcome"], "success", "{hook}");
    assert!(hook["ledger_entry"].is_number(), "{hook}");
    assert!(hook.get("error").is_none(), "{hook}");
    assert_eq!(
        std::fs::read_to_string(&legacy_hook_out).unwrap(),
        std::fs::read_to_string(&plan).unwrap(),
        "the legacy on_apply hook must still receive the unchanged plan JSON"
    );

    rt.block_on(async {
        let mut conn = connect_live(&connection).await.unwrap();
        let latest = pbps_mssql::state::latest(&mut conn).await.unwrap().unwrap();
        assert_eq!(latest.snapshot.kind, pbps_model::StateKind::Apply);
        assert_eq!(hook["ledger_entry"], latest.id);
        let pulled = pbps_mssql::catalog::introspect(&mut conn).await.unwrap();
        assert!(
            pulled.schema.tables[&"dbo.pbps_unlock_success".parse().unwrap()]
                .columns
                .contains_key("note")
        );

        conn.execute("DROP TRIGGER dbo.pbps_block_unlock;")
            .await
            .unwrap();
        assert!(pbps_mssql::state::unlock(&mut conn).await.unwrap());
        conn.execute(
            "DROP TABLE dbo.pbps_unlock_success; \
             DROP TABLE dbo.__pbps_lock; DROP TABLE dbo.__pbps_state;",
        )
        .await
        .unwrap();
    });
}

/// Snapshot, baseline and bootstrap all make their ledger entry durable before
/// deleting the deployment lock. If that cleanup fails, reporting only the
/// error makes a retry look appropriate even though it would append another
/// successful entry (and, for bootstrap, repeat already-committed DDL).
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn durable_record_commands_report_success_before_an_unlock_failure() {
    let connection = std::env::var("PBPS_TEST_DB").expect("PBPS_TEST_DB is not set");
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let d = Demo::new("unlock-after-record");
    std::fs::write(
        d.dir.join("pbps.yml"),
        "dialect: mssql\nunmanaged: ignore\n",
    )
    .unwrap();
    d.table("table: dbo.pbps_unlock_record\ncolumns:\n  id: {type: int, nullable: false}\n");
    assert_eq!(code(&d.run(&["plan"])), 0);

    const BLOCK_UNLOCK: &str = "CREATE TRIGGER dbo.pbps_block_unlock ON dbo.__pbps_lock INSTEAD OF DELETE AS \
         BEGIN THROW 51000, 'unlock denied by test', 1; END;";

    rt.block_on(async {
        let mut conn = connect_live(&connection).await.unwrap();
        conn.execute(
            "IF OBJECT_ID(N'dbo.pbps_block_unlock', N'TR') IS NOT NULL \
             DROP TRIGGER dbo.pbps_block_unlock; \
             IF OBJECT_ID(N'dbo.pbps_unlock_record', N'U') IS NOT NULL \
             DROP TABLE dbo.pbps_unlock_record; \
             IF OBJECT_ID(N'dbo.__pbps_lock', N'U') IS NOT NULL DROP TABLE dbo.__pbps_lock; \
             IF OBJECT_ID(N'dbo.__pbps_state', N'U') IS NOT NULL DROP TABLE dbo.__pbps_state; \
             CREATE TABLE dbo.pbps_unlock_record (id int NOT NULL);",
        )
        .await
        .unwrap();
        pbps_mssql::state::lock(&mut conn, "unlock test setup")
            .await
            .unwrap();
        assert!(pbps_mssql::state::unlock(&mut conn).await.unwrap());
        conn.execute(BLOCK_UNLOCK).await.unwrap();
    });

    let baselined = d.run(&[
        "baseline",
        "--db",
        &connection,
        "--reason",
        "unlock regression",
    ]);
    assert_eq!(code(&baselined), 1, "cleanup should still fail");
    assert!(
        stdout(&baselined).contains("Baselined"),
        "{}",
        stdout(&baselined)
    );
    assert!(
        stdout(&baselined).contains("Reason recorded: unlock regression"),
        "{}",
        stdout(&baselined)
    );
    assert!(stderr(&baselined).contains("unlock denied by test"));

    let baseline_id = rt.block_on(async {
        let mut conn = connect_live(&connection).await.unwrap();
        let latest = pbps_mssql::state::latest(&mut conn).await.unwrap().unwrap();
        assert_eq!(latest.snapshot.kind, pbps_model::StateKind::Baseline);
        conn.execute("DROP TRIGGER dbo.pbps_block_unlock;")
            .await
            .unwrap();
        assert!(pbps_mssql::state::unlock(&mut conn).await.unwrap());
        conn.execute(BLOCK_UNLOCK).await.unwrap();
        latest.id
    });

    let snapshotted = d.run(&["snapshot", "--db", &connection, "--force"]);
    assert_eq!(code(&snapshotted), 1, "cleanup should still fail");
    assert!(
        stdout(&snapshotted).contains("Recorded the state"),
        "{}",
        stdout(&snapshotted)
    );
    assert!(stderr(&snapshotted).contains("unlock denied by test"));

    rt.block_on(async {
        let mut conn = connect_live(&connection).await.unwrap();
        let latest = pbps_mssql::state::latest(&mut conn).await.unwrap().unwrap();
        assert!(latest.id > baseline_id);
        assert_eq!(latest.snapshot.kind, pbps_model::StateKind::Apply);
        conn.execute("DROP TRIGGER dbo.pbps_block_unlock;")
            .await
            .unwrap();
        assert!(pbps_mssql::state::unlock(&mut conn).await.unwrap());
        conn.execute(
            "DROP TABLE dbo.pbps_unlock_record; \
             DROP TABLE dbo.__pbps_lock; DROP TABLE dbo.__pbps_state;",
        )
        .await
        .unwrap();

        // Bootstrap needs an empty managed target, while the trigger needs the
        // internal lock table to exist before the command starts.
        pbps_mssql::state::lock(&mut conn, "unlock test setup")
            .await
            .unwrap();
        assert!(pbps_mssql::state::unlock(&mut conn).await.unwrap());
        conn.execute(BLOCK_UNLOCK).await.unwrap();
    });

    let bootstrapped = d.run(&["bootstrap", "--db", &connection]);
    assert_eq!(code(&bootstrapped), 1, "cleanup should still fail");
    assert!(
        stdout(&bootstrapped).contains("Bootstrapped"),
        "{}",
        stdout(&bootstrapped)
    );
    assert!(stderr(&bootstrapped).contains("unlock denied by test"));

    rt.block_on(async {
        let mut conn = connect_live(&connection).await.unwrap();
        let latest = pbps_mssql::state::latest(&mut conn).await.unwrap().unwrap();
        assert_eq!(latest.snapshot.kind, pbps_model::StateKind::Bootstrap);
        let pulled = pbps_mssql::catalog::introspect(&mut conn).await.unwrap();
        assert!(
            pulled
                .schema
                .tables
                .contains_key(&"dbo.pbps_unlock_record".parse().unwrap())
        );

        conn.execute("DROP TRIGGER dbo.pbps_block_unlock;")
            .await
            .unwrap();
        assert!(pbps_mssql::state::unlock(&mut conn).await.unwrap());
        conn.execute(
            "DROP TABLE dbo.pbps_unlock_record; \
             DROP TABLE dbo.__pbps_lock; DROP TABLE dbo.__pbps_state;",
        )
        .await
        .unwrap();
    });
}

/// A declared module the catalog cannot read back is a partial schema inside
/// the managed set, and the recorders refuse it the way they refuse a computed
/// column on a managed table. Recorded as a warning instead, the declaration
/// exempted the module from `unmanaged: error` for the `baseline` alone: the
/// snapshot's schema did not hold it, the scope every later command rebuilds
/// from that schema forgot it, and the first `verify` refused an untouched
/// database as a policy violation.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn a_declared_module_the_catalog_cannot_read_is_never_recorded() {
    let connection = std::env::var("PBPS_TEST_DB").expect("PBPS_TEST_DB is not set");
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let d = Demo::new("declared-unreadable");
    let env = format!("PBPS_DECLARED_UNREADABLE_{}", std::process::id());
    let config = |unmanaged: &str| {
        std::fs::write(
            d.dir.join("pbps.yml"),
            format!("dialect: mssql\nunmanaged: {unmanaged}\nenvironments:\n  test:\n    url_env: {env}\n"),
        )
        .unwrap();
    };
    config("error");
    d.table("table: dbo.pbps_declared_unreadable\ncolumns:\n  id: {type: int, nullable: false}\n");
    d.module(
        "secret.yml",
        "procedure: dbo.pbps_declared_secret\ndefinition: AS SELECT 1\n",
    );
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();

    const RESET: &str = "IF OBJECT_ID(N'dbo.pbps_declared_secret', N'P') IS NOT NULL \
         DROP PROCEDURE dbo.pbps_declared_secret; \
         IF OBJECT_ID(N'dbo.pbps_declared_later', N'P') IS NOT NULL \
         DROP PROCEDURE dbo.pbps_declared_later; \
         IF OBJECT_ID(N'dbo.pbps_declared_unreadable', N'U') IS NOT NULL \
         DROP TABLE dbo.pbps_declared_unreadable; \
         IF OBJECT_ID(N'dbo.__pbps_lock', N'U') IS NOT NULL DROP TABLE dbo.__pbps_lock; \
         IF OBJECT_ID(N'dbo.__pbps_state', N'U') IS NOT NULL DROP TABLE dbo.__pbps_state;";
    rt.block_on(async {
        let mut conn = connect_live(&connection).await.unwrap();
        conn.execute(RESET).await.unwrap();
        conn.execute(
            "CREATE TABLE dbo.pbps_declared_unreadable (id int NOT NULL); \
             EXEC('CREATE PROCEDURE dbo.pbps_declared_secret WITH ENCRYPTION AS SELECT 1;');",
        )
        .await
        .unwrap();
    });

    // Both recorders refuse, name the module and the reason, write no ledger
    // entry, and leave no lock behind.
    for args in [
        vec!["baseline", "--db", connection.as_str(), "--reason", "adopt"],
        vec!["snapshot", "--db", connection.as_str(), "--force"],
    ] {
        let refused = d.run(&args);
        assert_eq!(code(&refused), 1, "{args:?}: {}", stderr(&refused));
        let err = stderr(&refused);
        assert!(
            err.contains("cannot be represented")
                && err.contains("procedure dbo.pbps_declared_secret is in the managed set")
                && err.contains("WITH ENCRYPTION"),
            "{args:?}: {err}"
        );
        assert!(!err.contains("not declared"), "{args:?}: {err}");
        rt.block_on(async {
            let mut conn = connect_live(&connection).await.unwrap();
            assert!(
                pbps_mssql::state::latest(&mut conn)
                    .await
                    .unwrap()
                    .is_none(),
                "{args:?} recorded a partial schema"
            );
            assert!(
                pbps_mssql::state::lock_holder(&mut conn)
                    .await
                    .unwrap()
                    .is_none(),
                "{args:?} left the lock held"
            );
        });
    }

    // Without the declaration the module is simply unmanaged, and a baseline
    // taken under `warn` stays consistent with every command after it: the
    // module is a note in `verify`, never a refusal.
    std::fs::remove_file(d.dir.join("schema/secret.yml")).unwrap();
    config("warn");
    let baselined = d.run(&["baseline", "--db", &connection, "--reason", "adopt"]);
    assert_eq!(code(&baselined), 0, "{}", stderr(&baselined));
    let verify = d.run(&["verify", "--db", &connection, "--format", "json"]);
    let report: serde_json::Value = serde_json::from_str(&stdout(&verify)).unwrap();
    assert_eq!(code(&verify), 0, "{report}");
    let ids: Vec<&str> = report["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["state.unmanaged"], "{report}");
    assert!(
        report["findings"][0]["message"]
            .as_str()
            .is_some_and(|s| s.contains("pbps_declared_secret")),
        "{report}"
    );

    // The one way a recorded module can become unreadable: it was readable
    // when recorded and somebody encrypted it by hand since. That is drift the
    // differ cannot phrase, and both `verify` and `status` have to say so.
    d.module(
        "later.yml",
        "procedure: dbo.pbps_declared_later\ndefinition: AS SELECT 2\n",
    );
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();
    let plan = d.dir.join("later.json");
    let planned = d.run(&["plan", "--db", &connection, "--out", plan.to_str().unwrap()]);
    assert_eq!(code(&planned), 0, "{}", stderr(&planned));
    let checksum = plan_checksum(&plan);
    let applied = d.run(&[
        "apply",
        "--db",
        &connection,
        "--plan",
        plan.to_str().unwrap(),
        "--checksum",
        &checksum,
    ]);
    assert_eq!(code(&applied), 0, "{}", stderr(&applied));
    let clean = d.run(&["verify", "--db", &connection]);
    assert_eq!(code(&clean), 0, "{}", stderr(&clean));

    rt.block_on(async {
        let mut conn = connect_live(&connection).await.unwrap();
        conn.execute(
            "EXEC('ALTER PROCEDURE dbo.pbps_declared_later WITH ENCRYPTION AS SELECT 2;');",
        )
        .await
        .unwrap();
    });
    let verify = d.run(&["verify", "--db", &connection, "--format", "json"]);
    let report: serde_json::Value = serde_json::from_str(&stdout(&verify)).unwrap();
    assert_eq!(code(&verify), FINDING, "{report}");
    assert!(
        report["findings"].as_array().is_some_and(|items| {
            items.iter().any(|item| {
                item["id"] == "state.drift-unexpressible"
                    && item["message"].as_str().is_some_and(|s| {
                        s.contains("procedure dbo.pbps_declared_later is in the managed set")
                    })
            })
        }),
        "{report}"
    );
    let status = Command::new(BIN)
        .arg("--project")
        .arg(&d.dir)
        .args(["status", "--format", "json"])
        .env(&env, &connection)
        .output()
        .unwrap();
    assert_eq!(code(&status), 0, "{}", stderr(&status));
    let report: serde_json::Value = serde_json::from_str(&stdout(&status)).unwrap();
    assert_eq!(report["data"][0]["state"], "drift", "{report}");
    assert!(
        stdout(&status).contains("procedure dbo.pbps_declared_later is in the managed set"),
        "{report}"
    );

    rt.block_on(async {
        let mut conn = connect_live(&connection).await.unwrap();
        conn.execute(RESET).await.unwrap();
    });
}

/// A declared table whose every column is unsupported is left out of the
/// scoped schema whole (decision 14), so it is present in the database and
/// absent from the projection. Bootstrap's emptiness check read only the
/// projection, called the target empty, and ran: the CREATE failed on the
/// table that was there, and the failure audit then recorded an *empty* state
/// as the newest one — which the next `verify` under `unmanaged: ignore`
/// believed. The managed-set limitations are objects too, and count.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn bootstrap_refuses_a_declared_table_the_projection_left_out() {
    let connection = std::env::var("PBPS_TEST_DB").expect("PBPS_TEST_DB is not set");
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let d = Demo::new("bootstrap-partial");
    std::fs::write(
        d.dir.join("pbps.yml"),
        "dialect: mssql\nunmanaged: ignore\n",
    )
    .unwrap();
    d.table("table: dbo.pbps_boot_partial\ncolumns:\n  id: {type: int, nullable: false}\n");
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();

    const RESET: &str = "IF OBJECT_ID(N'dbo.pbps_boot_partial', N'U') IS NOT NULL \
         DROP TABLE dbo.pbps_boot_partial; \
         IF TYPE_ID(N'dbo.pbps_boot_udt') IS NOT NULL DROP TYPE dbo.pbps_boot_udt; \
         IF OBJECT_ID(N'dbo.__pbps_lock', N'U') IS NOT NULL DROP TABLE dbo.__pbps_lock; \
         IF OBJECT_ID(N'dbo.__pbps_state', N'U') IS NOT NULL DROP TABLE dbo.__pbps_state;";
    rt.block_on(async {
        let mut conn = connect_live(&connection).await.unwrap();
        conn.execute(RESET).await.unwrap();
        // Its own batch: a type is not visible to the batch that creates it.
        conn.execute("CREATE TYPE dbo.pbps_boot_udt FROM int;")
            .await
            .unwrap();
        conn.execute("CREATE TABLE dbo.pbps_boot_partial (c dbo.pbps_boot_udt NULL);")
            .await
            .unwrap();
    });

    let refused = d.run(&["bootstrap", "--db", &connection]);
    assert_eq!(code(&refused), 1, "{}", stdout(&refused));
    let err = stderr(&refused);
    assert!(
        err.contains("already has") && err.contains("dbo.pbps_boot_partial"),
        "{err}"
    );
    assert!(
        err.contains("user-defined type"),
        "the reason is named: {err}"
    );

    rt.block_on(async {
        let mut conn = connect_live(&connection).await.unwrap();
        // Refused before the transaction, so no failure audit — and no empty
        // "newest state" for a database that is not empty.
        assert!(
            pbps_mssql::state::latest(&mut conn)
                .await
                .unwrap()
                .is_none(),
            "bootstrap ran, failed, and recorded an empty state as the newest"
        );
        assert!(
            pbps_mssql::state::lock_holder(&mut conn)
                .await
                .unwrap()
                .is_none(),
            "the refusal left the lock held"
        );
        conn.execute(RESET).await.unwrap();
    });
}

/// A failed command releases the lock it took, and when that release fails
/// too the operator has to hear about it: the command's own error stays the
/// error, but a `__pbps_lock` row nobody mentioned makes the next attempt fail
/// as "locked" with nothing to explain why. Every command that takes the lock
/// has this failure path, so every one is exercised.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn an_unreleased_lock_after_a_failed_command_is_reported() {
    let connection = std::env::var("PBPS_TEST_DB").expect("PBPS_TEST_DB is not set");
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let d = Demo::new("unlock-after-failure");
    let hook_out = d.dir.join("apply-hook.json");
    let config = |unmanaged: &str| {
        std::fs::write(
            d.dir.join("pbps.yml"),
            format!(
                "dialect: mssql\nunmanaged: {unmanaged}\nhooks:\n  on_apply_attempt: \"cat > {}\"\n",
                hook_out.display()
            ),
        )
        .unwrap();
    };
    config("ignore");
    d.table("table: dbo.pbps_unlock_failure\ncolumns:\n  id: {type: int, nullable: false}\n");
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();

    const BLOCK_UNLOCK: &str = "CREATE TRIGGER dbo.pbps_block_unlock ON dbo.__pbps_lock INSTEAD OF DELETE AS \
         BEGIN THROW 51000, 'unlock denied by test', 1; END;";
    const RESET: &str = "IF OBJECT_ID(N'dbo.pbps_block_unlock', N'TR') IS NOT NULL \
         DROP TRIGGER dbo.pbps_block_unlock; \
         IF OBJECT_ID(N'dbo.pbps_unlock_failure', N'U') IS NOT NULL \
         DROP TABLE dbo.pbps_unlock_failure; \
         IF OBJECT_ID(N'dbo.pbps_unlock_stray', N'U') IS NOT NULL \
         DROP TABLE dbo.pbps_unlock_stray; \
         IF OBJECT_ID(N'dbo.__pbps_lock', N'U') IS NOT NULL DROP TABLE dbo.__pbps_lock; \
         IF OBJECT_ID(N'dbo.__pbps_state', N'U') IS NOT NULL DROP TABLE dbo.__pbps_state;";
    rt.block_on(async {
        let mut conn = connect_live(&connection).await.unwrap();
        conn.execute(RESET).await.unwrap();
        conn.execute("CREATE TABLE dbo.pbps_unlock_failure (id int NOT NULL);")
            .await
            .unwrap();
    });
    assert_eq!(
        code(&d.run(&["baseline", "--db", &connection, "--reason", "test"])),
        0
    );

    d.table(
        "table: dbo.pbps_unlock_failure\ncolumns:\n  id: {type: int, nullable: false}\n  note: {type: nvarchar(20)}\n",
    );
    assert_eq!(code(&d.run(&["plan"])), 0);
    let plan = d.dir.join("unlock-failure.json");
    let planned = d.run(&["plan", "--db", &connection, "--out", plan.to_str().unwrap()]);
    assert_eq!(code(&planned), 0, "{}", stderr(&planned));
    let checksum = plan_checksum(&plan);

    // The database moves after the plan was approved, and the lock row can no
    // longer be deleted. Each command below fails for its own reason first,
    // then fails to release.
    let block = || {
        rt.block_on(async {
            let mut conn = connect_live(&connection).await.unwrap();
            conn.execute(BLOCK_UNLOCK).await.unwrap();
        })
    };
    let clear = || {
        rt.block_on(async {
            let mut conn = connect_live(&connection).await.unwrap();
            conn.execute("DROP TRIGGER dbo.pbps_block_unlock;")
                .await
                .unwrap();
            assert!(
                pbps_mssql::state::unlock(&mut conn).await.unwrap(),
                "the failed command should have left the lock held"
            );
        })
    };
    let assert_reported = |what: &str, out: &Output, own_error: &str| {
        assert_eq!(code(out), 1, "{what}: {}", stderr(out));
        let err = stderr(out);
        assert!(err.contains(own_error), "{what} lost its own error: {err}");
        assert!(
            err.contains("was not released")
                && err.contains("unlock denied by test")
                && err.contains("pbps unlock"),
            "{what} hid the unreleased lock: {err}"
        );
    };

    rt.block_on(async {
        let mut conn = connect_live(&connection).await.unwrap();
        conn.execute("ALTER TABLE dbo.pbps_unlock_failure ADD drifted int NULL;")
            .await
            .unwrap();
    });
    block();
    let applied = d.run(&[
        "apply",
        "--db",
        &connection,
        "--plan",
        plan.to_str().unwrap(),
        "--checksum",
        &checksum,
    ]);
    assert_reported(
        "apply",
        &applied,
        "is no longer the database this plan was computed against",
    );
    // The hook sees the deployment's failure, not the cleanup's.
    let hook: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&hook_out).unwrap()).unwrap();
    assert_eq!(hook["outcome"], "failure", "{hook}");
    let hook_error = hook["error"].as_str().unwrap();
    assert!(
        hook_error.contains("no longer the database") && !hook_error.contains("unlock denied"),
        "{hook}"
    );
    rt.block_on(async {
        let mut conn = connect_live(&connection).await.unwrap();
        let latest = pbps_mssql::state::latest(&mut conn).await.unwrap().unwrap();
        assert_eq!(latest.snapshot.kind, pbps_model::StateKind::Failed);
    });
    clear();

    block();
    let snapshotted = d.run(&["snapshot", "--db", &connection]);
    assert_reported("snapshot", &snapshotted, "differs from the state recorded");
    clear();

    rt.block_on(async {
        let mut conn = connect_live(&connection).await.unwrap();
        conn.execute("CREATE TABLE dbo.pbps_unlock_stray (id int NOT NULL);")
            .await
            .unwrap();
    });
    config("error");
    block();
    let baselined = d.run(&["baseline", "--db", &connection, "--reason", "test"]);
    assert_reported("baseline", &baselined, "are not declared");
    clear();

    config("ignore");
    block();
    let bootstrapped = d.run(&["bootstrap", "--db", &connection]);
    assert_reported("bootstrap", &bootstrapped, "already has");
    clear();

    rt.block_on(async {
        let mut conn = connect_live(&connection).await.unwrap();
        conn.execute(RESET).await.unwrap();
    });
}

/// A plan that renames a table a role is granted on still applies.
///
/// Only a live server settles it: SQL Server carries an object-level grant
/// across `sp_rename`, so the permission is the same permission afterwards
/// under a different name, and the differ emits no grant change at all. The
/// post-apply movement guard compares the recorded state with the read-back,
/// and comparing grant targets by name alone read that one grant as two — and
/// refused every rename of a granted table (DECISIONS 157).
#[test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
fn a_rename_of_a_granted_table_is_applied_rather_than_read_as_movement() {
    let Ok(server) = std::env::var("PBPS_TEST_DB") else {
        panic!("PBPS_TEST_DB is not set");
    };
    let own = OwnDatabase::new(&server, "grantrename");
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let connection = own.connection().to_owned();

    let d = Demo::new("grantrename-live");
    d.table("table: dbo.old\ncolumns:\n  code: {type: varchar(20), nullable: false}\n");
    std::fs::write(
        d.dir.join("schema/app.yml"),
        "role: app\ngrants:\n  dbo.old: [select]\n",
    )
    .unwrap();
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();
    let o = d.run(&["bootstrap", "--db", &connection]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));

    // The rename, with the grant following it in the declarations exactly as
    // the engine will follow it in the catalog.
    d.table(
        "table: dbo.new\nrenamed_from: dbo.old\ncolumns:\n  code: {type: varchar(20), nullable: false}\n",
    );
    std::fs::write(
        d.dir.join("schema/app.yml"),
        "role: app\ngrants:\n  dbo.new: [select]\n",
    )
    .unwrap();
    let o = d.run(&["plan"]);
    assert_eq!(code(&o), 0, "OUT:{}ERR:{}", stdout(&o), stderr(&o));
    d.commit();

    let plan = d.dir.join("rename.json");
    let o = d.run(&["plan", "--db", &connection, "--out", plan.to_str().unwrap()]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    // The differ has nothing to say about the grant: the engine moves it, so
    // the rename is the whole plan. Read off the artifact rather than the
    // printed summary, which mentions the target's name.
    let saved: pbps_model::SavedPlan =
        serde_json::from_str(&std::fs::read_to_string(&plan).unwrap()).unwrap();
    assert!(
        matches!(
            saved.changes.changes.as_slice(),
            [one] if matches!(one.change, pbps_model::Change::Table(pbps_model::TableChange::RenameTable { .. }))
        ),
        "the rename alone is the plan: {:?}",
        saved.changes
    );

    let o = d.run(&[
        "apply",
        "--db",
        &connection,
        "--plan",
        plan.to_str().unwrap(),
        "--checksum",
        &plan_checksum(&plan),
        "--allow",
        "rename",
    ]);
    assert_eq!(
        code(&o),
        0,
        "a rename of a granted table must apply: {}{}",
        stdout(&o),
        stderr(&o)
    );
    let o = d.run(&["verify", "--db", &connection]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));

    // And the grant really did travel, which is the engine fact the guard
    // now depends on.
    let held: i32 = rt.block_on(async {
        let mut c = connect_live(&connection).await.expect("connect");
        let r = c
            .query(
                "SELECT COUNT(*) FROM sys.database_permissions p \
                 JOIN sys.database_principals r ON r.principal_id = p.grantee_principal_id \
                 WHERE r.name = 'app' AND p.class = 1 \
                   AND OBJECT_NAME(p.major_id) = 'new' AND p.permission_name = 'SELECT';",
            )
            .await
            .expect("count");
        r[0].try_get_at::<i32>(0).unwrap().unwrap()
    });
    assert_eq!(held, 1, "the grant follows the rename");
}

/// A staged apply notices a change that lands between two of its reads.
///
/// It cannot roll back — that is what `--staged` is for — so the remedy is to
/// record the checkpoint and stop, rather than carry the change into every
/// later read and finally into the closing ordinary snapshot, which is what
/// `verify` measures against ever after (DECISIONS 159).
#[test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
fn a_staged_apply_stops_at_a_change_that_is_not_its_own() {
    let Ok(server) = std::env::var("PBPS_TEST_DB") else {
        panic!("PBPS_TEST_DB is not set");
    };
    let own = OwnDatabase::new(&server, "stagedmove");
    let name = own.name().to_owned();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let sql = |sql: &str| {
        rt.block_on(async {
            let mut c = connect_live(&server).await.expect("connect");
            c.execute(&format!("USE [{name}]; {sql}")).await.expect(sql);
        })
    };
    let connection = own.connection().to_owned();

    let d = Demo::new("stagedmove-live");
    let rows = |rows: &str| {
        format!(
            "table: dbo.t\ncolumns:\n  code: {{type: varchar(20), nullable: false}}\n\
             primary_key: {{name: pk_t, columns: [code]}}\ndata:\n  mode: exact\n  rows:\n{rows}"
        )
    };
    d.table(&rows("    first: {}\n"));
    std::fs::write(
        d.dir.join("schema/dbo.other.yml"),
        "table: dbo.other\ncolumns:\n  code: {type: varchar(20), nullable: false}\n\
         primary_key: {name: pk_other, columns: [code]}\ndata:\n  mode: exact\n  rows:\n    kept: {}\n",
    )
    .unwrap();
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();
    let o = d.run(&["bootstrap", "--db", &connection]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));

    // Wound up to go off inside the one statement the staged plan runs, and
    // aimed at a table the plan never mentions.
    sql("EXEC(N'CREATE TRIGGER dbo.trg_t ON dbo.t AFTER INSERT AS \
         SET NOCOUNT ON; INSERT INTO dbo.other (code) VALUES (''rogue'');');");

    // One logical change, which is all `--staged` accepts.
    d.table(&rows("    first: {}\n    second: {}\n"));
    d.commit();
    let plan = d.dir.join("staged.json");
    let o = d.run(&[
        "plan",
        "--db",
        &connection,
        "--staged",
        "--out",
        plan.to_str().unwrap(),
    ]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));

    let o = d.run(&[
        "apply",
        "--db",
        &connection,
        "--plan",
        plan.to_str().unwrap(),
        "--checksum",
        &plan_checksum(&plan),
        "--staged",
    ]);
    let err = format!("{}{}", stdout(&o), stderr(&o));
    assert_ne!(code(&o), 0, "the run must stop: {err}");
    assert!(err.contains("dbo.other"), "it must name what moved: {err}");
    assert!(
        err.contains("nothing was rolled back") || err.contains("staged apply runs outside"),
        "and say that nothing was undone: {err}"
    );
    // The change was found at a checkpoint read, so the checkpoint holds it
    // and the remedy offered is to resume. Not the transactional remedy: a
    // staged run has committed (DECISIONS 190).
    assert!(err.contains("resuming accepts it"), "{err}");
    assert!(!err.contains("transaction was rolled back"), "{err}");
    // The fact the message has to respect: the checkpoint recorded the
    // database with the trigger's row in it, and `verify` compares against
    // that checkpoint, so it reads clean here. A refusal that sent the
    // operator to `verify` to see what moved would send them to a blank.
    let o = d.run(&["verify", "--db", &connection]);
    assert_eq!(
        code(&o),
        0,
        "verify reads clean at a checkpoint that holds the change: {}{}",
        stdout(&o),
        stderr(&o)
    );
    assert!(!err.contains("`pbps verify` shows"), "{err}");
    // And the other half of the same fact: this run named its target with
    // `--db`, and `status` takes no target — it reports on the environments
    // `pbps.yml` configures, of which this project has none. So the refusal
    // must not name it here, and must still say where the record is
    // (DECISIONS 196).
    assert!(!err.contains("pbps status"), "{err}");
    assert!(err.contains("the record of what moved"), "{err}");
    assert!(
        err.contains("recorded as the failed entry's reason"),
        "{err}"
    );

    // The statement did commit and the checkpoint records it — that is what a
    // checkpoint is for — but the environment is left mid-deployment rather
    // than blessed as a finished apply.
    let o = d.run(&["status", "--format", "json"]);
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    let states: Vec<&str> = v["environments"]
        .as_array()
        .map(|envs| envs.iter().filter_map(|e| e["state"].as_str()).collect())
        .unwrap_or_default();
    assert!(
        states.contains(&"staged") || stdout(&o).contains("staged"),
        "the environment is mid-deployment: {}",
        stdout(&o)
    );

    // What a resume does with the two kinds of change, measured. A change
    // made *after* the checkpoint is in no record, and the resume refuses
    // the database as moved — which is why the closing read's refusal must
    // not promise one (DECISIONS 190).
    sql("INSERT INTO dbo.other (code) VALUES ('byhand');");
    let resume = |d: &Demo| {
        d.run(&[
            "apply",
            "--db",
            &connection,
            "--plan",
            plan.to_str().unwrap(),
            "--checksum",
            &plan_checksum(&plan),
            "--staged",
            "--resume",
        ])
    };
    let o = resume(&d);
    let err = format!("{}{}", stdout(&o), stderr(&o));
    assert_ne!(code(&o), 0, "a change after the checkpoint: {err}");
    assert!(err.contains("has moved since the checkpoint"), "{err}");
    // The change the checkpoint *does* hold — the trigger's row — is accepted,
    // as the checkpoint's refusal said it would be: with the hand-made one
    // undone, the resume closes the deployment.
    sql("DELETE FROM dbo.other WHERE code = 'byhand';");
    let o = resume(&d);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    let o = d.run(&["verify", "--db", &connection]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
}

/// `PBPS_TEST_DB` may legitimately end in `;` — an ADO.NET connection string is
/// a list of `key=value;` — and eleven tests appended `;Database=…` to it
/// verbatim, producing `;;`, which the driver refuses as a key with no name.
/// Every one of them created its database and then could not connect to it
/// (DECISIONS 199).
///
/// No server needed: the defect is in the string.
#[test]
fn appending_a_key_leaves_exactly_one_separator() {
    let base = "Server=localhost,14330;User Id=sa;Password=x;TrustServerCertificate=true";
    let expected = format!("{base};Database=db");
    assert_eq!(with_key(base, "Database", "db"), expected);
    assert_eq!(with_key(&format!("{base};"), "Database", "db"), expected);
    assert_eq!(with_key(&format!("{base};;;"), "Database", "db"), expected);
    // Trailing whitespace comes with an environment variable set from a file.
    assert_eq!(with_key(&format!("{base}; \n"), "Database", "db"), expected);
    // A separator inside the string is not a trailing one, and stays.
    assert!(with_key(base, "Database", "db").contains("sa;Password=x"));
}

/// The other half of the same helper: the database goes away when the test that
/// owns it panics.
///
/// The drop used to be the test's last statement, so every failing live test
/// leaked one — 58 had accumulated on the shared container when this was found.
/// `Drop` runs while unwinding, which is exactly the path that was missing
/// (DECISIONS 199).
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn a_panicking_test_leaves_no_database_behind() {
    let Ok(server) = std::env::var("PBPS_TEST_DB") else {
        panic!("PBPS_TEST_DB is not set");
    };
    let exists = |name: &str| {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let mut c = connect_live(&server).await.expect("connect");
            let rows = c
                .query(&format!(
                    "SELECT COUNT(*) FROM sys.databases WHERE name = N'{name}';"
                ))
                .await
                .expect("count");
            rows[0].try_get_at::<i32>(0).unwrap().unwrap() > 0
        })
    };

    // Derived exactly as the guard derives it, so the assertion afterwards can
    // ask about the database the panicking scope owned.
    let name = format!("pbps_cli_panicleak_{}", std::process::id());
    let taken = std::panic::catch_unwind(|| {
        let own = OwnDatabase::new(&server, "panicleak");
        assert!(exists(own.name()), "the guard creates it");
        panic!("what an assertion failure does");
    });

    assert!(taken.is_err(), "the panic must not be swallowed");
    assert!(!exists(&name), "`{name}` outlived the test that owned it");
}

/// The published envelope schema, as this binary produces it.
///
/// Read from the checked-in copy rather than regenerated: a unit test already
/// pins the copy to the binary, so reading the file here checks the thing a
/// consumer actually fetches — and if the two ever part, the failure names the
/// stale file rather than appearing as a mysterious validation error.
fn envelope_schema() -> serde_json::Value {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("schemas")
        .join("envelope.schema.json");
    serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap()
}

/// Asserts that one command's JSON output is an envelope the published schema
/// accepts.
///
/// The whole document, not a sample of its fields: the point of publishing a
/// schema is that a consumer can trust every key in it, and a test that checked
/// three of them would let the fourth drift the moment somebody adds a field
/// without describing it.
#[track_caller]
fn envelope_matches_schema(validator: &jsonschema::Validator, label: &str, out: &Output) {
    let text = stdout(out);
    let value: serde_json::Value = serde_json::from_str(&text)
        .unwrap_or_else(|e| panic!("{label}: stdout is not JSON ({e}): {text}"));
    if let Err(e) = validator.validate(&value) {
        panic!("{label}: the envelope does not match the published schema: {e}\n{text}");
    }
    envelope_archives::assert_accepted_by_archives(&value, label);
    if matches!(label, "status" | "verify" | "explain" | "state list") {
        pbps_ui::contract::parse(label, &out.stdout, code(out)).unwrap_or_else(|e| {
            panic!("{label}: the independent UI consumer refused the CLI output: {e}\n{text}")
        });
    }
    // `oneOf` is satisfied by exactly one branch, and the branch is chosen by
    // `command`. Checking the field as well is what says the *right* branch
    // matched: a payload that happened to fit another command's shape would
    // otherwise validate and be read as that command's.
    assert_eq!(
        value["command"],
        serde_json::json!(label),
        "{label}: the envelope names another command"
    );
}

/// Every offline command that speaks the envelope emits one the published
/// schema accepts.
///
/// This is the contract ADR-0015 decision 1 rests on: the UI parses envelopes
/// and nothing else, so a payload that grows a field the schema does not
/// describe is a UI that cannot read its own tool. The connected commands are
/// covered by the live test below, and `explain` by the one after it, so that
/// every branch of the schema is exercised by output some command actually
/// produced.
#[test]
fn every_offline_envelope_matches_the_published_schema() {
    let validator = jsonschema::validator_for(&envelope_schema()).expect("the schema compiles");

    let d = Demo::new("envelope-offline");
    d.table("table: dbo.t\ncolumns:\n  id: { type: int, nullable: false }\nprimary_key: [id]\n");
    d.commit();

    let plan = d.dir.join("p.json");
    for (label, args) in [
        ("validate", vec!["validate", "--format", "json"]),
        ("fmt", vec!["fmt", "--check", "--format", "json"]),
        ("plan", vec!["plan", "--format", "json"]),
        ("doctor", vec!["doctor", "--format", "json"]),
        (
            "plan",
            vec!["plan", "--out", plan.to_str().unwrap(), "--format", "json"],
        ),
        (
            "explain",
            vec![
                "explain",
                "--plan",
                plan.to_str().unwrap(),
                "--format",
                "json",
            ],
        ),
    ] {
        envelope_matches_schema(&validator, label, &d.run(&args));
    }

    // The unhappy shapes too. An envelope a command emits only when something
    // is wrong is the one a consumer meets on its worst day, and it is exactly
    // the shape nobody looks at while adding a field.
    let broken = Demo::new("envelope-offline-broken");
    broken.table("table: dbo.t\ncolumns:\n  id: { type: nonsense }\n");
    broken.commit();
    envelope_matches_schema(
        &validator,
        "validate",
        &broken.run(&["validate", "--format", "json"]),
    );
    envelope_matches_schema(
        &validator,
        "status",
        // No environments configured: `status`'s one-finding envelope, with no
        // `data` at all.
        &broken.run(&["status", "--format", "json"]),
    );
}

/// The published schema refuses an envelope from a version it does not describe.
///
/// SPEC §9.8 says `schema_version` is the version of the envelope alone and
/// that it moves when a consumer would have to change. A schema that accepted
/// any integer there said "fine" about precisely the case the field exists to
/// refuse: a later envelope, with fields this document does not describe, read
/// by a consumer written against this one. Pinned, the mismatch is a validation
/// error the consumer already handles rather than a silent misreading.
#[test]
fn an_envelope_from_a_later_version_is_refused_by_this_schema() {
    let validator = jsonschema::validator_for(&envelope_schema()).expect("the schema compiles");
    let d = Demo::new("envelope-version");
    d.table("table: dbo.t\ncolumns:\n  id: { type: int, nullable: false }\nprimary_key: [id]\n");
    d.commit();

    let o = d.run(&["validate", "--format", "json"]);
    let mut v: serde_json::Value = serde_json::from_str(&stdout(&o)).expect("JSON");
    // The premise: as emitted, it validates.
    validator
        .validate(&v)
        .expect("the envelope this build emits");

    let now = v["schema_version"].as_u64().expect("a version");
    v["schema_version"] = serde_json::json!(now + 1);
    assert!(
        validator.validate(&v).is_err(),
        "a later envelope must not validate against this document: {v}"
    );
    // And not merely because the number changed: the same envelope with the
    // version it was emitted with is accepted again, so the refusal is the
    // version and nothing else.
    v["schema_version"] = serde_json::json!(now);
    validator.validate(&v).expect("unchanged again");
}

/// Every command name in the schema is one this binary can produce, and every
/// command that emits an envelope is in the schema.
///
/// The list in `envelope_branches!` is written by hand, and a hand-written list
/// beside a `--format json` flag is exactly the pair that drifts: a new command
/// ships with the flag, nothing describes its payload, and the UI meets it as a
/// parse error. `--help` is the other side of the pair, and it is generated.
#[test]
fn the_schema_describes_every_command_that_emits_an_envelope() {
    let schema = envelope_schema();
    let described: std::collections::BTreeSet<String> = schema["oneOf"]
        .as_array()
        .expect("oneOf is a list")
        .iter()
        .map(|b| {
            let r = b["$ref"].as_str().expect("a branch is a $ref");
            schema["$defs"][r.trim_start_matches("#/$defs/")]["properties"]["command"]["const"]
                .as_str()
                .expect("each branch pins its command")
                .to_owned()
        })
        .collect();

    // Discovered from `--help`, not from a second list here: a command with a
    // `--format` option that takes `json` is a command that emits an envelope,
    // and `docs`, whose `--format` names a document format, is the one
    // deliberate exception.
    //
    // Read section by section rather than by scanning the whole page: the
    // first attempt matched any help text containing the two words, and
    // `pbps schema` — whose `--kind` lists a value documented as "the
    // `--format json` envelope" — came back as a command that emits one.
    fn help(args: &[&str]) -> String {
        String::from_utf8_lossy(
            &Command::new(BIN)
                .args(args)
                .arg("--help")
                .output()
                .unwrap()
                .stdout,
        )
        .into_owned()
    }

    /// The names listed under `Commands:`, which is where clap puts
    /// subcommands and nothing else.
    fn subcommands(help: &str) -> Vec<String> {
        let mut out = Vec::new();
        let mut inside = false;
        for line in help.lines() {
            if line.starts_with("Commands:") {
                inside = true;
                continue;
            }
            if inside && !line.starts_with("  ") {
                break;
            }
            if let Some(name) = inside
                .then(|| line.split_whitespace().next())
                .flatten()
                .filter(|n| *n != "help")
            {
                out.push(name.to_owned());
            }
        }
        out
    }

    /// Whether this command takes `--format json` — an option line, not a
    /// mention of the words somewhere in a description.
    fn takes_format_json(help: &str) -> bool {
        help.lines().any(|l| l.trim_start().starts_with("--format")) && help.contains("json")
    }

    let mut emitting = std::collections::BTreeSet::new();
    let top = help(&[]);
    for name in subcommands(&top) {
        if name == "docs" {
            continue;
        }
        let page = help(&[&name]);
        if takes_format_json(&page) {
            emitting.insert(name.clone());
        }
        for sub in subcommands(&page) {
            if takes_format_json(&help(&[&name, &sub])) {
                emitting.insert(format!("{name} {sub}"));
            }
        }
    }

    assert_eq!(
        described, emitting,
        "the envelope schema and the commands with `--format json` have parted"
    );
}

/// `state list` tells a database with no ledger apart from one with an empty
/// ledger, and both apart from one it could not reach.
///
/// The three read alike in the one rendering that matters — an empty list of
/// entries — and each is a different thing for an operator to do next: adopt
/// the database, wait for the first apply to finish, or fix the connection.
/// Only the findings and `initialized` keep them apart, so all three are
/// asserted here rather than the happy path alone.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn state_list_separates_no_ledger_from_an_empty_one_and_from_an_unreachable_server() {
    let Ok(server) = std::env::var("PBPS_TEST_DB") else {
        panic!("PBPS_TEST_DB is not set");
    };
    let own = OwnDatabase::new(&server, "statelist");
    let connection = own.connection().to_owned();
    let d = Demo::new("statelist");
    d.table(ONE_COLUMN);
    d.commit();

    let json = |args: &[&str]| -> (i32, serde_json::Value) {
        let o = d.run(args);
        let text = stdout(&o);
        let v = serde_json::from_str(&text)
            .unwrap_or_else(|e| panic!("not JSON ({e}): {text}\n{}", stderr(&o)));
        (code(&o), v)
    };

    // 1. No ledger at all: this database has never been written to.
    let (c, v) = json(&["state", "list", "--db", &connection, "--format", "json"]);
    assert_eq!(
        c, 0,
        "a database without a ledger is an answer, not a failure"
    );
    assert_eq!(v["result"], "ok", "{v}");
    assert_eq!(v["data"]["initialized"], false, "{v}");
    assert_eq!(v["data"]["entries"].as_array().unwrap().len(), 0, "{v}");
    let ids: Vec<&str> = v["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["id"].as_str().unwrap())
        .collect();
    assert!(ids.contains(&"state.uninitialized"), "{v}");

    // 2. The ledger exists and is empty — what a first bootstrap looks like
    // while it runs. `lock` calls `ensure_tables`, so this is the tool's own
    // path to that state, not a hand-written table.
    {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let mut conn = connect_live(&connection).await.expect("connect");
            pbps_mssql::state::lock(&mut conn, "state-list-test")
                .await
                .expect("lock");
            pbps_mssql::state::unlock(&mut conn).await.expect("unlock");
        });
    }
    let (c, v) = json(&["state", "list", "--db", &connection, "--format", "json"]);
    assert_eq!(c, 0, "{v}");
    assert_eq!(v["data"]["initialized"], true, "the tables exist now: {v}");
    assert_eq!(v["data"]["entries"].as_array().unwrap().len(), 0, "{v}");
    let ids: Vec<&str> = v["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["id"].as_str().unwrap())
        .collect();
    assert!(
        ids.contains(&"state.no-entries") && !ids.contains(&"state.uninitialized"),
        "an empty ledger is not an absent one: {v}"
    );

    // 3. Unreachable: no `data` at all, and `unanswerable` rather than a
    // history that happens to be empty.
    let unreachable = with_key(
        "Server=127.0.0.1,1;TrustServerCertificate=true",
        "User Id",
        "sa",
    );
    let (c, v) = json(&[
        "state",
        "list",
        "--db",
        &with_key(&unreachable, "Password", "nope"),
        "--format",
        "json",
    ]);
    assert_eq!(c, 1, "an unreachable server is a tool failure: {v}");
    assert_eq!(v["result"], "unanswerable", "{v}");
    assert!(v.get("data").is_none(), "no history was read: {v}");
}

/// A ledger that is there and cannot be read exits 1, not 2.
///
/// The envelope already said `unanswerable`, and the process said 2 — the code
/// this tool reserves for a difference it established and wants acted on. An
/// operator whose account cannot read `__pbps_state`, or whose ledger a hand
/// edit has damaged, would have had that routed to whoever reads findings
/// rather than to whoever fixes the environment (decision 34). The two have to
/// agree, so both are asserted.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn state_list_routes_an_unreadable_ledger_to_the_operator_not_to_findings() {
    let Ok(server) = std::env::var("PBPS_TEST_DB") else {
        panic!("PBPS_TEST_DB is not set");
    };
    let own = OwnDatabase::new(&server, "statebroken");
    let connection = own.connection().to_owned();
    let d = Demo::new("statebroken");
    d.table(ONE_COLUMN);
    d.commit();

    // The tool's own path to a real ledger, a row written the way a build
    // from before issue #103 wrote it — the six original columns, none of
    // the five timeline columns this build now reads first — and then
    // `state_json` renamed out from under the reader. The row has to be a
    // legacy one: `state list`'s fast path no longer names `state_json` at
    // all, so it would not notice the rename by itself, and the fallback it
    // takes for exactly this row is what has to break instead. The table
    // resolves and the principal may read it, so this is "present and
    // unreadable" rather than absent or denied — the case a test can build
    // without a second login.
    {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let mut conn = connect_live(&connection).await.expect("connect");
            pbps_mssql::state::ensure_tables(&mut conn)
                .await
                .expect("ensure tables");
            conn.execute_with(
                "INSERT INTO dbo.__pbps_state (kind, git_sha, plan_checksum, state_json, \
                 operator, reason) VALUES (@P1, @P2, @P3, @P4, @P5, @P6);",
                &[
                    "apply".into(),
                    None::<&str>.into(),
                    None::<&str>.into(),
                    r#"{"version":1}"#.into(),
                    "state-list-broken".into(),
                    None::<&str>.into(),
                ],
            )
            .await
            .expect("write a legacy row by hand");
            conn.execute(
                "EXEC sp_rename 'dbo.__pbps_state.state_json', 'was_state_json', 'COLUMN';",
            )
            .await
            .expect("rename the column out from under the reader");
        });
    }

    let o = d.run(&["state", "list", "--db", &connection, "--format", "json"]);
    let text = stdout(&o);
    let v: serde_json::Value = serde_json::from_str(&text)
        .unwrap_or_else(|e| panic!("not JSON ({e}): {text}\n{}", stderr(&o)));
    assert_eq!(
        code(&o),
        1,
        "a ledger that cannot be read is a tool failure: {v}"
    );
    assert_eq!(v["result"], "unanswerable", "{v}");
    assert!(v.get("data").is_none(), "no history was read: {v}");
    let ids: Vec<&str> = v["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["id"].as_str().unwrap())
        .collect();
    assert!(
        ids.contains(&"state.unreadable") && !ids.contains(&"state.uninitialized"),
        "a damaged ledger is not an absent one: {v}"
    );

    // Human mode agrees, and says so on stderr rather than printing a table.
    let human = d.run(&["state", "list", "--db", &connection]);
    assert_eq!(code(&human), 1, "{}", stderr(&human));
    assert!(
        stdout(&human).is_empty(),
        "no table was drawn: {}",
        stdout(&human)
    );
}

#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn ledger_migration_guidance_keeps_the_explicit_or_configured_target() {
    struct Login(String, String);
    impl Drop for Login {
        fn drop(&mut self) {
            drop_test_login(&self.0, &self.1);
        }
    }
    let server = std::env::var("PBPS_TEST_DB").expect("PBPS_TEST_DB is not set");
    let login = Login(
        server.clone(),
        format!("pbps_target444_{}", std::process::id()),
    );
    let password = "pbpsTarget444!1";
    let own = OwnDatabase::new(&server, "migration_target444");
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let mut conn = connect_live(own.connection()).await.unwrap();
        pbps_mssql::state::ensure_tables(&mut conn).await.unwrap();
        conn.execute("ALTER TABLE dbo.__pbps_state DROP COLUMN state_version, tables_count, modules_count, staged_completed, staged_total;").await.unwrap();
    });
    on_server(
        &server,
        &format!(
            "CREATE LOGIN [{}] WITH PASSWORD = '{password}', CHECK_POLICY = OFF;",
            login.1
        ),
    );
    on_server(
        own.connection(),
        &format!(
            "CREATE USER [{0}] FOR LOGIN [{0}]; GRANT SELECT, INSERT, DELETE ON dbo.__pbps_state TO [{0}]; GRANT SELECT, INSERT, DELETE ON dbo.__pbps_lock TO [{0}];",
            login.1
        ),
    );
    let connection = with_key(
        &with_key(own.connection(), "User Id", &login.1),
        "Password",
        password,
    );
    let d = Demo::new("migration-target444");
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();
    // The first refusal has no configured environment that bare doctor could inspect.
    for configured in [false, true] {
        let output = if configured {
            std::fs::write(
                d.dir.join("pbps.yml"),
                "dialect: mssql\nenvironments:\n  target:\n    url_env: PBPS_MIGRATION_TARGET444\n",
            )
            .unwrap();
            d.commit();
            Command::new(BIN)
                .arg("--project")
                .arg(&d.dir)
                .args(["bootstrap", "--env", "target"])
                .env("PBPS_MIGRATION_TARGET444", &connection)
                .output()
                .unwrap()
        } else {
            d.run(&["bootstrap", "--db", &connection])
        };
        let message = format!("{}{}", stdout(&output), stderr(&output));
        assert_eq!(code(&output), 1, "{message}");
        assert!(
            message.contains("dbo.__pbps_state is missing the timeline columns"),
            "{message}"
        );
        assert!(
            message.contains("state_version") && message.contains("staged_total"),
            "{message}"
        );
        assert!(
            message.contains("needs ALTER on dbo.__pbps_state"),
            "{message}"
        );
        assert!(message.contains("Cannot find the object"), "{message}");
        assert!(
            message.contains(
                "Run `pbps doctor` with the same `--db` or `--env` target as the failed command"
            ),
            "{message}"
        );
        assert!(
            !message.contains(password) && !message.contains(&connection),
            "credentials must stay out of guidance"
        );
    }
}

/// A real ledger comes back newest first, with the fields a timeline is drawn
/// from, and the envelope matches the published schema.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn state_list_returns_the_history_newest_first_in_the_published_shape() {
    let Ok(server) = std::env::var("PBPS_TEST_DB") else {
        panic!("PBPS_TEST_DB is not set");
    };
    let own = OwnDatabase::new(&server, "statehist");
    let connection = own.connection().to_owned();
    let d = Demo::new("statehist");
    d.table(ONE_COLUMN);
    // Identities first: `bootstrap` builds what the ids file knows, and a
    // project that has never planned has nothing for it to build.
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();

    // Two entries of different kinds, recording different schemas, so the
    // order, the `kind` and the per-entry counts are each asserted against
    // something that could be wrong: the baseline adopts an empty database,
    // and the bootstrap that follows builds the declared table into it.
    assert_eq!(
        code(&d.run(&["baseline", "--db", &connection, "--reason", "adopting"])),
        0
    );
    let built = d.run(&["bootstrap", "--db", &connection]);
    assert_eq!(code(&built), 0, "{}", stderr(&built));

    let o = d.run(&["state", "list", "--db", &connection, "--format", "json"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();

    let validator = jsonschema::validator_for(&envelope_schema()).expect("the schema compiles");
    envelope_matches_schema(&validator, "state list", &o);

    let entries = v["data"]["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 2, "{v}");
    assert!(
        entries[0]["id"].as_i64().unwrap() > entries[1]["id"].as_i64().unwrap(),
        "newest first: {v}"
    );
    assert_eq!(entries[1]["kind"], "baseline", "{v}");
    assert_eq!(entries[1]["reason"], "adopting", "{v}");
    assert!(entries[0]["applied_at"].is_string(), "{v}");
    assert!(entries[0]["operator"].is_string(), "{v}");
    assert!(entries[0]["state_version"].is_number(), "{v}");
    // Each entry counts the schema *it* recorded: the database was empty when
    // it was adopted and holds the declared table after the bootstrap. A count
    // taken from the declarations rather than from the entry would read `1`
    // for both.
    assert_eq!(entries[0]["tables"], 1, "{v}");
    assert_eq!(entries[1]["tables"], 0, "{v}");
    // Readable entries carry no `unreadable`, which is what makes its presence
    // on another row mean something.
    assert!(entries[0].get("unreadable").is_none(), "{v}");
    // The recorded schema itself is not in a timeline: it is the whole
    // database, and `state show` is what will hand it over.
    assert!(entries[0].get("schema").is_none(), "{v}");

    // `--limit` is the head of the history, not a different history.
    let o = d.run(&[
        "state",
        "list",
        "--db",
        &connection,
        "--limit",
        "1",
        "--format",
        "json",
    ]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let one: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(one["data"]["entries"].as_array().unwrap().len(), 1, "{one}");
    assert_eq!(one["data"]["limit"], 1, "{one}");
    assert_eq!(one["data"]["entries"][0]["id"], entries[0]["id"], "{one}");

    // The human rendering names the same entries, so a reader of either sees
    // the same history.
    let human = d.run(&["state", "list", "--db", &connection]);
    assert_eq!(code(&human), 0, "{}", stderr(&human));
    let text = stdout(&human);
    assert!(
        text.contains("baseline") && text.contains("bootstrap"),
        "{text}"
    );
    assert!(text.starts_with("ID"), "a header line: {text}");
}

/// `state list --limit 0` is refused, because an empty answer would be a lie.
///
/// `TOP (0)` returns no rows against a full ledger, and the command reads an
/// empty result as an empty ledger — so a zero limit would have it report "a
/// first apply has not finished" about an environment with years of history.
/// Offline: the refusal is `clap`'s, before anything connects, which is the
/// point — no database is needed to know that nobody means it.
#[test]
fn state_list_refuses_a_limit_of_zero() {
    let d = Demo::new("statelimit");
    d.table(ONE_COLUMN);

    let o = d.run(&[
        "state",
        "list",
        "--db",
        "Server=127.0.0.1,1",
        "--limit",
        "0",
    ]);
    assert_eq!(code(&o), 2, "clap refuses the value: {}", stderr(&o));
    assert!(
        stderr(&o).contains("--limit") && stderr(&o).contains('0'),
        "the message names the flag and the value: {}",
        stderr(&o)
    );
    // And the other end, for the same reason in the other direction: the count
    // reaches the server as a signed integer, and `as i32` turned four billion
    // into -1 — a query the server refuses, reported as a failure to read the
    // history rather than as the typo it is.
    let huge = d.run(&[
        "state",
        "list",
        "--db",
        "Server=127.0.0.1,1",
        "--limit",
        "4294967295",
    ]);
    assert_eq!(code(&huge), 2, "{}", stderr(&huge));
    assert!(
        stderr(&huge).contains("2147483647"),
        "the message names the boundary: {}",
        stderr(&huge)
    );

    // And one is accepted, so the refusal is the boundary and not the flag.
    let one = d.run(&[
        "state",
        "list",
        "--db",
        "Server=127.0.0.1,1",
        "--limit",
        "1",
    ]);
    assert_ne!(
        code(&one),
        2,
        "a limit of one is a question, not a usage error: {}",
        stderr(&one)
    );
}

/// The published schema refuses a `state list` envelope whose limit is zero.
///
/// The refusal above is `clap`'s, and it protects this tool's own runs. The
/// envelope is read by consumers this tool did not write (ADR-0015 decision 1),
/// and the schema described `limit` as any `u32` — so the one shape the field's
/// meaning rules out validated: `entries: []` beside `limit: 0` is "nothing was
/// asked for", while `state.no-entries` renders it as "the ledger is empty".
/// The bound is the payload's own, not the parser's; the parser's ceiling is a
/// T-SQL fact (DECISIONS 217) and is deliberately not published (issue #116).
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn a_state_list_envelope_with_a_zero_limit_is_refused_by_the_published_schema() {
    let Ok(server) = std::env::var("PBPS_TEST_DB") else {
        panic!("PBPS_TEST_DB is not set");
    };
    let own = OwnDatabase::new(&server, "statelimitschema");
    let connection = own.connection().to_owned();
    let d = Demo::new("statelimitschema");
    d.table(ONE_COLUMN);
    d.commit();

    // A real envelope from the command, not one written here: what is asserted
    // is the document against output this tool actually produces.
    let o = d.run(&["state", "list", "--db", &connection, "--format", "json"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let mut v: serde_json::Value = serde_json::from_str(&stdout(&o)).expect("JSON");

    let validator = jsonschema::validator_for(&envelope_schema()).expect("the schema compiles");
    // The premise: as emitted, it validates, and it carries the field at all.
    validator
        .validate(&v)
        .expect("the envelope this build emits");
    assert!(
        v["data"]["limit"].as_u64().expect("a limit") >= 1,
        "the emitted limit is the bound's own subject: {v}"
    );

    v["data"]["limit"] = serde_json::json!(0);
    assert!(
        validator.validate(&v).is_err(),
        "a limit of zero must not validate: {v}"
    );
    // And not merely because the value changed: one is accepted again, so the
    // refusal is the bound and not the edit.
    v["data"]["limit"] = serde_json::json!(1);
    validator.validate(&v).expect("a limit of one");
}

/// One entry this build cannot read does not erase the history above it, and
/// the two ways it can be unreadable stay apart.
///
/// An environment upgraded across a state-format change keeps rows older than
/// `OLDEST_READABLE_VERSION`. Reading the timeline through the same reader
/// `latest` uses made one such row fail the whole call, so an environment with
/// a valid current baseline answered "when was this last applied to?" with an
/// error. The row is carried instead, with its projected columns and the
/// reason its state could not be read.
///
/// That reason is typed: a state format this build does not read is a build to
/// change, and a state that does not parse is a damaged row. Told the first
/// about the second, an operator goes looking for a newer pbps that does not
/// exist (DECISIONS 222), so both rows are here and each is asserted against
/// the other'"'"'s wording.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn state_list_carries_an_unreadable_entry_rather_than_losing_the_timeline() {
    let Ok(server) = std::env::var("PBPS_TEST_DB") else {
        panic!("PBPS_TEST_DB is not set");
    };
    let own = OwnDatabase::new(&server, "stateold");
    let connection = own.connection().to_owned();
    let d = Demo::new("stateold");
    d.table(ONE_COLUMN);
    d.commit();
    assert_eq!(
        code(&d.run(&["baseline", "--db", &connection, "--reason", "current"])),
        0
    );

    // Row 2: from before this build's oldest readable version. The reader takes
    // the version out of the envelope before parsing the shape, so this is a
    // version answer and not "unknown field `on`" — which is what makes it
    // worth writing by hand rather than copying a current row.
    let old = pbps_model::state::OLDEST_READABLE_VERSION - 1;
    on_server(
        &connection,
        &format!(
            "INSERT INTO dbo.__pbps_state \
                 (kind, git_sha, plan_checksum, state_json, operator, reason) \
             VALUES ('apply', NULL, NULL, \
                     N'{{\"version\": {old}, \"kind\": \"apply\", \"operator\": \"someone\"}}', \
                     N'someone', N'from before');"
        ),
    );

    // Row 3: a state that is not JSON at all — damage, which no version of this
    // tool reads.
    on_server(
        &connection,
        "INSERT INTO dbo.__pbps_state (kind, git_sha, plan_checksum, state_json, operator, reason) \
         VALUES ('apply', NULL, NULL, N'{not json', N'someone-else', NULL);",
    );
    // Row 4: a *readable* version carrying a field this build does not know.
    // The version says yes and the strict parse says no, and the answer has to
    // be damage rather than a version problem — the case that tells the reader
    // apart from one that looks only at the stamp.
    on_server(
        &connection,
        "INSERT INTO dbo.__pbps_state \
             (kind, git_sha, plan_checksum, state_json, operator, reason) \
         SELECT 'apply', NULL, NULL, JSON_MODIFY(state_json, '$.surprise', 'x'), \
                N'a-third', N'hand-edited' \
           FROM dbo.__pbps_state WHERE id = 1;",
    );

    let o = d.run(&["state", "list", "--db", &connection, "--format", "json"]);
    assert_eq!(
        code(&o),
        0,
        "an unreadable row is a row, not a failure: {}",
        stderr(&o)
    );
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    let entries = v["data"]["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 4, "every row is listed: {v}");

    // Newest first: the hand-edited row, the unparseable one, the old-format
    // one, the baseline.
    let (edited, damaged, old_row, current) = (&entries[0], &entries[1], &entries[2], &entries[3]);
    assert_eq!(
        edited["unreadable"]["kind"], "malformed",
        "a readable version with an unknown field is a damaged row, not a \
         version problem: {v}"
    );
    assert_eq!(
        damaged["unreadable"]["kind"], "malformed",
        "a row that does not parse is damage, not a version: {v}"
    );
    assert!(
        damaged["unreadable"]["detail"].is_string(),
        "the parser's own words are kept: {v}"
    );
    assert_eq!(damaged["operator"], "someone-else", "{v}");
    assert!(
        damaged.get("reason").is_none(),
        "a row with no reason has none, not an empty one: {v}"
    );
    assert_eq!(old_row["unreadable"]["kind"], "unsupported-version", "{v}");
    assert!(
        old_row["unreadable"]["detail"]
            .as_str()
            .expect("a detail")
            .contains("version"),
        "{v}"
    );
    assert_eq!(old_row["kind"], "apply", "the projected column: {v}");
    assert_eq!(old_row["operator"], "someone", "{v}");
    assert_eq!(old_row["reason"], "from before", "{v}");
    // Nothing from inside the state it could not read, and no zero standing in
    // for it: absent, not empty.
    assert!(old_row.get("tables").is_none(), "{v}");
    assert!(old_row.get("state_version").is_none(), "{v}");

    // The readable row is untouched beside it.
    assert!(current.get("unreadable").is_none(), "{v}");
    assert_eq!(current["kind"], "baseline", "{v}");
    assert_eq!(current["tables"], 0, "{v}");

    // And the reader is told, once per row, rather than left to notice the
    // missing fields.
    let ids: Vec<&str> = v["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        ids,
        vec![
            "state.entry-malformed",
            "state.entry-malformed",
            "state.entry-unsupported-version"
        ],
        "one id per cause, in the ledger's order: {v}"
    );

    let validator = jsonschema::validator_for(&envelope_schema()).expect("the schema compiles");
    envelope_matches_schema(&validator, "state list", &o);

    // The human view says so too, rather than printing a blank line.
    let human = d.run(&["state", "list", "--db", &connection]);
    assert_eq!(code(&human), 0, "{}", stderr(&human));
    let told = stderr(&human);
    assert!(
        told.contains("does not parse") && told.contains("state format this build does not read"),
        "each row is named for what is wrong with it: {told}"
    );
    // The table itself stays a table, so a reader can pipe it, and its detail
    // column does not tell a damaged row to go looking for an upgrade.
    let table = stdout(&human);
    assert!(
        table.starts_with("ID") && table.contains("someone"),
        "{table}"
    );
    // The row's own reason wins the detail column when it has one; the row
    // that has none says what is wrong with it instead of nothing. Which of
    // the two placeholders is drawn is pinned offline, in this module's own
    // tests, where both can be built without a server.
    assert!(
        table.contains("(recorded state is damaged)") && table.contains("from before"),
        "{table}"
    );
}

/// `verify` and `status`, the two connected envelopes, match the published
/// schema against a real database.
///
/// Offline they only ever produce their unreachable shapes, and the payload a
/// consumer actually renders — the drift report, the environment rows — is the
/// one no offline test can reach.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn the_connected_envelopes_match_the_published_schema() {
    let Ok(server) = std::env::var("PBPS_TEST_DB") else {
        panic!("PBPS_TEST_DB is not set");
    };
    let own = OwnDatabase::new(&server, "envelopelive");
    let connection = own.connection().to_owned();
    let d = Demo::new("envelopelive");
    d.table(ONE_COLUMN);
    d.commit();
    assert_eq!(
        code(&d.run(&["baseline", "--db", &connection, "--reason", "test"])),
        0
    );

    let validator = jsonschema::validator_for(&envelope_schema()).expect("the schema compiles");
    envelope_matches_schema(
        &validator,
        "verify",
        &d.run(&["verify", "--db", &connection, "--format", "json"]),
    );

    // `status` reads the configured environments rather than `--db`, so the
    // project has to name this database to produce a row at all.
    std::fs::write(
        d.dir.join("pbps.yml"),
        "dialect: mssql\nenvironments:\n  live:\n    url_env: PBPS_STATUS_TEST_URL\n",
    )
    .unwrap();
    let o = Command::new(BIN)
        .arg("--project")
        .arg(&d.dir)
        .args(["status", "--format", "json"])
        .env("PBPS_STATUS_TEST_URL", &connection)
        .output()
        .unwrap();
    envelope_matches_schema(&validator, "status", &o);
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(v["data"][0]["environment"], "live", "{v}");

    // `doctor` reads the same configured environments, and its payload is the
    // one with fields that disappear when the news is good: an account holding
    // every permission serializes no `permissions_unknown`, and a database with
    // every declared schema no `absent_schemas`. A schema that required them
    // rejected the healthy case — the one an operator sees most.
    let o = Command::new(BIN)
        .arg("--project")
        .arg(&d.dir)
        .args(["doctor", "--format", "json"])
        .env("PBPS_STATUS_TEST_URL", &connection)
        .output()
        .unwrap();
    envelope_matches_schema(&validator, "doctor", &o);
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    let env = &v["data"]["environments"][0];
    assert_eq!(env["environment"], "live", "{v}");
    assert!(
        env.get("permissions_unknown").is_none() && env.get("absent_schemas").is_none(),
        "the healthy case is the one that omits them: {v}"
    );
}

#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn a_declared_unreadable_trigger_is_never_recorded_or_planned_over() {
    let server = std::env::var("PBPS_TEST_DB").expect("PBPS_TEST_DB is not set");
    let own = OwnDatabase::new(&server, "unreadable_trigger");
    let connection = own.connection();
    let d = Demo::new("unreadable-trigger");
    d.table("table: dbo.t\ncolumns:\n  id: {type: int, nullable: false}\n");
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();
    on_server(connection, "CREATE TABLE dbo.t (id int NOT NULL)");
    let adopted = d.run(&["baseline", "--db", connection, "--reason", "adopt table"]);
    assert_eq!(code(&adopted), 0, "{}", stderr(&adopted));
    let before = d.run(&["state", "list", "--db", connection, "--format", "json"]);
    assert_eq!(code(&before), 0, "{}", stderr(&before));

    d.module(
        "audit.yml",
        "trigger: dbo.audit\non: dbo.t\ndefinition: AFTER INSERT AS SELECT 1\n",
    );
    d.commit();
    on_server(
        connection,
        "CREATE TRIGGER dbo.audit ON dbo.t WITH ENCRYPTION AFTER INSERT AS SELECT 1;",
    );
    // No unmanaged policy supplies the refusal: recording a schema without a
    // declared trigger is wrong even with the default `unmanaged: ignore`.
    for args in [
        vec!["baseline", "--db", connection, "--reason", "must refuse"],
        vec!["snapshot", "--db", connection, "--force"],
        vec!["plan", "--db", connection],
    ] {
        let refused = d.run(&args);
        assert_eq!(code(&refused), 1, "{args:?}: {}", stderr(&refused));
        assert!(
            stderr(&refused).contains("trigger dbo.audit")
                && stderr(&refused).contains("ENCRYPTION"),
            "{}",
            stderr(&refused)
        );
    }
    let after = d.run(&["state", "list", "--db", connection, "--format", "json"]);
    assert_eq!(code(&after), 0, "{}", stderr(&after));
    assert_eq!(
        stdout(&after),
        stdout(&before),
        "a refusal changed the ledger"
    );

    // The readable form is manageable under the same name and trigger parent.
    on_server(
        connection,
        "ALTER TRIGGER dbo.audit ON dbo.t AFTER INSERT AS SELECT 1;",
    );
    let adopted = d.run(&[
        "baseline",
        "--db",
        connection,
        "--reason",
        "adopt readable trigger",
    ]);
    assert_eq!(code(&adopted), 0, "{}", stderr(&adopted));
}

#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB"]
fn sql_server_cost_reports_row_work_without_changing_the_saved_plan_or_gate() {
    let server = std::env::var("PBPS_TEST_DB").expect("PBPS_TEST_DB");
    let own = OwnDatabase::new(&server, "cost255");
    let d = Demo::new("cost255");
    let ok = |o: Output| {
        assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
        o
    };
    d.table(
        "table: dbo.t\ncolumns:\n  i: {type: int}\n  w: {type: varchar(5)}\n  n: {type: int}\n",
    );
    ok(d.run(&["plan"]));
    d.commit();
    ok(d.run(&["bootstrap", "--db", own.connection()]));
    on_server(
        own.connection(),
        "INSERT dbo.t VALUES (1,'one',1),(2,'two',2),(3,'tri',3)",
    );
    d.table("table: dbo.t\ncolumns:\n  i: {type: bigint}\n  w: {type: varchar(10)}\n  n: {type: int, nullable: false}\n");
    let offline = ok(d.run(&["plan", "--format", "json"]));
    let offline: serde_json::Value = serde_json::from_str(&stdout(&offline)).unwrap();
    assert!(offline["data"].get("cost").is_none());
    d.commit();
    let artifact = d.root.join("deployment.json");
    for compressed in [false, true] {
        if compressed {
            on_server(
                own.connection(),
                "ALTER TABLE dbo.t REBUILD WITH(DATA_COMPRESSION=ROW)",
            );
        }
        let out = ok(d.run(&[
            "plan",
            "--db",
            own.connection(),
            "--format",
            "json",
            "--out",
            artifact.to_str().unwrap(),
        ]));
        envelope_matches_schema(
            &jsonschema::validator_for(&envelope_schema()).unwrap(),
            "plan",
            &out,
        );
        let report: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
        let cost = &report["data"]["cost"];
        assert_eq!(cost["status"], "available");
        assert_eq!(cost["engine"], "sqlserver");
        let saved_text = std::fs::read_to_string(&artifact).unwrap();
        let saved: pbps_model::SavedPlan = serde_json::from_str(&saved_text).unwrap();
        let saved_json: serde_json::Value = serde_json::from_str(&saved_text).unwrap();
        assert!(saved_json.get("cost").is_none());
        let costs = cost["changes"].as_array().unwrap();
        assert_eq!(costs.len(), 3);
        assert_eq!(costs.len(), saved.changes.changes.len());
        for (index, change) in saved.changes.changes.iter().enumerate() {
            let c = &costs[index];
            assert_eq!(c["change_index"], index);
            assert_eq!(c["status"], "available");
            assert_eq!(c["rows"]["count"], 3);
            assert_eq!(c["lock"], "Sch-M");
            assert_eq!(c["blocks"], "reads and writes");
            let rewrites =
                if let pbps_model::Change::Column(pbps_model::ColumnChange::AlterColumnType {
                    column,
                    ..
                }) = &change.change
                {
                    match column.name.raw() {
                        "i" => !compressed,
                        "w" => false,
                        other => panic!("unexpected column {other}"),
                    }
                } else {
                    assert!(matches!(
                        change.change,
                        pbps_model::Change::Column(
                            pbps_model::ColumnChange::AlterColumnNullability { .. }
                        )
                    ));
                    true
                };
            assert_eq!(c["rewrite"]["value"], if rewrites { "yes" } else { "no" });
            assert_eq!(
                c["reads"]["value"],
                if rewrites { "every_row" } else { "nothing" }
            );
            if rewrites {
                assert!(c["about"].as_str().unwrap().contains("in-place"));
            }
        }
        assert_eq!(
            saved.changes.risks(),
            [pbps_model::RiskClass::NotNull].into_iter().collect()
        );
        let human = stdout(&ok(d.run(&["plan", "--db", own.connection()])));
        assert!(human.contains("in-place row updates") && human.contains("approximately 3"));
        let applied = d.run(&[
            "apply",
            "--db",
            own.connection(),
            "--plan",
            artifact.to_str().unwrap(),
            "--checksum",
            &plan_checksum(&artifact),
        ]);
        assert_ne!(code(&applied), 0);
        assert!(stderr(&applied).contains("--allow"), "{}", stderr(&applied));
    }
}

#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB"]
fn a_connected_sql_server_plan_names_inapplicable_postgres_checks_in_json() {
    let server = std::env::var("PBPS_TEST_DB").expect("PBPS_TEST_DB");
    let own = OwnDatabase::new(&server, "plan-json");
    let d = Demo::new("connected-plan-json");
    d.table(ONE_COLUMN);
    let assert_ok = |o: Output| {
        assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
        o
    };
    assert_ok(d.run(&["plan"]));
    d.commit();
    assert_ok(d.run(&["bootstrap", "--db", own.connection()]));
    d.table(
        "table: dbo.t\ncolumns:\n  id: {type: bigint, nullable: false}\n  label: {type: int}\n",
    );
    assert_ok(d.run(&["plan"]));
    d.commit();
    let artifact = d.root.join("deployment.json");
    let sql = d.root.join("deployment.sql");
    let o = assert_ok(d.run(&[
        "plan",
        "--db",
        own.connection(),
        "--format",
        "json",
        "--out",
        artifact.to_str().unwrap(),
        "--sql",
        sql.to_str().unwrap(),
    ]));
    let report: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(report["result"], "ok", "{report}");
    assert_eq!(report["data"]["changes"], 1, "{report}");
    let check = &report["data"]["connected_checks"][0];
    assert_eq!(check["name"], "permission_support");
    assert_eq!(check["engine"], "SQL Server");
    assert_eq!(check["status"], "not_applicable");
    assert!(check["message"].as_str().unwrap().contains("PostgreSQL"));
    // By name, not by position: the list grows as checks are added, and a
    // positional read turns any addition into this test's failure.
    let drop_check = report["data"]["connected_checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "drop_blockers")
        .unwrap_or_else(|| panic!("missing drop_blockers: {report}"));
    assert_eq!(drop_check["engine"], "SQL Server");
    assert_eq!(drop_check["status"], "unavailable");
    assert!(
        drop_check["message"]
            .as_str()
            .unwrap()
            .contains("not implemented")
    );
    for name in [
        "owned_targets",
        "unrevocable_grants",
        "missing_roles",
        "rename_evidence",
        "before_a_rebuild",
    ] {
        let check = report["data"]["connected_checks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == name)
            .unwrap_or_else(|| panic!("missing {name}: {report}"));
        assert_eq!(check["engine"], "SQL Server", "{check}");
        assert_eq!(check["status"], "not_applicable", "{check}");
        assert!(
            check["message"]
                .as_str()
                .unwrap()
                .contains("does not apply"),
            "{check}"
        );
    }
    let cost = &report["data"]["cost"];
    assert_eq!(cost["status"], "unavailable");
    assert_eq!(cost["engine"], "sqlserver");
    assert!(
        cost["reason"]
            .as_str()
            .unwrap()
            .contains("operational_cost")
    );
    assert!(
        cost["reason"]
            .as_str()
            .unwrap()
            .contains("column type and nullability changes")
    );
    envelope_matches_schema(
        &jsonschema::validator_for(&envelope_schema()).unwrap(),
        "plan",
        &o,
    );
    let human = stdout(&assert_ok(d.run(&["plan", "--db", own.connection()])));
    assert!(human.contains("this plan contains none"));
    let saved: pbps_model::SavedPlan =
        serde_json::from_str(&std::fs::read_to_string(&artifact).unwrap()).unwrap();
    assert_eq!(saved.changes.changes.len(), 1);
    let saved_json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&artifact).unwrap()).unwrap();
    assert!(saved_json.get("cost").is_none());
    assert!(
        !std::fs::read_to_string(&artifact)
            .unwrap()
            .contains("connected_checks")
    );
    assert!(std::fs::read_to_string(&sql).unwrap().contains("label"));
    assert_ok(d.run(&[
        "apply",
        "--db",
        own.connection(),
        "--plan",
        artifact.to_str().unwrap(),
        "--checksum",
        &plan_checksum(&artifact),
    ]));
}

/// One text cell from the server under test.
fn text_on_server(connection: &str, sql: &str) -> String {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let mut conn = connect_live(connection).await.unwrap();
            conn.query(sql).await.unwrap()[0]
                .try_get_at::<&str>(0)
                .unwrap()
                .unwrap()
                .to_owned()
        })
}

/// #1205 on SQL Server: `NVARCHAR(128)` counts UTF-16 code units, so the
/// operator is cut in that measure — 64 emoji, not 128 — and never inside a
/// surrogate pair, which the engine refuses as invalid UTF-16.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB"]
fn an_operator_wider_than_the_ledger_column_is_recorded_cut_to_it() {
    let server = std::env::var("PBPS_TEST_DB").expect("PBPS_TEST_DB");
    let own = OwnDatabase::new(&server, "operator_width");
    let connection = own.connection();
    let d = Demo::new("operator-width");
    d.table(ONE_COLUMN);
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();
    let built = d.run(&["bootstrap", "--db", connection]);
    assert_eq!(code(&built), 0, "{}{}", stdout(&built), stderr(&built));
    for (name, recorded) in [
        ("a".repeat(300), "a".repeat(128)),
        ("\u{1F600}".repeat(100), "\u{1F600}".repeat(64)),
        (
            format!("a{}", "\u{1F600}".repeat(100)),
            format!("a{}", "\u{1F600}".repeat(63)),
        ),
    ] {
        d.git(&["config", "user.name", &name]);
        let baseline = d.run(&["baseline", "--db", connection, "--reason", "wide operator"]);
        assert_eq!(
            code(&baseline),
            0,
            "{}{}",
            stdout(&baseline),
            stderr(&baseline)
        );
        let listed = d.run(&["state", "list", "--db", connection, "--format", "json"]);
        let v: serde_json::Value = serde_json::from_str(&stdout(&listed)).unwrap();
        assert_eq!(
            v["data"]["entries"][0]["operator"],
            recorded.as_str(),
            "{v}"
        );
    }
}

/// #1188 on SQL Server: the lock row names the holder's process and the
/// application name its sessions carry, `sys.dm_exec_sessions` finds them by
/// it, and the refusal and `unlock` both print that query.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB"]
fn a_lock_names_its_holders_process_and_says_how_to_find_its_session() {
    let server = std::env::var("PBPS_TEST_DB").expect("PBPS_TEST_DB");
    let own = OwnDatabase::new(&server, "lock_holder");
    let connection = own.connection();
    let assert_ok = |o: Output| {
        assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
        o
    };
    let d = Demo::new("lock-holder");
    d.table(ONE_COLUMN);
    assert_ok(d.run(&["plan"]));
    d.commit();
    assert_ok(d.run(&["bootstrap", "--db", connection]));

    // What the CLI records while it holds the lock, read from inside its own
    // apply: a DDL trigger runs in that session, beside the lock row.
    on_server(
        connection,
        "CREATE TABLE dbo.held (locked_by nvarchar(256), session_name nvarchar(128));",
    );
    on_server(
        connection,
        "CREATE TRIGGER copy_lock ON DATABASE FOR ALTER_TABLE AS
         BEGIN
           SET NOCOUNT ON;
           INSERT INTO dbo.held SELECT locked_by, APP_NAME() FROM dbo.__pbps_lock;
         END",
    );
    d.table(&format!("{ONE_COLUMN}  label: {{type: nvarchar(50)}}\n"));
    assert_ok(d.run(&["plan"]));
    d.commit();
    let plan = d.dir.join("held.json");
    assert_ok(d.run(&["plan", "--db", connection, "--out", plan.to_str().unwrap()]));
    let checksum = plan_checksum(&plan);
    assert_ok(d.run_with_env(
        &[
            "apply",
            "--db",
            connection,
            "--plan",
            plan.to_str().unwrap(),
            "--checksum",
            &checksum,
        ],
        &[("GITHUB_RUN_ID", "4242"), ("GITHUB_RUN_ATTEMPT", "2")],
    ));
    on_server(connection, "DROP TRIGGER copy_lock ON DATABASE;");
    let recorded = text_on_server(connection, "SELECT TOP (1) locked_by FROM dbo.held;");
    let session = text_on_server(connection, "SELECT TOP (1) session_name FROM dbo.held;");
    assert!(session.starts_with("pbps/"), "{session}");
    assert!(
        recorded.ends_with(&format!(
            ", CI job GitHub Actions run 4242 attempt 2, application_name \"{session}\"]"
        )),
        "{recorded}"
    );
    assert!(recorded.contains(", pid "), "{recorded}");

    // A holder that is still connected: this test's own session, taking the
    // lock the way the CLI does.
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let (mut held, name, holder) = rt.block_on(async {
        let mut conn = connect_live(connection).await.unwrap();
        let name = pbps_mssql::state::session_application_name(&mut conn)
            .await
            .unwrap();
        let holder = pbps_db::LockHolder {
            operator: "holder-1188",
            host: Some("host-1188"),
            pid: std::process::id(),
            ci_job: None,
            application_name: &name,
        }
        .render();
        pbps_mssql::state::lock(&mut conn, &holder).await.unwrap();
        (conn, name, holder)
    });
    // Found from another session by the name the row recorded. That session
    // is this process's too, so it carries the same name and is left out.
    let lookup = format!("FROM sys.dm_exec_sessions WHERE program_name = N'{name}'");
    assert_eq!(
        text_on_server(
            connection,
            &format!("SELECT CONVERT(nvarchar(10), count(*)) {lookup} AND session_id <> @@SPID;")
        ),
        "1",
        "{holder}"
    );

    let denied = d.run(&["baseline", "--db", connection, "--reason", "second holder"]);
    assert_eq!(code(&denied), 1, "{}{}", stdout(&denied), stderr(&denied));
    for expected in [holder.as_str(), lookup.as_str()] {
        assert!(stderr(&denied).contains(expected), "{}", stderr(&denied));
    }
    let released = assert_ok(d.run(&["unlock", "--db", connection]));
    for expected in [holder.as_str(), lookup.as_str()] {
        assert!(
            stdout(&released).contains(expected),
            "{}",
            stdout(&released)
        );
    }
    rt.block_on(async { held.execute("SELECT 1;").await.unwrap() });
}

#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB"]
fn a_staged_rename_checks_recreated_names_under_the_database_collation() {
    let server = std::env::var("PBPS_TEST_DB").expect("PBPS_TEST_DB");
    for (slug, collation, refuses, temporal) in [
        ("recreated_ci", "Latin1_General_100_CI_AS", true, false),
        ("recreated_cs", "Latin1_General_100_CS_AS", false, false),
        ("recreated_temporal", "Latin1_General_100_CI_AS", true, true),
    ] {
        let own = OwnDatabase::new(&server, slug);
        on_server(
            &server,
            &format!("ALTER DATABASE [{}] COLLATE {collation}", own.name),
        );
        let connection = own.connection();
        let d = Demo::new(slug);
        d.table(&ONE_COLUMN.replace("table: dbo.t", "table: dbo.T"));
        assert_eq!(code(&d.run(&["plan"])), 0);
        d.commit();
        let bootstrap = d.run(&["bootstrap", "--db", connection]);
        assert_eq!(code(&bootstrap), 0, "{}", stderr(&bootstrap));
        on_server(connection, "CREATE SCHEMA moved");
        d.table(&ONE_COLUMN.replace("table: dbo.t", "table: moved.u\nrenamed_from: dbo.T"));
        assert_eq!(code(&d.run(&["plan"])), 0);
        d.commit();
        let plan = d.dir.join("staged.json");
        let planned = d.run(&[
            "plan",
            "--db",
            connection,
            "--staged",
            "--out",
            plan.to_str().unwrap(),
        ]);
        assert_eq!(
            code(&planned),
            0,
            "{}{}",
            stdout(&planned),
            stderr(&planned)
        );
        let columns = if temporal {
            "impostor int, starts_at datetime2 GENERATED ALWAYS AS ROW START NOT NULL DEFAULT SYSUTCDATETIME(), ends_at datetime2 GENERATED ALWAYS AS ROW END NOT NULL DEFAULT CONVERT(datetime2, '9999-12-31 23:59:59.9999999'), PERIOD FOR SYSTEM_TIME (starts_at, ends_at)"
        } else {
            "impostor int"
        };
        let create = format!("CREATE TABLE dbo.t ({columns})").replace('\'', "''");
        on_server(
            connection,
            &format!(
                r#"
            CREATE TRIGGER recreate_source ON DATABASE FOR RENAME, ALTER_SCHEMA AS
            BEGIN
              SET NOCOUNT ON;
              IF OBJECT_ID(N'dbo.T', N'U') IS NULL AND OBJECT_ID(N'dbo.t', N'U') IS NULL
                EXEC(N'{create}');
            END
        "#
            ),
        );
        let apply = |resume| {
            let checksum = plan_checksum(&plan);
            let mut args = vec![
                "apply",
                "--db",
                connection,
                "--plan",
                plan.to_str().unwrap(),
                "--checksum",
                &checksum,
                "--allow",
                "rename",
                "--staged",
            ];
            if resume {
                args.push("--resume");
            }
            d.run(&args)
        };
        let applied = apply(false);
        if refuses {
            assert_eq!(
                code(&applied),
                1,
                "{}{}",
                stdout(&applied),
                stderr(&applied)
            );
            assert!(stderr(&applied).contains("dbo.T"), "{}", stderr(&applied));
            let resumed = apply(true);
            assert_eq!(
                code(&resumed),
                1,
                "{}{}",
                stdout(&resumed),
                stderr(&resumed)
            );
            on_server(
                connection,
                "IF EXISTS (SELECT 1 FROM dbo.__pbps_state WHERE kind = 'apply') THROW 51000, 'recreated source was recorded as success', 1;",
            );
            on_server(
                connection,
                "DROP TRIGGER recreate_source ON DATABASE; DROP TABLE dbo.t;",
            );
            let repaired = apply(true);
            assert_eq!(
                code(&repaired),
                0,
                "{}{}",
                stdout(&repaired),
                stderr(&repaired)
            );
        } else {
            // Under CS these are distinct names: dbo.t is legitimately unmanaged.
            assert_eq!(
                code(&applied),
                0,
                "{}{}",
                stdout(&applied),
                stderr(&applied)
            );
            on_server(
                connection,
                "IF OBJECT_ID(N'dbo.t', N'U') IS NULL THROW 51000, 'missing independent lowercase table', 1;",
            );
        }
        let verified = d.run(&["verify", "--db", connection]);
        assert_eq!(
            code(&verified),
            0,
            "{}{}",
            stdout(&verified),
            stderr(&verified)
        );
    }
}

#[test]
fn constraint_name_collisions_are_refused_before_connecting_on_both_dialects() {
    // Network-server dialects with `app.` schema and TCP targets (SQLite allows only `main`).
    for (dialect, unreachable) in [
        (
            "mssql",
            "Server=127.0.0.1,1;User Id=sa;Password=no;TrustServerCertificate=true",
        ),
        (
            "postgres",
            "host=127.0.0.1 port=1 user=postgres password=no dbname=none",
        ),
    ] {
        let d = Demo::new(&format!("constraint-names-{dialect}"));
        std::fs::write(d.dir.join("pbps.yml"), format!("dialect: {dialect}\n")).unwrap();
        let declaration = "table: app.t\ncolumns:\n  id: {type: int, nullable: false}\nprimary_key: [id]\nchecks:\n  shared: id > 0\nforeign_keys:\n  shared:\n    columns: [id]\n    references: app.t(id)\n";
        d.table(declaration);
        assert_eq!(code(&d.run(&["plan"])), 0);
        d.commit();
        for command in [
            vec!["validate"],
            vec!["plan", "--db", unreachable],
            vec!["bootstrap", "--db", unreachable],
        ] {
            let out = d.run(&command);
            assert_ne!(code(&out), 0, "{dialect} {command:?}: {}", stdout(&out));
            let message = format!("{}{}", stdout(&out), stderr(&out));
            for expected in ["foreign key", "check constraint", "`shared`"] {
                assert!(
                    message.contains(expected),
                    "{dialect} {command:?}: {message}"
                );
            }
            assert!(
                !message.contains("127.0.0.1"),
                "must refuse before connecting: {message}"
            );
        }
        d.table(&declaration.replace("foreign_keys:\n  shared:", "foreign_keys:\n  fk_t:"));
        let out = d.run(&["validate"]);
        assert_eq!(code(&out), 0, "{dialect}: {}{}", stdout(&out), stderr(&out));
    }
}

#[test]
#[ignore = "needs a live database; run the engine's live-test script"]
fn a_referenced_key_replacement_applies_and_the_next_plan_is_empty() {
    let server = std::env::var("PBPS_TEST_DB").expect("set PBPS_TEST_DB");
    for kind in ["index", "unique", "primary"] {
        for staged in [false, true] {
            let slug = format!("referenced_key_{kind}_{staged}");
            let own = OwnDatabase::new(&server, &slug);
            let connection = own.connection();
            let d = Demo::new(&slug);

            let key = if kind == "primary" {
                "primary_key: {name: old_key, columns: [id]}\n"
            } else if kind == "index" {
                "indexes:\n  old_key: {columns: [id], unique: true}\n"
            } else {
                "unique:\n  old_key: [id]\n"
            };
            let parent =
                format!("table: dbo.t\ncolumns:\n  id: {{type: int, nullable: false}}\n{key}");
            d.table(&parent);
            std::fs::write(d.dir.join("schema/child.yml"),
                "table: dbo.child\ncolumns:\n  id: {type: int}\nforeign_keys:\n  fk_child:\n    columns: [id]\n    references: dbo.t(id)\n").unwrap();
            let must_succeed = |out: Output| {
                assert_eq!(code(&out), 0, "{}{}", stdout(&out), stderr(&out));
            };
            must_succeed(d.run(&["plan"]));
            d.commit();
            must_succeed(d.run(&["bootstrap", "--db", connection]));
            on_server(
                connection,
                "INSERT INTO dbo.t (id) VALUES (1); INSERT INTO dbo.child (id) VALUES (1);",
            );
            d.table(&parent.replace("old_key", "new_key"));
            must_succeed(d.run(&["plan"]));
            d.commit();
            let path = d.dir.join("key-plan.json");
            let mut args = vec!["plan", "--db", connection, "--out", path.to_str().unwrap()];
            if staged {
                args.push("--staged");
            }
            let planned = d.run(&args);
            if staged {
                assert_eq!(code(&planned), 1);
                assert!(stderr(&planned).contains("--staged applies one logical change"));
                assert!(!path.exists());
                continue;
            }
            must_succeed(planned);
            let saved: pbps_model::SavedPlan =
                serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
            assert_eq!(saved.changes.changes.len(), 4, "{:?}", saved.changes);
            assert!(
                matches!(&saved.changes.changes[0].change, pbps_model::Change::Constraint(pbps_model::ConstraintChange::DropForeignKey {name, ..}) if name.raw() == "fk_child")
            );
            assert!(
                matches!(&saved.changes.changes[3].change, pbps_model::Change::Constraint(pbps_model::ConstraintChange::AddForeignKey {name, ..}) if name.raw() == "fk_child")
            );
            let checksum = plan_checksum(&path);
            let mut args = vec![
                "apply",
                "--db",
                connection,
                "--plan",
                path.to_str().unwrap(),
                "--checksum",
                &checksum,
                "--allow",
                "destructive,constraint",
            ];
            if staged {
                args.push("--staged");
            }
            must_succeed(d.run(&args));
            assert!(
                try_on_server(connection, "INSERT INTO dbo.child (id) VALUES (2)").is_err(),
                "the recreated FK must still reject an orphan"
            );
            must_succeed(d.run(&["verify", "--db", connection]));
            must_succeed(d.run(&["plan", "--db", connection, "--out", path.to_str().unwrap()]));
            let next: pbps_model::SavedPlan =
                serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
            assert!(next.changes.is_empty(), "{:?}", next.changes);
        }
    }
}

#[test]
#[ignore = "needs a live database; run the engine's live-test script"]
fn external_referenced_key_dependencies_are_refused_before_planning_and_writing() {
    let server = std::env::var("PBPS_TEST_DB").expect("set PBPS_TEST_DB");
    for kind in ["index", "unique", "primary"] {
        let slug = format!("external_key_{kind}");
        let own = OwnDatabase::new(&server, &slug);
        let connection = own.connection();
        let d = Demo::new(&slug);

        let key = if kind == "primary" {
            "primary_key: {name: old_key, columns: [id]}\nunique:\n  other_key: [code]\n"
        } else if kind == "index" {
            "indexes:\n  old_key: {columns: [id], unique: true}\nunique:\n  other_key: [code]\n"
        } else {
            "unique:\n  old_key: [id]\n  other_key: [code]\n"
        };
        let parent = format!(
            "table: dbo.t\ncolumns:\n  id: {{type: int, nullable: false}}\n  code: {{type: int, nullable: false}}\n{key}"
        );
        let success = |out: Output| assert_eq!(code(&out), 0, "{}{}", stdout(&out), stderr(&out));
        d.table(&parent);
        success(d.run(&["plan"]));
        d.commit();
        success(d.run(&["bootstrap", "--db", connection]));
        on_server(connection, "CREATE SCHEMA outside");
        let external =
            "CREATE TABLE outside.child (id int CONSTRAINT external_fk REFERENCES dbo.t(id))";
        on_server(connection, external);
        d.table(&parent.replace("old_key", "new_key"));
        success(d.run(&["plan"]));
        d.commit();
        let path = d.dir.join("external-key-plan.json");
        let refused = d.run(&["plan", "--db", connection, "--out", path.to_str().unwrap()]);
        assert_eq!(
            code(&refused),
            1,
            "{}{}",
            stdout(&refused),
            stderr(&refused)
        );
        assert!(
            stderr(&refused).contains("drop_blockers")
                && stderr(&refused).contains("outside.child"),
            "{}",
            stderr(&refused)
        );
        assert!(
            !path.exists(),
            "a refused plan must not produce an artifact"
        );
        on_server(connection, "DROP TABLE outside.child");
        // Another external FK still exists, but its backing key is unchanged.
        on_server(
            connection,
            "CREATE TABLE outside.unrelated (code int CONSTRAINT unrelated_fk REFERENCES dbo.t(code))",
        );
        success(d.run(&["plan", "--db", connection, "--out", path.to_str().unwrap()]));
        let checksum = plan_checksum(&path);
        // An unmanaged dependency arriving after approval must be caught again.
        on_server(connection, external);
        let args = [
            "apply",
            "--db",
            connection,
            "--plan",
            path.to_str().unwrap(),
            "--checksum",
            &checksum,
            "--allow",
            "destructive,constraint",
        ];
        let refused = d.run(&args);
        assert_eq!(
            code(&refused),
            1,
            "{}{}",
            stdout(&refused),
            stderr(&refused)
        );
        assert!(
            stderr(&refused).contains("drop_blockers")
                && stderr(&refused).contains("outside.child"),
            "{}",
            stderr(&refused)
        );
        on_server(
            connection,
            "IF NOT EXISTS (SELECT 1 FROM sys.indexes WHERE object_id=OBJECT_ID('dbo.t') AND name='old_key') OR EXISTS (SELECT 1 FROM sys.indexes WHERE object_id=OBJECT_ID('dbo.t') AND name='new_key') THROW 50000, 'refused apply changed the key', 1;",
        );
        on_server(connection, "DROP TABLE outside.child");
        success(d.run(&args));
        // The unrelated external dependency survives this permitted replacement.
        assert!(
            try_on_server(
                connection,
                "INSERT INTO outside.unrelated (code) VALUES (99)"
            )
            .is_err()
        );
    }
}

#[test]
#[ignore = "needs a live database; run the engine's live-test script"]
fn nonstandard_foreign_key_state_refuses_key_replacement_before_writing() {
    let server = std::env::var("PBPS_TEST_DB").expect("set PBPS_TEST_DB");
    for (state, orphan) in [
        ("disabled", false),
        ("disabled", true),
        ("untrusted", false),
        ("untrusted", true),
        ("NOT FOR REPLICATION", false),
    ] {
        let slug = format!("key_state177_{}_{}", state.replace(' ', "_"), orphan);
        let own = OwnDatabase::new(&server, &slug);
        let connection = own.connection();
        let d = Demo::new(&slug);
        let parent = "table: dbo.t\ncolumns:\n  id: {type: int, nullable: false}\nunique:\n  old_key: [id]\n";
        d.table(parent);
        std::fs::write(d.dir.join("schema/child.yml"),
            "table: dbo.child\ncolumns:\n  id: {type: int}\nforeign_keys:\n  fk_child:\n    columns: [id]\n    references: dbo.t(id)\n").unwrap();
        let success = |out: Output| assert_eq!(code(&out), 0, "{}{}", stdout(&out), stderr(&out));
        success(d.run(&["plan"]));
        d.commit();
        success(d.run(&["bootstrap", "--db", connection]));
        on_server(
            connection,
            "INSERT INTO dbo.t VALUES (1); INSERT INTO dbo.child VALUES (1);",
        );
        d.table(&parent.replace("old_key", "new_key"));
        success(d.run(&["plan"]));
        d.commit();
        let approved = d.dir.join("approved.json");
        success(d.run(&[
            "plan",
            "--db",
            connection,
            "--out",
            approved.to_str().unwrap(),
        ]));
        let checksum = plan_checksum(&approved);
        if state == "NOT FOR REPLICATION" {
            on_server(
                connection,
                "ALTER TABLE dbo.child DROP CONSTRAINT fk_child; ALTER TABLE dbo.child ADD CONSTRAINT fk_child FOREIGN KEY(id) REFERENCES dbo.t(id) NOT FOR REPLICATION;",
            );
        } else {
            on_server(
                connection,
                "ALTER TABLE dbo.child NOCHECK CONSTRAINT fk_child;",
            );
            if orphan {
                on_server(connection, "INSERT INTO dbo.child VALUES (2);");
            }
            if state == "untrusted" {
                on_server(
                    connection,
                    "ALTER TABLE dbo.child CHECK CONSTRAINT fk_child;",
                );
            }
        }
        let (disabled, untrusted, replication) = match state {
            "disabled" => (1, 1, 0),
            "untrusted" => (0, 1, 0),
            "NOT FOR REPLICATION" => (0, 1, 1),
            _ => unreachable!(),
        };
        let unchanged = format!(
            "IF NOT EXISTS (SELECT 1 FROM sys.foreign_keys WHERE parent_object_id=OBJECT_ID('dbo.child') AND name='fk_child' AND is_disabled={disabled} AND is_not_trusted={untrusted} AND is_not_for_replication={replication}) THROW 50000, 'FK enforcement state changed', 1; IF NOT EXISTS (SELECT 1 FROM sys.indexes WHERE object_id=OBJECT_ID('dbo.t') AND name='old_key') OR EXISTS (SELECT 1 FROM sys.indexes WHERE object_id=OBJECT_ID('dbo.t') AND name='new_key') THROW 50000, 'key replacement ran', 1;"
        );
        on_server(connection, &unchanged);
        let verify = d.run(&["verify", "--db", connection, "--format", "json"]);
        assert_eq!(
            code(&verify),
            FINDING,
            "{state}: {}{}",
            stdout(&verify),
            stderr(&verify)
        );
        assert!(
            stdout(&verify).contains("fk_child") && stdout(&verify).contains(state),
            "{}",
            stdout(&verify)
        );
        let refused_path = d.dir.join("refused.json");
        let refused = d.run(&[
            "plan",
            "--db",
            connection,
            "--out",
            refused_path.to_str().unwrap(),
        ]);
        assert_eq!(
            code(&refused),
            1,
            "{state}: {}{}",
            stdout(&refused),
            stderr(&refused)
        );
        assert!(
            stderr(&refused).contains("fk_child") && stderr(&refused).contains(state),
            "{}",
            stderr(&refused)
        );
        assert!(!refused_path.exists());
        let args = [
            "apply",
            "--db",
            connection,
            "--plan",
            approved.to_str().unwrap(),
            "--checksum",
            &checksum,
            "--allow",
            "destructive,constraint",
        ];
        let refused = d.run(&args);
        assert_eq!(
            code(&refused),
            1,
            "{state}: {}{}",
            stdout(&refused),
            stderr(&refused)
        );
        assert!(
            stderr(&refused).contains("fk_child") && stderr(&refused).contains(state),
            "{}",
            stderr(&refused)
        );
        on_server(connection, &unchanged);
        // Once the operator restores the declared semantics, the same approved
        // plan is valid. Repairing the foreign key is never an implicit step.
        if state == "NOT FOR REPLICATION" {
            on_server(
                connection,
                "ALTER TABLE dbo.child DROP CONSTRAINT fk_child; ALTER TABLE dbo.child ADD CONSTRAINT fk_child FOREIGN KEY(id) REFERENCES dbo.t(id);",
            );
        } else {
            on_server(
                connection,
                "DELETE FROM dbo.child WHERE id=2; ALTER TABLE dbo.child WITH CHECK CHECK CONSTRAINT fk_child;",
            );
        }
        success(d.run(&args));
        success(d.run(&["verify", "--db", connection]));
    }
}

#[test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
fn retyped_defaults_and_referenced_keys_apply_through_the_saved_plan_gate() {
    let server = std::env::var("PBPS_TEST_DB").expect("PBPS_TEST_DB is set");
    for key in [false, true] {
        let own = OwnDatabase::new(
            &server,
            if key {
                "retypekey180"
            } else {
                "retypedefault180"
            },
        );
        let connection = own.connection();
        let d = Demo::new(if key {
            "retypekey180"
        } else {
            "retypedefault180"
        });
        let declarations = |ty: &str| {
            format!(
                "table: dbo.t\ncolumns:\n  n: {{type: {ty}, nullable: false, default: \"1\"}}\n{}",
                if key {
                    "primary_key: {name: pk_t, columns: ['n']}\n"
                } else {
                    ""
                }
            )
        };
        let child = |ty: &str| {
            format!(
                "table: dbo.child\ncolumns:\n  n: {{type: {ty}}}\nforeign_keys:\n  fk_child:\n    columns: ['n']\n    references: dbo.t(n)\n"
            )
        };
        d.table(&declarations("int"));
        if key {
            std::fs::write(d.dir.join("schema/dbo.child.yml"), child("int")).unwrap();
        }
        let o = d.run(&["plan"]);
        assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
        d.commit();
        let o = d.run(&["bootstrap", "--db", connection]);
        assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
        d.table(&declarations("bigint"));
        if key {
            std::fs::write(d.dir.join("schema/dbo.child.yml"), child("bigint")).unwrap();
        }
        let o = d.run(&["plan"]);
        assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
        d.commit();
        let path = d.dir.join("plan.json");
        let o = d.run(&["plan", "--db", connection, "--out", path.to_str().unwrap()]);
        assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
        let saved = std::fs::read_to_string(&path).unwrap();
        assert!(!saved.contains("alter_column_default"), "{saved}");
        assert_eq!(saved.contains("drop_foreign_key"), key, "{saved}");
        assert_eq!(saved.contains("set_primary_key"), key, "{saved}");
        let checksum = plan_checksum(&path);
        let mut args = vec![
            "apply",
            "--db",
            connection,
            "--plan",
            path.to_str().unwrap(),
            "--checksum",
            &checksum,
        ];
        if key {
            let refused = d.run(&args);
            assert_ne!(
                code(&refused),
                0,
                "rebuilding keys retains ordinary approval risks"
            );
            args.extend(["--allow", "constraint,destructive"]);
        }
        let o = d.run(&args);
        assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
        let o = d.run(&["verify", "--db", connection]);
        assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
        let o = d.run(&["plan", "--db", connection]);
        assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
        assert!(stdout(&o).contains("No changes"), "{}", stdout(&o));
    }
}

#[test]
#[ignore = "needs a live SQL Server; run scripts/live-tests.sh"]
fn unmodelled_check_and_unique_enforcement_refuses_connected_retypes_before_writes() {
    let server = std::env::var("PBPS_TEST_DB").expect("PBPS_TEST_DB is set");
    for unique in [false, true] {
        let own = OwnDatabase::new(
            &server,
            if unique {
                "retype_unique_guard180"
            } else {
                "retype_check_guard180"
            },
        );
        let connection = own.connection();
        let d = Demo::new(if unique {
            "retype_unique_guard180"
        } else {
            "retype_check_guard180"
        });
        let declarations = |ty: &str| {
            format!(
                "table: dbo.t\ncolumns:\n  id: {{type: {ty}, nullable: false}}\n{}",
                if unique {
                    "unique:\n  uq: [id]\n"
                } else {
                    "checks:\n  ck: id > 0\n"
                }
            )
        };
        d.table(&declarations("int"));
        assert_eq!(code(&d.run(&["plan"])), 0);
        d.commit();
        let o = d.run(&["bootstrap", "--db", connection]);
        assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
        d.table(&declarations("bigint"));
        assert_eq!(code(&d.run(&["plan"])), 0);
        d.commit();
        let path = d.dir.join("plan.json");
        let o = d.run(&["plan", "--db", connection, "--out", path.to_str().unwrap()]);
        assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
        let checksum = plan_checksum(&path);
        on_server(
            connection,
            if unique {
                "ALTER TABLE dbo.t DROP CONSTRAINT uq; ALTER TABLE dbo.t ADD CONSTRAINT uq UNIQUE(id) WITH (IGNORE_DUP_KEY=ON);"
            } else {
                "ALTER TABLE dbo.t NOCHECK CONSTRAINT ck;"
            },
        );
        let expected = if unique {
            "IGNORE_DUP_KEY"
        } else {
            "check constraint `ck`"
        };
        let verify = d.run(&["verify", "--db", connection]);
        assert_ne!(code(&verify), 0);
        assert!(format!("{}{}", stdout(&verify), stderr(&verify)).contains(expected));
        for args in [
            vec!["plan", "--db", connection],
            vec![
                "apply",
                "--db",
                connection,
                "--plan",
                path.to_str().unwrap(),
                "--checksum",
                &checksum,
                "--allow",
                "constraint,destructive",
            ],
        ] {
            let o = d.run(&args);
            assert_ne!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
            assert!(
                format!("{}{}", stdout(&o), stderr(&o)).contains(expected),
                "{}{}",
                stdout(&o),
                stderr(&o)
            );
        }
        on_server(
            connection,
            "IF NOT EXISTS (SELECT 1 FROM sys.columns WHERE object_id=OBJECT_ID('dbo.t') AND name='id' AND system_type_id=56) THROW 50000, 'refused retype changed the column', 1;",
        );
    }
}

#[test]
fn offline_validation_names_unchecked_key_spelling_without_refusing_valid_declarations() {
    let mut missing = Vec::new();
    for (i, (dialect, ty, key, should_note)) in [
        ("postgres", "integer", "01", true),
        ("postgres", "uuid", "not-a-uuid", true),
        ("postgres", "varchar(3)", "abcdef", true),
        ("postgres", "character(5)", "ab  ", true),
        ("postgres", "text", "only", false),
        ("postgres", "varchar", "only", false),
        ("mssql", "integer", "01", true),
        (
            "mssql",
            "uniqueidentifier",
            "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa",
            true,
        ),
        ("mssql", "nvarchar(3)", "abcdef", true),
        ("mssql", "varchar(8)", "漢", true),
        // No SQL Server row is exempt here, and that is a fact about the
        // engine rather than an omission: the only conversion that preserves a
        // key is `nvarchar(max)` (DECISIONS 469), which this engine will not
        // accept as a key column at all. So every declared SQL Server key
        // earns the note, and PostgreSQL's two exempt rows above are the
        // negative control for both.
    ]
    .into_iter()
    .enumerate()
    {
        let d = Demo::new(&format!("key-spelling211-{i}"));
        std::fs::write(d.dir.join("pbps.yml"), format!("dialect: {dialect}\n")).unwrap();
        d.table(&format!("table: dbo.t\ncolumns:\n  code: {{type: {ty}, nullable: false}}\nprimary_key: {{name: pk_t, columns: [code]}}\ndata:\n  mode: exact\n  rows:\n    '{key}': {{}}\n"));
        let out = d.run(&["validate", "--format", "json"]);
        assert_eq!(
            code(&out),
            0,
            "{dialect}/{ty}: {}{}",
            stdout(&out),
            stderr(&out)
        );
        let json: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
        let notes: Vec<_> = json["findings"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|f| f["id"] == "dialect.not-checked")
            .collect();
        let spelling: Vec<_> = notes
            .iter()
            .filter(|f| f["message"].as_str().unwrap().contains("spelling"))
            .collect();
        if spelling.len() != usize::from(should_note) {
            missing.push(format!(
                "{dialect}/{ty}: expected spelling note={should_note}, got {notes:?}"
            ));
        }
        for note in spelling {
            assert_eq!(note["severity"], "note");
            let message = note["message"].as_str().unwrap();
            assert!(
                message.contains("dbo.t")
                    && message.contains("code")
                    && message.contains("plan --db"),
                "{message}"
            );
            // The two engines promise different things, and the note has to
            // say which (issue #528). PostgreSQL requires the read-back to
            // equal the declared spelling, for a key as well as a cell. SQL
            // Server aliases a key's spelling at read time (DECISIONS 71), so
            // its note names conversion and collision and explicitly does not
            // promise the spelling check.
            if dialect == "postgres" {
                assert!(
                    message.contains("reads back with the same spelling"),
                    "{message}"
                );
            } else {
                assert!(
                    !message.contains("reads back with the same spelling"),
                    "the SQL Server note must not promise a check it does not make: {message}"
                );
                assert!(message.contains("one row once converted"), "{message}");
                assert!(
                    message.contains("does not require the engine to spell a key back as written"),
                    "{message}"
                );
                assert!(message.contains("`01`"), "{message}");
            }
        }
        if !should_note {
            assert!(
                notes.is_empty(),
                "identity text needs no single-key note: {notes:?}"
            );
        }
    }
    assert!(missing.is_empty(), "{}", missing.join("\n"));
}

/// A PostgreSQL row key holding U+0000 is not exempt from the conversion note,
/// however unbounded its column's type is (issue #526).
///
/// The identity exemption is about the conversion: unbounded text hands a key
/// back byte for byte (DECISIONS 469), so there is nothing to warn about. There
/// is one key that is not true of, and it is true of it in the strongest
/// possible way — PostgreSQL text cannot hold U+0000 at all, so the declaration
/// is refused at the first insert, and `validate` used to report it clean.
///
/// **The escape has to actually be U+0000**, or this test passes for the wrong
/// reason on a literal backslash and a zero. The first block proves it: the
/// loader reads `"bad\0key"` and `"bad\u0000key"` as the *same* mapping key,
/// which only happens if both decoded to the same one character.
#[test]
fn a_postgres_row_key_holding_a_nul_is_not_exempt_from_the_conversion_note() {
    let declaration = |ty: &str, rows: &str| {
        format!(
            "table: app.t\ncolumns:\n  code: {{type: {ty}, nullable: false}}\n\
             primary_key: {{name: pk_t, columns: [code]}}\ndata:\n  mode: exact\n  rows:\n{rows}"
        )
    };
    let nul_key = "    \"bad\\0key\": {}\n";

    // The premise. Two spellings of one escape are one key to the loader.
    let d = Demo::new("key-nul526-premise");
    std::fs::write(d.dir.join("pbps.yml"), "dialect: postgres\n").unwrap();
    d.table(&declaration(
        "text",
        "    \"bad\\0key\": {}\n    \"bad\\u0000key\": {}\n",
    ));
    let out = d.run(&["validate", "--format", "json"]);
    let json: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
    let message = json["findings"][0]["message"].as_str().unwrap_or_default();
    assert!(
        message.contains("duplicate mapping key"),
        "the two escapes must decode to the same key, or this test proves nothing: {json}"
    );

    for ty in ["text", "varchar", "character varying"] {
        let d = Demo::new(&format!("key-nul526-{}", ty.replace(' ', "-")));
        std::fs::write(d.dir.join("pbps.yml"), "dialect: postgres\n").unwrap();
        d.table(&declaration(ty, nul_key));
        let out = d.run(&["validate", "--format", "json"]);
        // A note, not a refusal: this is still the offline command that asks
        // the engine nothing, and the exit code says so.
        assert_eq!(code(&out), 0, "{ty}: {}{}", stdout(&out), stderr(&out));
        let json: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
        let notes: Vec<_> = json["findings"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|f| f["id"] == "dialect.not-checked")
            .collect();
        assert_eq!(notes.len(), 1, "{ty}: {json}");
        assert_eq!(notes[0]["severity"], "note", "{ty}: {json}");
        let message = notes[0]["message"].as_str().unwrap();
        assert!(
            message.contains("converts to") && message.contains("plan --db"),
            "{ty}: {message}"
        );

        // The negative control on the same type: an ordinary key keeps the
        // exemption, or this would be a blanket note on unbounded text.
        d.table(&declaration(ty, "    ordinary: {}\n"));
        let out = d.run(&["validate", "--format", "json"]);
        assert_eq!(code(&out), 0, "{ty}: {}{}", stdout(&out), stderr(&out));
        let json: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
        assert!(
            !json["findings"]
                .as_array()
                .unwrap()
                .iter()
                .any(|f| f["id"] == "dialect.not-checked"),
            "{ty}: {json}"
        );
    }

    // And a table that declares no rows declares no keys, so it is asked
    // nothing at all — whatever its key column's type.
    let d = Demo::new("key-nul526-empty");
    std::fs::write(d.dir.join("pbps.yml"), "dialect: postgres\n").unwrap();
    d.table(
        "table: app.t\ncolumns:\n  code: {type: text, nullable: false}\n\
         primary_key: {name: pk_t, columns: [code]}\n",
    );
    let out = d.run(&["validate", "--format", "json"]);
    assert_eq!(code(&out), 0, "{}{}", stdout(&out), stderr(&out));
    let json: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
    assert!(
        !json["findings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["id"] == "dialect.not-checked"),
        "{json}"
    );
}

#[test]
fn connected_plan_json_help_distinguishes_summary_from_saved_artifact() {
    let out = Command::new(BIN).args(["plan", "--help"]).output().unwrap();
    assert_eq!(code(&out), 0);
    let help = stdout(&out);
    assert!(
        help.contains("With --db/--env, JSON reports change counts"),
        "{help}"
    );
    assert!(help.contains("separate saved plan"), "{help}");
    assert!(help.contains("pbps explain --plan"), "{help}");
    assert!(!help.contains("Not accepted with --db/--env"), "{help}");
}

#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB"]
fn connected_plan_json_keeps_edition_warnings_without_duplicate_prose() {
    let server = std::env::var("PBPS_TEST_DB").expect("PBPS_TEST_DB is not set");
    let own = OwnDatabase::new(&server, "json-edition");
    let connection = own.connection();
    let limited = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let mut conn = connect_live(connection).await.unwrap();
            let edition = pbps_mssql::edition::edition(&mut conn).await.unwrap();
            eprintln!("edition warning control: {}", edition.name());
            !edition.supports_online()
        });
    let d = Demo::new("json-edition");
    d.table("table: dbo.t\ncolumns:\n  id: {type: int}\n");
    let initial = d.run(&["plan"]);
    assert_eq!(
        code(&initial),
        0,
        "{}{}",
        stdout(&initial),
        stderr(&initial)
    );
    d.commit();
    let bootstrapped = d.run(&["bootstrap", "--db", connection]);
    assert_eq!(
        code(&bootstrapped),
        0,
        "{}{}",
        stdout(&bootstrapped),
        stderr(&bootstrapped)
    );
    d.table("table: dbo.t\ncolumns:\n  id: {type: int}\n  added: {type: int, nullable: false, default: \"0\"}\n");
    let minted = d.run(&["plan"]);
    assert_eq!(code(&minted), 0, "{}{}", stdout(&minted), stderr(&minted));
    d.commit();
    let out = d.run(&["plan", "--db", connection, "--format", "json"]);
    assert_eq!(code(&out), 0, "{}{}", stdout(&out), stderr(&out));
    let report: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
    assert_eq!(report["result"], "ok");
    let warnings: Vec<_> = report["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["id"] == "plan.edition")
        .collect();
    assert_eq!(warnings.len(), usize::from(limited), "{report}");
    for warning in warnings {
        assert_eq!(warning["severity"], "warning");
        assert!(
            warning["message"]
                .as_str()
                .unwrap()
                .contains("rewrites every row")
        );
        assert!(
            !stderr(&out).contains(warning["message"].as_str().unwrap()),
            "{}",
            stderr(&out)
        );
    }
    let human = d.run(&["plan", "--db", connection]);
    assert_eq!(code(&human), 0, "{}{}", stdout(&human), stderr(&human));
    assert_eq!(
        stderr(&human).contains("rewrites every row"),
        limited,
        "{}",
        stderr(&human)
    );
    // A nullable addition does not carry this edition advisory on either server.
    d.table("table: dbo.t\ncolumns:\n  id: {type: int}\n  added: {type: int, default: \"0\"}\n");
    let no_warning = d.run(&["plan", "--db", connection, "--format", "json"]);
    assert_eq!(
        code(&no_warning),
        0,
        "{}{}",
        stdout(&no_warning),
        stderr(&no_warning)
    );
    let report: serde_json::Value = serde_json::from_str(&stdout(&no_warning)).unwrap();
    assert!(
        !report["findings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["id"] == "plan.edition"),
        "{report}"
    );
}

/// An online strategy the target's edition cannot run is an answered refusal,
/// so connected JSON reports it as one finding, exit 2, and writes nothing
/// (#574). The edition was read and said no; `plan.failed` would say the
/// question could not be asked. The same declarations plan on an edition that
/// has online index operations, and without the hint on this one.
#[test]
#[ignore = "needs SQL Server Express and an online-capable edition; set PBPS_TEST_EXPRESS_DB and PBPS_TEST_DB"]
fn connected_plan_json_reports_unsupported_online_edition_as_a_finding() {
    let express = std::env::var("PBPS_TEST_EXPRESS_DB").expect("PBPS_TEST_EXPRESS_DB is not set");
    let capable = std::env::var("PBPS_TEST_DB").expect("PBPS_TEST_DB is not set");
    let online = |connection: &str| {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let mut conn = connect_live(connection).await.unwrap();
                pbps_mssql::edition::edition(&mut conn)
                    .await
                    .unwrap()
                    .supports_online()
            })
    };
    assert!(
        !online(&express),
        "PBPS_TEST_EXPRESS_DB must lack online index operations"
    );
    assert!(
        online(&capable),
        "PBPS_TEST_DB must have online index operations"
    );
    let limited = OwnDatabase::new(&express, "online_edition");
    let full = OwnDatabase::new(&capable, "online_edition");

    let d = Demo::new("online-edition");
    let table = |name: &str, online: bool| {
        let strategy = if online {
            "strategy:\n  online: true\n"
        } else {
            ""
        };
        std::fs::write(
            d.dir.join(format!("schema/dbo.{name}.yml")),
            format!(
                "table: dbo.{name}\n{strategy}columns:\n  id: {{type: int, nullable: false}}\n\
                 indexes:\n  ix_{name}_id:\n    columns: [id]\n"
            ),
        )
        .unwrap();
    };
    for name in ["t", "u"] {
        std::fs::write(
            d.dir.join(format!("schema/dbo.{name}.yml")),
            format!("table: dbo.{name}\ncolumns:\n  id: {{type: int, nullable: false}}\n"),
        )
        .unwrap();
    }
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();
    for db in [&limited, &full] {
        let o = d.run(&["bootstrap", "--db", db.connection()]);
        assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    }
    for name in ["t", "u"] {
        table(name, true);
    }
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();

    let plan = d.dir.join("online-plan.json");
    let sql = d.dir.join("online-plan.sql");
    let connected = |connection: &str, json: bool| {
        let mut args = vec![
            "plan",
            "--db",
            connection,
            "--out",
            plan.to_str().unwrap(),
            "--sql",
            sql.to_str().unwrap(),
        ];
        if json {
            args.extend(["--format", "json"]);
        }
        d.run(&args)
    };
    std::fs::write(&plan, "earlier plan").unwrap();
    std::fs::write(&sql, "earlier sql").unwrap();
    let untouched = || {
        assert_eq!(std::fs::read_to_string(&plan).unwrap(), "earlier plan");
        assert_eq!(std::fs::read_to_string(&sql).unwrap(), "earlier sql");
    };

    let o = connected(limited.connection(), true);
    assert_eq!(code(&o), 2, "{}{}", stdout(&o), stderr(&o));
    let report: serde_json::Value = serde_json::from_str(&stdout(&o))
        .unwrap_or_else(|e| panic!("one JSON document ({e}): {}", stdout(&o)));
    assert_eq!(report["command"], "plan", "{report}");
    assert_eq!(report["result"], "findings", "{report}");
    let findings = report["findings"].as_array().unwrap();
    let errors: Vec<_> = findings
        .iter()
        .filter(|f| f["severity"] == "error")
        .collect();
    assert_eq!(errors.len(), 1, "{report}");
    let refusal = errors[0];
    assert_eq!(refusal["id"], "plan.online-unsupported", "{report}");
    let message = refusal["message"].as_str().unwrap();
    for named in ["dbo.t", "dbo.u", "Express"] {
        assert!(message.contains(named), "{named}: {message}");
    }
    assert!(
        refusal["remedy"]
            .as_str()
            .unwrap()
            .contains("strategy: online"),
        "{report}"
    );
    assert!(
        !findings.iter().any(|f| f["id"] == "plan.failed"),
        "{report}"
    );
    assert!(stderr(&o).is_empty(), "{}", stderr(&o));
    untouched();

    // Human output keeps its sentence and its exit.
    let o = connected(limited.connection(), false);
    assert_eq!(code(&o), 1, "{}{}", stdout(&o), stderr(&o));
    assert!(
        stderr(&o).contains("which has no online index operations"),
        "{}",
        stderr(&o)
    );
    untouched();

    // An edition with online index operations plans the same declarations.
    let o = connected(full.connection(), true);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    let report: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(report["result"], "ok", "{report}");
    assert!(
        std::fs::read_to_string(&sql)
            .unwrap()
            .contains("ONLINE = ON"),
        "{}",
        std::fs::read_to_string(&sql).unwrap()
    );

    // And this one plans them without the hint.
    for name in ["t", "u"] {
        table(name, false);
    }
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();
    let o = connected(limited.connection(), true);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    let report: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(report["result"], "ok", "{report}");
}

/// A declared child row the plan does not name stays where it is, and the
/// parent delete that would take it out is refused — with a retype of both key
/// endpoints in the same plan, and without (issue #502).
///
/// The review that prompted this proposed restoring unchanged foreign keys
/// before the DML so that `ON DELETE CASCADE` could remove an unchanged child.
/// pbps counts such a child instead (DECISIONS 55 and 73), and SPEC §7.6
/// requires a declared row the plan does not name to stay unchanged — so the
/// proposal would delete data nobody declared, which is the one thing the data
/// gate exists to prevent. The behaviour was already right; what was missing
/// was a permanent measurement of it across both shapes of plan, and of the
/// two dispositions that *are* declared and do go through.
///
/// A database per cell, because each writes state: a refusal that leaves the
/// ledger untouched and a successful apply that records one cannot share an
/// environment without one of them reading the other's.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn a_declared_child_row_survives_a_parent_delete_with_and_without_a_retype() {
    let Ok(server) = std::env::var("PBPS_TEST_DB") else {
        panic!("PBPS_TEST_DB is not set");
    };
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    // What the child's declaration says once parent `1` is gone from it.
    #[derive(Clone, Copy)]
    enum Child {
        /// Still pointing at the row the plan removes: not named by the plan,
        /// so not touched by it, so the delete is refused.
        Unchanged,
        /// Moved onto the surviving parent, in the declarations.
        Moved,
        /// Removed, in the declarations.
        Deleted,
    }
    for (cell, (retyped, child)) in [
        (false, Child::Unchanged),
        (false, Child::Moved),
        (false, Child::Deleted),
        (true, Child::Unchanged),
        (true, Child::Moved),
        (true, Child::Deleted),
    ]
    .into_iter()
    .enumerate()
    {
        let own = OwnDatabase::new(&server, &format!("child502{cell}"));
        let connection = own.connection().to_owned();
        let d = Demo::new(&format!("child502-{cell}"));
        let parent = |ty: &str, rows: &str| {
            format!(
                "table: dbo.parent\ncolumns:\n  code: {{type: {ty}, nullable: false}}\n\
                 primary_key: {{name: pk_parent, columns: [code]}}\n\
                 data:\n  mode: exact\n  rows:\n{rows}"
            )
        };
        // `on_delete: cascade` is the shape the review's proposal was about:
        // the engine would happily take the child out, and pbps refuses
        // first rather than let a cascade delete an undeclared change.
        let child_file = |ty: &str, rows: &str| {
            format!(
                "table: dbo.child\ncolumns:\n  id: {{type: int, nullable: false}}\n  \
                 parent_code: {{type: {ty}, nullable: false}}\n\
                 primary_key: {{name: pk_child, columns: [id]}}\n\
                 foreign_keys:\n  fk_child_parent:\n    columns: [parent_code]\n    \
                 references: dbo.parent(code)\n    on_delete: cascade\n\
                 data:\n  mode: exact\n  rows:\n{rows}"
            )
        };
        let write = |name: &str, body: String| {
            std::fs::write(d.dir.join("schema").join(name), body).unwrap();
        };
        write(
            "dbo.parent.yml",
            parent("int", "    \"1\": {}\n    \"2\": {}\n"),
        );
        write(
            "dbo.child.yml",
            child_file("int", "    \"10\": {parent_code: 1}\n"),
        );
        assert_eq!(code(&d.run(&["plan"])), 0);
        d.commit();
        let o = d.run(&["bootstrap", "--db", &connection]);
        assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));

        // The plan under test: parent `1` leaves the declarations, and the
        // child says one of three things about it.
        let ty = if retyped { "bigint" } else { "int" };
        write("dbo.parent.yml", parent(ty, "    \"2\": {}\n"));
        write(
            "dbo.child.yml",
            child_file(
                ty,
                match child {
                    Child::Unchanged => "    \"10\": {parent_code: 1}\n",
                    Child::Moved => "    \"10\": {parent_code: 2}\n",
                    Child::Deleted => "",
                },
            ),
        );
        d.commit();
        let plan = d.dir.join("plan.json");
        let o = d.run(&["plan", "--db", &connection, "--out", plan.to_str().unwrap()]);
        assert_eq!(code(&o), 0, "cell {cell}: {}{}", stdout(&o), stderr(&o));
        let o = d.run(&[
            "apply",
            "--db",
            &connection,
            "--plan",
            plan.to_str().unwrap(),
            "--checksum",
            &plan_checksum(&plan),
            // Wide on purpose: the subject here is the child boundary, not
            // the gate, and a refusal that came from a missing `--allow`
            // would read like the one this test is looking for.
            "--allow",
            "data-update,data-delete,destructive,constraint,narrowing,not-null,rename",
        ]);
        let out = format!("{}{}", stdout(&o), stderr(&o));
        let rows = |sql: &str| {
            rt.block_on(async {
                let mut c = connect_live(&connection).await.expect("connect");
                let r = c.query(sql).await.expect(sql);
                r[0].try_get_at::<i32>(0).unwrap().unwrap()
            })
        };
        match child {
            Child::Unchanged => {
                assert_ne!(
                    code(&o),
                    0,
                    "cell {cell}: the delete must be refused: {out}"
                );
                // And it is refused over the row that would be orphaned,
                // before any user data moves: both rows are where bootstrap
                // left them. The two plans refuse in different words — the
                // pre-delete count for the ordinary one, the rebuilt key's
                // own check when the endpoints are retyped — and naming both
                // is the point of the matrix.
                assert!(
                    out.contains("still reference dbo.parent row `1`")
                        || out.contains("no matching parent"),
                    "cell {cell}: the refusal must name the row it protects: {out}"
                );
                assert!(
                    out.contains("nothing has been changed") || out.contains("rolled back"),
                    "cell {cell}: the refusal must say the data is untouched: {out}"
                );
                assert_eq!(
                    rows("SELECT COUNT(*) FROM dbo.parent;"),
                    2,
                    "cell {cell}: the parent row must still be there: {out}"
                );
                assert_eq!(
                    rows("SELECT COUNT(*) FROM dbo.child WHERE parent_code = 1;"),
                    1,
                    "cell {cell}: the child row must be untouched: {out}"
                );
            }
            Child::Moved | Child::Deleted => {
                assert_eq!(code(&o), 0, "cell {cell}: {out}");
                let v = d.run(&["verify", "--db", &connection]);
                assert_eq!(code(&v), 0, "cell {cell}: {}{}", stdout(&v), stderr(&v));
                assert_eq!(
                    rows("SELECT COUNT(*) FROM dbo.parent;"),
                    1,
                    "cell {cell}: the declared delete ran"
                );
                assert_eq!(
                    rows("SELECT COUNT(*) FROM dbo.child;"),
                    match child {
                        Child::Moved => 1,
                        Child::Unchanged | Child::Deleted => 0,
                    },
                    "cell {cell}: the child is what its declaration says"
                );
            }
        }
    }
}

/// A foreign key held by a table this project does not declare is named by
/// `plan --db`, and named again before `apply` runs a single statement — even
/// though the widening drops no key for the older check to inspect (#503).
///
/// The wording is part of the diagnostic: the count says which of the two
/// questions were asked, and the remedy cannot say "before the drop" when the
/// plan drops nothing (DECISIONS 515).
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn an_undeclared_key_is_named_by_connected_planning_and_again_before_apply() {
    let Ok(server) = std::env::var("PBPS_TEST_DB") else {
        panic!("PBPS_TEST_DB is not set");
    };
    let own = OwnDatabase::new(&server, "extfk503");
    let connection = own.connection().to_owned();
    let d = Demo::new("extfk503-live");
    // A benign change travels with the retype, and it is ordered before it:
    // the refusal has to happen before that one runs, not after.
    let table = |code: &str, note_default: &str| {
        format!(
            "table: dbo.parent\ncolumns:\n  code: {{type: {code}, nullable: false}}\n  \
             note: {{type: varchar(10){note_default}}}\n\
             primary_key: {{name: pk_parent, columns: [code]}}\n"
        )
    };
    std::fs::write(
        d.dir.join("schema").join("dbo.parent.yml"),
        table("varchar(10)", ""),
    )
    .unwrap();
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();
    assert_eq!(
        code(&d.run(&["bootstrap", "--db", &connection])),
        0,
        "bootstrap"
    );

    // Somebody else's table, pointing at ours. It is not in the declarations
    // and never will be; pbps must not touch it, only refuse to break it.
    on_server(
        &connection,
        "CREATE TABLE dbo.ext_child (id int NOT NULL PRIMARY KEY, \
         code varchar(10) NOT NULL CONSTRAINT fk_external503 FOREIGN KEY REFERENCES dbo.parent(code));",
    );

    std::fs::write(
        d.dir.join("schema").join("dbo.parent.yml"),
        table("varchar(20)", ", default: \"''\""),
    )
    .unwrap();
    d.commit();
    let plan = d.dir.join("plan.json");
    let o = d.run(&["plan", "--db", &connection, "--out", plan.to_str().unwrap()]);
    let out = format!("{}{}", stdout(&o), stderr(&o));
    assert_ne!(code(&o), 0, "connected planning must refuse: {out}");
    assert!(
        out.contains("drop_blockers")
            && out.contains("fk_external503")
            && out.contains("dbo.ext_child"),
        "the unmanaged child and its key must be named: {out}"
    );
    assert!(
        out.contains("before the change that needs them gone"),
        "the remedy must not speak of a drop this plan does not make: {out}"
    );

    // And again before apply, on a plan computed while the key was not there.
    // Nothing of the plan may run first: the default that is ordered before
    // the retype is still absent afterwards.
    on_server(
        &connection,
        "ALTER TABLE dbo.ext_child DROP CONSTRAINT fk_external503;",
    );
    let o = d.run(&["plan", "--db", &connection, "--out", plan.to_str().unwrap()]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    // And when it passes, the count says which questions were asked. This
    // plan drops no key and retypes one column, and the line has to say so.
    assert!(
        stdout(&o).contains("0 unique-key drop(s) and 1 column retype(s) checked"),
        "{}",
        stdout(&o)
    );
    on_server(
        &connection,
        "ALTER TABLE dbo.ext_child ADD CONSTRAINT fk_external503 FOREIGN KEY (code) REFERENCES dbo.parent(code);",
    );
    let o = d.run(&[
        "apply",
        "--db",
        &connection,
        "--plan",
        plan.to_str().unwrap(),
        "--checksum",
        &plan_checksum(&plan),
        "--allow",
        "destructive,constraint,narrowing,not-null",
    ]);
    let out = format!("{}{}", stdout(&o), stderr(&o));
    assert_ne!(code(&o), 0, "apply must refuse it too: {out}");
    // The check's own refusal, not the engine's. Both name the constraint —
    // 5074 does too — so the test has to say which one spoke, or it would
    // pass on the failure this check exists to prevent.
    assert!(
        out.contains("drop_blockers") && out.contains("fk_external503"),
        "apply's refusal must be the dependency check's: {out}"
    );
    assert!(
        !out.contains("5074"),
        "the statement must never have reached the engine: {out}"
    );
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let defaults = rt.block_on(async {
        let mut c = connect_live(&connection).await.expect("connect");
        let r = c
            .query(
                "SELECT COUNT(*) FROM sys.default_constraints \
                 WHERE parent_object_id = OBJECT_ID(N'dbo.parent', N'U');",
            )
            .await
            .expect("count the defaults");
        r[0].try_get_at::<i32>(0).unwrap().unwrap()
    });
    assert_eq!(
        defaults, 0,
        "the benign change ordered before the retype must not have run"
    );
}

/// Two revisions deployed at once, where the second renames a table into the
/// name the first dropped (#536). The drop ran in its own class after every
/// rename, and the engine refused the rename while the doomed table still held
/// the name (Msg 15335). The doomed table cannot go while `child`'s key still
/// names it, and its own key to `parent` is dropped first as it always is, so
/// both keys move ahead with it.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn a_table_drop_and_a_later_rename_that_reuses_its_name_apply_together() {
    let Ok(server) = std::env::var("PBPS_TEST_DB") else {
        panic!("PBPS_TEST_DB is not set");
    };
    let slug = "reusedtable536";
    let own = OwnDatabase::new(&server, slug);
    let connection = own.connection();
    let d = Demo::new(slug);
    let declare = |name: &str, body: Option<String>| {
        let path = d.dir.join(format!("schema/dbo.{name}.yml"));
        match body {
            Some(body) => std::fs::write(path, format!("table: dbo.{name}\n{body}")).unwrap(),
            None => std::fs::remove_file(path).unwrap(),
        }
    };
    let keyed = |pk: &str, rest: &str| {
        format!(
            "columns:\n  id: {{type: bigint, nullable: false}}\n{rest}\
             primary_key: {{name: {pk}, columns: [id]}}\n"
        )
    };
    let target_key = "foreign_keys:\n  fk_target_parent:\n    columns: [parent_id]\n    \
                      references: dbo.parent(id)\n";
    let keeper_key = |to: &str| {
        format!(
            "foreign_keys:\n  fk_keeper_old:\n    columns: [old_id]\n    \
             references: {to}(id)\n"
        )
    };
    let child_key = "foreign_keys:\n  fk_child_target:\n    columns: [target_id]\n    \
                     references: dbo.target(id)\n";

    // v1, and the only revision this database ever gets deployed.
    declare("parent", Some(keyed("pk_parent", "")));
    declare(
        "target",
        Some(keyed("pk_target", "  parent_id: {type: bigint}\n") + target_key),
    );
    declare(
        "child",
        Some(keyed("pk_child", "  target_id: {type: bigint}\n") + child_key),
    );
    // `other` goes before `target` does, in a revision of its own.
    declare(
        "other",
        Some(
            keyed("pk_other", "  target_id: {type: bigint}\n")
                + &child_key.replace("fk_child_target", "fk_other_target"),
        ),
    );
    // `keeper` is untouched: its key follows `old` through the rename.
    declare(
        "keeper",
        Some(keyed("pk_keeper", "  old_id: {type: bigint}\n") + &keeper_key("dbo.old")),
    );
    declare(
        "old",
        Some(keyed("pk_old", "  label: {type: nvarchar(50)}\n")),
    );
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();
    let o = d.run(&["bootstrap", "--db", connection]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));

    // v1b: `other` goes, and its key to `target` with it. Never deployed.
    declare("other", None);
    let o = d.run(&["drop-table", "dbo.other", "--reason", "no longer used"]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();

    // v2: `target` goes, and `child`'s key to it. Committed, never deployed.
    declare("target", None);
    declare(
        "child",
        Some(keyed("pk_child", "  target_id: {type: bigint}\n")),
    );
    let o = d.run(&["drop-table", "dbo.target", "--reason", "no longer used"]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();

    // v3: `old` takes the name `target` just vacated.
    declare("old", None);
    declare(
        "keeper",
        Some(keyed("pk_keeper", "  old_id: {type: bigint}\n") + &keeper_key("dbo.target")),
    );
    declare(
        "target",
        Some(keyed("pk_old", "  label: {type: nvarchar(50)}\n")),
    );
    // And `child` points a key of the same name at the new occupant.
    declare(
        "child",
        Some(keyed("pk_child", "  target_id: {type: bigint}\n") + child_key),
    );
    let o = d.run(&["rename-table", "dbo.old", "dbo.target"]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();

    // The database is still at v1, so this one plan carries both revisions.
    let plan = d.dir.join("plan.json");
    let o = d.run(&["plan", "--db", connection, "--out", plan.to_str().unwrap()]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let checksum = plan_checksum(&plan);
    let args = [
        "apply",
        "--db",
        connection,
        "--plan",
        plan.to_str().unwrap(),
        "--checksum",
        &checksum,
        "--allow",
        "rename,destructive,constraint",
    ];
    let o = d.run(&args);
    assert_eq!(
        code(&o),
        0,
        "the drop and the rename must apply together: {}{}",
        stdout(&o),
        stderr(&o)
    );

    // The database really is in the declared shape, not merely un-errored.
    let o = d.run(&["verify", "--db", connection]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    let o = d.run(&["plan", "--db", connection]);
    assert!(stdout(&o).contains("No changes"), "{}", stdout(&o));
}

/// Skipped revisions that drop `a`, rename `z` into `a`, then rename `y` into
/// `z`: each rename runs after the statement that vacates its name, and the
/// closing check follows `y` to `z` for `keeper`, whose key the engine carries
/// through the rename (DEC-536.1).
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn a_chain_of_renames_into_vacated_names_applies_together() {
    let Ok(server) = std::env::var("PBPS_TEST_DB") else {
        panic!("PBPS_TEST_DB is not set");
    };
    let own = OwnDatabase::new(&server, "chain536");
    let connection = own.connection();
    let d = Demo::new("chain536");
    let declare = |name: &str, body: Option<String>| {
        let path = d.dir.join(format!("schema/dbo.{name}.yml"));
        match body {
            Some(body) => std::fs::write(path, format!("table: dbo.{name}\n{body}")).unwrap(),
            None => std::fs::remove_file(path).unwrap(),
        }
    };
    let keyed = |pk: &str, rest: &str| {
        format!(
            "columns:\n  id: {{type: bigint, nullable: false}}\n{rest}\
             primary_key: {{name: {pk}, columns: [id]}}\n"
        )
    };
    let keeper = |to: &str| {
        keyed("pk_keeper", "  y_id: {type: bigint}\n")
            + &format!(
                "foreign_keys:\n  fk_keeper_y:\n    columns: [y_id]\n    references: {to}(id)\n"
            )
    };
    // And one on the head of the chain: it follows `z` to `a`, while the
    // closing read also has a `z`, the renamed `y`.
    let head_keeper = |to: &str| {
        keyed("pk_head_keeper", "  z_id: {type: bigint}\n")
            + &format!(
                "foreign_keys:\n  fk_head_keeper_z:\n    columns: [z_id]\n    references: {to}(id)\n"
            )
    };
    let step = |d: &Demo| {
        assert_eq!(code(&d.run(&["plan"])), 0);
        d.commit();
    };

    declare("a", Some(keyed("pk_a", "  doomed: {type: bigint}\n")));
    declare("z", Some(keyed("pk_z", "  zed: {type: bigint}\n")));
    declare("y", Some(keyed("pk_y", "  why: {type: bigint}\n")));
    declare("keeper", Some(keeper("dbo.y")));
    declare("head_keeper", Some(head_keeper("dbo.z")));
    step(&d);
    let o = d.run(&["bootstrap", "--db", connection]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));

    declare("a", None);
    let o = d.run(&["drop-table", "dbo.a", "--reason", "no longer used"]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    step(&d);

    declare("z", None);
    declare("a", Some(keyed("pk_z", "  zed: {type: bigint}\n")));
    declare("head_keeper", Some(head_keeper("dbo.a")));
    let o = d.run(&["rename-table", "dbo.z", "dbo.a"]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    step(&d);

    declare("y", None);
    declare("z", Some(keyed("pk_y", "  why: {type: bigint}\n")));
    declare("keeper", Some(keeper("dbo.z")));
    let o = d.run(&["rename-table", "dbo.y", "dbo.z"]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    step(&d);

    let plan = d.dir.join("plan.json");
    let o = d.run(&["plan", "--db", connection, "--out", plan.to_str().unwrap()]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let checksum = plan_checksum(&plan);
    let o = d.run(&[
        "apply",
        "--db",
        connection,
        "--plan",
        plan.to_str().unwrap(),
        "--checksum",
        &checksum,
        "--allow",
        "rename,destructive",
    ]);
    assert_eq!(
        code(&o),
        0,
        "the chain must apply: {}{}",
        stdout(&o),
        stderr(&o)
    );
    let o = d.run(&["verify", "--db", connection]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    let o = d.run(&["plan", "--db", connection]);
    assert!(stdout(&o).contains("No changes"), "{}", stdout(&o));
}

/// A chain across schemas: `s1.z` moves to `s2.a` in one skipped revision and
/// `s1.y` moves to `s2.z` in the next. The first move passes through `s2.z`,
/// its source name in the destination schema, so the second waits for it
/// (DEC-536.1).
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn a_chain_of_moves_through_an_intermediate_name_applies_together() {
    let Ok(server) = std::env::var("PBPS_TEST_DB") else {
        panic!("PBPS_TEST_DB is not set");
    };
    let own = OwnDatabase::new(&server, "xschema536");
    let connection = own.connection();
    on_server(
        connection,
        "EXEC(N'CREATE SCHEMA s1;'); EXEC(N'CREATE SCHEMA s2;');",
    );
    let d = Demo::new("xschema536");
    let declare = |name: &str, body: Option<String>| {
        let path = d.dir.join(format!("schema/{name}.yml"));
        match body {
            Some(body) => std::fs::write(path, format!("table: {name}\n{body}")).unwrap(),
            None => std::fs::remove_file(path).unwrap(),
        }
    };
    let keyed = |pk: &str, column: &str| {
        format!(
            "columns:\n  id: {{type: bigint, nullable: false}}\n  {column}: {{type: bigint}}\n\
             primary_key: {{name: {pk}, columns: [id]}}\n"
        )
    };
    let step = |d: &Demo| {
        assert_eq!(code(&d.run(&["plan"])), 0);
        d.commit();
    };

    declare("s1.z", Some(keyed("pk_z", "zed")));
    declare("s1.y", Some(keyed("pk_y", "why")));
    step(&d);
    let o = d.run(&["bootstrap", "--db", connection]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));

    declare("s1.z", None);
    declare("s2.a", Some(keyed("pk_z", "zed")));
    let o = d.run(&["rename-table", "s1.z", "s2.a"]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    step(&d);

    declare("s1.y", None);
    declare("s2.z", Some(keyed("pk_y", "why")));
    let o = d.run(&["rename-table", "s1.y", "s2.z"]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    step(&d);

    let plan = d.dir.join("plan.json");
    let o = d.run(&["plan", "--db", connection, "--out", plan.to_str().unwrap()]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let checksum = plan_checksum(&plan);
    let o = d.run(&[
        "apply",
        "--db",
        connection,
        "--plan",
        plan.to_str().unwrap(),
        "--checksum",
        &checksum,
        "--allow",
        "rename",
    ]);
    assert_eq!(
        code(&o),
        0,
        "the moves must apply: {}{}",
        stdout(&o),
        stderr(&o)
    );
    let o = d.run(&["verify", "--db", connection]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    let o = d.run(&["plan", "--db", connection]);
    assert!(stdout(&o).contains("No changes"), "{}", stdout(&o));
}

/// #541, the chain and the reclaimed source name, applied. Each revision is
/// fine on its own; the plan that carries them all is what nothing ordered
/// (`a -> b` first, Msg 15335), and what the closing check compared by name:
/// the baseline's `b` against the renamed `a`, or the renamed `a` against the
/// new one. The columns have different types so that neither passes for the
/// wrong reason.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn column_names_that_change_hands_across_revisions_apply_together() {
    // The chain's order came from uids minted at each `plan`, so a single
    // run without the ordering passed half the time; four fresh ones catch
    // it all but once in sixteen. `a_column_rename_into_a_name_another_rename_vacates_runs_after_it`
    // pins the order itself.
    for (slug, reclaimed) in [
        ("chain541a", false),
        ("chain541b", false),
        ("chain541c", false),
        ("chain541d", false),
        ("reclaim541", true),
    ] {
        column_names_change_hands(slug, reclaimed);
    }
}

fn column_names_change_hands(slug: &str, reclaimed: bool) {
    let Ok(server) = std::env::var("PBPS_TEST_DB") else {
        panic!("PBPS_TEST_DB is not set");
    };
    let own = OwnDatabase::new(&server, slug);
    let connection = own.connection();
    let d = Demo::new(slug);
    let declare = |columns: &str| {
        std::fs::write(
            d.dir.join("schema/dbo.t.yml"),
            format!(
                "table: dbo.t\ncolumns:\n  id: {{type: bigint, nullable: false}}\n{columns}\
                 primary_key: {{name: pk_t, columns: [id]}}\n"
            ),
        )
        .unwrap();
    };
    let step = |d: &Demo| {
        assert_eq!(code(&d.run(&["plan"])), 0);
        d.commit();
    };

    declare("  a: {type: int}\n  b: {type: nvarchar(50)}\n");
    step(&d);
    let o = d.run(&["bootstrap", "--db", connection]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));

    if reclaimed {
        // `a -> b` after `b` goes, then a new `a`.
        declare("  a: {type: int}\n");
        let o = d.run(&["drop", "dbo.t.b", "--reason", "no longer used"]);
        assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
        step(&d);
        declare("  b: {type: int}\n");
        let o = d.run(&["rename", "dbo.t.a", "b"]);
        assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
        step(&d);
        declare("  b: {type: int}\n  a: {type: smallint}\n");
        step(&d);
    } else {
        // `b -> c`, then `a -> b`.
        declare("  a: {type: int}\n  c: {type: nvarchar(50)}\n");
        let o = d.run(&["rename", "dbo.t.b", "c"]);
        assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
        step(&d);
        declare("  b: {type: int}\n  c: {type: nvarchar(50)}\n");
        let o = d.run(&["rename", "dbo.t.a", "b"]);
        assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
        step(&d);
    }

    let plan = d.dir.join("plan.json");
    let o = d.run(&["plan", "--db", connection, "--out", plan.to_str().unwrap()]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let checksum = plan_checksum(&plan);
    let o = d.run(&[
        "apply",
        "--db",
        connection,
        "--plan",
        plan.to_str().unwrap(),
        "--checksum",
        &checksum,
        "--allow",
        "rename,destructive",
    ]);
    assert_eq!(
        code(&o),
        0,
        "{slug}: the revisions must apply together: {}{}",
        stdout(&o),
        stderr(&o)
    );
    let o = d.run(&["verify", "--db", connection]);
    assert_eq!(code(&o), 0, "{slug}: {}{}", stdout(&o), stderr(&o));
    let o = d.run(&["plan", "--db", connection]);
    assert!(stdout(&o).contains("No changes"), "{slug}: {}", stdout(&o));
}

#[path = "support/trigger_restoration2464.rs"]
mod trigger_restoration2464;

/// DEC-1118.1 on SQL Server: `dbo.target` is dropped and `dbo.old` renamed
/// into its name across skipped revisions. The trigger declared on the name
/// is created on the new occupant, and the role's grants on the name are the
/// occupant's: the declared select is given, the insert it held as
/// `dbo.old` and no longer declares is revoked.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn a_trigger_and_grants_on_a_name_that_changes_hands_follow_the_occupant() {
    let Ok(server) = std::env::var("PBPS_TEST_DB") else {
        panic!("PBPS_TEST_DB is not set");
    };
    let own = OwnDatabase::new(&server, "handsdependents1118");
    let connection = own.connection();
    let d = Demo::new("handsdependents1118");
    let declare = |file: &str, body: Option<String>| {
        let path = d.dir.join("schema").join(file);
        match body {
            Some(body) => std::fs::write(path, body).unwrap(),
            None => std::fs::remove_file(path).unwrap(),
        }
    };
    let keyed = |name: &str, pk: &str| {
        format!(
            "table: dbo.{name}\ncolumns:\n  id: {{type: int, nullable: false}}\n  \
             stamped: {{type: int}}\nprimary_key: {{name: {pk}, columns: [id]}}\n"
        )
    };
    let trigger = "trigger: dbo.audit\non: dbo.target\ndefinition: |-\n  AFTER INSERT AS \
                   UPDATE t SET stamped = 42 FROM dbo.target t JOIN inserted i ON i.id = t.id\n";
    let grants = |targets: &str| format!("role: reader_1118\ngrants:\n{targets}");
    let step = |d: &Demo| {
        assert_eq!(code(&d.run(&["plan"])), 0);
        d.commit();
    };

    declare("dbo.old.yml", Some(keyed("old", "pk_old")));
    declare("dbo.target.yml", Some(keyed("target", "pk_target")));
    declare("dbo.audit.trigger.yml", Some(trigger.to_owned()));
    declare(
        "reader.yml",
        Some(grants("  dbo.target: [select]\n  dbo.old: [insert]\n")),
    );
    step(&d);
    let o = d.run(&["bootstrap", "--db", connection]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let snapshot = || {
        rt.block_on(async {
            let mut conn = connect_live(connection).await.unwrap();
            pbps_mssql::state::latest(&mut conn)
                .await
                .unwrap()
                .unwrap()
                .snapshot
        })
    };
    let before = snapshot();

    declare("dbo.target.yml", None);
    declare("dbo.audit.trigger.yml", None);
    declare("reader.yml", Some(grants("  dbo.old: [insert]\n")));
    let o = d.run(&["drop-table", "dbo.target", "--reason", "no longer used"]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    step(&d);

    declare("dbo.old.yml", None);
    declare("dbo.target.yml", Some(keyed("target", "pk_old")));
    declare("dbo.audit.trigger.yml", Some(trigger.to_owned()));
    declare("reader.yml", Some(grants("  dbo.target: [select]\n")));
    let o = d.run(&["rename-table", "dbo.old", "dbo.target"]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    step(&d);

    let plan = d.dir.join("plan.json");
    let o = d.run(&["plan", "--db", connection, "--out", plan.to_str().unwrap()]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    let checksum = plan_checksum(&plan);
    let o = d.run(&[
        "apply",
        "--db",
        connection,
        "--plan",
        plan.to_str().unwrap(),
        "--checksum",
        &checksum,
        "--allow",
        "rename,destructive,revoke",
    ]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    let saved: pbps_model::SavedPlan =
        serde_json::from_slice(&std::fs::read(&plan).unwrap()).unwrap();
    trigger_restoration2464::check(&before, &snapshot(), &saved.changes, &pbps_mssql::Mssql);
    on_server(connection, "INSERT INTO dbo.target (id) VALUES (1)");
    assert_eq!(
        text_on_server(
            connection,
            "SELECT CAST(stamped AS nvarchar(10)) FROM dbo.target WHERE id = 1"
        ),
        "42",
        "the declared trigger is on the new occupant"
    );
    let has = |permission: &str| {
        text_on_server(
            connection,
            &format!(
                "SELECT CAST(COUNT(*) AS nvarchar(10)) FROM sys.database_permissions p \
                 JOIN sys.database_principals r ON r.principal_id = p.grantee_principal_id \
                 WHERE r.name = 'reader_1118' AND p.major_id = OBJECT_ID('dbo.target') \
                 AND p.permission_name = '{permission}' AND p.state = 'G'"
            ),
        )
    };
    assert_eq!(has("SELECT"), "1", "the declared select is given");
    assert_eq!(
        has("INSERT"),
        "0",
        "the insert it held as `dbo.old` is revoked"
    );
    let o = d.run(&["verify", "--db", connection]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    let o = d.run(&["plan", "--db", connection]);
    assert!(stdout(&o).contains("No changes"), "{}", stdout(&o));
}

/// #981's collation shapes on SQL Server, where the database's collation says
/// which spellings are one name. On a case-insensitive database:
/// - dropping `dbo.Target` and renaming `dbo.old` to `dbo.target` across
///   skipped revisions applies, the drop first (DEC-981.3);
/// - the column chain `b -> c`, then `a -> B`, applies, `b -> c` first;
/// - two renames into `dbo.Ck_Name` and `dbo.ck_name` are refused at
///   `plan --db`, which asks the database (DEC-981.2).
///
/// On a case-sensitive database the last pair is two names, and applies.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn names_one_under_the_collation_are_ordered_or_refused_at_plan() {
    let Ok(server) = std::env::var("PBPS_TEST_DB") else {
        panic!("PBPS_TEST_DB is not set");
    };
    let table = |name: &str, columns: &str| {
        format!(
            "table: {name}\ncolumns:\n  id: {{type: int, nullable: false}}\n{columns}\
             primary_key: {{name: pk_{}, columns: [id]}}\n",
            name.rsplit('.').next().unwrap().to_lowercase()
        )
    };
    let write = |d: &Demo, name: &str, body: Option<String>| {
        let path = d.dir.join(format!("schema/{name}.yml"));
        match body {
            Some(body) => std::fs::write(path, body).unwrap(),
            None => std::fs::remove_file(path).unwrap(),
        }
    };
    let step = |d: &Demo| {
        let o = d.run(&["plan"]);
        assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
        d.commit();
    };
    let apply = |d: &Demo, connection: &str, what: &str| {
        let plan = d.dir.join("plan.json");
        let o = d.run(&["plan", "--db", connection, "--out", plan.to_str().unwrap()]);
        assert_eq!(code(&o), 0, "{what}: {}{}", stdout(&o), stderr(&o));
        let checksum = plan_checksum(&plan);
        let o = d.run(&[
            "apply",
            "--db",
            connection,
            "--plan",
            plan.to_str().unwrap(),
            "--checksum",
            &checksum,
            "--allow",
            "rename,destructive",
        ]);
        assert_eq!(code(&o), 0, "{what}: {}{}", stdout(&o), stderr(&o));
        let o = d.run(&["verify", "--db", connection]);
        assert_eq!(code(&o), 0, "{what}: {}{}", stdout(&o), stderr(&o));
    };
    let ci = "Latin1_General_100_CI_AS";

    // A dropped table freeing a name spelled differently in case.
    {
        let own = OwnDatabase::collated(&server, "fold981_table", ci);
        let d = Demo::new("fold981-table");
        write(
            &d,
            "dbo.Target",
            Some(table("dbo.Target", "  doomed: {type: int}\n")),
        );
        write(
            &d,
            "dbo.old",
            Some(table("dbo.old", "  kept: {type: int}\n")),
        );
        step(&d);
        let o = d.run(&["bootstrap", "--db", own.connection()]);
        assert_eq!(code(&o), 0, "{}", stderr(&o));
        write(&d, "dbo.Target", None);
        let o = d.run(&["drop-table", "dbo.Target", "--reason", "gone"]);
        assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
        step(&d);
        write(&d, "dbo.old", None);
        write(
            &d,
            "dbo.target",
            Some(table("dbo.target", "  kept: {type: int}\n").replace("pk_target", "pk_old")),
        );
        let o = d.run(&["rename-table", "dbo.old", "dbo.target"]);
        assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
        step(&d);
        apply(&d, own.connection(), "table");
    }

    // A column chain linked only by case. The order came from minted uids,
    // so four fresh projects rather than one.
    for round in 0..4 {
        let own = OwnDatabase::collated(&server, &format!("fold981_col{round}"), ci);
        let d = Demo::new(&format!("fold981-col{round}"));
        write(
            &d,
            "dbo.t",
            Some(table("dbo.t", "  a: {type: int}\n  b: {type: bigint}\n")),
        );
        step(&d);
        let o = d.run(&["bootstrap", "--db", own.connection()]);
        assert_eq!(code(&o), 0, "{}", stderr(&o));
        write(
            &d,
            "dbo.t",
            Some(table("dbo.t", "  a: {type: int}\n  c: {type: bigint}\n")),
        );
        let o = d.run(&["rename", "dbo.t.b", "c"]);
        assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
        step(&d);
        write(
            &d,
            "dbo.t",
            Some(table("dbo.t", "  B: {type: int}\n  c: {type: bigint}\n")),
        );
        let o = d.run(&["rename", "dbo.t.a", "B"]);
        assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
        step(&d);
        apply(&d, own.connection(), "column chain");
    }

    // Two renames into names alike under the collation.
    for (collation, one_name) in [(ci, true), ("Latin1_General_100_CS_AS", false)] {
        let slug = if one_name { "fold981_ci" } else { "fold981_cs" };
        let own = OwnDatabase::collated(&server, slug, collation);
        let d = Demo::new(&slug.replace('_', "-"));
        write(&d, "dbo.a", Some(table("dbo.a", "")));
        write(&d, "dbo.b", Some(table("dbo.b", "")));
        step(&d);
        let o = d.run(&["bootstrap", "--db", own.connection()]);
        assert_eq!(code(&o), 0, "{}", stderr(&o));
        write(&d, "dbo.a", None);
        write(&d, "dbo.b", None);
        // Both renames at once, as annotations: a command for one would find
        // the other table's disappearance undecided.
        for (to, from, pk) in [
            ("dbo.Ck_Name", "dbo.a", "pk_a"),
            ("dbo.ck_name", "dbo.b", "pk_b"),
        ] {
            write(
                &d,
                to,
                Some(table(to, "").replace("pk_ck_name", pk).replacen(
                    "columns:",
                    &format!("renamed_from: {from}\ncolumns:"),
                    1,
                )),
            );
        }
        step(&d);
        if one_name {
            let o = d.run(&["plan", "--db", own.connection()]);
            assert_ne!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
            assert!(
                stderr(&o).contains("this plan puts user table `dbo.Ck_Name` there first"),
                "{}",
                stderr(&o)
            );
        } else {
            apply(&d, own.connection(), "case-sensitive pair");
        }
    }

    // A rename target held by an object the project does not record, which
    // no other change names: the catalog read includes the target, so
    // `plan --db` refuses instead of `sp_rename` at apply.
    {
        let own = OwnDatabase::collated(&server, "fold981_seq", ci);
        let d = Demo::new("fold981-seq");
        write(&d, "dbo.old", Some(table("dbo.old", "")));
        step(&d);
        let o = d.run(&["bootstrap", "--db", own.connection()]);
        assert_eq!(code(&o), 0, "{}", stderr(&o));
        on_server(own.connection(), "CREATE SEQUENCE dbo.fresh START WITH 1");
        write(&d, "dbo.old", None);
        write(
            &d,
            "dbo.fresh",
            Some(table("dbo.fresh", "").replace("pk_fresh", "pk_old")),
        );
        let o = d.run(&["rename-table", "dbo.old", "dbo.fresh"]);
        assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
        step(&d);
        let o = d.run(&["plan", "--db", own.connection()]);
        assert_ne!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
        assert!(
            stderr(&o).contains("the database already has sequence object `dbo.fresh`"),
            "{}",
            stderr(&o)
        );
    }

    // A check the table carries into the target schema, whose name there the
    // collation reads as the target's: the transfer runs before `sp_rename`,
    // so the check already holds the name.
    {
        let own = OwnDatabase::collated(&server, "fold981_carried", ci);
        on_server(
            own.connection(),
            "EXEC(N'CREATE SCHEMA s1;'); EXEC(N'CREATE SCHEMA s2;');",
        );
        let d = Demo::new("fold981-carried");
        let checked = |name: &str, renamed_from: &str| {
            format!(
                "table: {name}\n{renamed_from}columns:\n  id: {{type: int, nullable: false}}\n  \
                 n: {{type: int}}\nprimary_key: {{name: pk_old, columns: [id]}}\n\
                 checks:\n  New: n > 0\n"
            )
        };
        write(&d, "s1.old", Some(checked("s1.old", "")));
        step(&d);
        let o = d.run(&["bootstrap", "--db", own.connection()]);
        assert_eq!(code(&o), 0, "{}", stderr(&o));
        write(&d, "s1.old", None);
        write(
            &d,
            "s2.new",
            Some(checked("s2.new", "renamed_from: s1.old\n")),
        );
        step(&d);
        let o = d.run(&["plan", "--db", own.connection()]);
        assert_ne!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
        assert!(
            stderr(&o).contains("check constraint `s2.New` on `s2.new`"),
            "{}",
            stderr(&o)
        );
    }
}

/// #1366: the renames whose order only the target's catalog decides, each
/// ordered by `plan --db` and applied, or refused there with the reason:
/// - a default adopted under a hand-chosen name, carried away by a move that
///   has to run before a rename into that name (#1361);
/// - the generated name a default actually holds, here its fallback, which
///   frees the other one for a move that has to go first (#1361);
/// - a move's old name in its new schema, held by a sequence (#1362);
/// - names the collation reads as one: on `Turkish_100_CI_AS` `A` and `a`
///   are, `I` and `i` are not, for tables and for columns (DEC-1366.3);
/// - a move carrying a generated default into the new schema under its old
///   name, which a rename into that name has to wait for;
/// - a name a column rename frees, which runs after every table rename
///   (DEC-1366.2).
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn renames_only_the_catalog_can_order_apply_or_are_refused_at_plan() {
    let Ok(server) = std::env::var("PBPS_TEST_DB") else {
        panic!("PBPS_TEST_DB is not set");
    };
    let table = |name: &str, renamed_from: Option<&str>, pk: &str, columns: &str| {
        let renamed_from = renamed_from.map_or(String::new(), |f| format!("renamed_from: {f}\n"));
        format!(
            "table: {name}\n{renamed_from}columns:\n  id: {{type: int, nullable: false}}\n\
             {columns}primary_key: {{name: {pk}, columns: [id]}}\n"
        )
    };
    let write = |d: &Demo, name: &str, body: Option<String>| {
        let path = d.dir.join(format!("schema/{name}.yml"));
        match body {
            Some(body) => std::fs::write(path, body).unwrap(),
            None => std::fs::remove_file(path).unwrap(),
        }
    };
    let step = |d: &Demo| {
        let o = d.run(&["plan"]);
        assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
        d.commit();
    };
    let bootstrap = |d: &Demo, connection: &str| {
        let o = d.run(&["bootstrap", "--db", connection]);
        assert_eq!(code(&o), 0, "{}", stderr(&o));
    };
    let apply = |d: &Demo, connection: &str, what: &str| {
        let plan = d.dir.join("plan.json");
        let o = d.run(&["plan", "--db", connection, "--out", plan.to_str().unwrap()]);
        assert_eq!(code(&o), 0, "{what}: {}{}", stdout(&o), stderr(&o));
        let checksum = plan_checksum(&plan);
        let o = d.run(&[
            "apply",
            "--db",
            connection,
            "--plan",
            plan.to_str().unwrap(),
            "--checksum",
            &checksum,
            "--allow",
            "rename",
        ]);
        assert_eq!(code(&o), 0, "{what}: {}{}", stdout(&o), stderr(&o));
        let o = d.run(&["verify", "--db", connection]);
        assert_eq!(code(&o), 0, "{what}: {}{}", stdout(&o), stderr(&o));
        let o = d.run(&["plan", "--db", connection]);
        assert!(stdout(&o).contains("No changes"), "{what}: {}", stdout(&o));
    };
    let refused = |d: &Demo, connection: &str, said: &[&str]| {
        let o = d.run(&["plan", "--db", connection]);
        assert_ne!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
        for s in said {
            assert!(stderr(&o).contains(s), "{s}: {}", stderr(&o));
        }
    };
    let schemas = |connection: &str, names: &[&str]| {
        for s in names {
            on_server(connection, &format!("EXEC(N'CREATE SCHEMA {s};');"));
        }
    };
    let ci = "Latin1_General_100_CI_AS";
    let defaulted = |column: &str| format!("  {column}: {{type: int, default: \"0\"}}\n");

    // An adopted default `c` on `s1.old`, which the move carries to `s2`.
    {
        let own = OwnDatabase::collated(&server, "order1366_adopted", ci);
        schemas(own.connection(), &["s1", "s2"]);
        let d = Demo::new("order1366-adopted");
        write(
            &d,
            "s1.old",
            Some(table("s1.old", None, "pk_old", &defaulted("x"))),
        );
        write(&d, "s1.a", Some(table("s1.a", None, "pk_a", "")));
        step(&d);
        bootstrap(&d, own.connection());
        on_server(
            own.connection(),
            "EXEC sp_rename N's1.DF_pbps_old_x', N'c', N'OBJECT';",
        );
        write(&d, "s1.old", None);
        write(&d, "s1.a", None);
        write(
            &d,
            "s2.new",
            Some(table("s2.new", Some("s1.old"), "pk_old", &defaulted("x"))),
        );
        write(&d, "s1.c", Some(table("s1.c", Some("s1.a"), "pk_a", "")));
        step(&d);
        apply(&d, own.connection(), "adopted default");
    }

    // `z.old`'s default parked at its fallback, `a.other`'s at its generated
    // name: `a.other` moves into `z.DF_pbps_old_x` first, then `z.old` into
    // the name `a.other`'s default left.
    {
        let own = OwnDatabase::collated(&server, "order1366_parked", ci);
        schemas(own.connection(), &["z", "a"]);
        let d = Demo::new("order1366-parked");
        write(
            &d,
            "z.old",
            Some(table("z.old", None, "pk_old", &defaulted("x"))),
        );
        write(
            &d,
            "a.other",
            Some(table("a.other", None, "pk_other", &defaulted("y"))),
        );
        step(&d);
        bootstrap(&d, own.connection());
        let fallback =
            pbps_mssql::emit::fallback_default_constraint_name(&"z.old".parse().unwrap(), "x");
        on_server(
            own.connection(),
            &format!(
                "EXEC sp_rename N'z.DF_pbps_old_x', N'{fallback}', N'OBJECT';",
                // Preserve raw comparison-label or fixture SQL bytes in test data.
                fallback = fallback.raw(),
            ),
        );
        write(&d, "z.old", None);
        write(&d, "a.other", None);
        write(
            &d,
            "a.DF_pbps_other_y",
            Some(table(
                "a.DF_pbps_other_y",
                Some("z.old"),
                "pk_old",
                &defaulted("x"),
            )),
        );
        write(
            &d,
            "z.DF_pbps_old_x",
            Some(table(
                "z.DF_pbps_old_x",
                Some("a.other"),
                "pk_other",
                &defaulted("y"),
            )),
        );
        step(&d);
        apply(&d, own.connection(), "parked default");
    }

    // A sequence at `s2.old`, where the transfer puts `s1.old` first.
    {
        let own = OwnDatabase::collated(&server, "order1366_stop", ci);
        schemas(own.connection(), &["s1", "s2"]);
        let d = Demo::new("order1366-stop");
        write(&d, "s1.old", Some(table("s1.old", None, "pk_old", "")));
        step(&d);
        bootstrap(&d, own.connection());
        on_server(own.connection(), "CREATE SEQUENCE s2.old START WITH 1");
        write(&d, "s1.old", None);
        write(
            &d,
            "s2.new",
            Some(table("s2.new", Some("s1.old"), "pk_old", "")),
        );
        step(&d);
        refused(
            &d,
            own.connection(),
            &["`s2.old`: the database already has sequence object `s2.old`"],
        );
    }

    // `I -> a` and `A -> i` on a Turkish collation: `A -> i` first.
    {
        let own = OwnDatabase::collated(&server, "order1366_turkish", "Turkish_100_CI_AS");
        let d = Demo::new("order1366-turkish");
        write(&d, "dbo.I", Some(table("dbo.I", None, "pk_one", "")));
        write(&d, "dbo.A", Some(table("dbo.A", None, "pk_two", "")));
        step(&d);
        bootstrap(&d, own.connection());
        write(&d, "dbo.I", None);
        write(&d, "dbo.A", None);
        write(
            &d,
            "dbo.a",
            Some(table("dbo.a", Some("dbo.I"), "pk_one", "")),
        );
        write(
            &d,
            "dbo.i",
            Some(table("dbo.i", Some("dbo.A"), "pk_two", "")),
        );
        step(&d);
        apply(&d, own.connection(), "Turkish pair");
    }

    // The same Turkish pair as column renames of one table, `I -> a` and
    // `A -> i` (DEC-1366.3). The differ's order came from uids minted at each
    // `plan`, so four fresh projects rather than one.
    for round in 0..4 {
        let own = OwnDatabase::collated(
            &server,
            &format!("order1366_tcol{round}"),
            "Turkish_100_CI_AS",
        );
        let d = Demo::new(&format!("order1366-tcol{round}"));
        let columns = |names: [&str; 2]| {
            format!(
                "  {}: {{type: int}}\n  {}: {{type: bigint}}\n",
                names[0], names[1]
            )
        };
        write(
            &d,
            "dbo.t",
            Some(table("dbo.t", None, "pk_t", &columns(["I", "A"]))),
        );
        step(&d);
        bootstrap(&d, own.connection());
        write(
            &d,
            "dbo.t",
            Some(table("dbo.t", None, "pk_t", &columns(["a", "A"]))),
        );
        let o = d.run(&["rename", "dbo.t.I", "a"]);
        assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
        step(&d);
        write(
            &d,
            "dbo.t",
            Some(table("dbo.t", None, "pk_t", &columns(["a", "i"]))),
        );
        let o = d.run(&["rename", "dbo.t.A", "i"]);
        assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
        step(&d);
        apply(&d, own.connection(), "Turkish column chain");
    }

    // Column renames trading names under a case-insensitive collation have no
    // order there: refused at `plan --db`.
    {
        let own = OwnDatabase::collated(&server, "order1366_cswap", ci);
        let d = Demo::new("order1366-cswap");
        let columns = |names: [&str; 2]| {
            format!(
                "  {}: {{type: int}}\n  {}: {{type: bigint}}\n",
                names[0], names[1]
            )
        };
        write(
            &d,
            "dbo.t",
            Some(table("dbo.t", None, "pk_t", &columns(["a", "b"]))),
        );
        step(&d);
        bootstrap(&d, own.connection());
        write(
            &d,
            "dbo.t",
            Some(table("dbo.t", None, "pk_t", &columns(["B", "b"]))),
        );
        let o = d.run(&["rename", "dbo.t.a", "B"]);
        assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
        step(&d);
        write(
            &d,
            "dbo.t",
            Some(table("dbo.t", None, "pk_t", &columns(["B", "A"]))),
        );
        let o = d.run(&["rename", "dbo.t.b", "A"]);
        assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
        step(&d);
        refused(&d, own.connection(), &["wait on one another", "DEC-1366.3"]);
    }

    // `s3.old`'s default reaches `s2` as `DF_pbps_old_x` and leaves that name
    // there once the move renames it; `s2.a -> s2.DF_pbps_old_x` waits.
    {
        let own = OwnDatabase::collated(&server, "order1366_carried", ci);
        schemas(own.connection(), &["s2", "s3"]);
        let d = Demo::new("order1366-carried");
        write(
            &d,
            "s3.old",
            Some(table("s3.old", None, "pk_old", &defaulted("x"))),
        );
        write(&d, "s2.a", Some(table("s2.a", None, "pk_a", "")));
        step(&d);
        bootstrap(&d, own.connection());
        write(&d, "s3.old", None);
        write(&d, "s2.a", None);
        write(
            &d,
            "s2.new",
            Some(table("s2.new", Some("s3.old"), "pk_old", &defaulted("x"))),
        );
        write(
            &d,
            "s2.DF_pbps_old_x",
            Some(table("s2.DF_pbps_old_x", Some("s2.a"), "pk_a", "")),
        );
        step(&d);
        apply(&d, own.connection(), "carried default");
    }

    // `dbo.t.old -> new` frees `DF_pbps_t_old` only after every table
    // rename, so `dbo.a -> dbo.DF_pbps_t_old` is refused with the remedy.
    {
        let own = OwnDatabase::collated(&server, "order1366_class", ci);
        let d = Demo::new("order1366-class");
        write(
            &d,
            "dbo.t",
            Some(table("dbo.t", None, "pk_t", &defaulted("old"))),
        );
        write(&d, "dbo.a", Some(table("dbo.a", None, "pk_a", "")));
        step(&d);
        bootstrap(&d, own.connection());
        write(
            &d,
            "dbo.t",
            Some(table("dbo.t", None, "pk_t", &defaulted("new"))),
        );
        let o = d.run(&["rename", "dbo.t.old", "new"]);
        assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
        write(&d, "dbo.a", None);
        write(
            &d,
            "dbo.DF_pbps_t_old",
            Some(table("dbo.DF_pbps_t_old", Some("dbo.a"), "pk_a", "")),
        );
        step(&d);
        refused(
            &d,
            own.connection(),
            &[
                "which a later change frees: `dbo.t` ~ rename column old -> new",
                "in a plan of its own",
            ],
        );
    }
}

/// #981's original case on SQL Server: `s1.old` carries a check `c` into
/// `s2` while the plan drops the table `s2.c`. The drop runs first
/// (DEC-536.1), so the transfer is not refused (Msg 15530).
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB (see scripts/live-tests.sh)"]
fn a_dropped_table_frees_a_name_a_moved_table_carries_in_applies() {
    let Ok(server) = std::env::var("PBPS_TEST_DB") else {
        panic!("PBPS_TEST_DB is not set");
    };
    let own = OwnDatabase::new(&server, "carried981");
    let connection = own.connection();
    on_server(
        connection,
        "EXEC(N'CREATE SCHEMA s1;'); EXEC(N'CREATE SCHEMA s2;');",
    );
    let d = Demo::new("carried981");
    let write = |name: &str, body: Option<&str>| {
        let path = d.dir.join(format!("schema/{name}.yml"));
        match body {
            Some(body) => std::fs::write(path, body).unwrap(),
            None => std::fs::remove_file(path).unwrap(),
        }
    };
    let moving = |name: &str| {
        format!(
            "table: {name}\ncolumns:\n  id: {{type: int, nullable: false}}\n  n: {{type: int}}\n  \
             x: {{type: int, default: \"0\"}}\n\
             primary_key: {{name: pk_old, columns: [id]}}\nchecks:\n  c: n > 0\n"
        )
    };
    write("s1.old", Some(&moving("s1.old")));
    // Within `dbo`: `dbo.keep` renamed to `dbo.kept` renames its generated
    // default too, so `dbo.d` can take the old default's name after it
    // (review of #1346).
    write(
        "dbo.keep",
        Some(
            "table: dbo.keep\ncolumns:\n  id: {type: int, nullable: false}\n  x: {type: int, default: \"0\"}\nprimary_key: {name: pk_keep, columns: [id]}\n",
        ),
    );
    write(
        "dbo.d",
        Some(
            "table: dbo.d\ncolumns:\n  id: {type: int, nullable: false}\nprimary_key: {name: pk_d, columns: [id]}\n",
        ),
    );
    write(
        "s1.b",
        Some(
            "table: s1.b\ncolumns:\n  id: {type: int, nullable: false}\nprimary_key: {name: pk_b, columns: [id]}\n",
        ),
    );
    write(
        "s1.a",
        Some(
            "table: s1.a\ncolumns:\n  id: {type: int, nullable: false}\nprimary_key: {name: pk_a, columns: [id]}\n",
        ),
    );
    write(
        "s2.c",
        Some(
            "table: s2.c\ncolumns:\n  id: {type: int, nullable: false}\nprimary_key: {name: pk_c, columns: [id]}\n",
        ),
    );
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();
    let o = d.run(&["bootstrap", "--db", connection]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));

    write("s1.old", None);
    write("s2.c", None);
    // And `s1.a` renamed into `s1.c`, the name the move carries out of `s1`:
    // it runs after the move (review of #1346).
    write("s1.a", None);
    write(
        "s1.c",
        Some(
            "table: s1.c\nrenamed_from: s1.a\ncolumns:\n  id: {type: int, nullable: false}\nprimary_key: {name: pk_a, columns: [id]}\n",
        ),
    );
    write("dbo.keep", None);
    write(
        "dbo.kept",
        Some(
            "table: dbo.kept\nrenamed_from: dbo.keep\ncolumns:\n  id: {type: int, nullable: false}\n  x: {type: int, default: \"0\"}\nprimary_key: {name: pk_keep, columns: [id]}\n",
        ),
    );
    write("dbo.d", None);
    write(
        "dbo.DF_pbps_keep_x",
        Some(
            "table: dbo.DF_pbps_keep_x\nrenamed_from: dbo.d\ncolumns:\n  id: {type: int, nullable: false}\nprimary_key: {name: pk_d, columns: [id]}\n",
        ),
    );
    // And `s1.b` into the generated name of `x`'s default, which the move
    // also carries out of `s1` (review of #1346).
    write("s1.b", None);
    write(
        "s1.DF_pbps_old_x",
        Some(
            "table: s1.DF_pbps_old_x\nrenamed_from: s1.b\ncolumns:\n  id: {type: int, nullable: false}\nprimary_key: {name: pk_b, columns: [id]}\n",
        ),
    );
    // The move as an annotation: a command would find `s2.c` undecided.
    write(
        "s2.new",
        Some(&moving("s2.new").replacen("columns:", "renamed_from: s1.old\ncolumns:", 1)),
    );
    let o = d.run(&["drop-table", "s2.c", "--reason", "gone"]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();

    let plan = d.dir.join("plan.json");
    let o = d.run(&["plan", "--db", connection, "--out", plan.to_str().unwrap()]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    let checksum = plan_checksum(&plan);
    let o = d.run(&[
        "apply",
        "--db",
        connection,
        "--plan",
        plan.to_str().unwrap(),
        "--checksum",
        &checksum,
        "--allow",
        "rename,destructive",
    ]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    let o = d.run(&["verify", "--db", connection]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
}

/// What connected `plan --format json` refuses before it connects (#573):
/// declarations `validate` rejects, and an identity file reviewers never read.
/// Each is an answer the operator can act on, so each is the findings document
/// `validate` and offline `plan --check` already give, exit 2 — not
/// `plan.failed`, which says the question could not be asked. Nothing is
/// written either way.
mod connected_refusals {
    use super::*;

    const UNREACHABLE: &str =
        "host=127.0.0.1 port=1 user=postgres dbname=nowhere connect_timeout=1";
    const TABLE: &str = "table: app.t\ncolumns:\n  id: {type: integer, nullable: false}\n\
                         primary_key: {name: pk_t, columns: [id]}\n";

    /// A PostgreSQL project with its identity file planned and committed, and
    /// two artifacts already in place that a refusal must leave as they are.
    fn project(name: &str) -> (Demo, PathBuf, PathBuf) {
        let d = Demo::new(name);
        std::fs::write(d.dir.join("pbps.yml"), "dialect: postgres\n").unwrap();
        std::fs::write(d.dir.join("schema/app.t.yml"), TABLE).unwrap();
        assert_eq!(code(&d.run(&["plan"])), 0);
        d.commit();
        let plan = d.dir.join("out-plan.json");
        let sql = d.dir.join("out-plan.sql");
        std::fs::write(&plan, "earlier plan").unwrap();
        std::fs::write(&sql, "earlier sql").unwrap();
        (d, plan, sql)
    }

    fn connected(d: &Demo, plan: &std::path::Path, sql: &std::path::Path, json: bool) -> Output {
        let mut args = vec![
            "plan",
            "--db",
            UNREACHABLE,
            "--out",
            plan.to_str().unwrap(),
            "--sql",
            sql.to_str().unwrap(),
        ];
        if json {
            args.extend(["--format", "json"]);
        }
        d.run(&args)
    }

    fn untouched(plan: &std::path::Path, sql: &std::path::Path) {
        assert_eq!(std::fs::read_to_string(plan).unwrap(), "earlier plan");
        assert_eq!(std::fs::read_to_string(sql).unwrap(), "earlier sql");
    }

    fn errors(report: &serde_json::Value) -> Vec<(String, String)> {
        report["findings"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|f| f["severity"] == "error")
            .map(|f| {
                (
                    f["id"].as_str().unwrap().to_owned(),
                    f["message"].as_str().unwrap().to_owned(),
                )
            })
            .collect()
    }

    #[test]
    fn invalid_declarations_are_validates_findings_not_a_failed_plan() {
        let (d, plan, sql) = project("connected-invalid");
        for role in ["app_reader", "app_auditor"] {
            std::fs::write(
                d.dir.join(format!("schema/{role}.yml")),
                format!("role: {role}\ngrants:\n  app.t: [view-definition]\n"),
            )
            .unwrap();
        }
        let validated = d.run(&["validate", "--format", "json"]);
        assert_eq!(code(&validated), 2, "{}", stdout(&validated));
        let expected = errors(&serde_json::from_str(&stdout(&validated)).unwrap());
        // Two per role: the permission and the missing schema `usage`.
        assert_eq!(expected.len(), 4, "{expected:?}");
        assert!(
            expected.iter().all(|(id, _)| id == "dialect.rejected"),
            "{expected:?}"
        );

        let o = connected(&d, &plan, &sql, true);
        assert_eq!(code(&o), 2, "{}{}", stdout(&o), stderr(&o));
        let report: serde_json::Value = serde_json::from_str(&stdout(&o))
            .unwrap_or_else(|e| panic!("one JSON document ({e}): {}", stdout(&o)));
        assert_eq!(report["command"], "plan", "{report}");
        assert_eq!(report["result"], "findings", "{report}");
        assert_eq!(errors(&report), expected, "{report}");
        assert!(stderr(&o).is_empty(), "{}", stderr(&o));
        untouched(&plan, &sql);

        // Human output keeps its sentence and its exit.
        let o = connected(&d, &plan, &sql, false);
        assert_eq!(code(&o), 1, "{}{}", stdout(&o), stderr(&o));
        assert!(
            stderr(&o).contains("problem(s) that would reach the database"),
            "{}",
            stderr(&o)
        );
        untouched(&plan, &sql);
    }

    #[test]
    fn a_stale_identity_file_is_the_finding_offline_planning_reports() {
        let (d, plan, sql) = project("connected-stale");
        std::fs::write(
            d.dir.join("schema/app.t.yml"),
            TABLE.replace("primary_key", "  note: {type: integer}\nprimary_key"),
        )
        .unwrap();
        let ids = crate::idtree::snapshot(&d.dir);
        let checked = d.run(&["plan", "--check", "--format", "json"]);
        let offline: serde_json::Value = serde_json::from_str(&stdout(&checked)).unwrap();

        let o = connected(&d, &plan, &sql, true);
        assert_eq!(code(&o), 2, "{}{}", stdout(&o), stderr(&o));
        let report: serde_json::Value = serde_json::from_str(&stdout(&o))
            .unwrap_or_else(|e| panic!("one JSON document ({e}): {}", stdout(&o)));
        assert_eq!(report["result"], "findings", "{report}");
        let findings = report["findings"].as_array().unwrap();
        assert_eq!(findings.len(), 1, "{report}");
        let stale = &findings[0];
        let expected = offline["findings"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["id"] == "identity.stale")
            .unwrap_or_else(|| panic!("offline --check reports it: {offline}"));
        for field in ["id", "severity", "location", "remedy"] {
            assert_eq!(
                stale[field], expected[field],
                "{field}: {report} / {offline}"
            );
        }
        assert!(stderr(&o).is_empty(), "{}", stderr(&o));
        untouched(&plan, &sql);
        assert_eq!(crate::idtree::snapshot(&d.dir), ids);

        let o = connected(&d, &plan, &sql, false);
        assert_eq!(code(&o), 1, "{}{}", stdout(&o), stderr(&o));
        assert!(
            stderr(&o).contains("the identity file is out of date"),
            "{}",
            stderr(&o)
        );
        untouched(&plan, &sql);
        assert_eq!(crate::idtree::snapshot(&d.dir), ids);

        // Once the identity is planned and committed, the same request reaches
        // the database, and a target it cannot reach is still a failure.
        assert_eq!(code(&d.run(&["plan"])), 0);
        d.commit();
        let o = connected(&d, &plan, &sql, true);
        assert_eq!(code(&o), 1, "{}{}", stdout(&o), stderr(&o));
        let report: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
        assert_eq!(report["result"], "unanswerable", "{report}");
        assert_eq!(report["findings"][0]["id"], "plan.failed", "{report}");
        untouched(&plan, &sql);
    }
}

#[path = "support/binding_releases.rs"]
mod binding_releases;

#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB"]
fn baseline_schema_bindings_are_released_before_callee_rewrites() {
    binding_releases::check();
}

#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB"]
fn binding_releases_preserve_independent_connected_computed_releases() {
    binding_releases::check_independent_connected_release();
}

/// A caller gaining a binding is reordered using the connected comparison, not
/// merely rejected by the final observer (#2221). Sensitive names stay apart.
#[test]
#[ignore = "needs a live SQL Server; set PBPS_TEST_DB"]
fn collated_callees_are_scheduled_before_new_bindings_and_apply() {
    let server = std::env::var("PBPS_TEST_DB").unwrap();
    for (slug, collation, same) in [
        ("callee2221_ai", "Latin1_General_100_CI_AI", true),
        ("callee2221_as", "Latin1_General_100_CI_AS", false),
    ] {
        let own = OwnDatabase::collated(&server, slug, collation);
        let connection = own.connection();
        on_server(connection, "CREATE SCHEMA app");
        let d = Demo::new(slug);
        let success = |out: Output| assert_eq!(code(&out), 0, "{}{}", stdout(&out), stderr(&out));
        let write = |file: &str, name: &str, body: &str| {
            d.module(file, &format!("function: app.{name}\ndefinition: |-\n  (@x int) RETURNS int WITH SCHEMABINDING AS BEGIN RETURN {body} END\n"));
        };
        write("callee.yml", "café", "@x");
        write("caller.yml", "a", "@x");
        if !same {
            write("distinct.yml", "cafe", "@x");
        }
        success(d.run(&["plan", "--no-dev"]));
        d.commit();
        success(d.run(&["bootstrap", "--db", connection]));
        write("callee.yml", "café", "@x + 1");
        write("caller.yml", "a", "app.cafe(@x)");
        let preview = d.dir.join("preview.sql");
        success(d.run(&["plan", "--no-dev", "--sql", preview.to_str().unwrap()]));
        let script = std::fs::read_to_string(preview).unwrap();
        if same {
            assert!(
                script.find("FUNCTION [app].[a]").unwrap()
                    < script.find("FUNCTION [app].[café]").unwrap(),
                "the positive regression must start caller-first: {script}"
            );
        }
        d.commit();
        let path = d.dir.join("collated-plan.json");
        success(d.run(&["plan", "--db", connection, "--out", path.to_str().unwrap()]));
        let saved: pbps_model::SavedPlan =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        let at = |name: &str| {
            saved
                .changes
                .changes
                .iter()
                .position(|p| p.change.subject() == name)
                .unwrap()
        };
        if same {
            assert!(at("app.café") < at("app.a"), "{:?}", saved.changes);
        }
        let allowed = saved
            .changes
            .gated_risks()
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(",");
        success(d.run(&[
            "apply",
            "--db",
            connection,
            "--plan",
            path.to_str().unwrap(),
            "--checksum",
            &saved.wire_fingerprint(),
            "--allow",
            &allowed,
        ]));
        on_server(
            connection,
            &format!(
                "IF app.[café](2) <> 3 OR app.a(2) <> {} THROW 51000, 'wrong collated caller result', 1;",
                if same { 3 } else { 2 }
            ),
        );
        success(d.run(&["verify", "--db", connection]));
        success(d.run(&["plan", "--db", connection, "--out", path.to_str().unwrap()]));
        let next: pbps_model::SavedPlan =
            serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        assert!(next.changes.is_empty(), "{:?}", next.changes);
    }
}

#[path = "support/abrupt_recovery.rs"]
mod abrupt_recovery;

#[test]
#[ignore = "needs a live database"]
fn abrupt_transactional_apply_preserves_atomic_recovery() {
    use abrupt_recovery::{Case, Loss};
    for (index, loss) in [Loss::Release, Loss::Process, Loss::Session]
        .into_iter()
        .enumerate()
    {
        let own = OwnDatabase::new(
            &std::env::var("PBPS_TEST_DB").unwrap(),
            &format!("abrupt1131_transactional_{index}"),
        );
        abrupt_recovery::run(
            own.connection(),
            pbps_db::Driver::Mssql,
            loss,
            Case::Transactional,
        );
    }
}

#[test]
#[ignore = "needs a live database"]
fn abrupt_staged_ddl_refuses_unrecorded_progress() {
    use abrupt_recovery::{Case, Loss};
    for (index, loss) in [Loss::Release, Loss::Process, Loss::Session]
        .into_iter()
        .enumerate()
    {
        let own = OwnDatabase::new(
            &std::env::var("PBPS_TEST_DB").unwrap(),
            &format!("abrupt1131_stagedddl_{index}"),
        );
        abrupt_recovery::run(
            own.connection(),
            pbps_db::Driver::Mssql,
            loss,
            Case::StagedDdl,
        );
    }
}

#[test]
#[ignore = "needs a live database"]
fn abrupt_staged_row_write_refuses_unproved_replay() {
    use abrupt_recovery::{Case, Loss};
    for (index, loss) in [Loss::Release, Loss::Process, Loss::Session]
        .into_iter()
        .enumerate()
    {
        let own = OwnDatabase::new(
            &std::env::var("PBPS_TEST_DB").unwrap(),
            &format!("abrupt1131_stagedrow_{index}"),
        );
        abrupt_recovery::run(
            own.connection(),
            pbps_db::Driver::Mssql,
            loss,
            Case::StagedRow,
        );
    }
}

#[test]
#[ignore = "needs a live database"]
fn abrupt_committed_apply_without_caller_success_is_not_replayed() {
    use abrupt_recovery::{Case, Loss};
    for (index, loss) in [Loss::Release, Loss::Process, Loss::Session]
        .into_iter()
        .enumerate()
    {
        let own = OwnDatabase::new(
            &std::env::var("PBPS_TEST_DB").unwrap(),
            &format!("abrupt1131_committed_{index}"),
        );
        abrupt_recovery::run(
            own.connection(),
            pbps_db::Driver::Mssql,
            loss,
            Case::Committed,
        );
    }
}
#[cfg(target_os = "linux")]
#[test]
#[ignore = "needs a live database"]
fn abrupt_staged_apply_resumes_from_a_durable_checkpoint_before_the_next_step() {
    use abrupt_recovery::{Case, Loss};
    for (index, loss) in [Loss::Release, Loss::Process, Loss::Session]
        .into_iter()
        .enumerate()
    {
        let own = OwnDatabase::new(
            &std::env::var("PBPS_TEST_DB").unwrap(),
            &format!("abrupt1131_checkpoint_{index}"),
        );
        abrupt_recovery::run(
            own.connection(),
            pbps_db::Driver::Mssql,
            loss,
            Case::Checkpoint,
        );
    }
}

#[path = "support/compatibility.rs"]
mod compatibility;

#[test]
#[ignore = "needs a qualified live engine; run scripts/compatibility-tests.sh"]
fn compatibility_core_contract() {
    compatibility::run(pbps_db::Driver::Mssql, "PBPS_TEST_DB", "mssql2025");
}

#[path = "support/pull_identity.rs"]
mod pull_identity;

#[test]
#[ignore = "needs live SQL Server"]
fn unchanged_forced_pull_preserves_identities_rows_and_history() {
    pull_identity::unchanged(&std::env::var("PBPS_TEST_DB").unwrap(), false);
}

#[test]
#[ignore = "needs live SQL Server"]
fn forced_pull_mints_only_added_objects() {
    pull_identity::additions(&std::env::var("PBPS_TEST_DB").unwrap(), false);
}

#[test]
#[ignore = "needs live SQL Server"]
fn yaml_identity_changes_still_require_intent_and_risk_approval() {
    pull_identity::intent_and_drift(&std::env::var("PBPS_TEST_DB").unwrap(), false, false);
}

#[test]
#[ignore = "needs live SQL Server"]
fn forced_pull_publishes_drift_without_accepting_it() {
    pull_identity::intent_and_drift(&std::env::var("PBPS_TEST_DB").unwrap(), false, true);
}

#[test]
fn forced_pull_refuses_damaged_identity_history_before_connecting() {
    let orphan = "{\"_generated\": \"x\", \"format\": 1, \"uid\": \"r_aaaaaa\", \
                  \"table\": \"dbo.t\", \"columns\": {\"_end\": true}}";
    for (name, contents, expected) in [
        ("malformed", b"not JSON".as_slice(), "not a valid identity file"),
        (
            "version",
            b"{\"_generated\": \"x\", \"format\": 999, \"uid\": \"t_aaaaaa\", \"table\": \"dbo.t\", \"columns\": {\"_end\": true}}"
                .as_slice(),
            "is layout format 999",
        ),
        (
            "orphan",
            orphan.as_bytes(),
            "does not match where it appears",
        ),
        ("unreadable", b"\xff".as_slice(), "cannot read"),
    ] {
        let d = Demo::new(&format!("pull-ids-{name}"));
        d.table(ONE_COLUMN);
        crate::idtree::write_raw(&d.dir, "dbo.t.json", contents);
        let out = d.run(&[
            "pull",
            "--force",
            "--db",
            "Server=127.0.0.1,1;Database=missing",
        ]);
        assert_eq!(code(&out), 1, "{}{}", stdout(&out), stderr(&out));
        assert!(stderr(&out).contains(expected), "{}", stderr(&out));
        assert!(
            stderr(&out).contains("restore the identity files from git"),
            "{}",
            stderr(&out)
        );
        assert!(!stderr(&out).contains("cannot connect"), "{}", stderr(&out));
        assert_eq!(std::fs::read(d.ids_dir().join("dbo.t.json")).unwrap(), contents);
        assert_eq!(
            std::fs::read_to_string(d.dir.join("schema/dbo.t.yml")).unwrap(),
            ONE_COLUMN
        );
    }
    // A path that is not a directory is not "no identities".
    let d = Demo::new("pull-ids-directory");
    std::fs::create_dir_all(d.dir.join(".pbps")).unwrap();
    std::fs::write(d.ids_dir(), "not a directory").unwrap();
    let out = d.run(&[
        "pull",
        "--force",
        "--db",
        "Server=127.0.0.1,1;Database=missing",
    ]);
    assert_eq!(code(&out), 1);
    assert!(
        stderr(&out).contains("is not a directory"),
        "{}",
        stderr(&out)
    );
    assert!(d.ids_dir().is_file());
}

#[test]
#[cfg(unix)]
fn forced_pull_distinguishes_dangling_identity_links_from_absent_history() {
    let d = Demo::new("pull-ids-dangling-link");
    d.table(ONE_COLUMN);
    let initialized = d.run(&["plan"]);
    assert_eq!(code(&initialized), 0, "{}", stderr(&initialized));
    // The tree directory is a link to history that then goes away.
    let target = d.dir.join("ids-history");
    std::fs::rename(d.ids_dir(), &target).unwrap();
    std::os::unix::fs::symlink("../ids-history", d.ids_dir()).unwrap();
    d.commit();
    std::fs::remove_dir_all(&target).unwrap();

    let args = [
        "pull",
        "--force",
        "--db",
        "Server=127.0.0.1,1;Database=missing",
    ];
    let refused = d.run(&args);
    assert_eq!(code(&refused), 1);
    let error = stderr(&refused);
    assert!(error.contains("is not a directory"), "{error}");
    assert!(
        error.contains("restore the identity files from git"),
        "{error}"
    );
    assert!(!error.contains("cannot connect"), "{error}");
    assert_eq!(
        std::fs::read_link(d.ids_dir()).unwrap(),
        std::path::Path::new("../ids-history")
    );
    assert!(!target.exists());
    assert_eq!(
        std::fs::read_to_string(d.dir.join("schema/dbo.t.yml")).unwrap(),
        ONE_COLUMN
    );

    // A genuinely absent entry still reaches the connection for new adoption.
    std::fs::remove_file(d.ids_dir()).unwrap();
    let absent = d.run(&args);
    assert_eq!(code(&absent), 1);
    let error = stderr(&absent);
    assert!(error.contains("cannot connect"), "{error}");
    assert!(!error.contains("is not a directory"), "{error}");
    assert!(!d.ids_dir().exists());
}

#[test]
#[ignore = "needs live SQL Server"]
fn forced_pull_preserves_applied_column_rename_and_drop_history() {
    pull_identity::column_history(&std::env::var("PBPS_TEST_DB").unwrap(), false);
}

#[cfg(test)]
mod certified_fixture {
    include!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../pbps-diff/tests/support/emission.rs"
    ));
}

#[test]
fn a_sql_server_project_refuses_a_declared_type_by_name() {
    let d = Demo::new("managed-type-mssql1635");
    std::fs::write(
        d.dir.join("schema/app.mood.type.yml"),
        "enum: app.mood\nvalues: [sad, happy]\n",
    )
    .unwrap();
    let output = d.run(&["validate"]);
    assert_ne!(code(&output), 0);
    let message = stderr(&output);
    assert!(
        message.contains("app.mood")
            && message.contains("does not support declared enum and domain types"),
        "{message}"
    );
    std::fs::write(d.dir.join("pbps.yml"), "dialect: postgres\n").unwrap();
    let output = d.run(&["validate"]);
    assert_eq!(code(&output), 0, "{}", stderr(&output));
}

#[path = "support/state_history.rs"]
mod state_history;

#[test]
#[ignore = "needs live mssql"]
fn state_history_round_trips_and_recovers_through_a_new_forward_plan() {
    state_history::recovery(&std::env::var("PBPS_TEST_DB").unwrap(), false);
}

#[test]
#[ignore = "needs live mssql"]
fn state_history_refusals_preserve_the_project_and_distinguish_ledger_states() {
    state_history::refusals(&std::env::var("PBPS_TEST_DB").unwrap(), false);
}

#[test]
#[ignore = "needs live mssql"]
fn state_history_requires_readable_snapshots_but_no_database_write_privileges() {
    state_history::permissions(&std::env::var("PBPS_TEST_DB").unwrap(), false);
}

#[cfg(unix)]
#[test]
#[ignore = "needs live SQL Server"]
fn forced_state_export2348_keeps_the_mode_of_the_declaration_it_replaces() {
    state_history::forced_export_keeps_declaration_modes(
        &std::env::var("PBPS_TEST_DB").unwrap(),
        false,
    );
}

#[test]
#[ignore = "needs live mssql"]
fn state_history_keeps_raw_names_in_declarations_and_json_and_shows_them_once() {
    state_history::hostile_names(&std::env::var("PBPS_TEST_DB").unwrap(), false);
}

#[test]
fn state_history_setup_failures_keep_the_single_json_envelope() {
    let d = Demo::new("history-setup2289");
    std::fs::remove_file(d.dir.join("pbps.yml")).unwrap();
    for command in ["show", "diff", "export"] {
        let out = d.run(&["state", command, "1", "--format", "json"]);
        assert_eq!(code(&out), 1, "{}{}", stdout(&out), stderr(&out));
        let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(report["command"], format!("state {command}"));
        assert_eq!(report["result"], "unanswerable");
        assert!(report.get("data").is_none());
    }
}

#[test]
#[ignore = "needs live mssql"]
fn state_history_uses_recorded_uids_and_preserves_later_rename_intent() {
    state_history::identities(&std::env::var("PBPS_TEST_DB").unwrap(), false);
}

#[test]
#[ignore = "needs live mssql"]
fn state_history_reads_baseline_and_forced_snapshots_with_retained_dropped_column_ids() {
    state_history::retained_column_ids(&std::env::var("PBPS_TEST_DB").unwrap(), false);
}

#[test]
#[ignore = "needs live mssql"]
fn state_history_diffs_baseline_and_forced_snapshot_columns_without_recorded_uids() {
    state_history::unrecorded_column_ids(&std::env::var("PBPS_TEST_DB").unwrap(), false);
}

#[test]
#[ignore = "needs live mssql"]
fn state_history_unchanged_snapshots_and_baselines_do_not_restate_authored_sql() {
    state_history::unchanged_sql(&std::env::var("PBPS_TEST_DB").unwrap(), false);
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "needs live mssql"]
fn state_history_export_json_reports_non_utf8_project_and_stale_paths() {
    state_history::non_utf8_paths(&std::env::var("PBPS_TEST_DB").unwrap(), false);
}

#[test]
#[ignore = "needs live mssql"]
fn state_history_matches_an_unrecorded_column_to_its_later_recorded_uid() {
    state_history::acquired_column_ids(&std::env::var("PBPS_TEST_DB").unwrap(), false);
}

#[test]
#[ignore = "needs live mssql"]
fn state_history_diffs_omit_unrecorded_public_execution_policy_and_report_the_limit() {
    state_history::public_execution_is_unknown(&std::env::var("PBPS_TEST_DB").unwrap(), false);
}

#[path = "support/pull_publication.rs"]
mod pull_publication;

#[test]
#[ignore = "needs live SQL Server"]
fn forced_pull2311_replaces_differently_cased_aliases_with_one_loadable_declaration() {
    pull_publication::aliases(&std::env::var("PBPS_TEST_DB").unwrap(), false, true);
}

#[cfg(unix)]
#[test]
#[ignore = "needs live SQL Server"]
fn forced_pull2311_replaces_output_symlinks_before_removing_stale_targets() {
    pull_publication::aliases(&std::env::var("PBPS_TEST_DB").unwrap(), false, false);
}

#[test]
#[ignore = "needs live SQL Server"]
fn forced_pull2311_invalid_staging_leaves_the_project_byte_identical() {
    pull_publication::invalid_staging(&std::env::var("PBPS_TEST_DB").unwrap(), false);
}

#[cfg(unix)]
#[test]
#[ignore = "needs live SQL Server"]
fn forced_pull2311_protects_config_and_identities_from_output_and_stale_aliases() {
    pull_publication::protected_aliases(&std::env::var("PBPS_TEST_DB").unwrap(), false);
}

#[test]
#[ignore = "needs live SQL Server"]
fn forced_pull2311_directory_output_failures_restore_the_project() {
    pull_publication::output_directories(&std::env::var("PBPS_TEST_DB").unwrap(), false);
}

#[cfg(unix)]
#[test]
#[ignore = "needs live SQL Server"]
fn forced_pull2311_preserves_restrictive_permissions_when_replacing_data() {
    pull_publication::restrictive_permissions(&std::env::var("PBPS_TEST_DB").unwrap(), false);
}

#[cfg(unix)]
#[test]
#[ignore = "needs live SQL Server"]
fn forced_pull2311_dangling_output_parent_failure_restores_the_project() {
    pull_publication::dangling_output_parent(&std::env::var("PBPS_TEST_DB").unwrap(), false);
}

#[cfg(unix)]
#[test]
#[ignore = "needs live SQL Server"]
fn publication2351_pull_and_export_restore_failures_and_keep_restricted_hardlink_replacements() {
    pull_publication::restorable_commands(&std::env::var("PBPS_TEST_DB").unwrap(), false);
}

#[path = "support/message_boundaries.rs"]
mod message_boundaries;

#[test]
#[ignore = "needs a live SQL Server; run through the lane wrapper"]
fn step5_connected_drift_and_ledger_refusals_show_each_name_once() {
    message_boundaries::drift_and_ledger(&std::env::var("PBPS_TEST_DB").unwrap(), false);
}

#[path = "support/dropped_ledger3096.rs"]
mod dropped_ledger3096;

#[test]
#[ignore = "needs a live SQL Server; run through the lane wrapper"]
fn an_apply_on_a_database_whose_ledger_was_dropped_refuses_before_recreating_it() {
    dropped_ledger3096::apply_refuses_before_recreating_the_ledger(
        &std::env::var("PBPS_TEST_DB").unwrap(),
        pbps_db::Driver::Mssql,
    );
}

#[test]
#[ignore = "needs a live SQL Server; run through the lane wrapper"]
fn a_database_holding_declared_objects_without_a_ledger_is_named_both_ways() {
    dropped_ledger3096::readers_name_both_possibilities(
        &std::env::var("PBPS_TEST_DB").unwrap(),
        pbps_db::Driver::Mssql,
    );
}

#[path = "support/stale_checkout.rs"]
mod stale_checkout;

#[test]
#[ignore = "needs live mssql"]
fn stale_checkouts_cannot_remove_target_managed_objects() {
    stale_checkout::acceptance(&std::env::var("PBPS_TEST_DB").unwrap(), false);
}

#[test]
#[ignore = "needs live mssql"]
fn failed_attempts_do_not_replace_deployed_commit_evidence() {
    stale_checkout::failed_attempt(&std::env::var("PBPS_TEST_DB").unwrap(), false);
}

#[path = "support/fresh_identity.rs"]
mod fresh_identity;

#[test]
#[ignore = "needs live SQL Server"]
fn fresh_identities_after_a_forced_pull_are_named_as_replaced() {
    fresh_identity::forced_pull(&std::env::var("PBPS_TEST_DB").unwrap(), false);
}

#[test]
#[ignore = "needs live SQL Server"]
fn adopting_after_the_identity_files_are_removed_keeps_the_table_managed() {
    fresh_identity::unwritten_identities(&std::env::var("PBPS_TEST_DB").unwrap(), false);
}

#[test]
#[ignore = "needs live SQL Server"]
fn adopting_after_a_replaced_table_records_the_column_it_hid() {
    fresh_identity::column_hidden_by_replaced_table(&std::env::var("PBPS_TEST_DB").unwrap(), false);
}

#[test]
#[ignore = "needs live SQL Server"]
fn adopting_with_an_undeployed_table_rename_records_the_intent_pull_asks_for() {
    fresh_identity::undeployed_table_rename(&std::env::var("PBPS_TEST_DB").unwrap(), false);
}

#[test]
#[ignore = "needs live SQL Server"]
fn a_second_checkout_is_told_the_identity_remedy_with_its_ancestry_refusal() {
    fresh_identity::second_checkout(&std::env::var("PBPS_TEST_DB").unwrap(), false);
}

#[test]
#[ignore = "needs live SQL Server"]
fn a_second_project_without_git_is_refused_for_replaced_identities() {
    fresh_identity::second_project_without_git(&std::env::var("PBPS_TEST_DB").unwrap(), false);
}

#[test]
#[ignore = "needs live SQL Server"]
fn one_replaced_column_identity_is_named_alone() {
    fresh_identity::one_column(&std::env::var("PBPS_TEST_DB").unwrap(), false);
}

#[test]
#[ignore = "needs live SQL Server"]
fn restored_identity_files_plan_no_changes() {
    fresh_identity::restored(&std::env::var("PBPS_TEST_DB").unwrap(), false);
}

#[test]
#[ignore = "needs live SQL Server"]
fn adopting_fresh_identities_with_baseline_plans_no_changes() {
    fresh_identity::adopted_by_baseline(&std::env::var("PBPS_TEST_DB").unwrap(), false);
}

#[test]
#[ignore = "needs live SQL Server"]
fn a_retired_and_recreated_table_stays_a_gated_destructive_change() {
    fresh_identity::retired_and_recreated(&std::env::var("PBPS_TEST_DB").unwrap(), false);
}

#[path = "support/data_work.rs"]
mod data_work;

#[test]
#[ignore = "needs live mssql"]
fn data_work_records_preserve_schema_and_plan() {
    data_work::acceptance(&std::env::var("PBPS_TEST_DB").unwrap(), false);
}

#[test]
#[ignore = "needs live mssql"]
fn data_work_refuses_missing_and_unreadable_evidence() {
    data_work::refusals(&std::env::var("PBPS_TEST_DB").unwrap(), false);
}

#[test]
#[ignore = "needs live mssql"]
fn data_work_serializes_writers_and_preserves_staged_checkpoints() {
    data_work::locked_and_staged(&std::env::var("PBPS_TEST_DB").unwrap(), false);
}

#[test]
#[ignore = "needs live mssql"]
fn data_work_does_not_replace_deployed_commit_evidence() {
    data_work::ancestry(&std::env::var("PBPS_TEST_DB").unwrap(), false);
}

#[test]
fn data_work_preserves_cli_audit_and_json_boundaries() {
    data_work::cli_boundaries(false);
}

#[path = "support/live_diff.rs"]
mod live_diff;

/// `pbps diff` (#3028). A module of its own, so that one ownership rule
/// covers every live case in it.
mod live_diff_mssql {
    use super::*;

    #[test]
    #[ignore = "needs live mssql"]
    fn a_matching_database_is_no_difference_and_nothing_is_written() {
        live_diff::a_matching_database_has_no_difference_and_gains_nothing(
            &std::env::var("PBPS_TEST_DB").unwrap(),
            false,
        );
    }

    #[test]
    #[ignore = "needs live mssql"]
    fn a_missing_column_is_one_added_column() {
        live_diff::a_missing_column_is_one_added_column(
            &std::env::var("PBPS_TEST_DB").unwrap(),
            false,
        );
    }

    #[test]
    #[ignore = "needs live mssql"]
    fn what_was_not_compared_is_listed_and_is_no_difference() {
        live_diff::what_was_not_compared_is_listed_and_is_no_difference(
            &std::env::var("PBPS_TEST_DB").unwrap(),
            false,
        );
    }

    #[test]
    #[ignore = "needs live mssql"]
    fn names_are_all_it_pairs_by_so_a_rename_is_a_drop_and_a_create() {
        live_diff::a_rename_is_a_drop_and_a_create(&std::env::var("PBPS_TEST_DB").unwrap(), false);
    }

    #[test]
    #[ignore = "needs live mssql"]
    fn a_respelled_text_is_reported_apart_from_the_changes() {
        live_diff::a_respelled_text_is_a_text_difference_until_pulled(
            &std::env::var("PBPS_TEST_DB").unwrap(),
            false,
        );
    }

    #[test]
    #[ignore = "needs live mssql"]
    fn a_ledger_does_not_change_the_answer() {
        live_diff::a_ledger_does_not_change_the_answer(
            &std::env::var("PBPS_TEST_DB").unwrap(),
            false,
        );
    }

    #[test]
    fn without_a_database_it_is_unanswerable_and_writes_nothing() {
        live_diff::without_a_database(false);
    }
}

#[path = "support/consumer_contracts.rs"]
mod consumer_contracts;

#[test]
#[ignore = "needs live mssql"]
fn consumer_contracts_connected_refusals_and_saved_apply_boundary() {
    consumer_contracts::live(&std::env::var("PBPS_TEST_DB").unwrap(), false);
}

#[path = "support/consumer_retirements.rs"]
mod consumer_retirements;

#[test]
#[ignore = "needs live mssql"]
fn consumer_retirements_connected_evidence_uses_the_deployed_revision() {
    consumer_retirements::live(&std::env::var("PBPS_TEST_DB").unwrap());
}

#[path = "support/deployment_services.rs"]
mod deployment_services1165;

#[test]
fn deployment_services1165_offline_bytes_and_early_refusals_stay_unchanged() {
    deployment_services1165::offline(false);
}

#[test]
#[ignore = "needs live SQL Server"]
fn deployment_services1165_command_contracts_on_mssql() {
    deployment_services1165::connected(&std::env::var("PBPS_TEST_DB").unwrap(), false);
}

mod offline_comparison_base {
    use super::*;

    fn succeeds(output: Output) -> Output {
        assert_eq!(code(&output), 0, "{}{}", stdout(&output), stderr(&output));
        output
    }

    #[test]
    fn offline_plan_comparison_base_is_named_with_deployment_alternatives() {
        let d = Demo::new("offline-base2603");
        d.table(ONE_COLUMN);
        succeeds(d.run(&["plan", "--no-dev"]));
        d.commit();
        let git = |args: &[&str]| {
            let out = Command::new("git")
                .arg("-C")
                .arg(&d.root)
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success(), "{}", stderr(&out));
            stdout(&out).trim().to_owned()
        };
        let base = git(&["rev-parse", "HEAD"]);
        let out = succeeds(d.run(&["plan", "--no-dev"]));
        assert!(
            stdout(&out).contains(&format!("No changes against HEAD ({}).", &base[..7])),
            "{}",
            stdout(&out)
        );
        // Move HEAD without changing the schema: --since must show the requested
        // older commit, rather than whichever commit is current when rendered.
        std::fs::write(d.root.join("notes.txt"), "later commit\n").unwrap();
        d.commit();
        let since = &base[..12];
        for args in [
            vec!["plan", "--no-dev"],
            vec!["plan", "--no-dev", "--since", since],
        ] {
            let out = succeeds(d.run(&args));
            let text = stdout(&out);
            let (label, sha) = if args.len() > 2 {
                (since.to_owned(), base.clone())
            } else {
                ("HEAD".into(), git(&["rev-parse", "HEAD"]))
            };
            assert!(
                text.contains(&format!("No changes against {label} ({}).", &sha[..7])),
                "{text}"
            );
            for needed in [
                "A deployed environment may be behind",
                "--since <commit>",
                "plan --db",
                "plan --env",
            ] {
                assert!(text.contains(needed), "{needed}: {text}");
            }
            let mut json_args = args.clone();
            json_args.extend(["--format", "json"]);
            let value: serde_json::Value =
                serde_json::from_str(&stdout(&succeeds(d.run(&json_args)))).unwrap();
            assert_eq!(
                value["data"],
                serde_json::json!({
                    "baseline": format!("git {label} (1 objects)"),
                    "changes": 0, "tables": 0, "modules": 0, "roles": 0, "risks": []
                }),
                "{value}"
            );
        }
    }

    #[test]
    fn offline_plan_with_changes_does_not_add_no_change_comparison_advice() {
        let d = Demo::new("offline-changes2603");
        d.table(ONE_COLUMN);
        succeeds(d.run(&["plan", "--no-dev"]));
        d.commit();
        d.table("table: dbo.t\ncolumns:\n  id: {type: bigint, nullable: false}\n  label: {type: varchar(20)}\n");
        let out = succeeds(d.run(&["plan", "--no-dev"]));
        let text = stdout(&out);
        assert!(
            text.contains("1 change(s)") && text.contains("label"),
            "{text}"
        );
        assert!(
            !text.contains("No changes") && !text.contains("A deployed environment may be behind"),
            "{text}"
        );
    }
}

#[test]
fn test_input_refusals_use_the_published_envelope_without_runtime_acquisition() {
    let d = Demo::new("test1165-envelope");
    let out = d.run(&["test", "--format", "json"]);
    assert_eq!(code(&out), 2);
    let validator = jsonschema::validator_for(&envelope_schema()).unwrap();
    envelope_matches_schema(&validator, "test", &out);
    let value: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(value["data"]["run_id"].is_null());
    assert!(value["data"]["input"].is_null());
    assert!(value["data"]["unavailable"]["run_id"].is_string());
    assert!(value["data"].get("plan").is_none());
    let previous = serde_json::from_str(include_str!(
        "fixtures/published-schemas/82/envelope.schema.json"
    ))
    .unwrap();
    assert!(
        !jsonschema::validator_for(&previous)
            .unwrap()
            .is_valid(&value),
        "the new command requires DEC-1734.1's new archive floor"
    );
}

#[cfg(not(target_os = "linux"))]
#[test]
fn test_cleanup_refuses_an_unsupported_ownership_platform_with_an_envelope() {
    let d = Demo::new("test1165-platform");
    let out = Command::new(BIN)
        .args(["test", "--cleanup", "--format", "json"])
        .env("XDG_STATE_HOME", &d.dir)
        .output()
        .unwrap();
    assert_eq!(code(&out), 1);
    let value: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(value["result"], "unanswerable");
    assert_eq!(value["data"]["cleanup_confirmed"], false);
}

// The typed `depends_on:` prefixes the engine path of which only a live run
// shows (#2469 D). The PostgreSQL cases are run by `flow_pg`.
#[path = "support/depends_on2469.rs"]
#[allow(
    dead_code,
    reason = "the PostgreSQL cases are run by the `flow_pg` target"
)]
mod depends_on2469;

mod typed_depends_on2469 {
    use super::*;

    #[test]
    #[ignore = "needs live mssql"]
    fn a_view_index_annotation_holds_the_whole_view_group_on_mssql() {
        depends_on2469::a_view_index_annotation_holds_the_whole_view_group(
            &std::env::var("PBPS_TEST_DB").unwrap(),
        );
    }

    #[test]
    #[ignore = "needs live mssql"]
    fn a_project_with_typed_depends_on_applies_in_the_declared_order_on_mssql() {
        depends_on2469::a_project_with_typed_depends_on_applies_in_the_declared_order(
            &std::env::var("PBPS_TEST_DB").unwrap(),
            false,
        );
    }
}
