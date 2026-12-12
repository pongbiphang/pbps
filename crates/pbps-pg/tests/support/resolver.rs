use super::*;
use pbps_db::resolver::{Candidate, DiscoveryCompatibility};
use pbps_pg::resolver::authorization::{Grant, SchemaAcl, SchemaAuthorization};

fn schema_grants(schema: &SchemaAuthorization) -> &std::collections::BTreeMap<String, Vec<Grant>> {
    match &schema.acl {
        SchemaAcl::Explicit(entries) => entries,
        SchemaAcl::Default => panic!("expected an explicit ACL"),
    }
}

#[tokio::test]
#[ignore = "needs PostgreSQL 18 and 16; set PBPS_TEST_PG_DB and PBPS_TEST_PG_OLD_DB"]
async fn resolver_discovery_observes_both_catalog_versions_without_writes_or_qualification() {
    let current = std::env::var("PBPS_TEST_PG_DB").unwrap();
    let old = std::env::var("PBPS_TEST_PG_OLD_DB").unwrap();
    for (server, major) in [(current, 18), (old, 16)] {
        let mut admin = Conn::connect(Driver::Postgres, &server).await.unwrap();
        let name = format!("pbps_resolver597_{major}_{}", std::process::id());
        admin
            .execute(&format!(
                "CREATE DATABASE {name} TEMPLATE template0 LC_COLLATE 'C' LC_CTYPE 'C'"
            ))
            .await
            .unwrap();
        let mut conn = Conn::connect(Driver::Postgres, &format!("{server} dbname={name}"))
            .await
            .unwrap();
        conn.execute("CREATE SCHEMA ext; CREATE EXTENSION hstore WITH SCHEMA ext; SET search_path = ext, public; SET DateStyle = 'German, DMY'; SET TimeZone = 'Pacific/Auckland'; SET check_function_bodies = off; BEGIN READ ONLY").await.unwrap();
        let discovery = pbps_pg::resolver::discover(&mut conn).await.unwrap();
        assert_eq!(discovery.compatibility, DiscoveryCompatibility::Unverified);
        assert_eq!(
            discovery.candidate,
            Candidate::Suggested {
                image: format!("postgres:{major}")
            }
        );
        let facts = &discovery.observations;
        for (key, value) in [
            ("database_encoding", "UTF8"),
            ("database_collate", "C"),
            ("database_ctype", "C"),
            ("database_locale_provider", "c"),
            ("session_search_path", "ext, public"),
            ("session_date_style", "German, DMY"),
            ("session_time_zone", "Pacific/Auckland"),
            ("session_check_function_bodies", "off"),
        ] {
            assert_eq!(facts[key].value(), Some(value), "{key}: {discovery:?}");
        }
        assert_eq!(
            facts["database_locale"].value(),
            None,
            "libc has no ICU/builtin locale"
        );
        let extensions = discovery.extensions.as_ref().unwrap();
        assert!(
            extensions
                .iter()
                .any(|e| e.name == "hstore" && e.schema == "ext" && !e.version.is_empty()),
            "{discovery:?}"
        );
        assert!(
            discovery
                .qualification
                .values()
                .all(|f| f.value().is_none())
        );
        // Reads must not bootstrap even the ordinary ledger.
        assert!(!pbps_pg::state::is_initialized(&mut conn).await.unwrap());
        conn.execute("ROLLBACK; SET search_path = public; SET TimeZone = 'UTC'")
            .await
            .unwrap();
        let changed = pbps_pg::resolver::discover(&mut conn).await.unwrap();
        assert_eq!(
            changed.observations["session_search_path"].value(),
            Some("public")
        );
        assert_eq!(
            changed.observations["session_time_zone"].value(),
            Some("UTC")
        );
        assert_ne!(changed.observations, discovery.observations);

        // Denied inventory reads cannot become an empty successful inventory.
        // This revoke belongs only to this disposable database.
        let role = format!("pbps_resolver597_reader_{major}_{}", std::process::id());
        conn.execute(&format!("CREATE ROLE {role}; REVOKE SELECT ON pg_catalog.pg_extension FROM PUBLIC; SET ROLE {role}")).await.unwrap();
        let failure = pbps_pg::resolver::discover(&mut conn).await.unwrap_err();
        assert_eq!(failure.server_error_code().as_deref(), Some("42501"));
        conn.execute(&format!("RESET ROLE; DROP ROLE {role}"))
            .await
            .unwrap();
        drop(conn);
        admin
            .execute(&format!("DROP DATABASE {name}"))
            .await
            .unwrap();

        // A libc NULL alone cannot pin the 16/18 locale-column transition:
        // both a correct lookup and a missing key return NULL. ICU supplies
        // a real value that must survive each catalog spelling.
        let icu = format!("{name}_icu");
        admin
            .execute(&format!(
                "CREATE DATABASE {icu} TEMPLATE template0 LOCALE_PROVIDER icu ICU_LOCALE 'en-US'"
            ))
            .await
            .unwrap();
        let mut conn = Conn::connect(Driver::Postgres, &format!("{server} dbname={icu}"))
            .await
            .unwrap();
        conn.execute("BEGIN READ ONLY").await.unwrap();
        let observed = pbps_pg::resolver::discover(&mut conn).await.unwrap();
        assert_eq!(
            observed.observations["database_locale_provider"].value(),
            Some("i")
        );
        assert_eq!(
            observed.observations["database_locale"].value(),
            Some("en-US")
        );
        assert!(
            observed.observations["database_collation_recorded_version"]
                .value()
                .is_some_and(|v| !v.is_empty())
        );
        conn.execute("ROLLBACK; DROP EXTENSION plpgsql")
            .await
            .unwrap();
        let empty = pbps_pg::resolver::discover(&mut conn).await.unwrap();
        assert_eq!(
            empty.extensions,
            Some(vec![]),
            "a genuinely empty inventory remains distinct from the denied read"
        );
        drop(conn);
        admin
            .execute(&format!("DROP DATABASE {icu}"))
            .await
            .unwrap();
    }
}

// ---------------------------------------------------------------------------
// #610: analysis-scope facts and the compatibility rule against real servers.
// ---------------------------------------------------------------------------

mod scope610 {
    use super::*;
    use pbps_db::resolver::Observation;
    use pbps_db::resolver::environment::{FactStatus, Side, Verdict};
    use pbps_pg::resolver::compatibility::compare_reported;
    use pbps_pg::resolver::environment::{Framing, Scope, read};

    async fn connect(server: &str) -> Conn {
        Conn::connect(Driver::Postgres, server).await.unwrap()
    }

    #[tokio::test]
    #[ignore = "needs a live PostgreSQL; set PBPS_TEST_PG_DB (see scripts/live-tests-pg.sh)"]
    async fn scope_facts_read_the_deployers_own_visibility_and_leave_the_session_untouched() {
        let server = std::env::var("PBPS_TEST_PG_DB").unwrap();
        let pid = std::process::id();
        let database = format!("pbps_scope610_{pid}");
        let deployer = format!("pbps_dep610_{pid}");
        let mut admin = connect(&server).await;
        admin
            // A versioned libc locale (the image ships en_US.utf8), so the
            // provider's actual collation version is a value; `C` has none.
            .execute(&format!(
                "CREATE DATABASE {database} TEMPLATE template0 LC_COLLATE 'en_US.utf8' LC_CTYPE 'en_US.utf8'"
            ))
            .await
            .unwrap();
        admin
            .execute(&format!(
                "CREATE ROLE {deployer} LOGIN PASSWORD 'pbps-dep-610' NOSUPERUSER NOCREATEDB NOCREATEROLE"
            ))
            .await
            .unwrap();
        let mut setup = connect(&format!("{server} dbname={database}")).await;
        // Competing objects on two schemas; the deployer may use only `b`.
        setup
            .execute(&format!(
                "CREATE SCHEMA a; CREATE SCHEMA b; CREATE TABLE a.t (x int); CREATE TABLE b.t (y int); \
                 REVOKE ALL ON SCHEMA a FROM PUBLIC; GRANT USAGE ON SCHEMA b TO {deployer}; \
                 GRANT CONNECT ON DATABASE {database} TO {deployer}; CREATE EXTENSION hstore SCHEMA public; \
                 CREATE EXTENSION cube SCHEMA public; CREATE EXTENSION earthdistance SCHEMA public"
            ))
            .await
            .unwrap();
        let schemas = ["a".to_owned(), "b".to_owned()];
        let scope = Scope {
            schemas: &schemas,
            write_path_extras: &[],
        };

        // The deployer's planning session, with one setting set on itself.
        let deployer_url = server
            .split_whitespace()
            .filter(|part| !part.starts_with("user=") && !part.starts_with("password="))
            .collect::<Vec<_>>()
            .join(" ");
        let mut planning = connect(&format!(
            "{deployer_url} dbname={database} user={deployer} password=pbps-dep-610"
        ))
        .await;
        planning
            .execute("SET default_text_search_config = 'pg_catalog.simple'")
            .await
            .unwrap();
        let before = planning
            .query("SELECT current_setting('search_path') AS p")
            .await
            .unwrap()[0]
            .try_get::<&str>("p")
            .unwrap()
            .unwrap()
            .to_owned();
        let seen_by_deployer = read(&mut planning, &scope, Framing::Autocommit)
            .await
            .unwrap();
        let after = planning
            .query("SELECT current_setting('search_path') AS p")
            .await
            .unwrap()[0]
            .try_get::<&str>("p")
            .unwrap()
            .unwrap()
            .to_owned();
        assert_eq!(
            before, after,
            "evaluating visibility must not change the session's path"
        );

        // The engine's own answer: `a` is on the path but not usable, so it is
        // dropped; `b` is kept.
        assert_eq!(
            seen_by_deployer.visibility["a"],
            Observation::reported(Some(r#"["pg_catalog"]"#))
        );
        assert_eq!(
            seen_by_deployer.visibility["b"],
            Observation::reported(Some(r#"["pg_catalog","b"]"#))
        );
        // A libc database: provider `c`, no ICU locale or rules, and the
        // provider's actual version is a value, not NULL.
        assert_eq!(
            seen_by_deployer.observations["database_locale_provider"].value(),
            Some("c")
        );
        assert_eq!(
            seen_by_deployer.observations["database_locale"],
            Observation::NotReported
        );
        assert_eq!(seen_by_deployer.collations[0].key, "default");
        assert!(
            seen_by_deployer.collations[0]
                .actual_version
                .value()
                .is_some_and(|v| !v.is_empty()),
            "{:?}",
            seen_by_deployer.collations[0]
        );
        // The extension's native library is what a resolver has to load.
        let hstore = seen_by_deployer
            .extensions
            .iter()
            .find(|e| e.name == "hstore")
            .expect("hstore is installed");
        assert_eq!(hstore.libraries, vec!["$libdir/hstore".to_owned()]);
        assert!(hstore.requires.is_empty());
        // What an installed extension requires is read from `pg_depend`, so
        // it is known whether or not the control file is still there
        // (finding on #688).
        let earthdistance = seen_by_deployer
            .extensions
            .iter()
            .find(|e| e.name == "earthdistance")
            .expect("earthdistance is installed");
        assert_eq!(earthdistance.requires, vec!["cube".to_owned()]);
        assert!(seen_by_deployer.available_extensions.contains_key("hstore"));
        // Where a setting came from is read with it; a setting the dialect
        // pins before every deployment statement is not read at all, since
        // no deployment runs under the server's default for it (finding on
        // #688).
        assert_eq!(
            seen_by_deployer.settings["default_text_search_config"].source,
            "session"
        );
        assert!(!seen_by_deployer.settings.contains_key("TimeZone"));
        assert!(!seen_by_deployer.settings.contains_key("DateStyle"));

        // The setup administrator sees `a`; a resolver compiled as that role
        // would bind `t` differently, and the rule says so. The session-set
        // search configuration is unknown on the deployer's side, never a
        // match.
        let seen_by_admin = read(&mut setup, &scope, Framing::Autocommit).await.unwrap();
        let report = compare_reported(&seen_by_deployer.clone(), &seen_by_admin);
        assert_eq!(
            report.facts["visibility:a"],
            FactStatus::Mismatch {
                target: r#"["pg_catalog"]"#.into(),
                resolver: r#"["pg_catalog","a"]"#.into()
            }
        );
        assert_eq!(report.facts["visibility:b"], FactStatus::Match);
        assert!(matches!(
            report.facts["setting:default_text_search_config"],
            FactStatus::Unknown {
                side: Side::Target,
                ..
            }
        ));
        assert!(matches!(report.verdict(), Verdict::Unknown(_)));
        // The same principal against itself: visibility matches, and only
        // the session-set setting keeps the scope from verifying.
        let same = compare_reported(&seen_by_deployer.clone(), &seen_by_deployer);
        assert_eq!(same.facts["visibility:a"], FactStatus::Match);
        // A least-privilege login cannot see three of the preload settings
        // (pg_settings hides the rows). The rule compares none of them, so it
        // is not refused for them, and the report says what was left out
        // (DEC-3437.1).
        let visible = planning
            .query(
                "SELECT count(*)::text AS n FROM pg_catalog.pg_settings \
                 WHERE name IN ('shared_preload_libraries', 'session_preload_libraries', 'dynamic_library_path')",
            )
            .await
            .unwrap();
        assert_eq!(visible[0].try_get::<&str>("n").unwrap(), Some("0"));
        assert_eq!(
            same.verdict(),
            Verdict::Unknown(vec!["setting:default_text_search_config".into()])
        );
        assert!(
            same.limitations["not-compared:preload"].contains("shared_preload_libraries"),
            "{same:?}"
        );
        planning
            .execute("RESET default_text_search_config")
            .await
            .unwrap();
        let reset = read(&mut planning, &scope, Framing::Autocommit)
            .await
            .unwrap();
        let same = compare_reported(&reset.clone(), &reset);
        assert_eq!(same.verdict(), Verdict::Verified, "{same:?}");

        drop(planning);
        drop(setup);
        admin
            .execute(&format!("DROP DATABASE {database} WITH (FORCE)"))
            .await
            .unwrap();
        admin
            .execute(&format!("DROP ROLE {deployer}"))
            .await
            .unwrap();
    }

    /// A server may revoke EXECUTE on the two version functions from PUBLIC,
    /// and the engine then refuses every statement that names one, rows or
    /// none. The version is optional: it is unknown, and every required fact
    /// is still read, outside a transaction, in the read's own snapshot and
    /// in a caller's transaction.
    #[tokio::test]
    #[ignore = "needs PostgreSQL 18 and 16; set PBPS_TEST_PG_DB and PBPS_TEST_PG_OLD_DB"]
    async fn a_collation_version_the_login_may_not_ask_for_is_unknown_and_nothing_else_is() {
        for variable in ["PBPS_TEST_PG_DB", "PBPS_TEST_PG_OLD_DB"] {
            let server = std::env::var(variable).unwrap();
            let pid = std::process::id();
            let database = format!("pbps_version3437_{pid}");
            let login = format!("pbps_version3437_{pid}");
            let mut admin = connect(&server).await;
            admin
                .execute(&format!(
                    "CREATE DATABASE {database} TEMPLATE template0 LC_COLLATE 'en_US.utf8' LC_CTYPE 'en_US.utf8'"
                ))
                .await
                .unwrap();
            admin
                .execute(&format!(
                    "CREATE ROLE {login} LOGIN PASSWORD 'pbps-3437' NOSUPERUSER"
                ))
                .await
                .unwrap();
            let mut setup = connect(&format!("{server} dbname={database}")).await;
            // `pg_proc` is per database, so the revoke ends with this one.
            setup
                .execute(
                    "CREATE COLLATION public.c3437 (provider = icu, locale = 'de-DE'); \
                     REVOKE EXECUTE ON FUNCTION pg_catalog.pg_database_collation_actual_version(oid), \
                     pg_catalog.pg_collation_actual_version(oid) FROM PUBLIC",
                )
                .await
                .unwrap();
            let url = server
                .split_whitespace()
                .filter(|part| !part.starts_with("user=") && !part.starts_with("password="))
                .collect::<Vec<_>>()
                .join(" ");
            let mut denied = connect(&format!(
                "{url} dbname={database} user={login} password=pbps-3437"
            ))
            .await;
            let scope = Scope {
                schemas: &[],
                write_path_extras: &[],
            };
            let allowed = read(&mut setup, &scope, Framing::Autocommit).await.unwrap();
            let unframed = read(&mut denied, &scope, Framing::Autocommit)
                .await
                .unwrap();
            let (snapshot, _) = pbps_pg::resolver::scope_facts(&mut denied, &scope, &[])
                .await
                .unwrap();
            denied.execute("BEGIN").await.unwrap();
            let (framed, _) =
                pbps_pg::resolver::scope_facts_in_transaction(&mut denied, &scope, &[])
                    .await
                    .unwrap();
            // The transaction is still usable.
            denied.query("SELECT 1 AS one").await.unwrap();
            denied.execute("COMMIT").await.unwrap();

            for facts in [unframed, snapshot, framed] {
                assert_eq!(facts.collations.len(), 2, "{variable}: {facts:?}");
                for collation in &facts.collations {
                    assert!(
                        matches!(
                            &collation.actual_version,
                            Observation::Unknown { reason } if reason.contains("permission denied")
                        ),
                        "{variable}: {collation:?}"
                    );
                    assert!(
                        collation.recorded_version.value().is_some(),
                        "{variable}: {collation:?}"
                    );
                }
                let report = compare_reported(&facts, &allowed);
                assert_eq!(
                    report.verdict(),
                    Verdict::Verified,
                    "{variable}: {report:?}"
                );
                // The rule compares the database's default collation alone.
                assert!(
                    report.limitations["collation:default:actual-version"].contains("unreadable"),
                    "{variable}: {report:?}"
                );
            }
            assert!(
                allowed
                    .collations
                    .iter()
                    .all(|c| c.actual_version.value().is_some()),
                "{variable}: {allowed:?}"
            );

            drop(denied);
            drop(setup);
            admin
                .execute(&format!("DROP DATABASE {database} WITH (FORCE)"))
                .await
                .unwrap();
            admin.execute(&format!("DROP ROLE {login}")).await.unwrap();
        }
    }

    /// `"a.b".c` and `a."b.c"` share their dotted name. Each keeps the version
    /// its own provider reports, under a key of its own.
    #[tokio::test]
    #[ignore = "needs PostgreSQL 18 and 16; set PBPS_TEST_PG_DB and PBPS_TEST_PG_OLD_DB"]
    async fn two_collations_that_share_a_dotted_name_keep_their_own_versions() {
        for variable in ["PBPS_TEST_PG_DB", "PBPS_TEST_PG_OLD_DB"] {
            let server = std::env::var(variable).unwrap();
            let database = format!("pbps_dotted3437_{}", std::process::id());
            let mut admin = connect(&server).await;
            admin
                .execute(&format!("CREATE DATABASE {database} TEMPLATE template0"))
                .await
                .unwrap();
            let mut conn = connect(&format!("{server} dbname={database}")).await;
            // Two providers, so that a swapped version is another value.
            conn.execute(
                "CREATE SCHEMA a; CREATE SCHEMA \"a.b\"; \
                 CREATE COLLATION \"a.b\".c (provider = icu, locale = 'de-DE'); \
                 CREATE COLLATION a.\"b.c\" (provider = libc, locale = 'en_US.utf8')",
            )
            .await
            .unwrap();
            let mut versions = Vec::new();
            for name in ["\"a.b\".c", "a.\"b.c\""] {
                let rows = conn
                    .query(&format!(
                        "SELECT pg_catalog.pg_collation_actual_version('{name}'::pg_catalog.regcollation) AS v"
                    ))
                    .await
                    .unwrap();
                versions.push(rows[0].try_get::<&str>("v").unwrap().unwrap().to_owned());
            }
            assert_ne!(versions[0], versions[1], "{variable}");
            let scope = Scope {
                schemas: &[],
                write_path_extras: &[],
            };
            let unframed = read(&mut conn, &scope, Framing::Autocommit).await.unwrap();
            let (snapshot, _) = pbps_pg::resolver::scope_facts(&mut conn, &scope, &[])
                .await
                .unwrap();
            for facts in [unframed, snapshot] {
                let recorded: std::collections::BTreeMap<_, _> = facts
                    .collations
                    .iter()
                    .filter(|c| c.key != "default")
                    .map(|c| {
                        (
                            c.key.as_str(),
                            (c.provider.as_str(), c.actual_version.value()),
                        )
                    })
                    .collect();
                assert_eq!(
                    recorded,
                    std::collections::BTreeMap::from([
                        ("\"a.b\".\"c\"", ("i", Some(versions[0].as_str()))),
                        ("\"a\".\"b.c\"", ("c", Some(versions[1].as_str()))),
                    ]),
                    "{variable}"
                );
            }
            drop(conn);
            admin
                .execute(&format!("DROP DATABASE {database} WITH (FORCE)"))
                .await
                .unwrap();
        }
    }

    /// Outside a transaction there is nothing for a savepoint to protect, and
    /// the server refuses one. A failed statement there is a rollback in the
    /// database's counters (measured on 16 and 18).
    #[tokio::test]
    #[ignore = "needs PostgreSQL 18 and 16; set PBPS_TEST_PG_DB and PBPS_TEST_PG_OLD_DB"]
    async fn an_unframed_read_sends_no_statement_the_server_refuses() {
        for variable in ["PBPS_TEST_PG_DB", "PBPS_TEST_PG_OLD_DB"] {
            let server = std::env::var(variable).unwrap();
            let database = format!("pbps_unframed3437_{}", std::process::id());
            let mut admin = connect(&server).await;
            admin
                .execute(&format!("CREATE DATABASE {database} TEMPLATE template0"))
                .await
                .unwrap();
            let mut conn = connect(&format!("{server} dbname={database}")).await;
            // A user collation, so that both optional versions are asked for.
            conn.execute("CREATE COLLATION public.c3437 (provider = icu, locale = 'de-DE')")
                .await
                .unwrap();
            let scope = Scope {
                schemas: &[],
                write_path_extras: &[],
            };
            read(&mut conn, &scope, Framing::Autocommit).await.unwrap();
            drop(conn);
            // The counters arrive as the sessions above end.
            let mut counted = None;
            for _ in 0..100 {
                let rows = admin
                    .query(&format!(
                        "SELECT pg_catalog.pg_sleep(0.1), d.xact_rollback::text AS rollbacks, \
                                (d.xact_commit > 0 AND NOT EXISTS (SELECT 1 FROM pg_catalog.pg_stat_activity a \
                                  WHERE a.datname = d.datname))::text AS settled \
                         FROM pg_catalog.pg_stat_database d WHERE d.datname = '{database}'"
                    ))
                    .await
                    .unwrap();
                if rows[0].try_get::<&str>("settled").unwrap() == Some("true") {
                    counted = rows[0]
                        .try_get::<&str>("rollbacks")
                        .unwrap()
                        .map(str::to_owned);
                    break;
                }
            }
            assert_eq!(counted.as_deref(), Some("0"), "{variable}");
            admin
                .execute(&format!("DROP DATABASE {database} WITH (FORCE)"))
                .await
                .unwrap();
        }
    }

    #[tokio::test]
    #[ignore = "needs PostgreSQL 18 and 16; set PBPS_TEST_PG_DB and PBPS_TEST_PG_OLD_DB"]
    async fn the_rule_refuses_version_and_collation_differences_between_real_servers_and_verifies_a_matching_side()
     {
        let current = std::env::var("PBPS_TEST_PG_DB").unwrap();
        let old = std::env::var("PBPS_TEST_PG_OLD_DB").unwrap();
        let pid = std::process::id();
        let name = format!("pbps_scope610_pair_{pid}");
        let schemas = ["public".to_owned()];
        let scope = Scope {
            schemas: &schemas,
            write_path_extras: &[],
        };

        // An ICU database on the current server, a libc one on the old server.
        let mut current_admin = connect(&current).await;
        current_admin
            .execute(&format!(
                "CREATE DATABASE {name} TEMPLATE template0 LOCALE_PROVIDER icu ICU_LOCALE 'en-US' \
                 LC_COLLATE 'C' LC_CTYPE 'C'"
            ))
            .await
            .unwrap();
        let mut old_admin = connect(&old).await;
        old_admin
            .execute(&format!(
                "CREATE DATABASE {name} TEMPLATE template0 LC_COLLATE 'C' LC_CTYPE 'C'"
            ))
            .await
            .unwrap();
        let mut target = connect(&format!("{current} dbname={name}")).await;
        target
            .execute("CREATE EXTENSION hstore SCHEMA public")
            .await
            .unwrap();
        let mut resolver = connect(&format!("{old} dbname={name}")).await;

        let target_facts = read(&mut target, &scope, Framing::Autocommit)
            .await
            .unwrap();
        let resolver_facts = read(&mut resolver, &scope, Framing::Autocommit)
            .await
            .unwrap();
        assert_eq!(
            target_facts.observations["database_locale_provider"].value(),
            Some("i")
        );
        assert_eq!(
            target_facts.observations["database_locale"].value(),
            Some("en-US")
        );

        // Another major is refused before anything else is compared.
        let report = compare_reported(&target_facts.clone(), &resolver_facts.clone());
        assert_eq!(
            report.verdict(),
            Verdict::Mismatch(vec!["server_major".into()])
        );
        assert_eq!(report.facts.len(), 1, "{report:?}");

        // Given the target's version number, the old server's real locale
        // facts are what differ.
        let mut resolver_facts = resolver_facts;
        resolver_facts.observations.insert(
            "server_version_num".into(),
            target_facts.observations["server_version_num"].clone(),
        );
        let report = compare_reported(&target_facts.clone(), &resolver_facts.clone());
        let Verdict::Mismatch(keys) = report.verdict() else {
            panic!("18/ICU against 16/libc must mismatch: {report:?}");
        };
        for expected in [
            "database_locale_provider",
            "database_locale",
            "collation:default",
        ] {
            assert!(
                keys.iter().any(|k| k == expected),
                "{expected} missing from {keys:?}"
            );
        }
        // The same image family ships hstore at the same version: the
        // extension itself is not what differs.
        assert_eq!(report.facts["extension:hstore"], FactStatus::Match);
        // ...and would be, if the resolver could not install it.
        let mut without = resolver_facts.clone();
        without.available_extensions.remove("hstore");
        assert!(matches!(
            compare_reported(&target_facts, &without).facts["extension:hstore"],
            FactStatus::Mismatch { .. }
        ));

        // A side against itself is the positive control: every fact matches
        // and the scope verifies.
        let same = compare_reported(&target_facts, &target_facts);
        assert_eq!(same.verdict(), Verdict::Verified, "{same:?}");

        drop(target);
        drop(resolver);
        current_admin
            .execute(&format!("DROP DATABASE {name} WITH (FORCE)"))
            .await
            .unwrap();
        old_admin
            .execute(&format!("DROP DATABASE {name} WITH (FORCE)"))
            .await
            .unwrap();
    }

    /// #688: a schema name is one element of the visibility whatever it
    /// contains — a comma-separated fragment that looks like a temporary
    /// namespace, or the array NULL sentinel — because the order is taken as
    /// a JSON array and rendered by the shared renderer, not parsed out of
    /// the engine's array text. The session's own temporary namespace still
    /// goes.
    #[tokio::test]
    #[ignore = "needs a live PostgreSQL; set PBPS_TEST_PG_DB (see scripts/live-tests-pg.sh)"]
    async fn a_schema_name_is_one_visibility_element_whatever_it_contains() {
        let server = std::env::var("PBPS_TEST_PG_DB").unwrap();
        let database = format!("pbps_vis688_{}", std::process::id());
        let mut admin = connect(&server).await;
        admin
            .execute(&format!(
                "CREATE DATABASE {database} TEMPLATE template0 LC_COLLATE 'C' LC_CTYPE 'C'"
            ))
            .await
            .unwrap();
        let mut conn = connect(&format!("{server} dbname={database}")).await;
        conn.execute(
            "CREATE SCHEMA \"x,pg_temp_3,y\"; CREATE SCHEMA \"null\"; CREATE TEMP TABLE t (i int)",
        )
        .await
        .unwrap();
        let schemas = ["public".to_owned()];
        let extras = ["x,pg_temp_3,y".to_owned(), "null".to_owned()];
        let facts = read(
            &mut conn,
            &Scope {
                schemas: &schemas,
                write_path_extras: &extras,
            },
            Framing::Autocommit,
        )
        .await
        .unwrap();
        assert_eq!(
            facts.visibility["public"],
            Observation::reported(Some(r#"["pg_catalog","public","x,pg_temp_3,y","null"]"#))
        );
        drop(conn);
        admin
            .execute(&format!("DROP DATABASE {database} WITH (FORCE)"))
            .await
            .unwrap();
    }

    /// #688: the two target-side reads share one snapshot, and the
    /// transaction that gives them it ends with the call — after a completed
    /// read and after a refused one alike — so the planning connection is
    /// never left inside a block for the next read to trip over.
    #[tokio::test]
    #[ignore = "needs a live PostgreSQL; set PBPS_TEST_PG_DB (see scripts/live-tests-pg.sh)"]
    async fn scope_facts_end_their_snapshot_whether_the_read_completes_or_is_refused() {
        use pbps_pg::resolver::scope_facts;
        async fn isolation(conn: &mut Conn) -> String {
            conn.query("SELECT pg_catalog.current_setting('transaction_isolation') AS level")
                .await
                .unwrap()[0]
                .try_get::<&str>("level")
                .unwrap()
                .unwrap()
                .to_owned()
        }
        let server = std::env::var("PBPS_TEST_PG_DB").unwrap();
        let mut conn = connect(&server).await;
        // Outside any transaction the probe answers the session default; a
        // read's own snapshot, still open, would answer `repeatable read`.
        let outside = isolation(&mut conn).await;
        assert_ne!(outside, "repeatable read");
        let schemas = ["public".to_owned()];
        let scope = Scope {
            schemas: &schemas,
            write_path_extras: &[],
        };
        let (catalog, authorization) = scope_facts(&mut conn, &scope, &schemas).await.unwrap();
        assert!(catalog.visibility.contains_key("public"));
        assert!(authorization.schemas.contains_key("public"));
        assert_eq!(
            isolation(&mut conn).await,
            outside,
            "the snapshot outlived a completed read"
        );
        // A schema the principal cannot see refuses the read part-way; the
        // transaction still ends, so the next read on this connection is its
        // own snapshot and not a statement inside the refused one.
        let unseen = ["pbps_no_such_schema_688".to_owned()];
        scope_facts(&mut conn, &scope, &unseen)
            .await
            .expect_err("an unseen schema refuses the read");
        assert_eq!(
            isolation(&mut conn).await,
            outside,
            "the snapshot outlived a refused read"
        );
        scope_facts(&mut conn, &scope, &schemas)
            .await
            .expect("the connection reads again after a refusal");
        // A transaction left open on the connection — what a read cancelled
        // between its BEGIN and its COMMIT leaves behind, or a caller's own
        // — is refused, not joined: a BEGIN inside it is only a warning, the
        // read would run under its isolation and its snapshot, and the
        // COMMIT would commit it (DECISIONS 253; finding on #688). Whether
        // it has read anything yet or not.
        for opened in [
            "BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY; SELECT count(*) FROM pg_catalog.pg_namespace",
            "BEGIN",
        ] {
            conn.execute(opened).await.unwrap();
            let refused = scope_facts(&mut conn, &scope, &schemas)
                .await
                .expect_err("an open transaction refuses the read");
            assert!(
                refused.to_string().contains("transaction open"),
                "{opened}: {refused}"
            );
            conn.execute("ROLLBACK").await.unwrap();
            scope_facts(&mut conn, &scope, &schemas)
                .await
                .expect("the connection reads again once the transaction ended");
        }
    }
}

mod auth610 {
    use super::*;
    use pbps_pg::resolver::authorization::{AuthorizationContext, read};

    fn fingerprint(context: &AuthorizationContext) -> Vec<u8> {
        context.canonical()
    }

    #[tokio::test]
    #[ignore = "needs a live PostgreSQL; set PBPS_TEST_PG_DB (see scripts/live-tests-pg.sh)"]
    async fn the_deployers_authorization_is_the_engines_own_answers_not_the_admins() {
        let server = std::env::var("PBPS_TEST_PG_DB").unwrap();
        let pid = std::process::id();
        let database = format!("pbps_auth610_{pid}");
        let dep = format!("pbps_dep_{pid}");
        let owner = format!("pbps_owner_{pid}");
        let reader = format!("pbps_reader_{pid}");
        let mut admin = Conn::connect(Driver::Postgres, &server).await.unwrap();
        admin
            .execute(&format!(
                "CREATE DATABASE {database} TEMPLATE template0 LC_COLLATE 'C' LC_CTYPE 'C'"
            ))
            .await
            .unwrap();
        for role in [&owner, &reader] {
            admin
                .execute(&format!("CREATE ROLE {role} NOLOGIN"))
                .await
                .unwrap();
        }
        admin
            .execute(&format!(
                "CREATE ROLE {dep} LOGIN PASSWORD 'pbps-dep' IN ROLE {reader}; \
                 GRANT {owner} TO {dep} WITH INHERIT FALSE, SET TRUE"
            ))
            .await
            .unwrap();
        let mut setup = Conn::connect(Driver::Postgres, &format!("{server} dbname={database}"))
            .await
            .unwrap();
        setup
            .execute(&format!(
                "GRANT CONNECT ON DATABASE {database} TO {dep}; \
                 CREATE SCHEMA app AUTHORIZATION {owner}; \
                 CREATE TABLE app.t (x int); ALTER TABLE app.t OWNER TO {owner}; \
                 GRANT USAGE ON SCHEMA app TO {reader}; GRANT SELECT ON app.t TO {reader}; \
                 ALTER ROLE {dep} IN DATABASE {database} SET search_path = app, public"
            ))
            .await
            .unwrap();
        let schemas = ["app".to_owned()];

        let deployer_url = server
            .split_whitespace()
            .filter(|part| !part.starts_with("user=") && !part.starts_with("password="))
            .collect::<Vec<_>>()
            .join(" ");
        let mut planning = Conn::connect(
            Driver::Postgres,
            &format!("{deployer_url} dbname={database} user={dep} password=pbps-dep"),
        )
        .await
        .unwrap();

        let context = read(&mut planning, &schemas).await.unwrap();
        // The deployer is the planning connection's user, not a superuser.
        assert_eq!(context.principal.effective, dep.clone().into());
        assert_eq!(context.principal.login, dep);
        assert!(!context.principal.superuser);
        // The engine's own effective answers: USAGE via the inherited reader,
        // no CREATE. In-scope object privileges are #613, not captured here.
        let app = &context.schemas["app"];
        assert_eq!(app.owner, owner.clone().into());
        assert!(app.privileges["USAGE"]);
        assert!(!(app.privileges["CREATE"]));
        // The owner is switchable (SET, no inherit); the reader is inherited.
        assert!(context.roles[owner.as_str()].can_set);
        assert!(!context.roles[owner.as_str()].inherits);
        assert!(context.roles[reader.as_str()].inherits);
        // The database-role search_path pin is part of the context.
        assert_eq!(
            context
                .settings
                .get("database-role:search_path")
                .map(String::as_str),
            Some("app, public")
        );

        // The setup administrator is a different context: it owns nothing here
        // but sees and may create everything, so its fingerprint differs and a
        // compilation run as it would not reproduce the deployer's binding.
        let admin_context = read(&mut setup, &schemas).await.unwrap();
        assert!(admin_context.principal.superuser);
        assert_ne!(fingerprint(&admin_context), fingerprint(&context));
        assert!(admin_context.schemas["app"].privileges["CREATE"]);

        // A granted CREATE changes the deployer's own fingerprint: authorization
        // is measured, not assumed stable.
        setup
            .execute(&format!("GRANT CREATE ON SCHEMA app TO {reader}"))
            .await
            .unwrap();
        let after = read(&mut planning, &schemas).await.unwrap();
        assert!(after.schemas["app"].privileges["CREATE"]);
        assert_ne!(fingerprint(&after), fingerprint(&context));

        drop(planning);
        drop(setup);
        admin
            .execute(&format!("DROP DATABASE {database} WITH (FORCE)"))
            .await
            .unwrap();
        for role in [&dep, &owner, &reader] {
            admin.execute(&format!("DROP ROLE {role}")).await.unwrap();
        }
    }

    #[tokio::test]
    #[ignore = "needs a live PostgreSQL; set PBPS_TEST_PG_DB (see scripts/live-tests-pg.sh)"]
    async fn an_in_scope_schema_the_deployer_cannot_see_refuses_rather_than_reading_empty() {
        let server = std::env::var("PBPS_TEST_PG_DB").unwrap();
        let pid = std::process::id();
        let database = format!("pbps_auth610_hidden_{pid}");
        let dep = format!("pbps_dep_hidden_{pid}");
        let mut admin = Conn::connect(Driver::Postgres, &server).await.unwrap();
        admin
            .execute(&format!(
                "CREATE DATABASE {database} TEMPLATE template0 LC_COLLATE 'C' LC_CTYPE 'C'"
            ))
            .await
            .unwrap();
        admin
            .execute(&format!("CREATE ROLE {dep} LOGIN PASSWORD 'pbps-dep'"))
            .await
            .unwrap();
        let mut setup = Conn::connect(Driver::Postgres, &format!("{server} dbname={database}"))
            .await
            .unwrap();
        setup
            .execute(&format!("GRANT CONNECT ON DATABASE {database} TO {dep}"))
            .await
            .unwrap();
        let deployer_url = server
            .split_whitespace()
            .filter(|part| !part.starts_with("user=") && !part.starts_with("password="))
            .collect::<Vec<_>>()
            .join(" ");
        let mut planning = Conn::connect(
            Driver::Postgres,
            &format!("{deployer_url} dbname={database} user={dep} password=pbps-dep"),
        )
        .await
        .unwrap();
        // A schema that does not exist is not visible; the read refuses instead
        // of returning a context with an empty schema map.
        assert!(
            read(&mut planning, &["nonexistent".to_owned()])
                .await
                .is_err()
        );
        drop(planning);
        drop(setup);
        admin
            .execute(&format!("DROP DATABASE {database} WITH (FORCE)"))
            .await
            .unwrap();
        admin.execute(&format!("DROP ROLE {dep}")).await.unwrap();
    }
}

mod auth688 {
    use super::*;
    use pbps_pg::resolver::authorization::read;

    /// Role defaults apply at login, not on `SET ROLE`: after a switch the
    /// session's values are still the login's, and the effective role's own
    /// defaults apply nowhere (measured: `SHOW` agrees). The context records
    /// the login's, so a session whose two roles both pin one GUC is not
    /// reproduced with the wrong one and refused (finding on #688).
    #[tokio::test]
    #[ignore = "needs a live PostgreSQL; set PBPS_TEST_PG_DB (see scripts/live-tests-pg.sh)"]
    async fn role_defaults_are_the_logins_not_the_effective_roles_after_set_role() {
        let server = std::env::var("PBPS_TEST_PG_DB").unwrap();
        let pid = std::process::id();
        let database = format!("pbps_auth688_{pid}");
        let login = format!("pbps_alogin_{pid}");
        let effective = format!("pbps_aeff_{pid}");
        let mut admin = Conn::connect(Driver::Postgres, &server).await.unwrap();
        admin
            .execute(&format!(
                "CREATE DATABASE {database} TEMPLATE template0 LC_COLLATE 'C' LC_CTYPE 'C'"
            ))
            .await
            .unwrap();
        // The login's default first and the effective role's second, so a
        // read that took both under one key would keep the wrong one.
        admin
            .execute(&format!(
                "CREATE ROLE {login} LOGIN PASSWORD 'pbps-login'; \
                 CREATE ROLE {effective} NOLOGIN; GRANT {effective} TO {login}; \
                 ALTER ROLE {login} SET search_path = 'login_path'; \
                 ALTER ROLE {login} SET default_text_search_config = 'pg_catalog.simple'; \
                 ALTER ROLE {effective} SET search_path = 'effective_path'; \
                 GRANT CONNECT ON DATABASE {database} TO {login}"
            ))
            .await
            .unwrap();
        let login_url = server
            .split_whitespace()
            .filter(|part| !part.starts_with("user=") && !part.starts_with("password="))
            .collect::<Vec<_>>()
            .join(" ");
        let mut planning = Conn::connect(
            Driver::Postgres,
            &format!("{login_url} dbname={database} user={login} password=pbps-login"),
        )
        .await
        .unwrap();
        planning
            .execute(&format!("SET ROLE {effective}"))
            .await
            .unwrap();
        // Back from the empty path every session opens on (DEC-1564.1) to
        // the default the engine gave this one.
        planning.execute("RESET search_path").await.unwrap();
        let shown = planning
            .query("SELECT pg_catalog.current_setting('search_path') AS p")
            .await
            .unwrap()[0]
            .try_get::<&str>("p")
            .unwrap()
            .unwrap()
            .to_owned();
        assert_eq!(shown, "login_path", "the engine keeps the login's default");
        let context = read(&mut planning, &[]).await.unwrap();
        assert_eq!(context.principal.login, login);
        assert_eq!(context.principal.effective, effective.clone().into());
        assert_eq!(
            context.settings.get("role:search_path").map(String::as_str),
            Some("login_path"),
            "{:?}",
            context.settings
        );
        // Every setting the compatibility rule compares is captured, not
        // only the loading-related few (finding on #688).
        assert_eq!(
            context
                .settings
                .get("role:default_text_search_config")
                .map(String::as_str),
            Some("pg_catalog.simple"),
            "{:?}",
            context.settings
        );
        drop(planning);
        admin
            .execute(&format!("DROP DATABASE {database} WITH (FORCE)"))
            .await
            .unwrap();
        admin
            .execute(&format!("DROP ROLE {login}, {effective}"))
            .await
            .unwrap();
    }
}

#[path = "resolver/auth703.rs"]
mod auth703;

mod recon610 {
    use super::*;
    use pbps_pg::resolver::authorization::{
        PlannedGrant, RoleMap, apply_planned, read, reconstruct, verify, with_planned,
    };

    // Native catalog and DDL oracles must not reuse the authorization reader:
    // an empty explicit ACL and a default ACL give the owner opposite answers.
    async fn assert_owner_schema(conn: &mut Conn, schema: &str, owner: &str, default: bool) {
        let row = conn
            .query(&format!(
                "SELECT pg_catalog.pg_get_userbyid(nspowner)::text AS owner, \
                    (nspacl IS NULL)::text AS default_acl, \
                    COALESCE(cardinality(nspacl), 0)::text AS entries \
             FROM pg_catalog.pg_namespace WHERE nspname = '{schema}'"
            ))
            .await
            .unwrap()
            .remove(0);
        assert_eq!(row.try_get::<&str>("owner").unwrap(), Some(owner));
        assert_eq!(
            row.try_get::<&str>("default_acl").unwrap(),
            Some(if default { "true" } else { "false" })
        );
        assert_eq!(row.try_get::<&str>("entries").unwrap(), Some("0"));
    }

    async fn assert_owner_create(conn: &mut Conn, schema: &str, actor: &str, allowed: bool) {
        let who = conn
            .query(
                "SELECT current_user::text AS actor, current_setting('is_superuser') AS superuser",
            )
            .await
            .unwrap();
        assert_eq!(who[0].try_get::<&str>("actor").unwrap(), Some(actor));
        assert_eq!(who[0].try_get::<&str>("superuser").unwrap(), Some("off"));
        let result = conn
            .execute(&format!("CREATE TABLE {schema}.acl699_probe (id integer)"))
            .await;
        if allowed {
            result.unwrap();
            conn.execute(&format!("DROP TABLE {schema}.acl699_probe"))
                .await
                .unwrap();
        } else {
            assert_eq!(
                result.unwrap_err().server_error_code().as_deref(),
                Some("42501"),
                "{schema}"
            );
            let rows = conn.query(&format!("SELECT c.relname::text AS object FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace WHERE n.nspname = '{schema}' AND c.relname = 'acl699_probe'")).await.unwrap();
            assert!(rows.is_empty(), "denied CREATE left a relation");
        }
    }

    #[tokio::test]
    #[ignore = "needs PostgreSQL 18 and 16; set PBPS_TEST_PG_DB and PBPS_TEST_PG_OLD_DB"]
    async fn scratch_reproduces_the_deployers_authorization_not_the_admins() {
        let server = std::env::var("PBPS_TEST_PG_DB").unwrap();
        let pid = std::process::id();
        let target_db = format!("pbps_recon_t_{pid}");
        let scratch_db = format!("pbps_recon_s_{pid}");
        // Distinct from auth610's role names: the suites share one process and
        // its pid, and two tests creating the same role race on "already exists".
        let dep = format!("pbps_rdep_{pid}");
        let owner = format!("pbps_rowner_{pid}");
        let reader = format!("pbps_rreader_{pid}");
        let run_login = format!("pbps_run_{pid}");
        let mut admin = Conn::connect(Driver::Postgres, &server).await.unwrap();
        for db in [&target_db, &scratch_db] {
            admin
                .execute(&format!(
                    "CREATE DATABASE {db} TEMPLATE template0 LC_COLLATE 'C' LC_CTYPE 'C'"
                ))
                .await
                .unwrap();
        }
        for role in [&owner, &reader] {
            admin
                .execute(&format!("CREATE ROLE {role} NOLOGIN"))
                .await
                .unwrap();
        }
        admin
            .execute(&format!(
                "CREATE ROLE {dep} LOGIN PASSWORD 'd' IN ROLE {reader}; \
                 GRANT {owner} TO {dep} WITH INHERIT FALSE, SET TRUE; \
                 GRANT pg_read_all_settings TO {dep}; \
                 ALTER ROLE {dep} SET search_path = \"$user\", public, \"odd name\"; \
                 ALTER ROLE {dep} SET default_text_search_config = 'pg_catalog.simple'; \
                 ALTER ROLE {dep} SET restrict_nonsystem_relation_kind FROM CURRENT; \
                 ALTER ROLE {dep} SET session_preload_libraries = 'auto_explain'; \
                 CREATE ROLE {run_login} LOGIN PASSWORD 'r'"
            ))
            .await
            .unwrap();
        // The target: competing schemas, the deployer usable in `app` only.
        let mut setup = Conn::connect(Driver::Postgres, &format!("{server} dbname={target_db}"))
            .await
            .unwrap();
        setup
            .execute(&format!(
                "GRANT CONNECT ON DATABASE {target_db} TO {dep}; \
                 CREATE SCHEMA app AUTHORIZATION {owner}; CREATE SCHEMA secret; \
                 REVOKE USAGE ON SCHEMA information_schema FROM PUBLIC; \
                 CREATE SCHEMA plain AUTHORIZATION {owner}; \
                 CREATE SCHEMA trimmed AUTHORIZATION {owner}; \
                 REVOKE CREATE ON SCHEMA trimmed FROM {owner}; \
                 CREATE SCHEMA empty AUTHORIZATION {dep}; \
                 REVOKE ALL ON SCHEMA empty FROM PUBLIC, {dep}; \
                 CREATE SCHEMA empty_other AUTHORIZATION {owner}; \
                 REVOKE ALL ON SCHEMA empty_other FROM PUBLIC, {owner}; \
                 CREATE SCHEMA owner_default AUTHORIZATION {dep}; \
                 CREATE SCHEMA mine AUTHORIZATION {dep}; \
                 REVOKE CREATE ON SCHEMA mine FROM {dep}; \
                 DROP SCHEMA public; CREATE SCHEMA public AUTHORIZATION {owner}; \
                 GRANT USAGE ON SCHEMA app TO {reader}"
            ))
            .await
            .unwrap();
        // `plain` has no grants at all: a NULL ACL, the commonest schema on
        // a real target, which reconstruction must not turn into one with
        // the owner's entry materialized (finding on #688). `trimmed` is the
        // other edge: the owner gave up part of its own default, so its ACL
        // holds less than the entry the engine materializes, and a replay
        // that only adds would leave the scratch owner able to CREATE
        // (finding on #688). `mine` is the deployer's own schema with CREATE
        // revoked from itself: the engine answers CREATE false for an owner
        // under such an ACL, and the expected context after the plan's grants
        // must say the same, not "owner, so everything" (finding on #688).
        // `public` was dropped and recreated on the target, so it has a NULL
        // ACL where the scratch database's template `public` has explicit
        // entries; the reproduction must not keep the template's (finding on
        // #688).
        let schemas = [
            "app".to_owned(),
            "secret".to_owned(),
            "plain".to_owned(),
            "trimmed".to_owned(),
            "mine".to_owned(),
            "empty".to_owned(),
            "empty_other".to_owned(),
            "owner_default".to_owned(),
            "public".to_owned(),
            // A write-path extra the engine provides: not droppable, owned
            // by the bootstrap superuser, so the reproduction keeps the
            // engine's own and compares the deployer's privileges on it
            // alone — here taken away from PUBLIC on the target, which the
            // scratch default would otherwise still grant (finding on #688).
            "information_schema".to_owned(),
        ];
        // secret is unreadable to the deployer, so it is not an in-scope
        // schema for it; the reproduction covers only what the deployer sees.
        setup
            .execute(&format!("REVOKE ALL ON SCHEMA secret FROM PUBLIC; GRANT USAGE ON SCHEMA secret TO {dep} WITH GRANT OPTION"))
            .await
            .unwrap();

        let deployer_url = server
            .split_whitespace()
            .filter(|p| !p.starts_with("user=") && !p.starts_with("password="))
            .collect::<Vec<_>>()
            .join(" ");
        let mut planning = Conn::connect(
            Driver::Postgres,
            &format!("{deployer_url} dbname={target_db} user={dep} password=d"),
        )
        .await
        .unwrap();
        // The deployer, holding USAGE on `secret` with the option, granted it
        // on to the reader itself: an entry whose grantor is the deployer,
        // which only the deployer's own revoke takes back (finding on #688).
        planning
            .execute(&format!("GRANT USAGE ON SCHEMA secret TO {reader}"))
            .await
            .unwrap();
        assert_owner_schema(&mut planning, "empty", &dep, false).await;
        assert_owner_schema(&mut planning, "owner_default", &dep, true).await;
        assert_owner_create(&mut planning, "empty", &dep, false).await;
        assert_owner_create(&mut planning, "owner_default", &dep, true).await;
        let target = read(&mut planning, &schemas).await.unwrap();
        assert_eq!(target.principal.effective.raw(), dep);
        assert!(!target.principal.superuser);
        assert_eq!(
            target.schemas["empty"].acl,
            SchemaAcl::Explicit(Default::default())
        );
        assert_eq!(
            target.schemas["empty_other"].acl,
            SchemaAcl::Explicit(Default::default())
        );
        assert_eq!(target.schemas["owner_default"].acl, SchemaAcl::Default);
        assert_eq!(with_planned(target.clone(), &[]), target);

        // The deployer's login defaults: a quoted list, which must come back
        // from the reproduction as the same list and not as one element
        // spelled like it, and a compared setting outside the old shorter
        // whitelist (findings on #688).
        assert_eq!(
            target.settings.get("role:search_path").map(String::as_str),
            Some(r#""$user", public, "odd name""#),
            "{:?}",
            target.settings
        );
        assert_eq!(
            target
                .settings
                .get("role:default_text_search_config")
                .map(String::as_str),
            Some("pg_catalog.simple"),
            "{:?}",
            target.settings
        );
        // An empty list default is stored as empty text, which has no
        // spelling as an assignment; the reproduction must store the same
        // empty text, not `""` (finding on #688).
        assert_eq!(
            target
                .settings
                .get("role:restrict_nonsystem_relation_kind")
                .map(String::as_str),
            Some(""),
            "{:?}",
            target.settings
        );
        // A preload default is not compared, so it is not part of the
        // context and no reproduction replays it (DEC-3437.1).
        assert!(
            !target
                .settings
                .contains_key("role:session_preload_libraries"),
            "{:?}",
            target.settings
        );
        assert!(
            target.schemas["plain"].acl == SchemaAcl::Default,
            "{:?}",
            target.schemas["plain"]
        );
        assert!(
            target.schemas["public"].acl == SchemaAcl::Default,
            "{:?}",
            target.schemas["public"]
        );
        assert_eq!(target.schemas["public"].owner, owner.clone().into());
        assert!(!target.schemas["information_schema"].privileges["USAGE"]);
        assert!(!target.schemas["information_schema"].privileges["CREATE"]);
        assert_eq!(target.schemas["mine"].owner, dep.clone().into());
        assert!(target.schemas["mine"].privileges["USAGE"]);
        assert!(!target.schemas["mine"].privileges["CREATE"]);
        assert_eq!(
            schema_grants(&target.schemas["trimmed"])
                .get(&owner)
                .map(|grants| grants
                    .iter()
                    .map(|g| g.privilege.as_str())
                    .collect::<Vec<_>>()),
            Some(vec!["USAGE"]),
            "{:?}",
            target.schemas["trimmed"].acl
        );
        assert!(
            schema_grants(&target.schemas["secret"])[&reader]
                .iter()
                .any(|g| g.privilege == "USAGE" && g.grantor == dep.clone().into()),
            "{:?}",
            target.schemas["secret"].acl
        );

        // Reconstruct on scratch as the admin.
        let map = RoleMap::generate(&target, &[], &run_login, &format!("t{pid}"));
        // Every run-local name is a fresh pbps_role_ identifier, never a
        // production name.
        assert!(
            map.run_local_names()
                .iter()
                .all(|n| n.raw().starts_with("pbps_role_"))
        );
        assert!(
            !map.run_local_names()
                .iter()
                .any(|n| [dep.as_str(), owner.as_str(), reader.as_str()].contains(&n.raw()))
        );
        let mut scratch_admin =
            Conn::connect(Driver::Postgres, &format!("{server} dbname={scratch_db}"))
                .await
                .unwrap();
        reconstruct(&mut scratch_admin, &map, &target, &scratch_db)
            .await
            .unwrap();

        // The run login becomes the mapped deployer and reproduces the target.
        let mut run = Conn::connect(
            Driver::Postgres,
            &format!("{deployer_url} dbname={scratch_db} user={run_login} password=r"),
        )
        .await
        .unwrap();
        let mapped_deployer = map.deployer(&target).unwrap();
        run.execute(&format!(
            "SET ROLE {mapped_deployer}",
            // Preserve the original spelling in this SQL or comparison fixture.
            mapped_deployer = mapped_deployer.raw(),
        ))
        .await
        .unwrap();
        assert_owner_create(&mut run, "empty", mapped_deployer.raw(), false).await;
        assert_owner_create(&mut run, "owner_default", mapped_deployer.raw(), true).await;
        assert_owner_schema(&mut run, "empty", mapped_deployer.raw(), false).await;
        assert_owner_schema(&mut run, "owner_default", mapped_deployer.raw(), true).await;
        let differences = verify(&mut run, &map, &target, &schemas).await.unwrap();
        assert!(
            differences.is_empty(),
            "reproduction differed: {differences:?}"
        );
        // Mode-only negative: the deployer does not inherit empty_other's
        // owner. Default and explicit empty give identical effective answers
        // and have zero exploded grants, so only mode comparison can refuse.
        let actual = read(&mut run, &schemas).await.unwrap();
        let other_owner = actual.schemas["empty_other"].owner.raw();
        assert_owner_schema(&mut run, "empty_other", other_owner, false).await;
        scratch_admin
            .execute(&format!(
                "DROP SCHEMA empty_other; CREATE SCHEMA empty_other AUTHORIZATION {other_owner}",
                // Preserve the original spelling in this SQL or comparison fixture.
                other_owner = actual.schemas["empty_other"].owner.raw(),
            ))
            .await
            .unwrap();
        let wrong_mode = read(&mut run, &schemas).await.unwrap();
        assert_eq!(wrong_mode.principal, actual.principal);
        assert_eq!(
            wrong_mode.schemas["empty_other"].owner,
            actual.schemas["empty_other"].owner
        );
        assert_eq!(
            wrong_mode.schemas["empty_other"].privileges,
            actual.schemas["empty_other"].privileges
        );
        assert_owner_schema(&mut run, "empty_other", other_owner, true).await;
        assert_eq!(
            verify(&mut run, &map, &target, &schemas).await.unwrap(),
            vec!["schema:empty_other:acl"]
        );
        scratch_admin
            .execute(&format!(
                "REVOKE ALL ON SCHEMA empty_other FROM PUBLIC, {other_owner}"
            ))
            .await
            .unwrap();
        assert!(
            verify(&mut run, &map, &target, &schemas)
                .await
                .unwrap()
                .is_empty()
        );

        // The deployer's membership in `pg_read_all_settings` is reproduced as
        // membership in the real predefined role, not a clone of it, so the
        // mapped deployer sees the superuser-only settings the way the target
        // deployer does (finding on #688).
        assert!(target.roles.contains_key("pg_read_all_settings"));
        let visible = run
            .query(
                "SELECT count(*)::text AS n FROM pg_catalog.pg_settings \
                 WHERE name IN ('shared_preload_libraries', 'session_preload_libraries', 'dynamic_library_path')",
            )
            .await
            .unwrap()[0]
            .try_get::<&str>("n")
            .unwrap()
            .unwrap()
            .to_owned();
        assert_eq!(
            visible, "3",
            "the superuser-only settings are visible to the mapped deployer"
        );

        // Case 16 negative control: reading as the setup administrator (no
        // SET ROLE) does not reproduce the deployer — the principal differs.
        let admin_differences = verify(&mut scratch_admin, &map, &target, &schemas)
            .await
            .unwrap();
        assert!(
            admin_differences.contains(&"principal".to_owned()),
            "{admin_differences:?}"
        );

        // The plan's grants run as the reproduced deployer, not the
        // administrator (finding on #688). A revoke of what the deployer
        // itself granted takes on scratch only if reconstruction replayed
        // that grant under the mapped deployer: the reader's USAGE on
        // `secret`, granted by the deployer above, goes, the owner-granted
        // entries stay, and the reproduction matches what the plan is meant
        // to leave behind.
        let deployer_role = map.deployer(&target).unwrap();
        let usable = [PlannedGrant {
            role: reader.clone(),
            schema: "secret".into(),
            privilege: "USAGE".into(),
            revoke: true,
        }];
        let expected = with_planned(target.clone(), &usable);
        assert!(!schema_grants(&expected.schemas["secret"]).contains_key(&reader));
        assert!(expected.schemas["secret"].privileges["USAGE"]);
        apply_planned(&mut scratch_admin, &map, &deployer_role, &usable)
            .await
            .unwrap();
        let differences = verify(&mut run, &map, &expected, &schemas).await.unwrap();
        assert!(
            differences.is_empty(),
            "the deployer's own revoke did not reproduce: {differences:?}"
        );
        // One the deployer cannot make — CREATE on `app`, which it neither
        // owns nor holds the grant option for — is not an error on the
        // engine: holding some privilege on the schema, the grant is a
        // warning and a no-op. The reproduction then lacks what the plan
        // assumed, and verification refuses it, where the administrator
        // running the grant would have made it quietly succeed.
        assert!(!target.schemas["app"].privileges["CREATE"]);
        let unusable = [PlannedGrant {
            role: reader.clone(),
            schema: "app".into(),
            privilege: "CREATE".into(),
            revoke: false,
        }];
        apply_planned(&mut scratch_admin, &map, &deployer_role, &unusable)
            .await
            .unwrap();
        let after = read(&mut run, &schemas).await.unwrap();
        assert!(
            !after.schemas["app"].privileges["CREATE"],
            "a grant the deployer cannot make took effect"
        );
        let refused = verify(
            &mut run,
            &map,
            &with_planned(target.clone(), &unusable),
            &schemas,
        )
        .await
        .unwrap();
        assert!(
            refused.contains(&"schema:app:acl".to_owned()),
            "{refused:?}"
        );

        // Compare each projection against real statements on both engines'
        // sides. Include a no-op first REVOKE, owner self-grant from empty,
        // removal of the final grant, PUBLIC and repeated projection.
        let matrix_schemas = ["empty".to_owned(), "owner_default".to_owned()];
        let mut projected = read(&mut planning, &matrix_schemas).await.unwrap();
        let initial = projected.clone();
        let mut statements = Vec::new();
        for schema in &matrix_schemas {
            for (index, (role, revoke)) in [
                ("PUBLIC", true),
                (dep.as_str(), false),
                (dep.as_str(), true),
                ("PUBLIC", false),
                ("PUBLIC", true),
                (dep.as_str(), false),
            ]
            .into_iter()
            .enumerate()
            {
                let statement = PlannedGrant {
                    role: role.into(),
                    schema: schema.clone(),
                    privilege: "USAGE".into(),
                    revoke,
                };
                planning
                    .execute(&format!(
                        "{} USAGE ON SCHEMA {schema} {} {role}",
                        if revoke { "REVOKE" } else { "GRANT" },
                        if revoke { "FROM" } else { "TO" }
                    ))
                    .await
                    .unwrap();
                apply_planned(
                    &mut scratch_admin,
                    &map,
                    &mapped_deployer,
                    std::slice::from_ref(&statement),
                )
                .await
                .unwrap();
                projected = with_planned(projected, std::slice::from_ref(&statement));
                assert_eq!(
                    read(&mut planning, &matrix_schemas).await.unwrap(),
                    projected,
                    "{schema}/{index}"
                );
                assert_eq!(
                    verify(&mut run, &map, &projected, &matrix_schemas)
                        .await
                        .unwrap(),
                    Vec::<String>::new(),
                    "{schema}/{index}"
                );
                if schema == "empty" {
                    assert!(!projected.schemas[schema].privileges["CREATE"]);
                    if index == 1 {
                        assert!(projected.schemas[schema].privileges["USAGE"]);
                    }
                    if index == 2 {
                        assert_owner_schema(&mut planning, schema, &dep, false).await;
                    }
                }
                statements.push(statement);
            }
        }
        assert_eq!(with_planned(initial, &statements), projected);
        assert_eq!(with_planned(projected.clone(), &[]), projected);
        assert_owner_create(&mut run, "empty", mapped_deployer.raw(), false).await;
        assert_owner_create(&mut run, "owner_default", mapped_deployer.raw(), true).await;

        // A membership revoked on the target after qualification, one that
        // changes no schema answer (the deployer never inherited `owner`), is
        // still an authorization the reproduction has and the target no
        // longer does; requalification must name it (finding on #688).
        setup
            .execute(&format!("REVOKE {owner} FROM {dep}"))
            .await
            .unwrap();
        let narrowed = read(&mut planning, &schemas).await.unwrap();
        assert!(!narrowed.roles.contains_key(owner.as_str()));
        let stale = verify(&mut run, &map, &narrowed, &schemas).await.unwrap();
        assert!(stale.contains(&format!("role:{owner}:extra")), "{stale:?}");
        // And the other way: a role the target lists and the reproduction
        // lacks is named too (#2049).
        let mut widened = narrowed.clone();
        widened.roles.insert(
            "a_role_only_the_target_has".into(),
            widened.roles[reader.as_str()].clone(),
        );
        let absent = verify(&mut run, &map, &widened, &schemas).await.unwrap();
        assert!(
            absent.contains(&"role:a_role_only_the_target_has:absent".to_owned()),
            "{absent:?}"
        );

        run.execute("SET ROLE NONE").await.unwrap();
        planning.execute("SET ROLE NONE").await.unwrap();
        drop(planning);
        drop(setup);
        drop(run);
        drop(scratch_admin);
        for db in [&target_db, &scratch_db] {
            admin
                .execute(&format!("DROP DATABASE {db} WITH (FORCE)"))
                .await
                .unwrap();
        }
        for role in map.run_local_names() {
            admin
                .execute(&format!(
                    "DROP ROLE {role}",
                    // Preserve the original spelling in this SQL or comparison fixture.
                    role = role.raw(),
                ))
                .await
                .unwrap();
        }
        for role in [&run_login, &dep, &owner, &reader] {
            admin.execute(&format!("DROP ROLE {role}")).await.unwrap();
        }
        super::auth703::switchability_is_reproduced_independently().await;
    }
}

mod recon610_public {
    use super::*;
    use pbps_pg::resolver::authorization::{
        PlannedGrant, RoleMap, apply_planned, read, reconstruct, verify, with_planned,
    };

    #[tokio::test]
    #[ignore = "needs a live PostgreSQL; set PBPS_TEST_PG_DB (see scripts/live-tests-pg.sh)"]
    async fn scratch_reproduces_the_template_public_and_refuses_an_impossible_grant() {
        let server = std::env::var("PBPS_TEST_PG_DB").unwrap();
        let pid = std::process::id();
        let target_db = format!("pbps_pub_t_{pid}");
        let scratch_db = format!("pbps_pub_s_{pid}");
        let dep = format!("pbps_pdep_{pid}");
        let run_login = format!("pbps_prun_{pid}");
        let mut admin = Conn::connect(Driver::Postgres, &server).await.unwrap();
        for db in [&target_db, &scratch_db] {
            admin
                .execute(&format!(
                    "CREATE DATABASE {db} TEMPLATE template0 LC_COLLATE 'C' LC_CTYPE 'C'"
                ))
                .await
                .unwrap();
        }
        admin
            .execute(&format!(
                "CREATE ROLE {dep} LOGIN PASSWORD 'd'; CREATE ROLE {run_login} LOGIN PASSWORD 'r'"
            ))
            .await
            .unwrap();
        admin
            .execute(&format!("GRANT CONNECT ON DATABASE {target_db} TO {dep}"))
            .await
            .unwrap();
        let schemas = ["public".to_owned()];

        let deployer_url = server
            .split_whitespace()
            .filter(|p| !p.starts_with("user=") && !p.starts_with("password="))
            .collect::<Vec<_>>()
            .join(" ");
        let mut planning = Conn::connect(
            Driver::Postgres,
            &format!("{deployer_url} dbname={target_db} user={dep} password=d"),
        )
        .await
        .unwrap();
        // The default public schema: owned by pg_database_owner, USAGE to
        // PUBLIC, no CREATE for the deployer.
        let target = read(&mut planning, &schemas).await.unwrap();
        assert_eq!(target.schemas["public"].owner, "pg_database_owner".into());
        assert!(target.schemas["public"].privileges["USAGE"]);
        assert!(!target.schemas["public"].privileges["CREATE"]);
        assert!(schema_grants(&target.schemas["public"]).contains_key("PUBLIC"));

        let map = RoleMap::generate(&target, &[], &run_login, &format!("p{pid}"));
        let mut scratch_admin =
            Conn::connect(Driver::Postgres, &format!("{server} dbname={scratch_db}"))
                .await
                .unwrap();
        // Reusing the existing public schema must not fail on "already exists".
        reconstruct(&mut scratch_admin, &map, &target, &scratch_db)
            .await
            .unwrap();

        let mut run = Conn::connect(
            Driver::Postgres,
            &format!("{deployer_url} dbname={scratch_db} user={run_login} password=r"),
        )
        .await
        .unwrap();
        let deployer_role = map.deployer(&target).unwrap();
        run.execute(&format!(
            "SET ROLE \"{deployer_role}\"",
            // Preserve the original spelling in this SQL or comparison fixture.
            deployer_role = deployer_role.raw(),
        ))
        .await
        .unwrap();
        assert!(
            verify(&mut run, &map, &target, &schemas)
                .await
                .unwrap()
                .is_empty(),
            "public schema not reproduced"
        );

        // A planned CREATE grant the deployer cannot make: it neither owns
        // `public` nor holds the grant option, so run as the reproduced
        // deployer (finding on #688) the grant is a warning and a no-op on
        // the engine, not the administrator's silent success. The expected
        // post-plan context has CREATE, the reproduction does not, and
        // verifying against the expectation refuses it.
        let planned = [PlannedGrant {
            role: dep.clone(),
            schema: "public".into(),
            privilege: "CREATE".into(),
            revoke: false,
        }];
        let expected = with_planned(target.clone(), &planned);
        assert!(expected.schemas["public"].privileges["CREATE"]);
        apply_planned(&mut scratch_admin, &map, &deployer_role, &planned)
            .await
            .unwrap();
        let after = read(&mut run, &schemas).await.unwrap();
        assert!(
            !after.schemas["public"].privileges["CREATE"],
            "a grant the deployer cannot make took effect"
        );
        let refused = verify(&mut run, &map, &expected, &schemas).await.unwrap();
        assert!(
            refused.contains(&"schema:public:acl".to_owned()),
            "{refused:?}"
        );

        drop(planning);
        drop(run);
        drop(scratch_admin);
        for db in [&target_db, &scratch_db] {
            admin
                .execute(&format!("DROP DATABASE {db} WITH (FORCE)"))
                .await
                .unwrap();
        }
        for role in map.run_local_names() {
            admin
                .execute(&format!(
                    "DROP ROLE IF EXISTS \"{role}\"",
                    // Preserve the original spelling in this SQL or comparison fixture.
                    role = role.raw(),
                ))
                .await
                .unwrap();
        }
        for role in [&run_login, &dep] {
            admin.execute(&format!("DROP ROLE {role}")).await.unwrap();
        }
    }
}

mod recon610_super {
    use super::*;
    use pbps_pg::resolver::authorization::{
        PlannedGrant, RoleMap, apply_planned, read, reconstruct, verify, with_planned,
    };

    #[tokio::test]
    #[ignore = "needs a live PostgreSQL; set PBPS_TEST_PG_DB (see scripts/live-tests-pg.sh)"]
    async fn a_superuser_deployer_on_the_default_database_reproduces_public_owner() {
        // Mirrors the root-fixture qualify test: the deployer is a superuser
        // reading the default database's public schema, owned by
        // pg_database_owner.
        // Its run login can act as the reproduced superuser deployer, so no
        // ledger of this binary may be live while it exists (#1097).
        let _alone = crate::superuser_login().await;
        let server = std::env::var("PBPS_TEST_PG_DB").unwrap();
        let pid = std::process::id();
        let scratch_db = format!("pbps_super_s_{pid}");
        let run_login = format!("pbps_srun_{pid}");
        let mut admin = Conn::connect(Driver::Postgres, &server).await.unwrap();
        admin
            .execute(&format!(
                "CREATE DATABASE {scratch_db} TEMPLATE template0 LC_COLLATE 'C' LC_CTYPE 'C'"
            ))
            .await
            .unwrap();
        admin
            .execute(&format!("CREATE ROLE {run_login} LOGIN PASSWORD 'r'"))
            .await
            .unwrap();

        // Read as the superuser (the server's own admin user), against the
        // database the connection string names. A second schema nobody has
        // granted anything on: its ACL is NULL, and the plan's first grant on
        // it is the case where the engine materializes the owner's entries.
        let fresh = format!("pbps_fresh_{pid}");
        admin
            .execute(&format!("CREATE SCHEMA {fresh}"))
            .await
            .unwrap();
        let schemas = ["public".to_owned(), fresh.clone()];
        let mut planning = Conn::connect(Driver::Postgres, &server).await.unwrap();
        let target = read(&mut planning, &schemas).await.unwrap();
        assert!(target.principal.superuser);
        assert_eq!(target.schemas["public"].owner, "pg_database_owner".into());
        assert!(target.schemas[&fresh].acl == SchemaAcl::Default);

        let planned = [PlannedGrant {
            role: "PUBLIC".into(),
            schema: fresh.clone(),
            privilege: "USAGE".into(),
            revoke: false,
        }];
        let map = RoleMap::generate(&target, &planned, &run_login, &format!("s{pid}"));
        let mut scratch_admin =
            Conn::connect(Driver::Postgres, &format!("{server} dbname={scratch_db}"))
                .await
                .unwrap();
        reconstruct(&mut scratch_admin, &map, &target, &scratch_db)
            .await
            .unwrap();

        let mut run = Conn::connect(
            Driver::Postgres,
            &format!(
                "{} dbname={scratch_db} user={run_login} password=r",
                server
                    .split_whitespace()
                    .filter(|p| !p.starts_with("user=") && !p.starts_with("password="))
                    .collect::<Vec<_>>()
                    .join(" ")
            ),
        )
        .await
        .unwrap();
        let deployer = map.deployer(&target).unwrap();
        run.execute(&format!(
            "SET ROLE \"{deployer}\"",
            // Preserve the original spelling in this SQL or comparison fixture.
            deployer = deployer.raw(),
        ))
        .await
        .unwrap();
        let differences = verify(&mut run, &map, &target, &schemas).await.unwrap();
        assert!(
            differences.is_empty(),
            "public owner not reproduced for a superuser deployer: {differences:?}"
        );
        // The plan's first grant on the fresh schema, run as the reproduced
        // deployer, materializes the owner's entries on scratch as it would on
        // the target; the expected context carries them too (finding on #688).
        apply_planned(&mut scratch_admin, &map, &deployer, &planned)
            .await
            .unwrap();
        let expected = with_planned(target.clone(), &planned);
        assert!(schema_grants(&expected.schemas[&fresh]).contains_key("PUBLIC"));
        let after = verify(&mut run, &map, &expected, &schemas).await.unwrap();
        assert!(
            after.is_empty(),
            "a first grant on a default ACL did not reproduce: {after:?}"
        );

        // A closure that differs from the target's is refused for a superuser
        // as for anyone, although a superuser's answers do not depend on it:
        // the reproduction has a role the target no longer lists, and lacks
        // one the target has (#2049).
        let mut narrowed = expected.clone();
        let dropped = narrowed
            .roles
            .keys()
            .find(|role| **role != target.principal.effective && !role.raw().starts_with("pg_"))
            .cloned()
            .expect("the run login is in a superuser's closure");
        narrowed.roles.remove(&dropped);
        let extra = verify(&mut run, &map, &narrowed, &schemas).await.unwrap();
        assert_eq!(
            extra,
            [format!(
                "role:{dropped}:extra",
                // Preserve the original spelling in this SQL or comparison fixture.
                dropped = dropped.raw(),
            )],
            "{extra:?}"
        );
        let mut widened = expected.clone();
        widened.roles.insert(
            "a_role_only_the_target_has".into(),
            widened.roles[&dropped].clone(),
        );
        let absent = verify(&mut run, &map, &widened, &schemas).await.unwrap();
        assert_eq!(
            absent,
            ["role:a_role_only_the_target_has:absent".to_owned()],
            "{absent:?}"
        );

        drop(planning);
        drop(run);
        drop(scratch_admin);
        admin
            .execute(&format!("DROP SCHEMA {fresh}"))
            .await
            .unwrap();
        admin
            .execute(&format!("DROP DATABASE {scratch_db} WITH (FORCE)"))
            .await
            .unwrap();
        for role in map.run_local_names() {
            admin
                .execute(&format!(
                    "DROP ROLE IF EXISTS \"{role}\"",
                    // Preserve the original spelling in this SQL or comparison fixture.
                    role = role.raw(),
                ))
                .await
                .unwrap();
        }
        admin
            .execute(&format!("DROP ROLE {run_login}"))
            .await
            .unwrap();
    }
}

/// The run's role reproduction is sent in batches (#2049): a batch is one
/// implicit transaction, so what a failure leaves and what cleanup reaches
/// are measured here on a real server, on the scratch cluster that only the
/// resolver's runs use.
mod recon2049 {
    use super::*;
    use pbps_db::resolver::environment::DeploymentPrincipal;
    use pbps_pg::resolver::ROLE_BATCH;
    use pbps_pg::resolver::authorization::{
        AuthorizationContext, RoleAttributes, RoleMap, reconstruct,
    };
    use std::collections::BTreeMap;

    /// More than two batches, so a failure in the second leaves the first
    /// behind.
    const ROLES: usize = ROLE_BATCH * 2 + 100;

    fn server() -> String {
        std::env::var("PBPS_TEST_PG_SCRATCH_DB").unwrap()
    }

    /// A target whose deployer reaches `ROLES` roles, none of which exist on
    /// the server the reproduction runs on.
    fn context() -> AuthorizationContext {
        let attributes = RoleAttributes {
            superuser: false,
            inherit: true,
            bypass_rls: false,
            can_set: true,
            inherits: true,
        };
        AuthorizationContext {
            principal: DeploymentPrincipal {
                login: "dep".into(),
                effective: "dep".into(),
                superuser: false,
            },
            schemas: BTreeMap::new(),
            roles: (0..ROLES)
                .map(|i| (format!("crowd_{i:05}").into(), attributes.clone()))
                .collect(),
            settings: BTreeMap::new(),
        }
    }

    /// Whether one of these tests holds the scratch cluster: the third fills
    /// its lock table, which would turn the others' batches into smaller ones.
    /// A flag and a sleep, not a guard held across an await.
    static BUSY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

    struct Alone;

    impl Drop for Alone {
        fn drop(&mut self) {
            BUSY.store(false, std::sync::atomic::Ordering::SeqCst);
        }
    }

    async fn alone() -> Alone {
        use std::sync::atomic::Ordering::SeqCst;
        while BUSY.compare_exchange(false, true, SeqCst, SeqCst).is_err() {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        Alone
    }

    /// How many of `names` exist on the server.
    async fn existing(admin: &mut Conn, names: &[pbps_model::RoleName]) -> usize {
        let list = names
            .iter()
            .map(|name| format!("'{}'", name.raw()))
            .collect::<Vec<_>>()
            .join(", ");
        let rows = admin
            .query(&format!(
                "SELECT count(*)::bigint FROM pg_roles WHERE rolname IN ({list})"
            ))
            .await
            .unwrap();
        rows[0].try_get_at::<i64>(0).unwrap().unwrap() as usize
    }

    #[tokio::test]
    #[ignore = "needs a live PostgreSQL; set PBPS_TEST_PG_SCRATCH_DB (see scripts/live-tests-pg.sh)"]
    async fn a_reproduction_that_fails_partway_names_the_failing_role_and_leaves_none_after_cleanup()
     {
        let _alone = alone().await;
        let pid = std::process::id();
        let run_login = format!("pbps_r2049a_login_{pid}");
        let mut admin = Conn::connect(Driver::Postgres, &server()).await.unwrap();
        admin
            .execute(&format!("CREATE ROLE {run_login} LOGIN"))
            .await
            .unwrap();
        let map = RoleMap::generate(&context(), &[], &run_login, &format!("a{pid}"));
        let names = map.run_local_names();
        assert_eq!(names.len(), ROLES + 1);
        // The role in the middle of the second batch is already taken, as a
        // name on a shared server can be.
        let taken = names[ROLE_BATCH + ROLE_BATCH / 2].clone();
        admin
            .execute(&format!(
                "CREATE ROLE \"{taken}\"",
                // Preserve the original spelling in this SQL or comparison fixture.
                taken = taken.raw(),
            ))
            .await
            .unwrap();
        let outcome = reconstruct(&mut admin, &map, &context(), "pbps_test").await;
        let error = outcome.expect_err("a taken name is refused").to_string();
        let left = existing(&mut admin, &names).await;
        let dropped = pbps_pg::resolver::drop_roles(&mut admin, &names).await;
        let after = existing(&mut admin, &names).await;
        admin
            .execute(&format!("DROP ROLE {run_login}"))
            .await
            .unwrap();
        // The engine's own sentence for the statement that failed, naming the
        // role: a batch does not swallow or rewrite it.
        assert!(
            error.contains(taken.raw()) && error.contains("already exists"),
            "{error}"
        );
        // The first batch was committed, so it is there to be dropped; the
        // second ran as one transaction and left only the name that was
        // already taken, so no role is half-made.
        assert_eq!(left, ROLE_BATCH + 1, "the first batch and the taken name");
        // Cleanup reaches every recorded name, whatever batch it was in.
        assert!(dropped.is_empty(), "{dropped:?}");
        assert_eq!(after, 0, "no run-local role is left");
    }

    #[tokio::test]
    #[ignore = "needs a live PostgreSQL; set PBPS_TEST_PG_SCRATCH_DB (see scripts/live-tests-pg.sh)"]
    async fn cleanup_names_exactly_the_role_that_cannot_be_dropped_and_drops_the_rest() {
        let _alone = alone().await;
        let pid = std::process::id();
        let run_login = format!("pbps_r2049b_login_{pid}");
        let table = format!("pbps_r2049b_t_{pid}");
        let mut admin = Conn::connect(Driver::Postgres, &server()).await.unwrap();
        admin
            .execute(&format!("CREATE ROLE {run_login} LOGIN"))
            .await
            .unwrap();
        let map = RoleMap::generate(&context(), &[], &run_login, &format!("b{pid}"));
        let names = map.run_local_names();
        reconstruct(&mut admin, &map, &context(), "pbps_test")
            .await
            .unwrap();
        let made = existing(&mut admin, &names).await;
        // One role in the second batch owns something, so dropping it fails
        // and takes its whole batch with it.
        let owner = names[ROLE_BATCH + 7].clone();
        admin
            .execute(&format!(
                "CREATE TABLE public.{table} (c int); ALTER TABLE public.{table} OWNER TO \"{owner}\"",
                // Preserve the original spelling in this SQL or comparison fixture.
                owner = owner.raw(),
            ))
            .await
            .unwrap();
        let failed = pbps_pg::resolver::drop_roles(&mut admin, &names).await;
        let left = existing(&mut admin, &names).await;
        // Negative control: once it owns nothing it goes, and so does the run.
        admin
            .execute(&format!("DROP TABLE public.{table}"))
            .await
            .unwrap();
        let again = pbps_pg::resolver::drop_roles(&mut admin, &names).await;
        let after = existing(&mut admin, &names).await;
        admin
            .execute(&format!("DROP ROLE {run_login}"))
            .await
            .unwrap();
        assert_eq!(made, ROLES + 1, "every mapped role was created");
        // Each drop is independent: the one that cannot go is named, and the
        // others in its batch, which the batch rolled back, are dropped one
        // at a time.
        assert_eq!(failed, [owner]);
        assert_eq!(left, 1, "only the role that owns a table is left");
        assert!(again.is_empty(), "{again:?}");
        assert_eq!(after, 0);
    }

    #[tokio::test]
    #[ignore = "needs a live PostgreSQL; set PBPS_TEST_PG_SCRATCH_DB (see scripts/live-tests-pg.sh)"]
    async fn a_batch_the_shared_lock_table_cannot_hold_is_sent_in_halves() {
        let _alone = alone().await;
        let pid = std::process::id();
        let run_login = format!("pbps_r2049c_login_{pid}");
        let mut admin = Conn::connect(Driver::Postgres, &server()).await.unwrap();
        let mut holder = Conn::connect(Driver::Postgres, &server()).await.unwrap();
        admin
            .execute(&format!("CREATE ROLE {run_login} LOGIN"))
            .await
            .unwrap();
        // A session-level advisory lock takes one entry of the shared lock
        // table, the table a role's creation takes one from until it commits.
        // Take them until the table is full, to learn how many it gives out
        // (more than the nominal 6400: it has slack), then leave 100 free.
        let mut taken = 0_i64;
        let held = loop {
            match holder
                .query(&format!(
                    "SELECT count(*)::bigint FROM \
                       (SELECT pg_advisory_lock(g) FROM generate_series({}, {}) g) s",
                    taken,
                    taken + 999
                ))
                .await
            {
                Ok(_) => taken += 1000,
                Err(error) => {
                    assert_eq!(
                        error.server_error_code().as_deref(),
                        Some("53200"),
                        "{error}"
                    );
                    let rows = holder
                        .query(
                            "SELECT count(*)::bigint FROM pg_locks \
                             WHERE locktype = 'advisory' AND pid = pg_backend_pid()",
                        )
                        .await
                        .unwrap();
                    break rows[0].try_get_at::<i64>(0).unwrap().unwrap();
                }
            }
        };
        holder
            .query("SELECT pg_advisory_unlock_all()")
            .await
            .unwrap();
        holder
            .query(&format!(
                "SELECT count(*)::bigint FROM \
                   (SELECT pg_advisory_lock(g) FROM generate_series(1, {}) g) s",
                held - 100
            ))
            .await
            .unwrap();

        let map = RoleMap::generate(&context(), &[], &run_login, &format!("c{pid}"));
        let names = map.run_local_names();
        // Control: a full batch does not fit now, so the run below is not
        // sent in halves for nothing.
        let probe = (0..ROLE_BATCH)
            .map(|i| format!("CREATE ROLE pbps_r2049c_probe_{pid}_{i}"))
            .collect::<Vec<_>>()
            .join(";\n");
        let refused = admin.execute(&probe).await;
        let outcome = reconstruct(&mut admin, &map, &context(), "pbps_test").await;
        holder
            .query("SELECT pg_advisory_unlock_all()")
            .await
            .unwrap();
        drop(holder);
        let made = existing(&mut admin, &names).await;
        let dropped = pbps_pg::resolver::drop_roles(&mut admin, &names).await;
        admin
            .execute(&format!("DROP ROLE {run_login}"))
            .await
            .unwrap();
        let refused = refused.expect_err("a full batch needs more locks than are free");
        assert_eq!(
            refused.server_error_code().as_deref(),
            Some("53200"),
            "{refused}"
        );
        outcome.expect("the batches shrink to what the lock table holds");
        assert_eq!(made, ROLES + 1, "every mapped role was created");
        assert!(dropped.is_empty(), "{dropped:?}");
    }
}
