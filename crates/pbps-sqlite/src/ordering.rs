//! What the shared scheduler needs to know about SQLite's own refusals (#2950).
//!
//! Measured on 3.54.1: while any view of the schema is invalid (it names a
//! table or column that is gone), `DROP COLUMN`, `RENAME COLUMN` and `RENAME TO`
//! fail, on any table, whether or not they touch what the view reads; the
//! other forms do not. A view is invalid from the statement that removes what
//! it reads until the one that makes it again, and a view's alteration is the
//! last class of a plan, so a view that reads a dropped table or column would
//! stand invalid across every statement in between.
//!
//! The answer is the one SQL Server's schema binding gets: such a view is
//! dropped before the change and created again after it, and the shared classes
//! (module drops first, creates last) do the bracketing. This module says
//! *which* views, by a scan of their text with SQLite's own lexis, and says it
//! to both callers, the differ (through `schema_bound_teardown`) and the order
//! check (through `engine_effects`), so the plan the first writes is the plan
//! the second verifies. The scan over-approximates: a false yes tears a view
//! down that needed no tearing; a false no leaves the engine to refuse the
//! apply, inside the plan's transaction.
//!
//! A **rename** rewrites the stored text of every trigger that names the
//! renamed table or column (measured), so a trigger kept through it is no longer
//! what its declaration says, and the apply refuses its read-back. A column
//! rename also rewrites, in every trigger and view of the database, a
//! double-quoted string to a single-quoted one (measured: `SELECT "hello"`
//! becomes `SELECT 'hello'`; a table rename does not). Such a trigger is torn
//! down too ([`rewritten_by`]). Making it again is not built yet, so the plan
//! is refused by name, before any statement (#3093).
//!

use std::collections::BTreeSet;

use pbps_model::operation::{
    Effects, Operation, OwnerError, Owners, Requirement, Snapshot, base_table, module_key,
};
use pbps_model::{
    Change, ColumnChange, Module, ModuleChange, ModuleId, ModuleKind, Schema, TableName,
};

use crate::dialect::Sqlite;
use crate::{ident, lexis};

/// Whether `text` may name `name` (ASCII case ignored, non-ASCII exact).
pub(crate) fn may_name(text: &str, name: &str) -> bool {
    lexis::names(text, name, ident::same)
}

fn views(schema: &Schema) -> impl Iterator<Item = (&ModuleId, &Module)> {
    schema
        .modules
        .iter()
        .filter(|(_, module)| module.kind == ModuleKind::View)
}

/// Whether a view's `text` may read `name`, a table, view or column. Wider than
/// [`may_name`]: a single-quoted run counts, since SQLite reads one as a name
/// where a string cannot stand (`FROM 't'`, `t.'b'`).
fn may_read(text: &str, name: &str) -> bool {
    lexis::names_or_quotes(text, name, ident::same)
}

/// The views of `base` that may read `name`, other than `but`.
fn readers(base: &Schema, name: &str, but: Option<&ModuleId>) -> BTreeSet<ModuleId> {
    views(base)
        .filter(|(id, view)| Some(*id) != but && may_read(&view.definition, name))
        .map(|(id, _)| id.clone())
        .collect()
}

/// The views of `base` that `change` alone leaves invalid. `was` is the name
/// the baseline holds a table under: a step spells a renamed table by its new
/// name, and the views of the baseline read the old one.
fn blocked_by(
    base: &Schema,
    change: &Change,
    was: &dyn Fn(&TableName) -> String,
) -> BTreeSet<ModuleId> {
    match change {
        // A view reads the column when it reaches the table, directly or
        // through views (`SELECT b FROM v` over `v AS SELECT * FROM t` names
        // `t` nowhere), and names the column or takes it by a star. A star
        // counts because the number of columns is part of what a view means:
        // `SELECT * FROM t UNION SELECT * FROM u` is invalid from the drop on
        // one side to the drop on the other.
        Change::Column(ColumnChange::DropColumn { column, .. }) => {
            let mut reach = readers(base, &was(&column.table), None);
            close(base, &mut reach);
            reach
                .into_iter()
                .filter(|id| {
                    base.modules.get(id).is_some_and(|view| {
                        may_read(&view.definition, column.name.raw())
                            || lexis::has_star(&view.definition)
                    })
                })
                .collect()
        }
        Change::Table(pbps_model::TableChange::DropTable { name, .. }) => {
            readers(base, &name.name, None)
        }
        Change::Module(ModuleChange::DropModule { id, .. }) => id
            .referenced_name()
            .map(|name| readers(base, &name.name, Some(id)))
            .unwrap_or_default(),
        // Every other change leaves a valid view valid: a rename rewrites the
        // views that read the old name, an added column or index is read by no
        // view, and a view's alteration is its own drop and create, which
        // nothing runs between.
        Change::Table(_)
        | Change::TableProperty(_)
        | Change::Partition(_)
        | Change::Column(_)
        | Change::Constraint(_)
        | Change::Index(_)
        | Change::Policy(_)
        | Change::Row(_)
        | Change::Module(_)
        | Change::Permission(_)
        | Change::TypeValue(_)
        | Change::Role(_)
        | Change::Type(_)
        | Change::Extension(_)
        | Change::Search(_) => BTreeSet::new(),
    }
}

/// `torn`, and every view that reads one of them: a view cannot stand while
/// what it reads is away.
fn close(base: &Schema, torn: &mut BTreeSet<ModuleId>) {
    loop {
        let readers: BTreeSet<ModuleId> = views(base)
            .filter(|(id, view)| {
                !torn.contains(*id)
                    && torn.iter().any(|gone| {
                        gone.referenced_name()
                            .is_some_and(|name| may_read(&view.definition, &name.name))
                    })
            })
            .map(|(id, _)| id.clone())
            .collect();
        if readers.is_empty() {
            return;
        }
        torn.extend(readers);
    }
}

/// The triggers of `base` whose stored text `change` rewrites: those that name
/// the renamed table, or for a column both its table (an `ON` clause names it)
/// and the column. A column rename also counts every trigger that holds a
/// double-quoted run, since the engine rewrites such a run anywhere when it
/// reads as a string. Lexical, so a trigger that only has a name of its own
/// spelt the same, or a double-quoted name the engine leaves alone, is counted;
/// the engine's own rewrite is what would be refused otherwise, at the apply.
fn rewritten_by(
    base: &Schema,
    change: &Change,
    was: &dyn Fn(&TableName) -> String,
) -> BTreeSet<ModuleId> {
    let (renamed, column) =
        if let Change::Table(pbps_model::TableChange::RenameTable { from, .. }) = change {
            (vec![from.name.clone()], false)
        } else if let Change::Column(ColumnChange::RenameColumn { table, from, .. }) = change {
            (vec![was(table), from.raw().to_owned()], true)
        } else {
            return BTreeSet::new();
        };
    base.modules
        .iter()
        .filter(|(_, module)| {
            module.kind == ModuleKind::Trigger
                && (renamed
                    .iter()
                    .all(|name| may_read(&module.definition, name))
                    || column && holds_double_quotes(&module.definition))
        })
        .map(|(id, _)| id.clone())
        .collect()
}

/// Whether `text` holds a double-quoted run. Whether the engine reads one as a
/// name or as a string depends on what the names resolve to, which a scan
/// cannot know, so every such run counts.
fn holds_double_quotes(text: &str) -> bool {
    lexis::pieces(text)
        .iter()
        .any(|piece| matches!(piece, lexis::Piece::Quoted(run) if run.starts_with('"')))
}

/// The views `change` leaves invalid, with the views that read them, and the
/// triggers it rewrites.
fn torn_down_by(
    base: &Schema,
    change: &Change,
    was: &dyn Fn(&TableName) -> String,
) -> BTreeSet<ModuleId> {
    let mut torn = blocked_by(base, change, was);
    close(base, &mut torn);
    torn.extend(rewritten_by(base, change, was));
    torn
}

/// What the differ rebuilds: every view the changes leave invalid and every
/// trigger they rewrite that the declaration keeps. A module the plan drops or
/// creates needs nothing more.
pub(crate) fn teardown(base: &Schema, declared: &Schema, changes: &[Change]) -> BTreeSet<ModuleId> {
    // The plan's own renames say what a table was called.
    let was = |table: &TableName| {
        changes
            .iter()
            .find_map(|change| {
                if let Change::Table(pbps_model::TableChange::RenameTable { from, to, .. }) = change
                {
                    (to == table).then(|| from.name.clone())
                } else {
                    None
                }
            })
            .unwrap_or_else(|| table.name.clone())
    };
    changes
        .iter()
        .flat_map(|change| torn_down_by(base, change, &was))
        .filter(|id| base.modules.contains_key(id) && declared.modules.contains_key(id))
        .collect()
}

/// What only SQLite knows about a step: the checks and filtered indexes that
/// name a column stand in the way of dropping it, as do the views that read
/// it, and the last column's drop waits for the add that replaces it.
pub(crate) fn effects(
    dialect: &Sqlite,
    op: &Operation,
    owners: &dyn Owners,
    before: Snapshot<'_>,
    after: Snapshot<'_>,
) -> Result<Effects, OwnerError> {
    // A rename does not block: SQLite rewrites the checks and indexes that
    // name what it renames.
    let mut fx =
        pbps_dialect::engine_effects::text_dependents(dialect, op, owners, before, after, false)?
            .merged(pbps_dialect::last_column::requirements(
                dialect, op, owners, before, after,
            )?);
    // The owners say which table of the baseline the step means.
    let of_column = if let Change::Column(ColumnChange::DropColumn { column, .. }) = op.change() {
        Some(&column.table)
    } else if let Change::Column(ColumnChange::RenameColumn { table, .. }) = op.change() {
        Some(table)
    } else {
        None
    };
    let base_name = match of_column {
        Some(table) => base_table(op, owners, before, table)?.map(|found| found.name.name.clone()),
        None => None,
    };
    let was = |table: &TableName| base_name.clone().unwrap_or_else(|| table.name.clone());
    // A module's own drop waits for nothing: SQLite drops a view whatever reads
    // it, and what it refuses beside an invalid view is a column drop or a
    // rename, which come after every module drop. The scan is lexical, so a
    // requirement here could also be a cycle no engine has: two views that
    // take each other's names as column aliases.
    if matches!(op.change(), Change::Module(ModuleChange::DropModule { .. })) {
        return Ok(fx);
    }
    let torn = torn_down_by(before.schema, op.change(), &was);
    for view in torn {
        fx.requires.push(Requirement::Absent(module_key(&view)));
    }
    Ok(fx)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::Fresh;

    /// A text that names a column, as the engine reads it: `DROP COLUMN` is
    /// refused while a view or a check of the table does. The scan must say yes
    /// to every one the engine refuses (a false no is an apply that fails), and
    /// may say yes to a few it does not (a false yes tears a view down).
    #[test]
    fn the_scan_names_every_column_the_engine_will_not_let_go() {
        // (a view body over t(a, b), whether the engine refuses to drop b)
        let bodies: &[(&str, bool)] = &[
            ("SELECT b FROM t", true),
            ("SELECT B FROM t", true),
            ("SELECT `b` FROM t", true),
            ("SELECT [b] FROM t", true),
            ("SELECT t.b FROM t", true),
            ("SELECT a FROM t WHERE b > 0", true),
            ("SELECT a /* x */ , b FROM t", true),
            // The comment ends at its first `*/`: what follows is code.
            ("SELECT a /* /* */ , b FROM t", true),
            ("SELECT a FROM t ORDER BY b", true),
            ("SELECT a FROM t -- b\n WHERE a > b", true),
            ("SELECT * FROM t", false),
            ("SELECT a FROM t", false),
            ("SELECT a /* b */ FROM t", false),
            ("SELECT a FROM t -- b", false),
            ("SELECT a AS bb FROM t", false),
            ("SELECT a AS b_ FROM t", false),
            ("SELECT a AS \"bb\" FROM t", false),
        ];
        for (body, refused) in bodies {
            check_body(body, *refused, *refused);
        }
        // The one the scan over-approximates on purpose: once `b` is gone SQLite
        // reads a double-quoted `"b"` as the string it falls back to, so the view
        // survives the drop, and the scan still counts it a name.
        check_body("SELECT \"b\" FROM t", false, true);
        // A single-quoted run is a name where a string cannot stand, and a
        // string everywhere else; the scan counts both.
        check_body("SELECT b FROM 't'", true, true);
        check_body("SELECT t.'b' FROM t", true, true);
        check_body("SELECT a AS 'b' FROM t", false, true);
        check_body("SELECT a, 'b' FROM t", false, true);
    }

    fn check_body(body: &str, refused: bool, scan_says: bool) {
        let mut db = Fresh::memory();
        let c = db.connection();
        c.execute_batch("CREATE TABLE t(a int, b int)")
            .expect("table");
        c.execute_batch(&["CREATE VIEW v AS ", body].concat())
            .unwrap_or_else(|e| panic!("{body}: {e}"));
        let engine_refuses = c.execute_batch("ALTER TABLE t DROP COLUMN b").is_err();
        let scan = may_read(body, "b");
        assert_eq!(engine_refuses, refused, "the engine's answer for {body}");
        assert!(scan || !engine_refuses, "a false no for {body}");
        assert_eq!(scan, scan_says, "{body}");
    }

    #[test]
    fn the_scan_reads_names_as_sqlite_folds_them() {
        // ASCII case folds; non-ASCII does not; a longer name is another name.
        assert!(may_name("select B from t", "b"));
        assert!(!may_name("select É from t", "é"));
        assert!(may_name("select é from t", "é"));
        assert!(!may_name("select bb from t", "b"));
        assert!(!may_name("select b$ from t", "b"));
        // A name with a doubled quote is one name.
        assert!(may_name("select \"a\"\"b\" from t", "a\"b"));
        assert!(!may_name("select \"a\"\"b\" from t", "a"));
        assert!(!may_name("", "b"));
    }

    fn schema_of(views: &[(&str, &str)]) -> Schema {
        let mut s = Schema::default();
        for (name, body) in views {
            s.modules.insert(
                ModuleId::Named(pbps_model::ObjectName::new("main", *name)),
                Module {
                    kind: ModuleKind::View,
                    description: None,
                    options: Default::default(),
                    definition: (*body).to_owned(),
                },
            );
        }
        s
    }

    fn same_name(table: &TableName) -> String {
        table.name.clone()
    }

    fn id(name: &str) -> ModuleId {
        ModuleId::Named(pbps_model::ObjectName::new("main", name))
    }

    fn drop_column(table: &str, column: &str) -> Change {
        Change::Column(ColumnChange::DropColumn {
            uid: pbps_model::Uid::derived(pbps_model::UidKind::Column, column, 0),
            column: pbps_model::TableName::new("main", table).column(column),
        })
    }

    #[test]
    fn a_view_is_torn_down_by_the_column_table_or_view_it_reads_and_by_nothing_else() {
        let base = schema_of(&[
            ("reads_b", "SELECT b FROM t"),
            ("reads_a", "SELECT a FROM t"),
            ("other_table", "SELECT b FROM u"),
            ("star", "SELECT * FROM t"),
            ("over_view", "SELECT * FROM reads_b"),
        ]);
        let torn = torn_down_by(&base, &drop_column("t", "b"), &same_name);
        // `other_table` names `b` but not `t`: no view of it is torn. `star`
        // takes every column, so how many there are is part of it.
        assert_eq!(
            torn,
            [id("reads_b"), id("star"), id("over_view")]
                .into_iter()
                .collect()
        );
        let dropped_table = Change::Table(pbps_model::TableChange::DropTable {
            uid: pbps_model::Uid::derived(pbps_model::UidKind::Table, "t", 0),
            name: pbps_model::TableName::new("main", "t"),
            detach_from: None,
        });
        let torn = torn_down_by(&base, &dropped_table, &same_name);
        assert_eq!(
            torn,
            [id("reads_b"), id("reads_a"), id("star"), id("over_view")]
                .into_iter()
                .collect()
        );
        // A rename, an added column and an index change tear nothing.
        let rename = Change::Column(ColumnChange::RenameColumn {
            uid: pbps_model::Uid::derived(pbps_model::UidKind::Column, "b", 0),
            table: pbps_model::TableName::new("main", "t"),
            from: "b".into(),
            to: "c".into(),
            table_was: None,
        });
        assert!(torn_down_by(&base, &rename, &same_name).is_empty());
    }

    /// A view reaches a table through the views it reads, and a view over a
    /// star names the column its own text does not.
    #[test]
    fn a_column_read_through_a_star_view_or_a_quoted_table_name_is_found() {
        let base = schema_of(&[
            ("star", "SELECT * FROM t"),
            ("through", "SELECT b FROM star"),
            ("further", "SELECT * FROM through"),
            ("quoted", "SELECT b FROM 't'"),
            ("elsewhere", "SELECT b FROM u"),
        ]);
        assert_eq!(
            torn_down_by(&base, &drop_column("t", "b"), &same_name),
            [id("star"), id("through"), id("further"), id("quoted")]
                .into_iter()
                .collect()
        );
        // A step spells a renamed table by its new name; the baseline's views
        // read the old one.
        let was_t = |_: &TableName| "t".to_owned();
        assert_eq!(
            torn_down_by(&base, &drop_column("renamed", "b"), &was_t).len(),
            4
        );
        assert!(torn_down_by(&base, &drop_column("renamed", "b"), &same_name).is_empty());
    }

    #[test]
    fn a_view_that_reads_a_dropped_view_is_torn_down_with_it() {
        let base = schema_of(&[
            ("v1", "SELECT a FROM t"),
            ("v2", "SELECT * FROM v1"),
            ("v3", "SELECT a FROM t"),
        ]);
        let dropped = Change::Module(ModuleChange::DropModule {
            id: id("v1"),
            kind: ModuleKind::View,
        });
        assert_eq!(
            torn_down_by(&base, &dropped, &same_name),
            [id("v2")].into_iter().collect()
        );
    }

    const TABLES: &str = "CREATE TABLE t(a, b); CREATE TABLE u(a, b); CREATE TABLE log(x);";

    /// Triggers of `TABLES` by name: the table each is on, and its definition.
    const TRIGGERS: [(&str, &str, &str); 7] = [
        (
            "t",
            "on_t",
            "AFTER INSERT ON t BEGIN INSERT INTO log VALUES (new.b); END",
        ),
        (
            "t",
            "on_t_a",
            "AFTER INSERT ON t BEGIN INSERT INTO log VALUES (new.a); END",
        ),
        (
            "u",
            "writes_t",
            "AFTER INSERT ON u BEGIN UPDATE t SET b = 1; END",
        ),
        (
            "u",
            "own_b",
            "AFTER INSERT ON u BEGIN INSERT INTO log VALUES (new.b); END",
        ),
        (
            "log",
            "reads_t",
            "AFTER INSERT ON log BEGIN SELECT b FROM [T]; END",
        ),
        ("log", "plain", "AFTER INSERT ON log BEGIN SELECT 1; END"),
        // A double-quoted string, which a column rename anywhere rewrites.
        (
            "u",
            "says_hello",
            "AFTER INSERT ON u BEGIN SELECT \"hello\"; END",
        ),
    ];

    fn triggered() -> Schema {
        let mut schema = Schema::default();
        for (on, name, definition) in TRIGGERS {
            schema.modules.insert(
                trigger_id(on, name),
                Module {
                    kind: ModuleKind::Trigger,
                    description: None,
                    options: Default::default(),
                    definition: definition.to_owned(),
                },
            );
        }
        schema
    }

    fn trigger_id(on: &str, name: &str) -> ModuleId {
        ModuleId::Trigger {
            on: pbps_model::ObjectName::new("main", on),
            name: name.into(),
        }
    }

    /// The triggers whose stored text `sql` changes on a database holding
    /// `TABLES` and all of `TRIGGERS`.
    fn engine_rewrites(sql: &str) -> BTreeSet<ModuleId> {
        let mut db = Fresh::memory();
        let c = db.connection();
        c.execute_batch(TABLES).expect("tables");
        for (_, name, definition) in TRIGGERS {
            c.execute_batch(&format!("CREATE TRIGGER {name} {definition}"))
                .expect(definition);
        }
        let texts = || {
            c.query(
                "SELECT tbl_name, name, sql FROM sqlite_schema WHERE type = 'trigger' ORDER BY name",
                &[],
            )
            .expect("triggers")
            .iter()
            .map(|r| {
                (
                    r.text(1).expect("name").to_owned(),
                    r.text(2).expect("sql").to_owned(),
                )
            })
            .collect::<std::collections::BTreeMap<_, _>>()
        };
        let before = texts();
        c.execute_batch(sql).expect(sql);
        let after = texts();
        TRIGGERS
            .iter()
            .filter(|(_, name, _)| before[*name] != after[*name])
            .map(|(on, name, _)| trigger_id(on, name))
            .collect()
    }

    fn rename_column(table: &str, from: &str, to: &str, table_was: Option<&str>) -> Change {
        Change::Column(ColumnChange::RenameColumn {
            uid: pbps_model::Uid::derived(pbps_model::UidKind::Column, from, 0),
            table: TableName::new("main", table),
            from: from.into(),
            to: to.into(),
            table_was: table_was.map(|name| TableName::new("main", name)),
        })
    }

    fn rename_table(from: &str, to: &str) -> Change {
        Change::Table(pbps_model::TableChange::RenameTable {
            uid: pbps_model::Uid::derived(pbps_model::UidKind::Table, from, 0),
            from: TableName::new("main", from),
            to: TableName::new("main", to),
            defaults: Vec::new(),
        })
    }

    /// Every trigger SQLite rewrites for a rename is torn down, and only those
    /// that name what is renamed, or for a column rename hold a double-quoted
    /// run: `own_b` reads `u`'s `b`, and `on_t_a` names `t` and no `b`.
    #[test]
    fn a_trigger_is_torn_down_by_a_rename_that_rewrites_it_and_by_nothing_else() {
        let base = triggered();
        let hello = trigger_id("u", "says_hello");
        for (sql, change, expected) in [
            (
                "ALTER TABLE t RENAME COLUMN b TO c",
                rename_column("t", "b", "c", None),
                vec![
                    trigger_id("t", "on_t"),
                    trigger_id("u", "writes_t"),
                    trigger_id("log", "reads_t"),
                    hello.clone(),
                ],
            ),
            (
                "ALTER TABLE t RENAME TO t2",
                rename_table("t", "t2"),
                vec![
                    trigger_id("t", "on_t"),
                    trigger_id("t", "on_t_a"),
                    trigger_id("u", "writes_t"),
                    trigger_id("log", "reads_t"),
                ],
            ),
            (
                "ALTER TABLE log RENAME COLUMN x TO y",
                rename_column("log", "x", "y", None),
                vec![hello.clone()],
            ),
        ] {
            let torn = torn_down_by(&base, &change, &same_name);
            assert_eq!(torn, expected.into_iter().collect(), "{sql}");
            // No false no: whatever the engine rewrites is torn down.
            let rewritten = engine_rewrites(sql);
            assert!(rewritten.is_subset(&torn), "{sql}: {rewritten:?}");
            // The measurement: a column rename rewrites the double-quoted
            // string of a trigger that names nothing renamed, and a table
            // rename does not.
            assert_eq!(
                rewritten.contains(&hello),
                sql.contains("RENAME COLUMN"),
                "{sql}: {rewritten:?}"
            );
        }
        // A step spells a renamed table by its new name; the triggers of the
        // baseline name the old one.
        let was_t = |_: &TableName| "t".to_owned();
        assert_eq!(
            torn_down_by(&base, &rename_column("t2", "b", "c", Some("t")), &was_t).len(),
            4
        );
        // Negative: a drop is the drop blockers' to refuse, and an added column
        // rewrites nothing.
        assert!(torn_down_by(&base, &drop_column("t", "b"), &same_name).is_empty());
    }

    /// The differ finds the old name of a renamed table from the plan's own
    /// rename, and keeps only what both sides declare.
    #[test]
    fn only_a_trigger_both_sides_keep_is_made_again_after_a_rename() {
        let base = triggered();
        let mut declared = base.clone();
        declared.modules.remove(&trigger_id("t", "on_t"));
        let torn = teardown(
            &base,
            &declared,
            &[
                rename_table("t", "t2"),
                rename_column("t2", "b", "c", Some("t")),
            ],
        );
        assert_eq!(
            torn,
            [
                trigger_id("t", "on_t_a"),
                trigger_id("u", "writes_t"),
                trigger_id("log", "reads_t"),
                trigger_id("u", "says_hello"),
            ]
            .into_iter()
            .collect()
        );
    }

    #[test]
    fn only_a_view_both_sides_keep_is_rebuilt_by_the_differ() {
        let base = schema_of(&[("kept", "SELECT b FROM t"), ("gone", "SELECT b FROM t")]);
        let declared = schema_of(&[("kept", "SELECT a FROM t"), ("new", "SELECT a FROM t")]);
        let torn = teardown(&base, &declared, &[drop_column("t", "b")]);
        assert_eq!(torn, [id("kept")].into_iter().collect());
    }
}
