//! The one walk over the names a declaration refers to (DEC-3325.1, DEC-3325.2).
//!
//! The walk lives in `pbps-model`. It is tested here, where a declaration can be
//! written as the file a user writes: every slot has a YAML spelling, and a
//! slot the walk misses keeps the old name in it.

use std::path::{Path, PathBuf};

use std::collections::BTreeSet;

use pbps_model::name_slots::{self, Dangling, Holder, Place};
use pbps_model::object_ref::{ObjectDeps, ObjectRef, Root};
use pbps_model::{ColumnName, Intent, ModuleId, RoleName, Schema, TableName};

fn table(name: &str) -> TableName {
    name.parse().unwrap()
}

fn column(on: &str, from: &str, to: &str) -> Intent {
    Intent::RenameColumn {
        table: table(on),
        from: from.into(),
        to: to.into(),
    }
}

fn renamed_table(from: &str, to: &str) -> Intent {
    Intent::RenameTable {
        from: table(from),
        to: table(to),
    }
}

fn role(from: &str, to: &str) -> Intent {
    Intent::RenameRole {
        from: from.into(),
        to: to.into(),
    }
}

fn load(files: &[(&str, &str)]) -> pbps_load::Loaded {
    let files: Vec<(PathBuf, String)> = files
        .iter()
        .map(|(path, text)| (Path::new(path).to_owned(), (*text).to_owned()))
        .collect();
    pbps_load::load_schema_files(&files).unwrap_or_else(|e| panic!("{e:?}"))
}

/// Walks everything the project declares and gives the places rewritten and
/// left, as `<name> <slot>` lines.
fn carry(loaded: &mut pbps_load::Loaded, intents: &[Intent]) -> (Vec<String>, Vec<String>) {
    let declared: Schema = loaded.schema.clone();
    let mut rule = Dangling::new(&declared, intents);
    walk(loaded, &mut rule);
    (lines(&rule.rewritten), lines(&rule.kept))
}

fn walk(loaded: &mut pbps_load::Loaded, rule: &mut Dangling<'_>) {
    name_slots::project_slots(
        &mut loaded.schema,
        &mut [&mut loaded.hints.annotations.declared],
        true,
        rule,
    );
}

/// The places as `<name> <slot>`, whichever declaration holds each: one test
/// below pins that.
fn lines(places: &BTreeSet<Place>) -> Vec<String> {
    places
        .iter()
        .map(|(_, old, slot)| (old, slot))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .map(|(old, slot)| {
            let old = match old {
                Root::Table(t) => t.shown().to_string(),
                Root::Column(c) => c.shown().to_string(),
                Root::Role(r) => r.shown().to_string(),
                other @ (Root::Type(_) | Root::Module(_)) => panic!("{other:?}"),
            };
            format!("{old} {slot}")
        })
        .collect()
}

const PARENT: &str = "\
table: app.parent
columns:
  id: {type: int, nullable: false}
  code: {type: int, nullable: false}
  note: {type: int}
primary_key: [code]
unique:
  uq: [code, note]
indexes:
  ix:
    columns: [code]
    include: [note]
exclude:
  ex:
    method: btree
    keys:
    - {column: code, operator: '='}
    include: [note]
checks:
  ck: code > 0
data:
  mode: ensure
  rows:
    '1': {id: 1, note: 2}
";

/// A table with row-level security cannot declare rows, so its policy has a
/// table of its own.
const GUARDED: &str = "\
table: app.guarded
columns:
  id: {type: int, nullable: false}
row_security:
  enabled: true
row_policies:
  p:
    command: all
    to: [reader, outsider]
    using: id > 0
";

const CHILD: &str = "\
table: app.child
columns:
  id: {type: int, nullable: false}
  pid: {type: int}
foreign_keys:
  fk:
    columns: [pid]
    references: app.parent(code)
depends_on:
  - table::app.parent
  - column::app.parent.code
  - role::reader
";

const EV: &str = "\
table: app.ev
columns:
  ts: {type: date, nullable: false}
  u: {type: int}
partition_by: [ts]
partitions:
  ev_a:
    from: [MINVALUE]
    to: [MAXVALUE]
    columns:
      u: {nullable: false}
    indexes:
      a_ix:
        columns: [u]
";

const TEMPORAL: &str = "\
table: dbo.price
columns:
  id: {type: int, nullable: false}
  since: {type: 'datetime2', nullable: false}
  until: {type: 'datetime2', nullable: false}
primary_key: [id]
system_time:
  period: [since, until]
  versioning:
    history: dbo.price_history
";

const READER: &str = "\
role: reader
grants:
  app.parent: [select]
  sequence::app.parent.id: [usage]
  schema::app: [usage]
";

const TRIGGER: &str = "\
trigger: app.trg
on: app.parent
definition: |-
  AFTER INSERT AS SELECT 1
";

fn project() -> pbps_load::Loaded {
    load(&[
        ("parent.yml", PARENT),
        ("child.yml", CHILD),
        ("reader.yml", READER),
        ("guarded.yml", GUARDED),
    ])
}

/// Renames the declaration's own keys, as a user editing the files would: the
/// walk is only ever asked about references.
fn rename_key(loaded: &mut pbps_load::Loaded, on: &str, from: &str, to: &str) {
    let t = loaded.schema.tables.get_mut(&table(on)).unwrap();
    let column = t.columns.shift_remove(&ColumnName::from(from)).unwrap();
    t.columns.insert(to.into(), column);
}

fn move_table(loaded: &mut pbps_load::Loaded, from: &str, to: &str) {
    move_table_in(&mut loaded.schema, from, to);
}

fn move_table_in(schema: &mut Schema, from: &str, to: &str) {
    let t = schema.tables.remove(&table(from)).unwrap();
    schema.tables.insert(table(to), t);
}

#[test]
fn every_name_slot_follows_a_column_rename() {
    let mut loaded = project();
    rename_key(&mut loaded, "app.parent", "code", "label");
    rename_key(&mut loaded, "app.parent", "note", "remark");
    rename_key(&mut loaded, "app.parent", "id", "pk");
    rename_key(&mut loaded, "app.child", "pid", "parent_id");
    let (rewritten, kept) = carry(
        &mut loaded,
        &[
            column("app.child", "pid", "parent_id"),
            column("app.parent", "code", "label"),
            column("app.parent", "note", "remark"),
            column("app.parent", "id", "pk"),
        ],
    );
    assert_eq!(
        rewritten,
        [
            "app.child.pid foreign_keys.fk.columns",
            "app.parent.code depends_on",
            "app.parent.code exclude.ex",
            "app.parent.code foreign_keys.fk.references",
            "app.parent.code indexes.ix",
            "app.parent.code primary_key",
            "app.parent.code unique.uq",
            "app.parent.id data.rows",
            "app.parent.id grants",
            "app.parent.note data.rows",
            "app.parent.note exclude.ex",
            "app.parent.note indexes.ix.include",
            "app.parent.note unique.uq",
        ]
    );
    assert!(kept.is_empty(), "{kept:?}");
    let parent = &loaded.schema.tables[&table("app.parent")];
    let named: Vec<ColumnName> = vec!["label".into()];
    assert_eq!(parent.primary_key.as_ref().unwrap().columns, named);
    let row = &parent.data.as_ref().unwrap().rows;
    let cells: Vec<&str> = row
        .values()
        .flat_map(|r| r.columns().map(|(c, _)| c.raw()))
        .collect();
    assert_eq!(cells, ["pk", "remark"]);
    let child = &loaded.schema.tables[&table("app.child")];
    let fk = child.foreign_keys.values().next().unwrap();
    assert_eq!(fk.references_columns, named);
    assert_eq!(fk.columns, [ColumnName::from("parent_id")]);
}

#[test]
fn a_partitions_own_parts_and_a_period_follow_a_column_rename() {
    let mut loaded = load(&[("ev.yml", EV), ("price.yml", TEMPORAL)]);
    rename_key(&mut loaded, "app.ev", "ts", "at");
    rename_key(&mut loaded, "app.ev", "u", "w");
    rename_key(&mut loaded, "dbo.price", "since", "valid_from");
    rename_key(&mut loaded, "dbo.price", "until", "valid_to");
    let (rewritten, kept) = carry(
        &mut loaded,
        &[
            column("app.ev", "ts", "at"),
            column("app.ev", "u", "w"),
            column("dbo.price", "since", "valid_from"),
            column("dbo.price", "until", "valid_to"),
        ],
    );
    assert!(kept.is_empty(), "{kept:?}");
    assert_eq!(
        rewritten,
        [
            "app.ev.ts partition_by",
            "app.ev.u indexes.a_ix",
            "app.ev.u partitions.columns",
            "dbo.price.since system_time.period",
            "dbo.price.until system_time.period",
        ]
    );
    let child = &loaded.schema.tables[&table("app.ev_a")];
    let own: Vec<&str> = child
        .partition_of
        .as_ref()
        .unwrap()
        .columns
        .keys()
        .map(ColumnName::raw)
        .collect();
    assert_eq!(own, ["w"]);
}

#[test]
fn every_name_slot_follows_a_table_rename() {
    let mut loaded = load(&[
        ("parent.yml", PARENT),
        ("child.yml", CHILD),
        ("reader.yml", READER),
        ("guarded.yml", GUARDED),
        ("trg.yml", TRIGGER),
        ("price.yml", TEMPORAL),
    ]);
    move_table(&mut loaded, "app.parent", "app.master");
    let (rewritten, kept) = carry(
        &mut loaded,
        &[
            renamed_table("app.parent", "app.master"),
            renamed_table("dbo.price_history", "dbo.price_past"),
        ],
    );
    assert!(kept.is_empty(), "{kept:?}");
    assert_eq!(
        rewritten,
        [
            "app.parent depends_on",
            "app.parent foreign_keys.fk.references",
            "app.parent grants",
            "app.parent on",
            "dbo.price_history system_time.versioning.history",
        ]
    );
    assert!(loaded.schema.modules.contains_key(&ModuleId::Trigger {
        on: table("app.master"),
        name: "trg".into()
    }));
    let grants: Vec<String> = loaded.schema.roles[&RoleName::from("reader")]
        .grants
        .keys()
        .map(|g| g.raw().to_string())
        .collect();
    assert_eq!(
        grants,
        ["app.master", "schema::app", "sequence::app.master.id"]
    );
    let edges = format!("{:?}", loaded.hints.annotations.declared);
    assert!(!edges.contains("name: \"parent\""), "{edges}");
    assert!(edges.contains("name: \"master\""), "{edges}");
}

#[test]
fn a_column_renamed_along_with_its_table_is_looked_up_under_the_new_table() {
    let mut loaded = project();
    move_table(&mut loaded, "app.parent", "app.master");
    rename_key(&mut loaded, "app.master", "code", "label");
    carry(
        &mut loaded,
        &[
            renamed_table("app.parent", "app.master"),
            column("app.master", "code", "label"),
        ],
    );
    let child = &loaded.schema.tables[&table("app.child")];
    let fk = child.foreign_keys.values().next().unwrap();
    assert_eq!(fk.references_table, table("app.master"));
    assert_eq!(fk.references_columns, [ColumnName::from("label")]);
}

#[test]
fn every_name_slot_follows_a_role_rename() {
    let mut loaded = project();
    let reader = loaded
        .schema
        .roles
        .remove(&RoleName::from("reader"))
        .unwrap();
    loaded.schema.roles.insert("auditor".into(), reader);
    let (rewritten, kept) = carry(&mut loaded, &[role("reader", "auditor")]);
    assert!(kept.is_empty(), "{kept:?}");
    assert_eq!(rewritten, ["reader depends_on", "reader row_policies.p.to"]);
    let policy = &loaded.schema.tables[&table("app.guarded")].row_policies["p"];
    let pbps_model::PolicyRoles::Roles(to) = &policy.to else {
        panic!("{:?}", policy.to)
    };
    let to: Vec<&str> = to.iter().map(RoleName::raw).collect();
    // `outsider` is a role pbps does not declare, and no rename names it.
    assert_eq!(to, ["auditor", "outsider"]);
}

#[test]
fn another_tables_column_of_the_same_name_is_untouched() {
    let other = "\
table: app.other
columns:
  code: {type: int, nullable: false}
primary_key: [code]
";
    let mut loaded = load(&[("parent.yml", PARENT), ("other.yml", other)]);
    rename_key(&mut loaded, "app.parent", "code", "label");
    carry(&mut loaded, &[column("app.parent", "code", "label")]);
    let other = &loaded.schema.tables[&table("app.other")];
    assert_eq!(
        other.primary_key.as_ref().unwrap().columns,
        [ColumnName::from("code")]
    );
}

#[test]
fn a_name_declared_again_is_left_and_listed() {
    // A swap: both names are declared, so no reference can be said to mean the
    // other one now.
    let mut loaded = project();
    let (rewritten, kept) = carry(
        &mut loaded,
        &[
            column("app.parent", "code", "note"),
            renamed_table("app.parent", "app.child"),
            role("reader", "auditor"),
        ],
    );
    assert!(rewritten.is_empty(), "{rewritten:?}");
    assert!(
        kept.contains(&"app.parent.code primary_key".to_owned()),
        "{kept:?}"
    );
    assert!(
        kept.contains(&"app.parent foreign_keys.fk.references".to_owned()),
        "{kept:?}"
    );
    assert!(
        kept.contains(&"reader row_policies.p.to".to_owned()),
        "{kept:?}"
    );
    assert_eq!(loaded.schema.tables, project().schema.tables);

    // A computed column holds the name as much as a stored one.
    let computed = "\
table: dbo.t
columns:
  id: {type: int, nullable: false}
  label: {type: int}
computed:
  code: {expression: 'id + 1'}
indexes:
  ix:
    columns: [code]
";
    let mut loaded = load(&[("t.yml", computed)]);
    let (rewritten, kept) = carry(&mut loaded, &[column("dbo.t", "code", "label")]);
    assert!(rewritten.is_empty(), "{rewritten:?}");
    assert_eq!(kept, ["dbo.t.code indexes.ix"]);
}

#[test]
fn a_row_holding_both_names_keeps_both_cells() {
    let both = "\
table: app.t
columns:
  id: {type: int, nullable: false}
  label: {type: int}
primary_key: [id]
data:
  mode: ensure
  rows:
    '1': {code: 1, label: 2}
";
    let mut loaded = load(&[("t.yml", both)]);
    let declared = loaded.schema.clone();
    let intents = [column("app.t", "code", "label")];
    let mut rule = Dangling::new(&declared, &intents);
    walk(&mut loaded, &mut rule);
    assert!(rule.rewritten.is_empty(), "{:?}", rule.rewritten);
    assert_eq!(rule.clashed.len(), 1);
    assert_eq!(loaded.schema.tables, declared.tables);
}

#[test]
fn two_grants_that_would_meet_are_both_left_and_listed() {
    let table_c = "\
table: app.c
columns:
  id: {type: int, nullable: false}
";
    let role = "\
role: r
grants:
  app.a: [select]
  app.c: [update]
";
    let mut loaded = load(&[("c.yml", table_c), ("r.yml", role)]);
    let before = loaded.schema.roles.clone();
    let declared = loaded.schema.clone();
    let intents = [renamed_table("app.a", "app.c")];
    let mut rule = Dangling::new(&declared, &intents);
    walk(&mut loaded, &mut rule);
    assert_eq!(loaded.schema.roles, before);
    assert!(rule.rewritten.is_empty(), "{:?}", rule.rewritten);
    assert_eq!(lines(&rule.clashed), ["app.a grants"]);

    // Leaving one entry keeps its name taken, which the next one wanted.
    let role = "\
role: r
grants:
  app.a: [select]
  app.b: [insert]
  app.c: [update]
";
    let mut loaded = load(&[("c.yml", table_c), ("r.yml", role)]);
    let before = loaded.schema.roles.clone();
    let intents = [
        renamed_table("app.a", "app.b"),
        renamed_table("app.b", "app.c"),
    ];
    let mut rule = Dangling::new(&declared, &intents);
    walk(&mut loaded, &mut rule);
    assert_eq!(loaded.schema.roles, before);
    assert!(rule.rewritten.is_empty(), "{:?}", rule.rewritten);
    assert_eq!(lines(&rule.clashed), ["app.a grants", "app.b grants"]);

    // Two entries wanting one name the map does not hold yet.
    let role = "\
role: r
grants:
  app.a: [select]
  app.b: [insert]
";
    let mut loaded = load(&[("c.yml", table_c), ("r.yml", role)]);
    let before = loaded.schema.roles.clone();
    let intents = [
        renamed_table("app.a", "app.c"),
        renamed_table("app.b", "app.c"),
    ];
    let mut rule = Dangling::new(&declared, &intents);
    walk(&mut loaded, &mut rule);
    assert_eq!(loaded.schema.roles, before);
    assert_eq!(lines(&rule.clashed), ["app.a grants", "app.b grants"]);
}

/// Two partitioned tables, and a file that depends on a column of a partition
/// of each.
const MONTHS: &str = "\
table: app.m
columns:
  ts: {type: date, nullable: false}
partition_by: [ts]
partitions:
  m_a:
    from: [MINVALUE]
    to: [MAXVALUE]
";

const WATCHER: &str = "\
table: app.watcher
columns:
  id: {type: int, nullable: false}
depends_on:
  - column::app.ev_a.ts
  - column::app.m_a.ts
";

/// Moves the parent's key and leaves its partitions naming the old one, as a
/// rename made in memory would. A reloaded file spells the new name in both.
#[test]
fn a_partitions_column_is_found_through_a_parent_still_spelled_the_old_way() {
    let mut loaded = load(&[("ev.yml", EV), ("m.yml", MONTHS), ("w.yml", WATCHER)]);
    move_table(&mut loaded, "app.ev", "app.events");
    rename_key(&mut loaded, "app.events", "ts", "at");
    carry(
        &mut loaded,
        &[
            renamed_table("app.ev", "app.events"),
            column("app.events", "ts", "at"),
        ],
    );
    let edges: Vec<String> = loaded.hints.annotations.declared.0[0]
        .1
        .iter()
        .map(|edge| {
            let Root::Column(c) = &edge.root else {
                panic!("{:?}", edge.root)
            };
            c.shown().to_string()
        })
        .collect();
    // The other table's parent was not renamed: its partition is untouched.
    assert_eq!(edges, ["app.ev_a.at", "app.m_a.ts"]);
}

#[test]
fn two_members_of_a_set_that_become_equal_are_one() {
    let guarded = GUARDED.replace("[reader, outsider]", "[reader, auditor]");
    let mut loaded = load(&[("guarded.yml", &guarded)]);
    let declared = loaded.schema.clone();
    let intents = [role("reader", "auditor")];
    let mut rule = Dangling::new(&declared, &intents);
    walk(&mut loaded, &mut rule);
    assert_eq!(lines(&rule.rewritten), ["reader row_policies.p.to"]);
    assert!(rule.kept.is_empty() && rule.clashed.is_empty());
    let policy = &loaded.schema.tables[&table("app.guarded")].row_policies["p"];
    let pbps_model::PolicyRoles::Roles(to) = &policy.to else {
        panic!("{:?}", policy.to)
    };
    let to: Vec<&str> = to.iter().map(RoleName::raw).collect();
    assert_eq!(to, ["auditor"]);
}

#[test]
fn a_rows_rewrite_is_reported_whichever_row_beside_it_clashes() {
    for rows in [
        "    '1': {code: 1}\n    '2': {code: 1, label: 2}\n",
        "    '1': {code: 1, label: 2}\n    '2': {code: 1}\n",
    ] {
        let text = format!(
            "table: app.t\ncolumns:\n  id: {{type: int, nullable: false}}\n  label: {{type: int}}\n\
             primary_key: [id]\ndata:\n  mode: ensure\n  rows:\n{rows}"
        );
        let mut loaded = load(&[("t.yml", &text)]);
        let declared = loaded.schema.clone();
        let intents = [column("app.t", "code", "label")];
        let mut rule = Dangling::new(&declared, &intents);
        walk(&mut loaded, &mut rule);
        assert_eq!(lines(&rule.rewritten), ["app.t.code data.rows"], "{rows}");
        assert_eq!(lines(&rule.clashed), ["app.t.code data.rows"], "{rows}");
    }
}

#[test]
fn a_partition_overriding_both_names_keeps_both_overrides() {
    let mut loaded = load(&[("ev.yml", EV)]);
    rename_key(&mut loaded, "app.ev", "u", "w");
    let child = loaded.schema.tables.get_mut(&table("app.ev_a")).unwrap();
    let columns = &mut child.partition_of.as_mut().unwrap().columns;
    let own = columns[&ColumnName::from("u")].clone();
    columns.insert("w".into(), own);
    let before = columns.clone();
    carry(&mut loaded, &[column("app.ev", "u", "w")]);
    let child = &loaded.schema.tables[&table("app.ev_a")];
    assert_eq!(child.partition_of.as_ref().unwrap().columns, before);
}

#[test]
fn a_clash_names_the_table_a_rewrite_of_the_same_column_names() {
    let mut loaded = load(&[("ev.yml", EV)]);
    move_table(&mut loaded, "app.ev", "app.events");
    rename_key(&mut loaded, "app.events", "u", "w");
    let child = loaded.schema.tables.get_mut(&table("app.ev_a")).unwrap();
    let of = child.partition_of.as_mut().unwrap();
    let own = of.columns[&ColumnName::from("u")].clone();
    of.columns.insert("w".into(), own);
    let declared = loaded.schema.clone();
    let intents = [
        renamed_table("app.ev", "app.events"),
        column("app.events", "u", "w"),
    ];
    let mut rule = Dangling::new(&declared, &intents);
    walk(&mut loaded, &mut rule);
    assert_eq!(lines(&rule.clashed), ["app.events.u partitions.columns"]);
    assert_eq!(
        lines(&rule.rewritten),
        ["app.ev partitions", "app.events.u indexes.a_ix"]
    );
}

#[test]
fn a_reference_to_a_trigger_stays_where_the_trigger_may_not_move() {
    use pbps_model::object_ref::{ObjectDeps, ObjectRef};
    let on = |on: &str| {
        ObjectRef::whole(Root::Module(ModuleId::Trigger {
            on: table(on),
            name: "trg".into(),
        }))
    };
    let owner = ObjectRef::whole(Root::Table(table("app.child")));
    let mut declared = project().schema;
    move_table_in(&mut declared, "app.parent", "app.master");
    let intents = [renamed_table("app.parent", "app.master")];
    for (triggers, expected) in [(false, "app.parent"), (true, "app.master")] {
        let mut deps = ObjectDeps(vec![(owner.clone(), [on("app.parent")].into())]);
        let mut rule = Dangling::new(&declared, &intents);
        let mut nothing = Schema::default();
        name_slots::project_slots(&mut nothing, &mut [&mut deps], triggers, &mut rule);
        assert_eq!(deps.0[0].1, [on(expected)].into(), "{triggers}");
        let told: &[&str] = if triggers {
            &["app.parent depends_on"]
        } else {
            &[]
        };
        assert_eq!(lines(&rule.rewritten), told);
    }

    // Nor does a declared trigger itself.
    let mut loaded = load(&[("new.yml", NEW), ("a.yml", AUDIT_OLD)]);
    let declared = loaded.schema.clone();
    let intents = [renamed_table("app.old", "app.new")];
    let mut rule = Dangling::new(&declared, &intents);
    let moved = name_slots::project_slots(&mut loaded.schema, &mut [], false, &mut rule);
    assert_eq!(loaded.schema.modules, declared.modules);
    assert!(moved.is_empty() && rule.rewritten.is_empty(), "{moved:?}");
}

#[test]
fn a_dangling_name_with_no_rename_for_it_is_left() {
    let mut loaded = project();
    move_table(&mut loaded, "app.parent", "app.master");
    rename_key(&mut loaded, "app.master", "code", "label");
    let before = loaded.schema.clone();
    // Neither the table nor the column is said to have become anything.
    let (rewritten, kept) = carry(&mut loaded, &[role("nobody", "somebody")]);
    assert!(rewritten.is_empty(), "{rewritten:?}");
    assert!(kept.is_empty(), "{kept:?}");
    assert_eq!(loaded.schema, before);
}

#[test]
fn what_a_plans_renames_carry_stops_where_the_engines_own_rename_does() {
    let loaded = load(&[("parent.yml", PARENT), ("price.yml", TEMPORAL)]);
    let mut renames = pbps_model::Renames::default();
    renames.rename_column(table("app.parent").column("id"), "pk");
    renames.rename_column(table("app.parent").column("note"), "remark");
    renames.rename_column(table("app.parent").column("code"), "label");
    renames.rename_column(table("dbo.price").column("since"), "valid_from");
    renames.rename_table(table("dbo.price_history"), table("dbo.price_past"));
    let parent = &loaded.schema.tables[&table("app.parent")];
    let carried = renames.apply(parent, &table("app.parent"));
    // A key the engine renames is carried; a reference row is the user's.
    assert_ne!(carried.unique, parent.unique);
    let exclusion = &carried.exclude["ex"];
    assert_eq!(
        exclusion.keys[0].key.key,
        pbps_model::IndexKey::Column("label".into())
    );
    assert_eq!(exclusion.include, [ColumnName::from("remark")]);
    assert_eq!(carried.data, parent.data);
    let price = &loaded.schema.tables[&table("dbo.price")];
    assert_eq!(
        renames.apply(price, &table("dbo.price")).system_time,
        price.system_time
    );
}

#[test]
fn a_plan_that_renames_onto_a_dropped_column_leaves_no_entry_under_the_old_name() {
    let loaded = load(&[("ev.yml", EV)]);
    let mut child = loaded.schema.tables[&table("app.ev_a")].clone();
    let of = child.partition_of.as_mut().unwrap();
    let mut other = of.columns[&ColumnName::from("u")].clone();
    other.not_null = !other.not_null;
    of.columns.insert("v".into(), other.clone());
    // `v` is dropped and `u` takes its name: the old side reads one entry, the
    // later old key's, as before the walk.
    let mut renames = pbps_model::Renames::default();
    renames.rename_column(table("app.ev").column("u"), "v");
    let carried = renames.apply(&child, &table("app.ev_a"));
    let keys: Vec<&str> = carried
        .partition_of
        .as_ref()
        .unwrap()
        .columns
        .keys()
        .map(ColumnName::raw)
        .collect();
    assert_eq!(keys, ["v"]);
    assert_eq!(
        carried.partition_of.as_ref().unwrap().columns[&ColumnName::from("v")],
        other
    );
}

#[test]
fn a_partitions_parent_follows_the_parents_rename_both_ways() {
    let mut loaded = load(&[("ev.yml", EV)]);
    let parent_of = |t: &pbps_model::Table| t.partition_of.as_ref().unwrap().parent.clone();
    let child = loaded.schema.tables[&table("app.ev_a")].clone();

    let mut renames = pbps_model::Renames::default();
    renames.rename_table(table("app.ev"), table("app.events"));
    assert_eq!(
        parent_of(&renames.apply(&child, &table("app.ev_a"))),
        table("app.events")
    );

    move_table(&mut loaded, "app.ev", "app.events");
    let (rewritten, _) = carry(&mut loaded, &[renamed_table("app.ev", "app.events")]);
    assert_eq!(rewritten, ["app.ev partitions"]);
    assert_eq!(
        parent_of(&loaded.schema.tables[&table("app.ev_a")]),
        table("app.events")
    );
}

/// A table under its new name, and a trigger of one name on each of the two.
const NEW: &str = "\
table: app.new
columns:
  id: {type: int, nullable: false}
";
const AUDIT_OLD: &str = "\
trigger: app.audit
on: app.old
definition: |-
  AFTER INSERT AS SELECT 1
";
const AUDIT_NEW: &str = "\
trigger: app.audit
on: app.new
definition: |-
  AFTER INSERT AS SELECT 2
";

#[test]
fn a_trigger_that_would_take_anothers_identity_is_left() {
    let mut loaded = load(&[("new.yml", NEW), ("a.yml", AUDIT_OLD), ("b.yml", AUDIT_NEW)]);
    let before = loaded.schema.modules.clone();
    let declared = loaded.schema.clone();
    let intents = [renamed_table("app.old", "app.new")];
    let mut rule = Dangling::new(&declared, &intents);
    let moved = name_slots::project_slots(
        &mut loaded.schema,
        &mut [&mut loaded.hints.annotations.declared],
        true,
        &mut rule,
    );
    assert_eq!(loaded.schema.modules, before);
    assert!(moved.is_empty(), "{moved:?}");
    assert_eq!(lines(&rule.clashed), ["app.old on"]);
    assert!(rule.rewritten.is_empty(), "{:?}", rule.rewritten);
}

fn trigger(on: &str, name: &str) -> ModuleId {
    ModuleId::Trigger {
        on: table(on),
        name: name.into(),
    }
}

#[test]
fn every_reference_to_a_trigger_that_is_left_stays_as_written() {
    // The file that names `app.old`'s trigger, in a list of its own.
    let mut loaded = load(&[("new.yml", NEW), ("a.yml", AUDIT_OLD), ("b.yml", AUDIT_NEW)]);
    let declared = loaded.schema.clone();
    let intents = [renamed_table("app.old", "app.new")];
    let mut rule = Dangling::new(&declared, &intents);
    use pbps_model::object_ref::{ObjectDeps, ObjectRef};
    let object = |id: ModuleId| ObjectRef::whole(Root::Module(id));
    let table_ref = ObjectRef::whole(Root::Table(table("app.new")));
    let mut first = ObjectDeps(vec![(
        object(trigger("app.old", "audit")),
        [table_ref.clone()].into(),
    )]);
    let mut second = ObjectDeps(vec![(
        table_ref,
        [object(trigger("app.old", "audit"))].into(),
    )]);
    let before = (first.clone(), second.clone());
    name_slots::project_slots(
        &mut loaded.schema,
        &mut [&mut first, &mut second],
        true,
        &mut rule,
    );
    assert_eq!((first, second), before);
    assert!(rule.rewritten.is_empty(), "{:?}", rule.rewritten);
}

#[test]
fn a_trigger_that_moves_takes_its_references_with_it() {
    let mut loaded = load(&[("new.yml", NEW), ("a.yml", AUDIT_OLD)]);
    let declared = loaded.schema.clone();
    let intents = [renamed_table("app.old", "app.new")];
    let mut rule = Dangling::new(&declared, &intents);
    use pbps_model::object_ref::{ObjectDeps, ObjectRef};
    let named = |on: &str| ObjectRef::whole(Root::Module(trigger(on, "audit")));
    // The second owner is already spelled as the first would be.
    let mut deps = ObjectDeps(vec![
        (named("app.old"), [].into()),
        (named("app.new"), [named("app.old")].into()),
    ]);
    let moved = name_slots::project_slots(&mut loaded.schema, &mut [&mut deps], true, &mut rule);
    assert_eq!(
        moved,
        [(trigger("app.old", "audit"), trigger("app.new", "audit"))].into()
    );
    assert!(
        loaded
            .schema
            .modules
            .contains_key(&trigger("app.new", "audit"))
    );
    assert_eq!(deps.0[0].0, named("app.old"));
    assert_eq!(deps.0[1].1, [named("app.new")].into());
    // Each place a reference went, or could not go, is still told.
    assert_eq!(lines(&rule.clashed), ["app.old depends_on"]);
    assert!(
        lines(&rule.rewritten).contains(&"app.old depends_on".to_owned()),
        "{:?}",
        rule.rewritten
    );
}

#[test]
fn two_dependency_owners_that_would_meet_are_both_left() {
    let text = "\
table: app.t
columns:
  id: {type: int, nullable: false}
  new: {type: int}
depends_on:
  column::app.t.old: [table::app.a]
  column::app.t.new: [table::app.b]
";
    let mut loaded = load(&[("t.yml", text)]);
    let before = loaded.hints.annotations.declared.clone();
    let declared = loaded.schema.clone();
    let intents = [column("app.t", "old", "new")];
    let mut rule = Dangling::new(&declared, &intents);
    walk(&mut loaded, &mut rule);
    // A file holds one entry per owner, so owners that met could not be written.
    let name = table("app.t");
    let registry = pbps_model::object_ref::Registry::new(&loaded.schema);
    let spelled = pbps_load::SpelledDeps::new(&registry, &loaded.hints.annotations.declared);
    let written = &loaded.schema.tables[&name];
    let file = pbps_load::render_partitioned(&name, written, &[], &[], None, &spelled);
    let Ok(pbps_load::LoadedFile::Table(read)) =
        pbps_load::load_file_str(Path::new("t.yml"), &file)
    else {
        panic!("does not read back:\n{file}")
    };
    let owners =
        |deps: &pbps_model::object_ref::ObjectDeps| deps.0.iter().cloned().collect::<BTreeSet<_>>();
    assert_eq!(owners(&read.depends_on.deps), owners(&before));
    assert_eq!(loaded.hints.annotations.declared, before);
    assert_eq!(lines(&rule.clashed), ["app.t.old depends_on"]);
    assert!(rule.rewritten.is_empty(), "{:?}", rule.rewritten);

    // One mapping written in two lists meets all the same.
    let mut lists = [before.clone(), before.clone()];
    lists[0].0.retain(|(owner, _)| owner != &before.0[0].0);
    lists[1].0.retain(|(owner, _)| owner == &before.0[0].0);
    let split = lists.clone();
    let [a, b] = &mut lists;
    let mut rule = Dangling::new(&declared, &intents);
    name_slots::project_slots(&mut loaded.schema, &mut [a, b], true, &mut rule);
    assert_eq!(lists, split);
}

#[test]
fn a_function_of_the_old_name_does_not_hold_a_tables_reference() {
    let function = "\
function: app.parent(integer)
definition: |-
  RETURNS integer LANGUAGE sql AS 'select 1'
";
    let mut loaded = load(&[
        ("parent.yml", PARENT),
        ("child.yml", CHILD),
        ("f.yml", function),
    ]);
    move_table(&mut loaded, "app.parent", "app.master");
    carry(&mut loaded, &[renamed_table("app.parent", "app.master")]);
    let child = &loaded.schema.tables[&table("app.child")];
    let fk = child.foreign_keys.values().next().unwrap();
    assert_eq!(fk.references_table, table("app.master"));
}

#[test]
fn what_holds_an_old_name_depends_on_what_the_place_can_name() {
    let renamed = [renamed_table("app.parent", "app.master")];
    let watcher = "\
table: app.watcher
columns:
  id: {type: int, nullable: false}
depends_on:
  - table::app.parent
";
    // The table has moved; `also` is what has taken its old name, if a file does.
    let files = |also: Option<(&'static str, &'static str)>| {
        let mut texts = vec![
            ("parent.yml", PARENT),
            ("child.yml", CHILD),
            ("reader.yml", READER),
            ("trg.yml", TRIGGER),
            ("watcher.yml", watcher),
        ];
        texts.extend(also);
        let mut loaded = load(&texts);
        move_table(&mut loaded, "app.parent", "app.master");
        loaded
    };
    let view = (
        "v.yml",
        "view: app.parent\ndefinition: |-\n  select 1 as id\n",
    );
    let function = (
        "f.yml",
        "function: app.parent(integer)\ndefinition: |-\n  RETURNS integer LANGUAGE sql AS 'select 1'\n",
    );
    for (what, also, kept, rewritten) in [
        // A view can be what a trigger or an object grant means, and never
        // what a foreign key or `table::` does.
        (
            "view",
            Some(view),
            vec!["app.parent grants", "app.parent on"],
            vec![
                "app.parent depends_on",
                "app.parent foreign_keys.fk.references",
                "app.parent grants",
            ],
        ),
        // A function is neither; only an object grant is not told apart.
        (
            "function",
            Some(function),
            vec!["app.parent grants"],
            vec![
                "app.parent depends_on",
                "app.parent foreign_keys.fk.references",
                "app.parent grants",
                "app.parent on",
            ],
        ),
        // A table holds the name everywhere.
        (
            "table",
            None,
            vec![
                "app.parent depends_on",
                "app.parent foreign_keys.fk.references",
                "app.parent grants",
                "app.parent on",
            ],
            vec![],
        ),
    ] {
        let mut loaded = files(also);
        if what == "table" {
            let again = loaded.schema.tables[&table("app.master")].clone();
            loaded.schema.tables.insert(table("app.parent"), again);
        }
        let (did, left) = carry(&mut loaded, &renamed);
        assert_eq!(left, kept, "{what}");
        // `grants` is also the serial column's sequence, which only a table
        // holds: `rewritten` names it where the object grant is kept.
        assert_eq!(did, rewritten, "{what}");
    }
}

#[test]
fn of_two_new_names_for_one_name_the_later_intent_wins_in_any_order_given() {
    use pbps_model::object_ref::{ObjectDeps, ObjectRef};
    // Which one that is: the later in `Intent`'s order, here the destination
    // that sorts last. Whether the two may both be given is not asked here.
    let reference = |text: &str| -> ObjectRef { text.parse().unwrap() };
    for (earlier, later, old, new) in [
        (
            renamed_table("app.old", "app.a"),
            renamed_table("app.old", "app.b"),
            "table::app.old",
            "table::app.b",
        ),
        (
            column("app.t", "old", "a"),
            column("app.t", "old", "b"),
            "column::app.t.old",
            "column::app.t.b",
        ),
        (role("old", "a"), role("old", "b"), "role::old", "role::b"),
    ] {
        assert!(earlier < later);
        for given in [
            [earlier.clone(), later.clone(), earlier.clone()],
            [later.clone(), earlier.clone(), later.clone()],
        ] {
            let declared = Schema::default();
            let mut rule = Dangling::new(&declared, &given);
            let owner = reference("table::app.u");
            let mut deps = ObjectDeps(vec![(owner, [reference(old)].into())]);
            let mut nothing = Schema::default();
            name_slots::project_slots(&mut nothing, &mut [&mut deps], true, &mut rule);
            assert_eq!(deps.0[0].1, [reference(new)].into(), "{given:?}");
        }
    }
}

/// The boundary of the walk's duty: a result `validate` refuses is written as
/// asked, and `validate` is what says so.
#[test]
fn a_rename_whose_result_validation_refuses_is_rewritten_and_not_listed_as_a_clash() {
    use pbps_model::ColumnRef;
    use pbps_model::object_ref::{ObjectDeps, ObjectRef, Problem, Registry, Selector};
    use pbps_model::operation::PartKey;
    let text = "\
table: app.new
columns:
  id: {type: int, nullable: false}
computed:
  c: {expression: 'id + 1'}
";
    // One computed column's expression, as its part and as its facet.
    let part = |on: &str| ObjectRef {
        root: Root::Table(table(on)),
        part: Selector::Part(PartKey::Computed("c".into())),
    };
    let facet = |on: &str| ObjectRef {
        root: Root::Column(ColumnRef::new(table(on), "c")),
        part: Selector::Generation,
    };
    let mut loaded = load(&[("t.yml", text)]);
    let target = ObjectRef::whole(Root::Table(table("app.new")));
    let mut deps = ObjectDeps(
        [part("app.old"), facet("app.old")]
            .map(|owner| (owner, [target.clone()].into()))
            .into(),
    );
    let declared = loaded.schema.clone();
    let intents = [renamed_table("app.old", "app.new")];
    let mut rule = Dangling::new(&declared, &intents);
    name_slots::project_slots(&mut loaded.schema, &mut [&mut deps], true, &mut rule);
    let owners: Vec<&ObjectRef> = deps.0.iter().map(|(owner, _)| owner).collect();
    assert_eq!(owners, [&part("app.new"), &facet("app.new")]);
    assert!(rule.clashed.is_empty(), "{:?}", rule.clashed);
    let problems = Registry::new(&loaded.schema).validate(&deps, None);
    assert!(
        problems
            .iter()
            .any(|p| matches!(p, Problem::DuplicateOwner(_))),
        "{problems:?}"
    );
}

#[test]
fn sql_text_and_constraint_names_are_byte_for_byte_the_same() {
    let mut loaded = project();
    rename_key(&mut loaded, "app.parent", "code", "label");
    let before = loaded.schema.tables[&table("app.parent")].clone();
    carry(&mut loaded, &[column("app.parent", "code", "label")]);
    let after = &loaded.schema.tables[&table("app.parent")];
    assert_eq!(after.checks, before.checks);
    assert_eq!(
        after.indexes.keys().collect::<Vec<_>>(),
        before.indexes.keys().collect::<Vec<_>>()
    );
    assert_eq!(
        after.unique.keys().collect::<Vec<_>>(),
        before.unique.keys().collect::<Vec<_>>()
    );
}

#[test]
fn every_record_names_the_declaration_it_was_found_in() {
    let mut loaded = load(&[
        ("parent.yml", PARENT),
        ("child.yml", CHILD),
        ("reader.yml", READER),
        ("trg.yml", TRIGGER),
    ]);
    move_table(&mut loaded, "app.parent", "app.master");
    let declared = loaded.schema.clone();
    let intents = [renamed_table("app.parent", "app.master")];
    let mut rule = Dangling::new(&declared, &intents);
    let reference = |text: &str| text.parse::<ObjectRef>().unwrap();
    // An owner that is renamed, in the second list.
    let mut second = ObjectDeps(vec![(
        reference("table::app.parent"),
        [reference("table::app.child")].into(),
    )]);
    name_slots::project_slots(
        &mut loaded.schema,
        &mut [&mut loaded.hints.annotations.declared, &mut second],
        true,
        &mut rule,
    );
    let found: BTreeSet<(Holder, &str)> = rule
        .rewritten
        .iter()
        .map(|(holder, _, slot)| (holder.clone(), slot.as_str()))
        .collect();
    let trigger: ModuleId = "app.parent.trg".parse().unwrap();
    for expected in [
        (
            Holder::Table(table("app.child")),
            "foreign_keys.fk.references",
        ),
        (Holder::Role("reader".into()), "grants"),
        // The identity it was walked under, which is the one the file has.
        (Holder::Module(trigger), "on"),
        (Holder::Dependencies(0), "depends_on"),
        (Holder::Dependencies(1), "depends_on"),
    ] {
        assert!(found.contains(&expected), "{expected:?} in {found:?}");
    }
}

#[test]
fn a_left_entry_names_its_declaration_too() {
    let both = "role: auditor\ngrants:\n  app.master: [update]\n  app.parent: [select]\n";
    let mut loaded = load(&[("parent.yml", PARENT), ("auditor.yml", both)]);
    move_table(&mut loaded, "app.parent", "app.master");
    let declared = loaded.schema.clone();
    let intents = [renamed_table("app.parent", "app.master")];
    let mut rule = Dangling::new(&declared, &intents);
    walk(&mut loaded, &mut rule);
    let left: Vec<&Holder> = rule.clashed.iter().map(|(holder, ..)| holder).collect();
    assert_eq!(left, [&Holder::Role("auditor".into())]);
}

#[test]
fn a_trigger_on_a_view_that_holds_the_old_name_is_not_said_to_have_moved() {
    let view = "view: app.old\ndefinition: |-\n  SELECT 1 AS one\n";
    let intents = [renamed_table("app.old", "app.new")];
    let on = table("app.old");

    let with_view = load(&[("new.yml", NEW), ("view.yml", view), ("a.yml", AUDIT_OLD)]);
    let declared = with_view.schema.clone();
    let rule = Dangling::new(&declared, &intents);
    assert_eq!(rule.moved_trigger_table(&on), None);

    // Negative: with nothing declared under the old name the trigger is behind.
    let without = load(&[("new.yml", NEW), ("a.yml", AUDIT_OLD)]);
    let declared = without.schema.clone();
    let rule = Dangling::new(&declared, &intents);
    assert_eq!(rule.moved_trigger_table(&on), Some(&table("app.new")));
    // And a table that is not renamed is not moved either.
    assert_eq!(rule.moved_trigger_table(&table("app.other")), None);
}
