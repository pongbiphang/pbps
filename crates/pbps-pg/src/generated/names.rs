//! What a text can mention, read once (#3623).
//!
//! The ordering passes ask one text about many names: a module's body against
//! every table, every other module and every generated expression of the plan.
//! Each exact question lexes the text again, so the pairs cost the text's
//! length each. [`Mentions`] lexes a text once into its identifiers, and a
//! question whose name is not among them is answered without the exact call.
//!
//! The set only has to be a superset: a name it lacks is certainly not named by
//! the exact scans (`may_call`, `names_table`), and a name it holds still goes
//! to the exact scan, which decides. So it ignores what only narrows a match
//! (a reserved word needing a dot before it) and reads identifiers with the one
//! tokenizer the exact scan uses (`impact::tokens`).

use pbps_dialect::TextNames;
use std::collections::BTreeSet;

/// The identifiers of a text, and of the contents of each of its string
/// literals (an OID-alias literal names an object, DEC-1364.1).
#[derive(Default)]
pub(crate) struct Mentions {
    /// Bare words, folded to ASCII lowercase: the scan compares a lowercase
    /// name with a word ignoring ASCII case, and nothing else.
    bare: BTreeSet<String>,
    /// Quoted identifiers with their quotes, as the scan compares them with
    /// the quoted spelling of the name.
    quoted: BTreeSet<String>,
    /// The same, without the quotes: a name with no quote in it is compared
    /// whole against these, which asks for no allocation per question.
    inner: BTreeSet<String>,
    /// Whether any identifier starts with an underscore, bare or quoted: the
    /// array spellings of a table are such, and most texts have none.
    underscored: bool,
}

impl Mentions {
    pub(crate) fn of(text: &str) -> Self {
        let mut out = Self::default();
        out.read(&crate::LEXICON.code_only(text));
        for contents in crate::LEXICON.string_literals(text) {
            out.read(&crate::LEXICON.code_only(&contents));
        }
        out
    }

    fn read(&mut self, code: &str) {
        for token in crate::impact::tokens(code) {
            match token {
                crate::impact::Token::Quoted(token) => {
                    self.underscored |= token.starts_with("\"_");
                    self.inner.insert(token[1..token.len() - 1].to_owned());
                    self.quoted.insert(token.to_owned());
                }
                crate::impact::Token::Bare { word, .. } => {
                    self.underscored |= word.starts_with('_');
                    self.bare.insert(word.to_ascii_lowercase());
                }
            }
        }
    }

    /// Whether the scan could find `name`: its bare spelling if it is one, or
    /// its quoted spelling. A name the engine cannot quote is no match either.
    fn has(&self, name: &str) -> bool {
        // A name the engine cannot quote is no match for the scan, and here it
        // is only a name this reads as one that might be (the scan decides).
        let quoted = if name.contains('"') {
            crate::quote(name).is_ok_and(|quoted| self.quoted.contains(&quoted))
        } else {
            self.inner.contains(name)
        };
        quoted || (!name.bytes().any(|b| b.is_ascii_uppercase()) && self.bare.contains(name))
    }

    /// Whether some identifier starts with `prefix`, bare (folded) or quoted
    /// (the prefix then starts with its quote).
    fn has_prefix(&self, prefix: &str) -> bool {
        let starts = |set: &BTreeSet<String>| {
            set.range(prefix.to_owned()..)
                .next()
                .is_some_and(|word| word.starts_with(prefix))
        };
        starts(&self.bare) || starts(&self.quoted)
    }
}

impl TextNames for Mentions {
    fn may_call(&self, name: &str) -> bool {
        self.has(name)
    }

    /// `names_table` reads the table's name, its array type `_name`, the
    /// array's collision spellings `_name_<n>`, and, for a name too long for
    /// the array, every prefix of the array name. The last is not worth a
    /// rule: a name that long answers "may" and goes to the exact scan.
    fn may_name_table(&self, table: &pbps_model::TableName) -> bool {
        if self.has(&table.name) {
            return true;
        }
        if table.name.len() + 1 > 62 || table.name.contains('"') {
            return true;
        }
        if !self.underscored {
            return false;
        }
        let array = format!("_{}", table.name);
        self.has(&array)
            || self.has_prefix(&format!("{array}_"))
            || self.has_prefix(&format!("\"{array}_"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    /// Texts that stress each rule the exact scans have: quoting, folding,
    /// reserved words, literals, dollar quotes, comments, escapes, prefixes,
    /// digit-suffixed array spellings and non-ASCII names.
    const TEXTS: &[&str] = &[
        "select f(1)",
        "SELECT F(1)",
        "select \"F\"(1)",
        "select \"f\"(1)",
        "select app.f(1) + app . \"g\" (2)",
        "select 'app.f(integer)'::regprocedure",
        "select E'app.\\\"f\\\"'::regproc, regprocedure('app.g(int)')",
        "select $$ f() $$, $q$ 'g' $q$",
        "select 1 -- f\n, 2 /* g */",
        "select \"a\"\"b\", \"a\"\"\"",
        "select ÉCOLE, \"École\", école",
        "select U&\"\\0066\", U&'\\0067'",
        "select _t, _T, \"_t\", _t_1, \"_t_12\", x::_t_3, _t_9a, _tt",
        "select x[1]::\"_t_4\"",
        "select, select.f, a.select, a . /* c */ select",
        "'select(integer)'::regprocedure, 'a.\"select\"'::regproc",
        "select \"unterminated",
        "select 'unterminated",
        "select t.ab, ab, a, abc, \"ab\" from t",
        "create function app.big() returns int as $$ select name_with_digits_7 $$",
        "select ſ, K, \"\u{212a}\"",
    ];

    const NAMES: &[&str] = &[
        "f",
        "F",
        "g",
        "a",
        "ab",
        "abc",
        "a\"b",
        "École",
        "école",
        "ÉCOLE",
        "select",
        "t",
        "T",
        "t_1",
        "tt",
        "name_with_digits_7",
        "_t",
        "big",
        "ſ",
        "K",
        "x y",
    ];

    fn tables() -> Vec<pbps_model::TableName> {
        let long = "a".repeat(63);
        NAMES
            .iter()
            .map(|n| pbps_model::TableName::new("app", *n))
            .chain([pbps_model::TableName::new("app", long)])
            .collect()
    }

    /// The whole contract of the set: where an exact scan says yes, so does the
    /// set. Run over every text and name, and over the SQL of the repository.
    fn check(text: &str, names: &[String], tables: &[pbps_model::TableName]) -> (usize, usize) {
        let set = Mentions::of(text);
        let (mut yes, mut skipped) = (0, 0);
        for name in names {
            let exact = super::super::may_call(text, name);
            assert!(!exact || set.may_call(name), "{name:?} in {text:?}");
            yes += usize::from(exact);
            skipped += usize::from(!set.may_call(name));
        }
        for table in tables {
            let exact = super::super::names_table(text, table);
            assert!(!exact || set.may_name_table(table), "{table:?} in {text:?}");
            yes += usize::from(exact);
            skipped += usize::from(!set.may_name_table(table));
        }
        (yes, skipped)
    }

    #[test]
    fn the_set_holds_every_name_an_exact_scan_finds_in_the_hard_cases() {
        let names: Vec<String> = NAMES.iter().map(|n| (*n).to_owned()).collect();
        let tables = tables();
        let (mut yes, mut skipped) = (0, 0);
        for text in TEXTS {
            let (y, s) = check(text, &names, &tables);
            yes += y;
            skipped += s;
        }
        // Not vacuous either way: the cases hold names, and the set drops others.
        assert!(yes > 25, "{yes}");
        assert!(skipped > yes, "{skipped}");
    }

    /// The SQL under `dir`, in path order. Every directory and file must read: a
    /// corpus that silently lost a part would still pass. A symlink is not
    /// followed, so only what the directory itself holds is read.
    fn sql_under(dir: &Path, out: &mut Vec<String>) {
        let mut entries: Vec<_> = std::fs::read_dir(dir)
            .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
            .map(|entry| entry.unwrap_or_else(|e| panic!("{}: {e}", dir.display())))
            .collect();
        entries.sort_by_key(std::fs::DirEntry::file_name);
        for entry in entries {
            let path = entry.path();
            let kind = entry
                .file_type()
                .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            if kind.is_dir() {
                sql_under(&path, out);
            } else if kind.is_file()
                && matches!(
                    path.extension().and_then(|e| e.to_str()),
                    Some("sql" | "golden")
                )
            {
                out.push(
                    std::fs::read_to_string(&path)
                        .unwrap_or_else(|e| panic!("{}: {e}", path.display())),
                );
            }
        }
    }

    #[test]
    fn the_set_holds_every_name_an_exact_scan_finds_in_the_sql_of_the_repository() {
        // The fixture directories that hold SQL, by name: a build directory or a
        // file beside the repository's own is never part of the corpus.
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut files = Vec::new();
        for dir in ["crates/pbps-cli/tests/fixtures", "scripts/fixtures"] {
            sql_under(&root.join(dir), &mut files);
        }
        assert!(files.len() > 20, "{} files", files.len());
        // Statements, not files, keep each text short; the names are the
        // words the files hold, plus the hard names.
        let texts: Vec<&str> = files
            .iter()
            .flat_map(|f| f.split(';'))
            .filter(|s| (20..2000).contains(&s.len()))
            .step_by(7)
            .take(300)
            .collect();
        let mut names: BTreeSet<String> = NAMES.iter().map(|n| (*n).to_owned()).collect();
        for text in &texts {
            names.extend(
                text.split(|c: char| !c.is_alphanumeric() && c != '_')
                    .filter(|w| w.len() > 2)
                    .map(str::to_owned),
            );
        }
        let names: Vec<String> = names.into_iter().step_by(11).take(80).collect();
        let tables: Vec<_> = names
            .iter()
            .take(30)
            .map(|n| pbps_model::TableName::new("app", n.as_str()))
            .collect();
        let yes: usize = texts.iter().map(|t| check(t, &names, &tables).0).sum();
        assert!(yes > 20, "{yes} yes answers over {} texts", texts.len());
    }

    #[test]
    fn a_name_the_text_lacks_is_not_held() {
        let set = Mentions::of("select f(1), 'g(integer)'::regprocedure, \"H\"");
        assert!(set.may_call("f") && set.may_call("g") && set.may_call("H"));
        // Negative: other names, other case of a quoted one, and a longer name.
        assert!(!set.may_call("h") && !set.may_call("ff") && !set.may_call("x"));
        let table = pbps_model::TableName::new("app", "t");
        assert!(!set.may_name_table(&table));
        assert!(Mentions::of("select x::_t_12").may_name_table(&table));
        assert!(Mentions::of("select x::\"_t\"").may_name_table(&table));
    }
}
