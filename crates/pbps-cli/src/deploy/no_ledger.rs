//! A database with no ledger that holds declared objects (#3096, DEC-3096.3).
//!
//! Nothing outside the database remembers that pbps managed it, so from the
//! database alone pbps cannot tell "never managed" from "its ledger was
//! removed" (an ORM's push or migrate drops the tables it does not know). Every
//! command that meets one says both, and the two ways on, rather than calling
//! it new: the first way on it would otherwise suggest, `baseline`, starts the
//! history again without a word about what was lost.

use super::*;

/// How many names the description lists before it counts the rest.
const SHOWN: usize = 5;

/// What a database with no ledger holds of the declarations.
pub(crate) enum NoLedger {
    /// Nothing bootstrap would refuse to build over: a new database, which
    /// keeps the wording it has always had.
    Empty,
    /// The names bootstrap's refusal would list.
    Holds(Vec<String>),
    /// The question could not be asked, and why. Never read as empty: that
    /// would call a database whose ledger was removed new, which is the one
    /// answer this exists to stop giving.
    Unknown(String),
}

impl NoLedger {
    /// Asks it for a command that has not loaded the declarations: `status`
    /// and `verify` read none while the ledger answers, and only an
    /// environment without one pays for them.
    pub(crate) async fn ask(project: &Project, target: &Target, conn: &mut Conn) -> Self {
        let read = async {
            let dialect = crate::dialect(project)?;
            let loaded = crate::load(project, dialect.as_ref())?;
            let ids = crate::read_ids(project)?;
            held_objects(conn, &loaded, &ids, dialect.as_ref(), target).await
        };
        Self::from_read(read.await)
    }

    pub(crate) fn from_read(read: anyhow::Result<Vec<String>>) -> Self {
        match read {
            Ok(names) if names.is_empty() => Self::Empty,
            Ok(names) => Self::Holds(names),
            Err(error) => Self::Unknown(format!("{error:#}")),
        }
    }

    /// What to say instead of "never recorded a state here": `None` for an
    /// empty database. `label`, when given, is the subject of the sentence;
    /// without it the sentence starts at the verb, for a line that already
    /// names the environment.
    pub(crate) fn described(&self, label: Option<&str>) -> Option<String> {
        let subject = label.map_or_else(String::new, |label| {
            format!("`{}` ", pbps_model::escape::Escaped(label))
        });
        match self {
            Self::Empty => None,
            Self::Holds(names) => {
                let mut listed = names.iter().take(SHOWN).cloned().collect::<Vec<_>>();
                if names.len() > SHOWN {
                    listed.push(format!("and {} more", names.len() - SHOWN));
                }
                Some(format!(
                    "{subject}has no pbps ledger, but holds {} of the declared object(s): {}.\n\
                     Either pbps never managed it, or its ledger was removed (an ORM's push or \
                     migrate drops the tables it does not know).\n\
                     To keep its history, restore the database from a backup. Otherwise `pbps \
                     baseline --reason ...` adopts it as it stands, and its history starts again \
                     at entry #1.",
                    names.len(),
                    listed.join(", "),
                ))
            }
            Self::Unknown(why) => Some(format!(
                "{subject}has no pbps ledger, and whether it holds any of the declared objects \
                 could not be read: {why}"
            )),
        }
    }
}

/// The names bootstrap's refusal lists for this database, read the way it
/// reads them (`refuse_occupied_bootstrap`), so a database it would refuse is
/// never called new; then the declared objects the identity file does not name
/// yet, which that read cannot see.
pub(crate) async fn held_objects(
    conn: &mut Conn,
    loaded: &pbps_load::Loaded,
    ids: &IdsFile,
    dialect: &dyn Dialect,
    target: &Target,
) -> anyhow::Result<Vec<String>> {
    // Only the names are wanted. The catalog's warnings, and the project's
    // `unmanaged:` verdict, belong to the commands that record or compare what
    // they read, and none of these does: under `unmanaged: error` the read
    // would refuse, and the answer would be "could not be read" for a question
    // about declared objects (as `verify` reads under `Ignore` and applies the
    // policy afterwards).
    let unread = CatalogFindings::default();
    let existing = managed_state_full(
        conn,
        ids,
        &managed_modules(None, Some(&loaded.schema)),
        &pbps_diff::external_parents(&loaded.schema),
        target.catalog_policy(pbps_config::Unmanaged::Ignore),
        &BTreeMap::new(),
        crate::engine::Read::Snapshot,
        CatalogWarnings::Findings(&unread),
        &Default::default(),
    )
    .await?;
    // Read before the managed schema is moved out of the read below.
    let unmapped = unmapped_held(&loaded.schema, ids, &existing, dialect);
    let mut names = occupied_names(
        &existing
            .scoped
            .schema
            .with_name_only_restricted_to(&loaded.schema),
        &existing.limitations,
        dialect,
    );
    names.extend(unmapped);
    Ok(names)
}

/// Declared objects the identity file does not name yet (a new declaration,
/// or a project with no identity file) that the database holds under the
/// declared name.
///
/// The managed read scopes by identity, so it cannot see them, and without
/// this a database holding only such objects read as empty: absent from the
/// identity file is not absent from the database.
///
/// Both what the read holds outside the managed set and what it says it left
/// out or could not express count: a table the catalog refuses to read is
/// still a table. Each kind is "managed" by the test `managed_limitations`
/// uses, so nothing it already lists is counted twice.
fn unmapped_held(
    declared: &pbps_model::Schema,
    ids: &IdsFile,
    read: &Managed,
    dialect: &dyn Dialect,
) -> Vec<String> {
    use pbps_db::catalog::LimitationTarget;
    // No `..`: a new kind must say here whether it can be held unmapped (#2878). The kinds
    // that can are read below, through `declared`.
    let pbps_model::Schema {
        tables: _,
        types: _,
        search: _,
        roles: _,
        // Not asked here today.
        sequences: _,
        // Not an object bootstrap creates: on a dialect with packages a declared one must
        // already be installed, and a database holding only it is the intended start of a
        // bootstrap, so reading it as new is right (DEC-2447.2). `occupied_names` leaves it
        // out for the same reason.
        extensions: _,
        // Modules carry no identity (ADR-0009 §1).
        modules: _,
        // A type's comment is no object of its own.
        type_descriptions: _,
    } = declared;
    let scoped = &read.scoped;
    let omitted = || {
        read.omitted
            .iter()
            .chain(read.unreadable.iter().map(|(target, _)| target))
    };
    let tables = scoped
        .unmanaged
        .iter()
        .chain(omitted().filter_map(|target| {
            if let LimitationTarget::Relation(name) = target {
                Some(name)
            } else {
                None
            }
        }))
        .filter(|name| {
            declared.tables.contains_key(*name) && !ids.tables.values().any(|t| t == *name)
        })
        .map(|name| name.shown().to_string());
    let types = declared
        .types
        .keys()
        .filter(|ty| {
            !ids.types.values().any(|t| t == *ty)
                && (scoped.unmanaged_types.contains(*ty)
                    || omitted().any(|target| {
                        matches!(target, LimitationTarget::Type(name)
                            if name.schema == ty.schema() && name.name == ty.name())
                    }))
        })
        .map(|ty| format!("type {}", ty.shown()));
    let search = declared
        .search
        .keys()
        .filter(|name| {
            !ids.search.values().any(|s| s == *name)
                && omitted()
                    .any(|target| matches!(target, LimitationTarget::Search(s) if s == *name))
        })
        .map(|name| name.shown().to_string());
    // A PostgreSQL role belongs to the cluster, so finding one says nothing
    // about this database; a SQL Server role is the database's own.
    let roles = scoped
        .unmanaged_roles
        .iter()
        .filter(|name| dialect.manages_roles() && declared.roles.contains_key(*name))
        .map(|name| format!("role {}", name.shown()));
    // One name each, however many of the read's lists it appears in.
    tables
        .chain(types)
        .chain(search)
        .chain(roles)
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(n: usize) -> Vec<String> {
        (1..=n).map(|i| format!("main.t{i}")).collect()
    }

    #[test]
    fn a_database_holding_declared_objects_is_named_both_ways_with_both_ways_on() {
        let text = NoLedger::Holds(vec!["main.items".to_owned()])
            .described(Some("local"))
            .unwrap();
        for phrase in [
            "`local` has no pbps ledger, but holds 1 of the declared object(s): main.items.",
            "Either pbps never managed it, or its ledger was removed",
            "an ORM's push or migrate drops the tables it does not know",
            "restore the database from a backup",
            "`pbps baseline --reason ...` adopts it as it stands",
            "starts again at entry #1",
        ] {
            assert!(text.contains(phrase), "missing {phrase:?} in {text}");
        }
        // The way on for a new database would be refused here.
        assert!(!text.contains("bootstrap"), "{text}");
    }

    #[test]
    fn five_names_are_listed_and_the_rest_counted() {
        let text = NoLedger::Holds(names(7)).described(None).unwrap();
        assert!(
            text.starts_with("has no pbps ledger, but holds 7 of the declared object(s): "),
            "{text}"
        );
        assert!(
            text.contains("main.t1, main.t2, main.t3, main.t4, main.t5, and 2 more."),
            "{text}"
        );
        assert!(!text.contains("main.t6"), "{text}");
        // Negative: exactly five are all listed, with nothing counted.
        let five = NoLedger::Holds(names(5)).described(None).unwrap();
        assert!(five.contains("main.t5."), "{five}");
        assert!(!five.contains("more"), "{five}");
    }

    #[test]
    fn an_empty_database_keeps_the_wording_of_a_new_one() {
        assert_eq!(NoLedger::Empty.described(Some("local")), None);
        assert!(matches!(
            NoLedger::from_read(Ok(Vec::new())),
            NoLedger::Empty
        ));
    }

    #[test]
    fn a_question_that_could_not_be_asked_is_not_an_empty_database() {
        let asked = NoLedger::from_read(Err(anyhow::anyhow!("the declarations do not load")));
        let text = asked.described(Some("local")).unwrap();
        assert!(
            text.contains("`local` has no pbps ledger, and whether it holds any of the declared objects could not be read: the declarations do not load"),
            "{text}"
        );
        assert!(!text.contains("never recorded"), "{text}");
    }

    #[test]
    fn the_label_is_escaped_where_it_is_quoted() {
        let text = NoLedger::Holds(vec!["main.items".to_owned()])
            .described(Some("prod\u{1b}[31m\u{202e}"))
            .unwrap();
        assert!(!text.contains('\u{1b}'), "{text:?}");
        assert!(!text.contains('\u{202e}'), "{text:?}");
    }
}
