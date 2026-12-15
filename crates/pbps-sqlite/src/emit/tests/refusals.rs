//! What the emitter answers where it writes no statement (#2950). The match in
//! `emit` names every variant of every family with no wildcard, so a new kind of
//! change cannot arrive unanswered; these tests pin the answers that carry a
//! decision: each is an error that says which part, and none is an empty
//! success.

use pbps_model::{
    ColumnChange, ConstraintChange, ForeignKey, Module, ModuleChange, ModuleId, ModuleKind,
    ObjectLocalName, PrimaryKey, ReferentialAction, RoleChange, UniqueConstraint,
};

use super::golden::{index, uid};
use super::*;

#[derive(Debug, PartialEq, Eq)]
enum Answer {
    /// The table rebuild (item 8).
    Rebuild,
    /// Refused by validation; the emitter answers too.
    Unsupported,
}

fn answer(change: Change) -> Answer {
    match statements(&Sqlite::default(), change) {
        Ok(out) => panic!("a statement was written: {:?}", sql_text(&out)),
        Err(DialectError::Invalid { message, .. }) if message.contains("table rebuild") => {
            Answer::Rebuild
        }
        Err(DialectError::Unsupported { .. }) => Answer::Unsupported,
        Err(other) => panic!("unexpected answer: {other:?}"),
    }
}

fn pk() -> PrimaryKey {
    PrimaryKey {
        name: None,
        columns: vec!["a".into()],
        storage_parameters: Default::default(),
        filegroup: None,
    }
}

fn fk() -> ForeignKey {
    ForeignKey {
        columns: vec!["a".into()],
        references_table: tn("p"),
        references_columns: vec!["id".into()],
        on_delete: ReferentialAction::NoAction,
        on_update: ReferentialAction::NoAction,
    }
}

fn c(name: &str) -> pbps_model::ColumnRef {
    pbps_model::ColumnRef {
        table: tn("t"),
        name: name.into(),
    }
}

#[test]
fn what_sqlite_cannot_change_in_place_is_the_rebuilds() {
    let n = || ObjectLocalName::new("k");
    let cases = [
        (
            "set primary key",
            Change::Constraint(ConstraintChange::SetPrimaryKey {
                table: tn("t"),
                from: None,
                to: Some(pk()),
                nonclustered: false,
            }),
        ),
        (
            "add unique",
            Change::Constraint(ConstraintChange::AddUnique {
                table: tn("t"),
                name: n(),
                constraint: UniqueConstraint {
                    columns: vec!["a".into()],
                    storage_parameters: Default::default(),
                    filegroup: None,
                },
                clustered: false,
            }),
        ),
        (
            "drop unique",
            Change::Constraint(ConstraintChange::DropUnique {
                table: tn("t"),
                name: n(),
            }),
        ),
        (
            "add foreign key",
            Change::Constraint(ConstraintChange::AddForeignKey {
                table: tn("t"),
                name: n(),
                constraint: Box::new(fk()),
            }),
        ),
        (
            "alter type",
            Change::Column(ColumnChange::AlterColumnType {
                uid: uid(UidKind::Column, "t.a"),
                column: c("a"),
                from: ty("integer"),
                to: ty("text"),
                from_nullable: true,
                to_nullable: true,
                from_collation: None,
                to_collation: None,
                through_external_partitions: false,
                using: None,
            }),
        ),
        (
            "alter default",
            Change::Column(ColumnChange::AlterColumnDefault {
                uid: uid(UidKind::Column, "t.a"),
                column: c("a"),
                from: None,
                to: Some("1".into()),
            }),
        ),
    ];
    for (what, change) in cases {
        assert_eq!(answer(change), Answer::Rebuild, "{what}");
    }
}

/// What validation refuses of a trigger, the emitter writes no statement for,
/// and the answer names it.
#[test]
fn a_trigger_validation_refuses_writes_no_statement_and_is_named() {
    let id = ModuleId::Trigger {
        on: pbps_model::ObjectName::new("main", "t"),
        name: "g".into(),
    };
    let module = |definition: &str| {
        Box::new(Module {
            kind: ModuleKind::Trigger,
            description: None,
            options: Default::default(),
            definition: definition.into(),
        })
    };
    // A second statement after the closing `END`, and another table than `on:`.
    for definition in [
        "AFTER INSERT ON t BEGIN SELECT 1; END; DELETE FROM t",
        "AFTER INSERT ON u BEGIN SELECT 1; END",
    ] {
        for change in [
            ModuleChange::CreateModule {
                id: id.clone(),
                module: module(definition),
            },
            ModuleChange::AlterModule {
                id: id.clone(),
                module: module(definition),
                edit: pbps_model::ModuleEdit::Replace,
                restate: Default::default(),
            },
        ] {
            let refused = statements(&Sqlite::default(), Change::Module(change))
                .expect_err(definition)
                .to_string();
            assert!(refused.contains("main.t.g"), "{refused}");
        }
    }
    // Negative: the same change with a definition of its own table is written.
    let created = statements(
        &Sqlite::default(),
        Change::Module(ModuleChange::CreateModule {
            id: id.clone(),
            module: module("AFTER INSERT ON t BEGIN SELECT 1; END\n"),
        }),
    )
    .expect("a statement");
    assert_eq!(
        sql_text(&created),
        ["CREATE TRIGGER main.\"g\" AFTER INSERT ON t BEGIN SELECT 1; END;"]
    );
}

#[test]
fn what_validation_refuses_is_refused_by_the_emitter_too() {
    let role = || pbps_model::RoleName::new("r");
    assert_eq!(
        answer(Change::Role(RoleChange::CreateRole {
            uid: uid(UidKind::Role, "r"),
            name: role()
        })),
        Answer::Unsupported
    );
    assert_eq!(
        answer(Change::Role(RoleChange::DropRole {
            uid: uid(UidKind::Role, "r"),
            name: role(),
            members: Vec::new()
        })),
        Answer::Unsupported
    );
}

/// SQLite has no text search objects: a rename is refused like the rest of the family, by the
/// emitter as well as by validation (DEC-2728.5). Negative: a role change is a different refusal's
/// own case and is not the answer here.
#[test]
fn a_text_search_rename_is_refused_not_written() {
    let definition = pbps_model::SearchObject::Dictionary {
        template: "pg_catalog.simple".parse().unwrap(),
        options: Default::default(),
    };
    assert_eq!(
        answer(Change::Search(pbps_model::SearchChange::RenameSearch {
            uid: uid(UidKind::Search, "words"),
            from: "dictionary app.words".parse().unwrap(),
            to: "dictionary app.terms".parse().unwrap(),
            definition: Box::new(definition),
        })),
        Answer::Unsupported
    );
}

#[test]
fn an_index_the_engine_cannot_hold_is_refused_not_written() {
    let mut expression = index(&["a"], false, None);
    expression.columns[0].key = pbps_model::IndexKey::Expression("lower(a)".into());
    let add = |i| {
        Change::Index(pbps_model::IndexChange::AddIndex {
            table: tn("t"),
            name: ObjectLocalName::new("i"),
            index: Box::new(i),
            clustered: false,
            rehearsal: None,
        })
    };
    assert!(statements(&Sqlite::default(), add(expression)).is_err());
    assert!(statements(&Sqlite::default(), add(index(&[], false, None))).is_err());
    let clustered = Change::Index(pbps_model::IndexChange::AddIndex {
        table: tn("t"),
        name: ObjectLocalName::new("i"),
        index: Box::new(index(&["a"], false, None)),
        clustered: true,
        rehearsal: None,
    });
    assert!(statements(&Sqlite::default(), clustered).is_err());
}

#[test]
fn a_table_the_declaration_could_not_make_is_refused_whole() {
    // A key naming a column the table lacks, and a second schema.
    let mut broken = table(&[("a", col("integer"))]);
    broken.primary_key = Some(PrimaryKey {
        name: None,
        columns: vec!["zz".into()],
        storage_parameters: Default::default(),
        filegroup: None,
    });
    assert!(
        statements(
            &Sqlite::default(),
            super::golden::create_table_change("t", &broken)
        )
        .is_err()
    );
    let elsewhere = Change::Table(pbps_model::TableChange::DropTable {
        uid: uid(UidKind::Table, "t"),
        name: pbps_model::TableName::new("other", "t"),
        detach_from: None,
    });
    assert!(matches!(
        statements(&Sqlite::default(), elsewhere),
        Err(DialectError::Unsupported { .. })
    ));
}

#[test]
fn a_partition_shaped_table_change_is_refused_and_a_stray_row_limit_is_ignored() {
    let create = |beside: Option<pbps_model::TableName>, limit: Option<u64>| {
        Change::Table(pbps_model::TableChange::CreateTable {
            uid: uid(UidKind::Table, "t"),
            name: tn("t"),
            table: Box::new(table(&[("a", col("integer"))])),
            beside_default: beside,
            moves_at_most: limit,
        })
    };
    assert_eq!(answer(create(Some(tn("rest")), None)), Answer::Unsupported);
    assert!(
        statements(&Sqlite::default(), create(None, Some(5))).is_ok(),
        "a limit with nothing to move is ignored"
    );
    let detach = Change::Table(pbps_model::TableChange::DropTable {
        uid: uid(UidKind::Table, "t"),
        name: tn("t"),
        detach_from: Some(tn("parent")),
    });
    assert_eq!(answer(detach), Answer::Unsupported);
}

/// A managed row change is refused where its statements would be written,
/// which is before any connection: nothing later in a plan or an apply has to
/// refuse it again (DEC-2798.19). Negative: a table drop is written.
#[test]
fn a_managed_row_change_is_refused_by_the_emitter_before_any_connection() {
    use pbps_model::{DataMode, RowChange};
    use std::collections::BTreeSet;

    let cases = [
        (
            "data mode",
            RowChange::SetDataMode {
                table: tn("t"),
                from: None,
                to: Some(DataMode::Exact),
            },
        ),
        (
            "ensure keys",
            RowChange::SetEnsureKeys {
                table: tn("t"),
                from: BTreeSet::new(),
                to: BTreeSet::new(),
            },
        ),
    ];
    for (label, change) in cases {
        match statements(&Sqlite::default(), Change::Row(change)) {
            Err(DialectError::NotBuilt { part, .. }) => {
                assert!(part.contains("declared rows"), "{label}: {part}");
            }
            Err(other) => panic!("{label}: {other:?}"),
            Ok(out) => panic!("{label}: a statement was written: {:?}", sql_text(&out)),
        }
    }
    let drop = Change::Table(pbps_model::TableChange::DropTable {
        uid: uid(UidKind::Table, "t"),
        name: tn("t"),
        detach_from: None,
    });
    assert!(statements(&Sqlite::default(), drop).is_ok());
}
