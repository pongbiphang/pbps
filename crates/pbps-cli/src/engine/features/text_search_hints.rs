//! What stands on the text search objects a plan would alter in place
//! (DEC-2798.46).
//!
//! A configuration's mappings and a dictionary's options change in place only
//! where nothing stored keeps the old behaviour, and only the target's catalog
//! can list what does (DEC-2728.3, DEC-2728.4). The planning session's
//! type-rebuild hints position asks it, between the extension reads; that
//! position stays where it is.
//!
//! [`Postgres`] reads the dependents. [`Absent`] adds none, which never reads as
//! "nothing stands on it": the differ refuses an in-place alteration whose
//! object has no entry, or whose target was not read. SQL Server and SQLite
//! select it, and their positions do not ask.

use pbps_cli::resolver::server::PlanningDialect;
use pbps_db::{Conn, DbError};
use pbps_model::{Hints, Schema};

use super::Features;

/// Whether engine `E` reads what stands on a text search object.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) const fn is_present<E: Features>() -> bool {
    <E::TextSearchHints as Feature<E>>::PRESENT
}

/// Reading what a text search alteration would leave behind.
#[allow(async_fn_in_trait)]
pub(crate) trait Feature<E: crate::emission::Engine + PlanningDialect> {
    const PRESENT: bool;

    /// Records in `hints.search_dependents` what stands on each text search
    /// object the plan would alter in place: those `base` and `declared` both
    /// hold and hold differently.
    async fn read_search_hints(
        dialect: &E,
        conn: &mut Conn,
        base: &Schema,
        declared: &Schema,
        hints: &mut Hints,
    ) -> Result<(), DbError>;
}

/// Dispatches [`Feature::read_search_hints`] from a concrete `dialect` value.
pub(crate) async fn read_search_hints<E: Features>(
    dialect: &E,
    conn: &mut Conn,
    base: &Schema,
    declared: &Schema,
    hints: &mut Hints,
) -> Result<(), DbError> {
    E::TextSearchHints::read_search_hints(dialect, conn, base, declared, hints).await
}

/// Zero-size marker for engines that read nothing of text search objects.
pub(crate) struct Absent;

impl<E: crate::emission::Engine + PlanningDialect> Feature<E> for Absent {
    const PRESENT: bool = false;

    /// Adds nothing, without reading or checking the connection.
    async fn read_search_hints(
        _dialect: &E,
        _conn: &mut Conn,
        _base: &Schema,
        _declared: &Schema,
        _hints: &mut Hints,
    ) -> Result<(), DbError> {
        Ok(())
    }
}

/// PostgreSQL lists the dependents from its catalog.
pub(crate) struct Postgres;

impl Feature<pbps_pg::Postgres> for Postgres {
    const PRESENT: bool = true;

    /// Reads what stands on each altered object; `hints` is written only when
    /// the read succeeds.
    async fn read_search_hints(
        _dialect: &pbps_pg::Postgres,
        conn: &mut Conn,
        base: &Schema,
        declared: &Schema,
        hints: &mut Hints,
    ) -> Result<(), DbError> {
        // The text search objects the plan would alter in place, and what stands on each.
        let altered = declared
            .search
            .iter()
            .filter(|(name, now)| base.search.get(*name).is_some_and(|was| was != *now))
            .map(|(name, _)| name.clone())
            .collect();
        hints.search_dependents =
            pbps_pg::search::stale_dependents(conn, &base.search, &altered).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::PlanSession as _;
    use crate::engine::plan_session::sqlite::test_support::{locked_file, now};
    use pbps_config::DialectName;
    use pbps_model::{
        Extension, IdsFile, SearchCensus, SearchKind, SearchName, SearchObject, SearchRef,
        Tombstone, Uid, UidKind,
    };
    use pbps_sqlite::dialect::Sqlite as Lite;
    use std::collections::BTreeMap;

    /// What a connection that is not PostgreSQL's says to a catalog read.
    const FOREIGN_QUERY: &str = "returning rows is not available on a SQLite connection";

    const fn present_of<E: Features>(_: &E) -> bool {
        is_present::<E>()
    }

    /// [`Feature::PRESENT`] of an answer no shipped engine need select.
    fn presence<F: Feature<Lite>>() -> bool {
        F::PRESENT
    }

    fn object(name: &str) -> SearchRef {
        SearchRef::new(
            SearchKind::Dictionary,
            SearchName::new("app", name).expect("name"),
        )
    }

    /// A schema holding one dictionary, `app.<name>`, with that stop word file.
    fn declaring(name: &str, stopwords: &str) -> Schema {
        let mut schema = Schema::default();
        schema.search.insert(
            object(name),
            SearchObject::Dictionary {
                template: "pg_catalog.simple".parse().expect("template"),
                options: BTreeMap::from([("stopwords".to_owned(), stopwords.to_owned())]),
            },
        );
        schema
    }

    /// Hints that already hold an entry, so that a write of the search facts is
    /// seen even where it finds nothing.
    fn earlier() -> Hints {
        Hints {
            search_dependents: BTreeMap::from([(object("earlier"), SearchCensus::default())]),
            ..Hints::default()
        }
    }

    fn untouched(hints: &Hints) -> bool {
        hints.search_dependents == earlier().search_dependents
    }

    /// `dialect`'s answer on a SQLite file that another connection holds under
    /// an exclusive lock, so that any read of it fails, with the hints after.
    fn on_a_locked_file<E: Features>(
        dialect: &E,
        base: &Schema,
        declared: &Schema,
    ) -> (Result<(), DbError>, Hints) {
        let (_tmp, _locker, mut conn) = locked_file();
        let mut hints = earlier();
        let answer = now(read_search_hints(
            dialect, &mut conn, base, declared, &mut hints,
        ));
        (answer, hints)
    }

    /// PostgreSQL's whole hint position over the same locked file.
    fn position(
        base: &Schema,
        declared: &Schema,
        recorded: &IdsFile,
        resolved: &IdsFile,
    ) -> (anyhow::Result<()>, Hints) {
        let (_tmp, _locker, mut conn) = locked_file();
        let mut hints = earlier();
        let answer = now(pbps_pg::Postgres::new()
            .type_rebuild_hints(&mut conn, base, declared, recorded, resolved, &mut hints));
        (answer, hints)
    }

    #[test]
    fn only_postgres_reads_what_stands_on_a_search_object() {
        assert!(is_present::<pbps_pg::Postgres>());
        assert!(!is_present::<pbps_mssql::Mssql>());
        assert!(!is_present::<Lite>());
        assert!(!presence::<Absent>());

        for &dialect in DialectName::ALL {
            let present =
                pbps_cli::with_plan_dialect!(crate::dialect_for(dialect), |d| { present_of(&d) });
            assert_eq!(present, dialect == DialectName::Postgres, "{dialect:?}");
        }
    }

    #[test]
    fn postgres_reads_only_for_an_object_the_plan_alters() {
        let engine = pbps_pg::Postgres::new();
        let was = declaring("words", "english");
        // Unchanged, created and dropped objects alter nothing in place: the
        // facts are written empty without a read.
        for (base, declared) in [
            (&was, &was),
            (&Schema::default(), &was),
            (&was, &Schema::default()),
        ] {
            let (answer, hints) = on_a_locked_file(&engine, base, declared);
            answer.expect("nothing is read");
            assert!(hints.search_dependents.is_empty());
        }
        // Negative: an altered one is read, and an unreadable answer writes
        // nothing.
        let (answer, hints) = on_a_locked_file(&engine, &was, &declaring("words", "russian"));
        let error = answer.expect_err("the dependents are read").to_string();
        assert!(error.contains(FOREIGN_QUERY), "{error}");
        assert!(untouched(&hints));
    }

    #[test]
    fn the_other_engines_add_no_search_facts_without_reading() {
        let was = declaring("words", "english");
        let now_ = declaring("words", "russian");
        let (answer, hints) = on_a_locked_file(&pbps_mssql::Mssql, &was, &now_);
        answer.expect("nothing is read");
        assert!(untouched(&hints));
        let (answer, hints) = on_a_locked_file(&Lite::default(), &was, &now_);
        answer.expect("nothing is read");
        assert!(untouched(&hints));
        // Negative: an answer that reads cannot pass on this connection.
        on_a_locked_file(&pbps_pg::Postgres::new(), &was, &now_)
            .0
            .expect_err("PostgreSQL reads");
    }

    #[test]
    fn the_postgres_hint_position_reads_search_facts_between_the_extension_reads() {
        let ids = IdsFile::default();
        let was = declaring("words", "english");
        let (answer, hints) = position(&was, &declaring("words", "russian"), &ids, &ids);
        answer.expect_err("the position reads the altered object's dependents");
        assert!(untouched(&hints));
        // Negative: with nothing altered and no package, nothing is read.
        let (answer, hints) = position(&was, &was, &ids, &ids);
        answer.expect("nothing is read");
        assert!(hints.search_dependents.is_empty());

        let uid = Uid::derived(UidKind::Extension, "citext", 0);
        let mut holding = Schema::default();
        holding.extensions.insert(
            "citext".into(),
            Extension {
                schema: "public".into(),
                version: "1.6".into(),
            },
        );
        let held = IdsFile {
            extensions: BTreeMap::from([(uid.clone(), "citext".into())]),
            ..IdsFile::default()
        };
        // A package the plan creates is read first: the search facts are not
        // reached.
        let (answer, hints) = position(&Schema::default(), &holding, &ids, &held);
        answer.expect_err("the package to create is read");
        assert!(untouched(&hints));
        // A package it drops is read after them: they are written by then.
        let retired = IdsFile {
            tombstones: BTreeMap::from([(
                uid,
                Tombstone {
                    was: "citext".into(),
                    dropped_at: "2026-01-01".into(),
                    reason: "test".into(),
                    operator: "test".into(),
                    require: None,
                },
            )]),
            ..IdsFile::default()
        };
        let (answer, hints) = position(&holding, &Schema::default(), &held, &retired);
        answer.expect_err("the package to drop is read");
        assert!(hints.search_dependents.is_empty());
    }
}
