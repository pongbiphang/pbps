//! Bringing a table's constraints forward through a plan's renames.
//!
//! A constraint names its columns, and a foreign key names another table and
//! that table's columns. All of those are spelled the old way on the side that
//! was read before the renames ran, and the new way in the declarations — so
//! any comparison between the two sides has to bring one of them forward
//! first, or a rename looks like a change to every constraint standing around
//! it.
//!
//! Measured on SQL Server 2025: `sp_rename` on a column carries the primary
//! key (including one a foreign key references), the unique constraints, and
//! an index's key and `INCLUDE` columns; `sp_rename` on a table carries the
//! `references_table` of every child's foreign key. Those are the parts
//! [`Renames::apply`] rewrites, and they are the only ones it may, with a
//! partition's parent on PostgreSQL, which a parent's rename carries (#1690).

use crate::name::{ColumnRef, TableName};
use crate::name_slots::{self, Follow, Set, Slot};
use crate::schema::Table;
use crate::{ColumnName, RoleName};
use std::borrow::Cow;
use std::collections::BTreeMap;

/// The new name a plan gives each renamed table and column, keyed by the old.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Renames {
    tables: BTreeMap<TableName, TableName>,
    columns: BTreeMap<ColumnRef, ColumnName>,
}

impl Renames {
    /// A table renamed by this plan. Both names are the whole qualified name.
    pub fn rename_table(&mut self, from: TableName, to: TableName) {
        self.tables.insert(from, to);
    }

    /// A column renamed by this plan, under the table's **pre-rename** name —
    /// which is how every base-side constraint spells it.
    pub fn rename_column(&mut self, from: ColumnRef, to: impl Into<ColumnName>) {
        self.columns.insert(from, to.into());
    }

    pub fn is_empty(&self) -> bool {
        self.tables.is_empty() && self.columns.is_empty()
    }

    /// The name this plan leaves the table under, or the one it was given.
    pub fn table(&self, t: &TableName) -> TableName {
        self.tables.get(t).unwrap_or(t).clone()
    }

    /// The name this plan leaves the column under.
    pub fn column(&self, table: &TableName, name: &ColumnName) -> ColumnName {
        self.columns
            .get(&ColumnRef::new(table.clone(), name))
            .cloned()
            .unwrap_or_else(|| name.clone())
    }

    /// The table with every constraint the engine carries through a rename
    /// spelled as this plan leaves it.
    ///
    /// A check constraint's expression and a filtered index's predicate are
    /// **not** rewritten. They are opaque text this tool never parses, and the
    /// engine refuses `sp_rename` on a column either of them names at all
    /// (15336 for the check, 5074 with 4922 behind it for the index,
    /// measured), so the drop and re-add such a rename forces is the only way
    /// it can happen — not a spelling to be reconciled away.
    ///
    /// `name` is the table's **pre-rename** name, because that is what the
    /// column map is keyed by.
    pub fn apply<'a>(&self, table: &'a Table, name: &TableName) -> Cow<'a, Table> {
        if self.is_empty() {
            return Cow::Borrowed(table);
        }
        let mut t = table.clone();
        name_slots::table_slots(name, &mut t, Set::Carried, &mut Carry(self));
        Cow::Owned(t)
    }

    /// [`Renames::apply`], and the table's columns re-keyed by their new names
    /// too, in the order they stand: the table as the plan leaves it (DEC-3544.9).
    pub fn leaving<'a>(&self, table: &'a Table, name: &TableName) -> Cow<'a, Table> {
        let mut t = self.apply(table, name);
        if !self.columns.keys().any(|c| &c.table == name) {
            return t;
        }
        let columns = std::mem::take(&mut t.to_mut().columns);
        t.to_mut().columns = columns
            .into_iter()
            .map(|(column, definition)| (self.column(name, &column), definition))
            .collect();
        t
    }
}

/// A plan's renames as answers to the walk: a name moves when the plan moves
/// it, and for no other reason.
struct Carry<'r>(&'r Renames);

impl Follow for Carry<'_> {
    fn table(&mut self, _: Slot<'_>, name: &TableName) -> Option<TableName> {
        self.0.tables.get(name).cloned()
    }

    fn column(&mut self, _: Slot<'_>, table: &TableName, name: &ColumnName) -> Option<ColumnName> {
        self.0
            .columns
            .get(&ColumnRef::new(table.clone(), name))
            .cloned()
    }

    // The set the engine carries holds no role.
    fn role(&mut self, _: Slot<'_>, _: &RoleName) -> Option<RoleName> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema::{ForeignKey, Index, IndexColumn, PrimaryKey, UniqueConstraint};

    fn t(s: &str) -> TableName {
        s.parse().unwrap()
    }

    fn sample() -> Table {
        let mut table = Table {
            primary_key: Some(PrimaryKey {
                name: None,
                columns: vec!["id".into()],
                storage_parameters: Default::default(),
                filegroup: None,
            }),
            ..Default::default()
        };
        table.unique.insert(
            "uq".into(),
            UniqueConstraint {
                columns: vec!["tag".into()],
                storage_parameters: Default::default(),
                filegroup: None,
            },
        );
        table.indexes.insert(
            "ix".into(),
            Index {
                columns: vec![IndexColumn {
                    key: crate::IndexKey::Column("tag".into()),
                    descending: false,
                    opclass: None,
                    collation: None,
                    opclass_parameters: Default::default(),
                }],
                include: vec!["note".into()],
                unique: false,
                filter: Some("[tag] IS NOT NULL".into()),
                method: Default::default(),
                storage_parameters: Default::default(),
                filegroup: None,
            },
        );
        table.foreign_keys.insert(
            "fk".into(),
            ForeignKey {
                columns: vec!["pid".into()],
                references_table: t("dbo.parent"),
                references_columns: vec!["id".into()],
                on_delete: Default::default(),
                on_update: Default::default(),
            },
        );
        table
    }

    #[test]
    fn an_empty_map_borrows_the_table_it_was_given() {
        let table = sample();
        let out = Renames::default().apply(&table, &t("dbo.t"));
        assert!(matches!(out, Cow::Borrowed(_)));
    }

    #[test]
    fn every_carried_part_is_spelled_as_the_plan_leaves_it() {
        let mut r = Renames::default();
        r.rename_column(ColumnRef::new(t("dbo.t"), "id"), "row_id");
        r.rename_column(ColumnRef::new(t("dbo.t"), "tag"), "label");
        r.rename_column(ColumnRef::new(t("dbo.t"), "note"), "remark");
        r.rename_column(ColumnRef::new(t("dbo.parent"), "id"), "parent_id");
        r.rename_table(t("dbo.parent"), t("dbo.ancestor"));

        let table = sample();
        let out = r.apply(&table, &t("dbo.t"));
        assert_eq!(
            out.primary_key.as_ref().unwrap().columns,
            [crate::ColumnName::from("row_id")]
        );
        assert_eq!(out.unique["uq"].columns, [crate::ColumnName::from("label")]);
        assert_eq!(
            out.indexes["ix"].columns[0]
                .key
                .column()
                .map(crate::ColumnName::raw),
            Some("label")
        );
        assert_eq!(
            out.indexes["ix"].include,
            [crate::ColumnName::from("remark")]
        );
        assert_eq!(out.foreign_keys["fk"].references_table, t("dbo.ancestor"));
        assert_eq!(
            out.foreign_keys["fk"].references_columns,
            [crate::ColumnName::from("parent_id")]
        );
    }

    /// A parent's key and a partition's own column entries follow its
    /// parent's column renames (#1687); another table's column renamed under
    /// the same spelling does not move them.
    #[test]
    fn a_partition_key_and_a_partitions_own_columns_follow_the_parents_renames() {
        let mut r = Renames::default();
        r.rename_column(ColumnRef::new(t("app.ev"), "ts"), "at");
        r.rename_column(ColumnRef::new(t("app.ev"), "m"), "m2");
        r.rename_column(ColumnRef::new(t("app.other"), "n"), "n2");
        let parent = Table {
            partition_by: Some(crate::PartitionBy {
                external: false,
                columns: vec!["ts".into()],
                strategy: Default::default(),
            }),
            ..Default::default()
        };
        assert_eq!(
            r.apply(&parent, &t("app.ev"))
                .partition_by
                .as_ref()
                .unwrap()
                .columns,
            [crate::ColumnName::from("at")]
        );
        let own = |not_null| crate::PartitionColumn {
            default: None,
            not_null,
        };
        let partition = Table {
            partition_of: Some(crate::PartitionOf {
                parent: t("app.ev"),
                bound: crate::PartitionBound::Default,
                columns: [("m".into(), own(true)), ("n".into(), own(true))]
                    .into_iter()
                    .collect(),
            }),
            ..Default::default()
        };
        let out = r.apply(&partition, &t("app.ev_rest"));
        let keys: Vec<&str> = out
            .partition_of
            .as_ref()
            .unwrap()
            .columns
            .keys()
            .map(crate::ColumnName::raw)
            .collect();
        assert_eq!(keys, ["m2", "n"]);
        // Its own index's key and `INCLUDE` columns too (#1692 review).
        let mut indexed = partition.clone();
        indexed.indexes.insert(
            "ev_rest_m".into(),
            crate::schema::Index {
                columns: vec![crate::schema::IndexColumn {
                    key: crate::IndexKey::Column("m".into()),
                    descending: false,
                    opclass: None,
                    collation: None,
                    opclass_parameters: Default::default(),
                }],
                include: vec!["n".into(), "ts".into()],
                unique: false,
                filter: None,
                method: Default::default(),
                storage_parameters: Default::default(),
                filegroup: None,
            },
        );
        let out = r.apply(&indexed, &t("app.ev_rest"));
        let index = &out.indexes["ev_rest_m"];
        assert_eq!(
            index.columns[0].key.column().map(crate::ColumnName::raw),
            Some("m2")
        );
        assert_eq!(
            index.include,
            [crate::ColumnName::from("n"), crate::ColumnName::from("at")]
        );
    }

    /// The negative case, and the one that matters: a filtered index's
    /// predicate is left exactly as it was, because the engine will not
    /// perform a rename it names and the drop-and-add is therefore real.
    #[test]
    fn a_filter_predicate_is_never_rewritten() {
        let mut r = Renames::default();
        r.rename_column(ColumnRef::new(t("dbo.t"), "tag"), "label");
        let table = sample();
        let out = r.apply(&table, &t("dbo.t"));
        assert_eq!(
            out.indexes["ix"].filter.as_deref(),
            Some("[tag] IS NOT NULL"),
            "the predicate is opaque text, and a rename it names is refused"
        );
    }

    /// The table as the plan leaves it holds a renamed column under its new
    /// name, in the place it stood, and every other column as it was (DEC-3544.9).
    #[test]
    fn the_columns_of_the_table_are_rekeyed_in_the_order_they_stand() {
        let mut table = sample();
        for name in ["id", "tag", "note"] {
            table
                .columns
                .insert(name.into(), crate::Column::new("int".parse().unwrap()));
        }
        let mut r = Renames::default();
        r.rename_column(ColumnRef::new(t("dbo.t"), "tag"), "label");
        // A column of another table by the same name is not this table's.
        r.rename_column(ColumnRef::new(t("dbo.other"), "note"), "remark");
        let out = r.leaving(&table, &t("dbo.t"));
        let names: Vec<&str> = out.columns.keys().map(|c| c.raw()).collect();
        assert_eq!(names, ["id", "label", "note"]);
        // Negative: the map that renames nothing of this table leaves it alone.
        let mut elsewhere = Renames::default();
        elsewhere.rename_column(ColumnRef::new(t("dbo.other"), "tag"), "label");
        let out = elsewhere.leaving(&table, &t("dbo.t"));
        assert_eq!(out.columns, table.columns);
    }

    /// A column of another table with the same name is not touched: the map is
    /// keyed by the whole [`ColumnRef`], not by the bare name.
    #[test]
    fn a_rename_on_one_table_does_not_reach_another() {
        let mut r = Renames::default();
        r.rename_column(ColumnRef::new(t("dbo.other"), "tag"), "label");
        let table = sample();
        let out = r.apply(&table, &t("dbo.t"));
        assert_eq!(out.unique["uq"].columns, [crate::ColumnName::from("tag")]);
    }
}
