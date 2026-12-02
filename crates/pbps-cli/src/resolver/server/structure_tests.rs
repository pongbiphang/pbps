//! Files of the resolver that name no engine: a scan of their production code,
//! so a driver branch or an engine path cannot come back without a test saying
//! so. Comments may say why an engine differs; code may not choose by it.

/// `source`'s production code, comments aside.
///
/// Code behind `#[cfg(test)]` is not production code. Such an item is skipped
/// whole, from its attribute to the closing brace at the margin (or to the end
/// of its line for a one-line item such as `mod tests;`), rather than cutting
/// the file at the first one: `resolution.rs` has a test-only helper with
/// production code after it, which a cut there would leave unread.
///
/// A skip that runs too far hides production code from the scan, so what ends
/// an item is read from its first line with a trailing comment set aside, and
/// further attributes on the item are stepped over before that line.
fn production_code(source: &str) -> String {
    let mut code = String::new();
    // `Some(true)`: the item's first line is next; `Some(false)`: inside a
    // braced item.
    let mut skipping = None;
    for line in source.lines() {
        match skipping {
            Some(true) => {
                let first = line.split("//").next().unwrap_or_default().trim();
                skipping = if first.starts_with("#[") {
                    Some(true)
                } else if first.ends_with(';') || first.ends_with('}') {
                    None
                } else {
                    Some(false)
                };
                continue;
            }
            Some(false) => {
                skipping = (line != "}").then_some(false);
                continue;
            }
            None => {}
        }
        if line == "#[cfg(test)]" {
            skipping = Some(true);
            continue;
        }
        if !line.trim_start().starts_with("//") {
            code.push_str(line);
            code.push('\n');
        }
    }
    code
}

/// The first engine mark in `source`'s production code, comments aside.
fn engine_named(source: &str) -> Option<&'static str> {
    let code = production_code(source);
    ["Driver", "pbps_pg", "pbps_mssql", "Postgres", "Mssql"]
        .into_iter()
        .find(|mark| code.contains(mark))
}

#[test]
fn the_surface_resolution_leaves_every_engine_decision_to_the_engine() {
    assert_eq!(engine_named(include_str!("resolution.rs")), None);
}

#[test]
fn the_transition_derivation_leaves_every_engine_decision_to_the_engine() {
    assert_eq!(engine_named(include_str!("transitions.rs")), None);
}

#[test]
fn the_apply_recheck_leaves_every_engine_decision_to_the_engine() {
    assert_eq!(engine_named(include_str!("../apply.rs")), None);
}

/// `producer.rs` names no engine but as the default type parameter of the
/// three public run types (`Unsealed<D = pbps_pg::Postgres>` and its two
/// companions), which keeps their one-parameter spelling for callers; a
/// default is a name, not a decision. Everything else is scanned.
#[test]
fn the_producer_leaves_every_engine_decision_to_the_engine() {
    let source = include_str!("producer.rs").replace("= pbps_pg::Postgres>", ">");
    assert_eq!(engine_named(&source), None);
}

#[test]
fn the_authorization_shell_leaves_every_engine_decision_to_the_engine() {
    assert_eq!(engine_named(include_str!("../scope.rs")), None);
}

#[test]
fn the_target_less_preview_leaves_every_engine_decision_to_the_engine() {
    assert_eq!(engine_named(include_str!("scratch/preview.rs")), None);
}

/// `dev.rs` is the binary's, beside the resolver tree, and read the same way.
#[test]
fn the_dev_rehearsal_leaves_every_engine_decision_to_the_engine() {
    assert_eq!(engine_named(include_str!("../../dev.rs")), None);
}

/// The connected rehearsal's core names no engine either: its extension steps
/// are the engine's own answers.
#[test]
fn the_rehearsal_core_leaves_every_engine_decision_to_the_engine() {
    assert_eq!(engine_named(include_str!("../../rehearsal.rs")), None);
}

#[test]
fn the_scratch_run_leaves_every_engine_decision_to_the_engine() {
    assert_eq!(engine_named(include_str!("scratch.rs")), None);
}

#[test]
fn the_engine_scan_sees_a_driver_branch_and_an_engine_path() {
    for (source, mark) in [
        (
            "fn f() { match D::DRIVER { Driver::Mssql => {} } }",
            "Driver",
        ),
        (
            "fn f() { pbps_pg::resolver::binding_classes(s); }",
            "pbps_pg",
        ),
        (
            "fn f() { pbps_mssql::resolver::dependent_object(); }",
            "pbps_mssql",
        ),
        ("fn f() { run::<Postgres>(); }", "Postgres"),
        ("fn f() { Authorization::Mssql(c); }", "Mssql"),
        // A test-only item before production code does not hide what follows.
        (
            "#[cfg(test)]\nfn t() {\n    Driver::Mssql;\n}\nfn f() { Driver::Postgres; }",
            "Driver",
        ),
    ] {
        assert_eq!(engine_named(source), Some(mark), "{source}");
    }
    // The producer's one exemption is a default type parameter, not a call.
    assert_eq!(
        engine_named(
            &"struct S<D = pbps_pg::Postgres>(D); fn f() { pbps_pg::Postgres::new(); }"
                .replace("= pbps_pg::Postgres>", ">")
        ),
        Some("pbps_pg")
    );
    // A one-line test-only item does not swallow the production code after it.
    assert_eq!(
        engine_named("#[cfg(test)]\nmod live_tests;\nfn f() { Driver::Mssql; }"),
        Some("Driver")
    );
    // Nor does one with a trailing comment, a body on its own line, or a
    // second attribute: each would otherwise run the skip into what follows.
    for item in [
        "mod live_tests; // the live suite",
        "fn t() {}",
        "fn t() {} // nothing",
        "#[allow(dead_code)]\nmod live_tests;",
    ] {
        let source = format!("#[cfg(test)]\n{item}\nfn f() {{\n    Driver::Mssql;\n}}");
        assert_eq!(engine_named(&source), Some("Driver"), "{source}");
    }
    // Comments and test-only items are not production code.
    assert_eq!(
        engine_named("// Driver::Mssql only in a comment\n/// pbps_pg too\nfn f() {}"),
        None
    );
    assert_eq!(
        engine_named("fn f() {}\n#[cfg(test)]\nfn t() {\n    pbps_pg::x();\n}\nfn g() {}"),
        None
    );
    assert_eq!(
        engine_named(
            "#[cfg(test)]\n#[allow(dead_code)]\nfn t() { // why\n    pbps_pg::x();\n}\nfn g() {}"
        ),
        None
    );
}

// The neutral parts of the engine layer name no engine crate (DEC-2798.48).
//
// An engine's own code is allowed to: the session files' per-engine submodules
// and the engine's `impl` blocks in a feature module. What is checked here is
// the rest. "The engine's own" is read from the file, not listed: an `impl`
// whose header names an engine crate is that engine's, and so is every other
// item that only such blocks of ONE engine crate use. A helper two engines
// share, or one that neutral code (an `Absent`) calls, is neutral.

/// The engine crates neutral code must not name.
const ENGINE_CRATES: [&str; 3] = ["pbps_pg", "pbps_mssql", "pbps_sqlite"];

/// The first engine crate `source`'s production code names, comments and test
/// code aside.
fn engine_crate_named(source: &str) -> Option<&'static str> {
    let code = production_code(source);
    ENGINE_CRATES.into_iter().find(|name| mentions(&code, name))
}

/// Whether `word` occurs in `text` as a whole identifier.
fn mentions(text: &str, word: &str) -> bool {
    let ident = |c: char| c.is_alphanumeric() || c == '_';
    text.match_indices(word).any(|(at, _)| {
        !text[..at].chars().next_back().is_some_and(ident)
            && !text[at + word.len()..].chars().next().is_some_and(ident)
    })
}

/// One top-level item of a file's production code.
struct Item {
    /// Its lines without attributes: attributes may quote names in a `reason`.
    text: String,
    /// What it is, by its keyword: `use`, `impl`, `fn`, `struct`, ...
    kind: String,
    /// What other items call it: a name, or for an `impl` the type it is for.
    key: Option<String>,
    /// The engine crates its header names, for an `impl` that does.
    header_crates: Vec<&'static str>,
}

/// The identifier a type path ends in (`crate::a::B<C>` is `B`).
fn last_ident(path: &str) -> Option<String> {
    let path = path.trim().trim_start_matches('&').trim();
    let head = path.split(['<', ' ', '{']).next()?;
    let name = head.rsplit("::").next()?;
    (!name.is_empty()).then(|| name.to_owned())
}

/// Splits production code into its top-level items. An item starts at a line in
/// the first column that is not a closing bracket; attribute lines belong to
/// the item after them.
fn items(code: &str) -> Vec<Item> {
    let mut raw: Vec<Vec<&str>> = Vec::new();
    let mut attributes = false;
    for line in code.lines() {
        let first = line.chars().next();
        let starts = first.is_some_and(|c| !c.is_whitespace() && !matches!(c, '}' | ')' | ']'));
        if starts && line.starts_with("#[") {
            attributes = true;
            continue;
        }
        if attributes && !starts {
            // The rest of a multi-line attribute.
            continue;
        }
        if starts {
            attributes = false;
            raw.push(vec![line]);
        } else if let Some(last) = raw.last_mut() {
            last.push(line);
        }
    }
    raw.into_iter()
        .map(|lines| {
            let mut header = String::new();
            for line in &lines {
                header.push_str(line);
                header.push(' ');
                if line.contains('{') || line.trim_end().ends_with(';') {
                    break;
                }
            }
            let tokens: Vec<&str> = header.split_whitespace().collect();
            let at = tokens
                .iter()
                .enumerate()
                .position(|(n, t)| {
                    // `impl<E: Engine>` is one token with its generics.
                    let word = t.split('<').next().unwrap_or(t);
                    [
                        "fn", "struct", "enum", "trait", "type", "static", "use", "impl", "mod",
                    ]
                    .contains(&word)
                        || (word == "const" && tokens.get(n + 1) != Some(&"fn"))
                })
                .unwrap_or(0);
            let kind = tokens
                .get(at)
                .and_then(|t| t.split('<').next())
                .unwrap_or_default()
                .to_owned();
            let name_of = |token: Option<&&str>| {
                let token = token?;
                let end = token
                    .find(['<', '(', ':', ';', '{', '='])
                    .unwrap_or(token.len());
                (end > 0).then(|| token[..end].to_owned())
            };
            let (key, header_crates) = if kind == "impl" {
                let after = header[header.find("impl").unwrap_or(0) + 4..].trim_start();
                let after = if after.starts_with('<') {
                    let mut depth = 0usize;
                    let end = after
                        .char_indices()
                        .find(|&(_, c)| {
                            depth += usize::from(c == '<');
                            depth -= usize::from(c == '>');
                            depth == 0
                        })
                        .map_or(0, |(n, _)| n + 1);
                    after[end..].trim_start()
                } else {
                    after
                };
                let target = after.rsplit_once(" for ").map_or(after, |(_, t)| t);
                let target = target.split(" where").next().unwrap_or(target);
                let crates: Vec<&'static str> = ENGINE_CRATES
                    .into_iter()
                    .filter(|c| mentions(&header, c))
                    .collect();
                // An engine's block is found by its header, and what it names
                // is what it uses: it has no name others could call it by.
                let key = if crates.is_empty() {
                    last_ident(target)
                } else {
                    None
                };
                (key, crates)
            } else if kind == "use" {
                (None, Vec::new())
            } else {
                (name_of(tokens.get(at + 1)), Vec::new())
            };
            Item {
                text: lines.join("\n"),
                kind,
                key,
                header_crates,
            }
        })
        .collect()
}

/// The first line of every item of `source`'s production code that names an
/// engine crate and does not belong to one engine crate's own blocks.
fn foreign_items(source: &str) -> Vec<String> {
    let items = items(&production_code(source));
    let owned = |item: &Item| item.kind == "impl" && !item.header_crates.is_empty();
    let mut owners: Vec<Vec<&'static str>> = items
        .iter()
        .map(|item| {
            if owned(item) {
                item.header_crates.clone()
            } else {
                Vec::new()
            }
        })
        .collect();
    // An item is a crate's when everything that mentions it is that crate's,
    // through other such items. Neutral users make it neutral, and so does
    // being mentioned by nothing. Items only ever move from neutral to owned,
    // so this settles.
    loop {
        let mut changed = false;
        for (at, item) in items.iter().enumerate() {
            let Some(key) = item.key.as_deref() else {
                continue;
            };
            if owned(item) || item.kind == "use" || !owners[at].is_empty() {
                continue;
            }
            let mut crates: Vec<&'static str> = Vec::new();
            let mut neutral_user = false;
            for (other, user) in items.iter().enumerate() {
                if other == at || user.key.as_deref() == Some(key) || !mentions(&user.text, key) {
                    continue;
                }
                if owners[other].is_empty() {
                    neutral_user = true;
                }
                for owner in &owners[other] {
                    if !crates.contains(owner) {
                        crates.push(owner);
                    }
                }
            }
            if !neutral_user && !crates.is_empty() {
                owners[at] = crates;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    items
        .iter()
        .enumerate()
        .filter(|(_, item)| !owned(item))
        .filter(|(_, item)| ENGINE_CRATES.iter().any(|c| mentions(&item.text, c)))
        .filter(|(at, item)| {
            if item.kind == "use" {
                return true;
            }
            // `struct X;` and `impl X { .. }` are one thing with one owner.
            let crates: &Vec<&'static str> = items
                .iter()
                .enumerate()
                .filter(|(other, user)| {
                    item.key.is_some() && user.key == item.key && owners[*other].len() == 1
                })
                .map(|(other, _)| &owners[other])
                .next()
                .unwrap_or(&owners[*at]);
            crates.len() != 1
        })
        .map(|(_, item)| {
            item.text
                .lines()
                .next()
                .unwrap_or_default()
                .trim()
                .to_owned()
        })
        .collect()
}

#[test]
fn the_planning_session_names_no_engine_crate() {
    assert_eq!(
        engine_crate_named(include_str!("../../engine/plan_session.rs")),
        None
    );
}

#[test]
fn the_apply_session_names_no_engine_crate() {
    assert_eq!(
        engine_crate_named(include_str!("../../engine/apply_session.rs")),
        None
    );
}

/// The feature files, read from the directory so that a new module is covered
/// without a line here. `generated_columns/release_tests.rs` is a test module
/// in a subdirectory.
fn feature_files() -> Vec<(String, String)> {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/src/engine/features");
    let mut files: Vec<(String, String)> = std::fs::read_dir(dir)
        .expect("the feature directory is readable")
        .map(|entry| entry.expect("an entry").path())
        .filter(|path| path.extension().is_some_and(|e| e == "rs"))
        .map(|path| {
            let name = path.file_stem().unwrap().to_string_lossy().into_owned();
            (
                name,
                std::fs::read_to_string(&path).expect("a readable file"),
            )
        })
        .collect();
    files.sort();
    files
}

#[test]
fn the_neutral_parts_of_every_feature_module_name_no_engine_crate() {
    let mut found = Vec::new();
    for (name, source) in feature_files() {
        for item in foreign_items(&source) {
            found.push(format!("{name}.rs: {item}"));
        }
    }
    assert!(
        found.is_empty(),
        "neutral items name an engine crate: {found:#?}"
    );
}

/// Negative against a scan that reads nothing: the files read are exactly the
/// modules `features.rs` declares.
#[test]
fn the_feature_scan_reads_every_feature_module() {
    let declared: Vec<String> = include_str!("../../engine/features.rs")
        .lines()
        .filter_map(|line| line.strip_prefix("pub(crate) mod "))
        .map(|rest| rest.trim_end_matches(';').to_owned())
        .collect();
    let mut read: Vec<String> = feature_files().into_iter().map(|(name, _)| name).collect();
    read.sort();
    let mut declared_sorted = declared.clone();
    declared_sorted.sort();
    assert!(!declared.is_empty());
    assert_eq!(read, declared_sorted);
}

#[test]
fn the_engine_crate_scan_sees_each_crate_and_skips_test_code() {
    for (source, crate_name) in [
        ("fn f() { pbps_pg::x(); }", "pbps_pg"),
        ("fn f() { pbps_mssql::Mssql; }", "pbps_mssql"),
        (
            "fn f() { pbps_sqlite::dialect::Sqlite::default(); }",
            "pbps_sqlite",
        ),
    ] {
        assert_eq!(engine_crate_named(source), Some(crate_name), "{source}");
    }
    // Comments, test-only items and longer names are not the crate.
    assert_eq!(engine_crate_named("// pbps_pg::x();\nfn f() {}"), None);
    assert_eq!(
        engine_crate_named(
            "fn f() {}\n#[cfg(test)]\nmod tests {\n    fn t() { pbps_sqlite::x(); }\n}\nfn g() {}"
        ),
        None
    );
    assert_eq!(engine_crate_named("fn f() { pbps_pgx::x(); }"), None);
    // Test code before production code does not hide it.
    assert_eq!(
        engine_crate_named(
            "#[cfg(test)]\nfn t() {\n    pbps_pg::x();\n}\nfn f() { pbps_mssql::x(); }"
        ),
        Some("pbps_mssql")
    );
}

#[test]
fn the_owner_rule_excuses_one_engines_helpers_and_nothing_else() {
    let pg_block = "impl Feature<pbps_pg::Postgres> for Postgres {\n    fn a() { helper(); }\n}\n";
    let lite_block =
        "impl Feature<pbps_sqlite::dialect::Sqlite> for Sqlite {\n    fn a() { helper(); }\n}\n";
    let helper = "fn helper() {\n    pbps_pg::roles::x();\n}\n";
    let flagged = |source: String| foreign_items(&source);
    // A helper only one engine's block calls is that engine's.
    assert!(flagged(format!("{pg_block}{helper}")).is_empty());
    // Negative: the same helper called by a second engine's block is shared.
    assert_eq!(
        flagged(format!("{pg_block}{lite_block}{helper}")),
        ["fn helper() {"]
    );
    // Negative: or by a neutral `Absent`.
    let absent = "impl<E> Feature<E> for Absent {\n    fn a() { helper(); }\n}\n";
    assert_eq!(
        flagged(format!("{pg_block}{absent}{helper}")),
        ["fn helper() {"]
    );
    // Negative: or by nothing at all.
    assert_eq!(flagged(helper.to_owned()), ["fn helper() {"]);
    // A `use` that names a crate is flagged even when only one engine uses it.
    assert_eq!(
        flagged("use pbps_pg::roles::X;\nimpl Feature<pbps_pg::Postgres> for Postgres {\n    fn a(_: X) {}\n}\n".into()),
        ["use pbps_pg::roles::X;"]
    );
    // Moving the helper into an inherent `impl` of the marker does not hide it
    // from neutral code that calls it through the marker.
    let inherent = "struct Mssql;\nimpl Mssql {\n    fn online() { pbps_mssql::x(); }\n}\n";
    let mssql_block =
        "impl Feature<pbps_mssql::Mssql> for Mssql {\n    fn a() { Self::online(); }\n}\n";
    assert!(flagged(format!("{inherent}{mssql_block}")).is_empty());
    let calls_it = "impl Absent {\n    fn check() { Mssql::online(); }\n}\n";
    assert!(!flagged(format!("{inherent}{mssql_block}{calls_it}")).is_empty());
    // A struct only its engine's block names is that engine's.
    assert!(
        flagged("struct Evidence {\n    held: pbps_pg::Held,\n}\nimpl Feature<pbps_pg::Postgres> for Postgres {\n    type E = Evidence;\n}\n".into())
            .is_empty()
    );
    // A neutral item that names another crate is flagged, and test items and
    // the engine blocks themselves are not.
    assert_eq!(
        flagged("fn f() { pbps_sqlite::dialect::Sqlite::default(); }".into()),
        ["fn f() { pbps_sqlite::dialect::Sqlite::default(); }"]
    );
    assert!(flagged("#[cfg(test)]\nfn t() { pbps_pg::x(); }".into()).is_empty());
    assert!(flagged(pg_block.replace("helper();", "")).is_empty());
    // An `impl` whose header names a crate is the engine's, whatever its target.
    assert!(
        flagged("impl From<pbps_pg::K> for crate::dependents::K {\n    fn from(_: pbps_pg::K) -> Self { todo!() }\n}\n".into())
            .is_empty()
    );
}
