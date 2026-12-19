//! The differ's rebuild, planned from a database's own model and run on it
//! (#2950 item 8): for each change no statement does, one rebuild that leaves
//! the table as declared with its rows.

use super::*;
use pbps_model::{
    ColumnName, Index, IndexColumn, IndexKey, PrimaryKey, RebuildFacts, TableChange,
    UniqueConstraint, ValueSource,
};

type Edit = fn(&mut Schema);

struct Outcome {
    plan: Vec<PlannedChange>,
    sql: Vec<String>,
    /// Per rebuild, whether its precheck asks the engine's schema test first.
    asked: Vec<bool>,
    db: Fresh,
    declared: Schema,
}

impl Outcome {
    fn rebuilt(&self) -> Vec<String> {
        self.plan
            .iter()
            .filter_map(|p| {
                if let Change::Table(TableChange::RebuildTable { name, .. }) = &p.change {
                    Some(name.name.clone())
                } else {
                    None
                }
            })
            .collect()
    }

    fn assert_declared(&mut self) {
        let now = crate::catalog::introspect(self.db.connection()).expect("reads");
        assert_eq!(now.schema.tables, self.declared.tables);
    }

    fn rows(&mut self, sql: &str) -> Vec<Vec<String>> {
        rows(self.db.connection(), sql, &[])
    }
}

/// Plans what `edit` makes of the model of the database `ddl` builds, with the
/// facts the plan session reads, and runs the plan there.
fn applied(ddl: &str, seeds: &[(&str, &str)], edit: impl FnOnce(&mut Schema)) -> Outcome {
    let mut db = built(ddl);
    let c = db.connection();
    let base = crate::catalog::introspect(c).expect("reads").schema;
    let mut declared = base.clone();
    edit(&mut declared);
    let base_ids = ids(&base, &[]);
    let declared_ids = ids(&declared, seeds);
    let mut hints = Hints::default();
    c.execute_batch("BEGIN").expect("opens");
    for name in base.tables.keys() {
        let facts = crate::rebuild::baseline(c, &name.name, &name.name)
            .expect("reads")
            .expect("there");
        hints.rebuilds.insert(
            base_ids.table_uid(name).expect("recorded").clone(),
            RebuildFacts {
                text: None,
                layout: facts.layout,
                statistics: facts.statistics,
                age: facts.age,
                restated: facts.restated,
            },
        );
    }
    c.execute_batch("ROLLBACK").expect("closes");
    let (plan, statements) = plan_with(
        (&base, &base_ids),
        (&declared, &declared_ids),
        &Sqlite::default(),
        &hints,
    )
    .expect("plans");
    run(c, &statements).expect("runs");
    let sql = statements.iter().map(|s| s.sql.clone()).collect();
    let asked = statements
        .iter()
        .filter_map(|s| s.rebuild.as_ref().map(|check| check.schema_test.is_some()))
        .collect();
    Outcome {
        plan,
        sql,
        asked,
        db,
        declared,
    }
}

fn t(schema: &mut Schema) -> &mut Table {
    schema.tables.get_mut(&tn("t")).expect("t")
}

fn column<'a>(schema: &'a mut Schema, name: &str) -> &'a mut Column {
    t(schema)
        .columns
        .get_mut(&ColumnName::from(name))
        .expect("the column")
}

const PLAIN: &str = "CREATE TABLE t(id integer PRIMARY KEY, a integer DEFAULT 1, b text);
    INSERT INTO t VALUES (7, 2, 'x'), (9, NULL, 'y')";

fn kept() -> Vec<Vec<String>> {
    vec![
        vec!["7".into(), "2".into(), "x".into()],
        vec!["9".into(), String::new(), "y".into()],
    ]
}

const KEPT: &str = "SELECT id, ifnull(a, ''), b FROM t ORDER BY id";

#[test]
fn a_retype_or_a_default_edit_rebuilds_the_table_and_keeps_its_rows() {
    let edits: [(&str, Edit); 3] = [
        ("a retype", |s| column(s, "a").ty = ty("text")),
        ("a default set", |s| {
            column(s, "b").value_source = ValueSource::Default("'z'".into());
        }),
        ("a default dropped", |s| {
            column(s, "a").value_source = ValueSource::None;
        }),
    ];
    for (what, edit) in edits {
        let mut out = applied(PLAIN, &[], edit);
        assert_eq!(out.rebuilt(), ["t"], "{what}");
        out.assert_declared();
        assert_eq!(out.rows(KEPT), kept(), "{what}");
    }
}

#[test]
fn a_constraint_is_added_and_dropped_by_a_rebuild() {
    const HELD: &str = "CREATE TABLE p(id integer PRIMARY KEY);
        CREATE TABLE t(id integer NOT NULL, a integer, b text, \
          CONSTRAINT uq_a UNIQUE (a), CONSTRAINT ck_a CHECK (a > 0));
        INSERT INTO p VALUES (2);
        INSERT INTO t VALUES (7, 2, 'x'), (9, NULL, 'y')";
    let edits: [(&str, Edit); 4] = [
        ("a primary key set", |s| {
            t(s).primary_key = Some(PrimaryKey {
                name: Some("pk_t".into()),
                columns: vec!["id".into()],
                storage_parameters: Default::default(),
                filegroup: None,
            });
        }),
        ("a unique constraint added", |s| {
            t(s).unique.insert(
                "uq_b".into(),
                UniqueConstraint {
                    columns: vec!["b".into()],
                    storage_parameters: Default::default(),
                    filegroup: None,
                },
            );
        }),
        ("a unique constraint dropped", |s| {
            t(s).unique.clear();
        }),
        ("a foreign key added", |s| {
            t(s).foreign_keys.insert(
                "fk_a".into(),
                pbps_model::ForeignKey {
                    columns: vec!["a".into()],
                    references_table: tn("p"),
                    references_columns: vec!["id".into()],
                    on_delete: Default::default(),
                    on_update: Default::default(),
                },
            );
        }),
    ];
    for (what, edit) in edits {
        let mut out = applied(HELD, &[], edit);
        assert_eq!(out.rebuilt(), ["t"], "{what}");
        out.assert_declared();
        assert_eq!(
            out.rows("SELECT id, ifnull(a, ''), b FROM t ORDER BY id"),
            kept(),
            "{what}"
        );
    }
}

/// A declaration cannot hold the name the reader makes for an unnamed
/// constraint, so the constraint can only be dropped or replaced, and either
/// takes a rebuild.
#[test]
fn an_unnamed_constraint_is_dropped_by_a_rebuild() {
    let mut out = applied(
        "CREATE TABLE p(id integer PRIMARY KEY);
         CREATE TABLE t(a integer REFERENCES p(id), b text CHECK (b <> ''));
         INSERT INTO t VALUES (NULL, 'x')",
        &[],
        |s| {
            t(s).checks.clear();
            t(s).foreign_keys.clear();
        },
    );
    assert_eq!(out.rebuilt(), ["t"]);
    out.assert_declared();
    assert_eq!(out.rows("SELECT ifnull(a, ''), b FROM t"), [["", "x"]]);
}

/// Several changes of one table are one rebuild, which writes them all.
#[test]
fn the_changes_of_one_table_are_one_rebuild() {
    let mut out = applied(
        "CREATE TABLE t(id integer PRIMARY KEY, a integer, b text);
         CREATE INDEX i_old ON t(b);
         INSERT INTO t VALUES (7, 2, 'x')",
        &[],
        |s| {
            let table = t(s);
            table.indexes.clear();
            table.checks.insert(
                "ck".into(),
                pbps_model::CheckConstraint {
                    expression: "a IS NULL OR b <> ''".into(),
                },
            );
            table.indexes.insert(
                "i_new".into(),
                Index {
                    columns: vec![IndexColumn {
                        key: IndexKey::Column("a".into()),
                        descending: false,
                        opclass: None,
                        collation: None,
                        opclass_parameters: Default::default(),
                    }],
                    include: Vec::new(),
                    unique: false,
                    filter: None,
                    method: Default::default(),
                    storage_parameters: Default::default(),
                    filegroup: None,
                },
            );
            column(s, "a").ty = ty("text");
        },
    );
    assert_eq!(out.rebuilt(), ["t"]);
    out.assert_declared();
    assert_eq!(out.rows("SELECT id, a, b FROM t"), [["7", "2", "x"]]);
}

/// A declaration that leaves the key unnamed asks for no change of its name, so
/// the rebuild writes the name the database holds.
#[test]
fn a_rebuild_keeps_the_name_of_a_key_declared_without_one() {
    let mut out = applied(
        "CREATE TABLE t(a text NOT NULL, b integer, CONSTRAINT pk_t PRIMARY KEY (a))",
        &[],
        |s| {
            t(s).primary_key.as_mut().expect("held").name = None;
            column(s, "b").ty = ty("text");
        },
    );
    assert_eq!(out.rebuilt(), ["t"]);
    t(&mut out.declared)
        .primary_key
        .as_mut()
        .expect("held")
        .name = Some("pk_t".into());
    out.assert_declared();
}

/// A column is the rowid by its type and its key together, so a retype, a change
/// of spelling or a change of the key alone can make it one, and each replaces
/// every row's rowid: the rebuild says which column, and is gated for it. Of any
/// other column, and where one stops being the rowid, nothing is risked.
#[test]
fn a_column_that_becomes_the_rowid_is_gated_on_the_rebuild_whatever_made_it_one() {
    type Case = (
        &'static str,
        &'static str,
        Edit,
        Option<&'static str>,
        Option<&'static str>,
    );
    let to_integer: Edit = |s| column(s, "a").ty = ty("integer");
    let key_b: Edit = |s| {
        t(s).primary_key.as_mut().expect("a key").columns = vec!["b".into()];
    };
    let cases: [Case; 9] = [
        (
            "into by retype",
            "a int NOT NULL, b text, PRIMARY KEY (a)",
            to_integer,
            None,
            Some("a"),
        ),
        (
            "into by spelling",
            "a integer(5) NOT NULL, b text, PRIMARY KEY (a)",
            to_integer,
            None,
            Some("a"),
        ),
        (
            "into by the key alone",
            "a integer NOT NULL, b text",
            |s| {
                t(s).primary_key = Some(PrimaryKey {
                    name: None,
                    columns: vec!["a".into()],
                    storage_parameters: Default::default(),
                    filegroup: None,
                });
            },
            None,
            Some("a"),
        ),
        (
            "moved by the key",
            "a integer NOT NULL, b integer NOT NULL, PRIMARY KEY (a)",
            key_b,
            Some("a"),
            Some("b"),
        ),
        (
            "out by retype",
            "a integer NOT NULL, b text, PRIMARY KEY (a)",
            |s| column(s, "a").ty = ty("int"),
            Some("a"),
            None,
        ),
        (
            "out by spelling",
            "a integer NOT NULL, b text, PRIMARY KEY (a)",
            |s| column(s, "a").ty = ty("integer(5)"),
            Some("a"),
            None,
        ),
        (
            "out by the key alone",
            "a integer NOT NULL, b text, PRIMARY KEY (a)",
            |s| t(s).primary_key = None,
            Some("a"),
            None,
        ),
        (
            "a retype of no key",
            "a int, b text",
            to_integer,
            None,
            None,
        ),
        (
            "a retype in a key of two",
            "a int NOT NULL, b int NOT NULL, PRIMARY KEY (a, b)",
            to_integer,
            None,
            None,
        ),
    ];
    for (what, body, edit, before, after) in cases {
        let ddl = format!("CREATE TABLE t({body}); INSERT INTO t VALUES (50, 3), (7, 9)");
        let mut out = applied(&ddl, &[], edit);
        assert_eq!(out.rebuilt(), ["t"], "{what}");
        let named = |column: &Option<ColumnName>| column.as_ref().map(|c| c.raw().to_owned());
        let Some((head, rowid)) = out.plan.iter().find_map(|p| {
            if let Change::Table(TableChange::RebuildTable { rowid, .. }) = &p.change {
                Some((p, rowid.clone()))
            } else {
                None
            }
        }) else {
            panic!("{what}: no rebuild");
        };
        assert_eq!(named(&rowid.given_up).as_deref(), before, "{what}");
        assert_eq!(named(&rowid.taken).as_deref(), after, "{what}");
        let gated = head.risks.contains(&pbps_model::RiskClass::Narrowing);
        let taken = after.filter(|_| after != before);
        assert_eq!(gated, taken.is_some(), "{what}: {:?}", head.risks);
        assert!(
            out.plan
                .iter()
                .filter(|p| !matches!(p.change, Change::Table(_)))
                .all(|p| !p.risks.contains(&pbps_model::RiskClass::Narrowing)),
            "{what}: a part that keeps affinity carries none"
        );
        // What is measured: a row is stored under the taken column's value, and
        // under the rowid it had otherwise.
        let stored = out.rows("SELECT rowid FROM t ORDER BY rowid");
        let expected = match taken {
            Some("b") => ["3", "9"],
            Some(_) => ["7", "50"],
            None if before.is_some() => ["7", "50"],
            None => ["1", "2"],
        };
        assert_eq!(stored, expected.map(|v| vec![v.to_owned()]), "{what}");
    }
}

/// What a statement does is left to it, facts or not. SQLite adds and drops a
/// named check, and sets or drops NOT NULL, in place.
#[test]
fn a_change_a_statement_does_plans_no_rebuild() {
    let edits: [(&str, Edit); 6] = [
        ("a check added", |s| {
            t(s).checks.insert(
                "ck_b".into(),
                pbps_model::CheckConstraint {
                    expression: "b <> 'q'".into(),
                },
            );
        }),
        ("a column made NOT NULL", |s| {
            column(s, "b").nullable = false
        }),
        ("a column renamed", |s| {
            let b = t(s)
                .columns
                .shift_remove(&ColumnName::from("b"))
                .expect("b");
            t(s).columns.insert("z".into(), b);
        }),
        ("a nullable column added", |s| {
            t(s).columns.insert("c".into(), col("text"));
        }),
        ("a plain column dropped", |s| {
            t(s).columns.shift_remove(&ColumnName::from("b"));
        }),
        ("an index added", |s| {
            t(s).indexes.insert(
                "i".into(),
                Index {
                    columns: vec![IndexColumn {
                        key: IndexKey::Column("b".into()),
                        descending: false,
                        opclass: None,
                        collation: None,
                        opclass_parameters: Default::default(),
                    }],
                    include: Vec::new(),
                    unique: false,
                    filter: None,
                    method: Default::default(),
                    storage_parameters: Default::default(),
                    filegroup: None,
                },
            );
        }),
    ];
    for (what, edit) in edits {
        let mut out = applied(PLAIN, &[("t.z", "t.b")], edit);
        assert_eq!(out.rebuilt(), Vec::<String>::new(), "{what}");
        out.assert_declared();
    }
}

/// A table of triggers, beside indexes the rebuild writes from the model, with
/// the spellings the engine stores as written.
const OWNED: &str = "CREATE TABLE t(id integer PRIMARY KEY, a integer, b text, c integer, CONSTRAINT uq_a UNIQUE (a));
    CREATE TABLE log(n integer PRIMARY KEY, v text);
    CREATE INDEX i_plain ON t(c);
    CREATE UNIQUE INDEX i_uniq ON t(c, b);
    CREATE INDEX i_part ON t(b) WHERE b IS NOT NULL;
    CREATE INDEX main.i_q ON \"T\"(c DESC, b) /* trailing */;
    CREATE TRIGGER tr1 AFTER INSERT ON t BEGIN INSERT INTO log(v) VALUES ('tr1'); END;
    CREATE TRIGGER tr2 BEFORE UPDATE OF a ON t BEGIN SELECT 2; END;
    CREATE TRIGGER tr4 AFTER DELETE ON t BEGIN INSERT INTO log(v) VALUES (old.ID); END;
    CREATE TRIGGER main.tr3 AFTER INSERT ON \"T\" WHEN new.c > 0 /* when */ BEGIN
        INSERT INTO log(v) VALUES ('tr3'); -- body
    END";

const STORED: &str = "SELECT type, name, sql FROM sqlite_schema \
    WHERE tbl_name = 't' COLLATE NOCASE AND type IN ('index', 'trigger') AND sql IS NOT NULL ORDER BY name";
const ORDER_OF_INDEXES: &str = "SELECT name FROM pragma_index_list('t') ORDER BY seq";
const FIRED: &str = "INSERT INTO t(id, a, b, c) VALUES (100, 100, 'z', 1); \
    UPDATE t SET a = 101 WHERE id = 100";

/// What a rebuild leaves of the table's own triggers and indexes, against what
/// SQLite itself leaves of a table nobody rebuilt: the stored text of each
/// trigger byte for byte, the order `index_list` reads in, the order triggers
/// fire in (newest first), the rows, and a database that is whole. Negative: a
/// table with nothing to write again pays no schema test (DEC-2950.44).
#[test]
fn a_rebuild_writes_the_triggers_of_the_table_as_they_were() {
    let mut was = built(OWNED);
    let c = was.connection();
    let (stored, order) = (rows(c, STORED, &[]), rows(c, ORDER_OF_INDEXES, &[]));
    c.execute_batch(FIRED).expect("fires");
    let fired = rows(c, "SELECT v FROM log ORDER BY n", &[]);
    assert_eq!(fired, [["tr3"], ["tr1"]], "newest first");

    let mut out = applied(OWNED, &[], |s| column(s, "c").ty = ty("text"));
    assert_eq!(out.rebuilt(), ["t"]);
    // Every restated trigger has its text byte for byte; the held indexes are
    // the model's, so only the names of those are alike.
    let now = out.rows(STORED);
    let Change::Table(TableChange::RebuildTable { restated, .. }) = &out.plan[0].change else {
        panic!("a rebuild first");
    };
    let listed: Vec<&str> = restated.iter().map(|o| o.name.as_str()).collect();
    for name in ["tr1", "tr2", "tr3", "tr4"] {
        assert!(listed.contains(&name), "{name}: {listed:?}");
    }
    for name in &listed {
        let before = stored.iter().find(|row| row[1] == *name).expect("was");
        let after = now.iter().find(|row| row[1] == *name).expect("is");
        assert_eq!(before, after, "{name}");
    }
    let names = |rows: &[Vec<String>]| rows.iter().map(|r| r[1].clone()).collect::<Vec<_>>();
    assert_eq!(names(&now), names(&stored));
    assert_eq!(out.rows(ORDER_OF_INDEXES), order);
    let c = out.db.connection();
    c.execute_batch(FIRED).expect("fires");
    assert_eq!(rows(c, "SELECT v FROM log ORDER BY n", &[]), fired);
    assert_eq!(rows(c, "PRAGMA integrity_check", &[]), [["ok"]]);
    assert!(rows(c, "PRAGMA foreign_key_check", &[]).is_empty());
    // The test of the schema ran once, in a savepoint, after the last statement
    // that writes the table. `tr4` spells the first column `ID` where the table
    // spells it `id`, which the engine's rename of a column to itself would
    // rewrite (measured): that the stored text is still byte for byte is what
    // the savepoint and its rollback are for.
    let test: Vec<_> = out
        .sql
        .iter()
        .filter(|s| s.contains("pbps_schema_test"))
        .collect();
    assert_eq!(test.len(), 3, "{test:?}");
    assert_eq!(
        out.sql
            .iter()
            .filter(|s| s.contains("RENAME COLUMN"))
            .count(),
        1
    );

    // Negative: a table with nothing to write again pays nothing for it.
    let plain = applied(PLAIN, &[], |s| column(s, "a").ty = ty("text"));
    assert!(plain.sql.iter().all(|s| !s.contains("pbps_schema_test")));
    assert!(matches!(
        &plain.plan[0].change,
        Change::Table(TableChange::RebuildTable { restated, .. }) if restated.is_empty()
    ));
}

/// Two tables rebuilt in one plan, each with a trigger: each writes its own
/// again, and the engine's test is asked once, after the last of them.
#[test]
fn the_schema_test_runs_once_after_the_last_rebuild_of_a_plan() {
    let ddl = "CREATE TABLE t(id integer PRIMARY KEY, c integer); \
               CREATE TABLE u(id integer PRIMARY KEY, c integer); \
               CREATE TRIGGER tt AFTER INSERT ON t BEGIN SELECT 1; END; \
               CREATE TRIGGER tu AFTER INSERT ON u BEGIN SELECT 1; END";
    let out = applied(ddl, &[], |s| {
        column(s, "c").ty = ty("text");
        let u = s.tables.get_mut(&tn("u")).expect("u");
        u.columns.get_mut(&ColumnName::from("c")).expect("c").ty = ty("text");
    });
    let at = |needle: &str| -> Vec<usize> {
        (0..out.sql.len())
            .filter(|i| out.sql[*i].contains(needle))
            .collect()
    };
    assert_eq!(
        at("CREATE TRIGGER tt").len() + at("CREATE TRIGGER tu").len(),
        2
    );
    let (first, last) = (
        at("SAVEPOINT pbps_schema_test"),
        at("RELEASE pbps_schema_test"),
    );
    assert_eq!((first.len(), last.len()), (1, 1), "{:?}", out.sql);
    let triggers = [at("CREATE TRIGGER tt")[0], at("CREATE TRIGGER tu")[0]];
    assert!(
        triggers.iter().all(|t| *t < first[0]),
        "after both: {:?}",
        out.sql
    );
    assert!(at("RENAME COLUMN")[0] > first[0] && at("RENAME COLUMN")[0] < last[0]);
    // Asked of the first rebuild's precheck only, never of each.
    assert_eq!(out.asked, [true, false], "{:?}", out.asked);
}

/// The engine's test of the schema renames a column of the rebuilt table to
/// itself, and refuses that for a column named as the row's number: the
/// statement asks through the first column it does not refuse. Negative: a table
/// whose first column is an ordinary one is asked through it.
#[test]
fn the_schema_test_renames_a_column_the_engine_accepts() {
    let ddl = |first: &str| {
        format!(
            "CREATE TABLE t({first} int, b text); CREATE TABLE log(n integer PRIMARY KEY, v text); \
             CREATE TRIGGER tt AFTER INSERT ON t BEGIN INSERT INTO log(v) VALUES ('x'); END; \
             INSERT INTO t VALUES (1, 'q')"
        )
    };
    let retype = |s: &mut Schema| {
        let t = s.tables.get_mut(&tn("t")).expect("t");
        t.columns.get_mut(&ColumnName::from("b")).expect("b").ty = ty("integer");
    };
    for (first, asks) in [("oid", "\"b\""), ("RowId", "\"b\""), ("a", "\"a\"")] {
        let mut out = applied(&ddl(first), &[], retype);
        assert_eq!(out.rebuilt(), ["t"], "{first}");
        let renames: Vec<&String> = out
            .sql
            .iter()
            .filter(|s| s.contains("RENAME COLUMN"))
            .collect();
        assert_eq!(renames.len(), 1, "{first}");
        assert!(
            renames[0].ends_with(&format!("RENAME COLUMN {asks} TO {asks};")),
            "{renames:?}"
        );
        assert_eq!(out.asked, [true], "{first}");
        assert_eq!(
            out.rows("SELECT name FROM sqlite_schema WHERE type = 'trigger'"),
            [["tt"]],
            "{first}"
        );
    }
}

/// A plan has one target for the engine's test of the schema: the first table
/// it writes triggers again of, in the shape it has before (asked by the first
/// rebuild's precheck, whichever table that rebuilds) and after (asked after the
/// last rebuild). A table with nothing to restate whose every column is named as
/// the row's number is rebuilt beside it, first or last. Negative: the table
/// that restates is never asked through the one that does not.
#[test]
fn the_schema_test_is_asked_through_the_table_that_restates_whichever_order() {
    for (restating, plain) in [("a", "z"), ("z", "a")] {
        let ddl = format!(
            "CREATE TABLE {restating}(oid int, b text); CREATE TABLE {plain}(oid int, rowid int); \
             CREATE TRIGGER tg AFTER INSERT ON {restating} BEGIN SELECT 1; END; \
             INSERT INTO {plain} VALUES (1, 2)"
        );
        let out = applied(&ddl, &[], |s| {
            for (table, column) in [(restating, "b"), (plain, "rowid")] {
                let to = if column == "b" { "integer" } else { "text" };
                let t = s.tables.get_mut(&tn(table)).expect("table");
                t.columns
                    .get_mut(&ColumnName::from(column))
                    .expect("column")
                    .ty = ty(to);
            }
        });
        assert_eq!(
            out.rebuilt().len(),
            2,
            "{restating}: {:#?}",
            out.plan
                .iter()
                .map(|p| format!("{:?}", p.change)
                    .chars()
                    .take(160)
                    .collect::<String>())
                .collect::<Vec<_>>()
        );
        let renames: Vec<&String> = out
            .sql
            .iter()
            .filter(|s| s.contains("RENAME COLUMN"))
            .collect();
        assert_eq!(renames.len(), 1, "{renames:?}");
        assert!(
            renames[0].contains(&format!(
                "main.\"{restating}\" RENAME COLUMN \"b\" TO \"b\""
            )),
            "{renames:?}"
        );
        assert_eq!(
            out.asked.iter().filter(|a| **a).count(),
            1,
            "{:?}",
            out.asked
        );
        assert_eq!(out.asked.len(), 2);
        // The plan puts the table that restates first; the target does not depend
        // on that: with the plain table's rebuild first, its precheck asks the
        // test through the other table, and its statements, which come first and
        // not last, ask nothing.
        let heads: Vec<usize> = out
            .plan
            .iter()
            .enumerate()
            .filter(|(_, p)| matches!(p.change, Change::Table(TableChange::RebuildTable { .. })))
            .map(|(at, _)| at)
            .collect();
        let mut swapped = out.plan[heads[1]..].to_vec();
        swapped.extend_from_slice(&out.plan[..heads[1]]);
        let first = crate::emit::table_rebuild::emit(&swapped, 0).expect("emits");
        let test = first[0]
            .rebuild
            .as_ref()
            .and_then(|c| c.schema_test.as_ref());
        assert_eq!(
            test.map(|t| (t.table.name.as_str(), t.column.as_str())),
            Some((restating, "b")),
            "{restating}"
        );
        assert!(first.iter().all(|s| !s.sql.contains("RENAME COLUMN")));
        let second =
            crate::emit::table_rebuild::emit(&swapped, out.plan.len() - heads[1]).expect("emits");
        assert!(
            second[0]
                .rebuild
                .as_ref()
                .is_some_and(|c| c.schema_test.is_none())
        );
        assert!(
            second
                .iter()
                .any(|s| s.sql.contains("RENAME COLUMN \"b\" TO \"b\"")),
            "{:?}",
            second
        );
    }
}
