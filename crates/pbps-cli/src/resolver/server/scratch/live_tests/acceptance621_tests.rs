//! Real reported-library differences and backend replacement (ADR-0016 14/23).

/// A library only the private target holds, under a name no stock image has.
const PROVIDER_LIBRARY: &str = "pbps3437_provider";
use super::*;
use pbps_db::resolver::environment::{FactStatus, Verdict};
use pbps_pg::resolver::session::{Reset, RestoreError, SessionState, reset_and_restore};
use std::process::Command;

struct LibraryTarget {
    id: Option<String>,
    connection: String,
}

impl LibraryTarget {
    async fn start(image: &str, setting: &str, library: &str) -> Self {
        // local_preload_libraries searches only the plugins subdirectory.
        // Install a real shipped module there in this private target container;
        // an empty list or an unloaded spelling would not exercise the guard.
        let install = r#"mkdir -p "/usr/lib/postgresql/$PG_MAJOR/lib/plugins"
ln -s ../auto_explain.so "/usr/lib/postgresql/$PG_MAJOR/lib/plugins/auto_explain.so"
ln -s auto_explain.so "/usr/lib/postgresql/$PG_MAJOR/lib/pbps3437_provider.so"
exec /usr/local/bin/docker-entrypoint.sh postgres -c "$1""#;
        let name = format!("pbps-2487-libraries-{:032x}", rand::random::<u128>());
        let started = Command::new("docker")
            .args([
                "run",
                "-d",
                "--name",
                &name,
                "--label",
                "pbps.test.issue=2487",
                "-e",
                "POSTGRES_PASSWORD=Pbps!Test12345",
                "-e",
                "POSTGRES_DB=pbps_test",
                "-p",
                "127.0.0.1::5432",
                "--entrypoint",
                "/bin/sh",
                image,
                "-ec",
                install,
                "library-target",
                &format!("{setting}={library}"),
            ])
            .output()
            .expect("Docker starts the private target");
        assert!(started.status.success(), "docker run: {started:?}");
        let id = String::from_utf8(started.stdout).unwrap().trim().to_owned();
        assert_eq!(id.len(), 64, "Docker returned a container id");
        let mut owned = Self {
            id: Some(id),
            connection: String::new(),
        };
        let endpoint = Command::new("docker")
            .args(["port", owned.id.as_ref().unwrap(), "5432/tcp"])
            .output()
            .unwrap();
        assert!(endpoint.status.success(), "docker port: {endpoint:?}");
        let endpoint = String::from_utf8(endpoint.stdout).unwrap();
        let port: u16 = endpoint
            .trim()
            .strip_prefix("127.0.0.1:")
            .expect("the test publishes only loopback")
            .parse()
            .unwrap();
        owned.connection = format!(
            "host=127.0.0.1 port={port} user=postgres password=Pbps!Test12345 dbname=pbps_test sslmode=disable"
        );
        for _ in 0..120 {
            if let Ok(mut conn) = Conn::connect(Driver::Postgres, &owned.connection).await {
                let value = conn
                    .query(&format!("SELECT current_setting('{setting}') AS library"))
                    .await
                    .unwrap();
                assert_eq!(
                    value[0].try_get::<&str>("library").unwrap(),
                    Some(library),
                    "the setting was loaded by the real server"
                );
                return owned;
            }
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        }
        let logs = Command::new("docker")
            .args(["logs", owned.id.as_ref().unwrap()])
            .output()
            .unwrap();
        panic!("private library target did not become ready: {logs:?}");
    }

    fn fixture(&self) -> Fixture {
        Fixture {
            server: self.connection.clone(),
            token: format!("{:016x}", rand::random::<u64>()),
            databases: Vec::new(),
            roles: Vec::new(),
        }
    }

    fn remove(mut self) {
        let removed = Command::new("docker")
            .args(["rm", "-fv", self.id.as_ref().unwrap()])
            .output()
            .unwrap();
        assert!(
            removed.status.success(),
            "private target cleanup: {removed:?}"
        );
        self.id = None;
    }
}

impl Drop for LibraryTarget {
    fn drop(&mut self) {
        if let Some(id) = &self.id {
            // Panic cleanup addresses the recorded id, never a reused name.
            let _ = Command::new("docker").args(["rm", "-fv", id]).output();
        }
    }
}

/// The evidence says which settings were left out of the comparison.
fn assert_preload_named(plan: &ResolvedPlan) {
    let limitations = &plan.evidence.qualification().limitations;
    assert!(
        limitations.iter().any(|(name, text)| {
            name.raw() == "not-compared:preload" && text.raw().contains("shared_preload_libraries")
        }),
        "{limitations:?}"
    );
}

#[tokio::test]
#[ignore = "requires the pinned PostgreSQL servers and Docker images"]
async fn resolver_accepts_a_scratch_without_the_targets_preloaded_libraries() {
    for &(server, image_var) in DOCKER_PAIRS {
        let image = setting(image_var);
        let key = ProjectKey::new(true);
        let inputs = Inputs::overload();
        for library in [
            "shared_preload_libraries",
            "session_preload_libraries",
            "local_preload_libraries",
        ] {
            let owned = LibraryTarget::start(&image, library, "auto_explain").await;
            let mut target = owned.fixture();
            let target_db = target.target().await;
            let mut scratch = Fixture::new(server);
            let (login, scratch_db) = scratch.confined().await;
            let before = scratch.inventory().await;
            let native = produce(
                &scratch.as_login(&scratch_db, &login),
                &target.on(&target_db),
                &inputs,
                &key,
            )
            .await;
            let after = scratch.inventory().await;
            let empty = scratch.foreign_objects(&scratch_db).await;
            let containers = scratch_containers();
            let docker = produce_in_docker(
                &image,
                pbps_config::resolver::PullPolicy::Never,
                &target.on(&target_db),
                None,
                &inputs,
                &key,
                None,
                pbps_model::resolver::OutsideWrites::Refused,
            )
            .await;
            let containers_after = scratch_containers();
            scratch.drop().await;
            target.drop().await;
            owned.remove();
            let native =
                native.unwrap_or_else(|error| panic!("{server}/{library}/server: {error}"));
            assert_answers_the_overload(&native);
            assert_preload_named(&native);
            let docker =
                docker.unwrap_or_else(|error| panic!("{server}/{library}/docker: {error}"));
            assert_answers_the_overload_from(
                &docker,
                pbps_model::resolver::ScratchSource::Docker {
                    image: image.clone().into(),
                },
            );
            assert_preload_named(&docker);
            assert_eq!(before, after, "the run left no run-owned names");
            assert_eq!(empty.1, 0, "the run left no supplied objects: {empty:?}");
            assert_eq!(
                containers, containers_after,
                "the Docker scratch was removed"
            );
        }
    }
}

/// A role default is replayed on the run's own login, and a login whose
/// preload names a library the scratch lacks cannot start. The preload
/// settings are not compared, so the default is not replayed either; and the
/// deployer, holding no predefined role, is not asked to read them
/// (DEC-3437.1).
#[tokio::test]
#[ignore = "requires the pinned PostgreSQL servers and Docker images"]
async fn resolver_plans_for_a_deployer_whose_preload_default_names_a_library_the_scratch_lacks() {
    for &(server, image_var) in DOCKER_PAIRS {
        let image = setting(image_var);
        let key = ProjectKey::new(true);
        let inputs = Inputs::overload();
        let owned = LibraryTarget::start(&image, "session_preload_libraries", "").await;
        let mut target = owned.fixture();
        let deployer = target
            .login("d", "NOSUPERUSER NOCREATEDB NOCREATEROLE")
            .await;
        let target_db = target.database("t", Some(&deployer.0)).await;
        let as_deployer = target.as_login(&target_db, &deployer);
        let mut setup = Conn::connect(Driver::Postgres, &as_deployer).await.unwrap();
        for statement in cases::TARGET_SETUP {
            setup.execute(statement).await.unwrap();
        }
        target
            .admin()
            .await
            .execute(&format!(
                "ALTER ROLE {} SET session_preload_libraries = '{PROVIDER_LIBRARY}'",
                deployer.0
            ))
            .await
            .unwrap();
        // The premise, from the engines: the deployer's sessions load the
        // library, and the scratch side has none of that name.
        let mut loaded = Conn::connect(Driver::Postgres, &as_deployer).await.unwrap();
        let hidden = loaded
            .query(
                "SELECT count(*)::text AS n FROM pg_catalog.pg_settings \
                 WHERE name = 'session_preload_libraries'",
            )
            .await
            .unwrap();
        assert_eq!(hidden[0].try_get::<&str>("n").unwrap(), Some("0"));
        drop(loaded);
        drop(setup);

        let mut scratch = Fixture::new(server);
        let absent = scratch
            .admin()
            .await
            .execute(&format!("LOAD '{PROVIDER_LIBRARY}'"))
            .await;
        assert!(absent.is_err(), "the stock server lacks the library");
        let (login, scratch_db) = scratch.confined().await;
        let supplied = produce(
            &scratch.as_login(&scratch_db, &login),
            &as_deployer,
            &inputs,
            &key,
        )
        .await;
        // A superuser on another cluster: the run makes its own login, which
        // is where a role default is replayed.
        let run_owned = produce(&scratch.server, &as_deployer, &inputs, &key).await;
        let docker = produce_in_docker(
            &image,
            pbps_config::resolver::PullPolicy::Never,
            &as_deployer,
            None,
            &inputs,
            &key,
            None,
            pbps_model::resolver::OutsideWrites::Refused,
        )
        .await;
        scratch.drop().await;
        target.drop().await;
        owned.remove();
        for (placement, result) in [("supplied", supplied), ("run-owned", run_owned)] {
            let plan = result.unwrap_or_else(|error| panic!("{server}/{placement}: {error}"));
            assert_answers_the_overload(&plan);
            assert_preload_named(&plan);
        }
        let plan = docker.unwrap_or_else(|error| panic!("{server}/docker: {error}"));
        assert_answers_the_overload_from(
            &plan,
            pbps_model::resolver::ScratchSource::Docker {
                image: image.clone().into(),
            },
        );
        assert_preload_named(&plan);
    }
}

/// A target that revoked EXECUTE on the collation version functions still
/// plans: the version is a named limitation, not a required fact, for the
/// scope read and for the capture alike (DEC-3437.1).
#[tokio::test]
#[ignore = "requires the pinned PostgreSQL servers and Docker images"]
async fn resolver_plans_for_a_deployer_who_may_not_ask_the_collation_version() {
    for &(server, image_var) in DOCKER_PAIRS {
        let image = setting(image_var);
        let key = ProjectKey::new(true);
        let inputs = Inputs::overload();
        let mut fixture = Fixture::new(server);
        let deployer = fixture
            .login("d", "NOSUPERUSER NOCREATEDB NOCREATEROLE")
            .await;
        let target_db = fixture.database("t", Some(&deployer.0)).await;
        let as_deployer = fixture.as_login(&target_db, &deployer);
        let mut setup = Conn::connect(Driver::Postgres, &as_deployer).await.unwrap();
        for statement in cases::TARGET_SETUP {
            setup.execute(statement).await.unwrap();
        }
        // Two collations that share a dotted name: sealing refuses a
        // collation inventory with a repeated key.
        setup
            .execute(
                "CREATE SCHEMA a; CREATE SCHEMA \"a.b\"; \
                 CREATE COLLATION \"a.b\".c (provider = icu, locale = 'de-DE'); \
                 CREATE COLLATION a.\"b.c\" (provider = libc, locale = 'en_US.utf8')",
            )
            .await
            .unwrap();
        // `pg_proc` is per database, so the revoke ends with the target.
        Conn::connect(Driver::Postgres, &fixture.on(&target_db))
            .await
            .unwrap()
            .execute(
                "REVOKE EXECUTE ON FUNCTION pg_catalog.pg_database_collation_actual_version(oid), \
                 pg_catalog.pg_collation_actual_version(oid) FROM PUBLIC",
            )
            .await
            .unwrap();
        // The premise, from the engine: the deployer may not ask.
        let denied = setup
            .query(
                "SELECT pg_catalog.pg_database_collation_actual_version(d.oid) AS v \
                 FROM pg_catalog.pg_database d WHERE d.datname = pg_catalog.current_database()",
            )
            .await;
        assert!(denied.is_err(), "{server}: the revoke reaches the deployer");
        drop(setup);

        let (login, scratch_db) = fixture.confined().await;
        let supplied = produce(
            &fixture.as_login(&scratch_db, &login),
            &as_deployer,
            &inputs,
            &key,
        )
        .await;
        // A run-owned scratch on another cluster, whose own login may ask.
        let docker = produce_in_docker(
            &image,
            pbps_config::resolver::PullPolicy::Never,
            &as_deployer,
            None,
            &inputs,
            &key,
            None,
            pbps_model::resolver::OutsideWrites::Refused,
        )
        .await;
        fixture.drop().await;
        let supplied = supplied.unwrap_or_else(|error| panic!("{server}/supplied: {error}"));
        assert_answers_the_overload(&supplied);
        let docker = docker.unwrap_or_else(|error| panic!("{server}/docker: {error}"));
        assert_answers_the_overload_from(
            &docker,
            pbps_model::resolver::ScratchSource::Docker {
                image: image.into(),
            },
        );
        for plan in [supplied, docker] {
            let limitations = &plan.evidence.qualification().limitations;
            assert!(
                limitations.iter().any(|(name, text)| {
                    name.raw() == "collation:default:actual-version"
                        && text.raw().contains("unreadable")
                }),
                "{server}: {limitations:?}"
            );
        }
    }
}

async fn replacement(connection: &str) {
    use pbps_pg::resolver::environment::{Framing, Scope, read};
    let mut checked = Conn::connect(Driver::Postgres, connection).await.unwrap();
    checked
        .execute("CREATE SCHEMA pbps_acceptance621")
        .await
        .unwrap();
    let schemas = ["pbps_acceptance621".to_owned()];
    let scope = Scope {
        schemas: &schemas,
        write_path_extras: &[],
    };
    let original = read(&mut checked, &scope, Framing::Autocommit)
        .await
        .unwrap();
    let backend = pbps_pg::resolver::scratch::backend(&mut checked)
        .await
        .unwrap();
    let state = SessionState::checked(backend, None);
    let mut other = Conn::connect(Driver::Postgres, connection).await.unwrap();
    let fresh = read(&mut other, &scope, Framing::Autocommit).await.unwrap();
    assert_eq!(
        pbps_pg::resolver::compatibility::compare_reported(&original, &fresh).verdict(),
        Verdict::Verified,
        "a fresh connection can qualify matching facts"
    );
    // A real effective setting differs on the replacement, not a fabricated fact.
    other
        .execute("SET default_text_search_config = 'pg_catalog.simple'")
        .await
        .unwrap();
    let changed = read(&mut other, &scope, Framing::Autocommit).await.unwrap();
    let report = pbps_pg::resolver::compatibility::compare_reported(&original, &changed);
    assert!(
        matches!(
            report.facts.get("setting:default_text_search_config"),
            Some(FactStatus::Mismatch { .. })
        ),
        "{report:?}"
    );
    let moved = reset_and_restore(&mut other, &state, Reset::All).await;
    assert!(
        matches!(moved, Err(RestoreError::MovedBackend)),
        "{moved:?}"
    );
    reset_and_restore(&mut checked, &state, Reset::All)
        .await
        .unwrap();
    // Even equal facts cannot reuse the old backend's registered continuation.
    let moved = reset_and_restore(&mut other, &state, Reset::All).await;
    assert!(
        matches!(moved, Err(RestoreError::MovedBackend)),
        "{moved:?}"
    );
    let backend = pbps_pg::resolver::scratch::backend(&mut other)
        .await
        .unwrap();
    let restarted = SessionState::checked(backend, None);
    reset_and_restore(&mut other, &restarted, Reset::All)
        .await
        .unwrap();
    let fresh = read(&mut other, &scope, Framing::Autocommit).await.unwrap();
    assert_eq!(
        pbps_pg::resolver::compatibility::compare_reported(&original, &fresh).verdict(),
        Verdict::Verified,
        "only fresh state may use the replacement"
    );
}

#[tokio::test]
#[ignore = "requires the pinned PostgreSQL servers and Docker images"]
async fn resolver_replacement_backend_invalidates_the_registered_session() {
    for &(server, image_var) in DOCKER_PAIRS {
        let mut fixture = Fixture::new(server);
        let database = fixture.database("backend621", None).await;
        let target = fixture.on(&database);
        let connection = target.clone();
        // A failing guard witness must still release its fixture. Collect a
        // child panic before asserting, as the producer fixtures do for errors.
        let native = tokio::spawn(async move { replacement(&connection).await }).await;
        let identity = identity_of(&target).await;
        let image = setting(image_var);
        let containers = scratch_containers();
        let docker = super::super::container::with_container::<pbps_pg::Postgres, _>(
            &target,
            &identity,
            &image,
            pbps_config::resolver::PullPolicy::Never,
            async |connection: &str| {
                let connection = connection.to_owned();
                Ok(tokio::spawn(async move { replacement(&connection).await }).await)
            },
        )
        .await;
        let after = scratch_containers();
        fixture.drop().await;
        native.expect("server backend witness failed after fixture cleanup");
        docker
            .expect("Docker acquisition and cleanup")
            .expect("Docker backend witness");
        assert_eq!(
            containers, after,
            "replacement fixture removed its Docker scratch"
        );
    }
}
