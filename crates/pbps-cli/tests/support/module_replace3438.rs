//! #3438: an edited function or procedure is replaced where it stands when the
//! selected resolver's scratch accepted the replace, and is rebuilt otherwise.
//! `pbps-pg`'s `replace3438` holds the engine facts; these run the commands.
//! Both pinned engines, each over a Docker scratch of its own image.

use super::rehearsal1671::{Project, Resolver};
use super::type_refs::{leave_with_untrusted_role, opt_in};
use super::{Demo, OwnDatabase};
use super::{on_server, stderr, stdout, succeeds, text_of};

/// Replaces `from` with `to` in the one declaration that holds it.
fn edit(project: &Project, from: &str, to: &str) {
    let mut found = 0;
    for entry in std::fs::read_dir(project.d.dir.join("schema")).unwrap() {
        let path = entry.unwrap().path();
        let text = std::fs::read_to_string(&path).unwrap();
        if text.contains(from) {
            assert_eq!(text.matches(from).count(), 1, "{from}");
            std::fs::write(&path, text.replace(from, to)).unwrap();
            found += 1;
        }
    }
    assert_eq!(found, 1, "{from}");
}

fn oid(project: &Project, signature: &str) -> String {
    text_of(
        project.connection(),
        &format!("SELECT '{signature}'::pg_catalog.regprocedure::oid::text"),
    )
}

fn source(project: &Project, signature: &str) -> String {
    text_of(
        project.connection(),
        &format!("SELECT pg_catalog.pg_get_functiondef('{signature}'::pg_catalog.regprocedure)"),
    )
}

/// Every free way of being depended on beside the grants and the tie.
const FREE: &str = "
    CREATE SCHEMA app;
    CREATE FUNCTION app.f(x integer) RETURNS integer LANGUAGE sql IMMUTABLE AS 'SELECT x + 100';
    CREATE TABLE app.t(x integer DEFAULT app.f(1), y integer);
    CREATE VIEW app.v AS SELECT app.f(y) AS fy FROM app.t;
    CREATE FUNCTION app.g(x integer) RETURNS integer LANGUAGE sql
        BEGIN ATOMIC SELECT app.f(x); END;
    CREATE PROCEDURE app.p(x integer) LANGUAGE sql AS 'SELECT x + 200';
    ALTER FUNCTION app.f(integer) DEPENDS ON EXTENSION plpgsql;
    REVOKE EXECUTE ON FUNCTION app.f(integer) FROM PUBLIC;
    REVOKE EXECUTE ON PROCEDURE app.p(integer) FROM PUBLIC;
";

fn replaced_in_place(server: &str, image: &str, engine: &str) {
    let project = Project::new(server, &format!("replace3438{engine}"), FREE);
    edit(&project, "x + 100", "x + 101");
    edit(&project, "x + 200", "x + 201");

    // With nothing to prove it the edit is the rebuild it has always been,
    // and a rebuild is refused over the tie no declaration holds.
    succeeds(project.d.run(&["plan"]));
    project.d.commit();
    let rebuild_refused = |extra: &[&str]| {
        let mut args = vec!["plan", "--env", "prod"];
        args.extend_from_slice(extra);
        let refused = project.run(&args);
        assert_ne!(super::code(&refused), 0, "{}", stdout(&refused));
        assert!(
            stderr(&refused).contains("DEPENDS ON EXTENSION` tie, which a `DROP` destroys"),
            "{}",
            stderr(&refused)
        );
    };
    rebuild_refused(&[]);
    project.select(Resolver::Docker(image));
    rebuild_refused(&["--no-rehearse"]);

    let before = (
        oid(&project, "app.f(integer)"),
        oid(&project, "app.p(integer)"),
    );
    let (plan, printed) = project.plan("replaced", &[]);
    assert!(printed.contains("restate function"), "{printed}");
    assert!(printed.contains("restate procedure"), "{printed}");
    assert!(printed.contains("2 change(s)"), "{printed}");
    assert!(!printed.contains("drop and create"), "{printed}");
    assert!(!printed.contains("plan.module-"), "{printed}");
    succeeds(project.apply(&plan, &[]));

    assert_eq!(
        (
            oid(&project, "app.f(integer)"),
            oid(&project, "app.p(integer)")
        ),
        before
    );
    assert!(source(&project, "app.f(integer)").contains("x + 101"));
    assert!(source(&project, "app.p(integer)").contains("x + 201"));
    assert_eq!(
        text_of(
            project.connection(),
            "SELECT pg_catalog.count(*)::text
               FROM pg_catalog.pg_proc p, pg_catalog.aclexplode(p.proacl) a
              WHERE p.oid IN ('app.f(integer)'::pg_catalog.regprocedure,
                              'app.p(integer)'::pg_catalog.regprocedure)
                AND a.grantee = 0",
        ),
        "0"
    );
    assert_eq!(
        text_of(
            project.connection(),
            "SELECT pg_catalog.count(*)::text FROM pg_catalog.pg_depend
              WHERE objid = 'app.f(integer)'::pg_catalog.regprocedure AND deptype = 'x'",
        ),
        "1"
    );
    project.in_sync();
}

/// A CHECK keeps what the old body computed, so a function it already calls is
/// rebuilt; one the same plan adds is put on after the replace and judges the
/// rows with the new body.
fn a_check_added_with_the_edit(server: &str, image: &str, engine: &str) {
    let project = Project::new(
        server,
        &format!("replace3438check{engine}"),
        "CREATE SCHEMA app;
         CREATE FUNCTION app.f(x integer) RETURNS integer LANGUAGE sql IMMUTABLE
             SET search_path = pg_catalog, pg_temp AS 'SELECT x + 100';
         CREATE TABLE app.t(x integer);
         INSERT INTO app.t VALUES (1);",
    );
    project.select(Resolver::Docker(image));
    edit(&project, "x + 100", "x - 100");
    let table = project.d.dir.join("schema/app.t.yml");
    let text = std::fs::read_to_string(&table).unwrap();
    std::fs::write(&table, format!("{text}checks:\n  c_t: app.f(x) > 0\n")).unwrap();
    let (plan, printed) = project.plan("check", &[]);
    assert!(printed.contains("restate function"), "{printed}");
    // The row satisfies the old body and not the new one.
    let refused = project.apply(&plan, &[]);
    assert_ne!(super::code(&refused), 0, "{}", stdout(&refused));
    assert!(stderr(&refused).contains("c_t"), "{}", stderr(&refused));
    assert!(source(&project, "app.f(integer)").contains("x + 100"));

    // This one satisfies both, the old body being what the pre-flight asks.
    on_server(project.connection(), "UPDATE app.t SET x = 200");
    succeeds(project.apply(&plan, &[]));
    assert!(source(&project, "app.f(integer)").contains("x - 100"));
    project.in_sync();
}

fn kept_rebuilds(server: &str, image: &str, engine: &str) {
    let project = Project::new(
        server,
        &format!("replace3438kept{engine}"),
        "CREATE SCHEMA app;
         CREATE FUNCTION app.typed() RETURNS smallint LANGUAGE sql AS 'SELECT 300';
         CREATE FUNCTION app.many() RETURNS SETOF integer LANGUAGE sql ROWS 10 AS 'SELECT 400';
         CREATE FUNCTION app.plain() RETURNS integer LANGUAGE sql AS 'SELECT 500';
         CREATE VIEW app.v AS SELECT 700 AS one;
         CREATE FUNCTION app.over() RETURNS integer LANGUAGE sql
             BEGIN ATOMIC SELECT one FROM app.v; END;",
    );
    project.select(Resolver::Docker(image));
    edit(&project, "RETURNS smallint", "RETURNS bigint");
    edit(&project, "SELECT 400", "SELECT 401");
    edit(&project, "SELECT 500", "SELECT 501");
    // The view is rebuilt, so the routine that reads it goes down with it,
    // although the scratch accepted its replace.
    edit(&project, "700", "701");
    edit(&project, "SELECT v.one", "SELECT v.one + 1");
    let (plan, printed) = project.plan("kept", &[]);
    assert_eq!(
        printed.matches("drop and create function").count(),
        2,
        "{printed}"
    );
    assert_eq!(printed.matches("restate function").count(), 1, "{printed}");
    assert!(
        printed.contains("`app.typed()` is dropped and created again: a scratch holding"),
        "{printed}"
    );
    assert!(printed.contains("cannot change return type"), "{printed}");
    assert!(
        printed.contains("`app.many()` is dropped and created again: it has a `ROWS` estimate"),
        "{printed}"
    );
    assert!(
        printed.contains("`app.over()` is dropped and created again: another change of this plan"),
        "{printed}"
    );
    succeeds(project.apply(&plan, &[]));
    project.in_sync();
}

/// What the plan proved of the target is asked again under the lock.
fn the_target_is_asked_again(server: &str, image: &str, engine: &str, staged: bool) {
    let slug = if staged { "staged" } else { "moved" };
    let project = Project::new(
        server,
        &format!("replace3438{slug}{engine}"),
        "CREATE SCHEMA app;
         CREATE FUNCTION app.f(x integer) RETURNS integer LANGUAGE sql IMMUTABLE AS 'SELECT x + 600';
         CREATE TABLE app.t(y integer);
         CREATE STATISTICS app.s ON (app.f(y)) FROM app.t;
         CREATE FUNCTION app.f(x bigint) RETURNS integer LANGUAGE sql IMMUTABLE AS 'SELECT 700';",
    );
    project.select(Resolver::Docker(image));
    edit(&project, "x + 600", "x + 601");
    let flags: &[&str] = if staged { &["--staged"] } else { &[] };
    let (plan, printed) = project.plan("moved", flags);
    assert!(printed.contains("restate function"), "{printed}");
    assert!(
        printed.contains("plan.module-replaced-analyze") && printed.contains("`ANALYZE`"),
        "{printed}"
    );

    // Not held by the model, so only the replace's own question can see it.
    on_server(
        project.connection(),
        "CREATE MATERIALIZED VIEW app.m AS SELECT app.f(1) AS one",
    );
    let refused = project.apply(&plan, flags);
    assert_ne!(super::code(&refused), 0, "{}", stdout(&refused));
    let said = format!("{}{}", stdout(&refused), stderr(&refused));
    assert!(said.contains("materialized view app.m"), "{said}");
    assert!(source(&project, "app.f(integer)").contains("x + 600"));

    on_server(project.connection(), "DROP MATERIALIZED VIEW app.m");
    // A plan edited by hand passes admission, so the statement is asked about
    // once it has run. Each edit is one `CREATE OR REPLACE` accepts: it
    // declares a signature no routine of the name has, or a sibling's.
    let text = std::fs::read_to_string(&plan).unwrap();
    for (from, to, expected) in [
        (
            "(x integer)",
            "(x smallint)",
            "it creates a second routine beside it",
        ),
        ("(x integer)", "(x bigint)", "it rewrites another overload"),
    ] {
        assert_eq!(text.matches(from).count(), 1, "{from}: {text}");
        let forged = plan.with_file_name("forged.json");
        std::fs::write(&forged, text.replace(from, to)).unwrap();
        let refused = project.apply(&forged, flags);
        assert_ne!(super::code(&refused), 0, "{to}: {}", stdout(&refused));
        assert!(
            stderr(&refused).contains(expected),
            "{to}: {}{}",
            stdout(&refused),
            stderr(&refused)
        );
        assert_eq!(
            text_of(
                project.connection(),
                "SELECT pg_catalog.count(*)::text FROM pg_catalog.pg_proc
                  WHERE proname = 'f' AND pronamespace = 'app'::pg_catalog.regnamespace",
            ),
            "2"
        );
        assert!(source(&project, "app.f(integer)").contains("x + 600"));
        assert!(source(&project, "app.f(bigint)").contains("SELECT 700"));
    }
    let before = oid(&project, "app.f(integer)");
    succeeds(project.apply(&plan, flags));
    assert_eq!(oid(&project, "app.f(integer)"), before);
    assert!(source(&project, "app.f(integer)").contains("x + 601"));
}

/// The scratch refuses a body that uses what depends on the routine; a saved
/// plan edited by hand is held to the same rule once the statement has run.
///
/// The caller arrives after the plan: one that was there when it was made
/// puts an ordering proof over the plan's statements, which refuses the edit
/// before any of them runs.
fn a_cycle_is_refused_at_apply(server: &str, image: &str, engine: &str, staged: bool) {
    let slug = if staged { "stagedcycle" } else { "cycle" };
    let project = Project::new(
        server,
        &format!("replace3438{slug}{engine}"),
        "CREATE SCHEMA app;
         CREATE FUNCTION app.f(x integer) RETURNS integer LANGUAGE sql IMMUTABLE
             AS 'SELECT x + 600';",
    );
    project.select(Resolver::Docker(image));
    edit(&project, "x + 600", "x + 601");
    let flags: &[&str] = if staged { &["--staged"] } else { &[] };
    let (plan, printed) = project.plan("cycle", flags);
    assert!(printed.contains("restate function"), "{printed}");
    // A caller, and a routine that needs `app.f` only through the default of a
    // domain it casts to.
    on_server(
        project.connection(),
        "CREATE FUNCTION app.calls(n integer) RETURNS integer LANGUAGE sql
             BEGIN ATOMIC SELECT app.f(n); END;
         CREATE DOMAIN app.defaulted AS integer DEFAULT app.f(1);
         CREATE FUNCTION app.casts() RETURNS integer LANGUAGE sql
             BEGIN ATOMIC SELECT (1::app.defaulted)::integer; END",
    );

    let text = std::fs::read_to_string(&plan).unwrap();
    let written = "AS $function$SELECT x + 601$function$";
    assert_eq!(text.matches(written).count(), 1, "{text}");
    // Each body closes a cycle; the last carries a second statement after the
    // declaration, which the one-command executor refuses before it runs.
    for (body, expected) in [
        (
            "BEGIN ATOMIC SELECT app.calls(x) + 601; END",
            "the new body uses what already depends on it",
        ),
        (
            "BEGIN ATOMIC SELECT app.casts() + 601; END",
            "the new body uses what already depends on it",
        ),
        (
            "AS $function$SELECT x + 601$function$; CREATE TABLE app.leak(i integer)",
            "multiple commands",
        ),
    ] {
        let forged = plan.with_file_name("forged.json");
        std::fs::write(&forged, text.replace(written, body)).unwrap();
        let refused = project.apply(&forged, flags);
        assert_ne!(super::code(&refused), 0, "{body}: {}", stdout(&refused));
        assert!(
            stderr(&refused).contains(expected),
            "{body}: {}{}",
            stdout(&refused),
            stderr(&refused)
        );
    }
    assert_eq!(
        text_of(
            project.connection(),
            "SELECT (pg_catalog.to_regclass('app.leak') IS NULL)::text",
        ),
        "true"
    );
    assert!(source(&project, "app.f(integer)").contains("x + 600"));
    succeeds(project.apply(&plan, flags));
    assert!(source(&project, "app.f(integer)").contains("x + 601"));
}

/// A scratch runs the recorded schema's SQL, a type's input routine included,
/// so a plan whose routine still awaits review is asked nothing (DEC-2181.2).
///
/// The scratch is a listener that only counts who calls, so that "asked
/// nothing" is observed and not inferred. The fixture is DEC-2181.2's: a column
/// of an unmanaged domain added in front of `id` under a kept view makes the
/// resolver required, which the pending review then refuses.
fn a_pending_type_review_is_proved_nothing(server: &str, _image: &str, engine: &str) {
    let own = OwnDatabase::new(server, &format!("replace3438review{engine}"));
    let db = own.connection();
    on_server(
        db,
        "CREATE SCHEMA app;
         CREATE FUNCTION app.root(varchar) RETURNS boolean LANGUAGE plpgsql
             SET search_path = pg_catalog AS $$ BEGIN RETURN lower($1) = 'x'; END $$;
         CREATE DOMAIN app.checked AS varchar CHECK (app.root(VALUE));",
    );
    let d = Demo::new(&format!("replace3438-review-{engine}"));
    d.keyed(db);
    let id = "  id: {type: integer, nullable: false}\n";
    let table = |columns: &str| {
        d.table(&format!(
            "table: app.t\ncolumns:\n{columns}primary_key: [id]\n"
        ));
    };
    let routine = |body: u32| {
        std::fs::write(
            d.dir.join("schema/f.yml"),
            format!(
                "function: app.f()\ndefinition: |\n  () RETURNS integer LANGUAGE sql AS 'SELECT {body}'\n"
            ),
        )
        .unwrap();
    };
    table(id);
    routine(600);
    std::fs::write(
        d.dir.join("schema/v.yml"),
        "view: app.v\ndefinition: SELECT id FROM app.t\n",
    )
    .unwrap();
    succeeds(d.run(&["plan"]));
    d.commit();
    succeeds(d.run(&["bootstrap", "--db", db]));
    table(&format!(
        "  n: {{type: app.checked, default: \"'X'\"}}\n{id}"
    ));
    routine(601);
    succeeds(d.run(&["plan"]));
    d.commit();

    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let asked = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counted = asked.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            drop(stream);
        }
    });
    let scratch = format!("host=127.0.0.1 port={port} user=nobody dbname=none");
    let config = d.dir.join("pbps.yml");
    let text = std::fs::read_to_string(&config).unwrap();
    std::fs::write(
        &config,
        format!(
            "{text}\nresolve_with: scratch\nresolvers:\n  scratch:\n    kind: server\n    url_env: PBPS_REPLACE3438_SCRATCH\n"
        ),
    )
    .unwrap();
    let plan = || {
        asked.store(0, std::sync::atomic::Ordering::SeqCst);
        d.run_with_env(
            &["plan", "--db", db],
            &[("PBPS_REPLACE3438_SCRATCH", &scratch)],
        )
    };

    // Nothing awaits review: the scratch is called.
    let answered = plan();
    assert!(
        asked.load(std::sync::atomic::Ordering::SeqCst) > 0,
        "{}{}",
        stdout(&answered),
        stderr(&answered)
    );

    leave_with_untrusted_role(
        db,
        &format!("replace3438-review-{engine}"),
        "app.root(varchar)",
    );
    opt_in(&d, db, true);
    let refused = plan();
    assert_ne!(super::code(&refused), 0, "{}", stdout(&refused));
    assert!(
        stderr(&refused).contains("resolver execution would run unreviewed type routines"),
        "{}{}",
        stdout(&refused),
        stderr(&refused)
    );
    assert_eq!(asked.load(std::sync::atomic::Ordering::SeqCst), 0);
}

/// `apply` holds a procedure to the clauses the scratch compared: a plan edited
/// by hand cannot move its argument modes or its cost under the same oid.
fn a_changed_procedure_clause_is_refused_at_apply(
    server: &str,
    image: &str,
    engine: &str,
    staged: bool,
) {
    let slug = if staged { "stagedclause" } else { "clause" };
    let project = Project::new(
        server,
        &format!("replace3438{slug}{engine}"),
        "CREATE SCHEMA app;
         CREATE PROCEDURE app.p(a integer, OUT b integer) LANGUAGE sql AS 'SELECT a + 600';",
    );
    project.select(Resolver::Docker(image));
    edit(&project, "a + 600", "a + 601");
    let flags: &[&str] = if staged { &["--staged"] } else { &[] };
    let (plan, printed) = project.plan("clause", flags);
    assert!(printed.contains("restate procedure"), "{printed}");

    let text = std::fs::read_to_string(&plan).unwrap();
    // An `OUT` parameter moved ahead of the input, and another language, whose
    // default cost is another: a procedure takes no `COST` of its own.
    for (from, to, expected) in [
        (
            "(IN a integer, OUT b integer)",
            "(OUT b integer, IN a integer)",
            "a changed argument mode",
        ),
        (
            "LANGUAGE sql\\nAS $procedure$SELECT a + 601$procedure$",
            "LANGUAGE internal\\nAS $procedure$pg_backend_pid$procedure$",
            "a changed `COST`",
        ),
    ] {
        assert_eq!(text.matches(from).count(), 1, "{from}: {text}");
        let forged = plan.with_file_name("forged.json");
        std::fs::write(&forged, text.replace(from, to)).unwrap();
        let refused = project.apply(&forged, flags);
        assert_ne!(super::code(&refused), 0, "{to}: {}", stdout(&refused));
        assert!(
            stderr(&refused).contains(expected),
            "{to}: {}{}",
            stdout(&refused),
            stderr(&refused)
        );
        assert!(source(&project, "app.p(integer)").contains("a + 600"));
    }
    succeeds(project.apply(&plan, flags));
    assert!(source(&project, "app.p(integer)").contains("a + 601"));
}

macro_rules! on_each_engine {
    ($($pg16:ident, $pg18:ident => $body:expr;)*) => {$(
        #[test]
        #[ignore = "needs PostgreSQL 16 and a Docker daemon; set PBPS_TEST_PG_OLD_*"]
        fn $pg16() {
            let read = |variable| std::env::var(variable).expect(variable);
            let run: fn(&str, &str, &str) = $body;
            run(&read("PBPS_TEST_PG_OLD_DB"), &read("PBPS_TEST_PG_OLD_SCRATCH_IMAGE"), "pg16");
        }

        #[test]
        #[ignore = "needs PostgreSQL 18 and a Docker daemon; set PBPS_TEST_PG_*"]
        fn $pg18() {
            let read = |variable| std::env::var(variable).expect(variable);
            let run: fn(&str, &str, &str) = $body;
            run(&read("PBPS_TEST_PG_DB"), &read("PBPS_TEST_PG_SCRATCH_IMAGE"), "pg18");
        }
    )*};
}

on_each_engine! {
    a_proven_edit_replaces_the_routine_in_place_on_pg16,
    a_proven_edit_replaces_the_routine_in_place_on_pg18 => replaced_in_place;
    a_check_added_with_the_edit_judges_with_the_new_body_on_pg16,
    a_check_added_with_the_edit_judges_with_the_new_body_on_pg18 => a_check_added_with_the_edit;
    an_edit_the_scratch_cannot_prove_keeps_the_rebuild_on_pg16,
    an_edit_the_scratch_cannot_prove_keeps_the_rebuild_on_pg18 => kept_rebuilds;
    apply_refuses_a_replace_the_target_no_longer_allows_on_pg16,
    apply_refuses_a_replace_the_target_no_longer_allows_on_pg18 =>
        |server, image, engine| the_target_is_asked_again(server, image, engine, false);
    a_staged_replace_asks_the_target_again_on_pg16,
    a_staged_replace_asks_the_target_again_on_pg18 =>
        |server, image, engine| the_target_is_asked_again(server, image, engine, true);
    apply_refuses_a_replaced_body_that_closes_a_cycle_on_pg16,
    apply_refuses_a_replaced_body_that_closes_a_cycle_on_pg18 =>
        |server, image, engine| a_cycle_is_refused_at_apply(server, image, engine, false);
    a_staged_replace_refuses_a_body_that_closes_a_cycle_on_pg16,
    a_staged_replace_refuses_a_body_that_closes_a_cycle_on_pg18 =>
        |server, image, engine| a_cycle_is_refused_at_apply(server, image, engine, true);
    a_pending_type_review_asks_no_scratch_on_pg16,
    a_pending_type_review_asks_no_scratch_on_pg18 => a_pending_type_review_is_proved_nothing;
    apply_refuses_a_replaced_procedure_that_moves_a_clause_on_pg16,
    apply_refuses_a_replaced_procedure_that_moves_a_clause_on_pg18 =>
        |server, image, engine| {
            a_changed_procedure_clause_is_refused_at_apply(server, image, engine, false)
        };
    a_staged_replace_refuses_a_procedure_that_moves_a_clause_on_pg16,
    a_staged_replace_refuses_a_procedure_that_moves_a_clause_on_pg18 =>
        |server, image, engine| {
            a_changed_procedure_clause_is_refused_at_apply(server, image, engine, true)
        };
}
