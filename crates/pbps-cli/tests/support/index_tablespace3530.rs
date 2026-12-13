//! An index's non-default tablespace is a named limitation, as its table's is
//! (DEC-3530.1). Each kind of index, because a rebuild of any of them put it
//! back in the default tablespace without a word.
use super::unseen_properties2445::{Tablespace, baseline, named, servers, setup, silent};
use super::{Demo, OwnDatabase, code, on_server, scalar, stderr, stdout};

/// A plain index, the two that back a constraint, and a partitioned index with
/// its partition's clone: `(index, table)`.
const INDEXES: [(&str, &str); 5] = [
    ("t_txt_idx", "t"),
    ("t_pkey", "t"),
    ("t_amount_key", "t"),
    ("p_k_idx", "p"),
    ("p1_k_idx", "p1"),
];

/// Builds the [`INDEXES`], each clause after the statement it names: the two
/// constraints, the plain index and the partitioned one.
fn build(connection: &str, [constraint, plain, partitioned]: [&str; 3]) {
    setup(connection);
    on_server(
        connection,
        &format!(
            "ALTER TABLE app.t ADD CONSTRAINT t_pkey PRIMARY KEY (id) {constraint}; \
             ALTER TABLE app.t ADD CONSTRAINT t_amount_key UNIQUE (amount) {constraint}; \
             CREATE INDEX t_txt_idx ON app.t (txt) {plain}; \
             CREATE TABLE app.p (k integer) PARTITION BY RANGE (k); \
             CREATE TABLE app.p1 PARTITION OF app.p FOR VALUES FROM (0) TO (10); \
             CREATE INDEX p_k_idx ON app.p (k) {partitioned}"
        ),
    );
}

fn uses(index: &str, table: &str, space: &str) -> String {
    format!("index `{index}` on `app.{table}` uses TABLESPACE `{space}`")
}

#[test]
#[ignore = "needs live PostgreSQL 16 and 18"]
fn an_index_moved_to_a_tablespace_is_named_by_pull_plan_and_verify() {
    servers(|server, container| {
        let space = Tablespace::create(server, container, "pbps3530_moved");
        let own = OwnDatabase::new(server, "index-tablespace3530-moved");
        let connection = own.connection();
        build(connection, [""; 3]);
        let d = baseline(connection, "index-tablespace-moved");
        for (index, table) in INDEXES {
            let move_to = |tablespace: &str| {
                on_server(
                    connection,
                    &format!("ALTER INDEX app.{index} SET TABLESPACE {tablespace}"),
                )
            };
            move_to(&space.name);
            let expected = uses(index, table, &space.name);
            named(&d, connection, &expected);
            let verified = d.run(&["verify", "--db", connection]);
            let said = format!("{}{}", stdout(&verified), stderr(&verified));
            assert_eq!(code(&verified), 2, "{said}");
            assert!(said.contains(&expected), "{said}");
            move_to("pg_default");
            silent(&d, connection);
        }
    });
}

#[test]
#[ignore = "needs live PostgreSQL 16 and 18"]
fn a_plan_that_would_rebuild_an_index_in_a_tablespace_is_refused_by_name() {
    servers(|server, container| {
        let space = Tablespace::create(server, container, "pbps3530_rebuild");
        let own = OwnDatabase::new(server, "index-tablespace3530-rebuild");
        let connection = own.connection();
        build(connection, [""; 3]);
        let d = baseline(connection, "index-tablespace-rebuild");
        on_server(
            connection,
            &format!("ALTER INDEX app.t_txt_idx SET TABLESPACE {}", space.name),
        );
        let file = d.dir.join("schema/app.t.yml");
        let text = std::fs::read_to_string(&file).unwrap();
        let edited = text.replacen("columns: [txt]", "columns: [txt, id]", 1);
        assert_ne!(edited, text, "{text}");
        std::fs::write(&file, edited).unwrap();
        d.commit();
        named(&d, connection, &uses("t_txt_idx", "t", &space.name));
    });
}

#[test]
#[ignore = "needs live PostgreSQL 16 and 18"]
fn an_index_built_in_a_tablespace_refuses_the_baseline() {
    servers(|server, container| {
        let space = Tablespace::create(server, container, "pbps3530_built");
        let own = OwnDatabase::new(server, "index-tablespace3530-built");
        let connection = own.connection();
        let plain = format!("TABLESPACE {}", space.name);
        build(
            connection,
            [&format!("USING INDEX {plain}"), &plain, &plain],
        );
        let d = Demo::new("index-tablespace3530-built");
        let pulled = super::succeeds(d.run(&["pull", "--db", connection]));
        d.commit();
        let refused = d.run(&["baseline", "--db", connection, "--reason", "adopt"]);
        assert_ne!(code(&refused), 0, "{}", stdout(&refused));
        for (index, table) in INDEXES {
            let expected = uses(index, table, &space.name);
            for output in [&pulled, &refused] {
                assert!(stderr(output).contains(&expected), "{}", stderr(output));
            }
        }
    });
}

#[test]
#[ignore = "needs live PostgreSQL 16 and 18"]
fn an_index_in_the_default_tablespace_stays_silent() {
    servers(|server, _| {
        // Said by no clause, and said by name: the catalog records neither. The
        // engine refuses to have the default named for a partitioned index.
        for (slug, clauses) in [
            ("unsaid", [""; 3]),
            (
                "named",
                [
                    "USING INDEX TABLESPACE pg_default",
                    "TABLESPACE pg_default",
                    "",
                ],
            ),
        ] {
            let own = OwnDatabase::new(server, &format!("index-tablespace3530-{slug}"));
            let connection = own.connection();
            build(connection, clauses);
            assert_eq!(
                scalar(
                    connection,
                    "SELECT count(*) FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
                     WHERE n.nspname = 'app' AND c.reltablespace <> 0"
                ),
                0
            );
            let d = baseline(connection, &format!("index-tablespace-{slug}"));
            silent(&d, connection);
        }
    });
}
