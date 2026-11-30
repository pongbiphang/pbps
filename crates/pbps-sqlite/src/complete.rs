//! Where SQLite says a statement ends (#3093).
//!
//! A port of `sqlite3_complete`, from `complete.c` of SQLite 3.54.1 (the
//! bundled library): the token classes `;`, white space, `EXPLAIN`, `CREATE`,
//! `TEMP`, `TRIGGER`, `END` and "other", and its transition table. It is a
//! lexical rule and not a parse: it is what the `sqlite3` shell asks to know
//! whether a line ends a statement, and it holds that a `CREATE TRIGGER` ends
//! only at `;END;`, so the `;` inside a trigger's body, and the `END` of a
//! `CASE ... END`, end nothing. A hand-written scan for `BEGIN ... END` nesting
//! is where such code goes wrong, so there is none.
//!
//! It is ported because it cannot be called: the workspace forbids `unsafe`,
//! and `rusqlite` has no safe wrapper for the function. The tests hold the port
//! to the bundled engine.
//!
//! The runs of comments, strings and quoted names are [`lexis`]'s, which reads
//! them where `complete.c` does (a doubled quote is one run there and two
//! "other" tokens here, which the table cannot tell apart). Words are read as
//! `complete.c` reads them: ASCII letters and digits, `_`, `$` and every
//! non-ASCII character.

use crate::ident::identifier_continues;
use crate::lexis::{self, Piece};

#[derive(Debug, Clone, Copy)]
enum Token {
    Semi,
    Space,
    Other,
    Explain,
    Create,
    Temp,
    Trigger,
    End,
}

/// `complete.c`'s states, in its order.
const NOTHING: u8 = 0;
const START: u8 = 1;

/// `complete.c`'s `trans` table: a row per state, a column per [`Token`].
///
/// States: 0 nothing seen, 1 at the beginning or end of a statement (complete),
/// 2 in a statement that one `;` ends, 3 after `EXPLAIN`, 4 after `CREATE`
/// (and `TEMP`), 5 inside a trigger, 6 after a `;` inside a trigger, 7 after
/// `;END` inside a trigger.
#[rustfmt::skip]
const TRANSITIONS: [[u8; 8]; 8] = [
    // ;  space other explain create temp trigger end
    [1, 0, 2, 3, 4, 2, 2, 2], // 0 nothing
    [1, 1, 2, 3, 4, 2, 2, 2], // 1 start
    [1, 2, 2, 2, 2, 2, 2, 2], // 2 normal
    [1, 3, 3, 2, 4, 2, 2, 2], // 3 explain
    [1, 4, 2, 2, 2, 4, 5, 2], // 4 create
    [6, 5, 5, 5, 5, 5, 5, 5], // 5 trigger
    [6, 6, 5, 5, 5, 5, 5, 7], // 6 semi
    [1, 7, 5, 5, 5, 5, 5, 5], // 7 end
];

fn word(text: &str) -> Token {
    let keyword = |w: &str| text.eq_ignore_ascii_case(w);
    if keyword("create") {
        Token::Create
    } else if keyword("trigger") {
        Token::Trigger
    } else if keyword("temp") || keyword("temporary") {
        Token::Temp
    } else if keyword("end") {
        Token::End
    } else if keyword("explain") {
        Token::Explain
    } else {
        Token::Other
    }
}

/// The machine's state and where it first reached [`START`].
struct Machine {
    state: u8,
    /// The byte after the first `;` that completed a statement.
    first_end: Option<usize>,
}

impl Machine {
    fn step(&mut self, token: Token, end: usize) {
        self.state = TRANSITIONS[usize::from(self.state)][token as usize];
        // Only a `;` leads to `START` from another state.
        if self.state == START && matches!(token, Token::Semi) {
            self.first_end.get_or_insert(end);
        }
    }
}

/// Runs the table over `sql`. `false` when a string, a quoted name or a comment
/// is left open, which no state completes.
fn run(sql: &str) -> (Machine, bool) {
    let mut machine = Machine {
        state: NOTHING,
        first_end: None,
    };
    // `complete.c` reads a C string: a NUL ends it.
    let sql = sql.split('\0').next().unwrap_or_default();
    let pieces = lexis::pieces(sql);
    let mut at = 0;
    for (index, piece) in pieces.iter().enumerate() {
        match *piece {
            Piece::Code(code) => {
                let mut chars = code.char_indices().peekable();
                while let Some((from, c)) = chars.next() {
                    let mut to = from + c.len_utf8();
                    let token = if c == ';' {
                        Token::Semi
                    } else if lexis::is_space(c) {
                        Token::Space
                    } else if identifier_continues(c) {
                        while let Some((next, d)) = chars.next_if(|(_, d)| identifier_continues(*d))
                        {
                            to = next + d.len_utf8();
                        }
                        word(&code[from..to])
                    } else {
                        Token::Other
                    };
                    machine.step(token, at + to);
                }
                at += code.len();
            }
            Piece::Comment(comment) => {
                // A `--` comment that runs to the end of the text, with no
                // line end after it, ends the run with the state as it is, as
                // `complete.c` does (#3159). A `/*` left open completes
                // nothing.
                if comment.starts_with("--") {
                    if index + 1 == pieces.len() {
                        break;
                    }
                } else if !lexis::closes(*piece) {
                    return (machine, false);
                }
                at += comment.len();
                machine.step(Token::Space, at);
            }
            Piece::Quoted(quoted) => {
                if !lexis::closes(*piece) {
                    return (machine, false);
                }
                at += quoted.len();
                machine.step(Token::Other, at);
            }
        }
    }
    (machine, true)
}

/// What `sqlite3_complete` answers for `sql`: every comment, string and quoted
/// name is closed and the text ends where a statement ends.
#[cfg(test)]
fn is_complete(sql: &str) -> bool {
    let (machine, closed) = run(sql);
    closed && machine.state == START
}

/// Whether `sql` is complete at its very end and nowhere before it: one
/// statement, with its `;`, and nothing after.
#[must_use]
pub(crate) fn is_one_statement(sql: &str) -> bool {
    run(sql).0.first_end == Some(sql.len())
}

#[cfg(test)]
mod tests;
