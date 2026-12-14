//! The required methods of the two session traits are the core every engine
//! answers, and a new one is a deliberate act (#2798, DEC-2798.19).
//!
//! Each trait's methods without a default body are listed here by name, with the
//! reason every engine must answer it. A method added, given a body or renamed
//! fails a test that says what to do. The traits are read as Rust syntax
//! (`syn`), so a comment, a doc comment or a string that spells `fn x(&self);`
//! cannot change the list.
//!
//! A reason marked `inferred` has no doc sentence on the trait; it is the
//! author's reading of the signature, and writing the sentence on the trait is a
//! production change this test does not make.

use std::collections::BTreeSet;

use syn::punctuated::Punctuated;
use syn::{Item, TraitItem};

const APPLY_SESSION: &str = include_str!("apply_session.rs");
const PLAN_SESSION: &str = include_str!("plan_session.rs");

/// What an engine must answer to apply a saved plan.
const CORE_APPLY: &[(&str, &str)] = &[
    (
        "state",
        "inferred: an engine keeps its apply evidence in its own State",
    ),
    (
        "evidence",
        "inferred: the read-only view of that same evidence",
    ),
    (
        "rename_targets",
        "inferred: only the engine knows which names it can rename",
    ),
    (
        "requirement",
        "an unjudged requirement must not read as one that reads no column",
    ),
    (
        "check_drop_requirement",
        "same reason as `requirement`, just before the statement",
    ),
    (
        "drop_blockers",
        "an engine never asked must not read as one with nothing to refuse",
    ),
    (
        "refuse_unfollowed_renames",
        "same reason as `drop_blockers`: an engine whose renames rewrite modules must not read as one whose renames leave them alone",
    ),
    (
        "preflight_limits",
        "same reason as `drop_blockers`: what the server can take",
    ),
    (
        "rename_report",
        "inferred: what a rename touches is read from the engine's catalog",
    ),
    (
        "removed_name_matches",
        "inferred: how names match (case, quoting) is the engine's",
    ),
    (
        "check_module_dependency_facts",
        "every engine must account for the dependencies it reads",
    ),
];

/// What an engine must answer to plan against a connected target.
const CORE_PLAN: &[(&str, &str)] = &[
    (
        "misspelt",
        "every engine reads back what it stores; there is no neutral answer",
    ),
    (
        "planning_dialect",
        "a dialect that depends on the server's version must read it",
    ),
    (
        "schema_spellings",
        "same reason as `misspelt`: how the database spells a schema",
    ),
    (
        "table_names_alike",
        "an engine never asked must not read as one where no two spellings are a table",
    ),
];

/// Whether a trait item exists only in the test build: `Ok(true)` under exactly
/// `#[cfg(test)]`, `Ok(false)` under no condition, and `Err` naming any other
/// condition, which this scan does not evaluate.
fn test_only(attrs: &[syn::Attribute]) -> Result<bool, &'static str> {
    let mut only_in_tests = false;
    for attr in attrs {
        if attr.path().is_ident("cfg") {
            // `cfg(test,)` is the same single condition as `cfg(test)`.
            let idents = Punctuated::<syn::Ident, syn::Token![,]>::parse_terminated;
            match attr.parse_args_with(idents) {
                Ok(only) if only.len() == 1 && only[0] == "test" => only_in_tests = true,
                _ => return Err("a `cfg` other than `test`"),
            }
        } else if adds_a_cfg(&attr.meta) {
            return Err("a `cfg_attr` that adds a `cfg`");
        }
    }
    Ok(only_in_tests)
}

/// Whether a `cfg_attr` emits a `cfg`, at any nesting. The attributes it emits
/// are read by their paths, so `cfg_attr(test, doc = "cfg")` only decorates. One
/// that does not parse is taken to add one: unreadable is not harmless.
fn adds_a_cfg(meta: &syn::Meta) -> bool {
    if !meta.path().is_ident("cfg_attr") {
        return false;
    }
    let Ok(list) = meta.require_list() else {
        return true;
    };
    // The predicate is skipped as tokens, not read as an attribute: `true` and
    // `false` are predicates and not attribute paths.
    let emitted = |input: syn::parse::ParseStream<'_>| {
        while !input.is_empty() && !input.peek(syn::Token![,]) {
            input.parse::<proc_macro2::TokenTree>()?;
        }
        input.parse::<syn::Token![,]>()?;
        Punctuated::<syn::Meta, syn::Token![,]>::parse_terminated(input)
    };
    let Ok(emitted) = list.parse_args_with(emitted) else {
        return true;
    };
    emitted
        .iter()
        .any(|attr| attr.path().is_ident("cfg") || adds_a_cfg(attr))
}

/// The names of the methods of the top-level trait `trait_name` that have no
/// default body.
///
/// `#[cfg(test)]` exactly skips a method: the contract is what a product engine
/// writes, and a test-only required method is a hook that exists only in the
/// test build. Any other `cfg` is an error and not a guess: counting it and
/// dropping it would both be wrong in some build.
fn required_methods(source: &str, trait_name: &str) -> Result<Vec<String>, String> {
    let file = syn::parse_file(source)
        .map_err(|error| format!("the source of `{trait_name}` does not parse: {error}"))?;
    let mut traits = file.items.iter().filter_map(|item| {
        let Item::Trait(found) = item else {
            return None;
        };
        (found.ident == trait_name).then_some(found)
    });
    let Some(the_trait) = traits.next() else {
        return Err(format!("no top-level trait named `{trait_name}`"));
    };
    if traits.next().is_some() {
        return Err(format!("`{trait_name}` is declared twice"));
    }
    let mut required = Vec::new();
    for item in &the_trait.items {
        // A macro may expand to a required method this scan cannot read, and
        // unread must not count as absent. A test-only call is not in a product
        // build at all.
        if let TraitItem::Macro(call) = item {
            if test_only(&call.attrs) == Ok(true) {
                continue;
            }
            let path = &call.mac.path;
            let called = path.segments.last().map(|s| s.ident.to_string());
            return Err(format!(
                "`{trait_name}` holds the macro call `{}!`, which this scan cannot expand; \
                 write the methods out so each required one is listed",
                called.unwrap_or_default()
            ));
        }
        let TraitItem::Fn(method) = item else {
            continue;
        };
        if method.default.is_some() {
            continue;
        }
        let name = method.sig.ident.to_string();
        let skipped = test_only(&method.attrs).map_err(|condition| {
            format!(
                "`{trait_name}::{name}` is required under {condition}; this scan cannot \
                 say whether it is required in a product build"
            )
        })?;
        if !skipped {
            required.push(name);
        }
    }
    Ok(required)
}

/// Compares what the trait requires with what `list_name` pins. Every problem is
/// reported at once, and a pinned row without a reason or a name twice is one.
fn contract_drift(
    list_name: &str,
    trait_name: &str,
    found: &[String],
    pinned: &[(&str, &str)],
) -> Result<(), String> {
    let mut problems = Vec::new();
    let mut listed = BTreeSet::new();
    for &(name, reason) in pinned {
        if !listed.insert(name) {
            problems.push(format!("{list_name} lists `{name}` twice"));
        }
        if reason.trim().is_empty() {
            problems.push(format!("{list_name} gives `{name}` no reason"));
        }
    }
    for name in found.iter().filter(|n| !listed.contains(n.as_str())) {
        problems.push(format!(
            "`{trait_name}` requires `{name}`, which {list_name} does not list. A new \
             required method is a deliberate act: add (\"{name}\", \"<why every engine \
             must answer it>\") to {list_name}, or give the method a default body, or move \
             it into a feature (`engine/features`), where an engine answers it by naming an \
             implementation or `Absent`."
        ));
    }
    for name in listed.iter().filter(|n| !found.iter().any(|f| f == *n)) {
        problems.push(format!(
            "{list_name} lists `{name}`, which `{trait_name}` no longer requires (renamed, \
             given a body or removed). Remove the row, and say in the PR why every engine \
             need no longer answer it."
        ));
    }
    if problems.is_empty() {
        Ok(())
    } else {
        Err(problems.join("\n"))
    }
}

fn check(
    source: &str,
    trait_name: &str,
    list_name: &str,
    pinned: &[(&str, &str)],
) -> Result<(), String> {
    let found = required_methods(source, trait_name)?;
    contract_drift(list_name, trait_name, &found, pinned)
}

#[test]
fn apply_session_requires_exactly_the_core_methods() {
    if let Err(message) = check(APPLY_SESSION, "ApplySession", "CORE_APPLY", CORE_APPLY) {
        panic!("{message}");
    }
}

#[test]
fn plan_session_requires_exactly_the_core_methods() {
    if let Err(message) = check(PLAN_SESSION, "PlanSession", "CORE_PLAN", CORE_PLAN) {
        panic!("{message}");
    }
}

/// Every shape the real traits use or could use, and the ones a text scan
/// mistakes: a doc comment, a `//` comment and a string that spell a required
/// method, a provided method, an associated type.
const SYNTHETIC: &str = r#"
pub trait Probe {
    type State;
    fn one_line(&self);
    async fn multi_line(
        &self,
        conn: &mut Conn,
    ) -> Result<Vec<String>, Error>;
    fn provided(&self) -> &'static str {
        "fn nope_string(&self);"
    }
    // fn gone(&self);
    /// fn nope(&self);
    fn generic<D: ?Sized>(&self, d: &D);
    async fn provided_async(&self) {}
    #[cfg(test)]
    fn hook(&self);
}
"#;

fn names(found: Result<Vec<String>, String>) -> Vec<String> {
    found.unwrap_or_else(|error| panic!("{error}"))
}

#[test]
fn the_required_method_scan_tells_required_from_provided() {
    assert_eq!(
        names(required_methods(SYNTHETIC, "Probe")),
        ["one_line", "multi_line", "generic"]
    );
}

#[test]
fn a_required_method_under_another_cfg_is_an_error_not_a_guess() {
    for cfg in [
        "#[cfg(feature = \"x\")]",
        "#[cfg(not(test))]",
        "#[cfg(all(test, unix))]",
    ] {
        let source = format!("trait Probe {{ {cfg} fn f(&self); }}");
        let error = required_methods(&source, "Probe").unwrap_err();
        assert!(error.contains("`Probe::f`"), "{cfg}: {error}");
    }
    // A `cfg_attr` that adds a `cfg` is one too, at any nesting; one that only
    // decorates is not.
    for attr in [
        "#[cfg_attr(unix, cfg(test))]",
        "#[cfg_attr(unix, cfg_attr(windows, cfg(test)))]",
        "#[cfg_attr(true, cfg(test))]",
        "#[cfg_attr(unix, allow(dead_code), cfg(test))]",
        "#[cfg(test, unix)]",
    ] {
        let source = format!("trait Probe {{ {attr} fn f(&self); }}");
        let error = required_methods(&source, "Probe").unwrap_err();
        assert!(error.contains("`Probe::f`"), "{attr}: {error}");
    }
    for decoration in [
        "#[cfg_attr(unix, allow(dead_code))]",
        "#[cfg_attr(test, doc = \"under cfg(test)\")]",
        "#[cfg_attr(unix, cfg_attr(test, doc = \"cfg\"))]",
        "#[cfg_attr(true, doc = \"required on every engine\")]",
        "#[cfg_attr(all(unix, test), allow(dead_code), doc = \"x\")]",
    ] {
        let source = format!("trait Probe {{ {decoration} fn f(&self); }}");
        assert_eq!(
            names(required_methods(&source, "Probe")),
            ["f"],
            "{decoration}"
        );
    }
    // A cfg on a method that has a body is not a requirement at all.
    let provided = "trait Probe { #[cfg(unix)] fn f(&self) {} }";
    assert_eq!(
        names(required_methods(provided, "Probe")),
        Vec::<String>::new()
    );
}

#[test]
fn the_scan_refuses_a_missing_or_duplicated_trait() {
    let cases = [
        ("trait Other { fn f(&self); }", "no top-level trait"),
        ("trait Probe {} trait Probe {}", "declared twice"),
        (
            "mod m { pub trait Probe { fn f(&self); } }",
            "no top-level trait",
        ),
        ("trait Probe { fn f(&self) }", "does not parse"),
    ];
    for (source, expected) in cases {
        let error = required_methods(source, "Probe").unwrap_err();
        assert!(error.contains(expected), "{source}: {error}");
    }
}

#[test]
fn an_unlisted_required_name_fails_the_comparison_naming_it() {
    let found = names(required_methods(SYNTHETIC, "Probe"));
    let exact = [("one_line", "a"), ("multi_line", "b"), ("generic", "c")];
    assert_eq!(contract_drift("LIST", "Probe", &found, &exact), Ok(()));

    let unlisted = contract_drift("LIST", "Probe", &found, &exact[..1]).unwrap_err();
    assert!(unlisted.contains("`multi_line`") && unlisted.contains("deliberate act"));
    assert!(unlisted.contains("`generic`") && !unlisted.contains("`one_line`"));

    let mut gone = exact.to_vec();
    gone.push(("gone_away", "d"));
    let stale = contract_drift("LIST", "Probe", &found, &gone).unwrap_err();
    assert!(stale.contains("`gone_away`") && stale.contains("no longer requires"));

    let mut twice = exact.to_vec();
    twice.push(("one_line", "again"));
    let twice = contract_drift("LIST", "Probe", &found, &twice).unwrap_err();
    assert!(twice.contains("`one_line` twice"), "{twice}");

    let unexplained = [("one_line", " "), ("multi_line", "b"), ("generic", "c")];
    let unexplained = contract_drift("LIST", "Probe", &found, &unexplained).unwrap_err();
    assert!(
        unexplained.contains("`one_line` no reason"),
        "{unexplained}"
    );
}

#[test]
fn a_macro_call_in_the_trait_is_unread_and_not_absent() {
    let source = "trait Probe { fn f(&self); more_methods!(); }";
    let error = required_methods(source, "Probe").unwrap_err();
    assert!(error.contains("`more_methods!`"), "{error}");
    // A test-only call is not in a product build; under another cfg it may be.
    let hooks = "trait Probe { fn f(&self); #[cfg(test)] test_hooks!(); }";
    assert_eq!(names(required_methods(hooks, "Probe")), ["f"]);
    // A trailing comma leaves it the same single condition.
    let comma = "trait Probe { fn f(&self); #[cfg(test,)] fn hook(&self); }";
    assert_eq!(names(required_methods(comma, "Probe")), ["f"]);
    let elsewhere = "trait Probe { fn f(&self); #[cfg(unix)] unix_methods!(); }";
    let error = required_methods(elsewhere, "Probe").unwrap_err();
    assert!(error.contains("`unix_methods!`"), "{error}");
    // Negative: a macro call inside a provided body is not a trait item.
    let inside = "trait Probe { fn f(&self); fn g(&self) { more_methods!(); } }";
    assert_eq!(names(required_methods(inside, "Probe")), ["f"]);
}
