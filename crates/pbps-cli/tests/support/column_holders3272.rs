//! A column drop takes an index or a check that holds the column with it, in no
//! statement of the plan, or the engine refuses it (#3272, #3273, DEC-3272.1).
//! The declarations can keep such an object, since an expression, a predicate and
//! a check are not parsed. Planning refuses it by name, on both pinned engines,
//! before any statement, whether the plan is made against the revision, the
//! database or `--staged`. The plans that drop or replace the object apply.
use super::partition_own_keys2990::{TREE, adopt, edit, entries, said, servers, without_v};
use super::{Demo, OwnDatabase, approved_apply, code, on_server, scalar, server, stdout, succeeds};

const ORDINARY: &str = "CREATE SCHEMA app; CREATE TABLE app.ev (k integer PRIMARY KEY, v integer NOT NULL, note text); \
     INSERT INTO app.ev VALUES (1, 1, 'a'), (2, 2, 'b')";

/// One object over `v` that a column drop would take.
struct Held {
    name: &'static str,
    /// The table the object is on, and the statements that create it.
    tree: &'static str,
    create: &'static str,
    /// What the refusal names.
    parts: &'static [&'static str],
    /// The declaration the pull writes for it, and what its replacement reads.
    declared: &'static str,
    replaced: &'static str,
    /// The SQL counting the object, and the table it is on.
    count: &'static str,
}

const EXPRESSION: &str = "indexes:\n  ev_x:\n    keys:\n      - expression: (v + 1)\n";
const PREDICATE: &str = "indexes:\n  ev_x:\n    columns: [k]\n    where: (v > 0)\n";
const CHECK: &str = "checks:\n  ev_ck: (v > 0)\n";
const INDEX_COUNT: &str =
    "SELECT count(*) FROM pg_class WHERE relname = 'ev_x' AND relkind IN ('i', 'I')";
const CHECK_COUNT: &str = "SELECT count(*) FROM pg_constraint WHERE conname = 'ev_ck' \
                           AND contype = 'c' AND conrelid = 'app.ev'::regclass";
const LEAF_COUNT: &str = "SELECT count(*) FROM pg_constraint WHERE conname = 'ev_1_ck' \
                          AND contype = 'c' AND conrelid = 'app.ev_1'::regclass";

fn cases() -> Vec<Held> {
    let own_index = |name, tree, create, on, declared, replaced| Held {
        name,
        tree,
        create,
        parts: on,
        declared,
        replaced,
        count: INDEX_COUNT,
    };
    vec![
        own_index(
            "ordinary-expression",
            ORDINARY,
            "CREATE INDEX ev_x ON app.ev ((v + 1))",
            &["index `ev_x` on `app.ev`"],
            EXPRESSION,
            "indexes:\n  ev_x:\n    keys:\n      - expression: (k + 1)\n",
        ),
        own_index(
            "ordinary-predicate",
            ORDINARY,
            "CREATE INDEX ev_x ON app.ev (k) WHERE v > 0",
            &["index `ev_x` on `app.ev`"],
            PREDICATE,
            "indexes:\n  ev_x:\n    columns: [k]\n    where: (k > 0)\n",
        ),
        Held {
            name: "ordinary-check",
            tree: ORDINARY,
            create: "ALTER TABLE app.ev ADD CONSTRAINT ev_ck CHECK (v > 0)",
            parts: &["check `ev_ck` on `app.ev`"],
            declared: CHECK,
            replaced: "checks:\n  ev_ck: (k > 0)\n",
            count: CHECK_COUNT,
        },
        own_index(
            "parent-expression",
            TREE,
            "CREATE INDEX ev_x ON app.ev ((v + 1))",
            &["index `ev_x` on `app.ev`"],
            EXPRESSION,
            "indexes:\n  ev_x:\n    keys:\n      - expression: (k + 1)\n",
        ),
        own_index(
            "parent-predicate",
            TREE,
            "CREATE INDEX ev_x ON app.ev (k) WHERE v > 0",
            &["index `ev_x` on `app.ev`"],
            PREDICATE,
            "indexes:\n  ev_x:\n    columns: [k]\n    where: (k > 0)\n",
        ),
        Held {
            name: "parent-check",
            tree: TREE,
            create: "ALTER TABLE app.ev ADD CONSTRAINT ev_ck CHECK (v > 0)",
            parts: &["check `ev_ck` on `app.ev`"],
            declared: CHECK,
            replaced: "checks:\n  ev_ck: (k > 0)\n",
            count: CHECK_COUNT,
        },
        // A partition's own check, under its parent's drop (#3273).
        Held {
            name: "partition-check",
            tree: TREE,
            create: "ALTER TABLE app.ev_1 ADD CONSTRAINT ev_1_ck CHECK (v > 0)",
            parts: &[
                "check `ev_1_ck` on `app.ev_1`",
                "column `v` of its parent app.ev is dropped",
            ],
            declared: "    checks:\n      ev_1_ck: (v > 0)\n",
            replaced: "    checks:\n      ev_1_ck: (k > 0)\n",
            count: LEAF_COUNT,
        },
    ]
}

/// The column and the object, as they stand.
fn standing(connection: &str, held: &Held) -> (i64, i64) {
    (
        scalar(
            connection,
            "SELECT count(*) FROM pg_attribute WHERE attrelid = 'app.ev'::regclass \
             AND attname = 'v' AND NOT attisdropped",
        ),
        scalar(connection, held.count),
    )
}

fn project(held: &Held, connection: &str) -> Demo {
    let d = adopt(held.name, connection);
    let file = d.dir.join("schema/app.ev.yml");
    assert!(
        std::fs::read_to_string(file)
            .unwrap()
            .contains(held.declared),
        "{}: the pull does not read as the test expects",
        held.name
    );
    d
}

/// The refusal names the object, the column and the remedy.
fn refuses(output: &std::process::Output, held: &Held) {
    let said = said(output);
    assert_ne!(code(output), 0, "{}: {said}", held.name);
    for part in held.parts.iter().chain(&[
        "is dropped while",
        "drop or replace it in the same plan",
        "DEC-3272.1",
    ]) {
        assert!(said.contains(part), "{}: {part}: {said}", held.name);
    }
}

/// The column goes and the declarations keep the object, so they are valid. Planning
/// refuses it against the revision, the database and `--staged`, and nothing changes.
#[test]
#[ignore = "needs PostgreSQL 18 and 16; set PBPS_TEST_PG_DB and PBPS_TEST_PG_OLD_DB"]
fn a_column_drop_under_an_index_or_check_that_reads_it_is_refused_before_any_statement() {
    let _ = server();
    servers(|url| {
        for held in cases() {
            let own = OwnDatabase::new(url, held.name);
            let connection = own.connection();
            on_server(connection, &format!("{}; {}", held.tree, held.create));
            let d = project(&held, connection);
            let before = entries(&d, connection);
            without_v(&d);
            refuses(&d.run(&["plan"]), &held);
            d.commit();
            let plan = d.dir.join("plan.json");
            for staged in [&[][..], &["--staged"][..]] {
                let mut args = vec!["plan", "--db", connection, "--out", plan.to_str().unwrap()];
                args.extend_from_slice(staged);
                refuses(&d.run(&args), &held);
                assert!(
                    !plan.exists(),
                    "{}: a refused plan is not written",
                    held.name
                );
            }
            assert_eq!(standing(connection, &held), (1, 1), "{}", held.name);
            assert_eq!(entries(&d, connection), before, "{}", held.name);
        }
    });
}

/// The plans that give the object up apply: the declarations drop it, or replace it by
/// a definition that does not read the column. Its drop goes ahead of the column's,
/// and the database reads clean afterwards. (`--staged` applies one logical change, so a
/// plan that drops the object and the column is an ordinary apply.)
#[test]
#[ignore = "needs PostgreSQL 18 and 16; set PBPS_TEST_PG_DB and PBPS_TEST_PG_OLD_DB"]
fn a_column_drop_applies_where_the_plan_drops_or_replaces_the_object_that_reads_it() {
    let _ = server();
    servers(|url| {
        for held in cases() {
            for (variant, staged) in [("dropped", false), ("replaced", false), ("dropped", true)] {
                let label = format!(
                    "{}-{variant}{}",
                    held.name,
                    if staged { "-staged" } else { "" }
                );
                let own = OwnDatabase::new(url, &label);
                let connection = own.connection();
                on_server(connection, &format!("{}; {}", held.tree, held.create));
                let d = project(&held, connection);
                without_v(&d);
                let now = if variant == "dropped" {
                    ""
                } else {
                    held.replaced
                };
                edit(&d, |text| text.replacen(held.declared, now, 1));
                d.commit();
                let plan = d.dir.join("plan.json");
                succeeds(d.run(&["plan", "--db", connection, "--out", plan.to_str().unwrap()]));
                succeeds(approved_apply(
                    &d,
                    connection,
                    &plan,
                    &["--allow", "destructive,constraint"],
                ));
                let next = succeeds(d.run(&["plan", "--db", connection]));
                assert!(
                    stdout(&next).contains("No changes"),
                    "{label}: {}",
                    stdout(&next)
                );
                succeeds(d.run(&["verify", "--db", connection]));
                let after = if variant == "dropped" { (0, 0) } else { (0, 1) };
                assert_eq!(standing(connection, &held), after, "{label}");
            }
        }
    });
}

/// Negatives: an object that reads another column, and a literal that only spells the
/// column, are not held by a drop of it.
#[test]
#[ignore = "needs PostgreSQL 18 and 16; set PBPS_TEST_PG_DB and PBPS_TEST_PG_OLD_DB"]
fn a_column_drop_beside_an_object_that_does_not_read_it_is_planned() {
    let _ = server();
    servers(|url| {
        let setup = format!(
            "{ORDINARY}; CREATE INDEX ev_x ON app.ev ((k + 1)) WHERE note <> 'v'; \
             ALTER TABLE app.ev ADD CONSTRAINT ev_ck CHECK (note <> 'v' AND k > 0)"
        );
        let own = OwnDatabase::new(url, "no-read");
        let connection = own.connection();
        on_server(connection, &setup);
        let d = adopt("no-read", connection);
        let held = std::fs::read_to_string(d.dir.join("schema/app.ev.yml")).unwrap();
        assert!(held.contains("'v'") && held.contains("(k + 1)"), "{held}");
        without_v(&d);
        d.commit();
        let plan = d.dir.join("plan.json");
        succeeds(d.run(&["plan", "--db", connection, "--out", plan.to_str().unwrap()]));
        succeeds(approved_apply(
            &d,
            connection,
            &plan,
            &["--allow", "destructive,constraint"],
        ));
        succeeds(d.run(&["verify", "--db", connection]));
        assert_eq!(
            scalar(
                connection,
                "SELECT count(*) FROM pg_constraint WHERE conname = 'ev_ck' AND contype = 'c'"
            ),
            1
        );
        assert_eq!(scalar(connection, INDEX_COUNT), 1);
    });
}

/// A deploy that skipped a revision: `note` is dropped in one, `label` is renamed into
/// its name in the next (DEC-474). The index on `label` follows the column, so the drop
/// takes nothing the plan does not say, and the plan applies (DEC-3272.1).
#[test]
#[ignore = "needs PostgreSQL 18 and 16; set PBPS_TEST_PG_DB and PBPS_TEST_PG_OLD_DB"]
fn a_drop_that_frees_a_name_for_a_rename_is_not_refused_for_the_index_that_follows_the_column() {
    let _ = server();
    servers(|url| {
        let own = OwnDatabase::new(url, "frees-name");
        let connection = own.connection();
        on_server(
            connection,
            "CREATE SCHEMA app; CREATE TABLE app.s (id integer PRIMARY KEY, \
             label text NOT NULL, note text NOT NULL); CREATE INDEX s_ix ON app.s (label)",
        );
        let d = adopt("frees-name", connection);
        let file = d.dir.join("schema/app.s.yml");
        let held = std::fs::read_to_string(&file).unwrap();
        let note = "  note:\n    type: text\n    nullable: false\n";
        assert!(held.contains(note) && held.contains("label"), "{held}");
        std::fs::write(&file, held.replacen(note, "", 1)).unwrap();
        succeeds(d.run(&["drop", "app.s.note", "--reason", "not needed"]));
        d.commit();
        let dropped = std::fs::read_to_string(&file).unwrap();
        std::fs::write(&file, dropped.replace("label", "note")).unwrap();
        succeeds(d.run(&["rename", "app.s.label", "note"]));
        d.commit();
        let plan = d.dir.join("plan.json");
        succeeds(d.run(&["plan", "--db", connection, "--out", plan.to_str().unwrap()]));
        succeeds(approved_apply(
            &d,
            connection,
            &plan,
            &["--allow", "destructive,rename"],
        ));
        succeeds(d.run(&["verify", "--db", connection]));
        assert_eq!(
            scalar(
                connection,
                "SELECT count(*) FROM pg_index i JOIN pg_attribute a ON a.attrelid = i.indrelid \
                 AND a.attnum = i.indkey[0] WHERE i.indrelid = 'app.s'::regclass \
                 AND a.attname = 'note' AND NOT i.indisprimary"
            ),
            1
        );
    });
}
