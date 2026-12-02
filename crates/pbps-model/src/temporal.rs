//! What a plan asks of a server that keeps system-versioned tables (DEC-2798.48).
//!
//! Two plan facts decide whether a connected step has anything to ask: a finite
//! history retention on a table the plan creates, and a foreign key that
//! cascades. They are read from the plan alone, so the engine that asks the
//! server and a neutral default that must refuse the same plan share one
//! selector and cannot be narrower than each other.

use crate::{Change, ChangeSet, ConstraintChange, ForeignKey, ReferentialAction, TableChange};

/// Whether the plan asks anything of a server without retention, so that a
/// plan with no system-versioned table pays for no catalog read.
pub fn needs_the_question(changes: &ChangeSet) -> bool {
    changes.changes.iter().any(|p| {
        if let Change::Table(TableChange::CreateTable { table, .. }) = &p.change {
            table
                .system_time
                .as_ref()
                .and_then(|st| st.versioning.as_ref())
                .is_some_and(|v| v.retention.is_some())
                || table.foreign_keys.values().any(cascades)
        } else if let Change::Constraint(ConstraintChange::AddForeignKey { constraint, .. }) =
            &p.change
        {
            cascades(constraint)
        } else {
            false
        }
    })
}

/// Whether the key cascades a delete or an update.
pub fn cascades(fk: &ForeignKey) -> bool {
    fk.on_delete == ReferentialAction::Cascade || fk.on_update == ReferentialAction::Cascade
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        PlannedChange, Retention, RetentionUnit, SystemTime, SystemVersioning, Table, TableName,
    };

    fn tname(s: &str) -> TableName {
        s.parse().unwrap()
    }

    fn table(retention: Option<Retention>, fks: &[ReferentialAction]) -> Table {
        let mut table = Table {
            system_time: Some(SystemTime {
                start: "vf".into(),
                end: "vt".into(),
                hidden: false,
                versioning: Some(SystemVersioning {
                    history: tname("dbo.t_history"),
                    retention,
                }),
            }),
            ..Default::default()
        };
        for (n, on_delete) in fks.iter().enumerate() {
            table
                .foreign_keys
                .insert(format!("fk_{n}").into(), key(*on_delete));
        }
        table
    }

    fn key(on_delete: ReferentialAction) -> ForeignKey {
        ForeignKey {
            columns: vec!["p_id".into()],
            references_table: tname("dbo.p"),
            references_columns: vec!["id".into()],
            on_delete,
            on_update: ReferentialAction::NoAction,
        }
    }

    fn create(table: Table) -> PlannedChange {
        PlannedChange::new(Change::Table(TableChange::CreateTable {
            uid: "t_aaaaaa".parse().unwrap(),
            name: tname("dbo.t"),
            table: Box::new(table),
            beside_default: None,
            moves_at_most: None,
        }))
    }

    fn add_key(fk: ForeignKey) -> PlannedChange {
        PlannedChange::new(Change::Constraint(ConstraintChange::AddForeignKey {
            table: tname("dbo.t"),
            name: "fk_t_p".into(),
            constraint: Box::new(fk),
        }))
    }

    fn plan(changes: Vec<PlannedChange>) -> ChangeSet {
        ChangeSet { changes }
    }

    #[test]
    fn only_a_finite_retention_on_a_created_table_asks_the_question() {
        let finite = Retention {
            count: 3,
            unit: RetentionUnit::Day,
        };
        assert!(needs_the_question(&plan(vec![create(table(
            Some(finite),
            &[]
        ))])));
        // Negative: an infinite retention, which is what 2016 keeps, asks nothing.
        assert!(!needs_the_question(&plan(vec![create(table(None, &[]))])));
        assert!(!needs_the_question(&ChangeSet::default()));
    }

    #[test]
    fn a_cascading_key_asks_the_question_whether_added_or_created_with_its_table() {
        use ReferentialAction::{Cascade, NoAction, SetNull};
        assert!(needs_the_question(&plan(vec![add_key(key(Cascade))])));
        assert!(needs_the_question(&plan(vec![create(table(
            None,
            &[NoAction, Cascade]
        ))])));
        let mut on_update = key(NoAction);
        on_update.on_update = Cascade;
        assert!(cascades(&on_update));
        assert!(needs_the_question(&plan(vec![add_key(on_update)])));
        // Negative: a key that restricts or nulls asks nothing.
        for action in [NoAction, SetNull] {
            assert!(!cascades(&key(action)));
            assert!(!needs_the_question(&plan(vec![add_key(key(action))])));
            assert!(!needs_the_question(&plan(vec![create(table(
                None,
                &[action]
            ))])));
        }
        // Negative: another change asks nothing.
        let dropped = PlannedChange::new(Change::Constraint(ConstraintChange::DropForeignKey {
            table: tname("dbo.t"),
            name: "fk_t_p".into(),
        }));
        assert!(!needs_the_question(&plan(vec![dropped])));
    }
}
