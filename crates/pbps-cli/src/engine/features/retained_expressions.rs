//! Expressions a deployment keeps across an enum label rename (DEC-2798.29).
//!
//! PostgreSQL stores a `CHECK` and a column default as bound parse trees, so a
//! label rename changes how they read back while the bound objects stay. A plan
//! may then retain such an expression instead of rebuilding or altering it.
//! Connected planning asks the resolver's scratch which approved spellings are
//! the same expression. Apply locks the retained expressions before the
//! statements, verifies them afterwards, and lets the movement check accept
//! only the verified spellings. What is held and verified lives here for one
//! apply attempt.
//!
//! [`Postgres`] answers all of it. [`Mssql`] and [`Sqlite`] retain nothing:
//! each refuses, in its own words, to hold a plan that carries a retained
//! expression, and answers the rest neutrally. No two engines give the same
//! whole answer, so the module has no `Absent`.

use pbps_cli::resolver::server::PlanningDialect;
use pbps_db::Conn;
use pbps_dialect::RetainedComparison;
use pbps_model::{ChangeSet, Hints, Schema};

use super::Features;
use crate::engine::apply_session::sqlite::refuse_if;

/// What one apply attempt carries between this feature's positions for engine
/// `E`.
pub(crate) type Evidence<E> = <<E as Features>::RetainedExpressions as Feature<E>>::Evidence;

/// Whether engine `E` retains expressions. An engine that only refuses a plan
/// that carries one does not.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) const fn is_present<E: Features>() -> bool {
    <E::RetainedExpressions as Feature<E>>::PRESENT
}

/// Comparing, holding and verifying the expressions a plan retains.
#[allow(async_fn_in_trait)]
pub(crate) trait Feature<E: crate::emission::Engine + PlanningDialect> {
    const PRESENT: bool;

    /// What one attempt keeps from holding the expressions to judging what
    /// moved; zero-sized on an engine that retains none.
    type Evidence: Default;

    /// What the movement check may rewrite, once the held expressions were
    /// verified. `None` leaves every expression pinned byte for byte.
    fn retained_comparison<'s>(
        dialect: &E,
        state: &'s Self::Evidence,
    ) -> Option<&'s dyn RetainedComparison>;

    /// Holds the expressions `changes` retains. `authored`, where given, must
    /// still declare each approved `before` spelling. Required: an engine that
    /// was never asked must not read as one that holds what the plan retains.
    async fn hold_retained(
        dialect: &E,
        state: &mut Self::Evidence,
        conn: &mut Conn,
        changes: &ChangeSet,
        authored: Option<&Schema>,
    ) -> anyhow::Result<()>;

    /// Judges what [`Self::hold_retained`] held against the expressions
    /// `after` records; what passes is what [`Self::retained_comparison`]
    /// accepts.
    async fn verify_retained(
        dialect: &E,
        state: &mut Self::Evidence,
        conn: &mut Conn,
        after: &Schema,
    ) -> anyhow::Result<()>;

    /// Asks the resolver's scratch to compare the expressions a plan retains
    /// by parse tree, and records the answers in `hints`.
    ///
    /// Neutral for an engine that compares them as text.
    #[allow(clippy::too_many_arguments)]
    async fn retained_expression_hints(
        dialect: &E,
        scratch: Option<&mut crate::resolution::Entry<'_>>,
        conn: &mut Conn,
        target: &crate::db::Target,
        before: pbps_diff::Side<'_>,
        after: pbps_diff::Side<'_>,
        read_back: &Schema,
        hints: &mut Hints,
    ) -> anyhow::Result<()>;
}

/// Dispatches [`Feature::retained_comparison`] from a concrete `dialect` value.
pub(crate) fn retained_comparison<'s, E: Features>(
    dialect: &E,
    state: &'s Evidence<E>,
) -> Option<&'s dyn RetainedComparison> {
    E::RetainedExpressions::retained_comparison(dialect, state)
}

/// Dispatches [`Feature::hold_retained`] from a concrete `dialect` value.
pub(crate) async fn hold_retained<E: Features>(
    dialect: &E,
    state: &mut Evidence<E>,
    conn: &mut Conn,
    changes: &ChangeSet,
    authored: Option<&Schema>,
) -> anyhow::Result<()> {
    E::RetainedExpressions::hold_retained(dialect, state, conn, changes, authored).await
}

/// Dispatches [`Feature::verify_retained`] from a concrete `dialect` value.
pub(crate) async fn verify_retained<E: Features>(
    dialect: &E,
    state: &mut Evidence<E>,
    conn: &mut Conn,
    after: &Schema,
) -> anyhow::Result<()> {
    E::RetainedExpressions::verify_retained(dialect, state, conn, after).await
}

/// Dispatches [`Feature::retained_expression_hints`] from a concrete
/// `dialect` value.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn retained_expression_hints<E: Features>(
    dialect: &E,
    scratch: Option<&mut crate::resolution::Entry<'_>>,
    conn: &mut Conn,
    target: &crate::db::Target,
    before: pbps_diff::Side<'_>,
    after: pbps_diff::Side<'_>,
    read_back: &Schema,
    hints: &mut Hints,
) -> anyhow::Result<()> {
    E::RetainedExpressions::retained_expression_hints(
        dialect, scratch, conn, target, before, after, read_back, hints,
    )
    .await
}

/// PostgreSQL compares retained expressions by parse tree, then locks and
/// verifies them around the statements.
pub(crate) struct Postgres;

/// The retained expressions one attempt holds, and those it then verified.
#[derive(Default)]
pub(crate) struct PostgresEvidence {
    retained: Option<pbps_pg::retained::Held>,
    verified: Option<pbps_pg::retained::Verified>,
}

impl Feature<pbps_pg::Postgres> for Postgres {
    const PRESENT: bool = true;
    type Evidence = PostgresEvidence;

    fn retained_comparison<'s>(
        _dialect: &pbps_pg::Postgres,
        state: &'s Self::Evidence,
    ) -> Option<&'s dyn pbps_dialect::RetainedComparison> {
        state
            .verified
            .as_ref()
            .map(|verified| verified as &dyn pbps_dialect::RetainedComparison)
    }

    /// Retention is a connected engine guard, never a second plan emitter.
    async fn hold_retained(
        _dialect: &pbps_pg::Postgres,
        state: &mut Self::Evidence,
        conn: &mut Conn,
        changes: &ChangeSet,
        authored: Option<&Schema>,
    ) -> anyhow::Result<()> {
        state.retained = if pbps_model::retained::expressions(changes).next().is_none() {
            None
        } else {
            anyhow::ensure!(
                conn.driver() == pbps_db::Driver::Postgres,
                "retained expressions require PostgreSQL"
            );
            Some(
                pbps_pg::retained::hold(conn, changes, authored)
                    .await
                    .map_err(anyhow::Error::msg)?,
            )
        };
        Ok(())
    }

    async fn verify_retained(
        _dialect: &pbps_pg::Postgres,
        state: &mut Self::Evidence,
        conn: &mut Conn,
        after: &Schema,
    ) -> anyhow::Result<()> {
        state.verified = match state.retained.as_ref() {
            Some(held) => Some(
                held.verify(conn, &pbps_pg::Postgres::new(), after)
                    .await
                    .map_err(anyhow::Error::msg)?,
            ),
            None => None,
        };
        Ok(())
    }

    /// Asks the resolver's scratch to compare the expressions a plan retains,
    /// which the engine accepts by parse tree, and records the answers in
    /// `hints`.
    ///
    /// Only PostgreSQL retains expressions this way. Without a scratch entry
    /// there is nobody to ask, and a database that cannot be asked either is
    /// left unanswered.
    async fn retained_expression_hints(
        _dialect: &pbps_pg::Postgres,
        scratch: Option<&mut crate::resolution::Entry<'_>>,
        conn: &mut Conn,
        target: &crate::db::Target,
        before: pbps_diff::Side<'_>,
        after: pbps_diff::Side<'_>,
        read_back: &Schema,
        hints: &mut pbps_model::Hints,
    ) -> anyhow::Result<()> {
        if let Some(entry) = scratch {
            let requests = pbps_diff::retained::candidates(before, after, hints);
            if !requests.is_empty() && pbps_pg::retained::available(conn, &requests).await {
                // Paired binding carries the resolver lifecycle. Keep its future
                // separate from the connected planner's other binding phases.
                hints.retained_expressions = Box::pin(crate::resolution::retained::compare(
                    entry, conn, target, before, after, read_back, hints, &requests,
                ))
                .await?;
            }
        }
        Ok(())
    }
}

/// SQL Server retains no expression and refuses a plan that carries one.
pub(crate) struct Mssql;

impl Feature<pbps_mssql::Mssql> for Mssql {
    const PRESENT: bool = false;
    type Evidence = ();

    /// Offers no comparison, so every expression stays pinned.
    fn retained_comparison<'s>(
        _dialect: &pbps_mssql::Mssql,
        _state: &'s Self::Evidence,
    ) -> Option<&'s dyn pbps_dialect::RetainedComparison> {
        None
    }

    /// Refuses a plan that retains an expression, and holds nothing otherwise.
    async fn hold_retained(
        _dialect: &pbps_mssql::Mssql,
        _state: &mut Self::Evidence,
        _conn: &mut Conn,
        changes: &ChangeSet,
        _authored: Option<&Schema>,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            pbps_model::retained::expressions(changes).next().is_none(),
            "retained expressions require PostgreSQL"
        );
        Ok(())
    }

    /// Has nothing held to verify.
    async fn verify_retained(
        _dialect: &pbps_mssql::Mssql,
        _state: &mut Self::Evidence,
        _conn: &mut Conn,
        _after: &Schema,
    ) -> anyhow::Result<()> {
        Ok(())
    }

    /// Records no hint: expressions are compared as text.
    async fn retained_expression_hints(
        _dialect: &pbps_mssql::Mssql,
        _scratch: Option<&mut crate::resolution::Entry<'_>>,
        _conn: &mut Conn,
        _target: &crate::db::Target,
        _before: pbps_diff::Side<'_>,
        _after: pbps_diff::Side<'_>,
        _read_back: &Schema,
        _hints: &mut pbps_model::Hints,
    ) -> anyhow::Result<()> {
        Ok(())
    }
}

/// SQLite retains no expression and refuses a plan that carries one.
pub(crate) struct Sqlite;

impl Feature<pbps_sqlite::dialect::Sqlite> for Sqlite {
    const PRESENT: bool = false;
    type Evidence = ();

    /// Does not exist on this engine: SQLite compares expressions as text and
    /// holds no parse-tree retained-expression comparator.
    fn retained_comparison<'s>(
        _dialect: &pbps_sqlite::dialect::Sqlite,
        _state: &'s Self::Evidence,
    ) -> Option<&'s dyn pbps_dialect::RetainedComparison> {
        None
    }

    /// Does not exist on this engine: retained parse-tree expressions are a
    /// PostgreSQL feature; refused if a plan carries any.
    async fn hold_retained(
        _dialect: &pbps_sqlite::dialect::Sqlite,
        _state: &mut Self::Evidence,
        _conn: &mut Conn,
        changes: &ChangeSet,
        _authored: Option<&Schema>,
    ) -> anyhow::Result<()> {
        refuse_if(
            pbps_model::retained::expressions(changes).next().is_some(),
            "retained expressions are not supported on SQLite",
        )
    }

    /// Does not exist on this engine: no retained expressions are held.
    async fn verify_retained(
        _dialect: &pbps_sqlite::dialect::Sqlite,
        _state: &mut Self::Evidence,
        _conn: &mut Conn,
        _after: &Schema,
    ) -> anyhow::Result<()> {
        Ok(())
    }

    /// Records no hint: expressions are compared as text.
    async fn retained_expression_hints(
        _dialect: &pbps_sqlite::dialect::Sqlite,
        _scratch: Option<&mut crate::resolution::Entry<'_>>,
        _conn: &mut Conn,
        _target: &crate::db::Target,
        _before: pbps_diff::Side<'_>,
        _after: pbps_diff::Side<'_>,
        _read_back: &Schema,
        _hints: &mut pbps_model::Hints,
    ) -> anyhow::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::plan_session::sqlite::test_support::{TempDb, now};
    use pbps_config::DialectName;
    use pbps_db::Driver;
    use pbps_model::{
        Change, ExpressionTarget, IdsFile, ManagedType, PlannedChange, RetainedExpression,
        TableName, TypeValueChange,
    };

    const fn present_of<E: Features>(_: &E) -> bool {
        is_present::<E>()
    }

    fn expression() -> RetainedExpression {
        RetainedExpression {
            target: ExpressionTarget::Check {
                uid: "t_a1b2c3".parse().expect("table identity"),
                table: TableName::new("public", "t"),
                name: "state_is_known".into(),
            },
            before: "state = 'old'::public.state".to_owned(),
            after: "state = 'new'::public.state".to_owned(),
            anchors: Vec::new(),
        }
    }

    /// An enum label rename carrying `retained`: the one change that holds any.
    fn renaming(retained: Vec<RetainedExpression>) -> ChangeSet {
        ChangeSet {
            changes: vec![PlannedChange::new(Change::TypeValue(
                TypeValueChange::RenameEnumValue {
                    uid: "y_a1b2c3".parse().expect("type identity"),
                    name: "public.state".parse().expect("type name"),
                    from: "old".to_owned(),
                    to: "new".to_owned(),
                    ordinal: 0,
                    retained,
                    definition: Box::new(ManagedType::Enum {
                        values: vec!["new".to_owned()],
                    }),
                },
            ))],
        }
    }

    /// Holds an empty plan and one that renames a label without retaining
    /// anything, verifies, and asks for the comparison: none may refuse.
    fn passes_a_plan_that_retains_nothing<E: Features>(dialect: &E, conn: &mut Conn) {
        let mut state = Evidence::<E>::default();
        for changes in [ChangeSet::default(), renaming(Vec::new())] {
            now(hold_retained(dialect, &mut state, conn, &changes, None))
                .expect("a plan that retains nothing is held");
            now(verify_retained(
                dialect,
                &mut state,
                conn,
                &Schema::default(),
            ))
            .expect("nothing held leaves nothing to refuse");
            assert!(retained_comparison(dialect, &state).is_none());
        }
    }

    /// The refusal of holding a plan that retains an expression, with or
    /// without a declaration to compare it with.
    fn hold_refusals<E: Features>(dialect: &E, conn: &mut Conn) -> [String; 2] {
        let changes = renaming(vec![expression()]);
        let declared = Schema::default();
        [None, Some(&declared)].map(|authored| {
            let mut state = Evidence::<E>::default();
            let refusal = now(hold_retained(dialect, &mut state, conn, &changes, authored))
                .expect_err("a retained expression cannot be held here")
                .to_string();
            assert!(retained_comparison(dialect, &state).is_none());
            refusal
        })
    }

    /// Asks for the hints of a rename with no resolver scratch, over hints that
    /// already carry an answer, and returns what the answers are afterwards.
    fn hints_without_a_scratch<E: Features>(dialect: &E) -> Vec<RetainedExpression> {
        let (_tmp, mut conn) = TempDb::create();
        let target = crate::db::target_from_connection("unused.db", Driver::Sqlite);
        let schema = Schema::default();
        let ids = IdsFile::default();
        let side = pbps_diff::Side {
            schema: &schema,
            ids: &ids,
        };
        let mut hints = Hints {
            retained_expressions: vec![expression()],
            ..Hints::default()
        };
        now(retained_expression_hints(
            dialect, None, &mut conn, &target, side, side, &schema, &mut hints,
        ))
        .expect("hints without a scratch are never refused");
        hints.retained_expressions
    }

    #[test]
    fn only_postgres_retains_expressions() {
        assert!(is_present::<pbps_pg::Postgres>());
        assert!(!is_present::<pbps_mssql::Mssql>());
        assert!(!is_present::<pbps_sqlite::dialect::Sqlite>());

        for &dialect in DialectName::ALL {
            let present =
                pbps_cli::with_plan_dialect!(crate::dialect_for(dialect), |d| { present_of(&d) });
            match dialect {
                DialectName::Postgres => assert!(present),
                DialectName::Mssql | DialectName::Sqlite => assert!(!present),
            }
        }
    }

    #[test]
    fn only_postgres_carries_retained_evidence_across_an_apply() {
        assert!(std::mem::size_of::<Evidence<pbps_pg::Postgres>>() > 0);
        assert_eq!(std::mem::size_of::<Evidence<pbps_mssql::Mssql>>(), 0);
        assert_eq!(
            std::mem::size_of::<Evidence<pbps_sqlite::dialect::Sqlite>>(),
            0
        );
    }

    #[test]
    fn postgres_holds_and_verifies_nothing_for_a_plan_that_retains_nothing() {
        let (_tmp, mut conn) = TempDb::create();
        passes_a_plan_that_retains_nothing(&pbps_pg::Postgres::new(), &mut conn);
    }

    #[test]
    fn postgres_refuses_to_hold_retained_expressions_over_another_engines_connection() {
        let (_tmp, mut conn) = TempDb::create();
        for refusal in hold_refusals(&pbps_pg::Postgres::new(), &mut conn) {
            assert_eq!(refusal, "retained expressions require PostgreSQL");
        }
    }

    #[test]
    fn postgres_records_no_retention_answer_without_a_resolver_scratch() {
        // Nobody was asked, so the answers are left as they were.
        assert_eq!(
            hints_without_a_scratch(&pbps_pg::Postgres::new()),
            vec![expression()]
        );
    }

    #[test]
    fn sql_server_passes_a_plan_that_retains_nothing_and_records_no_hint() {
        let (_tmp, mut conn) = TempDb::create();
        passes_a_plan_that_retains_nothing(&pbps_mssql::Mssql, &mut conn);
        assert_eq!(
            hints_without_a_scratch(&pbps_mssql::Mssql),
            vec![expression()]
        );
    }

    #[test]
    fn sql_server_refuses_to_hold_a_retained_expression() {
        let (_tmp, mut conn) = TempDb::create();
        for refusal in hold_refusals(&pbps_mssql::Mssql, &mut conn) {
            assert_eq!(refusal, "retained expressions require PostgreSQL");
        }
    }

    #[test]
    fn sqlite_passes_a_plan_that_retains_nothing_and_records_no_hint() {
        let (_tmp, mut conn) = TempDb::create();
        let sqlite = pbps_sqlite::dialect::Sqlite::default();
        passes_a_plan_that_retains_nothing(&sqlite, &mut conn);
        assert_eq!(hints_without_a_scratch(&sqlite), vec![expression()]);
    }

    #[test]
    fn sqlite_refuses_to_hold_a_retained_expression_in_its_own_words() {
        let (_tmp, mut conn) = TempDb::create();
        let sqlite = pbps_sqlite::dialect::Sqlite::default();
        for refusal in hold_refusals(&sqlite, &mut conn) {
            assert_eq!(refusal, "retained expressions are not supported on SQLite");
        }
    }
}
