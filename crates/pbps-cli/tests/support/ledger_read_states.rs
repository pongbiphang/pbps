//! A command that connected and then could not read the ledger does not call
//! the environment unreachable (#1817). `doctor`, `status` and `explain` are
//! asked about the same database in each state of its ledger. `status` reads
//! the catalog after the ledger, and a catalog that cannot be read is no more
//! an unreachable environment (#3216).
use super::{BIN, Demo, OwnDatabase, code, on_server, stderr, stdout, try_on_server};
use std::process::Command;

const VAR: &str = "PBPS_LEDGER_1817_DB";

fn ledger(pg: bool) -> &'static str {
    if pg {
        "public.__pbps_state"
    } else {
        "dbo.__pbps_state"
    }
}

fn lock(pg: bool) -> &'static str {
    if pg {
        "public.__pbps_lock"
    } else {
        "dbo.__pbps_lock"
    }
}

fn prepare(pg: bool, name: &str) -> Demo {
    let d = Demo::new(name);
    let dialect = if pg { "postgres" } else { "mssql" };
    let schema = if pg { "app" } else { "dbo" };
    std::fs::write(
        d.dir.join("pbps.yml"),
        format!("dialect: {dialect}\nenvironments:\n  audit:\n    url_env: {VAR}\n"),
    )
    .unwrap();
    std::fs::write(
        d.dir.join(format!("schema/{schema}.product.yml")),
        format!(
            "table: {schema}.product\ncolumns:\n  code: {{type: varchar(20), nullable: false}}\n  \
             label: {{type: varchar(40), nullable: false}}\nprimary_key: {{name: pk_product, \
             columns: [code]}}\n"
        ),
    )
    .unwrap();
    let planned = d.run(&["plan", "--no-dev"]);
    assert_eq!(
        code(&planned),
        0,
        "{}{}",
        stdout(&planned),
        stderr(&planned)
    );
    d.commit();
    d
}

/// What the three commands said about one database.
#[derive(Debug)]
struct Seen {
    doctor_exit: i32,
    doctor_state: String,
    doctor_findings: Vec<(String, String)>,
    status_exit: i32,
    status_state: String,
    status_detail: String,
    status_ids: Vec<String>,
    explain_exit: i32,
    explain_state: String,
    explain_detail: String,
}

fn envelope(d: &Demo, connection: &str, args: &[&str]) -> (i32, serde_json::Value) {
    let out = Command::new(BIN)
        .arg("--project")
        .arg(&d.dir)
        .args(args)
        .args(["--format", "json"])
        .env(VAR, connection)
        .output()
        .unwrap();
    // Parsing the whole of stdout also rejects two envelopes or stray prose.
    let report = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{args:?}: {e}\n{}{}", stdout(&out), stderr(&out)));
    (code(&out), report)
}

/// Kept beside the project, not in it: a file in the work tree would make a
/// later `bootstrap` run from an unclean checkout.
fn plan_path(d: &Demo) -> std::path::PathBuf {
    d.dir.with_file_name(format!(
        "{}-plan.json",
        d.dir.file_name().unwrap().to_string_lossy()
    ))
}

fn text(value: &serde_json::Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}

fn seen(d: &Demo, connection: &str) -> Seen {
    let plan = plan_path(d);
    let (doctor_exit, doctor) = envelope(d, connection, &["doctor", "--env", "audit"]);
    let (status_exit, status) = envelope(d, connection, &["status"]);
    let (explain_exit, explain) = envelope(
        d,
        connection,
        &[
            "explain",
            "--plan",
            plan.to_str().unwrap(),
            "--env",
            "audit",
        ],
    );
    let env = &doctor["data"]["environments"][0];
    let row = &status["data"][0];
    let ids = |report: &serde_json::Value| {
        report["findings"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| (text(&f["id"]), text(&f["message"])))
            .collect::<Vec<_>>()
    };
    Seen {
        doctor_exit,
        doctor_state: text(&env["state"]),
        doctor_findings: ids(&doctor),
        status_exit,
        status_state: text(&row["state"]),
        status_detail: text(&row["detail"]),
        status_ids: ids(&status).into_iter().map(|(id, _)| id).collect(),
        explain_exit,
        explain_state: text(&explain["data"]["target"]["state"]),
        explain_detail: text(&explain["data"]["target"]["detail"]),
    }
}

fn latest_id(connection: &str, pg: bool) -> i64 {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let driver = if pg {
                pbps_db::Driver::Postgres
            } else {
                pbps_db::Driver::Mssql
            };
            let mut conn = pbps_db::Conn::connect(driver, connection).await.unwrap();
            let rows = conn
                .query(&format!(
                    "SELECT CAST(id AS bigint) AS id FROM {} ORDER BY id DESC",
                    ledger(pg)
                ))
                .await
                .unwrap();
            rows[0].try_get::<i64>("id").unwrap().unwrap()
        })
}

fn recorded(connection: &str, pg: bool) -> String {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let driver = if pg {
                pbps_db::Driver::Postgres
            } else {
                pbps_db::Driver::Mssql
            };
            let mut conn = pbps_db::Conn::connect(driver, connection).await.unwrap();
            let rows = conn
                .query(&format!(
                    "SELECT state_json FROM {} ORDER BY id DESC",
                    ledger(pg)
                ))
                .await
                .unwrap();
            rows[0]
                .try_get::<&str>("state_json")
                .unwrap()
                .unwrap()
                .to_owned()
        })
}

/// What each command must say for one state of the database. Every difference
/// is collected rather than stopping at the first, so a regression shows all
/// three commands at once.
struct Expect {
    case: &'static str,
    doctor: &'static str,
    doctor_id: Option<&'static str>,
    /// Whether `doctor` could not answer, which is its exit 1. Otherwise it
    /// only must not be 1: this project's other findings decide 0 or 2.
    unanswerable: bool,
    status: &'static str,
    status_id: Option<&'static str>,
    explain: &'static str,
}

fn judge(seen: &Seen, e: &Expect, misses: &mut Vec<String>) {
    let mut miss = |what: &str, got: String, want: String| {
        if got != want {
            misses.push(format!(
                "{}: {what}: got {got:?}, wanted {want:?}\n{seen:#?}",
                e.case
            ));
        }
    };
    miss(
        "doctor state",
        seen.doctor_state.clone(),
        e.doctor.to_owned(),
    );
    miss(
        "doctor unanswerable (exit 1)",
        (seen.doctor_exit == 1).to_string(),
        e.unanswerable.to_string(),
    );
    let wanted = e.doctor_id.map(str::to_owned);
    let found = seen
        .doctor_findings
        .iter()
        .map(|(id, _)| id)
        .find(|id| {
            matches!(
                id.as_str(),
                "state.unreadable"
                    | "environment.unreachable"
                    | "state.uninitialized"
                    | "state.lock-unknown"
            )
        })
        .cloned();
    miss(
        "doctor finding",
        format!("{found:?}"),
        format!("{wanted:?}"),
    );
    miss(
        "status state",
        seen.status_state.clone(),
        e.status.to_owned(),
    );
    // `status` is a report: it exits 0 whatever it found.
    miss("status exit", seen.status_exit.to_string(), "0".to_owned());
    let status_id = seen
        .status_ids
        .iter()
        .find(|id| id.starts_with("state.") || id.starts_with("environment."))
        .cloned();
    miss(
        "status finding",
        format!("{status_id:?}"),
        format!("{:?}", e.status_id.map(str::to_owned)),
    );
    miss(
        "explain state",
        seen.explain_state.clone(),
        e.explain.to_owned(),
    );
    // `explain` always exits 0: its file half survives a target it cannot read.
    miss(
        "explain exit",
        seen.explain_exit.to_string(),
        "0".to_owned(),
    );
}

fn credentials(connection: &str, name: &str, password: &str, pg: bool) -> String {
    if pg {
        let base = connection
            .split_whitespace()
            .filter(|part| !part.starts_with("user=") && !part.starts_with("password="))
            .collect::<Vec<_>>()
            .join(" ");
        format!("{base} user={name} password={password}")
    } else {
        let base = connection
            .split(';')
            .filter(|part| {
                !part.trim().is_empty()
                    && !part.split_once('=').is_some_and(|(key, _)| {
                        matches!(
                            key.trim().to_lowercase().as_str(),
                            "user id" | "uid" | "user" | "password" | "pwd"
                        )
                    })
            })
            .collect::<Vec<_>>()
            .join(";");
        format!("{base};User Id={name};Password={password}")
    }
}

/// The same server on a port nothing listens on.
fn refused(connection: &str, pg: bool) -> String {
    let refused = closed_port(connection, pg);
    // A rewrite that missed would leave a working connection, and the control
    // would then pass for the wrong reason.
    assert_ne!(refused, connection);
    refused
}

fn closed_port(connection: &str, pg: bool) -> String {
    let closed = {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        listener.local_addr().unwrap().port()
    };
    if pg {
        connection
            .split_whitespace()
            .map(|part| {
                if part.starts_with("port=") {
                    format!("port={closed}")
                } else {
                    part.to_owned()
                }
            })
            .collect::<Vec<_>>()
            .join(" ")
    } else {
        connection
            .split(';')
            .map(|part| match part.split_once('=') {
                Some((key, address)) if key.trim().eq_ignore_ascii_case("server") => {
                    let host = address.split(',').next().unwrap();
                    format!("{key}={host},{closed}")
                }
                _ => part.to_owned(),
            })
            .collect::<Vec<_>>()
            .join(";")
    }
}

struct Login {
    server: String,
    name: String,
    pg: bool,
}

impl Drop for Login {
    fn drop(&mut self) {
        if self.pg {
            let _ = try_on_server(&self.server, &format!("DROP ROLE {}", self.name));
        } else {
            super::data_work::drop_test_login(&self.server, &self.name);
        }
    }
}

/// An absent, empty, damaged and valid ledger, and a login that cannot read it.
pub fn ledger_states(server: &str, pg: bool) {
    // Declared before the database so unwinding drops database grants first.
    let login = Login {
        server: server.to_owned(),
        name: format!("pbps_ledger1817_{}", std::process::id()),
        pg,
    };
    let own = OwnDatabase::new(server, "ledger_states1817");
    let connection = own.connection();
    let d = prepare(pg, "ledger-states1817");
    let mut misses = Vec::new();

    let uninitialized = Expect {
        case: "absent ledger",
        doctor: "uninitialized",
        doctor_id: Some("state.uninitialized"),
        unanswerable: false,
        status: "uninitialized",
        status_id: Some("state.uninitialized"),
        explain: "uninitialized",
    };
    // `explain` reads a plan, which needs no database.
    let planned = d.run(&["plan", "--out", plan_path(&d).to_str().unwrap()]);
    assert_eq!(
        code(&planned),
        0,
        "{}{}",
        stdout(&planned),
        stderr(&planned)
    );
    judge(&seen(&d, connection), &uninitialized, &mut misses);

    if pg {
        on_server(connection, "CREATE SCHEMA app");
    }
    let bootstrapped = d.run(&["bootstrap", "--db", connection]);
    assert_eq!(
        code(&bootstrapped),
        0,
        "{}{}",
        stdout(&bootstrapped),
        stderr(&bootstrapped)
    );
    let valid = Expect {
        case: "valid history",
        doctor: "ready",
        doctor_id: None,
        unanswerable: false,
        status: "ok",
        status_id: None,
        explain: "ready",
    };
    judge(&seen(&d, connection), &valid, &mut misses);

    // Damaged snapshots: the server answers, the entry cannot be trusted.
    let original = recorded(connection, pg);
    let id = latest_id(connection, pg);
    for (case, damaged) in [
        ("malformed state", "{not json"),
        ("future state version", "{\"version\":999}"),
    ] {
        on_server(
            connection,
            &format!("UPDATE {} SET state_json = '{damaged}'", ledger(pg)),
        );
        let unreadable = Expect {
            case,
            doctor: "unreadable",
            doctor_id: Some("state.unreadable"),
            unanswerable: true,
            status: "unreadable",
            status_id: Some("state.unreadable"),
            explain: "unreadable",
        };
        let s = seen(&d, connection);
        judge(&s, &unreadable, &mut misses);
        // The cause is the ledger's own sentence, naming the entry.
        let sentence = format!("ledger entry #{id} is unreadable: ");
        for (who, detail) in [("status", &s.status_detail), ("explain", &s.explain_detail)] {
            if !detail.starts_with(&sentence) {
                misses.push(format!(
                    "{case}: {who} detail {detail:?} lacks {sentence:?}"
                ));
            }
        }
        if !s.doctor_findings.iter().any(|(id, message)| {
            id == "state.unreadable"
                && message.starts_with("audit: ")
                && message.contains(&format!("could not read the ledger: {sentence}"))
        }) {
            misses.push(format!("{case}: doctor message: {:?}", s.doctor_findings));
        }
        on_server(
            connection,
            &format!(
                "UPDATE {} SET state_json = '{}'",
                ledger(pg),
                original.replace('\'', "''")
            ),
        );
    }

    // A login that can read everything pbps asks first but not the ledger.
    let password = "Ledger1817!Control";
    let name = &login.name;
    if pg {
        on_server(
            connection,
            &format!(
                "CREATE ROLE {name} LOGIN NOSUPERUSER PASSWORD '{password}'; \
                 GRANT USAGE ON SCHEMA app, public TO {name}; GRANT SELECT ON {} TO {name};",
                lock(pg)
            ),
        );
    } else {
        on_server(
            server,
            &format!("CREATE LOGIN {name} WITH PASSWORD = '{password}', CHECK_POLICY = OFF;"),
        );
        on_server(
            connection,
            &format!(
                "CREATE USER {name} FOR LOGIN {name}; GRANT VIEW DEFINITION TO {name}; \
                 GRANT SELECT ON {} TO {name};",
                lock(pg)
            ),
        );
    }
    let reader = credentials(connection, name, password, pg);
    on_server(&reader, "SELECT 1");
    assert!(try_on_server(&reader, &format!("SELECT id FROM {}", ledger(pg))).is_err());
    let denied = Expect {
        case: "denied ledger read",
        doctor: "unreadable",
        doctor_id: Some("state.unreadable"),
        unanswerable: true,
        status: "unreadable",
        status_id: Some("state.unreadable"),
        explain: "unreadable",
    };
    let s = seen(&d, &reader);
    judge(&s, &denied, &mut misses);
    let sentence = if pg {
        "permission denied for table __pbps_state"
    } else {
        "permission was denied on the object '__pbps_state'"
    };
    for (who, detail) in [("status", &s.status_detail), ("explain", &s.explain_detail)] {
        if !detail.contains(sentence) {
            misses.push(format!("denied ledger read: {who} detail {detail:?}"));
        }
    }
    if !s.doctor_findings.iter().any(|(id, message)| {
        id == "state.unreadable" && message.contains("could not read the ledger: ")
    }) {
        misses.push(format!(
            "denied ledger read: doctor: {:?}",
            s.doctor_findings
        ));
    }

    // An emptied ledger is a ledger, not an unreadable one.
    on_server(connection, &format!("DELETE FROM {}", ledger(pg)));
    let empty = Expect {
        case: "empty ledger",
        doctor: "uninitialized",
        doctor_id: Some("state.uninitialized"),
        unanswerable: false,
        status: "uninitialized",
        status_id: Some("state.uninitialized"),
        explain: "uninitialized",
    };
    judge(&seen(&d, connection), &empty, &mut misses);

    assert!(misses.is_empty(), "{}", misses.join("\n"));
}

/// Wrong credentials and a refused connection never reached the ledger.
pub fn connection_failures(server: &str, pg: bool) {
    let login = Login {
        server: server.to_owned(),
        name: format!("pbps_conn1817_{}", std::process::id()),
        pg,
    };
    let own = OwnDatabase::new(server, "connection_failures1817");
    let connection = own.connection();
    let d = prepare(pg, "connection-failures1817");
    if pg {
        on_server(connection, "CREATE SCHEMA app");
    }
    let bootstrapped = d.run(&["bootstrap", "--db", connection]);
    assert_eq!(code(&bootstrapped), 0, "{}", stderr(&bootstrapped));
    let planned = d.run(&["plan", "--out", plan_path(&d).to_str().unwrap()]);
    assert_eq!(code(&planned), 0, "{}", stderr(&planned));
    let password = "Conn1817!Control";
    let name = &login.name;
    if pg {
        on_server(
            connection,
            &format!("CREATE ROLE {name} LOGIN NOSUPERUSER PASSWORD '{password}'"),
        );
    } else {
        on_server(
            server,
            &format!("CREATE LOGIN {name} WITH PASSWORD = '{password}', CHECK_POLICY = OFF;"),
        );
    }
    let mut misses = Vec::new();
    let unreachable = |case| Expect {
        case,
        doctor: "unreachable",
        doctor_id: Some("environment.unreachable"),
        unanswerable: true,
        status: "unreachable",
        status_id: Some("environment.unreachable"),
        explain: "unreachable",
    };
    let wrong = credentials(connection, name, "Wrong1817!Password", pg);
    judge(
        &seen(&d, &wrong),
        &unreachable("wrong credentials"),
        &mut misses,
    );
    judge(
        &seen(&d, &refused(connection, pg)),
        &unreachable("refused connection"),
        &mut misses,
    );
    assert!(misses.is_empty(), "{}", misses.join("\n"));
}

/// What `status` said about one database, from its JSON envelope.
struct Row {
    exit: i32,
    state: String,
    detail: String,
    last_entry: bool,
    ids: Vec<String>,
}

fn status_row(d: &Demo, connection: &str) -> Row {
    let (exit, report) = envelope(d, connection, &["status"]);
    let row = &report["data"][0];
    Row {
        exit,
        state: text(&row["state"]),
        detail: text(&row["detail"]),
        last_entry: row["last_entry"].is_i64(),
        ids: report["findings"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| text(&f["id"]))
            .collect(),
    }
}

/// A login that can read the ledger and then cannot read what the catalog
/// holds: the declared rows of a table, and the catalog view itself. Each is
/// `catalog-unreadable` with the engine's own sentence, never `unreachable`;
/// the ledger's facts stay on the row, and a repaired grant reads `ok`.
pub fn catalog_states(server: &str, pg: bool) {
    let login = Login {
        server: server.to_owned(),
        name: format!("pbps_catalog3216_{}", std::process::id()),
        pg,
    };
    let own = OwnDatabase::new(server, "catalog_states3216");
    let connection = own.connection();
    let d = prepare(pg, "catalog-states3216");
    let schema = if pg { "app" } else { "dbo" };
    let product = format!("{schema}.product");
    let file = d.dir.join(format!("schema/{schema}.product.yml"));
    let table = std::fs::read_to_string(&file).unwrap();
    std::fs::write(
        &file,
        format!("{table}data:\n  mode: ensure\n  rows:\n    A: {{label: first}}\n"),
    )
    .unwrap();
    d.commit();
    if pg {
        on_server(connection, "CREATE SCHEMA app");
    }
    let bootstrapped = d.run(&["bootstrap", "--db", connection]);
    assert_eq!(
        code(&bootstrapped),
        0,
        "{}{}",
        stdout(&bootstrapped),
        stderr(&bootstrapped)
    );

    let password = "Catalog3216!Control";
    let name = &login.name;
    if pg {
        on_server(
            connection,
            &format!(
                "CREATE ROLE {name} LOGIN NOSUPERUSER PASSWORD '{password}'; \
                 GRANT USAGE ON SCHEMA app, public TO {name}; \
                 GRANT SELECT ON {}, {} TO {name};",
                ledger(pg),
                lock(pg)
            ),
        );
    } else {
        on_server(
            server,
            &format!("CREATE LOGIN {name} WITH PASSWORD = '{password}', CHECK_POLICY = OFF;"),
        );
        on_server(
            connection,
            &format!(
                "CREATE USER {name} FOR LOGIN {name}; GRANT VIEW DEFINITION TO {name}; \
                 GRANT SELECT ON {} TO {name}; GRANT SELECT ON {} TO {name};",
                ledger(pg),
                lock(pg)
            ),
        );
    }
    let reader = credentials(connection, name, password, pg);
    on_server(&reader, &format!("SELECT id FROM {}", ledger(pg)));
    assert!(try_on_server(&reader, &format!("SELECT code FROM {product}")).is_err());

    // The ledger reads; the declared rows do not.
    let rows_sentence = if pg {
        "permission denied for table product"
    } else {
        "permission was denied on the object 'product'"
    };
    // The catalog view itself, with the declared table readable.
    let catalog_sentence = if pg {
        "permission denied for table pg_class"
    } else {
        "permission was denied on the object 'sql_modules'"
    };
    let mut misses = Vec::new();
    let mut judge = |case: &str, row: &Row, sentence: Option<&str>| {
        let want = if sentence.is_some() {
            "catalog-unreadable"
        } else {
            "ok"
        };
        if row.state != want {
            misses.push(format!("{case}: state {:?}, wanted {want:?}", row.state));
        }
        if row.exit != 0 {
            misses.push(format!("{case}: `status` exits 0, got {}", row.exit));
        }
        let ids: &[&str] = if sentence.is_some() {
            &["environment.unreadable"]
        } else {
            &[]
        };
        if row.ids != ids {
            misses.push(format!("{case}: findings {:?}, wanted {ids:?}", row.ids));
        }
        if let Some(sentence) = sentence {
            if !row.detail.contains(sentence) {
                misses.push(format!(
                    "{case}: detail {:?} lacks {sentence:?}",
                    row.detail
                ));
            }
            if !row.last_entry {
                misses.push(format!("{case}: the ledger's last entry was dropped"));
            }
        }
    };
    judge("denied rows", &status_row(&d, &reader), Some(rows_sentence));

    on_server(connection, &format!("GRANT SELECT ON {product} TO {name}"));
    judge("repaired rows", &status_row(&d, &reader), None);

    if pg {
        on_server(
            connection,
            "REVOKE SELECT ON pg_catalog.pg_class FROM PUBLIC",
        );
    } else {
        on_server(
            connection,
            &format!("DENY SELECT ON OBJECT::sys.sql_modules TO {name}"),
        );
    }
    judge(
        "denied catalog",
        &status_row(&d, &reader),
        Some(catalog_sentence),
    );

    // Negative: the connection step is still `unreachable`, beside it.
    let refused = status_row(&d, &refused(connection, pg));
    if refused.state != "unreachable" || refused.ids != ["environment.unreachable"] {
        misses.push(format!(
            "refused connection: {:?} {:?}",
            refused.state, refused.ids
        ));
    }
    assert!(misses.is_empty(), "{}", misses.join("\n"));
}
