//! What repairs a right `doctor --plan` found missing (DEC-3443.1): a
//! statement the engine accepts, or a sentence. Never a guess.
//!
//! It is written where the answer's structure is still known: the right as
//! the demand states it and the securable as raw name parts, so no statement
//! is built from display text. A name is quoted by [`crate::quote_shown`],
//! which names the same object under any setting and prints on one line; it
//! is shown in a sentence through `Escaped`.
//!
//! A statement is offered only in one of the forms below, each of which a
//! live test runs on PostgreSQL 16 and 18 (`remedies3443`); anything else is
//! an instruction naming what to do and who can.
//!
//! - `GRANT <word> ON TABLE <name> TO <account>;`
//! - `GRANT <word> (<columns>) ON TABLE <name> TO <account>;`
//! - `GRANT <word> ON SCHEMA <name> TO <account>;`
//! - the first two and the third with `WITH GRANT OPTION`
//! - `ALTER TABLE <name> OWNER TO <account>;`
//! - `ALTER SCHEMA <name> OWNER TO <account>;`

use pbps_db::doctor::{Remedy, Right, Securable as On};
use pbps_model::escape::Escaped;
use pbps_model::{GrantTarget, Permission};

use super::data::Created;
use super::plan::{grant_word, reported, spell};

/// What a table takes. `MAINTAIN` is no word before PostgreSQL 17, and the
/// writer does not know the server.
const TABLE: [&str; 7] = [
    "SELECT",
    "INSERT",
    "UPDATE",
    "DELETE",
    "TRUNCATE",
    "REFERENCES",
    "TRIGGER",
];
const COLUMN: [&str; 4] = ["SELECT", "INSERT", "UPDATE", "REFERENCES"];
const SCHEMA: [&str; 2] = ["USAGE", "CREATE"];

/// What repairs `right` on `on`. `trusted` is what the catalog said of an
/// extension version, where it was asked.
pub fn remedy(right: &Right, on: &On, trusted: Option<bool>) -> Remedy {
    statement(right, on).unwrap_or_else(|| Remedy::Instruction(instruction(right, on, trusted)))
}

/// What repairs a right the account's own default privileges do not give on
/// what the plan creates: nothing exists yet to grant on.
pub(super) fn by_default(schema: &str, kind: Created, words: &str) -> Remedy {
    let objects = match kind {
        Created::Table => "TABLES",
        Created::Sequence => "SEQUENCES",
        Created::Function => "FUNCTIONS",
        Created::Type => "TYPES",
    };
    let (word, schema) = (first(words), Escaped(&super::spelled(schema)).to_string());
    Remedy::Instruction(format!(
        "the account's own default privileges in schema {schema} leave it without {word} on what \
         this plan creates there: as the account, run ALTER DEFAULT PRIVILEGES IN SCHEMA \
         {schema} GRANT {word} ON {objects} TO the account"
    ))
}

/// A grant by whoever may make it, for a securable no statement here names.
pub(super) fn by_name(right: &str, on: &str) -> Remedy {
    Remedy::Instruction(format!(
        "have the owner of {}, or a role that may grant it, grant the account {} on it",
        Escaped(on),
        Escaped(right)
    ))
}

/// `MAINTAIN` before PostgreSQL 17.
pub(super) fn maintain() -> Remedy {
    Remedy::Instruction(
        "use a PostgreSQL 17 or later server, or drop `maintain` from the declarations".to_owned(),
    )
}

/// The first of the privileges a right accepts: any of them is enough, and
/// the first is the narrowest the engine's lists are written in.
fn first(words: &str) -> &str {
    words.split(", ").next().unwrap_or(words)
}

fn statement(right: &Right, on: &On) -> Option<Remedy> {
    let quoted = |part: &str| crate::quote_shown(part).ok();
    let name =
        |o: &pbps_model::ObjectName| Some(format!("{}.{}", quoted(&o.schema)?, quoted(&o.name)?));
    let grant = |word: &str, columns: &str, target: String, option: &str| Remedy::Statement {
        before: format!("GRANT {word}{columns} ON {target} TO "),
        after: format!("{option};"),
    };
    let alter = |target: String| Remedy::Statement {
        before: format!("ALTER {target} OWNER TO "),
        after: ";".to_owned(),
    };
    match (right, on) {
        (Right::Privilege(words), On::Relation(o)) if TABLE.contains(&first(words)) => {
            Some(grant(first(words), "", format!("TABLE {}", name(o)?), ""))
        }
        (Right::Privilege(words), On::Columns(o, columns)) if COLUMN.contains(&first(words)) => {
            let list: Option<Vec<String>> = columns.iter().map(|c| quoted(c.raw())).collect();
            let columns = format!(" ({})", list?.join(", "));
            Some(grant(
                first(words),
                &columns,
                format!("TABLE {}", name(o)?),
                "",
            ))
        }
        (Right::Privilege(words), On::Schema(s)) if SCHEMA.contains(&first(words)) => Some(grant(
            first(words),
            "",
            format!("SCHEMA {}", quoted(s)?),
            "",
        )),
        (Right::GrantOption(p), On::Grant(GrantTarget::Object(o)))
            if TABLE.contains(&grant_word(*p)) && *p != Permission::SerialSequences =>
        {
            Some(grant(
                grant_word(*p),
                "",
                format!("TABLE {}", name(o)?),
                " WITH GRANT OPTION",
            ))
        }
        (Right::GrantOption(p), On::Grant(GrantTarget::Schema(s)))
            if SCHEMA.contains(&grant_word(*p)) && *p != Permission::SerialSequences =>
        {
            Some(grant(
                grant_word(*p),
                "",
                format!("SCHEMA {}", quoted(s)?),
                " WITH GRANT OPTION",
            ))
        }
        (Right::Ownership | Right::Drop, On::Relation(o)) => {
            Some(alter(format!("TABLE {}", name(o)?)))
        }
        (Right::Ownership | Right::Drop, On::Schema(s)) => {
            Some(alter(format!("SCHEMA {}", quoted(s)?)))
        }
        _ => None,
    }
}

fn instruction(right: &Right, on: &On, trusted: Option<bool>) -> String {
    let at = spell(on);
    match right {
        Right::Ownership | Right::Drop => format!(
            "apply as a role that owns {}, or is a member of its owner",
            Escaped(&at)
        ),
        Right::GiveToOwner => format!(
            "make the account able to set its role to the owner of {} (a member before \
             PostgreSQL 16), and give that role CREATE on the schema",
            Escaped(&at)
        ),
        Right::Revoke(..) => {
            "run the REVOKE as the grantor of the entry the finding names, or as a superuser"
                .to_owned()
        }
        Right::Install(_) if trusted == Some(true) => {
            "have a role that may grant it give the account CREATE on the database, or apply as \
             a superuser"
                .to_owned()
        }
        Right::Install(_) => "apply as a superuser: this version is not trusted".to_owned(),
        // The question asks the table's sequences (the partition root's, for
        // a partition), so the grant is on those, not on the table.
        Right::GrantOption(Permission::SerialSequences) => format!(
            "as the owner of each sequence owned by a column of {} (of its partition root, for a \
             partition), or a role that may grant it, grant the account USAGE WITH GRANT OPTION \
             on it",
            Escaped(&at)
        ),
        Right::Privilege(_) | Right::GrantOption(_) => match by_name(&reported(right), &at) {
            Remedy::Instruction(text) => text,
            Remedy::Statement { .. } => String::new(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lock::Mode;
    use pbps_model::ObjectName;

    fn table(name: &str) -> On {
        On::Relation(ObjectName::new("app", name))
    }

    /// The statement's text, with the account filled in as the placeholder.
    fn statement(remedy: &Remedy) -> Option<String> {
        match remedy {
            Remedy::Statement { before, after } => Some(format!("{before}\"<account>\"{after}")),
            Remedy::Instruction(_) => None,
        }
    }

    fn instruction_of(remedy: &Remedy) -> &str {
        match remedy {
            Remedy::Instruction(text) => text,
            Remedy::Statement { .. } => panic!("a statement: {remedy:?}"),
        }
    }

    /// F1: a statement is built from the raw names, never from the text a
    /// finding shows them in.
    #[test]
    fn a_statement_names_the_raw_table_and_a_control_character_is_quoted_by_its_code() {
        let select = Right::Privilege("SELECT");
        let said = |name| statement(&remedy(&select, &table(name), None));
        // A backslash is the name's own, not the display's escape.
        assert_eq!(
            said("back\\slash").as_deref(),
            Some("GRANT SELECT ON TABLE \"app\".\"back\\slash\" TO \"<account>\";")
        );
        assert_eq!(
            said("dot.and\"quote").as_deref(),
            Some("GRANT SELECT ON TABLE \"app\".\"dot.and\"\"quote\" TO \"<account>\";")
        );
        // A newline never reaches the line: the same name, by its code point.
        let newline = said("new\nline").unwrap();
        assert_eq!(
            newline,
            "GRANT SELECT ON TABLE \"app\".U&\"new\\000Aline\" TO \"<account>\";"
        );
        // Negative: a name no statement carries is an instruction.
        let nul = remedy(&select, &table("a\0b"), None);
        assert!(statement(&nul).is_none(), "{nul:?}");
    }

    /// F2: what the plan creates has no object to grant on.
    #[test]
    fn a_right_missing_on_what_the_plan_creates_is_an_instruction_about_default_privileges() {
        for kind in [
            Created::Table,
            Created::Sequence,
            Created::Function,
            Created::Type,
        ] {
            let said = by_default("app", kind, "SELECT, INSERT");
            let said = instruction_of(&said);
            assert!(
                said.contains("ALTER DEFAULT PRIVILEGES IN SCHEMA \"app\""),
                "{said}"
            );
            assert!(said.contains("GRANT SELECT ON"), "{said}");
            assert!(
                !said.contains("INSERT"),
                "the first of the list only: {said}"
            );
        }
    }

    /// F3: the first privilege of the structured list, for every lock mode.
    #[test]
    fn a_lock_right_with_several_alternatives_is_repaired_by_its_first() {
        let first = |mode: Mode| {
            let said = remedy(&Right::Privilege(mode.right()), &table("t"), None);
            statement(&said).unwrap()
        };
        assert_eq!(
            first(Mode::AccessShare),
            "GRANT SELECT ON TABLE \"app\".\"t\" TO \"<account>\";"
        );
        for mode in [
            Mode::RowExclusive,
            Mode::ShareUpdateExclusive,
            Mode::Share,
            Mode::ShareRowExclusive,
            Mode::AccessExclusive,
        ] {
            let said = first(mode);
            let word = said.split(' ').nth(1).unwrap();
            assert!(
                mode.right().split(", ").next() == Some(word),
                "{mode:?}: {said}"
            );
            assert!(
                !said.contains(" or ") && !said.contains(','),
                "{mode:?}: {said}"
            );
        }
    }

    /// F4: only the kinds `ALTER ... OWNER TO` exists for are written so.
    #[test]
    fn ownership_is_a_statement_only_where_the_engine_has_one() {
        let owner = |on: &On| remedy(&Right::Ownership, on, None);
        assert_eq!(
            statement(&owner(&table("t"))).as_deref(),
            Some("ALTER TABLE \"app\".\"t\" OWNER TO \"<account>\";")
        );
        assert_eq!(
            statement(&owner(&On::Schema("app".into()))).as_deref(),
            Some("ALTER SCHEMA \"app\" OWNER TO \"<account>\";")
        );
        // Negative: PostgreSQL has no `ALTER EXTENSION ... OWNER TO`.
        let extension = owner(&On::Extension("hstore".into()));
        assert!(
            !instruction_of(&extension).contains("ALTER"),
            "{extension:?}"
        );
        for on in [
            On::Type(ObjectName::new("app", "e")),
            On::Routine("app.f(integer)".parse().unwrap()),
        ] {
            assert!(statement(&owner(&on)).is_none(), "{on:?}");
        }
    }

    /// F5: an install, as `catalog_answers` has resolved it.
    #[test]
    fn a_resolved_install_is_an_instruction_by_whether_the_version_is_trusted() {
        let install = Right::Install("1.3".into());
        let on = On::Extension("pgcrypto".into());
        let trusted = remedy(&install, &on, Some(true));
        assert!(
            instruction_of(&trusted).contains("CREATE on the database"),
            "{trusted:?}"
        );
        let untrusted = remedy(&install, &on, Some(false));
        assert!(
            instruction_of(&untrusted).contains("superuser"),
            "{untrusted:?}"
        );
        // Negative: never the placeholder database of the guess it replaces.
        assert!(!instruction_of(&trusted).contains("<database>"));
    }

    /// A grant option on a table's serial sequences is asked of the
    /// sequences, so it is repaired on them: never as a grant on the table,
    /// and never as a statement, since no test runs a sequence form.
    #[test]
    fn a_missing_grant_option_on_serial_sequences_is_repaired_on_the_sequences() {
        let option = Right::GrantOption(Permission::SerialSequences);
        let on = On::Grant(GrantTarget::Object(ObjectName::new("app", "we\nird")));
        let said = remedy(&option, &on, None);
        let said = instruction_of(&said);
        assert!(
            said.contains("each sequence owned by a column of"),
            "{said}"
        );
        assert!(said.contains("partition root"), "{said}");
        assert!(said.contains("USAGE WITH GRANT OPTION"), "{said}");
        // The name is shown escaped, on one line.
        assert!(said.contains("we\\nird") && !said.contains('\n'), "{said}");
        // Negative: a table's own grant option is still a statement on it,
        // and a schema's is not read as the sequences'.
        let own = Right::GrantOption(Permission::Select);
        assert!(statement(&remedy(&own, &on, None)).is_some());
        let schema = On::Grant(GrantTarget::Schema("app".into()));
        assert!(statement(&remedy(&option, &schema, None)).is_none());
    }

    /// Every right over every kind of securable is a statement of a form a
    /// live test runs (`remedies3443`), or an instruction: never another.
    #[test]
    fn no_right_over_any_securable_is_written_in_a_form_nothing_runs() {
        let o = || ObjectName::new("app", "t");
        let write = pbps_dialect::RowWrite {
            table: o(),
            operation: pbps_dialect::RowOperation::Delete,
        };
        let column = o().column("id");
        let securables = [
            On::Schema("app".into()),
            On::Relation(o()),
            On::Referrers(o(), Default::default()),
            On::Reached(write.clone()),
            On::Numbered(write),
            On::Columns(o(), ["a".into(), "b".into()].into()),
            On::AnyColumn(o()),
            On::Type(o()),
            On::Routine("app.f(integer)".parse().unwrap()),
            On::Extension("hstore".into()),
            On::Search(pbps_model::SearchKind::Config, o()),
            On::Grant(GrantTarget::Object(o())),
            On::Grant(GrantTarget::Routine("app.f(integer)".parse().unwrap())),
            On::Grant(GrantTarget::Schema("app".into())),
            On::Grant(GrantTarget::Sequence(column.clone())),
            On::Replaced(column),
        ];
        let mut rights = vec![
            Right::Ownership,
            Right::Drop,
            Right::GiveToOwner,
            Right::Revoke("r".into(), Permission::Select),
            Right::Install("1.0".into()),
        ];
        for word in [
            "SELECT",
            "UPDATE",
            "USAGE",
            "CREATE",
            "EXECUTE",
            "MAINTAIN",
            "SELECT, UPDATE",
        ] {
            rights.push(Right::Privilege(word));
        }
        for p in [
            Permission::Select,
            Permission::Usage,
            Permission::Execute,
            Permission::Maintain,
            Permission::SerialSequences,
        ] {
            rights.push(Right::GrantOption(p));
        }
        let forms = ["GRANT ", "ALTER TABLE ", "ALTER SCHEMA "];
        let mut statements = 0;
        for right in &rights {
            for on in &securables {
                let said = remedy(right, on, None);
                match &said {
                    Remedy::Instruction(text) => assert!(!text.is_empty(), "{right:?} {on:?}"),
                    Remedy::Statement { before, after } => {
                        statements += 1;
                        assert!(
                            forms.iter().any(|f| before.starts_with(f)),
                            "{right:?} {on:?}: {before}"
                        );
                        assert!(before.ends_with(" TO "), "{before}");
                        assert!(after == ";" || after == " WITH GRANT OPTION;", "{after}");
                        // The words of the statement are ones the kind takes.
                        let ok = TABLE
                            .iter()
                            .chain(&COLUMN)
                            .chain(&SCHEMA)
                            .any(|w| before.contains(w))
                            || before.starts_with("ALTER ");
                        assert!(ok, "{right:?} {on:?}: {before}");
                    }
                }
            }
        }
        assert!(statements > 0);
    }
}
