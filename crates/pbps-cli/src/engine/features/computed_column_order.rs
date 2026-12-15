//! Ordering a connected plan around computed columns (DEC-2798.39).
//!
//! A computed column is SQL Server's in this model. The engine is asked two
//! things about one: who judges a computed column that stands throughout the
//! plan, which planning asks before the first diff; and what order the catalog
//! requires around computed columns, with the refusals that go with it, which
//! the catalog-order position asks ahead of the passes that read names. The
//! positions that ask stay where they are.
//!
//! The two answers are one pair: a [`pbps_diff::Screen::Catalog`] screen leaves
//! the standing computed columns to the catalog's edges, so only an engine that
//! orders by them may give it.
//!
//! [`Mssql`] leaves them to the edges and orders by them. PostgreSQL and SQLite
//! hold no computed column and name [`Absent`]: the differ screens by text, and
//! their catalog-order positions ask for no order. `Absent`'s order is the
//! provided default position's refusal.

use pbps_cli::resolver::server::PlanningDialect;
use pbps_db::Conn;
use pbps_diff::order::PlanningPlan;
use pbps_model::{ChangeSet, IdsFile, Schema, TableName};

use super::Features;

/// One end of a drop precedence: a change by its origin and what it is, which
/// find it again after later passes have moved it.
pub(in crate::engine) type ComputedEndpoint = (pbps_model::operation::Origin, pbps_model::Change);

/// Whether engine `E` orders computed columns from the catalog.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) const fn is_present<E: Features>() -> bool {
    <E::ComputedColumnOrder as Feature<E>>::PRESENT
}

/// Judging and ordering what a connected plan does around computed columns.
#[allow(async_fn_in_trait)]
pub(crate) trait Feature<E: crate::emission::Engine + PlanningDialect> {
    const PRESENT: bool;

    /// How the differ judges a computed column that stands throughout the plan
    /// (#1460). Asked of every plan, so every engine answers.
    fn computed_column_screen(dialect: &E) -> pbps_diff::Screen;

    /// Orders the plan's changes around computed columns and refuses what the
    /// engine will not do to one. Returns which drop waits for which, for the
    /// passes after it to keep: empty where nothing was ordered.
    async fn order_computed_columns<S: Clone>(
        dialect: &E,
        conn: &mut Conn,
        changes: &mut PlanningPlan<S>,
        ids: &IdsFile,
        declared: &Schema,
    ) -> anyhow::Result<Vec<(ComputedEndpoint, ComputedEndpoint)>>;
}

/// Dispatches [`Feature::computed_column_screen`] from a concrete `dialect` value.
pub(crate) fn computed_column_screen<E: Features>(dialect: &E) -> pbps_diff::Screen {
    E::ComputedColumnOrder::computed_column_screen(dialect)
}

/// Dispatches [`Feature::order_computed_columns`] from a concrete `dialect` value.
pub(crate) async fn order_computed_columns<E: Features, S: Clone>(
    dialect: &E,
    conn: &mut Conn,
    changes: &mut PlanningPlan<S>,
    ids: &IdsFile,
    declared: &Schema,
) -> anyhow::Result<Vec<(ComputedEndpoint, ComputedEndpoint)>> {
    E::ComputedColumnOrder::order_computed_columns(dialect, conn, changes, ids, declared).await
}

/// Zero-size marker for engines without computed columns to order. PostgreSQL
/// and SQLite name it: they hold none, and the text screen is theirs. Its order
/// answer refuses, so a position that starts asking it for PostgreSQL or SQLite
/// must choose their own answer first.
pub(crate) struct Absent;

impl<E: crate::emission::Engine + PlanningDialect> Feature<E> for Absent {
    const PRESENT: bool = false;

    /// Screens by text, the side that refuses where it cannot tell.
    fn computed_column_screen(_dialect: &E) -> pbps_diff::Screen {
        pbps_diff::Screen::Text
    }

    /// Refuses what the edge read or the added-call comparison would select,
    /// and otherwise orders nothing.
    async fn order_computed_columns<S: Clone>(
        dialect: &E,
        _conn: &mut Conn,
        changes: &mut PlanningPlan<S>,
        ids: &IdsFile,
        declared: &Schema,
    ) -> anyhow::Result<Vec<(ComputedEndpoint, ComputedEndpoint)>> {
        let names = pbps_model::plan_names::PlanNames::of(&changes.changes, ids)?;
        anyhow::ensure!(
            computed_edge_objects(&names, changes).is_empty()
                && crate::computed_order::added_call_spellings(changes, declared, dialect)
                    .is_empty(),
            "{} has no step that orders a computed column's dependencies from the catalog",
            E::NAME
        );
        Ok(Vec::new())
    }
}

/// SQL Server judges computed columns by the catalog's expression edges.
pub(crate) struct Mssql;

impl Mssql {
    /// Orders a SQL Server plan's function drops after the computed columns that
    /// call them, with what each is schema-bound to after it, and refuses what
    /// the catalog's expression edges say the engine will not do (#1431,
    /// DEC-1431.1). Reads the edges of the tables and modules the plan touches,
    /// under the names the catalog has them by. PostgreSQL has no computed
    /// columns, and its generated ones are `release_generated_inputs`'s.
    ///
    /// Returns which drop waits for which by those edges, for the rename search
    /// that runs after it
    /// ([`order_created_object_names`](crate::engine::plan_session::mssql::order_created_object_names),
    /// #1680): empty where no edge was read.
    #[allow(clippy::wildcard_enum_match_arm)]
    async fn order_computed_by_edges<S: Clone>(
        conn: &mut Conn,
        cs: &mut PlanningPlan<S>,
        ids: &pbps_model::IdsFile,
    ) -> anyhow::Result<Vec<(ComputedEndpoint, ComputedEndpoint)>> {
        let names = pbps_model::plan_names::PlanNames::of(&cs.changes, ids)?;
        let catalog = |at, table: &TableName| computed_catalog_table(&names, table, at);
        // The tables and modules whose expression edges are worth reading.
        let objects = computed_edge_objects(&names, cs.changes());
        if objects.is_empty() {
            return Ok(Vec::new());
        }
        // The edges refuse or move only these: a column a computed column of its
        // own table reads, a function one calls, a computed column a module is
        // bound to, and drops `release` orders, which takes two. A plan with none
        // of them, such as one adding a computed column or dropping one view,
        // needs no edge read and so no grant that makes one complete (#1643
        // review).
        let mut inputs: Vec<pbps_model::TableName> = Vec::new();
        let mut drops = 0;
        let mut decides = false;
        for (at, p) in cs.changes.iter().enumerate() {
            match &p.change {
                pbps_model::Change::Column(pbps_model::ColumnChange::RenameColumn {
                    table,
                    ..
                }) => inputs.push(catalog(at, table)),
                pbps_model::Change::Column(pbps_model::ColumnChange::DropColumn {
                    column, ..
                })
                | pbps_model::Change::Column(pbps_model::ColumnChange::AlterColumnType {
                    column,
                    ..
                })
                | pbps_model::Change::Column(pbps_model::ColumnChange::AlterColumnNullability {
                    column,
                    ..
                }) => {
                    inputs.push(catalog(at, &column.table));
                }
                pbps_model::Change::Column(pbps_model::ColumnChange::DropComputedColumn {
                    ..
                }) => decides = true,
                pbps_model::Change::Module(pbps_model::ModuleChange::AlterModule {
                    module,
                    ..
                }) => {
                    decides |= module.kind == pbps_model::ModuleKind::Function;
                }
                pbps_model::Change::Module(pbps_model::ModuleChange::DropModule {
                    kind, ..
                }) => {
                    decides |= *kind == pbps_model::ModuleKind::Function;
                    drops += 1;
                }
                pbps_model::Change::Table(pbps_model::TableChange::DropTable { .. }) => drops += 1,
                _ => {}
            }
        }
        let modules_dropped = cs.changes.iter().any(|p| {
            matches!(
                p.change,
                pbps_model::Change::Module(pbps_model::ModuleChange::DropModule { .. })
            )
        });
        decides |= modules_dropped && drops > 1;
        if !decides {
            decides = pbps_mssql::catalog::may_hold_computed_columns(conn, &inputs)
                .await
                .map_err(|e| {
                    anyhow::Error::new(e).context(
                        "cannot read whether a changed column's table has computed columns",
                    )
                })?;
        }
        if !decides {
            return Ok(Vec::new());
        }
        // An empty read is "no edge" only where no referrer the pass decides by
        // can be hidden (#1462).
        let mut targets = pbps_mssql::catalog::ReferrerTargets::default();
        for (at, p) in cs.changes.iter().enumerate() {
            match &p.change {
                pbps_model::Change::Module(pbps_model::ModuleChange::AlterModule {
                    id,
                    module,
                    ..
                }) if module.kind == pbps_model::ModuleKind::Function => {
                    targets.functions.push(id.object_name());
                }
                pbps_model::Change::Module(pbps_model::ModuleChange::DropModule {
                    id,
                    kind: pbps_model::ModuleKind::Function,
                }) => targets.functions.push(id.object_name()),
                pbps_model::Change::Column(pbps_model::ColumnChange::DropComputedColumn {
                    table,
                    name,
                    ..
                }) => {
                    targets
                        .computed_columns
                        .push((catalog(at, table), name.clone()));
                }
                _ => {}
            }
        }
        pbps_mssql::catalog::prove_referrers_visible(conn, &targets)
            .await
            .map_err(|e| {
                anyhow::Error::new(e).context(
                    "cannot prove the catalog shows everything that calls what this plan changes",
                )
            })?;
        let edges = pbps_mssql::catalog::expression_edges(conn, &objects).await?;
        if edges.is_empty() {
            return Ok(Vec::new());
        }
        // One group: whether two strings are one name is the collation's, not
        // the kind of object they name.
        let spellings: Vec<String> = crate::computed_order::spellings(cs, &edges)
            .into_iter()
            .collect();
        let grouped: Vec<(usize, String)> = spellings.iter().map(|s| (0, s.clone())).collect();
        let alike = crate::computed_order::Alike::from_pairs(
            pbps_mssql::catalog::column_names_alike(conn, &grouped)
                .await?
                .into_iter()
                .map(|(a, b)| (spellings[a].clone(), spellings[b].clone())),
        );
        crate::computed_order::order_by_edges(cs, ids, &edges, &alike)
            .map_err(|why| anyhow::anyhow!("computed_dependencies (SQL Server): {why}"))?;
        let names = pbps_model::plan_names::PlanNames::of(&cs.changes, ids)?;
        let endpoint = |at: usize| (cs.origins()[at].clone(), cs.changes[at].change.clone());
        Ok(
            crate::computed_order::drop_precedence(cs, &names, &edges, &alike)
                .into_iter()
                .map(|(before, after)| (endpoint(before), endpoint(after)))
                .collect(),
        )
    }

    /// Refuses a SQL Server computed column this plan adds, new or again, whose
    /// expression calls a function the plan creates, alters or drops, comparing
    /// the names under the database's collation (#1459, DEC-1459.1). Only the
    /// collation is asked, not `sys.sql_expression_dependencies`, which has no
    /// edge for an expression not yet stored, so no grant beyond reading names.
    pub(in crate::engine) async fn refuse_added_computed_calls<S>(
        conn: &mut Conn,
        cs: &pbps_diff::order::PlanningPlan<S>,
        declared: &pbps_model::Schema,
    ) -> anyhow::Result<()> {
        let dialect = pbps_mssql::Mssql;
        let spellings: Vec<String> =
            crate::computed_order::added_call_spellings(cs, declared, &dialect)
                .into_iter()
                .collect();
        if spellings.is_empty() {
            return Ok(());
        }
        let grouped: Vec<(usize, String)> = spellings.iter().map(|s| (0, s.clone())).collect();
        let alike = crate::computed_order::Alike::from_pairs(
            pbps_mssql::catalog::column_names_alike(conn, &grouped)
                .await?
                .into_iter()
                .map(|(a, b)| (spellings[a].clone(), spellings[b].clone()))
                // Successful catalog comparison covers every supplied spelling;
                // the query reports distinct pairs only, not reflexive rows.
                .chain(spellings.iter().map(|s| (s.clone(), s.clone()))),
        );
        crate::computed_order::refuse_added_calls_in(cs, declared, &dialect, &alike)
            .map_err(|why| anyhow::anyhow!("computed_dependencies (SQL Server): {why}"))
    }
}

impl Feature<pbps_mssql::Mssql> for Mssql {
    const PRESENT: bool = true;

    /// SQL Server's are judged by the catalog's edges
    /// (`order_computed_by_edges`), under the database's collation.
    fn computed_column_screen(_dialect: &pbps_mssql::Mssql) -> pbps_diff::Screen {
        pbps_diff::Screen::Catalog
    }

    /// Orders by the edges and then refuses an added call; returns the drop
    /// precedence the edges gave, which the name walk keeps.
    async fn order_computed_columns<S: Clone>(
        _dialect: &pbps_mssql::Mssql,
        conn: &mut Conn,
        changes: &mut PlanningPlan<S>,
        ids: &IdsFile,
        declared: &Schema,
    ) -> anyhow::Result<Vec<(ComputedEndpoint, ComputedEndpoint)>> {
        let precedence = Self::order_computed_by_edges(conn, changes, ids).await?;
        // What an added computed column calls has no edge yet; its names are
        // compared under the collation instead (#1459).
        Self::refuse_added_computed_calls(conn, changes, declared).await?;
        Ok(precedence)
    }
}

/// The tables and modules a plan touches that a SQL Server expression edge can
/// name, under the names the catalog has them by: a computed column, a column
/// it reads, its table, or a module. The first selection of
/// `order_computed_by_edges`, shared with [`Absent`]'s refusal so the two
/// cannot select differently; the step then narrows it to what an edge could
/// refuse or move, which needs the catalog's answer to know, so `Absent` takes
/// this superset.
// The complement is every change that touches no object an expression edge
// can name: a computed column, a column it reads, its table, or a module.
#[allow(clippy::wildcard_enum_match_arm)]
fn computed_edge_objects(
    names: &pbps_model::plan_names::PlanNames<'_>,
    cs: &ChangeSet,
) -> Vec<TableName> {
    let catalog = |at, table: &TableName| computed_catalog_table(names, table, at);
    let mut objects: Vec<pbps_model::TableName> = Vec::new();
    for (at, p) in cs.changes.iter().enumerate() {
        let touched = match &p.change {
            pbps_model::Change::Column(pbps_model::ColumnChange::AddComputedColumn {
                table,
                ..
            })
            | pbps_model::Change::Column(pbps_model::ColumnChange::DropComputedColumn {
                table,
                ..
            })
            | pbps_model::Change::Column(pbps_model::ColumnChange::RenameColumn {
                table, ..
            }) => Some(catalog(at, table)),
            pbps_model::Change::Table(pbps_model::TableChange::DropTable { name, .. }) => {
                Some(name.clone())
            }
            pbps_model::Change::Column(pbps_model::ColumnChange::DropColumn { column, .. })
            | pbps_model::Change::Column(pbps_model::ColumnChange::AlterColumnType {
                column,
                ..
            })
            | pbps_model::Change::Column(pbps_model::ColumnChange::AlterColumnNullability {
                column,
                ..
            }) => Some(catalog(at, &column.table)),
            pbps_model::Change::Module(pbps_model::ModuleChange::AlterModule { id, .. })
            | pbps_model::Change::Module(pbps_model::ModuleChange::DropModule { id, .. }) => {
                Some(id.object_name())
            }
            _ => None,
        };
        if let Some(object) = touched
            && !objects.contains(&object)
        {
            objects.push(object);
        }
    }
    objects
}

/// Catalog reads precede the plan, while the caller names an object at its
/// statement boundary. Keep that translation identical for the edge query,
/// its visibility proof, and the preliminary computed-column presence read.
fn computed_catalog_table(
    names: &pbps_model::plan_names::PlanNames<'_>,
    table: &TableName,
    at: usize,
) -> TableName {
    names
        .stored(table, pbps_model::plan_names::At::Before(at))
        .unwrap_or_else(|| table.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::Frame;
    use crate::engine::plan_session::PlanSession;
    use crate::engine::plan_session::sqlite::test_support::{TempDb, now};
    use pbps_config::DialectName;
    use pbps_model::{
        Change, ColumnChange, ComputedColumn, Module, ModuleChange, ModuleId, ModuleKind,
        PlannedChange, StateKind, StateSnapshot, Table, TableChange, TablePropertyChange, Uid,
        UidKind,
    };

    /// What a connection that is not SQL Server says to a query.
    const FOREIGN_QUERY: &str = "returning rows is not available on a SQLite connection";
    /// SQL Server's first catalog read around computed columns.
    const EDGE_READ: &str = "cannot read whether a changed column's table has computed columns";
    /// `Absent`'s refusal, asked as PostgreSQL.
    const ABSENT: &str =
        "PostgreSQL has no step that orders a computed column's dependencies from the catalog";

    const fn present_of<E: Features>(_: &E) -> bool {
        is_present::<E>()
    }

    fn change_set(changes: impl IntoIterator<Item = Change>) -> ChangeSet {
        ChangeSet {
            changes: changes.into_iter().map(PlannedChange::new).collect(),
        }
    }

    fn table(name: &str) -> TableName {
        TableName::new("app", name)
    }

    fn column_rename() -> Change {
        Change::Column(ColumnChange::RenameColumn {
            uid: Uid::derived(UidKind::Column, "app.t.a", 0),
            table: table("t"),
            from: "a".into(),
            to: "b".into(),
            table_was: None,
        })
    }

    fn persistence() -> Change {
        Change::TableProperty(TablePropertyChange::SetTablePersistence {
            uid: Uid::derived(UidKind::Table, "app.t", 0),
            table: table("t"),
            unlogged: false,
        })
    }

    fn function() -> Box<Module> {
        Box::new(Module {
            kind: ModuleKind::Function,
            description: None,
            definition: "SELECT 1".into(),
            options: Default::default(),
        })
    }

    fn create_function() -> Change {
        Change::Module(ModuleChange::CreateModule {
            id: ModuleId::Named(table("f")),
            module: function(),
        })
    }

    fn alter_function() -> Change {
        Change::Module(ModuleChange::AlterModule {
            id: ModuleId::Named(table("f")),
            module: function(),
            edit: pbps_model::ModuleEdit::Replace,
            restate: Default::default(),
        })
    }

    /// A new table `app.u` with one computed column.
    fn computed_table(expression: &str) -> Change {
        let mut new = Table::default();
        new.computed.insert(
            "g".into(),
            ComputedColumn {
                expression: expression.into(),
                persisted: false,
                not_null: false,
            },
        );
        Change::Table(TableChange::CreateTable {
            uid: Uid::derived(UidKind::Table, "app.u", 0),
            name: table("u"),
            table: Box::new(new),
            beside_default: None,
            moves_at_most: None,
        })
    }

    fn refusal<T>(result: anyhow::Result<T>) -> String {
        match result {
            Ok(_) => panic!("expected a refusal"),
            Err(error) => error.to_string(),
        }
    }

    /// Asks the order on a connection that answers no SQL Server read, so an
    /// answer that is not a refusal was given without one.
    fn order<E: Features>(
        dialect: &E,
        changes: Vec<Change>,
    ) -> anyhow::Result<Vec<(ComputedEndpoint, ComputedEndpoint)>> {
        let (_tmp, mut conn) = TempDb::create();
        let changes = change_set(changes);
        let ids = crate::plan_fixture::ids(&changes);
        let mut plan = pbps_diff::order::propose(changes);
        now(order_computed_columns(
            dialect,
            &mut conn,
            &mut plan,
            &ids,
            &Schema::default(),
        ))
    }

    fn order_by_catalog<E: PlanSession>(dialect: &E, changes: Vec<Change>) -> anyhow::Result<()> {
        let (_tmp, mut conn) = TempDb::create();
        let changes = change_set(changes);
        let ids = crate::plan_fixture::ids(&changes);
        let schema = Schema::default();
        let side = pbps_diff::Side {
            schema: &schema,
            ids: &ids,
        };
        let hints = pbps_model::Hints::default();
        let baseline = StateSnapshot::new(
            StateKind::Baseline,
            dialect.name(),
            schema.clone(),
            ids.clone(),
            "test",
        );
        let frame = Frame {
            label: "test.db",
            recorded: side,
            written: side,
            base: side,
            declared: side,
            hints: &hints,
            baseline: &baseline,
        };
        let mut state = E::State::default();
        let mut plan = pbps_diff::order::propose(changes);
        now(dialect.order_by_catalog(&mut state, &mut conn, &mut plan, frame)).map(|_| ())
    }

    #[test]
    fn only_sql_server_orders_computed_columns_and_only_there_is_the_screen_the_catalogs() {
        for &dialect in DialectName::ALL {
            let (present, screen) =
                pbps_cli::with_plan_dialect!(crate::dialect_for(dialect), |d| {
                    (present_of(&d), computed_column_screen(&d))
                });
            assert_eq!(present, screen == pbps_diff::Screen::Catalog, "{dialect:?}");
            assert_eq!(present, dialect == DialectName::Mssql, "{dialect:?}");
        }
    }

    #[test]
    fn absent_screens_standing_computed_columns_by_text() {
        let postgres = computed_column_screen(&pbps_pg::Postgres::new());
        let sqlite = computed_column_screen(&pbps_sqlite::dialect::Sqlite::default());
        assert_eq!(postgres, pbps_diff::Screen::Text);
        assert_eq!(sqlite, pbps_diff::Screen::Text);
    }

    #[test]
    fn sql_server_leaves_standing_computed_columns_to_the_catalog() {
        assert_eq!(
            computed_column_screen(&pbps_mssql::Mssql),
            pbps_diff::Screen::Catalog
        );
    }

    #[test]
    fn absent_refuses_what_the_edge_read_selects() {
        // A computed column's function drops after it: the edge read is made
        // for a module change, and for a rename, though no schema holds a
        // computed column.
        let postgres = pbps_pg::Postgres::new();
        assert_eq!(refusal(order(&postgres, vec![alter_function()])), ABSENT);
        assert_eq!(refusal(order(&postgres, vec![column_rename()])), ABSENT);
        // Negative: a change of persistence touches no table, column or module
        // an edge names.
        for changes in [Vec::new(), vec![persistence()]] {
            let precedence = order(&postgres, changes).expect("nothing an edge names");
            assert!(precedence.is_empty());
        }
    }

    #[test]
    fn absent_refuses_a_new_computed_column_that_calls_a_changed_function() {
        // Neither a new table nor a new function is an object an expression
        // edge is read for, so only the added-call comparison selects this.
        let postgres = pbps_pg::Postgres::new();
        let both = vec![create_function(), computed_table("app.f()")];
        assert_eq!(refusal(order(&postgres, both)), ABSENT);
        // Negative: neither half alone selects anything, nor does a computed
        // column that calls nothing.
        order(&postgres, vec![create_function()]).expect("no computed column calls it");
        order(&postgres, vec![computed_table("app.f()")]).expect("no function changes");
        let no_call = vec![create_function(), computed_table("a + 1")];
        order(&postgres, no_call).expect("no call to compare");
    }

    #[test]
    fn sql_server_reads_nothing_for_a_plan_no_edge_or_added_call_names() {
        for changes in [Vec::new(), vec![persistence()], vec![create_function()]] {
            let precedence = order(&pbps_mssql::Mssql, changes).expect("nothing to read");
            assert!(precedence.is_empty());
        }
    }

    #[test]
    fn sql_server_reads_the_edges_before_it_compares_the_added_calls() {
        let calls = || vec![create_function(), computed_table("app.f()")];
        // With no object an edge is read for, the added calls are compared.
        let refused = refusal(order(&pbps_mssql::Mssql, calls()));
        assert!(
            refused != EDGE_READ && refused.contains(FOREIGN_QUERY),
            "{refused}"
        );
        let mut both = calls();
        both.push(column_rename());
        assert_eq!(refusal(order(&pbps_mssql::Mssql, both)), EDGE_READ);
    }

    #[test]
    fn sql_server_orders_computed_columns_before_the_name_walk() {
        let refused = refusal(order_by_catalog(&pbps_mssql::Mssql, vec![column_rename()]));
        assert_eq!(refused, EDGE_READ);
        // Negative: where nothing asks about a computed column, the walk's read
        // is the first.
        let refused = refusal(order_by_catalog(
            &pbps_mssql::Mssql,
            vec![computed_table("a + 1")],
        ));
        assert!(
            refused != EDGE_READ && refused.contains(FOREIGN_QUERY),
            "{refused}"
        );
    }

    #[test]
    fn computed_catalog_reads_use_the_original_holder_at_each_statement() {
        let (changes, ids) = crate::plan_fixture::chain();
        let names = pbps_model::plan_names::PlanNames::of(&changes.changes, &ids).unwrap();
        let original = TableName::new("app", "original_table");
        for (at, name) in [
            (0, "original_table"),
            (1, "temporary_table"),
            (2, "final_table"),
        ] {
            assert_eq!(
                computed_catalog_table(&names, &TableName::new("app", name), at),
                original
            );
        }
        let unmanaged = TableName::new("app", "external_table");
        assert_eq!(computed_catalog_table(&names, &unmanaged, 2), unmanaged);
    }
}
