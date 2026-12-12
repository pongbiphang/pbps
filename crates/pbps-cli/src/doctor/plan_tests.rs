use super::*;
use pbps_db::doctor::Answer;
use pbps_model::{ColumnChange, PlannedChange, RowChange, SavedPlan, TableChange, Uid, UidKind};
use std::collections::BTreeSet;

fn t(name: &str) -> ObjectName {
    name.parse().unwrap()
}

fn pg(change: &Change, statements: &[Statement]) -> Option<Demands> {
    crate::engine::of(pbps_db::Driver::Postgres).demands(change, statements)
}

fn create(name: &str) -> Change {
    Change::Table(TableChange::CreateTable {
        uid: Uid::generate(UidKind::Table),
        name: t(name),
        table: Box::default(),
        beside_default: None,
        moves_at_most: None,
    })
}

fn rename(from: &str, to: &str) -> Change {
    Change::Table(TableChange::RenameTable {
        uid: Uid::generate(UidKind::Table),
        from: t(from),
        to: t(to),
        defaults: Vec::new(),
    })
}

fn set_default(table: &str) -> Change {
    Change::Column(ColumnChange::AlterColumnDefault {
        uid: Uid::generate(UidKind::Column),
        column: t(table).column("c"),
        from: None,
        to: Some("1".into()),
    })
}

fn walked(changes: &[Change]) -> Walk {
    let statements: Vec<Vec<Statement>> = changes
        .iter()
        .map(|_| vec![Statement::new("SELECT 1;")])
        .collect();
    let steps: Vec<(usize, &[Statement])> = statements
        .iter()
        .enumerate()
        .map(|(i, s)| (i, s.as_slice()))
        .collect();
    walk(changes, &steps, std::iter::empty(), pg).unwrap()
}

fn repair() -> Repair {
    Repair::of(pbps_db::Driver::Postgres)
}

fn asks(walk: &Walk, right: Right, on: Securable) -> bool {
    walk.asked
        .iter()
        .any(|a| a.demand.right == right && a.demand.on == on)
}

/// An ownership demand on a table an earlier change creates is met, even
/// after that table is renamed; one on a table the database already has is
/// asked under the name it has now.
#[test]
fn a_created_table_is_owned_through_a_rename_and_an_existing_one_is_asked_by_its_old_name() {
    let walk = walked(&[
        create("app.n"),
        rename("app.n", "app.m"),
        set_default("app.m"),
        rename("app.x", "app.y"),
        set_default("app.y"),
    ]);
    assert!(
        walk.by_creation
            .iter()
            .any(|(d, at)| d.right == Right::Ownership
                && d.on == Securable::Relation(t("app.m"))
                && *at == 2),
        "{walk:#?}"
    );
    // Negative: neither name of the created table is asked about.
    assert!(!asks(
        &walk,
        Right::Ownership,
        Securable::Relation(t("app.m"))
    ));
    assert!(!asks(
        &walk,
        Right::Ownership,
        Securable::Relation(t("app.n"))
    ));
    // The existing table is asked under the name the database has.
    assert!(asks(
        &walk,
        Right::Ownership,
        Securable::Relation(t("app.x"))
    ));
    assert!(!asks(
        &walk,
        Right::Ownership,
        Securable::Relation(t("app.y"))
    ));
    let x = walk
        .asked
        .iter()
        .position(|a| a.demand.on == Securable::Relation(t("app.x")))
        .unwrap();
    assert_eq!(
        walk.spent_by[x],
        vec![Some(3), Some(4)],
        "rename, then the default"
    );
}

/// A row written into a table the plan creates is still asked: its owner
/// may have revoked its own `INSERT` by default (decision 484).
#[test]
fn dml_into_a_created_table_is_asked_of_its_default_acl() {
    let insert = Change::Row(RowChange::InsertRow {
        table: t("app.n"),
        key_column: "id".into(),
        identity_key: false,
        key: pbps_model::RowKey::from("1"),
        row: Default::default(),
        defaults: Default::default(),
        types: Default::default(),
    });
    let walk = walked(&[create("app.n"), insert]);
    let insert = walk
        .asked
        .iter()
        .find(|a| a.demand.right == Right::Privilege("INSERT"))
        .expect("the insert is asked");
    assert!(insert.created, "{walk:#?}");
    // Negative: the same insert into a table the plan does not create is not
    // answered from a default ACL.
    let alone = walked(&[walked_insert()]);
    assert!(alone.asked.iter().all(|a| !a.created), "{alone:#?}");
}

fn walked_insert() -> Change {
    Change::Row(RowChange::InsertRow {
        table: t("app.n"),
        key_column: "id".into(),
        identity_key: false,
        key: pbps_model::RowKey::from("1"),
        row: Default::default(),
        defaults: Default::default(),
        types: Default::default(),
    })
}

#[test]
fn an_engine_without_demands_leaves_the_plan_unanswered() {
    let changes = [create("app.n")];
    let statements = [Statement::new("CREATE TABLE app.n ();")];
    let steps = [(0, &statements[..])];
    assert!(walk(&changes, &steps, std::iter::empty(), |_, _| None).is_none());
    // A plan of no change needs no demand stated, and asks only the read-back:
    // the table's rows, and its schema's `USAGE` to name it.
    let read_back = walk(&[], &[], [t("app.d")].iter(), |_, _| None).unwrap();
    assert_eq!(read_back.spent_by, vec![vec![None], vec![None]]);
    let asked: Vec<&Demand> = read_back.asked.iter().map(|a| &a.demand).collect();
    assert_eq!(
        asked,
        [
            &Demand::new(Right::Privilege("SELECT"), Securable::Relation(t("app.d"))),
            &Demand::new(Right::Privilege("USAGE"), Securable::Schema("app".into())),
        ]
    );
}

#[test]
fn a_right_spent_by_several_statements_is_one_finding_naming_the_first() {
    let walk = walked(&[
        set_default("app.t"),
        set_default("app.t"),
        set_default("app.u"),
    ]);
    let plan = Plan {
        heads: vec![
            "ALTER TABLE a".into(),
            "ALTER TABLE b".into(),
            "ALTER TABLE c".into(),
        ],
        walk,
    };
    let ownership = |on: &str| {
        plan.walk
            .asked
            .iter()
            .position(|a| {
                a.demand.right == Right::Ownership && a.demand.on == Securable::Relation(t(on))
            })
            .unwrap()
    };
    let answers = vec![
        Answer {
            asked: ownership("app.t"),
            right: "OWNERSHIP".into(),
            on: "TABLE t".into(),
            holding: Holding::Missing,
            remedy: None,
        },
        Answer {
            asked: ownership("app.u"),
            right: "OWNERSHIP".into(),
            on: "TABLE u".into(),
            holding: Holding::Held,
            remedy: None,
        },
    ];
    let findings = findings_of(&plan, &answers, "dev", "role", &repair());
    let missing: Vec<&Finding> = findings
        .iter()
        .filter(|f| f.id == "permission.missing")
        .collect();
    assert_eq!(missing.len(), 1, "{findings:?}");
    assert!(
        missing[0]
            .message
            .contains("statement 1 of 3: ALTER TABLE a (and 1 more)"),
        "{}",
        missing[0].message
    );
    // Negative: a held right is no finding, and an absent one is not a gap.
    assert!(
        !findings.iter().any(|f| f.message.contains("TABLE u")),
        "{findings:?}"
    );
    let absent = vec![Answer {
        holding: Holding::Absent,
        ..answers[0].clone()
    }];
    let findings = findings_of(&plan, &absent, "dev", "role", &repair());
    assert!(
        findings.iter().any(|f| f.id == "securable.absent"),
        "{findings:?}"
    );
}

// --- The refusals `apply` makes, made before connecting ---------------------

struct Dir(std::path::PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn project() -> (Dir, Project) {
    let dir = std::env::temp_dir().join(format!(
        "pbps-doctor-plan-{}",
        Uid::generate(UidKind::Table)
    ));
    std::fs::create_dir_all(dir.join("schema")).unwrap();
    std::fs::write(dir.join("pbps.yml"), "dialect: postgres\n").unwrap();
    let project = Project::load(&dir.join("pbps.yml")).unwrap();
    (Dir(dir), project)
}

fn saved(dir: &Dir, origin: pbps_model::PlanOrigin, dialect: &str) -> std::path::PathBuf {
    let plan = SavedPlan::new(
        origin,
        dialect,
        "2026-12-11T00:00:00Z",
        pbps_model::PlanBaseline {
            description: "test".into(),
            checksum: String::new(),
            database_collation: None,
            time_zone: None,
        },
        pbps_model::ChangeSet {
            changes: vec![PlannedChange::new(set_default("app.t"))],
        },
        Default::default(),
    );
    let path = dir.0.join("plan.json");
    std::fs::write(&path, serde_json::to_string_pretty(&plan).unwrap()).unwrap();
    path
}

#[test]
fn a_plan_apply_would_take_is_walked_and_one_it_would_refuse_is_refused() {
    let (dir, project) = project();
    let driver = pbps_db::Driver::Postgres;
    let good = saved(&dir, pbps_model::PlanOrigin::Database, "postgres");
    let (plan, probing) = prepare(&project, &good, driver).unwrap().unwrap();
    assert_eq!(plan.heads.len(), 1);
    assert!(!plan.walk.asked.is_empty());
    // The probes are listed from the same changes the walk was given.
    assert_eq!(probing.changes.len(), plan.walk.spans.len());
    // A routine only the review admits is not evaluated here: the pins that
    // admit it are checked against the database by apply, not by this.
    let mark = probing.admission.mark();
    assert!(!probing.admission.relied_since(mark));
    probing.admission.review([7]);
    assert!(probing.admission.relied_since(mark));

    let preview = saved(&dir, pbps_model::PlanOrigin::Preview, "postgres");
    let error = prepare(&project, &preview, driver).err().unwrap();
    assert!(
        format!("{error:#}").contains("offline preview"),
        "{error:#}"
    );

    let other = saved(&dir, pbps_model::PlanOrigin::Database, "mssql");
    let error = prepare(&project, &other, driver).err().unwrap();
    assert!(
        format!("{error:#}").contains("was computed for"),
        "{error:#}"
    );

    let missing = dir.0.join("absent.json");
    let error = prepare(&project, &missing, driver).err().unwrap();
    assert!(format!("{error:#}").contains("cannot read"), "{error:#}");

    // Admitted, but SQL Server states no demands yet: not answered.
    let good = saved(&dir, pbps_model::PlanOrigin::Database, "postgres");
    assert!(
        prepare(&project, &good, pbps_db::Driver::Mssql)
            .unwrap()
            .is_none()
    );
}

#[test]
fn the_plan_check_needs_one_target_and_is_not_a_paths_only_run() {
    let (dir, project) = project();
    let plan = saved(&dir, pbps_model::PlanOrigin::Database, "postgres");
    let error = cmd_doctor_plan(&project, None, &plan, false).err().unwrap();
    assert!(
        error.to_string().contains("--env <name> or --db"),
        "{error}"
    );
    use clap::Parser as _;
    assert!(
        crate::Cli::try_parse_from(["pbps", "doctor", "--plan", "p.json", "--paths-only"]).is_err()
    );
    assert!(
        crate::Cli::try_parse_from(["pbps", "doctor", "--plan", "p.json", "--env", "dev"]).is_ok()
    );
}

/// A finding names the statement by its own first line, not by the session
/// settings written before it (measured: every PostgreSQL statement of the
/// flow acceptance began with `SET search_path`).
#[test]
fn a_statement_is_named_by_its_own_line_not_its_session_settings() {
    assert_eq!(
        head("SET search_path = \"app\", \"pg_temp\";\nDROP TABLE \"app\".\"old\";"),
        "DROP TABLE \"app\".\"old\";"
    );
    // Negative: a statement that is only a setting keeps it, and an empty one
    // names nothing.
    assert_eq!(head("\n  SET lock_timeout = 0;\n"), "SET lock_timeout = 0;");
    assert_eq!(head(""), "");
}

/// Creation gives the grant option on a created table, but the server must
/// still know the privilege, so the grant is asked of it, marked created;
/// the ownership a later change spends is met by the creation alone.
#[test]
fn a_grant_on_a_created_table_is_still_asked_of_the_server() {
    let grant = Change::Permission(pbps_model::GrantChange::Grant {
        role: "reader".into(),
        target: pbps_model::GrantTarget::Object(t("app.n")),
        permissions: [pbps_model::Permission::Maintain].into(),
    });
    let walk = walked(&[create("app.n"), grant, set_default("app.n")]);
    let on = Securable::Grant(pbps_model::GrantTarget::Object(t("app.n")));
    let maintain = Right::GrantOption(pbps_model::Permission::Maintain);
    let asked = walk.asked.iter().find(|a| a.demand.on == on);
    let asked = asked.unwrap_or_else(|| panic!("{walk:#?}"));
    assert_eq!((&asked.demand.right, asked.created), (&maintain, true));
    // Negative: the grant is no note of creation; the ownership is.
    assert!(
        !walk.by_creation.iter().any(|(d, _)| d.on == on),
        "{walk:#?}"
    );
    assert!(
        walk.by_creation
            .iter()
            .any(|(d, _)| d.right == Right::Ownership),
        "{walk:#?}"
    );
}

/// The note for a right an earlier creation meets reads like every other
/// finding, in the engine's spelling, and never as the Rust value.
#[test]
fn a_right_held_by_creation_is_named_in_the_engines_spelling() {
    let walk = walked(&[create("app.t"), set_default("app.t")]);
    let heads = vec!["CREATE TABLE".into(), "ALTER TABLE".into()];
    let plan = Plan { heads, walk };
    let postgres = crate::engine::of(pbps_db::Driver::Postgres);
    let notes = held_by_creation(&plan, postgres, "dev");
    let ownership = notes.iter().find(|n| {
        n.message
            .contains("OWNERSHIP on TABLE \"app\".\"t\" is held")
    });
    let ownership = ownership.unwrap_or_else(|| panic!("{notes:?}"));
    assert!(ownership.message.contains("statement 2 of 2: ALTER TABLE"));
    // Negative: no note carries a Rust type name or a `Debug` shape.
    for note in &notes {
        assert_eq!(note.id, "permission.held-by-creation");
        for debug in ["Relation(", "ObjectName", "Ownership", "{ schema"] {
            assert!(!note.message.contains(debug), "{}", note.message);
        }
    }
    // Negative: an engine that states no demands names no right at all.
    let sqlite = crate::engine::of(pbps_db::Driver::Sqlite);
    for note in held_by_creation(&plan, sqlite, "dev") {
        assert!(!note.message.contains("Relation("), "{}", note.message);
        assert!(note.message.contains("a right is held"), "{}", note.message);
    }
}

/// A change of several statements is named by all of them: its arm does not
/// say which one spends a demand, so naming one could name the wrong one.
#[test]
fn a_change_of_several_statements_is_named_by_its_whole_range() {
    let changes = [set_default("app.t"), set_default("app.u")];
    let statements = [
        vec![Statement::new("SELECT 1;")],
        vec![Statement::new("DROP x;"), Statement::new("CREATE x;")],
    ];
    let steps = [(0, &statements[0][..]), (1, &statements[1][..])];
    let walk = walk(&changes, &steps, std::iter::empty(), pg).unwrap();
    let heads = vec!["SELECT 1;".into(), "DROP x;".into(), "CREATE x;".into()];
    let plan = Plan { heads, walk };
    assert_eq!(spender(&plan, Some(1), 0), "statements 2–3 of 3: DROP x;");
    // Negative: a change of one statement is named by it alone.
    assert_eq!(spender(&plan, Some(0), 0), "statement 1 of 3: SELECT 1;");
}

/// A row a change writes into the table it creates itself (the move beside a
/// DEFAULT) is answered from the default ACL, not as an absent table.
#[test]
fn a_change_writing_into_its_own_new_table_is_asked_of_its_default_acl() {
    let table = pbps_model::Table {
        partition_of: Some(pbps_model::PartitionOf {
            parent: t("app.p"),
            bound: pbps_model::PartitionBound::Default,
            columns: Default::default(),
        }),
        ..Default::default()
    };
    let partition = Change::Table(TableChange::CreateTable {
        uid: Uid::generate(UidKind::Table),
        name: t("app.n"),
        table: Box::new(table),
        beside_default: Some(t("app.d")),
        moves_at_most: None,
    });
    let walk = walked(&[partition]);
    let insert = |on: &str| {
        walk.asked.iter().find(|a| {
            a.demand.right == Right::Privilege("INSERT")
                && a.demand.on == Securable::Relation(t(on))
        })
    };
    assert!(insert("app.n").is_some_and(|a| a.created), "{walk:#?}");
    // Negative: the DEFAULT it moves rows out of is asked as it stands.
    let delete = walk
        .asked
        .iter()
        .find(|a| a.demand.right == Right::Privilege("DELETE"));
    assert!(delete.is_some_and(|a| !a.created), "{walk:#?}");
}

/// A probe the account may not read is a missing right named by the probe;
/// what apply leaves unchecked is a note, never a clean answer.
#[test]
fn a_probe_the_account_may_not_read_is_a_missing_right() {
    let explained = crate::deploy::Explained {
        refused: vec!["rows of app.t that are NULL".into()],
        unchecked: vec!["the check `x > 0` of app.t is not checked (renamed)".into()],
    };
    let findings = probe_findings(Ok(Some(explained)), "dev", "login");
    let ids: Vec<&str> = findings.iter().map(|f| f.id.as_str()).collect();
    assert_eq!(ids, ["permission.missing", "preflight.unchecked"]);
    assert!(findings[0].message.contains("rows of app.t that are NULL"));
    assert!(findings[0].message.contains("SQLSTATE 42501"));
    assert!(findings[1].message.contains("does not check it either"));
    // Negative: nothing refused and nothing skipped says nothing, and no
    // recorded state (apply refuses that first) says nothing either.
    let clean = crate::deploy::Explained::default();
    assert!(probe_findings(Ok(Some(clean)), "dev", "login").is_empty());
    assert!(probe_findings(Ok(None), "dev", "login").is_empty());
    // Negative: a list that cannot be made is an error, not a clean answer.
    let failed = probe_findings(Err(anyhow::anyhow!("no")), "dev", "login");
    assert_eq!(failed[0].id, "preflight.unknown");
}

/// Every right is claimed held only when nothing was left unchecked and no
/// advised right is missing; otherwise the line says no blocking gap was
/// found and how much was not established. A blocking gap prints none.
#[test]
fn the_last_line_claims_every_right_only_when_every_check_was_made() {
    let held = Finding::note("permission.held-by-creation", "dev: OWNERSHIP is held");
    let unchecked = Finding::note("preflight.unchecked", "dev: a probe is not checked");
    let advised = Finding::warning("permission.advised", "dev: ANALYZE skips a table");
    let line = |findings: &[Finding]| closing(findings, "dev", "login");
    assert_eq!(
        line(std::slice::from_ref(&held)).as_deref(),
        Some("dev: the login holds every right this plan spends")
    );
    assert_eq!(
        line(&[held.clone(), unchecked.clone()]).as_deref(),
        Some("dev: no blocking gap was found, but 1 check could not be made (see above)")
    );
    assert_eq!(
        line(&[unchecked.clone(), unchecked.clone(), advised.clone()]).as_deref(),
        Some(
            "dev: no blocking gap was found, but 2 checks could not be made and 1 advised \
             right is missing (see above)"
        )
    );
    // Negative: a gap ends the report with no claim at all.
    let gap = Finding::error("permission.missing", "dev: the login lacks SELECT");
    assert_eq!(line(&[gap, unchecked]), None);
}

/// A right spent after a `GRANT` or `REVOKE` earlier in the plan on its
/// securable, of a privilege that right asks, carries that grantee, so the
/// engine can say it is not known now. One spent before it, on another
/// table, or of a privilege the change does not move, does not: an
/// unrelated `GRANT` hides no missing `SELECT`, and no grant changes
/// ownership.
#[test]
fn a_right_spent_after_an_earlier_grant_or_revoke_carries_its_grantee() {
    use pbps_model::{GrantChange, GrantTarget, Permission};
    let change = |revoke: bool, on: &str, permission| {
        let (role, target) = ("reader".to_owned().into(), GrantTarget::Object(t(on)));
        let permissions = [permission].into();
        Change::Permission(if revoke {
            GrantChange::Revoke {
                role,
                target,
                permissions,
            }
        } else {
            GrantChange::Grant {
                role,
                target,
                permissions,
            }
        })
    };
    // The read-back of a declared table: `SELECT`, then `USAGE` on its schema.
    let reading = |changes: &[Change]| -> Walk {
        let statements: Vec<Vec<Statement>> = changes
            .iter()
            .map(|_| vec![Statement::new("SELECT 1;")])
            .collect();
        let steps: Vec<(usize, &[Statement])> = (statements.iter().enumerate())
            .map(|(i, s)| (i, s.as_slice()))
            .collect();
        walk(changes, &steps, [t("app.t")].iter(), pg).unwrap()
    };
    let reader: BTreeSet<pbps_model::RoleName> = ["reader".to_owned().into()].into();
    let select = |walk: &Walk| -> Vec<BTreeSet<pbps_model::RoleName>> {
        (walk.asked.iter())
            .filter(|a| {
                a.demand.right == Right::Privilege("SELECT")
                    && a.demand.on == Securable::Relation(t("app.t"))
            })
            .map(|a| a.regranted.clone())
            .collect()
    };
    // A revoke, or a grant, of the privilege the right asks marks it.
    for revoke in [true, false] {
        let walk = reading(&[
            set_default("app.t"),
            change(revoke, "app.t", Permission::Select),
        ]);
        assert_eq!(select(&walk), vec![reader.clone()], "revoke: {revoke}");
    }
    // Negative: another privilege does not, nor does another table, nor a
    // change after the right is spent.
    let walk = reading(&[change(false, "app.t", Permission::Update)]);
    assert_eq!(select(&walk), vec![BTreeSet::new()]);
    let walk = reading(&[change(true, "app.u", Permission::Select)]);
    assert_eq!(select(&walk), vec![BTreeSet::new()]);
    // Ownership is no privilege: a grant or revoke never changes it.
    let walk = walked(&[
        set_default("app.t"),
        change(true, "app.t", Permission::Select),
        set_default("app.t"),
    ]);
    let owned = (walk.asked.iter())
        .filter(|a| a.demand.right == Right::Ownership)
        .all(|a| a.regranted.is_empty());
    assert!(owned, "{:?}", walk.asked);
    // An unverified answer is a note, counted as a check not made.
    let walk = reading(&[change(true, "app.t", Permission::Select)]);
    let plan = Plan {
        heads: vec!["REVOKE".into()],
        walk,
    };
    let at = (plan.walk.asked.iter())
        .position(|a| a.demand.right == Right::Privilege("SELECT"))
        .expect("the read-back asks SELECT");
    let answers = [Answer {
        asked: at,
        right: "SELECT".into(),
        on: "TABLE \"app\".\"t\"".into(),
        holding: Holding::Unverified,
        remedy: None,
    }];
    let findings = findings_of(&plan, &answers, "dev", "role", &repair());
    assert_eq!(findings.len(), 1, "{findings:?}");
    assert_eq!(findings[0].id, "permission.unverified");
    assert_eq!(
        closing(&findings, "dev", "role").as_deref(),
        Some("dev: no blocking gap was found, but 1 check could not be made (see above)")
    );
}

/// Walks `changes` with each one's statements given.
fn walked_with(changes: &[Change], statements: &[Vec<Statement>]) -> Walk {
    let steps: Vec<(usize, &[Statement])> = (statements.iter().enumerate())
        .map(|(i, s)| (i, s.as_slice()))
        .collect();
    walk(changes, &steps, std::iter::empty(), pg).unwrap()
}

/// An update after the plan renames its table and the updated column asks
/// what its foreign-key actions lock under the names the catalog has now:
/// the `ON UPDATE CASCADE` edge is found by the column's old name, as
/// apply's guard finds it (`RowWrite::renamed`).
#[test]
fn an_update_after_renames_asks_its_cascade_under_the_old_names() {
    use pbps_dialect::{RowOperation, RowWrite};
    let rename_column = Change::Column(ColumnChange::RenameColumn {
        uid: Uid::generate(UidKind::Column),
        table: t("app.q"),
        from: "code".into(),
        to: "code2".into(),
        table_was: Some(t("app.p")),
    });
    let update = |table: &str, column: &str| RowWrite {
        table: t(table),
        operation: RowOperation::Update {
            columns: [column.into()].into(),
        },
    };
    let write = update("app.q", "code2");
    let row = Change::Row(RowChange::UpdateRow {
        table: t("app.q"),
        key_column: "id".into(),
        key: pbps_model::RowKey::from("1"),
        columns: [(
            "code2".into(),
            (
                pbps_model::Cell::Value(pbps_model::Value::Int(1)),
                pbps_model::Cell::Value(pbps_model::Value::Int(2)),
            ),
        )]
        .into(),
        unchanged: Default::default(),
        types: Default::default(),
        after_types: Default::default(),
        key_type: None,
    });
    let stamped = |w: &RowWrite| {
        vec![Statement::new("DO $$ $$;").writing_rows(w.table.clone(), w.operation.clone())]
    };
    let ddl = || vec![Statement::new("ALTER TABLE x;")];
    let walk = walked_with(
        &[rename("app.p", "app.q"), rename_column, row.clone()],
        &[ddl(), ddl(), stamped(&write)],
    );
    let lock = Right::Privilege("INSERT, UPDATE, DELETE, TRUNCATE");
    let reached = |w| Securable::Reached(w);
    assert!(
        asks(&walk, lock.clone(), reached(update("app.p", "code"))),
        "{:?}",
        walk.asked
    );
    // Negative: not under the name the plan gives it.
    assert!(!asks(
        &walk,
        lock.clone(),
        reached(update("app.p", "code2"))
    ));
    // Without the renames, the write is asked as it is spelled.
    let alone = walked_with(&[row], &[stamped(&write)]);
    assert!(asks(&alone, lock, reached(write)));
}

/// An insert leaving out a `serial` column the plan has made calls its new
/// sequence's `nextval`, which the catalog does not hold yet: asked as
/// created, of the default ACL. A column it supplies, or an identity, is not.
#[test]
fn an_insert_leaving_out_a_new_serial_asks_its_sequence_as_created() {
    let column = |source| {
        let mut column = pbps_model::Column::new("integer".parse().unwrap());
        column.value_source = source;
        column
    };
    let mut table = pbps_model::Table::default();
    let serial = || pbps_model::ValueSource::Sequence(pbps_model::OwnedSequence::serial());
    table.columns.insert("n".into(), column(serial()));
    table.columns.insert("m".into(), column(serial()));
    let identity = pbps_model::ValueSource::Identity(pbps_model::Identity::new(1, 1));
    table.columns.insert("s".into(), column(identity));
    let made = Change::Table(TableChange::CreateTable {
        uid: Uid::generate(UidKind::Table),
        name: t("app.n"),
        table: Box::new(table),
        beside_default: None,
        moves_at_most: None,
    });
    let mut row = pbps_model::Row::default();
    row.0.insert("m".into(), pbps_model::Value::Int(7));
    let insert = Change::Row(RowChange::InsertRow {
        table: t("app.n"),
        key_column: "id".into(),
        identity_key: false,
        key: pbps_model::RowKey::from("1"),
        row,
        defaults: Default::default(),
        types: Default::default(),
    });
    let walk = walked(&[made, insert]);
    let sequence =
        |c: &str| Securable::Grant(pbps_model::GrantTarget::Sequence(t("app.n").column(c)));
    let nextval = |c: &str| {
        (walk.asked.iter())
            .filter(|a| {
                a.demand.right == Right::Privilege("USAGE, UPDATE") && a.demand.on == sequence(c)
            })
            .map(|a| a.created)
            .collect::<Vec<_>>()
    };
    assert_eq!(nextval("n"), [true], "{:?}", walk.asked);
    // Negative: the supplied serial, and the identity.
    assert!(nextval("m").is_empty(), "{:?}", walk.asked);
    assert!(nextval("s").is_empty(), "{:?}", walk.asked);
}

fn numbered_column(
    table: &str,
    column: &str,
    from: pbps_model::ValueSource,
    to: pbps_model::ValueSource,
) -> Change {
    Change::Column(ColumnChange::AlterColumnNumbering {
        uid: Uid::generate(UidKind::Column),
        column: t(table).column(column),
        ty: "integer".parse().unwrap(),
        from,
        to,
    })
}

fn serial_source() -> pbps_model::ValueSource {
    pbps_model::ValueSource::Sequence(pbps_model::OwnedSequence::serial())
}

fn identity_source() -> pbps_model::ValueSource {
    pbps_model::ValueSource::Identity(pbps_model::Identity::new(1, 1))
}

fn insert_into(table: &str, supplied: &[(&str, i64)]) -> Change {
    let mut row = pbps_model::Row::default();
    for (column, value) in supplied {
        row.0
            .insert((*column).into(), pbps_model::Value::Int(*value));
    }
    Change::Row(RowChange::InsertRow {
        table: t(table),
        key_column: "id".into(),
        identity_key: false,
        key: pbps_model::RowKey::from("1"),
        row,
        defaults: Default::default(),
        types: Default::default(),
    })
}

fn sequence_of(table: &str, column: &str) -> Securable {
    Securable::Grant(pbps_model::GrantTarget::Sequence(t(table).column(column)))
}

/// What is asked of a demand: its answers' `created` flags, in order.
fn created_of(walk: &Walk, right: Right, on: &Securable) -> Vec<bool> {
    (walk.asked.iter())
        .filter(|a| a.demand.right == right && a.demand.on == *on)
        .map(|a| a.created)
        .collect()
}

/// The three sequences of a conversion are told apart: the counter of the
/// old one is read as the catalog has it, the one the change creates is
/// moved with `setval` (`UPDATE`, even of an empty table) and asked of the
/// default ACL, and an old sequence an earlier change of the plan created is
/// answered as created too.
#[test]
fn a_conversion_reads_the_old_sequence_and_moves_the_new_one() {
    let read = Right::Privilege("SELECT");
    let walk = walked(&[numbered_column(
        "app.t",
        "n",
        serial_source(),
        identity_source(),
    )]);
    let old = Securable::Replaced(t("app.t").column("n"));
    assert_eq!(
        created_of(&walk, read.clone(), &old),
        [false],
        "{:?}",
        walk.asked
    );
    assert_eq!(
        created_of(
            &walk,
            Right::Privilege("UPDATE"),
            &sequence_of("app.t", "n")
        ),
        [true],
        "{:?}",
        walk.asked
    );
    // Negative: the read is not asked of the sequence the change creates.
    assert!(created_of(&walk, read.clone(), &sequence_of("app.t", "n")).is_empty());
    // A source put on a column that had none reads no old counter.
    let none = walked(&[numbered_column(
        "app.t",
        "n",
        pbps_model::ValueSource::None,
        identity_source(),
    )]);
    assert!(
        created_of(&none, read.clone(), &old).is_empty(),
        "{:?}",
        none.asked
    );
    assert_eq!(
        created_of(
            &none,
            Right::Privilege("UPDATE"),
            &sequence_of("app.t", "n")
        ),
        [true]
    );
    // The old sequence is one an earlier change created: then it is the
    // default ACL's to answer.
    let earlier = Change::Column(ColumnChange::AddColumn {
        uid: Uid::generate(UidKind::Column),
        table: t("app.t"),
        name: "n".into(),
        column: Box::new({
            let mut column = pbps_model::Column::new("integer".parse().unwrap());
            column.value_source = serial_source();
            column
        }),
    });
    let walk = walked(&[
        earlier,
        numbered_column("app.t", "n", serial_source(), identity_source()),
    ]);
    assert_eq!(created_of(&walk, read, &old), [true], "{:?}", walk.asked);
}

/// A column whose DEFAULT the plan removed calls nothing for a later insert
/// (the catalog's DEFAULT is the pre-plan one), through renames; one it
/// replaced by a new `serial` is asked of the new sequence instead.
#[test]
fn an_insert_after_a_conversion_asks_nothing_of_the_old_sequence() {
    use pbps_dialect::{RowOperation, RowWrite};
    let numbered = |walk: &Walk| -> Vec<std::collections::BTreeSet<pbps_model::ColumnName>> {
        (walk.asked.iter())
            .filter_map(|a| {
                if let Securable::Numbered(RowWrite {
                    operation: RowOperation::Insert { columns },
                    ..
                }) = &a.demand.on
                {
                    Some(columns.clone())
                } else {
                    None
                }
            })
            .collect()
    };
    let set = |names: &[&str]| -> std::collections::BTreeSet<pbps_model::ColumnName> {
        names.iter().map(|n| (*n).into()).collect()
    };
    // Without a conversion the insert leaves `n` out, so its DEFAULT is asked.
    let plain = walked(&[insert_into("app.t", &[("x", 1)])]);
    assert_eq!(numbered(&plain), [set(&["id", "x"])]);
    // After it, `n` is as good as supplied.
    let converted = walked(&[
        numbered_column("app.t", "n", serial_source(), identity_source()),
        insert_into("app.t", &[("x", 1)]),
    ]);
    assert_eq!(numbered(&converted), [set(&["id", "n", "x"])]);
    // Through a rename of the column: the catalog knows it by its old name.
    let renamed = Change::Column(ColumnChange::RenameColumn {
        uid: Uid::generate(UidKind::Column),
        table: t("app.t"),
        from: "n".into(),
        to: "n2".into(),
        table_was: None,
    });
    let walk = walked(&[
        numbered_column("app.t", "n", serial_source(), identity_source()),
        renamed,
        insert_into("app.t", &[("x", 1)]),
    ]);
    assert_eq!(numbered(&walk), [set(&["id", "n", "x"])]);
    // A serial replaced by a new one: the old DEFAULT is gone and the new
    // sequence, which the plan created, is asked as created.
    let walk = walked(&[
        numbered_column("app.t", "n", identity_source(), serial_source()),
        insert_into("app.t", &[("x", 1)]),
    ]);
    assert_eq!(
        created_of(
            &walk,
            Right::Privilege("USAGE, UPDATE"),
            &sequence_of("app.t", "n")
        ),
        [true],
        "{:?}",
        walk.asked
    );
    // A serial the conversion removed is no longer asked as created.
    let made = Change::Column(ColumnChange::AddColumn {
        uid: Uid::generate(UidKind::Column),
        table: t("app.t"),
        name: "n".into(),
        column: Box::new({
            let mut column = pbps_model::Column::new("integer".parse().unwrap());
            column.value_source = serial_source();
            column
        }),
    });
    let walk = walked(&[
        made,
        numbered_column("app.t", "n", serial_source(), identity_source()),
        insert_into("app.t", &[("x", 1)]),
    ]);
    // Spent by the added column's backfill alone: the insert, two changes
    // later, calls the identity's sequence, which asks nothing.
    let nextval = Right::Privilege("USAGE, UPDATE");
    let at = (walk.asked.iter())
        .position(|a| a.demand.right == nextval && a.demand.on == sequence_of("app.t", "n"))
        .expect("the backfill is asked");
    assert_eq!(walk.spent_by[at], [Some(0)], "{:?}", walk.asked);
}

/// A `serial` added to a table the login does not own is given to the
/// table's owner: that authority is asked of the table as the database has
/// it, and met where the plan created the table.
#[test]
fn a_serial_added_to_a_table_asks_the_authority_to_give_it_to_the_owner() {
    let added = |table: &str| {
        Change::Column(ColumnChange::AddColumn {
            uid: Uid::generate(UidKind::Column),
            table: t(table),
            name: "n".into(),
            column: Box::new({
                let mut column = pbps_model::Column::new("integer".parse().unwrap());
                column.value_source = serial_source();
                column
            }),
        })
    };
    let walk = walked(&[added("app.t")]);
    assert!(asks(
        &walk,
        Right::GiveToOwner,
        Securable::Relation(t("app.t"))
    ));
    // The backfill's `nextval`, asked as created.
    assert_eq!(
        created_of(
            &walk,
            Right::Privilege("USAGE, UPDATE"),
            &sequence_of("app.t", "n")
        ),
        [true]
    );
    // A table the plan created is the login's own: met, not asked.
    let walk = walked(&[create("app.t"), added("app.t")]);
    assert!(!asks(
        &walk,
        Right::GiveToOwner,
        Securable::Relation(t("app.t"))
    ));
    assert!(
        (walk.by_creation.iter())
            .any(|(d, _)| d.right == Right::GiveToOwner && d.on == Securable::Relation(t("app.t"))),
        "{:?}",
        walk.by_creation
    );
    // Negative: a plain column gives nothing to anyone.
    let plain = Change::Column(ColumnChange::AddColumn {
        uid: Uid::generate(UidKind::Column),
        table: t("app.t"),
        name: "p".into(),
        column: Box::new(pbps_model::Column::new("integer".parse().unwrap())),
    });
    let walk = walked(&[plain]);
    assert!(!asks(
        &walk,
        Right::GiveToOwner,
        Securable::Relation(t("app.t"))
    ));
}

/// A privilege on what the plan creates is asked, as created, of the
/// default ACL, which may leave it out (measured on 16 and 18); only what
/// ownership itself gives is met by the creation.
#[test]
fn a_privilege_on_what_the_plan_creates_is_asked_and_ownership_is_met() {
    let ty: pbps_model::TypeRef = "app.e".parse().unwrap();
    let made = Change::Type(pbps_model::TypeChange::CreateType {
        uid: Uid::generate(UidKind::Type),
        name: ty.clone(),
        definition: Box::new(pbps_model::ManagedType::Enum {
            values: vec!["a".into()],
        }),
    });
    let mut column = pbps_model::Column::new("app.e".parse().unwrap());
    column.nullable = true;
    let used = Change::Column(ColumnChange::AddColumn {
        uid: Uid::generate(UidKind::Column),
        table: t("app.t"),
        name: "v".into(),
        column: Box::new(column),
    });
    let altered = Change::TypeValue(pbps_model::TypeValueChange::AddEnumValue {
        uid: Uid::generate(UidKind::Type),
        name: ty,
        value: "b".into(),
        placement: None,
        ordinal: 1,
        definition: Box::new(pbps_model::ManagedType::Enum {
            values: vec!["a".into(), "b".into()],
        }),
    });
    let walk = walked(&[made, used, altered]);
    let on = Securable::Type(t("app.e"));
    let usage = (walk.asked.iter())
        .find(|a| a.demand.right == Right::Privilege("USAGE") && a.demand.on == on)
        .map(|a| a.created);
    assert_eq!(usage, Some(true), "{:?}", walk.asked);
    // Negative: its ownership is met by the creation, not asked.
    assert!(!asks(&walk, Right::Ownership, on.clone()));
    assert!(
        walk.by_creation
            .iter()
            .any(|(d, _)| d.right == Right::Ownership && d.on == on),
        "{:?}",
        walk.by_creation
    );
}

/// A demand met again joins the one already asked, found by its place in an
/// index and not by a scan: many distinct demands and their repeats give
/// what a scan of the earlier ones gives, in the order each was first met.
#[test]
fn many_demands_and_their_repeats_deduplicate_in_first_met_order() {
    let demand = |n: usize| {
        let right = Right::Privilege(if n.is_multiple_of(2) {
            "SELECT"
        } else {
            "UPDATE"
        });
        Demand::new(right, Securable::Relation(t(&format!("app.t{}", n / 2))))
    };
    // Three passes over 600 distinct demands, the later ones reversed.
    let order: Vec<usize> = (0..600)
        .chain((0..600).rev())
        .chain((0..600).step_by(7))
        .collect();
    let mut walk = Walk::default();
    for (at, n) in order.iter().enumerate() {
        walk.take(
            demand(*n),
            Some(at),
            &Created::new(),
            &[],
            &Renames::default(),
            &Regrants::new(),
        );
    }
    // What a scan of the earlier demands gives.
    let mut firsts: Vec<(Demand, Vec<Spender>)> = Vec::new();
    for (at, n) in order.iter().enumerate() {
        match firsts.iter().position(|(d, _)| *d == demand(*n)) {
            Some(i) => firsts[i].1.push(Some(at)),
            None => firsts.push((demand(*n), vec![Some(at)])),
        }
    }
    assert_eq!(walk.asked.len(), 600);
    let asked: Vec<&Demand> = walk.asked.iter().map(|a| &a.demand).collect();
    assert_eq!(asked, firsts.iter().map(|(d, _)| d).collect::<Vec<_>>());
    assert_eq!(
        walk.spent_by,
        firsts.into_iter().map(|(_, s)| s).collect::<Vec<_>>()
    );
    // Negative: demands that differ in right or in what they are asked of
    // stay apart, and one with the same demand but another grantee too.
    let mut apart = Walk::default();
    let one = demand(0);
    let other = Demand::new(Right::Privilege("INSERT"), one.on.clone());
    let regranted = std::iter::once("g".into()).collect::<BTreeSet<_>>();
    apart.take(
        one.clone(),
        Some(0),
        &Created::new(),
        &[],
        &Renames::default(),
        &Regrants::new(),
    );
    apart.take(
        other,
        Some(1),
        &Created::new(),
        &[],
        &Renames::default(),
        &Regrants::new(),
    );
    let mut regrants = Regrants::new();
    regrants
        .entry(one.on.clone())
        .or_default()
        .push((BTreeSet::from([pbps_model::Permission::Select]), "g".into()));
    apart.take(
        one,
        Some(2),
        &Created::new(),
        &[],
        &Renames::default(),
        &regrants,
    );
    assert_eq!(apart.asked.len(), 3, "{:?}", apart.asked);
    assert!(apart.asked.iter().any(|a| a.regranted == regranted));
}

/// A missing right carries the remedy the engine wrote beside the sentence
/// naming it: a statement for one it can write, an instruction for any other;
/// a held right is no finding at all. The names in it are the raw ones, so a
/// backslash names the table that has it, and a newline is quoted so that it
/// prints on one line.
#[test]
fn a_missing_right_carries_the_remedy_the_engine_writes() {
    let tables = ["t", "back\\slash", "new\nline", "held"];
    let walk = walked(&tables.map(|n| set_default(&format!("app.{n}"))));
    let plan = Plan {
        heads: vec!["ALTER TABLE a".into(); 4],
        walk,
    };
    let owned = |n: &str| Securable::Relation(t(&format!("app.{n}")));
    let at = |n: &str| {
        (plan.walk.asked.iter())
            .position(|a| a.demand.right == Right::Ownership && a.demand.on == owned(n))
            .unwrap()
    };
    let missing = |n: &str, holding| {
        let remedy = pbps_pg::doctor::remedy(&Right::Ownership, &owned(n), None);
        Answer {
            asked: at(n),
            right: "OWNERSHIP".into(),
            on: format!("TABLE \"app\".\"{n}\""),
            holding,
            remedy: (holding == Holding::Missing).then_some(remedy),
        }
    };
    let answers = vec![
        missing("t", Holding::Missing),
        missing("back\\slash", Holding::Missing),
        missing("new\nline", Holding::Missing),
        missing("held", Holding::Held),
    ];
    let findings = findings_of(&plan, &answers, "dev", "role", &repair());
    let remedy = |n: &str| {
        let shown = format!("\"{}\"", Escaped(n));
        let found = findings
            .iter()
            .find(|f| f.message.contains(&shown))
            .unwrap();
        found.remedy.clone().unwrap_or_default()
    };
    assert_eq!(
        remedy("t"),
        "ALTER TABLE \"app\".\"t\" OWNER TO \"<database role>\";"
    );
    // The statement names the table that has the backslash, once; the
    // message shows it as every name from a plan is shown.
    assert_eq!(
        remedy("back\\slash"),
        "ALTER TABLE \"app\".\"back\\slash\" OWNER TO \"<database role>\";"
    );
    // A newline never reaches the line as one: the same table, named by
    // its code points.
    let newline = remedy("new\nline");
    assert!(
        newline.starts_with("ALTER TABLE \"app\".U&\"new\\000Aline\" OWNER TO "),
        "{newline}"
    );
    assert!(!newline.contains('\n'), "{newline}");
    // The statement names a placeholder, and the finding says how to fill it.
    let said = &findings[0].message;
    assert!(said.contains("quotes included"), "{said}");
    assert!(!crate::report::has_bare_placeholder(
        &findings[0].remedy.clone().unwrap()
    ));
    // Negative: a held right is no finding, so no remedy either.
    assert_eq!(findings.len(), 3, "{findings:?}");
    // An instruction is a sentence, with nothing to fill in.
    let sentence = Remedy::Instruction("apply as a role that owns it".into());
    let finding = repair().attach(Finding::error("permission.missing", "m"), &sentence);
    assert_eq!(
        finding.remedy.as_deref(),
        Some("apply as a role that owns it")
    );
    assert_eq!(finding.message, "m");
}

/// A tab, a carriage return or a newline in the plan's own text (a name, a
/// statement's first line) reaches a human message escaped, so the message
/// stays one line; a plain name reads as it did.
#[test]
fn plan_text_with_a_control_character_stays_one_escaped_line_in_a_message() {
    let odd = ObjectName::new("app", "we\tird\nname");
    let plain = ObjectName::new("app", "plain");
    let changes = [
        Change::Table(TableChange::CreateTable {
            uid: Uid::generate(UidKind::Table),
            name: odd.clone(),
            table: Box::default(),
            beside_default: None,
            moves_at_most: None,
        }),
        set_default("app.plain"),
        Change::Column(ColumnChange::AlterColumnDefault {
            uid: Uid::generate(UidKind::Column),
            column: odd.column("c"),
            from: None,
            to: Some("1".into()),
        }),
    ];
    let walk = walked(&changes);
    let plan = Plan {
        heads: vec!["CREATE TABLE a\tb\r".into(); 3],
        walk,
    };
    let engine = crate::engine::of(pbps_db::Driver::Postgres);
    let notes = held_by_creation(&plan, engine, "dev");
    assert!(!notes.is_empty(), "{:#?}", plan.walk);
    for note in &notes {
        let said = &note.message;
        assert!(!said.contains(['\t', '\n', '\r']), "{said:?}");
        assert!(said.contains(r"a\tb"), "{said}");
    }
    assert!(
        notes.iter().any(|n| n.message.contains(r"we\tird\nname")),
        "{notes:?}"
    );
    // A missing answer is shown the same way, the statement's head included.
    let at = plan
        .walk
        .asked
        .iter()
        .position(|a| a.demand.on == Securable::Relation(plain.clone()))
        .expect("the plain table's demand is asked");
    let answers = [Answer {
        asked: at,
        right: "OWNERSHIP".into(),
        on: "TABLE \"app\".\"we\tird\nname\"".into(),
        holding: Holding::Missing,
        remedy: None,
    }];
    let findings = findings_of(&plan, &answers, "dev", "role", &repair());
    assert_eq!(findings.len(), 1, "{findings:?}");
    let said = &findings[0].message;
    assert!(!said.contains(['\t', '\n', '\r']), "{said:?}");
    assert!(
        said.contains(r"a\tb") && said.contains(r"we\tird\nname"),
        "{said}"
    );
    // Negative: plain text is unchanged.
    let plan = Plan {
        heads: vec!["DROP TABLE x;".into(); 3],
        walk: walked(&changes[1..2]),
    };
    let answers = [Answer {
        asked: 0,
        right: "OWNERSHIP".into(),
        on: "TABLE \"app\".\"plain\"".into(),
        holding: Holding::Missing,
        remedy: None,
    }];
    let said = &findings_of(&plan, &answers, "dev", "role", &repair())[0].message;
    assert_eq!(
        said,
        "dev: the role lacks OWNERSHIP on TABLE \"app\".\"plain\" — statement 1 of 3: DROP TABLE x;"
    );
}

/// A plan creating many tables is walked by looking each creation up, and the
/// result is the one the scan of every creation gave: every demand on a
/// created table is met by its creation, a table the plan does not create
/// is asked, and a rename moves a creation's key.
#[test]
fn many_creations_meet_exactly_their_own_demands() {
    let n = 400;
    let mut changes: Vec<Change> = (0..n).map(|i| create(&format!("app.t{i}"))).collect();
    changes.extend((0..n).map(|i| set_default(&format!("app.t{i}"))));
    changes.push(rename("app.t0", "app.renamed"));
    changes.push(set_default("app.renamed"));
    changes.push(set_default("app.old"));
    let walk = walked(&changes);
    let own = |name: &str| Securable::Relation(t(name));
    // Nothing asked of a created table's ownership; the table the plan does
    // not create is asked once.
    for i in 0..n {
        assert!(
            !asks(&walk, Right::Ownership, own(&format!("app.t{i}"))),
            "t{i}"
        );
    }
    assert!(!asks(&walk, Right::Ownership, own("app.renamed")));
    assert!(!asks(&walk, Right::Ownership, own("app.t0")));
    assert!(asks(&walk, Right::Ownership, own("app.old")));
    assert_eq!(
        walk.asked
            .iter()
            .filter(|a| a.demand.right == Right::Ownership)
            .count(),
        1,
        "{:?}",
        walk.asked
    );
}

fn table_names() -> Vec<ObjectName> {
    (0..6).map(|n| t(&format!("app.t{n}"))).collect()
}

/// Every shape `before_rename` reads, over every table and a few columns.
fn securables_over_tables() -> Vec<Securable> {
    use pbps_dialect::{RowOperation, RowWrite};
    let mut out = Vec::new();
    for table in table_names() {
        let columns = |names: &[&str]| names.iter().map(|c| (*c).into()).collect::<BTreeSet<_>>();
        let write = |operation| RowWrite {
            table: table.clone(),
            operation,
        };
        out.extend([
            Securable::Relation(table.clone()),
            Securable::AnyColumn(table.clone()),
            Securable::Referrers(table.clone(), Default::default()),
            Securable::Grant(pbps_model::GrantTarget::Object(table.clone())),
            Securable::Children(table.clone(), "old".into()),
            Securable::Children(table.clone(), "c".into()),
            Securable::Reached(write(RowOperation::Delete)),
            Securable::Numbered(write(RowOperation::Insert {
                columns: columns(&["old", "c"]),
            })),
            Securable::Numbered(write(RowOperation::Insert {
                columns: columns(&["new"]),
            })),
        ]);
        for set in [&["old"][..], &["new"], &["old", "c"], &["new", "c"], &["c"]] {
            out.push(Securable::Columns(table.clone(), columns(set)));
        }
        for column in ["old", "new", "c"] {
            let column = table.column(column);
            out.push(Securable::Replaced(column.clone()));
            out.push(Securable::Grant(pbps_model::GrantTarget::Sequence(column)));
        }
    }
    out.push(Securable::Schema("app".into()));
    out
}

/// A plan's renames are found by key, newest first and then the ones before
/// them under the name they gave back; the result is the one the fold over
/// every rename gave, for chains, a rename back and column renames too.
#[test]
fn renames_found_by_key_give_what_the_fold_over_every_rename_gave() {
    let [t0, t1, t2, t3, t4, _] = <[ObjectName; 6]>::try_from(table_names()).unwrap();
    let rel = |t: &ObjectName| Securable::Relation(t.clone());
    let cols = |t: &ObjectName, c: &str| Securable::Columns(t.clone(), [c.into()].into());
    let renames = [
        (rel(&t0), rel(&t1)),
        (rel(&t1), rel(&t2)),
        (rel(&t3), rel(&t4)),
        (cols(&t2, "old"), cols(&t2, "new")),
        (rel(&t4), rel(&t3)),
        (rel(&t2), rel(&t0)),
    ];
    for upto in 0..=renames.len() {
        let mut indexed = Renames::default();
        for rename in &renames[..upto] {
            indexed.push(rename.clone());
        }
        for on in securables_over_tables() {
            let folded = (renames[..upto].iter().rev())
                .fold(on.clone(), |on, (from, to)| on.before_rename(from, to));
            assert_eq!(indexed.before(on.clone()), folded, "{on:?} after {upto}");
        }
    }
    // Negative: no renames leaves every securable as it is.
    for on in securables_over_tables() {
        assert_eq!(Renames::default().before(on.clone()), on);
    }
}

/// A demand that names no column is moved by renames of its table alone: a
/// table with many column renames costs it nothing, and the answer is still
/// the one the fold over every rename gave.
#[test]
fn table_only_demands_do_not_visit_column_renames() {
    let [t0, t1, ..] = <[ObjectName; 6]>::try_from(table_names()).unwrap();
    let rel = |t: &ObjectName| Securable::Relation(t.clone());
    let cols = |t: &ObjectName, c: &str| Securable::Columns(t.clone(), [c.into()].into());
    let mut renames = vec![(rel(&t0), rel(&t1))];
    for n in 0..30_000 {
        renames.push((
            cols(&t1, &format!("c{n}")),
            cols(&t1, &format!("c{}", n + 1)),
        ));
    }
    let mut indexed = Renames::default();
    for rename in &renames {
        indexed.push(rename.clone());
    }
    let table_only = [
        rel(&t1),
        Securable::AnyColumn(t1.clone()),
        Securable::Referrers(t1.clone(), Default::default()),
        Securable::Grant(pbps_model::GrantTarget::Object(t1.clone())),
    ];
    let start = std::time::Instant::now();
    for _ in 0..750 {
        for on in &table_only {
            let back = indexed.before(on.clone());
            assert_eq!(back, on.before_rename(&rel(&t0), &rel(&t1)));
        }
    }
    assert!(start.elapsed().as_secs_f32() < 1.0, "{:?}", start.elapsed());
    // Negative: a demand that names columns still meets them.
    let named = Securable::Columns(t1.clone(), ["c30000".into()].into());
    assert_eq!(
        indexed.before(named),
        Securable::Columns(t0.clone(), ["c0".into()].into())
    );
}

/// Earlier grants are found by the securables that own a demand, and give the
/// grantees the pairwise scan of every grant gave, with the permission filter.
#[test]
fn regrants_found_by_owner_give_what_the_scan_of_every_grant_gave() {
    use pbps_model::Permission;
    let tables = table_names();
    let sequence =
        |t: &ObjectName| Securable::Grant(pbps_model::GrantTarget::Sequence(t.column("c")));
    let mut grants: Vec<(Securable, BTreeSet<Permission>, pbps_model::RoleName)> = Vec::new();
    for (n, table) in tables.iter().enumerate() {
        let permission = [Permission::Select, Permission::Update, Permission::Usage][n % 3];
        grants.push((
            Securable::Relation(table.clone()),
            BTreeSet::from([permission]),
            format!("r{n}").as_str().into(),
        ));
        grants.push((
            Securable::Relation(table.clone()),
            BTreeSet::from([Permission::Insert]),
            format!("s{n}").as_str().into(),
        ));
        grants.push((
            sequence(table),
            BTreeSet::from([Permission::Usage]),
            "q".into(),
        ));
    }
    grants.push((
        Securable::Schema("app".into()),
        BTreeSet::from([Permission::Usage]),
        "sch".into(),
    ));
    let mut indexed = Regrants::new();
    for (on, permissions, role) in &grants {
        indexed
            .entry(on.clone())
            .or_default()
            .push((permissions.clone(), role.clone()));
    }
    let rights = [
        Right::Privilege("SELECT"),
        Right::Privilege("UPDATE"),
        Right::Privilege("INSERT"),
        Right::Privilege("USAGE"),
        Right::Ownership,
    ];
    let mut seen = 0;
    for on in securables_over_tables() {
        for right in &rights {
            let mut walk = Walk::default();
            let need = Demand::new(right.clone(), on.clone());
            walk.take(
                need.clone(),
                Some(0),
                &Created::new(),
                &[],
                &Renames::default(),
                &indexed,
            );
            let scanned: BTreeSet<pbps_model::RoleName> = (grants.iter())
                .filter(|(at, ..)| on == *at || on.owned_through(at))
                .filter(|(_, permissions, _)| right.affected_by(permissions))
                .map(|(.., role)| role.clone())
                .collect();
            assert_eq!(walk.asked[0].regranted, scanned, "{need:?}");
            seen += usize::from(!scanned.is_empty());
        }
    }
    // The comparison is not vacuous: many demands meet a grant, many do not.
    assert!(seen > 20, "{seen}");
}

/// The numbering state of a plan is read by table: an insert into one table
/// sees its own serials and removed DEFAULTs, through a rename of the table
/// and of the column, and no other table's.
#[test]
fn numbering_by_table_follows_a_rename_and_keeps_other_tables_apart() {
    let (a, b, c) = (t("app.a"), t("app.b"), t("app.c"));
    let mut numbering = Numbering::default();
    numbering.after(&[b.column("n")], &[a.column("id"), c.column("id")]);
    let insert = |table: &ObjectName| {
        Demand::new(
            Right::Privilege("USAGE"),
            Securable::Numbered(pbps_dialect::RowWrite {
                table: table.clone(),
                operation: pbps_dialect::RowOperation::Insert {
                    columns: Default::default(),
                },
            }),
        )
    };
    let seen = |numbering: &Numbering, table: &ObjectName| -> Vec<Securable> {
        let found = new_sequences(&insert(table), numbering);
        found.into_iter().map(|(_, s)| s.clone()).collect()
    };
    let sequence =
        |t: &ObjectName| Securable::Grant(pbps_model::GrantTarget::Sequence(t.column("id")));
    assert_eq!(seen(&numbering, &a), [sequence(&a)]);
    assert_eq!(seen(&numbering, &c), [sequence(&c)]);
    // `b`'s removed DEFAULT counts its column as supplied, and only for `b`.
    let asked = |table: &ObjectName| {
        let on = numbering.ask(insert(table).on);
        let Securable::Numbered(write) = on else {
            panic!("not a write: {on:?}");
        };
        let pbps_dialect::RowOperation::Insert { columns } = write.operation else {
            panic!("not an insert");
        };
        columns.len()
    };
    assert_eq!((asked(&a), asked(&b), asked(&c)), (0, 1, 0));
    // A rename of `a` moves its sequence to the new name, and `c`'s stays.
    let moved = t("app.moved");
    numbering.renamed(
        &Securable::Relation(a.clone()),
        &Securable::Relation(moved.clone()),
    );
    assert_eq!(seen(&numbering, &moved), [sequence(&moved)]);
    assert!(seen(&numbering, &a).is_empty());
    assert_eq!(seen(&numbering, &c), [sequence(&c)]);
    // A column given up is no longer one of the table's sequences.
    numbering.after(&[moved.column("id")], &[]);
    assert!(seen(&numbering, &moved).is_empty());
}

fn delete(table: &str, key: usize) -> Change {
    Change::Row(RowChange::DeleteRow {
        table: t(table),
        key_column: "id".into(),
        key: pbps_model::RowKey::from(key.to_string().as_str()),
        cause: pbps_model::change::DeleteCause::Undeclared,
        row: Default::default(),
        dropped: Default::default(),
        types: Default::default(),
        after_types: Default::default(),
        key_type: None,
    })
}

fn drop_key(child: &str, name: &str) -> Change {
    Change::Constraint(pbps_model::ConstraintChange::DropForeignKey {
        table: t(child),
        name: name.into(),
    })
}

/// The deletes of one table in one generation of the plan are one demand
/// built once: the walk of a plan with many deletes, drops of keys, a grant,
/// a creation and a rename between them gives the demands, their order and
/// every `spent_by` that building each delete's demand gave.
#[test]
fn deletes_of_one_table_share_a_demand_per_generation_as_building_each_gave() {
    let mut changes = Vec::new();
    for round in 0..8 {
        for key in 0..40 {
            for table in ["app.p0", "app.p1", "app.p2", "app.fresh"] {
                changes.push(delete(table, round * 100 + key));
            }
        }
        // Between rounds: a dropped key, then a grant, a creation or a
        // rename, or nothing the generation depends on.
        changes.push(drop_key("app.c", &format!("fk{round}")));
        match round % 4 {
            0 => changes.push(Change::Permission(pbps_model::GrantChange::Grant {
                role: "reader".into(),
                target: pbps_model::GrantTarget::Object(t("app.p0")),
                permissions: [pbps_model::Permission::Select].into(),
            })),
            1 => changes.push(create(&format!("app.n{round}"))),
            2 => changes.push(rename("app.p2", "app.p2b")),
            // Only the dropped key: the generation moves on it alone.
            _ => {}
        }
        changes.push(set_default("app.p1"));
    }
    changes.insert(0, create("app.fresh"));
    let statements: Vec<Vec<Statement>> = changes
        .iter()
        .map(|_| vec![Statement::new("SELECT 1;")])
        .collect();
    let steps: Vec<(usize, &[Statement])> = (statements.iter().enumerate())
        .map(|(i, s)| (i, s.as_slice()))
        .collect();
    let walk = |memoise| walk_with(memoise, &changes, &steps, std::iter::empty(), pg).unwrap();
    let (shared, built) = (walk(true), walk(false));
    assert_eq!(shared.asked, built.asked);
    assert_eq!(shared.spent_by, built.spent_by);
    assert_eq!(shared.by_creation.len(), built.by_creation.len());
    // The comparison is not vacuous: the referrers are asked in several
    // generations, each carrying the keys dropped before it.
    let referrers: Vec<&Asked> = (shared.asked.iter())
        .filter(|a| matches!(&a.demand.on, Securable::Referrers(..)))
        .collect();
    let gone = |a: &&Asked| {
        if let Securable::Referrers(_, gone) = &a.demand.on {
            gone.len()
        } else {
            0
        }
    };
    assert!(referrers.iter().any(|a| gone(a) == 0), "{referrers:?}");
    assert!(referrers.iter().any(|a| gone(a) >= 7), "{referrers:?}");
    // Negative: far fewer demands than deletes, one spender list per.
    assert!(shared.asked.len() < 500, "{}", shared.asked.len());
}

/// A guarded rename is asked of the catalog as it is before the plan, so the
/// partition, its parent and the column a later change names are followed
/// back through the plan's renames, as every other demand is (DEC-3443.5).
#[test]
fn a_guarded_rename_is_asked_under_the_names_the_catalog_has() {
    use pbps_db::doctor::Renaming;
    let detach = Change::Partition(pbps_model::PartitionChange::DetachPartition {
        uid: Uid::generate(UidKind::Table),
        table: t("app.c2"),
        parent: t("app.p2"),
        names: vec![pbps_model::DetachedName {
            kind: pbps_model::DetachedKind::Index,
            parent: "p_ix".into(),
            name: Some("c_ix".into()),
        }],
        shape: Box::default(),
    });
    let retune = Change::Column(ColumnChange::AlterColumnNumbering {
        uid: Uid::generate(UidKind::Column),
        column: t("app.s2").column("id"),
        ty: "integer".parse().unwrap(),
        from: pbps_model::ValueSource::Sequence(pbps_model::OwnedSequence {
            name: Some("a".into()),
            ..pbps_model::OwnedSequence::serial()
        }),
        to: pbps_model::ValueSource::Sequence(pbps_model::OwnedSequence {
            name: Some("b".into()),
            ..pbps_model::OwnedSequence::serial()
        }),
    });
    let walk = walked(&[
        rename("app.c", "app.c2"),
        rename("app.p", "app.p2"),
        rename("app.s", "app.s2"),
        detach,
        retune,
    ]);
    let clone = Renaming::IndexClone {
        partition: t("app.c"),
        parent: t("app.p"),
        index: "p_ix".into(),
        to: "c_ix".into(),
    };
    let renamings: Vec<&Renaming> = (walk.asked.iter())
        .filter_map(|a| a.demand.renaming.as_ref())
        .collect();
    assert_eq!(
        renamings,
        [
            // The partition's ownership and the schema's `CREATE`, both
            // spent by the one rename.
            &clone,
            &clone,
            &Renaming::Sequence {
                column: t("app.s").column("id"),
                to: "b".into(),
            },
        ]
    );
}

/// The grouping before the spenders were read per group, kept as the oracle:
/// each answer copied its demand's whole list of spenders.
fn findings_by_copying(plan: &Plan, answers: &[Answer]) -> Vec<(String, String)> {
    type Group = (Holding, Vec<Spender>);
    let mut grouped: BTreeMap<(&str, &str), Group> = BTreeMap::new();
    for a in answers {
        let entry = grouped
            .entry((a.right.as_str(), a.on.as_str()))
            .or_insert((Holding::Held, Vec::new()));
        entry.0 = entry.0.max(a.holding);
        entry.1.extend(&plan.walk.spent_by[a.asked]);
    }
    let mut out = Vec::new();
    for ((right, on), (holding, mut spent)) in grouped {
        if holding == Holding::Held {
            continue;
        }
        spent.sort_by_key(|s| s.unwrap_or(usize::MAX));
        spent.dedup();
        out.push((
            format!("{right} {on}"),
            spender(plan, spent[0], spent.len() - 1),
        ));
    }
    out
}

/// A plan of many deletes answered by many referencing tables, all held,
/// reads no spender at all; where some are missing, the findings are the
/// ones copying every answer's spenders gave, and only the demands behind
/// them are read, once each.
#[test]
fn a_clean_answer_collects_no_spenders_and_a_finding_reads_each_demand_once() {
    let mut changes = Vec::new();
    for round in 0..4 {
        for key in 0..50 {
            for table in ["app.p0", "app.p1", "app.p2"] {
                changes.push(delete(table, round * 100 + key));
            }
        }
        changes.push(drop_key("app.c", &format!("fk{round}")));
    }
    let statements: Vec<Vec<Statement>> = changes
        .iter()
        .map(|_| vec![Statement::new("SELECT 1;")])
        .collect();
    let walk = walked_with(&changes, &statements);
    let heads = (0..changes.len()).map(|i| format!("DELETE {i}")).collect();
    let plan = Plan { heads, walk };
    let referrers: Vec<usize> = (plan.walk.asked.iter().enumerate())
        .filter(|(_, a)| matches!(a.demand.on, Securable::Referrers(..)))
        .map(|(i, _)| i)
        .collect();
    assert!(referrers.len() >= 12, "{referrers:?}");
    // Each referrers demand answers for 40 tables, with the right and name
    // the engine spells for each.
    let answer = |asked: usize, table: usize, holding| Answer {
        asked,
        right: "SELECT".into(),
        on: format!("TABLE app.ref{table}"),
        holding,
        remedy: None,
    };
    let held: Vec<Answer> = (referrers.iter())
        .flat_map(|&i| (0..40).map(move |n| answer(i, n, Holding::Held)))
        .collect();
    let mut spent = Spent::default();
    let clean = findings_counting(&plan, &held, "dev", "role", &repair(), &mut spent);
    assert!(clean.is_empty(), "{clean:?}");
    assert_eq!(spent.collected, 0);
    assert!(findings_by_copying(&plan, &held).is_empty());
    // Missing on two tables: the findings are the copying grouping's.
    let mut answers = held.clone();
    for a in &mut answers {
        if a.on.ends_with("ref3") || a.on.ends_with("ref7") {
            a.holding = Holding::Missing;
        }
    }
    let mut spent = Spent::default();
    let findings = findings_counting(&plan, &answers, "dev", "role", &repair(), &mut spent);
    let oracle = findings_by_copying(&plan, &answers);
    assert_eq!(oracle.len(), 2, "{oracle:?}");
    assert_eq!(findings.len(), 2, "{findings:?}");
    for (found, (key, why)) in findings.iter().zip(&oracle) {
        assert!(
            found.message.contains(why.as_str()),
            "{key}: {found:?} / {why}"
        );
    }
    // Each demand behind a finding is read once, however many groups.
    let behind: usize = (referrers.iter())
        .map(|&i| {
            let mut spent = plan.walk.spent_by[i].clone();
            spent.sort_by_key(|s| s.unwrap_or(usize::MAX));
            spent.dedup();
            spent.len()
        })
        .sum();
    assert_eq!(spent.collected, behind);
}

/// Many guarded answers in one schema group, on a clean plan, are grouped in
/// time proportional to their number: the demand ids are appended and only a
/// group that is a finding is sorted and deduplicated, not searched for each
/// answer.
#[test]
fn many_guarded_answers_in_one_schema_group_are_grouped_in_linear_time() {
    use pbps_db::doctor::Renaming;
    let n = 60_000;
    let mut walk = Walk::default();
    for i in 0..n {
        let demand = Demand::new(Right::Privilege("CREATE"), Securable::Schema("g".into()))
            .while_renaming(Renaming::IndexClone {
                partition: t(&format!("g.c{i}")),
                parent: t("g.p"),
                index: "p_ix".into(),
                to: "c_ix".into(),
            });
        walk.asked.push(Asked {
            demand,
            created: false,
            regranted: Default::default(),
        });
        walk.spent_by.push(vec![Some(i)]);
    }
    let plan = Plan {
        heads: (0..n).map(|i| format!("DETACH {i}")).collect(),
        walk,
    };
    let answers: Vec<Answer> = (0..n)
        .map(|asked| Answer {
            asked,
            right: "CREATE".into(),
            on: "SCHEMA \"g\"".into(),
            holding: Holding::Held,
            remedy: None,
        })
        .collect();
    let started = std::time::Instant::now();
    let mut spent = Spent::default();
    let clean = findings_counting(&plan, &answers, "dev", "role", &repair(), &mut spent);
    assert!(clean.is_empty() && spent.collected == 0, "{clean:?}");
    // Quadratic membership tests over 60,000 ids take far longer than this
    // even in a release build.
    assert!(started.elapsed().as_secs() < 3, "{:?}", started.elapsed());
    // Negative: one missing answer among them is one finding naming the
    // first statement and the others, each id read once.
    let mut missing = answers;
    missing[n / 2].holding = Holding::Missing;
    let found = findings_counting(&plan, &missing, "dev", "role", &repair(), &mut spent);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(
        found[0].message.contains(&format!("(and {} more)", n - 1))
            || found[0].message.contains("DETACH"),
        "{}",
        found[0].message
    );
}

/// A right whose rename could not be read says so, and not that an earlier
/// GRANT or REVOKE is the reason: the reason travels as the holding.
#[test]
fn an_unread_rename_is_reported_with_its_own_reason() {
    let walk = walked(&[create("app.n"), set_default("app.n")]);
    let plan = Plan {
        heads: vec!["CREATE".into(), "ALTER".into()],
        walk,
    };
    let answer = |holding| Answer {
        asked: 0,
        right: "CREATE".into(),
        on: "SCHEMA \"app\"".into(),
        holding,
        remedy: None,
    };
    let said = |holding| {
        let findings = findings_of(&plan, &[answer(holding)], "dev", "role", &repair());
        assert_eq!(findings.len(), 1, "{findings:?}");
        (findings[0].id.clone(), findings[0].message.clone())
    };
    let (id, unread) = said(Holding::Unread);
    assert_eq!(id, "permission.unverified");
    assert!(
        unread.contains("rename that spends it runs could not be read from the catalog"),
        "{unread}"
    );
    assert!(!unread.contains("GRANT or REVOKE"), "{unread}");
    // Negative: the inherited-role reason stays its own.
    let (_, inherited) = said(Holding::Unverified);
    assert!(inherited.contains("GRANT or REVOKE"), "{inherited}");
    assert!(!inherited.contains("could not be read"), "{inherited}");
}
