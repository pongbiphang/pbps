//! The differ's rebuild, planned from a database's own model and run on it
//! (#2950 item 8): for each change no statement does, one rebuild that leaves
//! the table as declared with its rows.

use super::*;
use pbps_model::{
    ColumnChange, ColumnName, Index, IndexColumn, IndexKey, PrimaryKey, RebuildFacts, TableChange,
    UniqueConstraint, ValueSource,
};

type Edit = fn(&mut Schema);

struct Outcome {
    plan: Vec<PlannedChange>,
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
                layout: facts.layout,
                statistics: facts.statistics,
                age: facts.age,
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
    Outcome { plan, db, declared }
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
fn a_column_no_add_column_statement_takes_is_added_by_a_rebuild() {
    let edits: [(&str, Edit); 2] = [
        ("a default that is not constant", |s| {
            let mut c = col("text");
            c.value_source = ValueSource::Default("CURRENT_TIMESTAMP".into());
            t(s).columns.insert("c".into(), c);
        }),
        ("a column named rowid", |s| {
            t(s).columns.insert("rowid".into(), col("text"));
        }),
    ];
    for (what, edit) in edits {
        let mut out = applied(PLAIN, &[], edit);
        assert_eq!(out.rebuilt(), ["t"], "{what}");
        out.assert_declared();
        assert_eq!(out.rows(KEPT), kept(), "{what}");
    }
    // NOT NULL with no default takes a table with no rows to fill.
    let mut out = applied("CREATE TABLE t(a integer)", &[], |s| {
        let mut c = col("text");
        c.nullable = false;
        t(s).columns.insert("c".into(), c);
    });
    assert_eq!(out.rebuilt(), ["t"]);
    out.assert_declared();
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

#[test]
fn a_column_of_a_key_is_dropped_by_a_rebuild() {
    let mut out = applied(
        "CREATE TABLE t(a integer NOT NULL, b integer NOT NULL, c text, PRIMARY KEY (a, b));
         INSERT INTO t VALUES (1, 2, 'x')",
        &[],
        |s| {
            t(s).columns.shift_remove(&ColumnName::from("b"));
            t(s).primary_key.as_mut().expect("held").columns = vec!["a".into()];
        },
    );
    assert_eq!(out.rebuilt(), ["t"]);
    out.assert_declared();
    assert_eq!(out.rows("SELECT a, c FROM t"), [["1", "x"]]);
}

/// Several changes of one table are one rebuild: a column rename stays a
/// statement of its own before it, and everything else is written by it.
#[test]
fn the_changes_of_one_table_are_one_rebuild_after_its_column_renames() {
    let mut out = applied(
        "CREATE TABLE t(id integer PRIMARY KEY, a integer, b text, gone text);
         CREATE INDEX i_old ON t(gone);
         INSERT INTO t VALUES (7, 2, 'x', 'g')",
        &[("t.z", "t.b")],
        |s| {
            let table = t(s);
            table.indexes.clear();
            table.columns.shift_remove(&ColumnName::from("gone"));
            let b = table
                .columns
                .shift_remove(&ColumnName::from("b"))
                .expect("b");
            table.columns.insert("z".into(), b);
            table.columns.insert("c".into(), col("integer"));
            table.checks.insert(
                "ck".into(),
                pbps_model::CheckConstraint {
                    expression: "c IS NULL OR z <> ''".into(),
                },
            );
            table.indexes.insert(
                "i_new".into(),
                Index {
                    columns: vec![IndexColumn {
                        key: IndexKey::Column("c".into()),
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
    assert!(
        matches!(
            out.plan[0].change,
            Change::Column(ColumnChange::RenameColumn { .. })
        ),
        "{:#?}",
        out.plan
    );
    out.assert_declared();
    assert_eq!(out.rows("SELECT id, a, z FROM t"), [["7", "2", "x"]]);
}

/// The column that is renamed and retyped at once: the rename runs first, so the
/// rebuild and its part both know the column by its new name.
#[test]
fn a_column_renamed_and_retyped_is_known_by_its_new_name_to_the_rebuild() {
    let mut out = applied(PLAIN, &[("t.z", "t.a")], |s| {
        let mut a = t(s)
            .columns
            .shift_remove(&ColumnName::from("a"))
            .expect("a");
        a.ty = ty("text");
        t(s).columns.insert("z".into(), a);
    });
    assert_eq!(out.rebuilt(), ["t"]);
    let retyped = out
        .plan
        .iter()
        .find_map(|p| {
            if let Change::Column(ColumnChange::AlterColumnType { column, .. }) = &p.change {
                Some(column.name.clone())
            } else {
                None
            }
        })
        .expect("a retype");
    assert_eq!(retyped, ColumnName::from("z"));
    // The rebuild writes the columns in the order the rename left them, which
    // is the old one.
    let order = out.rows("SELECT name FROM pragma_table_info('t')");
    assert_eq!(order, [["id"], ["z"], ["b"]]);
    assert_eq!(
        out.rows("SELECT id, ifnull(z, ''), typeof(z) FROM t ORDER BY id"),
        [["7", "2", "text"], ["9", "", "null"]]
    );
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

/// The head carries every type in the engine's one spelling and an added column
/// carries its declared one, which the rebuild takes for the same type.
#[test]
fn a_column_added_under_another_spelling_is_part_of_the_rebuild() {
    let mut out = applied(PLAIN, &[], |s| {
        column(s, "a").value_source = ValueSource::Default("5".into());
        t(s).columns
            .insert("c".into(), col("character varying(10)"));
        t(s).columns.insert("d".into(), col("double precision"));
    });
    assert_eq!(out.rebuilt(), ["t"]);
    assert_eq!(
        out.rows("SELECT type FROM pragma_table_info('t') WHERE name IN ('c', 'd')"),
        [["varchar(10)"], ["double"]]
    );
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
