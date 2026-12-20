//! The order pass's edges read the way they were before the index
//! ([`super::needs_among`]): every definition asked about every other module,
//! kept here as the oracle the indexed one is held to (#3557).

use super::*;
use std::collections::{BTreeMap, BTreeSet};

/// The pairwise scan this pass was written as: for each module, every other one
/// asked of its whole definition. Verbatim but for being a function.
fn pairwise(
    lexed: &BTreeMap<&ModuleId, String>,
    deps: &ModuleDeps,
    lexis: &Lexis<'_>,
    pending: &[ModuleId],
    case: Case,
) -> BTreeMap<ModuleId, BTreeSet<ModuleId>> {
    let (quoted, continues, reserved, bare_rank) = (
        lexis.quoted_identifiers,
        lexis.continues_ident,
        lexis.reserved,
        lexis.bare_rank,
    );

    let mut needs: BTreeMap<ModuleId, BTreeSet<ModuleId>> = BTreeMap::new();
    for name in pending {
        let code = &lexed[name];
        // A bare word resolves in the *first* schema of the lookup path
        // that holds the name, so among the candidates sharing one only
        // the best-placed is what the word can mean; an edge to another
        // is invented, and one such edge closed a cycle that emitted a
        // view before the one it selects from (DECISIONS 317).
        let mut nearest: BTreeMap<String, usize> = BTreeMap::new();
        for other in pending {
            if other == name {
                continue;
            }
            if let Some(referenced) = other.referenced_name()
                && let Some(rank) = bare_rank(name.schema(), other.schema())
            {
                nearest
                    .entry(cased(&referenced.name, case))
                    .and_modify(|best| *best = (*best).min(rank))
                    .or_insert(rank);
            }
        }
        let mut set: BTreeSet<ModuleId> = BTreeSet::new();
        for other in pending {
            if other == name {
                continue;
            }
            let declared = deps.get(name).is_some_and(|d| d.contains(other));
            // A trigger's target is not named in its definition — the
            // emitter writes it into the `ON` clause — so the identity's
            // own table has to be read directly. It matters only when the
            // target is itself a module: a trigger on a view has to be
            // created after that view.
            let attached = name
                .attached_to()
                .is_some_and(|t| other.referenced_name().as_ref() == Some(t));
            // The scan matches a *name*, and where a kind overloads a name
            // is not an identity (ADR-0009 §1). So `app.f` in a routine's
            // body matches every `app.f(...)`: between the overloads of one
            // name an automatic edge would order each against all its
            // siblings, and a body that mentions its own name — a recursive
            // overload, or two that call each other one way — would make a
            // cycle out of them. `depends_on:` could not repair that,
            // because it adds an edge and cannot remove one. Among the
            // modules that share a routine's name, therefore, only
            // `depends_on:` orders (DECISIONS 212).
            //
            // A trigger is named by nothing, so nothing can reference it.
            let sibling = matches!(name, ModuleId::Routine(_))
                && other.referenced_name() == name.referenced_name();
            let referenced = !sibling
                && other.referenced_name().is_some_and(|n| {
                    let bare = bare_rank(name.schema(), other.schema())
                        .is_some_and(|rank| nearest.get(&cased(&n.name, case)) == Some(&rank));
                    references_in(code, &n, case, quoted, continues, reserved, bare)
                });
            if declared || attached || referenced {
                set.insert(other.clone());
            }
        }
        // A trigger on a *table* plays no part here: tables are created by
        // an earlier ordering class in any case.
        needs.insert(name.clone(), set);
    }
    needs
}

/// A small deterministic generator: the family is the same on every run, and a
/// failing case can be named by its seed.
struct Lcg(u64);

impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.0 >> 33
    }
    fn below(&mut self, n: usize) -> usize {
        usize::try_from(self.next()).unwrap() % n
    }
}

/// Every module of the family is one of these: bare and quoted names, a name
/// that needs quoting, case variants (`V`, `CAFÉ`/`café`), a name that is a
/// prefix of another (`v`, `v2`, `vv`), a reserved word, overloads of one
/// routine name, two schemas.
const IDS: &[&str] = &[
    "app.v",
    "app.V",
    "app.v2",
    "app.vv",
    "dbo.v",
    "app.select",
    "app.café",
    "app.CAFÉ",
    "app.my view",
    "app.f(int)",
    "app.f(text)",
    "dbo.f(int)",
    "app.g()",
    "app.w",
    "other.w",
];

/// The ways a definition can write a name, each with `{s}` the schema and `{n}`
/// the leaf: qualified, bare, delimited in each style, spaced around a dot, in
/// a literal, in a comment, one part more on either side, as a call.
const FORMS: &[&str] = &[
    "SELECT * FROM {s}.{n}",
    "SELECT * FROM {n}",
    "SELECT * FROM [{s}].[{n}]",
    "SELECT * FROM \"{s}\".\"{n}\"",
    "SELECT * FROM \"{n}\"",
    "SELECT * FROM {s}\n  .\n  {n}",
    "SELECT '{s}.{n}'",
    "SELECT 1 -- {s}.{n}",
    "SELECT * FROM x.{s}.{n}",
    "SELECT * FROM {s}.{n}.y",
    "SELECT {s}.{n}(1)",
    "SELECT * FROM {n} AS {n}",
    "SELECT 1",
    "",
];

fn leaf_and_schema(id: &str) -> (String, String) {
    let id: ModuleId = id.parse().unwrap();
    let name = id.referenced_name().unwrap();
    (name.schema.clone(), name.name.clone())
}

fn family(seed: u64) -> (BTreeMap<ModuleId, Module>, ModuleDeps) {
    let mut rng = Lcg(seed.wrapping_mul(0x9E3779B97F4A7C15).wrapping_add(1));
    let mut modules = BTreeMap::new();
    let count = 2 + rng.below(8);
    let mut chosen: Vec<&str> = Vec::new();
    while chosen.len() < count {
        let pick = IDS[rng.below(IDS.len())];
        if !chosen.contains(&pick) {
            chosen.push(pick);
        }
    }
    for id in &chosen {
        let mut text = String::new();
        for _ in 0..rng.below(4) {
            let (schema, leaf) = leaf_and_schema(IDS[rng.below(IDS.len())]);
            let form = FORMS[rng.below(FORMS.len())];
            text.push_str(&form.replace("{s}", &schema).replace("{n}", &leaf));
            text.push('\n');
        }
        let kind = if id.contains('(') {
            ModuleKind::Function
        } else {
            ModuleKind::View
        };
        modules.insert(
            id.parse().unwrap(),
            Module {
                kind,
                description: None,
                definition: text,
                options: Default::default(),
            },
        );
    }
    // Triggers on the views, one for some of them; the table of a trigger is
    // an identity and not in its text.
    if rng.below(2) == 0 {
        let on = leaf_and_schema(chosen[0]);
        let trigger: ModuleId = format!("{}.{}.t1 on {}.{}", on.0, on.1, on.0, on.1)
            .parse()
            .unwrap_or_else(|_| ModuleId::Trigger {
                on: ObjectName::new(on.0.clone(), on.1.clone()),
                name: "t1".to_owned(),
            });
        modules.insert(
            trigger,
            Module {
                kind: ModuleKind::Trigger,
                description: None,
                definition: "AFTER INSERT AS SELECT 1".to_owned(),
                options: Default::default(),
            },
        );
    }
    let mut deps = ModuleDeps::default();
    let ids: Vec<ModuleId> = modules.keys().cloned().collect();
    for _ in 0..rng.below(3) {
        let (a, b) = (&ids[rng.below(ids.len())], &ids[rng.below(ids.len())]);
        deps.entry(a.clone()).or_default().insert(b.clone());
    }
    (modules, deps)
}

fn reserved_words(word: &str) -> bool {
    matches!(word, "select" | "order")
}

/// Three engines' worth of rules: the shared scanner's, a delimiter-only one
/// with reserved words, and one where a bare name resolves only in the
/// referrer's own schema and in `dbo` (nearest first).
fn lexes() -> Vec<(&'static str, Lexis<'static>)> {
    fn nearest(from: &str, to: &str) -> Option<usize> {
        if from == to {
            Some(0)
        } else if to == "dbo" {
            Some(1)
        } else {
            None
        }
    }
    vec![
        ("shared", SHARED),
        (
            "quotes-and-reserved",
            Lexis {
                code_only: &code_only,
                quoted_identifiers: &[('"', '"')],
                continues_ident: is_regular_identifier_continue,
                reserved: reserved_words,
                bare_rank: &every_schema,
            },
        ),
        (
            "nearest-schema",
            Lexis {
                code_only: &code_only,
                quoted_identifiers: &[('[', ']'), ('"', '"')],
                continues_ident: is_regular_identifier_continue,
                reserved: reserved_words,
                bare_rank: &nearest,
            },
        ),
    ]
}

/// The indexed pass answers what the pairwise one did, for the whole family:
/// every fold, every rule set, the modules all pending and a subset of them
/// (what is left after a cycle). A cell where they differ is a bug in one of
/// them, not a choice.
#[test]
fn the_indexed_edges_are_the_pairwise_edges_over_the_family() {
    let mut cells = 0;
    let mut with_edges = 0;
    for seed in 0..3000 {
        let (modules, deps) = family(seed);
        let lexed_by = |lexis: &Lexis<'_>| -> BTreeMap<&ModuleId, String> {
            modules
                .iter()
                .map(|(id, m)| (id, (lexis.code_only)(&m.definition)))
                .collect()
        };
        for (rules, lexis) in lexes() {
            let lexed = lexed_by(&lexis);
            let all: Vec<ModuleId> = modules.keys().cloned().collect();
            let half: Vec<ModuleId> = all.iter().step_by(2).cloned().collect();
            for pending in [&all, &half] {
                for case in [Case::Folded, Case::Ascii, Case::Exact] {
                    let indexed = needs_among(&lexed, &deps, &lexis, pending, case);
                    let oracle = pairwise(&lexed, &deps, &lexis, pending, case);
                    assert!(
                        indexed == oracle,
                        "seed {seed}, {rules}, {pending:?}: {indexed:?} vs {oracle:?}"
                    );
                    cells += 1;
                    with_edges += usize::from(oracle.values().any(|n| !n.is_empty()));
                }
            }
        }
    }
    // The family has to reach what it is for: a comparison of two empty
    // answers proves nothing.
    assert_eq!(cells, 3000 * 3 * 2 * 3);
    assert!(
        with_edges > cells / 3,
        "{with_edges} of {cells} have an edge"
    );
}

/// A definition is read once for the pass, however many modules there are:
/// the count is the modules, not the pairs (#3557).
#[test]
fn a_definition_is_lexed_once_per_module_and_not_once_per_pair() {
    let lexes_for = |count: usize| {
        let modules: BTreeMap<ModuleId, Module> = (0..count)
            .map(|k| {
                (
                    format!("app.v{k}").parse().unwrap(),
                    Module {
                        kind: ModuleKind::View,
                        description: None,
                        // Each view names the three before it, so that a read
                        // for each name it holds would show.
                        definition: format!(
                            "SELECT 1 FROM app.v{}, app.v{}, app.v{}",
                            k.wrapping_sub(1),
                            k.wrapping_sub(2),
                            k.wrapping_sub(3)
                        ),
                        options: Default::default(),
                    },
                )
            })
            .collect();
        let before = definition_lexes();
        let order = creation_order(&modules, &ModuleDeps::default());
        assert_eq!(order.len(), count);
        definition_lexes() - before
    };
    // One pass (nothing is left over for the narrower folds), one lex each,
    // whatever each definition names.
    assert_eq!(lexes_for(5), 5);
    assert_eq!(lexes_for(50), 50);
    assert_eq!(lexes_for(0), 0);
}

/// The whole order as it was: the pairwise edges and the round that rescanned
/// every pending module for the ready ones.
fn order_before(
    modules: &BTreeMap<ModuleId, Module>,
    deps: &ModuleDeps,
    lexis: &Lexis<'_>,
) -> Vec<ModuleId> {
    let lexed: BTreeMap<&ModuleId, String> = modules
        .iter()
        .map(|(id, m)| (id, (lexis.code_only)(&m.definition)))
        .collect();
    let mut out = Vec::new();
    let mut pending: Vec<ModuleId> = modules.keys().cloned().collect();
    for case in [Case::Folded, Case::Ascii, Case::Exact] {
        if pending.is_empty() {
            break;
        }
        let needs = pairwise(&lexed, deps, lexis, &pending, case);
        let mut done: BTreeSet<ModuleId> = BTreeSet::new();
        loop {
            let ready: Vec<ModuleId> = pending
                .iter()
                .filter(|n| !done.contains(*n))
                .filter(|n| needs[*n].iter().all(|d| done.contains(d)))
                .cloned()
                .collect();
            if ready.is_empty() {
                break;
            }
            for n in ready {
                out.push(n.clone());
                done.insert(n);
            }
        }
        pending.retain(|n| !done.contains(n));
    }
    out.extend(pending);
    out
}

/// The order is what it was, over the family, and over chains (one round per
/// module) and cycles (what no round places is appended in name order).
#[test]
fn the_order_is_the_order_it_was_over_the_family_chains_and_cycles() {
    for seed in 0..3000 {
        let (modules, deps) = family(seed);
        for (rules, lexis) in lexes() {
            assert_eq!(
                creation_order_with(&modules, &deps, &lexis),
                order_before(&modules, &deps, &lexis),
                "seed {seed}, {rules}"
            );
        }
    }
    for (what, close) in [("chain", false), ("ring", true)] {
        let modules: BTreeMap<ModuleId, Module> = (0..40_usize)
            .map(|k| {
                let from = if k == 0 && close {
                    39
                } else {
                    k.wrapping_sub(1)
                };
                (
                    format!("app.v{k:02}").parse().unwrap(),
                    Module {
                        kind: ModuleKind::View,
                        description: None,
                        definition: format!("SELECT 1 FROM app.v{from:02}"),
                        options: Default::default(),
                    },
                )
            })
            .collect();
        let deps = ModuleDeps::default();
        let got = creation_order_with(&modules, &deps, &SHARED);
        assert_eq!(got, order_before(&modules, &deps, &SHARED), "{what}");
        assert_eq!(got.len(), 40, "{what}");
    }
}
