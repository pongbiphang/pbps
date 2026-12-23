//! The structure of the desired state.
//!
//! # Two deliberate design constraints
//!
//! **Containers hold names; elements do not.** `Table` has no `name` field and
//! `Column` has no `name` field — the name is the key in the parent map. This
//! eliminates an entire class of bugs that cannot detect themselves: a map key
//! disagreeing with the name stored inside.
//!
//! **The model expresses state, never intent.** Transient annotations such as
//! `renamed_from` do not live here; `pbps-load` returns them separately. The
//! reason is that `Schema` must satisfy "two semantically identical schemas are
//! equal", which both diff and drift detection are built on. Mixing in one-shot
//! intent would make the same state compare unequal depending on whether an
//! annotation happened to be present.

use crate::{ColumnName, ObjectLocalName};
use schemars::JsonSchema;
use std::collections::{BTreeMap, BTreeSet};

use indexmap::IndexMap;

use crate::data::TableData;
use crate::module::{Module, ModuleId};
use crate::name::TableName;
use crate::types::ColumnType;

/// The complete desired state of a project.
#[derive(
    Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize, JsonSchema,
)]
#[serde(deny_unknown_fields)]
pub struct Schema {
    pub tables: BTreeMap<TableName, Table>,

    /// Shared declared enums and domains (DEC-1635.1).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub types: BTreeMap<crate::TypeRef, crate::ManagedType>,

    /// The `description` of the types above and of their domain checks (#2729,
    /// DEC-2729.4). Beside the definitions: definition equality decides a type's
    /// rebuild, and a comment never must.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub type_descriptions: BTreeMap<crate::TypeRef, TypeDescriptions>,

    /// Text search configurations and dictionaries, in a namespace of their own
    /// (#2728, DEC-2728.1). Held and pulled; planning them arrives with a later part.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub search: BTreeMap<crate::SearchRef, crate::SearchObject>,

    /// Standalone sequences, keyed by their name in the relation namespace (#2721,
    /// DEC-2721.1). Held and pulled; planning them arrives with later parts. Their current
    /// value is in no field of this model.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub sequences: BTreeMap<crate::ObjectName, crate::Sequence>,

    /// Database-global PostgreSQL packages, pinned exactly (DEC-2447.1).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extensions: BTreeMap<ObjectLocalName, Extension>,

    /// Views, procedures, functions and triggers (ADR-0002).
    ///
    /// Keyed by [`ModuleId`], not by name: what identifies a module depends on
    /// its kind — a routine by its signature, a trigger by its table
    /// (ADR-0009 §1).
    ///
    /// They live in the same [`Schema`] as the tables because they are part of
    /// the desired state and of the drift comparison — but they carry no data,
    /// so they get none of the identity machinery and never appear in the ids
    /// file.
    ///
    /// Defaulted on read: every state snapshot and plan written before modules
    /// existed is a project with no modules, not a broken file.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub modules: BTreeMap<ModuleId, Module>,

    /// Database roles and what they are granted (ADR-0005).
    ///
    /// By name, like modules — but unlike modules they carry identity in the
    /// ids file, because dropping and recreating a role destroys its
    /// membership, which pbps does not manage and cannot restore.
    ///
    /// Defaulted on read: a snapshot written before roles existed describes an
    /// environment with no managed roles, not a broken file.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub roles: BTreeMap<crate::RoleName, crate::role::Role>,
}

/// Installed package state; the database-global name is the map key.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Extension {
    pub schema: String,
    pub version: String,
}

impl Schema {
    /// Puts a declared or pulled type into the schema with its descriptions.
    pub fn insert_type(
        &mut self,
        name: crate::TypeRef,
        definition: crate::ManagedType,
        descriptions: TypeDescriptions,
    ) {
        // Whatever an earlier type of this name held goes with it; `""` is a comment
        // and is kept, absent is none.
        if descriptions.is_empty() {
            self.type_descriptions.remove(&name);
        } else {
            self.type_descriptions.insert(name.clone(), descriptions);
        }
        self.types.insert(name, definition);
    }

    /// This schema without the comments of its objects (#2729). A comment is
    /// reconciled when a plan is made and held for the ones the plan writes; it is not
    /// part of the state a drift check compares, because an object with none declared has
    /// a comment nothing here manages, and one pbps did not set must not read as drift.
    pub fn clear_descriptions(&mut self) {
        for table in self.tables.values_mut() {
            table.description = None;
            table.part_descriptions = PartDescriptions::default();
            for column in table.columns.values_mut() {
                column.description = None;
            }
        }
        self.type_descriptions.clear();
    }

    /// Where this schema and `other` hold a different comment, one label for each, in the
    /// words a refusal uses (`table `app.t` comment`, `column `app.t.c` comment`, `type
    /// `app.d` check `ck` comment`). An empty text and none are the same comment.
    pub fn comment_differences(&self, other: &Schema) -> Vec<String> {
        let labelled = |schema: &Schema| {
            let mut out = BTreeMap::new();
            let mut put = |label: String, text: &crate::Text| {
                if !text.is_empty() {
                    out.insert(label, text.raw().to_owned());
                }
            };
            for (name, table) in &schema.tables {
                let at = name.shown();
                if let Some(text) = &table.description {
                    put(format!("table `{at}` comment"), text);
                }
                for (column, held) in &table.columns {
                    if let Some(text) = &held.description {
                        put(format!("column `{at}.{}` comment", column.shown()), text);
                    }
                }
                let parts = &table.part_descriptions;
                if let Some(text) = &parts.primary_key {
                    put(format!("table `{at}` primary key comment"), text);
                }
                for (kind, held) in [
                    ("unique constraint", &parts.unique),
                    ("foreign key", &parts.foreign_keys),
                    ("check", &parts.checks),
                    ("exclusion constraint", &parts.exclude),
                    ("index", &parts.indexes),
                ] {
                    for (part, text) in held {
                        put(format!("{kind} `{}` of `{at}` comment", part.shown()), text);
                    }
                }
            }
            for (name, held) in &schema.type_descriptions {
                if let Some(text) = &held.description {
                    put(format!("type `{}` comment", name.shown()), text);
                }
                for (check, text) in &held.checks {
                    put(
                        format!("type `{}` check `{}` comment", name.shown(), check.shown()),
                        text,
                    );
                }
            }
            out
        };
        let (here, there) = (labelled(self), labelled(other));
        let mut labels: Vec<_> = here.keys().chain(there.keys()).collect();
        labels.sort();
        labels.dedup();
        labels
            .into_iter()
            .filter(|label| here.get(*label) != there.get(*label))
            .cloned()
            .collect()
    }

    pub fn get(&self, name: &TableName) -> Option<&Table> {
        self.tables.get(name)
    }

    /// This schema with every column collation equal to `default` taken out
    /// (#1175).
    ///
    /// The catalog reads a column under its database's default collation as
    /// having none — an inherited default and the same name spelled out are
    /// identical there (DECISIONS 443) — so a declaration that names the
    /// target's default is compared as one that names nothing, or every
    /// connected plan would alter the column to what it already is. Only
    /// where the target's default is known: offline, the declaration stays as
    /// written and an emitted `COLLATE` says exactly what it means.
    pub fn without_collation(&self, default: &str) -> Schema {
        let default = Collation::new(default);
        let mut out = self.clone();
        for table in out.tables.values_mut() {
            for column in table.columns.values_mut() {
                if column.collation.as_ref() == Some(&default) {
                    column.collation = None;
                }
            }
        }
        out
    }

    /// Foreign keys whose two sides are declared under different collations
    /// (#1175). Measured on SQL Server 17.0, the engine refuses one (1757,
    /// "is not of same collation as referencing column"), so a plan with it
    /// fails at apply.
    ///
    /// `default_known` says whether this schema's absent collations have
    /// been resolved against a target ([`Schema::without_collation`]). Until
    /// they have, an absent collation facing a named one is not a problem: it
    /// is valid exactly when the named one is the target's default, which is
    /// not known offline — refusing it there refused a valid plan (#1247
    /// review). A connected plan asks again once the default is known.
    pub fn foreign_key_collation_problems(&self, default_known: bool) -> Vec<String> {
        let mut problems = Vec::new();
        for (name, table) in &self.tables {
            for (fk_name, fk) in &table.foreign_keys {
                let Some(parent) = self.tables.get(&fk.references_table) else {
                    continue;
                };
                for (local, referenced) in fk.columns.iter().zip(&fk.references_columns) {
                    let (Some(l), Some(r)) =
                        (table.columns.get(local), parent.columns.get(referenced))
                    else {
                        continue;
                    };
                    let undecided =
                        !default_known && (l.collation.is_none() != r.collation.is_none());
                    if l.collation != r.collation && !undecided {
                        let say = |c: &Option<Collation>| {
                            c.as_ref().map_or_else(
                                || "the database default".to_owned(),
                                |c| format!("`{}`", crate::escape::Escaped(c.as_str())),
                            )
                        };
                        problems.push(format!(
                            "{name}: foreign key `{fk_name}` joins `{local}` ({}) to {}.`{referenced}` \
                             ({}); both sides of a foreign key must declare the same collation",
                            say(&l.collation),
                            fk.references_table.shown(),
                            say(&r.collation),
                            name = name.shown(),
                            local = local.shown(),
                            referenced = referenced.shown(),
                            fk_name = fk_name.shown(),
                        ));
                    }
                }
            }
        }
        problems
    }
}

impl Table {
    /// The foreign keys of this table that reference a column the referenced table
    /// does not declare (#3348), as the sentences a dialect refuses them with. A
    /// key to a table the schema does not declare says nothing here: the project
    /// does not know its columns. A partition declares none of its own, so a key to
    /// one is held to its root's, as a table's columns are; a chain that cannot be
    /// followed (a missing parent, a cycle) is `check_partitions`'s to report. A
    /// computed column counts as declared. Names are compared as written, as the
    /// checks of a table's own key columns compare them.
    ///
    /// Only the referenced side: the local columns are the table's own, which the
    /// dialect's key checks hold to it.
    pub fn undeclared_foreign_key_references(&self, schema: &Schema) -> Vec<String> {
        let mut problems = Vec::new();
        for (fk_name, fk) in &self.foreign_keys {
            // The columns a table has are its own, or its root's when it is a
            // partition; a table the schema does not declare gives no chain.
            let Some(declared) =
                crate::partitions::ancestor_chain(&fk.references_table, &schema.tables)
                    .and_then(|chain| chain.last().map(|(_, table)| *table))
            else {
                continue;
            };
            let mut said = BTreeSet::new();
            for column in &fk.references_columns {
                if declared.columns.contains_key(column)
                    || declared.computed.contains_key(column)
                    || !said.insert(column)
                {
                    continue;
                }
                let held: Vec<String> = declared
                    .columns
                    .keys()
                    .chain(declared.computed.keys())
                    .map(|name| format!("`{}`", name.shown()))
                    .collect();
                problems.push(format!(
                    "foreign key `{}` references `{}` of `{}`, which that table does not \
                     declare; it declares {}",
                    fk_name.shown(),
                    column.shown(),
                    fk.references_table.shown(),
                    if held.is_empty() {
                        "no columns".to_owned()
                    } else {
                        held.join(", ")
                    },
                ));
            }
        }
        problems
    }

    /// Every part of this table a `description` can be written on, as the kind
    /// and name [`PartDescriptions`] keys it by (#2729): the primary key with no
    /// name, since a table has one and may leave it for the database to name.
    pub fn commented_parts(&self) -> impl Iterator<Item = (crate::Part, Option<&ObjectLocalName>)> {
        use crate::Part;
        let named = |part: Part| move |name| (part, Some(name));
        self.primary_key
            .iter()
            .map(|_| (Part::PrimaryKey, None))
            .chain(self.unique.keys().map(named(Part::Unique)))
            .chain(self.foreign_keys.keys().map(named(Part::ForeignKey)))
            .chain(self.checks.keys().map(named(Part::Check)))
            .chain(self.exclude.keys().map(named(Part::Exclusion)))
            .chain(self.indexes.keys().map(named(Part::Index)))
    }

    /// Disabled policies and FORCE without ENABLE are state too (DEC-1172.1).
    pub fn has_row_security(&self) -> bool {
        !self.row_security.is_default() || !self.row_policies.is_empty()
    }

    /// The columns whose `pg_attrdef` row this declaration holds an
    /// expression for: a column's default or generation expression, and a
    /// partition's own default on its parent's column (#1578). One list, so
    /// that every inventory of binding surfaces sees the same rows; a
    /// partition declares no column, and an inventory reading `columns`
    /// alone read its own defaults as nothing there.
    pub fn expression_columns(&self) -> impl Iterator<Item = &ColumnName> {
        self.columns
            .iter()
            .filter(|(_, c)| match c.value_source {
                ValueSource::Default(_) | ValueSource::Generated(_) => true,
                // A `serial`'s `nextval` is the engine's text, not one this
                // declaration holds (#1631).
                ValueSource::None | ValueSource::Identity(_) | ValueSource::Sequence(_) => false,
            })
            .map(|(name, _)| name)
            .chain(
                self.partition_of
                    .iter()
                    .flat_map(|of| &of.columns)
                    .filter(|(_, own)| own.default.is_some())
                    .map(|(name, _)| name),
            )
    }

    /// [`Self::expression_columns`] and the SQL Server computed columns: every
    /// column whose creation binds an expression, which is what an inventory
    /// of resolver surfaces counts (DEC-2143.2). A computed column binds the
    /// functions and columns it reads when it is created, as a default does.
    /// It is a separate list because the ordering reads `expression_columns`
    /// as the columns that hold a default row, which a computed column does not.
    pub fn binding_columns(&self) -> impl Iterator<Item = &ColumnName> {
        self.expression_columns().chain(self.computed.keys())
    }

    /// The table's index surfaces, each with the texts the engine resolves
    /// names in: every index, and every exclusion constraint, whose index is a
    /// surface of the constraint's name (DEC-3127.1), that holds an expression
    /// key or a filter the engine binds. One that holds neither binds nothing
    /// its declaration wrote and is no surface.
    ///
    /// What the resolver requires, covers, seals and reads texts from asks
    /// here, so none of them can count the indexes alone (DEC-3154.1).
    pub fn binding_indexes(
        &self,
        filter_binds: bool,
    ) -> impl Iterator<Item = (&ObjectLocalName, Vec<&str>)> {
        let indexes = self.indexes.iter().map(move |(name, index)| {
            let texts = index.expression_texts_when(filter_binds);
            (name, texts.collect::<Vec<_>>())
        });
        // An engine with exclusion constraints binds their predicates.
        let exclusions = self
            .exclude
            .iter()
            .map(|(name, exclusion)| (name, exclusion.expression_texts().collect()));
        indexes
            .chain(exclusions)
            .filter(|(_, texts)| !texts.is_empty())
    }

    /// Reused declared names across this table's constraint kinds.
    ///
    /// Separate maps cannot enforce this shared rule. Indexes are excluded:
    /// CHECK/FK names may match an ordinary index, while key-backed index
    /// collisions and any wider namespace belong to the dialect (decision 459).
    /// An unnamed primary key has no declared name to compare.
    pub fn constraint_name_conflicts(&self) -> Vec<String> {
        let primary = self.primary_key.as_ref().and_then(|pk| pk.name.as_ref());
        let names = primary
            .into_iter()
            .map(|name| (name, "primary key"))
            .chain(self.unique.keys().map(|name| (name, "unique constraint")))
            .chain(self.foreign_keys.keys().map(|name| (name, "foreign key")))
            .chain(self.checks.keys().map(|name| (name, "check constraint")))
            .chain(
                self.exclude
                    .keys()
                    .map(|name| (name, "exclusion constraint")),
            );
        let mut seen = BTreeMap::new();
        let mut problems = Vec::new();
        for (name, kind) in names {
            match seen.entry(name) {
                std::collections::btree_map::Entry::Vacant(entry) => { entry.insert(kind); }
                std::collections::btree_map::Entry::Occupied(entry) => problems.push(format!(
                    "{} and {kind} are both named `{name}`; constraint names must be distinct within a table",
                    entry.get(),
                    name = name.shown(),
                )),
            }
        }
        problems
    }

    /// Whether the primary key's index is the clustered one: the default
    /// layout, where the table has a key at all.
    pub fn primary_key_is_clustered(&self) -> bool {
        self.primary_key.is_some() && self.clustered.is_none()
    }

    /// Whether the UNIQUE constraint `name`'s index is the clustered one.
    pub fn unique_is_clustered(&self, name: &str) -> bool {
        matches!(&self.clustered, Some(Clustered::Unique(n)) if n.raw() == name)
    }

    /// Whether the index `name` is the clustered one.
    pub fn index_is_clustered(&self, name: &str) -> bool {
        matches!(&self.clustered, Some(Clustered::Index(n)) if n.raw() == name)
    }

    /// Why this table's [`Table::storage_parameters`] cannot be what they
    /// say: a name outside the closed list, or a value not in its canonical
    /// spelling, which a loaded declaration always is and a hand-edited
    /// state or plan may not be (#1441).
    pub fn storage_parameter_problems(&self) -> Vec<String> {
        let check = |what: &str,
                     parameters: &BTreeMap<String, String>,
                     canonical: &dyn Fn(&str, &str) -> Result<String, String>| {
            parameters
                .iter()
                .filter_map(|(name, value)| match canonical(name, value) {
                    Ok(spelled) if spelled == *value => None,
                    Ok(spelled) => Some(format!(
                        "{what}storage parameter `{name}` is `{value}`, which is spelled `{spelled}`",
                        name = crate::escape::Escaped(name),
                        value = crate::escape::Escaped(value),
                        spelled = crate::escape::Escaped(&spelled),
                    )),
                    Err(why) => Some(format!("{what}{why}")),
                })
                .collect::<Vec<_>>()
        };
        // The index's own, by its method (#1442); a key's and a unique
        // constraint's index is a B-tree.
        let btree = |n: &str, v: &str| crate::storage::canonical_index(IndexMethod::Btree, n, v);
        let mut found = check("", &self.storage_parameters, &|n, v| {
            crate::storage::canonical(n, v)
        });
        if let Some(pk) = &self.primary_key {
            found.extend(check("primary key: ", &pk.storage_parameters, &btree));
        }
        for (name, unique) in &self.unique {
            found.extend(check(
                &format!("unique constraint `{name}`: ", name = name.shown(),),
                &unique.storage_parameters,
                &btree,
            ));
        }
        for (name, index) in &self.indexes {
            let method = index.method;
            found.extend(check(
                &format!("index `{name}`: ", name = name.shown(),),
                &index.storage_parameters,
                &|n, v| crate::storage::canonical_index(method, n, v),
            ));
        }
        found
    }

    /// Why this table's [`Table::replica_identity`] cannot be what it says:
    /// PostgreSQL takes as the identity only the index of a key, a unique
    /// constraint, or a unique index that is not partial, over columns that
    /// are all NOT NULL (measured on 16 and 18, #1444).
    pub fn replica_identity_problems(&self) -> Vec<String> {
        let nullable = |columns: &[ColumnName]| -> Vec<ColumnName> {
            columns
                .iter()
                .filter(|c| self.columns.get(*c).is_some_and(|col| col.nullable))
                .cloned()
                .collect()
        };
        let over = |what: String, columns: &[ColumnName]| -> Vec<String> {
            let open = nullable(columns);
            if open.is_empty() {
                Vec::new()
            } else {
                vec![format!(
                    "`replica_identity` names {what}, over nullable column(s) `{}`, which \
                     PostgreSQL does not take as a replica identity; declare them NOT NULL",
                    open.iter()
                        .map(|n| n.shown().to_string())
                        .collect::<Vec<_>>()
                        .join("`, `")
                )]
            }
        };
        match &self.replica_identity {
            None | Some(ReplicaIdentity::Full | ReplicaIdentity::Nothing) => Vec::new(),
            Some(ReplicaIdentity::PrimaryKey) if self.primary_key.is_none() => vec![
                "`replica_identity: primary_key` on a table with no primary key names nothing"
                    .to_owned(),
            ],
            Some(ReplicaIdentity::PrimaryKey) => Vec::new(),
            Some(ReplicaIdentity::Unique(n)) => match self.unique.get(n) {
                None => vec![format!(
                    "`replica_identity` names unique constraint `{n}`, which this table does not \
                     declare",
                    n = n.shown(),
                )],
                Some(u) => over(
                    format!("unique constraint `{n}`", n = n.shown(),),
                    &u.columns,
                ),
            },
            Some(ReplicaIdentity::Index(n)) => match self.indexes.get(n) {
                None => vec![format!(
                    "`replica_identity` names index `{n}`, which this table does not declare",
                    n = n.shown(),
                )],
                Some(ix) if !ix.unique || ix.filter.is_some() => vec![format!(
                    "`replica_identity` names index `{n}`, which is not unique or is partial; \
                     PostgreSQL takes only a unique, non-partial index",
                    n = n.shown(),
                )],
                Some(ix) => match ix.column_keys() {
                    None => vec![format!(
                        "`replica_identity` names index `{n}`, which holds an expression; \
                         PostgreSQL takes only an index over plain columns",
                        n = n.shown(),
                    )],
                    Some(columns) => over(format!("index `{n}`", n = n.shown(),), &columns),
                },
            },
        }
    }

    /// Why this table's [`Table::clustered`] cannot be what it says.
    ///
    /// Structural, so every dialect asks it, as it asks
    /// [`Table::constraint_name_conflicts`]. A dialect with no clustered
    /// index at all refuses the field outright on top of this.
    pub fn clustered_problems(&self) -> Vec<String> {
        match &self.clustered {
            None => Vec::new(),
            Some(Clustered::Heap) if self.primary_key.is_none() => vec![
                "`clustered: heap` on a table with no primary key says nothing: without a \
                 key the table is a heap already; remove the line"
                    .to_owned(),
            ],
            Some(Clustered::Heap) => Vec::new(),
            Some(Clustered::Unique(n)) if !self.unique.contains_key(n) => vec![format!(
                "`clustered` names unique constraint `{n}`, which this table does not declare",
                n = n.shown(),
            )],
            Some(Clustered::Index(n)) if !self.indexes.contains_key(n) => vec![format!(
                "`clustered` names index `{n}`, which this table does not declare",
                n = n.shown(),
            )],
            Some(Clustered::Unique(_) | Clustered::Index(_)) => Vec::new(),
        }
    }

    /// The single column a declared row is keyed by, where this table has one.
    ///
    /// `None` is not "no key": it is a primary key that is absent or composite,
    /// which a `data:` block cannot be written against at all — the differ
    /// refuses it (`DataWithoutKey`) rather than emitting anything.
    pub fn data_key_column(&self) -> Option<&ColumnName> {
        match &self.primary_key {
            Some(pk) if pk.columns.len() == 1 => Some(&pk.columns[0]),
            _ => None,
        }
    }

    /// The columns a declared row can hold a value in: every one but the
    /// column its key lives in, the engine's own `IDENTITY`s and a period's
    /// columns.
    ///
    /// The key is the map key of the row, not a cell in it, and a non-key
    /// `IDENTITY` is the engine's — never written by a row and never read back
    /// (DECISIONS 94). So neither is a cell that can differ, and a table with
    /// none of these can never produce an `UPDATE`: the differ builds one only
    /// from columns that pass this filter and emits it only if the result is
    /// non-empty.
    ///
    /// One spelling, because it is asked from two sides. The differ asks which
    /// cells to compare; `doctor` asks whether an `UPDATE` is possible at all,
    /// and demanding the permission for a table that can never emit one would
    /// report a gap against an account that can run every statement this
    /// declaration can produce.
    pub fn row_columns<'a>(
        &'a self,
        key_column: &'a str,
    ) -> impl Iterator<Item = (&'a ColumnName, &'a Column)> {
        self.columns
            .iter()
            .filter(move |(c, spec)| {
                c.raw() != key_column
                    && !(match spec.value_source {
                        // A `serial` is the engine's to number, as an
                        // identity is (#1631).
                        crate::ValueSource::Identity(_)
                        | crate::ValueSource::Sequence(_)
                        | crate::ValueSource::Generated(_) => true,
                        crate::ValueSource::None | crate::ValueSource::Default(_) => false,
                    })
            })
            // The engine writes a period's columns on every change (#1176).
            .filter(move |(c, _)| {
                !self
                    .system_time
                    .as_ref()
                    .is_some_and(|p| p.is_period_column(c.raw()))
            })
    }
}

#[derive(
    Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize, JsonSchema,
)]
#[serde(deny_unknown_fields)]
pub struct Table {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<crate::Text>,

    /// The `description` of the table's parts that can hold a comment
    /// (#2729, DEC-2729.2).
    #[serde(default, skip_serializing_if = "PartDescriptions::is_empty")]
    pub part_descriptions: PartDescriptions,

    /// An `IndexMap` preserves declaration order, which decides the column
    /// layout of `CREATE TABLE`. Equality ignores order, so reordering is never
    /// mistaken for a schema change — and neither is it by
    /// [`state_checksum`](crate::state_checksum), which sorts these keys before
    /// hashing them for that reason (DECISIONS 238).
    pub columns: IndexMap<ColumnName, Column>,

    /// SQL Server computed columns (#1174): a name, an expression, and
    /// whether the value is stored. Not [`Column`]s. The engine infers their
    /// type and nullability, so there is none to declare or compare, and no
    /// reference row can write one, so they are not among
    /// [`row_columns`](Table::row_columns). A separate map rather than a
    /// kind of column, so that neither can hold what only the other has.
    ///
    /// Ordered by name: a computed column is created at the end of its table
    /// (an expression change re-adds it there, measured on 17.0), so no
    /// declared order could be kept.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub computed: BTreeMap<ColumnName, ComputedColumn>,

    /// The SQL Server filegroup that holds the table's rows, its heap or its
    /// clustered index (#2813, DEC-2813.1). Absent is the database's default
    /// filegroup. It must exist beforehand: pbps neither creates nor drops
    /// one, since that takes files and server paths. A nonclustered key or
    /// index that declares none sits where its table does, which is the
    /// engine's own rule.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filegroup: Option<Filegroup>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub primary_key: Option<PrimaryKey>,

    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub unique: BTreeMap<ObjectLocalName, UniqueConstraint>,

    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub foreign_keys: BTreeMap<ObjectLocalName, ForeignKey>,

    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub checks: BTreeMap<ObjectLocalName, CheckConstraint>,

    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub indexes: BTreeMap<ObjectLocalName, Index>,

    /// PostgreSQL exclusion constraints (#2448, DEC-2448.3), by name. A
    /// constraint and not an index: it owns its backing index, which is never
    /// declared beside it. Empty is what every table recorded before the field
    /// existed truthfully has.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub exclude: BTreeMap<ObjectLocalName, ExclusionConstraint>,

    /// Which index holds the table's rows, where that is not the default
    /// (SQL Server's clustered index, #1178).
    ///
    /// `None` is the default layout, and it is a reading rather than a gap:
    /// the primary key is clustered, and a table without one is a heap. That
    /// is what the engine does with a key that spells neither keyword on a
    /// table with no clustered index, so it is what every table pbps created
    /// before this field existed has — which is why a snapshot or plan
    /// without the field reads as `None` and is not refused.
    ///
    /// One selector for the whole table, not a flag on each key and index:
    /// a table has at most one clustered index, and a selector cannot name
    /// two, where two flags could both say yes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clustered: Option<Clustered>,

    /// What a PostgreSQL table's logical-replication change records carry
    /// to identify an old row, where that is not the default (#1444).
    ///
    /// `None` is `REPLICA IDENTITY DEFAULT`: the primary key, or nothing
    /// without one. A reading, not a gap: until this field existed a table
    /// with any other identity was left out of the pull as a limitation, so
    /// every table pbps recorded had the default, and a state or plan
    /// without the field reads as `None` truthfully.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replica_identity: Option<ReplicaIdentity>,

    /// A PostgreSQL table's heap storage parameters (#1441), by name, each
    /// in its canonical spelling ([`crate::storage::canonical`]): the
    /// engine keeps whatever spelling it was given, and several read as one
    /// value. Empty is every parameter at its default, which is what an
    /// older reader recorded for every table: it did not read them.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub storage_parameters: BTreeMap<String, String>,

    /// A PostgreSQL `UNLOGGED` table (#1443): its writes skip the
    /// write-ahead log, so a crash or an unclean shutdown empties it and a
    /// standby never has its rows. `false`, the default, is a permanent
    /// table, which every table an older reader recorded was: it left an
    /// unlogged one out as a limitation.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unlogged: bool,

    /// PostgreSQL's independent ENABLE and FORCE flags (DEC-1172.1).
    /// Older readers excluded every table with either flag or a policy, so
    /// absent fields truthfully mean disabled security and no policies.
    #[serde(default, skip_serializing_if = "RowSecurity::is_default")]
    pub row_security: RowSecurity,

    /// Policies have their own table-local namespace and no data identity.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub row_policies: BTreeMap<String, RowPolicy>,

    /// SQL Server's `PERIOD FOR SYSTEM_TIME` and system versioning (#1176,
    /// DEC-1176.1). `None` is an ordinary table, which every table an older
    /// reader recorded was: it left a temporal one out as a limitation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_time: Option<SystemTime>,

    /// A PostgreSQL RANGE-partitioned parent's key, by column (#1170,
    /// DEC-1170.1). `None` is an ordinary table, which every table an older
    /// reader recorded was: it left a partitioned one out as a limitation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub partition_by: Option<PartitionBy>,

    /// This table is a partition of another, with its bound (#1170). Its
    /// columns and keys are its parent's, which the engine gives it, with
    /// clones of the parent's indexes, checks and foreign keys; what it holds
    /// of its own beside them is its checks, indexes (#1577), foreign keys
    /// (#1632), column defaults and NOT NULLs (#1578), persistence and storage
    /// parameters (#1580).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub partition_of: Option<PartitionOf>,

    /// Declared reference data (ADR-0004).
    ///
    /// `None` — the overwhelmingly common case — is the opt-in switch being
    /// off: pbps touches no row of a table that does not declare one. It lives
    /// inside [`Table`] rather than beside the model because rows are desired
    /// state that the database shows, so `==` must see them.
    ///
    /// Defaulted on read: every snapshot and plan written before `data:`
    /// existed describes a table that declares no rows, not a broken file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<TableData>,
}

/// The `description` of a declared type and of its domain checks (#2729). An
/// absent text is a comment nothing here manages, and `""` is no comment, as for a
/// table's own.
#[derive(
    Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize, JsonSchema,
)]
#[serde(deny_unknown_fields)]
pub struct TypeDescriptions {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<crate::Text>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub checks: BTreeMap<ObjectLocalName, crate::Text>,
}

impl TypeDescriptions {
    pub fn is_empty(&self) -> bool {
        self.description.is_none() && self.checks.is_empty()
    }
}

/// The `description` of a table's parts (#2729, DEC-2729.2), beside their
/// definitions and not in them: whether a definition changed is what decides a
/// rebuild, and a comment never must. `""` is managed as no comment, and an
/// absent entry is a comment nothing here manages, as for a table's own.
///
/// A part is named by its [`crate::Part`] and, where the kind has many to a
/// table, its name. The primary key has one slot and is named by no name, so a
/// key declared with a name and one left to the database are keyed alike. A
/// constraint's text is the constraint's comment, never its backing index's.
#[derive(
    Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize, JsonSchema,
)]
#[serde(deny_unknown_fields)]
pub struct PartDescriptions {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub primary_key: Option<crate::Text>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub unique: BTreeMap<ObjectLocalName, crate::Text>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub foreign_keys: BTreeMap<ObjectLocalName, crate::Text>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub checks: BTreeMap<ObjectLocalName, crate::Text>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub exclude: BTreeMap<ObjectLocalName, crate::Text>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub indexes: BTreeMap<ObjectLocalName, crate::Text>,
}

impl PartDescriptions {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// The description of the part of kind `part` named `name`; the primary key
    /// takes no name. A computed column and a policy hold no comment.
    pub fn get(&self, part: crate::Part, name: Option<&ObjectLocalName>) -> Option<&crate::Text> {
        match part {
            crate::Part::PrimaryKey => self.primary_key.as_ref(),
            crate::Part::Unique => self.unique.get(name?),
            crate::Part::ForeignKey => self.foreign_keys.get(name?),
            crate::Part::Check => self.checks.get(name?),
            crate::Part::Exclusion => self.exclude.get(name?),
            crate::Part::Index => self.indexes.get(name?),
            crate::Part::Computed | crate::Part::Policy => None,
        }
    }

    /// Records `text` for a part; nothing for a kind that holds no comment.
    pub fn set(&mut self, part: crate::Part, name: Option<&ObjectLocalName>, text: crate::Text) {
        let map = match part {
            crate::Part::PrimaryKey => {
                self.primary_key = Some(text);
                return;
            }
            crate::Part::Unique => &mut self.unique,
            crate::Part::ForeignKey => &mut self.foreign_keys,
            crate::Part::Check => &mut self.checks,
            crate::Part::Exclusion => &mut self.exclude,
            crate::Part::Index => &mut self.indexes,
            crate::Part::Computed | crate::Part::Policy => return,
        };
        if let Some(name) = name {
            map.insert(name.clone(), text);
        }
    }

    /// Every description held, as the part it is on.
    pub fn iter(
        &self,
    ) -> impl Iterator<Item = (crate::Part, Option<&ObjectLocalName>, &crate::Text)> {
        use crate::Part;
        let named = [
            (Part::Unique, &self.unique),
            (Part::ForeignKey, &self.foreign_keys),
            (Part::Check, &self.checks),
            (Part::Exclusion, &self.exclude),
            (Part::Index, &self.indexes),
        ];
        self.primary_key
            .iter()
            .map(|t| (Part::PrimaryKey, None, t))
            .chain(
                named
                    .into_iter()
                    .flat_map(|(part, map)| map.iter().map(move |(n, t)| (part, Some(n), t))),
            )
    }
}

/// FORCE is meaningful state even while row security is disabled.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize, JsonSchema,
)]
#[serde(deny_unknown_fields)]
pub struct RowSecurity {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub forced: bool,
}

impl RowSecurity {
    pub fn is_default(&self) -> bool {
        !self.enabled && !self.forced
    }
}

/// A policy's name belongs to its table's map, not its definition.
#[derive(
    Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize, JsonSchema,
)]
#[serde(deny_unknown_fields)]
pub struct RowPolicy {
    #[serde(default)]
    pub command: PolicyCommand,
    #[serde(default)]
    pub restrictive: bool,
    #[serde(default)]
    pub to: PolicyRoles,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub using: Option<crate::Text>,
    /// None must never be manufactured from USING: the catalog distinguishes
    /// omission from an explicitly equal expression (DEC-1172.1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub with_check: Option<crate::Text>,
}

impl RowPolicy {
    /// A freshly written predicate is held to presence: PostgreSQL deparses
    /// its text. Untouched policies still use exact equality (SPEC §7.6).
    pub fn agrees_when_written(&self, now: &Self) -> bool {
        self.command == now.command
            && self.restrictive == now.restrictive
            && self.to == now.to
            && self.using.is_some() == now.using.is_some()
            && self.with_check.is_some() == now.with_check.is_some()
    }

    /// Shared by YAML conversion and validation of programmatically built state.
    pub fn problems(&self) -> Vec<String> {
        let mut problems = Vec::new();
        if self.with_check.is_some()
            && matches!(self.command, PolicyCommand::Select | PolicyCommand::Delete)
        {
            problems.push("WITH CHECK cannot be applied to SELECT or DELETE".to_owned());
        }
        if self.using.is_some() && self.command == PolicyCommand::Insert {
            problems.push("only WITH CHECK expression allowed for INSERT".to_owned());
        }
        if let PolicyRoles::Roles(roles) = &self.to {
            if roles.is_empty() {
                problems
                    .push("`to` must name at least one role, or be the scalar `public`".to_owned());
            }
            for role in roles {
                match role.raw() {
                    // PostgreSQL otherwise discards the named roles beside
                    // PUBLIC. Uppercase "PUBLIC" is a distinct legal role.
                    "public" => problems.push(
                        "`public` cannot appear in a role list; use the scalar `to: public`"
                            .to_owned(),
                    ),
                    "current_user" | "session_user" | "current_role" => problems.push(format!(
                        "`{role}` is a session-dependent target; name a role explicitly",
                        role = role.shown()
                    )),
                    _ => {}
                }
            }
        }
        problems
    }
}

#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum PolicyCommand {
    #[default]
    All,
    Select,
    Insert,
    Update,
    Delete,
}

impl PolicyCommand {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Select => "select",
            Self::Insert => "insert",
            Self::Update => "update",
            Self::Delete => "delete",
        }
    }
}

/// PUBLIC is a target, never a sentinel role name (ADR-0010 §5).
#[derive(
    Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum PolicyRoles {
    #[default]
    Public,
    Roles(BTreeSet<crate::RoleName>),
}

/// `PARTITION BY RANGE | LIST | HASH (…)` over plain columns (#1170,
/// #1632).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PartitionBy {
    /// How rows are routed to partitions. `RANGE` is written as nothing, so
    /// every file, snapshot and plan from before #1632 reads as it was.
    #[serde(default, skip_serializing_if = "PartitionStrategy::is_range")]
    pub strategy: PartitionStrategy,
    /// The key's columns, in order.
    pub columns: Vec<ColumnName>,
    /// Its partitions are another tool's to create and drop: pg_partman, a
    /// scheduled job (#1533, DEC-1533.1). pbps manages the parent alone,
    /// declares no partition, and holds each it finds only as the parent
    /// makes it. Declared as `partitions: external`; the catalog cannot say
    /// it, so a live read leaves it `false` and the managed scope sets it
    /// from what is compared against.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub external: bool,
}

/// How a partitioned table routes rows (#1632, DEC-1632.1).
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum PartitionStrategy {
    /// By ranges of the key, with an optional DEFAULT partition.
    #[default]
    Range,
    /// By lists of the key's values, one key column, with an optional
    /// DEFAULT partition.
    List,
    /// By the key's hash, modulus and remainder; never a DEFAULT partition.
    Hash,
}

impl PartitionStrategy {
    pub fn is_range(&self) -> bool {
        *self == PartitionStrategy::Range
    }

    /// The keyword `PARTITION BY` and the catalog's key text use.
    pub fn keyword(self) -> &'static str {
        match self {
            PartitionStrategy::Range => "RANGE",
            PartitionStrategy::List => "LIST",
            PartitionStrategy::Hash => "HASH",
        }
    }
}

/// A partition's parent and the rows it takes (#1170).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PartitionOf {
    pub parent: TableName,
    pub bound: PartitionBound,
    /// What the partition holds of its parent's columns otherwise than its
    /// parent does, by column: a default of its own, or a NOT NULL the
    /// parent's column does not have (#1578). Here and not in the table's
    /// `columns`, which a partition never has: its columns, types included,
    /// are its parent's, and only a partition can hold one of these.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub columns: BTreeMap<ColumnName, PartitionColumn>,
}

/// One column's own default and NOT NULL on a partition (#1578). Each is an
/// override of what the parent's column has, so neither repeats the parent's:
/// `None` and `false` are the parent's.
#[derive(
    Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize, JsonSchema,
)]
#[serde(deny_unknown_fields)]
pub struct PartitionColumn {
    /// The partition's own default, where it differs from the parent's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<String>,
    /// NOT NULL on the partition where the parent's column is nullable.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub not_null: bool,
}

/// What a partition takes: every row no other partition does, a range from
/// one key value (inclusive) to another (exclusive), one datum per key
/// column, a list of the key's values, or the rows whose key hashes to a
/// remainder of a modulus (#1632).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PartitionBound {
    Default,
    Range {
        from: Vec<BoundDatum>,
        to: Vec<BoundDatum>,
    },
    /// `FOR VALUES IN (…)`. A set: the engine keeps the order written and
    /// drops a repeated value (measured on 16 and 18), and neither changes
    /// which rows the partition takes, so two lists of the same values are
    /// one bound however they are written (#1632 review).
    List {
        values: std::collections::BTreeSet<ListDatum>,
    },
    /// `FOR VALUES WITH (MODULUS m, REMAINDER r)`.
    Hash {
        modulus: u32,
        remainder: u32,
    },
}

impl PartitionBound {
    /// The strategy a bound of this kind belongs to; `None` for DEFAULT,
    /// which a RANGE or LIST parent may have.
    pub fn strategy(&self) -> Option<PartitionStrategy> {
        match self {
            PartitionBound::Default => None,
            PartitionBound::Range { .. } => Some(PartitionStrategy::Range),
            PartitionBound::List { .. } => Some(PartitionStrategy::List),
            PartitionBound::Hash { .. } => Some(PartitionStrategy::Hash),
        }
    }
}

/// One value of a LIST partition: the engine's own text for it, unquoted,
/// or `NULL`, which a LIST partition may take and a range may not.
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum ListDatum {
    Null,
    Value(String),
}

/// As a declaration writes one: `NULL`, or the value.
impl std::fmt::Display for ListDatum {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ListDatum::Null => f.write_str("NULL"),
            ListDatum::Value(v) => f.write_str(v),
        }
    }
}

/// One key column's end of a range: the engine's own text for a value,
/// unquoted, or one of the two unbounded ends.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BoundDatum {
    MinValue,
    MaxValue,
    Value(String),
}

/// As a declaration writes one: `MINVALUE`, `MAXVALUE`, or the value.
impl std::fmt::Display for BoundDatum {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BoundDatum::MinValue => f.write_str("MINVALUE"),
            BoundDatum::MaxValue => f.write_str("MAXVALUE"),
            BoundDatum::Value(v) => f.write_str(v),
        }
    }
}

impl BoundDatum {
    /// A declared datum: `MINVALUE` and `MAXVALUE` in any case are the
    /// unbounded ends, anything else a value as written.
    pub fn declared(text: &str) -> Self {
        if text.eq_ignore_ascii_case("minvalue") {
            BoundDatum::MinValue
        } else if text.eq_ignore_ascii_case("maxvalue") {
            BoundDatum::MaxValue
        } else {
            BoundDatum::Value(text.to_owned())
        }
    }
}

/// A SQL Server table's `PERIOD FOR SYSTEM_TIME`, and its system versioning
/// where that is on (#1176, DEC-1176.1).
///
/// The period's two columns stay in [`Table::columns`], which holds their
/// type, nullability and place; this names them. The engine writes both on
/// every change to a row, so neither is a column a declared row can write.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SystemTime {
    /// `GENERATED ALWAYS AS ROW START`.
    pub start: ColumnName,
    /// `GENERATED ALWAYS AS ROW END`.
    pub end: ColumnName,
    /// Both period columns `HIDDEN`: left out of `SELECT *`. One flag for the
    /// pair; a table with one hidden and one visible is read as a limitation.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
    /// `None` is the period alone: a table with versioning off, which is also
    /// what `SET (SYSTEM_VERSIONING = OFF)` leaves behind (measured on 17.0).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub versioning: Option<SystemVersioning>,
}

impl SystemTime {
    /// Whether `column` is one of the period's two columns.
    pub fn is_period_column(&self, column: &str) -> bool {
        self.start.raw() == column || self.end.raw() == column
    }
}

/// `SYSTEM_VERSIONING = ON`: the engine keeps every replaced row in a history
/// table. The history is part of its table, with no identity of its own: its
/// columns follow the table's, and the engine builds its layout (DEC-1176.1).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SystemVersioning {
    /// Always a name, even where the engine chose one: a table recreated
    /// without it gets a history of another name (DEC-1176.1).
    pub history: TableName,
    /// `HISTORY_RETENTION_PERIOD`; `None` is `INFINITE`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retention: Option<Retention>,
}

/// A finite `HISTORY_RETENTION_PERIOD`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Retention {
    /// Positive: the engine refuses zero.
    pub count: u32,
    pub unit: RetentionUnit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RetentionUnit {
    Day,
    Week,
    Month,
    Year,
}

impl RetentionUnit {
    /// The engine's keyword, singular.
    pub fn keyword(self) -> &'static str {
        match self {
            RetentionUnit::Day => "DAY",
            RetentionUnit::Week => "WEEK",
            RetentionUnit::Month => "MONTH",
            RetentionUnit::Year => "YEAR",
        }
    }
}

/// As a declaration writes it: `6 months`, `1 day`.
impl std::fmt::Display for Retention {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let unit = self.unit.keyword().to_lowercase();
        if self.count == 1 {
            write!(f, "1 {unit}")
        } else {
            write!(f, "{} {unit}s", self.count)
        }
    }
}

impl std::str::FromStr for Retention {
    type Err = String;

    /// `<count> <unit>`, the unit singular or plural, in any case.
    fn from_str(text: &str) -> Result<Self, String> {
        let wrong = || {
            format!(
                "`{text}` is not a retention period: write a positive count and a unit, such as \
                 `6 months` or `1 year`, or leave `retention` out for INFINITE"
            )
        };
        let mut words = text.split_whitespace();
        let (Some(count), Some(unit), None) = (words.next(), words.next(), words.next()) else {
            return Err(wrong());
        };
        let count: u32 = count.parse().map_err(|_| wrong())?;
        if count == 0 {
            return Err(wrong());
        }
        // Singular or plural, and nothing else: one `s` at most.
        let lower = unit.to_ascii_lowercase();
        let unit = match lower.strip_suffix('s').unwrap_or(&lower) {
            "day" => RetentionUnit::Day,
            "week" => RetentionUnit::Week,
            "month" => RetentionUnit::Month,
            "year" => RetentionUnit::Year,
            _ => return Err(wrong()),
        };
        Ok(Retention { count, unit })
    }
}

/// A table layout other than the default (see [`Table::clustered`]).
///
/// Names the object by its declared name within the same table. A rename of
/// that object is a drop and an add under the new name (constraints and
/// indexes are never renamed in place), so the selector follows it by being
/// written with the new name; nothing else holds the name a second time.
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Clustered {
    /// No clustered index, although the table has a primary key: the key is
    /// nonclustered and the rows are a heap. Without a key a heap is already
    /// the default, and this is refused as saying nothing.
    Heap,
    /// This UNIQUE constraint's index is the clustered one; the primary key,
    /// if any, is nonclustered.
    Unique(ObjectLocalName),
    /// This index is the clustered one; the primary key, if any, is
    /// nonclustered.
    Index(ObjectLocalName),
}

/// What a PostgreSQL table's logical-replication records carry to identify
/// an old row, where that is not the default (#1444). Names an index's
/// owner by kind and declared name, as [`Clustered`] does: constraints and
/// indexes are never renamed in place, so the selector follows a rename by
/// being written with the new name.
///
/// ```compile_fail,E0277
/// let identity = pbps_model::ReplicaIdentity::Index("ix".into());
/// let _ = format!("{}", identity);
/// ```
///
/// ```compile_fail,E0599
/// let identity = pbps_model::ReplicaIdentity::Index("ix".into());
/// let _ = identity.to_string();
/// ```
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum ReplicaIdentity {
    /// `REPLICA IDENTITY FULL`: every column of the old row.
    Full,
    /// `REPLICA IDENTITY NOTHING`: no old row, so a published table takes
    /// no replicated `UPDATE` or `DELETE`.
    Nothing,
    /// `USING INDEX` the primary key's index. It carries what the default
    /// does while the key stands, but the catalog holds it apart, so the
    /// model does too.
    PrimaryKey,
    /// `USING INDEX` this UNIQUE constraint's index.
    Unique(ObjectLocalName),
    /// `USING INDEX` this unique index.
    Index(ObjectLocalName),
}

/// Explicit projections retain declaration punctuation around the name.
impl ReplicaIdentity {
    /// Canonical declaration text for data and shared report sentences.
    pub fn raw(&self) -> impl std::fmt::Display + Copy + '_ {
        RawReplicaIdentity(self)
    }
    /// Human-readable declaration text with the name escaped once.
    pub fn shown(&self) -> impl std::fmt::Display + Copy + '_ {
        ShownReplicaIdentity(self)
    }
}
#[derive(Clone, Copy)]
struct RawReplicaIdentity<'a>(&'a ReplicaIdentity);
#[derive(Clone, Copy)]
struct ShownReplicaIdentity<'a>(&'a ReplicaIdentity);
impl std::fmt::Display for RawReplicaIdentity<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.0 {
            ReplicaIdentity::Full => f.write_str("full"),
            ReplicaIdentity::Nothing => f.write_str("nothing"),
            ReplicaIdentity::PrimaryKey => f.write_str("primary_key"),
            ReplicaIdentity::Unique(n) | ReplicaIdentity::Index(n) => {
                f.write_str(if matches!(self.0, ReplicaIdentity::Unique(_)) {
                    "{unique: "
                } else {
                    "{index: "
                })?;
                f.write_str(n.raw())?;
                f.write_str("}")
            }
        }
    }
}
impl std::fmt::Display for ShownReplicaIdentity<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.0 {
            ReplicaIdentity::Full => f.write_str("full"),
            ReplicaIdentity::Nothing => f.write_str("nothing"),
            ReplicaIdentity::PrimaryKey => f.write_str("primary_key"),
            ReplicaIdentity::Unique(n) => write!(f, "{{unique: {}}}", n.shown()),
            ReplicaIdentity::Index(n) => write!(f, "{{index: {}}}", n.shown()),
        }
    }
}

/// Exactly one source supplies a column's value. Consumers match the complete
/// enum so a new source cannot silently inherit an ordinary column's policy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ValueSource {
    None,
    /// Verbatim SQL, evaluated when an insert omits the column.
    Default(String),
    Identity(Identity),
    /// A sequence the column owns and defaults from: the shape PostgreSQL's
    /// `serial` creates (#1631, DEC-1631.1). Its own source, never an
    /// identity: a role that may insert into the table may not use the
    /// sequence, and a column with a default cannot take an identity in
    /// place. Declared as `type: serial` and its kin.
    Sequence(OwnedSequence),
    /// Verbatim SQL, evaluated from the row on every write.
    Generated(Generated),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Column {
    pub ty: ColumnType,

    /// Defaults to `true`, matching SQL's own default.
    pub nullable: bool,

    pub value_source: ValueSource,

    /// An explicit collation (#1175). `None` is the database's default
    /// collation — whichever database the column is created in — which is
    /// what a column declared without one gets, and what the reader reports
    /// for a column whose collation is the connected database's own default:
    /// the catalog cannot tell an inherited default from the same name spelled
    /// out (DECISIONS 443).
    pub collation: Option<Collation>,

    pub description: Option<crate::Text>,

    /// Present means deprecated; the value is the reason.
    ///
    /// No date is stored — git already records it, so asking the user to write
    /// one by hand is redundant and guaranteed to drift from the real time
    /// (SPEC §4.2).
    pub deprecated: Option<crate::Text>,
}

impl Column {
    /// The most common shape: nullable, no default.
    pub fn new(ty: ColumnType) -> Self {
        Self {
            ty,
            nullable: true,
            value_source: ValueSource::None,
            collation: None,
            description: None,
            deprecated: None,
        }
    }

    pub fn not_null(mut self) -> Self {
        self.nullable = false;
        self
    }

    pub fn is_deprecated(&self) -> bool {
        self.deprecated.is_some()
    }

    /// Whether the engine has a declared source for existing rows when this
    /// is added as a required column.
    ///
    /// Expressions stay opaque everywhere else, but a default that explicitly
    /// invokes a NULL-producing construct is not a trustworthy value source.
    /// This is deliberately a conservative lexical check rather than an
    /// attempt to evaluate or normalize SQL.
    ///
    /// Boundaries an identifier by [`crate::module::is_regular_identifier_continue`]
    /// — SQL Server's own rule. That is right for SQL Server's own caller.
    /// The compatibility risk classifier (`Change::intrinsic_risks`) keeps
    /// this boundary too. Planning and saved-plan validation instead pass
    /// the selected dialect's boundary. A caller that has a dialect uses
    /// [`Self::has_required_add_value_source_with`] instead, the same split
    /// ADR-0011 Amendment 2 made for `normalize_definition` (DECISIONS 226,
    /// 433).
    pub fn has_required_add_value_source(&self) -> bool {
        self.has_required_add_value_source_with(crate::module::is_regular_identifier_continue)
    }

    /// [`Self::has_required_add_value_source`], with an identifier's end
    /// decided by `continues_ident` instead of assumed to be SQL Server's.
    ///
    /// PostgreSQL's rule is over bytes, so every non-ASCII byte continues a
    /// name there and the shared default's `char::is_alphanumeric` does not
    /// agree with it on all of them — **measured**, a combining mark
    /// (`\u{301}`) is not alphanumeric, so `null\u{301}x` — one PostgreSQL
    /// identifier, accepted unquoted — splits at the mark under the shared
    /// rule into the bare word `null`, and a function call is misread as an
    /// explicit `NULL`.
    pub fn has_required_add_value_source_with(&self, continues_ident: fn(char) -> bool) -> bool {
        match &self.value_source {
            ValueSource::Identity(_) | ValueSource::Sequence(_) => true,
            ValueSource::Default(default) => !has_explicit_null_semantics(default, continues_ident),
            // A generated expression can produce NULL; evaluating it here
            // would execute the operator's SQL before approval.
            ValueSource::None | ValueSource::Generated(_) => false,
        }
    }
}

fn has_explicit_null_semantics(expression: &str, continues_ident: fn(char) -> bool) -> bool {
    // String literals and comments are not SQL expressions. Blanking them
    // keeps a harmless default such as 'NULL' from being mistaken for the NULL
    // keyword while still finding it inside CAST(NULL AS int), arithmetic, and
    // other expression shapes.
    crate::module::code_without_quoted_identifiers(expression)
        // Where a word ends is the caller's rule, not always SQL Server's
        // (`is_regular_identifier_continue`) — treating `$`, `@`, or `#` as
        // punctuation there would turn `seq$null` into a false NULL token,
        // and treating a byte PostgreSQL reads as a name as a boundary
        // instead turns a name into one.
        .split(|ch: char| !continues_ident(ch))
        .any(|word| {
            word.eq_ignore_ascii_case("null")
                || word.eq_ignore_ascii_case("nullif")
                || word.eq_ignore_ascii_case("try_cast")
                || word.eq_ignore_ascii_case("try_convert")
                || word.eq_ignore_ascii_case("try_parse")
        })
}

/// A collation's name, compared the way the engine compares it (#1175).
///
/// SQL Server takes a collation name in any case — `latin1_general_ci_as`
/// names `Latin1_General_CI_AS`, measured on 17.0 — and reads it back in its
/// own spelling. Kept as written, and compared without ASCII case, so a
/// declaration spelled one way and a read-back spelled the other are the one
/// schema they are (constraint 1) instead of a change planned forever.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, JsonSchema)]
#[serde(transparent)]
pub struct Collation(String);

impl Collation {
    pub fn new(name: impl Into<String>) -> Self {
        Self(name.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    fn key(&self) -> impl Iterator<Item = u8> + '_ {
        self.0.bytes().map(|b| b.to_ascii_lowercase())
    }
}

impl PartialEq for Collation {
    fn eq(&self, other: &Self) -> bool {
        self.0.eq_ignore_ascii_case(&other.0)
    }
}

impl Eq for Collation {}

impl PartialOrd for Collation {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Collation {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.key().cmp(other.key())
    }
}

impl std::hash::Hash for Collation {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        for b in self.key() {
            state.write_u8(b);
        }
    }
}

impl std::fmt::Display for Collation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// A SQL Server filegroup's name (#2813, DEC-2813.1).
///
/// Kept as written and compared without ASCII case, as a [`Collation`] is: the
/// engine takes the name in any case under the usual database collation and
/// reads it back in its own spelling, so a declaration spelled one way and a
/// read-back spelled the other are one placement and not a change planned
/// forever. A database whose collation is case-sensitive and holds two
/// filegroups that differ only in case is not a case this tells apart.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, JsonSchema)]
#[serde(transparent)]
pub struct Filegroup(String);

impl Filegroup {
    pub fn new(name: impl Into<String>) -> Self {
        Self(name.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl PartialEq for Filegroup {
    fn eq(&self, other: &Self) -> bool {
        self.0.eq_ignore_ascii_case(&other.0)
    }
}

impl Eq for Filegroup {}

impl std::fmt::Display for Filegroup {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Identity {
    pub seed: i64,
    pub increment: i64,
    /// Its sequence's bounds, cycle and cache (#1921, DEC-1921.1). Default
    /// is the engine's, and written as nothing.
    #[serde(default, skip_serializing_if = "SequenceOptions::is_default")]
    pub options: SequenceOptions,
}

impl Identity {
    /// An identity with the engine's bounds, no cycle and a cache of one.
    pub fn new(seed: i64, increment: i64) -> Self {
        Self {
            seed,
            increment,
            options: SequenceOptions::default(),
        }
    }
}

/// What a PostgreSQL sequence holds beyond its start and increment (#1921,
/// DEC-1921.1): its bounds, whether it cycles, and how many numbers a session
/// takes at once.
///
/// A bound is `None` where it is the engine's default for the column's type
/// and the direction counted: `1 ..= type max` counting up, `type min ..= -1`
/// counting down. Measured on 16 and 18, a retype moves a default bound with
/// the type and keeps an explicit one, so `None` is not the same as the
/// number it stands for today. A bound declared equal to its default is
/// refused by validation, so each sequence has one spelling.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize, JsonSchema,
)]
#[serde(deny_unknown_fields)]
pub struct SequenceOptions {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<i64>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cycle: bool,
    /// `None` is the engine's cache of one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache: Option<i64>,
}

impl SequenceOptions {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// Whether `self`, replacing `was`, can make a writer fail sooner
    /// (DEC-1921.1): the bound it counts toward set or tightened without
    /// cycling, or a cycle turned off. A cycling destination wraps sooner
    /// rather than running out. Needs no type: an explicit bound is always
    /// inside the default one it replaces, so `None` is the loosest.
    pub fn ends_sooner_than(&self, was: &SequenceOptions, increment: i64) -> bool {
        let tighter = |now: Option<i64>, then: Option<i64>, below: bool| match (now, then) {
            (None, _) => false,
            (Some(_), None) => true,
            (Some(now), Some(then)) => {
                if below {
                    now < then
                } else {
                    now > then
                }
            }
        };
        let bound = if increment < 0 {
            tighter(self.min, was.min, false)
        } else {
            tighter(self.max, was.max, true)
        };
        !self.cycle && (bound || was.cycle)
    }
}

/// A sequence a column owns and defaults from (#1631, DEC-1631.1): created
/// with the column, as `AS` the column's type, and dropped with it.
///
/// Its start and increment are held, as an identity's are. Its name is held
/// only where it is not the engine's generated `<table>_<column>_seq`, and is
/// then the sequence's bare name in the table's schema. `None` is whatever
/// name the engine gave it, and is not compared: a column or table rename
/// keeps the sequence's name, so the generated one stops matching the
/// declaration the first time either is renamed.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OwnedSequence {
    pub start: i64,
    pub increment: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Its bounds, cycle and cache (#1921, DEC-1921.1). Default is the
    /// engine's, and written as nothing.
    #[serde(default, skip_serializing_if = "SequenceOptions::is_default")]
    pub options: SequenceOptions,
}

impl OwnedSequence {
    /// What `serial` creates: a sequence that starts at one and counts up.
    pub fn serial() -> Self {
        Self {
            start: 1,
            increment: 1,
            name: None,
            options: SequenceOptions::default(),
        }
    }

    /// Whether a sequence read back as `read` is what this declares: the same
    /// start, increment and options, and the same name where this one names
    /// it.
    pub fn declares(&self, read: &OwnedSequence) -> bool {
        self.start == read.start
            && self.increment == read.increment
            && self.options == read.options
            && self
                .name
                .as_ref()
                .is_none_or(|n| read.name.as_ref() == Some(n))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PrimaryKey {
    /// The constraint name. `None` leaves the database to name it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<ObjectLocalName>,
    pub columns: Vec<ColumnName>,

    /// PostgreSQL index storage parameters (#1442), by name, each in its
    /// canonical spelling ([`crate::storage::canonical_index`]). A key's and
    /// a unique constraint's index is a B-tree. Empty is every parameter at
    /// its default.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub storage_parameters: BTreeMap<String, String>,

    /// The SQL Server filegroup of this key's own index (#2813,
    /// DEC-2813.1); absent sits where the table does. Refused on the clustered
    /// one, whose rows are the table's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filegroup: Option<Filegroup>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UniqueConstraint {
    pub columns: Vec<ColumnName>,

    /// PostgreSQL index storage parameters (#1442), by name, each in its
    /// canonical spelling ([`crate::storage::canonical_index`]). A key's and
    /// a unique constraint's index is a B-tree. Empty is every parameter at
    /// its default.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub storage_parameters: BTreeMap<String, String>,

    /// The SQL Server filegroup of this constraint's own index (#2813,
    /// DEC-2813.1); absent sits where the table does. Refused on the clustered
    /// one, whose rows are the table's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filegroup: Option<Filegroup>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ForeignKey {
    pub columns: Vec<ColumnName>,
    pub references_table: TableName,
    pub references_columns: Vec<ColumnName>,

    #[serde(default)]
    pub on_delete: ReferentialAction,
    #[serde(default)]
    pub on_update: ReferentialAction,
}

/// `JsonSchema` is derived here and nowhere else in the model.
///
/// This enum is not merely a domain value: it is a set of literal words a user
/// types into a declaration file, and the editor schema of SPEC §14.1 is
/// generated from the loader's own types precisely so the two cannot drift.
/// Mirroring the variants in `pbps-load` to avoid the derive would recreate the
/// drift the generation exists to prevent.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum ReferentialAction {
    #[default]
    NoAction,
    // PostgreSQL's: checked as each row is changed, never at the end of the
    // statement nor deferred, so it is not `NoAction` (DEC-1633.1). SQL
    // Server has none, and its validation refuses it. A plain comment, so
    // the published schema keeps one flat enum of words.
    Restrict,
    Cascade,
    SetNull,
    SetDefault,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CheckConstraint {
    /// The check expression, kept verbatim.
    pub expression: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Index {
    pub columns: Vec<IndexColumn>,

    /// Payload columns that are not part of the key (SQL Server's INCLUDE).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub include: Vec<ColumnName>,

    #[serde(default)]
    pub unique: bool,

    /// The filtered-index predicate, kept verbatim.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter: Option<String>,

    /// The access method. Absent is the B-tree every engine builds by
    /// default, so an index declared before methods existed reads as the
    /// index it always was (DEC-1169.1).
    #[serde(default, skip_serializing_if = "IndexMethod::is_btree")]
    pub method: IndexMethod,

    /// PostgreSQL index storage parameters (#1442), by name, each in its
    /// canonical spelling ([`crate::storage::canonical_index`]). A key's and
    /// a unique constraint's index is a B-tree. Empty is every parameter at
    /// its default.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub storage_parameters: BTreeMap<String, String>,

    /// The SQL Server filegroup of this index's own index (#2813,
    /// DEC-2813.1); absent sits where the table does. Refused on the clustered
    /// one, whose rows are the table's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filegroup: Option<Filegroup>,
}

impl Index {
    /// The key's columns, where every key is a column; `None` where any key is
    /// an expression. What a question about "the columns an index is over"
    /// has to ask, so an expression is never read as a column (DEC-1169.2).
    /// Whether the index holds an expression the engine resolves names in:
    /// a filter, or any expression key. Such an index can call a module, so
    /// it is built after the modules it may call, and observed wherever a
    /// filtered index is (DEC-1169.2).
    pub fn holds_expression(&self) -> bool {
        self.holds_expression_when(true)
    }

    /// [`Self::holds_expression`] for an engine whose filter may not call a
    /// module: SQL Server's filtered-index predicate binds only its own
    /// table's columns, so a filter alone binds nothing at creation and the
    /// index is no resolver surface there (DEC-2143.2).
    pub fn holds_expression_when(&self, filter_binds: bool) -> bool {
        self.expression_texts_when(filter_binds).next().is_some()
    }

    /// The texts [`Self::holds_expression_when`] counts: the expression keys,
    /// and the filter where the engine binds one.
    pub fn expression_texts_when(&self, filter_binds: bool) -> impl Iterator<Item = &str> {
        self.columns
            .iter()
            .filter_map(|c| c.key.expression())
            .chain(self.filter.as_deref().filter(move |_| filter_binds))
    }

    pub fn column_keys(&self) -> Option<Vec<ColumnName>> {
        self.columns
            .iter()
            .map(|c| c.key.column().cloned())
            .collect()
    }
}

/// An `EXCLUDE` constraint (DEC-2448.3): the keys and the operator each is
/// compared with, the method the backing index is built with, the payload and
/// predicate of that index, and when the constraint is checked.
///
/// Always enforced and validated: the engine has no `NOT VALID` and no
/// `NOT ENFORCED` for it (measured on 16.15 and 18.6), so neither is a field.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExclusionConstraint {
    /// Never defaulted: the engine's default method is a B-tree, and a
    /// declaration that leaves it out must not read as a GiST one.
    pub method: IndexMethod,
    pub keys: Vec<ExclusionKey>,
    /// Payload columns of the backing index; they have no operator.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub include: Vec<ColumnName>,
    /// The predicate of the constraint, kept verbatim.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub storage_parameters: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "ExclusionTiming::is_immediate")]
    pub timing: ExclusionTiming,
}

/// One key of an exclusion constraint: an index key and the operator it is
/// excluded with.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExclusionKey {
    pub key: IndexColumn,
    pub operator: crate::OperatorRef,
}

/// When an exclusion constraint is checked: the three states the engine has.
/// An enum, so `NOT DEFERRABLE INITIALLY DEFERRED` cannot be written down.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum ExclusionTiming {
    #[default]
    Immediate,
    DeferrableImmediate,
    DeferrableDeferred,
}

impl ExclusionTiming {
    pub fn is_immediate(&self) -> bool {
        matches!(self, Self::Immediate)
    }
}

impl ExclusionConstraint {
    /// The definition as one line of text, the same for equal definitions and
    /// different for different ones: what a retirement record keeps as `was`
    /// and a drop is matched against (DEC-2448.4).
    ///
    /// The model's own compact JSON, not a rendering of SQL: a rendering has to
    /// quote every name and expression to stay injective, which is the work a
    /// serializer already does, and a record that authorised two definitions
    /// because their spellings met would be the one defect this text exists to
    /// prevent. It is also the shape a declaration reads, so an auditor sees
    /// what was given up in the terms it was written in.
    #[must_use]
    pub fn canonical_text(&self) -> String {
        // Plain data with string keys: it cannot fail.
        serde_json::to_string(self).expect("an exclusion constraint serializes")
    }

    /// The texts of this constraint that are expressions: its predicate and
    /// its expression keys, as [`Index`] reads them for the ordering that
    /// puts a function ahead of what calls it.
    pub fn expression_texts(&self) -> impl Iterator<Item = &str> {
        self.filter
            .as_deref()
            .into_iter()
            .chain(self.keys.iter().filter_map(|k| k.key.key.expression()))
    }

    /// The columns this constraint's keys, payload and predicate name, where
    /// every key is a column; an expression or a predicate is text the model
    /// does not parse, so `None` there.
    pub fn key_columns(&self) -> Option<Vec<ColumnName>> {
        self.keys
            .iter()
            .map(|k| k.key.key.column().cloned())
            .collect()
    }
}

/// How an index is built. A closed list: a method this model does not name is
/// left out of a pull and reported, never stood in for by one it does.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    serde::Serialize,
    serde::Deserialize,
    JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum IndexMethod {
    /// The default B-tree.
    #[default]
    Btree,
    /// PostgreSQL's generalized inverted index, over `jsonb` and `tsvector`
    /// in this model (`tsvector_ops`, a `tsvector`'s default class, is left out).
    Gin,
    /// PostgreSQL's generalized search tree: range, `tsvector`, `inet` and the
    /// other geometric-style keys, mostly through an expression (DEC-2448.2).
    Gist,
    /// PostgreSQL's block range index: the built-in minmax and inclusion
    /// classes over a column of a type with a default class, or an expression
    /// (DEC-2449.1).
    Brin,
}

impl IndexMethod {
    /// Every method this model holds, in the order a message lists them.
    pub const ALL: [IndexMethod; 4] = [
        IndexMethod::Btree,
        IndexMethod::Gin,
        IndexMethod::Gist,
        IndexMethod::Brin,
    ];

    pub fn is_btree(&self) -> bool {
        *self == IndexMethod::Btree
    }

    /// The spelling a declaration and PostgreSQL's `pg_am.amname` share.
    pub fn as_str(self) -> &'static str {
        match self {
            IndexMethod::Btree => "btree",
            IndexMethod::Gin => "gin",
            IndexMethod::Gist => "gist",
            IndexMethod::Brin => "brin",
        }
    }

    /// The method a catalog's `pg_am.amname` names, if this model holds it.
    pub fn from_am_name(name: &str) -> Option<IndexMethod> {
        Self::ALL.into_iter().find(|m| m.as_str() == name)
    }

    /// What the engine lets this method do, and what changing one of its
    /// parameters costs: one record, read by the loader, the differ and every
    /// dialect, so a method is one row here and not an arm in each of them
    /// (DEC-2448.1).
    pub fn policy(self) -> &'static crate::storage::MethodPolicy {
        crate::storage::policy_of(self)
    }
}

/// How a generated column is computed (DEC-1168.1).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Generated {
    /// The generation expression, kept verbatim as a default's is.
    pub expression: String,
    /// Whether the value is computed on write and stored (`STORED`), rather
    /// than computed on read. A kind, not a flag to leave off: PostgreSQL 18
    /// reads a generation expression with no kind as `VIRTUAL`.
    pub stored: bool,
}

/// A SQL Server computed column (#1174, DEC-1174.1).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ComputedColumn {
    /// The expression, kept verbatim as a default's is.
    pub expression: String,
    /// Whether the value is computed on write and stored (`PERSISTED`),
    /// rather than on read. Off unless declared, as in the engine.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub persisted: bool,
    /// `PERSISTED NOT NULL`: a NULL the expression yields is refused. The
    /// engine infers the nullability of every other computed column, and
    /// reads back the same `is_nullable = 0` for an expression that is never
    /// NULL as for a declared `NOT NULL`. So a read-back holds this wherever
    /// a persisted column is not nullable, and only a declared `true` is held
    /// to the database (`ComputedColumn::declares`), never a declared absence.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub not_null: bool,
}

impl ComputedColumn {
    /// Whether a column read back as `read` is what this declaration asks
    /// for: the same expression and persistence, and NOT NULL wherever this
    /// declares it. A declaration without `not_null` matches either reading,
    /// since the engine may have inferred it (#1174).
    pub fn declares(&self, read: &ComputedColumn) -> bool {
        self.expression == read.expression
            && self.persisted == read.persisted
            && (!self.not_null || read.not_null)
    }
}

/// One key of an index, in the index's order.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, JsonSchema)]
#[serde(try_from = "RawIndexColumn", into = "RawIndexColumn")]
pub struct IndexColumn {
    pub key: IndexKey,
    pub descending: bool,
    /// The operator class this key is indexed with, where it is not the
    /// method's default for the key's type; absent is that default. Which
    /// names are accepted is the dialect's question (DEC-1169.1). Bare for
    /// the engine's own, qualified for a schema's (DEC-2448.1).
    pub opclass: Option<crate::OpClassRef>,
    /// The collation this key is compared under, where it is not the column's
    /// own: the bare name of a `pg_catalog` collation (`C`), the only ones this
    /// model holds (DEC-2448.2). Absent is the column's own collation. Only a
    /// column key has one: an expression carries its own, which the catalog
    /// does not tell apart.
    pub collation: Option<String>,
    /// The operator class's own parameters (BRIN's minmax-multi `values_per_range`,
    /// Bloom's `n_distinct_per_range` and `false_positive_rate`), each value in
    /// its canonical spelling (DEC-2449.2). Empty is the engine's defaults, and an
    /// explicit default is a pin that stays one. They are the key's, never the
    /// index's `storage_parameters`: the catalog keeps them in `attoptions`.
    pub opclass_parameters: std::collections::BTreeMap<String, String>,
}

/// What an index key orders by: a column of the table, or an expression over
/// its columns, kept verbatim as declared (DEC-1169.2).
///
/// An enum and not an optional expression beside the name, so a key cannot be
/// both or neither, and a reader that wants a column has to say what it does
/// with an expression rather than read one as a column named `lower(email)`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum IndexKey {
    Column(ColumnName),
    Expression(String),
}

impl IndexKey {
    /// The column this key is, or `None` for an expression.
    pub fn column(&self) -> Option<&ColumnName> {
        match self {
            IndexKey::Column(name) => Some(name),
            IndexKey::Expression(_) => None,
        }
    }

    /// The expression this key is, or `None` for a column.
    pub fn expression(&self) -> Option<&str> {
        match self {
            IndexKey::Column(_) => None,
            IndexKey::Expression(text) => Some(text),
        }
    }

    /// The column's name or the expression's text, for display only: which
    /// of the two it is does not survive this.
    pub fn text(&self) -> &str {
        match self {
            IndexKey::Column(name) => name.raw(),
            IndexKey::Expression(text) => text,
        }
    }
}

impl IndexColumn {
    /// An ascending key on `name` under its default class: what most
    /// indexes are made of.
    pub fn column(name: impl Into<ColumnName>) -> Self {
        IndexColumn {
            key: IndexKey::Column(name.into()),
            descending: false,
            opclass: None,
            collation: None,
            opclass_parameters: Default::default(),
        }
    }
}

/// A declared expression key that names no operator class, under GiST or GIN:
/// where the engine's default for it may be a package's, which is written by
/// name, and only a rehearsal can say which (DEC-3296.1).
#[derive(Debug, Clone, Copy)]
pub struct BareExpressionKey<'a> {
    pub table: &'a TableName,
    /// What holds the key, as a refusal names it.
    pub kind: &'static str,
    pub name: &'a ObjectLocalName,
    /// `Gist` or `Gin`: the two differ in what a user can do about the key.
    /// An exclusion constraint is always `Gist`.
    pub method: IndexMethod,
    pub key: &'a IndexColumn,
}

impl Schema {
    /// Every [`BareExpressionKey`] of the declared indexes and GiST exclusion
    /// constraints, in declaration order of their tables.
    pub fn bare_expression_keys(&self) -> impl Iterator<Item = BareExpressionKey<'_>> {
        self.tables.iter().flat_map(|(table, definition)| {
            let indexes = definition.indexes.iter().flat_map(move |(name, index)| {
                let keys = index.columns.iter();
                keys.map(move |key| ("index", name, index.method, key))
            });
            // Only GiST can back an exclusion, and a GIN one is refused for its
            // method whatever class its keys write: no class advice can help.
            let exclusions = definition
                .exclude
                .iter()
                .filter(|(_, exclusion)| exclusion.method == IndexMethod::Gist)
                .flat_map(|(name, exclusion)| {
                    let keys = exclusion.keys.iter();
                    keys.map(move |k| ("exclusion constraint", name, exclusion.method, &k.key))
                });
            indexes
                .chain(exclusions)
                .filter(|(_, _, method, key)| {
                    matches!(method, IndexMethod::Gist | IndexMethod::Gin)
                        && key.opclass.is_none()
                        && key.key.expression().is_some()
                })
                .map(move |(kind, name, method, key)| BareExpressionKey {
                    table,
                    kind,
                    name,
                    method,
                    key,
                })
        })
    }
}

/// How a key is written to a state or a plan: `name` for a column, as every
/// key was before expressions existed, so an older file reads unchanged and a
/// column key writes byte for byte what it always did; `expression` for an
/// expression. One and only one of the two.
#[derive(serde::Serialize, serde::Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct RawIndexColumn {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    name: Option<ColumnName>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    expression: Option<String>,
    #[serde(default)]
    descending: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    opclass: Option<crate::OpClassRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    collation: Option<String>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    opclass_parameters: std::collections::BTreeMap<String, String>,
}

impl TryFrom<RawIndexColumn> for IndexColumn {
    type Error = String;

    fn try_from(raw: RawIndexColumn) -> Result<Self, String> {
        let key = match (raw.name, raw.expression) {
            (Some(name), None) => IndexKey::Column(name),
            (None, Some(expression)) => IndexKey::Expression(expression),
            (Some(_), Some(_)) => {
                return Err("an index key names a column or an expression, not both".into());
            }
            (None, None) => {
                return Err("an index key names neither a column nor an expression".into());
            }
        };
        Ok(IndexColumn {
            key,
            descending: raw.descending,
            opclass: raw.opclass,
            collation: raw.collation,
            opclass_parameters: raw.opclass_parameters,
        })
    }
}

impl From<IndexColumn> for RawIndexColumn {
    fn from(c: IndexColumn) -> Self {
        let (name, expression) = match c.key {
            IndexKey::Column(name) => (Some(name), None),
            IndexKey::Expression(text) => (None, Some(text)),
        };
        RawIndexColumn {
            name,
            expression,
            descending: c.descending,
            opclass: c.opclass,
            collation: c.collation,
            opclass_parameters: c.opclass_parameters,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only an expression key that names no class, under GiST or GIN, is one
    /// whose default only a rehearsal can name (DEC-3296.1): a column's is
    /// known offline, a written class is the answer, and no other method's
    /// default is a package's.
    #[test]
    fn only_a_bare_gist_or_gin_expression_key_is_reported_as_not_asked() {
        let table: Table = serde_json::from_str(
            r#"{
              "columns": {},
              "indexes": {
                "a_gist": {"method": "gist", "columns": [
                  {"name": "c", "descending": false},
                  {"expression": "c + 1", "descending": false},
                  {"expression": "c + 2", "descending": false, "opclass": "ext.gist_int4_ops"}]},
                "b_gin": {"method": "gin", "columns": [
                  {"expression": "c + 3", "descending": false}]},
                "c_btree": {"columns": [{"expression": "c + 4", "descending": false}]}
              },
              "exclude": {
                "d_ex": {"method": "gist", "keys": [
                  {"key": {"expression": "c + 5", "descending": false}, "operator": "="}]},
                "e_gin_ex": {"method": "gin", "keys": [
                  {"key": {"expression": "c + 6", "descending": false}, "operator": "="}]}
              }
            }"#,
        )
        .unwrap();
        let mut schema = Schema::default();
        schema.tables.insert(TableName::new("app", "t"), table);
        let asked: Vec<(&str, &str)> = schema
            .bare_expression_keys()
            .map(|k| (k.kind, k.key.key.text()))
            .collect();
        assert_eq!(
            asked,
            [
                ("index", "c + 1"),
                ("index", "c + 3"),
                ("exclusion constraint", "c + 5")
            ]
        );
        assert_eq!(Schema::default().bare_expression_keys().count(), 0);
    }

    /// An index key's bytes are what they were before the class became a
    /// reference: a bare class and an absent one write exactly the old text,
    /// and the old text reads back (DEC-2448.1). A saved plan or state from
    /// before this change is the evidence that nothing moved.
    #[test]
    fn an_index_key_keeps_its_old_bytes_with_and_without_a_class() {
        let with = r#"{"name":"body","descending":false,"opclass":"jsonb_path_ops"}"#;
        let without = r#"{"name":"id","descending":true}"#;
        for legacy in [with, without] {
            let key: IndexColumn = serde_json::from_str(legacy).unwrap();
            assert_eq!(serde_json::to_string(&key).unwrap(), legacy);
        }
        let key: IndexColumn = serde_json::from_str(with).unwrap();
        assert_eq!(key.opclass, Some(crate::OpClassRef::bare("jsonb_path_ops")));
        // The engine's own class by its catalog spelling is the same key.
        let spelled = r#"{"name":"body","descending":false,"opclass":"pg_catalog.jsonb_path_ops"}"#;
        assert_eq!(serde_json::from_str::<IndexColumn>(spelled).unwrap(), key);
        // A schema's class is held, and written qualified.
        let own: IndexColumn =
            serde_json::from_str(r#"{"name":"c","descending":false,"opclass":"ext.gist_ops"}"#)
                .unwrap();
        assert_eq!(own.opclass.as_ref().and_then(|c| c.schema()), Some("ext"));
        assert_eq!(
            serde_json::to_string(&own).unwrap(),
            r#"{"name":"c","descending":false,"opclass":"ext.gist_ops"}"#
        );
    }

    /// A key's class parameters are written only when it has some, so every key
    /// from before them reads and writes the same bytes; held ones round-trip in
    /// name order, and an unknown field is still refused (DEC-2449.2).
    #[test]
    fn an_index_key_class_parameters_are_written_only_when_held() {
        let plain = r#"{"name":"n","descending":false,"opclass":"int4_bloom_ops"}"#;
        let key: IndexColumn = serde_json::from_str(plain).unwrap();
        assert!(key.opclass_parameters.is_empty());
        assert_eq!(serde_json::to_string(&key).unwrap(), plain);
        let held = r#"{"name":"n","descending":false,"opclass":"int4_bloom_ops","opclass_parameters":{"false_positive_rate":"0.01","n_distinct_per_range":"32"}}"#;
        let key: IndexColumn = serde_json::from_str(held).unwrap();
        assert_eq!(key.opclass_parameters["n_distinct_per_range"], "32");
        assert_eq!(serde_json::to_string(&key).unwrap(), held);
        // Negative: the parameters are the key's, not its class's identity.
        let other = IndexColumn {
            opclass_parameters: Default::default(),
            ..key.clone()
        };
        assert_ne!(other, key);
        assert!(
            serde_json::from_str::<IndexColumn>(
                r#"{"name":"n","descending":false,"opclass_parameter":{}}"#
            )
            .is_err()
        );
    }

    /// A key's collation is written only when it is held, so every key from
    /// before it reads and writes the same bytes; a held one round-trips and an
    /// unknown field is still refused (DEC-2448.2).
    #[test]
    fn an_index_key_collation_is_written_only_when_held() {
        let plain = r#"{"name":"body","descending":false}"#;
        let key: IndexColumn = serde_json::from_str(plain).unwrap();
        assert_eq!(key.collation, None);
        assert_eq!(serde_json::to_string(&key).unwrap(), plain);
        let held = r#"{"name":"body","descending":false,"collation":"C"}"#;
        let key: IndexColumn = serde_json::from_str(held).unwrap();
        assert_eq!(key.collation.as_deref(), Some("C"));
        assert_eq!(serde_json::to_string(&key).unwrap(), held);
        // Negative: a key that differs only by collation is another key.
        assert_ne!(key, serde_json::from_str::<IndexColumn>(plain).unwrap());
        assert!(
            serde_json::from_str::<IndexColumn>(
                r#"{"name":"b","descending":false,"colation":"C"}"#
            )
            .is_err()
        );
    }

    fn ty(s: &str) -> ColumnType {
        s.parse().unwrap()
    }

    fn sample() -> Table {
        let mut columns = IndexMap::new();
        columns.insert("customer_id".into(), Column::new(ty("bigint")).not_null());
        columns.insert("email".into(), Column::new(ty("nvarchar(255)")));
        Table {
            columns,
            primary_key: Some(PrimaryKey {
                name: Some("pk_customer".into()),
                columns: vec!["customer_id".into()],
                storage_parameters: Default::default(),
                filegroup: None,
            }),
            ..Default::default()
        }
    }

    /// A period's columns are the engine's to write on every change to a
    /// row, so no declared row writes them (#1176).
    #[test]
    fn a_period_column_is_not_a_row_column() {
        let mut t = sample();
        for c in ["valid_from", "valid_to"] {
            t.columns
                .insert(c.into(), Column::new(ty("datetime2(7)")).not_null());
        }
        let row_columns = |t: &Table| -> Vec<String> {
            t.row_columns("customer_id")
                .map(|(c, _)| c.raw().to_owned())
                .collect()
        };
        // Negative first: without a period they are ordinary columns.
        assert_eq!(row_columns(&t), ["email", "valid_from", "valid_to"]);
        t.system_time = Some(SystemTime {
            start: "valid_from".into(),
            end: "valid_to".into(),
            hidden: false,
            versioning: None,
        });
        assert_eq!(row_columns(&t), ["email"]);
    }

    /// A retention period reads in either number and any case, is written
    /// back singular for one and plural otherwise, and anything the engine
    /// would refuse, zero included, is refused here (#1176).
    #[test]
    fn a_retention_period_reads_both_numbers_and_refuses_what_the_engine_does() {
        for (text, count, unit, written) in [
            ("6 months", 6, RetentionUnit::Month, "6 months"),
            ("1 MONTH", 1, RetentionUnit::Month, "1 month"),
            ("1 days", 1, RetentionUnit::Day, "1 day"),
            ("  3   Weeks ", 3, RetentionUnit::Week, "3 weeks"),
            ("10 year", 10, RetentionUnit::Year, "10 years"),
        ] {
            let r: Retention = text.parse().unwrap_or_else(|e| panic!("{text}: {e}"));
            assert_eq!(r, Retention { count, unit }, "{text}");
            assert_eq!(r.to_string(), written, "{text}");
            assert_eq!(written.parse::<Retention>(), Ok(r), "{text}");
        }
        for text in [
            "0 days",
            "-1 days",
            "months",
            "6",
            "six months",
            "6 fortnights",
            "6 months ago",
            "6 monthss",
            "1 dayss",
            "",
        ] {
            assert!(text.parse::<Retention>().is_err(), "{text:?}");
        }
    }

    /// A generated column is the engine's to fill, like a non-key identity:
    /// no row writes it (DEC-1168.1).
    #[test]
    fn a_generated_column_is_not_a_row_column() {
        let mut t = sample();
        let mut total = Column::new(ty("int"));
        total.value_source = crate::ValueSource::Generated(Generated {
            expression: "customer_id * 2".into(),
            stored: true,
        });
        t.columns.insert("total".into(), total);
        let columns: Vec<&str> = t.row_columns("customer_id").map(|(c, _)| c.raw()).collect();
        assert!(!columns.contains(&"total"), "{columns:?}");
        // Negative: an ordinary column is one.
        assert!(columns.contains(&"email"), "{columns:?}");
    }

    #[test]
    fn nullable_defaults_to_true() {
        assert!(Column::new(ty("int")).nullable);
        assert!(!Column::new(ty("int")).not_null().nullable);
    }

    #[test]
    fn an_explicitly_nullable_default_is_not_a_required_add_value_source() {
        let mut column = Column::new(ty("int"));
        assert!(!column.has_required_add_value_source());

        for default in [
            "NULL",
            " null ",
            "(NULL)",
            "((( null )))",
            "CAST(NULL AS int)",
            "CONVERT(int, NULL)",
            "(NULL) + 1",
            "NULLIF(1, 1)",
            "TRY_CONVERT(int, 'not a number')",
            // A bare CR ends a line comment on the engine (a YAML `"\r"`
            // escape gets one there), so what follows it is the keyword.
            "-- carried over\rNULL",
            "-- carried over\r\nNULL",
            "-- carried over\nNULL",
        ] {
            column.value_source = crate::ValueSource::Default(default.into());
            assert!(!column.has_required_add_value_source(), "{default:?}");
        }

        for default in [
            "0",
            "'NULL'",
            "SYSUTCDATETIME()",
            "NEWID()",
            "NEXT VALUE FOR dbo.[null]",
            "NEXT VALUE FOR dbo.\"try_cast\"",
            "NEXT VALUE FOR dbo.[seq]]null]",
            "NEXT VALUE FOR dbo.\"seq\"\"try_cast\"",
            "NEXT VALUE FOR dbo.seq$null",
            "NEXT VALUE FOR dbo.seq@null",
            "NEXT VALUE FOR dbo.seq#null",
            "NEXT VALUE FOR dbo.序列null",
            "1 /* outer /* nested */ NULL */",
            // These were measured not to end a comment; the engine sees a
            // default of `1` and a long comment, and so must the scan.
            "1 -- note\u{85}NULL",
            "1 -- note\u{2028}NULL",
            "1 -- note\u{0c}NULL",
            "1 -- note\u{0b}NULL",
        ] {
            column.value_source = crate::ValueSource::Default(default.into());
            assert!(column.has_required_add_value_source(), "{default}");
        }
    }

    /// The keyword scan's word boundary is the caller's rule, not always SQL
    /// Server's. **Measured on PostgreSQL 18.6**, `null\u{301}x` — `null`
    /// followed by a combining acute accent, then `x` — is one identifier:
    /// `CREATE FUNCTION zz.null\u{301}x() ...` is accepted and names the
    /// routine `nulĺx`, callable unquoted. `\u{301}` is not alphanumeric, so
    /// the shared rule (`is_regular_identifier_continue`, `char::is_alphanumeric`)
    /// splits it from `null` and reads a bare `null` where the engine reads
    /// one name — misclassifying a plain function call as an explicit NULL
    /// and, under [`Change::intrinsic_risks`] or an mssql-shaped preflight
    /// probe, the column as having no trustworthy value source.
    #[test]
    fn a_combining_mark_is_read_as_a_name_byte_under_postgresqls_boundary_and_a_gap_under_the_shared_one()
     {
        // PostgreSQL's own rule (`pbps_dialect::continues_ident`, not
        // imported here: the model stays dialect-free by constraint) — every
        // non-ASCII byte continues a name, so the mark stays glued to `null`
        // and the whole thing reads as the one word `null\u{301}x`, which
        // does not match the keyword list.
        fn postgresql_boundary(ch: char) -> bool {
            ch.is_ascii_alphanumeric() || ch == '_' || ch == '$' || !ch.is_ascii()
        }

        let mut column = Column::new(ty("int"));
        column.value_source = crate::ValueSource::Default("zz.null\u{301}x()".into());

        assert!(
            column.has_required_add_value_source_with(postgresql_boundary),
            "a plain call to a name PostgreSQL reads as one identifier"
        );

        // Negative: unparametrized, the answer is unchanged — SQL Server's
        // rule still splits at the mark and still reads the bare word
        // `null`, exactly as it did before `has_required_add_value_source_with`
        // existed.
        assert!(
            !column.has_required_add_value_source(),
            "the shared default keeps SQL Server's answer"
        );
    }

    /// The selector names an object of this table or says `heap` of a keyed
    /// one; anything else cannot be the table it claims (#1178).
    #[test]
    fn a_clustered_selector_must_name_something_this_table_declares() {
        let mut t = sample();
        t.unique.insert(
            "uq_email".into(),
            UniqueConstraint {
                columns: vec!["email".into()],
                storage_parameters: Default::default(),
                filegroup: None,
            },
        );
        for fine in [
            None,
            Some(Clustered::Heap),
            Some(Clustered::Unique("uq_email".into())),
        ] {
            t.clustered = fine.clone();
            assert!(t.clustered_problems().is_empty(), "{fine:?}");
        }
        // Negative: an index of that name does not exist, and the constraint
        // of that name is a constraint, not an index.
        for dangling in [
            Clustered::Index("uq_email".into()),
            Clustered::Unique("uq_missing".into()),
        ] {
            t.clustered = Some(dangling.clone());
            assert_eq!(t.clustered_problems().len(), 1, "{dangling:?}");
        }
        // Negative: without a key, `heap` says nothing.
        t.primary_key = None;
        t.clustered = Some(Clustered::Heap);
        assert!(t.clustered_problems()[0].contains("says nothing"));
        // The helpers answer from the one selector.
        t.primary_key = sample().primary_key;
        t.clustered = None;
        assert!(t.primary_key_is_clustered());
        t.clustered = Some(Clustered::Unique("uq_email".into()));
        assert!(!t.primary_key_is_clustered());
        assert!(t.unique_is_clustered("uq_email"));
        assert!(!t.index_is_clustered("uq_email"));
    }

    /// The identity names an object PostgreSQL can take: a key, a unique
    /// constraint, or a unique, non-partial index over plain columns, all
    /// NOT NULL. Anything else is refused by name (measured on 16 and 18,
    /// #1444).
    #[test]
    fn a_replica_identity_must_name_an_index_postgres_takes() {
        let mut t = sample();
        let index = |unique: bool, filter: Option<&str>, key: IndexKey| Index {
            columns: vec![IndexColumn {
                key,
                descending: false,
                opclass: None,
                collation: None,
                opclass_parameters: Default::default(),
            }],
            include: Vec::new(),
            unique,
            filter: filter.map(Into::into),
            method: IndexMethod::default(),
            storage_parameters: Default::default(),
            filegroup: None,
        };
        let column = |c: &str| IndexKey::Column(c.into());
        t.unique.insert(
            "uq_id".into(),
            UniqueConstraint {
                columns: vec!["customer_id".into()],
                storage_parameters: Default::default(),
                filegroup: None,
            },
        );
        t.unique.insert(
            "uq_email".into(),
            UniqueConstraint {
                columns: vec!["email".into()],
                storage_parameters: Default::default(),
                filegroup: None,
            },
        );
        t.indexes
            .insert("ix_id".into(), index(true, None, column("customer_id")));
        t.indexes
            .insert("ix_plain".into(), index(false, None, column("customer_id")));
        t.indexes.insert(
            "ix_part".into(),
            index(true, Some("customer_id > 0"), column("customer_id")),
        );
        t.indexes.insert(
            "ix_expr".into(),
            index(true, None, IndexKey::Expression("customer_id + 1".into())),
        );
        t.indexes
            .insert("ix_email".into(), index(true, None, column("email")));
        for fine in [
            None,
            Some(ReplicaIdentity::Full),
            Some(ReplicaIdentity::Nothing),
            Some(ReplicaIdentity::PrimaryKey),
            Some(ReplicaIdentity::Unique("uq_id".into())),
            Some(ReplicaIdentity::Index("ix_id".into())),
        ] {
            t.replica_identity = fine.clone();
            assert!(t.replica_identity_problems().is_empty(), "{fine:?}");
        }
        for (wrong, says) in [
            (
                ReplicaIdentity::Unique("uq_missing".into()),
                "does not declare",
            ),
            (ReplicaIdentity::Index("uq_id".into()), "does not declare"),
            (
                ReplicaIdentity::Index("ix_plain".into()),
                "not unique or is partial",
            ),
            (
                ReplicaIdentity::Index("ix_part".into()),
                "not unique or is partial",
            ),
            (
                ReplicaIdentity::Index("ix_expr".into()),
                "holds an expression",
            ),
            (
                ReplicaIdentity::Index("ix_email".into()),
                "nullable column(s) `email`",
            ),
            (
                ReplicaIdentity::Unique("uq_email".into()),
                "nullable column(s) `email`",
            ),
        ] {
            t.replica_identity = Some(wrong.clone());
            let problems = t.replica_identity_problems();
            assert_eq!(problems.len(), 1, "{wrong:?}");
            assert!(problems[0].contains(says), "{wrong:?}: {problems:?}");
        }
        t.primary_key = None;
        t.replica_identity = Some(ReplicaIdentity::PrimaryKey);
        assert!(t.replica_identity_problems()[0].contains("names nothing"));
    }

    /// A storage parameter holds a listed name and its canonical spelling;
    /// a hand-edited state or plan with anything else is refused by name
    /// (#1441).
    #[test]
    fn a_storage_parameter_must_be_listed_and_canonical() {
        let mut t = sample();
        for (name, value) in [("fillfactor", "70"), ("autovacuum_enabled", "false")] {
            t.storage_parameters.insert(name.into(), value.into());
        }
        assert!(t.storage_parameter_problems().is_empty());
        t.storage_parameters
            .insert("fillfactor".into(), "070".into());
        assert!(t.storage_parameter_problems()[0].contains("spelled `56`"));
        t.storage_parameters
            .insert("fillfactor".into(), "70".into());
        t.storage_parameters.insert("bogus".into(), "1".into());
        assert!(t.storage_parameter_problems()[0].contains("`bogus`"));
    }

    /// An index's parameters are its method's, and a key's and a unique
    /// constraint's are a B-tree's; anything else is refused by name (#1442).
    #[test]
    fn an_index_parameter_must_be_its_methods() {
        let mut t = sample();
        let gin = Index {
            columns: vec![IndexColumn {
                key: IndexKey::Column("email".into()),
                descending: false,
                opclass: None,
                collation: None,
                opclass_parameters: Default::default(),
            }],
            include: Vec::new(),
            unique: false,
            filter: None,
            method: IndexMethod::Gin,
            storage_parameters: [("fastupdate".to_owned(), "false".to_owned())].into(),
            filegroup: None,
        };
        t.indexes.insert("ix_gin".into(), gin);
        t.primary_key.as_mut().unwrap().storage_parameters =
            [("fillfactor".to_owned(), "70".to_owned())].into();
        assert!(
            t.storage_parameter_problems().is_empty(),
            "{:?}",
            t.storage_parameter_problems()
        );
        t.indexes.get_mut("ix_gin").unwrap().storage_parameters =
            [("fillfactor".to_owned(), "70".to_owned())].into();
        assert!(t.storage_parameter_problems()[0].contains("index `ix_gin`"));
        t.indexes
            .get_mut("ix_gin")
            .unwrap()
            .storage_parameters
            .clear();
        t.primary_key.as_mut().unwrap().storage_parameters =
            [("fastupdate".to_owned(), "true".to_owned())].into();
        assert!(t.storage_parameter_problems()[0].contains("primary key"));
    }

    /// A snapshot or plan from before the field reads as the default layout,
    /// and the default is written as nothing, so no existing file changes.
    #[test]
    fn the_default_layout_is_absent_from_json_and_read_back_from_its_absence() {
        let json = serde_json::to_string(&sample()).unwrap();
        assert!(!json.contains("clustered"), "{json}");
        let back: Table = serde_json::from_str(&json).unwrap();
        assert_eq!(back.clustered, None);
        let mut heap = sample();
        heap.clustered = Some(Clustered::Heap);
        let json = serde_json::to_string(&heap).unwrap();
        assert!(json.contains(r#""clustered":"heap""#), "{json}");
        assert_eq!(serde_json::from_str::<Table>(&json).unwrap(), heap);
    }

    /// A filegroup compares without ASCII case, as the engine takes the name,
    /// and an absent one is not a named one: a declaration that names the
    /// default filegroup is a different declaration from one that names none
    /// (#2813). Its bytes are written only when it is declared, so a table
    /// saved before the field existed reads back unchanged.
    #[test]
    fn filegroups_compare_without_case_and_an_absent_one_is_not_a_named_one() {
        assert_eq!(Filegroup::new("FGX"), Filegroup::new("fgx"));
        assert_ne!(Filegroup::new("fgx"), Filegroup::new("fgy"));
        let plain = sample();
        let mut placed = sample();
        placed.filegroup = Some(Filegroup::new("fgx"));
        assert_ne!(plain, placed);
        let mut named = sample();
        named.filegroup = Some(Filegroup::new("PRIMARY"));
        assert_ne!(plain, named);
        let json = serde_json::to_string(&plain).unwrap();
        assert!(!json.contains("filegroup"), "{json}");
        let json = serde_json::to_string(&placed).unwrap();
        assert!(json.contains(r#""filegroup":"fgx""#), "{json}");
        assert_eq!(serde_json::from_str::<Table>(&json).unwrap(), placed);
        // The same on a key and an index.
        let key = PrimaryKey {
            name: None,
            columns: vec!["id".into()],
            storage_parameters: Default::default(),
            filegroup: Some(Filegroup::new("fgx")),
        };
        let json = serde_json::to_string(&key).unwrap();
        assert!(json.contains(r#""filegroup":"fgx""#), "{json}");
        assert_eq!(serde_json::from_str::<PrimaryKey>(&json).unwrap(), key);
        let bare = r#"{"columns":["id"]}"#;
        assert_eq!(
            serde_json::from_str::<PrimaryKey>(bare).unwrap().filegroup,
            None
        );
    }

    /// A collation name compares the way the engine resolves one, without
    /// case, and a declaration naming the target's default compares as one
    /// naming none (#1175).
    #[test]
    fn collations_compare_without_case_and_the_default_drops_out() {
        assert_eq!(
            Collation::new("Latin1_General_CS_AS"),
            Collation::new("latin1_general_cs_as")
        );
        assert_ne!(
            Collation::new("Latin1_General_CS_AS"),
            Collation::new("Latin1_General_CI_AS")
        );
        let mut s = Schema::default();
        let mut t = sample();
        t.columns.get_mut("email").unwrap().collation =
            Some(Collation::new("latin1_general_ci_as"));
        t.columns.get_mut("customer_id").unwrap().collation =
            Some(Collation::new("Latin1_General_BIN2"));
        s.tables.insert(TableName::new("dbo", "customer"), t);
        let normal = s.without_collation("Latin1_General_CI_AS");
        let t = &normal.tables[&TableName::new("dbo", "customer")];
        assert_eq!(t.columns["email"].collation, None);
        // Negative: another collation stays.
        assert!(t.columns["customer_id"].collation.is_some());
    }

    /// A foreign key between two collations is refused (1757 on SQL Server),
    /// and so is a named collation facing an absent one (#1175).
    #[test]
    fn a_foreign_key_across_collations_is_a_problem() {
        let mut parent = sample();
        parent.columns.get_mut("email").unwrap().collation =
            Some(Collation::new("Latin1_General_CS_AS"));
        parent.unique.insert(
            "uq_email".into(),
            UniqueConstraint {
                columns: vec!["email".into()],
                storage_parameters: Default::default(),
                filegroup: None,
            },
        );
        let mut child = Table::default();
        child
            .columns
            .insert("email".into(), Column::new(ty("nvarchar(255)")));
        child.foreign_keys.insert(
            "fk_child_email".into(),
            ForeignKey {
                columns: vec!["email".into()],
                references_table: TableName::new("dbo", "customer"),
                references_columns: vec!["email".into()],
                on_delete: ReferentialAction::NoAction,
                on_update: ReferentialAction::NoAction,
            },
        );
        let mut s = Schema::default();
        s.tables.insert(TableName::new("dbo", "customer"), parent);
        s.tables.insert(TableName::new("dbo", "child"), child);
        let set_child = |s: &mut Schema, collation: &str| {
            s.tables
                .get_mut(&TableName::new("dbo", "child"))
                .unwrap()
                .columns
                .get_mut("email")
                .unwrap()
                .collation = Some(Collation::new(collation));
        };
        // Absent facing named: undecidable offline, so not refused there; a
        // problem once the target's default is known and is not the named
        // one (the schema then has the default taken out already).
        assert!(s.foreign_key_collation_problems(false).is_empty());
        let problems = s.foreign_key_collation_problems(true);
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].contains("fk_child_email"), "{problems:?}");
        // Named on the target's default: normalized away, and valid.
        assert!(
            s.without_collation("Latin1_General_CS_AS")
                .foreign_key_collation_problems(true)
                .is_empty()
        );
        // Two named collations that differ: refused even offline.
        set_child(&mut s, "Latin1_General_CI_AS");
        assert_eq!(s.foreign_key_collation_problems(false).len(), 1);
        set_child(&mut s, "latin1_general_cs_as");
        assert!(s.foreign_key_collation_problems(true).is_empty());
    }

    /// Column order affects CREATE TABLE output, so it has to be preserved.
    #[test]
    fn column_order_is_preserved() {
        let t = sample();
        assert_eq!(
            t.columns.keys().cloned().collect::<Vec<_>>(),
            [
                crate::ColumnName::from("customer_id"),
                crate::ColumnName::from("email")
            ]
        );
    }

    /// ...but a different order must not count as a schema change, or every
    /// reshuffle would produce a phantom diff.
    #[test]
    fn column_order_does_not_affect_equality() {
        let a = sample();
        let mut columns = IndexMap::new();
        columns.insert("email".into(), Column::new(ty("nvarchar(255)")));
        columns.insert("customer_id".into(), Column::new(ty("bigint")).not_null());
        let b = Table {
            columns,
            ..a.clone()
        };
        assert_eq!(a, b);
    }

    /// Serialization must be deterministic: state snapshots go into git and into
    /// the database, and shifting order would manufacture phantom diffs.
    #[test]
    fn serialisation_is_deterministic() {
        let mut schema = Schema::default();
        schema
            .tables
            .insert(TableName::new("dbo", "customer"), sample());
        schema
            .tables
            .insert(TableName::new("app", "region"), Table::default());

        let first = serde_json::to_string(&schema).unwrap();
        for _ in 0..20 {
            assert_eq!(serde_json::to_string(&schema).unwrap(), first);
        }
        // BTreeMap ordering: app.region comes before dbo.customer
        assert!(first.find("app.region").unwrap() < first.find("dbo.customer").unwrap());
    }

    #[test]
    fn schema_round_trips_through_json() {
        let mut schema = Schema::default();
        schema
            .tables
            .insert(TableName::new("dbo", "customer"), sample());
        let json = serde_json::to_string(&schema).unwrap();
        let back: Schema = serde_json::from_str(&json).unwrap();
        assert_eq!(schema, back);
    }

    /// Empty collections must not pollute the output, or identity files and
    /// snapshots would fill up with `{}`.
    #[test]
    fn empty_collections_are_omitted() {
        let json = serde_json::to_string(&Table::default()).unwrap();
        assert_eq!(json, r#"{"columns":{}}"#);
    }

    /// Every `pg_attrdef` row a declaration holds an expression for: a
    /// column's default and generation expression, and a partition's own
    /// default, which is no column of the partition's (#1578 review). A
    /// column with neither, and a partition's own NOT NULL alone, hold none.
    #[test]
    fn expression_columns_include_a_partitions_own_defaults() {
        let mut table = Table::default();
        let mut d = Column::new("int".parse().unwrap());
        d.value_source = crate::ValueSource::Default("0".into());
        table.columns.insert("d".into(), d);
        let mut g = Column::new("int".parse().unwrap());
        g.value_source = crate::ValueSource::Generated(Generated {
            expression: "d * 2".into(),
            stored: true,
        });
        table.columns.insert("g".into(), g);
        table
            .columns
            .insert("plain".into(), Column::new("int".parse().unwrap()));
        assert_eq!(
            table.expression_columns().cloned().collect::<Vec<_>>(),
            [crate::ColumnName::from("d"), crate::ColumnName::from("g")]
        );
        let partition = Table {
            partition_of: Some(PartitionOf {
                parent: "app.t".parse().unwrap(),
                bound: PartitionBound::Default,
                columns: [
                    (
                        "d".into(),
                        PartitionColumn {
                            default: Some("1".into()),
                            not_null: false,
                        },
                    ),
                    (
                        "plain".into(),
                        PartitionColumn {
                            default: None,
                            not_null: true,
                        },
                    ),
                ]
                .into(),
            }),
            ..Table::default()
        };
        assert_eq!(
            partition.expression_columns().cloned().collect::<Vec<_>>(),
            [crate::ColumnName::from("d")]
        );
    }

    /// An exclusion's index is a resolver surface wherever an index would be:
    /// an expression key, or a predicate. One over columns alone binds nothing
    /// its declaration wrote, as a plain index does not (DEC-3154.1).
    #[test]
    fn binding_indexes_count_an_exclusion_that_holds_an_expression() {
        let index = |json: &str| -> Index { serde_json::from_str(json).unwrap() };
        let exclusion = |keys: &str, filter: &str| -> ExclusionConstraint {
            serde_json::from_str(&format!(
                r#"{{"method": "btree", "keys": [{keys}]{filter}}}"#
            ))
            .unwrap()
        };
        let column = r#"{"key": {"name": "id", "descending": false}, "operator": "="}"#;
        let expression =
            r#"{"key": {"expression": "app.f(id)", "descending": false}, "operator": "="}"#;
        let mut table = Table::default();
        table.indexes.insert(
            "ix_expression".into(),
            index(r#"{"columns": [{"expression": "lower(n)", "descending": false}], "unique": false}"#),
        );
        table.indexes.insert(
            "ix_filtered".into(),
            index(r#"{"columns": [{"name": "id", "descending": false}], "unique": false, "filter": "id > 0"}"#),
        );
        table.indexes.insert(
            "ix_plain".into(),
            index(r#"{"columns": [{"name": "id", "descending": false}], "unique": false}"#),
        );
        table.exclude.insert(
            "x_expression".into(),
            exclusion(&format!("{column}, {expression}"), ""),
        );
        table.exclude.insert(
            "x_filtered".into(),
            exclusion(column, r#", "filter": "app.f(id) > 0""#),
        );
        table
            .exclude
            .insert("x_plain".into(), exclusion(column, ""));
        let held = |filter_binds| -> Vec<(String, Vec<String>)> {
            table
                .binding_indexes(filter_binds)
                .map(|(name, texts)| {
                    let texts = texts.into_iter().map(str::to_owned).collect();
                    (name.raw().to_owned(), texts)
                })
                .collect()
        };
        let named = |name: &str, text: &str| (name.to_owned(), vec![text.to_owned()]);
        assert_eq!(
            held(true),
            [
                named("ix_expression", "lower(n)"),
                named("ix_filtered", "id > 0"),
                named("x_expression", "app.f(id)"),
                named("x_filtered", "app.f(id) > 0"),
            ]
        );
        // A filter that cannot call a module is no surface of an index's; no
        // engine without that binding has an exclusion constraint.
        assert_eq!(
            held(false)
                .into_iter()
                .map(|(name, _)| name)
                .collect::<Vec<_>>(),
            ["ix_expression", "x_expression", "x_filtered"]
        );
        assert_eq!(Table::default().binding_indexes(true).count(), 0);
    }

    /// Computed columns count for an inventory of resolver surfaces, apart
    /// from the columns that hold a default row (DEC-2143.2).
    #[test]
    fn binding_columns_add_computed_columns_to_the_expression_columns() {
        let mut table = Table::default();
        let mut d = Column::new("int".parse().unwrap());
        d.value_source = crate::ValueSource::Default("0".into());
        table.columns.insert("d".into(), d);
        table.computed.insert(
            "c".into(),
            ComputedColumn {
                expression: "d * 2".into(),
                persisted: false,
                not_null: false,
            },
        );
        assert_eq!(
            table.expression_columns().cloned().collect::<Vec<_>>(),
            [crate::ColumnName::from("d")],
            "a computed column holds no default row"
        );
        assert_eq!(
            table.binding_columns().cloned().collect::<Vec<_>>(),
            [crate::ColumnName::from("d"), crate::ColumnName::from("c")]
        );
        assert_eq!(
            Table::default().binding_columns().count(),
            0,
            "a table with neither binds no expression"
        );
    }

    /// An exclusion constraint's bytes: a table without one writes exactly what
    /// it wrote before the field existed, one with one reads back as written, and
    /// the timing states are the engine's three and nothing else (DEC-2448.3).
    #[test]
    fn an_exclusion_constraint_adds_no_bytes_to_a_table_without_one() {
        let bare = Table::default();
        let json = serde_json::to_value(&bare).unwrap();
        assert!(json.get("exclude").is_none(), "{json}");
        let x = ExclusionConstraint {
            method: IndexMethod::Gist,
            keys: vec![ExclusionKey {
                key: IndexColumn {
                    key: IndexKey::Expression("int4range(a, b)".into()),
                    descending: false,
                    opclass: None,
                    collation: None,
                    opclass_parameters: Default::default(),
                },
                operator: crate::OperatorRef::symbol("&&").unwrap(),
            }],
            include: vec!["note".into()],
            filter: Some("active".into()),
            storage_parameters: [("fillfactor".to_owned(), "70".to_owned())].into(),
            timing: ExclusionTiming::DeferrableDeferred,
        };
        let mut table = Table::default();
        table.exclude.insert("no_overlap".into(), x.clone());
        let back: Table = serde_json::from_value(serde_json::to_value(&table).unwrap()).unwrap();
        assert_eq!(back.exclude["no_overlap"], x);
        // The default timing, and an empty payload, write nothing.
        let plain = ExclusionConstraint {
            include: Vec::new(),
            filter: None,
            storage_parameters: Default::default(),
            timing: ExclusionTiming::Immediate,
            ..x
        };
        let written = serde_json::to_value(&plain).unwrap();
        assert!(
            written.get("timing").is_none() && written.get("include").is_none(),
            "{written}"
        );
        // Negative: a state's unknown field, an unknown timing and a missing
        // method are refused, never defaulted.
        for bad in [
            r#"{"method":"gist","keys":[],"not_valid":true}"#,
            r#"{"method":"gist","keys":[],"timing":"never"}"#,
            r#"{"keys":[]}"#,
        ] {
            assert!(
                serde_json::from_str::<ExclusionConstraint>(bad).is_err(),
                "{bad}"
            );
        }
        // The method's policy says which methods may back one.
        assert!(IndexMethod::Btree.policy().exclusion && IndexMethod::Gist.policy().exclusion);
        assert!(!IndexMethod::Gin.policy().exclusion && !IndexMethod::Brin.policy().exclusion);
    }

    /// A type's comments serialise only when there are some, `""` among them, an
    /// unknown field is refused, and a drift comparison drops them (#2729).
    #[test]
    fn type_descriptions_are_held_beside_the_type_and_are_not_drift() {
        let name: crate::TypeRef = "app.e".parse().unwrap();
        let enumeration = crate::ManagedType::Enum { values: vec![] };
        let mut schema = Schema::default();
        schema.insert_type(name.clone(), enumeration.clone(), Default::default());
        assert!(schema.type_descriptions.is_empty());
        let written = serde_json::to_value(&schema).unwrap();
        assert!(written.get("type_descriptions").is_none(), "{written}");
        let described = TypeDescriptions {
            description: Some("".into()),
            ..Default::default()
        };
        assert!(!described.is_empty());
        schema.insert_type(name, enumeration, described);
        let written = serde_json::to_value(&schema).unwrap();
        assert_eq!(serde_json::from_value::<Schema>(written).unwrap(), schema);
        assert!(serde_json::from_str::<TypeDescriptions>(r#"{"comment":"x"}"#).is_err());
        schema.clear_descriptions();
        assert!(schema.type_descriptions.is_empty() && schema.types.len() == 1);
    }

    /// A type put over another of its name takes that one's comments with it: an undescribed
    /// replacement leaves none, as a git baseline holding two declarations of one type must
    /// not mix them (#2729). Negative: a replacement with `""` holds a managed empty one,
    /// and a type of another name keeps its own.
    #[test]
    fn a_type_put_over_another_does_not_keep_its_comments() {
        let name: crate::TypeRef = "app.e".parse().unwrap();
        let other: crate::TypeRef = "app.o".parse().unwrap();
        let enumeration = crate::ManagedType::Enum { values: vec![] };
        let text = |text: &str| TypeDescriptions {
            description: Some(text.into()),
            checks: [("c".into(), "check".into())].into(),
        };
        let mut schema = Schema::default();
        schema.insert_type(other.clone(), enumeration.clone(), text("kept"));
        schema.insert_type(name.clone(), enumeration.clone(), text("first"));
        schema.insert_type(name.clone(), enumeration.clone(), Default::default());
        assert!(!schema.type_descriptions.contains_key(&name));
        assert!(schema.type_descriptions.contains_key(&other));

        schema.insert_type(name.clone(), enumeration.clone(), text("first"));
        let empty = TypeDescriptions {
            description: Some("".into()),
            ..Default::default()
        };
        schema.insert_type(name.clone(), enumeration, empty.clone());
        assert_eq!(schema.type_descriptions.get(&name), Some(&empty));
    }

    /// Every place a comment is held is compared, and each difference is named once.
    /// Negatives: an empty text and none are one comment, and equal schemas differ nowhere.
    #[test]
    fn comment_differences_name_each_place_a_comment_differs() {
        let name = TableName::new("app", "t");
        let mut table = Table::default();
        table
            .columns
            .insert("id".into(), Column::new("int".parse().unwrap()));
        let mut held = Schema::default();
        held.tables.insert(name.clone(), table);
        let mut other = held.clone();
        assert!(held.comment_differences(&other).is_empty());

        let at = other.tables.get_mut(&name).unwrap();
        at.description = Some("t".into());
        at.columns["id"].description = Some("c".into());
        at.part_descriptions.indexes.insert("ix".into(), "i".into());
        at.part_descriptions.primary_key = Some("".into());
        let domain: crate::TypeRef = "app.d".parse().unwrap();
        other.type_descriptions.insert(
            domain,
            TypeDescriptions {
                description: Some("d".into()),
                checks: [("ck".into(), "k".into())].into(),
            },
        );
        let mut labels = held.comment_differences(&other);
        assert_eq!(labels, other.comment_differences(&held));
        labels.sort();
        assert_eq!(
            labels,
            [
                "column `app.t.id` comment",
                "index `ix` of `app.t` comment",
                "table `app.t` comment",
                "type `app.d` check `ck` comment",
                "type `app.d` comment",
            ]
        );
    }
    fn declaring(columns: &[&str]) -> Table {
        Table {
            columns: columns
                .iter()
                .map(|c| ((*c).into(), Column::new("int".parse().unwrap())))
                .collect(),
            ..Table::default()
        }
    }

    fn pointing(at: &str, columns: &[&str]) -> Table {
        let mut table = declaring(&["x"]);
        table.foreign_keys.insert(
            "fk".into(),
            ForeignKey {
                columns: vec!["x".into()],
                references_table: at.parse().unwrap(),
                references_columns: columns.iter().map(|c| (*c).into()).collect(),
                on_delete: Default::default(),
                on_update: Default::default(),
            },
        );
        table
    }

    fn with(tables: Vec<(&str, Table)>) -> Schema {
        let mut schema = Schema::default();
        for (name, table) in tables {
            schema.tables.insert(name.parse().unwrap(), table);
        }
        schema
    }

    fn undeclared(schema: &Schema, table: &str) -> Vec<String> {
        schema.tables[&table.parse::<TableName>().unwrap()]
            .undeclared_foreign_key_references(schema)
    }

    #[test]
    fn a_key_naming_a_column_its_table_does_not_declare_is_reported_with_what_is_declared() {
        let schema = with(vec![
            ("app.p", declaring(&["id", "code"])),
            ("app.c", pointing("app.p", &["pid"])),
        ]);
        assert_eq!(
            undeclared(&schema, "app.c"),
            [
                "foreign key `fk` references `pid` of `app.p`, which that table does not declare; \
              it declares `id`, `code`"
            ]
        );
    }

    #[test]
    fn a_key_to_a_declared_column_a_table_outside_the_schema_or_a_computed_column_says_nothing() {
        let mut computed = declaring(&["id"]);
        computed.computed.insert(
            "total".into(),
            serde_json::from_str(r#"{"expression": "id + 1"}"#).unwrap(),
        );
        let schema = with(vec![
            ("app.p", computed),
            ("app.ok", pointing("app.p", &["id", "total"])),
            ("app.out", pointing("app.elsewhere", &["anything"])),
        ]);
        assert!(undeclared(&schema, "app.ok").is_empty());
        assert!(undeclared(&schema, "app.out").is_empty());
        // Negative: the check is not vacuous on the same schema.
        let schema = with(vec![
            ("app.p", declaring(&["id"])),
            ("app.bad", pointing("app.p", &["Id"])),
        ]);
        assert_eq!(
            undeclared(&schema, "app.bad").len(),
            1,
            "case is part of a name"
        );
    }

    #[test]
    fn a_column_named_twice_is_reported_once_and_each_missing_one_is_reported() {
        let schema = with(vec![
            ("app.p", declaring(&["id"])),
            ("app.c", pointing("app.p", &["a", "a", "b"])),
        ]);
        let said = undeclared(&schema, "app.c");
        assert_eq!(said.len(), 2, "{said:?}");
        assert!(
            said[0].contains("`a`") && said[1].contains("`b`"),
            "{said:?}"
        );
    }

    #[test]
    fn a_key_to_a_partition_is_held_to_its_roots_columns() {
        let part = Table {
            partition_of: Some(PartitionOf {
                parent: "app.p".parse().unwrap(),
                bound: PartitionBound::Default,
                columns: Default::default(),
            }),
            ..Table::default()
        };
        let schema = with(vec![
            ("app.p", declaring(&["id"])),
            ("app.p1", part),
            ("app.ok", pointing("app.p1", &["id"])),
            ("app.bad", pointing("app.p1", &["nope"])),
        ]);
        assert!(undeclared(&schema, "app.ok").is_empty());
        assert_eq!(undeclared(&schema, "app.bad").len(), 1);
    }

    #[test]
    fn a_key_to_a_partition_whose_parent_is_missing_says_nothing() {
        let part = Table {
            partition_of: Some(PartitionOf {
                parent: "app.gone".parse().unwrap(),
                bound: PartitionBound::Default,
                columns: Default::default(),
            }),
            ..Table::default()
        };
        let schema = with(vec![
            ("app.p1", part),
            ("app.c", pointing("app.p1", &["id"])),
        ]);
        assert!(undeclared(&schema, "app.c").is_empty());
    }
}
