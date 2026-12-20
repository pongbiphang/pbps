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
//! A **trigger** the plan keeps is made again around the change, with the
//! declared text, where the engine would drop it, rewrite it, or refuse a
//! statement of the plan over its old text (#3093, each rule measured in
//! `catalog::tests::triggers`):
//!
//! - SQLite drops a view's triggers with the view, so a view that is altered,
//!   dropped or torn down takes down the triggers on it (M6);
//! - a trigger the plan **edits** comes down before every table rename, column
//!   rename and column drop, whatever it reads: its old text may fail the
//!   statement or be rewritten by it, in ways a scan cannot see, and the new
//!   text is what counts;
//! - a trigger the plan leaves **unedited** comes down wherever the engine
//!   **rewrites** it: a table rename one naming the table, a column rename one
//!   reaching the column, directly or through views (through a view it refuses
//!   instead), and either column change one holding a double-quoted string
//!   (M7, M8, [`rewritten_by`]);
//! - an unedited one also comes down where the engine would **refuse** a
//!   statement over it: a drop of a column it reads that the plan gives back
//!   (M8, [`refused_by`]), and, while a trigger names what is not there, any of
//!   those three statements on any table, so one reading a view the plan takes
//!   down and makes again (M1, M1c).
//!
//! The one exception is among the refusals only: an unedited trigger naming a
//! column, table or view the plan **drops for good** is not made again for a
//! refusal ([`may_be_broken_after`]), since made again it would apply broken
//! and silent. Left standing, one that means what goes makes the engine refuse
//! a statement that reads it. Two such the engine lets by, and the rehearsal
//! reports: a table dropped after every checked statement of its plan, and a
//! column the trigger only writes. A rewrite is certain where the breakage is
//! only a "may", so a rewritten trigger is made again whatever it names: left
//! standing, the apply would refuse the text the engine wrote.
//!
//! These rules depend on the whole plan, so the order check is told only of the
//! triggers a view takes with it.
//!
//! Whether the plan is refused for a trigger it keeps is a separate question,
//! asked of the engine and not of a scan (`stale`, DEC-3171.1). It refuses
//! most of what the paragraphs above leave to the engine or the rehearsal.
//!

use std::collections::BTreeSet;

use pbps_model::escape::Escaped;
use pbps_model::operation::{
    Effects, Operation, OwnerError, Owners, Requirement, Snapshot, base_table, module_key,
};
use pbps_model::{
    Change, ColumnChange, Module, ModuleChange, ModuleId, ModuleKind, Schema, TableName,
};

use crate::catalog::text::{self, Strings};
use crate::dialect::Sqlite;
use crate::{ident, lexis};

/// Whether `text` may name `name` (ASCII case ignored, non-ASCII exact).
pub(crate) fn may_name(text: &str, name: &str) -> bool {
    text::names(text, name, ident::same, Strings::Never)
}

/// Whether `text` may read the column `column`: [`may_name`], and a single-quoted
/// name after a qualifier's dot, which SQLite reads as one (`t.'v'`, DEC-3272.1).
pub(crate) fn may_read_column(text: &str, column: &str) -> bool {
    text::names(text, column, ident::same, Strings::AfterDot)
}

/// The `columns` that [`may_read_column`] says `text` may read, the text read
/// once for all of them.
pub(crate) fn may_read_columns<'c>(text: &str, columns: &[&'c str]) -> Vec<&'c str> {
    text::named_among(text, columns, ident::same, Strings::AfterDot)
}

fn of_kind(schema: &Schema, kind: ModuleKind) -> impl Iterator<Item = (&ModuleId, &Module)> {
    schema
        .modules
        .iter()
        .filter(move |(_, module)| module.kind == kind)
}

fn views(schema: &Schema) -> impl Iterator<Item = (&ModuleId, &Module)> {
    of_kind(schema, ModuleKind::View)
}

/// Whether a view's `text` may read `name`, a table, view or column. Wider than
/// [`may_name`]: a single-quoted run counts, since SQLite reads one as a name
/// where a string cannot stand (`FROM 't'`, `t.'b'`).
fn may_read(text: &str, name: &str) -> bool {
    text::names(text, name, ident::same, Strings::Always)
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

/// Whether the trigger is on one of `relations`, or its text may read one.
fn trigger_reads<'a>(
    id: &ModuleId,
    definition: &str,
    relations: impl IntoIterator<Item = &'a str>,
) -> bool {
    relations.into_iter().any(|name| {
        id.attached_to()
            .is_some_and(|on| ident::same(&on.name, name))
            || may_read(definition, name)
    })
}

/// `tables` and every view of `base` that reads one of them, directly or
/// through views: the names a column of one of them is reached through.
fn reach(base: &Schema, tables: &[String]) -> Vec<String> {
    let mut through: BTreeSet<ModuleId> = tables
        .iter()
        .flat_map(|table| readers(base, table, None))
        .collect();
    close(base, &mut through);
    let mut names = view_names(base, &through);
    names.extend_from_slice(tables);
    names
}

/// The triggers of `base` that `pick` answers for.
fn triggers_where(base: &Schema, pick: impl Fn(&ModuleId, &str) -> bool) -> BTreeSet<ModuleId> {
    of_kind(base, ModuleKind::Trigger)
        .filter(|(id, trigger)| pick(id, &trigger.definition))
        .map(|(id, _)| id.clone())
        .collect()
}

/// The triggers of `base` that may read the column `name` of the table the
/// baseline holds as `table`, directly or through a view over it.
fn column_readers(base: &Schema, table: &str, name: &str) -> BTreeSet<ModuleId> {
    let reach = reach(base, &[table.to_owned()]);
    triggers_where(base, |id, text| {
        may_read(text, name) && trigger_reads(id, text, reach.iter().map(String::as_str))
    })
}

/// The triggers of `base` whose stored text `change` rewrites (measured,
/// `catalog::tests::triggers`). A table rename rewrites what names the table; a
/// view over it goes on reading it, so a trigger that reaches it only so is
/// left alone. A column rename reaches a trigger through the table or any view
/// over it (through a view the engine refuses the rename, and the trigger is
/// made again the same way). A column rename and a column drop rewrite a
/// double-quoted run of every trigger. Lexical, so a trigger that only has a
/// name of its own spelt the same, or a double-quoted name the engine leaves
/// alone, is counted: made again it is what it was.
fn rewritten_by(
    base: &Schema,
    change: &Change,
    was: &dyn Fn(&TableName) -> String,
) -> BTreeSet<ModuleId> {
    if let Change::Table(pbps_model::TableChange::RenameTable { from, .. }) = change {
        return triggers_where(base, |_, text| may_read(text, &from.name));
    }
    let mut found = if let Change::Column(ColumnChange::RenameColumn { table, from, .. }) = change {
        column_readers(base, &was(table), from.raw())
    } else if let Change::Column(ColumnChange::DropColumn { .. }) = change {
        BTreeSet::new()
    } else {
        return BTreeSet::new();
    };
    found.extend(triggers_where(base, |_, text| holds_double_quotes(text)));
    found
}

/// The triggers of `base` the engine refuses `change` for, a column drop they
/// may read the column of. The engine lets some of these by (a column only
/// written), which the scan cannot tell apart.
fn refused_by(
    base: &Schema,
    change: &Change,
    was: &dyn Fn(&TableName) -> String,
) -> BTreeSet<ModuleId> {
    if let Change::Column(ColumnChange::DropColumn { column, .. }) = change {
        column_readers(base, &was(&column.table), column.name.raw())
    } else {
        BTreeSet::new()
    }
}

/// Whether `text` holds a double-quoted run. Whether the engine reads one as a
/// name or as a string depends on what the names resolve to, which a scan
/// cannot know, so every such run counts.
fn holds_double_quotes(text: &str) -> bool {
    lexis::pieces(text)
        .iter()
        .any(|piece| matches!(piece, lexis::Piece::Quoted(run) if run.starts_with('"')))
}

/// The names of the views among `ids`.
fn view_names<'a>(base: &Schema, ids: impl IntoIterator<Item = &'a ModuleId>) -> Vec<String> {
    ids.into_iter()
        .filter(|id| {
            base.modules
                .get(id)
                .is_some_and(|m| m.kind == ModuleKind::View)
        })
        .filter_map(|id| id.referenced_name().map(|name| name.name))
        .collect()
}

/// The views `change` leaves invalid, with the views that read them, and the
/// triggers on every view it takes away, which SQLite drops with their view.
fn torn_down_by(
    base: &Schema,
    change: &Change,
    was: &dyn Fn(&TableName) -> String,
) -> BTreeSet<ModuleId> {
    let mut torn = blocked_by(base, change, was);
    close(base, &mut torn);
    let mut away = view_names(base, &torn);
    // A view that is restated or dropped takes its own triggers with it.
    if let Change::Module(
        ModuleChange::AlterModule { id, .. } | ModuleChange::DropModule { id, .. },
    ) = change
    {
        away.extend(view_names(base, [id]));
    }
    torn.extend(triggers_where(base, |id, _| {
        id.attached_to()
            .is_some_and(|on| away.iter().any(|view| ident::same(&on.name, view)))
    }));
    torn
}

/// What the differ rebuilds: every view the changes leave invalid, every
/// trigger on a view that is taken away, and, beside a statement SQLite checks
/// the schema for, every trigger the plan edits, every unedited one the engine
/// would rewrite, and every unedited one it would refuse the statement for, but
/// for one of these naming what the plan drops for good. Only where the
/// declaration keeps it: a module the plan drops or creates needs nothing more.
pub(crate) fn teardown(base: &Schema, declared: &Schema, changes: &[Change]) -> BTreeSet<ModuleId> {
    let was = old_names(changes);
    let mut torn: BTreeSet<ModuleId> = changes
        .iter()
        .flat_map(|change| torn_down_by(base, change, &was))
        .collect();
    // The statements SQLite checks the whole schema before, and the only ones
    // that rewrite a trigger.
    let checked = changes.iter().any(|change| {
        matches!(
            change,
            Change::Table(pbps_model::TableChange::RenameTable { .. })
                | Change::Column(
                    ColumnChange::RenameColumn { .. } | ColumnChange::DropColumn { .. }
                )
        )
    });
    if checked {
        // A rewrite is certain, so what is rewritten is made again, whatever it
        // names.
        let rewritten = changes
            .iter()
            .flat_map(|change| rewritten_by(base, change, &was));
        let mut refused: BTreeSet<ModuleId> = changes
            .iter()
            .flat_map(|change| refused_by(base, change, &was))
            .collect();
        let mut away = view_names(base, &torn);
        for change in changes {
            if let Change::Table(pbps_model::TableChange::DropTable { name, .. }) = change {
                away.push(name.name.clone());
            } else if let Change::Module(ModuleChange::DropModule { id, .. }) = change {
                away.extend(view_names(base, [id]));
            }
        }
        refused.extend(triggers_where(base, |id, text| {
            trigger_reads(id, text, away.iter().map(String::as_str))
        }));
        // What only a refusal is about is left standing where it may be broken
        // afterwards by a drop for good, which a rename is not: the new table
        // may take a name the old column was reached through, a dropped view's.
        let dropped: Vec<Removal> = changes
            .iter()
            .filter(|change| {
                !matches!(
                    change,
                    Change::Table(pbps_model::TableChange::RenameTable { .. })
                        | Change::Column(ColumnChange::RenameColumn { .. })
                )
            })
            .filter_map(|change| Removal::of(change, &was))
            .collect();
        refused.retain(|id| {
            declared.modules.get(id).is_some_and(|kept| {
                !may_be_broken_after(base, declared, id, &kept.definition, &dropped)
            })
        });
        torn.extend(rewritten);
        torn.extend(refused);
        // An edited trigger's old text comes down first, whatever it reads.
        torn.extend(
            of_kind(declared, ModuleKind::Trigger)
                .filter(|(id, now)| {
                    base.modules.get(id).is_some_and(|old| {
                        lexis::layout(lexis::kept(&old.definition))
                            != lexis::layout(lexis::kept(&now.definition))
                    })
                })
                .map(|(id, _)| id.clone()),
        );
    }
    torn.retain(|id| base.modules.contains_key(id) && declared.modules.contains_key(id));
    torn
}

/// Whether an unedited trigger may be broken by what the plan drops for good:
/// it names a column, table or view that goes and is not given back. A table or
/// view is given back by one of its name; a column by its table, or, for a
/// trigger that reaches the table only through views, by a view over it whose
/// declared text names the column. Any mention counts, in a string or as a word
/// of the syntax too: the trigger is the text the engine holds, and a scan
/// cannot tell whether it means what goes, so the answer is "may".
fn may_be_broken_after(
    base: &Schema,
    declared: &Schema,
    id: &ModuleId,
    text: &str,
    dropped: &[Removal],
) -> bool {
    dropped.iter().any(|removal| {
        let name = removal.name.as_str();
        if !may_read(text, name) {
            return false;
        }
        // A column's table as the plan leaves it named; none for a table or
        // view, which only one of its name gives back.
        let Some(table) = removal.column_of.first() else {
            return !declared
                .tables
                .keys()
                .any(|table| ident::same(&table.name, name))
                && !views(declared).any(|(view, _)| {
                    view.referenced_name()
                        .is_some_and(|view| ident::same(&view.name, name))
                });
        };
        let reach = reach(base, &removal.column_of);
        if !trigger_reads(id, text, reach.iter().map(String::as_str)) {
            return false;
        }
        let table_has = declared.tables.iter().any(|(held, columns)| {
            ident::same(&held.name, table)
                && columns.columns.keys().any(|c| ident::same(c.raw(), name))
        });
        let directly = trigger_reads(id, text, removal.column_of.iter().map(String::as_str));
        let a_view_gives = !directly
            && views(declared).any(|(view, module)| {
                view.referenced_name().is_some_and(|view| {
                    reach.iter().any(|r| ident::same(r, &view.name))
                        && trigger_reads(id, text, [view.name.as_str()])
                }) && may_name(&module.definition, name)
            });
        !table_has && !a_view_gives
    })
}

/// What the plan's own renames say a table was called.
pub(crate) fn old_names(changes: &[Change]) -> impl Fn(&TableName) -> String + '_ {
    |table| {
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
    }
}

/// What the plan's changes remove, under the names the baseline's texts give.
pub(crate) fn removals(changes: &[Change], was: &dyn Fn(&TableName) -> String) -> Vec<Removal> {
    changes
        .iter()
        .filter_map(|change| Removal::of(change, was))
        .collect()
}

/// A name a change removes from the database.
pub(crate) struct Removal {
    pub(crate) name: String,
    /// For a column, its table under each name a text may give it; empty for a
    /// table or a view, which a text reaches by naming it.
    pub(crate) column_of: Vec<String>,
    pub(crate) verb: &'static str,
    pub(crate) object: String,
}

impl Removal {
    fn of(change: &Change, was: &dyn Fn(&TableName) -> String) -> Option<Self> {
        let column = |table: &TableName, name: &str, verb| Self {
            name: name.to_owned(),
            column_of: vec![table.name.clone(), was(table)],
            verb,
            object: format!("{}.{}", table.shown(), Escaped(name)),
        };
        let relation = |name: &str, object: String, verb| Self {
            name: name.to_owned(),
            column_of: Vec::new(),
            verb,
            object,
        };
        if let Change::Column(ColumnChange::DropColumn { column: gone, .. }) = change {
            Some(column(&gone.table, gone.name.raw(), "drops the column"))
        } else if let Change::Column(ColumnChange::RenameColumn { table, from, .. }) = change {
            Some(column(table, from.raw(), "renames the column"))
        } else if let Change::Table(pbps_model::TableChange::DropTable { name, .. }) = change {
            Some(relation(
                &name.name,
                name.shown().to_string(),
                "drops the table",
            ))
        } else if let Change::Table(pbps_model::TableChange::RenameTable { from, .. }) = change {
            Some(relation(
                &from.name,
                from.shown().to_string(),
                "renames the table",
            ))
        } else if let Change::Module(ModuleChange::DropModule {
            id: ModuleId::Named(view),
            kind: ModuleKind::View,
        }) = change
        {
            Some(relation(
                &view.name,
                view.shown().to_string(),
                "drops the view",
            ))
        } else {
            None
        }
    }
}

/// A trigger both sides declare, as each declares it.
pub(crate) struct Kept<'a> {
    pub(crate) id: &'a ModuleId,
    pub(crate) now: &'a Module,
    pub(crate) old_id: &'a ModuleId,
    pub(crate) old: &'a Module,
}

/// The triggers the plan keeps: the same name, which is the whole database's,
/// on the same table, which a renamed table's triggers are declared on under
/// its new name. A trigger moved to another table is created, and the engine
/// and the rehearsal judge it as any new one.
pub(crate) fn kept_triggers<'a>(
    base: &'a Schema,
    declared: &'a Schema,
    was: &dyn Fn(&TableName) -> String,
) -> Vec<Kept<'a>> {
    of_kind(declared, ModuleKind::Trigger)
        .filter_map(|(id, now)| {
            let on = id.attached_to()?;
            let on_was = was(&TableName::new(on.schema.clone(), on.name.clone()));
            let (old_id, old) = of_kind(base, ModuleKind::Trigger).find(|(old, _)| {
                ident::same(old.name(), id.name())
                    && old
                        .attached_to()
                        .is_some_and(|before| ident::same(&before.name, &on_was))
            })?;
            Some(Kept {
                id,
                now,
                old_id,
                old,
            })
        })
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

    /// The identity indexes a plan builds, and the plan, for `tables` tables
    /// that each add one column (and, with `drop`, drop their other one: the
    /// replacement the last-column rule orders).
    fn builds_for(tables: usize, drop: bool) -> (usize, usize, Vec<String>) {
        use crate::dialect::Sqlite;
        use crate::emit::tests::{col, ids, plan, table, tn};
        let (mut base, mut declared) = (Schema::default(), Schema::default());
        for n in 0..tables {
            let name = format!("t{n}");
            base.tables
                .insert(tn(&name), table(&[("a", col("integer"))]));
            let kept: &[(&str, _)] = if drop { &[] } else { &[("a", col("integer"))] };
            let mut now = kept.to_vec();
            now.push(("x", col("integer")));
            declared.tables.insert(tn(&name), table(&now));
        }
        let (base_ids, declared_ids) = (ids(&base, &[]), ids(&declared, &[]));
        let (before, scanned) = (
            pbps_model::ids::index_builds(),
            pbps_model::ids::table_scans(),
        );
        let statements = plan(
            (&base, &base_ids),
            (&declared, &declared_ids),
            &Sqlite::default(),
        )
        .expect("plans");
        let built = pbps_model::ids::index_builds() - before;
        let scans = pbps_model::ids::table_scans() - scanned;
        (
            built,
            scans,
            statements.iter().map(|s| s.sql.clone()).collect(),
        )
    }

    /// The last-column rule asks of the identities once per step; the number of
    /// identity indexes a plan builds must not follow the number of steps (#3557).
    #[test]
    fn the_identity_indexes_a_plan_builds_do_not_grow_with_its_tables() {
        for drop in [false, true] {
            let (few, few_scans, _) = builds_for(4, drop);
            let (many, many_scans, statements) = builds_for(40, drop);
            assert_eq!(few, many, "drop {drop}");
            // The per-step rule keeps the scan, which is what it is for: a
            // step asks of one table, so the scans follow the steps. Here the
            // plan has one add (and with `drop`, one drop) per table, and each
            // step is asked on both sides by each analysis of the plan: ten
            // times the tables, ten times the scans, and at least a scan for
            // each side of each step.
            assert_eq!(many_scans, few_scans * 10, "drop {drop}");
            assert!(few_scans >= 4 * 2, "drop {drop}: {few_scans}");
            // Negative: the plan has a step for each table, so a build for each
            // step would show; and the last-column rule really fired.
            assert!(statements.len() >= 40, "{}", statements.len());
            if drop {
                assert!(
                    statements.iter().any(|sql| sql.contains("DROP COLUMN")),
                    "{statements:?}"
                );
            }
        }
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

    /// The triggers of `TRIGGERS` that `sql` cannot leave as they are: each
    /// asked on a database of `TABLES` and that trigger alone, where the engine
    /// refuses the statement or rewrites the trigger's text.
    fn engine_needs(sql: &str) -> BTreeSet<ModuleId> {
        TRIGGERS
            .iter()
            .filter(|(_, name, definition)| {
                let mut db = Fresh::memory();
                let c = db.connection();
                c.execute_batch(TABLES).expect("tables");
                c.execute_batch(&format!("CREATE TRIGGER {name} {definition}"))
                    .expect(definition);
                let text = || {
                    c.query("SELECT sql FROM sqlite_schema WHERE type = 'trigger'", &[])
                        .expect("triggers")[0]
                        .text(0)
                        .expect("sql")
                        .to_owned()
                };
                let before = text();
                c.execute_batch(sql).is_err() || text() != before
            })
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

    /// Every trigger SQLite rewrites for a rename or a column drop, or refuses
    /// it for, is found, and only those that name what changes or hold a
    /// double-quoted run: `own_b` reads `u`'s `b`, and `on_t_a` names `t` and
    /// no `b`. `writes_t` sets a dropped column, which the engine accepts, and
    /// is counted all the same.
    #[test]
    fn a_trigger_a_change_rewrites_or_is_refused_for_is_found_and_nothing_else() {
        let base = triggered();
        let hello = trigger_id("u", "says_hello");
        let reaching_b = || {
            vec![
                trigger_id("t", "on_t"),
                trigger_id("u", "writes_t"),
                trigger_id("log", "reads_t"),
                hello.clone(),
            ]
        };
        for (sql, change, expected) in [
            (
                "ALTER TABLE t RENAME COLUMN b TO c",
                rename_column("t", "b", "c", None),
                reaching_b(),
            ),
            (
                "ALTER TABLE t DROP COLUMN b",
                drop_column("t", "b"),
                reaching_b(),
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
            // No trigger on `u` or naming it reads its `a`.
            (
                "ALTER TABLE u DROP COLUMN a",
                drop_column("u", "a"),
                vec![hello.clone()],
            ),
        ] {
            let found = broken(&base, &change, &same_name);
            assert_eq!(found, expected.into_iter().collect(), "{sql}");
            // No false no: whatever the engine needs gone is found.
            let needed = engine_needs(sql);
            assert!(needed.is_subset(&found), "{sql}: {needed:?}");
            // The measurement: a column rename and a column drop rewrite the
            // double-quoted string of a trigger that names nothing of theirs,
            // and a table rename does not.
            assert_eq!(
                needed.contains(&hello),
                sql.contains("COLUMN"),
                "{sql}: {needed:?}"
            );
        }
        // Which of the two: a column drop rewrites only the quoted strings and
        // refuses over what reads the column, and a rename or a table drop
        // refuses nothing it does not rewrite.
        let drop = drop_column("t", "b");
        assert_eq!(
            rewritten_by(&base, &drop, &same_name),
            [hello.clone()].into()
        );
        assert_eq!(
            refused_by(&base, &drop, &same_name),
            reaching_b().into_iter().filter(|id| *id != hello).collect()
        );
        for change in [rename_column("t", "b", "c", None), rename_table("t", "t2")] {
            assert!(
                refused_by(&base, &change, &same_name).is_empty(),
                "{change:?}"
            );
        }
        // A step spells a renamed table by its new name; the triggers of the
        // baseline name the old one.
        let was_t = |_: &TableName| "t".to_owned();
        assert_eq!(
            broken(&base, &rename_column("t2", "b", "c", Some("t")), &was_t).len(),
            4
        );
        // Negative: a table drop on its own rewrites nothing.
        let dropped = Change::Table(pbps_model::TableChange::DropTable {
            uid: pbps_model::Uid::derived(pbps_model::UidKind::Table, "t", 0),
            name: TableName::new("main", "t"),
            detach_from: None,
        });
        assert!(broken(&base, &dropped, &same_name).is_empty());
    }

    /// What `change` cannot leave standing, rewritten or refused.
    fn broken(
        base: &Schema,
        change: &Change,
        was: &dyn Fn(&TableName) -> String,
    ) -> BTreeSet<ModuleId> {
        let mut found = rewritten_by(base, change, was);
        found.extend(refused_by(base, change, was));
        found
    }

    fn with_views(mut schema: Schema, views: &[(&str, &str)]) -> Schema {
        schema.modules.extend(schema_of(views).modules);
        schema
    }

    fn only(triggers: &[(&str, &str, &str)]) -> Schema {
        let mut schema = Schema::default();
        for (on, name, definition) in triggers {
            schema.modules.insert(
                trigger_id(on, name),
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

    /// A view's triggers go with it, a column is reached through a view over its
    /// table, and a view torn down for a column drop takes the sound triggers
    /// that read it.
    #[test]
    fn a_trigger_follows_the_view_it_is_on_or_reaches_its_column_through() {
        let base = with_views(
            only(&[
                ("v", "on_v", "INSTEAD OF INSERT ON v BEGIN SELECT 1; END"),
                ("w", "on_w", "INSTEAD OF INSERT ON w BEGIN SELECT 1; END"),
                (
                    "log",
                    "through",
                    "AFTER INSERT ON log BEGIN SELECT b FROM v; END",
                ),
                (
                    "log",
                    "reads_v_a",
                    "AFTER INSERT ON log BEGIN SELECT a FROM v; END",
                ),
                (
                    "log",
                    "apart",
                    "AFTER INSERT ON log BEGIN SELECT b FROM w; END",
                ),
            ]),
            &[("v", "SELECT * FROM t"), ("w", "SELECT b FROM u")],
        );
        let torn = |change: &Change| torn_down_by(&base, change, &same_name);
        // A view that is altered or dropped takes the triggers on it, and
        // nothing else: a reader stands.
        let dropped = Change::Module(ModuleChange::DropModule {
            id: id("v"),
            kind: ModuleKind::View,
        });
        let altered = Change::Module(ModuleChange::AlterModule {
            id: id("v"),
            module: Box::new(base.modules[&id("v")].clone()),
            edit: pbps_model::ModuleEdit::Replace,
            restate: Default::default(),
        });
        for change in [&dropped, &altered] {
            assert_eq!(torn(change), [trigger_id("v", "on_v")].into(), "{change:?}");
        }
        // A rename of `t.b` reaches `through` by way of `v`, and not
        // `reads_v_a`, which names no `b`.
        assert_eq!(
            broken(&base, &rename_column("t", "b", "c", None), &same_name),
            [trigger_id("log", "through")].into()
        );
        // A table rename leaves a trigger that reaches the table through a view.
        assert!(broken(&base, &rename_table("t", "t2"), &same_name).is_empty());
        // The drop tears `v` down, so the triggers on it, and each reader that
        // is sound afterwards: `through` still names the `b` that goes.
        assert_eq!(
            torn(&drop_column("t", "b")),
            [id("v"), trigger_id("v", "on_v")].into()
        );
        assert_eq!(
            teardown(&base, &base, &[drop_column("t", "b")]),
            [
                id("v"),
                trigger_id("v", "on_v"),
                trigger_id("log", "reads_v_a"),
            ]
            .into()
        );
    }

    /// While a trigger names what is not there, a rename or a column drop fails
    /// on any table. A trigger the plan edits is taken down before such a
    /// statement, whatever it names; an unedited one naming what the plan drops
    /// for good is left for the engine to refuse.
    #[test]
    fn an_edited_trigger_comes_down_beside_a_checked_statement_and_an_unedited_one_stays() {
        const READS_V: &str = "AFTER INSERT ON log BEGIN SELECT 1 FROM v; END";
        const READS_GONE: &str = "AFTER INSERT ON log BEGIN SELECT 1 FROM gone; END";
        let still = only(&[
            ("log", "reads_v", READS_V),
            ("log", "reads_gone", READS_GONE),
        ]);
        let base = with_views(still.clone(), &[("v", "SELECT * FROM u")]);
        // One edited to stop naming what goes, and one edited and still naming
        // it, which the refusal and the rehearsal answer for.
        let edited = only(&[
            ("log", "reads_v", "AFTER INSERT ON log BEGIN SELECT 1; END"),
            (
                "log",
                "reads_gone",
                "AFTER INSERT ON log BEGIN SELECT 2 FROM gone; END",
            ),
        ]);
        let gone = [
            Change::Module(ModuleChange::DropModule {
                id: id("v"),
                kind: ModuleKind::View,
            }),
            Change::Table(pbps_model::TableChange::DropTable {
                uid: pbps_model::Uid::derived(pbps_model::UidKind::Table, "gone", 0),
                name: TableName::new("main", "gone"),
                detach_from: None,
            }),
        ];
        assert!(teardown(&base, &edited, &gone).is_empty());
        for checked in [
            rename_table("x", "y"),
            rename_column("x", "p", "q", None),
            drop_column("x", "p"),
        ] {
            let changes = [gone[0].clone(), gone[1].clone(), checked];
            assert_eq!(
                teardown(&base, &edited, &changes),
                [
                    trigger_id("log", "reads_v"),
                    trigger_id("log", "reads_gone")
                ]
                .into(),
                "{changes:?}"
            );
            // Negative: both unedited, and both name what goes for good.
            assert!(teardown(&base, &still, &changes).is_empty(), "{changes:?}");
        }
    }

    /// The differ finds the old name of a renamed table from the plan's own
    /// rename, and keeps only what both sides declare.
    #[test]
    fn only_a_trigger_both_sides_keep_is_made_again_after_a_rename() {
        let base = triggered();
        let changes = [
            rename_table("t", "t2"),
            rename_column("t2", "b", "c", Some("t")),
        ];
        let mut declared = base.clone();
        declared.modules.remove(&trigger_id("t", "on_t"));
        // Unedited, so each is what the rename rewrites it from.
        assert_eq!(
            teardown(&base, &declared, &changes),
            [
                trigger_id("t", "on_t_a"),
                trigger_id("u", "writes_t"),
                trigger_id("log", "reads_t"),
                trigger_id("u", "says_hello"),
            ]
            .into_iter()
            .collect()
        );
        // A column dropped for good is not a rename: the unedited triggers that
        // name it are left to the engine, and only the one whose string the
        // drop rewrites is made again.
        assert_eq!(
            teardown(&base, &base, &[drop_column("t", "b")]),
            [trigger_id("u", "says_hello")].into()
        );
        // Negative: a new table checks nothing, and tears nothing down.
        let created = Change::Table(pbps_model::TableChange::CreateTable {
            uid: pbps_model::Uid::derived(pbps_model::UidKind::Table, "n", 0),
            name: TableName::new("main", "n"),
            table: Box::default(),
            beside_default: None,
            moves_at_most: None,
        });
        assert!(teardown(&base, &declared, &[created]).is_empty());
    }

    #[test]
    fn only_a_view_both_sides_keep_is_rebuilt_by_the_differ() {
        let base = schema_of(&[("kept", "SELECT b FROM t"), ("gone", "SELECT b FROM t")]);
        let declared = schema_of(&[("kept", "SELECT a FROM t"), ("new", "SELECT a FROM t")]);
        let torn = teardown(&base, &declared, &[drop_column("t", "b")]);
        assert_eq!(torn, [id("kept")].into_iter().collect());
    }
}
