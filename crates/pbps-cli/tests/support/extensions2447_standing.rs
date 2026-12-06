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

/// `hstore` put back in `schema` by a role short of a superuser, which then
/// owns its members, so every one of them is pinned (DEC-319.1).
fn role_installs_hstore(schema: &str) -> String {
    format!(
        "DROP EXTENSION hstore; \
         GRANT CREATE, USAGE ON SCHEMA \"{schema}\" TO {{role}}; \
         DO $$ BEGIN EXECUTE format('GRANT CREATE ON DATABASE %I TO {{role}}', \
           current_database()); END $$; \
         SET ROLE {{role}}; CREATE EXTENSION hstore SCHEMA \"{schema}\" VERSION '1.7'; \
         RESET ROLE; REVOKE CREATE, USAGE ON SCHEMA \"{schema}\" FROM {{role}}; \
         DO $$ BEGIN EXECUTE format('REVOKE CREATE ON DATABASE %I FROM {{role}}', \
           current_database()); END $$"
    )
}

/// A trusted package a role short of a superuser installed: every member is
/// pinned, the update changes each pin's version, and it adds one more.
fn of_a_package_a_role_installed(pg: Pg) {
    pg.run(|server: &str, slug: &str| {
        both_modes(|mode_name, mode| {
            let f = adopted(
                server,
                &format!("standing2447-owned-{mode_name}-{slug}"),
                HSTORE,
                &role_installs_hstore("ext"),
            );
            declare(&f, HSTORE.name, "ext", HSTORE.to);
            planned(&f, mode);
            applied(&f, HSTORE, mode);
        });
    });
}

/// A column of the type and an index on its class, the package in `schema`.
fn standing_docs(schema: &str) -> String {
    format!(
        "CREATE TABLE app.docs (id integer PRIMARY KEY, h \"{schema}\".hstore); \
         CREATE INDEX docs_h ON app.docs USING gin (h \"{schema}\".gin_hstore_ops)"
    )
}

fn two_schemas(one: &str, other: &str, installed: &str, name: &str, version: &str) -> String {
    format!(
        "CREATE SCHEMA IF NOT EXISTS \"{one}\"; CREATE SCHEMA IF NOT EXISTS \"{other}\"; \
         CREATE EXTENSION {name} SCHEMA \"{installed}\" VERSION '{version}'"
    )
}

/// `package` adopted in `from`, then declared moved to `to` and updated, with
/// the table's spellings following it. The rehearsal of a move needs a
/// superuser's scratch.
fn moving_package(
    server: &str,
    slug: &str,
    package: Package,
    from: &str,
    to: &str,
    setup: &str,
) -> Adopted {
    let externals = two_schemas(from, to, from, package.name, package.from);
    let f = adopted_as(server, slug, Kind::Server, &externals, package, setup);
    let path = f.d.dir.join("schema/app.docs.yml");
    let text = std::fs::read_to_string(&path).unwrap();
    let spelled = text.replace(&format!("{from}."), &format!("{to}."));
    assert_ne!(spelled, text, "the table spells the package's schema");
    std::fs::write(&path, spelled).unwrap();
    declare(&f, package.name, to, package.to);
    f
}

fn moving(server: &str, slug: &str, setup: &str) -> Adopted {
    moving_package(server, slug, HSTORE, "ext", "moved", setup)
}

const MOVE_ALLOW: &str = "rename,extension-code,destructive";

/// Applies, raises the externals file, and requires the next plan to find
/// nothing and the target to verify.
fn moved_and_settled_in(f: &Fixture, package: Package, from: &str, to: &str) {
    let out = f.apply_with(MOVE_ALLOW, &[]);
    assert_eq!(code(&out), 0, "{}", said(&out));
    assert_eq!(
        held(f, &format!("'{}'", package.name)),
        format!("{}@{to}@{}", package.name, package.to)
    );
    // Through the environment: a package a role installed leaves routines
    // pinned, which takes its fingerprint key. The scratch is raised first.
    std::fs::write(
        f.d.dir.join("externals.sql"),
        format!("{};\n", two_schemas(from, to, to, package.name, package.to)),
    )
    .unwrap();
    f.d.commit();
    let next = f.plan(&[]);
    assert_eq!(code(&next), 0, "{}", said(&next));
    assert!(stdout(&next).contains("No changes"), "{}", said(&next));
    succeeds(f.d.run(&["verify", "--db", f.target()]));
}

fn moved_and_settled(f: &Fixture) {
    moved_and_settled_in(f, HSTORE, "ext", "moved");
}

/// An update that also moves the package, beside a column of its type and an
/// index on its class: the type is proved where the plan leaves it, and the
/// class as a move reads it. PostgreSQL 18 only, for the superuser's scratch.
#[test]
#[ignore]
fn a_package_is_updated_and_moved_beside_a_standing_column_and_index() {
    Pg::Current.run(|server: &str, slug: &str| {
        let f = moving(
            server,
            &format!("standing2447-moved-{slug}"),
            &standing_docs("ext"),
        );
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
            &format!("{}; {}", role_installs_hstore("ext"), standing_docs("ext")),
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
                 {}",
                standing_docs("ext")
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

/// A class that stands through an update and a move has nothing under the name
/// the plan spells until both have run, so it is sealed unread. Once they have,
/// it is held to what a plan would admit: a class whose operator family the
/// update took out of the package is not applied. An overload the update took
/// out stays behind in the old schema, so under the new one the operator is the
/// package's alone and the move applies. PostgreSQL 18 only, as the others.
#[test]
#[ignore]
fn a_class_an_update_and_move_leave_inadmissible_is_not_applied() {
    Pg::Current.run(|server: &str, slug: &str| {
        for (to, refusal) in [
            ("2.0", Some("but its operator family does not")),
            ("1.1", None),
        ] {
            let detach = Package {
                name: "opdetach2447",
                from: "1.0",
                to,
            };
            let f = moving_package(
                server,
                &format!("standing2447-mvdet{}-{slug}", to.replace('.', "")),
                detach,
                "ext",
                "moved",
                "CREATE TABLE app.docs (id integer PRIMARY KEY, n integer, \
                 CONSTRAINT docs_n EXCLUDE USING btree \
                 (n ext.opdetach2447_ops WITH OPERATOR(ext.===)))",
            );
            planned(&f, &[]);
            let plan: pbps_model::SavedPlan =
                serde_json::from_slice(&std::fs::read(f.artifact()).unwrap()).unwrap();
            assert!(
                plan.provider_pins.len() == 2 && plan.provider_pins.iter().all(|p| p.planned),
                "{:?}",
                plan.provider_pins
            );
            let out = f.apply_with(MOVE_ALLOW, &[]);
            // No next plan is asked of this one: an install of 1.1 makes the
            // overload it detaches where the package stands, and this target's
            // stayed behind.
            let Some(why) = refusal else {
                assert_eq!(code(&out), 0, "{}", said(&out));
                assert_eq!(held(&f, "'opdetach2447'"), "opdetach2447@moved@1.1");
                continue;
            };
            assert_eq!(code(&out), 1, "{}", said(&out));
            assert!(
                said(&out).contains("`moved.opdetach2447_ops`") && said(&out).contains(why),
                "{}",
                said(&out)
            );
            assert_eq!(held(&f, "'opdetach2447'"), "opdetach2447@ext@1.0");
        }
    });
}

/// The engine quotes a schema named by a keyword, which a type reference does
/// not: a type that stands through an update there is the same type.
fn beside_a_column_in_a_keyword_schema(pg: Pg) {
    pg.run(|server: &str, slug: &str| {
        both_modes(|mode_name, mode| {
            let externals = two_schemas("order", "order", "order", "hstore", HSTORE.from);
            let f = adopted_as(
                server,
                &format!("standing2447-keyword-{mode_name}-{slug}"),
                Kind::Supplied,
                &externals,
                HSTORE,
                &standing_docs("order"),
            );
            declare(&f, HSTORE.name, "order", HSTORE.to);
            planned(&f, mode);
            let out = f.apply_with(ALLOW, mode);
            assert_eq!(code(&out), 0, "{}", said(&out));
            assert_eq!(held(&f, "'hstore'"), "hstore@order@1.8");
        });
    });
}

/// Between the update and the move each pinned member is matched under the
/// schema it is still in, however the engine spells either schema: one named by
/// a keyword, and one named as one of the package's own routines is, whose local
/// name the translation must leave alone. PostgreSQL 18 only, as the others.
#[test]
#[ignore]
fn pinned_members_are_matched_between_an_update_and_a_move_whatever_the_schemas_are_called() {
    Pg::Current.run(|server: &str, slug: &str| {
        for (case, from, to) in [
            ("into", "ext", "order"),
            ("outof", "order", "moved"),
            ("named", "ext", "akeys"),
        ] {
            let f = moving_package(
                server,
                &format!("standing2447-spelled-{case}-{slug}"),
                HSTORE,
                from,
                to,
                &format!("{}; {}", role_installs_hstore(from), standing_docs(from)),
            );
            planned(&f, &[]);
            moved_and_settled_in(&f, HSTORE, from, to);
        }
    });
}

const AMBIGUOUS: Package = Package {
    name: "amb2447",
    from: "1.0",
    to: "1.1",
};

/// A pinned member prints as `ext.a.b()`, and so does a pinned routine of no
/// package. What an update removes is what the package held, not whatever
/// printed as one of its members did: 1.1 removes the member alone and applies,
/// 2.0 takes the other too and 3.0 takes one under a name of its own, and both
/// are refused.
fn beside_a_routine_that_prints_as_a_member_does(pg: Pg) {
    pg.run(|server: &str, slug: &str| {
        let setup = "CREATE SCHEMA \"ext.a\"; \
             CREATE FUNCTION \"ext.a\".b() RETURNS integer LANGUAGE sql AS 'SELECT 1'; \
             CREATE FUNCTION ext.\"by.hand\"() RETURNS integer LANGUAGE sql AS 'SELECT 1'; \
             ALTER FUNCTION \"ext.a\".b() OWNER TO {role}; \
             ALTER FUNCTION ext.\"by.hand\"() OWNER TO {role}; \
             ALTER FUNCTION ext.\"a.b\"() OWNER TO {role};";
        for (version, removed) in [
            ("1.1", None),
            ("2.0", Some("removed `ext.a.b()`")),
            ("3.0", Some("removed `ext.by.hand()`")),
        ] {
            let package = Package {
                to: version,
                ..AMBIGUOUS
            };
            let f = adopted(
                server,
                &format!("standing2447-prints-{}-{slug}", &version[..1]),
                package,
                setup,
            );
            declare(&f, package.name, "ext", package.to);
            planned(&f, &[]);
            match removed {
                None => applied(&f, package, &[]),
                Some(why) => refused_apply(&f, package, &[], why),
            }
        }
    });
}

/// A pinned member takes a type of a package that stays where it is, in the
/// schema its own package moves to, and one of its own package's, which moves.
/// Between the update and the move it is still the same routine.
/// PostgreSQL 18 only, as the others.
#[test]
#[ignore]
fn a_pinned_member_over_a_prerequisites_type_is_released_across_the_move() {
    Pg::Current.run(|server: &str, slug: &str| {
        let externals = |at: &str, version: &str| {
            format!(
                "CREATE SCHEMA IF NOT EXISTS ext; CREATE SCHEMA IF NOT EXISTS moved; \
                 CREATE EXTENSION pre2447 SCHEMA moved; \
                 CREATE EXTENSION dep2447 SCHEMA {at} VERSION '{version}'"
            )
        };
        let package = Package {
            name: "dep2447",
            from: "1.0",
            to: "1.1",
        };
        let f = adopted_as(
            server,
            &format!("standing2447-prerequisite-{slug}"),
            Kind::Server,
            &externals("ext", package.from),
            package,
            "ALTER FUNCTION ext.dep2447_takes(moved.pre2447_t, ext.dep2447_t) OWNER TO {role}",
        );
        declare(&f, package.name, "moved", package.to);
        planned(&f, &[]);
        let out = f.apply_with(MOVE_ALLOW, &[]);
        assert_eq!(code(&out), 0, "{}", said(&out));
        assert_eq!(held(&f, "'dep2447'"), "dep2447@moved@1.1");
    });
}

const OVERLOADED: Package = Package {
    name: "ovl2447",
    from: "1.0",
    to: "1.1",
};

/// The exclusions stand on the `integer` and `inet` overloads of `ext.===`; the
/// `text` one is older than both and unused. A plan holds each overload a
/// constraint uses, not whichever of the symbol is oldest, so 1.1, which drops
/// the unused one, applies, while a used one changed after planning is refused
/// before the update runs.
///
/// 2.0 replaces the `inet` one, which is in a family of the engine's own, where
/// the constraint does not hold it: the constraint is left pointing at nothing.
/// It does so only where the table holds a row, as the target's does and a
/// rehearsal's does not. A staged apply is refused by the comparison of the used
/// overload after the statement, and nothing else would stop it committing; a
/// plain one is refused by its own read of the catalog.
fn beside_an_operator_with_an_unused_overload(pg: Pg) {
    pg.run(|server: &str, slug: &str| {
        for version in ["1.1", "2.0"] {
            let package = Package {
                to: version,
                ..OVERLOADED
            };
            both_modes(|mode_name, mode| {
                let f = adopted(
                    server,
                    &format!("standing2447-ovl{}-{mode_name}-{slug}", &version[..1]),
                    package,
                    "CREATE TABLE app.docs (id integer PRIMARY KEY, n integer, b inet, \
                     CONSTRAINT docs_n EXCLUDE USING btree \
                     (n ext.ovl2447_int_ops WITH OPERATOR(ext.===)), \
                     CONSTRAINT docs_b EXCLUDE USING gist \
                     (b pg_catalog.inet_ops WITH OPERATOR(ext.===))); \
                     INSERT INTO app.docs VALUES (1, 1, NULL)",
                );
                declare(&f, package.name, "ext", package.to);
                planned(&f, mode);
                let plan: pbps_model::SavedPlan =
                    serde_json::from_slice(&std::fs::read(f.artifact()).unwrap()).unwrap();
                let held_by_the_plan: Vec<i64> = plan
                    .provider_pins
                    .iter()
                    .filter(|p| p.kind == pbps_model::ProviderKind::Operator)
                    .map(|p| p.oid)
                    .collect();
                let used = ["integer", "inet"].map(|of| {
                    super::scalar(
                        f.target(),
                        &format!("SELECT 'ext.===({of},{of})'::regoperator::oid::int8"),
                    )
                });
                assert_eq!(held_by_the_plan, used, "{:?}", plan.provider_pins);
                if version == "2.0" {
                    let why = if mode.is_empty() {
                        "cache lookup failed for operator"
                    } else {
                        "the operator `ext.===` changed since planning"
                    };
                    refused_apply(&f, package, mode, why);
                    return;
                }
                let owned_by = |role: &str| {
                    on_server(
                        f.target(),
                        &format!("ALTER OPERATOR ext.===(inet, inet) OWNER TO {role}"),
                    );
                };
                owned_by("pg_monitor");
                refused_apply(&f, package, mode, "the operator `ext.===` changed");
                owned_by("CURRENT_USER");
                applied(&f, package, mode);
            });
        }
    });
}

const ADOPTING: Package = Package {
    name: "adopt2447",
    from: "1.0",
    to: "1.1",
};

/// 1.1 brings a routine. On a target that holds a pinned routine of no package
/// that the script looks for, it renames that one and takes it in: the manifest
/// reads the same, but the package never held the routine, so its pin stays in
/// the comparison and the apply is refused. A routine the update really adds has
/// no pin, and applies beside a pinned routine it leaves alone. The dot keeps
/// each name out of what a pull declares.
fn beside_a_routine_an_update_takes_over(pg: Pg) {
    pg.run(|server: &str, slug: &str| {
        both_modes(|mode_name, mode| {
            for (case, taken) in [("hand", true), ("other", false)] {
                let name = format!("ext.\"adopt2447.{case}\"()");
                let f = adopted(
                    server,
                    &format!("standing2447-{case}-{mode_name}-{slug}"),
                    ADOPTING,
                    &format!(
                        "CREATE FUNCTION {name} RETURNS integer LANGUAGE sql AS 'SELECT 1'; \
                         ALTER FUNCTION {name} OWNER TO {{role}};"
                    ),
                );
                declare(&f, ADOPTING.name, "ext", ADOPTING.to);
                planned(&f, mode);
                if taken {
                    refused_apply(&f, ADOPTING, mode, "changed `ext.adopt2447.hand()`");
                } else {
                    applied(&f, ADOPTING, mode);
                }
            }
        });
    });
}

/// A package operator is named by a standing exclusion and by one the plan adds,
/// beside the package's update. The plan is refused for the added one, and the
/// refusal names it, not the constraint that may stay; with none standing it
/// names the added one all the same. PostgreSQL 18 only, as the others.
#[test]
#[ignore]
fn an_update_refused_for_an_added_exclusion_names_it() {
    Pg::Current.run(|server: &str, slug: &str| {
        const TABLE: &str = "CREATE TABLE app.docs (id integer PRIMARY KEY, b inet";
        const STANDING: &str = ", CONSTRAINT docs_b EXCLUDE USING gist \
             (b pg_catalog.inet_ops WITH OPERATOR(ext.===))";
        for (case, standing) in [("beside", STANDING), ("alone", "")] {
            let f = adopted(
                server,
                &format!("standing2447-named-{case}-{slug}"),
                OVERLOADED,
                &format!("{TABLE}{standing})"),
            );
            let path = f.d.dir.join("schema/app.docs.yml");
            let mut declared = std::fs::read_to_string(&path)
                .unwrap()
                .trim_end()
                .to_owned();
            if !declared.contains("exclude:") {
                declared.push_str("\nexclude:");
            }
            let added = "\n  docs_c:\n    method: gist\n    keys:\n      \
                 - {column: b, opclass: pg_catalog.inet_ops, operator: \"ext.===\"}\n";
            std::fs::write(&path, declared + added).unwrap();
            succeeds(f.d.run(&["plan"]));
            declare(&f, OVERLOADED.name, "ext", OVERLOADED.to);
            let out = f.plan(&[]);
            assert_ne!(code(&out), 0, "{}", said(&out));
            let said = said(&out);
            assert!(
                said.contains("update the package in a plan of its own first")
                    && said.contains("docs_c")
                    && !said.contains("docs_b"),
                "{case}: {said}"
            );
        }
    });
}

on_both_servers! {
    a_package_in_a_schema_named_by_a_keyword_is_updated_beside_its_standing_column => beside_a_column_in_a_keyword_schema,
    a_package_is_updated_beside_a_standing_index_on_its_class => beside_an_index,
    a_package_is_updated_beside_a_standing_exclusion_on_its_class_and_operator => beside_an_exclusion,
    a_package_is_updated_beside_standing_columns_of_its_type_and_not_beside_an_added_one => beside_a_column,
    a_package_is_updated_over_the_members_a_plan_pins => beside_pinned_members,
    a_package_a_role_installed_is_updated_over_its_pinned_members => of_a_package_a_role_installed,
    an_update_releases_only_what_the_package_held_whatever_a_routine_prints_as => beside_a_routine_that_prints_as_a_member_does,
    an_update_holds_each_operator_overload_an_exclusion_uses_and_no_other => beside_an_operator_with_an_unused_overload,
    an_update_keeps_a_pinned_routine_it_takes_over_in_the_comparison => beside_a_routine_an_update_takes_over,
}
