//! A text the plan keeps must bind the same names after it (DEC-3540.1).
//!
//! A check, an index predicate or an expression key that the plan changes
//! nothing of is written down once and read twice, under the columns the table
//! has before the plan and under the ones it has after. SQLite spells a name of
//! a column and a name of nothing alike, so a text can keep its bytes and lose
//! its meaning: a column the plan adds takes a word the text spelt as a string
//! (`"blocked"`), and a column it renames away leaves one that the engine
//! read as that column. What is true of both is said of the declared text in the
//! two column sets: what the engine reads a word as among the columns before the
//! plan, and among the columns after it. (An in-place rename itself writes a
//! double-quoted word no column binds in single quotes, so the apply rolls such
//! a plan back; this refuses it first.) Only the names the plan moves can change what a text binds, so only
//! those are asked, and only of a text the plan keeps; the engine says what a
//! text binds to, and an engine that cannot say refuses (DEC-3540.1).
//!
//! A name is moved when the column that answers to it, as the engine folds
//! names, is not the same column before and after the plan: an added name, and
//! both names of a rename between names the engine reads as different ones.
//!
//! A name the plan drops is not asked: the engine refuses to drop a column a
//! kept text holds, and the plan is refused for it by name (DEC-3272.1).

use super::*;
use pbps_dialect::{Binds, KeptText};

#[cfg(test)]
thread_local! {
    /// How many column changes this thread's passes have inspected, for the
    /// test that pins the cost by count and not by time.
    pub(super) static INSPECTED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Refuses each kept text of `declared_table` that binds a name `changes` adds
/// or renames. `changes` are the column changes of this table alone, as
/// `diff_columns` appended them: the caller slices, so no table scans another's.
/// in the columns of `base_table` or of `declared_table`.
/// `kept_base` is `base_table` with the plan's renames applied, the one the
/// constraints are compared against: a text equal there is kept.
pub(super) fn refuse_rebound_texts(
    table: &TableName,
    base_table: &Table,
    kept_base: &Table,
    declared_table: &Table,
    changes: &[Change],
    dialect: &(impl Dialect + ?Sized),
    errs: &mut Vec<DiffError>,
) {
    // A table that keeps no text asks nothing: nothing is built for it.
    if declared_table.checks.is_empty() && declared_table.indexes.is_empty() {
        return;
    }
    #[cfg(test)]
    INSPECTED.with(|n| n.set(n.get() + changes.len()));
    let mut moved: Vec<&str> = Vec::new();
    let mut dropped: Vec<&str> = Vec::new();
    for change in changes {
        let Change::Column(change) = change else {
            continue;
        };
        if let ColumnChange::AddColumn { name, .. } = change {
            moved.push(name.raw());
        } else if let ColumnChange::RenameColumn { from, to, .. } = change {
            // A rename to a name the engine reads as the same one (`a` to `A`)
            // leaves the same column under the same name: nothing moved.
            if dialect.fold_ident(from.raw()) != dialect.fold_ident(to.raw()) {
                moved.extend([from.raw(), to.raw()]);
            }
        } else if let ColumnChange::DropColumn { column, .. } = change {
            dropped.push(column.name.raw());
        }
    }
    // A column dropped and added again under one name (a replaced column,
    // DEC-3544.3) is refused by the drop where a kept text reads it, once.
    // A `Change` holds a name as written; the engine's own folding says whether
    // two spellings are one name (`fold_ident`, as for a rename above).
    moved.retain(|name| {
        !dropped
            .iter()
            .any(|gone| dialect.fold_ident(gone) == dialect.fold_ident(name))
    });
    if moved.is_empty() {
        return;
    }
    let before: Vec<&str> = base_table.columns.keys().map(|c| c.raw()).collect();
    let after: Vec<&str> = declared_table.columns.keys().map(|c| c.raw()).collect();
    let mut ask = |kind: KeptText, name: &pbps_model::ObjectLocalName, text: &str| {
        if let Some(found) = dialect.rebound_by_moved_names(kind, text, &before, &after, &moved) {
            let says = |binds: Binds| match binds {
                Binds::Column => "a column",
                Binds::NotColumn => "not a column",
                Binds::CannotSay => "something the engine cannot say",
            };
            errs.push(DiffError::KeptTextRebound {
                table: table.clone(),
                kind: kind.label(),
                name: name.clone(),
                text: text.to_owned(),
                word: found.word,
                before: says(found.before),
                after: says(found.after),
            });
        }
    };
    for (key, check) in &declared_table.checks {
        if kept_base.checks.get(key) == Some(check) {
            ask(KeptText::Check, key, &check.expression);
        }
    }
    for (key, index) in &declared_table.indexes {
        if kept_base.indexes.get(key) != Some(index) {
            continue;
        }
        if let Some(filter) = &index.filter {
            ask(KeptText::IndexPredicate, key, filter);
        }
        for column in &index.columns {
            if let pbps_model::IndexKey::Expression(text) = &column.key {
                ask(KeptText::IndexKey, key, text);
            }
        }
    }
}
