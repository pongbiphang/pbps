//! The pass on its own, over an engine that rebuilds a table to retype a column.
//! What SQLite's rebuild then writes is pinned in `pbps-sqlite`.

use super::*;
use pbps_dialect::MinimalDialect;
use pbps_model::{
    CheckConstraint, ConstraintChange, IndexColumn, IndexKey, RebuildFacts, StoredLayout, UidKind,
    ValueSource,
};

/// Rebuilds for what SQLite does, as far as these tables go: a retype, a new
/// default, a key or unique constraint, a check this tool named, and a column no
/// statement adds or drops. A rebuild performs every column, constraint and index
/// change but a rename.
struct Rebuilds;

thread_local! {
    /// How often this thread has asked [`Rebuilds`] to write a retype into a
    /// stored text.
    static WRITTEN: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// The kinds of kept text this thread has asked [`Rebuilds`] about.
    static ASKED: std::cell::RefCell<Vec<pbps_dialect::KeptText>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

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

    fn rebuild_writes_added_column(
        &self,
        change: &Change,
        _after: Option<&pbps_model::Table>,
    ) -> Option<pbps_dialect::AddedByRebuild> {
        (matches!(change, Change::Column(ColumnChange::AddColumn { name, .. }) if name.raw() != "rowid")
            && self.needs_table_rebuild(change))
        .then_some(pbps_dialect::AddedByRebuild::Default)
    }

    /// The stand-in's own words for the two changes no rebuild writes, so that a
    /// test sees the differ say the dialect's sentence and none of its own.
    fn no_rebuild_reason(&self, change: &Change) -> Option<String> {
        if let Change::Column(ColumnChange::AddColumn { name, .. }) = change {
            return (name.raw() == "rowid")
                .then(|| "the dialect refuses to add `rowid`".to_owned());
        }
        if let Change::Column(ColumnChange::DropColumn { column, .. }) = change {
            return (column.name.raw() == "rowid")
                .then(|| "the dialect refuses to drop `rowid`".to_owned());
        }
        None
    }

    fn needs_table_rebuild(&self, change: &Change) -> bool {
        if let Change::Column(ColumnChange::AddColumn { name, column, .. }) = change {
            return name.raw() == "rowid"
                || matches!(&column.value_source, ValueSource::Default(text) if text == "now()")
                || (!column.nullable && column.value_source == ValueSource::None);
        }
        if let Change::Column(ColumnChange::DropColumn { column, .. }) = change {
            return column.name.raw() == "rowid";
        }
        if let Change::Constraint(ConstraintChange::DropCheck { name, .. }) = change {
            return name.raw().starts_with("unnamed_");
        }
        matches!(
            change,
            Change::Column(
                ColumnChange::AlterColumnType { .. } | ColumnChange::AlterColumnDefault { .. }
            ) | Change::Constraint(
                ConstraintChange::SetPrimaryKey { .. }
                    | ConstraintChange::AddUnique { .. }
                    | ConstraintChange::DropUnique { .. }
                    | ConstraintChange::AddForeignKey { .. }
            )
        )
    }

    /// Writes every retype but one to `text` into the stored text, which these
    /// tests spell as the list of what was written into it.
    fn retype_stored(&self, stored: &str, retypes: &[pbps_model::StoredRetype]) -> Option<String> {
        WRITTEN.set(WRITTEN.get() + 1);
        // Joined, not formatted: this stands for a stored text, not a message.
        retypes.iter().try_fold(stored.to_owned(), |text, retype| {
            let change = [&retype.from.base, "->", &retype.to.base].concat();
            (retype.to.base != "text")
                .then(|| [&text, ";", retype.column.raw(), " ", &change].concat())
        })
    }

    /// As SQLite reads a name: with case ignored.
    fn fold_ident<'a>(&self, ident: &'a str) -> std::borrow::Cow<'a, str> {
        std::borrow::Cow::Owned(ident.to_ascii_lowercase())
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

    /// A stand-in for an engine that reads a double-quoted word as a column where
    /// the table has one and as a string where it has not (SQLite does): what the
    /// differ asks, and of which texts, is pinned here, and what the engine binds
    /// is pinned in `pbps-sqlite`. Any other spelling of a word binds nothing.
    fn rebound_by_moved_names(
        &self,
        kind: pbps_dialect::KeptText,
        text: &str,
        before: &[&str],
        after: &[&str],
        moved: &[&str],
    ) -> Option<pbps_dialect::Rebound> {
        use pbps_dialect::Binds;
        ASKED.with(|asked| asked.borrow_mut().push(kind));
        let binds = |columns: &[&str], word: &str| {
            if columns.iter().any(|name| name.eq_ignore_ascii_case(word)) {
                Binds::Column
            } else {
                Binds::NotColumn
            }
        };
        moved
            .iter()
            .filter(|word| {
                text.to_ascii_lowercase()
                    .contains(&format!("\"{}\"", word.to_ascii_lowercase()))
            })
            .find_map(|word| {
                let (was, now) = (binds(before, word), binds(after, word));
                (was == Binds::Column || now == Binds::Column).then(|| pbps_dialect::Rebound {
                    word: (*word).to_owned(),
                    before: was,
                    after: now,
                })
            })
    }

    pbps_dialect::answers_of!(
        MinimalDialect =>
        normalize_type, type_change_risk, quote_ident, lexicon, validate_table,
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
        changes_numbering, refuses_dropping_last_column, module_edit, alters_modules_in_place,
        rebuilds_tables, binds_foreign_keys_to_an_index, has_extensions, manages_row_security,
        puts_checks_back_unvalidated, has_cross_database_dependencies, names_relations_in_literals,
        filter_binds_expression, engine_effects, expression_reads, symbolic_effects,
        symbolic_facts, creates_public_executable_routines, validate_role, validate_partition,
        intermediate_types, preflight, partition_meetings, batch_separator, session_pins,
        reads_back_at_default, declaration_notes, deprecated_types,
        partition_copy_retry, partition_copy_names, unnamed_default_class, declares_a_constraint,
        replaces_proven_modules, rowid_column, resolved_by_name, compares_names_exactly,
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
                text: None,
                layout: StoredLayout::default(),
                statistics: false,
                age: *age,
                restated: Vec::new(),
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
    base.0
        .tables
        .get_mut(&name("t"))
        .unwrap()
        .columns
        .insert("c".into(), column("int"));
    base.1.columns.insert(
        Uid::derived(UidKind::Column, "t.c", 0),
        name("t").column("c"),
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
    // A drop, which the sort runs before the rebuild, comes behind it, and the
    // adds after the retype: the order the sort gave the parts is the order they
    // replay in.
    assert_eq!(
        planned[1..],
        [
            "drop check t",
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

/// The columns of `t` as each row below starts from: `a`, and `b`, which a
/// unique constraint may hold.
const AB: Declared<'static> = &[("a", "int", "a"), ("b", "int", "b")];
const RETYPED: Declared<'static> = &[("a", "bigint", "a"), ("b", "int", "b")];

fn edited(columns: Declared<'_>, edit: impl FnOnce(&mut Table)) -> (Schema, IdsFile) {
    let mut side = side(&[("t", columns)]);
    edit(side.0.tables.get_mut(&name("t")).unwrap());
    side
}

fn unique_index(table: &mut Table) {
    table.indexes.insert(
        "i".into(),
        pbps_model::Index {
            columns: vec![IndexColumn {
                key: IndexKey::Column("a".into()),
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
}

fn unique(table: &mut Table, column: &str) {
    table.unique.insert(
        "uq".into(),
        pbps_model::UniqueConstraint {
            columns: vec![column.into()],
            storage_parameters: Default::default(),
            filegroup: None,
        },
    );
}

/// Why `declared` is refused over `base`, with facts of the database and
/// without them.
fn refused(base: &(Schema, IdsFile), declared: &(Schema, IdsFile), table: &str) -> String {
    let said = |hints: &Hints| -> String {
        let side = |of: &'_ (Schema, IdsFile)| (of.0.clone(), of.1.clone());
        let (base, declared) = (side(base), side(declared));
        let Err(errors) = crate::diff(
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
        ) else {
            panic!("planned");
        };
        match &errors[..] {
            [DiffError::RebuildBesideColumns { table: of, why }] if *of == name(table) => {
                why.clone()
            }
            other => panic!("{other:?}"),
        }
    };
    let connected = said(&facts(&[("t", 1)]));
    assert_eq!(said(&Hints::default()), connected, "an offline plan");
    connected
}

/// A rebuild is planned only where the table keeps every column under its
/// name, and each other plan is refused by what it would do and what
/// needs the rebuild, with no route named (DEC-2950.42). A column added as
/// `ADD COLUMN` takes it is no such change (DEC-3544.1); one only a rebuild
/// could add is.
#[test]
fn a_change_of_name_or_column_beside_a_rebuild_is_refused_by_name() {
    let plain = edited(AB, |_| {});
    let held = edited(AB, |t| unique(t, "b"));
    // The refusal is the dialect's own sentence, whole and alone.
    let c = |edit: fn(&mut Column)| {
        let mut declared = side(&[(
            "t",
            &[("a", "int", "a"), ("b", "int", "b"), ("c", "int", "c")],
        )]);
        let columns = &mut declared.0.tables.get_mut(&name("t")).unwrap().columns;
        edit(columns.get_mut(&ColumnName::from("c")).unwrap());
        declared
    };

    let added = side(&[(
        "t",
        &[("a", "bigint", "a"), ("b", "int", "b"), ("c", "int", "c")],
    )]);
    // A column `DROP COLUMN` takes stands beside the rebuild (DEC-3544.2).
    let dropping = side(&[("t", &[("a", "bigint", "a"), ("c", "int", "c")])]);
    fn beside(base: &(Schema, IdsFile), declared: &(Schema, IdsFile)) -> Vec<String> {
        let planned = steps(&plan(base, declared, &facts(&[("t", 1)])));
        assert_eq!(planned[0], "rebuild table t", "{planned:?}");
        assert!(planned.contains(&"drop column t".to_owned()), "{planned:?}");
        planned
    }
    beside(&plain, &dropping);
    // A renamed column is no such change either: the engine's own rename runs
    // ahead of the rebuild, which writes the table under the names the plan
    // leaves (DEC-3544.9).
    let renaming = side(&[(
        "t",
        &[("a", "bigint", "a"), ("z", "int", "b"), ("c", "int", "c")],
    )]);
    assert_eq!(
        steps(&plan(&plain, &renaming, &facts(&[("t", 1)]))),
        [
            "rename column t",
            "rebuild table t",
            "add column t",
            "alter column type t"
        ]
    );
    let dropped = side(&[("t", &[("a", "bigint", "a")])]);
    beside(&plain, &dropped);
    let renamed = side(&[("t", &[("a", "bigint", "a"), ("z", "int", "b")])]);
    let planned = steps(&plan(&plain, &renamed, &facts(&[("t", 1)])));
    assert_eq!(planned[0], "rename column t", "{planned:?}");
    assert!(
        planned.contains(&"rebuild table t".to_owned()),
        "{planned:?}"
    );
    let mut moved = side(&[("u", RETYPED)]);
    let t = Uid::derived(UidKind::Table, "t", 0);
    moved.1.tables.retain(|_, _| false);
    moved.1.tables.insert(t, name("u"));
    moved.1.columns = plain.1.columns.clone();
    for column in moved.1.columns.values_mut() {
        column.table = name("u");
    }
    // A table renamed beside the rebuild is no such change: the engine's own
    // rename runs first and the rebuild writes the table under its new name
    // (DEC-3544.4).
    assert_eq!(
        steps(&plan(&plain, &moved, &facts(&[("t", 1)]))),
        ["rename table t", "rebuild table u", "alter column type u"]
    );

    // A key's column with its constraint.
    let without = side(&[("t", &[("a", "int", "a")])]);
    let planned = beside(&held, &without);
    assert!(planned.contains(&"drop unique t".to_owned()), "{planned:?}");
    // A named check holds the dropped column, and its drop asks no rebuild.
    let check = |name: &str| {
        let name: pbps_model::ObjectLocalName = name.into();
        edited(AB, |t| {
            t.checks.insert(
                name,
                CheckConstraint {
                    expression: "b > 0".into(),
                },
            );
        })
    };
    let retyped = side(&[("t", &[("a", "bigint", "a")])]);
    beside(&check("ck"), &retyped);
    // One whose drop only a rebuild makes.
    beside(&check("unnamed_ck"), &without);
    // A default no `ADD COLUMN` takes is the rebuild's to write too, alone or
    // beside a retype, whether the column may hold NULL or not (DEC-3544.6).
    for declared in [
        c(|c| c.value_source = ValueSource::Default("now()".into())),
        c(|c| {
            c.value_source = ValueSource::Default("now()".into());
            c.nullable = false;
        }),
    ] {
        let planned = steps(&plan(&plain, &declared, &facts(&[("t", 1)])));
        assert_eq!(planned[0], "rebuild table t", "{planned:?}");
        assert!(planned.contains(&"add column t".to_owned()), "{planned:?}");
    }
    // A `NOT NULL` column with no default is the rebuild's to write, beside the
    // retype and alone: planned, with the column as a part of the rebuild
    // (DEC-3544.5).
    let mut required = added.0.clone();
    required.tables.get_mut(&name("t")).unwrap().columns[2].nullable = false;
    let planned = plan(
        &plain,
        &(required.clone(), added.1.clone()),
        &facts(&[("t", 1)]),
    );
    assert!(steps(&planned).contains(&"rebuild table t".to_owned()));
    let mut beside = (required, added.1.clone());
    beside.0.tables.get_mut(&name("t")).unwrap().columns[0].ty = "bigint".parse().unwrap();
    let planned = plan(&plain, &beside, &facts(&[("t", 1)]));
    assert!(steps(&planned).contains(&"rebuild table t".to_owned()));
    let rowid = side(&[(
        "t",
        &[("a", "int", "a"), ("b", "int", "b"), ("rowid", "int", "r")],
    )]);
    assert_eq!(
        refused(&plain, &rowid, "t"),
        "the dialect refuses to add `rowid`"
    );
    assert_eq!(
        refused(&rowid, &plain, "t"),
        "the dialect refuses to drop `rowid`"
    );
    // Beside a column only a rebuild could add, one that is the rebuild's to
    // write (`NOT NULL`, no default, or a default `ADD COLUMN` refuses) is not
    // named, nor one `ADD COLUMN` takes.
    let mut both = side(&[(
        "t",
        &[
            ("a", "int", "a"),
            ("b", "int", "b"),
            ("c", "int", "c"),
            ("d", "int", "d"),
        ],
    )]);
    both.0.tables.get_mut(&name("t")).unwrap().columns[3].nullable = false;
    both.0.tables.get_mut(&name("t")).unwrap().columns[2].value_source =
        ValueSource::Default("now()".into());
    let planned = steps(&plan(&plain, &both, &facts(&[("t", 1)])));
    assert!(
        planned.contains(&"rebuild table t".to_owned()),
        "{planned:?}"
    );
}

/// `ADD COLUMN` appends a column and moves no name, so a rebuild beside it is
/// planned, with the add as one of its parts, whatever needs the rebuild: a
/// retype, or a key over the added column itself (DEC-3544.1).
#[test]
fn a_column_added_in_place_is_a_part_of_the_rebuild_beside_it() {
    let plain = edited(AB, |_| {});
    let with_c = |edit: fn(&mut Table)| {
        let mut declared = side(&[(
            "t",
            &[("a", "int", "a"), ("b", "int", "b"), ("c", "int", "c")],
        )]);
        edit(declared.0.tables.get_mut(&name("t")).unwrap());
        declared
    };
    for (declared, needing) in [
        (
            with_c(|t| t.columns[0].ty = "bigint".parse().unwrap()),
            "alter column type",
        ),
        (with_c(|t| unique(t, "c")), "add unique"),
        (
            with_c(|t| {
                t.columns[1].value_source = ValueSource::Default("1".into());
                t.columns[2].nullable = false;
                t.columns[2].value_source = ValueSource::Default("0".into());
            }),
            "alter column default",
        ),
    ] {
        let planned = steps(&plan(&plain, &declared, &facts(&[("t", 1)])));
        assert_eq!(planned[0], "rebuild table t", "{planned:?}");
        assert!(planned.contains(&"add column t".to_owned()), "{planned:?}");
        assert!(planned.contains(&[needing, " t"].concat()), "{planned:?}");
        // Offline there is no head, and the refusal is that of any rebuild.
        let offline = plan(&plain, &declared, &Hints::default());
        assert_eq!(offline.errors, [], "{needing}");
        assert_eq!(
            unplanned_rebuilds(
                Side {
                    schema: &plain.0,
                    ids: &plain.1
                },
                Side {
                    schema: &declared.0,
                    ids: &declared.1
                },
                &Rebuilds,
                &offline.changes.changes,
            )
            .len(),
            1,
            "{needing}"
        );
    }
}

/// `DROP COLUMN` leaves the other columns where they are, so a rebuild beside it
/// is planned, with the drop as one of its parts, whatever needs the rebuild:
/// a retype, or the key that holds the dropped column itself (DEC-3544.2). A
/// column dropped and added again under one name is the two statements, in
/// place (DEC-3544.3); a column named like the rowid cannot be dropped in place
/// and stays refused.
#[test]
fn a_column_dropped_in_place_is_a_part_of_the_rebuild_beside_it() {
    let held = edited(AB, |t| unique(t, "b"));
    let without = side(&[("t", &[("a", "int", "a")])]);
    let retyped = side(&[("t", &[("a", "bigint", "a")])]);
    for (base, declared, needing) in [
        (edited(AB, |_| {}), retyped.clone(), "alter column type"),
        (held, without.clone(), "drop unique"),
    ] {
        let planned = steps(&plan(&base, &declared, &facts(&[("t", 1)])));
        assert_eq!(planned[0], "rebuild table t", "{planned:?}");
        assert!(planned.contains(&"drop column t".to_owned()), "{planned:?}");
        assert!(planned.contains(&[needing, " t"].concat()), "{planned:?}");
        // Offline there is no head, and the refusal is that of any rebuild.
        let offline = plan(&base, &declared, &Hints::default());
        assert_eq!(offline.errors, [], "{needing}");
        assert_eq!(
            unplanned_rebuilds(
                Side {
                    schema: &base.0,
                    ids: &base.1
                },
                Side {
                    schema: &declared.0,
                    ids: &declared.1
                },
                &Rebuilds,
                &offline.changes.changes,
            )
            .len(),
            1,
            "{needing}"
        );
    }
    // The same name dropped and added is the two plans' drop, then add, in
    // place: it moves nothing, in either case (DEC-3544.3).
    let plain = edited(AB, |_| {});
    let again = side(&[("t", &[("a", "bigint", "a"), ("b", "int", "again")])]);
    for declared in [
        again,
        side(&[("t", &[("a", "bigint", "a"), ("B", "int", "again")])]),
    ] {
        let planned = steps(&plan(&plain, &declared, &facts(&[("t", 1)])));
        assert_eq!(planned[0], "rebuild table t", "{planned:?}");
        for part in ["drop column t", "add column t", "alter column type t"] {
            assert!(planned.contains(&part.to_owned()), "{part}: {planned:?}");
        }
    }
    // Negative: a name that differs in more than case is a column of its own.
    let other = side(&[("t", &[("a", "bigint", "a"), ("bb", "int", "again")])]);
    let planned = steps(&plan(&plain, &other, &facts(&[("t", 1)])));
    assert_eq!(planned[0], "rebuild table t", "{planned:?}");
}

/// A column added in place may stand beside an edit of stored type words, which
/// is made against the text the plan read: every edit goes ahead of every added
/// column, and the edits stay one run, whatever else the plan holds
/// (DEC-3544.1). A column only a rebuild could add stands beside none.
#[test]
fn an_edit_stands_ahead_of_the_columns_added_beside_it() {
    let base = side(&[("t", HELD), ("u", HELD), ("w", HELD)]);
    const ADDED: Declared<'_> = &[
        ("a", "bigint", "a"),
        ("b", "bigint", "b"),
        ("c", "int", "c"),
    ];
    const OTHER: Declared<'_> = &[("a", "int", "a"), ("b", "int", "b"), ("c", "int", "c")];
    // Two edited tables with a column each, a third with a column alone, a table
    // the plan creates and an index.
    let mut declared = side(&[("t", ADDED), ("u", ADDED), ("w", OTHER), ("v", HELD)]);
    unique_index(declared.0.tables.get_mut(&name("t")).unwrap());
    let planned = plan(&base, &declared, &stored(&["t", "u", "w"]));
    assert_eq!(
        steps(&planned),
        [
            "create table v",
            "edit stored types t",
            "edit stored types u",
            "add column t",
            "add column u",
            "add column w",
            "add index t"
        ]
    );

    let mut needs = side(&[("t", ADDED), ("u", HELD), ("w", HELD)]);
    needs.0.tables.get_mut(&name("t")).unwrap().columns[2].nullable = false;
    let refused = plan(&base, &needs, &stored(&["t", "u", "w"]));
    assert_eq!(
        edits(&Diffed {
            errors: Vec::new(),
            ..refused
        }),
        []
    );
}

/// What leaves the name and the columns standing is rebuilt as before, so is a
/// rebuild beside another table's new column; and a comparison, which plans
/// nothing, refuses neither.
#[test]
fn a_rebuild_over_the_same_columns_is_planned() {
    let base = edited(AB, |t| unique(t, "a"));
    let nullable = edited(AB, |t| {
        unique(t, "a");
        t.columns[1].nullable = false;
        t.columns[0].ty = "bigint".parse().unwrap();
    });
    let defaulted = edited(AB, |t| {
        unique(t, "a");
        t.columns[1].value_source = ValueSource::Default("1".into());
    });
    let rekeyed = edited(AB, |t| unique(t, "b"));
    let unkeyed = edited(AB, |_| {});
    let retyped = edited(RETYPED, |t| unique(t, "a"));
    for declared in [retyped, nullable, defaulted, rekeyed, unkeyed] {
        let planned = steps(&plan(&base, &declared, &facts(&[("t", 1)])));
        assert_eq!(planned[0], "rebuild table t", "{planned:?}");
    }

    let columns: Declared<'_> = &[("a", "int", "a")];
    let two = side(&[("t", columns), ("u", columns)]);
    let beside = side(&[
        ("t", &[("a", "bigint", "a")]),
        ("u", &[("a", "int", "a"), ("c", "int", "c")]),
    ]);
    let planned = steps(&plan(&two, &beside, &facts(&[("t", 1), ("u", 2)])));
    assert!(planned.contains(&"add column u".to_owned()), "{planned:?}");
    assert!(
        planned.contains(&"rebuild table t".to_owned()),
        "{planned:?}"
    );

    let added = side(&[(
        "t",
        &[("a", "bigint", "a"), ("b", "int", "b"), ("c", "int", "c")],
    )]);
    let compared = plan(&edited(AB, |_| {}), &added, &Hints::default());
    assert_eq!(compared.errors, []);
}

/// A plan that asks for no rebuild is read by a pass only where reading it is
/// how the pass learns that, and then once: columns added across many tables pay
/// for nothing else, offline and on an engine that rebuilds no table. With no
/// head, nothing looks for a rebuild's parts (#2950).
#[test]
fn a_plan_with_no_rebuild_is_read_at_most_once_by_each_pass() {
    let tables: Vec<String> = (0..20).map(|at| format!("t{at}")).collect();
    let columns: Vec<String> = (0..11).map(|at| format!("c{at}")).collect();
    let of = |count: usize| {
        let columns: Vec<_> = columns[..count]
            .iter()
            .map(|c| (c.as_str(), "int", c.as_str()))
            .collect();
        let tables: Vec<_> = tables
            .iter()
            .map(|t| (t.as_str(), columns.as_slice()))
            .collect();
        side(&tables)
    };
    let (base, declared) = (of(1), of(11));
    let sides = || {
        (
            Side {
                schema: &base.0,
                ids: &base.1,
            },
            Side {
                schema: &declared.0,
                ids: &declared.1,
            },
        )
    };
    let ages: Vec<_> = tables.iter().map(|t| (t.as_str(), 1)).collect();
    // With no facts, only `refuse_beside_columns` cannot know without reading
    // the plan. With facts, `add_heads` too, which asks them which tables need a
    // rebuild.
    let mut planned = Vec::new();
    for (hints, passes) in [(Hints::default(), 1), (facts(&ages), 2)] {
        CHANGES_READ.set(0);
        let (from, to) = sides();
        let diffed = crate::diff(from, to, &MinimalDialect, &hints).expect("plans");
        planned = diffed.changes.clone();
        assert_eq!(planned.len(), 200);
        assert_eq!(CHANGES_READ.get(), passes * planned.len());
    }
    CHANGES_READ.set(0);
    let (from, to) = sides();
    assert!(unplanned_rebuilds(from, to, &MinimalDialect, &planned).is_empty());
    assert_eq!(CHANGES_READ.get(), planned.len());
    // A comparison makes no refusal of a plan, so with no facts it reads nothing
    // for a rebuild.
    CHANGES_READ.set(0);
    let (from, to) = sides();
    let compared = crate::diff_partial(from, to, &MinimalDialect, &Hints::default());
    assert_eq!(compared.changes.changes.len(), planned.len());
    assert_eq!(CHANGES_READ.get(), 0);
}

/// [`facts`] with each table's stored text read, as `plan --db` reads it.
fn stored(tables: &[&str]) -> Hints {
    let aged: Vec<_> = tables.iter().map(|t| (*t, 1)).collect();
    let mut hints = facts(&aged);
    for table in tables {
        hints
            .rebuilds
            .get_mut(&Uid::derived(UidKind::Table, table, 0))
            .expect("facts")
            .text = Some(format!("CREATE {table}"));
    }
    hints
}

/// Each edit as its table, the text it is made against and its columns.
fn edits(diffed: &Diffed) -> Vec<(&str, &str, Vec<String>)> {
    assert_eq!(diffed.errors, []);
    diffed
        .changes
        .changes
        .iter()
        .filter_map(|p| {
            let Change::Table(TableChange::EditStoredTypes {
                name,
                stored,
                columns,
                ..
            }) = &p.change
            else {
                return None;
            };
            let columns = columns
                .iter()
                .map(|c| [c.column.raw(), " ", &c.from.base, "->", &c.to.base].concat())
                .collect();
            Some((name.name.as_str(), stored.as_str(), columns))
        })
        .collect()
}

const HELD: Declared<'_> = &[("a", "int", "a"), ("b", "int", "b")];
const WIDER: Declared<'_> = &[("a", "bigint", "a"), ("b", "bigint", "b")];

#[test]
fn retypes_the_dialect_can_write_into_the_stored_text_are_one_edit_a_table() {
    let base = side(&[("t", HELD), ("u", HELD)]);
    // Beside them: an index on an edited table, and a table the plan creates.
    let mut declared = side(&[("t", WIDER), ("u", WIDER), ("v", HELD)]);
    unique_index(declared.0.tables.get_mut(&name("t")).unwrap());
    WRITTEN.set(0);
    let planned = plan(&base, &declared, &stored(&["t", "u"]));
    // Once a table, with both its columns.
    assert_eq!(WRITTEN.get(), 2);
    assert_eq!(
        steps(&planned),
        [
            "create table v",
            "edit stored types t",
            "edit stored types u",
            "add index t"
        ]
    );
    let both = vec!["a int->bigint".to_owned(), "b int->bigint".to_owned()];
    assert_eq!(
        edits(&planned),
        [("t", "CREATE t", both.clone()), ("u", "CREATE u", both)]
    );
    assert!(
        unplanned_rebuilds(
            Side {
                schema: &base.0,
                ids: &base.1
            },
            Side {
                schema: &declared.0,
                ids: &declared.1
            },
            &Rebuilds,
            &planned.changes.changes,
        )
        .is_empty()
    );
}

/// One change that the edit cannot stand for, or beside, leaves every table of
/// the plan as a plan with no stored text has it.
#[test]
fn one_change_an_edit_cannot_stand_beside_leaves_the_whole_plan_as_it_was() {
    let base = side(&[("t", HELD), ("u", HELD)]);
    let retyped = || side(&[("t", WIDER), ("u", HELD)]);
    let mut cases = vec![
        // A retype the dialect refuses, on the table or on another.
        side(&[
            ("t", &[("a", "text", "a"), ("b", "bigint", "b")]),
            ("u", HELD),
        ]),
        side(&[
            ("t", WIDER),
            ("u", &[("a", "text", "a"), ("b", "int", "b")]),
        ]),
        // What writes the stored text beside the retype, or another table's
        // rebuild.
        side(&[("t", &[("a", "bigint", "a")]), ("u", HELD)]),
        // A rename anywhere rewrites other stored texts.
        side(&[("t", WIDER), ("u", &[("a", "int", "a"), ("z", "int", "b")])]),
    ];
    // A column only a rebuild could add.
    let mut required = side(&[
        (
            "t",
            &[("a", "bigint", "a"), ("b", "int", "b"), ("c", "int", "c")],
        ),
        ("u", HELD),
    ]);
    required.0.tables.get_mut(&name("t")).unwrap().columns[2].nullable = false;
    cases.push(required);
    let mut nulls = retyped();
    nulls.0.tables.get_mut(&name("t")).unwrap().columns["b"].nullable = false;
    cases.push(nulls);
    let mut checked = retyped();
    checked.0.tables.get_mut(&name("t")).unwrap().checks.insert(
        "ck".into(),
        CheckConstraint {
            expression: "b > 0".into(),
        },
    );
    cases.push(checked);
    let mut keyed = retyped();
    unique(keyed.0.tables.get_mut(&name("u")).unwrap(), "a");
    cases.push(keyed);
    // The first two are refused by the dialect. Every other is ruled out by
    // what stands in the plan, and reads no stored text.
    for (at, declared) in cases.iter().enumerate() {
        WRITTEN.set(0);
        let with = plan(&base, declared, &stored(&["t", "u"]));
        assert_eq!(WRITTEN.get() > 0, at < 2, "case {at}: {:?}", declared.0);
        let without = plan(&base, declared, &facts(&[("t", 1), ("u", 1)]));
        assert_eq!(with.changes, without.changes, "{:?}", declared.0);
        assert_eq!(with.errors, without.errors);
        assert_eq!(
            edits(&Diffed {
                errors: Vec::new(),
                ..with
            }),
            []
        );
    }
    // And a table whose stored text was not read.
    let declared = side(&[("t", WIDER), ("u", WIDER)]);
    let mut partly = stored(&["t", "u"]);
    partly
        .rebuilds
        .get_mut(&Uid::derived(UidKind::Table, "u", 0))
        .unwrap()
        .text = None;
    assert_eq!(
        plan(&base, &declared, &partly).changes,
        plan(&base, &declared, &facts(&[("t", 1), ("u", 1)])).changes
    );
}

/// `child` and `parent` with columns `a` and `b`, the parent over `a`.
fn keyed_pair(child: &str, parent: &str, key: bool, rule: bool) -> (Schema, IdsFile) {
    let mut declared = side(&[(child, HELD), (parent, HELD)]);
    if key {
        declared
            .0
            .tables
            .get_mut(&name(child))
            .unwrap()
            .foreign_keys
            .insert(
                "to_parent".into(),
                pbps_model::ForeignKey {
                    columns: vec!["b".into()],
                    references_table: name(parent),
                    references_columns: vec!["a".into()],
                    on_delete: Default::default(),
                    on_update: Default::default(),
                },
            );
    }
    if rule {
        unique(declared.0.tables.get_mut(&name(parent)).unwrap(), "a");
    }
    declared
}

/// The tables whose rebuild heads a block, in the order the plan runs them.
fn block_order(diffed: &Diffed) -> Vec<String> {
    diffed
        .changes
        .changes
        .iter()
        .filter_map(|p| head(&p.change).map(|(_, name)| name.name.clone()))
        .collect()
}

/// A foreign key added to an older child onto a rule a younger parent's rebuild
/// makes is planned with the parent's block first, and the same plan with the
/// parent the older table keeps the order the tables were made in: the blocks go
/// oldest first except where one needs a part another makes (DEC-2950.43).
#[test]
fn a_block_that_makes_a_key_runs_before_the_block_that_names_it() {
    let base = keyed_pair("c", "p", false, false);
    let declared = keyed_pair("c", "p", true, true);
    let said = plan(&base, &declared, &facts(&[("c", 1), ("p", 2)]));
    assert_eq!(said.errors, []);
    assert_eq!(
        block_order(&said),
        ["p", "c"],
        "the parent's block moved first"
    );
    let said = plan(&base, &declared, &facts(&[("c", 2), ("p", 1)]));
    assert_eq!(said.errors, []);
    assert_eq!(block_order(&said), ["p", "c"], "the older table, as it was");
    // A key over a rule that already stands asks nothing of the order.
    let standing = keyed_pair("c", "p", false, true);
    let said = plan(&standing, &declared, &facts(&[("c", 1), ("p", 2)]));
    assert_eq!(said.errors, []);
    assert_eq!(
        block_order(&said),
        ["c"],
        "the parent stands, only the child is rebuilt"
    );
    // A key to a table that is not rebuilt asks nothing of it.
    let said = plan(
        &base,
        &keyed_pair("c", "p", true, false),
        &facts(&[("c", 1), ("p", 2)]),
    );
    assert_eq!(said.errors, []);
    assert_eq!(block_order(&said), ["c"]);
}

/// The same for a key dropped beside the drop of the rule it names: the child's
/// block goes first, however old the two are.
#[test]
fn a_block_that_drops_a_key_runs_after_the_block_that_drops_the_key_naming_it() {
    let base = keyed_pair("c", "p", true, true);
    let mut declared = keyed_pair("c", "p", false, false);
    // The child is rebuilt for a retype of its own, which the key's drop joins.
    let a = declared.0.tables.get_mut(&name("c")).unwrap();
    a.columns.get_mut(&ColumnName::from("a")).unwrap().ty = "bigint".parse().unwrap();
    let said = plan(&base, &declared, &facts(&[("c", 2), ("p", 1)]));
    assert_eq!(said.errors, []);
    assert_eq!(
        block_order(&said),
        ["c", "p"],
        "the child's block moved first"
    );
    let said = plan(&base, &declared, &facts(&[("c", 1), ("p", 2)]));
    assert_eq!(said.errors, []);
    assert_eq!(block_order(&said), ["c", "p"], "the older table, as it was");
}

/// Two tables that each name a key the other makes in the same plan have no
/// order, and are refused by name, asking for two plans.
#[test]
fn two_blocks_that_each_need_a_key_the_other_makes_are_refused_by_name() {
    let both = |keys: bool| {
        let mut declared = side(&[("a", HELD), ("b", HELD)]);
        for (table, parent) in [("a", "b"), ("b", "a")] {
            let held = declared.0.tables.get_mut(&name(table)).unwrap();
            if keys {
                unique(held, "a");
                held.foreign_keys.insert(
                    "to_other".into(),
                    pbps_model::ForeignKey {
                        columns: vec!["b".into()],
                        references_table: name(parent),
                        references_columns: vec!["a".into()],
                        on_delete: Default::default(),
                        on_update: Default::default(),
                    },
                );
            }
        }
        declared
    };
    let said = plan(&both(false), &both(true), &facts(&[("a", 1), ("b", 2)]));
    let [DiffError::RebuildOrder { why }] = &said.errors[..] else {
        panic!("{:?}", said.errors)
    };
    assert!(why.contains("app.a") && why.contains("app.b"), "{why}");
    // Negative: one of the two keys alone has an order.
    let mut one = both(true);
    one.0
        .tables
        .get_mut(&name("b"))
        .unwrap()
        .foreign_keys
        .clear();
    let said = plan(&both(false), &one, &facts(&[("a", 1), ("b", 2)]));
    assert_eq!(said.errors, []);
}

/// `keyed_pair` whose parent also holds a unique rule `other` over `a`, and,
/// when `primary`, a primary key over `a`: the key a foreign key names stands
/// whatever the parent's rebuild does to the other.
fn doubly_keyed(key: bool, primary: bool) -> (Schema, IdsFile) {
    let mut declared = keyed_pair("c", "p", key, false);
    let parent = declared.0.tables.get_mut(&name("p")).unwrap();
    parent.unique.insert(
        "other".into(),
        pbps_model::UniqueConstraint {
            columns: vec!["a".into()],
            storage_parameters: Default::default(),
            filegroup: None,
        },
    );
    if primary {
        parent.primary_key = Some(pbps_model::PrimaryKey {
            name: None,
            columns: vec!["a".into()],
            storage_parameters: Default::default(),
            filegroup: None,
        });
    }
    declared
}

/// A block that makes a key over the columns a foreign key names is no reason to
/// refuse the key's block when the parent holds another key over them before and
/// after, whichever of the two is the older table.
#[test]
fn a_key_over_columns_another_key_holds_on_both_sides_is_no_block_order() {
    let hints = facts(&[("c", 1), ("p", 2)]);
    // The parent's primary key is made beside a unique rule over the same column.
    let said = plan(
        &doubly_keyed(false, false),
        &doubly_keyed(true, true),
        &hints,
    );
    assert_eq!(said.errors, [], "made");

    // The mirror: its primary key goes while the unique rule stays, and the
    // child's key goes with its rebuild.
    let mut declared = doubly_keyed(false, false);
    let child = declared.0.tables.get_mut(&name("c")).unwrap();
    child.columns.get_mut(&ColumnName::from("a")).unwrap().ty = "bigint".parse().unwrap();
    let said = plan(
        &doubly_keyed(true, true),
        &declared,
        &facts(&[("c", 2), ("p", 1)]),
    );
    assert_eq!(said.errors, [], "dropped");
}

/// A trigger the plan drops is gone before the rebuild runs, so the rebuild
/// writes again only the objects that stay (DEC-2950.44). Negative: with no
/// drop, every one the database holds stays in the list, in its order.
#[test]
fn a_trigger_the_plan_drops_is_not_restated_by_the_rebuild() {
    let trigger = |on: &TableName, name: &str| pbps_model::ModuleId::Trigger {
        on: pbps_model::ObjectName::new(&on.schema, &on.name),
        name: name.into(),
    };
    let module = |name: &str| pbps_model::Module {
        kind: pbps_model::ModuleKind::Trigger,
        description: None,
        options: Default::default(),
        definition: format!("AFTER INSERT ON t BEGIN SELECT '{name}'; END"),
    };
    let restated = |name: &str| pbps_model::Restated {
        name: name.into(),
        text: format!("CREATE TRIGGER {name} AFTER INSERT ON t BEGIN SELECT '{name}'; END"),
    };
    let mut base = side(&[("t", &[("a", "int", "a")])]);
    let declared = side(&[("t", &[("a", "bigint", "a")])]);
    let mut hints = facts(&[("t", 0)]);
    let rebuild = hints.rebuilds.values_mut().next().expect("facts");
    rebuild.restated = vec![restated("TR_DROP"), restated("tr_keep"), restated("É_x")];
    let listed = |diffed: &Diffed| -> Vec<String> {
        let found = diffed.changes.changes.iter().find_map(|p| {
            let Change::Table(TableChange::RebuildTable { restated, .. }) = &p.change else {
                return None;
            };
            Some(restated)
        });
        found
            .expect("a rebuild")
            .iter()
            .map(|object| object.name.clone())
            .collect()
    };
    let kept = plan(&base, &declared, &hints);
    assert_eq!(listed(&kept), ["TR_DROP", "tr_keep", "É_x"]);
    for name in ["tr_drop", "tr_keep", "é_x"] {
        base.0
            .modules
            .insert(trigger(&name_of_t(), name), module(name));
    }
    // Declared keeps `tr_keep` and not `tr_drop`; names compare without case.
    let mut declared = declared;
    declared
        .0
        .modules
        .insert(trigger(&name_of_t(), "tr_keep"), module("tr_keep"));
    let dropped = plan(&base, &declared, &hints);
    // SQLite folds the case of ASCII letters only (measured, `ident::same`): the
    // plan drops `é_x`, which is not `É_x`, so `É_x` is still restated.
    assert_eq!(listed(&dropped), ["tr_keep", "É_x"]);
}

fn name_of_t() -> TableName {
    name("t")
}

// ---- #3540: a kept text must bind the same names after the plan ----

const STATUS: Declared<'static> = &[("a", "int", "a"), ("status", "text", "s")];

/// A table with the one text a plan keeps: a check, an index predicate or an
/// index key.
fn keeping(columns: Declared<'_>, kind: &str, text: &str) -> (Schema, IdsFile) {
    edited(columns, |table| match kind {
        "check" => {
            table.checks.insert(
                "ck".into(),
                CheckConstraint {
                    expression: text.into(),
                },
            );
        }
        _ => {
            let mut index = pbps_model::Index {
                columns: vec![IndexColumn {
                    // The index is on the first column, under the name it has.
                    key: IndexKey::Column(columns[0].0.into()),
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
            };
            if kind == "index predicate" {
                index.filter = Some(text.into());
            } else {
                index.columns[0].key = IndexKey::Expression(text.into());
            }
            table.indexes.insert("ix".into(), index);
        }
    })
}

/// What a plan is refused for beside a kept text, offline and connected alike.
fn rebound(base: &(Schema, IdsFile), declared: &(Schema, IdsFile)) -> Vec<DiffError> {
    let said = |hints: &Hints| plan(base, declared, hints).errors;
    let offline = said(&Hints::default());
    assert_eq!(said(&facts(&[("t", 1)])), offline, "connected and offline");
    offline
}

fn kept(
    kind: &'static str,
    name: &str,
    text: &str,
    word: &str,
    before: &'static str,
    after: &'static str,
) -> DiffError {
    DiffError::KeptTextRebound {
        table: self::name("t"),
        kind,
        name: name.into(),
        text: text.into(),
        word: word.into(),
        before,
        after,
    }
}

/// A column the plan adds, or the name a rename gives a column, that a text the
/// plan keeps spells: the text keeps its bytes and means another thing. Each
/// kept kind of text is asked, with the table, the text and the word named, and
/// the plan is refused whether it adds or renames (DEC-3540.1).
#[test]
fn a_kept_text_that_a_moved_name_would_capture_is_refused_by_its_text_and_word() {
    let text = r#"status <> "blocked""#;
    for (kind, name) in [
        ("check", "ck"),
        ("index predicate", "ix"),
        ("index key", "ix"),
    ] {
        let base = keeping(STATUS, kind, text);
        // An added column.
        let added = keeping(
            &[
                ("a", "int", "a"),
                ("status", "text", "s"),
                ("blocked", "text", "b"),
            ],
            kind,
            text,
        );
        assert_eq!(
            rebound(&base, &added),
            [kept(
                kind,
                name,
                text,
                "blocked",
                "not a column",
                "a column"
            )],
            "{kind}"
        );
        // A rename to the word.
        let renamed = keeping(
            &[("blocked", "int", "a"), ("status", "text", "s")],
            kind,
            text,
        );
        assert_eq!(
            rebound(&base, &renamed),
            [kept(
                kind,
                name,
                text,
                "blocked",
                "not a column",
                "a column"
            )],
            "{kind}"
        );
        // A rename away from a word the text spells.
        let away = keeping(
            &[("a", "int", "a"), ("status", "text", "s")],
            kind,
            r#"a <> "q""#,
        );
        let gone = keeping(
            &[("q", "int", "a"), ("status", "text", "s")],
            kind,
            r#"a <> "q""#,
        );
        assert_eq!(
            rebound(&away, &gone),
            [kept(
                kind,
                name,
                r#"a <> "q""#,
                "q",
                "not a column",
                "a column"
            )],
            "{kind}"
        );
    }
}

/// Only a text the plan keeps, only a name it moves, and only a word the text
/// spells is asked: a text the plan changes is made from the declaration, a
/// name it does not move binds as it did, and a string in single quotes binds
/// nothing. Negative: each of these plans stands.
#[test]
fn a_text_the_plan_changes_or_a_name_it_does_not_move_is_not_asked() {
    let text = r#"status <> "blocked""#;
    let added = |kind: &str, now: &str| {
        keeping(
            &[
                ("a", "int", "a"),
                ("status", "text", "s"),
                ("blocked", "text", "b"),
            ],
            kind,
            now,
        )
    };
    for kind in ["check", "index predicate", "index key"] {
        let base = keeping(STATUS, kind, text);
        // The text is replaced in the same plan.
        assert_eq!(rebound(&base, &added(kind, r#"status <> "other""#)), []);
        // The column added is not a word of the text.
        let other = keeping(
            &[
                ("a", "int", "a"),
                ("status", "text", "s"),
                ("extra", "text", "e"),
            ],
            kind,
            text,
        );
        assert_eq!(rebound(&base, &other), []);
        // A string in single quotes binds nothing.
        let quoted = "status <> 'blocked'";
        assert_eq!(
            rebound(&keeping(STATUS, kind, quoted), &added(kind, quoted)),
            []
        );
        // A plan that moves no name.
        assert_eq!(rebound(&base, &base), []);
    }
}

/// A rename beside a rebuild is planned (DEC-3544.9), and a kept text the same
/// plan would rebind is refused once, by the question that is asked of every
/// rename (DEC-3540.1), whether or not a rebuild stands beside it.
#[test]
fn a_rename_beside_a_rebuild_is_asked_the_rebound_question_once() {
    let text = r#"status <> "z""#;
    let base = keeping(
        &[
            ("a", "int", "a"),
            ("b", "int", "b"),
            ("status", "text", "s"),
        ],
        "check",
        text,
    );
    let renaming = keeping(
        &[
            ("a", "bigint", "a"),
            ("z", "int", "b"),
            ("status", "text", "s"),
        ],
        "check",
        text,
    );
    let expected = [kept("check", "ck", text, "z", "not a column", "a column")];
    assert_eq!(rebound(&base, &renaming), expected);
    // Negative: the same rename without the rebuild is asked the same, once.
    let without = keeping(
        &[
            ("a", "int", "a"),
            ("z", "int", "b"),
            ("status", "text", "s"),
        ],
        "check",
        text,
    );
    assert_eq!(rebound(&base, &without), expected);
}

/// A name is compared as SQLite does, by ASCII case, in what the plan moves and
/// in what it drops (DEC-3540.1): a column dropped and one added under another
/// case of its name is asked once, by the drop only; a column added or renamed
/// to another case of a word a kept text spells is refused. Negative: the plan
/// that drops and adds under one spelling is refused once, as it is.
#[test]
fn names_moved_by_the_plan_are_compared_by_ascii_case() {
    let base_columns: Declared<'_> = &[
        ("a", "int", "a"),
        ("status", "text", "s"),
        ("c", "text", "c"),
    ];
    // Drop `c`, add `C`: the kept text reads `c`, and the drop refuses it.
    let reads = r#"status <> "c""#;
    let base = keeping(base_columns, "check", reads);
    let replaced = keeping(
        &[
            ("a", "int", "a"),
            ("status", "text", "s"),
            ("C", "text", "cc"),
        ],
        "check",
        reads,
    );
    let said = rebound(&base, &replaced);
    assert!(
        said.iter()
            .all(|e| !matches!(e, DiffError::KeptTextRebound { .. })),
        "{said:?}"
    );
    assert_eq!(
        said.iter()
            .filter(|e| matches!(e, DiffError::CheckRefused { .. }))
            .count(),
        1,
        "{said:?}"
    );
    // Add `Blocked` beside a kept `"blocked"`.
    let text = r#"status <> "blocked""#;
    let base = keeping(STATUS, "check", text);
    let added = keeping(
        &[
            ("a", "int", "a"),
            ("status", "text", "s"),
            ("Blocked", "text", "b"),
        ],
        "check",
        text,
    );
    assert_eq!(
        rebound(&base, &added),
        [kept(
            "check",
            "ck",
            text,
            "Blocked",
            "not a column",
            "a column"
        )]
    );
    // Rename to `BLOCKED`.
    let renamed = keeping(
        &[("BLOCKED", "int", "a"), ("status", "text", "s")],
        "check",
        text,
    );
    assert_eq!(
        rebound(&base, &renamed),
        [kept(
            "check",
            "ck",
            text,
            "BLOCKED",
            "not a column",
            "a column"
        )]
    );
}

/// A name is moved when the column that answers to it, as the engine folds
/// names, is not the same column before and after the plan (DEC-3540.1): a
/// rename to another case of its own name moves nothing, so the kept text that
/// spells it is not asked; a name a new column takes is moved even where a
/// rename of another column to its case came with it. Negative: a rename to a
/// different name moves both names.
#[test]
fn a_rename_to_another_case_of_its_own_name_moves_nothing() {
    let text = r#""A" > 0"#;
    let base = keeping(&[("a", "int", "a"), ("status", "text", "s")], "check", text);
    let cased = keeping(&[("A", "int", "a"), ("status", "text", "s")], "check", text);
    assert_eq!(rebound(&base, &cased), []);
    // The same plan with a column added under the old spelling too: `a` is a new
    // column's name now, and the kept text spells it.
    let lower = r#""a" > 0"#;
    let base = keeping(
        &[("a", "int", "a"), ("status", "text", "s")],
        "check",
        lower,
    );
    let both = keeping(
        &[
            ("A", "int", "a"),
            ("status", "text", "s"),
            ("a", "int", "n"),
        ],
        "check",
        lower,
    );
    assert_eq!(
        rebound(&base, &both),
        [kept("check", "ck", lower, "a", "a column", "a column")]
    );
    // Negative: a rename to another name moves both of its names.
    let base = keeping(
        &[("a", "int", "a"), ("status", "text", "s")],
        "check",
        r#""z" > 0"#,
    );
    let renamed = keeping(
        &[("z", "int", "a"), ("status", "text", "s")],
        "check",
        r#""z" > 0"#,
    );
    assert_eq!(
        rebound(&base, &renamed),
        [kept(
            "check",
            "ck",
            r#""z" > 0"#,
            "z",
            "not a column",
            "a column"
        )]
    );
}

/// The pass looks at the column changes of the table it is asked about and at
/// no other's, and at none where the table keeps no text (DEC-3540.1): a name
/// one table adds does not move a text of another that spells it, and the count
/// of changes inspected is that of the tables that keep a text. Counted, not
/// timed, in the pattern of `WRITTEN`. Negative: the other table's own add of
/// that name is refused, and a table with no kept text is not counted.
#[test]
fn the_pass_inspects_only_the_column_changes_of_tables_that_keep_a_text() {
    let spells = r#"status <> "blocked""#;
    let with_text = |mut s: (Schema, IdsFile), table: &str, text: &str| {
        s.0.tables.get_mut(&name(table)).unwrap().checks.insert(
            "ck".into(),
            CheckConstraint {
                expression: text.into(),
            },
        );
        s
    };
    let build = |t_cols: Declared<'_>, u_cols: Declared<'_>, v_cols: Declared<'_>| {
        let mut s = side(&[("t", t_cols), ("u", u_cols), ("v", v_cols)]);
        // `t` keeps a text that does not spell what `u` adds; `u` keeps one that
        // spells what `t` adds; `v` keeps none.
        s = with_text(s, "t", r#"status <> "other""#);
        s = with_text(s, "u", spells);
        s
    };
    let base = build(
        &[("a", "int", "ta"), ("status", "text", "ts")],
        &[("a", "int", "ua"), ("status", "text", "us")],
        &[("a", "int", "va")],
    );
    let t_adds: Declared<'_> = &[
        ("a", "int", "ta"),
        ("status", "text", "ts"),
        ("blocked", "text", "tb"),
        ("extra", "text", "te"),
    ];
    let v_adds: Declared<'_> = &[
        ("a", "int", "va"),
        ("b1", "int", "v1"),
        ("b2", "int", "v2"),
        ("b3", "int", "v3"),
    ];
    let u_adds_z: Declared<'_> = &[
        ("a", "int", "ua"),
        ("status", "text", "us"),
        ("z", "text", "uz"),
    ];
    let mut declared = build(t_adds, u_adds_z, v_adds);
    // `v` keeps no text; its three adds are not inspected.
    let before = super::rebound::INSPECTED.with(std::cell::Cell::get);
    let said = plan(&base, &declared, &Hints::default()).errors;
    let inspected = super::rebound::INSPECTED.with(std::cell::Cell::get) - before;
    assert!(
        said.iter()
            .all(|e| !matches!(e, DiffError::KeptTextRebound { .. })),
        "t's added `blocked` does not move u's text: {said:?}"
    );
    // `t`'s two adds and `u`'s one: `v` keeps no text.
    assert_eq!(inspected, 3);
    // Negative: `u` adds `blocked` itself.
    let u_blocked: Declared<'_> = &[
        ("a", "int", "ua"),
        ("status", "text", "us"),
        ("blocked", "text", "ub"),
    ];
    declared = build(t_adds, u_blocked, v_adds);
    let said = plan(&base, &declared, &Hints::default()).errors;
    let tables_refused: Vec<pbps_model::TableName> = said
        .iter()
        .filter_map(|e| {
            if let DiffError::KeptTextRebound { table, .. } = e {
                Some(table.clone())
            } else {
                None
            }
        })
        .collect();
    assert_eq!(tables_refused.len(), 1, "{said:?}");
    assert_eq!(tables_refused[0], name("u"));
}

/// The pass says what a kept text is when it asks the engine (DEC-3540.1): a
/// check is asked as a check, an index predicate as a predicate and an
/// expression key as a key, and no other way. Negative: a plan that moves no
/// name asks nothing.
#[test]
fn the_kind_of_a_kept_text_reaches_the_dialect() {
    use pbps_dialect::KeptText;
    let text = r#"status <> "blocked""#;
    for (label, kind) in [
        ("check", KeptText::Check),
        ("index predicate", KeptText::IndexPredicate),
        ("index key", KeptText::IndexKey),
    ] {
        let base = keeping(STATUS, label, text);
        let added = keeping(
            &[
                ("a", "int", "a"),
                ("status", "text", "s"),
                ("blocked", "text", "b"),
            ],
            label,
            text,
        );
        ASKED.with(|asked| asked.borrow_mut().clear());
        let said = rebound(&base, &added);
        assert_eq!(said.len(), 1, "{label}: {said:?}");
        ASKED.with(|asked| {
            let asked = asked.borrow();
            assert!(
                !asked.is_empty() && asked.iter().all(|asked| *asked == kind),
                "{label}: {asked:?}"
            );
        });
        let DiffError::KeptTextRebound { kind: said_as, .. } = &said[0] else {
            panic!("{said:?}");
        };
        assert_eq!(*said_as, kind.label());
    }
    ASKED.with(|asked| asked.borrow_mut().clear());
    let base = keeping(STATUS, "check", text);
    assert_eq!(rebound(&base, &base), []);
    ASKED.with(|asked| assert!(asked.borrow().is_empty()));
}

/// A column the plan renames moves no standing column: the engine's own rename
/// runs ahead of the rebuild (DEC-3544.9). A column that only a rebuild could
/// drop still does.
#[test]
fn a_renamed_column_is_no_move_and_a_column_only_a_rebuild_drops_is() {
    let t = name("t");
    let uid = Uid::derived(UidKind::Column, "t.b", 0);
    let rename = Change::Column(ColumnChange::RenameColumn {
        uid: uid.clone(),
        table: t.clone(),
        from: "b".into(),
        to: "z".into(),
        table_was: None,
    });
    assert_eq!(moved(&rename, &Rebuilds), None);
    // The table and the dialect's own words come from one answer.
    let drop_of = |column: &str| {
        Change::Column(ColumnChange::DropColumn {
            uid: uid.clone(),
            column: t.column(column),
        })
    };
    assert_eq!(
        moved(&drop_of("rowid"), &Rebuilds),
        Some((&t, "the dialect refuses to drop `rowid`".to_owned()))
    );
    // Negative: an ordinary drop is the engine's own, and moves nothing.
    assert_eq!(moved(&drop_of("b"), &Rebuilds), None);
}
