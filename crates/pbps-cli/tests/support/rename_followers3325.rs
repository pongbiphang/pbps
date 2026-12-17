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

/// Which kind of rename a [`Row`] answers for.
const RENAME: usize = 0;
const MOVE: usize = 1;
const COLUMN: usize = 2;

/// Where the plan and `apply` disagree on a module, and why (#3552).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Known {
    /// Plan and `apply` agree.
    No,
    /// Refused by `apply`'s read-back, not by the plan: the rule holds no edge
    /// to the type (`ARRAY[]::app.t[]` is an empty array node), and its tree
    /// does not name the relation either. The plan lets it through; `apply`
    /// stops and rolls back.
    LeftToApply,
    /// Refused by the plan, passed by `apply`: a column alias list
    /// (`FROM t AS x(col)`) holds the edge and keeps its text.
    AliasList,
}

/// One module of the matrix fixture: what the plan refuses for each kind of
/// rename (rename of tables, move of tables, rename of columns), and why in a
/// word.
struct Row {
    module: &'static str,
    why: &'static str,
    refused: [bool; 3],
    known: Known,
}

const fn row(module: &'static str, why: &'static str, refused: [bool; 3], known: Known) -> Row {
    Row {
        module,
        why,
        refused,
        known,
    }
}

/// The matrix, one row per module of [`MATRIX_SQL`] (60), measured on 16.15 and
/// 18.6 against what `apply` does (master's read-back). Table and move renames:
/// `app.t`, `app.s`, `app.pt`; column renames: `app.t.b`, `app.t.a`,
/// `app.t1.b`, `app.t6.b`, `app.j1.k`, `app.t2.b`, `app.t5.b`, `app.pt.v`.
///
/// A table target follows whole-relation edges, row-type edges the module
/// holds itself (a cast, a parameter, `RETURNS app.t`) and, for a move,
/// indexes and sequences; and a column edge only when the module's stored tree
/// names the table (`:relid`), because a field read of a row (`(r).a`) has the
/// edge of a column read and keeps its text. A column rename follows the edges
/// that name the column and nothing else.
const MATRIX: &[Row] = &[
    row(
        "function app.f_alias()",
        "alias list",
        [false, false, true],
        Known::AliasList,
    ),
    row(
        "function app.f_atomic_cast()",
        "cast in its body",
        [true, true, false],
        Known::No,
    ),
    row(
        "function app.f_atomic_param(app.t)",
        "parameter type",
        [true, true, false],
        Known::No,
    ),
    row(
        "function app.f_chain()",
        "returns the row type",
        [true, true, false],
        Known::No,
    ),
    row(
        "function app.f_col_b()",
        "column edge only",
        [true, true, true],
        Known::No,
    ),
    row(
        "function app.f_conflict()",
        "column edge only (ON CONFLICT ON CONSTRAINT)",
        [true, true, true],
        Known::No,
    ),
    row(
        "function app.f_field()",
        "field read of a row",
        [false, false, true],
        Known::No,
    ),
    row(
        "function app.f_mix_call()",
        "column read beside a row producer",
        [true, true, true],
        Known::No,
    ),
    row(
        "function app.f_mix_cast()",
        "column read beside a cast",
        [true, true, true],
        Known::No,
    ),
    row(
        "function app.f_mix_field()",
        "column read beside a field read of a row",
        [true, true, true],
        Known::No,
    ),
    row(
        "function app.f_next()",
        "sequence the move takes",
        [false, true, false],
        Known::No,
    ),
    row(
        "function app.f_over_ct(app.ct)",
        "names another type that holds the row type",
        [false, false, false],
        Known::No,
    ),
    row(
        "function app.f_plpgsql_row()",
        "plpgsql body, no edge",
        [false, false, false],
        Known::No,
    ),
    row(
        "function app.f_ret()",
        "returns the row type",
        [true, true, false],
        Known::No,
    ),
    row(
        "function app.f_setof()",
        "returns the row type",
        [true, true, false],
        Known::No,
    ),
    row(
        "function app.f_text_param(app.t)",
        "parameter type",
        [true, true, false],
        Known::No,
    ),
    row(
        "function app.trg()",
        "no edge to a renamed thing",
        [false, false, false],
        Known::No,
    ),
    row(
        "procedure app.p_col()",
        "column edge only",
        [true, true, true],
        Known::No,
    ),
    row(
        "trigger app.t5.tg_t5",
        "column edge (WHEN)",
        [false, false, true],
        Known::No,
    ),
    row(
        "trigger app.t5.tg_t5_of",
        "column edge (UPDATE OF)",
        [false, false, true],
        Known::No,
    ),
    row(
        "view app.v1",
        "whole-row read",
        [true, true, false],
        Known::No,
    ),
    row(
        "view app.v2",
        "inherits the row type",
        [false, false, false],
        Known::No,
    ),
    row(
        "view app.v_a",
        "column edge only",
        [true, true, true],
        Known::No,
    ),
    row(
        "view app.v_agg",
        "inherits the row type",
        [false, false, false],
        Known::No,
    ),
    row(
        "view app.v_alias",
        "alias list",
        [false, false, true],
        Known::AliasList,
    ),
    row(
        "view app.v_arr_from",
        "ARRAY[] shape",
        [false, false, false],
        Known::LeftToApply,
    ),
    row(
        "view app.v_arr_u",
        "ARRAY[] shape",
        [false, false, false],
        Known::LeftToApply,
    ),
    row(
        "view app.v_array",
        "ARRAY[] shape",
        [false, false, false],
        Known::LeftToApply,
    ),
    row(
        "view app.v_both",
        "ARRAY[] shape beside a column",
        [false, false, false],
        Known::LeftToApply,
    ),
    row(
        "view app.v_cast",
        "cast in its rule",
        [true, true, false],
        Known::No,
    ),
    row(
        "view app.v_cmp",
        "inherits the row type",
        [false, false, false],
        Known::No,
    ),
    row(
        "view app.v_coalesce",
        "cast in its rule, beside a column",
        [true, true, false],
        Known::No,
    ),
    row(
        "view app.v_count",
        "whole-relation edge",
        [true, true, false],
        Known::No,
    ),
    row(
        "view app.v_field",
        "field read of a row",
        [false, false, true],
        Known::No,
    ),
    row(
        "view app.v_fn",
        "inherits the row type",
        [false, false, false],
        Known::No,
    ),
    row(
        "view app.v_gid",
        "identity sequence the move takes",
        [false, true, false],
        Known::No,
    ),
    row(
        "view app.v_idx",
        "index the move takes",
        [false, true, false],
        Known::No,
    ),
    row(
        "view app.v_isnull",
        "inherits the row type",
        [false, false, false],
        Known::No,
    ),
    row(
        "view app.v_mix_call",
        "column read beside a row producer",
        [true, true, true],
        Known::No,
    ),
    row(
        "view app.v_mix_cast",
        "column read beside a cast",
        [true, true, true],
        Known::No,
    ),
    row(
        "view app.v_mix_count",
        "whole-relation read beside a row producer",
        [true, true, false],
        Known::No,
    ),
    row(
        "view app.v_mix_field",
        "column read beside a field read of a row",
        [true, true, true],
        Known::No,
    ),
    row(
        "view app.v_next",
        "sequence the move takes",
        [false, true, false],
        Known::No,
    ),
    row(
        "view app.v_orderby",
        "column edges",
        [true, true, true],
        Known::No,
    ),
    row(
        "view app.v_over",
        "reads another view",
        [false, false, false],
        Known::No,
    ),
    row(
        "view app.v_partial",
        "alias list",
        [false, false, true],
        Known::AliasList,
    ),
    row(
        "view app.v_pk",
        "index the move takes",
        [false, true, false],
        Known::No,
    ),
    row(
        "view app.v_plain",
        "column edge only",
        [true, true, true],
        Known::No,
    ),
    row(
        "view app.v_pt1",
        "edge on the partition",
        [false, false, true],
        Known::No,
    ),
    row(
        "view app.v_ptidx",
        "index the move takes",
        [false, true, false],
        Known::No,
    ),
    row(
        "view app.v_ptw",
        "column edge only",
        [true, true, true],
        Known::No,
    ),
    row(
        "view app.v_rulecast",
        "cast in its rule, user rule beside",
        [true, true, false],
        Known::No,
    ),
    row(
        "view app.v_seq",
        "sequence the move takes",
        [false, true, false],
        Known::No,
    ),
    row(
        "view app.v_star",
        "column edges",
        [false, false, true],
        Known::No,
    ),
    row(
        "view app.v_sub",
        "inherits the row type",
        [false, false, false],
        Known::No,
    ),
    row(
        "view app.v_toast",
        "regclass literal",
        [true, true, false],
        Known::No,
    ),
    row(
        "view app.v_unnest",
        "inherits the row type",
        [false, false, false],
        Known::No,
    ),
    row(
        "view app.v_uq",
        "index the move takes",
        [false, true, false],
        Known::No,
    ),
    row(
        "view app.v_using",
        "column edges",
        [false, false, true],
        Known::No,
    ),
    row(
        "view app.v_whole",
        "whole-row read",
        [true, true, false],
        Known::No,
    ),
];

/// The fixture: tables, views, routines and triggers of every shape a rename
/// reaches, on top of [`BASE`].
const MATRIX_SQL: &str = "\
create schema other;
create table app.u (id int primary key);
create type app.ct as (x app.t);
create view app.v_plain as select b from app.t;
create view app.v_a as select a from app.t;
create view app.v_count as select count(*) as n from app.t;
create view app.v_whole as select t from app.t as t;
create view app.v_cast as select null::app.t is null as empty;
create view app.v_array as select array[]::app.t[] as arr;
create view app.v_over as select empty from app.v_cast;
create function app.f_atomic_cast() returns boolean language sql begin atomic select null::app.t is null; end;
create function app.f_atomic_param(x app.t) returns int language sql begin atomic select 1; end;
create function app.f_text_param(x app.t) returns int language sql as $$ select 1 $$;
create function app.f_setof() returns setof app.t language sql as $$ select * from app.t $$;
create function app.f_ret() returns app.t language sql as $$ select * from app.t limit 1 $$;
create function app.f_plpgsql_row() returns int language plpgsql as $$ declare r app.t; begin return 1; end $$;
create function app.f_over_ct(y app.ct) returns int language sql begin atomic select 1; end;
create function app.f_col_b() returns bigint language sql begin atomic select count(b) from app.t; end;
create table app.t5 (b int);
create trigger tg_t5 after update on app.t5 for each row when (new.b is distinct from old.b) execute function app.trg();
create view app.v_toast as select reltoastrelid::regclass as toast from pg_class where oid = 'app.t'::regclass;
create table app.t1 (b int);
create view app.v_alias as select x.stable from app.t1 as x(stable);
create function app.f_alias() returns bigint language sql begin atomic select count(stable) from app.t1 as x(stable); end;
create table app.t6 (b int, c int);
create view app.v_partial as select x.p, x.c from app.t6 as x(p);
create table app.j1 (k int, x int);
create table app.j2 (k int, y int);
create view app.v_using as select k, x, y from app.j1 join app.j2 using (k);
create table app.t2 (a int primary key, b int);
create view app.v_star as select * from app.t2;
create table app.s (id serial primary key, gid int generated always as identity, b int unique, note text);
create index s_note_idx on app.s (note);
create table app.pt (id int not null, v int, primary key (id)) partition by range (id);
create table app.pt1 partition of app.pt for values from (0) to (100);
create view app.v_seq as select 'app.s_id_seq'::regclass as x;
create view app.v_next as select nextval('app.s_id_seq'::regclass) as n;
create view app.v_gid as select 'app.s_gid_seq'::regclass as x;
create view app.v_idx as select 'app.s_note_idx'::regclass as x;
create view app.v_pk as select 'app.s_pkey'::regclass as x;
create view app.v_uq as select 'app.s_b_key'::regclass as x;
create view app.v_ptidx as select 'app.pt_pkey'::regclass as x;
create view app.v_pt1 as select v from app.pt1;
create function app.f_next() returns bigint language sql begin atomic select nextval('app.s_id_seq'::regclass); end;
create function app.f_conflict() returns void language sql begin atomic insert into app.t (a) values (1) on conflict on constraint t_pkey do nothing; end;
create view app.v1 as select t as r from app.t as t;
create view app.v2 as select r from app.v1;
create view app.v_agg as select array_agg(r) as rs from app.v1;
create view app.v_fn as select app.f_ret() as x;
create view app.v_arr_u as select array[]::app.t[] as arr, u.id from app.u;
create view app.v_arr_from as select array[]::app.t[] as arr from app.v1;
create view app.v_both as select r, array[]::app.t[] as arr from app.v1;
create function app.f_chain() returns app.t language sql begin atomic select app.f_ret(); end;
create view app.v_isnull as select r is null as n from app.v1;
create view app.v_field as select (r).a as a from app.v1;
create view app.v_coalesce as select coalesce(r, null) as c from app.v1;
create view app.v_cmp as select r from app.v1 where r is not null order by r is null;
create view app.v_unnest as select unnest(rs) as x from app.v_agg;
create view app.v_sub as select (select r from app.v1 limit 1) as s;
create view app.v_rulecast as select null::app.t is null as empty;
create rule r_ins as on insert to app.v_rulecast do instead insert into app.u (id) values ((app.f_ret()).a);
create function app.f_field() returns int language sql begin atomic select (r).a from app.v1; end;
create procedure app.p_col() language sql begin atomic select count(b) from app.t; end;
create trigger tg_t5_of before update of b on app.t5 for each row execute function app.trg();
create view app.v_orderby as select a from app.t order by b;
create view app.v_ptw as select v from app.pt;
create view app.v_mix_call as select t.b from app.t as t where app.f_ret() is null;
create view app.v_mix_field as select t.b, (v.r).a as ra from app.t as t, app.v1 as v;
create view app.v_mix_cast as select t.b from app.t as t where null::app.t is null;
create view app.v_mix_count as select count(*) as n from app.t where app.f_ret() is null;
create function app.f_mix_call() returns bigint language sql begin atomic select count(b) from app.t where app.f_ret() is null; end;
create function app.f_mix_field() returns bigint language sql begin atomic select count(b) from app.t, app.v1 as v where (v.r).a > 0; end;
create function app.f_mix_cast() returns bigint language sql begin atomic select count(b) from app.t where null::app.t is null; end;
";

fn matrix_refused(scenario: usize) -> BTreeSet<String> {
    MATRIX
        .iter()
        .filter(|r| r.refused[scenario])
        .map(|r| r.module.to_owned())
        .collect()
}

/// What differs between the refusal and the matrix, each module with its
/// reason, so that a failure says which shape moved and not only which name.
fn matrix_diff(scenario: usize, got: &BTreeSet<String>, said: &str) -> String {
    let wanted = matrix_refused(scenario);
    let line = |tag: &str, module: &String| {
        let why = MATRIX
            .iter()
            .find(|r| r.module == module)
            .map_or("no row", |r| r.why);
        format!("{tag} {module} ({why})\n")
    };
    let mut out: String = got
        .difference(&wanted)
        .map(|m| line("unexpected:", m))
        .collect();
    out.extend(wanted.difference(got).map(|m| line("missing:", m)));
    format!("{out}{said}")
}

/// The matrix and the declarations pulled from the fixture hold the same
/// modules (a new object cannot be added without its row), and the
/// known disagreements with `apply` are the rows they claim to be.
fn the_matrix_covers_what_was_pulled(d: &Demo) {
    let declared = std::fs::read_dir(d.dir.join("schema"))
        .unwrap()
        .filter_map(|e| e.unwrap().file_name().into_string().ok())
        .filter(|n| {
            [
                ".view.yml",
                ".function.yml",
                ".procedure.yml",
                ".trigger.yml",
            ]
            .iter()
            .any(|s| n.ends_with(s))
        })
        .count();
    assert_eq!(declared, MATRIX.len());
    for r in MATRIX {
        match r.known {
            Known::No => {}
            Known::LeftToApply => assert!(!r.refused[RENAME] && !r.refused[MOVE], "{}", r.module),
            Known::AliasList => assert!(r.refused[COLUMN], "{}", r.module),
        }
    }
}

/// A table rename or a move, and the refusal of everything in the matrix that
/// follows it; then what the plan refuses, dropped with the shapes it leaves
/// to `apply` and the modules that read a dropped one, applies. The refusal
/// carries no alias-list sentence: a table rename always rewrites a module
/// that reads the table.
fn a_table_matrix(pg: Pg, scenario: usize, to: [&str; 3], slug: &str) {
    let (own, d) = adopted(pg, slug, MATRIX_SQL);
    let connection = own.connection();
    the_matrix_covers_what_was_pulled(&d);
    for (from, to) in ["app.t", "app.s", "app.pt"].into_iter().zip(to) {
        succeeds(d.run(&["rename-table", from, to]));
    }
    let (refused, plan) = plan_to(&d, connection);
    assert_eq!(code(&refused), 1, "{}", stderr(&refused));
    let got = left_behind(&refused);
    assert_eq!(
        got,
        matrix_refused(scenario),
        "{}",
        matrix_diff(scenario, &got, &stderr(&refused))
    );
    let said = stderr(&refused);
    assert!(
        said.contains("rewritten by the rename of table app.t"),
        "{said}"
    );
    assert!(
        !said.contains("alias list") && !said.contains("#3552"),
        "{said}"
    );
    nothing_was_written(&d, connection, &plan);
    // `v1` is restated over the new name; the others the plan names are
    // dropped, with the four shapes `apply` would refuse, and the two modules
    // that read a dropped one.
    let restated = to[0];
    declare_view(&d, "app.v1", &format!("SELECT t AS r FROM {restated} AS t"));
    let dropped = MATRIX
        .iter()
        .filter(|r| {
            (r.refused[scenario] && r.module != "view app.v1") || r.known == Known::LeftToApply
        })
        .map(|r| r.module)
        .chain(["view app.v_over", "view app.v_fn"]);
    for module in dropped {
        forget(&d, module);
    }
    // The model holds no rewrite rule, and the engine drops it with its view,
    // which the plan will not do behind its back.
    on_server(connection, "DROP RULE r_ins ON app.v_rulecast");
    let (planned, plan) = plan_to(&d, connection);
    assert_eq!(code(&planned), 0, "{}", stderr(&planned));
    succeeds(approved_apply(
        &d,
        connection,
        &plan,
        &["--allow", "rename,destructive"],
    ));
}

/// Three table renames refuse exactly the rows of [`MATRIX`] marked for them.
pub(crate) fn the_refusal_of_a_table_rename_is_the_matrix_set(pg: Pg) {
    a_table_matrix(
        pg,
        RENAME,
        ["app.tn", "app.sn", "app.ptn"],
        "followers_matrix_rename",
    );
}

/// The same three tables moved to another schema: the rows of the rename plus
/// the ones that hold an index or a sequence the move takes along.
pub(crate) fn the_refusal_of_a_schema_move_is_the_matrix_set(pg: Pg) {
    a_table_matrix(
        pg,
        MOVE,
        ["other.t", "other.s", "other.pt"],
        "followers_matrix_move",
    );
}

/// Eight column renames refuse exactly the rows of [`MATRIX`] marked for them,
/// the three alias lists among them (#3552), by name and with the rename that
/// did it, before any statement runs.
pub(crate) fn the_refusal_of_a_column_rename_is_the_matrix_set(pg: Pg) {
    let (own, d) = adopted(pg, "followers_matrix_column", MATRIX_SQL);
    let connection = own.connection();
    the_matrix_covers_what_was_pulled(&d);
    for (column, to) in [
        ("app.t.b", "bb"),
        ("app.t.a", "aa"),
        ("app.t1.b", "c"),
        ("app.t6.b", "bb"),
        ("app.j1.k", "kk"),
        ("app.t2.b", "c"),
        ("app.t5.b", "c"),
        ("app.pt.v", "w"),
    ] {
        succeeds(d.run(&["rename", column, to]));
    }
    let (refused, plan) = plan_to(&d, connection);
    assert_eq!(code(&refused), 1, "{}", stderr(&refused));
    let got = left_behind(&refused);
    assert_eq!(
        got,
        matrix_refused(COLUMN),
        "{}",
        matrix_diff(COLUMN, &got, &stderr(&refused))
    );
    let said = stderr(&refused);
    assert!(
        said.contains("rewritten by the rename of column app.t.b"),
        "{said}"
    );
    assert!(said.contains("drop it in the same plan"), "{said}");
    assert!(said.contains("#3552"), "{said}");
    nothing_was_written(&d, connection, &plan);
    assert_eq!(
        scalar(
            connection,
            "SELECT count(*) FROM pg_attribute WHERE attrelid = 'app.t'::regclass AND attname = 'b'"
        ),
        1
    );
}

/// A rename in the same schema keeps the names of the table's indexes and
/// sequences (only `SET SCHEMA` takes them along, and the move matrix pins
/// that), so a view or routine that holds one by its oid reads back the same
/// and the plan lets it through; the apply then succeeds.
pub(crate) fn a_table_rename_in_the_same_schema_keeps_what_hangs_off_it_and_applies(pg: Pg) {
    let (own, d) = adopted(
        pg,
        "followers_rename_keeps",
        "\
CREATE TABLE app.s (id serial PRIMARY KEY, gid int GENERATED ALWAYS AS IDENTITY, b int UNIQUE, note text);
CREATE INDEX s_note_idx ON app.s (note);
CREATE TABLE app.pt (id int NOT NULL, v int, PRIMARY KEY (id)) PARTITION BY RANGE (id);
CREATE TABLE app.pt1 PARTITION OF app.pt FOR VALUES FROM (0) TO (100);
CREATE VIEW app.v_seq AS SELECT 'app.s_id_seq'::regclass AS x;
CREATE VIEW app.v_next AS SELECT nextval('app.s_id_seq'::regclass) AS n;
CREATE VIEW app.v_idx AS SELECT 'app.s_note_idx'::regclass AS x;
CREATE VIEW app.v_pk AS SELECT 'app.s_pkey'::regclass AS x;
CREATE VIEW app.v_ptidx AS SELECT 'app.pt_pkey'::regclass AS x;
CREATE FUNCTION app.f_next() RETURNS bigint LANGUAGE sql BEGIN ATOMIC SELECT nextval('app.s_id_seq'::regclass); END;
",
    );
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
}

/// The known gap (DEC-3325.12, #3552): `ARRAY[]::app.t[]` beside a column of
/// the row type holds no edge to the type in its rule and does not name the
/// table in its tree, so the plan leaves it to `apply`'s comparison, which
/// refuses it. The plan is not refused and `apply` is; #3552 flips this.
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

/// A partitioned table `app.p` with the partitions `app.a` and `app.b`, a view
/// over each, and the plan that detaches `app.a` and renames the column `d`.
const PARTITIONED: &str = "\
CREATE TABLE app.p (k int NOT NULL, d int, PRIMARY KEY (k)) PARTITION BY RANGE (k);
CREATE TABLE app.a PARTITION OF app.p FOR VALUES FROM (0) TO (10);
CREATE TABLE app.b PARTITION OF app.p FOR VALUES FROM (10) TO (20);
CREATE VIEW app.v_a AS SELECT d FROM app.a;
CREATE VIEW app.v_b AS SELECT d FROM app.b;
";

/// Detaches `app.a`, declared as a table of its own whose column is `column`,
/// and renames the parent's column `d` to `e`.
fn detach_a_and_rename_d(d: &Demo, column: &str) {
    let parent = d.dir.join("schema/app.p.yml");
    let text = std::fs::read_to_string(&parent).unwrap();
    let kept: Vec<_> = text.lines().filter(|l| !l.starts_with("  a:")).collect();
    std::fs::write(&parent, kept.join("\n") + "\n").unwrap();
    std::fs::write(
        d.dir.join("schema/app.a.yml"),
        "table: app.a\ncolumns:\n  k: {type: integer, nullable: false}\n  d: {type: integer}\n\
         primary_key:\n  name: a_pkey\n  columns: [k]\n",
    )
    .unwrap();
    succeeds(d.run(&["rename", "app.p.d", "e"]));
    if column != "d" {
        let child = d.dir.join("schema/app.a.yml");
        let text = std::fs::read_to_string(&child).unwrap();
        std::fs::write(&child, text.replace("  d: {", &format!("  {column}: {{"))).unwrap();
        succeeds(d.run(&["rename", "app.a.d", column]));
    }
}

/// The plan runs the detach before the rename, so the detached table is not
/// renamed with its parent's column and a view that reads it keeps its text.
/// The read of the catalog is of the database before the plan, which still
/// holds the partition under its parent, so the plan used to refuse a view
/// `apply` leaves alone. The view over the partition that stays is refused
/// all the same, and the apply of the rest then succeeds.
pub(crate) fn a_view_over_a_partition_detached_before_the_rename_is_not_refused(pg: Pg) {
    let (own, d) = adopted(pg, "followers_detached_first", PARTITIONED);
    let connection = own.connection();
    detach_a_and_rename_d(&d, "d");
    let refused = plan_to(&d, connection).0;
    assert_eq!(
        left_behind(&refused),
        set(&["view app.v_b"]),
        "{}",
        stderr(&refused)
    );
    forget(&d, "view app.v_b");
    let (planned, plan) = plan_to(&d, connection);
    assert_eq!(code(&planned), 0, "{}", stderr(&planned));
    succeeds(approved_apply(
        &d,
        connection,
        &plan,
        &["--allow", "rename", "--allow", "destructive"],
    ));
    // The apply compared the read-back with the plan and found nothing moved:
    // the view still reads the detached table's own column.
    assert_eq!(
        scalar(
            connection,
            "SELECT (pg_get_viewdef('app.v_a'::regclass) LIKE '%SELECT d%FROM app.a%')::int::bigint"
        ),
        1
    );
}

/// Two columns of one parent renamed after the same detach: the list of what
/// left is made once and both renames skip it, so a view over the detached
/// partition is refused for neither and the views over the partition that stays
/// are refused for both.
pub(crate) fn two_renames_of_one_parent_after_a_detach_both_skip_the_detached_partition(pg: Pg) {
    let (own, d) = adopted(
        pg,
        "followers_two_renames",
        "\
CREATE TABLE app.p (k int NOT NULL, d int, n int, PRIMARY KEY (k)) PARTITION BY RANGE (k);
CREATE TABLE app.a PARTITION OF app.p FOR VALUES FROM (0) TO (10);
CREATE TABLE app.b PARTITION OF app.p FOR VALUES FROM (10) TO (20);
CREATE VIEW app.v_a_d AS SELECT d FROM app.a;
CREATE VIEW app.v_a_n AS SELECT n FROM app.a;
CREATE VIEW app.v_b_d AS SELECT d FROM app.b;
CREATE VIEW app.v_b_n AS SELECT n FROM app.b;
",
    );
    let connection = own.connection();
    let parent = d.dir.join("schema/app.p.yml");
    let text = std::fs::read_to_string(&parent).unwrap();
    let kept: Vec<_> = text.lines().filter(|l| !l.starts_with("  a:")).collect();
    std::fs::write(&parent, kept.join("\n") + "\n").unwrap();
    std::fs::write(
        d.dir.join("schema/app.a.yml"),
        "table: app.a\ncolumns:\n  k: {type: integer, nullable: false}\n  d: {type: integer}\n  \
         n: {type: integer}\nprimary_key:\n  name: a_pkey\n  columns: [k]\n",
    )
    .unwrap();
    succeeds(d.run(&["rename", "app.p.d", "e"]));
    succeeds(d.run(&["rename", "app.p.n", "f"]));
    let refused = plan_to(&d, connection).0;
    assert_eq!(
        left_behind(&refused),
        set(&["view app.v_b_d", "view app.v_b_n"]),
        "{}",
        stderr(&refused)
    );
    forget(&d, "view app.v_b_d");
    forget(&d, "view app.v_b_n");
    let (planned, plan) = plan_to(&d, connection);
    assert_eq!(code(&planned), 0, "{}", stderr(&planned));
    succeeds(approved_apply(
        &d,
        connection,
        &plan,
        &["--allow", "rename", "--allow", "destructive"],
    ));
    for view in ["v_a_d", "v_a_n"] {
        assert_eq!(
            scalar(
                connection,
                &format!(
                    "SELECT (pg_get_viewdef('app.{view}'::regclass) LIKE '%FROM app.a%')::int::bigint"
                )
            ),
            1
        );
    }
}

/// The membership is the one at the rename and not at the end of the plan: a
/// partition declared with the new column name is renamed with its parent, the
/// plan renames first and detaches after, and both views are refused.
pub(crate) fn a_view_over_a_partition_detached_after_the_rename_is_refused(pg: Pg) {
    let (own, d) = adopted(pg, "followers_detached_last", PARTITIONED);
    let connection = own.connection();
    detach_a_and_rename_d(&d, "e");
    let refused = plan_to(&d, connection).0;
    assert_eq!(
        left_behind(&refused),
        set(&["view app.v_a", "view app.v_b"]),
        "{}",
        stderr(&refused)
    );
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
        let edges = pbps_pg::rename_followers::edges(
            &mut conn,
            &[column.clone(), table.clone()],
            &none,
            &Default::default(),
        )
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
            pbps_pg::rename_followers::edges(&mut conn, &[], &none, &Default::default())
                .await
                .unwrap()
                .is_empty()
        );
        // Absent is not empty.
        for missing in [
            RenameTarget::Table("app.nope".parse().unwrap()),
            RenameTarget::Column("app.t.nope".parse().unwrap()),
        ] {
            let error = pbps_pg::rename_followers::edges(
                &mut conn,
                &[column.clone(), missing],
                &none,
                &Default::default(),
            )
            .await
            .unwrap_err();
            assert!(
                error.to_string().contains("not in this database"),
                "{error}"
            );
        }
    });
}

/// The modules each target's edges reach, by target, for `gone`.
async fn modules_by_target(
    conn: &mut pbps_db::Conn,
    targets: &[pbps_db::impact::RenameTarget],
    gone: pbps_pg::rename_followers::Gone,
) -> Vec<BTreeSet<String>> {
    let edges = pbps_pg::rename_followers::edges(conn, targets, &BTreeSet::new(), &gone)
        .await
        .unwrap();
    (0..targets.len())
        .map(|at| {
            edges
                .iter()
                .filter(|e| e.target == at)
                .filter_map(|e| e.module())
                .map(|(_, id)| id.shown().to_string())
                .collect()
        })
        .collect()
}

/// The statement's own reading of the lists of [`pbps_pg::rename_followers::Gone`]:
/// a target skips exactly the partitions of the list it names, two targets that
/// name one list skip the same, and a target that names none skips none.
pub(crate) fn a_target_walks_past_the_partitions_of_its_own_list(pg: Pg) {
    use pbps_db::impact::RenameTarget;
    use pbps_pg::rename_followers::Gone;
    let own = OwnDatabase::new(&pg.url(), &format!("followers_lists{}", pg.major()));
    on_server(
        own.connection(),
        "CREATE SCHEMA app;
CREATE TABLE app.p (k int NOT NULL, d int, n int, PRIMARY KEY (k)) PARTITION BY RANGE (k);
CREATE TABLE app.a PARTITION OF app.p FOR VALUES FROM (0) TO (10);
CREATE TABLE app.b PARTITION OF app.p FOR VALUES FROM (10) TO (20);
CREATE VIEW app.v_a AS SELECT d, n FROM app.a;
CREATE VIEW app.v_b AS SELECT d, n FROM app.b;
",
    );
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let mut conn = pbps_db::Conn::connect(pbps_db::Driver::Postgres, own.connection())
            .await
            .unwrap();
        let targets = [
            RenameTarget::Column("app.p.d".parse().unwrap()),
            RenameTarget::Column("app.p.n".parse().unwrap()),
        ];
        let table = |name: &str| -> pbps_model::TableName { name.parse().unwrap() };
        let both = |names: &[&str]| -> BTreeSet<String> {
            names.iter().map(|n| (*n).to_owned()).collect()
        };
        // Two lists: each target skips its own partition and reaches the other.
        let two = Gone {
            lists: vec![vec![table("app.a")], vec![table("app.b")]],
            of: vec![Some(0), Some(1)],
        };
        assert_eq!(
            modules_by_target(&mut conn, &targets, two).await,
            vec![both(&["app.v_b"]), both(&["app.v_a"])]
        );
        // One list named twice is resolved for both.
        let shared = Gone {
            lists: vec![vec![table("app.a")]],
            of: vec![Some(0), Some(0)],
        };
        assert_eq!(
            modules_by_target(&mut conn, &targets, shared).await,
            vec![both(&["app.v_b"]), both(&["app.v_b"])]
        );
        // A name that is not in the database skips nothing, and no list skips
        // nothing.
        let unknown = Gone {
            lists: vec![vec![table("app.gone")]],
            of: vec![Some(0), None],
        };
        let both_views = both(&["app.v_a", "app.v_b"]);
        assert_eq!(
            modules_by_target(&mut conn, &targets, unknown).await,
            vec![both_views.clone(), both_views.clone()]
        );
        assert_eq!(
            modules_by_target(&mut conn, &targets, Gone::default()).await,
            vec![both_views.clone(), both_views]
        );
    });
}

/// What `rename_followers` reads a stored tree for: `:relid <oid> ` in the node
/// text of a view's rule, a `BEGIN ATOMIC` body and a trigger's `WHEN`. The
/// oid is always followed by a space on the servers this runs on, and the
/// predicate keeps that delimiter, so the oid of one relation never matches
/// the oid of another that it is a prefix of. Pinned on the text the server
/// prints (every stored tree of the database, and a view over the table) and
/// on text made up for the prefix case, which an oid counter cannot be made to
/// produce cheaply.
pub(crate) fn a_stored_tree_names_a_relation_by_its_oid_and_a_space(pg: Pg) {
    let own = OwnDatabase::new(&pg.url(), &format!("followers_tree{}", pg.major()));
    let connection = own.connection();
    on_server(
        connection,
        &format!(
            "{BASE}\
CREATE VIEW app.v AS SELECT b FROM app.t;
CREATE VIEW app.v_sub AS SELECT s.b FROM (SELECT b FROM app.t) AS s;
CREATE FUNCTION app.f() RETURNS bigint LANGUAGE sql BEGIN ATOMIC SELECT count(b) FROM app.t; END;
CREATE TRIGGER trg_when BEFORE UPDATE ON app.t FOR EACH ROW
  WHEN (new.b IS DISTINCT FROM old.b) EXECUTE FUNCTION app.trg();
"
        ),
    );
    const TREES: &str = "\
(SELECT ev_action::text AS t FROM pg_rewrite
  UNION ALL SELECT prosqlbody::text FROM pg_proc WHERE prosqlbody IS NOT NULL
  UNION ALL SELECT tgqual::text FROM pg_trigger WHERE tgqual IS NOT NULL) trees";
    // Always a space after the oid, in every tree of the database, and the
    // pattern is not vacuous: there are trees that name a relation.
    assert_eq!(
        scalar(
            connection,
            &format!("SELECT count(*) FROM {TREES} WHERE t ~ ':relid [0-9]+[^ 0-9]'")
        ),
        0
    );
    assert!(
        scalar(
            connection,
            &format!("SELECT count(*) FROM {TREES} WHERE t ~ ':relid [1-9][0-9]* '")
        ) > 50
    );
    let names = |tree: &str, oid: &str| -> i64 {
        let predicate = pbps_pg::rename_followers::NAMES_RELATION
            .replace("$1", tree)
            .replace("$2", oid);
        scalar(
            connection,
            &format!("SELECT CASE WHEN {predicate} THEN 1::bigint ELSE 0::bigint END"),
        )
    };
    let tree_of = |view: &str| {
        format!(
            "(SELECT ev_action::text FROM pg_rewrite WHERE ev_class = '{view}'::regclass AND rulename = '_RETURN')"
        )
    };
    let oid = "('app.t'::regclass::oid::int8)";
    assert_eq!(names(&tree_of("app.v"), oid), 1);
    // A relation inside a subquery is in the range table of the view too.
    assert_eq!(names(&tree_of("app.v_sub"), oid), 1);
    // A relation that is a prefix of the one named, and the next one, are not.
    assert_eq!(names(&tree_of("app.v"), &format!("({oid} / 10)")), 0);
    assert_eq!(names(&tree_of("app.v"), &format!("({oid} + 1)")), 0);
    // Made-up text: the delimiter is what separates 123 from 1234.
    assert_eq!(names("':relid 1234 :inh true'", "123"), 0);
    assert_eq!(names("':relid 123 :inh true'", "123"), 1);
    assert_eq!(names("':relid 123 :inh true :relid 12 :inh'", "12"), 1);
    assert_eq!(names("':relid 123 :inh true'", "12"), 0);
    // A tree that is absent names nothing, and is not an error.
    assert_eq!(
        scalar(
            connection,
            &format!(
                "SELECT CASE WHEN COALESCE({}, false) THEN 1::bigint ELSE 0::bigint END",
                pbps_pg::rename_followers::NAMES_RELATION
                    .replace("$1", "NULL")
                    .replace("$2", oid)
            )
        ),
        0
    );
}
