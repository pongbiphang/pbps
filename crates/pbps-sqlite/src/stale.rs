//! Whether a trigger a plan keeps would still name something the plan removes,
//! asked of the bundled engine (DEC-3093.6, DEC-3171.1).
//!
//! SQLite keeps such a trigger. The next write that fires it then fails, or it
//! never fires for a column of its `UPDATE OF` that is gone, or it writes a bare
//! double-quoted name as a string. A scan of the text cannot tell which names it
//! means: a call, an alias or a word of the syntax is spelt like one. The engine
//! can, so it is asked, on two private, empty, in-memory databases made of the
//! declarations: the **base** the plan starts from and the **result** it leaves.
//! No question runs a write, and no connection to the target is needed.
//!
//! For each trigger the plan keeps, the first of these that answers wins:
//!
//! 1. a column of its `UPDATE OF` that its target had and has no more, which the
//!    engine takes without a word;
//! 2. one write of its event, compiled as an application's connection compiles
//!    it;
//! 3. the same with double-quoted strings off, so a quoted name that is gone is
//!    an error and not a string;
//! 4. the check SQLite makes of every trigger before it renames a column, which
//!    reads what a compile leaves out, a body `SELECT`'s `ORDER BY` among it.
//!
//! A refusal counts when it names something the plan removes, and the same
//! question did not get the same words for the base's trigger in the base: what
//! failed so before the plan is not the plan's. The name is read from the
//! engine's message. The trigger's body is never scanned.
//!
//! The engine reports one error at a time, so one that comes first can hide a
//! stale name. DEC-3171.1 lists what is left to the rehearsal and the apply.

use std::cmp::Reverse;

use pbps_db::DbError;
use pbps_db::sqlite::Connection;
use pbps_dialect::StaleName;
use pbps_model::{Change, Module, ModuleId, ModuleKind, Schema, Table, ValueSource};

use crate::ordering::{self, Removal};
use crate::{catalog, emit, ident, names, pragma, rehearsal};

/// The triggers the plan keeps that would be left naming something it removes,
/// one refusal for each. An `Err` is a question that could not be asked, never
/// an empty answer.
pub(crate) fn stale_names(
    base: &Schema,
    declared: &Schema,
    changes: &[Change],
) -> Result<Vec<StaleName>, DbError> {
    let was = ordering::old_names(changes);
    let removals = ordering::removals(changes, &was);
    let kept = ordering::kept_triggers(base, declared, &was);
    // Nothing to ask about: no database is opened.
    if removals.is_empty() || kept.is_empty() {
        return Ok(Vec::new());
    }
    let mut baseline = Skeleton::of(base)?;
    let mut result = Skeleton::of(declared)?;
    let mut found = Vec::new();
    for trigger in kept {
        let Some(on) = trigger.id.attached_to() else {
            continue;
        };
        let had = baseline.ask(trigger.old_id, trigger.old)?;
        let has = result.ask(trigger.id, trigger.now)?;
        let stale = unwatched(trigger.now, &on.name, &had, &has, &removals).or_else(|| {
            has.answers
                .iter()
                .zip(&had.answers)
                .filter(|(now, before)| now != before)
                .find_map(|(now, _)| named(now.as_deref()?, &on.name, &removals))
        });
        if let Some(removal) = stale {
            found.push(StaleName {
                module: trigger.id.clone(),
                name: removal.name.clone(),
                removal: removal.verb,
                object: removal.object.clone(),
            });
        }
    }
    Ok(found)
}

/// A failure to ask, with every frame of what caused it.
pub(crate) fn explained(error: &DbError) -> String {
    let mut text = error.to_string();
    let mut cause = std::error::Error::source(error);
    while let Some(frame) = cause {
        text.push_str(": ");
        text.push_str(&frame.to_string());
        cause = frame.source();
    }
    text
}

/// What the engine said to one question: `None` where it took the text.
type Answer = Option<String>;

/// The engine's answer to a question about a declared text. It refuses a text
/// with primary result code 1; any other failure (memory, I/O, a misuse) says
/// nothing about the text, and is an error.
fn answered<T>(result: Result<T, DbError>) -> Result<Answer, DbError> {
    let Err(error) = result else {
        return Ok(None);
    };
    let code = error
        .server_error_code()
        .and_then(|code| code.parse::<u32>().ok());
    if code.is_some_and(|code| code & 0xff == 1) {
        Ok(Some(error.to_string()))
    } else {
        Err(error)
    }
}

/// What one trigger got from one database.
#[derive(Default)]
struct Asked {
    /// Its target's columns; `None` where the engine could not be asked for
    /// them, as of a view that does not resolve or a trigger it did not take.
    columns: Option<Vec<String>>,
    /// The write compiled as written, the same with double-quoted strings off,
    /// and the schema check.
    answers: [Answer; 3],
}

/// One schema as a private database holds it: its tables and views, no row, and
/// the table the schema check renames a column of.
struct Skeleton(Connection);

/// The probe of the schema check. It starts with [`names::RENAME_PREFIX`],
/// which `validate` refuses for a declared table or view (`validate::object`,
/// through [`names::is_intermediate`]), so no declaration takes its name.
fn probe() -> String {
    [names::RENAME_PREFIX, "probe"].concat()
}

impl Skeleton {
    /// The tables and views of `schema`, as the emitter writes them. One the
    /// emitter or the engine refuses is left out: validation or the apply
    /// answers for that declaration, and a trigger that names it is refused for
    /// a table that is not there, which names nothing the plan removes. So is
    /// what the model does not hold.
    fn of(schema: &Schema) -> Result<Self, DbError> {
        let db = Connection::open_in_memory()?;
        // First, and not through `answered`: without it the check cannot be run.
        db.execute(&format!("CREATE TABLE main.\"{}\"(x)", probe()), &[])?;
        for (name, table) in &schema.tables {
            let Ok(statements) = emit::table::create(name, &bare(table)) else {
                continue;
            };
            for statement in statements {
                answered(db.execute(&statement.sql, &[]))?;
            }
        }
        // In any order: SQLite resolves what a view reads when it is used.
        for (id, module) in &schema.modules {
            if module.kind != ModuleKind::View {
                continue;
            }
            if let Ok(statement) = emit::module::create(id, module) {
                answered(db.execute(&statement.sql, &[]))?;
            }
        }
        Ok(Self(db))
    }

    /// Creates the trigger, asks every question of it, and takes it out again,
    /// so each is asked alone.
    fn ask(&mut self, id: &ModuleId, module: &Module) -> Result<Asked, DbError> {
        // The emitter refuses what validation refuses, a second statement among
        // it, and `execute` runs one statement whatever the text holds.
        let (Ok(create), Some(on)) = (emit::module::create(id, module), id.attached_to()) else {
            return Ok(Asked::default());
        };
        self.0.execute_batch("SAVEPOINT pbps_ask")?;
        let asked = if let Some(refusal) = answered(self.0.execute(&create.sql, &[]))? {
            // A trigger the engine does not take answers every question so.
            Asked {
                columns: None,
                answers: [Some(refusal.clone()), Some(refusal.clone()), Some(refusal)],
            }
        } else {
            let columns = self.columns(&on.name)?;
            let [written, strict] = self.compile(&on.name, &module.definition)?;
            Asked {
                columns,
                answers: [written, strict, self.schema_check(id.name())?],
            }
        };
        self.0
            .execute_batch("ROLLBACK TO pbps_ask; RELEASE pbps_ask")?;
        Ok(asked)
    }

    fn columns(&self, relation: &str) -> Result<Option<Vec<String>>, DbError> {
        match pragma::columns(&self.0, relation) {
            Ok(rows) => rows
                .iter()
                .map(|row| row.text(pragma::table_xinfo::NAME).map(str::to_owned))
                .collect::<Result<_, _>>()
                .map(Some),
            Err(error) => answered::<()>(Err(error)).map(|_| None),
        }
    }

    /// One write of the trigger's event to `on`, compiled and not run: first as
    /// an application's connection compiles it, then with double-quoted strings
    /// off. The other events do not fire it.
    fn compile(&mut self, on: &str, definition: &str) -> Result<[Answer; 2], DbError> {
        let Some(kind) = rehearsal::trigger_event(definition) else {
            return Ok([None, None]);
        };
        // An update fires a trigger `OF` a list only when it sets a name of the
        // list, and the rowid's names are not among the columns a table lists:
        // so such a trigger is asked with an update of its own list.
        let listed = (kind == "update")
            .then(|| catalog::text::trigger_head(definition))
            .flatten()
            .map(|head| head.update_of)
            .filter(|columns| !columns.is_empty());
        let built = match listed {
            Some(columns) => Ok(vec![update_of(on, &columns)]),
            None => rehearsal::write(&self.0, on, kind),
        };
        let statements = match built {
            Ok(statements) => statements,
            // The columns of a view that does not resolve: the engine's answer
            // to an update of it.
            Err(error) => {
                let refusal = answered::<()>(Err(error))?;
                return Ok([refusal.clone(), refusal]);
            }
        };
        let [mut open, mut strict] = [None, None];
        for sql in &statements {
            let one = answered(self.0.query(sql, &[]))?;
            let other = answered(self.0.prepare_authorized(sql, |_| Ok(())))?;
            open = open.or(one);
            strict = strict.or(other);
        }
        Ok([open, strict])
    }

    /// The check SQLite makes of every view and trigger before it renames a
    /// column, made by renaming the probe's; the savepoint around the trigger
    /// takes the rename back. For the trigger `name` the answer is what it said
    /// of it. A refusal about a view comes before the trigger is read, and is
    /// kept whole: it names nothing a plan removes in the words [`named`] reads.
    fn schema_check(&self, name: &str) -> Result<Answer, DbError> {
        let sql = format!("ALTER TABLE main.\"{}\" RENAME COLUMN x TO y", probe());
        let Some(said) = answered(self.0.execute(&sql, &[]))? else {
            return Ok(None);
        };
        // What the check finds reads `error in <kind> <name>: ..`. Anything
        // else is the rename itself failing, which answers nothing.
        if !said.starts_with("error in ") {
            return Err(DbError::Refused(format!(
                "SQLite's schema check could not be run: {said}"
            )));
        }
        let of_it = after(&said, &["error in trigger ", name].concat())
            .and_then(|rest| rest.split_once(": "))
            .map(|(_, found)| found.to_owned());
        Ok(Some(of_it.unwrap_or(said)))
    }
}

/// What of a table a name resolves against. Left out is what a write compiles
/// beside the triggers, where a failure of it would hide a trigger's or read as
/// one: a column's default (which may call an application's function), a `CHECK`
/// (the same, and the table would not be made at all) and a foreign key (a
/// parent that is gone reads as a removed table). The keys and indexes stay: an
/// upsert's target is one of them, and a body's `SELECT` may name an index
/// (`INDEXED BY`), which fails the compile where it is not there (measured).
fn bare(table: &Table) -> Table {
    let mut table = table.clone();
    for column in table.columns.values_mut() {
        column.value_source = ValueSource::None;
        column.collation = None;
    }
    table.checks.clear();
    table.foreign_keys.clear();
    table
}

/// An update of `on` that sets each of `columns` to itself, compiled and not
/// run, which fires a trigger `UPDATE OF` them.
fn update_of(on: &str, columns: &[String]) -> String {
    let sets: Vec<String> = columns
        .iter()
        .map(|column| {
            let column = rehearsal::quote(column);
            format!("{column} = {column}")
        })
        .collect();
    format!(
        "EXPLAIN UPDATE main.{} SET {}",
        rehearsal::quote(on),
        sets.join(", ")
    )
}

/// A column of the trigger's `UPDATE OF` that the base's target has and the
/// result's has not, as the removal that takes it. SQLite takes such a list and
/// never fires the trigger for the name, so no compile says it; the head is read
/// by the parser `validate` reads it with.
fn unwatched<'a>(
    module: &Module,
    on: &str,
    had: &Asked,
    has: &Asked,
    removals: &'a [Removal],
) -> Option<&'a Removal> {
    let (had, has) = (had.columns.as_ref()?, has.columns.as_ref()?);
    let head = catalog::text::trigger_head(&module.definition)?;
    let holds = |columns: &[String], name: &str| columns.iter().any(|c| ident::same(c, name));
    head.update_of
        .iter()
        .filter(|column| holds(had, column) && !holds(has, column))
        .find_map(|column| {
            removals
                .iter()
                .filter(|r| !r.column_of.is_empty() && ident::same(&r.name, column))
                // The target's own before one of the same name elsewhere, which
                // a view over it reads.
                .min_by_key(|r| !r.column_of.iter().any(|table| ident::same(table, on)))
        })
}

/// `text` after `prefix`, ASCII case ignored as SQLite compares names: it
/// repeats a name as the statement wrote it.
fn after<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    text.get(..prefix.len())
        .filter(|head| ident::same(head, prefix))
        .and_then(|_| text.get(prefix.len()..))
}

/// How closely a refusal names what `removal` takes, a smaller number closer,
/// or `None` where it does not. `on` is the trigger's table, which `new` and
/// `old` stand for. The forms are the engine's own, each compared whole
/// (measured; `emit::tests::triggers` pins them on the bundled library).
fn closeness(removal: &Removal, said: &str, on: &str) -> Option<u8> {
    let name = removal.name.as_str();
    let is = |parts: &[&str]| ident::same(said, &parts.concat());
    let reference = after(said, "no such column: ");
    let refers = |parts: &[&str]| reference.is_some_and(|r| ident::same(r, &parts.concat()));
    if removal.column_of.is_empty() {
        let qualifies =
            |parts: &[&str]| reference.is_some_and(|r| after(r, &parts.concat()).is_some());
        let named = is(&["no such table: main.", name])
            || is(&["no such table: ", name])
            || qualifies(&[name, "."])
            || qualifies(&["main.", name, "."]);
        return named.then_some(1);
    }
    // The column of the table the refusal itself names.
    let of_its_table = removal.column_of.iter().any(|table| {
        is(&["table ", table, " has no column named ", name])
            || refers(&[table, ".", name])
            || refers(&["main.", table, ".", name])
            || (ident::same(table, on) && (refers(&["new.", name]) || refers(&["old.", name])))
    });
    if of_its_table {
        return Some(0);
    }
    // Bare, behind an alias, or in a form that names no table. A removed table
    // that qualifies the reference is closer than this.
    let dotted = [".", name].concat();
    let ends_so = reference.is_some_and(|r| {
        r.len()
            .checked_sub(dotted.len())
            .and_then(|at| r.get(at..))
            .is_some_and(|end| ident::same(end, &dotted))
    });
    let named = ends_so
        || refers(&[name])
        || refers(&[
            "\"",
            name,
            "\" - should this be a string literal in single-quotes?",
        ])
        || is(&[
            "cannot join using column ",
            name,
            " - column not present in both tables",
        ]);
    named.then_some(2)
}

/// The removal a refusal names, if it names one: the closest, then the longest
/// name (a column `a.b` before a column `b`), then the plan's first.
fn named<'a>(said: &str, on: &str, removals: &'a [Removal]) -> Option<&'a Removal> {
    removals
        .iter()
        .filter_map(|removal| Some((closeness(removal, said, on)?, removal)))
        .min_by_key(|(close, removal)| (*close, Reverse(removal.name.len())))
        .map(|(_, removal)| removal)
}

#[cfg(test)]
mod tests {
    use pbps_model::{ColumnChange, TableChange, TableName, Uid, UidKind};

    use super::*;

    fn drop_column(table: &str, column: &str) -> Change {
        Change::Column(ColumnChange::DropColumn {
            uid: Uid::derived(UidKind::Column, column, 0),
            column: TableName::new("main", table).column(column),
        })
    }

    fn drop_table(name: &str) -> Change {
        Change::Table(TableChange::DropTable {
            uid: Uid::derived(UidKind::Table, name, 0),
            name: TableName::new("main", name),
            detach_from: None,
        })
    }

    fn removed(changes: &[Change]) -> Vec<Removal> {
        ordering::removals(changes, &|table: &TableName| table.name.clone())
    }

    #[test]
    fn a_refusal_names_a_removal_only_in_the_engines_own_words() {
        let removals = removed(&[drop_column("t", "b"), drop_table("gone")]);
        let says = |said: &str| named(said, "t", &removals).map(|r| r.name.as_str());
        for said in [
            "no such column: b",
            "no such column: B",
            "no such column: t.b",
            "no such column: main.t.b",
            "no such column: new.b",
            "no such column: old.b",
            "no such column: x.b",
            "no such column: \"b\" - should this be a string literal in single-quotes?",
            "table t has no column named b",
            "cannot join using column b - column not present in both tables",
        ] {
            assert_eq!(says(said), Some("b"), "{said}");
        }
        for said in [
            "no such table: main.gone",
            "no such table: main.GONE",
            "no such table: gone",
            "no such column: gone.x",
            "no such column: main.gone.x",
        ] {
            assert_eq!(says(said), Some("gone"), "{said}");
        }
        // Negative: a longer name, a qualifier that is the column's name,
        // another table's column list, another kind of refusal, and a view's
        // refusal from the schema check.
        for said in [
            "no such column: bb",
            "no such column: ab",
            "no such column: b.a",
            "no such column: \"bb\" - should this be a string literal in single-quotes?",
            "table u has no column named b",
            "table t has 1 columns but 2 values were supplied",
            "no such function: b",
            "no such table: main.b",
            "no such table: main.goner",
            "no such column: goner.x",
            "error in view v: no such column: b",
            "",
        ] {
            assert_eq!(says(said), None, "{said}");
        }
    }

    #[test]
    fn a_refusal_is_laid_to_the_removal_it_qualifies() {
        let removals = removed(&[
            drop_column("t", "b"),
            drop_column("u", "b"),
            drop_column("t", "a.b"),
            drop_column("m", "x"),
            drop_table("gone"),
        ]);
        let says = |said: &str, on: &str| {
            named(said, on, &removals)
                .map(|r| r.object.clone())
                .unwrap_or_default()
        };
        assert_eq!(says("no such column: u.b", "t"), "main.u.b");
        assert_eq!(says("no such column: new.b", "u"), "main.u.b");
        assert_eq!(says("table u has no column named b", "t"), "main.u.b");
        assert_eq!(says("no such column: m.x", "t"), "main.m.x");
        // A removed table before a column of that name somewhere else.
        assert_eq!(says("no such column: gone.x", "t"), "main.gone");
        assert_eq!(says("no such column: t.a.b", "t"), "main.t.a.b");
        // Behind an alias both `b` and `a.b` end it: the longer name.
        assert_eq!(says("no such column: x.a.b", "t"), "main.t.a.b");
        // Nothing says which: the plan's first.
        assert_eq!(says("no such column: b", "u"), "main.t.b");
    }

    #[test]
    fn a_failure_that_is_not_about_the_text_is_an_error_and_not_nothing_stale() {
        let driver = |code: Option<&str>| DbError::Driver {
            message: "said".into(),
            code: code.map(str::to_owned),
            diagnostic: None,
        };
        assert!(matches!(answered(Ok(())), Ok(None)));
        // A refused text, with its extended code (a missing collation is 257).
        for code in ["1", "257"] {
            let said = answered::<()>(Err(driver(Some(code))));
            assert!(matches!(&said, Ok(Some(said)) if said == "said"), "{code}");
        }
        // Negative: busy, out of memory, an I/O failure, no code, and a refusal
        // of this tool's own.
        for error in [
            driver(Some("5")),
            driver(Some("7")),
            driver(Some("10")),
            driver(None),
            DbError::Refused("no".into()),
        ] {
            assert!(answered::<()>(Err(error)).is_err());
        }
        // A check that cannot be run is not a check that found nothing.
        let skeleton = Skeleton::of(&Schema::default()).expect("opens");
        assert!(matches!(skeleton.schema_check("g"), Ok(None)));
        skeleton
            .0
            .execute_batch(&format!("DROP TABLE \"{}\"", probe()))
            .expect("dropped");
        let said = skeleton.schema_check("g").expect_err("not run");
        assert!(explained(&said).contains("could not be run"), "{said}");
        // And what caused a failure is said with it.
        let wrapped = driver(Some("7")).context("asking");
        assert_eq!(explained(&wrapped), "asking: said");
    }

    /// The schema check answers for the trigger asked, whatever its name holds,
    /// and keeps a view's refusal whole.
    #[test]
    fn the_schema_check_says_what_it_found_of_the_trigger() {
        let skeleton = Skeleton::of(&Schema::default()).expect("opens");
        let run = |sql: &str| skeleton.0.execute_batch(sql).expect("made");
        run("CREATE TABLE t(a)");
        run("CREATE TRIGGER \"g: h\" AFTER INSERT ON t BEGIN SELECT a FROM t ORDER BY b; END");
        assert_eq!(
            skeleton.schema_check("g: h").expect("run"),
            Some("no such column: b".to_owned())
        );
    }
}
