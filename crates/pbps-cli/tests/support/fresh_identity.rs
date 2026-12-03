//! Fresh local identities against a ledger that already records the target,
//! on both live engines (DEC-1818.1).
use super::stale_checkout::{git, records};
use super::{Demo, OwnDatabase, code, on_server, stderr, stdout, try_on_server};
use serde_json::Value;
use std::process::Output;

fn ok(out: Output) -> Output {
    assert_eq!(code(&out), 0, "{}{}", stdout(&out), stderr(&out));
    out
}

/// A PostgreSQL role is the cluster's, so it outlives the database.
struct Role {
    server: String,
    name: String,
    pg: bool,
}

impl Drop for Role {
    fn drop(&mut self) {
        if self.pg {
            let _ = try_on_server(&self.server, &format!("DROP ROLE {}", self.name));
        }
    }
}

/// Restore, or `pull --force` until it exits 0, then commit, then `baseline`,
/// whatever state the identity files are in (DEC-1818.1).
fn procedure(text: &str) {
    let places: Vec<_> = [
        "Restore the recorded identity files",
        "pbps state show \"<id>\" --env \"<name>\"",
        "pbps pull --env \"<name>\" --force",
        "If `pull` exits 2, it left the identity files unchanged",
        "record the rename or drop it asks for and run it again",
        "Commit only after a pull that exits 0",
        "review and commit the result",
        "pbps baseline --env \"<name>\" --reason \"\"",
    ]
    .iter()
    .map(|step| text.find(step).unwrap_or_else(|| panic!("{step}: {text}")))
    .collect();
    assert!(places.is_sorted(), "{text}");
}

/// A populated table and a granted role, adopted by one project whose
/// identities the ledger records.
struct Adopted {
    // Fields drop in this order: the database first, with the grants that
    // would otherwise keep the role.
    own: OwnDatabase,
    role: Role,
    d: Demo,
    pg: bool,
}

impl Adopted {
    fn new(server: &str, pg: bool, slug: &str) -> Self {
        let role = Role {
            server: server.into(),
            name: format!("pbps_fresh1818_{slug}_{}", std::process::id()),
            pg,
        };
        let own = OwnDatabase::new(server, &format!("fresh1818_{slug}"));
        let connection = own.connection();
        if pg {
            on_server(server, &format!("CREATE ROLE {} NOLOGIN", role.name));
            // Without the schema's `usage` pull leaves the role out.
            on_server(
                connection,
                &format!(
                    "CREATE SCHEMA app; GRANT USAGE ON SCHEMA app TO {}",
                    role.name
                ),
            );
        } else {
            on_server(connection, &format!("CREATE ROLE {}", role.name));
        }
        let table = if pg { "app.t" } else { "dbo.t" };
        on_server(
            connection,
            &format!(
                "CREATE TABLE {table} (id int NOT NULL CONSTRAINT pk_t PRIMARY KEY, \
                 name varchar(40) NOT NULL, note varchar(40) NULL); \
                 INSERT INTO {table} (id, name, note) VALUES \
                 (1, 'a', 'x'), (2, 'b', 'y'), (3, 'c', NULL); \
                 GRANT SELECT ON {table} TO {}",
                role.name
            ),
        );
        let d = Demo::new(&format!("fresh1818-{slug}"));
        ok(d.run(&["pull", "--db", connection]));
        assert!(
            crate::idtree::model(&d.dir)
                .role_uid(&role.name.as_str().into())
                .is_some(),
            "the role was not adopted"
        );
        d.commit();
        ok(d.run(&[
            "baseline",
            "--db",
            connection,
            "--reason",
            "initial adoption",
        ]));
        let a = Self { own, role, d, pg };
        a.no_changes(&a.d);
        a
    }

    fn connection(&self) -> &str {
        self.own.connection()
    }

    fn table(&self) -> &'static str {
        if self.pg { "app.t" } else { "dbo.t" }
    }

    fn rows(&self) -> i64 {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let driver = if self.pg {
                    pbps_db::Driver::Postgres
                } else {
                    pbps_db::Driver::Mssql
                };
                let mut conn = pbps_db::Conn::connect(driver, self.connection())
                    .await
                    .unwrap();
                conn.query(&format!(
                    "SELECT CAST(COUNT(*) AS bigint) FROM {}",
                    self.table()
                ))
                .await
                .unwrap()[0]
                    .try_get_at::<i64>(0)
                    .unwrap()
                    .unwrap()
            })
    }

    fn history(&self) -> Vec<(i64, String, Option<String>)> {
        records(self.connection(), self.pg)
    }

    fn no_changes(&self, d: &Demo) {
        let out = ok(d.run(&["plan", "--db", self.connection()]));
        assert!(stdout(&out).contains("No changes"), "{}", stdout(&out));
    }

    /// Loses the identity files and pulls again, which mints every uid anew.
    fn lose_identities(&self) {
        std::fs::remove_dir_all(self.d.dir.join(".pbps/ids")).unwrap();
        ok(self.d.run(&["pull", "--db", self.connection(), "--force"]));
        self.d.commit();
    }

    /// Another project over the same recorded target, with its own history.
    fn second_project(&self, slug: &str) -> Demo {
        let d = Demo::new(&format!("fresh1818-{slug}-second"));
        ok(d.run(&["pull", "--db", self.connection()]));
        d.commit();
        d
    }

    /// A connected plan of `d` that must refuse: the findings it reports, with
    /// no plan or SQL file written and the rows and ledger left as they were.
    fn refused(&self, d: &Demo) -> Vec<Value> {
        let before = self.history();
        let plan = d.dir.join("refused.json");
        let sql = d.dir.join("refused.sql");
        let human = d.run(&[
            "plan",
            "--db",
            self.connection(),
            "--out",
            plan.to_str().unwrap(),
            "--sql",
            sql.to_str().unwrap(),
        ]);
        assert_ne!(code(&human), 0, "{}", stdout(&human));
        assert!(!plan.exists() && !sql.exists());
        let json = d.run(&["plan", "--db", self.connection(), "--format", "json"]);
        assert_eq!(code(&json), 2, "{}{}", stdout(&json), stderr(&json));
        let report: Value = serde_json::from_str(&stdout(&json)).unwrap();
        assert_eq!(self.rows(), 3);
        assert_eq!(self.history(), before);
        report["findings"].as_array().unwrap().clone()
    }

    /// The refusal names exactly these objects as replaced, asks for no drop,
    /// and prints the one procedure.
    fn replaced(&self, findings: &[Value], names: &[String]) {
        assert!(
            findings.iter().all(|f| {
                let id = f["id"].as_str().unwrap();
                !id.contains("needs-reason") && id != "identity.batch-required"
            }),
            "{findings:?}"
        );
        let replaced: Vec<_> = findings
            .iter()
            .filter(|f| f["id"] == "identity.replaced")
            .collect();
        assert_eq!(replaced.len(), names.len(), "{findings:?}");
        for name in names {
            let finding = replaced
                .iter()
                .find(|f| {
                    f["message"]
                        .as_str()
                        .unwrap()
                        .starts_with(&format!("{name}:"))
                })
                .unwrap_or_else(|| panic!("{name}: {findings:?}"));
            // The other uid may exist in this run alone.
            let message = finding["message"].as_str().unwrap();
            assert!(!message.contains("identity files"), "{message}");
            procedure(finding["remedy"].as_str().unwrap());
        }
    }

    /// The printed adoption steps from a pull that exits 0, in their order,
    /// then what they must leave: no change to plan, and the table still
    /// managed by the new entry.
    fn adopt(&self) -> String {
        ok(self.d.run(&["pull", "--db", self.connection(), "--force"]));
        // Pull may have found nothing to write.
        self.d.git(&["add", "-A"]);
        self.d
            .git(&["commit", "--allow-empty", "-qm", "adopt the database"]);
        ok(self.d.run(&[
            "baseline",
            "--db",
            self.connection(),
            "--reason",
            "the recorded identity files are lost",
        ]));
        self.no_changes(&self.d);
        assert_eq!(self.history().len(), 2);
        assert_eq!(self.rows(), 3);
        let shown = stdout(&ok(self.d.run(&[
            "state",
            "show",
            "2",
            "--db",
            self.connection(),
        ])));
        let recorded = shown.split_once("\n    schema:\n").unwrap().1;
        let recorded = recorded.split_once("\n    ids:\n").unwrap().0;
        assert!(
            recorded.contains(&format!("\n        {}:\n", self.table())),
            "{shown}"
        );
        shown
    }

    fn table_and_role(&self) -> [String; 2] {
        [
            format!("table {}", self.table()),
            format!("role {}", self.role.name),
        ]
    }
}

pub fn forced_pull(server: &str, pg: bool) {
    let a = Adopted::new(server, pg, "pull");
    a.lose_identities();
    a.replaced(&a.refused(&a.d), &a.table_and_role());
    // What the remedy points the reader at is there to be read.
    let shown = ok(a.d.run(&["state", "show", "1", "--db", a.connection()]));
    assert!(
        stdout(&shown).contains("ids:") && stdout(&shown).contains("git_sha:"),
        "{}",
        stdout(&shown)
    );
}

/// Identity files removed with no `pull`: the refusal's uids exist only in that
/// run, and a `baseline` then recorded the target without the table (measured
/// on PostgreSQL 18.6: "0 table(s)"). Following the printed steps keeps it
/// managed.
pub fn unwritten_identities(server: &str, pg: bool) {
    let a = Adopted::new(server, pg, "unwritten");
    std::fs::remove_dir_all(a.d.dir.join(".pbps/ids")).unwrap();
    a.replaced(&a.refused(&a.d), &a.table_and_role());
    a.adopt();
}

/// A replaced table uid on disk and no uid for one of its columns: the refusal
/// names the table in the column's place, and a `baseline` then recorded the
/// target with no identity for the column (measured on PostgreSQL 18.6).
pub fn column_hidden_by_replaced_table(server: &str, pg: bool) {
    let a = Adopted::new(server, pg, "hidden");
    let table: pbps_model::TableName = a.table().parse().unwrap();
    let column: pbps_model::ColumnRef = format!("{}.note", a.table()).parse().unwrap();
    let mut ids = crate::idtree::model(&a.d.dir);
    let recorded = ids.table_uid(&table).unwrap().clone();
    ids.tables.remove(&recorded);
    ids.tables
        .insert("t_zzzzzz".parse().unwrap(), table.clone());
    let recorded = ids.column_uid(&column).unwrap().clone();
    ids.columns.remove(&recorded);
    crate::idtree::write(&a.d.dir, &ids);
    a.d.commit();
    a.replaced(&a.refused(&a.d), &[format!("table {}", a.table())]);
    let shown = a.adopt();
    let written = crate::idtree::model(&a.d.dir);
    let uid = written.column_uid(&column).unwrap().to_string();
    assert!(shown.contains(&uid), "{uid}: {shown}");
}

/// A table rename written to the declarations and identity files but not
/// deployed, beside a replaced role uid. `pull --force` then exits 2 and keeps
/// the identity files; a `baseline` over them recorded "0 table(s)" (measured
/// on PostgreSQL 18.6). Recording the rename `pull` asks for and pulling again
/// keeps the table managed.
pub fn undeployed_table_rename(server: &str, pg: bool) {
    let a = Adopted::new(server, pg, "rename");
    let old = a.table();
    let new = old.replace(".t", ".u");
    let schema = a.d.dir.join("schema");
    let role = schema.join(format!("roles/{}.yml", a.role.name));
    // The table's declaration moves with its name, and the role's grant too.
    for (from, to) in [
        (
            schema.join(format!("{old}.yml")),
            schema.join(format!("{new}.yml")),
        ),
        (role.clone(), role),
    ] {
        let yaml = std::fs::read_to_string(&from).unwrap();
        assert!(yaml.contains(old), "{yaml}");
        std::fs::remove_file(&from).unwrap();
        std::fs::write(to, yaml.replace(old, &new)).unwrap();
    }
    ok(a.d.run(&["rename-table", old, &new]));
    let mut ids = crate::idtree::model(&a.d.dir);
    let name: pbps_model::RoleName = a.role.name.as_str().into();
    let recorded = ids.role_uid(&name).unwrap().clone();
    ids.roles.remove(&recorded);
    ids.roles.insert("r_zzzzzz".parse().unwrap(), name);
    crate::idtree::write(&a.d.dir, &ids);
    a.d.commit();
    a.replaced(&a.refused(&a.d), &[format!("role {}", a.role.name)]);

    let pulled = a.d.run(&["pull", "--db", a.connection(), "--force"]);
    assert_eq!(code(&pulled), 2, "{}{}", stdout(&pulled), stderr(&pulled));
    assert!(
        stderr(&pulled).contains(&format!("pbps rename-table {new} {old}"))
            && stderr(&pulled).contains("is unchanged"),
        "{}",
        stderr(&pulled)
    );
    assert_eq!(crate::idtree::model(&a.d.dir), ids);
    // The rename it asks for; `adopt` runs the pull again.
    ok(a.d.run(&["rename-table", &new, old]));
    a.adopt();
}

pub fn second_checkout(server: &str, pg: bool) {
    let a = Adopted::new(server, pg, "history");
    let second = a.second_project("history");
    let findings = a.refused(&second);
    let ancestry: Vec<_> = findings
        .iter()
        .filter(|f| f["id"] == "plan.checkout-ancestry")
        .collect();
    assert_eq!(ancestry.len(), 1, "{findings:?}");
    let message = ancestry[0]["message"].as_str().unwrap();
    assert!(
        message.contains("is not a commit this repository has")
            && message.contains("still declared, without their recorded identity"),
        "{message}"
    );
    procedure(message);
}

pub fn second_project_without_git(server: &str, pg: bool) {
    let a = Adopted::new(server, pg, "nogit");
    let second = a.second_project("nogit");
    std::fs::remove_dir_all(second.dir.join(".git")).unwrap();
    a.replaced(&a.refused(&second), &a.table_and_role());
}

pub fn one_column(server: &str, pg: bool) {
    let a = Adopted::new(server, pg, "column");
    let name: pbps_model::ColumnRef = format!("{}.note", a.table()).parse().unwrap();
    let mut ids = crate::idtree::model(&a.d.dir);
    let recorded = ids.column_uid(&name).unwrap().clone();
    ids.columns.remove(&recorded);
    ids.columns
        .insert("c_zzzzzz".parse().unwrap(), name.clone());
    crate::idtree::write(&a.d.dir, &ids);
    a.d.commit();
    a.replaced(&a.refused(&a.d), &[format!("column {}.note", a.table())]);
}

pub fn restored(server: &str, pg: bool) {
    let a = Adopted::new(server, pg, "restore");
    let recorded = a.history()[0].2.clone().unwrap();
    a.lose_identities();
    a.replaced(&a.refused(&a.d), &a.table_and_role());
    // The commit the ledger names is where the recorded identity files are.
    git(&a.d.dir, &["checkout", &recorded, "--", ".pbps/ids"]);
    a.no_changes(&a.d);
    assert_eq!(a.rows(), 3);
}

pub fn adopted_by_baseline(server: &str, pg: bool) {
    let a = Adopted::new(server, pg, "adopt");
    a.lose_identities();
    a.replaced(&a.refused(&a.d), &a.table_and_role());
    a.adopt();
}

pub fn retired_and_recreated(server: &str, pg: bool) {
    let a = Adopted::new(server, pg, "retire");
    let declaration = a.d.dir.join(format!("schema/{}.yml", a.table()));
    let yaml = std::fs::read(&declaration).unwrap();
    std::fs::remove_file(&declaration).unwrap();
    ok(a.d.run(&["drop-table", a.table(), "--reason", "replaced on purpose"]));
    std::fs::write(&declaration, yaml).unwrap();
    ok(a.d.run(&["plan", "--no-dev"]));
    a.d.commit();
    let before = a.history();
    let path = a.d.dir.join("replace.json");
    let saved = super::stale_checkout::plan(&a.d, a.connection(), &path);
    assert!(
        saved
            .changes
            .gated_risks()
            .iter()
            .any(|risk| risk.as_str() == "destructive"),
        "{:?}",
        saved.changes
    );
    let refused = a.d.run(&[
        "apply",
        "--db",
        a.connection(),
        "--plan",
        path.to_str().unwrap(),
        "--checksum",
        &saved.wire_fingerprint(),
    ]);
    assert_ne!(code(&refused), 0, "{}", stdout(&refused));
    assert!(
        stderr(&refused).contains("--allow destructive"),
        "{}",
        stderr(&refused)
    );
    assert_eq!(a.rows(), 3);
    assert_eq!(a.history(), before);
}
