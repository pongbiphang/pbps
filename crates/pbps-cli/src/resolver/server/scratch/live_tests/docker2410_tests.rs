//! Crash recovery of a Docker scratch (#2410, DEC-2410.3), on the pinned
//! PostgreSQL image. A killed run leaves what it made: a running container,
//! named for its token and labelled, with or without the session its run kept
//! in the server. These tests make that state by hand with the names and
//! labels a run gives it; the real SIGKILLs of a `pbps plan` are in
//! `tests/flow_pg.rs`. The grace for a container that never had a keeper is
//! twenty seconds here, not five minutes.

use super::super::container::{
    Keeper, swept, swept_alone, swept_losing_the_identity_read, swept_with_observation,
    swept_with_observation_within,
};
use super::super::removal_race2807_tests::{
    WHILE_PAUSED, accept_kept, confirmed_absent, confirmed_absent_within, docker, try_docker,
    unless_removed, unless_removing,
};
use super::setting;
use crate::resolver::server::engine::{self, container::owned};
use pbps_db::resolver::Kept;
use pbps_db::{Conn, Driver};
use std::process::Command;
use std::time::Duration;

/// The grace the tests that cross it sweep their own container under, with
/// `swept_alone`. Every other sweep keeps the run's own grace.
const GRACE: Duration = Duration::from_secs(20);

fn token() -> String {
    format!("{:032x}", rand::random::<u128>())
}

fn image() -> String {
    setting("PBPS_TEST_PG_SCRATCH_IMAGE")
}

fn exists(name: &str) -> bool {
    Command::new("docker")
        .args(["container", "inspect", name])
        .output()
        .expect("docker runs")
        .status
        .success()
}

fn volumes_of(name: &str) -> Vec<String> {
    docker(&[
        "container",
        "inspect",
        "--format",
        "{{range .Mounts}}{{.Name}} {{end}}",
        name,
    ])
    .split_whitespace()
    .map(str::to_owned)
    .collect()
}

fn volume_exists(name: &str) -> bool {
    Command::new("docker")
        .args(["volume", "inspect", name])
        .output()
        .expect("docker runs")
        .status
        .success()
}

/// Removes the containers a test made, whatever it found.
struct Made(Vec<String>);

impl Drop for Made {
    fn drop(&mut self) {
        for name in &self.0 {
            let _ = Command::new("docker")
                .args(["rm", "--force", "--volumes", name])
                .output();
        }
    }
}

/// Starts a PostgreSQL container the way a run does: named for its token,
/// labelled with it and its engine, the password in its environment, one
/// loopback port published. Returns its name and a connection to its server.
async fn start(made: &mut Made, token: &str) -> (String, String) {
    let name = format!("pbps-scratch-{token}");
    docker(&[
        "run",
        "--detach",
        "--pull",
        "never",
        "--name",
        &name,
        "--label",
        "pbps.resolver=scratch",
        "--label",
        &format!("pbps.resolver.token={token}"),
        "--label",
        "pbps.resolver.engine=postgres",
        "--env",
        "POSTGRES_PASSWORD=secret2410",
        "--publish",
        "127.0.0.1::5432",
        &image(),
    ]);
    made.0.push(name.clone());
    let port = docker(&["port", &name, "5432/tcp"]);
    let port = port.trim().strip_prefix("127.0.0.1:").unwrap().to_owned();
    let connection = format!(
        "host=127.0.0.1 port={port} user=postgres password=secret2410 dbname=postgres sslmode=disable"
    );
    for _ in 0..240 {
        if let Ok(mut conn) = Conn::connect(Driver::Postgres, &connection).await
            && conn.query("SELECT 1 AS ok").await.is_ok()
        {
            return (name, connection);
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    panic!("the container {name} never accepted a connection");
}

/// What a sweep reported of one container. Other runs on the same daemon have
/// containers of their own in the same report, and they are not a test's
/// business (concurrent runs on one daemon are a supported case).
fn removed(report: &super::super::recovery::Report, name: &str) -> bool {
    report
        .groups
        .iter()
        .flat_map(|group| &group.removed)
        .any(|resource| resource.names.iter().any(|n| n == name))
}

fn kept_why(report: &super::super::recovery::Report, name: &str) -> Vec<String> {
    report
        .groups
        .iter()
        .flat_map(|group| &group.kept)
        .filter(|kept| kept.resource.names.iter().any(|n| n == name))
        .map(|kept| kept.why.clone())
        .collect()
}

/// Whether a sweep found the owner of `token` alive.
fn alive(report: &super::super::recovery::Report, token: &str) -> bool {
    report.live.iter().any(|live| live == token)
}

#[tokio::test]
#[ignore = "requires the pinned PostgreSQL servers and a container runtime"]
async fn a_container_whose_keeper_connected_and_is_gone_is_removed_at_once() {
    let mut made = Made(Vec::new());
    let dead = token();
    let (name, connection) = start(&mut made, &dead).await;
    let volumes = volumes_of(&name);
    // The run's session, and then its death: the server shows it gone, and
    // knows it was there.
    drop(
        Keeper::open(owned(Driver::Postgres), &connection, &dead)
            .await
            .unwrap(),
    );
    let report = swept(&token()).await;
    // Another remover on the shared host may have taken it first (#2807): what
    // is asked is that the container and its volumes are confirmed gone, and
    // that this sweep neither spared it nor kept it for any other reason.
    confirmed_absent(&name, &volumes)
        .await
        .unwrap_or_else(|why| panic!("{why}: {report:?}"));
    accept_kept(&kept_why(&report, &name), &name).unwrap_or_else(|why| panic!("{why}: {report:?}"));
    assert!(!alive(&report, &dead), "{report:?}");
}

#[tokio::test]
#[ignore = "requires the pinned PostgreSQL servers and a container runtime"]
async fn a_keeper_that_connects_between_the_two_reads_is_alive_and_not_yet_kept() {
    let mut made = Made(Vec::new());
    let run = token();
    let (_, connection) = start(&mut made, &run).await;
    // The reader stops between its reads while the run's keeper connects and
    // marks the server: a keeper that is there and a mark that is not yet
    // read, never a session that was missed and a mark that was seen.
    let (between, go) = engine::pause_between_reads(&run);
    let reader = token();
    let (seen, keeper) = tokio::join!(
        engine::keeper_seen(owned(Driver::Postgres), &connection, &reader, &run),
        async {
            between.await.unwrap();
            let keeper = Keeper::open(owned(Driver::Postgres), &connection, &run)
                .await
                .unwrap();
            go.send(()).unwrap();
            keeper
        }
    );
    let kept = Kept {
        alive: true,
        ever: false,
    };
    assert_eq!(seen.unwrap(), Some(kept));
    drop(keeper);
}

#[tokio::test]
#[ignore = "requires the pinned PostgreSQL servers and a container runtime"]
async fn a_container_that_never_connected_is_kept_inside_the_grace_and_removed_after_it() {
    let mut made = Made(Vec::new());
    let dead = token();
    let (name, _) = start(&mut made, &dead).await;
    let inside = swept_alone(&token(), &dead, GRACE).await;
    let kept = exists(&name);
    tokio::time::sleep(GRACE + Duration::from_millis(1500)).await;
    let after = swept_alone(&token(), &dead, GRACE).await;
    let gone = !exists(&name);
    assert!(kept, "a run that has not connected yet may still");
    assert!(
        alive(&inside, &dead) && !removed(&inside, &name) && kept_why(&inside, &name).is_empty(),
        "{inside:?}"
    );
    assert!(gone, "removed after the grace: {after:?}");
    assert!(!alive(&after, &dead), "{after:?}");
    assert!(
        after.groups.iter().all(|group| group.token == dead),
        "a confined sweep judges no other run's container: {after:?}"
    );
}

#[tokio::test]
#[ignore = "requires the pinned PostgreSQL servers and a container runtime"]
async fn a_live_runs_container_is_never_touched_even_past_the_grace() {
    let mut made = Made(Vec::new());
    let live = token();
    let (name, connection) = start(&mut made, &live).await;
    let keeper = Keeper::open(owned(Driver::Postgres), &connection, &live)
        .await
        .unwrap();
    tokio::time::sleep(GRACE + Duration::from_millis(1500)).await;
    let report = swept_alone(&token(), &live, GRACE).await;
    let kept = exists(&name);
    drop(keeper);
    assert!(kept, "its keeper is in the server");
    assert!(
        alive(&report, &live) && !removed(&report, &name) && kept_why(&report, &name).is_empty(),
        "{report:?}"
    );
}

#[tokio::test]
#[ignore = "requires the pinned PostgreSQL servers and a container runtime"]
async fn a_container_that_has_exited_is_removed_at_once() {
    let mut made = Made(Vec::new());
    let dead = token();
    let (name, _) = start(&mut made, &dead).await;
    // Read before the kill: a remover that wins the race erases the record
    // these names would come from (DEC-2513.1).
    let volumes = volumes_of(&name);
    docker(&["kill", &name]);
    let report = swept(&token()).await;
    // Six PG shards and two SQL Server shards sweep one Docker host, so
    // another shard's sweep may remove this container between this sweep's
    // listing and its identity read (#2807). Either outcome is a removal; what
    // is demanded is that the container and every volume it owned are gone and
    // that this sweep kept it for no other reason.
    confirmed_absent(&name, &volumes)
        .await
        .unwrap_or_else(|why| panic!("{why}: {report:?}"));
    accept_kept(&kept_why(&report, &name), &name).unwrap_or_else(|why| panic!("{why}: {report:?}"));
    assert!(!alive(&report, &dead), "{report:?}");
}

#[tokio::test]
#[ignore = "requires the pinned PostgreSQL servers and a container runtime"]
async fn a_sweep_that_loses_the_identity_read_to_another_remover_keeps_only_that_warning() {
    let mut made = Made(Vec::new());
    let dead = token();
    let (name, _) = start(&mut made, &dead).await;
    let volumes = volumes_of(&name);
    assert!(
        !volumes.is_empty(),
        "the image's data directory is a volume"
    );
    // Not killed: a running container that never connected is kept inside the
    // grace by every other shard's unconfined sweep, so nobody but the second
    // remover below can take it, or its volumes, before this test does.
    // The other remover finishes between the listing and the identity read:
    // container and volumes, as `docker rm --force --volumes` does.
    let report = swept_losing_the_identity_read(&token(), &dead, async |name| {
        docker(&["rm", "--force", "--volumes", name]);
    })
    .await;
    let kept = kept_why(&report, &name);
    assert_eq!(
        kept.len(),
        1,
        "the lost read is a named warning: {report:?}"
    );
    assert!(
        !removed(&report, &name) && accept_kept(&kept, &name).is_ok(),
        "{report:?}"
    );
    assert!(
        kept[0].contains("could not be read before removal"),
        "{kept:?}"
    );
    confirmed_absent(&name, &volumes)
        .await
        .unwrap_or_else(|why| panic!("{why}: {report:?}"));
}

/// Removes the volumes a test made, whatever it found.
struct MadeVolumes(Vec<String>);

impl Drop for MadeVolumes {
    fn drop(&mut self) {
        for name in &self.0 {
            let _ = Command::new("docker")
                .args(["volume", "rm", "--force", name])
                .output();
        }
    }
}

#[tokio::test]
#[ignore = "requires the pinned PostgreSQL servers and a container runtime"]
async fn a_remover_that_leaves_a_volume_behind_fails_the_absence_check() {
    let mut made = Made(Vec::new());
    let dead = token();
    let (name, _) = start(&mut made, &dead).await;
    let volumes = volumes_of(&name);
    assert!(
        !volumes.is_empty(),
        "the image's data directory is a volume"
    );
    let _volumes = MadeVolumes(volumes.clone());
    // Not killed, for the reason above: only the second remover may take it.
    // That remover takes the container but not its volumes.
    let report = swept_losing_the_identity_read(&token(), &dead, async |name| {
        docker(&["rm", "--force", name]);
    })
    .await;
    // The warning is the same, because the sweep cannot know the volumes; the
    // absence check is what must see the survivor.
    assert!(
        accept_kept(&kept_why(&report, &name), &name).is_ok(),
        "{report:?}"
    );
    let left = confirmed_absent_within(&name, &volumes, Duration::from_millis(300)).await;
    let why = left.expect_err("a volume that survived is not confirmed absent");
    assert!(volumes.iter().all(|v| why.contains(v.as_str())), "{why}");
    assert!(!why.contains(&format!("the container {name}")), "{why}");
}

/// A sweep that saw the container running, whose engine is killed before the
/// sweep classifies it, with `between` run right after the kill. Returns whether
/// the stopped container was then inspected; `false` says another remover had
/// taken it first.
async fn stop_after_a_running_observation(between: impl AsyncFnOnce(&str, &str)) -> bool {
    let mut made = Made(Vec::new());
    let dead = token();
    let (name, _) = start(&mut made, &dead).await;
    // Read while it runs: a remover erases these names.
    let volumes = volumes_of(&name);
    let mut inspected = false;
    let report = swept_with_observation(&token(), &dead, "running", async |id| {
        let running = docker(&["container", "inspect", "--format", "{{json .}}", id]);
        // The keeper probe loses its server after observing a running runtime.
        // Re-reading an exited runtime proves death without a grace period.
        docker(&["kill", id]);
        between(&name, &dead).await;
        let status = unless_removing(try_docker(&[
            "container",
            "inspect",
            "--format",
            "{{.State.Status}}",
            id,
        ]));
        let absent = confirmed_absent_within(&name, &volumes, WHILE_PAUSED);
        let status = unless_removed(status, absent)
            .await
            .unwrap_or_else(|why| panic!("{why}"));
        if let Some(status) = &status {
            assert_eq!(status, "exited");
        }
        inspected = status.is_some();
        running
    })
    .await;
    assert!(!exists(&name), "{report:?}");
    assert!(volumes.iter().all(|v| !volume_exists(v)), "{volumes:?}");
    assert!(removed(&report, &name), "{report:?}");
    assert!(kept_why(&report, &name).is_empty(), "{report:?}");
    inspected
}

#[tokio::test]
#[ignore = "requires the pinned PostgreSQL servers and a container runtime"]
async fn a_container_stopped_after_a_running_observation_is_removed_at_once() {
    stop_after_a_running_observation(async |_, _| ()).await;
}

#[tokio::test]
#[ignore = "requires the pinned PostgreSQL servers and a container runtime"]
async fn a_container_another_sweep_removes_before_its_inspect_passes_as_absent() {
    let inspected = stop_after_a_running_observation(async |name, dead| {
        let report = swept_alone(&token(), dead, Duration::from_secs(300)).await;
        assert!(!exists(name), "the other run's sweep left it: {report:?}");
        // Absence alone does not say who removed it. Only the other sweep's own
        // report of the removal shows that the race this test forces happened.
        assert!(
            removed(&report, name),
            "the other run's sweep did not remove it: {report:?}"
        );
    })
    .await;
    assert!(!inspected, "the container was gone before its inspect");
}

#[tokio::test]
#[ignore = "requires the pinned PostgreSQL servers and a container runtime"]
async fn a_container_from_another_tool_or_without_a_token_is_never_touched() {
    let mut made = Made(Vec::new());
    let (a, b, c, d) = (token(), token(), token(), token());
    // Each sleeps, so the image's server need not start: what is judged is the
    // name and the labels. None is a run's container. The runtime removes each
    // when its sleep ends, so a killed test leaves none for long (#2858).
    let sleeping = |made: &mut Made, name: &str, labels: &[String]| {
        let mut args = vec![
            "run".to_owned(),
            "--detach".into(),
            "--rm".into(),
            "--pull".into(),
            "never".into(),
        ];
        args.extend(["--name".into(), name.to_owned()]);
        for label in labels {
            args.extend(["--label".into(), label.clone()]);
        }
        args.extend(["--entrypoint".into(), "sleep".into(), image(), "600".into()]);
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        docker(&args);
        made.0.push(name.to_owned());
        let auto = docker(&[
            "container",
            "inspect",
            "--format",
            "{{.HostConfig.AutoRemove}}",
            name,
        ]);
        assert_eq!(auto.trim(), "true", "{name} is removed by the runtime");
    };
    // No labels at all: another tool's, even with the name's shape.
    sleeping(&mut made, &format!("pbps-scratch-{a}"), &[]);
    // The scratch label of an earlier version: no token.
    sleeping(
        &mut made,
        &format!("pbps-scratch-{}", &token()[..16]),
        &["pbps.resolver=scratch".to_owned()],
    );
    // A token that is not the name's.
    sleeping(
        &mut made,
        &format!("pbps-scratch-{b}"),
        &[
            "pbps.resolver=scratch".to_owned(),
            format!("pbps.resolver.token={c}"),
        ],
    );
    // Another tool's name carrying the label.
    sleeping(
        &mut made,
        &format!("other-{d}"),
        &[
            "pbps.resolver=scratch".to_owned(),
            format!("pbps.resolver.token={d}"),
        ],
    );
    let report = swept(&token()).await;
    let present = made.0.iter().all(|name| exists(name));
    assert!(present, "all four are still there");
    assert!(
        made.0
            .iter()
            .all(|name| { !removed(&report, name) && kept_why(&report, name).is_empty() })
            && [&a, &b, &c, &d].iter().all(|token| !alive(&report, token)),
        "{report:?}"
    );
}

#[tokio::test]
#[ignore = "requires the pinned PostgreSQL servers and a container runtime"]
async fn a_container_whose_server_cannot_be_read_is_kept_and_named_with_the_command() {
    let mut made = Made(Vec::new());
    let dead = token();
    let name = format!("pbps-scratch-{dead}");
    // Running, a run's by name and labels, and no port published: this run
    // cannot reach a server to ask it anything.
    docker(&[
        "run",
        "--detach",
        "--pull",
        "never",
        "--name",
        &name,
        "--label",
        "pbps.resolver=scratch",
        "--label",
        &format!("pbps.resolver.token={dead}"),
        "--label",
        "pbps.resolver.engine=postgres",
        "--env",
        "POSTGRES_PASSWORD=secret2410",
        "--entrypoint",
        "sleep",
        &image(),
        "600",
    ]);
    made.0.push(name.clone());
    let report = swept(&token()).await;
    let kept = exists(&name);
    assert!(kept, "it is not judged");
    let group = report
        .groups
        .iter()
        .find(|group| group.token == dead)
        .unwrap_or_else(|| panic!("no group for {dead}: {report:?}"));
    assert!(group.removed.is_empty(), "{group:?}");
    assert_eq!(
        group.kept[0].statement,
        format!("docker rm --force --volumes {name}")
    );
    assert!(
        group.kept[0].why.contains("could not be read"),
        "{}",
        group.kept[0].why
    );
}

#[tokio::test]
#[ignore = "requires the pinned PostgreSQL servers and a container runtime"]
async fn recovery_confirms_another_remover_started_between_listing_and_liveness() {
    let mut made = Made(Vec::new());
    let dead = token();
    let (name, _) = start(&mut made, &dead).await;
    let volumes = volumes_of(&name);
    let report = swept_with_observation(&token(), &dead, "removing", async |id| {
        // Make native writable-layer deletion observable, then gate on the
        // daemon's actual removing state rather than a guessed delay.
        docker(&[
            "exec",
            id,
            "sh",
            "-c",
            "mkdir /pbps2513; seq 1 60000 | xargs -n 1000 sh -c 'touch \"$@\"' sh",
        ]);
        let remover = Command::new("docker")
            .args(["rm", "--force", "--volumes", id])
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(15);
        let removing = loop {
            let output = Command::new("docker")
                .args(["container", "inspect", "--format", "{{json .}}", id])
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "the removing observation must precede absence: {output:?}"
            );
            let text = String::from_utf8(output.stdout).unwrap();
            let observed: serde_json::Value = serde_json::from_str(&text).unwrap();
            if observed["State"]["Status"] == "removing" {
                break text;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the other remover never started"
            );
            tokio::time::sleep(Duration::from_millis(1)).await;
        };
        // Retain the native observation across the scheduling boundary, but
        // establish absence before classifying it. Deleting the writable layer
        // may outlast recovery's bounded confirmation (DEC-2513.1); the positive
        // witness must not assume the daemon finishes within that product bound.
        let output = remover.wait_with_output().unwrap();
        assert!(output.status.success(), "{output:?}");
        assert!(
            !exists(id),
            "the fixture's remover must finish before classification"
        );
        assert!(
            volumes.iter().all(|v| !volume_exists(v)),
            "the fixture's volumes must be absent before classification"
        );
        removing
    })
    .await;
    assert!(!exists(&name), "{report:?}");
    assert!(volumes.iter().all(|v| !volume_exists(v)), "{volumes:?}");
    assert!(removed(&report, &name), "{report:?}");
    assert!(kept_why(&report, &name).is_empty(), "{report:?}");
    assert!(report.render().unwrap().contains("confirmed removal of"));
}

/// Whether this runtime reports a container as `stopping` while something
/// stops it. Podman does, for the whole stop timeout (measured on 5.7.0:
/// 100ms for a PostgreSQL server, 2.1s under `--stop-timeout 2`, 10.1s for a
/// PID 1 that ignores SIGTERM); Docker's `rm --force` kills at once and has no
/// such status, so there is nothing to observe there. The decisions made about
/// the status are pinned without a runtime in `container::recovery`.
fn reports_stopping() -> bool {
    docker(&["--version"])
        .to_ascii_lowercase()
        .contains("podman")
}

/// A run's container whose server ignores SIGTERM (`sleep` is PID 1), so that
/// once something stops it the runtime reports it `stopping` for
/// `stop_timeout` seconds, and then kills it.
fn slow_to_stop(made: &mut Made, token: &str, stop_timeout: u32) -> String {
    let name = format!("pbps-scratch-{token}");
    docker(&[
        "run",
        "--detach",
        "--pull",
        "never",
        "--name",
        &name,
        "--stop-timeout",
        &stop_timeout.to_string(),
        "--label",
        "pbps.resolver=scratch",
        "--label",
        &format!("pbps.resolver.token={token}"),
        "--label",
        "pbps.resolver.engine=postgres",
        "--env",
        "POSTGRES_PASSWORD=secret2674",
        "--entrypoint",
        "sleep",
        &image(),
        "600",
    ]);
    made.0.push(name.clone());
    name
}

/// Another remover starts on `id`, and this returns it with the runtime's own
/// report of the container once that report says `stopping`: the remover has
/// begun and has not finished.
async fn begin_removal(id: &str) -> (std::process::Child, String) {
    let mut remover = Command::new("docker")
        .args(["rm", "--force", "--volumes", id])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(15);
    let failure = loop {
        let output = Command::new("docker")
            .args(["container", "inspect", "--format", "{{json .}}", id])
            .output()
            .unwrap();
        if !output.status.success() {
            break format!("the stopping observation must precede absence: {output:?}");
        }
        let text = String::from_utf8(output.stdout).unwrap();
        let observed: serde_json::Value = serde_json::from_str(&text).unwrap();
        if observed["State"]["Status"] == "stopping" {
            return (remover, text);
        }
        if std::time::Instant::now() >= deadline {
            break format!("the runtime never reported the stop: {observed}");
        }
        tokio::time::sleep(Duration::from_millis(1)).await;
    };
    // The remover is reaped before the test fails, not left running.
    let _ = remover.kill();
    let _ = remover.wait();
    panic!("{failure}");
}

/// What a sweep that began inside another remover's stop must leave: the
/// container and its volumes gone, by that remover, and confirmed, not kept.
fn assert_confirmed_after_the_other_remover(
    report: &super::super::recovery::Report,
    name: &str,
    volumes: &[String],
    remover: std::process::Child,
) {
    let output = remover.wait_with_output().unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(!exists(name), "{report:?}");
    assert!(volumes.iter().all(|v| !volume_exists(v)), "{volumes:?}");
    assert!(removed(report, name), "{report:?}");
    assert!(kept_why(report, name).is_empty(), "{report:?}");
    assert!(report.render().unwrap().contains("confirmed removal of"));
}

#[tokio::test]
#[ignore = "requires the pinned PostgreSQL servers and a container runtime"]
async fn recovery_waits_for_a_stop_the_runtime_is_still_finishing() {
    if !reports_stopping() {
        eprintln!("skipped: this runtime has no stopping status to observe");
        return;
    }
    let mut made = Made(Vec::new());
    let dead = token();
    let name = slow_to_stop(&mut made, &dead, 3);
    let volumes = volumes_of(&name);
    assert!(!volumes.is_empty(), "the pinned image has a data volume");
    let remover = std::cell::RefCell::new(None);
    // The sweep reads the container in the middle of another remover's stop,
    // which the runtime holds for three seconds: it must wait for the stop to
    // end rather than keep the container as one that "is stopping".
    let report = swept_with_observation(&token(), &dead, "stopping", async |id| {
        let (child, stopping) = begin_removal(id).await;
        *remover.borrow_mut() = Some(child);
        stopping
    })
    .await;
    let remover = remover.take().expect("the other remover began");
    assert_confirmed_after_the_other_remover(&report, &name, &volumes, remover);
}

#[tokio::test]
#[ignore = "requires the pinned PostgreSQL servers and a container runtime"]
async fn a_container_stopping_after_a_running_observation_is_removed_once_the_stop_ends() {
    if !reports_stopping() {
        eprintln!("skipped: this runtime has no stopping status to observe");
        return;
    }
    let mut made = Made(Vec::new());
    let dead = token();
    let name = slow_to_stop(&mut made, &dead, 3);
    let volumes = volumes_of(&name);
    let remover = std::cell::RefCell::new(None);
    // The keeper probe finds no server (nothing is published) after a running
    // observation, and the re-read finds another remover's stop under way.
    let report = swept_with_observation(&token(), &dead, "running", async |id| {
        let running = docker(&["container", "inspect", "--format", "{{json .}}", id]);
        let (child, _) = begin_removal(id).await;
        *remover.borrow_mut() = Some(child);
        running
    })
    .await;
    let remover = remover.take().expect("the other remover began");
    assert_confirmed_after_the_other_remover(&report, &name, &volumes, remover);
}

#[tokio::test]
#[ignore = "requires the pinned PostgreSQL servers and a container runtime"]
async fn recovery_keeps_a_container_whose_stop_does_not_end_within_the_wait() {
    if !reports_stopping() {
        eprintln!("skipped: this runtime has no stopping status to observe");
        return;
    }
    let mut made = Made(Vec::new());
    let dead = token();
    // The runtime holds it for a minute; the sweep waits for one second.
    let name = slow_to_stop(&mut made, &dead, 60);
    let remover = std::cell::RefCell::new(None);
    let report = swept_with_observation_within(
        &token(),
        &dead,
        "stopping",
        Duration::from_secs(1),
        async |id| {
            let (child, stopping) = begin_removal(id).await;
            *remover.borrow_mut() = Some(child);
            stopping
        },
    )
    .await;
    let still_there = exists(&name);
    // Let the other remover finish now: this test does not wait out its minute.
    let _ = Command::new("docker").args(["kill", &name]).output();
    let output = remover
        .take()
        .expect("the other remover began")
        .wait_with_output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(still_there, "{report:?}");
    assert!(!removed(&report, &name), "{report:?}");
    let group = report
        .groups
        .iter()
        .find(|group| group.token == dead)
        .unwrap_or_else(|| panic!("no group for {dead}: {report:?}"));
    assert!(group.removed.is_empty(), "{group:?}");
    assert_eq!(
        group.kept[0].statement,
        format!("docker rm --force --volumes {name}")
    );
    assert_eq!(
        group.kept[0].why, "its stop did not finish within 1000ms",
        "a stop that does not end is reported with what was waited for"
    );
}

#[tokio::test]
#[ignore = "requires the pinned PostgreSQL servers and a container runtime"]
async fn recovery_keeps_unconfirmed_volumes_named_after_the_container_is_gone() {
    // Drop the containers before this last-resort anonymous-volume cleanup.
    struct Volume(Option<String>);
    impl Drop for Volume {
        fn drop(&mut self) {
            if let Some(name) = &self.0 {
                let _ = Command::new("docker").args(["volume", "rm", name]).output();
            }
        }
    }
    let mut cleanup = Volume(None);
    let mut made = Made(Vec::new());
    let dead = token();
    let (name, connection) = start(&mut made, &dead).await;
    let volumes = volumes_of(&name);
    let volume = volumes.first().expect("the pinned image has a data volume");
    cleanup.0 = Some(volume.clone());
    let holder = format!("pbps2513-volume-holder-{}", token());
    docker(&[
        "run",
        "--detach",
        "--pull",
        "never",
        "--name",
        &holder,
        "--mount",
        &format!("type=volume,src={volume},dst=/held"),
        "--entrypoint",
        "sleep",
        &image(),
        "600",
    ]);
    made.0.push(holder);
    drop(
        Keeper::open(owned(Driver::Postgres), &connection, &dead)
            .await
            .unwrap(),
    );
    let report = swept_alone(&token(), &dead, GRACE).await;
    assert!(!exists(&name), "{report:?}");
    assert!(
        volume_exists(volume),
        "the other owned container still holds it"
    );
    assert!(
        !removed(&report, &name),
        "container absence alone is not recovery: {report:?}"
    );
    assert!(
        kept_why(&report, &name)
            .iter()
            .any(|why| why.contains(volume)),
        "{report:?}"
    );
}
