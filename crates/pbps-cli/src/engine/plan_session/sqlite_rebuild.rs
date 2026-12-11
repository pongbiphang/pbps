//! What a connected SQLite plan reads of the tables it will rebuild
//! (DEC-2950.31): the order the database holds each one's parts in, whether it
//! holds statistics, and how old it is. None of it is in the model or in the
//! drift checksum, so the differ cannot find it out and must be handed it
//! (DEC-3291.5).
//!
//! Only the tables a change of the plan needs rebuilt are read, and all of them
//! from one reading of the catalog.

use std::collections::BTreeMap;

use pbps_model::{ChangeSet, Hints, IdsFile, RebuildFacts, Uid};
use pbps_sqlite::dialect::Sqlite;

use pbps_dialect::Dialect as _;

/// The name a table to be rebuilt has in the database, and the name it has when
/// the rebuild runs, which a rename of the same plan makes another.
pub(super) struct Names {
    pub(super) stored: String,
    pub(super) runs_as: String,
}

/// The tables of `changes` that standing in the database need a rebuild, by
/// identity: those a change of the plan needs the table written again for, and
/// that the database holds. A table the plan creates has nothing to read, and a
/// key added to it is written inside its `CREATE`.
pub(super) fn tables_to_rebuild(
    dialect: &Sqlite,
    changes: &ChangeSet,
    recorded: &IdsFile,
    resolved: &IdsFile,
) -> BTreeMap<Uid, Names> {
    let identity: BTreeMap<_, _> = resolved
        .tables
        .iter()
        .map(|(uid, name)| (name, uid))
        .collect();
    let mut found = BTreeMap::new();
    for planned in &changes.changes {
        if !dialect.needs_table_rebuild(&planned.change) {
            continue;
        }
        let Some(table) = planned.change.table() else {
            continue;
        };
        let Some(uid) = identity.get(table) else {
            continue;
        };
        let Some(stored) = recorded.tables.get(*uid) else {
            continue;
        };
        found.insert(
            (*uid).clone(),
            Names {
                stored: stored.name.clone(),
                runs_as: table.name.clone(),
            },
        );
    }
    found
}

/// Reads each of `wanted` from `c` into `hints`, in one reading of the catalog.
/// A table that is not in the database is a refusal here: the plan is made over
/// a baseline that is not the file.
pub(super) fn read_facts(
    c: &pbps_db::sqlite::Connection,
    wanted: &BTreeMap<Uid, Names>,
    hints: &mut Hints,
) -> anyhow::Result<()> {
    let asked: Vec<(&str, &str)> = wanted
        .values()
        .map(|names| (names.stored.as_str(), names.runs_as.as_str()))
        .collect();
    let found = pbps_sqlite::rebuild::baselines(c, &asked)?;
    for ((uid, names), baseline) in wanted.iter().zip(found) {
        let Some(baseline) = baseline else {
            anyhow::bail!(
                "the plan rebuilds `main.{}`, which the database does not hold; plan again",
                pbps_model::escape::Escaped(&names.stored)
            );
        };
        let table = pbps_model::TableName::new("main", &names.stored);
        if let Some(why) = pbps_sqlite::rebuild::refusal_to_plan(
            c,
            &table,
            &baseline.layout,
            pbps_model::DEFAULT_REBUILD_MAX_ROWS,
        )? {
            anyhow::bail!("the rebuild of `{}`: {why}", table.shown());
        }
        hints.rebuilds.insert(
            uid.clone(),
            RebuildFacts {
                layout: baseline.layout,
                statistics: baseline.statistics,
                age: baseline.age,
            },
        );
    }
    Ok(())
}
