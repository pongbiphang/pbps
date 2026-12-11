//! The name PostgreSQL gives an index expression's attribute, which names a
//! partition's copy of the index (DEC-3108.1).
//!
//! `FigureIndexColname` reads the parsed expression, and the model keeps only
//! its text, so the shapes below are read from the text's tokens. Measured on
//! 16.15 and 18.6, a copy of the parent's index is named by these labels, never
//! by `expr` for each expression. A shape this reading does not know reads as
//! `expr`, the engine's answer for an operator, a literal and the rest.
// A reader of tokens: each question names the tokens it asks about, and every
// other token answers it alike, whatever tokens are added.
#![allow(clippy::wildcard_enum_match_arm)]

#[derive(Debug, Clone, PartialEq, Eq)]
enum T {
    /// An unquoted identifier or key word, folded to lower case as the engine
    /// folds one.
    Word(String),
    Quoted(String),
    Open,
    Close,
    OpenBracket,
    CloseBracket,
    Comma,
    Dot,
    Cast,
    Operator,
    /// An unsigned integer literal: a type's modifier reads it.
    Integer(String),
    /// A literal, a parameter or anything else that names nothing.
    Other,
}

/// What `FigureIndexColname` answers for `text`, or `expr` where it names
/// nothing (`ChooseIndexColumnNames`).
pub(super) fn of(text: &str) -> String {
    match figure(&tokens(text)) {
        (strength, Some(name)) if strength > 0 => name,
        _ => "expr".into(),
    }
}

/// Words that join two operands or negate one, as an operator does.
const OPERATOR_WORDS: &[&str] = &[
    "and", "or", "not", "is", "isnull", "notnull", "in", "like", "ilike", "similar", "between",
    "overlaps", "at", "operator",
];

fn tokens(text: &str) -> Vec<T> {
    let b = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    let word = |c: u8| c.is_ascii_alphanumeric() || c == b'_' || c == b'$' || c >= 0x80;
    // A quoted run from `i`, its quote doubled inside; with `backslash`, a
    // backslash escapes the next byte too (`E'..'`). Returns the end and the text.
    let quoted = |mut i: usize, quote: u8, backslash: bool| {
        let mut text = Vec::new();
        i += 1;
        while i < b.len() {
            if backslash && b[i] == b'\\' && i + 1 < b.len() {
                text.push(b[i + 1]);
                i += 2;
            } else if b[i] == quote && b.get(i + 1) == Some(&quote) {
                text.push(quote);
                i += 2;
            } else if b[i] == quote {
                return (i + 1, String::from_utf8_lossy(&text).into_owned());
            } else {
                text.push(b[i]);
                i += 1;
            }
        }
        (i, String::from_utf8_lossy(&text).into_owned())
    };
    while i < b.len() {
        let c = b[i];
        let next = b.get(i + 1).copied();
        match c {
            _ if c.is_ascii_whitespace() => i += 1,
            b'-' if next == Some(b'-') => {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
            }
            b'/' if next == Some(b'*') => {
                i = text[i + 2..]
                    .find("*/")
                    .map_or(b.len(), |end| i + 2 + end + 2);
            }
            b'(' | b')' | b'[' | b']' | b',' => {
                out.push(match c {
                    b'(' => T::Open,
                    b')' => T::Close,
                    b'[' => T::OpenBracket,
                    b']' => T::CloseBracket,
                    _ => T::Comma,
                });
                i += 1;
            }
            b':' if next == Some(b':') => {
                out.push(T::Cast);
                i += 2;
            }
            b'.' if !next.is_some_and(|n| n.is_ascii_digit()) => {
                out.push(T::Dot);
                i += 1;
            }
            b'"' => {
                let (end, name) = quoted(i, b'"', false);
                out.push(T::Quoted(name));
                i = end;
            }
            b'\'' => {
                i = quoted(i, b'\'', false).0;
                out.push(T::Other);
            }
            b'$' if !next.is_some_and(|n| n.is_ascii_digit()) => {
                // A dollar quote: `$tag$ ... $tag$`.
                let tag_end = text[i + 1..].find('$').map_or(b.len(), |e| i + 1 + e + 1);
                let tag = &text[i..tag_end.min(b.len())];
                i = text[tag_end.min(b.len())..]
                    .find(tag)
                    .map_or(b.len(), |e| tag_end + e + tag.len());
                out.push(T::Other);
            }
            _ if c.is_ascii_digit() || c == b'.' || c == b'$' => {
                let start = i;
                i += 1;
                while i < b.len() && (word(b[i]) || b[i] == b'.') {
                    i += 1;
                }
                let run = &text[start..i];
                out.push(if run.bytes().all(|d| d.is_ascii_digit()) {
                    T::Integer(run.to_owned())
                } else {
                    T::Other
                });
            }
            _ if word(c) => {
                let start = i;
                while i < b.len() && word(b[i]) {
                    i += 1;
                }
                let w = text[start..i].to_ascii_lowercase();
                if b.get(i) == Some(&b'\'') && matches!(w.as_str(), "e" | "b" | "x" | "n") {
                    i = quoted(i, b'\'', w == "e").0;
                    out.push(T::Other);
                } else {
                    out.push(T::Word(w));
                }
            }
            _ if b"+-*/<>=~!@#%^&|`?".contains(&c) => {
                while i < b.len() && b"+-*/<>=~!@#%^&|`?".contains(&b[i]) {
                    i += 1;
                }
                out.push(T::Operator);
            }
            _ => {
                i += 1;
                out.push(T::Other);
            }
        }
    }
    out
}

fn is_word(t: &T, w: &str) -> bool {
    matches!(t, T::Word(x) if x == w)
}

/// The positions of `t` outside every bracket and `CASE .. END`.
fn top(t: &[T]) -> Vec<usize> {
    let mut depth = 0usize;
    let mut out = Vec::new();
    for (i, token) in t.iter().enumerate() {
        if matches!(token, T::Close | T::CloseBracket) || is_word(token, "end") {
            depth = depth.saturating_sub(1);
            continue;
        }
        if depth == 0 {
            out.push(i);
        }
        if matches!(token, T::Open | T::OpenBracket) || is_word(token, "case") {
            depth += 1;
        }
    }
    out
}

/// The position of the bracket, or `END`, that closes the one at `open`, if
/// one opens there.
fn closing(t: &[T], open: usize) -> Option<usize> {
    let opens = |token: &T| matches!(token, T::Open | T::OpenBracket) || is_word(token, "case");
    if !t.get(open).is_some_and(opens) {
        return None;
    }
    let mut depth = 0usize;
    for (i, token) in t.iter().enumerate().skip(open) {
        if opens(token) {
            depth += 1;
        } else if matches!(token, T::Close | T::CloseBracket) || is_word(token, "end") {
            depth = depth.checked_sub(1)?;
            if depth == 0 {
                return Some(i);
            }
        }
    }
    None
}

/// `FigureColnameInternal`: a name and its strength, 2 for a column's or a
/// function's, 1 for a fallback such as a type's or `case`, 0 for none.
fn figure(t: &[T]) -> (u8, Option<String>) {
    if t.first() == Some(&T::Open) && closing(t, 0) == Some(t.len() - 1) {
        let inner = &t[1..t.len() - 1];
        if top(inner).iter().any(|&i| inner[i] == T::Comma) {
            return (2, Some("row".into()));
        }
        return figure(inner);
    }
    let top = top(t);
    if top.iter().any(|&i| {
        t[i] == T::Operator || matches!(&t[i], T::Word(w) if OPERATOR_WORDS.contains(&w.as_str()))
    }) {
        return (0, None);
    }
    if let Some(&i) = top.iter().find(|&&i| is_word(&t[i], "collate")) {
        return figure(&t[..i]);
    }
    if let Some(&i) = top.iter().rev().find(|&&i| t[i] == T::Cast) {
        return cast(&t[..i], &t[i + 1..]);
    }
    primary(t)
}

/// A `TypeCast`: its argument's name where that is strong, else its type's.
fn cast(argument: &[T], ty: &[T]) -> (u8, Option<String>) {
    let (strength, name) = figure(argument);
    if strength > 1 {
        return (strength, name);
    }
    match type_name(ty) {
        Some(name) => (1, Some(name)),
        None => (strength, name),
    }
}

fn name_of(t: &T) -> Option<&str> {
    match t {
        T::Word(w) | T::Quoted(w) => Some(w),
        _ => None,
    }
}

/// The length of a dotted name at the start of `t`: `a`, `a.b`, `a.b.c`.
fn dotted(t: &[T]) -> usize {
    let mut n = 0;
    while t.get(n).and_then(name_of).is_some() {
        n += 1;
        if t.get(n) != Some(&T::Dot) {
            return n;
        }
        n += 1;
    }
    0
}

fn primary(t: &[T]) -> (u8, Option<String>) {
    let Some(last) = t.len().checked_sub(1) else {
        return (0, None);
    };
    // Subscripts: `w[1]` is named as `w` is.
    if t[last] == T::CloseBracket
        && let Some(open) = (0..last).rev().find(|&i| closing(t, i) == Some(last))
        && open > 0
        && !is_word(&t[open - 1], "array")
    {
        return figure(&t[..open]);
    }
    // A field selection: `(f(x)).y`.
    if last >= 2
        && t[last - 1] == T::Dot
        && t[last - 2] == T::Close
        && let Some(name) = name_of(&t[last])
    {
        return (2, Some(name.to_owned()));
    }
    if is_word(&t[0], "case") && closing(t, 0) == Some(last) {
        let inner = &t[1..last];
        if let Some(&i) = top(inner).iter().find(|&&i| is_word(&inner[i], "else")) {
            let (strength, name) = figure(&inner[i + 1..]);
            if strength > 1 {
                return (strength, name);
            }
        }
        return (1, Some("case".into()));
    }
    if is_word(&t[0], "array") && t.get(1) == Some(&T::OpenBracket) {
        return (2, Some("array".into()));
    }
    let n = dotted(t);
    if n == 0 {
        return (0, None);
    }
    let name = name_of(&t[n - 1]).unwrap_or_default().to_owned();
    if n == t.len() {
        return match t {
            [T::Word(w)] if matches!(w.as_str(), "true" | "false" | "null") => (0, None),
            _ => (2, Some(name)),
        };
    }
    if t[n] != T::Open || closing(t, n) != Some(last) {
        return (0, None);
    }
    let arguments = &t[n + 1..last];
    match (n, name.as_str(), &t[0]) {
        (1, "cast", T::Word(_)) => {
            match top(arguments)
                .into_iter()
                .find(|&i| is_word(&arguments[i], "as"))
            {
                Some(i) => cast(&arguments[..i], &arguments[i + 1..]),
                None => (0, None),
            }
        }
        (1, "trim", T::Word(_)) => {
            let name = match arguments.first() {
                Some(T::Word(w)) if w == "leading" => "ltrim",
                Some(T::Word(w)) if w == "trailing" => "rtrim",
                _ => "btrim",
            };
            (2, Some(name.into()))
        }
        _ => (2, Some(name)),
    }
}

/// The last name of a type as the parser keeps it: a key word type by its
/// catalog name (`integer` is `int4`), with its zone, array bounds and `SETOF`
/// left out, and its modifiers too but where one picks the type: `float(p)` is
/// `float4` up to a precision of 24 and `float8` past it (measured on 16.15 and
/// 18.6, the only key word type whose modifier does). An `ARRAY` or `SETOF`
/// type is named as its element is: the name is read from the type as
/// written, and the engine keeps `int4` for `int ARRAY` too.
fn type_name(t: &[T]) -> Option<String> {
    let mut words = Vec::new();
    // The precision of a `float(p)`, the only modifier read.
    let mut precision = None;
    let mut i = 0;
    while i < t.len() {
        match &t[i] {
            T::Open | T::OpenBracket => {
                let close = closing(t, i)?;
                if t[i] == T::Open
                    && matches!(words.as_slice(), ["float"] | ["setof", "float"])
                    && let [T::Integer(p)] = &t[i + 1..close]
                {
                    precision = p.parse::<u32>().ok();
                }
                i = close;
            }
            T::Word(w) => words.push(w.as_str()),
            T::Quoted(w) if t.get(i + 1) != Some(&T::Dot) => return Some(w.clone()),
            T::Quoted(_) => {}
            T::Dot => words.clear(),
            _ => return None,
        }
        i += 1;
    }
    if words.first() == Some(&"setof") {
        words.remove(0);
    }
    if words.len() > 1 && words.last() == Some(&"array") {
        words.pop();
    }
    let with_zone = words.windows(2).any(|w| w == ["with", "time"]);
    let name = match words.as_slice() {
        ["int" | "integer"] => "int4",
        ["smallint"] => "int2",
        ["bigint"] => "int8",
        ["real"] => "float4",
        ["float"] if precision.is_some_and(|p| p <= 24) => "float4",
        ["float"] | ["double", "precision"] => "float8",
        ["decimal" | "dec" | "numeric"] => "numeric",
        ["boolean"] => "bool",
        ["character" | "char" | "nchar"] | ["national", "character" | "char"] => "bpchar",
        ["varchar"] | [.., "varying"] if !words.starts_with(&["bit"]) => "varchar",
        ["bit", "varying"] => "varbit",
        ["time", ..] if with_zone => "timetz",
        ["timestamp", ..] if with_zone => "timestamptz",
        ["time", ..] => "time",
        ["timestamp", ..] => "timestamp",
        ["interval", ..] => "interval",
        [.., last] => last,
        [] => return None,
    };
    Some(name.to_owned())
}

#[cfg(test)]
mod tests {
    use super::of;

    /// Each expression's attribute name as measured on 16.15 and 18.6, written as
    /// a declaration may write it and as `pg_get_indexdef` reads it back.
    #[test]
    fn an_expressions_label_is_the_engines() {
        for (text, label) in [
            ("lower(w)", "lower"),
            ("upper(lower(w))", "upper"),
            ("m.f(w)", "f"),
            ("f(w)", "f"),
            ("coalesce(w, note)", "coalesce"),
            ("COALESCE(w, note)", "coalesce"),
            ("GREATEST(v, k)", "greatest"),
            ("NULLIF(w, note)", "nullif"),
            ("CAST(w AS varchar)", "w"),
            ("((w)::character varying)", "w"),
            ("w::varchar", "w"),
            ("w COLLATE \"C\"", "w"),
            ("(((v + 1))::text)", "text"),
            ("(v+1)::text", "text"),
            ("(v + 1)::integer", "int4"),
            ("(v + 1)::character varying(9)", "varchar"),
            ("(v + 1)::timestamp(3) with time zone", "timestamptz"),
            ("(v + 1)::double precision", "float8"),
            ("(v + 1)::float(24)", "float4"),
            ("(v + 1)::float(1)", "float4"),
            ("(v + 1)::FLOAT ( 24 )", "float4"),
            ("CAST((w || '') AS float(7))", "float4"),
            ("(v + 1)::float(25)", "float8"),
            ("(v + 1)::float(53)", "float8"),
            ("(v + 1)::float", "float8"),
            ("(f || f)::float(24) ARRAY", "float4"),
            ("(f || f)::float(24)[]", "float4"),
            ("(a || a)::int ARRAY", "int4"),
            ("(a || a)::int ARRAY[3]", "int4"),
            ("(a || a)::setof int ARRAY", "int4"),
            ("(w || '')::setof float(10)", "float4"),
            ("(w || '')::bit varying(3)", "varbit"),
            ("(i + i)::interval day to second(2)", "interval"),
            ("(t + i)::time(2) with time zone", "timetz"),
            ("(v + 1)::pg_catalog.int8", "int8"),
            ("(v + 1)::\"My Type\"", "My Type"),
            ("CASE WHEN v > 0 THEN w END", "case"),
            ("CASE WHEN (v > 0) THEN w ELSE NULL::text END", "case"),
            ("CASE WHEN v > 0 THEN w ELSE note END", "note"),
            ("(lower(w) || 'x')", "expr"),
            ("((lower(w) || 'x'::text))", "expr"),
            ("v + 1", "expr"),
            ("-v", "expr"),
            ("w IS NULL", "expr"),
            ("NOT b", "expr"),
            ("'x'", "expr"),
            ("1", "expr"),
            ("true", "expr"),
            ("(w)", "w"),
            ("\"Big Col\"", "Big Col"),
            ("w[1]", "w"),
            ("(f(w)).y", "y"),
            ("ARRAY[v, k]", "array"),
            ("(v, k)", "row"),
            ("trim(w)", "btrim"),
            ("trim(leading 'x' from w)", "ltrim"),
            ("E'it\\'s' || w", "expr"),
            ("lower(w) -- a comment", "lower"),
        ] {
            assert_eq!(of(text), label, "{text}");
        }
    }
}
