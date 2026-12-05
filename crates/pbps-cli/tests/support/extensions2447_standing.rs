//! A package is updated beside a use that already stands (#2447, DEC-2447.15):
//! an index and an exclusion constraint on its operator class, columns of its
//! type, and the routines of it a plan pins. The use is held to the version the
//! target holds until the update runs, and to what the rehearsal proved after
//! it. A use the same plan adds is still refused. Every case runs on both pinned
//! engines, in an ordinary and a staged apply, against the packages the images
//! ship and the SQL-only ones in `scripts/fixtures/pg-history695`.

use super::extensions2447_update::{declare, held, said};
use super::rehearsal2379::{Fixture, Kind, Options};
use super::{Pg, code, on_server, stdout, succeeds};

const ALLOW: &str = "extension-code,destructive";

/// One package, installed at `from` on the target and the scratch.
#[derive(Clone, Copy)]
struct Package {
    name: &'static str,
    from: &'static str,
    to: &'static str,
}

const TRGM: Package = Package {
    name: "pg_trgm",
    from: "1.5",
    to: "1.6",
};
const HSTORE: Package = Package {
    name: "hstore",
    from: "1.7",
    to: "1.8",
};
const CASCADE: Package = Package {
    name: "updcascade2447",
    from: "1.0",
    to: "1.1",
};

fn externals(package: Package, version: &str) -> String {
    format!(
        "CREATE SCHEMA IF NOT EXISTS ext; CREATE EXTENSION {} SCHEMA ext VERSION '{version}'",
        package.name
    )
}

/// A role of one case's own, dropped when the case ends however it ends. A role
/// is the cluster's, so dropping the case's database leaves it.
struct ClusterRole {
    server: String,
    name: String,
}

impl Drop for ClusterRole {
    fn drop(&mut self) {
        let _ = super::try_on_server(&self.server, &format!("DROP ROLE IF EXISTS {}", self.name));
    }
}

/// An adopted package's project. The order of the fields is the order they are
/// dropped in: the database, which holds what the role owns, before the role.
struct Adopted {
    f: Fixture,
    role: Option<ClusterRole>,
}

impl std::ops::Deref for Adopted {
    type Target = Fixture;

    fn deref(&self) -> &Fixture {
        &self.f
    }
}

/// The package adopted, with `setup` run on the target first; `{role}` in it is
/// a role of this case's own that no superuser rights reach.
fn adopted(server: &str, slug: &str, package: Package, setup: &str) -> Adopted {
    let externals = externals(package, package.from);
    adopted_as(server, slug, Kind::Supplied, &externals, package, setup)
}

fn adopted_as(
    server: &str,
    slug: &str,
    kind: Kind,
    externals: &str,
    package: Package,
    setup: &str,
) -> Adopted {
    let f = Fixture::new(
        server,
        slug,
        kind,
        &Options {
            externals: Some(externals),
            ..Options::default()
        },
    );
    let name = format!("{}_{}", slug.replace('-', "_"), std::process::id()).to_lowercase();
    // Held from before the role can own anything, so a failure below drops it.
    let role = setup.contains("{role}").then(|| {
        on_server(server, &format!("CREATE ROLE {name}"));
        ClusterRole {
            server: server.to_owned(),
            name: name.clone(),
        }
    });
    let adopted = Adopted { f, role };
    let f = &adopted.f;
    on_server(f.target(), &setup.replace("{role}", &name));
    for (dropped, file) in [
        ("DROP VIEW app.v", "app.v.view.yml"),
        (
            "DROP FUNCTION app.f(integer)",
            "app.f%28integer%29.function.yml",
        ),
    ] {
        if setup.contains(dropped) {
            std::fs::remove_file(f.d.dir.join("schema").join(file)).unwrap();
        }
    }
    succeeds(f.d.run(&[
        "pull",
        "--force",
        "--db",
        f.target(),
        "--extension",
        package.name,
    ]));
    f.d.commit();
    succeeds(f.d.run(&["baseline", "--db", f.target(), "--reason", "adopt it"]));
    adopted
}

fn role_exists(server: &str, name: &str) -> bool {
    super::scalar(
        server,
        &format!("SELECT count(*) FROM pg_catalog.pg_roles WHERE rolname = '{name}'"),
    ) != 0
}

fn planned(f: &Fixture, mode: &[&str]) {
    let out = f.plan(mode);
    assert_eq!(code(&out), 0, "{}", said(&out));
    assert!(
        std::fs::read_to_string(f.artifact())
            .unwrap()
            .contains("update_extension"),
        "{}",
        said(&out)
    );
}

fn refused_apply(f: &Fixture, package: Package, mode: &[&str], reason: &str) {
    let out = f.apply_with(ALLOW, mode);
    assert_eq!(code(&out), 1, "{}", said(&out));
    assert!(said(&out).contains(reason), "{}", said(&out));
    assert_eq!(
        held(f, &format!("'{}'", package.name)),
        format!("{}@ext@{}", package.name, package.from)
    );
}

/// Applies the plan, raises the externals file, and requires the next plan to
/// find nothing and the target to verify.
fn applied(f: &Fixture, package: Package, mode: &[&str]) {
    let out = f.apply_with(ALLOW, mode);
    assert_eq!(code(&out), 0, "{}", said(&out));
    assert_eq!(
        held(f, &format!("'{}'", package.name)),
        format!("{}@ext@{}", package.name, package.to)
    );
    std::fs::write(
        f.d.dir.join("externals.sql"),
        format!("{};\n", externals(package, package.to)),
    )
    .unwrap();
    f.d.commit();
    let next = f.plan(&[]);
    assert_eq!(code(&next), 0, "{}", said(&next));
    assert!(stdout(&next).contains("No changes"), "{}", said(&next));
    succeeds(f.d.run(&["verify", "--db", f.target()]));
}

/// Both apply modes, each on a database of its own.
fn both_modes(mut check: impl FnMut(&str, &[&str])) {
    check("plain", &[]);
    check("staged", &["--staged"]);
}

fn beside_an_index(pg: Pg) {
    pg.run(|server: &str, slug: &str| {
        both_modes(|mode_name, mode| {
            let f = adopted(
                server,
                &format!("standing2447-index-{mode_name}-{slug}"),
                TRGM,
                "CREATE TABLE app.docs (id integer PRIMARY KEY, body text); \
                 CREATE INDEX docs_trgm ON app.docs USING gist (body ext.gist_trgm_ops)",
            );
            declare(&f, TRGM.name, "ext", TRGM.to);
            planned(&f, mode);
            applied(&f, TRGM, mode);
        });
    });
}

fn beside_an_exclusion(pg: Pg) {
    pg.run(|server: &str, slug: &str| {
        both_modes(|mode_name, mode| {
            let f = adopted(
                server,
                &format!("standing2447-excl-{mode_name}-{slug}"),
                TRGM,
                "CREATE TABLE app.docs (id integer PRIMARY KEY, body text, \
                 CONSTRAINT docs_alike EXCLUDE USING gist \
                 (body ext.gist_trgm_ops WITH OPERATOR(ext.%)))",
            );
            declare(&f, TRGM.name, "ext", TRGM.to);
            planned(&f, mode);
            let plan: pbps_model::SavedPlan =
                serde_json::from_slice(&std::fs::read(f.artifact()).unwrap()).unwrap();
            // The class and the operator are both pinned, at the version the
            // update starts from.
            assert_eq!(plan.provider_pins.len(), 2, "{:?}", plan.provider_pins);
            assert!(
                plan.provider_pins
                    .iter()
                    .all(|p| p.provider.as_ref().is_some_and(|x| x.version == TRGM.from)),
                "{:?}",
                plan.provider_pins
            );
            applied(&f, TRGM, mode);
        });
    });
}

/// A column of the type, a column of a managed domain over it and an index on
/// its class stand through the update; a column the plan adds does not, and a
/// type changed after planning is still refused before the update runs.
fn beside_a_column(pg: Pg) {
    pg.run(|server: &str, slug: &str| {
        both_modes(|mode_name, mode| {
            let f = adopted(
                server,
                &format!("standing2447-column-{mode_name}-{slug}"),
                HSTORE,
                "CREATE DOMAIN app.pairs AS ext.hstore; \
                 CREATE TABLE app.docs (id integer PRIMARY KEY, h ext.hstore, p app.pairs); \
                 CREATE INDEX docs_h ON app.docs USING gin (h ext.gin_hstore_ops)",
            );
            let path = f.d.dir.join("schema/app.docs.yml");
            let standing = std::fs::read_to_string(&path).unwrap();
            let added = standing.replace(
                "    type: ext.hstore\n",
                "    type: ext.hstore\n  second:\n    type: ext.hstore\n",
            );
            assert_ne!(added, standing, "{standing}");
            let ids = crate::idtree::snapshot(&f.d.dir);
            std::fs::write(&path, added).unwrap();
            succeeds(f.d.run(&["plan"]));
            declare(&f, HSTORE.name, "ext", HSTORE.to);
            let out = f.plan(mode);
            assert_ne!(code(&out), 0, "{}", said(&out));
            assert!(
                said(&out).contains("`ext.hstore`")
                    && said(&out).contains("update the package in a plan of its own first")
                    && !said(&out).contains("bring them together"),
                "{}",
                said(&out)
            );
            assert!(!f.artifact().exists(), "a refused plan wrote a file");
            // Negative of the negative: the same update with the use only
            // standing is planned. The identity minted for the column goes too.
            std::fs::write(&path, standing).unwrap();
            crate::idtree::restore(&f.d.dir, &ids);
            f.d.commit();
            planned(&f, mode);
            on_server(f.target(), "ALTER TYPE ext.hstore SET (STORAGE = main)");
            refused_apply(&f, HSTORE, mode, "ext.hstore");
            on_server(f.target(), "ALTER TYPE ext.hstore SET (STORAGE = extended)");
            applied(&f, HSTORE, mode);
        });
    });
}

/// Pinned members of the package (DEC-319.1): one the update removes and one it
/// only carries to the new version. Before the update runs both are held as
/// sealed, and a pinned routine of no package is held throughout.
fn beside_pinned_members(pg: Pg) {
    pg.run(|server: &str, slug: &str| {
        both_modes(|mode_name, mode| {
            let f = adopted(
                server,
                &format!("standing2447-pins-{mode_name}-{slug}"),
                CASCADE,
                "ALTER FUNCTION ext.updcascade2447_gone() OWNER TO {role}; \
                 ALTER FUNCTION ext.updcascade2447_keep() OWNER TO {role}; \
                 CREATE FUNCTION ext.outside() RETURNS integer LANGUAGE sql AS 'SELECT 1'; \
                 ALTER FUNCTION ext.outside() OWNER TO {role}",
            );
            declare(&f, CASCADE.name, "ext", CASCADE.to);
            planned(&f, mode);
            if mode.is_empty() {
                for (change, back, named) in [
                    (
                        "ALTER FUNCTION ext.updcascade2447_keep() COST 7",
                        "ALTER FUNCTION ext.updcascade2447_keep() COST 100",
                        "ext.updcascade2447_keep()",
                    ),
                    (
                        "ALTER FUNCTION ext.outside() COST 7",
                        "ALTER FUNCTION ext.outside() COST 100",
                        "ext.outside()",
                    ),
                ] {
                    on_server(f.target(), change);
                    refused_apply(&f, CASCADE, mode, named);
                    on_server(f.target(), back);
                }
            }
            applied(&f, CASCADE, mode);
            let role = f.role.as_ref().expect("this case made a role").name.clone();
            drop(f);
            assert!(!role_exists(server, &role), "{role} was left behind");
        });
    });
}

/// `hstore` put back by a role short of a superuser, which then owns its
/// members, so every one of them is pinned (DEC-319.1).
const ROLE_INSTALLS_HSTORE: &str = "DROP EXTENSION hstore; \
    GRANT CREATE, USAGE ON SCHEMA ext TO {role}; \
    DO $$ BEGIN EXECUTE format('GRANT CREATE ON DATABASE %I TO {role}', \
      current_database()); END $$; \
    SET ROLE {role}; CREATE EXTENSION hstore SCHEMA ext VERSION '1.7'; RESET ROLE; \
    REVOKE CREATE, USAGE ON SCHEMA ext FROM {role}; \
    DO $$ BEGIN EXECUTE format('REVOKE CREATE ON DATABASE %I FROM {role}', \
      current_database()); END $$";

/// A trusted package a role short of a superuser installed: every member is
/// pinned, the update changes each pin's version, and it adds one more.
fn of_a_package_a_role_installed(pg: Pg) {
    pg.run(|server: &str, slug: &str| {
        both_modes(|mode_name, mode| {
            let f = adopted(
                server,
                &format!("standing2447-owned-{mode_name}-{slug}"),
                HSTORE,
                ROLE_INSTALLS_HSTORE,
            );
            declare(&f, HSTORE.name, "ext", HSTORE.to);
            planned(&f, mode);
            applied(&f, HSTORE, mode);
        });
    });
}

const STANDING_DOCS: &str = "CREATE TABLE app.docs (id integer PRIMARY KEY, h ext.hstore); \
    CREATE INDEX docs_h ON app.docs USING gin (h ext.gin_hstore_ops)";

/// `hstore` adopted in `ext`, then declared moved to `moved` and updated, with
/// the table's spellings following it. The rehearsal of a move needs a
/// superuser's scratch.
fn moving(server: &str, slug: &str, setup: &str) -> Adopted {
    let externals = format!(
        "CREATE SCHEMA IF NOT EXISTS moved; {}",
        externals(HSTORE, HSTORE.from)
    );
    let f = adopted_as(server, slug, Kind::Server, &externals, HSTORE, setup);
    let path = f.d.dir.join("schema/app.docs.yml");
    let text = std::fs::read_to_string(&path).unwrap();
    let spelled = text.replace("ext.", "moved.");
    assert_ne!(spelled, text, "the table spells the package's schema");
    std::fs::write(&path, spelled).unwrap();
    declare(&f, HSTORE.name, "moved", HSTORE.to);
    f
}

const MOVE_ALLOW: &str = "rename,extension-code,destructive";

fn moved_and_settled(f: &Fixture) {
    let out = f.apply_with(MOVE_ALLOW, &[]);
    assert_eq!(code(&out), 0, "{}", said(&out));
    assert_eq!(held(f, "'hstore'"), "hstore@moved@1.8");
    // Through the environment: a package a role installed leaves routines
    // pinned, which takes its fingerprint key. The scratch is raised first.
    std::fs::write(
        f.d.dir.join("externals.sql"),
        "CREATE SCHEMA IF NOT EXISTS moved; CREATE EXTENSION hstore SCHEMA moved VERSION '1.8';\n",
    )
    .unwrap();
    f.d.commit();
    let next = f.plan(&[]);
    assert_eq!(code(&next), 0, "{}", said(&next));
    assert!(stdout(&next).contains("No changes"), "{}", said(&next));
    succeeds(f.d.run(&["verify", "--db", f.target()]));
}

/// An update that also moves the package, beside a column of its type and an
/// index on its class: the type is proved where the plan leaves it, and the
/// class as a move reads it. PostgreSQL 18 only, for the superuser's scratch.
#[test]
#[ignore]
fn a_package_is_updated_and_moved_beside_a_standing_column_and_index() {
    Pg::Current.run(|server: &str, slug: &str| {
        let f = moving(server, &format!("standing2447-moved-{slug}"), STANDING_DOCS);
        planned(&f, &[]);
        moved_and_settled(&f);
    });
}

/// The same for a package a role installed: between the update and the move,
/// each pinned member is the new version's, still under the old schema.
#[test]
#[ignore]
fn a_package_a_role_installed_is_updated_and_moved_over_its_pinned_members() {
    Pg::Current.run(|server: &str, slug: &str| {
        let f = moving(
            server,
            &format!("standing2447-movedpins-{slug}"),
            &format!("{ROLE_INSTALLS_HSTORE}; {STANDING_DOCS}"),
        );
        // Two logical changes, so there is no staged plan of it to apply.
        let staged = f.plan(&["--staged"]);
        assert_ne!(code(&staged), 0, "{}", said(&staged));
        assert!(
            said(&staged).contains("--staged applies one logical change"),
            "{}",
            said(&staged)
        );
        planned(&f, &[]);
        moved_and_settled(&f);
    });
}

/// A use the plan adds where the move leaves the package is added all the same,
/// though the target has nothing under that name to read: a column of the type,
/// an index on the class and an exclusion on the operator are each refused,
/// while the ones that only stand are not.
#[test]
#[ignore]
fn a_use_added_where_an_updated_package_is_moved_to_is_refused() {
    Pg::Current.run(|server: &str, slug: &str| {
        // Without the fixture's own view, function and expressions, which an
        // added object would send to the resolver: it refuses beside an update,
        // and so would hide whether the use itself was noticed.
        let f = moving(
            server,
            &format!("standing2447-movedadd-{slug}"),
            &format!(
                "DROP VIEW app.v; DROP FUNCTION app.f(integer); DROP INDEX app.ix; \
                 ALTER TABLE app.t ALTER COLUMN amount DROP DEFAULT, DROP CONSTRAINT ck; \
                 {STANDING_DOCS}"
            ),
        );
        let path = f.d.dir.join("schema/app.docs.yml");
        let standing = std::fs::read_to_string(&path).unwrap();
        let column = standing.replace(
            "    type: moved.hstore\n",
            "    type: moved.hstore\n  second:\n    type: moved.hstore\n",
        );
        let index = standing.replace(
            "indexes:\n",
            "indexes:\n  docs_h2:\n    method: gin\n    columns: [h moved.gin_hstore_ops]\n",
        );
        let exclusion = format!(
            "{}\nexclude:\n  docs_one:\n    method: btree\n    keys:\n      - {{column: h, operator: \"moved.=\"}}\n",
            standing.trim_end()
        );
        let ids = crate::idtree::snapshot(&f.d.dir);
        for (added, named) in [
            (column, "type `moved.hstore`"),
            (
                index,
                "operator class `moved.gin_hstore_ops` (named by index `docs_h` on `app.docs` \
                 and index `docs_h2` on `app.docs`)",
            ),
            (exclusion, "operator `moved.=`"),
        ] {
            assert_ne!(added, standing, "{standing}");
            std::fs::write(&path, added).unwrap();
            succeeds(f.d.run(&["plan"]));
            f.d.commit();
            let out = f.plan(&[]);
            assert_ne!(code(&out), 0, "{named}: {}", said(&out));
            assert!(
                said(&out).contains(named)
                    && said(&out).contains("update the package in a plan of its own first"),
                "{named}: {}",
                said(&out)
            );
            assert!(!f.artifact().exists(), "a refused plan wrote a file");
            std::fs::write(&path, &standing).unwrap();
            crate::idtree::restore(&f.d.dir, &ids);
            f.d.commit();
        }
        planned(&f, &[]);
        moved_and_settled(&f);
    });
}

/// An update whose script takes one overload of an operator, or a class's
/// family, out of the package leaves an object no plan would admit. It stands
/// before the update, so the plan is made; after the statement the read is
/// refused as a plan would refuse it, and the update does not commit. The
/// detached part is not the scratch account's to clean up, so the scratch is a
/// superuser's, and PostgreSQL 18 only.
#[test]
#[ignore]
fn an_update_that_leaves_part_of_an_object_outside_its_package_is_not_applied() {
    Pg::Current.run(|server: &str, slug: &str| {
        for (to, why) in [
            ("1.1", "do not all belong to one extension"),
            ("2.0", "but its operator family does not"),
        ] {
            let detach = Package {
                name: "opdetach2447",
                from: "1.0",
                to,
            };
            both_modes(|mode_name, mode| {
                let f = adopted_as(
                    server,
                    &format!("standing2447-det{}-{mode_name}-{slug}", to.replace('.', "")),
                    Kind::Server,
                    &externals(detach, detach.from),
                    detach,
                    "CREATE TABLE app.docs (id integer PRIMARY KEY, n integer, \
                     CONSTRAINT docs_n EXCLUDE USING btree \
                     (n ext.opdetach2447_ops WITH OPERATOR(ext.===)))",
                );
                declare(&f, detach.name, "ext", detach.to);
                planned(&f, mode);
                refused_apply(&f, detach, mode, why);
            });
        }
    });
}

on_both_servers! {
    a_package_is_updated_beside_a_standing_index_on_its_class => beside_an_index,
    a_package_is_updated_beside_a_standing_exclusion_on_its_class_and_operator => beside_an_exclusion,
    a_package_is_updated_beside_standing_columns_of_its_type_and_not_beside_an_added_one => beside_a_column,
    a_package_is_updated_over_the_members_a_plan_pins => beside_pinned_members,
    a_package_a_role_installed_is_updated_over_its_pinned_members => of_a_package_a_role_installed,
}
