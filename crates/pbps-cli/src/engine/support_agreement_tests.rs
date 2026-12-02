//! The support table and an engine's feature declaration say the same about
//! four groups of declarations (#2798, DEC-2798.19).
//!
//! `pbps_dialect::support` lists, per engine, the declaration keys it accepts;
//! `Features` says which optional features the engine implements. Each group
//! below is one question asked of both, so a table that gains a key, or an
//! engine that gains or loses a feature, fails here until the other side
//! follows.

use pbps_config::DialectName;
use pbps_dialect::support::{self, declared_tier};

use super::features::{
    Features, cluster_roles, cross_database, database_principals, declared_types, extensions,
};

/// What an engine's declaration holds of the four groups.
#[derive(Default)]
struct Held {
    name: &'static str,
    declared_types: bool,
    extensions: bool,
    cross_database: bool,
    roles: bool,
}

/// Generic over the engine, so a dialect joins the loop below without a line.
fn declaration_of<E: Features>(_: &E) -> Held {
    Held {
        name: E::NAME,
        declared_types: declared_types::is_present::<E>(),
        extensions: extensions::is_present::<E>(),
        cross_database: cross_database::is_present::<E>(),
        roles: cluster_roles::is_present::<E>() || database_principals::is_present::<E>(),
    }
}

/// One message for each key whose listing in the table differs from the
/// declaration, naming the engine and the key.
fn disagreements(engine: &str, in_table: &dyn Fn(&str) -> bool, held: &Held) -> Vec<String> {
    let groups: [(&[&str], bool, &str); 4] = [
        (&["enum", "domain"], held.declared_types, "declared_types"),
        (&["extension"], held.extensions, "extensions"),
        (&["dependency"], held.cross_database, "cross_database"),
        (
            &["role"],
            held.roles,
            "cluster_roles or database_principals",
        ),
    ];
    let mut messages = Vec::new();
    for (keys, holds, feature) in groups {
        for key in keys {
            let listed = in_table(key);
            if listed != holds {
                messages.push(format!(
                    "{engine}: the support table {} `{key}` but the declaration {} {feature}",
                    if listed { "lists" } else { "does not list" },
                    if holds { "holds" } else { "does not hold" },
                ));
            }
        }
    }
    messages
}

/// Covers four groups and says so (#2798 comment 7223205007): declared types
/// (`enum`, `domain`), extensions (`extension`), cross-database dependencies
/// (`dependency`) and roles (`role`). It compares whether a key is listed with
/// whether the feature is present, never the tier (`Managed` against `Partly`).
///
/// `role` is held when either `cluster_roles` (PostgreSQL's, the cluster's) or
/// `database_principals` (SQL Server's, the database's) is, because the table
/// has one key for both. The cost: it cannot tell an engine that holds the
/// wrong one of the two.
///
/// It does not cover the other features, which are column or table properties
/// and checks the table leaves out on purpose, nor the declarations no feature
/// switches (`table`, `view`, the module kinds, `sequence`, and the text-search
/// pair). It does not say that `validate` refuses what the table does not list:
/// no `validate` reads the table (`declared_tier` is called only from tests),
/// and the loader's side is tied to the table by `pbps-pg/tests/support_table.rs`.
#[test]
fn the_support_table_and_the_declaration_agree_for_the_four_groups_they_share() {
    let mut visited = Vec::new();
    let mut skew = Vec::new();
    for &dialect in DialectName::ALL {
        let held = pbps_cli::with_plan_dialect!(crate::dialect_for(dialect), |engine| {
            declaration_of(&engine)
        });
        let engine = crate::engine::engine_list_tests::dialect_to_support_engine(dialect);
        visited.push(engine);
        let in_table = |key: &str| declared_tier(engine, key).is_some();
        skew.extend(disagreements(held.name, &in_table, &held));
    }
    assert!(skew.is_empty(), "{}", skew.join("\n"));
    // A dialect that mapped nowhere, or twice, must not leave the loop vacuous.
    let mut expected = support::Engine::ALL.to_vec();
    expected.sort();
    visited.sort();
    assert_eq!(visited, expected);
}

fn listing<'a>(keys: &'a [&'a str]) -> impl Fn(&str) -> bool + 'a {
    move |key| keys.contains(&key)
}

#[test]
fn the_agreement_check_reports_a_skewed_pair_in_each_direction() {
    let held = |f: fn(&mut Held)| {
        let mut held = Held {
            name: "Stand-in",
            ..Held::default()
        };
        f(&mut held);
        held
    };
    // (keys the table lists, what the declaration holds, the keys that must be named)
    let cases: [(&[&str], Held, &[&str]); 14] = [
        (&[], held(|h| h.extensions = true), &["extension"]),
        (&["extension"], held(|_| {}), &["extension"]),
        (&["dependency"], held(|_| {}), &["dependency"]),
        (&[], held(|h| h.cross_database = true), &["dependency"]),
        (&["enum", "domain"], held(|_| {}), &["enum", "domain"]),
        (&[], held(|h| h.declared_types = true), &["enum", "domain"]),
        (&["role"], held(|_| {}), &["role"]),
        (&[], held(|h| h.roles = true), &["role"]),
        // Positive controls: a group that agrees names nothing.
        (&["extension"], held(|h| h.extensions = true), &[]),
        (&["dependency"], held(|h| h.cross_database = true), &[]),
        (&["enum", "domain"], held(|h| h.declared_types = true), &[]),
        (&["role"], held(|h| h.roles = true), &[]),
        (&[], held(|_| {}), &[]),
        // One of the pair is not the pair: the key that differs is the one named.
        (&["enum"], held(|h| h.declared_types = true), &["domain"]),
    ];
    for (table, declaration, named) in cases {
        let messages = disagreements("Stand-in", &listing(table), &declaration);
        assert_eq!(messages.len(), named.len(), "{table:?}: {messages:?}");
        for key in named {
            assert!(
                messages.iter().any(|m| m.contains(&format!("`{key}`"))),
                "{table:?} must name `{key}`: {messages:?}"
            );
        }
        assert!(
            messages.iter().all(|m| m.starts_with("Stand-in: ")),
            "{messages:?}"
        );
    }
    // The pair that agrees but for `domain` does not name `enum`.
    let held_types = Held {
        name: "Stand-in",
        declared_types: true,
        ..Held::default()
    };
    let messages = disagreements("Stand-in", &listing(&["enum"]), &held_types);
    assert!(!messages[0].contains("`enum`"), "{messages:?}");
}

#[test]
fn a_disagreement_names_the_engine_it_failed_on() {
    let held = Held {
        name: "ignored",
        extensions: true,
        ..Held::default()
    };
    let messages = disagreements("SQLite", &listing(&[]), &held);
    assert_eq!(messages.len(), 1);
    assert!(messages[0].starts_with("SQLite: "), "{messages:?}");
}
