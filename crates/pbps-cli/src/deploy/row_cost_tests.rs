//! What a declared row costs against PostgreSQL, counted rather than timed
//! (#3234, DEC-3234.1, DEC-2121.1), and the refusals that must not move.

use super::*;
use crate::test_pg::TestDb;
use pbps_db::Driver;
use pbps_db::request_count::{Counts, counted};
use std::collections::BTreeMap;
use std::path::PathBuf;

/// Two sizes under one alias batch, so the difference between them is rows.
const FEW: u64 = 3;
const MANY: u64 = 13;

/// A project of one reference table, and the empty database it deploys to.
struct Case {
    dir: PathBuf,
    database: TestDb,
}

impl Case {
    async fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "pbps-row-cost-{tag}-{}-{}",
            std::process::id(),
            rand::random::<u64>()
        ));
        std::fs::create_dir_all(dir.join("schema")).unwrap();
        let database = TestDb::create(&format!("row_cost_{tag}")).await;
        database
            .connect()
            .await
            .execute("CREATE SCHEMA app")
            .await
            .unwrap();
        let case = Self { dir, database };
        case.configure("");
        case
    }

    fn configure(&self, extra: &str) {
        std::fs::write(
            self.dir.join("pbps.yml"),
            format!("dialect: postgres\nunmanaged: ignore\n{extra}"),
        )
        .unwrap();
    }

    /// Declares `app.product` holding exactly `rows`, as `code` to `label`.
    fn declare(&self, rows: &BTreeMap<String, &str>) {
        self.declare_table("", rows);
    }

    /// The table with a CHECK that refuses the label `refused`.
    fn declare_checked(&self, rows: &BTreeMap<String, &str>) {
        self.declare_table("checks:\n  ck_label: \"label <> 'refused'\"\n", rows);
    }

    fn declare_table(&self, checks: &str, rows: &BTreeMap<String, &str>) {
        let rows: String = rows
            .iter()
            .map(|(code, label)| format!("    {code}: {{label: {label}}}\n"))
            .collect();
        std::fs::write(
            self.dir.join("schema/product.yml"),
            format!(
                "table: app.product\ncolumns:\n  code: {{type: varchar(32), nullable: false}}\n  label: {{type: varchar(32)}}\nprimary_key: {{name: pk_product, columns: [code]}}\n{checks}data:\n  mode: exact\n  rows:\n{rows}"
            ),
        )
        .unwrap();
    }

    fn project(&self) -> Project {
        Project::load(&self.dir.join("pbps.yml")).unwrap()
    }

    fn target(&self) -> Target {
        db::target_from_connection(self.database.connection(), Driver::Postgres)
    }

    fn declarations(&self, project: &Project) -> services::Declarations {
        let loaded = crate::load(project, &pbps_pg::Postgres::new()).unwrap();
        let existing = crate::read_ids_opt(project).unwrap().unwrap_or_default();
        let resolved = pbps_diff::resolve_with_annotations(
            &loaded.schema,
            &existing,
            &loaded.intents,
            loaded.intents.len(),
            &pbps_diff::Context {
                operator: "tester".into(),
                today: "2026-12-05".into(),
            },
        )
        .unwrap();
        crate::ids_store::write(project, &resolved.ids).unwrap();
        services::Declarations {
            loaded,
            ids: resolved.ids,
            replayed: false,
        }
    }

    /// `None` when it built, and otherwise what it said.
    async fn bootstrap(&self) -> (Option<String>, Counts) {
        let project = self.project();
        let target = self.target();
        let declarations = self.declarations(&project);
        let dialect = crate::dialect(&project).unwrap();
        let (built, counts) = counted(Box::pin(bootstrap_async(
            &project,
            Some(&target),
            None,
            false,
            declarations,
            dialect,
            "tester",
            CatalogWarnings::Human(&CatalogSaid::default()),
        )))
        .await;
        let refused = match built {
            Ok(services::Bootstrap::Built(built)) => {
                built.released.unwrap();
                None
            }
            Ok(services::Bootstrap::Failed { error, .. }) => Some(format!("{error:#}")),
            Ok(services::Bootstrap::Script) => panic!("a target was given"),
            Err(error) => Some(format!("{error:#}")),
        };
        (refused, counts)
    }

    /// Plans against the database and applies that plan, counting the apply.
    /// `between` is run on the database after the plan and before the apply.
    async fn apply(&self, between: &str) -> (Option<String>, Counts) {
        let project = self.project();
        let target = self.target();
        let services::PlanResult::Planned(planned) = Box::pin(plan_db_selected(
            &project,
            &target,
            self.declarations(&project),
            crate::dialect(&project).unwrap(),
            false,
            false,
            true,
            None,
            true,
            None,
            &mut Vec::new(),
            None,
        ))
        .await
        .unwrap() else {
            panic!("the plan was refused");
        };
        let wire = planned.artifact.wire().clone();
        let checksum = wire.wire_fingerprint();
        let allow = wire.changes.gated_risks();
        if !between.is_empty() {
            self.database
                .connect()
                .await
                .execute(between)
                .await
                .unwrap();
        }
        let request = ApplyRequest {
            plan_path: std::path::Path::new("plan.json"),
            approved_checksum: &checksum,
            allow: &allow,
            staged: false,
            resume: false,
        };
        let dialect = crate::dialect(&project).unwrap();
        let (applied, counts) = counted(Box::pin(services::apply_async(
            &project, &target, &request, &wire, &checksum, &dialect, "tester", None,
        )))
        .await;
        let refused = match applied {
            Ok(services::Attempt::Applied { released, .. }) => {
                released.unwrap();
                None
            }
            Ok(services::Attempt::Failed { error, .. }) => Some(format!("{error:#}")),
            Ok(services::Attempt::Empty) => panic!("the plan had changes"),
            Err(error) => Some(format!("{error:#}")),
        };
        (refused, counts)
    }

    async fn texts(&self, query: &str) -> Vec<String> {
        self.database
            .connect()
            .await
            .query(query)
            .await
            .unwrap()
            .iter()
            .map(|row| row.try_get_at::<&str>(0).unwrap().unwrap().to_owned())
            .collect()
    }

    async fn rows(&self) -> Vec<String> {
        self.texts("SELECT pg_catalog.concat(code, '=', label) FROM app.product ORDER BY code")
            .await
    }

    async fn ledger(&self) -> Vec<String> {
        self.texts("SELECT kind::text FROM public.__pbps_state ORDER BY id")
            .await
    }

    async fn drop(self) {
        std::fs::remove_dir_all(&self.dir).unwrap();
        self.database.drop().await;
    }
}

fn rows(count: u64, label: &'static str) -> BTreeMap<String, &'static str> {
    (1..=count)
        .map(|n| (format!("sku_{n:02}"), label))
        .collect()
}

/// What one more row adds, from two runs that differ only in their rows.
fn per_row(few: Counts, many: Counts) -> (f64, f64) {
    let slope = |a: u64, b: u64| (b - a) as f64 / (MANY - FEW) as f64;
    (
        slope(few.requests, many.requests),
        slope(few.parses, many.parses),
    )
}

#[derive(Clone, Copy)]
enum Step {
    Bootstrap,
    Insert,
    Update,
    Delete,
}

/// The counts of the command that writes `count` rows by `step`.
async fn measure(tag: &str, step: Step, count: u64) -> Counts {
    let case = Case::new(&format!("{tag}{count}")).await;
    // One row that stays, so that every step starts from a built database.
    let kept = || BTreeMap::from([("kept".to_owned(), "a")]);
    let with_kept = |mut declared: BTreeMap<String, &'static str>| {
        declared.extend(kept());
        declared
    };
    let (before, after) = match step {
        Step::Bootstrap => (rows(count, "a"), None),
        Step::Insert => (kept(), Some(with_kept(rows(count, "a")))),
        Step::Update => (
            with_kept(rows(count, "a")),
            Some(with_kept(rows(count, "b"))),
        ),
        Step::Delete => (with_kept(rows(count, "a")), Some(kept())),
    };
    case.declare(&before);
    let (refused, mut counts) = case.bootstrap().await;
    assert_eq!(refused, None);
    let mut expected = before;
    if let Some(after) = after {
        case.declare(&after);
        let (refused, applied) = case.apply("").await;
        assert_eq!(refused, None);
        counts = applied;
        expected = after;
    }
    let expected: Vec<String> = expected
        .iter()
        .map(|(code, label)| format!("{code}={label}"))
        .collect();
    assert_eq!(case.rows().await, expected, "the step did its work");
    case.drop().await;
    counts
}

/// Holds one more row to at most `requests` requests and `parses` parses.
///
/// Losing the empty-set early returns raises the requests. Losing the reuse of
/// the guard's statements raises the parses and leaves the requests alone.
fn row_cost_is_at_most(tag: &str, step: Step, requests: u32, parses: u32) {
    db::runtime().unwrap().block_on(async {
        let few = measure(tag, step, FEW).await;
        let many = measure(tag, step, MANY).await;
        let (request_slope, parse_slope) = per_row(few, many);
        println!("{tag}: {request_slope} requests and {parse_slope} parses a row");
        // An upper bound passes on a counter that saw nothing, so each has a
        // floor: every row has lookups the guard does not keep, parsed again.
        assert!(
            request_slope >= 1.0 && parse_slope >= 1.0,
            "the rows were counted: {few:?} {many:?}"
        );
        assert!(
            request_slope <= f64::from(requests),
            "{request_slope} requests a row, at most {requests}: {few:?} {many:?}"
        );
        assert!(
            parse_slope <= f64::from(parses),
            "{parse_slope} parses a row, at most {parses}: {few:?} {many:?}"
        );
    });
}

#[test]
#[ignore = "needs a live PostgreSQL; set PBPS_TEST_PG_DB (see scripts/live-tests-pg.sh)"]
fn a_bootstrapped_row_costs_a_bounded_number_of_requests_and_parses() {
    row_cost_is_at_most("boot", Step::Bootstrap, 9, 5);
}

#[test]
#[ignore = "needs a live PostgreSQL; set PBPS_TEST_PG_DB (see scripts/live-tests-pg.sh)"]
fn an_inserted_row_costs_a_bounded_number_of_requests_and_parses() {
    row_cost_is_at_most("insert", Step::Insert, 15, 8);
}

#[test]
#[ignore = "needs a live PostgreSQL; set PBPS_TEST_PG_DB (see scripts/live-tests-pg.sh)"]
fn an_updated_row_costs_a_bounded_number_of_requests_and_parses() {
    row_cost_is_at_most("update", Step::Update, 17, 8);
}

#[test]
#[ignore = "needs a live PostgreSQL; set PBPS_TEST_PG_DB (see scripts/live-tests-pg.sh)"]
fn a_deleted_row_costs_a_bounded_number_of_requests_and_parses() {
    row_cost_is_at_most("delete", Step::Delete, 42, 22);
}

/// A row the server refuses in the middle of the rows: the step fails whole,
/// names that row, and leaves what was there.
#[test]
#[ignore = "needs a live PostgreSQL; set PBPS_TEST_PG_DB (see scripts/live-tests-pg.sh)"]
fn a_row_refused_in_the_middle_fails_the_whole_step_and_is_named() {
    db::runtime().unwrap().block_on(async {
        let case = Case::new("refused").await;
        let mut declared = rows(5, "a");
        declared.insert("sku_03".to_owned(), "refused");
        case.declare_checked(&declared);
        let (refused, _) = case.bootstrap().await;
        let refused = refused.expect("the CHECK refuses the third row");
        assert!(
            refused.contains("sku_03") && !refused.contains("sku_02"),
            "{refused}"
        );
        assert!(refused.contains("ck_label"), "{refused}");
        assert_eq!(
            case.texts("SELECT pg_catalog.count(*)::text FROM pg_catalog.pg_class WHERE oid = pg_catalog.to_regclass('app.product')").await,
            ["0"],
            "nothing of the bootstrap stayed"
        );

        case.declare_checked(&rows(1, "a"));
        assert_eq!(case.bootstrap().await.0, None);
        let before = case.ledger().await;
        case.declare_checked(&declared);
        let (refused, _) = case.apply("").await;
        let refused = refused.expect("the CHECK refuses the third row");
        assert!(
            refused.contains("the database rejected this statement") && refused.contains("sku_03"),
            "{refused}"
        );
        assert_eq!(case.rows().await, ["sku_01=a"], "the second row went back");
        let after = case.ledger().await;
        assert_eq!(after[..before.len()], before[..]);
        // SPEC 7.5: the ledger records the failed attempt, one entry of it.
        assert_eq!(after[before.len()..], ["failed"], "{after:?}");
        case.drop().await;
    });
}

/// The roles are asked about even when the plan names no type, which is when
/// no per-column read would report one (DEC-3234.1).
#[test]
#[ignore = "needs a live PostgreSQL; set PBPS_TEST_PG_DB (see scripts/live-tests-pg.sh)"]
fn apply_refuses_a_missing_trusted_role_when_the_plan_references_no_type() {
    db::runtime().unwrap().block_on(async {
        let case = Case::new("trusted").await;
        let role = format!("pbps_row_cost_{}", std::process::id());
        case.database
            .connect()
            .await
            .execute(&format!("DROP ROLE IF EXISTS {role}; CREATE ROLE {role}"))
            .await
            .unwrap();
        case.configure(&format!("trusted_roles: [{role}]\n"));
        case.declare(&rows(1, "a"));
        assert_eq!(case.bootstrap().await.0, None);
        case.declare(&rows(2, "a"));
        let (refused, _) = case.apply(&format!("DROP ROLE {role}")).await;
        let refused = refused.expect("the role does not exist");
        assert!(
            refused.contains("trusted_roles names roles that do not exist")
                && refused.contains(&role),
            "{refused}"
        );
        assert_eq!(case.rows().await, ["sku_01=a"]);
        case.drop().await;
    });
}
