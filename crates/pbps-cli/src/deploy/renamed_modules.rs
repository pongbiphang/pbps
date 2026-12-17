//! A module a rename rewrote and the plan does not restate (#3325).
//!
//! A PostgreSQL rename rewrites the views, `BEGIN ATOMIC` routines and
//! triggers that read what it renames (`pbps_pg::rename_followers`), so after
//! it the database holds text the declarations do not. A plan that leaves the
//! module's declaration as it was passed `plan` and then failed `apply` at
//! the comparison of the read-back with the approved state, after the
//! statements had run and with a `failed` entry in the ledger, under a message
//! that blames another session.
//!
//! The refusal belongs to the plan, which can say which rename did it and what
//! to do. It is made from one question asked of the catalog before anything
//! runs, by one function, at plan time and again in `apply`'s preflight
//! (DEC-3286.1's pattern), so a plan file that was made without the check, or
//! against a catalog that has changed since, is refused by the same words.
//!
//! What is refused is what `apply`'s comparison would refuse, no more:
//! a module the plan creates, alters or drops answers for itself
//! ([`pbps_model::ChangeSet::touched_modules`], the very set the comparison
//! excuses), and a module the recorded state does not hold is not compared at
//! all (an undeclared view, a materialized view). One shape is refused that
//! `apply` would pass: a module that reads a renamed column only through a
//! column alias list keeps its text (DEC-3325.12, #3552), and the refusal of a
//! column rename says so.

use super::*;
use pbps_db::impact::RenameTarget;
use pbps_model::{ChangeSet, ModuleId, ModuleKind};
use pbps_pg::rename_followers::Edge;

/// Whether the plan renames a table or a column: the one question that has to
/// be answered before anything is built or asked.
pub(crate) fn renames_anything(changes: &ChangeSet) -> bool {
    changes.changes.iter().any(|p| {
        matches!(
            p.change,
            pbps_model::Change::Table(pbps_model::TableChange::RenameTable { .. })
                | pbps_model::Change::Column(pbps_model::ColumnChange::RenameColumn { .. })
        )
    })
}

/// Whether any module of the recorded state could be refused for the plan's
/// renames: one the plan does not itself create, alter or drop. The refusal
/// keeps no other (`refuse_unfollowed_modules`), so when there is none, whatever
/// the catalog holds the answer is "nothing to refuse" and the catalog need not
/// be asked. `recorded.modules` holds views, routines and triggers alike.
pub(crate) fn a_module_could_be_left_behind(
    touched: &BTreeSet<&ModuleId>,
    recorded: &Schema,
) -> bool {
    recorded.modules.keys().any(|id| !touched.contains(id))
}

/// Said after the remedy of a refusal that names a column rename: the edge rule
/// cannot tell a module whose text the rename changes from one that reads the
/// column through an alias list, whose text it keeps (DEC-3325.12).
pub(crate) const ALIAS_LIST_NOTE: &str = "A module that reads the renamed column only through a \
    column alias list (`FROM t AS x(col)`) keeps its text and is refused all the same (#3552); \
    dropping it in this plan and creating it again in the next plan is the way through today.";

/// The refusal, typed so that a caller and a test can tell it from any other.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RenamedModulesLeftBehind {
    label: String,
    /// Whether a column rename is among the renames named: only a column rename
    /// can leave a module's text as it was (a table rename always rewrites it).
    column_rename: bool,
    /// Each module and the renames of the plan that rewrote it.
    pub modules: Vec<(ModuleKind, ModuleId, Vec<String>)>,
}

impl std::fmt::Display for RenamedModulesLeftBehind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        writeln!(
            f,
            "`{label}`: this plan renames what {n} module(s) read, and the engine rewrites a \
             module that reads a renamed name, so after the rename the database holds text \
             that the declarations of these do not say, and the plan does not restate them:",
            label = pbps_model::escape::Escaped(&self.label),
            n = self.modules.len()
        )?;
        for (kind, id, renames) in &self.modules {
            writeln!(
                f,
                "  {kind} {id} (rewritten by the rename of {renames})",
                id = id.shown(),
                renames = renames.join(", ")
            )?;
        }
        write!(
            f,
            "Restate each in the declarations as the engine will store it after the rename, or \
             drop it in the same plan, then plan again."
        )?;
        if self.column_rename {
            write!(f, "\n{ALIAS_LIST_NOTE}")?;
        }
        Ok(())
    }
}

impl std::error::Error for RenamedModulesLeftBehind {}

/// Refuses the plan when a module of the recorded state follows one of its
/// renames and the plan does not touch it.
///
/// `edges` is every catalog object the renames of `targets` reach, read once;
/// which of them are modules is decided here ([`Edge::module`]), apart from
/// reading them.
pub(crate) fn refuse_unfollowed_modules(
    targets: &[RenameTarget],
    edges: &[Edge],
    touched: &BTreeSet<&ModuleId>,
    recorded: &Schema,
    label: &str,
) -> anyhow::Result<()> {
    let mut left: BTreeMap<&ModuleId, (ModuleKind, BTreeSet<usize>)> = BTreeMap::new();
    for edge in edges {
        let Some((kind, id)) = edge.module() else {
            continue;
        };
        if touched.contains(id) || !recorded.modules.contains_key(id) {
            continue;
        }
        left.entry(id)
            .or_insert_with(|| (*kind, BTreeSet::new()))
            .1
            .insert(edge.target);
    }
    if left.is_empty() {
        return Ok(());
    }
    let named: BTreeSet<usize> = left
        .values()
        .flat_map(|(_, by)| by.iter().copied())
        .collect();
    let column_rename = named
        .iter()
        .filter_map(|at| targets.get(*at))
        .any(|target| matches!(target, RenameTarget::Column(_)));
    Err(RenamedModulesLeftBehind {
        label: label.to_owned(),
        column_rename,
        modules: left
            .into_iter()
            .map(|(id, (kind, by))| {
                let renames = by
                    .into_iter()
                    .filter_map(|at| targets.get(at))
                    .map(ToString::to_string)
                    .collect();
                (kind, id.clone(), renames)
            })
            .collect(),
    }
    .into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use pbps_model::{Change, ModuleChange, PlannedChange};

    fn view(name: &str) -> ModuleId {
        ModuleId::Named(name.parse().unwrap())
    }

    fn module() -> pbps_model::Module {
        pbps_model::Module {
            kind: ModuleKind::View,
            description: None,
            options: Default::default(),
            definition: "SELECT 1".to_owned(),
        }
    }

    fn target() -> RenameTarget {
        RenameTarget::Column("app.t.b".parse().unwrap())
    }

    fn recorded(names: &[&str]) -> Schema {
        let mut schema = Schema::default();
        for name in names {
            schema.modules.insert(view(name), module());
        }
        schema
    }

    fn edge(name: &str) -> Edge {
        Edge::new(0, name, Some((ModuleKind::View, view(name))))
    }

    #[test]
    fn a_view_the_rename_rewrote_and_the_plan_leaves_is_refused_with_the_rename() {
        let error = refuse_unfollowed_modules(
            &[target()],
            &[edge("app.v")],
            &BTreeSet::new(),
            &recorded(&["app.v"]),
            "db",
        )
        .unwrap_err();
        let told = error.downcast_ref::<RenamedModulesLeftBehind>().unwrap();
        assert_eq!(told.modules.len(), 1);
        let text = error.to_string();
        assert!(
            text.contains("view app.v (rewritten by the rename of column app.t.b)"),
            "{text}"
        );
        assert!(text.contains("drop it in the same plan"), "{text}");
    }

    #[test]
    fn the_alias_list_sentence_is_said_for_a_column_rename_and_not_for_a_table_rename() {
        let said = |target: RenameTarget| {
            refuse_unfollowed_modules(
                &[target],
                &[edge("app.v")],
                &BTreeSet::new(),
                &recorded(&["app.v"]),
                "db",
            )
            .unwrap_err()
            .to_string()
        };
        let column = said(target());
        assert!(column.ends_with(ALIAS_LIST_NOTE), "{column}");
        assert!(column.contains("#3552"), "{column}");
        let table = said(RenameTarget::Table("app.t".parse().unwrap()));
        assert!(!table.contains("alias list"), "{table}");
        assert!(!table.contains("#3552"), "{table}");
        assert!(table.ends_with("then plan again."), "{table}");
    }

    #[test]
    fn a_module_the_plan_alters_or_drops_answers_for_itself() {
        for change in [
            ModuleChange::DropModule {
                id: view("app.v"),
                kind: ModuleKind::View,
            },
            ModuleChange::AlterModule {
                id: view("app.v"),
                module: Box::new(module()),
                edit: pbps_model::ModuleEdit::Rebuild,
                restate: Default::default(),
            },
            ModuleChange::AlterModule {
                id: view("app.v"),
                module: Box::new(module()),
                edit: pbps_model::ModuleEdit::Replace,
                restate: Default::default(),
            },
        ] {
            let plan = ChangeSet {
                changes: vec![PlannedChange::new(Change::Module(change))],
            };
            refuse_unfollowed_modules(
                &[target()],
                &[edge("app.v")],
                &plan.touched_modules(),
                &recorded(&["app.v"]),
                "db",
            )
            .unwrap();
        }
    }

    #[test]
    fn a_module_the_recorded_state_does_not_hold_is_not_compared_and_not_refused() {
        refuse_unfollowed_modules(
            &[target()],
            &[edge("app.undeclared")],
            &BTreeSet::new(),
            &recorded(&["app.v"]),
            "db",
        )
        .unwrap();
    }

    #[test]
    fn an_edge_that_is_no_module_is_no_reason_to_refuse() {
        let part = Edge::new(0, "constraint ck_b on table app.t", None);
        refuse_unfollowed_modules(
            &[target()],
            &[part],
            &BTreeSet::new(),
            &recorded(&["app.v"]),
            "db",
        )
        .unwrap();
    }

    #[test]
    fn no_recorded_module_is_no_module_that_could_be_left_behind() {
        assert!(!a_module_could_be_left_behind(
            &BTreeSet::new(),
            &Schema::default()
        ));
        assert!(a_module_could_be_left_behind(
            &BTreeSet::new(),
            &recorded(&["app.v"])
        ));
    }

    #[test]
    fn a_recorded_module_the_plan_drops_or_alters_cannot_be_left_behind() {
        let plan = ChangeSet {
            changes: vec![PlannedChange::new(Change::Module(
                ModuleChange::DropModule {
                    id: view("app.v"),
                    kind: ModuleKind::View,
                },
            ))],
        };
        assert!(!a_module_could_be_left_behind(
            &plan.touched_modules(),
            &recorded(&["app.v"])
        ));
        // Negative: a second module the plan does not touch can be.
        assert!(a_module_could_be_left_behind(
            &plan.touched_modules(),
            &recorded(&["app.v", "app.w"])
        ));
    }

    #[test]
    fn no_edges_and_no_rename_ask_nothing() {
        assert!(!renames_anything(&ChangeSet::default()));
        refuse_unfollowed_modules(&[], &[], &BTreeSet::new(), &Schema::default(), "db").unwrap();
    }
}
