//! The versioned analysis-scope compatibility rule for SQL Server.
//!
//! `compare_reported` is a pure function over the facts each engine reports
//! about itself: no connection, no candidate image, no version-string
//! heuristics, and no executable, which the resolver never observes (#1636).
//! The rule's coverage is part of its name; a fact outside it is not
//! compared and is not claimed.
//!
//! Two things are SQL Server's own. The product *family* is a premise, not a
//! version: Azure SQL Database, Managed Instance, Synapse and Edge report
//! their own version numbers, which name no boxed build, so a hosted or
//! unknown family is refused by name and never mapped to an image by guess.
//! And an *edition* difference inside the boxed family is not a binding
//! difference — a Developer scratch resolves names exactly as a Standard
//! target does — but it is a capability difference, so it is recorded as a
//! limitation: the target's own edition checks stay the authority, and a
//! statement the Developer scratch accepts proves nothing about them
//! (DECISIONS 521).

use super::environment::SETTINGS;
use pbps_db::resolver::Observation;
use pbps_db::resolver::environment::{CatalogFacts, FactStatus, RuleVersion, ScopeReport, Side};
#[cfg(test)]
use std::collections::BTreeMap;

/// Rule `mssql-reported-scope-v3`, measured on SQL Server 2025 (17.0) for
/// Linux. It was `mssql-analysis-scope-v1` while it also compared the
/// measured profiles' executables (#1636).
///
/// A scratch is compared with its target by product major version, so that a
/// stock Linux container can stand in for a server a cumulative update away
/// or on Windows. The rest of the build and the host platform are named in the
/// report's limitations and not compared (DEC-3437.1).
///
/// The identifier moves whenever the set of facts the rule compares does:
/// `OBSERVATIONS`, `SETTINGS` or a family of facts `compare_reported` reports.
/// Evidence seals the identifier and is accepted by it alone, so a changed set
/// under an unchanged identifier would be read by another build as the
/// coverage it required (DEC-2012.1). `validate_evidence` reads the current
/// one only, and `the_compared_facts_move_with_the_rule_identifier` fails when
/// the two part.
pub const REPORTED_RULE: &str = "mssql-reported-scope-v3";

/// The product major versions the rule was measured on. Anything else is
/// unknown, not incompatible.
const MEASURED_MAJORS: std::ops::RangeInclusive<u32> = 17..=17;

/// `EngineEdition` values of the boxed product: Standard (2), Enterprise,
/// Developer and Evaluation (3), Express (4). Everything else — Azure SQL
/// Database (5), Synapse (6, 11), Managed Instance (8), Edge (9), and values
/// not yet assigned — is a family this rule says nothing about.
const BOXED_FAMILY: &[&str] = &["2", "3", "4"];

/// Facts every database reports; a NULL here is unreadable, not absent.
pub(crate) const OBSERVATIONS: &[&str] = &[
    "server_collation",
    "database_collation",
    "database_compatibility_level",
    "database_containment",
    "database_ansi_null_default",
    "database_ansi_nulls",
    "database_ansi_padding",
    "database_ansi_warnings",
    "database_arithabort",
    "database_concat_null_yields_null",
    "database_numeric_roundabort",
    "database_quoted_identifier",
];

/// The facts that name a build within a major, recorded together as one
/// limitation. An RTM build has no update level and no update reference.
const BUILD: &[&str] = &[
    "product_version",
    "product_level",
    "product_update_level",
    "product_update_reference",
];

pub fn compare_reported(target: &CatalogFacts, resolver: &CatalogFacts) -> ScopeReport {
    let mut report = ScopeReport::new(RuleVersion::new(REPORTED_RULE));
    if let Some(gate) = version_gate(target, resolver) {
        report.facts.insert("product_major".into(), gate);
        return report;
    }
    if let Some(gate) = family_gate(target, resolver) {
        report.facts.insert("engine_edition".into(), gate);
        return report;
    }
    for key in OBSERVATIONS {
        report.facts.insert(
            (*key).into(),
            observation(
                target.observations.get(*key),
                resolver.observations.get(*key),
            ),
        );
    }
    report
        .facts
        .insert("product_major".into(), FactStatus::Match);
    not_compared(target, resolver, &mut report);
    editions(target, resolver, &mut report);
    settings(target, resolver, &mut report);
    visibility(target, resolver, &mut report);
    report
}

fn value<'a>(facts: &'a CatalogFacts, key: &str) -> Option<&'a str> {
    facts.observations.get(key)?.value()
}

/// Both sides must report a product major inside the measured range, or the
/// rule has nothing to say; and the two must be one major. An unparseable
/// version is unknown, not zero.
fn version_gate(target: &CatalogFacts, resolver: &CatalogFacts) -> Option<FactStatus> {
    let measured = |side, facts| {
        let major = value(facts, "product_version")
            .and_then(|version| version.split('.').next()?.parse::<u32>().ok());
        let reason = match major {
            Some(major) if MEASURED_MAJORS.contains(&major) => return Ok(major),
            Some(major) => {
                format!("{REPORTED_RULE} was not measured on SQL Server product major {major}")
            }
            None => "product_version not reported".into(),
        };
        Err(FactStatus::Unknown { side, reason })
    };
    match (
        measured(Side::Target, target),
        measured(Side::Resolver, resolver),
    ) {
        (Err(unknown), _) | (_, Err(unknown)) => Some(unknown),
        (Ok(target), Ok(resolver)) => other_major(target, resolver),
    }
}

/// The measured range holds one major today, so the range alone would refuse
/// every other. A second measured major must not make the two comparable.
fn other_major(target: u32, resolver: u32) -> Option<FactStatus> {
    (target != resolver).then(|| FactStatus::Mismatch {
        target: target.to_string(),
        resolver: resolver.to_string(),
    })
}

/// The build within the major and the host platform: what a stock container
/// cannot match, named where the two sides are not known to agree.
fn not_compared(target: &CatalogFacts, resolver: &CatalogFacts, report: &mut ScopeReport) {
    let differs = |key: &str| {
        let read = |facts: &CatalogFacts| facts.observations.get(key).cloned();
        match (read(target), read(resolver)) {
            (Some(Observation::NotReported), Some(Observation::NotReported)) => false,
            (Some(target), Some(resolver)) => {
                target.value().is_none() || target.value() != resolver.value()
            }
            (None, _) | (_, None) => true,
        }
    };
    let stated = |facts: &CatalogFacts, key: &str| match facts.observations.get(key) {
        Some(Observation::Observed { value }) => value.clone(),
        Some(Observation::NotReported) => "none".into(),
        Some(Observation::Unknown { reason }) => format!("unreadable ({reason})"),
        None => "not read".into(),
    };
    if BUILD.iter().any(|key| differs(key)) {
        let build = |facts| {
            format!(
                "{} (level {}, update {}, reference {})",
                stated(facts, "product_version"),
                stated(facts, "product_level"),
                stated(facts, "product_update_level"),
                stated(facts, "product_update_reference"),
            )
        };
        report.limitations.insert(
            "build:product_version".into(),
            format!(
                "the target reports {} and the scratch {}; the major version matched",
                build(target),
                build(resolver)
            ),
        );
    }
    if differs("host_platform") {
        report.limitations.insert(
            "host_platform".into(),
            format!(
                "the target's host platform is {} and the scratch's {}; the platform is not compared",
                stated(target, "host_platform"),
                stated(resolver, "host_platform")
            ),
        );
    }
}

/// A hosted or unknown product family is refused by name before anything
/// else is compared: its version numbers are its own, and no fact below
/// means on it what it means on the boxed product.
fn family_gate(target: &CatalogFacts, resolver: &CatalogFacts) -> Option<FactStatus> {
    for (side, facts) in [(Side::Target, target), (Side::Resolver, resolver)] {
        match value(facts, "engine_edition") {
            None => {
                return Some(FactStatus::Unknown {
                    side,
                    reason: "engine_edition not reported".into(),
                });
            }
            Some(family) if !BOXED_FAMILY.contains(&family) => {
                return Some(FactStatus::Unknown {
                    side,
                    reason: format!(
                        "EngineEdition {family} is a hosted or unknown product family; {REPORTED_RULE} qualifies the boxed product only and maps no hosted version to a boxed build"
                    ),
                });
            }
            Some(_) => {}
        }
    }
    None
}

/// Inside the boxed family an edition difference is recorded, not refused:
/// binding is the same, capability is not, and capability stays the
/// target's to check.
fn editions(target: &CatalogFacts, resolver: &CatalogFacts, report: &mut ScopeReport) {
    report
        .facts
        .insert("engine_edition".into(), FactStatus::Match);
    let status = match (value(target, "edition"), value(resolver, "edition")) {
        (Some(_), Some(_)) => FactStatus::Match,
        (None, None) => unknown(Side::Both, "not reported"),
        (None, _) => unknown(Side::Target, "not reported"),
        (_, None) => unknown(Side::Resolver, "not reported"),
    };
    report.facts.insert("edition".into(), status);
    let differs = value(target, "engine_edition") != value(resolver, "engine_edition")
        || value(target, "edition") != value(resolver, "edition");
    if differs {
        report.limitations.insert(
            "edition".into(),
            format!(
                "the target is {} (EngineEdition {}) and the resolver is {} (EngineEdition {}): name binding is the same across boxed editions, feature availability is not, and the target's own edition and capability checks remain the authority — a statement this resolver accepts proves nothing about them",
                value(target, "edition").unwrap_or("?"),
                value(target, "engine_edition").unwrap_or("?"),
                value(resolver, "edition").unwrap_or("?"),
                value(resolver, "engine_edition").unwrap_or("?"),
            ),
        );
    }
}

fn unknown(side: Side, reason: &str) -> FactStatus {
    FactStatus::Unknown {
        side,
        reason: reason.into(),
    }
}

fn reason(observation: Option<&Observation>) -> String {
    match observation {
        Some(Observation::Unknown { reason }) => reason.clone(),
        Some(Observation::Observed { .. } | Observation::NotReported) | None => {
            "not reported".into()
        }
    }
}

fn observation(target: Option<&Observation>, resolver: Option<&Observation>) -> FactStatus {
    match (
        target.and_then(Observation::value),
        resolver.and_then(Observation::value),
    ) {
        (Some(t), Some(r)) if t == r => FactStatus::Match,
        (Some(t), Some(r)) => FactStatus::Mismatch {
            target: t.into(),
            resolver: r.into(),
        },
        (None, None) => FactStatus::Unknown {
            side: Side::Both,
            reason: reason(target),
        },
        (None, _) => FactStatus::Unknown {
            side: Side::Target,
            reason: reason(target),
        },
        (_, None) => FactStatus::Unknown {
            side: Side::Resolver,
            reason: reason(resolver),
        },
    }
}

/// The session's effective statement settings must be the same on both
/// sides, and the two a module persists must be what this tool manages:
/// `QUOTED_IDENTIFIER` and `ANSI_NULLS` on. A module created with either off
/// is one the pull treats as unmanaged, so a deployment session that would
/// create them that way is not one the resolver can stand in for, even when
/// the scratch session is off in the same way.
fn settings(target: &CatalogFacts, resolver: &CatalogFacts, report: &mut ScopeReport) {
    for name in SETTINGS {
        let status = match (target.settings.get(*name), resolver.settings.get(*name)) {
            (Some(t), Some(r)) if t.value == r.value => FactStatus::Match,
            (Some(t), Some(r)) => FactStatus::Mismatch {
                target: t.value.clone(),
                resolver: r.value.clone(),
            },
            (None, None) => unknown(Side::Both, "not reported"),
            (None, Some(_)) => unknown(Side::Target, "not reported"),
            (Some(_), None) => unknown(Side::Resolver, "not reported"),
        };
        report.facts.insert(format!("setting:{name}"), status);
    }
    let persisted = |facts: &CatalogFacts| -> Option<String> {
        let get = |name: &str| facts.settings.get(name).map(|s| s.value.as_str());
        Some(format!(
            "ansi_nulls={} quoted_identifier={}",
            get("ansi_nulls")?,
            get("quoted_identifier")?
        ))
    };
    const MANAGED: &str = "ansi_nulls=1 quoted_identifier=1";
    let status = match (persisted(target), persisted(resolver)) {
        (Some(t), Some(r)) if t == MANAGED && r == MANAGED => FactStatus::Match,
        (Some(t), Some(r)) => FactStatus::Mismatch {
            target: t,
            resolver: r,
        },
        (None, None) => unknown(Side::Both, "not reported"),
        (None, Some(_)) => unknown(Side::Target, "not reported"),
        (Some(_), None) => unknown(Side::Resolver, "not reported"),
    };
    report
        .facts
        .insert("persisted-module-settings".into(), status);
}

/// The schemas a bare name binds through must exist the same way on both
/// sides. A schema the resolver was not asked about is a difference, not a
/// gap.
fn visibility(target: &CatalogFacts, resolver: &CatalogFacts, report: &mut ScopeReport) {
    for (schema, seen) in &target.visibility {
        let status = match resolver.visibility.get(schema) {
            None => FactStatus::Mismatch {
                target: seen.value().unwrap_or("?").to_owned(),
                resolver: "schema not evaluated".into(),
            },
            Some(other) => observation(Some(seen), Some(other)),
        };
        report.facts.insert(format!("visibility:{schema}"), status);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resolver::environment::DATABASE_FIELDS;
    use pbps_db::resolver::environment::{ExtensionFact, SettingFact, Verdict};

    fn side(version: &str) -> CatalogFacts {
        let mut observations: BTreeMap<String, Observation> = DATABASE_FIELDS
            .iter()
            .map(|field| ((*field).to_owned(), Observation::reported(Some("0"))))
            .collect();
        for (key, value) in [
            ("product_version", version),
            ("product_level", "RTM"),
            ("edition", "Enterprise Developer Edition (64-bit)"),
            ("engine_edition", "3"),
            ("server_collation", "SQL_Latin1_General_CP1_CI_AS"),
            ("database_collation", "Latin1_General_100_CS_AS"),
            ("database_compatibility_level", "170"),
            ("database_containment", "NONE"),
            ("host_platform", "Linux"),
        ] {
            observations.insert(key.into(), Observation::reported(Some(value)));
        }
        observations.insert("product_update_level".into(), Observation::NotReported);
        observations.insert("product_update_reference".into(), Observation::NotReported);
        let settings = SETTINGS
            .iter()
            .map(|name| {
                let value = match *name {
                    "language" => "us_english",
                    "dateformat" => "mdy",
                    "datefirst" => "7",
                    "numeric_roundabort" => "0",
                    _ => "1",
                };
                (
                    (*name).to_owned(),
                    SettingFact {
                        value: value.into(),
                        source: "effective".into(),
                        context: "session".into(),
                    },
                )
            })
            .collect();
        CatalogFacts {
            observations,
            extensions: Vec::new(),
            available_extensions: BTreeMap::new(),
            collations: Vec::new(),
            settings,
            visibility: [(
                "app".to_owned(),
                Observation::reported(Some(r#"["app","dbo"]"#)),
            )]
            .into_iter()
            .collect(),
        }
    }

    fn set(facts: &mut CatalogFacts, key: &str, value: &str) {
        facts
            .observations
            .insert(key.into(), Observation::reported(Some(value)));
    }

    /// The current identifier and the names of the facts a matching pair is
    /// compared on under it (`visibility:` stands for one fact per name the
    /// fixture carries). A change to what is compared gives the rule a new
    /// identifier and replaces this record; retired identifiers are not kept
    /// (DEC-2012.1, #3406).
    const PINNED_RULE: (&str, &[&str]) = (
        "mssql-reported-scope-v3",
        &[
            "database_ansi_null_default",
            "database_ansi_nulls",
            "database_ansi_padding",
            "database_ansi_warnings",
            "database_arithabort",
            "database_collation",
            "database_compatibility_level",
            "database_concat_null_yields_null",
            "database_containment",
            "database_numeric_roundabort",
            "database_quoted_identifier",
            "edition",
            "engine_edition",
            "persisted-module-settings",
            "product_major",
            "server_collation",
            "setting:ansi_null_dflt_on",
            "setting:ansi_nulls",
            "setting:ansi_padding",
            "setting:ansi_warnings",
            "setting:arithabort",
            "setting:concat_null_yields_null",
            "setting:datefirst",
            "setting:dateformat",
            "setting:language",
            "setting:numeric_roundabort",
            "setting:quoted_identifier",
            "visibility:app",
        ],
    );

    #[test]
    fn the_compared_facts_move_with_the_rule_identifier() {
        let (current, pinned) = PINNED_RULE;
        // Carry an assembly too, so its accidental reintroduction changes the set.
        let mut facts = side("17.0.4075.5");
        facts.extensions.push(ExtensionFact {
            name: "geo".into(),
            version: "geo, version=1.0.0.0".into(),
            schema: "SAFE_ACCESS".into(),
            requires: Vec::new(),
            libraries: vec!["digest".into()],
        });
        let report = compare_reported(&facts, &facts);
        let compared: std::collections::BTreeSet<&str> =
            report.facts.keys().map(String::as_str).collect();
        let pinned_set: std::collections::BTreeSet<&str> = pinned.iter().copied().collect();
        assert_eq!(
            REPORTED_RULE, current,
            "REPORTED_RULE is not the identifier PINNED_RULE records: a bump replaces the \
             record with the new identifier and the facts it compares"
        );
        // Negative: a name listed twice would hide in the set.
        assert_eq!(
            pinned_set.len(),
            pinned.len(),
            "PINNED_RULE lists a name twice"
        );
        assert_eq!(
            compared,
            pinned_set,
            "the facts compared under {REPORTED_RULE} changed (only here: {:?}; only in the \
             record: {:?}): evidence is read by the identifier alone, so give the rule a new \
             one. Bump REPORTED_RULE and record the new identifier and its facts in \
             PINNED_RULE",
            compared.difference(&pinned_set).collect::<Vec<_>>(),
            pinned_set.difference(&compared).collect::<Vec<_>>(),
        );
    }

    #[test]
    fn identical_sides_verify_under_the_named_rule() {
        let report = compare_reported(&side("17.0.4075.5"), &side("17.0.4075.5"));
        assert_eq!(report.rule.as_str(), REPORTED_RULE);
        assert_eq!(report.verdict(), Verdict::Verified, "{report:?}");
        assert!(report.limitations.is_empty());
    }

    /// A cumulative update apart is accepted, with both builds named
    /// (DEC-3437.1).
    #[test]
    fn a_different_build_of_one_major_is_a_named_limitation() {
        let rtm = side("17.0.1000.7");
        let mut updated = side("17.0.4005.7");
        set(&mut updated, "product_update_level", "CU1");
        set(&mut updated, "product_update_reference", "KB5074901");
        for (target, resolver) in [(&rtm, &updated), (&updated, &rtm)] {
            let report = compare_reported(target, resolver);
            assert_eq!(report.verdict(), Verdict::Verified, "{report:?}");
            assert_eq!(report.facts["product_major"], FactStatus::Match);
            let named = &report.limitations["build:product_version"];
            assert!(
                named.contains("17.0.1000.7 (level RTM, update none, reference none)")
                    && named.contains("17.0.4005.7 (level RTM, update CU1, reference KB5074901)")
                    && named.contains("major version matched"),
                "{named}"
            );
            assert!(!report.limitations.contains_key("host_platform"));
        }
        // Each build fact alone is enough to name the pair.
        for key in [
            "product_level",
            "product_update_level",
            "product_update_reference",
        ] {
            let mut other = side("17.0.1000.7");
            set(&mut other, key, "other");
            let report = compare_reported(&rtm, &other);
            assert_eq!(report.verdict(), Verdict::Verified, "{key}: {report:?}");
            assert!(report.limitations.contains_key("build:product_version"));
        }
    }

    #[test]
    fn another_or_unmeasured_major_is_refused_before_anything_else_is_compared() {
        let target = side("17.0.4075.5");
        for unmeasured in ["16.0.4135.4", "18.0.1000.1", "seventeen", ""] {
            let report = compare_reported(&side(unmeasured), &target);
            assert_eq!(
                report.verdict(),
                Verdict::Unknown(vec!["product_major".into()]),
                "{unmeasured}"
            );
            // The gate stops the comparison: nothing below it is claimed.
            assert_eq!(report.facts.len(), 1);
            assert!(report.limitations.is_empty(), "{report:?}");
        }
        // Not reachable through `compare_reported` while one major is measured.
        assert_eq!(
            other_major(17, 18),
            Some(FactStatus::Mismatch {
                target: "17".into(),
                resolver: "18".into()
            })
        );
        assert_eq!(other_major(17, 17), None);
    }

    /// A hosted family is refused by name on either side, whatever its
    /// version says; an edition difference inside the boxed family is
    /// verified with the limitation that capability stays the target's.
    #[test]
    fn a_hosted_family_is_unknown_and_a_boxed_edition_difference_is_a_named_limitation() {
        let boxed = side("17.0.4075.5");
        for hosted in ["5", "6", "8", "9", "11", "12", ""] {
            let mut target = side("17.0.4075.5");
            set(&mut target, "engine_edition", hosted);
            for report in [
                compare_reported(&target, &boxed),
                compare_reported(&boxed, &target),
            ] {
                assert_eq!(
                    report.verdict(),
                    Verdict::Unknown(vec!["engine_edition".into()]),
                    "{hosted}"
                );
                match &report.facts["engine_edition"] {
                    FactStatus::Unknown { reason, .. } => {
                        assert!(
                            reason.contains("hosted or unknown product family"),
                            "{reason}"
                        )
                    }
                    FactStatus::Match | FactStatus::Mismatch { .. } => panic!("{report:?}"),
                }
            }
        }
        let mut express = side("17.0.4075.5");
        set(&mut express, "engine_edition", "4");
        set(&mut express, "edition", "Express Edition (64-bit)");
        let report = compare_reported(&express, &boxed);
        assert_eq!(report.verdict(), Verdict::Verified);
        let limitation = &report.limitations["edition"];
        assert!(
            limitation.contains("Express Edition") && limitation.contains("remain the authority"),
            "{limitation}"
        );
    }

    #[test]
    fn a_collation_compatibility_level_or_database_option_difference_is_a_mismatch() {
        for (key, other) in [
            ("server_collation", "Latin1_General_100_CI_AS"),
            ("database_collation", "SQL_Latin1_General_CP1_CI_AS"),
            ("database_compatibility_level", "160"),
            ("database_containment", "PARTIAL"),
            ("database_ansi_padding", "1"),
        ] {
            let mut resolver = side("17.0.4005.7");
            set(&mut resolver, key, other);
            assert_eq!(
                compare_reported(&side("17.0.4075.5"), &resolver).verdict(),
                Verdict::Mismatch(vec![key.into()]),
                "{key}"
            );
        }
    }

    /// A Linux container stands in for a Windows target; a platform a login
    /// cannot read is named as unreadable, never taken for the same one.
    #[test]
    fn another_or_unreadable_host_platform_is_a_named_limitation() {
        let linux = side("17.0.4075.5");
        let mut windows = side("17.0.4075.5");
        set(&mut windows, "host_platform", "Windows");
        let mut unread = side("17.0.4075.5");
        unread.observations.insert(
            "host_platform".into(),
            Observation::Unknown {
                reason: "sys.dm_os_host_info is not readable by this login".into(),
            },
        );
        for (target, stated) in [
            (&windows, "Windows"),
            (
                &unread,
                "unreadable (sys.dm_os_host_info is not readable by this login)",
            ),
        ] {
            let report = compare_reported(target, &linux);
            assert_eq!(report.verdict(), Verdict::Verified, "{report:?}");
            assert!(!report.facts.contains_key("host_platform"));
            let named = &report.limitations["host_platform"];
            assert!(
                named.contains(stated) && named.contains("the scratch's Linux"),
                "{named}"
            );
            assert!(!report.limitations.contains_key("build:product_version"));
        }
        // Neither side read it: not known to be the same.
        assert!(
            compare_reported(&unread, &unread)
                .limitations
                .contains_key("host_platform")
        );
    }

    #[test]
    fn a_session_setting_difference_is_a_mismatch_and_a_missing_one_is_unknown() {
        let mut resolver = side("17.0.4075.5");
        resolver.settings.get_mut("language").unwrap().value = "Deutsch".into();
        resolver.settings.get_mut("dateformat").unwrap().value = "dmy".into();
        assert_eq!(
            compare_reported(&side("17.0.4075.5"), &resolver).verdict(),
            Verdict::Mismatch(vec!["setting:dateformat".into(), "setting:language".into()])
        );
        let mut missing = side("17.0.4075.5");
        missing.settings.remove("arithabort");
        assert_eq!(
            compare_reported(&missing, &side("17.0.4075.5")).facts["setting:arithabort"],
            FactStatus::Unknown {
                side: Side::Target,
                reason: "not reported".into()
            }
        );
    }

    /// Equal is not enough for the two settings a module persists: a session
    /// that would create modules with either off is refused even when the
    /// scratch session is off in the same way.
    #[test]
    fn module_settings_off_on_both_sides_are_still_a_mismatch() {
        let off = |name: &str| {
            let mut facts = side("17.0.4075.5");
            facts.settings.get_mut(name).unwrap().value = "0".into();
            facts
        };
        for name in ["quoted_identifier", "ansi_nulls"] {
            let report = compare_reported(&off(name), &off(name));
            assert_eq!(report.facts[&format!("setting:{name}")], FactStatus::Match);
            assert_eq!(
                report.verdict(),
                Verdict::Mismatch(vec!["persisted-module-settings".into()]),
                "{name}"
            );
        }
    }

    #[test]
    fn user_assemblies_are_outside_the_reported_rule() {
        let assembly = |digest: &str| ExtensionFact {
            name: "geo".into(),
            version: "geo, version=1.0.0.0".into(),
            schema: "SAFE_ACCESS".into(),
            requires: Vec::new(),
            libraries: vec![digest.into()],
        };
        let with = |digest: &str| {
            let mut facts = side("17.0.4075.5");
            facts.extensions.push(assembly(digest));
            facts
        };
        let plain = side("17.0.4075.5");
        assert_eq!(
            compare_reported(&with("aa"), &with("aa")).verdict(),
            Verdict::Verified
        );
        for (target, resolver) in [
            (with("aa"), with("bb")),
            (with("aa"), plain.clone()),
            (plain.clone(), with("aa")),
        ] {
            assert_eq!(
                compare_reported(&target, &resolver).verdict(),
                Verdict::Verified
            );
        }
    }

    #[test]
    fn a_schema_missing_on_the_resolver_changes_what_a_bare_name_binds_through() {
        let mut resolver = side("17.0.4075.5");
        resolver
            .visibility
            .insert("app".into(), Observation::reported(Some(r#"["dbo"]"#)));
        assert_eq!(
            compare_reported(&side("17.0.4075.5"), &resolver).verdict(),
            Verdict::Mismatch(vec!["visibility:app".into()])
        );
        let mut unasked = side("17.0.4075.5");
        unasked.visibility.clear();
        assert_eq!(
            compare_reported(&side("17.0.4075.5"), &unasked).verdict(),
            Verdict::Mismatch(vec!["visibility:app".into()])
        );
    }
}
