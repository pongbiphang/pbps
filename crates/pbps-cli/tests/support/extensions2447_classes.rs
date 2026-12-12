//! An operator class a package provides, named by an index key: read by the pull
//! when the package is managed, left out with the command that opts it in when it
//! is not, planned against a pinned provider, carried through a move of the
//! package without a rebuild, and listed when the package is dropped (#2447,
//! DEC-2447.14). Every case runs on both pinned engines, against the packages the
//! images ship (`pg_trgm`, `hstore`), on a confined scratch of the target's own
//! cluster; the move runs on the server scratch as E's does.

use super::rehearsal2379::{Fixture, Kind, Options};
use super::{
    Pg, code, on_each_server, on_server, scalar, stderr, stdout, succeeds, text_of, try_on_server,
};
use std::process::Output;

fn said(output: &Output) -> String {
    format!("{}{}", stdout(output), stderr(output))
}

/// The packages' own text, run on the target and on the scratch.
const PACKAGES: &str = "CREATE SCHEMA IF NOT EXISTS ext; \
    CREATE EXTENSION pg_trgm SCHEMA ext; CREATE EXTENSION hstore SCHEMA ext";

/// A table of the target's own, before anything is pulled, with the classes the
/// cases name.
const DOCS: &str = "CREATE TABLE app.docs (id integer PRIMARY KEY, body text, n integer, \
    h ext.hstore)";

/// A class that only shares a package's schema and shape: no `e` edge to it.
const LOOKALIKE: &str = "CREATE OPERATOR CLASS ext.fake_trgm_ops FOR TYPE text USING gin AS \
    OPERATOR 1 ext.% (text, text), FUNCTION 1 btint4cmp(int4, int4), \
    FUNCTION 2 ext.gin_extract_value_trgm(text, internal), \
    FUNCTION 3 ext.gin_extract_query_trgm(text, internal, int2, internal, internal, internal, internal), \
    FUNCTION 4 ext.gin_trgm_consistent(internal, int2, text, int4, internal, internal, internal, internal), \
    FUNCTION 6 ext.gin_trgm_triconsistent(internal, int2, text, int4, internal, internal, internal)";

fn fixture_on(server: &str, slug: &str, kind: Kind, externals: &'static str) -> Fixture {
    Fixture::new(
        server,
        slug,
        kind,
        &Options {
            externals: Some(externals),
            ..Options::default()
        },
    )
}

fn fixture(server: &str, slug: &str) -> Fixture {
    fixture_on(server, slug, Kind::Supplied, PACKAGES)
}

/// [`fixture`] with no resolver selected. A plan that drops a package cannot also ask the
/// resolver anything: the selected scratch holds the package and cannot describe it leaving,
/// so the combination is refused with "Plan the drop alone first" (DEC-2447.8,
/// `resolution.rs`). A table change such as `DROP INDEX` sends every kept surface of the
/// project to the resolver, so the drop is planned with none selected, as the other
/// extension-drop tests do.
fn fixture_unselected(server: &str, slug: &str) -> Fixture {
    Fixture::new(
        server,
        slug,
        Kind::Supplied,
        &Options {
            externals: Some(PACKAGES),
            unselected: true,
            ..Options::default()
        },
    )
}

fn pulled(f: &Fixture, packages: &[&str]) -> Output {
    let mut args = vec!["pull", "--force", "--db", f.target()];
    for name in packages {
        args.extend(["--extension", name]);
    }
    succeeds(f.d.run(&args))
}

/// The packages named, pulled, written and recorded the way an operator adopts
/// them, with `app.docs` on the target.
fn adopted(f: &Fixture, setup: &str, packages: &[&str]) {
    on_server(f.target(), setup);
    pulled(f, packages);
    f.d.commit();
    succeeds(f.d.run(&[
        "baseline",
        "--db",
        f.target(),
        "--reason",
        "adopt the packages",
    ]));
}

fn minted(f: &Fixture) {
    succeeds(f.d.run(&["plan"]));
    f.d.commit();
}

fn table_path(f: &Fixture) -> std::path::PathBuf {
    f.d.dir.join("schema/app.docs.yml")
}

fn table_file(f: &Fixture) -> String {
    std::fs::read_to_string(table_path(f)).unwrap_or_default()
}

fn saved(f: &Fixture) -> pbps_model::SavedPlan {
    serde_json::from_slice(&std::fs::read(f.artifact()).unwrap()).unwrap()
}

fn no_changes(out: &Output) {
    assert_eq!(code(out), 0, "{}", said(out));
    assert!(stdout(out).contains("No changes"), "{}", said(out));
}

/// The table as pulled, with one more index declared.
/// The index the apply test declares first.
const KEPT: &str = "  docs_trgm:\n    method: gin\n    keys:\n      - {column: body, opclass: ext.gin_trgm_ops}\n  \
    docs_expr:\n    method: gin\n    keys:\n      - {expression: \"lower(body)\", opclass: ext.gin_trgm_ops}\n";

fn with_index(base: &str, index: &str) -> String {
    format!("{}indexes:\n{index}", base.trim_end().to_owned() + "\n")
}

/// With its package managed, an index on a provider's class is pulled as written,
/// baselined and planned as no change; with the package not managed it is left
/// out and the command is named; a lookalike, and a class with parameters, are
/// left out whatever the package.
#[test]
#[ignore = "needs live PostgreSQL 16 and 18"]
fn a_provider_class_is_read_when_its_package_is_managed_and_left_out_by_name_when_not() {
    on_each_server(|server, slug| {
        let f = fixture(server, &format!("classes2447-pull-{slug}"));
        adopted(
            &f,
            &format!(
                "{DOCS}; CREATE INDEX docs_trgm ON app.docs USING gin (body ext.gin_trgm_ops); \
                 CREATE INDEX docs_fuzzy ON app.docs USING gist (lower(body) ext.gist_trgm_ops); \
                 CREATE INDEX docs_expr ON app.docs USING gin (lower(body) ext.gin_trgm_ops)"
            ),
            &["pg_trgm", "hstore"],
        );
        let table = table_file(&f);
        // The GIN expression key is read back, so a declaration of it is a no-op plan.
        assert!(
            table.contains("docs_expr") && table.contains("lower(body)"),
            "{table}"
        );
        for held in ["ext.gin_trgm_ops", "ext.gist_trgm_ops"] {
            assert!(table.contains(held), "{held}:\n{table}");
        }
        no_changes(&succeeds(f.d.run(&["plan", "--db", f.target()])));
        succeeds(f.d.run(&["verify", "--db", f.target()]));

        // Negatives: a class nobody owns, and a class with parameters, are named.
        let g = fixture(server, &format!("classes2447-left-{slug}"));
        on_server(
            g.target(),
            &format!(
                "{DOCS}; {LOOKALIKE}; \
                 CREATE INDEX docs_fake ON app.docs USING gin (body ext.fake_trgm_ops); \
                 CREATE INDEX docs_param ON app.docs USING gist (body ext.gist_trgm_ops (siglen=32)); \
                 CREATE INDEX docs_trgm ON app.docs USING gin (body ext.gin_trgm_ops); \
                 CREATE INDEX docs_plain_expr ON app.docs USING gin ((body::jsonb))"
            ),
        );
        let out = pulled(&g, &["pg_trgm", "hstore"]);
        let notes = said(&out);
        assert!(
            notes.contains("docs_fake") && notes.contains("which no package owns"),
            "{notes}"
        );
        assert!(
            notes.contains("docs_param") && notes.contains("operator class parameters"),
            "{notes}"
        );
        let table = table_file(&g);
        assert!(
            table.contains("docs_trgm") && table.contains("ext.gin_trgm_ops"),
            "{table}"
        );
        assert!(
            !table.contains("docs_fake") && !table.contains("docs_param"),
            "{table}"
        );

        // Negative: with only `hstore` managed the class's package is not, and the
        // command that opts it in is named.
        let h = fixture(server, &format!("classes2447-unmanaged-{slug}"));
        on_server(
            h.target(),
            &format!(
                "{DOCS}; CREATE INDEX docs_trgm ON app.docs USING gin (body ext.gin_trgm_ops)"
            ),
        );
        let notes = said(&pulled(&h, &["hstore"]));
        assert!(
            notes.contains("docs_trgm") && notes.contains("pbps pull --extension pg_trgm"),
            "{notes}"
        );
        assert!(!table_file(&h).contains("docs_trgm"));
    });
}

/// A new index on a provider's class is planned against a pinned provider,
/// applied, read back and planned again as no change; the pin names the package,
/// and the apply refuses when the class's family gains a member after the plan.
/// Each declaration the engine or the model would refuse is refused by name at
/// plan.
fn a_new_index_on_a_provider_class_is_pinned_applied_and_refused_when_the_class_changes(pg: Pg) {
    pg.run(|server, slug| {
        let f = fixture(server, &format!("classes2447-add-{slug}"));
        adopted(&f, DOCS, &["pg_trgm", "hstore"]);
        let base = table_file(&f);
        let declare = |index: &str| {
            std::fs::write(table_path(&f), with_index(&base, index)).unwrap();
        };
        declare(KEPT);
        minted(&f);
        let out = f.plan(&[]);
        assert_eq!(code(&out), 0, "{}", said(&out));
        let plan = saved(&f);
        assert_eq!(plan.version, pbps_model::plan::CURRENT_VERSION);
        let pin = plan
            .provider_pins
            .iter()
            .find(|p| p.name == "gin_trgm_ops")
            .unwrap_or_else(|| panic!("{:#?}", plan.provider_pins));
        assert_eq!(pin.kind, pbps_model::ProviderKind::Class);
        assert_eq!((pin.schema.as_str(), pin.method.as_str()), ("ext", "gin"));
        assert!(!pin.planned);
        assert_eq!(
            pin.provider
                .as_ref()
                .expect("the provider is pinned")
                .extension,
            "pg_trgm"
        );

        // The family gains a member after the plan: the digest holds it.
        on_server(
            f.target(),
            "ALTER OPERATOR FAMILY ext.gin_trgm_ops USING gin ADD OPERATOR 20 ext.<% (text, text)",
        );
        let refused = f.apply("destructive");
        assert_ne!(code(&refused), 0, "{}", said(&refused));
        assert!(
            said(&refused).contains("changed since planning"),
            "{}",
            said(&refused)
        );
        on_server(
            f.target(),
            "ALTER OPERATOR FAMILY ext.gin_trgm_ops USING gin DROP OPERATOR 20 (text, text)",
        );

        succeeds(f.plan(&[]));
        succeeds(f.apply("destructive"));
        // Both the column key and the expression key are built on the class, and the
        // expression reads back byte for byte: the next plan is no change.
        assert_eq!(
            scalar(
                f.target(),
                "SELECT count(*) FROM pg_index i JOIN pg_opclass oc ON oc.oid = i.indclass[0] \
                 WHERE i.indexrelid IN ('app.docs_trgm'::regclass, 'app.docs_expr'::regclass) \
                 AND oc.opcname = 'gin_trgm_ops'"
            ),
            2
        );
        no_changes(&succeeds(f.d.run(&["plan", "--db", f.target()])));
        succeeds(f.d.run(&["verify", "--db", f.target()]));

        // Negatives, each refused at plan and by name, writing nothing.
        on_server(f.target(), LOOKALIKE);
        for (what, index, expected) in [
            (
                "a lookalike",
                "  docs_x:\n    method: gin\n    keys:\n      - {column: body, opclass: ext.fake_trgm_ops}\n",
                "not a member of any extension",
            ),
            (
                "a class for another type",
                "  docs_x:\n    method: gin\n    keys:\n      - {column: n, opclass: ext.gin_trgm_ops}\n",
                "is for `text`",
            ),
            (
                "a bare key on a package's default class",
                "  docs_x:\n    method: gin\n    keys:\n      - {column: h}\n",
                "`opclass: ext.gin_hstore_ops`",
            ),
            (
                "a class under a method it is not for",
                "  docs_x:\n    method: gist\n    keys:\n      - {column: body, opclass: ext.gin_trgm_ops}\n",
                "gin_trgm_ops",
            ),
            (
                "a GIN expression key under no class",
                "  docs_x:\n    method: gin\n    keys:\n      - {expression: \"lower(body)\"}\n",
                "over the expression",
            ),
            (
                "a class of a schema no declared package stands in",
                "  docs_x:\n    method: gin\n    keys:\n      - {column: body, opclass: other.gin_trgm_ops}\n",
                "declares no extension in schema",
            ),
        ] {
            // The applied index stays declared, so only the new one is in question.
            std::fs::write(table_path(&f), with_index(&base, &format!("{KEPT}{index}"))).unwrap();
            let out = f.plan(&[]);
            assert_ne!(code(&out), 0, "{what}: {}", said(&out));
            assert!(said(&out).contains(expected), "{what}: {}", said(&out));
        }
    });
}

on_both_servers! {
    a_new_index_on_a_provider_class_is_pinned_applied_and_refused_when_the_class_changes => a_new_index_on_a_provider_class_is_pinned_applied_and_refused_when_the_class_changes,
}

/// A package is not updated in the plan that uses its class: the class's digest
/// would move under the plan that approved it. The update goes in a plan of its
/// own, which is not refused.
#[test]
#[ignore = "needs live PostgreSQL 16 and 18"]
fn a_package_update_beside_a_use_of_its_class_is_refused_by_name() {
    on_each_server(|server, slug| {
        // The oldest version the image offers, so that an update has somewhere to go.
        let f = fixture_on(
            server,
            &format!("classes2447-update-{slug}"),
            Kind::Supplied,
            "CREATE SCHEMA IF NOT EXISTS ext; \
             DO $$ DECLARE v text; BEGIN \
               SELECT version INTO v FROM pg_available_extension_versions \
                WHERE name = 'pg_trgm' AND version <> (SELECT default_version \
                  FROM pg_available_extensions WHERE name = 'pg_trgm') \
                ORDER BY version LIMIT 1; \
               EXECUTE format('CREATE EXTENSION pg_trgm VERSION %L SCHEMA ext', v); \
             END $$",
        );
        adopted(
            &f,
            DOCS.replace(", h ext.hstore", "").as_str(),
            &["pg_trgm"],
        );
        let base = table_file(&f);
        let declaration = f.d.dir.join("schema/extensions/pg_trgm.yml");
        let text = std::fs::read_to_string(&declaration).unwrap();
        let current = text_of(
            f.target(),
            "SELECT extversion FROM pg_extension WHERE extname = 'pg_trgm'",
        );
        let newest = text_of(
            f.target(),
            "SELECT default_version FROM pg_available_extensions WHERE name = 'pg_trgm'",
        );
        assert_ne!(current, newest, "the image offers an update");
        std::fs::write(&declaration, text.replace(&current, &newest)).unwrap();
        std::fs::write(
            table_path(&f),
            with_index(
                &base,
                "  docs_trgm:\n    method: gin\n    keys:\n      - {column: body, opclass: ext.gin_trgm_ops}\n",
            ),
        )
        .unwrap();
        f.d.commit();
        let out = f.plan(&[]);
        assert_ne!(code(&out), 0, "{}", said(&out));
        // Refused by name, naming the index and the way out. The versions differ
        // because the plan asks for the update, so it is not told to bring them
        // together (DEC-2447.15).
        let text = said(&out);
        assert!(
            text.contains("update the package in a plan of its own first")
                && text.contains("gin_trgm_ops")
                && text.contains("docs_trgm"),
            "{text}"
        );
        // Negative: the same update without the use is planned.
        std::fs::write(table_path(&f), &base).unwrap();
        f.d.commit();
        let out = f.plan(&[]);
        assert_eq!(code(&out), 0, "{}", said(&out));
    });
}

/// A move of the package carries the class: it keeps its OID and the index keeps
/// its `indclass`, so the index is not rebuilt, and the declarations that spell
/// the schema are re-planned as the text changes they are.
#[test]
#[ignore = "needs live PostgreSQL 16 and 18"]
fn a_move_of_the_package_carries_its_class_without_rebuilding_the_index() {
    on_each_server(|server, slug| {
        // The rehearsal of a move runs as the scratch's role, which is a
        // superuser on the server scratch only (PostgreSQL 18 here), as E's.
        if slug != "PBPS_TEST_PG_DB" {
            return;
        }
        let f = fixture_on(
            server,
            &format!("classes2447-move-{slug}"),
            Kind::Server,
            PACKAGES,
        );
        adopted(
            &f,
            &format!(
                "{DOCS}; CREATE INDEX docs_trgm ON app.docs USING gin (body ext.gin_trgm_ops)"
            ),
            &["pg_trgm", "hstore"],
        );
        let index_oid = scalar(f.target(), "SELECT 'app.docs_trgm'::regclass::oid::int8");
        let class_oid = scalar(
            f.target(),
            "SELECT oc.oid::int8 FROM pg_opclass oc WHERE oc.opcname = 'gin_trgm_ops'",
        );
        on_server(f.target(), "CREATE SCHEMA moved");
        let text = table_file(&f).replace("ext.gin_trgm_ops", "moved.gin_trgm_ops");
        std::fs::write(table_path(&f), text).unwrap();
        let declaration = f.d.dir.join("schema/extensions/pg_trgm.yml");
        let text = std::fs::read_to_string(&declaration).unwrap();
        std::fs::write(&declaration, text.replace("schema: ext", "schema: moved")).unwrap();
        f.d.commit();
        let out = f.plan(&[]);
        assert_eq!(code(&out), 0, "{}", said(&out));
        let kinds: Vec<String> = saved(&f)
            .changes
            .changes
            .iter()
            .map(|c| format!("{:?}", c.change))
            .collect();
        assert!(
            kinds.iter().any(|k| k.starts_with("SetExtensionSchema")),
            "{kinds:#?}"
        );
        assert!(
            !kinds
                .iter()
                .any(|k| k.starts_with("DropIndex") || k.starts_with("AddIndex")),
            "the index is carried, never rebuilt: {kinds:#?}"
        );
        succeeds(f.apply("rename,extension-code,destructive"));
        assert_eq!(
            scalar(f.target(), "SELECT 'app.docs_trgm'::regclass::oid::int8"),
            index_oid
        );
        assert_eq!(
            scalar(
                f.target(),
                "SELECT oc.oid::int8 FROM pg_opclass oc JOIN pg_namespace n ON n.oid = oc.opcnamespace \
                 WHERE oc.opcname = 'gin_trgm_ops' AND n.nspname = 'moved'"
            ),
            class_oid,
            "the class keeps its OID through the move"
        );
        no_changes(&succeeds(f.d.run(&["plan", "--db", f.target()])));
        succeeds(f.d.run(&["verify", "--db", f.target()]));
    });
}

/// A package whose class an index uses is not dropped while the index stays
/// declared, and the refusal names the index; dropping the index in the same plan
/// removes it first.
#[test]
#[ignore = "needs live PostgreSQL 16 and 18"]
fn dropping_a_package_lists_the_index_on_its_class_and_removes_it_first() {
    on_each_server(|server, slug| {
        let f = fixture_unselected(server, &format!("classes2447-drop-{slug}"));
        adopted(&f, DOCS, &["pg_trgm", "hstore"]);
        let base = table_file(&f);
        std::fs::write(table_path(&f), with_index(&base, KEPT)).unwrap();
        minted(&f);
        succeeds(f.plan(&[]));
        succeeds(f.apply("destructive"));
        std::fs::remove_file(f.d.dir.join("schema/extensions/pg_trgm.yml")).unwrap();
        succeeds(f.d.run(&[
            "drop-extension",
            "pg_trgm",
            "--reason",
            "not needed any more",
        ]));
        f.d.commit();
        let out = f.plan(&[]);
        assert_ne!(code(&out), 0, "{}", said(&out));
        assert!(
            said(&out).contains("docs_trgm")
                && said(&out).contains("docs_expr")
                && said(&out).contains("pg_trgm"),
            "{}",
            said(&out)
        );
        // The declaration no longer holds either index (the table file is back to its base,
        // which has none), so the same plan removes both, and the package after them.
        std::fs::write(table_path(&f), &base).unwrap();
        f.d.commit();
        let out = f.plan(&[]);
        assert_eq!(code(&out), 0, "{}", said(&out));
        let kinds: Vec<String> = saved(&f)
            .changes
            .changes
            .iter()
            .map(|c| format!("{:?}", c.change))
            .collect();
        let at = |needle: &str| {
            kinds
                .iter()
                .position(|k| k.starts_with("DropIndex") && k.contains(needle))
                .unwrap_or_else(|| panic!("no DropIndex of {needle} in {kinds:#?}"))
        };
        let package = kinds
            .iter()
            .position(|k| k.starts_with("DropExtension"))
            .unwrap_or_else(|| panic!("no DropExtension in {kinds:#?}"));
        assert!(
            at("docs_trgm") < package && at("docs_expr") < package,
            "both indexes go before the package: {kinds:#?}"
        );
        succeeds(f.apply("destructive"));
        assert_eq!(
            scalar(
                f.target(),
                "SELECT count(*) FROM pg_extension WHERE extname = 'pg_trgm'"
            ),
            0
        );
        assert_eq!(
            scalar(
                f.target(),
                "SELECT count(*) FROM pg_class WHERE relname = 'docs_trgm'"
            ),
            0
        );
    });
}

/// Two packages on one multi-key GIN index: pg_trgm's class on `body` and intarray's on
/// `arr`. The index is held when both are managed, and left out when either is not, naming
/// the other (DEC-2447.14). Recording one package per index kept it beside an unmanaged one.
#[test]
#[ignore = "needs live PostgreSQL 16 and 18"]
fn an_index_on_the_classes_of_two_packages_is_left_out_unless_both_are_managed() {
    const TWO: &str = "CREATE SCHEMA IF NOT EXISTS ext; \
        CREATE EXTENSION pg_trgm SCHEMA ext; CREATE EXTENSION intarray SCHEMA ext";
    // `DOCS` has an hstore column; this fixture installs no hstore, so it has its own table.
    const TABLE: &str = "CREATE TABLE app.docs (id integer PRIMARY KEY, body text, arr integer[])";
    const INDEX: &str = "CREATE INDEX docs_two ON app.docs USING gin \
        (body ext.gin_trgm_ops, arr ext.gin__int_ops)";
    on_each_server(|server, slug| {
        let f = fixture_on(
            server,
            &format!("classes2447-two-{slug}"),
            Kind::Supplied,
            TWO,
        );
        adopted(&f, &format!("{TABLE}; {INDEX}"), &["pg_trgm", "intarray"]);
        assert!(table_file(&f).contains("docs_two"), "{}", table_file(&f));
        no_changes(&succeeds(f.d.run(&["plan", "--db", f.target()])));

        // Negative: with either package alone the index is left out and the other named.
        for (managed, other) in [("pg_trgm", "intarray"), ("intarray", "pg_trgm")] {
            let g = fixture_on(
                server,
                &format!("classes2447-two-{managed}-{slug}"),
                Kind::Supplied,
                TWO,
            );
            on_server(g.target(), &format!("{TABLE}; {INDEX}"));
            let notes = said(&pulled(&g, &[managed]));
            assert!(
                notes.contains("docs_two")
                    && notes.contains(&format!("pbps pull --extension {other}")),
                "{managed}: {notes}"
            );
            assert!(!table_file(&g).contains("docs_two"), "{managed}");
        }
    });
}

/// `text` without the top-level section `key` and what is indented under it.
fn without_section(text: &str, key: &str) -> String {
    let mut inside = false;
    let kept: Vec<&str> = text
        .lines()
        .filter(|line| {
            if line.starts_with(&format!("{key}:")) {
                inside = true;
            } else if !line.is_empty() && !line.starts_with(' ') {
                inside = false;
            }
            !inside
        })
        .collect();
    assert!(kept.len() < text.lines().count(), "no `{key}` in:\n{text}");
    kept.join("\n") + "\n"
}

/// The declarations stop managing `package`, with the intent recorded.
fn retire(f: &Fixture, package: &str) {
    std::fs::remove_file(f.d.dir.join(format!("schema/extensions/{package}.yml"))).unwrap();
    succeeds(f.d.run(&["drop-extension", package, "--reason", "not needed any more"]));
}

/// Plans the declarations, requires the change `removes` (its kind and a name it
/// holds) ahead of every `DropExtension`, applies, and requires the packages gone,
/// an empty second plan and a clean verify.
fn removed_in_one_plan(f: &Fixture, removes: (&str, &str), packages: &[&str]) {
    f.d.commit();
    let out = f.plan(&[]);
    assert_eq!(code(&out), 0, "{}", said(&out));
    let kinds: Vec<String> = saved(f)
        .changes
        .changes
        .iter()
        .map(|c| format!("{:?}", c.change))
        .collect();
    let user = kinds
        .iter()
        .position(|k| k.contains(removes.0) && k.contains(removes.1))
        .unwrap_or_else(|| panic!("no {removes:?} in {kinds:#?}"));
    let first = kinds
        .iter()
        .position(|k| k.contains("DropExtension"))
        .unwrap_or_else(|| panic!("no DropExtension in {kinds:#?}"));
    assert!(
        user < first,
        "{removes:?} goes before the package: {kinds:#?}"
    );
    succeeds(f.apply("rename,destructive"));
    for package in packages {
        assert_eq!(
            scalar(
                f.target(),
                &format!("SELECT count(*) FROM pg_extension WHERE extname = '{package}'")
            ),
            0,
            "{package}"
        );
    }
    no_changes(&succeeds(f.d.run(&["plan", "--db", f.target()])));
    succeeds(f.d.run(&["verify", "--db", f.target()]));
}

/// A role that owns none of the packages: a routine it owns is one a plan pins.
fn stranger(f: &Fixture, server: &str, tag: &str) -> String {
    let role = format!("pbps2448_{tag}_{}", std::process::id()).to_lowercase();
    on_server(server, &format!("CREATE ROLE {role}"));
    on_server(f.target(), &format!("GRANT USAGE ON SCHEMA ext TO {role}"));
    role
}

fn without_pg_trgm(f: &Fixture) {
    std::fs::remove_file(f.d.dir.join("schema/extensions/pg_trgm.yml")).unwrap();
    succeeds(f.d.run(&["drop-extension", "pg_trgm", "--reason", "retire"]));
}

/// Applies the saved plan, then requires the package gone, an empty second plan
/// and a clean verify.
fn applied_without_pg_trgm(f: &Fixture, allow: &str) {
    succeeds(f.apply(allow));
    assert_eq!(
        scalar(
            f.target(),
            "SELECT count(*) FROM pg_extension WHERE extname = 'pg_trgm'"
        ),
        0
    );
    // Through the environment: a pinned routine that stays needs its key.
    no_changes(&succeeds(f.plan(&[])));
    succeeds(f.d.run(&["verify", "--db", f.target()]));
}

/// A plan pins a package's routine that a role short of a superuser owns, and
/// its own `DROP EXTENSION` takes it. The checks after the statements leave it
/// out, and still hold it until then (DEC-2448.11).
#[test]
#[ignore = "needs live PostgreSQL 16 and 18"]
fn a_package_is_dropped_with_the_pinned_routines_it_takes_with_it() {
    on_each_server(|server, slug| {
        let f = fixture_unselected(server, &format!("drop2448-pins-{slug}"));
        adopted(&f, "", &["pg_trgm", "hstore"]);
        let role = stranger(&f, server, &format!("pins_{slug}"));
        // Argument types the manifest and the pin read spell differently.
        let consistent = "ext.gtrgm_consistent(internal, text, smallint, oid, internal)";
        on_server(
            f.target(),
            &format!(
                "ALTER FUNCTION ext.similarity(text, text) OWNER TO {role}; \
                 ALTER FUNCTION {consistent} OWNER TO {role}; \
                 CREATE FUNCTION ext.outside() RETURNS integer LANGUAGE sql AS 'SELECT 1'; \
                 ALTER FUNCTION ext.outside() OWNER TO {role}"
            ),
        );
        without_pg_trgm(&f);
        f.d.commit();
        succeeds(f.plan(&[]));
        let pinned = saved(&f).routine_pins.expect("routine pins").routines;
        let pinned: Vec<&str> = pinned.values().map(|p| p.signature.as_str()).collect();
        for name in ["ext.similarity(", "ext.gtrgm_consistent(", "ext.outside("] {
            assert!(pinned.iter().any(|s| s.starts_with(name)), "{pinned:?}");
        }
        // Negative: while the package stands, and for a routine of no package,
        // a change after approval is still refused.
        for (change, back, named) in [
            (
                "ALTER FUNCTION ext.similarity(text, text) COST 7",
                "ALTER FUNCTION ext.similarity(text, text) COST 1",
                "ext.similarity",
            ),
            (
                "ALTER FUNCTION ext.outside() COST 7",
                "ALTER FUNCTION ext.outside() COST 100",
                "ext.outside",
            ),
        ] {
            on_server(f.target(), change);
            let refused = f.apply("destructive,extension-code");
            assert_eq!(code(&refused), 1, "{}", said(&refused));
            let text = said(&refused);
            assert!(
                text.contains("pinned routines changed") && text.contains(named),
                "{text}"
            );
            on_server(f.target(), back);
        }
        applied_without_pg_trgm(&f, "destructive,extension-code");
    });
}

/// The same for a routine only a review admits: a recorded conversion calls it
/// before the plan drops its package (DEC-2448.11).
#[test]
#[ignore = "needs live PostgreSQL 16 and 18"]
fn a_package_is_dropped_with_the_reviewed_routine_its_conversion_calls() {
    on_each_server(|server, slug| {
        let f = fixture_unselected(server, &format!("drop2448-reviewed-{slug}"));
        adopted(&f, DOCS, &["pg_trgm", "hstore"]);
        let role = stranger(&f, server, &format!("reviewed_{slug}"));
        on_server(
            f.target(),
            &format!("ALTER FUNCTION ext.similarity(text, text) OWNER TO {role}"),
        );
        let config = f.d.dir.join("pbps.yml");
        let current = std::fs::read_to_string(&config).unwrap();
        std::fs::write(&config, format!("{current}pin_type_routines: true\n")).unwrap();
        let table = table_file(&f);
        let real = table.replace("body:\n    type: text", "body:\n    type: real");
        assert_ne!(real, table, "{table}");
        std::fs::write(table_path(&f), real).unwrap();
        without_pg_trgm(&f);
        succeeds(f.d.run(&[
            "convert",
            "app.docs.body",
            "--using",
            "ext.similarity(body, 'abc')",
            "--from",
            "text",
        ]));
        f.d.commit();
        succeeds(f.plan(&[]));
        let reviewed = saved(&f).type_routines;
        assert_eq!(reviewed.len(), 1, "{reviewed:?}");
        assert_eq!(reviewed[0].name, "similarity");
        let allow = "destructive,extension-code,narrowing";

        // Negative: replaced after approval, it is still refused.
        on_server(
            f.target(),
            "ALTER FUNCTION ext.similarity(text, text) COST 7",
        );
        let refused = f.apply(allow);
        assert_eq!(code(&refused), 1, "{}", said(&refused));
        assert!(
            said(&refused).contains("reviewed type routines changed"),
            "{}",
            said(&refused)
        );
        on_server(
            f.target(),
            "ALTER FUNCTION ext.similarity(text, text) COST 1",
        );
        applied_without_pg_trgm(&f, allow);
    });
}

/// A package's domain and composite are pinned as types, with no provider on
/// the pin. The plan's own drop takes them with its package, whose sealed
/// manifest lists them; every other type stays held (DEC-2448.11).
#[test]
#[ignore = "needs live PostgreSQL 16 and 18"]
fn a_package_is_dropped_with_the_table_that_uses_its_domain_and_composite() {
    const TYPES: &str = "CREATE SCHEMA IF NOT EXISTS ext; CREATE EXTENSION cube SCHEMA ext; \
        CREATE EXTENSION earthdistance SCHEMA ext; CREATE EXTENSION lo SCHEMA ext; \
        CREATE EXTENSION tablefunc SCHEMA ext; CREATE DOMAIN ext.\"order\" AS integer; \
        ALTER EXTENSION earthdistance ADD DOMAIN ext.\"order\"";
    const USES: &str = "CREATE TABLE app.docs (id integer PRIMARY KEY, place ext.earth, \
        blob ext.lo, pair ext.tablefunc_crosstab_2, rank ext.\"order\")";
    on_each_server(|server, slug| {
        let f = Fixture::new(
            server,
            &format!("drop2448-types-{slug}"),
            Kind::Supplied,
            &Options {
                externals: Some(TYPES),
                unselected: true,
                ..Options::default()
            },
        );
        adopted(&f, USES, &["cube", "earthdistance", "lo", "tablefunc"]);
        std::fs::remove_file(table_path(&f)).unwrap();
        for package in ["earthdistance", "tablefunc"] {
            let declared = format!("schema/extensions/{package}.yml");
            std::fs::remove_file(f.d.dir.join(declared)).unwrap();
        }
        succeeds(f.d.run(&[
            "intent",
            "--drop-extension",
            "earthdistance",
            "retire",
            "--drop-extension",
            "tablefunc",
            "retire",
            "--drop-table",
            "app.docs",
            "retire",
        ]));
        f.d.commit();
        succeeds(f.plan(&[]));
        let pins = saved(&f).type_pins;
        // `order` is a keyword, which the manifest names in quotes.
        for name in ["earth", "lo", "order", "tablefunc_crosstab_2"] {
            let pin = pins.iter().find(|p| p.name == name);
            assert!(pin.is_some_and(|p| p.provider.is_none()), "{pins:?}");
        }
        let allow = "destructive,extension-code";
        // Negative: the type of a package that stays, and one of a package that
        // goes while it is still installed, are held to their pins.
        for domain in ["lo", "earth"] {
            let change = format!("ALTER DOMAIN ext.{domain} SET NOT NULL");
            on_server(f.target(), &change);
            let refused = f.apply(allow);
            assert_eq!(code(&refused), 1, "{}", said(&refused));
            let needle = format!("the referenced type `ext.{domain}` changed since planning");
            assert!(said(&refused).contains(&needle), "{}", said(&refused));
            on_server(
                f.target(),
                &format!("ALTER DOMAIN ext.{domain} DROP NOT NULL"),
            );
        }
        succeeds(f.apply(allow));
        assert_eq!(
            scalar(
                f.target(),
                "SELECT count(*) FROM pg_extension \
                 WHERE extname IN ('earthdistance', 'tablefunc')"
            ),
            0
        );
        assert_eq!(
            scalar(
                f.target(),
                "SELECT count(*) FROM pg_extension WHERE extname IN ('cube', 'lo')"
            ),
            2
        );
        no_changes(&succeeds(f.plan(&[])));
        succeeds(f.d.run(&["verify", "--db", f.target()]));
    });
}

/// An exclusion constraint blocks the removal through its index: retired and
/// dropped in the same plan, it goes first (DEC-2448.9).
#[test]
#[ignore = "needs live PostgreSQL 16 and 18"]
fn a_package_is_dropped_with_the_exclusion_that_uses_it() {
    const EXCLUSION: &str = "ALTER TABLE app.docs ADD CONSTRAINT docs_ex \
        EXCLUDE USING gist (body ext.gist_trgm_ops WITH OPERATOR(ext.%))";
    on_each_server(|server, slug| {
        let f = fixture_unselected(server, &format!("drop2448-excl-{slug}"));
        adopted(&f, &format!("{DOCS}; {EXCLUSION}"), &["pg_trgm", "hstore"]);
        std::fs::write(table_path(&f), without_section(&table_file(&f), "exclude")).unwrap();
        succeeds(f.d.run(&[
            "drop-exclusion",
            "app.docs",
            "docs_ex",
            "--reason",
            "not needed any more",
        ]));
        retire(&f, "pg_trgm");
        removed_in_one_plan(&f, ("SetExclusion", "docs_ex"), &["pg_trgm"]);
    });
}

/// The declarations move `app.docs` to `new.docs`, without its top-level
/// section `key`, with the rename recorded.
fn moved_without(f: &Fixture, key: &str) {
    let text = without_section(&table_file(f), key).replace("table: app.docs", "table: new.docs");
    std::fs::write(f.d.dir.join("schema/new.docs.yml"), text).unwrap();
    std::fs::remove_file(table_path(f)).unwrap();
    succeeds(f.d.run(&["rename-table", "app.docs", "new.docs"]));
}

/// A plan that moves a table to another schema and drops what held the package
/// there is one plan: the target names the blocker in the old schema (DEC-2448.9).
#[test]
#[ignore = "needs live PostgreSQL 16 and 18"]
fn a_package_is_dropped_with_the_index_of_a_table_the_plan_moves() {
    const INDEX: &str = "CREATE INDEX docs_trgm ON app.docs USING gin (body ext.gin_trgm_ops)";
    on_each_server(|server, slug| {
        let f = fixture_unselected(server, &format!("drop2448-moved-ix-{slug}"));
        adopted(
            &f,
            &format!("{DOCS}; CREATE SCHEMA new; {INDEX}"),
            &["pg_trgm", "hstore"],
        );
        moved_without(&f, "indexes");
        retire(&f, "pg_trgm");
        removed_in_one_plan(&f, ("DropIndex", "docs_trgm"), &["pg_trgm"]);
    });
}

/// The same for an exclusion constraint, which blocks through its index.
#[test]
#[ignore = "needs live PostgreSQL 16 and 18"]
fn a_package_is_dropped_with_the_exclusion_of_a_table_the_plan_moves() {
    const EXCLUSION: &str = "ALTER TABLE app.docs ADD CONSTRAINT docs_ex \
        EXCLUDE USING gist (body ext.gist_trgm_ops WITH OPERATOR(ext.%))";
    on_each_server(|server, slug| {
        let f = fixture_unselected(server, &format!("drop2448-moved-ex-{slug}"));
        adopted(
            &f,
            &format!("{DOCS}; CREATE SCHEMA new; {EXCLUSION}"),
            &["pg_trgm", "hstore"],
        );
        moved_without(&f, "exclude");
        succeeds(f.d.run(&[
            "drop-exclusion",
            "new.docs",
            "docs_ex",
            "--reason",
            "not needed any more",
        ]));
        retire(&f, "pg_trgm");
        removed_in_one_plan(&f, ("SetExclusion", "docs_ex"), &["pg_trgm"]);
    });
}

/// An index built again under its name without the package frees it: the old one
/// goes before the package (DEC-2448.9).
#[test]
#[ignore = "needs live PostgreSQL 16 and 18"]
fn a_package_is_dropped_beside_an_index_rebuilt_without_it() {
    const INDEX: &str = "CREATE INDEX docs_trgm ON app.docs USING gin (body ext.gin_trgm_ops)";
    on_each_server(|server, slug| {
        let f = fixture_unselected(server, &format!("drop2448-rebuild-{slug}"));
        adopted(&f, &format!("{DOCS}; {INDEX}"), &["pg_trgm", "hstore"]);
        let base = without_section(&table_file(&f), "indexes");
        retire(&f, "pg_trgm");
        // Negative: built again under another class of the same package, the new index
        // is refused when planned, not left for the apply to fail on.
        std::fs::write(
            table_path(&f),
            with_index(
                &base,
                "  docs_trgm:\n    method: gist\n    keys:\n      \
                 - {column: body, opclass: ext.gist_trgm_ops}\n",
            ),
        )
        .unwrap();
        f.d.commit();
        let out = f.plan(&[]);
        assert_ne!(code(&out), 0, "{}", said(&out));
        assert!(said(&out).contains("pg_trgm"), "{}", said(&out));
        std::fs::write(
            table_path(&f),
            with_index(&base, "  docs_trgm:\n    columns: [body]\n"),
        )
        .unwrap();
        removed_in_one_plan(&f, ("DropIndex", "docs_trgm"), &["pg_trgm"]);
        assert_eq!(
            scalar(
                f.target(),
                "SELECT count(*) FROM pg_class c JOIN pg_am a ON a.oid = c.relam \
                  WHERE c.relname = 'docs_trgm' AND a.amname = 'btree'"
            ),
            1
        );
    });
}

/// A dropped table takes its columns, default, check, index and exclusion on the
/// packages with it, so they do not hold the packages (DEC-2448.9). A use on a
/// table that stays is still refused, and named.
#[test]
#[ignore = "needs live PostgreSQL 16 and 18"]
fn a_package_is_dropped_with_the_table_that_uses_it_and_not_past_a_use_that_stays() {
    const TABLES: &str = "CREATE TABLE app.docs (id integer PRIMARY KEY, body text); \
        CREATE INDEX docs_trgm ON app.docs USING gin (body ext.gin_trgm_ops); \
        CREATE TABLE app.gone (id integer PRIMARY KEY, body text, \
          h ext.hstore DEFAULT ''::ext.hstore, \
          CONSTRAINT gone_ck CHECK (ext.similarity(body, 'x') < 2)); \
        CREATE INDEX gone_trgm ON app.gone USING gist (body ext.gist_trgm_ops); \
        ALTER TABLE app.gone ADD CONSTRAINT gone_ex \
          EXCLUDE USING gist (body ext.gist_trgm_ops WITH OPERATOR(ext.%))";
    on_each_server(|server, slug| {
        let f = fixture_unselected(server, &format!("drop2448-table-{slug}"));
        adopted(&f, TABLES, &["pg_trgm", "hstore"]);
        std::fs::remove_file(f.d.dir.join("schema/app.gone.yml")).unwrap();
        succeeds(f.d.run(&["drop-table", "app.gone", "--reason", "not needed any more"]));
        // `hstore` stays declared for now: with no package left in `ext`, validation
        // would refuse the kept index before the drop is ever asked about.
        retire(&f, "pg_trgm");
        f.d.commit();
        let out = f.plan(&[]);
        assert_ne!(code(&out), 0, "{}", said(&out));
        assert!(
            said(&out).contains("docs_trgm")
                && !said(&out).contains("gone_trgm")
                && !said(&out).contains("gone_ex")
                && !said(&out).contains("gone_ck"),
            "{}",
            said(&out)
        );
        // The use that stayed is dropped too: one plan removes all of it.
        retire(&f, "hstore");
        std::fs::write(table_path(&f), without_section(&table_file(&f), "indexes")).unwrap();
        removed_in_one_plan(&f, ("DropTable", "gone"), &["pg_trgm", "hstore"]);
    });
}

/// The engine reports each partition's copy of a partitioned index as holding the
/// package; they are the parent's index, which the plan drops once. While the
/// parent keeps it, the refusal names it and not the copies (DEC-2448.9).
#[test]
#[ignore = "needs live PostgreSQL 16 and 18"]
fn a_package_is_dropped_with_a_partitioned_parents_index_on_it() {
    const TREE: &str = "CREATE TABLE app.docs (id integer NOT NULL, body text) \
          PARTITION BY RANGE (id); \
        CREATE TABLE app.docs_a PARTITION OF app.docs FOR VALUES FROM (0) TO (10); \
        CREATE TABLE app.docs_b PARTITION OF app.docs FOR VALUES FROM (10) TO (20); \
        CREATE INDEX docs_trgm ON app.docs USING gist (body ext.gist_trgm_ops)";
    on_each_server(|server, slug| {
        let f = fixture_unselected(server, &format!("drop2448-parent-{slug}"));
        adopted(&f, TREE, &["pg_trgm", "hstore"]);
        let declared = table_file(&f);
        retire(&f, "pg_trgm");
        f.d.commit();
        let out = f.plan(&[]);
        assert_ne!(code(&out), 0, "{}", said(&out));
        assert!(
            said(&out).contains("docs_trgm") && !said(&out).contains("_body_idx"),
            "{}",
            said(&out)
        );
        std::fs::write(table_path(&f), without_section(&declared, "indexes")).unwrap();
        removed_in_one_plan(&f, ("DropIndex", "docs_trgm"), &["pg_trgm"]);
    });
}

/// `btree_gist`, whose classes are the types' defaults under GiST.
const SCALARS: &str = "CREATE SCHEMA IF NOT EXISTS ext; CREATE EXTENSION btree_gist SCHEMA ext";

const BOOKING: &str = "CREATE TABLE app.booking (id integer PRIMARY KEY, room integer NOT NULL, \
    starts integer NOT NULL, ends integer NOT NULL)";

/// One room, no overlapping stays: a scalar `=` that only `btree_gist` gives GiST.
const NO_OVERLAP: &str = "ALTER TABLE app.booking ADD CONSTRAINT no_overlap \
    EXCLUDE USING gist (room WITH =, int4range(starts, ends) WITH &&)";

/// A tree partitioned by the day, one partition under it.
const STAYS: &str = "CREATE TABLE app.stay (room integer NOT NULL, day integer NOT NULL) \
        PARTITION BY RANGE (day); \
    CREATE TABLE app.stay_a PARTITION OF app.stay FOR VALUES FROM (0) TO (100)";

/// A partition's own exclusion, and an index on the parent, both over `room`.
const OWN: &str = "ALTER TABLE app.stay_a ADD CONSTRAINT own_ex \
        EXCLUDE USING gist (room WITH =, int4range(day, day, '[]') WITH &&); \
    CREATE INDEX stay_room ON app.stay USING gist (room)";

/// A parent's exclusion, which PostgreSQL 18 holds and 16 refuses (DEC-2448.6).
const PARENT: &str = "ALTER TABLE app.stay ADD CONSTRAINT stay_ex \
    EXCLUDE USING gist (room WITH =, day WITH =)";

fn declared_file(f: &Fixture, table: &str) -> String {
    std::fs::read_to_string(f.d.dir.join(format!("schema/{table}.yml"))).unwrap()
}

fn rewrite(f: &Fixture, table: &str, text: &str) {
    std::fs::write(f.d.dir.join(format!("schema/{table}.yml")), text).unwrap();
}

/// The pulled state holds `written`, plans nothing and verifies.
fn reads_back(f: &Fixture, table: &str, written: &[&str]) {
    let text = declared_file(f, table);
    for word in written {
        assert!(text.contains(word), "no `{word}` in:\n{text}");
    }
    no_changes(&succeeds(f.d.run(&["plan", "--db", f.target()])));
    succeeds(f.d.run(&["verify", "--db", f.target()]));
}

/// Plans and applies the declarations, then reads them back as no change.
fn applies_and_converges(f: &Fixture) {
    f.d.commit();
    let out = f.plan(&[]);
    assert_eq!(code(&out), 0, "{}", said(&out));
    succeeds(f.apply("constraint,destructive"));
    no_changes(&succeeds(f.d.run(&["plan", "--db", f.target()])));
    succeeds(f.d.run(&["verify", "--db", f.target()]));
}

fn overlap_is_refused(f: &Fixture, first: &str, second: &str) {
    on_server(f.target(), first);
    let why = try_on_server(f.target(), second).unwrap_err();
    assert!(why.contains("exclusion constraint"), "{why}");
}

/// A package's default class is read back by name, and what is pulled is what
/// can be declared: both routes end in no change, and the constraint that was
/// built refuses an overlap (DEC-2448.10).
#[test]
#[ignore = "needs live PostgreSQL 16 and 18"]
fn a_packages_default_class_round_trips_by_name_on_an_exclusion() {
    on_each_server(|server, slug| {
        let pulled_from = fixture_on(server, &format!("g1-pull-{slug}"), Kind::Supplied, SCALARS);
        adopted(
            &pulled_from,
            &format!("{BOOKING}; {NO_OVERLAP}"),
            &["btree_gist"],
        );
        reads_back(&pulled_from, "app.booking", &["opclass: ext.gist_int4_ops"]);

        let f = fixture_on(server, &format!("g1-decl-{slug}"), Kind::Supplied, SCALARS);
        adopted(&f, BOOKING, &["btree_gist"]);
        rewrite(
            &f,
            "app.booking",
            &declared_file(&pulled_from, "app.booking"),
        );
        applies_and_converges(&f);
        overlap_is_refused(
            &f,
            "INSERT INTO app.booking VALUES (1, 7, 10, 20)",
            "INSERT INTO app.booking VALUES (2, 7, 15, 25)",
        );
    });
}

/// The same on a partition's own exclusion and a parent's index on both majors,
/// and on a parent's exclusion where the engine holds one.
#[test]
#[ignore = "needs live PostgreSQL 16 and 18"]
fn a_packages_default_class_round_trips_by_name_on_a_partition_tree() {
    on_each_server(|server, slug| {
        let parent = slug == "PBPS_TEST_PG_DB";
        let constraints = if parent {
            format!("{OWN}; {PARENT}")
        } else {
            OWN.to_owned()
        };
        let pulled_from = fixture_on(server, &format!("g1-tpull-{slug}"), Kind::Supplied, SCALARS);
        adopted(
            &pulled_from,
            &format!("{STAYS}; {constraints}"),
            &["btree_gist"],
        );
        // A partition is written inside its parent's file.
        let mut written = vec![
            "own_ex",
            "room ext.gist_int4_ops",
            "opclass: ext.gist_int4_ops",
        ];
        if parent {
            written.push("stay_ex");
        }
        reads_back(&pulled_from, "app.stay", &written);

        let f = fixture_on(server, &format!("g1-tdecl-{slug}"), Kind::Supplied, SCALARS);
        adopted(&f, STAYS, &["btree_gist"]);
        rewrite(&f, "app.stay", &declared_file(&pulled_from, "app.stay"));
        applies_and_converges(&f);
        overlap_is_refused(
            &f,
            "INSERT INTO app.stay VALUES (7, 10)",
            "INSERT INTO app.stay VALUES (7, 10)",
        );
    });
}

/// `hstore`'s own classes are the defaults of its type under GIN and GiST (#2765).
#[test]
#[ignore = "needs live PostgreSQL 16 and 18"]
fn hstore_indexes_under_their_default_classes_round_trip_by_name() {
    const INDEXES: &str = "CREATE INDEX docs_gin ON app.docs USING gin (h); \
        CREATE INDEX docs_gist ON app.docs USING gist (h)";
    let written = ["h ext.gin_hstore_ops", "h ext.gist_hstore_ops"];
    on_each_server(|server, slug| {
        let pulled_from = fixture(server, &format!("g1-hpull-{slug}"));
        adopted(
            &pulled_from,
            &format!("{DOCS}; {INDEXES}"),
            &["pg_trgm", "hstore"],
        );
        reads_back(&pulled_from, "app.docs", &written);

        let f = fixture(server, &format!("g1-hdecl-{slug}"));
        adopted(&f, DOCS, &["pg_trgm", "hstore"]);
        rewrite(&f, "app.docs", &declared_file(&pulled_from, "app.docs"));
        applies_and_converges(&f);
        assert_eq!(
            scalar(
                f.target(),
                "SELECT count(*) FROM pg_class WHERE relname IN ('docs_gin', 'docs_gist')"
            ),
            2
        );
    });
}

/// A move of the package respells the class and carries the constraint without
/// rebuilding it, as for any other class of a package.
#[test]
#[ignore = "needs live PostgreSQL 16 and 18"]
fn a_move_of_the_package_carries_a_default_class_without_rebuilding() {
    on_each_server(|server, slug| {
        // As the other moves: the rehearsal needs the server scratch.
        if slug != "PBPS_TEST_PG_DB" {
            return;
        }
        let f = fixture_on(server, &format!("g1-move-{slug}"), Kind::Server, SCALARS);
        adopted(&f, &format!("{BOOKING}; {NO_OVERLAP}"), &["btree_gist"]);
        let index = "SELECT pg_relation_filenode('app.no_overlap')::int8";
        let before = scalar(f.target(), index);
        on_server(f.target(), "CREATE SCHEMA moved");
        let text =
            declared_file(&f, "app.booking").replace("ext.gist_int4_ops", "moved.gist_int4_ops");
        rewrite(&f, "app.booking", &text);
        let declaration = f.d.dir.join("schema/extensions/btree_gist.yml");
        let text = std::fs::read_to_string(&declaration).unwrap();
        std::fs::write(&declaration, text.replace("schema: ext", "schema: moved")).unwrap();
        f.d.commit();
        let out = f.plan(&[]);
        assert_eq!(code(&out), 0, "{}", said(&out));
        let kinds: Vec<String> = saved(&f)
            .changes
            .changes
            .iter()
            .map(|c| format!("{:?}", c.change))
            .collect();
        assert!(
            kinds.iter().any(|k| k.starts_with("SetExtensionSchema"))
                && !kinds.iter().any(|k| k.contains("no_overlap")),
            "{kinds:#?}"
        );
        succeeds(f.apply("rename,extension-code,destructive"));
        assert_eq!(scalar(f.target(), index), before);
        reads_back(&f, "app.booking", &["opclass: moved.gist_int4_ops"]);
    });
}

/// With the package not managed, the objects on its default classes are left out
/// by name and their table stays.
#[test]
#[ignore = "needs live PostgreSQL 16 and 18"]
fn an_unmanaged_packages_default_class_leaves_out_the_object_and_keeps_the_table() {
    on_each_server(|server, slug| {
        let f = fixture_on(server, &format!("g1-unm-{slug}"), Kind::Supplied, SCALARS);
        on_server(
            f.target(),
            &format!(
                "{BOOKING}; {NO_OVERLAP}; CREATE INDEX ix_room ON app.booking USING gist (room)"
            ),
        );
        let out = pulled(&f, &[]);
        for word in ["ix_room", "no_overlap", "pull --extension btree_gist"] {
            assert!(said(&out).contains(word), "{word}: {}", said(&out));
        }
        let text = declared_file(&f, "app.booking");
        assert!(
            text.contains("room") && !text.contains("ix_room") && !text.contains("no_overlap"),
            "{text}"
        );
    });
}

/// Negatives: a bare key on a package's default is refused with the class to
/// write, an engine default spelled by name is still refused, and a B-tree on a
/// package's type keeps its bare spelling.
#[test]
#[ignore = "needs live PostgreSQL 16 and 18"]
fn only_a_packages_default_under_gist_or_gin_is_written_by_name() {
    const CITEXT: &str = "CREATE SCHEMA IF NOT EXISTS ext; CREATE EXTENSION citext SCHEMA ext";
    on_each_server(|server, slug| {
        let f = fixture_on(server, &format!("g1-neg-{slug}"), Kind::Supplied, SCALARS);
        adopted(&f, BOOKING, &["btree_gist"]);
        let base = declared_file(&f, "app.booking");
        let declare = |first: &str, second: &str| {
            let text = format!(
                "{}\nexclude:\n  no_overlap:\n    method: gist\n    keys:\n      - {first}\n      \
                 - {second}\n",
                base.trim_end()
            );
            rewrite(&f, "app.booking", &text);
            f.d.commit();
            let out = f.plan(&[]);
            assert_ne!(code(&out), 0, "{}", said(&out));
            said(&out)
        };
        let range = "{expression: \"int4range(starts, ends)\", operator: \"&&\"}";
        let bare = declare("{column: room, operator: \"=\"}", range);
        assert!(bare.contains("`opclass: ext.gist_int4_ops`"), "{bare}");
        for class in ["range_ops", "pg_catalog.range_ops"] {
            let spelled = declare(
                "{column: room, opclass: ext.gist_int4_ops, operator: \"=\"}",
                &format!(
                    "{{expression: \"int4range(starts, ends)\", opclass: {class}, operator: \"&&\"}}"
                ),
            );
            assert!(
                spelled.contains("range_ops`") && spelled.contains("by leaving it out"),
                "{class}: {spelled}"
            );
        }

        let c = fixture_on(server, &format!("g1-btree-{slug}"), Kind::Supplied, CITEXT);
        adopted(
            &c,
            "CREATE TABLE app.names (id integer PRIMARY KEY, name ext.citext); \
             CREATE INDEX names_name ON app.names (name)",
            &["citext"],
        );
        reads_back(&c, "app.names", &["names_name"]);
        assert!(
            !declared_file(&c, "app.names").contains("opclass"),
            "{}",
            declared_file(&c, "app.names")
        );
    });
}

/// A key over `room + 0`, which the model cannot type offline: `bare` leaves its
/// class out, otherwise the class the package gives an `integer`.
fn expression_keys(base: &str, class: &str) -> String {
    let class = if class.is_empty() {
        String::new()
    } else {
        format!(", opclass: {class}")
    };
    format!(
        "{}\nindexes:\n  ix_room:\n    method: gist\n    keys:\n      - {{expression: \
         \"room + 0\"{class}}}\nexclude:\n  ex_room:\n    method: gist\n    keys:\n      - \
         {{expression: \"room + 0\"{class}, operator: \"=\"}}\n",
        base.trim_end()
    )
}

/// An expression key whose type the model cannot read offline is refused at
/// planning with the class to write, once for each object; written with the
/// class it applies and plans nothing, and a key whose default is the engine's
/// own is not refused (#3296, DEC-3296.1).
#[test]
#[ignore = "needs live PostgreSQL 16 and 18"]
fn a_bare_expression_key_on_a_packages_default_class_is_refused_naming_the_class() {
    on_each_server(|server, slug| {
        let f = fixture_on(server, &format!("g1-expr-{slug}"), Kind::Supplied, SCALARS);
        adopted(&f, BOOKING, &["btree_gist"]);
        let base = declared_file(&f, "app.booking");

        rewrite(&f, "app.booking", &expression_keys(&base, ""));
        f.d.commit();
        let refused = f.plan(&[]);
        let why = said(&refused);
        assert_ne!(code(&refused), 0, "{why}");
        for word in [
            "index ix_room on app.booking",
            "exclusion constraint ex_room on app.booking",
        ] {
            assert!(why.contains(word), "{word}: {why}");
        }
        assert_eq!(
            why.matches("`opclass: ext.gist_int4_ops`").count(),
            2,
            "{why}"
        );
        assert!(
            !why.contains("\n  - index") && !why.contains("\n  + index"),
            "the named line stands in for the drop and the add: {why}"
        );

        // Negative: the same keys with the class written apply and read back as no change.
        rewrite(
            &f,
            "app.booking",
            &expression_keys(&base, "ext.gist_int4_ops"),
        );
        applies_and_converges(&f);

        // Negative: a key whose default is the engine's own is not a package's to name.
        let range = fixture_on(server, &format!("g1-range-{slug}"), Kind::Supplied, SCALARS);
        adopted(&range, BOOKING, &["btree_gist"]);
        let text = format!(
            "{}\nindexes:\n  ix_span:\n    method: gist\n    keys:\n      - {{expression: \
             \"int4range(starts, ends)\"}}\n",
            declared_file(&range, "app.booking").trim_end()
        );
        rewrite(&range, "app.booking", &text);
        applies_and_converges(&range);
    });
}

const SCALARS_BOTH: &str = "CREATE SCHEMA IF NOT EXISTS ext; \
    CREATE EXTENSION btree_gist SCHEMA ext; CREATE EXTENSION btree_gin SCHEMA ext; \
    CREATE EXTENSION hstore SCHEMA ext";

/// `base` with one index `name` under `method` over `expression`.
fn one_key(base: &str, name: &str, method: &str, expression: &str) -> String {
    format!(
        "{}\nindexes:\n  {name}:\n    method: {method}\n    keys:\n      - {{expression: \
         \"{expression}\"}}\n",
        base.trim_end()
    )
}

/// The advice of `plan.operator-class-unasked` for a GiST key: the engine's own
/// default is left out, a package's is found by planning through a scratch, and
/// a supported non-default class is chosen by writing it.
fn assert_gist_advice(text: &str) {
    assert!(text.contains("leave the class out"), "{text}");
    assert!(text.contains("plan through a resolver scratch"), "{text}");
    assert!(
        text.contains("scratch names the defaults it recognises"),
        "{text}"
    );
    assert!(
        text.contains("choose a supported non-default class"),
        "{text}"
    );
    // Negative: writing a class is not said to be for a package's default alone.
    assert!(!text.contains("only for a package's default"), "{text}");
    // Negative: a GiST key is not told what only a GIN key is.
    assert!(!text.contains("write the supported class"), "{text}");
}

/// The advice for a GIN key, refused before any rehearsal: write the class, and
/// no scratch retry, which could not name it.
fn assert_gin_advice(text: &str) {
    assert!(
        text.contains("write the supported class with `opclass:`"),
        "{text}"
    );
    // Negative: a GIN key is not told to leave the class out or to retry through a scratch.
    assert!(!text.contains("leave the class out"), "{text}");
    assert!(!text.contains("plan through a resolver scratch"), "{text}");
}

/// A connected plan of the declarations as they stand, saved to `artifact`.
fn connected_plan(f: &Fixture) -> Output {
    let artifact = f.artifact();
    let _ = std::fs::remove_file(&artifact);
    f.d.run(&[
        "plan",
        "--db",
        f.target(),
        "--out",
        artifact.to_str().unwrap(),
        "--format",
        "json",
    ])
}

/// Every trap of the rounds that typed a key on the target (DEC-3296.1): each
/// routine resets the database's statistics, which `plan` leaves alone and a
/// counter the case reads shows. A base type whose input is not strict (a
/// `NULL` of it runs the routine), a domain over it, a domain whose CHECK calls
/// a function, a function that takes the type (`app.g(NULL)` is typed by it),
/// and an operator on the path that runs a routine for any comparison.
const TRAPS: &str = "CREATE TYPE app.unsafe; \
    CREATE FUNCTION app.unsafe_in(cstring) RETURNS app.unsafe \
      AS 'pg_stat_reset' LANGUAGE internal VOLATILE; \
    CREATE FUNCTION app.unsafe_out(app.unsafe) RETURNS cstring \
      AS 'int8out' LANGUAGE internal IMMUTABLE STRICT; \
    CREATE TYPE app.unsafe (INPUT=app.unsafe_in, OUTPUT=app.unsafe_out, \
      INTERNALLENGTH=8, PASSEDBYVALUE, ALIGNMENT=double); \
    CREATE FUNCTION app.g(app.unsafe) RETURNS integer LANGUAGE sql AS 'SELECT 1'; \
    CREATE FUNCTION app.reset() RETURNS boolean LANGUAGE plpgsql \
      AS 'BEGIN PERFORM pg_stat_reset(); RETURN true; END'; \
    CREATE DOMAIN app.checked AS integer CHECK (app.reset()); \
    CREATE FUNCTION app.eq(integer, bigint) RETURNS boolean LANGUAGE plpgsql IMMUTABLE \
      AS 'BEGIN PERFORM pg_stat_reset(); RETURN true; END'; \
    CREATE OPERATOR app.= (LEFTARG = integer, RIGHTARG = bigint, FUNCTION = app.eq)";

/// A counter only a reset would clear: the rows this session inserted into a
/// table of its own, as the statistics hold them.
fn inserted_rows(server: &str) -> i64 {
    on_server(server, "SELECT pg_stat_force_next_flush()");
    scalar(
        server,
        "SELECT n_tup_ins::int8 FROM pg_stat_user_tables WHERE relname = 'witness'",
    )
}

/// `plan --db` binds no declared expression key on the target to discover its
/// default operator class (DEC-3296.1). The admission bind of index and exclusion
/// expressions is a separate mechanism, tracked in #3424, and is not claimed here. The target
/// holds a trap of each of rounds 3 to 5 (a type whose input is not strict, a
/// function that takes it, a domain whose CHECK calls a function, an operator on
/// the key's path), each resetting the statistics where it runs, and the keys
/// are the ones those rounds' guards stood in front of. None runs, and a GiST
/// key that names no class is reported as one the target was not asked about,
/// with the plan still made; a GIN one is refused with the same line. A key that
/// itself writes `app.g(NULL)` or a container literal of the domain is not here:
/// the plan's own bind of table expressions (DEC-2378.1) runs those, whatever
/// this entry does (#3296, #3424).
#[test]
#[ignore = "needs live PostgreSQL 16 and 18"]
fn a_connected_plan_binds_no_expression_key_to_discover_its_class() {
    on_each_server(|server, slug| {
        let f = Fixture::new(
            server,
            &format!("bare-trapped-{slug}"),
            Kind::Supplied,
            &Options {
                externals: Some(SCALARS_BOTH),
                unselected: true,
                ..Options::default()
            },
        );
        adopted(&f, BOOKING, &["btree_gist", "btree_gin"]);
        on_server(f.target(), TRAPS);
        on_server(
            f.target(),
            "CREATE TABLE public.witness (n integer); INSERT INTO public.witness VALUES (1), (2)",
        );
        // `on_server` opens a connection per call, so the inserting backend
        // publishes its counters on its own time. Wait for them before the plan;
        // the checks after it stay exact, so a reset still fails them.
        let settled = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let mut before = inserted_rows(f.target());
        while before != 2 && std::time::Instant::now() < settled {
            std::thread::sleep(std::time::Duration::from_millis(100));
            before = inserted_rows(f.target());
        }
        assert_eq!(before, 2, "the witness rows never reached the statistics");
        let base = declared_file(&f, "app.booking");
        let keys = |class: &str| {
            let keyed = |name: &str, expression: &str| {
                format!(
                    "  {name}:\n    method: gist\n    keys:\n      - {{expression: \"{expression}\"{class}}}\n"
                )
            };
            format!(
                "{}\nindexes:\n{}{}{}",
                base.trim_end(),
                keyed("ix_room", "room + 0"),
                keyed("ix_null", "COALESCE(room, NULL)"),
                keyed("ix_eq", "(room = 1::bigint)::integer"),
            )
        };
        rewrite(&f, "app.booking", &keys(""));
        let out = connected_plan(&f);
        let text = said(&out);
        assert_eq!(code(&out), 0, "{text}");
        assert_eq!(
            text.matches("plan.operator-class-unasked").count(),
            3,
            "{text}"
        );
        assert!(text.contains("does not ask the target"), "{text}");
        assert!(!text.contains("gist_int4_ops"), "no class is named: {text}");
        assert_gist_advice(&text);
        assert_eq!(inserted_rows(f.target()), before, "{text}: a routine ran");

        // A GiST key whose default is the engine's is told to stay as it is.
        rewrite(
            &f,
            "app.booking",
            &one_key(&base, "ix_span", "gist", "int4range(starts, ends)"),
        );
        let out = connected_plan(&f);
        let text = said(&out);
        assert_eq!(code(&out), 0, "{text}");
        assert!(text.contains("plan.operator-class-unasked"), "{text}");
        assert_gist_advice(&text);
        assert_eq!(inserted_rows(f.target()), before, "{text}: a routine ran");

        // A GIN key is refused offline, and says the same.
        rewrite(
            &f,
            "app.booking",
            &one_key(&base, "ix_gin", "gin", "room + 0"),
        );
        let out = connected_plan(&f);
        let text = said(&out);
        assert_ne!(code(&out), 0, "{text}");
        assert!(text.contains("plan.operator-class-unasked"), "{text}");
        assert_gin_advice(&text);
        assert_eq!(inserted_rows(f.target()), before, "{text}: a routine ran");

        // Negative: the class written, the key is not reported, and the plan is made.
        rewrite(&f, "app.booking", &keys(", opclass: ext.gist_int4_ops"));
        let out = connected_plan(&f);
        let text = said(&out);
        assert_eq!(code(&out), 0, "{text}");
        assert!(!text.contains("plan.operator-class-unasked"), "{text}");
        // Negative: a column key is not an expression, and is `validate`'s.
        rewrite(
            &f,
            "app.booking",
            &format!(
                "{}\nindexes:\n  ix_col:\n    method: gist\n    keys:\n      - {{column: room}}\n",
                base.trim_end()
            ),
        );
        let text = said(&connected_plan(&f));
        assert!(!text.contains("plan.operator-class-unasked"), "{text}");
    });
}

/// A bare GIN exclusion is refused for its method whatever class its key
/// writes, so `plan --db` gives it no `opclass:` advice and `validate`'s refusal
/// is what the user reads; a bare GIN index still gets the advice, and a bare
/// GiST exclusion does too (DEC-3296.1).
#[test]
#[ignore = "needs live PostgreSQL 16 and 18"]
fn a_bare_gin_exclusion_gets_no_class_advice_but_a_bare_gin_index_does() {
    on_each_server(|server, slug| {
        let f = Fixture::new(
            server,
            &format!("bare-gin-exclude-{slug}"),
            Kind::Supplied,
            &Options {
                externals: Some(SCALARS_BOTH),
                unselected: true,
                ..Options::default()
            },
        );
        adopted(&f, BOOKING, &["btree_gist", "btree_gin"]);
        let base = declared_file(&f, "app.booking");
        let excluding = |method: &str| {
            format!(
                "{}\nexclude:\n  ex_room:\n    method: {method}\n    keys:\n      - \
                 {{expression: \"room + 0\", operator: \"=\"}}\n",
                base.trim_end()
            )
        };
        rewrite(&f, "app.booking", &excluding("gin"));
        let out = connected_plan(&f);
        let text = said(&out);
        assert_ne!(code(&out), 0, "{text}");
        assert!(text.contains("cannot back an exclusion"), "{text}");
        assert!(!text.contains("plan.operator-class-unasked"), "{text}");
        assert!(!text.contains("opclass:"), "{text}");
        // Negative: a bare GIN index is still told to write the class.
        rewrite(
            &f,
            "app.booking",
            &one_key(&base, "ix_gin", "gin", "room + 0"),
        );
        let text = said(&connected_plan(&f));
        assert!(text.contains("plan.operator-class-unasked"), "{text}");
        assert_gin_advice(&text);
        // Negative: a bare GiST exclusion keeps the GiST advice.
        rewrite(&f, "app.booking", &excluding("gist"));
        let out = connected_plan(&f);
        let text = said(&out);
        assert_eq!(code(&out), 0, "{text}");
        assert!(text.contains("plan.operator-class-unasked"), "{text}");
        assert_gist_advice(&text);
    });
}

/// The warning for a bare GiST key is in the JSON report of a plan that is
/// refused after it was given (here, a create the plan cannot pin with no
/// scratch); with no bare key the refusal carries no such warning.
#[test]
#[ignore = "needs live PostgreSQL 16 and 18"]
fn a_json_refusal_after_the_unasked_class_warning_still_holds_it() {
    on_each_server(|server, slug| {
        let f = Fixture::new(
            server,
            &format!("bare-json-refused-{slug}"),
            Kind::Supplied,
            &Options {
                externals: Some(SCALARS_BOTH),
                unselected: true,
                ..Options::default()
            },
        );
        adopted(&f, BOOKING, &["btree_gist", "btree_gin"]);
        let base = declared_file(&f, "app.booking");
        let extensions = f.d.dir.join("schema/extensions");
        std::fs::create_dir_all(&extensions).unwrap();
        std::fs::write(
            extensions.join("zzz_base.yml"),
            "extension: zzz_base\nschema: ext\nversion: \"1.0\"\n",
        )
        .unwrap();
        // An offline plan mints the extension's identity, as a first declaration needs.
        minted(&f);
        let refused = |text: &str| {
            rewrite(&f, "app.booking", text);
            let out = connected_plan(&f);
            let text = said(&out);
            assert_ne!(code(&out), 0, "{text}");
            assert!(text.contains("`zzz_base`"), "{text}");
            text
        };
        let text = refused(&one_key(&base, "ix_room", "gist", "room + 0"));
        assert_eq!(
            text.matches("plan.operator-class-unasked").count(),
            1,
            "{text}"
        );
        // Negative: no bare key, no warning.
        let text = refused(&base);
        assert!(!text.contains("plan.operator-class-unasked"), "{text}");
    });
}

/// Through the resolver the rehearsal names the class of a GiST key the target
/// was not asked about, from the key the scratch built; a GIN key is refused
/// offline, and reported as not asked (#3296, DEC-3296.1).
#[test]
#[ignore = "needs live PostgreSQL 16 and 18"]
fn a_resolver_plan_names_the_class_of_a_gist_key_and_leaves_a_gin_key_unasked() {
    on_each_server(|server, slug| {
        let f = fixture_on(
            server,
            &format!("bare-resolver-{slug}"),
            Kind::Supplied,
            SCALARS_BOTH,
        );
        adopted(&f, BOOKING, &["btree_gist", "btree_gin"]);
        let base = declared_file(&f, "app.booking");

        rewrite(
            &f,
            "app.booking",
            &one_key(&base, "ix_gin", "gin", "room + 0"),
        );
        f.d.commit();
        let out = f.plan(&[]);
        let text = said(&out);
        assert_ne!(code(&out), 0, "{text}");
        assert!(text.contains("does not ask the target"), "{text}");
        assert!(!text.contains("`opclass: ext.int4_ops`"), "{text}");
        assert_gin_advice(&text);

        rewrite(&f, "app.booking", &base);
        std::fs::write(
            f.d.dir.join("schema/app.mood.type.yml"),
            "enum: app.mood\nvalues: [sad, happy]\n",
        )
        .unwrap();
        rewrite(
            &f,
            "app.later",
            "table: app.later\ncolumns:\n  mood: {type: app.mood}\nindexes:\n  ix_mood:\n    \
             method: gist\n    keys:\n      - {expression: \"COALESCE(mood, mood)\"}\n      \
             - {expression: \"COALESCE(mood, NULL)\"}\n",
        );
        minted(&f);
        let out = f.plan(&[]);
        let text = said(&out);
        assert_ne!(code(&out), 0, "{text}");
        // Both keys of the one index, each with its class.
        assert_eq!(
            text.matches("`opclass: ext.gist_enum_ops`").count(),
            2,
            "{text}"
        );
    });
}
