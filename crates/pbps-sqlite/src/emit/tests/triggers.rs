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

/// Runs the plan from `base` to `declared` on a database of `base` in which
/// `by_hand` has run, in one transaction as an apply does, and returns its
/// statements and the engine's refusal of the one it would not take; the
/// database is then as it was.
fn engine_refuses(base: &Schema, declared: &Schema, by_hand: &str) -> (Vec<String>, String) {
    let (base_ids, declared_ids) = (ids(base, &[]), ids(declared, &[]));
    let out = plan(
        (base, &base_ids),
        (declared, &declared_ids),
        &Sqlite::default(),
    )
    .expect("the differ lets it by");
    let mut db = made(base, &base_ids);
    db.connection().execute_batch(by_hand).expect("by hand");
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

/// The differ asks about one error at a time. A trigger that reads an object the
/// model does not hold is refused for that first, which names nothing the plan
/// removes, so a stale name after it is the engine's: it refuses the statement,
/// and nothing is applied broken and silent.
#[test]
fn a_stale_name_behind_what_the_model_lacks_is_left_for_the_engine_to_refuse() {
    let mut shorter = tables(&[]);
    shorter
        .tables
        .insert(tn("t"), table(&[("a", col("integer"))]));
    // `unmodelled` is in the database and in no declaration.
    let reads = [(
        "u",
        "g",
        "AFTER INSERT ON u BEGIN SELECT 1 FROM unmodelled; INSERT INTO log SELECT t.b FROM t; END",
    )];
    let (sql, said) = engine_refuses(
        &with(tables(&[]), &reads),
        &with(shorter, &reads),
        "CREATE TABLE unmodelled(x)",
    );
    assert!(!sql.iter().any(|s| s.contains("TRIGGER")), "{sql:#?}");
    assert!(
        said.contains("DROP COLUMN") && said.contains("no such column: t.b"),
        "{said}"
    );
}

/// The two stale names no statement is refused for: a table dropped after every
/// checked statement of its plan, and a column a trigger only writes. The engine
/// takes both, and the differ refuses them.
#[test]
fn a_dropped_table_or_a_written_column_the_engine_would_take_is_refused_by_the_differ() {
    let mut without = tables(&[("w", "SELECT a FROM t")]);
    without.tables.remove(&tn("u"));
    let mut shorter = tables(&[]);
    shorter
        .tables
        .insert(tn("t"), table(&[("a", col("integer"))]));
    for (base, declared, trigger, by_hand, said) in [
        (
            tables(&[("w", "SELECT a FROM t")]),
            without,
            (
                "log",
                "g",
                "AFTER INSERT ON log BEGIN SELECT 1 FROM u, w; END",
            ),
            "DROP TABLE u",
            "drops the table `main.u`",
        ),
        (
            tables(&[]),
            shorter,
            ("u", "g", "AFTER INSERT ON u BEGIN UPDATE t SET b = 1; END"),
            "ALTER TABLE t DROP COLUMN b",
            "drops the column `main.t.b`",
        ),
    ] {
        let triggers = [trigger];
        let (base, declared) = (with(base, &triggers), with(declared, &triggers));
        let mut db = made(&base, &ids(&base, &[]));
        db.connection()
            .execute_batch(by_hand)
            .expect("the engine takes it");
        let refusal = refused(&base, &declared, &[]);
        assert!(refusal.contains(said), "{said}: {refusal}");
    }
}

/// A double-quoted name that no longer resolves is a string to SQLite: the drop
/// applies, the trigger compiles and writes the name where it wrote the column,
/// and nothing after the plan reports it. The differ asks with such strings off
/// and refuses it, for a drop and for a rename.
#[test]
fn a_double_quoted_name_that_goes_is_refused_though_the_engine_reads_it_as_a_string() {
    let on_u = |body: &str| format!("AFTER INSERT ON u BEGIN INSERT INTO log {body}; END");
    let quoted = on_u("SELECT \"b\" FROM t");
    let kept = [("u", "g", quoted.as_str())];
    let base = with(tables(&[]), &kept);
    let mut db = made(&base, &ids(&base, &[]));
    db.connection()
        .execute_batch(
            "ALTER TABLE t DROP COLUMN b; INSERT INTO t VALUES (1); \
             INSERT INTO u VALUES (1, 'x')",
        )
        .expect("the engine takes it");
    let wrote = db
        .connection()
        .query("SELECT y FROM log", &[])
        .expect("the log");
    assert_eq!(wrote[0].text(0).expect("text"), "b");

    let mut dropped = tables(&[]);
    dropped
        .tables
        .insert(tn("t"), table(&[("a", col("integer"))]));
    let mut renamed = tables(&[]);
    renamed.tables.insert(tn("t"), ac());
    for (declared, seeds, said) in [
        (dropped.clone(), Vec::new(), "drops the column `main.t.b`"),
        (
            renamed,
            vec![("t.c", "t.b")],
            "renames the column `main.t.b`",
        ),
    ] {
        let refusal = refused(&base, &with(declared, &kept), &seeds);
        assert!(
            refusal.contains("trigger `main.u.g`") && refusal.contains(said),
            "{said}: {refusal}"
        );
    }
    // Negative: a string written as one, and a quoted name `u` still holds.
    for body in ["SELECT 'b' FROM t", "SELECT \"b\" FROM u"] {
        let definition = on_u(body);
        let kept = [("u", "g", definition.as_str())];
        applied(
            &with(tables(&[]), &kept),
            &with(dropped.clone(), &kept),
            &[],
        );
    }
}

/// The guard compiles the write the trigger's head names. A U+FEFF before the
/// event is white space to SQLite, and a word of the body is not the event.
#[test]
fn a_byte_order_mark_before_the_event_hides_no_trigger_from_the_guard() {
    for body in ["SELECT \"b\" FROM t", "INSERT INTO log SELECT \"b\" FROM t"] {
        let definition = format!("AFTER \u{feff}UPDATE ON u BEGIN {body}; END");
        let kept = [("u", "g", definition.as_str())];
        let mut dropped = tables(&[]);
        dropped
            .tables
            .insert(tn("t"), table(&[("a", col("integer"))]));
        let refusal = refused(&with(tables(&[]), &kept), &with(dropped, &kept), &[]);
        assert!(
            refusal.contains("trigger `main.u.g`")
                && refusal.contains("drops the column `main.t.b`"),
            "{body}: {refusal}"
        );
    }
}

/// A column named like a word of the syntax: a trigger left as it was and
/// reading it bare is refused, and one edited to stop reading it is made again
/// before the drop, for all the `END` it still writes.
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
    let said = refused(&booking(&["a", "end"], bare), &booking(&["a"], bare), &[]);
    assert!(
        said.contains("drops the column `main.booking.end`"),
        "{said}"
    );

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

/// A trigger the engine may rewrite for a rename, which the scan cannot rule
/// out, is made again as declared: this one reads `u.b`, which the rename of
/// `t.b` leaves alone, so it says afterwards what it said before.
#[test]
fn a_kept_trigger_a_rename_may_rewrite_is_made_again_as_declared() {
    // It names `t` and a `b`, which is `u`'s.
    let reads = [(
        "u",
        "g",
        "AFTER INSERT ON u BEGIN INSERT INTO log SELECT u.b FROM t, u; END",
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
    assert!(broken.is_empty(), "{broken:?}");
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
/// `old.`, so a column or table may be spelt like a word the trigger writes
/// anyway. The engine tells the two apart: such a name counts where it reads it
/// as the removed column, bare, quoted or after a `.` (DEC-3171.1).
#[test]
fn a_removed_name_that_trigger_syntax_writes_counts_where_the_engine_reads_it() {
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
    let plain = "AFTER UPDATE ON booking FOR EACH ROW BEGIN SELECT old.a, new.a; END";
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
    for (name, body) in [
        ("end", "SELECT 1 FROM booking WHERE end > 0"),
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
/// rehearsal judge it as any new one. A call, an alias or a type spelt like the
/// removed column is not that column (DEC-3093.6, DEC-3171.1).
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

/// A name the plan removes is not stale where the engine finds it elsewhere, or
/// where the text only spells it.
#[test]
fn a_kept_trigger_that_resolves_without_what_goes_is_accepted() {
    let mut shorter = tables(&[("v", "SELECT a FROM t")]);
    shorter
        .tables
        .insert(tn("t"), table(&[("a", col("integer"))]));
    let full = tables(&[("v", "SELECT a FROM t")]);
    for (on, definition) in [
        // `u` is on and has its own `b`.
        ("u", "AFTER INSERT ON u BEGIN UPDATE t SET a = new.b; END"),
        // Ambiguous before the plan and `u`'s after it.
        ("log", "AFTER INSERT ON log BEGIN SELECT b FROM u, t; END"),
        // A string and a comment name nothing.
        ("t", "AFTER INSERT ON t BEGIN SELECT 'b'; END"),
        ("t", "AFTER INSERT ON t BEGIN SELECT 1 /* b */; END"),
        // A result's own name.
        ("log", "AFTER INSERT ON log BEGIN SELECT 1 AS b; END"),
    ] {
        let base = with(full.clone(), &[(on, "g", definition)]);
        let declared = with(shorter.clone(), &[(on, "g", definition)]);
        let (bi, di) = (ids(&base, &[]), ids(&declared, &[]));
        diffed((&base, &bi), (&declared, &di)).unwrap_or_else(|e| panic!("{definition}: {e}"));
    }
}

/// The tables the issue's measurements remove from: `t` has a column spelt like
/// each word a case reads, and `u(a, t)`, `log(y)`, `gone(x)` and `length(x)`
/// stand beside it.
fn spelt() -> Schema {
    let of = |names: &[&str]| {
        let columns: Vec<(&str, Column)> = names.iter().map(|c| (*c, col("integer"))).collect();
        table(&columns)
    };
    let words = [
        "a", "b", "update", "abort", "replace", "length", "end", "row",
    ];
    schema(
        &[
            ("t", of(&words)),
            ("u", of(&["a", "t"])),
            ("log", of(&["y"])),
            ("gone", of(&["x"])),
            ("length", of(&["x"])),
        ],
        &[],
    )
}

/// `schema` without the table `gone`, or without the column `gone` names as
/// `table.column`.
fn without(mut schema: Schema, gone: &str) -> Schema {
    if let Some((of, column)) = gone.split_once('.') {
        let held = &mut schema.tables.get_mut(&tn(of)).expect("the table").columns;
        let had = held.len();
        held.retain(|name, _| name.raw() != column);
        assert_eq!(held.len() + 1, had, "{gone}");
    } else {
        schema.tables.remove(&tn(gone)).expect("the table");
    }
    schema
}

fn after_insert(on: &str, body: &str) -> String {
    format!("AFTER INSERT ON {on} BEGIN {body}; END")
}

#[test]
fn a_kept_trigger_naming_what_the_result_lacks_is_refused_naming_both() {
    for (gone, body, said) in [
        (
            "t.b",
            "INSERT INTO log SELECT b FROM t",
            "drops the column `main.t.b`",
        ),
        (
            "gone",
            "INSERT INTO gone VALUES (1)",
            "drops the table `main.gone`",
        ),
        // A table it reaches has a column of the dropped table's name (#3170).
        (
            "gone",
            "INSERT INTO gone SELECT t FROM u",
            "drops the table `main.gone`",
        ),
        ("t", "INSERT INTO t SELECT 1", "drops the table `main.t`"),
        // Left to itself SQLite reads `"b"` as a string once `t.b` goes (#3166).
        (
            "t.b",
            "INSERT INTO log SELECT \"b\" FROM t",
            "drops the column `main.t.b`",
        ),
    ] {
        let definition = after_insert("u", body);
        let kept = [("u", "g", definition.as_str())];
        let refusal = refused(
            &with(spelt(), &kept),
            &with(without(spelt(), gone), &kept),
            &[],
        );
        let name = gone.rsplit('.').next().expect("a name");
        assert!(
            refusal.contains(&format!("the trigger `main.u.g` would still name `{name}`"))
                && refusal.contains(said),
            "{body}: {refusal}"
        );
    }
}

/// Each of these spells a name the plan removes and does not mean it. The drop
/// applies, and the trigger left standing or made again still writes its row.
#[test]
fn a_drop_beside_a_kept_trigger_that_only_spells_the_name_applies() {
    const ONE: &str = "INSERT INTO u VALUES (1, 2)";
    // A row of `t` first, for a body that reads it.
    const WITH_T: &str = "INSERT INTO t(a) VALUES (1); INSERT INTO u VALUES (1, 2)";
    let fires = |gone: &str, on: &str, definition: &str, fire: &str| {
        let kept = [(on, "g", definition)];
        let mut out = applied(
            &with(spelt(), &kept),
            &with(without(spelt(), gone), &kept),
            &[],
        );
        out.db
            .connection()
            .execute_batch(fire)
            .unwrap_or_else(|e| panic!("{definition}: {e}"));
        assert_eq!(count(&mut out.db, "log"), 1, "{definition}");
    };
    for (gone, body, fire) in [
        // A qualifier, and an alias after `AS`.
        ("t.b", "INSERT INTO log SELECT b.a FROM u AS b", ONE),
        ("t.b", "INSERT INTO log SELECT a AS b FROM t", WITH_T),
        // Words of the syntax.
        (
            "t.abort",
            "SELECT RAISE(ABORT, 'no') WHERE new.a < 0; INSERT INTO log VALUES (new.a)",
            ONE,
        ),
        (
            "t.replace",
            "INSERT OR REPLACE INTO log VALUES (new.a)",
            ONE,
        ),
        // An alias without `AS`, and one with a comment before it.
        ("t.b", "INSERT INTO log SELECT b.a FROM u b", ONE),
        (
            "t.b",
            "INSERT INTO log SELECT a AS /* c */ b FROM t",
            WITH_T,
        ),
        // A call that shares a dropped table's name, and a dropped column's.
        ("length", "INSERT INTO log VALUES (length('x'))", ONE),
        (
            "t.length",
            "INSERT INTO log SELECT length('x') FROM t",
            WITH_T,
        ),
        // `u`'s column, not the dropped table of its name.
        ("t", "INSERT INTO log SELECT t FROM u", ONE),
    ] {
        fires(gone, "u", &after_insert("u", body), fire);
    }
    // The trigger's own `AFTER UPDATE ON`, beside a dropped column `"update"`.
    fires(
        "t.update",
        "t",
        "AFTER UPDATE ON t BEGIN INSERT INTO log VALUES (new.a); END",
        "INSERT INTO t(a) VALUES (1); UPDATE t SET a = 2",
    );
}

#[test]
fn a_column_read_bare_and_dropped_is_refused_whatever_word_it_spells() {
    for column in ["abort", "replace", "end", "row"] {
        let definition = after_insert("u", &format!("SELECT {column} FROM t"));
        let kept = [("u", "g", definition.as_str())];
        let gone = format!("t.{column}");
        let refusal = refused(
            &with(spelt(), &kept),
            &with(without(spelt(), &gone), &kept),
            &[],
        );
        assert!(
            refusal.contains(&format!("drops the column `main.t.{column}`")),
            "{column}: {refusal}"
        );
    }
}

/// An object the model does not hold is absent from the databases asked, and
/// the engine's refusal for it names nothing the plan removes.
#[test]
fn a_trigger_reading_what_the_model_does_not_hold_is_not_refused_by_the_differ() {
    let definition = after_insert("u", "SELECT b FROM unmodelled");
    let kept = [("u", "g", definition.as_str())];
    let base = with(spelt(), &kept);
    let declared = with(without(spelt(), "t.b"), &kept);
    let (bi, di) = (ids(&base, &[]), ids(&declared, &[]));
    diffed((&base, &bi), (&declared, &di)).expect("the rehearsal's to judge");
}

/// A write the plan breaks in words that name nothing it removes, here an
/// insert left with a value too many, is the rehearsal's to refuse.
#[test]
fn a_refusal_that_names_nothing_removed_is_not_the_differs() {
    let definition = after_insert("u", "INSERT INTO t VALUES (1, 'x')");
    let kept = [("u", "g", definition.as_str())];
    let base = with(tables(&[]), &kept);
    let mut shorter = tables(&[]);
    shorter
        .tables
        .insert(tn("t"), table(&[("a", col("integer"))]));
    let declared = with(shorter, &kept);
    let (bi, di) = (ids(&base, &[]), ids(&declared, &[]));
    diffed((&base, &bi), (&declared, &di)).expect("the rehearsal's to judge");
    // The write does break: the engine says so, naming no column.
    let mut db = made(&declared, &di);
    let said = db
        .connection()
        .execute_batch("INSERT INTO u VALUES (1, 'x')")
        .expect_err("a value too many");
    assert!(
        said.to_string()
            .contains("table t has 1 columns but 2 values were supplied"),
        "{said}"
    );
}

/// A trigger the plan edits away from the name, drops, moves or newly creates
/// is none of this refusal's.
#[test]
fn only_a_kept_trigger_is_asked_about_what_a_plan_removes() {
    let stale = "AFTER INSERT ON log BEGIN SELECT b FROM t; END";
    let base = with(spelt(), &[("log", "g", stale)]);
    let shorter = without(spelt(), "t.b");
    // Negative: kept, it is refused.
    refused(&base, &with(shorter.clone(), &[("log", "g", stale)]), &[]);
    for (what, declared) in [
        (
            "edited away from the name",
            with(
                shorter.clone(),
                &[("log", "g", "AFTER INSERT ON log BEGIN SELECT a FROM t; END")],
            ),
        ),
        ("dropped with it", shorter.clone()),
        (
            "moved",
            with(
                shorter.clone(),
                &[("u", "g", "AFTER INSERT ON u BEGIN SELECT b FROM t; END")],
            ),
        ),
        ("newly created", with(shorter, &[("log", "other", stale)])),
    ] {
        let (bi, di) = (ids(&base, &[]), ids(&declared, &[]));
        diffed((&base, &bi), (&declared, &di)).unwrap_or_else(|e| panic!("{what}: {e}"));
    }
}

/// What failed before the plan, in the same words, is not the plan's: a string
/// written in double quotes, in a body or in a view, and a trigger broken
/// already.
#[test]
fn a_refusal_the_trigger_had_before_the_plan_is_not_the_plans() {
    let with_view = |mut s: Schema| {
        let views = [("v", "SELECT \"b\" AS x FROM log")];
        s.modules.extend(schema(&[], &views).modules);
        s
    };
    let shorter = without(spelt(), "t.b");
    for (on, definition) in [
        (
            "u",
            "AFTER INSERT ON u BEGIN INSERT INTO log VALUES (\"b\"); END",
        ),
        ("log", "AFTER INSERT ON log BEGIN SELECT x FROM v; END"),
        // `u` never had a `b`: broken already, for a compile, and for the
        // schema check alone.
        ("u", "AFTER INSERT ON u BEGIN SELECT u.b FROM u; END"),
        (
            "u",
            "AFTER INSERT ON u BEGIN SELECT a FROM u ORDER BY b; END",
        ),
    ] {
        let kept = [(on, "g", definition)];
        let base = with(with_view(spelt()), &kept);
        let declared = with(with_view(shorter.clone()), &kept);
        let (bi, di) = (ids(&base, &[]), ids(&declared, &[]));
        diffed((&base, &bi), (&declared, &di)).unwrap_or_else(|e| panic!("{definition}: {e}"));
    }
    // The base is asked with the base's own text, on the table's old name.
    let before = "AFTER INSERT ON t BEGIN INSERT INTO log VALUES (\"b\"); END";
    let after = "AFTER INSERT ON t2 BEGIN INSERT INTO log VALUES (\"b\"); END";
    let base = with(spelt(), &[("t", "g", before)]);
    let mut declared = without(spelt(), "t.b");
    let t = declared.tables.remove(&tn("t")).expect("t");
    declared.tables.insert(tn("t2"), t);
    let declared = with(declared, &[("t2", "g", after)]);
    let (bi, di) = (ids(&base, &[]), ids(&declared, &[("t2", "t")]));
    diffed((&base, &bi), (&declared, &di)).expect("the same string before and after");
    // Negative: the stale reference itself, kept, and brought in by an edit.
    let stale = "AFTER INSERT ON log BEGIN SELECT b FROM t; END";
    for before in [stale, "AFTER INSERT ON log BEGIN SELECT 1; END"] {
        refused(
            &with(spelt(), &[("log", "g", before)]),
            &with(shorter.clone(), &[("log", "g", stale)]),
            &[],
        );
    }
}

/// SQLite takes an `UPDATE OF` column its target does not have and never fires
/// the trigger for it, so no compile says it went: of a table, or of a view
/// that takes its columns from one.
#[test]
fn an_update_of_column_the_target_loses_is_refused_though_the_engine_says_nothing() {
    let star = [("v", "SELECT * FROM t")];
    let mut shorter = tables(&star);
    shorter
        .tables
        .insert(tn("t"), table(&[("a", col("integer"))]));
    for (on, definition, lost) in [
        ("t", "AFTER UPDATE OF b ON t BEGIN SELECT 1; END", true),
        ("v", "INSTEAD OF UPDATE OF b ON v BEGIN SELECT 1; END", true),
        // Negative: a column that stays, the rowid's name, and a name the
        // target never had, which is validation's to refuse.
        ("t", "AFTER UPDATE OF a ON t BEGIN SELECT 1; END", false),
        (
            "v",
            "INSTEAD OF UPDATE OF a ON v BEGIN SELECT 1; END",
            false,
        ),
        ("t", "AFTER UPDATE OF rowid ON t BEGIN SELECT 1; END", false),
        ("log", "AFTER UPDATE OF b ON log BEGIN SELECT 1; END", false),
    ] {
        let kept = [(on, "g", definition)];
        let base = with(tables(&star), &kept);
        let declared = with(shorter.clone(), &kept);
        let (bi, di) = (ids(&base, &[]), ids(&declared, &[]));
        match diffed((&base, &bi), (&declared, &di)) {
            Err(said) => assert!(
                lost && said.contains("drops the column `main.t.b`"),
                "{definition}: {said}"
            ),
            Ok(_) => assert!(!lost, "{definition}"),
        }
    }
}

/// A trigger `UPDATE OF` the rowid fires only for an update that sets it, and
/// no column a table lists is the rowid: so it is asked with an update of its
/// own list, and a stale name in its body is read under each of the rowid's
/// three names.
#[test]
fn a_trigger_of_the_rowid_is_asked_with_an_update_that_fires_it() {
    let mut dropped = tables(&[]);
    dropped
        .tables
        .insert(tn("t"), table(&[("a", col("integer"))]));
    for name in ["rowid", "oid", "_rowid_"] {
        let on_t =
            |body: &str| format!("AFTER UPDATE OF {name} ON t BEGIN INSERT INTO log {body}; END");
        let quoted = on_t("SELECT \"b\" FROM t");
        let kept = [("t", "g", quoted.as_str())];
        let refusal = refused(
            &with(tables(&[]), &kept),
            &with(dropped.clone(), &kept),
            &[],
        );
        assert!(
            refusal.contains("trigger `main.t.g`")
                && refusal.contains("drops the column `main.t.b`"),
            "{name}: {refusal}"
        );
        // Negative: the same body with a string written as one applies.
        let string = on_t("SELECT 'b' FROM t");
        let kept = [("t", "g", string.as_str())];
        applied(
            &with(tables(&[]), &kept),
            &with(dropped.clone(), &kept),
            &[],
        );
    }
}

/// The databases asked hold what a name resolves against and nothing a write
/// compiles beside the triggers. Each body's stale name is a quoted one, which
/// only the compile with strings off reads, so whatever failed first in that
/// compile would hide it.
#[test]
fn a_default_a_check_or_a_foreign_key_neither_hides_nor_fakes_a_stale_name() {
    let heavy = |t: &[&str], change: &dyn Fn(&mut Table)| {
        let columns: Vec<(&str, Column)> = t.iter().map(|c| (*c, col("integer"))).collect();
        let mut held = tables(&[]);
        held.tables.insert(tn("t"), table(&columns));
        let mut u = table(&[("a", col("integer")), ("d", col("integer"))]);
        change(&mut u);
        held.tables.insert(tn("u"), u);
        held
    };
    let judged = |change: &dyn Fn(&mut Table), body: &str| {
        let definition = after_insert("u", body);
        let kept = [("u", "g", definition.as_str())];
        let base = with(heavy(&["a", "b"], change), &kept);
        let declared = with(heavy(&["a"], change), &kept);
        let (bi, di) = (ids(&base, &[]), ids(&declared, &[]));
        diffed((&base, &bi), (&declared, &di))
    };
    let quoted = "INSERT INTO log SELECT \"b\" FROM t";
    let default = |u: &mut Table| {
        u.columns.get_mut("d").expect("d").value_source =
            pbps_model::ValueSource::Default("nofunc()".to_owned());
    };
    let check = |u: &mut Table| {
        u.checks.insert(
            pbps_model::ObjectLocalName::new("c"),
            pbps_model::CheckConstraint {
                expression: "nofunc(a)".to_owned(),
            },
        );
    };
    // `log.y` is no key, so a write to `u` fails to compile with the key on.
    let foreign_key = |to: &'static str| {
        move |u: &mut Table| {
            u.foreign_keys.insert(
                pbps_model::ObjectLocalName::new("f"),
                pbps_model::ForeignKey {
                    columns: vec!["d".into()],
                    references_table: tn(to),
                    references_columns: vec!["y".into()],
                    on_delete: pbps_model::ReferentialAction::NoAction,
                    on_update: pbps_model::ReferentialAction::NoAction,
                },
            );
        }
    };
    // The keys and indexes stay: without them these bodies fail first.
    let primary = |u: &mut Table| {
        u.columns.get_mut("a").expect("a").nullable = false;
        u.primary_key = Some(pbps_model::PrimaryKey {
            name: None,
            columns: vec!["a".into()],
            storage_parameters: Default::default(),
            filegroup: None,
        });
    };
    let index = |unique: bool| {
        move |u: &mut Table| {
            u.indexes.insert(
                pbps_model::ObjectLocalName::new("i"),
                super::golden::index(&["d"], unique, None),
            );
        }
    };
    let mismatched = foreign_key("log");
    let unique = index(true);
    let plain = index(false);
    type Alteration<'a> = &'a dyn Fn(&mut Table);
    let cases: [(Alteration<'_>, String); 6] = [
        (&default, quoted.to_owned()),
        (&check, quoted.to_owned()),
        (&mismatched, quoted.to_owned()),
        (
            &primary,
            format!("INSERT INTO u(a) VALUES (1) ON CONFLICT(a) DO NOTHING; {quoted}"),
        ),
        (
            &unique,
            format!("INSERT INTO u(d) VALUES (1) ON CONFLICT(d) DO NOTHING; {quoted}"),
        ),
        (
            &plain,
            format!("SELECT a FROM u INDEXED BY i WHERE d = 1; {quoted}"),
        ),
    ];
    for (change, body) in cases {
        let said = judged(change, &body).expect_err(&body);
        assert!(
            said.contains("drops the column `main.t.b`"),
            "{body}: {said}"
        );
    }
    // Negative: a foreign key left pointing at a table the plan drops fails a
    // write in the words of a removed table. No trigger of this one names it.
    let dangling = foreign_key("gone");
    let kept = [("u", "g", "AFTER INSERT ON u BEGIN SELECT 1; END")];
    let mut base = heavy(&["a"], &dangling);
    base.tables
        .insert(tn("gone"), table(&[("y", col("integer"))]));
    let (base, declared) = (with(base, &kept), with(heavy(&["a"], &dangling), &kept));
    let (bi, di) = (ids(&base, &[]), ids(&declared, &[]));
    if let Err(said) = diffed((&base, &bi), (&declared, &di)) {
        assert!(!said.contains("would still name"), "{said}");
    }
}

/// One case for each form the engine's refusal takes (see `stale`).
#[test]
fn every_way_the_engine_names_what_is_gone_is_read() {
    let views = [("v", "SELECT a FROM t"), ("w", "SELECT a FROM t")];
    let full = tables(&views);
    let mut shorter = tables(&views);
    shorter
        .tables
        .insert(tn("t"), table(&[("a", col("integer"))]));
    let mut without_u = tables(&views);
    without_u.tables.remove(&tn("u"));
    let without_v = tables(&[("w", "SELECT a FROM t")]);
    let mut column_renamed = tables(&views);
    column_renamed.tables.insert(tn("t"), ac());
    let mut table_renamed = tables(&views);
    let t = table_renamed.tables.remove(&tn("t")).expect("t");
    table_renamed.tables.insert(tn("t2"), t);

    let column = "drops the column `main.t.b`";
    let table_gone = "drops the table `main.u`";
    for (on, body, declared, seeds, said) in [
        ("log", "SELECT b FROM t", &shorter, &[][..], column),
        ("log", "SELECT x.b FROM t AS x", &shorter, &[], column),
        ("log", "SELECT t.b FROM t", &shorter, &[], column),
        ("t", "SELECT new.b", &shorter, &[], column),
        ("log", "SELECT \"b\" FROM t", &shorter, &[], column),
        (
            "log",
            "INSERT INTO t(b) VALUES ('x')",
            &shorter,
            &[],
            column,
        ),
        ("log", "UPDATE t SET b = 'x'", &shorter, &[], column),
        (
            "log",
            "SELECT 1 FROM t JOIN u USING (b)",
            &shorter,
            &[],
            column,
        ),
        // A view beside it holds no `b` and does not stand in for it.
        ("log", "SELECT b FROM v, t", &shorter, &[], column),
        ("log", "SELECT 1 FROM u", &without_u, &[], table_gone),
        ("log", "SELECT u.* FROM u", &without_u, &[], table_gone),
        // The trigger's own table.
        ("u", "SELECT 1", &without_u, &[], table_gone),
        (
            "log",
            "SELECT 1 FROM v, w",
            &without_v,
            &[],
            "drops the view `main.v`",
        ),
        (
            "log",
            "SELECT t.b FROM t",
            &column_renamed,
            &[("t.c", "t.b")],
            "renames the column `main.t.b`",
        ),
        (
            "log",
            "UPDATE t SET a = 1",
            &table_renamed,
            &[("t2", "t")],
            "renames the table `main.t`",
        ),
    ] {
        let definition = after_insert(on, body);
        let kept = [(on, "g", definition.as_str())];
        let refusal = refused(
            &with(full.clone(), &kept),
            &with(declared.clone(), &kept),
            seeds,
        );
        assert!(
            refusal.contains(&format!("trigger `main.{on}.g`")) && refusal.contains(said),
            "{body}: {refusal}"
        );
    }
    // An edit that follows a rename and misses a qualifier: the old table is
    // named as a column's.
    let refusal = refused(
        &with(
            full,
            &[(
                "log",
                "g",
                "AFTER INSERT ON log BEGIN UPDATE t SET a = t.a; END",
            )],
        ),
        &with(
            table_renamed,
            &[(
                "log",
                "g",
                "AFTER INSERT ON log BEGIN UPDATE t2 SET a = t.a; END",
            )],
        ),
        &[("t2", "t")],
    );
    assert!(refusal.contains("renames the table `main.t`"), "{refusal}");
}

/// SQLite ignores the `ORDER BY` of a `SELECT` in a trigger when it compiles a
/// write, and reads it before every later rename, which a name that is gone
/// then fails.
#[test]
fn a_name_read_only_in_an_order_by_is_refused_by_the_schema_check() {
    let definition = "AFTER INSERT ON log BEGIN SELECT a FROM t ORDER BY b; END";
    let kept = [("log", "g", definition)];
    let base = with(tables(&[]), &kept);
    let mut shorter = tables(&[]);
    shorter
        .tables
        .insert(tn("t"), table(&[("a", col("integer"))]));
    let mut renamed = tables(&[]);
    renamed.tables.insert(tn("t"), ac());
    for (declared, seeds, said) in [
        (shorter.clone(), Vec::new(), "drops the column `main.t.b`"),
        (
            renamed,
            vec![("t.c", "t.b")],
            "renames the column `main.t.b`",
        ),
    ] {
        let refusal = refused(&base, &with(declared, &kept), &seeds);
        assert!(refusal.contains(said), "{said}: {refusal}");
    }
    // Negative: ordered by what stays.
    let kept = [(
        "log",
        "g",
        "AFTER INSERT ON log BEGIN SELECT a FROM t ORDER BY a; END",
    )];
    applied(&with(tables(&[]), &kept), &with(shorter, &kept), &[]);
}

/// A string written in double quotes stops the compile with strings off before
/// it reaches a bare name that is gone, and a view the result cannot resolve
/// stops the schema check: the compile as written still reads the name.
#[test]
fn a_bare_stale_name_is_found_behind_a_quoted_string_beside_a_broken_view() {
    let mut base = spelt();
    base.modules
        .extend(schema(&[], &[("v", "SELECT zz FROM t")]).modules);
    let declared = without(base.clone(), "t.b");
    let definition = after_insert("u", "INSERT INTO log VALUES (\"open\"); SELECT b FROM t");
    let kept = [("u", "g", definition.as_str())];
    let refusal = refused(&with(base, &kept), &with(declared, &kept), &[]);
    assert!(refusal.contains("drops the column `main.t.b`"), "{refusal}");
}

/// A view the plan leaves broken breaks the trigger that reads it.
#[test]
fn a_kept_trigger_reading_a_view_the_plan_breaks_is_refused() {
    let reads = [("log", "g", "AFTER INSERT ON log BEGIN SELECT * FROM v; END")];
    let judged = |view: &str| {
        let views = [("v", view)];
        let base = with(tables(&views), &reads);
        let mut declared = tables(&views);
        declared
            .tables
            .insert(tn("t"), table(&[("a", col("integer"))]));
        let declared = with(declared, &reads);
        let (bi, di) = (ids(&base, &[]), ids(&declared, &[]));
        diffed((&base, &bi), (&declared, &di))
    };
    let said = judged("SELECT b FROM t").expect_err("broken by the plan");
    assert!(said.contains("drops the column `main.t.b`"), "{said}");
    // Negative: broken before the plan, in the same words.
    judged("SELECT zz FROM t").expect("not the plan's");
}

/// What one error at a time cannot say, and the other limits DEC-3171.1
/// records, held here so that a change in one shows.
#[test]
fn what_one_answer_cannot_say_stays_as_recorded() {
    let shorter = without(spelt(), "t.b");
    for body in [
        // The first error is not about the plan, and hides the second.
        "SELECT * FROM unmodelled; SELECT b FROM t",
        // A string written `"open"` stops the compile with strings off, before
        // the plan and after it.
        "INSERT INTO log VALUES (\"open\"); INSERT INTO log SELECT \"b\" FROM t",
    ] {
        let definition = after_insert("u", body);
        let kept = [("u", "g", definition.as_str())];
        let base = with(spelt(), &kept);
        let declared = with(shorter.clone(), &kept);
        let (bi, di) = (ids(&base, &[]), ids(&declared, &[]));
        diffed((&base, &bi), (&declared, &di)).unwrap_or_else(|e| panic!("{body}: {e}"));
    }
    // A plan that brings in a string spelt like a column it removes.
    refused(
        &with(
            spelt(),
            &[("log", "g", "AFTER INSERT ON log BEGIN SELECT 1; END")],
        ),
        &with(
            shorter,
            &[("log", "g", "AFTER INSERT ON log BEGIN SELECT \"b\"; END")],
        ),
        &[],
    );
    // A bare name two removed columns hold is laid to the plan's first, here
    // `t`'s although the trigger reads `u`'s.
    let definition = after_insert("log", "SELECT a FROM u");
    let kept = [("log", "g", definition.as_str())];
    let refusal = refused(
        &with(spelt(), &kept),
        &with(without(without(spelt(), "t.a"), "u.a"), &kept),
        &[],
    );
    assert!(refusal.contains("drops the column `main.t.a`"), "{refusal}");
}
