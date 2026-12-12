use super::*;
use pbps_model::{GrantTarget, Uid, UidKind};

/// A change's own demands, with no statement guard around it.
fn demands(change: &Change) -> Demands {
    super::demands(change, &[])
}

fn t(name: &str) -> ObjectName {
    name.parse().unwrap()
}

fn has(d: &Demands, right: Right, on: Securable) -> bool {
    d.needs.iter().any(|n| n.right == right && n.on == on)
}

/// The guard a demand carries: what it is asked only while still to rename.
fn renamings(d: &Demands) -> Vec<&pbps_db::doctor::Renaming> {
    d.needs.iter().filter_map(|n| n.renaming.as_ref()).collect()
}

#[test]
fn ddl_on_a_table_is_ownership_and_usage_on_its_schema() {
    let d = demands(&Change::Index(IndexChange::DropIndex {
        table: t("app.t"),
        name: pbps_model::ObjectLocalName::new("ix"),
    }));
    assert!(has(&d, Right::Drop, Securable::Relation(t("app.t"))));
    assert!(has(
        &d,
        Right::Privilege("USAGE"),
        Securable::Schema("app".into())
    ));
    // Negative: no CREATE on the schema, and nothing on any other table.
    assert!(!has(
        &d,
        Right::Privilege("CREATE"),
        Securable::Schema("app".into())
    ));
    assert_eq!(d.needs.len(), 2, "{d:?}");
}

#[test]
fn a_created_table_is_created_and_needs_create_on_its_schema_only() {
    let d = demands(&Change::Table(TableChange::CreateTable {
        uid: Uid::generate(UidKind::Table),
        name: t("app.n"),
        table: Box::default(),
        beside_default: None,
        moves_at_most: None,
    }));
    assert_eq!(d.creates, vec![Securable::Relation(t("app.n"))]);
    assert!(has(
        &d,
        Right::Privilege("CREATE"),
        Securable::Schema("app".into())
    ));
    assert!(
        !d.needs.iter().any(|n| n.right == Right::Ownership),
        "{d:?}"
    );
}

/// `DefineIndex` checks `CREATE` on the index's schema even for the table's
/// owner (measured on 16 and 18, DEC-3443.2); a check constraint makes no
/// index and is not asked it.
#[test]
fn a_new_index_needs_create_on_its_tables_schema_and_a_check_does_not() {
    let d = demands(&Change::Index(IndexChange::AddIndex {
        table: t("app.t"),
        name: "ix".into(),
        index: Box::new(pbps_model::Index {
            columns: Vec::new(),
            include: Vec::new(),
            unique: false,
            filter: None,
            method: pbps_model::IndexMethod::Btree,
            storage_parameters: Default::default(),
            filegroup: None,
        }),
        clustered: false,
        rehearsal: None,
    }));
    assert!(has(&d, Right::Ownership, Securable::Relation(t("app.t"))));
    assert!(has(
        &d,
        Right::Privilege("CREATE"),
        Securable::Schema("app".into())
    ));
    let check = demands(&Change::Constraint(ConstraintChange::DropCheck {
        table: t("app.t"),
        name: "c".into(),
    }));
    assert!(!has(
        &check,
        Right::Privilege("CREATE"),
        Securable::Schema("app".into())
    ));
}

#[test]
fn the_reference_row_delete_reads_its_referrers_and_its_key() {
    let d = demands(&Change::Row(RowChange::DeleteRow {
        table: t("app.ref"),
        key_column: "id".into(),
        key: pbps_model::RowKey::from("1"),
        cause: pbps_model::change::DeleteCause::Undeclared,
        row: Default::default(),
        dropped: Default::default(),
        types: Default::default(),
        after_types: Default::default(),
        key_type: None,
    }));
    assert!(has(
        &d,
        Right::Privilege("DELETE"),
        Securable::Relation(t("app.ref"))
    ));
    assert!(has(
        &d,
        Right::Privilege("SELECT"),
        Securable::Referrers(t("app.ref"), Default::default())
    ));
    assert!(has(
        &d,
        Right::Privilege("SELECT"),
        Securable::Columns(t("app.ref"), ["id".into()].into())
    ));
    // Its guard locks the row `FOR UPDATE`: `UPDATE` on any one column.
    assert!(has(
        &d,
        Right::Privilege("UPDATE"),
        Securable::AnyColumn(t("app.ref"))
    ));
    // Negative: a delete is not DDL.
    assert!(
        !d.needs.iter().any(|n| n.right == Right::Ownership),
        "{d:?}"
    );
}

#[test]
fn a_grant_and_a_revoke_ask_grant_authority_and_a_revoke_its_grantor() {
    let target: GrantTarget = "app.t".parse().unwrap();
    let grant = demands(&Change::Permission(GrantChange::Grant {
        role: "r".to_owned().into(),
        target: target.clone(),
        permissions: [Permission::Select].into(),
    }));
    // The statement names the target qualified, whether or not the plan
    // creates it: `USAGE` on its schema, by the same rule as every other.
    assert_eq!(
        grant.needs,
        vec![
            Demand::new(
                Right::GrantOption(Permission::Select),
                Securable::Grant(target.clone())
            ),
            Demand::new(Right::Privilege("USAGE"), Securable::Schema("app".into())),
        ]
    );
    // Negative: a grant on a schema names no schema of its own.
    let on_schema = demands(&Change::Permission(GrantChange::Grant {
        role: "r".to_owned().into(),
        target: GrantTarget::Schema("app".into()),
        permissions: [Permission::Usage].into(),
    }));
    assert!(
        !has(
            &on_schema,
            Right::Privilege("USAGE"),
            Securable::Schema("app".into())
        ),
        "{on_schema:?}"
    );
    let revoke = demands(&Change::Permission(GrantChange::Revoke {
        role: "r".to_owned().into(),
        target: target.clone(),
        permissions: [Permission::Select].into(),
    }));
    assert!(has(
        &revoke,
        Right::Revoke("r".to_owned().into(), Permission::Select),
        Securable::Grant(target)
    ));
}

#[test]
fn a_rename_is_returned_so_later_demands_follow_the_old_name() {
    let d = demands(&Change::Table(TableChange::RenameTable {
        uid: Uid::generate(UidKind::Table),
        from: t("app.a"),
        to: t("other.b"),
        defaults: Vec::new(),
    }));
    assert_eq!(
        d.renames,
        vec![(
            Securable::Relation(t("app.a")),
            Securable::Relation(t("other.b"))
        )]
    );
    assert!(has(&d, Right::Ownership, Securable::Relation(t("app.a"))));
    assert!(has(
        &d,
        Right::Privilege("CREATE"),
        Securable::Schema("other".into())
    ));
    assert!(!has(
        &d,
        Right::Ownership,
        Securable::Relation(t("other.b"))
    ));
}

#[test]
fn analyze_is_advice_and_a_role_change_spends_nothing_here() {
    let tree = pbps_model::AnalyzeTableTree {
        parent: pbps_model::RebuildRelation {
            uid: Uid::generate(UidKind::Table),
            name: t("app.p"),
        },
        partitions: Vec::new(),
    };
    let d = demands(&Change::Partition(PartitionChange::AnalyzeTableTree(
        Box::new(tree),
    )));
    assert!(
        d.needs
            .iter()
            .any(|n| n.advised && n.right == Right::Ownership)
    );
    let role = demands(&Change::Role(RoleChange::CreateRole {
        uid: Uid::generate(UidKind::Role),
        name: "analyst".to_owned().into(),
    }));
    assert!(role.needs.is_empty(), "the emitter refuses it: {role:?}");
}

#[test]
fn dropping_a_key_is_reported_for_the_delete_probe() {
    let d = demands(&Change::Constraint(ConstraintChange::DropForeignKey {
        table: t("app.c"),
        name: pbps_model::ObjectLocalName::new("fk"),
    }));
    assert_eq!(d.drops_keys, vec![(t("app.c"), "fk".to_owned())]);
}

// --- The source pin (DEC-3443.2) -------------------------------------------

/// `(family, variant)` for every kind of [`Change`], read from its source,
/// so a kind added there is counted here without anyone touching this test.
fn variants(source: &str) -> Vec<(String, String)> {
    let body_of = |header: &str| {
        source
            .split(header)
            .nth(1)
            .unwrap_or_else(|| panic!("`{header}` is in change.rs"))
            .split("\n}")
            .next()
            .unwrap()
    };
    let mut out = Vec::new();
    for line in body_of("pub enum Change {").lines().map(str::trim) {
        let Some(family) = line
            .split_once('(')
            .and_then(|(_, rest)| rest.strip_suffix("),"))
            .filter(|inner| inner.ends_with("Change"))
        else {
            continue;
        };
        for line in body_of(&format!("pub enum {family} {{")).lines() {
            let Some(rest) = line.strip_prefix("    ") else {
                continue;
            };
            let name: String = rest
                .chars()
                .take_while(char::is_ascii_alphanumeric)
                .collect();
            if name.starts_with(|c: char| c.is_ascii_uppercase()) {
                out.push((family.to_owned(), name));
            }
        }
    }
    out
}

/// What the pin refuses in a `demands` source, or `Ok`.
fn check(source: &str, variants: &[(String, String)]) -> Result<(), String> {
    if !source.starts_with("#![forbid(clippy::wildcard_enum_match_arm)]\n") {
        return Err("the module must start with the forbid attribute".into());
    }
    // The tests and every comment are not the match.
    let code: String = source
        .split("#[cfg(test)]")
        .next()
        .unwrap_or_default()
        .lines()
        .map(|line| line.split("//").next().unwrap_or_default())
        .collect::<Vec<_>>()
        .join("\n");
    for forbidden in ["_ =>", "matches!(", "if let Change"] {
        if code.contains(forbidden) {
            return Err(format!(
                "`{forbidden}` is not allowed outside comments and tests"
            ));
        }
    }
    // `Change::Table(_)`: a family taken whole, which a new kind joins with no
    // compile error (change.rs's own warning). `TableChange::X(_)` is a field.
    for (at, _) in code.match_indices("Change::") {
        let family_whole = !code[..at].ends_with(|c: char| c.is_ascii_alphanumeric())
            && code[at + "Change::".len()..]
                .trim_start_matches(|c: char| c.is_ascii_alphanumeric())
                .starts_with("(_)");
        if family_whole {
            return Err("a family taken whole is not allowed".into());
        }
    }
    for (family, variant) in variants {
        let path = format!("{family}::{variant}");
        let arms = code
            .match_indices(&path)
            .filter(|(at, _)| {
                !code[at + path.len()..].starts_with(|c: char| c.is_ascii_alphanumeric())
            })
            .count();
        if arms != 1 {
            return Err(format!("`{path}` has {arms} arms; it needs exactly one"));
        }
    }
    Ok(())
}

#[test]
fn every_kind_has_exactly_one_named_arm_and_no_wildcard() {
    let variants = variants(include_str!("../../../pbps-model/src/change.rs"));
    assert_eq!(variants.len(), 71, "{variants:?}");
    check(include_str!("demands.rs"), &variants).unwrap();
}

#[test]
fn the_pin_refuses_a_wildcard_a_family_arm_and_a_missing_or_doubled_arm() {
    let kinds = vec![("TableChange".to_owned(), "DropTable".to_owned())];
    let good = "#![forbid(clippy::wildcard_enum_match_arm)]\nmatch c { TableChange::DropTable { .. } => {} }\n";
    assert_eq!(check(good, &kinds), Ok(()));
    for bad in [
        good.replace("#![forbid", "#![deny"),
        good.replace("TableChange::DropTable { .. } => {}", "_ => {}"),
        good.replace(
            "TableChange::DropTable { .. } => {}",
            "Change::Table(_) => {}",
        ),
        good.replace("TableChange::DropTable", "TableChange::DropTables"),
        good.replace("=> {}", "=> {} TableChange::DropTable { .. } => {}"),
        format!("{good}if matches!(c, x) {{}}\n"),
    ] {
        assert!(check(&bad, &kinds).is_err(), "{bad}");
    }
    // A comment that says `_ =>` is not code, and a variant's field is not a
    // family taken whole.
    assert_eq!(check(&format!("{good}// a `_ =>` arm\n"), &kinds), Ok(()));
    let field = format!("{good}PartitionChange::Copy(_) => {{}}\n");
    assert_eq!(check(&field, &kinds), Ok(()));
}

/// Arms merged into one or-pattern still name each variant once, and a
/// variant written twice in it, or left out of it, still fails.
#[test]
fn an_or_pattern_arm_names_each_variant_once() {
    let kinds = vec![
        ("TableChange".to_owned(), "DropTable".to_owned()),
        ("TableChange".to_owned(), "RenameTable".to_owned()),
    ];
    let head = "#![forbid(clippy::wildcard_enum_match_arm)]\n";
    let merged = format!(
        "{head}match c {{ TableChange::DropTable {{ .. }} | TableChange::RenameTable {{ .. }} => {{}} }}\n"
    );
    assert_eq!(check(&merged, &kinds), Ok(()));
    let doubled = merged.replace(
        "RenameTable { .. }",
        "RenameTable { .. } | TableChange::DropTable { .. }",
    );
    assert!(check(&doubled, &kinds).is_err(), "{doubled}");
    let missing = merged.replace(" | TableChange::RenameTable { .. }", "");
    assert!(check(&missing, &kinds).is_err(), "{missing}");
}

/// An update runs the target version's script, which the install rule
/// governs (measured in extension_provider.rs): ownership is not enough.
#[test]
fn an_extension_update_asks_its_owner_and_the_target_versions_script() {
    let version = |v: &str| pbps_model::Extension {
        schema: "ext".into(),
        version: v.into(),
    };
    let update = |name: &str| {
        demands(&Change::Extension(ExtensionChange::UpdateExtension {
            uid: Uid::generate(UidKind::Extension),
            name: pbps_model::ObjectLocalName::new(name),
            from: version("1.4"),
            to: version("1.5"),
            requires: Default::default(),
            releases: Default::default(),
        }))
    };
    let d = update("hstore");
    let on = Securable::Extension("hstore".into());
    assert!(has(&d, Right::Ownership, on.clone()));
    assert!(has(&d, Right::Install("1.5".into()), on), "{d:?}");
    // Negative: not the version it leaves, nor any other extension.
    assert!(!has(
        &d,
        Right::Install("1.4".into()),
        Securable::Extension("hstore".into())
    ));
    assert_eq!(
        d.needs
            .iter()
            .filter(|n| matches!(n.right, Right::Install(_)))
            .count(),
        1
    );
    assert!(!has(
        &update("citext"),
        Right::Install("1.5".into()),
        Securable::Extension("hstore".into())
    ));
}

/// A partition made beside a DEFAULT moves the DEFAULT's rows of its range:
/// `LIKE` reads the parent, the count locks `FOR UPDATE`, the move deletes
/// and inserts (measured on 16 and 18, DEC-3443.2).
#[test]
fn a_partition_beside_a_default_asks_what_the_move_spends() {
    let create = |beside_default| {
        let table = pbps_model::Table {
            partition_of: Some(pbps_model::PartitionOf {
                parent: t("app.p"),
                bound: pbps_model::PartitionBound::Default,
                columns: Default::default(),
            }),
            ..Default::default()
        };
        demands(&Change::Table(TableChange::CreateTable {
            uid: Uid::generate(UidKind::Table),
            name: t("app.n"),
            table: Box::new(table),
            beside_default,
            moves_at_most: None,
        }))
    };
    let d = create(Some(t("app.d")));
    let default = Securable::Relation(t("app.d"));
    for word in ["SELECT", "DELETE"] {
        assert!(
            has(&d, Right::Privilege(word), default.clone()),
            "{word}: {d:?}"
        );
    }
    // Its rows are locked `FOR UPDATE`: any one column will do.
    let any = Securable::AnyColumn(t("app.d"));
    assert!(has(&d, Right::Privilege("UPDATE"), any), "{d:?}");
    assert!(!has(&d, Right::Privilege("UPDATE"), default), "{d:?}");
    assert!(has(
        &d,
        Right::Privilege("SELECT"),
        Securable::Relation(t("app.p"))
    ));
    assert!(has(
        &d,
        Right::Privilege("INSERT"),
        Securable::Relation(t("app.n"))
    ));
    // Negative: a partition with no DEFAULT beside it moves nothing.
    let alone = create(None);
    assert!(
        !alone.needs.iter().any(|n| matches!(
            n.right,
            Right::Privilege("DELETE" | "INSERT" | "UPDATE" | "SELECT")
        )),
        "{alone:?}"
    );
}

/// A numbering source put on a column makes a sequence in the table's
/// schema, an identity's too, and reads the column to continue past it; one
/// retuned in place does neither (measured on 16 and 18, DEC-3443.2).
#[test]
fn a_numbering_source_put_on_asks_create_and_the_columns_read() {
    let numbering = |from, to| {
        demands(&Change::Column(ColumnChange::AlterColumnNumbering {
            uid: Uid::generate(UidKind::Column),
            column: t("app.t").column("id"),
            ty: "integer".parse().unwrap(),
            from,
            to,
        }))
    };
    let identity = || pbps_model::ValueSource::Identity(pbps_model::Identity::new(1, 1));
    let read = Securable::Columns(t("app.t"), ["id".into()].into());
    let create = Securable::Schema("app".into());
    let put_on = numbering(pbps_model::ValueSource::None, identity());
    assert!(
        has(&put_on, Right::Privilege("CREATE"), create.clone()),
        "{put_on:?}"
    );
    assert!(
        has(&put_on, Right::Privilege("SELECT"), read.clone()),
        "{put_on:?}"
    );
    // Negative: retuned in place, and given up, need neither.
    for kept in [
        numbering(identity(), identity()),
        numbering(identity(), pbps_model::ValueSource::None),
    ] {
        assert!(
            !has(&kept, Right::Privilege("CREATE"), create.clone()),
            "{kept:?}"
        );
        assert!(
            !has(&kept, Right::Privilege("SELECT"), read.clone()),
            "{kept:?}"
        );
    }
    // A column added with one makes its sequence there too.
    let mut column = pbps_model::Column::new("integer".parse().unwrap());
    column.value_source = identity();
    let add = |column| {
        demands(&Change::Column(ColumnChange::AddColumn {
            uid: Uid::generate(UidKind::Column),
            table: t("app.t"),
            name: "k".into(),
            column: Box::new(column),
        }))
    };
    let added = add(column);
    assert!(has(&added, Right::Privilege("CREATE"), create.clone()));
    // A grant on the sequence later in the plan is met by its creation.
    let sequence =
        |c: &str| Securable::Grant(pbps_model::GrantTarget::Sequence(t("app.t").column(c)));
    assert!(added.creates.contains(&sequence("k")), "{added:?}");
    assert!(put_on.creates.contains(&sequence("id")), "{put_on:?}");
    let plain = add(pbps_model::Column::new("integer".parse().unwrap()));
    assert!(
        !has(&plain, Right::Privilege("CREATE"), create),
        "{plain:?}"
    );
    // Negative: a column with none, and a source retuned in place, create
    // no sequence.
    assert!(plain.creates.is_empty(), "{plain:?}");
    let retuned = numbering(identity(), identity());
    assert!(retuned.creates.is_empty(), "{retuned:?}");
}

/// A pre-flight probe's read is no demand: `doctor --plan` explains apply's
/// own probes instead (DEC-3443.1). The DDL they count before ask its owner.
#[test]
fn what_only_a_pre_flight_probe_reads_is_not_a_demand() {
    let unique = Change::Index(IndexChange::AddIndex {
        table: t("app.t"),
        name: "ix".into(),
        index: Box::new(pbps_model::Index {
            columns: vec![pbps_model::IndexColumn::column("k")],
            include: Vec::new(),
            unique: true,
            filter: None,
            method: pbps_model::IndexMethod::Btree,
            storage_parameters: Default::default(),
            filegroup: None,
        }),
        clustered: false,
        rehearsal: None,
    });
    let check = Change::Constraint(ConstraintChange::AddCheck {
        table: t("app.t"),
        name: "c".into(),
        constraint: pbps_model::CheckConstraint {
            expression: "k > 0".into(),
        },
    });
    let not_null = Change::Partition(PartitionChange::SetPartitionNotNull {
        uid: Uid::generate(UidKind::Table),
        table: t("app.t"),
        column: "k".into(),
        not_null: true,
    });
    for change in [unique, check, not_null] {
        let d = demands(&change);
        assert!(has(&d, Right::Ownership, Securable::Relation(t("app.t"))));
        let read = d
            .needs
            .iter()
            .find(|n| n.right == Right::Privilege("SELECT"));
        assert_eq!(read, None, "{change:?}");
    }
}

/// Allowed to move rows out of a DEFAULT, the move first reads what
/// references them, inside its statement (emit.rs `beside_its_default`).
#[test]
fn a_move_allowed_to_take_rows_reads_what_references_them() {
    let create = |moves_at_most| {
        let table = pbps_model::Table {
            partition_of: Some(pbps_model::PartitionOf {
                parent: t("app.p"),
                bound: pbps_model::PartitionBound::Default,
                columns: Default::default(),
            }),
            ..Default::default()
        };
        demands(&Change::Table(TableChange::CreateTable {
            uid: Uid::generate(UidKind::Table),
            name: t("app.n"),
            table: Box::new(table),
            beside_default: Some(t("app.d")),
            moves_at_most,
        }))
    };
    let referrers = Securable::Referrers(t("app.d"), Default::default());
    assert!(has(
        &create(Some(5)),
        Right::Privilege("SELECT"),
        referrers.clone()
    ));
    // Negative: one allowed to move none refuses before the read.
    for none in [None, Some(0)] {
        let d = create(none);
        assert!(
            !has(&d, Right::Privilege("SELECT"), referrers.clone()),
            "{d:?}"
        );
    }
}

/// A conversion between numbering sources that count the same way reads
/// the old one's counter to continue past it (emit.rs `numbering`).
#[test]
fn a_conversion_counting_on_reads_the_old_counter() {
    let numbering = |from, to| {
        demands(&Change::Column(ColumnChange::AlterColumnNumbering {
            uid: Uid::generate(UidKind::Column),
            column: t("app.t").column("id"),
            ty: "integer".parse().unwrap(),
            from,
            to,
        }))
    };
    let sequence = |increment| {
        pbps_model::ValueSource::Sequence(pbps_model::OwnedSequence {
            increment,
            ..pbps_model::OwnedSequence::serial()
        })
    };
    let identity = || pbps_model::ValueSource::Identity(pbps_model::Identity::new(1, 1));
    // The old sequence's, which the change gives up: not the one it creates.
    let counter = Securable::Replaced(t("app.t").column("id"));
    let on = numbering(sequence(1), identity());
    assert!(
        has(&on, Right::Privilege("SELECT"), counter.clone()),
        "{on:?}"
    );
    // Negative: counting the other way, put on, or retuned in place.
    for other in [
        numbering(sequence(-1), identity()),
        numbering(pbps_model::ValueSource::None, identity()),
        numbering(sequence(1), sequence(2)),
    ] {
        assert!(
            !has(&other, Right::Privilege("SELECT"), counter.clone()),
            "{other:?}"
        );
    }
}

/// A rebuild's copy reads the source columns its recipe names and writes the
/// target columns it lists, as `copy_table_rows` emits them: a column it
/// drops is neither read nor asked. A copy that reads no column (every target
/// column added) reads any one, as PostgreSQL allows such a read.
#[test]
fn a_rebuild_copy_asks_the_columns_its_recipe_reads_and_writes() {
    let relation = |name: &str| pbps_model::RebuildRelation {
        uid: Uid::generate(UidKind::Table),
        name: t(name),
    };
    let column = |source: Option<&str>, target: &str| pbps_model::CopyColumn {
        source: source.map(|c| pbps_model::CopySource {
            column: t("app.old").column(c),
            ty: "integer".parse().unwrap(),
            collation: None,
        }),
        target: t("app.new").column(target),
        cast: "integer".parse().unwrap(),
        collation: None,
        stages: Vec::new(),
    };
    let copy = |columns| {
        demands(&Change::Partition(PartitionChange::CopyTableRows(
            Box::new(pbps_model::CopyTableRows {
                source: relation("app.old"),
                target: relation("app.new"),
                columns,
                source_partitions: Vec::new(),
                target_partitions: Vec::new(),
                max_rows: 10,
            }),
        )))
    };
    let d = copy(vec![column(Some("id"), "id"), column(None, "added")]);
    let set = |table: &str, cs: &[&str]| {
        Securable::Columns(t(table), cs.iter().map(|&c| c.into()).collect())
    };
    assert!(
        has(&d, Right::Privilege("SELECT"), set("app.old", &["id"])),
        "{d:?}"
    );
    assert!(
        has(
            &d,
            Right::Privilege("INSERT"),
            set("app.new", &["added", "id"])
        ),
        "{d:?}"
    );
    // Negative: neither whole table is asked.
    for (word, table) in [("SELECT", "app.old"), ("INSERT", "app.new")] {
        assert!(
            !has(&d, Right::Privilege(word), Securable::Relation(t(table))),
            "{d:?}"
        );
    }
    let none_read = copy(vec![column(None, "added")]);
    assert!(
        has(
            &none_read,
            Right::Privilege("SELECT"),
            Securable::AnyColumn(t("app.old"))
        ),
        "{none_read:?}"
    );
}

/// `LOCK TABLE ... ACCESS EXCLUSIVE` checks `UPDATE`, `DELETE` or `TRUNCATE`
/// on the table even for its owner (measured on 16 and 18): asked where the
/// emitter takes it, a change of numbering source and a detach that renames
/// its clones, by the emitter's own predicates.
#[test]
fn an_owner_s_lock_asks_one_of_the_rights_lock_table_checks() {
    let numbering = |from, to| {
        demands(&Change::Column(ColumnChange::AlterColumnNumbering {
            uid: Uid::generate(UidKind::Column),
            column: t("app.t").column("id"),
            ty: "integer".parse().unwrap(),
            from,
            to,
        }))
    };
    let identity = || pbps_model::ValueSource::Identity(pbps_model::Identity::new(1, 1));
    let lock = |table: &str| (Right::Privilege(LOCKS), Securable::Relation(t(table)));
    let locks = |d: &Demands, table: &str| {
        let (right, on) = lock(table);
        has(d, right, on)
    };
    let put_on = numbering(pbps_model::ValueSource::None, identity());
    assert!(locks(&put_on, "app.t"), "{put_on:?}");
    // Negative: a retune in place takes no lock.
    let retuned = numbering(identity(), identity());
    assert!(!locks(&retuned, "app.t"), "{retuned:?}");
    let detach = |name: Option<&str>| {
        demands(&Change::Partition(PartitionChange::DetachPartition {
            uid: Uid::generate(UidKind::Table),
            table: t("app.p_1"),
            parent: t("app.p"),
            names: vec![pbps_model::DetachedName {
                kind: pbps_model::DetachedKind::Index,
                parent: "p_idx".into(),
                name: name.map(Into::into),
            }],
            shape: Box::default(),
        }))
    };
    let renaming = detach(Some("p_1_idx"));
    assert!(locks(&renaming, "app.p"), "{renaming:?}");
    // Negative: a detach that renames nothing is one `ALTER TABLE`.
    let plain = detach(None);
    assert!(!locks(&plain, "app.p"), "{plain:?}");
}

/// The locks apply's guards take around a change's statements are asked of
/// the tables they lock, by the guards' own target functions (DEC-3443.2).
#[test]
fn apply_s_guards_ask_the_right_of_each_lock_they_take() {
    let lock = Right::Privilege(crate::lock::Mode::AccessExclusive.right());
    let row_lock = Right::Privilege(crate::lock::Mode::RowExclusive.right());
    // A drop requirement locks the parent it detaches from and the table.
    let mut guarded = pbps_dialect::Statement::new("DROP TABLE \"app\".\"t\";");
    guarded.drop_guard = Some(pbps_model::DropGuard {
        table_uid: Uid::generate(UidKind::Table),
        table: t("app.t"),
        detach_from: Some(t("app.p")),
        requirements: Default::default(),
    });
    let drop = Change::Table(TableChange::DropTable {
        uid: Uid::generate(UidKind::Table),
        name: t("app.t"),
        detach_from: Some(t("app.p")),
    });
    let d = super::demands(&drop, std::slice::from_ref(&guarded));
    for table in ["app.t", "app.p"] {
        assert!(
            has(&d, lock.clone(), Securable::Relation(t(table))),
            "{d:?}"
        );
    }
    assert!(has(
        &d,
        Right::Privilege("SELECT"),
        Securable::Relation(t("app.t"))
    ));
    // Negative: the drop with no requirement takes no lock.
    let bare = super::demands(&drop, &[pbps_dialect::Statement::new("DROP TABLE x;")]);
    assert!(!bare.needs.iter().any(|n| n.right == lock), "{bare:?}");
    // A row write's guard locks its table and the closure it reaches.
    let write = pbps_dialect::RowWrite {
        table: t("app.r"),
        operation: pbps_dialect::RowOperation::Delete,
    };
    let mut row = pbps_dialect::Statement::new("DO $$ $$;");
    row.row_write = Some(write.clone());
    let d = super::demands(&drop, std::slice::from_ref(&row));
    assert!(has(&d, row_lock.clone(), Securable::Relation(t("app.r"))));
    assert!(has(&d, row_lock.clone(), Securable::Reached(write)));
    // Negative: a rewrite-free statement locks nothing for the guard.
    assert!(!bare.needs.iter().any(|n| n.right == row_lock), "{bare:?}");
    // A rehearsed attach holds its parent and its table first.
    let attach = |rehearsal| {
        Change::Partition(PartitionChange::AttachPartition {
            uid: Uid::generate(UidKind::Table),
            table: t("app.c"),
            parent: t("app.p"),
            bound: pbps_model::PartitionBound::Default,
            key: Vec::new(),
            shape: Box::default(),
            rehearsal,
        })
    };
    let rehearsed = attach(Some(Box::new(pbps_model::adoption::AttachRehearsal {
        parent: Vec::new(),
        table: Vec::new(),
        kept: Default::default(),
    })));
    let mut pinned = pbps_dialect::Statement::new("ALTER TABLE x;");
    pinned.rehearsal_pin = Some(Box::new(rehearsed.clone()));
    let d = super::demands(&rehearsed, std::slice::from_ref(&pinned));
    for table in ["app.p", "app.c"] {
        assert!(
            has(&d, lock.clone(), Securable::Relation(t(table))),
            "{d:?}"
        );
    }
    // Negative: an attach with no rehearsal holds nothing.
    let plain = attach(None);
    let mut unpinned = pbps_dialect::Statement::new("ALTER TABLE x;");
    unpinned.rehearsal_pin = Some(Box::new(plain.clone()));
    let d = super::demands(&plain, std::slice::from_ref(&unpinned));
    assert!(!d.needs.iter().any(|n| n.right == lock), "{d:?}");
}

/// A drop that detaches the table first spends `DETACH PARTITION`, which
/// needs the parent's owner alone, and the drop, which the schema's owner may
/// run too (measured on 16 and 18: review round 4 finding 2 was wrong).
#[test]
fn a_drop_that_detaches_first_asks_the_parent_s_owner_and_the_drop() {
    let drop = demands(&Change::Table(TableChange::DropTable {
        uid: Uid::generate(UidKind::Table),
        name: t("app.t"),
        detach_from: Some(t("app.p")),
    }));
    assert!(has(
        &drop,
        Right::Ownership,
        Securable::Relation(t("app.p"))
    ));
    assert!(has(&drop, Right::Drop, Securable::Relation(t("app.t"))));
    // Negative: not the table's own owner, which the schema's owner need
    // not be.
    assert!(!has(
        &drop,
        Right::Ownership,
        Securable::Relation(t("app.t"))
    ));
}

/// A configuration's mapping names each dictionary qualified, and names the
/// configuration again after creating it: `USAGE` on both schemas, where the
/// creation alone needs `CREATE` only (measured).
#[test]
fn a_statement_naming_what_its_change_created_asks_usage_on_its_schema() {
    let name = pbps_model::SearchRef {
        kind: pbps_model::SearchKind::Config,
        name: "app.c".parse().unwrap(),
    };
    let config = |mappings: Vec<(&str, &str)>| pbps_model::SearchObject::Config {
        parser: "pg_catalog.default".parse().unwrap(),
        mappings: mappings
            .into_iter()
            .map(|(alias, dict)| (alias.to_owned(), vec![dict.parse().unwrap()]))
            .collect(),
    };
    let create = |definition: pbps_model::SearchObject| {
        let uid = Uid::generate(UidKind::Search);
        let statements = crate::search::create(&uid, &name, &definition).unwrap();
        let change = Change::Search(SearchChange::CreateSearch {
            uid,
            name: name.clone(),
            definition: Box::new(definition),
            unresolved: Vec::new(),
        });
        super::demands(&change, &statements)
    };
    let usage = |s: &str| Securable::Schema(s.to_owned());
    let mapped = create(config(vec![("asciiword", "d.words")]));
    assert!(
        has(&mapped, Right::Privilege("USAGE"), usage("app")),
        "{mapped:?}"
    );
    assert!(
        has(&mapped, Right::Privilege("USAGE"), usage("d")),
        "{mapped:?}"
    );
    // Negative: one statement creates and names it once, which `CREATE`
    // alone allows.
    let bare = create(config(Vec::new()));
    assert!(
        !has(&bare, Right::Privilege("USAGE"), usage("app")),
        "{bare:?}"
    );
    // An altered mapping names the dictionaries it maps to.
    let altered = super::demands(
        &Change::Search(SearchChange::AlterSearchMapping {
            uid: Uid::generate(UidKind::Search),
            name: name.clone(),
            before: Box::new(config(vec![("asciiword", "pg_catalog.simple")])),
            after: Box::new(config(vec![("asciiword", "e.words")])),
            opaque: Vec::new(),
        }),
        &[],
    );
    assert!(
        has(&altered, Right::Privilege("USAGE"), usage("e")),
        "{altered:?}"
    );
}

/// A rebuild's copy locks its source tree, and a retained expression's
/// table is locked `ACCESS SHARE` before the first statement.
#[test]
fn a_copy_window_and_a_retained_expression_ask_their_lock_s_right() {
    let retained = |table: &str| pbps_model::RetainedExpression {
        target: pbps_model::ExpressionTarget::Check {
            uid: Uid::generate(UidKind::Table),
            table: t(table),
            name: "c".into(),
        },
        before: "x".to_owned(),
        after: "y".to_owned(),
        anchors: Vec::new(),
    };
    let rename = |retained| {
        demands(&Change::TypeValue(TypeValueChange::RenameEnumValue {
            uid: Uid::generate(UidKind::Type),
            name: "app.mood".parse().unwrap(),
            from: "a".to_owned(),
            to: "b".to_owned(),
            ordinal: 0,
            retained,
            definition: Box::new(pbps_model::ManagedType::Enum { values: vec![] }),
        }))
    };
    // The copy locks its source tree `ACCESS EXCLUSIVE` (`rebuild::window`).
    let relation = |name: &str| pbps_model::RebuildRelation {
        uid: Uid::generate(UidKind::Table),
        name: t(name),
    };
    let copy = demands(&Change::Partition(PartitionChange::CopyTableRows(
        Box::new(pbps_model::CopyTableRows {
            source: relation("app.old"),
            target: relation("app.new"),
            columns: Vec::new(),
            source_partitions: Vec::new(),
            target_partitions: Vec::new(),
            max_rows: 10,
        }),
    )));
    let lock = Right::Privilege(crate::lock::Mode::AccessExclusive.right());
    assert!(
        has(&copy, lock.clone(), Securable::Relation(t("app.old"))),
        "{copy:?}"
    );
    // Negative: the target it creates is not locked.
    assert!(
        !has(&copy, lock, Securable::Relation(t("app.new"))),
        "{copy:?}"
    );
    let share = Right::Privilege(crate::lock::Mode::AccessShare.right());
    let d = rename(vec![retained("app.t")]);
    assert!(
        has(&d, share.clone(), Securable::Relation(t("app.t"))),
        "{d:?}"
    );
    // Negative: a rename that retains nothing locks nothing.
    let d = rename(Vec::new());
    assert!(!d.needs.iter().any(|n| n.right == share), "{d:?}");
}

/// The row statements read every recorded cell they compare: `SELECT` on
/// those columns and the key, and on no column they leave uncompared.
#[test]
fn a_row_statement_reads_the_key_and_each_cell_it_compares() {
    use pbps_model::{Cell, Value};
    let ty = |s: &str| -> pbps_model::ColumnType { s.parse().unwrap() };
    let delete = demands(&Change::Row(RowChange::DeleteRow {
        table: t("app.ref"),
        key_column: "id".into(),
        key: pbps_model::RowKey::from("1"),
        cause: pbps_model::change::DeleteCause::Undeclared,
        // `x` is typed and compared; `blob` has no recorded type and is
        // carried, not held.
        row: [
            ("x".into(), Cell::Value(Value::Int(1))),
            ("blob".into(), Cell::Value(Value::Int(2))),
        ]
        .into(),
        dropped: Default::default(),
        types: [("x".into(), ty("integer"))].into(),
        after_types: Default::default(),
        key_type: None,
    }));
    let set =
        |cs: &[&str]| Securable::Columns(t("app.ref"), cs.iter().map(|&c| c.into()).collect());
    assert!(
        has(&delete, Right::Privilege("SELECT"), set(&["id", "x"])),
        "{delete:?}"
    );
    // Negative: not the key alone.
    assert!(
        !has(&delete, Right::Privilege("SELECT"), set(&["id"])),
        "{delete:?}"
    );
    // An insert holds what it leaves to the table, but not a default that
    // has to run.
    let mut row = pbps_model::Row::default();
    row.0.insert("label".into(), Value::Text("a".into()));
    let insert = demands(&Change::Row(RowChange::InsertRow {
        table: t("app.ref"),
        key_column: "id".into(),
        identity_key: false,
        key: pbps_model::RowKey::from("1"),
        row,
        defaults: [
            ("rank".into(), "(0)".to_owned()),
            ("at".into(), "now()".to_owned()),
        ]
        .into(),
        types: [
            ("label".into(), ty("text")),
            ("rank".into(), ty("integer")),
            ("note".into(), ty("text")),
            ("at".into(), ty("timestamptz")),
        ]
        .into(),
    }));
    assert!(
        has(
            &insert,
            Right::Privilege("SELECT"),
            set(&["id", "label", "note", "rank"])
        ),
        "{insert:?}"
    );
}

/// An insert names the columns `row_write` lists, as the emitter stamps its
/// statement, and asks `nextval`'s right of the sequences the DEFAULTs of
/// the others call (DEC-3443.2). A table made with a `serial` column reports
/// it for a later insert; an identity's sequence is the engine's to call.
#[test]
fn an_insert_asks_nextval_of_what_the_defaults_it_leaves_out_call() {
    use pbps_dialect::{RowOperation, RowWrite};
    let mut row = pbps_model::Row::default();
    row.0
        .insert("label".into(), pbps_model::Value::Text("a".into()));
    let insert = Change::Row(RowChange::InsertRow {
        table: t("app.ref"),
        key_column: "id".into(),
        identity_key: false,
        key: pbps_model::RowKey::from("1"),
        row,
        defaults: Default::default(),
        types: Default::default(),
    });
    let statements = crate::Postgres::new()
        .fixture_emit(&insert, pbps_model::Strategy::default())
        .expect("emit");
    let stamped = (statements.iter())
        .find_map(|s| s.row_write.clone())
        .expect("a row write");
    let named: std::collections::BTreeSet<pbps_model::ColumnName> =
        ["id".into(), "label".into()].into();
    assert_eq!(
        stamped,
        RowWrite {
            table: t("app.ref"),
            operation: RowOperation::Insert {
                columns: named.clone()
            },
        }
    );
    let d = demands(&insert);
    let nextval = Right::Privilege(NEXTVAL);
    assert!(
        has(&d, nextval.clone(), Securable::Numbered(stamped)),
        "{d:?}"
    );
    let columns = Securable::Columns(t("app.ref"), named);
    assert!(has(&d, Right::Privilege("INSERT"), columns), "{d:?}");
    // Negative: a delete calls no DEFAULT.
    let delete = demands(&Change::Row(RowChange::DeleteRow {
        table: t("app.ref"),
        key_column: "id".into(),
        key: pbps_model::RowKey::from("1"),
        cause: pbps_model::change::DeleteCause::Undeclared,
        row: Default::default(),
        dropped: Default::default(),
        types: Default::default(),
        after_types: Default::default(),
        key_type: None,
    }));
    assert!(
        !delete.needs.iter().any(|n| n.right == nextval),
        "{delete:?}"
    );
    let column = |source| {
        let mut column = pbps_model::Column::new("integer".parse().unwrap());
        column.value_source = source;
        column
    };
    let mut table = pbps_model::Table::default();
    let serial = pbps_model::ValueSource::Sequence(pbps_model::OwnedSequence::serial());
    let identity = pbps_model::ValueSource::Identity(pbps_model::Identity::new(1, 1));
    table.columns.insert("n".into(), column(serial));
    table.columns.insert("s".into(), column(identity));
    table
        .columns
        .insert("k".into(), column(pbps_model::ValueSource::None));
    let created = demands(&Change::Table(TableChange::CreateTable {
        uid: Uid::generate(UidKind::Table),
        name: t("app.n"),
        table: Box::new(table),
        beside_default: None,
        moves_at_most: None,
    }));
    // Negative: neither the identity nor the plain column.
    assert_eq!(created.serials, vec![t("app.n").column("n")]);
}

/// `DETACH PARTITION` alone needs the parent's owner (measured on 16 and
/// 18); renaming the clones it leaves alters the partition too. Named
/// qualified, the partition needs its schema's `USAGE` either way.
#[test]
fn a_plain_detach_asks_the_parent_s_owner_and_the_partition_s_schema() {
    let detach = |names| {
        demands(&Change::Partition(PartitionChange::DetachPartition {
            uid: Uid::generate(UidKind::Table),
            table: t("other.c"),
            parent: t("app.p"),
            names,
            shape: Box::default(),
        }))
    };
    let plain = detach(Vec::new());
    assert!(has(
        &plain,
        Right::Ownership,
        Securable::Relation(t("app.p"))
    ));
    let usage = Securable::Schema("other".into());
    assert!(
        has(&plain, Right::Privilege("USAGE"), usage.clone()),
        "{plain:?}"
    );
    // Negative: not the partition's owner.
    assert!(
        !has(&plain, Right::Ownership, Securable::Relation(t("other.c"))),
        "{plain:?}"
    );
    let renaming = detach(vec![pbps_model::DetachedName {
        kind: pbps_model::DetachedKind::Index,
        parent: "p_ix".into(),
        name: Some("c_ix".into()),
    }]);
    assert!(
        has(
            &renaming,
            Right::Ownership,
            Securable::Relation(t("other.c"))
        ),
        "{renaming:?}"
    );
    assert!(has(&renaming, Right::Privilege("USAGE"), usage));
}

/// `CREATE FUNCTION`'s validator checks `EXECUTE` on the routine it has
/// just made (measured on 16 and 18): asked of what the plan creates, which
/// the default ACL answers.
#[test]
fn a_created_routine_spends_execute_on_itself() {
    let id: ModuleId = "app.f(integer)".parse().unwrap();
    let ModuleId::Routine(routine) = &id else {
        panic!("a routine id");
    };
    let made = demands(&Change::Module(ModuleChange::CreateModule {
        id: id.clone(),
        module: Box::new(pbps_model::Module {
            kind: pbps_model::ModuleKind::Function,
            description: None,
            definition: "(a integer) RETURNS int".to_owned(),
            options: Default::default(),
        }),
    }));
    let on = Securable::Routine(routine.clone());
    assert!(
        has(&made, Right::Privilege("EXECUTE"), on.clone()),
        "{made:?}"
    );
    assert!(made.creates.contains(&on), "{made:?}");
    // Negative: a dropped one spends its drop, not its execution.
    let gone = demands(&Change::Module(ModuleChange::DropModule {
        id,
        kind: pbps_model::ModuleKind::Function,
    }));
    assert!(!has(&gone, Right::Privilege("EXECUTE"), on), "{gone:?}");
}

/// What a numbering change's statements do, and what it asks, agree: each
/// `OWNER TO` the emitter writes is the authority to give a sequence to the
/// table's owner, each `setval` is `UPDATE` on the sequence the change
/// creates, and a counter read of the old sequence is `SELECT` on the one
/// the change gives up, which is not the one it creates (DEC-3443.2). A serial
/// added to a table spends the new sequence on the rows it backfills.
#[test]
fn what_numbering_statements_do_is_what_they_ask() {
    use pbps_model::ValueSource as V;
    let serial = || V::Sequence(pbps_model::OwnedSequence::serial());
    let identity = || V::Identity(pbps_model::Identity::new(1, 1));
    let column = t("app.t").column("n");
    let numbering = |from: V, to: V| {
        Change::Column(ColumnChange::AlterColumnNumbering {
            uid: Uid::generate(UidKind::Column),
            column: column.clone(),
            ty: "integer".parse().unwrap(),
            from,
            to,
        })
    };
    let added = |source: V| {
        let mut spec = pbps_model::Column::new("integer".parse().unwrap());
        spec.value_source = source;
        Change::Column(ColumnChange::AddColumn {
            uid: Uid::generate(UidKind::Column),
            table: t("app.t"),
            name: "n".into(),
            column: Box::new(spec),
        })
    };
    let new = Securable::Grant(GrantTarget::Sequence(column.clone()));
    let old = Securable::Replaced(column.clone());
    let table = Securable::Relation(t("app.t"));
    let cases = [
        // (change, owner transferred, setval of the new sequence, old read,
        // backfill)
        (numbering(V::None, serial()), true, true, false, false),
        (numbering(V::None, identity()), false, true, false, false),
        (numbering(serial(), identity()), false, true, true, false),
        (numbering(identity(), serial()), true, true, true, false),
        (
            numbering(V::Default("1".to_owned()), serial()),
            true,
            true,
            false,
            false,
        ),
        // A retune moves nothing, and gives nothing away.
        (numbering(serial(), serial()), false, false, false, false),
        (
            numbering(identity(), identity()),
            false,
            false,
            false,
            false,
        ),
        (added(serial()), true, false, false, true),
        (added(identity()), false, false, false, false),
        (added(V::None), false, false, false, false),
    ];
    for (change, owner, setval, read, backfill) in cases {
        let sql: String = (crate::Postgres::new()
            .fixture_emit(&change, pbps_model::Strategy::default()))
        .expect("emit")
        .iter()
        .map(|s| s.sql.clone())
        .collect();
        let d = demands(&change);
        let context = format!("{change:?}\n{sql}\n{d:?}");
        assert_eq!(sql.contains("OWNER TO"), owner, "{context}");
        assert_eq!(
            has(&d, Right::GiveToOwner, table.clone()),
            owner,
            "{context}"
        );
        assert_eq!(sql.contains("pg_catalog.setval"), setval, "{context}");
        assert_eq!(
            has(&d, Right::Privilege("UPDATE"), new.clone()),
            setval,
            "{context}"
        );
        assert_eq!(sql.contains("last_value"), read, "{context}");
        assert_eq!(
            has(&d, Right::Privilege("SELECT"), old.clone()),
            read,
            "{context}"
        );
        // The old counter is never asked of the sequence the change creates.
        assert!(
            !has(&d, Right::Privilege("SELECT"), new.clone()),
            "{context}"
        );
        assert_eq!(
            has(&d, Right::Privilege(NEXTVAL), new.clone()),
            backfill,
            "{context}"
        );
    }
}

/// A rename within its schema asks `CREATE` there for every kind the engine
/// refuses without it, and for none it accepts (measured on 16 and 18,
/// DEC-3443.3). A table and a text search object were asked only when they
/// moved schema.
#[test]
fn a_rename_asks_create_on_its_schema_exactly_where_the_engine_does() {
    let create = |schema: &str| (Right::Privilege("CREATE"), Securable::Schema(schema.into()));
    let asks = |d: &Demands, schema: &str| {
        let (right, on) = create(schema);
        has(d, right, on)
    };
    // A table, renamed or moved: the schema it ends in.
    let table = |from: &str, to: &str| {
        demands(&Change::Table(TableChange::RenameTable {
            uid: Uid::generate(UidKind::Table),
            from: t(from),
            to: t(to),
            defaults: Vec::new(),
        }))
    };
    assert!(asks(&table("app.a", "app.b"), "app"));
    assert!(asks(&table("app.a", "other.a"), "other"));
    // A text search configuration and a dictionary, within the schema.
    for (kind, from, to) in [
        ("config", "app.docs", "app.articles"),
        ("dictionary", "app.words", "app.terms"),
    ] {
        let definition: pbps_model::SearchObject = if kind == "dictionary" {
            pbps_model::SearchObject::Dictionary {
                template: "pg_catalog.simple".parse().unwrap(),
                options: Default::default(),
            }
        } else {
            pbps_model::SearchObject::Config {
                parser: "pg_catalog.default".parse().unwrap(),
                mappings: Default::default(),
            }
        };
        let rename = demands(&Change::Search(pbps_model::SearchChange::RenameSearch {
            uid: "s_aaaaaa".parse().unwrap(),
            from: format!("{kind} {from}").parse().unwrap(),
            to: format!("{kind} {to}").parse().unwrap(),
            definition: Box::new(definition),
        }));
        assert!(asks(&rename, "app"), "{kind}: {rename:?}");
    }
    // Negative: a type's rename within its schema, a column's, an enum
    // value's check ownership alone.
    let ty = |name: &str| pbps_model::TypeRef::new("app", name).unwrap();
    let retype = demands(&Change::Type(pbps_model::TypeChange::RenameType {
        uid: Uid::generate(UidKind::Type),
        from: ty("e"),
        to: ty("e2"),
        definition: Box::new(pbps_model::ManagedType::Enum {
            values: vec!["a".into()],
        }),
    }));
    assert!(!asks(&retype, "app"), "{retype:?}");
    let column = demands(&Change::Column(ColumnChange::RenameColumn {
        uid: Uid::generate(UidKind::Column),
        table: t("app.t"),
        from: "c".into(),
        to: "c2".into(),
        table_was: None,
    }));
    assert!(!asks(&column, "app"), "{column:?}");
}

/// The two renames a numbering change and a detach make inside their own
/// statement: an owned sequence named afresh, and an index clone, ask
/// `CREATE` on the schema; a constraint clone's rename and an unchanged name
/// ask none.
#[test]
fn a_sequence_and_an_index_clone_renamed_by_a_change_ask_create_on_their_schema() {
    let create = |d: &Demands, schema: &str| {
        has(
            d,
            Right::Privilege("CREATE"),
            Securable::Schema(schema.into()),
        )
    };
    let sequence = |name: Option<&str>| {
        pbps_model::ValueSource::Sequence(pbps_model::OwnedSequence {
            name: name.map(str::to_owned),
            ..pbps_model::OwnedSequence::serial()
        })
    };
    let retune = |from, to| {
        demands(&Change::Column(ColumnChange::AlterColumnNumbering {
            uid: Uid::generate(UidKind::Column),
            column: t("app.t").column("id"),
            ty: "integer".parse().unwrap(),
            from,
            to,
        }))
    };
    let renamed = retune(sequence(Some("a")), sequence(Some("b")));
    assert!(create(&renamed, "app"), "{renamed:?}");
    // Asked only while the sequence has another name than the new one.
    assert_eq!(
        renamings(&renamed),
        [&pbps_db::doctor::Renaming::Sequence {
            column: t("app.t").column("id"),
            to: "b".into()
        }]
    );
    // Negative: the same name, a name the base did not know, no name.
    for (from, to) in [
        (sequence(Some("a")), sequence(Some("a"))),
        (sequence(None), sequence(Some("b"))),
        (sequence(Some("a")), sequence(None)),
    ] {
        let kept = retune(from, to);
        assert!(!create(&kept, "app"), "{kept:?}");
    }
    let detach = |kind, name: Option<&str>| {
        demands(&Change::Partition(PartitionChange::DetachPartition {
            uid: Uid::generate(UidKind::Table),
            table: t("other.c"),
            parent: t("app.p"),
            names: vec![pbps_model::DetachedName {
                kind,
                parent: "p_ix".into(),
                name: name.map(Into::into),
            }],
            shape: Box::default(),
        }))
    };
    let index = detach(pbps_model::DetachedKind::Index, Some("c_ix"));
    assert!(create(&index, "other"), "{index:?}");
    // Asked only while the clone of the parent's index has another name.
    // The partition's ownership is spent by the same rename, so it carries
    // the same guard; the parent's lock does not.
    let clone = pbps_db::doctor::Renaming::IndexClone {
        partition: t("other.c"),
        parent: t("app.p"),
        index: "p_ix".into(),
        to: "c_ix".into(),
    };
    assert_eq!(renamings(&index), [&clone, &clone]);
    let guarded: Vec<(&Right, bool)> = (index.needs.iter())
        .map(|n| (&n.right, n.renaming.is_some()))
        .collect();
    assert!(guarded.contains(&(&Right::Ownership, true)), "{index:?}");
    assert!(
        index
            .needs
            .iter()
            .any(|n| n.right == Right::Privilege(LOCKS) && n.renaming.is_none()),
        "{index:?}"
    );
    // A constraint clone's rename is not resolved, so its ownership stays
    // unguarded; and an index clone that keeps its name asks nothing.
    let key = detach(pbps_model::DetachedKind::Unique, Some("c_key"));
    let owns = |d: &Demands| {
        (d.needs.iter())
            .any(|n| n.right == Right::Ownership && n.on == Securable::Relation(t("other.c")))
    };
    assert!(owns(&key) && renamings(&key).is_empty(), "{key:?}");
    assert!(!owns(&detach(pbps_model::DetachedKind::Index, None)));
    for other in [
        detach(pbps_model::DetachedKind::Unique, Some("c_key")),
        detach(pbps_model::DetachedKind::Index, None),
    ] {
        assert!(!create(&other, "other"), "{other:?}");
    }
}

/// Every schema an emitted statement names an object in, as `"schema"."name"`.
fn qualified_schemas(sql: &str) -> BTreeSet<String> {
    let chars: Vec<char> = sql.chars().collect();
    let mut found = BTreeSet::new();
    let (mut i, mut in_text) = (0, false);
    while i < chars.len() {
        match chars[i] {
            '\'' => in_text = !in_text,
            '"' if !in_text => {
                let mut ident = String::new();
                i += 1;
                while i < chars.len() {
                    if chars[i] == '"' {
                        if chars.get(i + 1) == Some(&'"') {
                            ident.push('"');
                            i += 2;
                            continue;
                        }
                        break;
                    }
                    ident.push(chars[i]);
                    i += 1;
                }
                if chars.get(i + 1) == Some(&'.') && chars.get(i + 2) == Some(&'"') {
                    found.insert(ident);
                }
            }
            _ => {}
        }
        i += 1;
    }
    found
}

/// A statement that names an object in a schema needs `USAGE` there, so the
/// demands of a change carry `USAGE` on every schema its emitted statements
/// name an object in: swept over the changes whose statements name schemas
/// the demand's own securables do not (DEC-3443.4). `pg_catalog` is
/// everyone's.
#[test]
fn every_schema_an_emitted_statement_names_an_object_in_is_asked_usage() {
    use crate::Postgres;
    use pbps_model::{EnumRebuildStep as Step, ManagedType};
    let pg = Postgres::new();
    let uid: Uid = "y_000001".parse().unwrap();
    let enum_type = || {
        Box::new(ManagedType::Enum {
            values: vec!["a".into()],
        })
    };
    let ty = |schema: &str, name: &str| pbps_model::TypeRef::new(schema, name).unwrap();
    let changes = vec![
        (
            "table moved and renamed",
            Change::Table(TableChange::RenameTable {
                uid: Uid::generate(UidKind::Table),
                from: t("old.t"),
                to: t("new.u"),
                defaults: Vec::new(),
            }),
        ),
        (
            "table moved",
            Change::Table(TableChange::RenameTable {
                uid: Uid::generate(UidKind::Table),
                from: t("old.t"),
                to: t("new.t"),
                defaults: Vec::new(),
            }),
        ),
        (
            "type moved and renamed",
            Change::Type(pbps_model::TypeChange::RenameType {
                uid: uid.clone(),
                from: ty("old", "e"),
                to: ty("new", "f"),
                definition: enum_type(),
            }),
        ),
        (
            "detach renaming clones",
            Change::Partition(PartitionChange::DetachPartition {
                uid: Uid::generate(UidKind::Table),
                table: t("other.c"),
                parent: t("app.p"),
                names: vec![
                    pbps_model::DetachedName {
                        kind: pbps_model::DetachedKind::Index,
                        parent: "p_ix".into(),
                        name: Some("c_ix".into()),
                    },
                    pbps_model::DetachedName {
                        kind: pbps_model::DetachedKind::Unique,
                        parent: "p_key".into(),
                        name: Some("c_key".into()),
                    },
                ],
                shape: Box::default(),
            }),
        ),
        (
            "owned sequence renamed",
            Change::Column(ColumnChange::AlterColumnNumbering {
                uid: Uid::generate(UidKind::Column),
                column: t("app.t").column("id"),
                ty: "integer".parse().unwrap(),
                from: pbps_model::ValueSource::Sequence(pbps_model::OwnedSequence {
                    name: Some("a".into()),
                    ..pbps_model::OwnedSequence::serial()
                }),
                to: pbps_model::ValueSource::Sequence(pbps_model::OwnedSequence {
                    name: Some("b".into()),
                    ..pbps_model::OwnedSequence::serial()
                }),
            }),
        ),
        (
            "search renamed",
            Change::Search(pbps_model::SearchChange::RenameSearch {
                uid: "s_aaaaaa".parse().unwrap(),
                from: "dictionary app.words".parse().unwrap(),
                to: "dictionary app.terms".parse().unwrap(),
                definition: Box::new(pbps_model::SearchObject::Dictionary {
                    template: "pg_catalog.simple".parse().unwrap(),
                    options: Default::default(),
                }),
            }),
        ),
        (
            "enum rebuild swap",
            Change::TypeValue(TypeValueChange::EnumRebuild {
                uid: uid.clone(),
                name: ty("old", "e"),
                tmp: ty("old", "tmp"),
                step: Step::Swap {
                    definition: enum_type(),
                    comment: None,
                    depth: 0,
                    over: None,
                },
            }),
        ),
    ];
    for (shape, change) in changes {
        let statements = super::super::emit(&pg, &change, pbps_model::Strategy::default())
            .unwrap_or_else(|e| panic!("{shape}: {e:?}"));
        let d = super::demands(&change, &statements);
        for schema in statements
            .iter()
            .flat_map(|s| qualified_schemas(&s.sql))
            .filter(|schema| schema != "pg_catalog")
        {
            assert!(
                has(
                    &d,
                    Right::Privilege("USAGE"),
                    Securable::Schema(schema.clone())
                ),
                "{shape}: no USAGE on {schema}: {d:?}\n{:?}",
                statements.iter().map(|s| &s.sql).collect::<Vec<_>>()
            );
        }
    }
}

/// The destination schema of a move is asked `USAGE` only where the change
/// also renames, read from the change and not from the SQL text: a schema
/// named `old"dst` holds `"dst".` inside its quoted spelling.
#[test]
fn a_destination_usage_follows_the_change_and_not_the_sql_text() {
    let pg = crate::Postgres::new();
    let asks = |d: &Demands| {
        has(
            d,
            Right::Privilege("USAGE"),
            Securable::Schema("dst".into()),
        )
    };
    let ty = |schema: &str, name: &str| pbps_model::TypeRef::new(schema, name).unwrap();
    let table = |name: &str| {
        Change::Table(TableChange::RenameTable {
            uid: Uid::generate(UidKind::Table),
            from: ObjectName::new("old\"dst", "t"),
            to: ObjectName::new("dst", name),
            defaults: Vec::new(),
        })
    };
    let r#type = |name: &str| {
        Change::Type(pbps_model::TypeChange::RenameType {
            uid: Uid::generate(UidKind::Type),
            from: ty("old\"dst", "e"),
            to: ty("dst", name),
            definition: Box::new(pbps_model::ManagedType::Enum {
                values: vec!["a".into()],
            }),
        })
    };
    let changes = [
        ("table moved and renamed", true, table("u")),
        ("table moved", false, table("t")),
        ("type moved and renamed", true, r#type("f")),
        ("type moved", false, r#type("e")),
    ];
    for (shape, renamed, change) in changes {
        let statements = super::super::emit(&pg, &change, pbps_model::Strategy::default())
            .unwrap_or_else(|e| panic!("{shape}: {e:?}"));
        let d = super::demands(&change, &statements);
        assert_eq!(asks(&d), renamed, "{shape}: {d:?}");
        // The change alone says it, whatever the statements are.
        assert_eq!(asks(&super::demands(&change, &[])), renamed, "{shape}");
    }
}

/// A loosened `NOT NULL` on a parent with external partitions asks for the
/// partitions the cleanup names; none of the other forms does.
#[test]
fn a_loosening_through_external_partitions_asks_for_the_partitions_it_clears() {
    let children = Securable::Children(t("app.p"), "id".into());
    let nullability = |to_nullable, through| {
        demands(&Change::Column(ColumnChange::AlterColumnNullability {
            uid: Uid::generate(UidKind::Column),
            column: t("app.p").column("id"),
            ty: "integer".parse().unwrap(),
            to_nullable,
            through_external_partitions: through,
            collation: None,
        }))
    };
    assert!(has(
        &nullability(true, true),
        Right::Ownership,
        children.clone()
    ));
    // Negative: tightening, and a parent without external partitions.
    assert!(!has(
        &nullability(false, true),
        Right::Ownership,
        children.clone()
    ));
    assert!(!has(
        &nullability(true, false),
        Right::Ownership,
        children.clone()
    ));
    let retype = |from_nullable, to_nullable, through| {
        demands(&Change::Column(ColumnChange::AlterColumnType {
            uid: Uid::generate(UidKind::Column),
            column: t("app.p").column("id"),
            from: "integer".parse().unwrap(),
            to: "bigint".parse().unwrap(),
            from_nullable,
            to_nullable,
            from_collation: None,
            to_collation: None,
            through_external_partitions: through,
            using: None,
        }))
    };
    assert!(has(
        &retype(false, true, true),
        Right::Ownership,
        children.clone()
    ));
    assert!(!has(
        &retype(true, true, true),
        Right::Ownership,
        children.clone()
    ));
    assert!(!has(
        &retype(false, false, true),
        Right::Ownership,
        children.clone()
    ));
    assert!(!has(
        &retype(false, true, false),
        Right::Ownership,
        children
    ));
}
