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

/// Every variant, in the order the enum declares them. **The test
/// `the_list_of_variants_is_the_enum_as_declared` holds it to that** by reading
/// the definition of `CommandFeature` in `profile.rs`, so a variant left out
/// here fails it by name. (Not a macro that makes the enum and this list from
/// one declaration: that would rewrite a production enum for a test, and hide
/// its variants from a search; reading the definition leaves it as it is.)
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

/// How a pair disagrees: which way the profile and the declaration part. The
/// direction is part of what an excuse excuses, so the same pair parting the
/// other way is a new disagreement and is reported.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Skew {
    /// The profile lets the command through though the feature is absent.
    LetThrough,
    /// The profile refuses the command though the feature is held.
    Refused,
}

impl Skew {
    fn says(self) -> &'static str {
        match self {
            Skew::LetThrough => "lets through the command but the declaration does not hold",
            Skew::Refused => "refuses the command but the declaration holds",
        }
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

impl Row {
    /// The way the pair parts, if it does: refused exactly where the capability
    /// is absent is agreement, and a variant no module declares has nothing to
    /// part from.
    fn skew(&self) -> Option<Skew> {
        match (self.declared, self.refused) {
            (Declared::Held(true), true) => Some(Skew::Refused),
            (Declared::Held(false), false) => Some(Skew::LetThrough),
            _ => None,
        }
    }
}

/// A disagreement that is known, in the direction it is known, and what the user
/// gets because of it.
struct Excuse {
    dialect: DialectName,
    feature: CommandFeature,
    skew: Skew,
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

/// One message for each pair that disagrees without an excuse for that
/// direction, and for each excuse that no longer excuses a disagreement, naming
/// the engine and the variant.
fn disagreements(rows: &[Row], excused: &[Excuse]) -> Vec<String> {
    let mut messages = Vec::new();
    for row in rows {
        let (engine, feature) = (row.engine, row.feature);
        let excuse = excused
            .iter()
            .find(|e| e.dialect == row.dialect && e.feature == feature);
        match (row.skew(), excuse) {
            (None, None) => {}
            (None, Some(_)) if matches!(row.declared, Declared::Unmapped(_)) => {
                messages.push(format!(
                    "{engine}: {feature:?} has no module, so there is no disagreement to excuse"
                ))
            }
            (None, Some(_)) => messages.push(format!(
                "{engine}: {feature:?} is excused as a disagreement but the profile and the \
                 declaration agree: remove the excuse"
            )),
            (Some(skew), Some(e)) if skew == e.skew => {}
            (Some(skew), excuse) => messages.push(format!(
                "{engine}: {feature:?}: the profile {}{}",
                skew.says(),
                if excuse.is_some() {
                    " (the excuse is for the other direction)"
                } else {
                    ""
                },
            )),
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
const EXCUSED: &[Excuse] = &[
    Excuse {
        dialect: DialectName::Mssql,
        feature: CommandFeature::Extensions,
        skew: Skew::LetThrough,
        reason: "`drop-extension` is let through and ends as an intent that matches nothing, \
                 `UnusedIntent` in `pbps-diff/src/identity.rs` (nothing is recorded, exit 2); \
                 `pull --extension x` is let through and, once the database is read, is refused \
                 because the extension is not installed, `adopt::select_extensions` (read, not \
                 run: it needs a SQL Server)",
    },
    Excuse {
        dialect: DialectName::Mssql,
        feature: CommandFeature::DeclaredTypes,
        skew: Skew::LetThrough,
        reason: "`rename-type` and `drop-type` are let through and end as an intent that matches \
                 nothing, `UnusedIntent` in `pbps-diff/src/identity.rs` (nothing is recorded, exit 2); \
                 a declared type is refused at planning, naming the engine, by \
                 `declared_types::Mssql` (its module comment; not run)",
    },
    Excuse {
        dialect: DialectName::Mssql,
        feature: CommandFeature::TableRebuild,
        skew: Skew::LetThrough,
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
    let skew = disagreements(&rows, EXCUSED);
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
    for excuse in EXCUSED {
        assert!(
            excuse.reason.trim().len() > 40,
            "{:?}: an excuse needs its reason",
            excuse.feature
        );
    }
}

/// The text of `profile.rs`, where `CommandFeature` is defined.
const PROFILE_SOURCE: &str = include_str!("profile.rs");

/// The variant names of the top-level `enum_name` in `source`, in the order
/// declared. Read as Rust syntax (`syn`, as `session_contract_tests.rs` reads
/// traits), so an attribute, a comment or a string cannot be mistaken for a
/// variant; an enum it cannot find is an error, never an empty list.
fn enum_variants(source: &str, enum_name: &str) -> Result<Vec<String>, String> {
    let file =
        syn::parse_file(source).map_err(|error| format!("the source does not parse: {error}"))?;
    let mut found = file.items.iter().filter_map(|item| {
        let syn::Item::Enum(found) = item else {
            return None;
        };
        (found.ident == enum_name).then_some(found)
    });
    let Some(the_enum) = found.next() else {
        return Err(format!("no top-level enum named `{enum_name}`"));
    };
    if found.next().is_some() {
        return Err(format!("`{enum_name}` is declared twice"));
    }
    Ok(the_enum
        .variants
        .iter()
        .map(|v| v.ident.to_string())
        .collect())
}

/// One message for each variant the enum declares that `listed` leaves out, each
/// name `listed` has that the enum does not, and, where the names agree, a
/// different order.
fn list_disagreements(listed: &[String], declared: &[String]) -> Vec<String> {
    let mut messages = Vec::new();
    for name in declared.iter().filter(|name| !listed.contains(name)) {
        messages.push(format!(
            "`{name}` is a variant of `CommandFeature` but is missing from `ALL`"
        ));
    }
    for name in listed.iter().filter(|name| !declared.contains(name)) {
        messages.push(format!(
            "`{name}` is in `ALL` but is not a variant of `CommandFeature`"
        ));
    }
    if messages.is_empty() && listed != declared {
        messages.push(format!(
            "`ALL` lists the variants in another order than the enum declares them: \
             {listed:?} against {declared:?}"
        ));
    }
    messages
}

fn all_names() -> Vec<String> {
    ALL.iter().map(|feature| format!("{feature:?}")).collect()
}

#[test]
fn the_list_of_variants_is_the_enum_as_declared() {
    let declared = enum_variants(PROFILE_SOURCE, "CommandFeature").expect("the enum is read");
    let skew = list_disagreements(&all_names(), &declared);
    assert!(skew.is_empty(), "{}", skew.join("\n"));
}

#[test]
fn a_variant_the_list_leaves_out_or_adds_or_reorders_is_found_by_name() {
    let source = "/// Doc.\n#[derive(Clone)]\npub(crate) enum Shape {\n    /// A.\n    A,\n    #[allow(dead_code)]\n    B, // c\n    /* D, */\n    C,\n}\n";
    let declared = enum_variants(source, "Shape").unwrap();
    assert_eq!(declared, ["A", "B", "C"]);
    let names = |list: &[&str]| list.iter().map(|n| (*n).to_owned()).collect::<Vec<_>>();
    // The list as it should be says nothing.
    assert!(list_disagreements(&names(&["A", "B", "C"]), &declared).is_empty());
    // An enum with one more variant than the list: named.
    let more = enum_variants(&source.replace("    C,\n", "    C,\n    D,\n"), "Shape").unwrap();
    let skew = list_disagreements(&names(&["A", "B", "C"]), &more);
    assert_eq!(skew.len(), 1, "{skew:?}");
    assert!(skew[0].starts_with("`D` is a variant of `CommandFeature` but is missing"));
    // A name the enum does not have: named.
    let skew = list_disagreements(&names(&["A", "B", "C", "Z"]), &declared);
    assert_eq!(skew.len(), 1, "{skew:?}");
    assert!(
        skew[0].starts_with("`Z` is in `ALL` but is not a variant"),
        "{skew:?}"
    );
    // The same names in another order: found, though no name is missing.
    let skew = list_disagreements(&names(&["A", "C", "B"]), &declared);
    assert_eq!(skew.len(), 1, "{skew:?}");
    assert!(skew[0].contains("another order"), "{skew:?}");
}

#[test]
fn the_enum_reader_takes_syntax_as_syntax_and_refuses_what_it_cannot_find() {
    // A doc attribute whose string holds `//` or a brace, data, a discriminant,
    // and a variant that only a comment names.
    let source = r##"
        enum Shape {
            #[doc = "See https://example.org } ]"]
            A,
            B(u8, u8),
            C { x: u8, y: u8 },
            D = 3,
            // E,
        }
    "##;
    assert_eq!(
        enum_variants(source, "Shape").unwrap(),
        ["A", "B", "C", "D"]
    );
    // Negatives: not found, found twice and not Rust are errors, not an empty list.
    assert!(enum_variants("enum Other { A }", "Shape").is_err());
    assert!(enum_variants("enum Shape { A } enum Shape { B }", "Shape").is_err());
    assert!(enum_variants("enum Shape { A, B", "Shape").is_err());
    // A trait of the name is not the enum.
    assert!(enum_variants("trait Shape {}", "Shape").is_err());
}

/// What is wrong, if anything, when the rows are read with no excuse at all: the
/// disagreements found, with their direction, must be the pairs `excused` names,
/// each once, and nothing else. It names no engine or variant itself.
fn found_differs_from_excused(rows: &[Row], excused: &[Excuse]) -> Vec<String> {
    let found: Vec<_> = rows
        .iter()
        .filter_map(|row| Some((row.dialect, row.feature, row.skew()?)))
        .collect();
    let named: Vec<_> = excused
        .iter()
        .map(|e| (e.dialect, e.feature, e.skew))
        .collect();
    let mut problems = Vec::new();
    for (dialect, feature, skew) in &named {
        let times = named
            .iter()
            .filter(|n| (n.0, n.1, n.2) == (*dialect, *feature, *skew))
            .count();
        if times > 1 {
            problems.push(format!(
                "{}: {feature:?} is excused {times} times",
                dialect.as_str()
            ));
        }
        if !found.contains(&(*dialect, *feature, *skew)) {
            problems.push(format!(
                "{}: {feature:?} is excused for a {skew:?} disagreement the pair does not have",
                dialect.as_str()
            ));
        }
    }
    for (dialect, feature, skew) in &found {
        if !named.contains(&(*dialect, *feature, *skew)) {
            problems.push(format!(
                "{}: {feature:?} disagrees ({skew:?}) and no excuse names it",
                dialect.as_str()
            ));
        }
    }
    problems
}

#[test]
fn the_real_pairs_disagree_exactly_where_excused_has_an_entry() {
    // `EXCUSED` is the one list of the decided disagreements: what is expected
    // here comes from it, so adding an approved excuse needs no edit here.
    let problems = found_differs_from_excused(&rows(), EXCUSED);
    assert!(problems.is_empty(), "{problems:#?}");
}

#[test]
fn the_excuse_check_follows_the_list_it_is_given() {
    let row = |feature, refused, held| Row {
        feature,
        ..pair(refused, held)
    };
    let excuse = |feature, skew| Excuse {
        dialect: DialectName::Sqlite,
        feature,
        skew,
        reason: "a reason",
    };
    use CommandFeature::{DeclaredTypes, Extensions, Roles, TableRebuild};
    // Four disagreeing pairs and four excuses: nothing is wrong, however many.
    let rows = [
        row(Extensions, true, true),
        row(DeclaredTypes, false, false),
        row(TableRebuild, true, true),
        row(Roles, false, false),
    ];
    let four = [
        excuse(Extensions, Skew::Refused),
        excuse(DeclaredTypes, Skew::LetThrough),
        excuse(TableRebuild, Skew::Refused),
        excuse(Roles, Skew::LetThrough),
    ];
    assert!(found_differs_from_excused(&rows, &four).is_empty());
    // Negatives: one excuse fewer than the disagreements, an excuse for a pair
    // that agrees, one listed twice, one for a pair not compared, and one for
    // the other direction of a pair that disagrees.
    assert!(!found_differs_from_excused(&rows, &four[..3]).is_empty());
    let agreeing = [row(Extensions, true, false)];
    assert!(!found_differs_from_excused(&agreeing, &four[..1]).is_empty());
    let twice = [
        excuse(Extensions, Skew::Refused),
        excuse(Extensions, Skew::Refused),
    ];
    assert!(!found_differs_from_excused(&rows[..1], &twice).is_empty());
    assert!(!found_differs_from_excused(&rows[..1], &four[1..2]).is_empty());
    assert!(
        !found_differs_from_excused(&rows[..1], &[excuse(Extensions, Skew::LetThrough)]).is_empty()
    );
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
fn an_excuse_covers_its_pair_only_while_the_pair_disagrees_in_its_direction() {
    let excuse = |dialect, feature, skew| {
        [Excuse {
            dialect,
            feature,
            skew,
            reason: "a reason",
        }]
    };
    let here = |skew| excuse(DialectName::Sqlite, CommandFeature::Extensions, skew);
    // An excused skew is not reported, in the direction excused.
    assert!(disagreements(&[pair(true, true)], &here(Skew::Refused)).is_empty());
    assert!(disagreements(&[pair(false, false)], &here(Skew::LetThrough)).is_empty());
    // The same pair parting the other way is reported, saying so.
    for (row, excused) in [
        (pair(true, true), Skew::LetThrough),
        (pair(false, false), Skew::Refused),
    ] {
        let messages = disagreements(&[row], &here(excused));
        assert_eq!(messages.len(), 1, "{messages:?}");
        assert!(
            messages[0].starts_with("Stand-in: Extensions: the profile")
                && messages[0].ends_with("(the excuse is for the other direction)"),
            "{messages:?}"
        );
    }
    // An excuse for a pair that agrees is reported, naming the engine and the variant.
    let messages = disagreements(&[pair(true, false)], &here(Skew::Refused));
    assert_eq!(messages.len(), 1, "{messages:?}");
    assert!(
        messages[0].starts_with("Stand-in: Extensions is excused as a disagreement"),
        "{messages:?}"
    );
    // An excuse covers its own engine and variant only.
    let other = excuse(
        DialectName::Mssql,
        CommandFeature::Extensions,
        Skew::Refused,
    );
    assert_eq!(disagreements(&[pair(true, true)], &other).len(), 2);
    let other = excuse(DialectName::Sqlite, CommandFeature::Roles, Skew::Refused);
    assert_eq!(disagreements(&[pair(true, true)], &other).len(), 2);
    // An excuse for a pair that is not compared is reported.
    let none = excuse(DialectName::Postgres, CommandFeature::Roles, Skew::Refused);
    let messages = disagreements(&[pair(true, false)], &none);
    assert!(
        messages
            .iter()
            .any(|m| m.starts_with("postgres: Roles is excused but is not compared")),
        "{messages:?}"
    );
    // An unmapped variant has nothing to excuse.
    let unmapped = || Row {
        declared: Declared::Unmapped("a reason"),
        ..pair(true, false)
    };
    assert!(disagreements(&[unmapped()], &[]).is_empty());
    let messages = disagreements(&[unmapped()], &here(Skew::Refused));
    assert!(messages[0].contains("has no module"), "{messages:?}");
}
