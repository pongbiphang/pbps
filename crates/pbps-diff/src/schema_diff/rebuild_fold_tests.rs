//! The pass on its own, over an engine that rebuilds a table to retype a column.
//! What SQLite's rebuild then writes is pinned in `pbps-sqlite`.

use super::*;
use pbps_dialect::MinimalDialect;
use pbps_model::{CheckConstraint, IndexColumn, IndexKey, RebuildFacts, StoredLayout, UidKind};

/// Rebuilds for a retype. A rebuild performs every column, constraint and index
/// change but a rename.
struct Rebuilds;

impl Dialect for Rebuilds {
    fn name(&self) -> &'static str {
        "rebuilds"
    }

    fn intermediate_tables(
        &self,
        _: &Change,
        _: pbps_model::Strategy,
    ) -> Result<Vec<TableName>, pbps_dialect::DialectError> {
        Ok(Vec::new())
    }

    fn needs_table_rebuild(&self, change: &Change) -> bool {
        matches!(change, Change::Column(ColumnChange::AlterColumnType { .. }))
    }

    fn names_the_rowid(&self, column: &ColumnName) -> bool {
        column.raw() == "rowid"
    }

    fn rebuild_performs(&self, change: &Change) -> bool {
        !matches!(change, Change::Column(ColumnChange::RenameColumn { .. }))
            && matches!(
                change,
                Change::Column(_) | Change::Constraint(_) | Change::Index(_)
            )
    }

    fn rebuild_heads(&self, planned: &[PlannedChange]) -> Vec<Option<usize>> {
        let mut current: Option<(usize, &TableName)> = None;
        planned
            .iter()
            .enumerate()
            .map(|(at, p)| {
                if let Some((_, name)) = head(&p.change) {
                    current = Some((at, name));
                    return None;
                }
                current = current.filter(|(_, n)| {
                    self.rebuild_performs(&p.change) && p.change.table() == Some(*n)
                });
                current.map(|(head, _)| head)
            })
            .collect()
    }

    pbps_dialect::answers_of!(
        MinimalDialect =>
        normalize_type, type_change_risk, fold_ident, quote_ident, lexicon, validate_table,
        transaction_framing, probe_framing, implied_grants, retype_dependents,
        enum_rebuild_dependents, recollate_dependents, nullability_dependents,
        foreign_key_types_compatible, holds_descriptions, records_conversions,
        type_change_needs_using, collation_change_risk, generated_table_parts, creation_inline,
        scratch_text_edges_are_guesses, generation_column_names, generation_table_name_only,
        validate_module, trigger_table_is_in_text, shares_namespace_with_tables,
        trigger_names_are_database_wide, overloads, relations_have_row_types,
        indexes_share_namespace_with_tables, constraints_share_namespace_with_tables,
        keys_claim_index_name, generated_constraint_names, implicit_relation_names,
        unnamed_primary_key_name, identity_sequence_name, companion_type_names,
        clones_to_partitions, implicit_relation_fallbacks, bare_name_rank, rebound_modules,
        schema_bound_teardown, stale_names, ungates_a_restated_trigger, manages_roles,
        changes_numbering, refuses_dropping_last_column, rebuilds_modules, alters_modules_in_place,
        rebuilds_tables, table_rebuild_refusals, has_extensions, manages_row_security,
        puts_checks_back_unvalidated, has_cross_database_dependencies, names_relations_in_literals,
        filter_binds_expression, engine_effects, expression_reads, symbolic_effects,
        symbolic_facts, creates_public_executable_routines, validate_role, validate_partition,
        intermediate_types, preflight, partition_meetings, batch_separator, session_pins,
        reads_back_at_default, declaration_notes, deprecated_types,
    );
}

fn name(table: &str) -> TableName {
    TableName::new("app", table)
}

fn column(ty: &str) -> Column {
    Column::new(ty.parse().unwrap())
}

/// A column as its name, its type, and the key its identity follows, so that a
/// renamed column keeps it.
type Declared<'a> = &'a [(&'a str, &'a str, &'a str)];

/// A schema and its identities.
fn side(tables: &[(&str, Declared<'_>)]) -> (Schema, IdsFile) {
    let mut schema = Schema::default();
    let mut ids = IdsFile::default();
    for (table, columns) in tables {
        let mut declared = Table::default();
        ids.tables
            .insert(Uid::derived(UidKind::Table, table, 0), name(table));
        for (column_name, ty, identity) in *columns {
            declared
                .columns
                .insert(column_name.to_owned().into(), column(ty));
            ids.columns.insert(
                Uid::derived(UidKind::Column, &format!("{table}.{identity}"), 0),
                name(table).column(column_name.to_owned()),
            );
        }
        schema.tables.insert(name(table), declared);
    }
    (schema, ids)
}

fn facts(tables: &[(&str, u64)]) -> Hints {
    let mut hints = Hints::default();
    for (table, age) in tables {
        hints.rebuilds.insert(
            Uid::derived(UidKind::Table, table, 0),
            RebuildFacts {
                layout: StoredLayout::default(),
                statistics: false,
                age: *age,
            },
        );
    }
    hints
}

fn plan(base: &(Schema, IdsFile), declared: &(Schema, IdsFile), hints: &Hints) -> Diffed {
    crate::diff_partial(
        Side {
            schema: &base.0,
            ids: &base.1,
        },
        Side {
            schema: &declared.0,
            ids: &declared.1,
        },
        &Rebuilds,
        hints,
    )
}

/// Each step as `<kind> <table>`.
fn steps(diffed: &Diffed) -> Vec<String> {
    assert_eq!(diffed.errors, []);
    diffed
        .changes
        .changes
        .iter()
        .map(|p| {
            let table = p.change.table().expect("a table's change");
            format!("{} {}", change_in_words(&p.change), table.name)
        })
        .collect()
}

#[test]
fn a_table_that_needs_a_rebuild_gets_one_with_its_changes_behind_it() {
    let mut base = side(&[("t", &[("a", "int", "a"), ("b", "int", "b")])]);
    let held = base.0.tables.get_mut(&name("t")).unwrap();
    held.checks.insert(
        "old".into(),
        CheckConstraint {
            expression: "b > 0".into(),
        },
    );
    let mut declared = side(&[(
        "t",
        &[("a", "bigint", "a"), ("b", "int", "b"), ("c", "int", "c")],
    )]);
    let t = declared.0.tables.get_mut(&name("t")).unwrap();
    t.checks.insert(
        "ck".into(),
        CheckConstraint {
            expression: "c > 0".into(),
        },
    );
    t.indexes.insert(
        "i".into(),
        pbps_model::Index {
            columns: vec![IndexColumn {
                key: IndexKey::Column("c".into()),
                descending: false,
                opclass: None,
                collation: None,
                opclass_parameters: Default::default(),
            }],
            include: Vec::new(),
            unique: false,
            filter: None,
            method: Default::default(),
            storage_parameters: Default::default(),
            filegroup: None,
        },
    );
    let planned = steps(&plan(&base, &declared, &facts(&[("t", 1)])));
    assert_eq!(planned[0], "rebuild table t", "{planned:?}");
    // A drop, which the sort runs before the rebuild, comes behind it; then the
    // add of a column before the retype, and both before what names the new
    // column: the order the sort gave the parts is the order they replay in.
    assert_eq!(
        planned[1..],
        [
            "drop check t",
            "add column t",
            "alter column type t",
            "add check t",
            "add index t"
        ],
        "{planned:?}"
    );
}

/// No facts, as an offline plan has none: the changes stand as they were found,
/// for the engine to refuse by name. A change that needs no rebuild asks for
/// none, facts or not.
#[test]
fn a_rebuild_is_planned_only_with_facts_and_only_where_a_change_needs_one() {
    let base = side(&[("t", &[("a", "int", "a")])]);
    let retyped = side(&[("t", &[("a", "bigint", "a")])]);
    assert_eq!(
        steps(&plan(&base, &retyped, &Hints::default())),
        ["alter column type t"]
    );
    let widened = side(&[("t", &[("a", "int", "a"), ("c", "int", "c")])]);
    assert_eq!(
        steps(&plan(&base, &widened, &facts(&[("t", 1)]))),
        ["add column t"]
    );
    // A table this plan creates has nothing to rebuild.
    let created = side(&[("t", &[("a", "int", "a")]), ("u", &[("a", "int", "a")])]);
    assert_eq!(
        steps(&plan(&base, &created, &facts(&[("t", 1), ("u", 2)]))),
        ["create table u"]
    );
}

#[test]
fn rebuilds_run_oldest_table_first_whatever_their_names() {
    let columns: Declared<'_> = &[("a", "int", "a")];
    let retyped: Declared<'_> = &[("a", "bigint", "a")];
    let base = side(&[("x", columns), ("y", columns)]);
    let declared = side(&[("x", retyped), ("y", retyped)]);
    assert_eq!(
        steps(&plan(&base, &declared, &facts(&[("x", 9), ("y", 3)]))),
        [
            "rebuild table y",
            "alter column type y",
            "rebuild table x",
            "alter column type x"
        ]
    );
    assert_eq!(
        steps(&plan(&base, &declared, &facts(&[("x", 3), ("y", 9)])))[0],
        "rebuild table x"
    );
}

/// The rebuild carries the table as the column renames leave it, and they stay
/// in place before it: its `before` names what the copy will find.
#[test]
fn a_renamed_column_stays_in_place_before_the_rebuild() {
    let base = side(&[("t", &[("a", "int", "a"), ("b", "int", "b")])]);
    let declared = side(&[("t", &[("a", "bigint", "a"), ("z", "int", "b")])]);
    let diffed = plan(&base, &declared, &facts(&[("t", 1)]));
    assert_eq!(
        steps(&diffed),
        ["rename column t", "rebuild table t", "alter column type t"]
    );
    let Change::Table(TableChange::RebuildTable { before, after, .. }) =
        &diffed.changes.changes[1].change
    else {
        panic!("no rebuild");
    };
    let names = |t: &Table| {
        t.columns
            .keys()
            .map(|c| c.shown().to_string())
            .collect::<Vec<_>>()
    };
    assert_eq!(names(before), ["a", "z"]);
    assert_eq!(names(after), ["a", "z"]);
}

/// Each head says whether its own table has a renamed column, which its
/// emitter takes from there and does not search for.
#[test]
fn a_rebuild_says_whether_its_table_has_a_renamed_column() {
    let columns: Declared<'_> = &[("a", "int", "a"), ("b", "int", "b")];
    let retyped: Declared<'_> = &[("a", "bigint", "a"), ("b", "int", "b")];
    let renamed: Declared<'_> = &[("a", "bigint", "a"), ("z", "int", "b")];
    let base = side(&[("x", columns), ("y", columns)]);
    let declared = side(&[("x", renamed), ("y", retyped)]);
    let said: Vec<(String, bool)> = plan(&base, &declared, &facts(&[("x", 9), ("y", 3)]))
        .changes
        .changes
        .iter()
        .filter_map(|planned| {
            if let Change::Table(TableChange::RebuildTable { name, renamed, .. }) = &planned.change
            {
                Some((name.name.clone(), *renamed))
            } else {
                None
            }
        })
        .collect();
    assert_eq!(said, [("y".to_owned(), false), ("x".to_owned(), true)]);
}

/// A rename onto the name of a column the same plan drops would run before the
/// drop, which is inside the rebuild.
#[test]
fn a_rename_onto_a_column_the_rebuild_drops_is_refused() {
    let base = side(&[(
        "t",
        &[("a", "int", "a"), ("b", "int", "b"), ("c", "int", "c")],
    )]);
    let declared = side(&[("t", &[("a", "bigint", "a"), ("c", "int", "b")])]);
    let diffed = plan(&base, &declared, &facts(&[("t", 1)]));
    assert_eq!(
        diffed.errors,
        [DiffError::RebuildAfterRename {
            table: name("t"),
            column: "c".into()
        }]
    );
}

#[test]
fn a_change_the_order_set_apart_from_its_rebuild_is_refused() {
    let base = side(&[("t", &[("a", "int", "a")])]);
    let declared = side(&[("t", &[("a", "bigint", "a")])]);
    let hints = facts(&[("t", 1)]);
    let mut planned = plan(&base, &declared, &hints).changes.changes;
    let mut errs = Vec::new();
    check_blocks(&planned, &Rebuilds, &mut errs);
    assert_eq!(errs, []);
    planned.swap(0, 1);
    check_blocks(&planned, &Rebuilds, &mut errs);
    assert_eq!(
        errs,
        [DiffError::RebuildSplit {
            table: name("t"),
            change: "alter column type".into()
        }]
    );
}

/// Placing the rebuilds reads the plan's names, which also show two tables
/// swapping theirs. That is no rebuild's business and is refused as the swap it
/// is, once.
#[test]
fn a_table_name_swap_beside_a_rebuild_is_not_called_a_rebuild_order() {
    let base = side(&[
        ("a", &[("x", "int", "x")]),
        ("b", &[("y", "int", "y")]),
        ("u", &[("v", "int", "v")]),
    ]);
    let mut declared = side(&[
        ("a", &[("y", "int", "y")]),
        ("b", &[("x", "int", "x")]),
        ("u", &[("v", "bigint", "v")]),
    ]);
    // The identities are the base's, under the other table's name.
    declared.1 = base.1.clone();
    for held in declared.1.tables.values_mut() {
        *held = swapped(held);
    }
    for held in declared.1.columns.values_mut() {
        held.table = swapped(&held.table);
    }
    let diffed = plan(&base, &declared, &facts(&[("u", 1)]));
    assert!(
        matches!(diffed.errors[..], [DiffError::TableRenameCycle { .. }]),
        "{:?}",
        diffed.errors
    );
}

fn swapped(table: &TableName) -> TableName {
    match table.name.as_str() {
        "a" => name("b"),
        "b" => name("a"),
        _ => table.clone(),
    }
}

/// The rebuilds are placed once the renames are in their order: a chain of table
/// renames beside a rebuild is no name the rebuild waits for.
#[test]
fn a_table_rename_chain_beside_a_rebuild_is_planned() {
    let base = side(&[
        ("a", &[("x", "int", "x")]),
        ("b", &[("y", "int", "y")]),
        ("u", &[("v", "int", "v")]),
    ]);
    let mut declared = side(&[
        ("b", &[("x", "int", "x")]),
        ("c", &[("y", "int", "y")]),
        ("u", &[("v", "bigint", "v")]),
    ]);
    // The identities are the base's, each table under its next name.
    let next = |table: &TableName| match table.name.as_str() {
        "a" => name("b"),
        "b" => name("c"),
        _ => table.clone(),
    };
    declared.1 = base.1.clone();
    for held in declared.1.tables.values_mut() {
        *held = next(held);
    }
    for held in declared.1.columns.values_mut() {
        held.table = next(&held.table);
    }
    let diffed = plan(&base, &declared, &facts(&[("u", 1)]));
    assert_eq!(
        steps(&diffed),
        [
            "rename table b",
            "rename table a",
            "rebuild table u",
            "alter column type u"
        ]
    );
}

/// What a rebuild writes again from text is kept only where no column of the
/// table takes a new name or a name of the rowid, and the text is not read to
/// decide it (DEC-2950.40). Negative: an index over columns alone, the same plan
/// with neither, and texts the plan replaces.
#[test]
fn a_rebuild_beside_a_rename_or_a_rowid_name_refuses_every_kept_text() {
    // `b` is the column renamed; no text here names it.
    let side_of = |column_name: &str, a: &str, text: &str| {
        let mut side = side(&[("t", &[("a", a, "a"), (column_name, "int", "b")])]);
        let t = side.0.tables.get_mut(&name("t")).unwrap();
        t.checks.insert(
            "ck".into(),
            CheckConstraint {
                expression: text.into(),
            },
        );
        for (index, filter) in [("plain", None), ("partial", Some(text.to_owned()))] {
            t.indexes.insert(
                index.into(),
                pbps_model::Index {
                    columns: vec![IndexColumn {
                        key: IndexKey::Column(column_name.into()),
                        descending: false,
                        opclass: None,
                        collation: None,
                        opclass_parameters: Default::default(),
                    }],
                    include: Vec::new(),
                    unique: false,
                    filter,
                    method: Default::default(),
                    storage_parameters: Default::default(),
                    filegroup: None,
                },
            );
        }
        side
    };
    let base = side_of("b", "int", "a > 0");
    let refused = |declared: &(Schema, IdsFile)| -> Vec<String> {
        plan(&base, declared, &facts(&[("t", 1)]))
            .errors
            .iter()
            .map(|error| {
                if let DiffError::CheckRefused { name, .. } = error {
                    format!("check {}", name.shown())
                } else if let DiffError::IndexRefused { name, .. } = error {
                    format!("index {}", name.shown())
                } else {
                    panic!("{error:?}")
                }
            })
            .collect()
    };
    assert_eq!(
        refused(&side_of("z", "bigint", "a > 0")),
        ["check ck", "index partial"]
    );
    assert!(refused(&side_of("b", "bigint", "a > 0")).is_empty());
    assert!(refused(&side_of("z", "bigint", "a > 1")).is_empty());

    // A column added under a name of the rowid is the same question. Negative:
    // one under another name is not.
    let added = |column_name: &str| {
        let mut declared = side_of("b", "bigint", "a > 0");
        let t = declared.0.tables.get_mut(&name("t")).unwrap();
        t.columns.insert(column_name.into(), column("int"));
        declared.1.columns.insert(
            Uid::derived(UidKind::Column, "t.added", 0),
            name("t").column(column_name),
        );
        declared
    };
    assert_eq!(refused(&added("rowid")), ["check ck", "index partial"]);
    assert!(refused(&added("c")).is_empty());
    // An offline plan, which has no facts of the database, refuses alike.
    for declared in [added("rowid"), side_of("z", "bigint", "a > 0")] {
        let offline = plan(&base, &declared, &Hints::default());
        assert_eq!(offline.errors.len(), 2, "{:?}", offline.errors);
    }
}
