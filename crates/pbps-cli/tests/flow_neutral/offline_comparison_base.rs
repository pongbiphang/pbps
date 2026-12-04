//! What an offline `plan` says it compared against (#2603).

use super::*;

fn succeeds(output: Output) -> Output {
    assert_eq!(code(&output), 0, "{}{}", stdout(&output), stderr(&output));
    output
}

#[test]
fn offline_plan_comparison_base_is_named_with_deployment_alternatives() {
    let d = Demo::new("offline-base2603");
    d.table(ONE_COLUMN);
    succeeds(d.run(&["plan", "--no-dev"]));
    d.commit();
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .arg("-C")
            .arg(&d.root)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", stderr(&out));
        stdout(&out).trim().to_owned()
    };
    let base = git(&["rev-parse", "HEAD"]);
    let out = succeeds(d.run(&["plan", "--no-dev"]));
    assert!(
        stdout(&out).contains(&format!("No changes against HEAD ({}).", &base[..7])),
        "{}",
        stdout(&out)
    );
    // Move HEAD without changing the schema: --since must show the requested
    // older commit, rather than whichever commit is current when rendered.
    std::fs::write(d.root.join("notes.txt"), "later commit\n").unwrap();
    d.commit();
    let since = &base[..12];
    for args in [
        vec!["plan", "--no-dev"],
        vec!["plan", "--no-dev", "--since", since],
    ] {
        let out = succeeds(d.run(&args));
        let text = stdout(&out);
        let (label, sha) = if args.len() > 2 {
            (since.to_owned(), base.clone())
        } else {
            ("HEAD".into(), git(&["rev-parse", "HEAD"]))
        };
        assert!(
            text.contains(&format!("No changes against {label} ({}).", &sha[..7])),
            "{text}"
        );
        for needed in [
            "A deployed environment may be behind",
            "--since <commit>",
            "plan --db",
            "plan --env",
        ] {
            assert!(text.contains(needed), "{needed}: {text}");
        }
        let mut json_args = args.clone();
        json_args.extend(["--format", "json"]);
        let value: serde_json::Value =
            serde_json::from_str(&stdout(&succeeds(d.run(&json_args)))).unwrap();
        assert_eq!(
            value["data"],
            serde_json::json!({
                "baseline": format!("git {label} (1 objects)"),
                "changes": 0, "tables": 0, "modules": 0, "roles": 0, "risks": []
            }),
            "{value}"
        );
    }
}

#[test]
fn offline_plan_with_changes_does_not_add_no_change_comparison_advice() {
    let d = Demo::new("offline-changes2603");
    d.table(ONE_COLUMN);
    succeeds(d.run(&["plan", "--no-dev"]));
    d.commit();
    d.table("table: dbo.t\ncolumns:\n  id: {type: bigint, nullable: false}\n  label: {type: varchar(20)}\n");
    let out = succeeds(d.run(&["plan", "--no-dev"]));
    let text = stdout(&out);
    assert!(
        text.contains("1 change(s)") && text.contains("label"),
        "{text}"
    );
    assert!(
        !text.contains("No changes") && !text.contains("A deployed environment may be behind"),
        "{text}"
    );
}
