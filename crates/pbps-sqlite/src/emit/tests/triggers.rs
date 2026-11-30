//! Triggers created, changed and dropped through the differ's own route
//! (#3093). Each plan runs on a real SQLite made from its base, and what the
//! engine then holds is read back and held to the declarations: a trigger the
//! plan left rewritten, dropped or never made would show there.

use pbps_dialect::Dialect as _;
use pbps_model::{ChangeSet, RiskClass};

use super::rename_order::{ab, ac};
use super::*;
use crate::catalog::introspect;

/// `schema` with the triggers `(on, name, definition)`.
fn with(mut schema: Schema, triggers: &[(&str, &str, &str)]) -> Schema {
    for (on, name, definition) in triggers {
        schema.modules.insert(
            id(on, name),
            Module {
                kind: ModuleKind::Trigger,
                description: None,
                options: Default::default(),
                definition: (*definition).to_owned(),
            },
        );
    }
    schema
}

fn id(on: &str, name: &str) -> ModuleId {
    ModuleId::Trigger {
        on: ObjectName::new("main", on),
        name: name.into(),
    }
}

/// `t(a, b)` and `log(y)`, with `u(a, b)` beside them.
fn tables(views: &[(&str, &str)]) -> Schema {
    schema(
        &[
            ("t", ab()),
            ("u", ab()),
            ("log", table(&[("y", col("integer"))])),
        ],
        views,
    )
}

/// A database holding `schema`, made by the plan from an empty one.
fn made(schema: &Schema, ids: &IdsFile) -> Fresh {
    let empty = (&Schema::default(), &IdsFile::default());
    let out = plan(empty, (schema, ids), &Sqlite::default()).expect("plans from nothing");
    let mut db = Fresh::memory();
    run(db.connection(), &out).unwrap_or_else(|e| panic!("{e}"));
    db
}

/// What a plan did: its statements, and the differ's changes with their risks.
struct Applied {
    sql: Vec<String>,
    changes: ChangeSet,
    db: Fresh,
}

impl Applied {
    /// Where the one statement starting with `start` is.
    fn at(&self, start: &str) -> usize {
        let found: Vec<usize> = self
            .sql
            .iter()
            .enumerate()
            .filter(|(_, sql)| sql.starts_with(start))
            .map(|(at, _)| at)
            .collect();
        assert_eq!(found.len(), 1, "`{start}` once in {:#?}", self.sql);
        found[0]
    }

    fn touches(&self, trigger: &str) -> bool {
        let quoted = format!("\"{trigger}\"");
        self.sql
            .iter()
            .any(|sql| sql.contains("TRIGGER") && sql.contains(&quoted))
    }

    fn risks(&self) -> Vec<RiskClass> {
        self.changes.risks().into_iter().collect()
    }
}

fn diffed(base: (&Schema, &IdsFile), declared: (&Schema, &IdsFile)) -> Result<ChangeSet, String> {
    let hints = Hints::default();
    let side = |(schema, ids)| pbps_diff::Side { schema, ids };
    pbps_diff::diff(side(base), side(declared), &Sqlite::default(), &hints)
        .map(|planned| ChangeSet {
            changes: planned.changes.clone(),
        })
        .map_err(|errors| {
            errors
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("\n")
        })
}

/// Plans `base` to `declared`, runs it on a database made of `base`, and holds
/// what the engine then keeps of every module to the declarations, which is
/// what leaves the next plan empty.
fn applied(base: &Schema, declared: &Schema, seeds: &[(&str, &str)]) -> Applied {
    let (base_ids, declared_ids) = (ids(base, &[]), ids(declared, seeds));
    let dialect = Sqlite::default();
    let changes = diffed((base, &base_ids), (declared, &declared_ids)).expect("diffs");
    let out = plan((base, &base_ids), (declared, &declared_ids), &dialect).expect("plans");
    let mut db = made(base, &base_ids);
    run(db.connection(), &out).unwrap_or_else(|e| panic!("{e}\nplan: {:#?}", sql_text(&out)));
    let pulled = introspect(db.connection()).expect("the catalog reads");
    assert_eq!(
        pulled.schema.modules.keys().collect::<Vec<_>>(),
        declared.modules.keys().collect::<Vec<_>>(),
        "{:#?}",
        sql_text(&out)
    );
    for (id, module) in &declared.modules {
        let now = &pulled.schema.modules[id];
        assert!(
            dialect.module_matches_declaration(module, now),
            "{id:?}: declared {:?}, held {:?}",
            module.definition,
            now.definition
        );
    }
    Applied {
        sql: sql_text(&out).into_iter().map(str::to_owned).collect(),
        changes,
        db,
    }
}

fn count(db: &mut Fresh, table: &str) -> i64 {
    db.connection()
        .query(&format!("SELECT count(*) FROM {table}"), &[])
        .expect("count")[0]
        .integer(0)
        .expect("integer")
}

/// What the differ refuses the plan from `base` to `declared` with.
fn refused(base: &Schema, declared: &Schema, seeds: &[(&str, &str)]) -> String {
    let (base_ids, declared_ids) = (ids(base, &[]), ids(declared, seeds));
    diffed((base, &base_ids), (declared, &declared_ids)).expect_err("the plan is refused")
}

#[test]
fn a_trigger_is_created_dropped_and_edited_on_the_engine_and_reads_back_as_declared() {
    let none = tables(&[]);
    let first = "AFTER INSERT ON t\nBEGIN\n  INSERT INTO log VALUES (new.a);\n  \
                 SELECT CASE WHEN new.a > 0 THEN 'END' END;\nEND";
    let one = with(tables(&[]), &[("t", "g", first)]);
    let mut created = applied(&none, &one, &[]);
    assert_eq!(created.sql, [format!("CREATE TRIGGER main.\"g\" {first};")]);
    assert!(created.risks().is_empty(), "{:?}", created.changes);
    created
        .db
        .connection()
        .execute_batch("INSERT INTO t VALUES (1, 'x')")
        .expect("a write");
    assert_eq!(count(&mut created.db, "log"), 1);

    // An edit is one drop and one create, in no gated class.
    let second = first.replace("(new.a)", "(new.a + 1)");
    let two = with(tables(&[]), &[("t", "g", &second)]);
    let edited = applied(&one, &two, &[]);
    assert_eq!(
        edited.sql,
        [
            "DROP TRIGGER main.\"g\";".to_owned(),
            format!("CREATE TRIGGER main.\"g\" {second};"),
        ]
    );
    assert!(edited.risks().is_empty(), "{:?}", edited.changes);

    let dropped = applied(&two, &none, &[]);
    assert_eq!(dropped.sql, ["DROP TRIGGER main.\"g\";"]);
    assert_eq!(dropped.risks(), [RiskClass::Destructive]);
}

/// The create order of the module classes, which the engine would not hold
/// anyone to for a body: it accepts a trigger naming what is not there yet.
#[test]
fn a_trigger_is_created_after_and_dropped_before_the_table_and_views_it_names() {
    // `a_reads` sorts before the view it reads, so a plan by name would be
    // wrong.
    let full = with(
        tables(&[("z_view", "SELECT a FROM t")]),
        &[
            (
                "log",
                "a_reads",
                "AFTER INSERT ON log BEGIN SELECT a FROM z_view; END",
            ),
            (
                "z_view",
                "a_on_view",
                "INSTEAD OF INSERT ON z_view BEGIN INSERT INTO t (a) VALUES (new.a); END",
            ),
        ],
    );
    let empty = Schema::default();
    let created = applied(&empty, &full, &[]);
    let view = created.at("CREATE VIEW main.\"z_view\"");
    for after in ["a_reads", "a_on_view"] {
        let trigger = created.at(&format!("CREATE TRIGGER main.\"{after}\""));
        assert!(view < trigger, "{:#?}", created.sql);
        assert!(created.at("CREATE TABLE main.\"t\"") < trigger);
    }
    let removed = applied(&full, &empty, &[]);
    let view = removed.at("DROP VIEW main.\"z_view\"");
    for before in ["a_reads", "a_on_view"] {
        let trigger = removed.at(&format!("DROP TRIGGER main.\"{before}\""));
        assert!(trigger < view, "{:#?}", removed.sql);
        assert!(trigger < removed.at("DROP TABLE main.\"t\""));
    }
}

#[test]
fn an_edited_view_restates_its_instead_of_triggers_and_the_triggers_remain() {
    let triggers = [
        (
            "v",
            "on_v",
            "INSTEAD OF INSERT ON v BEGIN INSERT INTO log VALUES (new.a); END",
        ),
        (
            "w",
            "on_w",
            "INSTEAD OF INSERT ON w BEGIN INSERT INTO log VALUES (new.a); END",
        ),
    ];
    let base = with(
        tables(&[("v", "SELECT a FROM t"), ("w", "SELECT a FROM t")]),
        &triggers,
    );
    let declared = with(
        tables(&[("v", "SELECT a, b FROM t"), ("w", "SELECT a FROM t")]),
        &triggers,
    );
    let mut out = applied(&base, &declared, &[]);
    let drop = out.at("DROP TRIGGER main.\"on_v\"");
    let view = out.at("CREATE VIEW main.\"v\"");
    assert!(drop < out.at("DROP VIEW main.\"v\""), "{:#?}", out.sql);
    assert!(
        view < out.at("CREATE TRIGGER main.\"on_v\""),
        "{:#?}",
        out.sql
    );
    // Negative: a trigger on another view is left as it stands.
    assert!(!out.touches("on_w"), "{:#?}", out.sql);
    assert!(out.risks().is_empty(), "{:?}", out.changes);
    out.db
        .connection()
        .execute_batch("INSERT INTO v VALUES (5, 'x')")
        .expect("the restated trigger takes the write");
    assert_eq!(count(&mut out.db, "log"), 1);
}

#[test]
fn a_column_rename_with_the_trigger_updated_applies_and_reads_back_as_declared() {
    let renamed = |column: &str| {
        let mut schema = tables(&[]);
        if column == "c" {
            schema.tables.insert(tn("t"), ac());
        }
        with(
            schema,
            &[(
                "t",
                "g",
                &format!(
                    "AFTER UPDATE OF {column} ON t WHEN new.{column} <> old.{column} BEGIN \
                     INSERT INTO log VALUES (new.a); END"
                ),
            )],
        )
    };
    let out = applied(&renamed("b"), &renamed("c"), &[("t.c", "t.b")]);
    let rename = out.at("ALTER TABLE main.\"t\" RENAME COLUMN");
    assert!(out.at("DROP TRIGGER main.\"g\"") < rename, "{:#?}", out.sql);
    assert!(
        rename < out.at("CREATE TRIGGER main.\"g\""),
        "{:#?}",
        out.sql
    );
    assert_eq!(out.risks(), [RiskClass::Rename], "{:?}", out.changes);
}

/// The renamed table's own trigger is a drop under the old table's name and a
/// create under the new one; another table's trigger that writes it is torn
/// down. Without that the engine would hold the new name in quotes, which the
/// declaration does not.
#[test]
fn a_table_rename_restates_the_triggers_that_name_it() {
    let schema_of = |name: &str| {
        let mut schema = tables(&[]);
        let t = schema.tables.remove(&tn("t")).expect("t");
        schema.tables.insert(tn(name), t);
        with(
            schema,
            &[
                (
                    name,
                    "own",
                    &format!("AFTER INSERT ON {name} BEGIN SELECT new.a; END"),
                ),
                (
                    "log",
                    "writes",
                    &format!("AFTER INSERT ON log BEGIN UPDATE {name} SET a = new.y; END"),
                ),
                ("u", "apart", "AFTER INSERT ON u BEGIN SELECT new.a; END"),
            ],
        )
    };
    let seeds = [("t2", "t"), ("t2.a", "t.a"), ("t2.b", "t.b")];
    let out = applied(&schema_of("t"), &schema_of("t2"), &seeds);
    let rename = out.at("ALTER TABLE main.\"t\" RENAME TO");
    for name in ["own", "writes"] {
        let drop = out.at(&format!("DROP TRIGGER main.\"{name}\""));
        let create = out.at(&format!("CREATE TRIGGER main.\"{name}\""));
        assert!(drop < rename && rename < create, "{:#?}", out.sql);
    }
    assert!(!out.touches("apart"), "{:#?}", out.sql);
    assert_eq!(out.risks(), [RiskClass::Rename], "{:?}", out.changes);
}

#[test]
fn a_column_rename_or_drop_restates_a_trigger_holding_a_double_quoted_string() {
    // The trigger names nothing that changes.
    let quoted = [(
        "u",
        "says",
        "AFTER INSERT ON u BEGIN INSERT INTO log VALUES (\"hello\"); END",
    )];
    let base = with(tables(&[]), &quoted);
    let mut renamed = tables(&[]);
    renamed.tables.insert(tn("t"), ac());
    let mut shorter = tables(&[]);
    shorter
        .tables
        .insert(tn("t"), table(&[("a", col("integer"))]));
    for (declared, seeds) in [
        (with(renamed, &quoted), vec![("t.c", "t.b")]),
        (with(shorter, &quoted), Vec::new()),
    ] {
        let out = applied(&base, &declared, &seeds);
        assert!(out.touches("says"), "{:#?}", out.sql);
    }
    // Negative: a table rename leaves the string, and the trigger.
    let mut moved = tables(&[]);
    let t = moved.tables.remove(&tn("t")).expect("t");
    moved.tables.insert(tn("t2"), t);
    let out = applied(
        &base,
        &with(moved, &quoted),
        &[("t2", "t"), ("t2.a", "t.a"), ("t2.b", "t.b")],
    );
    assert!(!out.touches("says"), "{:#?}", out.sql);
}

/// The engine refuses a rename or a drop of a column a trigger reaches through
/// a view. The view redefined to keep the name leaves the trigger's text true,
/// so it comes down before the column goes and is made again.
#[test]
fn a_view_redefined_to_keep_a_renamed_or_dropped_column_restates_its_reader() {
    let reader = [(
        "log",
        "reader",
        "AFTER INSERT ON log BEGIN SELECT b FROM v; END",
    )];
    let base = with(tables(&[("v", "SELECT * FROM t")]), &reader);
    let mut declared = tables(&[("v", "SELECT a, c AS b FROM t")]);
    declared.tables.insert(tn("t"), ac());
    let out = applied(&base, &with(declared, &reader), &[("t.c", "t.b")]);
    let rename = out.at("ALTER TABLE main.\"t\" RENAME COLUMN");
    assert!(
        out.at("DROP TRIGGER main.\"reader\"") < rename,
        "{:#?}",
        out.sql
    );
    // Dropped for good from the table, and given back by the view alone.
    let mut declared = tables(&[("v", "SELECT a, a AS b FROM t")]);
    declared
        .tables
        .insert(tn("t"), table(&[("a", col("integer"))]));
    let out = applied(&base, &with(declared, &reader), &[]);
    let dropped = out.at("ALTER TABLE main.\"t\" DROP COLUMN");
    assert!(
        out.at("DROP TRIGGER main.\"reader\"") < dropped,
        "{:#?}",
        out.sql
    );
}

#[test]
fn a_column_drop_takes_down_the_triggers_the_engine_would_refuse_it_for() {
    let mut shorter = tables(&[]);
    shorter
        .tables
        .insert(tn("t"), table(&[("a", col("integer"))]));
    // Edited to stop reading the column: the old text has to be gone before the
    // drop, not replaced after it.
    let base = with(
        tables(&[]),
        &[(
            "log",
            "edited",
            "AFTER INSERT ON log BEGIN SELECT b FROM t; END",
        )],
    );
    let declared = with(
        shorter.clone(),
        &[(
            "log",
            "edited",
            "AFTER INSERT ON log BEGIN SELECT a FROM t; END",
        )],
    );
    let out = applied(&base, &declared, &[]);
    let dropped = out.at("ALTER TABLE main.\"t\" DROP COLUMN");
    assert!(
        out.at("DROP TRIGGER main.\"edited\"") < dropped,
        "{:#?}",
        out.sql
    );
    assert_eq!(out.risks(), [RiskClass::Destructive], "the column's");
    let trigger_drop = out
        .changes
        .changes
        .iter()
        .find(|p| matches!(p.change, Change::Module(_)) && !p.risks.is_empty());
    assert!(trigger_drop.is_none(), "{:?}", out.changes);

    // A view the drop tears down is away while the column goes, and a trigger
    // that reads it would fail the drop.
    let reader = [(
        "log",
        "reads_view",
        "AFTER INSERT ON log BEGIN SELECT a FROM v; END",
    )];
    let base = with(tables(&[("v", "SELECT * FROM t")]), &reader);
    let mut declared = tables(&[("v", "SELECT * FROM t")]);
    declared
        .tables
        .insert(tn("t"), table(&[("a", col("integer"))]));
    let out = applied(&base, &with(declared, &reader), &[]);
    let dropped = out.at("ALTER TABLE main.\"t\" DROP COLUMN");
    assert!(
        out.at("DROP TRIGGER main.\"reads_view\"") < dropped,
        "{:#?}",
        out.sql
    );

    // The name given back in the same plan: the trigger stands around it.
    let kept = [("t", "g", "AFTER INSERT ON t BEGIN SELECT new.b; END")];
    let base = with(tables(&[]), &kept);
    let out = applied(&base, &with(tables(&[]), &kept), &[("t.b", "t.b_again")]);
    assert!(out.touches("g"), "{:#?}", out.sql);
}

/// A view dropped for good is gone from the plan's first statements on, and a
/// trigger still reading it fails any rename: the one edited to stop reading it
/// is taken down before the rename, not replaced after it.
#[test]
fn a_trigger_that_stops_reading_a_dropped_view_is_gone_before_a_rename() {
    let base = with(
        tables(&[("v", "SELECT a FROM u")]),
        &[("log", "g", "AFTER INSERT ON log BEGIN SELECT a FROM v; END")],
    );
    let mut declared = tables(&[]);
    declared.tables.insert(tn("t"), ac());
    let declared = with(
        declared,
        &[("log", "g", "AFTER INSERT ON log BEGIN SELECT 1; END")],
    );
    let out = applied(&base, &declared, &[("t.c", "t.b")]);
    let rename = out.at("ALTER TABLE main.\"t\" RENAME COLUMN");
    assert!(out.at("DROP TRIGGER main.\"g\"") < rename, "{:#?}", out.sql);
}

/// Runs the plan from `base` to `declared` on a database of `base`, in one
/// transaction as an apply does, and returns its statements and the engine's
/// refusal of the one it would not take; the database is then as it was.
fn engine_refuses(
    base: &Schema,
    declared: &Schema,
    seeds: &[(&str, &str)],
) -> (Vec<String>, String) {
    let (base_ids, declared_ids) = (ids(base, &[]), ids(declared, seeds));
    let out = plan(
        (base, &base_ids),
        (declared, &declared_ids),
        &Sqlite::default(),
    )
    .expect("the differ lets it by");
    let mut db = made(base, &base_ids);
    let before = introspect(db.connection()).expect("reads").schema;
    db.connection().execute_batch("BEGIN").expect("begin");
    let said = run(db.connection(), &out).expect_err("the engine refuses a statement");
    db.connection().execute_batch("ROLLBACK").expect("rollback");
    assert_eq!(introspect(db.connection()).expect("reads").schema, before);
    (
        sql_text(&out).into_iter().map(str::to_owned).collect(),
        said,
    )
}

/// Rule D cannot judge a name something the trigger reaches still holds. The
/// trigger is then left standing, and where it does mean what the plan removes,
/// the engine refuses the statement: nothing is applied broken and silent.
#[test]
fn a_kept_trigger_that_may_mean_what_is_removed_is_left_for_the_engine_to_refuse() {
    let mut shorter = tables(&[]);
    shorter
        .tables
        .insert(tn("t"), table(&[("a", col("integer"))]));
    // It reads `t.b`; `u`, which it is on, has a `b` too.
    let reads = [(
        "u",
        "g",
        "AFTER INSERT ON u BEGIN INSERT INTO log SELECT t.b FROM t; END",
    )];
    let (sql, said) = engine_refuses(&with(tables(&[]), &reads), &with(shorter, &reads), &[]);
    assert!(!sql.iter().any(|s| s.contains("TRIGGER")), "{sql:#?}");
    assert!(
        said.contains("DROP COLUMN") && said.contains("error in trigger g"),
        "{said}"
    );
    // A dropped view the trigger reads, which rule D leaves because it names
    // another view: the rename that follows fails.
    let reads = [(
        "log",
        "g",
        "AFTER INSERT ON log BEGIN SELECT 1 FROM v, w; END",
    )];
    let base = with(
        tables(&[("v", "SELECT a FROM t"), ("w", "SELECT a FROM t")]),
        &reads,
    );
    let mut declared = tables(&[("w", "SELECT a FROM t")]);
    declared.tables.insert(tn("t"), ac());
    let (sql, said) = engine_refuses(&base, &with(declared, &reads), &[("t.c", "t.b")]);
    assert!(!sql.iter().any(|s| s.contains("TRIGGER")), "{sql:#?}");
    assert!(
        said.contains("RENAME COLUMN") && said.contains("error in trigger g"),
        "{said}"
    );
}

/// The two stale names no statement is refused for, left standing or not: a
/// table dropped after every checked statement of its plan, and a column a
/// trigger only writes. The rehearsal's compile reports both.
#[test]
fn a_dropped_table_or_a_written_column_is_taken_by_the_engine_and_reported_by_the_rehearsal() {
    let mut without = tables(&[("w", "SELECT a FROM t")]);
    without.tables.remove(&tn("u"));
    without.tables.insert(tn("t"), ac());
    let mut shorter = tables(&[]);
    shorter
        .tables
        .insert(tn("t"), table(&[("a", col("integer"))]));
    for (base, declared, trigger, seeds, said) in [
        (
            tables(&[("w", "SELECT a FROM t")]),
            without,
            (
                "log",
                "g",
                "AFTER INSERT ON log BEGIN SELECT 1 FROM u, w; END",
            ),
            vec![("t.c", "t.b")],
            "no such table: main.u",
        ),
        (
            tables(&[]),
            shorter,
            ("u", "g", "AFTER INSERT ON u BEGIN UPDATE t SET b = 1; END"),
            Vec::new(),
            "no such column: b",
        ),
    ] {
        let triggers = [trigger];
        let (base, declared) = (with(base, &triggers), with(declared, &triggers));
        let (base_ids, declared_ids) = (ids(&base, &[]), ids(&declared, &seeds));
        let out = plan(
            (&base, &base_ids),
            (&declared, &declared_ids),
            &Sqlite::default(),
        )
        .expect("the differ lets it by");
        assert!(
            !out.iter().any(|s| s.sql.contains("TRIGGER")),
            "{:#?}",
            sql_text(&out)
        );
        let mut db = made(&base, &base_ids);
        let before = crate::rehearsal::resolution(db.connection()).expect("resolves");
        run(db.connection(), &out).expect("the engine takes every statement");
        let broken = crate::rehearsal::resolution(db.connection())
            .expect("resolves")
            .new_since(&before, &crate::rehearsal::Renamed::default());
        assert!(
            !broken.is_empty() && broken.iter().all(|line| line.contains(said)),
            "{said}: {broken:?}"
        );
    }
}

/// The case nothing reports (DEC-3093.6), held here so that a change in it
/// shows: a double-quoted name that no longer resolves is a string to SQLite,
/// so the trigger compiles and writes the name where it wrote the column. `u`
/// keeps a `b`, so the differ lets the plan by.
#[test]
fn a_double_quoted_name_that_goes_becomes_a_string_nothing_reports() {
    let reads = [(
        "u",
        "g",
        "AFTER INSERT ON u BEGIN INSERT INTO log SELECT \"b\" FROM t WHERE new.b IS NOT NULL; END",
    )];
    let mut dropped = tables(&[]);
    dropped
        .tables
        .insert(tn("t"), table(&[("a", col("integer"))]));
    let mut renamed = tables(&[]);
    renamed.tables.insert(tn("t"), ac());
    for (declared, seeds, row) in [
        (dropped, Vec::new(), "(1)"),
        (renamed, vec![("t.c", "t.b")], "(1, 'x')"),
    ] {
        let mut out = applied(&with(tables(&[]), &reads), &with(declared, &reads), &seeds);
        let db = out.db.connection();
        assert!(
            crate::rehearsal::resolution(db)
                .expect("resolves")
                .failing()
                .is_empty()
        );
        db.execute_batch(&format!(
            "INSERT INTO t VALUES {row}; INSERT INTO u VALUES (1, 'x')"
        ))
        .expect("a write");
        let wrote = db.query("SELECT y FROM log", &[]).expect("the log");
        assert_eq!(wrote[0].text(0).expect("text"), "b");
    }
}

/// A column named like a word of the syntax: a trigger left as it was and
/// reading it bare is the engine's to refuse, and one edited to stop reading it
/// is made again before the drop, for all the `END` it still writes.
#[test]
fn a_column_named_like_a_syntax_word_is_held_by_an_unedited_trigger_and_not_by_an_edited_one() {
    let booking = |columns: &[&str], definition: &str| {
        let columns: Vec<(&str, Column)> = columns.iter().map(|c| (*c, col("integer"))).collect();
        with(
            schema(
                &[
                    ("booking", table(&columns)),
                    ("log", table(&[("y", col("integer"))])),
                ],
                &[],
            ),
            &[("log", "g", definition)],
        )
    };
    let bare = "AFTER INSERT ON log BEGIN SELECT end FROM booking; END";
    let (sql, said) = engine_refuses(&booking(&["a", "end"], bare), &booking(&["a"], bare), &[]);
    assert!(!sql.iter().any(|s| s.contains("TRIGGER")), "{sql:#?}");
    assert!(said.contains("error in trigger g"), "{said}");

    for before in [
        bare,
        "AFTER INSERT ON log BEGIN SELECT booking.end FROM booking; END",
    ] {
        let out = applied(
            &booking(&["a", "end"], before),
            &booking(
                &["a"],
                "AFTER INSERT ON log BEGIN SELECT a FROM booking; END",
            ),
            &[],
        );
        let dropped = out.at("ALTER TABLE main.\"booking\" DROP COLUMN");
        assert!(
            out.at("DROP TRIGGER main.\"g\"") < dropped,
            "{:#?}",
            out.sql
        );
    }
}

/// A rename the trigger's declaration did not follow, which rule D leaves: the
/// engine would rewrite the trigger's text, and the plan makes it again as
/// declared. It then says what it said before the rename, which the rehearsal
/// reports.
#[test]
fn a_kept_trigger_a_rename_may_rewrite_is_made_again_as_declared() {
    // It reads `t.b` and is on `u`, which has a `b`.
    let reads = [(
        "u",
        "g",
        "AFTER INSERT ON u BEGIN INSERT INTO log SELECT t.b FROM t; END",
    )];
    let base = with(tables(&[]), &reads);
    let mut declared = tables(&[]);
    declared.tables.insert(tn("t"), ac());
    let mut out = applied(&base, &with(declared, &reads), &[("t.c", "t.b")]);
    let rename = out.at("ALTER TABLE main.\"t\" RENAME COLUMN");
    assert!(out.at("DROP TRIGGER main.\"g\"") < rename, "{:#?}", out.sql);
    assert!(
        rename < out.at("CREATE TRIGGER main.\"g\""),
        "{:#?}",
        out.sql
    );
    let broken = crate::rehearsal::resolution(out.db.connection())
        .expect("resolves")
        .failing();
    assert!(
        !broken.is_empty() && broken.iter().all(|l| l.contains("no such column: t.b")),
        "{broken:?}"
    );
}

/// A rename drops nothing for good, so it leaves no refusal standing. Here a
/// view goes and a table takes its name, with a column renamed on the way: the
/// trigger reads that name and spells the old column, and nothing rewrites it.
/// Left standing while the view is away, it would fail the table rename.
#[test]
fn a_trigger_reading_a_view_a_renamed_table_replaces_is_made_again() {
    // `b` is `u`'s.
    let reads = [
        (
            "u",
            "g",
            "AFTER INSERT ON u BEGIN INSERT INTO log SELECT u.b FROM u, report; END",
        ),
        ("log", "h", "AFTER INSERT ON log BEGIN SELECT new.y; END"),
    ];
    let base = with(tables(&[("report", "SELECT y FROM log")]), &reads);
    let mut declared = tables(&[]);
    declared.tables.remove(&tn("t"));
    declared.tables.insert(tn("report"), ac());
    let out = applied(
        &base,
        &with(declared, &reads),
        &[("report", "t"), ("report.a", "t.a"), ("report.c", "t.b")],
    );
    let rename = out.at("ALTER TABLE main.\"t\" RENAME TO");
    assert!(out.at("DROP TRIGGER main.\"g\"") < rename, "{:#?}", out.sql);
    assert!(
        rename < out.at("CREATE TRIGGER main.\"g\""),
        "{:#?}",
        out.sql
    );
    assert!(!out.touches("h"), "{:#?}", out.sql);
}

/// The new text is what counts: the old one is gone before any statement it may
/// fail or be rewritten by, so one plan takes the edit and the change.
#[test]
fn an_edited_trigger_comes_down_before_every_statement_its_old_text_may_break() {
    let one = |on: &'static str, body: &str| {
        let definition = format!("AFTER INSERT ON {on} BEGIN {body}; END");
        move |schema: Schema| with(schema, &[(on, "g", &definition)])
    };
    let mut shorter = tables(&[]);
    shorter
        .tables
        .insert(tn("t"), table(&[("a", col("integer"))]));
    // Moved from `t.b` to `u.b`, still naming `t`, while `t.b` is dropped.
    let base = one("u", "INSERT INTO log SELECT t.b FROM t")(tables(&[]));
    let moved = one("u", "INSERT INTO log SELECT u.b FROM u, t")(shorter);
    let out = applied(&base, &moved, &[]);
    let dropped = out.at("ALTER TABLE main.\"t\" DROP COLUMN");
    assert!(
        out.at("DROP TRIGGER main.\"g\"") < dropped,
        "{:#?}",
        out.sql
    );
    assert!(
        dropped < out.at("CREATE TRIGGER main.\"g\""),
        "{:#?}",
        out.sql
    );

    // The old text was broken before the plan, and names nothing the rename
    // touches: standing, it would fail the rename.
    let broken = one("log", "SELECT nope FROM t")(tables(&[]));
    let mended = one("log", "SELECT a FROM t");
    let mut renamed = tables(&[]);
    renamed.tables.insert(tn("u"), ac());
    let out = applied(&broken, &mended(renamed), &[("u.c", "u.b")]);
    let rename = out.at("ALTER TABLE main.\"u\" RENAME COLUMN");
    assert!(out.at("DROP TRIGGER main.\"g\"") < rename, "{:#?}", out.sql);

    // Negative: with no statement it could fail, the edit is one drop and one
    // create, side by side at the end.
    let mut longer = tables(&[]);
    longer.tables.insert(
        tn("u"),
        table(&[
            ("a", col("integer")),
            ("b", col("text")),
            ("c", col("text")),
        ]),
    );
    let out = applied(&broken, &mended(longer), &[]);
    let drop = out.at("DROP TRIGGER main.\"g\"");
    assert_eq!(
        drop + 1,
        out.at("CREATE TRIGGER main.\"g\""),
        "{:#?}",
        out.sql
    );
    assert!(
        drop > out.at("ALTER TABLE main.\"u\" ADD COLUMN"),
        "{:#?}",
        out.sql
    );
}

/// Every trigger writes `END` and `ON`, and most `FOR EACH ROW`, `new.` and
/// `old.`, so those words, and every word SQLite reserves, name a removed
/// column or table only quoted or after a `.` (DEC-3093.6).
#[test]
fn a_removed_name_that_trigger_syntax_writes_counts_only_quoted_or_qualified() {
    let booking = |columns: &[&str], definition: &str| {
        let columns: Vec<(&str, Column)> = columns.iter().map(|c| (*c, col("integer"))).collect();
        with(
            schema(&[("booking", table(&columns))], &[]),
            &[("booking", "g", definition)],
        )
    };
    let judged = |name: &str, definition: &str| {
        let (base, declared) = (
            booking(&["a", name], definition),
            booking(&["a"], definition),
        );
        let (bi, di) = (ids(&base, &[]), ids(&declared, &[]));
        diffed((&base, &bi), (&declared, &di))
    };
    let plain = "AFTER INSERT ON booking FOR EACH ROW BEGIN SELECT old.a, new.a; END";
    for name in ["end", "row", "old", "new", "END", "for", "each", "begin"] {
        judged(name, plain).unwrap_or_else(|e| panic!("{name}: {e}"));
    }
    // The reserved words of a trigger's head and its statements.
    let writes = "AFTER UPDATE ON booking FOR EACH ROW WHEN new.a IS NOT NULL BEGIN \
        INSERT INTO booking(a) VALUES (1); UPDATE booking SET a = 2 WHERE a = 1; \
        DELETE FROM booking WHERE a IN (SELECT a FROM booking); END";
    for name in [
        "update", "on", "when", "is", "not", "null", "insert", "into", "values", "set", "where",
        "delete", "from", "in", "select", "UPDATE",
    ] {
        judged(name, writes).unwrap_or_else(|e| panic!("{name}: {e}"));
    }
    // A bare use is left to the engine and the rehearsal.
    judged(
        "end",
        "AFTER INSERT ON booking BEGIN SELECT 1 FROM booking WHERE end > 0; END",
    )
    .expect("bare");
    for (name, body) in [
        ("end", "SELECT \"end\" FROM booking"),
        ("end", "SELECT new.end"),
        ("end", "SELECT new /* c */ . END"),
        ("row", "SELECT [row] FROM booking"),
        ("old", "SELECT new.old"),
        ("new", "SELECT booking.new FROM booking"),
        ("update", "SELECT \"update\" FROM booking"),
        ("on", "SELECT new.[on]"),
        ("select", "SELECT `select` FROM booking"),
    ] {
        let definition = format!("AFTER INSERT ON booking BEGIN {body}; END");
        let said = judged(name, &definition).expect_err(&definition);
        assert!(
            said.contains("trigger `main.booking.g`")
                && said.contains(&format!("column `main.booking.{name}`")),
            "{definition}: {said}"
        );
    }
}

/// The removed-name rule judges only a kept trigger, the same name on the same
/// table: one moved to another table is created, and the engine and the
/// rehearsal judge it as any new one. A word that is called or follows `AS` is
/// never the removed column (DEC-3093.6).
#[test]
fn a_moved_trigger_a_call_and_an_alias_are_not_held_to_a_removed_column() {
    let at = |columns: &[&str], on: &str, body: &str| {
        let columns: Vec<(&str, Column)> = columns.iter().map(|c| (*c, col("integer"))).collect();
        let definition = format!("AFTER INSERT ON {on} BEGIN {body}; END");
        with(
            schema(
                &[
                    ("t", table(&columns)),
                    ("u", ab()),
                    ("log", table(&[("y", col("integer"))])),
                ],
                &[],
            ),
            &[(on, "g", definition.as_str())],
        )
    };
    let judged = |name: &str, base_on: &str, declared_on: &str, body: &str| {
        let (base, declared) = (
            at(&["a", name], base_on, body),
            at(&["a"], declared_on, body),
        );
        let (bi, di) = (ids(&base, &[]), ids(&declared, &[]));
        diffed((&base, &bi), (&declared, &di))
    };
    let stale = "INSERT INTO log SELECT b FROM t";
    let said = judged("b", "log", "log", stale).expect_err("kept");
    assert!(
        said.contains("trigger `main.log.g`") && said.contains("column `main.t.b`"),
        "{said}"
    );
    // Negative: the same text, on a trigger moved from `u` to `log`.
    judged("b", "u", "log", stale).expect("moved");
    for (name, body) in [
        ("length", "INSERT INTO log SELECT length('x') FROM t"),
        ("b", "INSERT INTO log SELECT 1 AS b FROM t"),
        ("b", "INSERT INTO log SELECT a AS \"b\" FROM t"),
        ("b", "INSERT INTO log SELECT b.y FROM t, log AS b"),
        ("b", "INSERT INTO log(y) SELECT CAST(a AS b) FROM t"),
    ] {
        judged(name, "log", "log", body).unwrap_or_else(|e| panic!("{body}: {e}"));
    }
}

/// Only a drop nobody restates is gated: an edit made as a drop and a create,
/// and a trigger made again around a rename or a view's edit, are not. A move
/// to another table, and a table's name passing to another table, are drops.
#[test]
fn a_trigger_drop_is_destructive_and_a_restated_one_is_not() {
    let body = |on: &str| format!("AFTER INSERT ON {on} BEGIN SELECT 1; END");
    let gated_drops = |base: &Schema, declared: &Schema, seeds: &[(&str, &str)]| {
        let (base_ids, declared_ids) = (ids(base, &[]), ids(declared, seeds));
        let changes = diffed((base, &base_ids), (declared, &declared_ids)).expect("diffs");
        let drops: Vec<bool> = changes
            .changes
            .iter()
            .filter(|p| {
                matches!(
                    p.change,
                    Change::Module(pbps_model::ModuleChange::DropModule {
                        id: ModuleId::Trigger { .. },
                        ..
                    })
                )
            })
            .map(|p| p.risks.contains(&RiskClass::Destructive))
            .collect();
        assert_eq!(drops.len(), 1, "{changes:?}");
        drops[0]
    };
    let on_t = with(tables(&[]), &[("t", "g", &body("t"))]);

    let mut renamed = tables(&[]);
    let t = renamed.tables.remove(&tn("t")).expect("t");
    renamed.tables.insert(tn("t2"), t);
    let renamed = with(renamed, &[("t2", "g", &body("t2"))]);
    let seeds = [("t2", "t"), ("t2.a", "t.a"), ("t2.b", "t.b")];
    assert!(!gated_drops(&on_t, &renamed, &seeds), "a renamed table");
    // The same name in another ASCII case is the same trigger.
    let mut shouting = renamed.clone();
    let module = shouting.modules.remove(&id("t2", "g")).expect("g");
    shouting.modules.insert(id("t2", "G"), module);
    assert!(!gated_drops(&on_t, &shouting, &seeds), "another case");

    // Negative: moved to another table.
    let moved = with(tables(&[]), &[("u", "g", &body("u"))]);
    assert!(gated_drops(&on_t, &moved, &[]), "moved to `u`");
    // Negative: dropped, with another trigger created beside it.
    let other = with(tables(&[]), &[("t", "h", &body("t"))]);
    assert!(gated_drops(&on_t, &other, &[]), "another name");
    // Negative: the table's name passes to a new table.
    let replaced = [("t", "t_new"), ("t.a", "t_new.a"), ("t.b", "t_new.b")];
    assert!(gated_drops(&on_t, &on_t, &replaced), "another table");
    // A view has no identity but its name.
    let on_view = |view: &str, trigger_on: &str| {
        with(
            tables(&[("v", view), ("w", "SELECT a FROM t")]),
            &[(
                trigger_on,
                "g",
                &format!("INSTEAD OF INSERT ON {trigger_on} BEGIN SELECT 1; END"),
            )],
        )
    };
    let base = on_view("SELECT a FROM t", "v");
    assert!(!gated_drops(&base, &on_view("SELECT b FROM t", "v"), &[]));
    assert!(gated_drops(&base, &on_view("SELECT a FROM t", "w"), &[]));
}

#[test]
fn dropping_a_column_a_kept_trigger_names_is_refused_naming_both() {
    let mut shorter = tables(&[]);
    shorter
        .tables
        .insert(tn("t"), table(&[("a", col("integer"))]));
    for (on, base, declared) in [
        ("t", "AFTER UPDATE OF b ON t BEGIN SELECT 1; END", None),
        (
            "t",
            "AFTER INSERT ON t WHEN new.b > 0 BEGIN SELECT 1; END",
            None,
        ),
        ("t", "AFTER INSERT ON t BEGIN SELECT new.b; END", None),
        // Another table's body, through the table it writes.
        (
            "log",
            "AFTER INSERT ON log BEGIN UPDATE t SET b = 1; END",
            None,
        ),
        // Edited, and still naming it.
        (
            "t",
            "AFTER INSERT ON t BEGIN SELECT new.b; END",
            Some("AFTER INSERT ON t BEGIN SELECT new.b, 2; END"),
        ),
    ] {
        let said = refused(
            &with(tables(&[]), &[(on, "g", base)]),
            &with(shorter.clone(), &[(on, "g", declared.unwrap_or(base))]),
            &[],
        );
        let trigger = format!("trigger `main.{on}.g`");
        assert!(
            said.contains(&trigger) && said.contains("drops the column `main.t.b`"),
            "{base}: {said}"
        );
    }
}

#[test]
fn dropping_a_table_or_view_a_kept_trigger_names_is_refused() {
    let writes = [(
        "log",
        "g",
        "AFTER INSERT ON log BEGIN INSERT INTO u VALUES (1, 2); END",
    )];
    let mut without = tables(&[]);
    without.tables.remove(&tn("u"));
    let said = refused(&with(tables(&[]), &writes), &with(without, &writes), &[]);
    assert!(
        said.contains("trigger `main.log.g`") && said.contains("drops the table `main.u`"),
        "{said}"
    );
    let reads = [("log", "g", "AFTER INSERT ON log BEGIN SELECT 1 FROM v; END")];
    let said = refused(
        &with(tables(&[("v", "SELECT a FROM t")]), &reads),
        &with(tables(&[]), &reads),
        &[],
    );
    assert!(said.contains("drops the view `main.v`"), "{said}");
}

#[test]
fn a_rename_whose_trigger_keeps_the_old_name_is_refused_naming_both() {
    let reads = [("t", "g", "AFTER INSERT ON t BEGIN SELECT new.b; END")];
    let mut renamed = tables(&[]);
    renamed.tables.insert(tn("t"), ac());
    let said = refused(
        &with(tables(&[]), &reads),
        &with(renamed, &reads),
        &[("t.c", "t.b")],
    );
    assert!(
        said.contains("trigger `main.t.g`") && said.contains("renames the column `main.t.b`"),
        "{said}"
    );
    // A table rename with the `ON` clause updated and the body not.
    let mut moved = tables(&[]);
    let t = moved.tables.remove(&tn("t")).expect("t");
    moved.tables.insert(tn("t2"), t);
    let said = refused(
        &with(
            tables(&[]),
            &[("t", "g", "AFTER INSERT ON t BEGIN UPDATE t SET a = 1; END")],
        ),
        &with(
            moved,
            &[(
                "t2",
                "g",
                "AFTER INSERT ON t2 BEGIN UPDATE t SET a = 1; END",
            )],
        ),
        &[("t2", "t"), ("t2.a", "t.a"), ("t2.b", "t.b")],
    );
    assert!(
        said.contains("trigger `main.t2.g`") && said.contains("renames the table `main.t`"),
        "{said}"
    );
}

/// Where something the trigger names or is on still holds the name, a scan
/// cannot tell which one the text means, and the differ lets it by: the
/// rehearsal compiles it. A trigger the plan edits away from the name, drops or
/// newly creates is none of this refusal's.
#[test]
fn a_name_something_the_trigger_reaches_still_holds_is_left_to_the_rehearsal() {
    let mut shorter = tables(&[("v", "SELECT a FROM t")]);
    shorter
        .tables
        .insert(tn("t"), table(&[("a", col("integer"))]));
    let full = tables(&[("v", "SELECT a FROM t")]);
    for (on, definition) in [
        // `u` is on and has its own `b`.
        ("u", "AFTER INSERT ON u BEGIN UPDATE t SET a = new.b; END"),
        // A view counts as having any name.
        ("log", "AFTER INSERT ON log BEGIN SELECT b FROM v, t; END"),
        // A string and a comment name nothing.
        ("t", "AFTER INSERT ON t BEGIN SELECT 'b'; END"),
        ("t", "AFTER INSERT ON t BEGIN SELECT 1 /* b */; END"),
        // A column of that name on a table the trigger never reaches.
        ("log", "AFTER INSERT ON log BEGIN SELECT 1 AS b; END"),
    ] {
        let base = with(full.clone(), &[(on, "g", definition)]);
        let declared = with(shorter.clone(), &[(on, "g", definition)]);
        let (bi, di) = (ids(&base, &[]), ids(&declared, &[]));
        diffed((&base, &bi), (&declared, &di)).unwrap_or_else(|e| panic!("{definition}: {e}"));
    }
    let names_b = [("t", "g", "AFTER INSERT ON t BEGIN SELECT new.b; END")];
    let base = with(full.clone(), &names_b);
    // Edited to stop naming it, dropped with it, and one that is new.
    for declared in [
        with(
            shorter.clone(),
            &[("t", "g", "AFTER INSERT ON t BEGIN SELECT new.a; END")],
        ),
        shorter.clone(),
        with(
            shorter,
            &[("t", "other", "AFTER INSERT ON t BEGIN SELECT new.b; END")],
        ),
    ] {
        let (bi, di) = (ids(&base, &[]), ids(&declared, &[]));
        diffed((&base, &bi), (&declared, &di)).unwrap_or_else(|e| panic!("{declared:?}: {e}"));
    }
}
