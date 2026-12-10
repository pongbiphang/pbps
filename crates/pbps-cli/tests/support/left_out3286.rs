//! An index or an exclusion `pull` leaves out for a package the project does not
//! manage stays out of every later read of that database: the state never holds
//! it, so no plan proposes to drop what nobody declared (#3286, DEC-3286.1).

use super::{
    Demo, OwnDatabase, Pg, code, latest_snapshot, on_server, plan_checksum, scalar, stderr, stdout,
    succeeds,
};
use std::process::Output;

fn said(output: &Output) -> String {
    format!("{}{}", stdout(output), stderr(output))
}

/// `pg_trgm` installed and declared by nobody, with every way a table can use
/// it: an index, an exclusion, a partitioned index and a partition's own index
/// and exclusion. The `_plain` indexes are the ones the project holds.
const SETUP: &str = "CREATE SCHEMA ext; CREATE EXTENSION pg_trgm SCHEMA ext; CREATE SCHEMA app;
    CREATE TABLE app.docs (id integer PRIMARY KEY, body text, title text, n integer, note text,
        CONSTRAINT docs_title_excl EXCLUDE USING gist
            (title ext.gist_trgm_ops WITH OPERATOR(ext.%)));
    CREATE INDEX docs_fuzzy ON app.docs USING gist (body ext.gist_trgm_ops);
    CREATE INDEX docs_plain ON app.docs (n);
    CREATE TABLE app.parts (id integer NOT NULL, body text, n integer) PARTITION BY RANGE (id);
    CREATE TABLE app.parts_low PARTITION OF app.parts FOR VALUES FROM (0) TO (10);
    CREATE INDEX parts_fuzzy ON app.parts USING gin (body ext.gin_trgm_ops);
    CREATE INDEX parts_plain ON app.parts (n);
    CREATE INDEX parts_low_own ON app.parts_low USING gist (body ext.gist_trgm_ops);
    ALTER TABLE app.parts_low ADD CONSTRAINT parts_low_excl EXCLUDE USING gist
        (body ext.gist_trgm_ops WITH OPERATOR(ext.%));
    COMMENT ON INDEX app.docs_fuzzy IS 'left out';
    COMMENT ON CONSTRAINT docs_title_excl ON app.docs IS 'left out';
    COMMENT ON INDEX app.docs_plain IS 'held'";

/// Each part left out, by what it is: the line names an exclusion constraint
/// as one, not as an index.
const LEFT_OUT: [(&str, &str, &str); 5] = [
    ("index", "docs_fuzzy", "app.docs"),
    ("exclusion constraint", "docs_title_excl", "app.docs"),
    ("index", "parts_fuzzy", "app.parts"),
    ("exclusion constraint", "parts_low_excl", "app.parts_low"),
    ("index", "parts_low_own", "app.parts_low"),
];

fn left_out_line(kind: &str, name: &str, table: &str) -> String {
    format!("{kind} `{name}` on `{table}` was left out")
}

fn names_what_is_left_out(output: &Output) {
    for (kind, name, table) in LEFT_OUT {
        let line = left_out_line(kind, name, table);
        assert!(said(output).contains(&line), "{line}:\n{}", said(output));
        // Negative: an exclusion constraint is not called an index.
        let wrong = left_out_line("index", name, table);
        assert_eq!(
            said(output).contains(&wrong),
            kind == "index",
            "{wrong}:\n{}",
            said(output)
        );
    }
}

/// A command that reads the database more than once says each part once.
fn names_each_left_out_part_once(output: &Output) {
    for (kind, name, table) in LEFT_OUT {
        let line = left_out_line(kind, name, table);
        assert_eq!(
            said(output).matches(&line).count(),
            1,
            "{line}:\n{}",
            said(output)
        );
    }
}

/// The indexes and exclusions the newest state entry holds, as `table/name`.
fn recorded(connection: &str) -> Vec<String> {
    latest_snapshot(connection)
        .schema
        .tables
        .iter()
        .flat_map(|(table, held)| {
            held.indexes
                .keys()
                .chain(held.exclude.keys())
                .map(move |name| format!("{}/{}", table.shown(), name.shown()))
        })
        .collect()
}

const HELD: [&str; 2] = ["app.docs/docs_plain", "app.parts/parts_plain"];

/// The indexes and exclusions the newest state entry holds a comment for.
fn described(connection: &str) -> Vec<String> {
    latest_snapshot(connection)
        .schema
        .tables
        .iter()
        .flat_map(|(table, held)| {
            held.part_descriptions
                .indexes
                .keys()
                .chain(held.part_descriptions.exclude.keys())
                .map(move |name| format!("{}/{}", table.shown(), name.shown()))
        })
        .collect()
}

/// `status` names everything left out, as warnings beside a state of `ok`.
fn status_names_what_is_left_out(d: &Demo, connection: &str) {
    let env = [("PBPS_TEST_LEFT3286", connection)];
    let status = d.run_with_env(&["status", "--format", "json"], &env);
    assert_eq!(code(&status), 0, "{}", said(&status));
    let report: serde_json::Value = serde_json::from_str(&stdout(&status)).unwrap();
    assert_eq!(report["data"][0]["state"], "ok", "{report}");
    let findings = report["findings"].as_array().unwrap();
    assert!(
        findings.iter().all(|f| f["id"] == "state.left-out"),
        "{report}"
    );
    assert_eq!(findings.len(), LEFT_OUT.len(), "{report}");
    let text = succeeds(d.run_with_env(&["status"], &env));
    for (kind, name, table) in LEFT_OUT {
        let line = left_out_line(kind, name, table);
        assert!(
            findings
                .iter()
                .any(|f| f["message"].as_str().unwrap().contains(&line)),
            "{line}: {report}"
        );
        assert!(stdout(&text).contains(&line), "{line}: {}", said(&text));
    }
}

/// A constraint's name stays its table's: a `CHECK` or a foreign key cannot
/// take a left-out exclusion's there, nor a `CHECK` above its partition, which
/// the engine copies down. Another table takes the name, and the apply with it.
fn a_left_out_exclusion_keeps_its_constraint_name(d: &Demo, connection: &str) {
    let docs = d.dir.join("schema/app.docs.yml");
    let parts = d.dir.join("schema/app.parts.yml");
    let docs_was = std::fs::read_to_string(&docs).unwrap();
    let parts_was = std::fs::read_to_string(&parts).unwrap();
    let check = |name: &str| format!("\nchecks:\n  {name}:\n    expression: n > 0\n");
    let key =
        "\nforeign_keys:\n  docs_title_excl:\n    columns: [n]\n    references: app.docs(id)\n";
    for (path, was, declared, holder) in [
        (&docs, &docs_was, check("docs_title_excl"), "app.docs"),
        (&docs, &docs_was, key.to_owned(), "app.docs"),
        (&parts, &parts_was, check("parts_low_excl"), "app.parts_low"),
    ] {
        std::fs::write(path, format!("{was}{declared}")).unwrap();
        succeeds(d.run(&["plan"]));
        let taken = d.run(&["plan", "--db", connection]);
        assert_eq!(code(&taken), 1, "{declared}: {}", said(&taken));
        let named = format!("already has a constraint of that name on `{holder}`");
        assert!(said(&taken).contains(&named), "{}", said(&taken));
        std::fs::write(path, was).unwrap();
    }

    // Negative: the same name on a table that holds no constraint of it.
    std::fs::write(&parts, format!("{parts_was}{}", check("docs_title_excl"))).unwrap();
    succeeds(d.run(&["plan"]));
    d.commit();
    let plan = d.dir.join("elsewhere.json");
    let plan_path = plan.to_str().unwrap();
    succeeds(d.run(&["plan", "--db", connection, "--out", plan_path]));
    let checksum = plan_checksum(&plan);
    succeeds(d.run(&[
        "apply",
        "--db",
        connection,
        "--plan",
        plan_path,
        "--checksum",
        &checksum,
        "--allow",
        "constraint",
    ]));
    no_changes(d, connection);
}

/// A retype rebuilds an exclusion that holds the column, which the plan states
/// for a managed one. A left-out one has no definition to restate, so the plan
/// is refused and names it; an index is rebuilt silently for a managed one too.
/// A drop takes a left-out index or exclusion with the column, which no line of
/// the plan names, so it is refused for either.
fn a_left_out_exclusion_refuses_a_retype_of_its_column(d: &Demo, connection: &str) {
    let retype = |file: &str, column: &str, to: &str| retyped_plan(d, connection, file, column, to);
    // On the table, and on a partition below the table that is retyped.
    for (file, column, exclusion, holder) in [
        (
            "schema/app.docs.yml",
            "title",
            "docs_title_excl",
            "app.docs",
        ),
        (
            "schema/app.parts.yml",
            "body",
            "parts_low_excl",
            "app.parts_low",
        ),
    ] {
        let planned = retype(file, column, "varchar(100)");
        assert_eq!(code(&planned), 1, "{column}: {}", said(&planned));
        let named = format!("exclusion constraint `{exclusion}` on `{holder}` holds column");
        assert!(said(&planned).contains(&named), "{}", said(&planned));
        // The remedy names the package and the step that records the part.
        assert!(
            said(&planned).contains(
                "pbps pull --extension pg_trgm, then record it with `pbps baseline --reason ...`"
            ),
            "{}",
            said(&planned)
        );
    }
    // A retype that keeps the stored bytes and the operator class leaves the
    // exclusion's index alone (measured on 16 and 18), so no row can refuse it
    // and the plan states the change. `text` to `varchar` is one; `varchar(100)`
    // above rewrites the column and is still refused.
    let kept = retype("schema/app.docs.yml", "title", "varchar");
    assert_eq!(code(&kept), 0, "{}", said(&kept));
    assert!(
        said(&kept).contains("title type text -> character varying"),
        "{}",
        said(&kept)
    );
    assert!(!said(&kept).contains("holds column"), "{}", said(&kept));
    // Negative: a column only a left-out index holds is planned as a managed
    // index's is, and so is one no left-out part holds.
    for (column, to) in [("body", "varchar(100)"), ("n", "bigint")] {
        let planned = retype("schema/app.docs.yml", column, to);
        assert_eq!(code(&planned), 0, "{column}: {}", said(&planned));
        let changing = format!("app.docs.{column}");
        assert!(said(&planned).contains(&changing), "{}", said(&planned));
    }

    // A drop takes each with the column, in no statement of the plan.
    // The drop's recorded reason is the identity file's change, put back after.
    let drop =
        |file: &str, table: &str, column: &str| dropped_plan(d, connection, file, table, column);
    for (file, table, column, held) in [
        (
            "schema/app.docs.yml",
            "app.docs",
            "title",
            &["exclusion constraint `docs_title_excl` on `app.docs`"][..],
        ),
        (
            "schema/app.docs.yml",
            "app.docs",
            "body",
            &["index `docs_fuzzy` on `app.docs`"],
        ),
        (
            "schema/app.parts.yml",
            "app.parts",
            "body",
            &[
                "exclusion constraint `parts_low_excl` on `app.parts_low`",
                "index `parts_fuzzy` on `app.parts`",
                "index `parts_low_own` on `app.parts_low`",
            ],
        ),
    ] {
        let planned = drop(file, table, column);
        assert_eq!(code(&planned), 1, "{column}: {}", said(&planned));
        for part in held {
            let named = format!("{part} holds column `{column}`");
            assert!(said(&planned).contains(&named), "{}", said(&planned));
        }
    }
    // Negative: a column no part holds still drops.
    let planned = drop("schema/app.docs.yml", "app.docs", "note");
    assert_eq!(code(&planned), 0, "{}", said(&planned));
    assert!(
        said(&planned).contains("drop column note"),
        "{}",
        said(&planned)
    );
}

/// `plan --db` after the column `column` of the table file `file` is declared as
/// `to`; the file is put back.
fn retyped_plan(d: &Demo, connection: &str, file: &str, column: &str, to: &str) -> Output {
    let path = d.dir.join(file);
    let was = std::fs::read_to_string(&path).unwrap();
    // `n` is a YAML boolean, so the loader writes it quoted.
    let from = ["", "\""]
        .map(|quote| format!("\n  {quote}{column}{quote}:\n    type: "))
        .into_iter()
        .find(|from| was.contains(from.as_str()))
        .expect("the column");
    let at = was.find(&from).unwrap() + from.len();
    let end = at + was[at..].find('\n').unwrap();
    std::fs::write(&path, format!("{}{to}{}", &was[..at], &was[end..])).unwrap();
    succeeds(d.run(&["plan"]));
    let planned = d.run(&["plan", "--db", connection]);
    std::fs::write(&path, was).unwrap();
    planned
}

/// `plan --db` after `table.column` is dropped by `pbps drop` and left out of the
/// declarations. The drop's recorded reason is the identity file's change, put
/// back after, with the declarations.
fn dropped_plan(d: &Demo, connection: &str, file: &str, table: &str, column: &str) -> Output {
    dropped_plan_as(d, connection, file, table, column, &[], true)
}

/// [`dropped_plan`] with more arguments for `plan --db`. With `restore` false
/// the drop and the declarations stay, committed, so that the plan the
/// arguments save is one `apply` can run.
fn dropped_plan_as(
    d: &Demo,
    connection: &str,
    file: &str,
    table: &str,
    column: &str,
    more: &[&str],
    restore: bool,
) -> Output {
    let path = d.dir.join(file);
    let was = std::fs::read_to_string(&path).unwrap();
    let ids = d.dir.join(".pbps/ids");
    let kept: Vec<_> = std::fs::read_dir(&ids)
        .unwrap()
        .map(|entry| {
            let path = entry.unwrap().path();
            let text = std::fs::read(&path).unwrap();
            (path, text)
        })
        .collect();
    let mut skipping = false;
    let declared: Vec<&str> = was
        .lines()
        .filter(|line| {
            let key = line.trim_start_matches([' ', '"']);
            if !line.starts_with(' ') {
                skipping = false;
            } else if line.starts_with("  ") && !line.starts_with("   ") {
                skipping = key.starts_with(column) && key[column.len()..].starts_with(['"', ':']);
            }
            !skipping
        })
        .collect();
    std::fs::write(&path, declared.join("\n") + "\n").unwrap();
    succeeds(d.run(&["drop", &format!("{table}.{column}"), "--reason", "left out"]));
    if !restore {
        d.commit();
    }
    let mut planning = vec!["plan", "--db", connection];
    planning.extend_from_slice(more);
    let planned = d.run(&planning);
    if restore {
        std::fs::write(&path, was).unwrap();
        for (path, text) in kept {
            std::fs::write(path, text).unwrap();
        }
    }
    planned
}

fn standing(connection: &str) -> i64 {
    scalar(
        connection,
        "SELECT count(*) FROM pg_class WHERE relkind IN ('i', 'I') AND relname IN \
         ('docs_fuzzy', 'docs_title_excl', 'parts_fuzzy', 'parts_low_excl', \
         'parts_low_own')",
    )
}

fn no_changes(d: &Demo, connection: &str) {
    let plan = d.run(&["plan", "--db", connection]);
    assert_eq!(code(&plan), 0, "{}", said(&plan));
    assert!(stdout(&plan).contains("No changes"), "{}", said(&plan));
}

/// A column added to `app.docs`, planned and applied, ordinary or staged. The
/// apply reads the database back and compares it with what it planned.
fn applies_a_column(d: &Demo, connection: &str, column: &str, staged: bool) -> Output {
    let path = d.dir.join("schema/app.docs.yml");
    let table = std::fs::read_to_string(&path).unwrap();
    let added = format!("columns:\n  {column}:\n    type: text\n");
    std::fs::write(&path, table.replacen("columns:\n", &added, 1)).unwrap();
    succeeds(d.run(&["plan"]));
    d.commit();
    let plan = d.dir.join(format!("{column}.json"));
    let plan_path = plan.to_str().unwrap();
    let mut planning = vec!["plan", "--db", connection, "--out", plan_path];
    if staged {
        planning.push("--staged");
    }
    succeeds(d.run(&planning));
    let checksum = plan_checksum(&plan);
    let mut applying = vec![
        "apply",
        "--db",
        connection,
        "--plan",
        plan_path,
        "--checksum",
        &checksum,
    ];
    if staged {
        applying.push("--staged");
    }
    succeeds(d.run(&applying))
}

/// `plan --db --format json` carries one finding per part left out.
fn carries_each_left_out_part_once(d: &Demo, connection: &str) {
    let output = succeeds(d.run(&["plan", "--db", connection, "--format", "json"]));
    let report: serde_json::Value = serde_json::from_str(&stdout(&output)).unwrap();
    let findings = report["findings"].as_array().unwrap();
    for (kind, name, table) in LEFT_OUT {
        let line = left_out_line(kind, name, table);
        let n = findings
            .iter()
            .filter(|f| f["message"].as_str().unwrap().contains(&line))
            .count();
        assert_eq!(n, 1, "{line}: {report}");
    }
}

fn what_pull_leaves_out_for_a_package_no_later_read_holds(pg: Pg) {
    pg.run(|server, slug| {
        let own = OwnDatabase::new(server, &format!("left3286-{slug}"));
        let connection = own.connection();
        on_server(connection, SETUP);
        let d = Demo::new(&format!("left3286-{slug}"));
        let environment = "environments:\n  prod:\n    url_env: PBPS_TEST_LEFT3286\n";
        std::fs::write(
            d.dir.join("pbps.yml"),
            format!("dialect: postgres\n{environment}"),
        )
        .unwrap();

        names_what_is_left_out(&succeeds(d.run(&["pull", "--db", connection])));
        d.commit();
        let baselined = succeeds(d.run(&[
            "baseline",
            "--db",
            connection,
            "--reason",
            "adopt as pulled",
        ]));
        assert_eq!(recorded(connection), HELD);
        assert_eq!(described(connection), ["app.docs/docs_plain"]);
        names_what_is_left_out(&baselined);

        no_changes(&d, connection);
        succeeds(d.run(&["verify", "--db", connection]));
        succeeds(d.run(&["snapshot", "--db", connection]));
        assert_eq!(recorded(connection), HELD);
        status_names_what_is_left_out(&d, connection);

        // An apply's read-back, and a staged apply's checkpoints.
        // Each reads more than once, and says each part once.
        names_each_left_out_part_once(&applies_a_column(&d, connection, "added", false));
        names_each_left_out_part_once(&applies_a_column(&d, connection, "staged", true));
        carries_each_left_out_part_once(&d, connection);
        no_changes(&d, connection);
        assert_eq!(recorded(connection), HELD);
        assert_eq!(standing(connection), 5);

        // One made by hand after the baseline is outside the managed set too.
        on_server(
            connection,
            "CREATE INDEX docs_later ON app.docs USING gist (title ext.gist_trgm_ops)",
        );
        succeeds(d.run(&["verify", "--db", connection]));

        // Negative: a held index is still compared. Gone, or replaced by one of
        // the package's under its name, it is drift.
        for by_hand in [
            "DROP INDEX app.docs_plain",
            "CREATE INDEX docs_plain ON app.docs USING gist (body ext.gist_trgm_ops)",
        ] {
            on_server(connection, by_hand);
            let drifted = d.run(&["verify", "--db", connection]);
            assert_eq!(code(&drifted), 2, "{by_hand}: {}", said(&drifted));
            assert!(said(&drifted).contains("docs_plain"), "{}", said(&drifted));
        }
        on_server(
            connection,
            "DROP INDEX app.docs_plain, app.docs_later; CREATE INDEX docs_plain ON app.docs (n)",
        );
        succeeds(d.run(&["verify", "--db", connection]));

        // Negative: a declaration cannot take the name of one left out.
        let path = d.dir.join("schema/app.docs.yml");
        let table = std::fs::read_to_string(&path).unwrap();
        let index = table.replacen(
            "indexes:\n",
            "indexes:\n  docs_fuzzy:\n    columns: [n]\n",
            1,
        );
        let exclusion = format!(
            "{table}\nexclude:\n  docs_title_excl:\n    method: btree\n    keys:\n      \
             - {{column: n, operator: \"=\"}}\n"
        );
        for (name, declared) in [("docs_fuzzy", index), ("docs_title_excl", exclusion)] {
            std::fs::write(&path, declared).unwrap();
            succeeds(d.run(&["plan"]));
            let taken = d.run(&["plan", "--db", connection]);
            assert_eq!(code(&taken), 1, "{name}: {}", said(&taken));
            let named = format!("already has index `app.{name}`");
            assert!(said(&taken).contains(&named), "{}", said(&taken));
        }
        std::fs::write(&path, table).unwrap();
        a_left_out_exclusion_keeps_its_constraint_name(&d, connection);
        a_left_out_exclusion_refuses_a_retype_of_its_column(&d, connection);

        // Negative: with the package managed, the same baseline records them all.
        succeeds(d.run(&[
            "pull",
            "--force",
            "--extension",
            "pg_trgm",
            "--db",
            connection,
        ]));
        d.commit();
        succeeds(d.run(&["baseline", "--db", connection, "--reason", "manage pg_trgm"]));
        assert_eq!(
            recorded(connection),
            [
                "app.docs/docs_fuzzy",
                "app.docs/docs_plain",
                "app.docs/docs_title_excl",
                "app.parts/parts_fuzzy",
                "app.parts/parts_plain",
                "app.parts_low/parts_low_own",
                "app.parts_low/parts_low_excl",
            ]
        );
        assert_eq!(
            described(connection),
            [
                "app.docs/docs_fuzzy",
                "app.docs/docs_plain",
                "app.docs/docs_title_excl",
            ]
        );
        no_changes(&d, connection);
    });
}

/// A table with exclusions under `pg_trgm`, one of them with a predicate.
const REBUILD_SETUP: &str = "CREATE SCHEMA ext; CREATE EXTENSION pg_trgm SCHEMA ext;
    CREATE SCHEMA app;
    CREATE TABLE app.rooms (id integer PRIMARY KEY, code varchar(10), plain varchar(10),
        live boolean NOT NULL DEFAULT true,
        CONSTRAINT rooms_code_excl EXCLUDE USING gist
            (code ext.gist_trgm_ops WITH OPERATOR(ext.%)) WHERE (live),
        CONSTRAINT rooms_plain_excl EXCLUDE USING gist
            (plain ext.gist_trgm_ops WITH OPERATOR(ext.%)))";

/// A retype refuses by what the engine rebuilds, and a drop only by what the
/// project left out (#3286). `varchar(10)` to `varchar(40)` keeps the index
/// file of a plain-key exclusion, and rebuilds one with a predicate or an
/// expression key (`relfilenode`, measured on 16.15 and 18.6): the second is
/// refused, the first is not. (An index of an external partition's own is no
/// left-out part either, and is pinned by the unit test and by the catalog read
/// live; through the CLI the managed read refuses such a partition first, #1533.)
fn a_left_out_part_is_refused_by_what_the_engine_rebuilds_not_by_its_type_pair(pg: Pg) {
    pg.run(|server, slug| {
        let own = OwnDatabase::new(server, &format!("left3286b-{slug}"));
        let connection = own.connection();
        on_server(connection, REBUILD_SETUP);
        let d = Demo::new(&format!("left3286b-{slug}"));
        let environment = "environments:\n  prod:\n    url_env: PBPS_TEST_LEFT3286\n";
        std::fs::write(
            d.dir.join("pbps.yml"),
            format!("dialect: postgres\n{environment}"),
        )
        .unwrap();
        succeeds(d.run(&["pull", "--db", connection]));
        d.commit();
        succeeds(d.run(&[
            "baseline",
            "--db",
            connection,
            "--reason",
            "adopt as pulled",
        ]));
        // A predicate: the retype that kept the plain exclusion's file rebuilds
        // this one's, so it is refused.
        let rooms = "schema/app.rooms.yml";
        let planned = retyped_plan(&d, connection, rooms, "code", "varchar(40)");
        assert_eq!(code(&planned), 1, "{}", said(&planned));
        assert!(
            said(&planned).contains("exclusion constraint `rooms_code_excl` on `app.rooms` holds"),
            "{}",
            said(&planned)
        );
        // Negative: the same retype of a plain key is planned and stated.
        let planned = retyped_plan(&d, connection, rooms, "plain", "varchar(40)");
        assert_eq!(code(&planned), 0, "{}", said(&planned));
        assert!(
            !said(&planned).contains("holds column"),
            "{}",
            said(&planned)
        );
        assert!(
            said(&planned).contains("app.rooms.plain"),
            "{}",
            said(&planned)
        );

        // A left-out exclusion still refuses its column's drop, by name.
        let planned = dropped_plan(&d, connection, rooms, "app.rooms", "plain");
        assert_eq!(code(&planned), 1, "{}", said(&planned));
        assert!(
            said(&planned).contains("exclusion constraint `rooms_plain_excl` on `app.rooms`"),
            "{}",
            said(&planned)
        );
    });
}

/// Columns for what appears after the plan: each is dropped by its own plan.
const LATE_SETUP: &str = "CREATE SCHEMA ext; CREATE EXTENSION pg_trgm SCHEMA ext;
    CREATE SCHEMA app;
    CREATE TABLE app.docs (id integer PRIMARY KEY, body text, note text, other text, extra text)";

/// How many of the table's columns by these names the catalog still has.
fn columns_left(connection: &str, names: &str) -> i64 {
    scalar(
        connection,
        &format!(
            "SELECT count(*) FROM pg_attribute WHERE attrelid = 'app.docs'::regclass \
             AND attnum > 0 AND NOT attisdropped AND attname IN ({names})"
        ),
    )
}

/// A column-drop plan is saved, and a part the managed read leaves out then
/// appears over the column. `apply` asks again what `plan --db` asked and
/// refuses it by name before a statement runs, so the part survives; a part
/// over another column, and no part at all, leave the plan to run (#3286).
fn a_left_out_part_made_after_the_plan_is_refused_by_the_apply(pg: Pg) {
    pg.run(|server, slug| {
        let own = OwnDatabase::new(server, &format!("left3286c-{slug}"));
        let connection = own.connection();
        on_server(connection, LATE_SETUP);
        let d = Demo::new(&format!("left3286c-{slug}"));
        let environment = "environments:\n  prod:\n    url_env: PBPS_TEST_LEFT3286\n";
        std::fs::write(
            d.dir.join("pbps.yml"),
            format!("dialect: postgres\n{environment}"),
        )
        .unwrap();
        succeeds(d.run(&["pull", "--db", connection]));
        d.commit();
        succeeds(d.run(&[
            "baseline",
            "--db",
            connection,
            "--reason",
            "adopt as pulled",
        ]));
        let docs = "schema/app.docs.yml";
        // Saved before the part exists, which `plan --db` could not have seen.
        let save = |column: &str, staged: bool| {
            let plan = d.dir.join(format!("{column}.json"));
            let path = plan.to_str().unwrap().to_owned();
            let mut more = vec!["--out", path.as_str()];
            if staged {
                more.push("--staged");
            }
            succeeds(dropped_plan_as(
                &d, connection, docs, "app.docs", column, &more, false,
            ));
            (path, plan_checksum(&plan))
        };
        let apply = |(path, checksum): &(String, String), staged: bool| {
            let mut applying = vec![
                "apply",
                "--db",
                connection,
                "--plan",
                path,
                "--checksum",
                checksum,
                "--allow",
                "destructive",
            ];
            if staged {
                applying.push("--staged");
            }
            d.run(&applying)
        };
        let late = |column: &str| {
            on_server(
                connection,
                &format!(
                    "CREATE INDEX late_{column} ON app.docs USING gist ({column} ext.gist_trgm_ops)"
                ),
            )
        };
        let late_indexes = |column: &str| {
            scalar(
                connection,
                &format!("SELECT count(*) FROM pg_class WHERE relname = 'late_{column}'"),
            )
        };

        for (column, staged) in [("body", false), ("extra", true)] {
            let saved = save(column, staged);
            late(column);
            let refused = apply(&saved, staged);
            assert_eq!(code(&refused), 1, "{column}: {}", said(&refused));
            let named = format!("index `late_{column}` on `app.docs` holds column `{column}`");
            assert!(said(&refused).contains(&named), "{}", said(&refused));
            // No statement ran: the column and the index are both still there.
            assert_eq!(columns_left(connection, &format!("'{column}'")), 1);
            assert_eq!(late_indexes(column), 1);
            // Negative: with the part gone, the same plan runs.
            on_server(connection, &format!("DROP INDEX app.late_{column}"));
            succeeds(apply(&saved, staged));
            assert_eq!(columns_left(connection, &format!("'{column}'")), 0);
        }

        // Negative: a part over a column the plan leaves alone is not its
        // business, and survives the apply.
        let saved = save("note", false);
        late("other");
        succeeds(apply(&saved, false));
        assert_eq!(columns_left(connection, "'note'"), 0);
        assert_eq!(late_indexes("other"), 1);
    });
}

on_both_servers! {
    what_pull_leaves_out_for_a_package_no_later_read_holds => what_pull_leaves_out_for_a_package_no_later_read_holds,
    a_left_out_part_is_refused_by_what_the_engine_rebuilds_not_by_its_type_pair => a_left_out_part_is_refused_by_what_the_engine_rebuilds_not_by_its_type_pair,
    a_left_out_part_made_after_the_plan_is_refused_by_the_apply => a_left_out_part_made_after_the_plan_is_refused_by_the_apply,
}
