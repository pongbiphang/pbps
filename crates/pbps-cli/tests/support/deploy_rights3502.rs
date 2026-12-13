//! #3502: pbps does not predict what the deployment account may do
//! (DEC-3502.1 to DEC-3502.3). A plan is made for an account short of a right,
//! the engine refuses the statement that needs it at `apply`, and the
//! transaction rolls back. The same plan applies once the right is there.

use std::path::Path;

use crate::{
    Demo, OwnDatabase, approved_apply, as_role, code, on_server, stderr, stdout, succeeds, text_of,
    try_on_server,
};

fn servers(mut check: impl FnMut(&str, &str)) {
    for (variable, tag) in [("PBPS_TEST_PG_OLD_DB", "old"), ("PBPS_TEST_PG_DB", "new")] {
        check(&std::env::var(variable).unwrap(), tag);
    }
}

/// A login short of every right it is not given. Made before the database it
/// deploys to, so that it is dropped after it, with nothing left depending on it.
struct Deployer {
    server: String,
    name: String,
}

impl Deployer {
    fn new(server: &str, tag: &str) -> Self {
        let name = format!("pbps_3502_{tag}_{}", std::process::id());
        on_server(server, &format!("DROP ROLE IF EXISTS {name}"));
        on_server(
            server,
            &format!("CREATE ROLE {name} LOGIN PASSWORD 'trigger-test' NOSUPERUSER"),
        );
        Self {
            server: server.to_owned(),
            name,
        }
    }
}

impl Drop for Deployer {
    fn drop(&mut self) {
        let _ = try_on_server(&self.server, &format!("DROP ROLE IF EXISTS {}", self.name));
    }
}

/// What an apply writes beside the schema's own statements.
fn grant_ledger(connection: &str, role: &str) {
    on_server(
        connection,
        &format!(
            "GRANT USAGE ON SCHEMA public TO {role}; \
             GRANT SELECT, INSERT, UPDATE, DELETE ON public.__pbps_state, public.__pbps_lock \
             TO {role}"
        ),
    );
}

fn declare(d: &Demo, file: &str, body: &str) {
    std::fs::write(d.dir.join("schema").join(file), body).unwrap();
}

/// The declarations as they stand, given identities, committed and planned
/// against `connection`.
fn planned(d: &Demo, connection: &str, path: &Path) {
    succeeds(d.run(&["plan"]));
    d.commit();
    succeeds(d.run(&["plan", "--db", connection, "--out", path.to_str().unwrap()]));
}

fn said(output: &std::process::Output) -> String {
    format!("{}{}", stdout(output), stderr(output))
}

/// The states a ledger has accepted. A failed apply adds none.
fn applied_states(connection: &str) -> String {
    text_of(
        connection,
        "SELECT count(*)::text FROM public.__pbps_state WHERE kind <> 'failed'",
    )
}

const ITEM: &str = "table: a.item\ncolumns:\n  id: {type: integer, nullable: false}\n  \
                    price: {type: ext.money2}\nprimary_key: [id]\n";
const ITEM_WITH_FEE: &str = "table: a.item\ncolumns:\n  id: {type: integer, nullable: false}\n  \
                             price: {type: ext.money2}\n  fee: {type: ext.money2}\n\
                             primary_key: [id]\n";

/// A declared column of a type the deployer holds no `USAGE` on, on the schema
/// or on the type, refuses nothing until a statement names that type
/// (DEC-3502.3).
#[test]
#[ignore = "needs live PostgreSQL 16 and 18"]
fn a_deployer_without_usage_is_refused_only_by_a_statement_that_names_the_type() {
    servers(|admin, tag| {
        for (lack, setup, refusal, grant, revoke) in [
            (
                "schema",
                "",
                "permission denied for schema ext",
                "GRANT USAGE ON SCHEMA ext",
                "REVOKE USAGE ON SCHEMA ext",
            ),
            (
                "type",
                "GRANT USAGE ON SCHEMA ext TO {role}; \
                 REVOKE USAGE ON DOMAIN ext.money2 FROM PUBLIC",
                "permission denied for type ext.money2",
                "GRANT USAGE ON DOMAIN ext.money2",
                "REVOKE USAGE ON DOMAIN ext.money2",
            ),
        ] {
            let deployer = Deployer::new(admin, &format!("usage_{lack}_{tag}"));
            let role = &deployer.name;
            let own = OwnDatabase::new(admin, &format!("usage3502-{lack}-{tag}"));
            let connection = own.connection();
            on_server(
                connection,
                &format!(
                    "CREATE SCHEMA a AUTHORIZATION {role}; CREATE SCHEMA ext; \
                     CREATE DOMAIN ext.money2 AS numeric(12,2); {}",
                    setup.replace("{role}", role)
                ),
            );
            let d = Demo::new(&format!("usage3502-{lack}-{tag}"));
            declare(&d, "a.item.yml", ITEM);
            succeeds(d.run(&["plan"]));
            d.commit();
            succeeds(d.run(&["bootstrap", "--db", connection]));
            on_server(connection, &format!("ALTER TABLE a.item OWNER TO {role}"));
            grant_ledger(connection, role);
            let deploying = as_role(connection, role);

            // A change that names no such type plans, applies and is recorded.
            declare(
                &d,
                "a.other.yml",
                "table: a.other\ncolumns:\n  id: {type: integer, nullable: false}\n",
            );
            let path = d.dir.join("plan.json");
            planned(&d, &deploying, &path);
            let before = applied_states(connection);
            succeeds(approved_apply(&d, &deploying, &path, &[]));
            assert_ne!(applied_states(connection), before, "{tag} {lack}");
            assert_eq!(
                text_of(connection, "SELECT to_regclass('a.other')::text"),
                "a.other"
            );
            succeeds(d.run(&["verify", "--db", &deploying]));

            // A column of the type plans; the engine refuses it, naming what is
            // missing, and nothing of the apply stands.
            declare(&d, "a.item.yml", ITEM_WITH_FEE);
            planned(&d, &deploying, &path);
            let before = applied_states(connection);
            let refused = approved_apply(&d, &deploying, &path, &[]);
            assert_ne!(code(&refused), 0, "{}", said(&refused));
            assert!(
                said(&refused).contains(refusal),
                "{tag} {lack}: {}",
                said(&refused)
            );
            let columns = "SELECT count(*)::text FROM pg_attribute \
                           WHERE attrelid = 'a.item'::regclass AND attname = 'fee'";
            assert_eq!(text_of(connection, columns), "0");
            assert_eq!(applied_states(connection), before);

            // Negative: with the right granted the same plan applies.
            on_server(connection, &format!("{grant} TO {role}"));
            succeeds(approved_apply(&d, &deploying, &path, &[]));
            assert_eq!(text_of(connection, columns), "1");

            // A stored expression that casts to the type needs the same rights
            // as a column of it; only a query that casts does not. `plan` says
            // it cannot bind the expression and leaves it to `apply`, which
            // binds it just before the statement. Both keep the engine's
            // sentence.
            on_server(connection, &format!("{revoke} FROM {role}"));
            declare(
                &d,
                "a.item.yml",
                &format!("{ITEM_WITH_FEE}checks:\n  ck_cast: price > 0::ext.money2\n"),
            );
            succeeds(d.run(&["plan"]));
            d.commit();
            let planning = d.run(&["plan", "--db", &deploying, "--out", path.to_str().unwrap()]);
            assert_eq!(code(&planning), 0, "{}", said(&planning));
            let unbound = format!(
                "the CHECK `ck_cast` of a.item cannot be bound at plan time (SQLSTATE 42501: \
                 {refusal}), so they are judged at apply only"
            );
            assert!(
                said(&planning).contains(&unbound),
                "{tag}: {}",
                said(&planning)
            );
            let allow = ["--allow", "constraint"];
            let refused = approved_apply(&d, &deploying, &path, &allow);
            assert_ne!(code(&refused), 0, "{}", said(&refused));
            for part in [
                "the CHECK `ck_cast` of a.item could not be bound",
                refusal,
                "cannot be judged yet",
            ] {
                assert!(said(&refused).contains(part), "{tag}: {}", said(&refused));
            }
            let checks = "SELECT count(*)::text FROM pg_constraint WHERE conname = 'ck_cast'";
            assert_eq!(text_of(connection, checks), "0");
            on_server(connection, &format!("{grant} TO {role}"));
            succeeds(approved_apply(&d, &deploying, &path, &allow));
            assert_eq!(text_of(connection, checks), "1");
        }
    });
}

/// A `DROP EXTENSION` of a package the deployer does not own plans; the engine
/// refuses it at `apply` and nothing of it stands (DEC-3502.2).
#[test]
#[ignore = "needs live PostgreSQL 16 and 18"]
fn a_drop_of_an_extension_the_deployer_does_not_own_is_refused_by_the_engine_at_apply() {
    servers(|admin, tag| {
        let deployer = Deployer::new(admin, &format!("drop_{tag}"));
        let role = &deployer.name;
        let own = OwnDatabase::new(admin, &format!("drop3502-{tag}"));
        let connection = own.connection();
        on_server(
            connection,
            "CREATE SCHEMA ext; CREATE EXTENSION zzz_base SCHEMA ext",
        );
        let d = Demo::new(&format!("drop3502-{tag}"));
        succeeds(d.run(&["pull", "--db", connection, "--extension", "zzz_base"]));
        d.commit();
        succeeds(d.run(&[
            "baseline",
            "--db",
            connection,
            "--reason",
            "adopt the package",
        ]));
        grant_ledger(connection, role);
        std::fs::remove_file(d.dir.join("schema/extensions/zzz_base.yml")).unwrap();
        succeeds(d.run(&["drop-extension", "zzz_base", "--reason", "retire it"]));
        d.commit();
        let deploying = as_role(connection, role);
        let path = d.dir.join("plan.json");
        // A package drop is planned only against the database (DEC-2447.8).
        succeeds(d.run(&["plan", "--db", &deploying, "--out", path.to_str().unwrap()]));
        let installed = "SELECT count(*)::text FROM pg_extension WHERE extname = 'zzz_base'";
        let before = applied_states(connection);
        let refused = approved_apply(&d, &deploying, &path, &["--allow", "destructive"]);
        assert_ne!(code(&refused), 0, "{}", said(&refused));
        assert!(
            said(&refused).contains("must be owner of extension zzz_base"),
            "{tag}: {}",
            said(&refused)
        );
        assert_eq!(text_of(connection, installed), "1");
        assert_eq!(applied_states(connection), before);

        // Negative: the same plan, once the role may drop the package.
        on_server(admin, &format!("ALTER ROLE {role} SUPERUSER"));
        succeeds(approved_apply(
            &d,
            &deploying,
            &path,
            &["--allow", "destructive"],
        ));
        assert_eq!(text_of(connection, installed), "0");
    });
}

const PLAIN: &str = "table: app.t\ncolumns:\n  id: {type: integer, nullable: false}\n  \
                     tenant: {type: integer}\nprimary_key: {name: pk_t, columns: [id]}\n";

/// A row-security change to a table the deployer does not own plans; the engine
/// refuses it at `apply` and nothing of it stands (DEC-3502.1).
#[test]
#[ignore = "needs live PostgreSQL 16 and 18"]
fn a_row_security_change_on_a_table_the_deployer_does_not_own_is_refused_at_apply() {
    servers(|admin, tag| {
        let deployer = Deployer::new(admin, &format!("rls_{tag}"));
        let role = &deployer.name;
        let own = OwnDatabase::new(admin, &format!("rls3502-{tag}"));
        let connection = own.connection();
        on_server(connection, "CREATE SCHEMA app");
        let d = Demo::new(&format!("rls3502-{tag}"));
        d.table(PLAIN);
        succeeds(d.run(&["plan"]));
        d.commit();
        succeeds(d.run(&["bootstrap", "--db", connection]));
        grant_ledger(connection, role);
        on_server(connection, &format!("GRANT USAGE ON SCHEMA app TO {role}"));
        d.table(&format!(
            "{PLAIN}row_security: {{enabled: true}}\nrow_policies:\n  gate: {{using: \"tenant > 0\"}}\n"
        ));
        let deploying = as_role(connection, role);
        let path = d.dir.join("plan.json");
        planned(&d, &deploying, &path);
        let state = "SELECT concat(relrowsecurity, ' ', \
                     (SELECT count(*) FROM pg_policy WHERE polrelid = c.oid)) \
                     FROM pg_class c WHERE oid = 'app.t'::regclass";
        let allow = ["--allow", "revoke,row-security"];
        let before = applied_states(connection);
        let refused = approved_apply(&d, &deploying, &path, &allow);
        assert_ne!(code(&refused), 0, "{}", said(&refused));
        assert!(
            said(&refused).contains("must be owner of table t"),
            "{tag}: {}",
            said(&refused)
        );
        assert_eq!(text_of(connection, state), "f 0");
        assert_eq!(applied_states(connection), before);

        // Negative: the same plan, once the role owns the table.
        on_server(connection, &format!("ALTER TABLE app.t OWNER TO {role}"));
        succeeds(approved_apply(&d, &deploying, &path, &allow));
        assert_eq!(text_of(connection, state), "t 1");
    });
}
