//! What identity resolution does with a rename, a drop or nothing at all, asked of
//! every kind that carries an identity across a name change (#3005).
//!
//! Types, roles and tables are one rule written over three kinds, and text search
//! objects are the same rename rule with two differences that are decisions, not
//! accidents: a pair across kinds or schemas is no rename, and nothing is inferred
//! (DEC-2728.2). Each scenario below states the whole answer, in order, once, and
//! the table is run for every kind, so a kind whose answer drifts from the others
//! fails by its name. The expected text is written out and is not derived from the
//! code under test: it was measured on the three separate passes before they were
//! made one.
//!
//! An answer is the exact `Vec<Blocker>` in the order it was raised, or what a
//! successful resolution recorded, with names shortened to their last segment
//! (`a` for `app.a`, `dictionary app.a` and the role `a`). A blocker that is not
//! the kind's own (an `AmbiguousRoles` from a type pass, say) is shown as such.

use super::*;

/// Names, shortened.
type Names = Vec<String>;

/// One kind under test: how to build its schema and intents, and how to show what
/// resolution returned about it.
struct Kind {
    label: &'static str,
    schema: fn(&[&str]) -> Schema,
    rename: fn(&str, &str) -> Intent,
    drop: fn(&str) -> Intent,
    /// An intent of this kind as `a>b` or `drop a`, any other as `foreign`.
    describe: fn(&Intent) -> String,
    /// `ambiguous` and `needs-reason` are shown only when the blocker is this
    /// kind's own.
    own_ambiguous: fn(&Blocker) -> Option<(Names, Names)>,
    own_needs_reason: fn(&Blocker) -> Option<String>,
    /// The renames, the drops and the names the ids file holds, shortened.
    recorded: fn(&Resolution) -> (Names, Names, Names),
}

fn short(name: impl std::fmt::Display) -> String {
    let text = name.to_string();
    text.rsplit(['.', ' ']).next().unwrap_or("").to_owned()
}

/// `a>b` for a rename, with the names shortened.
fn pair(from: impl std::fmt::Display, to: impl std::fmt::Display) -> String {
    format!("{}>{}", short(from), short(to))
}

/// `word(name)`, the name as it is.
fn called(word: &str, name: impl std::fmt::Display) -> String {
    format!("{word}({name})")
}

/// `word name`, the name shortened.
fn labelled(word: &str, name: impl std::fmt::Display) -> String {
    format!("{word} {}", short(name))
}

fn reason() -> pbps_model::Reason {
    "retired".parse().unwrap()
}

fn context() -> Context {
    Context {
        operator: "operator".into(),
        today: "2026-12-11".into(),
    }
}

fn type_ref(name: &str) -> pbps_model::TypeRef {
    format!("app.{name}").parse().unwrap()
}

fn search_ref(name: &str) -> pbps_model::SearchRef {
    format!("dictionary app.{name}").parse().unwrap()
}

fn table_name(name: &str) -> TableName {
    format!("app.{name}").parse().unwrap()
}

fn kinds() -> Vec<Kind> {
    vec![
        Kind {
            label: "type",
            schema: |names| {
                let mut schema = Schema::default();
                for name in names {
                    schema.types.insert(
                        type_ref(name),
                        pbps_model::ManagedType::Enum {
                            values: vec!["ok".into()],
                        },
                    );
                }
                schema
            },
            rename: |from, to| Intent::RenameType {
                from: type_ref(from),
                to: type_ref(to),
            },
            drop: |name| Intent::DropType {
                name: type_ref(name),
                reason: reason(),
            },
            describe: |intent| {
                if let Intent::RenameType { from, to } = intent {
                    pair(from.raw(), to.raw())
                } else if let Intent::DropType { name, .. } = intent {
                    labelled("drop", name.raw())
                } else {
                    "foreign".to_owned()
                }
            },
            own_ambiguous: |blocker| {
                let Blocker::AmbiguousTypes {
                    disappeared,
                    appeared,
                } = blocker
                else {
                    return None;
                };
                Some((
                    disappeared.iter().map(|n| short(n.raw())).collect(),
                    appeared.iter().map(|n| short(n.raw())).collect(),
                ))
            },
            own_needs_reason: |blocker| {
                let Blocker::DropTypeNeedsReason { name } = blocker else {
                    return None;
                };
                Some(short(name.raw()))
            },
            recorded: |r| {
                (
                    pairs_raw(&r.renamed_types, |n| n.raw().to_string()),
                    r.dropped_types
                        .iter()
                        .map(|(_, n)| short(n.raw()))
                        .collect(),
                    held_raw(&r.ids.types, |n| n.raw().to_string()),
                )
            },
        },
        Kind {
            label: "role",
            schema: |names| {
                let mut schema = Schema::default();
                for name in names {
                    schema
                        .roles
                        .insert((*name).to_owned().into(), pbps_model::Role::default());
                }
                schema
            },
            rename: |from, to| Intent::RenameRole {
                from: from.into(),
                to: to.into(),
            },
            drop: |name| Intent::DropRole {
                role: name.into(),
                reason: reason(),
            },
            describe: |intent| {
                if let Intent::RenameRole { from, to } = intent {
                    pair(from.raw(), to.raw())
                } else if let Intent::DropRole { role, .. } = intent {
                    labelled("drop", role.raw())
                } else {
                    "foreign".to_owned()
                }
            },
            own_ambiguous: |blocker| {
                let Blocker::AmbiguousRoles {
                    disappeared,
                    appeared,
                } = blocker
                else {
                    return None;
                };
                Some((
                    disappeared.iter().map(|n| n.raw().to_owned()).collect(),
                    appeared.iter().map(|n| n.raw().to_owned()).collect(),
                ))
            },
            own_needs_reason: |blocker| {
                let Blocker::DropRoleNeedsReason { role } = blocker else {
                    return None;
                };
                Some(role.raw().to_owned())
            },
            recorded: |r| {
                (
                    pairs_raw(&r.renamed_roles, |n| n.raw().to_owned()),
                    r.dropped_roles
                        .iter()
                        .map(|(_, n)| n.raw().to_owned())
                        .collect(),
                    held_raw(&r.ids.roles, |n| n.raw().to_owned()),
                )
            },
        },
        Kind {
            label: "table",
            schema: |names| {
                let mut schema = Schema::default();
                for name in names {
                    schema.tables.insert(table_name(name), Default::default());
                }
                schema
            },
            rename: |from, to| Intent::RenameTable {
                from: table_name(from),
                to: table_name(to),
            },
            drop: |name| Intent::DropTable {
                table: table_name(name),
                reason: reason(),
            },
            describe: |intent| {
                if let Intent::RenameTable { from, to } = intent {
                    pair(from.raw(), to.raw())
                } else if let Intent::DropTable { table, .. } = intent {
                    labelled("drop", table.raw())
                } else {
                    "foreign".to_owned()
                }
            },
            own_ambiguous: |blocker| {
                let Blocker::AmbiguousTables {
                    disappeared,
                    appeared,
                } = blocker
                else {
                    return None;
                };
                Some((
                    disappeared.iter().map(|n| short(n.raw())).collect(),
                    appeared.iter().map(|n| short(n.raw())).collect(),
                ))
            },
            own_needs_reason: |blocker| {
                let Blocker::DropTableNeedsReason { table } = blocker else {
                    return None;
                };
                Some(short(table.raw()))
            },
            recorded: |r| {
                (
                    pairs_raw(&r.renamed_tables, |n| n.raw().to_string()),
                    r.dropped_tables
                        .iter()
                        .map(|(_, n)| short(n.raw()))
                        .collect(),
                    held_raw(&r.ids.tables, |n| n.raw().to_string()),
                )
            },
        },
        Kind {
            label: "search",
            schema: |names| {
                let mut schema = Schema::default();
                for name in names {
                    schema.search.insert(
                        search_ref(name),
                        pbps_model::SearchObject::Dictionary {
                            template: "pg_catalog.simple".parse().unwrap(),
                            options: Default::default(),
                        },
                    );
                }
                schema
            },
            rename: |from, to| Intent::RenameSearch {
                from: search_ref(from),
                to: search_ref(to),
            },
            drop: |name| Intent::DropSearch {
                name: search_ref(name),
                reason: reason(),
            },
            describe: |intent| {
                if let Intent::RenameSearch { from, to } = intent {
                    pair(from.raw(), to.raw())
                } else if let Intent::DropSearch { name, .. } = intent {
                    labelled("drop", name.raw())
                } else {
                    "foreign".to_owned()
                }
            },
            // Text search objects are never inferred, so neither blocker is one
            // this kind raises while resolving.
            own_ambiguous: |_| None,
            own_needs_reason: |_| None,
            recorded: |r| {
                (
                    pairs_raw(&r.renamed_search, |n| n.raw().to_string()),
                    r.dropped_search
                        .iter()
                        .map(|(_, n)| short(n.raw()))
                        .collect(),
                    held_raw(&r.ids.search, |n| n.raw().to_string()),
                )
            },
        },
    ]
}

fn pairs_raw<N>(renamed: &[(Uid, N, N)], raw: impl Fn(&N) -> String) -> Vec<String> {
    renamed
        .iter()
        .map(|(_, from, to)| format!("{}>{}", short(raw(from)), short(raw(to))))
        .collect()
}

fn held_raw<N>(names: &BTreeMap<Uid, N>, raw: impl Fn(&N) -> String) -> Vec<String> {
    let mut held: Vec<String> = names.values().map(|n| short(raw(n))).collect();
    held.sort();
    held
}

/// One blocker, as text. The kind says which `Ambiguous*` and `Drop*NeedsReason`
/// are its own.
fn blocker(kind: &Kind, blocker: &Blocker) -> String {
    if let Blocker::RenameTargetExists { target } = blocker {
        return format!("occupied({})", short(target));
    }
    if let Blocker::UnusedIntent { intent } = blocker {
        return format!("unused({})", (kind.describe)(intent));
    }
    if let Blocker::ConflictingRenameIntents {
        side,
        name,
        intents,
    } = blocker
    {
        let intents: Vec<String> = intents.iter().map(|i| (kind.describe)(i)).collect();
        return format!("conflict({side:?} {}: {})", short(name), intents.join(", "));
    }
    if let Some((vanished, new)) = (kind.own_ambiguous)(blocker) {
        return format!("ambiguous([{}], [{}])", vanished.join(", "), new.join(", "));
    }
    if let Some(name) = (kind.own_needs_reason)(blocker) {
        return format!("needs-reason({name})");
    }
    format!("other: {blocker:?}")
}

enum I {
    R(&'static str, &'static str),
    D(&'static str),
}

struct Case {
    label: &'static str,
    /// The names the identity file holds before.
    recorded: &'static [&'static str],
    /// The names the declarations hold.
    declared: &'static [&'static str],
    /// The intents, the first `annotations` of them read as `renamed_from:`.
    intents: &'static [I],
    annotations: usize,
    /// The answer for types, roles and tables, which must agree.
    answer: &'static str,
    /// The answer for text search objects when it differs, and why it does:
    /// it is never inferred, so what is left over is not this pass's to judge.
    search: Option<&'static str>,
}

const SAME: Option<&str> = None;

fn cases() -> Vec<Case> {
    use I::{D, R};
    vec![
        Case {
            label: "a rename into a free name",
            recorded: &["a"],
            declared: &["b"],
            intents: &[R("a", "b")],
            annotations: 0,
            answer: "ok renamed=[a>b] dropped=[] ids=[b] tombs=[]",
            search: SAME,
        },
        Case {
            label: "an occupied target, as a command",
            recorded: &["a", "b"],
            declared: &["b"],
            intents: &[R("a", "b")],
            annotations: 0,
            answer: "[occupied(b), needs-reason(a)]",
            search: Some("[occupied(b)]"),
        },
        Case {
            label: "an occupied target, as an annotation",
            recorded: &["a", "b"],
            declared: &["b"],
            intents: &[R("a", "b")],
            annotations: 1,
            answer: "[occupied(b), needs-reason(a)]",
            search: Some("[occupied(b)]"),
        },
        Case {
            label: "an occupied target with a drop of the source, as commands",
            recorded: &["a", "b"],
            declared: &["b"],
            intents: &[R("a", "b"), D("a")],
            annotations: 0,
            answer: "[occupied(b)]",
            search: SAME,
        },
        Case {
            label: "an occupied target with a drop of the source, as annotations (stale)",
            recorded: &["a", "b"],
            declared: &["b"],
            intents: &[R("a", "b"), D("a")],
            annotations: 2,
            answer: "ok renamed=[] dropped=[a] ids=[b] tombs=[a]",
            search: SAME,
        },
        Case {
            label: "an occupied target with a leading annotation for the drop",
            recorded: &["a", "b"],
            declared: &["b"],
            intents: &[R("a", "b"), D("a")],
            annotations: 1,
            answer: "ok renamed=[] dropped=[a] ids=[b] tombs=[a]",
            search: SAME,
        },
        Case {
            label: "two sources onto one occupied target are one refusal",
            recorded: &["a", "b", "x"],
            declared: &["b"],
            intents: &[R("a", "b"), R("x", "b")],
            annotations: 0,
            answer: "[occupied(b), needs-reason(a), needs-reason(x)]",
            search: Some("[occupied(b)]"),
        },
        Case {
            label: "a chain",
            recorded: &["a", "b"],
            declared: &["b", "c"],
            intents: &[R("a", "b"), R("b", "c")],
            annotations: 0,
            answer: "[occupied(b), ambiguous([a], [c]), unused(b>c)]",
            search: Some("[occupied(b), unused(b>c)]"),
        },
        Case {
            label: "a chain, as annotations",
            recorded: &["a", "b"],
            declared: &["b", "c"],
            intents: &[R("a", "b"), R("b", "c")],
            annotations: 2,
            answer: "[occupied(b), ambiguous([a], [c]), unused(b>c)]",
            search: Some("[occupied(b), unused(b>c)]"),
        },
        Case {
            label: "a swap",
            recorded: &["a", "b"],
            declared: &["a", "b"],
            intents: &[R("a", "b"), R("b", "a")],
            annotations: 0,
            answer: "[unused(a>b), unused(b>a)]",
            search: SAME,
        },
        Case {
            label: "two sources onto one new name",
            recorded: &["a", "b"],
            declared: &["c"],
            intents: &[R("a", "c"), R("b", "c")],
            annotations: 0,
            answer: "[conflict(Target c: a>c, b>c)]",
            search: SAME,
        },
        Case {
            label: "one source onto two new names",
            recorded: &["a"],
            declared: &["b", "c"],
            intents: &[R("a", "b"), R("a", "c")],
            annotations: 0,
            answer: "[conflict(Source a: a>b, a>c)]",
            search: SAME,
        },
        Case {
            label: "a conflict does not make a typo of the rename beside it",
            recorded: &["a", "x"],
            declared: &["b", "c", "y"],
            intents: &[R("a", "b"), R("a", "c"), R("x", "y")],
            annotations: 0,
            answer: "[conflict(Source a: a>b, a>c)]",
            search: SAME,
        },
        Case {
            label: "a conflict does not make a typo of the drop beside it",
            recorded: &["a", "b", "x"],
            declared: &["c", "z"],
            intents: &[R("a", "c"), R("b", "c"), D("x")],
            annotations: 0,
            answer: "[conflict(Target c: a>c, b>c)]",
            search: SAME,
        },
        Case {
            label: "the same rename twice is one rename",
            recorded: &["a"],
            declared: &["b"],
            intents: &[R("a", "b"), R("a", "b")],
            annotations: 0,
            answer: "ok renamed=[a>b] dropped=[] ids=[b] tombs=[]",
            search: SAME,
        },
        Case {
            label: "an annotation and a command saying the same rename",
            recorded: &["a"],
            declared: &["b"],
            intents: &[R("a", "b"), R("a", "b")],
            annotations: 1,
            answer: "ok renamed=[a>b] dropped=[] ids=[b] tombs=[]",
            search: SAME,
        },
        Case {
            label: "a rename and a drop of one source: the rename wins",
            recorded: &["a"],
            declared: &["b"],
            intents: &[R("a", "b"), D("a")],
            annotations: 0,
            answer: "[unused(drop a)]",
            search: SAME,
        },
        Case {
            label: "a drop and a rename of one source: the rename wins",
            recorded: &["a"],
            declared: &["b"],
            intents: &[D("a"), R("a", "b")],
            annotations: 0,
            answer: "[unused(drop a)]",
            search: SAME,
        },
        Case {
            label: "a drop with its reason",
            recorded: &["a"],
            declared: &[],
            intents: &[D("a")],
            annotations: 0,
            answer: "ok renamed=[] dropped=[a] ids=[] tombs=[a]",
            search: SAME,
        },
        Case {
            label: "a drop said twice",
            recorded: &["a"],
            declared: &[],
            intents: &[D("a"), D("a")],
            annotations: 0,
            answer: "ok renamed=[] dropped=[a] ids=[] tombs=[a]",
            search: SAME,
        },
        Case {
            label: "a name that vanished with no intent",
            recorded: &["a"],
            declared: &[],
            intents: &[],
            annotations: 0,
            answer: "[needs-reason(a)]",
            search: Some("ok renamed=[] dropped=[] ids=[] tombs=[]"),
        },
        Case {
            label: "a name that vanished beside a new one with no intent",
            recorded: &["a"],
            declared: &["b"],
            intents: &[],
            annotations: 0,
            answer: "[ambiguous([a], [b])]",
            search: Some("ok renamed=[] dropped=[] ids=[b] tombs=[]"),
        },
        Case {
            label: "a name that vanished beside two new ones with no intent",
            recorded: &["a"],
            declared: &["b", "c"],
            intents: &[],
            annotations: 0,
            answer: "[ambiguous([a], [b, c])]",
            search: Some("ok renamed=[] dropped=[] ids=[b, c] tombs=[]"),
        },
        Case {
            label: "a rename of a name that did not vanish",
            recorded: &["a"],
            declared: &["a"],
            intents: &[R("a", "b")],
            annotations: 0,
            answer: "[unused(a>b)]",
            search: SAME,
        },
        Case {
            label: "a rename from a name nobody holds",
            recorded: &["x"],
            declared: &["x", "b"],
            intents: &[R("a", "b")],
            annotations: 0,
            answer: "[unused(a>b)]",
            search: SAME,
        },
        Case {
            label: "a rename to a name nobody declares",
            recorded: &["a"],
            declared: &[],
            intents: &[R("a", "b")],
            annotations: 0,
            answer: "[needs-reason(a), unused(a>b)]",
            search: Some("[unused(a>b)]"),
        },
        Case {
            label: "an annotation whose rename is already recorded",
            recorded: &["b"],
            declared: &["b"],
            intents: &[R("a", "b")],
            annotations: 1,
            answer: "ok renamed=[] dropped=[] ids=[b] tombs=[]",
            search: SAME,
        },
        Case {
            label: "a recorded annotation whose source name was reused",
            recorded: &["a", "b"],
            declared: &["a", "b"],
            intents: &[R("a", "b")],
            annotations: 1,
            answer: "ok renamed=[] dropped=[] ids=[a, b] tombs=[]",
            search: SAME,
        },
        Case {
            label: "an annotation that defers to another claim on its source",
            recorded: &["a", "b"],
            declared: &["b", "c"],
            intents: &[R("a", "b"), R("a", "c")],
            annotations: 1,
            answer: "ok renamed=[a>c] dropped=[] ids=[b, c] tombs=[]",
            search: SAME,
        },
        Case {
            label: "a matched rename beside a new name",
            recorded: &["a"],
            declared: &["b", "n"],
            intents: &[R("a", "b")],
            annotations: 0,
            answer: "ok renamed=[a>b] dropped=[] ids=[b, n] tombs=[]",
            search: SAME,
        },
        Case {
            label: "a matched rename beside a name that vanished",
            recorded: &["a", "g"],
            declared: &["b"],
            intents: &[R("a", "b")],
            annotations: 0,
            answer: "[needs-reason(g)]",
            search: Some("ok renamed=[a>b] dropped=[] ids=[b] tombs=[]"),
        },
        Case {
            label: "a matched rename beside a dropped name",
            recorded: &["a", "g"],
            declared: &["b"],
            intents: &[R("a", "b"), D("g")],
            annotations: 0,
            answer: "ok renamed=[a>b] dropped=[g] ids=[b] tombs=[g]",
            search: SAME,
        },
        Case {
            label: "a rename of a name to itself",
            recorded: &["a"],
            declared: &["a"],
            intents: &[R("a", "a")],
            annotations: 0,
            answer: "[unused(a>a)]",
            search: SAME,
        },
        Case {
            label: "a drop of a name that is still declared",
            recorded: &["a"],
            declared: &["a"],
            intents: &[D("a")],
            annotations: 0,
            answer: "[unused(drop a)]",
            search: SAME,
        },
    ]
}

/// What resolving `case` says for `kind`, as the text the cases are written in.
fn answer(kind: &Kind, case: &Case) -> String {
    let ids = resolve(
        &(kind.schema)(case.recorded),
        &IdsFile::default(),
        &[],
        &context(),
    )
    .unwrap()
    .ids;
    let intents: Vec<Intent> = case
        .intents
        .iter()
        .map(|intent| match intent {
            I::R(from, to) => (kind.rename)(from, to),
            I::D(name) => (kind.drop)(name),
        })
        .collect();
    match resolve_with_annotations(
        &(kind.schema)(case.declared),
        &ids,
        &intents,
        case.annotations,
        &context(),
    ) {
        Ok(resolution) => {
            let (renamed, dropped, held) = (kind.recorded)(&resolution);
            let tombstones: Vec<String> = {
                let mut was: Vec<String> = resolution
                    .ids
                    .tombstones
                    .values()
                    .map(|t| short(&t.was))
                    .collect();
                was.sort();
                was
            };
            format!(
                "ok renamed=[{}] dropped=[{}] ids=[{}] tombs=[{}]",
                renamed.join(", "),
                dropped.join(", "),
                held.join(", "),
                tombstones.join(", ")
            )
        }
        Err(blockers) => {
            let shown: Vec<String> = blockers.iter().map(|b| blocker(kind, b)).collect();
            format!("[{}]", shown.join(", "))
        }
    }
}

#[test]
fn every_kind_answers_every_case_as_written() {
    // Not vacuous: four kinds, each asked every case.
    assert_eq!(kinds().len(), 4);
    assert!(!cases().is_empty());
    let mut wrong = Vec::new();
    for kind in kinds() {
        for case in cases() {
            let expected = if kind.label == "search" {
                case.search.unwrap_or(case.answer)
            } else {
                case.answer
            };
            let got = answer(&kind, &case);
            if got != expected {
                wrong.push(format!(
                    "{} / {}:\n  expected {expected}\n  got      {got}",
                    kind.label, case.label
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The passes run in one fixed order, so one input that every kind refuses shows
/// the blockers in that order: text search, types, tables, roles. Each kind has
/// its own names so that each refusal says whose it is.
#[test]
fn the_kinds_raise_their_refusals_in_one_fixed_order() {
    let mut recorded = Schema::default();
    let mut declared = Schema::default();
    for (kind, schema) in [("rec", &mut recorded), ("dec", &mut declared)] {
        let names: &[&str] = if kind == "rec" { &["a", "b"] } else { &["b"] };
        for name in names {
            schema.types.insert(
                type_ref(&format!("t{name}")),
                pbps_model::ManagedType::Enum {
                    values: vec!["ok".into()],
                },
            );
            schema
                .tables
                .insert(table_name(&format!("u{name}")), Default::default());
            schema
                .roles
                .insert(format!("r{name}").into(), pbps_model::Role::default());
            schema.search.insert(
                search_ref(&format!("s{name}")),
                pbps_model::SearchObject::Dictionary {
                    template: "pg_catalog.simple".parse().unwrap(),
                    options: Default::default(),
                },
            );
        }
    }
    let ids = resolve(&recorded, &IdsFile::default(), &[], &context())
        .unwrap()
        .ids;
    let intents = [
        Intent::RenameRole {
            from: "ra".into(),
            to: "rb".into(),
        },
        Intent::RenameTable {
            from: table_name("ua"),
            to: table_name("ub"),
        },
        Intent::RenameType {
            from: type_ref("ta"),
            to: type_ref("tb"),
        },
        Intent::RenameSearch {
            from: search_ref("sa"),
            to: search_ref("sb"),
        },
    ];
    let refused = resolve(&declared, &ids, &intents, &context()).unwrap_err();
    let shown: Vec<String> = refused
        .iter()
        .map(|b| {
            if let Blocker::RenameTargetExists { target } = b {
                format!("occupied({target})")
            } else if let Blocker::DropTypeNeedsReason { name } = b {
                called("type-needs-reason", name.raw())
            } else if let Blocker::DropTableNeedsReason { table } = b {
                called("table-needs-reason", table.raw())
            } else if let Blocker::DropRoleNeedsReason { role } = b {
                called("role-needs-reason", role.raw())
            } else {
                format!("other: {b:?}")
            }
        })
        .collect();
    assert_eq!(
        shown,
        [
            "occupied(dictionary app.sb)",
            "occupied(app.tb)",
            "type-needs-reason(app.ta)",
            "occupied(app.ub)",
            "table-needs-reason(app.ua)",
            "occupied(rb)",
            "role-needs-reason(ra)",
        ]
    );
}
