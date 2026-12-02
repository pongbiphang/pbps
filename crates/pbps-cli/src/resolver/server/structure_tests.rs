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
// the rest. "The engine's own" is read from the parsed files, not listed: an
// `impl` whose header (generics, trait path and self type) names an engine
// crate is that engine's, and so is every other item that only such blocks of
// ONE engine crate use. A helper two engines share, or one that neutral code
// (an `Absent`, a session file) calls, is neutral, whichever file the call is
// in.
//
// The files are parsed with `syn`, so a comment, a doc comment, an attribute
// argument or a string cannot name an engine or change who owns an `impl`, and
// a path inside a macro call (`vec![..]`, `format!(..)`) is read like any
// other.

use std::collections::{BTreeMap, BTreeSet};

use proc_macro2::{Delimiter, Spacing, TokenStream, TokenTree};
use quote::ToTokens;
use syn::parse::Parser;
use syn::visit_mut::{self, VisitMut};

/// The crate an engine's code lives in. The `match` is exhaustive, so a fourth
/// dialect does not compile here until it says which crate neutral code must
/// not name for it.
fn engine_crate_of(dialect: pbps_config::DialectName) -> &'static str {
    match dialect {
        pbps_config::DialectName::Mssql => "pbps_mssql",
        pbps_config::DialectName::Postgres => "pbps_pg",
        pbps_config::DialectName::Sqlite => "pbps_sqlite",
    }
}

/// The engine crates neutral code must not name, one per registered dialect.
fn engine_crates() -> Vec<&'static str> {
    pbps_config::DialectName::ALL
        .iter()
        .copied()
        .map(engine_crate_of)
        .collect()
}

/// Whether `manifest` lists `name` under `[dependencies]` (not a dev, build or
/// target table, which would not link the crate into the binary).
fn declares_dependency(manifest: &str, name: &str) -> bool {
    let mut section = "";
    for line in manifest.lines().map(str::trim) {
        if line.starts_with('[') {
            section = line;
        } else if section == "[dependencies]"
            && line
                .strip_prefix(name)
                .is_some_and(|rest| rest.trim_start().starts_with(['=', '.']))
        {
            return true;
        }
    }
    false
}

/// Whether a `cfg` predicate holds only when compiling tests.
#[allow(clippy::wildcard_enum_match_arm)] // syn's enums are `non_exhaustive`.
fn cfg_is_test(meta: &syn::Meta) -> bool {
    let nested = |list: &syn::MetaList| -> Vec<syn::Meta> {
        list.parse_args_with(
            syn::punctuated::Punctuated::<syn::Meta, syn::Token![,]>::parse_terminated,
        )
        .map(|metas| metas.into_iter().collect())
        .unwrap_or_default()
    };
    match meta {
        syn::Meta::Path(path) => path.is_ident("test"),
        syn::Meta::List(list) if list.path.is_ident("all") => nested(list).iter().any(cfg_is_test),
        syn::Meta::List(list) if list.path.is_ident("any") => {
            let metas = nested(list);
            !metas.is_empty() && metas.iter().all(cfg_is_test)
        }
        // `not(test)` is production code, and so is anything unreadable.
        _ => false,
    }
}

/// Whether the attributes make a node test-only: `#[cfg(test)]`, a `cfg` that
/// needs it (`all(test, ..)`), or `#[test]`.
fn test_only(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(|attr| {
        attr.path().is_ident("test")
            || (attr.path().is_ident("cfg")
                && attr
                    .parse_args::<syn::Meta>()
                    .is_ok_and(|m| cfg_is_test(&m)))
    })
}

#[allow(clippy::wildcard_enum_match_arm)] // syn's enums are `non_exhaustive`.
fn item_attrs(item: &syn::Item) -> &[syn::Attribute] {
    match item {
        syn::Item::Const(i) => &i.attrs,
        syn::Item::Enum(i) => &i.attrs,
        syn::Item::ExternCrate(i) => &i.attrs,
        syn::Item::Fn(i) => &i.attrs,
        syn::Item::ForeignMod(i) => &i.attrs,
        syn::Item::Impl(i) => &i.attrs,
        syn::Item::Macro(i) => &i.attrs,
        syn::Item::Mod(i) => &i.attrs,
        syn::Item::Static(i) => &i.attrs,
        syn::Item::Struct(i) => &i.attrs,
        syn::Item::Trait(i) => &i.attrs,
        syn::Item::TraitAlias(i) => &i.attrs,
        syn::Item::Type(i) => &i.attrs,
        syn::Item::Union(i) => &i.attrs,
        syn::Item::Use(i) => &i.attrs,
        _ => &[],
    }
}

#[allow(clippy::wildcard_enum_match_arm)] // syn's enums are `non_exhaustive`.
fn impl_item_attrs(item: &syn::ImplItem) -> &[syn::Attribute] {
    match item {
        syn::ImplItem::Const(i) => &i.attrs,
        syn::ImplItem::Fn(i) => &i.attrs,
        syn::ImplItem::Type(i) => &i.attrs,
        syn::ImplItem::Macro(i) => &i.attrs,
        _ => &[],
    }
}

#[allow(clippy::wildcard_enum_match_arm)] // syn's enums are `non_exhaustive`.
fn trait_item_attrs(item: &syn::TraitItem) -> &[syn::Attribute] {
    match item {
        syn::TraitItem::Const(i) => &i.attrs,
        syn::TraitItem::Fn(i) => &i.attrs,
        syn::TraitItem::Type(i) => &i.attrs,
        syn::TraitItem::Macro(i) => &i.attrs,
        _ => &[],
    }
}

/// The attributes before an expression. Each `Expr` variant keeps its own, so
/// they are read off the tokens, where they print first.
fn expr_attrs(expr: &syn::Expr) -> Vec<syn::Attribute> {
    (|input: syn::parse::ParseStream| {
        let attrs = input.call(syn::Attribute::parse_outer)?;
        input.parse::<TokenStream>()?;
        Ok(attrs)
    })
    .parse2(expr.to_token_stream())
    .unwrap_or_default()
}

fn stmt_attrs(stmt: &syn::Stmt) -> Vec<syn::Attribute> {
    match stmt {
        syn::Stmt::Local(s) => s.attrs.clone(),
        syn::Stmt::Item(i) => item_attrs(i).to_vec(),
        syn::Stmt::Macro(s) => s.attrs.clone(),
        syn::Stmt::Expr(e, _) => expr_attrs(e),
    }
}

/// Removes every test-only node at any depth: items, the items of an `impl`,
/// `trait` or inline `mod`, and the statements of a block.
struct Production;

impl VisitMut for Production {
    fn visit_file_mut(&mut self, file: &mut syn::File) {
        file.items.retain(|i| !test_only(item_attrs(i)));
        visit_mut::visit_file_mut(self, file);
    }

    fn visit_item_mod_mut(&mut self, item: &mut syn::ItemMod) {
        if let Some((_, items)) = &mut item.content {
            items.retain(|i| !test_only(item_attrs(i)));
        }
        visit_mut::visit_item_mod_mut(self, item);
    }

    fn visit_item_impl_mut(&mut self, item: &mut syn::ItemImpl) {
        item.items.retain(|i| !test_only(impl_item_attrs(i)));
        visit_mut::visit_item_impl_mut(self, item);
    }

    fn visit_item_trait_mut(&mut self, item: &mut syn::ItemTrait) {
        item.items.retain(|i| !test_only(trait_item_attrs(i)));
        visit_mut::visit_item_trait_mut(self, item);
    }

    fn visit_block_mut(&mut self, block: &mut syn::Block) {
        block.stmts.retain(|s| !test_only(&stmt_attrs(s)));
        visit_mut::visit_block_mut(self, block);
    }

    fn visit_fields_named_mut(&mut self, fields: &mut syn::FieldsNamed) {
        prune(&mut fields.named, |f| &f.attrs);
        visit_mut::visit_fields_named_mut(self, fields);
    }

    fn visit_fields_unnamed_mut(&mut self, fields: &mut syn::FieldsUnnamed) {
        prune(&mut fields.unnamed, |f| &f.attrs);
        visit_mut::visit_fields_unnamed_mut(self, fields);
    }

    fn visit_item_enum_mut(&mut self, item: &mut syn::ItemEnum) {
        prune(&mut item.variants, |v| &v.attrs);
        visit_mut::visit_item_enum_mut(self, item);
    }

    fn visit_expr_match_mut(&mut self, expr: &mut syn::ExprMatch) {
        expr.arms.retain(|a| !test_only(&a.attrs));
        visit_mut::visit_expr_match_mut(self, expr);
    }
}

/// Drops the test-only entries of a punctuated list.
fn prune<T, P>(list: &mut syn::punctuated::Punctuated<T, P>, attrs: fn(&T) -> &[syn::Attribute]) {
    *list = std::mem::take(list)
        .into_pairs()
        .filter(|pair| !test_only(attrs(pair.value())))
        .collect();
}

fn flush(path: &mut Vec<String>, out: &mut Vec<Vec<String>>) {
    if !path.is_empty() {
        out.push(std::mem::take(path));
    }
}

/// Every path `stream` names: a run of identifiers joined by `::`, at any
/// depth of brackets, so the arguments of a macro call count. Attributes (and
/// with them doc comments), literals and a field or method name after `.` do
/// not. Generic arguments end a path and start their own.
fn walk(stream: TokenStream, out: &mut Vec<Vec<String>>) {
    let tokens: Vec<TokenTree> = stream.into_iter().collect();
    let punct = |at: Option<usize>, c: char| {
        at.is_some_and(|at| matches!(tokens.get(at), Some(TokenTree::Punct(p)) if p.as_char() == c))
    };
    let mut path: Vec<String> = Vec::new();
    // The last token was `::`, so the next identifier continues `path`.
    let mut joined = false;
    let mut at = 0;
    while at < tokens.len() {
        match &tokens[at] {
            TokenTree::Punct(p) if p.as_char() == '#' => {
                flush(&mut path, out);
                joined = false;
                let bracket = at + 1 + usize::from(punct(Some(at + 1), '!'));
                if matches!(
                    tokens.get(bracket),
                    Some(TokenTree::Group(g)) if g.delimiter() == Delimiter::Bracket
                ) {
                    at = bracket;
                }
            }
            TokenTree::Punct(p)
                if p.as_char() == ':'
                    && p.spacing() == Spacing::Joint
                    && punct(Some(at + 1), ':') =>
            {
                joined = true;
                at += 1;
            }
            TokenTree::Ident(id) => {
                if !joined {
                    flush(&mut path, out);
                }
                joined = false;
                // `.name` is a field or a method of a value, not a path.
                let access = punct(at.checked_sub(1), '.') && !punct(at.checked_sub(2), '.');
                if access {
                    flush(&mut path, out);
                } else {
                    path.push(id.to_string());
                }
            }
            TokenTree::Group(group) => {
                flush(&mut path, out);
                joined = false;
                walk(group.stream(), out);
            }
            TokenTree::Punct(_) | TokenTree::Literal(_) => {
                flush(&mut path, out);
                joined = false;
            }
        }
        at += 1;
    }
    flush(&mut path, out);
}

/// One name a `use` brings in.
struct Leaf {
    /// The full path imported (`a::b::C` for `use a::b::{C as D}`).
    path: Vec<String>,
    /// The name it is known by here; none for a glob.
    local: Option<String>,
    glob: bool,
}

/// Flattens a `use` tree into one leaf per name.
fn leaves(tree: &syn::UseTree, prefix: &mut Vec<String>, out: &mut Vec<Leaf>) {
    let single = |prefix: &[String], ident: &syn::Ident, local: String| {
        let mut path = prefix.to_vec();
        if ident != "self" {
            path.push(ident.to_string());
        }
        Leaf {
            path,
            local: Some(local),
            glob: false,
        }
    };
    match tree {
        syn::UseTree::Path(p) => {
            prefix.push(p.ident.to_string());
            leaves(&p.tree, prefix, out);
            prefix.pop();
        }
        syn::UseTree::Name(n) => {
            let local = if n.ident == "self" {
                prefix.last().cloned().unwrap_or_default()
            } else {
                n.ident.to_string()
            };
            out.push(single(prefix, &n.ident, local));
        }
        syn::UseTree::Rename(r) => out.push(single(prefix, &r.ident, r.rename.to_string())),
        syn::UseTree::Glob(_) => out.push(Leaf {
            path: prefix.clone(),
            local: None,
            glob: true,
        }),
        syn::UseTree::Group(g) => {
            for tree in &g.items {
                leaves(tree, prefix, out);
            }
        }
    }
}

/// The identifier a type path ends in (`crate::a::B<C>` is `B`).
#[allow(clippy::wildcard_enum_match_arm)] // syn's enums are `non_exhaustive`.
fn type_name(ty: &syn::Type) -> Option<String> {
    match ty {
        syn::Type::Path(p) => p.path.segments.last().map(|s| s.ident.to_string()),
        syn::Type::Reference(r) => type_name(&r.elem),
        syn::Type::Paren(p) => type_name(&p.elem),
        syn::Type::Group(g) => type_name(&g.elem),
        _ => None,
    }
}

/// One top-level item of a file's production code.
struct Item {
    /// What other items call it: its name, or for an `impl` the type it is for.
    /// An engine's `impl` has none: it is found by its header, and what it
    /// names is what it uses.
    name: Option<String>,
    /// The inline modules around it in its file, outermost first.
    modpath: Vec<String>,
    /// The type an `impl` is for, which is what `Self` means inside it.
    self_ty: Option<String>,
    /// What a finding calls it.
    label: String,
    /// The names of a `use`.
    leaves: Vec<Leaf>,
    /// The engine crates an `impl`'s header (generics, trait path, self type,
    /// where clause) names. A comment or the body cannot add one.
    header_crates: Vec<&'static str>,
    /// The `use` items written inside its body. Their scope is approximated by
    /// the whole top-level item that holds them, which is enough here.
    inner: Vec<Leaf>,
    /// A trait `impl` whose header names no engine crate (`impl<E> Feature<E>
    /// for Absent`): other engines reach it through `engine::features`, which
    /// is outside the scanned set, so it is neutral whatever mentions it.
    trait_impl: bool,
    /// Every path the item names.
    paths: Vec<Vec<String>>,
    /// The engine crates the item names anywhere.
    crates_named: Vec<&'static str>,
}

impl Item {
    /// What other items name it by: its inline modules, then its name.
    fn identity(&self) -> Option<Vec<String>> {
        let name = self.name.clone()?;
        Some(self.modpath.iter().cloned().chain([name]).collect())
    }

    fn is_use(&self) -> bool {
        !self.leaves.is_empty()
    }

    /// An `impl` that belongs to the engine its header names.
    fn is_engine_block(&self) -> bool {
        !self.header_crates.is_empty()
    }
}

fn crates_in(paths: &[Vec<String>]) -> Vec<&'static str> {
    engine_crates()
        .into_iter()
        .filter(|krate| {
            paths
                .iter()
                .flatten()
                .any(|segment| segment.as_str() == *krate)
        })
        .collect()
}

#[allow(clippy::wildcard_enum_match_arm)] // syn's enums are `non_exhaustive`.
fn describe(item: &syn::Item) -> Item {
    let mut paths = Vec::new();
    let mut leaves_of = Vec::new();
    let (mut name, mut self_ty, mut header_crates) = (None, None, Vec::new());
    let mut label = String::from("item");
    let named = |ident: &syn::Ident| Some(ident.to_string());
    match item {
        syn::Item::Use(u) => {
            leaves(&u.tree, &mut Vec::new(), &mut leaves_of);
            paths = leaves_of.iter().map(|l| l.path.clone()).collect();
            let shown = leaves_of
                .iter()
                .find(|l| !crates_in(std::slice::from_ref(&l.path)).is_empty())
                .or(leaves_of.first());
            label = format!("use {}", shown.map_or(String::new(), |l| l.path.join("::")));
        }
        syn::Item::Impl(i) => {
            let mut header = TokenStream::new();
            i.generics.to_tokens(&mut header);
            if let Some((_, trait_path, _)) = &i.trait_ {
                trait_path.to_tokens(&mut header);
            }
            i.self_ty.to_tokens(&mut header);
            i.generics.where_clause.to_tokens(&mut header);
            let mut header_paths = Vec::new();
            walk(header, &mut header_paths);
            header_crates = crates_in(&header_paths);
            self_ty = type_name(&i.self_ty);
            if header_crates.is_empty() {
                name = self_ty.clone();
            }
            let of = i
                .trait_
                .as_ref()
                .and_then(|(_, p, _)| p.segments.last())
                .map_or(String::new(), |s| format!("{} for ", s.ident));
            label = format!("impl {of}{}", self_ty.as_deref().unwrap_or("_"));
            walk(item.to_token_stream(), &mut paths);
        }
        syn::Item::Fn(i) => {
            name = named(&i.sig.ident);
            label = format!("fn {}", i.sig.ident);
        }
        syn::Item::Struct(i) => {
            name = named(&i.ident);
            label = format!("struct {}", i.ident);
        }
        syn::Item::Enum(i) => {
            name = named(&i.ident);
            label = format!("enum {}", i.ident);
        }
        syn::Item::Union(i) => {
            name = named(&i.ident);
            label = format!("union {}", i.ident);
        }
        syn::Item::Trait(i) => {
            name = named(&i.ident);
            label = format!("trait {}", i.ident);
        }
        syn::Item::Type(i) => {
            name = named(&i.ident);
            label = format!("type {}", i.ident);
        }
        syn::Item::Const(i) => {
            name = named(&i.ident);
            label = format!("const {}", i.ident);
        }
        syn::Item::Static(i) => {
            name = named(&i.ident);
            label = format!("static {}", i.ident);
        }
        _ => {}
    }
    if !matches!(item, syn::Item::Use(_) | syn::Item::Impl(_)) {
        walk(item.to_token_stream(), &mut paths);
    }
    Item {
        name,
        modpath: Vec::new(),
        inner: Vec::new(),
        trait_impl: matches!(item, syn::Item::Impl(i) if i.trait_.is_some())
            && header_crates.is_empty(),
        self_ty,
        label,
        leaves: leaves_of,
        header_crates,
        crates_named: crates_in(&paths),
        paths,
    }
}

/// One file to scan.
#[derive(Clone, Copy)]
struct Source<'a> {
    /// What a finding calls the file.
    file: &'a str,
    /// The feature module it is, or none for a session file.
    module: Option<&'a str>,
    text: &'a str,
}

/// A feature module's file.
fn feature<'a>(module: &'a str, text: &'a str) -> Source<'a> {
    Source {
        file: module,
        module: Some(module),
        text,
    }
}

/// A session file, all of whose items are neutral.
fn session<'a>(file: &'a str, text: &'a str) -> Source<'a> {
    Source {
        file,
        module: None,
        text,
    }
}

/// Collects the `use` items nested in an item's body, at any depth.
struct Uses(Vec<Leaf>);

impl VisitMut for Uses {
    fn visit_item_use_mut(&mut self, item: &mut syn::ItemUse) {
        leaves(&item.tree, &mut Vec::new(), &mut self.0);
    }
}

/// A file's production items, each with the inline modules around it.
struct Parsed {
    file: String,
    module: Option<String>,
    items: Vec<Item>,
    /// The local names this file's `use` items bind, with what they import and
    /// the inline module they are in.
    bindings: Vec<(String, Vec<String>, Vec<String>)>,
    /// What its glob imports import from, and the inline module they are in.
    globs: Vec<(Vec<String>, Vec<String>)>,
}

#[allow(clippy::wildcard_enum_match_arm)] // syn's enums are `non_exhaustive`.
fn flatten(items: Vec<syn::Item>, modpath: &[String], out: &mut Vec<Item>) {
    for item in items {
        match item {
            syn::Item::Mod(m) => {
                let inner: Vec<String> = modpath
                    .iter()
                    .cloned()
                    .chain([m.ident.to_string()])
                    .collect();
                flatten(
                    m.content.map(|(_, items)| items).unwrap_or_default(),
                    &inner,
                    out,
                );
            }
            mut other => {
                let mut uses = Uses(Vec::new());
                if !matches!(other, syn::Item::Use(_)) {
                    uses.visit_item_mut(&mut other);
                }
                out.push(Item {
                    modpath: modpath.to_vec(),
                    inner: uses.0,
                    ..describe(&other)
                });
            }
        }
    }
}

fn parse(source: Source) -> Parsed {
    let mut file = syn::parse_file(source.text)
        .unwrap_or_else(|e| panic!("{} does not parse: {e}", source.file));
    Production.visit_file_mut(&mut file);
    let mut items = Vec::new();
    flatten(file.items, &[], &mut items);
    let mut bindings = Vec::new();
    let mut globs = Vec::new();
    for item in &items {
        for leaf in &item.leaves {
            match &leaf.local {
                Some(local) => {
                    bindings.push((local.clone(), leaf.path.clone(), item.modpath.clone()));
                }
                None => globs.push((leaf.path.clone(), item.modpath.clone())),
            }
        }
    }
    Parsed {
        file: source.file.to_owned(),
        module: source.module.map(str::to_owned),
        items,
        bindings,
        globs,
    }
}

/// The names a path can start with that are another crate's, not this one's: a
/// dependency of `pbps-cli`, an engine crate, or the standard library. A path
/// that starts with one never refers to a feature item (`pbps_pg::data_triggers`
/// is the engine crate's module, not the feature module of that name).
fn external_crates(manifest: &str) -> BTreeSet<String> {
    let mut names: BTreeSet<String> = engine_crates().into_iter().map(str::to_owned).collect();
    names.extend(["std", "core", "alloc"].map(str::to_owned));
    let mut dependencies = false;
    for line in manifest.lines().map(str::trim) {
        if line.starts_with('[') {
            dependencies = line.trim_end_matches(']').ends_with("dependencies");
        } else if dependencies {
            let key = line.split(['=', '.', ' ']).next().unwrap_or_default();
            if !key.is_empty() && !key.starts_with('#') {
                names.insert(key.replace('-', "_"));
            }
        }
    }
    names
}

/// A feature item: its module and its identity in the file.
type Target = (String, Vec<String>);

/// The engine crate each item of each file belongs to, as far as is known; none
/// for neutral.
type Owners = Vec<Vec<Vec<&'static str>>>;

/// Every scanned file at once, so that who calls an item is read across files.
struct Graph {
    files: Vec<Parsed>,
    /// The identities of each feature module's items.
    names: BTreeMap<String, BTreeSet<Vec<String>>>,
    /// What a path cannot start with if it names a feature item.
    external: BTreeSet<String>,
    /// The feature items each item mentions.
    mentions: Vec<Vec<BTreeSet<Target>>>,
}

impl Graph {
    fn new(sources: &[Source]) -> Self {
        let files: Vec<Parsed> = sources.iter().copied().map(parse).collect();
        let mut names: BTreeMap<String, BTreeSet<Vec<String>>> = BTreeMap::new();
        for file in &files {
            if let Some(module) = &file.module {
                names
                    .entry(module.clone())
                    .or_default()
                    .extend(file.items.iter().filter_map(Item::identity));
            }
        }
        let mut graph = Graph {
            files: Vec::new(),
            names,
            external: external_crates(include_str!("../../../Cargo.toml")),
            mentions: Vec::new(),
        };
        graph.mentions = files
            .iter()
            .map(|file| {
                file.items
                    .iter()
                    .map(|i| graph.referents(file, i))
                    .collect()
            })
            .collect();
        graph.files = files;
        graph
    }

    /// The feature items `path` names through `<module>::<identity>`, wherever
    /// the path is written; a glob import of a module names all of its items.
    fn by_module(&self, path: &[String], glob: bool, out: &mut BTreeSet<Target>) {
        if path
            .first()
            .is_some_and(|first| self.external.contains(first))
        {
            return;
        }
        for (at, segment) in path.iter().enumerate() {
            let Some(names) = self.names.get(segment) else {
                continue;
            };
            let rest = &path[at + 1..];
            out.extend(
                names
                    .iter()
                    .filter(|id| {
                        (rest.is_empty() && glob) || (!rest.is_empty() && rest.starts_with(id))
                    })
                    .map(|id| (segment.clone(), id.clone())),
            );
        }
    }

    /// The items of the feature module `module` that `path` names, written
    /// inside its inline module `modpath`: by name, through `self::` and
    /// `super::`, and `Self` for `self_ty`.
    fn local(
        &self,
        (module, modpath): (&str, &[String]),
        self_ty: Option<&str>,
        path: &[String],
        out: &mut BTreeSet<Target>,
    ) {
        let Some(names) = self.names.get(module) else {
            return;
        };
        let mut full = modpath.to_vec();
        let rest = match path[0].as_str() {
            "crate" => return,
            "self" => &path[1..],
            "super" => {
                let ups = path.iter().take_while(|s| *s == "super").count();
                if ups > full.len() {
                    return;
                }
                full.truncate(full.len() - ups);
                &path[ups..]
            }
            "Self" => {
                let Some(ty) = self_ty else { return };
                full.push(ty.to_owned());
                &path[1..]
            }
            _ => path,
        };
        full.extend(rest.iter().cloned());
        out.extend(
            names
                .iter()
                .filter(|id| full.starts_with(id))
                .map(|id| (module.to_owned(), id.clone())),
        );
    }

    /// The feature items `path`, written in `item` of `file`, names.
    fn resolve(&self, file: &Parsed, item: &Item, path: &[String], out: &mut BTreeSet<Target>) {
        self.by_module(path, false, out);
        if let Some(module) = &file.module {
            self.local((module, &item.modpath), item.self_ty.as_deref(), path, out);
        }
    }

    /// The feature items `item` of `file` mentions.
    fn referents(&self, file: &Parsed, item: &Item) -> BTreeSet<Target> {
        let mut out = BTreeSet::new();
        if item.is_use() {
            // A session file's import is neutral code naming the item. A
            // feature file's only binds a name: the items that use the name
            // are the mentions.
            if file.module.is_none() {
                for leaf in &item.leaves {
                    self.by_module(&leaf.path, leaf.glob, &mut out);
                }
            }
            return out;
        }
        // What is in scope: the file's imports in the item's module, and the
        // ones written inside the item.
        let local_uses = || item.inner.iter().filter(|l| l.local.is_some());
        let bound = |name: &String| {
            let file_level = file
                .bindings
                .iter()
                .filter(|(local, _, modpath)| local == name && *modpath == item.modpath)
                .map(|(_, imported, _)| imported);
            let inner = local_uses()
                .filter(|l| l.local.as_ref() == Some(name))
                .map(|l| &l.path);
            file_level.chain(inner).collect::<Vec<_>>()
        };
        let globs = file
            .globs
            .iter()
            .filter(|(_, modpath)| *modpath == item.modpath)
            .map(|(glob, _)| glob)
            .chain(item.inner.iter().filter(|l| l.glob).map(|l| &l.path))
            .collect::<Vec<_>>();
        for path in &item.paths {
            let imports = bound(&path[0]);
            if !imports.is_empty() {
                // An imported name means what the import says; the path as
                // written is not read on its own.
                for imported in imports {
                    let full: Vec<String> = imported.iter().chain(&path[1..]).cloned().collect();
                    self.resolve(file, item, &full, &mut out);
                }
            } else if !self.external.contains(&path[0]) {
                self.resolve(file, item, path, &mut out);
                for glob in &globs {
                    let full: Vec<String> = glob.iter().chain(path).cloned().collect();
                    self.resolve(file, item, &full, &mut out);
                }
            }
        }
        out
    }

    /// Which engine crate each item belongs to, by reachability over what
    /// items mention. An engine's block is a root of its crate; a session item,
    /// and an item nothing mentions, is a neutral root. An item is a crate's
    /// when that crate's roots reach it and no other crate's root and no
    /// neutral root does; everything else is neutral. A cycle of helpers is
    /// judged by who reaches it from outside. `sessions` says whether session
    /// files count: their items are all neutral roots.
    fn owners(&self, sessions: bool) -> Owners {
        let counts = |f: usize| sessions || self.files[f].module.is_some();
        let shape = |fill: bool| -> Vec<Vec<bool>> {
            self.files
                .iter()
                .map(|file| vec![fill; file.items.len()])
                .collect()
        };
        let mut mentioned = shape(false);
        let mut edges: Vec<Vec<Vec<(usize, usize)>>> = Vec::new();
        for (g, other) in self.files.iter().enumerate() {
            let mut of_file = Vec::new();
            for (j, user) in other.items.iter().enumerate() {
                let mut to = Vec::new();
                for (module, id) in self.mentions[g][j].iter().filter(|_| counts(g)) {
                    for (f, file) in self.files.iter().enumerate() {
                        for (i, item) in file.items.iter().enumerate() {
                            // `struct X;` and `impl X { .. }` are one thing.
                            if file.module.as_ref() == Some(module)
                                && item.identity().as_ref() == Some(id)
                                && !(f == g && item.identity() == user.identity())
                            {
                                to.push((f, i));
                                mentioned[f][i] = true;
                            }
                        }
                    }
                }
                of_file.push(to);
            }
            edges.push(of_file);
        }
        let reach = |roots: Vec<(usize, usize)>| {
            let mut seen = shape(false);
            let mut todo = roots;
            while let Some((f, i)) = todo.pop() {
                if !std::mem::replace(&mut seen[f][i], true) {
                    todo.extend(&edges[f][i]);
                }
            }
            seen
        };
        let nodes: Vec<(usize, usize)> = self
            .files
            .iter()
            .enumerate()
            .flat_map(|(f, file)| (0..file.items.len()).map(move |i| (f, i)))
            .collect();
        let item = |(f, i): (usize, usize)| &self.files[f].items[i];
        let neutral = reach(
            nodes
                .iter()
                .copied()
                .filter(|&(f, i)| {
                    counts(f)
                        && (self.files[f].module.is_none()
                            || item((f, i)).trait_impl
                            || (!item((f, i)).is_engine_block() && !mentioned[f][i]))
                })
                .collect(),
        );
        let mut owners: Owners = self
            .files
            .iter()
            .map(|file| file.items.iter().map(|i| i.header_crates.clone()).collect())
            .collect();
        for krate in engine_crates() {
            let seen = reach(
                nodes
                    .iter()
                    .copied()
                    .filter(|&n| item(n).header_crates.contains(&krate))
                    .collect(),
            );
            for (f, i) in nodes.iter().copied() {
                if seen[f][i] && !neutral[f][i] && !item((f, i)).is_engine_block() {
                    owners[f][i].push(krate);
                }
            }
        }
        owners
    }

    /// Every item of a feature file that names an engine crate and does not
    /// belong to one engine crate's own blocks, as `file.rs: item`.
    fn flagged(&self) -> Vec<String> {
        let owners = self.owners(true);
        let mut found = Vec::new();
        for (f, file) in self.files.iter().enumerate() {
            if file.module.is_none() {
                continue;
            }
            for (i, item) in file.items.iter().enumerate() {
                if item.is_engine_block() || item.crates_named.is_empty() {
                    continue;
                }
                // `struct X;` and `impl X { .. }` are one thing with one owner.
                // A trait `impl` is its own thing: it is neutral by itself.
                let crates = file
                    .items
                    .iter()
                    .enumerate()
                    .find(|(j, other)| {
                        item.name.is_some()
                            && !item.trait_impl
                            && other.identity() == item.identity()
                            && owners[f][*j].len() == 1
                    })
                    .map_or(&owners[f][i], |(j, _)| &owners[f][j]);
                if item.is_use() || crates.len() != 1 {
                    found.push(format!("{}.rs: {}", file.file, item.label));
                }
            }
        }
        found
    }

    /// Every item of the session file `file` that mentions a feature item the
    /// engines' own blocks alone use, as `file.rs: item`.
    fn session_reaches(&self, file: &str) -> Vec<String> {
        let owners = self.owners(false);
        let mut found = Vec::new();
        for (f, parsed) in self.files.iter().enumerate() {
            if parsed.module.is_some() || parsed.file != file {
                continue;
            }
            for (i, item) in parsed.items.iter().enumerate() {
                let reaches = self.mentions[f][i].iter().any(|(module, id)| {
                    self.files.iter().enumerate().any(|(g, other)| {
                        other.module.as_ref() == Some(module)
                            && other.items.iter().enumerate().any(|(j, it)| {
                                it.identity().as_ref() == Some(id) && owners[g][j].len() == 1
                            })
                    })
                });
                if reaches {
                    found.push(format!("{file}.rs: {}", item.label));
                }
            }
        }
        found
    }
}

/// What the feature files of `sources` leave neutral that names an engine.
fn flagged(sources: &[Source]) -> Vec<String> {
    Graph::new(sources).flagged()
}

/// The first engine crate `source`'s production code names, comments and test
/// code aside.
fn engine_crate_named(source: &str) -> Option<&'static str> {
    Graph::new(&[session("source", source)])
        .files
        .iter()
        .flat_map(|file| &file.items)
        .find_map(|item| item.crates_named.first().copied())
}

/// The engine layer's own files that neutral code is made of, read from disk.
struct Tree(Vec<(String, Option<String>, String)>);

impl Tree {
    /// The two session files and every feature file, the latter read from the
    /// directory so that a new module is covered without a line here.
    /// `generated_columns/release_tests.rs` is a test module in a subdirectory.
    fn read() -> Self {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/src/engine/features");
        let mut files = vec![
            (
                "plan_session".to_owned(),
                None,
                include_str!("../../engine/plan_session.rs").to_owned(),
            ),
            (
                "apply_session".to_owned(),
                None,
                include_str!("../../engine/apply_session.rs").to_owned(),
            ),
        ];
        let mut features: Vec<(String, Option<String>, String)> = std::fs::read_dir(dir)
            .expect("the feature directory is readable")
            .map(|entry| entry.expect("an entry").path())
            .filter(|path| path.extension().is_some_and(|e| e == "rs"))
            .map(|path| {
                let name = path.file_stem().unwrap().to_string_lossy().into_owned();
                let text = std::fs::read_to_string(&path).expect("a readable file");
                (name.clone(), Some(name), text)
            })
            .collect();
        features.sort();
        files.extend(features);
        Tree(files)
    }

    fn sources(&self) -> Vec<Source<'_>> {
        self.0
            .iter()
            .map(|(file, module, text)| Source {
                file,
                module: module.as_deref(),
                text,
            })
            .collect()
    }
}

#[test]
fn the_planning_session_names_no_engine_crate() {
    let tree = Tree::read();
    let sources = tree.sources();
    let plan = sources.iter().find(|s| s.file == "plan_session").unwrap();
    assert_eq!(engine_crate_named(plan.text), None);
    assert_eq!(
        Graph::new(&sources).session_reaches("plan_session"),
        Vec::<String>::new()
    );
}

#[test]
fn the_apply_session_names_no_engine_crate() {
    let tree = Tree::read();
    let sources = tree.sources();
    let apply = sources.iter().find(|s| s.file == "apply_session").unwrap();
    assert_eq!(engine_crate_named(apply.text), None);
    assert_eq!(
        Graph::new(&sources).session_reaches("apply_session"),
        Vec::<String>::new()
    );
}

#[test]
fn the_neutral_parts_of_every_feature_module_name_no_engine_crate() {
    let tree = Tree::read();
    let found = flagged(&tree.sources());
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
    let mut read: Vec<String> = Tree::read()
        .0
        .into_iter()
        .filter_map(|(_, module, _)| module)
        .collect();
    read.sort();
    let mut declared_sorted = declared.clone();
    declared_sorted.sort();
    assert!(!declared.is_empty());
    assert_eq!(read, declared_sorted);
}

#[test]
fn the_engine_crate_list_has_one_crate_per_dialect_and_each_is_a_dependency() {
    let crates = engine_crates();
    assert_eq!(crates.len(), pbps_config::DialectName::ALL.len());
    assert_eq!(
        crates.iter().collect::<BTreeSet<_>>().len(),
        crates.len(),
        "two dialects must not share a crate"
    );
    let manifest = include_str!("../../../Cargo.toml");
    for krate in &crates {
        assert!(
            declares_dependency(manifest, &krate.replace('_', "-")),
            "{krate} is not a dependency of pbps-cli"
        );
    }
}

#[test]
fn a_dependency_is_one_listed_under_dependencies_and_nothing_else() {
    let manifest = "[dependencies]\npbps-pg.workspace = true\npbps-sqlite = { workspace = true }\n\
                    \n[dev-dependencies]\npbps-mssql = { workspace = true }\n\
                    \n[target.'cfg(unix)'.dependencies]\npbps-other.workspace = true\n";
    assert!(declares_dependency(manifest, "pbps-pg"));
    assert!(declares_dependency(manifest, "pbps-sqlite"));
    // Negative: absent, only a dev dependency, only a target one, and a longer
    // name that merely starts with the crate's.
    assert!(!declares_dependency(manifest, "pbps-nope"));
    assert!(!declares_dependency(manifest, "pbps-mssql"));
    assert!(!declares_dependency(manifest, "pbps-other"));
    assert!(!declares_dependency(manifest, "pbps"));
    assert!(!declares_dependency(
        "[dependencies]\npbps-pgx.workspace = true\n",
        "pbps-pg"
    ));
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
        // A `use`, a type, a bound and a macro argument are all code.
        ("use pbps_pg::roles::X;", "pbps_pg"),
        ("struct S { held: pbps_pg::Held }", "pbps_pg"),
        ("fn f<T: pbps_mssql::Marker>() {}", "pbps_mssql"),
        ("fn f() { let _ = vec![pbps_pg::X]; }", "pbps_pg"),
        (
            "fn f() { let _ = format!(\"{}\", pbps_sqlite::Y); }",
            "pbps_sqlite",
        ),
        (
            "fn f(k: u8) -> bool { matches!(k, pbps_pg::K::A) }",
            "pbps_pg",
        ),
    ] {
        assert_eq!(engine_crate_named(source), Some(crate_name), "{source}");
    }
    // Comments, doc comments, attribute arguments, strings, test-only items at
    // any depth, and longer names are not the crate.
    for source in [
        "// pbps_pg::x();\nfn f() {}",
        "/// pbps_pg::x()\nfn f() {}",
        "//! pbps_pg\nfn f() {}",
        "#[allow(dead_code, reason = \"pbps_pg\")]\nfn f() {}",
        "#[doc = \"pbps_pg\"]\nfn f() {}",
        "fn f() { let _ = \"pbps_pg::x\"; }",
        "fn f() { /* pbps_pg::x() */ }",
        "fn f() {}\n#[cfg(test)]\nmod tests {\n    fn t() { pbps_sqlite::x(); }\n}\nfn g() {}",
        "fn f() { pbps_pgx::x(); }",
        "fn f() { x.pbps_pg(); }",
        // Test-only items deep inside production ones.
        "struct S;\nimpl S {\n    #[cfg(test)]\n    fn t() { pbps_pg::x(); }\n}",
        "fn f() {\n    #[cfg(test)]\n    let _ = pbps_pg::x();\n    #[cfg(test)]\n    fn t() { pbps_pg::y(); }\n}",
        "#[cfg(all(test, unix))]\nfn t() { pbps_pg::x(); }",
        "#[test]\nfn t() { pbps_pg::x(); }",
        "trait T {\n    #[cfg(test)]\n    fn t() { pbps_pg::x(); }\n}",
    ] {
        assert_eq!(engine_crate_named(source), None, "{source}");
    }
    // Negative: `not(test)` is production code, and so is the code after a
    // test-only item.
    assert_eq!(
        engine_crate_named("#[cfg(not(test))]\nfn f() { pbps_pg::x(); }"),
        Some("pbps_pg")
    );
    assert_eq!(
        engine_crate_named("#[cfg(any(test, unix))]\nfn f() { pbps_pg::x(); }"),
        Some("pbps_pg")
    );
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
    let flagged = |source: String| flagged(&[feature("m", &source)]);
    // A helper only one engine's block calls is that engine's.
    assert!(flagged(format!("{pg_block}{helper}")).is_empty());
    // Negative: the same helper called by a second engine's block is shared.
    assert_eq!(
        flagged(format!("{pg_block}{lite_block}{helper}")),
        ["m.rs: fn helper"]
    );
    // Negative: or by a neutral `Absent`.
    let absent = "impl<E> Feature<E> for Absent {\n    fn a() { helper(); }\n}\n";
    assert_eq!(
        flagged(format!("{pg_block}{absent}{helper}")),
        ["m.rs: fn helper"]
    );
    // Negative: or by nothing at all.
    assert_eq!(flagged(helper.to_owned()), ["m.rs: fn helper"]);
    // A `use` that names a crate is flagged even when only one engine uses it.
    assert_eq!(
        flagged("use pbps_pg::roles::X;\nimpl Feature<pbps_pg::Postgres> for Postgres {\n    fn a(_: X) {}\n}\n".into()),
        ["m.rs: use pbps_pg::roles::X"]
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
        ["m.rs: fn f"]
    );
    assert!(flagged("#[cfg(test)]\nfn t() { pbps_pg::x(); }".into()).is_empty());
    assert!(flagged(pg_block.replace("helper();", "")).is_empty());
    // An `impl` whose header names a crate is the engine's, whatever its target.
    assert!(
        flagged("impl From<pbps_pg::K> for crate::dependents::K {\n    fn from(_: pbps_pg::K) -> Self { todo!() }\n}\n".into())
            .is_empty()
    );
}

/// The inherent block and the engine's own block of a feature module `m`.
const MSSQL_HELPER: &str = "struct Mssql;\n\
    impl Mssql {\n    fn helper() { pbps_mssql::x(); }\n}\n\
    impl Feature<pbps_mssql::Mssql> for Mssql {\n    fn a() { Self::helper(); }\n}\n";

#[test]
fn a_caller_in_another_file_makes_an_engines_helper_neutral() {
    let engine_only = [feature("m", MSSQL_HELPER)];
    // Positive: with no caller outside the engine's block, nothing is flagged.
    assert!(flagged(&engine_only).is_empty());
    // A session file calling it through the module path.
    let called = session("plan_session", "fn f() { features::m::Mssql::helper(); }");
    assert_eq!(
        flagged(&[called, feature("m", MSSQL_HELPER)]),
        ["m.rs: impl Mssql"]
    );
    // The call as the review wrote it: `m::Mssql::helper()`.
    let short = session("plan_session", "fn f() { m::Mssql::helper(); }");
    assert_eq!(
        flagged(&[short, feature("m", MSSQL_HELPER)]),
        ["m.rs: impl Mssql"]
    );
    // Through an import, plain, in a group, aliased, and by glob.
    for import in [
        "use crate::engine::features::m::Mssql;\nfn f() { Mssql::helper(); }",
        "use crate::engine::features::m::{Mssql};\nfn f() { Mssql::helper(); }",
        "use crate::engine::features::m::{Feature, Mssql as M};\nfn f() { M::helper(); }",
        "use crate::engine::features::m::*;\nfn f() { Mssql::helper(); }",
    ] {
        assert_eq!(
            flagged(&[session("apply_session", import), feature("m", MSSQL_HELPER)]),
            ["m.rs: impl Mssql"],
            "{import}"
        );
    }
    // Negative: a call to another module's item of the same name, or code that
    // only mentions the module, does not reach this one.
    for unrelated in [
        "fn f() { other::Mssql::helper(); }",
        "use crate::engine::features::other::Mssql;\nfn f() { Mssql::helper(); }",
        "fn f() { m::Other::helper(); }",
        "fn f() { let m = 1; }",
    ] {
        assert!(
            flagged(&[
                session("plan_session", unrelated),
                feature("m", MSSQL_HELPER),
                feature("other", "struct Mssql;"),
            ])
            .is_empty(),
            "{unrelated}"
        );
    }
    // A sibling feature module's neutral code calls it too.
    let sibling = feature(
        "n",
        "impl Absent {\n    fn g() { m::Mssql::helper(); }\n}\n",
    );
    assert_eq!(
        flagged(&[sibling, feature("m", MSSQL_HELPER)]),
        ["m.rs: impl Mssql"]
    );
}

#[test]
fn a_helper_two_engines_in_different_files_call_is_shared() {
    let pg_caller =
        "impl Feature<pbps_pg::Postgres> for Postgres {\n    fn a() { m::Mssql::helper(); }\n}\n";
    assert_eq!(
        flagged(&[feature("n", pg_caller), feature("m", MSSQL_HELPER)]),
        ["m.rs: impl Mssql"]
    );
    // Through an import of the other module's item.
    let imported = "use super::m::Mssql;\nimpl Feature<pbps_pg::Postgres> for Postgres {\n    fn a() { Mssql::helper(); }\n}\n";
    assert_eq!(
        flagged(&[feature("n", imported), feature("m", MSSQL_HELPER)]),
        ["m.rs: impl Mssql"]
    );
    // Negative: the same engine calling its own helper from another file is
    // still that engine's, and so is a call that merely names the module.
    let same =
        "impl Feature<pbps_mssql::Mssql> for Mssql {\n    fn a() { m::Mssql::helper(); }\n}\n";
    assert!(flagged(&[feature("n", same), feature("m", MSSQL_HELPER)]).is_empty());
    assert!(
        flagged(&[
            feature(
                "n",
                "impl Feature<pbps_pg::Postgres> for Postgres {\n    fn a() { m::other(); }\n}\n"
            ),
            feature("m", MSSQL_HELPER),
        ])
        .is_empty()
    );
}

#[test]
fn a_session_file_may_not_reach_an_item_only_an_engine_uses() {
    let engine_only = [feature("m", MSSQL_HELPER)];
    let sources = |plan: &'static str| {
        let mut all = vec![session("plan_session", plan)];
        all.extend(engine_only);
        all
    };
    assert!(
        Graph::new(&sources("fn f() { let _ = 1; }"))
            .session_reaches("plan_session")
            .is_empty()
    );
    assert_eq!(
        Graph::new(&sources("fn f() { m::Mssql::helper(); }")).session_reaches("plan_session"),
        ["plan_session.rs: fn f"]
    );
    // Negative: another session file's reach is not this one's.
    assert!(
        Graph::new(&sources("fn f() { m::Mssql::helper(); }"))
            .session_reaches("apply_session")
            .is_empty()
    );
}

#[test]
fn an_impls_owner_is_read_from_its_header_and_not_from_a_comment() {
    // A comment on the line that holds the brace names an engine; the body is
    // neutral code that calls one.
    let comment = "impl Absent { // unlike pbps_pg\n    fn f() { pbps_pg::x(); }\n}\n";
    assert_eq!(flagged(&[feature("m", comment)]), ["m.rs: impl Absent"]);
    // The same through a block comment, a doc comment and a comment line
    // between the header and the brace.
    for source in [
        "impl Absent { /* unlike pbps_pg */\n    fn f() { pbps_pg::x(); }\n}\n",
        "/// Unlike pbps_pg.\nimpl Absent {\n    fn f() { pbps_pg::x(); }\n}\n",
        "impl Absent\n// unlike pbps_pg\n{\n    fn f() { pbps_pg::x(); }\n}\n",
    ] {
        assert_eq!(
            flagged(&[feature("m", source)]),
            ["m.rs: impl Absent"],
            "{source}"
        );
    }
    // Negative: a name in a comment or a string only is not a use of the crate.
    for source in [
        "impl Absent { // unlike pbps_pg\n    fn f() {}\n}\n",
        "impl Absent {\n    fn f() { let _ = \"pbps_pg::x\"; } // pbps_pg\n}\n",
        "/// Not `pbps_pg::x`.\nfn f() {}\n",
    ] {
        assert!(flagged(&[feature("m", source)]).is_empty(), "{source}");
    }
    // The header decides: generics, the trait path, the self type and a where
    // clause each make the block the engine's, and the body cannot.
    for header in [
        "impl<T: pbps_pg::K> Feature<T> for Postgres",
        "impl Feature<pbps_pg::Postgres> for Postgres",
        "impl Feature<E> for pbps_pg::Postgres",
        "impl<T> Feature<T> for Postgres where T: pbps_pg::K",
    ] {
        let block = format!("{header} {{\n    fn f() {{ pbps_pg::x(); }}\n}}\n");
        assert!(flagged(&[feature("m", &block)]).is_empty(), "{header}");
    }
    // Negative: a block whose header names no crate is not, however much its
    // body does.
    assert_eq!(
        flagged(&[feature(
            "m",
            "impl<E> Feature<E> for Postgres {\n    fn f() { pbps_pg::x(); }\n}\n"
        )]),
        ["m.rs: impl Feature for Postgres"]
    );
}

#[test]
fn an_engine_path_inside_a_macro_call_is_code() {
    for body in [
        "let _ = vec![pbps_pg::X];",
        "let _ = format!(\"{}\", pbps_pg::roles::x());",
        "assert!(matches!(k, pbps_pg::K::A | pbps_pg::K::B));",
        "let _ = vec![vec![pbps_pg::X]];",
    ] {
        let source = format!("fn neutral() {{ {body} }}\n");
        assert_eq!(
            flagged(&[feature("m", &source)]),
            ["m.rs: fn neutral"],
            "{body}"
        );
    }
    // Negative: the same macros in an engine's own block, or with the name in
    // the string, are not findings.
    assert!(
        flagged(&[feature(
            "m",
            "impl Feature<pbps_pg::Postgres> for Postgres {\n    fn a() { let _ = vec![pbps_pg::X]; }\n}\n"
        )])
        .is_empty()
    );
    assert!(
        flagged(&[feature(
            "m",
            "fn f() { let _ = format!(\"pbps_pg::x {}\", 1); }\n"
        )])
        .is_empty()
    );
}

#[test]
fn a_module_alias_in_a_session_file_is_resolved() {
    let pg = "struct Postgres;\nimpl Postgres {\n    fn target() { pbps_pg::x(); }\n}\n\
              impl Feature<pbps_pg::Postgres> for Postgres {\n    fn a() { Self::target(); }\n}\n";
    for import in [
        "use crate::engine::features::extensions as ext;\nfn f() { ext::Postgres::target(); }",
        "use crate::engine::features::{extensions as ext};\nfn f() { ext::Postgres::target(); }",
    ] {
        let sources = [session("plan_session", import), feature("extensions", pg)];
        assert_eq!(
            flagged(&sources),
            ["extensions.rs: impl Postgres"],
            "{import}"
        );
        assert_eq!(
            Graph::new(&sources).session_reaches("plan_session"),
            ["plan_session.rs: fn f"],
            "{import}"
        );
    }
    // Negative: an alias of an unrelated module reaches nothing.
    let other = "use crate::engine::features::other as ext;\nfn f() { ext::Postgres::target(); }";
    let sources = [
        session("plan_session", other),
        feature("extensions", pg),
        feature("other", "struct Postgres;"),
    ];
    assert!(flagged(&sources).is_empty());
    assert!(
        Graph::new(&sources)
            .session_reaches("plan_session")
            .is_empty()
    );
}

#[test]
fn an_inline_module_keeps_its_path_in_a_helpers_identity() {
    let block = |call: &str| {
        format!("impl Feature<pbps_pg::Postgres> for Postgres {{\n    fn a() {{ {call}; }}\n}}\n")
    };
    let helper = "mod helpers {\n    pub(super) fn vet() { pbps_pg::x(); }\n}\n";
    // Only the engine's block calls it, through the module path.
    assert!(
        flagged(&[feature(
            "m",
            &format!("{helper}{}", block("helpers::vet()"))
        )])
        .is_empty()
    );
    // Negative: the same helper also called from `Absent` is neutral.
    let absent = "impl Absent {\n    fn a() { helpers::vet(); }\n}\n";
    assert_eq!(
        flagged(&[feature(
            "m",
            &format!("{helper}{}{absent}", block("helpers::vet()"))
        )]),
        ["m.rs: fn vet"]
    );
    // `vet` and `self::vet` inside the module, `super::vet` from inside it.
    let inside = "mod helpers {\n    fn vet() { pbps_pg::x(); }\n    pub fn go() { vet(); self::vet(); }\n}\n";
    assert!(flagged(&[feature("m", &format!("{inside}{}", block("helpers::go()")))]).is_empty());
    let up = "fn vet() { pbps_pg::x(); }\nmod helpers {\n    pub fn go() { super::vet(); }\n}\n";
    assert!(flagged(&[feature("m", &format!("{up}{}", block("helpers::go()")))]).is_empty());
    // Negative: nothing calls `go`, so what it reaches is neutral.
    assert_eq!(flagged(&[feature("m", up)]), ["m.rs: fn vet"]);
    // Negative: a top-level `vet` is another item than `helpers::vet`.
    let twin = format!(
        "{helper}fn vet() {{ pbps_pg::y(); }}\n{}",
        block("helpers::vet()")
    );
    assert_eq!(flagged(&[feature("m", &twin)]), ["m.rs: fn vet"]);
}

#[test]
fn a_test_only_expression_or_macro_statement_is_not_production() {
    for stmt in ["pbps_pg::Postgres::new();", "vec![pbps_pg::X];"] {
        let source = |attr: &str| format!("fn neutral() {{\n    {attr}\n    {stmt}\n}}\n");
        assert!(
            flagged(&[feature("m", &source("#[cfg(test)]"))]).is_empty(),
            "{stmt}"
        );
        assert_eq!(
            flagged(&[feature("m", &source(""))]),
            ["m.rs: fn neutral"],
            "{stmt}"
        );
        // Negative: `cfg(not(test))` is production.
        assert_eq!(
            flagged(&[feature("m", &source("#[cfg(not(test))]"))]),
            ["m.rs: fn neutral"],
            "{stmt}"
        );
    }
}

#[test]
fn helpers_that_call_each_other_are_judged_by_who_reaches_them_from_outside() {
    let cycle = "fn a() { b(); pbps_pg::x(); }\nfn b() { a(); pbps_pg::y(); }\n";
    let caller = |engine: &str, ty: &str| {
        format!("impl Feature<{engine}> for {ty} {{\n    fn f() {{ a(); }}\n}}\n")
    };
    let pg = caller("pbps_pg::Postgres", "Postgres");
    assert!(flagged(&[feature("m", &format!("{cycle}{pg}"))]).is_empty());
    // Negative: a neutral caller, a second engine's block, or no caller at all.
    let both = ["m.rs: fn a", "m.rs: fn b"];
    let absent = caller("E", "Absent");
    assert_eq!(
        flagged(&[feature("m", &format!("{cycle}{pg}{absent}"))]),
        both
    );
    let mssql = caller("pbps_mssql::Mssql", "Mssql");
    assert_eq!(
        flagged(&[feature("m", &format!("{cycle}{pg}{mssql}"))]),
        both
    );
    assert_eq!(flagged(&[feature("m", cycle)]), both);
}

#[test]
fn a_use_written_inside_a_function_binds_its_alias() {
    let pg = "struct Postgres;\nimpl Postgres {\n    fn target() { pbps_pg::x(); }\n}\n\
              impl Feature<pbps_pg::Postgres> for Postgres {\n    fn a() { Self::target(); }\n}\n";
    for session_source in [
        "fn f() {\n    use crate::engine::features::extensions as ext;\n    ext::Postgres::target();\n}",
        "use crate::engine::features::extensions as ext;\nfn f() { ext::Postgres::target(); }",
    ] {
        let sources = [
            session("plan_session", session_source),
            feature("extensions", pg),
        ];
        assert_eq!(
            flagged(&sources),
            ["extensions.rs: impl Postgres"],
            "{session_source}"
        );
        assert_eq!(
            Graph::new(&sources).session_reaches("plan_session"),
            ["plan_session.rs: fn f"],
            "{session_source}"
        );
    }
    // Negative: an alias of an unrelated module, and a name the function
    // never imported.
    for session_source in [
        "fn f() {\n    use crate::engine::features::other as ext;\n    ext::Postgres::target();\n}",
        "fn f() {\n    use crate::engine::features::extensions as ext;\n}\nfn g() { ext::Postgres::target(); }",
    ] {
        let sources = [
            session("plan_session", session_source),
            feature("extensions", pg),
            feature("other", "struct Postgres;"),
        ];
        assert!(flagged(&sources).is_empty(), "{session_source}");
        assert!(
            Graph::new(&sources)
                .session_reaches("plan_session")
                .is_empty()
        );
    }
}

#[test]
fn a_path_rooted_in_another_crate_is_not_a_feature_item() {
    let m = "fn helper() { pbps_pg::x(); }\n\
             impl Feature<pbps_pg::Postgres> for Postgres {\n    fn a() { helper(); }\n}\n";
    let absent =
        |call: &str| format!("impl<E> Feature<E> for Absent {{\n    fn a() {{ {call}; }}\n}}\n");
    // Another crate's module of the same name, called or imported, is not the
    // feature module's: the helper stays the engine's.
    for call in [
        absent("pbps_model::m::helper()"),
        format!("use pbps_model::m;\n{}", absent("m::helper()")),
        format!("use std::m::*;\n{}", absent("pbps_model::m::helper()")),
    ] {
        assert!(
            flagged(&[feature("m", m), feature("n", &call)]).is_empty(),
            "{call}"
        );
    }
    assert_eq!(
        flagged(&[
            feature("m", m),
            feature("n", &absent("pbps_pg::m::helper()"))
        ]),
        ["n.rs: impl Feature for Absent"]
    );
    // Negative: the same call rooted in this crate is the feature item.
    for call in ["super::m::helper()", "crate::engine::features::m::helper()"] {
        assert_eq!(
            flagged(&[feature("m", m), feature("n", &absent(call))]),
            ["m.rs: fn helper"],
            "{call}"
        );
    }
}

#[test]
fn a_generic_default_is_neutral_even_when_an_engine_delegates_to_it() {
    let absent = |body: &str| {
        format!(
            "struct Absent;\nimpl<E> Feature<E> for Absent {{\n    fn check() {{ {body} }}\n}}\n"
        )
    };
    let pg =
        "impl Feature<pbps_pg::Postgres> for Postgres {\n    fn check() { Absent::check(); }\n}\n";
    assert_eq!(
        flagged(&[feature("m", &format!("{}{pg}", absent("pbps_pg::x();")))]),
        ["m.rs: impl Feature for Absent"]
    );
    // Negative: with no engine path in the default there is nothing to flag.
    assert!(flagged(&[feature("m", &format!("{}{pg}", absent("")))]).is_empty());
}

#[test]
fn test_only_fields_variants_and_arms_are_not_production() {
    for (template, label) in [
        (
            "struct S {\n    ATTR\n    fixture: pbps_pg::Postgres,\n}\n",
            "struct S",
        ),
        (
            "struct S(\n    ATTR\n    pbps_pg::Postgres,\n);\n",
            "struct S",
        ),
        (
            "enum E {\n    ATTR\n    Fixture(pbps_pg::Postgres),\n}\n",
            "enum E",
        ),
        (
            "fn f(x: u8) {\n    match x {\n        ATTR\n        0 => { pbps_pg::x(); }\n        _ => {}\n    }\n}\n",
            "fn f",
        ),
    ] {
        let source = |attr: &str| template.replace("ATTR", attr);
        assert!(
            flagged(&[feature("m", &source("#[cfg(test)]"))]).is_empty(),
            "{template}"
        );
        let found = [format!("m.rs: {label}")];
        assert_eq!(flagged(&[feature("m", &source(""))]), found, "{template}");
        assert_eq!(
            flagged(&[feature("m", &source("#[cfg(not(test))]"))]),
            found,
            "{template}"
        );
    }
}
