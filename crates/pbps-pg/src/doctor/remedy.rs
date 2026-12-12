//! What repairs a right `doctor --plan` found missing (DEC-3443.1), in this
//! engine's statements. The answers already spell the right and the
//! securable as a `GRANT` names them, so the remedy is written from those
//! words and never from the demand: the derived answers (a referrer's
//! columns, a schema's `USAGE`) have no demand of their own.
//!
//! A privilege has a `GRANT`. What no `GRANT` gives (ownership, the grant
//! option, the authority to revoke another's entry) is repaired by
//! another statement or by an instruction, whichever is true of it. Where the
//! words cannot be written as a statement that is certain to parse (a name
//! that needs escaping to be shown, a securable no statement names), there is
//! no statement: a broken one is worse than none.

use pbps_model::escape::Escaped;

use super::{GIVE_TO_OWNER, INSTALL, OWNERSHIP};

/// What repairs `right` on `on`, for the account written `principal`
/// (already a quoted placeholder, since the account's name is not known
/// here). `None` where nothing is certain.
pub fn remedy(right: &str, on: &str, principal: &str) -> Option<String> {
    // A name the plan carries is shown as it is only when nothing in it
    // needs escaping; the backslash is the escape's own and is a legal
    // character of an identifier.
    let plain = |s: &str| {
        let visible = s.replace('\\', "");
        Escaped(&visible).to_string() == visible && !s.contains("<unquotable")
    };
    if !plain(right) || !plain(on) {
        return None;
    }
    if right == GIVE_TO_OWNER {
        return give_to_owner(on, principal);
    }
    if right == INSTALL {
        return Some(format!(
            "GRANT CREATE ON DATABASE \"<database>\" TO {principal};"
        ));
    }
    if right.starts_with("the authority of grantor ") {
        return Some(
            "run the plan's REVOKE as the grantor this finding names, or as a superuser".to_owned(),
        );
    }
    if right.ends_with("(PostgreSQL 17 or later)") {
        return Some(
            "use a PostgreSQL 17 or later server, or drop `maintain` from the declarations"
                .to_owned(),
        );
    }
    if right == OWNERSHIP || right.starts_with(&format!("{OWNERSHIP} (")) {
        let target = Target::of(on)?;
        return Some(format!(
            "ALTER {} OWNER TO {principal};",
            target.alterable()
        ));
    }
    let (words, option) = match right.strip_suffix(" WITH GRANT OPTION") {
        Some(words) => (words, " WITH GRANT OPTION"),
        None => (right, ""),
    };
    // A list is "any of": the first is the narrowest.
    let word = words.split(" or ").next()?;
    if !word.chars().all(|c| c.is_ascii_uppercase() || c == ' ') {
        return None;
    }
    let granted = Target::of(on).and_then(|t| t.grant(word));
    Some(match granted {
        Some((columns, object)) => {
            format!("GRANT {word}{columns} ON {object} TO {principal}{option};")
        }
        // The securable no statement of its own names: a sequence a column
        // owns, or what a table's `serial-sequences` reach.
        None => format!("grant {word}{option} on {on} to {principal}, then rerun `doctor --plan`"),
    })
}

/// The new owner of what a table's `serial` adds: the table's owner role,
/// which the login must be able to `SET ROLE` to (a member before 16) and
/// which needs `CREATE` where the object goes.
fn give_to_owner(on: &str, principal: &str) -> Option<String> {
    let target = Target::of(on)?;
    Some(format!(
        "GRANT \"<owner role>\" TO {principal}; GRANT CREATE ON SCHEMA {} TO \"<owner role>\";",
        target.schema
    ))
}

/// A securable as the answers spell it: `TABLE "s"."t" ("a", "b")`.
struct Target<'a> {
    kind: &'a str,
    /// The name, each part quoted, as the statement writes it.
    name: &'a str,
    /// The schema's quoted name: the first part, or the whole of a schema's.
    schema: &'a str,
    /// What follows the name: a column list or a routine's arguments.
    tail: &'a str,
}

/// The kinds of securable the answers spell, as they begin.
const KINDS: [&str; 8] = [
    "SCHEMA",
    "TABLE",
    "TYPE",
    "ROUTINE",
    "EXTENSION",
    "SEQUENCE",
    "TEXT SEARCH CONFIGURATION",
    "TEXT SEARCH DICTIONARY",
];

impl<'a> Target<'a> {
    fn of(on: &'a str) -> Option<Self> {
        let kind = KINDS
            .iter()
            .find(|k| on.strip_prefix(**k).is_some_and(|r| r.starts_with(' ')))?;
        let rest = &on[kind.len() + 1..];
        let (first, mut after) = quoted(rest)?;
        let mut len = first.len();
        // Every kind but a schema and an extension is named by two parts.
        if !matches!(*kind, "SCHEMA" | "EXTENSION") {
            after = after.strip_prefix('.')?;
            let (second, after_second) = quoted(after)?;
            len += 1 + second.len();
            after = after_second;
        }
        Some(Self {
            kind,
            name: &rest[..len],
            schema: first,
            tail: after,
        })
    }

    /// The words an `ALTER` of it takes.
    fn alterable(&self) -> String {
        format!("{} {}{}", self.kind, self.name, self.tail)
    }

    /// `GRANT word[(columns)] ON object` of it, where the engine has one.
    fn grant(&self, word: &str) -> Option<(String, String)> {
        let table = [
            "SELECT",
            "INSERT",
            "UPDATE",
            "DELETE",
            "TRUNCATE",
            "REFERENCES",
            "TRIGGER",
            "MAINTAIN",
        ];
        let column = ["SELECT", "INSERT", "UPDATE", "REFERENCES"];
        let columns = self
            .tail
            .trim()
            .strip_prefix('(')
            .and_then(|t| t.strip_suffix(')'));
        match (self.kind, word) {
            ("TABLE", w) if table.contains(&w) => match (self.tail.is_empty(), columns) {
                (true, _) => Some((String::new(), format!("TABLE {}", self.name))),
                (false, Some(list)) if column.contains(&w) => {
                    let list = if list == "any one column" {
                        "\"<column>\""
                    } else {
                        list
                    };
                    Some((format!(" ({list})"), format!("TABLE {}", self.name)))
                }
                (false, _) => Some((String::new(), format!("TABLE {}", self.name))),
            },
            ("SCHEMA", "USAGE" | "CREATE")
            | ("TYPE", "USAGE")
            | ("SEQUENCE", "USAGE" | "SELECT" | "UPDATE") => {
                Some((String::new(), format!("{} {}", self.kind, self.name)))
            }
            ("ROUTINE", "EXECUTE") => {
                Some((String::new(), format!("ROUTINE {}{}", self.name, self.tail)))
            }
            _ => None,
        }
    }
}

/// One quoted identifier at the start of `s`, and what follows it. A quote
/// inside is doubled.
fn quoted(s: &str) -> Option<(&str, &str)> {
    let rest = s.strip_prefix('"')?;
    let bytes = rest.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'"' {
            if bytes.get(i + 1) == Some(&b'"') {
                i += 2;
                continue;
            }
            return Some((&s[..i + 2], &rest[i + 1..]));
        }
        i += 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const P: &str = "\"<database role>\"";

    #[test]
    fn a_privilege_is_repaired_by_the_narrowest_grant_that_names_it() {
        let grant = |right, on| remedy(right, on, P);
        assert_eq!(
            grant("SELECT", "TABLE \"app\".\"t\""),
            Some("GRANT SELECT ON TABLE \"app\".\"t\" TO \"<database role>\";".to_owned())
        );
        // The columns stay the grant's own; an any-of list takes its first.
        assert_eq!(
            grant("UPDATE", "TABLE \"app\".\"t\" (\"a\", \"b c\")").as_deref(),
            Some("GRANT UPDATE (\"a\", \"b c\") ON TABLE \"app\".\"t\" TO \"<database role>\";")
        );
        assert_eq!(
            grant("SELECT or UPDATE", "TABLE \"app\".\"t\" (any one column)").as_deref(),
            Some("GRANT SELECT (\"<column>\") ON TABLE \"app\".\"t\" TO \"<database role>\";")
        );
        assert_eq!(
            grant("USAGE", "SCHEMA \"app\"").as_deref(),
            Some("GRANT USAGE ON SCHEMA \"app\" TO \"<database role>\";")
        );
        assert_eq!(
            grant("EXECUTE", "ROUTINE \"app\".\"f\"(integer, text)").as_deref(),
            Some("GRANT EXECUTE ON ROUTINE \"app\".\"f\"(integer, text) TO \"<database role>\";")
        );
        // Quotes inside a name are doubled, and a dot inside one is no
        // separator.
        assert_eq!(
            grant("SELECT", "TABLE \"a\"\"b\".\"c.d\"").as_deref(),
            Some("GRANT SELECT ON TABLE \"a\"\"b\".\"c.d\" TO \"<database role>\";")
        );
        assert_eq!(
            grant("SELECT WITH GRANT OPTION", "TABLE \"app\".\"g\"").as_deref(),
            Some("GRANT SELECT ON TABLE \"app\".\"g\" TO \"<database role>\" WITH GRANT OPTION;")
        );
    }

    #[test]
    fn what_no_grant_gives_is_repaired_as_it_is_given() {
        let table = "TABLE \"app\".\"t\"";
        assert_eq!(
            remedy("OWNERSHIP", table, P).as_deref(),
            Some("ALTER TABLE \"app\".\"t\" OWNER TO \"<database role>\";")
        );
        assert_eq!(
            remedy("OWNERSHIP (of it or of its schema)", "SCHEMA \"app\"", P).as_deref(),
            Some("ALTER SCHEMA \"app\" OWNER TO \"<database role>\";")
        );
        // The owner is not named in the answer: the statements say so, and
        // the schema is the table's.
        assert_eq!(
            remedy(GIVE_TO_OWNER, table, P).as_deref(),
            Some(
                "GRANT \"<owner role>\" TO \"<database role>\"; \
                 GRANT CREATE ON SCHEMA \"app\" TO \"<owner role>\";"
            )
        );
        assert_eq!(
            remedy(INSTALL, "EXTENSION \"hstore\"", P).as_deref(),
            Some("GRANT CREATE ON DATABASE \"<database>\" TO \"<database role>\";")
        );
        let revoke = "the authority of grantor \"o\" to revoke SELECT from \"r\"";
        let said = remedy(revoke, table, P).unwrap();
        assert!(
            said.contains("as the grantor") && !said.contains("GRANT"),
            "{said}"
        );
    }

    #[test]
    fn a_remedy_that_could_not_be_pasted_is_not_offered() {
        // A name that needs escaping to be shown is not pasted as it is.
        assert_eq!(remedy("SELECT", "TABLE \"app\".\"a\nb\"", P), None);
        assert_eq!(
            remedy("SELECT", "TABLE \"app\".\"<unquotable: x>\"", P),
            None
        );
        // A privilege the kind does not have is an instruction, not a
        // statement the server refuses.
        let said = remedy("USAGE WITH GRANT OPTION", "TABLE \"app\".\"t\"", P).unwrap();
        assert!(!said.starts_with("GRANT"), "{said}");
        let said = remedy("USAGE", "SEQUENCE owned by app.t.id", P).unwrap();
        assert!(!said.starts_with("GRANT"), "{said}");
        // Words no right is spelled in.
        assert_eq!(remedy("whatever it is", "TABLE \"app\".\"t\"", P), None);
        assert_eq!(remedy("OWNERSHIP", "the tables a write reaches", P), None);
    }
}
