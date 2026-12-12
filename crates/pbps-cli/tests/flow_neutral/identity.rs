//! Identities: renames, drops and what the identity tree records.

use std::process::{Command, Output};

use crate::demo::{A_TABLE_AND_A_ROLE, Demo, FINDING, ONE_COLUMN, code, stderr, stdout};

#[test]
fn first_run_creates_the_ids_file_and_warns_about_the_empty_baseline() {
    let d = Demo::new("first");
    d.table(ONE_COLUMN);

    let o = d.run(&["plan"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    assert!(
        crate::idtree::exists(&d.dir),
        "the identity tree should be created"
    );
    assert!(
        stderr(&o).contains("the baseline is empty"),
        "an empty baseline must warn loudly, or it reads as a real plan: {}",
        stderr(&o)
    );
    assert!(stdout(&o).contains("create table dbo.t"), "{}", stdout(&o));
}

#[test]
fn an_ambiguous_rename_is_blocked_and_the_exact_command_is_printed() {
    let d = Demo::new("ambig");
    d.table(ONE_COLUMN);
    d.run(&["plan"]);
    d.commit();

    d.table("table: dbo.t\ncolumns:\n  ident: {type: bigint, nullable: false}\n");
    let o = d.run(&["plan"]);

    assert_eq!(
        code(&o),
        FINDING,
        "an ambiguity must exit as a finding, or CI cannot block on it"
    );
    let msg = stderr(&o);
    assert!(
        msg.contains("pbps rename dbo.t.id ident"),
        "the message must contain a copy-pastable command: {msg}"
    );
    assert!(
        msg.contains("pbps drop dbo.t.id"),
        "the drop option must be offered too: {msg}"
    );
}

#[test]
fn recording_the_intent_resolves_the_rename() {
    let d = Demo::new("rename");
    d.table(ONE_COLUMN);
    d.run(&["plan"]);
    d.commit();
    let before = crate::idtree::text(&d.dir);

    d.table("table: dbo.t\ncolumns:\n  ident: {type: bigint, nullable: false}\n");
    assert_eq!(code(&d.run(&["rename", "dbo.t.id", "ident"])), 0);

    let o = d.run(&["plan"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    assert!(
        stdout(&o).contains("rename column id -> ident"),
        "{}",
        stdout(&o)
    );

    // A rename should touch exactly one line of the identity file; that is what
    // makes it reviewable.
    let after = crate::idtree::text(&d.dir);
    let changed = before
        .lines()
        .zip(after.lines())
        .filter(|(a, b)| a != b)
        .count();
    assert_eq!(
        changed, 1,
        "a rename should change exactly one line of the identity file\nbefore:\n{before}\nafter:\n{after}"
    );
}

/// A declaration annotation is loaded before a current CLI decision. When the
/// identity file already contains distinct `old` and `new` identities, the
/// current drop of `old` must not make the retained annotation look like a
/// fresh rename command and block the write.
#[test]
fn dropping_a_reused_source_absorbs_its_stale_annotation_through_the_cli() {
    let d = Demo::new("stale-annotation-drop");
    d.table(
        "table: dbo.t\ncolumns:\n  id: {type: bigint, nullable: false}\n  old: {type: int}\n  new: {type: int}\n",
    );
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();

    d.table(
        "table: dbo.t\ncolumns:\n  id: {type: bigint, nullable: false}\n  new: {type: int, renamed_from: old}\n",
    );
    let o = d.run(&["drop", "dbo.t.old", "--reason", "retired"]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));

    // The annotation remains in YAML until fmt, but the identity write already
    // consumed the reused source. A second plan therefore has no blocker.
    let o = d.run(&["plan"]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
}

/// A current command is a new human decision, not retained provenance. Even
/// when a loaded annotation can rename the same source elsewhere, an occupied
/// command target must be refused without writing that other identity result.
#[test]
fn an_occupied_rename_command_cannot_borrow_a_loaded_annotations_match() {
    let d = Demo::new("occupied-command-beside-annotation");
    d.table(
        "table: dbo.t\ncolumns:\n  id: {type: bigint, nullable: false}\n  old: {type: int}\n  occupied: {type: int}\n",
    );
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();
    let before = crate::idtree::text(&d.dir);

    d.table(
        "table: dbo.t\ncolumns:\n  id: {type: bigint, nullable: false}\n  fresh: {type: int, renamed_from: old}\n  occupied: {type: int}\n",
    );
    let o = d.run(&["rename", "dbo.t.old", "occupied"]);
    assert_eq!(code(&o), FINDING, "{}{}", stdout(&o), stderr(&o));
    assert!(stderr(&o).contains("dbo.t.occupied"), "{}", stderr(&o));
    // The annotation already accounts for the source, so the guidance about
    // it is conditional rather than a second decision to make (#554).
    assert!(
        stderr(&o)
            .contains("unless another rename or a recorded drop already accounts for the source"),
        "{}",
        stderr(&o)
    );
    assert_eq!(
        crate::idtree::text(&d.dir),
        before,
        "a refused command must not record the annotation's different rename"
    );
}

/// #554: an occupied rename target, kept. The source still disappears, and
/// its disposition is a decision of its own: the plan names both decisions,
/// in text and in JSON, and each complete answer converges. Removing the
/// annotation alone still leaves the disappearance unexplained, and nothing a
/// refused attempt does changes the identities.
#[test]
fn keeping_an_occupied_rename_target_still_asks_what_becomes_of_the_source() {
    let columns = |body: &str| {
        format!("table: dbo.t\ncolumns:\n  id: {{type: bigint, nullable: false}}\n{body}")
    };
    let start = |slug: &str| {
        let d = Demo::new(slug);
        d.table(&columns("  old: {type: int}\n  occupied: {type: int}\n"));
        assert_eq!(code(&d.run(&["plan"])), 0);
        d.commit();
        let ids = crate::idtree::text(&d.dir);
        (d, ids)
    };

    // The occupied annotation: both decisions are asked for, in both forms.
    let (d, ids) = start("occupied-keep-source");
    d.table(&columns("  occupied: {type: int, renamed_from: old}\n"));
    let o = d.run(&["plan"]);
    assert_eq!(code(&o), FINDING, "{}{}", stdout(&o), stderr(&o));
    let text = stderr(&o);
    assert!(text.contains("decide what becomes of it"), "{text}");
    assert!(text.contains("--reason"), "{text}");
    let o = d.run(&["plan", "--format", "json"]);
    assert_eq!(code(&o), FINDING);
    let json: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    let ids_of: Vec<&str> = json["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["id"].as_str().unwrap())
        .collect();
    assert!(ids_of.contains(&"identity.rename-target-exists"), "{json}");
    assert!(
        ids_of.contains(&"identity.drop-column-needs-reason"),
        "{json}"
    );
    let occupied = json["findings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["id"] == "identity.rename-target-exists")
        .unwrap();
    assert!(
        occupied["remedy"]
            .as_str()
            .unwrap()
            .contains("decide what becomes of it"),
        "{occupied}"
    );
    assert_eq!(crate::idtree::text(&d.dir), ids);

    // Removing the annotation alone keeps the occupant and answers nothing
    // about the source.
    d.table(&columns("  occupied: {type: int}\n"));
    let o = d.run(&["plan"]);
    assert_eq!(code(&o), FINDING, "{}{}", stdout(&o), stderr(&o));
    assert!(stderr(&o).contains("--reason"), "{}", stderr(&o));
    assert_eq!(crate::idtree::text(&d.dir), ids);

    // Each complete answer converges.
    // 1. Declare the source again.
    d.table(&columns("  old: {type: int}\n  occupied: {type: int}\n"));
    let o = d.run(&["plan"]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    assert_eq!(crate::idtree::text(&d.dir), ids);

    // 2. Record its drop with a reason.
    let (d, _) = start("occupied-keep-drop");
    d.table(&columns("  occupied: {type: int}\n"));
    let o = d.run(&["drop", "dbo.t.old", "--reason", "no longer used"]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    let o = d.run(&["plan"]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));

    // 3. Rename it to a name nothing holds.
    let (d, _) = start("occupied-keep-redirect");
    d.table(&columns(
        "  fresh: {type: int, renamed_from: old}\n  occupied: {type: int}\n",
    ));
    let o = d.run(&["plan"]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
}

/// #1205: the ledger's `operator` is cut to its column, but a tombstone goes
/// into the identity file, which has no column to fit, and is the git audit
/// record of who dropped what. It keeps the whole name.
#[test]
fn a_tombstone_keeps_the_operators_whole_name() {
    let d = Demo::new("drop-wide-operator");
    d.table("table: dbo.t\ncolumns:\n  id: {type: bigint, nullable: false}\n  pii: {type: nvarchar(20)}\n");
    d.run(&["plan"]);
    d.commit();
    let name = format!("{}{}", "a".repeat(200), "\u{1F600}".repeat(10));
    d.git(&["config", "user.name", &name]);
    d.table(ONE_COLUMN);
    let o = d.run(&["drop", "dbo.t.pii", "--reason", "REG-2026-042"]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    let ids: pbps_model::IdsFile = crate::idtree::model(&d.dir);
    let operators: Vec<&str> = ids
        .tombstones
        .values()
        .map(|t| t.operator.as_str())
        .collect();
    assert_eq!(operators, [name.as_str()], "{ids:?}");
}

#[test]
fn deleting_a_column_requires_a_reason_and_leaves_a_tombstone() {
    let d = Demo::new("drop");
    d.table("table: dbo.t\ncolumns:\n  id: {type: bigint, nullable: false}\n  pii: {type: nvarchar(20)}\n");
    d.run(&["plan"]);
    d.commit();

    d.table(ONE_COLUMN);
    let o = d.run(&["plan"]);
    assert_eq!(code(&o), FINDING, "a drop without a reason must be blocked");
    assert!(stderr(&o).contains("--reason"), "{}", stderr(&o));

    assert_eq!(
        code(&d.run(&["drop", "dbo.t.pii", "--reason", "REG-2026-042"])),
        0
    );
    let ids = crate::idtree::text(&d.dir);
    assert!(ids.contains("\"was\""), "a tombstone should be left: {ids}");
    assert!(
        ids.contains("REG-2026-042"),
        "the tombstone must record the reason: {ids}"
    );
    assert!(
        ids.contains(r#""operator": "demo""#),
        "audit identity must come from the project repository, not the caller's cwd: {ids}"
    );
    assert!(
        !std::fs::read_to_string(d.dir.join("schema/dbo.t.yml"))
            .unwrap()
            .contains("pii"),
        "the declarations must not keep a zombie column"
    );

    let o = d.run(&["plan"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    assert!(stdout(&o).contains("destructive"), "{}", stdout(&o));
}

#[test]
fn check_mode_fails_when_the_ids_file_is_stale_and_never_writes() {
    let d = Demo::new("check");
    d.table(ONE_COLUMN);
    d.run(&["plan"]);
    d.commit();

    // A developer added a column without running plan locally.
    d.table(
        "table: dbo.t\ncolumns:\n  id: {type: bigint, nullable: false}\n  extra: {type: int}\n",
    );
    let before = crate::idtree::text(&d.dir);

    let o = d.run(&["plan", "--check"]);
    assert_eq!(code(&o), FINDING);
    assert!(
        stderr(&o).contains("the identity file is out of date"),
        "{}",
        stderr(&o)
    );
    assert_eq!(
        crate::idtree::text(&d.dir),
        before,
        "--check must never write a file"
    );

    // It passes once plan has been run locally.
    assert_eq!(code(&d.run(&["plan"])), 0);
    assert_eq!(code(&d.run(&["plan", "--check"])), 0);
}

/// A jump-version deploy: with an environment several versions behind, a rename
/// must still read as a rename. This is the property the uid matching design
/// exists to protect, checked once more against real files.
#[test]
fn a_rename_survives_across_versions() {
    let d = Demo::new("jump");
    d.table("table: dbo.t\ncolumns:\n  old_name: {type: nvarchar(50)}\n");
    d.run(&["plan"]);
    d.commit();
    let v1 = String::from_utf8(
        Command::new("git")
            .arg("-C")
            .arg(&d.dir)
            .args(["rev-parse", "HEAD"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap()
    .trim()
    .to_owned();

    // v2: the rename.
    d.table("table: dbo.t\ncolumns:\n  new_name: {type: nvarchar(50)}\n");
    d.run(&["rename", "dbo.t.old_name", "new_name"]);
    d.run(&["plan"]);
    d.commit();

    // v3: just a longer column, with no intent at all.
    d.table("table: dbo.t\ncolumns:\n  new_name: {type: nvarchar(200)}\n");
    d.run(&["plan"]);
    d.commit();

    // Compute a plan for an environment stuck at v1.
    let o = d.run(&["plan", "--since", &v1]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let s = stdout(&o);
    assert!(
        s.contains("rename column old_name -> new_name"),
        "across versions a rename must still read as a rename: {s}"
    );
    assert!(
        !s.contains("drop column"),
        "it must never degrade into a data-losing plan: {s}"
    );
}

/// The way a user actually reaches this: two `renamed_from:` annotations name
/// one column. A copy-paste, a bad merge, a half-finished edit.
///
/// `plan` used to succeed. It renamed the real column to whichever annotation
/// the loader reached first and created the other name as a new empty column —
/// so the data answered to a name the author did not choose, and the name they
/// expected held nothing. Nothing said so, at plan or at apply.
///
/// End to end rather than at `resolve` alone, because the failure was one a
/// user meets by editing YAML, and because the message has to name both
/// annotations for them to know which to delete.
#[test]
fn two_renamed_from_annotations_on_one_column_are_refused_by_name() {
    let d = Demo::new("twoclaims");
    d.table("table: dbo.t\ncolumns:\n  id: {type: int, nullable: false}\n  old: {type: int}\n");
    assert_eq!(code(&d.run(&["plan"])), 0);
    let original_ids = crate::idtree::text(&d.dir);
    d.commit();

    d.table(
        "table: dbo.t\ncolumns:\n  id: {type: int, nullable: false}\n  \
         aaa: {type: int, renamed_from: old}\n  zzz: {type: int, renamed_from: old}\n",
    );

    let o = d.run(&["plan"]);
    assert_ne!(
        code(&o),
        0,
        "a contested rename must not plan: {}",
        stdout(&o)
    );
    let text = format!("{}{}", stdout(&o), stderr(&o));
    assert!(
        text.contains("rename column dbo.t.old -> dbo.t.aaa")
            && text.contains("rename column dbo.t.old -> dbo.t.zzz"),
        "the message must name both annotations, or there is nothing to go and \
         delete: {text}"
    );

    // And the plan really is refused, not merely reported: the ids file must
    // not have taken a side.
    let ids = crate::idtree::text(&d.dir);
    // Opaque random IDs can contain the annotation names as substrings.
    // Equality checks that no identity or name was changed by the refusal.
    assert_eq!(
        ids, original_ids,
        "a refused plan must not rewrite identities"
    );

    let json = d.run(&["plan", "--format", "json"]);
    assert_eq!(code(&json), FINDING, "{}", stderr(&json));
    let value: serde_json::Value = serde_json::from_str(&stdout(&json)).unwrap();
    assert_eq!(value["command"], "plan");
    let finding = value["findings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["id"] == "identity.conflicting-rename-intents")
        .unwrap();
    assert_eq!(finding["severity"], "error");
    assert!(
        finding["message"]
            .as_str()
            .unwrap()
            .contains("rename column dbo.t.old -> dbo.t.aaa")
    );
    assert!(finding["remedy"].as_str().unwrap().contains("renamed_from"));

    // Deleting one of them is the whole remedy.
    d.table(
        "table: dbo.t\ncolumns:\n  id: {type: int, nullable: false}\n  \
         aaa: {type: int, renamed_from: old}\n  zzz: {type: int}\n",
    );
    let o = d.run(&["plan"]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
}

#[test]
fn a_command_typo_reports_the_rename_without_inventing_an_annotation() {
    let d = Demo::new("intent-source-command");
    d.table("table: dbo.t\ncolumns:\n  id: {type: int}\n  old: {type: int}\n");
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();
    let before = crate::idtree::snapshot(&d.dir);
    // The command refuses a name nothing holds before anything is written, as the typed
    // `rename.unknown` (DEC-3325.6): it names what is missing and calls it a probable typo.
    for (args, expected) in [
        (
            vec!["rename", "dbo.t.nosuch", "zzz"],
            "there is no column `dbo.t.nosuch`",
        ),
        (
            vec!["rename-table", "dbo.nosuch", "dbo.zzz"],
            "there is no table `dbo.nosuch`",
        ),
        (
            vec!["rename-role", "nosuch", "zzz"],
            "there is no role `nosuch`",
        ),
    ] {
        let o = d.run(&args);
        assert_eq!(code(&o), FINDING, "{}", stderr(&o));
        let text = stderr(&o);
        assert!(text.contains(expected), "{text}");
        assert!(!text.contains("renamed_from"), "{text}");
        assert!(text.contains("likely a typo"), "{text}");
        assert_eq!(crate::idtree::snapshot(&d.dir), before);
    }
}

/// `pbps rename` from a name the declarations have only just added onto one
/// already identified renames nothing: the source is new, not vacated. It
/// used to report success, write the ids for the addition, and leave the
/// rename undone (#973). Now it is reported, and nothing is written.
#[test]
fn a_rename_from_a_newly_declared_name_onto_an_identified_one_writes_nothing() {
    let d = Demo::new("rename-from-new-name");
    d.table("table: dbo.b\ncolumns:\n  id: {type: int}\n  kept: {type: int}\n");
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();
    let before = crate::idtree::snapshot(&d.dir);
    d.table(
        "table: dbo.b\ncolumns:\n  id: {type: int}\n  kept: {type: int}\n  fresh: {type: int}\n",
    );
    d.table("table: dbo.a\ncolumns:\n  id: {type: int}\n");
    for (args, expected) in [
        (
            vec!["rename", "dbo.b.fresh", "kept"],
            "rename column dbo.b.fresh -> dbo.b.kept",
        ),
        (
            vec!["rename-table", "dbo.a", "dbo.b"],
            "rename table dbo.a -> dbo.b",
        ),
    ] {
        let o = d.run(&args);
        assert_eq!(code(&o), FINDING, "{args:?}: {}", stderr(&o));
        assert!(stderr(&o).contains(expected), "{}", stderr(&o));
        assert_eq!(crate::idtree::snapshot(&d.dir), before, "{args:?}");
    }
}

#[test]
fn annotation_and_command_conflicts_name_operations_without_claiming_two_annotations() {
    let d = Demo::new("intent-source-conflict");
    d.table("table: dbo.t\ncolumns:\n  old: {type: int}\n");
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();
    let before = crate::idtree::snapshot(&d.dir);
    d.table("table: dbo.t\ncolumns:\n  aaa: {type: int, renamed_from: old}\n  zzz: {type: int}\n");
    let o = d.run(&["rename", "dbo.t.old", "zzz"]);
    assert_eq!(code(&o), FINDING, "{}", stderr(&o));
    let text = stderr(&o);
    assert!(
        text.contains("rename column dbo.t.old -> dbo.t.aaa"),
        "{text}"
    );
    assert!(
        text.contains("rename column dbo.t.old -> dbo.t.zzz"),
        "{text}"
    );
    assert!(!text.contains("zzz renamed_from"), "{text}");
    assert_eq!(crate::idtree::snapshot(&d.dir), before);
    // Correcting the command to agree with the annotation is a valid intent.
    let o = d.run(&["rename", "dbo.t.old", "aaa"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
}

#[test]
fn derived_column_conflicts_are_conditional_in_plan_text_and_json_without_recording_a_winner() {
    let d = Demo::new("provisional-blockers");
    d.table("table: dbo.old\ncolumns:\n  x: {type: int}\n");
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();
    let ids = crate::idtree::snapshot(&d.dir);
    d.table("table: dbo.a\nrenamed_from: dbo.old\ncolumns:\n  p: {type: int, renamed_from: x}\n  q: {type: int, renamed_from: x}\n");
    let b = d.dir.join("schema/dbo.z.yml");
    std::fs::write(
        &b,
        "table: dbo.b\nrenamed_from: dbo.old\ncolumns:\n  y: {type: int}\n",
    )
    .unwrap();
    let out = d.run(&["plan", "--no-input"]);
    assert_eq!(code(&out), FINDING, "{}{}", stdout(&out), stderr(&out));
    let text = stderr(&out);
    assert!(text.contains("2 change(s)"), "{text}");
    assert!(
        text.contains("if dbo.old -> dbo.a is what you meant"),
        "{text}"
    );
    assert!(
        text.contains("dbo.a.p") && text.contains("dbo.a.q"),
        "{text}"
    );
    let out = d.run(&["plan", "--format", "json"]);
    assert_eq!(code(&out), FINDING);
    let json: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
    let findings = json["findings"].as_array().unwrap();
    assert_eq!(findings.len(), 2, "{json}");
    assert!(
        findings
            .iter()
            .all(|f| f["id"] == "identity.conflicting-rename-intents")
    );
    assert!(
        !findings[0]["message"]
            .as_str()
            .unwrap()
            .contains("provisional")
    );
    assert!(
        findings[1]["message"]
            .as_str()
            .unwrap()
            .contains("provisional table identity")
    );
    assert_eq!(crate::idtree::snapshot(&d.dir), ids);

    // The same column contradiction is unconditional once the table identity
    // is no longer contested. Fixing both contradictions finally records it.
    std::fs::write(&b, "table: dbo.b\ncolumns:\n  y: {type: int}\n").unwrap();
    let out = d.run(&["plan", "--format", "json"]);
    assert_eq!(code(&out), FINDING);
    let json: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
    assert_eq!(json["findings"].as_array().unwrap().len(), 1);
    assert!(
        !json["findings"][0]["message"]
            .as_str()
            .unwrap()
            .contains("provisional")
    );
    assert_eq!(crate::idtree::snapshot(&d.dir), ids);
    d.table("table: dbo.a\nrenamed_from: dbo.old\ncolumns:\n  p: {type: int, renamed_from: x}\n  q: {type: int}\n");
    let out = d.run(&["plan", "--no-input"]);
    assert_eq!(code(&out), 0, "{}{}", stdout(&out), stderr(&out));
}

/// The split of side effects in SPEC §6.2: plan absorbs the annotation into the
/// ids file but never touches the YAML; stripping the now-redundant line is
/// fmt's job, and fmt must not strip one whose fact is not absorbed yet.
#[test]
fn fmt_strips_a_renamed_from_only_after_plan_absorbs_it() {
    let d = Demo::new("strip");
    d.table("table: dbo.t\ncolumns:\n  old_name: {type: nvarchar(50)}\n");
    d.run(&["plan"]);
    d.commit();

    let annotated = "table: dbo.t\n\ncolumns:\n  new_name:\n    type: nvarchar(50)\n    renamed_from: old_name\n";
    d.table(annotated);

    // The intent is still pending: fmt must keep the annotation, or the rename
    // would silently degrade into an ambiguity at the next plan.
    assert_eq!(code(&d.run(&["fmt"])), 0);
    let kept = std::fs::read_to_string(d.dir.join("schema/dbo.t.yml")).unwrap();
    assert!(
        kept.contains("renamed_from: old_name"),
        "a pending annotation must survive fmt: {kept}"
    );

    let o = d.run(&["plan"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    assert!(
        std::fs::read_to_string(d.dir.join("schema/dbo.t.yml"))
            .unwrap()
            .contains("renamed_from"),
        "plan must never rewrite the user's YAML"
    );

    // Absorbed now: fmt reports the file as non-canonical, then strips it.
    assert_eq!(code(&d.run(&["fmt", "--check"])), FINDING);
    assert_eq!(code(&d.run(&["fmt"])), 0);
    let stripped = std::fs::read_to_string(d.dir.join("schema/dbo.t.yml")).unwrap();
    assert!(
        !stripped.contains("renamed_from"),
        "an absorbed annotation is redundant and must be stripped: {stripped}"
    );
    assert!(stripped.contains("new_name"), "{stripped}");

    // The stripped file still plans cleanly — the fact lives in the ids file.
    assert_eq!(code(&d.run(&["plan", "--check"])), 0);
}

/// #404: a table's `renamed_from` names another file's table, so `fmt` has to
/// judge it against every file. After an applied `dbo.old -> dbo.new`, a new
/// `dbo.old` declared in another file makes the annotation redundant. `plan`
/// said so and asked for `fmt`, and a per-file `fmt` then kept the line for
/// ever.
#[test]
fn fmt_strips_a_table_rename_whose_source_name_another_file_reuses() {
    let d = Demo::new("reused_source");
    let old = |cols: &str| format!("table: dbo.old\ncolumns:\n{cols}");
    std::fs::write(d.dir.join("schema/dbo.old.yml"), old("  id: {type: int}\n")).unwrap();
    d.run(&["plan"]);
    d.commit();

    // The rename, absorbed into the ids file by plan.
    let renamed = d.dir.join("schema/dbo.old.yml");
    std::fs::write(
        &renamed,
        "table: dbo.new\nrenamed_from: dbo.old\ncolumns:\n  id: {type: int}\n",
    )
    .unwrap();
    let o = d.run(&["plan"]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    d.commit();

    // A fresh table under the vacated name, in a file of its own.
    std::fs::write(
        d.dir.join("schema/dbo.fresh.yml"),
        old("  code: {type: int}\n"),
    )
    .unwrap();
    let o = d.run(&["plan", "--format", "json"]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    assert!(
        stdout(&o).contains("fmt.redundant-annotation"),
        "the premise: plan calls the annotation redundant: {}",
        stdout(&o)
    );

    let o = d.run(&["fmt", "--format", "json"]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    assert!(
        stdout(&o).contains("fmt.annotation-dropped") && stdout(&o).contains("dbo.old"),
        "{}",
        stdout(&o)
    );
    let after = std::fs::read_to_string(&renamed).unwrap();
    assert!(!after.contains("renamed_from"), "{after}");

    // And the loop closes: plan no longer asks for fmt.
    let o = d.run(&["plan", "--format", "json"]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    assert!(
        !stdout(&o).contains("fmt.redundant-annotation"),
        "{}",
        stdout(&o)
    );
}

/// The negative: with the project-wide view, a table rename that `plan` has
/// not absorbed yet is still pending, and `fmt` keeps its annotation.
#[test]
fn fmt_keeps_a_table_rename_plan_has_not_absorbed_yet() {
    let d = Demo::new("pending_table_rename");
    std::fs::write(
        d.dir.join("schema/dbo.old.yml"),
        "table: dbo.old\ncolumns:\n  id: {type: int}\n",
    )
    .unwrap();
    d.run(&["plan"]);
    d.commit();
    std::fs::remove_file(d.dir.join("schema/dbo.old.yml")).unwrap();
    let renamed = d.dir.join("schema/dbo.new.yml");
    std::fs::write(
        &renamed,
        "table: dbo.new\nrenamed_from: dbo.old\ncolumns:\n  id: {type: int}\n",
    )
    .unwrap();
    assert_eq!(code(&d.run(&["fmt"])), 0);
    assert!(
        std::fs::read_to_string(&renamed)
            .unwrap()
            .contains("renamed_from: dbo.old")
    );
}

/// SPEC §5.3: two branches each add a same-named column, each hands out its own
/// uid, and git auto-merges the two lines cleanly. validate is the only thing
/// that can catch the result.
#[test]
fn validate_rejects_one_name_mapped_to_two_uids() {
    let d = Demo::new("dupuid");
    d.table(ONE_COLUMN);
    d.run(&["plan"]);
    assert_eq!(code(&d.run(&["validate"])), 0);

    // Simulate the auto-merge: a second uid pointing at the same column name.
    let file = d.ids_dir().join("dbo.t.json");
    let text = std::fs::read_to_string(&file).unwrap();
    let text = text.replacen(
        "    \"_end\": true",
        "    \"c_zzzzzz\": \"id\",\n\n    \"_end\": true",
        1,
    );
    std::fs::write(&file, text).unwrap();

    let o = d.run(&["validate"]);
    assert_eq!(
        code(&o),
        FINDING,
        "a scrambled identity file must fail validate"
    );
    let msg = stderr(&o);
    assert!(
        msg.contains("both point at"),
        "the duplicate must be named: {msg}"
    );
    assert!(
        msg.contains("decide which uid survives"),
        "the user must be told the remedy, since no algorithm can pick: {msg}"
    );
}

/// The identity file is committed text, and when it does not decode serde
/// repeats what it stopped at: here an unknown field, which is the file's own
/// spelling. A line break in it must not start a line of the refusal, and an
/// escape sequence must not rewrite the ones before it, in the working tree
/// and in the revision the baseline is read from (DEC-2032.1, #2035).
#[test]
fn an_identity_file_that_does_not_decode_is_refused_with_its_text_escaped() {
    let d = Demo::new("idsescaped");
    d.table(ONE_COLUMN);
    assert_eq!(code(&d.run(&["plan"])), 0);
    let good = crate::idtree::text(&d.dir);
    let field = "x\n\u{1b}[31mred\r\u{202e}";
    let shown = "x\\n\\u{1b}[31mred\\r\\u{202e}";
    let hostile = serde_json::to_string(&serde_json::json!({"format": 1, field: 1})).unwrap();
    let assert_one_line = |o: &Output, what: &str, expected: &str| {
        assert_eq!(code(o), 1, "{what}: {}", stderr(o));
        let e = stderr(o);
        let body = e.strip_suffix('\n').unwrap_or(&e);
        assert!(!body.chars().any(char::is_control), "{what}: {e:?}");
        assert!(body.starts_with("error: "), "{what}: {e:?}");
        assert!(body.contains(expected), "{what}: {e:?}");
        assert!(
            body.contains(&format!("unknown field `{shown}`")),
            "{what}: {e:?}"
        );
    };

    // The working tree's file.
    crate::idtree::write_raw(&d.dir, "dbo.t.json", &hostile);
    assert_one_line(
        &d.run(&["plan"]),
        "working tree",
        "is not a valid identity file: ",
    );

    // The revision the baseline reads.
    d.commit();
    crate::idtree::restore(&d.dir, good.as_bytes());
    assert_one_line(
        &d.run(&["plan"]),
        "baseline revision",
        "the identity tree at `HEAD` is inconsistent: ",
    );

    // Negative: the same project plans once the file decodes in both places.
    d.commit();
    assert_eq!(code(&d.run(&["plan"])), 0);
}

/// With no terminal — every CI run — the behaviour of SPEC 6.4 is unchanged, and
/// `--no-input` must not change it either. The flag declines a prompt; it can
/// never answer one (SPEC 14.3).
#[test]
fn without_a_terminal_nothing_is_asked_and_no_input_changes_nothing() {
    let d = Demo::new("noinput");
    d.table("table: dbo.t\ncolumns:\n  customer_name: {type: nvarchar(50)}\n");
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();
    let before = crate::idtree::text(&d.dir);
    d.table("table: dbo.t\ncolumns:\n  full_name: {type: nvarchar(50)}\n");

    for args in [&["plan"][..], &["--no-input", "plan"][..]] {
        let o = d.run(args);
        assert_eq!(code(&o), FINDING, "{args:?}: {}", stderr(&o));
        assert!(
            stderr(&o).contains("pbps rename dbo.t.customer_name full_name"),
            "{args:?}: {}",
            stderr(&o)
        );
        assert_eq!(
            crate::idtree::text(&d.dir),
            before,
            "{args:?}: an unanswered question must record nothing"
        );
    }
}

/// A rename answers for the old name and the changes that follow it in the
/// same plan for the new one; counted as they come, one table read as two
/// in the summary line and in the JSON count. Here the renamed table also
/// gains a column.
#[test]
fn a_renamed_table_that_also_changes_counts_once() {
    let d = Demo::new("renamecount");
    d.table(ONE_COLUMN);
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();
    d.table(
        "table: dbo.u\nrenamed_from: dbo.t\ncolumns:\n  id: {type: bigint, nullable: false}\n  extra: {type: int}\n",
    );

    let o = d.run(&["plan"]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    assert!(
        stdout(&o).contains("rename table dbo.t -> dbo.u"),
        "{}",
        stdout(&o)
    );
    assert!(
        stdout(&o).contains("2 change(s) across 1 table(s)"),
        "{}",
        stdout(&o)
    );
    let o = d.run(&["plan", "--format", "json"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(v["data"]["changes"], 2, "{v}");
    assert_eq!(v["data"]["tables"], 1, "{v}");
}

/// The same shape for a role: `RenameRole` answers for the old name, the
/// `Grant` that widens it in the same plan for the new one.
#[test]
fn a_renamed_role_whose_grants_also_change_counts_once() {
    let d = Demo::new("rolerenamecount");
    d.files(&A_TABLE_AND_A_ROLE);
    assert_eq!(code(&d.run(&["plan"])), 0);
    d.commit();

    d.files(&[(
        "app_reader.role.yml",
        "role: reader\ngrants:\n  dbo.customer: [select, insert]\n",
    )]);
    assert_eq!(code(&d.run(&["rename-role", "app_reader", "reader"])), 0);

    let o = d.run(&["plan"]);
    assert_eq!(code(&o), 0, "{}{}", stdout(&o), stderr(&o));
    assert!(
        stdout(&o).contains("rename role app_reader -> reader"),
        "{}",
        stdout(&o)
    );
    assert!(
        stdout(&o).contains("2 change(s) across 1 role(s)"),
        "{}",
        stdout(&o)
    );
    let o = d.run(&["plan", "--format", "json"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(v["data"]["changes"], 2, "{v}");
    assert_eq!(v["data"]["roles"], 1, "{v}");
}

/// The identity file escaped serialization the same way the declarations did,
/// one line below the fix for them.
#[test]
fn plan_json_emits_an_envelope_when_the_identity_file_is_unreadable() {
    let d = Demo::new("planids");
    d.table(ONE_COLUMN);
    crate::idtree::write_raw(&d.dir, "dbo.t.json", "{ this is not json");

    let o = d.run(&["plan", "--check", "--format", "json"]);
    assert_eq!(code(&o), 1, "{}", stderr(&o));
    let v: serde_json::Value = serde_json::from_str(&stdout(&o))
        .unwrap_or_else(|e| panic!("stdout was not JSON ({e}): {}", stdout(&o)));
    assert_eq!(v["command"], "plan");
    assert_eq!(v["result"], "unanswerable");
    assert_eq!(v["findings"][0]["id"], "identity.unreadable");
    assert!(
        v["findings"][0]["location"]["file"]
            .as_str()
            .unwrap()
            .ends_with(".pbps/ids"),
        "{v}"
    );
}

/// A role rename is a question only its author can answer, and the answer is
/// recorded the way a table rename is — never as drop + add, which would lose
/// the role's members.
#[test]
fn renaming_a_role_needs_intent_and_rename_role_records_it() {
    let d = Demo::new("rolerename");
    d.files(&A_TABLE_AND_A_ROLE);
    assert_eq!(code(&d.run(&["plan"])), 0);
    let uid_before = {
        let ids: serde_json::Value = serde_json::to_value(crate::idtree::model(&d.dir)).unwrap();
        ids["roles"]
            .as_object()
            .unwrap()
            .iter()
            .find(|(_, v)| *v == "app_reader")
            .map(|(k, _)| k.clone())
            .unwrap()
    };
    d.commit();

    d.files(&[(
        "app_reader.role.yml",
        "role: reader\ngrants:\n  dbo.customer: [select]\n",
    )]);
    let o = d.run(&["plan", "--check"]);
    assert_eq!(code(&o), FINDING, "{}{}", stdout(&o), stderr(&o));
    assert!(
        stderr(&o).contains("pbps rename-role app_reader reader"),
        "{}",
        stderr(&o)
    );

    let o = d.run(&["rename-role", "app_reader", "reader"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let o = d.run(&["plan"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    assert!(
        stdout(&o).contains("rename role app_reader -> reader"),
        "{}",
        stdout(&o)
    );
    // Gated like any rename: the old name is gone, and a module or an
    // application asking `IS_ROLEMEMBER('app_reader')` breaks on the spot.
    assert!(stdout(&o).contains("--allow rename"), "{}", stdout(&o));
    let ids: serde_json::Value = serde_json::to_value(crate::idtree::model(&d.dir)).unwrap();
    assert_eq!(
        ids["roles"][&uid_before], "reader",
        "the uid survives: {ids}"
    );

    // The other answer: a drop, which needs a reason and leaves a tombstone.
    // Committed first, so the baseline knows the role by its new name.
    d.commit();
    std::fs::remove_file(d.dir.join("schema").join("app_reader.role.yml")).unwrap();
    let o = d.run(&["plan", "--check"]);
    assert_eq!(code(&o), FINDING);
    assert!(stderr(&o).contains("drop-role reader"), "{}", stderr(&o));
    let o = d.run(&["drop-role", "reader", "--reason", "SEC-9 retired"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    let o = d.run(&["plan"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    assert!(stdout(&o).contains("drop role reader"), "{}", stdout(&o));
    assert!(stdout(&o).contains("--allow revoke"), "{}", stdout(&o));
    let ids = crate::idtree::text(&d.dir);
    assert!(ids.contains("SEC-9 retired"), "{ids}");
}

#[test]
#[cfg(unix)]
fn forced_pull_distinguishes_dangling_identity_links_from_absent_history() {
    let d = Demo::new("pull-ids-dangling-link");
    d.table(ONE_COLUMN);
    let initialized = d.run(&["plan"]);
    assert_eq!(code(&initialized), 0, "{}", stderr(&initialized));
    // The tree directory is a link to history that then goes away.
    let target = d.dir.join("ids-history");
    std::fs::rename(d.ids_dir(), &target).unwrap();
    std::os::unix::fs::symlink("../ids-history", d.ids_dir()).unwrap();
    d.commit();
    std::fs::remove_dir_all(&target).unwrap();

    let args = [
        "pull",
        "--force",
        "--db",
        "Server=127.0.0.1,1;Database=missing",
    ];
    let refused = d.run(&args);
    assert_eq!(code(&refused), 1);
    let error = stderr(&refused);
    assert!(error.contains("is not a directory"), "{error}");
    assert!(
        error.contains("restore the identity files from git"),
        "{error}"
    );
    assert!(!error.contains("cannot connect"), "{error}");
    assert_eq!(
        std::fs::read_link(d.ids_dir()).unwrap(),
        std::path::Path::new("../ids-history")
    );
    assert!(!target.exists());
    assert_eq!(
        std::fs::read_to_string(d.dir.join("schema/dbo.t.yml")).unwrap(),
        ONE_COLUMN
    );

    // A genuinely absent entry still reaches the connection for new adoption.
    std::fs::remove_file(d.ids_dir()).unwrap();
    let absent = d.run(&args);
    assert_eq!(code(&absent), 1);
    let error = stderr(&absent);
    assert!(error.contains("cannot connect"), "{error}");
    assert!(!error.contains("is not a directory"), "{error}");
    assert!(!d.ids_dir().exists());
}
