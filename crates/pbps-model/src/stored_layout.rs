//! The order a table's parts stand in, where an engine acts by it
//! (DEC-3291.1).
//!
//! The model keeps keys, checks, foreign keys and indexes in maps sorted by
//! name, so two declarations that differ only in order are one schema. An
//! engine that acts by the order it holds them in needs it carried beside the
//! table, by the change that writes the table again.

use crate::{ObjectLocalName, Table};
use schemars::JsonSchema;

/// A table's parts by name, each list in the order they are made.
///
/// Names only: the definitions are the table's, and a second copy of them could
/// disagree with it.
#[derive(
    Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize, JsonSchema,
)]
#[serde(deny_unknown_fields)]
pub struct StoredLayout {
    /// The primary key and the unique constraints. One list: an engine can
    /// number and check them together.
    pub keys: Vec<StoredKey>,
    pub checks: Vec<ObjectLocalName>,
    pub foreign_keys: Vec<ObjectLocalName>,
    /// The indexes that are not a constraint's, the oldest first.
    pub indexes: Vec<ObjectLocalName>,
}

/// One entry of [`StoredLayout::keys`]. The primary key has no name to go by:
/// a table has one.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum StoredKey {
    Primary,
    Unique(ObjectLocalName),
}

impl StoredKey {
    /// The name of a unique constraint; `None` for the primary key.
    pub fn unique(&self) -> Option<&ObjectLocalName> {
        match self {
            StoredKey::Primary => None,
            StoredKey::Unique(name) => Some(name),
        }
    }
}

impl StoredLayout {
    /// The order of the names themselves, which is what a table written from
    /// a declaration alone takes: the primary key first.
    pub fn by_name(table: &Table) -> Self {
        let unique = table.unique.keys().cloned().map(StoredKey::Unique);
        Self {
            keys: table
                .primary_key
                .iter()
                .map(|_| StoredKey::Primary)
                .chain(unique)
                .collect(),
            checks: table.checks.keys().cloned().collect(),
            foreign_keys: table.foreign_keys.keys().cloned().collect(),
            indexes: table.indexes.keys().cloned().collect(),
        }
    }

    /// Each list names the parts of `table`, every one once and nothing else.
    ///
    /// Whoever writes a table from a layout asks this first: a part the layout
    /// left out would not be written, with no error.
    pub fn fits(&self, table: &Table) -> Result<(), String> {
        exactly(
            "keys",
            self.keys.iter().map(StoredKey::unique).collect(),
            table
                .primary_key
                .iter()
                .map(|_| None)
                .chain(table.unique.keys().map(Some))
                .collect(),
        )?;
        let checks = self.checks.iter().collect();
        exactly("checks", checks, table.checks.keys().collect())?;
        let keys = self.foreign_keys.iter().collect();
        exactly("foreign keys", keys, table.foreign_keys.keys().collect())?;
        let indexes = self.indexes.iter().collect();
        exactly("indexes", indexes, table.indexes.keys().collect())
    }
}

fn exactly<T: Ord>(what: &str, mut listed: Vec<T>, mut held: Vec<T>) -> Result<(), String> {
    listed.sort();
    held.sort();
    if listed == held {
        Ok(())
    } else {
        Err(format!(
            "the stored order of its {what} does not name each of them once"
        ))
    }
}

#[cfg(test)]
mod tests;
