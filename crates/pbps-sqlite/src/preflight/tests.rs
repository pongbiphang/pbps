//! The checks before a plan runs, against a real SQLite.

use pbps_db::sqlite::Connection;
use pbps_model::{ChangeSet, PlannedChange};

use super::{
    Verdict, before_apply, connection_problems, floor_notes, library_lines, refusal, verdict_for,
};
use crate::Version;
use crate::emit::Form;
use crate::emit::tests::versions::{add_column_change, forms, rename_column};
use crate::state::ensure_tables;
use crate::tests::Fresh;

fn plan(changes: impl IntoIterator<Item = pbps_model::Change>) -> ChangeSet {
    ChangeSet {
        changes: changes.into_iter().map(PlannedChange::new).collect(),
    }
}

fn text(c: &Connection, sql: &str) -> String {
    c.query(sql, &[]).expect("query")[0]
        .text(0)
        .expect("text")
        .to_owned()
}

#[test]
fn a_connection_as_this_tool_opens_it_has_no_problems() {
    for mut fresh in [Fresh::memory(), Fresh::file()] {
        assert_eq!(
            connection_problems(fresh.connection()).expect("asked"),
            Vec::<String>::new()
        );
    }
}

#[test]
fn each_setting_on_the_wrong_value_is_one_line_naming_it_and_the_right_value_is_clean() {
    // (the pragma, the wrong value, the right value)
    for (pragma, wrong, right) in [
        ("foreign_keys", 0, 1),
        ("legacy_alter_table", 1, 0),
        ("ignore_check_constraints", 1, 0),
        ("defer_foreign_keys", 1, 0),
        ("query_only", 1, 0),
        ("writable_schema", 1, 0),
    ] {
        let mut fresh = Fresh::memory();
        let c = fresh.connection();
        c.execute_batch(&format!("PRAGMA {pragma} = {wrong}"))
            .expect("set");
        let found = connection_problems(c).expect("asked");
        assert_eq!(found.len(), 1, "{pragma}: {found:?}");
        assert!(
            found[0].contains(&format!("`PRAGMA {pragma}`")),
            "{found:?}"
        );
        assert!(found[0].contains(&format!("reads {wrong}")), "{found:?}");
        // Negative: put back, it is clean, so the line is about the setting.
        c.execute_batch(&format!("PRAGMA {pragma} = {right}"))
            .expect("restored");
        assert!(
            connection_problems(c).expect("asked").is_empty(),
            "{pragma}"
        );
    }
}

#[test]
fn legacy_alter_table_is_refused_because_a_rename_then_breaks_a_view_without_an_error() {
    let rename = |legacy: &str| {
        let mut fresh = Fresh::memory();
        let c = fresh.connection();
        c.execute_batch(&format!(
            "PRAGMA legacy_alter_table = {legacy}; CREATE TABLE t(a); \
             CREATE VIEW v AS SELECT a FROM t; ALTER TABLE t RENAME TO t2"
        ))
        .expect("every statement succeeds");
        c.query("SELECT * FROM v", &[])
    };
    assert!(rename("OFF").is_ok(), "the view follows the rename");
    let broken = rename("ON").expect_err("the view now names a table that is gone");
    assert!(broken.to_string().contains("no such table"), "{broken}");
}

#[test]
fn the_form_of_each_in_place_change_is_named_and_every_other_change_has_none() {
    let mut all = forms();
    all.push((Form::RenameColumn, rename_column()));
    for (form, change) in &all {
        assert_eq!(Form::of(change), Some(*form), "{form:?}");
    }
    // Negative: adding a column is written in place and needs no newer form.
    let add = add_column_change();
    assert_eq!(Form::of(&add), None);
}

#[test]
fn a_library_older_than_a_forms_arrival_is_one_line_naming_the_form_and_both_versions() {
    let mut all = forms();
    all.push((Form::RenameColumn, rename_column()));
    for (form, change) in all {
        let changes = plan([change]);
        let before = Version::new(form.arrival().major, form.arrival().minor - 1, 0);
        let found = library_lines(before, &changes);
        // The reader's own floor is below every form's, and below this one.
        let found: Vec<_> = found
            .into_iter()
            .filter(|line| !line.contains("PRAGMA table_list"))
            .collect();
        assert_eq!(found.len(), 1, "{form:?}: {found:?}");
        assert!(found[0].contains(form.words()), "{found:?}");
        assert!(found[0].contains(&form.arrival().to_string()), "{found:?}");
        assert!(found[0].contains(&before.to_string()), "{found:?}");
        // At the arrival it is clean, but for the reader's own floor.
        let at: Vec<_> = library_lines(form.arrival(), &changes)
            .into_iter()
            .filter(|line| !line.contains("PRAGMA table_list"))
            .collect();
        assert!(at.is_empty(), "{form:?}: {at:?}");
    }
}

#[test]
fn a_form_used_twice_is_one_line_and_a_plan_with_no_form_asks_nothing_of_the_library() {
    let (_, change) = forms().remove(1);
    let twice = plan([change.clone(), change]);
    assert_eq!(library_lines(Version::new(3, 40, 0), &twice).len(), 1);
    // Negative: no in-place form, so only the reader's floor can speak.
    let none = plan([add_column_change()]);
    assert!(library_lines(Version::new(3, 40, 0), &none).is_empty());
    assert!(library_lines(Version::new(3, 0, 0), &none)[0].contains("PRAGMA table_list"));
}

#[test]
fn the_linked_library_takes_every_form() {
    // Cannot fail with the bundled library (DEC-2950.4): that is the point.
    let mut fresh = Fresh::memory();
    let all: Vec<_> = forms().into_iter().map(|(_, change)| change).collect();
    let found = super::library_problems(fresh.connection(), &plan(all)).expect("asked");
    assert!(found.is_empty(), "{found:?}");
}

#[test]
fn the_floor_is_a_note_below_the_library_and_nothing_at_or_above_it() {
    let library = Version::new(3, 54, 1);
    let below = floor_notes(library, Version::new(3, 35, 0));
    assert_eq!(below.len(), 1);
    assert!(
        below[0].contains("3.54.1") && below[0].contains("3.35.0"),
        "{below:?}"
    );
    assert!(floor_notes(library, library).is_empty());
    assert!(floor_notes(library, Version::new(3, 60, 0)).is_empty());
}

#[test]
fn before_apply_gathers_every_check_and_a_clean_database_has_only_the_floor_note() {
    let mut fresh = Fresh::file();
    let floor = Version::new(3, 35, 0);
    let c = fresh.connection();
    let clean = before_apply(c, &plan([]), floor).expect("asked");
    assert!(clean.problems.is_empty(), "{clean:?}");
    assert_eq!(clean.notes.len(), 1, "{clean:?}");
    // At the library's own version there is nothing to note.
    let current = before_apply(c, &plan([]), c.version().expect("version")).expect("asked");
    assert_eq!(current, Verdict::default());

    // A wrong setting and a trigger on a ledger table are both found, once each.
    ensure_tables(c).expect("a ledger");
    c.execute_batch(
        "PRAGMA legacy_alter_table = ON; \
         CREATE TRIGGER mute BEFORE INSERT ON __pbps_state BEGIN SELECT RAISE(IGNORE); END",
    )
    .expect("damage");
    let found = before_apply(c, &plan([]), floor).expect("asked");
    assert_eq!(found.problems.len(), 2, "{found:?}");
    assert!(
        found.problems[0].contains("legacy_alter_table"),
        "{found:?}"
    );
    assert!(
        found.problems[1].contains("`mute` is a trigger"),
        "{found:?}"
    );
}

#[test]
fn the_refusal_carries_each_line_and_says_nothing_was_changed() {
    let lines = vec!["first".to_owned(), "second".to_owned()];
    let text = refusal(&lines);
    assert!(text.starts_with("first;\nsecond."), "{text}");
    assert!(text.contains("Nothing was changed"), "{text}");
}

#[test]
fn an_older_library_is_told_what_the_plan_needs_and_the_note_follows_it() {
    let mut fresh = Fresh::file();
    let (_, check) = forms().remove(3);
    let floor = Version::new(3, 35, 0);
    let c = fresh.connection();
    let old = verdict_for(c, Version::new(3, 40, 0), &plan([check.clone()]), floor).expect("asked");
    assert_eq!(old.problems.len(), 1, "{old:?}");
    assert!(
        old.problems[0].contains("adding a check constraint"),
        "{old:?}"
    );
    assert!(old.notes[0].contains("3.40.0"), "{old:?}");
    // Negative: the same plan on a library that has the form.
    let new = verdict_for(c, Version::new(3, 54, 1), &plan([check]), floor).expect("asked");
    assert!(new.problems.is_empty(), "{new:?}");
}

/// Without a journal a rollback is not reliable, and an apply rests on one.
#[test]
fn a_connection_with_the_journal_off_is_refused() {
    let mut fresh = Fresh::file();
    let c = fresh.connection();
    c.execute_batch("CREATE TABLE app(a)").expect("a table");
    assert_eq!(text(c, "PRAGMA journal_mode = OFF"), "off");
    let found = connection_problems(c).expect("asked");
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(
        found[0].contains("`PRAGMA journal_mode` reads off"),
        "{found:?}"
    );
    // Negative: with the journal back, nothing refuses.
    assert_eq!(text(c, "PRAGMA journal_mode = DELETE"), "delete");
    assert_eq!(connection_problems(c).expect("asked"), Vec::<String>::new());
}
