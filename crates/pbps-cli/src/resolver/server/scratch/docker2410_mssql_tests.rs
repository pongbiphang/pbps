//! Crash recovery of a Docker scratch on SQL Server (#2410, DEC-2410.3): the
//! run's session is its `##pbps_<token>` marker table, and the server keeps a
//! persistent mark that the session once connected. The container is made by
//! hand with the names and labels a run gives it.

use super::super::container::{Keeper, seen, swept, swept_alone};
use super::super::recovery::{self, Report};
use super::super::removal_race2807_tests::{
    accept_kept, confirmed_absent, confirmed_absent_within,
};
use super::*;
use crate::resolver::server::engine::{self, container::owned};
use pbps_db::resolver::Kept;
use std::process::Command;
use std::time::Duration;

/// Runs `docker`: its standard output, or what it answered when it failed.
fn try_docker(args: &[&str]) -> Result<String, String> {
    let output = Command::new("docker")
        .args(args)
        .output()
        .expect("docker runs");
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
    } else {
        Err(format!("docker {args:?}: {output:?}"))
    }
}

fn docker(args: &[&str]) -> String {
    try_docker(args).unwrap_or_else(|why| panic!("{why}"))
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
    let format = "{{range .Mounts}}{{.Name}} {{end}}";
    docker(&["container", "inspect", "--format", format, name])
        .split_whitespace()
        .map(str::to_owned)
        .collect()
}

struct Made(String);

impl Drop for Made {
    fn drop(&mut self) {
        let _ = Command::new("docker")
            .args(["rm", "--force", "--volumes", &self.0])
            .output();
    }
}

/// Starts a SQL Server container the way a run does: named for its token,
/// labelled with it and its engine, the password in its environment, one
/// loopback port published. Returns its guard, its token and a connection.
async fn start() -> (Made, String, String, String) {
    let image = server("PBPS_TEST_RESOLVER_MSSQL_IMAGE");
    let token = format!("{:032x}", rand::random::<u128>());
    let name = format!("pbps-scratch-{token}");
    let password = sql::password(&format!("{:032x}", rand::random::<u128>()));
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
        "pbps.resolver.engine=mssql",
        "--env",
        "ACCEPT_EULA=Y",
        "--env",
        &format!("MSSQL_SA_PASSWORD={password}"),
        "--publish",
        "127.0.0.1::1433",
        &image,
    ]);
    let made = Made(name.clone());
    let port = docker(&["port", &name, "1433/tcp"]);
    let port = port.strip_prefix("127.0.0.1:").unwrap().to_owned();
    let connection = format!(
        "Server=127.0.0.1,{port};Database=master;User Id=sa;Password={password};TrustServerCertificate=true"
    );
    let mut ready = false;
    for _ in 0..180 {
        if let Ok(mut conn) = Conn::connect(Driver::Mssql, &connection).await
            && conn.query("SELECT 1 AS ok;").await.is_ok()
        {
            ready = true;
            break;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    assert!(ready, "the container never accepted a connection");
    (made, name, token, connection)
}

// A ready server can still close a later TLS handshake (#2767). Match only
// the two observed EOF diagnostics; keep the typed last error and #2689's bound.
async fn retry_tls_eof<T, E: std::fmt::Display, F: std::future::Future<Output = Result<T, E>>>(
    mut attempt: impl FnMut() -> F,
) -> Result<T, E> {
    let mut result = attempt().await;
    for _ in 0..2 {
        let Err(error) = &result else {
            break;
        };
        let why = error.to_string();
        if !why.contains("tls handshake eof")
            && !why.contains("peer closed connection without sending TLS close_notify")
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        result = attempt().await;
    }
    result
}

// Readiness cannot prevent a later TLS handshake from failing. The production
// sweep correctly keeps an unreadable server (DEC-2410.3); this test gets at
// most three cleanup observations, retaining the last diagnostic (#2689).
async fn retry_unreadable_cleanup<F: std::future::Future<Output = Report>>(
    name: &str,
    mut sweep: impl FnMut() -> F,
) -> Report {
    let mut report = sweep().await;
    for _ in 0..2 {
        let unreadable = report.groups.iter().any(|group| {
            group.kept.iter().any(|kept| {
                kept.resource.names == [name]
                    && kept.why.starts_with("its server could not be read: ")
            })
        });
        if !unreadable {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        report = sweep().await;
    }
    report
}

/// Waits for the run's marker to go with its dropped session, then reads what
/// the server still shows of the keeper: `(marker gone, (alive, ever))`.
async fn after_the_keeper(
    connection: &str,
    own: &str,
    token: &str,
) -> Result<(bool, Option<(bool, bool)>), String> {
    // The marker goes with the session; the persistent mark stays.
    let mut gone = false;
    for _ in 0..100 {
        let mut conn = retry_tls_eof(|| Conn::connect(Driver::Mssql, connection))
            .await
            .map_err(|e| e.to_string())?;
        let rows = conn
            .query(&format!(
                "SELECT OBJECT_ID(N'tempdb..##pbps_{token}') AS marker;"
            ))
            .await
            .map_err(|e| e.to_string())?;
        if rows[0].try_get::<i32>("marker").unwrap().is_none() {
            gone = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    // Gone, and the mark that it was there stays: that, not the age, is what
    // makes the container the dead run's however young it is.
    let seen = retry_tls_eof(|| seen(owned(Driver::Mssql), connection, own, token)).await?;
    Ok((gone, seen))
}

// A container without its keeper, or one that has exited, is a dead run's, so
// any other process's sweep on this Docker host may remove it before the next
// read of its server or its runtime state, and no retry brings it back (#3087,
// #3139, #2807). Only the runtime's own answer that it is absent excuses a
// failed read.
async fn unless_removed<T>(
    read: Result<T, String>,
    absent: impl std::future::Future<Output = Result<(), String>>,
) -> Result<Option<T>, String> {
    match read {
        Ok(read) => Ok(Some(read)),
        Err(why) => match absent.await {
            Ok(()) => Ok(None),
            Err(left) => Err(format!("{why}; {left}")),
        },
    }
}

/// A run's whole keeper lifetime in a container of its own, with `between`
/// run once the keeper is dropped. Returns whether the server was then read;
/// `false` says another remover had taken the container first.
async fn drop_the_keeper(between: impl AsyncFnOnce(&str, &str)) -> bool {
    let (made, name, token, connection) = start().await;
    let token_of_run = format!("{:032x}", rand::random::<u128>());
    let keeper = retry_tls_eof(|| Keeper::open(owned(Driver::Mssql), &connection, &token))
        .await
        .unwrap();
    // While the session is there, and the server has the mark of it.
    let held = retry_tls_eof(|| seen(owned(Driver::Mssql), &connection, &token_of_run, &token))
        .await
        .unwrap();
    let live = swept(&token_of_run).await;
    let kept = exists(&name);
    // Read while the keeper protects them: a remover erases these names.
    let volumes = volumes_of(&name);
    drop(keeper);
    between(&name, &token).await;
    let read = after_the_keeper(&connection, &token_of_run, &token).await;
    let server = unless_removed(read, confirmed_absent(&name, &volumes))
        .await
        .unwrap_or_else(|why| panic!("{why}"));
    let dead = retry_unreadable_cleanup(&name, || swept(&token_of_run)).await;
    let removed = !exists(&name);
    drop(made);
    // Other runs on the daemon are in the same reports: only this container
    // is asked about.
    let named = |report: &crate::resolver::server::scratch::recovery::Report| {
        report.groups.iter().any(|g| {
            g.removed.iter().any(|r| r.names == [name.clone()])
                || g.kept.iter().any(|k| k.resource.names == [name.clone()])
        })
    };
    assert!(
        kept && live.live.contains(&token) && !named(&live),
        "{live:?}"
    );
    assert_eq!(held, Some((true, true)));
    if let Some((gone, after)) = server {
        assert!(gone, "the server forgot the session");
        assert_eq!(after, Some((false, true)));
    }
    // Another run's sweep may have removed it first (#2807): it is gone, and
    // this sweep kept it for no reason but losing the read to that remover.
    assert!(removed, "{dead:?}");
    let kept: Vec<String> = dead
        .groups
        .iter()
        .flat_map(|g| &g.kept)
        .filter(|k| k.resource.names == [name.clone()])
        .map(|k| k.why.clone())
        .collect();
    accept_kept(&kept, &name).unwrap_or_else(|why| panic!("{why}: {dead:?}"));
    server.is_some()
}

#[tokio::test]
#[ignore = "needs the owned SQL Server resolver fixtures and a container runtime"]
async fn a_sql_server_container_is_alive_while_its_keeper_is_and_removed_at_once_when_it_is_gone() {
    drop_the_keeper(async |_, _| ()).await;
}

#[tokio::test]
#[ignore = "needs the owned SQL Server resolver fixtures and a container runtime"]
async fn a_sql_server_container_another_sweep_removes_before_the_next_read_passes_as_absent() {
    let read = drop_the_keeper(async |name, token| {
        let other = format!("{:032x}", rand::random::<u128>());
        // The session ends a moment after its drop; until then it is alive.
        for _ in 0..100 {
            swept_alone(&other, token, Duration::from_secs(300)).await;
            if !exists(name) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("the other run's sweep never removed {name}");
    })
    .await;
    assert!(!read, "the server was gone before the first read");
}

// Docker answers `removing` while it deletes a container: another remover is at
// work, which says nothing until the runtime confirms the container absent.
fn unless_removing(status: Result<String, String>) -> Result<String, String> {
    match status {
        Ok(status) if status == "removing" => Err(format!("the container is {status}")),
        other => other,
    }
}

// A paused sweep gives its keeper probe fifteen seconds (`PROBE`), then goes
// on by itself and removes the exited container. Absence is asked for within
// less, so that sweep can never be the remover which excuses the inspect.
const WHILE_PAUSED: Duration = Duration::from_secs(10);

/// A sweep that saw the container running, whose engine is killed before the
/// sweep's live read, with `between` run right after the kill. Returns whether
/// the stopped container was then inspected; `false` says another remover had
/// taken it first.
async fn stop_after_a_running_observation(between: impl AsyncFnOnce(&str, &str)) -> bool {
    let (made, name, token, connection) = start().await;
    let keeper = retry_tls_eof(|| Keeper::open(owned(Driver::Mssql), &connection, &token))
        .await
        .unwrap();
    // Read while the keeper protects them: a remover erases these names.
    let volumes = volumes_of(&name);
    let own = format!("{:032x}", rand::random::<u128>());
    let (paused, go) = engine::pause_between_reads(&token);
    let (report, inspected) = tokio::join!(swept(&own), async {
        // The real SQL probe has connected and read the persistent mark.
        // Killing its engine now reproduces the I/O race before the live read.
        tokio::time::timeout(Duration::from_secs(30), paused)
            .await
            .expect("the keeper probe reached its live read")
            .unwrap();
        docker(&["kill", &name]);
        between(&name, &token).await;
        let status = unless_removing(try_docker(&[
            "container",
            "inspect",
            "--format",
            "{{.State.Status}}",
            &name,
        ]));
        let absent = confirmed_absent_within(&name, &volumes, WHILE_PAUSED);
        let status = unless_removed(status, absent)
            .await
            .unwrap_or_else(|why| panic!("{why}"));
        if let Some(status) = &status {
            assert_eq!(status, "exited");
        }
        go.send(()).unwrap();
        status.is_some()
    });
    // Asked before `made` goes: its drop would remove the container itself.
    confirmed_absent(&name, &volumes)
        .await
        .unwrap_or_else(|why| panic!("{why}: {report:?}"));
    drop(keeper);
    drop(made);
    let group = report.groups.iter().find(|group| group.token == token);
    let group = group.unwrap_or_else(|| panic!("no group for {token}: {report:?}"));
    let kept: Vec<String> = group.kept.iter().map(|k| k.why.clone()).collect();
    accept_kept(&kept, &name).unwrap_or_else(|why| panic!("{why}: {report:?}"));
    // This sweep's removal, or that warning (#2807): never silence about it.
    assert!(
        !kept.is_empty() || group.removed.iter().any(|r| r.names == [name.clone()]),
        "{report:?}"
    );
    inspected
}

#[tokio::test]
#[ignore = "needs the owned SQL Server resolver fixtures and a container runtime"]
async fn a_sql_server_container_stopped_after_a_running_observation_is_removed_at_once() {
    stop_after_a_running_observation(async |_, _| ()).await;
}

#[tokio::test]
#[ignore = "needs the owned SQL Server resolver fixtures and a container runtime"]
async fn a_sql_server_container_another_sweep_removes_before_its_inspect_passes_as_absent() {
    let inspected = stop_after_a_running_observation(async |name, token| {
        let other = format!("{:032x}", rand::random::<u128>());
        let report = swept_alone(&other, token, Duration::from_secs(300)).await;
        assert!(!exists(name), "the other run's sweep left it: {report:?}");
        // Absence alone does not say who removed it: the paused sweep times its
        // probe out and could do so itself. Only the other sweep's own report of
        // the removal makes this the race the test is about.
        assert!(
            report
                .groups
                .iter()
                .any(|g| g.removed.iter().any(|r| r.names == [name.to_owned()])),
            "the other run's sweep did not remove it: {report:?}"
        );
    })
    .await;
    assert!(!inspected, "the container was gone before its inspect");
}

#[tokio::test]
#[ignore = "needs the owned SQL Server resolver fixtures and a container runtime"]
async fn a_sql_server_keeper_that_connects_between_the_two_reads_is_alive_and_not_yet_kept() {
    let (_made, _, run, connection) = start().await;
    let (between, go) = engine::pause_between_reads(&run);
    let reader = format!("{:032x}", rand::random::<u128>());
    let (seen, keeper) = tokio::join!(
        engine::keeper_seen(owned(Driver::Mssql), &connection, &reader, &run),
        async {
            between.await.unwrap();
            let keeper = retry_tls_eof(|| Keeper::open(owned(Driver::Mssql), &connection, &run))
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

mod cleanup_retry_tests {
    use super::*;

    const NAME: &str = "pbps-scratch-0123456789abcdef0123456789abcdef";
    const EOF: &str = "its server could not be read: tls handshake eof";

    fn kept(name: &str, why: &str) -> Report {
        Report {
            groups: vec![recovery::Group {
                token: "owner".into(),
                kept: vec![recovery::Kept {
                    resource: recovery::Resource::one("docker container", name),
                    why: why.into(),
                    statement: format!("docker rm --force --volumes {name}"),
                }],
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    fn removed() -> Report {
        Report {
            groups: vec![recovery::Group {
                token: "owner".into(),
                removed: vec![recovery::Resource::one("docker container", NAME)],
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn a_transient_server_read_failure_is_retried_until_removal_is_observed() {
        let mut reports = [kept(NAME, EOF), removed()].into_iter();
        let report = retry_unreadable_cleanup(NAME, || {
            std::future::ready(reports.next().expect("only the failed read is retried"))
        })
        .await;
        assert_eq!(report, removed());
        assert!(reports.next().is_none());
    }

    #[tokio::test]
    async fn an_unreadable_server_is_kept_after_three_attempts_with_the_last_diagnostic() {
        let mut attempts = 0;
        let report = retry_unreadable_cleanup(NAME, || {
            attempts += 1;
            std::future::ready(kept(
                NAME,
                &format!("its server could not be read: failure {attempts}"),
            ))
        })
        .await;
        assert_eq!(attempts, 3);
        assert_eq!(
            report,
            kept(NAME, "its server could not be read: failure 3")
        );
    }

    #[tokio::test]
    async fn a_live_keeper_ends_retries_without_removing_its_container() {
        let live = || Report {
            live: vec!["owner".into()],
            ..Default::default()
        };
        let mut reports = [kept(NAME, EOF), live()].into_iter();
        let report = retry_unreadable_cleanup(NAME, || {
            std::future::ready(reports.next().expect("a live keeper ends retries"))
        })
        .await;
        assert_eq!(report, live());
        assert!(reports.next().is_none());
    }

    #[tokio::test]
    async fn other_failures_and_other_containers_are_not_retried() {
        for (name, why) in [
            (NAME, "its volumes could not be read"),
            (NAME, "its server was not read"),
            ("another-container", EOF),
        ] {
            let mut attempts = 0;
            let report = retry_unreadable_cleanup(NAME, || {
                attempts += 1;
                std::future::ready(kept(name, why))
            })
            .await;
            assert_eq!(attempts, 1, "{name}: {why}");
            assert_eq!(report, kept(name, why));
        }
    }

    #[tokio::test]
    async fn an_unreadable_listing_is_not_retried() {
        let mut attempts = 0;
        let report = retry_unreadable_cleanup(NAME, || {
            attempts += 1;
            std::future::ready(Report {
                unread: Some("the daemon could not be read".into()),
                ..Default::default()
            })
        })
        .await;
        assert_eq!(attempts, 1);
        assert_eq!(
            report.unread.as_deref(),
            Some("the daemon could not be read")
        );
    }
}

mod removed_read_tests {
    use super::*;

    const REFUSED: &str = "connection refused";

    #[tokio::test]
    async fn a_failed_read_of_an_absent_container_observes_nothing() {
        let read = unless_removed::<()>(Err(REFUSED.into()), std::future::ready(Ok(()))).await;
        assert_eq!(read, Ok(None));
    }

    #[tokio::test]
    async fn a_failed_read_of_a_container_that_stays_is_still_an_error() {
        let left = std::future::ready(Err("still there".to_owned()));
        let read = unless_removed::<()>(Err(REFUSED.into()), left).await;
        assert_eq!(read, Err(format!("{REFUSED}; still there")));
    }

    #[tokio::test]
    async fn an_answered_read_is_kept_without_asking_for_absence() {
        let unasked = async { panic!("an answered read asks nothing of the runtime") };
        assert_eq!(unless_removed(Ok(false), unasked).await, Ok(Some(false)));
    }

    #[tokio::test]
    async fn a_container_being_removed_counts_only_once_it_is_absent() {
        let removing = || unless_removing(Ok("removing".into()));
        let absent = unless_removed(removing(), std::future::ready(Ok(()))).await;
        assert_eq!(absent, Ok(None));
        let left = std::future::ready(Err("still there".to_owned()));
        let stays = unless_removed(removing(), left).await;
        assert_eq!(
            stays,
            Err("the container is removing; still there".to_owned())
        );
    }

    #[test]
    fn every_other_answer_of_the_inspect_stands_as_it_is() {
        for answer in [
            Ok("exited".to_owned()),
            Ok("running".to_owned()),
            Ok("dead".to_owned()),
            Err(REFUSED.to_owned()),
        ] {
            assert_eq!(unless_removing(answer.clone()), answer);
        }
    }
}

mod connection_retry_tests {
    use super::*;

    const EOF: &str = "tls handshake eof";
    const CLOSE_NOTIFY: &str = "peer closed connection without sending TLS close_notify";

    #[tokio::test]
    async fn a_tls_eof_is_retried_for_keeper_observations() {
        for why in [EOF, CLOSE_NOTIFY] {
            let mut reads = [Err(why.to_owned()), Ok(Some((true, true)))].into_iter();
            let observed = retry_tls_eof(|| {
                std::future::ready(reads.next().expect("a successful read ends retries"))
            })
            .await;
            assert_eq!(observed, Ok(Some((true, true))));
            assert!(reads.next().is_none());
        }
    }

    #[tokio::test]
    async fn a_tls_eof_is_retried_for_marker_connections() {
        for why in [EOF, CLOSE_NOTIFY] {
            let mut connections = [Err(std::io::Error::other(why)), Ok("connected")].into_iter();
            let connected = retry_tls_eof(|| {
                std::future::ready(
                    connections
                        .next()
                        .expect("a successful connection ends retries"),
                )
            })
            .await;
            assert_eq!(connected.unwrap(), "connected");
            assert!(connections.next().is_none());
        }
    }

    #[tokio::test]
    async fn a_tls_eof_is_retried_when_opening_a_keeper() {
        let mut opens = [Err(ProduceError::Acquire(CLOSE_NOTIFY.into())), Ok(())].into_iter();
        retry_tls_eof(|| {
            std::future::ready(opens.next().expect("only the failed open is retried"))
        })
        .await
        .unwrap();
        assert!(opens.next().is_none());
    }

    #[tokio::test]
    async fn other_errors_stop_without_retrying() {
        for why in [
            "login failed",
            "connection refused",
            "unexpected EOF",
            "tls handshake failed: invalid certificate",
            "the server did not answer in time",
        ] {
            let mut attempts = 0;
            let error = retry_tls_eof(|| {
                attempts += 1;
                std::future::ready(Err::<(), _>(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    why,
                )))
            })
            .await
            .unwrap_err();
            assert_eq!(attempts, 1, "{why}");
            assert_eq!(error.kind(), std::io::ErrorKind::PermissionDenied);
            assert_eq!(error.to_string(), why);
        }
    }

    #[tokio::test]
    async fn persistent_tls_eof_stops_after_three_attempts_with_the_last_error() {
        let mut attempts = 0;
        let error = retry_tls_eof(|| {
            attempts += 1;
            std::future::ready(Err::<(), _>(format!("{EOF}: attempt {attempts}")))
        })
        .await
        .unwrap_err();
        assert_eq!(attempts, 3);
        assert_eq!(error, "tls handshake eof: attempt 3");
    }

    #[tokio::test]
    async fn a_different_error_after_eof_stops_retrying() {
        let mut errors = [EOF, "login failed"].into_iter();
        let error = retry_tls_eof(|| {
            std::future::ready(Err::<(), _>(
                errors.next().expect("a different error ends retries"),
            ))
        })
        .await
        .unwrap_err();
        assert_eq!(error, "login failed");
        assert!(errors.next().is_none());
    }

    #[tokio::test]
    async fn an_absent_keeper_is_not_a_read_error() {
        let mut attempts = 0;
        let observed = retry_tls_eof(|| {
            attempts += 1;
            std::future::ready(Ok::<Option<(bool, bool)>, String>(None))
        })
        .await;
        assert_eq!(observed, Ok(None));
        assert_eq!(attempts, 1);
    }
}
