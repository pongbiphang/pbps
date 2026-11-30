//! A detach of a partition whose key clones are of the other kind than the
//! parent's constraints (#3142, DEC-3142.1). PostgreSQL 16 attaches a table's
//! unique constraint as the clone of a parent's primary key, and its primary
//! key as the clone of a unique one; 18 pairs each with its own kind. pbps
//! plans no such attach (DEC-3100.1), so every partition here is attached
//! outside it.
use super::rehearsal1671::Project;
use super::{Pg, code, on_server, scalar, stderr, stdout, succeeds, text_of};

const COLUMNS: &str = "(k integer NOT NULL, n integer NOT NULL)";

/// A parent and one partition of its, attached by hand: each word is a
/// constraint over `(k, n)`, `pk` a primary key and `uq`, `uq2` unique ones,
/// in the order they are made, which decides what the attach pairs.
struct Shape {
    parent: &'static str,
    table: &'static str,
    parents: &'static [&'static str],
    own: &'static [&'static str],
}

fn constraint(table: &str, word: &str) -> String {
    let is = if word == "pk" {
        "PRIMARY KEY"
    } else {
        "UNIQUE"
    };
    format!("ALTER TABLE app.{table} ADD CONSTRAINT {table}_{word} {is} (k, n);")
}

fn attached(shape: &Shape) -> String {
    let Shape {
        parent,
        table,
        parents,
        own,
    } = shape;
    let mut sql = format!("CREATE TABLE app.{parent} {COLUMNS} PARTITION BY RANGE (k);");
    sql.extend(parents.iter().map(|word| constraint(parent, word)));
    sql.push_str(&format!("CREATE TABLE app.{table} {COLUMNS};"));
    sql.extend(own.iter().map(|word| constraint(table, word)));
    sql.push_str(&format!(
        "ALTER TABLE app.{parent} ATTACH PARTITION app.{table} FOR VALUES FROM (0) TO (10);\
         INSERT INTO app.{parent} VALUES (1, 1);"
    ));
    sql
}

fn project(pg: Pg, slug: &str, shapes: &[Shape]) -> Project {
    let mut setup = "CREATE SCHEMA app;".to_owned();
    setup.extend(shapes.iter().map(attached));
    Project::new(&pg.url(), &format!("{slug}-{}", pg.major()), &setup)
}

/// Declares `shape`'s partition a table of its parent's shape, each key under
/// the table's name and `_new`, and the primary key unnamed where `named` is
/// false.
fn detach(p: &Project, shape: &Shape, named: bool) {
    let Shape {
        parent,
        table,
        parents,
        ..
    } = shape;
    let file = p.d.dir.join(format!("schema/app.{parent}.yml"));
    let tree = std::fs::read_to_string(&file).unwrap();
    let (without, _) = tree.split_once("partitions:\n").unwrap();
    std::fs::write(&file, without).unwrap();
    let mut declared = format!(
        "table: app.{table}\ncolumns:\n  k: {{type: integer, nullable: false}}\n  \
         \"n\": {{type: integer, nullable: false}}\n"
    );
    if parents.contains(&"pk") {
        let name = if named {
            format!("name: {table}_pk_new, ")
        } else {
            String::new()
        };
        declared.push_str(&format!("primary_key: {{{name}columns: [k, \"n\"]}}\n"));
    }
    let unique: Vec<String> = parents
        .iter()
        .filter(|word| **word != "pk")
        .map(|word| format!("  {table}_{word}_new: [k, \"n\"]\n"))
        .collect();
    if !unique.is_empty() {
        declared.push_str("unique:\n");
        declared.extend(unique);
    }
    std::fs::write(p.d.dir.join(format!("schema/app.{table}.yml")), declared).unwrap();
}

/// Each key of `app.<table>`'s: its name, its kind and the parent's constraint
/// it is a clone of, or nothing where it is the table's own.
fn keys(p: &Project, table: &str) -> String {
    text_of(
        p.connection(),
        &format!(
            "SELECT string_agg(c.conname::text || ' ' || c.contype::text || ' ' || \
             coalesce(o.conname::text, ''), ',' ORDER BY c.conname) FROM pg_constraint c \
             LEFT JOIN pg_constraint o ON o.oid = c.conparentid \
             WHERE c.conrelid = 'app.{table}'::regclass AND c.contype IN ('p', 'u')"
        ),
    )
}

/// The indexes of `app.<table>`'s, by object number: a rebuilt one is new.
fn indexes(p: &Project, table: &str) -> String {
    text_of(
        p.connection(),
        &format!(
            "SELECT string_agg(indexrelid::oid::text, ',' ORDER BY indexrelid) FROM pg_index \
             WHERE indrelid = 'app.{table}'::regclass"
        ),
    )
}

/// The three measured shapes in which 16 crosses a table's primary key and
/// unique constraints over each other, one of them with the detached primary
/// key left unnamed. A detach exchanges their names: each declared key lands
/// on a constraint of its kind and no index is rebuilt. On 18 the same
/// statements pair each with its own kind, and the same plan applies.
fn exchanges(pg: Pg) {
    let shapes = [
        Shape {
            parent: "ev",
            table: "late",
            parents: &["uq", "pk"],
            own: &["pk", "uq"],
        },
        Shape {
            parent: "log",
            table: "old",
            parents: &["pk", "uq"],
            own: &["uq", "pk"],
        },
        Shape {
            parent: "tri",
            table: "three",
            parents: &["uq", "uq2", "pk"],
            own: &["pk", "uq", "uq2"],
        },
        Shape {
            parent: "anon",
            table: "un",
            parents: &["uq", "pk"],
            own: &["pk", "uq"],
        },
    ];
    let p = project(pg, "exchange-3142", &shapes);
    let before = if pg.major() == 16 {
        [
            "late_pk p ev_uq,late_uq u ev_pk",
            "old_pk p log_uq,old_uq u log_pk",
            "three_pk p tri_uq,three_uq u tri_uq2,three_uq2 u tri_pk",
            "un_pk p anon_uq,un_uq u anon_pk",
        ]
    } else {
        [
            "late_pk p ev_pk,late_uq u ev_uq",
            "old_pk p log_pk,old_uq u log_uq",
            "three_pk p tri_pk,three_uq u tri_uq,three_uq2 u tri_uq2",
            "un_pk p anon_pk,un_uq u anon_uq",
        ]
    };
    let built: Vec<String> = shapes
        .iter()
        .zip(before)
        .map(|(shape, before)| {
            assert_eq!(keys(&p, shape.table), before);
            indexes(&p, shape.table)
        })
        .collect();
    for shape in &shapes {
        detach(&p, shape, shape.table != "un");
    }
    let (plan, _) = p.plan("detach", &[]);
    succeeds(p.apply(&plan, &[]));
    p.in_sync();
    for (shape, after) in shapes.iter().zip([
        "late_pk_new p ,late_uq_new u ",
        "old_pk_new p ,old_uq_new u ",
        "three_pk_new p ,three_uq2_new u ,three_uq_new u ",
        // The unnamed primary key keeps the name of the table's own one.
        "un_pk p ,un_uq_new u ",
    ]) {
        assert_eq!(keys(&p, shape.table), after);
    }
    for (shape, built) in shapes.iter().zip(&built) {
        assert_eq!(&indexes(&p, shape.table), built, "{}", shape.table);
        let rows = format!("SELECT count(*) FROM app.{}", shape.table);
        assert_eq!(scalar(p.connection(), &rows), 1);
    }
}

/// Negatives, nothing crossed: keys of one kind alone, both kinds in the order
/// each takes its own, and clones the engine built itself. Each detaches under
/// the declared names.
fn uncrossed(pg: Pg) {
    let shapes = [
        Shape {
            parent: "ev",
            table: "key",
            parents: &["pk"],
            own: &["pk"],
        },
        Shape {
            parent: "log",
            table: "one",
            parents: &["uq"],
            own: &["uq"],
        },
        Shape {
            parent: "two",
            table: "both",
            parents: &["pk", "uq"],
            own: &["pk", "uq"],
        },
        Shape {
            parent: "made",
            table: "built",
            parents: &["uq", "pk"],
            own: &[],
        },
    ];
    let p = project(pg, "uncrossed-3142", &shapes);
    for shape in &shapes {
        detach(&p, shape, true);
    }
    let (plan, _) = p.plan("detach", &[]);
    succeeds(p.apply(&plan, &[]));
    p.in_sync();
    for (table, after) in [
        ("key", "key_pk_new p "),
        ("one", "one_uq_new u "),
        ("both", "both_pk_new p ,both_uq_new u "),
        ("built", "built_pk_new p ,built_uq_new u "),
    ] {
        assert_eq!(keys(&p, table), after);
    }
}

/// A connected plan of `shape`'s detach is refused naming `pairs`, writes no
/// plan and leaves the partition as it stood.
fn refused(p: &Project, shape: &Shape, named: bool, pairs: &[&str]) {
    let before = keys(p, shape.table);
    detach(p, shape, named);
    succeeds(p.d.run(&["plan"]));
    p.d.commit();
    let path = p.d.dir.join("refused.json");
    let out = p.run(&["plan", "--env", "prod", "--out", path.to_str().unwrap()]);
    let said = format!("{}{}", stdout(&out), stderr(&out));
    assert_ne!(code(&out), 0, "{said}");
    let head = format!(
        "`app.{}` cannot be detached from `app.{}`",
        shape.table, shape.parent
    );
    assert!(said.contains(&head), "{said}");
    for pair in pairs {
        assert!(said.contains(pair), "{pair}\n{said}");
    }
    assert_eq!(
        said.matches(" is held as the ").count(),
        pairs.len(),
        "{said}"
    );
    assert!(!path.exists(), "{said}");
    assert_eq!(keys(p, shape.table), before);
}

/// The crossings no exchange of names undoes: the partition holds no primary
/// key where the parent does, or one where the parent holds none. Each is a
/// project of its own, since one refusal stops a plan. The first is the
/// issue's shape.
#[test]
#[ignore = "needs live PostgreSQL 16; set PBPS_TEST_PG_OLD_DB"]
fn a_crossing_no_rename_undoes_is_refused_when_planned_on_pg16() {
    let cases: [(Shape, bool, &[&str]); 4] = [
        (
            Shape {
                parent: "ev",
                table: "late",
                parents: &["pk", "uq"],
                own: &["uq"],
            },
            true,
            &["the primary key `ev_pk` of `app.ev` is held as the unique constraint `late_uq`"],
        ),
        (
            Shape {
                parent: "ev",
                table: "late",
                parents: &["pk"],
                own: &["uq"],
            },
            false,
            &["the primary key `ev_pk` of `app.ev` is held as the unique constraint `late_uq`"],
        ),
        (
            Shape {
                parent: "ev",
                table: "late",
                parents: &["uq"],
                own: &["pk"],
            },
            true,
            &["the unique constraint `ev_uq` of `app.ev` is held as the primary key `late_pk`"],
        ),
        (
            Shape {
                parent: "ev",
                table: "late",
                parents: &["uq", "uq2"],
                own: &["pk", "uq"],
            },
            true,
            &["the unique constraint `ev_uq` of `app.ev` is held as the primary key `late_pk`"],
        ),
    ];
    for (at, (shape, named, pairs)) in cases.iter().enumerate() {
        let p = project(
            Pg::Old,
            &format!("refused-3142-{at}"),
            std::slice::from_ref(shape),
        );
        refused(&p, shape, *named, pairs);
    }
}

/// Two kinds crossed over different columns exchange nothing: the partition's
/// primary key is over the columns of the parent's unique constraint, so it
/// cannot stand in for the parent's primary key.
#[test]
#[ignore = "needs live PostgreSQL 16; set PBPS_TEST_PG_OLD_DB"]
fn keys_crossed_over_different_columns_are_refused_on_pg16() {
    let p = Project::new(
        &Pg::Old.url(),
        "columns-3142",
        &format!(
            "CREATE SCHEMA app; \
             CREATE TABLE app.ev {COLUMNS} PARTITION BY RANGE (k); \
             ALTER TABLE app.ev ADD CONSTRAINT ev_uq UNIQUE (k); \
             ALTER TABLE app.ev ADD CONSTRAINT ev_pk PRIMARY KEY (k, n); \
             CREATE TABLE app.late {COLUMNS}; \
             ALTER TABLE app.late ADD CONSTRAINT late_pk PRIMARY KEY (k); \
             ALTER TABLE app.late ADD CONSTRAINT late_uq UNIQUE (k, n); \
             ALTER TABLE app.ev ATTACH PARTITION app.late FOR VALUES FROM (0) TO (10)"
        ),
    );
    assert_eq!(keys(&p, "late"), "late_pk p ev_uq,late_uq u ev_pk");
    let file = p.d.dir.join("schema/app.ev.yml");
    let tree = std::fs::read_to_string(&file).unwrap();
    let (without, _) = tree.split_once("partitions:\n").unwrap();
    std::fs::write(&file, without).unwrap();
    std::fs::write(
        p.d.dir.join("schema/app.late.yml"),
        "table: app.late\ncolumns:\n  k: {type: integer, nullable: false}\n  \
         \"n\": {type: integer, nullable: false}\n\
         primary_key: {name: late_pk_new, columns: [k, \"n\"]}\n\
         unique:\n  late_uq_new: [k]\n",
    )
    .unwrap();
    succeeds(p.d.run(&["plan"]));
    p.d.commit();
    let out = p.run(&["plan", "--env", "prod"]);
    let said = format!("{}{}", stdout(&out), stderr(&out));
    assert_ne!(code(&out), 0, "{said}");
    for pair in [
        "the primary key `ev_pk` of `app.ev` is held as the unique constraint `late_uq`",
        "the unique constraint `ev_uq` of `app.ev` is held as the primary key `late_pk`",
    ] {
        assert!(said.contains(pair), "{pair}\n{said}");
    }
}

/// What the refusal says to do works: detached and given the declared keys in
/// one transaction outside pbps, then adopted, the database is what the
/// declarations say.
#[test]
#[ignore = "needs live PostgreSQL 16; set PBPS_TEST_PG_OLD_DB"]
fn a_refused_crossing_repaired_by_hand_is_adopted_with_a_baseline_on_pg16() {
    let shape = Shape {
        parent: "ev",
        table: "late",
        parents: &["pk", "uq"],
        own: &["uq"],
    };
    let p = project(Pg::Old, "repair-3142", std::slice::from_ref(&shape));
    refused(
        &p,
        &shape,
        true,
        &["held as the unique constraint `late_uq`"],
    );
    let other = text_of(
        p.connection(),
        "SELECT conname::text FROM pg_constraint \
         WHERE conrelid = 'app.late'::regclass AND contype = 'u' AND conname <> 'late_uq'",
    );
    on_server(
        p.connection(),
        &format!(
            "BEGIN; \
             ALTER TABLE app.ev DETACH PARTITION app.late; \
             ALTER TABLE app.late DROP CONSTRAINT late_uq, \
                 ADD CONSTRAINT late_pk_new PRIMARY KEY (k, n); \
             ALTER TABLE app.late RENAME CONSTRAINT {other} TO late_uq_new; \
             COMMIT"
        ),
    );
    succeeds(p.run(&["baseline", "--env", "prod", "--reason", "repaired"]));
    p.in_sync();
}

/// A crossing made after planning is refused at apply and nothing moves: the
/// model holds no partition's constraints, so no drift check sees it. The batch
/// refuses it where it renames the primary key. It looks for no unnamed one, so
/// there the read-back refuses the table left without a primary key.
#[test]
#[ignore = "needs live PostgreSQL 16; set PBPS_TEST_PG_OLD_DB"]
fn a_crossing_made_after_planning_is_refused_at_apply_on_pg16() {
    let shape = Shape {
        parent: "ev",
        table: "late",
        parents: &["pk", "uq"],
        own: &["pk", "uq"],
    };
    for (named, refusal) in [
        (true, "no clone of ev_pk on \"app\".\"late\" to rename"),
        (false, "moved while this plan was running"),
    ] {
        let p = project(
            Pg::Old,
            &format!("after-3142-{named}"),
            std::slice::from_ref(&shape),
        );
        detach(&p, &shape, named);
        let (plan, _) = p.plan("detach", &[]);
        on_server(
            p.connection(),
            "BEGIN; \
             ALTER TABLE app.ev DETACH PARTITION app.late; \
             ALTER TABLE app.late DROP CONSTRAINT late_pk; \
             ALTER TABLE app.ev ATTACH PARTITION app.late FOR VALUES FROM (0) TO (10); \
             COMMIT",
        );
        let crossed = keys(&p, "late");
        assert!(crossed.contains("late_uq u ev_pk"), "{crossed}");
        let out = p.apply(&plan, &[]);
        let said = format!("{}{}", stdout(&out), stderr(&out));
        assert_ne!(code(&out), 0, "{said}");
        assert!(said.contains(refusal), "{said}");
        assert_eq!(keys(&p, "late"), crossed);
    }
}

on_both_servers! {
    a_detach_exchanges_the_names_of_crossed_key_clones => exchanges,
    a_detach_renames_uncrossed_key_clones_as_before => uncrossed,
}
