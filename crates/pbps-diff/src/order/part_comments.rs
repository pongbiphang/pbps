//! The comment of a table part that a later pass makes again (#2729, DEC-2729.2).
//!
//! The differ writes the declared comment of every one it creates. A module's rebuild, or a
//! resolver's rebinding, drops and adds one the differ never changed, after that: a new one
//! takes no comment, so the declared one is written again. Expansion supplies the missing
//! steps; Schedule owns their order, which here is only that a comment follows its add.

use std::fmt;

use pbps_model::resolver::OrderReason;
use pbps_model::{
    Change, IdsFile, ObjectLocalName, Part, PlannedChange, Schema, Table, TableName,
    TablePropertyChange, Text,
};

use super::Source;
use super::expand::{Added, Addition, Anchor, Expansion, Order, Rewrite, Step};
use crate::comments::{added_part, part_target};

pub struct PartComments<'a> {
    pub declared: &'a Schema,
    pub ids: &'a [&'a IdsFile],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lost {
    table: TableName,
    part: Part,
    name: Option<ObjectLocalName>,
}

impl fmt::Display for Lost {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "table {}: {:?} made again needs its declared comment",
            self.table.shown(),
            self.part
        )
    }
}

/// The part a step creates.
fn made(change: &Change) -> Option<Lost> {
    let (table, part, name) = added_part(change)?;
    Some(Lost {
        table: table.clone(),
        part,
        name: name.cloned(),
    })
}

/// The part a step comments.
fn commented(change: &Change) -> Option<Lost> {
    let Change::TableProperty(TablePropertyChange::SetComment { target, .. }) = change else {
        return None;
    };
    let (part, name) = target.table_part()?;
    Some(Lost {
        table: target.table().clone(),
        part,
        name: name.cloned(),
    })
}

impl PartComments<'_> {
    /// The declared table of a part and the comment it declares for it.
    fn declared_text(&self, lost: &Lost) -> Option<(&Table, &Text)> {
        let table = self.declared.tables.get(&lost.table)?;
        let text = table
            .part_descriptions
            .get(lost.part, lost.name.as_ref())
            .filter(|text| !text.is_empty())?;
        Some((table, text))
    }

    /// Each add whose declared comment no step of the plan writes.
    fn missing(&self, plan: &[PlannedChange]) -> Vec<(usize, Lost, Text)> {
        let written: Vec<_> = plan.iter().filter_map(|p| commented(&p.change)).collect();
        let mut out: Vec<(usize, Lost, Text)> = Vec::new();
        for (at, p) in plan.iter().enumerate() {
            let Some(lost) = made(&p.change) else {
                continue;
            };
            if written.contains(&lost) || out.iter().any(|(_, seen, _)| *seen == lost) {
                continue;
            }
            if let Some((_, text)) = self.declared_text(&lost) {
                let text = text.clone();
                out.push((at, lost, text));
            }
        }
        out
    }
}

impl Expansion for PartComments<'_> {
    type Obligation = Lost;

    fn rule(&self) -> &'static str {
        "part-comments"
    }

    fn unmet(&self, plan: &[PlannedChange]) -> Result<Vec<Lost>, String> {
        Ok(self
            .missing(plan)
            .into_iter()
            .map(|(_, need, _)| need)
            .collect())
    }

    fn expand(&self, plan: &[PlannedChange], need: &Lost) -> Result<Rewrite, String> {
        let (at, _, text) = self
            .missing(plan)
            .into_iter()
            .find(|(_, lost, _)| lost == need)
            .ok_or_else(|| format!("{need}: no add is missing it"))?;
        let uid = self
            .ids
            .iter()
            .find_map(|ids| ids.table_uid(&need.table))
            .cloned()
            .ok_or_else(|| format!("{need}: no identity names the table"))?;
        let target = self
            .declared_text(need)
            .and_then(|(spec, _)| {
                part_target(uid, need.table.clone(), spec, need.part, need.name.as_ref())
            })
            .ok_or_else(|| format!("{need}: it holds no comment"))?;
        let change = PlannedChange::new(Change::TableProperty(TablePropertyChange::SetComment {
            target,
            text: Some(text),
        }));
        Ok(Rewrite::Add {
            added: vec![Added::Restoration(Addition {
                of: at,
                change,
                anchor: Anchor::After(at),
                reason: "a part made again has no comment".into(),
            })],
            respelled: Vec::new(),
            edges: vec![Order {
                before: Step::Plan(at),
                after: Step::Added(0),
                source: Source::Effect,
                reason: OrderReason::Restoration,
            }],
        })
    }

    fn order(&self, plan: &[PlannedChange]) -> Result<Vec<Order>, String> {
        let mut out = Vec::new();
        for (at, p) in plan.iter().enumerate() {
            let Some(on) = commented(&p.change) else {
                continue;
            };
            // After the last add of it, where an earlier pass moved one.
            if let Some(add) = plan
                .iter()
                .rposition(|q| made(&q.change).is_some_and(|m| m == on))
            {
                out.push(Order {
                    before: Step::Plan(add),
                    after: Step::Plan(at),
                    source: Source::Effect,
                    reason: OrderReason::Restoration,
                });
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::order::expand::{FACTOR, expand};
    use pbps_model::{ChangeSet, CommentTarget, Index, IndexChange, IndexColumn};

    fn index() -> Index {
        Index {
            columns: vec![IndexColumn::column("a")],
            include: Vec::new(),
            unique: false,
            filter: None,
            method: Default::default(),
            storage_parameters: Default::default(),
            filegroup: None,
        }
    }

    fn table() -> TableName {
        TableName::new("app", "t")
    }

    fn world(description: Option<&str>) -> (Schema, IdsFile) {
        let mut t = Table::default();
        t.indexes.insert("ix".into(), index());
        if let Some(text) = description {
            t.part_descriptions.indexes.insert("ix".into(), text.into());
        }
        let mut schema = Schema::default();
        schema.tables.insert(table(), t);
        let mut ids = IdsFile::default();
        ids.tables.insert("t_aaaaaa".parse().unwrap(), table());
        (schema, ids)
    }

    fn add() -> Change {
        Change::Index(IndexChange::AddIndex {
            table: table(),
            name: "ix".into(),
            index: Box::new(index()),
            clustered: false,
            rehearsal: None,
        })
    }

    fn drop_index() -> Change {
        Change::Index(IndexChange::DropIndex {
            table: table(),
            name: "ix".into(),
        })
    }

    fn comment(text: &str) -> Change {
        Change::TableProperty(TablePropertyChange::SetComment {
            target: CommentTarget::Index {
                uid: "t_aaaaaa".parse().unwrap(),
                table: table(),
                name: "ix".into(),
            },
            text: Some(text.into()),
        })
    }

    /// What the rule leaves of `changes`, under a declaration whose index has `description`.
    fn expanded(description: Option<&str>, changes: Vec<Change>) -> Result<Vec<Change>, String> {
        let (declared, ids) = world(description);
        let ids = [&ids];
        let rule = PartComments {
            declared: &declared,
            ids: &ids,
        };
        let plan = ChangeSet {
            changes: changes.into_iter().map(PlannedChange::new).collect(),
        };
        Ok(expand(crate::order::propose(plan), &rule, FACTOR)?
            .changes
            .changes
            .iter()
            .map(|p| p.change.clone())
            .collect())
    }

    /// A later pass's drop and add of an index loses the comment, so the declared one is
    /// written again after the add. Negatives: nothing is added where none is declared, where
    /// `""` is (a fresh index has none), or where no step makes the index.
    #[test]
    fn a_part_made_again_gets_its_declared_comment_after_the_add() {
        assert_eq!(
            expanded(Some("held"), vec![drop_index(), add()]).unwrap(),
            [drop_index(), add(), comment("held")]
        );
        for silent in [None, Some("")] {
            assert_eq!(
                expanded(silent, vec![drop_index(), add()]).unwrap(),
                [drop_index(), add()],
                "{silent:?}"
            );
        }
        assert_eq!(
            expanded(Some("held"), vec![drop_index()]).unwrap(),
            [drop_index()]
        );
    }

    /// A primary key and a check made again get their declared comment too, the key's under
    /// the name it is declared with or none: it is keyed without one. Negative: the comment of
    /// another kind under the same name is not the check's.
    #[test]
    fn a_constraint_made_again_gets_its_declared_comment() {
        use pbps_model::{CheckConstraint, CommentedConstraint, ConstraintChange, PrimaryKey};
        let key = |name: Option<&str>| PrimaryKey {
            name: name.map(Into::into),
            columns: vec!["a".into()],
            storage_parameters: Default::default(),
            filegroup: None,
        };
        let check = CheckConstraint {
            expression: "a > 0".into(),
        };
        let on = |constraint, text: &str| {
            Change::TableProperty(TablePropertyChange::SetComment {
                target: CommentTarget::Constraint {
                    uid: "t_aaaaaa".parse().unwrap(),
                    table: table(),
                    constraint,
                },
                text: Some(text.into()),
            })
        };
        for name in [None, Some("t_key")] {
            let (mut declared, ids) = world(None);
            let t = declared.tables.get_mut(&table()).unwrap();
            t.primary_key = Some(key(name));
            t.checks.insert("ix".into(), check.clone());
            t.part_descriptions.primary_key = Some("the key".into());
            t.part_descriptions
                .indexes
                .insert("ix".into(), "the index".into());
            let add_key = Change::Constraint(ConstraintChange::SetPrimaryKey {
                table: table(),
                from: None,
                to: Some(key(name)),
                nonclustered: false,
            });
            let add_check = Change::Constraint(ConstraintChange::AddCheck {
                table: table(),
                name: "ix".into(),
                constraint: check.clone(),
            });
            let ids = [&ids];
            let rule = PartComments {
                declared: &declared,
                ids: &ids,
            };
            let plan = ChangeSet {
                changes: vec![
                    PlannedChange::new(add_key.clone()),
                    PlannedChange::new(add_check.clone()),
                ],
            };
            let changes: Vec<_> = expand(crate::order::propose(plan), &rule, FACTOR)
                .unwrap()
                .changes
                .changes
                .iter()
                .map(|p| p.change.clone())
                .collect();
            let written = on(
                CommentedConstraint::PrimaryKey {
                    name: name.map(Into::into),
                },
                "the key",
            );
            assert_eq!(changes.len(), 3, "{changes:?}");
            assert!(changes.contains(&written), "{changes:?}");
        }
    }

    /// A comment the plan already writes is not written twice, and stands after the last add of
    /// its part, wherever an earlier pass left the two.
    #[test]
    fn a_comment_the_plan_writes_is_not_added_again_and_follows_the_add() {
        assert_eq!(
            expanded(Some("held"), vec![comment("held"), add()]).unwrap(),
            [add(), comment("held")]
        );
    }
}
