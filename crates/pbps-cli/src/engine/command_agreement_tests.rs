//! The profile's early refusals and an engine's feature declaration say the same
//! about the commands that name a capability both of them know (#3213).
//!
//! `Profile::unsupported_command` refuses a command or flag before anything is
//! read; `Features` says which optional capabilities the engine implements. A
//! command whose variant names such a capability must be refused exactly where
//! the capability is absent, or a user is refused by one and let through by the
//! other. This is the same question as `support_agreement_tests.rs` asks of the
//! support table, asked of the profile.
//!
//! **Where they disagree today, the disagreement is named** ([`EXCUSED`]), each
//! with what the user gets after the profile lets the command through. An excuse
//! for a pair that agrees fails, so one cannot outlive the skew it excuses.

use pbps_config::DialectName;

use super::CommandFeature;
use super::features::{
    Features, cluster_roles, database_principals, declared_types, extensions, table_rebuilds,
};

/// What the declaration says of the capability a command variant needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Declared {
    /// A module declares it: present or not.
    Held(bool),
    /// No module is this command's capability, and why.
    Unmapped(&'static str),
}

/// The one place a variant is mapped to the module that declares its capability.
/// **One `match` with no wildcard arm**: a new `CommandFeature` does not compile
/// until it is mapped or listed with its reason.
fn declared<E: Features>(feature: CommandFeature) -> Declared {
    match feature {
        // Roles are the cluster's on PostgreSQL and the database's on SQL Server:
        // one command word for both, as the support table has one key.
        CommandFeature::Roles => Declared::Held(
            cluster_roles::is_present::<E>() || database_principals::is_present::<E>(),
        ),
        CommandFeature::Extensions => Declared::Held(extensions::is_present::<E>()),
        CommandFeature::DeclaredTypes => Declared::Held(declared_types::is_present::<E>()),
        CommandFeature::TableRebuild => Declared::Held(table_rebuilds::is_present::<E>()),
        CommandFeature::Resolver => Declared::Unmapped(
            "an engine's resolver is `PlanningDialect::Resolver`, not a `Features` module",
        ),
        CommandFeature::TargetAssertions => {
            Declared::Unmapped("plan target assertions are declared by no feature module")
        }
        CommandFeature::DevPreview => Declared::Unmapped(
            "no module is `--dev` preview: `rehearsal_replay` holds a deployment to a recorded \
             rehearsal, a different capability",
        ),
        CommandFeature::TextSearch => Declared::Unmapped(
            "`text_search_hints` lists what stands on a text search object a plan alters in \
             place, which is not the capability of the text search commands",
        ),
        CommandFeature::ExclusionConstraints => {
            Declared::Unmapped("exclusion constraints are declared by no feature module")
        }
        CommandFeature::Partitions => Declared::Unmapped(
            "`partition_maintenance` reads the catalog of the tool that maintains a parent, which \
             is not the capability of extending a series, moving rows or naming an external parent",
        ),
        CommandFeature::ManagedData => Declared::Unmapped(
            "managed reference data is declared by no feature module (`data_triggers` is about \
             the triggers its writes can fire)",
        ),
        CommandFeature::DatabaseCreate => {
            Declared::Unmapped("creating a database is declared by no feature module")
        }
    }
}

/// Every variant, in the order [`position`] numbers them.
const ALL: [CommandFeature; 12] = [
    CommandFeature::Resolver,
    CommandFeature::TargetAssertions,
    CommandFeature::DevPreview,
    CommandFeature::Roles,
    CommandFeature::Extensions,
    CommandFeature::TextSearch,
    CommandFeature::ExclusionConstraints,
    CommandFeature::Partitions,
    CommandFeature::DeclaredTypes,
    CommandFeature::ManagedData,
    CommandFeature::TableRebuild,
    CommandFeature::DatabaseCreate,
];

/// Where `feature` stands in [`ALL`]: an exhaustive match, so a new variant must
/// be given a place here, and the test below holds [`ALL`] to it.
fn position(feature: CommandFeature) -> usize {
    match feature {
        CommandFeature::Resolver => 0,
        CommandFeature::TargetAssertions => 1,
        CommandFeature::DevPreview => 2,
        CommandFeature::Roles => 3,
        CommandFeature::Extensions => 4,
        CommandFeature::TextSearch => 5,
        CommandFeature::ExclusionConstraints => 6,
        CommandFeature::Partitions => 7,
        CommandFeature::DeclaredTypes => 8,
        CommandFeature::ManagedData => 9,
        CommandFeature::TableRebuild => 10,
        CommandFeature::DatabaseCreate => 11,
    }
}

/// One pair to compare: what the profile does with a command on an engine, and
/// what that engine's declaration holds.
struct Row {
    dialect: DialectName,
    /// The engine's display name, as every refusal names it.
    engine: &'static str,
    feature: CommandFeature,
    /// The profile refuses the command.
    refused: bool,
    declared: Declared,
}

/// A disagreement that is known, and what the user gets because of it.
struct Excuse {
    dialect: DialectName,
    feature: CommandFeature,
    reason: &'static str,
}

/// Generic over the engine, so a dialect joins the loop without a line.
fn row_of<E: Features>(_: &E, dialect: DialectName, feature: CommandFeature) -> Row {
    let driver = crate::db::driver_for(dialect);
    Row {
        dialect,
        engine: E::NAME,
        feature,
        refused: crate::engine::unsupported_command_feature(driver, feature).is_some(),
        declared: declared::<E>(feature),
    }
}

/// One message for each pair that disagrees without an excuse, and for each excuse
/// that no longer excuses a disagreement, naming the engine and the variant.
fn disagreements(rows: &[Row], excused: &[Excuse]) -> Vec<String> {
    let excuse = |row: &Row| {
        excused
            .iter()
            .find(|e| e.dialect == row.dialect && e.feature == row.feature)
    };
    let mut messages = Vec::new();
    for row in rows {
        let (engine, feature) = (row.engine, row.feature);
        let excuse = excuse(row);
        match (row.declared, excuse) {
            (Declared::Unmapped(_), None) => {}
            (Declared::Unmapped(_), Some(_)) => messages.push(format!(
                "{engine}: {feature:?} has no module, so there is no disagreement to excuse"
            )),
            (Declared::Held(held), excuse) => {
                // Refused exactly when the capability is absent.
                let agree = row.refused == !held;
                match (agree, excuse) {
                    (true, None) | (false, Some(_)) => {}
                    (true, Some(_)) => messages.push(format!(
                        "{engine}: {feature:?} is excused as a disagreement but the profile and \
                         the declaration agree: remove the excuse"
                    )),
                    (false, None) => messages.push(format!(
                        "{engine}: {feature:?}: the profile {} the command but the declaration {} \
                         the feature",
                        if row.refused {
                            "refuses"
                        } else {
                            "lets through"
                        },
                        if held { "holds" } else { "does not hold" },
                    )),
                }
            }
        }
    }
    for e in excused {
        if !rows
            .iter()
            .any(|row| row.dialect == e.dialect && row.feature == e.feature)
        {
            messages.push(format!(
                "{}: {:?} is excused but is not compared",
                e.dialect.as_str(),
                e.feature
            ));
        }
    }
    messages
}

/// SQL Server's disagreements, each written from what a user of it gets after the
/// profile lets the command through (measured with `pbps` 2026-12-11 on a
/// `dialect: mssql` project; the lines are the places that say it). None is a
/// wrong result.
const EXCUSED: [Excuse; 3] = [
    Excuse {
        dialect: DialectName::Mssql,
        feature: CommandFeature::Extensions,
        reason: "`drop-extension` is let through and ends as an intent that matches nothing, \
                 `UnusedIntent` in `pbps-diff/src/identity.rs` (nothing is recorded, exit 2); \
                 `pull --extension x` is let through and, once the database is read, is refused \
                 because the extension is not installed, `adopt::select_extensions` (read, not \
                 run: it needs a SQL Server)",
    },
    Excuse {
        dialect: DialectName::Mssql,
        feature: CommandFeature::DeclaredTypes,
        reason: "`rename-type` and `drop-type` are let through and end as an intent that matches \
                 nothing, `UnusedIntent` in `pbps-diff/src/identity.rs` (nothing is recorded, exit 2); \
                 a declared type is refused at planning, naming the engine, by \
                 `declared_types::Mssql` (its module comment; not run)",
    },
    Excuse {
        dialect: DialectName::Mssql,
        feature: CommandFeature::TableRebuild,
        reason: "`rebuild-table` is let through and refused by the command itself, `main.rs` \
                 `cmd_rebuild_table`: `rebuild-table is only supported for PostgreSQL` (exit 1); \
                 `rebuild-table --withdraw` is let through, is an offline edit of the identity \
                 file that no engine owns, and says what PostgreSQL says, `no rebuild is \
                 recorded for it`, from `rebuild::withdraw` in `pbps-diff/src/rebuild.rs`, which \
                 is true because SQL Server cannot record one",
    },
];

fn rows() -> Vec<Row> {
    let mut rows = Vec::new();
    for &dialect in DialectName::ALL {
        for feature in ALL {
            rows.push(pbps_cli::with_plan_dialect!(
                crate::dialect_for(dialect),
                |engine| { row_of(&engine, dialect, feature) }
            ));
        }
    }
    rows
}

#[test]
fn the_profile_and_the_declaration_agree_except_where_the_disagreement_is_named() {
    let rows = rows();
    let skew = disagreements(&rows, &EXCUSED);
    assert!(skew.is_empty(), "{}", skew.join("\n"));
    // The loop must not be vacuous: every dialect, every variant.
    assert_eq!(rows.len(), DialectName::ALL.len() * ALL.len());
    for dialect in DialectName::ALL {
        assert!(rows.iter().any(|row| row.dialect == *dialect));
    }
    assert!(
        rows.iter()
            .any(|row| matches!(row.declared, Declared::Held(_))),
        "no variant is mapped"
    );
}

#[test]
fn every_excuse_says_what_the_user_gets() {
    for excuse in &EXCUSED {
        assert!(
            excuse.reason.trim().len() > 40,
            "{:?}: an excuse needs its reason",
            excuse.feature
        );
    }
}

#[test]
fn the_variants_list_is_every_variant_once_in_the_order_of_position() {
    for (at, feature) in ALL.iter().enumerate() {
        assert_eq!(position(*feature), at, "{feature:?}");
    }
}

#[test]
fn the_real_pairs_disagree_for_sql_server_only_where_they_are_excused() {
    // Negative: with no excuse the three disagreements of SQL Server are found,
    // each naming the engine and the variant, and nothing else is: PostgreSQL and
    // SQLite agree on every mapped variant.
    let skew = disagreements(&rows(), &[]);
    assert_eq!(skew.len(), 3, "{skew:#?}");
    for feature in ["Extensions", "DeclaredTypes", "TableRebuild"] {
        assert!(
            skew.iter().any(|m| m.starts_with("SQL Server: ")
                && m.contains(&format!("{feature}:"))
                && m.contains("lets through the command but the declaration does not hold")),
            "{feature}: {skew:#?}"
        );
    }
}

fn pair(refused: bool, held: bool) -> Row {
    Row {
        dialect: DialectName::Sqlite,
        engine: "Stand-in",
        feature: CommandFeature::Extensions,
        refused,
        declared: Declared::Held(held),
    }
}

#[test]
fn a_skewed_pair_is_reported_in_each_direction_naming_the_engine_and_the_variant() {
    // Refused though the feature is held.
    let messages = disagreements(&[pair(true, true)], &[]);
    assert_eq!(messages.len(), 1, "{messages:?}");
    assert!(
        messages[0].starts_with("Stand-in: Extensions: the profile refuses the command"),
        "{messages:?}"
    );
    assert!(
        messages[0].contains("the declaration holds"),
        "{messages:?}"
    );
    // Let through though the feature is absent.
    let messages = disagreements(&[pair(false, false)], &[]);
    assert_eq!(messages.len(), 1, "{messages:?}");
    assert!(
        messages[0].starts_with("Stand-in: Extensions: the profile lets through the command"),
        "{messages:?}"
    );
    assert!(
        messages[0].contains("the declaration does not hold"),
        "{messages:?}"
    );
    // Positive controls: a pair that agrees says nothing.
    assert!(disagreements(&[pair(true, false)], &[]).is_empty());
    assert!(disagreements(&[pair(false, true)], &[]).is_empty());
}

#[test]
fn an_excuse_covers_its_pair_only_while_the_pair_disagrees() {
    let excuse = |dialect, feature| {
        [Excuse {
            dialect,
            feature,
            reason: "a reason",
        }]
    };
    let here = excuse(DialectName::Sqlite, CommandFeature::Extensions);
    // An excused skew is not reported, in either direction.
    assert!(disagreements(&[pair(true, true)], &here).is_empty());
    assert!(disagreements(&[pair(false, false)], &here).is_empty());
    // An excuse for a pair that agrees is reported, naming the engine and the variant.
    let messages = disagreements(&[pair(true, false)], &here);
    assert_eq!(messages.len(), 1, "{messages:?}");
    assert!(
        messages[0].starts_with("Stand-in: Extensions is excused as a disagreement"),
        "{messages:?}"
    );
    // An excuse covers its own engine and variant only.
    let other = excuse(DialectName::Mssql, CommandFeature::Extensions);
    assert_eq!(disagreements(&[pair(true, true)], &other).len(), 2);
    let other = excuse(DialectName::Sqlite, CommandFeature::Roles);
    assert_eq!(disagreements(&[pair(true, true)], &other).len(), 2);
    // An excuse for a pair that is not compared at all is reported.
    let none = excuse(DialectName::Postgres, CommandFeature::Roles);
    let messages = disagreements(&[pair(true, false)], &none);
    assert!(
        messages
            .iter()
            .any(|m| m.starts_with("postgres: Roles is excused but is not compared")),
        "{messages:?}"
    );
    // An unmapped variant has nothing to excuse.
    let unmapped = Row {
        declared: Declared::Unmapped("a reason"),
        ..pair(true, false)
    };
    assert!(disagreements(&[unmapped], &[]).is_empty());
    let unmapped = Row {
        declared: Declared::Unmapped("a reason"),
        ..pair(true, false)
    };
    let messages = disagreements(&[unmapped], &here);
    assert!(messages[0].contains("has no module"), "{messages:?}");
}
