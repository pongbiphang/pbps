//! A rename the engine carries into a module the plan does not restate (#3325).
//!
//! PostgreSQL rewrites a view, a `BEGIN ATOMIC` routine or a trigger that reads
//! a renamed column or table, so the database holds text the declarations do
//! not. Before this check, `plan` passed and `apply` ran its statements and
//! refused at the end, with a `failed` ledger entry, blaming another session.
//!
//! Each test builds the objects with SQL, pulls and baselines them, makes the
//! rename the way a user does and reads what `plan --db` and `apply` say. The
//! rule under test is one sentence: the plan refuses exactly what `apply`'s
//! comparison would have refused because of this plan's renames. So every
//! kind `apply` refuses has a test that it is refused, and every kind `apply
//! does not refuse has a test that the plan lets it through *and the apply
//! then succeeds*.

use super::*;
use std::collections::BTreeSet;

/// The objects every test starts from, in the order a pull needs them.
const BASE: &str = "\
CREATE SCHEMA app;
CREATE TABLE app.t (a int PRIMARY KEY, b int, note text);
CREATE FUNCTION app.trg() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RETURN new; END $$;
";

/// A database holding `sql`, its declarations pulled, committed and baselined.
fn adopted(pg: Pg, slug: &str, sql: &str) -> (OwnDatabase, Demo) {
    let own = OwnDatabase::new(&pg.url(), &format!("{slug}{}", pg.major()));
    on_server(own.connection(), &format!("{BASE}{sql}"));
    let d = Demo::new(&format!("{slug}-{}", pg.major()));
    succeeds(d.run(&["pull", "--db", own.connection()]));
    d.commit();
    succeeds(d.run(&["baseline", "--db", own.connection(), "--reason", "adopt"]));
    (own, d)
}

/// A view declaration written by hand.
fn declare_view(d: &Demo, name: &str, query: &str) {
    std::fs::write(
        d.dir.join(format!("schema/{name}.view.yml")),
        format!("view: {name}\n\ndefinition: |-\n  {query}\n"),
    )
    .unwrap();
}

fn plan_to(d: &Demo, connection: &str) -> (Output, PathBuf) {
    let path = d.dir.join("plan.json");
    let out = d.run(&["plan", "--db", connection, "--out", path.to_str().unwrap()]);
    (out, path)
}

/// The modules the refusal names, as `kind name`.
fn left_behind(o: &Output) -> BTreeSet<String> {
    stderr(o)
        .lines()
        .filter_map(|line| line.strip_prefix("  "))
        .filter_map(|line| {
            line.split_once(" (rewritten by the rename of ")
                .map(|(m, _)| m)
        })
        .map(str::to_owned)
        .collect()
}

/// Removes the declaration of `module`, written as the refusal names it
/// (`kind name`), from the project: the plan then drops it.
fn forget(d: &Demo, module: &str) {
    let (kind, name) = module.split_once(' ').unwrap();
    // The pulled file name escapes a routine's parenthesis and the dots
    // inside it.
    let file = match name.split_once('(') {
        Some((head, args)) => format!(
            "{head}%28{}%29",
            args.trim_end_matches(')').replace('.', "%2E")
        ),
        None => name.to_owned(),
    };
    std::fs::remove_file(d.dir.join(format!("schema/{file}.{kind}.yml"))).unwrap();
}

fn set(of: &[&str]) -> BTreeSet<String> {
    of.iter().map(|s| (*s).to_owned()).collect()
}

/// What the refusal left behind: no plan file and no ledger entry past the
/// baseline, and the database as it was.
fn nothing_was_written(d: &Demo, connection: &str, plan: &std::path::Path) {
    assert!(!plan.exists(), "a refused plan wrote {}", plan.display());
    let ledger = stdout(&succeeds(d.run(&["state", "list", "--db", connection])));
    assert!(!ledger.contains("failed"), "{ledger}");
    assert_eq!(ledger.lines().count(), 2, "{ledger}");
}

/// Every kind of module a column rename rewrites is refused, by name and with
/// the rename that did it, before any statement runs.
pub(crate) fn a_module_the_rename_rewrote_is_refused_at_plan(pg: Pg) {
    let (own, d) = adopted(
        pg,
        "followers_kinds",
        "\
CREATE VIEW app.v_direct AS SELECT b FROM app.t WHERE b > 0;
CREATE VIEW app.v_star AS SELECT * FROM app.t;
CREATE VIEW app.v_alias AS SELECT t.b AS bb, t.a FROM app.t AS t;
CREATE VIEW app.v_orderby AS SELECT a FROM app.t ORDER BY b;
CREATE FUNCTION app.f_atomic() RETURNS bigint LANGUAGE sql BEGIN ATOMIC SELECT sum(b) FROM app.t; END;
CREATE PROCEDURE app.p_atomic() LANGUAGE sql BEGIN ATOMIC UPDATE app.t SET b = b + 1; END;
CREATE TRIGGER trg_when BEFORE UPDATE OF b ON app.t FOR EACH ROW
  WHEN (new.b IS DISTINCT FROM old.b) EXECUTE FUNCTION app.trg();
",
    );
    let connection = own.connection();
    succeeds(d.run(&["rename", "app.t.b", "c"]));
    let (refused, plan) = plan_to(&d, connection);
    assert_eq!(code(&refused), 1, "{}", stderr(&refused));
    assert_eq!(
        left_behind(&refused),
        set(&[
            "function app.f_atomic()",
            "procedure app.p_atomic()",
            "trigger app.t.trg_when",
            "view app.v_alias",
            "view app.v_direct",
            "view app.v_orderby",
            "view app.v_star",
        ]),
        "{}",
        stderr(&refused)
    );
    let told = stderr(&refused);
    assert!(
        told.contains("rewritten by the rename of column app.t.b"),
        "{told}"
    );
    assert!(told.contains("drop it in the same plan"), "{told}");
    nothing_was_written(&d, connection, &plan);
    assert_eq!(
        scalar(
            connection,
            "SELECT count(*) FROM pg_attribute WHERE attrelid = 'app.t'::regclass AND attname = 'b'"
        ),
        1
    );
}

/// What `apply` does not refuse, the plan does not refuse, and the apply then
/// runs: the other half of the rule, one case for each row where a catalog
/// edge exists and the comparison finds nothing moved.
pub(crate) fn what_apply_does_not_refuse_is_not_refused_at_plan(pg: Pg) {
    let (own, d) = adopted(
        pg,
        "followers_kept",
        "\
CREATE TABLE app.u (id int PRIMARY KEY, b int);
CREATE VIEW app.v_a AS SELECT a FROM app.t;
CREATE VIEW app.v_count AS SELECT count(*) AS n FROM app.t;
CREATE VIEW app.v_whole AS SELECT t FROM app.t AS t;
CREATE VIEW app.v_other_table AS SELECT b FROM app.u;
CREATE VIEW app.v_rule_only AS SELECT a FROM app.t;
CREATE RULE r_only AS ON INSERT TO app.v_rule_only DO INSTEAD INSERT INTO app.t(a, b) VALUES (new.a, 1);
CREATE MATERIALIZED VIEW app.mv AS SELECT b FROM app.t;
CREATE FUNCTION app.f_sql() RETURNS bigint LANGUAGE sql AS $$ SELECT sum(b) FROM app.t $$;
CREATE FUNCTION app.f_plpgsql() RETURNS bigint LANGUAGE plpgsql AS $$ BEGIN RETURN (SELECT sum(b) FROM app.t); END $$;
CREATE FUNCTION app.f_atomic_a() RETURNS bigint LANGUAGE sql BEGIN ATOMIC SELECT sum(a) FROM app.t; END;
CREATE TRIGGER trg_plain BEFORE INSERT ON app.t FOR EACH ROW EXECUTE FUNCTION app.trg();
CREATE TRIGGER trg_other BEFORE UPDATE OF note ON app.t FOR EACH ROW EXECUTE FUNCTION app.trg();
",
    );
    let connection = own.connection();
    // Not declared anywhere: the baseline does not hold it and `apply` does not
    // compare it, so the plan has nothing to refuse for it either.
    on_server(
        connection,
        "CREATE VIEW app.v_undeclared AS SELECT b FROM app.t",
    );
    succeeds(d.run(&["rename", "app.t.b", "c"]));
    let (planned, plan) = plan_to(&d, connection);
    assert_eq!(code(&planned), 0, "{}", stderr(&planned));
    let applied = succeeds(approved_apply(
        &d,
        connection,
        &plan,
        &["--allow", "rename"],
    ));
    assert!(stdout(&applied).contains("Applied"), "{}", stdout(&applied));
    assert_eq!(
        scalar(
            connection,
            "SELECT count(*) FROM pg_attribute WHERE attrelid = 'app.t'::regclass AND attname = 'c'"
        ),
        1
    );
}

/// A module the plan changes or drops answers for itself, one by one: each
/// restate or drop removes exactly that module from the refusal.
pub(crate) fn a_restated_or_dropped_module_is_excused_one_by_one(pg: Pg) {
    let (own, d) = adopted(
        pg,
        "followers_excused",
        "\
CREATE VIEW app.v1 AS SELECT b FROM app.t;
CREATE VIEW app.v2 AS SELECT b FROM app.t;
CREATE VIEW app.v3 AS SELECT b FROM app.t;
CREATE VIEW app.v_a AS SELECT a FROM app.t;
",
    );
    let connection = own.connection();
    succeeds(d.run(&["rename", "app.t.b", "c"]));
    let refused = plan_to(&d, connection).0;
    assert_eq!(
        left_behind(&refused),
        set(&["view app.v1", "view app.v2", "view app.v3"]),
        "{}",
        stderr(&refused)
    );
    // Restated as the user writes it.
    declare_view(&d, "app.v1", "SELECT c FROM app.t");
    let refused = plan_to(&d, connection).0;
    assert_eq!(
        left_behind(&refused),
        set(&["view app.v2", "view app.v3"]),
        "{}",
        stderr(&refused)
    );
    // Restated for another reason too: one more column.
    declare_view(&d, "app.v2", "SELECT c, a FROM app.t");
    let refused = plan_to(&d, connection).0;
    assert_eq!(
        left_behind(&refused),
        set(&["view app.v3"]),
        "{}",
        stderr(&refused)
    );
    // Dropped in the same plan.
    std::fs::remove_file(d.dir.join("schema/app.v3.view.yml")).unwrap();
    let (planned, plan) = plan_to(&d, connection);
    assert_eq!(code(&planned), 0, "{}", stderr(&planned));
    succeeds(approved_apply(
        &d,
        connection,
        &plan,
        &["--allow", "rename,destructive"],
    ));
    assert_eq!(
        scalar(
            connection,
            "SELECT count(*) FROM pg_class WHERE relnamespace = 'app'::regnamespace AND relname = 'v3'"
        ),
        0
    );
}

/// A table rename and a move to another schema take every edge to the table,
/// the whole-row ones and the ones for other columns too: a view's text names
/// the table.
pub(crate) fn a_table_rename_or_move_refuses_every_view_over_the_table(pg: Pg) {
    for target in ["app.t2", "other.t"] {
        let slug = format!("followers_table_{}", target.replace('.', "_"));
        let (own, d) = adopted(
            pg,
            &slug,
            "\
CREATE SCHEMA other;
CREATE TABLE app.u (id int PRIMARY KEY, b int);
CREATE VIEW app.v1 AS SELECT b FROM app.t;
CREATE VIEW app.v_a AS SELECT a FROM app.t;
CREATE VIEW app.v_count AS SELECT count(*) AS n FROM app.t;
CREATE VIEW app.v_other_table AS SELECT b FROM app.u;
",
        );
        let connection = own.connection();
        succeeds(d.run(&["rename-table", "app.t", target]));
        let (refused, plan) = plan_to(&d, connection);
        assert_eq!(code(&refused), 1, "{target}: {}", stderr(&refused));
        assert_eq!(
            left_behind(&refused),
            set(&["view app.v1", "view app.v_a", "view app.v_count"]),
            "{target}: {}",
            stderr(&refused)
        );
        assert!(
            stderr(&refused).contains("rewritten by the rename of table app.t"),
            "{}",
            stderr(&refused)
        );
        nothing_was_written(&d, connection, &plan);
        for view in ["v1", "v_a", "v_count"] {
            let query = match view {
                "v1" => format!("SELECT b FROM {target}"),
                "v_a" => format!("SELECT a FROM {target}"),
                _ => format!("SELECT count(*) AS n FROM {target}"),
            };
            declare_view(&d, &format!("app.{view}"), &query);
        }
        let (planned, plan) = plan_to(&d, connection);
        assert_eq!(code(&planned), 0, "{target}: {}", stderr(&planned));
        succeeds(approved_apply(
            &d,
            connection,
            &plan,
            &["--allow", "rename"],
        ));
    }
}

/// A cast, a parameter, `RETURNS app.t` or `app.t[]` holds its edge on the
/// table's row type (`pg_type`), not on the relation, yet a table rename or a
/// move rewrites it all the same, or changes the identity of a routine that
/// names the table as an argument. The plan refuses each of them, and refuses
/// none of them for a column rename, which does not touch the row type.
pub(crate) fn a_row_type_edge_refuses_a_table_rename_and_not_a_column_rename(pg: Pg) {
    const SQL: &str = "\
CREATE SCHEMA other;
CREATE VIEW app.v_cast AS SELECT NULL::app.t IS NULL AS empty;
CREATE VIEW app.v_array AS SELECT ARRAY[]::app.t[] AS arr;
CREATE VIEW app.v_whole AS SELECT t FROM app.t AS t;
CREATE VIEW app.v_plain AS SELECT b FROM app.t;
CREATE FUNCTION app.f_atomic_cast() RETURNS boolean LANGUAGE sql BEGIN ATOMIC SELECT NULL::app.t IS NULL; END;
CREATE FUNCTION app.f_atomic_param(x app.t) RETURNS int LANGUAGE sql BEGIN ATOMIC SELECT 1; END;
CREATE FUNCTION app.f_text_param(x app.t) RETURNS int LANGUAGE sql AS $$ SELECT 1 $$;
CREATE FUNCTION app.f_ret() RETURNS app.t LANGUAGE sql AS $$ SELECT * FROM app.t LIMIT 1 $$;
CREATE FUNCTION app.f_setof() RETURNS SETOF app.t LANGUAGE sql AS $$ SELECT * FROM app.t $$;
CREATE FUNCTION app.f_body_only() RETURNS int LANGUAGE plpgsql AS $$ DECLARE r app.t; BEGIN RETURN 1; END $$;
CREATE TYPE app.ct AS (x app.t);
CREATE FUNCTION app.f_over_ct(y app.ct) RETURNS int LANGUAGE sql BEGIN ATOMIC SELECT 1; END;
";
    let by_row_type = [
        "view app.v_cast",
        "view app.v_array",
        "view app.v_whole",
        "view app.v_plain",
        "function app.f_atomic_cast()",
        "function app.f_atomic_param(app.t)",
        "function app.f_text_param(app.t)",
        "function app.f_ret()",
        "function app.f_setof()",
    ];
    // A column rename reaches only the view that names the column.
    let (own, d) = adopted(pg, "followers_rowtype_col", SQL);
    let connection = own.connection();
    succeeds(d.run(&["rename", "app.t.b", "c"]));
    let refused = plan_to(&d, connection).0;
    assert_eq!(
        left_behind(&refused),
        set(&["view app.v_plain"]),
        "{}",
        stderr(&refused)
    );
    drop(own);
    for target in ["app.t2", "other.t"] {
        let slug = format!("followers_rowtype_{}", target.replace('.', "_"));
        let (own, d) = adopted(pg, &slug, SQL);
        let connection = own.connection();
        succeeds(d.run(&["rename-table", "app.t", target]));
        let (refused, plan) = plan_to(&d, connection);
        assert_eq!(code(&refused), 1, "{target}: {}", stderr(&refused));
        assert_eq!(
            left_behind(&refused),
            set(&by_row_type),
            "{target}: {}",
            stderr(&refused)
        );
        nothing_was_written(&d, connection, &plan);
        // What the engine rewrites and the plan drops is excused, and apply
        // then agrees: the refusal and the comparison name one set.
        for module in by_row_type {
            forget(&d, module);
        }
        let (planned, plan) = plan_to(&d, connection);
        assert_eq!(code(&planned), 0, "{target}: {}", stderr(&planned));
        succeeds(approved_apply(
            &d,
            connection,
            &plan,
            &["--allow", "rename,destructive"],
        ));
    }
}

/// What hangs off a table without being a module is never refused: a policy,
/// a sequence the table owns and a publication hold the table by identity, not
/// by text, so a rename moves nothing the declarations hold (measured: apply
/// passes). A view over a same-named table in another schema is no edge
/// either.
pub(crate) fn a_policy_a_sequence_and_a_publication_do_not_refuse_a_table_rename(pg: Pg) {
    let (own, d) = adopted(
        pg,
        "followers_hangers",
        "\
CREATE TABLE app.p (id serial PRIMARY KEY, owner_name text);
ALTER TABLE app.p ENABLE ROW LEVEL SECURITY;
CREATE POLICY pol ON app.p USING (owner_name = current_user);
CREATE TABLE app.pp (id int PRIMARY KEY);
CREATE PUBLICATION pub_pp FOR TABLE app.pp;
CREATE SCHEMA other;
CREATE TABLE other.p (id int PRIMARY KEY);
CREATE VIEW other.v_p AS SELECT id FROM other.p;
",
    );
    let connection = own.connection();
    succeeds(d.run(&["rename-table", "app.p", "app.p2"]));
    succeeds(d.run(&["rename-table", "app.pp", "app.pp2"]));
    let (planned, plan) = plan_to(&d, connection);
    assert_eq!(code(&planned), 0, "{}", stderr(&planned));
    succeeds(approved_apply(
        &d,
        connection,
        &plan,
        &["--allow", "rename"],
    ));
}

/// The known over-refusal (DEC-3325.12, #3552): the edge rule cannot tell a
/// module whose text a column rename changes from one that reads the column
/// through an alias list, whose text it keeps. `apply` passes the second, the
/// plan refuses it all the same, says why, and the way through today is two
/// plans: drop the module, then create it again. The design issue that gives
/// a better way flips this test; until then it pins the refusal as known.
pub(crate) fn an_alias_list_view_is_refused_by_the_edge_rule_and_dropped_then_recreated_passes(
    pg: Pg,
) {
    let (own, d) = adopted(
        pg,
        "followers_alias_list",
        "\
CREATE TABLE app.one (b int);
CREATE VIEW app.v_alias AS SELECT x.stable FROM app.one AS x(stable);
CREATE VIEW app.v_plain AS SELECT b FROM app.t;
",
    );
    let connection = own.connection();
    succeeds(d.run(&["rename", "app.one.b", "c"]));
    let (refused, plan) = plan_to(&d, connection);
    assert_eq!(code(&refused), 1, "{}", stderr(&refused));
    assert_eq!(
        left_behind(&refused),
        set(&["view app.v_alias"]),
        "{}",
        stderr(&refused)
    );
    let said = stderr(&refused);
    assert!(
        said.contains("column alias list (`FROM t AS x(col)`)"),
        "{said}"
    );
    assert!(said.contains("#3552"), "{said}");
    assert!(
        said.contains("creating it again in the next plan"),
        "{said}"
    );
    nothing_was_written(&d, connection, &plan);
    // Through today: plan one drops the view with the rename.
    std::fs::remove_file(d.dir.join("schema/app.v_alias.view.yml")).unwrap();
    let (planned, plan) = plan_to(&d, connection);
    assert_eq!(code(&planned), 0, "{}", stderr(&planned));
    succeeds(approved_apply(
        &d,
        connection,
        &plan,
        &["--allow", "rename,destructive"],
    ));
    // Plan two creates it again, over the new name; its text is the same.
    declare_view(
        &d,
        "app.v_alias",
        "SELECT x.stable FROM app.one AS x(stable)",
    );
    let (planned, plan) = plan_to(&d, connection);
    assert_eq!(code(&planned), 0, "{}", stderr(&planned));
    succeeds(approved_apply(&d, connection, &plan, &[]));
    assert_eq!(
        scalar(
            connection,
            "SELECT count(*) FROM pg_attribute WHERE attrelid = 'app.v_alias'::regclass AND attname = 'stable'"
        ),
        1
    );
}

/// A table rename always rewrites a module that reads the table, so its
/// refusal does not carry the alias-list sentence.
pub(crate) fn a_table_rename_refusal_does_not_say_the_alias_list_sentence(pg: Pg) {
    let (own, d) = adopted(
        pg,
        "followers_no_alias_sentence",
        "CREATE VIEW app.v1 AS SELECT b FROM app.t;",
    );
    let connection = own.connection();
    succeeds(d.run(&["rename-table", "app.t", "app.t2"]));
    let (refused, _) = plan_to(&d, connection);
    assert_eq!(code(&refused), 1, "{}", stderr(&refused));
    let said = stderr(&refused);
    assert!(said.contains("view app.v1"), "{said}");
    assert!(!said.contains("alias list"), "{said}");
    assert!(!said.contains("#3552"), "{said}");
}

/// `SET SCHEMA` takes the table's indexes and owned sequences along, so a view
/// or routine that holds one by its oid (a `regclass` literal, `nextval`) reads
/// back with the new schema. A rename keeps their names and moves none of
/// them. A partition is not taken along, and an index of a table that stays is
/// no edge.
pub(crate) fn a_schema_move_follows_what_it_takes_along_and_a_rename_does_not(pg: Pg) {
    const SQL: &str = "\
CREATE SCHEMA other;
CREATE TABLE app.s (id serial PRIMARY KEY, gid int GENERATED ALWAYS AS IDENTITY, b int UNIQUE, note text);
CREATE INDEX s_note_idx ON app.s (note);
CREATE TABLE app.pt (id int NOT NULL, v int, PRIMARY KEY (id)) PARTITION BY RANGE (id);
CREATE TABLE app.pt1 PARTITION OF app.pt FOR VALUES FROM (0) TO (100);
CREATE VIEW app.v_seq AS SELECT 'app.s_id_seq'::regclass AS x;
CREATE VIEW app.v_next AS SELECT nextval('app.s_id_seq'::regclass) AS n;
CREATE VIEW app.v_gid AS SELECT 'app.s_gid_seq'::regclass AS x;
CREATE VIEW app.v_idx AS SELECT 'app.s_note_idx'::regclass AS x;
CREATE VIEW app.v_pk AS SELECT 'app.s_pkey'::regclass AS x;
CREATE VIEW app.v_uq AS SELECT 'app.s_b_key'::regclass AS x;
CREATE VIEW app.v_ptidx AS SELECT 'app.pt_pkey'::regclass AS x;
CREATE VIEW app.v_pt1 AS SELECT v FROM app.pt1;
CREATE VIEW app.v_stays AS SELECT 'app.t_pkey'::regclass AS x;
CREATE FUNCTION app.f_next() RETURNS bigint LANGUAGE sql BEGIN ATOMIC SELECT nextval('app.s_id_seq'::regclass); END;
";
    let carried = [
        "view app.v_seq",
        "view app.v_next",
        "view app.v_gid",
        "view app.v_idx",
        "view app.v_pk",
        "view app.v_uq",
        "view app.v_ptidx",
        "function app.f_next()",
    ];
    // A rename in the same schema moves none of them.
    let (own, d) = adopted(pg, "followers_rename_keeps", SQL);
    let connection = own.connection();
    succeeds(d.run(&["rename-table", "app.s", "app.s2"]));
    succeeds(d.run(&["rename-table", "app.pt", "app.pt2"]));
    let (planned, plan) = plan_to(&d, connection);
    assert_eq!(code(&planned), 0, "{}", stderr(&planned));
    succeeds(approved_apply(
        &d,
        connection,
        &plan,
        &["--allow", "rename"],
    ));
    drop(own);
    // A move takes the indexes and sequences with the table.
    let (own, d) = adopted(pg, "followers_move_takes", SQL);
    let connection = own.connection();
    succeeds(d.run(&["rename-table", "app.s", "other.s"]));
    succeeds(d.run(&["rename-table", "app.pt", "other.pt"]));
    let (refused, plan) = plan_to(&d, connection);
    assert_eq!(code(&refused), 1, "{}", stderr(&refused));
    assert_eq!(left_behind(&refused), set(&carried), "{}", stderr(&refused));
    nothing_was_written(&d, connection, &plan);
    for module in carried {
        forget(&d, module);
    }
    let (planned, plan) = plan_to(&d, connection);
    assert_eq!(code(&planned), 0, "{}", stderr(&planned));
    succeeds(approved_apply(
        &d,
        connection,
        &plan,
        &["--allow", "rename,destructive"],
    ));
}

/// The type of a view's own column is not the view's text: a view that only
/// inherits the row type (reads a column or calls a routine of that type)
/// keeps its text when the table is renamed and is not refused, where a view
/// that names the type itself (a cast, an array of it) is. Restating the
/// table's own view and dropping the ones that name the type, the plan applies.
pub(crate) fn a_view_that_only_inherits_the_row_type_is_not_refused(pg: Pg) {
    let (own, d) = adopted(
        pg,
        "followers_inherited",
        "\
CREATE TABLE app.u (id int PRIMARY KEY);
CREATE FUNCTION app.f_ret() RETURNS app.t LANGUAGE sql AS $$ SELECT * FROM app.t LIMIT 1 $$;
CREATE VIEW app.v1 AS SELECT t AS r FROM app.t AS t;
CREATE VIEW app.v2 AS SELECT r FROM app.v1;
CREATE VIEW app.v_agg AS SELECT array_agg(r) AS rs FROM app.v1;
CREATE VIEW app.v_field AS SELECT (r).a AS a FROM app.v1;
CREATE VIEW app.v_fn AS SELECT app.f_ret() AS x;
CREATE VIEW app.v_array AS SELECT ARRAY[]::app.t[] AS arr;
CREATE VIEW app.v_arr_u AS SELECT ARRAY[]::app.t[] AS arr, u.id FROM app.u;
CREATE VIEW app.v_cast AS SELECT NULL::app.t IS NULL AS empty;
",
    );
    let connection = own.connection();
    succeeds(d.run(&["rename-table", "app.t", "app.t2"]));
    let (refused, plan) = plan_to(&d, connection);
    assert_eq!(code(&refused), 1, "{}", stderr(&refused));
    assert_eq!(
        left_behind(&refused),
        set(&[
            "function app.f_ret()",
            "view app.v1",
            "view app.v_array",
            "view app.v_arr_u",
            "view app.v_cast",
        ]),
        "{}",
        stderr(&refused)
    );
    nothing_was_written(&d, connection, &plan);
    for module in ["view app.v_array", "view app.v_arr_u", "view app.v_cast"] {
        forget(&d, module);
    }
    declare_view(&d, "app.v1", "SELECT t AS r FROM app.t2 AS t");
    // The routine's text names the table, and `v_fn` calls it: both go.
    forget(&d, "function app.f_ret()");
    forget(&d, "view app.v_fn");
    let (planned, plan) = plan_to(&d, connection);
    assert_eq!(code(&planned), 0, "{}", stderr(&planned));
    succeeds(approved_apply(
        &d,
        connection,
        &plan,
        &["--allow", "rename,destructive"],
    ));
}

/// The known gap (DEC-3325.12, #3552): a view that names the type itself *and*
/// reads a column of that type cannot be told from one that only inherits it
/// without parsing its text, so the plan leaves it to `apply`'s comparison,
/// which refuses it. The plan is not refused and `apply` is; #3552 flips this.
pub(crate) fn a_view_with_a_cast_and_an_inherited_column_is_left_to_apply(pg: Pg) {
    // The inherited column comes from a table the project does not manage (a
    // table with a column of another table's row type is left out of the
    // declarations), so no restated view has to be rebuilt around it: the
    // statements all run, and the refusal that follows is the read-back's.
    let (own, d) = adopted(
        pg,
        "followers_left_to_apply",
        "\
CREATE TABLE app.holder (id int PRIMARY KEY, r app.t);
CREATE VIEW app.v_both AS SELECT r, ARRAY[]::app.t[] AS arr FROM app.holder;
",
    );
    let connection = own.connection();
    succeeds(d.run(&["rename-table", "app.t", "app.t2"]));
    let (planned, plan) = plan_to(&d, connection);
    assert_eq!(code(&planned), 0, "{}", stderr(&planned));
    let refused = approved_apply(&d, connection, &plan, &["--allow", "rename"]);
    assert_eq!(code(&refused), 1, "{}", stderr(&refused));
    // The read-back comparison is what refused it, not an unrelated failure:
    // it names the view as the movement it found, after the statements ran.
    let told = stderr(&refused);
    assert!(
        told.contains("app.v_both is not what the plan was approved over"),
        "{told}"
    );
    assert!(told.contains("the transaction was rolled back"), "{told}");
    assert_eq!(
        scalar(
            connection,
            "SELECT count(*) FROM pg_class WHERE relnamespace = 'app'::regnamespace AND relname = 't'"
        ),
        1,
        "the whole plan was rolled back"
    );
    assert_eq!(
        scalar(
            connection,
            "SELECT count(*) FROM pg_class WHERE relnamespace = 'app'::regnamespace AND relname = 't2'"
        ),
        0,
        "the rename was rolled back"
    );
}

/// A view over a partition holds its edge on the partition, not on the parent
/// whose column is renamed; the plan still has to name it.
pub(crate) fn a_view_over_a_partition_is_refused_for_a_parent_column_rename(pg: Pg) {
    let (own, d) = adopted(
        pg,
        "followers_partitions",
        "\
CREATE TABLE app.pt (id int NOT NULL, b int, PRIMARY KEY (id)) PARTITION BY RANGE (id);
CREATE TABLE app.pt1 PARTITION OF app.pt FOR VALUES FROM (0) TO (100);
CREATE VIEW app.v_pt AS SELECT b FROM app.pt;
CREATE VIEW app.v_pt1 AS SELECT b FROM app.pt1;
CREATE VIEW app.v_pt1_id AS SELECT id FROM app.pt1;
",
    );
    let connection = own.connection();
    succeeds(d.run(&["rename", "app.pt.b", "c"]));
    let (refused, plan) = plan_to(&d, connection);
    assert_eq!(code(&refused), 1, "{}", stderr(&refused));
    assert_eq!(
        left_behind(&refused),
        set(&["view app.v_pt", "view app.v_pt1"]),
        "{}",
        stderr(&refused)
    );
    nothing_was_written(&d, connection, &plan);
}

/// A plan that renames nothing asks the engine nothing and is never refused
/// for a module over a name it does not change.
pub(crate) fn a_plan_without_a_rename_is_not_asked(pg: Pg) {
    let (own, d) = adopted(
        pg,
        "followers_none",
        "CREATE VIEW app.v1 AS SELECT b FROM app.t;",
    );
    let connection = own.connection();
    std::fs::write(
        d.dir.join("schema/app.t.yml"),
        std::fs::read_to_string(d.dir.join("schema/app.t.yml"))
            .unwrap()
            .replace(
                "note:\n    type: text",
                "note:\n    type: text\n  extra:\n    type: text",
            ),
    )
    .unwrap();
    let plan = connected_artifact(&d, connection, false);
    succeeds(approved_apply(&d, connection, &plan, &[]));
}

/// `apply` asks the same question again, with the same words, before its
/// first statement. A plan file the check never saw (made by an earlier build,
/// or edited after the fact: here the restating change is cut out and the
/// approval is taken over what is left) is refused by name with nothing
/// applied, where it used to run its statements and refuse at the end blaming
/// another session.
pub(crate) fn apply_asks_the_same_question_before_its_first_statement(pg: Pg) {
    let (own, d) = adopted(
        pg,
        "followers_apply",
        "CREATE VIEW app.v1 AS SELECT b FROM app.t;",
    );
    let connection = own.connection();
    succeeds(d.run(&["rename", "app.t.b", "c"]));
    declare_view(&d, "app.v1", "SELECT c FROM app.t");
    let (planned, plan) = plan_to(&d, connection);
    assert_eq!(code(&planned), 0, "{}", stderr(&planned));
    let mut saved: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&plan).unwrap()).unwrap();
    let steps = saved["changes"]["changes"].as_array_mut().unwrap();
    let before = steps.len();
    steps.retain(|step| !step.to_string().contains("app.v1"));
    assert!(steps.len() < before, "the restating change was not found");
    std::fs::write(&plan, serde_json::to_string_pretty(&saved).unwrap()).unwrap();
    let refused = approved_apply(&d, connection, &plan, &["--allow", "rename"]);
    assert_eq!(code(&refused), 1, "{}", stderr(&refused));
    let told = stderr(&refused);
    assert_eq!(left_behind(&refused), set(&["view app.v1"]), "{told}");
    assert!(
        told.contains("rewritten by the rename of column app.t.b"),
        "{told}"
    );
    assert!(
        !told.contains("moved while this plan was running"),
        "{told}"
    );
    assert_eq!(
        scalar(
            connection,
            "SELECT count(*) FROM pg_attribute WHERE attrelid = 'app.t'::regclass AND attname = 'b'"
        ),
        1
    );
}

/// The edge read itself, apart from any plan: every target of a plan answered
/// by one statement, the rule for which edge a target travels along, the rows
/// that are not modules kept in the result (a reader of table parts needs
/// them), and a target the catalog does not know refused rather than read as
/// "no edges".
pub(crate) fn the_edges_of_every_target_are_read_in_one_statement(pg: Pg) {
    use pbps_db::impact::RenameTarget;
    let own = OwnDatabase::new(&pg.url(), &format!("followers_edges{}", pg.major()));
    on_server(
        own.connection(),
        &format!(
            "{BASE}\
CREATE TABLE app.u (id int PRIMARY KEY, b int);
ALTER TABLE app.t ADD CONSTRAINT ck_b CHECK (b > -5);
CREATE VIEW app.v_b AS SELECT b FROM app.t;
CREATE VIEW app.v_a AS SELECT a FROM app.t;
CREATE VIEW app.v_count AS SELECT count(*) AS n FROM app.t;
CREATE VIEW app.v_over AS SELECT b FROM app.v_b;
CREATE VIEW app.v_u AS SELECT b FROM app.u;
CREATE MATERIALIZED VIEW app.mv AS SELECT b FROM app.t;
CREATE VIEW app.v_ruled AS SELECT a FROM app.t;
CREATE RULE r_ruled AS ON INSERT TO app.v_ruled DO INSTEAD INSERT INTO app.t(a, b) VALUES (new.a, 1);
CREATE TRIGGER trg_b BEFORE UPDATE OF b ON app.t FOR EACH ROW EXECUTE FUNCTION app.trg();
CREATE TRIGGER trg_note BEFORE UPDATE OF note ON app.t FOR EACH ROW EXECUTE FUNCTION app.trg();
CREATE TRIGGER trg_all BEFORE INSERT ON app.t FOR EACH ROW EXECUTE FUNCTION app.trg();
"
        ),
    );
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let mut conn = pbps_db::Conn::connect(pbps_db::Driver::Postgres, own.connection())
            .await
            .unwrap();
        let column = RenameTarget::Column("app.t.b".parse().unwrap());
        let table = RenameTarget::Table("app.t".parse().unwrap());
        let modules = |edges: &[pbps_pg::rename_followers::Edge], at: usize| -> BTreeSet<String> {
            edges
                .iter()
                .filter(|e| e.target == at)
                .filter_map(|e| e.module())
                .map(|(kind, id)| format!("{kind} {}", id.shown()))
                .collect()
        };
        let none = BTreeSet::new();
        let edges =
            pbps_pg::rename_followers::edges(&mut conn, &[column.clone(), table.clone()], &none)
                .await
                .unwrap();
        // A column rename: the edges that name the column, and no other.
        // `v_over` reads the view, `v_a`, `v_count`, `trg_note` and `trg_all`
        // read other columns or the relation as a whole, and the rule on
        // `v_ruled` moves nothing of the view's own text.
        assert_eq!(
            modules(&edges, 0),
            set(&["trigger app.t.trg_b", "view app.v_b"]),
        );
        // A table rename: every edge to the relation, whole or per column.
        assert_eq!(
            modules(&edges, 1),
            set(&[
                "trigger app.t.trg_all",
                "trigger app.t.trg_b",
                "trigger app.t.trg_note",
                "view app.v_a",
                "view app.v_b",
                "view app.v_count",
                "view app.v_ruled",
            ]),
        );
        // What is not a module is in the rows, described by the engine: the
        // check, the materialized view and the rule come back, with no key.
        let parts: BTreeSet<_> = edges
            .iter()
            .filter(|e| e.target == 0 && e.module().is_none())
            .map(|e| e.described.as_str())
            .collect();
        assert!(parts.iter().any(|d| d.contains("ck_b")), "{parts:?}");
        assert!(
            parts.iter().any(|d| d.contains("materialized view")),
            "{parts:?}"
        );
        // Nothing asked, nothing read.
        assert!(
            pbps_pg::rename_followers::edges(&mut conn, &[], &none)
                .await
                .unwrap()
                .is_empty()
        );
        // Absent is not empty.
        for missing in [
            RenameTarget::Table("app.nope".parse().unwrap()),
            RenameTarget::Column("app.t.nope".parse().unwrap()),
        ] {
            let error =
                pbps_pg::rename_followers::edges(&mut conn, &[column.clone(), missing], &none)
                    .await
                    .unwrap_err();
            assert!(
                error.to_string().contains("not in this database"),
                "{error}"
            );
        }
    });
}
