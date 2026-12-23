//! One routine-prerequisite policy for table and domain creation parts.
use super::*;
use pbps_model::TypeValueChange;
pub(super) fn add(
    out: &mut Schedule,
    at: usize,
    p: &PlannedChange,
    modules: &[ModuleStep<'_>],
    dialect: &(impl Dialect + ?Sized),
    scratch: bool,
    guessed: bool,
) {
    let edge = |out: &mut Schedule, a, b| {
        if a != b {
            out.edge(a, b, Source::Lexical, OrderReason::Structural);
        }
    };
    let guess = |out: &mut Schedule, a, b| {
        if a != b {
            if guessed {
                out.prefer(a, b, OrderReason::Structural);
            } else {
                out.edge(a, b, Source::Inferred, OrderReason::Structural);
            }
        }
    };
    // The engine needs a routine before the expression that calls it.
    // A name matched anywhere else (a type spelling `text` beside a
    // view `app.text`) is a guess, and so is a name that is no
    // function (DEC-2389.4).
    let read = part_texts(p, dialect, scratch);
    let expressions = if matches!(
        p.change,
        Change::TypeValue(TypeValueChange::AlterDomain { .. })
    ) && is_part(p)
    {
        domains::texts(&p.change)
    } else {
        expressions(&p.change)
    };
    // Call-position hints read code only; literals remain reference
    // guesses. PG trials resolve both hints (DEC-2465.1).
    let called: Vec<_> = expressions
        .iter()
        .map(|text| {
            Lexed::new(
                dialect,
                if guessed {
                    std::borrow::Cow::Owned(dialect.lexicon().code_only(text))
                } else {
                    std::borrow::Cow::Borrowed(*text)
                },
            )
        })
        .collect();
    // Each text is read once, not once for every function of the plan (#3623).
    let expressions: Vec<_> = expressions
        .into_iter()
        .map(|text| Lexed::new(dialect, text))
        .collect();
    let read: Vec<_> = read
        .into_iter()
        .map(|text| Lexed::new(dialect, text))
        .collect();
    for (function, id, module) in modules {
        if module.kind == ModuleKind::Function && called.iter().any(|t| t.calls(dialect, id)) {
            // A call spelling can also be a parameter or a column.
            // PG scratch resolves the guess by trials (DEC-2465.1).
            if guessed {
                guess(out, *function, at);
            } else {
                edge(out, *function, at);
            }
        } else if module.kind == ModuleKind::Function
            && guessed
            && expressions.iter().any(|t| t.calls(dialect, id))
        {
            guess(out, *function, at);
        } else if (module.kind != ModuleKind::Function || !guessed)
            && read.iter().any(|t| t.calls(dialect, id))
        {
            // A view or table can be named as a type, a function
            // cannot: where guesses are read exactly, a function in
            // a type spelling is no reference at all.
            guess(out, *function, at);
        }
    }
}
